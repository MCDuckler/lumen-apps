//! What clients follow: the change log (every write another client could care about, numbered)
//! and the live stream of it (Server-Sent Events) with scans, thumbnails and jobs mixed in.

use crate::db::now;
use crate::http::{Res, Rq};
use crate::App;
use axum::body::{Body, Bytes};
use axum::extract::State;
use axum::http::{header, HeaderMap};
use axum::response::{IntoResponse, Response};
use rusqlite::params;
use serde_json::{json, Value};
use std::sync::Arc;
use std::time::Duration;
use tokio::sync::{broadcast, mpsc};

pub struct Bus(broadcast::Sender<(&'static str, Value)>);

impl Bus {
    pub fn new() -> Bus {
        Bus(broadcast::channel(256).0)
    }
    /// Open event streams: windows and phones.
    pub fn listeners(&self) -> usize {
        self.0.receiver_count()
    }
    pub fn send(&self, event: &'static str, data: Value) {
        let _ = self.0.send((event, data)); // no listeners: nothing to do
    }
}

/// One change per photo; nothing when there are none. The last number given out.
pub fn record_many(app: &App, kind: &str, ids: &[String], album: Option<i64>, payload: Value, origin: Option<&str>) -> Res<Option<i64>> {
    if ids.is_empty() {
        return Ok(None);
    }
    let mut c = app.db.conn()?;
    let tx = c.transaction()?;
    {
        let mut st = tx.prepare("INSERT INTO changes(ts, kind, photo_id, album_id, payload, origin) VALUES(?,?,?,?,?,?)")?;
        let (t, p) = (now(), payload.to_string());
        for i in ids {
            st.execute(params![t, kind, i, album, p, origin])?;
        }
    }
    let seq = tx.last_insert_rowid();
    tx.commit()?;
    app.events.send("changes", json!({"head": seq}));
    Ok(Some(seq))
}

/// A change that isn't about one photo.
pub fn record(app: &App, kind: &str, album: Option<i64>, payload: Value, origin: Option<&str>) -> Res<i64> {
    let c = app.db.conn()?;
    c.execute("INSERT INTO changes(ts, kind, photo_id, album_id, payload, origin) VALUES(?,?,NULL,?,?,?)", params![now(), kind, album, payload.to_string(), origin])?;
    let seq = c.last_insert_rowid();
    drop(c);
    app.events.send("changes", json!({"head": seq}));
    Ok(seq)
}

pub fn head(app: &App) -> Res<i64> {
    Ok(app.db.conn()?.query_row("SELECT COALESCE(MAX(seq), 0) FROM changes", [], |r| r.get(0))?)
}

/// Changes after `seq`, oldest first, and whether there are more.
pub fn since(app: &App, seq: i64, limit: usize, exclude: Option<&str>) -> Res<(Vec<Value>, bool)> {
    let c = app.db.conn()?;
    let mut v = c
        .prepare_cached("SELECT seq, ts, kind, photo_id, album_id, payload, origin FROM changes WHERE seq > ?1 AND (?2 IS NULL OR origin IS NULL OR origin <> ?2) ORDER BY seq LIMIT ?3")?
        .query_map(params![seq, exclude, limit as i64 + 1], |r| {
            let p: String = r.get(5)?;
            Ok(json!({"seq": r.get::<_, i64>(0)?, "ts": r.get::<_, f64>(1)?, "kind": r.get::<_, String>(2)?, "photo_id": r.get::<_, Option<String>>(3)?,
                      "album_id": r.get::<_, Option<i64>>(4)?, "payload": serde_json::from_str::<Value>(&p).unwrap_or_else(|_| json!({})), "origin": r.get::<_, Option<String>>(6)?}))
        })?
        .collect::<Result<Vec<_>, _>>()?;
    let more = v.len() > limit;
    v.truncate(limit);
    Ok((v, more))
}

/// Changes older than three months: a client away for longer starts over anyway.
pub fn prune(app: &App) -> Res<()> {
    app.db.conn()?.execute("DELETE FROM changes WHERE ts < ?", [now() - 90.0 * 86400.0])?;
    Ok(())
}

pub fn changes(app: &Arc<App>, rq: Rq) -> Res<Response> {
    let s = rq.q_int("since", 0, i64::MAX)?.unwrap_or(0);
    let limit = rq.q_int("limit", 1, 5000)?.unwrap_or(1000);
    let (items, more) = since(app, s, limit as usize, rq.q("exclude_origin").filter(|o| !o.is_empty()))?;
    crate::http::ok(json!({"since": s, "items": items, "head": head(app)?, "more": more}))
}

fn frame(event: &str, data: &Value, id: Option<i64>) -> Bytes {
    let id = id.map_or(String::new(), |i| format!("id: {i}\n"));
    format!("{id}event: {event}\ndata: {data}\n\n").into()
}

/// `GET /api/events`. `change` events carry change-log rows (id = seq, so a reconnect with
/// Last-Event-ID resumes); everything else is a notification. A comment every 15 s keeps
/// idle connections open.
pub async fn stream(State(app): State<Arc<App>>, axum::extract::RawQuery(q): axum::extract::RawQuery, headers: HeaderMap) -> Response {
    let q = crate::http::parse_query(q.as_deref().unwrap_or(""));
    let from = q.get("since").cloned().or_else(|| headers.get("last-event-id").and_then(|v| v.to_str().ok()).map(str::to_string)).and_then(|s| s.parse::<i64>().ok());
    let exclude = q.get("exclude_origin").cloned().filter(|s| !s.is_empty());
    let mut bus = app.events.0.subscribe();
    let (tx, rx) = mpsc::channel::<Result<Bytes, std::convert::Infallible>>(64);
    tokio::spawn(async move {
        let a = app.clone();
        let Ok(Ok(h)) = tokio::task::spawn_blocking(move || head(&a)).await else { return };
        let mut cur = from.unwrap_or(h);
        if tx.send(Ok(frame("hello", &json!({"head": h, "since": cur}), None))).await.is_err() {
            return;
        }
        let mut behind = true;
        loop {
            while behind {
                let (a, e) = (app.clone(), exclude.clone());
                let Ok(Ok((rows, more))) = tokio::task::spawn_blocking(move || since(&a, cur, 500, e.as_deref())).await else { return };
                for r in &rows {
                    cur = r["seq"].as_i64().unwrap_or(cur);
                    if tx.send(Ok(frame("change", r, Some(cur)))).await.is_err() {
                        return;
                    }
                }
                behind = more;
            }
            let msg = match tokio::time::timeout(Duration::from_secs(15), bus.recv()).await {
                Err(_) => Bytes::from_static(b": ping\n\n"),
                Ok(Ok(("changes", _))) => {
                    behind = true;
                    continue;
                }
                Ok(Ok((ev, d))) => frame(ev, &d, None),
                // Too slow for the notifications: the changes are still complete.
                Ok(Err(broadcast::error::RecvError::Lagged(_))) => {
                    behind = true;
                    frame("resync", &json!({}), None)
                }
                Ok(Err(broadcast::error::RecvError::Closed)) => return,
            };
            if tx.send(Ok(msg)).await.is_err() {
                return;
            }
        }
    });
    ([(header::CONTENT_TYPE, "text/event-stream"), (header::CACHE_CONTROL, "no-store")], Body::from_stream(tokio_stream::wrappers::ReceiverStream::new(rx))).into_response()
}
