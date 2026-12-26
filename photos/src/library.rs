//! The library as Photos holds it: every item Photoshopper3000 knows (both libraries, hidden,
//! rejected, RAW+JPEG twins, Recently Deleted), newest first, plus the change-log position it
//! is current to. Views (Favourites, Screenshots, Camera only …) are filtered from it here,
//! so switching is instant and needs no request.
//!
//! A copy is kept in ~/.cache/lumen-photos/library.json: the window shows the library at once
//! on the next start, then catches up from the change log. It is only a cache: deleting it
//! costs one full fetch.

use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::path::PathBuf;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct Item {
    pub id: String,
    #[serde(default)]
    pub filename: String,
    /// Display size (orientation, rotation and crop applied).
    #[serde(default)]
    pub w: Option<u32>,
    #[serde(default)]
    pub h: Option<u32>,
    /// "YYYY:MM:DD HH:MM:SS", local time.
    #[serde(default)]
    pub capture_dt: Option<String>,
    /// The camera's date, when the date was adjusted (Adjust Date & Time).
    #[serde(default)]
    pub capture_dt_camera: Option<String>,
    #[serde(default)]
    pub camera: Option<String>,
    #[serde(default)]
    pub rating: i32,
    #[serde(default)]
    pub has_edit: bool,
    /// The edit's film stock, if it uses the film simulation.
    #[serde(default)]
    pub film: Option<String>,
    #[serde(default)]
    pub edited_at: Option<f64>,
    #[serde(default = "raw")]
    pub kind: String,
    #[serde(default = "camera")]
    pub source: String,
    #[serde(default)]
    pub duration: Option<f64>,
    #[serde(default)]
    pub pair_id: Option<String>,
    #[serde(default)]
    pub favorite: bool,
    #[serde(default)]
    pub hidden: bool,
    #[serde(default)]
    pub deleted_at: Option<f64>,
    #[serde(default)]
    pub path: Option<String>,
    #[serde(default)]
    pub mime: Option<String>,
    #[serde(default)]
    pub lens: Option<String>,
    #[serde(default)]
    pub focal_mm: Option<f64>,
    #[serde(default)]
    pub fnumber: Option<f64>,
    /// Seconds. P3K sends the EXIF text ("1/160", "2.5"); numbers are read too.
    #[serde(default, deserialize_with = "seconds")]
    pub exposure: Option<f64>,
    #[serde(default)]
    pub iso: Option<i64>,
    /// [lat, lon].
    #[serde(default)]
    pub gps: Option<[f64; 2]>,
    #[serde(default)]
    pub caption: Option<String>,
    #[serde(default)]
    pub keywords: Vec<String>,
}

/// An exposure time: a number, or text like "1/160" or "2.5" (anything else: none).
fn seconds<'de, D: serde::Deserializer<'de>>(d: D) -> Result<Option<f64>, D::Error> {
    let v = Option::<serde_json::Value>::deserialize(d)?;
    Ok(match v {
        Some(serde_json::Value::Number(n)) => n.as_f64(),
        Some(serde_json::Value::String(s)) => {
            let s = s.trim().trim_end_matches('s').trim();
            match s.split_once('/') {
                Some((a, b)) => match (a.trim().parse::<f64>(), b.trim().parse::<f64>()) {
                    (Ok(a), Ok(b)) if b != 0.0 => Some(a / b),
                    _ => None,
                },
                None => s.parse().ok(),
            }
        }
        _ => None,
    }
    .filter(|x: &f64| x.is_finite() && *x > 0.0))
}

fn raw() -> String {
    "raw".into()
}
fn camera() -> String {
    "camera".into()
}

