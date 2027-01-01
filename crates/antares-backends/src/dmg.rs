//! Apple DMG (UDIF) disk images with HFS+/HFSX filesystems.
//!
//! The koly trailer and XML plist are parsed in Rust, compressed blkx chunks
//! are decoded lazily on demand, and the HFS+ catalog and file extents are
//! read directly from the resulting virtual volume.
use super::*;
use ::isomage::formats::hfsplus::{ForkData, VolumeHeader};
use std::collections::HashMap;

const KOLY_SIZE: usize = 512;
const MISH_HEADER_SIZE: usize = 204;
const CHUNK_ENTRY_SIZE: usize = 40;
const MAX_XML_SIZE: u64 = 64 * 1024 * 1024;
const MAX_CHUNK_SIZE: u64 = 256 * 1024 * 1024;
const MAX_CACHE_BYTES: usize = 32 * 1024 * 1024;

fn bad<T>() -> AResult<T> {
    Err(ArchiveError::unsupported(
        "archive.could_not_read_the_archive_contents",
    ))
}

fn be_u16(bytes: &[u8]) -> u16 {
    u16::from_be_bytes([bytes[0], bytes[1]])
}

fn be_u32(bytes: &[u8]) -> u32 {
    u32::from_be_bytes([bytes[0], bytes[1], bytes[2], bytes[3]])
}

fn be_u64(bytes: &[u8]) -> u64 {
    u64::from_be_bytes([
        bytes[0], bytes[1], bytes[2], bytes[3], bytes[4], bytes[5], bytes[6], bytes[7],
    ])
}

pub(super) fn is_dmg(path: &str) -> bool {
    let Ok(mut file) = File::open(path) else {
        return false;
    };
    ::isomage::formats::dmg::detect(&mut file).is_ok()
}

#[derive(Clone, Copy)]
struct Koly {
    data_fork_offset: u64,
    xml_offset: u64,
    xml_length: u64,
    sector_count: u64,
}

fn parse_koly(path: &str) -> AResult<(Koly, u64)> {
    let mut file = File::open(path).map_err(archive_io_error)?;
    let file_len = file.metadata().map_err(archive_io_error)?.len();
    if file_len < KOLY_SIZE as u64 {
        return bad();
    }
    file.seek(SeekFrom::Start(file_len - KOLY_SIZE as u64))
        .map_err(archive_io_error)?;
    let mut trailer = [0u8; KOLY_SIZE];
    file.read_exact(&mut trailer).map_err(archive_io_error)?;
    if &trailer[0..4] != b"koly" || be_u32(&trailer[4..8]) != 4 {
        return bad();
    }
    let data_fork_offset = be_u64(&trailer[24..32]);
    let data_fork_length = be_u64(&trailer[32..40]);
    let xml_offset = be_u64(&trailer[216..224]);
    let xml_length = be_u64(&trailer[224..232]);
    let sector_count = be_u64(&trailer[492..500]);
    if data_fork_offset
        .checked_add(data_fork_length)
        .is_none_or(|end| end > file_len)
        || xml_length == 0
        || xml_length > MAX_XML_SIZE
        || xml_offset
            .checked_add(xml_length)
            .is_none_or(|end| end > file_len)
    {
        return bad();
    }
    Ok((
        Koly {
            data_fork_offset,
            xml_offset,
            xml_length,
            sector_count,
        },
        file_len,
    ))
}

fn decode_base64(text: &str) -> AResult<Vec<u8>> {
    let mut output = Vec::with_capacity(text.len() * 3 / 4);
    let mut accumulator = 0u32;
    let mut bits = 0u32;
    for byte in text.bytes() {
        if byte.is_ascii_whitespace() {
            continue;
        }
        if byte == b'=' {
            break;
        }
        let value = match byte {
            b'A'..=b'Z' => byte - b'A',
            b'a'..=b'z' => byte - b'a' + 26,
            b'0'..=b'9' => byte - b'0' + 52,
            b'+' => 62,
            b'/' => 63,
            _ => return bad(),
        };
        accumulator = ((accumulator << 6) | u32::from(value)) & 0x00ff_ffff;
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            output.push(((accumulator >> bits) & 0xff) as u8);
        }
    }
    Ok(output)
}

