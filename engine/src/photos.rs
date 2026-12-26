//! Routes about photos: lists, pictures, ratings and flags, trash, the library's folders.

use crate::catalog::{b64_json, Filter};
use crate::config::PREVIEW_LONG_EDGE;
use crate::http::{bad, bytes, download, file, ok, strings, Res, Rq, DAY, IMMUTABLE, NO_STORE};
use crate::{edits, events, media, recipe, watch, App};
use axum::extract::{Path as Seg, Request, State};
use axum::response::{IntoResponse, Response};
use rusqlite::params;
use serde_json::{json, Value};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use tower::ServiceExt;

const MAX_IDS: usize = 20000;

pub fn list(app: &Arc<App>, rq: Rq) -> Res<Response> {
    let limit = rq.q_int("limit", 1, 500)?.unwrap_or(100);
    ok(app.list(Filter::from_query(app, &rq)?, rq.q("sort").unwrap_or("capture_desc"), rq.q("cursor"), limit)?)
}
pub fn count(app: &Arc<App>, rq: Rq) -> Res<Response> {
    ok(json!({"total": app.count(&Filter::from_query(app, &rq)?)?}))
}
pub fn ids(app: &Arc<App>, rq: Rq) -> Res<Response> {
    let v = app.ids(&Filter::from_query(app, &rq)?, rq.q("sort").unwrap_or("capture_desc"))?;
    ok(json!({"total": v.len(), "ids": v}))
}
pub fn sections(app: &Arc<App>, rq: Rq) -> Res<Response> {
    let reps = rq.q_int("reps", 0, 16)?.unwrap_or(4);
    ok(app.sections(rq.q("by").unwrap_or("day"), &Filter::from_query(app, &rq)?, rq.q("sort").unwrap_or("capture_desc"), reps)?)
}
pub fn items(app: &Arc<App>, rq: Rq) -> Res<Response> {
    ok(json!({"items": app.items(&csv(&rq, 500))?}))
}
pub fn one(app: &Arc<App>, rq: Rq) -> Res<Response> {
    ok(app.item(rq.p("id"))?)
}

fn csv(rq: &Rq, max: usize) -> Vec<String> {
    rq.q("ids").unwrap_or("").split(',').filter(|s| !s.is_empty()).take(max).map(str::to_string).collect()
}

// ------------------------------------------------------------------ changing

fn rating(b: &Value) -> Res<i64> {
    match b["rating"].as_i64() {
        Some(r) if (-1..=5).contains(&r) => Ok(r),
        _ => bad(422, "rating must be between -1 and 5"),
    }
}

pub fn rate_many(app: &Arc<App>, rq: Rq) -> Res<Response> {
    let b = rq.json()?;
    let (ids, r) = (strings(&b, "photo_ids", MAX_IDS)?, rating(&b)?);
    let n = app.set_ratings(&ids, r, None, false)?;
    let seq = events::record_many(app, "rating", &ids, None, json!({"rating": r}), rq.origin().as_deref())?;
    ok(json!({"updated": n, "rating": r, "seq": seq}))
}

pub fn rate_one(app: &Arc<App>, rq: Rq) -> Res<Response> {
    let (id, r) = (rq.p("id").to_string(), rating(&rq.json()?)?);
    if app.set_ratings(std::slice::from_ref(&id), r, None, false)? == 0 {
        return bad(404, "photo not found");
    }
    let seq = events::record_many(app, "rating", std::slice::from_ref(&id), None, json!({"rating": r}), rq.origin().as_deref())?;
    ok(json!({"id": id, "rating": r, "seq": seq}))
}