impl Item {
    /// Width / height for layout; square until the server knows the size.
    pub fn aspect(&self) -> f32 {
        match (self.w, self.h) {
            (Some(w), Some(h)) if w > 0 && h > 0 => (w as f32 / h as f32).clamp(0.25, 4.0),
            _ => 1.0,
        }
    }
    pub fn is_raw(&self) -> bool {
        self.kind == "raw"
    }
    pub fn is_video(&self) -> bool {
        self.kind == "video"
    }
    /// "YYYY:MM:DD" or "" when the date is unknown.
    pub fn day_key(&self) -> &str {
        self.capture_dt.as_deref().map(|d| d.get(..10).unwrap_or("")).unwrap_or("")
    }
    pub fn month_key(&self) -> &str {
        self.capture_dt.as_deref().map(|d| d.get(..7).unwrap_or("")).unwrap_or("")
    }
    pub fn year_key(&self) -> &str {
        self.capture_dt.as_deref().map(|d| d.get(..4).unwrap_or("")).unwrap_or("")
    }
    fn sort_key(&self) -> (&str, &str) {
        (self.capture_dt.as_deref().unwrap_or(""), self.id.as_str())
    }
}

/// The sidebar's collections.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum Scope {
    Library,
    Favorites,
    Videos,
    Screenshots,
    Raw,
    Edited,
    Rejected,
    Hidden,
    Deleted,
    /// Exact copies (same content), grouped.
    Duplicates,
    /// The last import batches (card or upload), one section each.
    Imported,
    /// Photos without a rating yet.
    ToSort,
    /// Every album, as covers (`albums.rs`); holds no photos itself.
    Albums,
    /// A Photoshopper album (can feed a published gallery).
    Album(i64),
    /// A folder on disk and everything below it (`folder_key` of its path).
    Folder(u64),
    /// A free board (photos from anywhere laid out on a canvas).
    Board(i64),
}

impl Scope {
    pub const ALL: [Scope; 9] = [
        Scope::Library,
        Scope::Favorites,
        Scope::Videos,
        Scope::Screenshots,
        Scope::Raw,
        Scope::Edited,
        Scope::Rejected,
        Scope::Hidden,
        Scope::Deleted,
    ];
    pub fn name(self) -> &'static str {
        match self {
            Scope::Library => "Library",
            Scope::Favorites => "Favourites",
            Scope::Videos => "Videos",
            Scope::Screenshots => "Screenshots",
            Scope::Raw => "RAW",
            Scope::Edited => "Edited",
            Scope::Rejected => "Rejected",
            Scope::Hidden => "Hidden",
            Scope::Deleted => "Recently Deleted",
            Scope::Duplicates => "Duplicates",
            Scope::Imported => "Recently Imported",
            Scope::ToSort => "To Sort",
            Scope::Albums => "Albums",
            Scope::Album(_) => "Album",
            Scope::Folder(_) => "Folder",
            Scope::Board(_) => "Board",
        }
    }
    pub fn symbol(self) -> &'static str {
        match self {
            Scope::Library => "emblem-photos",
            Scope::Favorites => "emblem-favorite",
            Scope::Videos => "camera-video",
            Scope::Screenshots => "screenshot-recorded",
            Scope::Raw => "camera-photo",
            Scope::Edited => "document-edit",
            Scope::Rejected => "window-close",
            Scope::Hidden => "view-conceal",
            Scope::Deleted => "user-trash",
            Scope::Duplicates => "edit-copy",
            Scope::Imported => "folder-download",
            Scope::ToSort => "view-list",
            Scope::Albums => "view-grid",
            Scope::Album(_) => "folder-pictures",
            Scope::Folder(_) => "folder",
            Scope::Board(_) => "board-frame",
        }
    }
}

/// The two libraries (and both).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
pub enum Source {
    #[default]
    All,
    Camera,
    Pictures,
}

impl Source {
    fn admits(self, it: &Item) -> bool {
        match self {
            Source::All => true,
            Source::Camera => it.source == "camera",
            Source::Pictures => it.source == "pictures",
        }
    }
}

