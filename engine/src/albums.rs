//! Albums: named sets of photos in capture order or a hand-made one.

use crate::db::now;
use crate::http::{bad, name, ok, strings, Res, Rq};
use crate::{events, App};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use rusqlite::{params, Connection, OptionalExtension};
use serde_json::{json, Value};
use std::collections::HashSet;
use std::sync::Arc;

/// Hand-made: by position, members added before there was an order after them, by date.
pub const MEMBER_ORDER: &str = "CASE WHEN a.order_mode = 'manual' THEN COALESCE(m.position, 9e18) ELSE 0 END, COALESCE(p.capture_dt, ''), p.filename, m.photo_id";
const MANY: usize = 500_000;

fn members(c: &Connection, id: i64) -> rusqlite::Result<Vec<String>> {
    c.prepare(&format!("SELECT m.photo_id FROM photo_album_members m JOIN photo_albums a ON a.id=m.album_id LEFT JOIN photos p ON p.id=m.photo_id WHERE m.album_id=? ORDER BY {MEMBER_ORDER}"))?.query_map([id], |r| r.get(0))?.collect()
}

fn exists(c: &Connection, id: i64) -> Res<()> {
    if c.prepare("SELECT 1 FROM photo_albums WHERE id=?")?.exists([id])? { Ok(()) } else { bad(404, "album not found") }
}

fn taken<T>(r: rusqlite::Result<T>, what: &str) -> Res<T> {
    match r {
        Err(rusqlite::Error::SqliteFailure(e, _)) if e.code == rusqlite::ErrorCode::ConstraintViolation => bad(409, what),
        r => Ok(r?),
    }
}

/// Key photo: the chosen one while it is in the album and to be seen, else the best rated, newest.
/// (The bundled SQLite doesn't know the outer album in a subquery's ORDER BY, only in its WHERE.)
const COVER: &str = "COALESCE(\
     (SELECT p.id FROM photo_album_members m JOIN photos p ON p.id=m.photo_id WHERE m.album_id=a.id AND p.id=a.cover_photo_id AND p.rating>=0 AND p.deleted_at IS NULL AND p.missing_since IS NULL AND p.hidden=0), \
     (SELECT p.id FROM photo_album_members m JOIN photos p ON p.id=m.photo_id WHERE m.album_id=a.id AND p.rating>=0 AND p.deleted_at IS NULL AND p.missing_since IS NULL AND p.hidden=0 \
      ORDER BY p.favorite DESC, p.rating DESC, p.capture_dt DESC LIMIT 1))";

pub fn r_list(app: &Arc<App>, _: Rq) -> Res<Response> {
    let c = app.db.conn()?;
    let v = c
        .prepare(&format!(
            "SELECT a.id, a.name, a.created_at, a.order_mode, (SELECT COUNT(*) FROM photo_album_members m WHERE m.album_id=a.id), \
             (SELECT COUNT(*) FROM publish_targets t WHERE t.album_id=a.id), {COVER}, a.pinned, a.cover_photo_id IS NOT NULL FROM photo_albums a ORDER BY a.name COLLATE NOCASE"
        ))?
        .query_map([], |r| {
            Ok(json!({"id": r.get::<_, i64>(0)?, "name": r.get::<_, String>(1)?, "created_at": r.get::<_, f64>(2)?, "order_mode": r.get::<_, String>(3)?,
                      "count": r.get::<_, i64>(4)?, "published": r.get::<_, i64>(5)?, "cover_id": r.get::<_, Option<String>>(6)?,
                      "pinned": r.get::<_, bool>(7)?, "cover_chosen": r.get::<_, bool>(8)?}))
        })?
        .collect::<Result<Vec<_>, _>>()?;
    ok(json!({"items": v}))
}

pub fn r_get(app: &Arc<App>, rq: Rq) -> Res<Response> {
    let id = rq.id("id")?;
    let c = app.db.conn()?;
    let a: Option<Value> = c.query_row("SELECT name, created_at, order_mode FROM photo_albums WHERE id=?", [id], |r| Ok(json!({"id": id, "name": r.get::<_, String>(0)?, "created_at": r.get::<_, f64>(1)?, "order_mode": r.get::<_, String>(2)?}))).optional()?;
    let Some(mut a) = a else { return bad(404, "album not found") };
    a["members"] = json!(members(&c, id)?);
    ok(a)
}

