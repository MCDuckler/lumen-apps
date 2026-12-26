//! Turning LUT looks into film simulations across the library, and back. A backup of every
//! recipe it touches is written first; the LUT stays in the recipe, unused while there is a
//! film; galleries stop syncing by themselves so thousands of photos don't upload unasked.

use crate::db::now;
use crate::http::{bad, ok, Error, Res, Rq};
use crate::{codec, events, recipe, App};
use axum::response::Response;
use rusqlite::params;
use serde_json::{json, Value};
use std::path::PathBuf;
use std::sync::Arc;

#[derive(Clone, Copy)]
enum Which {
    /// Colour LUTs; `true`: film photos' exposure too (tuned for LUTs, it overexposes the film)
    Colour(bool),
    BlackWhite,
}

fn bw_lut(r: &Value) -> bool {
    r["lut"]["name"].as_str().is_some_and(|n| n.starts_with("Black-and-White/"))
}

impl Which {
    fn wants(self, r: &Value) -> bool {
        let (film, lut) = (!r["film"].is_null(), !r["lut"].is_null());
        match self {
            Which::BlackWhite => !film && bw_lut(r),
            Which::Colour(_) if !film => lut && !bw_lut(r),
            Which::Colour(reset) => reset && r["exposure"] != 0.0,
        }
    }
    fn convert(self, r: &Value, stock: &str) -> Res<Value> {
        let mut r = r.clone();
        if r["film"].is_null() {
            r["film"] = json!({"stock": stock});
        }
        if !matches!(self, Which::Colour(false)) {
            r["exposure"] = json!(0.0);
        }
        recipe::normalize(&r)
    }
}

struct Row {
    id: String,
    recipe: Value,
    at: f64,
    preset: Option<i64>,
}

fn rows(app: &App) -> Res<Vec<Row>> {
    let c = app.db.conn()?;
    let v = c.prepare("SELECT photo_id, recipe_json, updated_at, preset_id FROM saved_edits")?.query_map([], |r| Ok((r.get(0)?, r.get::<_, String>(1)?, r.get(2)?, r.get(3)?)))?.collect::<Result<Vec<_>, _>>()?;
    Ok(v.into_iter().filter_map(|(id, j, at, preset)| Some(Row { id, recipe: recipe::normalize(&serde_json::from_str(&j).ok()?).ok()?, at, preset })).collect())
}

fn presets(app: &App) -> Res<Vec<(i64, Value)>> {
    let c = app.db.conn()?;
    let v = c.prepare("SELECT id, recipe_json FROM presets")?.query_map([], |r| Ok((r.get(0)?, r.get::<_, String>(1)?)))?.collect::<Result<Vec<_>, _>>()?;
    Ok(v.into_iter().filter_map(|(id, j)| Some((id, recipe::normalize(&serde_json::from_str(&j).ok()?).ok()?))).collect())
}

fn dir(app: &App) -> PathBuf {
    app.cfg.db_path.with_file_name("film-convert-backups")
}

fn last_backup(app: &App) -> Option<String> {
    std::fs::read_dir(dir(app)).ok()?.flatten().map(|e| e.file_name().to_string_lossy().to_string()).filter(|n| n.starts_with("film-convert-") && n.ends_with(".json")).max()
}

pub fn r_plan(app: &Arc<App>, rq: Rq) -> Res<Response> {
    let reset = rq.q_bool("reset_exposure") != Some(false);
    let all = rows(app)?;
    let n = |w: &dyn Fn(&Value) -> bool| all.iter().filter(|r| w(&r.recipe)).count();
    let which = Which::Colour(reset);
    let auto: i64 = app.db.conn()?.query_row("SELECT COUNT(*) FROM publish_targets WHERE auto_sync=1", [], |r| r.get(0))?;
    ok(json!({
        "convert": n(&|r| Which::Colour(false).wants(r)), "skipped_bw": n(&|r| Which::BlackWhite.wants(r)), "film_exposure": n(&|r| !r["film"].is_null() && r["exposure"] != 0.0),
        "presets": presets(app)?.iter().filter(|p| which.wants(&p.1)).count(), "auto_sync_galleries": auto, "last_backup": last_backup(app),
    }))
}

pub fn status(app: &App) -> Value {
    let mut v = app.jobs.last("convert").map_or_else(|| json!({"state": "idle"}), |j| j.view());
    if v["state"] == "error" {
        v["state"] = json!("failed");
    }
    v
}
pub fn r_status(app: &Arc<App>, _: Rq) -> Res<Response> {
    ok(status(app))
}

fn idle(app: &App) -> Res<()> {
    if app.jobs.last("convert").is_some_and(|j| !j.over()) { bad(409, "a conversion is already running") } else { Ok(()) }
}

fn set_edits(app: &App, v: &[(String, Value, f64, Option<i64>)], job: &crate::jobs::Job) -> Res<()> {
    for ch in v.chunks(250) {
        let mut c = app.db.conn()?;
        let tx = c.transaction()?;
        for (id, r, at, preset) in ch {
            tx.execute("UPDATE saved_edits SET recipe_json=?, updated_at=?, preset_id=? WHERE photo_id=?", params![r.to_string(), at, preset, id])?;
        }
        tx.commit()?;
        job.add("done", ch.len() as i64);
    }
    Ok(())
}

