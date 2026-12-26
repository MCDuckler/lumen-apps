//! The library: scanning folders into the database, asking it for photos, and changing them.

use crate::db::{marks, now};
use crate::http::{bad, Res};
use crate::images::Photo;
use crate::{events, media, trash, App};
use base64::Engine;
use rusqlite::types::Value as Sql;
use rusqlite::{params, params_from_iter, Connection, OptionalExtension, Row};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::{Path, PathBuf};

/// Days a photo whose file vanished (hidden at once) or that is in Recently Deleted keeps its row.
pub const PURGE_DAYS: f64 = 30.0;

pub fn photo_id(path: &Path) -> String {
    let p = path.canonicalize().unwrap_or_else(|_| path.to_path_buf());
    Sha256::digest(p.to_string_lossy().as_bytes()).iter().take(8).map(|b| format!("{b:02x}")).collect()
}

// ------------------------------------------------------------------ rows → JSON

const SELECT: &str = "SELECT p.*, e.updated_at AS edit_updated_at, e.preset_id AS e_preset_id, e.recipe_json AS recipe_json, \
    pr.name AS preset_name, pr.shape AS preset_shape, pr.color AS preset_color, \
    (SELECT c.id FROM photos c WHERE c.derived_from = p.id AND c.missing_since IS NULL LIMIT 1) AS clone_id \
    FROM photos p LEFT JOIN saved_edits e ON e.photo_id = p.id LEFT JOIN presets pr ON pr.id = e.preset_id ";

/// Size after orientation, the edit's rotation and its crop: what the grid lays out.
fn display_dims(w: Option<i64>, h: Option<i64>, orientation: i64, recipe: Option<&Value>) -> (Option<i64>, Option<i64>) {
    let (Some(mut w), Some(mut h)) = (w.filter(|v| *v > 0), h.filter(|v| *v > 0)) else { return (None, None) };
    if orientation >= 5 {
        (w, h) = (h, w);
    }
    if let Some(r) = recipe {
        if matches!(r["rotation"].as_i64(), Some(90 | 270)) {
            (w, h) = (h, w);
        }
        let f = |k: &str| r["crop"][k].as_f64().filter(|v| *v > 0.0).unwrap_or(1.0);
        w = ((w as f64 * f("w")).round_ties_even() as i64).max(1);
        h = ((h as f64 * f("h")).round_ties_even() as i64).max(1);
    }
    (Some(w), Some(h))
}

fn parse(s: Option<String>) -> Value {
    s.and_then(|s| serde_json::from_str(&s).ok()).unwrap_or(Value::Null)
}

fn item(r: &Row) -> rusqlite::Result<Value> {
    let recipe = parse(r.get("recipe_json")?);
    let orientation = r.get::<_, Option<i64>>("orientation")?.unwrap_or(1);
    let (width, height): (Option<i64>, Option<i64>) = (r.get("width")?, r.get("height")?);
    let (w, h) = display_dims(width, height, orientation, (!recipe.is_null()).then_some(&recipe));
    let path: String = r.get("path")?;
    let edited: Option<f64> = r.get("edit_updated_at")?;
    let flag = |k: &str| r.get::<_, Option<i64>>(k).map(|v| v.unwrap_or(0) != 0);
    let gps = r.get::<_, Option<f64>>("gps_lat")?.zip(r.get::<_, Option<f64>>("gps_lon")?);
    let kw = parse(r.get("keywords")?);
    // text / number columns handed on as they are
    let mut o = json!({
        "filename": path.rsplit('/').next().unwrap_or(&path), "width": width, "height": height, "w": w, "h": h,
        "orientation": orientation, "thumb_ready": flag("thumb_ready")?, "preview_ready": flag("preview_ready")?,
        "has_edit": edited.is_some(), "edited_at": edited, "film": recipe["film"]["stock"], "preset_id": r.get::<_, Option<i64>>("e_preset_id")?,
        "denoise": parse(r.get("derive_info")?), "favorite": flag("favorite")?, "hidden": flag("hidden")?,
        "gps": gps.map(|(a, b)| [a, b]), "keywords": if kw.is_array() { kw } else { json!([]) },
    });
    for k in ["id", "path", "camera", "capture_dt", "capture_dt_camera", "preset_name", "preset_shape", "preset_color", "derived_from", "clone_id", "kind", "source", "mime", "pair_id", "lens", "exposure", "caption"] {
        o[k] = json!(r.get::<_, Option<String>>(k)?);
    }
    for k in ["mtime", "duration", "deleted_at", "focal_mm", "fnumber"] {
        o[k] = json!(r.get::<_, Option<f64>>(k)?);
    }
    for k in ["size", "rating", "iso"] {
        o[k] = json!(r.get::<_, Option<i64>>(k)?);
    }
    Ok(o)
}

// ------------------------------------------------------------------ filters

#[derive(Default, Clone)]
pub struct Filter {
    pub sql: Vec<String>,
    pub args: Vec<Sql>,
}

impl Filter {
    fn add(&mut self, s: &str) {
        self.sql.push(s.into());
    }
    fn bind(&mut self, s: &str, v: impl Into<Sql>) {
        self.sql.push(s.into());
        self.args.push(v.into());
    }
    fn clause(&self) -> String {
        if self.sql.is_empty() { String::new() } else { format!("WHERE {}", self.sql.join(" AND ")) }
    }

