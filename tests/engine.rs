use antares_core::archive::{previews_extract_json, run_json, run_json_with_progress};
use md5::Md5;
use serde_json::{json, Value};
use sha1::Sha1;
use sha2::{Digest, Sha256};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

fn run(request: Value) -> Value {
    serde_json::from_str(&run_json(&request.to_string())).expect("valid JSON response")
}

struct Fixture {
    root: PathBuf,
}

#[test]
fn benchmark_isolates_selected_driver_and_checks_input() {
    let mut request = json!({"operation":"benchmark", "sizeMiB":1, "profile":"text",
        "backend":"sevenz-turbo", "format":"all", "disabledBackends":["sevenz-turbo"]});
    let result = run(request.clone());
    let rows = result["rows"].as_array().unwrap();
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0]["backend"], "sevenz-turbo");
    assert!(rows[0]["decodeMs"].is_number(), "{result}");
    assert!(rows[0].get("encodeMs").is_none());
    request["format"] = json!("zip");
    assert_eq!(run(request.clone())["error"], "bench.invalid");
    request["backend"] = json!("rust-zip");
    request["sizeMiB"] = json!(257);
    assert_eq!(run(request)["error"], "bench.invalid");
}

impl Fixture {
    fn new() -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let id = NEXT.fetch_add(1, Ordering::Relaxed);
        let root =
            std::env::temp_dir().join(format!("antares-engine-test-{}-{}", std::process::id(), id));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(root.join("src")).unwrap();
        fs::write(root.join("src/a.txt"), b"hello world").unwrap();
        fs::create_dir_all(root.join("data/nested")).unwrap();
        fs::write(root.join("data/x.txt"), b"x marks the spot").unwrap();
        fs::write(root.join("data/nested/y.txt"), b"why").unwrap();
        fs::create_dir_all(root.join("incoming")).unwrap();
        fs::write(root.join("incoming/a.txt"), b"replacement content").unwrap();
        fs::write(root.join("incoming/extra.txt"), b"extra file").unwrap();
        Self { root }
    }

    fn p(&self, relative: &str) -> String {
        self.root.join(relative).to_string_lossy().into_owned()
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.root);
    }
}

fn entries(result: &Value) -> Vec<Value> {
    result
        .get("entries")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default()
}

fn has_entry(result: &Value, path: &str) -> bool {
    entries(result)
        .iter()
        .any(|entry| entry["fullPath"] == path)
}

#[test]
fn zip_lifecycle_matches_original_protocol() {
    let fx = Fixture::new();
    let archive = fx.p("test.zip");

    // Create an empty archive.
    let empty = fx.p("empty.zip");
    let result =
        run(json!({"operation": "create", "archive": empty, "format": "zip", "paths": []}));
    assert!(result.get("error").is_none(), "{result}");
    assert_eq!(entries(&result).len(), 0);
    assert_eq!(result["writable"], true);
    assert!(Path::new(&empty).exists());

    // Create with a file and a directory tree.
    let result = run(json!({
        "operation": "create", "archive": archive, "format": "zip",
        "paths": [fx.p("src/a.txt"), fx.p("data")]
    }));
    assert!(result.get("error").is_none(), "{result}");
    assert_eq!(result["writable"], true);
    assert!(has_entry(&result, "a.txt"));
    assert!(has_entry(&result, "data"));
    assert!(has_entry(&result, "data/x.txt"));
    assert!(has_entry(&result, "data/nested/y.txt"));

    // Read it back.
    let result = run(json!({"operation": "read", "archive": archive}));
    assert!(result.get("error").is_none(), "{result}");
    assert!(has_entry(&result, "a.txt"));
    assert_eq!(result["writable"], true);

    // Stage one file.
    let staged = run(json!({
        "operation": "stage", "archive": archive,
        "items": [{"fullPath": "a.txt", "name": "a.txt", "isDirectory": false}]
    }));
    assert!(staged.get("error").is_none(), "{staged}");
    let staged_path = staged["path"].as_str().unwrap().to_string();
    assert_eq!(fs::read(&staged_path).unwrap(), b"hello world");
    fs::remove_dir_all(staged["stagingDirectory"].as_str().unwrap()).unwrap();

    // Preview extraction.
    let out_dir = fx.p("previews");
    fs::create_dir_all(&out_dir).unwrap();
    let response = previews_extract_json(
        &archive,
        &json!([{"fullPath": "a.txt"}]).to_string(),
        "",
        &out_dir,
        "{}",
    );
    let previews: Value = serde_json::from_str(&response).unwrap();
    let previews = previews.as_array().unwrap();
    assert_eq!(previews.len(), 1);
    assert_eq!(previews[0]["fullPath"], "a.txt");
    assert_eq!(
        fs::read(previews[0]["file"].as_str().unwrap()).unwrap(),
        b"hello world"
    );

    // Plan and add a new non-conflicting file.
    let result = run(json!({
        "operation": "plan-add", "archive": archive, "directory": "",
        "paths": [fx.p("incoming/extra.txt")]
    }));
    assert!(result.get("error").is_none(), "{result}");
    assert_eq!(result["candidates"].as_array().unwrap().len(), 1);
    let result = run(json!({
        "operation": "add", "archive": archive, "directory": "",
        "paths": [fx.p("incoming/extra.txt")], "approvals": {}
    }));
    assert!(result.get("error").is_none(), "{result}");
    assert_eq!(result["addedCount"], 1);
    assert!(has_entry(&result, "extra.txt"));
    assert!(has_entry(&result, "a.txt"));

    // Plan and replace a conflicting file.
    let plan = run(json!({
        "operation": "plan-add", "archive": archive, "directory": "",
        "paths": [fx.p("incoming/a.txt")]
    }));
    let incoming = plan["candidates"][0].clone();
    let existing = plan["entries"]
        .as_array()
        .unwrap()
        .iter()
        .find(|entry| entry["fullPath"] == "a.txt")
        .unwrap()
        .clone();
    let mut approvals = serde_json::Map::new();
    approvals.insert(
        incoming["id"].as_str().unwrap().to_string(),
        json!({"action": "replace", "existing": existing, "incoming": incoming}),
    );
    let result = run(json!({
        "operation": "add", "archive": archive, "directory": "",
        "paths": [fx.p("incoming/a.txt")], "approvals": approvals
    }));
    assert!(result.get("error").is_none(), "{result}");
    assert_eq!(result["addedCount"], 1);
    // Verify content was replaced.
    let staged = run(json!({
        "operation": "stage", "archive": archive,
        "items": [{"fullPath": "a.txt", "name": "a.txt", "isDirectory": false}]
    }));
    assert_eq!(
        fs::read(staged["path"].as_str().unwrap()).unwrap(),
        b"replacement content"
    );
    fs::remove_dir_all(staged["stagingDirectory"].as_str().unwrap()).unwrap();

    // Adding a single file with a directory prefix.
    let result = run(json!({
        "operation": "add", "archive": archive, "directory": "data",
        "paths": [fx.p("incoming/extra.txt")], "approvals": {}
    }));
    assert!(result.get("error").is_none(), "{result}");
    assert!(has_entry(&result, "data/extra.txt"));

    // Rename.
    let result = run(json!({
        "operation": "rename", "archive": archive,
        "items": [{"fullPath": "extra.txt", "name": "extra.txt", "isDirectory": false}],
        "names": ["renamed.txt"]
    }));
    assert!(result.get("error").is_none(), "{result}");
    assert!(has_entry(&result, "renamed.txt"));
    assert!(!has_entry(&result, "extra.txt"));

    // Renaming onto an existing item is rejected.
    let result = run(json!({
        "operation": "rename", "archive": archive,
        "items": [{"fullPath": "renamed.txt", "name": "renamed.txt", "isDirectory": false}],
        "names": ["a.txt"]
    }));
    assert!(result.get("error").is_some());

    // Delete.
    let result = run(json!({
        "operation": "delete", "archive": archive,
        "items": [{"fullPath": "renamed.txt", "name": "renamed.txt", "isDirectory": false}]
    }));
    assert!(result.get("error").is_none(), "{result}");
    assert!(!has_entry(&result, "renamed.txt"));

    // Extract a directory tree.
    let destination = fx.p("extracted");
    fs::create_dir_all(&destination).unwrap();
    let result = run(json!({
        "operation": "extract", "archive": archive,
        "items": [{"fullPath": "data", "name": "data", "isDirectory": true}],
        "destination": destination
    }));
    assert!(result.get("error").is_none(), "{result}");
    assert_eq!(
        fs::read(fx.p("extracted/data/nested/y.txt")).unwrap(),
        b"why"
    );

    // Extract the whole archive, like the toolbar Extract button does.
    let final_read = run(json!({"operation": "read", "archive": archive}));
    let all_items = final_read["entries"].clone();
    let everything = fx.p("extracted-all");
    fs::create_dir_all(&everything).unwrap();
    let result = run(json!({
        "operation": "extract", "archive": archive,
        "items": all_items, "destination": everything
    }));
    assert!(result.get("error").is_none(), "{result}");
    assert_eq!(
        fs::read(fx.p("extracted-all/a.txt")).unwrap(),
        b"replacement content"
    );
    assert_eq!(
        fs::read(fx.p("extracted-all/data/nested/y.txt")).unwrap(),
        b"why"
    );
    assert_eq!(
        fs::read(fx.p("extracted-all/data/extra.txt")).unwrap(),
        b"extra file"
    );
}

#[test]
fn encrypted_archives_and_password_flow() {
    let fx = Fixture::new();
    let zip = fx.p("secret.zip");
    let result = run(json!({
        "operation": "create", "archive": zip, "format": "zip",
        "paths": [fx.p("src/a.txt")], "password": "hunter2"
    }));
    assert!(result.get("error").is_none(), "{result}");

    let denied = run(json!({"operation": "read", "archive": zip}));
    assert_eq!(denied["passwordRequired"], true, "{denied}");
    assert!(denied["error"].is_string());
    let wrong = run(json!({"operation": "read", "archive": zip, "password": "wrong"}));
    assert_eq!(wrong["passwordRequired"], true, "{wrong}");
    let allowed = run(json!({"operation": "read", "archive": zip, "password": "hunter2"}));
    assert!(allowed.get("error").is_none(), "{allowed}");
    assert!(has_entry(&allowed, "a.txt"));

    let staged = run(json!({
        "operation": "stage", "archive": zip, "password": "hunter2",
        "items": [{"fullPath": "a.txt", "name": "a.txt", "isDirectory": false}]
    }));
    assert!(staged.get("error").is_none(), "{staged}");
    assert_eq!(
        fs::read(staged["path"].as_str().unwrap()).unwrap(),
        b"hello world"
    );
    fs::remove_dir_all(staged["stagingDirectory"].as_str().unwrap()).unwrap();

    // 7z with encrypted headers.
    let seven = fx.p("hidden.7z");
    let result = run(json!({
        "operation": "create", "archive": seven, "format": "7z",
        "paths": [fx.p("src/a.txt")], "password": "s3cret", "encryptHeaders": true
    }));
    assert!(result.get("error").is_none(), "{result}");
    let denied = run(json!({"operation": "read", "archive": seven}));
    assert_eq!(denied["passwordRequired"], true, "{denied}");
    let allowed = run(json!({"operation": "read", "archive": seven, "password": "s3cret"}));
    assert!(allowed.get("error").is_none(), "{allowed}");
    assert!(has_entry(&allowed, "a.txt"));
    assert_eq!(allowed["writable"], true);

    // Add a file to the encrypted 7z archive.
    let result = run(json!({
        "operation": "add", "archive": seven, "password": "s3cret", "directory": "",
        "paths": [fx.p("incoming/extra.txt")], "approvals": {}
    }));
    assert!(result.get("error").is_none(), "{result}");
    assert!(has_entry(&result, "extra.txt"));
    let staged = run(json!({
        "operation": "stage", "archive": seven, "password": "s3cret",
        "items": [{"fullPath": "a.txt", "name": "a.txt", "isDirectory": false}]
    }));
    assert!(staged.get("error").is_none(), "{staged}");
    assert_eq!(
        fs::read(staged["path"].as_str().unwrap()).unwrap(),
        b"hello world"
    );
    fs::remove_dir_all(staged["stagingDirectory"].as_str().unwrap()).unwrap();

    // Invalid create combinations.
    let bad = run(json!({
        "operation": "create", "archive": fx.p("bad.tar"), "format": "tar",
        "paths": [fx.p("src/a.txt")], "password": "x"
    }));
    assert!(bad.get("error").is_some());
    let bad = run(json!({
        "operation": "create", "archive": fx.p("bad.zip"), "format": "zip",
        "paths": [], "password": "x"
    }));
    assert!(bad.get("error").is_some());
}