fn keyed_data(text: &str) -> Option<&str> {
    let key = "<key>Data</key>";
    let start = text.find(key)? + key.len();
    let rest = &text[start..];
    let open = "<data>";
    let close = "</data>";
    let data_start = rest.find(open)? + open.len();
    let data_end = rest[data_start..].find(close)? + data_start;
    Some(&rest[data_start..data_end])
}

fn plist_blkx_blobs(xml: &str) -> AResult<Vec<Vec<u8>>> {
    let key = "<key>blkx</key>";
    let key_end = xml
        .find(key)
        .ok_or_else(|| ArchiveError::unsupported("archive.could_not_read_the_archive_contents"))?
        + key.len();
    let array_open = "<array>";
    let array_close = "</array>";
    let array_start = xml[key_end..]
        .find(array_open)
        .ok_or_else(|| ArchiveError::unsupported("archive.could_not_read_the_archive_contents"))?
        + key_end
        + array_open.len();
    let array_end = xml[array_start..]
        .find(array_close)
        .ok_or_else(|| ArchiveError::unsupported("archive.could_not_read_the_archive_contents"))?
        + array_start;
    let body = &xml[array_start..array_end];
    let mut blobs = Vec::new();
    let mut position = 0usize;
    while let Some(relative) = body[position..].find("<dict>") {
        let dict_start = position + relative + "<dict>".len();
        let Some(dict_relative) = body[dict_start..].find("</dict>") else {
            break;
        };
        let dict_end = dict_start + dict_relative;
        let dict = &body[dict_start..dict_end];
        if let Some(data) = keyed_data(dict) {
            blobs.push(decode_base64(data)?);
        }
        position = dict_end + "</dict>".len();
    }
    if blobs.is_empty() {
        return bad();
    }
    Ok(blobs)
}

#[derive(Clone)]
enum ChunkKind {
    Zero,
    Copy { offset: u64, length: u64 },
    Zlib { offset: u64, length: u64 },
    Bzip2 { offset: u64, length: u64 },
}

#[derive(Clone)]
struct Chunk {
    virtual_offset: u64,
    size: u64,
    kind: ChunkKind,
}

struct Partition {
    length: u64,
    chunks: Vec<Chunk>,
}

fn build_partition(blob: &[u8], koly: Koly, file_len: u64) -> AResult<Partition> {
    if blob.len() < MISH_HEADER_SIZE || &blob[0..4] != b"mish" {
        return bad();
    }
    let sector_count = be_u64(&blob[16..24]);
    let length = sector_count
        .checked_mul(512)
        .ok_or_else(|| ArchiveError::unsupported("archive.could_not_read_the_archive_contents"))?;
    if length == 0 {
        return bad();
    }
    let count = (blob.len() - MISH_HEADER_SIZE) / CHUNK_ENTRY_SIZE;
    let mut chunks = Vec::new();
    for index in 0..count {
        let start = MISH_HEADER_SIZE + index * CHUNK_ENTRY_SIZE;
        let entry = &blob[start..start + CHUNK_ENTRY_SIZE];
        let kind_code = be_u32(&entry[0..4]);
        if kind_code == 0xffff_ffff {
            break;
        }
        if kind_code == 0x7fff_fffe {
            continue;
        }
        let sector = be_u64(&entry[8..16]);
        let sectors = be_u64(&entry[16..24]);
        let compressed_offset = be_u64(&entry[24..32]);
        let compressed_length = be_u64(&entry[32..40]);
        if sectors == 0 {
            continue;
        }
        let virtual_offset = sector.checked_mul(512).ok_or_else(|| {
            ArchiveError::unsupported("archive.could_not_read_the_archive_contents")
        })?;
        let size = sectors.checked_mul(512).ok_or_else(|| {
            ArchiveError::unsupported("archive.could_not_read_the_archive_contents")
        })?;
        if size > MAX_CHUNK_SIZE {
            return bad();
        }
        let kind = match kind_code {
            0 | 2 => ChunkKind::Zero,
            1 => {
                let offset = koly
                    .data_fork_offset
                    .checked_add(compressed_offset)
                    .ok_or_else(|| {
                        ArchiveError::unsupported("archive.could_not_read_the_archive_contents")
                    })?;
                if offset
                    .checked_add(compressed_length)
                    .is_none_or(|end| end > file_len)
                {
                    return bad();
                }
                ChunkKind::Copy {
                    offset,
                    length: compressed_length,
                }
            }
            0x8000_0005 => {
                let offset = koly
                    .data_fork_offset
                    .checked_add(compressed_offset)
                    .ok_or_else(|| {
                        ArchiveError::unsupported("archive.could_not_read_the_archive_contents")
                    })?;
                if offset
                    .checked_add(compressed_length)
                    .is_none_or(|end| end > file_len)
                {
                    return bad();
                }
                ChunkKind::Zlib {
                    offset,
                    length: compressed_length,
                }
            }
            0x8000_0006 => {
                let offset = koly
                    .data_fork_offset
                    .checked_add(compressed_offset)
                    .ok_or_else(|| {
                        ArchiveError::unsupported("archive.could_not_read_the_archive_contents")
                    })?;
                if offset
                    .checked_add(compressed_length)
                    .is_none_or(|end| end > file_len)
                {
                    return bad();
                }
                ChunkKind::Bzip2 {
                    offset,
                    length: compressed_length,
                }
            }
            _ => return bad(),
        };
        chunks.push(Chunk {
            virtual_offset,
            size,
            kind,
        });
    }
    if chunks.is_empty() {
        return bad();
    }
    chunks.sort_by_key(|chunk| chunk.virtual_offset);
    Ok(Partition { length, chunks })
}