    /// From a request's query. A client that sends none of the library parameters (kinds,
    /// source, hidden …) sees camera RAWs only, as the older clients expect.
    pub fn from_query(app: &App, rq: &crate::http::Rq) -> Res<Filter> {
        let mut f = Filter::default();
        const LIB: [&str; 13] = ["kinds", "source", "favorite", "hidden", "deleted", "pairs", "date_from", "date_to", "camera", "lens", "name", "gps", "edited"];
        let given = LIB.iter().any(|k| rq.q(k).is_some());
        let kinds: Vec<&str> = match rq.q("kinds") {
            _ if !given => vec!["raw"],
            None | Some("" | "all") => media::KINDS.to_vec(),
            Some(s) => s.split(',').map(str::trim).filter(|k| media::KINDS.contains(k)).collect(),
        };
        if kinds.is_empty() {
            return bad(422, "kinds must be from raw, image, screenshot, video");
        }
        if kinds.len() < media::KINDS.len() {
            f.sql.push(format!("p.kind IN ({})", marks(kinds.len())));
            f.args.extend(kinds.iter().map(|k| Sql::Text(k.to_string())));
        }
        if let Some(s) = rq.q("source").filter(|s| !s.is_empty()) {
            if s != "camera" && s != "pictures" {
                return bad(422, "source must be camera or pictures");
            }
            f.bind("p.source = ?", s.to_string());
        }
        if let Some(b) = rq.q_bool("favorite") {
            f.add(if b { "p.favorite = 1" } else { "p.favorite = 0" });
        }
        match rq.q("hidden").unwrap_or("exclude") {
            "exclude" => f.add("p.hidden = 0"),
            "only" => f.add("p.hidden = 1"),
            "include" => {}
            _ => return bad(422, "hidden must be exclude, only or include"),
        }
        f.add(if rq.q("deleted") == Some("only") { "p.deleted_at IS NOT NULL" } else { "p.deleted_at IS NULL" });
        if rq.q_bool("pairs") != Some(true) {
            f.add("p.pair_id IS NULL");
        }
        let text = |k: &str| rq.q(k).filter(|v| !v.is_empty()).map(str::to_string);
        let day = |k: &str| text(k).map(|d| d.replace('-', ":").chars().take(10).collect::<String>());
        if let Some(d) = day("date_from") {
            f.bind("p.capture_dt >= ?", d);
        }
        if let Some(d) = day("date_to") {
            f.bind("p.capture_dt < ?", d + "~"); // '~' sorts after any time of that day
        }
        for (k, col) in [("camera", "p.camera"), ("lens", "p.lens"), ("name", "p.filename")] {
            if let Some(v) = text(k) {
                f.bind(&format!("{col} LIKE ?"), format!("%{v}%"));
            }
        }
        if let Some(b) = rq.q_bool("gps") {
            f.add(if b { "p.gps_lat IS NOT NULL" } else { "p.gps_lat IS NULL" });
        }
        if let Some(b) = rq.q_bool("edited") {
            f.add(if b { "p.id IN (SELECT photo_id FROM saved_edits)" } else { "p.id NOT IN (SELECT photo_id FROM saved_edits)" });
        }
        f.add("p.missing_since IS NULL");
        if rq.q_bool("phone") == Some(true) {
            f.add("p.id IN (SELECT photo_id FROM sync_items)");
        }
        if let Some(a) = rq.q_int("album_id", 0, i64::MAX)? {
            f.bind("p.id IN (SELECT photo_id FROM photo_album_members WHERE album_id = ?)", a);
        }
        if let Some(d) = rq.q("folder") {
            let base = if d.starts_with('/') && given { d.trim_end_matches('/').to_string() } else { format!("{}/{}", app.root()?.display(), d.trim_matches('/')).trim_end_matches('/').to_string() };
            f.bind("substr(p.path, 1, length(?)) = ?", format!("{base}/"));
            f.args.push(Sql::Text(format!("{base}/")));
        }
        let min = rq.q_int("min_rating", -1, 5)?;
        if rq.q_bool("only_rejected") == Some(true) {
            f.add("p.rating < 0");
        } else {
            if rq.q_bool("include_rejected") != Some(true) {
                f.add("p.rating >= 0");
            }
            if let Some(m) = min {
                f.bind("p.rating >= ?", m);
            }
        }
        if rq.q_bool("unrated") == Some(true) {
            f.add("p.rating = 0");
        }
        if let Some(p) = rq.q_int("preset_id", 0, i64::MAX)? {
            f.bind("p.id IN (SELECT photo_id FROM saved_edits WHERE preset_id = ?)", p);
        }
        Ok(f)
    }
}

/// (ORDER BY, key expression, cursor comparison)
fn order(sort: &str) -> Res<(&'static str, &'static str, &'static str)> {
    Ok(match sort {
        "capture_desc" => ("ORDER BY COALESCE(p.capture_dt,'') DESC, p.id DESC", "COALESCE(p.capture_dt,'')", "<"),
        "capture_asc" => ("ORDER BY COALESCE(p.capture_dt,'') ASC, p.id ASC", "COALESCE(p.capture_dt,'')", ">"),
        "filename" => ("ORDER BY COALESCE(p.filename,'') COLLATE NOCASE ASC, p.id ASC", "COALESCE(p.filename,'') COLLATE NOCASE", ">"),
        _ => return bad(422, "sort must be capture_desc, capture_asc or filename"),
    })
}

const B64: base64::engine::GeneralPurpose = base64::engine::general_purpose::URL_SAFE_NO_PAD;

/// url-safe base64 JSON, with or without padding.
pub fn b64_json(s: &str) -> Option<Value> {
    serde_json::from_slice(&B64.decode(s.trim_end_matches('=')).ok()?).ok()
}

