//! What is asked for by a URL.

use wikiwho_mwclient::{PageRef, time};

use crate::answers::Properties;

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct Question {
    /// Language code of the Wikipedia.
    pub wiki: String,
    pub kind: Kind,
    pub page: PageRef,
    /// `None` for the latest revision.
    pub rev_id: Option<u64>,
    pub window: Option<Window>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Kind {
    RevContent(Properties),
    WhoColor,
}

/// Analyse only a part of the history.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Window {
    /// So many revisions.
    Revisions(usize),
    /// Only what was written since this time matters.
    Since(i64),
    Full,
}

/// The most revisions that a window can ask for, except for a full one.
pub const LARGEST_WINDOW: usize = 2000;

impl Question {
    /// Paths can be
    /// * `/en/api/v1.0.0-beta/rev_content/Title/`,
    /// * `/en/api/v1.0.0-beta/rev_content/Title/12345/`,
    /// * `/en/api/v1.0.0-beta/rev_content/rev_id/12345/`,
    /// * `/en/api/v1.0.0-beta/rev_content/page_id/1/`,
    /// * `/en/whocolor/v1.0.0-beta/Title/` or
    /// * `/en/whocolor/v1.0.0-beta/Title/12345/`.
    pub fn parse(path: &str, query: &str) -> Option<Self> {
        let mut parts = path.strip_prefix('/')?.strip_suffix('/')?.splitn(4, '/');
        let (wiki, service, version, rest) = (parts.next()?, parts.next()?, parts.next()?, parts.next()?);
        if !is_wiki(wiki) || !["v1.0.0", "v1.0.0-beta"].contains(&version) {
            return None;
        }
        let parameter = |name: &str| {
            let pairs = query.split('&').filter_map(|pair| pair.split_once('='));
            pairs.filter(|pair| pair.0 == name).map(|pair| pair.1).next_back()
        };
        let is_true = |name: &str| parameter(name) == Some("true");
        let window = match (parameter("window"), parameter("since")) {
            (None, None) => None,
            (Some("full"), None) => Some(Window::Full),
            (Some(number), None) => {
                Some(Window::Revisions(number.parse::<usize>().ok()?.clamp(1, LARGEST_WINDOW)))
            }
            (None, Some(time)) => Some(Window::Since(moment(&decode(time))?)),
            (Some(_), Some(_)) => return None,
        };
        let number = |text: &str| text.parse::<u64>().ok();
        let (kind, page, rev_id) = match service {
            "whocolor" => {
                let (title, rev_id) = split_title(rest);
                (Kind::WhoColor, PageRef::Title(title), rev_id)
            }
            "api" => {
                let properties = Properties {
                    o_rev_id: is_true("o_rev_id"),
                    editor: is_true("editor"),
                    token_id: is_true("token_id"),
                    inbound: is_true("in"),
                    outbound: is_true("out"),
                };
                let (method, rest) = rest.split_once('/')?;
                let (page, rev_id) = match (method, rest.split_once('/')) {
                    ("rev_content", Some(("rev_id", id))) if number(id).is_some() => {
                        (PageRef::Revision(number(id)?), number(id))
                    }
                    ("rev_content" | "latest_rev_content", Some(("page_id", id))) if number(id).is_some() => {
                        (PageRef::Id(number(id)?), None)
                    }
                    ("rev_content", _) => {
                        let (title, rev_id) = split_title(rest);
                        (PageRef::Title(title), rev_id)
                    }
                    ("latest_rev_content", _) => (PageRef::Title(decode(rest)), None),
                    _ => return None,
                };
                (Kind::RevContent(properties), page, rev_id)
            }
            _ => return None,
        };
        Some(Self { wiki: wiki.to_owned(), kind, page, rev_id, window })
    }
}

/// Is this fit for the name of a host and a directory?
pub fn is_wiki(code: &str) -> bool {
    let is_part =
        |part: &str| !part.is_empty() && part.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit());
    (2..=20).contains(&code.len()) && code.split('-').all(is_part)
}

/// Titles can contain slashes, like `Post-9/11`. A number at the end is the id
/// of a revision only if it has at least five digits, or is zero, which stands
/// for the latest one.
fn split_title(path: &str) -> (String, Option<u64>) {
    if let Some((title, number)) = path.rsplit_once('/')
        && (number == "0" || number.len() >= 5)
        && number.bytes().all(|b| b.is_ascii_digit())
        && let Ok(rev_id) = number.parse()
    {
        return (decode(title), Some(rev_id).filter(|&id| id != 0));
    }
    (decode(path), None)
}

/// The beginning of a day like `2026-08-20`, or a time on it like
/// `2026-08-20T09:30:00Z`, `2026-08-20T09:30:00.000Z` or `2026-08-20T11:30:00+02:00`.
fn moment(text: &str) -> Option<i64> {
    // There is no 30 February.
    let exact = |time: String| time::parse(&time).filter(|&s| time::format(s) == time);
    if text.len() == 10 {
        return exact(format!("{text}T00:00:00Z"));
    }
    let (time, rest) = text.split_at_checked(19)?;
    let zone = match rest.strip_prefix('.') {
        Some(fraction) => fraction.trim_start_matches(|c: char| c.is_ascii_digit()),
        None => rest,
    };
    let ahead = match zone.strip_prefix(['+', '-']) {
        // How long after midnight it is when a clock shows this.
        Some(offset) => exact(format!("1970-01-01T{offset}:00Z"))?,
        None if zone == "Z" => 0,
        None => return None,
    };
    let here = exact(format!("{time}Z"))?;
    Some(if zone.starts_with('-') { here + ahead } else { here - ahead })
}

