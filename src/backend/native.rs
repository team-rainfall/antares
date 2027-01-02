use super::*;

fn path_cstr(path: &str) -> AResult<CString> {
    CString::new(path.as_bytes())
        .map_err(|_| ArchiveError::new("archive.the_archive_item_has_an_invalid_path"))
}

unsafe fn ptr_to_string(ptr: *const c_char) -> String {
    if ptr.is_null() {
        String::new()
    } else {
        CStr::from_ptr(ptr).to_string_lossy().into_owned()
    }
}

fn archive_pathname(entry: *mut sys::ArchiveEntry) -> String {
    unsafe {
        let utf8 = sys::archive_entry_pathname_utf8(entry);
        if !utf8.is_null() {
            return ptr_to_string(utf8);
        }
        ptr_to_string(sys::archive_entry_pathname(entry))
    }
}

// ---------------------------------------------------------------------------
// libarchive reader
// ---------------------------------------------------------------------------

struct ArchiveStream {
    reader: Box<ArchiveReader>,
    buffer: Vec<u8>,
    error: Option<String>,
}

unsafe extern "C" fn archive_stream_read(
    _archive: *mut sys::Archive,
    client_data: *mut c_void,
    buffer: *mut *const c_void,
) -> isize {
    if client_data.is_null() || buffer.is_null() {
        return -1;
    }
    let stream = &mut *(client_data as *mut ArchiveStream);
    let ArchiveStream {
        reader,
        buffer: internal,
        error,
    } = stream;
    match reader.read(internal.as_mut_slice()) {
        Ok(0) => {
            *buffer = std::ptr::null();
            0
        }
        Ok(count) => {
            *buffer = internal.as_ptr() as *const c_void;
            count as isize
        }
        Err(read_error) => {
            *error = Some(read_error.to_string());
            *buffer = std::ptr::null();
            -1
        }
    }
}

unsafe extern "C" fn archive_stream_skip(
    _archive: *mut sys::Archive,
    client_data: *mut c_void,
    request: i64,
) -> i64 {
    if client_data.is_null() || request < 0 {
        return -1;
    }
    let stream = &mut *(client_data as *mut ArchiveStream);
    let Ok(before) = stream.reader.seek(SeekFrom::Current(0)) else {
        return -1;
    };
    match stream.reader.seek(SeekFrom::Current(request)) {
        Ok(after) => after.saturating_sub(before) as i64,
        Err(_) => -1,
    }
}

unsafe extern "C" fn archive_stream_seek(
    _archive: *mut sys::Archive,
    client_data: *mut c_void,
    offset: i64,
    whence: c_int,
) -> i64 {
    if client_data.is_null() {
        return -1;
    }
    let stream = &mut *(client_data as *mut ArchiveStream);
    let position = match whence {
        0 => SeekFrom::Start(offset as u64),
        1 => SeekFrom::Current(offset),
        2 => SeekFrom::End(offset),
        _ => return -1,
    };
    match stream.reader.seek(position) {
        Ok(position) => position as i64,
        Err(_) => -1,
    }
}

unsafe extern "C" fn archive_stream_close(
    _archive: *mut sys::Archive,
    _client_data: *mut c_void,
) -> c_int {
    sys::ARCHIVE_OK
}

struct Reader {
    handle: *mut sys::Archive,
    allow_crc_errors: bool,
    stream: Option<Box<ArchiveStream>>,
}

