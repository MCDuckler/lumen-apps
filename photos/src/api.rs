//! Talking to Photoshopper3000 (the library engine) over loopback HTTP.
//!
//! Every call blocks: run them on the background executor or a thread, never on the UI
//! thread. P3K_URL picks another server (tests run a scratch one), P3K_PORT another port of this
//! computer; default http://127.0.0.1:8765.

use crate::library::Item;
use serde::Deserialize;
use serde_json::{json, Value};
use std::io::{BufRead, BufReader};
use std::sync::OnceLock;
use std::time::Duration;

pub fn base() -> &'static str {
    static B: OnceLock<String> = OnceLock::new();
    B.get_or_init(|| std::env::var("P3K_URL").unwrap_or_else(|_| format!("http://127.0.0.1:{}", std::env::var("P3K_PORT").as_deref().unwrap_or("8765"))).trim_end_matches('/').to_string())
}

/// This app's id in the change log (`origin`): its own writes come back marked.
pub fn client_id() -> &'static str {
    static C: OnceLock<String> = OnceLock::new();
    C.get_or_init(|| format!("lumen-photos-{}", std::process::id()))
}

fn agent() -> &'static ureq::Agent {
    static A: OnceLock<ureq::Agent> = OnceLock::new();
    A.get_or_init(|| {
        ureq::Agent::config_builder()
            .timeout_global(Some(Duration::from_secs(60)))
            .http_status_as_error(false)
            .build()
            .into()
    })
}

#[derive(Debug)]
pub enum ApiError {
    Offline(String),
    Status(u16, String),
    Bad(String),
}

impl std::fmt::Display for ApiError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            ApiError::Offline(e) => write!(f, "The library is not running ({e})"),
            ApiError::Status(c, m) => write!(f, "The library said {c}: {m}"),
            ApiError::Bad(e) => write!(f, "Unexpected answer from the library: {e}"),
        }
    }
}

type Result<T> = std::result::Result<T, ApiError>;

fn check(mut r: ureq::http::Response<ureq::Body>) -> Result<ureq::http::Response<ureq::Body>> {
    let code = r.status().as_u16();
    if code >= 400 {
        let body = r.body_mut().read_to_string().unwrap_or_default();
        // FastAPI errors: {"detail": "..."}; show the sentence, not the JSON.
        let text = serde_json::from_str::<Value>(&body).ok().and_then(|v| v["detail"].as_str().map(str::to_string)).unwrap_or(body);
        return Err(ApiError::Status(code, text.chars().take(300).collect()));
    }
    Ok(r)
}

fn get_json(path: &str) -> Result<Value> {
    let r = agent()
        .get(format!("{}{path}", base()))
        .header("X-Client-Id", client_id())
        .call()
        .map_err(|e| ApiError::Offline(e.to_string()))?;
    check(r)?.body_mut().with_config().limit(256 << 20).read_json().map_err(|e| ApiError::Bad(e.to_string()))
}

fn post_json(path: &str, body: &Value) -> Result<Value> {
    let r = agent()
        .post(format!("{}{path}", base()))
        .header("X-Client-Id", client_id())
        .send_json(body)
        .map_err(|e| ApiError::Offline(e.to_string()))?;
    check(r)?.body_mut().read_json().map_err(|e| ApiError::Bad(e.to_string()))
}

/// For the sheets that work with the engine's answers as they are.
pub fn get(path: &str) -> Result<Value> {
    get_json(path)
}

/// A GET that may take minutes: a full card is read file by file.
pub fn get_slow(path: &str) -> Result<Value> {
    let r = agent().get(format!("{}{path}", base())).config().timeout_global(Some(Duration::from_secs(660))).build().header("X-Client-Id", client_id()).call().map_err(|e| ApiError::Offline(e.to_string()))?;
    check(r)?.body_mut().with_config().limit(256 << 20).read_json().map_err(|e| ApiError::Bad(e.to_string()))
}

/// POST, PUT or DELETE. Longer than usual: previews of the denoiser may download it first.
pub fn ask(method: &str, path: &str, body: &Value) -> Result<Value> {
    let url = format!("{}{path}", base());
    let long = Some(Duration::from_secs(660));
    let r = match method {
        "DELETE" => agent().delete(url).header("X-Client-Id", client_id()).call(),
        "PATCH" => agent().patch(url).config().timeout_global(long).build().header("X-Client-Id", client_id()).send_json(body),
        "PUT" => agent().put(url).config().timeout_global(long).build().header("X-Client-Id", client_id()).send_json(body),
        _ => agent().post(url).config().timeout_global(long).build().header("X-Client-Id", client_id()).send_json(body),
    };
    check(r.map_err(|e| ApiError::Offline(e.to_string()))?)?.body_mut().read_json().map_err(|e| ApiError::Bad(e.to_string()))
}

pub fn picture(path: &str) -> Result<Vec<u8>> {
    let r = agent().get(format!("{}{path}", base())).header("X-Client-Id", client_id()).call().map_err(|e| ApiError::Offline(e.to_string()))?;
    check(r)?.body_mut().read_to_vec().map_err(|e| ApiError::Bad(e.to_string()))
}

pub fn healthy() -> bool {
    agent()
        .get(format!("{}/api/health", base()))
        .config()
        .timeout_global(Some(Duration::from_millis(1500)))
        .build()
        .call()
        .is_ok_and(|r| r.status().is_success())
}

/// Which library the engine holds (0: it doesn't say).
pub fn library_id() -> i64 {
    get_json("/api/health").ok().and_then(|v| v["library"].as_i64()).unwrap_or(0)
}

