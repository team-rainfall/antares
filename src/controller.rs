//! Rust QML controller for the Rainfall Antares frontend.
//!
//! The Qt Quick UI talks to this QObject singleton. Complex payloads cross the
//! boundary as JSON strings so the QML side can keep its own presentation state
//! while archive operations run on worker threads in the Rust engine.

use std::path::{Path, PathBuf};
use std::pin::Pin;

use cxx_qt::{CxxQtType, Threading};
use cxx_qt_lib::QString;
use serde_json::{json, Value};

#[cxx_qt::bridge]
pub mod ffi {
    unsafe extern "C++" {
        include!("cxx-qt-lib/qstring.h");
        type QString = cxx_qt_lib::QString;

        include!("qt_helpers.h");
        #[rust_name = "antares_clipboard_local_paths"]
        fn antaresClipboardLocalPaths() -> QString;
        #[rust_name = "antares_set_clipboard_paths"]
        fn antaresSetClipboardPaths(paths_json: &QString);
        #[rust_name = "antares_start_file_drag"]
        fn antaresStartFileDrag(paths_json: &QString);
        #[rust_name = "antares_open_file"]
        fn antaresOpenFile(path: &QString) -> bool;
        #[rust_name = "antares_install_table_wheel_filter"]
        fn antaresInstallTableWheelFilter();
        #[rust_name = "antares_install_log_handler"]
        fn antaresInstallLogHandler();
        #[rust_name = "antares_shell_thumbnail"]
        fn antaresShellThumbnail(input: &QString, output: &QString) -> bool;
        #[rust_name = "antares_shell_icon"]
        fn antaresShellIcon(name: &QString, output: &QString) -> bool;
        #[rust_name = "antares_ensure_main_window"]
        fn antaresEnsureMainWindow() -> bool;
        #[rust_name = "antares_show_startup_error"]
        fn antaresShowStartupError();
    }

    extern "RustQt" {
        #[qobject]
        #[qml_element]
        #[qml_singleton]
        #[qproperty(QString, archive, READ, WRITE, NOTIFY)]
        #[qproperty(QString, entries_json, READ, WRITE, NOTIFY)]
        #[qproperty(bool, writable, READ, WRITE, NOTIFY)]
        #[qproperty(QString, current_path, READ, WRITE, NOTIFY)]
        #[qproperty(bool, busy, READ, WRITE, NOTIFY)]
        #[qproperty(QString, language, READ, WRITE, NOTIFY)]
        #[qproperty(i32, language_revision, READ, WRITE, NOTIFY)]
        #[qproperty(bool, progress_active, READ, WRITE, NOTIFY)]
        #[qproperty(QString, progress_title, READ, WRITE, NOTIFY)]
        type App = super::AppRust;

        #[qinvokable]
        fn set_behavior(self: Pin<&mut App>, allow_crc: bool, trailing_slash: bool);

        #[qinvokable]
        fn set_preview_options(self: Pin<&mut App>, limit_enabled: bool, limit_mb: i32);

        #[qinvokable]
        fn set_backends(self: Pin<&mut App>, order_json: &QString, disabled_json: &QString);

        #[qinvokable]
        fn apply_language(self: Pin<&mut App>, requested: &QString, system_locale: &QString) -> QString;

        #[qinvokable]
        fn tr(self: &App, source: &QString) -> QString;

        #[qinvokable]
        fn app_metadata(self: &App) -> QString;

        #[qinvokable]
        fn licenses(self: &App) -> QString;

        #[qinvokable]
        fn run_job(self: Pin<&mut App>, kind: &QString, request_json: &QString);

        #[qinvokable]
        fn cancel_current_job(self: &App);

        #[qinvokable]
        fn current_progress(self: &App) -> QString;

        #[qinvokable]
        fn change_current_path(self: Pin<&mut App>, path: &QString);

        #[qinvokable]
        fn initial_archive_path(self: &App) -> QString;

        #[qinvokable]
        fn initial_extract_here(self: &App) -> bool;

        #[qinvokable]
        fn initial_create_paths(self: &App) -> QString;

        #[qinvokable]
        fn request_previews(self: Pin<&mut App>, entries_json: &QString);

        #[qinvokable]
        fn video_thumbnails_native(&self) -> bool;

        #[qinvokable]
        fn shell_icon_file(&self, name: &QString) -> QString;

        #[qinvokable]
        fn clipboard_paths(self: &App) -> QString;

        #[qinvokable]
        fn set_clipboard_paths(self: &App, paths_json: &QString);

        #[qinvokable]
        fn start_file_drag(self: &App, paths_json: &QString);

        #[qinvokable]
        fn open_file(self: &App, path: &QString) -> bool;

        #[qinvokable]
        fn file_url(self: &App, path: &QString) -> QString;

        #[qinvokable]
        fn file_name(self: &App, path: &QString) -> QString;

        #[qinvokable]
        fn file_suffix(self: &App, path: &QString) -> QString;

        #[qinvokable]
        fn absolute_path(self: &App, path: &QString) -> QString;

        #[qinvokable]
        fn file_exists(self: &App, path: &QString) -> bool;

        #[qinvokable]
        fn validate_save_path(self: &App, path: &QString) -> QString;

        #[qinvokable]
        fn archive_mime_type(self: &App, path: &QString) -> QString;

        #[qinvokable]
        fn remove_directory(self: &App, path: &QString);

        #[qsignal]
        fn job_finished(self: Pin<&mut App>, kind: &QString, response: &QString);

        #[qsignal]
        fn previews_ready(self: Pin<&mut App>, payload: &QString);
    }

