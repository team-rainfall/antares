use super::*;

pub(super) fn enrich_native_zip(listing: &mut Listing, path: &str, job: Option<&Job>) -> bool {
    let Ok(mut reader) = open_source(path) else {
        return false;
    };
    let Ok(Some(metas)) = read_zip_metadata(&mut reader, job, false) else {
        return false;
    };
    let mut extra = listing_from_zip_metadata(metas, path, true);
    for entry in &mut extra.entries {
        if let Value::Object(map) = entry {
            // ZIP central directories do not store owner/group names; keep the
            // values already read by libarchive instead of overwriting them.
            map.insert("owner".to_string(), Value::String(String::new()));
            map.insert("group".to_string(), Value::String(String::new()));
        }
    }
    merge_listing_entries(listing, extra.entries);
    true
}

fn zip_datetime_string(value: Option<zip::DateTime>) -> String {
    match value {
        Some(date) => format!(
            "{:04}-{:02}-{:02}T{:02}:{:02}:{:02}",
            date.year(),
            date.month(),
            date.day(),
            date.hour(),
            date.minute(),
            date.second()
        ),
        None => String::new(),
    }
}

#[derive(Clone)]
struct ZipMeta {
    stored: String,
    directory_hint: bool,
    size: u64,
    compressed_size: u64,
    crc32: u32,
    method: u16,
    modified: Option<String>,
    unix_mode: Option<u32>,
}

fn le_u16(bytes: &[u8], offset: usize) -> u16 {
    u16::from_le_bytes([bytes[offset], bytes[offset + 1]])
}

fn le_u32(bytes: &[u8], offset: usize) -> u32 {
    u32::from_le_bytes([
        bytes[offset],
        bytes[offset + 1],
        bytes[offset + 2],
        bytes[offset + 3],
    ])
}

fn le_u64(bytes: &[u8], offset: usize) -> u64 {
    u64::from_le_bytes([
        bytes[offset],
        bytes[offset + 1],
        bytes[offset + 2],
        bytes[offset + 3],
        bytes[offset + 4],
        bytes[offset + 5],
        bytes[offset + 6],
        bytes[offset + 7],
    ])
}

fn crc32_bytes(bytes: &[u8]) -> u32 {
    let mut crc = 0xffff_ffffu32;
    for byte in bytes {
        crc ^= *byte as u32;
        for _ in 0..8 {
            let mask = if crc & 1 != 0 { 0xedb8_8320 } else { 0 };
            crc = (crc >> 1) ^ mask;
        }
    }
    !crc
}

const CP437_HIGH: [char; 128] = [
    '\u{00c7}', '\u{00fc}', '\u{00e9}', '\u{00e2}', '\u{00e4}', '\u{00e0}', '\u{00e5}', '\u{00e7}',
    '\u{00ea}', '\u{00eb}', '\u{00e8}', '\u{00ef}', '\u{00ee}', '\u{00ec}', '\u{00c4}', '\u{00c5}',
    '\u{00c9}', '\u{00e6}', '\u{00c6}', '\u{00f4}', '\u{00f6}', '\u{00f2}', '\u{00fb}', '\u{00f9}',
    '\u{00ff}', '\u{00d6}', '\u{00dc}', '\u{00a2}', '\u{00a3}', '\u{00a5}', '\u{20a7}', '\u{0192}',
    '\u{00e1}', '\u{00ed}', '\u{00f3}', '\u{00fa}', '\u{00f1}', '\u{00d1}', '\u{00aa}', '\u{00ba}',
    '\u{00bf}', '\u{2310}', '\u{00ac}', '\u{00bd}', '\u{00bc}', '\u{00a1}', '\u{00ab}', '\u{00bb}',
    '\u{2591}', '\u{2592}', '\u{2593}', '\u{2502}', '\u{2524}', '\u{2561}', '\u{2562}', '\u{2556}',
    '\u{2555}', '\u{2563}', '\u{2551}', '\u{2557}', '\u{255d}', '\u{255c}', '\u{255b}', '\u{2510}',
    '\u{2514}', '\u{2534}', '\u{252c}', '\u{251c}', '\u{2500}', '\u{253c}', '\u{255e}', '\u{255f}',
    '\u{255a}', '\u{2554}', '\u{2569}', '\u{2566}', '\u{2560}', '\u{2550}', '\u{256c}', '\u{2567}',
    '\u{2568}', '\u{2564}', '\u{2565}', '\u{2559}', '\u{2558}', '\u{2552}', '\u{2553}', '\u{256b}',
    '\u{256a}', '\u{2518}', '\u{250c}', '\u{2588}', '\u{2584}', '\u{258c}', '\u{2590}', '\u{2580}',
    '\u{03b1}', '\u{00df}', '\u{0393}', '\u{03c0}', '\u{03a3}', '\u{03c3}', '\u{00b5}', '\u{03c4}',
    '\u{03a6}', '\u{0398}', '\u{03a9}', '\u{03b4}', '\u{221e}', '\u{03c6}', '\u{03b5}', '\u{2229}',
    '\u{2261}', '\u{00b1}', '\u{2265}', '\u{2264}', '\u{2320}', '\u{2321}', '\u{00f7}', '\u{2248}',
    '\u{00b0}', '\u{2219}', '\u{00b7}', '\u{221a}', '\u{207f}', '\u{00b2}', '\u{25a0}', '\u{00a0}',
];

