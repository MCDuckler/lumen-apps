//! Web galleries: an album on the user's own storage, behind an unlisted link.
//!
//! Everything is rendered here and uploaded; the site in front (gallery/) only reads:
//!
//!   g/<slug>/manifest.json     what the gallery shows
//!   g/<slug>/t/<stem>.webp     grid thumbnail
//!   g/<slug>/w/<stem>.jpg      web size
//!   g/<slug>/f/<stem>.jpg      full size, when downloads are offered
//!
//! The stem holds the recipe's hash, so an edit makes new files and every picture can be cached
//! forever; only the manifest changes in place. It is written last and names only what has
//! arrived.

use crate::albums::MEMBER_ORDER;
use crate::bucket::{Bucket, Storage};
use crate::config::{File, PREVIEW_LONG_EDGE};
use crate::db::now;
use crate::http::{bad, bytes, name, ok, Error, Res, Rq, NO_STORE};
use crate::jobs::Job;
use crate::{codec, edits, recipe, App};
use axum::response::Response;
use rusqlite::{params, OptionalExtension, Row};
use serde_json::{json, Value};
use std::collections::HashMap;
use std::path::Path;
use std::sync::atomic::Ordering;
use std::sync::{Arc, Condvar, Mutex, RwLock};
use std::time::{Duration, Instant};

const FOREVER: &str = "public, max-age=31536000, immutable";
const MANIFEST: &str = "public, max-age=60, must-revalidate";
const SWEEP: Duration = Duration::from_secs(120);
/// Photos edited this recently wait: they are probably still being worked on.
const SETTLE: f64 = 180.0;
/// After a failed sync the next one by itself waits this long.
const AFTER_ERROR: f64 = 1800.0;

pub struct Publisher {
    pub storage: RwLock<Storage>,
    wake: (Mutex<bool>, Condvar),
    /// Starting jobs, so a gallery never has two.
    starting: Mutex<()>,
    /// One full-size render at a time.
    rendering: Mutex<()>,
    changed: Mutex<Option<(Instant, Value)>>,
}

impl Publisher {
    pub fn new(s: Storage) -> Publisher {
        Publisher { storage: RwLock::new(s), wake: Default::default(), starting: Default::default(), rendering: Default::default(), changed: Default::default() }
    }
    /// Something a gallery shows may have changed.
    pub fn kick(&self) {
        *self.changed.lock().unwrap() = None;
        *self.wake.0.lock().unwrap() = true;
        self.wake.1.notify_all();
    }
    fn bucket(&self) -> Res<Bucket> {
        let s = self.storage.read().unwrap();
        if s.complete() { Ok(Bucket::new(&s)) } else { bad(400, "set up the gallery storage first") }
    }
    fn configured(&self) -> bool {
        self.storage.read().unwrap().complete()
    }
}

/// A gallery follows its album by itself, so the engine has to stay.
pub fn keeps_up(app: &App) -> bool {
    app.publisher.configured() && targets(app).map_or(true, |t| t.iter().any(|t| t.auto))
}

/// For the activity display: running syncs, and galleries whose last one failed.
pub fn activity(app: &App, a: &mut Value) {
    let mut last: HashMap<i64, Value> = HashMap::new();
    for j in app.jobs.all("publish") {
        let v = j.view();
        last.insert(v["target_id"].as_i64().unwrap_or(0), v);
    }
    let of = |s: &str| last.values().filter(|v| v["state"] == s).cloned().collect::<Vec<_>>();
    a["publish"] = json!(of("running"));
    a["publish_failed"] = json!(of("error"));
}

// ------------------------------------------------------------------ galleries

#[derive(Clone)]
struct Target {
    id: i64,
    slug: String,
    title: String,
    album: i64,
    album_name: String,
    full: bool,
    web: usize,
    auto: bool,
    created: f64,
    updated: f64,
    synced: Option<f64>,
    sig: Option<String>,
    n_album: i64,
    n_live: i64,
}

fn read(r: &Row) -> rusqlite::Result<Target> {
    Ok(Target {
        id: r.get("id")?,
        slug: r.get("slug")?,
        title: r.get("title")?,
        album: r.get("album_id")?,
        album_name: r.get("album_name")?,
        full: r.get("full_res")?,
        web: r.get::<_, i64>("web_long_edge")?.clamp(640, 6000) as usize,
        auto: r.get("auto_sync")?,
        created: r.get("created_at")?,
        updated: r.get("updated_at")?,
        synced: r.get("last_sync_at")?,
        sig: r.get("manifest_sig")?,
        n_album: r.get("n_album")?,
        n_live: r.get("n_live")?,
    })
}

