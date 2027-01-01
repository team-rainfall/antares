//! ISO 9660 / UDF disc images, WIM image catalogs and Apple DMG images.
use super::dmg;
use super::*;
use ::isomage::TreeNode;

pub(super) struct Isomage;

fn unsupported<T>() -> AResult<T> {
    Err(ArchiveError::unsupported(
        "archive.could_not_read_the_archive_contents",
    ))
}

fn wim_magic(header: &[u8]) -> bool {
    header.starts_with(b"MSWIM\0\0\0")
}

fn volume_signature(path: &str) -> bool {
    let Ok(mut file) = File::open(path) else {
        return false;
    };
    if file.seek(SeekFrom::Start(16 * 2048)).is_err() {
        return false;
    }
    let mut signature = [0u8; 6];
    if file.read_exact(&mut signature).is_err() {
        return false;
    }
    matches!(
        &signature[1..6],
        b"CD001" | b"BEA01" | b"NSR02" | b"NSR03"
    )
}

fn is_iso_signature(path: &str) -> bool {
    let Ok(mut file) = File::open(path) else {
        return false;
    };
    if file.seek(SeekFrom::Start(16 * 2048)).is_err() {
        return false;
    }
    let mut signature = [0u8; 6];
    file.read_exact(&mut signature).is_ok() && &signature[1..6] == b"CD001"
}

fn has_udf_vrs(path: &str) -> bool {
    let Ok(mut file) = File::open(path) else {
        return false;
    };
    for sector in 16u64..48u64 {
        if file.seek(SeekFrom::Start(sector * 2048)).is_err() {
            return false;
        }
        let mut signature = [0u8; 6];
        if file.read_exact(&mut signature).is_err() {
            return false;
        }
        if &signature[1..6] == b"NSR02" || &signature[1..6] == b"NSR03" {
            return true;
        }
    }
    false
}

fn open_tree(path: &str, job: Option<&Job>) -> AResult<(String, TreeNode)> {
    if job.is_some_and(Job::is_cancelled) {
        return cancelled();
    }
    let mut file = File::open(path).map_err(archive_io_error)?;
    let mut header = [0u8; 8];
    let count = file.read(&mut header).map_err(archive_io_error)?;
    let is_wim = wim_magic(&header[..count]);
    if is_wim {
        file.seek(SeekFrom::Start(0)).map_err(archive_io_error)?;
        let tree = ::isomage::formats::wim::detect_and_parse(&mut file).map_err(|error| match error {
            ::isomage::formats::wim::Error::Io(io) => archive_io_error(io),
            _ => ArchiveError::unsupported("archive.could_not_read_the_archive_contents"),
        })?;
        return Ok(("wim".to_string(), tree));
    }
    file.seek(SeekFrom::Start(0)).map_err(archive_io_error)?;
    if has_udf_vrs(path) {
        if let Ok(tree) = ::isomage::udf::parse_udf(&mut file) {
            return Ok(("udf".to_string(), tree));
        }
        file.seek(SeekFrom::Start(0)).map_err(archive_io_error)?;
    }
    let type_ = if is_iso_signature(path) {
        "iso"
    } else {
        "udf"
    };
    let tree = ::isomage::detect_and_parse_filesystem(&mut file, path).map_err(|_| {
        ArchiveError::unsupported("archive.could_not_read_the_archive_contents")
    })?;
    Ok((type_.to_string(), tree))
}

fn collect_tree(
    node: &TreeNode,
    parent: &str,
    listing: &mut Listing,
    job: Option<&Job>,
) -> AResult<()> {
    for child in &node.children {
        if job.is_some_and(Job::is_cancelled) {
            return cancelled();
        }
        let name = child.name.replace('\\', "/");
        if name.is_empty()
            || name == "."
            || name == ".."
            || name.contains('/')
            || name.contains('\0')
        {
            continue;
        }
        let full_path = if parent.is_empty() {
            name
        } else {
            format!("{parent}/{name}")
        };
        let size = if child.is_directory {
            0
        } else {
            i64::try_from(child.size).unwrap_or(i64::MAX)
        };
        let mut item = describe(&full_path, &full_path, child.is_directory, size, None);
        if let Value::Object(ref mut map) = item {
            map.insert(
                "mode".to_string(),
                Value::String(mode_string_from_unix(
                    if child.is_directory { 0o040755 } else { 0o100644 },
                    child.is_directory,
                )),
            );
            map.insert("method".to_string(), Value::String("Store".to_string()));
        }
        listing.entries.push(item);
        if child.is_directory {
            collect_tree(child, &full_path, listing, job)?;
        }
    }
    Ok(())
}

