use super::*;
use rar_rs::{
    ArchiveReader as RarReader, ArchiveWriter, CompressionLevel, EntryWriteOptions, RarError,
    ReadOptions, WriteEntry, WriterOptions,
};

pub(super) struct Rar;

fn error(err: RarError) -> ArchiveError {
    match err {
        RarError::Encrypted(_) | RarError::WrongPassword => ArchiveError::password(),
        RarError::Cancelled => ArchiveError::cancelled(),
        RarError::Unsupported(_) => {
            ArchiveError::unsupported("archive.could_not_read_the_archive_contents")
        }
        _ => ArchiveError::new(err.to_string()),
    }
}

fn open(path: &str, password: &str) -> AResult<RarReader> {
    RarReader::open_with_password(path, password).map_err(error)
}

fn write_archive(c: &Create<'_>) -> AResult<()> {
    let options = WriterOptions::new()
        .thread_count(threads().into())
        .password(c.password)
        .encrypt_headers(c.hidden);
    let mut writer = ArchiveWriter::create_with(c.output, options).map_err(error)?;
    let level = match c.level.unwrap_or(5) {
        0 => CompressionLevel::STORE,
        1..=2 => CompressionLevel::FASTEST,
        3..=4 => CompressionLevel::FAST,
        5..=6 => CompressionLevel::NORMAL,
        7..=8 => CompressionLevel::GOOD,
        _ => CompressionLevel::BEST,
    };
    let entries: Vec<_> = c
        .entries
        .iter()
        .map(|item| {
            let source = Path::new(item["source"].as_str().unwrap_or_default());
            let name = item["fullPath"].as_str().unwrap_or_default();
            if item_is_dir(item) {
                WriteEntry::directory_as(source, name)
            } else {
                WriteEntry::path_as_with(
                    source,
                    name,
                    EntryWriteOptions::new().compression_level(level),
                )
            }
        })
        .collect();
    writer.add_batch(&entries).map_err(error)?;
    writer.finish().map_err(error)?;
    Ok(())
}

impl Backend for Rar {
    fn accepts(&self, header: &[u8], multipart: bool) -> bool {
        // Native RAR volumes are discovered by rar-rs; raw .001 slices need a stream backend.
        !multipart && (header.starts_with(b"Rar!\x1a\x07") || header.starts_with(b"RE~^"))
    }

    fn create(&self, c: &Create<'_>) -> Option<AResult<()>> {
        (c.format == "rar").then(|| write_archive(c))
    }

    fn list(&self, path: &str, password: &str, job: Option<&Job>) -> AResult<Listing> {
        let reader = open(path, password)?;
        let mut listing = Listing {
            type_: "rar".into(),
            source: path.into(),
            multipart: reader.is_volume_set(),
            encrypted_headers: reader.headers_encrypted(),
            ..Listing::default()
        };
        for entry in reader.entries() {
            if job.is_some_and(Job::is_cancelled) {
                return cancelled();
            }
            let path = normalize(entry.name());
            if path.is_empty() {
                continue;
            }
            let mut item = describe(
                &path,
                entry.name(),
                entry.is_dir(),
                entry.unpacked_size() as i64,
                entry.modified_time().map(iso_from_system_time),
            );
            item["packedSize"] = json!(entry.packed_size());
            item["encrypted"] = json!(entry.is_encrypted());
            item["method"] = json!(entry.method_name());
            item["owner"] = json!(entry.owner().unwrap_or_default());
            item["group"] = json!(entry.group().unwrap_or_default());
            if let Some(crc) = entry.crc32() {
                item["crc32"] = json!(format!("{crc:08x}"));
            }
            if !entry.is_dir() && (listing.method.is_empty() || entry.method() != 0) {
                listing.method = entry.method_name().into();
            }
            listing.entries.push(item);
        }
        Ok(listing)
    }

    fn verify_encrypted(&self, listing: &Listing, _: &Value, password: &str) -> AResult<()> {
        // A successful header decode already verified the password for hidden names.
        if listing.encrypted_headers {
            return Ok(());
        }
        let mut reader = open(&listing.source, password)?;
        let id = reader
            .entries()
            .find(|e| e.is_encrypted() && !e.is_dir() && !e.is_redirect())
            .map(|e| e.id());
        if let Some(id) = id {
            reader
                .copy_entry_to(id, &mut std::io::sink())
                .map_err(error)?;
        }
        Ok(())
    }

    fn extract(
        &self,
        listing: &Listing,
        items: &[Value],
        destination: &str,
        password: &str,
        job: Option<&Job>,
    ) -> AResult<()> {
        let mut reader = open(&listing.source, password)?;
        let mut selection = Selection::new(items);
        let mut files = Vec::new();
        for entry in reader.entries() {
            if job.is_some_and(Job::is_cancelled) {
                return cancelled();
            }
            let path = normalize(entry.name());
            if !selection.mark(&path) {
                continue;
            }
            let output = target_path(destination, &path)?;
            if entry.is_redirect() {
                return fail("archive.this_archive_item_is_not_a_regular_file");
            }
            if entry.is_dir() {
                fs::create_dir_all(output).map_err(archive_io_error)?;
            } else {
                files.push((entry.id(), path, output));
            }
        }
        if !selection.complete() {
            return fail("archive.the_selected_archive_item_could_not_be_found");
        }
        for (id, path, output) in files {
            if job.is_some_and(Job::is_cancelled) {
                return cancelled();
            }
            if let Some(job) = job {
                job.set_label(&path);
            }
            write_file(&output, |inner| {
                let options = ReadOptions::new().thread_count(threads().into());
                let result = reader.copy_entry_to_with(id, &mut JobWriter { inner, job }, options);
                if job.is_some_and(Job::is_cancelled) {
                    return cancelled();
                }
                result.map_err(error)?;
                Ok(())
            })?;
        }
        Ok(())
    }
}
