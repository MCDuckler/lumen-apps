//! The file system side: places for the sidebar, directory listings, sorting, formatting.

use gpui::SharedString;
use std::{
    cmp::Ordering,
    path::{Path, PathBuf},
    time::SystemTime,
};

#[derive(Clone, PartialEq, Debug)]
pub struct Place {
    pub section: &'static str,
    pub name: SharedString,
    pub icon: &'static str,
    /// None: a drive that is not mounted yet (clicking mounts it).
    pub path: Option<PathBuf>,
    /// The block device of a drive (for mounting and ejecting).
    pub device: Option<String>,
    /// Mounted by the user (removable or /run/media): shows an eject button.
    pub ejectable: bool,
}

#[derive(Clone, Debug)]
pub struct Entry {
    pub name: SharedString,
    pub path: PathBuf,
    pub is_dir: bool,
    pub is_link: bool,
    /// Bytes; 0 for folders.
    pub size: u64,
    pub modified: Option<SystemTime>,
}

impl Entry {
    pub fn ext(&self) -> String {
        if self.is_dir {
            return String::new();
        }
        self.path.extension().map(|x| x.to_string_lossy().to_lowercase()).unwrap_or_default()
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum SortKey {
    Name,
    Modified,
    Size,
    Kind,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Sort {
    pub key: SortKey,
    pub ascending: bool,
}

impl Default for Sort {
    fn default() -> Self {
        Sort { key: SortKey::Name, ascending: true }
    }
}

/// Sidebar places: the user's folders and GTK bookmarks (shared with Nautilus), then the
/// computer, drives and the trash.
pub fn places() -> Vec<Place> {
    let mut v: Vec<Place> = Vec::new();
    let home = dirs::home_dir();
    let add = |v: &mut Vec<Place>, section, name: &str, icon, path: Option<PathBuf>| {
        // Without XDG user dirs, the usual ~/Name folder.
        let path = path.or_else(|| home.as_ref().map(|h| h.join(name)));
        if let Some(path) = path.filter(|p| p.is_dir()) {
            if !v.iter().any(|p| p.path.as_ref() == Some(&path)) {
                v.push(Place { section, name: name.to_string().into(), icon, path: Some(path), device: None, ejectable: false });
            }
        }
    };
    add(&mut v, "Favourites", "Home", "user-home", dirs::home_dir());
    add(&mut v, "Favourites", "Desktop", "user-desktop", dirs::desktop_dir());
    add(&mut v, "Favourites", "Documents", "folder-documents", dirs::document_dir());
    add(&mut v, "Favourites", "Downloads", "folder-download", dirs::download_dir());
    add(&mut v, "Favourites", "Pictures", "folder-pictures", dirs::picture_dir());
    add(&mut v, "Favourites", "Music", "folder-music", dirs::audio_dir());
    add(&mut v, "Favourites", "Videos", "folder-videos", dirs::video_dir());
    for (path, name) in bookmarks() {
        add(&mut v, "Favourites", &name, "folder", Some(path));
    }
    add(&mut v, "Locations", "Computer", "drive-harddisk", Some(PathBuf::from("/")));
    v.extend(drives());
    let trash = trash_dir();
    v.push(Place { section: "Locations", name: "Trash".into(), icon: "user-trash", path: Some(trash), device: None, ejectable: false });
    v
}

/// The freedesktop trash's file folder.
pub fn trash_dir() -> PathBuf {
    dirs::data_dir().unwrap_or_default().join("Trash/files")
}

fn bookmarks_file() -> Option<PathBuf> {
    dirs::config_dir().map(|c| c.join("gtk-3.0/bookmarks"))
}

/// Already in the sidebar (a user folder or a bookmark).
pub fn is_bookmarked(places: &[Place], p: &Path) -> bool {
    places.iter().any(|pl| pl.path.as_deref() == Some(p))
}

/// Appends `p` to the GTK bookmarks (Nautilus shows it too).
pub fn add_bookmark(p: &Path) -> std::io::Result<()> {
    use std::io::Write;
    let file = bookmarks_file().ok_or_else(|| std::io::Error::other("no config folder"))?;
    if let Some(d) = file.parent() {
        std::fs::create_dir_all(d)?;
    }
    let mut uri = String::from("file://");
    for b in p.to_string_lossy().bytes() {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'/' | b'-' | b'_' | b'.' | b'~' => uri.push(b as char),
            _ => uri.push_str(&format!("%{b:02X}")),
        }
    }
    let text = std::fs::read_to_string(&file).unwrap_or_default();
    let mut f = std::fs::OpenOptions::new().create(true).append(true).open(&file)?;
    if !text.is_empty() && !text.ends_with('\n') {
        writeln!(f)?;
    }
    writeln!(f, "{uri}")
}

/// GTK bookmarks (~/.config/gtk-3.0/bookmarks): `file:///path [Name]` lines.
fn bookmarks() -> Vec<(PathBuf, String)> {
    let Some(file) = bookmarks_file() else { return Vec::new() };
    let text = std::fs::read_to_string(file).unwrap_or_default();
    text.lines()
        .filter_map(|l| {
            let (uri, name) = l.split_once(' ').map_or((l, None), |(u, n)| (u, Some(n.trim())));
            let path = PathBuf::from(percent_decode(uri.strip_prefix("file://")?));
            let name = name.filter(|n| !n.is_empty()).map(String::from).or_else(|| path.file_name().map(|n| n.to_string_lossy().into_owned()))?;
            Some((path, name))
        })
        .collect()
}

pub fn percent_decode(s: &str) -> String {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'%' && i + 2 < b.len() {
            if let Ok(v) = u8::from_str_radix(&s[i + 1..i + 3], 16) {
                out.push(v);
                i += 3;
                continue;
            }
        }
        out.push(b[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// Drives worth a sidebar entry (lsblk): removable media, and data partitions that are not
/// mounted or are mounted under /run/media, /media or /mnt. System mounts stay out.
fn drives() -> Vec<Place> {
    let Ok(out) = std::process::Command::new("lsblk")
        .args(["-P", "-b", "-o", "PATH,SIZE,MOUNTPOINT,LABEL,FSTYPE,TYPE,HOTPLUG,RM"])
        .output()
    else {
        return Vec::new();
    };
    let text = String::from_utf8_lossy(&out.stdout);
    let mut v = Vec::new();
    for line in text.lines() {
        let f = parse_pairs(line);
        let get = |k: &str| f.iter().find(|(a, _)| a == k).map(|(_, b)| b.as_str()).unwrap_or("");
        if get("TYPE") != "part" && get("TYPE") != "disk" {
            continue;
        }
        let fs = get("FSTYPE");
        if !matches!(fs, "ntfs" | "ntfs3" | "exfat" | "vfat" | "ext4" | "ext3" | "btrfs" | "xfs" | "f2fs" | "iso9660" | "udf") {
            continue;
        }
        let mount = get("MOUNTPOINT");
        let removable = get("HOTPLUG") == "1" || get("RM") == "1";
        let user_mount = ["/run/media/", "/media/", "/mnt/"].iter().any(|p| mount.starts_with(p));
        let size: u64 = get("SIZE").parse().unwrap_or(0);
        if !mount.is_empty() && !user_mount {
            continue; // /, /boot, /home …
        }
        if mount.is_empty() && !removable && (size < 2_000_000_000 || fs == "vfat") {
            continue; // EFI and recovery partitions
        }
        let label = get("LABEL");
        let name = if !label.is_empty() { label.to_string() } else { format!("{} Volume", human_size(size).replace(".0 ", " ")) };
        v.push(Place {
            section: "Locations",
            name: name.into(),
            icon: if removable { "drive-removable-media" } else { "drive-harddisk" },
            path: (!mount.is_empty()).then(|| PathBuf::from(mount)),
            device: Some(get("PATH").to_string()),
            ejectable: !mount.is_empty(),
        });
    }
    v
}

/// lsblk -P: KEY="value" pairs (values with \xNN escapes).
fn parse_pairs(line: &str) -> Vec<(String, String)> {
    let mut v = Vec::new();
    let mut rest = line;
    while let Some(eq) = rest.find("=\"") {
        let key = rest[..eq].trim().to_string();
        let after = &rest[eq + 2..];
        let Some(end) = after.find('"') else { break };
        let raw = &after[..end];
        let mut val = String::new();
        let mut it = raw.char_indices().peekable();
        while let Some((i, c)) = it.next() {
            if c == '\\' && raw[i..].starts_with("\\x") && raw.len() >= i + 4 {
                if let Ok(b) = u8::from_str_radix(&raw[i + 2..i + 4], 16) {
                    val.push(b as char);
                    it.next();
                    it.next();
                    it.next();
                    continue;
                }
            }
            val.push(c);
        }
        v.push((key, val));
        rest = &after[end + 1..];
    }
    v
}

/// The directory's entries with their metadata (unsorted). Hidden files only if asked.
pub fn list(dir: &Path, hidden: bool) -> std::io::Result<Vec<Entry>> {
    let mut v = Vec::new();
    for e in std::fs::read_dir(dir)?.flatten() {
        let name = e.file_name().to_string_lossy().into_owned();
        if !hidden && name.starts_with('.') {
            continue;
        }
        v.push(entry_of(&e, name));
    }
    Ok(v)
}

fn entry_of(e: &std::fs::DirEntry, name: String) -> Entry {
    let path = e.path();
    let is_link = e.file_type().map(|t| t.is_symlink()).unwrap_or(false);
    // Follow links for what they point at; a dangling link stays a plain entry.
    let meta = std::fs::metadata(&path).or_else(|_| e.metadata()).ok();
    let is_dir = meta.as_ref().is_some_and(|m| m.is_dir());
    Entry {
        name: name.into(),
        path,
        is_dir,
        is_link,
        size: if is_dir { 0 } else { meta.as_ref().map_or(0, |m| m.len()) },
        modified: meta.and_then(|m| m.modified().ok()),
    }
}

/// Most results a search shows (Finder also stops listing at some point).
pub const SEARCH_MAX: usize = 2000;

/// Everything under `root` whose name contains `query` (case-insensitive, every word of it),
/// breadth first so nearby matches come first. Symlinked folders are not followed; hidden ones
/// only with `hidden`. Stops early when `cancelled` says so.
pub fn search(root: &Path, query: &str, hidden: bool, cancelled: impl Fn() -> bool) -> Vec<Entry> {
    let words: Vec<String> = query.to_lowercase().split_whitespace().map(String::from).collect();
    let mut out = Vec::new();
    if words.is_empty() {
        return out;
    }
    let mut queue = std::collections::VecDeque::from([root.to_path_buf()]);
    while let Some(dir) = queue.pop_front() {
        if cancelled() {
            break;
        }
        let Ok(rd) = std::fs::read_dir(&dir) else { continue };
        for e in rd.flatten() {
            let name = e.file_name().to_string_lossy().into_owned();
            if !hidden && name.starts_with('.') {
                continue;
            }
            let real_dir = e.file_type().is_ok_and(|t| t.is_dir());
            if real_dir {
                queue.push_back(e.path());
            }
            let lower = name.to_lowercase();
            if words.iter().all(|w| lower.contains(w.as_str())) {
                out.push(entry_of(&e, name));
                if out.len() >= SEARCH_MAX {
                    return out;
                }
            }
        }
    }
    out
}

/// Folders first, then by the key; ties by name.
pub fn sort(entries: &mut [Entry], sort: Sort) {
    entries.sort_by(|a, b| {
        b.is_dir.cmp(&a.is_dir).then_with(|| {
            let o = match sort.key {
                SortKey::Name => Ordering::Equal,
                SortKey::Modified => a.modified.cmp(&b.modified),
                SortKey::Size => a.size.cmp(&b.size),
                SortKey::Kind => kind(a).cmp(kind(b)),
            }
            .then_with(|| natural_cmp(&a.name, &b.name));
            if sort.ascending { o } else { o.reverse() }
        })
    });
}

/// Finder's name order: case-insensitive, digit runs compared as numbers ("file2" < "file10").
pub fn natural_cmp(a: &str, b: &str) -> Ordering {
    let (mut a, mut b) = (a.chars().peekable(), b.chars().peekable());
    loop {
        match (a.peek().copied(), b.peek().copied()) {
            (None, None) => return Ordering::Equal,
            (None, _) => return Ordering::Less,
            (_, None) => return Ordering::Greater,
            (Some(x), Some(y)) if x.is_ascii_digit() && y.is_ascii_digit() => {
                let take = |it: &mut std::iter::Peekable<std::str::Chars>| {
                    let mut s = String::new();
                    while let Some(c) = it.peek().copied().filter(|c| c.is_ascii_digit()) {
                        s.push(c);
                        it.next();
                    }
                    s
                };
                let (na, nb) = (take(&mut a), take(&mut b));
                let (ta, tb) = (na.trim_start_matches('0'), nb.trim_start_matches('0'));
                let o = ta.len().cmp(&tb.len()).then_with(|| ta.cmp(tb));
                if o != Ordering::Equal {
                    return o;
                }
            }
            (Some(x), Some(y)) => {
                let o = x.to_lowercase().cmp(y.to_lowercase());
                if o != Ordering::Equal {
                    return o;
                }
                a.next();
                b.next();
            }
        }
    }
}

/// Finder's Kind column.
pub fn kind(e: &Entry) -> &'static str {
    if e.is_dir {
        return "Folder";
    }
    match e.ext().as_str() {
        "png" => "PNG image",
        "jpg" | "jpeg" => "JPEG image",
        "gif" => "GIF image",
        "webp" => "WebP image",
        "svg" => "SVG image",
        "heic" => "HEIC image",
        "arw" | "dng" | "cr2" | "nef" => "Raw image",
        "mp3" => "MP3 audio",
        "flac" => "FLAC audio",
        "wav" => "WAV audio",
        "ogg" | "opus" => "Ogg audio",
        "m4a" => "AAC audio",
        "mp4" | "m4v" => "MPEG-4 movie",
        "mkv" => "Matroska video",
        "webm" => "WebM video",
        "mov" => "QuickTime movie",
        "pdf" => "PDF document",
        "txt" => "Plain text",
        "md" => "Markdown",
        "json" => "JSON",
        "html" | "htm" => "HTML document",
        "zip" => "ZIP archive",
        "tar" | "gz" | "xz" | "zst" | "bz2" | "7z" | "rar" => "Archive",
        "jar" => "Java archive",
        "rs" => "Rust source",
        "py" => "Python script",
        "sh" => "Shell script",
        "js" | "ts" => "Script",
        "appimage" => "Application",
        "desktop" => "Desktop entry",
        "" => "Document",
        _ => "Document",
    }
}

/// macOS style sizes: decimal units, one decimal under 10.
pub fn human_size(bytes: u64) -> String {
    const UNITS: [&str; 5] = ["bytes", "KB", "MB", "GB", "TB"];
    if bytes < 1000 {
        return format!("{bytes} bytes");
    }
    let mut v = bytes as f64;
    let mut u = 0;
    while v >= 1000. && u < UNITS.len() - 1 {
        v /= 1000.;
        u += 1;
    }
    if v < 10. { format!("{v:.1} {}", UNITS[u]) } else { format!("{v:.0} {}", UNITS[u]) }
}

/// "Today at 14:03", "Yesterday at 09:12", "3 Dec 2026 at 18:40".
pub fn human_date(t: Option<SystemTime>) -> String {
    use chrono::{DateTime, Local};
    let Some(t) = t else { return "--".into() };
    let d: DateTime<Local> = t.into();
    let today = Local::now().date_naive();
    let day = d.date_naive();
    let time = d.format("%H:%M");
    if day == today {
        format!("Today at {time}")
    } else if today.pred_opt() == Some(day) {
        format!("Yesterday at {time}")
    } else {
        format!("{} at {time}", d.format("%-d %b %Y"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn search_finds_nested_words() {
        let root = std::env::temp_dir().join(format!("lumen-search-{}", std::process::id()));
        std::fs::create_dir_all(root.join("a/b/.hid")).unwrap();
        std::fs::write(root.join("a/b/Holiday Photo.jpg"), "").unwrap();
        std::fs::write(root.join("a/photo-list.txt"), "").unwrap();
        std::fs::write(root.join("a/b/.hid/photo.jpg"), "").unwrap();
        let names = |q: &str, h: bool| {
            let mut v: Vec<String> = search(&root, q, h, || false).iter().map(|e| e.name.to_string()).collect();
            v.sort();
            v
        };
        assert_eq!(names("photo", false), ["Holiday Photo.jpg", "photo-list.txt"]);
        assert_eq!(names("photo jpg", false), ["Holiday Photo.jpg"]);
        assert_eq!(names("photo jpg", true).len(), 2);
        assert!(names("  ", false).is_empty());
        std::fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn natural_order() {
        let mut v = vec!["file10", "File2", "file1", "a", "file02b"];
        v.sort_by(|a, b| natural_cmp(a, b));
        assert_eq!(v, ["a", "file1", "File2", "file02b", "file10"]);
    }

    #[test]
    fn lsblk_pairs() {
        let v = parse_pairs(r#"PATH="/dev/sda1" SIZE="391000000000" MOUNTPOINT="" LABEL="My\x20Disk" FSTYPE="ntfs""#);
        assert_eq!(v[0], ("PATH".into(), "/dev/sda1".into()));
        assert_eq!(v[3].1, "My Disk");
        assert_eq!(v[2].1, "");
        assert_eq!(percent_decode("/a%20b/c"), "/a b/c");
    }

    #[test]
    fn sizes() {
        assert_eq!(human_size(999), "999 bytes");
        assert_eq!(human_size(4_200_000), "4.2 MB");
        assert_eq!(human_size(42_000_000_000), "42 GB");
    }

    #[test]
    fn folders_first_and_desc() {
        let e = |n: &str, d: bool, s: u64| Entry { name: n.to_string().into(), path: n.into(), is_dir: d, is_link: false, size: s, modified: None };
        let mut v = vec![e("b", false, 5), e("z", true, 0), e("a", false, 9)];
        sort(&mut v, Sort { key: SortKey::Size, ascending: false });
        let names: Vec<_> = v.iter().map(|e| e.name.to_string()).collect();
        assert_eq!(names, ["z", "a", "b"]);
    }
}

#[cfg(test)]
mod bench {
    #[test]
    #[ignore]
    fn big_folder() {
        let dir = std::path::PathBuf::from(std::env::var("BIG").unwrap());
        for _ in 0..3 {
            let t = std::time::Instant::now();
            let mut v = super::list(&dir, false).unwrap();
            let l = t.elapsed();
            super::sort(&mut v, super::Sort::default());
            eprintln!("list {:?} sort {:?} ({} entries)", l, t.elapsed() - l, v.len());
        }
    }
}
