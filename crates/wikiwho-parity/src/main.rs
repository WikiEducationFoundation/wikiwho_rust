//! Command line for comparing the analyzer with the Python reference. How to make
//! the input files is described in the scripts named below.

use std::io::{BufRead, Write};
use std::path::Path;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, Instant};

use anyhow::{Context, Result, bail};
use serde_json::{Value, json};
use wikiwho_attribute::{Analyzer, Editor, NewRevision};
use wikiwho_mwclient::fake;
use wikiwho_parity::markup::{Page, matching, visible};
use wikiwho_parity::{Dump, Random, Resume, digest, read_history};

const USAGE: &str = "\
usage: wikiwho-parity real DUMPS HISTORY.json...
           compare with dumps made by scripts/reference_dump.py
       wikiwho-parity random FILE.jsonl...
           check histories made by scripts/reference_fuzz.py
       wikiwho-parity markup [--show N] FILE.jsonl...
           compare with pages marked up by scripts/reference_highlight.py
       wikiwho-parity ids [--resume]
           print token ids for histories on standard input, for scripts
       wikiwho-parity wiki ADDRESS MILLISECONDS HISTORY.json...
           imitate a wiki with these pages, both as articles and in the User
           namespace; each request takes so long";

fn main() -> Result<()> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let args: Vec<&str> = args.iter().map(String::as_str).collect();
    match args[..] {
        ["real", dumps, ref histories @ ..] if !histories.is_empty() => real(dumps, histories),
        ["random", ref files @ ..] if !files.is_empty() => random(files),
        ["markup", "--show", count, ref files @ ..] => markup(files, count.parse()?),
        ["markup", ref files @ ..] => markup(files, 0),
        ["ids"] => ids(Resume::Never),
        ["ids", "--resume"] => ids(Resume::Every(1)),
        ["wiki", address, delay, ref histories @ ..] => wiki(address, delay.parse()?, histories),
        _ => bail!(USAGE),
    }
}

/// `sandbox` for `/some/where/sandbox_revisions.json`.
fn name(path: &str) -> Result<&str> {
    let name = Path::new(path).file_stem().and_then(|name| name.to_str()).context("file name")?;
    Ok(name.trim_end_matches("_revisions"))
}

fn real(dumps: &str, histories: &[&str]) -> Result<()> {
    println!(
        "{:32} {:>13} {:>15} {:>8} {:>7} {:>9} {:>7}  (µs = per revision; load = read page and all token histories)",
        "", "revisions", "tokens", "µs", "speedup", "bytes", "load µs"
    );
    let (mut revisions, mut tokens) = ((0, 0), (0, 0));
    let (mut time, mut theirs, mut bytes) = (Duration::ZERO, 0.0, 0);
    for path in histories {
        let name = name(path)?;
        let dump = std::fs::read_to_string(Path::new(dumps).join(format!("{name}.oracle.tsv")))
            .with_context(|| format!("no dump of {name}"))?;
        let dump = Dump::parse(&dump)?;
        let history = read_history(&std::fs::read_to_string(path)?)?;

        let count = history.len();
        let copy = history.clone();
        let start = Instant::now();
        let mut analyzer = Analyzer::new();
        for revision in copy {
            analyzer.push(revision);
        }
        let elapsed = start.elapsed();

        // Once more, checking each revision and going through a file every time.
        let mut checked = Analyzer::new();
        let mut digests = Vec::new();
        for (i, revision) in history.into_iter().enumerate() {
            checked = Resume::Every(10).apply(i, checked)?;
            let rev_id = revision.rev_id;
            if checked.push(revision) {
                digests.push((rev_id, checked.tokens().count(), digest(checked.tokens())));
            }
        }
        if checked.page() != analyzer.page() {
            bail!("{name}: the result depends on having been stored in between");
        }
        let result = dump.compare(analyzer.page(), &digests);

        let file = wikiwho_storage::encode(analyzer.page());
        let start = Instant::now();
        let page = wikiwho_storage::decode(&file)?;
        let latest = page.latest().map(|i| page.revision_tokens(i)).unwrap_or_default();
        std::hint::black_box(page.histories(&latest));
        let load = start.elapsed();

        println!(
            "{name:32} {:>6}/{:<6} {:>7}/{:<7} {:>8.1} {:>6.0}x {:>9} {:>7.0}",
            result.revisions.0,
            result.revisions.1,
            result.tokens.0,
            result.tokens.1,
            elapsed.as_secs_f64() * 1e6 / count as f64,
            dump.milliseconds / 1e3 / elapsed.as_secs_f64(),
            file.len(),
            load.as_secs_f64() * 1e6,
        );
        for difference in result.differences {
            println!("    {difference}");
        }
        revisions = (revisions.0 + result.revisions.0, revisions.1 + result.revisions.1);
        tokens = (tokens.0 + result.tokens.0, tokens.1 + result.tokens.1);
        time += elapsed;
        theirs += dump.milliseconds;
        bytes += file.len();
    }
    println!(
        "{:32} {:>6}/{:<6} {:>7}/{:<7} {:>8.1} {:>6.0}x {:>9}",
        "total",
        revisions.0,
        revisions.1,
        tokens.0,
        tokens.1,
        time.as_secs_f64() * 1e6 / revisions.1 as f64,
        theirs / 1e3 / time.as_secs_f64(),
        bytes,
    );
    if revisions.0 != revisions.1 || tokens.0 != tokens.1 {
        bail!("there are differences");
    }
    Ok(())
}

