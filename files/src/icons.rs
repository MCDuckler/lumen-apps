//! File icons: a themed icon name from the entry's kind.

use crate::model::Entry;
use lumen_ui::icons::themed_path;
use std::path::PathBuf;

pub fn for_entry(e: &Entry, size: u16) -> Option<PathBuf> {
    if e.is_dir {
        return themed_path("folder", size);
    }
    let name = match e.ext().as_str() {
        "png" | "jpg" | "jpeg" | "gif" | "webp" | "svg" | "arw" | "dng" | "heic" => "image-x-generic",
        "mp3" | "flac" | "wav" | "ogg" | "opus" | "m4a" => "audio-x-generic",
        "mp4" | "m4v" | "mkv" | "webm" | "mov" => "video-x-generic",
        "pdf" => "application-pdf",
        "zip" | "tar" | "gz" | "xz" | "zst" | "bz2" | "7z" | "rar" => "package-x-generic",
        "jar" => "application-x-java-archive",
        "sh" | "py" | "rs" | "js" | "ts" | "java" | "c" | "h" | "cpp" => "text-x-script",
        "html" | "htm" => "text-html",
        "md" | "txt" => "text-x-generic",
        "appimage" => "application-x-executable",
        _ => "text-x-generic",
    };
    themed_path(name, size).or_else(|| themed_path("text-x-generic", size))
}
