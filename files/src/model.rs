//! The file system side: places for the sidebar, directory listings, sorting, formatting.

use gpui::SharedString;
use std::{
    cmp::Ordering,
    path::{Path, PathBuf},
    time::SystemTime,
};

pub struct Place {
    pub section: &'static str,
    pub name: SharedString,
    pub icon: &'static str,
    pub path: PathBuf,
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

/// Sidebar places: the user's folders that exist, then the root.
pub fn places() -> Vec<Place> {
    let mut v = Vec::new();
    let home = dirs::home_dir();
    let mut add = |section, name: &str, icon, path: Option<PathBuf>| {
        // Without XDG user dirs, the usual ~/Name folder.
        let path = path.or_else(|| home.as_ref().map(|h| h.join(name)));
        if let Some(path) = path.filter(|p| p.is_dir()) {
            v.push(Place { section, name: name.to_string().into(), icon, path });
        }
    };
    add("Favourites", "Home", "user-home", dirs::home_dir());
    add("Favourites", "Desktop", "user-desktop", dirs::desktop_dir());
    add("Favourites", "Documents", "folder-documents", dirs::document_dir());
    add("Favourites", "Downloads", "folder-download", dirs::download_dir());
    add("Favourites", "Pictures", "folder-pictures", dirs::picture_dir());
    add("Favourites", "Music", "folder-music", dirs::audio_dir());
    add("Favourites", "Videos", "folder-videos", dirs::video_dir());
    add("Locations", "Computer", "drive-harddisk", Some(PathBuf::from("/")));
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
        let path = e.path();
        let is_link = e.file_type().map(|t| t.is_symlink()).unwrap_or(false);
        // Follow links for what they point at; a dangling link stays a plain entry.
        let meta = std::fs::metadata(&path).or_else(|_| e.metadata()).ok();
        let is_dir = meta.as_ref().is_some_and(|m| m.is_dir());
        v.push(Entry {
            name: name.into(),
            path,
            is_dir,
            is_link,
            size: if is_dir { 0 } else { meta.as_ref().map_or(0, |m| m.len()) },
            modified: meta.and_then(|m| m.modified().ok()),
        });
    }
    Ok(v)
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
    fn natural_order() {
        let mut v = vec!["file10", "File2", "file1", "a", "file02b"];
        v.sort_by(|a, b| natural_cmp(a, b));
        assert_eq!(v, ["a", "file1", "File2", "file02b", "file10"]);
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