    impl cxx_qt::Threading for App {}
}

pub struct AppRust {
    archive: QString,
    entries_json: QString,
    writable: bool,
    current_path: QString,
    busy: bool,
    language: QString,
    language_revision: i32,
    progress_active: bool,
    progress_title: QString,
    password: String,
    allow_crc_errors: bool,
    trailing_slash_directories: bool,
    preview_size_limit_bytes: i64,
    backend_order: QString,
    disabled_backends: QString,
    progress_token: String,
    progress_counter: u64,
    preview_generation: u64,
    preview_request_counter: u64,
    preview_dirs: Vec<PathBuf>,
}

impl Default for AppRust {
    fn default() -> Self {
        Self {
            archive: QString::default(),
            entries_json: QString::from("[]"),
            writable: false,
            current_path: QString::default(),
            busy: false,
            language: QString::from("zh_CN"),
            language_revision: 0,
            progress_active: false,
            progress_title: QString::default(),
            password: String::new(),
            allow_crc_errors: false,
            trailing_slash_directories: true,
            preview_size_limit_bytes: 32 * 1024 * 1024,
            backend_order: QString::from(r#"["rust-zip","rust-tar","sevenz-turbo","rar-rs","pigzpp","arcmax","xp3","appimage","antares","isomage","libarchive","sevenzip"]"#),
            disabled_backends: QString::from("[]"),
            progress_token: String::new(),
            progress_counter: 0,
            preview_generation: 0,
            preview_request_counter: 0,
            preview_dirs: Vec::new(),
        }
    }
}

impl Drop for AppRust {
    fn drop(&mut self) {
        for dir in self.preview_dirs.drain(..) {
            let _ = std::fs::remove_dir_all(dir);
        }
    }
}

fn detect_language(requested: &str, system_locale: &str) -> &'static str {
    if matches!(requested, "zh_CN" | "zh_TW" | "en") {
        return match requested {
            "zh_CN" => "zh_CN",
            "zh_TW" => "zh_TW",
            _ => "en",
        };
    }
    let lower = system_locale.to_ascii_lowercase().replace('-', "_");
    if lower.starts_with("zh") {
        if lower.contains("tw") || lower.contains("hk") || lower.contains("mo") || lower.contains("hant") {
            "zh_TW"
        } else {
            "zh_CN"
        }
    } else {
        "en"
    }
}

pub(crate) fn translate_source(language: &str, source: &str) -> String {
    match crate::translations::lookup_static(language, source) {
        Some(value) => value.to_string(),
        None => source.to_string(),
    }
}

fn percent_encode_path(path: &str) -> String {
    let mut encoded = String::new();
    for byte in path.bytes() {
        let keep = byte.is_ascii_alphanumeric()
            || matches!(byte, b'-' | b'.' | b'_' | b'~' | b'/' | b':');
        if keep {
            encoded.push(byte as char);
        } else {
            encoded.push_str(&format!("%{byte:02X}"));
        }
    }
    encoded
}

