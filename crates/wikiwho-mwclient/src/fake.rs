//! A small imitation of the MediaWiki API that keeps its pages in memory.

use std::collections::HashMap;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use axum::extract::{Form, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use axum::routing::get;
use axum::{Json, Router};
use serde_json::{Value, json};

use crate::time;

type Parameters = HashMap<String, String>;

#[derive(Debug, Clone, Default)]
pub struct Page {
    pub id: u64,
    pub namespace: i64,
    pub title: String,
    pub redirect_to: Option<String>,
    /// Oldest first.
    pub revisions: Vec<Revision>,
}

#[derive(Debug, Clone, Default)]
pub struct Revision {
    pub id: u64,
    pub timestamp: i64,
    /// `None` if hidden. Anonymous editors have the id zero.
    pub user: Option<(u64, String)>,
    pub comment: String,
    pub minor: bool,
    /// `None` if hidden.
    pub text: Option<String>,
}

pub struct Wiki {
    pages: Mutex<Vec<Page>>,
    /// Turns wikitext into HTML.
    pub render: fn(&str) -> String,
    /// Duration of each request, and in addition of each that needs rendering.
    pub delay: (Duration, Duration),
    /// No answer contains more bytes of text than this, except for a single one.
    pub max_answer: usize,
    /// So many requests are turned away,
    pub busy: AtomicUsize,
    /// and told to come back after this many seconds.
    pub retry_after: u64,
    log: Mutex<Vec<Parameters>>,
}

impl Default for Wiki {
    fn default() -> Self {
        Self {
            pages: Mutex::default(),
            render: |text| format!("<div class=\"mw-parser-output\"><p>{text}\n</p></div>"),
            delay: Default::default(),
            max_answer: 12_000_000,
            busy: AtomicUsize::new(0),
            retry_after: 0,
            log: Mutex::default(),
        }
    }
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

impl Wiki {
    /// Listen on a free local port. Returns the URL of the API.
    pub async fn serve(self: &Arc<Self>) -> std::io::Result<String> {
        self.serve_at("127.0.0.1:0").await
    }

    pub async fn serve_at(self: &Arc<Self>, address: &str) -> std::io::Result<String> {
        let listener = tokio::net::TcpListener::bind(address).await?;
        let url = format!("http://{}/w/api.php", listener.local_addr()?);
        let app = Router::new().route("/w/api.php", get(answer).post(answer)).with_state(self.clone());
        tokio::spawn(async move { axum::serve(listener, app).await });
        Ok(url)
    }

    pub fn add(&self, page: Page) {
        lock(&self.pages).push(page);
    }

    /// Change the page with this id.
    pub fn edit(&self, id: u64, change: impl FnOnce(&mut Page)) {
        if let Some(page) = lock(&self.pages).iter_mut().find(|page| page.id == id) {
            change(page);
        }
    }

    pub fn delete(&self, id: u64) {
        lock(&self.pages).retain(|page| page.id != id);
    }

    /// The requests since the last time this was called.
    pub fn take_log(&self) -> Vec<Parameters> {
        std::mem::take(&mut lock(&self.log))
    }

    fn by_title(&self, title: &str, follow: bool) -> Option<Page> {
        let title = title.replace('_', " ");
        let page = lock(&self.pages).iter().find(|page| page.title == title).cloned()?;
        match &page.redirect_to {
            Some(target) if follow => self.by_title(target, false),
            _ => Some(page),
        }
    }

    fn by_id(&self, id: u64) -> Option<Page> {
        lock(&self.pages).iter().find(|page| page.id == id).cloned()
    }

    fn by_revision(&self, id: u64) -> Option<Page> {
        lock(&self.pages).iter().find(|page| page.revisions.iter().any(|r| r.id == id)).cloned()
    }

    fn query(&self, p: &Parameters) -> Value {
        let get = |name: &str| p.get(name).map_or("", String::as_str);
        let number = |name: &str| get(name).parse::<u64>().ok();
        let wanted: Vec<u64> = get("revids").split('|').filter_map(|id| id.parse().ok()).collect();
        let page = if let Some(id) = wanted.iter().find(|&&id| self.by_revision(id).is_some()) {
            self.by_revision(*id)
        } else if let Some(id) = number("pageids") {
            self.by_id(id)
        } else {
            self.by_title(get("titles"), p.contains_key("redirects"))
        };
        let Some(page) = page else {
            return if wanted.is_empty() {
                json!({"query": {"pages": [{"ns": 0, "title": get("titles"), "missing": true}]}})
            } else {
                json!({"query": {"badrevids": {}}})
            };
        };
        let mut out = json!({"pageid": page.id, "ns": page.namespace, "title": page.title});
        if get("prop").contains("info") {
            out["lastrevid"] = json!(page.revisions.last().map(|r| r.id));
        }
        let mut next = None;
        if get("prop").contains("revisions") {
            let with_text = get("rvprop").contains("content");
            let limit = number("rvlimit").unwrap_or(if with_text { 50 } else { 500 }) as usize;
            let mut revisions = page.revisions;
            if get("rvdir") != "newer" && wanted.is_empty() {
                revisions.reverse();
            }
            if !wanted.is_empty() {
                revisions.retain(|r| wanted.contains(&r.id));
            } else if let Some(start) = number("rvcontinue").or(number("rvstartid")) {
                let start = revisions.iter().position(|r| r.id == start).unwrap_or(revisions.len());
                revisions.drain(..start);
            }
            let (mut size, mut shown) = (0, 0);
            for r in &revisions {
                size += r.text.as_ref().map_or(0, String::len);
                if shown == limit || (with_text && shown > 0 && size > self.max_answer) {
                    next = Some(r.id);
                    break;
                }
                shown += 1;
            }
            out["revisions"] = revisions[..shown].iter().map(|r| r.json(get("rvprop"))).collect();
        }
        let mut answer = json!({"query": {"pages": [out]}});
        if let Some(next) = next {
            answer["continue"] = json!({"rvcontinue": next.to_string(), "continue": "||"});
        }
        answer
    }

    /// The error is a code.
    fn parse(&self, p: &Parameters) -> Result<Value, &'static str> {
        let number = |name: &str| p.get(name)?.parse::<u64>().ok();
        let page = match (p.get("page"), number("pageid"), number("oldid")) {
            (Some(title), ..) => self.by_title(title, p.contains_key("redirects")).ok_or("missingtitle"),
            (_, Some(id), _) => self.by_id(id).ok_or("nosuchpageid"),
            (_, _, id) => id.and_then(|id| self.by_revision(id)).ok_or("nosuchrevid"),
        }?;
        let mut revisions = page.revisions.iter().rev();
        let revision = match number("oldid") {
            Some(id) => revisions.find(|r| r.id == id),
            None => revisions.next(),
        };
        let revision = revision.ok_or("nosuchrevid")?;
        let html = (self.render)(revision.text.as_ref().ok_or("permissiondenied")?);
        Ok(json!({"parse": {"title": page.title, "pageid": page.id, "revid": revision.id, "text": html}}))
    }
}

impl Revision {
    /// `properties` are those of the parameter `rvprop`.
    fn json(&self, properties: &str) -> Value {
        let mut out = json!({"revid": self.id});
        if properties.contains("content") {
            let slot = match &self.text {
                Some(text) => json!({"contentmodel": "wikitext", "content": text}),
                None => json!({"contentmodel": "wikitext", "texthidden": true}),
            };
            out["slots"] = json!({ "main": slot });
        }
        if properties.contains("sha1") {
            match &self.text {
                Some(text) => {
                    // Any fingerprint will do.
                    let hash =
                        text.bytes().fold(7u64, |h, b| (h ^ u64::from(b)).wrapping_mul(0x100_0000_01b3));
                    out["sha1"] = json!(format!("{hash:040x}"));
                }
                None => out["sha1hidden"] = json!(true),
            }
        }
        if properties.contains("user") {
            match &self.user {
                Some((id, name)) => (out["userid"], out["user"]) = (json!(id), json!(name)),
                None => out["userhidden"] = json!(true),
            }
        }
        if properties.contains("timestamp") {
            out["minor"] = json!(self.minor);
            out["timestamp"] = json!(time::format(self.timestamp));
            out["size"] = json!(self.text.as_ref().map_or(0, String::len));
            out["comment"] = json!(self.comment);
        }
        out
    }
}

async fn answer(State(wiki): State<Arc<Wiki>>, Form(parameters): Form<Parameters>) -> Response {
    lock(&wiki.log).push(parameters.clone());
    let turned_away = |n: usize| n.checked_sub(1);
    if wiki.busy.fetch_update(Ordering::Relaxed, Ordering::Relaxed, turned_away).is_ok() {
        let retry_after = [("retry-after", wiki.retry_after.to_string())];
        return (StatusCode::TOO_MANY_REQUESTS, retry_after, "too many requests").into_response();
    }
    tokio::time::sleep(wiki.delay.0).await;
    if parameters.get("action").is_some_and(|action| action == "parse") {
        tokio::time::sleep(wiki.delay.1).await;
        return match wiki.parse(&parameters) {
            Ok(answer) => Json(answer).into_response(),
            Err(code) => {
                let error = json!({"warnings": {}, "error": {"code": code, "info": "Not possible."}});
                ([("mediawiki-api-error", code)], Json(error)).into_response()
            }
        };
    }
    Json(wiki.query(&parameters)).into_response()
}
