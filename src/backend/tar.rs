use super::*;
use std::io::Cursor;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum TarCompression {
    None,
    Gzip,
    Lzop,
    Lrzip,
}

impl TarCompression {
    fn is_compressed(self) -> bool {
        !matches!(self, Self::None)
    }

    fn type_name(self) -> &'static str {
        if self.is_compressed() {
            ""
        } else {
            "tar"
        }
    }

    fn method(self) -> &'static str {
        match self {
            Self::None => "Store",
            Self::Gzip => "GZip",
            Self::Lzop => "LZOP",
            Self::Lrzip => "LRZIP",
        }
    }

    fn filter_code(self) -> c_int {
        match self {
            Self::None => sys::ARCHIVE_FILTER_NONE,
            Self::Gzip => sys::ARCHIVE_FILTER_GZIP,
            Self::Lzop => sys::ARCHIVE_FILTER_LZOP,
            Self::Lrzip => sys::ARCHIVE_FILTER_LRZIP,
        }
    }
}

fn parse_tar_octal(field: &[u8]) -> Option<u64> {
    if field.first().map_or(false, |byte| byte & 0x80 != 0) {
        let mut value: u64 = 0;
        for byte in field.iter().skip(1) {
            value = (value << 8) | *byte as u64;
        }
        return Some(value);
    }
    let text = std::str::from_utf8(field).ok()?;
    let trimmed = text.trim_matches(|character: char| {
        character == '\0' || character == ' ' || character == '\n' || character == '\r'
    });
    if trimmed.is_empty() {
        return Some(0);
    }
    u64::from_str_radix(trimmed, 8).ok()
}

fn tar_string(field: &[u8]) -> String {
    let end = field
        .iter()
        .position(|byte| *byte == 0)
        .unwrap_or(field.len());
    String::from_utf8_lossy(&field[..end]).to_string()
}

fn skip_reader_bytes<R: Read + ?Sized>(reader: &mut R, mut count: u64) -> AResult<()> {
    let mut buffer = [0u8; 8192];
    while count > 0 {
        let want = count.min(buffer.len() as u64) as usize;
        let read = reader
            .read(&mut buffer[..want])
            .map_err(|error| ArchiveError::new(error.to_string()))?;
        if read == 0 {
            return fail("archive.could_not_read_the_archive_contents");
        }
        count -= read as u64;
    }
    Ok(())
}

fn skip_tar_data<R: Read + ?Sized>(reader: &mut R, size: u64) -> AResult<()> {
    skip_reader_bytes(reader, size)?;
    let padding = (512 - (size % 512)) % 512;
    skip_reader_bytes(reader, padding)
}

struct TarHeader {
    name: String,
    size: u64,
    mode: u32,
    mtime: i64,
    typeflag: u8,
    uname: String,
    gname: String,
}

fn tar_next_header<R: Read + ?Sized>(reader: &mut R) -> AResult<Option<TarHeader>> {
    loop {
        let mut header = [0u8; 512];
        let mut filled = 0usize;
        while filled < header.len() {
            let count = reader
                .read(&mut header[filled..])
                .map_err(|error| ArchiveError::new(error.to_string()))?;
            if count == 0 {
                if filled == 0 {
                    return Ok(None);
                }
                return Err(ArchiveError::unsupported(
                    "archive.no_valid_archive_was_recognized",
                ));
            }
            filled += count;
        }
        if header.iter().all(|byte| *byte == 0) {
            return Ok(None);
        }
        let stored_checksum = parse_tar_octal(&header[148..156])
            .ok_or_else(|| ArchiveError::unsupported("archive.no_valid_archive_was_recognized"))?;
        let mut sum: u64 = 0;
        for (index, byte) in header.iter().enumerate() {
            sum += if (148..156).contains(&index) {
                b' ' as u64
            } else {
                *byte as u64
            };
        }
        if sum != stored_checksum {
            return Err(ArchiveError::unsupported(
                "archive.no_valid_archive_was_recognized",
            ));
        }
        let typeflag = header[156];
        let size = parse_tar_octal(&header[124..136])
            .ok_or_else(|| ArchiveError::unsupported("archive.no_valid_archive_was_recognized"))?;
        if typeflag == b'L' {
            let mut data = vec![0u8; size.min(1024 * 1024) as usize];
            reader
                .read_exact(&mut data)
                .map_err(|error| ArchiveError::new(error.to_string()))?;
            let padding = (512 - (size % 512)) % 512;
            skip_reader_bytes(reader, padding)?;
            let name = tar_string(&data);
            let mut next = tar_next_header(reader)?.ok_or_else(|| {
                ArchiveError::unsupported("archive.no_valid_archive_was_recognized")
            })?;
            next.name = name;
            return Ok(Some(next));
        }
        if typeflag == b'x' || typeflag == b'g' || typeflag == b'K' {
            skip_tar_data(reader, size)?;
            continue;
        }
        let mut name = tar_string(&header[0..100]);
        let prefix = tar_string(&header[345..500]);
        if header[257..262] == *b"ustar" && !prefix.is_empty() {
            name = format!("{prefix}/{name}");
        }
        let mode = parse_tar_octal(&header[100..108]).unwrap_or(0o644) as u32;
        let mtime = parse_tar_octal(&header[136..148]).unwrap_or(0) as i64;
        let uname = tar_string(&header[265..297]);
        let gname = tar_string(&header[297..329]);
        return Ok(Some(TarHeader {
            name,
            size,
            mode,
            mtime,
            typeflag,
            uname,
            gname,
        }));
    }
}

