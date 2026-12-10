//! The Storage page's disk analyzer: a parallel walk of one file system (rayon, one task per
//! folder) into a size tree, and a squarified treemap of it (WinDirStat's picture: every file a
//! tile, its area its size, its colour its kind).
//!
//! Sizes are what files take on disk (allocated blocks, so sparse files and compression count
//! as they really are); a file with several hard links counts once; other file systems
//! mounted inside (/proc, /run, other disks) are not entered. Each folder keeps its 48 biggest
//! files as tiles; the rest become one "smaller files" tile, so a home with millions of files
//! stays small in memory.

use rayon::prelude::*;
use std::collections::{HashMap, HashSet};
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering::Relaxed};
use std::sync::Mutex;
use std::time::{Duration, Instant};

const KEEP_FILES: usize = 48;
const TOP_FILES: usize = 60;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Dir,
    File,
    /// A folder's smaller files, together.
    Rest,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[repr(u8)]
pub enum Cat {
    Other,
    Images,
    Video,
    Audio,
    Archives,
    Documents,
    Code,
    Apps,
    Data,
}

impl Cat {
    pub fn name(self) -> &'static str {
        match self {
            Cat::Other => "Other",
            Cat::Images => "Images",
            Cat::Video => "Video",
            Cat::Audio => "Audio",
            Cat::Archives => "Archives & disk images",
            Cat::Documents => "Documents",
            Cat::Code => "Code & text",
            Cat::Apps => "Apps & libraries",
            Cat::Data => "Databases, caches & logs",
        }
    }
    pub fn color(self) -> u32 {
        match self {
            Cat::Other => 0x8e8e93,
            Cat::Images => 0x30d158,
            Cat::Video => 0xff375f,
            Cat::Audio => 0xff9f0a,
            Cat::Archives => 0xbf5af2,
            Cat::Documents => 0x0a84ff,
            Cat::Code => 0x40c8e0,
            Cat::Apps => 0xffd60a,
            Cat::Data => 0xac8e68,
        }
    }
    pub fn of(name: &str) -> Cat {
        let Some((_, ext)) = name.rsplit_once('.') else { return Cat::Other };
        if ext.len() > 8 {
            return Cat::Other;
        }
        match ext.to_ascii_lowercase().as_str() {
            "png" | "jpg" | "jpeg" | "gif" | "webp" | "svg" | "bmp" | "tif" | "tiff" | "heic" | "heif" | "avif" | "ico" | "arw" | "cr2" | "cr3" | "nef" | "dng" | "raf" | "orf" | "psd" | "xcf" | "kra" | "exr" | "hdr" => Cat::Images,
            "mp4" | "mkv" | "mov" | "webm" | "avi" | "m4v" | "wmv" | "flv" | "mts" | "m2ts" | "3gp" | "mpg" | "mpeg" => Cat::Video,
            "mp3" | "flac" | "wav" | "ogg" | "opus" | "m4a" | "aac" | "aiff" | "aif" | "wma" | "mid" | "alac" => Cat::Audio,
            "zip" | "tar" | "gz" | "tgz" | "xz" | "zst" | "bz2" | "7z" | "rar" | "iso" | "img" | "qcow2" | "vdi" | "vmdk" | "dmg" | "appimage" | "deb" | "rpm" | "pkg" | "jar" | "apk" | "ipa" | "squashfs" | "lz4" => Cat::Archives,
            "pdf" | "doc" | "docx" | "odt" | "xls" | "xlsx" | "ods" | "ppt" | "pptx" | "odp" | "epub" | "rtf" | "pages" | "key" | "numbers" | "md" | "tex" | "blend" | "kdenlive" | "vectorcraft" => Cat::Documents,
            "rs" | "c" | "h" | "cpp" | "hpp" | "cc" | "py" | "js" | "ts" | "tsx" | "jsx" | "java" | "kt" | "go" | "dart" | "swift" | "rb" | "php" | "cs" | "lua" | "sh" | "json" | "toml" | "yaml" | "yml" | "xml" | "html" | "css" | "scss" | "txt" | "csv" | "glsl" | "vsh" | "fsh" | "wgsl" | "svelte" | "vue" | "gradle" | "mcmeta" => Cat::Code,
            "so" | "a" | "o" | "rlib" | "rmeta" | "dll" | "exe" | "bin" | "class" | "wasm" | "dylib" | "node" | "pyc" | "ko" | "d" | "dill" | "msi" => Cat::Apps,
            "db" | "sqlite" | "sqlite3" | "log" | "cache" | "pack" | "idx" | "lock" | "dat" | "ldb" | "wal" | "journal" | "mca" | "nbt" | "pak" | "vpk" | "bundle" | "ccache" => Cat::Data,
            _ => Cat::Other,
        }
    }
}

