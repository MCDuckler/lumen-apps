//! Icons from the user's freedesktop icon theme (the one GTK uses), looked up once per name.

use crate::model::Entry;
use std::{cell::RefCell, collections::HashMap, path::PathBuf, sync::Arc};

thread_local! {
    static CACHE: RefCell<HashMap<(String, u16), Option<Arc<std::path::Path>>>> = RefCell::new(HashMap::new());
    static THEME: String = gtk_icon_theme();
}

/// The icon theme from GTK's settings.ini, else Adwaita.
fn gtk_icon_theme() -> String {
    let p = dirs::config_dir().map(|c| c.join("gtk-4.0/settings.ini"));
    p.and_then(|p| std::fs::read_to_string(p).ok())
        .and_then(|s| {
            s.lines()
                .find_map(|l| l.strip_prefix("gtk-icon-theme-name").map(|r| r.trim_start_matches([' ', '=']).trim().to_string()))
        })
        .unwrap_or_else(|| "Adwaita".into())
}

pub fn themed(name: &str, size: u16) -> Option<PathBuf> {
    CACHE.with(|c| {
        c.borrow_mut()
            .entry((name.to_string(), size))
            .or_insert_with(|| {
                let theme = THEME.with(|t| t.clone());
                freedesktop_icons::lookup(name)
                    .with_theme(&theme)
                    .with_size(size)
                    .find()
                    .map(|p| Arc::from(p.as_path()))
            })
            .as_deref()
            .map(PathBuf::from)
    })
}

/// A name from the file's extension (the common cases), falling back to generic icons.
pub fn for_entry(e: &Entry, size: u16) -> Option<PathBuf> {
    if e.is_dir {
        return themed("folder", size);
    }
    let ext = e.path.extension().map(|x| x.to_string_lossy().to_lowercase()).unwrap_or_default();
    let name = match ext.as_str() {
        "png" | "jpg" | "jpeg" | "gif" | "webp" | "svg" | "arw" | "heic" => "image-x-generic",
        "mp3" | "flac" | "wav" | "ogg" | "m4a" => "audio-x-generic",
        "mp4" | "mkv" | "webm" | "mov" => "video-x-generic",
        "pdf" => "application-pdf",
        "zip" | "tar" | "gz" | "xz" | "zst" | "7z" | "rar" | "jar" => "package-x-generic",
        "sh" | "py" | "rs" | "js" | "ts" | "java" | "c" | "h" | "cpp" => "text-x-script",
        "html" | "htm" => "text-html",
        _ => "text-x-generic",
    };
    themed(name, size).or_else(|| themed("text-x-generic", size))
}
