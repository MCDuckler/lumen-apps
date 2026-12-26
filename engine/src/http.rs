//! Request plumbing: handlers are plain blocking functions `fn(&App, Rq) -> Res<Response>` run
//! on the blocking pool; errors come back as `{"detail": …}`.

use crate::App;
use axum::body::Body;
use axum::extract::{Path, RawQuery, State};
use axum::http::{header, HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use serde_json::{json, Value};
use std::collections::HashMap;
use std::sync::Arc;

#[derive(Debug)]
pub struct Error {
    pub status: u16,
    pub detail: Value,
    /// More fields of the answer (null: none).
    pub extra: Value,
}

impl Error {
    pub fn new(status: u16, detail: impl Into<Value>) -> Error {
        Error { status, detail: detail.into(), extra: Value::Null }
    }
    pub fn with(mut self, extra: Value) -> Error {
        self.extra = extra;
        self
    }
}
pub type Res<T> = Result<T, Error>;

pub fn bad<T>(status: u16, detail: impl Into<Value>) -> Res<T> {
    Err(Error::new(status, detail))
}

impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{} {}", self.status, self.detail)
    }
}
impl From<rusqlite::Error> for Error {
    fn from(e: rusqlite::Error) -> Self {
        eprintln!("engine: database: {e}");
        Error::new(500, format!("database: {e}"))
    }
}
impl From<std::io::Error> for Error {
    fn from(e: std::io::Error) -> Self {
        Error::new(500, e.to_string())
    }
}
/// Plain-text failures (decoders, renderer).
impl From<String> for Error {
    fn from(e: String) -> Self {
        Error::new(500, e)
    }
}
impl IntoResponse for Error {
    fn into_response(self) -> Response {
        let mut o = json!({"detail": self.detail});
        for (k, v) in self.extra.as_object().into_iter().flatten() {
            o[k] = v.clone();
        }
        (StatusCode::from_u16(self.status).unwrap_or(StatusCode::INTERNAL_SERVER_ERROR), axum::Json(o)).into_response()
    }
}

pub struct Rq {
    pub path: HashMap<String, String>,
    pub query: HashMap<String, String>,
    pub headers: HeaderMap,
    pub body: axum::body::Bytes,
}

impl Rq {
    /// A path segment.
    pub fn p(&self, k: &str) -> &str {
        self.path.get(k).map_or("", String::as_str)
    }
    pub fn id(&self, k: &str) -> Res<i64> {
        self.p(k).parse().or_else(|_| bad(422, format!("{k} must be a number")))
    }
    pub fn q(&self, k: &str) -> Option<&str> {
        self.query.get(k).map(String::as_str)
    }
    pub fn q_int(&self, k: &str, lo: i64, hi: i64) -> Res<Option<i64>> {
        match self.q(k).filter(|v| !v.is_empty()).map(str::parse::<i64>) {
            None => Ok(None),
            Some(Ok(n)) if (lo..=hi).contains(&n) => Ok(Some(n)),
            _ => bad(422, format!("{k} must be a whole number between {lo} and {hi}")),
        }
    }
    pub fn q_bool(&self, k: &str) -> Option<bool> {
        self.q(k).filter(|v| !v.is_empty()).map(|v| matches!(v.to_ascii_lowercase().as_str(), "1" | "true" | "yes" | "on" | "only"))
    }
    pub fn json(&self) -> Res<Value> {
        serde_json::from_slice(&self.body).or_else(|e| bad(422, format!("body: {e}")))
    }
    /// The client's own id (X-Client-Id), stored with its changes so it can skip them.
    pub fn origin(&self) -> Option<String> {
        let v: String = self.headers.get("x-client-id")?.to_str().ok()?.trim().chars().take(64).collect();
        (!v.is_empty()).then_some(v)
    }
}

/// `body[key]` as a list of texts, 1..=max of them.
pub fn strings(body: &Value, key: &str, max: usize) -> Res<Vec<String>> {
    match body[key].as_array().map(|a| a.iter().map(|v| v.as_str().map(str::to_string)).collect::<Option<Vec<_>>>()) {
        Some(Some(v)) if !v.is_empty() && v.len() <= max => Ok(v),
        _ => bad(422, format!("{key}: a list of 1 to {max} texts is required")),
    }
}

/// `body[key]`: a trimmed text of 1..=max characters.
pub fn name(body: &Value, key: &str, max: usize) -> Res<String> {
    match body[key].as_str().map(str::trim) {
        Some(s) if !s.is_empty() && s.chars().count() <= max => Ok(s.to_string()),
        _ => bad(422, format!("{key}: a text of 1 to {max} characters is required")),
    }
}

fn unescape(s: &str) -> String {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        match b[i] {
            b'%' if b.get(i + 1).is_some_and(u8::is_ascii_hexdigit) && b.get(i + 2).is_some_and(u8::is_ascii_hexdigit) => {
                out.push(u8::from_str_radix(&s[i + 1..i + 3], 16).unwrap_or(b'?'));
                i += 3;
                continue;
            }
            b'+' => out.push(b' '),
            c => out.push(c),
        }
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

pub fn parse_query(q: &str) -> HashMap<String, String> {
    q.split('&').filter(|p| !p.is_empty()).map(|p| p.split_once('=').unwrap_or((p, ""))).map(|(k, v)| (unescape(k), unescape(v))).collect()
}

/// Wraps a blocking handler for axum.
pub fn h(
    f: fn(&Arc<App>, Rq) -> Res<Response>,
) -> impl Fn(State<Arc<App>>, Option<Path<HashMap<String, String>>>, RawQuery, HeaderMap, axum::body::Bytes) -> std::pin::Pin<Box<dyn std::future::Future<Output = Response> + Send>> + Clone {
    move |State(app), path, RawQuery(query), headers, body| {
        Box::pin(async move {
            let rq = Rq { path: path.map(|p| p.0).unwrap_or_default(), query: parse_query(query.as_deref().unwrap_or("")), headers, body };
            match tokio::task::spawn_blocking(move || f(&app, rq)).await {
                Ok(Ok(r)) => r,
                Ok(Err(e)) => e.into_response(),
                Err(e) => Error::new(500, format!("internal error: {e}")).into_response(),
            }
        })
    }
}

pub fn ok(v: Value) -> Res<Response> {
    Ok(axum::Json(v).into_response())
}

pub const IMMUTABLE: &str = "public, max-age=31536000, immutable";
pub const NO_STORE: &str = "no-store";
pub const DAY: &str = "private, max-age=86400";

pub fn bytes(data: Vec<u8>, mime: &str, cache: &str) -> Res<Response> {
    Ok(([(header::CONTENT_TYPE, mime.to_string()), (header::CACHE_CONTROL, cache.to_string())], Body::from(data)).into_response())
}

pub fn file(p: &std::path::Path, mime: &str, cache: &str) -> Res<Response> {
    bytes(std::fs::read(p)?, mime, cache)
}

/// `attachment` with an ASCII-safe name.
pub fn download(data: Vec<u8>, mime: &str, name: &str) -> Res<Response> {
    let safe: String = name.chars().map(|c| if c.is_ascii() && !c.is_ascii_control() && c != '"' && c != '\\' { c } else { '_' }).collect();
    let mut r = bytes(data, mime, NO_STORE)?;
    if let Ok(v) = format!("attachment; filename=\"{safe}\"").parse() {
        r.headers_mut().insert(header::CONTENT_DISPOSITION, v);
    }
    Ok(r)
}