#[derive(Clone, Debug)]
pub struct Node {
    pub name: Box<str>,
    pub kind: Kind,
    /// Bytes on disk, this and everything under it.
    pub size: u64,
    /// Files under it (a Rest node: how many it stands for).
    pub files: u64,
    /// The kind most of its bytes are (folders: their biggest share).
    pub cat: Cat,
    /// Biggest first.
    pub children: Vec<Node>,
}

impl Node {
    /// The node at `rel` (names from here), if it is still there.
    pub fn find(&self, rel: &Path) -> Option<&Node> {
        let mut n = self;
        for c in rel.components() {
            let name = c.as_os_str().to_str()?;
            n = n.children.iter().find(|x| &*x.name == name)?;
        }
        Some(n)
    }

    /// Takes the node at `rel` out (after it went to the trash), fixing sizes above it.
    pub fn remove(&mut self, rel: &Path) -> Option<Node> {
        let mut comps: Vec<&str> = rel.components().filter_map(|c| c.as_os_str().to_str()).collect();
        let last = comps.pop()?;
        fn walk<'a>(n: &mut Node, rest: &[&'a str], last: &str) -> Option<Node> {
            let gone = if let Some((first, more)) = rest.split_first() {
                let child = n.children.iter_mut().find(|x| &*x.name == *first)?;
                walk(child, more, last)?
            } else {
                let i = n.children.iter().position(|x| &*x.name == last)?;
                n.children.remove(i)
            };
            n.size = n.size.saturating_sub(gone.size);
            n.files = n.files.saturating_sub(if gone.kind == Kind::Dir { gone.files } else { gone.files.max(1) });
            Some(gone)
        }
        walk(self, &comps, last)
    }
}

/// What a scan counts while it runs (read by the page for its progress line).
#[derive(Default)]
pub struct Progress {
    pub files: AtomicU64,
    pub dirs: AtomicU64,
    pub bytes: AtomicU64,
    pub denied: AtomicU64,
    pub cancel: AtomicBool,
}

/// A folder worth cleaning: what made it (Cargo, npm…), where, how big.
#[derive(Clone, Debug)]
pub struct Junk {
    pub what: &'static str,
    pub rel: PathBuf,
    pub size: u64,
}

pub struct Scan {
    pub root: PathBuf,
    pub tree: Node,
    /// Bytes and files by extension, biggest first.
    pub exts: Vec<(String, u64, u64)>,
    pub cats: Vec<(Cat, u64)>,
    /// The biggest files: (path relative to the root, size).
    pub biggest: Vec<(PathBuf, u64)>,
    pub junk: Vec<Junk>,
    pub denied: u64,
    pub took: Duration,
    pub cancelled: bool,
    /// Bumped on every change (removals), for the treemap's cache.
    pub version: u64,
}

struct Ctx<'a> {
    dev: u64,
    root: &'a Path,
    prog: &'a Progress,
    links: Mutex<HashSet<(u64, u64)>>,
    exts: Mutex<HashMap<String, (u64, u64)>>,
    biggest: Mutex<Vec<(PathBuf, u64)>>,
    /// The smallest size in `biggest` once it is full (files under it skip the lock).
    floor: AtomicU64,
    junk: Mutex<Vec<Junk>>,
}

/// Walks `root` (one file system). Runs on rayon's pool; `prog.cancel` stops it early.
pub fn scan(root: &Path, prog: &Progress) -> Scan {
    let start = Instant::now();
    let dev = std::fs::metadata(root).map(|m| m.dev()).unwrap_or(0);
    let ctx = Ctx { dev, root, prog, links: Mutex::default(), exts: Mutex::default(), biggest: Mutex::default(), floor: AtomicU64::new(0), junk: Mutex::default() };
    let name = root.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| root.display().to_string());
    let tree = dir(root, name.into(), &ctx);
    let mut exts: Vec<(String, u64, u64)> = ctx.exts.into_inner().unwrap().into_iter().map(|(e, (b, n))| (e, b, n)).collect();
    exts.sort_by(|a, b| b.1.cmp(&a.1));
    let mut by_cat: HashMap<Cat, u64> = HashMap::new();
    for (e, b, _) in &exts {
        *by_cat.entry(Cat::of(&format!("x.{e}"))).or_default() += b;
    }
    let mut cats: Vec<(Cat, u64)> = by_cat.into_iter().collect();
    cats.sort_by(|a, b| b.1.cmp(&a.1));
    let mut biggest = ctx.biggest.into_inner().unwrap();
    biggest.sort_by(|a, b| b.1.cmp(&a.1));
    let mut junk = ctx.junk.into_inner().unwrap();
    // node_modules inside node_modules: the outer one is enough.
    junk.sort_by(|a, b| a.rel.cmp(&b.rel));
    let mut kept: Vec<Junk> = Vec::new();
    for j in junk {
        if !kept.last().is_some_and(|k| j.rel.starts_with(&k.rel)) {
            kept.push(j);
        }
    }
    let mut junk = kept;
    junk.sort_by(|a, b| b.size.cmp(&a.size));
    Scan {
        root: root.to_path_buf(),
        tree,
        exts,
        cats,
        biggest,
        junk,
        denied: prog.denied.load(Relaxed),
        took: start.elapsed(),
        cancelled: prog.cancel.load(Relaxed),
        version: 1,
    }
}