fn random(files: &[&str]) -> Result<()> {
    let mut pages = Vec::new();
    for file in files {
        for line in std::fs::read_to_string(file)?.lines() {
            pages.push(line.to_owned());
        }
    }
    let (next, revisions, different) = (AtomicUsize::new(0), AtomicUsize::new(0), AtomicUsize::new(0));
    let work = || -> Result<()> {
        loop {
            let number = next.fetch_add(1, Ordering::Relaxed);
            let Some(line) = pages.get(number) else { return Ok(()) };
            let page = Random::parse(line)?;
            revisions.fetch_add(page.revisions.len(), Ordering::Relaxed);
            if let Err(error) = page.check(number) {
                different.fetch_add(1, Ordering::Relaxed);
                println!("{error:#}");
            }
        }
    };
    std::thread::scope(|scope| {
        let threads = std::thread::available_parallelism().map_or(1, |n| n.get());
        let threads: Vec<_> = (0..threads).map(|_| scope.spawn(work)).collect();
        threads.into_iter().try_for_each(|t| match t.join() {
            Ok(result) => result,
            Err(panic) => std::panic::resume_unwind(panic),
        })
    })?;
    let (revisions, different) = (revisions.into_inner(), different.into_inner());
    println!("{} pages, {revisions} revisions: {different} pages differ", pages.len());
    if different > 0 {
        bail!("there are differences");
    }
    Ok(())
}

