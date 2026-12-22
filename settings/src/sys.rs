//! What the pages read from the system besides lumen-status: displays (the compositor's
//! runtime file), the backlight, wallpapers, apps and their MIME defaults, time zones, locales,
//! keyboard layouts, the device name, hardware, disks, users. Each read is cheap or cached by the
//! caller; none needs root (changes go through D-Bus services that ask polkit).

use std::path::{Path, PathBuf};
use std::process::Command;

fn out(prog: &str, args: &[&str]) -> String {
    Command::new(prog).args(args).output().map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string()).unwrap_or_default()
}

fn runtime() -> PathBuf {
    std::env::var_os("XDG_RUNTIME_DIR").map(PathBuf::from).unwrap_or_else(std::env::temp_dir)
}

// ---------- displays ----------

#[derive(Debug, Clone, PartialEq)]
pub struct Screen {
    pub name: String,
    pub label: String,
    pub main: bool,
    pub builtin: bool,
    pub mode: (i32, i32, i32),
    pub modes: Vec<(i32, i32, i32)>,
    pub scale: f64,
    pub at: (i32, i32),
    /// Logical size.
    pub size: (i32, i32),
    pub off: bool,
}

/// The displays as the compositor lays them out ($XDG_RUNTIME_DIR/lumen-displays*.json).
pub fn screens() -> Vec<Screen> {
    let display = std::env::var("WAYLAND_DISPLAY").unwrap_or_default();
    let text = std::fs::read_to_string(runtime().join(format!("lumen-displays-{display}.json"))).or_else(|_| std::fs::read_to_string(runtime().join("lumen-displays.json"))).unwrap_or_default();
    let Ok(serde_json::Value::Array(list)) = serde_json::from_str::<serde_json::Value>(&text) else { return Vec::new() };
    let tri = |v: &serde_json::Value| -> Option<(i32, i32, i32)> { Some((v[0].as_i64()? as i32, v[1].as_i64()? as i32, v[2].as_i64()? as i32)) };
    let pair = |v: &serde_json::Value| -> Option<(i32, i32)> { Some((v[0].as_i64()? as i32, v[1].as_i64()? as i32)) };
    list.iter()
        .filter_map(|d| {
            Some(Screen {
                name: d["name"].as_str()?.to_string(),
                label: d["label"].as_str().unwrap_or("Display").to_string(),
                main: d["main"].as_bool().unwrap_or(false),
                builtin: d["builtin"].as_bool().unwrap_or(false),
                mode: tri(&d["mode"])?,
                modes: d["modes"].as_array().map(|m| m.iter().filter_map(tri).collect()).unwrap_or_default(),
                scale: d["scale"].as_f64().unwrap_or(1.0),
                at: pair(&d["at"]).unwrap_or((0, 0)),
                size: pair(&d["size"])?,
                off: d["off"].as_bool().unwrap_or(false),
            })
        })
        .collect()
}

/// The built-in panel's backlight: (device, current, max).
pub fn backlight() -> Option<(String, u32, u32)> {
    let e = std::fs::read_dir("/sys/class/backlight").ok()?.flatten().next()?;
    let read = |f: &str| std::fs::read_to_string(e.path().join(f)).ok()?.trim().parse::<u32>().ok();
    Some((e.file_name().to_string_lossy().into_owned(), read("brightness")?, read("max_brightness")?))
}

/// Sets the backlight through logind (the session's user may, without root).
pub fn set_backlight(dev: &str, value: u32) {
    if crate::dry() {
        eprintln!("[dry] backlight {dev} {value}");
        return;
    }
    let dev = dev.to_string();
    std::thread::spawn(move || {
        let _ = (|| -> zbus::Result<()> {
            let conn = zbus::blocking::Connection::system()?;
            conn.call_method(Some("org.freedesktop.login1"), "/org/freedesktop/login1/session/auto", Some("org.freedesktop.login1.Session"), "SetBrightness", &("backlight", dev.as_str(), value))?;
            Ok(())
        })();
    });
}

