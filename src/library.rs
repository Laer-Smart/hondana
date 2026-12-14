//! Manga library and reader.

use axum::Router;

use crate::web::Shared;

pub fn router() -> Router<Shared> {
    Router::new()
}