fn decode_zip_name(raw: &[u8], is_utf8: bool) -> String {
    if is_utf8 {
        return String::from_utf8_lossy(raw).into_owned();
    }
    if raw.iter().all(|byte| *byte < 0x80) {
        return String::from_utf8_lossy(raw).into_owned();
    }
    raw.iter()
        .map(|byte| {
            if *byte < 0x80 {
                *byte as char
            } else {
                CP437_HIGH[(*byte - 0x80) as usize]
            }
        })
        .collect()
}

pub(super) fn dos_datetime_string(datepart: u16, timepart: u16) -> Option<String> {
    let second_raw = ((timepart & 0x1f) << 1) as u8;
    if second_raw > 60 {
        return None;
    }
    let second = second_raw.min(58);
    let minute = ((timepart >> 5) & 0x3f) as u8;
    let hour = ((timepart >> 11) & 0x1f) as u8;
    let day = (datepart & 0x1f) as u8;
    let month = ((datepart >> 5) & 0x0f) as u8;
    let year = ((datepart >> 9) & 0x7f) + 1980;
    if !(1980..=2107).contains(&year)
        || !(1..=12).contains(&month)
        || day == 0
        || hour > 23
        || minute > 59
    {
        return None;
    }
    let leap = (year % 4 == 0) && ((year % 25 != 0) || (year % 16 == 0));
    let max_day = match month {
        4 | 6 | 9 | 11 => 30,
        2 if leap => 29,
        2 => 28,
        _ => 31,
    };
    if day > max_day {
        return None;
    }
    Some(format!(
        "{year:04}-{month:02}-{day:02}T{hour:02}:{minute:02}:{second:02}"
    ))
}

fn zip_method_label(method: u16) -> String {
    match method {
        0 => "Stored".to_string(),
        8 => "Deflated".to_string(),
        9 => "Deflate64".to_string(),
        other => format!("Unsupported({other})"),
    }
}