fn targets(app: &App) -> Res<Vec<Target>> {
    let c = app.db.conn()?;
    let v = c
        .prepare(
            "SELECT t.*, a.name AS album_name, (SELECT COUNT(*) FROM photo_album_members m JOIN photos p ON p.id=m.photo_id WHERE m.album_id=t.album_id AND p.rating >= 0) AS n_album, \
             (SELECT COUNT(*) FROM published_items i WHERE i.target_id=t.id) AS n_live FROM publish_targets t JOIN photo_albums a ON a.id=t.album_id ORDER BY t.created_at DESC",
        )?
        .query_map([], read)?
        .collect::<Result<_, _>>()?;
    Ok(v)
}

fn target(app: &App, id: i64) -> Res<Target> {
    targets(app)?.into_iter().find(|t| t.id == id).map_or_else(|| bad(404, "gallery not found"), Ok)
}

fn show(app: &App, t: &Target) -> Value {
    json!({
        "id": t.id, "slug": t.slug, "title": t.title, "album_id": t.album, "album_name": t.album_name, "full_res": t.full, "web_long_edge": t.web, "auto_sync": t.auto,
        "created_at": t.created, "updated_at": t.updated, "last_sync_at": t.synced, "manifest_sig": t.sig, "album_count": t.n_album, "live_count": t.n_live,
        "url": app.publisher.storage.read().unwrap().url(&t.slug), "job": latest(app, t.id).map(|j| j.view()),
    })
}

/// "Marokko 2026" → "marokko-2026-9f3a1c02": nobody finds a gallery without its link.
fn new_slug(title: &str) -> std::io::Result<String> {
    let mut s = String::new();
    for c in title.to_lowercase().chars() {
        if c.is_ascii_alphanumeric() {
            s.push(c);
        } else if !s.is_empty() && !s.ends_with('-') {
            s.push('-');
        }
    }
    let s = s.get(..40).unwrap_or(&s).trim_matches('-');
    let mut r = [0u8; 4];
    std::io::Read::read_exact(&mut std::fs::File::open("/dev/urandom")?, &mut r)?;
    Ok(format!("{}-{:08x}", if s.is_empty() { "gallery" } else { s }, u32::from_be_bytes(r)))
}

fn key(slug: &str, sub: &str, stem: &str) -> String {
    format!("g/{slug}/{sub}/{stem}.{}", if sub == "t" { "webp" } else { "jpg" })
}

fn wipe(b: &Bucket, slug: &str) -> Res<usize> {
    if slug.len() < 9 || slug.contains('/') {
        return bad(500, "refusing to clear without a gallery name");
    }
    let keys = b.list(&format!("g/{slug}/"))?;
    // First of all what makes the link work.
    let (first, rest): (Vec<_>, Vec<_>) = keys.iter().partition(|k| k.ends_with("/manifest.json"));
    for k in first.into_iter().chain(rest) {
        b.delete(k)?;
    }
    Ok(keys.len())
}

/// Takes a gallery offline and forgets it. Its record stays when the storage can't be reached:
/// otherwise nobody would know any more that the photos are still on the web.
fn drop_target(app: &App, t: &Target, purge: bool) -> Res<()> {
    if let Some(j) = latest(app, t.id) {
        j.cancelled.store(true, Ordering::Relaxed);
        let end = Instant::now() + Duration::from_secs(60);
        while !j.over() {
            if Instant::now() > end {
                return bad(409, "the gallery is still uploading; try again in a minute");
            }
            std::thread::sleep(Duration::from_millis(100));
        }
    }
    if purge && (t.n_live > 0 || app.publisher.configured()) {
        wipe(&app.publisher.bucket()?, &t.slug).map_err(|e| Error::new(502, format!("still online, nothing was changed: {}", e.detail.as_str().unwrap_or("storage error"))))?;
    }
    let c = app.db.conn()?;
    c.execute("DELETE FROM published_items WHERE target_id=?", [t.id])?;
    c.execute("DELETE FROM publish_targets WHERE id=?", [t.id])?;
    app.publisher.kick();
    Ok(())
}

