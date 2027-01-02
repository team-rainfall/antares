//! Archive engine: a Rust port of the original C++ `archive.cpp`.
//!
//! The public entry points are [`run_json`] and [`previews_extract_json`]. They
//! accept and return compact JSON documents so the Qt frontend can keep its
//! asynchronous `QJsonObject` request/response protocol unchanged.

use md5::Md5;
use serde_json::{json, Map, Value};
use sha1::Sha1;
use sha2::{Digest, Sha256};
use std::cell::Cell;
use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::ffi::{CStr, CString};
use std::fs::{self, File};
use std::io::{Read, Seek, SeekFrom, Write};
use std::os::raw::{c_char, c_int, c_void};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::UNIX_EPOCH;

use crate::addition::AdditionPlan;
use crate::progress::{self, Job};
use crate::sys;
use crate::util::{
    absolute_lexical, bool_field, canonical_path, dir_of, empty_object, file_name, i64_field,
    iso_from_secs, iso_from_system_time, item_is_dir, join_path, normalize, parse_seven_zip_time,
    split_ext, str_field, unique_token,
};

pub use antares_backends::ArchiveError;

type AResult<T> = Result<T, ArchiveError>;

fn fail<T>(message: impl Into<String>) -> AResult<T> {
    Err(ArchiveError::new(message))
}

fn require_password<T>() -> AResult<T> {
    Err(ArchiveError::password())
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

fn is_password_error(detail: &str) -> bool {
    let lower = detail.to_lowercase();
    lower.contains("password") || lower.contains("passphrase") || lower.contains("encrypted")
}

fn is_crc_error(detail: &str) -> bool {
    let lower = detail.to_lowercase();
    lower.contains("crc") || lower.contains("checksum")
}

fn is_truncated_error(detail: &str) -> bool {
    let lower = detail.to_lowercase();
    lower.contains("truncat")
        || lower.contains("unexpected end")
        || lower.contains("unexpected eof")
        || lower.contains("end of file")
        || lower.contains("failed to fill whole buffer")
        || lower.contains("read past end")
}

#[path = "backend/mod.rs"]
mod backend;
#[path = "benchmark.rs"]
mod benchmark;
use backend::{seven_zip, seven_zip_available, BackendKind};
#[derive(Clone, Copy)]
struct Behavior {
    allow_crc_errors: bool,
    trailing_slash_directories: bool,
    backend_order: [BackendKind; BackendKind::ALL.len()],
    disabled_backends: u16,
}

impl Default for Behavior {
    fn default() -> Self {
        Self {
            allow_crc_errors: false,
            trailing_slash_directories: true,
            backend_order: BackendKind::ALL,
            disabled_backends: 0,
        }
    }
}

fn parse_backend_list(value: Option<&Value>) -> Vec<BackendKind> {
    let mut result = Vec::new();
    let Some(value) = value else {
        return result;
    };
    let mut push = |text: &str| {
        if let Some(kind) = BackendKind::parse(text) {
            if !result.contains(&kind) {
                result.push(kind);
            }
        }
    };
    match value {
        Value::Array(items) => {
            for item in items {
                if let Some(text) = item.as_str() {
                    push(text);
                }
            }
        }
        Value::String(text) => {
            for item in text.split(',') {
                push(item);
            }
        }
        _ => {}
    }
    result
}

impl Behavior {
    fn from_value(value: &Value) -> Self {
        let mut result = Self {
            allow_crc_errors: bool_field(value, "allowCrcErrors"),
            trailing_slash_directories: value
                .get("trailingSlashDirectories")
                .and_then(Value::as_bool)
                .unwrap_or(true),
            ..Self::default()
        };
        if value.get("backendOrder").is_some() {
            let mut order = parse_backend_list(value.get("backendOrder"));
            if order.is_empty() {
                order = BackendKind::ALL.to_vec();
            }
            for kind in BackendKind::ALL {
                if !order.contains(&kind) {
                    order.push(kind);
                }
            }
            result.backend_order = order.try_into().expect("normalized backend order");
        }
        if value.get("disabledBackends").is_some() {
            let mut mask = 0u16;
            for kind in parse_backend_list(value.get("disabledBackends")) {
                mask |= kind.bit();
            }
            result.disabled_backends = mask;
        }
        result
    }

    fn backend_enabled(&self, kind: BackendKind) -> bool {
        self.disabled_backends & kind.bit() == 0
    }

    fn enabled_backends(&self) -> Vec<BackendKind> {
        self.backend_order
            .into_iter()
            .filter(|&kind| self.backend_enabled(kind))
            .collect()
    }
}

thread_local! {
    static CURRENT_BEHAVIOR: Cell<Behavior> = const {
        Cell::new(Behavior {
            allow_crc_errors: false,
            trailing_slash_directories: true,
            backend_order: BackendKind::ALL,
            disabled_backends: 0,
        })
    };
}

fn set_behavior(value: Behavior) {
    CURRENT_BEHAVIOR.with(|current| current.set(value));
}

fn behavior() -> Behavior {
    CURRENT_BEHAVIOR.with(|current| current.get())
}

struct CreateFormat {
    extension: &'static str,
    container: &'static str,
    encryption: bool,
}

const CREATE_FORMATS: [CreateFormat; 9] = [
    CreateFormat {
        extension: "arc",
        container: "arc",
        encryption: true,
    },
    CreateFormat {
        extension: "xp3",
        container: "xp3",
        encryption: false,
    },
    CreateFormat {
        extension: "zip",
        container: "zip",
        encryption: true,
    },
    CreateFormat {
        extension: "7z",
        container: "7z",
        encryption: true,
    },
    CreateFormat {
        extension: "tar",
        container: "tar",
        encryption: false,
    },
    CreateFormat {
        extension: "tar.gz",
        container: "tar",
        encryption: false,
    },
    CreateFormat {
        extension: "tar.bz2",
        container: "tar",
        encryption: false,
    },
    CreateFormat {
        extension: "tar.xz",
        container: "tar",
        encryption: false,
    },
    CreateFormat {
        extension: "tar.zst",
        container: "tar",
        encryption: false,
    },
];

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

struct JobWriter<'a> {
    inner: &'a mut dyn Write,
    job: Option<&'a Job>,
}

impl Write for JobWriter<'_> {
    fn write(&mut self, buffer: &[u8]) -> std::io::Result<usize> {
        if let Some(job) = self.job {
            if job.is_cancelled() {
                return Err(std::io::Error::new(
                    std::io::ErrorKind::Other,
                    "main.operation_canceled",
                ));
            }
        }
        let written = self.inner.write(buffer)?;
        if let Some(job) = self.job {
            job.add_done(written as i64);
        }
        Ok(written)
    }

    fn flush(&mut self) -> std::io::Result<()> {
        self.inner.flush()
    }
}

// ---------------------------------------------------------------------------
// Temporary directories and archive writing
// ---------------------------------------------------------------------------

struct TempDir {
    path: PathBuf,
    keep: bool,
}

impl TempDir {
    fn create_in(parent: &Path, prefix: &str) -> AResult<Self> {
        for _ in 0..200 {
            let candidate = parent.join(format!("{prefix}{}", unique_token()));
            let mut builder = fs::DirBuilder::new();
            #[cfg(unix)]
            {
                use std::os::unix::fs::DirBuilderExt;
                builder.mode(0o700);
            }
            match builder.create(&candidate) {
                Ok(()) => {
                    return Ok(Self {
                        path: candidate,
                        keep: false,
                    })
                }
                Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => continue,
                Err(error) => return fail(error.to_string()),
            }
        }
        fail("main.could_not_create_a_temporary_folder")
    }

    fn create_temp(prefix: &str) -> AResult<Self> {
        Self::create_in(&std::env::temp_dir(), prefix)
    }

    fn create_staging(prefix: &str) -> AResult<Self> {
        let root = if in_flatpak_sandbox() {
            staging_cache_root()?
        } else {
            std::env::temp_dir()
        };
        Self::create_in(&root, prefix)
    }

    fn path(&self) -> &Path {
        &self.path
    }

    fn path_string(&self) -> String {
        self.path.to_string_lossy().into_owned()
    }

    fn keep(&mut self) {
        self.keep = true;
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        if !self.keep {
            let _ = fs::remove_dir_all(&self.path);
        }
    }
}

fn in_flatpak_sandbox() -> bool {
    std::env::var_os("FLATPAK_ID").is_some() || Path::new("/.flatpak-info").exists()
}

fn staging_cache_root() -> AResult<PathBuf> {
    // Flatpak's /tmp is private to the sandbox, so staged files referenced by
    // the host clipboard, drag-and-drop or xdg-open must live in a location
    // that is visible outside the sandbox (the app cache directory is).
    let base = std::env::var_os("XDG_CACHE_HOME")
        .filter(|value| !value.is_empty())
        .map(PathBuf::from)
        .or_else(|| {
            std::env::var_os("HOME")
                .filter(|value| !value.is_empty())
                .map(|home| PathBuf::from(home).join(".cache"))
        })
        .unwrap_or_else(std::env::temp_dir);
    let root = base.join("rainfall-antares").join("staging");
    fs::create_dir_all(&root).map_err(|error| ArchiveError::new(error.to_string()))?;
    Ok(root)
}

