//! Rainfall Antares archive engine and Rust/QML application bridge.

pub mod addition;
pub mod archive;
pub mod controller;
pub mod metadata;
pub mod progress;
mod sys;
mod util;

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::OnceLock;

static INITIAL_ARCHIVE: OnceLock<String> = OnceLock::new();
static INITIAL_EXTRACT_HERE: AtomicBool = AtomicBool::new(false);
static INITIAL_CREATE_PATHS: OnceLock<Vec<String>> = OnceLock::new();

pub fn set_initial_archive(path: String) {
    let _ = INITIAL_ARCHIVE.set(path);
}

pub fn initial_archive() -> String {
    INITIAL_ARCHIVE.get().cloned().unwrap_or_default()
}

pub fn set_initial_extract_here(value: bool) {
    INITIAL_EXTRACT_HERE.store(value, Ordering::Relaxed);
}

pub fn initial_extract_here() -> bool {
    INITIAL_EXTRACT_HERE.load(Ordering::Relaxed)
}

pub fn set_initial_create_paths(paths: Vec<String>) {
    let _ = INITIAL_CREATE_PATHS.set(paths);
}

pub fn initial_create_paths() -> Vec<String> {
    INITIAL_CREATE_PATHS.get().cloned().unwrap_or_default()
}

extern "C" {
    fn cxx_qt_init_crate_antares_core() -> bool;
    fn cxx_qt_init_crate_cxx_qt_lib() -> bool;
    fn cxx_qt_init_crate_cxx_qt() -> bool;
}

/// Registers the compiled-in CXX-Qt types, QML module resources and static
/// initializers. Calling the crate initializers explicitly also makes Windows
/// GNU ld pull the generated initializer objects out of the Rust rlib before
/// the CXX-Qt whole-archive initializer libraries are processed.
pub fn init_qml() {
    unsafe {
        cxx_qt_init_crate_cxx_qt();
        cxx_qt_init_crate_cxx_qt_lib();
        cxx_qt_init_crate_antares_core();
    }
    cxx_qt::init_qml_module!("io.github.rainfallworks.Antares");
}

/// Installs the Ctrl+wheel scaling filter for the archive file list.
pub fn install_table_wheel_filter() {
    controller::install_table_wheel_filter();
}

/// Installs an optional file log handler controlled by `ANTARES_LOG_FILE`.
pub fn install_log_handler() {
    controller::install_log_handler();
}

/// Ensures the QML main window is shown, restored and on an available screen.
pub fn ensure_main_window() -> bool {
    controller::ensure_main_window()
}

/// Shows a native startup error if the QML main window could not be created.
pub fn show_startup_error() {
    controller::show_startup_error();
}

mod translations {
    include!(concat!(env!("OUT_DIR"), "/translations_gen.rs"));

    pub fn lookup_static(language: &str, key: &str) -> Option<&'static str> {
        let table = match language {
            "zh_CN" => ZH_CN,
            "en" => EN,
            "zh_TW" => ZH_TW,
            _ => return None,
        };
        table
            .binary_search_by(|(entry_key, _)| entry_key.cmp(&key))
            .ok()
            .map(|index| table[index].1)
    }
}
