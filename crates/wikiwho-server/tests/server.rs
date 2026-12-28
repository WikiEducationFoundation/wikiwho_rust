//! The whole server, asked over HTTP, with an imitation of Wikipedia.

use std::collections::HashMap;
use std::convert::Infallible;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use axum::Router;
use axum::body::Body;
use axum::extract::{Path, Query, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::get;
use futures_util::stream;
use serde_json::{Value, json};
use tokio::sync::mpsc::{UnboundedSender, unbounded_channel};
use tokio::task::JoinHandle;
use wikiwho_mwclient::fake::{Page, Revision, Wiki};
use wikiwho_mwclient::time;
use wikiwho_server::{App, Config, router, watch};

const ALL: &str = "o_rev_id=true&editor=true&token_id=true&in=true&out=true";
/// MD5 of `0|1.2.3.4`.
const ANON: &str = "5a1c482ee2ccf1609bfd12d217e77160";

struct Setup {
    wiki: Arc<Wiki>,
    config: Config,
    app: Arc<App>,
    url: String,
    watching: JoinHandle<()>,
    http: reqwest::Client,
    _storage: tempfile::TempDir,
}

impl Setup {
    async fn new(wiki: Wiki) -> Self {
        Self::with(wiki, |_| {}).await
    }

    async fn with(wiki: Wiki, adapt: impl FnOnce(&mut Config)) -> Self {
        let wiki = Arc::new(wiki);
        let storage = tempfile::tempdir().unwrap();
        let mut config = Config {
            storage: storage.path().to_owned(),
            api_url: wiki.serve().await.unwrap(),
            events_url: String::new(),
            ..Config::default()
        };
        adapt(&mut config);
        let (app, url, watching) = start(&config).await;
        let http = reqwest::Client::builder().redirect(reqwest::redirect::Policy::none()).build().unwrap();
        Self { wiki, config, app, url, watching, http, _storage: storage }
    }

    /// Nothing is left except for what is on disk.
    async fn restart(&mut self) {
        self.app.finish().await;
        self.watching.abort();
        (self.app, self.url, self.watching) = start(&self.config).await;
        self.wiki.take_log();
    }

    async fn get(&self, path: &str) -> (u16, Value) {
        let answer = self.http.get(format!("{}{path}", self.url)).send().await.unwrap();
        assert_eq!(answer.headers()["access-control-allow-origin"], "*");
        let status = answer.status().as_u16();
        (status, serde_json::from_slice(&answer.bytes().await.unwrap()).unwrap())
    }

    async fn success(&self, path: &str) -> Value {
        let (status, answer) = self.get(path).await;
        assert_eq!((status, &answer["success"]), (200, &json!(true)), "{path}: {answer}");
        answer
    }

    /// The number of requests for lists, texts and HTML since the last time.
    fn requests(&self) -> (usize, usize, usize) {
        let log = self.wiki.take_log();
        let count = |key: &str, value: &str| {
            log.iter().filter(|p| p.get(key).is_some_and(|v| v.contains(value))).count()
        };
        let (texts, html) = (count("rvprop", "content"), count("action", "parse"));
        (log.len() - texts - html, texts, html)
    }
}

async fn start(config: &Config) -> (Arc<App>, String, JoinHandle<()>) {
    let app = App::new(config.clone()).unwrap();
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    let router = router(app.clone());
    tokio::spawn(async move { axum::serve(listener, router).await });
    let watching = tokio::spawn(watch(app.clone()));
    (app, url, watching)
}

/// When all pages begin.
const START: i64 = 1_700_000_000;

/// A page to which Ann, who has an account, and somebody without one contribute
/// in turns, one per minute.
fn page(id: u64, namespace: i64, title: &str, texts: impl IntoIterator<Item = impl Into<String>>) -> Page {
    let mut page = Page { id, namespace, title: title.to_owned(), ..Page::default() };
    for text in texts {
        add(&mut page, text);
    }
    page
}

fn add(page: &mut Page, text: impl Into<String>) {
    let i = page.revisions.len() as u64;
    let user = if i.is_multiple_of(2) { (5, "Ann".to_owned()) } else { (0, "1.2.3.4".to_owned()) };
    page.revisions.push(Revision {
        id: page.id * 100_000 + 1 + i,
        timestamp: START + 60 * i as i64,
        user: Some(user),
        text: Some(text.into()),
        ..Revision::default()
    });
}

const FOX: [&str; 4] = ["Red fox.", "Red fox jumps.", "Fox jumps.", "Red fox jumps."];

/// `n` revisions of a list, each of which adds an item.
fn list(n: usize) -> impl Iterator<Item = String> {
    (1..=n).map(|n| (1..=n).map(|i| format!("* item{i}\n")).collect())
}

/// Where the analysis begins, and how many revisions it includes.
fn window(answer: &Value) -> (Value, Value) {
    (answer["window_start_rev_id"].clone(), answer["window_revisions"].clone())
}

/// Who wrote each token, in an answer with colors.
fn classes(answer: &Value) -> Vec<&str> {
    answer["tokens"].as_array().unwrap().iter().map(|token| token[5].as_str().unwrap()).collect()
}

#[tokio::test]
async fn data_about_an_article() {
    let wiki = Wiki::default();
    wiki.add(page(1, 0, "Red fox", FOX));
    let setup = Setup::new(wiki).await;

    let answer = setup.success(&format!("/en/api/v1.0.0-beta/rev_content/Red_fox/?{ALL}")).await;
    let token = |str: &str, origin: u64, editor: &str, id: u64, inbound: Value, outbound: Value| {
        json!({
            "str": str, "o_rev_id": origin, "editor": editor, "token_id": id,
            "in": inbound, "out": outbound
        })
    };
    let expected = json!({
        "article_title": "Red_fox",
        "page_id": 1,
        "success": true,
        "message": null,
        "revisions": [{"100004": {
            "editor": "0|1.2.3.4",
            "time": "2023-11-14T22:16:20Z",
            "tokens": [
                token("red", 100_001, "5", 0, json!([100_004]), json!([100_003])),
                token("fox", 100_001, "5", 1, json!([]), json!([])),
                token("jumps", 100_002, "0|1.2.3.4", 3, json!([]), json!([])),
                token(".", 100_001, "5", 2, json!([]), json!([])),
            ],
        }}],
    });
    // The order of keys matters too.
    assert_eq!(answer.to_string(), expected.to_string());

    // Other ways to ask for the same.
    for path in [
        "rev_content/Red%20fox/100004/",
        "rev_content/rev_id/100004/",
        "rev_content/page_id/1/",
        "latest_rev_content/Red_fox/",
        "latest_rev_content/page_id/1/",
    ] {
        let path = format!("/en/api/v1.0.0/{path}?{ALL}");
        assert_eq!(setup.success(&path).await.to_string(), expected.to_string(), "{path}");
    }
    assert_eq!(setup.requests().1, 1, "texts are fetched only once");

    // Without properties, and an older revision.
    let answer = setup.success("/en/api/v1.0.0-beta/rev_content/rev_id/100003/?editor=false&in=").await;
    let tokens = json!([{"str": "fox"}, {"str": "jumps"}, {"str": "."}]);
    assert_eq!(answer["revisions"][0]["100003"]["tokens"], tokens);
}

#[tokio::test]
async fn colors_for_a_sandbox() {
    let wiki = Wiki::default();
    wiki.add(page(3, 2, "User:Ann/sandbox/1", FOX));
    let setup = Setup::new(wiki).await;

    // As requested by the Dashboard.
    let path = "/en/whocolor/v1.0.0-beta/User%3AAnn%2Fsandbox%2F1/0/?origin=*";
    let answer = setup.success(path).await;
    // One request each for the list, the texts and the HTML.
    assert_eq!(setup.requests(), (1, 1, 1));
    let keys: Vec<&String> = answer.as_object().unwrap().keys().collect();
    let expected = "extended_html present_editors tokens revisions biggest_conflict_score namespace \
                    ephemeral window_start_rev_id window_revisions success rev_id page_title";
    assert_eq!(keys, expected.split_whitespace().collect::<Vec<_>>());

    let span = |i: usize, class: &str, text: &str| {
        format!("<span class=\"editor-token token-editor-{class}\" id=\"token-{i}\">{text}</span>")
    };
    let html = format!(
        "<div class=\"mw-parser-output\"><p>{}{}{}{}\n</p></div>",
        span(0, "5", "Red"),
        span(1, "5", " fox"),
        span(2, ANON, " jumps"),
        span(3, "5", ".")
    );
    assert_eq!(answer["extended_html"], html);
    assert_eq!(answer["present_editors"], json!([["Ann", "5", 75.0], ["0|1.2.3.4", ANON, 25.0]]));
    let mut tokens = answer["tokens"].clone();
    for token in tokens.as_array_mut().unwrap() {
        // The age is that of the origin, in seconds.
        let age = token.as_array_mut().unwrap().pop().unwrap();
        assert!(age.is_f64() && age.as_f64().unwrap() > 1e7);
    }
    let expected = json!([
        [1, "red", 300_001, [300_004], [300_003], "5"],
        [0, "fox", 300_001, [], [], "5"],
        [0, "jumps", 300_002, [], [], ANON],
        [0, ".", 300_001, [], [], "5"],
    ]);
    assert_eq!(tokens, expected);
    let revisions = json!({
        "300001": ["2023-11-14T22:13:20Z", 0, "5", "Ann"],
        "300002": ["2023-11-14T22:14:20Z", 300_001, ANON, "0|1.2.3.4"],
        "300003": ["2023-11-14T22:15:20Z", 300_002, "5", "Ann"],
        "300004": ["2023-11-14T22:16:20Z", 300_003, ANON, "0|1.2.3.4"],
    });
    assert_eq!(answer["revisions"].to_string(), revisions.to_string());
    let rest = [
        ("biggest_conflict_score", json!(1)),
        ("namespace", json!(2)),
        ("ephemeral", json!(true)),
        ("window_start_rev_id", json!(null)),
        ("window_revisions", json!(4)),
        ("rev_id", json!(300_004)),
        ("page_title", json!("User:Ann/sandbox/1")),
    ];
    for (key, value) in rest {
        assert_eq!(answer[key], value, "{key}");
    }

    // The same revision by its id, and an older one.
    let same = setup.success("/en/whocolor/v1.0.0-beta/User:Ann/sandbox/1/300004/").await;
    assert_eq!(same["extended_html"], html);
    let older = setup.success("/en/whocolor/v1.0.0-beta/User:Ann/sandbox/1/300001/").await;
    assert_eq!(older["tokens"].as_array().unwrap().len(), 3);
    assert_eq!(setup.requests().1, 0, "everything is known");
}

#[tokio::test]
async fn articles_do_not_have_additional_fields() {
    let wiki = Wiki::default();
    wiki.add(page(1, 0, "Red fox", FOX));
    let setup = Setup::new(wiki).await;
    let answer = setup.success("/en/whocolor/v1.0.0-beta/Red_fox/").await;
    let keys: Vec<&String> = answer.as_object().unwrap().keys().collect();
    let expected =
        "extended_html present_editors tokens revisions biggest_conflict_score success rev_id page_title";
    assert_eq!(keys, expected.split_whitespace().collect::<Vec<_>>());
    // Unless they are asked for.
    let answer = setup.success("/en/api/v1.0.0-beta/rev_content/Red_fox/?window=2&editor=true").await;
    assert_eq!(answer["namespace"], 0);
    assert_eq!(answer["window_start_rev_id"], 100_003);
}

#[tokio::test]
async fn new_revisions_are_added() {
    let wiki = Wiki::default();
    wiki.add(page(1, 0, "List", list(120)));
    wiki.add(page(2, 118, "Draft:List", list(120)));
    let mut setup = Setup::with(wiki, |config| config.memory = 100_000_000).await;
    for (id, title) in [(1, "List"), (2, "Draft:List")] {
        let path = format!("/en/whocolor/v1.0.0-beta/{title}/");
        setup.success(&path).await;
        assert_eq!(setup.requests(), (1, 3, 1), "120 texts, 50 at a time");
        setup.wiki.edit(id, |page| add(page, list(119).last().unwrap() + "* new\n"));
        let latest = id * 100_000 + 121;
        let data = format!("/en/api/v1.0.0-beta/rev_content/{title}/{latest}/?{ALL}");
        let continued = setup.success(&data).await;
        assert_eq!(setup.requests(), (1, 1, 0));
        let answer = setup.success(&format!("{path}{latest}/")).await;
        assert_eq!(answer["rev_id"], latest);
        assert_eq!(setup.requests(), (1, 0, 1));

        setup.restart().await;
        let again = setup.success(&data).await;
        assert_eq!(again, continued);
        // Articles are on disk, other pages are analysed again.
        assert_eq!(setup.requests(), (1, if id == 1 { 0 } else { 3 }, 0));
    }
    let files = walk(&setup.config.storage);
    assert_eq!(files, ["en/0/1.wwp"]);
}

fn walk(root: &std::path::Path) -> Vec<String> {
    let mut found = Vec::new();
    let mut directories = vec![root.to_owned()];
    while let Some(directory) = directories.pop() {
        for entry in std::fs::read_dir(directory).unwrap() {
            let path = entry.unwrap().path();
            if path.is_dir() {
                directories.push(path);
            } else {
                found.push(path.strip_prefix(root).unwrap().display().to_string());
            }
        }
    }
    found
}

#[tokio::test]
async fn whoever_cannot_wait_is_told_to_try_again() {
    let mut wiki = Wiki::default();
    wiki.delay.0 = Duration::from_millis(100);
    wiki.add(page(3, 2, "User:Ann/list", list(700)));
    let setup = Setup::with(wiki, |config| config.color_patience = Duration::from_millis(350)).await;
    let path = "/en/whocolor/v1.0.0-beta/User%3AAnn%2Flist/0/";
    let (status, answer) = setup.get(path).await;
    // This is what makes the Dashboard ask again.
    let expected = json!({
        "info": "Requested data is not currently available in WikiWho database. It will be available soon.",
        "success": false,
        "rev_id": 300_700,
        "page_title": "User:Ann/list",
    });
    assert_eq!((status, answer), (200, expected));
    for _ in 0..50 {
        tokio::time::sleep(Duration::from_millis(100)).await;
        let (status, answer) = setup.get(path).await;
        assert_eq!(status, 200);
        if answer["success"] == true {
            return;
        }
    }
    panic!("never ready");
}

#[tokio::test]
async fn data_can_time_out_too() {
    let mut wiki = Wiki::default();
    wiki.delay.0 = Duration::from_millis(300);
    wiki.add(page(1, 0, "Red fox", FOX));
    let setup = Setup::with(wiki, |config| config.data_patience = Duration::from_millis(100)).await;
    let (status, answer) = setup.get("/en/api/v1.0.0-beta/rev_content/Red_fox/").await;
    assert_eq!(status, 408);
    assert!(answer["Info"].as_str().unwrap().starts_with("Process took more than"), "{answer}");
}

#[tokio::test]
async fn long_histories_are_seen_through_a_window() {
    let wiki = Wiki::default();
    wiki.add(page(3, 2, "User:Ann/list", list(1200)));
    let setup = Setup::new(wiki).await;
    let path = "/en/whocolor/v1.0.0-beta/User:Ann/list/";

    let answer = setup.success(path).await;
    assert_eq!(window(&answer), (json!(300_701), json!(500)));
    // Two tokens per item. The text of the first 701 revisions belongs to
    // nobody, because we do not know who wrote it.
    let editors = classes(&answer);
    assert_eq!(editors.iter().filter(|class| class.is_empty()).count(), 2 * 701);
    assert_eq!(answer["present_editors"][0], json!(["", "", 100.0 * 701.0 / 1200.0]));
    assert_eq!(answer["revisions"]["300701"][2], "");
    assert_eq!(editors[2 * 701], ANON);
    assert!(answer["extended_html"].as_str().unwrap().contains("<span class=\"editor-token token-editor-\""));

    let full = setup.success(&format!("{path}?window=full")).await;
    assert_eq!(window(&full), (json!(null), json!(1200)));
    assert_eq!(full["present_editors"][0], json!(["Ann", "5", 50.0]));
    let small = setup.success(&format!("{path}?window=10")).await;
    assert_eq!(window(&small), (json!(301_191), json!(10)));

    // A revision in the window, one that is too old for it, and one of the first.
    setup.requests();
    assert_eq!(window(&setup.success(&format!("{path}300800/")).await), (json!(300_701), json!(500)));
    assert_eq!(setup.requests().1, 0);
    assert_eq!(window(&setup.success(&format!("{path}300700/")).await), (json!(300_201), json!(500)));
    assert_eq!(window(&setup.success(&format!("{path}300100/")).await), (json!(null), json!(100)));
    let data = "/en/api/v1.0.0-beta/rev_content/rev_id";
    let answer = setup.success(&format!("{data}/300700/?window=2")).await;
    let expected = json!({
        "article_title": "User:Ann/list",
        "page_id": 3,
        "namespace": 2,
        "ephemeral": true,
        "window_start_rev_id": 300_699,
        "window_revisions": 2,
        "success": true,
        "message": null,
    });
    let mut answer = answer;
    answer.as_object_mut().unwrap().shift_remove("revisions");
    assert_eq!(answer.to_string(), expected.to_string());
}

#[tokio::test]
async fn full_windows_are_limited() {
    let wiki = Wiki::default();
    wiki.add(page(3, 4, "Wikipedia:Noise", (0..10_001).map(|i| format!("noise {i}"))));
    wiki.add(page(4, 4, "Wikipedia:Less noise", (0..10_000).map(|i| format!("noise {i}"))));
    let setup = Setup::new(wiki).await;
    let (status, answer) = setup.get("/en/api/v1.0.0-beta/rev_content/Wikipedia:Noise/?window=full").await;
    assert_eq!(status, 400);
    assert!(answer["Error"].as_str().unwrap().contains("more than 10000 revisions"), "{answer}");
    let answer = setup.success("/en/api/v1.0.0-beta/rev_content/Wikipedia:Less_noise/?window=full").await;
    assert_eq!(answer["window_revisions"], 10_000);
}

/// This is what the Dashboard needs for a course.
#[tokio::test]
async fn only_what_was_written_since_a_time() {
    let wiki = Wiki::default();
    wiki.add(page(1, 0, "Red fox", list(1000)));
    let setup = Setup::new(wiki).await;
    let path = "/en/whocolor/v1.0.0-beta/Red_fox";
    // The time of revision 100901, as the Dashboard writes it.
    let since = time::format(START + 60 * 900).replace(':', "%3A").replace('Z', ".000Z");
    let since = format!("?origin=*&since={since}");

    let answer = setup.success(&format!("{path}/0/{since}")).await;
    assert_eq!(setup.requests(), (1, 3, 1), "120 texts, 50 at a time");
    assert_eq!(window(&answer), (json!(100_881), json!(120)), "20 revisions are from before");
    // There are two tokens per item.
    let editors = classes(&answer);
    let (old, new) = editors.split_at(2 * 900);
    assert!(old.iter().all(|class| class.is_empty()));
    assert_eq!(new[..4], ["5", "5", ANON, ANON]);
    assert_eq!(new.iter().filter(|&&class| class == "5").count(), 100);
    assert_eq!(
        answer["present_editors"],
        json!([["", "", 90.0], ["Ann", "5", 5.0], ["0|1.2.3.4", ANON, 5.0]])
    );
    let revision = |i: i64| answer["revisions"][(100_001 + i).to_string()].clone();
    assert_eq!(revision(899), json!([time::format(START + 60 * 899), 100_899, "", ""]));
    assert_eq!(revision(900), json!([time::format(START + 60 * 900), 100_900, "5", "Ann"]));

    // What we have is used again, for this revision and others.
    assert_eq!(window(&setup.success(&format!("{path}/100950/{since}")).await), (json!(100_881), json!(120)));
    assert_eq!(setup.requests().1, 0);
    setup.wiki.edit(1, |page| add(page, list(999).last().unwrap() + "* new\n"));
    let answer = setup.success(&format!("{path}/101001/{since}")).await;
    assert_eq!(window(&answer), (json!(100_881), json!(121)));
    assert_eq!(classes(&answer)[2 * 999..], [ANON, "5"]);
    assert_eq!(setup.requests().1, 1);

    // This one is older than everything that matters.
    let answer = setup.success(&format!("{path}/100500/{since}")).await;
    assert_eq!(window(&answer), (json!(100_481), json!(20)));
    assert_eq!(answer["present_editors"], json!([["", "", 100.0]]));
    // Nothing happened since then.
    let answer = setup.success(&format!("{path}/0/?since=2123-01-01")).await;
    assert_eq!(window(&answer), (json!(100_982), json!(20)));
    assert_eq!(answer["present_editors"], json!([["", "", 100.0]]));

    assert_eq!(setup.get(&format!("{path}/0/?since=yesterday")).await.0, 404);
    setup.app.finish().await;
    assert!(walk(&setup.config.storage).is_empty(), "only whole histories are worth a file");
}

/// Whoever restores a word did not write it, even if that was before the time that
/// we are asked about.
#[tokio::test]
async fn old_text_that_comes_back_stays_old() {
    let wiki = Wiki::default();
    wiki.add(page(1, 0, "Red fox", FOX));
    let setup = Setup::new(wiki).await;
    let data = format!("/en/api/v1.0.0-beta/rev_content/Red_fox/?{ALL}");
    let mut full = setup.success(&data).await;
    for (minutes, known) in [
        // "Red fox jumps." The word "red" had been missing for a while.
        (-1, [true, true, true, true]),
        (0, [true, true, true, true]),
        (1, [false, false, true, false]),
        (2, [false, false, false, false]),
        (3, [false, false, false, false]),
        (4, [false, false, false, false]),
    ] {
        let since = time::format(START + 60 * minutes);
        let mut answer = setup.success(&format!("{data}&since={since}")).await;
        assert_eq!(window(&answer), (json!(null), json!(4)), "we have seen everything");
        // The rest is the same.
        let expected = &mut full["revisions"][0]["100004"];
        let answer = &mut answer["revisions"][0]["100004"];
        for (i, known) in known.into_iter().enumerate() {
            let editor = if known { expected["tokens"][i]["editor"].clone() } else { json!("") };
            assert_eq!(answer["tokens"][i]["editor"], editor, "{since}: {i}");
            answer["tokens"][i]["editor"] = expected["tokens"][i]["editor"].clone();
        }
        if minutes == 4 {
            assert_eq!(answer["editor"], "");
            answer["editor"] = expected["editor"].clone();
        }
        assert_eq!(answer, expected, "{since}");
    }
}

/// Then it is better to have the whole history once and for all.
#[tokio::test]
async fn too_much_was_written_since_then() {
    let wiki = Wiki::default();
    let noise = |n: usize| (0..n).map(|i| format!("noise {i}"));
    wiki.add(page(1, 0, "Noise", noise(2101)));
    wiki.add(page(2, 2, "User:Noise", noise(2101)));
    let setup = Setup::new(wiki).await;
    let data = "/en/api/v1.0.0-beta/rev_content";
    for (title, usual) in [("Noise", json!(null)), ("User:Noise", json!(500))] {
        // There are 2000 revisions since then,
        let enough =
            setup.success(&format!("{data}/{title}/?since={}", time::format(START + 60 * 101))).await;
        assert_eq!(enough["window_revisions"], 2020);
        // or one more.
        let since = time::format(START + 60 * 100);
        let answer = setup.success(&format!("{data}/{title}/?{ALL}&since={since}")).await;
        assert_eq!(answer["window_revisions"], usual);
        assert_eq!(answer, setup.success(&format!("{data}/{title}/?{ALL}")).await);
        // The next time, we know that at once.
        setup.requests();
        setup.success(&format!("{data}/{title}/?editor=true&since={since}")).await;
        assert_eq!(setup.requests(), (1, 0, 0));
    }
    setup.app.finish().await;
    assert_eq!(walk(&setup.config.storage), ["en/0/1.wwp"]);
}

#[tokio::test]
async fn vandalism_is_not_analysed() {
    let wiki = Wiki::default();
    let text: String = (1..=60).map(|i| format!("Fox number {i} is small. ")).collect();
    wiki.add(page(1, 0, "Fox", [text.clone(), "lol".to_owned(), text, "haha".to_owned()]));
    let setup = Setup::new(wiki).await;
    for (path, rev_id) in [("Fox/", 100_004), ("Fox/100002/", 100_002)] {
        let expected = json!({
            "info": format!("Requested revision ({rev_id}) is detected as vandalism by WikiWho."),
            "success": false,
            "rev_id": rev_id,
            "page_title": "Fox",
        });
        assert_eq!(setup.get(&format!("/en/whocolor/v1.0.0-beta/{path}")).await, (200, expected));
        let message = format!("Revision ID ({rev_id}) does not exist or is spam or deleted!");
        let path = format!("/en/api/v1.0.0-beta/rev_content/{path}");
        assert_eq!(setup.get(&path).await, (400, json!({ "Error": message })));
    }
    let answer = setup.success("/en/whocolor/v1.0.0-beta/Fox/100003/").await;
    let revisions: Vec<&String> = answer["revisions"].as_object().unwrap().keys().collect();
    assert_eq!(revisions, ["100001", "100003"]);
    assert_eq!(answer["revisions"]["100003"][1], 100_001);
}

/// Who empties a sandbox wants to write something else.
#[tokio::test]
async fn only_articles_are_protected_against_mass_deletions() {
    let wiki = Wiki::default();
    let text: String = (1..=60).map(|i| format!("Fox number {i} is small.\n\n")).collect();
    let texts = [text.as_str(), "", "Fox number 7 is small.\n\nSo is the hen.", text.as_str()];
    wiki.add(page(1, 0, "Fox", texts));
    wiki.add(page(3, 2, "User:Ann/sandbox", texts));
    let setup = Setup::new(wiki).await;
    let colors = |rev_id: u64| format!("/en/whocolor/v1.0.0-beta/User:Ann/sandbox/{rev_id}/");
    let origins = |answer: &Value| -> Vec<u64> {
        answer["tokens"].as_array().unwrap().iter().map(|token| token[2].as_u64().unwrap()).collect()
    };

    let answer = setup.success(&colors(300_002)).await;
    assert_eq!((&answer["tokens"], &answer["present_editors"]), (&json!([]), &json!([])));
    assert_eq!(answer["extended_html"], "<div class=\"mw-parser-output\"><p>\n</p></div>");
    let data = setup.success("/en/api/v1.0.0-beta/rev_content/rev_id/300002/").await;
    assert_eq!(data["revisions"][0]["300002"]["tokens"], json!([]));

    // One sentence is back, and the other one is new.
    let answer = setup.success(&colors(300_003)).await;
    assert_eq!(origins(&answer), [&[300_001; 6][..], &[300_003; 5]].concat());
    assert_eq!(answer["tokens"][0][3], json!([300_003]));
    assert_eq!(answer["tokens"][0][4], json!([300_002]));

    // Whoever restores the rest does not become its author.
    let answer = setup.success(&colors(300_004)).await;
    assert_eq!(origins(&answer), [300_001; 6 * 60]);
    assert_eq!(answer["present_editors"], json!([["Ann", "5", 100.0]]));
    let revisions: Vec<&String> = answer["revisions"].as_object().unwrap().keys().collect();
    assert_eq!(revisions, ["300001", "300002", "300003", "300004"]);

    // With a window, too, an article is an article, and nothing else is.
    let rejected = |answer: &Value| answer["info"].as_str().is_some_and(|info| info.contains("vandalism"));
    for window in ["", "?window=full", "?window=4"] {
        let (_, answer) = setup.get(&format!("/en/whocolor/v1.0.0-beta/Fox/100002/{window}")).await;
        assert!(rejected(&answer), "{window}: {answer}");
        setup.success(&(colors(300_002) + window)).await;
    }

    // The rules change when a page is moved. (With the same title we would get the
    // same answer again, which is kept for a while.)
    for (namespace, title) in [(118, "Draft:Fox"), (0, "Small fox"), (2, "User:Ann/fox")] {
        setup.wiki.edit(3, |page| (page.namespace, page.title) = (namespace, title.to_owned()));
        let (_, answer) = setup.get(&format!("/en/whocolor/v1.0.0-beta/{title}/300002/?window=5")).await;
        assert_eq!(rejected(&answer), namespace == 0, "{title}: {answer}");
    }
}

#[tokio::test]
async fn hidden_and_deleted_revisions() {
    let wiki = Wiki::default();
    wiki.add(page(1, 0, "Red fox", FOX));
    wiki.edit(1, |page| page.revisions[1].text = None);
    let setup = Setup::new(wiki).await;
    let path = "/en/api/v1.0.0-beta/rev_content/Red_fox/?o_rev_id=true";
    let origins = |answer: &Value, rev_id: &str| -> Vec<u64> {
        let tokens = answer["revisions"][0][rev_id]["tokens"].as_array().unwrap();
        tokens.iter().map(|token| token["o_rev_id"].as_u64().unwrap()).collect()
    };
    let answer = setup.success(path).await;
    assert_eq!(origins(&answer, "100004"), [100_004, 100_001, 100_003, 100_001]);
    let (status, answer) = setup.get("/en/whocolor/v1.0.0-beta/Red_fox/100002/").await;
    assert_eq!((status, &answer["success"]), (400, &json!(false)), "{answer}");

    // The last revision that we know of disappears, and with it what it did.
    setup.wiki.edit(1, |page| {
        page.revisions.pop();
        add(page, "Red fox jumps far.");
        page.revisions[3].id = 100_009;
    });
    setup.wiki.take_log();
    let answer = setup.success("/en/api/v1.0.0-beta/rev_content/Red_fox/100009/?o_rev_id=true").await;
    assert_eq!(origins(&answer, "100009"), [100_009, 100_001, 100_003, 100_009, 100_001]);
}

/// An imitation of Wikimedia's streams of events.
#[derive(Default)]
struct Streams {
    connections: Mutex<Vec<Connection>>,
}

struct Connection {
    stream: String,
    /// Where the client wants to go on.
    place: Option<String>,
    /// Or from which time on.
    since: Option<String>,
    /// Until we hang up.
    sender: Option<UnboundedSender<String>>,
}

const VISIBILITY: &str = "mediawiki.revision-visibility-change";
const DELETE: &str = "mediawiki.page-delete";

impl Streams {
    async fn serve() -> (Arc<Self>, String) {
        let streams = Arc::new(Self::default());
        let router = Router::new().route("/{name}", get(Self::connect)).with_state(streams.clone());
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}/", listener.local_addr().unwrap());
        tokio::spawn(async move { axum::serve(listener, router).await });
        (streams, url)
    }

    async fn connect(
        State(this): State<Arc<Self>>,
        Path(stream): Path<String>,
        Query(mut query): Query<HashMap<String, String>>,
        headers: HeaderMap,
    ) -> Response {
        let since = query.remove("since");
        let place = headers.get("last-event-id").map(|id| id.to_str().unwrap().to_owned());
        let status =
            if place.as_deref() == Some("long ago") { StatusCode::BAD_REQUEST } else { StatusCode::OK };
        let (sender, receiver) = unbounded_channel();
        this.connections.lock().unwrap().push(Connection { stream, place, since, sender: Some(sender) });
        let body = stream::unfold(receiver, async |mut receiver| {
            Some((Ok::<String, Infallible>(receiver.recv().await?), receiver))
        });
        (status, Body::from_stream(body)).into_response()
    }

    /// The places at which clients wanted to begin, as soon as there have been
    /// `n` connections.
    async fn places(&self, stream: &str, n: usize) -> Vec<Option<String>> {
        eventually(|| {
            let connections = self.connections.lock().unwrap();
            let places = connections.iter().filter(|c| c.stream == stream).map(|c| c.place.clone());
            Some(places.collect::<Vec<_>>()).filter(|places| places.len() == n)
        })
        .await
    }

    /// Send an event to whoever has connected last.
    fn send(&self, stream: &str, id: &str, event: &Value) {
        let connections = self.connections.lock().unwrap();
        let connection = connections.iter().rfind(|c| c.stream == stream).unwrap();
        let sender = connection.sender.as_ref().unwrap();
        sender.send(format!("event: message\nid: {id}\ndata: {event}\n\n")).unwrap();
    }

    /// End all connections, as Wikimedia does after a minute without events.
    fn hang_up(&self) {
        self.connections.lock().unwrap().iter_mut().for_each(|c| c.sender = None);
    }

    /// The times from which on clients wanted to hear about events.
    fn since(&self, stream: &str) -> Vec<Option<String>> {
        let connections = self.connections.lock().unwrap();
        connections.iter().filter(|c| c.stream == stream).map(|c| c.since.clone()).collect()
    }
}