/// Takes the album's galleries offline; their addresses.
pub fn unpublish_album(app: &App, album: i64) -> Res<Vec<String>> {
    let mut out = Vec::new();
    for t in targets(app)?.into_iter().filter(|t| t.album == album) {
        drop_target(app, &t, true)?;
        out.push(t.slug);
    }
    Ok(out)
}

// ------------------------------------------------------------------ what a sync has to do

struct Upload {
    photo: String,
    stem: String,
    hash: String,
    old: Option<String>,
}

#[derive(Default)]
struct Plan {
    upload: Vec<Upload>,
    /// (photo, stem)
    remove: Vec<(String, String)>,
    unchanged: usize,
    deferred: usize,
    /// Nothing to send, but order or titles differ.
    reorder: bool,
}

impl Plan {
    fn dirty(&self) -> bool {
        !self.upload.is_empty() || !self.remove.is_empty() || self.reorder
    }
}

/// Can a photo whose file is gone still be drawn, from the engine's caches?
pub fn drawable(app: &App, id: &str, r: &Value) -> bool {
    app.preview_file(id).is_file() && (!recipe::has_film(r) || app.cfg.sub("previews_linear").join(format!("{id}.png")).is_file())
}

fn plan(app: &App, t: &Target, settle: f64) -> Res<Plan> {
    let mut p = Plan::default();
    let c = app.db.conn()?;
    let mut live: HashMap<String, (String, bool)> =
        c.prepare("SELECT photo_id, stem, has_full FROM published_items WHERE target_id=?")?.query_map([t.id], |r| Ok((r.get(0)?, (r.get(1)?, r.get(2)?))))?.collect::<Result<_, _>>()?;
    type M = (String, String, i64, bool, Option<String>, Option<f64>);
    let members: Vec<M> = c
        .prepare(&format!(
            "SELECT p.id, p.path, p.rating, p.missing_since IS NOT NULL OR p.deleted_at IS NOT NULL, e.recipe_json, e.updated_at FROM photo_album_members m JOIN photo_albums a ON a.id=m.album_id \
             JOIN photos p ON p.id=m.photo_id LEFT JOIN saved_edits e ON e.photo_id=p.id WHERE m.album_id=? AND p.kind != 'video' ORDER BY {MEMBER_ORDER}"
        ))?
        .query_map([t.album], |r| Ok((r.get(0)?, r.get(1)?, r.get::<_, Option<i64>>(2)?.unwrap_or(0), r.get(3)?, r.get(4)?, r.get(5)?)))?
        .collect::<Result<_, _>>()?;
    drop(c);
    let plain = recipe::default();
    for (id, path, rating, missing, edit, at) in members {
        let gone = missing || !Path::new(&path).exists();
        if rating < 0 && !(gone && live.contains_key(&id)) {
            continue; // rejected: comes off (what is left in `live`)
        }
        let cur = live.remove(&id);
        if rating < 0 {
            p.unchanged += 1; // the upload may be the last copy; the manifest hides it
            continue;
        }
        let r = edit.and_then(|j| recipe::normalize(&serde_json::from_str(&j).ok()?).ok());
        let r = r.as_ref().unwrap_or(&plain);
        let hash = recipe::hash(r);
        let stem = format!("{id}-{}", &hash[..8]);
        let same = cur.as_ref().is_some_and(|c| c.0 == stem && (gone || c.1 || !t.full));
        if same || (gone && !drawable(app, &id, r)) {
            p.unchanged += 1;
        } else if settle > 0.0 && now() - at.unwrap_or(0.0) < settle {
            p.deferred += 1;
        } else {
            p.upload.push(Upload { photo: id, old: cur.map(|c| c.0).filter(|o| *o != stem), stem, hash });
        }
    }
    p.remove = live.into_iter().map(|(id, l)| (id, l.0)).collect();
    if p.upload.is_empty() && p.remove.is_empty() {
        let m = shown(app, t)?;
        p.reorder = match &t.sig {
            Some(s) => *s != signature(&m),
            // From before there were signatures: only an order made by hand can differ.
            None => !m.is_empty() && app.db.conn()?.query_row("SELECT COALESCE(order_mode,'')='manual' FROM photo_albums WHERE id=?", [t.album], |r| r.get(0))?,
        };
    }
    Ok(p)
}

// ------------------------------------------------------------------ the manifest

