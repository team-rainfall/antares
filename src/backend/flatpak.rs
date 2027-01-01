//! Read-only Flatpak single-file bundles.
//!
//! A Flatpak bundle is an OSTree static-delta superblock stored as a GVariant.
//! Inline delta parts contain xz-compressed GVariant payloads with the objects
//! needed for the commit tree. This backend parses those structures directly
//! in Rust without running `flatpak` or `ostree`.
use super::*;
use ostrya_gvariant::{from_bytes, Type, Value as GValue};
use std::collections::HashMap;
use std::io::Read;

pub(super) struct Flatpak;

const SUPERBLOCK_TYPE: &str =
    "(a{sv}tayay(a{sv}aya(say)sstayay)aya(uayttay)a(yaytt))";
const PART_TYPE: &str = "(a(uuu)aa(ayay)ayay)";
const TREE_TYPE: &str = "(a(say)a(sayay))";
const DIRMETA_TYPE: &str = "(uuua(ayay))";

fn open_error() -> ArchiveError {
    ArchiveError::new("archive.flatpak_could_not_be_opened")
}

fn bad<T>() -> AResult<T> {
    Err(open_error())
}

#[derive(Clone, Copy)]
struct ContentRef {
    part: usize,
    offset: usize,
    size: usize,
}

#[derive(Clone)]
struct FileObject {
    uid: u32,
    gid: u32,
    mode: u32,
    symlink: Option<String>,
    content: Option<ContentRef>,
}

#[derive(Clone, Copy)]
struct DirMeta {
    uid: u32,
    gid: u32,
    mode: u32,
}

struct FlatpakArchive {
    parts: Vec<Vec<u8>>,
    trees: HashMap<[u8; 32], Vec<u8>>,
    dir_metas: HashMap<[u8; 32], DirMeta>,
    files: HashMap<[u8; 32], FileObject>,
    root_tree: [u8; 32],
}

enum FlatpakNode {
    Directory,
    Symlink(String),
    File(ContentRef),
}

struct FlatpakEntry {
    full_path: String,
    node: FlatpakNode,
    uid: u32,
    gid: u32,
    mode: u32,
}

struct ModeEntry {
    uid: u32,
    gid: u32,
    mode: u32,
}

fn checksum_value(value: &GValue) -> AResult<[u8; 32]> {
    let bytes = value.as_bytes().ok_or_else(open_error)?;
    bytes.try_into().map_err(|_| open_error())
}

fn take_bytes(value: &mut GValue) -> AResult<Vec<u8>> {
    match value {
        GValue::Bytes(bytes) => Ok(std::mem::take(bytes)),
        _ => bad(),
    }
}

fn parse_dir_meta(bytes: &[u8]) -> AResult<DirMeta> {
    let ty = Type::parse(DIRMETA_TYPE).map_err(|_| open_error())?;
    let value = from_bytes(&ty, bytes).map_err(|_| open_error())?.byteswapped();
    let fields = value.as_tuple().ok_or_else(open_error)?;
    if fields.len() != 4 {
        return bad();
    }
    Ok(DirMeta {
        uid: fields[0].as_u32().ok_or_else(open_error)?,
        gid: fields[1].as_u32().ok_or_else(open_error)?,
        mode: fields[2].as_u32().ok_or_else(open_error)?,
    })
}

fn inline_part(metadata: &GValue, index: usize) -> AResult<(u8, &[u8])> {
    let suffix = format!("/{index}");
    let entries = metadata.as_array().ok_or_else(open_error)?;
    for entry in entries {
        let pair = entry.as_tuple().ok_or_else(open_error)?;
        if pair.len() != 2 {
            continue;
        }
        let key = pair[0].as_str().ok_or_else(open_error)?;
        if !key.starts_with("deltas/") || !key.ends_with(&suffix) {
            continue;
        }
        let (_, variant) = pair[1].as_variant().ok_or_else(open_error)?;
        let fields = variant.as_tuple().ok_or_else(open_error)?;
        if fields.len() != 2 {
            continue;
        }
        let compression = fields[0].as_byte().ok_or_else(open_error)?;
        let data = fields[1].as_bytes().ok_or_else(open_error)?;
        return Ok((compression, data));
    }
    bad()
}

