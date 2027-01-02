//! KiriKiri XP3 archives. Parsing, streaming decompression and writing are
//! provided by the `xp3` crate (storycraft/xp3-tool / xp3-rs).
use super::*;
use std::time::{SystemTime, UNIX_EPOCH};
use tokio::io::{AsyncReadExt, AsyncWriteExt, BufReader, BufWriter};
use ::xp3::header::XP3Version;
use ::xp3::read::error::XP3OpenError;
use ::xp3::read::XP3Archive;
use ::xp3::write::XP3Writer;

pub(super) struct Xp3;

type Xp3Reader = XP3Archive<BufReader<tokio::fs::File>>;

fn runtime() -> AResult<tokio::runtime::Runtime> {
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .map_err(|error| ArchiveError::new(error.to_string()))
}

fn open_error(error: XP3OpenError) -> ArchiveError {
    match error {
        XP3OpenError::InvalidHeader | XP3OpenError::InvalidSection(_) => {
            ArchiveError::unsupported("archive.could_not_read_the_archive_contents")
        }
        XP3OpenError::Io(error) => archive_io_error(error),
    }
}

async fn open_archive(path: &str) -> AResult<Xp3Reader> {
    let file = tokio::fs::File::open(path)
        .await
        .map_err(archive_io_error)?;
    XP3Archive::open(BufReader::new(file))
        .await
        .map_err(open_error)
}

fn xp3_time(value: Option<u64>) -> Option<String> {
    const EPOCH_DIFF: u64 = 11_644_473_600;
    const TICKS: u64 = 10_000_000;
    let value = value?;
    if value == 0 {
        return None;
    }
    if value >= EPOCH_DIFF * TICKS {
        let seconds = (value / TICKS) as i64 - EPOCH_DIFF as i64;
        return iso_from_secs(seconds);
    }
    // Some xp3-tool versions wrote millisecond values instead of FILETIME.
    if value >= 10_000_000_000 {
        return iso_from_secs((value / 1000) as i64);
    }
    iso_from_secs(value as i64)
}

fn filetime(time: SystemTime) -> Option<u64> {
    const EPOCH_DIFF: u64 = 11_644_473_600;
    let duration = time.duration_since(UNIX_EPOCH).ok()?;
    Some(
        duration
            .as_secs()
            .saturating_add(EPOCH_DIFF)
            .saturating_mul(10_000_000)
            .saturating_add(u64::from(duration.subsec_nanos() / 100)),
    )
}

fn adler32(data: &[u8], value: u32) -> u32 {
    const MOD_ADLER: u32 = 65_521;
    let mut a = value & 0xffff;
    let mut b = (value >> 16) & 0xffff;
    for chunk in data.chunks(5552) {
        for byte in chunk {
            a += u32::from(*byte);
            b += a;
        }
        a %= MOD_ADLER;
        b %= MOD_ADLER;
    }
    (b << 16) | a
}

fn write_archive(c: &Create<'_>) -> AResult<()> {
    let runtime = runtime()?;
    runtime.block_on(async {
        let file = tokio::fs::File::create(c.output)
            .await
            .map_err(archive_io_error)?;
        let mut writer = XP3Writer::new(
            XP3Version::Current { minor: 1 },
            BufWriter::new(file),
        )
        .await
        .map_err(archive_io_error)?;
        let level = c.level.unwrap_or(5).clamp(0, 9);
        let compression = (level > 0).then_some(level as u8);
        for entry in c.entries {
            if c.job.is_some_and(Job::is_cancelled) {
                return cancelled();
            }
            if item_is_dir(entry) {
                continue;
            }
            let full_path = normalize(&str_field(entry, "fullPath"));
            if full_path.is_empty() {
                continue;
            }
            if let Some(job) = c.job {
                job.set_label(&full_path);
            }
            let source = str_field(entry, "source");
            // XP3 archives conventionally use backslashes, independent of host OS.
            let stored_name = full_path.replace('/', "\\");
            let mut output = writer
                .file(stored_name, false, compression)
                .await
                .map_err(archive_io_error)?;
            if let Ok(metadata) = fs::metadata(&source) {
                if let Some(timestamp) = metadata.modified().ok().and_then(filetime) {
                    output.timestamp(Some(timestamp));
                }
            }
            let mut input = tokio::fs::File::open(&source)
                .await
                .map_err(archive_io_error)?;
            let mut buffer = [0u8; 64 * 1024];
            loop {
                if c.job.is_some_and(Job::is_cancelled) {
                    return cancelled();
                }
                let count = input
                    .read(&mut buffer)
                    .await
                    .map_err(archive_io_error)?;
                if count == 0 {
                    break;
                }
                output
                    .write_all(&buffer[..count])
                    .await
                    .map_err(archive_io_error)?;
                if let Some(job) = c.job {
                    job.add_done(count as i64);
                }
            }
            output.finish().await.map_err(archive_io_error)?;
        }
        if c.job.is_some_and(Job::is_cancelled) {
            return cancelled();
        }
        let mut output = writer
            .finish(compression)
            .await
            .map_err(archive_io_error)?;
        output.flush().await.map_err(archive_io_error)?;
        Ok(())
    })
}

