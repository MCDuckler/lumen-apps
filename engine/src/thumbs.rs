//! Background thumbnails: a few low-priority threads working through what the grid lacks.
//! What someone is looking at goes first.

use crate::config::THUMB_SIZE;
use crate::http::Res;
use crate::App;
use serde_json::{json, Value};
use std::collections::{HashSet, VecDeque};
use std::sync::{Arc, Condvar, Mutex};

#[derive(Default)]
struct Queue {
    high: VecDeque<String>,
    low: VecDeque<String>,
    working: HashSet<String>,
    /// Unreadable files: tried again only when asked for.
    failed: HashSet<String>,
    done: usize,
}

#[derive(Default)]
pub struct Thumbs {
    q: Mutex<Queue>,
    wake: Condvar,
}

/// The calling thread gives way to everything the user does.
pub fn be_nice() {
    // SAFETY: plain syscall on the current thread.
    unsafe {
        libc::setpriority(libc::PRIO_PROCESS, libc::syscall(libc::SYS_gettid) as libc::id_t, 15);
    }
}

impl Thumbs {
    /// Next in line.
    pub fn soon(&self, id: &str) {
        let mut q = self.q.lock().unwrap();
        q.failed.remove(id);
        q.high.retain(|i| i != id);
        q.high.push_front(id.to_string());
        self.wake.notify_one();
    }

    /// Queues every photo whose grid thumbnail isn't on disk, newest first.
    pub fn rescan(&self, app: &App) -> Res<()> {
        let have: HashSet<std::ffi::OsString> = ["thumbs", "edited_thumbs"].iter().flat_map(|d| std::fs::read_dir(app.cfg.sub(d)).into_iter().flatten().flatten()).map(|e| e.file_name()).collect();
        let c = app.db.conn()?;
        let v: Vec<(String, Option<f64>)> = c
            .prepare("SELECT p.id, e.updated_at FROM photos p LEFT JOIN saved_edits e ON e.photo_id=p.id WHERE p.missing_since IS NULL AND p.deleted_at IS NULL ORDER BY p.capture_dt DESC")?
            .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?
            .collect::<Result<_, _>>()?;
        let mut q = self.q.lock().unwrap();
        q.low = v.into_iter().filter(|(i, t)| app.grid_thumb(i, *t, THUMB_SIZE).file_name().is_some_and(|n| !have.contains(n)) && !q.failed.contains(i)).map(|x| x.0).collect();
        self.wake.notify_all();
        Ok(())
    }

    pub fn status(&self) -> Value {
        let q = self.q.lock().unwrap();
        json!({"queued": q.high.len() + q.low.len() + q.working.len(), "done": q.done, "current": q.working.iter().next(), "paused": false})
    }

    fn next(&self) -> String {
        let mut q = self.q.lock().unwrap();
        loop {
            if let Some(id) = q.high.pop_front().or_else(|| q.low.pop_front()) {
                q.working.insert(id.clone());
                return id;
            }
            q = self.wake.wait(q).unwrap();
        }
    }
}

pub fn start(app: &Arc<App>) {
    let n = std::thread::available_parallelism().map_or(2, |n| n.get() / 4).clamp(1, 3);
    for _ in 0..n {
        let app = app.clone();
        std::thread::spawn(move || {
            be_nice();
            loop {
                let id = app.thumbs.next();
                // A file that crashes a decoder's Rust side must not end the thread.
                let r = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| make(&app, &id)));
                let made = matches!(r, Ok(Ok(true)));
                let mut q = app.thumbs.q.lock().unwrap();
                q.working.remove(&id);
                q.done += 1;
                match r {
                    Ok(Ok(_)) => {}
                    Ok(Err(e)) => {
                        eprintln!("engine: thumbnail of {id}: {e}");
                        q.failed.insert(id.clone());
                    }
                    Err(_) => {
                        q.failed.insert(id.clone());
                    }
                }
                drop(q);
                if made {
                    app.events.send("thumb", json!({"id": id, "size": THUMB_SIZE}));
                }
            }
        });
    }
}

fn make(app: &App, id: &str) -> Res<bool> {
    let p = match app.photo(id) {
        Ok(p) => p,
        Err(e) if e.status < 500 => return Ok(false), // left the library meanwhile
        Err(e) => return Err(e),
    };
    match crate::edits::get(app, id)? {
        Some(_) => app.ensure_edited_thumb(&p, THUMB_SIZE)?,
        None => app.ensure_thumb(&p, THUMB_SIZE)?,
    };
    Ok(true)
}