impl Scope {
    pub fn admits(self, it: &Item) -> bool {
        if self == Scope::Albums {
            return false;
        }
        // Membership collections: everything still in the library (shown with its marks).
        if matches!(self, Scope::Album(_) | Scope::Folder(_) | Scope::Board(_) | Scope::Duplicates | Scope::Imported) {
            return it.deleted_at.is_none() && (it.pair_id.is_none() || self == Scope::Duplicates) && (!it.hidden || self == Scope::Duplicates);
        }
        if self == Scope::Deleted {
            return it.deleted_at.is_some();
        }
        if it.deleted_at.is_some() || it.pair_id.is_some() {
            return false;
        }
        if self == Scope::Hidden {
            return it.hidden;
        }
        if it.hidden {
            return false;
        }
        if self == Scope::Rejected {
            return it.rating < 0;
        }
        if it.rating < 0 {
            return false;
        }
        match self {
            Scope::Library => true,
            Scope::Favorites => it.favorite,
            Scope::ToSort => it.rating == 0,
            Scope::Videos => it.kind == "video",
            Scope::Screenshots => it.kind == "screenshot",
            Scope::Raw => it.kind == "raw",
            Scope::Edited => it.has_edit,
            _ => unreachable!(),
        }
    }
}

/// One row of the Folders section.
#[derive(Debug, Clone, PartialEq)]
pub struct FolderNode {
    pub key: u64,
    /// Absolute, without a trailing slash.
    pub path: String,
    pub name: String,
    /// 0 = directly below the shared root.
    pub depth: usize,
    pub count: usize,
    pub has_children: bool,
    pub parent: Option<u64>,
}

/// A folder's stable id (FNV-1a of its path): the same folder keeps it when others come and go.
pub fn folder_key(path: &str) -> u64 {
    path.bytes().fold(0xcbf2_9ce4_8422_2325u64, |h, b| (h ^ b as u64).wrapping_mul(0x0100_0000_01b3))
}

fn in_dir(path: &str, dir: &str) -> bool {
    path.len() > dir.len() + 1 && path.starts_with(dir) && path.as_bytes()[dir.len()] == b'/'
}

fn leaf(dir: &str) -> &str {
    dir.rsplit_once('/').map(|(_, l)| l).unwrap_or(dir)
}

/// Case-insensitive, with runs of digits compared as numbers.
pub fn natural(a: &str, b: &str) -> std::cmp::Ordering {
    let (mut x, mut y) = (a.chars().peekable(), b.chars().peekable());
    loop {
        match (x.peek().copied(), y.peek().copied()) {
            (None, None) => return a.cmp(b),
            (None, _) => return std::cmp::Ordering::Less,
            (_, None) => return std::cmp::Ordering::Greater,
            (Some(c), Some(d)) if c.is_ascii_digit() && d.is_ascii_digit() => {
                let take = |it: &mut std::iter::Peekable<std::str::Chars>| {
                    let mut s = String::new();
                    while let Some(c) = it.peek().copied().filter(|c| c.is_ascii_digit()) {
                        s.push(c);
                        it.next();
                    }
                    s
                };
                let (m, n) = (take(&mut x), take(&mut y));
                let (m, n) = (m.trim_start_matches('0'), n.trim_start_matches('0'));
                let o = m.len().cmp(&n.len()).then_with(|| m.cmp(n));
                if o != std::cmp::Ordering::Equal {
                    return o;
                }
            }
            (Some(c), Some(d)) => {
                let o = c.to_lowercase().cmp(d.to_lowercase());
                if o != std::cmp::Ordering::Equal {
                    return o;
                }
                x.next();
                y.next();
            }
        }
    }
}

#[derive(Default, Serialize, Deserialize)]
pub struct Library {
    /// Newest first (capture date, then id), as the server sorts.
    pub items: Vec<Item>,
    /// The change-log seq this copy is current to.
    pub head: i64,
    /// The engine's mark of the library this is a copy of.
    pub id: i64,
    #[serde(skip)]
    index: HashMap<String, usize>,
}