pub fn r_of_photo(app: &Arc<App>, rq: Rq) -> Res<Response> {
    let c = app.db.conn()?;
    let v = c
        .prepare("SELECT a.id, a.name, (SELECT COUNT(*) FROM publish_targets t WHERE t.album_id=a.id) FROM photo_album_members m JOIN photo_albums a ON a.id=m.album_id WHERE m.photo_id=? ORDER BY a.name COLLATE NOCASE")?
        .query_map([rq.p("id")], |r| Ok(json!({"id": r.get::<_, i64>(0)?, "name": r.get::<_, String>(1)?, "published": r.get::<_, i64>(2)?})))?
        .collect::<Result<Vec<_>, _>>()?;
    ok(json!({"items": v}))
}

pub fn r_create(app: &Arc<App>, rq: Rq) -> Res<Response> {
    let n = name(&rq.json()?, "name", 64)?;
    let c = app.db.conn()?;
    taken(c.execute("INSERT INTO photo_albums(name, created_at) VALUES(?, ?)", params![n, now()]), "album exists")?;
    let id = c.last_insert_rowid();
    drop(c);
    events::record(app, "album", Some(id), json!({"name": n}), rq.origin().as_deref())?;
    Ok((StatusCode::CREATED, axum::Json(json!({"id": id, "name": n, "count": 0}))).into_response())
}

/// Changes what is given: `name`, `pinned`, `cover_id` (null: the engine's choice again).
pub fn r_change(app: &Arc<App>, rq: Rq) -> Res<Response> {
    let (id, b) = (rq.id("id")?, rq.json()?);
    let known = ["name", "pinned", "cover_id"].iter().any(|k| b.get(k).is_some());
    let new = if b.get("name").is_some() || !known { Some(name(&b, "name", 64)?) } else { None };
    let mut c = app.db.conn()?;
    let tx = c.transaction()?;
    exists(&tx, id)?;
    if let Some(n) = &new {
        taken(tx.execute("UPDATE photo_albums SET name=? WHERE id=?", params![n, id]), "album exists")?;
    }
    if let Some(p) = b["pinned"].as_bool() {
        tx.execute("UPDATE photo_albums SET pinned=? WHERE id=?", params![p, id])?;
    }
    if let Some(v) = b.get("cover_id") {
        if let Some(p) = v.as_str() {
            if !tx.prepare("SELECT 1 FROM photo_album_members WHERE album_id=? AND photo_id=?")?.exists(params![id, p])? {
                return bad(400, "the cover has to be in the album");
            }
        }
        tx.execute("UPDATE photo_albums SET cover_photo_id=? WHERE id=?", params![v.as_str(), id])?;
    }
    let n: String = tx.query_row("SELECT name FROM photo_albums WHERE id=?", [id], |r| r.get(0))?;
    tx.commit()?;
    drop(c);
    events::record(app, "album", Some(id), json!({"name": n}), rq.origin().as_deref())?;
    ok(json!({"id": id, "name": n}))
}

pub fn r_delete(app: &Arc<App>, rq: Rq) -> Res<Response> {
    let id = rq.id("id")?;
    exists(&*app.db.conn()?, id)?;
    // Its galleries go offline first: deleting the album drops their records, and nobody
    // would know any more that the photos are still on the web.
    let gone = crate::publish::unpublish_album(app, id)?;
    app.db.conn()?.execute("DELETE FROM photo_albums WHERE id=?", [id])?;
    events::record(app, "album_delete", Some(id), json!({}), rq.origin().as_deref())?;
    ok(json!({"deleted": true, "unpublished": gone}))
}

