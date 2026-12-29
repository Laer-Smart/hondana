//! Asks hondana's own routes, in this process, so that a tool does what the page does and
//! nothing else: same checks, same code. There is no network and no sign-in; whoever can run
//! `hondana mcp` has the data folder anyway.

use std::path::Path;

use crate::ai::Settings;

use anyhow::{Context, Result, bail};
use axum::body::Body;
use axum::http::{Method, Request};
use serde_json::{Value, json};
use tower::ServiceExt;

/// The data folder and the settings a tool runs with.
pub(super) type Env<'a> = (&'a Path, &'a Settings);

/// The most a route may answer. Pictures are never asked for.
const MAX_ANSWER: usize = 8 * 1024 * 1024;

/// Percent-encodes a value for a query string.
pub(super) fn encode(text: &str) -> String {
    text.bytes()
        .map(|b| match b {
            b'a'..=b'z' | b'A'..=b'Z' | b'0'..=b'9' | b'-' | b'.' | b'_' => {
                char::from(b).to_string()
            }
            _ => format!("%{b:02X}"),
        })
        .collect()
}

fn ask(env: &Env, method: Method, path: &str, body: Option<&Value>) -> Result<Value> {
    let router = crate::web::local(
        env.0,
        env.1.suwayomi.as_deref(),
        env.1.miwayomi.as_deref(),
        env.1.shorts.as_deref(),
    )?;
    let request = Request::builder().method(method).uri(path);
    let request = match body {
        Some(body) => request
            .header("content-type", "application/json")
            .body(Body::from(body.to_string())),
        None => request.body(Body::empty()),
    }?;
    // Routes move their work to blocking threads, so they need a runtime to run in. A thread
    // of their own, because this one may already belong to a runtime, which cannot be nested.
    let (status, bytes) = std::thread::scope(|scope| {
        scope
            .spawn(|| {
                let runtime = tokio::runtime::Builder::new_current_thread()
                    .enable_all()
                    .build()
                    .context("cannot start")?;
                Ok::<_, anyhow::Error>(runtime.block_on(async {
                    let response = router.oneshot(request).await.expect("routes do not fail");
                    let status = response.status();
                    let bytes = axum::body::to_bytes(response.into_body(), MAX_ANSWER).await;
                    (status, bytes)
                }))
            })
            .join()
            .map_err(|_| anyhow::anyhow!("the request failed"))?
    })?;
    let bytes = bytes.context("the answer is too large")?;
    if !status.is_success() {
        let text = String::from_utf8_lossy(&bytes);
        let message = serde_json::from_str::<Value>(&text)
            .ok()
            .and_then(|v| v["error"].as_str().map(str::to_owned))
            .unwrap_or_else(|| text.trim().to_owned());
        let message: String = message.chars().take(300).collect();
        bail!("{message} (HTTP {})", status.as_u16());
    }
    if bytes.is_empty() {
        return Ok(json!({ "ok": true }));
    }
    serde_json::from_slice(&bytes).context("the answer is not JSON")
}

pub(super) fn get(data: &Env, path: &str, query: &[(&str, String)]) -> Result<Value> {
    let query: Vec<String> = query
        .iter()
        .map(|(name, value)| format!("{name}={}", encode(value)))
        .collect();
    let path = if query.is_empty() {
        path.to_owned()
    } else {
        format!("{path}?{}", query.join("&"))
    };
    ask(data, Method::GET, &path, None)
}

pub(super) fn post(data: &Env, path: &str, body: &Value) -> Result<Value> {
    ask(data, Method::POST, path, Some(body))
}

/// One window of a list: what to show, and where the next one starts if there is more.
pub(super) fn window(
    items: Vec<Value>,
    offset: usize,
    limit: Option<usize>,
    (default, most): (usize, usize),
) -> (Vec<Value>, Option<usize>) {
    let limit = limit.unwrap_or(default).clamp(1, most);
    let total = items.len();
    let shown: Vec<Value> = items.into_iter().skip(offset).take(limit).collect();
    let end = offset.saturating_add(shown.len());
    (shown, (end < total).then_some(end))
}

/// A text from outside, cut to a length that fits an agent's attention.
pub(super) fn short(text: &Value, chars: usize) -> Value {
    match text.as_str() {
        Some(t) if t.chars().count() > chars => {
            format!("{}…", t.chars().take(chars).collect::<String>()).into()
        }
        _ => text.clone(),
    }
}
