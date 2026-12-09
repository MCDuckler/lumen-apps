//! Icons from the user's freedesktop icon theme (GNOME's setting, e.g. MacTahoe), looked up once
//! per name and size. Symbolic icons are drawn through GPUI's svg element, tinted; `FsAssets`
//! lets it read them straight from the theme directories.

use gpui::{AssetSource, Result, SharedString};
use std::{borrow::Cow, cell::RefCell, collections::HashMap, path::PathBuf};

thread_local! {
    static CACHE: RefCell<HashMap<(String, u16), Option<SharedString>>> = RefCell::new(HashMap::new());
    #[cfg(target_os = "linux")]
    static THEME: String = icon_theme();
}

/// GNOME's icon theme, else GTK's settings.ini, else Adwaita.
#[cfg(target_os = "linux")]
fn icon_theme() -> String {
    let gsettings = std::process::Command::new("gsettings")
        .args(["get", "org.gnome.desktop.interface", "icon-theme"])
        .output()
        .ok()
        .filter(|o| o.status.success())
        .map(|o| String::from_utf8_lossy(&o.stdout).trim().trim_matches('\'').to_string())
        .filter(|s| !s.is_empty());
    gsettings
        .or_else(|| {
            let p = dirs::config_dir()?.join("gtk-4.0/settings.ini");
            let s = std::fs::read_to_string(p).ok()?;
            s.lines().find_map(|l| {
                l.strip_prefix("gtk-icon-theme-name").map(|r| r.trim_start_matches([' ', '=']).trim().to_string())
            })
        })
        .unwrap_or_else(|| "Adwaita".into())
}

/// The file of a themed icon, as a path string usable by `img` and `svg`.
pub fn themed(name: &str, size: u16) -> Option<SharedString> {
    CACHE.with(|c| {
        c.borrow_mut()
            .entry((name.to_string(), size))
            .or_insert_with(|| lookup(name, size).or_else(|| bundled(name)))
            .clone()
    })
}

/// The freedesktop theme's file (Linux). Elsewhere there is no icon theme: None, and the
/// caller draws its placeholder (bundled symbols come with P1 of the WetOwl plan).
#[cfg(target_os = "linux")]
fn lookup(name: &str, size: u16) -> Option<SharedString> {
    // LUMEN_UI_BUNDLED_ICONS=1: only the bundled symbols, as on Windows (tests)
    if std::env::var_os("LUMEN_UI_BUNDLED_ICONS").is_some() {
        return None;
    }
    let theme = THEME.with(|t| t.clone());
    freedesktop_icons::lookup(name)
        .with_theme(&theme)
        .with_size(size)
        .find()
        .or_else(|| freedesktop_icons::lookup(name).with_theme("Adwaita").with_size(size).find())
        .map(|p| SharedString::from(p.to_string_lossy().into_owned()))
}

#[cfg(not(target_os = "linux"))]
fn lookup(_name: &str, _size: u16) -> Option<SharedString> {
    None
}

mod table {
    include!(concat!(env!("OUT_DIR"), "/symbols.rs"));
}

/// Where bundled symbols are served from (by [`FsAssets`]).
const BUNDLED_PREFIX: &str = "lumen-ui-symbols/";

/// A bundled symbol (Lucide, mapped to freedesktop names): the icon theme lacks it, or
/// there is no icon theme (Windows).
fn bundled(name: &str) -> Option<SharedString> {
    table::BUNDLED.iter().any(|(n, _)| *n == name).then(|| SharedString::from(format!("{BUNDLED_PREFIX}{name}")))
}

pub fn themed_path(name: &str, size: u16) -> Option<PathBuf> {
    themed(name, size).map(|s| PathBuf::from(s.as_ref()))
}

/// Serves absolute file paths, so `svg().path(themed(..))` works.
pub struct FsAssets;

impl AssetSource for FsAssets {
    fn load(&self, path: &str) -> Result<Option<Cow<'static, [u8]>>> {
        if let Some(name) = path.strip_prefix(BUNDLED_PREFIX) {
            return Ok(table::BUNDLED.iter().find(|(n, _)| *n == name).map(|(_, b)| Cow::Borrowed(*b)));
        }
        Ok(std::fs::read(path).ok().map(Cow::Owned))
    }

    fn list(&self, _path: &str) -> Result<Vec<SharedString>> {
        Ok(Vec::new())
    }
}