/// What the gallery shows, in the album's order.
fn shown(app: &App, t: &Target) -> Res<Vec<Value>> {
    let c = app.db.conn()?;
    let v = c
        .prepare(&format!(
            "SELECT i.stem, i.has_full, i.width, i.height, i.web_bytes, i.full_bytes, p.filename, p.camera, p.capture_dt FROM published_items i JOIN photos p ON p.id=i.photo_id \
             JOIN photo_album_members m ON m.photo_id=i.photo_id AND m.album_id=?1 JOIN photo_albums a ON a.id=m.album_id WHERE i.target_id=?2 AND p.rating >= 0 ORDER BY {MEMBER_ORDER}"
        ))?
        .query_map([t.album, t.id], |r| {
            let file: String = r.get(6)?;
            let stem = Path::new(&file).file_stem().unwrap_or_default().to_string_lossy().to_string();
            let n = |i: usize| r.get::<_, Option<i64>>(i);
            Ok(json!({"k": r.get::<_, String>(0)?, "name": format!("{stem}-edit.jpg"), "w": n(2)?.unwrap_or(0), "h": n(3)?.unwrap_or(0), "cam": r.get::<_, Option<String>>(7)?,
                      "dt": r.get::<_, Option<String>>(8)?, "full": r.get::<_, bool>(1)?, "bytes": n(5)?.or(n(4)?).unwrap_or(0)}))
        })?
        .collect::<Result<_, _>>()?;
    Ok(v)
}

fn signature(photos: &[Value]) -> String {
    use sha1::Digest;
    let s = photos.iter().filter_map(|p| p["k"].as_str()).collect::<Vec<_>>().join("\n");
    sha1::Sha1::digest(s.as_bytes()).iter().map(|b| format!("{b:02x}")).collect()
}

fn send_manifest(app: &App, b: &Bucket, t: &Target) -> Res<()> {
    let photos = shown(app, t)?;
    let m = json!({"v": 1, "slug": t.slug, "title": t.title, "count": photos.len(), "full_res": t.full, "updated_at": now(), "cover": photos.first().map(|p| p["k"].clone()), "photos": photos});
    b.put(&format!("g/{}/manifest.json", t.slug), m.to_string().as_bytes(), "application/json", MANIFEST)?;
    app.db.conn()?.execute("UPDATE publish_targets SET manifest_sig=? WHERE id=?", params![signature(&photos), t.id])?;
    Ok(())
}

// ------------------------------------------------------------------ syncing

/// The finished picture, and whether it is only the preview (the file is gone).
pub fn picture(app: &App, id: &str, r: &Value) -> Res<(Vec<u8>, bool)> {
    let p = app.photo(id)?;
    if p.path.is_file() {
        let _one = app.publisher.rendering.lock().unwrap();
        // On the low-priority threads: nobody is looking at this one.
        return Ok((app.background.install(|| app.rendered(&p, r))?.0, false));
    }
    if !drawable(app, id, r) {
        return bad(410, "the file is gone, and there is no preview of it");
    }
    Ok((app.preview_edit(&p, r, PREVIEW_LONG_EDGE)?, true))
}

fn upload(app: &App, b: &Bucket, t: &Target, u: &Upload) -> Res<()> {
    let r = edits::get(app, &u.photo)?.map_or_else(recipe::default, |e| e.recipe);
    if recipe::hash(&r) != u.hash {
        return Ok(()); // edited since; the next sync takes it
    }
    // No metadata in any of them: neither place nor serial number leave the house.
    let (full, preview) = picture(app, &u.photo, &r)?;
    let i = codec::decode_bytes(&full)?;
    let (w, h) = (i.w, i.h);
    let web = i.fit(t.web);
    let web_jpg = codec::jpeg_export(&web, 85)?;
    let thumb = codec::webp(&web.fit(512), 82.0)?;
    let full = (t.full && !preview).then_some(full);
    b.put(&key(&t.slug, "t", &u.stem), &thumb, "image/webp", FOREVER)?;
    b.put(&key(&t.slug, "w", &u.stem), &web_jpg, "image/jpeg", FOREVER)?;
    if let Some(f) = &full {
        b.put(&key(&t.slug, "f", &u.stem), f, "image/jpeg", FOREVER)?;
    }
    app.db.conn()?.execute(
        "INSERT OR REPLACE INTO published_items(target_id, photo_id, stem, recipe_hash, has_full, width, height, web_bytes, full_bytes, uploaded_at) VALUES(?,?,?,?,?,?,?,?,?,?)",
        params![t.id, u.photo, u.stem, u.hash, full.is_some(), w as i64, h as i64, web_jpg.len() as i64, full.map(|f| f.len() as i64), now()],
    )?;
    Ok(())
}