fn make_file_url(path: &str) -> String {
    let path = path.replace('\\', "/");
    #[cfg(target_os = "windows")]
    {
        let trimmed = path.trim_start_matches('/');
        format!("file:///{}", percent_encode_path(trimmed))
    }
    #[cfg(not(target_os = "windows"))]
    {
        let trimmed = if path.starts_with('/') { path.as_str() } else { return format!("file://{}", percent_encode_path(&path)); };
        format!("file://{}", percent_encode_path(trimmed))
    }
}

fn normalized_archive(path: &str) -> String {
    if path.is_empty() {
        return String::new();
    }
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

fn mime_type_for(path: &str) -> &'static str {
    let lower = path.to_ascii_lowercase();
    for (suffix, mime) in [
        (".tar.gz", "application/x-compressed-tar"),
        (".tgz", "application/x-compressed-tar"),
        (".tar.bz2", "application/x-bzip2-compressed-tar"),
        (".tbz2", "application/x-bzip2-compressed-tar"),
        (".tar.xz", "application/x-xz-compressed-tar"),
        (".txz", "application/x-xz-compressed-tar"),
        (".tar.zst", "application/x-zstd-compressed-tar"),
        (".tzst", "application/x-zstd-compressed-tar"),
        (".tar.lzo", "application/x-tzo"),
        (".tzo", "application/x-tzo"),
        (".tar.lrz", "application/x-lrzip-compressed-tar"),
        (".tlrz", "application/x-lrzip-compressed-tar"),
        (".bcpio", "application/x-bcpio"),
        (".sv4cpio", "application/x-sv4cpio"),
        (".sv4crc", "application/x-sv4crc"),
    ] {
        if lower.ends_with(suffix) {
            return mime;
        }
    }
    let extension = Path::new(&lower).extension().and_then(|ext| ext.to_str()).unwrap_or("");
    match extension {
        "zip" => "application/zip",
        "7z" => "application/x-7z-compressed",
        "rar" => "application/vnd.rar",
        "arc" => "application/x-arc",
        "xp3" => "application/x-xp3",
        "appimage" => "application/vnd.appimage",
        "flatpak" => "application/vnd.flatpak",
        "asar" => "application/x-asar",
        "iso" => "application/vnd.efi.iso",
        "udf" => "application/vnd.efi.iso",
        "wim" => "application/x-ms-wim",
        "dmg" => "application/x-apple-diskimage",
        "tar" => "application/x-tar",
        "gz" | "tgz" => "application/gzip",
        "bz2" | "tbz2" => "application/x-bzip2",
        "xz" | "txz" => "application/x-xz",
        "zst" | "tzst" => "application/zstd",
        "lzma" => "application/x-lzma",
        "lz4" => "application/x-lz4",
        "lzo" => "application/x-lzop",
        "lrz" => "application/x-lrzip",
        "cpio" => "application/x-cpio",
        "bcpio" => "application/x-bcpio",
        "sv4cpio" => "application/x-sv4cpio",
        "sv4crc" => "application/x-sv4crc",
        "tzo" => "application/x-tzo",
        "tlrz" => "application/x-lrzip-compressed-tar",
        _ => {
            if lower.ends_with(".tar.gz") || lower.ends_with(".tar.bz2") || lower.ends_with(".tar.xz") || lower.ends_with(".tar.zst") {
                "application/x-compressed-tar"
            } else {
                "application/octet-stream"
            }
        }
    }
}

impl ffi::App {
    fn set_behavior(mut self: Pin<&mut Self>, allow_crc: bool, trailing_slash: bool) {
        let mut state = self.as_mut().rust_mut();
        state.allow_crc_errors = allow_crc;
        state.trailing_slash_directories = trailing_slash;
    }

    fn set_preview_options(mut self: Pin<&mut Self>, limit_enabled: bool, limit_mb: i32) {
        let mut state = self.as_mut().rust_mut();
        state.preview_size_limit_bytes = if limit_enabled {
            i64::from(limit_mb.clamp(1, 1024)) * 1024 * 1024
        } else {
            -1
        };
    }

    fn set_backends(mut self: Pin<&mut Self>, order_json: &QString, disabled_json: &QString) {
        let normalize = |text: &str, fallback: Value| -> String {
            let value = serde_json::from_str::<Value>(text)
                .ok()
                .filter(Value::is_array)
                .unwrap_or(fallback);
            value.to_string()
        };
        let order = normalize(
            &order_json.to_string(),
            json!(["rust-zip", "rust-tar", "sevenz-turbo", "rar-rs", "pigzpp", "arcmax", "xp3", "appimage", "antares", "isomage", "libarchive", "sevenzip"]),
        );
        let disabled = normalize(&disabled_json.to_string(), json!([]));
        let mut state = self.as_mut().rust_mut();
        state.backend_order = QString::from(order.as_str());
        state.disabled_backends = QString::from(disabled.as_str());
    }

