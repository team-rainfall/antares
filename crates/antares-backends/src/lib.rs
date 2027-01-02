//! Antares' self-implemented archive backends.
//!
//! This crate contains the format implementations for electron ASAR archives,
//! read-only Flatpak OSTree bundles, CPIO archives, Apple DMG/HFS+ disk images,
//! and the LZOP/LRZIP decompression filters used for compressed TAR archives.
//! Backend registration and ordering remain in `antares-core`.

use serde_json::{json, Value};
use std::fs::{self, File};
use std::io::{Read, Seek, SeekFrom, Write};
use std::path::Path;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

mod asar;
mod compressed;
mod cpio;
mod dmg;
mod flatpak;

pub use asar::Asar;
pub use compressed::{decompress_lrzip, decompress_lzop, is_lrzip, is_lzop};
pub use flatpak::Flatpak;

#[derive(Debug, Clone)]
pub struct ArchiveError {
    pub message: String,
    pub password_required: bool,
    pub cancelled: bool,
    pub backend_unavailable: bool,
    pub unsupported: bool,
}

impl ArchiveError {
    pub fn new(message: impl Into<String>) -> Self {
        Self {
            message: message.into(),
            password_required: false,
            cancelled: false,
            backend_unavailable: false,
            unsupported: false,
        }
    }

    pub fn unavailable(message: impl Into<String>) -> Self {
        Self {
            message: message.into(),
            password_required: false,
            cancelled: false,
            backend_unavailable: true,
            unsupported: false,
        }
    }

    pub fn unsupported(message: impl Into<String>) -> Self {
        Self {
            message: message.into(),
            password_required: false,
            cancelled: false,
            backend_unavailable: false,
            unsupported: true,
        }
    }

    pub fn password() -> Self {
        Self {
            message: "archive.the_correct_archive_password_is_required".to_string(),
            password_required: true,
            cancelled: false,
            backend_unavailable: false,
            unsupported: false,
        }
    }

    pub fn cancelled() -> Self {
        Self {
            message: "main.operation_canceled".to_string(),
            password_required: false,
            cancelled: true,
            backend_unavailable: false,
            unsupported: false,
        }
    }
}

pub(crate) type AResult<T> = Result<T, ArchiveError>;

pub trait Job: Send + Sync {
    fn is_cancelled(&self) -> bool;
    fn set_label(&self, _label: &str) {}
    fn add_done(&self, _bytes: i64) {}
    fn set_total(&self, _total: i64) {}
}

pub struct Listing {
    pub entries: Vec<Value>,
    pub type_: String,
    pub source: String,
    pub method: String,
}

impl Default for Listing {
    fn default() -> Self {
        Self {
            entries: Vec::new(),
            type_: String::new(),
            source: String::new(),
            method: String::new(),
        }
    }
}

pub(crate) trait Backend {
    fn accepts(&self, _header: &[u8], _multipart: bool) -> bool {
        true
    }

    fn list(&self, path: &str, password: &str, job: Option<&dyn Job>) -> AResult<Listing>;

    fn extract(
        &self,
        listing: &Listing,
        items: &[Value],
        destination: &str,
        password: &str,
        job: Option<&dyn Job>,
    ) -> AResult<()>;
}

fn fail<T>(message: impl Into<String>) -> AResult<T> {
    Err(ArchiveError::new(message))
}

fn cancelled<T>() -> AResult<T> {
    Err(ArchiveError::cancelled())
}

fn archive_io_error(error: std::io::Error) -> ArchiveError {
    if error.to_string() == "main.operation_canceled" {
        ArchiveError::cancelled()
    } else {
        ArchiveError::new(error.to_string())
    }
}

fn item_is_dir(value: &Value) -> bool {
    value
        .get("isDirectory")
        .and_then(Value::as_bool)
        .unwrap_or(false)
}

fn normalize(path: &str) -> String {
    path.replace('\\', "/")
        .split('/')
        .filter(|part| !part.is_empty() && *part != ".")
        .collect::<Vec<_>>()
        .join("/")
}

fn join_path(dir: &str, name: &str) -> String {
    if dir.is_empty() {
        name.to_string()
    } else if dir.ends_with('/') {
        format!("{dir}{name}")
    } else {
        format!("{dir}/{name}")
    }
}

fn describe(
    path: &str,
    stored: &str,
    directory: bool,
    size: i64,
    modified: Option<String>,
) -> Value {
    let name = path.rsplit('/').next().unwrap_or("");
    json!({
        "fullPath": path,
        "storedPath": stored,
        "name": name,
        "isDirectory": directory,
        "size": size,
        "modified": modified.unwrap_or_default(),
        "encrypted": false,
        "crc32": "",
        "packedSize": -1,
        "method": "",
        "mode": "",
        "owner": "",
        "group": "",
    })
}

fn mode_string_from_unix(mode: u32, directory: bool) -> String {
    let type_char = if directory {
        'd'
    } else if mode & 0o170000 == 0o120000 {
        'l'
    } else {
        '-'
    };
    let mut result = String::new();
    result.push(type_char);
    let perm = mode & 0o777;
    for shift in [6u32, 3, 0] {
        let bits = (perm >> shift) & 7;
        result.push(if bits & 4 != 0 { 'r' } else { '-' });
        result.push(if bits & 2 != 0 { 'w' } else { '-' });
        result.push(if bits & 1 != 0 { 'x' } else { '-' });
    }
    result
}

static UNIQUE_COUNTER: AtomicU64 = AtomicU64::new(0);