fn copy_file_with_job(source: &Path, destination: &Path, job: Option<&Job>) -> AResult<()> {
    let mut input = File::open(source).map_err(archive_io_error)?;
    let mut output = File::create(destination).map_err(archive_io_error)?;
    let mut buffer = [0u8; 128 * 1024];
    loop {
        if job.is_some_and(Job::is_cancelled) {
            return cancelled();
        }
        let count = input.read(&mut buffer).map_err(archive_io_error)?;
        if count == 0 {
            break;
        }
        output
            .write_all(&buffer[..count])
            .map_err(archive_io_error)?;
    }
    Ok(())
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

fn link_file(source: &str, destination: &str) -> std::io::Result<()> {
    // QFile::link creates a symbolic link on Unix.
    #[cfg(unix)]
    {
        std::os::unix::fs::symlink(source, destination)
    }
    #[cfg(not(unix))]
    {
        fs::hard_link(source, destination).or_else(|_| fs::copy(source, destination).map(|_| ()))
    }
}

// ---------------------------------------------------------------------------
// Listing
// ---------------------------------------------------------------------------

#[derive(Clone)]
struct Listing {
    entries: Vec<Value>,
    type_: String,
    source: String,
    raw: bool,
    multipart: bool,
    encrypted_headers: bool,
    format_code: c_int,
    filter_code: c_int,
    method: String,
    backend: BackendKind,
}

impl Listing {
    fn index(&self) -> std::collections::HashMap<&str, &Value> {
        self.entries
            .iter()
            .filter_map(|v| Some((v["fullPath"].as_str()?, v)))
            .collect()
    }
}

impl Default for Listing {
    fn default() -> Self {
        Self {
            entries: Vec::new(),
            type_: String::new(),
            source: String::new(),
            raw: false,
            multipart: false,
            encrypted_headers: false,
            format_code: 0,
            filter_code: sys::ARCHIVE_FILTER_NONE,
            method: String::new(),
            backend: BackendKind::LibArchive,
        }
    }
}

fn adjust_mode_type(mode: &str, directory: bool) -> String {
    let mut chars: Vec<char> = mode.chars().collect();
    if chars.len() < 10 {
        return mode.to_string();
    }
    if directory && chars[0] != 'd' {
        chars[0] = 'd';
        return chars.into_iter().collect();
    }
    if !directory && chars[0] == 'd' {
        chars[0] = '-';
        return chars.into_iter().collect();
    }
    mode.to_string()
}

// ---------------------------------------------------------------------------
// Built-in multi-volume reader (split .001 parts and .z01 split ZIPs)
// ---------------------------------------------------------------------------

#[derive(Debug, Clone)]
struct VolumeInfo {
    path: PathBuf,
    start: u64,
    len: u64,
}

struct VolumeReader {
    volumes: Vec<VolumeInfo>,
    total_len: u64,
    position: u64,
    cached_index: Option<usize>,
    cached_file: Option<File>,
    cached_position: u64,
}

impl VolumeReader {
    fn open(paths: &[PathBuf]) -> AResult<Self> {
        if paths.len() < 2 {
            return fail("archive.could_not_read_the_archive_contents");
        }
        let mut volumes = Vec::with_capacity(paths.len());
        let mut start: u64 = 0;
        for path in paths {
            let metadata =
                fs::metadata(path).map_err(|error| ArchiveError::new(error.to_string()))?;
            if !metadata.is_file() {
                return fail("archive.could_not_read_the_archive_contents");
            }
            let len = metadata.len();
            volumes.push(VolumeInfo {
                path: path.clone(),
                start,
                len,
            });
            start = start
                .checked_add(len)
                .ok_or_else(|| ArchiveError::new("archive.could_not_read_the_archive_contents"))?;
        }
        Ok(Self {
            volumes,
            total_len: start,
            position: 0,
            cached_index: None,
            cached_file: None,
            cached_position: 0,
        })
    }

    fn volume_index_for(&self, position: u64) -> Option<usize> {
        if position >= self.total_len {
            return None;
        }
        let index = self
            .volumes
            .partition_point(|volume| volume.start + volume.len <= position);
        let volume = self.volumes.get(index)?;
        if position >= volume.start && position < volume.start + volume.len {
            Some(index)
        } else {
            None
        }
    }
}

impl Read for VolumeReader {
    fn read(&mut self, buffer: &mut [u8]) -> std::io::Result<usize> {
        if buffer.is_empty() {
            return Ok(0);
        }
        let mut total = 0usize;
        while total < buffer.len() {
            let Some(index) = self.volume_index_for(self.position) else {
                break;
            };
            if self.cached_index != Some(index) {
                self.cached_file = Some(File::open(&self.volumes[index].path)?);
                self.cached_index = Some(index);
                self.cached_position = 0;
            } else if self.cached_file.is_none() {
                self.cached_file = Some(File::open(&self.volumes[index].path)?);
                self.cached_position = 0;
            }
            let volume = &self.volumes[index];
            let local = self.position - volume.start;
            let remaining = (volume.len - local) as usize;
            let wanted = remaining.min(buffer.len() - total);
            if wanted == 0 {
                break;
            }
            let file = self.cached_file.as_mut().expect("opened volume");
            if self.cached_position != local {
                file.seek(SeekFrom::Start(local))?;
                self.cached_position = local;
            }
            let count = file.read(&mut buffer[total..total + wanted])?;
            if count == 0 {
                break;
            }
            self.position += count as u64;
            self.cached_position += count as u64;
            total += count;
        }
        Ok(total)
    }
}

impl Seek for VolumeReader {
    fn seek(&mut self, position: SeekFrom) -> std::io::Result<u64> {
        let target = match position {
            SeekFrom::Start(offset) => offset as i128,
            SeekFrom::Current(offset) => self.position as i128 + offset as i128,
            SeekFrom::End(offset) => self.total_len as i128 + offset as i128,
        };
        if target < 0 || target > u64::MAX as i128 {
            return Err(std::io::Error::new(
                std::io::ErrorKind::InvalidInput,
                "invalid seek position",
            ));
        }
        self.position = target as u64;
        Ok(self.position)
    }
}

enum ArchiveReader {
    File(File),
    Volumes(VolumeReader),
}

impl Read for ArchiveReader {
    fn read(&mut self, buffer: &mut [u8]) -> std::io::Result<usize> {
        match self {
            ArchiveReader::File(file) => file.read(buffer),
            ArchiveReader::Volumes(reader) => reader.read(buffer),
        }
    }
}

impl Seek for ArchiveReader {
    fn seek(&mut self, position: SeekFrom) -> std::io::Result<u64> {
        match self {
            ArchiveReader::File(file) => file.seek(position),
            ArchiveReader::Volumes(reader) => reader.seek(position),
        }
    }
}

fn collect_z_split_parts(parent: &Path, stem: &str) -> Vec<PathBuf> {
    let mut volumes = Vec::new();
    for number in 1..=9999u32 {
        let name = if number < 100 {
            format!("{stem}.z{number:02}")
        } else {
            format!("{stem}.z{number}")
        };
        let candidate = parent.join(name);
        if !candidate.is_file() {
            break;
        }
        volumes.push(candidate);
    }
    volumes
}

/// Detects split archives created by 7-Zip/WinRAR-style chunking
/// (`name.zip.001`, `.002`, ...), Info-ZIP/WinZip split ZIPs
/// (`name.z01`, ..., `name.zip`), and opening any part of such a set.
fn detect_volumes(path: &str) -> Option<Vec<PathBuf>> {
    let path_object = Path::new(path);
    let file_name = path_object.file_name()?.to_string_lossy();
    let (stem, suffix) = split_ext(&file_name);
    let parent = path_object.parent().unwrap_or_else(|| Path::new(""));
    let lower = suffix.to_ascii_lowercase();

    if lower == "zip" {
        let parts = collect_z_split_parts(parent, stem);
        if !parts.is_empty() {
            let mut volumes = parts;
            volumes.push(path_object.to_path_buf());
            return Some(volumes);
        }
    } else if lower.len() >= 2
        && lower.as_bytes()[0] == b'z'
        && lower[1..].bytes().all(|byte| byte.is_ascii_digit())
    {
        let parts = collect_z_split_parts(parent, stem);
        if !parts.is_empty() {
            let lower_final = parent.join(format!("{stem}.zip"));
            let upper_final = parent.join(format!("{stem}.ZIP"));
            let final_path = if lower_final.is_file() {
                lower_final
            } else if upper_final.is_file() {
                upper_final
            } else {
                return None;
            };
            let mut volumes = parts;
            volumes.push(final_path);
            return Some(volumes);
        }
    }

    if suffix.len() >= 2 && suffix.bytes().all(|byte| byte.is_ascii_digit()) {
        let width = suffix.len();
        let first = parent.join(format!("{stem}.{:0width$}", 1, width = width));
        if !first.is_file() {
            return None;
        }
        let mut volumes = Vec::new();
        let mut number: u64 = 1;
        while number <= 1_000_000 {
            let candidate = parent.join(format!("{stem}.{:0width$}", number, width = width));
            if !candidate.is_file() {
                break;
            }
            volumes.push(candidate);
            number += 1;
        }
        if volumes.len() >= 2 {
            return Some(volumes);
        }
    }
    None
}

fn open_source(path: &str) -> AResult<Box<ArchiveReader>> {
    if let Some(volumes) = detect_volumes(path) {
        let reader = VolumeReader::open(&volumes)?;
        return Ok(Box::new(ArchiveReader::Volumes(reader)));
    }
    let file = File::open(path).map_err(|error| ArchiveError::new(error.to_string()))?;
    Ok(Box::new(ArchiveReader::File(file)))
}

fn archive_volume_size(path: &str) -> u64 {
    if let Some(volumes) = detect_volumes(path) {
        let mut total = 0u64;
        for volume in volumes {
            if let Ok(metadata) = fs::metadata(&volume) {
                total = total.saturating_add(metadata.len());
            }
        }
        return total;
    }
    fs::metadata(path)
        .map(|metadata| metadata.len())
        .unwrap_or(0)
}

// ---------------------------------------------------------------------------
// Pure Rust backends: ZIP and TAR/TAR.GZ
// ---------------------------------------------------------------------------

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

fn collect_entries_from_roots(
    roots: &[(String, String, bool)],
    job: Option<&Job>,
) -> AResult<Vec<Value>> {
    let mut entries = Vec::new();
    for (index, (_, absolute, _)) in roots.iter().enumerate() {
        if job.is_some_and(Job::is_cancelled) {
            return cancelled();
        }
        let path = Path::new(absolute);
        let name = file_name(absolute);
        collect_source(&mut entries, path, &name, index as i64, job)?;
    }
    Ok(entries)
}

fn entry_mtime_seconds(entry: &Value) -> i64 {
    let source = str_field(entry, "source");
    fs::metadata(&source)
        .ok()
        .and_then(|metadata| metadata.modified().ok())
        .and_then(|time| time.duration_since(UNIX_EPOCH).ok())
        .map(|duration| duration.as_secs() as i64)
        .unwrap_or(0)
}

fn list_archive(path: &str, password: &str, job: Option<&Job>) -> AResult<Listing> {
    let multipart = detect_volumes(path).is_some();
    let mut input = open_source(path)?;
    let mut header = [0u8; 8];
    let count = input
        .read(&mut header)
        .map_err(|error| ArchiveError::new(error.to_string()))?;
    let header = &header[..count];
    if header.is_empty() {
        return fail("archive.no_valid_archive_was_recognized");
    }

    let current_behavior = behavior();
    let backends = current_behavior.enabled_backends();
    if backends.is_empty() {
        return fail("archive.no_backend");
    }
    let mut errors: Vec<ArchiveError> = Vec::new();
    for kind in backends {
        if !kind.driver().accepts_file(path, header, multipart) {
            continue;
        }
        match kind.driver().list(path, password, job) {
            Ok(mut result) => {
                result.backend = kind;
                result.multipart |= multipart;
                return Ok(result);
            }
            Err(e)
                if e.cancelled
                    || (matches!(kind, BackendKind::Rar | BackendKind::ArcMax)
                        && e.password_required) =>
            {
                return Err(e)
            }
            Err(e) => errors.push(e),
        }
    }
    if let Some(error) = errors.iter().find(|error| error.password_required).cloned() {
        return Err(error);
    }
    if let Some(error) = errors
        .iter()
        .find(|error| !error.unsupported && !error.backend_unavailable)
        .cloned()
    {
        return Err(error);
    }
    if let Some(error) = errors.into_iter().find(|error| !error.unsupported) {
        return Err(error);
    }
    fail("archive.no_valid_archive_was_recognized")
}

// ---------------------------------------------------------------------------
// Extraction
// ---------------------------------------------------------------------------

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

/// Index the selection once: selecting all N files must not require N² path comparisons.
struct Selection<'a> {
    // exact path -> (include descendants, already seen)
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

fn extract_trailing_slash_file(
    listing: &Listing,
    path: &str,
    output: &str,
    password: &str,
    job: Option<&Job>,
) -> AResult<bool> {
    let looks_like_zip = listing.format_code == sys::ARCHIVE_FORMAT_ZIP
        || listing.type_ == "zip"
        || listing.source.to_ascii_lowercase().ends_with(".zip");
    if looks_like_zip {
        if let Ok(file) = open_source(&listing.source) {
            if let Ok(mut archive) = zip::ZipArchive::new(file) {
                let mut found = None;
                for index in 0..archive.len() {
                    if let Ok(entry) = archive.by_index(index) {
                        if entry.name().is_ok_and(|name| normalize(&name) == path) {
                            found = Some(index);
                            break;
                        }
                    }
                }
                if let Some(index) = found {
                    write_file(output, |out| {
                        let options = zip::ZipReadOptions::new()
                            .ignore_crc32(behavior().allow_crc_errors);
                        let mut entry = archive
                            .by_index_with_options(index, options)
                            .map_err(|error| ArchiveError::new(error.to_string()))?;
                        let mut writer = JobWriter { inner: out, job };
                        std::io::copy(&mut entry, &mut writer).map_err(archive_io_error)?;
                        Ok(())
                    })?;
                    return Ok(true);
                }
            }
        }
    }
    let _ = password;
    // TAR archives: libarchive treats the entry as a directory and does not
    // return its data. Read the raw tar header and data block ourselves so the
    // file content is preserved when the trailing slash is not treated as a
    // folder.
    let mut source = open_source(&listing.source)?;
    let mut bytes = Vec::new();
    source
        .read_to_end(&mut bytes)
        .map_err(|error| ArchiveError::new(error.to_string()))?;
    let mut offset = 0usize;
    while offset + 512 <= bytes.len() {
        let header = &bytes[offset..offset + 512];
        if header.iter().all(|byte| *byte == 0) {
            break;
        }
        let text = |range: std::ops::Range<usize>| -> String {
            let field = &header[range];
            let end = field
                .iter()
                .position(|byte| *byte == 0)
                .unwrap_or(field.len());
            String::from_utf8_lossy(&field[..end]).trim().to_string()
        };
        let name = text(0..100);
        let prefix = text(345..500);
        let full_name = if prefix.is_empty() {
            name
        } else {
            format!("{prefix}/{name}")
        };
        let size = usize::from_str_radix(&text(124..136), 8).unwrap_or(0);
        let data_start = offset + 512;
        let data_end = data_start.saturating_add(size).min(bytes.len());
        if normalize(&full_name) == path {
            let data = &bytes[data_start..data_end];
            let allow_cancel = job.is_some();
            write_file(output, |file| {
                if allow_cancel {
                    if let Some(job) = job {
                        if job.is_cancelled() {
                            return cancelled();
                        }
                    }
                }
                if let Err(error) = file.write_all(data) {
                    return fail(error.to_string());
                }
                if let Some(job) = job {
                    job.add_done(data.len() as i64);
                }
                Ok(())
            })?;
            return Ok(true);
        }
        let blocks = size.div_ceil(512);
        offset = data_start + blocks * 512;
    }
    Ok(false)
}

fn extraction_total(listing: &Listing, items: &[Value]) -> i64 {
    let mut seen: BTreeSet<String> = BTreeSet::new();
    let mut total: i64 = 0;
    let mut selection = Selection::new(items);
    for value in &listing.entries {
        let path = str_field(value, "fullPath");
        if !selection.mark(&path) {
            continue;
        }
        if !seen.insert(path) || item_is_dir(value) {
            continue;
        }
        let size = i64_field(value, "size");
        if size > 0 {
            total = total.saturating_add(size);
        }
    }
    total
}

fn extract(
    listing: &Listing,
    items: &[Value],
    destination: &str,
    password: &str,
    job: Option<&Job>,
) -> AResult<Vec<String>> {
    if let Some(job) = job {
        job.reset_done();
        job.set_total(extraction_total(listing, items));
    }
    if job.map_or(false, |job| job.is_cancelled()) {
        return cancelled();
    }
    let mut targets = Vec::new();
    for value in items {
        targets.push(target_path(destination, &str_field(value, "fullPath"))?);
    }
    listing
        .backend
        .driver()
        .extract(listing, items, destination, password, job)?;
    Ok(targets)
}

fn file_crc32(path: &Path) -> AResult<u32> {
    let mut file = File::open(path).map_err(archive_io_error)?;
    let mut hasher = crc32fast::Hasher::new();
    let mut buffer = [0u8; 64 * 1024];
    loop {
        let count = file.read(&mut buffer).map_err(archive_io_error)?;
        if count == 0 {
            break;
        }
        hasher.update(&buffer[..count]);
    }
    Ok(hasher.finalize())
}

fn test_error(path: &str, kind: &str, detail: &str) -> Value {
    json!({"path": path, "kind": kind, "detail": detail})
}

fn archive_test_result(listing: &Listing, errors: Vec<Value>, files: usize) -> Value {
    if errors.is_empty() {
        json!({
            "path": listing.source,
            "ok": true,
            "testedEntries": files,
            "errors": [],
        })
    } else {
        json!({
            "path": listing.source,
            "ok": false,
            "testedEntries": files,
            "errors": errors,
        })
    }
}

fn test_archive(listing: &Listing, password: &str, job: Option<&Job>) -> AResult<Value> {
    if listing.entries.is_empty() {
        return Ok(archive_test_result(listing, Vec::new(), 0));
    }
    let staging = TempDir::create_temp("antares-test-")?;
    let targets = match extract(
        listing,
        &listing.entries,
        &staging.path_string(),
        password,
        job,
    ) {
        Ok(targets) => targets,
        Err(error) => {
            if error.cancelled || error.password_required {
                return Err(error);
            }
            let current = job.map(Job::label).unwrap_or_default();
            let path = if listing
                .entries
                .iter()
                .any(|entry| str_field(entry, "fullPath") == current)
            {
                current
            } else {
                String::new()
            };
            let kind = if is_crc_error(&error.message) {
                "crc"
            } else if is_truncated_error(&error.message) {
                "truncated"
            } else {
                "error"
            };
            return Ok(archive_test_result(
                listing,
                vec![test_error(&path, kind, &error.message)],
                0,
            ));
        }
    };

    let mut errors = Vec::new();
    let mut files = 0usize;
    for (entry, target) in listing.entries.iter().zip(targets.iter()) {
        if job.map_or(false, |job| job.is_cancelled()) {
            return cancelled();
        }
        if item_is_dir(entry) {
            continue;
        }
        let mode = str_field(entry, "mode");
        if mode.starts_with('l')
            || mode.starts_with('c')
            || mode.starts_with('b')
            || mode.starts_with('p')
            || mode.starts_with('s')
        {
            continue;
        }
        files += 1;
        let full_path = str_field(entry, "fullPath");
        let Ok(metadata) = fs::metadata(target) else {
            errors.push(test_error(
                &full_path,
                "truncated",
                "archive.could_not_read_the_archive_contents",
            ));
            continue;
        };
        let declared_size = i64_field(entry, "size");
        if declared_size >= 0 && metadata.len() != declared_size as u64 {
            let kind = if metadata.len() < declared_size as u64 {
                "truncated"
            } else {
                "error"
            };
            errors.push(test_error(&full_path, kind, "archive.size_mismatch"));
            continue;
        }
        let crc_text = str_field(entry, "crc32");
        if !crc_text.is_empty() {
            if let Ok(expected) = u32::from_str_radix(crc_text.trim(), 16) {
                match file_crc32(Path::new(target)) {
                    Ok(actual) if actual != expected => {
                        errors.push(test_error(&full_path, "crc", ""));
                    }
                    Ok(_) => {}
                    Err(error) => {
                        if error.cancelled {
                            return cancelled();
                        }
                        errors.push(test_error(&full_path, "error", &error.message));
                    }
                }
            }
        }
    }
    if job.map_or(false, |job| job.is_cancelled()) {
        return cancelled();
    }
    Ok(archive_test_result(listing, errors, files))
}

// ---------------------------------------------------------------------------
// Editing (add / rename / delete)
// ---------------------------------------------------------------------------

fn can_edit(listing: &Listing) -> bool {
    let current_behavior = behavior();
    current_behavior.backend_enabled(BackendKind::SevenZip)
        && seven_zip_available()
        && !listing.multipart
        && (listing.type_ == "zip" || listing.type_ == "7z" || listing.type_ == "tar")
}

fn browse(listing: &Listing) -> Value {
    json!({
        "entries": listing.entries,
        "writable": can_edit(listing),
    })
}

fn verify_password(listing: &Listing, password: &str) -> AResult<()> {
    for value in &listing.entries {
        if !bool_field(value, "encrypted") {
            continue;
        }
        if password.is_empty() {
            return require_password();
        }
        return listing
            .backend
            .driver()
            .verify_encrypted(listing, value, password);
    }
    Ok(())
}

fn collect_source(
    additions: &mut Vec<Value>,
    source: &Path,
    path: &str,
    group: i64,
    job: Option<&Job>,
) -> AResult<()> {
    if job.is_some_and(Job::is_cancelled) {
        return cancelled();
    }
    let metadata = fs::metadata(source).ok();
    let directory = metadata.as_ref().map(|m| m.is_dir()).unwrap_or(false);
    let size = metadata.as_ref().map(|m| m.len() as i64).unwrap_or(0);
    let modified = metadata
        .as_ref()
        .and_then(|m| m.modified().ok())
        .map(iso_from_system_time);
    let mut incoming = describe(path, path, directory, size, modified);
    if let Value::Object(ref mut map) = incoming {
        map.insert(
            "source".to_string(),
            Value::String(absolute_lexical(&source.to_string_lossy())),
        );
        map.insert("id".to_string(), Value::String(additions.len().to_string()));
        map.insert("group".to_string(), json!(group));
    }
    additions.push(incoming);
    if !directory {
        return Ok(());
    }

    let mut children: Vec<PathBuf> = Vec::new();
    if let Ok(read_dir) = fs::read_dir(source) {
        for entry in read_dir.flatten() {
            let file_type = match entry.file_type() {
                Ok(file_type) => file_type,
                Err(_) => continue,
            };
            if file_type.is_symlink() {
                continue;
            }
            if file_type.is_dir() || file_type.is_file() {
                children.push(entry.path());
            }
        }
    }
    children.sort_by(|left, right| left.file_name().cmp(&right.file_name()));
    for child in children {
        let name = child
            .file_name()
            .map(|name| name.to_string_lossy().into_owned())
            .unwrap_or_default();
        let child_path = format!("{path}/{name}");
        collect_source(additions, &child, &child_path, group, job)?;
    }
    Ok(())
}

fn plan_add(listing: &Listing, request: &Value, job: Option<&Job>) -> AResult<Vec<Value>> {
    let mut additions: Vec<Value> = Vec::new();
    let archive = canonical_path(&listing.source);
    let workspace = canonical_path(&std::env::temp_dir().to_string_lossy());
    let directory = str_field(request, "directory");
    let paths = request
        .get("paths")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    let mut sources: BTreeSet<String> = BTreeSet::new();

    for (group_index, value) in paths.iter().enumerate() {
        if job.is_some_and(Job::is_cancelled) {
            return cancelled();
        }
        let raw_path = value.as_str().unwrap_or("").to_string();
        let source = absolute_lexical(&raw_path);
        let resolved = canonical_path(&raw_path);
        let prefix = if resolved.ends_with('/') {
            resolved.clone()
        } else {
            format!("{resolved}/")
        };
        let metadata = fs::metadata(&source).ok();
        let exists = metadata.is_some();
        let is_dir = metadata.as_ref().map(|m| m.is_dir()).unwrap_or(false);
        let is_file = metadata.as_ref().map(|m| m.is_file()).unwrap_or(false);
        if !exists
            || resolved == archive
            || sources.contains(&source)
            || (!is_dir && !is_file)
            || (is_dir
                && (archive.starts_with(&prefix)
                    || workspace.starts_with(&prefix)
                    || workspace == resolved))
        {
            continue;
        }
        sources.insert(source.clone());
        let name = file_name(&raw_path);
        let target = if directory.is_empty() {
            name
        } else {
            format!("{directory}/{name}")
        };
        collect_source(
            &mut additions,
            Path::new(&source),
            &target,
            group_index as i64,
            job,
        )?;
    }
    if additions.is_empty() {
        return fail("archive.there_are_no_files_to_add");
    }
    Ok(additions)
}

fn stored_directory_path(item: &Value) -> String {
    let mut stored = match item.get("storedPath").and_then(Value::as_str) {
        Some(stored) => stored.to_string(),
        None => str_field(item, "fullPath"),
    };
    if item_is_dir(item) {
        while stored.ends_with('/') || stored.ends_with('\\') {
            stored.pop();
        }
    }
    stored
}

fn edit_archive(
    listing: &Listing,
    request: &Value,
    password: &str,
    added_count: &mut usize,
    job: Option<&Job>,
) -> AResult<Listing> {
    if !can_edit(listing) {
        return fail("archive.this_archive_can_only_be_browsed_and_extracted");
    }
    if job.is_some_and(Job::is_cancelled) {
        return cancelled();
    }
    verify_password(listing, password)?;

    let canonical = canonical_path(&listing.source);
    let original_path = if canonical.is_empty() {
        absolute_lexical(&listing.source)
    } else {
        canonical
    };
    let original_meta =
        fs::metadata(&original_path).map_err(|error| ArchiveError::new(error.to_string()))?;
    let source_size = original_meta.len();
    let source_time = original_meta.modified().ok();
    let parent = dir_of(&original_path);
    let parent_path = if parent.is_empty() {
        PathBuf::from(".")
    } else {
        PathBuf::from(&parent)
    };
    let workspace = TempDir::create_in(&parent_path, ".antares-edit-")?;
    let staged = join_path(&workspace.path_string(), &file_name(&original_path));
    copy_file_with_job(Path::new(&original_path), Path::new(&staged), job)?;
    let _ = fs::set_permissions(&staged, original_meta.permissions());

    let operation = str_field(request, "operation");
    let items = request
        .get("items")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();

    if operation == "add" {
        let inputs = TempDir::create_temp("antares-inputs-")?;
        let working_directory = inputs.path().to_path_buf();
        let directory = str_field(request, "directory");
        let approvals = request.get("approvals").and_then(Value::as_object).cloned();
        let mut plan = AdditionPlan::new(&listing.entries);
        let candidates = plan_add(listing, request, job)?;
        for incoming in &candidates {
            if job.is_some_and(Job::is_cancelled) {
                return cancelled();
            }
            if plan.is_skipped(incoming) {
                continue;
            }
            let existing = plan.conflict(incoming);
            let id = str_field(incoming, "id");
            let approval_json = approvals
                .as_ref()
                .and_then(|map| map.get(&id))
                .cloned()
                .unwrap_or_else(empty_object);
            let action = str_field(&approval_json, "action");
            let existing_empty = existing
                .as_object()
                .map(|object| object.is_empty())
                .unwrap_or(true);
            let approval_empty = approval_json
                .as_object()
                .map(|object| object.is_empty())
                .unwrap_or(true);
            if (!existing_empty || !approval_empty)
                && (approval_json.get("existing") != Some(&existing)
                    || approval_json.get("incoming") != Some(incoming)
                    || (action != "skip" && action != "replace"))
            {
                return fail("archive.an_unconfirmed_name_conflict_was_found_try_addin");
            }
            plan.apply(incoming, action == "skip");
        }

        let mut paths: Vec<String> = Vec::new();
        let mut roots: BTreeSet<String> = BTreeSet::new();
        let mut add_total: i64 = 0;
        let working_string = working_directory.to_string_lossy().into_owned();
        for (key, item) in plan.accepted.iter() {
            if job.is_some_and(Job::is_cancelled) {
                return cancelled();
            }
            let local = target_path(&working_string, key)?;
            if item_is_dir(item) {
                if fs::create_dir_all(&local).is_err() {
                    return fail("archive.could_not_create_the_destination_folder");
                }
            } else {
                if let Some(parent) = Path::new(&local).parent() {
                    if !parent.as_os_str().is_empty() && fs::create_dir_all(parent).is_err() {
                        return fail("archive.could_not_create_the_destination_folder");
                    }
                }
                let source = str_field(item, "source");
                if link_file(&source, &local).is_err() {
                    return fail("archive.could_not_read_the_file_to_add");
                }
                add_total = add_total.saturating_add(i64_field(item, "size").max(0));
            }

            let relative = if directory.is_empty() {
                key.clone()
            } else {
                key.strip_prefix(&format!("{directory}/"))
                    .unwrap_or(key)
                    .to_string()
            };
            let root = relative.split('/').next().unwrap_or("").to_string();
            if roots.contains(&root) {
                continue;
            }
            roots.insert(root.clone());
            paths.push(format!(
                "-i!{}",
                if directory.is_empty() {
                    root
                } else {
                    format!("{directory}/{root}")
                }
            ));
        }
        *added_count = paths.len();
        if paths.is_empty() {
            return Ok(listing.clone());
        }
        if !plan.replacements.is_empty() {
            let mut remove: Vec<String> = vec!["d".into(), "-spd".into(), "-ssc".into()];
            if job.is_some() {
                remove.push("-bsp1".into());
            }
            for item in plan.replacements.values() {
                remove.push(format!("-i!{}", stored_directory_path(item)));
            }
            remove.push("--".into());
            remove.push(staged.clone());
            seven_zip(&remove, None, -1, password, None, job)?;
        }
        let mut arguments: Vec<String> = vec![
            "a".into(),
            "-sae".into(),
            format!("-t{}", listing.type_),
            "-y".into(),
            "-spd".into(),
            "-ssc".into(),
        ];
        if job.is_some() {
            arguments.push("-bsp1".into());
        }
        if !password.is_empty() {
            arguments.push("-p".into());
            if listing.type_ == "zip" {
                arguments.push("-mem=AES256".into());
            }
            if listing.encrypted_headers {
                arguments.push("-mhe=on".into());
            }
        }
        arguments.extend(paths);
        arguments.push("--".into());
        arguments.push(staged.clone());
        if let Some(job) = job {
            job.reset_done();
            job.set_total(add_total);
        }
        seven_zip(&arguments, None, -1, password, Some(&working_directory), job)?;
    } else {
        if items.is_empty() {
            return fail("archive.the_selected_archive_item_could_not_be_found");
        }
        let mut paths: BTreeSet<String> = BTreeSet::new();
        for value in &listing.entries {
            let mut path = str_field(value, "fullPath");
            while !path.is_empty() && !paths.contains(&path) {
                paths.insert(path.clone());
                let slash = path.rfind('/');
                path = match slash {
                    Some(index) => path[..index].to_string(),
                    None => String::new(),
                };
            }
        }
        let names = request
            .get("names")
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default();
        if operation == "rename" && names.len() != items.len() {
            return fail("archive.enter_a_valid_filename");
        }
        let mut destinations: BTreeSet<String> = BTreeSet::new();
        let mut arguments: Vec<String> = vec![
            if operation == "rename" { "rn" } else { "d" }.to_string(),
            "-spd".to_string(),
        ];
        if job.is_some() {
            arguments.push("-bsp1".into());
        }
        let mut renames: Vec<String> = Vec::new();
        for (index, item) in items.iter().enumerate() {
            let path = str_field(item, "fullPath");
            let stored = stored_directory_path(item);
            if !paths.contains(&path) {
                return fail("archive.the_selected_archive_item_could_not_be_found");
            }
            if operation == "delete" {
                arguments.push(format!("-i!{stored}"));
                continue;
            }
            let name = names
                .get(index)
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_string();
            if name.trim().is_empty()
                || name == "."
                || name == ".."
                || name.contains('/')
                || name.contains('\\')
                || name.contains('\0')
            {
                return fail("archive.enter_a_valid_filename");
            }
            let renamed = match path.rfind('/') {
                Some(index) => format!("{}{}", &path[..=index], name),
                None => name.clone(),
            };
            if renamed == path {
                continue;
            }
            if paths.contains(&renamed) || destinations.contains(&renamed) {
                return fail("archive.an_item_with_that_name_already_exists_in_the_arc");
            }
            destinations.insert(renamed.clone());
            renames.push(stored);
            renames.push(renamed);
        }
        if operation == "rename" && renames.is_empty() {
            return Ok(listing.clone());
        }
        arguments.push("--".into());
        arguments.push(staged.clone());
        arguments.extend(renames);
        seven_zip(&arguments, None, -1, password, None, job)?;
    }

    if job.is_some_and(Job::is_cancelled) {
        return cancelled();
    }
    let updated = list_archive(&staged, password, job)?;
    if job.is_some_and(Job::is_cancelled) {
        return cancelled();
    }
    let current =
        fs::metadata(&original_path).map_err(|error| ArchiveError::new(error.to_string()))?;
    if current.len() != source_size || current.modified().ok() != source_time {
        return fail("archive.another_program_changed_the_archive_reopen_it_an");
    }
    fs::rename(&staged, &original_path)
        .map_err(|_| ArchiveError::new("archive.could_not_save_the_modified_archive"))?;
    Ok(updated)
}

// ---------------------------------------------------------------------------
// Creation
// ---------------------------------------------------------------------------

fn prepare_create_roots(
    parent: &Path,
    sources: &[Value],
    archive: &str,
    workspace: &Path,
) -> AResult<Vec<(String, String, bool)>> {
    let parent_canonical = canonical_path(&parent.to_string_lossy());
    let archive_canonical = canonical_path(archive);
    let workspace_canonical = canonical_path(&workspace.to_string_lossy());
    let mut roots = Vec::new();
    for value in sources {
        let raw = value.as_str().unwrap_or("").to_string();
        let source_absolute = absolute_lexical(&raw);
        let metadata = fs::metadata(&source_absolute).ok();
        let is_dir = metadata.as_ref().map(|m| m.is_dir()).unwrap_or(false);
        let is_file = metadata.as_ref().map(|m| m.is_file()).unwrap_or(false);
        let resolved = canonical_path(&raw);
        let prefix = if resolved.ends_with('/') {
            resolved.clone()
        } else {
            format!("{resolved}/")
        };
        if is_dir
            && (parent_canonical == resolved
                || parent_canonical.starts_with(&prefix)
                || workspace_canonical == resolved
                || workspace_canonical.starts_with(&prefix))
        {
            return fail("archive.the_selected_folder_contains_the_save_location");
        }
        if !is_file && !is_dir {
            return fail("archive.could_not_read_the_file_to_add");
        }
        if !archive_canonical.is_empty() && resolved == archive_canonical {
            return fail("archive.could_not_read_the_file_to_add");
        }
        let name = file_name(&raw);
        if name.is_empty() {
            return fail("archive.could_not_read_the_file_to_add");
        }
        roots.push((name, source_absolute, is_dir));
    }
    Ok(roots)
}

fn create_archive(path: &str, request: &Value, job: Option<&Job>) -> AResult<Value> {
    let format = str_field(request, "format");
    let choice = CREATE_FORMATS
        .iter()
        .find(|choice| choice.extension == format)
        .ok_or_else(|| {
            ArchiveError::new("archive.creating_archives_in_this_format_is_unsupported")
        })?;
    let password = str_field(request, "password");
    let hidden = bool_field(request, "encryptHeaders");
    let level = request
        .get("compressionLevel")
        .and_then(Value::as_i64)
        .map(|value| value.clamp(0, 9) as i32);
    let sources = request
        .get("paths")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    if (!password.is_empty()
        && (!choice.encryption
            || sources.is_empty()
            || password.contains('\n')
            || password.contains('\r')
            || password.contains('\0')))
        || (hidden && (format != "7z" || password.is_empty()))
    {
        return fail("archive.invalid_encryption_settings");
    }

    let directory = dir_of(path);
    let parent = if directory.is_empty() {
        PathBuf::from(".")
    } else {
        PathBuf::from(&directory)
    };
    let workspace = TempDir::create_in(&parent, ".antares-")?;
    let container = choice.container;
    let output_path = join_path(&workspace.path_string(), &format!("archive.{format}"));
    let roots = prepare_create_roots(&parent, &sources, path, workspace.path())?;
    let entries = if roots.is_empty() {
        Vec::new()
    } else {
        collect_entries_from_roots(&roots, job)?
    };
    let create_total = entries
        .iter()
        .filter(|entry| !item_is_dir(entry))
        .fold(0i64, |total, entry| {
            total.saturating_add(i64_field(entry, "size").max(0))
        });
    if let Some(job) = job {
        job.reset_done();
        job.set_total(create_total);
    }
    let create = backend::Create {
        output: &output_path,
        workspace: workspace.path(),
        format: &format,
        container,
        roots: &roots,
        entries: &entries,
        level,
        password: &password,
        hidden,
        job,
    };
    let current_behavior = behavior();
    let backends = current_behavior.enabled_backends();
    let mut errors: Vec<ArchiveError> = Vec::new();
    let mut created = false;
    for kind in backends {
        if job.is_some_and(Job::is_cancelled) {
            return cancelled();
        }
        let Some(result) = kind.driver().create(&create) else {
            continue;
        };
        match result {
            Ok(()) => {
                created = true;
                break;
            }
            Err(error) => {
                if error.password_required {
                    return Err(error);
                }
                if error.cancelled {
                    return Err(error);
                }
                errors.push(error);
                if let Some(job) = job {
                    job.reset_done();
                    job.set_total(create_total);
                }
            }
        }
    }
    if !created {
        if let Some(error) = errors
            .iter()
            .find(|error| !error.unsupported && !error.backend_unavailable)
            .cloned()
        {
            return Err(error);
        }
        if let Some(error) = errors.into_iter().next() {
            return Err(error);
        }
        return fail("archive.no_backend");
    }
    let listing = list_archive(&output_path, &password, None)?;
    if !password.is_empty()
        && !listing
            .entries
            .iter()
            .any(|entry| bool_field(entry, "encrypted"))
    {
        return fail("wizard.add_at_least_one_file_to_create_an_encrypted_arc");
    }
    verify_password(&listing, &password)?;
    if job.is_some_and(Job::is_cancelled) {
        return cancelled();
    }
    if let Some(job) = job {
        job.set_percent(100);
    }
    write_file(path, |output| {
        let mut input =
            File::open(&output_path).map_err(|error| ArchiveError::new(error.to_string()))?;
        let mut buffer = [0u8; 128 * 1024];
        loop {
            if job.is_some_and(Job::is_cancelled) {
                return cancelled();
            }
            let count = input.read(&mut buffer).map_err(archive_io_error)?;
            if count == 0 {
                break;
            }
            output
                .write_all(&buffer[..count])
                .map_err(archive_io_error)?;
        }
        Ok(())
    })?;
    Ok(browse(&listing))
}

// ---------------------------------------------------------------------------
// Archive properties (Ark-style properties dialog)
// ---------------------------------------------------------------------------

fn filter_label(code: c_int) -> Option<&'static str> {
    match code {
        sys::ARCHIVE_FILTER_GZIP => Some("GZip"),
        sys::ARCHIVE_FILTER_BZIP2 => Some("BZip2"),
        sys::ARCHIVE_FILTER_XZ => Some("XZ"),
        sys::ARCHIVE_FILTER_ZSTD => Some("Zstd"),
        sys::ARCHIVE_FILTER_LZMA => Some("LZMA"),
        sys::ARCHIVE_FILTER_LZ4 => Some("LZ4"),
        sys::ARCHIVE_FILTER_LZIP => Some("Lzip"),
        sys::ARCHIVE_FILTER_COMPRESS => Some("Compress"),
        sys::ARCHIVE_FILTER_LRZIP => Some("LRZIP"),
        sys::ARCHIVE_FILTER_LZOP => Some("LZOP"),
        sys::ARCHIVE_FILTER_GRZIP => Some("GRZip"),
        _ => None,
    }
}