/// What is hidden can be a text, a user, or a comment.
fn hidden(domain: &str, page_id: u64, what: &str) -> Value {
    let before = json!({"text": true, "user": true, "comment": true});
    let mut after = before.clone();
    after[what] = json!(false);
    let (meta, prior_state) = (json!({ "domain": domain }), json!({ "visibility": before }));
    json!({"meta": meta, "page_id": page_id, "visibility": after, "prior_state": prior_state})
}

async fn eventually<T>(mut find: impl FnMut() -> Option<T>) -> T {
    for _ in 0..1000 {
        if let Some(found) = find() {
            return found;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    panic!("this takes too long");
}

#[tokio::test]
async fn what_is_hidden_later_is_forgotten() {
    let wiki = Wiki::default();
    for (id, namespace, title) in [(1, 0, "Red fox"), (2, 0, "Fox"), (3, 0, "Reynard"), (4, 2, "User:Fox")] {
        wiki.add(page(id, namespace, title, FOX));
    }
    let (streams, url) = Streams::serve().await;
    let setup = Setup::with(wiki, |config| config.events_url = url).await;
    let stored = |id: u64| setup.config.storage.join(format!("en/0/{id}.wwp"));
    let place = |stream: &str| setup.config.storage.join(format!("{stream}.json"));
    for stream in [VISIBILITY, DELETE] {
        assert_eq!(streams.places(stream, 1).await, [None]);
        // From time to time there are events that say nothing.
        streams.send(stream, "1", &json!({"meta": {"domain": "canary"}}));
        eventually(|| place(stream).exists().then_some(())).await;
    }

    // Who wrote the word "jumps", and in which revision?
    let origin = async |path: &str| {
        let answer = setup.success(&format!("/en/api/v1.0.0-beta/rev_content/{path}&{ALL}")).await;
        let tokens = answer["revisions"][0].as_object().unwrap().values().next().unwrap()["tokens"].clone();
        let token = tokens.as_array().unwrap().iter().find(|token| token["str"] == "jumps").unwrap().clone();
        (token["o_rev_id"].as_u64().unwrap() % 100_000, token["editor"].as_str().unwrap().to_owned())
    };
    let (before, after) = ((2, "0|1.2.3.4".to_owned()), (3, "5".to_owned()));
    for path in
        ["Red_fox/?", "Red_fox/?window=9", "Red_fox/?since=2020-02-20", "Fox/?", "Reynard/?", "User:Fox/?"]
    {
        assert_eq!(origin(path).await, before, "{path}");
    }
    setup.success("/en/whocolor/v1.0.0-beta/Red_fox/").await;
    setup.app.finish().await;
    assert!(stored(1).exists() && stored(2).exists() && stored(3).exists());

    // Even if nobody told us, we do not show the hidden revision itself.
    for id in [1, 4] {
        setup.wiki.edit(id, |page| page.revisions[1].text = None);
    }
    for path in ["Red_fox/100002/", "rev_id/100002/", "User:Fox/400002/"] {
        let (status, answer) = setup.get(&format!("/en/api/v1.0.0-beta/rev_content/{path}")).await;
        assert_eq!(status, 400, "{answer}");
    }

    // These do not matter.
    streams.send(VISIBILITY, "2", &hidden("en.wikipedia.org", 1, "comment"));
    streams.send(VISIBILITY, "3", &hidden("de.wikipedia.org", 1, "text"));
    // But these do.
    streams.send(VISIBILITY, "4", &hidden("en.wikipedia.org", 4, "user"));
    assert_eq!(origin("Red_fox/?").await, before);
    streams.send(VISIBILITY, "5", &hidden("en.wikipedia.org", 1, "text"));
    eventually(|| (!stored(1).exists()).then_some(())).await;
    setup.wiki.delete(3);
    streams.send(DELETE, "2", &json!({"meta": {"domain": "en.wikipedia.org"}, "page_id": 3}));
    eventually(|| (!stored(3).exists()).then_some(())).await;
    // The files are removed first, and answers last.
    tokio::time::sleep(Duration::from_millis(100)).await;

    setup.requests();
    assert_eq!(origin("Fox/?").await, before);
    assert_eq!(setup.requests(), (0, 0, 0), "others are not affected");
    for path in ["Red_fox/?", "Red_fox/?window=9", "Red_fox/?since=2020-02-20", "User:Fox/?"] {
        assert_eq!(origin(path).await, after, "{path}");
        assert_eq!(setup.requests(), (1, 1, 0));
    }
    let answer = setup.success("/en/whocolor/v1.0.0-beta/Red_fox/").await;
    assert_eq!(answer["tokens"][2][2], 100_003);
    assert_eq!(setup.get("/en/api/v1.0.0-beta/rev_content/Reynard/").await.0, 400);
    setup.app.finish().await;
    assert!(stored(1).exists(), "without the hidden text");
}

#[tokio::test]
async fn what_is_hidden_during_the_analysis_is_not_kept() {
    let mut wiki = Wiki::default();
    wiki.delay.0 = Duration::from_millis(300);
    wiki.add(page(1, 0, "Red fox", FOX));
    wiki.add(page(2, 0, "List", list(450)));
    let (streams, url) = Streams::serve().await;
    let setup = Setup::with(wiki, |config| config.events_url = url).await;
    let is_there = |path: &str| setup.config.storage.join(path).exists();
    streams.places(VISIBILITY, 1).await;
    streams.send(VISIBILITY, "1", &json!({}));
    eventually(|| is_there(&format!("{VISIBILITY}.json")).then_some(())).await;

    // When the texts are on their way, one of them is hidden. Returns the number
    // of requests for texts until then.
    let hide = async |id: u64| {
        let texts = eventually(|| Some(setup.requests().1).filter(|&texts| texts > 0)).await;
        streams.send(VISIBILITY, "2", &hidden("en.wikipedia.org", id, "text"));
        tokio::time::sleep(Duration::from_millis(100)).await;
        texts
    };
    let path = "/en/api/v1.0.0-beta/rev_content/Red_fox/";
    tokio::join!(setup.success(path), hide(1));
    setup.app.finish().await;
    assert!(!is_there("en/0/1.wwp"));
    setup.success(path).await;
    assert_eq!(setup.requests(), (1, 1, 0), "nothing was kept");

    // Somebody who asks after that does not get the same answer as those who
    // have asked before, even if we are not done with that one yet.
    let path = "/en/api/v1.0.0-beta/rev_content/List/";
    let second = async {
        let texts = hide(2).await;
        setup.success(path).await;
        texts
    };
    let (_, texts) = tokio::join!(setup.success(path), second);
    assert_eq!(texts + setup.requests().1, 2 * 9, "450 texts, 50 at a time, twice");
    setup.success(path).await;
    assert_eq!(setup.requests(), (0, 0, 0), "the second one is kept");
    setup.app.finish().await;
    assert!(is_there("en/0/1.wwp") && is_there("en/0/2.wwp"));
}

#[tokio::test]
async fn nothing_is_missed_after_a_break() {
    let wiki = Wiki::default();
    wiki.add(page(1, 0, "Red fox", FOX));
    let (streams, url) = Streams::serve().await;
    let mut setup = Setup::with(wiki, |config| config.events_url = url).await;
    let path = "/en/api/v1.0.0-beta/rev_content/Red_fox/";
    let files = [VISIBILITY, DELETE].map(|stream| setup.config.storage.join(format!("{stream}.json")));
    let read = |i: usize| serde_json::from_slice::<Value>(&std::fs::read(&files[i]).ok()?).ok();
    // Both streams get an event, which is written down along with the place.
    let send = async |id: &str| {
        for (i, stream) in [VISIBILITY, DELETE].into_iter().enumerate() {
            streams.send(stream, id, &json!({}));
            eventually(|| read(i).filter(|place| place["id"] == id)).await;
        }
    };

    let mut places = vec![None];
    for id in ["[{\"topic\":\"a\",\"partition\":0,\"timestamp\":1}]", "2", "3"] {
        assert_eq!(streams.places(VISIBILITY, places.len()).await, places);
        assert_eq!(streams.places(DELETE, places.len()).await, places);
        send(id).await;
        setup.success(path).await;
        // The file is good for as long as we do not miss anything.
        assert_eq!(setup.requests().1, usize::from(places.len() == 1));
        setup.restart().await;
        places.push(Some(id.to_owned()));
    }

    // But not if nobody listened for a week, or if the server does not know the
    // place any more. In that case, we ask again without it.
    assert_eq!(streams.places(VISIBILITY, places.len()).await, places);
    send("4").await;
    let week = 7 * 86_400_000;
    let seen = read(0).unwrap()["seen"].as_u64().unwrap();
    for (key, value) in [("seen", json!(seen - week)), ("id", json!("long ago"))] {
        let mut place = read(0).unwrap();
        place[key] = value;
        std::fs::write(&files[0], place.to_string()).unwrap();
        setup.restart().await;
        places.extend((key == "id").then(|| Some("long ago".to_owned())));
        places.push(None);
        assert_eq!(streams.places(VISIBILITY, places.len()).await, places);
        send("5").await;
        setup.success(path).await;
        assert_eq!(setup.requests().1, 1);
        setup.app.finish().await;
    }
}

#[tokio::test]
async fn silence_is_no_reason_to_forget() {
    let wiki = Wiki::default();
    wiki.add(page(1, 0, "Red fox", FOX));
    let (streams, url) = Streams::serve().await;
    let mut setup = Setup::with(wiki, |config| config.events_url = url).await;
    let path = "/en/api/v1.0.0-beta/rev_content/Red_fox/";
    let file = setup.config.storage.join("en/0/1.wwp");
    for stream in [VISIBILITY, DELETE] {
        assert_eq!(streams.places(stream, 1).await, [None]);
    }
    setup.success(path).await;
    setup.app.finish().await;
    assert_eq!(setup.requests().1, 1);

    // There has not been a single event yet, so there is no place to go on from.
    // But we know since when we have been listening.
    for n in [2, 3] {
        if n == 2 {
            streams.hang_up();
        } else {
            setup.restart().await;
        }
        for stream in [VISIBILITY, DELETE] {
            assert_eq!(streams.places(stream, n).await, vec![None; n]);
            let since = streams.since(stream);
            assert!(since[0].as_deref().and_then(time::parse).is_some(), "{since:?}");
            assert_eq!(since, vec![since[0].clone(); n], "always from the same time on");
        }
        // They have connected, but maybe not looked at the answer.
        tokio::time::sleep(Duration::from_millis(100)).await;
        setup.success(path).await;
        assert_eq!(setup.requests().1, 0, "we still have the page");
    }

    // What happens after the silence matters, and gives us a place.
    streams.send(VISIBILITY, "1", &hidden("en.wikipedia.org", 1, "text"));
    eventually(|| (!file.exists()).then_some(())).await;
    streams.hang_up();
    assert_eq!(streams.places(VISIBILITY, 4).await, [None, None, None, Some("1".to_owned())]);
    assert_eq!(streams.since(VISIBILITY)[3], None);
}

#[tokio::test]
async fn what_does_not_exist() {
    let wiki = Wiki::default();
    wiki.add(page(1, 0, "Red fox", FOX));
    let setup = Setup::new(wiki).await;
    let data = "/en/api/v1.0.0-beta/rev_content";
    let page = "The article (Nothing) you are trying to request does not exist in en Wikipedia.";
    assert_eq!(setup.get(&format!("{data}/Nothing/")).await, (400, json!({ "Error": page })));
    let revision = "Revision ID (999999) does not exist or is spam or deleted!";
    for path in ["Red_fox/999999/", "rev_id/999999/", "Nothing/999999/"] {
        assert_eq!(setup.get(&format!("{data}/{path}")).await, (400, json!({ "Error": revision })));
    }
    let expected = json!({"error": page, "success": false, "rev_id": null, "page_title": "Nothing"});
    assert_eq!(setup.get("/en/whocolor/v1.0.0-beta/Nothing/0/").await, (400, expected));
    let expected = json!({
        "error": "The revision (999999) you are trying to request does not exist!",
        "success": false,
        "rev_id": "999999",
        "page_title": "Red_fox",
    });
    assert_eq!(setup.get("/en/whocolor/v1.0.0-beta/Red_fox/999999/").await, (400, expected));
    for path in ["/", "/en/", "/en/api/v1.0.0-beta/all_content/Red_fox/", "/EN/whocolor/v1.0.0-beta/Red_fox/"]
    {
        assert_eq!(setup.get(path).await.0, 404, "{path}");
    }
    assert_eq!(setup.get("/healthz").await.1["status"], "ok");
}

#[tokio::test]
async fn wikipedia_is_down() {
    let setup =
        Setup::with(Wiki::default(), |config| config.api_url = "http://127.0.0.1:1/".to_owned()).await;
    let message = "HTTP Response error from Wikipedia! Please try again later.";
    // This takes some seconds, because we try several times.
    let (color, data) = tokio::join!(
        setup.get("/en/whocolor/v1.0.0-beta/Fox/"),
        setup.get("/en/api/v1.0.0-beta/rev_content/Fox/")
    );
    assert_eq!((color.0, &color.1["error"]), (503, &json!(message)));
    assert_eq!(data, (503, json!({ "Error": message })));
}

#[tokio::test]
async fn wikipedia_limits_us() {
    let color = "/en/whocolor/v1.0.0-beta/Red_fox/0/";
    let data = "/en/api/v1.0.0-beta/rev_content/Red_fox/";
    let limited = async |seconds| {
        let mut wiki = Wiki::default();
        wiki.retry_after = seconds;
        *wiki.busy.get_mut() = 2;
        wiki.add(page(1, 0, "Red fox", FOX));
        Setup::with(wiki, |config| config.color_patience = Duration::from_millis(500)).await
    };
    // Whoever wants colors is told to come back, and then it works.
    let setup = limited(1).await;
    let (status, answer) = setup.get(color).await;
    assert_eq!((status, &answer["success"]), (200, &json!(false)), "{answer}");
    assert!(answer["info"].as_str().unwrap().contains("available soon"), "{answer}");
    tokio::time::sleep(Duration::from_millis(700)).await;
    setup.success(color).await;
    // Whoever wants data only has to wait.
    limited(1).await.success(data).await;
    // If that takes too long, there is no point in waiting, but in asking again.
    let start = Instant::now();
    let (status, answer) = limited(1000).await.get(color).await;
    assert_eq!((status, &answer["success"]), (200, &json!(false)), "{answer}");
    assert!(start.elapsed() < Duration::from_millis(400));
    let message = "Wikipedia API rate limit reached. Please try again later.";
    assert_eq!(limited(1000).await.get(data).await, (503, json!({ "Error": message })));
}

#[tokio::test]
async fn titles() {
    let wiki = Wiki::default();
    wiki.add(page(1, 0, "Post-9/11", FOX));
    wiki.add(page(2, 0, "Can I?", FOX));
    wiki.add(page(3, 2, "利用者:Ann/下書き", FOX));
    wiki.add(Page { redirect_to: Some("Post-9/11".to_owned()), ..page(4, 0, "Post", ["#REDIRECT"]) });
    let setup = Setup::new(wiki).await;
    for (path, page_id, title) in [
        ("Post-9/11/", 1, "Post-9/11"),
        ("Post-9%2F11/0/", 1, "Post-9/11"),
        ("Post-9/11/100002/", 1, "Post-9/11"),
        ("Can_I%3F/", 2, "Can_I?"),
        ("%E5%88%A9%E7%94%A8%E8%80%85:Ann/%E4%B8%8B%E6%9B%B8%E3%81%8D/", 3, "利用者:Ann/下書き"),
        ("Post/", 1, "Post"),
        // The revision wins over the title.
        ("Post/200003/", 2, "Post"),
    ] {
        let answer = setup.success(&format!("/en/whocolor/v1.0.0-beta/{path}")).await;
        assert_eq!(answer["page_title"], title);
        assert_eq!(answer["tokens"][0][2].as_u64().unwrap() / 100_000, page_id, "{path}");
    }
    let answer = setup.success("/en/api/v1.0.0-beta/rev_content/Post/").await;
    assert_eq!(answer["article_title"], "Post-9/11");

    let ask = |path: &str| setup.http.get(format!("{}{path}", setup.url)).send();
    let answer = ask("/en/whocolor/v1.0.0-beta/Post-9%2F11?origin=*").await.unwrap();
    assert_eq!(answer.status(), 301);
    assert_eq!(answer.headers()["location"], "/en/whocolor/v1.0.0-beta/Post-9%2F11/?origin=*");
}

#[tokio::test]
async fn many_at_once() {
    let mut wiki = Wiki::default();
    wiki.delay.0 = Duration::from_millis(20);
    wiki.add(page(1, 0, "List", list(120)));
    let setup = Setup::new(wiki).await;
    let ask = |i: usize| {
        let path = format!("/en/api/v1.0.0-beta/rev_content/List/?{ALL}&i={i}");
        let paths = ["/en/whocolor/v1.0.0-beta/List/".to_owned(), path];
        let setup = &setup;
        async move { setup.success(&paths[i % 2]).await }
    };
    futures_util::future::join_all((0..40).map(ask)).await;
    assert_eq!(setup.requests().1, 3, "120 texts, 50 at a time");
}

#[tokio::test]
async fn too_many_at_once() {
    let mut wiki = Wiki::default();
    wiki.delay.0 = Duration::from_millis(400);
    for id in 1..=1100 {
        wiki.add(page(id, 0, &format!("Page {id}"), FOX));
    }
    let setup = Setup::with(wiki, |config| config.data_patience = Duration::from_secs(1)).await;
    let ask = |id: usize| {
        let setup = &setup;
        async move { setup.get(&format!("/en/api/v1.0.0-beta/rev_content/Page_{id}/")).await }
    };
    let answers = futures_util::future::join_all((1..=1100).map(ask)).await;
    let count = |status: u16| answers.iter().filter(|answer| answer.0 == status).count();
    // There is room for 1000. The others are not kept waiting.
    let refused = count(503);
    assert!((1..=100).contains(&refused), "{refused}");
    assert_eq!(count(200) + count(408) + refused, 1100);
    let message = json!({"Error": "There is too much to do. Please try again later."});
    assert!(answers.iter().all(|answer| answer.0 != 503 || answer.1 == message));
}

#[tokio::test]
async fn browsers_and_others() {
    let wiki = Wiki::default();
    wiki.add(page(1, 0, "Red fox", FOX));
    let setup = Setup::new(wiki).await;
    let url = format!("{}/en/whocolor/v1.0.0-beta/Red_fox/100004/", setup.url);

    // A browser asks for permission, because the Dashboard sends a header.
    let permission = setup
        .http
        .request(reqwest::Method::OPTIONS, &url)
        .header("origin", "https://dashboard.example.org")
        .header("access-control-request-method", "GET")
        .header("access-control-request-headers", "content-type")
        .send()
        .await
        .unwrap();
    assert_eq!(permission.status(), 200);
    assert_eq!(permission.headers()["access-control-allow-origin"], "*");
    assert_eq!(permission.headers()["access-control-allow-headers"], "*");
    assert_eq!(setup.requests(), (0, 0, 0));

    let http = reqwest::Client::builder().no_gzip().build().unwrap();
    let compressed = http.get(&url).header("accept-encoding", "gzip").send().await.unwrap();
    assert_eq!(compressed.headers()["content-encoding"], "gzip");
    assert_eq!(compressed.headers()["content-type"], "application/json");
    let compressed = compressed.bytes().await.unwrap();
    let plain = http.get(&url).send().await.unwrap();
    assert_eq!(plain.headers().get("content-encoding"), None);
    let plain = plain.bytes().await.unwrap();
    assert!(compressed.len() < plain.len() / 2);
    let mut unpacked = String::new();
    std::io::Read::read_to_string(&mut flate2::read::GzDecoder::new(&*compressed), &mut unpacked).unwrap();
    assert_eq!(unpacked, plain);
}
