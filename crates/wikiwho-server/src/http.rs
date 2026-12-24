//! The part that talks to clients.

use std::io::{Read, Write};
use std::sync::Arc;
use std::time::{Duration, Instant};

use axum::body::Bytes;
use axum::extract::State;
use axum::http::{HeaderMap, Method, StatusCode, Uri, header};
use axum::response::{IntoResponse, Response};
use axum::routing::get;
use axum::{Json, Router};
use flate2::Compression;
use flate2::read::GzDecoder;
use flate2::write::GzEncoder;
use serde_json::json;
use tower_http::cors::{Any, CorsLayer};
use tracing::info;

use crate::App;
use crate::question::Question;

pub fn router(app: Arc<App>) -> Router {
    // Browsers ask before they use the data on another site.
    let cors = CorsLayer::new()
        .allow_origin(Any)
        .allow_methods([Method::GET, Method::HEAD, Method::OPTIONS])
        .allow_headers(Any)
        .max_age(Duration::from_secs(86400));
    Router::new()
        .route("/healthz", get(health))
        .route("/{*path}", get(answer))
        .fallback(async || not_found())
        .layer(cors)
        .with_state(app)
}

async fn health(State(app): State<Arc<App>>) -> Response {
    let root = app.config.storage.display().to_string();
    Json(json!({"status": "ok", "version": env!("CARGO_PKG_VERSION"), "storage_root": root})).into_response()
}

fn not_found() -> Response {
    (StatusCode::NOT_FOUND, Json(json!({"Error": "Not found."}))).into_response()
}

async fn answer(State(app): State<Arc<App>>, uri: Uri, headers: HeaderMap) -> Response {
    let start = Instant::now();
    let (path, query) = (uri.path(), uri.query().unwrap_or_default());
    let Some(question) = Question::parse(path, query) else {
        let path = format!("{path}/");
        if Question::parse(&path, query).is_none() {
            return not_found();
        }
        let location = if query.is_empty() { path } else { format!("{path}?{query}") };
        return (StatusCode::MOVED_PERMANENTLY, [(header::LOCATION, location)]).into_response();
    };
    let reply = app.answer(&question).await;
    let remark = if reply.repeated { " (again)" } else { "" };
    info!("{} {uri} in {} ms{remark}", reply.status.as_u16(), start.elapsed().as_millis());

    let common = [(header::CONTENT_TYPE, "application/json"), (header::VARY, "accept-encoding")];
    if accepts_gzip(&headers) {
        (reply.status, common, [(header::CONTENT_ENCODING, "gzip")], reply.body).into_response()
    } else {
        (reply.status, common, decompress(&reply.body)).into_response()
    }
}

fn accepts_gzip(headers: &HeaderMap) -> bool {
    let values = headers.get_all(header::ACCEPT_ENCODING).iter().filter_map(|value| value.to_str().ok());
    values.flat_map(|value| value.split(',')).any(|item| {
        let mut parts = item.split(';').map(str::trim);
        let name = parts.next().unwrap_or_default();
        (name.eq_ignore_ascii_case("gzip") || name == "*")
            && !parts.any(|part| part.strip_prefix("q=").and_then(|q| q.parse().ok()) == Some(0.0))
    })
}

pub fn compress(bytes: &[u8]) -> Bytes {
    let mut encoder = GzEncoder::new(Vec::with_capacity(bytes.len() / 4), Compression::new(3));
    // Writing to memory does not fail.
    let _ = encoder.write_all(bytes);
    encoder.finish().unwrap_or_default().into()
}

fn decompress(bytes: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(bytes.len() * 6);
    // We made it ourselves, so it is complete.
    let _ = GzDecoder::new(bytes).read_to_end(&mut out);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn encodings() {
        for (value, expected) in [
            ("gzip, deflate, br", true),
            ("br;q=1.0, GZIP;q=0.8", true),
            ("*", true),
            ("gzip;q=0", false),
            ("identity", false),
            ("", false),
        ] {
            let headers = HeaderMap::from_iter([(header::ACCEPT_ENCODING, value.parse().unwrap())]);
            assert_eq!(accepts_gzip(&headers), expected, "{value}");
        }
        assert!(!accepts_gzip(&HeaderMap::new()));
        assert_eq!(
            decompress(&compress("something".repeat(1000).as_bytes())),
            "something".repeat(1000).as_bytes()
        );
    }
}