fn normalize_method(raw: &str) -> String {
    let token = raw
        .split(|character: char| character.is_whitespace() || character == ':' || character == '=')
        .next()
        .unwrap_or("");
    match token.to_ascii_lowercase().as_str() {
        "deflate" => "Deflate".to_string(),
        "deflate64" => "Deflate64".to_string(),
        "lzma2" => "LZMA2".to_string(),
        "lzma" => "LZMA".to_string(),
        "bzip2" => "BZip2".to_string(),
        "ppmd" => "PPMd".to_string(),
        "copy" | "store" => "Store".to_string(),
        "zstd" => "Zstd".to_string(),
        "xz" => "XZ".to_string(),
        "7zaes" | "aes" | "zipcrypto" => "AES".to_string(),
        _ => token.to_string(),
    }
}

fn compression_method(listing: &Listing) -> String {
    if let Some(label) = filter_label(listing.filter_code) {
        return label.to_string();
    }
    if !listing.method.is_empty() {
        let method = normalize_method(&listing.method);
        if !method.is_empty() {
            return method;
        }
    }
    if listing.format_code == sys::ARCHIVE_FORMAT_ZIP || listing.type_ == "zip" {
        return "Deflate".to_string();
    }
    if listing.format_code == sys::ARCHIVE_FORMAT_7ZIP || listing.type_ == "7z" {
        return "LZMA2".to_string();
    }
    "None".to_string()
}

