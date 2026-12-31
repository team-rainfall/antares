#!/usr/bin/env bash
# Build static mingw-w64 development libraries required by the Windows
# cross-compilation on a Debian/Ubuntu-style host (used by GitHub Actions).
set -euo pipefail

PREFIX=${1:-/usr/x86_64-w64-mingw32}
CROSS_PREFIX=${CROSS_PREFIX:-x86_64-w64-mingw32}
CROSS_CC=${CROSS_CC:-${CROSS_PREFIX}-gcc}
CROSS_AR=${CROSS_AR:-${CROSS_PREFIX}-ar}
CROSS_RANLIB=${CROSS_RANLIB:-${CROSS_PREFIX}-ranlib}
SUDO=${SUDO:-sudo}
JOBS=${JOBS:-$(nproc 2>/dev/null || echo 2)}

if [[ ! -f "$PREFIX/lib/libz.a" ]]; then
    work=$(mktemp -d)
    trap 'rm -rf -- "$work"' EXIT
    curl -fsSL --retry 3 -o "$work/zlib.tar.gz" https://zlib.net/fossils/zlib-1.3.1.tar.gz
    tar -xf "$work/zlib.tar.gz" -C "$work"
    (
        cd "$work/zlib-1.3.1"
        CC="$CROSS_CC" AR="$CROSS_AR" RANLIB="$CROSS_RANLIB" \
            ./configure --static --prefix="$PREFIX"
        make -j"$JOBS" CC="$CROSS_CC" AR="$CROSS_AR" RANLIB="$CROSS_RANLIB"
        "$SUDO" make install
    )
fi

if [[ ! -f "$PREFIX/lib/libbz2.a" ]]; then
    work=$(mktemp -d)
    trap 'rm -rf -- "$work"' EXIT
    curl -fsSL --retry 3 -o "$work/bzip2.tar.gz" https://sourceware.org/pub/bzip2/bzip2-1.0.8.tar.gz
    tar -xf "$work/bzip2.tar.gz" -C "$work"
    (
        cd "$work/bzip2-1.0.8"
        make -j"$JOBS" CC="$CROSS_CC" AR="$CROSS_AR" RANLIB="$CROSS_RANLIB" \
            CFLAGS="-O2" libbz2.a
        "$SUDO" install -Dm644 libbz2.a "$PREFIX/lib/libbz2.a"
        "$SUDO" install -Dm644 bzlib.h "$PREFIX/include/bzlib.h"
    )
fi

if [[ ! -f "$PREFIX/lib/liblzma.a" ]]; then
    work=$(mktemp -d)
    trap 'rm -rf -- "$work"' EXIT
    curl -fsSL --retry 3 -o "$work/xz.tar.xz" \
        https://github.com/tukaani-project/xz/releases/download/v5.6.3/xz-5.6.3.tar.xz
    tar -xf "$work/xz.tar.xz" -C "$work"
    (
        cd "$work/xz-5.6.3"
        ./configure --host="$CROSS_PREFIX" --prefix="$PREFIX" \
            --disable-shared --enable-static --disable-doc --disable-nls
        make -j"$JOBS"
        "$SUDO" make install
    )
fi

"$SUDO" mkdir -p "$PREFIX/lib/pkgconfig"
"$SUDO" tee "$PREFIX/lib/pkgconfig/zlib.pc" >/dev/null <<PC
prefix=$PREFIX
exec_prefix=\${prefix}
libdir=\${exec_prefix}/lib
includedir=\${prefix}/include

Name: zlib
Description: zlib compression library
Version: 1.3.1
Libs: -L\${libdir} -lz
Cflags: -I\${includedir}
PC
"$SUDO" tee "$PREFIX/lib/pkgconfig/bzip2.pc" >/dev/null <<PC
prefix=$PREFIX
exec_prefix=\${prefix}
libdir=\${exec_prefix}/lib
includedir=\${prefix}/include

Name: bzip2
Description: bzip2 compression library
Version: 1.0.8
Libs: -L\${libdir} -lbz2
Cflags: -I\${includedir}
PC
if [[ ! -f "$PREFIX/lib/pkgconfig/liblzma.pc" ]]; then
    "$SUDO" tee "$PREFIX/lib/pkgconfig/liblzma.pc" >/dev/null <<PC
prefix=$PREFIX
exec_prefix=\${prefix}
libdir=\${exec_prefix}/lib
includedir=\${prefix}/include

Name: liblzma
Description: LZMA compression library
Version: 5.6.3
Libs: -L\${libdir} -llzma
Cflags: -I\${includedir}
PC
fi

# Some cross toolchains do not search the mingw sysroot lib directory for
# static libraries printed by -print-file-name, so mirror them beside libgcc.
gcc_lib_dir=$(dirname "$("$CROSS_CC" -print-file-name=libgcc.a)")
if [[ -n $gcc_lib_dir && $gcc_lib_dir != "." && -d $gcc_lib_dir ]]; then
    "$SUDO" cp -f "$PREFIX/lib/libz.a" "$PREFIX/lib/libbz2.a" "$PREFIX/lib/liblzma.a" "$gcc_lib_dir/"
fi

printf 'prepared static mingw-w64 zlib/bzip2/lzma libraries in %s\n' "$PREFIX"
