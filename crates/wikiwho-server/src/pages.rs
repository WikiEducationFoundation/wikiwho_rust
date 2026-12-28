//! Analysed pages, kept up to date.
//!
//! When somebody asks for a revision that we do not know, a job is started that
//! fetches and analyses everything up to there. It goes on even if nobody waits
//! for it any longer, and there is only one at a time for each page.

use std::collections::{HashMap, VecDeque};
use std::pin::pin;
use std::sync::{Arc, Mutex};
use std::time::{Instant, SystemTime};

use axum::http::StatusCode;
use futures_util::StreamExt;
use tokio::sync::{Semaphore, watch};
use tokio::task::{JoinError, JoinSet, spawn_blocking};
use tracing::{info, warn};
use wikiwho_attribute::{Analyzer, Editor, Lists, NewRevision, Page};
use wikiwho_mwclient::{Client, Listing, Order, PageInfo, RevisionInfo};
use wikiwho_storage::Store;

use crate::cache::{Cache, lock};
use crate::question::LARGEST_WINDOW;
use crate::supply::{self, Rest, Source, supply};

/// Jobs that run at the same time. Some need a lot of memory.
const JOBS: usize = 32;
/// Jobs that run or wait. Whoever wants another one is turned away.
const MOST_JOBS: usize = 1000;
/// `window=full` is refused for pages with more revisions than this.
pub const LONGEST: usize = 10_000;
/// If only what was written since a certain time matters, look at so many older
/// revisions as well. Otherwise, whoever restores what was deleted shortly before
/// that time would be taken for its author.
const BEFORE: usize = 20;
/// Give up if there are more tokens in the history of a page. No article comes
/// close to this, but somebody could try.
const MOST_TOKENS: usize = 30_000_000;

#[derive(Debug, Clone, thiserror::Error)]
pub enum Error {
    #[error("there is no such page")]
    NoPage,
    #[error("there is no revision {0} of this page")]
    NoRevision(u64),
    #[error("there are too many revisions")]
    TooLong,
    #[error("the page has more than {MOST_TOKENS} tokens")]
    TooLarge,
    #[error("there are too many jobs")]
    Busy,
    #[error(transparent)]
    MediaWiki(Arc<wikiwho_mwclient::Error>),
    #[error("something went wrong here: {0}")]
    Bug(Arc<JoinError>),
}

impl Error {
    /// Is it likely that the next one who asks is going to have more luck?
    pub fn is_temporary(&self) -> bool {
        use wikiwho_mwclient::Error::Status;
        match self {
            Self::Busy => true,
            Self::MediaWiki(error) => matches!(**error, Status(StatusCode::TOO_MANY_REQUESTS)),
            _ => false,
        }
    }
}

impl From<wikiwho_mwclient::Error> for Error {
    fn from(error: wikiwho_mwclient::Error) -> Self {
        Self::MediaWiki(Arc::new(error))
    }
}

impl From<JoinError> for Error {
    fn from(error: JoinError) -> Self {
        Self::Bug(Arc::new(error))
    }
}

pub struct Wiki {
    /// The language, for Wikipedia.
    pub code: String,
    pub client: Client,
    pub text_requests: usize,
}

/// A page that somebody asked for.
#[derive(Debug, Clone)]
pub struct Found {
    pub info: PageInfo,
    /// The latest revisions, newest first, if we got them along the way.
    pub recent: Listing,
    /// When we asked for this.
    pub since: SystemTime,
}

impl Found {
    /// Is this certainly a revision of the page?
    pub fn lists(&self, rev_id: u64) -> bool {
        self.info.latest == rev_id || self.recent.revisions.iter().any(|revision| revision.id == rev_id)
    }
}

/// Which revisions to analyse.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Scope {
    /// All, and keep the result on disk.
    Stored,
    /// All, but only if there are not too many.
    Full,
    /// Some, of which the last one has this id. If there is none, they go on to
    /// the latest one, and include whatever is added later.
    Part(Start, Option<u64>),
}

/// Where a part of a history begins.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Start {
    /// So many revisions before its end.
    Last(usize),
    /// At this time. It does not matter who wrote what was there before.
    Since(i64),
}

