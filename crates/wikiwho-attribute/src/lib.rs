//! WikiWho: who wrote each token of a wiki page?
//!
//! Feed the revisions of a page to [`Analyzer::push`] in order. The resulting
//! [`Page`] knows the tokens of every accepted revision, each with a number that
//! it keeps for as long as it survives and that says which revision introduced
//! it.
//!
//! This is an independent implementation of the algorithm published as
//! <https://github.com/wikimedia/WikiWho>, whose Python code defines what is
//! correct ("the reference" throughout this crate). Function names in backticks
//! with a leading underscore refer to it. No I/O and no HTTP in here.

mod analyzer;
mod chars;
mod chars_tables;
mod hash;
mod history;
mod matcher;
mod page;
mod split;
mod vocab;

pub use analyzer::{Analyzer, NewRevision};
pub use history::Histories;
pub use page::{Change, Editor, Lists, Page, ParagraphId, Revision, SentenceId, Strings, TokenId};
pub use split::tokenize;
