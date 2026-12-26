//! What edits are made with: presets, LUTs and their collections, light leaks and borders.

use crate::db::now;
use crate::http::{bad, file, name, ok, Res, Rq, IMMUTABLE};
use crate::{edits, events, media, recipe, App};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use rusqlite::{params, Connection, OptionalExtension, Row};
use serde_json::{json, Value};
use std::collections::HashSet;
use std::path::PathBuf;
use std::sync::Arc;

fn preset_row(r: &Row) -> rusqlite::Result<Value> {
    let j: String = r.get("recipe_json")?;
    Ok(json!({"id": r.get::<_, i64>("id")?, "name": r.get::<_, String>("name")?, "shape": r.get::<_, Option<String>>("shape")?, "color": r.get::<_, Option<String>>("color")?,
              "created_at": r.get::<_, f64>("created_at")?, "updated_at": r.get::<_, f64>("updated_at")?, "recipe": serde_json::from_str::<Value>(&j).unwrap_or_else(|_| json!({}))}))
}

pub fn preset(app: &App, id: i64) -> Res<Value> {
    match app.db.conn()?.query_row("SELECT * FROM presets WHERE id=?", [id], preset_row).optional()? {
        Some(p) => Ok(p),
        None => bad(404, "preset not found"),
    }
}

pub fn r_presets(app: &Arc<App>, _: Rq) -> Res<Response> {
    let c = app.db.conn()?;
    let v = c
        .prepare("SELECT p.*, (SELECT COUNT(*) FROM saved_edits e WHERE e.preset_id=p.id) AS linked FROM presets p ORDER BY p.name COLLATE NOCASE")?
        .query_map([], |r| {
            let mut p = preset_row(r)?;
            p["linked_count"] = json!(r.get::<_, i64>("linked")?);
            Ok(p)
        })?
        .collect::<Result<Vec<_>, _>>()?;
    ok(json!({"items": v}))
}

/// The icon parts of a request: None = not mentioned, Some(None) = cleared.
fn icon(b: &Value) -> Res<[Option<Option<String>>; 2]> {
    let get = |k: &str| b.get(k).map(|v| v.as_str().filter(|s| !s.is_empty()).map(str::to_string));
    let (shape, color) = (get("shape"), get("color"));
    if let Some(Some(s)) = &shape {
        if !["circle", "square", "triangle", "diamond", "star", "hexagon"].contains(&s.as_str()) {
            return bad(422, format!("unknown shape: {s}"));
        }
    }
    if let Some(Some(c)) = &color {
        let h = c.trim_start_matches('#');
        if !(h.len() == 3 || h.len() == 6) || !h.bytes().all(|b| b.is_ascii_hexdigit()) {
            return bad(422, format!("invalid color: {c}"));
        }
    }
    Ok([shape, color])
}

fn taken(r: rusqlite::Result<usize>, name: &str) -> Res<usize> {
    match r {
        Err(rusqlite::Error::SqliteFailure(e, _)) if e.code == rusqlite::ErrorCode::ConstraintViolation => bad(409, format!("name already exists: {name}")),
        r => Ok(r?),
    }
}

pub fn r_preset_create(app: &Arc<App>, rq: Rq) -> Res<Response> {
    let b = rq.json()?;
    let n = name(&b, "name", 64)?;
    let [shape, color] = icon(&b)?;
    let r = recipe::normalize(&b["recipe"])?;
    let c = app.db.conn()?;
    taken(c.execute("INSERT INTO presets(name, recipe_json, shape, color, created_at, updated_at) VALUES(?1, ?2, ?3, ?4, ?5, ?5)", params![n, r.to_string(), shape.flatten(), color.flatten(), now()]), &n)?;
    let id = c.last_insert_rowid();
    drop(c);
    events::record(app, "preset", None, json!({"id": id}), rq.origin().as_deref())?;
    Ok((StatusCode::CREATED, axum::Json(preset(app, id)?)).into_response())
}

pub fn r_preset_update(app: &Arc<App>, rq: Rq) -> Res<Response> {
    let (id, b) = (rq.id("id")?, rq.json()?);
    let [shape, color] = icon(&b)?;
    let n = if b["name"].is_null() { None } else { Some(name(&b, "name", 64)?) };
    let r = if b["recipe"].is_null() { None } else { Some(recipe::normalize(&b["recipe"])?.to_string()) };
    let hit = taken(
        app.db.conn()?.execute(
            "UPDATE presets SET name=COALESCE(?1,name), recipe_json=COALESCE(?2,recipe_json), shape=CASE WHEN ?3 THEN ?4 ELSE shape END, color=CASE WHEN ?5 THEN ?6 ELSE color END, updated_at=?7 WHERE id=?8",
            params![n, r, shape.is_some(), shape.flatten(), color.is_some(), color.flatten(), now(), id],
        ),
        n.as_deref().unwrap_or(""),
    )?;
    if hit == 0 {
        return bad(404, "preset not found");
    }
    events::record(app, "preset", None, json!({"id": id}), rq.origin().as_deref())?;
    ok(preset(app, id)?)
}