fn after(app: &App, ids: &[String], origin: Option<&str>) -> Res<()> {
    events::record_many(app, "edit", ids, None, json!({"preset_id": null, "mode": "film_convert"}), origin)?;
    app.thumbs.rescan(app)?;
    app.publisher.kick();
    Ok(())
}

fn set_preset(app: &App, id: i64, r: &Value) -> Res<()> {
    app.db.conn()?.execute("UPDATE presets SET recipe_json=?, updated_at=? WHERE id=?", params![r.to_string(), now(), id])?;
    Ok(())
}

pub fn r_start(app: &Arc<App>, rq: Rq) -> Res<Response> {
    let b = rq.json()?;
    let (which, stock) = match b["bw_stock"].as_str() {
        Some(s) => (Which::BlackWhite, s),
        None => (Which::Colour(b["reset_exposure"] != false), b["stock"].as_str().unwrap_or("")),
    };
    if p3k_render::film::film(stock).is_none() {
        return bad(422, "unknown film stock");
    }
    idle(app)?;
    let (a, origin, stock) = (app.clone(), rq.origin(), stock.to_string());
    let init = json!({"kind": "convert", "stage": "backup", "done": 0, "total": 0, "stock": stock});
    let job = app.jobs.start("convert", init, move |job| {
        let rows: Vec<Row> = rows(&a)?.into_iter().filter(|r| which.wants(&r.recipe)).collect();
        let presets: Vec<(i64, Value)> = presets(&a)?.into_iter().filter(|p| which.wants(&p.1)).collect();
        let auto: Vec<i64> = a.db.conn()?.prepare("SELECT id FROM publish_targets WHERE auto_sync=1")?.query_map([], |r| r.get(0))?.collect::<Result<_, _>>()?;
        let backup = json!({
            "created_at": now(), "stock": stock, "auto_sync": auto,
            "edits": rows.iter().map(|r| json!({"photo_id": r.id, "recipe": r.recipe, "updated_at": r.at, "preset_id": r.preset})).collect::<Vec<_>>(),
            "presets": presets.iter().map(|(id, r)| json!({"id": id, "recipe": r})).collect::<Vec<_>>(),
        });
        std::fs::create_dir_all(dir(&a))?;
        let name = format!("film-convert-{}.json", chrono::Local::now().format("%Y%m%d-%H%M%S"));
        codec::write_atomic(&dir(&a).join(&name), backup.to_string().as_bytes())?;
        job.set(json!({"backup": name, "total": rows.len(), "stage": "photos"}));
        a.db.conn()?.execute("UPDATE publish_targets SET auto_sync=0", [])?;
        for (id, r) in &presets {
            set_preset(&a, *id, &which.convert(r, &stock)?)?;
        }
        let t = now();
        let new = rows.iter().map(|r| Ok((r.id.clone(), which.convert(&r.recipe, &stock)?, t, r.preset))).collect::<Res<Vec<_>>>()?;
        set_edits(&a, &new, job)?;
        job.set(json!({"stage": "done"}));
        after(&a, &rows.into_iter().map(|r| r.id).collect::<Vec<_>>(), origin.as_deref())
    });
    ok(job.view())
}

/// Puts a backup (the newest by default) back exactly, times included, so old thumbnails fit
/// again.
pub fn r_revert(app: &Arc<App>, rq: Rq) -> Res<Response> {
    let b = rq.json()?;
    let name = b["backup"].as_str().map(str::to_string).or_else(|| last_backup(app));
    let path = name.filter(|n| n.starts_with("film-convert-") && !n.contains('/')).map(|n| dir(app).join(n)).filter(|p| p.is_file()).ok_or_else(|| Error::new(404, "no such backup"))?;
    idle(app)?;
    let (a, origin) = (app.clone(), rq.origin());
    let job = app.jobs.start("convert", json!({"kind": "revert", "stage": "restore", "done": 0, "total": 0, "backup": path.file_name().unwrap_or_default().to_string_lossy()}), move |job| {
        let v: Value = serde_json::from_slice(&std::fs::read(&path)?).or_else(|e| bad(422, format!("backup: {e}")))?;
        let list = |k: &str| v[k].as_array().cloned().unwrap_or_default();
        for p in list("presets") {
            set_preset(&a, p["id"].as_i64().unwrap_or(-1), &recipe::normalize(&p["recipe"])?)?;
        }
        let old = list("edits").iter().map(|e| Ok((e["photo_id"].as_str().unwrap_or("").to_string(), recipe::normalize(&e["recipe"])?, e["updated_at"].as_f64().unwrap_or(0.0), e["preset_id"].as_i64()))).collect::<Res<Vec<_>>>()?;
        job.set(json!({"total": old.len()}));
        set_edits(&a, &old, job)?;
        for t in list("auto_sync") {
            a.db.conn()?.execute("UPDATE publish_targets SET auto_sync=1 WHERE id=?", [t.as_i64()])?;
        }
        after(&a, &old.into_iter().map(|o| o.0).collect::<Vec<_>>(), origin.as_deref())?;
        std::fs::rename(&path, path.with_extension("reverted"))?;
        job.set(json!({"stage": "done"}));
        Ok(())
    });
    ok(job.view())
}