/// Reads ZIP metadata straight from the central directory without touching the
/// local headers or constructing a decompressor for every entry. This makes
/// listing large ZIPs with many entries much faster than seeking through every
/// local header. Returns `Ok(None)` when the archive needs the general fallback
/// path (multi-disk ZIP64, prepended data, encryption or unsupported methods).
fn read_zip_metadata(
    reader: &mut ArchiveReader,
    job: Option<&Job>,
    strict_global: bool,
) -> AResult<Option<Vec<ZipMeta>>> {
    let file_len = match reader.seek(SeekFrom::End(0)) {
        Ok(length) => length,
        Err(_) => return Ok(None),
    };
    if file_len < 22 {
        return Ok(None);
    }
    let tail_len = file_len.min(22 + 65_535 + 20) as usize;
    let tail_start = file_len - tail_len as u64;
    if reader.seek(SeekFrom::Start(tail_start)).is_err() {
        return Ok(None);
    }
    let mut tail = vec![0u8; tail_len];
    if reader.read_exact(&mut tail).is_err() {
        return Ok(None);
    }
    let mut eocd_index = None;
    let mut search = tail.len() - 22;
    loop {
        if tail[search..search + 4] == *b"PK\x05\x06" {
            let comment_length = le_u16(&tail, search + 20) as usize;
            if search + 22 + comment_length == tail.len() {
                eocd_index = Some(search);
                break;
            }
        }
        if search == 0 {
            break;
        }
        search -= 1;
    }
    let Some(eocd_index) = eocd_index else {
        return Ok(None);
    };
    let eocd_abs = tail_start + eocd_index as u64;
    let eocd = &tail[eocd_index..eocd_index + 22];
    let mut disk = le_u16(eocd, 4) as u32;
    let mut cd_disk = le_u16(eocd, 6) as u32;
    let mut entries_on_disk = le_u16(eocd, 8) as u64;
    let mut total_entries = le_u16(eocd, 10) as u64;
    let mut cd_size = le_u32(eocd, 12) as u64;
    let mut cd_offset = le_u32(eocd, 16) as u64;
    let needs_zip64 = total_entries == 0xffff
        || entries_on_disk == 0xffff
        || cd_size == 0xffff_ffff
        || cd_offset == 0xffff_ffff
        || disk == 0xffff
        || cd_disk == 0xffff;
    if needs_zip64 {
        if eocd_abs < 20 {
            return Ok(None);
        }
        let locator_offset = eocd_abs - 20;
        if reader.seek(SeekFrom::Start(locator_offset)).is_err() {
            return Ok(None);
        }
        let mut locator = [0u8; 20];
        if reader.read_exact(&mut locator).is_err() || &locator[0..4] != b"PK\x06\x07" {
            return Ok(None);
        }
        let zip64_disk = le_u32(&locator, 4);
        let zip64_offset = le_u64(&locator, 8);
        let total_disks = le_u32(&locator, 16);
        if zip64_disk != 0 || total_disks > 1 {
            return Ok(None);
        }
        if reader.seek(SeekFrom::Start(zip64_offset)).is_err() {
            return Ok(None);
        }
        let mut record = [0u8; 56];
        if reader.read_exact(&mut record).is_err() || &record[0..4] != b"PK\x06\x06" {
            return Ok(None);
        }
        disk = le_u32(&record, 16);
        cd_disk = le_u32(&record, 20);
        entries_on_disk = le_u64(&record, 24);
        total_entries = le_u64(&record, 32);
        cd_size = le_u64(&record, 40);
        cd_offset = le_u64(&record, 48);
    }
    if strict_global && (disk != 0 || cd_disk != 0 || entries_on_disk != total_entries) {
        return Ok(None);
    }
    if total_entries > 10_000_000 || cd_size > 1_073_741_824 {
        return Ok(None);
    }
    let cd_abs = if disk == 0 && cd_disk == 0 {
        cd_offset
    } else {
        let ArchiveReader::Volumes(volumes) = &*reader else {
            return Ok(None);
        };
        let Some(volume) = volumes.volumes.get(cd_disk as usize) else {
            return Ok(None);
        };
        let Some(offset) = volume.start.checked_add(cd_offset) else {
            return Ok(None);
        };
        offset
    };
    let cd_length = match usize::try_from(cd_size) {
        Ok(length) => length,
        Err(_) => return Ok(None),
    };
    if cd_abs
        .checked_add(cd_size)
        .map_or(true, |end| end > file_len)
    {
        return Ok(None);
    }
    if reader.seek(SeekFrom::Start(cd_abs)).is_err() {
        return Ok(None);
    }
    let mut directory = vec![0u8; cd_length];
    if reader.read_exact(&mut directory).is_err() {
        return Ok(None);
    }
    let mut metas = Vec::with_capacity(total_entries as usize);
    let mut position = 0usize;
    for entry_index in 0..total_entries {
        if entry_index % 512 == 0 && job.map_or(false, |job| job.is_cancelled()) {
            return cancelled();
        }
        if position + 46 > directory.len() || directory[position..position + 4] != *b"PK\x01\x02" {
            return Ok(None);
        }
        let record = &directory[position..position + 46];
        let version_made_by = le_u16(record, 4);
        let flags = le_u16(record, 8);
        let mut method = le_u16(record, 10);
        let modified_time = le_u16(record, 12);
        let modified_date = le_u16(record, 14);
        let crc32 = le_u32(record, 16);
        let compressed_size_32 = le_u32(record, 20) as u64;
        let uncompressed_size_32 = le_u32(record, 24) as u64;
        let name_length = le_u16(record, 28) as usize;
        let extra_length = le_u16(record, 30) as usize;
        let comment_length = le_u16(record, 32) as usize;
        let mut disk_start = le_u16(record, 34) as u32;
        let external_attributes = le_u32(record, 38);
        let mut local_offset = le_u32(record, 42) as u64;
        let name_start = position + 46;
        let extra_start = name_start + name_length;
        let comment_start = extra_start + extra_length;
        let record_end = comment_start + comment_length;
        if record_end > directory.len() {
            return Ok(None);
        }
        let raw_name = &directory[name_start..extra_start];
        let raw_extra = &directory[extra_start..comment_start];
        let mut uncompressed_size = uncompressed_size_32;
        let mut compressed_size = compressed_size_32;
        let mut unicode_name: Option<String> = None;
        let mut extra_pos = 0usize;
        while extra_pos + 4 <= raw_extra.len() {
            let field_id = le_u16(raw_extra, extra_pos);
            let field_length = le_u16(raw_extra, extra_pos + 2) as usize;
            extra_pos += 4;
            if extra_pos + field_length > raw_extra.len() {
                break;
            }
            let data = &raw_extra[extra_pos..extra_pos + field_length];
            match field_id {
                0x0001 => {
                    let mut offset = 0usize;
                    if uncompressed_size_32 == 0xffff_ffff && offset + 8 <= data.len() {
                        uncompressed_size = le_u64(data, offset);
                        offset += 8;
                    }
                    if compressed_size_32 == 0xffff_ffff && offset + 8 <= data.len() {
                        compressed_size = le_u64(data, offset);
                        offset += 8;
                    }
                    if local_offset == 0xffff_ffff && offset + 8 <= data.len() {
                        local_offset = le_u64(data, offset);
                        offset += 8;
                    }
                    if disk_start == 0xffff && offset + 4 <= data.len() {
                        disk_start = le_u32(data, offset);
                    }
                }
                0x7075 => {
                    if data.len() >= 5 && data[0] == 1 && crc32_bytes(raw_name) == le_u32(data, 1) {
                        if let Ok(text) = std::str::from_utf8(&data[5..]) {
                            unicode_name = Some(text.to_string());
                        }
                    }
                }
                0x9901 => {
                    if data.len() >= 7 {
                        method = le_u16(data, 5);
                    }
                }
                _ => {}
            }
            extra_pos += field_length;
        }
        let _ = local_offset;
        let encrypted = flags & 0x0001 != 0;
        if strict_global {
            if disk_start != 0 {
                return Ok(None);
            }
            if encrypted || !(matches!(method, 0 | 8 | 9)) {
                return Ok(None);
            }
        }
        let stored = unicode_name.unwrap_or_else(|| decode_zip_name(raw_name, flags & 0x0800 != 0));
        let unix_mode = if external_attributes == 0 {
            None
        } else {
            match (version_made_by >> 8) as u8 {
                3 => Some(external_attributes >> 16),
                0 => {
                    let mut mode = if external_attributes & 0x10 == 0x10 {
                        0o040000 | 0o0775
                    } else {
                        0o100000 | 0o0664
                    };
                    if external_attributes & 0x01 == 0x01 {
                        mode &= 0o0555;
                    }
                    Some(mode)
                }
                _ => None,
            }
        };
        let modified = dos_datetime_string(modified_date, modified_time);
        let directory_hint = stored.ends_with('/') || stored.ends_with('\\');
        metas.push(ZipMeta {
            stored,
            directory_hint,
            size: uncompressed_size,
            compressed_size,
            crc32,
            method,
            modified,
            unix_mode,
        });
        position = record_end;
    }
    Ok(Some(metas))
}

