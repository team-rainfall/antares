//! Pure Rust decoders for the LZOP and LRZIP compression containers.
//!
//! LZOP files are handled by the `lzop` module of the `rust-lzo1x` crate.
//! LRZIP files are decoded here: the rzip token streams, the block framing,
//! and the LZMA/LZO/bzip2/zlib payloads. Data is reconstructed in memory,
//! which matches the read-only tar pipeline that consumes it.
use super::*;
use std::io::{Cursor, Read, Write};

const LZOP_MAGIC: [u8; 9] = [0x89, b'L', b'Z', b'O', 0x00, 0x0d, 0x0a, 0x1a, 0x0a];
const LRZIP_MAGIC: &[u8] = b"LRZI";

const CTYPE_NONE: u8 = 3;
const CTYPE_BZIP2: u8 = 4;
const CTYPE_LZO: u8 = 5;
const CTYPE_LZMA: u8 = 6;
const CTYPE_GZIP: u8 = 7;
const CTYPE_LZMA_BCJ: u8 = 9;
const CTYPE_LZMA_BCJ_ARM64: u8 = 10;
const CTYPE_LZMA_DELTA1: u8 = 11;
const CTYPE_LZMA_DELTA4: u8 = 14;

pub fn is_lzop(header: &[u8]) -> bool {
    header.starts_with(&LZOP_MAGIC)
}

pub fn is_lrzip(header: &[u8]) -> bool {
    header.starts_with(LRZIP_MAGIC)
}

fn bad<T>() -> AResult<T> {
    Err(ArchiveError::unsupported(
        "archive.could_not_read_the_archive_contents",
    ))
}

fn unsupported_error(message: impl Into<String>) -> ArchiveError {
    ArchiveError::unsupported(message)
}

fn io_error(error: std::io::Error) -> ArchiveError {
    if error.to_string() == "main.operation_canceled" {
        ArchiveError::cancelled()
    } else {
        ArchiveError::new(error.to_string())
    }
}

fn lzop_error(error: lzo1x::lzop::FileError) -> ArchiveError {
    match error {
        lzo1x::lzop::FileError::Io(error) => {
            if error.to_string() == "main.operation_canceled" {
                ArchiveError::cancelled()
            } else {
                ArchiveError::new(error.to_string())
            }
        }
        lzo1x::lzop::FileError::NotLzo => unsupported_error(
            "archive.could_not_read_the_archive_contents",
        ),
        other => ArchiveError::new(other.to_string()),
    }
}

struct JobWriter<'a> {
    out: &'a mut Vec<u8>,
    job: Option<&'a dyn Job>,
}