impl Reader {
    fn new(path: &str, raw: bool) -> AResult<Self> {
        let handle = unsafe { sys::archive_read_new() };
        if handle.is_null() {
            return fail("archive.could_not_read_the_archive_contents");
        }
        let allow_crc_errors = behavior().allow_crc_errors;
        let mut reader = Self {
            handle,
            allow_crc_errors,
            stream: None,
        };
        unsafe {
            sys::archive_read_support_filter_all(handle);
            if raw {
                sys::archive_read_support_format_raw(handle);
            } else {
                sys::archive_read_support_format_all(handle);
            }
            if allow_crc_errors {
                let module = CString::new("zip").unwrap();
                let option = CString::new("ignorecrc32").unwrap();
                let value = CString::new("1").unwrap();
                let _ = sys::archive_read_set_format_option(
                    handle,
                    module.as_ptr(),
                    option.as_ptr(),
                    value.as_ptr(),
                );
            }
            if detect_volumes(path).is_some() {
                let source = open_source(path)?;
                let stream = Box::new(ArchiveStream {
                    reader: source,
                    buffer: vec![0u8; 128 * 1024],
                    error: None,
                });
                let client_data = &*stream as *const ArchiveStream as *mut c_void;
                reader.stream = Some(stream);
                reader.check(sys::archive_read_set_seek_callback(
                    handle,
                    Some(archive_stream_seek),
                ))?;
                reader.check(sys::archive_read_open2(
                    handle,
                    client_data,
                    None,
                    Some(archive_stream_read),
                    Some(archive_stream_skip),
                    Some(archive_stream_close),
                ))?;
            } else {
                let cpath = path_cstr(path)?;
                reader.check(sys::archive_read_open_filename(
                    handle,
                    cpath.as_ptr(),
                    128 * 1024,
                ))?;
            }
            if raw && sys::archive_filter_count(handle) <= 1 {
                return fail("archive.no_valid_archive_was_recognized");
            }
        }
        Ok(reader)
    }

    fn error_detail(&self) -> String {
        unsafe { ptr_to_string(sys::archive_error_string(self.handle)) }
    }

    fn check(&self, status: c_int) -> AResult<()> {
        if status >= sys::ARCHIVE_WARN && status != sys::ARCHIVE_RETRY {
            return Ok(());
        }
        let detail = self.error_detail();
        if is_password_error(&detail) {
            return require_password();
        }
        fail(if detail.is_empty() {
            "archive.could_not_read_the_archive_contents".to_string()
        } else {
            detail
        })
    }

    fn next(&mut self) -> AResult<Option<*mut sys::ArchiveEntry>> {
        let mut entry: *mut sys::ArchiveEntry = std::ptr::null_mut();
        let status = unsafe { sys::archive_read_next_header(self.handle, &mut entry) };
        if status == sys::ARCHIVE_EOF {
            return Ok(None);
        }
        self.check(status)?;
        Ok(Some(entry))
    }

    fn writable_type(&self) -> String {
        unsafe {
            if sys::archive_filter_count(self.handle) > 1 {
                return String::new();
            }
            match sys::archive_format(self.handle) & sys::ARCHIVE_FORMAT_BASE_MASK {
                sys::ARCHIVE_FORMAT_ZIP => "zip".to_string(),
                sys::ARCHIVE_FORMAT_7ZIP => "7z".to_string(),
                sys::ARCHIVE_FORMAT_TAR => "tar".to_string(),
                _ => String::new(),
            }
        }
    }

    fn copy_to<W: Write + ?Sized>(
        &mut self,
        mut destination: Option<&mut W>,
        limit: i64,
        job: Option<&Job>,
    ) -> AResult<i64> {
        let mut buffer = [0u8; 64 * 1024];
        let mut total: i64 = 0;
        loop {
            if job.map_or(false, |job| job.is_cancelled()) {
                return cancelled();
            }
            let count = unsafe {
                sys::archive_read_data(
                    self.handle,
                    buffer.as_mut_ptr() as *mut c_void,
                    buffer.len(),
                )
            };
            if count < 0 {
                let detail = self.error_detail();
                if self.allow_crc_errors && is_crc_error(&detail) {
                    return Ok(total);
                }
                self.check(count as c_int)?;
                continue;
            }
            if count == 0 {
                return Ok(total);
            }
            let count = count as usize;
            total += count as i64;
            if limit >= 0 && total > limit {
                return fail("archive.the_archive_item_exceeds_the_preview_size_limit");
            }
            if let Some(file) = destination.as_deref_mut() {
                if let Err(error) = file.write_all(&buffer[..count]) {
                    return Err(archive_io_error(error));
                }
            }
        }
    }
}

impl Drop for Reader {
    fn drop(&mut self) {
        unsafe {
            sys::archive_read_free(self.handle);
        }
        self.stream = None;
    }
}