pub fn r_preset_delete(app: &Arc<App>, rq: Rq) -> Res<Response> {
    let id = rq.id("id")?;
    let c = app.db.conn()?;
    c.execute("UPDATE saved_edits SET preset_id=NULL WHERE preset_id=?", [id])?;
    if c.execute("DELETE FROM presets WHERE id=?", [id])? == 0 {
        return bad(404, "preset not found");
    }
    drop(c);
    events::record(app, "preset", None, json!({"id": id, "deleted": true}), rq.origin().as_deref())?;
    ok(json!({"deleted": true}))
}

fn linked(c: &Connection, id: i64) -> rusqlite::Result<Vec<String>> {
    c.prepare("SELECT photo_id FROM saved_edits WHERE preset_id=?")?.query_map([id], |r| r.get(0))?.collect()
}

pub fn r_preset_photos(app: &Arc<App>, rq: Rq) -> Res<Response> {
    let v = linked(&*app.db.conn()?, rq.id("id")?)?;
    ok(json!({"count": v.len(), "ids": v}))
}

/// The preset's current recipe onto every photo still linked to it.
pub fn r_preset_apply(app: &Arc<App>, rq: Rq) -> Res<Response> {
    let id = rq.id("id")?;
    let r = recipe::normalize(&preset(app, id)?["recipe"])?;
    let mut c = app.db.conn()?;
    let tx = c.transaction()?;
    let ids = linked(&tx, id)?;
    for i in &ids {
        edits::put(&tx, i, &r, Some(id), None, false)?;
    }
    tx.commit()?;
    drop(c);
    ids.iter().for_each(|i| app.thumbs.soon(i));
    events::record_many(app, "edit", &ids, None, json!({"preset_id": id}), rq.origin().as_deref())?;
    ok(json!({"updated": ids.len(), "ids": ids}))
}

// ------------------------------------------------------------------ LUT collections

pub fn r_collections(app: &Arc<App>, _: Rq) -> Res<Response> {
    let c = app.db.conn()?;
    let mut st = c.prepare("SELECT lut_name FROM lut_collection_members WHERE collection_id=? ORDER BY added_at")?;
    let mut v = c
        .prepare("SELECT id, name, kind, created_at FROM lut_collections ORDER BY kind DESC, name COLLATE NOCASE")?
        .query_map([], |r| Ok(json!({"id": r.get::<_, i64>(0)?, "name": r.get::<_, String>(1)?, "kind": r.get::<_, String>(2)?, "created_at": r.get::<_, f64>(3)?})))?
        .collect::<Result<Vec<_>, _>>()?;
    for o in &mut v {
        o["members"] = json!(st.query_map([o["id"].as_i64()], |r| r.get::<_, String>(0))?.collect::<Result<Vec<_>, _>>()?);
    }
    ok(json!({"items": v}))
}

pub fn r_collection_create(app: &Arc<App>, rq: Rq) -> Res<Response> {
    let n = name(&rq.json()?, "name", 64)?;
    let c = app.db.conn()?;
    taken(c.execute("INSERT INTO lut_collections(name, kind, created_at) VALUES(?, 'user', ?)", params![n, now()]), &n)?;
    Ok((StatusCode::CREATED, axum::Json(json!({"id": c.last_insert_rowid(), "name": n, "kind": "user", "members": []}))).into_response())
}

pub fn r_collection_rename(app: &Arc<App>, rq: Rq) -> Res<Response> {
    let (id, n) = (rq.id("id")?, name(&rq.json()?, "name", 64)?);
    if taken(app.db.conn()?.execute("UPDATE lut_collections SET name=? WHERE id=? AND kind='user'", params![n, id]), &n)? == 0 {
        return bad(404, "collection not found");
    }
    ok(json!({"id": id, "name": n}))
}

pub fn r_collection_delete(app: &Arc<App>, rq: Rq) -> Res<Response> {
    if app.db.conn()?.execute("DELETE FROM lut_collections WHERE id=? AND kind='user'", [rq.id("id")?])? == 0 {
        return bad(404, "collection not found");
    }
    ok(json!({"deleted": true}))
}

