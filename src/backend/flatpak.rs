//! Flatpak single-file bundles. Flatpak bundles use an OSTree static delta,
//! so the installed `flatpak` and `ostree` tools are used to import the bundle
//! into a temporary local repository before listing or extracting its tree.
use super::*;
use std::ffi::OsString;

pub(super) struct Flatpak;

struct ImportedBundle {
    _temp: TempDir,
    repo: PathBuf,
    ref_name: String,
}

fn output_checked(mut command: Command, missing: &str, failure: &str) -> AResult<std::process::Output> {
    match command.output() {
        Ok(output) if output.status.success() => Ok(output),
        Ok(_) => fail(failure),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Err(ArchiveError::unavailable(missing)),
        Err(error) => Err(archive_io_error(error)),
    }
}

fn repo_arg(repo: &Path) -> OsString {
    let mut value = OsString::from("--repo=");
    value.push(repo.as_os_str());
    value
}

fn ostree_command(repo: &Path) -> Command {
    let mut command = Command::new("ostree");
    command.arg(repo_arg(repo));
    command
}

fn import_bundle(path: &str) -> AResult<ImportedBundle> {
    let temp = TempDir::create_temp("antares-flatpak-")?;
    let repo = temp.path().join("repo");
    let mut init = Command::new("ostree");
    init.arg("init")
        .arg("--repo")
        .arg(&repo)
        .arg("--mode=archive-z2");
    output_checked(
        init,
        "archive.flatpak_tools_unavailable",
        "archive.flatpak_could_not_be_opened",
    )?;
    let mut import = Command::new("flatpak");
    import
        .arg("build-import-bundle")
        .arg("--no-update-summary")
        .arg("--no-summary-index")
        .arg(&repo)
        .arg(path);
    output_checked(
        import,
        "archive.flatpak_tools_unavailable",
        "archive.flatpak_could_not_be_opened",
    )?;
    let mut refs_command = ostree_command(&repo);
    refs_command.arg("refs");
    let refs = output_checked(
        refs_command,
        "archive.flatpak_tools_unavailable",
        "archive.flatpak_could_not_be_opened",
    )?;
    let ref_name = String::from_utf8_lossy(&refs.stdout)
        .lines()
        .map(str::trim)
        .find(|line| !line.is_empty())
        .map(str::to_string)
        .ok_or_else(|| ArchiveError::new("archive.flatpak_could_not_be_opened"))?;
    Ok(ImportedBundle {
        _temp: temp,
        repo,
        ref_name,
    })
}

fn parse_ostree_line(line: &str) -> Option<Value> {
    let mut rest = line;
    let mut fields = [""; 4];
    for field in &mut fields {
        rest = rest.trim_start();
        if rest.is_empty() {
            return None;
        }
        let end = rest
            .find(char::is_whitespace)
            .unwrap_or(rest.len());
        *field = &rest[..end];
        rest = &rest[end..];
    }
    let mode_field = fields[0];
    let kind = mode_field.as_bytes().first().copied()? as char;
    let permissions = u32::from_str_radix(mode_field.get(1..)?, 8).unwrap_or(0);
    let path_and_target = rest.trim_start();
    if !path_and_target.starts_with('/') {
        return None;
    }
    let (stored, target) = match path_and_target.split_once(" -> ") {
        Some((path, target)) => (path, Some(target)),
        None => (path_and_target, None),
    };
    let full_path = normalize(stored);
    if full_path.is_empty() {
        return None;
    }
    let directory = kind == 'd';
    let symlink = kind == 'l';
    let size = fields[3].parse::<i64>().unwrap_or(0);
    let mut item = describe(&full_path, stored, directory, size, None);
    let mode = if symlink {
        mode_string_from_unix(0o120000 | permissions, false)
    } else {
        mode_string_from_unix(permissions, directory)
    };
    if let Value::Object(ref mut map) = item {
        map.insert("mode".to_string(), Value::String(mode));
        map.insert("owner".to_string(), Value::String(fields[1].to_string()));
        map.insert("group".to_string(), Value::String(fields[2].to_string()));
        map.insert("method".to_string(), Value::String("OSTree".to_string()));
        if let Some(target) = target {
            map.insert("linkTarget".to_string(), Value::String(target.to_string()));
        }
    }
    Some(item)
}