pub fn flags(app: &Arc<App>, rq: Rq) -> Res<Response> {
    let b = rq.json()?;
    let ids = strings(&b, "photo_ids", MAX_IDS)?;
    let (f, h) = (b["favorite"].as_bool(), b["hidden"].as_bool());
    let mut payload = json!({});
    for (k, v) in [("favorite", f), ("hidden", h)] {
        if let Some(v) = v {
            payload[k] = json!(v);
        }
    }
    if f.is_none() && h.is_none() {
        return bad(422, "favorite and/or hidden required");
    }
    let changed = app.set_flags(&ids, f, h, None, false)?;
    let seq = events::record_many(app, "flag", &changed, None, payload.clone(), rq.origin().as_deref())?;
    payload["updated"] = json!(changed.len());
    payload["ids"] = json!(changed);
    payload["seq"] = json!(seq);
    ok(payload)
}

fn changed(v: Vec<String>, seq: Option<i64>) -> Res<Response> {
    ok(json!({"updated": v.len(), "ids": v, "seq": seq}))
}

pub fn meta(app: &Arc<App>, rq: Rq) -> Res<Response> {
    let b = rq.json()?;
    let words = |k: &str| if b[k].as_array().is_none_or(Vec::is_empty) { Ok(Vec::new()) } else { strings(&b, k, 100) };
    let (add, remove) = (words("add_keywords")?, words("remove_keywords")?);
    let v = app.set_meta(&strings(&b, "photo_ids", MAX_IDS)?, b["caption"].as_str(), &add, &remove)?;
    let seq = events::record_many(app, "meta", &v, None, json!({"caption": b["caption"], "add": add, "remove": remove}), rq.origin().as_deref())?;
    changed(v, seq)
}

pub fn dates(app: &Arc<App>, rq: Rq) -> Res<Response> {
    let b = rq.json()?;
    let ids = strings(&b, "photo_ids", MAX_IDS)?;
    const CENTURY: i64 = 100 * 365 * 86400;
    let shift = match b["shift_seconds"].as_i64().filter(|s| *s != 0 && s.abs() <= CENTURY) {
        _ if b["revert"] == true => None,
        Some(s) => Some(s),
        None => return bad(422, "shift_seconds or revert"),
    };
    let v = app.set_dates(&ids, shift)?;
    let seq = events::record_many(app, "photo_update", &v, None, json!({"dates": true}), rq.origin().as_deref())?;
    changed(v, seq)
}

pub fn keywords(app: &Arc<App>, _: Rq) -> Res<Response> {
    ok(json!({"items": app.keywords()?}))
}

/// Into Recently Deleted (files into the desktop's trash). Photos live in a published gallery
/// are refused unless `force`: the client asks first.
pub fn trash(app: &Arc<App>, rq: Rq) -> Res<Response> {
    let b = rq.json()?;
    let ids = strings(&b, "photo_ids", MAX_IDS)?;
    let published = app.published(&ids)?;
    if !published.is_empty() && b["force"] != true {
        return bad(409, json!({"reason": "published", "photo_ids": published}));
    }
    let mut r = app.trash(&ids)?;
    r["published"] = json!(published);
    ok(r)
}
pub fn restore(app: &Arc<App>, rq: Rq) -> Res<Response> {
    ok(app.restore(&strings(&rq.json()?, "photo_ids", MAX_IDS)?)?)
}
/// Forgets photos in Recently Deleted now; the files stay in the trash until it is emptied.
pub fn delete_now(app: &Arc<App>, rq: Rq) -> Res<Response> {
    ok(json!({"purged": app.purge_deleted(0.0, Some(&strings(&rq.json()?, "photo_ids", MAX_IDS)?))?}))
}

// ------------------------------------------------------------------ pictures

fn thumb_size(rq: &Rq, default: i64) -> Res<u32> {
    Ok(rq.q_int("size", 64, 1024)?.unwrap_or(default) as u32)
}

pub fn thumb(app: &Arc<App>, rq: Rq) -> Res<Response> {
    let (id, size) = (rq.p("id"), thumb_size(&rq, 256)?);
    let have = app.thumb_file(id, size);
    if have.exists() {
        return file(&have, "image/webp", IMMUTABLE);
    }
    file(&app.ensure_thumb(&app.photo(id)?, size)?, "image/webp", IMMUTABLE)
}
pub fn edited_thumb(app: &Arc<App>, rq: Rq) -> Res<Response> {
    file(&app.ensure_edited_thumb(&app.photo(rq.p("id"))?, thumb_size(&rq, 512)?)?, "image/webp", IMMUTABLE)
}