impl Write for JobWriter<'_> {
    fn write(&mut self, buffer: &[u8]) -> std::io::Result<usize> {
        if self.job.is_some_and(|job| job.is_cancelled()) {
            return Err(std::io::Error::new(
                std::io::ErrorKind::Other,
                "main.operation_canceled",
            ));
        }
        self.out.extend_from_slice(buffer);
        Ok(buffer.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

/// Decompress an LZOP stream (the `.tzo` / `.tar.lzo` container).
pub fn decompress_lzop(data: &[u8], job: Option<&dyn Job>) -> AResult<Vec<u8>> {
    if !is_lzop(data) {
        return bad();
    }
    let mut cursor = Cursor::new(data);
    let header = lzo1x::lzop::read_header(&mut cursor).map_err(lzop_error)?;
    let mut out = Vec::new();
    {
        let mut writer = JobWriter {
            out: &mut out,
            job,
        };
        lzo1x::lzop::decompress(&mut cursor, &mut writer, &header).map_err(lzop_error)?;
    }
    Ok(out)
}

fn read_width(data: &[u8], offset: usize, width: usize) -> AResult<u64> {
    if width == 0 || width > 8 {
        return bad();
    }
    let slice = data
        .get(offset..offset.checked_add(width).ok_or_else(|| unsupported_error("archive.could_not_read_the_archive_contents"))?)
        .ok_or_else(|| unsupported_error("archive.could_not_read_the_archive_contents"))?;
    let mut value = 0u64;
    for (index, byte) in slice.iter().enumerate() {
        value |= u64::from(*byte) << (index * 8);
    }
    Ok(value)
}

struct Lrzip<'a> {
    data: &'a [u8],
    minor: u8,
    expected_size: u64,
    lzma_properties: [u8; 5],
}

impl<'a> Lrzip<'a> {
    fn parse(data: &'a [u8]) -> AResult<Self> {
        if data.len() < 24 || !is_lrzip(data) {
            return bad();
        }
        let major = data[4];
        let minor = data[5];
        if major != 0 {
            return Err(unsupported_error("archive.could_not_read_the_archive_contents"));
        }
        let expected_size = if minor < 4 {
            let high = u32::from_be_bytes([data[6], data[7], data[8], data[9]]) as u64;
            let low = u32::from_be_bytes([data[10], data[11], data[12], data[13]]) as u64;
            high | (low << 32)
        } else {
            u64::from_le_bytes([
                data[6], data[7], data[8], data[9], data[10], data[11], data[12], data[13],
            ])
        };
        if data[22] != 0 {
            // Encrypted archives require a password; this backend is read-only
            // and does not attempt decryption.
            return Err(unsupported_error("archive.the_correct_archive_password_is_required"));
        }
        if minor > 7 {
            return Err(unsupported_error("archive.could_not_read_the_archive_contents"));
        }
        if minor >= 7 && data[14] != 0 {
            // Streaming mode B uses LRZC block framing; regular files do not.
            return Err(unsupported_error("archive.could_not_read_the_archive_contents"));
        }
        let mut lzma_properties = [0u8; 5];
        if data[16] != 0 {
            lzma_properties.copy_from_slice(&data[16..21]);
        } else {
            lzma_properties[0] = 93;
        }
        Ok(Self {
            data,
            minor,
            expected_size,
            lzma_properties,
        })
    }

    fn decode(&self, job: Option<&dyn Job>) -> AResult<Vec<u8>> {
        let data = self.data;
        let mut position = 24usize;
        let capacity = usize::try_from(self.expected_size)
            .ok()
            .filter(|size| *size <= 256 * 1024 * 1024)
            .unwrap_or(0);
        let mut out: Vec<u8> = Vec::with_capacity(capacity);
        let mut eof = self.minor < 6;
        let mut chunks = 0usize;
        loop {
            chunks += 1;
            if chunks > 1_000_000 {
                return bad();
            }
            if position >= data.len() {
                if self.expected_size > 0 && out.len() as u64 >= self.expected_size {
                    break;
                }
                if self.expected_size == 0 && eof {
                    break;
                }
                return bad();
            }
            if job.is_some_and(|job| job.is_cancelled()) {
                return cancelled();
            }

            let chunk_bytes = match self.minor {
                0..=3 => 4usize,
                4 => 8usize,
                _ => {
                    let byte = *data
                        .get(position)
                        .ok_or_else(|| unsupported_error("archive.could_not_read_the_archive_contents"))?;
                    position += 1;
                    if !(1..=8).contains(&byte) {
                        return bad();
                    }
                    usize::from(byte)
                }
            };
            if self.minor >= 7 {
                let filter = *data
                    .get(position)
                    .ok_or_else(|| unsupported_error("archive.could_not_read_the_archive_contents"))?;
                position += 1;
                if filter != 0 {
                    return Err(unsupported_error(
                        "archive.could_not_read_the_archive_contents",
                    ));
                }
            }
            if self.minor >= 6 {
                let flag = *data
                    .get(position)
                    .ok_or_else(|| unsupported_error("archive.could_not_read_the_archive_contents"))?;
                position += 1;
                if flag > 1 {
                    return bad();
                }
                eof = flag == 1;
                let chunk_size = read_width(data, position, chunk_bytes)?;
                let _ = chunk_size;
                position = position
                    .checked_add(chunk_bytes)
                    .ok_or_else(|| unsupported_error("archive.could_not_read_the_archive_contents"))?;
                if position > data.len() {
                    return bad();
                }
            }

            let header_width = match self.minor {
                0..=3 => 4usize,
                4..=5 => 8usize,
                _ => chunk_bytes,
            };
            let header_length = 1 + header_width * 3;
            let mut base = position;
            let mut cursor = position;
            let mut stream_heads = [0u64; 2];
            let mut stream = 0usize;
            while stream < 2 {
                if cursor + header_length > data.len() {
                    return bad();
                }
                let ctype = data[cursor];
                let first = read_width(data, cursor + 1, header_width)?;
                let second = read_width(data, cursor + 1 + header_width, header_width)?;
                let last = read_width(data, cursor + 1 + header_width * 2, header_width)?;
                cursor += header_length;
                if stream == 0 && ctype == CTYPE_NONE && first == 0 && second == 0 && last == 0 {
                    // Compatibility with writers that emitted an extra empty
                    // stream header before the real initial headers.
                    base = cursor;
                    continue;
                }
                if ctype != CTYPE_NONE || first != 0 || second != 0 {
                    return bad();
                }
                stream_heads[stream] = last;
                stream += 1;
            }
            let mut max_end = cursor;

            let block_width = match self.minor {
                0..=3 => 4usize,
                4..=5 => 8usize,
                _ => chunk_bytes,
            };
            let block_header_length = 1 + block_width * 3;
            let mut streams: [Vec<u8>; 2] = [Vec::new(), Vec::new()];
            for (index, mut block_offset) in stream_heads.into_iter().enumerate() {
                let mut blocks = 0usize;
                while block_offset != 0 {
                    blocks += 1;
                    if blocks > 1_000_000 {
                        return bad();
                    }
                    if job.is_some_and(|job| job.is_cancelled()) {
                        return cancelled();
                    }
                    let absolute = base
                        .checked_add(block_offset as usize)
                        .ok_or_else(|| unsupported_error("archive.could_not_read_the_archive_contents"))?;
                    if absolute + block_header_length > data.len() {
                        return bad();
                    }
                    let ctype = data[absolute];
                    let c_len = read_width(data, absolute + 1, block_width)?;
                    let u_len = read_width(data, absolute + 1 + block_width, block_width)?;
                    let last = read_width(data, absolute + 1 + block_width * 2, block_width)?;
                    let payload_start = absolute + block_header_length;
                    if index == 1 && c_len == 0 && u_len == 0 && last == 0 {
                        max_end = max_end.max(payload_start);
                        break;
                    }
                    if c_len == 0 || u_len == 0 || c_len > usize::MAX as u64 || u_len > usize::MAX as u64 {
                        return bad();
                    }
                    let payload_end = payload_start
                        .checked_add(c_len as usize)
                        .ok_or_else(|| unsupported_error("archive.could_not_read_the_archive_contents"))?;
                    if payload_end > data.len() {
                        return bad();
                    }
                    let decoded = decompress_block(
                        ctype,
                        &data[payload_start..payload_end],
                        u_len as usize,
                        &self.lzma_properties,
                    )?;
                    if decoded.len() != u_len as usize {
                        return bad();
                    }
                    streams[index].extend_from_slice(&decoded);
                    max_end = max_end.max(payload_end);
                    if last == 0 {
                        break;
                    }
                    if last <= block_offset {
                        return bad();
                    }
                    block_offset = last;
                }
            }

            let token_width = if self.minor == 4 { 8usize } else { 2usize };
            let offset_width = chunk_bytes;
            let token_stream = &streams[0];
            let literal_stream = &streams[1];
            let mut token_position = 0usize;
            let mut literal_position = 0usize;
            loop {
                if token_position + 1 + token_width > token_stream.len() {
                    return bad();
                }
                let head = token_stream[token_position];
                let length = read_width(token_stream, token_position + 1, token_width)? as usize;
                token_position += 1 + token_width;
                if head == 0 && length == 0 {
                    break;
                }
                if head == 0 {
                    let end = literal_position
                        .checked_add(length)
                        .ok_or_else(|| unsupported_error("archive.could_not_read_the_archive_contents"))?;
                    if end > literal_stream.len() {
                        return bad();
                    }
                    out.extend_from_slice(&literal_stream[literal_position..end]);
                    literal_position = end;
                } else {
                    if token_position + offset_width > token_stream.len() {
                        return bad();
                    }
                    let offset = read_width(token_stream, token_position, offset_width)? as usize;
                    token_position += offset_width;
                    if offset == 0 || offset > out.len() {
                        return bad();
                    }
                    for _ in 0..length {
                        let byte = out[out.len() - offset];
                        out.push(byte);
                    }
                }
                if job.is_some_and(|job| job.is_cancelled()) {
                    return cancelled();
                }
            }
            position = max_end;
            let done = if self.expected_size > 0 {
                out.len() as u64 >= self.expected_size
            } else {
                eof
            };
            if done {
                break;
            }
        }
        if self.expected_size > 0 && out.len() as u64 != self.expected_size {
            return bad();
        }
        Ok(out)
    }
}

fn lzma_decompress(
    payload: &[u8],
    u_len: usize,
    properties: &[u8; 5],
) -> AResult<Vec<u8>> {
    use liblzma::stream::{Action, Filters, Status, Stream};
    let mut filters = Filters::new();
    filters
        .lzma1_properties(properties)
        .map_err(|_| ArchiveError::unsupported("archive.could_not_read_the_archive_contents"))?;
    let mut stream = Stream::new_raw_decoder(&filters)
        .map_err(|_| ArchiveError::unsupported("archive.could_not_read_the_archive_contents"))?;
    if u_len == 0 {
        return Ok(Vec::new());
    }
    let mut out = vec![0u8; u_len];
    let mut consumed = 0usize;
    let mut produced = 0usize;
    while produced < u_len {
        if consumed > payload.len() {
            return bad();
        }
        let before_in = stream.total_in();
        let before_out = stream.total_out();
        let status = stream
            .process(&payload[consumed..], &mut out[produced..], Action::Finish)
            .map_err(|_| ArchiveError::unsupported("archive.could_not_read_the_archive_contents"))?;
        let new_in = (stream.total_in() - before_in) as usize;
        let new_out = (stream.total_out() - before_out) as usize;
        consumed = consumed.saturating_add(new_in);
        produced = produced.saturating_add(new_out);
        if status == Status::StreamEnd {
            break;
        }
        if new_in == 0 && new_out == 0 {
            return bad();
        }
        if consumed > payload.len() {
            return bad();
        }
    }
    if produced != u_len {
        return bad();
    }
    Ok(out)
}

fn decompress_block(
    ctype: u8,
    payload: &[u8],
    u_len: usize,
    properties: &[u8; 5],
) -> AResult<Vec<u8>> {
    match ctype {
        CTYPE_NONE => {
            if payload.len() < u_len {
                return bad();
            }
            Ok(payload[..u_len].to_vec())
        }
        CTYPE_BZIP2 => {
            let mut decoder = bzip2_turbo::Decoder::new(payload);
            let mut out = Vec::new();
            decoder.read_to_end(&mut out).map_err(io_error)?;
            Ok(out)
        }
        CTYPE_LZO => lzo1x::decompress(payload, u_len)
            .map_err(|error| ArchiveError::new(error.to_string())),
        CTYPE_LZMA => lzma_decompress(payload, u_len, properties),
        CTYPE_GZIP => {
            let mut decoder = flate2::read::ZlibDecoder::new(payload);
            let mut out = Vec::new();
            decoder.read_to_end(&mut out).map_err(io_error)?;
            Ok(out)
        }
        CTYPE_LZMA_BCJ | CTYPE_LZMA_BCJ_ARM64 | CTYPE_LZMA_DELTA1..=CTYPE_LZMA_DELTA4 => {
            Err(unsupported_error(
                "archive.could_not_read_the_archive_contents",
            ))
        }
        _ => Err(unsupported_error(
            "archive.could_not_read_the_archive_contents",
        )),
    }
}

/// Decompress a regular (non-streaming, non-encrypted) LRZIP stream.
pub fn decompress_lrzip(data: &[u8], job: Option<&dyn Job>) -> AResult<Vec<u8>> {
    let archive = Lrzip::parse(data)?;
    archive.decode(job)
}