struct Writer {
    handle: *mut sys::Archive,
}

impl Writer {
    fn new() -> AResult<Self> {
        let handle = unsafe { sys::archive_write_new() };
        if handle.is_null() {
            return fail("main.could_not_write_the_archive");
        }
        Ok(Self { handle })
    }

    fn check(&self, status: c_int) -> AResult<()> {
        if status == sys::ARCHIVE_OK {
            return Ok(());
        }
        fail(unsafe { ptr_to_string(sys::archive_error_string(self.handle)) })
    }
}

impl Drop for Writer {
    fn drop(&mut self) {
        unsafe {
            sys::archive_write_free(self.handle);
        }
    }
}

pub(super) fn write_archive_file(
    destination: &str,
    compressed: bool,
    format: &str,
    container: &str,
    fresh: &str,
    level: Option<i32>,
    job: Option<&Job>,
) -> AResult<()> {
    let writer = Writer::new()?;
    let handle = writer.handle;
    unsafe {
        if compressed {
            writer.check(sys::archive_write_set_format_raw(handle))?;
            let status = if format == "tar.gz" {
                sys::archive_write_add_filter_gzip(handle)
            } else if format == "tar.bz2" {
                sys::archive_write_add_filter_bzip2(handle)
            } else if format == "tar.xz" {
                sys::archive_write_add_filter_xz(handle)
            } else {
                sys::archive_write_add_filter_zstd(handle)
            };
            writer.check(status)?;
        } else if container == "zip" {
            writer.check(sys::archive_write_set_format_zip(handle))?;
        } else if container == "7z" {
            writer.check(sys::archive_write_set_format_7zip(handle))?;
        } else {
            writer.check(sys::archive_write_set_format_pax_restricted(handle))?;
        }

        if let Some(level) = level {
            let (module, value) = if compressed {
                match format {
                    "tar.gz" => ("gzip", level.clamp(0, 9).to_string()),
                    "tar.bz2" => ("bzip2", level.clamp(1, 9).to_string()),
                    "tar.xz" => ("xz", level.clamp(0, 9).to_string()),
                    _ => {
                        let zstd_level = if level <= 0 { 1 } else { (level * 2).min(22) };
                        ("zstd", zstd_level.to_string())
                    }
                }
            } else if container == "zip" {
                ("zip", level.clamp(0, 9).to_string())
            } else if container == "7z" {
                ("7zip", level.clamp(0, 9).to_string())
            } else {
                ("", String::new())
            };
            if !module.is_empty() {
                let cmodule = CString::new(module).unwrap();
                let coption = CString::new("compression-level").unwrap();
                let cvalue = CString::new(value.as_str()).unwrap();
                let status = if compressed {
                    sys::archive_write_set_filter_option(
                        handle,
                        cmodule.as_ptr(),
                        coption.as_ptr(),
                        cvalue.as_ptr(),
                    )
                } else {
                    sys::archive_write_set_format_option(
                        handle,
                        cmodule.as_ptr(),
                        coption.as_ptr(),
                        cvalue.as_ptr(),
                    )
                };
                if status < sys::ARCHIVE_WARN {
                    writer.check(status)?;
                }
            }
        }

        let cdest = path_cstr(destination)?;
        writer.check(sys::archive_write_open_filename(handle, cdest.as_ptr()))?;

        if compressed {
            let mut input =
                File::open(fresh).map_err(|error| ArchiveError::new(error.to_string()))?;
            let size = input
                .metadata()
                .map(|metadata| metadata.len() as i64)
                .unwrap_or(0);
            if let Some(job) = job {
                job.reset_done();
                job.set_total(size);
            }
            let entry = sys::archive_entry_new();
            if entry.is_null() {
                return fail("main.could_not_write_the_archive");
            }
            let entry_name = CString::new("archive.tar").unwrap();
            sys::archive_entry_set_pathname(entry, entry_name.as_ptr());
            sys::archive_entry_set_filetype(entry, sys::AE_IFREG);
            sys::archive_entry_set_size(entry, size);
            let header_status = sys::archive_write_header(handle, entry);
            sys::archive_entry_free(entry);
            writer.check(header_status)?;

            let mut buffer = [0u8; 128 * 1024];
            loop {
                if job.is_some_and(Job::is_cancelled) {
                    return cancelled();
                }
                let count = input
                    .read(&mut buffer)
                    .map_err(|error| ArchiveError::new(error.to_string()))?;
                if count == 0 {
                    break;
                }
                let written =
                    sys::archive_write_data(handle, buffer.as_ptr() as *const c_void, count);
                if written != count as isize {
                    let detail = ptr_to_string(sys::archive_error_string(handle));
                    return fail(detail);
                }
                if let Some(job) = job {
                    job.add_done(count as i64);
                }
            }
        }

        writer.check(sys::archive_write_close(handle))?;
    }
    Ok(())
}