/// Many cached thumbnails in one answer: records of `u8 id_len · id · u32be len · WebP`, in
/// request order. len 0 = not made yet; it is next in line and a `thumb` event follows.
pub fn thumbs(app: &Arc<App>, rq: Rq) -> Res<Response> {
    let size = rq.q_int("size", 64, 1024)?.unwrap_or(512) as u32;
    if ![256, 512, 1024].contains(&size) {
        return bad(422, "size must be 256, 512 or 1024");
    }
    let want = csv(&rq, 200);
    let edited: std::collections::HashMap<String, Option<f64>> = {
        let c = app.db.conn()?;
        let r = c
            .prepare(&format!("SELECT p.id, e.updated_at FROM photos p LEFT JOIN saved_edits e ON e.photo_id=p.id WHERE p.id IN ({})", crate::db::marks(want.len())))?
            .query_map(rusqlite::params_from_iter(&want), |r| Ok((r.get(0)?, r.get(1)?)))?
            .collect::<Result<_, _>>()?;
        r
    };
    let (mut out, mut missing) = (Vec::new(), Vec::new());
    for id in want.iter().filter(|i| i.len() < 256) {
        let data = edited.get(id).and_then(|t| std::fs::read(app.grid_thumb(id, *t, size)).inspect_err(|_| missing.push(id)).ok()).unwrap_or_default();
        out.push(id.len() as u8);
        out.extend(id.as_bytes());
        out.extend((data.len() as u32).to_be_bytes());
        out.extend(data);
    }
    missing.into_iter().rev().for_each(|i| app.thumbs.soon(i));
    bytes(out, "application/x-p3k-thumbs", NO_STORE)
}

pub fn preview(app: &Arc<App>, rq: Rq) -> Res<Response> {
    file(&app.ensure_display(&app.photo(rq.p("id"))?)?, "image/jpeg", IMMUTABLE)
}
pub fn base(app: &Arc<App>, rq: Rq) -> Res<Response> {
    file(&app.ensure_preview(&app.photo(rq.p("id"))?)?, "image/jpeg", IMMUTABLE)
}
pub fn base16(app: &Arc<App>, rq: Rq) -> Res<Response> {
    file(&app.ensure_base16(&app.photo(rq.p("id"))?)?, "image/png", DAY)
}
pub fn base_linear(app: &Arc<App>, rq: Rq) -> Res<Response> {
    file(&app.ensure_linear(&app.photo(rq.p("id"))?)?, "image/png", DAY)
}

pub fn edited_preview(app: &Arc<App>, rq: Rq) -> Res<Response> {
    let le = rq.q_int("long_edge", 256, 4096)?.unwrap_or(1600) as usize;
    // Addresses with the edit's time in them never change.
    let cache = if rq.q("v").is_some() { IMMUTABLE } else { NO_STORE };
    bytes(app.current_preview(&app.photo(rq.p("id"))?, le)?, "image/jpeg", cache)
}
pub fn preview_edit(app: &Arc<App>, rq: Rq) -> Res<Response> {
    let le = rq.q_int("long_edge", 256, 8192)?.unwrap_or(1400) as usize;
    bytes(app.preview_edit(&app.photo(rq.p("id"))?, &recipe::normalize(&rq.json()?)?, le)?, "image/jpeg", NO_STORE)
}
pub fn render(app: &Arc<App>, rq: Rq) -> Res<Response> {
    let p = app.photo(rq.p("id"))?;
    let r = recipe::normalize(&rq.json()?)?;
    download(app.rendered(&p, &r)?.0, "image/jpeg", &format!("{}-edit.jpg", stem(&p.path)))
}
pub fn prepare(app: &Arc<App>, rq: Rq) -> Res<Response> {
    app.photo(rq.p("id"))?;
    app.thumbs.soon(rq.p("id"));
    ok(json!({"queued": true}))
}

