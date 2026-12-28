//! From question to answer.

use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering::Relaxed};
use std::time::{Duration, Instant, SystemTime};

use axum::body::Bytes;
use axum::http::StatusCode;
use reqwest::redirect::Policy;
use serde_json::{Value, json};
use tokio::task::{JoinSet, spawn_blocking};
use tokio::time::timeout;
use tracing::info;
use wikiwho_mwclient::{Client, MAX_REVISIONS, PageRef};
use wikiwho_storage::Store;

use crate::answers::{self, Properties};
use crate::cache::Cache;
use crate::config::Config;
use crate::http::compress;
use crate::pages::{Analysis, Error, Found, LONGEST, Pages, Scope, Start, Wiki};
use crate::question::{Kind, Question, Window};

/// Without a given window, analyse so many revisions of pages that are not
/// articles.
const WINDOW: usize = 500;
/// Of a page that we know, list so many revisions. A few of them may be new.
const RECENT: usize = 20;
/// How long an answer is good for if it is about a certain revision,
const FRESH: Duration = Duration::from_secs(600);
/// or about whatever is the latest one.
const FRESH_LATEST: Duration = Duration::from_secs(10);

pub struct App {
    pub config: Config,
    pub(crate) http: reqwest::Client,
    wikis: Cache<String, Arc<Wiki>>,
    pages: Arc<Pages>,
    /// What people asked about before.
    known: Cache<(String, PageRef), ()>,
    /// Successful answers.
    answers: Cache<Question, Answer>,
}

#[derive(Clone)]
struct Answer {
    /// Compressed JSON.
    body: Bytes,
    made: Instant,
    page_id: u64,
    /// All of this was public then.
    since: SystemTime,
}

pub struct Reply {
    pub status: StatusCode,
    /// Compressed JSON.
    pub body: Bytes,
    /// Did we have the answer already?
    pub repeated: bool,
}

impl Reply {
    fn new(status: StatusCode, json: &Value) -> Self {
        Self { status, body: compress(json.to_string().as_bytes()), repeated: false }
    }
}

/// What an answer is about.
struct Subject {
    wiki: Arc<Wiki>,
    found: Found,
    scope: Scope,
    analysis: Arc<Analysis>,
    rev_id: u64,
}

impl Subject {
    fn into_answer(self, make: impl FnOnce(&Self) -> Vec<u8>) -> Answer {
        let body = compress(&make(&self));
        let since = self.found.since.min(self.analysis.since);
        Answer { body, made: Instant::now(), page_id: self.found.info.id, since }
    }

    /// The index of the revision, or `None` if it was rejected as vandalism.
    fn index(&self) -> Result<Option<usize>, Error> {
        let index = self.analysis.index_of(self.rev_id).ok_or(Error::NoRevision(self.rev_id))?;
        Ok(Some(index).filter(|&index| self.analysis.page.revisions[index].change.is_some()))
    }
}

impl App {
    pub fn new(config: Config) -> reqwest::Result<Arc<Self>> {
        let http = reqwest::Client::builder()
            .user_agent(&config.user_agent)
            .connect_timeout(Duration::from_secs(10))
            .timeout(Duration::from_secs(90))
            // Some wikis have other names, too. We want to use only one.
            .redirect(Policy::none())
            .build()?;
        Ok(Arc::new(Self {
            http,
            wikis: Cache::new(1000),
            pages: Arc::new(Pages::new(Store::new(&config.storage), config.memory)),
            known: Cache::new(100_000),
            answers: Cache::new(config.memory),
            config,
        }))
    }

    /// Wait until everything is on disk.
    pub async fn finish(&self) {
        self.pages.finish().await;
    }

    pub async fn answer(&self, question: &Question) -> Reply {
        let limit = if question.rev_id.is_some() { FRESH } else { FRESH_LATEST };
        if let Some(answer) = self.answers.get(question).filter(|answer| answer.made.elapsed() < limit) {
            return Reply { status: StatusCode::OK, body: answer.body, repeated: true };
        }
        let result = match (question.kind, &question.page) {
            (Kind::RevContent(properties), _) => self.rev_content(question, properties).await,
            (Kind::WhoColor, PageRef::Title(title)) => self.whocolor(question, title).await,
            (Kind::WhoColor, _) => Err(Error::NoPage),
        };
        result.unwrap_or_else(|error| refusal(question, &error))
    }

    /// Send this, now and if somebody asks again.
    fn success(&self, question: &Question, answer: Answer) -> Reply {
        let Answer { body, page_id, since, .. } = answer.clone();
        // In addition to the text, there is some overhead.
        self.answers.insert(question.clone(), answer, body.len() + 500);
        if !self.pages.is_public(&question.wiki, page_id, since) {
            self.answers.remove(question);
        }
        Reply { status: StatusCode::OK, body, repeated: false }
    }

    /// Something about this page is not public any more.
    pub(crate) async fn forget(&self, wiki: &str, page_id: u64) {
        if self.pages.forget(wiki, page_id).await {
            info!("{wiki} {page_id}: forgotten");
        }
        self.answers.retain(|question, answer| answer.page_id != page_id || question.wiki != wiki);
    }