fn cat_file(imported: &ImportedBundle, full_path: &str, output: &str, job: Option<&Job>) -> AResult<()> {
    let target = Path::new(output);
    if let Some(parent) = target.parent() {
        if !parent.as_os_str().is_empty() {
            fs::create_dir_all(parent).map_err(archive_io_error)?;
        }
    }
    let temp = format!("{output}.antares-tmp-{}", unique_token());
    let mut out = File::create(&temp).map_err(archive_io_error)?;
    let mut command = ostree_command(&imported.repo);
    command
        .arg("cat")
        .arg(&imported.ref_name)
        .arg(format!("/{full_path}"))
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    let mut child = match command.spawn() {
        Ok(child) => child,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            let _ = fs::remove_file(&temp);
            return Err(ArchiveError::unavailable("archive.flatpak_tools_unavailable"));
        }
        Err(error) => {
            let _ = fs::remove_file(&temp);
            return Err(archive_io_error(error));
        }
    };
    let mut stdout = match child.stdout.take() {
        Some(stdout) => stdout,
        None => {
            let _ = child.kill();
            let _ = child.wait();
            let _ = fs::remove_file(&temp);
            return fail("archive.flatpak_could_not_be_opened");
        }
    };
    let result: AResult<()> = (|| {
        let mut buffer = [0u8; 64 * 1024];
        loop {
            if job.is_some_and(Job::is_cancelled) {
                return cancelled();
            }
            let count = stdout.read(&mut buffer).map_err(archive_io_error)?;
            if count == 0 {
                break;
            }
            out.write_all(&buffer[..count])
                .map_err(archive_io_error)?;
            if let Some(job) = job {
                job.add_done(count as i64);
            }
        }
        Ok(())
    })();
    drop(stdout);
    drop(out);
    if result.is_err() {
        let _ = child.kill();
        let _ = child.wait();
        let _ = fs::remove_file(&temp);
        return result;
    }
    let status = child.wait().map_err(archive_io_error)?;
    if !status.success() {
        let _ = fs::remove_file(&temp);
        return fail("archive.flatpak_could_not_be_opened");
    }
    fs::rename(&temp, output).map_err(|error| {
        let _ = fs::remove_file(&temp);
        ArchiveError::new(error.to_string())
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_ostree_listing_lines() {
        let dir = parse_ostree_line("d00755 0 0 0 /files/app").unwrap();
        assert_eq!(dir["fullPath"], "files/app");
        assert_eq!(dir["isDirectory"], true);
        assert_eq!(dir["mode"], "drwxr-xr-x");
        let file = parse_ostree_line("-00644 1000 100 42 /files/app/run me.sh").unwrap();
        assert_eq!(file["fullPath"], "files/app/run me.sh");
        assert_eq!(file["size"], 42);
        assert_eq!(file["owner"], "1000");
        let link = parse_ostree_line("l00777 0 0 9 /files/bin/tool -> /usr/bin/tool").unwrap();
        assert_eq!(link["mode"], "lrwxrwxrwx");
        assert_eq!(link["linkTarget"], "/usr/bin/tool");
    }
}

impl Backend for Flatpak {
    fn accepts(&self, header: &[u8], multipart: bool) -> bool {
        !multipart && header.starts_with(b"flatpak\0")
    }

    fn list(&self, path: &str, _: &str, job: Option<&Job>) -> AResult<Listing> {
        let imported = import_bundle(path)?;
        let mut command = ostree_command(&imported.repo);
        command.arg("ls").arg("-R").arg(&imported.ref_name);
        let output = output_checked(
            command,
            "archive.flatpak_tools_unavailable",
            "archive.flatpak_could_not_be_opened",
        )?;
        let stdout = String::from_utf8_lossy(&output.stdout);
        let mut listing = Listing {
            source: path.to_string(),
            type_: "flatpak".to_string(),
            backend: BackendKind::Flatpak,
            method: "OSTree".to_string(),
            ..Default::default()
        };
        for line in stdout.lines() {
            if job.is_some_and(Job::is_cancelled) {
                return cancelled();
            }
            if let Some(item) = parse_ostree_line(line) {
                listing.entries.push(item);
            }
        }
        if listing.entries.is_empty() {
            return fail("archive.flatpak_could_not_be_opened");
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
        let imported = import_bundle(&listing.source)?;
        let mut selection = Selection::new(items);
        let mut selected = Vec::new();
        for entry in &listing.entries {
            if job.is_some_and(Job::is_cancelled) {
                return cancelled();
            }
            let path = str_field(entry, "fullPath");
            if path.is_empty() || !selection.mark(&path) {
                continue;
            }
            selected.push((
                path,
                item_is_dir(entry),
                str_field(entry, "mode").starts_with('l'),
            ));
        }
        if !selection.complete() {
            return fail("archive.the_selected_archive_item_could_not_be_found");
        }
        if selected.len() == 1 && !selected[0].1 && !selected[0].2 {
            let (path, _, _) = &selected[0];
            if let Some(job) = job {
                job.set_label(path);
            }
            return cat_file(
                &imported,
                path,
                &target_path(destination, path)?,
                job,
            );
        }
        let checkout = TempDir::create_temp("antares-flatpak-tree-")?;
        let tree = checkout.path().join("tree");
        let mut command = ostree_command(&imported.repo);
        command
            .arg("checkout")
            .arg("--user-mode")
            .arg("--force-copy")
            .arg(&imported.ref_name)
            .arg(&tree);
        output_checked(
            command,
            "archive.flatpak_tools_unavailable",
            "archive.flatpak_could_not_be_opened",
        )?;
        for (path, directory, symlink) in selected {
            if job.is_some_and(Job::is_cancelled) {
                return cancelled();
            }
            let output = target_path(destination, &path)?;
            let source = tree.join(&path);
            if directory {
                fs::create_dir_all(&output).map_err(archive_io_error)?;
            } else if symlink {
                let link = fs::read_link(&source).map_err(archive_io_error)?;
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
                    std::os::unix::fs::symlink(&link, &output).map_err(archive_io_error)?;
                }
                #[cfg(not(unix))]
                {
                    let _ = link;
                    return fail("archive.this_archive_item_is_not_a_regular_file");
                }
            } else {
                if let Some(job) = job {
                    job.set_label(&path);
                }
                write_file(&output, |inner| {
                    let mut input = File::open(&source).map_err(archive_io_error)?;
                    std::io::copy(&mut input, &mut JobWriter { inner, job })
                        .map_err(archive_io_error)?;
                    Ok(())
                })?;
            }
        }
        Ok(())
    }
}