fn listing_from_zip_metadata(
    metas: Vec<ZipMeta>,
    path: &str,
    preserve_missing_mode: bool,
) -> Listing {
    let current_behavior = behavior();
    let mut result = Listing {
        source: path.to_string(),
        type_: "zip".to_string(),
        format_code: sys::ARCHIVE_FORMAT_ZIP,
        backend: BackendKind::RustZip,
        method: "Deflate".to_string(),
        ..Default::default()
    };
    for meta in metas {
        let stored = meta.stored;
        let path_name = normalize(&stored);
        if path_name.is_empty() {
            continue;
        }
        let mode_value = meta.unix_mode.unwrap_or(0);
        let mode_type = mode_value & 0o170000;
        let mut directory = if mode_type == 0o040000 {
            true
        } else if mode_type == 0o100000 {
            false
        } else {
            meta.directory_hint
        };
        let size = meta.size as i64;
        let mut trailing_slash_file = false;
        if stored.ends_with('/') {
            if current_behavior.trailing_slash_directories {
                directory = true;
            } else if !directory && size > 0 {
                trailing_slash_file = true;
            } else if directory && mode_type != 0o040000 && size > 0 {
                directory = false;
                trailing_slash_file = true;
            }
        }
        let mut item = describe(&path_name, &stored, directory, size, meta.modified);
        if let Value::Object(ref mut map) = item {
            map.insert(
                "crc32".to_string(),
                Value::String(format!("{:08x}", meta.crc32)),
            );
            map.insert("packedSize".to_string(), json!(meta.compressed_size as i64));
            map.insert(
                "method".to_string(),
                Value::String(zip_method_label(meta.method)),
            );
            let mode = if preserve_missing_mode && meta.unix_mode.is_none() {
                String::new()
            } else {
                mode_string_from_unix(mode_value, directory)
            };
            map.insert("mode".to_string(), Value::String(mode));
            map.insert("owner".to_string(), Value::String("root".to_string()));
            map.insert("group".to_string(), Value::String("root".to_string()));
            if trailing_slash_file {
                map.insert("trailingSlashFile".to_string(), Value::Bool(true));
            }
        }
        result.entries.push(item);
    }
    result
}

