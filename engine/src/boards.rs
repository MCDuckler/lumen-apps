//! Boards: free canvases to lay photos out on. An album has one of its own (following its
//! members); others stand free. Items carry client-made ids and the time of the last write
//! that won, so clients can work offline and push later; deletes leave a tombstone.

use crate::db::now;
use crate::http::{bad, ok, strings, Res, Rq};
use crate::{events, App};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use rusqlite::types::Value as Sql;
use rusqlite::{params, params_from_iter, Connection, OptionalExtension, Row};
use serde_json::{json, Map, Value};
use std::collections::HashSet;
use std::sync::Arc;

const KINDS: [&str; 7] = ["photo", "frame", "text", "note", "arrow", "shape", "pen"];
const GEOMETRY: [&str; 6] = ["x", "y", "w", "h", "rot", "z"];
/// A pen stroke with a few thousand points fits.
const MAX_DATA: usize = 64 * 1024;

fn valid_id(s: &str) -> bool {
    (1..=64).contains(&s.len()) && s.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
}

const SELECT: &str = "SELECT b.*, a.name AS album_name FROM boards b LEFT JOIN photo_albums a ON a.id=b.album_id";

fn board(r: &Row) -> rusqlite::Result<Value> {
    let cam: Option<String> = r.get("camera")?;
    // An album's board is always called like the album.
    let name: Option<String> = r.get("album_name")?;
    Ok(json!({"id": r.get::<_, i64>("id")?, "name": name.map_or_else(|| r.get("name"), Ok)?, "album_id": r.get::<_, Option<i64>>("album_id")?, "bg": r.get::<_, String>("bg")?,
              "camera": cam.and_then(|c| serde_json::from_str::<Value>(&c).ok()), "version": r.get::<_, i64>("version")?, "created_at": r.get::<_, f64>("created_at")?, "updated_at": r.get::<_, f64>("updated_at")?}))
}

fn item(r: &Row) -> rusqlite::Result<Value> {
    let data: String = r.get("data")?;
    let mut o = json!({"id": r.get::<_, String>("id")?, "kind": r.get::<_, String>("kind")?, "photo_id": r.get::<_, Option<String>>("photo_id")?, "parent": r.get::<_, Option<String>>("parent")?,
                       "data": serde_json::from_str::<Value>(&data).unwrap_or_else(|_| json!({})), "updated_at": r.get::<_, f64>("updated_at")?});
    for g in GEOMETRY {
        o[g] = json!(r.get::<_, f64>(g)?);
    }
    if r.get::<_, Option<f64>>("deleted_at")?.is_some() {
        o["deleted"] = json!(true);
    }
    Ok(o)
}

/// The board with its items; with `since` only those written after it, deleted ones included.
pub fn get(app: &App, id: i64, since: Option<f64>) -> Res<Value> {
    let c = app.db.conn()?;
    let Some(mut b) = c.query_row(&format!("{SELECT} WHERE b.id=?"), [id], board).optional()? else { return bad(404, "board not found") };
    b["items"] = c
        .prepare("SELECT * FROM board_items WHERE board_id=?1 AND CASE WHEN ?2 IS NULL THEN deleted_at IS NULL ELSE updated_at > ?2 END ORDER BY z, id")?
        .query_map(params![id, since], item)?
        .collect::<Result<Vec<_>, _>>()?
        .into();
    Ok(b)
}

fn create(app: &App, name: &str, album: Option<i64>, origin: Option<&str>) -> Res<Value> {
    let c = app.db.conn()?;
    let mut name: String = name.trim().chars().take(120).collect();
    if let Some(a) = album {
        let n: Option<String> = c.query_row("SELECT name FROM photo_albums WHERE id=?", [a], |r| r.get(0)).optional()?;
        let Some(n) = n else { return bad(404, "album not found") };
        name = n;
        if c.prepare("SELECT 1 FROM boards WHERE album_id=?")?.exists([a])? {
            return bad(409, "album has a board");
        }
    }
    if name.is_empty() {
        return bad(422, "empty name");
    }
    c.execute("INSERT INTO boards(name, album_id, created_at, updated_at) VALUES(?1, ?2, ?3, ?3)", params![name, album, now()])?;
    let id = c.last_insert_rowid();
    drop(c);
    let b = get(app, id, None)?;
    note(app, "board", &b, json!({"version": b["version"]}), origin)?;
    Ok(b)
}