// ---------- wallpapers ----------

/// (id written to settings `wallpaper`, file to show): the live sun, GNOME's, then pictures.
pub fn wallpapers() -> Vec<(String, Option<PathBuf>)> {
    let mut out: Vec<(String, Option<PathBuf>)> = vec![("sun".into(), None)];
    if let Some(p) = gnome_wallpaper() {
        out.push(("gnome".into(), Some(p)));
    }
    let home = dirs::home_dir().unwrap_or_default();
    let is_img = |p: &Path| p.extension().and_then(|e| e.to_str()).is_some_and(|e| matches!(e.to_ascii_lowercase().as_str(), "png" | "jpg" | "jpeg" | "webp"));
    for dir in [home.join("Pictures/Wallpapers"), home.join("Pictures/wallpapers"), "/usr/share/backgrounds".into()] {
        let mut found = Vec::new();
        let Ok(rd) = std::fs::read_dir(&dir) else { continue };
        for e in rd.flatten() {
            let p = e.path();
            if p.is_dir() {
                if let Ok(sub) = std::fs::read_dir(&p) {
                    found.extend(sub.flatten().map(|e| e.path()).filter(|p| is_img(p)));
                }
            } else if is_img(&p) {
                found.push(p);
            }
        }
        found.sort();
        out.extend(found.into_iter().map(|p| (p.display().to_string(), Some(p))));
    }
    out.truncate(60);
    out
}

pub fn gnome_wallpaper() -> Option<PathBuf> {
    for key in ["picture-uri-dark", "picture-uri"] {
        let s = crate::conf::gsettings_get("org.gnome.desktop.background", key).trim_matches('\'').to_string();
        let p = PathBuf::from(s.strip_prefix("file://").unwrap_or(&s));
        if p.is_file() && p.extension().is_some_and(|e| e == "png" || e == "jpg" || e == "jpeg" || e == "webp") {
            return Some(p);
        }
    }
    None
}

// ---------- apps ----------

#[derive(Clone, Debug, PartialEq)]
pub struct DesktopApp {
    /// foo.desktop
    pub id: String,
    pub name: String,
    pub icon: Option<String>,
    pub mimes: Vec<String>,
}

fn app_dirs() -> Vec<PathBuf> {
    let mut v = vec![dirs::data_dir().unwrap_or_default().join("applications")];
    let sys = std::env::var("XDG_DATA_DIRS").unwrap_or_else(|_| "/usr/local/share:/usr/share".into());
    v.extend(sys.split(':').map(|d| PathBuf::from(d).join("applications")));
    v.push(dirs::data_dir().unwrap_or_default().join("flatpak/exports/share/applications"));
    v.push("/var/lib/flatpak/exports/share/applications".into());
    v
}

/// Every launchable app with the MIME types it opens.
pub fn apps() -> Vec<DesktopApp> {
    let mut out: Vec<DesktopApp> = Vec::new();
    for d in app_dirs() {
        let Ok(rd) = std::fs::read_dir(&d) else { continue };
        for e in rd.flatten() {
            let id = e.file_name().to_string_lossy().to_string();
            if !id.ends_with(".desktop") || out.iter().any(|a| a.id == id) {
                continue;
            }
            let text = std::fs::read_to_string(e.path()).unwrap_or_default();
            let mut name = None;
            let mut icon = None;
            let mut mimes = Vec::new();
            let mut hidden = false;
            let mut in_main = false;
            for l in text.lines() {
                if l.starts_with('[') {
                    in_main = l == "[Desktop Entry]";
                    continue;
                }
                if !in_main {
                    continue;
                }
                if let Some(v) = l.strip_prefix("Name=") {
                    name.get_or_insert(v.to_string());
                } else if let Some(v) = l.strip_prefix("Icon=") {
                    icon = Some(v.to_string());
                } else if let Some(v) = l.strip_prefix("MimeType=") {
                    mimes = v.split(';').filter(|s| !s.is_empty()).map(String::from).collect();
                } else if l == "NoDisplay=true" || l == "Hidden=true" {
                    hidden = true;
                }
            }
            if hidden && mimes.is_empty() {
                continue;
            }
            if let Some(name) = name {
                out.push(DesktopApp { id, name, icon, mimes });
            }
        }
    }
    out.sort_by(|a, b| a.name.to_lowercase().cmp(&b.name.to_lowercase()));
    out
}