    fn apply_language(mut self: Pin<&mut Self>, requested: &QString, system_locale: &QString) -> QString {
        let language = detect_language(&requested.to_string(), &system_locale.to_string());
        let changed = self.language.to_string() != language;
        if changed {
            self.as_mut().set_language(QString::from(language));
            let revision = self.language_revision + 1;
            self.as_mut().set_language_revision(revision);
        }
        QString::from(language)
    }

    fn tr(&self, source: &QString) -> QString {
        let language = self.language.to_string();
        QString::from(translate_source(&language, &source.to_string()).as_str())
    }

    fn app_metadata(&self) -> QString {
        QString::from(crate::metadata::METADATA_JSON)
    }

    fn licenses(&self) -> QString {
        QString::from(crate::metadata::LICENSES_JSON)
    }

    fn initial_archive_path(&self) -> QString {
        QString::from(crate::initial_archive().as_str())
    }

    fn initial_extract_here(&self) -> bool {
        crate::initial_extract_here()
    }

    fn initial_create_paths(&self) -> QString {
        let paths = crate::initial_create_paths();
        let value = serde_json::to_string(&paths).unwrap_or_else(|_| "[]".to_string());
        QString::from(value.as_str())
    }

    fn change_current_path(mut self: Pin<&mut Self>, path: &QString) {
        let value = path.to_string();
        if self.current_path.to_string() != value {
            self.as_mut().set_current_path(path.clone());
        }
    }

    fn clipboard_paths(&self) -> QString {
        ffi::antares_clipboard_local_paths()
    }

    fn set_clipboard_paths(&self, paths_json: &QString) {
        ffi::antares_set_clipboard_paths(paths_json);
    }

    fn start_file_drag(&self, paths_json: &QString) {
        ffi::antares_start_file_drag(paths_json);
    }

    fn open_file(&self, path: &QString) -> bool {
        ffi::antares_open_file(path)
    }

    fn file_url(&self, path: &QString) -> QString {
        QString::from(make_file_url(&path.to_string()).as_str())
    }

    fn file_name(&self, path: &QString) -> QString {
        let value = path.to_string();
        let name = Path::new(&value)
            .file_name()
            .map(|part| part.to_string_lossy().into_owned())
            .unwrap_or(value);
        QString::from(name.as_str())
    }

    fn file_suffix(&self, path: &QString) -> QString {
        let value = path.to_string();
        let suffix = Path::new(&value)
            .extension()
            .map(|part| part.to_string_lossy().into_owned())
            .unwrap_or_default();
        QString::from(suffix.as_str())
    }

    fn absolute_path(&self, path: &QString) -> QString {
        QString::from(normalized_archive(&path.to_string()).as_str())
    }

    fn file_exists(&self, path: &QString) -> bool {
        Path::new(&path.to_string()).exists()
    }

    fn validate_save_path(&self, path: &QString) -> QString {
        let value = path.to_string();
        let trimmed = value.trim();
        if trimmed.is_empty() {
            return QString::from("wizard.choose_a_save_location");
        }
        let candidate = Path::new(trimmed);
        if candidate.is_dir() {
            return QString::from("wizard.enter_a_valid_save_path");
        }
        let parent = candidate.parent().filter(|parent| !parent.as_os_str().is_empty());
        if let Some(parent) = parent {
            if !parent.is_dir() {
                return QString::from("wizard.enter_a_valid_save_path");
            }
        }
        QString::default()
    }

    fn archive_mime_type(&self, path: &QString) -> QString {
        QString::from(mime_type_for(&path.to_string()))
    }

    fn remove_directory(&self, path: &QString) {
        let _ = std::fs::remove_dir_all(path.to_string());
    }

    fn current_progress(&self) -> QString {
        let token = self.progress_token.clone();
        if token.is_empty() {
            return QString::from("{\"found\":false}");
        }
        let raw = crate::progress::progress_json(&token);
        let mut state: Value =
            serde_json::from_str(&raw).unwrap_or_else(|_| json!({"found": false}));
        if let Some(label) = state.get("label").and_then(Value::as_str).map(str::to_string) {
            let language = self.language.to_string();
            let translated = translate_source(&language, &label);
            if let Some(object) = state.as_object_mut() {
                object.insert("label".to_string(), Value::String(translated));
            }
        }
        QString::from(state.to_string().as_str())
    }