fn archive_type_description(listing: &Listing) -> String {
    let mut description =
        if listing.format_code == sys::ARCHIVE_FORMAT_TAR || listing.type_ == "tar" {
            "Tar archive".to_string()
        } else if listing.format_code == sys::ARCHIVE_FORMAT_ZIP || listing.type_ == "zip" {
            "ZIP archive".to_string()
        } else if listing.format_code == sys::ARCHIVE_FORMAT_7ZIP || listing.type_ == "7z" {
            "7z archive".to_string()
        } else {
            match listing.type_.as_str() {
                "rar" | "rar5" => "RAR archive".to_string(),
                "sea-arc" => "SEA ARC archive".to_string(),
                "freearc" => "FreeArc archive".to_string(),
                "arcmax" => "ArcMax archive".to_string(),
                "xp3" => "XP3 archive".to_string(),
                "appimage" => "AppImage".to_string(),
                "squashfs" => "SquashFS image".to_string(),
                "flatpak" => "Flatpak bundle".to_string(),
                "asar" => "ASAR archive".to_string(),
                "cab" => "Cabinet archive".to_string(),
                "cpio" => "CPIO archive".to_string(),
                "ar" => "AR archive".to_string(),
                "rpm" => "RPM package".to_string(),
                "iso" => "ISO 9660 image".to_string(),
                "udf" => "UDF image".to_string(),
                "xar" => "XAR archive".to_string(),
                "lzh" => "LHA archive".to_string(),
                "arj" => "ARJ archive".to_string(),
                "chm" => "CHM file".to_string(),
                "wim" => "WIM image".to_string(),
                "dmg" => "Apple DMG disk image".to_string(),
                "nsis" => "NSIS installer".to_string(),
                "" if listing.raw => "Compressed file".to_string(),
                "" => "Archive".to_string(),
                other => format!("{} archive", other),
            }
        };
    if description == "Tar archive" {
        let suffix = match listing.filter_code {
            sys::ARCHIVE_FILTER_GZIP => Some("gzip-compressed"),
            sys::ARCHIVE_FILTER_BZIP2 => Some("bzip2-compressed"),
            sys::ARCHIVE_FILTER_XZ => Some("xz-compressed"),
            sys::ARCHIVE_FILTER_ZSTD => Some("zstd-compressed"),
            sys::ARCHIVE_FILTER_LZMA => Some("lzma-compressed"),
            sys::ARCHIVE_FILTER_COMPRESS => Some("compress-compressed"),
            sys::ARCHIVE_FILTER_LZ4 => Some("lz4-compressed"),
            sys::ARCHIVE_FILTER_LRZIP => Some("lrzip-compressed"),
            sys::ARCHIVE_FILTER_LZOP => Some("lzop-compressed"),
            _ => None,
        };
        if let Some(suffix) = suffix {
            description = format!("Tar archive ({suffix})");
        }
    } else if listing.raw {
        if let Some(label) = filter_label(listing.filter_code) {
            description = format!("{label} compressed file");
        }
    }
    description
}

