//! Denoised copies: `<name>-NR.dng` beside the RAW, a photo of its own that starts with the
//! original's edit, rating and albums, and takes its place in them if wanted. Doing it again
//! makes the same copy anew.

use crate::http::{bad, ok, strings, Error, Res, Rq};
use crate::jobs::Job;
use crate::noise::{self, MODELS, MODEL_URL};
use crate::{edits, events, recipe, trash, App};
use axum::response::Response;
use base64::Engine;
use rusqlite::{params, OptionalExtension};
use serde_json::{json, Value};
use std::io::{BufRead, Read};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::Ordering;
use std::sync::{Arc, Mutex};
use std::time::Duration;

#[derive(Default)]
pub struct Denoiser {
    /// One at a time: it takes every core and up to 2 GB.
    busy: Mutex<()>,
    fetching: Mutex<()>,
    /// Seconds a megapixel, measured on this computer.
    speed: Mutex<Option<(f64, String)>>,
}

/// How long a megapixel takes next to the standard model, and on an average laptop.
const EFFORT: [(&str, &str, &str, f64); 3] = [("light", "Fast", "Quick; a little softer on heavy noise", 0.8), ("standard", "Standard", "Best balance", 2.6), ("heavy", "Best quality", "About twice as slow", 5.4)];

fn models_dir() -> PathBuf {
    std::env::var_os("P3K_MODELS_DIR").map(PathBuf::from).unwrap_or_else(|| dirs::data_dir().unwrap_or_default().join(crate::config::APP).join("models"))
}

fn known(b: &Value) -> Res<&'static str> {
    let m = b["model"].as_str().unwrap_or("standard");
    MODELS.iter().find(|x| x.0 == m).map_or_else(|| bad(422, "unknown model"), |m| Ok(m.0))
}

/// The model's file; downloaded the first time (2 to 22 MB) and checked.
fn model(app: &App, key: &str) -> Res<PathBuf> {
    let (_, file, sha) = MODELS.iter().find(|m| m.0 == key).ok_or_else(|| Error::new(422, "unknown model"))?;
    let p = models_dir().join(file);
    let _one = app.denoiser.fetching.lock().unwrap();
    if p.is_file() {
        return Ok(p);
    }
    std::fs::create_dir_all(models_dir())?;
    let no = |e: ureq::Error| Error::new(502, format!("the denoiser has to be downloaded once, and that didn't work: {e}"));
    let agent: ureq::Agent = ureq::Agent::config_builder().timeout_global(Some(Duration::from_secs(600))).build().into();
    let mut r = agent.get(format!("{MODEL_URL}{file}")).call().map_err(no)?;
    let b = r.body_mut().with_config().limit(64 << 20).read_to_vec().map_err(no)?;
    if recipe::sha_hex(&b) != *sha {
        return bad(502, "the downloaded denoiser isn't the expected file");
    }
    crate::codec::write_atomic(&p, &b)?;
    Ok(p)
}

/// Runs the denoiser in its own process; its last line.
fn child(args: Value, job: Option<&Job>) -> Res<Value> {
    let mut p = Command::new(std::env::current_exe()?).arg("--denoise").arg(args.to_string()).stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::null()).spawn()?;
    let out = p.stdout.take();
    let p = Arc::new(Mutex::new(p));
    let mut last = json!({"error": "the denoiser stopped, probably for lack of memory"});
    let over = std::sync::atomic::AtomicBool::new(false);
    std::thread::scope(|s| {
        let over = &over;
        if let Some(j) = job {
            let p = p.clone();
            s.spawn(move || {
                while !over.load(Ordering::Relaxed) {
                    if j.stopped() {
                        let _ = p.lock().unwrap().kill();
                        break;
                    }
                    std::thread::sleep(Duration::from_millis(100));
                }
            });
        }
        for l in out.into_iter().flat_map(|o| std::io::BufReader::new(o).lines()).map_while(Result::ok) {
            let v: Value = serde_json::from_str(&l).unwrap_or_default();
            match (v["progress"].as_f64(), job) {
                (Some(f), Some(j)) => j.set(json!({"progress": f})),
                (Some(_), None) => {}
                _ => last = v,
            }
        }
        over.store(true, Ordering::Relaxed);
    });
    p.lock().unwrap().wait()?;
    match last["error"].as_str() {
        Some(e) => bad(500, e),
        None => Ok(last),
    }
}

fn free_mb() -> u64 {
    let mut s = String::new();
    let _ = std::fs::File::open("/proc/meminfo").and_then(|mut f| f.read_to_string(&mut s));
    s.lines().find_map(|l| l.strip_prefix("MemAvailable:")?.trim().trim_end_matches(" kB").parse::<u64>().ok()).map_or(u64::MAX, |k| k / 1024)
}

struct Source {
    id: String,
    path: PathBuf,
    megapixels: f64,
}

