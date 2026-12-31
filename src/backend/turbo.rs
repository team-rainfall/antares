use super::*;
use sevenz_turbo::{ArchiveReader as SevenReader, EncoderMethod, Password};

pub(super) struct Turbo;

fn open(path: &str) -> AResult<SevenReader<Box<ArchiveReader>>> {
    SevenReader::new(open_source(path)?, Password::empty())
        .map_err(|_| ArchiveError::unsupported("archive.could_not_read_the_archive_contents"))
}

impl Backend for Turbo {
    fn accepts(&self, header: &[u8], _: bool) -> bool {
        header.starts_with(b"7z\xbc\xaf\x27\x1c") && !behavior().allow_crc_errors
    }

    fn list(&self, path: &str, _: &str, job: Option<&Job>) -> AResult<Listing> {
        let reader = open(path)?;
        let archive = reader.archive();
        let mut methods = Vec::new();
        for block in &archive.blocks {
            let mut names = Vec::new();
            for coder in &block.coders {
                let id = coder.encoder_method_id();
                let Some(method) = EncoderMethod::by_id(id) else {
                    return Err(ArchiveError::unsupported(
                        "archive.could_not_read_the_archive_contents",
                    ));
                };
                // Leave encrypted archives and codecs not compiled in to the next driver.
                if matches!(
                    id,
                    EncoderMethod::ID_AES256_SHA256
                        | EncoderMethod::ID_ZSTD
                        | EncoderMethod::ID_BROTLI
                        | EncoderMethod::ID_LZ4
                        | EncoderMethod::ID_LZS
                        | EncoderMethod::ID_LIZARD
                        | EncoderMethod::ID_DEFLATE64
                ) {
                    return Err(ArchiveError::unsupported(
                        "archive.could_not_read_the_archive_contents",
                    ));
                }
                names.push(method.name());
            }
            methods.push(names.join(" "));
        }
        let mut listing = Listing {
            source: path.into(),
            type_: "7z".into(),
            format_code: sys::ARCHIVE_FORMAT_7ZIP,
            ..Listing::default()
        };
        for (index, file) in archive.files.iter().enumerate() {
            if job.is_some_and(Job::is_cancelled) {
                return cancelled();
            }
            let name = normalize(file.name());
            if name.is_empty() || file.is_anti_item() {
                continue;
            }
            let modified = file
                .has_last_modified_date
                .then(|| {
                    iso_from_secs(
                        (u64::from(file.last_modified_date) / 10_000_000) as i64 - 11644473600,
                    )
                })
                .flatten();
            let mut item = describe(
                &name,
                file.name(),
                file.is_directory(),
                file.size as i64,
                modified,
            );
            if file.has_crc {
                item["crc32"] = json!(format!("{:08x}", file.crc));
            }
            if file.compressed_size > 0 {
                item["packedSize"] = json!(file.compressed_size);
            }
            if let Some(method) =
                archive.stream_map.file_block_index[index].and_then(|i| methods.get(i))
            {
                item["method"] = json!(method);
            }
            listing.entries.push(item);
        }
        Ok(listing)
    }

    fn extract(
        &self,
        listing: &Listing,
        items: &[Value],
        destination: &str,
        _: &str,
        job: Option<&Job>,
    ) -> AResult<()> {
        let mut reader = open(&listing.source)?;
        reader.set_threads(threads() as u32);
        let mut selection = Selection::new(items);
        let mut result = Ok(());
        let single = items.len() == 1 && !item_is_dir(&items[0]);
        let decoded = reader.for_each_entries(|entry, input| {
            if job.is_some_and(Job::is_cancelled) {
                result = cancelled();
                return Ok(false);
            }
            let path = normalize(entry.name());
            if entry.is_anti_item() || !selection.mark(&path) {
                return Ok(true);
            }
            result = (|| {
                let output = target_path(destination, &path)?;
                if let Some(job) = job {
                    job.set_label(&path);
                }
                if entry.is_symlink() {
                    return fail("archive.this_archive_item_is_not_a_regular_file");
                }
                if entry.is_directory() {
                    return fs::create_dir_all(output).map_err(archive_io_error);
                }
                write_file(&output, |inner| {
                    let n = std::io::copy(input, &mut JobWriter { inner, job })
                        .map_err(archive_io_error)?;
                    if n != entry.size() {
                        return fail("archive.could_not_read_the_archive_contents");
                    }
                    Ok(())
                })
            })();
            Ok(result.is_ok() && !single)
        });
        result?;
        decoded.map_err(|e| ArchiveError::new(e.to_string()))?;
        if !selection.complete() {
            return fail("archive.the_selected_archive_item_could_not_be_found");
        }
        Ok(())
    }
}