fn open_tar_reader(
    path: &str,
    job: Option<&Job>,
) -> AResult<(Box<dyn Read>, TarCompression)> {
    let mut file = open_source(path)?;
    let mut magic = [0u8; 9];
    let count = file
        .read(&mut magic)
        .map_err(|error| ArchiveError::new(error.to_string()))?;
    if file.seek(SeekFrom::Start(0)).is_err() {
        return fail("archive.could_not_read_the_archive_contents");
    }
    let magic = &magic[..count];
    if magic.starts_with(&[0x1f, 0x8b]) {
        return Ok((
            Box::new(flate2::read::GzDecoder::new(file)),
            TarCompression::Gzip,
        ));
    }
    if antares_backends::is_lzop(magic) || antares_backends::is_lrzip(magic) {
        let mut data = Vec::new();
        file.read_to_end(&mut data)
            .map_err(|error| ArchiveError::new(error.to_string()))?;
        let crate_job = job.map(|job| job as &dyn antares_backends::Job);
        if antares_backends::is_lzop(magic) {
            let decoded = antares_backends::decompress_lzop(&data, crate_job)?;
            return Ok((Box::new(Cursor::new(decoded)), TarCompression::Lzop));
        }
        let decoded = antares_backends::decompress_lrzip(&data, crate_job)?;
        return Ok((Box::new(Cursor::new(decoded)), TarCompression::Lrzip));
    }
    Ok((Box::new(file), TarCompression::None))
}

fn list_rust_tar(path: &str, job: Option<&Job>) -> AResult<Listing> {
    let (reader, compression) = open_tar_reader(path, job)?;
    list_stream(path, reader, compression, job)
}
pub(super) fn list_stream(
    path: &str,
    mut reader: impl Read,
    compression: TarCompression,
    job: Option<&Job>,
) -> AResult<Listing> {
    let current_behavior = behavior();
    let mut result = Listing {
        source: path.to_string(),
        type_: compression.type_name().to_string(),
        format_code: sys::ARCHIVE_FORMAT_TAR,
        filter_code: compression.filter_code(),
        backend: BackendKind::RustTar,
        method: compression.method().to_string(),
        ..Default::default()
    };
    let mut saw_header = false;
    while let Some(header) = tar_next_header(&mut reader)? {
        if job.map_or(false, |job| job.is_cancelled()) {
            return cancelled();
        }
        saw_header = true;
        let stored = header.name.clone();
        let path_name = normalize(&stored);
        let mode_type = header.mode & 0o170000;
        let mut directory = header.typeflag == b'5'
            || mode_type == 0o040000
            || (stored.ends_with('/') && mode_type != 0o100000);
        let size = header.size as i64;
        let mut trailing_slash_file = false;
        if stored.ends_with('/') {
            if current_behavior.trailing_slash_directories {
                directory = true;
            } else if directory && size > 0 && mode_type != 0o040000 && header.typeflag != b'5' {
                directory = false;
                trailing_slash_file = true;
            } else if !directory
                && size > 0
                && (mode_type == 0o100000 || header.typeflag == b'0' || header.typeflag == 0)
            {
                trailing_slash_file = true;
            }
        }
        if !path_name.is_empty() {
            let modified = if header.mtime > 0 {
                iso_from_secs(header.mtime)
            } else {
                None
            };
            let mut item = describe(&path_name, &stored, directory, size, modified);
            if let Value::Object(ref mut map) = item {
                map.insert("crc32".to_string(), Value::String(String::new()));
                map.insert(
                    "method".to_string(),
                    Value::String(compression.method().to_string()),
                );
                map.insert(
                    "mode".to_string(),
                    Value::String(mode_string_from_unix(header.mode, directory)),
                );
                map.insert(
                    "owner".to_string(),
                    Value::String(if header.uname.is_empty() {
                        "root".to_string()
                    } else {
                        header.uname.clone()
                    }),
                );
                map.insert(
                    "group".to_string(),
                    Value::String(if header.gname.is_empty() {
                        "root".to_string()
                    } else {
                        header.gname.clone()
                    }),
                );
                if trailing_slash_file {
                    map.insert("trailingSlashFile".to_string(), Value::Bool(true));
                }
            }
            result.entries.push(item);
        }
        skip_tar_data(&mut reader, header.size)?;
    }
    if !saw_header {
        // An empty tar archive is valid (only end-of-archive zero blocks).
        let empty_valid = {
            let mut probe = [0u8; 512];
            let mut file =
                File::open(path).map_err(|error| ArchiveError::new(error.to_string()))?;
            let count = file.read(&mut probe).unwrap_or(0);
            count == 512 && probe.iter().all(|byte| *byte == 0)
        };
        if !empty_valid && !compression.is_compressed() {
            return Err(ArchiveError::unsupported(
                "archive.no_valid_archive_was_recognized",
            ));
        }
    }
    Ok(result)
}