#[test]
fn compressed_tar_and_read_only_operations() {
    let fx = Fixture::new();
    for (format, name) in [
        ("tar", "plain.tar"),
        ("tar.gz", "compressed.tar.gz"),
        ("tar.bz2", "compressed.tar.bz2"),
        ("tar.xz", "compressed.tar.xz"),
        ("tar.zst", "compressed.tar.zst"),
        ("7z", "plain.7z"),
    ] {
        let archive = fx.p(name);
        let result = run(json!({
            "operation": "create", "archive": archive, "format": format,
            "paths": [fx.p("src/a.txt"), fx.p("data")]
        }));
        assert!(result.get("error").is_none(), "{format}: {result}");
        assert!(has_entry(&result, "a.txt"), "{format}");
        assert!(has_entry(&result, "data/nested/y.txt"), "{format}");
        let read = run(json!({"operation": "read", "archive": archive}));
        assert!(read.get("error").is_none(), "{format}: {read}");
        assert!(has_entry(&read, "data/x.txt"), "{format}");
        let writable = read["writable"].as_bool().unwrap();
        assert_eq!(writable, matches!(format, "tar" | "7z"), "{format}");

        let destination = fx.p(&format!("out-{format}"));
        fs::create_dir_all(&destination).unwrap();
        let extracted = run(json!({
            "operation": "extract", "archive": archive,
            "items": [{"fullPath": "data", "name": "data", "isDirectory": true}],
            "destination": destination
        }));
        assert!(extracted.get("error").is_none(), "{format}: {extracted}");
        assert_eq!(
            fs::read(fx.p(&format!("out-{format}/data/nested/y.txt"))).unwrap(),
            b"why"
        );
    }

    // 7z mutation.
    let seven = fx.p("plain.7z");
    let result = run(json!({
        "operation": "add", "archive": seven, "directory": "",
        "paths": [fx.p("incoming/extra.txt")], "approvals": {}
    }));
    assert!(result.get("error").is_none(), "{result}");
    assert!(has_entry(&result, "extra.txt"));
    let result = run(json!({
        "operation": "rename", "archive": seven,
        "items": [{"fullPath": "extra.txt", "name": "extra.txt", "isDirectory": false}],
        "names": ["moved.txt"]
    }));
    assert!(result.get("error").is_none(), "{result}");
    assert!(has_entry(&result, "moved.txt"));
    let result = run(json!({
        "operation": "delete", "archive": seven,
        "items": [{"fullPath": "moved.txt", "name": "moved.txt", "isDirectory": false}]
    }));
    assert!(result.get("error").is_none(), "{result}");
    assert!(!has_entry(&result, "moved.txt"));
}

#[test]
fn lzop_lrzip_and_cpio_formats_are_supported() {
    fn only(backend: &str) -> Vec<&'static str> {
        const ALL: [&str; 12] = [
            "rust-zip",
            "rust-tar",
            "sevenz-turbo",
            "rar-rs",
            "pigzpp",
            "arcmax",
            "xp3",
            "appimage",
            "antares",
            "isomage",
            "libarchive",
            "sevenzip",
        ];
        ALL.iter().copied().filter(|id| *id != backend).collect()
    }

    let fx = Fixture::new();
    for (name, bytes, archive_type, compression) in [
        (
            "sample.tar.lzo",
            &include_bytes!("fixtures/sample.tar.lzo")[..],
            "Tar archive (lzop-compressed)",
            "LZOP",
        ),
        (
            "sample-v06.tar.lrz",
            &include_bytes!("fixtures/sample-v06.tar.lrz")[..],
            "Tar archive (lrzip-compressed)",
            "LRZIP",
        ),
        (
            "sample-v07.tar.lrz",
            &include_bytes!("fixtures/sample-v07.tar.lrz")[..],
            "Tar archive (lrzip-compressed)",
            "LRZIP",
        ),
    ] {
        let archive = fx.p(name);
        fs::write(&archive, bytes).unwrap();
        let disabled = only("rust-tar");
        let read = run(json!({
            "operation": "read", "archive": archive,
            "backendOrder": ["rust-tar"], "disabledBackends": disabled
        }));
        assert!(read.get("error").is_none(), "{name}: {read}");
        assert!(has_entry(&read, "a.txt"), "{name}: {read}");
        assert!(has_entry(&read, "data/nested/y.txt"), "{name}: {read}");
        let default_read = run(json!({"operation": "read", "archive": archive}));
        assert!(default_read.get("error").is_none(), "{name}: {default_read}");
        assert!(has_entry(&default_read, "data/x.txt"), "{name}: {default_read}");

        let properties = run(json!({
            "operation": "properties", "archive": archive,
            "backendOrder": ["rust-tar"], "disabledBackends": disabled
        }));
        assert_eq!(properties["archiveType"], archive_type, "{name}: {properties}");
        assert_eq!(properties["compression"], compression, "{name}: {properties}");
        assert_eq!(properties["readOnly"], true, "{name}: {properties}");
        let tested = run(json!({
            "operation": "test", "archive": archive,
            "backendOrder": ["rust-tar"], "disabledBackends": disabled
        }));
        assert_eq!(tested["ok"], true, "{name}: {tested}");

        let destination = fx.p(&format!("out-{name}"));
        fs::create_dir_all(&destination).unwrap();
        let extracted = run(json!({
            "operation": "extract", "archive": archive,
            "backendOrder": ["rust-tar"], "disabledBackends": disabled,
            "items": read["entries"], "destination": destination
        }));
        assert!(extracted.get("error").is_none(), "{name}: {extracted}");
        assert_eq!(fs::read(Path::new(&destination).join("a.txt")).unwrap(), b"hello world\n");
        assert_eq!(
            fs::read(Path::new(&destination).join("data/nested/y.txt")).unwrap(),
            b"why\n"
        );
    }

    for (name, bytes) in [
        ("sample-bin.cpio", &include_bytes!("fixtures/sample-bin.cpio")[..]),
        ("sample-odc.cpio", &include_bytes!("fixtures/sample-odc.cpio")[..]),
        ("sample-newc.cpio", &include_bytes!("fixtures/sample-newc.cpio")[..]),
        ("sample-crc.cpio", &include_bytes!("fixtures/sample-crc.cpio")[..]),
    ] {
        let archive = fx.p(name);
        fs::write(&archive, bytes).unwrap();
        let disabled = only("antares");
        let read = run(json!({
            "operation": "read", "archive": archive,
            "backendOrder": ["antares"], "disabledBackends": disabled
        }));
        assert!(read.get("error").is_none(), "{name}: {read}");
        let entry = entries(&read)
            .into_iter()
            .find(|entry| entry["fullPath"] == "a.txt")
            .unwrap_or_else(|| panic!("{name}: {read}"));
        assert_eq!(entry["mode"], "-rw-r--r--", "{name}: {read}");
        assert_eq!(entry["size"], 12, "{name}: {read}");
        assert!(has_entry(&read, "data/nested/y.txt"), "{name}: {read}");
        let default_read = run(json!({"operation": "read", "archive": archive}));
        assert!(default_read.get("error").is_none(), "{name}: {default_read}");
        assert!(has_entry(&default_read, "a.txt"), "{name}: {default_read}");

        let properties = run(json!({
            "operation": "properties", "archive": archive,
            "backendOrder": ["antares"], "disabledBackends": disabled
        }));
        assert_eq!(properties["archiveType"], "CPIO archive", "{name}: {properties}");
        let tested = run(json!({
            "operation": "test", "archive": archive,
            "backendOrder": ["antares"], "disabledBackends": disabled
        }));
        assert_eq!(tested["ok"], true, "{name}: {tested}");

        let destination = fx.p(&format!("out-{name}"));
        fs::create_dir_all(&destination).unwrap();
        let extracted = run(json!({
            "operation": "extract", "archive": archive,
            "backendOrder": ["antares"], "disabledBackends": disabled,
            "items": read["entries"], "destination": destination
        }));
        assert!(extracted.get("error").is_none(), "{name}: {extracted}");
        assert_eq!(fs::read(Path::new(&destination).join("a.txt")).unwrap(), b"hello world\n");
        assert_eq!(
            fs::read(Path::new(&destination).join("data/nested/y.txt")).unwrap(),
            b"why\n"
        );
    }
}

#[test]
fn archive_properties_match_ark_dialog_fields() {
    let fx = Fixture::new();
    let compressed = fx.p("props.tar.gz");
    let result = run(json!({
        "operation": "create", "archive": compressed, "format": "tar.gz",
        "paths": [fx.p("src/a.txt"), fx.p("data")]
    }));
    assert!(result.get("error").is_none(), "{result}");

    let props = run(json!({"operation": "properties", "archive": compressed}));
    assert!(props.get("error").is_none(), "{props}");
    assert_eq!(props["path"], compressed);
    assert_eq!(props["archiveType"], "Tar archive (gzip-compressed)");
    assert_eq!(props["compression"], "GZip");
    assert_eq!(props["readOnly"], true);
    assert_eq!(props["passwordProtected"], false);
    assert_eq!(props["multiVolume"], false);
    assert_eq!(props["hasComment"], false);
    assert_eq!(props["fileCount"], 3);
    assert_eq!(props["folderCount"], 2);
    assert_eq!(props["unpackedSize"], 11 + 16 + 3);

    let bytes = fs::read(&compressed).unwrap();
    assert_eq!(props["packedSize"], bytes.len() as i64);
    assert_eq!(props["md5"], format!("{:x}", Md5::digest(&bytes)));
    assert_eq!(props["sha1"], format!("{:x}", Sha1::digest(&bytes)));
    assert_eq!(props["sha256"], format!("{:x}", Sha256::digest(&bytes)));
    let ratio = props["compressionRatio"].as_f64().unwrap();
    assert!((ratio - (30.0 / bytes.len() as f64)).abs() < 1e-9);
    assert!(props["modified"].as_str().unwrap().contains('T'));

    let zip = fx.p("props.zip");
    let result = run(json!({
        "operation": "create", "archive": zip, "format": "zip",
        "paths": [fx.p("src/a.txt")], "password": "pw"
    }));
    assert!(result.get("error").is_none(), "{result}");
    let zip_props = run(json!({"operation": "properties", "archive": zip}));
    assert!(zip_props.get("error").is_none(), "{zip_props}");
    assert_eq!(zip_props["archiveType"], "ZIP archive");
    assert_eq!(zip_props["readOnly"], false);
    assert_eq!(zip_props["passwordProtected"], true);
    assert_eq!(zip_props["fileCount"], 1);
    assert_eq!(zip_props["folderCount"], 0);
}

fn crc32(data: &[u8]) -> u32 {
    let mut crc = 0xffff_ffffu32;
    for byte in data {
        crc ^= *byte as u32;
        for _ in 0..8 {
            crc = if crc & 1 != 0 {
                (crc >> 1) ^ 0xedb8_8320
            } else {
                crc >> 1
            };
        }
    }
    !crc
}

fn make_trail_tar() -> Vec<u8> {
    let mut header = [0u8; 512];
    let name = b"trail/";
    header[..name.len()].copy_from_slice(name);
    header[100..108].copy_from_slice(b"0000644\0");
    header[108..116].copy_from_slice(b"0000000\0");
    header[116..124].copy_from_slice(b"0000000\0");
    header[124..136].copy_from_slice(b"00000000003\0");
    header[136..148].copy_from_slice(b"00000000000\0");
    header[148..156].copy_from_slice(b"        ");
    header[156] = b'0';
    header[257..263].copy_from_slice(b"ustar\0");
    header[263..265].copy_from_slice(b"00");
    let sum: u32 = header.iter().map(|byte| *byte as u32).sum();
    let checksum = format!("{sum:06o}\0 ");
    header[148..156].copy_from_slice(checksum.as_bytes());
    let mut result = header.to_vec();
    let mut data = [0u8; 512];
    data[..3].copy_from_slice(b"abc");
    result.extend_from_slice(&data);
    result.extend_from_slice(&[0u8; 1024]);
    result
}

fn make_trail_zip() -> Vec<u8> {
    let name = b"trail/";
    let data = b"abc";
    let crc = crc32(data);
    let mut result = Vec::new();
    // Local file header.
    result.extend_from_slice(&0x0403_4b50u32.to_le_bytes());
    result.extend_from_slice(&20u16.to_le_bytes());
    result.extend_from_slice(&0u16.to_le_bytes());
    result.extend_from_slice(&0u16.to_le_bytes());
    result.extend_from_slice(&0u16.to_le_bytes());
    result.extend_from_slice(&0x0021u16.to_le_bytes());
    result.extend_from_slice(&crc.to_le_bytes());
    result.extend_from_slice(&(data.len() as u32).to_le_bytes());
    result.extend_from_slice(&(data.len() as u32).to_le_bytes());
    result.extend_from_slice(&(name.len() as u16).to_le_bytes());
    result.extend_from_slice(&0u16.to_le_bytes());
    result.extend_from_slice(name);
    result.extend_from_slice(data);
    let central_offset = result.len() as u32;
    // Central directory header (Unix regular file mode 0100644).
    result.extend_from_slice(&0x0201_4b50u32.to_le_bytes());
    result.extend_from_slice(&((3u16 << 8) | 20).to_le_bytes());
    result.extend_from_slice(&20u16.to_le_bytes());
    result.extend_from_slice(&0u16.to_le_bytes());
    result.extend_from_slice(&0u16.to_le_bytes());
    result.extend_from_slice(&0u16.to_le_bytes());
    result.extend_from_slice(&0x0021u16.to_le_bytes());
    result.extend_from_slice(&crc.to_le_bytes());
    result.extend_from_slice(&(data.len() as u32).to_le_bytes());
    result.extend_from_slice(&(data.len() as u32).to_le_bytes());
    result.extend_from_slice(&(name.len() as u16).to_le_bytes());
    result.extend_from_slice(&0u16.to_le_bytes());
    result.extend_from_slice(&0u16.to_le_bytes());
    result.extend_from_slice(&0u16.to_le_bytes());
    result.extend_from_slice(&0u16.to_le_bytes());
    result.extend_from_slice(&(0o100644u32 << 16).to_le_bytes());
    result.extend_from_slice(&0u32.to_le_bytes());
    result.extend_from_slice(name);
    let central_size = result.len() as u32 - central_offset;
    // End of central directory.
    result.extend_from_slice(&0x0605_4b50u32.to_le_bytes());
    result.extend_from_slice(&0u16.to_le_bytes());
    result.extend_from_slice(&0u16.to_le_bytes());
    result.extend_from_slice(&1u16.to_le_bytes());
    result.extend_from_slice(&1u16.to_le_bytes());
    result.extend_from_slice(&central_size.to_le_bytes());
    result.extend_from_slice(&central_offset.to_le_bytes());
    result.extend_from_slice(&0u16.to_le_bytes());
    result
}