fn delete_stem(b: &Bucket, slug: &str, stem: &str) -> Result<(), String> {
    ["t", "w", "f"].iter().try_for_each(|s| b.delete(&key(slug, s, stem)))
}

fn sync(app: &App, id: i64, job: &Job) -> Res<()> {
    let (t, b) = (target(app, id)?, app.publisher.bucket()?);
    let p = plan(app, &t, 0.0)?;
    job.set(json!({"total": p.upload.len() + p.remove.len(), "unchanged": p.unchanged}));
    let failed: Mutex<Option<String>> = Mutex::new(None);
    let fail = |e: String| {
        job.add("errored", 1);
        eprintln!("engine: gallery {}: {e}", t.slug);
        let mut f = failed.lock().unwrap();
        f.get_or_insert(e);
    };
    let text = |e: Error| e.detail.as_str().map_or_else(|| e.detail.to_string(), str::to_string);

    // What must leave leaves now, not after hours of uploads.
    for (photo, stem) in &p.remove {
        if job.stopped() {
            return Ok(());
        }
        match delete_stem(&b, &t.slug, stem) {
            Ok(()) => {
                app.db.conn()?.execute("DELETE FROM published_items WHERE target_id=? AND photo_id=?", params![id, photo])?;
                job.add("removed", 1);
            }
            Err(e) => fail(e),
        }
        job.add("done", 1);
    }
    if !t.full {
        // Downloads were turned off: the full-size files go too, not only the button.
        let v: Vec<(String, String)> =
            app.db.conn()?.prepare("SELECT photo_id, stem FROM published_items WHERE target_id=? AND has_full=1")?.query_map([id], |r| Ok((r.get(0)?, r.get(1)?)))?.collect::<Result<_, _>>()?;
        for (photo, stem) in v {
            match b.delete(&key(&t.slug, "f", &stem)) {
                Ok(()) => {
                    app.db.conn()?.execute("UPDATE published_items SET has_full=0, full_bytes=NULL WHERE target_id=? AND photo_id=?", params![id, photo])?;
                }
                Err(e) => fail(e),
            }
        }
    }
    if !p.remove.is_empty() {
        send_manifest(app, &b, &t)?;
    }

    let queue = Mutex::new(p.upload.iter());
    let old: Mutex<Vec<&str>> = Default::default();
    let told = Mutex::new(Instant::now());
    std::thread::scope(|s| {
        for _ in 0..2 {
            s.spawn(|| loop {
                while !job.stopped() && job.view()["priority"] != true && app.jobs.all("publish").iter().any(|j| !j.over() && j.view()["priority"] == true) {
                    std::thread::sleep(Duration::from_secs(1));
                }
                let next = queue.lock().unwrap().next();
                let Some(u) = next.filter(|_| !job.stopped()) else { break };
                job.set(json!({"current": u.photo}));
                match upload(app, &b, &t, u) {
                    Ok(()) => {
                        job.add("uploaded", 1);
                        old.lock().unwrap().extend(u.old.as_deref());
                    }
                    Err(e) => fail(text(e)),
                }
                job.add("done", 1);
                // A first sync can take hours: the link shows what is there already.
                let due = {
                    let mut at = told.lock().unwrap();
                    let due = at.elapsed() > SWEEP;
                    if due {
                        *at = Instant::now();
                    }
                    due
                };
                if due && !job.stopped() {
                    let _ = send_manifest(app, &b, &t);
                }
            });
        }
    });
    if job.stopped() {
        return Ok(());
    }
    send_manifest(app, &b, &t)?;
    // Only now does no manifest name the replaced ones any more.
    for s in old.into_inner().unwrap() {
        if let Err(e) = delete_stem(&b, &t.slug, s) {
            eprintln!("engine: gallery {}: {e}", t.slug);
        }
    }
    job.set(json!({"current": null}));
    if let Some(e) = failed.into_inner().unwrap() {
        return bad(502, e);
    }
    app.db.conn()?.execute("UPDATE publish_targets SET last_sync_at=? WHERE id=?", params![now(), id])?;
    Ok(())
}

