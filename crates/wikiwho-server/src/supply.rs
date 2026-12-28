//! A steady supply of revisions: lists the history of a page, fetches the texts
//! of several revisions at once, and delivers them in the right order.

use std::collections::VecDeque;
use std::sync::Arc;

use futures_util::stream::{self, Stream, StreamExt};
use tokio::sync::mpsc;
use wikiwho_mwclient::{MAX_TEXTS, Order, RevisionInfo};

use crate::pages::{Error, Wiki};

/// The texts of so many revisions must be kept, because the next one may be the
/// same as one of them.
pub const KEPT: usize = 20;
/// Bytes of text to ask for at once.
const BATCH: usize = 4 << 20;

/// Where to get the text of a revision from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Source {
    MediaWiki,
    /// It equals the text of this earlier revision.
    Earlier(u64),
    /// It is not public.
    Nowhere,
}

#[derive(Debug)]
pub struct Revision {
    pub info: RevisionInfo,
    pub source: Source,
    /// If it came from MediaWiki.
    pub text: Option<String>,
}

/// What has not been listed yet: everything beginning with the revision `from`,
/// or if there is `next` from there on.
#[derive(Debug, Clone, Default)]
pub struct Rest {
    pub from: Option<u64>,
    pub next: Option<String>,
}

/// The revisions in `listed` and those in `rest`, in batches, oldest first.
pub fn supply(
    wiki: Arc<Wiki>,
    page_id: u64,
    listed: Vec<RevisionInfo>,
    rest: Option<Rest>,
) -> impl Stream<Item = Result<Vec<Revision>, Error>> {
    let (sender, receiver) = mpsc::channel(8);
    tokio::spawn(list(wiki.clone(), page_id, listed, rest, sender));
    let batches = stream::unfold(receiver, |mut receiver| async {
        let batch = receiver.recv().await?;
        Some((batch, receiver))
    });
    let limit = wiki.text_requests;
    let fetched = batches.map(move |batch| {
        let wiki = wiki.clone();
        async move { tokio::spawn(fetch(wiki, batch?)).await? }
    });
    fetched.buffered(limit)
}

async fn list(
    wiki: Arc<Wiki>,
    page_id: u64,
    mut listed: Vec<RevisionInfo>,
    mut rest: Option<Rest>,
    sender: mpsc::Sender<Result<Vec<Revision>, Error>>,
) {
    let mut planner = Planner::default();
    loop {
        for batch in planner.batches(std::mem::take(&mut listed)) {
            if sender.send(Ok(batch)).await.is_err() {
                return;
            }
        }
        let Some(Rest { from, next }) = rest else { return };
        match wiki.client.history(page_id, Order::OldestFirst, from, next.as_deref()).await {
            Ok(listing) => {
                listed = listing.revisions;
                rest = listing.next.map(|next| Rest { from, next: Some(next) });
            }
            Err(error) => {
                // If nobody listens, nobody cares.
                let _ = sender.send(Err(error.into())).await;
                return;
            }
        }
    }
}

async fn fetch(wiki: Arc<Wiki>, mut batch: Vec<Revision>) -> Result<Vec<Revision>, Error> {
    let missing = batch.iter().filter(|revision| revision.source == Source::MediaWiki);
    let ids: Vec<u64> = missing.map(|revision| revision.info.id).collect();
    if !ids.is_empty() {
        let mut texts = wiki.client.texts(&ids).await?;
        for revision in &mut batch {
            revision.text = texts.remove(&revision.info.id).flatten();
        }
    }
    Ok(batch)
}

/// Divides a history into batches.
#[derive(Debug, Default)]
struct Planner {
    /// Fingerprints and ids of the last few revisions.
    last: VecDeque<(Option<String>, u64)>,
}

impl Planner {
    fn batches(&mut self, revisions: Vec<RevisionInfo>) -> Vec<Vec<Revision>> {
        let mut batches = Vec::new();
        let mut batch = Vec::new();
        let (mut texts, mut bytes) = (0, 0);
        for info in revisions {
            let source = self.source(&info);
            if source == Source::MediaWiki {
                if texts == MAX_TEXTS || (texts > 0 && bytes + info.size > BATCH) {
                    batches.push(std::mem::take(&mut batch));
                    (texts, bytes) = (0, 0);
                }
                (texts, bytes) = (texts + 1, bytes + info.size);
            }
            batch.push(Revision { info, source, text: None });
        }
        batches.push(batch);
        batches.retain(|batch| !batch.is_empty());
        batches
    }

    /// Reverting an edit brings back a text that we have seen, and moving or
    /// protecting a page does not change it.
    fn source(&mut self, info: &RevisionInfo) -> Source {
        let same = self.last.iter().rev().find(|(sha1, _)| sha1.is_some() && *sha1 == info.sha1);
        let source = match same {
            _ if info.hidden => Source::Nowhere,
            Some(&(_, id)) => Source::Earlier(id),
            None => Source::MediaWiki,
        };
        self.last.push_back((info.sha1.clone().filter(|_| !info.hidden), info.id));
        if self.last.len() > KEPT {
            self.last.pop_front();
        }
        source
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn revision(id: u64, text: u64, size: usize) -> RevisionInfo {
        let sha1 = (text != 0).then(|| text.to_string());
        RevisionInfo {
            id,
            timestamp: 0,
            editor: Default::default(),
            minor_with_comment: false,
            size,
            sha1,
            hidden: false,
        }
    }

    #[test]
    fn known_texts_are_not_fetched_again() {
        let mut planner = Planner::default();
        // The third has the text of the first one, the fourth that of the
        // third, and nothing is known about the last two.
        let texts = [1, 2, 1, 1, 0, 0];
        let batches = planner.batches((0..).zip(texts).map(|(id, text)| revision(id, text, 10)).collect());
        assert_eq!(batches.len(), 1);
        let sources: Vec<Source> = batches[0].iter().map(|r| r.source).collect();
        let expected = [
            Source::MediaWiki,
            Source::MediaWiki,
            Source::Earlier(0),
            Source::Earlier(2),
            Source::MediaWiki,
            Source::MediaWiki,
        ];
        assert_eq!(sources, expected);
        // Too long ago.
        let others = (0..KEPT as u64).map(|i| revision(10 + i, 10 + i, 10)).collect();
        planner.batches(others);
        assert_eq!(planner.batches(vec![revision(99, 1, 10)])[0][0].source, Source::MediaWiki);
    }

    #[test]
    fn batches_are_neither_too_long_nor_too_large() {
        let mut planner = Planner::default();
        let sizes = |batches: Vec<Vec<Revision>>| batches.iter().map(Vec::len).collect::<Vec<_>>();
        assert_eq!(sizes(planner.batches((0..120).map(|i| revision(i, i + 1, 10)).collect())), [50, 50, 20]);
        let large = (0..5).map(|i| revision(200 + i, 200 + i, BATCH / 2)).collect();
        assert_eq!(sizes(planner.batches(large)), [2, 2, 1]);
        assert_eq!(sizes(planner.batches(vec![revision(300, 300, 3 * BATCH)])), [1]);
        assert!(planner.batches(Vec::new()).is_empty());
    }
}
