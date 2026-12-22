//! Thumbnails, in the freedesktop cache (~/.cache/thumbnails/large, keyed by the md5 of the
//! file URI, valid while Thumb::MTime matches), so other apps share them.
//!
//! Made here rather than through GNOME's thumbnail factory, which fails on this system even for
//! plain JPEGs (its sandbox around glycin's): common images and the previews inside Sony raws
//! are decoded in-process, the rest goes to the system's .thumbnailer programs, run directly. GNOME's fail entries are ignored;
//! ours live in fail/lumen-files.

use std::{
    collections::HashMap,
    io::BufWriter,
    path::{Path, PathBuf},
    process::{Command, Stdio},
    sync::OnceLock,
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

/// Tiles and rows: the `large` cache (256 px).
pub const LARGE: Size = Size { px: 256, dir: "large" };
/// Quick Look: `x-large` (512 px).
pub const XLARGE: Size = Size { px: 512, dir: "x-large" };

#[derive(Clone, Copy)]
pub struct Size {
    px: u32,
    dir: &'static str,
}
const MAX_INPUT: u64 = 512 << 20;

fn cache_root() -> PathBuf {
    dirs::cache_dir().unwrap_or_else(|| PathBuf::from("/tmp")).join("thumbnails")
}

/// Worth asking for: files whose kind has a thumbnailer (images, video, PDF, fonts...).
pub fn wanted(path: &Path, is_dir: bool, size: u64) -> bool {
    if is_dir || size == 0 || size > MAX_INPUT || path.starts_with(cache_root()) {
        return false;
    }
    let ext = ext_of(path);
    in_process(&ext) || crate::raw::is_raw(&ext) || mime_of(&ext).is_some_and(|m| thumbnailers().contains_key(m))
}

/// The thumbnail for `path` (modified at `mtime`), made if needed. Blocking: call off the UI
/// thread. None when the file has no thumbnail (remembered in the fail cache).
pub fn get(path: &Path, mtime: Option<SystemTime>) -> Option<PathBuf> {
    get_sized(path, mtime, LARGE)
}

pub fn get_sized(path: &Path, mtime: Option<SystemTime>, size: Size) -> Option<PathBuf> {
    let mtime = mtime?.duration_since(UNIX_EPOCH).ok()?.as_secs();
    let uri = file_uri(path);
    let name = format!("{}.png", md5_hex(&uri));
    let root = cache_root();
    let thumb = root.join(size.dir).join(&name);
    let fail = root.join("fail").join("lumen-files").join(&name);
    if stored_mtime(&thumb) == Some(mtime) {
        return Some(thumb);
    }
    if stored_mtime(&fail) == Some(mtime) {
        return None;
    }
    let img = make(path, size.px)?;
    match img {
        Some(img) => {
            write(&thumb, &img, &uri, mtime).ok()?;
            Some(thumb)
        }
        None => {
            let _ = write(&fail, &image::RgbaImage::new(1, 1), &uri, mtime);
            None
        }
    }
}

/// Outer None: try again later (the file vanished, a write failed); inner None: no thumbnail.
fn make(path: &Path, px: u32) -> Option<Option<image::RgbaImage>> {
    if !path.exists() {
        return None;
    }
    let ext = ext_of(path);
    let img = if in_process(&ext) {
        image::ImageReader::open(path).ok()?.with_guessed_format().ok().and_then(|r| r.decode().ok())
    } else if crate::raw::is_raw(&ext) {
        crate::raw::preview(path)
    } else {
        external(path, &ext, px)
    };
    Some(img.map(|i| {
        let i = if i.width() > px || i.height() > px { i.thumbnail(px, px) } else { i };
        i.to_rgba8()
    }))
}

pub fn in_process(ext: &str) -> bool {
    matches!(ext, "jpg" | "jpeg" | "png" | "gif" | "webp" | "bmp")
}

/// Runs the system thumbnailer for the file's type into a temporary file.
fn external(path: &Path, ext: &str, px: u32) -> Option<image::DynamicImage> {
    let exec = thumbnailers().get(mime_of(ext)?)?;
    let out = std::env::temp_dir().join(format!("lumen-thumb-{}-{:?}.png", std::process::id(), std::thread::current().id()));
    let _ = std::fs::remove_file(&out);
    let args: Vec<String> = exec
        .split_whitespace()
        .map(|a| {
            a.replace("%u", &file_uri(path))
                .replace("%i", &path.to_string_lossy())
                .replace("%o", &out.to_string_lossy())
                .replace("%s", &px.to_string())
        })
        .collect();
    let (prog, rest) = args.split_first()?;
    let mut child = Command::new(prog).args(rest).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).spawn().ok()?;
    let start = Instant::now();
    let ok = loop {
        match child.try_wait() {
            Ok(Some(st)) => break st.success(),
            Ok(None) if start.elapsed() < Duration::from_secs(15) => std::thread::sleep(Duration::from_millis(30)),
            _ => {
                let _ = child.kill();
                let _ = child.wait();
                break false;
            }
        }
    };
    let img = ok.then(|| image::open(&out).ok()).flatten();
    let _ = std::fs::remove_file(&out);
    img
}

