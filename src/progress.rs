//! Progress/cancellation registry shared between the Rust worker thread and the
//! Qt UI polling for system job-progress notifications.

use serde_json::json;
use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, AtomicI64, Ordering};
use std::sync::{Arc, Mutex, OnceLock};

pub struct Job {
    done: AtomicI64,
    total: AtomicI64,
    cancelled: AtomicBool,
    label: Mutex<String>,
    pub(crate) properties: OnceLock<serde_json::Value>,
}

impl Job {
    pub(crate) fn new(title: &str) -> Self {
        Self {
            done: AtomicI64::new(0),
            total: AtomicI64::new(0),
            cancelled: AtomicBool::new(false),
            label: Mutex::new(title.to_string()),
            properties: OnceLock::new(),
        }
    }

    pub fn set_total(&self, total: i64) {
        self.total.store(total.max(0), Ordering::Relaxed);
    }

    pub fn reset_done(&self) {
        self.done.store(0, Ordering::Relaxed);
    }

    pub fn add_done(&self, bytes: i64) {
        if bytes > 0 {
            self.done.fetch_add(bytes, Ordering::Relaxed);
        }
    }

    pub fn set_label(&self, label: &str) {
        if let Ok(mut current) = self.label.lock() {
            *current = label.to_string();
        }
    }

    pub fn label(&self) -> String {
        self.label
            .lock()
            .map(|label| label.clone())
            .unwrap_or_default()
    }

    pub fn is_cancelled(&self) -> bool {
        self.cancelled.load(Ordering::Relaxed)
    }

    fn cancel(&self) {
        self.cancelled.store(true, Ordering::SeqCst);
    }
}

fn registry() -> &'static Mutex<HashMap<String, Arc<Job>>> {
    static REGISTRY: OnceLock<Mutex<HashMap<String, Arc<Job>>>> = OnceLock::new();
    REGISTRY.get_or_init(|| Mutex::new(HashMap::new()))
}

pub fn register(token: &str, title: &str) -> Arc<Job> {
    let job = Arc::new(Job::new(title));
    let mut map = registry()
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    map.insert(token.to_string(), job.clone());
    job
}

pub fn unregister(token: &str) {
    let mut map = registry()
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    map.remove(token);
}

pub fn cancel(token: &str) {
    let map = registry()
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    if let Some(job) = map.get(token) {
        job.cancel();
    }
}

pub fn progress_json(token: &str) -> String {
    let map = registry()
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    let Some(job) = map.get(token) else {
        return json!({"found": false}).to_string();
    };
    let label = job
        .label
        .lock()
        .map(|label| label.clone())
        .unwrap_or_default();
    json!({
        "found": true,
        "done": job.done.load(Ordering::Relaxed),
        "total": job.total.load(Ordering::Relaxed),
        "cancelled": job.is_cancelled(),
        "label": label,
        "properties": job.properties.get(),
    })
    .to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn registry_tracks_progress_and_cancel() {
        let token = "unit-test-job-token";
        let job = register(token, "working");
        job.set_total(100);
        job.add_done(25);
        let state: serde_json::Value =
            serde_json::from_str(&progress_json(token)).unwrap();
        assert_eq!(state["found"], true);
        assert_eq!(state["done"], 25);
        assert_eq!(state["total"], 100);
        assert_eq!(state["cancelled"], false);
        cancel(token);
        let state: serde_json::Value =
            serde_json::from_str(&progress_json(token)).unwrap();
        assert_eq!(state["cancelled"], true);
        assert!(job.is_cancelled());
        unregister(token);
        let state: serde_json::Value =
            serde_json::from_str(&progress_json(token)).unwrap();
        assert_eq!(state["found"], false);
    }
}