/// What applying changes needs from the server afterwards.
#[derive(Debug, Default, PartialEq)]
pub struct Followup {
    /// Items to (re)fetch: added, back, updated.
    pub fetch: Vec<String>,
    /// The log can't be followed (a `resync`): fetch everything again.
    pub resync: bool,
}

impl Library {
    pub fn new(mut items: Vec<Item>, head: i64) -> Library {
        sort(&mut items);
        let mut l = Library { items, head, id: 0, index: HashMap::new() };
        l.reindex();
        l
    }

    fn reindex(&mut self) {
        self.index = self.items.iter().enumerate().map(|(i, it)| (it.id.clone(), i)).collect();
    }

    /// The library index of a photo.
    pub fn index_of(&self, id: &str) -> Option<usize> {
        self.index.get(id).copied()
    }

    pub fn get(&self, id: &str) -> Option<&Item> {
        self.index.get(id).map(|&i| &self.items[i])
    }

    fn get_mut(&mut self, id: &str) -> Option<&mut Item> {
        let i = *self.index.get(id)?;
        self.items.get_mut(i)
    }

    /// Indices of the items a collection shows, in library order.
    pub fn view(&self, scope: Scope, source: Source) -> Vec<usize> {
        self.items
            .iter()
            .enumerate()
            .filter(|(_, it)| scope.admits(it) && (scope == Scope::Deleted || source.admits(it)))
            .map(|(i, _)| i)
            .collect()
    }

    /// The members of an album (library order: newest first) or of duplicate groups
    /// (`keep_order`: as given, so copies sit together).
    pub fn view_members(&self, scope: Scope, members: &[String], keep_order: bool, source: Source) -> Vec<usize> {
        let ok = |i: &usize| {
            let it = &self.items[*i];
            scope.admits(it) && source.admits(it)
        };
        if keep_order {
            return members.iter().filter_map(|id| self.index.get(id).copied()).filter(ok).collect();
        }
        let mut v: Vec<usize> = members.iter().filter_map(|id| self.index.get(id).copied()).filter(ok).collect();
        v.sort_unstable();
        v.dedup();
        v
    }

    /// What a folder shows: every item at or below `dir` (library order).
    pub fn view_folder(&self, scope: Scope, dir: &str, source: Source) -> Vec<usize> {
        self.items
            .iter()
            .enumerate()
            .filter(|(_, it)| scope.admits(it) && source.admits(it) && it.path.as_deref().is_some_and(|p| in_dir(p, dir)))
            .map(|(i, _)| i)
            .collect()
    }

    /// The folders the library's files are in, as a tree below the folder they all share,
    /// depth first, names in natural order ("2" before "10"). Counts include subfolders and
    /// follow `source`; folders whose photos are all hidden or deleted are left out.
    pub fn folders(&self, source: Source) -> Vec<FolderNode> {
        let probe = Scope::Folder(0);
        let dirs: Vec<&str> = self
            .items
            .iter()
            .filter(|it| probe.admits(it) && source.admits(it))
            .filter_map(|it| it.path.as_deref().and_then(|p| p.rsplit_once('/')).map(|(d, _)| d))
            .collect();
        let Some(first) = dirs.first() else { return Vec::new() };
        // the deepest folder every file is in
        let mut root: Vec<&str> = first.split('/').collect();
        for d in &dirs[1..] {
            let n = root.iter().zip(d.split('/')).take_while(|(a, b)| *a == b).count();
            root.truncate(n);
        }
        let root = root.join("/");
        let mut count: HashMap<&str, usize> = HashMap::new();
        for d in &dirs {
            let mut cur: &str = d;
            while cur.len() > root.len() {
                *count.entry(cur).or_default() += 1;
                match cur.rsplit_once('/') {
                    Some((up, _)) => cur = up,
                    None => break,
                }
            }
        }
        let mut children: HashMap<&str, Vec<&str>> = HashMap::new();
        for d in count.keys() {
            let up = d.rsplit_once('/').map(|(u, _)| u).unwrap_or("");
            children.entry(if up.len() <= root.len() { root.as_str() } else { up }).or_default().push(d);
        }
        for v in children.values_mut() {
            v.sort_by(|a, b| natural(leaf(a), leaf(b)));
        }
        let mut out = Vec::new();
        let mut stack: Vec<(&str, usize, Option<u64>)> = children.get(root.as_str()).map(|v| v.iter().rev().map(|d| (*d, 0, None)).collect()).unwrap_or_default();
        while let Some((d, depth, parent)) = stack.pop() {
            let key = folder_key(d);
            let kids = children.get(d);
            out.push(FolderNode { key, path: d.to_string(), name: leaf(d).to_string(), depth, count: count[d], has_children: kids.is_some(), parent });
            if let Some(k) = kids {
                stack.extend(k.iter().rev().map(|c| (*c, depth + 1, Some(key))));
            }
        }
        out
    }