fn read_gzip_metadata(path: &str, name: &mut String, modified: &mut Option<String>) {
    let mut input = match File::open(path) {
        Ok(file) => file,
        Err(_) => return,
    };
    let mut header = [0u8; 10];
    if input.read_exact(&mut header).is_err() || !header.starts_with(b"\x1f\x8b\x08") {
        return;
    }
    let timestamp = u32::from_le_bytes([header[4], header[5], header[6], header[7]]);
    if timestamp != 0 {
        *modified = iso_from_secs(timestamp as i64);
    }
    let flags = header[3];
    if flags & 8 == 0 {
        return;
    }
    if flags & 4 != 0 {
        let mut size = [0u8; 2];
        if input.read_exact(&mut size).is_err() {
            return;
        }
        let extra = u16::from_le_bytes(size) as i64;
        if input.seek(SeekFrom::Current(extra)).is_err() {
            return;
        }
    }
    let mut original = [0u8; 4096];
    let count = match input.read(&mut original) {
        Ok(count) => count,
        Err(_) => return,
    };
    let end = match original[..count].iter().position(|byte| *byte == 0) {
        Some(index) => index,
        None => return,
    };
    let stored = normalize(&String::from_utf8_lossy(&original[..end]));
    let stored = stored.rsplit('/').next().unwrap_or("").to_string();
    if !stored.is_empty() && stored != ".." {
        *name = stored;
    }
}

fn archive_owner(entry: *mut sys::ArchiveEntry) -> String {
    let uname = unsafe { sys::archive_entry_uname_utf8(entry) };
    let name = if uname.is_null() {
        String::new()
    } else {
        unsafe { ptr_to_string(uname) }
    };
    if !name.is_empty() {
        return name;
    }
    let uid = unsafe { sys::archive_entry_uid(entry) };
    if uid == 0 {
        "root".to_string()
    } else {
        uid.to_string()
    }
}

fn archive_group(entry: *mut sys::ArchiveEntry) -> String {
    let gname = unsafe { sys::archive_entry_gname_utf8(entry) };
    let name = if gname.is_null() {
        String::new()
    } else {
        unsafe { ptr_to_string(gname) }
    };
    if !name.is_empty() {
        return name;
    }
    let gid = unsafe { sys::archive_entry_gid(entry) };
    if gid == 0 {
        "root".to_string()
    } else {
        gid.to_string()
    }
}

fn fallback_mode(entry: *mut sys::ArchiveEntry) -> String {
    let file_type = unsafe { sys::archive_entry_filetype(entry) };
    let perm = unsafe { sys::archive_entry_perm(entry) };
    let type_char = if file_type == sys::AE_IFDIR {
        'd'
    } else if file_type == sys::AE_IFREG {
        '-'
    } else if file_type == 0o120000 {
        'l'
    } else {
        '?'
    };
    let mut mode = String::new();
    mode.push(type_char);
    for shift in [6u32, 3, 0] {
        let bits = (perm >> shift) & 7;
        mode.push(if bits & 4 != 0 { 'r' } else { '-' });
        mode.push(if bits & 2 != 0 { 'w' } else { '-' });
        mode.push(if bits & 1 != 0 { 'x' } else { '-' });
    }
    mode
}