fn decompress_part(compression: u8, data: &[u8], job: Option<&Job>) -> AResult<Vec<u8>> {
    match compression {
        0 => Ok(data.to_vec()),
        b'x' => {
            let mut decoder = liblzma::read::XzDecoder::new(data);
            let mut output = Vec::new();
            let mut buffer = [0u8; 64 * 1024];
            loop {
                if job.is_some_and(Job::is_cancelled) {
                    return cancelled();
                }
                let count = decoder.read(&mut buffer).map_err(|_| open_error())?;
                if count == 0 {
                    break;
                }
                output.extend_from_slice(&buffer[..count]);
            }
            Ok(output)
        }
        _ => bad(),
    }
}

struct OpReader<'a> {
    data: &'a [u8],
    position: usize,
}

impl<'a> OpReader<'a> {
    fn new(data: &'a [u8]) -> Self {
        Self { data, position: 0 }
    }

    fn is_empty(&self) -> bool {
        self.position >= self.data.len()
    }

    fn byte(&mut self) -> AResult<u8> {
        let value = *self.data.get(self.position).ok_or_else(open_error)?;
        self.position += 1;
        Ok(value)
    }

    fn varuint(&mut self) -> AResult<u64> {
        let mut value = 0u64;
        for index in 0..10u32 {
            let byte = self.byte()?;
            value |= u64::from(byte & 0x7f) << (index * 7);
            if byte & 0x80 == 0 {
                return Ok(value);
            }
        }
        bad()
    }

    fn varuint_usize(&mut self) -> AResult<usize> {
        usize::try_from(self.varuint()?).map_err(|_| open_error())
    }
}

fn payload_slice<'a>(payload: &'a [u8], offset: usize, size: usize) -> AResult<&'a [u8]> {
    let end = offset.checked_add(size).ok_or_else(open_error)?;
    payload.get(offset..end).ok_or_else(open_error)
}

fn execute_part(
    archive: &mut FlatpakArchive,
    part_index: usize,
    objects: &[u8],
    modes: &[ModeEntry],
    xattr_count: usize,
    payload: &[u8],
    ops: &[u8],
    job: Option<&Job>,
) -> AResult<()> {
    if objects.len() % 33 != 0 {
        return bad();
    }
    let object_count = objects.len() / 33;
    let mut output_index = 0usize;
    let mut reader = OpReader::new(ops);
    while !reader.is_empty() {
        if job.is_some_and(Job::is_cancelled) {
            return cancelled();
        }
        let opcode = reader.byte()?;
        if opcode != b'S' || output_index >= object_count {
            return bad();
        }
        let record = &objects[output_index * 33..(output_index + 1) * 33];
        let object_type = record[0];
        let checksum: [u8; 32] = record[1..].try_into().map_err(|_| open_error())?;
        match object_type {
            2 | 3 | 4 | 5 | 6 => {
                let length = reader.varuint_usize()?;
                let offset = reader.varuint_usize()?;
                let data = payload_slice(payload, offset, length)?;
                match object_type {
                    2 => {
                        archive.trees.insert(checksum, data.to_vec());
                    }
                    3 => {
                        let meta = parse_dir_meta(data)?;
                        archive.dir_metas.insert(checksum, meta);
                    }
                    _ => {}
                }
            }
            1 => {
                let mode_offset = reader.varuint_usize()?;
                let xattr_offset = reader.varuint_usize()?;
                let content_size = reader.varuint_usize()?;
                let content_offset = reader.varuint_usize()?;
                let mode = modes.get(mode_offset).ok_or_else(open_error)?;
                if xattr_offset >= xattr_count {
                    return bad();
                }
                let data = payload_slice(payload, content_offset, content_size)?;
                let file_type = mode.mode & 0o170000;
                let (symlink, content) = if file_type == 0o120000 {
                    (
                        Some(String::from_utf8_lossy(data).into_owned()),
                        None,
                    )
                } else if file_type == 0o100000 {
                    (
                        None,
                        Some(ContentRef {
                            part: part_index,
                            offset: content_offset,
                            size: content_size,
                        }),
                    )
                } else {
                    return bad();
                };
                archive.files.insert(
                    checksum,
                    FileObject {
                        uid: mode.uid,
                        gid: mode.gid,
                        mode: mode.mode,
                        symlink,
                        content,
                    },
                );
            }
            _ => return bad(),
        }
        output_index += 1;
    }
    if output_index != object_count {
        return bad();
    }
    Ok(())
}

