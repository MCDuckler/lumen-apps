//! Camera cards in this computer: found where the desktop mounts them, listed, imported from
//! (see import.rs) and cleared.

use crate::http::{bad, bytes, ok, strings, Res, Rq};
use crate::import::{self, Item, Target};
use crate::{codec, events::Bus, media, raw, recipe, App};
use axum::response::Response;
use serde_json::{json, Value};
use std::collections::{BTreeMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering::Relaxed};
use std::sync::{Arc, Mutex};

#[derive(Clone)]
struct Photo {
    rel: String,
    name: String,
    size: i64,
    mtime: f64,
    capture_dt: Option<String>,
    camera: Option<String>,
    fp: String,
}

/// What cameras write to. Other folders on a card are the owner's own (a backup, say): never
/// offered for import, and never for deleting.
const CAMERA_DIRS: [&str; 2] = ["DCIM", "PRIVATE"];

struct Card {
    mount: PathBuf,
    label: String,
    found: f64,
    /// None until listed
    photos: Option<Vec<Photo>>,
    /// Files read and all, while it is listed.
    read: Arc<(AtomicUsize, AtomicUsize)>,
    /// Listing was started ahead.
    asked: bool,
    seen: bool,
}

#[derive(Default)]
pub struct Cards {
    all: Mutex<BTreeMap<String, Card>>,
    listing: Mutex<()>,
}

fn mounts() -> Vec<PathBuf> {
    let user = std::env::var("USER").unwrap_or_default();
    // P3K_CARDS: the only folder to look in (tests: never a real card).
    let places = match std::env::var_os("P3K_CARDS") {
        Some(p) => vec![PathBuf::from(p)],
        None => vec![Path::new("/run/media").join(&user), Path::new("/media").join(&user), PathBuf::from("/media")],
    };
    places
        .iter()
        .flat_map(|d| std::fs::read_dir(d).into_iter().flatten().flatten())
        .map(|e| e.path())
        .filter(|p| p.join("DCIM").is_dir())
        .collect()
}

/// Every file in the camera's folders, in order.
fn camera_files(mount: &Path) -> Vec<PathBuf> {
    CAMERA_DIRS
        .iter()
        .flat_map(|d| walkdir::WalkDir::new(mount.join(d)).sort_by_file_name().into_iter().filter_entry(|e| e.depth() == 0 || !e.file_name().to_string_lossy().starts_with('.')).flatten())
        .filter(|e| e.file_type().is_file())
        .map(|e| e.into_path())
        .collect()
}

/// None: not a photo or video, or one of the camera's own index pictures.
fn read_one(mount: &Path, p: &Path) -> Option<Photo> {
    let kind = media::kind(p)?;
    let m = p.metadata().ok()?;
    let index = p.components().any(|c| matches!(c.as_os_str().to_str(), Some("THMBNL" | "MISC" | "AVF_INFO")));
    if index || m.len() < media::MIN_IMAGE_BYTES {
        return None;
    }
    let fp = import::fingerprint(p).ok()?;
    let mtime = crate::catalog::mtime(&m);
    let x = media::read_quick(p, kind, mtime);
    Some(Photo { rel: p.strip_prefix(mount).unwrap_or(p).to_string_lossy().to_string(), name: p.file_name()?.to_string_lossy().to_string(), size: m.len() as i64, mtime, capture_dt: x.capture_dt, camera: x.camera, fp })
}

impl Cards {
    pub fn by_label(&self, label: &str) -> Option<PathBuf> {
        self.all.lock().unwrap().values().find(|c| c.label == label).map(|c| c.mount.clone())
    }

    /// Cards that came or went since the last look.
    fn look(&self, bus: &Bus) {
        let now: BTreeMap<String, PathBuf> = mounts().into_iter().map(|m| (recipe::sha_hex(m.to_string_lossy().as_bytes())[..16].to_string(), m)).collect();
        let mut all = self.all.lock().unwrap();
        let before: HashSet<String> = all.keys().cloned().collect();
        all.retain(|h, _| now.contains_key(h));
        for (h, mount) in now {
            all.entry(h).or_insert_with(|| Card { label: mount.file_name().unwrap_or_default().to_string_lossy().to_string(), mount, found: crate::db::now(), photos: None, read: Default::default(), asked: false, seen: false });
        }
        if before != all.keys().cloned().collect() {
            drop(all);
            bus.send("cards", json!({}));
        }
    }

