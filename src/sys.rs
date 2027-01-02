//! Minimal hand-written bindings to the parts of libarchive that Antares uses.
//! Keeping the surface small avoids a bindgen dependency and works with any
//! libarchive 3.x shipped by the distribution.

#![allow(non_camel_case_types)]

use libc::{c_char, c_int, c_long, c_uint, c_void, size_t, ssize_t, time_t};

#[repr(C)]
pub struct Archive {
    _private: [u8; 0],
}

#[repr(C)]
pub struct ArchiveEntry {
    _private: [u8; 0],
}

pub const ARCHIVE_EOF: c_int = 1;
pub const ARCHIVE_OK: c_int = 0;
pub const ARCHIVE_RETRY: c_int = -10;
pub const ARCHIVE_WARN: c_int = -20;

pub const ARCHIVE_FORMAT_BASE_MASK: c_int = 0xff0000;
pub const ARCHIVE_FORMAT_TAR: c_int = 0x30000;
pub const ARCHIVE_FORMAT_ZIP: c_int = 0x50000;
pub const ARCHIVE_FORMAT_7ZIP: c_int = 0xe0000;

pub const ARCHIVE_FILTER_NONE: c_int = 0;
pub const ARCHIVE_FILTER_GZIP: c_int = 1;
pub const ARCHIVE_FILTER_BZIP2: c_int = 2;
pub const ARCHIVE_FILTER_COMPRESS: c_int = 3;
pub const ARCHIVE_FILTER_LZMA: c_int = 5;
pub const ARCHIVE_FILTER_XZ: c_int = 6;
pub const ARCHIVE_FILTER_LZIP: c_int = 9;
pub const ARCHIVE_FILTER_LRZIP: c_int = 10;
pub const ARCHIVE_FILTER_LZOP: c_int = 11;
pub const ARCHIVE_FILTER_GRZIP: c_int = 12;
pub const ARCHIVE_FILTER_LZ4: c_int = 13;
pub const ARCHIVE_FILTER_ZSTD: c_int = 14;

pub const AE_IFDIR: c_uint = 0o040000;
pub const AE_IFREG: c_uint = 0o100000;

pub type ArchiveReadCallback = unsafe extern "C" fn(
    a: *mut Archive,
    client_data: *mut c_void,
    buffer: *mut *const c_void,
) -> ssize_t;
pub type ArchiveSkipCallback =
    unsafe extern "C" fn(a: *mut Archive, client_data: *mut c_void, request: i64) -> i64;
pub type ArchiveSeekCallback = unsafe extern "C" fn(
    a: *mut Archive,
    client_data: *mut c_void,
    offset: i64,
    whence: c_int,
) -> i64;
pub type ArchiveCloseCallback =
    unsafe extern "C" fn(a: *mut Archive, client_data: *mut c_void) -> c_int;

