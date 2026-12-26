//! Longer work a client starts and then asks about: a JSON state per job, kept until the
//! engine ends (the oldest finished ones go after a while).

use crate::http::{bad, Res};
use serde_json::{json, Value};
use std::collections::BTreeMap;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

#[derive(Default)]
pub struct Jobs(Mutex<BTreeMap<u64, Arc<Job>>>);

pub struct Job {
    pub id: String,
    kind: &'static str,
    state: Mutex<Value>,
    pub cancelled: AtomicBool,
}

impl Job {
    /// The fields of `v` over the job's.
    pub fn set(&self, v: Value) {
        let mut s = self.state.lock().unwrap();
        for (k, v) in v.as_object().into_iter().flatten() {
            s[k] = v.clone();
        }
    }
    pub fn add(&self, key: &str, n: i64) {
        let mut s = self.state.lock().unwrap();
        s[key] = json!(s[key].as_i64().unwrap_or(0) + n);
    }
    pub fn view(&self) -> Value {
        self.state.lock().unwrap().clone()
    }
    pub fn stopped(&self) -> bool {
        self.cancelled.load(Ordering::Relaxed)
    }
    pub fn over(&self) -> bool {
        !matches!(self.view()["state"].as_str(), Some("pending" | "running"))
    }
}

impl Jobs {
    /// Runs `work` on a thread of its own. The state goes running → done, or error with a text.
    pub fn idle(&self) -> bool {
        self.0.lock().unwrap().values().all(|j| j.over())
    }

    pub fn start(&self, kind: &'static str, init: Value, work: impl FnOnce(&Job) -> Res<()> + Send + 'static) -> Arc<Job> {
        static N: AtomicU64 = AtomicU64::new(1);
        let n = N.fetch_add(1, Ordering::Relaxed);
        let id = crate::recipe::sha_hex(format!("{kind}{n}{}", crate::db::now()).as_bytes())[..12].to_string();
        let mut state = init;
        state["id"] = json!(id);
        state["state"] = json!("running");
        state["error"] = Value::Null;
        state["started_at"] = json!(crate::db::now());
        let job = Arc::new(Job { id, kind, state: Mutex::new(state), cancelled: AtomicBool::new(false) });
        {
            let mut all = self.0.lock().unwrap();
            all.insert(n, job.clone());
            let old: Vec<u64> = all.iter().filter(|(_, j)| j.over()).map(|(k, _)| *k).collect();
            for k in old.iter().take(old.len().saturating_sub(100)) {
                all.remove(k);
            }
        }
        let j = job.clone();
        std::thread::spawn(move || {
            let r = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| work(&j))).unwrap_or_else(|_| bad(500, "internal error"));
            let end = match r {
                _ if j.stopped() => json!({"state": "cancelled"}),
                Ok(()) => json!({"state": "done"}),
                Err(e) => {
                    eprintln!("engine: {} job: {e}", j.kind);
                    json!({"state": "error", "error": e.detail.as_str().map_or_else(|| e.detail.to_string(), str::to_string)})
                }
            };
            j.set(json!({"finished_at": crate::db::now()}));
            j.set(end);
        });
        job
    }

    pub fn get(&self, kind: &str, id: &str) -> Res<Arc<Job>> {
        match self.0.lock().unwrap().values().find(|j| j.kind == kind && j.id == id) {
            Some(j) => Ok(j.clone()),
            None => bad(404, "job not found"),
        }
    }

    /// The kind's newest job.
    pub fn last(&self, kind: &str) -> Option<Arc<Job>> {
        self.0.lock().unwrap().values().rev().find(|j| j.kind == kind).cloned()
    }
    pub fn all(&self, kind: &str) -> Vec<Arc<Job>> {
        self.0.lock().unwrap().values().filter(|j| j.kind == kind).cloned().collect()
    }
}
