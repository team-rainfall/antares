//! Streaming gzip filter and pigzpp's multi-member ZIP API.
use super::*;

pub(super) struct Pigzpp;

// ZipReader/ZipWriter buffer one entire member, unlike the TAR pipeline.
const MEMBER_LIMIT: u64 = 128 * 1024 * 1024;

#[repr(C)]
struct ZipInput {
    name: *const c_char,
    source: *const c_char,
}

struct Reader(*mut c_void);
impl Drop for Reader {
    fn drop(&mut self) {
        unsafe { antares_zip_close(self.0) }
    }
}

unsafe extern "C" {
    fn antares_pigzpp(
        input: isize,
        output: isize,
        level: c_int,
        threads: c_int,
        ignore_crc: c_int,
    ) -> c_int;
    fn antares_zip_write(
        path: *const c_char,
        entries: *const ZipInput,
        count: usize,
        level: c_int,
        threads: c_int,
    ) -> c_int;
    fn antares_zip_open(path: *const c_char, count: usize) -> *mut c_void;
    fn antares_zip_close(reader: *mut c_void);
    fn antares_zip_read(
        reader: *mut c_void,
        index: usize,
        output: isize,
        limit: u64,
        ignore_crc: c_int,
    ) -> c_int;
}

fn string(s: &str) -> AResult<CString> {
    CString::new(s).map_err(|_| ArchiveError::new("archive.could_not_read_the_archive_contents"))
}

fn zip_create(c: &Create<'_>) -> AResult<()> {
    if c.job.is_some_and(Job::is_cancelled) {
        return cancelled();
    }
    let path = string(c.output)?;
    let mut strings = Vec::new();
    for item in c.entries {
        let name = string(&str_field(item, "fullPath"))?;
        let source = if item_is_dir(item) {
            None
        } else {
            let source = str_field(item, "source");
            if fs::metadata(&source).map_err(archive_io_error)?.len() > MEMBER_LIMIT {
                return Err(ArchiveError::unsupported(
                    "main.could_not_write_the_archive",
                ));
            }
            Some(string(&source)?)
        };
        strings.push((name, source));
    }
    let entries: Vec<_> = strings
        .iter()
        .map(|(name, source)| ZipInput {
            name: name.as_ptr(),
            source: source.as_ref().map_or(std::ptr::null(), |s| s.as_ptr()),
        })
        .collect();
    // All CString storage is owned here until the synchronous writer finishes.
    if unsafe {
        antares_zip_write(
            path.as_ptr(),
            entries.as_ptr(),
            entries.len(),
            c.level.unwrap_or(6),
            threads() as i32,
        )
    } != 0
    {
        return fail("main.could_not_write_the_archive");
    }
    if c.job.is_some_and(Job::is_cancelled) {
        return cancelled();
    }
    if let Some(job) = c.job {
        job.set_percent(100);
    }
    Ok(())
}

fn zip_extract(
    listing: &Listing,
    items: &[Value],
    destination: &str,
    job: Option<&Job>,
) -> AResult<()> {
    let path = string(&listing.source)?;
    let reader = Reader(unsafe { antares_zip_open(path.as_ptr(), listing.entries.len()) });
    if reader.0.is_null() {
        return fail("archive.could_not_read_the_archive_contents");
    }
    let ignore_crc = c_int::from(behavior().allow_crc_errors);
    let mut selection = Selection::new(items);
    for (index, item) in listing.entries.iter().enumerate() {
        if job.is_some_and(Job::is_cancelled) {
            return cancelled();
        }
        let name = str_field(item, "fullPath");
        if !selection.mark(&name) {
            continue;
        }
        let output = target_path(destination, &name)?;
        if item_is_dir(item) {
            fs::create_dir_all(output).map_err(archive_io_error)?;
            continue;
        }
        if let Some(job) = job {
            job.set_label(&name);
        }
        write_file(&output, |file| {
            // Rust selects and opens the destination; C++ never handles archive paths on disk.
            let status =
                unsafe { antares_zip_read(reader.0, index, raw(file), MEMBER_LIMIT, ignore_crc) };
            if status == -2 {
                return fail("archive.crc_error");
            }
            if status == -3 {
                return fail("archive.truncated_data");
            }
            if status != 0 {
                return fail("archive.could_not_read_the_archive_contents");
            }
            if let Some(job) = job {
                if job.is_cancelled() {
                    return cancelled();
                }
                job.add_done(item["size"].as_i64().unwrap_or_default());
            }
            Ok(())
        })?;
    }
    if !selection.complete() {
        return fail("archive.the_selected_archive_item_could_not_be_found");
    }
    Ok(())
}

