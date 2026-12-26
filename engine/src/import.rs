//! Getting new photos in, sent by a client (in chunks that can be resumed) or copied from a
//! card in this computer. One way for both:
//!
//!   manifest  every file comes with a fingerprint, so what the library has is known before a
//!             byte moves
//!   receive   into `.incoming/<import>/<fid>.part` in the library folder
//!   finish    fingerprint checked again, must be readable, renamed into the batch's folder
//!             ("<earliest day> <name>") and indexed right away

use crate::db::now;
use crate::http::{bad, ok, Error, Res, Rq};
use crate::{albums, media, raw, App};
use axum::response::Response;
use regex::Regex;
use rusqlite::{params, OptionalExtension, Row};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::collections::{HashMap, HashSet};
use std::fs;
use std::io::{Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock};

const FP_CHUNK: u64 = 256 * 1024;
const MAX_CHUNK: usize = 16 << 20;
const MAX_FILE: i64 = 64 << 30;
const INCOMING: &str = ".incoming";
/// Never filled up by imports.
const RESERVE: u64 = 5_000_000_000;
/// Uploads nobody has continued for this long are given up.
const STALE: f64 = 48.0 * 3600.0;

#[derive(Default)]
pub struct Imports {
    /// one writer per file
    files: Mutex<HashMap<(String, String), Arc<Mutex<()>>>>,
    /// file times to restore, by (import, file)
    mtimes: Mutex<HashMap<(String, String), f64>>,
}

/// sha256 over size and the first and last 256 KiB, 32 hex digits. The clients compute the
/// same. Reads half a megabyte, so a whole card takes seconds.
pub fn fingerprint(p: &Path) -> std::io::Result<String> {
    let mut f = fs::File::open(p)?;
    let size = f.metadata()?.len();
    let mut h = Sha256::new();
    h.update(b"p3kfp1");
    h.update(size.to_le_bytes());
    let mut buf = Vec::new();
    if size <= 2 * FP_CHUNK {
        f.read_to_end(&mut buf)?;
    } else {
        buf.resize(2 * FP_CHUNK as usize, 0);
        let (a, b) = buf.split_at_mut(FP_CHUNK as usize);
        f.read_exact(a)?;
        f.seek(SeekFrom::Start(size - FP_CHUNK))?;
        f.read_exact(b)?;
    }
    h.update(&buf);
    Ok(h.finalize().iter().take(16).map(|b| format!("{b:02x}")).collect())
}

fn sha256_file(p: &Path) -> std::io::Result<String> {
    let mut h = Sha256::new();
    std::io::copy(&mut fs::File::open(p)?, &mut h)?;
    Ok(h.finalize().iter().map(|b| format!("{b:02x}")).collect())
}

/// {fingerprint: photo id} of what the library has. Rows without a fingerprint yet get one
/// here when their size fits, so the answer is exact at any time.
pub fn matches(app: &App, items: &[(String, i64)]) -> Res<HashMap<String, String>> {
    let c = app.db.conn()?;
    let mut by_fp = c.prepare("SELECT id FROM photos WHERE content_hash=? AND missing_since IS NULL AND deleted_at IS NULL LIMIT 1")?;
    let mut by_size = c.prepare("SELECT id, path FROM photos WHERE size=? AND content_hash IS NULL AND missing_since IS NULL AND deleted_at IS NULL LIMIT 200")?;
    let mut out = HashMap::new();
    for (fp, size) in items {
        for (id, path) in by_size.query_map([size], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)))?.collect::<Result<Vec<_>, _>>()? {
            if let Ok(f) = fingerprint(Path::new(&path)) {
                c.execute("UPDATE photos SET content_hash=? WHERE id=?", params![f, id])?;
            }
        }
        if let Some(id) = by_fp.query_row([fp], |r| r.get::<_, String>(0)).optional()? {
            out.insert(fp.clone(), id);
        }
    }
    Ok(out)
}

// ------------------------------------------------------------------ folders and space

