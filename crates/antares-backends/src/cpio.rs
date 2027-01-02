//! CPIO archives: SVR4 "newc" (with and without CRC), POSIX "odc", and the
//! old binary variants.
use super::*;

pub struct Cpio;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Format {
    Newc,
    Crc,
    Odc,
    Binary { little_endian: bool },
}

fn ascii_format(header: &[u8]) -> Option<Format> {
    match header.get(..6)? {
        b"070701" => Some(Format::Newc),
        b"070702" => Some(Format::Crc),
        b"070707" => Some(Format::Odc),
        _ => None,
    }
}

fn binary_format(header: &[u8]) -> Option<Format> {
    let magic = header.get(..2)?;
    let big = u16::from_be_bytes([magic[0], magic[1]]);
    if big == 0o070707 {
        return Some(Format::Binary {
            little_endian: false,
        });
    }
    let little = u16::from_le_bytes([magic[0], magic[1]]);
    if little == 0o070707 {
        return Some(Format::Binary {
            little_endian: true,
        });
    }
    None
}

fn detect_format(header: &[u8]) -> Option<Format> {
    ascii_format(header).or_else(|| binary_format(header))
}

fn parse_hex(field: &[u8]) -> Option<u64> {
    let text = std::str::from_utf8(field).ok()?;
    let trimmed = text.trim_matches(|character| character == '\0' || character == ' ');
    if trimmed.is_empty() {
        return Some(0);
    }
    u64::from_str_radix(trimmed, 16).ok()
}

fn parse_octal(field: &[u8]) -> Option<u64> {
    let text = std::str::from_utf8(field).ok()?;
    let trimmed = text.trim_matches(|character| character == '\0' || character == ' ');
    if trimmed.is_empty() {
        return Some(0);
    }
    u64::from_str_radix(trimmed, 8).ok()
}

fn read_u16(bytes: &[u8], offset: usize, little_endian: bool) -> Option<u32> {
    let slice = bytes.get(offset..offset + 2)?;
    let value = [slice[0], slice[1]];
    Some(u32::from(if little_endian {
        u16::from_le_bytes(value)
    } else {
        u16::from_be_bytes(value)
    }))
}

fn read_u32(bytes: &[u8], offset: usize, little_endian: bool) -> Option<u32> {
    // Old binary CPIO stores 32-bit values as two 16-bit words, most
    // significant word first, each word in the archive byte order.
    let high = read_u16(bytes, offset, little_endian)?;
    let low = read_u16(bytes, offset + 2, little_endian)?;
    Some((high << 16) | low)
}

fn iso_from_secs(secs: i64) -> Option<String> {
    use chrono::{Local, SecondsFormat, TimeZone};
    let result = Local.timestamp_opt(secs, 0);
    result
        .single()
        .or_else(|| result.earliest())
        .map(|datetime| datetime.to_rfc3339_opts(SecondsFormat::Millis, false))
}

fn bad<T>() -> AResult<T> {
    Err(ArchiveError::unsupported(
        "archive.could_not_read_the_archive_contents",
    ))
}

#[derive(Clone, Debug)]
struct CpioEntry {
    full_path: String,
    stored_path: String,
    mode: u32,
    uid: u32,
    gid: u32,
    mtime: i64,
    size: u64,
    data: std::ops::Range<usize>,
}

struct CpioArchive {
    entries: Vec<CpioEntry>,
    data: Vec<u8>,
}

impl CpioArchive {
    fn load(path: &str, job: Option<&dyn Job>) -> AResult<Self> {
        let data = fs::read(path).map_err(archive_io_error)?;
        if detect_format(&data).is_none() {
            return bad();
        }
        let mut entries = Vec::new();
        let mut position = 0usize;
        loop {
            if job.is_some_and(|job| job.is_cancelled()) {
                return cancelled();
            }
            if position >= data.len() {
                break;
            }
            let Some(format) = detect_format(&data[position..]) else {
                if data[position..].iter().all(|byte| *byte == 0) {
                    break;
                }
                return bad();
            };
            let (stored_name, mode, uid, gid, mtime, size, data_start, next) =
                parse_header(&data, position, format)?;
            position = next;
            if stored_name == "TRAILER!!!" {
                break;
            }
            let full_path = normalize(&stored_name);
            if full_path.is_empty() {
                continue;
            }
            entries.push(CpioEntry {
                full_path,
                stored_path: stored_name,
                mode,
                uid,
                gid,
                mtime,
                size,
                data: data_start..data_start + size as usize,
            });
        }
        Ok(Self { entries, data })
    }
}

type ParsedHeader = (String, u32, u32, u32, i64, u64, usize, usize);

