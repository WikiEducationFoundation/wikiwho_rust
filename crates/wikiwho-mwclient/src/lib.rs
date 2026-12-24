//! What WikiWho asks of a MediaWiki site: which page is meant, how it came to
//! be, and what it looks like. Only reads, only public data, no login.

#[cfg(feature = "fake")]
pub mod fake;
pub mod time;

use std::collections::HashMap;
use std::sync::{Mutex, PoisonError};
use std::time::{Duration, Instant};

use reqwest::StatusCode;
use reqwest::header::RETRY_AFTER;
use serde::Deserialize;
use tokio::sync::Semaphore;
use tracing::warn;
use wikiwho_attribute::Editor;

/// The API returns the texts of at most this many revisions at once.
pub const MAX_TEXTS: usize = 50;
/// And without the texts, this many revisions.
pub const MAX_REVISIONS: usize = 500;

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("no usable connection to MediaWiki: {0}")]
    Http(#[from] reqwest::Error),
    #[error("MediaWiki answered with {0}")]
    Status(StatusCode),
    #[error("MediaWiki reported the error {code}: {info}")]
    Api { code: String, info: String },
    #[error("MediaWiki's answer makes no sense: {0}")]
    Nonsense(String),
}

pub type Result<T, E = Error> = std::result::Result<T, E>;

/// Ways to refer to a page.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum PageRef {
    /// Redirects are followed.
    Title(String),
    Id(u64),
    /// The page that this revision belongs to.
    Revision(u64),
}

impl PageRef {
    /// Some characters cannot be in a title and would separate several ones.
    fn is_possible(&self) -> bool {
        !matches!(self, PageRef::Title(title) if title.is_empty() || title.contains(['|', '\u{1f}']))
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PageInfo {
    pub id: u64,
    pub namespace: i64,
    /// The full title with spaces, as MediaWiki displays it.
    pub title: String,
    /// The current revision.
    pub latest: u64,
}

/// A revision, but not its text.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RevisionInfo {
    pub id: u64,
    /// In seconds since 1970.
    pub timestamp: i64,
    pub editor: Editor,
    pub minor_with_comment: bool,
    /// In bytes.
    pub size: usize,
    /// The same for all revisions with the same text. MediaWiki may not know.
    pub sha1: Option<String>,
    /// The text is not public.
    pub hidden: bool,
}

/// A part of the history of a page.
#[derive(Debug, Clone, Default)]
pub struct Listing {
    pub revisions: Vec<RevisionInfo>,
    /// Where to continue, if there are more.
    pub next: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Order {
    NewestFirst,
    OldestFirst,
}

/// A revision as readers see it.
#[derive(Debug, Clone)]
pub struct Rendered {
    pub rev_id: u64,
    pub html: String,
}

/// How long to keep trying when the site is busy.
#[derive(Debug, Clone, Copy)]
enum Patience {
    /// Somebody is waiting for the answer.
    Little,
    /// Part of a longer job.
    Much,
}

impl Patience {
    fn limit(self) -> Duration {
        match self {
            Patience::Little => Duration::from_secs(15),
            Patience::Much => LONGEST_WAIT,
        }
    }
}

/// If the site says how long to wait, we do so for up to this time, even if
/// somebody is waiting for the answer. Whoever does not want that has to use a
/// timeout.
const LONGEST_WAIT: Duration = Duration::from_secs(300);

/// Connection to the API of one wiki.
#[derive(Debug)]
pub struct Client {
    http: reqwest::Client,
    api_url: String,
    /// Limits simultaneous requests for texts. Those are large, and a single
    /// page can need hundreds.
    text_requests: Semaphore,
    /// The site has a limit for all of our requests together, and said that we
    /// should wait until then.
    quiet_until: Mutex<Option<Instant>>,
}

impl Client {
    /// `http` should have a user agent that says who to contact.
    pub fn new(http: reqwest::Client, api_url: impl Into<String>, text_requests: usize) -> Self {
        Self {
            http,
            api_url: api_url.into(),
            text_requests: Semaphore::new(text_requests),
            quiet_until: Mutex::default(),
        }
    }

