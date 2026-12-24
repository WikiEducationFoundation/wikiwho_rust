//! A directory of pages.

use std::fs::File;
use std::io::{ErrorKind, Read, Write};
use std::path::{Path, PathBuf};
use std::time::SystemTime;

use wikiwho_attribute::Page;

use crate::codec::{Corrupt, decode, encode};

/// Pages per directory.
const SHARD: u64 = 1000;

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("{}: {error}", path.display())]
    Io { path: PathBuf, error: std::io::Error },
    #[error("{}: {error}", path.display())]
    Corrupt { path: PathBuf, error: Corrupt },
}

/// Pages in files named `<wiki>/<page id / 1000>/<page id>.wwp`. Everything in
/// here can be computed again, so files may be deleted at any time.
#[derive(Debug, Clone)]
pub struct Store {
    root: PathBuf,
}

impl Store {
    pub fn new(root: impl Into<PathBuf>) -> Self {
        Self { root: root.into() }
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    /// `wiki` must be fit for a file name.
    fn path(&self, wiki: &str, page_id: u64) -> PathBuf {
        let shard = (page_id / SHARD).to_string();
        self.root.join(wiki).join(shard).join(format!("{page_id}.wwp"))
    }

    /// A page, and when it was stored.
    pub fn load(&self, wiki: &str, page_id: u64) -> Result<Option<(Page, SystemTime)>, Error> {
        let path = self.path(wiki, page_id);
        let read = || -> std::io::Result<_> {
            let mut file = File::open(&path)?;
            let mut bytes = Vec::new();
            file.read_to_end(&mut bytes)?;
            Ok((bytes, file.metadata()?.modified()?))
        };
        match read() {
            Ok((bytes, time)) => match decode(&bytes) {
                Ok(page) => Ok(Some((page, time))),
                Err(error) => Err(Error::Corrupt { path, error }),
            },
            Err(error) if error.kind() == ErrorKind::NotFound => Ok(None),
            Err(error) => Err(Error::Io { path, error }),
        }
    }

    /// Returns whether there was anything to remove.
    pub fn remove(&self, wiki: &str, page_id: u64) -> Result<bool, Error> {
        let path = self.path(wiki, page_id);
        match std::fs::remove_file(&path) {
            Ok(()) => Ok(true),
            Err(error) if error.kind() == ErrorKind::NotFound => Ok(false),
            Err(error) => Err(Error::Io { path, error }),
        }
    }

    /// Store a page, replacing its previous version at once. Returns the size of
    /// the file.
    pub fn save(&self, wiki: &str, page_id: u64, page: &Page) -> Result<usize, Error> {
        let path = self.path(wiki, page_id);
        let bytes = encode(page);
        let write = || {
            let directory = path.parent().unwrap_or(&self.root);
            std::fs::create_dir_all(directory)?;
            let mut file = tempfile::NamedTempFile::new_in(directory)?;
            file.write_all(&bytes)?;
            // No need to wait for the disk: after a crash, the checksum tells.
            file.persist(&path)?;
            Ok(())
        };
        write().map_err(|error| Error::Io { path: path.clone(), error })?;
        Ok(bytes.len())
    }
}

#[cfg(test)]
mod tests {
    use wikiwho_attribute::{Analyzer, NewRevision};

    use super::*;

    #[test]
    fn save_replace_load_remove() {
        let directory = tempfile::tempdir().unwrap();
        let store = Store::new(directory.path());
        assert!(store.load("en", 12345).unwrap().is_none());

        let mut analyzer = Analyzer::new();
        for text in ["one", "one two"] {
            analyzer.push(NewRevision { text: text.to_owned(), ..Default::default() });
            store.save("en", 12345, analyzer.page()).unwrap();
            let (page, time) = store.load("en", 12345).unwrap().unwrap();
            assert_eq!(&page, analyzer.page());
            assert!(time.elapsed().unwrap().as_secs() < 60);
        }
        assert!(store.load("de", 12345).unwrap().is_none());
        let shard = directory.path().join("en/12");
        assert_eq!(std::fs::read_dir(&shard).unwrap().count(), 1, "no temporary files are left");

        std::fs::write(shard.join("12345.wwp"), "").unwrap();
        assert!(matches!(store.load("en", 12345), Err(Error::Corrupt { .. })));
        assert!(store.remove("en", 12345).unwrap());
        assert!(!store.remove("en", 12345).unwrap());
        assert!(store.load("en", 12345).unwrap().is_none());
    }
}