fn clean_label(s: &str) -> String {
    static BAD: OnceLock<Regex> = OnceLock::new();
    let s = BAD.get_or_init(|| Regex::new(r#"[\x00-\x1f/\\:*?"<>|]+"#).expect("valid pattern")).replace_all(s, " ");
    s.split_whitespace().collect::<Vec<_>>().join(" ").trim_matches(|c| c == '.' || c == ' ').chars().take(80).collect()
}

fn day(dt: &str) -> Option<String> {
    let d: String = dt.trim().get(..10)?.replace(':', "-");
    chrono::NaiveDate::parse_from_str(&d, "%Y-%m-%d").ok().map(|_| d)
}

fn space(p: &Path) -> u64 {
    disk(p).1
}

/// (total, free) bytes of the disk holding `p`.
pub fn disk(p: &Path) -> (u64, u64) {
    use std::os::unix::ffi::OsStrExt;
    let Ok(c) = std::ffi::CString::new(p.as_os_str().as_bytes()) else { return (0, 0) };
    let mut s = std::mem::MaybeUninit::<libc::statvfs>::zeroed();
    // SAFETY: valid path and out-pointer; zeroed is a valid statvfs.
    unsafe {
        if libc::statvfs(c.as_ptr(), s.as_mut_ptr()) != 0 {
            return (0, 0);
        }
        let s = s.assume_init();
        (s.f_blocks as u64 * s.f_frsize as u64, s.f_bavail as u64 * s.f_frsize as u64)
    }
}

/// An existing folder inside the library, relative to it.
fn existing_folder(root: &Path, rel: &str) -> Res<String> {
    let p = root.join(rel.trim_matches('/')).canonicalize().ok().filter(|p| p.is_dir());
    match p.as_deref().and_then(|p| p.strip_prefix(root).ok()) {
        Some(r) if !r.as_os_str().is_empty() && !media::is_junk(r) => Ok(r.to_string_lossy().to_string()),
        _ => bad(400, "no such folder in the library"),
    }
}

// ------------------------------------------------------------------ sessions

pub struct Item {
    pub name: String,
    pub size: i64,
    pub fp: String,
    pub capture_dt: Option<String>,
    pub mtime: Option<f64>,
    /// path on the card
    pub src: Option<String>,
}

#[derive(Default)]
pub struct Target {
    pub label: String,
    pub folder: Option<String>,
    pub album_id: Option<i64>,
    pub new_album: Option<String>,
    pub resume: Option<String>,
}

impl Target {
    pub fn from_json(b: &Value) -> Target {
        let t = |k: &str| b[k].as_str().map(str::trim).filter(|s| !s.is_empty()).map(str::to_string);
        Target { label: t("label").unwrap_or_default(), folder: t("folder"), album_id: b["album_id"].as_i64(), new_album: t("new_album"), resume: t("resume") }
    }
}

fn items(b: &Value) -> Res<Vec<Item>> {
    let mut out = Vec::new();
    for f in b["files"].as_array().into_iter().flatten() {
        let name = f["name"].as_str().unwrap_or("").rsplit('/').next().unwrap_or("").to_string();
        if name.is_empty() || name.starts_with('.') || media::kind(Path::new(&name)).is_none() {
            continue;
        }
        let (size, fp) = (f["size"].as_i64().unwrap_or(0), f["fp"].as_str().unwrap_or(""));
        if !(1..=MAX_FILE).contains(&size) || fp.len() != 32 || !fp.bytes().all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase()) {
            return bad(400, format!("bad entry: {name}"));
        }
        out.push(Item { name, size, fp: fp.into(), capture_dt: f["capture_dt"].as_str().map(|s| s.chars().take(19).collect()), mtime: f["mtime"].as_f64().filter(|m| *m > 0.0), src: None });
    }
    Ok(out)
}

/// Starts an import, or continues `resume` when it still waits for one of these files.
pub fn create(app: &App, manifest: &[Item], to: &Target, source: &str, card: Option<&str>) -> Res<Value> {
    if manifest.is_empty() {
        return bad(400, "no photos in this import");
    }
    let root = app.root()?;
    fs::create_dir_all(&root)?;
    let have = matches(app, &manifest.iter().map(|f| (f.fp.clone(), f.size)).collect::<Vec<_>>())?;
    let fid = |f: &Item| f.fp[..16].to_string();
    let mut c = app.db.conn()?;
    let tx = c.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
    let mut old: HashMap<String, (String, i64)> = HashMap::new();
    let open: Option<String> = match &to.resume {
        Some(r) => tx.query_row("SELECT id FROM imports WHERE id=? AND state='open'", [r], |r| r.get(0)).optional()?,
        None => None,
    };
    if let Some(id) = &open {
        old = tx.prepare("SELECT fid, status, received FROM import_files WHERE import_id=?")?.query_map([id], |r| Ok((r.get(0)?, (r.get(1)?, r.get(2)?))))?.collect::<Result<_, _>>()?;
    }
    let resumed = open.filter(|_| manifest.iter().any(|f| old.get(&fid(f)).is_some_and(|o| o.0 == "pending")));
    if resumed.is_none() {
        old.clear();
    }
    let sid = resumed.clone().unwrap_or_else(|| crate::recipe::sha_hex(format!("{}{}", manifest[0].fp, now()).as_bytes())[..12].to_string());

    let mut seen = HashSet::new();
    let (mut rows, mut need) = (Vec::new(), 0);
    for f in manifest {
        if !seen.insert(fid(f)) {
            continue;
        }
        match old.get(&fid(f)) {
            Some((st, got)) => need += if st == "pending" { f.size - got } else { 0 },
            None => {
                let dup = have.get(&f.fp);
                need += if dup.is_none() { f.size } else { 0 };
                rows.push((f, dup));
            }
        }
    }
    let free = space(&root);
    if need > 0 && need as u64 + RESERVE > free {
        return Err(Error::new(507, format!("not enough space: needs {:.1} GB, {:.1} GB free (keeping {} GB spare)", need as f64 / 1e9, free as f64 / 1e9, RESERVE / 1_000_000_000)).with(json!({"need": need, "free": free})));
    }
    let t = now();
    let mut made = None;
    if resumed.is_none() {
        let folder = match &to.folder {
            Some(f) => existing_folder(&root, f)?,
            None => {
                let date = manifest.iter().filter_map(|f| day(f.capture_dt.as_deref()?)).min().unwrap_or_else(|| chrono::Local::now().format("%Y-%m-%d").to_string());
                let name = format!("{date} {}", clean_label(&to.label)).trim().to_string();
                let taken = |n: &str| -> rusqlite::Result<bool> { Ok(root.join(n).exists() || tx.prepare("SELECT 1 FROM imports WHERE state='open' AND folder=?")?.exists([n])?) };
                let (mut cand, mut n) = (name.clone(), 1);
                while taken(&cand)? {
                    n += 1;
                    cand = format!("{name} ({n})");
                }
                cand
            }
        };
        let album = match (&to.new_album, to.album_id) {
            (Some(n), _) => {
                if tx.execute("INSERT OR IGNORE INTO photo_albums(name, created_at) VALUES(?, ?)", params![n, t])? > 0 {
                    made = Some((tx.last_insert_rowid(), n.clone()));
                }
                Some(tx.query_row("SELECT id FROM photo_albums WHERE name=?", [n], |r| r.get(0))?)
            }
            (None, Some(a)) if !tx.prepare("SELECT 1 FROM photo_albums WHERE id=?")?.exists([a])? => return bad(404, "album not found"),
            (None, a) => a,
        };
        tx.execute(
            "INSERT INTO imports(id, source, label, folder, state, card_label, album_id, created_at, updated_at) VALUES(?1,?2,?3,?4,'open',?5,?6,?7,?7)",
            params![sid, source, clean_label(&to.label), folder, card, album, t],
        )?;
    }
    for (f, dup) in rows {
        tx.execute(
            "INSERT INTO import_files(import_id, fid, name, size, fp, capture_dt, src, status, photo_id, updated_at) VALUES(?,?,?,?,?,?,?,?,?,?)",
            params![sid, fid(f), f.name, f.size, f.fp, f.capture_dt, f.src, if dup.is_some() { "duplicate" } else { "pending" }, dup, t],
        )?;
    }
    tx.execute("UPDATE imports SET updated_at=? WHERE id=?", params![t, sid])?;
    tx.commit()?;
    drop(c);
    if let Some((id, n)) = made {
        crate::events::record(app, "album", Some(id), json!({"name": n}), None)?;
    }
    let mut mt = app.imports.mtimes.lock().unwrap();
    mt.extend(manifest.iter().filter_map(|f| Some(((sid.clone(), fid(f)), f.mtime?))));
    drop(mt);
    finish_if_done(app, &sid)?;
    view(app, &sid)
}

fn file_view(r: &Row) -> rusqlite::Result<Value> {
    let t = |k: &str| r.get::<_, Option<String>>(k);
    Ok(json!({"fid": t("fid")?, "name": t("name")?, "size": r.get::<_, i64>("size")?, "fp": t("fp")?, "capture_dt": t("capture_dt")?, "src": t("src")?,
              "status": t("status")?, "received": r.get::<_, i64>("received")?, "photo_id": t("photo_id")?, "error": t("error")?}))
}

pub fn view(app: &App, sid: &str) -> Res<Value> {
    let c = app.db.conn()?;
    let v = c
        .query_row("SELECT i.*, a.name AS album_name FROM imports i LEFT JOIN photo_albums a ON a.id=i.album_id WHERE i.id=?", [sid], |r| {
            let mut o = json!({"album_id": r.get::<_, Option<i64>>("album_id")?, "created_at": r.get::<_, f64>("created_at")?, "updated_at": r.get::<_, f64>("updated_at")?});
            for k in ["id", "source", "label", "folder", "state", "card_label", "album_name", "error"] {
                o[k] = json!(r.get::<_, Option<String>>(k)?);
            }
            Ok(o)
        })
        .optional()?;
    let Some(mut o) = v else { return bad(404, "import not found") };
    let files = c.prepare("SELECT * FROM import_files WHERE import_id=? ORDER BY name")?.query_map([sid], file_view)?.collect::<Result<Vec<_>, _>>()?;
    let (mut counts, mut total, mut got) = (json!({}), 0, 0);
    for f in &files {
        let st = f["status"].as_str().unwrap_or("");
        counts[st] = json!(counts[st].as_i64().unwrap_or(0) + 1);
        let size = f["size"].as_i64().unwrap_or(0);
        if st == "pending" || st == "done" {
            total += size;
            got += if st == "done" { size } else { f["received"].as_i64().unwrap_or(0) };
        }
    }
    o["counts"] = counts;
    o["total_bytes"] = json!(total);
    o["received_bytes"] = json!(got);
    o["files"] = json!(files);
    Ok(o)
}

struct Pending {
    name: String,
    size: i64,
    fp: String,
    folder: String,
    album: Option<i64>,
}

/// The file when it still waits, None when it is settled already.
fn pending(app: &App, sid: &str, fid: &str) -> Res<Option<Pending>> {
    let r = app
        .db
        .conn()?
        .query_row(
            "SELECT f.name, f.size, f.fp, i.folder, i.album_id, f.status, i.state FROM import_files f JOIN imports i ON i.id=f.import_id WHERE i.id=? AND f.fid=?",
            [sid, fid],
            |r| Ok((Pending { name: r.get(0)?, size: r.get(1)?, fp: r.get(2)?, folder: r.get(3)?, album: r.get(4)? }, r.get::<_, String>(5)?, r.get::<_, String>(6)?)),
        )
        .optional()?;
    match r {
        None => bad(404, "file not in this import"),
        Some((_, st, _)) if st != "pending" => Ok(None),
        Some((_, _, st)) if st != "open" => bad(409, "import is closed"),
        Some((p, ..)) => Ok(Some(p)),
    }
}

fn set(app: &App, sid: &str, fid: &str, status: &str, received: i64, photo: Option<&str>, error: Option<&str>) -> Res<()> {
    let c = app.db.conn()?;
    c.execute("UPDATE import_files SET status=?, received=?, photo_id=?, error=?, updated_at=? WHERE import_id=? AND fid=?", params![status, received, photo, error, now(), sid, fid])?;
    c.execute("UPDATE imports SET updated_at=? WHERE id=?", params![now(), sid])?;
    Ok(())
}

fn incoming(app: &App, sid: &str) -> Res<PathBuf> {
    Ok(app.root()?.join(INCOMING).join(sid))
}

/// One chunk of an upload; `offset` must be what has arrived (409 says how much that is). The
/// last one finishes the file.
fn chunk(app: &App, sid: &str, fid: &str, offset: u64, data: &[u8]) -> Res<()> {
    let lock = app.imports.files.lock().unwrap().entry((sid.into(), fid.into())).or_default().clone();
    let _one = lock.lock().unwrap();
    let Some(f) = pending(app, sid, fid)? else { return Ok(()) };
    let dir = incoming(app, sid)?;
    fs::create_dir_all(&dir)?;
    let part = dir.join(format!("{fid}.part"));
    let have = part.metadata().map_or(0, |m| m.len());
    if offset != have {
        set(app, sid, fid, "pending", have as i64, None, None)?;
        return Err(Error::new(409, "offset mismatch").with(json!({"received": have})));
    }
    let got = have + data.len() as u64;
    if got > f.size as u64 {
        return bad(400, "more bytes than announced");
    }
    if space(&dir) < data.len() as u64 + (1 << 30) {
        return bad(507, "disk full");
    }
    let mut w = fs::File::options().create(true).append(true).open(&part)?;
    w.write_all(data)?;
    w.sync_data()?;
    set(app, sid, fid, "pending", got as i64, None, None)?;
    if got == f.size as u64 {
        finish(app, sid, fid, &f, &part)?;
    }
    Ok(())
}

/// Checks a complete file and moves it into the library.
fn finish(app: &App, sid: &str, fid: &str, f: &Pending, part: &Path) -> Res<()> {
    let r = settle(app, sid, fid, f, part);
    if let Err(e) = &r {
        set(app, sid, fid, "failed", f.size, None, Some(&e.detail.as_str().map_or_else(|| e.detail.to_string(), str::to_string)))?;
    }
    finish_if_done(app, sid)
}

fn settle(app: &App, sid: &str, fid: &str, f: &Pending, part: &Path) -> Res<()> {
    if part.metadata()?.len() != f.size as u64 || fingerprint(part)? != f.fp {
        fs::remove_file(part)?;
        return set(app, sid, fid, "pending", 0, None, Some("checksum mismatch, sending again"));
    }
    if media::is_raw(Path::new(&f.name)) && raw::info(part).is_none_or(|i| i.width == 0) {
        fs::remove_file(part)?;
        return bad(422, "not a readable RAW file");
    }
    if let Some(id) = matches(app, &[(f.fp.clone(), f.size)])?.get(&f.fp) {
        fs::remove_file(part)?;
        return set(app, sid, fid, "duplicate", f.size, Some(id), None);
    }
    let dir = app.root()?.join(&f.folder);
    fs::create_dir_all(&dir)?;
    if let Some(t) = app.imports.mtimes.lock().unwrap().remove(&(sid.into(), fid.into())) {
        let _ = fs::File::options().append(true).open(part).and_then(|h| h.set_modified(std::time::UNIX_EPOCH + std::time::Duration::from_secs_f64(t)));
    }
    let name = Path::new(&f.name);
    let (stem, ext) = (name.file_stem().unwrap_or_default().to_string_lossy(), media_ext(name));
    let mut n = 1;
    // Another photo of the same name (camera counters wrap): DSC1_2.ARW. A hard link can't
    // replace a file that appears meanwhile, as a rename would.
    let dest = loop {
        let d = dir.join(if n == 1 { f.name.clone() } else { format!("{stem}_{n}{ext}") });
        match fs::hard_link(part, &d) {
            Ok(()) => {
                fs::remove_file(part)?;
                break d;
            }
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {}
            // exFAT and friends have no hard links
            Err(_) if !d.exists() => {
                fs::rename(part, &d)?;
                break d;
            }
            Err(_) => {}
        }
        if fingerprint(&d).is_ok_and(|x| x == f.fp) {
            fs::remove_file(part)?;
            let id = app.add_file(&d, Some(&f.fp))?;
            return set(app, sid, fid, "duplicate", f.size, Some(&id), None);
        }
        n += 1;
    };
    let id = app.add_file(&dest, Some(&f.fp))?;
    app.thumbs.soon(&id);
    if let Some(a) = f.album {
        albums::add(app, a, std::slice::from_ref(&id), None)?;
    }
    set(app, sid, fid, "done", f.size, Some(&id), None)
}

fn media_ext(p: &Path) -> String {
    p.extension().map_or(String::new(), |e| format!(".{}", e.to_string_lossy()))
}

fn finish_if_done(app: &App, sid: &str) -> Res<()> {
    let n = app.db.conn()?.execute(
        "UPDATE imports SET state='done', updated_at=? WHERE id=? AND state='open' AND NOT EXISTS (SELECT 1 FROM import_files WHERE import_id=imports.id AND status='pending')",
        params![now(), sid],
    )?;
    if n > 0 {
        clean_up(app, sid)?;
    }
    Ok(())
}

fn clean_up(app: &App, sid: &str) -> Res<()> {
    app.imports.files.lock().unwrap().retain(|k, _| k.0 != sid);
    app.imports.mtimes.lock().unwrap().retain(|k, _| k.0 != sid);
    // Only our own part files live there.
    let _ = fs::remove_dir_all(incoming(app, sid)?);
    let _ = fs::remove_dir(app.root()?.join(INCOMING));
    app.events.send("import", json!({"id": sid}));
    Ok(())
}

/// Ends an import: what hasn't arrived is skipped.
pub fn close(app: &App, sid: &str, state: &str) -> Res<Value> {
    {
        let c = app.db.conn()?;
        c.execute("UPDATE import_files SET status='skipped', updated_at=? WHERE import_id=? AND status='pending'", params![now(), sid])?;
        c.execute("UPDATE imports SET state=?, updated_at=? WHERE id=? AND state='open'", params![state, now(), sid])?;
    }
    clean_up(app, sid)?;
    view(app, sid)
}

/// Copies a card import's waiting files. Runs on its own thread; progress is in the rows.
pub fn copy_from_card(app: &App, sid: &str, mount: &Path) -> Res<()> {
    let rows: Vec<(String, String)> = app.db.conn()?.prepare("SELECT fid, src FROM import_files WHERE import_id=? AND status='pending' ORDER BY src")?.query_map([sid], |r| Ok((r.get(0)?, r.get(1)?)))?.collect::<Result<_, _>>()?;
    let dir = incoming(app, sid)?;
    for (fid, src) in rows {
        // Closed meanwhile: stop.
        let Ok(Some(f)) = pending(app, sid, &fid) else { break };
        let part = dir.join(format!("{fid}.part"));
        let copy = || -> Res<bool> {
            fs::create_dir_all(&dir)?;
            if space(&dir) < f.size as u64 + (1 << 30) {
                return bad(507, "disk full");
            }
            let mut from = fs::File::open(mount.join(&src))?;
            let mut to = fs::File::create(&part)?;
            let (mut buf, mut got, mut told) = (vec![0u8; 4 << 20], 0i64, std::time::Instant::now());
            loop {
                let n = from.read(&mut buf)?;
                if n == 0 {
                    break;
                }
                to.write_all(&buf[..n])?;
                got += n as i64;
                if told.elapsed().as_millis() > 500 {
                    if pending(app, sid, &fid).map_or(true, |p| p.is_none()) {
                        return Ok(false);
                    }
                    set(app, sid, &fid, "pending", got, None, None)?;
                    told = std::time::Instant::now();
                }
            }
            to.sync_data()?;
            if let Ok(m) = from.metadata() {
                app.imports.mtimes.lock().unwrap().insert((sid.into(), fid.clone()), crate::catalog::mtime(&m));
            }
            // A bad read off the card: once more, then it counts as failed.
            Ok(true)
        };
        match copy() {
            Ok(true) => finish(app, sid, &fid, &f, &part)?,
            Ok(false) => break,
            Err(e) => set(app, sid, &fid, "failed", 0, None, Some(&e.to_string()))?,
        }
        if pending(app, sid, &fid).is_ok_and(|p| p.is_some()) {
            set(app, sid, &fid, "failed", 0, None, Some("the copy differs from the card"))?;
        }
    }
    finish_if_done(app, sid)
}

/// Is this file safely in the library: same fingerprint, size and full checksum, and not on the
/// card itself (someone may have added the card as a folder)? The rule for every deletion.
fn safe(app: &App, id: Option<&String>, size: u64, card: Option<&Path>, sha: impl FnOnce() -> std::io::Result<String>) -> bool {
    let Some(p) = id.and_then(|i| app.photo(i).ok()).and_then(|p| p.path.canonicalize().ok()) else { return false };
    if card.is_some_and(|c| c.canonicalize().map_or(true, |c| p.starts_with(c))) {
        return false;
    }
    p.metadata().is_ok_and(|m| m.is_file() && m.len() == size) && sha256_file(&p).is_ok_and(|a| sha().is_ok_and(|b| a == b.to_lowercase()))
}

/// Deletes from the card what is safely in the library.
pub fn clear_card(app: &App, mount: &Path, items: &[(String, String, i64)], job: &crate::jobs::Job) -> Res<()> {
    let have = matches(app, &items.iter().map(|i| (i.1.clone(), i.2)).collect::<Vec<_>>())?;
    for (rel, fp, _) in items {
        let src = mount.join(rel);
        let what = match src.metadata() {
            Ok(m) if safe(app, have.get(fp), m.len(), Some(mount), || sha256_file(&src)) => fs::remove_file(&src).map_or("errored", |_| "deleted"),
            Ok(_) => "kept",
            Err(_) => "errored",
        };
        job.add(what, 1);
        job.add("done", 1);
    }
    Ok(())
}

// ------------------------------------------------------------------ in the background

/// Imports left behind by an earlier run. Before any new one can start.
pub fn close_old(app: &App) -> Res<()> {
    let stale: Vec<(String, bool)> = app.db.conn()?.prepare("SELECT id, source='card' FROM imports WHERE state='open' AND (source='card' OR updated_at < ?)")?.query_map([now() - STALE], |r| Ok((r.get(0)?, r.get(1)?)))?.collect::<Result<_, _>>()?;
    for (id, card) in stale {
        // A card copy doesn't outlive the engine.
        close(app, &id, if card { "closed" } else { "abandoned" })?;
    }
    Ok(())
}

/// Fingerprints for photos without one.
pub fn fingerprint_all(app: &App) -> Res<()> {
    loop {
        let v: Vec<(String, String)> = app.db.conn()?.prepare("SELECT id, path FROM photos WHERE content_hash IS NULL AND missing_since IS NULL AND deleted_at IS NULL LIMIT 50")?.query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?.collect::<Result<_, _>>()?;
        if v.is_empty() {
            return Ok(());
        }
        for (id, p) in v {
            let f = fingerprint(Path::new(&p)).unwrap_or_else(|_| "unreadable".into());
            app.db.conn()?.execute("UPDATE photos SET content_hash=? WHERE id=?", params![f, id])?;
            std::thread::sleep(std::time::Duration::from_millis(2));
        }
    }
}

// ------------------------------------------------------------------ routes

fn room(app: &App) -> Res<Value> {
    Ok(json!({"free_bytes": space(&app.root()?), "reserve_bytes": RESERVE}))
}

pub fn r_list(app: &Arc<App>, _: Rq) -> Res<Response> {
    let mut o = room(app)?;
    let c = app.db.conn()?;
    let count = ["done", "duplicate", "failed", "pending"].map(|s| format!("(SELECT COUNT(*) FROM import_files f WHERE f.import_id=i.id AND f.status='{s}') AS n_{s}")).join(", ");
    o["items"] = c
        .prepare(&format!("SELECT i.*, {count} FROM imports i ORDER BY created_at DESC LIMIT 30"))?
        .query_map([], |r| {
            let mut o = json!({"album_id": r.get::<_, Option<i64>>("album_id")?, "created_at": r.get::<_, f64>("created_at")?, "updated_at": r.get::<_, f64>("updated_at")?});
            for k in ["id", "source", "label", "folder", "state", "card_label", "error"] {
                o[k] = json!(r.get::<_, Option<String>>(k)?);
            }
            for (k, col) in [("n_done", "n_done"), ("n_dup", "n_duplicate"), ("n_failed", "n_failed"), ("n_pending", "n_pending")] {
                o[k] = json!(r.get::<_, i64>(col)?);
            }
            Ok(o)
        })?
        .collect::<Result<Vec<_>, _>>()?
        .into();
    ok(o)
}

pub fn r_check(app: &Arc<App>, rq: Rq) -> Res<Response> {
    let b = rq.json()?;
    let v: Vec<(String, i64)> = b["files"].as_array().into_iter().flatten().filter_map(|f| Some((f["fp"].as_str()?.to_string(), f["size"].as_i64()?))).collect();
    let mut o = room(app)?;
    o["in_library"] = json!(matches(app, &v)?);
    ok(o)
}

/// Which files of a client's own card are safely in the library, so it may delete them.
pub fn r_verify(app: &Arc<App>, rq: Rq) -> Res<Response> {
    let b = rq.json()?;
    let v: Vec<(String, i64, String)> = b["items"].as_array().into_iter().flatten().take(5000).filter_map(|f| Some((f["fp"].as_str()?.to_string(), f["size"].as_i64()?, f["sha256"].as_str()?.to_string()))).collect();
    let have = matches(app, &v.iter().map(|i| (i.0.clone(), i.1)).collect::<Vec<_>>())?;
    let out: Vec<Value> = v
        .into_iter()
        .map(|(fp, size, sha)| {
            let id = have.get(&fp);
            let good = sha.len() == 64 && safe(app, id, size as u64, None, || Ok(sha));
            json!({"fp": fp, "verified": good, "photo_id": id.filter(|_| good)})
        })
        .collect();
    ok(json!({"items": out}))
}

pub fn r_create(app: &Arc<App>, rq: Rq) -> Res<Response> {
    let b = rq.json()?;
    ok(create(app, &items(&b)?, &Target::from_json(&b), "upload", None)?)
}
pub fn r_view(app: &Arc<App>, rq: Rq) -> Res<Response> {
    ok(view(app, rq.p("id"))?)
}
pub fn r_close(app: &Arc<App>, rq: Rq) -> Res<Response> {
    view(app, rq.p("id"))?;
    ok(close(app, rq.p("id"), "closed")?)
}
pub fn r_chunk(app: &Arc<App>, rq: Rq) -> Res<Response> {
    if rq.body.len() > MAX_CHUNK {
        return bad(413, "chunk too large");
    }
    let (sid, fid) = (rq.p("id"), rq.p("fid"));
    chunk(app, sid, fid, rq.q_int("offset", 0, i64::MAX)?.unwrap_or(0) as u64, &rq.body)?;
    ok(app.db.conn()?.query_row("SELECT * FROM import_files WHERE import_id=? AND fid=?", [sid, fid], file_view)?)
}
pub fn r_retry(app: &Arc<App>, rq: Rq) -> Res<Response> {
    let (sid, fid) = (rq.p("id"), rq.p("fid"));
    let src: Option<Option<String>> = app.db.conn()?.query_row("SELECT src FROM import_files WHERE import_id=? AND fid=? AND status='failed'", [sid, fid], |r| r.get(0)).optional()?;
    let Some(src) = src else { return ok(view(app, sid)?) };
    let card = match src {
        Some(_) => {
            let label: Option<String> = app.db.conn()?.query_row("SELECT card_label FROM imports WHERE id=?", [sid], |r| r.get(0))?;
            match app.cards.by_label(label.as_deref().unwrap_or("")) {
                Some(m) => Some(m),
                None => return bad(409, "put the card back in first"),
            }
        }
        None => None,
    };
    {
        let c = app.db.conn()?;
        c.execute("UPDATE import_files SET status='pending', received=0, error=NULL, updated_at=? WHERE import_id=? AND fid=?", params![now(), sid, fid])?;
        c.execute("UPDATE imports SET state='open', updated_at=? WHERE id=?", params![now(), sid])?;
    }
    let _ = fs::remove_file(incoming(app, sid)?.join(format!("{fid}.part")));
    if let Some(m) = card {
        start_copy(app, sid, m);
    }
    ok(view(app, sid)?)
}

pub fn start_copy(app: &Arc<App>, sid: &str, mount: PathBuf) {
    let (app, sid) = (app.clone(), sid.to_string());
    std::thread::spawn(move || {
        if let Err(e) = copy_from_card(&app, &sid, &mount) {
            eprintln!("engine: card import: {e}");
            let _ = close(&app, &sid, "error");
        }
    });
}

/// Files a client copied into the library folders itself, listed as one finished import.
pub fn r_local(app: &Arc<App>, rq: Rq) -> Res<Response> {
    let b = rq.json()?;
    let mut paths: Vec<PathBuf> = b["paths"].as_array().into_iter().flatten().take(20000).filter_map(|p| Path::new(p.as_str()?).canonicalize().ok()).collect();
    paths.sort();
    paths.dedup();
    let mut c = app.db.conn()?;
    let tx = c.transaction()?;
    let sid = crate::recipe::sha_hex(format!("local{}", now()).as_bytes())[..12].to_string();
    let label = clean_label(b["label"].as_str().unwrap_or(""));
    let parents: HashSet<&Path> = paths.iter().filter_map(|p| p.parent()).collect();
    let root = app.root()?;
    let folder = match parents.iter().next() {
        Some(p) if parents.len() == 1 => p.strip_prefix(&root).map_or(String::new(), |r| r.to_string_lossy().to_string()),
        _ => String::new(),
    };
    tx.execute("INSERT INTO imports(id, source, label, folder, state, created_at, updated_at) VALUES(?1, 'local', ?2, ?3, 'done', ?4, ?4)", params![sid, label, folder, now()])?;
    let mut n = 0;
    for p in &paths {
        n += tx.execute(
            "INSERT INTO import_files(import_id, fid, name, size, fp, capture_dt, status, received, photo_id, updated_at) SELECT ?, printf('%05d', ?), filename, size, COALESCE(content_hash,''), capture_dt, 'done', size, id, ? FROM photos WHERE path=? AND deleted_at IS NULL",
            params![sid, n as i64, now(), p.to_string_lossy()],
        )?;
    }
    if n == 0 {
        return ok(json!({"id": null, "files": 0})); // rolled back
    }
    tx.commit()?;
    ok(json!({"id": sid, "files": n}))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn names() {
        assert_eq!(clean_label(" ../a:b  c. "), "a b c");
        assert_eq!(day("2026:08:29 12:46:23").as_deref(), Some("2026-08-29"));
        assert_eq!(day("0000:00:00 00:00:00"), None);
    }
}