impl FlatpakArchive {
    fn load(path: &str, job: Option<&Job>) -> AResult<Self> {
        let bytes = fs::read(path).map_err(archive_io_error)?;
        let super_type = Type::parse(SUPERBLOCK_TYPE).map_err(|_| open_error())?;
        let superblock = from_bytes(&super_type, &bytes).map_err(|_| open_error())?;
        let fields = superblock.as_tuple().ok_or_else(open_error)?;
        if fields.len() != 8 {
            return bad();
        }
        let metadata = &fields[0];
        if metadata
            .dict_get("ostree.endianness")
            .and_then(GValue::as_variant)
            .and_then(|(_, value)| value.as_byte())
            == Some(b'B')
        {
            return bad();
        }
        let commit = fields[4].as_tuple().ok_or_else(open_error)?;
        if commit.len() != 8 {
            return bad();
        }
        let root_tree = checksum_value(&commit[6])?;
        let root_dir_meta = checksum_value(&commit[7])?;
        let fallback = fields[7].as_array().ok_or_else(open_error)?;
        if !fallback.is_empty() {
            return bad();
        }
        let headers = fields[6].as_array().ok_or_else(open_error)?;
        struct PartJob<'a> {
            objects: &'a [u8],
            compression: u8,
            inline: &'a [u8],
        }
        let mut part_jobs = Vec::with_capacity(headers.len());
        for (index, header) in headers.iter().enumerate() {
            let header_fields = header.as_tuple().ok_or_else(open_error)?;
            if header_fields.len() != 5 || header_fields[0].as_u32() != Some(0) {
                return bad();
            }
            let objects = header_fields[4].as_bytes().ok_or_else(open_error)?;
            let (compression, inline) = inline_part(metadata, index)?;
            part_jobs.push(PartJob {
                objects,
                compression,
                inline,
            });
        }
        let mut raw_parts: Vec<Option<AResult<Vec<u8>>>> =
            (0..part_jobs.len()).map(|_| None).collect();
        let worker_count = threads().min(part_jobs.len()).max(1);
        let chunk_size = part_jobs.len().div_ceil(worker_count);
        std::thread::scope(|scope| {
            for (chunk_index, output_chunk) in raw_parts.chunks_mut(chunk_size).enumerate() {
                let start = chunk_index * chunk_size;
                let jobs_slice = &part_jobs[start..start + output_chunk.len()];
                scope.spawn(move || {
                    for (part_job, output) in jobs_slice.iter().zip(output_chunk.iter_mut()) {
                        *output = Some(decompress_part(
                            part_job.compression,
                            part_job.inline,
                            job,
                        ));
                    }
                });
            }
        });
        let mut archive = Self {
            parts: Vec::new(),
            trees: HashMap::new(),
            dir_metas: HashMap::new(),
            files: HashMap::new(),
            root_tree,
        };
        for (part_job, raw) in part_jobs.iter().zip(raw_parts) {
            if job.is_some_and(Job::is_cancelled) {
                return cancelled();
            }
            let raw = raw.ok_or_else(open_error)??;
            let part_type = Type::parse(PART_TYPE).map_err(|_| open_error())?;
            let part_value = from_bytes(&part_type, &raw).map_err(|_| open_error())?;
            let mut part_fields = match part_value {
                GValue::Tuple(fields) if fields.len() == 4 => fields,
                _ => return bad(),
            };
            let modes_values = part_fields[0]
                .as_array()
                .ok_or_else(open_error)?
                .to_vec();
            let mut modes = Vec::with_capacity(modes_values.len());
            for value in modes_values {
                let components = value.as_tuple().ok_or_else(open_error)?;
                if components.len() != 3 {
                    return bad();
                }
                modes.push(ModeEntry {
                    uid: components[0]
                        .as_u32()
                        .ok_or_else(open_error)?
                        .swap_bytes(),
                    gid: components[1]
                        .as_u32()
                        .ok_or_else(open_error)?
                        .swap_bytes(),
                    mode: components[2]
                        .as_u32()
                        .ok_or_else(open_error)?
                        .swap_bytes(),
                });
            }
            let xattr_count = part_fields[1]
                .as_array()
                .ok_or_else(open_error)?
                .len();
            let payload = take_bytes(&mut part_fields[2])?;
            let ops = part_fields[3].as_bytes().ok_or_else(open_error)?;
            let part_index = archive.parts.len();
            execute_part(
                &mut archive,
                part_index,
                part_job.objects,
                &modes,
                xattr_count,
                &payload,
                ops,
                job,
            )?;
            archive.parts.push(payload);
        }
        if !archive.trees.contains_key(&root_tree)
            || !archive.dir_metas.contains_key(&root_dir_meta)
        {
            return bad();
        }
        Ok(archive)
    }

    fn content(&self, content: ContentRef) -> AResult<&[u8]> {
        let part = self.parts.get(content.part).ok_or_else(open_error)?;
        payload_slice(part, content.offset, content.size)
    }

    fn walk_dir(
        &self,
        tree_checksum: [u8; 32],
        prefix: &str,
        depth: usize,
        entries: &mut Vec<FlatpakEntry>,
        job: Option<&Job>,
    ) -> AResult<()> {
        if depth > 256 {
            return bad();
        }
        if job.is_some_and(Job::is_cancelled) {
            return cancelled();
        }
        let tree_bytes = self
            .trees
            .get(&tree_checksum)
            .ok_or_else(open_error)?;
        let tree_type = Type::parse(TREE_TYPE).map_err(|_| open_error())?;
        let tree = from_bytes(&tree_type, tree_bytes).map_err(|_| open_error())?;
        let fields = tree.as_tuple().ok_or_else(open_error)?;
        if fields.len() != 2 {
            return bad();
        }
        let files = fields[0].as_array().ok_or_else(open_error)?;
        for file in files {
            let pair = file.as_tuple().ok_or_else(open_error)?;
            if pair.len() != 2 {
                continue;
            }
            let name = pair[0].as_str().ok_or_else(open_error)?;
            let checksum = checksum_value(&pair[1])?;
            let object = self.files.get(&checksum).ok_or_else(open_error)?;
            let full_path = normalize_path(prefix, name);
            if full_path.is_empty() {
                continue;
            }
            let node = if let Some(target) = &object.symlink {
                FlatpakNode::Symlink(target.clone())
            } else if let Some(content) = object.content {
                FlatpakNode::File(content)
            } else {
                return bad();
            };
            entries.push(FlatpakEntry {
                full_path,
                node,
                uid: object.uid,
                gid: object.gid,
                mode: object.mode,
            });
        }
        let dirs = fields[1].as_array().ok_or_else(open_error)?;
        for directory in dirs {
            let triple = directory.as_tuple().ok_or_else(open_error)?;
            if triple.len() != 3 {
                continue;
            }
            let name = triple[0].as_str().ok_or_else(open_error)?;
            let child_tree = checksum_value(&triple[1])?;
            let child_meta_checksum = checksum_value(&triple[2])?;
            let child_meta = self
                .dir_metas
                .get(&child_meta_checksum)
                .ok_or_else(open_error)?;
            let full_path = normalize_path(prefix, name);
            if full_path.is_empty() {
                continue;
            }
            entries.push(FlatpakEntry {
                full_path: full_path.clone(),
                node: FlatpakNode::Directory,
                uid: child_meta.uid,
                gid: child_meta.gid,
                mode: child_meta.mode,
            });
            self.walk_dir(child_tree, &full_path, depth + 1, entries, job)?;
        }
        Ok(())
    }

    fn entries(&self, job: Option<&Job>) -> AResult<Vec<FlatpakEntry>> {
        let mut entries = Vec::new();
        self.walk_dir(self.root_tree, "", 0, &mut entries, job)?;
        Ok(entries)
    }
}

