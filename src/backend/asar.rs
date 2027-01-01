//! Electron ASAR archives. The format is a Chromium Pickle header holding a
//! JSON directory tree followed by the concatenated file payloads.
use super::*;
use serde_json::Map;

pub(super) struct Asar;

fn bad<T>() -> AResult<T> {
    Err(ArchiveError::unsupported(
        "archive.could_not_read_the_archive_contents",
    ))
}

fn le_u32(bytes: &[u8]) -> u32 {
    u32::from_le_bytes([bytes[0], bytes[1], bytes[2], bytes[3]])
}

fn json_u64(value: &Value) -> Option<u64> {
    match value {
        Value::Number(number) => number
            .as_u64()
            .or_else(|| number.as_i64().and_then(|v| u64::try_from(v).ok()))
            .or_else(|| number.as_f64().filter(|v| *v >= 0.0).map(|v| v as u64)),
        Value::String(text) => text.parse::<u64>().ok(),
        _ => None,
    }
}

#[derive(Clone, Debug)]
enum AsarNode {
    Directory,
    File {
        offset: u64,
        size: u64,
        unpacked: bool,
        executable: bool,
    },
    Symlink(String),
}

#[derive(Clone, Debug)]
struct AsarEntry {
    full_path: String,
    node: AsarNode,
}

struct AsarArchive {
    data_offset: u64,
    entries: Vec<AsarEntry>,
}

fn walk_files(
    files: &Map<String, Value>,
    prefix: &str,
    entries: &mut Vec<AsarEntry>,
    job: Option<&Job>,
) -> AResult<()> {
    for (name, value) in files {
        if job.is_some_and(Job::is_cancelled) {
            return cancelled();
        }
        let object = value.as_object().ok_or_else(|| {
            ArchiveError::unsupported("archive.could_not_read_the_archive_contents")
        })?;
        let valid_name = !name.is_empty()
            && name != "."
            && name != ".."
            && !name.contains('/')
            && !name.contains('\\')
            && !name.contains('\0');
        if !valid_name {
            return bad();
        }
        let full_path = if prefix.is_empty() {
            name.clone()
        } else {
            format!("{prefix}/{name}")
        };
        if let Some(children) = object.get("files").and_then(Value::as_object) {
            entries.push(AsarEntry {
                full_path: full_path.clone(),
                node: AsarNode::Directory,
            });
            walk_files(children, &full_path, entries, job)?;
            continue;
        }
        if let Some(target) = object.get("link").and_then(Value::as_str) {
            entries.push(AsarEntry {
                full_path,
                node: AsarNode::Symlink(target.to_string()),
            });
            continue;
        }
        let size = object
            .get("size")
            .and_then(json_u64)
            .ok_or_else(|| ArchiveError::unsupported("archive.could_not_read_the_archive_contents"))?;
        let unpacked = object
            .get("unpacked")
            .and_then(Value::as_bool)
            .unwrap_or(false);
        let executable = object
            .get("executable")
            .and_then(Value::as_bool)
            .unwrap_or(false);
        let offset = if unpacked {
            0
        } else {
            match object.get("offset") {
                Some(value) => json_u64(value)
                    .ok_or_else(|| ArchiveError::new("archive.could_not_read_the_archive_contents"))?,
                None if size == 0 => 0,
                None => return bad(),
            }
        };
        entries.push(AsarEntry {
            full_path,
            node: AsarNode::File {
                offset,
                size,
                unpacked,
                executable,
            },
        });
    }
    Ok(())
}