fn extract_rust_tar(
    listing: &Listing,
    items: &[Value],
    destination: &str,
    job: Option<&Job>,
) -> AResult<()> {
    let (reader, _) = open_tar_reader(&listing.source, job)?;
    extract_stream(reader, listing, items, destination, job)
}
pub(super) fn extract_stream(
    mut reader: impl Read,
    listing: &Listing,
    items: &[Value],
    destination: &str,
    job: Option<&Job>,
) -> AResult<()> {
    let listed = listing.index();
    let mut selection = Selection::new(items);
    let single_file = items.len() == 1 && !item_is_dir(&items[0]);
    while let Some(header) = tar_next_header(&mut reader)? {
        if job.map_or(false, |job| job.is_cancelled()) {
            return cancelled();
        }
        let stored = header.name.clone();
        let path = normalize(&stored);
        if !selection.mark(&path) {
            skip_tar_data(&mut reader, header.size)?;
            continue;
        }
        if let Some(job) = job {
            job.set_label(&path);
        }
        let output = target_path(destination, &path)?;
        let listed_entry = listed.get(path.as_str()).copied();
        let trailing_file =
            listed_entry.map_or(false, |value| bool_field(value, "trailingSlashFile"));
        let listed_directory = listed_entry.map(item_is_dir).unwrap_or(false);
        let directory = if trailing_file {
            false
        } else {
            listed_directory || header.typeflag == b'5' || header.mode & 0o170000 == 0o040000
        };
        if directory {
            if fs::create_dir_all(&output).is_err() {
                return fail("archive.could_not_create_the_destination_folder");
            }
            skip_tar_data(&mut reader, header.size)?;
        } else if trailing_file
            || header.typeflag == b'0'
            || header.typeflag == 0
            || header.typeflag == b'7'
        {
            write_file(&output, |target| {
                let mut writer = JobWriter { inner: target, job };
                let mut remaining = header.size;
                let mut buffer = [0u8; 64 * 1024];
                while remaining > 0 {
                    if job.map_or(false, |job| job.is_cancelled()) {
                        return cancelled();
                    }
                    let want = remaining.min(buffer.len() as u64) as usize;
                    let count = reader.read(&mut buffer[..want]).map_err(archive_io_error)?;
                    if count == 0 {
                        return fail("archive.could_not_read_the_archive_contents");
                    }
                    writer
                        .write_all(&buffer[..count])
                        .map_err(archive_io_error)?;
                    remaining -= count as u64;
                }
                Ok(())
            })?;
            let padding = (512 - (header.size % 512)) % 512;
            skip_reader_bytes(&mut reader, padding)?;
        } else {
            skip_tar_data(&mut reader, header.size)?;
            if single_file {
                return fail("archive.this_archive_item_is_not_a_regular_file");
            }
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

fn write_tar_header<W: Write + ?Sized>(
    writer: &mut W,
    name: &str,
    size: u64,
    mode: u32,
    mtime: i64,
    typeflag: u8,
) -> AResult<()> {
    let mut name_text = name.to_string();
    let mut prefix_text = String::new();
    if name_text.as_bytes().len() > 100 {
        if let Some(slash) = name_text.rfind('/') {
            let (prefix, rest) = name_text.split_at(slash);
            let rest = &rest[1..];
            if prefix.as_bytes().len() <= 155 && rest.as_bytes().len() <= 100 && !rest.is_empty() {
                prefix_text = prefix.to_string();
                name_text = rest.to_string();
            } else {
                return fail("archive.the_archive_item_has_an_invalid_path");
            }
        } else {
            return fail("archive.the_archive_item_has_an_invalid_path");
        }
    }
    if name_text.as_bytes().contains(&0) {
        return fail("archive.the_archive_item_has_an_invalid_path");
    }
    let mut header = [0u8; 512];
    let name_bytes = name_text.as_bytes();
    header[..name_bytes.len()].copy_from_slice(name_bytes);
    let mode_text = format!("{:07o}\0", mode & 0o7777);
    header[100..108].copy_from_slice(mode_text.as_bytes());
    header[108..116].copy_from_slice(b"0000000\0");
    header[116..124].copy_from_slice(b"0000000\0");
    let size_text = format!("{:011o}\0", size);
    header[124..136].copy_from_slice(size_text.as_bytes());
    let mtime_text = format!("{:011o}\0", mtime.max(0));
    header[136..148].copy_from_slice(mtime_text.as_bytes());
    header[148..156].fill(b' ');
    header[156] = typeflag;
    header[257..263].copy_from_slice(b"ustar\0");
    header[263..265].copy_from_slice(b"00");
    header[265..273].copy_from_slice(b"root\0\0\0\0");
    header[297..305].copy_from_slice(b"root\0\0\0\0");
    if !prefix_text.is_empty() {
        let prefix_bytes = prefix_text.as_bytes();
        header[345..345 + prefix_bytes.len()].copy_from_slice(prefix_bytes);
    }
    let sum: u64 = header.iter().map(|byte| *byte as u64).sum();
    let checksum_text = format!("{:06o}\0 ", sum);
    header[148..156].copy_from_slice(checksum_text.as_bytes());
    writer
        .write_all(&header)
        .map_err(|error| ArchiveError::new(error.to_string()))?;
    Ok(())
}

pub(super) fn write_tar_contents<W: Write + ?Sized>(
    writer: &mut W,
    entries: &[Value],
    job: Option<&Job>,
) -> AResult<()> {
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
        let mtime = entry_mtime_seconds(entry);
        if directory {
            write_tar_header(writer, &full_path, 0, 0o755, mtime, b'5')?;
        } else {
            let source = str_field(entry, "source");
            let mut input =
                File::open(&source).map_err(|error| ArchiveError::new(error.to_string()))?;
            let size = input.metadata().map(|metadata| metadata.len()).unwrap_or(0);
            write_tar_header(writer, &full_path, size, 0o644, mtime, b'0')?;
            let mut buffer = [0u8; 64 * 1024];
            let mut total = 0u64;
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
                writer
                    .write_all(&buffer[..count])
                    .map_err(|error| ArchiveError::new(error.to_string()))?;
                total += count as u64;
                if let Some(job) = job {
                    job.add_done(count as i64);
                }
            }
            if total != size {
                return fail("archive.could_not_read_the_file_to_add");
            }
            let padding = (512 - (size % 512)) % 512;
            if padding > 0 {
                let zeros = [0u8; 512];
                writer
                    .write_all(&zeros[..padding as usize])
                    .map_err(|error| ArchiveError::new(error.to_string()))?;
            }
        }
    }
    if job.is_some_and(Job::is_cancelled) {
        return cancelled();
    }
    let zeros = [0u8; 1024];
    writer
        .write_all(&zeros)
        .map_err(|error| ArchiveError::new(error.to_string()))?;
    Ok(())
}

fn create_rust_tar(
    path: &str,
    gzip: bool,
    entries: &[Value],
    level: Option<i32>,
    job: Option<&Job>,
) -> AResult<()> {
    let file = File::create(path).map_err(|error| ArchiveError::new(error.to_string()))?;
    if gzip {
        let compression = flate2::Compression::new(level.unwrap_or(6).clamp(0, 9) as u32);
        let mut encoder = flate2::write::GzEncoder::new(file, compression);
        write_tar_contents(&mut encoder, entries, job)?;
        if job.is_some_and(Job::is_cancelled) {
            return cancelled();
        }
        encoder
            .finish()
            .map_err(|error| ArchiveError::new(error.to_string()))?;
    } else {
        let mut writer = std::io::BufWriter::new(file);
        write_tar_contents(&mut writer, entries, job)?;
        if job.is_some_and(Job::is_cancelled) {
            return cancelled();
        }
        writer
            .flush()
            .map_err(|error| ArchiveError::new(error.to_string()))?;
    }
    Ok(())
}

pub(super) struct Tar;
impl Backend for Tar {
    fn list(&self, path: &str, _: &str, job: Option<&Job>) -> AResult<Listing> {
        list_rust_tar(path, job)
    }
    fn create(&self, c: &Create<'_>) -> Option<AResult<()>> {
        (!c.encrypted() && matches!(c.format, "tar" | "tar.gz")).then(|| {
            create_rust_tar(
                c.output,
                c.format == "tar.gz",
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
        _: &str,
        job: Option<&Job>,
    ) -> AResult<()> {
        extract_rust_tar(listing, items, destination, job)
    }
}