/// An engine from before an update still runs: it is asked to leave. True once it has.
fn outdated() -> bool {
    let number = |v: &str| v.split('.').map(|n| n.parse::<u32>().unwrap_or(0)).collect::<Vec<_>>();
    let Ok(v) = get_json("/api/health") else { return false };
    let old = v["engine"] == "photoshopper3000" && v["version"].as_str().is_some_and(|v| number(v) < number(env!("CARGO_PKG_VERSION")));
    if !old || send_json("POST", "/api/quit", &json!({})).is_err() {
        return false;
    }
    // Run by the system, the new one is back in a few seconds and there is none to start.
    let end = std::time::Instant::now() + Duration::from_secs(5);
    let mut left = false;
    while std::time::Instant::now() < end {
        std::thread::sleep(Duration::from_millis(200));
        match healthy() {
            false => left = true,
            true if left => return false,
            true => {}
        }
    }
    left
}

/// Starts the engine that came with the app when none runs yet, and waits until it answers.
/// It outlives the window: galleries and phones keep working. Not for P3K_URL servers.
pub fn ensure_server() -> bool {
    let own = std::env::var_os("P3K_URL").is_none();
    if healthy() && !(own && outdated()) {
        return true;
    }
    if !own {
        return false;
    }
    let engine = std::env::current_exe().ok().map(|p| p.with_file_name("photoshopper-engine")).filter(|p| p.is_file());
    let Some(engine) = engine else {
        // An installation from before the engine was part of the app.
        let launcher = dirs::home_dir().map(|h| h.join(".local/bin/photoshopper")).filter(|p| p.exists());
        return launcher.is_some_and(|l| std::process::Command::new(l).arg("--server").status().is_ok_and(|s| s.success())) || healthy();
    };
    let log = dirs::state_dir().or_else(dirs::cache_dir).map(|d| d.join("photoshopper3000")).and_then(|d| {
        std::fs::create_dir_all(&d).ok()?;
        std::fs::File::create(d.join("engine.log")).ok()
    });
    use std::os::unix::process::CommandExt;
    let out = |f: &Option<std::fs::File>| f.as_ref().and_then(|f| f.try_clone().ok()).map_or_else(std::process::Stdio::null, Into::into);
    // An AppImage's files are gone when its window closes; the engine gets a mount of its own.
    let mut cmd = match std::env::var_os("APPIMAGE").filter(|_| std::env::var_os("APPDIR").is_some_and(|d| engine.starts_with(d))) {
        Some(image) => {
            let mut c = std::process::Command::new(image);
            c.arg("--engine");
            c
        }
        None => std::process::Command::new(&engine),
    };
    let child = cmd.env("P3K_FROM_APP", "1").stdin(std::process::Stdio::null()).stdout(out(&log)).stderr(out(&log)).process_group(0).spawn();
    let Ok(mut child) = child else { return false };
    for _ in 0..150 {
        if healthy() {
            return true;
        }
        // It gave up (the port is taken by something else, no access to its folders …).
        if child.try_wait().is_ok_and(|s| s.is_some()) {
            return healthy();
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    false
}

/// The folder to offer on the first run; None once one was chosen (or the server has no such step).
pub fn first_run() -> Option<std::path::PathBuf> {
    let v = get_json("/api/setup").ok()?;
    (v["needs_setup"] == true).then(|| v["suggested"].as_str().unwrap_or("/").into())
}

/// Makes `folder` the library; the engine starts reading it.
pub fn choose_library(folder: &std::path::Path) -> Result<()> {
    post_json("/api/setup", &json!({"photos_root": folder})).map(drop)
}

#[derive(Deserialize)]
struct Page {
    items: Vec<Item>,
    next_cursor: Option<String>,
}

/// Every item of both libraries, any state, 500 at a time; `progress` gets the running count.
pub fn fetch_all(mut progress: impl FnMut(usize)) -> Result<(Vec<Item>, i64)> {
    let head = head()?;
    let mut out = Vec::new();
    // Recently Deleted is its own query (deleted=only); everything else in one pass.
    for deleted in ["exclude", "only"] {
        let mut cursor: Option<String> = None;
        loop {
            let mut q = format!(
                "/api/photos?kinds=all&hidden=include&pairs=true&include_rejected=true&deleted={deleted}&limit=500"
            );
            if let Some(c) = &cursor {
                q.push_str("&cursor=");
                q.push_str(c);
            }
            let page: Page = serde_json::from_value(get_json(&q)?).map_err(|e| ApiError::Bad(e.to_string()))?;
            out.extend(page.items);
            progress(out.len());
            match page.next_cursor {
                Some(c) => cursor = Some(c),
                None => break,
            }
        }
    }
    Ok((out, head))
}

pub fn head() -> Result<i64> {
    Ok(get_json("/api/changes?since=0&limit=1")?["head"].as_i64().unwrap_or(0))
}

/// Change rows after `since`, all of them (paged), oldest first.
pub fn changes_since(since: i64) -> Result<Vec<Value>> {
    let mut out = Vec::new();
    let mut cur = since;
    loop {
        let v = get_json(&format!("/api/changes?since={cur}&limit=2000"))?;
        let items = v["items"].as_array().cloned().unwrap_or_default();
        if let Some(last) = items.last() {
            cur = last["seq"].as_i64().unwrap_or(cur);
        }
        let more = v["more"].as_bool().unwrap_or(false);
        out.extend(items);
        if !more {
            return Ok(out);
        }
    }
}

pub fn items(ids: &[String]) -> Result<Vec<Item>> {
    let mut out = Vec::new();
    for chunk in ids.chunks(400) {
        let v = get_json(&format!("/api/photos/items?ids={}", chunk.join(",")))?;
        out.extend(serde_json::from_value::<Vec<Item>>(v["items"].clone()).map_err(|e| ApiError::Bad(e.to_string()))?);
    }
    Ok(out)
}

pub fn set_rating(ids: &[String], rating: i32) -> Result<()> {
    post_json("/api/photos/batch", &json!({"photo_ids": ids, "rating": rating})).map(|_| ())
}

pub fn set_flags(ids: &[String], favorite: Option<bool>, hidden: Option<bool>) -> Result<()> {
    post_json("/api/photos/flags", &json!({"photo_ids": ids, "favorite": favorite, "hidden": hidden})).map(|_| ())
}

pub enum TrashResult {
    Done { failed: usize },
    /// Some are in a published gallery: ask, then call again with force.
    Published(Vec<String>),
}

pub fn trash(ids: &[String], force: bool) -> Result<TrashResult> {
    match post_json("/api/photos/trash", &json!({"photo_ids": ids, "force": force})) {
        Ok(v) => Ok(TrashResult::Done { failed: v["failed"].as_object().map_or(0, |m| m.len()) }),
        Err(ApiError::Status(409, body)) => {
            let ids = serde_json::from_str::<Value>(&body)
                .ok()
                .and_then(|v| v["detail"]["photo_ids"].as_array().cloned())
                .unwrap_or_default()
                .into_iter()
                .filter_map(|v| v.as_str().map(str::to_string))
                .collect();
            Ok(TrashResult::Published(ids))
        }
        Err(e) => Err(e),
    }
}

pub fn restore(ids: &[String]) -> Result<usize> {
    Ok(post_json("/api/photos/restore", &json!({"photo_ids": ids}))?["failed"].as_object().map_or(0, |m| m.len()))
}

// ---------------------------------------------------------------- albums

#[derive(Debug, Clone, Deserialize, PartialEq)]
pub struct Album {
    pub id: i64,
    pub name: String,
    #[serde(default)]
    pub count: usize,
    /// Galleries fed by it (>0: adding photos publishes them, deleting it takes the gallery down).
    #[serde(default)]
    pub published: i64,
    /// The album's key photo (best rated, newest).
    #[serde(default)]
    pub cover_id: Option<String>,
    /// The key photo was chosen by hand.
    #[serde(default)]
    pub cover_chosen: bool,
    /// Kept at the top of the Albums page.
    #[serde(default)]
    pub pinned: bool,
    /// "date" or "manual" (a hand-made order, e.g. from its board).
    #[serde(default)]
    pub order_mode: Option<String>,
}

fn send_json(method: &str, path: &str, body: &Value) -> Result<Value> {
    let url = format!("{}{path}", base());
    let r = match method {
        "PATCH" => agent().patch(url).header("X-Client-Id", client_id()).send_json(body),
        "PUT" => agent().put(url).header("X-Client-Id", client_id()).send_json(body),
        "DELETE" => agent().delete(url).header("X-Client-Id", client_id()).force_send_body().send_json(body),
        _ => agent().post(url).header("X-Client-Id", client_id()).send_json(body),
    }
    .map_err(|e| ApiError::Offline(e.to_string()))?;
    check(r)?.body_mut().read_json().map_err(|e| ApiError::Bad(e.to_string()))
}

pub fn albums() -> Result<Vec<Album>> {
    serde_json::from_value(get_json("/api/albums")?["items"].clone()).map_err(|e| ApiError::Bad(e.to_string()))
}

pub fn album_members(id: i64) -> Result<Vec<String>> {
    serde_json::from_value(get_json(&format!("/api/albums/{id}"))?["members"].clone()).map_err(|e| ApiError::Bad(e.to_string()))
}

pub fn create_album(name: &str) -> Result<Album> {
    serde_json::from_value(send_json("POST", "/api/albums", &json!({"name": name}))?).map_err(|e| ApiError::Bad(e.to_string()))
}

pub fn rename_album(id: i64, name: &str) -> Result<()> {
    send_json("PATCH", &format!("/api/albums/{id}"), &json!({"name": name})).map(|_| ())
}

pub fn pin_album(id: i64, on: bool) -> Result<()> {
    send_json("PATCH", &format!("/api/albums/{id}"), &json!({"pinned": on})).map(|_| ())
}

/// None: the best rated photo again.
pub fn set_album_cover(id: i64, photo: Option<&str>) -> Result<()> {
    send_json("PATCH", &format!("/api/albums/{id}"), &json!({"cover_id": photo})).map(|_| ())
}

/// Deletes the album (and takes its galleries offline, server-side). Returns their slugs.
pub fn delete_album(id: i64) -> Result<Vec<String>> {
    let url = format!("{}/api/albums/{id}", base());
    let r = agent().delete(url).header("X-Client-Id", client_id()).call().map_err(|e| ApiError::Offline(e.to_string()))?;
    let v: Value = check(r)?.body_mut().read_json().map_err(|e| ApiError::Bad(e.to_string()))?;
    Ok(v["unpublished"].as_array().into_iter().flatten().filter_map(|s| s.as_str().map(str::to_string)).collect())
}

pub fn album_add(id: i64, ids: &[String]) -> Result<()> {
    send_json("POST", &format!("/api/albums/{id}/members"), &json!({"photo_ids": ids})).map(|_| ())
}

pub fn album_remove(id: i64, ids: &[String]) -> Result<()> {
    send_json("DELETE", &format!("/api/albums/{id}/members"), &json!({"photo_ids": ids})).map(|_| ())
}

/// Groups of exact copies, largest first.
pub fn duplicates() -> Result<Vec<Vec<String>>> {
    let v = get_json("/api/library/duplicates?limit=2000")?;
    Ok(v["groups"]
        .as_array()
        .into_iter()
        .flatten()
        .map(|g| g["photo_ids"].as_array().into_iter().flatten().filter_map(|s| s.as_str().map(str::to_string)).collect())
        .collect())
}

// ---------------------------------------------------------------- edits

/// The saved recipe and its preset link, or None when the photo is unedited.
pub fn get_edit(id: &str) -> Result<Option<(Value, Option<i64>)>> {
    match get_json(&format!("/api/photos/{id}/edit")) {
        Ok(v) => Ok(Some((v["recipe"].clone(), v["preset_id"].as_i64()))),
        Err(ApiError::Status(404, _)) => Ok(None),
        Err(e) => Err(e),
    }
}

/// Saves a recipe (keeping a preset link when given).
pub fn put_edit(id: &str, recipe: &Value, preset: Option<i64>) -> Result<()> {
    let q = preset.map(|p| format!("?preset_id={p}")).unwrap_or_default();
    let r = agent()
        .put(format!("{}/api/photos/{id}/edit{q}", base()))
        .header("X-Client-Id", client_id())
        .send_json(recipe)
        .map_err(|e| ApiError::Offline(e.to_string()))?;
    check(r).map(|_| ())
}

pub fn clear_edit(id: &str) -> Result<()> {
    let r = agent()
        .delete(format!("{}/api/photos/{id}/edit", base()))
        .header("X-Client-Id", client_id())
        .call()
        .map_err(|e| ApiError::Offline(e.to_string()))?;
    match check(r) {
        Ok(_) | Err(ApiError::Status(404, _)) => Ok(()),
        Err(e) => Err(e),
    }
}

/// "Paste adjustments": `fields` of `recipe` laid over each photo's own recipe.
pub fn merge_edit(ids: &[String], recipe: &Value, fields: &[String]) -> Result<()> {
    post_json("/api/edits/batch", &json!({"photo_ids": ids, "mode": "merge", "recipe": recipe, "fields": fields})).map(|_| ())
}

/// Import batches, newest first: (label, created_at, photo ids that landed).
pub fn imports() -> Result<Vec<(String, f64, Vec<String>)>> {
    let v = get_json("/api/import")?;
    let mut out = Vec::new();
    for it in v["items"].as_array().into_iter().flatten() {
        let Some(sid) = it["id"].as_str() else { continue };
        let s = get_json(&format!("/api/import/sessions/{sid}"))?;
        let ids: Vec<String> = s["files"]
            .as_array()
            .into_iter()
            .flatten()
            .filter(|f| f["status"] == "done")
            .filter_map(|f| f["photo_id"].as_str().map(str::to_string))
            .collect();
        if ids.is_empty() {
            continue;
        }
        let label = it["label"].as_str().filter(|l| !l.is_empty()).or(it["folder"].as_str()).unwrap_or("Import").to_string();
        out.push((label, it["created_at"].as_f64().unwrap_or(0.0), ids));
    }
    Ok(out)
}

/// Pictures copied into the library folders by the app itself (drops), already scanned,
/// as one finished import batch, so Recently Imported lists them.
pub fn record_local_import(paths: &[std::path::PathBuf], label: &str) -> Result<()> {
    let paths: Vec<String> = paths.iter().map(|p| p.to_string_lossy().to_string()).collect();
    post_json("/api/import/local", &json!({"paths": paths, "label": label})).map(|_| ())
}

// ---------------------------------------------------------------- caption + keywords

/// `caption`: Some("") clears it, None leaves it.
pub fn set_meta(ids: &[String], caption: Option<&str>, add: &[String], remove: &[String]) -> Result<()> {
    let mut body = json!({"photo_ids": ids, "add_keywords": add, "remove_keywords": remove});
    if let Some(c) = caption {
        body["caption"] = c.into();
    }
    post_json("/api/photos/meta", &body).map(|_| ())
}

/// Every keyword in use with its count, most used first.
pub fn keywords() -> Result<Vec<(String, usize)>> {
    let v = get_json("/api/keywords")?;
    Ok(v["items"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|k| Some((k["keyword"].as_str()?.to_string(), k["count"].as_u64().unwrap_or(0) as usize)))
        .collect())
}

// ---------------------------------------------------------------- export, import, galleries

/// Starts a server-side render of these photos (their edits at `long_edge` / `quality`).
pub fn export_start(ids: &[String], long_edge: Option<u32>, quality: u8) -> Result<String> {
    let v = post_json(
        "/api/batch_render",
        &json!({"photo_ids": ids, "only_edited": false, "zip": false, "long_edge": long_edge, "quality": quality}),
    )?;
    v["id"].as_str().map(str::to_string).ok_or_else(|| ApiError::Bad("no job id".into()))
}

pub fn export_job(job: &str) -> Result<Value> {
    get_json(&format!("/api/batch_render/jobs/{job}"))
}

/// Downloads a rendered file into `to`.
pub fn export_file(job: &str, name: &str, to: &std::path::Path) -> Result<()> {
    download(&format!("/api/batch_render/jobs/{job}/files/{}", urlencode(name)), to)
}

/// A board (or one frame of it) drawn as one picture: format png | jpg | pdf.
pub fn export_board(id: i64, format: &str, frame: Option<&str>, long_edge: u32, theme: &str, to: &std::path::Path) -> Result<()> {
    let frame = frame.map(|f| format!("&frame={}", urlencode(f))).unwrap_or_default();
    download(&format!("/api/boards/{id}/export?format={format}&long_edge={long_edge}&theme={theme}{frame}"), to)
}

/// The edited photo as a JPEG at `long_edge`, into `to`.
pub fn save_preview(id: &str, long_edge: u32, to: &std::path::Path) -> Result<()> {
    download(&format!("/api/photos/{id}/edited_preview?long_edge={long_edge}"), to)
}

pub fn download(path: &str, to: &std::path::Path) -> Result<()> {
    let r = agent()
        .get(format!("{}{path}", base()))
        .header("X-Client-Id", client_id())
        .call()
        .map_err(|e| ApiError::Offline(e.to_string()))?;
    let mut r = check(r)?;
    let tmp = to.with_extension("part");
    let mut f = std::fs::File::create(&tmp).map_err(|e| ApiError::Bad(e.to_string()))?;
    std::io::copy(&mut r.body_mut().as_reader(), &mut f).map_err(|e| ApiError::Bad(e.to_string()))?;
    std::fs::rename(&tmp, to).map_err(|e| ApiError::Bad(e.to_string()))
}

pub fn urlencode(s: &str) -> String {
    s.bytes()
        .map(|b| match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => (b as char).to_string(),
            _ => format!("%{b:02X}"),
        })
        .collect()
}

/// (camera library root, Pictures roots).
pub fn roots() -> Result<(String, Vec<String>)> {
    let v = get_json("/api/library/roots")?;
    let list = v["pictures_roots"].as_array().into_iter().flatten().filter_map(|x| x.as_str().map(str::to_string)).collect();
    Ok((v["camera_root"].as_str().unwrap_or_default().to_string(), list))
}

pub fn scan() -> Result<()> {
    post_json("/api/scan", &json!({})).map(|_| ())
}

/// Hands RAW files to the camera library's importer (an upload session, as the PWA does):
/// it files them by date, skips ones it already has, and verifies each.
/// Returns (imported, already there).
pub fn import_raws(files: &[std::path::PathBuf], label: &str) -> Result<(usize, usize)> {
    use std::io::{Read, Seek, SeekFrom};
    const FP_CHUNK: u64 = 256 * 1024;
    const CHUNK: usize = 8 << 20;
    let bad = |e: std::io::Error| ApiError::Bad(e.to_string());
    let mut list = Vec::new();
    for p in files {
        let size = std::fs::metadata(p).map_err(bad)?.len();
        let mut f = std::fs::File::open(p).map_err(bad)?;
        let mut head = vec![0; size.min(FP_CHUNK * 2) as usize];
        let mut tail = Vec::new();
        if size <= 2 * FP_CHUNK {
            f.read_exact(&mut head).map_err(bad)?;
        } else {
            head.truncate(FP_CHUNK as usize);
            f.read_exact(&mut head).map_err(bad)?;
            f.seek(SeekFrom::Start(size - FP_CHUNK)).map_err(bad)?;
            tail = vec![0; FP_CHUNK as usize];
            f.read_exact(&mut tail).map_err(bad)?;
        }
        let fp = fingerprint(size, &head, &tail);
        let name = p.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default();
        list.push(json!({"name": name, "size": size, "fp": fp}));
    }
    let s = post_json("/api/import/sessions", &json!({"files": list, "label": label}))?;
    let sid = s["id"].as_str().ok_or_else(|| ApiError::Bad("no session".into()))?.to_string();
    let mut sent = 0;
    for f in s["files"].as_array().into_iter().flatten() {
        if f["status"] != "pending" {
            continue;
        }
        let (Some(fid), Some(name)) = (f["fid"].as_str(), f["name"].as_str()) else { continue };
        let Some(p) = files.iter().find(|p| p.file_name().is_some_and(|n| n.to_string_lossy() == name)) else { continue };
        let mut file = std::fs::File::open(p).map_err(bad)?;
        let mut off = f["received"].as_u64().unwrap_or(0);
        file.seek(SeekFrom::Start(off)).map_err(bad)?;
        let mut buf = vec![0u8; CHUNK];
        loop {
            let n = file.read(&mut buf).map_err(bad)?;
            if n == 0 {
                break;
            }
            let r = agent()
                .put(format!("{}/api/import/sessions/{sid}/files/{fid}?offset={off}", base()))
                .header("X-Client-Id", client_id())
                .header("Content-Type", "application/octet-stream")
                .send(&buf[..n])
                .map_err(|e| ApiError::Offline(e.to_string()))?;
            check(r)?;
            off += n as u64;
        }
        sent += 1;
    }
    post_json(&format!("/api/import/sessions/{sid}/close"), &json!({}))?;
    Ok((sent, files.len().saturating_sub(sent)))
}

const FP_MAGIC: &[u8] = b"p3kfp1";

/// Mirrors P3K's importer fingerprint: sha256 over a magic, the size and the first and last
/// 256 KiB, first 32 hex digits.
fn fingerprint(size: u64, head: &[u8], tail: &[u8]) -> String {
    use sha2::{Digest, Sha256};
    let mut h = Sha256::new();
    h.update(FP_MAGIC);
    h.update(size.to_le_bytes());
    h.update(head);
    h.update(tail);
    h.finalize().iter().take(16).map(|b| format!("{b:02x}")).collect()
}

#[derive(Debug, Clone)]
pub struct Gallery {
    pub id: i64,
    pub album_id: i64,
    pub title: String,
    pub url: String,
    pub live: i64,
    pub total: i64,
    pub last_sync: Option<f64>,
    /// Visitors may download the full-size pictures.
    pub full: bool,
    /// Changes go online by themselves.
    pub auto: bool,
}

/// Published galleries (None when publishing isn't set up on this server).
pub fn galleries() -> Result<Option<Vec<Gallery>>> {
    let st = get_json("/api/publish/status")?;
    if st["configured"] != true {
        return Ok(None);
    }
    let v = get_json("/api/publish/targets")?;
    Ok(Some(
        v["items"]
            .as_array()
            .into_iter()
            .flatten()
            .map(|t| Gallery {
                id: t["id"].as_i64().unwrap_or(0),
                album_id: t["album_id"].as_i64().unwrap_or(0),
                title: t["title"].as_str().unwrap_or_default().to_string(),
                url: t["url"].as_str().unwrap_or_default().to_string(),
                live: t["live_count"].as_i64().unwrap_or(0),
                total: t["album_count"].as_i64().unwrap_or(0),
                last_sync: t["last_sync_at"].as_f64(),
                full: t["full_res"] == true,
                auto: t["auto_sync"] == true,
            })
            .collect(),
    ))
}

/// Each gallery's photos changed since its last sync: (gallery id, changed).
pub fn galleries_changed() -> Result<Vec<(i64, i64)>> {
    let v = get_json("/api/activity/galleries")?;
    Ok(v.as_array().into_iter().flatten().filter_map(|g| Some((g["id"].as_i64()?, g["changed"].as_i64()?))).collect())
}

pub fn publish_album(album: i64, title: &str) -> Result<()> {
    post_json("/api/publish/targets", &json!({"album_id": album, "title": title})).map(|_| ())
}

pub fn sync_gallery(id: i64) -> Result<()> {
    post_json(&format!("/api/publish/targets/{id}/sync"), &json!({})).map(|_| ())
}

/// Takes a gallery offline: its files leave the bucket, the link stops working.
pub fn unpublish(id: i64) -> Result<()> {
    let r = agent()
        .delete(format!("{}/api/publish/targets/{id}?purge=true", base()))
        .header("X-Client-Id", client_id())
        .call()
        .map_err(|e| ApiError::Offline(e.to_string()))?;
    check(r).map(|_| ())
}

// ---------------------------------------------------------------- thumbnails

/// Cached thumbnails for `ids` in one request: (id, WebP bytes or empty = not on disk yet).
pub fn thumbs(ids: &[String], size: u32) -> Result<Vec<(String, Vec<u8>)>> {
    let r = agent()
        .get(format!("{}/api/thumbs?ids={}&size={size}", base(), ids.join(",")))
        .call()
        .map_err(|e| ApiError::Offline(e.to_string()))?;
    let body = check(r)?.body_mut().with_config().limit(256 << 20).read_to_vec().map_err(|e| ApiError::Bad(e.to_string()))?;
    parse_thumbs(&body).ok_or_else(|| ApiError::Bad("truncated thumbnail stream".into()))
}

/// `u8 id_len · id · u32be len · bytes`, repeated.
pub fn parse_thumbs(mut b: &[u8]) -> Option<Vec<(String, Vec<u8>)>> {
    let mut out = Vec::new();
    while !b.is_empty() {
        let n = *b.first()? as usize;
        let id = std::str::from_utf8(b.get(1..1 + n)?).ok()?.to_string();
        b = &b[1 + n..];
        let len = u32::from_be_bytes(b.get(..4)?.try_into().ok()?) as usize;
        let data = b.get(4..4 + len)?.to_vec();
        b = &b[4 + len..];
        out.push((id, data));
    }
    Some(out)
}

/// One thumbnail, made on demand if needed (slow for a RAW: a decode).
pub fn thumb_one(id: &str, edited: bool, size: u32) -> Result<Vec<u8>> {
    let which = if edited { "edited_thumb" } else { "thumb" };
    let r = agent()
        .get(format!("{}/api/photos/{id}/{which}?size={size}", base()))
        .call()
        .map_err(|e| ApiError::Offline(e.to_string()))?;
    check(r)?.body_mut().with_config().limit(64 << 20).read_to_vec().map_err(|e| ApiError::Bad(e.to_string()))
}

/// The photo as it looks with its saved edit, `long_edge` px (JPEG). Unedited photos get the
/// display preview (its own size, ~2–3k px).
pub fn preview(id: &str, long_edge: u32, stamp: Option<f64>) -> Result<Vec<u8>> {
    let v = stamp.map(|s| format!("&v={s}")).unwrap_or_default();
    let r = agent()
        .get(format!("{}/api/photos/{id}/edited_preview?long_edge={long_edge}{v}", base()))
        .call()
        .map_err(|e| ApiError::Offline(e.to_string()))?;
    check(r)?.body_mut().with_config().limit(128 << 20).read_to_vec().map_err(|e| ApiError::Bad(e.to_string()))
}

// ---------------------------------------------------------------- editor

fn get_bytes(path: &str, limit: u64) -> Result<Vec<u8>> {
    let r = agent().get(format!("{}{path}", base())).call().map_err(|e| ApiError::Offline(e.to_string()))?;
    check(r)?.body_mut().with_config().limit(limit).read_to_vec().map_err(|e| ApiError::Bad(e.to_string()))
}

/// The unsharpened base preview the edit pipeline starts from (JPEG, ≤ 2048 px).
pub fn base_image(id: &str) -> Result<Vec<u8>> {
    get_bytes(&format!("/api/photos/{id}/base"), 64 << 20)
}

/// The film simulation's base: the same frame as `base_image`, linear ProPhoto, 16-bit PNG.
pub fn base_linear(id: &str) -> Result<Vec<u8>> {
    get_bytes(&format!("/api/photos/{id}/base_linear"), 96 << 20)
}

/// What converting the library's LUT looks to film would touch (`film_convert.plan`).
pub fn film_convert_plan() -> Result<Value> {
    get_json("/api/film/convert/plan")
}

/// Starts the conversion (server job; poll [`activity`]).
pub fn film_convert(stock: &str, reset_exposure: bool) -> Result<()> {
    send("POST", "/api/film/convert", Some(&serde_json::json!({ "stock": stock, "reset_exposure": reset_exposure }))).map(|_| ())
}

/// Puts the library back as it was before the last conversion.
pub fn film_convert_revert() -> Result<()> {
    send("POST", "/api/film/convert/revert", Some(&serde_json::json!({}))).map(|_| ())
}

/// The server's background work: thumbnails left, renders queued, a conversion job.
pub fn activity() -> Result<Value> {
    get_json("/api/activity")
}

/// A Hald CLUT (PNG) by name.
pub fn lut_png(name: &str) -> Result<Vec<u8>> {
    let enc: String = name
        .bytes()
        .map(|b| if b.is_ascii_alphanumeric() || b"-_./".contains(&b) { (b as char).to_string() } else { format!("%{b:02X}") })
        .collect();
    get_bytes(&format!("/api/luts/{enc}"), 32 << 20)
}

/// Adjust Date & Time: move capture dates by `seconds`, or (None) put the camera's back.
pub fn shift_dates(ids: &[String], seconds: Option<i64>) -> Result<()> {
    let body = match seconds {
        Some(s) => serde_json::json!({ "photo_ids": ids, "shift_seconds": s }),
        None => serde_json::json!({ "photo_ids": ids, "revert": true }),
    };
    send("POST", "/api/photos/dates", Some(&body)).map(|_| ())
}

/// The overlay assets of a kind ("leaks" or "borders"): PNG names.
pub fn overlay_names(kind: &str) -> Result<Vec<String>> {
    let v = get_json(&format!("/api/overlays/{kind}"))?;
    Ok(v["items"].as_array().into_iter().flatten().filter_map(|i| i["name"].as_str().map(str::to_string)).collect())
}

/// One overlay asset (RGBA PNG).
pub fn overlay_png(kind: &str, name: &str) -> Result<Vec<u8>> {
    let enc: String = name
        .bytes()
        .map(|b| if b.is_ascii_alphanumeric() || b"-_.".contains(&b) { (b as char).to_string() } else { format!("%{b:02X}") })
        .collect();
    get_bytes(&format!("/api/overlays/{kind}/{enc}"), 16 << 20)
}

/// The looks there are (Hald CLUT names, folder/name.png).
pub fn luts() -> Result<Vec<String>> {
    let v = get_json("/api/luts")?;
    Ok(v["items"].as_array().into_iter().flatten().filter_map(|i| i["name"].as_str().map(str::to_string)).collect())
}

fn send(method: &str, path: &str, body: Option<&Value>) -> Result<Value> {
    let url = format!("{}{path}", base());
    let a = agent();
    let r = match (method, body) {
        ("PATCH", Some(b)) => a.patch(url).header("X-Client-Id", client_id()).send_json(b),
        ("DELETE", _) => a.delete(url).header("X-Client-Id", client_id()).call(),
        (_, Some(b)) => a.post(url).header("X-Client-Id", client_id()).send_json(b),
        _ => a.post(url).header("X-Client-Id", client_id()).send_empty(),
    }
    .map_err(|e| ApiError::Offline(e.to_string()))?;
    let mut r = check(r)?;
    Ok(r.body_mut().read_json().unwrap_or(Value::Null))
}

/// LUT collections: (id, name, is the favourites one, members).
pub struct LookSet {
    pub id: i64,
    pub name: String,
    pub favourites: bool,
    pub members: Vec<String>,
}

pub fn look_sets() -> Result<Vec<LookSet>> {
    let v = get_json("/api/collections")?;
    Ok(v["items"]
        .as_array()
        .into_iter()
        .flatten()
        .map(|c| LookSet {
            id: c["id"].as_i64().unwrap_or(0),
            name: c["name"].as_str().unwrap_or_default().to_string(),
            favourites: c["kind"] == "favorites",
            members: c["members"].as_array().into_iter().flatten().filter_map(|m| m.as_str().map(str::to_string)).collect(),
        })
        .collect())
}

pub fn set_favourite_look(name: &str, on: bool) -> Result<()> {
    if on {
        post_json("/api/favorites", &json!({"lut_name": name})).map(|_| ())
    } else {
        let enc: String = name.bytes().map(|b| if b.is_ascii_alphanumeric() { (b as char).to_string() } else { format!("%{b:02X}") }).collect();
        send("DELETE", &format!("/api/favorites?lut_name={enc}"), None).map(|_| ())
    }
}

#[derive(Clone, Debug)]
pub struct Preset {
    pub id: i64,
    pub name: String,
    pub recipe: Value,
}

pub fn presets() -> Result<Vec<Preset>> {
    let v = get_json("/api/presets")?;
    Ok(v["items"]
        .as_array()
        .into_iter()
        .flatten()
        .map(|p| Preset { id: p["id"].as_i64().unwrap_or(0), name: p["name"].as_str().unwrap_or_default().to_string(), recipe: p["recipe"].clone() })
        .collect())
}

pub fn create_preset(name: &str, recipe: &Value) -> Result<Preset> {
    let p = post_json("/api/presets", &json!({"name": name, "recipe": recipe}))?;
    Ok(Preset { id: p["id"].as_i64().unwrap_or(0), name: name.to_string(), recipe: recipe.clone() })
}

/// Renames and/or re-records a preset.
pub fn update_preset(id: i64, name: Option<&str>, recipe: Option<&Value>) -> Result<()> {
    let mut b = json!({});
    if let Some(n) = name {
        b["name"] = json!(n);
    }
    if let Some(r) = recipe {
        b["recipe"] = r.clone();
    }
    send("PATCH", &format!("/api/presets/{id}"), Some(&b)).map(|_| ())
}

pub fn delete_preset(id: i64) -> Result<()> {
    send("DELETE", &format!("/api/presets/{id}"), None).map(|_| ())
}

/// How many photos still have exactly this preset's look.
pub fn preset_linked(id: i64) -> Result<usize> {
    Ok(get_json(&format!("/api/presets/{id}/photos"))?["count"].as_u64().unwrap_or(0) as usize)
}

/// Gives every linked photo the preset's current recipe; how many changed.
pub fn preset_apply_linked(id: i64) -> Result<usize> {
    Ok(send("POST", &format!("/api/presets/{id}/apply-linked"), None)?["updated"].as_u64().unwrap_or(0) as usize)
}

/// The server's automatic adjustments for a photo (`light_only`: exposure and brightness).
pub fn auto_adjust(id: &str, light_only: bool) -> Result<Value> {
    let v = get_json(&format!("/api/photos/{id}/{}", if light_only { "auto_tone" } else { "auto" }))?;
    Ok(v["suggestion"].clone())
}

// ---------------------------------------------------------------- events

pub enum Event {
    /// Connected; the server's current head.
    Hello(i64),
    Change(Value),
    Thumb(String),
    Scan,
    /// Reading folders: (files done, of how many).
    Scanning(u64, u64),
    /// A memory card came or went.
    Cards,
    Resync,
    Disconnected,
}

/// Listens on /api/events from `since` on a thread of its own, reconnecting (resuming at the
/// last seq seen) until `send` fails (the window is gone).
pub fn listen(since: i64, send: impl Fn(Event) -> bool + Send + 'static) {
    std::thread::Builder::new()
        .name("p3k-events".into())
        .spawn(move || {
            let mut last = since;
            let stream_agent: ureq::Agent = ureq::Agent::config_builder().http_status_as_error(false).build().into();
            loop {
                let res = stream_agent.get(format!("{}/api/events?since={last}", base())).header("X-Client-Id", client_id()).call();
                if let Ok(mut r) = res.map_err(|e| e.to_string()).and_then(|r| check(r).map_err(|e| e.to_string())) {
                    let reader = BufReader::new(r.body_mut().as_reader());
                    let mut event = String::new();
                    for line in reader.lines() {
                        let Ok(line) = line else { break };
                        if let Some(e) = line.strip_prefix("event: ") {
                            event = e.to_string();
                        } else if let Some(d) = line.strip_prefix("data: ") {
                            let v: Value = serde_json::from_str(d).unwrap_or(Value::Null);
                            let ev = match event.as_str() {
                                "hello" => Some(Event::Hello(v["head"].as_i64().unwrap_or(0))),
                                "change" => {
                                    last = last.max(v["seq"].as_i64().unwrap_or(last));
                                    Some(Event::Change(v))
                                }
                                "thumb" => v["id"].as_str().map(|s| Event::Thumb(s.to_string())),
                                "scan" => Some(Event::Scan),
                                "scan_progress" => Some(Event::Scanning(v["done"].as_u64().unwrap_or(0), v["total"].as_u64().unwrap_or(0))),
                                "cards" => Some(Event::Cards),
                                "resync" => Some(Event::Resync),
                                _ => None,
                            };
                            if let Some(ev) = ev {
                                if !send(ev) {
                                    return;
                                }
                            }
                        }
                    }
                }
                if !send(Event::Disconnected) {
                    return;
                }
                std::thread::sleep(Duration::from_secs(2));
            }
        })
        .ok();
}

#[cfg(test)]
mod tests {
    #[test]
    fn thumb_stream() {
        let mut b = vec![2u8];
        b.extend(b"ab");
        b.extend(3u32.to_be_bytes());
        b.extend(b"xyz");
        b.push(1);
        b.extend(b"c");
        b.extend(0u32.to_be_bytes());
        let v = super::parse_thumbs(&b).unwrap();
        assert_eq!(v, vec![("ab".into(), b"xyz".to_vec()), ("c".into(), vec![])]);
        assert!(super::parse_thumbs(&b[..b.len() - 1]).is_none());
    }
}

#[cfg(test)]
mod fp_tests {
    /// Must match photo-edit's importer.fingerprint_parts(5, b"hello", b"").
    #[test]
    fn fingerprint_matches_server() {
        assert_eq!(super::fingerprint(5, b"hello", b""), "00f7fdc6dd9058a861852b645bdf096e");
    }
}

// ---------------------------------------------------------------- boards

/// A board's summary (sidebar).
#[derive(Debug, Clone, Deserialize)]
pub struct BoardInfo {
    pub id: i64,
    pub name: String,
    #[serde(default)]
    pub album_id: Option<i64>,
    #[serde(default)]
    pub photos: usize,
    #[serde(default)]
    pub cover_id: Option<String>,
}

pub fn boards() -> Result<Vec<BoardInfo>> {
    serde_json::from_value(get_json("/api/boards")?["items"].clone()).map_err(|e| ApiError::Bad(e.to_string()))
}

pub fn board(id: i64) -> Result<crate::board::Board> {
    serde_json::from_value(get_json(&format!("/api/boards/{id}"))?).map_err(|e| ApiError::Bad(e.to_string()))
}

/// The album's own board (the server makes it on first use).
pub fn album_board(album: i64) -> Result<crate::board::Board> {
    serde_json::from_value(get_json(&format!("/api/albums/{album}/board"))?).map_err(|e| ApiError::Bad(e.to_string()))
}

pub fn create_board(name: &str) -> Result<crate::board::Board> {
    serde_json::from_value(send_json("POST", "/api/boards", &json!({"name": name}))?).map_err(|e| ApiError::Bad(e.to_string()))
}

pub fn patch_board(id: i64, body: &Value) -> Result<()> {
    send_json("PATCH", &format!("/api/boards/{id}"), body).map(|_| ())
}

pub fn delete_board(id: i64) -> Result<()> {
    let url = format!("{}/api/boards/{id}", base());
    let r = agent().delete(url).header("X-Client-Id", client_id()).call().map_err(|e| ApiError::Offline(e.to_string()))?;
    check(r).map(|_| ())
}

/// Item ops (put / patch / del with op times). Returns the server's answer: applied, stale,
/// errors, version.
pub fn board_ops(id: i64, ops: &[Value]) -> Result<Value> {
    send_json("POST", &format!("/api/boards/{id}/ops"), &json!({"ops": ops}))
}

/// Hand-made album order; returns the album's members in the new order.
pub fn set_album_order(album: i64, ids: &[String]) -> Result<Vec<String>> {
    let v = send_json("PUT", &format!("/api/albums/{album}/order"), &json!({"photo_ids": ids}))?;
    serde_json::from_value(v["members"].clone()).map_err(|e| ApiError::Bad(e.to_string()))
}

pub fn set_album_order_mode(album: i64, mode: &str) -> Result<Vec<String>> {
    let v = send_json("PUT", &format!("/api/albums/{album}/order_mode"), &json!({"mode": mode}))?;
    serde_json::from_value(v["members"].clone()).map_err(|e| ApiError::Bad(e.to_string()))
}