pub(super) fn pigzpp_listing(path: &str, job: Option<&Job>, limit: u64) -> AResult<Listing> {
    let unsupported = || ArchiveError::unsupported("archive.could_not_read_the_archive_contents");
    let metas = read_zip_metadata(&mut *open_source(path)?, job, true)?.ok_or_else(unsupported)?;
    // Keep indexes aligned with ZipReader; route large members to streaming backends.
    if metas.iter().any(|m| {
        !matches!(m.method, 0 | 8)
            || m.size.max(m.compressed_size) > limit
            || normalize(&m.stored).is_empty()
            || !matches!(m.unix_mode.unwrap_or(0) & 0o170000, 0 | 0o040000 | 0o100000)
    }) {
        return Err(unsupported());
    }
    Ok(listing_from_zip_metadata(metas, path, false))
}

fn list_rust_zip(path: &str, job: Option<&Job>) -> AResult<Listing> {
    let mut reader = open_source(path)?;
    if let Some(metas) = read_zip_metadata(&mut reader, job, true)? {
        return Ok(listing_from_zip_metadata(metas, path, false));
    }
    let mut archive = zip::ZipArchive::new(reader)
        .map_err(|_| ArchiveError::unsupported("archive.no_valid_archive_was_recognized"))?;
    let current_behavior = behavior();
    let mut result = Listing {
        source: path.to_string(),
        type_: "zip".to_string(),
        format_code: sys::ARCHIVE_FORMAT_ZIP,
        backend: BackendKind::RustZip,
        method: "Deflate".to_string(),
        ..Default::default()
    };
    for index in 0..archive.len() {
        if job.map_or(false, |job| job.is_cancelled()) {
            return cancelled();
        }
        let entry = archive.by_index(index).map_err(|_| {
            ArchiveError::unsupported("archive.could_not_read_the_archive_contents")
        })?;
        if entry.encrypted() {
            return Err(ArchiveError::unsupported(
                "archive.could_not_read_the_archive_contents",
            ));
        }
        let stored = entry.name().map_err(zip_error)?.into_owned();
        let path_name = normalize(&stored);
        if path_name.is_empty() {
            continue;
        }
        let mode_value = entry.unix_mode().unwrap_or(0);
        let mode_type = mode_value & 0o170000;
        let mut directory = if mode_type == 0o040000 {
            true
        } else if mode_type == 0o100000 {
            false
        } else {
            entry.is_dir()
        };
        let size = entry.size() as i64;
        let mut trailing_slash_file = false;
        if stored.ends_with('/') {
            if current_behavior.trailing_slash_directories {
                directory = true;
            } else if !directory && size > 0 {
                trailing_slash_file = true;
            } else if directory && mode_type != 0o040000 && size > 0 {
                directory = false;
                trailing_slash_file = true;
            }
        }
        let modified =
            Some(zip_datetime_string(entry.last_modified())).filter(|text| !text.is_empty());
        let mut item = describe(&path_name, &stored, directory, size, modified);
        if let Value::Object(ref mut map) = item {
            map.insert(
                "crc32".to_string(),
                Value::String(format!("{:08x}", entry.crc32())),
            );
            map.insert(
                "packedSize".to_string(),
                json!(entry.compressed_size() as i64),
            );
            map.insert(
                "method".to_string(),
                Value::String(normalize_method(&format!("{:?}", entry.compression()))),
            );
            map.insert(
                "mode".to_string(),
                Value::String(mode_string_from_unix(mode_value, directory)),
            );
            map.insert("owner".to_string(), Value::String("root".to_string()));
            map.insert("group".to_string(), Value::String("root".to_string()));
            if trailing_slash_file {
                map.insert("trailingSlashFile".to_string(), Value::Bool(true));
            }
        }
        result.entries.push(item);
    }
    Ok(result)
}