struct DmgReader {
    file: File,
    file_len: u64,
    partition: Partition,
    length: u64,
    position: u64,
    cache: Vec<(usize, Vec<u8>)>,
}

impl DmgReader {
    fn new(path: &str, partition: Partition) -> AResult<Self> {
        let file = File::open(path).map_err(archive_io_error)?;
        let file_len = file.metadata().map_err(archive_io_error)?.len();
        let length = partition.length;
        Ok(Self {
            file,
            file_len,
            partition,
            length,
            position: 0,
            cache: Vec::new(),
        })
    }

    fn locate_chunk(&self, offset: u64) -> Option<usize> {
        let index = self
            .partition
            .chunks
            .partition_point(|chunk| chunk.virtual_offset <= offset);
        let previous = index.checked_sub(1)?;
        let chunk = &self.partition.chunks[previous];
        (offset < chunk.virtual_offset.saturating_add(chunk.size)).then_some(previous)
    }

    fn next_chunk_offset(&self, offset: u64) -> u64 {
        let index = self
            .partition
            .chunks
            .partition_point(|chunk| chunk.virtual_offset <= offset);
        self.partition
            .chunks
            .get(index)
            .map(|chunk| chunk.virtual_offset)
            .unwrap_or(self.length)
    }

    fn read_source(&mut self, offset: u64, length: u64) -> AResult<Vec<u8>> {
        let length = usize::try_from(length).map_err(|_| {
            ArchiveError::unsupported("archive.could_not_read_the_archive_contents")
        })?;
        if offset
            .checked_add(length as u64)
            .is_none_or(|end| end > self.file_len)
        {
            return bad();
        }
        self.file
            .seek(SeekFrom::Start(offset))
            .map_err(archive_io_error)?;
        let mut data = vec![0u8; length];
        self.file.read_exact(&mut data).map_err(archive_io_error)?;
        Ok(data)
    }