/// The default app (desktop id) for a MIME type.
pub fn default_for(mime: &str) -> String {
    out("xdg-mime", &["query", "default", mime])
}

/// Makes `app` the default for every MIME in `mimes` (mimeapps.list is backed up once a
/// session before the first change).
pub fn set_default(app: &str, mimes: &[&str]) {
    if crate::dry() {
        eprintln!("[dry] xdg-mime default {app} {}", mimes.join(" "));
        return;
    }
    let list = dirs::config_dir().unwrap_or_default().join("mimeapps.list");
    let bak = list.with_extension("list.lumen-bak");
    if list.exists() && !bak.exists() {
        let _ = std::fs::copy(&list, &bak);
    }
    let mut args = vec!["default", app];
    args.extend_from_slice(mimes);
    let _ = Command::new("xdg-mime").args(&args).status();
}

// ---------- time & region ----------

pub struct Time {
    pub zone: String,
    pub ntp: bool,
    pub can_ntp: bool,
}

pub fn time() -> Time {
    let t = out("timedatectl", &["show"]);
    let get = |k: &str| t.lines().find_map(|l| l.strip_prefix(&format!("{k}="))).unwrap_or("").to_string();
    Time { zone: get("Timezone"), ntp: get("NTP") == "yes", can_ntp: get("CanNTP") == "yes" }
}

pub fn timezones() -> Vec<String> {
    out("timedatectl", &["list-timezones"]).lines().map(String::from).collect()
}

/// timedate1 over D-Bus: asks polkit (Lumen's polkit agent shows the sheet).
pub fn set_timezone(zone: &str) -> Result<(), String> {
    lumen_status::cmd::run("timedatectl", &["set-timezone", zone]).map(|_| ())
}
pub fn set_ntp(on: bool) -> Result<(), String> {
    lumen_status::cmd::run("timedatectl", &["set-ntp", if on { "true" } else { "false" }]).map(|_| ())
}

/// (LANG, LC_TIME) of the system locale.
pub fn locale() -> (String, String) {
    let t = out("localectl", &["status"]);
    let find = |k: &str| t.lines().find_map(|l| l.trim().split_once(&format!("{k}=")).map(|x| x.1.trim().to_string())).unwrap_or_default();
    let lang = find("LANG");
    let time = find("LC_TIME");
    (lang.clone(), if time.is_empty() { lang } else { time })
}

pub fn locales() -> Vec<String> {
    out("localectl", &["list-locales"]).lines().map(String::from).collect()
}

pub fn set_locale(lang: &str, formats: &str) -> Result<(), String> {
    let a = format!("LANG={lang}");
    let fmt: Vec<String> = ["LC_NUMERIC", "LC_TIME", "LC_MONETARY", "LC_PAPER", "LC_MEASUREMENT"].iter().map(|k| format!("{k}={formats}")).collect();
    let mut args = vec!["set-locale", a.as_str()];
    args.extend(fmt.iter().map(|s| s.as_str()));
    lumen_status::cmd::run("localectl", &args).map(|_| ())
}

/// XKB layouts: (code, description), from the rules file.
pub fn xkb_layouts() -> Vec<(String, String)> {
    let text = std::fs::read_to_string("/usr/share/X11/xkb/rules/evdev.lst").unwrap_or_default();
    let mut out = Vec::new();
    let mut on = false;
    for l in text.lines() {
        if l.starts_with('!') {
            on = l.trim() == "! layout";
            continue;
        }
        if on {
            let l = l.trim();
            if let Some((code, desc)) = l.split_once(char::is_whitespace) {
                out.push((code.to_string(), desc.trim().to_string()));
            }
        }
    }
    out
}