impl App {
    pub fn list(&self, mut f: Filter, sort: &str, cursor: Option<&str>, limit: i64) -> Res<Value> {
        let (by, key, op) = order(sort)?;
        if let Some(c) = cursor.and_then(b64_json) {
            if let (Some(k), Some(id)) = (c[0].as_str(), c[1].as_str()) {
                f.sql.push(format!("({key} {op} ? OR ({key} = ? AND p.id {op} ?))"));
                f.args.extend([k, k, id].map(|s| Sql::Text(s.into())));
            }
        }
        f.args.push(Sql::Integer(limit + 1));
        let c = self.db.conn()?;
        let mut items = c.prepare(&format!("{SELECT} {} {by} LIMIT ?", f.clause()))?.query_map(params_from_iter(&f.args), item)?.collect::<Result<Vec<_>, _>>()?;
        let more = items.len() as i64 > limit;
        items.truncate(limit as usize);
        let next = items.last().filter(|_| more).map(|l| {
            let k = if sort == "filename" { &l["filename"] } else { &l["capture_dt"] };
            B64.encode(json!([k.as_str().unwrap_or(""), l["id"]]).to_string())
        });
        Ok(json!({"next_cursor": next, "sort": sort, "items": items}))
    }

    pub fn ids(&self, f: &Filter, sort: &str) -> Res<Vec<String>> {
        let c = self.db.conn()?;
        let r = c.prepare(&format!("SELECT p.id FROM photos p {} {}", f.clause(), order(sort)?.0))?.query_map(params_from_iter(&f.args), |r| r.get(0))?.collect::<Result<_, _>>()?;
        Ok(r)
    }

    pub fn count(&self, f: &Filter) -> Res<i64> {
        Ok(self.db.conn()?.query_row(&format!("SELECT COUNT(*) FROM photos p {}", f.clause()), params_from_iter(&f.args), |r| r.get(0))?)
    }

    /// List items by id, in any state; unknown ids are left out.
    pub fn items(&self, ids: &[String]) -> Res<Vec<Value>> {
        let c = self.db.conn()?;
        let mut out = Vec::new();
        for ch in ids.chunks(900) {
            out.extend(c.prepare(&format!("{SELECT} WHERE p.id IN ({})", marks(ch.len())))?.query_map(params_from_iter(ch), item)?.collect::<Result<Vec<_>, _>>()?);
        }
        Ok(out)
    }

    pub fn item(&self, id: &str) -> Res<Value> {
        match self.items(&[id.to_string()])?.pop() {
            Some(i) => Ok(i),
            None => bad(404, "photo not found"),
        }
    }

    /// The photo for drawing; 404 when unknown, 410 when its file is gone.
    pub fn photo(&self, id: &str) -> Res<Photo> {
        let p = self
            .db
            .conn()?
            .query_row("SELECT id, path, kind, duration, capture_dt FROM photos WHERE id=?", [id], |r| {
                Ok(Photo { id: r.get(0)?, path: PathBuf::from(r.get::<_, String>(1)?), kind: r.get(2)?, duration: r.get(3)?, capture_dt: r.get(4)? })
            })
            .optional()?;
        match p {
            None => bad(404, "photo not found"),
            Some(p) if !p.path.exists() => bad(410, "source file missing on disk"),
            Some(p) => Ok(p),
        }
    }

    /// Counts per day, month or year in list order, with offsets and key photos.
    pub fn sections(&self, by: &str, f: &Filter, sort: &str, reps: i64) -> Res<Value> {
        let n = match by {
            "day" => 10,
            "month" => 7,
            "year" => 4,
            _ => return bad(422, "by must be day, month or year"),
        };
        let dir = match sort {
            "capture_desc" => "DESC",
            "capture_asc" => "ASC",
            _ => return bad(422, "sections need a capture-date sort"),
        };
        let base = format!("SELECT p.id, p.rating, p.favorite, COALESCE(p.capture_dt,'') AS cdt, substr(COALESCE(p.capture_dt,''), 1, {n}) AS k FROM photos p {}", f.clause());
        let c = self.db.conn()?;
        let mut keys: HashMap<String, Vec<String>> = HashMap::new();
        if reps > 0 {
            let mut st = c.prepare(&format!("WITH f AS ({base}) SELECT k, id FROM (SELECT k, id, ROW_NUMBER() OVER (PARTITION BY k ORDER BY favorite DESC, rating DESC, cdt DESC, id DESC) AS rn FROM f) WHERE rn <= {reps} ORDER BY k, rn"))?;
            let mut rows = st.query(params_from_iter(&f.args))?;
            while let Some(r) = rows.next()? {
                keys.entry(r.get(0)?).or_default().push(r.get(1)?);
            }
        }
        let mut start = 0i64;
        let mut st = c.prepare(&format!("WITH f AS ({base}) SELECT k, COUNT(*), MIN(cdt), MAX(cdt) FROM f GROUP BY k ORDER BY k {dir}"))?;
        let mut rows = st.query(params_from_iter(&f.args))?;
        let mut items = Vec::new();
        while let Some(r) = rows.next()? {
            let (k, n, lo, hi): (String, i64, String, String) = (r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?);
            let some = |s: String| (!s.is_empty()).then_some(s);
            items.push(json!({"key": k.replace(':', "-"), "count": n, "start": start, "first": some(lo), "last": some(hi), "key_ids": keys.remove(&k).unwrap_or_default()}));
            start += n;
        }
        Ok(json!({"by": by, "sort": sort, "total": start, "items": items, "head": events::head(self)?}))
    }

    // ---------------------------------------------------------------- scanning

    pub fn root(&self) -> Res<PathBuf> {
        match self.photos_root.read().unwrap().clone() {
            Some(r) => Ok(r.canonicalize().unwrap_or(r)),
            None => bad(409, "no library folder chosen yet"),
        }
    }

    pub fn extra_roots(&self) -> Res<Vec<String>> {
        Ok(self.db.conn()?.prepare("SELECT path FROM pictures_roots ORDER BY path")?.query_map([], |r| r.get(0))?.collect::<Result<_, _>>()?)
    }

