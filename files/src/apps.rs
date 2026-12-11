//! Open With: the apps that handle a file's type (desktop entries + mimeapps.list), the
//! default first. Re-read at most every 30 s, so newly installed apps show up.

use std::{
    collections::HashMap,
    path::{Path, PathBuf},
    sync::Mutex,
    time::{Duration, Instant},
};

#[derive(Clone, Debug)]
pub struct App {
    pub id: String,
    pub name: String,
    pub file: PathBuf,
}

struct Index {
    apps: HashMap<String, App>,
    /// mime → desktop ids, from the entries' MimeType= and mimeapps.list "Added".
    handlers: HashMap<String, Vec<String>>,
    defaults: HashMap<String, Vec<String>>,
    removed: HashMap<String, Vec<String>>,
    /// mime → parent types (text/x-rust → text/plain), from shared-mime-info.
    parents: HashMap<String, Vec<String>>,
    aliases: HashMap<String, String>,
    made: Instant,
}

static INDEX: Mutex<Option<Index>> = Mutex::new(None);

fn data_dirs() -> Vec<PathBuf> {
    let mut v: Vec<PathBuf> = dirs::data_dir().into_iter().collect();
    let sys = std::env::var("XDG_DATA_DIRS").unwrap_or_else(|_| "/usr/local/share:/usr/share".into());
    v.extend(sys.split(':').filter(|s| !s.is_empty()).map(PathBuf::from));
    v
}

fn desktop_id(root: &Path, file: &Path) -> String {
    file.strip_prefix(root).unwrap_or(file).to_string_lossy().replace('/', "-")
}

fn parse_entry(text: &str) -> Option<(String, Vec<String>)> {
    let mut in_main = false;
    let (mut name, mut mimes, mut hidden, mut is_app) = (None, Vec::new(), false, false);
    for l in text.lines() {
        let l = l.trim();
        if l.starts_with('[') {
            in_main = l == "[Desktop Entry]";
            continue;
        }
        if !in_main {
            continue;
        }
        if let Some(v) = l.strip_prefix("Name=") {
            name.get_or_insert(v.to_string());
        } else if let Some(v) = l.strip_prefix("MimeType=") {
            mimes = v.split(';').filter(|m| !m.is_empty()).map(String::from).collect();
        } else if l == "Hidden=true" {
            hidden = true;
        } else if l == "Type=Application" {
            is_app = true;
        } else if let Some(v) = l.strip_prefix("TryExec=") {
            if !exec_exists(v) {
                hidden = true;
            }
        }
    }
    (is_app && !hidden).then_some(())?;
    Some((name?, mimes))
}

fn exec_exists(prog: &str) -> bool {
    if prog.contains('/') {
        return Path::new(prog).exists();
    }
    std::env::var("PATH").unwrap_or_default().split(':').any(|d| Path::new(d).join(prog).exists())
}

fn build() -> Index {
    let mut apps = HashMap::new();
    let mut handlers: HashMap<String, Vec<String>> = HashMap::new();
    // Earlier dirs win (the user's own entries shadow system ones).
    for root in data_dirs().into_iter().map(|d| d.join("applications")) {
        let mut stack = vec![root.clone()];
        while let Some(dir) = stack.pop() {
            let Ok(rd) = std::fs::read_dir(&dir) else { continue };
            for e in rd.flatten() {
                let p = e.path();
                if p.is_dir() {
                    stack.push(p);
                    continue;
                }
                if p.extension().is_none_or(|x| x != "desktop") {
                    continue;
                }
                let id = desktop_id(&root, &p);
                if apps.contains_key(&id) {
                    continue;
                }
                let Ok(text) = std::fs::read_to_string(&p) else { continue };
                let Some((name, mimes)) = parse_entry(&text) else {
                    // A hidden user entry still shadows the system one.
                    apps.insert(id.clone(), App { id: String::new(), name: String::new(), file: PathBuf::new() });
                    continue;
                };
                for m in mimes {
                    handlers.entry(m).or_default().push(id.clone());
                }
                apps.insert(id.clone(), App { id, name, file: p });
            }
        }
    }
    apps.retain(|_, a| !a.id.is_empty());
    // mimeapps.list: user config first, then system ones.
    let mut defaults: HashMap<String, Vec<String>> = HashMap::new();
    let mut removed: HashMap<String, Vec<String>> = HashMap::new();
    let mut lists: Vec<PathBuf> = dirs::config_dir().map(|c| c.join("mimeapps.list")).into_iter().collect();
    lists.extend(std::env::var("XDG_CONFIG_DIRS").unwrap_or_else(|_| "/etc/xdg".into()).split(':').map(|d| PathBuf::from(d).join("mimeapps.list")));
    lists.extend(data_dirs().into_iter().map(|d| d.join("applications/mimeapps.list")));
    for list in lists {
        let Ok(text) = std::fs::read_to_string(&list) else { continue };
        let mut section = "";
        for l in text.lines().map(str::trim) {
            if l.starts_with('[') {
                section = l;
                continue;
            }
            let Some((mime, ids)) = l.split_once('=') else { continue };
            let ids = ids.split(';').filter(|s| !s.is_empty()).map(String::from);
            match section {
                "[Default Applications]" => defaults.entry(mime.into()).or_default().extend(ids),
                "[Added Associations]" => {
                    let h = handlers.entry(mime.into()).or_default();
                    for id in ids {
                        if !h.contains(&id) {
                            h.insert(0, id);
                        }
                    }
                }
                "[Removed Associations]" => removed.entry(mime.into()).or_default().extend(ids),
                _ => {}
            }
        }
    }
    let mut parents: HashMap<String, Vec<String>> = HashMap::new();
    let mut aliases = HashMap::new();
    for d in data_dirs() {
        if let Ok(t) = std::fs::read_to_string(d.join("mime/subclasses")) {
            for l in t.lines() {
                if let Some((a, b)) = l.split_once(' ') {
                    parents.entry(a.into()).or_default().push(b.into());
                }
            }
        }
        if let Ok(t) = std::fs::read_to_string(d.join("mime/aliases")) {
            for l in t.lines() {
                if let Some((a, b)) = l.split_once(' ') {
                    aliases.entry(a.to_string()).or_insert_with(|| b.to_string());
                }
            }
        }
    }
    Index { apps, handlers, defaults, removed, parents, aliases, made: Instant::now() }
}