/// Resolve percent encoding.
fn decode(text: &str) -> String {
    let mut bytes = Vec::with_capacity(text.len());
    let mut rest = text.as_bytes();
    while let [first, after @ ..] = rest {
        let hex = |b: Option<&u8>| char::from(*b?).to_digit(16);
        if let (b'%', Some(high), Some(low)) = (first, hex(after.first()), hex(after.get(1))) {
            bytes.push((high * 16 + low) as u8);
            rest = &after[2..];
        } else {
            bytes.push(*first);
            rest = after;
        }
    }
    String::from_utf8_lossy(&bytes).into_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ask(path: &str) -> Option<(PageRef, Option<u64>)> {
        Question::parse(path, "").map(|question| (question.page, question.rev_id))
    }

    fn title(title: &str, rev_id: impl Into<Option<u64>>) -> Option<(PageRef, Option<u64>)> {
        Some((PageRef::Title(title.to_owned()), rev_id.into()))
    }

    #[test]
    fn paths() {
        for service in ["whocolor/v1.0.0-beta", "whocolor/v1.0.0", "api/v1.0.0-beta/rev_content"] {
            let ask = |rest: &str| ask(&format!("/en/{service}/{rest}"));
            assert_eq!(ask("Fox/"), title("Fox", None));
            assert_eq!(ask("Fox/123456/"), title("Fox", 123456));
            assert_eq!(ask("Red%20fox/0/"), title("Red fox", None));
            assert_eq!(ask("Post-9%2F11/0/"), title("Post-9/11", None));
            assert_eq!(ask("Post-9/11/"), title("Post-9/11", None));
            assert_eq!(ask("Post-9/11/123456/"), title("Post-9/11", 123456));
            assert_eq!(ask("User:A/sandbox/2/"), title("User:A/sandbox/2", None));
            assert_eq!(ask("%E5%88%A9%E7%94%A8%E8%80%85:A%3F/"), title("利用者:A?", None));
            assert_eq!(ask("Fox"), None);
            assert_eq!(ask(""), None);
        }
        for method in ["rev_content", "latest_rev_content"] {
            let page = Some((PageRef::Id(7), None));
            assert_eq!(ask(&format!("/simple/api/v1.0.0/{method}/page_id/7/")), page);
        }
        assert_eq!(
            ask("/zh-yue/api/v1.0.0/rev_content/rev_id/123/"),
            Some((PageRef::Revision(123), Some(123)))
        );
        assert_eq!(ask("/en/api/v1.0.0/latest_rev_content/Fox/12345/"), title("Fox/12345", None));
        for path in [
            "/",
            "/en/",
            "/en/api/v1.0.0/all_content/Fox/",
            "/en/api/v2/rev_content/Fox/",
            "/EN/whocolor/v1.0.0/Fox/",
            "/e.n/whocolor/v1.0.0/Fox/",
            "/../whocolor/v1.0.0/Fox/",
            "/en-/whocolor/v1.0.0/Fox/",
        ] {
            assert_eq!(ask(path), None, "{path}");
        }
    }

    #[test]
    fn parameters() {
        let ask = |query| Question::parse("/en/api/v1.0.0/rev_content/Fox/", query);
        let query = "origin=*&o_rev_id=true&editor=false&token_id=True&in=1&out=true&window=3000";
        let question = ask(query).unwrap();
        let properties = Properties { o_rev_id: true, outbound: true, ..Properties::default() };
        assert_eq!(question.kind, Kind::RevContent(properties));
        assert_eq!(question.window, Some(Window::Revisions(2000)));
        assert_eq!(ask("window=full").unwrap().window, Some(Window::Full));
        assert_eq!(ask("window=some"), None);
        assert_eq!(ask("windows").unwrap().window, None);
    }

    #[test]
    fn times() {
        let ask = |query| Question::parse("/en/whocolor/v1.0.0-beta/Fox/0/", query);
        let since = |time| Some(Some(Window::Since(time)));
        for (query, expected) in [
            ("since=2026-08-20", since(1_787_184_000)),
            ("since=2026-08-20T09:30:01Z", since(1_787_218_201)),
            ("origin=*&since=2026-08-20T09%3A30%3a01.000Z", since(1_787_218_201)),
            ("since=2026-08-20T09%3A30%3A01%2B02%3A00", since(1_787_218_201 - 7_200)),
            ("since=2026-08-20T09:30:01+05:30", since(1_787_218_201 - 19_800)),
            ("since=2026-08-20T09:30:01.25-03:30", since(1_787_218_201 + 12_600)),
            ("since=1969-12-31", since(-86_400)),
            ("", Some(None)),
            ("since=", None),
            ("since=undefined", None),
            ("since=2026-02-30", None),
            ("since=2026-08-20T24:00:00Z", None),
            ("since=2026-08-20T09:30:01", None),
            ("since=2026-08-20T09:30:01.5", None),
            ("since=2026-08-20T09:30:01.x5Z", None),
            ("since=2026-08-20T09:30:01Zulu", None),
            ("since=2026-08-20T09:30:01 02:00", None),
            ("since=2026-08-20T09:30:01+0200", None),
            ("since=2026-08-20T09:30:01+02:60", None),
            ("since=2026-08-20T09:30:01+", None),
            ("since=2026-08-20T09:30:01%C3%A9", None),
            ("since=2026-08-20T09:30:0%C3%A9Z", None),
            ("since=20260820", None),
            ("since=2026-08-2%E5", None),
            ("since=2026-08-20&window=100", None),
        ] {
            assert_eq!(ask(query).map(|question| question.window), expected, "{query}");
        }
    }
}