/// Folders that tools make and can make again.
fn junk_kind(name: &str, files: &[(String, u64)]) -> Option<&'static str> {
    let has = |f: &str| files.iter().any(|(n, _)| n == f);
    match name {
        "target" if has("Cargo.toml") => Some("Rust build (cargo clean)"),
        "node_modules" => Some("npm packages (npm install)"),
        ".gradle" | "build" if has("build.gradle") || has("build.gradle.kts") || has("settings.gradle") => Some("Gradle build"),
        "build" if has("pubspec.yaml") => Some("Flutter build"),
        ".dart_tool" => Some("Dart tool cache"),
        "__pycache__" => None,
        ".venv" | "venv" if has("requirements.txt") || has("pyproject.toml") => Some("Python environment"),
        "target" if has("pom.xml") => Some("Maven build"),
        _ => None,
    }
}

fn dir(path: &Path, name: Box<str>, ctx: &Ctx) -> Node {
    let prog = ctx.prog;
    prog.dirs.fetch_add(1, Relaxed);
    let mut own = std::fs::symlink_metadata(path).map(|m| m.blocks() * 512).unwrap_or(0);
    let Ok(rd) = std::fs::read_dir(path) else {
        prog.denied.fetch_add(1, Relaxed);
        return Node { name, kind: Kind::Dir, size: own, files: 0, cat: Cat::Other, children: Vec::new() };
    };
    let mut files: Vec<(String, u64)> = Vec::new();
    let mut subdirs: Vec<(PathBuf, String)> = Vec::new();
    for e in rd.flatten() {
        if prog.cancel.load(Relaxed) {
            break;
        }
        let Ok(ft) = e.file_type() else { continue };
        let fname = e.file_name().to_string_lossy().into_owned();
        if ft.is_dir() {
            subdirs.push((e.path(), fname));
            continue;
        }
        let Ok(m) = e.metadata() else { continue };
        let mut size = m.blocks() * 512;
        if m.nlink() > 1 && !ctx.links.lock().unwrap().insert((m.dev(), m.ino())) {
            size = 0;
        }
        if ft.is_symlink() {
            own += size;
            continue;
        }
        files.push((fname, size));
    }
    // Other file systems mounted here are not ours to count.
    subdirs.retain(|(p, _)| std::fs::symlink_metadata(p).is_ok_and(|m| m.dev() == ctx.dev));
    let nfiles = files.len() as u64;
    let fbytes: u64 = files.iter().map(|f| f.1).sum();
    prog.files.fetch_add(nfiles, Relaxed);
    prog.bytes.fetch_add(fbytes + own, Relaxed);
    // Extensions, once per folder.
    if !files.is_empty() {
        let mut local: HashMap<String, (u64, u64)> = HashMap::new();
        for (n, s) in &files {
            let ext = n.rsplit_once('.').map(|x| x.1).filter(|e| e.len() <= 8 && !e.is_empty()).unwrap_or("").to_ascii_lowercase();
            let v = local.entry(ext).or_default();
            v.0 += s;
            v.1 += 1;
        }
        let mut g = ctx.exts.lock().unwrap();
        for (k, (b, n)) in local {
            let v = g.entry(k).or_default();
            v.0 += b;
            v.1 += n;
        }
    }
    // The biggest files anywhere.
    let floor = ctx.floor.load(Relaxed);
    if files.iter().any(|f| f.1 > floor) {
        let mut b = ctx.biggest.lock().unwrap();
        for (n, s) in &files {
            if *s > floor {
                b.push((path.join(n).strip_prefix(ctx.root).unwrap_or(Path::new(n)).to_path_buf(), *s));
            }
        }
        if b.len() > TOP_FILES * 2 {
            b.sort_by(|a, b| b.1.cmp(&a.1));
            b.truncate(TOP_FILES);
            ctx.floor.store(b.last().map(|x| x.1).unwrap_or(0), Relaxed);
        }
    }
    let junk_names: Vec<Option<&'static str>> = subdirs.iter().map(|(_, n)| junk_kind(n, &files)).collect();
    let mut children: Vec<Node> = subdirs.par_iter().map(|(p, n)| dir(p, n.as_str().into(), ctx)).collect();
    for (i, what) in junk_names.into_iter().enumerate() {
        if let Some(what) = what {
            let rel = subdirs[i].0.strip_prefix(ctx.root).unwrap_or(&subdirs[i].0).to_path_buf();
            ctx.junk.lock().unwrap().push(Junk { what, rel, size: children[i].size });
        }
    }
    // Files: the biggest as tiles, the rest as one.
    files.sort_by(|a, b| b.1.cmp(&a.1));
    let mut cat_bytes = [0u64; 9];
    for (n, s) in &files {
        cat_bytes[Cat::of(n) as usize] += s;
    }
    if files.len() > KEEP_FILES {
        let rest = files.split_off(KEEP_FILES);
        let size: u64 = rest.iter().map(|f| f.1).sum();
        let mut rc = [0u64; 9];
        for (n, s) in &rest {
            rc[Cat::of(n) as usize] += s;
        }
        children.push(Node { name: format!("{} smaller files", rest.len()).into(), kind: Kind::Rest, size, files: rest.len() as u64, cat: top_cat(&rc), children: Vec::new() });
    }
    for (n, s) in files {
        let cat = Cat::of(&n);
        children.push(Node { name: n.into(), kind: Kind::File, size: s, files: 1, cat, children: Vec::new() });
    }
    for c in &children {
        if c.kind == Kind::Dir {
            cat_bytes[c.cat as usize] += c.size;
        }
    }
    children.sort_by(|a, b| b.size.cmp(&a.size));
    let size = own + children.iter().map(|c| c.size).sum::<u64>();
    let files = children.iter().map(|c| if c.kind == Kind::Dir { c.files } else { c.files.max(1) }).sum();
    Node { name, kind: Kind::Dir, size, files, cat: top_cat(&cat_bytes), children }
}