fn archive_mode(entry: *mut sys::ArchiveEntry) -> String {
    let ptr = unsafe { sys::archive_entry_strmode(entry) };
    let mode = if ptr.is_null() {
        String::new()
    } else {
        unsafe { ptr_to_string(ptr) }
    };
    if mode.is_empty() {
        fallback_mode(entry)
    } else {
        mode
    }
}

fn list_native(path: &str, raw: bool, job: Option<&Job>) -> AResult<Listing> {
    let mut reader = Reader::new(path, raw)?;
    let mut result = Listing {
        source: path.to_string(),
        raw,
        ..Default::default()
    };
    while let Some(entry) = reader.next()? {
        if job.map_or(false, |job| job.is_cancelled()) {
            return cancelled();
        }
        let stored = archive_pathname(entry);
        let mut name = normalize(&stored);
        if raw {
            let file_name_value = file_name(path);
            let (stem, suffix) = split_ext(&file_name_value);
            const SUFFIXES: [&str; 8] = ["gz", "bz2", "xz", "zst", "lzma", "z", "lz4", "lz"];
            let lower = suffix.to_lowercase();
            name = if !stem.is_empty() && SUFFIXES.contains(&lower.as_str()) {
                stem.to_string()
            } else {
                format!("{file_name_value}.out")
            };
            let mut modified: Option<String> = None;
            read_gzip_metadata(path, &mut name, &mut modified);
            let size = reader.copy_to::<Vec<u8>>(None, -1, job)?;
            result
                .entries
                .push(describe(&name, &stored, false, size, modified));
            break;
        }
        if name.is_empty() {
            continue;
        }
        let modified = unsafe {
            if sys::archive_entry_mtime_is_set(entry) > 0 {
                iso_from_secs(sys::archive_entry_mtime(entry) as i64)
            } else {
                None
            }
        };
        let file_type = unsafe { sys::archive_entry_filetype(entry) };
        let size = unsafe { sys::archive_entry_size(entry) };
        let mut directory = file_type == sys::AE_IFDIR;
        let mut trailing_slash_file = false;
        if stored.ends_with('/') {
            if behavior().trailing_slash_directories {
                directory = true;
            } else if directory && size > 0 {
                // libarchive turns a regular entry whose name ends with '/' into
                // a directory. Undo that unless the user opted into it.
                directory = false;
                trailing_slash_file = true;
            }
        }
        let mode = adjust_mode_type(&archive_mode(entry), directory);
        let owner = archive_owner(entry);
        let group = archive_group(entry);
        let mut item = describe(&name, &stored, directory, size, modified);
        if let Value::Object(ref mut map) = item {
            map.insert(
                "encrypted".to_string(),
                Value::Bool(unsafe { sys::archive_entry_is_encrypted(entry) } > 0),
            );
            map.insert("mode".to_string(), Value::String(mode));
            map.insert("owner".to_string(), Value::String(owner));
            map.insert("group".to_string(), Value::String(group));
            if trailing_slash_file {
                map.insert("trailingSlashFile".to_string(), Value::Bool(true));
            }
        }
        result.entries.push(item);
    }
    result.type_ = reader.writable_type();
    unsafe {
        result.format_code = sys::archive_format(reader.handle) & sys::ARCHIVE_FORMAT_BASE_MASK;
        result.filter_code = if sys::archive_filter_count(reader.handle) > 0 {
            sys::archive_filter_code(reader.handle, 0)
        } else {
            sys::ARCHIVE_FILTER_NONE
        };
    }
    Ok(result)
}

