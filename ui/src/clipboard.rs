//! Files on the clipboard (see `clipboard_wl`: Linux/Wayland). Elsewhere `copy_files` offers
//! nothing of its own and returns false: the app falls back to GPUI's text clipboard.

#[cfg(target_os = "linux")]
#[path = "clipboard_wl.rs"]
mod imp;

#[cfg(not(target_os = "linux"))]
mod imp {
    use gpui::Window;
    use std::path::{Path, PathBuf};

    pub fn copy_files(_window: &Window, _paths: &[PathBuf], _cut: bool) -> bool {
        false
    }
    pub fn owns() -> bool {
        false
    }
    /// A path as a shell word: bare when safe, else in single quotes.
    pub fn shell_quote(s: &str) -> String {
        if !s.is_empty() && s.chars().all(|c| c.is_alphanumeric() || "/\\._-+,:@%=".contains(c)) {
            s.to_string()
        } else {
            format!("'{}'", s.replace('\'', r"'\''"))
        }
    }
    /// file:// URI, percent-encoded.
    pub fn file_uri(path: &Path) -> String {
        let mut s = String::from("file:///");
        for b in path.to_string_lossy().replace('\\', "/").trim_start_matches('/').bytes() {
            match b {
                b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'.' | b'_' | b'~' | b'/' | b':' => s.push(b as char),
                _ => s.push_str(&format!("%{b:02X}")),
            }
        }
        s
    }
}

pub use imp::*;
