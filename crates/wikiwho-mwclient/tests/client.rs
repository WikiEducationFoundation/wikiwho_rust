//! The client against the imitation of the API.

use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::time::{Duration, Instant};

use wikiwho_attribute::Editor;
use wikiwho_mwclient::fake::{Page, Revision, Wiki};
use wikiwho_mwclient::{Client, Error, Order, PageInfo, PageRef};

fn title(title: &str) -> PageRef {
    PageRef::Title(title.to_owned())
}

async fn wiki() -> (Arc<Wiki>, Client) {
    wiki_with(|_| {}).await
}

/// A wiki with a sandbox of 1200 revisions, of which number 7 is hidden.
async fn wiki_with(adapt: impl FnOnce(&mut Wiki)) -> (Arc<Wiki>, Client) {
    let revision = |i: u64| Revision {
        id: 100 + i,
        timestamp: 1_700_000_000 + i as i64,
        user: (i != 7).then(|| (i % 3, format!("User {}", i % 3))),
        comment: if i.is_multiple_of(2) { "c".to_owned() } else { String::new() },
        minor: i.is_multiple_of(4) || i == 5,
        text: (i != 7).then(|| format!("text {i} ").repeat(1000)),
    };
    let mut wiki = Wiki::default();
    wiki.max_answer = 200_000;
    adapt(&mut wiki);
    let wiki = Arc::new(wiki);
    wiki.add(Page {
        id: 5,
        namespace: 2,
        title: "User:A/sandbox".to_owned(),
        revisions: (0..1200).map(revision).collect(),
        ..Page::default()
    });
    wiki.add(Page {
        id: 6,
        title: "Old name".to_owned(),
        redirect_to: Some("User:A/sandbox".to_owned()),
        ..Page::default()
    });
    let client = Client::new(reqwest::Client::new(), wiki.serve().await.unwrap(), 4);
    (wiki, client)
}

#[tokio::test]
async fn pages_are_found_in_every_way() {
    let (_wiki, client) = wiki().await;
    let expected = PageInfo { id: 5, namespace: 2, title: "User:A/sandbox".to_owned(), latest: 1299 };
    for page in [title("User:A/sandbox"), title("Old_name"), PageRef::Id(5), PageRef::Revision(106)] {
        let (info, listing) = client.look_up(&page, 3).await.unwrap().unwrap();
        assert_eq!(info, expected);
        if !matches!(page, PageRef::Revision(_)) {
            let ids: Vec<u64> = listing.revisions.iter().map(|r| r.id).collect();
            assert_eq!(ids, [1299, 1298, 1297]);
            assert!(listing.next.is_some());
        }
    }
    let hidden = PageRef::Revision(107);
    for page in [title("Nothing"), title(""), title("A|B"), PageRef::Id(9), PageRef::Revision(1), hidden] {
        assert_eq!(client.look_up(&page, 3).await.unwrap().map(|p| p.0), None);
        assert!(client.render(&page).await.unwrap().is_none());
    }
}

#[tokio::test]
async fn whole_histories_in_either_order() {
    let (_wiki, client) = wiki().await;
    for (order, from, expected) in [
        (Order::OldestFirst, None, (100..1300).collect::<Vec<u64>>()),
        (Order::OldestFirst, Some(700), (700..1300).collect()),
        (Order::NewestFirst, Some(700), (100..=700).rev().collect()),
    ] {
        let mut listing = client.history(5, order, from, None).await.unwrap();
        let mut all = std::mem::take(&mut listing.revisions);
        while let Some(next) = listing.next {
            listing = client.history(5, order, from, Some(&next)).await.unwrap();
            all.append(&mut listing.revisions);
        }
        assert_eq!(all.iter().map(|r| r.id).collect::<Vec<_>>(), expected);
        for r in all {
            let i = r.id - 100;
            let hidden = i == 7;
            let (id, name) = (i % 3, format!("User {}", i % 3));
            let editor = if hidden { Editor::default() } else { Editor { user_id: Some(id), name } };
            assert_eq!(r.editor, editor);
            assert_eq!(r.timestamp, 1_700_000_000 + i as i64);
            assert_eq!(r.minor_with_comment, i.is_multiple_of(4));
            assert_eq!((r.sha1.is_none(), r.hidden), (hidden, hidden));
        }
    }
}

#[tokio::test]
async fn texts_arrive_even_if_answers_are_cut_short() {
    let (wiki, client) = wiki().await;
    let ids: Vec<u64> = (100..180).collect();
    let texts = client.texts(&ids).await.unwrap();
    assert!(wiki.take_log().len() > 3);
    assert_eq!(texts.len(), 80);
    for (id, text) in texts {
        match text {
            Some(text) => assert!(text.starts_with(&format!("text {} ", id - 100))),
            None => assert_eq!(id, 107, "only one is hidden"),
        }
    }
}

#[tokio::test]
async fn unknown_revisions_are_not_taken_for_hidden_ones() {
    let (wiki, client) = wiki().await;
    assert!(matches!(client.texts(&[100, 9999]).await, Err(Error::Nonsense(_))));
    // Sometimes it takes a while until all servers know a revision.
    wiki.take_log();
    let edit = async {
        let mut requests = 0;
        while requests < 2 {
            tokio::time::sleep(Duration::from_millis(50)).await;
            requests += wiki.take_log().len();
        }
        let revision = Revision { id: 9999, text: Some("late".to_owned()), ..Default::default() };
        wiki.edit(5, |page| page.revisions.push(revision));
    };
    let (texts, ()) = tokio::join!(client.texts(&[100, 9999]), edit);
    assert_eq!(texts.unwrap()[&9999].as_deref(), Some("late"));
}

#[tokio::test]
async fn busy_sites_are_asked_again() {
    let (wiki, client) = wiki().await;
    wiki.busy.store(2, Ordering::Relaxed);
    let rendered = client.render(&PageRef::Revision(103)).await.unwrap().unwrap();
    assert_eq!(rendered.rev_id, 103);
    assert!(rendered.html.contains("text 3 text 3"));
    assert_eq!(wiki.take_log().len(), 3);
}

#[tokio::test]
async fn nobody_asks_while_the_site_wants_us_to_wait() {
    let (wiki, client) = wiki_with(|wiki| wiki.retry_after = 1).await;
    wiki.busy.store(1, Ordering::Relaxed);
    let start = Instant::now();
    let others = async {
        tokio::time::sleep(Duration::from_millis(300)).await;
        assert_eq!(wiki.take_log().len(), 1);
        let page = PageRef::Id(5);
        let (a, b) = tokio::join!(client.look_up(&page, 1), client.render(&page));
        assert!(a.unwrap().is_some() && b.unwrap().is_some());
        assert!(start.elapsed() >= Duration::from_secs(1));
    };
    let (texts, ()) = tokio::join!(client.texts(&[103]), others);
    assert!(texts.unwrap()[&103].is_some());
    assert_eq!(wiki.take_log().len(), 3);
}

#[tokio::test]
async fn nobody_waits_for_very_long() {
    let (wiki, client) = wiki_with(|wiki| wiki.retry_after = 1000).await;
    wiki.busy.store(1, Ordering::Relaxed);
    let error = client.look_up(&PageRef::Id(5), 1).await.unwrap_err();
    assert!(matches!(error, Error::Status(status) if status == 429), "{error}");
    assert_eq!(wiki.take_log().len(), 1);
}