fn unique_token() -> String {
    let counter = UNIQUE_COUNTER.fetch_add(1, Ordering::Relaxed);
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_nanos() as u64)
        .unwrap_or(0);
    let pid = std::process::id() as u64;
    let mixed = nanos.wrapping_mul(0x9E37_79B9_7F4A_7C15)
        ^ counter.wrapping_mul(0xBF58_476D_1CE4_E5B9)
        ^ pid.wrapping_mul(0x94D0_49BB_1331_11EB);
    format!("{:06x}", (mixed ^ (mixed >> 24)) & 0x00ff_ffff)
}

fn write_file<F>(path: &str, write: F) -> AResult<()>
where
    F: FnOnce(&mut File) -> AResult<()>,
{
    let target = Path::new(path);
    if let Some(parent) = target.parent() {
        if !parent.as_os_str().is_empty() && fs::create_dir_all(parent).is_err() {
            return fail("archive.could_not_create_the_destination_folder");
        }
    }
    let temp = format!("{path}.antares-tmp-{}", unique_token());
    let mut file = File::create(&temp).map_err(|error| ArchiveError::new(error.to_string()))?;
    let result = write(&mut file);
    drop(file);
    match result {
        Ok(()) => {
            if let Err(error) = fs::rename(&temp, path) {
                let _ = fs::remove_file(&temp);
                return fail(error.to_string());
            }
            Ok(())
        }
        Err(error) => {
            let _ = fs::remove_file(&temp);
            Err(error)
        }
    }
}

fn target_path(destination: &str, relative: &str) -> AResult<String> {
    if relative.is_empty()
        || relative.contains('\\')
        || relative.contains('\0')
        || relative.starts_with('/')
    {
        return fail("archive.the_archive_item_has_an_invalid_path");
    }
    let parts: Vec<&str> = relative.split('/').collect();
    if parts.iter().any(|part| *part == ".." || *part == ".") {
        return fail("archive.the_archive_item_has_an_invalid_path");
    }
    let mut directory = destination.to_string();
    for part in parts {
        if part.is_empty() {
            continue;
        }
        let info = join_path(&directory, part);
        if let Ok(metadata) = fs::symlink_metadata(&info) {
            if metadata.file_type().is_symlink() {
                return fail("archive.the_destination_path_contains_a_symbolic_link");
            }
        }
        directory = info;
    }
    Ok(directory)
}

struct Selection<'a> {
    paths: std::collections::HashMap<&'a str, (bool, bool)>,
}

impl<'a> Selection<'a> {
    fn new(items: &'a [Value]) -> Self {
        let paths = items
            .iter()
            .map(|item| {
                (
                    item["fullPath"].as_str().unwrap_or_default(),
                    (item_is_dir(item), false),
                )
            })
            .collect();
        Self { paths }
    }

    fn mark(&mut self, path: &str) -> bool {
        let mut matched = false;
        if let Some((_, seen)) = self.paths.get_mut(path) {
            *seen = true;
            matched = true;
        }
        for (i, _) in path.match_indices('/') {
            if let Some((true, seen)) = self.paths.get_mut(&path[..i]) {
                *seen = true;
                matched = true;
            }
        }
        matched
    }

    fn complete(&self) -> bool {
        self.paths.values().all(|(_, seen)| *seen)
    }
}

fn threads() -> usize {
    std::thread::available_parallelism()
        .map_or(1, usize::from)
        .min(4)
}

fn read_header(path: &str) -> AResult<([u8; 8], usize)> {
    let mut file = File::open(path).map_err(archive_io_error)?;
    let mut header = [0u8; 8];
    let count = file.read(&mut header).map_err(archive_io_error)?;
    Ok((header, count))
}

/// Whether the registered Antares backend recognizes the file.
pub fn accepts_file(path: &str, header: &[u8], multipart: bool) -> bool {
    if flatpak::Flatpak.accepts(header, multipart)
        || asar::Asar.accepts(header, multipart)
        || cpio::Cpio.accepts(header, multipart)
    {
        return true;
    }
    !multipart && dmg::is_dmg(path)
}

/// List an ASAR, Flatpak, CPIO or DMG archive.
pub fn list(path: &str, password: &str, job: Option<&dyn Job>) -> AResult<Listing> {
    let (header, count) = read_header(path)?;
    let header = &header[..count];
    if flatpak::Flatpak.accepts(header, false) {
        return flatpak::Flatpak.list(path, password, job);
    }
    if asar::Asar.accepts(header, false) {
        return asar::Asar.list(path, password, job);
    }
    if cpio::Cpio.accepts(header, false) {
        return cpio::Cpio.list(path, password, job);
    }
    if dmg::is_dmg(path) {
        return dmg::list(path, job);
    }
    Err(ArchiveError::unsupported(
        "archive.could_not_read_the_archive_contents",
    ))
}

/// Extract selected entries from a listed ASAR, Flatpak, CPIO or DMG archive.
pub fn extract(
    type_: &str,
    source: &str,
    items: &[Value],
    destination: &str,
    password: &str,
    job: Option<&dyn Job>,
) -> AResult<()> {
    let listing = Listing {
        source: source.to_string(),
        type_: type_.to_string(),
        ..Default::default()
    };
    match type_ {
        "asar" => asar::Asar.extract(&listing, items, destination, password, job),
        "flatpak" => flatpak::Flatpak.extract(&listing, items, destination, password, job),
        "cpio" => cpio::Cpio.extract(&listing, items, destination, password, job),
        "dmg" => dmg::extract(&listing, items, destination, job),
        _ => Err(ArchiveError::unsupported(
            "archive.could_not_read_the_archive_contents",
        )),
    }
}