#[test]
fn entry_metadata_and_compression_levels() {
    let fx = Fixture::new();
    let archive = fx.p("meta.zip");
    let result = run(json!({
        "operation": "create", "archive": archive, "format": "zip",
        "paths": [fx.p("src/a.txt")]
    }));
    assert!(result.get("error").is_none(), "{result}");
    let read = run(json!({"operation": "read", "archive": archive}));
    let file = read["entries"]
        .as_array()
        .unwrap()
        .iter()
        .find(|entry| entry["fullPath"] == "a.txt")
        .unwrap()
        .clone();
    assert_eq!(file["crc32"].as_str().unwrap().len(), 8);
    assert!(file["packedSize"].as_i64().unwrap() >= 0);
    assert!(file["mode"].as_str().unwrap().starts_with('-'));
    assert!(!file["owner"].as_str().unwrap().is_empty());
    assert!(!file["method"].as_str().unwrap().is_empty());

    // Highly compressible payload to observe the chosen compression level.
    let payload = vec![b'A'; 200_000];
    fs::write(fx.p("payload.txt"), &payload).unwrap();
    let zip0 = fx.p("level0.zip");
    let zip9 = fx.p("level9.zip");
    for (path, level) in [(&zip0, 0), (&zip9, 9)] {
        let result = run(json!({
            "operation": "create", "archive": path, "format": "zip",
            "paths": [fx.p("payload.txt")], "compressionLevel": level
        }));
        assert!(result.get("error").is_none(), "{result}");
    }
    assert!(fs::metadata(&zip9).unwrap().len() < fs::metadata(&zip0).unwrap().len());

    let tgz0 = fx.p("level0.tar.gz");
    let tgz9 = fx.p("level9.tar.gz");
    for (path, level) in [(&tgz0, 0), (&tgz9, 9)] {
        let result = run(json!({
            "operation": "create", "archive": path, "format": "tar.gz",
            "paths": [fx.p("payload.txt")], "compressionLevel": level
        }));
        assert!(result.get("error").is_none(), "{result}");
    }
    assert!(fs::metadata(&tgz9).unwrap().len() < fs::metadata(&tgz0).unwrap().len());
}

#[test]
fn crc_error_access_option_and_trailing_slash_behavior() {
    let fx = Fixture::new();
    let archive = fx.p("crc.zip");
    let result = run(json!({
        "operation": "create", "archive": archive, "format": "zip",
        "paths": [fx.p("src/a.txt")], "compressionLevel": 0
    }));
    assert!(result.get("error").is_none(), "{result}");
    let mut bytes = fs::read(&archive).unwrap();
    let local = bytes
        .windows(4)
        .position(|window| window == b"PK\x03\x04")
        .unwrap();
    let central = bytes
        .windows(4)
        .position(|window| window == b"PK\x01\x02")
        .unwrap();
    bytes[local + 14] ^= 0xff;
    bytes[central + 16] ^= 0xff;
    let broken = fx.p("broken-crc.zip");
    fs::write(&broken, &bytes).unwrap();

    let destination = fx.p("denied");
    fs::create_dir_all(&destination).unwrap();
    let denied = run(json!({
        "operation": "extract", "archive": broken,
        "items": [{"fullPath": "a.txt", "isDirectory": false}],
        "destination": destination
    }));
    assert!(denied.get("error").is_some(), "{denied}");

    let allowed_dest = fx.p("allowed");
    fs::create_dir_all(&allowed_dest).unwrap();
    let allowed = run(json!({
        "operation": "extract", "archive": broken, "allowCrcErrors": true,
        "items": [{"fullPath": "a.txt", "isDirectory": false}],
        "destination": allowed_dest
    }));
    assert!(allowed.get("error").is_none(), "{allowed}");
    assert_eq!(fs::read(fx.p("allowed/a.txt")).unwrap(), b"hello world");

    for (name, bytes) in [
        ("trail.tar", make_trail_tar()),
        ("trail.zip", make_trail_zip()),
    ] {
        let path = fx.p(name);
        fs::write(&path, &bytes).unwrap();
        let default_read = run(json!({"operation": "read", "archive": path}));
        assert!(
            default_read.get("error").is_none(),
            "{name}: {default_read}"
        );
        let entry = &default_read["entries"][0];
        assert_eq!(entry["fullPath"], "trail", "{name}: {default_read}");
        assert_eq!(entry["isDirectory"], true, "{name}: {default_read}");
        let as_file = run(json!({
            "operation": "read", "archive": path, "trailingSlashDirectories": false
        }));
        assert_eq!(
            as_file["entries"][0]["isDirectory"], false,
            "{name}: {as_file}"
        );

        let file_dest = fx.p(&format!("file-{name}"));
        fs::create_dir_all(&file_dest).unwrap();
        let extracted = run(json!({
            "operation": "extract", "archive": path, "trailingSlashDirectories": false,
            "items": [{"fullPath": "trail", "isDirectory": false}],
            "destination": file_dest
        }));
        assert!(extracted.get("error").is_none(), "{name}: {extracted}");
        assert_eq!(
            fs::read(Path::new(&file_dest).join("trail")).unwrap(),
            b"abc"
        );

        let dir_dest = fx.p(&format!("dir-{name}"));
        fs::create_dir_all(&dir_dest).unwrap();
        let extracted = run(json!({
            "operation": "extract", "archive": path,
            "items": [{"fullPath": "trail", "isDirectory": true}],
            "destination": dir_dest
        }));
        assert!(extracted.get("error").is_none(), "{name}: {extracted}");
        assert!(Path::new(&dir_dest).join("trail").is_dir());
    }
}

#[test]
fn crc_error_access_option_works_across_zip_backends() {
    let fx = Fixture::new();
    let content = b"damaged CRC stream payload\n".repeat(512);
    fs::write(fx.p("src/crc.txt"), &content).unwrap();
    let archive = fx.p("crc-deflated.zip");
    let result = run(json!({
        "operation": "create", "archive": archive, "format": "zip",
        "paths": [fx.p("src/crc.txt")], "compressionLevel": 6
    }));
    assert!(result.get("error").is_none(), "{result}");
    let mut bytes = fs::read(&archive).unwrap();
    let local = bytes
        .windows(4)
        .position(|window| window == b"PK\x03\x04")
        .unwrap();
    let central = bytes
        .windows(4)
        .position(|window| window == b"PK\x01\x02")
        .unwrap();
    bytes[local + 14] ^= 0xff;
    bytes[central + 16] ^= 0xff;
    fs::write(&archive, &bytes).unwrap();

    let all = [
        "rust-zip",
        "rust-tar",
        "sevenz-turbo",
        "rar-rs",
        "pigzpp",
        "arcmax",
        "xp3",
        "appimage",
        "antares",
        "isomage",
        "libarchive",
        "sevenzip",
    ];
    let mut backends = vec!["rust-zip", "pigzpp", "libarchive"];
    if !cfg!(target_os = "windows") {
        backends.push("sevenzip");
    }
    for backend in backends {
        let disabled: Vec<_> = all.iter().copied().filter(|id| *id != backend).collect();
        let items = json!([{"fullPath": "crc.txt", "isDirectory": false}]);
        let denied_dest = fx.p(&format!("denied-{backend}"));
        fs::create_dir_all(&denied_dest).unwrap();
        let denied = run(json!({
            "operation": "extract", "archive": archive, "allowCrcErrors": false,
            "backendOrder": [backend], "disabledBackends": disabled,
            "items": items, "destination": denied_dest
        }));
        assert!(denied.get("error").is_some(), "{backend}: {denied}");

        let allowed_dest = fx.p(&format!("allowed-{backend}"));
        fs::create_dir_all(&allowed_dest).unwrap();
        let allowed = run(json!({
            "operation": "extract", "archive": archive, "allowCrcErrors": true,
            "backendOrder": [backend], "disabledBackends": disabled,
            "items": items, "destination": allowed_dest
        }));
        assert!(allowed.get("error").is_none(), "{backend}: {allowed}");
        assert_eq!(
            fs::read(Path::new(&allowed_dest).join("crc.txt")).unwrap(),
            content,
            "{backend}"
        );

        let tested = run(json!({
            "operation": "test", "archive": archive, "allowCrcErrors": true,
            "backendOrder": [backend], "disabledBackends": disabled
        }));
        assert_eq!(tested["ok"], false, "{backend}: {tested}");
        assert_eq!(tested["errors"][0]["kind"], "crc", "{backend}: {tested}");
    }
}

#[test]
fn crc_error_access_option_works_for_pigzpp_gzip_streams() {
    let fx = Fixture::new();
    let archive = fx.p("crc.tar.gz");
    let result = run(json!({
        "operation": "create", "archive": archive, "format": "tar.gz",
        "paths": [fx.p("src/a.txt")]
    }));
    assert!(result.get("error").is_none(), "{result}");
    let mut bytes = fs::read(&archive).unwrap();
    let crc_offset = bytes.len() - 8;
    bytes[crc_offset] ^= 0xff;
    fs::write(&archive, &bytes).unwrap();

    let all = [
        "rust-zip",
        "rust-tar",
        "sevenz-turbo",
        "rar-rs",
        "pigzpp",
        "arcmax",
        "xp3",
        "appimage",
        "antares",
        "isomage",
        "libarchive",
        "sevenzip",
    ];
    let disabled: Vec<_> = all.iter().copied().filter(|id| *id != "pigzpp").collect();
    let items = json!([{"fullPath": "a.txt", "isDirectory": false}]);
    let denied_dest = fx.p("denied-gzip");
    fs::create_dir_all(&denied_dest).unwrap();
    let denied = run(json!({
        "operation": "extract", "archive": archive, "allowCrcErrors": false,
        "backendOrder": ["pigzpp"], "disabledBackends": disabled,
        "items": items, "destination": denied_dest
    }));
    assert!(denied.get("error").is_some(), "{denied}");

    let allowed_dest = fx.p("allowed-gzip");
    fs::create_dir_all(&allowed_dest).unwrap();
    let allowed = run(json!({
        "operation": "extract", "archive": archive, "allowCrcErrors": true,
        "backendOrder": ["pigzpp"], "disabledBackends": disabled,
        "items": items, "destination": allowed_dest
    }));
    assert!(allowed.get("error").is_none(), "{allowed}");
    assert_eq!(
        fs::read(Path::new(&allowed_dest).join("a.txt")).unwrap(),
        b"hello world"
    );
}

#[test]
fn progress_and_cancellation_during_staging() {
    let fx = Fixture::new();
    let archive = fx.p("large.zip");
    let payload = vec![b'Z'; 64 * 1024 * 1024];
    fs::write(fx.p("large.bin"), &payload).unwrap();
    let result = run(json!({
        "operation": "create", "archive": archive, "format": "zip",
        "paths": [fx.p("large.bin")], "compressionLevel": 0
    }));
    assert!(result.get("error").is_none(), "{result}");

    let token = "test-staging-cancel-token";
    let request = json!({
        "operation": "stage", "archive": archive,
        "items": [{"fullPath": "large.bin", "name": "large.bin", "isDirectory": false}]
    })
    .to_string();
    let worker_token = token.to_string();
    let handle = std::thread::spawn(move || run_json_with_progress(&request, &worker_token));
    let mut saw_progress = false;
    let mut ever_found = false;
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(3);
    while std::time::Instant::now() < deadline {
        let state: Value =
            serde_json::from_str(&antares_core::progress::progress_json(token)).unwrap();
        if state["found"] == true {
            ever_found = true;
            if state["done"].as_i64().unwrap_or(0) > 0 {
                saw_progress = true;
                antares_core::progress::cancel(token);
                break;
            }
        } else if ever_found {
            break;
        }
        std::thread::yield_now();
    }
    let response: Value = serde_json::from_str(&handle.join().unwrap()).unwrap();
    if saw_progress {
        assert_eq!(response["cancelled"], true, "{response}");
        assert!(response.get("error").is_some());
    }
    let after: Value = serde_json::from_str(&antares_core::progress::progress_json(token)).unwrap();
    assert_eq!(after["found"], false);
}

#[test]
fn rejects_path_traversal_and_invalid_requests() {
    let fx = Fixture::new();
    let archive = fx.p("ok.zip");
    let result = run(json!({
        "operation": "create", "archive": archive, "format": "zip",
        "paths": [fx.p("src/a.txt")]
    }));
    assert!(result.get("error").is_none(), "{result}");
    let result = run(json!({
        "operation": "extract", "archive": archive,
        "items": [{"fullPath": "../escape", "isDirectory": false}],
        "destination": fx.p("dest")
    }));
    assert!(result.get("error").is_some());
    let result = run(json!({"operation": "nonsense", "archive": archive}));
    assert!(result.get("error").is_some());
    let parsed: Value = serde_json::from_str(&run_json("not json")).unwrap();
    assert!(parsed.get("error").is_some());
}