async fn extract_entry(
    archive: &mut Xp3Reader,
    index: usize,
    output: &str,
    expected_size: u64,
    expected_checksum: u32,
    job: Option<&Job>,
) -> AResult<()> {
    let target = Path::new(output);
    if let Some(parent) = target.parent() {
        if !parent.as_os_str().is_empty() {
            fs::create_dir_all(parent).map_err(archive_io_error)?;
        }
    }
    let temp = format!("{output}.antares-tmp-{}", unique_token());
    let mut file = match archive.by_index(index).await {
        Some(Ok(file)) => file,
        Some(Err(error)) => return Err(archive_io_error(error)),
        None => return fail("archive.the_selected_archive_item_could_not_be_found"),
    };
    let result: AResult<()> = async {
        let mut out = File::create(&temp).map_err(archive_io_error)?;
        let mut buffer = [0u8; 64 * 1024];
        let mut written = 0u64;
        let mut checksum = 1u32;
        loop {
            if job.is_some_and(Job::is_cancelled) {
                return cancelled();
            }
            let count = file.read(&mut buffer).await.map_err(archive_io_error)?;
            if count == 0 {
                break;
            }
            written = written.saturating_add(count as u64);
            checksum = adler32(&buffer[..count], checksum);
            out.write_all(&buffer[..count]).map_err(archive_io_error)?;
            if let Some(job) = job {
                job.add_done(count as i64);
            }
        }
        out.flush().map_err(archive_io_error)?;
        drop(out);
        if written != expected_size {
            return fail("archive.truncated_data");
        }
        if checksum != expected_checksum && !behavior().allow_crc_errors {
            return fail("archive.crc_error");
        }
        Ok(())
    }
    .await;
    drop(file);
    match result {
        Ok(()) => {
            if let Err(error) = fs::rename(&temp, output) {
                let _ = fs::remove_file(&temp);
                return fail(error.to_string());
            }
            Ok(())
        }
        Err(error) => {
            let _ = fs::remove_file(&temp);
            Err(error)
        }
    }
}

impl Backend for Xp3 {
    fn accepts(&self, header: &[u8], multipart: bool) -> bool {
        !multipart && header.starts_with(b"XP3\r\n \n\x1a")
    }

    fn create(&self, c: &Create<'_>) -> Option<AResult<()>> {
        (c.format == "xp3" && !c.hidden).then(|| write_archive(c))
    }

    fn list(&self, path: &str, _: &str, job: Option<&Job>) -> AResult<Listing> {
        let runtime = runtime()?;
        runtime.block_on(async {
            let archive = open_archive(path).await?;
            if job.is_some_and(Job::is_cancelled) {
                return cancelled();
            }
            let entries = archive.entries();
            let mut listing = Listing {
                source: path.to_string(),
                type_: "xp3".to_string(),
                backend: BackendKind::Xp3,
                ..Default::default()
            };
            for entry in entries {
                if job.is_some_and(Job::is_cancelled) {
                    return cancelled();
                }
                let name = normalize(&entry.name);
                if name.is_empty() {
                    continue;
                }
                let directory = entry.name.ends_with('\\') || entry.name.ends_with('/');
                let mut item = describe(
                    &name,
                    &entry.name,
                    directory,
                    entry.size as i64,
                    xp3_time(entry.timestamp),
                );
                let method = if entry.archive_size != entry.size {
                    "Zlib"
                } else {
                    "Store"
                };
                if let Value::Object(ref mut map) = item {
                    map.insert("packedSize".to_string(), json!(entry.archive_size as i64));
                    map.insert("method".to_string(), json!(method));
                }
                if !directory && listing.method.is_empty() {
                    listing.method = method.to_string();
                }
                listing.entries.push(item);
            }
            if listing.method.is_empty() {
                listing.method = "Store".to_string();
            }
            Ok(listing)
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
        let runtime = runtime()?;
        runtime.block_on(async {
            let mut archive = open_archive(&listing.source).await?;
            let mut selection = Selection::new(items);
            let mut entries_to_extract = Vec::new();
            for (index, entry) in archive.entries().iter().enumerate() {
                if job.is_some_and(Job::is_cancelled) {
                    return cancelled();
                }
                let name = normalize(&entry.name);
                if name.is_empty() || !selection.mark(&name) {
                    continue;
                }
                let output = target_path(destination, &name)?;
                if entry.name.ends_with('\\') || entry.name.ends_with('/') {
                    fs::create_dir_all(output).map_err(archive_io_error)?;
                    continue;
                }
                entries_to_extract.push((index, name, output, entry.size, entry.checksum));
            }
            if !selection.complete() {
                return fail("archive.the_selected_archive_item_could_not_be_found");
            }
            for (index, name, output, size, checksum) in entries_to_extract {
                if job.is_some_and(Job::is_cancelled) {
                    return cancelled();
                }
                if let Some(job) = job {
                    job.set_label(&name);
                }
                extract_entry(&mut archive, index, &output, size, checksum, job).await?;
            }
            Ok(())
        })
    }
}
