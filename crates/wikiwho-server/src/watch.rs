//! Forgets a page when something about it is not public any more.
//!
//! Administrators can hide the text or the author of a revision, or delete a
//! whole page. Wikimedia announces this in streams of events. When somebody asks
//! for such a page again, we analyse what is left.

use std::path::Path;
use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use anyhow::Result;
use reqwest::StatusCode;
use reqwest::header::{ACCEPT, ACCEPT_ENCODING};
use serde::{Deserialize, Serialize};
use tokio::time::sleep;
use tracing::{debug, info, warn};
use wikiwho_mwclient::time::format;

use crate::App;
use crate::question::is_wiki;

/// Wikimedia keeps events for at least seven days. If we have not listened for
/// this long, we do not know what we have missed.
const KEPT: Duration = Duration::from_secs(6 * 86_400);
/// Write down our place in a stream so often.
const SAVE: Duration = Duration::from_secs(10);
/// Wikimedia ends connections after 15 minutes, or if nothing happened for one
/// minute, which is common. If nobody does, we do.
const LONGEST: Duration = Duration::from_secs(3600);
/// Only if they end before this, something is wrong.
const SHORTEST: Duration = Duration::from_secs(30);
/// Wait so long before connecting again, longer each time if there are problems.
const PAUSE: (Duration, Duration) = (Duration::from_secs(1), Duration::from_secs(600));

/// Listen for as long as the program runs.
pub async fn watch(app: Arc<App>) {
    if app.config.events_url.is_empty() {
        warn!("nobody tells us when something is hidden, because WIKIWHO_EVENTS_URL is empty");
        return;
    }
    tokio::join!(follow(&app, "mediawiki.revision-visibility-change"), follow(&app, "mediawiki.page-delete"));
}

async fn follow(app: &App, stream: &str) {
    let mut pause = PAUSE.0;
    loop {
        let start = Instant::now();
        let result = listen(app, stream).await;
        if start.elapsed() > SHORTEST {
            // That is normal.
            debug!("{stream}: {result:?}");
            pause = PAUSE.0;
        } else {
            pause = (pause * 2).min(PAUSE.1);
            if let Err(error) = result {
                warn!("cannot follow {stream}: {error:#}");
            }
        }
        sleep(pause).await;
    }
}

/// Go on where we were in a stream, until the connection ends.
async fn listen(app: &App, stream: &str) -> Result<()> {
    let path = app.config.storage.join(format!("{stream}.json"));
    let known = Place::load(&path).filter(|place| time(place.seen) + KEPT > SystemTime::now());
    let is_new = known.is_none();
    let place = known.unwrap_or_else(Place::now);
    let mut request = app.http.get(format!("{}{stream}", app.config.events_url));
    request = request.header(ACCEPT, "text/event-stream").header(ACCEPT_ENCODING, "identity");
    request = if place.id.is_empty() {
        // Not in milliseconds: they accept that, but begin a week or two ago.
        request.query(&[("since", format((place.seen / 1000) as i64))])
    } else {
        request.header("last-event-id", &place.id)
    };
    let mut response = request.timeout(LONGEST).send().await?;
    if !place.id.is_empty() && response.status() == StatusCode::BAD_REQUEST {
        // They do not know this place any more. Next time, do not mention it.
        std::fs::remove_file(&path)?;
    }
    response.error_for_status_ref()?;

    if is_new {
        // Some streams are silent for so long that the connection ends before
        // there is an event. We must not begin anew each time.
        place.save(&path)?;
    }
    let since = place.since;
    app.distrust(time(since));
    info!("following {stream}");
    let mut events = Events::default();
    let mut saved: Option<Instant> = None;
    while let Some(bytes) = response.chunk().await? {
        let mut last = None;
        for (id, data) in events.add(&bytes) {
            if let Some((wiki, page_id)) = withdrawn(&data) {
                app.forget(&wiki, page_id).await;
            }
            last = Some(id);
        }
        if let Some(id) = last.filter(|id| !id.is_empty())
            && saved.is_none_or(|saved| saved.elapsed() > SAVE)
        {
            Place { since, seen: now(), id }.save(&path)?;
            saved = Some(Instant::now());
        }
    }
    Ok(())
}

/// Milliseconds since 1970.
fn now() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default().as_millis() as u64
}

fn time(milliseconds: u64) -> SystemTime {
    UNIX_EPOCH + Duration::from_millis(milliseconds)
}

/// A place in a stream.
#[derive(Debug, Serialize, Deserialize)]
struct Place {
    /// We know about all events since then,
    since: u64,
    /// and until then.
    seen: u64,
    /// Of the last event. Empty if there was none yet.
    id: String,
}

impl Place {
    fn now() -> Self {
        Self { since: now(), seen: now(), id: String::new() }
    }

    fn load(path: &Path) -> Option<Self> {
        serde_json::from_slice(&std::fs::read(path).ok()?).ok()
    }

    fn save(&self, path: &Path) -> Result<()> {
        if let Some(directory) = path.parent() {
            std::fs::create_dir_all(directory)?;
        }
        let new = path.with_extension("new");
        std::fs::write(&new, serde_json::to_vec(self)?)?;
        Ok(std::fs::rename(new, path)?)
    }
}