fn top_cat(b: &[u64; 9]) -> Cat {
    let all = [Cat::Other, Cat::Images, Cat::Video, Cat::Audio, Cat::Archives, Cat::Documents, Cat::Code, Cat::Apps, Cat::Data];
    let i = (0..9).max_by_key(|i| b[*i]).unwrap_or(0);
    all[i]
}

// ---------- treemap ----------

#[derive(Clone, Debug)]
pub struct Tile {
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
    /// Path from the scan root.
    pub rel: PathBuf,
    pub cat: Cat,
    pub kind: Kind,
    pub depth: u16,
    pub leaf: bool,
    /// Not a leaf, but some of its contents were too thin to draw: paint it under them.
    pub fill: bool,
}

impl Tile {
    pub fn contains(&self, x: f32, y: f32) -> bool {
        x >= self.x && x < self.x + self.w && y >= self.y && y < self.y + self.h
    }
}

/// Lays `node` (at `rel`) out in the rectangle, breadth first (big folders get their detail
/// before deep small ones, so the tile budget runs out evenly). Folders are tiles too, drawn
/// under their contents; `leaf` marks the tiles nothing was laid in.
pub fn treemap(node: &Node, rel: &Path, w: f32, h: f32, max: usize) -> Vec<Tile> {
    let mut out: Vec<Tile> = Vec::with_capacity(max.min(16384));
    let mut queue: std::collections::VecDeque<(&Node, usize)> = std::collections::VecDeque::new();
    out.push(Tile { x: 0., y: 0., w, h, rel: rel.to_path_buf(), cat: node.cat, kind: node.kind, depth: 0, leaf: true, fill: false });
    queue.push_back((node, 0));
    while let Some((n, ti)) = queue.pop_front() {
        let t = out[ti].clone();
        if n.kind != Kind::Dir || t.w * t.h < 24.0 || n.size == 0 || out.len() >= max {
            continue;
        }
        let kids: Vec<&Node> = n.children.iter().filter(|c| c.size > 0).collect();
        if kids.is_empty() {
            continue;
        }
        let total: f64 = kids.iter().map(|c| c.size as f64).sum();
        let area = (t.w * t.h) as f64;
        let sizes: Vec<f64> = kids.iter().map(|c| c.size as f64 / total * area).collect();
        let rects = squarify(&sizes, t.x, t.y, t.w, t.h);
        out[ti].leaf = false;
        for (i, r) in rects.into_iter().enumerate() {
            if r.2 < 1.0 || r.3 < 1.0 {
                // Too thin to draw: the folder shows under them in its own colour.
                out[ti].fill = true;
                continue;
            }
            let c = kids[i];
            out.push(Tile { x: r.0, y: r.1, w: r.2, h: r.3, rel: t.rel.join(&*c.name), cat: c.cat, kind: c.kind, depth: t.depth + 1, leaf: true, fill: false });
            queue.push_back((c, out.len() - 1));
        }
    }
    // Painted parents first: breadth-first order already is.
    out
}