    fn load_chunk(&mut self, index: usize) -> AResult<()> {
        if let Some(position) = self.cache.iter().position(|(cached, _)| *cached == index) {
            let item = self.cache.remove(position);
            self.cache.insert(0, item);
            return Ok(());
        }
        let chunk = self.partition.chunks[index].clone();
        let expected = usize::try_from(chunk.size).map_err(|_| {
            ArchiveError::unsupported("archive.could_not_read_the_archive_contents")
        })?;
        let data = match chunk.kind {
            ChunkKind::Zero => vec![0u8; expected],
            ChunkKind::Copy { offset, length } => {
                let mut raw = self.read_source(offset, length)?;
                if raw.len() < expected {
                    raw.resize(expected, 0);
                }
                raw.truncate(expected);
                raw
            }
            ChunkKind::Zlib { offset, length } => {
                let raw = self.read_source(offset, length)?;
                let decoder = flate2::read::ZlibDecoder::new(raw.as_slice());
                let mut limited = decoder.take(expected as u64 + 1);
                let mut output = Vec::with_capacity(expected);
                limited.read_to_end(&mut output).map_err(|_| {
                    ArchiveError::unsupported("archive.could_not_read_the_archive_contents")
                })?;
                if output.len() != expected {
                    return bad();
                }
                output
            }
            ChunkKind::Bzip2 { offset, length } => {
                let raw = self.read_source(offset, length)?;
                let decoder = bzip2_turbo::Decoder::new(raw.as_slice());
                let mut limited = decoder.take(expected as u64 + 1);
                let mut output = Vec::with_capacity(expected);
                limited.read_to_end(&mut output).map_err(|_| {
                    ArchiveError::unsupported("archive.could_not_read_the_archive_contents")
                })?;
                if output.len() != expected {
                    return bad();
                }
                output
            }
        };
        self.cache.insert(0, (index, data));
        while self.cache.len() > 1 {
            let total: usize = self.cache.iter().map(|(_, data)| data.len()).sum();
            if total <= MAX_CACHE_BYTES {
                break;
            }
            self.cache.pop();
        }
        Ok(())
    }

    fn read_at_position(&mut self, position: u64, output: &mut [u8]) -> AResult<usize> {
        if output.is_empty() || position >= self.length {
            return Ok(0);
        }
        let wanted = output.len().min((self.length - position) as usize);
        let mut done = 0usize;
        while done < wanted {
            let current = position + done as u64;
            if let Some(index) = self.locate_chunk(current) {
                let chunk = self.partition.chunks[index].clone();
                let within = current - chunk.virtual_offset;
                let available = (chunk.size - within).min((wanted - done) as u64) as usize;
                match chunk.kind {
                    ChunkKind::Zero => {
                        output[done..done + available].fill(0);
                    }
                    _ => {
                        self.load_chunk(index)?;
                        let cache_position = self
                            .cache
                            .iter()
                            .position(|(cached, _)| *cached == index)
                            .ok_or_else(|| {
                                ArchiveError::unsupported(
                                    "archive.could_not_read_the_archive_contents",
                                )
                            })?;
                        let data = &self.cache[cache_position].1;
                        let start = usize::try_from(within).map_err(|_| {
                            ArchiveError::unsupported("archive.could_not_read_the_archive_contents")
                        })?;
                        output[done..done + available]
                            .copy_from_slice(&data[start..start + available]);
                    }
                }
                done += available;
            } else {
                let next = self.next_chunk_offset(current);
                let gap = next
                    .saturating_sub(current)
                    .min((wanted - done) as u64)
                    .max(1) as usize;
                output[done..done + gap.min(wanted - done)].fill(0);
                done += gap.min(wanted - done);
            }
        }
        Ok(done)
    }
}

impl Read for DmgReader {
    fn read(&mut self, buffer: &mut [u8]) -> std::io::Result<usize> {
        let count = self
            .read_at_position(self.position, buffer)
            .map_err(|error| std::io::Error::new(std::io::ErrorKind::InvalidData, error.message))?;
        self.position += count as u64;
        Ok(count)
    }
}

impl Seek for DmgReader {
    fn seek(&mut self, position: SeekFrom) -> std::io::Result<u64> {
        let target = match position {
            SeekFrom::Start(offset) => offset as i128,
            SeekFrom::Current(offset) => self.position as i128 + offset as i128,
            SeekFrom::End(offset) => self.length as i128 + offset as i128,
        };
        if target < 0 || target > u64::MAX as i128 {
            return Err(std::io::Error::new(
                std::io::ErrorKind::InvalidInput,
                "invalid seek position",
            ));
        }
        self.position = target as u64;
        Ok(self.position)
    }
}

