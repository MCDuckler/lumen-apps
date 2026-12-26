//! Keeps the library in step with its folders: a scan at the start, then whenever something
//! in them has changed and settled.

use crate::{media, App};
use notify::{EventKind, RecursiveMode, Watcher};
use std::sync::mpsc::{channel, RecvTimeoutError, Sender};
use std::sync::Arc;
use std::time::{Duration, Instant};

pub enum Msg {
    /// Something changed on disk.
    Touched,
    /// The folders to watch changed.
    Roots,
}

const SETTLE: Duration = Duration::from_secs(2);
/// A copy that never pauses still shows up in between.
const AT_MOST: Duration = Duration::from_secs(20);
/// For what the system doesn't report (network drives, too many folders).
const ANYWAY: Duration = Duration::from_secs(15 * 60);

pub fn start(app: &Arc<App>) -> Sender<Msg> {
    let (tx, rx) = channel();
    let (app, own) = (app.clone(), tx.clone());
    std::thread::spawn(move || loop {
        let t = own.clone();
        let roots = app.roots().unwrap_or_default();
        let inside = roots.clone();
        let w = notify::recommended_watcher(move |e: notify::Result<notify::Event>| {
            let Ok(e) = e else { return };
            if matches!(e.kind, EventKind::Access(_)) {
                return;
            }
            // Folders have no kind; a moved one brings its photos along.
            // Hidden counts from the library folder on: that one may lie in a hidden place itself.
            let junk = |p: &std::path::Path| media::is_junk(inside.iter().find_map(|r| p.strip_prefix(r).ok()).unwrap_or(p));
            if e.paths.iter().any(|p| !junk(p) && (media::kind(p).is_some() || p.extension().is_none())) {
                let _ = t.send(Msg::Touched);
            }
        });
        let mut w = w.inspect_err(|e| eprintln!("engine: can't watch folders: {e}")).ok();
        for r in roots {
            if let Some(Err(e)) = w.as_mut().map(|w| w.watch(&r, RecursiveMode::Recursive)) {
                eprintln!("engine: can't watch {}: {e}", r.display());
            }
        }
        scan(&app);
        loop {
            match rx.recv_timeout(ANYWAY) {
                Ok(Msg::Roots) => break,
                Ok(Msg::Touched) => {
                    let first = Instant::now();
                    let mut roots = false;
                    while first.elapsed() < AT_MOST {
                        match rx.recv_timeout(SETTLE) {
                            Ok(Msg::Touched) => {}
                            Ok(Msg::Roots) => {
                                roots = true;
                                break;
                            }
                            Err(_) => break,
                        }
                    }
                    if roots {
                        break;
                    }
                    scan(&app);
                }
                Err(RecvTimeoutError::Timeout) => scan(&app),
                Err(RecvTimeoutError::Disconnected) => return,
            }
        }
    });
    tx
}

fn scan(app: &App) {
    if app.photos_root.read().unwrap().is_none() {
        return;
    }
    if let Err(e) = app.scan() {
        eprintln!("engine: scan: {e}");
    }
}