fn normalize_path(prefix: &str, name: &str) -> String {
    if prefix.is_empty() {
        normalize(name)
    } else {
        normalize(&format!("{prefix}/{name}"))
    }
}

fn listing_value(entry: &FlatpakEntry) -> Value {
    let directory = matches!(entry.node, FlatpakNode::Directory);
    let size = match entry.node {
        FlatpakNode::File(content) => i64::try_from(content.size).unwrap_or(i64::MAX),
        _ => 0,
    };
    let mut item = describe(&entry.full_path, &entry.full_path, directory, size, None);
    if let Value::Object(ref mut map) = item {
        map.insert(
            "mode".to_string(),
            Value::String(mode_string_from_unix(entry.mode, directory)),
        );
        map.insert("owner".to_string(), Value::String(entry.uid.to_string()));
        map.insert("group".to_string(), Value::String(entry.gid.to_string()));
        map.insert("method".to_string(), Value::String("OSTree".to_string()));
        if let FlatpakNode::Symlink(target) = &entry.node {
            map.insert("linkTarget".to_string(), Value::String(target.clone()));
        }
    }
    item
}

impl Backend for Flatpak {
    fn accepts(&self, header: &[u8], multipart: bool) -> bool {
        !multipart && header.starts_with(b"flatpak\0")
    }