#[test]
fn rust_backends_fallback_when_system_backends_disabled() {
    fn rust_only(mut request: Value) -> Value {
        request["backendOrder"] = json!(["rust-zip", "rust-tar", "libarchive", "sevenzip"]);
        request["disabledBackends"] = json!(["libarchive", "sevenzip"]);
        request
    }

    let fx = Fixture::new();
    let zip = fx.p("rust.zip");
    let result = run(rust_only(json!({
        "operation": "create", "archive": zip, "format": "zip",
        "paths": [fx.p("src/a.txt"), fx.p("data")], "compressionLevel": 6
    })));
    assert!(result.get("error").is_none(), "{result}");
    assert!(has_entry(&result, "a.txt"));
    assert!(has_entry(&result, "data/nested/y.txt"));
    assert_eq!(result["writable"], false);

    let read = run(rust_only(json!({"operation": "read", "archive": zip})));
    assert!(read.get("error").is_none(), "{read}");
    assert!(has_entry(&read, "data/x.txt"));

    let destination = fx.p("rust-zip-out");
    fs::create_dir_all(&destination).unwrap();
    let extracted = run(rust_only(json!({
        "operation": "extract", "archive": zip,
        "items": [{"fullPath": "data", "name": "data", "isDirectory": true}],
        "destination": destination
    })));
    assert!(extracted.get("error").is_none(), "{extracted}");
    assert_eq!(
        fs::read(fx.p("rust-zip-out/data/nested/y.txt")).unwrap(),
        b"why"
    );

    let preview_dir = fx.p("rust-preview");
    fs::create_dir_all(&preview_dir).unwrap();
    let options = json!({
        "backendOrder": ["rust-zip", "rust-tar", "libarchive", "sevenzip"],
        "disabledBackends": ["libarchive", "sevenzip"]
    })
    .to_string();
    let response = previews_extract_json(
        &zip,
        &json!([{"fullPath": "a.txt"}]).to_string(),
        "",
        &preview_dir,
        &options,
    );
    let previews: Value = serde_json::from_str(&response).unwrap();
    assert_eq!(previews.as_array().unwrap().len(), 1, "{previews}");
    assert_eq!(
        fs::read(previews[0]["file"].as_str().unwrap()).unwrap(),
        b"hello world"
    );

    for (format, name) in [("tar", "rust.tar"), ("tar.gz", "rust.tar.gz")] {
        let archive = fx.p(name);
        let created = run(rust_only(json!({
            "operation": "create", "archive": archive, "format": format,
            "paths": [fx.p("src/a.txt"), fx.p("data")]
        })));
        assert!(created.get("error").is_none(), "{format}: {created}");
        assert!(has_entry(&created, "data/nested/y.txt"), "{format}");
        let read = run(rust_only(json!({"operation": "read", "archive": archive})));
        assert!(read.get("error").is_none(), "{format}: {read}");
        if format == "tar.gz" {
            assert_eq!(read["writable"], false);
            let props = run(rust_only(
                json!({"operation": "properties", "archive": archive}),
            ));
            assert_eq!(props["archiveType"], "Tar archive (gzip-compressed)");
            assert_eq!(props["compression"], "GZip");
        }
        let out = fx.p(&format!("rust-out-{format}"));
        fs::create_dir_all(&out).unwrap();
        let extracted = run(rust_only(json!({
            "operation": "extract", "archive": archive,
            "items": [{"fullPath": "a.txt", "name": "a.txt", "isDirectory": false}],
            "destination": out
        })));
        assert!(extracted.get("error").is_none(), "{format}: {extracted}");
        assert_eq!(
            fs::read(fx.p(&format!("rust-out-{format}/a.txt"))).unwrap(),
            b"hello world"
        );
    }

    let all_disabled = run(json!({
        "operation": "read", "archive": zip,
        "disabledBackends": ["libarchive", "sevenzip", "rust-zip", "rust-tar", "sevenz-turbo", "pigzpp", "rar-rs", "arcmax"]
    }));
    assert!(all_disabled.get("error").is_some(), "{all_disabled}");
}

#[test]
fn preview_size_limit_can_be_configured() {
    let fx = Fixture::new();
    let archive = fx.p("preview-limit.zip");
    let created = run(json!({
        "operation": "create", "archive": archive, "format": "zip",
        "paths": [fx.p("src/a.txt")]
    }));
    assert!(created.get("error").is_none(), "{created}");

    let preview_dir = fx.p("preview-limit-out");
    fs::create_dir_all(&preview_dir).unwrap();
    let entries = json!([{"fullPath": "a.txt"}]).to_string();

    let too_small = json!({"previewSizeLimitBytes": 5}).to_string();
    let response = previews_extract_json(&archive, &entries, "", &preview_dir, &too_small);
    let previews: Value = serde_json::from_str(&response).unwrap();
    assert_eq!(previews.as_array().unwrap().len(), 0, "{previews}");

    let unlimited = json!({"previewSizeLimitBytes": -1}).to_string();
    let response = previews_extract_json(&archive, &entries, "", &preview_dir, &unlimited);
    let previews: Value = serde_json::from_str(&response).unwrap();
    assert_eq!(previews.as_array().unwrap().len(), 1, "{previews}");

    let enough = json!({"previewSizeLimitBytes": 11}).to_string();
    let response = previews_extract_json(&archive, &entries, "", &preview_dir, &enough);
    let previews: Value = serde_json::from_str(&response).unwrap();
    assert_eq!(previews.as_array().unwrap().len(), 1, "{previews}");
}

#[test]
fn rar_rs_reads_and_extracts_without_rar_creation() {
    let fx = Fixture::new();
    let disabled = json!([
        "libarchive", "sevenzip", "rust-zip", "rust-tar", "sevenz-turbo",
        "pigzpp", "arcmax", "xp3", "appimage", "antares", "isomage"
    ]);
    let archive = fx.p("测试.rar");
    fs::write(&archive, include_bytes!("fixtures/rar5-sample.rar")).unwrap();
    let props =
        run(json!({"operation":"properties", "archive":archive, "disabledBackends":disabled}));
    assert_eq!(props["archiveType"], "RAR archive", "{props}");
    let extracted = run(
        json!({"operation":"extract", "archive":archive, "disabledBackends":disabled,
        "items":[{"fullPath":"data", "isDirectory":true}], "destination":fx.p("out")}),
    );
    assert!(extracted.get("error").is_none(), "{extracted}");
    assert!(Path::new(&fx.p("out/data/empty")).is_dir());
    assert_eq!(
        fs::read(fx.p("out/data/中文.txt")).unwrap(),
        b"archive data".repeat(4000)
    );

    // Creating RAR archives is intentionally unsupported.
    let denied = run(json!({
        "operation": "create", "archive": fx.p("new.rar"), "format": "rar",
        "paths": [fx.p("data")], "disabledBackends": disabled
    }));
    assert!(denied.get("error").is_some(), "{denied}");
    assert!(!Path::new(&fx.p("new.rar")).exists());
}

#[test]
fn rar_rs_reads_password_protected_hidden_names() {
    let fx = Fixture::new();
    let archive = fx.p("encrypted.rar");
    fs::write(&archive, include_bytes!("fixtures/rar5-encrypted.rar")).unwrap();
    for password in ["", "wrong"] {
        let denied = run(json!({"operation":"read", "archive":archive, "password":password}));
        assert_eq!(denied["passwordRequired"], true, "{denied}");
    }
    let read = run(json!({"operation":"read", "archive":archive, "password":"test-pass"}));
    assert!(read.get("error").is_none(), "{read}");
    assert!(has_entry(&read, "中文.txt"), "{read}");
    let staged = run(json!({
        "operation":"stage", "archive":archive, "password":"test-pass",
        "disabledBackends":["sevenzip", "libarchive"], "items":read["entries"]
    }));
    assert!(staged.get("error").is_none(), "{staged}");
    assert_eq!(
        fs::read(staged["path"].as_str().unwrap()).unwrap(),
        b"archive data".repeat(4000)
    );
    fs::remove_dir_all(staged["stagingDirectory"].as_str().unwrap()).unwrap();
}

#[test]
fn pigzpp_zip_interoperates_with_zip_rs() {
    let fx = Fixture::new();
    fs::write(fx.p("data/中文.txt"), b"Antares".repeat(90000)).unwrap();
    fs::create_dir(fx.p("data/empty")).unwrap();
    for (writer, reader, level) in [
        ("rust-zip", "pigzpp", 5),
        ("pigzpp", "rust-zip", 5),
        ("pigzpp", "pigzpp", 0),
    ] {
        let archive = fx.p(&format!("测试-{writer}-{level}.zip"));
        let disable = |kind: &str| {
            json!([
                "libarchive",
                "sevenzip",
                if kind == "pigzpp" {
                    "rust-zip"
                } else {
                    "pigzpp"
                }
            ])
        };
        let created = run(
            json!({"operation":"create","archive":archive,"format":"zip","paths":[fx.p("data")],"disabledBackends":disable(writer),"compressionLevel":level}),
        );
        assert!(has_entry(&created, "data/中文.txt"), "{created}");
        let dest = fx.p(&format!("out-{writer}-{level}"));
        let result = run(
            json!({"operation":"extract","archive":archive,"destination":dest,"items":created["entries"],"disabledBackends":disable(reader)}),
        );
        assert!(result.get("error").is_none(), "{result}");
        assert_eq!(
            fs::read(Path::new(&dest).join("data/中文.txt")).unwrap(),
            b"Antares".repeat(90000)
        );
        assert!(Path::new(&dest).join("data/empty").is_dir());
    }
}

#[test]
fn arcmax_reads_classic_crunch_and_checks_freearc_crc() {
    let fx = Fixture::new();
    let archive = fx.p("classic.arc");
    // Produced by ARC 5.21q with `arc ab ref.arc test.txt`.
    fs::write(&archive, include_bytes!("fixtures/crunched.arc")).unwrap();
    let result = run(
        json!({"operation":"extract","archive":archive,"destination":fx.p("out"),"items":[{"fullPath":"test.txt"}]}),
    );
    assert!(result.get("error").is_none(), "{result}");
    assert_eq!(
        fs::read(fx.p("out/test.txt")).unwrap(),
        b"Antares! ".repeat(64)
    );
    let archive = fx.p("stored.arc");
    let created = run(
        json!({"operation":"create","archive":archive,"format":"arc","compressionLevel":0,"paths":[fx.p("src/a.txt"),fx.p("data/x.txt")]}),
    );
    assert!(has_entry(&created, "x.txt"), "{created}");
    let request = json!({"operation":"extract","archive":archive,"destination":fx.p("out"),"items":[{"fullPath":"a.txt"}]});
    let result = run(request.clone());
    assert!(result.get("error").is_none(), "{result}");
    assert_eq!(fs::read(fx.p("out/a.txt")).unwrap(), b"hello world");
    assert!(!Path::new(&fx.p("out/x.txt")).exists());
    let mut bytes = fs::read(&archive).unwrap();
    assert!(bytes.starts_with(b"ArC\x01"));
    let offset = bytes.windows(11).position(|w| w == b"hello world").unwrap();
    bytes[offset] ^= 1;
    fs::write(archive, bytes).unwrap();
    assert!(run(request).get("error").is_some());
    assert_eq!(fs::read(fx.p("out/a.txt")).unwrap(), b"hello world");
}

#[test]
fn arcmax_encrypted_freearc_and_native_container() {
    let fx = Fixture::new();
    let disabled = json!(["sevenzip", "libarchive"]);
    let archive = fx.p("加密.arc");
    fs::create_dir(fx.p("data/empty")).unwrap();
    let created = run(
        json!({"operation":"create","archive":archive,"format":"arc","password":"arc-test","paths":[fx.p("data")],"disabledBackends":disabled}),
    );
    assert!(has_entry(&created, "data/nested/y.txt"), "{created}");
    for password in ["", "incorrect"] {
        let denied = run(
            json!({"operation":"read","archive":archive,"password":password,"disabledBackends":disabled}),
        );
        assert_eq!(denied["passwordRequired"], true, "{denied}");
    }
    let result = run(
        json!({"operation":"extract","archive":archive,"password":"arc-test","destination":fx.p("out"),"items":created["entries"],"disabledBackends":disabled}),
    );
    assert!(result.get("error").is_none(), "{result}");
    assert_eq!(fs::read(fx.p("out/data/nested/y.txt")).unwrap(), b"why");
    assert!(Path::new(&fx.p("out/data/empty")).is_dir());
    let native = fx.p("native.arc");
    let mut writer = arcmax::ArcMaxWriter::new(fs::File::create(&native).unwrap()).unwrap();
    writer.add_file("hello.txt", b"native").unwrap();
    writer.finish().unwrap();
    let result = run(
        json!({"operation":"extract","archive":native,"destination":fx.p("out"),"items":[{"fullPath":"hello.txt"}],"disabledBackends":disabled}),
    );
    assert!(result.get("error").is_none(), "{result}");
    assert_eq!(fs::read(fx.p("out/hello.txt")).unwrap(), b"native");
}

#[test]
fn pigzpp_ffi_streams_tar_and_checks_the_gzip_trailer() {
    let fx = Fixture::new();
    let archive = fx.p("stream.tar.gz");
    let disabled = json!([
        "libarchive",
        "sevenzip",
        "rust-zip",
        "rust-tar",
        "sevenz-turbo"
    ]);
    let bytes: Vec<u8> = (0..1_500_000).map(|i| (i / 197 + i) as u8).collect();
    fs::write(fx.p("data/large.bin"), &bytes).unwrap();
    let created = run(
        json!({"operation":"create", "archive":archive, "format":"tar.gz",
        "paths":[fx.p("data")], "disabledBackends":disabled}),
    );
    assert!(has_entry(&created, "data/large.bin"), "{created}");
    for (name, driver) in [("native", "pigzpp"), ("other", "rust-tar")] {
        let extract = run(json!({"operation":"extract", "archive":archive,
            "backendOrder":[driver], "disabledBackends":["sevenzip", "libarchive"],
            "items":[{"fullPath":"data", "isDirectory":true}], "destination":fx.p(name)}));
        assert!(extract.get("error").is_none(), "{extract}");
        assert_eq!(
            fs::read(fx.p(&format!("{name}/data/large.bin"))).unwrap(),
            bytes
        );
    }
    let mut broken = fs::read(&archive).unwrap();
    let crc = broken.len() - 8;
    broken[crc] ^= 1;
    fs::write(&archive, broken).unwrap();
    let read = run(json!({"operation":"read", "archive":archive, "disabledBackends":disabled}));
    assert!(read.get("error").is_some(), "{read}");
}