/// The photo to work on: a copy means its original.
fn source(app: &App, id: &str) -> Res<Source> {
    let c = app.db.conn()?;
    let of: Option<Option<String>> = c.query_row("SELECT derived_from FROM photos WHERE id=?", [id], |r| r.get(0)).optional()?;
    let Some(of) = of else { return bad(404, "photo not found") };
    let row: Option<(String, String, String, Option<f64>, Option<f64>)> =
        c.query_row("SELECT id, path, kind, width, height FROM photos WHERE id=?", [of.as_deref().unwrap_or(id)], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?))).optional()?;
    match row {
        None => bad(404, "the original isn't in the library any more"),
        Some((_, _, k, ..)) if k != "raw" => bad(422, "only RAW photos can be denoised"),
        Some((id, path, _, w, h)) => Ok(Source { id, path: path.into(), megapixels: w.zip(h).map_or(24.0, |(w, h)| w * h / 1e6) }),
    }
}

/// The original's copy, if it has one.
fn copy_of(app: &App, id: &str) -> Res<Option<(String, PathBuf)>> {
    let r: Option<(String, String)> = app.db.conn()?.query_row("SELECT id, path FROM photos WHERE derived_from=? AND missing_since IS NULL AND deleted_at IS NULL ORDER BY indexed_at DESC LIMIT 1", [id], |r| Ok((r.get(0)?, r.get(1)?))).optional()?;
    Ok(r.map(|(i, p)| (i, PathBuf::from(p))).filter(|r| r.1.is_file()))
}

fn seconds(app: &App, model: &str) -> f64 {
    let base = |m: &str| EFFORT.iter().find(|e| e.0 == m).map_or(2.6, |e| e.3);
    match app.denoiser.speed.lock().unwrap().as_ref() {
        Some((s, m)) => s * base(model) / base(m),
        None => base(model),
    }
}

fn one(app: &App, id: &str, model_key: &str, amount: f64, replace: bool, job: &Job) -> Res<String> {
    let s = source(app, id)?;
    if !s.path.is_file() {
        return bad(410, "the original file is missing");
    }
    job.set(json!({"current": s.id, "filename": s.path.file_name().unwrap_or_default().to_string_lossy(), "progress": 0.0}));
    let file = model(app, model_key)?;
    // Other work first, when memory is short.
    let need = (s.megapixels * 60.0) as u64 + 700;
    for n in 0.. {
        if job.stopped() {
            return bad(499, "cancelled");
        }
        if free_mb() > need {
            break;
        }
        if n > 600 {
            return bad(507, format!("not enough free memory (needs {need} MB)"));
        }
        std::thread::sleep(Duration::from_secs(1));
    }
    let old = copy_of(app, &s.id)?;
    let out = match &old {
        Some((_, p)) => p.clone(),
        None => {
            let stem = s.path.file_stem().unwrap_or_default().to_string_lossy();
            (1..).map(|n| s.path.with_file_name(format!("{stem}-NR{}.dng", if n == 1 { String::new() } else { n.to_string() }))).find(|p| !p.exists()).expect("some number is free")
        }
    };
    let iso = Some(noise::iso(&s.path)).filter(|i| *i > 0).unwrap_or(100);
    let r = child(json!({"src": s.path, "out": out, "model": file, "iso": iso, "amount": amount, "name": model_key}), Some(job))?;
    if job.stopped() {
        return bad(499, "cancelled");
    }
    let took = r["seconds"].as_f64().unwrap_or(0.0);
    *app.denoiser.speed.lock().unwrap() = Some((took / s.megapixels.max(1.0), model_key.into()));
    let info = json!({"kind": "denoise", "model": model_key, "amount": amount, "iso": iso, "source": s.path.file_name().unwrap_or_default().to_string_lossy(), "at": crate::db::now(), "seconds": took});
    register(app, &s, &out, &info, old.is_none(), replace)
}