fn extract_tree(
    file: &mut File,
    node: &TreeNode,
    parent: &str,
    destination: &str,
    selection: &mut Selection,
    job: Option<&Job>,
    single: bool,
) -> AResult<bool> {
    let mut extracted_one = false;
    for child in &node.children {
        if job.is_some_and(Job::is_cancelled) {
            return cancelled();
        }
        let name = child.name.replace('\\', "/");
        if name.is_empty()
            || name == "."
            || name == ".."
            || name.contains('/')
            || name.contains('\0')
        {
            continue;
        }
        let full_path = if parent.is_empty() {
            name
        } else {
            format!("{parent}/{name}")
        };
        let selected = selection.mark(&full_path);
        if child.is_directory {
            if selected {
                let output = target_path(destination, &full_path)?;
                fs::create_dir_all(&output).map_err(archive_io_error)?;
            }
            if extract_tree(
                file,
                child,
                &full_path,
                destination,
                selection,
                job,
                single,
            )? {
                extracted_one = true;
                if single {
                    return Ok(true);
                }
            }
            continue;
        }
        if !selected || child.file_location.is_none() {
            continue;
        }
        let output = target_path(destination, &full_path)?;
        if let Some(job) = job {
            job.set_label(&full_path);
        }
        let location = child.file_location.unwrap_or(0);
        let length = child.file_length.unwrap_or(child.size);
        file.seek(SeekFrom::Start(location)).map_err(archive_io_error)?;
        write_file(&output, |inner| {
            let mut remaining = length;
            let mut buffer = [0u8; 64 * 1024];
            while remaining > 0 {
                if job.is_some_and(Job::is_cancelled) {
                    return cancelled();
                }
                let want = remaining.min(buffer.len() as u64) as usize;
                file.read_exact(&mut buffer[..want]).map_err(|_| {
                    ArchiveError::new("archive.could_not_read_the_archive_contents")
                })?;
                inner.write_all(&buffer[..want]).map_err(archive_io_error)?;
                if let Some(job) = job {
                    job.add_done(want as i64);
                }
                remaining -= want as u64;
            }
            Ok(())
        })?;
        extracted_one = true;
        if single {
            return Ok(true);
        }
    }
    Ok(extracted_one)
}

impl Backend for Isomage {
    fn accepts(&self, header: &[u8], multipart: bool) -> bool {
        !multipart && wim_magic(header)
    }

    fn accepts_file(&self, path: &str, header: &[u8], multipart: bool) -> bool {
        if self.accepts(header, multipart) {
            return true;
        }
        if multipart {
            return false;
        }
        let lower = path.to_ascii_lowercase();
        if lower.ends_with(".iso") || lower.ends_with(".udf") {
            return true;
        }
        if dmg::is_dmg(path) {
            return true;
        }
        volume_signature(path)
    }

    fn list(&self, path: &str, _: &str, job: Option<&Job>) -> AResult<Listing> {
        if dmg::is_dmg(path) {
            return dmg::list(path, job);
        }
        let (type_, tree) = open_tree(path, job)?;
        let mut listing = Listing {
            source: path.to_string(),
            type_,
            backend: BackendKind::Isomage,
            method: "Store".to_string(),
            ..Default::default()
        };
        collect_tree(&tree, "", &mut listing, job)?;
        if listing.entries.is_empty() && tree.children.is_empty() {
            return unsupported();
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
        if listing.type_ == "dmg" {
            return dmg::extract(listing, items, destination, job);
        }
        let (_, tree) = open_tree(&listing.source, job)?;
        let mut selection = Selection::new(items);
        let single = items.len() == 1 && !item_is_dir(&items[0]);
        let mut file = File::open(&listing.source).map_err(archive_io_error)?;
        extract_tree(
            &mut file,
            &tree,
            "",
            destination,
            &mut selection,
            job,
            single,
        )?;
        if !selection.complete() {
            return fail("archive.the_selected_archive_item_could_not_be_found");
        }
        Ok(())
    }
}
