//! The card API that Manatan add-ons use, under /api/v1/srs.

use axum::Router;

use crate::web::Shared;

pub fn router() -> Router<Shared> {
    Router::new()
}