fn create_rust_zip(
    path: &str,
    entries: &[Value],
    level: Option<i32>,
    job: Option<&Job>,
) -> AResult<()> {
    let file = File::create(path).map_err(|error| ArchiveError::new(error.to_string()))?;
    let mut writer = zip::ZipWriter::new(file);
    let stored = level == Some(0);
    let compression = if stored {
        zip::CompressionMethod::Stored
    } else {
        zip::CompressionMethod::Deflated
    };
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
        let options = zip::write::SimpleFileOptions::default()
            .compression_method(compression)
            .compression_level(if stored {
                None
            } else {
                Some(level.unwrap_or(6).clamp(0, 9) as i64)
            });
        if item_is_dir(entry) {
            writer
                .add_directory(full_path, options)
                .map_err(|error| ArchiveError::new(error.to_string()))?;
            continue;
        }
        writer
            .start_file(full_path, options.unix_permissions(0o644))
            .map_err(|error| ArchiveError::new(error.to_string()))?;
        let source = str_field(entry, "source");
        let mut input =
            File::open(&source).map_err(|error| ArchiveError::new(error.to_string()))?;
        std::io::copy(&mut input, &mut JobWriter { inner: &mut writer, job })
            .map_err(archive_io_error)?;
    }
    if job.is_some_and(Job::is_cancelled) {
        return cancelled();
    }
    writer
        .finish()
        .map_err(|error| ArchiveError::new(error.to_string()))?;
    Ok(())
}

fn zip_error(e: zip::result::ZipError) -> ArchiveError {
    ArchiveError::new(e.to_string())
}