pub fn stem(p: &Path) -> String {
    p.file_stem().unwrap_or_default().to_string_lossy().to_string()
}

pub fn film_print(app: &Arc<App>, rq: Rq) -> Res<Response> {
    let le = rq.q_int("long_edge", 256, PREVIEW_LONG_EDGE as i64)?.unwrap_or(2048) as usize;
    let png = rq.q("fmt").unwrap_or("png16") == "png16";
    let r = recipe::normalize(&rq.json()?)?;
    if !recipe::has_film(&r) {
        return bad(422, "recipe has no film");
    }
    bytes(app.film_print(&app.photo(rq.p("id"))?, &r, le, png)?, if png { "image/png" } else { "image/jpeg" }, NO_STORE)
}

/// `recipe` in an address: url-safe base64 of its JSON.
fn url_recipe(rq: &Rq) -> Res<Option<Value>> {
    match rq.q("recipe").filter(|r| !r.is_empty()).map(b64_json) {
        None => Ok(None),
        Some(Some(v)) => Ok(Some(recipe::normalize(&v)?)),
        Some(None) => bad(422, "bad recipe"),
    }
}

pub fn film_tile(app: &Arc<App>, rq: Rq) -> Res<Response> {
    let p = app.photo(rq.p("id"))?;
    let size = rq.q_int("size", 64, 1024)?.unwrap_or(192) as usize;
    let r = match url_recipe(&rq)? {
        Some(r) => r,
        None => edits::get(app, &p.id)?.map_or_else(recipe::default, |e| e.recipe),
    };
    bytes(app.film_tile(&p, r, rq.q("stock").unwrap_or(""), size)?, "image/jpeg", IMMUTABLE)
}
pub fn lut_preview(app: &Arc<App>, rq: Rq) -> Res<Response> {
    let size = rq.q_int("size", 64, 512)?.unwrap_or(200) as usize;
    let r = url_recipe(&rq)?.unwrap_or_else(recipe::default);
    file(&app.lut_preview(&app.photo(rq.p("id"))?, r, rq.q("lut").unwrap_or(""), size)?, "image/webp", IMMUTABLE)
}
pub fn film_catalog(_: &Arc<App>, _: Rq) -> Res<Response> {
    ok(p3k_render::film::catalog_json())
}

pub fn auto(app: &Arc<App>, rq: Rq) -> Res<Response> {
    ok(json!({"id": rq.p("id"), "suggestion": app.auto(&app.photo(rq.p("id"))?)?}))
}
pub fn auto_tone(app: &Arc<App>, rq: Rq) -> Res<Response> {
    ok(json!({"id": rq.p("id"), "suggestion": app.auto_tone(&app.photo(rq.p("id"))?)?}))
}
pub fn histogram(app: &Arc<App>, rq: Rq) -> Res<Response> {
    let bins = rq.q_int("bins", 2, 1024)?.unwrap_or(64) as usize;
    ok(app.histogram(&app.photo(rq.p("id"))?, url_recipe(&rq)?.as_ref(), bins)?)
}

/// The file itself, with ranges (video playback).
pub async fn original(State(app): State<Arc<App>>, Seg(id): Seg<String>, req: Request) -> Response {
    let p = match tokio::task::spawn_blocking(move || app.photo(&id)).await {
        Ok(Ok(p)) => p.path,
        Ok(Err(e)) => return e.into_response(),
        Err(_) => return crate::http::Error::new(500, "internal error").into_response(),
    };
    let mime = media::mime(&p).parse().expect("our own table");
    match tower_http::services::ServeFile::new_with_mime(p, &mime).oneshot(req).await {
        Ok(r) => r.into_response(),
        Err(e) => match e {},
    }
}

// ------------------------------------------------------------------ library

