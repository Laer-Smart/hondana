//! Yomitan dictionaries and lookup.

use axum::Router;

use crate::web::Shared;

pub fn router() -> Router<Shared> {
    Router::new()
}