    /// Mount point, label and photos; reads the card the first time.
    fn listed(&self, h: &str) -> Res<(PathBuf, String, Vec<Photo>)> {
        let _one = self.listing.lock().unwrap();
        let (mount, label, progress) = match self.all.lock().unwrap().get(h) {
            None => return bad(404, "card not found"),
            Some(Card { mount, label, photos: Some(p), .. }) => return Ok((mount.clone(), label.clone(), p.clone())),
            Some(c) => (c.mount.clone(), c.label.clone(), c.read.clone()),
        };
        let files = camera_files(&mount);
        // A few at a time: a card answers several small reads faster than one after another.
        progress.0.store(0, Relaxed);
        progress.1.store(files.len(), Relaxed);
        let next = AtomicUsize::new(0);
        let read = Mutex::new(Vec::with_capacity(files.len()));
        std::thread::scope(|s| {
            for _ in 0..6 {
                s.spawn(|| loop {
                    let i = next.fetch_add(1, Relaxed);
                    let Some(p) = files.get(i) else { break };
                    if let Some(p) = read_one(&mount, p) {
                        read.lock().unwrap().push((i, p));
                    }
                    progress.0.fetch_add(1, Relaxed);
                });
            }
        });
        let mut read = read.into_inner().unwrap();
        read.sort_by_key(|(i, _)| *i);
        let v: Vec<Photo> = read.into_iter().map(|(_, p)| p).collect();
        if let Some(c) = self.all.lock().unwrap().get_mut(h) {
            c.photos = Some(v.clone());
        }
        Ok((mount, label, v))
    }
}

pub fn start(app: &Arc<App>) {
    let app = app.clone();
    std::thread::spawn(move || loop {
        app.cards.look(&app.events);
        std::thread::sleep(std::time::Duration::from_secs(3));
    });
}

fn summary(h: &str, c: &Card) -> Value {
    let (total, free) = import::disk(&c.mount);
    json!({"hash": h, "label": c.label, "bytes_total": total, "bytes_free": free, "photo_count": c.photos.as_ref().map_or(0, Vec::len), "discovered_at": c.found, "scanning": c.photos.is_none(), "mount": c.mount, "files_read": c.read.0.load(Relaxed), "files": c.read.1.load(Relaxed)})
}

/// What counts as a new photo: a JPEG shot along with a RAW is no photo of its own.
fn counted(v: &[Photo]) -> Vec<(String, i64)> {
    let stem = |p: &Photo| p.rel.rsplit_once('.').map_or(p.rel.clone(), |r| r.0.to_string());
    let raw = |p: &Photo| media::is_raw(Path::new(&p.name));
    let raws: HashSet<String> = v.iter().filter(|p| raw(p)).map(stem).collect();
    v.iter().filter(|p| raw(p) || media::mime(Path::new(&p.name)) != "image/jpeg" || !raws.contains(&stem(p))).map(|p| (p.fp.clone(), p.size)).collect()
}

pub fn r_list(app: &Arc<App>, _: Rq) -> Res<Response> {
    let mut items = Vec::new();
    let mut seen = Vec::new();
    let list: Vec<(Value, bool, Option<Vec<(String, i64)>>)> = {
        let mut all = app.cards.all.lock().unwrap();
        seen.extend(all.iter().filter(|(_, c)| c.seen).map(|(h, _)| h.clone()));
        all.iter_mut().map(|(h, c)| (summary(h, c), std::mem::replace(&mut c.asked, true), c.photos.as_ref().map(|p| counted(p)))).collect()
    };
    for (mut s, asked, photos) in list {
        match photos {
            Some(p) => {
                let have = import::matches(app, &p)?;
                s["new_count"] = json!(p.iter().filter(|(fp, _)| !have.contains_key(fp)).count());
            }
            None if asked => {}
            None => {
                // Listed ahead, so the count is there when someone looks.
                let (app, h) = (app.clone(), s["hash"].as_str().unwrap_or("").to_string());
                std::thread::spawn(move || app.cards.listed(&h).map(|_| app.events.send("cards", json!({}))));
            }
        }
        items.push(s);
    }
    ok(json!({"items": items, "acknowledged": seen}))
}

pub fn r_seen(app: &Arc<App>, rq: Rq) -> Res<Response> {
    if let Some(c) = app.cards.all.lock().unwrap().get_mut(rq.p("card")) {
        c.seen = true;
    }
    ok(json!({"acknowledged": rq.p("card")}))
}

pub fn r_photos(app: &Arc<App>, rq: Rq) -> Res<Response> {
    let h = rq.p("card");
    let (_, _, v) = app.cards.listed(h)?;
    let have = import::matches(app, &v.iter().map(|p| (p.fp.clone(), p.size)).collect::<Vec<_>>())?;
    let items: Vec<Value> = v.iter().map(|p| json!({"rel_path": p.rel, "name": p.name, "size": p.size, "mtime": p.mtime, "capture_dt": p.capture_dt, "camera": p.camera, "fp": p.fp, "in_library": have.contains_key(&p.fp)})).collect();
    let card = app.cards.all.lock().unwrap().get(h).map(|c| summary(h, c));
    ok(json!({"card": card, "items": items}))
}