    /// Every folder walked, without ones inside another.
    pub fn roots(&self) -> Res<Vec<PathBuf>> {
        let mut all: Vec<PathBuf> = self.root().into_iter().chain(self.extra_roots()?.into_iter().map(PathBuf::from)).collect();
        all.sort();
        all.dedup();
        Ok(all.iter().filter(|r| !all.iter().any(|o| o != *r && r.starts_with(o))).cloned().collect())
    }

    /// Brings the database in line with the folders: new files in, changed ones re-read, moved
    /// ones re-linked to their row (edits, ratings and albums follow), vanished ones hidden.
    pub fn scan(&self) -> Res<Value> {
        let _one = self.scanning.lock().unwrap();
        let t = now();
        let root = self.root()?;
        let mut files: Vec<(PathBuf, &'static str)> = Vec::new();
        let mut seen_paths = HashSet::new();
        // A root that isn't there (unplugged drive) hides its photos but never purges them now.
        for r in self.roots()? {
            for e in walkdir::WalkDir::new(&r).into_iter().filter_entry(|e| e.depth() == 0 || !e.file_name().to_string_lossy().starts_with('.')).flatten() {
                let Some(kind) = media::kind(e.path()) else { continue };
                if !e.path().is_file() {
                    continue;
                }
                let p = e.path().canonicalize().unwrap_or_else(|_| e.path().to_path_buf());
                if seen_paths.insert(p.clone()) {
                    files.push((p, kind));
                }
            }
        }
        struct Known {
            id: String,
            mtime: f64,
            missing: bool,
            deleted: bool,
        }
        let mut c = self.db.conn()?;
        let mut known: HashMap<String, Known> = c
            .prepare("SELECT path, id, mtime, missing_since IS NOT NULL, deleted_at IS NOT NULL FROM photos")?
            .query_map([], |r| Ok((r.get(0)?, Known { id: r.get(1)?, mtime: r.get(2)?, missing: r.get(3)?, deleted: r.get(4)? })))?
            .collect::<Result<_, _>>()?;
        let import_dirs: Vec<PathBuf> = c.prepare("SELECT DISTINCT folder FROM imports WHERE source != 'local'")?.query_map([], |r| r.get::<_, String>(0))?.filter_map(Result::ok).filter(|f| !f.trim_matches('/').is_empty()).map(|f| root.join(f.trim_matches('/'))).collect();

        let mut seen: HashSet<String> = HashSet::new();
        let (mut fresh, mut changed) = (Vec::new(), Vec::new());
        let (mut added, mut back, mut updated) = (Vec::new(), Vec::new(), Vec::new());
        let (mut relinked, mut restored) = (0, 0);
        for (p, kind) in files {
            let Ok(m) = p.metadata() else { continue };
            if kind != "raw" && kind != "video" && m.len() < media::MIN_IMAGE_BYTES {
                continue;
            }
            let mt = mtime(&m);
            let key = p.to_string_lossy().to_string();
            match known.remove(&key) {
                None => fresh.push((p, kind, mt, m.len())),
                Some(k) => {
                    seen.insert(k.id.clone());
                    if k.missing {
                        c.execute("UPDATE photos SET missing_since=NULL WHERE id=?", [&k.id])?;
                    }
                    if k.deleted {
                        c.execute("UPDATE photos SET deleted_at=NULL, trash_path=NULL WHERE id=?", [&k.id])?;
                        restored += 1;
                    }
                    if k.missing || k.deleted {
                        back.push(k.id.clone());
                    }
                    if k.mtime != mt {
                        changed.push((k.id, p, kind, mt, m.len()));
                    }
                }
            }
        }
        // Rows whose file is nowhere under the roots any more (their path wasn't walked).
        let gone_now: Vec<String> = known.values().filter(|k| !k.deleted && !seen.contains(&k.id)).map(|k| k.id.clone()).collect();
        // A moved file: same name and size as a row whose file is gone.
        let mut new_files = Vec::new();
        for (p, kind, mt, len) in fresh {
            let name = p.file_name().unwrap_or_default().to_string_lossy().to_string();
            let cands: Vec<String> = c.prepare_cached("SELECT id FROM photos WHERE filename=? AND size=? AND deleted_at IS NULL ORDER BY missing_since IS NULL, missing_since DESC")?.query_map(params![name, len as i64], |r| r.get(0))?.collect::<Result<_, _>>()?;
            let lost: HashSet<&String> = known.values().filter(|k| !k.deleted).map(|k| &k.id).collect();
            if let Some(id) = cands.into_iter().find(|i| lost.contains(i) && !seen.contains(i)) {
                c.execute("UPDATE photos SET path=?, mtime=?, missing_since=NULL, indexed_at=? WHERE id=?", params![p.to_string_lossy(), mt, t, id])?;
                seen.insert(id.clone());
                back.push(id);
                relinked += 1;
            } else {
                new_files.push((p, kind, mt, len));
            }
        }
        // Metadata is read in parallel, written in batches so the app fills up as it goes.
        let total = new_files.len() + changed.len();
        for ch in new_files.chunks(400) {
            use rayon::prelude::*;
            let metas: Vec<media::Meta> = self.background.install(|| ch.par_iter().map(|(p, k, mt, _)| media::read(p, k, *mt)).collect());
            let tx = c.transaction()?;
            let mut batch = Vec::new();
            for ((p, kind, mt, len), m) in ch.iter().zip(metas) {
                let source = if *kind == "raw" || import_dirs.iter().any(|d| p.starts_with(d)) { "camera" } else { "pictures" };
                let id = insert(&tx, p, kind, source, *mt, *len, &m, None)?;
                if media::ext(p) == "dng" {
                    relink_clone(&tx, p, &id)?;
                }
                batch.push(id);
            }
            tx.commit()?;
            events::record_many(self, "photo_add", &batch, None, json!({}), None)?;
            added.extend(batch);
            self.events.send("scan_progress", json!({"done": added.len(), "total": total}));
        }
        for (id, p, kind, mt, len) in changed {
            let m = media::read(&p, kind, mt);
            c.execute(
                "UPDATE photos SET mtime=?, size=?, camera=COALESCE(?,camera), capture_dt=CASE WHEN capture_dt_camera IS NULL THEN COALESCE(?,capture_dt) ELSE capture_dt END, \
                 orientation=?, thumb_ready=0, preview_ready=0, width=COALESCE(?,width), height=COALESCE(?,height), duration=COALESCE(?,duration), lens=COALESCE(?,lens), \
                 focal_mm=COALESCE(?,focal_mm), fnumber=COALESCE(?,fnumber), exposure=COALESCE(?,exposure), iso=COALESCE(?,iso), gps_lat=COALESCE(?,gps_lat), gps_lon=COALESCE(?,gps_lon), \
                 content_hash=NULL, meta_checked_at=?, indexed_at=? WHERE id=?",
                params![mt, len as i64, m.camera, m.capture_dt, m.orientation, m.size.map(|s| s.0), m.size.map(|s| s.1), m.duration, m.lens, m.focal_mm, m.fnumber, m.exposure, m.iso, m.gps.map(|g| g.0), m.gps.map(|g| g.1), t, t, id],
            )?;
            // The pixels may be different ones now.
            self.forget_images(&id);
            updated.push(id);
        }
        let gone: Vec<String> = {
            let tx = c.transaction()?;
            let mut v = Vec::new();
            for id in gone_now.iter().filter(|i| !seen.contains(*i)) {
                if tx.execute("UPDATE photos SET missing_since=? WHERE id=? AND missing_since IS NULL", params![t, id])? > 0 {
                    v.push(id.clone());
                }
            }
            pair_jpegs(&tx)?;
            tx.commit()?;
            v
        };
        drop(c);
        for (kind, ids) in [("photo_back", &back), ("photo_update", &updated), ("photo_missing", &gone)] {
            events::record_many(self, kind, ids, None, json!({}), None)?;
        }
        // Asked for by name, so one that failed while the file was moving is tried again.
        back.iter().chain(&updated).for_each(|i| self.thumbs.soon(i));
        let purged = self.purge_missing(PURGE_DAYS, false)? + self.purge_deleted(PURGE_DAYS, None)?;
        let r = json!({"new": added.len(), "updated": updated.len(), "relinked": relinked, "restored": restored, "missing": gone.len(), "purged": purged});
        self.events.send("scan", r.clone());
        self.thumbs.rescan(self)?;
        Ok(r)
    }

    /// Indexes one new file (imports) without walking everything.
    pub fn add_file(&self, p: &Path, hash: Option<&str>) -> Res<String> {
        let p = p.canonicalize()?;
        let m = p.metadata()?;
        let c = self.db.conn()?;
        let have: Option<String> = c.query_row("SELECT id FROM photos WHERE path=?", [p.to_string_lossy()], |r| r.get(0)).optional()?;
        if let Some(id) = have {
            c.execute("UPDATE photos SET missing_since=NULL, content_hash=COALESCE(?, content_hash) WHERE id=?", params![hash, id])?;
            return Ok(id);
        }
        let kind = media::kind(&p).unwrap_or("raw");
        let mt = mtime(&m);
        let id = insert(&c, &p, kind, "camera", mt, m.len(), &media::read(&p, kind, mt), hash)?;
        drop(c);
        events::record_many(self, "photo_add", std::slice::from_ref(&id), None, json!({}), None)?;
        Ok(id)
    }

    // ---------------------------------------------------------------- leaving the library

    pub fn forget(&self, ids: &[String]) -> Res<usize> {
        if ids.is_empty() {
            return Ok(0);
        }
        let mut c = self.db.conn()?;
        let tx = c.transaction()?;
        for id in ids {
            tx.execute("DELETE FROM photos WHERE id=?", [id])?;
        }
        tx.commit()?;
        drop(c);
        for id in ids {
            self.forget_images(id);
        }
        events::record_many(self, "photo_remove", ids, None, json!({}), None)?;
        Ok(ids.len())
    }

    /// Forgets rows whose file has been gone that long. Published ones stay (the gallery's copy
    /// may be the last), unless asked.
    pub fn purge_missing(&self, days: f64, published: bool) -> Res<usize> {
        let ids: Vec<(String, String)> = self
            .db
            .conn()?
            .prepare("SELECT id, path FROM photos WHERE missing_since IS NOT NULL AND missing_since <= ? AND (? OR id NOT IN (SELECT photo_id FROM published_items))")?
            .query_map(params![now() - days * 86400.0, published], |r| Ok((r.get(0)?, r.get(1)?)))?
            .collect::<Result<_, _>>()?;
        // An unplugged drive (gone, or an empty mount point) may come back any time.
        let away: Vec<PathBuf> = self.roots()?.into_iter().filter(|r| std::fs::read_dir(r).map_or(true, |mut d| d.next().is_none())).collect();
        self.forget(&ids.into_iter().filter(|(_, p)| !away.iter().any(|r| Path::new(p).starts_with(r))).map(|x| x.0).collect::<Vec<_>>())
    }

    pub fn purge_deleted(&self, days: f64, only: Option<&[String]>) -> Res<usize> {
        let ids: Vec<String> = self
            .db
            .conn()?
            .prepare("SELECT id FROM photos WHERE deleted_at IS NOT NULL AND deleted_at <= ? AND id NOT IN (SELECT photo_id FROM published_items)")?
            .query_map([now() - days * 86400.0], |r| r.get(0))?
            .collect::<Result<_, _>>()?;
        self.forget(&ids.into_iter().filter(|i| only.is_none_or(|o| o.contains(i))).collect::<Vec<_>>())
    }

    pub fn published(&self, ids: &[String]) -> Res<Vec<String>> {
        let c = self.db.conn()?;
        let mut st = c.prepare("SELECT 1 FROM published_items WHERE photo_id=? LIMIT 1")?;
        let mut out = Vec::new();
        for i in ids {
            if st.exists([i])? {
                out.push(i.clone());
            }
        }
        out.sort();
        Ok(out)
    }

    /// (id, path, in Recently Deleted, trash record) of the photos and their JPEG halves.
    fn with_pairs(&self, ids: &[String]) -> Res<Vec<(String, PathBuf, bool, Option<String>)>> {
        let c = self.db.conn()?;
        let mut st = c.prepare("SELECT id, path, deleted_at IS NOT NULL, trash_path FROM photos WHERE id=?1 OR pair_id=?1")?;
        let mut seen = HashSet::new();
        let mut out = Vec::new();
        for i in ids {
            for r in st.query_map([i], |r| Ok((r.get::<_, String>(0)?, PathBuf::from(r.get::<_, String>(1)?), r.get(2)?, r.get(3)?)))? {
                let r = r?;
                if seen.insert(r.0.clone()) {
                    out.push(r);
                }
            }
        }
        Ok(out)
    }

    pub fn trash(&self, ids: &[String]) -> Res<Value> {
        let t = now();
        let (mut done, mut failed) = (Vec::new(), serde_json::Map::new());
        for (id, path, deleted, _) in self.with_pairs(ids)? {
            if deleted {
                continue;
            }
            match trash::with_sidecars(&path) {
                Ok(e) => {
                    self.db.conn()?.execute("UPDATE photos SET deleted_at=?, trash_path=? WHERE id=?", params![t, json!(e).to_string(), id])?;
                    done.push(id);
                }
                Err(e) => {
                    failed.insert(id, json!(e.to_string()));
                }
            }
        }
        events::record_many(self, "trash", &done, None, json!({"deleted_at": t}), None)?;
        Ok(json!({"trashed": done, "failed": failed}))
    }

    pub fn restore(&self, ids: &[String]) -> Res<Value> {
        let (mut done, mut failed) = (Vec::new(), serde_json::Map::new());
        for (id, _, deleted, rec) in self.with_pairs(ids)? {
            if !deleted {
                continue;
            }
            let entries: Vec<[String; 3]> = rec.and_then(|r| serde_json::from_str(&r).ok()).unwrap_or_default();
            match trash::restore(&entries) {
                Ok(()) => {
                    self.db.conn()?.execute("UPDATE photos SET deleted_at=NULL, trash_path=NULL, missing_since=NULL WHERE id=?", [&id])?;
                    done.push(id);
                }
                Err(e) => {
                    failed.insert(id, json!(e.to_string()));
                }
            }
        }
        events::record_many(self, "restore", &done, None, json!({}), None)?;
        Ok(json!({"restored": done, "failed": failed}))
    }

    // ---------------------------------------------------------------- changing photos

    pub fn set_ratings(&self, ids: &[String], rating: i64, ts: Option<f64>, lww: bool) -> Res<usize> {
        let mut c = self.db.conn()?;
        let tx = c.transaction()?;
        let t = ts.unwrap_or_else(now);
        let mut n = 0;
        for i in ids {
            n += tx.execute("UPDATE photos SET rating=?1, rating_updated_at=?2 WHERE id=?3 AND (?4=0 OR rating_updated_at IS NULL OR rating_updated_at < ?2)", params![rating.clamp(-1, 5), t, i, lww])?;
        }
        tx.commit()?;
        Ok(n)
    }

    /// Favourite / hidden; the ids that changed.
    pub fn set_flags(&self, ids: &[String], favorite: Option<bool>, hidden: Option<bool>, ts: Option<f64>, lww: bool) -> Res<Vec<String>> {
        let mut c = self.db.conn()?;
        let tx = c.transaction()?;
        let t = ts.unwrap_or_else(now);
        let mut out = HashSet::new();
        for (col, v) in [("favorite", favorite), ("hidden", hidden)] {
            let Some(v) = v else { continue };
            let mut st = tx.prepare(&format!("UPDATE photos SET {col}=?1, {col}_updated_at=?2 WHERE id=?3 AND {col}<>?1 AND (?4=0 OR {col}_updated_at IS NULL OR {col}_updated_at < ?2)"))?;
            for i in ids {
                if st.execute(params![v, t, i, lww])? > 0 {
                    out.insert(i.clone());
                }
            }
        }
        tx.commit()?;
        let mut out: Vec<_> = out.into_iter().collect();
        out.sort();
        Ok(out)
    }

    /// Caption (Some("") clears) and keywords (compared without case); the ids that changed.
    pub fn set_meta(&self, ids: &[String], caption: Option<&str>, add: &[String], remove: &[String]) -> Res<Vec<String>> {
        let clean = |k: &String| k.split_whitespace().collect::<Vec<_>>().join(" ").chars().take(64).collect::<String>();
        let add: Vec<String> = add.iter().map(clean).filter(|k| !k.is_empty()).collect();
        let gone: HashSet<String> = remove.iter().map(|k| clean(k).to_lowercase()).collect();
        let cap = caption.map(|c| Some(c.trim().chars().take(2000).collect::<String>()).filter(|c| !c.is_empty()));
        let mut c = self.db.conn()?;
        let tx = c.transaction()?;
        let mut out = Vec::new();
        for i in ids {
            let Some((old_cap, kw)) = tx.query_row("SELECT caption, keywords FROM photos WHERE id=?", [i], |r| Ok((r.get::<_, Option<String>>(0)?, r.get::<_, Option<String>>(1)?))).optional()? else { continue };
            let old: Vec<String> = kw.and_then(|k| serde_json::from_str(&k).ok()).unwrap_or_default();
            let mut have: HashSet<String> = old.iter().map(|k| k.to_lowercase()).collect();
            let mut new: Vec<String> = old.iter().filter(|k| !gone.contains(&k.to_lowercase())).cloned().collect();
            new.extend(add.iter().filter(|k| have.insert(k.to_lowercase())).cloned());
            let new_cap = cap.clone().unwrap_or_else(|| old_cap.clone());
            if new != old || new_cap != old_cap {
                tx.execute("UPDATE photos SET caption=?, keywords=?, meta_updated_at=? WHERE id=?", params![new_cap, (!new.is_empty()).then(|| json!(new).to_string()), now(), i])?;
                out.push(i.clone());
            }
        }
        tx.commit()?;
        Ok(out)
    }

    pub fn keywords(&self) -> Res<Vec<Value>> {
        let mut n: BTreeMap<String, (String, i64)> = BTreeMap::new();
        let c = self.db.conn()?;
        for k in c.prepare("SELECT keywords FROM photos WHERE keywords IS NOT NULL AND deleted_at IS NULL")?.query_map([], |r| r.get::<_, String>(0))? {
            for k in serde_json::from_str::<Vec<String>>(&k?).unwrap_or_default() {
                n.entry(k.to_lowercase()).or_insert((k, 0)).1 += 1;
            }
        }
        let mut v: Vec<_> = n.into_values().collect();
        v.sort_by_key(|(_, n)| -n);
        Ok(v.into_iter().map(|(k, n)| json!({"keyword": k, "count": n})).collect())
    }

    /// Moves capture dates by `shift` seconds, or (None) puts the camera's back. The camera's
    /// own date is kept on the first change.
    pub fn set_dates(&self, ids: &[String], shift: Option<i64>) -> Res<Vec<String>> {
        const F: &str = "%Y:%m:%d %H:%M:%S";
        let mut c = self.db.conn()?;
        let tx = c.transaction()?;
        let mut out = Vec::new();
        for i in ids {
            let Some((dt, cam)) = tx.query_row("SELECT capture_dt, capture_dt_camera FROM photos WHERE id=?", [i], |r| Ok((r.get::<_, Option<String>>(0)?, r.get::<_, Option<String>>(1)?))).optional()? else { continue };
            let (new, keep) = match shift {
                Some(s) => {
                    let Some(dt) = dt else { continue };
                    let Some(t) = dt.get(..19).and_then(|d| chrono::NaiveDateTime::parse_from_str(d, F).ok()).and_then(|t| t.checked_add_signed(chrono::Duration::seconds(s))) else { continue };
                    let new = t.format(F).to_string();
                    let cam = cam.unwrap_or(dt);
                    let keep = (new != cam).then_some(cam);
                    (new, keep)
                }
                None => match cam {
                    Some(c) => (c, None),
                    None => continue,
                },
            };
            tx.execute("UPDATE photos SET capture_dt=?, capture_dt_camera=? WHERE id=?", params![new, keep, i])?;
            out.push(i.clone());
        }
        tx.commit()?;
        Ok(out)
    }

    pub fn summary(&self) -> Res<Value> {
        const COLS: [(&str, &str); 12] = [
            ("all_items", "vis"),
            ("camera", "vis AND source='camera'"),
            ("pictures", "vis AND source='pictures'"),
            ("raw", "vis AND kind='raw'"),
            ("images", "vis AND kind='image'"),
            ("screenshots", "vis AND kind='screenshot'"),
            ("videos", "vis AND kind='video'"),
            ("favorites", "vis AND favorite=1"),
            ("rejected", "vis AND rating<0"),
            ("with_location", "vis AND gps_lat IS NOT NULL"),
            ("hidden", "missing_since IS NULL AND deleted_at IS NULL AND pair_id IS NULL AND hidden=1"),
            ("deleted", "deleted_at IS NOT NULL"),
        ];
        let sums = COLS.map(|(_, e)| format!("COALESCE(SUM({e}),0)")).join(", ");
        let c = self.db.conn()?;
        let mut o = c.query_row(
            &format!("SELECT {sums} FROM (SELECT *, (missing_since IS NULL AND deleted_at IS NULL AND hidden=0 AND pair_id IS NULL) AS vis FROM photos)"),
            [],
            |r| COLS.iter().enumerate().map(|(i, (k, _))| Ok((k.to_string(), json!(r.get::<_, i64>(i)?)))).collect::<rusqlite::Result<serde_json::Map<_, _>>>(),
        )?;
        let one = |q: &str| c.query_row(q, [], |r| r.get::<_, i64>(0));
        o.insert("edited".into(), json!(one("SELECT COUNT(*) FROM saved_edits e JOIN photos p ON p.id=e.photo_id WHERE p.missing_since IS NULL AND p.deleted_at IS NULL AND p.hidden=0")?));
        o.insert("duplicate_groups".into(), json!(one("SELECT COUNT(*) FROM (SELECT 1 FROM photos WHERE content_hash IS NOT NULL AND missing_since IS NULL AND deleted_at IS NULL GROUP BY content_hash HAVING COUNT(*)>1)")?));
        drop(c);
        Ok(json!({"counts": o, "head": events::head(self)?}))
    }

    pub fn duplicates(&self, limit: i64) -> Res<Value> {
        let c = self.db.conn()?;
        let g = c
            .prepare("SELECT content_hash, GROUP_CONCAT(id), COUNT(*) AS n FROM photos WHERE content_hash IS NOT NULL AND missing_since IS NULL AND deleted_at IS NULL GROUP BY content_hash HAVING n > 1 ORDER BY n DESC, content_hash LIMIT ?")?
            .query_map([limit], |r| Ok(json!({"hash": r.get::<_, String>(0)?, "photo_ids": r.get::<_, String>(1)?.split(',').collect::<Vec<_>>()})))?
            .collect::<Result<Vec<_>, _>>()?;
        Ok(json!({"groups": g}))
    }

    /// Folders under the library folder with how many photos lie directly in each.
    pub fn folders(&self) -> Res<Value> {
        let root = format!("{}/", self.root()?.display());
        let mut n: BTreeMap<String, i64> = BTreeMap::new();
        for p in self.db.conn()?.prepare("SELECT path FROM photos WHERE missing_since IS NULL")?.query_map([], |r| r.get::<_, String>(0))? {
            if let Some(rel) = p?.strip_prefix(&root) {
                *n.entry(rel.rsplit_once('/').map_or("", |x| x.0).to_string()).or_default() += 1;
            }
        }
        Ok(json!({"items": n.into_iter().map(|(p, c)| json!({"path": p, "count": c})).collect::<Vec<_>>()}))
    }
}

pub fn mtime(m: &std::fs::Metadata) -> f64 {
    m.modified().ok().and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok()).map_or(0.0, |d| d.as_secs() as f64 + d.subsec_nanos() as f64 * 1e-9)
}