    fn cancel_current_job(&self) {
        if !self.progress_token.is_empty() {
            crate::progress::cancel(&self.progress_token);
        }
    }

    fn reset_previews(mut self: Pin<&mut Self>) {
        let mut state = self.as_mut().rust_mut();
        state.preview_generation = state.preview_generation.wrapping_add(1);
        for dir in state.preview_dirs.drain(..) {
            let _ = std::fs::remove_dir_all(dir);
        }
    }

    fn backend_options(&self) -> Value {
        let order = serde_json::from_str::<Value>(&self.backend_order.to_string())
            .ok()
            .filter(Value::is_array)
            .unwrap_or_else(|| json!(["rust-zip", "rust-tar", "sevenz-turbo", "rar-rs", "pigzpp", "arcmax", "xp3", "appimage", "antares", "isomage", "libarchive", "sevenzip"]));
        let disabled = serde_json::from_str::<Value>(&self.disabled_backends.to_string())
            .ok()
            .filter(Value::is_array)
            .unwrap_or_else(|| json!([]));
        json!({"backendOrder": order, "disabledBackends": disabled})
    }

    fn run_job(mut self: Pin<&mut Self>, kind: &QString, request_json: &QString) {
        if self.busy {
            return;
        }
        let mut request: Value = serde_json::from_str(&request_json.to_string())
            .ok()
            .filter(Value::is_object)
            .unwrap_or_else(|| json!({}));
        let operation = request
            .get("operation")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string();
        if operation.is_empty() {
            return;
        }
        let backend_options = self.backend_options();
        if let Some(object) = request.as_object_mut() {
            object.insert("allowCrcErrors".to_string(), json!(self.allow_crc_errors));
            object.insert(
                "trailingSlashDirectories".to_string(),
                json!(self.trailing_slash_directories),
            );
            if let Some(options) = backend_options.as_object() {
                for (key, value) in options {
                    object.insert(key.clone(), value.clone());
                }
            }
            let requested_archive = object
                .get("archive")
                .and_then(Value::as_str)
                .map(normalized_archive)
                .unwrap_or_default();
            if !requested_archive.is_empty() {
                object.insert("archive".to_string(), json!(requested_archive.clone()));
            }
            if operation != "create"
                && !object.contains_key("password")
                && !self.password.is_empty()
                && requested_archive == normalized_archive(&self.archive.to_string())
            {
                object.insert("password".to_string(), json!(self.password.clone()));
            }
        }
        let request_archive = request
            .get("archive")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string();
        let request_password = request
            .get("password")
            .and_then(Value::as_str)
            .map(str::to_string);
        let request_string = request.to_string();
        let tracks_progress = matches!(
            operation.as_str(),
            "create"
                | "plan-add"
                | "add"
                | "rename"
                | "delete"
                | "extract"
                | "stage"
                | "read"
                | "properties"
                | "benchmark"
                | "test"
        );
        let token = if tracks_progress {
            let mut state = self.as_mut().rust_mut();
            state.progress_counter = state.progress_counter.wrapping_add(1);
            format!("antares-{}-{}", std::process::id(), state.progress_counter)
        } else {
            String::new()
        };
        if tracks_progress {
            let title = match operation.as_str() {
                "create" => "main.creating_archive_ellipsis",
                "plan-add" => "main.checking_for_name_conflicts_ellipsis",
                "add" => "main.adding_files_ellipsis",
                "rename" => "main.renaming_ellipsis",
                "delete" => "main.deleting_ellipsis",
                "stage" => "main.decompressing_ellipsis",
                "extract" => "main.extracting_ellipsis",
                "properties" => "main.reading_properties_ellipsis",
                "benchmark" => "bench.title",
                "test" => "main.testing_archive_ellipsis",
                _ => "main.reading_archive_ellipsis",
            };
            let language = self.language.to_string();
            let title = translate_source(&language, title);
            self.as_mut().set_progress_title(QString::from(title.as_str()));
            // Properties and archive tests display progress and cancellation in their own dialogs.
            self.as_mut()
                .set_progress_active(!matches!(operation.as_str(), "properties" | "test"));
            self.as_mut().rust_mut().progress_token = token.clone();
        }
        let kind_string = kind.to_string();
        let operation_clone = operation.clone();
        let qt_thread = self.qt_thread();
        self.as_mut().set_busy(true);

        std::thread::spawn(move || {
            let raw = if tracks_progress {
                crate::archive::run_json_with_progress(&request_string, &token)
            } else {
                crate::archive::run_json(&request_string)
            };
            let _ = qt_thread.queue(move |mut app| {
                app.as_mut().finish_job(
                    &kind_string,
                    &operation_clone,
                    &request_archive,
                    request_password,
                    &raw,
                    tracks_progress,
                );
            });
        });
    }