    /// Nobody told us what was hidden before this time.
    pub(crate) fn distrust(&self, before: SystemTime) {
        self.pages.distrust(before);
        self.answers.retain(|_, answer| answer.since >= before);
    }

    async fn rev_content(&self, question: &Question, properties: Properties) -> Result<Reply, Error> {
        let patience = self.config.data_patience;
        let Ok(subject) = timeout(patience, self.subject(question, &AtomicU64::new(0))).await else {
            let message = format!(
                "Process took more than {} seconds. Requested data will be available soon (Max {} seconds). \
                 Please try again later.",
                patience.as_secs(),
                patience.as_secs() + 60,
            );
            return Ok(Reply::new(StatusCode::REQUEST_TIMEOUT, &json!({ "Info": message })));
        };
        let subject = subject?;
        let index = subject.index()?.ok_or(Error::NoRevision(subject.rev_id))?;
        let answer = spawn_blocking(move || {
            subject.into_answer(|Subject { found, scope, analysis, .. }| {
                answers::rev_content(&found.info, analysis, *scope, index, properties)
            })
        });
        Ok(self.success(question, answer.await?))
    }

    async fn whocolor(&self, question: &Question, title: &str) -> Result<Reply, Error> {
        let rev_id = AtomicU64::new(question.rev_id.unwrap_or(0));
        let work = async {
            // MediaWiki needs some time for the HTML, so ask for it right away.
            let mut rendering = JoinSet::new();
            let wiki = self.wiki(&question.wiki);
            let page = question.rev_id.map_or_else(|| question.page.clone(), PageRef::Revision);
            rendering.spawn(async move { wiki.client.render(&page).await });

            let mut subject = self.subject(question, &rev_id).await?;
            if subject.index()?.is_none() {
                return Ok(None);
            }
            let rendered = match rendering.join_next().await {
                Some(rendered) => rendered??,
                None => None,
            };
            let Some(rendered) = rendered else { return Err(Error::NoRevision(subject.rev_id)) };
            if rendered.rev_id != subject.rev_id {
                // Somebody was faster than us. Take what we have in HTML.
                subject.rev_id = rendered.rev_id;
                rev_id.store(rendered.rev_id, Relaxed);
                let Subject { wiki, found, scope, .. } = &subject;
                subject.analysis = self.pages.get(wiki, found, *scope, rendered.rev_id).await?;
            }
            let Some(index) = subject.index()? else { return Ok(None) };
            let title = title.to_owned();
            let answer = spawn_blocking(move || {
                subject.into_answer(|Subject { found, scope, analysis, .. }| {
                    answers::whocolor(&found.info, analysis, *scope, index, &rendered.html, &title)
                })
            });
            Ok(Some(answer.await?))
        };
        let result = timeout(self.config.color_patience, work).await;
        let rev_id = Some(rev_id.load(Relaxed)).filter(|&id| id != 0);
        let info = match result {
            Ok(Ok(Some(answer))) => return Ok(self.success(question, answer)),
            Ok(Ok(None)) => {
                let rev_id = rev_id.unwrap_or(0);
                format!("Requested revision ({rev_id}) is detected as vandalism by WikiWho.")
            }
            Ok(Err(error)) if !error.is_temporary() => return Err(error),
            // Clients know that they should ask again after this.
            Err(_) | Ok(Err(_)) => "Requested data is not currently available in WikiWho database. \
                                    It will be available soon."
                .to_owned(),
        };
        let answer = json!({"info": info, "success": false, "rev_id": rev_id, "page_title": title});
        Ok(Reply::new(StatusCode::OK, &answer))
    }

    fn wiki(&self, code: &str) -> Arc<Wiki> {
        let code = code.to_owned();
        self.wikis.get(&code).unwrap_or_else(|| {
            let text_requests = self.config.text_requests;
            let url = self.config.api_url.replace("{lang}", &code);
            let client = Client::new(self.http.clone(), url, text_requests);
            let wiki = Arc::new(Wiki { code: code.clone(), client, text_requests });
            self.wikis.insert(code, wiki.clone(), 1);
            wiki
        })
    }

    /// Find out what the question is about, and analyse the page if necessary.
    /// Tells the id of the revision as soon as it is known.
    async fn subject(&self, question: &Question, seen: &AtomicU64) -> Result<Subject, Error> {
        let wiki = self.wiki(&question.wiki);
        let found = self.find(&wiki.client, question).await?;
        let rev_id = question.rev_id.unwrap_or(found.info.latest);
        seen.store(rev_id, Relaxed);
        let mut scope = self.scope(question.window, &wiki, &found, rev_id);
        let mut analysis = self.pages.get(&wiki, &found, scope, rev_id).await;
        if let (Some(Window::Since(_)), Err(Error::TooLong)) = (question.window, &analysis) {
            // That much is worth keeping on disk, so do as usual.
            scope = self.scope(None, &wiki, &found, rev_id);
            analysis = self.pages.get(&wiki, &found, scope, rev_id).await;
        }
        let analysis = analysis?;
        self.known.insert((question.wiki.clone(), question.page.clone()), (), 1);
        Ok(Subject { wiki, found, scope, analysis, rev_id })
    }