fn checked_add(position: usize, amount: usize, total: usize) -> AResult<usize> {
    let result = position
        .checked_add(amount)
        .ok_or_else(|| ArchiveError::unsupported("archive.could_not_read_the_archive_contents"))?;
    if result > total {
        return bad();
    }
    Ok(result)
}

fn align(position: usize, boundary: usize) -> usize {
    (boundary - (position % boundary)) % boundary
}

fn parse_header(
    data: &[u8],
    position: usize,
    format: Format,
) -> AResult<ParsedHeader> {
    match format {
        Format::Newc | Format::Crc => {
            let header = data.get(position..checked_add(position, 110, data.len())?)
                .ok_or_else(|| ArchiveError::unsupported("archive.could_not_read_the_archive_contents"))?;
            let ino = parse_hex(&header[6..14]);
            let mode = parse_hex(&header[14..22]);
            let uid = parse_hex(&header[22..30]);
            let gid = parse_hex(&header[30..38]);
            let mtime = parse_hex(&header[46..54]);
            let size = parse_hex(&header[54..62]);
            let namesize = parse_hex(&header[94..102]);
            let (Some(_ino), Some(mode), Some(uid), Some(gid), Some(mtime), Some(size), Some(namesize)) =
                (ino, mode, uid, gid, mtime, size, namesize)
            else {
                return bad();
            };
            if namesize == 0 || namesize > 1024 * 1024 || size > usize::MAX as u64 {
                return bad();
            }
            let name_start = checked_add(position, 110, data.len())?;
            let name_end = checked_add(name_start, namesize as usize, data.len())?;
            let name = cpio_name(&data[name_start..name_end]);
            let mut next = name_end
                .checked_add(align(name_end, 4))
                .ok_or_else(|| ArchiveError::unsupported("archive.could_not_read_the_archive_contents"))?;
            let data_start = next;
            let data_end = checked_add(data_start, size as usize, data.len())?;
            next = data_end
                .checked_add(align(size as usize, 4))
                .ok_or_else(|| ArchiveError::unsupported("archive.could_not_read_the_archive_contents"))?;
            if next > data.len() {
                return bad();
            }
            Ok((
                name,
                mode as u32,
                uid as u32,
                gid as u32,
                mtime as i64,
                size,
                data_start,
                next,
            ))
        }
        Format::Odc => {
            let header = data.get(position..checked_add(position, 76, data.len())?)
                .ok_or_else(|| ArchiveError::unsupported("archive.could_not_read_the_archive_contents"))?;
            let mode = parse_octal(&header[18..24]);
            let uid = parse_octal(&header[24..30]);
            let gid = parse_octal(&header[30..36]);
            let mtime = parse_octal(&header[48..59]);
            let namesize = parse_octal(&header[59..65]);
            let size = parse_octal(&header[65..76]);
            let (Some(mode), Some(uid), Some(gid), Some(mtime), Some(namesize), Some(size)) =
                (mode, uid, gid, mtime, namesize, size)
            else {
                return bad();
            };
            if namesize == 0 || namesize > 1024 * 1024 || size > usize::MAX as u64 {
                return bad();
            }
            let name_start = checked_add(position, 76, data.len())?;
            let name_end = checked_add(name_start, namesize as usize, data.len())?;
            let name = cpio_name(&data[name_start..name_end]);
            let data_start = name_end;
            let data_end = checked_add(data_start, size as usize, data.len())?;
            Ok((
                name,
                mode as u32,
                uid as u32,
                gid as u32,
                mtime as i64,
                size,
                data_start,
                data_end,
            ))
        }
        Format::Binary { little_endian } => {
            let header = data.get(position..checked_add(position, 26, data.len())?)
                .ok_or_else(|| ArchiveError::unsupported("archive.could_not_read_the_archive_contents"))?;
            let mode = read_u16(header, 6, little_endian);
            let uid = read_u16(header, 8, little_endian);
            let gid = read_u16(header, 10, little_endian);
            let mtime = read_u32(header, 16, little_endian);
            let namesize = read_u16(header, 20, little_endian);
            let size = read_u32(header, 22, little_endian);
            let (Some(mode), Some(uid), Some(gid), Some(mtime), Some(namesize), Some(size)) =
                (mode, uid, gid, mtime, namesize, size)
            else {
                return bad();
            };
            if namesize == 0 || namesize > 65535 {
                return bad();
            }
            let name_start = checked_add(position, 26, data.len())?;
            let name_end = checked_add(name_start, namesize as usize, data.len())?;
            let name = cpio_name(&data[name_start..name_end]);
            let data_start = name_end
                .checked_add(align(name_end, 2))
                .ok_or_else(|| ArchiveError::unsupported("archive.could_not_read_the_archive_contents"))?;
            let data_end = checked_add(data_start, size as usize, data.len())?;
            let next = data_end
                .checked_add(align(data_end, 2))
                .ok_or_else(|| ArchiveError::unsupported("archive.could_not_read_the_archive_contents"))?;
            if next > data.len() {
                return bad();
            }
            Ok((
                name,
                mode,
                uid,
                gid,
                mtime as i64,
                u64::from(size),
                data_start,
                next,
            ))
        }
    }
}

