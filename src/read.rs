//! The word-tapping reader: see `docs/reader.md`.

use axum::Router;
use axum::http::header;
use axum::response::IntoResponse;
use axum::routing::get;

use crate::web::Shared;

fn file(kind: &'static str, body: &'static str) -> impl IntoResponse {
    ([(header::CONTENT_TYPE, kind)], body)
}

pub fn router() -> Router<Shared> {
    Router::new()
        .route(
            "/read",
            get(|| async { file("text/html; charset=utf-8", include_str!("web/read.html")) }),
        )
        .route(
            "/read.js",
            get(|| async { file("text/javascript", include_str!("web/read.js")) }),
        )
        .route(
            "/read.css",
            get(|| async { file("text/css", include_str!("web/read.css")) }),
        )
        .route(
            "/tokens.css",
            get(|| async { file("text/css", include_str!("web/tokens.css")) }),
        )
        .route(
            "/gloss.js",
            get(|| async { file("text/javascript", include_str!("web/gloss.js")) }),
        )
        .route(
            "/palette.js",
            get(|| async { file("text/javascript", include_str!("web/palette.js")) }),
        )
}