/// A new link (and title) for the gallery; the old one dies. The old files go last, so an
/// interruption leaves the old link working.
fn move_link(app: &App, id: i64, title: Option<String>, job: &Job) -> Res<()> {
    let (t, b) = (target(app, id)?, app.publisher.bucket()?);
    let title = title.unwrap_or_else(|| t.album_name.clone());
    let slug = new_slug(&title)?;
    let items: Vec<(String, bool)> = app.db.conn()?.prepare("SELECT stem, has_full FROM published_items WHERE target_id=?")?.query_map([id], |r| Ok((r.get(0)?, r.get(1)?)))?.collect::<Result<_, _>>()?;
    job.set(json!({"total": items.len()}));
    for (stem, full) in &items {
        for s in ["t", "w", "f"].iter().filter(|s| **s != "f" || *full) {
            b.copy(&key(&t.slug, s, stem), &key(&slug, s, stem))?;
        }
        job.add("done", 1);
    }
    let new = Target { slug: slug.clone(), title: title.clone(), ..t.clone() };
    send_manifest(app, &b, &new)?;
    app.db.conn()?.execute("UPDATE publish_targets SET slug=?, title=?, updated_at=? WHERE id=?", params![slug, title, now(), id])?;
    job.set(json!({"slug": slug, "url": app.publisher.storage.read().unwrap().url(&new.slug)}));
    wipe(&b, &t.slug)?;
    Ok(())
}

fn latest(app: &App, id: i64) -> Option<Arc<Job>> {
    app.jobs.all("publish").into_iter().rev().find(|j| j.view()["target_id"] == id)
}

fn begin(app: &Arc<App>, id: i64, kind: &str, work: impl FnOnce(&App, &Job) -> Res<()> + Send + 'static) -> Res<Result<Arc<Job>, Arc<Job>>> {
    let _one = app.publisher.starting.lock().unwrap();
    if let Some(j) = latest(app, id).filter(|j| !j.over()) {
        return Ok(Err(j));
    }
    app.publisher.bucket()?;
    let t = target(app, id)?;
    let init = json!({"target_id": id, "slug": t.slug, "title": t.title, "kind": kind, "url": app.publisher.storage.read().unwrap().url(&t.slug), "total": 0, "done": 0, "uploaded": 0, "removed": 0, "errored": 0, "unchanged": 0, "current": null, "priority": false});
    let a = app.clone();
    Ok(Ok(app.jobs.start("publish", init, move |job| {
        let r = work(&a, job);
        *a.publisher.changed.lock().unwrap() = None;
        r
    })))
}

/// Looks every two minutes, and soon after a change, for galleries to bring up to date.
pub fn start(app: &Arc<App>) {
    let app = app.clone();
    std::thread::spawn(move || {
        std::thread::sleep(Duration::from_secs(20));
        loop {
            if app.publisher.configured() {
                if let Err(e) = sweep(&app) {
                    eprintln!("engine: galleries: {e}");
                }
            }
            let (l, c) = &app.publisher.wake;
            *c.wait_timeout_while(l.lock().unwrap(), SWEEP, |w| !*w).unwrap().0 = false;
        }
    });
}

fn sweep(app: &Arc<App>) -> Res<()> {
    for t in targets(app)?.into_iter().filter(|t| t.auto) {
        let last = latest(app, t.id).map(|j| j.view());
        let failed = last.as_ref().is_some_and(|j| j["state"] == "error" && now() - j["finished_at"].as_f64().unwrap_or(0.0) < AFTER_ERROR);
        if !failed && plan(app, &t, SETTLE)?.dirty() {
            let _ = begin(app, t.id, "sync", move |a, j| sync(a, t.id, j))?;
        }
    }
    Ok(())
}

// ------------------------------------------------------------------ routes

pub fn r_status(app: &Arc<App>, _: Rq) -> Res<Response> {
    let s = app.publisher.storage.read().unwrap().clone();
    let jobs: Vec<Value> = app.jobs.all("publish").iter().map(|j| j.view()).collect();
    ok(json!({"configured": s.complete(), "bucket": s.complete().then_some(s.bucket), "base_url": Some(s.base_url).filter(|u| !u.is_empty()), "auto_interval": SWEEP.as_secs(), "jobs": jobs}))
}

fn settings(app: &App) -> Value {
    let s = app.publisher.storage.read().unwrap();
    json!({"endpoint": s.endpoint, "access_key_id": s.access_key_id, "has_secret": !s.secret_access_key.is_empty(), "bucket": s.bucket, "base_url": s.base_url, "configured": s.complete()})
}
pub fn r_settings(app: &Arc<App>, _: Rq) -> Res<Response> {
    ok(settings(app))
}