pub(super) fn merge_listing_entries(listing: &mut Listing, extra_entries: Vec<Value>) {
    let mut by_path: BTreeMap<String, VecDeque<Value>> = BTreeMap::new();
    for entry in extra_entries {
        by_path
            .entry(str_field(&entry, "fullPath"))
            .or_default()
            .push_back(entry);
    }
    let current_behavior = behavior();
    for entry in &mut listing.entries {
        let key = str_field(entry, "fullPath");
        let Some(extra_entry) = by_path.get_mut(&key).and_then(|queue| queue.pop_front()) else {
            continue;
        };
        let extra_mode = str_field(&extra_entry, "mode");
        let extra_crc = str_field(&extra_entry, "crc32");
        let extra_packed = i64_field(&extra_entry, "packedSize");
        let extra_method = str_field(&extra_entry, "method");
        let extra_owner = str_field(&extra_entry, "owner");
        let extra_group = str_field(&extra_entry, "group");
        let extra_is_dir = item_is_dir(&extra_entry);

        if let Value::Object(ref mut map) = entry {
            if !extra_crc.is_empty() {
                map.insert("crc32".to_string(), Value::String(extra_crc));
            }
            if extra_packed >= 0 {
                map.insert("packedSize".to_string(), json!(extra_packed));
            }
            if !extra_method.is_empty() {
                map.insert("method".to_string(), Value::String(extra_method));
            }
            if !extra_mode.is_empty() {
                map.insert("mode".to_string(), Value::String(extra_mode.clone()));
            }
            if !extra_owner.is_empty() {
                map.insert("owner".to_string(), Value::String(extra_owner));
            }
            if !extra_group.is_empty() {
                map.insert("group".to_string(), Value::String(extra_group));
            }
        }

        let stored = str_field(entry, "storedPath");
        let size = i64_field(entry, "size");
        let was_directory = item_is_dir(entry);
        let mut directory = was_directory;
        let mut trailing_slash_file = false;
        if !extra_mode.is_empty() {
            if extra_mode.starts_with('d') {
                if current_behavior.trailing_slash_directories {
                    directory = true;
                } else if size > 0 && stored.ends_with('/') {
                    directory = false;
                    trailing_slash_file = true;
                } else {
                    directory = true;
                }
            } else if extra_mode.starts_with('-') {
                if stored.ends_with('/') || was_directory {
                    trailing_slash_file = !current_behavior.trailing_slash_directories;
                }
                directory = current_behavior.trailing_slash_directories && extra_is_dir;
            }
        } else if stored.ends_with('/') {
            if current_behavior.trailing_slash_directories {
                directory = true;
            } else if size > 0 {
                directory = false;
                trailing_slash_file = true;
            }
        }
        let mode = adjust_mode_type(&str_field(entry, "mode"), directory);
        if let Value::Object(ref mut map) = entry {
            map.insert("isDirectory".to_string(), Value::Bool(directory));
            map.insert("mode".to_string(), Value::String(mode));
            if trailing_slash_file {
                map.insert("trailingSlashFile".to_string(), Value::Bool(true));
            }
        }
    }
}

fn enrich_native(listing: &mut Listing, path: &str, password: &str, job: Option<&Job>) {
    let base = listing.format_code;
    if listing.filter_code != sys::ARCHIVE_FILTER_NONE
        || !(base == sys::ARCHIVE_FORMAT_ZIP
            || base == sys::ARCHIVE_FORMAT_7ZIP
            || base == sys::ARCHIVE_FORMAT_TAR)
    {
        return;
    }
    if base == sys::ARCHIVE_FORMAT_ZIP && enrich_native_zip(listing, path, job) {
        return;
    }
    if !behavior().backend_enabled(BackendKind::SevenZip) || !seven_zip_available() {
        return;
    }
    let Ok(extra) = list_seven_zip(path, password, job) else {
        return;
    };
    merge_listing_entries(listing, extra.entries);
}

