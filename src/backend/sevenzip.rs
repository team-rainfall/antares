use super::*;

// ---------------------------------------------------------------------------
// 7-Zip driver
// ---------------------------------------------------------------------------

fn find_seven_zip() -> Option<PathBuf> {
    static FOUND: std::sync::OnceLock<Option<PathBuf>> = std::sync::OnceLock::new();
    FOUND
        .get_or_init(|| {
            let names: &[&str] = if cfg!(windows) {
                &["7z.exe", "7zz.exe"]
            } else {
                &["7z", "7zz"]
            };
            if let Ok(executable) = std::env::current_exe() {
                if let Some(directory) = executable.parent() {
                    for name in names {
                        let candidate = directory.join(name);
                        if candidate.is_file() {
                            return Some(candidate);
                        }
                    }
                }
            }
            if let Some(path_var) = std::env::var_os("PATH") {
                for directory in std::env::split_paths(&path_var) {
                    for name in names {
                        let candidate = directory.join(name);
                        if candidate.is_file() {
                            return Some(candidate);
                        }
                    }
                }
            }
            None
        })
        .clone()
}

pub(in crate::archive) fn seven_zip_available() -> bool {
    find_seven_zip().is_some()
}

pub(in crate::archive) fn seven_zip(
    arguments: &[String],
    output: Option<&mut dyn Write>,
    limit: i64,
    password: &str,
    working_directory: Option<&Path>,
    job: Option<&Job>,
) -> AResult<Vec<u8>> {
    seven_zip_ex(
        arguments,
        output,
        limit,
        password,
        working_directory,
        job,
        false,
    )
}

fn update_progress_from_output(
    job: Option<&Job>,
    pending: &mut Vec<u8>,
    chunk: &[u8],
    max_percent: &mut i64,
) {
    pending.extend_from_slice(chunk);
    if pending.len() > 8192 {
        let excess = pending.len() - 8192;
        pending.drain(..excess);
    }
    let mut index = 0;
    while index < pending.len() {
        if pending[index] != b'%' {
            index += 1;
            continue;
        }
        let mut begin = index;
        while begin > 0 && pending[begin - 1].is_ascii_digit() && index - begin < 3 {
            begin -= 1;
        }
        let complete_token = begin < index
            && (begin == 0 || !pending[begin - 1].is_ascii_digit());
        if complete_token {
            if let Ok(text) = std::str::from_utf8(&pending[begin..index]) {
                if let Ok(percent) = text.parse::<i64>() {
                    if percent <= 100 && percent > *max_percent {
                        *max_percent = percent;
                        if let Some(job) = job {
                            job.set_percent(percent);
                        }
                    }
                }
            }
        }
        index += 1;
    }
}

