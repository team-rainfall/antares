#!/usr/bin/env bash
set -euo pipefail

if (( $# != 2 )); then
    printf 'Usage: %s BUILD_DIR OUTPUT.AppImage\n' "$0" >&2
    exit 2
fi

packaging_dir=$(cd -- "$(dirname -- "$0")" && pwd)
metadata_dir=${METADATA_DIR:-$packaging_dir}
build_dir=$(realpath -m -- "$1")
output=$(realpath -m -- "$2")
mkdir -p -- "$(dirname -- "$output")"
appdir=$(mktemp -d)
cleanup() {
    rm -rf -- "$appdir"
    if [[ -n ${output_stage:-} ]]; then rm -rf -- "$output_stage"; fi
}
trap cleanup EXIT
output_stage=$(mktemp -d "$(dirname -- "$output")/.appimage.XXXXXX")
app_id=$(python3 "$packaging_dir/../scripts/metadata.py" get id)

"${MAKE:-make}" -C "$packaging_dir/.." BUILD_DIR="$build_dir" DESTDIR="$appdir" \
    PREFIX=/usr BINDIR=/usr/bin DATADIR=/usr/share DOCDIR=/usr/share/doc/RainfallAntares install
install -m755 "$packaging_dir/AppRun" "$appdir/AppRun"
if [[ ! -f $metadata_dir/$app_id.desktop ]]; then
    printf 'Generated desktop metadata not found in %s (set METADATA_DIR or run make).\n' "$metadata_dir" >&2
    exit 1
fi
cp "$metadata_dir/$app_id.desktop" "$packaging_dir/$app_id.svg" "$appdir/"
ln -s "$app_id.svg" "$appdir/.DirIcon"

if [[ -n ${QT_PLUGINS_DIR:-} ]]; then
    plugin_dir=$QT_PLUGINS_DIR
else
    qmake=${QMAKE:-qmake6}
    if ! command -v "$qmake" >/dev/null; then qmake=qmake; fi
    plugin_dir=$("$qmake" -query QT_INSTALL_PLUGINS)
fi
if [[ ! -d $plugin_dir/platforms ]]; then
    printf 'Qt 6 plugins not found. Set QT_PLUGINS_DIR to the build Qt installation.\n' >&2
    exit 1
fi

plugin_target="$appdir/usr/plugins"
mkdir -p "$plugin_target" "$appdir/usr/lib" "$appdir/usr/translations"
install -Dm644 /dev/stdin "$appdir/usr/bin/qt.conf" <<'INI'
[Paths]
Prefix=..
Plugins=plugins
QmlImports=qml
Translations=translations
INI
for group in iconengines imageformats platforminputcontexts xcbglintegrations wayland-decoration-client \
             wayland-graphics-integration-client wayland-shell-integration styles platformthemes multimedia; do
    if [[ -d $plugin_dir/$group ]]; then cp -aL "$plugin_dir/$group" "$plugin_target/"; fi
done
mkdir -p "$plugin_target/platforms"
for plugin in libqxcb.so libqwayland.so libqwayland-egl.so libqoffscreen.so; do
    if [[ -f $plugin_dir/platforms/$plugin ]]; then
        cp -L "$plugin_dir/platforms/$plugin" "$plugin_target/platforms/"
    fi
done

# QML modules used by the Rust/QML frontend (Qt Quick Controls, Layouts,
# Dialogs, QtQml and QtCore's Settings type).
if [[ -n ${QT_QML_DIR:-} ]]; then
    qml_source=$QT_QML_DIR
else
    qml_source=$("$qmake" -query QT_INSTALL_QML)
fi
qml_target="$appdir/usr/qml"
for module in QtCore QtQml QtQuick Qt/labs/settings QtMultimedia; do
    if [[ -d $qml_source/$module ]]; then
        mkdir -p "$qml_target/$(dirname -- "$module")"
        cp -aL "$qml_source/$module" "$qml_target/$module"
    fi
done

translations=$(dirname -- "$plugin_dir")/translations
if [[ -z ${QT_PLUGINS_DIR:-} ]]; then
    translations=$("$qmake" -query QT_INSTALL_TRANSLATIONS)
fi
for locale in en zh_CN zh_TW; do
    catalog="$translations/qtbase_$locale.qm"
    if [[ -f $catalog ]]; then cp "$catalog" "$appdir/usr/translations/"; fi
done

# The modular 7z binary must sit beside 7z.so. 7zz is the standalone alternative.
sevenzip=${SEVENZIP_BINARY:-}
if [[ -z $sevenzip ]]; then
    for candidate in "$(command -v 7zz || true)" /usr/lib/7zip/7z /usr/lib/p7zip/7z "$(command -v 7z || true)"; do
        if [[ -x $candidate ]] && readelf -h "$candidate" >/dev/null 2>&1; then
            sevenzip=$candidate
            break
        fi
    done
fi
if [[ ! -x $sevenzip ]]; then
    printf 'A native 7z or 7zz executable is required. Set SEVENZIP_BINARY to its path.\n' >&2
    exit 1
fi
sevenzip=$(realpath -- "$sevenzip")
install -m755 "$sevenzip" "$appdir/usr/bin/7z"
if [[ -f $(dirname -- "$sevenzip")/7z.so ]]; then
    cp "$(dirname -- "$sevenzip")/7z.so" "$appdir/usr/bin/"
fi
sevenzip_licenses=${SEVENZIP_LICENSES_DIR:-$packaging_dir/../licenses/system/7zip}
if [[ -d $sevenzip_licenses ]]; then
    mkdir -p "$appdir/usr/share/licenses/7zip"
    cp -aL "$sevenzip_licenses/." "$appdir/usr/share/licenses/7zip/"
fi

# Keep the dynamic loader, glibc and graphics driver entry points from the host.
while IFS= read -r -d '' binary; do
    dependencies=$(ldd "$binary")
    if [[ $dependencies == *"=> not found"* ]]; then
        if [[ $binary == "$plugin_target/"* && $binary != "$plugin_target/platforms/"* ]]; then
            printf 'Skipping optional Qt plugin with missing dependencies: %s\n' "${binary#"$plugin_target/"}" >&2
            rm -- "$binary"
            continue
        fi
        printf 'Missing dependencies for %s:\n%s\n' "$binary" "$dependencies" >&2
        exit 1
    fi
    while read -r soname path; do
        case "$soname" in
            /*|ld-linux*.so.*|libc.so.*|libm.so.*|libpthread.so.*|libdl.so.*|librt.so.*|libresolv.so.*|libutil.so.*|\
            libanl.so.*|libmvec.so.*|libGL.so.*|libGLX.so.*|libGLdispatch.so.*|libEGL.so.*|\
            libOpenGL.so.*|libGLES*.so.*|libvulkan.so.*|libdrm.so.*|libgbm.so.*) continue ;;
        esac
        target="$appdir/usr/lib/$soname"
        if [[ ! -f $target ]]; then cp -L "$path" "$target"; fi
    done < <(awk '$2 == "=>" && $3 ~ /^\// {print $1, $3}' <<< "$dependencies")
done < <(find "$appdir/usr/bin" "$plugin_target" "$qml_target" -type f \( -name rainfall-antares -o -name '7z*' -o -name '*.so' \) -print0 2>/dev/null)

runtime=()
if [[ -n ${APPIMAGE_RUNTIME:-} ]]; then runtime=(--runtime-file "$APPIMAGE_RUNTIME"); fi
appimagetool --no-appstream "${runtime[@]}" "$appdir" "$output_stage/$(basename -- "$output")"
mv -f -- "$output_stage/$(basename -- "$output")" "$output"
