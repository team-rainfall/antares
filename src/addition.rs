//! Mirrors the original `AdditionPlan`: the preview pass (conflict detection in
//! the UI) and the commit pass (the `add` request) must process candidates in
//! exactly the same order, including collisions with items accepted earlier in
//! the same batch.

use serde_json::{json, Value};
use std::collections::BTreeMap;

use crate::util::{empty_object, item_is_dir, str_field};

pub struct AdditionPlan {
    effective: BTreeMap<String, Value>,
    pub accepted: BTreeMap<String, Value>,
    pub replacements: BTreeMap<String, Value>,
    skipped_path: String,
    skipped_group: Value,
}

impl AdditionPlan {
    pub fn new(archive_entries: &[Value]) -> Self {
        let mut effective: BTreeMap<String, Value> = BTreeMap::new();
        for value in archive_entries {
            let item = value.clone();
            let mut path = str_field(&item, "fullPath");
            effective.insert(path.clone(), item);
            while path.contains('/') {
                let slash = path.rfind('/').unwrap_or(0);
                path.truncate(slash);
                if effective.contains_key(&path) {
                    break;
                }
                let name = path.rsplit('/').next().unwrap_or("").to_string();
                effective.insert(
                    path.clone(),
                    json!({
                        "fullPath": path,
                        "storedPath": path,
                        "name": name,
                        "isDirectory": true
                    }),
                );
            }
        }
        Self {
            effective,
            accepted: BTreeMap::new(),
            replacements: BTreeMap::new(),
            skipped_path: String::new(),
            skipped_group: Value::Null,
        }
    }

    pub fn is_skipped(&self, item: &Value) -> bool {
        !self.skipped_path.is_empty()
            && item.get("group") == Some(&self.skipped_group)
            && str_field(item, "fullPath").starts_with(&(self.skipped_path.clone() + "/"))
    }

    pub fn conflict(&self, item: &Value) -> Value {
        let existing = self
            .effective
            .get(&str_field(item, "fullPath"))
            .cloned()
            .unwrap_or_else(empty_object);
        if item_is_dir(item) && item_is_dir(&existing) {
            return empty_object();
        }
        existing
    }

    pub fn apply(&mut self, item: &Value, skip: bool) {
        let path = str_field(item, "fullPath");
        if skip {
            if item_is_dir(item) {
                self.skipped_path = path;
                self.skipped_group = item.get("group").cloned().unwrap_or(Value::Null);
            }
            return;
        }

        let existing = self
            .effective
            .get(&path)
            .cloned()
            .unwrap_or_else(empty_object);
        if item_is_dir(item) && item_is_dir(&existing) {
            return;
        }
        let existing_empty = existing.as_object().map(|object| object.is_empty()).unwrap_or(true);
        if !existing_empty && existing.get("source").is_none() {
            self.replacements.insert(path.clone(), existing.clone());
        }
        if item_is_dir(&existing) {
            erase_descendants(&mut self.effective, &path);
            erase_descendants(&mut self.accepted, &path);
        }
        self.effective.insert(path.clone(), item.clone());
        self.accepted.insert(path, item.clone());
    }
}

fn erase_descendants(items: &mut BTreeMap<String, Value>, path: &str) {
    let prefix = format!("{path}/");
    items.retain(|key, _| !key.starts_with(&prefix));
}