fn zip_has_comment(path: &str) -> bool {
    let mut file = match open_source(path) {
        Ok(file) => file,
        Err(_) => return false,
    };
    let length = match file.seek(SeekFrom::End(0)) {
        Ok(length) => length,
        Err(_) => return false,
    };
    if length < 22 {
        return false;
    }
    let read_length = length.min(22 + 65535);
    let mut tail = vec![0u8; read_length as usize];
    if file.seek(SeekFrom::End(-(read_length as i64))).is_err()
        || file.read_exact(&mut tail).is_err()
    {
        return false;
    }
    let mut index = tail.len().saturating_sub(22);
    loop {
        if tail[index..].starts_with(b"PK\x05\x06") {
            let comment_length = (tail[index + 20] as usize) | ((tail[index + 21] as usize) << 8);
            return comment_length > 0;
        }
        if index == 0 {
            return false;
        }
        index -= 1;
    }
}

fn file_hashes(path: &str, job: Option<&Job>) -> AResult<(String, String, String)> {
    let mut file = open_source(path)?;
    if let Some(job) = job {
        let total = file
            .seek(SeekFrom::End(0))
            .map(|length| length as i64)
            .unwrap_or_else(|_| archive_volume_size(path) as i64);
        if file.seek(SeekFrom::Start(0)).is_err() {
            return fail("archive.could_not_read_the_archive_contents");
        }
        job.reset_done();
        job.set_total(total);
    }
    let mut md5 = Md5::new();
    let mut sha1 = Sha1::new();
    let mut sha256 = Sha256::new();
    let mut buffer = [0u8; 128 * 1024];
    loop {
        if job.map_or(false, |job| job.is_cancelled()) {
            return cancelled();
        }
        let count = file
            .read(&mut buffer)
            .map_err(|error| ArchiveError::new(error.to_string()))?;
        if count == 0 {
            break;
        }
        if let Some(job) = job {
            job.add_done(count as i64);
        }
        md5.update(&buffer[..count]);
        sha1.update(&buffer[..count]);
        sha256.update(&buffer[..count]);
    }
    Ok((
        format!("{:x}", md5.finalize()),
        format!("{:x}", sha1.finalize()),
        format!("{:x}", sha256.finalize()),
    ))
}