    fn finish_job(
        mut self: Pin<&mut Self>,
        kind: &str,
        operation: &str,
        request_archive: &str,
        request_password: Option<String>,
        raw: &str,
        tracks_progress: bool,
    ) {
        let language = self.language.to_string();
        let mut response: Value = serde_json::from_str(raw).unwrap_or_else(|_| {
            json!({"error": "archive.unknown_archive_operation", "passwordRequired": false})
        });
        let failed = response.get("error").is_some();
        if let Some(message) = response.get("error").and_then(Value::as_str).map(str::to_string) {
            let translated = translate_source(&language, &message);
            if let Some(object) = response.as_object_mut() {
                object.insert("error".to_string(), Value::String(translated));
            }
        }
        if let Some(errors) = response.get_mut("errors").and_then(Value::as_array_mut) {
            for item in errors {
                if let Some(detail) = item.get("detail").and_then(Value::as_str).map(str::to_string) {
                    if !detail.is_empty() {
                        let translated = translate_source(&language, &detail);
                        if let Some(object) = item.as_object_mut() {
                            object.insert("detail".to_string(), Value::String(translated));
                        }
                    }
                }
            }
        }

        if !failed {
            let archive_changed = matches!(operation, "read" | "create");
            let edits_archive = matches!(operation, "read" | "create" | "add" | "rename" | "delete");
            if edits_archive {
                if let Some(entries_json) = response.get("entries").map(Value::to_string) {
                    let writable = response
                        .get("writable")
                        .and_then(Value::as_bool)
                        .unwrap_or(false);
                    if archive_changed {
                        self.as_mut().reset_previews();
                    }
                    self.as_mut().set_entries_json(QString::from(entries_json.as_str()));
                    self.as_mut().set_writable(writable);
                    self.as_mut().set_archive(QString::from(request_archive));
                    if archive_changed {
                        self.as_mut().set_current_path(QString::default());
                        let password = request_password.clone().unwrap_or_default();
                        self.as_mut().rust_mut().password = password;
                    } else if let Some(password) = request_password {
                        if !password.is_empty() {
                            self.as_mut().rust_mut().password = password;
                        }
                    }
                    // The full entry list is already delivered through the
                    // entries_json property; avoid serialising and parsing it a
                    // second time in the job_finished payload for large archives.
                    if let Some(object) = response.as_object_mut() {
                        object.remove("entries");
                    }
                }
            }
        }

        if tracks_progress {
            self.as_mut().set_progress_active(false);
            self.as_mut().rust_mut().progress_token.clear();
        }
        self.as_mut().set_busy(false);
        let response_string = response.to_string();
        self.as_mut().job_finished(
            &QString::from(kind),
            &QString::from(response_string.as_str()),
        );
    }

    fn video_thumbnails_native(&self) -> bool {
        cfg!(target_os = "windows")
    }

    fn shell_icon_file(&self, name: &QString) -> QString {
        let name_text = name.to_string();
        let suffix = Path::new(&name_text)
            .extension()
            .and_then(|part| part.to_str())
            .map(|part| {
                part.chars()
                    .filter(|character| character.is_ascii_alphanumeric())
                    .take(16)
                    .collect::<String>()
                    .to_ascii_lowercase()
            })
            .filter(|part| !part.is_empty())
            .unwrap_or_else(|| "file".to_string());
        let dir = std::env::temp_dir().join(format!(
            "rainfall-antares-shell-icons-{}",
            std::process::id()
        ));
        let output = dir.join(format!("{suffix}.png"));
        if !output.exists() {
            if std::fs::create_dir_all(&dir).is_err() {
                return QString::default();
            }
            if !ffi::antares_shell_icon(
                name,
                &QString::from(output.to_string_lossy().as_ref()),
            ) {
                return QString::default();
            }
        }
        QString::from(output.to_string_lossy().as_ref())
    }