    pub fn count(&self, scope: Scope, source: Source) -> usize {
        self.items.iter().filter(|it| scope.admits(it) && (scope == Scope::Deleted || source.admits(it))).count()
    }

    /// Changes one item in place (a local echo of a write).
    pub fn edit(&mut self, id: &str, f: impl FnOnce(&mut Item)) {
        if let Some(it) = self.get_mut(id) {
            f(it);
        }
    }

    /// Adds or replaces items (a fetch after photo_add / update), keeping the order.
    pub fn upsert(&mut self, new: Vec<Item>) {
        if new.is_empty() {
            return;
        }
        for it in new {
            match self.index.get(&it.id) {
                Some(&i) => self.items[i] = it,
                None => self.items.push(it),
            }
        }
        sort(&mut self.items);
        self.reindex();
    }

    pub fn remove(&mut self, ids: &[String]) {
        if ids.is_empty() {
            return;
        }
        let gone: std::collections::HashSet<&str> = ids.iter().map(|s| s.as_str()).collect();
        self.items.retain(|it| !gone.contains(it.id.as_str()));
        self.reindex();
    }

    /// Applies change-log rows (oldest first). Rows that only name a photo (added, back,
    /// updated) are returned for fetching; edits to fields are applied in place.
    pub fn apply(&mut self, rows: &[serde_json::Value]) -> Followup {
        let mut out = Followup::default();
        let mut removed = Vec::new();
        for r in rows {
            let seq = r["seq"].as_i64().unwrap_or(0);
            if seq > self.head {
                self.head = seq;
            }
            let kind = r["kind"].as_str().unwrap_or("");
            let Some(pid) = r["photo_id"].as_str().map(str::to_string) else { continue };
            let p = &r["payload"];
            match kind {
                "photo_add" | "photo_back" | "photo_update" | "restore" => out.fetch.push(pid),
                "photo_missing" | "photo_remove" => removed.push(pid),
                _ => {
                    let Some(it) = self.get_mut(&pid) else {
                        // A change to something we don't hold yet: fetch it.
                        if matches!(kind, "rating" | "flag" | "edit" | "edit_delete" | "trash" | "meta") {
                            out.fetch.push(pid);
                        }
                        continue;
                    };
                    match kind {
                        "rating" => it.rating = p["rating"].as_i64().unwrap_or(0) as i32,
                        "flag" => {
                            if let Some(f) = p["favorite"].as_bool() {
                                it.favorite = f;
                            }
                            if let Some(h) = p["hidden"].as_bool() {
                                it.hidden = h;
                            }
                        }
                        // The display size can change with a crop: fetch the row too.
                        "edit" => {
                            it.has_edit = true;
                            it.edited_at = p["updated_at"].as_f64().or(r["ts"].as_f64());
                            out.fetch.push(pid);
                        }
                        "edit_delete" => {
                            it.has_edit = false;
                            it.edited_at = None;
                            out.fetch.push(pid);
                        }
                        "trash" => it.deleted_at = p["deleted_at"].as_f64().or(r["ts"].as_f64()),
                        // Caption / keywords: the row says what each photo has now.
                        "meta" => out.fetch.push(pid),
                        _ => {}
                    }
                }
            }
        }
        // A photo removed and then added again in the same batch is a fetch, not a removal.
        removed.retain(|id| !out.fetch.contains(id));
        self.remove(&removed);
        out.fetch.sort();
        out.fetch.dedup();
        out
    }