fn open_hfs(path: &str, job: Option<&dyn Job>) -> AResult<DmgReader> {
    let (koly, file_len) = parse_koly(path)?;
    let mut file = File::open(path).map_err(archive_io_error)?;
    file.seek(SeekFrom::Start(koly.xml_offset))
        .map_err(archive_io_error)?;
    let xml_len = usize::try_from(koly.xml_length)
        .map_err(|_| ArchiveError::unsupported("archive.could_not_read_the_archive_contents"))?;
    let mut xml_bytes = vec![0u8; xml_len];
    file.read_exact(&mut xml_bytes).map_err(archive_io_error)?;
    let xml = String::from_utf8_lossy(&xml_bytes);
    let blobs = plist_blkx_blobs(&xml)?;
    let _ = koly.sector_count;
    for blob in blobs {
        if job.is_some_and(|job| job.is_cancelled()) {
            return cancelled();
        }
        let Ok(partition) = build_partition(&blob, koly, file_len) else {
            continue;
        };
        let mut reader = DmgReader::new(path, partition)?;
        if ::isomage::formats::hfsplus::detect(&mut reader).is_ok() {
            return Ok(reader);
        }
    }
    bad()
}

#[derive(Clone)]
struct HfsEntry {
    full_path: String,
    directory: bool,
    symlink: bool,
    size: u64,
    mode: u32,
    fork: Option<ForkData>,
}

struct HfsVolume {
    block_size: u64,
    entries: Vec<HfsEntry>,
}

#[derive(Clone, Copy)]
struct Segment {
    logical_start: u64,
    volume_offset: u64,
    length: u64,
}

fn fork_segments(fork: &ForkData, block_size: u64, volume_len: u64) -> AResult<Vec<Segment>> {
    if block_size == 0 {
        return bad();
    }
    let mut segments = Vec::new();
    let mut logical = 0u64;
    for (start_block, block_count) in fork.extents {
        if block_count == 0 {
            continue;
        }
        let length = u64::from(block_count)
            .checked_mul(block_size)
            .ok_or_else(|| {
                ArchiveError::unsupported("archive.could_not_read_the_archive_contents")
            })?;
        let volume_offset = u64::from(start_block)
            .checked_mul(block_size)
            .ok_or_else(|| {
                ArchiveError::unsupported("archive.could_not_read_the_archive_contents")
            })?;
        if volume_offset
            .checked_add(length)
            .is_none_or(|end| end > volume_len)
        {
            return bad();
        }
        segments.push(Segment {
            logical_start: logical,
            volume_offset,
            length,
        });
        logical = logical.checked_add(length).ok_or_else(|| {
            ArchiveError::unsupported("archive.could_not_read_the_archive_contents")
        })?;
    }
    Ok(segments)
}

fn read_segments(
    reader: &mut DmgReader,
    segments: &[Segment],
    offset: u64,
    output: &mut [u8],
) -> AResult<()> {
    let mut done = 0usize;
    while done < output.len() {
        let position = offset + done as u64;
        let Some(segment) = segments.iter().find(|segment| {
            position >= segment.logical_start && position < segment.logical_start + segment.length
        }) else {
            return bad();
        };
        let within = position - segment.logical_start;
        let want = ((segment.length - within).min((output.len() - done) as u64)) as usize;
        let count = reader.read_at_position(
            segment.volume_offset + within,
            &mut output[done..done + want],
        )?;
        if count == 0 {
            return bad();
        }
        done += count;
    }
    Ok(())
}

fn decode_utf16_be(bytes: &[u8]) -> String {
    let mut units = Vec::with_capacity(bytes.len() / 2);
    for chunk in bytes.chunks_exact(2) {
        let unit = u16::from_be_bytes([chunk[0], chunk[1]]);
        if unit == 0 {
            break;
        }
        units.push(unit);
    }
    String::from_utf16_lossy(&units)
}

struct DirRecord {
    parent: u32,
    name: String,
    cnid: u32,
}

struct FileRecord {
    parent: u32,
    name: String,
    size: u64,
    mode: u16,
    fork: ForkData,
}

fn fork_from_record(data: &[u8]) -> ForkData {
    let logical_size = be_u64(&data[0..8]);
    let total_blocks = be_u32(&data[12..16]);
    let mut extents = [(0u32, 0u32); 8];
    for (index, extent) in extents.iter_mut().enumerate() {
        let offset = 16 + index * 8;
        extent.0 = be_u32(&data[offset..offset + 4]);
        extent.1 = be_u32(&data[offset + 4..offset + 8]);
    }
    ForkData {
        logical_size,
        total_blocks,
        extents,
    }
}