fn register(app: &App, s: &Source, out: &Path, info: &Value, new: bool, replace: bool) -> Res<String> {
    let id = app.add_file(out, None)?;
    let m = out.metadata()?;
    let albums: Vec<i64>;
    let synced;
    {
        let mut c = app.db.conn()?;
        let tx = c.transaction()?;
        tx.execute(
            "UPDATE photos SET derived_from=?, derive_info=?, mtime=?, size=?, content_hash=NULL, missing_since=NULL WHERE id=?",
            params![s.id, info.to_string(), crate::catalog::mtime(&m), m.len() as i64, id],
        )?;
        if new {
            tx.execute("UPDATE photos SET (rating, rating_updated_at, favorite, caption, keywords, capture_dt) = (SELECT rating, ?1, favorite, caption, keywords, capture_dt FROM photos WHERE id=?2) WHERE id=?3", params![crate::db::now(), s.id, id])?;
            tx.execute("INSERT OR IGNORE INTO saved_edits(photo_id, recipe_json, updated_at, preset_id) SELECT ?, recipe_json, ?, preset_id FROM saved_edits WHERE photo_id=?", params![id, crate::db::now(), s.id])?;
        }
        albums = tx.prepare("SELECT album_id FROM photo_album_members WHERE photo_id=?")?.query_map([&s.id], |r| r.get(0))?.collect::<Result<_, _>>()?;
        if new || replace {
            // At the original's place, also in an order made by hand.
            tx.execute("INSERT OR IGNORE INTO photo_album_members(album_id, photo_id, added_at, position) SELECT album_id, ?, added_at, position FROM photo_album_members WHERE photo_id=?", params![id, s.id])?;
        }
        synced = replace && swap(&tx, &s.id, &id)?;
        tx.commit()?;
    }
    app.forget_images(&id);
    app.thumbs.soon(&id);
    let ids = std::slice::from_ref(&id);
    events::record_many(app, "edit", ids, None, json!({"preset_id": null}), None)?;
    for a in albums.iter().filter(|_| new || replace) {
        events::record_many(app, "album_add", ids, Some(*a), json!({}), None)?;
        if replace {
            events::record_many(app, "album_remove", std::slice::from_ref(&s.id), Some(*a), json!({}), None)?;
        }
    }
    if synced {
        events::record_many(app, "sync_add", ids, None, json!({}), None)?;
        events::record_many(app, "sync_remove", std::slice::from_ref(&s.id), None, json!({}), None)?;
    }
    app.publisher.kick();
    Ok(id)
}

/// `to` takes `from`'s place in its albums, on their boards and on the phone. `to` is in the
/// albums already. True when the phone had it.
fn swap(tx: &rusqlite::Transaction, from: &str, to: &str) -> rusqlite::Result<bool> {
    tx.execute("UPDATE board_items SET photo_id=?1, updated_at=?2 WHERE photo_id=?3 AND deleted_at IS NULL AND board_id IN (SELECT id FROM boards WHERE album_id IN (SELECT album_id FROM photo_album_members WHERE photo_id=?3))", params![to, crate::db::now(), from])?;
    tx.execute("DELETE FROM photo_album_members WHERE photo_id=?", [from])?;
    tx.execute("INSERT OR IGNORE INTO sync_items(photo_id, variant, added_at) SELECT ?, variant, added_at FROM sync_items WHERE photo_id=?", params![to, from])?;
    Ok(tx.execute("DELETE FROM sync_items WHERE photo_id=?", [from])? > 0)
}

// ------------------------------------------------------------------ routes

pub fn r_info(app: &Arc<App>, _: Rq) -> Res<Response> {
    let models: Vec<Value> = EFFORT.iter().zip(MODELS).map(|(e, m)| json!({"key": e.0, "label": e.1, "desc": e.2, "ready": models_dir().join(m.1).is_file(), "sec_per_mp": seconds(app, e.0)})).collect();
    let jobs: Vec<Value> = app.jobs.all("denoise").iter().map(|j| j.view()).collect();
    ok(json!({"available": true, "default_model": "standard", "models": models, "jobs": jobs}))
}

/// What a dialog needs to know before it starts.
pub fn r_photo(app: &Arc<App>, rq: Rq) -> Res<Response> {
    let s = source(app, rq.p("id"))?;
    let iso = noise::iso(&s.path);
    let advice = match iso {
        6400.. => "strong",
        1600.. => "useful",
        800.. => "mild",
        _ => "low",
    };
    let copy = copy_of(app, &s.id)?;
    let copy = copy.map(|(id, _)| app.item(&id)).transpose()?.map(|i| json!({"id": i["id"], "filename": i["filename"], "info": i["denoise"]}));
    let est: serde_json::Map<String, Value> = MODELS.iter().map(|m| (m.0.to_string(), json!((s.megapixels * seconds(app, m.0) + 3.0).round()))).collect();
    ok(json!({"source_id": s.id, "source_filename": s.path.file_name().unwrap_or_default().to_string_lossy(), "iso": iso, "megapixels": (s.megapixels * 10.0).round() / 10.0, "recommendation": advice, "estimates": est, "clone": copy}))
}