    // ---------------------------------------------------------------- cache file

    pub fn cache_path() -> Option<PathBuf> {
        Some(dirs::cache_dir()?.join("lumen-photos").join("library.json"))
    }

    pub fn load_cache(server: &str) -> Option<Library> {
        let path = Self::cache_path()?;
        // The engine keeps its change log for 90 days: an older copy can't catch up.
        if path.metadata().ok()?.modified().ok()?.elapsed().is_ok_and(|a| a.as_secs() > 80 * 86400) {
            return None;
        }
        let s = std::fs::read(path).ok()?;
        let c: CacheFile = serde_json::from_slice(&s).ok()?;
        (c.version == CACHE_VERSION && c.server == server).then(|| Library { id: c.id, ..Library::new(c.items, c.head) })
    }

    /// Writes the copy (call off the UI thread: ~5 MB for 13 000 photos).
    pub fn save_cache(items: Vec<Item>, head: i64, id: i64, server: &str) -> std::io::Result<()> {
        let Some(path) = Self::cache_path() else { return Ok(()) };
        if let Some(d) = path.parent() {
            std::fs::create_dir_all(d)?;
        }
        let tmp = path.with_extension("part");
        let c = CacheFile { version: CACHE_VERSION, server: server.to_string(), id, head, items };
        std::fs::write(&tmp, serde_json::to_vec(&c).map_err(std::io::Error::other)?)?;
        std::fs::rename(tmp, path)
    }
}

const CACHE_VERSION: u32 = 4; // 4: items carry `film`

#[derive(Serialize, Deserialize)]
struct CacheFile {
    version: u32,
    /// Which server the copy came from (a scratch server must not overwrite the real one).
    server: String,
    #[serde(default)]
    id: i64,
    head: i64,
    items: Vec<Item>,
}

fn sort(items: &mut [Item]) {
    items.sort_by(|a, b| b.sort_key().cmp(&a.sort_key()));
}

// -------------------------------------------------------------------- dates

/// "Wednesday, 10 December 2026" (today/yesterday by name) for a "YYYY:MM:DD" key.
pub fn day_title(key: &str, today: chrono::NaiveDate) -> String {
    let Some(d) = parse_day(key) else { return "No Date".into() };
    if d == today {
        return "Today".into();
    }
    if Some(d) == today.pred_opt() {
        return "Yesterday".into();
    }
    if d.year() == today.year() {
        d.format("%A, %-d %B").to_string()
    } else {
        d.format("%A, %-d %B %Y").to_string()
    }
}

/// "December 2026" for a "YYYY:MM" key.
pub fn month_title(key: &str) -> String {
    parse_day(&format!("{key}:01")).map(|d| d.format("%B %Y").to_string()).unwrap_or_else(|| "No Date".into())
}

fn parse_day(key: &str) -> Option<chrono::NaiveDate> {
    chrono::NaiveDate::parse_from_str(key.get(..10)?, "%Y:%m:%d").ok()
}

use chrono::Datelike;

/// "1/250 s", "2.5 s" for an exposure time.
pub fn exposure_label(secs: f64) -> String {
    if secs <= 0.0 {
        return String::new();
    }
    if secs < 0.4 {
        format!("1/{} s", (1.0 / secs).round() as u64)
    } else {
        format!("{} s", (secs * 10.0).round() / 10.0)
    }
}