#[cfg(unix)]
fn raw(file: &impl std::os::fd::AsRawFd) -> isize {
    file.as_raw_fd() as isize
}
#[cfg(windows)]
fn raw(file: &impl std::os::windows::io::AsRawHandle) -> isize {
    file.as_raw_handle() as isize
}

fn decode<T>(
    path: &str,
    job: Option<&Job>,
    consume: impl FnOnce(&mut dyn Read) -> AResult<T>,
) -> AResult<T> {
    let file = File::open(path).map_err(archive_io_error)?;
    let (mut reader, writer) = std::io::pipe().map_err(archive_io_error)?;
    let ignore_crc = c_int::from(behavior().allow_crc_errors);
    std::thread::scope(|scope| {
        // SAFETY: both owned descriptors remain open until the synchronous call returns.
        let decoder = scope.spawn(move || unsafe {
            antares_pigzpp(raw(&file), raw(&writer), -1, 1, ignore_crc)
        });
        let result = consume(&mut reader).and_then(|value| {
            // Read past TAR's end marker so pigzpp can validate the gzip trailer.
            let mut buffer = [0; 65536];
            while reader.read(&mut buffer).map_err(archive_io_error)? != 0 {
                if job.is_some_and(Job::is_cancelled) {
                    return cancelled();
                }
            }
            Ok(value)
        });
        drop(reader);
        let status = decoder.join();
        let value = result?;
        if !matches!(status, Ok(0)) {
            return fail("archive.could_not_read_the_archive_contents");
        }
        Ok(value)
    })
}

impl Backend for Pigzpp {
    fn accepts(&self, header: &[u8], multipart: bool) -> bool {
        !multipart
            && (header.starts_with(&[0x1f, 0x8b])
                || header.starts_with(b"PK\x03\x04")
                || header.starts_with(b"PK\x05\x06"))
    }
    fn list(&self, path: &str, _: &str, job: Option<&Job>) -> AResult<Listing> {
        let mut magic = [0; 2];
        File::open(path)
            .and_then(|mut f| f.read_exact(&mut magic))
            .map_err(archive_io_error)?;
        if &magic == b"PK" {
            return rust_zip::pigzpp_listing(path, job, MEMBER_LIMIT);
        }
        decode(path, job, |reader| {
            tar::list_stream(path, reader, tar::TarCompression::Gzip, job)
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
        if listing.type_ == "zip" {
            return zip_extract(listing, items, destination, job);
        }
        decode(&listing.source, job, |reader| {
            tar::extract_stream(reader, listing, items, destination, job)
        })
    }
    fn create(&self, c: &Create<'_>) -> Option<AResult<()>> {
        if !c.encrypted() && c.format == "zip" {
            return Some(zip_create(c));
        }
        (!c.encrypted() && c.format == "tar.gz").then(|| {
            let output = File::create(c.output).map_err(archive_io_error)?;
            let (reader, mut writer) = std::io::pipe().map_err(archive_io_error)?;
            let level = c.level.unwrap_or(6);
            std::thread::scope(|scope| {
                // SAFETY: Rust owns both handles for the lifetime of the encoder.
                let encoder = scope.spawn(move || unsafe {
                    antares_pigzpp(raw(&reader), raw(&output), level, threads() as i32, 0)
                });
                let result = tar::write_tar_contents(&mut writer, c.entries, c.job);
                drop(writer);
                let status = encoder.join();
                result?;
                if !matches!(status, Ok(0)) {
                    return fail("main.could_not_write_the_archive");
                }
                if let Some(job) = c.job {
                    job.set_percent(100);
                }
                Ok(())
            })
        })
    }
}