fn create_native_archive(
    destination: &str,
    format: &str,
    container: &str,
    entries: &[Value],
    level: Option<i32>,
    job: Option<&Job>,
) -> AResult<()> {
    let writer = Writer::new()?;
    let handle = writer.handle;
    unsafe {
        if container == "zip" {
            writer.check(sys::archive_write_set_format_zip(handle))?;
        } else if container == "7z" {
            writer.check(sys::archive_write_set_format_7zip(handle))?;
        } else {
            writer.check(sys::archive_write_set_format_pax_restricted(handle))?;
        }
        if format == "tar.gz" {
            writer.check(sys::archive_write_add_filter_gzip(handle))?;
        } else if format == "tar.bz2" {
            writer.check(sys::archive_write_add_filter_bzip2(handle))?;
        } else if format == "tar.xz" {
            writer.check(sys::archive_write_add_filter_xz(handle))?;
        } else if format == "tar.zst" {
            writer.check(sys::archive_write_add_filter_zstd(handle))?;
        }
        if let Some(level) = level {
            let (module, value) = match format {
                "tar.gz" => ("gzip", level.clamp(0, 9).to_string()),
                "tar.bz2" => ("bzip2", level.clamp(1, 9).to_string()),
                "tar.xz" => ("xz", level.clamp(0, 9).to_string()),
                "tar.zst" => {
                    let zstd_level = if level <= 0 { 1 } else { (level * 2).min(22) };
                    ("zstd", zstd_level.to_string())
                }
                _ if container == "zip" => ("zip", level.clamp(0, 9).to_string()),
                _ if container == "7z" => ("7zip", level.clamp(0, 9).to_string()),
                _ => ("", String::new()),
            };
            if !module.is_empty() {
                let cmodule = CString::new(module).unwrap();
                let coption = CString::new("compression-level").unwrap();
                let cvalue = CString::new(value.as_str()).unwrap();
                let status = if format.starts_with("tar.") {
                    sys::archive_write_set_filter_option(
                        handle,
                        cmodule.as_ptr(),
                        coption.as_ptr(),
                        cvalue.as_ptr(),
                    )
                } else {
                    sys::archive_write_set_format_option(
                        handle,
                        cmodule.as_ptr(),
                        coption.as_ptr(),
                        cvalue.as_ptr(),
                    )
                };
                if status < sys::ARCHIVE_WARN {
                    writer.check(status)?;
                }
            }
        }
        let cdest = path_cstr(destination)?;
        writer.check(sys::archive_write_open_filename(handle, cdest.as_ptr()))?;
        for entry in entries {
            if job.is_some_and(Job::is_cancelled) {
                return cancelled();
            }
            let full_path = str_field(entry, "fullPath");
            if full_path.is_empty() {
                continue;
            }
            if let Some(job) = job {
                job.set_label(&full_path);
            }
            let directory = item_is_dir(entry);
            let source = str_field(entry, "source");
            let created = sys::archive_entry_new();
            if created.is_null() {
                return fail("main.could_not_write_the_archive");
            }
            let name = CString::new(full_path.as_bytes())
                .map_err(|_| ArchiveError::new("archive.the_archive_item_has_an_invalid_path"))?;
            sys::archive_entry_set_pathname(created, name.as_ptr());
            let mtime = entry_mtime_seconds(entry);
            if mtime > 0 {
                sys::archive_entry_set_mtime(created, mtime as _, 0);
            }
            if directory {
                sys::archive_entry_set_filetype(created, sys::AE_IFDIR);
                sys::archive_entry_set_perm(created, 0o755);
                sys::archive_entry_set_size(created, 0);
                let status = sys::archive_write_header(handle, created);
                sys::archive_entry_free(created);
                writer.check(status)?;
            } else {
                let mut input =
                    File::open(&source).map_err(|error| ArchiveError::new(error.to_string()))?;
                let size = input
                    .metadata()
                    .map(|metadata| metadata.len() as i64)
                    .unwrap_or(0);
                sys::archive_entry_set_filetype(created, sys::AE_IFREG);
                sys::archive_entry_set_perm(created, 0o644);
                sys::archive_entry_set_size(created, size);
                let status = sys::archive_write_header(handle, created);
                sys::archive_entry_free(created);
                writer.check(status)?;
                let mut buffer = [0u8; 128 * 1024];
                loop {
                    if job.is_some_and(Job::is_cancelled) {
                        return cancelled();
                    }
                    let count = input
                        .read(&mut buffer)
                        .map_err(|error| ArchiveError::new(error.to_string()))?;
                    if count == 0 {
                        break;
                    }
                    let written =
                        sys::archive_write_data(handle, buffer.as_ptr() as *const c_void, count);
                    if written != count as isize {
                        let detail = ptr_to_string(sys::archive_error_string(handle));
                        return fail(detail);
                    }
                    if let Some(job) = job {
                        job.add_done(count as i64);
                    }
                }
            }
        }
        if job.is_some_and(Job::is_cancelled) {
            return cancelled();
        }
        writer.check(sys::archive_write_close(handle))?;
    }
    Ok(())
}

