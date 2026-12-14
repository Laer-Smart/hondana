//! The word-tapping reader: see `docs/reader.md`.

use axum::Router;
use axum::http::header;
use axum::routing::get;

use crate::web::Shared;

pub fn router() -> Router<Shared> {
    Router::new().route(
        "/tokens.css",
        get(|| async {
            (
                [(header::CONTENT_TYPE, "text/css")],
                include_str!("web/tokens.css"),
            )
        }),
    )
}
