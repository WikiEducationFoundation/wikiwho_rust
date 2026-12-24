//! Settings, all of which come from the environment.

use std::fmt::Display;
use std::path::PathBuf;
use std::str::FromStr;
use std::time::Duration;

use anyhow::{Context, Result, ensure};

#[derive(Debug, Clone)]
pub struct Config {
    /// Directory for analysed articles. Safe to delete at any time.
    pub storage: PathBuf,
    /// Address to listen on.
    pub bind: String,
    /// The API of a wiki, with `{lang}` in place of the language code.
    pub api_url: String,
    /// Where Wikimedia announces what is hidden or deleted, without the name of
    /// the stream. If this is empty, we do not listen.
    pub events_url: String,
    /// Wikimedia wants to know whom to contact in case of problems.
    pub user_agent: String,
    /// Simultaneous requests for the texts of revisions to each wiki. Wikimedia
    /// recommends at most three.
    pub text_requests: usize,
    /// Bytes of memory for analysed pages, and the same again for responses.
    pub memory: usize,
    /// How long to let someone wait who wants to see colors. After this they
    /// are told to try again.
    pub color_patience: Duration,
    /// The same for those who want data.
    pub data_patience: Duration,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            storage: "./var/storage".into(),
            bind: "127.0.0.1:8088".into(),
            api_url: "https://{lang}.wikipedia.org/w/api.php".into(),
            events_url: "https://stream.wikimedia.org/v2/stream/".into(),
            user_agent: concat!("wikiwho-rs/", env!("CARGO_PKG_VERSION")).into(),
            text_requests: 3,
            memory: 256 << 20,
            color_patience: Duration::from_secs(25),
            data_patience: Duration::from_secs(240),
        }
    }
}

impl Config {
    pub fn from_env() -> Result<Self> {
        let default = Self::default();
        let seconds = |name, default: Duration| var(name, default.as_secs()).map(Duration::from_secs);
        let config = Self {
            storage: var("WIKIWHO_STORAGE", default.storage.display().to_string())?.into(),
            bind: var("WIKIWHO_BIND", default.bind)?,
            api_url: var("WIKIWHO_API_URL", default.api_url)?,
            events_url: var("WIKIWHO_EVENTS_URL", default.events_url)?,
            user_agent: var("WIKIWHO_USER_AGENT", default.user_agent)?,
            text_requests: var("WIKIWHO_TEXT_REQUESTS", default.text_requests)?,
            memory: var("WIKIWHO_MEMORY_MB", default.memory >> 20)? << 20,
            color_patience: seconds("WIKIWHO_COLOR_PATIENCE", default.color_patience)?,
            data_patience: seconds("WIKIWHO_DATA_PATIENCE", default.data_patience)?,
        };
        ensure!(config.text_requests > 0, "WIKIWHO_TEXT_REQUESTS must not be zero");
        Ok(config)
    }
}

fn var<T: FromStr<Err: Display>>(name: &str, default: T) -> Result<T> {
    match std::env::var(name) {
        Ok(value) => value.parse().map_err(|error| anyhow::anyhow!("{name}={value}: {error}")),
        Err(std::env::VarError::NotPresent) => Ok(default),
        Err(error) => Err(error).context(name.to_owned()),
    }
}
