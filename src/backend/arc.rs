//! ARC family adapter. All format handling and codecs are provided by arcmax.
use super::*;
use arcmax::{AnyArchiveReader, ArcError, ArchiveFormat, FreeArcOptions, FreeArcWriter};

pub(super) struct ArcMax;
type Reader = AnyArchiveReader<Box<ArchiveReader>>;

fn error(err: ArcError) -> ArchiveError {
    match err {
        ArcError::PasswordRequired | ArcError::CryptoVerificationFailed => ArchiveError::password(),
        ArcError::Archive(ref message) if is_password_error(message) => ArchiveError::password(),
        ArcError::Cancelled => ArchiveError::cancelled(),
        ArcError::Io(e) => archive_io_error(e),
        ArcError::UnsupportedCodec(_) | ArcError::InvalidArchive(_) => {
            ArchiveError::unsupported("archive.could_not_read_the_archive_contents")
        }
        _ => ArchiveError::new(err.to_string()),
    }
}

fn open(path: &str, password: &str) -> AResult<Reader> {
    AnyArchiveReader::open(
        open_source(path)?,
        (!password.is_empty()).then(|| password.to_owned()),
    )
    .map_err(error)
}

fn create(c: &Create<'_>) -> AResult<()> {
    if c.job.is_some_and(Job::is_cancelled) {
        return cancelled();
    }
    let level = c.level.unwrap_or(5);
    let options = FreeArcOptions {
        compression: if level == 0 { "storing" } else { "lzma" }.into(),
        compression_level: level,
        encryption: (!c.password.is_empty()).then(|| "aes-256".into()),
        password: (!c.password.is_empty()).then(|| c.password.into()),
    };
    let file = File::create(c.output).map_err(archive_io_error)?;
    let mut writer = FreeArcWriter::new(file, options).map_err(error)?;
    for entry in c.entries {
        if c.job.is_some_and(Job::is_cancelled) {
            return cancelled();
        }
        let full_path = str_field(entry, "fullPath");
        if let Some(job) = c.job {
            job.set_label(&full_path);
        }
        writer
            .add_path(Path::new(&str_field(entry, "source")), &full_path)
            .map_err(error)?;
        if !item_is_dir(entry) {
            if let Some(job) = c.job {
                job.add_done(i64_field(entry, "size").max(0));
            }
        }
    }
    if c.job.is_some_and(Job::is_cancelled) {
        return cancelled();
    }
    writer.finish().map_err(error)?;
    Ok(())
}

impl Backend for ArcMax {
    fn accepts(&self, header: &[u8], _: bool) -> bool {
        header.starts_with(b"ArC\x01")
            || header.starts_with(b"ARCMAX\x01\x00")
            || header.first() == Some(&0x1a)
    }

    fn create(&self, c: &Create<'_>) -> Option<AResult<()>> {
        (c.format == "arc" && !c.hidden).then(|| create(c))
    }

    fn list(&self, path: &str, password: &str, job: Option<&Job>) -> AResult<Listing> {
        let reader = open(path, password)?;
        let info = reader.info();
        let mut listing = Listing {
            source: path.into(),
            type_: match info.format {
                ArchiveFormat::FreeArc => "freearc",
                ArchiveFormat::ArcMax => "arcmax",
                ArchiveFormat::SeaArc => "sea-arc",
            }
            .into(),
            ..Default::default()
        };
        for (i, e) in reader.entries().into_iter().enumerate() {
            if job.is_some_and(Job::is_cancelled) {
                return cancelled();
            }
            let name = normalize(&e.path);
            if name.is_empty() {
                continue;
            }
            let modified = match &reader {
                AnyArchiveReader::FreeArc(r) => iso_from_secs(r.directory.files[i].time.into()),
                AnyArchiveReader::ArcMax(r) => iso_from_secs(r.entries()[i].mtime_secs),
                AnyArchiveReader::SeaArc(r) => {
                    rust_zip::dos_datetime_string(r.entries()[i].dos_date, r.entries()[i].dos_time)
                }
            };
            let mut item = describe(&name, &e.path, e.is_dir, e.original_size as i64, modified);
            item["method"] = json!(e.method);
            item["encrypted"] = json!(info.encrypted && !e.is_dir && e.original_size > 0);
            match &reader {
                AnyArchiveReader::FreeArc(r) if !e.is_dir => {
                    item["crc32"] = json!(format!("{:08x}", r.directory.files[i].crc))
                }
                AnyArchiveReader::SeaArc(r) => {
                    item["packedSize"] = json!(r.entries()[i].compressed_size)
                }
                _ => (),
            }
            listing.entries.push(item);
        }
        Ok(listing)
    }

    fn verify_encrypted(&self, listing: &Listing, entry: &Value, password: &str) -> AResult<()> {
        open(&listing.source, password)?
            .extract_entry(&str_field(entry, "storedPath"))
            .map_err(error)?;
        Ok(())
    }

    fn extract(
        &self,
        listing: &Listing,
        items: &[Value],
        dest: &str,
        password: &str,
        job: Option<&Job>,
    ) -> AResult<()> {
        let mut reader = open(&listing.source, password)?;
        let mut selection = Selection::new(items);
        let mut selected = Vec::new();
        for item in &listing.entries {
            if job.is_some_and(Job::is_cancelled) {
                return cancelled();
            }
            let name = str_field(item, "fullPath");
            if !selection.mark(&name) {
                continue;
            }
            let output = target_path(dest, &name)?;
            if item_is_dir(item) {
                fs::create_dir_all(output).map_err(archive_io_error)?;
            } else {
                selected.push(item);
            }
        }
        if !selection.complete() {
            return fail("archive.the_selected_archive_item_could_not_be_found");
        }
        let save = |name: &str, data: &[u8]| -> AResult<()> {
            if let Some(job) = job {
                if job.is_cancelled() {
                    return cancelled();
                }
                job.set_label(name);
            }
            write_file(&target_path(dest, name)?, |inner| {
                JobWriter { inner, job }
                    .write_all(data)
                    .map_err(archive_io_error)
            })
        };
        // Use the batch callback for a full extraction so solid blocks are decoded once.
        if selected.len() > 1
            && selected.len() == listing.entries.iter().filter(|v| !item_is_dir(v)).count()
        {
            reader
                .extract_all(|progress, is_dir, data| {
                    if is_dir {
                        return Ok(());
                    }
                    save(&normalize(&progress.path), &data).map_err(|e| {
                        if e.cancelled {
                            ArcError::Cancelled
                        } else {
                            ArcError::Archive(e.message)
                        }
                    })
                })
                .map_err(error)?;
        } else {
            for entry in selected {
                if job.is_some_and(Job::is_cancelled) {
                    return cancelled();
                }
                let data = reader
                    .extract_entry(&str_field(entry, "storedPath"))
                    .map_err(error)?;
                save(&str_field(entry, "fullPath"), &data)?;
            }
        }
        Ok(())
    }
}
