//! ~/.config/lumen/settings.conf: `key = value` lines that the compositor and the shell watch.
//! Writes change one key in place and keep every other line, comment and order as it is, so the
//! file stays hand-editable. A missing file is written with commented defaults on first run.

use std::path::PathBuf;

pub fn dir() -> PathBuf {
    std::env::var_os("XDG_CONFIG_HOME")
        .map(PathBuf::from)
        .or_else(|| dirs::config_dir())
        .unwrap_or_else(|| PathBuf::from("/tmp"))
        .join("lumen")
}

pub fn path() -> PathBuf {
    dir().join("settings.conf")
}

/// A snapshot of the file.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Conf {
    lines: Vec<String>,
    mtime: Option<std::time::SystemTime>,
}

const DEFAULTS: &str = "\
# Lumen settings. Lumen Settings writes this file; you may edit it by hand too: the compositor
# and the shell read it again within a second. Unknown keys are kept.

# Liquid Glass frost (blur passes, 1..6).
frost = 3
# The menu bar's background: clear | tinted | glass.
menu_bar = clear
# Lock after this many seconds without input (0 = never).
lock_after = 300
# Trackpad and mouse.
tap_to_click = true
natural_scroll = true
pointer_speed = 0.00
# Keyboard repeat: delay in ms, rate in keys per second.
repeat_delay = 200
repeat_rate = 25
";

impl Conf {
    pub fn load() -> Conf {
        let p = path();
        let mtime = std::fs::metadata(&p).and_then(|m| m.modified()).ok();
        let text = match std::fs::read_to_string(&p) {
            Ok(t) => t,
            Err(_) => {
                let _ = std::fs::create_dir_all(dir());
                if !crate::dry() {
                    let _ = std::fs::write(&p, DEFAULTS);
                }
                DEFAULTS.to_string()
            }
        };
        Conf { lines: text.lines().map(String::from).collect(), mtime }
    }

    /// The file changed on disk since this snapshot (the Control Center, a hand edit).
    pub fn stale(&self) -> bool {
        std::fs::metadata(path()).and_then(|m| m.modified()).ok() != self.mtime
    }

    pub fn get(&self, key: &str) -> Option<String> {
        self.lines.iter().rev().find_map(|l| {
            let l = l.trim();
            if l.starts_with('#') {
                return None;
            }
            let (k, v) = l.split_once('=')?;
            (k.trim() == key).then(|| v.trim().to_string())
        })
    }

    pub fn str(&self, key: &str, default: &str) -> String {
        self.get(key).filter(|v| !v.is_empty()).unwrap_or_else(|| default.to_string())
    }

    pub fn flag(&self, key: &str, default: bool) -> bool {
        match self.get(key).as_deref() {
            Some("true" | "yes" | "on" | "1") => true,
            Some("false" | "no" | "off" | "0") => false,
            _ => default,
        }
    }

    pub fn num<T: std::str::FromStr>(&self, key: &str, default: T) -> T {
        self.get(key).and_then(|v| v.parse().ok()).unwrap_or(default)
    }

    /// Keys starting with `prefix` (display.*): (rest of the key, value).
    pub fn with_prefix(&self, prefix: &str) -> Vec<(String, String)> {
        self.lines
            .iter()
            .filter(|l| !l.trim_start().starts_with('#'))
            .filter_map(|l| l.split_once('='))
            .filter_map(|(k, v)| k.trim().strip_prefix(prefix).map(|r| (r.to_string(), v.trim().to_string())))
            .collect()
    }

    /// Sets `key` (in place where it was, else at the end) and writes the file.
    pub fn set(&mut self, key: &str, value: &str) {
        // Start from the file as it is now: the Control Center or a hand edit may have changed
        // another key since this snapshot, and writing the old snapshot would undo that.
        self.refresh();
        let line = format!("{key} = {value}");
        let mut found = false;
        for l in self.lines.iter_mut() {
            let t = l.trim();
            if !t.starts_with('#') && t.split_once('=').is_some_and(|(k, _)| k.trim() == key) {
                if !found {
                    *l = line.clone();
                }
                found = true;
            }
        }
        if !found {
            self.lines.push(line);
        }
        // Drop duplicates of the key after the first.
        let mut seen = false;
        self.lines.retain(|l| {
            let t = l.trim();
            let is = !t.starts_with('#') && t.split_once('=').is_some_and(|(k, _)| k.trim() == key);
            if is {
                let keep = !seen;
                seen = true;
                keep
            } else {
                true
            }
        });
        self.save();
    }

    pub fn set_flag(&mut self, key: &str, on: bool) {
        self.set(key, if on { "on" } else { "off" });
    }

    pub fn remove(&mut self, key: &str) {
        self.refresh();
        self.lines.retain(|l| !l.trim().split_once('=').is_some_and(|(k, _)| k.trim() == key));
        self.save();
    }

    /// Re-reads the file if it changed on disk (keeps the snapshot when it is missing).
    fn refresh(&mut self) {
        if self.stale() && path().exists() {
            *self = Conf::load();
        }
    }