/// GNOME's input sources (what Lumen's keyboard uses): layout codes in order.
pub fn input_sources() -> Vec<String> {
    let v = crate::conf::gsettings_get("org.gnome.desktop.input-sources", "sources");
    v.split("('xkb', '").skip(1).filter_map(|s| s.split('\'').next()).map(String::from).collect()
}

pub fn set_input_sources(codes: &[String]) {
    let list: Vec<String> = codes.iter().map(|c| format!("('xkb', '{c}')")).collect();
    crate::conf::gsettings_set("org.gnome.desktop.input-sources", "sources", &format!("[{}]", list.join(", ")));
}

// ---------- about ----------

#[derive(Clone, Debug, Default)]
pub struct About {
    pub hostname: String,
    pub pretty: String,
    pub model: String,
    pub cpu: String,
    pub gpus: Vec<String>,
    pub memory: String,
    pub os: String,
    pub kernel: String,
    pub lumen: String,
}

pub fn about() -> About {
    let host = out("hostnamectl", &["--json=short"]);
    let j: serde_json::Value = serde_json::from_str(&host).unwrap_or_default();
    let s = |k: &str| j[k].as_str().unwrap_or("").to_string();
    let cpu = std::fs::read_to_string("/proc/cpuinfo").unwrap_or_default().lines().find_map(|l| l.strip_prefix("model name").and_then(|r| r.split_once(':')).map(|x| x.1.trim().to_string())).unwrap_or_default();
    let mem_kb: u64 = std::fs::read_to_string("/proc/meminfo").unwrap_or_default().lines().find_map(|l| l.strip_prefix("MemTotal:").map(|r| r.trim().trim_end_matches(" kB").trim().parse().unwrap_or(0))).unwrap_or(0);
    let gpus = out("lspci", &[]).lines().filter(|l| l.contains("VGA") || l.contains("3D controller") || l.contains("Display controller")).map(|l| l.split_once(": ").map(|x| x.1.to_string()).unwrap_or_default()).collect();
    let os = std::fs::read_to_string("/etc/os-release").unwrap_or_default().lines().find_map(|l| l.strip_prefix("PRETTY_NAME=").map(|v| v.trim_matches('"').to_string())).unwrap_or_default();
    let vendor = s("HardwareVendor");
    // Firmware often repeats the model: "GU605MV_GU605MV".
    let model = s("HardwareModel").split(' ').map(|w| match w.split_once('_') { Some((a, b)) if a == b => a.to_string(), _ => w.to_string() }).collect::<Vec<_>>().join(" ");
    About {
        hostname: s("StaticHostname"),
        pretty: s("PrettyHostname"),
        model: format!("{vendor} {model}").trim().to_string(),
        cpu,
        gpus,
        memory: format!("{:.0} GB", mem_kb as f64 / 1024.0 / 1024.0),
        os,
        kernel: out("uname", &["-r"]),
        lumen: lumen_version(),
    }
}

fn lumen_version() -> String {
    let repo = dirs::home_dir().unwrap_or_default().join("IdeaProjects/lumen");
    let rev = out("git", &["-C", &repo.display().to_string(), "log", "-1", "--format=%h %cs"]);
    if rev.is_empty() { env!("CARGO_PKG_VERSION").into() } else { format!("{} ({rev})", env!("CARGO_PKG_VERSION")) }
}

pub fn set_hostname(name: &str) -> Result<(), String> {
    lumen_status::cmd::run("hostnamectl", &["set-hostname", "--pretty", name]).map(|_| ())
}

// ---------- storage ----------

#[derive(Clone, Debug)]
pub struct Disk {
    pub mount: String,
    pub label: String,
    pub size: u64,
    pub used: u64,
}

