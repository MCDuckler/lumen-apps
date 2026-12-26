//! Saved edits: one recipe per photo, optionally linked to the preset it came from.

use crate::db::now;
use crate::http::{bad, ok, strings, Res, Rq};
use crate::{events, recipe, App};
use axum::response::Response;
use rusqlite::{params, Connection, OptionalExtension};
use serde_json::{json, Value};
use std::sync::Arc;

pub struct Edit {
    pub recipe: Value,
    pub updated_at: f64,
    pub preset_id: Option<i64>,
}

pub fn get(app: &App, id: &str) -> Res<Option<Edit>> {
    get_in(&*app.db.conn()?, id)
}

fn get_in(c: &Connection, id: &str) -> Res<Option<Edit>> {
    let r: Option<(String, f64, Option<i64>)> = c.query_row("SELECT recipe_json, updated_at, preset_id FROM saved_edits WHERE photo_id=?", [id], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?))).optional()?;
    // An unreadable recipe counts as no edit.
    Ok(r.and_then(|(j, updated_at, preset_id)| Some(Edit { recipe: recipe::normalize(&serde_json::from_str(&j).ok()?).ok()?, updated_at, preset_id })))
}

/// Saves a normalized recipe. Without a preset the photo stops being linked to one. With
/// `lww` a time not newer than the stored edit's loses (None).
pub fn put(c: &Connection, id: &str, r: &Value, preset: Option<i64>, ts: Option<f64>, lww: bool) -> rusqlite::Result<Option<f64>> {
    let t = ts.unwrap_or_else(now);
    let n = c.execute(
        "INSERT INTO saved_edits(photo_id, recipe_json, updated_at, preset_id) VALUES(?1, ?2, ?3, ?4) \
         ON CONFLICT(photo_id) DO UPDATE SET recipe_json=excluded.recipe_json, updated_at=excluded.updated_at, preset_id=excluded.preset_id WHERE ?5=0 OR saved_edits.updated_at < ?3",
        params![id, r.to_string(), t, preset, lww],
    )?;
    Ok((n > 0).then_some(t))
}

pub fn delete(c: &Connection, id: &str) -> rusqlite::Result<bool> {
    Ok(c.execute("DELETE FROM saved_edits WHERE photo_id=?", [id])? > 0)
}

pub fn editable(app: &App, id: &str) -> Res<()> {
    let k: Option<String> = app.db.conn()?.query_row("SELECT kind FROM photos WHERE id=?", [id], |r| r.get(0)).optional()?;
    match k.as_deref() {
        None => bad(404, "photo not found"),
        Some("video") => bad(422, "videos can't be edited"),
        _ => Ok(()),
    }
}

pub fn r_list(app: &Arc<App>, _: Rq) -> Res<Response> {
    let c = app.db.conn()?;
    let v = c.prepare("SELECT photo_id, updated_at FROM saved_edits ORDER BY updated_at DESC")?.query_map([], |r| Ok(json!({"photo_id": r.get::<_, String>(0)?, "updated_at": r.get::<_, f64>(1)?})))?.collect::<Result<Vec<_>, _>>()?;
    ok(json!({"items": v}))
}

pub fn r_get(app: &Arc<App>, rq: Rq) -> Res<Response> {
    editable(app, rq.p("id"))?;
    match get(app, rq.p("id"))? {
        Some(e) => ok(json!({"recipe": e.recipe, "preset_id": e.preset_id})),
        None => bad(404, "no saved edit"),
    }
}

pub fn r_put(app: &Arc<App>, rq: Rq) -> Res<Response> {
    let id = rq.p("id").to_string();
    let r = recipe::normalize(&rq.json()?)?;
    let preset = rq.q_int("preset_id", 0, i64::MAX)?;
    editable(app, &id)?;
    let t = put(&*app.db.conn()?, &id, &r, preset, None, false)?;
    events::record_many(app, "edit", std::slice::from_ref(&id), None, json!({"preset_id": preset, "updated_at": t}), rq.origin().as_deref())?;
    app.thumbs.soon(&id);
    ok(json!({"photo_id": id, "updated_at": t}))
}

pub fn r_delete(app: &Arc<App>, rq: Rq) -> Res<Response> {
    let id = rq.p("id").to_string();
    editable(app, &id)?;
    let removed = delete(&*app.db.conn()?, &id)?;
    events::record_many(app, "edit_delete", std::slice::from_ref(&id), None, json!({}), rq.origin().as_deref())?;
    app.thumbs.soon(&id);
    ok(json!({"removed": removed}))
}

/// One request for a whole selection: `preset` (linked), `recipe` (overwrite), `merge` (only
/// `fields` of `recipe` onto what each photo has: pasting edits), `clear`.
pub fn r_batch(app: &Arc<App>, rq: Rq) -> Res<Response> {
    let b = rq.json()?;
    let ids = strings(&b, "photo_ids", 20000)?;
    let mode = b["mode"].as_str().unwrap_or("").to_string();
    let mut preset = None;
    let base = match mode.as_str() {
        "preset" => {
            preset = b["preset_id"].as_i64();
            let Some(p) = preset else { return bad(422, "preset_id required") };
            recipe::normalize(&crate::looks::preset(app, p)?["recipe"])?
        }
        "recipe" | "merge" if b["recipe"].is_object() => recipe::normalize(&b["recipe"])?,
        "recipe" | "merge" => return bad(422, "recipe required"),
        "clear" => Value::Null,
        _ => return bad(422, "mode must be preset, recipe, merge or clear"),
    };
    let fields: Vec<&str> = recipe::field_names().filter(|f| b["fields"].as_array().is_some_and(|a| a.iter().any(|x| x == f))).collect();
    if mode == "merge" && fields.is_empty() {
        return bad(422, "fields required for merge");
    }
    let mut c = app.db.conn()?;
    let tx = c.transaction()?;
    let mut done = Vec::new();
    for id in &ids {
        if !tx.prepare_cached("SELECT 1 FROM photos WHERE id=? AND kind<>'video'")?.exists([id])? {
            continue;
        }
        match mode.as_str() {
            "clear" => {
                delete(&tx, id)?;
            }
            "merge" => {
                let mut r = get_in(&tx, id)?.map_or_else(recipe::default, |e| e.recipe);
                for f in &fields {
                    r[*f] = base[*f].clone();
                }
                put(&tx, id, &r, None, None, false)?;
            }
            _ => {
                put(&tx, id, &base, preset, None, false)?;
            }
        }
        done.push(id.clone());
    }
    tx.commit()?;
    drop(c);
    for id in &done {
        app.thumbs.soon(id);
    }
    let seq = events::record_many(app, if mode == "clear" { "edit_delete" } else { "edit" }, &done, None, json!({"preset_id": preset, "mode": mode}), rq.origin().as_deref())?;
    ok(json!({"ok": done.len(), "skipped": ids.len() - done.len(), "seq": seq}))
}