    fn list(&self, path: &str, _: &str, job: Option<&Job>) -> AResult<Listing> {
        let archive = FlatpakArchive::load(path, job)?;
        let entries = archive.entries(job)?;
        if entries.is_empty() {
            return bad();
        }
        let mut listing = Listing {
            source: path.to_string(),
            type_: "flatpak".to_string(),
            backend: BackendKind::Flatpak,
            method: "OSTree".to_string(),
            ..Default::default()
        };
        listing.entries = entries.iter().map(listing_value).collect();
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
        let archive = FlatpakArchive::load(&listing.source, job)?;
        let entries = archive.entries(job)?;
        let mut selection = Selection::new(items);
        for entry in &entries {
            if job.is_some_and(Job::is_cancelled) {
                return cancelled();
            }
            if !selection.mark(&entry.full_path) {
                continue;
            }
            let output = target_path(destination, &entry.full_path)?;
            match &entry.node {
                FlatpakNode::Directory => {
                    fs::create_dir_all(&output).map_err(archive_io_error)?;
                }
                FlatpakNode::Symlink(target) => {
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
                        std::os::unix::fs::symlink(target, &output).map_err(archive_io_error)?;
                    }
                    #[cfg(not(unix))]
                    {
                        let _ = target;
                        return fail("archive.this_archive_item_is_not_a_regular_file");
                    }
                }
                FlatpakNode::File(content) => {
                    if let Some(job) = job {
                        job.set_label(&entry.full_path);
                    }
                    let data = archive.content(*content)?;
                    write_file(&output, |inner| {
                        let mut offset = 0usize;
                        while offset < data.len() {
                            if job.is_some_and(Job::is_cancelled) {
                                return cancelled();
                            }
                            let end = (offset + 64 * 1024).min(data.len());
                            inner
                                .write_all(&data[offset..end])
                                .map_err(archive_io_error)?;
                            if let Some(job) = job {
                                job.add_done((end - offset) as i64);
                            }
                            offset = end;
                        }
                        Ok(())
                    })?;
                }
            }
        }
        if !selection.complete() {
            return fail("archive.the_selected_archive_item_could_not_be_found");
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_varuint64() {
        let mut reader = OpReader::new(&[0xac, 0x02, 0x00]);
        assert_eq!(reader.varuint().unwrap(), 300);
        assert_eq!(reader.varuint().unwrap(), 0);
        assert!(reader.is_empty());
        assert!(OpReader::new(&[0x80]).varuint().is_err());
    }
}
