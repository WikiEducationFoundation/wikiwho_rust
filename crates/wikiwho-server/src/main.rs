//! The `wikiwho-server` program. For settings see [`wikiwho_server::Config`].

use std::io::IsTerminal;
use std::time::Duration;

use anyhow::{Context, Result};
use tokio::net::TcpListener;
use tokio::signal::unix::{SignalKind, signal};
use tracing::{info, warn};
use tracing_subscriber::EnvFilter;
use wikiwho_server::{App, Config, router, watch};

#[tokio::main]
async fn main() -> Result<()> {
    let filter = EnvFilter::try_from_default_env().unwrap_or_else(|_| "info".into());
    let colors = std::io::stdout().is_terminal();
    tracing_subscriber::fmt().with_env_filter(filter).with_target(false).with_ansi(colors).init();

    let config = Config::from_env()?;
    if std::env::var_os("WIKIWHO_USER_AGENT").is_none() {
        warn!("please set WIKIWHO_USER_AGENT, so that Wikimedia knows whom to contact");
    }
    info!("listening on {}, keeping pages in {}", config.bind, config.storage.display());
    let listener = TcpListener::bind(&config.bind).await.with_context(|| config.bind.clone())?;
    let app = App::new(config)?;
    tokio::spawn(watch(app.clone()));
    axum::serve(listener, router(app.clone())).with_graceful_shutdown(stop()?).await?;
    if tokio::time::timeout(Duration::from_secs(30), app.finish()).await.is_err() {
        warn!("not everything was written to disk");
    }
    Ok(())
}

/// Resolves when somebody wants us to stop.
fn stop() -> Result<impl Future<Output = ()>> {
    let mut terminate = signal(SignalKind::terminate())?;
    let mut interrupt = signal(SignalKind::interrupt())?;
    Ok(async move {
        tokio::select! {
            _ = terminate.recv() => {}
            _ = interrupt.recv() => {}
        }
        info!("stopping");
    })
}