    /// Find a page, along with up to `recent` of its latest revisions (newest
    /// first). If it is given by a revision, there are none, and the text of that
    /// revision must be public.
    pub async fn look_up(&self, page: &PageRef, recent: usize) -> Result<Option<(PageInfo, Listing)>> {
        if !page.is_possible() {
            return Ok(None);
        }
        let limit = recent.clamp(1, MAX_REVISIONS).to_string();
        let mut query = vec![("prop", "info|revisions"), ("rvprop", REVISION_INFO), ("rvlimit", &limit)];
        let id;
        match page {
            PageRef::Title(title) => query.extend([("titles", title.as_str()), ("redirects", "1")]),
            PageRef::Id(page_id) => {
                id = page_id.to_string();
                query.push(("pageids", &id));
            }
            PageRef::Revision(rev_id) => {
                id = rev_id.to_string();
                query = vec![("prop", "info|revisions"), ("rvprop", "ids|sha1"), ("revids", &id)];
            }
        }
        let answer = self.query(&query, Patience::Little).await?;
        let next = answer.next();
        let Some(found) = answer.query.pages.into_iter().next() else { return Ok(None) };
        let (Some(id), Some(latest)) = (found.pageid, found.lastrevid) else { return Ok(None) };
        let info = PageInfo { id, namespace: found.ns, title: found.title, latest };
        if let PageRef::Revision(_) = page {
            let is_hidden = found.revisions.iter().any(|revision| revision.sha1hidden);
            return Ok((!is_hidden).then(|| (info, Listing::default())));
        }
        let revisions = found.revisions.iter().map(RawRevision::info).collect::<Result<_>>()?;
        Ok(Some((info, Listing { revisions, next })))
    }

    /// Up to [`MAX_REVISIONS`] revisions of a page, beginning at either end or
    /// with the revision `from`, or continuing a previous listing.
    pub async fn history(
        &self,
        page_id: u64,
        order: Order,
        from: Option<u64>,
        next: Option<&str>,
    ) -> Result<Listing> {
        let (page_id, from) = (page_id.to_string(), from.map(|id| id.to_string()));
        let mut query = vec![
            ("prop", "revisions"),
            ("rvprop", REVISION_INFO),
            ("rvlimit", "max"),
            ("rvdir", if order == Order::NewestFirst { "older" } else { "newer" }),
            ("pageids", &page_id),
        ];
        query.extend(from.as_deref().map(|from| ("rvstartid", from)));
        query.extend(next.map(|next| ("rvcontinue", next)));
        let answer = self.query(&query, Patience::Much).await?;
        let next = answer.next();
        let revisions = answer.query.pages.iter().flat_map(|page| &page.revisions);
        Ok(Listing { revisions: revisions.map(RawRevision::info).collect::<Result<_>>()?, next })
    }

    /// The texts of some revisions; `None` for those which are not public.
    pub async fn texts(&self, rev_ids: &[u64]) -> Result<HashMap<u64, Option<String>>> {
        let _permit = self.text_requests.acquire().await;
        let mut texts = HashMap::with_capacity(rev_ids.len());
        let mut missing = rev_ids.to_vec();
        let mut pause = Duration::from_millis(500);
        while !missing.is_empty() {
            let some = &missing[..missing.len().min(MAX_TEXTS)];
            let ids = some.iter().map(u64::to_string).collect::<Vec<_>>().join("|");
            let query =
                [("prop", "revisions"), ("rvprop", "ids|content"), ("rvslots", "main"), ("revids", &ids)];
            let answer = self.query(&query, Patience::Much).await?;
            // An answer that would get too large ends early.
            let complete = answer.next().is_none();
            for revision in answer.query.pages.into_iter().flat_map(|page| page.revisions) {
                texts.insert(revision.revid, revision.slots.main.content);
            }
            let before = missing.len();
            missing.retain(|id| !texts.contains_key(id));
            if complete && before - missing.len() < before.min(MAX_TEXTS) || missing.len() == before {
                // There are many copies of the database, and we got one that has
                // not heard of these revisions yet. Or they were just deleted.
                if pause > Duration::from_secs(4) {
                    return Err(Error::Nonsense(format!("no revisions {missing:?}")));
                }
                tokio::time::sleep(pause).await;
                pause *= 2;
            }
        }
        Ok(texts)
    }