fn cpio_name(bytes: &[u8]) -> String {
    let end = bytes
        .iter()
        .position(|byte| *byte == 0)
        .unwrap_or(bytes.len());
    String::from_utf8_lossy(&bytes[..end]).into_owned()
}

fn file_type(mode: u32) -> u32 {
    mode & 0o170000
}

fn entry_owner(id: u32) -> String {
    if id == 0 {
        "root".to_string()
    } else {
        id.to_string()
    }
}

fn url_target(data: &[u8]) -> String {
    cpio_name(data)
}

impl Backend for Cpio {
    fn accepts(&self, header: &[u8], multipart: bool) -> bool {
        !multipart && detect_format(header).is_some()
    }

    fn list(&self, path: &str, _: &str, job: Option<&dyn Job>) -> AResult<Listing> {
        let archive = CpioArchive::load(path, job)?;
        let mut listing = Listing {
            source: path.to_string(),
            type_: "cpio".to_string(),
            method: "Store".to_string(),
            ..Default::default()
        };
        for entry in &archive.entries {
            let directory = file_type(entry.mode) == 0o040000;
            let size = i64::try_from(entry.size).unwrap_or(i64::MAX);
            let mut item = describe(
                &entry.full_path,
                &entry.stored_path,
                directory,
                size,
                iso_from_secs(entry.mtime),
            );
            if let Value::Object(ref mut map) = item {
                map.insert("method".to_string(), Value::String("Store".to_string()));
                map.insert("packedSize".to_string(), json!(size));
                map.insert(
                    "mode".to_string(),
                    Value::String(mode_string_from_unix(entry.mode, directory)),
                );
                map.insert("owner".to_string(), Value::String(entry_owner(entry.uid)));
                map.insert("group".to_string(), Value::String(entry_owner(entry.gid)));
                if file_type(entry.mode) == 0o120000 {
                    let target = url_target(&archive.data[entry.data.clone()]);
                    map.insert("linkTarget".to_string(), Value::String(target));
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
        job: Option<&dyn Job>,
    ) -> AResult<()> {
        let archive = CpioArchive::load(&listing.source, job)?;
        let mut selection = Selection::new(items);
        let single = items.len() == 1 && !item_is_dir(&items[0]);
        for entry in &archive.entries {
            if job.is_some_and(|job| job.is_cancelled()) {
                return cancelled();
            }
            if !selection.mark(&entry.full_path) {
                continue;
            }
            if let Some(job) = job {
                job.set_label(&entry.full_path);
            }
            let output = target_path(destination, &entry.full_path)?;
            let data = &archive.data[entry.data.clone()];
            match file_type(entry.mode) {
                0o040000 => {
                    fs::create_dir_all(&output).map_err(archive_io_error)?;
                }
                0o120000 => {
                    if let Some(parent) = Path::new(&output).parent() {
                        if !parent.as_os_str().is_empty() {
                            fs::create_dir_all(parent).map_err(archive_io_error)?;
                        }
                    }
                    let target = url_target(data);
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
                }
                0 | 0o100000 => {
                    write_file(&output, |inner| {
                        let mut offset = 0usize;
                        while offset < data.len() {
                            if job.is_some_and(|job| job.is_cancelled()) {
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
                _ => {
                    if single {
                        return fail("archive.this_archive_item_is_not_a_regular_file");
                    }
                }
            }
            if single {
                break;
            }
        }
        if job.is_some_and(|job| job.is_cancelled()) {
            return cancelled();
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
    fn detects_all_cpio_magics() {
        assert_eq!(ascii_format(b"070701"), Some(Format::Newc));
        assert_eq!(ascii_format(b"070702"), Some(Format::Crc));
        assert_eq!(ascii_format(b"070707"), Some(Format::Odc));
        assert_eq!(
            binary_format(&[0x71, 0xc7]),
            Some(Format::Binary {
                little_endian: false
            })
        );
        assert_eq!(
            binary_format(&[0xc7, 0x71]),
            Some(Format::Binary {
                little_endian: true
            })
        );
    }
}