pub fn disks() -> Vec<Disk> {
    let t = out("df", &["-B1", "--output=source,target,size,used", "-x", "tmpfs", "-x", "devtmpfs", "-x", "efivarfs", "-x", "overlay"]);
    let mut v: Vec<Disk> = Vec::new();
    for l in t.lines().skip(1) {
        let w: Vec<&str> = l.split_whitespace().collect();
        if w.len() < 4 || !w[0].starts_with("/dev/") || w[1].starts_with("/boot") {
            continue;
        }
        // One row per device (btrfs subvolumes repeat it).
        if v.iter().any(|d| d.label == w[0]) {
            continue;
        }
        v.push(Disk { label: w[0].into(), mount: w[1].into(), size: w[2].parse().unwrap_or(0), used: w[3].parse().unwrap_or(0) });
    }
    v
}

pub fn trash_size() -> u64 {
    fn walk(p: &Path) -> u64 {
        let Ok(rd) = std::fs::read_dir(p) else { return 0 };
        rd.flatten().map(|e| match e.file_type() {
            Ok(t) if t.is_dir() => walk(&e.path()),
            Ok(_) => e.metadata().map(|m| m.len()).unwrap_or(0),
            _ => 0,
        }).sum()
    }
    walk(&dirs::data_dir().unwrap_or_default().join("Trash/files"))
}

pub fn bytes(n: u64) -> String {
    let f = n as f64;
    if f >= 1e12 {
        format!("{:.2} TB", f / 1e12)
    } else if f >= 1e9 {
        format!("{:.1} GB", f / 1e9)
    } else if f >= 1e6 {
        format!("{:.0} MB", f / 1e6)
    } else {
        format!("{:.0} KB", f / 1e3)
    }
}

// ---------- users ----------

#[derive(Clone, Debug, Default)]
pub struct User {
    pub name: String,
    pub real: String,
    pub icon: Option<PathBuf>,
    pub auto_login: bool,
    pub admin: bool,
}

pub fn me() -> User {
    let name = std::env::var("USER").unwrap_or_default();
    let mut u = User { name: name.clone(), ..Default::default() };
    let Ok(conn) = zbus::blocking::Connection::system() else { return u };
    let Ok(r) = conn.call_method(Some("org.freedesktop.Accounts"), "/org/freedesktop/Accounts", Some("org.freedesktop.Accounts"), "FindUserByName", &(name.as_str(),)) else { return u };
    let Ok(path) = r.body().deserialize::<zbus::zvariant::OwnedObjectPath>() else { return u };
    let get = |k: &str| -> Option<zbus::zvariant::OwnedValue> {
        let r = conn.call_method(Some("org.freedesktop.Accounts"), path.as_str(), Some("org.freedesktop.DBus.Properties"), "Get", &("org.freedesktop.Accounts.User", k)).ok()?;
        r.body().deserialize::<zbus::zvariant::OwnedValue>().ok()
    };
    let s = |v: Option<zbus::zvariant::OwnedValue>| v.and_then(|v| String::try_from(v).ok()).unwrap_or_default();
    u.real = s(get("RealName"));
    let icon = s(get("IconFile"));
    u.icon = Some(PathBuf::from(icon)).filter(|p| p.is_file());
    u.auto_login = get("AutomaticLogin").and_then(|v| bool::try_from(v).ok()).unwrap_or(false);
    u.admin = get("AccountType").and_then(|v| i32::try_from(v).ok()) == Some(1);
    u
}

/// A fingerprint reader is present (fprintd).
pub fn fingerprint_reader() -> bool {
    let Ok(conn) = zbus::blocking::Connection::system() else { return false };
    conn.call_method(Some("net.reactivated.Fprint"), "/net/reactivated/Fprint/Manager", Some("net.reactivated.Fprint.Manager"), "GetDevices", &())
        .ok()
        .and_then(|r| r.body().deserialize::<Vec<zbus::zvariant::OwnedObjectPath>>().ok())
        .is_some_and(|v| !v.is_empty())
}

// ---------- notifications ----------

