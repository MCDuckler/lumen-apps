//! Where everything is. Defaults follow the XDG folders; the config file
//! (~/.config/photoshopper3000/engine.json) holds what the user chose; P3K_* variables win over
//! both (tests, services).

use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

pub const APP: &str = "photoshopper3000";

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct File {
    /// The library folder; None until the welcome screen asked for it.
    pub photos_root: Option<PathBuf>,
    pub db_path: Option<PathBuf>,
    pub cache_dir: Option<PathBuf>,
    /// Phones on the local network may connect (with the token).
    pub lan: bool,
    pub token: Option<String>,
    /// Host names of the user's own reverse proxy: requests that came through it are let in,
    /// so it must ask for a sign-in itself.
    pub trusted_hosts: Vec<String>,
    pub galleries: Option<crate::bucket::Storage>,
}

impl File {
    pub fn load(p: &Path) -> File {
        let Ok(b) = std::fs::read(p) else { return File::default() };
        serde_json::from_slice(&b).unwrap_or_else(|e| {
            // Edited by hand and broken: the next save must not be the end of it.
            eprintln!("engine: {}: {e}; kept as engine.json.broken", p.display());
            let _ = std::fs::copy(p, p.with_extension("json.broken"));
            File::default()
        })
    }

    /// Readable by the user only: it may hold the phones' token.
    pub fn save(&self, p: &Path) -> std::io::Result<()> {
        use std::io::Write;
        use std::os::unix::fs::OpenOptionsExt;
        if let Some(d) = p.parent() {
            std::fs::create_dir_all(d)?;
        }
        let tmp = p.with_extension("part");
        let _ = std::fs::remove_file(&tmp);
        std::fs::File::options().write(true).create_new(true).mode(0o600).open(&tmp)?.write_all(&serde_json::to_vec_pretty(self)?)?;
        std::fs::rename(&tmp, p)
    }
}

#[derive(Debug, Clone)]
pub struct Config {
    pub photos_root: Option<PathBuf>,
    pub db_path: PathBuf,
    pub cache_dir: PathBuf,
    pub luts_dirs: Vec<PathBuf>,
    pub leaks_dirs: Vec<PathBuf>,
    pub borders_dirs: Vec<PathBuf>,
    pub port: u16,
    pub lan: bool,
    pub token: Option<String>,
    pub trusted_hosts: Vec<String>,
    pub galleries: crate::bucket::Storage,
    pub file: PathBuf,
}

pub const PREVIEW_LONG_EDGE: usize = 2048;
pub const PREVIEW_QUALITY: u8 = 92;
pub const THUMB_SIZE: u32 = 512;
pub const THUMB_QUALITY: f32 = 85.0;
/// Size cap of the 16-bit caches (film and editor bases), each.
pub const PNG_CACHE_BYTES: u64 = 2 << 30;

fn env(k: &str) -> Option<PathBuf> {
    std::env::var_os(k).filter(|v| !v.is_empty()).map(PathBuf::from)
}

/// Shipped assets (`kind` = luts, leaks, borders): the user's own first, then beside the
/// program (AppImage, prefix installs), then the system's.
fn data_dirs(var: &str, kind: &str) -> Vec<PathBuf> {
    if let Some(d) = env(var) {
        return vec![d];
    }
    let mut v = Vec::new();
    if let Some(d) = dirs::data_dir() {
        v.push(d.join(APP).join(kind));
    }
    if let Some(p) = std::env::current_exe().ok().and_then(|e| e.canonicalize().ok()).and_then(|e| Some(e.parent()?.parent()?.to_path_buf())) {
        v.push(p.join("share").join(APP).join(kind));
    }
    v.push(Path::new("/usr/share").join(APP).join(kind));
    v.dedup();
    v
}

impl Config {
    pub fn load() -> Config {
        let file = env("P3K_CONFIG").unwrap_or_else(|| dirs::config_dir().unwrap_or_default().join(APP).join("engine.json"));
        let f = File::load(&file);
        Config {
            photos_root: env("P3K_PHOTOS_ROOT").or(f.photos_root),
            db_path: env("P3K_DB").or(f.db_path).unwrap_or_else(|| dirs::data_dir().unwrap_or_default().join(APP).join("library.db")),
            cache_dir: env("P3K_CACHE_DIR").or(f.cache_dir).unwrap_or_else(|| dirs::cache_dir().unwrap_or_default().join(APP)),
            luts_dirs: data_dirs("P3K_LUTS_DIR", "luts"),
            leaks_dirs: data_dirs("P3K_LEAKS_DIR", "leaks"),
            borders_dirs: data_dirs("P3K_BORDERS_DIR", "borders"),
            port: std::env::var("P3K_PORT").ok().and_then(|p| p.parse().ok()).unwrap_or(8765),
            lan: f.lan,
            token: std::env::var("P3K_TOKEN").ok().or(f.token),
            trusted_hosts: f.trusted_hosts,
            galleries: f.galleries.unwrap_or_default(),
            file,
        }
    }

    pub fn sub(&self, name: &str) -> PathBuf {
        let d = self.cache_dir.join(name);
        let _ = std::fs::create_dir_all(&d);
        d
    }
}