    fn save(&mut self) {
        if crate::dry() {
            eprintln!("[dry] settings.conf: {}", self.lines.last().cloned().unwrap_or_default());
            return;
        }
        let p = path();
        let _ = std::fs::create_dir_all(dir());
        // Own temporary name: the Control Center writes the same file.
        let tmp = p.with_extension(format!("conf.{}.tmp", std::process::id()));
        if std::fs::write(&tmp, self.lines.join("\n") + "\n").is_ok() && std::fs::rename(&tmp, &p).is_ok() {
            self.mtime = std::fs::metadata(&p).and_then(|m| m.modified()).ok();
        }
    }
}

/// `display.NAME = [off] [SCALE] [left|right|above|below] [at:X:Y] [WxH@HZ]` (the compositor's
/// format, crates/lumen-comp/src/displays.rs).
#[derive(Debug, Clone, Default, PartialEq)]
pub struct DisplayConf {
    pub scale: Option<f64>,
    pub side: Option<String>,
    pub at: Option<(i32, i32)>,
    pub mode: Option<(i32, i32, i32)>,
    pub off: bool,
}

impl DisplayConf {
    pub fn parse(val: &str) -> DisplayConf {
        let mut d = DisplayConf::default();
        for w in val.split([' ', ',']).filter(|w| !w.is_empty()) {
            if w == "off" {
                d.off = true;
            } else if let Some(xy) = w.strip_prefix("at:") {
                if let Some((x, y)) = xy.split_once(':') {
                    d.at = x.parse().ok().zip(y.parse().ok());
                }
            } else if w.contains('x') && w.starts_with(|c: char| c.is_ascii_digit()) {
                let (wh, hz) = w.split_once('@').unwrap_or((w, "0"));
                if let Some((a, b)) = wh.split_once('x') {
                    d.mode = (|| Some((a.parse().ok()?, b.parse().ok()?, hz.parse::<f64>().ok()?.round() as i32)))();
                }
            } else if let Ok(n) = w.parse::<f64>() {
                d.scale = Some(n);
            } else {
                d.side = Some(w.to_string());
            }
        }
        d
    }

    pub fn text(&self) -> String {
        let mut words = Vec::new();
        if self.off {
            words.push("off".to_string());
        }
        if let Some(s) = self.scale {
            words.push(s.to_string());
        }
        if let Some(s) = &self.side {
            words.push(s.clone());
        }
        if let Some((x, y)) = self.at {
            words.push(format!("at:{x}:{y}"));
        }
        if let Some((w, h, r)) = self.mode {
            words.push(format!("{w}x{h}@{r}"));
        }
        words.join(" ")
    }
}

impl Conf {
    pub fn display(&self, name: &str) -> DisplayConf {
        self.get(&format!("display.{name}")).map(|v| DisplayConf::parse(&v)).unwrap_or_default()
    }
    pub fn set_display(&mut self, name: &str, d: &DisplayConf) {
        let t = d.text();
        if t.is_empty() {
            self.remove(&format!("display.{name}"));
        } else {
            self.set(&format!("display.{name}"), &t);
        }
    }
}

/// One GNOME setting (GTK/Qt apps and portals read these; Lumen Settings keeps them in step).
pub fn gsettings_get(schema: &str, key: &str) -> String {
    std::process::Command::new("gsettings").args(["get", schema, key]).output().map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string()).unwrap_or_default()
}

pub fn gsettings_set(schema: &str, key: &str, value: &str) {
    lumen_status::cmd::spawn("gsettings", &["set", schema, key, value]);
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn display_round_trip() {
        let d = DisplayConf::parse("1.5 left at:-1920:100 1920x1080@60");
        assert_eq!(d.scale, Some(1.5));
        assert_eq!(d.side.as_deref(), Some("left"));
        assert_eq!(d.at, Some((-1920, 100)));
        assert_eq!(d.mode, Some((1920, 1080, 60)));
        assert_eq!(DisplayConf::parse(&d.text()), d);
    }
    #[test]
    fn get_and_flags() {
        let c = Conf { lines: vec!["# x = 1".into(), "frost = 4".into(), "tap_to_click = false".into()], mtime: None };
        assert_eq!(c.get("x"), None);
        assert_eq!(c.num("frost", 3), 4);
        assert!(!c.flag("tap_to_click", true));
        assert!(c.flag("natural_scroll", true));
    }
    #[test]
    fn set_keeps_changes_made_since_the_snapshot() {
        // The only test that touches the file (and the environment).
        let d = std::env::temp_dir().join(format!("lumen-conf-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        unsafe { std::env::set_var("XDG_CONFIG_HOME", &d) };
        let mut c = Conf::load();
        // The Control Center turns Focus on after Settings took its snapshot.
        std::thread::sleep(std::time::Duration::from_millis(20));
        std::fs::write(path(), "frost = 3\nfocus = on\n").unwrap();
        c.set("frost", "5");
        let after = Conf::load();
        assert_eq!(after.get("focus").as_deref(), Some("on"));
        assert_eq!(after.get("frost").as_deref(), Some("5"));
        let _ = std::fs::remove_dir_all(&d);
    }
}