/// The camera line of the info pane: "ƒ/2.8 · 1/250 s · ISO 800 · 35 mm".
pub fn exposure_line(it: &Item) -> String {
    let mut parts = Vec::new();
    if let Some(f) = it.fnumber.filter(|f| *f > 0.0) {
        parts.push(format!("ƒ/{}", (f * 10.0).round() / 10.0));
    }
    if let Some(e) = it.exposure {
        parts.push(exposure_label(e));
    }
    if let Some(i) = it.iso.filter(|i| *i > 0) {
        parts.push(format!("ISO {i}"));
    }
    if let Some(f) = it.focal_mm.filter(|f| *f > 0.0) {
        parts.push(format!("{} mm", f.round() as i64));
    }
    parts.join(" · ")
}

/// "Wednesday, 10 December 2026 · 14:03" for a capture time.
pub fn when_label(dt: Option<&str>) -> String {
    let Some(dt) = dt else { return "No Date".into() };
    match chrono::NaiveDateTime::parse_from_str(dt.get(..19).unwrap_or(dt), "%Y:%m:%d %H:%M:%S") {
        Ok(t) => t.format("%A, %-d %B %Y · %H:%M").to_string(),
        Err(_) => dt.to_string(),
    }
}

/// "0:42" / "1:02:03" for a video's length.
pub fn duration_label(secs: f64) -> String {
    let s = secs.round().max(0.0) as u64;
    if s >= 3600 {
        format!("{}:{:02}:{:02}", s / 3600, s / 60 % 60, s % 60)
    } else {
        format!("{}:{:02}", s / 60, s % 60)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn exposure_text() {
        let e = |j: &str| serde_json::from_str::<Item>(&format!(r#"{{"id":"a","exposure":{j}}}"#)).unwrap().exposure;
        assert_eq!(e(r#""1/160""#), Some(1.0 / 160.0));
        assert_eq!(e(r#""2.5""#), Some(2.5));
        assert_eq!(e("0.004"), Some(0.004));
        assert_eq!(e("null"), None);
        assert_eq!(e(r#""n/a""#), None);
    }
    use serde_json::json;

    pub fn item(id: &str, dt: &str) -> Item {
        serde_json::from_value(json!({"id": id, "capture_dt": dt, "kind": "image", "source": "pictures"})).unwrap()
    }

    #[test]
    fn sorted_newest_first_and_views() {
        let mut a = item("a", "2026:01:01 10:00:00");
        a.favorite = true;
        let mut b = item("b", "2026:03:01 10:00:00");
        b.kind = "raw".into();
        b.source = "camera".into();
        let mut c = item("c", "2026:02:01 10:00:00");
        c.hidden = true;
        let mut d = item("d", "2026:02:02 10:00:00");
        d.pair_id = Some("b".into());
        let mut e = item("e", "2026:02:03 10:00:00");
        e.deleted_at = Some(1.0);
        let mut f = item("f", "2026:02:04 10:00:00");
        f.rating = -1;
        let l = Library::new(vec![a, b, c, d, e, f], 0);
        let ids = |v: Vec<usize>| v.into_iter().map(|i| l.items[i].id.clone()).collect::<Vec<_>>();
        assert_eq!(ids(l.view(Scope::Library, Source::All)), ["b", "a"]);
        assert_eq!(ids(l.view(Scope::Library, Source::Pictures)), ["a"]);
        assert_eq!(ids(l.view(Scope::Favorites, Source::All)), ["a"]);
        assert_eq!(ids(l.view(Scope::Hidden, Source::All)), ["c"]);
        assert_eq!(ids(l.view(Scope::Deleted, Source::Camera)), ["e"]);
        assert_eq!(ids(l.view(Scope::Rejected, Source::All)), ["f"]);
        assert_eq!(ids(l.view(Scope::Raw, Source::All)), ["b"]);
    }

    #[test]
    fn apply_changes() {
        let mut l = Library::new(vec![item("a", "2026:01:01 10:00:00"), item("b", "2026:01:02 10:00:00")], 3);
        let f = l.apply(&[
            json!({"seq": 4, "kind": "rating", "photo_id": "a", "payload": {"rating": 4}}),
            json!({"seq": 5, "kind": "flag", "photo_id": "a", "payload": {"favorite": true}}),
            json!({"seq": 6, "kind": "trash", "photo_id": "b", "payload": {"deleted_at": 9.0}}),
            json!({"seq": 7, "kind": "photo_add", "photo_id": "z", "payload": {}}),
            json!({"seq": 8, "kind": "photo_remove", "photo_id": "a", "payload": {}}),
            json!({"seq": 9, "kind": "album_add", "photo_id": "b", "album_id": 1, "payload": {}}),
        ]);
        assert_eq!(l.head, 9);
        assert_eq!(f.fetch, ["z"]);
        assert!(l.get("a").is_none());
        assert_eq!(l.get("b").unwrap().deleted_at, Some(9.0));
        l.upsert(vec![item("z", "2027:01:01 00:00:00")]);
        assert_eq!(l.items[0].id, "z");
    }

    #[test]
    fn titles() {
        let today = chrono::NaiveDate::from_ymd_opt(2026, 12, 10).unwrap();
        assert_eq!(day_title("2026:12:10", today), "Today");
        assert_eq!(day_title("2026:12:09", today), "Yesterday");
        assert_eq!(day_title("2026:08:14", today), "Friday, 14 August");
        assert_eq!(day_title("2025:08:14", today), "Thursday, 14 August 2025");
        assert_eq!(day_title("", today), "No Date");
        assert_eq!(month_title("2026:12"), "December 2026");
        assert_eq!(duration_label(62.4), "1:02");
        assert_eq!(duration_label(3723.0), "1:02:03");
        assert_eq!(exposure_label(0.004), "1/250 s");
        assert_eq!(exposure_label(2.5), "2.5 s");
        assert_eq!(when_label(Some("2026:12:10 14:03:00")), "Thursday, 10 December 2026 · 14:03");
    }

    #[test]
    fn folder_tree_and_view() {
        let at = |id: &str, path: &str| {
            let mut it = item(id, "2026:01:01 00:00:00");
            it.path = Some(path.into());
            it
        };
        let mut hidden = at("h", "/p/Hidden/x.jpg");
        hidden.hidden = true;
        let lib = Library::new(
            vec![
                at("a", "/p/M/10/a.arw"),
                at("b", "/p/M/2/b.arw"),
                at("c", "/p/M/2/c.arw"),
                at("d", "/p/alpha/d.jpg"),
                at("e", "/p/root.jpg"),
                hidden,
            ],
            1,
        );
        let f = lib.folders(Source::All);
        let rows: Vec<(String, usize, usize)> = f.iter().map(|n| (n.name.clone(), n.depth, n.count)).collect();
        // below the shared root /p, natural order, counts include subfolders, hidden left out
        assert_eq!(rows, vec![("alpha".into(), 0, 1), ("M".into(), 0, 3), ("2".into(), 1, 2), ("10".into(), 1, 1)]);
        assert_eq!(f[2].parent, Some(folder_key("/p/M")));
        assert!(f[1].has_children && !f[2].has_children);
        let ids = |v: Vec<usize>| v.iter().map(|&i| lib.items[i].id.clone()).collect::<Vec<_>>();
        let mut m = ids(lib.view_folder(Scope::Folder(0), "/p/M", Source::All));
        m.sort();
        assert_eq!(m, vec!["a", "b", "c"]);
        // "/p/M" must not match "/p/Mx…"
        assert!(lib.view_folder(Scope::Folder(0), "/p/al", Source::All).is_empty());
    }
}