/// Apps that sent notifications this session (lumen-notifyd's history), most recent first.
pub fn notifying_apps() -> Vec<String> {
    let display = std::env::var("WAYLAND_DISPLAY").unwrap_or_default().replace('/', "_");
    let text = std::fs::read_to_string(runtime().join(format!("lumen-notifications-{display}"))).unwrap_or_default();
    let mut out: Vec<String> = Vec::new();
    for l in text.lines() {
        if let Some(app) = l.split('\t').nth(1) {
            if !app.is_empty() && !out.iter().any(|a| a == app) {
                out.push(app.to_string());
            }
        }
    }
    out
}

/// sshd running (Remote Login).
pub fn sshd_active() -> bool {
    out("systemctl", &["is-active", "sshd"]) == "active"
}

/// Opens a URL or file with its default app.
pub fn open(target: &str) {
    lumen_status::cmd::spawn("xdg-open", &[target]);
}

// ---------- battery, login, sharing, dock ----------

/// asusctl (asusd) sets the charge limit without a password and keeps it across boots; the
/// sysfs file is root-only and asusd would put its own value back anyway.
pub fn has_asusctl() -> bool {
    std::env::split_paths(&std::env::var_os("PATH").unwrap_or_default()).any(|d| d.join("asusctl").is_file())
}

pub fn set_charge_limit(percent: u8) -> Result<(), String> {
    lumen_status::cmd::run("asusctl", &["battery", "limit", &percent.to_string()]).map(|_| ())
}

/// Remote Login: starts sshd now and at boot, or stops it (asks for an administrator password).
pub fn set_sshd(on: bool) -> Result<(), String> {
    lumen_status::cmd::run("systemctl", &[if on { "enable" } else { "disable" }, "--now", "sshd.service"]).map(|_| ())
}

/// GDM logs this user in without a password at boot (AccountsService; asks for an
/// administrator password). busctl lets polkit ask; a plain D-Bus call would just be refused.
pub fn set_auto_login(on: bool) -> Result<(), String> {
    let name = std::env::var("USER").unwrap_or_default();
    let conn = zbus::blocking::Connection::system().map_err(|e| e.to_string())?;
    let r = conn.call_method(Some("org.freedesktop.Accounts"), "/org/freedesktop/Accounts", Some("org.freedesktop.Accounts"), "FindUserByName", &(name.as_str(),)).map_err(|e| e.to_string())?;
    let path: zbus::zvariant::OwnedObjectPath = r.body().deserialize().map_err(|e| e.to_string())?;
    lumen_status::cmd::run("busctl", &["--system", "call", "org.freedesktop.Accounts", path.as_str(), "org.freedesktop.Accounts.User", "SetAutomaticLogin", "b", if on { "true" } else { "false" }]).map(|_| ())
}

fn dock_file() -> PathBuf {
    let base = std::env::var_os("XDG_CONFIG_HOME").map(PathBuf::from).unwrap_or_else(|| PathBuf::from(std::env::var("HOME").unwrap_or_default()).join(".config"));
    base.join("lumen/dock.conf")
}

/// The apps kept in the dock, in order (desktop ids without .desktop).
pub fn dock_apps() -> Vec<String> {
    std::fs::read_to_string(dock_file()).unwrap_or_default().lines().map(str::trim).filter(|l| !l.is_empty() && !l.starts_with('#')).map(String::from).collect()
}

/// Writes the list back (the dock picks it up within a second), keeping comment lines.
pub fn set_dock_apps(apps: &[String]) {
    let comments: Vec<String> = std::fs::read_to_string(dock_file()).unwrap_or_default().lines().filter(|l| l.trim_start().starts_with('#')).map(String::from).collect();
    let mut text = comments.join("\n");
    if !text.is_empty() {
        text.push('\n');
    }
    for a in apps {
        text.push_str(a);
        text.push('\n');
    }
    let p = dock_file();
    let tmp = p.with_extension("conf.tmp");
    if std::fs::write(&tmp, text).is_ok() {
        let _ = std::fs::rename(&tmp, &p);
    }
}
