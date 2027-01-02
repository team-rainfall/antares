# Rainfall Antares

Rainfall Antares is a cross-platform desktop archive manager built with a Rust archive engine and a Qt 6 / QML user interface. It supports Linux and Windows.

## Features

- Clipboard file copy and paste support, including on Wayland.
- Configurable backend priority order; reorder or disable archive backends.
- Optional compatibility workarounds for unusual archives, such as trailing-slash directory entries and CRC mismatches.
- Support for browsing, extracting, creating, and editing common archive formats, including ZIP, 7z, ARC, XP3, TAR, and compressed TAR archives.
- Read-only browsing and extraction for RAR archives, AppImage / SquashFS images, Flatpak single-file bundles, Electron ASAR archives, ISO 9660 / UDF / WIM images, Apple DMG disk images (UDIF/HFS+), LZO- and LRZIP-compressed TAR archives, and CPIO archives (binary, POSIX odc, SVR4 and SVR4 CRC).

## Build

Building requires Rust 1.97.1 or newer with Cargo, a C/C++23 compiler, Python 3, `pkg-config`, Qt 6.5 or newer (Qml, Quick, QuickControls2, Svg, Multimedia, and `qmake6`), libarchive, and zlib. Running the tests and editing archives also require `7z`. Flatpak bundles are browsed and extracted with the built-in read-only OSTree static-delta reader, without requiring `flatpak` or `ostree` at runtime. ISO 9660, UDF and WIM images are parsed in pure Rust with `isomage`; DMG disk images are read natively with lazy UDIF chunk decompression and HFS+ catalog support.

Build the application and run the test suite:

```sh
make -j
./build/rainfall-antares
make test
```

The resulting binary is `build/rainfall-antares`. To install it to a staging directory:

```sh
make install DESTDIR=/path/to/stage PREFIX=/usr
```

Platform-specific packaging tasks are also available:

```sh
make tar.gz       # dist/rainfall-antares-0.1.1-linux-$(uname -m).tar.gz
make appimage     # dist/rainfall-antares-0.1.1-$(uname -m).AppImage
make arch         # dist/rainfall-antares-0.1.1-1-$(uname -m).pkg.tar.zst
make flatpak      # dist/rainfall-antares-0.1.1-$(uname -m).flatpak
make dist         # Build all four packages above
```

- AppImage packaging requires `appimagetool`, `mksquashfs`, `readelf`, and Qt 6's `qmake`.
- Arch Linux packaging requires `makepkg` and must be run as a regular user; its dependencies are listed in the generated PKGBUILD.
- Flatpak packaging requires `flatpak`, `flatpak-builder`, and the Flathub remote. The generated bundle can be installed for the current user with `make flatpak-install`.

### Cross-compiling for Windows

Cross-compiling the 64-bit Windows build on Linux requires:

- Rust target `x86_64-pc-windows-gnu` (`rustup target add x86_64-pc-windows-gnu`)
- MinGW-w64 cross compiler tools: `x86_64-w64-mingw32-gcc`, `g++`, `ar`, and `pkg-config`
- Cross-compiled static zlib, bzip2, and xz libraries (`libz.a`, `libbz2.a`, `liblzma.a`)
- `curl`, `7z`, and `zstd`
- `makensis` (NSIS 3)
- Host Qt 6 tools (`qmake6`, `moc`, `rcc`); Wine is required if the host Qt version differs from the target Qt version

```sh
make windows
make windows-dist
```

The build uses MSVCRT consistently and automatically prepares static libarchive, MSVCRT-based Qt, and MinGW runtime files. `make windows` creates the deployment at `build/windows-x86_64/deploy/rainfall-antares.exe`, and `make windows-dist` creates the installer at `dist/rainfall-antares-0.1.1-windows-x86_64-setup.exe`.

Optional variables include `WIN_QT_PREFIX=/path/to/Qt` to use an existing MSVCRT Windows Qt installation, `SEVENZIP_WINDOWS=/path/to/7z.exe` to include 7-Zip in the deployment and installer, and `QT_VERSION`, `QT_BUILD_TAG`, `QT_REPO_BASE`, and `MSYS2_MINGW64_REPO` to override downloaded dependencies.

### Continuous Integration

`.github/workflows/build.yml` builds and tests the Linux application (including the tar.gz package) and builds the Windows installer. Artifacts are uploaded to GitHub Actions.

## Credits

© 2026 Team Rainfall. Licensed under the GPLv3 License (`GPL-3.0-only`); see `LICENSE` for the full text.

Copyright notice: `(c)2026 Team Rainfall,Licensed under GPLv3 License.`

Created by Hiyama Rika and Muhuai|An.

Third-party license information is available in `licenses/THIRD_PARTY_LICENSES.txt`, `licenses/third-party.json`, and `licenses/`.