#[allow(clippy::too_many_arguments)]
fn insert(c: &Connection, p: &Path, kind: &str, source: &str, mt: f64, len: u64, m: &media::Meta, hash: Option<&str>) -> rusqlite::Result<String> {
    let path = p.to_string_lossy();
    // The scan and an import may meet at the same file.
    if let Some(id) = c.query_row("SELECT id FROM photos WHERE path=?", [&path], |r| r.get(0)).optional()? {
        return Ok(id);
    }
    // The id of this path may have moved away with the photo that was here before.
    let mut id = photo_id(p);
    let mut n = 1;
    while c.prepare_cached("SELECT 1 FROM photos WHERE id=?")?.exists([&id])? {
        n += 1;
        id = crate::recipe::sha_hex(format!("{path}#{n}").as_bytes())[..16].to_string();
    }
    let t = now();
    c.execute(
        "INSERT INTO photos(id, path, filename, mtime, size, width, height, camera, capture_dt, orientation, exif_checked_at, indexed_at, content_hash, kind, source, mime, duration, lens, focal_mm, fnumber, exposure, iso, gps_lat, gps_lon, meta_checked_at) \
         VALUES(?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?)",
        params![
            id, p.to_string_lossy(), p.file_name().unwrap_or_default().to_string_lossy(), mt, len as i64, m.size.map(|s| s.0), m.size.map(|s| s.1), m.camera, m.capture_dt, m.orientation,
            t, t, hash, kind, source, media::mime(p), m.duration, m.lens, m.focal_mm, m.fnumber, m.exposure, m.iso, m.gps.map(|g| g.0), m.gps.map(|g| g.1), t
        ],
    )?;
    Ok(id)
}