fn properties(listing: &Listing, path: &str, job: Option<&Job>) -> AResult<Value> {
    let metadata = fs::metadata(path).map_err(|error| ArchiveError::new(error.to_string()))?;
    let packed_size = archive_volume_size(path) as i64;
    let mut file_count: i64 = 0;
    let mut folder_count: i64 = 0;
    let mut unpacked_size: i64 = 0;
    for entry in &listing.entries {
        if item_is_dir(entry) {
            folder_count += 1;
        } else {
            file_count += 1;
            let size = i64_field(entry, "size");
            if size > 0 {
                unpacked_size = unpacked_size.saturating_add(size);
            }
        }
    }
    let modified = metadata
        .modified()
        .ok()
        .map(iso_from_system_time)
        .unwrap_or_default();
    let password_protected = listing.encrypted_headers
        || listing
            .entries
            .iter()
            .any(|entry| bool_field(entry, "encrypted"));
    let compression_ratio = if packed_size > 0 {
        unpacked_size as f64 / packed_size as f64
    } else {
        0.0
    };
    let has_comment = if listing.format_code == sys::ARCHIVE_FORMAT_ZIP || listing.type_ == "zip" {
        zip_has_comment(path)
    } else {
        false
    };
    let mut result = json!({
        "path": path,
        "archiveType": archive_type_description(listing),
        "compression": compression_method(listing),
        "readOnly": !can_edit(listing),
        "passwordProtected": password_protected,
        "multiVolume": listing.multipart,
        "hasComment": has_comment,
        "fileCount": file_count,
        "folderCount": folder_count,
        "unpackedSize": unpacked_size,
        "packedSize": packed_size,
        "compressionRatio": compression_ratio,
        "modified": modified,
    });
    if let Some(job) = job {
        let _ = job.properties.set(result.clone());
    }
    let (md5, sha1, sha256) = file_hashes(path, job)?;
    result["md5"] = json!(md5);
    result["sha1"] = json!(sha1);
    result["sha256"] = json!(sha256);
    Ok(result)
}