fn catalog_records(
    reader: &mut DmgReader,
    header: &VolumeHeader,
    job: Option<&dyn Job>,
) -> AResult<(Vec<DirRecord>, Vec<FileRecord>)> {
    let block_size = u64::from(header.block_size);
    let catalog_segments = fork_segments(&header.cat_file, block_size, reader.length)?;
    if header.cat_file.logical_size < 120 {
        return bad();
    }
    let mut btree_header = [0u8; 120];
    read_segments(reader, &catalog_segments, 0, &mut btree_header)?;
    if btree_header[8] != 1 || be_u16(&btree_header[10..12]) < 1 {
        return bad();
    }
    let first_leaf = be_u32(&btree_header[14 + 10..14 + 14]);
    let node_size = usize::from(be_u16(&btree_header[14 + 18..14 + 20]));
    if node_size < 512 || node_size > 65536 || (node_size & (node_size - 1)) != 0 {
        return bad();
    }
    if header.cat_file.logical_size < node_size as u64 {
        return bad();
    }
    let mut dirs = Vec::new();
    let mut files = Vec::new();
    let max_nodes = u64::from(be_u32(&btree_header[14 + 6..14 + 10]))
        .max(header.cat_file.logical_size / node_size as u64)
        + 1;
    let mut node_index = first_leaf;
    let mut visited = 0u64;
    while node_index != 0 {
        if job.is_some_and(|job| job.is_cancelled()) {
            return cancelled();
        }
        visited += 1;
        if visited > max_nodes || visited > 1_000_000 {
            return bad();
        }
        let offset = u64::from(node_index)
            .checked_mul(node_size as u64)
            .ok_or_else(|| {
                ArchiveError::unsupported("archive.could_not_read_the_archive_contents")
            })?;
        if offset + node_size as u64 > header.cat_file.logical_size {
            return bad();
        }
        let mut node = vec![0u8; node_size];
        read_segments(reader, &catalog_segments, offset, &mut node)?;
        let next = be_u32(&node[0..4]);
        let kind = node[8];
        let record_count = usize::from(be_u16(&node[10..12]));
        if kind != 0xff {
            if next == 0 {
                break;
            }
            node_index = next;
            continue;
        }
        for index in 0..record_count {
            let table_offset = node_size.saturating_sub(2 * (index + 1));
            if table_offset + 2 > node_size {
                break;
            }
            let record_start = usize::from(be_u16(&node[table_offset..table_offset + 2]));
            if record_start < 14 || record_start >= node_size {
                continue;
            }
            let record = &node[record_start..];
            if record.len() < 8 {
                continue;
            }
            let key_length = usize::from(be_u16(&record[0..2]));
            if key_length < 6 || record.len() < 2 + key_length {
                continue;
            }
            let parent = be_u32(&record[2..6]);
            let name_length = usize::from(be_u16(&record[6..8]));
            let name_end = 8 + name_length * 2;
            if record.len() < name_end {
                continue;
            }
            let name = decode_utf16_be(&record[8..name_end]);
            let data_offset = (2 + key_length + 1) & !1;
            if record.len() < data_offset + 2 {
                continue;
            }
            let data = &record[data_offset..];
            let record_type = be_u16(&data[0..2]);
            match record_type {
                1 if data.len() >= 12 => {
                    dirs.push(DirRecord {
                        parent,
                        name,
                        cnid: be_u32(&data[8..12]),
                    });
                }
                2 if data.len() >= 168 => {
                    files.push(FileRecord {
                        parent,
                        name,
                        size: be_u64(&data[88..96]),
                        mode: be_u16(&data[42..44]),
                        fork: fork_from_record(&data[88..168]),
                    });
                }
                _ => {}
            }
        }
        if next == 0 {
            break;
        }
        node_index = next;
    }
    Ok((dirs, files))
}

fn safe_name(name: &str) -> Option<String> {
    if name.is_empty()
        || name == "."
        || name == ".."
        || name.contains('/')
        || name.contains('\\')
        || name.contains('\0')
    {
        None
    } else {
        Some(name.to_string())
    }
}

fn normalized_mode(mode: u16, directory: bool) -> u32 {
    let mut value = u32::from(mode);
    if value & 0o170000 == 0 {
        value |= if directory { 0o040000 } else { 0o100000 };
    }
    value
}