    fn request_previews(mut self: Pin<&mut Self>, entries_json: &QString) {
        let archive = self.archive.to_string();
        if archive.is_empty() || self.busy {
            return;
        }
        let entries = entries_json.to_string();
        if entries.trim().is_empty() || entries.trim() == "[]" {
            return;
        }
        let password = self.password.clone();
        let (generation, request_id, dir) = {
            let mut state = self.as_mut().rust_mut();
            state.preview_request_counter = state.preview_request_counter.wrapping_add(1);
            let request_id = state.preview_request_counter;
            let dir = std::env::temp_dir().join(format!(
                "rainfall-antares-previews-{}-{}-{}",
                std::process::id(),
                state.preview_generation,
                request_id
            ));
            let _ = std::fs::create_dir_all(&dir);
            state.preview_dirs.push(dir.clone());
            (state.preview_generation, request_id, dir)
        };
        let _ = request_id;
        let backend_options = self.backend_options();
        let options = json!({
            "allowCrcErrors": self.allow_crc_errors,
            "trailingSlashDirectories": self.trailing_slash_directories,
            "previewSizeLimitBytes": self.preview_size_limit_bytes,
            "backendOrder": backend_options["backendOrder"].clone(),
            "disabledBackends": backend_options["disabledBackends"].clone(),
        })
        .to_string();
        let out_dir = dir.to_string_lossy().into_owned();
        let qt_thread = self.qt_thread();
        std::thread::spawn(move || {
            let raw = crate::archive::previews_extract_json(
                &archive,
                &entries,
                &password,
                &out_dir,
                &options,
            );
            let mut items: Vec<Value> = serde_json::from_str(&raw).unwrap_or_default();
            for item in &mut items {
                let Some(file) = item.get("file").and_then(Value::as_str).map(str::to_string)
                else {
                    continue;
                };
                let url = make_file_url(&file);
                let mut thumbnail_url = None;
                if cfg!(target_os = "windows") {
                    let thumbnail = format!("{file}.thumb.png");
                    if ffi::antares_shell_thumbnail(
                        &QString::from(file.as_str()),
                        &QString::from(thumbnail.as_str()),
                    ) {
                        thumbnail_url = Some(make_file_url(&thumbnail));
                    }
                }
                if let Some(object) = item.as_object_mut() {
                    object.insert("fileUrl".to_string(), Value::String(url));
                    if let Some(thumbnail_url) = thumbnail_url {
                        object.insert(
                            "thumbnailUrl".to_string(),
                            Value::String(thumbnail_url),
                        );
                    }
                }
            }
            let payload = Value::Array(items).to_string();
            let _ = qt_thread.queue(move |mut app| {
                let current = {
                    let state = app.as_mut().rust_mut();
                    if state.preview_generation == generation {
                        true
                    } else {
                        let _ = std::fs::remove_dir_all(&dir);
                        false
                    }
                };
                if current {
                    app.as_mut()
                        .previews_ready(&QString::from(payload.as_str()));
                }
            });
        });
    }
}


pub fn install_table_wheel_filter() {
    ffi::antares_install_table_wheel_filter();
}

pub fn install_log_handler() {
    ffi::antares_install_log_handler();
}

pub fn ensure_main_window() -> bool {
    ffi::antares_ensure_main_window()
}

pub fn show_startup_error() {
    ffi::antares_show_startup_error();
}

#[cfg(test)]
mod tests {
    use super::mime_type_for;

    #[test]
    fn maps_legacy_archive_mime_types() {
        for (path, mime) in [
            ("archive.tzo", "application/x-tzo"),
            ("archive.tar.lzo", "application/x-tzo"),
            ("archive.tar.lrz", "application/x-lrzip-compressed-tar"),
            ("archive.tlrz", "application/x-lrzip-compressed-tar"),
            ("archive.lrz", "application/x-lrzip"),
            ("archive.bcpio", "application/x-bcpio"),
            ("archive.sv4cpio", "application/x-sv4cpio"),
            ("archive.sv4crc", "application/x-sv4crc"),
            ("archive.cpio", "application/x-cpio"),
        ] {
            assert_eq!(mime_type_for(path), mime, "{path}");
        }
    }
}
