//! Remembered choices: ~/.config/lumen/files.conf, `key=value` lines.

use crate::{model::{Sort, SortKey}, ViewMode};
use std::path::PathBuf;

pub struct Settings {
    pub mode: ViewMode,
    pub sort: Sort,
    pub hidden: bool,
}

fn path() -> Option<PathBuf> {
    dirs::config_dir().map(|c| c.join("lumen/files.conf"))
}

pub fn load() -> Settings {
    let mut s = Settings { mode: ViewMode::Icons, sort: Sort::default(), hidden: false };
    let text = path().and_then(|p| std::fs::read_to_string(p).ok()).unwrap_or_default();
    for line in text.lines() {
        let Some((k, v)) = line.split_once('=') else { continue };
        match (k.trim(), v.trim()) {
            ("view", "list") => s.mode = ViewMode::List,
            ("view", _) => s.mode = ViewMode::Icons,
            ("sort", v) => {
                s.sort.key = match v {
                    "modified" => SortKey::Modified,
                    "size" => SortKey::Size,
                    "kind" => SortKey::Kind,
                    _ => SortKey::Name,
                }
            }
            ("ascending", v) => s.sort.ascending = v != "false",
            ("hidden", v) => s.hidden = v == "true",
            _ => {}
        }
    }
    s
}

pub fn save(s: &Settings) {
    let Some(p) = path() else { return };
    let key = match s.sort.key {
        SortKey::Name => "name",
        SortKey::Modified => "modified",
        SortKey::Size => "size",
        SortKey::Kind => "kind",
    };
    let view = if s.mode == ViewMode::List { "list" } else { "icons" };
    let text = format!(
        "# Lumen Files: remembered view choices\nview={view}\nsort={key}\nascending={}\nhidden={}\n",
        s.sort.ascending, s.hidden
    );
    if let Some(d) = p.parent() {
        let _ = std::fs::create_dir_all(d);
    }
    let _ = std::fs::write(p, text);
}