pub(super) struct Native;
impl Backend for Native {
    fn accepts(&self, header: &[u8], _: bool) -> bool {
        // Flatpak bundles and AppImage/SquashFS files must be handled by their
        // dedicated readers, never as raw byte streams.
        !header.starts_with(b"flatpak\0")
    }

    fn list(&self, path: &str, password: &str, job: Option<&Job>) -> AResult<Listing> {
        match list_native(path, false, job) {
            Ok(mut listing) => {
                enrich_native(&mut listing, path, password, job);
                Ok(listing)
            }
            Err(e) if e.cancelled => Err(e),
            Err(e) => list_native(path, true, job).map_err(|_| e),
        }
    }
    fn create(&self, c: &Create<'_>) -> Option<AResult<()>> {
        (!c.encrypted()
            && matches!(
                c.format,
                "zip" | "7z" | "tar" | "tar.gz" | "tar.bz2" | "tar.xz" | "tar.zst"
            ))
        .then(|| {
            create_native_archive(
                c.output,
                c.format,
                c.container,
                c.entries,
                c.level,
                c.job,
            )
        })
    }
    fn extract(
        &self,
        listing: &Listing,
        items: &[Value],
        destination: &str,
        password: &str,
        job: Option<&Job>,
    ) -> AResult<()> {
        let listed = listing.index();
        let mut selection = Selection::new(items);
        let single_file = items.len() == 1 && !item_is_dir(&items[0]);
        let mut reader = Reader::new(&listing.source, listing.raw)?;
        while let Some(entry) = reader.next()? {
            if job.map_or(false, |job| job.is_cancelled()) {
                return cancelled();
            }
            let stored = archive_pathname(entry);
            let path = if listing.raw {
                listing
                    .entries
                    .first()
                    .map(|value| str_field(value, "fullPath"))
                    .unwrap_or_default()
            } else {
                normalize(&stored)
            };
            if !selection.mark(&path) {
                continue;
            }
            if let Some(job) = job {
                job.set_label(&path);
            }
            let output = target_path(destination, &path)?;
            let file_type = unsafe { sys::archive_entry_filetype(entry) };
            let listed_entry = listed.get(path.as_str()).copied();
            let listed_directory = listed_entry
                .map(item_is_dir)
                .unwrap_or(file_type == sys::AE_IFDIR);
            if listed_entry.map_or(false, |value| bool_field(value, "trailingSlashFile")) {
                if !extract_trailing_slash_file(listing, &path, &output, password, job)? {
                    return fail("archive.this_archive_item_is_not_a_regular_file");
                }
            } else if listed_directory {
                if fs::create_dir_all(&output).is_err() {
                    return fail("archive.could_not_create_the_destination_folder");
                }
            } else if file_type == sys::AE_IFREG
                && unsafe { sys::archive_entry_hardlink(entry) }.is_null()
            {
                if unsafe { sys::archive_entry_is_encrypted(entry) } > 0 {
                    let stub = json!({"encrypted": true, "storedPath": stored});
                    save_external(listing, &stub, &output, password, job)?;
                } else {
                    write_file(&output, |file| {
                        let mut writer = JobWriter { inner: file, job };
                        match reader.copy_to(Some(&mut writer), -1, job) {
                            Ok(_) => Ok(()),
                            Err(error) => {
                                if job.map_or(false, |job| job.is_cancelled()) {
                                    cancelled()
                                } else {
                                    Err(error)
                                }
                            }
                        }
                    })?;
                }
            } else if single_file {
                return fail("archive.this_archive_item_is_not_a_regular_file");
            }
            if single_file {
                break;
            }
        }
        if job.map_or(false, |job| job.is_cancelled()) {
            return cancelled();
        }
        if !selection.complete() {
            return fail("archive.the_selected_archive_item_could_not_be_found");
        }
        Ok(())
    }
}