// ---------------------------------------------------------------------------
// Public request dispatcher
// ---------------------------------------------------------------------------

fn run_inner(request: &Value, job: Option<&Job>) -> AResult<Value> {
    set_behavior(Behavior::from_value(request));
    let operation = str_field(request, "operation");
    if operation == "test" {
        // Integrity tests must detect checksum damage even if normal browsing is
        // configured to tolerate CRC errors.
        let mut current = behavior();
        if current.allow_crc_errors {
            current.allow_crc_errors = false;
            set_behavior(current);
        }
    }
    if operation == "benchmark" {
        return benchmark::run(request, job);
    }
    let path = absolute_lexical(&str_field(request, "archive"));
    if operation == "create" {
        return create_archive(&path, request, job);
    }

    let password = str_field(request, "password");
    let listing = list_archive(&path, &password, job)?;
    match operation.as_str() {
        "read" => {
            verify_password(&listing, &password)?;
            Ok(browse(&listing))
        }
        "plan-add" => {
            if !can_edit(&listing) {
                return fail("archive.this_archive_can_only_be_browsed_and_extracted");
            }
            let candidates = plan_add(&listing, request, job)?;
            let mut response = Map::new();
            response.insert("candidates".to_string(), Value::Array(candidates));
            response.insert("entries".to_string(), Value::Array(listing.entries.clone()));
            Ok(Value::Object(response))
        }
        "add" | "rename" | "delete" => {
            let mut added_count = 0usize;
            let edited = edit_archive(&listing, request, &password, &mut added_count, job)?;
            let mut result = browse(&edited);
            if operation == "add" {
                if let Value::Object(ref mut map) = result {
                    map.insert("addedCount".to_string(), json!(added_count));
                }
            }
            Ok(result)
        }
        "properties" => properties(&listing, &path, job),
        "test" => {
            verify_password(&listing, &password)?;
            let local_job = job
                .is_none()
                .then(|| Job::new("main.testing_archive_ellipsis"));
            let tracking_job = job.or(local_job.as_ref());
            test_archive(&listing, &password, tracking_job)
        }
        _ => {
            let mut items = request
                .get("items")
                .and_then(Value::as_array)
                .cloned()
                .unwrap_or_default();
            if items.is_empty() {
                if let Some(entry) = request.get("entry").filter(|value| value.is_object()) {
                    items.push(entry.clone());
                }
            }
            if items.is_empty() {
                return fail("archive.the_selected_archive_item_could_not_be_found");
            }
            let make_result = |paths: Vec<String>| -> Value {
                json!({
                    "path": paths.first().cloned().unwrap_or_default(),
                    "paths": paths,
                })
            };
            if operation == "extract" {
                let destination = str_field(request, "destination");
                let paths = extract(&listing, &items, &destination, &password, job)?;
                return Ok(make_result(paths));
            }
            if operation == "stage" {
                let mut staging = TempDir::create_staging("rainfall-antares-")?;
                let staged = extract(&listing, &items, &staging.path_string(), &password, job)?;
                staging.keep();
                let mut response = make_result(staged);
                if let Value::Object(ref mut map) = response {
                    map.insert(
                        "stagingDirectory".to_string(),
                        Value::String(staging.path_string()),
                    );
                }
                return Ok(response);
            }
            fail("archive.unknown_archive_operation")
        }
    }
}

fn response_value(result: AResult<Value>) -> Value {
    match result {
        Ok(result) => result,
        Err(error) => {
            let mut map = Map::new();
            map.insert("error".to_string(), Value::String(error.message));
            map.insert(
                "passwordRequired".to_string(),
                Value::Bool(error.password_required),
            );
            if error.cancelled {
                map.insert("cancelled".to_string(), Value::Bool(true));
            }
            Value::Object(map)
        }
    }
}

pub fn run(request: &Value) -> Value {
    response_value(run_inner(request, None))
}

fn parse_request(request: &str) -> Result<Value, String> {
    match serde_json::from_str::<Value>(request) {
        Ok(value) if value.is_object() => Ok(value),
        _ => Err(json!({
            "error": "archive.unknown_archive_operation",
            "passwordRequired": false,
        })
        .to_string()),
    }
}

pub fn run_json(request: &str) -> String {
    let value = match parse_request(request) {
        Ok(value) => value,
        Err(error) => return error,
    };
    run(&value).to_string()
}

pub fn run_json_with_progress(request: &str, token: &str) -> String {
    let value = match parse_request(request) {
        Ok(value) => value,
        Err(error) => return error,
    };
    let job = if token.is_empty() {
        None
    } else {
        let title = match value.get("operation").and_then(Value::as_str).unwrap_or("") {
            "create" => "main.creating_archive_ellipsis",
            "plan-add" => "main.checking_for_name_conflicts_ellipsis",
            "add" => "main.adding_files_ellipsis",
            "rename" => "main.renaming_ellipsis",
            "delete" => "main.deleting_ellipsis",
            "extract" => "main.extracting_ellipsis",
            "stage" => "main.decompressing_ellipsis",
            "properties" => "main.reading_properties_ellipsis",
            "benchmark" => "bench.title",
            "test" => "main.testing_archive_ellipsis",
            _ => "main.reading_archive_ellipsis",
        };
        Some(progress::register(token, title))
    };
    let response = response_value(run_inner(&value, job.as_deref()));
    if !token.is_empty() {
        progress::unregister(token);
    }
    response.to_string()
}

// ---------------------------------------------------------------------------
// Thumbnail previews
// ---------------------------------------------------------------------------

fn preview_extension(full_path: &str) -> String {
    let extension = std::path::Path::new(full_path)
        .extension()
        .and_then(|value| value.to_str())
        .unwrap_or("");
    if !extension.is_empty()
        && extension.len() <= 10
        && extension
            .chars()
            .all(|character| character.is_ascii_alphanumeric())
    {
        extension.to_ascii_lowercase()
    } else {
        "bin".to_string()
    }
}