#[test]
fn zip_workers_extract_independent_streams_and_skip_unselected_files() {
    let fx = Fixture::new();
    let archive = fx.p("workers.zip");
    let disabled = json!([
        "libarchive",
        "sevenzip",
        "rust-tar",
        "sevenz-turbo",
        "pigzpp"
    ]);
    for i in 0..12u8 {
        fs::write(
            fx.p(&format!("data/{i}.bin")),
            vec![i; 170_000 + i as usize],
        )
        .unwrap();
    }
    let created = run(
        json!({"operation":"create", "archive":archive, "format":"zip",
        "paths":[fx.p("data"),fx.p("src")], "disabledBackends":disabled}),
    );
    assert!(has_entry(&created, "src/a.txt"), "{created}");
    let extract = run(
        json!({"operation":"extract", "archive":archive, "disabledBackends":disabled,
        "items":[{"fullPath":"data", "isDirectory":true}], "destination":fx.p("out")}),
    );
    assert!(extract.get("error").is_none(), "{extract}");
    for i in 0..12u8 {
        assert_eq!(
            fs::read(fx.p(&format!("out/data/{i}.bin"))).unwrap(),
            vec![i; 170_000 + i as usize]
        );
    }
    assert!(!Path::new(&fx.p("out/src/a.txt")).exists());
}

fn write_split_parts(prefix: &str, bytes: &[u8]) {
    let part_size = ((bytes.len() + 2) / 3).max(1);
    let mut index = 1usize;
    for chunk in bytes.chunks(part_size) {
        fs::write(format!("{prefix}.{index:03}").as_str(), chunk).unwrap();
        index += 1;
    }
    assert!(index > 2, "expected at least two split parts");
}

fn make_infozip_split_zip(zip_bytes: &[u8], base: &str) {
    let eocd_abs = zip_bytes
        .windows(4)
        .rposition(|window| window == b"PK\x05\x06")
        .expect("EOCD");
    let total_entries = u16::from_le_bytes([zip_bytes[eocd_abs + 10], zip_bytes[eocd_abs + 11]]);
    let cd_size = u32::from_le_bytes([
        zip_bytes[eocd_abs + 12],
        zip_bytes[eocd_abs + 13],
        zip_bytes[eocd_abs + 14],
        zip_bytes[eocd_abs + 15],
    ]) as usize;
    let cd_offset = u32::from_le_bytes([
        zip_bytes[eocd_abs + 16],
        zip_bytes[eocd_abs + 17],
        zip_bytes[eocd_abs + 18],
        zip_bytes[eocd_abs + 19],
    ]) as usize;
    assert_eq!(cd_offset + cd_size, eocd_abs);
    assert_eq!(
        u16::from_le_bytes([zip_bytes[eocd_abs + 4], zip_bytes[eocd_abs + 5]]),
        0
    );

    // Split the file data into three data volumes, followed by one volume that
    // holds the central directory and EOCD (Info-ZIP / WinZip layout).
    let data_size = cd_offset;
    let data_volumes = if data_size >= 3 { 3 } else { 1 };
    let chunk = (data_size + data_volumes - 1) / data_volumes;
    let mut boundaries = vec![0usize];
    let mut cursor = 0usize;
    for _ in 0..data_volumes {
        cursor = (cursor + chunk).min(data_size);
        boundaries.push(cursor);
    }
    if *boundaries.last().unwrap() != data_size {
        boundaries.push(data_size);
    }
    // boundaries = starts of each volume plus the final end; data volumes are
    // boundaries[i]..boundaries[i+1]; last CD volume starts at data_size.
    let data_volume_count = boundaries.len() - 1;
    let mut volumes: Vec<Vec<u8>> = Vec::new();
    for index in 0..data_volume_count {
        volumes.push(zip_bytes[boundaries[index]..boundaries[index + 1]].to_vec());
    }
    volumes.push(zip_bytes[data_size..].to_vec());
    let cd_disk = volumes.len() - 1;

    // Patch each central directory entry with its volume number and an offset
    // relative to the start of that volume.
    let mut position = 0usize;
    for _ in 0..total_entries {
        let entry_abs = cd_offset + position;
        let local_abs = u32::from_le_bytes([
            zip_bytes[entry_abs + 42],
            zip_bytes[entry_abs + 43],
            zip_bytes[entry_abs + 44],
            zip_bytes[entry_abs + 45],
        ]) as usize;
        let mut disk = 0usize;
        while disk + 1 < data_volume_count && local_abs >= boundaries[disk + 1] {
            disk += 1;
        }
        let relative = (local_abs - boundaries[disk]) as u32;
        let cd_local = entry_abs - data_size;
        let cd_bytes = &mut volumes[cd_disk];
        cd_bytes[cd_local + 34..cd_local + 36].copy_from_slice(&(disk as u16).to_le_bytes());
        cd_bytes[cd_local + 42..cd_local + 46].copy_from_slice(&relative.to_le_bytes());
        let name_len =
            u16::from_le_bytes([zip_bytes[entry_abs + 28], zip_bytes[entry_abs + 29]]) as usize;
        let extra_len =
            u16::from_le_bytes([zip_bytes[entry_abs + 30], zip_bytes[entry_abs + 31]]) as usize;
        let comment_len =
            u16::from_le_bytes([zip_bytes[entry_abs + 32], zip_bytes[entry_abs + 33]]) as usize;
        position += 46 + name_len + extra_len + comment_len;
    }

    // Patch the EOCD in the final volume.
    let eocd_local = eocd_abs - data_size;
    {
        let eocd = &mut volumes[cd_disk];
        eocd[eocd_local + 4..eocd_local + 6].copy_from_slice(&(cd_disk as u16).to_le_bytes());
        eocd[eocd_local + 6..eocd_local + 8].copy_from_slice(&(cd_disk as u16).to_le_bytes());
        eocd[eocd_local + 8..eocd_local + 10].copy_from_slice(&total_entries.to_le_bytes());
        eocd[eocd_local + 16..eocd_local + 20].copy_from_slice(&0u32.to_le_bytes());
    }

    for (index, volume) in volumes.iter().enumerate() {
        let name = if index < cd_disk {
            format!("{base}.z{:02}", index + 1)
        } else {
            format!("{base}.zip")
        };
        fs::write(name, volume).unwrap();
    }
}

#[test]
fn multipart_archives_open_with_builtin_backends() {
    let fx = Fixture::new();
    let zip = fx.p("plain.zip");
    let created = run(json!({
        "operation": "create", "archive": zip, "format": "zip",
        "paths": [fx.p("src/a.txt"), fx.p("data")]
    }));
    assert!(created.get("error").is_none(), "{created}");
    let zip_bytes = fs::read(&zip).unwrap();

    // 7-Zip style raw split ZIP: .zip.001, .zip.002, ...
    let split_zip = fx.p("chunks.zip");
    write_split_parts(&split_zip, &zip_bytes);
    let part1 = format!("{split_zip}.001");
    let read = run(json!({
        "operation": "read", "archive": part1,
        "disabledBackends": ["sevenzip"]
    }));
    assert!(read.get("error").is_none(), "{read}");
    assert!(has_entry(&read, "a.txt"), "{read}");
    assert!(has_entry(&read, "data/nested/y.txt"), "{read}");
    assert_eq!(read["writable"], false);
    let entry = entries(&read)
        .into_iter()
        .find(|entry| entry["fullPath"] == "a.txt")
        .unwrap();
    assert!(!entry["crc32"].as_str().unwrap().is_empty());
    let staged = run(json!({
        "operation": "stage", "archive": part1,
        "disabledBackends": ["sevenzip"],
        "items": [entry]
    }));
    assert!(staged.get("error").is_none(), "{staged}");
    assert_eq!(
        fs::read(staged["path"].as_str().unwrap()).unwrap(),
        b"hello world"
    );
    fs::remove_dir_all(staged["stagingDirectory"].as_str().unwrap()).unwrap();
    let props = run(json!({
        "operation": "properties", "archive": part1,
        "disabledBackends": ["sevenzip"]
    }));
    assert_eq!(props["multiVolume"], true, "{props}");
    assert_eq!(
        props["packedSize"].as_i64().unwrap(),
        zip_bytes.len() as i64
    );

    // A stored entry spanning many volume boundaries must extract cleanly through
    // the built-in Rust ZIP backend.
    let payload: Vec<u8> = (0..120_000usize)
        .map(|index| ((index * 37 + 11) & 0xff) as u8)
        .collect();
    fs::write(fx.p("span.bin"), &payload).unwrap();
    let span_zip = fx.p("span.zip");
    let created = run(json!({
        "operation": "create", "archive": span_zip, "format": "zip",
        "paths": [fx.p("span.bin")], "compressionLevel": 0
    }));
    assert!(created.get("error").is_none(), "{created}");
    let span_bytes = fs::read(&span_zip).unwrap();
    let span_base = fx.p("spanparts.zip");
    for (index, chunk) in span_bytes.chunks(16 * 1024).enumerate() {
        fs::write(format!("{span_base}.{:03}", index + 1), chunk).unwrap();
    }
    let span_stage = run(json!({
        "operation": "stage", "archive": format!("{span_base}.001"),
        "disabledBackends": ["sevenzip"],
        "items": [{"fullPath": "span.bin", "name": "span.bin", "isDirectory": false}]
    }));
    assert!(span_stage.get("error").is_none(), "{span_stage}");
    assert_eq!(
        fs::read(span_stage["path"].as_str().unwrap()).unwrap(),
        payload
    );
    fs::remove_dir_all(span_stage["stagingDirectory"].as_str().unwrap()).unwrap();

    // The same raw split archive must also work through libarchive without 7z.
    let lib_read = run(json!({
        "operation": "read", "archive": part1,
        "disabledBackends": ["sevenzip", "rust-zip", "rust-tar"]
    }));
    assert!(lib_read.get("error").is_none(), "{lib_read}");
    assert!(has_entry(&lib_read, "data/nested/y.txt"), "{lib_read}");
    let lib_stage = run(json!({
        "operation": "stage", "archive": part1,
        "disabledBackends": ["sevenzip", "rust-zip", "rust-tar"],
        "items": [{"fullPath": "data/nested/y.txt", "name": "y.txt", "isDirectory": false}]
    }));
    assert!(lib_stage.get("error").is_none(), "{lib_stage}");
    assert_eq!(
        fs::read(lib_stage["path"].as_str().unwrap()).unwrap(),
        b"why"
    );
    fs::remove_dir_all(lib_stage["stagingDirectory"].as_str().unwrap()).unwrap();

    // Split .7z.001 through sevenz-turbo alone.
    let seven = fx.p("plain.7z");
    let created = run(json!({
        "operation": "create", "archive": seven, "format": "7z",
        "paths": [fx.p("src/a.txt"), fx.p("data")]
    }));
    assert!(created.get("error").is_none(), "{created}");
    let seven_bytes = fs::read(&seven).unwrap();
    let split_seven = fx.p("chunks.7z");
    write_split_parts(&split_seven, &seven_bytes);
    let seven_part1 = format!("{split_seven}.001");
    let seven_read = run(json!({
        "operation": "read", "archive": seven_part1,
        "disabledBackends": ["sevenzip", "libarchive", "rust-zip", "rust-tar", "pigzpp"]
    }));
    assert!(seven_read.get("error").is_none(), "{seven_read}");
    assert!(has_entry(&seven_read, "data/nested/y.txt"), "{seven_read}");
    assert_eq!(seven_read["writable"], false);
    let seven_stage = run(json!({
        "operation": "stage", "archive": seven_part1,
        "disabledBackends": ["sevenzip", "libarchive", "rust-zip", "rust-tar", "pigzpp"],
        "items": [{"fullPath": "data/nested/y.txt", "name": "y.txt", "isDirectory": false}]
    }));
    assert!(seven_stage.get("error").is_none(), "{seven_stage}");
    assert_eq!(
        fs::read(seven_stage["path"].as_str().unwrap()).unwrap(),
        b"why"
    );
    fs::remove_dir_all(seven_stage["stagingDirectory"].as_str().unwrap()).unwrap();

    // Info-ZIP / WinZip layout: .z01, .z02, ..., .zip with per-volume offsets.
    let zsplit_base = fx.p("split");
    make_infozip_split_zip(&zip_bytes, &zsplit_base);
    let zsplit_zip = format!("{zsplit_base}.zip");
    for archive_path in [&zsplit_zip, &format!("{zsplit_base}.z01")] {
        let zread = run(json!({
            "operation": "read", "archive": archive_path,
            "disabledBackends": ["sevenzip"]
        }));
        assert!(zread.get("error").is_none(), "{archive_path}: {zread}");
        assert!(
            has_entry(&zread, "src/a.txt") || has_entry(&zread, "a.txt"),
            "{zread}"
        );
        assert!(has_entry(&zread, "data/nested/y.txt"), "{zread}");
        assert_eq!(zread["writable"], false);
        let all_entries = entries(&zread);
        let out = fx.p(&format!("zsplit-out-{}", archive_path.ends_with(".zip")));
        fs::create_dir_all(&out).unwrap();
        let extracted = run(json!({
            "operation": "extract", "archive": archive_path,
            "disabledBackends": ["sevenzip"],
            "items": all_entries,
            "destination": out
        }));
        assert!(extracted.get("error").is_none(), "{extracted}");
        assert_eq!(
            fs::read(format!("{out}/a.txt")).unwrap_or_default(),
            b"hello world"
        );
        assert_eq!(
            fs::read(format!("{out}/data/x.txt")).unwrap(),
            b"x marks the spot"
        );
        assert_eq!(
            fs::read(format!("{out}/data/nested/y.txt")).unwrap(),
            b"why"
        );
        let zprops = run(json!({
            "operation": "properties", "archive": archive_path,
            "disabledBackends": ["sevenzip"]
        }));
        assert_eq!(zprops["multiVolume"], true, "{zprops}");
    }
}