fn seven_zip_ex(
    arguments: &[String],
    mut output: Option<&mut dyn Write>,
    limit: i64,
    password: &str,
    working_directory: Option<&Path>,
    job: Option<&Job>,
    allow_crc_errors: bool,
) -> AResult<Vec<u8>> {
    let collecting = output.is_none();
    let track_progress = job.is_some() && arguments.iter().any(|argument| argument == "-bsp1");
    let program = find_seven_zip()
        .ok_or_else(|| ArchiveError::unavailable("archive.this_operation_requires_7_zip_7z"))?;
    let mut command = Command::new(program);
    command.arg("-sccUTF-8").args(arguments);
    command.env("LC_ALL", "C.UTF-8");
    command
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    if let Some(directory) = working_directory {
        command.current_dir(directory);
    }
    let mut child = command
        .spawn()
        .map_err(|_| ArchiveError::unavailable("archive.this_operation_requires_7_zip_7z"))?;

    if let Some(mut stdin) = child.stdin.take() {
        if !password.is_empty() {
            let line = format!("{password}\n");
            let _ = stdin.write_all(line.as_bytes());
            let _ = stdin.write_all(line.as_bytes());
        }
    }

    let mut stderr_pipe = child.stderr.take().expect("piped stderr");
    let stderr_thread = std::thread::spawn(move || {
        let mut buffer = Vec::new();
        let _ = stderr_pipe.read_to_end(&mut buffer);
        buffer
    });

    let mut stdout = child.stdout.take().expect("piped stdout");
    let mut collected: Vec<u8> = Vec::new();
    let mut progress_scan: Vec<u8> = Vec::new();
    let mut max_percent: i64 = -1;
    let mut written: i64 = 0;
    let mut failure: Option<ArchiveError> = None;
    let mut buffer = [0u8; 64 * 1024];

    loop {
        if job.map_or(false, |job| job.is_cancelled()) {
            failure = Some(ArchiveError::cancelled());
            break;
        }
        let count = match stdout.read(&mut buffer) {
            Ok(0) => break,
            Ok(count) => count,
            Err(error) => {
                failure = Some(ArchiveError::new(error.to_string()));
                break;
            }
        };
        if track_progress && collecting {
            update_progress_from_output(job, &mut progress_scan, &buffer[..count], &mut max_percent);
        }
        if let Some(writer) = output.as_deref_mut() {
            written += count as i64;
            if limit >= 0 && written > limit {
                failure = Some(ArchiveError::new(
                    "archive.the_archive_item_exceeds_the_preview_size_limit",
                ));
                break;
            }
            if let Err(error) = writer.write_all(&buffer[..count]) {
                failure = Some(ArchiveError::new(error.to_string()));
                break;
            }
        } else {
            written += count as i64;
            if limit >= 0 && written > limit {
                failure = Some(ArchiveError::new(
                    "archive.the_archive_item_exceeds_the_preview_size_limit",
                ));
                break;
            }
            collected.extend_from_slice(&buffer[..count]);
        }
    }

    if let Some(error) = failure {
        let _ = child.kill();
        let _ = child.wait();
        drop(stdout);
        let _ = stderr_thread.join();
        if job.map_or(false, |job| job.is_cancelled()) {
            return cancelled();
        }
        return Err(error);
    }

    drop(stdout);
    let status = child
        .wait()
        .map_err(|error| ArchiveError::new(error.to_string()))?;
    let stderr = stderr_thread.join().unwrap_or_default();
    if job.map_or(false, |job| job.is_cancelled()) {
        return cancelled();
    }
    if !status.success() {
        let detail = String::from_utf8_lossy(&stderr).trim().to_string();
        if allow_crc_errors && is_crc_error(&detail) {
            return Ok(collected);
        }
        if is_password_error(&detail)
            || (collecting
                && collected
                    .windows(b"Enter password:".len())
                    .any(|window| window == b"Enter password:"))
        {
            return require_password();
        }
        return fail(if detail.is_empty() {
            "archive.7_zip_could_not_process_this_archive".to_string()
        } else {
            detail
        });
    }
    if track_progress {
        if let Some(job) = job {
            job.set_percent(100);
        }
    }
    Ok(collected)
}

fn parse_7z_mode(fields: &BTreeMap<String, String>) -> String {
    let get = |key: &str| fields.get(key).map(String::as_str).unwrap_or("");
    let mode = get("Mode").trim();
    if mode.chars().count() >= 10 {
        return mode.to_string();
    }
    for token in get("Attributes").split_whitespace() {
        let chars: Vec<char> = token.chars().collect();
        if chars.len() == 10
            && "d-lbcps".contains(chars[0])
            && chars[1..]
                .iter()
                .all(|character| "rwxstST-".contains(*character))
        {
            return token.to_string();
        }
    }
    String::new()
}

fn parse_7z_owner(fields: &BTreeMap<String, String>, name_key: &str, id_key: &str) -> String {
    let get = |key: &str| fields.get(key).map(String::as_str).unwrap_or("").trim();
    let name = get(name_key);
    if !name.is_empty() {
        return name.to_string();
    }
    let id = get(id_key);
    if id.is_empty() {
        return String::new();
    }
    if id == "0" {
        "root".to_string()
    } else {
        id.to_string()
    }
}