/// mime type → Exec line, from /usr/share/thumbnailers (and the user's own).
fn thumbnailers() -> &'static HashMap<String, String> {
    static T: OnceLock<HashMap<String, String>> = OnceLock::new();
    T.get_or_init(|| {
        let mut map = HashMap::new();
        let dirs = [dirs::data_dir().map(|d| d.join("thumbnailers")), Some(PathBuf::from("/usr/share/thumbnailers"))];
        for dir in dirs.into_iter().flatten() {
            let Ok(rd) = std::fs::read_dir(dir) else { continue };
            for f in rd.flatten() {
                let Ok(text) = std::fs::read_to_string(f.path()) else { continue };
                let field = |k: &str| text.lines().find_map(|l| l.strip_prefix(k)).map(str::trim);
                let (Some(exec), Some(mimes)) = (field("Exec="), field("MimeType=")) else { continue };
                for m in mimes.split(';').filter(|m| !m.is_empty()) {
                    map.entry(m.to_string()).or_insert_with(|| exec.to_string());
                }
            }
        }
        map
    })
}

/// Extension → mime type, from shared-mime-info's simple `*.ext` globs.
pub fn mime_of(ext: &str) -> Option<&'static str> {
    static G: OnceLock<HashMap<String, String>> = OnceLock::new();
    let g = G.get_or_init(|| {
        let mut map = HashMap::new();
        let text = std::fs::read_to_string("/usr/share/mime/globs2").unwrap_or_default();
        for l in text.lines().filter(|l| !l.starts_with('#')) {
            let mut parts = l.split(':');
            let (Some(_), Some(mime), Some(glob)) = (parts.next(), parts.next(), parts.next()) else { continue };
            if let Some(e) = glob.strip_prefix("*.").filter(|e| !e.contains(['*', '?', '['])) {
                // Highest weight first in the file: keep the first.
                map.entry(e.to_lowercase()).or_insert_with(|| mime.to_string());
            }
        }
        map
    });
    g.get(ext).map(String::as_str)
}

fn ext_of(path: &Path) -> String {
    path.extension().map(|e| e.to_string_lossy().to_lowercase()).unwrap_or_default()
}

/// file:// URI as GLib writes it (what the cache is keyed by).
pub fn file_uri(path: &Path) -> String {
    use std::os::unix::ffi::OsStrExt;
    let mut s = String::from("file://");
    for &b in path.as_os_str().as_bytes() {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'.' | b'_' | b'~' | b'/' | b'!' | b'$' | b'&' | b'\'' | b'(' | b')' | b'*' | b'+' | b',' | b';' | b'=' | b':' | b'@' => s.push(b as char),
            _ => s.push_str(&format!("%{b:02X}")),
        }
    }
    s
}

fn md5_hex(s: &str) -> String {
    use md5::{Digest, Md5};
    Md5::digest(s.as_bytes()).iter().map(|b| format!("{b:02x}")).collect()
}

/// Thumb::MTime of a cached thumbnail (reads only the PNG's header chunks).
fn stored_mtime(p: &Path) -> Option<u64> {
    let f = std::fs::File::open(p).ok()?;
    let reader = png::Decoder::new(std::io::BufReader::new(f)).read_info().ok()?;
    let info = reader.info();
    info.uncompressed_latin1_text.iter().find(|t| t.keyword == "Thumb::MTime").and_then(|t| t.text.parse().ok())
}

fn write(p: &Path, img: &image::RgbaImage, uri: &str, mtime: u64) -> std::io::Result<()> {
    use std::os::unix::fs::PermissionsExt;
    let dir = p.parent().unwrap();
    std::fs::create_dir_all(dir)?;
    let _ = std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o700));
    // Written aside and renamed: readers never see half a file.
    let tmp = p.with_extension(format!("{}.tmp", std::process::id()));
    {
        let f = std::fs::File::create(&tmp)?;
        let mut enc = png::Encoder::new(BufWriter::new(f), img.width(), img.height());
        enc.set_color(png::ColorType::Rgba);
        enc.set_depth(png::BitDepth::Eight);
        let err = |e: png::EncodingError| std::io::Error::other(e.to_string());
        enc.add_text_chunk("Thumb::URI".into(), uri.into()).map_err(err)?;
        enc.add_text_chunk("Thumb::MTime".into(), mtime.to_string()).map_err(err)?;
        enc.add_text_chunk("Software".into(), "Lumen Files".into()).map_err(err)?;
        let mut w = enc.write_header().map_err(err)?;
        w.write_image_data(img.as_raw()).map_err(err)?;
    }
    std::fs::set_permissions(&tmp, std::fs::Permissions::from_mode(0o600))?;
    std::fs::rename(tmp, p)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn uri_like_glib() {
        assert_eq!(file_uri(Path::new("/home/a b/ü.jpg")), "file:///home/a%20b/%C3%BC.jpg");
    }

    #[test]
    fn md5_known() {
        assert_eq!(md5_hex(""), "d41d8cd98f00b204e9800998ecf8427e");
    }
}