unsafe extern "C" {
    pub fn archive_read_new() -> *mut Archive;
    pub fn archive_read_free(a: *mut Archive) -> c_int;
    pub fn archive_read_support_filter_all(a: *mut Archive) -> c_int;
    pub fn archive_read_support_format_all(a: *mut Archive) -> c_int;
    pub fn archive_read_support_format_raw(a: *mut Archive) -> c_int;
    pub fn archive_read_set_format_option(
        a: *mut Archive,
        module: *const c_char,
        option: *const c_char,
        value: *const c_char,
    ) -> c_int;
    pub fn archive_read_open_filename(
        a: *mut Archive,
        filename: *const c_char,
        block_size: size_t,
    ) -> c_int;
    pub fn archive_read_open2(
        a: *mut Archive,
        client_data: *mut c_void,
        open: Option<unsafe extern "C" fn(*mut Archive, *mut c_void) -> c_int>,
        read: Option<ArchiveReadCallback>,
        skip: Option<ArchiveSkipCallback>,
        close: Option<ArchiveCloseCallback>,
    ) -> c_int;
    pub fn archive_read_set_seek_callback(
        a: *mut Archive,
        seek: Option<ArchiveSeekCallback>,
    ) -> c_int;
    pub fn archive_read_next_header(
        a: *mut Archive,
        entry: *mut *mut ArchiveEntry,
    ) -> c_int;
    pub fn archive_read_data(a: *mut Archive, buff: *mut c_void, size: size_t) -> ssize_t;
    pub fn archive_read_data_skip(a: *mut Archive) -> c_int;
    pub fn archive_error_string(a: *mut Archive) -> *const c_char;
    pub fn archive_format(a: *mut Archive) -> c_int;
    pub fn archive_filter_count(a: *mut Archive) -> c_int;
    pub fn archive_filter_code(a: *mut Archive, index: c_int) -> c_int;

    pub fn archive_entry_pathname_utf8(entry: *mut ArchiveEntry) -> *const c_char;
    pub fn archive_entry_pathname(entry: *mut ArchiveEntry) -> *const c_char;
    pub fn archive_entry_mtime_is_set(entry: *mut ArchiveEntry) -> c_int;
    pub fn archive_entry_mtime(entry: *mut ArchiveEntry) -> time_t;
    pub fn archive_entry_filetype(entry: *mut ArchiveEntry) -> c_uint;
    pub fn archive_entry_mode(entry: *mut ArchiveEntry) -> c_uint;
    pub fn archive_entry_perm(entry: *mut ArchiveEntry) -> c_uint;
    pub fn archive_entry_strmode(entry: *mut ArchiveEntry) -> *const c_char;
    pub fn archive_entry_size(entry: *mut ArchiveEntry) -> i64;
    pub fn archive_entry_is_encrypted(entry: *mut ArchiveEntry) -> c_int;
    pub fn archive_entry_hardlink(entry: *mut ArchiveEntry) -> *const c_char;
    pub fn archive_entry_uid(entry: *mut ArchiveEntry) -> i64;
    pub fn archive_entry_gid(entry: *mut ArchiveEntry) -> i64;
    pub fn archive_entry_uname_utf8(entry: *mut ArchiveEntry) -> *const c_char;
    pub fn archive_entry_gname_utf8(entry: *mut ArchiveEntry) -> *const c_char;

    pub fn archive_write_new() -> *mut Archive;
    pub fn archive_write_free(a: *mut Archive) -> c_int;
    pub fn archive_write_set_format_raw(a: *mut Archive) -> c_int;
    pub fn archive_write_set_format_zip(a: *mut Archive) -> c_int;
    pub fn archive_write_set_format_7zip(a: *mut Archive) -> c_int;
    pub fn archive_write_set_format_pax_restricted(a: *mut Archive) -> c_int;
    pub fn archive_write_add_filter_gzip(a: *mut Archive) -> c_int;
    pub fn archive_write_add_filter_bzip2(a: *mut Archive) -> c_int;
    pub fn archive_write_add_filter_xz(a: *mut Archive) -> c_int;
    pub fn archive_write_add_filter_zstd(a: *mut Archive) -> c_int;
    pub fn archive_write_set_format_option(
        a: *mut Archive,
        module: *const c_char,
        option: *const c_char,
        value: *const c_char,
    ) -> c_int;
    pub fn archive_write_set_filter_option(
        a: *mut Archive,
        module: *const c_char,
        option: *const c_char,
        value: *const c_char,
    ) -> c_int;
    pub fn archive_write_open_filename(a: *mut Archive, filename: *const c_char) -> c_int;
    pub fn archive_entry_new() -> *mut ArchiveEntry;
    pub fn archive_entry_free(entry: *mut ArchiveEntry);
    pub fn archive_entry_set_pathname(entry: *mut ArchiveEntry, name: *const c_char);
    pub fn archive_entry_set_filetype(entry: *mut ArchiveEntry, filetype: c_uint);
    pub fn archive_entry_set_perm(entry: *mut ArchiveEntry, perm: c_uint);
    pub fn archive_entry_set_size(entry: *mut ArchiveEntry, size: i64);
    pub fn archive_entry_set_mtime(entry: *mut ArchiveEntry, mtime: time_t, nsec: c_long);
    pub fn archive_write_header(a: *mut Archive, entry: *mut ArchiveEntry) -> c_int;
    pub fn archive_write_data(a: *mut Archive, data: *const c_void, size: size_t) -> ssize_t;
    pub fn archive_write_close(a: *mut Archive) -> c_int;
}
