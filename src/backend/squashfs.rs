//! AppImage and SquashFS images. The filesystem itself is parsed in pure Rust
//! by `backhand`; AppImage support locates the embedded SquashFS image after
//! the ELF runtime.
use super::*;
use std::io::BufReader;
use backhand::v4::filesystem::node::InnerNode;
use backhand::{BackhandError, FilesystemReader};

pub(super) struct AppImage;

fn backhand_error(error: BackhandError) -> ArchiveError {
    match error {
        BackhandError::StdIo(error) => archive_io_error(error),
        _ => ArchiveError::unsupported("archive.could_not_read_the_archive_contents"),
    }
}

fn valid_superblock(file: &mut File, offset: u64) -> bool {
    if file.seek(SeekFrom::Start(offset)).is_err() {
        return false;
    }
    let mut header = [0u8; 40];
    if file.read_exact(&mut header).is_err() || &header[..4] != b"hsqs" {
        return false;
    }
    let block_size = u32::from_le_bytes(header[12..16].try_into().unwrap());
    let compressor = u16::from_le_bytes(header[20..22].try_into().unwrap());
    let block_log = u16::from_le_bytes(header[22..24].try_into().unwrap());
    let version_major = u16::from_le_bytes(header[28..30].try_into().unwrap());
    let version_minor = u16::from_le_bytes(header[30..32].try_into().unwrap());
    version_major == 4
        && version_minor == 0
        && compressor <= 6
        && (12..=20).contains(&block_log)
        && block_size == (1u32 << block_log)
}

fn find_squashfs_offset(path: &str) -> AResult<u64> {
    let mut file = File::open(path).map_err(archive_io_error)?;
    let mut probe = File::open(path).map_err(archive_io_error)?;
    let mut position = 0u64;
    let mut carry: Vec<u8> = Vec::new();
    let mut chunk = vec![0u8; 256 * 1024];
    loop {
        let count = file.read(&mut chunk).map_err(archive_io_error)?;
        if count == 0 {
            break;
        }
        let carry_len = carry.len();
        let mut data = Vec::with_capacity(carry_len + count);
        data.extend_from_slice(&carry);
        data.extend_from_slice(&chunk[..count]);
        let base = position - carry_len as u64;
        let mut search = 0usize;
        while search + 4 <= data.len() {
            let Some(relative) = data[search..].windows(4).position(|window| window == b"hsqs")
            else {
                break;
            };
            let index = search + relative;
            let candidate = base + index as u64;
            if valid_superblock(&mut probe, candidate) {
                return Ok(candidate);
            }
            search = index + 1;
        }
        position += count as u64;
        let keep = data.len().min(3);
        carry = data[data.len() - keep..].to_vec();
    }
    Err(ArchiveError::unsupported(
        "archive.no_valid_archive_was_recognized",
    ))
}

fn open_filesystem(path: &str, offset: u64) -> AResult<FilesystemReader<'static>> {
    let file = File::open(path).map_err(archive_io_error)?;
    FilesystemReader::from_reader_with_offset(BufReader::new(file), offset).map_err(backhand_error)
}

fn node_path(node: &backhand::Node<backhand::SquashfsFileReader>) -> String {
    normalize(&node.fullpath.to_string_lossy())
}

impl Backend for AppImage {
    fn accepts(&self, header: &[u8], multipart: bool) -> bool {
        !multipart
            && (header.starts_with(b"\x7fELF")
                || header.starts_with(b"hsqs")
                || header.starts_with(b"sqsh"))
    }

    fn list(&self, path: &str, _: &str, job: Option<&Job>) -> AResult<Listing> {
        let offset = find_squashfs_offset(path)?;
        let filesystem = open_filesystem(path, offset)?;
        let mut listing = Listing {
            source: path.to_string(),
            type_: if offset == 0 {
                "squashfs".to_string()
            } else {
                "appimage".to_string()
            },
            backend: BackendKind::AppImage,
            method: "SquashFS".to_string(),
            ..Default::default()
        };
        for node in filesystem.files() {
            if job.is_some_and(Job::is_cancelled) {
                return cancelled();
            }
            let full_path = node_path(node);
            if full_path.is_empty() {
                continue;
            }
            let (directory, symlink, size) = match &node.inner {
                InnerNode::Dir(_) => (true, false, 0i64),
                InnerNode::File(file) => (false, false, file.file_len() as i64),
                InnerNode::Symlink(_) => (false, true, 0i64),
                InnerNode::CharacterDevice(_)
                | InnerNode::BlockDevice(_)
                | InnerNode::NamedPipe
                | InnerNode::Socket => (false, false, 0i64),
            };
            let modified = (node.header.mtime > 0)
                .then(|| iso_from_secs(i64::from(node.header.mtime)))
                .flatten();
            let mut item = describe(&full_path, &full_path, directory, size, modified);
            let mode = if symlink {
                mode_string_from_unix(0o120777, false)
            } else {
                mode_string_from_unix(u32::from(node.header.permissions), directory)
            };
            if let Value::Object(ref mut map) = item {
                map.insert("mode".to_string(), Value::String(mode));
                map.insert(
                    "owner".to_string(),
                    Value::String(node.header.uid.to_string()),
                );
                map.insert(
                    "group".to_string(),
                    Value::String(node.header.gid.to_string()),
                );
                map.insert(
                    "method".to_string(),
                    Value::String("SquashFS".to_string()),
                );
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
        let offset = find_squashfs_offset(&listing.source)?;
        let filesystem = open_filesystem(&listing.source, offset)?;
        let mut selection = Selection::new(items);
        let single = items.len() == 1 && !item_is_dir(&items[0]);
        for node in filesystem.files() {
            if job.is_some_and(Job::is_cancelled) {
                return cancelled();
            }
            let full_path = node_path(node);
            if full_path.is_empty() || !selection.mark(&full_path) {
                continue;
            }
            let output = target_path(destination, &full_path)?;
            match &node.inner {
                InnerNode::Dir(_) => {
                    fs::create_dir_all(&output).map_err(archive_io_error)?;
                }
                InnerNode::Symlink(link) => {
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
                        std::os::unix::fs::symlink(&link.link, &output)
                            .map_err(archive_io_error)?;
                    }
                    #[cfg(not(unix))]
                    {
                        let _ = link;
                        return fail("archive.this_archive_item_is_not_a_regular_file");
                    }
                }
                InnerNode::File(file) => {
                    if let Some(job) = job {
                        job.set_label(&full_path);
                    }
                    let mut reader = filesystem
                        .file(file)
                        .reader_checked()
                        .map_err(backhand_error)?;
                    write_file(&output, |inner| {
                        let mut buffer = [0u8; 64 * 1024];
                        loop {
                            if job.is_some_and(Job::is_cancelled) {
                                return cancelled();
                            }
                            let count = reader.read(&mut buffer).map_err(archive_io_error)?;
                            if count == 0 {
                                break;
                            }
                            inner
                                .write_all(&buffer[..count])
                                .map_err(archive_io_error)?;
                            if let Some(job) = job {
                                job.add_done(count as i64);
                            }
                        }
                        Ok(())
                    })?;
                }
                InnerNode::CharacterDevice(_)
                | InnerNode::BlockDevice(_)
                | InnerNode::NamedPipe
                | InnerNode::Socket => {
                    if single {
                        return fail("archive.this_archive_item_is_not_a_regular_file");
                    }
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