    /// The HTML of a page or revision. MediaWiki has this at hand if somebody
    /// looked at the page lately.
    pub async fn render(&self, page: &PageRef) -> Result<Option<Rendered>> {
        if !page.is_possible() {
            return Ok(None);
        }
        let id;
        let mut parameters = match page {
            PageRef::Title(title) => vec![("page", title.as_str()), ("redirects", "1")],
            PageRef::Id(page_id) => {
                id = page_id.to_string();
                vec![("pageid", id.as_str())]
            }
            PageRef::Revision(rev_id) => {
                id = rev_id.to_string();
                vec![("oldid", id.as_str())]
            }
        };
        parameters.extend([("action", "parse"), ("prop", "text|revid"), ("disablelimitreport", "1")]);
        let answer = match self.request(&parameters, Patience::Little).await {
            Err(Error::Api { code, .. }) if NOT_THERE.contains(&code.as_str()) => return Ok(None),
            other => other?,
        };
        let parse: RawParse = serde_json::from_slice(&answer).map_err(nonsense)?;
        Ok(Some(Rendered { rev_id: parse.parse.revid, html: parse.parse.text }))
    }

    async fn query(&self, parameters: &[(&str, &str)], patience: Patience) -> Result<Answer> {
        let parameters = [parameters, &[("action", "query")]].concat();
        let answer = self.request(&parameters, patience).await?;
        serde_json::from_slice(&answer).map_err(nonsense)
    }

    /// Send a request, again if necessary, and check the answer for errors.
    async fn request(&self, parameters: &[(&str, &str)], patience: Patience) -> Result<Vec<u8>> {
        let parameters = [parameters, &[("format", "json"), ("formatversion", "2")]].concat();
        let mut waited = Duration::ZERO;
        let mut pause = Duration::from_millis(500);
        loop {
            let (error, told) = match self.quiet_time() {
                Some(time) => (Error::Status(StatusCode::TOO_MANY_REQUESTS), Some(time)),
                None => match self.send(&parameters).await {
                    Ok(answer) => return Ok(answer),
                    Err(failure) => failure,
                },
            };
            let wait = told.unwrap_or(pause).max(pause);
            let limit = match error {
                Error::Status(StatusCode::TOO_MANY_REQUESTS) if told.is_some() => LONGEST_WAIT,
                _ => patience.limit(),
            };
            if !is_temporary(&error) || waited + wait > limit {
                return Err(error);
            }
            tokio::time::sleep(wait).await;
            waited += wait;
            pause *= 2;
        }
    }

    /// Send a request once. An error comes with the time to wait, if the site
    /// tells us.
    async fn send(&self, parameters: &[(&str, &str)]) -> Result<Vec<u8>, (Error, Option<Duration>)> {
        let long = parameters.iter().map(|(_, value)| value.len()).sum::<usize>() > 4000;
        let request = if long {
            self.http.post(&self.api_url).form(parameters)
        } else {
            self.http.get(&self.api_url).query(parameters)
        };
        let failure = |error: reqwest::Error| (error.into(), None);
        let response = request.send().await.map_err(failure)?;
        let status = response.status();
        if status.is_success() {
            let failed = response.headers().contains_key("mediawiki-api-error");
            let body = response.bytes().await.map_err(failure)?;
            return if failed { Err((api_error(&body), None)) } else { Ok(body.into()) };
        }
        let told = response.headers().get(RETRY_AFTER).and_then(|value| value.to_str().ok()?.parse().ok());
        let told = told.map(Duration::from_secs);
        if let Some(time) = told.filter(|_| status == StatusCode::TOO_MANY_REQUESTS) {
            warn!("{}: too many requests, have to wait for {time:?}", self.api_url);
            *self.quiet_until.lock().unwrap_or_else(PoisonError::into_inner) =
                Some(Instant::now() + time.min(LONGEST_WAIT));
        }
        Err((Error::Status(status), told))
    }