impl Start {
    /// How many of these revisions, newest first, belong to such a part? If the
    /// answer is more than there are, the list has to go on.
    pub fn count(self, revisions: &[RevisionInfo]) -> Result<usize, Error> {
        match self {
            Self::Last(count) => Ok(count),
            Self::Since(time) => {
                let since = revisions.iter().take_while(|revision| revision.timestamp >= time).count();
                if since > LARGEST_WINDOW { Err(Error::TooLong) } else { Ok(since + BEFORE) }
            }
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
struct Key {
    wiki: String,
    page_id: u64,
    scope: Scope,
    /// Other pages follow other rules, and a page can become an article.
    is_article: bool,
}

impl Key {
    fn new(wiki: &Wiki, page: &PageInfo, scope: Scope) -> Self {
        Self { wiki: wiki.code.clone(), page_id: page.id, scope, is_article: page.namespace == 0 }
    }
}

pub struct Analysis {
    pub page: Page,
    /// The last revision that we know of, even if its text is not public.
    pub latest: u64,
    /// Does this begin with the first revision of the page? If not, the text of
    /// the first revision that we have is by unknown editors.
    pub complete: bool,
    /// All of this was public then.
    pub since: SystemTime,
}

impl Analysis {
    fn stored((page, since): (Page, SystemTime)) -> Option<Self> {
        Some(Self { latest: page.revisions.last()?.rev_id, page, complete: true, since })
    }

    pub fn index_of(&self, rev_id: u64) -> Option<usize> {
        self.page.revisions.iter().rposition(|revision| revision.rev_id == rev_id)
    }

    fn covers(&self, rev_id: u64) -> bool {
        self.latest == rev_id || self.index_of(rev_id).is_some()
    }

    /// Roughly, in bytes.
    fn size(&self) -> usize {
        let lists = |lists: &Lists| 4 * (lists.len() + lists.total());
        let page = &self.page;
        page.tokens.total()
            + 4 * page.tokens.len()
            + lists(&page.sentences)
            + lists(&page.paragraphs)
            + 100 * (page.revisions.len() + page.editors.len() + 1)
    }
}

type Outcome = Result<Arc<Analysis>, Error>;

pub struct Pages {
    store: Store,
    memory: Cache<Key, Arc<Analysis>>,
    /// Where there were too many revisions. There will not be fewer.
    too_long: Cache<Key, ()>,
    /// Where to learn about the outcome of the running jobs.
    jobs: Mutex<HashMap<Key, watch::Receiver<Option<Outcome>>>>,
    limit: Semaphore,
    /// Files are written one after the other.
    writing: tokio::sync::Mutex<()>,
    saves: Mutex<JoinSet<()>>,
    /// Pages of which a part was hidden, and when we were told. This matters only
    /// for what is still being worked on.
    withdrawn: Cache<(String, u64), SystemTime>,
    /// Before this, something could have been hidden without us knowing.
    trusted: Mutex<SystemTime>,
}

impl Pages {
    /// `memory` is in bytes.
    pub fn new(store: Store, memory: usize) -> Self {
        Self {
            store,
            memory: Cache::new(memory),
            too_long: Cache::new(10_000),
            jobs: Mutex::default(),
            limit: Semaphore::new(JOBS),
            writing: Default::default(),
            saves: Mutex::default(),
            withdrawn: Cache::new(10_000),
            trusted: Mutex::new(SystemTime::UNIX_EPOCH),
        }
    }

    /// Is there an analysis in memory that includes this revision?
    pub fn has(&self, wiki: &Wiki, page: &PageInfo, scope: Scope, rev_id: u64) -> bool {
        self.memory.get(&Key::new(wiki, page, scope)).is_some_and(|analysis| analysis.covers(rev_id))
    }

    /// The analysis of a page that includes the revision `wanted`.
    pub async fn get(
        self: &Arc<Self>,
        wiki: &Arc<Wiki>,
        found: &Found,
        scope: Scope,
        wanted: u64,
    ) -> Outcome {
        let key = Key::new(wiki, &found.info, scope);
        if let Some(known) = self.memory.get(&key).filter(|known| known.covers(wanted)) {
            return Ok(known);
        }
        if self.too_long.get(&key).is_some() {
            return Err(Error::TooLong);
        }
        loop {
            // A running job may not know about the latest revision yet, but one
            // that we start does.
            let (mut job, ours) = self.job(wiki, &key, found, wanted)?;
            let outcome = match job.wait_for(Option::is_some).await {
                Ok(outcome) => outcome.clone(),
                Err(_) => None,
            };
            match outcome {
                Some(Ok(analysis)) if analysis.covers(wanted) => return Ok(analysis),
                Some(Err(error)) => return Err(error),
                _ if ours => return Err(Error::NoRevision(wanted)),
                _ => {}
            }
        }
    }

    /// Wait until everything is on disk.
    pub async fn finish(&self) {
        let mut saves = std::mem::take(&mut *lock(&self.saves));
        while saves.join_next().await.is_some() {}
    }

    /// Something about this page is not public any more. Whoever asks for it next
    /// causes a new analysis. Returns whether there was a file.
    pub async fn forget(self: &Arc<Self>, wiki: &str, page_id: u64) -> bool {
        let is_other = |key: &Key| key.page_id != page_id || key.wiki != wiki;
        let guard = self.writing.lock().await;
        self.withdrawn.insert((wiki.to_owned(), page_id), SystemTime::now(), 1);
        let (this, code) = (self.clone(), wiki.to_owned());
        let removed = spawn_blocking(move || this.store.remove(&code, page_id)).await;
        drop(guard);
        // Nobody else should wait for the outcome of running jobs.
        lock(&self.jobs).retain(|key, _| is_other(key));
        self.memory.retain(|key, _| is_other(key));
        match removed {
            Ok(Ok(removed)) => removed,
            Ok(Err(error)) => {
                warn!("cannot remove {error}");
                false
            }
            Err(error) => {
                warn!("cannot remove page {page_id}: {error}");
                false
            }
        }
    }

    /// Nobody told us what was hidden before this time.
    pub fn distrust(&self, before: SystemTime) {
        {
            let mut trusted = lock(&self.trusted);
            *trusted = before.max(*trusted);
        }
        self.memory.retain(|_, analysis| analysis.since >= before);
    }

    /// Is what was public then still public, as far as we know?
    ///
    /// To keep something, first put it where [`Self::forget`] looks, and then ask
    /// this. In any other order it could slip through.
    pub fn is_public(&self, wiki: &str, page_id: u64, since: SystemTime) -> bool {
        let withdrawn = self.withdrawn.get(&(wiki.to_owned(), page_id));
        since >= *lock(&self.trusted) && withdrawn.is_none_or(|time| since > time)
    }

    fn keep(&self, key: &Key, analysis: &Arc<Analysis>) {
        self.memory.insert(key.clone(), analysis.clone(), analysis.size());
        if !self.is_public(&key.wiki, key.page_id, analysis.since) {
            self.memory.remove(key);
        }
    }

    /// The running job for a page, or else a new one, and whether it is new.
    fn job(
        self: &Arc<Self>,
        wiki: &Arc<Wiki>,
        key: &Key,
        found: &Found,
        wanted: u64,
    ) -> Result<(watch::Receiver<Option<Outcome>>, bool), Error> {
        let mut jobs = lock(&self.jobs);
        if let Some(job) = jobs.get(key) {
            return Ok((job.clone(), false));
        }
        if jobs.len() >= MOST_JOBS {
            return Err(Error::Busy);
        }
        let (sender, receiver) = watch::channel(None);
        jobs.insert(key.clone(), receiver.clone());
        let work = self.clone().update(wiki.clone(), key.clone(), found.clone(), wanted);
        let (this, key, job) = (self.clone(), key.clone(), receiver.clone());
        tokio::spawn(async move {
            // In a task of its own, so that we also get here if it panics.
            let outcome = tokio::spawn(work).await.unwrap_or_else(|error| Err(error.into()));
            if let Err(error) = &outcome {
                warn!("{} {} {:?}: {error}", key.wiki, key.page_id, key.scope);
            }
            {
                let mut jobs = lock(&this.jobs);
                // It could be another one, if the page was forgotten.
                if jobs.get(&key).is_some_and(|other| other.same_channel(&job)) {
                    jobs.remove(&key);
                }
            }
            sender.send_replace(Some(outcome));
        });
        Ok((receiver, true))
    }

    async fn update(self: Arc<Self>, wiki: Arc<Wiki>, key: Key, found: Found, wanted: u64) -> Outcome {
        let _permit = self.limit.acquire().await;
        let known = match self.memory.get(&key) {
            None if key.scope == Scope::Stored => self.load(&key).await,
            known => known,
        };
        if let Some(known) = known.as_ref().filter(|known| known.covers(wanted)) {
            self.keep(&key, known);
            return Ok(known.clone());
        }

        let (start, since) = (Instant::now(), found.since);
        let plan = Plan::new(&wiki.client, &key, found, known).await.inspect_err(|error| {
            if matches!(error, Error::TooLong) {
                self.too_long.insert(key.clone(), (), 1);
            }
        })?;
        let since = plan.known.as_ref().map_or(since, |known| since.min(known.since));
        let mut batches = pin!(supply(wiki, key.page_id, plan.listed, plan.rest));
        let for_work = key.clone();
        let mut work =
            spawn_blocking(move || Work::new(plan.known.as_deref(), plan.complete, &for_work)).await?;
        let mut failure = None;
        while let Some(batch) = batches.next().await {
            match batch {
                Ok(_) if work.analyzer.page().tokens.len() > MOST_TOKENS => failure = Some(Error::TooLarge),
                Ok(batch) => work = spawn_blocking(move || work.add(batch)).await?,
                Err(error) => failure = Some(error),
            }
            if failure.is_some() {
                break;
            }
        }
        // Even if we could not get everything, the next job can go on from here.
        let added = work.added;
        let analysis = Arc::new(work.done(since));
        if added > 0 {
            info!(
                "{} {} {:?}: analysed {added} revisions in {:?}",
                key.wiki,
                key.page_id,
                key.scope,
                start.elapsed()
            );
            self.keep(&key, &analysis);
            if key.scope == Scope::Stored {
                self.save(key, analysis.clone());
            }
        }
        match failure {
            Some(error) => Err(error),
            None => Ok(analysis),
        }
    }

    async fn load(self: &Arc<Self>, key: &Key) -> Option<Arc<Analysis>> {
        let (this, wiki, page_id) = (self.clone(), key.wiki.clone(), key.page_id);
        match spawn_blocking(move || this.store.load(&wiki, page_id)).await {
            Ok(Ok(page)) => {
                let analysis = page.and_then(Analysis::stored);
                analysis.filter(|a| self.is_public(&key.wiki, page_id, a.since)).map(Arc::new)
            }
            // Then we need to start from scratch.
            Ok(Err(error)) => {
                warn!("cannot read {error}");
                None
            }
            Err(error) => {
                warn!("cannot read page {page_id}: {error}");
                None
            }
        }
    }

    fn save(self: &Arc<Self>, key: Key, analysis: Arc<Analysis>) {
        let this = self.clone();
        let mut saves = lock(&self.saves);
        while saves.try_join_next().is_some() {}
        saves.spawn(async move {
            let _guard = this.writing.lock().await;
            // It may have grown while we were waiting.
            let analysis = this.memory.get(&key).unwrap_or(analysis);
            if !this.is_public(&key.wiki, key.page_id, analysis.since) {
                return;
            }
            let that = this.clone();
            match spawn_blocking(move || that.store.save(&key.wiki, key.page_id, &analysis.page)).await {
                Ok(Ok(_)) => {}
                Ok(Err(error)) => warn!("cannot write {error}"),
                Err(error) => warn!("cannot write: {error}"),
            }
        });
    }
}

/// How to bring an analysis up to date.
struct Plan {
    /// What to add to.
    known: Option<Arc<Analysis>>,
    complete: bool,
    /// The revisions to add first,
    listed: Vec<RevisionInfo>,
    /// and then.
    rest: Option<Rest>,
}

impl Plan {
    async fn new(
        client: &Client,
        key: &Key,
        found: Found,
        known: Option<Arc<Analysis>>,
    ) -> Result<Self, Error> {
        let mut recent = found.recent;
        if let Some(known) = known {
            if let Some(plan) = Self::continued(client, key.page_id, &recent, known).await? {
                return Ok(plan);
            }
            info!("{} {}: the history has changed", key.wiki, key.page_id);
        }
        let (start, until) = match key.scope {
            Scope::Stored if recent.next.is_none() && !recent.revisions.is_empty() => {
                (Start::Last(usize::MAX), None)
            }
            Scope::Stored => {
                // Start analysing before we have listed everything.
                return Ok(Self {
                    known: None,
                    complete: true,
                    listed: Vec::new(),
                    rest: Some(Rest::default()),
                });
            }
            Scope::Full => (Start::Last(LONGEST), None),
            Scope::Part(start, until) => (start, until),
        };
        if until.is_some() || recent.revisions.is_empty() {
            recent = client.history(key.page_id, Order::NewestFirst, until, None).await?;
        }
        let Listing { revisions: mut listed, mut next } = recent;
        while listed.len() < start.count(&listed)?
            && let Some(from) = next
        {
            let mut more = client.history(key.page_id, Order::NewestFirst, until, Some(&from)).await?;
            listed.append(&mut more.revisions);
            next = more.next;
        }
        let count = start.count(&listed)?;
        let complete = next.is_none() && listed.len() <= count;
        if key.scope == Scope::Full && !complete {
            return Err(Error::TooLong);
        }
        listed.truncate(count);
        listed.reverse();
        Ok(Self { known: None, complete, listed, rest: None })
    }

    /// Only add what is new. Not possible if somebody removed the last revision
    /// that we know of.
    async fn continued(
        client: &Client,
        page_id: u64,
        recent: &Listing,
        known: Arc<Analysis>,
    ) -> Result<Option<Self>, Error> {
        let from = known.latest;
        let position = |revisions: &[RevisionInfo]| revisions.iter().position(|r| r.id == from);
        let (listed, rest) = if let Some(at) = position(&recent.revisions) {
            (recent.revisions[..at].iter().rev().cloned().collect(), None)
        } else {
            let mut listing = match client.history(page_id, Order::OldestFirst, Some(from), None).await {
                Err(wikiwho_mwclient::Error::Api { code, .. }) if code == "badid" => return Ok(None),
                listing => listing?,
            };
            // Others from the same second can come before.
            let Some(at) = position(&listing.revisions) else { return Ok(None) };
            let rest = listing.next.map(|next| Rest { from: Some(from), next: Some(next) });
            (listing.revisions.split_off(at + 1), rest)
        };
        Ok(Some(Self { complete: known.complete, known: Some(known), listed, rest }))
    }
}

/// An analysis in progress.
struct Work {
    analyzer: Analyzer,
    /// Of the last few revisions.
    texts: VecDeque<(u64, Option<String>)>,
    latest: u64,
    complete: bool,
    is_article: bool,
    /// Earlier editors do not matter.
    since: Option<i64>,
    /// Number of revisions, including those we could not see.
    added: usize,
}

impl Work {
    fn new(known: Option<&Analysis>, complete: bool, key: &Key) -> Self {
        let (analyzer, latest) = match known {
            Some(known) => (Analyzer::resume(known.page.clone()), known.latest),
            None => (Analyzer::new(), 0),
        };
        let since = match key.scope {
            Scope::Part(Start::Since(time), _) => Some(time),
            _ => None,
        };
        let is_article = key.is_article;
        Self { analyzer, texts: VecDeque::new(), latest, complete, is_article, since, added: 0 }
    }

    fn add(mut self, batch: Vec<supply::Revision>) -> Self {
        for supply::Revision { info, source, text } in batch {
            let text = match source {
                Source::MediaWiki => text,
                Source::Earlier(id) => {
                    self.texts.iter().rev().find(|(other, _)| *other == id).and_then(|(_, text)| text.clone())
                }
                Source::Nowhere => None,
            };
            if let Some(text) = text.clone() {
                let RevisionInfo { id: rev_id, timestamp, mut editor, minor_with_comment, .. } = info;
                // The first one is the work of everybody who came before.
                let is_by_many = !self.complete && self.analyzer.page().revisions.is_empty();
                if is_by_many || self.since.is_some_and(|since| timestamp < since) {
                    editor = Editor::default();
                }
                // Whoever empties a sandbox is no vandal.
                let may_delete = minor_with_comment || !self.is_article;
                self.analyzer.push(NewRevision { rev_id, timestamp, editor, may_delete, text });
            }
            self.texts.push_back((info.id, text));
            if self.texts.len() > supply::KEPT {
                self.texts.pop_front();
            }
            self.latest = info.id;
            self.added += 1;
        }
        self
    }

    fn done(self, since: SystemTime) -> Analysis {
        Analysis { page: self.analyzer.into_page(), latest: self.latest, complete: self.complete, since }
    }
}
