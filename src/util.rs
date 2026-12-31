use serde_json::{Map, Value};
use std::path::Path;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

use chrono::{DateTime, Local, NaiveDateTime, SecondsFormat, TimeZone};

pub fn empty_object() -> Value {
    Value::Object(Map::new())
}

pub fn object(fields: Map<String, Value>) -> Value {
    Value::Object(fields)
}

pub fn str_field(value: &Value, key: &str) -> String {
    value
        .get(key)
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_string()
}

pub fn bool_field(value: &Value, key: &str) -> bool {
    value.get(key).and_then(Value::as_bool).unwrap_or(false)
}

pub fn i64_field(value: &Value, key: &str) -> i64 {
    match value.get(key) {
        Some(Value::Number(number)) => number
            .as_i64()
            .or_else(|| number.as_f64().map(|f| f as i64))
            .unwrap_or(0),
        _ => 0,
    }
}

pub fn item_is_dir(value: &Value) -> bool {
    bool_field(value, "isDirectory")
}

/// Equivalent of the C++ `normalize` helper: slash separators, no empty or
/// `.` components, `..` is intentionally kept verbatim.
pub fn normalize(path: &str) -> String {
    path.replace('\\', "/")
        .split('/')
        .filter(|part| !part.is_empty() && *part != ".")
        .collect::<Vec<_>>()
        .join("/")
}

pub fn join_path(dir: &str, name: &str) -> String {
    if dir.is_empty() {
        name.to_string()
    } else if dir.ends_with('/') {
        format!("{dir}{name}")
    } else {
        format!("{dir}/{name}")
    }
}

/// Directory part of an archive-style path, without a trailing slash.
pub fn dir_of(path: &str) -> String {
    match path.rfind('/') {
        Some(0) => "/".to_string(),
        Some(index) => path[..index].to_string(),
        None => String::new(),
    }
}

pub fn file_name(path: &str) -> String {
    Path::new(path)
        .file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_default()
}

/// Split a file name into (complete base name, suffix) following QFileInfo.
pub fn split_ext(name: &str) -> (&str, &str) {
    match name.rfind('.') {
        Some(index) if index > 0 => (&name[..index], &name[index + 1..]),
        _ => (name, ""),
    }
}

/// Absolute path without resolving symbolic links (QFileInfo::absoluteFilePath).
#[cfg(not(windows))]
pub fn absolute_lexical(path: &str) -> String {
    let raw = if path.starts_with('/') {
        path.to_string()
    } else {
        let cwd = std::env::current_dir()
            .map(|dir| dir.to_string_lossy().into_owned())
            .unwrap_or_default();
        join_path(&cwd, path)
    };
    let mut parts: Vec<&str> = Vec::new();
    for component in raw.split('/') {
        match component {
            "" | "." => {}
            ".." => {
                parts.pop();
            }
            other => parts.push(other),
        }
    }
    if raw.starts_with('/') {
        format!("/{}", parts.join("/"))
    } else {
        parts.join("/")
    }
}

/// Windows absolute path without resolving symbolic links. Handles drive
/// letters (`C:\...`, `Z:/...`), UNC paths and relative paths.
#[cfg(windows)]
pub fn absolute_lexical(path: &str) -> String {
    let candidate = Path::new(path);
    let absolute = if candidate.is_absolute() {
        candidate.to_path_buf()
    } else {
        std::env::current_dir()
            .unwrap_or_default()
            .join(candidate)
    };
    absolute.to_string_lossy().into_owned()
}

/// Canonical path, or an empty string if it cannot be resolved.
pub fn canonical_path(path: &str) -> String {
    std::fs::canonicalize(path)
        .map(|resolved| resolved.to_string_lossy().into_owned())
        .unwrap_or_default()
}

fn to_local_iso(datetime: DateTime<Local>) -> String {
    datetime.to_rfc3339_opts(SecondsFormat::Millis, false)
}

pub fn iso_from_secs(secs: i64) -> Option<String> {
    let result = Local.timestamp_opt(secs, 0);
    result
        .single()
        .or_else(|| result.earliest())
        .map(to_local_iso)
}

pub fn iso_from_system_time(time: SystemTime) -> String {
    let datetime: DateTime<Local> = time.into();
    to_local_iso(datetime)
}

/// Parse the `yyyy-MM-dd HH:mm:ss` timestamps emitted by 7-Zip's `l -slt`.
pub fn parse_seven_zip_time(text: &str) -> Option<String> {
    let head: String = text.chars().take(19).collect();
    let naive = NaiveDateTime::parse_from_str(&head, "%Y-%m-%d %H:%M:%S").ok()?;
    let result = Local.from_local_datetime(&naive);
    result
        .single()
        .or_else(|| result.earliest())
        .map(to_local_iso)
}

static UNIQUE_COUNTER: AtomicU64 = AtomicU64::new(0);

/// Small unique token used for temporary directories and atomic save files.
pub fn unique_token() -> String {
    let counter = UNIQUE_COUNTER.fetch_add(1, Ordering::Relaxed);
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_nanos() as u64)
        .unwrap_or(0);
    let pid = std::process::id() as u64;
    let mixed = nanos
        .wrapping_mul(0x9E37_79B9_7F4A_7C15)
        ^ counter.wrapping_mul(0xBF58_476D_1CE4_E5B9)
        ^ pid.wrapping_mul(0x94D0_49BB_1331_11EB);
    format!("{:06x}", (mixed ^ (mixed >> 24)) & 0x00ff_ffff)
}