/// Saves the storage after trying it, so a typo shows here and not at the first sync.
pub fn r_settings_save(app: &Arc<App>, rq: Rq) -> Res<Response> {
    let b = rq.json()?;
    let mut s = app.publisher.storage.read().unwrap().clone();
    for (k, f) in [("endpoint", &mut s.endpoint), ("access_key_id", &mut s.access_key_id), ("secret_access_key", &mut s.secret_access_key), ("bucket", &mut s.bucket), ("base_url", &mut s.base_url)] {
        if let Some(v) = b[k].as_str() {
            *f = v.trim().trim_end_matches('/').to_string();
        }
    }
    let test = std::env::var_os("P3K_PLAIN_HTTP").is_some();
    for (u, what) in [(&s.endpoint, "storage"), (&s.base_url, "gallery")] {
        if !u.is_empty() && !u.starts_with("https://") && !test {
            return bad(422, format!("the {what} address must start with https://"));
        }
    }
    let old = app.publisher.storage.read().unwrap().clone();
    let moved = (&old.endpoint, &old.bucket) != (&s.endpoint, &s.bucket);
    if moved && targets(app)?.iter().any(|t| t.n_live > 0) {
        return bad(409, "unpublish the galleries first: they are in the storage used until now");
    }
    if s.complete() {
        Bucket::new(&s).check().or_else(|e| bad(422, e))?;
    }
    app.publisher.storage.write().unwrap().clone_from(&s);
    let mut f = File::load(&app.cfg.file);
    f.galleries = Some(s);
    f.save(&app.cfg.file)?;
    app.publisher.kick();
    ok(settings(app))
}

pub fn r_check(app: &Arc<App>, _: Rq) -> Res<Response> {
    let r = app.publisher.bucket().and_then(|b| Ok(b.check()?));
    ok(match r {
        Ok(()) => json!({"ok": true}),
        Err(e) => json!({"ok": false, "error": e.detail}),
    })
}

pub fn r_list(app: &Arc<App>, _: Rq) -> Res<Response> {
    ok(json!({"items": targets(app)?.iter().map(|t| show(app, t)).collect::<Vec<_>>()}))
}
pub fn r_get(app: &Arc<App>, rq: Rq) -> Res<Response> {
    ok(show(app, &target(app, rq.id("id")?)?))
}

fn web_edge(b: &Value) -> Res<Option<i64>> {
    match &b["web_long_edge"] {
        Value::Null => Ok(None),
        v => match v.as_i64().filter(|n| (640..=6000).contains(n)) {
            Some(n) => Ok(Some(n)),
            None => bad(422, "web_long_edge must be between 640 and 6000"),
        },
    }
}

pub fn r_create(app: &Arc<App>, rq: Rq) -> Res<Response> {
    let b = rq.json()?;
    let album = b["album_id"].as_i64().unwrap_or(0);
    let found: Option<String> = app.db.conn()?.query_row("SELECT name FROM photo_albums WHERE id=?", [album], |r| r.get(0)).optional()?;
    let Some(album_name) = found else { return bad(404, "album not found") };
    let title = if b["title"].is_null() { album_name } else { name(&b, "title", 120)? };
    let id = {
        let c = app.db.conn()?;
        c.execute(
            "INSERT INTO publish_targets(slug, title, album_id, full_res, web_long_edge, auto_sync, created_at, updated_at) VALUES(?1,?2,?3,?4,?5,?6,?7,?7)",
            params![new_slug(&title)?, title, album, b["full_res"] != false, web_edge(&b)?.unwrap_or(2048), b["auto_sync"] != false, now()],
        )?;
        c.last_insert_rowid()
    };
    app.publisher.kick();
    ok(show(app, &target(app, id)?))
}

pub fn r_update(app: &Arc<App>, rq: Rq) -> Res<Response> {
    let (id, b) = (rq.id("id")?, rq.json()?);
    let t = target(app, id)?;
    let title = if b["title"].is_null() { t.title.clone() } else { name(&b, "title", 120)? };
    let renamed = title != t.title || b["full_res"].as_bool().is_some_and(|f| f != t.full);
    app.db.conn()?.execute(
        // Without a signature the next sync writes the manifest again: it holds the title, and what may be downloaded.
        "UPDATE publish_targets SET title=?, full_res=?, web_long_edge=?, auto_sync=?, updated_at=?, manifest_sig=CASE WHEN ? THEN '' ELSE manifest_sig END WHERE id=?",
        params![title, b["full_res"].as_bool().unwrap_or(t.full), web_edge(&b)?.unwrap_or(t.web as i64), b["auto_sync"].as_bool().unwrap_or(t.auto), now(), renamed, id],
    )?;
    app.publisher.kick();
    ok(show(app, &target(app, id)?))
}