fn member(c: &Connection, id: i64, lut: &str, add: bool) -> Res<bool> {
    if add {
        if !c.prepare("SELECT 1 FROM lut_collections WHERE id=?")?.exists([id])? {
            return bad(404, "collection not found");
        }
        return Ok(c.execute("INSERT OR IGNORE INTO lut_collection_members(collection_id, lut_name, added_at) VALUES(?, ?, ?)", params![id, lut, now()])? > 0);
    }
    Ok(c.execute("DELETE FROM lut_collection_members WHERE collection_id=? AND lut_name=?", params![id, lut])? > 0)
}

fn favorites(c: &Connection) -> rusqlite::Result<i64> {
    c.execute("INSERT INTO lut_collections(name, kind, created_at) SELECT 'Favorites', 'favorites', ? WHERE NOT EXISTS (SELECT 1 FROM lut_collections WHERE kind='favorites')", [now()])?;
    c.query_row("SELECT id FROM lut_collections WHERE kind='favorites' LIMIT 1", [], |r| r.get(0))
}

pub fn r_member_add(app: &Arc<App>, rq: Rq) -> Res<Response> {
    ok(json!({"added": member(&*app.db.conn()?, rq.id("id")?, &name(&rq.json()?, "lut_name", 512)?, true)?}))
}
pub fn r_member_remove(app: &Arc<App>, rq: Rq) -> Res<Response> {
    ok(json!({"removed": member(&*app.db.conn()?, rq.id("id")?, rq.q("lut_name").unwrap_or(""), false)?}))
}
pub fn r_favorite_add(app: &Arc<App>, rq: Rq) -> Res<Response> {
    let c = app.db.conn()?;
    let id = favorites(&c)?;
    ok(json!({"collection_id": id, "added": member(&c, id, &name(&rq.json()?, "lut_name", 512)?, true)?}))
}
pub fn r_favorite_remove(app: &Arc<App>, rq: Rq) -> Res<Response> {
    let c = app.db.conn()?;
    let id = favorites(&c)?;
    ok(json!({"collection_id": id, "removed": member(&c, id, rq.q("lut_name").unwrap_or(""), false)?}))
}

// ------------------------------------------------------------------ files

/// PNGs in `dirs` by their name relative to it; a name in an earlier folder wins.
fn pngs(dirs: &[PathBuf]) -> Vec<(String, PathBuf)> {
    let mut seen = HashSet::new();
    let mut out = Vec::new();
    for d in dirs {
        for e in walkdir::WalkDir::new(d).follow_links(true).sort_by_file_name().into_iter().flatten().filter(|e| e.file_type().is_file() && media::ext(e.path()) == "png") {
            let rel = e.path().strip_prefix(d).unwrap_or(e.path()).to_string_lossy().to_string();
            if seen.insert(rel.clone()) {
                out.push((rel, e.into_path()));
            }
        }
    }
    out
}

pub fn r_luts(app: &Arc<App>, _: Rq) -> Res<Response> {
    let v: Vec<Value> = pngs(&app.cfg.luts_dirs)
        .into_iter()
        .filter_map(|(n, p)| {
            let (w, h) = image::image_dimensions(&p).ok()?;
            let folder = n.rsplit_once('/').map_or(".", |x| x.0).to_string();
            Some(json!({"name": n, "folder": folder, "size": p.metadata().ok()?.len(), "width": w, "height": h}))
        })
        .collect();
    ok(json!({"items": v}))
}

pub fn r_lut(app: &Arc<App>, rq: Rq) -> Res<Response> {
    match app.lut_path(rq.p("name")) {
        Some(p) => file(&p, "image/png", IMMUTABLE),
        None => bad(404, "lut not found"),
    }
}

pub fn r_overlays(app: &Arc<App>, rq: Rq) -> Res<Response> {
    let dirs = match rq.p("kind") {
        "leaks" => &app.cfg.leaks_dirs,
        "borders" => &app.cfg.borders_dirs,
        _ => return bad(404, "not found"),
    };
    let v: Vec<Value> = pngs(dirs).into_iter().filter(|(n, _)| !n.contains('/')).filter_map(|(n, p)| Some(json!({"name": n, "size": p.metadata().ok()?.len()}))).collect();
    ok(json!({"items": v}))
}

pub fn r_overlay(app: &Arc<App>, rq: Rq) -> Res<Response> {
    match app.overlay_path(rq.p("kind"), rq.p("name")) {
        Some(p) => file(&p, "image/png", IMMUTABLE),
        None => bad(404, "not found"),
    }
}
