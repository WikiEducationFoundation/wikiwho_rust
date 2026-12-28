//! WikiWho over HTTP: who wrote what on a wiki page? Speaks the same language as
//! the original service, see API.md.
//!
//! Nothing needs to be prepared. Whatever is missing for an answer is fetched
//! from MediaWiki and analysed while the client waits: the whole history the
//! first time that somebody asks for a page, and later on what is new.

mod answers;
mod app;
mod cache;
mod config;
mod http;
mod pages;
mod question;
mod supply;
mod watch;

pub use app::App;
pub use config::Config;
pub use http::router;
pub use watch::watch;