/// Bruls, Huizing, van Wijk: rows along the shorter side, each kept while its worst aspect
/// ratio improves. `areas` sorted biggest first, summing to w*h.
pub fn squarify(areas: &[f64], mut x: f32, mut y: f32, mut w: f32, mut h: f32) -> Vec<(f32, f32, f32, f32)> {
    let mut out = Vec::with_capacity(areas.len());
    let mut i = 0;
    while i < areas.len() {
        let side = w.min(h) as f64;
        if side <= 0.0 {
            out.extend(std::iter::repeat_n((x, y, 0.0, 0.0), areas.len() - i));
            break;
        }
        let worst = |sum: f64, lo: f64, hi: f64| -> f64 {
            let s2 = sum * sum;
            let w2 = side * side;
            (w2 * hi / s2).max(s2 / (w2 * lo))
        };
        let mut j = i + 1;
        let mut sum = areas[i];
        let mut cur = worst(sum, areas[i], areas[i]);
        while j < areas.len() {
            let ns = sum + areas[j];
            let nw = worst(ns, areas[j], areas[i]);
            if nw > cur {
                break;
            }
            sum = ns;
            cur = nw;
            j += 1;
        }
        // Lay row i..j along the shorter side.
        let thick = (sum / side) as f32;
        let mut off = 0.0f32;
        for a in &areas[i..j] {
            let len = (*a / sum * side) as f32;
            if w >= h {
                out.push((x, y + off, thick, len));
            } else {
                out.push((x + off, y, len, thick));
            }
            off += len;
        }
        if w >= h {
            x += thick;
            w -= thick;
        } else {
            y += thick;
            h -= thick;
        }
        i = j;
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn squarify_fills_the_rectangle() {
        let areas = [6.0, 6.0, 4.0, 3.0, 2.0, 2.0, 1.0];
        let r = squarify(&areas, 0.0, 0.0, 6.0, 4.0);
        assert_eq!(r.len(), areas.len());
        for (a, t) in areas.iter().zip(&r) {
            assert!(((t.2 * t.3) as f64 - a).abs() < 1e-3, "{t:?} for {a}");
            assert!(t.0 >= -1e-3 && t.1 >= -1e-3 && t.0 + t.2 <= 6.001 && t.1 + t.3 <= 4.001);
        }
    }

    #[test]
    fn scans_and_removes() {
        let d = std::env::temp_dir().join(format!("lumen-scan-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(d.join("a/b")).unwrap();
        std::fs::write(d.join("a/b/big.mp4"), vec![1u8; 200_000]).unwrap();
        std::fs::write(d.join("a/small.txt"), b"hi").unwrap();
        std::fs::write(d.join("Cargo.toml"), b"[package]").unwrap();
        std::fs::create_dir_all(d.join("target")).unwrap();
        std::fs::write(d.join("target/x.rlib"), vec![1u8; 50_000]).unwrap();
        let p = Progress::default();
        let mut s = scan(&d, &p);
        assert!(s.tree.size >= 250_000);
        assert_eq!(s.tree.files, 4);
        assert_eq!(&*s.tree.children[0].name, "a");
        assert_eq!(s.tree.find(Path::new("a/b")).unwrap().cat, Cat::Video);
        assert_eq!(s.junk.len(), 1);
        assert_eq!(s.biggest[0].0, Path::new("a/b/big.mp4"));
        let before = s.tree.size;
        let gone = s.tree.remove(Path::new("a/b")).unwrap();
        assert_eq!(s.tree.size, before - gone.size);
        assert_eq!(s.tree.files, 3);
        assert!(s.tree.find(Path::new("a/b")).is_none());
        let tiles = treemap(&s.tree, Path::new(""), 400.0, 300.0, 1000);
        assert!(tiles.iter().any(|t| t.rel == Path::new("target/x.rlib")));
        let _ = std::fs::remove_dir_all(&d);
    }
}