fn markup(files: &[&str], show: usize) -> Result<()> {
    println!(
        "{:44} {:>7} {:>7} {:>6} {:>7} {:>6} {:>6} {:>6}",
        "", "words", "same", "%", "missing", "wrong", "more", "ms"
    );
    let mut total = [0; 5];
    let mut time = Duration::ZERO;
    for file in files {
        for line in std::fs::read_to_string(file)?.lines() {
            let page = Page::parse(line)?;
            let start = Instant::now();
            let ours = page.highlight();
            let elapsed = start.elapsed();
            let (ours, theirs) = (visible(&ours), visible(&page.expected));
            // words, same, missing, wrong, more
            let mut counts = [theirs.len(), 0, 0, 0, 0];
            let mut shown = [0; 5];
            let Some(pairs) = matching(&theirs, &ours) else {
                println!("{:44} too different to compare", page.title);
                continue;
            };
            for (x, y) in pairs {
                let kind = match (theirs[x].token, ours[y].token) {
                    (Some(a), Some(b)) if a == b => 1,
                    (Some(_), None) => 2,
                    (Some(_), Some(_)) => 3,
                    (None, Some(_)) => 4,
                    (None, None) => continue,
                };
                counts[kind] += 1;
                shown[kind] += 1;
                if kind > 1 && shown[kind] <= show {
                    let context = |words: &[wikiwho_parity::markup::Word], at: usize| {
                        let words = &words[at.saturating_sub(5)..words.len().min(at + 6)];
                        words
                            .iter()
                            .map(|word| match word.token {
                                Some(token) => format!("{}/{token}", word.text),
                                None => word.text.clone(),
                            })
                            .collect::<Vec<_>>()
                            .join(" ")
                    };
                    let kind = ["", "", "missing", "wrong", "more"][kind];
                    println!(
                        "    {kind} {:?}\n        ref  {}\n        ours {}",
                        theirs[x].text,
                        context(&theirs, x),
                        context(&ours, y)
                    );
                }
            }
            let percent = |counts: &[usize; 5]| {
                100.0 * counts[1] as f64 / (counts[1] + counts[2] + counts[3]).max(1) as f64
            };
            println!(
                "{:44} {:>7} {:>7} {:>6.2} {:>7} {:>6} {:>6} {:>6.1}",
                page.title.chars().take(44).collect::<String>(),
                counts[0],
                counts[1],
                percent(&counts),
                counts[2],
                counts[3],
                counts[4],
                elapsed.as_secs_f64() * 1e3
            );
            for (total, count) in total.iter_mut().zip(counts) {
                *total += count;
            }
            time += elapsed;
        }
    }
    println!(
        "{:44} {:>7} {:>7} {:>6.2} {:>7} {:>6} {:>6} {:>6.1}",
        "total",
        total[0],
        total[1],
        100.0 * total[1] as f64 / (total[1] + total[2] + total[3]).max(1) as f64,
        total[2],
        total[3],
        total[4],
        time.as_secs_f64() * 1e3
    );
    Ok(())
}

/// For each line of input, a list of `[text, exempt]` pairs, print the token ids
/// of each revision.
fn ids(resume: Resume) -> Result<()> {
    let mut out = std::io::stdout().lock();
    for line in std::io::stdin().lock().lines() {
        let history: Vec<(String, u8)> = serde_json::from_str(&line?)?;
        let mut analyzer = Analyzer::new();
        let mut result = Vec::new();
        for (i, (text, exempt)) in history.into_iter().enumerate() {
            analyzer = resume.apply(i, analyzer)?;
            let accepted = analyzer.push(NewRevision {
                rev_id: i as u64 + 1,
                timestamp: 0,
                editor: Editor::default(),
                minor_with_comment: exempt == 1,
                text,
            });
            result.push(if accepted { json!(analyzer.tokens().collect::<Vec<_>>()) } else { Value::Null });
        }
        writeln!(out, "{}", Value::Array(result))?;
        out.flush()?;
    }
    Ok(())
}

fn wiki(address: &str, delay: u64, histories: &[&str]) -> Result<()> {
    let mut wiki = fake::Wiki::default();
    wiki.delay.0 = Duration::from_millis(delay);
    for (path, id) in histories.iter().zip(1..) {
        let history = read_history(&std::fs::read_to_string(path)?)?;
        let revision = |revision: &NewRevision| fake::Revision {
            id: revision.rev_id,
            timestamp: revision.timestamp,
            user: revision.editor.user_id.map(|id| (id, revision.editor.name.clone())),
            comment: String::from(if revision.minor_with_comment { "comment" } else { "" }),
            minor: revision.minor_with_comment,
            text: Some(revision.text.clone()),
        };
        let mut page = fake::Page {
            id,
            title: name(path)?.replace('_', " "),
            revisions: history.iter().map(revision).collect(),
            ..fake::Page::default()
        };
        wiki.add(page.clone());
        page.id += 1_000_000;
        page.namespace = 2;
        page.title = format!("User:Example/{}", page.title);
        for revision in &mut page.revisions {
            revision.id += 10_000_000_000;
        }
        wiki.add(page);
    }
    let runtime = tokio::runtime::Runtime::new()?;
    runtime.block_on(async {
        println!("{}", std::sync::Arc::new(wiki).serve_at(address).await?);
        // Until somebody stops us.
        std::future::pending::<()>().await;
        Ok(())
    })
}