#[test]
fn appimage_backend_reads_embedded_squashfs() {
    use std::io::{Cursor, Write};
    let fx = Fixture::new();
    let mut filesystem = backhand::FilesystemWriter::default();
    filesystem
        .push_dir("usr", backhand::NodeHeader::default())
        .unwrap();
    filesystem
        .push_dir("usr/bin", backhand::NodeHeader::default())
        .unwrap();
    filesystem
        .push_file(
            Cursor::new(b"embedded payload".to_vec()),
            "usr/bin/demo",
            backhand::NodeHeader {
                permissions: 0o755,
                ..Default::default()
            },
        )
        .unwrap();
    let mut image = Cursor::new(Vec::new());
    filesystem.write(&mut image).unwrap();
    let raw = image.into_inner();
    let archive = fx.p("demo.AppImage");
    let mut file = fs::File::create(&archive).unwrap();
    // Include a decoy magic in the runtime so superblock validation is exercised.
    file.write_all(b"\x7fELF\x02\x01\x01\x00not-a-superblock-hsqs-padding")
        .unwrap();
    file.write_all(&raw).unwrap();
    drop(file);

    let read = run(json!({"operation": "read", "archive": archive}));
    assert!(read.get("error").is_none(), "{read}");
    assert!(has_entry(&read, "usr/bin/demo"), "{read}");
    let out = fx.p("appimage-out");
    fs::create_dir_all(&out).unwrap();
    let extracted = run(json!({
        "operation": "extract", "archive": archive,
        "items": [{"fullPath": "usr/bin/demo", "name": "demo", "isDirectory": false}],
        "destination": out
    }));
    assert!(extracted.get("error").is_none(), "{extracted}");
    assert_eq!(
        fs::read(fx.p("appimage-out/usr/bin/demo")).unwrap(),
        b"embedded payload"
    );
    let tested = run(json!({"operation": "test", "archive": archive}));
    assert_eq!(tested["ok"], true, "{tested}");
    assert_eq!(tested["testedEntries"], 1, "{tested}");
}

#[test]
fn xp3_backend_reads_tool_sample_and_creates_extracts_and_tests() {
    let fx = Fixture::new();
    let sample = fx.p("storycraft-sample.xp3");
    fs::write(&sample, include_bytes!("fixtures/xp3-tool-sample.xp3")).unwrap();
    let read = run(json!({"operation": "read", "archive": sample, "backendOrder": ["xp3"]}));
    assert!(read.get("error").is_none(), "{read}");
    assert!(has_entry(&read, "sample.txt"), "{read}");
    assert_eq!(read["writable"], false);
    let destination = fx.p("sample-out");
    fs::create_dir_all(&destination).unwrap();
    let extracted = run(json!({
        "operation": "extract", "archive": sample, "backendOrder": ["xp3"],
        "items": [{"fullPath": "sample.txt", "name": "sample.txt", "isDirectory": false}],
        "destination": destination
    }));
    assert!(extracted.get("error").is_none(), "{extracted}");
    assert_eq!(fs::read(fx.p("sample-out/sample.txt")).unwrap(), b"Hello world!");

    for (name, level, method) in [("stored.xp3", 0, "Store"), ("compressed.xp3", 6, "Zlib")] {
        let archive = fx.p(name);
        let created = run(json!({
            "operation": "create", "archive": archive, "format": "xp3",
            "compressionLevel": level, "paths": [fx.p("src/a.txt"), fx.p("data")]
        }));
        assert!(created.get("error").is_none(), "{name}: {created}");
        assert_eq!(created["writable"], false);
        assert!(has_entry(&created, "data/nested/y.txt"), "{created}");
        let read = run(json!({"operation": "read", "archive": archive, "backendOrder": ["xp3"]}));
        assert!(read.get("error").is_none(), "{name}: {read}");
        assert!(has_entry(&read, "data/x.txt"), "{name}: {read}");
        let props = run(json!({"operation": "properties", "archive": archive}));
        assert_eq!(props["archiveType"], "XP3 archive", "{props}");
        assert_eq!(props["compression"], method, "{props}");
        let out = fx.p(&format!("{name}-out"));
        fs::create_dir_all(&out).unwrap();
        let extracted = run(json!({
            "operation": "extract", "archive": archive, "backendOrder": ["xp3"],
            "items": [{"fullPath": "data", "name": "data", "isDirectory": true}],
            "destination": out
        }));
        assert!(extracted.get("error").is_none(), "{name}: {extracted}");
        assert_eq!(
            fs::read(fx.p(&format!("{name}-out/data/nested/y.txt"))).unwrap(),
            b"why"
        );
        let tested = run(json!({"operation": "test", "archive": archive}));
        assert_eq!(tested["ok"], true, "{name}: {tested}");
        assert_eq!(tested["testedEntries"], 3, "{name}: {tested}");
    }

    // Standard KiriKiri archives set the 0x80000000 info flag while still
    // storing ordinary Store/Zlib data. This must not be treated as encryption.
    let flagged = fx.p("flagged.xp3");
    let runtime = tokio::runtime::Builder::new_current_thread()
        .build()
        .unwrap();
    runtime.block_on(async {
        let file = tokio::fs::File::create(&flagged).await.unwrap();
        let mut writer = ::xp3::write::XP3Writer::new(
            ::xp3::header::XP3Version::Current { minor: 1 },
            tokio::io::BufWriter::new(file),
        )
        .await
        .unwrap();
        let mut entry = writer.file("flagged.txt".to_string(), true, Some(1)).await.unwrap();
        tokio::io::AsyncWriteExt::write_all(&mut entry, b"readable despite flag")
            .await
            .unwrap();
        entry.finish().await.unwrap();
        writer.finish(Some(1)).await.unwrap();
    });
    let read = run(json!({"operation": "read", "archive": flagged, "backendOrder": ["xp3"]}));
    assert!(read.get("error").is_none(), "{read}");
    assert!(has_entry(&read, "flagged.txt"), "{read}");
    let out = fx.p("flagged-out");
    fs::create_dir_all(&out).unwrap();
    let extracted = run(json!({
        "operation": "extract", "archive": flagged, "backendOrder": ["xp3"],
        "items": [{"fullPath": "flagged.txt", "name": "flagged.txt", "isDirectory": false}],
        "destination": out
    }));
    assert!(extracted.get("error").is_none(), "{extracted}");
    assert_eq!(fs::read(fx.p("flagged-out/flagged.txt")).unwrap(), b"readable despite flag");

    let corrupt = fx.p("stored.xp3");
    let mut bytes = fs::read(&corrupt).unwrap();
    let offset = bytes
        .windows(b"hello world".len())
        .position(|window| window == b"hello world")
        .expect("stored xp3 payload");
    bytes[offset] ^= 1;
    fs::write(&corrupt, bytes).unwrap();
    let failed = run(json!({
        "operation": "test", "archive": corrupt, "backendOrder": ["xp3"]
    }));
    assert_eq!(failed["ok"], false, "{failed}");
    let errors = failed["errors"].as_array().unwrap();
    assert_eq!(errors[0]["kind"], "crc", "{failed}");
}

#[test]
fn test_archive_verifies_contents_and_reports_corruption() {
    let fx = Fixture::new();
    let archive = fx.p("test-check.zip");
    let created = run(json!({
        "operation": "create", "archive": archive, "format": "zip",
        "compressionLevel": 0, "paths": [fx.p("src/a.txt"), fx.p("data")]
    }));
    assert!(created.get("error").is_none(), "{created}");
    let result = run(json!({"operation": "test", "archive": archive}));
    assert_eq!(result["ok"], true, "{result}");
    assert_eq!(result["testedEntries"], 3, "{result}");

    let mut bytes = fs::read(&archive).unwrap();
    let offset = bytes.windows(b"hello world".len()).position(|window| window == b"hello world").unwrap();
    bytes[offset] ^= 1;
    fs::write(&archive, bytes).unwrap();
    let mut cases: Vec<Vec<&str>> = vec![
        Vec::new(),
        vec!["rust-zip", "rust-tar", "pigzpp", "sevenzip"],
        vec!["rust-zip", "rust-tar", "sevenzip"],
    ];
    if !cfg!(target_os = "windows") {
        // The external 7z CLI is only guaranteed on the Linux test environment.
        cases.push(vec!["rust-zip", "rust-tar", "sevenz-turbo", "rar-rs", "pigzpp", "arcmax", "libarchive"]);
    }
    for disabled in cases {
        let failed = run(json!({
            "operation": "test", "archive": archive,
            "allowCrcErrors": true, "disabledBackends": disabled
        }));
        assert_eq!(failed["ok"], false, "{disabled:?}: {failed}");
        let errors = failed["errors"].as_array().unwrap();
        assert!(!errors.is_empty(), "{disabled:?}: {failed}");
        assert_eq!(errors[0]["path"], "a.txt", "{disabled:?}: {failed}");
        assert_eq!(errors[0]["kind"], "crc", "{disabled:?}: {failed}");
    }
}

fn flatpak_test_varuint(output: &mut Vec<u8>, mut value: u64) {
    loop {
        let byte = (value & 0x7f) as u8;
        value >>= 7;
        if value == 0 {
            output.push(byte);
            break;
        }
        output.push(byte | 0x80);
    }
}

fn make_flatpak_bundle() -> Vec<u8> {
    use ostrya_gvariant::{to_bytes, Type, Value as GValue};
    let checksum = |data: &[u8]| -> [u8; 32] { Sha256::digest(data).into() };
    let dict_entry = |key: &str, ty: &str, value: GValue| {
        GValue::Tuple(vec![
            GValue::Str(key.to_string()),
            GValue::variant(Type::parse(ty).unwrap(), value),
        ])
    };
    let big_u32 = |value: u32| GValue::U32(value.swap_bytes());

    let metadata_file = b"[Application]\nname=test\n".to_vec();
    let hello = b"hello flatpak\n".to_vec();
    let link_target = b"hello.txt".to_vec();
    let metadata_checksum = checksum(&metadata_file);
    let hello_checksum = checksum(&hello);
    let link_checksum = checksum(&link_target);

    let dirmeta_value = GValue::Tuple(vec![
        big_u32(0),
        big_u32(0),
        big_u32(0o040755),
        GValue::Array(vec![]),
    ]);
    let dirmeta_bytes = to_bytes(
        &Type::parse("(uuua(ayay))").unwrap(),
        &dirmeta_value,
    )
    .unwrap();
    let dirmeta_checksum = checksum(&dirmeta_bytes);

    let tree_type = Type::parse("(a(say)a(sayay))").unwrap();
    let files_tree_value = GValue::Tuple(vec![
        GValue::Array(vec![
            GValue::Tuple(vec![
                GValue::Str("hello.txt".to_string()),
                GValue::Bytes(hello_checksum.to_vec()),
            ]),
            GValue::Tuple(vec![
                GValue::Str("link".to_string()),
                GValue::Bytes(link_checksum.to_vec()),
            ]),
        ]),
        GValue::Array(vec![]),
    ]);
    let files_tree_bytes = to_bytes(&tree_type, &files_tree_value).unwrap();
    let files_tree_checksum = checksum(&files_tree_bytes);

    let root_tree_value = GValue::Tuple(vec![
        GValue::Array(vec![GValue::Tuple(vec![
            GValue::Str("metadata".to_string()),
            GValue::Bytes(metadata_checksum.to_vec()),
        ])]),
        GValue::Array(vec![GValue::Tuple(vec![
            GValue::Str("files".to_string()),
            GValue::Bytes(files_tree_checksum.to_vec()),
            GValue::Bytes(dirmeta_checksum.to_vec()),
        ])]),
    ]);
    let root_tree_bytes = to_bytes(&tree_type, &root_tree_value).unwrap();
    let root_tree_checksum = checksum(&root_tree_bytes);

    let objects_spec = vec![
        (2u8, root_tree_checksum, root_tree_bytes, None),
        (2u8, files_tree_checksum, files_tree_bytes, None),
        (3u8, dirmeta_checksum, dirmeta_bytes, None),
        (1u8, metadata_checksum, metadata_file, Some(0usize)),
        (1u8, hello_checksum, hello, Some(0usize)),
        (1u8, link_checksum, link_target, Some(1usize)),
    ];
    let modes = GValue::Array(vec![
        GValue::Tuple(vec![big_u32(0), big_u32(0), big_u32(0o100644)]),
        GValue::Tuple(vec![big_u32(0), big_u32(0), big_u32(0o120777)]),
    ]);
    let xattrs = GValue::Array(vec![GValue::Array(vec![])]);
    let mut objects = Vec::new();
    let mut payload = Vec::new();
    let mut ops = Vec::new();
    for (object_type, checksum_bytes, data, mode_index) in objects_spec {
        objects.push(object_type);
        objects.extend_from_slice(&checksum_bytes);
        let offset = payload.len();
        payload.extend_from_slice(&data);
        ops.push(b'S');
        if let Some(mode_index) = mode_index {
            flatpak_test_varuint(&mut ops, mode_index as u64);
            flatpak_test_varuint(&mut ops, 0);
            flatpak_test_varuint(&mut ops, data.len() as u64);
            flatpak_test_varuint(&mut ops, offset as u64);
        } else {
            flatpak_test_varuint(&mut ops, data.len() as u64);
            flatpak_test_varuint(&mut ops, offset as u64);
        }
    }
    let part_value = GValue::Tuple(vec![
        modes,
        xattrs,
        GValue::Bytes(payload),
        GValue::Bytes(ops),
    ]);
    let part_bytes = to_bytes(
        &Type::parse("(a(uuu)aa(ayay)ayay)").unwrap(),
        &part_value,
    )
    .unwrap();
    let compressed = liblzma::encode_all(std::io::Cursor::new(part_bytes.as_slice()), 6).unwrap();
    let part_header = GValue::Tuple(vec![
        GValue::U32(0),
        GValue::Bytes(Sha256::digest(&part_bytes).to_vec()),
        GValue::U64((compressed.len() + 1) as u64),
        GValue::U64(part_bytes.len() as u64),
        GValue::Bytes(objects),
    ]);
    let commit = GValue::Tuple(vec![
        GValue::Array(vec![]),
        GValue::Bytes(vec![]),
        GValue::Array(vec![]),
        GValue::Str(String::new()),
        GValue::Str(String::new()),
        GValue::U64(0),
        GValue::Bytes(root_tree_checksum.to_vec()),
        GValue::Bytes(dirmeta_checksum.to_vec()),
    ]);
    let metadata = GValue::Array(vec![
        dict_entry("flatpak", "u", GValue::U32(0xe5890001)),
        dict_entry("ref", "s", GValue::Str("app/test/x86_64/master".to_string())),
        dict_entry("ostree.endianness", "y", GValue::Byte(b'l')),
        dict_entry(
            "deltas/no/TEST/0",
            "(yay)",
            GValue::Tuple(vec![GValue::Byte(b'x'), GValue::Bytes(compressed)]),
        ),
    ]);
    let superblock = GValue::Tuple(vec![
        metadata,
        GValue::U64(0),
        GValue::Bytes(vec![]),
        GValue::Bytes(checksum(b"commit").to_vec()),
        commit,
        GValue::Bytes(vec![]),
        GValue::Array(vec![part_header]),
        GValue::Array(vec![]),
    ]);
    to_bytes(
        &Type::parse("(a{sv}tayay(a{sv}aya(say)sstayay)aya(uayttay)a(yaytt))").unwrap(),
        &superblock,
    )
    .unwrap()
}