fn append_seven_zip_entry(fields: &BTreeMap<String, String>, result: &mut Listing) {
    let get = |key: &str| fields.get(key).map(String::as_str).unwrap_or("");
    let stored = get("Path").to_string();
    let path = normalize(&stored);
    if !path.is_empty() {
        let size = get("Size").parse::<i64>().unwrap_or(0);
        let packed_size = get("Packed Size").parse::<i64>().unwrap_or(-1);
        let mode_token = parse_7z_mode(fields);
        let has_dir_hint = get("Folder") == "+"
            || stored.ends_with('/')
            || get("Attributes").starts_with('D')
            || get("Mode").starts_with('d');
        let looks_like_data_entry = size > 0 || packed_size > 0;
        let trailing_file_hint = has_dir_hint && looks_like_data_entry;
        let directory = if trailing_file_hint {
            behavior().trailing_slash_directories
        } else if !mode_token.is_empty() && mode_token.starts_with('-') {
            false
        } else if mode_token.starts_with('d') {
            true
        } else {
            has_dir_hint
        };
        let modified = parse_seven_zip_time(get("Modified"));
        let mut entry = describe(&path, &stored, directory, size, modified);
        if let Value::Object(ref mut map) = entry {
            map.insert(
                "encrypted".to_string(),
                Value::Bool(get("Encrypted") == "+"),
            );
            map.insert("crc32".to_string(), Value::String(get("CRC").to_string()));
            map.insert("packedSize".to_string(), json!(packed_size));
            if trailing_file_hint && !behavior().trailing_slash_directories {
                map.insert("trailingSlashFile".to_string(), Value::Bool(true));
            }
            let method_raw = get("Method");
            let method = if method_raw.is_empty() {
                String::new()
            } else {
                normalize_method(method_raw)
            };
            map.insert("method".to_string(), Value::String(method));
            let mode = if mode_token.is_empty() {
                String::new()
            } else {
                adjust_mode_type(&mode_token, directory)
            };
            map.insert("mode".to_string(), Value::String(mode));
            map.insert(
                "owner".to_string(),
                Value::String(parse_7z_owner(fields, "User", "User ID")),
            );
            map.insert(
                "group".to_string(),
                Value::String(parse_7z_owner(fields, "Group", "Group ID")),
            );
        }
        result.entries.push(entry);
    }
}

pub(super) fn list_seven_zip(path: &str, password: &str, job: Option<&Job>) -> AResult<Listing> {
    let listing_bytes = seven_zip_ex(
        &[
            "l".to_string(),
            "-slt".to_string(),
            "--".to_string(),
            path.to_string(),
        ],
        None,
        -1,
        password,
        None,
        job,
        false,
    )?;
    let listing = String::from_utf8_lossy(&listing_bytes);
    let lines: Vec<&str> = listing
        .split('\n')
        .map(|line| line.strip_suffix('\r').unwrap_or(line))
        .collect();
    let start = lines.iter().position(|line| *line == "----------");
    let mut result = Listing {
        source: path.to_string(),
        backend: BackendKind::SevenZip,
        ..Default::default()
    };
    let header_end = start.unwrap_or(lines.len());
    for line in &lines[..header_end] {
        if let Some(value) = line.strip_prefix("Type = ") {
            result.type_ = value.to_lowercase();
            result.multipart |= result.type_ == "split";
        } else if let Some(value) = line.strip_prefix("Method = ") {
            if result.method.is_empty() {
                result.method = value.trim().to_string();
            }
        }
        result.multipart |= line.starts_with("Volumes = ") || *line == "Multivolume = +";
    }
    const FORMATS: [&str; 17] = [
        "zip", "7z", "tar", "rar", "rar5", "cab", "cpio", "ar", "rpm", "iso", "udf", "lzh", "arj",
        "xar", "chm", "wim", "nsis",
    ];
    if !FORMATS.contains(&result.type_.as_str()) {
        return fail("archive.no_valid_archive_was_recognized");
    }

    let mut fields: BTreeMap<String, String> = BTreeMap::new();
    if let Some(start_index) = start {
        for line in &lines[start_index + 1..] {
            if line.is_empty() {
                append_seven_zip_entry(&fields, &mut result);
                fields.clear();
            }
            if let Some(separator) = line.find(" = ") {
                fields.insert(
                    line[..separator].to_string(),
                    line[separator + 3..].to_string(),
                );
            }
        }
        append_seven_zip_entry(&fields, &mut result);
    }
    Ok(result)
}

pub(super) fn save_external(
    listing: &Listing,
    entry: &Value,
    output: &str,
    password: &str,
    job: Option<&Job>,
) -> AResult<()> {
    if bool_field(entry, "encrypted") && password.is_empty() {
        return require_password();
    }
    let stored = str_field(entry, "storedPath");
    let source = listing.source.clone();
    let allow_crc_errors = behavior().allow_crc_errors;
    write_file(output, |file| {
        let mut writer = JobWriter { inner: file, job };
        let result = seven_zip_ex(
            &[
                "x".to_string(),
                "-so".to_string(),
                "-spd".to_string(),
                format!("-i!{stored}"),
                "--".to_string(),
                source.clone(),
            ],
            Some(&mut writer),
            -1,
            password,
            None,
            job,
            allow_crc_errors,
        );
        match result {
            Ok(_) => Ok(()),
            Err(error) => {
                if job.map_or(false, |job| job.is_cancelled()) {
                    cancelled()
                } else {
                    Err(error)
                }
            }
        }
    })
}