fn note(app: &App, kind: &str, b: &Value, mut payload: Value, origin: Option<&str>) -> Res<()> {
    payload["board_id"] = b["id"].clone();
    events::record(app, kind, b["album_id"].as_i64(), payload, origin).map(|_| ())
}

pub fn r_list(app: &Arc<App>, _: Rq) -> Res<Response> {
    let c = app.db.conn()?;
    let v = c
        .prepare(
            "SELECT b.*, a.name AS album_name, (SELECT COUNT(*) FROM board_items i WHERE i.board_id=b.id AND i.deleted_at IS NULL AND i.kind='photo') AS photos, \
             (SELECT i.photo_id FROM board_items i JOIN photos p ON p.id=i.photo_id WHERE i.board_id=b.id AND i.deleted_at IS NULL AND p.deleted_at IS NULL ORDER BY i.y, i.x LIMIT 1) AS cover_id \
             FROM boards b LEFT JOIN photo_albums a ON a.id=b.album_id ORDER BY b.updated_at DESC",
        )?
        .query_map([], |r| {
            let mut b = board(r)?;
            b["photos"] = json!(r.get::<_, i64>("photos")?);
            b["cover_id"] = json!(r.get::<_, Option<String>>("cover_id")?);
            Ok(b)
        })?
        .collect::<Result<Vec<_>, _>>()?;
    ok(json!({"items": v}))
}

pub fn r_create(app: &Arc<App>, rq: Rq) -> Res<Response> {
    let b = rq.json()?;
    let b = create(app, b["name"].as_str().unwrap_or(""), b["album_id"].as_i64(), rq.origin().as_deref())?;
    Ok((StatusCode::CREATED, axum::Json(b)).into_response())
}

pub fn r_get(app: &Arc<App>, rq: Rq) -> Res<Response> {
    ok(get(app, rq.id("id")?, rq.q("since").and_then(|s| s.parse().ok()))?)
}

/// The album's own board, made on first use.
pub fn r_album(app: &Arc<App>, rq: Rq) -> Res<Response> {
    let a = rq.id("id")?;
    let find = || -> Res<Option<i64>> { Ok(app.db.conn()?.query_row("SELECT id FROM boards WHERE album_id=?", [a], |r| r.get(0)).optional()?) };
    if let Some(id) = find()? {
        return ok(get(app, id, None)?);
    }
    match (create(app, "", Some(a), rq.origin().as_deref()), find()?) {
        (Err(_), Some(id)) => ok(get(app, id, None)?), // another client was first
        (r, _) => ok(r?),
    }
}

pub fn r_patch(app: &Arc<App>, rq: Rq) -> Res<Response> {
    let (id, body) = (rq.id("id")?, rq.json()?);
    let mut b = get(app, id, None)?;
    let c = app.db.conn()?;
    let mut shared = false;
    if let Some(n) = body["name"].as_str() {
        if !b["album_id"].is_null() {
            return bad(422, "an album board is named after its album");
        }
        if n.trim().is_empty() {
            return bad(422, "empty name");
        }
        c.execute("UPDATE boards SET name=? WHERE id=?", params![n.trim().chars().take(120).collect::<String>(), id])?;
        shared = true;
    }
    if let Some(bg) = body["bg"].as_str() {
        if !["plain", "dots", "grid"].contains(&bg) {
            return bad(422, "bg must be plain, dots or grid");
        }
        c.execute("UPDATE boards SET bg=? WHERE id=?", params![bg, id])?;
        shared = true;
    }
    if body["camera"].is_object() {
        let cam = &body["camera"];
        let (Some(x), Some(y), Some(z)) = (cam["x"].as_f64(), cam["y"].as_f64(), cam["zoom"].as_f64()) else { return bad(422, "camera needs x, y, zoom") };
        c.execute("UPDATE boards SET camera=? WHERE id=?", params![json!({"x": x, "y": y, "zoom": z}).to_string(), id])?;
    }
    // The camera is a view setting: others don't reload for it.
    if shared {
        c.execute("UPDATE boards SET version=version+1, updated_at=? WHERE id=?", params![now(), id])?;
    }
    drop(c);
    b = get(app, id, None)?;
    if shared {
        note(app, "board", &b, json!({"version": b["version"]}), rq.origin().as_deref())?;
    }
    if let Some(o) = b.as_object_mut() {
        o.remove("items");
    }
    ok(b)
}

