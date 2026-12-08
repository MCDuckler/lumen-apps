//! The file system side: places for the sidebar, directory listings.

use gpui::SharedString;
use std::path::{Path, PathBuf};

pub struct Place {
    pub section: &'static str,
    pub name: SharedString,
    pub icon: &'static str,
    pub path: PathBuf,
}

pub struct Entry {
    pub name: SharedString,
    pub path: PathBuf,
    pub is_dir: bool,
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

/// The directory's entries, folders first, each group by name (case-insensitive).
pub fn list(dir: &Path, hidden: bool) -> Vec<Entry> {
    let Ok(rd) = std::fs::read_dir(dir) else { return Vec::new() };
    let mut v: Vec<Entry> = rd
        .flatten()
        .filter_map(|e| {
            let name = e.file_name().to_string_lossy().into_owned();
            if !hidden && name.starts_with('.') {
                return None;
            }
            let path = e.path();
            let is_dir = path.is_dir();
            Some(Entry { name: name.into(), path, is_dir })
        })
        .collect();
    v.sort_by(|a, b| b.is_dir.cmp(&a.is_dir).then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase())));
    v
}