/// `/sdcards/{card}/thumb?path=…`, or the older `/sdcards/{card}/photos/<path>/thumb`.
pub fn r_thumb(app: &Arc<App>, rq: Rq) -> Res<Response> {
    let size = rq.q_int("size", 64, 2048)?.unwrap_or(320) as usize;
    let rel = rq.q("path").unwrap_or_else(|| rq.p("rest").trim_end_matches("/thumb"));
    // Only what was listed: no path of the client's own making is opened.
    let (mount, _, v) = app.cards.listed(rq.p("card"))?;
    let Some(p) = v.iter().find(|p| p.rel == rel) else { return bad(404, "not on this card") };
    let file = mount.join(&p.rel);
    let i = match media::kind(&file) {
        Some("raw") => raw::embedded(&file).or_else(|_| {
            let _s = app.decodes.take();
            raw::decode(&file, true, 8, raw::Space::Display).and_then(|d| match d.px {
                raw::Pixels::U8(px) => Ok(codec::Rgb { w: d.w, h: d.h, px }),
                _ => Err("unexpected depth".into()),
            })
        })?,
        Some("video") => codec::video_poster(&file, size, None)?,
        _ => codec::open(&file)?,
    };
    bytes(codec::jpeg(&i.fit(size), 82, false)?, "image/jpeg", "public, max-age=3600")
}

fn days_off(dt: &str, days: i64) -> String {
    chrono::NaiveDateTime::parse_from_str(dt, "%Y:%m:%d %H:%M:%S").map_or(dt.into(), |t| (t - chrono::Duration::days(days)).format("%Y:%m:%d %H:%M:%S").to_string())
}

/// Imports the chosen photos of a card.
pub fn r_import(app: &Arc<App>, rq: Rq) -> Res<Response> {
    let b = rq.json()?;
    let want: HashSet<String> = strings(&b, "selected", 100_000)?.into_iter().collect();
    let (mount, label, mut v) = app.cards.listed(rq.p("card"))?;
    // A camera whose clock is ahead: the folder is named by the date put right.
    if let Some(days) = b["future_days_off"].as_i64().filter(|d| (1..=20_000).contains(d)) {
        let now = chrono::Local::now().format("%Y:%m:%d").to_string();
        for p in v.iter_mut() {
            p.capture_dt = p.capture_dt.take().map(|d| if d.get(..10).is_some_and(|x| x > now.as_str()) { days_off(&d, days) } else { d });
        }
    }
    let files: Vec<Item> = v.into_iter().filter(|p| want.contains(&p.rel)).map(|p| Item { name: p.name, size: p.size, fp: p.fp, capture_dt: p.capture_dt, mtime: Some(p.mtime), src: Some(p.rel) }).collect();
    let r = import::create(app, &files, &Target::from_json(&b), "card", Some(&label))?;
    if r["state"] == "open" {
        import::start_copy(app, r["id"].as_str().unwrap_or(""), mount);
    }
    r_seen(app, rq)?;
    ok(r)
}

/// Deletes from the card what is safely in the library (`selected`, or everything).
pub fn r_clear(app: &Arc<App>, rq: Rq) -> Res<Response> {
    let b = rq.json()?;
    let h = rq.p("card").to_string();
    let want: Option<HashSet<String>> = if b["selected"].is_null() { None } else { Some(strings(&b, "selected", 100_000)?.into_iter().collect()) };
    let (mount, _, v) = app.cards.listed(&h)?;
    let items: Vec<(String, String, i64)> = v.into_iter().filter(|p| want.as_ref().is_none_or(|w| w.contains(&p.rel))).map(|p| (p.rel, p.fp, p.size)).collect();
    let a = app.clone();
    let job = app.jobs.start("clear", json!({"kind": "clear", "card_hash": h, "total": items.len(), "done": 0, "deleted": 0, "kept": 0, "errored": 0}), move |job| {
        let r = import::clear_card(&a, &mount, &items, job);
        if let Some(c) = a.cards.all.lock().unwrap().get_mut(&h) {
            (c.photos, c.asked) = (None, false);
        }
        r
    });
    ok(json!({"job_id": job.id}))
}

pub fn r_job(app: &Arc<App>, rq: Rq) -> Res<Response> {
    ok(app.jobs.get("clear", rq.p("id"))?.view())
}

#[cfg(test)]
mod tests {
    #[test]
    fn only_camera_folders() {
        let d = std::env::temp_dir().join(format!("p3k-card-{}", std::process::id()));
        for f in ["DCIM/100MSDCF/A.ARW", "DCIM/.Trash/B.ARW", "PRIVATE/M4ROOT/CLIP/C.MP4", "BACKUP/D.ARW", "E.ARW"] {
            let p = d.join(f);
            std::fs::create_dir_all(p.parent().unwrap()).unwrap();
            std::fs::write(p, b"x").unwrap();
        }
        let got: Vec<String> = super::camera_files(&d).iter().map(|p| p.strip_prefix(&d).unwrap().to_string_lossy().to_string()).collect();
        std::fs::remove_dir_all(&d).unwrap();
        assert_eq!(got, ["DCIM/100MSDCF/A.ARW", "PRIVATE/M4ROOT/CLIP/C.MP4"]);
    }
}
