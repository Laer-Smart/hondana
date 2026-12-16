//! A limit on password guessing, for a reverse proxy that does the signing in: it asks
//! `GET /gate` before it checks a password, and passes on the answer if that is not a success.
//! See `docs/login-gate.md`.

use std::collections::VecDeque;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use axum::Router;
use axum::http::{HeaderMap, StatusCode, header};
use axum::response::IntoResponse;
use axum::routing::get;

use crate::web::Shared;

const WINDOW: Duration = Duration::from_secs(15 * 60);
/// Tries from one address within the window.
const PER_ADDRESS: usize = 20;
/// Tries from everyone within the window, against guessing from many addresses.
const IN_ALL: usize = 200;

#[derive(Default)]
struct Tries(VecDeque<(Instant, String)>);

impl Tries {
    /// Counts a try, or says no. A refused try is not counted, so the list stays short.
    fn allow(&mut self, address: &str, now: Instant) -> bool {
        while self
            .0
            .front()
            .is_some_and(|(at, _)| now.duration_since(*at) >= WINDOW)
        {
            self.0.pop_front();
        }
        let theirs = self.0.iter().filter(|(_, a)| a == address).count();
        if self.0.len() >= IN_ALL || theirs >= PER_ADDRESS {
            return false;
        }
        self.0.push_back((now, address.to_owned()));
        true
    }
}

pub(crate) fn router() -> Router<Shared> {
    let tries = Arc::new(Mutex::new(Tries::default()));
    Router::new().route(
        "/gate",
        get(move |headers: HeaderMap| async move {
            // Cloudflare sets this and overwrites whatever the visitor sent.
            let address: String = headers
                .get("cf-connecting-ip")
                .and_then(|v| v.to_str().ok())
                .unwrap_or("")
                .chars()
                .take(64)
                .collect();
            if tries
                .lock()
                .expect("tries lock")
                .allow(&address, Instant::now())
            {
                StatusCode::NO_CONTENT.into_response()
            } else {
                let wait = WINDOW.as_secs().to_string();
                (
                    StatusCode::TOO_MANY_REQUESTS,
                    [(header::RETRY_AFTER, wait)],
                    "too many sign-in attempts, try again later",
                )
                    .into_response()
            }
        }),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn one_address_runs_out_and_recovers() {
        let mut tries = Tries::default();
        let start = Instant::now();
        assert!((0..PER_ADDRESS).all(|_| tries.allow("a", start)));
        assert!(!tries.allow("a", start));
        assert!(tries.allow("b", start));
        assert!(tries.allow("a", start + WINDOW));
    }

    #[test]
    fn many_addresses_run_out_together() {
        let mut tries = Tries::default();
        let now = Instant::now();
        assert!((0..IN_ALL).all(|i| tries.allow(&i.to_string(), now)));
        assert!(!tries.allow("new", now));
    }
}