    /// Titles are looked up along with the latest revisions. For most pages that
    /// is all we need to know before fetching texts.
    async fn find(&self, client: &Client, question: &Question) -> Result<Found, Error> {
        let page = &question.page;
        let since = SystemTime::now();
        let mut found = None;
        if !matches!(page, PageRef::Revision(_)) {
            let known = self.known.get(&(question.wiki.clone(), page.clone())).is_some();
            let looked_up = client.look_up(page, if known { RECENT } else { MAX_REVISIONS }).await?;
            found = looked_up.map(|(info, recent)| Found { info, recent, since });
        }
        let Some(rev_id) = question.rev_id else { return found.ok_or(Error::NoPage) };
        // The revision tells which page is meant. It can be an old one of the
        // page with this title, or the page can have a new title.
        if let Some(found) = found.take_if(|found| found.lists(rev_id)) {
            // We may know the text from before.
            let is_hidden = found.recent.revisions.iter().any(|r| r.id == rev_id && r.hidden);
            return if is_hidden { Err(Error::NoRevision(rev_id)) } else { Ok(found) };
        }
        let Some((info, recent)) = client.look_up(&PageRef::Revision(rev_id), 0).await? else {
            return Err(Error::NoRevision(rev_id));
        };
        Ok(found.filter(|found| found.info == info).unwrap_or(Found { info, recent, since }))
    }

    fn scope(&self, window: Option<Window>, wiki: &Wiki, found: &Found, rev_id: u64) -> Scope {
        let start = match (window, found.info.namespace) {
            (None, 0) => return Scope::Stored,
            (Some(Window::Full), _) => return Scope::Full,
            (Some(Window::Revisions(size)), _) => Start::Last(size),
            (Some(Window::Since(time)), _) => Start::Since(time),
            (None, _) => Start::Last(WINDOW),
        };
        let recent = &found.recent.revisions;
        let is_recent = |count| recent.iter().take(count).any(|revision| revision.id == rev_id);
        let up_to_now = Scope::Part(start, None);
        if rev_id == found.info.latest
            || start.count(recent).is_ok_and(is_recent)
            || self.pages.has(wiki, &found.info, up_to_now, rev_id)
        {
            up_to_now
        } else {
            Scope::Part(start, Some(rev_id))
        }
    }
}

/// Tell why there is no answer, in the words of the original.
fn refusal(question: &Question, error: &Error) -> Reply {
    let page = match &question.page {
        PageRef::Title(title) => title.clone(),
        PageRef::Id(id) | PageRef::Revision(id) => id.to_string(),
    };
    let is_whocolor = question.kind == Kind::WhoColor;
    let (status, message) = match error {
        Error::NoPage => (
            StatusCode::BAD_REQUEST,
            format!(
                "The article ({page}) you are trying to request does not exist in {} Wikipedia.",
                question.wiki
            ),
        ),
        Error::NoRevision(id) if is_whocolor => (
            StatusCode::BAD_REQUEST,
            format!("The revision ({id}) you are trying to request does not exist!"),
        ),
        Error::NoRevision(id) => {
            (StatusCode::BAD_REQUEST, format!("Revision ID ({id}) does not exist or is spam or deleted!"))
        }
        Error::TooLong => (
            StatusCode::BAD_REQUEST,
            format!("The article ({page}) has more than {LONGEST} revisions. Please choose a window."),
        ),
        Error::TooLarge => {
            (StatusCode::BAD_REQUEST, format!("The history of the article ({page}) is too large."))
        }
        Error::MediaWiki(error) => {
            let message = match &**error {
                wikiwho_mwclient::Error::Status(StatusCode::TOO_MANY_REQUESTS) => {
                    "Wikipedia API rate limit reached. Please try again later.".to_owned()
                }
                wikiwho_mwclient::Error::Api { code, info } => {
                    format!("Wikipedia API returned the following error:{code}: {info}")
                }
                _ => "HTTP Response error from Wikipedia! Please try again later.".to_owned(),
            };
            (StatusCode::SERVICE_UNAVAILABLE, message)
        }
        Error::Busy => {
            (StatusCode::SERVICE_UNAVAILABLE, "There is too much to do. Please try again later.".to_owned())
        }
        Error::Bug(_) => (StatusCode::INTERNAL_SERVER_ERROR, "Something went wrong on our side.".to_owned()),
    };
    let json = if is_whocolor {
        // As text, because that is how the original got it.
        let rev_id = question.rev_id.map(|id| id.to_string());
        json!({"error": message, "success": false, "rev_id": rev_id, "page_title": page})
    } else {
        json!({ "Error": message })
    };
    Reply::new(status, &json)
}