/// Apps for `mime`, the default first; then its parent types' apps (any text/* → text/plain
/// editors), as GLib does.
pub fn for_mime(mime: &str) -> Vec<App> {
    let mut guard = INDEX.lock().unwrap();
    if guard.as_ref().is_none_or(|i| i.made.elapsed() > Duration::from_secs(30)) {
        *guard = Some(build());
    }
    let ix = guard.as_ref().unwrap();
    let mime = ix.aliases.get(mime).map(String::as_str).unwrap_or(mime);
    // The type and its ancestors, nearest first.
    let mut chain = vec![mime.to_string()];
    let mut i = 0;
    while i < chain.len() && chain.len() < 12 {
        let mut next: Vec<String> = ix.parents.get(&chain[i]).cloned().unwrap_or_default();
        if chain[i].starts_with("text/") && chain[i] != "text/plain" {
            next.push("text/plain".into());
        }
        for n in next {
            if !chain.contains(&n) {
                chain.push(n);
            }
        }
        i += 1;
    }
    let mut ids: Vec<String> = Vec::new();
    let push = |id: &String, ids: &mut Vec<String>| {
        if !ids.contains(id) && ix.apps.contains_key(id) {
            ids.push(id.clone());
        }
    };
    for m in &chain {
        if let Some(d) = ix.defaults.get(m) {
            if let Some(id) = d.iter().find(|id| ix.apps.contains_key(*id)) {
                push(id, &mut ids);
                break;
            }
        }
    }
    for m in &chain {
        let gone = ix.removed.get(m);
        for id in ix.handlers.get(m).into_iter().flatten() {
            if !gone.is_some_and(|g| g.contains(id)) {
                push(id, &mut ids);
            }
        }
    }
    ids.into_iter().filter_map(|id| ix.apps.get(&id).cloned()).collect()
}

/// The file's type: by extension, else what `file` sniffs from the content.
pub fn mime_of(path: &Path, is_dir: bool) -> String {
    if is_dir {
        return "inode/directory".into();
    }
    let ext = path.extension().map(|e| e.to_string_lossy().to_lowercase()).unwrap_or_default();
    if let Some(m) = crate::thumbs::mime_of(&ext) {
        return m.to_string();
    }
    std::process::Command::new("file")
        .args(["--mime-type", "-b", "--"])
        .arg(path)
        .output()
        .ok()
        .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string())
        .filter(|m| m.contains('/'))
        .unwrap_or_else(|| "application/octet-stream".into())
}

/// Starts `app` with `paths` (gio expands the entry's Exec line, %f/%F/%u/%U).
pub fn launch(app: &App, paths: &[PathBuf]) -> std::io::Result<()> {
    let mut c = std::process::Command::new("gio");
    c.arg("launch").arg(&app.file).args(paths);
    let mut child = c.spawn()?;
    std::thread::spawn(move || {
        let _ = child.wait();
    });
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn text_gets_editors_via_parent() {
        // Any system: whatever handles text/plain also shows for a Rust file.
        let plain = for_mime("text/plain");
        let rust = for_mime("text/rust");
        for a in &plain {
            assert!(rust.iter().any(|b| b.id == a.id), "{} missing", a.id);
        }
    }

    #[test]
    fn entry_parse() {
        let e = "[Desktop Entry]\nType=Application\nName=Foo\nName[de]=Fu\nMimeType=a/b;c/d;\n[Desktop Action x]\nName=Other\n";
        assert_eq!(parse_entry(e), Some(("Foo".into(), vec!["a/b".into(), "c/d".into()])));
        assert_eq!(parse_entry("[Desktop Entry]\nType=Application\nName=X\nHidden=true\n"), None);
    }
}