enum Child {
    Dir { name: String, cnid: u32 },
    File { name: String, index: usize },
}

#[allow(clippy::too_many_arguments)]
fn emit_children(
    parent: u32,
    prefix: &str,
    children: &HashMap<u32, Vec<Child>>,
    files: &[FileRecord],
    entries: &mut Vec<HfsEntry>,
    depth: u32,
    visited: &mut Vec<u32>,
) {
    if depth > 128 || visited.contains(&parent) {
        return;
    }
    let Some(items) = children.get(&parent) else {
        return;
    };
    visited.push(parent);
    let mut sorted: Vec<(String, bool, usize)> = Vec::new();
    for item in items {
        match item {
            Child::Dir { name, cnid } => {
                if let Some(safe) = safe_name(name) {
                    sorted.push((safe, true, *cnid as usize));
                }
            }
            Child::File { name, index } => {
                if let Some(safe) = safe_name(name) {
                    sorted.push((safe, false, *index));
                }
            }
        }
    }
    sorted.sort_by(|left, right| left.0.cmp(&right.0));
    for (name, directory, index) in sorted {
        let full_path = if prefix.is_empty() {
            name
        } else {
            format!("{prefix}/{name}")
        };
        if directory {
            let cnid = index as u32;
            entries.push(HfsEntry {
                full_path: full_path.clone(),
                directory: true,
                symlink: false,
                size: 0,
                mode: 0o040755,
                fork: None,
            });
            emit_children(
                cnid,
                &full_path,
                children,
                files,
                entries,
                depth + 1,
                visited,
            );
        } else {
            let file = &files[index];
            let mode = normalized_mode(file.mode, false);
            entries.push(HfsEntry {
                full_path,
                directory: false,
                symlink: mode & 0o170000 == 0o120000,
                size: file.size,
                mode,
                fork: Some(file.fork),
            });
        }
    }
    visited.pop();
}

fn parse_hfs(reader: &mut DmgReader, job: Option<&dyn Job>) -> AResult<HfsVolume> {
    let header =
        ::isomage::formats::hfsplus::parse_volume_header(reader).map_err(|error| match error {
            ::isomage::formats::hfsplus::Error::Io(io) => archive_io_error(io),
            _ => ArchiveError::unsupported("archive.could_not_read_the_archive_contents"),
        })?;
    let (dirs, files) = catalog_records(reader, &header, job)?;
    let mut children: HashMap<u32, Vec<Child>> = HashMap::new();
    for dir in dirs {
        children.entry(dir.parent).or_default().push(Child::Dir {
            name: dir.name,
            cnid: dir.cnid,
        });
    }
    for (index, file) in files.iter().enumerate() {
        children.entry(file.parent).or_default().push(Child::File {
            name: file.name.clone(),
            index,
        });
    }
    let mut entries = Vec::new();
    let mut visited = Vec::new();
    emit_children(2, "", &children, &files, &mut entries, 0, &mut visited);
    if entries.is_empty() {
        return bad();
    }
    Ok(HfsVolume {
        block_size: u64::from(header.block_size),
        entries,
    })
}

pub(super) fn list(path: &str, job: Option<&dyn Job>) -> AResult<Listing> {
    let mut reader = open_hfs(path, job)?;
    let volume = parse_hfs(&mut reader, job)?;
    let mut listing = Listing {
        source: path.to_string(),
        type_: "dmg".to_string(),
        method: "UDIF".to_string(),
        ..Default::default()
    };
    for entry in &volume.entries {
        if job.is_some_and(|job| job.is_cancelled()) {
            return cancelled();
        }
        let size = if entry.directory {
            0
        } else {
            i64::try_from(entry.size).unwrap_or(i64::MAX)
        };
        let mut item = describe(
            &entry.full_path,
            &entry.full_path,
            entry.directory,
            size,
            None,
        );
        if let Value::Object(ref mut map) = item {
            map.insert(
                "mode".to_string(),
                Value::String(mode_string_from_unix(entry.mode, entry.directory)),
            );
            map.insert("method".to_string(), Value::String("UDIF".to_string()));
        }
        listing.entries.push(item);
    }
    Ok(listing)
}