pub fn r_delete(app: &Arc<App>, rq: Rq) -> Res<Response> {
    let id = rq.id("id")?;
    if app.db.conn()?.execute("DELETE FROM boards WHERE id=?", [id])? == 0 {
        return bad(404, "board not found");
    }
    note(app, "board_delete", &json!({"id": id}), json!({}), rq.origin().as_deref())?;
    ok(json!({"deleted": true}))
}

/// Checked column values from a whole item (`full`) or some of its fields.
fn clean(f: &Value, full: bool) -> Result<Vec<(&'static str, Sql)>, String> {
    let o: &Map<String, Value> = f.as_object().ok_or("an item must be an object")?;
    let mut out = Vec::new();
    if full || o.contains_key("kind") {
        let k = KINDS.iter().find(|k| f["kind"] == **k).ok_or("unknown item kind")?;
        out.push(("kind", Sql::Text(k.to_string())));
    }
    for g in GEOMETRY {
        match o.get(g) {
            Some(v) => {
                let v = v.as_f64().filter(|v| v.is_finite()).ok_or(format!("{g} must be a number"))?;
                if v < 0.0 && (g == "w" || g == "h") {
                    return Err(format!("{g} must be >= 0"));
                }
                out.push((g, Sql::Real(v)));
            }
            None if full => out.push((g, Sql::Real(0.0))),
            None => {}
        }
    }
    for k in ["photo_id", "parent"] {
        match o.get(k) {
            None if !full => {}
            None | Some(Value::Null) => out.push((k, Sql::Null)),
            Some(Value::String(s)) if k == "photo_id" || valid_id(s) => out.push((k, Sql::Text(s.clone()))),
            _ => return Err(format!("bad {k}")),
        }
    }
    if full || o.contains_key("data") {
        let d = match &f["data"] {
            Value::Null => json!({}),
            d if d.is_object() => d.clone(),
            _ => return Err("data must be an object".into()),
        };
        let s = d.to_string();
        if s.len() > MAX_DATA {
            return Err("data too large".into());
        }
        out.push(("data", Sql::Text(s)));
    }
    Ok(out)
}

struct Known {
    board: i64,
    kind: String,
    photo: Option<String>,
    at: f64,
    deleted: bool,
}

/// Ok(false): older than what's there.
fn apply(c: &Connection, bid: i64, op: &Value, members: Option<&HashSet<String>>, now: f64) -> Result<bool, String> {
    let kind = op["op"].as_str().unwrap_or("");
    let db = |e: rusqlite::Error| if e.to_string().contains("FOREIGN KEY") { "unknown photo".to_string() } else { e.to_string() };
    // A client clock ahead can't pin an item forever.
    let ts = if op["ts"].is_null() { now } else { op["ts"].as_f64().ok_or("ts must be a number")? }.min(now + 5.0);
    let id = op_id(op).filter(|i| valid_id(i)).ok_or("bad item id")?;
    let cur = c
        .query_row("SELECT board_id, kind, photo_id, updated_at, deleted_at IS NOT NULL FROM board_items WHERE id=?", [id], |r| Ok(Known { board: r.get(0)?, kind: r.get(1)?, photo: r.get(2)?, at: r.get(3)?, deleted: r.get(4)? }))
        .optional()
        .map_err(db)?;
    if cur.as_ref().is_some_and(|c| c.board != bid) {
        return Err("item belongs to another board".into());
    }
    if cur.as_ref().is_some_and(|c| ts <= c.at) {
        return Ok(false);
    }
    let member = |p: Option<&str>| match (p, members) {
        (None, _) => Err("photo item needs photo_id".to_string()),
        (Some(p), Some(m)) if !m.contains(p) => Err("photo is not in the album".to_string()),
        _ => Ok(()),
    };
    let text = |f: &[(&str, Sql)], k: &str| f.iter().find(|x| x.0 == k).map(|x| if let Sql::Text(s) = &x.1 { Some(s.clone()) } else { None });
    match kind {
        "put" => {
            let f = clean(&op["item"], true)?;
            if text(&f, "kind").flatten().as_deref() == Some("photo") {
                member(text(&f, "photo_id").flatten().as_deref())?;
            }
            let cols: Vec<&str> = f.iter().map(|x| x.0).collect();
            let vals = [Sql::Text(id.into()), Sql::Integer(bid), Sql::Real(ts)].into_iter().chain(f.iter().map(|x| x.1.clone()));
            c.execute(&format!("INSERT OR REPLACE INTO board_items(id, board_id, updated_at, {}) VALUES({})", cols.join(", "), crate::db::marks(3 + f.len())), params_from_iter(vals)).map_err(db)?;
        }
        "patch" => {
            // Moved after someone deleted it: the delete wins.
            let Some(cur) = cur.filter(|c| !c.deleted) else { return Ok(false) };
            let empty = json!({});
            let f = clean(if op["fields"].is_null() { &empty } else { &op["fields"] }, false)?;
            if text(&f, "kind").flatten().unwrap_or(cur.kind) == "photo" {
                member(text(&f, "photo_id").unwrap_or(cur.photo).as_deref())?;
            }
            let sets: String = f.iter().map(|x| format!("{}=?, ", x.0)).collect();
            c.execute(&format!("UPDATE board_items SET {sets}updated_at=? WHERE id=?"), params_from_iter(f.into_iter().map(|x| x.1).chain([Sql::Real(ts), Sql::Text(id.into())]))).map_err(db)?;
        }
        "del" => {
            // An id never seen here keeps a tombstone, so its late put can't land.
            c.execute(
                "INSERT INTO board_items(id, board_id, kind, updated_at, deleted_at) VALUES(?1, ?2, 'shape', ?3, ?3) ON CONFLICT(id) DO UPDATE SET deleted_at=?3, updated_at=?3",
                params![id, bid, ts],
            )
            .map_err(db)?;
        }
        _ => return Err("op must be put, patch or del".into()),
    }
    Ok(true)
}