    /// How long nobody should ask for anything.
    fn quiet_time(&self) -> Option<Duration> {
        let until = *self.quiet_until.lock().unwrap_or_else(PoisonError::into_inner);
        until?.checked_duration_since(Instant::now()).filter(|time| !time.is_zero())
    }
}

const REVISION_INFO: &str = "ids|timestamp|user|userid|comment|flags|size|sha1";

/// Errors that say that there is nothing to see. The last one is for revisions
/// that are hidden.
const NOT_THERE: [&str; 6] =
    ["missingtitle", "invalidtitle", "nosuchrevid", "nosuchpageid", "pagecannotexist", "permissiondenied"];

fn nonsense(error: serde_json::Error) -> Error {
    Error::Nonsense(error.to_string())
}

fn api_error(body: &[u8]) -> Error {
    #[derive(Deserialize)]
    struct Report {
        error: Details,
    }
    #[derive(Deserialize)]
    struct Details {
        code: String,
        #[serde(default)]
        info: String,
    }
    match serde_json::from_slice::<Report>(body) {
        Ok(Report { error: Details { code, info } }) => Error::Api { code, info },
        Err(error) => nonsense(error),
    }
}

fn is_temporary(error: &Error) -> bool {
    match error {
        Error::Http(error) => !error.is_builder() && !error.is_redirect(),
        Error::Status(status) => status.is_server_error() || *status == StatusCode::TOO_MANY_REQUESTS,
        Error::Api { code, .. } => {
            code == "ratelimited" || code == "maxlag" || code.starts_with("internal_api_error")
        }
        Error::Nonsense(_) => false,
    }
}

#[derive(Deserialize)]
struct Answer {
    #[serde(default)]
    query: RawQuery,
    #[serde(default, rename = "continue")]
    next: Option<RawContinue>,
}

impl Answer {
    fn next(&self) -> Option<String> {
        self.next.as_ref()?.rvcontinue.clone()
    }
}

#[derive(Deserialize)]
struct RawContinue {
    rvcontinue: Option<String>,
}

#[derive(Deserialize, Default)]
struct RawQuery {
    #[serde(default)]
    pages: Vec<RawPage>,
}

#[derive(Deserialize)]
struct RawPage {
    pageid: Option<u64>,
    #[serde(default)]
    ns: i64,
    #[serde(default)]
    title: String,
    lastrevid: Option<u64>,
    #[serde(default)]
    revisions: Vec<RawRevision>,
}

#[derive(Deserialize)]
struct RawRevision {
    revid: u64,
    #[serde(default)]
    timestamp: String,
    userid: Option<u64>,
    #[serde(default)]
    user: String,
    #[serde(default)]
    minor: bool,
    #[serde(default)]
    comment: String,
    #[serde(default)]
    size: usize,
    #[serde(default)]
    sha1: String,
    #[serde(default)]
    sha1hidden: bool,
    #[serde(default)]
    slots: RawSlots,
}

#[derive(Deserialize, Default)]
struct RawSlots {
    #[serde(default)]
    main: RawSlot,
}

#[derive(Deserialize, Default)]
struct RawSlot {
    content: Option<String>,
}

#[derive(Deserialize)]
struct RawParse {
    parse: RawParsed,
}

#[derive(Deserialize)]
struct RawParsed {
    #[serde(default)]
    revid: u64,
    text: String,
}

impl RawRevision {
    fn info(&self) -> Result<RevisionInfo> {
        Ok(RevisionInfo {
            id: self.revid,
            timestamp: time::parse(&self.timestamp)
                .ok_or_else(|| Error::Nonsense(format!("timestamp {:?}", self.timestamp)))?,
            editor: Editor { user_id: self.userid, name: self.user.clone() },
            minor_with_comment: self.minor && !self.comment.is_empty(),
            size: self.size,
            sha1: Some(self.sha1.clone()).filter(|sha1| !sha1.is_empty()),
            hidden: self.sha1hidden,
        })
    }
}