/// The wiki and the id of the page that an event is about, if we need to forget
/// it.
fn withdrawn(data: &str) -> Option<(String, u64)> {
    #[derive(Deserialize)]
    struct Event {
        meta: Meta,
        page_id: u64,
        /// Pages that are deleted do not have this.
        visibility: Option<Visibility>,
        prior_state: Option<State>,
    }
    #[derive(Deserialize)]
    struct Meta {
        domain: String,
    }
    #[derive(Deserialize)]
    struct State {
        visibility: Option<Visibility>,
    }
    /// We are not interested in comments.
    #[derive(Deserialize, PartialEq)]
    struct Visibility {
        text: bool,
        user: bool,
    }
    let event: Event = serde_json::from_str(data).ok()?;
    let wiki = event.meta.domain.strip_suffix(".wikipedia.org").filter(|wiki| is_wiki(wiki))?;
    let before = event.prior_state.and_then(|state| state.visibility);
    let is_same = event.visibility.is_some() && event.visibility == before;
    (!is_same).then(|| (wiki.to_owned(), event.page_id))
}

/// Puts events together that arrive in pieces, see
/// <https://html.spec.whatwg.org/multipage/server-sent-events.html>.
#[derive(Default)]
struct Events {
    line: Vec<u8>,
    id: String,
    data: String,
}

impl Events {
    /// The ids and data of events that are complete now.
    fn add(&mut self, bytes: &[u8]) -> Vec<(String, String)> {
        let mut complete = Vec::new();
        for piece in bytes.split_inclusive(|&byte| byte == b'\n') {
            self.line.extend_from_slice(piece);
            if self.line.pop_if(|&mut byte| byte == b'\n').is_none() {
                break;
            }
            self.line.pop_if(|&mut byte| byte == b'\r');
            let line = String::from_utf8_lossy(&self.line);
            let (field, value) = line.split_once(':').unwrap_or((&line, ""));
            let value = value.strip_prefix(' ').unwrap_or(value);
            match field {
                "id" => value.clone_into(&mut self.id),
                "data" => {
                    self.data.push_str(value);
                    self.data.push('\n');
                }
                "" if line.is_empty() && !self.data.is_empty() => {
                    complete.push((self.id.clone(), std::mem::take(&mut self.data)));
                }
                _ => {}
            }
            self.line.clear();
        }
        complete
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn events_in_pieces() {
        let stream = ":ok\n\nevent: message\nid: [{\"a\":1}]\ndata: {\"title\":\"Müller\"}\n\n\
                      : still here\r\n\r\nid: 2\r\ndata:one\r\ndata: two\r\n\r\ndata: x\n\nid: 3\ndata: not yet";
        let expected = [("[{\"a\":1}]", "{\"title\":\"Müller\"}\n"), ("2", "one\ntwo\n"), ("2", "x\n")];
        for size in 1..stream.len() {
            let mut events = Events::default();
            let found: Vec<_> = stream.as_bytes().chunks(size).flat_map(|chunk| events.add(chunk)).collect();
            let found: Vec<_> = found.iter().map(|(id, data)| (&**id, &**data)).collect();
            assert_eq!(found, expected, "in pieces of {size} bytes");
        }
    }

    #[test]
    fn events_that_matter() {
        let event = |domain: &str, before: [bool; 3], after: [bool; 3]| {
            let visibility =
                |[text, user, comment]: [bool; 3]| json!({"text": text, "user": user, "comment": comment});
            withdrawn(
                &json!({
                    "$schema": "/mediawiki/revision/visibility-change/1.1.0",
                    "meta": {"domain": domain, "stream": "mediawiki.revision-visibility-change"},
                    "database": "enwiki", "page_id": 7, "page_namespace": 0, "rev_id": 70,
                    "visibility": visibility(after),
                    "prior_state": {"visibility": visibility(before)},
                })
                .to_string(),
            )
        };
        let all = [true; 3];
        let page = |wiki: &str| Some((wiki.to_owned(), 7));
        assert_eq!(event("en.wikipedia.org", all, [false, true, true]), page("en"));
        assert_eq!(event("zh-yue.wikipedia.org", all, [true, false, true]), page("zh-yue"));
        assert_eq!(event("en.wikipedia.org", [false, true, true], all), page("en"), "public again");
        assert_eq!(event("en.wikipedia.org", all, [true, true, false]), None, "only the comment");
        for domain in ["en.wiktionary.org", "commons.wikimedia.org", "canary", "../x.wikipedia.org"] {
            assert_eq!(event(domain, all, [false; 3]), None, "{domain}");
        }

        let deleted = json!({"meta": {"domain": "de.wikipedia.org"}, "page_id": 8, "rev_count": 3});
        assert_eq!(withdrawn(&deleted.to_string()), Some(("de".to_owned(), 8)));
        for nonsense in ["", "{", "[]", "{\"meta\": {\"domain\": \"de.wikipedia.org\"}}"] {
            assert_eq!(withdrawn(nonsense), None);
        }
    }

    #[test]
    fn places_survive() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("new/mediawiki.page-delete.json");
        assert!(Place::load(&path).is_none());
        for id in ["[{\"topic\":\"a\",\"timestamp\":1}]", "2"] {
            Place { since: 1, seen: 2, id: id.to_owned() }.save(&path).unwrap();
            let place = Place::load(&path).unwrap();
            assert_eq!((place.since, place.seen, &*place.id), (1, 2, id));
        }
        std::fs::write(&path, "{").unwrap();
        assert!(Place::load(&path).is_none());
    }
}