pub fn r_delete(app: &Arc<App>, rq: Rq) -> Res<Response> {
    let purge = rq.q_bool("purge") != Some(false);
    drop_target(app, &target(app, rq.id("id")?)?, purge)?;
    ok(json!({"deleted": true, "purged": purge}))
}

pub fn r_plan(app: &Arc<App>, rq: Rq) -> Res<Response> {
    let t = target(app, rq.id("id")?)?;
    let p = plan(app, &t, 0.0)?;
    ok(json!({"target_id": t.id, "slug": t.slug, "upload": p.upload.len(), "remove": p.remove.len(), "unchanged": p.unchanged, "deferred": p.deferred, "reorder": p.reorder, "dirty": p.dirty()}))
}

pub fn r_sync(app: &Arc<App>, rq: Rq) -> Res<Response> {
    let id = rq.id("id")?;
    let (Ok(j) | Err(j)) = begin(app, id, "sync", move |a, j| sync(a, id, j))?;
    if rq.q_bool("priority") == Some(true) {
        j.set(json!({"priority": true}));
    }
    ok(j.view())
}

pub fn r_move(app: &Arc<App>, rq: Rq) -> Res<Response> {
    let id = rq.id("id")?;
    let b = if rq.body.is_empty() { Value::Null } else { rq.json()? };
    let title = if b["title"].is_null() { None } else { Some(name(&b, "title", 120)?) };
    match begin(app, id, "refresh", move |a, j| move_link(a, id, title, j))? {
        Ok(j) => ok(j.view()),
        Err(_) => bad(409, "the gallery is uploading; try again when it is done"),
    }
}

/// Deletes files in the gallery's folder that belong to no photo (left by interruptions).
pub fn r_reconcile(app: &Arc<App>, rq: Rq) -> Res<Response> {
    let t = target(app, rq.id("id")?)?;
    if latest(app, t.id).is_some_and(|j| !j.over()) {
        return bad(409, "the gallery is uploading; try again when it is done");
    }
    let b = app.publisher.bucket()?;
    let keys = b.list(&format!("g/{}/", t.slug))?;
    let stems: std::collections::HashSet<String> = app.db.conn()?.prepare("SELECT stem FROM published_items WHERE target_id=?")?.query_map([t.id], |r| r.get(0))?.collect::<Result<_, _>>()?;
    let mut n = 0;
    for k in keys.iter().filter(|k| !k.ends_with("/manifest.json")) {
        if !stems.contains(&*Path::new(k).file_stem().unwrap_or_default().to_string_lossy()) {
            b.delete(k)?;
            n += 1;
        }
    }
    ok(json!({"orphans_deleted": n}))
}

pub fn r_job(app: &Arc<App>, rq: Rq) -> Res<Response> {
    ok(app.jobs.get("publish", rq.p("id"))?.view())
}

pub fn r_qr(app: &Arc<App>, rq: Rq) -> Res<Response> {
    let t = target(app, rq.id("id")?)?;
    match app.publisher.storage.read().unwrap().url(&t.slug) {
        Some(u) => bytes(crate::phone::qr(&u)?, "image/png", NO_STORE),
        None => bad(409, "set up the gallery site's address first"),
    }
}

/// How many photos of each gallery changed since its last sync. Reads every recipe, so the
/// answer is kept for a minute.
pub fn r_changed(app: &Arc<App>, _: Rq) -> Res<Response> {
    if let Some((at, v)) = app.publisher.changed.lock().unwrap().as_ref() {
        if at.elapsed().as_secs() < 60 {
            return ok(v.clone());
        }
    }
    let v: Vec<Value> = targets(app)?.iter().map(|t| json!({"id": t.id, "title": t.title, "auto_sync": t.auto, "changed": plan(app, t, 0.0).ok().map(|p| p.upload.len() + p.remove.len())})).collect();
    let v = json!(v);
    *app.publisher.changed.lock().unwrap() = Some((Instant::now(), v.clone()));
    ok(v)
}