impl AsarArchive {
    fn load(path: &str, job: Option<&Job>) -> AResult<Self> {
        let mut file = File::open(path).map_err(archive_io_error)?;
        let file_len = file
            .metadata()
            .map_err(archive_io_error)?
            .len();
        let mut header = [0u8; 16];
        file.read_exact(&mut header).map_err(|_| {
            ArchiveError::unsupported("archive.could_not_read_the_archive_contents")
        })?;
        let size_payload_len = le_u32(&header[0..4]);
        let header_pickle_len = u64::from(le_u32(&header[4..8]));
        let header_payload_len = u64::from(le_u32(&header[8..12]));
        let json_len = u64::from(le_u32(&header[12..16]));
        if size_payload_len != 4
            || header_pickle_len < 8
            || header_pickle_len != header_payload_len.saturating_add(4)
        {
            return bad();
        }
        let data_offset = 8u64
            .checked_add(header_pickle_len)
            .ok_or_else(|| ArchiveError::unsupported("archive.could_not_read_the_archive_contents"))?;
        if data_offset > file_len
            || json_len > 512 * 1024 * 1024
            || 16u64.saturating_add(json_len) > data_offset
        {
            return bad();
        }
        let json_len = usize::try_from(json_len).map_err(|_| {
            ArchiveError::unsupported("archive.could_not_read_the_archive_contents")
        })?;
        let mut json = vec![0u8; json_len];
        file.read_exact(&mut json).map_err(|_| {
            ArchiveError::unsupported("archive.could_not_read_the_archive_contents")
        })?;
        let root: Value = serde_json::from_slice(&json).map_err(|_| {
            ArchiveError::unsupported("archive.could_not_read_the_archive_contents")
        })?;
        let files = root
            .get("files")
            .and_then(Value::as_object)
            .ok_or_else(|| ArchiveError::unsupported("archive.could_not_read_the_archive_contents"))?;
        let mut entries = Vec::new();
        walk_files(files, "", &mut entries, job)?;
        let data_len = file_len - data_offset;
        for entry in &entries {
            if let AsarNode::File {
                offset, size, unpacked: false, ..
            } = entry.node
            {
                let end = offset.checked_add(size).ok_or_else(|| {
                    ArchiveError::unsupported("archive.could_not_read_the_archive_contents")
                })?;
                if end > data_len {
                    return bad();
                }
            }
        }
        Ok(Self {
            data_offset,
            entries,
        })
    }
}

impl Backend for Asar {
    fn accepts(&self, header: &[u8], multipart: bool) -> bool {
        if multipart || header.len() < 8 {
            return false;
        }
        let size_payload_len = le_u32(&header[0..4]);
        let header_pickle_len = le_u32(&header[4..8]);
        size_payload_len == 4 && header_pickle_len >= 12 && header_pickle_len % 4 == 0
    }