fn create_with_sevenzip(
    output_path: &str,
    workspace: &Path,
    format: &str,
    container: &str,
    roots: &[(String, String, bool)],
    level: Option<i32>,
    password: &str,
    hidden: bool,
    job: Option<&Job>,
) -> AResult<()> {
    if roots.is_empty() {
        return Err(ArchiveError::unsupported(
            "main.could_not_write_the_archive",
        ));
    }
    let input_directory = workspace.join("inputs-sevenzip");
    if fs::create_dir_all(&input_directory).is_err() {
        return fail("archive.could_not_create_the_destination_folder");
    }
    let input_string = input_directory.to_string_lossy().into_owned();
    let raw_path = if format != container {
        join_path(&workspace.to_string_lossy(), &format!("raw.{container}"))
    } else {
        output_path.to_string()
    };
    let mut arguments: Vec<String> = vec![
        "a".into(),
        "-y".into(),
        "-spd".into(),
        "-ssc".into(),
        format!("-t{container}"),
    ];
    if let Some(level) = level {
        if container == "zip" || container == "7z" {
            arguments.push(format!("-mx={level}"));
        }
    }
    if job.is_some() {
        arguments.push("-bsp1".into());
    }
    if !password.is_empty() {
        arguments.push("-p".into());
        if container == "zip" {
            arguments.push("-mem=AES256".into());
        }
        if hidden {
            arguments.push("-mhe=on".into());
        }
    }
    for (name, source, _) in roots {
        let target = target_path(&input_string, name)?;
        if link_file(source, &target).is_err() {
            return fail("archive.could_not_read_the_file_to_add");
        }
        arguments.push(format!("-i!{name}"));
    }
    arguments.push("--".into());
    arguments.push(raw_path.clone());
    seven_zip_ex(
        &arguments,
        None,
        -1,
        password,
        Some(&input_directory),
        job,
        false,
    )?;
    if format != container {
        write_archive_file(
            output_path,
            true,
            format,
            container,
            &raw_path,
            level,
            job,
        )?;
    }
    Ok(())
}

pub(super) fn verify_encrypted(listing: &Listing, entry: &Value, password: &str) -> AResult<()> {
    if !behavior().backend_enabled(BackendKind::SevenZip) {
        return fail("archive.no_backend");
    }
    let stored = str_field(entry, "storedPath");
    seven_zip(
        &[
            "t".into(),
            "-spd".into(),
            format!("-i!{stored}"),
            "--".into(),
            listing.source.clone(),
        ],
        None,
        -1,
        password,
        None,
        None,
    )?;
    Ok(())
}

pub(super) struct Cli;
impl Backend for Cli {
    fn list(&self, path: &str, password: &str, job: Option<&Job>) -> AResult<Listing> {
        if !seven_zip_available() {
            return Err(ArchiveError::unavailable(
                "archive.this_operation_requires_7_zip_7z",
            ));
        }
        list_seven_zip(path, password, job)
    }
    fn create(&self, c: &Create<'_>) -> Option<AResult<()>> {
        if c.format == "arc" {
            return None;
        }
        Some(create_with_sevenzip(
            c.output,
            c.workspace,
            c.format,
            c.container,
            c.roots,
            c.level,
            c.password,
            c.hidden,
            c.job,
        ))
    }
    fn extract(
        &self,
        listing: &Listing,
        items: &[Value],
        destination: &str,
        password: &str,
        job: Option<&Job>,
    ) -> AResult<()> {
        let mut selection = Selection::new(items);
        for value in &listing.entries {
            let path = str_field(value, "fullPath");
            if !selection.mark(&path) {
                continue;
            }
            if let Some(job) = job {
                if job.is_cancelled() {
                    return cancelled();
                }
                job.set_label(&path);
            }
            let output = target_path(destination, &path)?;
            if item_is_dir(value) {
                if fs::create_dir_all(&output).is_err() {
                    return fail("archive.could_not_create_the_destination_folder");
                }
            } else if bool_field(value, "trailingSlashFile") {
                if !extract_trailing_slash_file(listing, &path, &output, password, job)? {
                    save_external(listing, value, &output, password, job)?;
                }
            } else {
                save_external(listing, value, &output, password, job)?;
            }
        }
        if job.map_or(false, |job| job.is_cancelled()) {
            return cancelled();
        }
        if !selection.complete() {
            return fail("archive.the_selected_archive_item_could_not_be_found");
        }
        Ok(())
    }
}