/// A `<stem>-NR*.dng` beside its RAW is that photo's denoised copy, also after a move.
fn relink_clone(c: &Connection, p: &Path, id: &str) -> rusqlite::Result<()> {
    let stem = p.file_stem().unwrap_or_default().to_string_lossy();
    let Some((base, tail)) = stem.rsplit_once("-NR") else { return Ok(()) };
    if base.is_empty() || !tail.bytes().all(|b| b.is_ascii_digit()) {
        return Ok(());
    }
    let pre = format!("{}/{base}.", p.parent().unwrap_or(Path::new("")).display());
    let src: Option<String> = c.query_row("SELECT id FROM photos WHERE kind='raw' AND substr(path,1,length(?1))=?1 AND id<>?2 LIMIT 1", params![pre, id], |r| r.get(0)).optional()?;
    if let Some(s) = src {
        c.execute("UPDATE photos SET derived_from=? WHERE id=? AND derived_from IS NULL", params![s, id])?;
    }
    Ok(())
}

/// The JPEG or HEIC beside a RAW of the same name is one item with it.
fn pair_jpegs(c: &Connection) -> rusqlite::Result<()> {
    let rows: Vec<(String, String, bool, Option<String>)> = c
        .prepare("SELECT id, path, kind='raw', pair_id FROM photos WHERE missing_since IS NULL AND deleted_at IS NULL AND (kind='raw' OR mime IN ('image/jpeg','image/heic'))")?
        .query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)))?
        .collect::<Result<_, _>>()?;
    let key = |p: &str| {
        let (dir, name) = p.rsplit_once('/').unwrap_or(("", p));
        format!("{dir}/{}", name.rsplit_once('.').map_or(name, |x| x.0).to_lowercase())
    };
    let raws: HashMap<String, &String> = rows.iter().filter(|r| r.2 && !r.1.to_lowercase().ends_with(".dng")).map(|r| (key(&r.1), &r.0)).collect();
    for (id, path, raw, pair) in &rows {
        let want = raws.get(&key(path)).copied();
        if !raw && want != pair.as_ref() {
            c.execute("UPDATE photos SET pair_id=?1, source=CASE WHEN ?1 IS NOT NULL THEN 'camera' ELSE source END WHERE id=?2", params![want, id])?;
        }
    }
    Ok(())
}
