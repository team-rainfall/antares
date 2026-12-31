#![cfg_attr(target_os = "windows", windows_subsystem = "windows")]

use cxx_qt_lib::{QGuiApplication, QQmlApplicationEngine, QQuickStyle, QString, QUrl};

/// Returns whether an XDG desktop portal is available on this Linux session.
/// When it is, Qt's `xdgdesktopportal` platform theme is selected so that
/// QtQuick.Dialogs uses the desktop portal file chooser instead of falling
/// back to its built-in QML file dialog.
#[cfg(not(target_os = "windows"))]
fn xdg_portal_available() -> bool {
    if std::env::var_os("FLATPAK_ID").is_some()
        || std::env::var_os("SNAP").is_some()
        || std::path::Path::new("/.flatpak-info").exists()
    {
        return true;
    }
    if std::env::var_os("DBUS_SESSION_BUS_ADDRESS").is_none() {
        return false;
    }
    let data_dirs = std::env::var("XDG_DATA_DIRS")
        .unwrap_or_else(|_| "/usr/local/share:/usr/share".to_string());
    for dir in data_dirs.split(':').chain(std::iter::once("/usr/share")) {
        if !dir.is_empty()
            && std::path::Path::new(dir)
                .join("dbus-1/services/org.freedesktop.portal.Desktop.service")
                .exists()
        {
            return true;
        }
    }
    if let Some(home) = std::env::var_os("HOME") {
        if std::path::Path::new(&home)
            .join(".local/share/dbus-1/services/org.freedesktop.portal.Desktop.service")
            .exists()
        {
            return true;
        }
    }
    let uid = unsafe { libc::getuid() };
    if std::path::Path::new(&format!("/run/user/{uid}/bus")).exists() {
        for portal in [
            "/usr/libexec/xdg-desktop-portal",
            "/usr/lib/xdg-desktop-portal",
            "/usr/lib64/xdg-desktop-portal",
        ] {
            if std::path::Path::new(portal).exists() {
                return true;
            }
        }
    }
    false
}

fn configure_platform_theme() {
    #[cfg(not(target_os = "windows"))]
    {
        if let Some(theme) = std::env::var_os("ANTARES_QT_PLATFORMTHEME") {
            if !theme.is_empty() {
                std::env::set_var("QT_QPA_PLATFORMTHEME", theme);
            }
            return;
        }
        if xdg_portal_available() {
            // Prefer the desktop portal's native file chooser whenever it is
            // available. On Windows the default platform theme already
            // provides the native IFileDialog-based picker.
            std::env::set_var("QT_QPA_PLATFORMTHEME", "xdgdesktopportal");
        }
    }
}

fn configure_style() {
    #[cfg(target_os = "windows")]
    {
        // The FluentWinUI3 Quick Controls style (available in the Qt 6.8
        // Windows packages) gives the QML frontend a Windows 11 look with
        // consistent light and dark palettes. Fall back to Fusion if needed.
        QQuickStyle::set_style(&QString::from("FluentWinUI3"));
        QQuickStyle::set_fallback_style(&QString::from("Fusion"));
    }
    #[cfg(not(target_os = "windows"))]
    {
        let desktop = std::env::var("XDG_CURRENT_DESKTOP")
            .unwrap_or_default()
            .to_ascii_lowercase();
        let kde = std::env::var_os("FLATPAK_ID").is_some()
            || std::env::var_os("KDE_FULL_SESSION").is_some()
            || desktop.contains("kde");
        if kde {
            // On Plasma (and inside the KDE Flatpak runtime) use the KDE
            // desktop controls so the QML UI follows the system theme.
            QQuickStyle::set_style(&QString::from("org.kde.desktop"));
            QQuickStyle::set_fallback_style(&QString::from("Fusion"));
        } else {
            QQuickStyle::set_style(&QString::from("Fusion"));
        }
    }
}

fn parse_arguments() -> (Option<String>, bool, Vec<String>) {
    let mut archive = None;
    let mut extract_here = false;
    let mut create_paths = Vec::new();
    let mut arguments = std::env::args().skip(1);
    while let Some(argument) = arguments.next() {
        match argument.as_str() {
            "--extract-here" => {
                extract_here = true;
                if archive.is_none() {
                    if let Some(value) = arguments.next() {
                        archive = Some(value);
                    }
                }
            }
            "--compress" | "--add" => {
                create_paths.extend(arguments);
                break;
            }
            "--help" | "-h" => {
                println!(
                    "Usage: rainfall-antares [ARCHIVE]\n\
                     \n\
                     Options:\n\
                     \x20 --extract-here ARCHIVE   Open ARCHIVE and extract it to its folder\n\
                     \x20 --compress PATH...        Open the create archive wizard with PATHs\n\
                     \x20 -h, --help               Show this help"
                );
                std::process::exit(0);
            }
            _ if argument.starts_with('-') => {}
            _ => {
                if archive.is_none() {
                    archive = Some(argument);
                }
            }
        }
    }
    (archive, extract_here, create_paths)
}

fn main() {
    // Avoid stale or corrupted QML/shader disk caches preventing the main
    // window from being created after an update or an interrupted run.
    std::env::set_var("QML_DISABLE_DISK_CACHE", "1");
    std::env::set_var("QSG_RHI_DISABLE_DISK_CACHE", "1");
    antares_core::install_log_handler();
    let (archive, extract_here, create_paths) = parse_arguments();
    if let Some(argument) = archive {
        antares_core::set_initial_archive(argument);
        antares_core::set_initial_extract_here(extract_here);
    }
    if !create_paths.is_empty() {
        antares_core::set_initial_create_paths(create_paths);
    }

    configure_platform_theme();
    let mut application = QGuiApplication::new();
    if let Ok(style) = std::env::var("ANTARES_QT_STYLE") {
        if !style.trim().is_empty() {
            QQuickStyle::set_style(&QString::from(style.trim()));
            QQuickStyle::set_fallback_style(&QString::from("Fusion"));
        } else {
            configure_style();
        }
    } else {
        configure_style();
    }
    application
        .pin_mut()
        .set_application_name(&QString::from(antares_core::metadata::field("name")));
    application
        .pin_mut()
        .set_application_version(&QString::from(antares_core::metadata::version()));
    application
        .pin_mut()
        .set_organization_name(&QString::from(antares_core::metadata::field("organization")));
    QGuiApplication::set_desktop_file_name(&QString::from("io.github.rainfallworks.Antares"));

    antares_core::init_qml();
    let qml_url = QUrl::from("qrc:/qt/qml/io/github/rainfallworks/Antares/qml/Main.qml");
    let mut engine = QQmlApplicationEngine::new();
    engine.pin_mut().load(&qml_url);
    antares_core::install_table_wheel_filter();
    let mut window_ready = antares_core::ensure_main_window();
    let mut retry_engine = None;
    if !window_ready {
        // The Fluent style plugin can occasionally fail to initialize on some
        // Windows/Wine setups. Retry with the built-in Fusion style before
        // giving up so the process never stays alive without a window.
        std::env::set_var("QT_QUICK_CONTROLS_STYLE", "Fusion");
        QQuickStyle::set_style(&QString::from("Fusion"));
        QQuickStyle::set_fallback_style(&QString::from("Fusion"));
        let mut fallback = QQmlApplicationEngine::new();
        fallback.pin_mut().load(&qml_url);
        window_ready = antares_core::ensure_main_window();
        retry_engine = Some(fallback);
    }
    if !window_ready {
        antares_core::show_startup_error();
        drop(retry_engine);
        return;
    }

    let code = application.pin_mut().exec();
    let _ = &mut engine;
    std::process::exit(code);
}