/// A 512 px piece around (cx, cy), before and after, with the photo's look.
pub fn r_preview(app: &Arc<App>, rq: Rq) -> Res<Response> {
    let b = rq.json()?;
    let key = known(&b)?;
    let r = edits::get(app, rq.p("id"))?.map_or_else(recipe::default, |e| e.recipe);
    let s = source(app, rq.p("id"))?;
    let file = model(app, key)?;
    let at = |k: &str| b[k].as_f64().unwrap_or(0.5).clamp(0.0, 1.0);
    let iso = Some(noise::iso(&s.path)).filter(|i| *i > 0).unwrap_or(100);
    let _one = app.denoiser.busy.try_lock().map_err(|_| Error::new(409, "a photo is being denoised; the preview works again when it is done"))?;
    let dir = app.cfg.sub("denoise");
    let v = child(json!({"src": s.path, "dir": dir, "model": file, "iso": iso, "cx": at("cx"), "cy": at("cy")}), None)?;
    let (x, y) = (dir.join("before.dng"), dir.join("after.dng"));
    let (pics, boost) = app.loupe(&app.photo(&s.id)?, &r, [&x, &y], v["frame_long"].as_u64().unwrap_or(6000) as usize)?;
    let [before, after] = pics.map(|p| format!("data:image/jpeg;base64,{}", base64::engine::general_purpose::STANDARD.encode(p)));
    ok(json!({"before": before, "after": after, "iso": iso, "seconds": v["seconds"], "source_id": s.id, "boost_ev": boost}))
}

pub fn r_start(app: &Arc<App>, rq: Rq) -> Res<Response> {
    let b = rq.json()?;
    let key = known(&b)?;
    let amount = b["amount"].as_f64().unwrap_or(1.0).clamp(0.0, 1.0);
    let replace = b["replace_in_albums"] != false;
    let mut ids: Vec<String> = Vec::new();
    for i in strings(&b, "photo_ids", 2000)? {
        match source(app, &i) {
            Ok(s) if !ids.contains(&s.id) => ids.push(s.id),
            Ok(_) => {}
            Err(e) if e.status == 500 => return Err(e),
            Err(_) => {} // a JPEG among RAWs
        }
    }
    if ids.is_empty() {
        return bad(422, "only RAW photos can be denoised");
    }
    let a = app.clone();
    let init = json!({"photo_ids": ids, "total": ids.len(), "done": 0, "errored": 0, "copies": {}, "model": key, "current": null, "progress": 0.0});
    let job = app.jobs.start("denoise", init, move |job| {
        let mut copies = json!({});
        let mut failed = None;
        for id in &ids {
            // Per photo, so a preview or another job gets its turn.
            let _one = a.denoiser.busy.lock().unwrap();
            if job.stopped() {
                break;
            }
            match one(&a, id, key, amount, replace, job) {
                Ok(c) => {
                    copies[id] = json!(c);
                    job.set(json!({"copies": copies}));
                }
                Err(_) if job.stopped() => break,
                Err(e) => {
                    eprintln!("engine: denoising {id}: {e}");
                    job.add("errored", 1);
                    failed.get_or_insert(e);
                }
            }
            job.add("done", 1);
        }
        failed.map_or(Ok(()), Err)
    });
    ok(job.view())
}

pub fn r_job(app: &Arc<App>, rq: Rq) -> Res<Response> {
    ok(app.jobs.get("denoise", rq.p("id"))?.view())
}
pub fn r_cancel(app: &Arc<App>, rq: Rq) -> Res<Response> {
    let j = app.jobs.get("denoise", rq.p("id"))?;
    j.cancelled.store(true, Ordering::Relaxed);
    ok(j.view())
}

/// Removes a copy (into the system's trash); the original takes its place again.
pub fn r_delete(app: &Arc<App>, rq: Rq) -> Res<Response> {
    let id = rq.p("id").to_string();
    let row: Option<(Option<String>, String)> = app.db.conn()?.query_row("SELECT derived_from, path FROM photos WHERE id=?", [&id], |r| Ok((r.get(0)?, r.get(1)?))).optional()?;
    let Some((Some(of), path)) = row else { return bad(404, "not a denoised copy") };
    if Path::new(&path).is_file() {
        trash::with_sidecars(Path::new(&path))?;
    }
    let albums: Vec<i64> = {
        let mut c = app.db.conn()?;
        let tx = c.transaction()?;
        let v = tx.prepare("SELECT album_id FROM photo_album_members WHERE photo_id=?")?.query_map([&id], |r| r.get(0))?.collect::<Result<_, _>>()?;
        if tx.prepare("SELECT 1 FROM photos WHERE id=?")?.exists([&of])? {
            tx.execute("INSERT OR IGNORE INTO photo_album_members(album_id, photo_id, added_at, position) SELECT album_id, ?, added_at, position FROM photo_album_members WHERE photo_id=?", params![of, id])?;
            swap(&tx, &id, &of)?;
        }
        tx.commit()?;
        v
    };
    for a in &albums {
        events::record_many(app, "album_add", std::slice::from_ref(&of), Some(*a), json!({}), None)?;
        events::record_many(app, "album_remove", std::slice::from_ref(&id), Some(*a), json!({}), None)?;
    }
    app.forget(std::slice::from_ref(&id))?;
    app.publisher.kick();
    ok(json!({"deleted": id, "source_id": of, "albums_restored": albums.len()}))
}