fn read_entry_bytes(
    reader: &mut DmgReader,
    block_size: u64,
    entry: &HfsEntry,
    job: Option<&dyn Job>,
) -> AResult<Vec<u8>> {
    let fork = entry
        .fork
        .ok_or_else(|| ArchiveError::unsupported("archive.could_not_read_the_archive_contents"))?;
    if entry.size > MAX_CHUNK_SIZE {
        return bad();
    }
    let segments = fork_segments(&fork, block_size, reader.length)?;
    let mut output = vec![0u8; entry.size as usize];
    let mut done = 0u64;
    let mut buffer = [0u8; 64 * 1024];
    for segment in segments {
        if done >= entry.size {
            break;
        }
        let take = segment.length.min(entry.size - done);
        let mut offset = 0u64;
        while offset < take {
            if job.is_some_and(|job| job.is_cancelled()) {
                return cancelled();
            }
            let want = (take - offset).min(buffer.len() as u64) as usize;
            let count =
                reader.read_at_position(segment.volume_offset + offset, &mut buffer[..want])?;
            if count == 0 {
                return bad();
            }
            output[done as usize..done as usize + count].copy_from_slice(&buffer[..count]);
            offset += count as u64;
            done += count as u64;
        }
    }
    if done < entry.size {
        return bad();
    }
    Ok(output)
}

fn copy_entry<W: Write + ?Sized>(
    reader: &mut DmgReader,
    block_size: u64,
    entry: &HfsEntry,
    writer: &mut W,
    job: Option<&dyn Job>,
) -> AResult<()> {
    let fork = entry
        .fork
        .ok_or_else(|| ArchiveError::unsupported("archive.could_not_read_the_archive_contents"))?;
    let segments = fork_segments(&fork, block_size, reader.length)?;
    let mut remaining = entry.size;
    let mut buffer = [0u8; 64 * 1024];
    for segment in segments {
        if remaining == 0 {
            break;
        }
        let take = segment.length.min(remaining);
        let mut offset = 0u64;
        while offset < take {
            if job.is_some_and(|job| job.is_cancelled()) {
                return cancelled();
            }
            let want = (take - offset).min(buffer.len() as u64) as usize;
            let count =
                reader.read_at_position(segment.volume_offset + offset, &mut buffer[..want])?;
            if count == 0 {
                return bad();
            }
            writer
                .write_all(&buffer[..count])
                .map_err(archive_io_error)?;
            if let Some(job) = job {
                job.add_done(count as i64);
            }
            offset += count as u64;
            remaining -= count as u64;
        }
    }
    if remaining != 0 {
        return bad();
    }
    Ok(())
}

pub(super) fn extract(
    listing: &Listing,
    items: &[Value],
    destination: &str,
    job: Option<&dyn Job>,
) -> AResult<()> {
    let mut reader = open_hfs(&listing.source, job)?;
    let volume = parse_hfs(&mut reader, job)?;
    let mut selection = Selection::new(items);
    let single = items.len() == 1 && !item_is_dir(&items[0]);
    for entry in &volume.entries {
        if job.is_some_and(|job| job.is_cancelled()) {
            return cancelled();
        }
        if !selection.mark(&entry.full_path) {
            continue;
        }
        let output = target_path(destination, &entry.full_path)?;
        if entry.directory {
            fs::create_dir_all(&output).map_err(archive_io_error)?;
        } else if entry.symlink {
            if let Some(parent) = Path::new(&output).parent() {
                if !parent.as_os_str().is_empty() {
                    fs::create_dir_all(parent).map_err(archive_io_error)?;
                }
            }
            let target = read_entry_bytes(&mut reader, volume.block_size, entry, job)?;
            let target = String::from_utf8_lossy(&target).into_owned();
            #[cfg(unix)]
            {
                if fs::symlink_metadata(&output).is_ok() {
                    let _ = fs::remove_file(&output);
                }
                std::os::unix::fs::symlink(&target, &output).map_err(archive_io_error)?;
            }
            #[cfg(not(unix))]
            {
                let _ = target;
                return fail("archive.this_archive_item_is_not_a_regular_file");
            }
        } else {
            if let Some(job) = job {
                job.set_label(&entry.full_path);
            }
            write_file(&output, |inner| {
                copy_entry(&mut reader, volume.block_size, entry, inner, job)
            })?;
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