#[test]
fn flatpak_backend_reads_and_extracts_read_only_bundle() {
    let fx = Fixture::new();
    let archive = fx.p("sample.flatpak");
    fs::write(&archive, make_flatpak_bundle()).unwrap();
    let disabled = json!([
        "rust-zip", "rust-tar", "sevenz-turbo", "rar-rs", "pigzpp",
        "arcmax", "xp3", "appimage", "isomage", "libarchive", "sevenzip"
    ]);
    let read = run(json!({
        "operation": "read", "archive": archive,
        "backendOrder": ["antares"], "disabledBackends": disabled
    }));
    assert!(read.get("error").is_none(), "{read}");
    assert_eq!(read["writable"], false, "{read}");
    assert!(has_entry(&read, "metadata"), "{read}");
    assert!(has_entry(&read, "files"), "{read}");
    assert!(has_entry(&read, "files/hello.txt"), "{read}");
    assert!(has_entry(&read, "files/link"), "{read}");
    let entries = entries(&read);
    let hello_entry = entries
        .iter()
        .find(|entry| entry["fullPath"] == "files/hello.txt")
        .unwrap();
    assert_eq!(hello_entry["size"], 14, "{read}");
    assert_eq!(hello_entry["mode"], "-rw-r--r--", "{read}");
    let link_entry = entries
        .iter()
        .find(|entry| entry["fullPath"] == "files/link")
        .unwrap();
    assert_eq!(link_entry["mode"], "lrwxrwxrwx", "{read}");
    assert_eq!(link_entry["linkTarget"], "hello.txt", "{read}");

    let destination = fx.p("flatpak-out");
    fs::create_dir_all(&destination).unwrap();
    let extracted = run(json!({
        "operation": "extract", "archive": archive,
        "backendOrder": ["antares"], "disabledBackends": disabled,
        "items": [{"fullPath": "files", "isDirectory": true}],
        "destination": destination
    }));
    assert!(extracted.get("error").is_none(), "{extracted}");
    assert_eq!(
        fs::read(Path::new(&destination).join("files/hello.txt")).unwrap(),
        b"hello flatpak\n"
    );
    #[cfg(unix)]
    assert_eq!(
        fs::read_link(Path::new(&destination).join("files/link")).unwrap(),
        Path::new("hello.txt")
    );

    let tested = run(json!({
        "operation": "test", "archive": archive,
        "backendOrder": ["antares"], "disabledBackends": disabled
    }));
    assert_eq!(tested["ok"], true, "{tested}");
    assert_eq!(tested["testedEntries"], 2, "{tested}");
}

fn build_test_asar() -> Vec<u8> {
    let header = json!({
        "files": {
            "dir": { "files": {
                "nested.txt": { "size": 6, "offset": "21" }
            } },
            "hello.txt": { "size": 11, "offset": "0" },
            "link.txt": { "link": "hello.txt" },
            "run.sh": { "size": 10, "offset": "11", "executable": true },
            "unpacked.bin": { "size": 7, "unpacked": true }
        }
    });
    let json_bytes = serde_json::to_vec(&header).unwrap();
    let padded = (json_bytes.len() + 3) & !3;
    let mut output = Vec::new();
    output.extend_from_slice(&4u32.to_le_bytes());
    output.extend_from_slice(&((padded as u32) + 8).to_le_bytes());
    output.extend_from_slice(&((padded as u32) + 4).to_le_bytes());
    output.extend_from_slice(&(json_bytes.len() as u32).to_le_bytes());
    output.extend_from_slice(&json_bytes);
    output.resize(16 + padded, 0);
    output.extend_from_slice(b"hello asar\n");
    output.extend_from_slice(b"#!/bin/sh\n");
    output.extend_from_slice(b"nested");
    output
}

#[test]
fn asar_backend_reads_and_extracts_entries() {
    let fx = Fixture::new();
    let archive = fx.p("app.asar");
    fs::write(&archive, build_test_asar()).unwrap();
    let unpacked_dir = format!("{archive}.unpacked");
    fs::create_dir_all(&unpacked_dir).unwrap();
    fs::write(format!("{unpacked_dir}/unpacked.bin"), b"extdata").unwrap();
    let backend = json!({
        "backendOrder": ["antares"],
        "disabledBackends": [
            "rust-zip", "rust-tar", "sevenz-turbo", "rar-rs", "pigzpp",
            "arcmax", "xp3", "appimage", "isomage", "libarchive", "sevenzip"
        ]
    });
    let mut read_request = backend.clone();
    read_request["operation"] = json!("read");
    read_request["archive"] = json!(archive);
    let read = run(read_request);
    assert!(read.get("error").is_none(), "{read}");
    assert_eq!(read["writable"], false, "{read}");
    assert!(has_entry(&read, "dir/nested.txt"), "{read}");
    assert!(has_entry(&read, "hello.txt"), "{read}");
    assert!(has_entry(&read, "link.txt"), "{read}");
    assert!(has_entry(&read, "run.sh"), "{read}");
    assert!(has_entry(&read, "unpacked.bin"), "{read}");
    let all = entries(&read);
    let run_entry = all.iter().find(|entry| entry["fullPath"] == "run.sh").unwrap();
    assert_eq!(run_entry["mode"], "-rwxr-xr-x", "{read}");
    let link_entry = all.iter().find(|entry| entry["fullPath"] == "link.txt").unwrap();
    assert_eq!(link_entry["mode"], "lrwxrwxrwx", "{read}");
    assert_eq!(link_entry["linkTarget"], "hello.txt", "{read}");

    let destination = fx.p("asar-out");
    fs::create_dir_all(&destination).unwrap();
    let extracted = run(json!({
        "operation": "extract", "archive": archive,
        "backendOrder": ["antares"],
        "disabledBackends": [
            "rust-zip", "rust-tar", "sevenz-turbo", "rar-rs", "pigzpp",
            "arcmax", "xp3", "appimage", "isomage", "libarchive", "sevenzip"
        ],
        "items": [
            {"fullPath": "dir", "isDirectory": true},
            {"fullPath": "hello.txt", "isDirectory": false},
            {"fullPath": "run.sh", "isDirectory": false},
            {"fullPath": "unpacked.bin", "isDirectory": false}
        ],
        "destination": destination
    }));
    assert!(extracted.get("error").is_none(), "{extracted}");
    assert_eq!(fs::read(Path::new(&destination).join("dir/nested.txt")).unwrap(), b"nested");
    assert_eq!(fs::read(Path::new(&destination).join("hello.txt")).unwrap(), b"hello asar\n");
    assert_eq!(fs::read(Path::new(&destination).join("run.sh")).unwrap(), b"#!/bin/sh\n");
    assert_eq!(fs::read(Path::new(&destination).join("unpacked.bin")).unwrap(), b"extdata");

    let props = run(json!({
        "operation": "properties", "archive": archive,
        "backendOrder": ["antares"],
        "disabledBackends": [
            "rust-zip", "rust-tar", "sevenz-turbo", "rar-rs", "pigzpp",
            "arcmax", "xp3", "appimage", "isomage", "libarchive", "sevenzip"
        ]
    }));
    assert_eq!(props["archiveType"], "ASAR archive", "{props}");
    assert_eq!(props["readOnly"], true, "{props}");
}

fn build_test_iso() -> Vec<u8> {
    const S: usize = 2048;
    let mut img = vec![0u8; S * 20];
    let pvd = 16 * S;
    img[pvd] = 1;
    img[pvd + 1..pvd + 6].copy_from_slice(b"CD001");
    img[pvd + 6] = 1;
    let root_off = pvd + 156;
    img[root_off] = 34;
    img[root_off + 2..root_off + 6].copy_from_slice(&18u32.to_le_bytes());
    img[root_off + 6..root_off + 10].copy_from_slice(&18u32.to_be_bytes());
    img[root_off + 10..root_off + 14].copy_from_slice(&(S as u32).to_le_bytes());
    img[root_off + 14..root_off + 18].copy_from_slice(&(S as u32).to_be_bytes());
    img[root_off + 25] = 0x02;
    img[root_off + 32] = 1;
    img[root_off + 33] = 0;
    let vdst = 17 * S;
    img[vdst] = 255;
    img[vdst + 1..vdst + 6].copy_from_slice(b"CD001");
    let dir = 18 * S;
    for (index, name) in [(0usize, 0u8), (1, 1)] {
        let offset = dir + index * 34;
        img[offset] = 34;
        img[offset + 2..offset + 6].copy_from_slice(&18u32.to_le_bytes());
        img[offset + 6..offset + 10].copy_from_slice(&18u32.to_be_bytes());
        img[offset + 10..offset + 14].copy_from_slice(&(S as u32).to_le_bytes());
        img[offset + 14..offset + 18].copy_from_slice(&(S as u32).to_be_bytes());
        img[offset + 25] = 0x02;
        img[offset + 32] = 1;
        img[offset + 33] = name;
    }
    let entry = dir + 68;
    let name = b"HELLO.TXT;1";
    img[entry] = (33 + name.len()) as u8;
    img[entry + 2..entry + 6].copy_from_slice(&19u32.to_le_bytes());
    img[entry + 6..entry + 10].copy_from_slice(&19u32.to_be_bytes());
    img[entry + 10..entry + 14].copy_from_slice(&11u32.to_le_bytes());
    img[entry + 14..entry + 18].copy_from_slice(&11u32.to_be_bytes());
    img[entry + 25] = 0;
    img[entry + 32] = name.len() as u8;
    img[entry + 33..entry + 33 + name.len()].copy_from_slice(name);
    img[19 * S..19 * S + 11].copy_from_slice(b"Hello World");
    img
}

fn build_test_wim() -> Vec<u8> {
    let xml = "<WIM><IMAGE INDEX=\"1\"><NAME>Windows Test</NAME><TOTALBYTES>12345</TOTALBYTES></IMAGE></WIM>";
    let mut xml_bytes = Vec::new();
    xml_bytes.extend_from_slice(&0xFEFFu16.to_le_bytes());
    for unit in xml.encode_utf16() {
        xml_bytes.extend_from_slice(&unit.to_le_bytes());
    }
    let mut header = vec![0u8; 208];
    header[0..8].copy_from_slice(b"MSWIM\0\0\0");
    header[8..12].copy_from_slice(&208u32.to_le_bytes());
    header[12..16].copy_from_slice(&0x0001_0900u32.to_le_bytes());
    header[20..24].copy_from_slice(&32768u32.to_le_bytes());
    header[40..42].copy_from_slice(&1u16.to_le_bytes());
    header[42..44].copy_from_slice(&1u16.to_le_bytes());
    header[44..48].copy_from_slice(&1u32.to_le_bytes());
    let xml_len = xml_bytes.len() as u64;
    header[72..80].copy_from_slice(&xml_len.to_le_bytes());
    header[80..88].copy_from_slice(&208u64.to_le_bytes());
    header[88..96].copy_from_slice(&xml_len.to_le_bytes());
    header.extend_from_slice(&xml_bytes);
    header
}