    fn list(&self, path: &str, _: &str, job: Option<&Job>) -> AResult<Listing> {
        let archive = AsarArchive::load(path, job)?;
        let mut listing = Listing {
            source: path.to_string(),
            type_: "asar".to_string(),
            backend: BackendKind::Asar,
            method: "Store".to_string(),
            ..Default::default()
        };
        for entry in &archive.entries {
            if job.is_some_and(Job::is_cancelled) {
                return cancelled();
            }
            let (directory, size) = match &entry.node {
                AsarNode::Directory => (true, 0i64),
                AsarNode::File { size, .. } => {
                    (false, i64::try_from(*size).unwrap_or(i64::MAX))
                }
                AsarNode::Symlink(_) => (false, 0),
            };
            let mut item = describe(&entry.full_path, &entry.full_path, directory, size, None);
            if let Value::Object(ref mut map) = item {
                map.insert("method".to_string(), Value::String("Store".to_string()));
                match &entry.node {
                    AsarNode::Directory => {
                        map.insert(
                            "mode".to_string(),
                            Value::String(mode_string_from_unix(0o040755, true)),
                        );
                    }
                    AsarNode::File {
                        unpacked,
                        executable,
                        size,
                        ..
                    } => {
                        let mode = if *executable { 0o100755 } else { 0o100644 };
                        map.insert(
                            "mode".to_string(),
                            Value::String(mode_string_from_unix(mode, false)),
                        );
                        map.insert(
                            "packedSize".to_string(),
                            if *unpacked {
                                json!(-1)
                            } else {
                                json!(i64::try_from(*size).unwrap_or(i64::MAX))
                            },
                        );
                    }
                    AsarNode::Symlink(target) => {
                        map.insert(
                            "mode".to_string(),
                            Value::String(mode_string_from_unix(0o120777, false)),
                        );
                        map.insert("linkTarget".to_string(), Value::String(target.clone()));
                    }
                }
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
        let archive = AsarArchive::load(&listing.source, job)?;
        let mut selection = Selection::new(items);
        let single = items.len() == 1 && !item_is_dir(&items[0]);
        let unpacked_root = format!("{}.unpacked", listing.source);
        let mut file = File::open(&listing.source).map_err(archive_io_error)?;
        for entry in &archive.entries {
            if job.is_some_and(Job::is_cancelled) {
                return cancelled();
            }
            if !selection.mark(&entry.full_path) {
                continue;
            }
            let output = target_path(destination, &entry.full_path)?;
            match &entry.node {
                AsarNode::Directory => {
                    fs::create_dir_all(&output).map_err(archive_io_error)?;
                }
                AsarNode::Symlink(target) => {
                    if let Some(parent) = Path::new(&output).parent() {
                        if !parent.as_os_str().is_empty() {
                            fs::create_dir_all(parent).map_err(archive_io_error)?;
                        }
                    }
                    #[cfg(unix)]
                    {
                        if fs::symlink_metadata(&output).is_ok() {
                            let _ = fs::remove_file(&output);
                        }
                        std::os::unix::fs::symlink(target, &output)
                            .map_err(archive_io_error)?;
                    }
                    #[cfg(not(unix))]
                    {
                        let _ = target;
                        return fail("archive.this_archive_item_is_not_a_regular_file");
                    }
                }
                AsarNode::File {
                    offset,
                    size,
                    unpacked,
                    ..
                } => {
                    if let Some(job) = job {
                        job.set_label(&entry.full_path);
                    }
                    write_file(&output, |inner| {
                        let mut remaining = *size;
                        let mut source_file: Option<File> = None;
                        if *unpacked {
                            let source_path = Path::new(&unpacked_root).join(&entry.full_path);
                            let unpacked = File::open(&source_path).map_err(|error| {
                                ArchiveError::new(error.to_string())
                            })?;
                            source_file = Some(unpacked);
                        } else {
                            let start = archive
                                .data_offset
                                .checked_add(*offset)
                                .ok_or_else(|| {
                                    ArchiveError::unsupported(
                                        "archive.could_not_read_the_archive_contents",
                                    )
                                })?;
                            file.seek(SeekFrom::Start(start)).map_err(archive_io_error)?;
                        }
                        let mut buffer = [0u8; 64 * 1024];
                        while remaining > 0 {
                            if job.is_some_and(Job::is_cancelled) {
                                return cancelled();
                            }
                            let want = remaining.min(buffer.len() as u64) as usize;
                            let count = if let Some(source) = source_file.as_mut() {
                                let count = source
                                    .read(&mut buffer[..want])
                                    .map_err(archive_io_error)?;
                                if count == 0 {
                                    return fail("archive.could_not_read_the_archive_contents");
                                }
                                count
                            } else {
                                file.read_exact(&mut buffer[..want])
                                    .map_err(|_| ArchiveError::new(
                                        "archive.could_not_read_the_archive_contents",
                                    ))?;
                                want
                            };
                            inner.write_all(&buffer[..count]).map_err(archive_io_error)?;
                            if let Some(job) = job {
                                job.add_done(count as i64);
                            }
                            remaining -= count as u64;
                        }
                        Ok(())
                    })?;
                }
            }
            if single {
                break;
            }
        }
        if !selection.complete() {
            return fail("archive.the_selected_archive_item_could_not_be_found");
        }
        Ok(())
    }
}