/// Adds photos at the end; unknown ids are skipped. How many were new.
pub fn add(app: &App, id: i64, ids: &[String], origin: Option<&str>) -> Res<usize> {
    let mut c = app.db.conn()?;
    let tx = c.transaction()?;
    exists(&tx, id)?;
    let mut pos: Option<f64> = tx.query_row("SELECT MAX(position) FROM photo_album_members WHERE album_id=?", [id], |r| r.get(0))?;
    let mut n = 0;
    for i in ids {
        pos = pos.map(|p| p + 1.0);
        n += tx.execute("INSERT OR IGNORE INTO photo_album_members(album_id, photo_id, added_at, position) SELECT ?, id, ?, ? FROM photos WHERE id=?", params![id, now(), pos, i])?;
    }
    tx.commit()?;
    drop(c);
    app.publisher.kick();
    events::record_many(app, "album_add", ids, Some(id), json!({}), origin)?;
    Ok(n)
}

/// Takes photos out, off the album's board too.
pub fn remove(app: &App, id: i64, ids: &[String], origin: Option<&str>) -> Res<usize> {
    let mut c = app.db.conn()?;
    let tx = c.transaction()?;
    let mut n = 0;
    for i in ids {
        n += tx.execute("DELETE FROM photo_album_members WHERE album_id=? AND photo_id=?", params![id, i])?;
        tx.execute("UPDATE board_items SET deleted_at=?1, updated_at=?1 WHERE deleted_at IS NULL AND photo_id=?2 AND board_id IN (SELECT id FROM boards WHERE album_id=?3)", params![now(), i, id])?;
    }
    tx.execute("UPDATE boards SET version=version+1 WHERE album_id=?", [id])?;
    tx.commit()?;
    drop(c);
    app.publisher.kick();
    events::record_many(app, "album_remove", ids, Some(id), json!({}), origin)?;
    Ok(n)
}

pub fn r_add(app: &Arc<App>, rq: Rq) -> Res<Response> {
    ok(json!({"added": add(app, rq.id("id")?, &strings(&rq.json()?, "photo_ids", MANY)?, rq.origin().as_deref())?}))
}
pub fn r_remove(app: &Arc<App>, rq: Rq) -> Res<Response> {
    ok(json!({"removed": remove(app, rq.id("id")?, &strings(&rq.json()?, "photo_ids", MANY)?, rq.origin().as_deref())?}))
}

fn ordered(app: &App, id: i64, mode: &str, origin: Option<&str>) -> Res<Response> {
    events::record(app, "album_order", Some(id), json!({"order_mode": mode}), origin)?;
    app.publisher.kick();
    ok(json!({"order_mode": mode, "members": members(&*app.db.conn()?, id)?}))
}

/// The listed members first, in that order; the rest keep theirs after them.
pub fn r_order(app: &Arc<App>, rq: Rq) -> Res<Response> {
    let (id, want) = (rq.id("id")?, strings(&rq.json()?, "photo_ids", MANY)?);
    let mut c = app.db.conn()?;
    let tx = c.transaction()?;
    exists(&tx, id)?;
    let cur = members(&tx, id)?;
    let all: HashSet<&String> = cur.iter().collect();
    let mut seen = HashSet::new();
    let order = want.iter().filter(|i| all.contains(i)).chain(&cur).filter(|i| seen.insert(i.as_str()));
    for (n, i) in order.enumerate() {
        tx.execute("UPDATE photo_album_members SET position=? WHERE album_id=? AND photo_id=?", params![n as f64, id, i])?;
    }
    tx.execute("UPDATE photo_albums SET order_mode='manual' WHERE id=?", [id])?;
    tx.commit()?;
    drop(c);
    ordered(app, id, "manual", rq.origin().as_deref())
}

/// Back to date keeps the positions, so manual brings the hand-made order back.
pub fn r_order_mode(app: &Arc<App>, rq: Rq) -> Res<Response> {
    let (id, b) = (rq.id("id")?, rq.json()?);
    let Some(mode @ ("date" | "manual")) = b["mode"].as_str() else { return bad(422, "mode must be date or manual") };
    if app.db.conn()?.execute("UPDATE photo_albums SET order_mode=? WHERE id=?", params![mode, id])? == 0 {
        return bad(404, "album not found");
    }
    ordered(app, id, mode, rq.origin().as_deref())
}