pub fn scan(app: &Arc<App>, _: Rq) -> Res<Response> {
    ok(app.scan()?)
}
pub fn summary(app: &Arc<App>, _: Rq) -> Res<Response> {
    ok(app.summary()?)
}
pub fn duplicates(app: &Arc<App>, rq: Rq) -> Res<Response> {
    ok(app.duplicates(rq.q_int("limit", 1, 2000)?.unwrap_or(200))?)
}
pub fn folders(app: &Arc<App>, _: Rq) -> Res<Response> {
    ok(app.folders()?)
}

pub fn roots(app: &Arc<App>, _: Rq) -> Res<Response> {
    let root = app.root()?.display().to_string();
    let added = app.extra_roots()?;
    let all: Vec<&String> = std::iter::once(&root).chain(&added).collect();
    ok(json!({"camera_root": root, "pictures_roots": all, "added": added}))
}

/// An existing folder, resolved.
pub fn folder(b: &Value, key: &str) -> Res<PathBuf> {
    let s = b[key].as_str().unwrap_or("");
    let p = match s.strip_prefix("~/") {
        Some(r) => dirs::home_dir().unwrap_or_default().join(r),
        None => PathBuf::from(s),
    };
    match p.canonicalize() {
        Ok(d) if p.is_absolute() && d.is_dir() => Ok(d),
        _ => bad(422, "that folder doesn't exist"),
    }
}

pub fn root_add(app: &Arc<App>, rq: Rq) -> Res<Response> {
    let p = folder(&rq.json()?, "path")?.display().to_string();
    app.db.conn()?.execute("INSERT OR IGNORE INTO pictures_roots(path, added_at) VALUES(?, ?)", params![p, crate::db::now()])?;
    app.rewatch(watch::Msg::Roots);
    ok(json!({"added": p, "scanning": true}))
}

/// Its photos are hidden at once and forgotten after 30 days; nothing on disk is touched.
pub fn root_remove(app: &Arc<App>, rq: Rq) -> Res<Response> {
    let p = rq.q("path").unwrap_or("").trim_end_matches('/').to_string();
    if app.db.conn()?.execute("DELETE FROM pictures_roots WHERE path=?", [&p])? == 0 {
        return bad(404, "not an added folder");
    }
    app.rewatch(watch::Msg::Roots);
    ok(json!({"removed": p, "scanning": true}))
}

pub fn activity(app: &Arc<App>, _: Rq) -> Res<Response> {
    let mut a = json!({"thumbs": app.thumbs.status(), "renders": {"queued": 0, "inflight": 0}, "convert": crate::convert::status(app)});
    crate::publish::activity(app, &mut a);
    ok(a)
}

pub fn health(app: &Arc<App>, _: Rq) -> Res<Response> {
    ok(json!({"ok": true, "library": app.db.library_id()?, "service": "photo-edit", "engine": crate::config::APP, "version": env!("CARGO_PKG_VERSION")}))
}

/// Makes room for a newer engine. Under systemd (`Restart=on-failure`) the code brings the
/// installed one back.
pub fn quit(_: &Arc<App>, _: Rq) -> Res<Response> {
    std::thread::spawn(|| {
        std::thread::sleep(std::time::Duration::from_millis(200));
        std::process::exit(if crate::from_app() { 0 } else { 75 });
    });
    ok(json!({"ok": true}))
}

// ------------------------------------------------------------------ first run

pub fn setup(app: &Arc<App>, _: Rq) -> Res<Response> {
    let root = app.photos_root.read().unwrap().clone();
    ok(json!({"needs_setup": root.is_none(), "photos_root": root, "suggested": dirs::picture_dir().or_else(dirs::home_dir), "database": app.cfg.db_path, "cache": app.cfg.cache_dir}))
}

/// Chooses the library folder and starts reading it.
pub fn setup_save(app: &Arc<App>, rq: Rq) -> Res<Response> {
    let p = folder(&rq.json()?, "photos_root")?;
    let mut f = crate::config::File::load(&app.cfg.file);
    f.photos_root = Some(p.clone());
    f.save(&app.cfg.file)?;
    *app.photos_root.write().unwrap() = Some(p);
    app.rewatch(watch::Msg::Roots);
    setup(app, rq)
}