fn save_preview(
    out_dir: &str,
    next_index: &mut usize,
    result: &mut Vec<Value>,
    full_path: &str,
    bytes: &[u8],
) {
    let extension = preview_extension(full_path);
    let file = join_path(out_dir, &format!("preview-{}.{}", *next_index, extension));
    *next_index += 1;
    if fs::write(&file, bytes).is_ok() {
        result.push(json!({"fullPath": full_path, "file": file}));
    }
}

fn previews_extract(
    path: &str,
    entries: &[Value],
    password: &str,
    out_dir: &str,
    limit: i64,
) -> Vec<Value> {
    let mut result: Vec<Value> = Vec::new();
    let Ok(listing) = list_archive(path, password, None) else {
        return result;
    };
    let mut selected: Vec<Value> = Vec::new();
    let mut requested_paths: BTreeSet<String> = BTreeSet::new();
    for value in entries {
        let full_path = str_field(value, "fullPath");
        if full_path.is_empty() || requested_paths.contains(&full_path) {
            continue;
        }
        let Some(entry) = listing
            .entries
            .iter()
            .find(|candidate| str_field(candidate, "fullPath") == full_path)
        else {
            continue;
        };
        if item_is_dir(entry) || bool_field(entry, "trailingSlashFile") {
            continue;
        }
        let size = i64_field(entry, "size");
        if limit >= 0 && size > limit {
            continue;
        }
        requested_paths.insert(full_path);
        selected.push(entry.clone());
    }
    if selected.is_empty() {
        return result;
    }
    let temp = match TempDir::create_in(Path::new(out_dir), ".preview-") {
        Ok(temp) => temp,
        Err(_) => return result,
    };
    let extracted = match extract(&listing, &selected, &temp.path_string(), password, None) {
        Ok(paths) => paths,
        Err(_) => return result,
    };
    let mut next_index = 0usize;
    for (entry, file) in selected.iter().zip(extracted.iter()) {
        let Ok(metadata) = fs::metadata(file) else {
            continue;
        };
        if limit >= 0 && metadata.len() > limit as u64 {
            continue;
        }
        let Ok(bytes) = fs::read(file) else {
            continue;
        };
        let full_path = str_field(entry, "fullPath");
        save_preview(out_dir, &mut next_index, &mut result, &full_path, &bytes);
    }
    result
}

pub fn previews_extract_json(
    path: &str,
    entries_json: &str,
    password: &str,
    out_dir: &str,
    options_json: &str,
) -> String {
    let options = serde_json::from_str::<Value>(options_json).unwrap_or(Value::Null);
    set_behavior(Behavior::from_value(&options));
    let entries = serde_json::from_str::<Value>(entries_json)
        .ok()
        .and_then(|value| value.as_array().cloned())
        .unwrap_or_default();
    let limit = options
        .get("previewSizeLimitBytes")
        .and_then(Value::as_i64)
        .unwrap_or(32 * 1024 * 1024);
    let result = previews_extract(path, &entries, password, out_dir, limit);
    serde_json::to_string(&result).unwrap_or_else(|_| "[]".to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normalizes_archive_paths() {
        assert_eq!(normalize("\\a//b/./c"), "a/b/c");
        assert_eq!(normalize("../x"), "../x");
    }

    #[test]
    fn splits_extensions_like_qfileinfo() {
        assert_eq!(split_ext("archive.tar.gz"), ("archive.tar", "gz"));
        assert_eq!(split_ext("readme"), ("readme", ""));
        assert_eq!(split_ext(".hidden"), (".hidden", ""));
    }

    #[test]
    fn rejects_unknown_operation() {
        let response: Value = serde_json::from_str(&run_json(
            r#"{"operation":"bogus","archive":"/nonexistent"}"#,
        ))
        .unwrap();
        assert!(response.get("error").is_some());
    }

    #[test]
    fn default_backend_order_puts_rust_backends_first() {
        let behavior = Behavior::from_value(&Value::Null);
        assert_eq!(
            behavior.enabled_backends(),
            vec![
                BackendKind::RustZip,
                BackendKind::RustTar,
                BackendKind::SevenTurbo,
                BackendKind::Rar,
                BackendKind::Pigzpp,
                BackendKind::ArcMax,
                BackendKind::Xp3,
                BackendKind::AppImage,
                BackendKind::Antares,
                BackendKind::Isomage,
                BackendKind::LibArchive,
                BackendKind::SevenZip,
            ]
        );
    }

    #[test]
    fn creation_reports_progress_and_honors_cancellation() {
        let workspace = TempDir::create_temp("antares-create-progress-").unwrap();
        let source = workspace.path().join("payload.bin");
        let payload = vec![0u8; 512 * 1024];
        fs::write(&source, payload).unwrap();
        let archive = workspace.path().join("created.zip");

        let token = "unit-create-progress";
        let job = progress::register(token, "main.creating_archive_ellipsis");
        let request = json!({
            "operation": "create",
            "archive": archive.to_string_lossy(),
            "format": "zip",
            "paths": [source.to_string_lossy()],
            "compressionLevel": 0
        });
        let result = create_archive(archive.to_string_lossy().as_ref(), &request, Some(&job));
        assert!(result.is_ok(), "{result:?}");
        let state: Value = serde_json::from_str(&progress::progress_json(token)).unwrap();
        assert_eq!(state["found"], true);
        assert!(state["total"].as_i64().unwrap_or(0) > 0);
        assert_eq!(state["done"], state["total"]);
        progress::unregister(token);

        let cancelled_archive = workspace.path().join("cancelled.zip");
        let cancel_token = "unit-create-cancel";
        let cancel_job = progress::register(cancel_token, "main.creating_archive_ellipsis");
        progress::cancel(cancel_token);
        let request = json!({
            "operation": "create",
            "archive": cancelled_archive.to_string_lossy(),
            "format": "zip",
            "paths": [source.to_string_lossy()]
        });
        let response = response_value(create_archive(
            cancelled_archive.to_string_lossy().as_ref(),
            &request,
            Some(&cancel_job),
        ));
        assert_eq!(response["cancelled"], true, "{response}");
        assert!(!cancelled_archive.exists());
        progress::unregister(cancel_token);
    }

    #[test]
    fn editing_reports_progress_and_honors_cancellation() {
        let workspace = TempDir::create_temp("antares-edit-progress-").unwrap();
        let source = workspace.path().join("incoming.bin");
        fs::write(&source, vec![b'Q'; 512 * 1024]).unwrap();
        let archive = workspace.path().join("edited.zip");
        let archive_string = archive.to_string_lossy().into_owned();
        let create_request = json!({
            "operation": "create",
            "archive": archive_string,
            "format": "zip",
            "paths": []
        });
        create_archive(&archive_string, &create_request, None).unwrap();
        let listing = list_archive(&archive_string, "", None).unwrap();
        let request = json!({
            "operation": "add",
            "archive": archive_string,
            "directory": "",
            "paths": [source.to_string_lossy()],
            "approvals": {}
        });
        let token = "unit-edit-progress";
        let job = progress::register(token, "main.adding_files_ellipsis");
        let mut added = 0usize;
        let result = edit_archive(&listing, &request, "", &mut added, Some(&job));
        assert!(result.is_ok(), "{}", result.err().map(|error| error.message).unwrap_or_default());
        assert_eq!(added, 1);
        let state: Value = serde_json::from_str(&progress::progress_json(token)).unwrap();
        assert!(state["total"].as_i64().unwrap_or(0) > 0);
        assert_eq!(state["done"], state["total"]);
        progress::unregister(token);

        let cancel_token = "unit-edit-cancel";
        let cancel_job = progress::register(cancel_token, "main.adding_files_ellipsis");
        progress::cancel(cancel_token);
        let mut added = 0usize;
        let error = edit_archive(&listing, &request, "", &mut added, Some(&cancel_job))
            .err()
            .expect("cancelled edit must fail");
        assert!(error.cancelled);
        progress::unregister(cancel_token);
    }

    #[test]
    fn legacy_backend_ids_map_to_consolidated_antares() {
        let behavior = Behavior::from_value(&serde_json::json!({
            "backendOrder": ["asar", "rust-tar", "flatpak", "electron-asar", "antares"],
            "disabledBackends": ["flatpak", "asar"]
        }));
        assert_eq!(behavior.backend_order[0], BackendKind::Antares);
        assert_eq!(behavior.backend_order[1], BackendKind::RustTar);
        assert_eq!(behavior.backend_order.len(), BackendKind::ALL.len());
        assert_eq!(
            behavior
                .backend_order
                .iter()
                .filter(|kind| **kind == BackendKind::Antares)
                .count(),
            1
        );
        assert_eq!(behavior.disabled_backends, BackendKind::Antares.bit());
        assert!(!behavior.backend_enabled(BackendKind::Antares));

        let enabled = Behavior::from_value(&serde_json::json!({
            "backendOrder": ["flatpak", "asar"],
            "disabledBackends": ["asar"]
        }));
        assert_eq!(enabled.disabled_backends, BackendKind::Antares.bit());
        assert_eq!(
            enabled.enabled_backends().first(),
            Some(&BackendKind::RustZip)
        );
        assert!(enabled.backend_order.contains(&BackendKind::Antares));
        assert!(enabled.backend_order.contains(&BackendKind::Isomage));
    }
}