#[test]
fn isomage_backend_reads_iso_and_wim_images() {
    let fx = Fixture::new();
    let iso = fx.p("disc.iso");
    fs::write(&iso, build_test_iso()).unwrap();
    let disabled = json!([
        "rust-zip", "rust-tar", "sevenz-turbo", "rar-rs", "pigzpp",
        "arcmax", "xp3", "appimage", "antares", "libarchive", "sevenzip"
    ]);
    let read = run(json!({
        "operation": "read", "archive": iso,
        "backendOrder": ["isomage"], "disabledBackends": disabled
    }));
    assert!(read.get("error").is_none(), "{read}");
    assert_eq!(read["writable"], false, "{read}");
    assert!(has_entry(&read, "HELLO.TXT"), "{read}");
    let props = run(json!({
        "operation": "properties", "archive": iso,
        "backendOrder": ["isomage"], "disabledBackends": disabled
    }));
    assert_eq!(props["archiveType"], "ISO 9660 image", "{props}");
    let destination = fx.p("iso-out");
    fs::create_dir_all(&destination).unwrap();
    let extracted = run(json!({
        "operation": "extract", "archive": iso,
        "backendOrder": ["isomage"], "disabledBackends": disabled,
        "items": [{"fullPath": "HELLO.TXT", "isDirectory": false}],
        "destination": destination
    }));
    assert!(extracted.get("error").is_none(), "{extracted}");
    assert_eq!(fs::read(Path::new(&destination).join("HELLO.TXT")).unwrap(), b"Hello World");
    let tested = run(json!({
        "operation": "test", "archive": iso,
        "backendOrder": ["isomage"], "disabledBackends": disabled
    }));
    assert_eq!(tested["ok"], true, "{tested}");

    let wim = fx.p("install.wim");
    fs::write(&wim, build_test_wim()).unwrap();
    let read = run(json!({
        "operation": "read", "archive": wim,
        "backendOrder": ["isomage"], "disabledBackends": disabled
    }));
    assert!(read.get("error").is_none(), "{read}");
    assert_eq!(read["writable"], false, "{read}");
    assert!(has_entry(&read, "Windows Test"), "{read}");
    let props = run(json!({
        "operation": "properties", "archive": wim,
        "backendOrder": ["isomage"], "disabledBackends": disabled
    }));
    assert_eq!(props["archiveType"], "WIM image", "{props}");
}

fn hfs_record(parent: u32, name: &str, data: &[u8]) -> Vec<u8> {
    let mut units = Vec::new();
    for unit in name.encode_utf16() {
        units.extend_from_slice(&unit.to_be_bytes());
    }
    let key_length = 6 + units.len();
    let mut record = Vec::new();
    record.extend_from_slice(&(key_length as u16).to_be_bytes());
    record.extend_from_slice(&parent.to_be_bytes());
    record.extend_from_slice(&((units.len() / 2) as u16).to_be_bytes());
    record.extend_from_slice(&units);
    record.extend_from_slice(data);
    record
}

fn hfs_folder(parent: u32, name: &str, cnid: u32) -> Vec<u8> {
    let mut data = vec![0u8; 88];
    data[0..2].copy_from_slice(&1u16.to_be_bytes());
    data[8..12].copy_from_slice(&cnid.to_be_bytes());
    hfs_record(parent, name, &data)
}

fn hfs_file(parent: u32, name: &str, cnid: u32, mode: u16, size: u64, extents: &[(u32, u32)]) -> Vec<u8> {
    let mut data = vec![0u8; 248];
    data[0..2].copy_from_slice(&2u16.to_be_bytes());
    data[8..12].copy_from_slice(&cnid.to_be_bytes());
    data[42..44].copy_from_slice(&mode.to_be_bytes());
    data[88..96].copy_from_slice(&size.to_be_bytes());
    let total_blocks: u32 = extents.iter().map(|(_, count)| *count).sum();
    data[100..104].copy_from_slice(&total_blocks.to_be_bytes());
    for (index, (start, count)) in extents.iter().take(8).enumerate() {
        let offset = 104 + index * 8;
        data[offset..offset + 4].copy_from_slice(&start.to_be_bytes());
        data[offset + 4..offset + 8].copy_from_slice(&count.to_be_bytes());
    }
    hfs_record(parent, name, &data)
}

fn build_test_hfs_image() -> Vec<u8> {
    const BLOCK: usize = 512;
    const VOLUME_BLOCKS: usize = 24;
    const NODE: usize = 2048;
    let mut image = vec![0u8; BLOCK * VOLUME_BLOCKS];

    let header = &mut image[1024..1024 + 512];
    header[0..2].copy_from_slice(&0x482Bu16.to_be_bytes());
    header[2..4].copy_from_slice(&4u16.to_be_bytes());
    header[40..44].copy_from_slice(&(BLOCK as u32).to_be_bytes());
    header[272..280].copy_from_slice(&((NODE * 2) as u64).to_be_bytes());
    header[284..288].copy_from_slice(&((NODE * 2 / BLOCK) as u32).to_be_bytes());
    header[288..292].copy_from_slice(&4u32.to_be_bytes());
    header[292..296].copy_from_slice(&((NODE * 2 / BLOCK) as u32).to_be_bytes());

    // Catalog B-tree header node at block 4.
    let catalog_offset = 4 * BLOCK;
    let header_node = &mut image[catalog_offset..catalog_offset + NODE];
    header_node[8] = 1;
    header_node[10..12].copy_from_slice(&3u16.to_be_bytes());
    header_node[14 + 10..14 + 14].copy_from_slice(&1u32.to_be_bytes());
    header_node[14 + 14..14 + 18].copy_from_slice(&1u32.to_be_bytes());
    header_node[14 + 18..14 + 20].copy_from_slice(&(NODE as u16).to_be_bytes());

    let leaf_offset = catalog_offset + NODE;
    let records = vec![
        hfs_folder(2, "docs", 10),
        hfs_file(10, "readme.txt", 20, 0o100644, 10, &[(14, 1)]),
        hfs_file(2, "big.bin", 21, 0o100644, 1024, &[(16, 1), (18, 1)]),
        hfs_file(2, "root.txt", 22, 0o100755, 5, &[(20, 1)]),
    ];
    let leaf = &mut image[leaf_offset..leaf_offset + NODE];
    leaf[8] = 0xFF;
    leaf[10..12].copy_from_slice(&(records.len() as u16).to_be_bytes());
    let mut cursor = 14usize;
    for (index, record) in records.iter().enumerate() {
        let table_offset = NODE - 2 * (index + 1);
        leaf[table_offset..table_offset + 2].copy_from_slice(&(cursor as u16).to_be_bytes());
        leaf[cursor..cursor + record.len()].copy_from_slice(record);
        cursor += record.len();
    }
    let table_offset = NODE - 2 * (records.len() + 1);
    leaf[table_offset..table_offset + 2].copy_from_slice(&(cursor as u16).to_be_bytes());

    image[14 * BLOCK..14 * BLOCK + 10].copy_from_slice(b"hello hfs\n");
    for offset in 0..512 {
        image[16 * BLOCK + offset] = b'A';
        image[18 * BLOCK + offset] = b'B';
    }
    image[20 * BLOCK..20 * BLOCK + 5].copy_from_slice(b"root!");
    image
}

fn test_base64(data: &[u8]) -> String {
    let alphabet = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut output = String::new();
    for chunk in data.chunks(3) {
        let b0 = chunk[0];
        let b1 = if chunk.len() > 1 { chunk[1] } else { 0 };
        let b2 = if chunk.len() > 2 { chunk[2] } else { 0 };
        output.push(alphabet[(b0 >> 2) as usize] as char);
        output.push(alphabet[(((b0 & 0x03) << 4) | (b1 >> 4)) as usize] as char);
        output.push(if chunk.len() > 1 { alphabet[(((b1 & 0x0f) << 2) | (b2 >> 6)) as usize] as char } else { '=' });
        output.push(if chunk.len() > 2 { alphabet[(b2 & 0x3f) as usize] as char } else { '=' });
    }
    output
}

fn build_test_dmg() -> Vec<u8> {
    use std::io::Write;
    let hfs = build_test_hfs_image();
    let mut encoder = flate2::write::ZlibEncoder::new(Vec::new(), flate2::Compression::default());
    encoder.write_all(&hfs).unwrap();
    let compressed = encoder.finish().unwrap();
    let sectors = (hfs.len() / 512) as u64;

    let mut blkx = vec![0u8; 204];
    blkx[0..4].copy_from_slice(b"mish");
    blkx[4..8].copy_from_slice(&1u32.to_be_bytes());
    blkx[16..24].copy_from_slice(&sectors.to_be_bytes());
    let mut chunk = vec![0u8; 40];
    chunk[0..4].copy_from_slice(&0x8000_0005u32.to_be_bytes());
    chunk[16..24].copy_from_slice(&sectors.to_be_bytes());
    chunk[32..40].copy_from_slice(&(compressed.len() as u64).to_be_bytes());
    blkx.extend_from_slice(&chunk);
    let mut terminator = vec![0u8; 40];
    terminator[0..4].copy_from_slice(&0xffff_ffffu32.to_be_bytes());
    terminator[8..16].copy_from_slice(&sectors.to_be_bytes());
    blkx.extend_from_slice(&terminator);

    let xml = format!(
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?><plist version=\"1.0\"><dict><key>resource-fork</key><dict><key>blkx</key><array><dict><key>CFName</key><string>Test HFS</string><key>Data</key><data>{}</data></dict></array></dict></dict></plist>",
        test_base64(&blkx)
    );
    let xml_offset = compressed.len() as u64;
    let mut output = compressed;
    output.extend_from_slice(xml.as_bytes());
    let mut koly = vec![0u8; 512];
    koly[0..4].copy_from_slice(b"koly");
    koly[4..8].copy_from_slice(&4u32.to_be_bytes());
    koly[8..12].copy_from_slice(&512u32.to_be_bytes());
    koly[32..40].copy_from_slice(&xml_offset.to_be_bytes());
    koly[216..224].copy_from_slice(&xml_offset.to_be_bytes());
    koly[224..232].copy_from_slice(&(xml.len() as u64).to_be_bytes());
    koly[492..500].copy_from_slice(&sectors.to_be_bytes());
    output.extend_from_slice(&koly);
    output
}

#[test]
fn antares_backend_reads_and_extracts_dmg_hfs_image() {
    let fx = Fixture::new();
    let archive = fx.p("test.dmg");
    fs::write(&archive, build_test_dmg()).unwrap();
    let disabled = json!([
        "rust-zip", "rust-tar", "sevenz-turbo", "rar-rs", "pigzpp",
        "arcmax", "xp3", "appimage", "isomage", "libarchive", "sevenzip"
    ]);
    let read = run(json!({
        "operation": "read", "archive": archive,
        "backendOrder": ["antares"], "disabledBackends": disabled
    }));
    assert!(read.get("error").is_none(), "{read}");
    assert_eq!(read["writable"], false, "{read}");
    assert!(has_entry(&read, "docs"), "{read}");
    assert!(has_entry(&read, "docs/readme.txt"), "{read}");
    assert!(has_entry(&read, "big.bin"), "{read}");
    assert!(has_entry(&read, "root.txt"), "{read}");
    let all = entries(&read);
    let root_entry = all.iter().find(|entry| entry["fullPath"] == "root.txt").unwrap();
    assert_eq!(root_entry["mode"], "-rwxr-xr-x", "{read}");
    assert_eq!(root_entry["size"], 5, "{read}");
    let props = run(json!({
        "operation": "properties", "archive": archive,
        "backendOrder": ["antares"], "disabledBackends": disabled
    }));
    assert_eq!(props["archiveType"], "Apple DMG disk image", "{props}");
    assert_eq!(props["readOnly"], true, "{props}");

    let destination = fx.p("dmg-out");
    fs::create_dir_all(&destination).unwrap();
    let extracted = run(json!({
        "operation": "extract", "archive": archive,
        "backendOrder": ["antares"], "disabledBackends": disabled,
        "items": [
            {"fullPath": "docs", "isDirectory": true},
            {"fullPath": "big.bin", "isDirectory": false},
            {"fullPath": "root.txt", "isDirectory": false}
        ],
        "destination": destination
    }));
    assert!(extracted.get("error").is_none(), "{extracted}");
    assert_eq!(fs::read(Path::new(&destination).join("docs/readme.txt")).unwrap(), b"hello hfs\n");
    assert_eq!(fs::read(Path::new(&destination).join("root.txt")).unwrap(), b"root!");
    let big = fs::read(Path::new(&destination).join("big.bin")).unwrap();
    assert_eq!(big.len(), 1024);
    assert!(big[..512].iter().all(|byte| *byte == b'A'));
    assert!(big[512..].iter().all(|byte| *byte == b'B'));

    let tested = run(json!({
        "operation": "test", "archive": archive,
        "backendOrder": ["antares"], "disabledBackends": disabled
    }));
    assert_eq!(tested["ok"], true, "{tested}");
    assert_eq!(tested["testedEntries"], 3, "{tested}");
}