fn decode(listing: &Listing, items: &[Value], destination: &str, job: Option<&Job>) -> AResult<()> {
    use std::sync::atomic::{AtomicUsize, Ordering};
    let archive = zip::ZipArchive::new(open_source(&listing.source)?).map_err(zip_error)?;
    let listed = listing.index();
    let mut selection = Selection::new(items);
    let mut outputs = BTreeSet::new();
    let mut unique = true;
    let mut files = Vec::new();
    let single = items.len() == 1 && !item_is_dir(&items[0]);
    for index in 0..archive.len() {
        if job.is_some_and(Job::is_cancelled) {
            return cancelled();
        }
        let entry = archive.by_index_data(index).map_err(zip_error)?;
        let path = normalize(&entry.name().map_err(zip_error)?);
        if !selection.mark(&path) {
            continue;
        }
        let output = target_path(destination, &path)?;
        let item = listed.get(path.as_str());
        let trailing = item.is_some_and(|v| bool_field(v, "trailingSlashFile"));
        if !trailing && (item.is_some_and(|v| item_is_dir(v)) || entry.is_dir()) {
            fs::create_dir_all(output).map_err(archive_io_error)?;
        } else if trailing || entry.is_file() {
            // Duplicate names must be written in archive order, also on case-insensitive volumes.
            unique &= outputs.insert(output.to_lowercase());
            files.push((index, path, output));
        } else if single {
            return fail("archive.this_archive_item_is_not_a_regular_file");
        }
        if single {
            break;
        }
    }
    if !selection.complete() {
        return fail("archive.the_selected_archive_item_could_not_be_found");
    }
    let workers = if unique {
        threads().min(files.len())
    } else {
        1
    };
    let next = AtomicUsize::new(0);
    let allow_crc = behavior().allow_crc_errors;
    let process_file = |source: &mut ArchiveReader, index: usize, path: &str, output: &str| -> AResult<()> {
        if let Some(job) = job {
            job.set_label(path);
        }
        let options = zip::ZipReadOptions::new().ignore_crc32(allow_crc);
        let mut entry = archive
            .by_index_data(index)
            .map_err(zip_error)?
            .with_reader(source, options)
            .map_err(zip_error)?;
        write_file(output, |inner| {
            match std::io::copy(&mut entry, &mut JobWriter { inner, job }) {
                Ok(_) => Ok(()),
                Err(e) if allow_crc && is_crc_error(&e.to_string()) => Ok(()),
                Err(e) => Err(archive_io_error(e)),
            }
        })
    };
    if workers <= 1 {
        let mut source = open_source(&listing.source)?;
        while let Some((index, path, output)) = files.get(next.fetch_add(1, Ordering::Relaxed)) {
            if job.is_some_and(Job::is_cancelled) {
                return cancelled();
            }
            process_file(&mut source, *index, path, output)?;
        }
        return Ok(());
    }
    // Share immutable central-directory metadata, never the seek cursor or inflater.
    let failed: std::sync::Mutex<Option<(String, ArchiveError)>> = std::sync::Mutex::new(None);
    let record = |path: String, error: ArchiveError| {
        let mut slot = failed
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if slot.is_none() {
            *slot = Some((path, error));
        }
    };
    std::thread::scope(|scope| {
        let handles: Vec<_> = (0..workers)
            .map(|_| {
                scope.spawn(|| {
                    let mut source = match open_source(&listing.source) {
                        Ok(source) => source,
                        Err(error) => {
                            record(String::new(), error);
                            next.store(files.len(), Ordering::Relaxed);
                            return;
                        }
                    };
                    loop {
                        if job.is_some_and(Job::is_cancelled) {
                            record(String::new(), ArchiveError::cancelled());
                            next.store(files.len(), Ordering::Relaxed);
                            return;
                        }
                        let Some((index, path, output)) =
                            files.get(next.fetch_add(1, Ordering::Relaxed))
                        else {
                            return;
                        };
                        if let Err(error) = process_file(&mut source, *index, path, output) {
                            let path = if error.cancelled {
                                String::new()
                            } else {
                                path.clone()
                            };
                            record(path, error);
                            next.store(files.len(), Ordering::Relaxed);
                            return;
                        }
                    }
                })
            })
            .collect();
        for handle in handles {
            handle
                .join()
                .map_err(|_| ArchiveError::new("archive.could_not_read_the_archive_contents"))?;
        }
        Ok::<(), ArchiveError>(())
    })?;
    let failure = failed
        .into_inner()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    if let Some((path, error)) = failure {
        if !path.is_empty() {
            if let Some(job) = job {
                job.set_label(&path);
            }
        }
        return Err(error);
    }
    Ok(())
}
pub(super) struct RustZip;
impl Backend for RustZip {
    fn list(&self, path: &str, _: &str, job: Option<&Job>) -> AResult<Listing> {
        list_rust_zip(path, job)
    }
    fn create(&self, c: &Create<'_>) -> Option<AResult<()>> {
        (!c.encrypted() && c.format == "zip")
            .then(|| create_rust_zip(c.output, c.entries, c.level, c.job))
    }
    fn extract(
        &self,
        listing: &Listing,
        items: &[Value],
        destination: &str,
        _: &str,
        job: Option<&Job>,
    ) -> AResult<()> {
        decode(listing, items, destination, job)
    }
}