fn op_id(op: &Value) -> Option<&str> {
    if op["op"] == "put" { op["item"]["id"].as_str() } else { op["id"].as_str() }
}

pub fn r_ops(app: &Arc<App>, rq: Rq) -> Res<Response> {
    let (bid, body) = (rq.id("id")?, rq.json()?);
    let Some(ops) = body["ops"].as_array().filter(|o| (1..=5000).contains(&o.len())) else { return bad(422, "ops: a list of 1 to 5000 is required") };
    let t = now();
    let mut c = app.db.conn()?;
    let tx = c.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
    let Some(album) = tx.query_row("SELECT album_id FROM boards WHERE id=?", [bid], |r| r.get::<_, Option<i64>>(0)).optional()? else { return bad(404, "board not found") };
    let members: Option<HashSet<String>> = match album {
        Some(a) => Some(tx.prepare("SELECT photo_id FROM photo_album_members WHERE album_id=?")?.query_map([a], |r| r.get(0))?.collect::<Result<_, _>>()?),
        None => None,
    };
    let (mut applied, mut stale, mut errors) = (Vec::new(), Vec::new(), Vec::new());
    for (n, op) in ops.iter().enumerate() {
        match apply(&tx, bid, op, members.as_ref(), t) {
            Ok(true) => applied.push(op_id(op)),
            Ok(false) => stale.push(op_id(op)),
            Err(e) => errors.push(json!({"index": n, "id": op_id(op), "error": e})),
        }
    }
    if !applied.is_empty() {
        tx.execute("UPDATE boards SET version=version+1, updated_at=? WHERE id=?", params![t, bid])?;
    }
    let version: i64 = tx.query_row("SELECT version FROM boards WHERE id=?", [bid], |r| r.get(0))?;
    tx.commit()?;
    drop(c);
    if !applied.is_empty() {
        events::record(app, "board_items", None, json!({"board_id": bid, "version": version, "n": applied.len()}), rq.origin().as_deref())?;
    }
    ok(json!({"applied": applied, "stale": stale, "errors": errors, "version": version}))
}

/// Which boards show each photo.
pub fn r_of_photos(app: &Arc<App>, rq: Rq) -> Res<Response> {
    let c = app.db.conn()?;
    let mut st = c.prepare("SELECT DISTINCT board_id FROM board_items WHERE deleted_at IS NULL AND photo_id=?")?;
    let mut o = Map::new();
    for i in strings(&rq.json()?, "photo_ids", 20000)? {
        let v = st.query_map([&i], |r| r.get::<_, i64>(0))?.collect::<Result<Vec<_>, _>>()?;
        if !v.is_empty() {
            o.insert(i, json!(v));
        }
    }
    ok(json!({"items": o}))
}

pub fn purge_tombstones(app: &App) -> Res<()> {
    app.db.conn()?.execute("DELETE FROM board_items WHERE deleted_at IS NOT NULL AND deleted_at < ?", [now() - 30.0 * 86400.0])?;
    Ok(())
}
