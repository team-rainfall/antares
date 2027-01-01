//! End-to-end backend benchmark. Never dispatch through automatic fallback: a
//! failed codec must not silently get another implementation's numbers.
use super::*;
use std::time::Instant;
use BackendKind::*;

const MIB: usize = 1024 * 1024;
const FILES: usize = 8;

// First driver writes the common decode fixture for that format, even when
// benchmarking a read-only implementation such as sevenz-turbo.
const SUITES: &[(&str, &[BackendKind])] = &[
    ("zip", &[RustZip, Pigzpp, LibArchive, SevenZip]),
    ("tar.gz", &[RustTar, Pigzpp, LibArchive]),
    ("7z", &[LibArchive, SevenTurbo, SevenZip]),
    ("rar", &[Rar, LibArchive, SevenZip]),
    ("arc", &[ArcMax]),
    ("xp3", &[Xp3]),
];

fn name(kind: BackendKind) -> &'static str {
    match kind {
        RustZip => "zip-rs",
        RustTar => "flate2",
        Pigzpp => "pigzpp",
        Rar => "rar-rs",
        ArcMax => "arcmax",
        Xp3 => "xp3",
        AppImage => "appimage",
        Flatpak => "flatpak",
        Asar => "asar",
        Isomage => "isomage",
        SevenTurbo => "sevenz-turbo",
        LibArchive => "libarchive",
        SevenZip => "7-Zip",
    }
}

fn check(job: Option<&Job>) -> AResult<()> {
    if job.is_some_and(Job::is_cancelled) {
        cancelled()
    } else {
        Ok(())
    }
}

struct Sample {
    roots: Vec<(String, String, bool)>,
    entries: Vec<Value>,
    hashes: Vec<[u8; 32]>,
}

impl Sample {
    fn generate(dir: &Path, size: usize, profile: &str, job: Option<&Job>) -> AResult<Self> {
        let mut roots = Vec::new();
        let mut hashes = Vec::new();
        // Fixed seed and byte order make every run use identical input.
        let mut state = 0x4a95_04ef_1263_80adu64;
        let mut block = [0u8; 65536];
        for i in 0..FILES {
            let binary = profile == "random" || (profile == "mixed" && i % 2 == 1);
            let filename = format!("sample-{i}.{}", if binary { "bin" } else { "txt" });
            let path = dir.join(&filename);
            let mut out = File::create(&path).map_err(archive_io_error)?;
            let mut hash = Sha256::new();
            for _ in 0..size * MIB / FILES / block.len() {
                check(job)?;
                for (n, chunk) in block.chunks_exact_mut(8).enumerate() {
                    state ^= state << 13;
                    state ^= state >> 7;
                    state ^= state << 17;
                    let words = [
                        b"request ",
                        b"source: ",
                        b"archive ",
                        b"content ",
                        b"updated ",
                        b"success ",
                        b"reading ",
                        b"record\n ",
                    ];
                    if binary {
                        chunk.copy_from_slice(&state.to_le_bytes());
                    } else {
                        chunk.copy_from_slice(
                            words[if n % 8 == 7 { 7 } else { state as usize % 7 }],
                        );
                    }
                }
                out.write_all(&block).map_err(archive_io_error)?;
                hash.update(block);
            }
            hashes.push(hash.finalize().into());
            roots.push((filename, path.to_string_lossy().into_owned(), false));
        }
        Ok(Self {
            entries: collect_entries_from_roots(&roots),
            roots,
            hashes,
        })
    }

    fn encode(&self, kind: BackendKind, format: &str, dir: &TempDir) -> AResult<Option<Value>> {
        let output = dir.path().join(format!("sample.{format}"));
        let request = backend::Create {
            output: &output.to_string_lossy(),
            workspace: dir.path(),
            format,
            container: if format == "tar.gz" { "tar" } else { format },
            roots: &self.roots,
            entries: &self.entries,
            level: Some(5),
            password: "",
            hidden: false,
        };
        let start = Instant::now();
        let Some(result) = kind.driver().create(&request) else {
            return Ok(None);
        };
        result?;
        let elapsed = start.elapsed().as_secs_f64() * 1000.;
        let bytes = fs::metadata(&output).map_err(archive_io_error)?.len();
        Ok(Some(json!({"encodeMs":elapsed,"packedBytes":bytes})))
    }

    fn decode(&self, kind: BackendKind, archive: &Path, job: Option<&Job>) -> AResult<(f64, f64)> {
        let output = TempDir::create_temp("antares-decode-")?;
        let path = archive.to_string_lossy();
        let start = Instant::now();
        let listing = kind.driver().list(&path, "", job)?;
        let list_ms = start.elapsed().as_secs_f64() * 1000.;
        check(job)?;
        let destination = output.path_string();
        let start = Instant::now();
        kind.driver()
            .extract(&listing, &listing.entries, &destination, "", job)?;
        let decode_ms = start.elapsed().as_secs_f64() * 1000.;
        // Hash verification and temporary directory cleanup are outside the timed interval.
        for ((filename, _, _), expected) in self.roots.iter().zip(&self.hashes) {
            check(job)?;
            let mut file = File::open(output.path().join(filename)).map_err(archive_io_error)?;
            let mut hash = Sha256::new();
            std::io::copy(&mut file, &mut hash).map_err(archive_io_error)?;
            if hash.finalize()[..] != expected[..] {
                return fail("bench.mismatch");
            }
        }
        Ok((list_ms, decode_ms))
    }
}

pub(super) fn run(request: &Value, job: Option<&Job>) -> AResult<Value> {
    let size = request["sizeMiB"]
        .as_u64()
        .filter(|n| (1..=256).contains(n))
        .ok_or_else(|| ArchiveError::new("bench.invalid"))? as usize;
    let profile = str_field(request, "profile");
    let format = str_field(request, "format");
    let backend = str_field(request, "backend");
    let selected =
        |kind: BackendKind| backend == "all" || BackendKind::parse(&backend) == Some(kind);
    let cases: Vec<_> = SUITES
        .iter()
        .copied()
        .filter(|(fmt, kinds)| {
            (format == "all" || format == *fmt) && kinds.iter().copied().any(selected)
        })
        .collect();
    if cases.is_empty() || !matches!(profile.as_str(), "text" | "random" | "mixed") {
        return fail("bench.invalid");
    }
    // Benchmark selection is independent of normal browsing preferences. Disable
    // optional metadata enrichment via the 7z process when measuring libarchive.
    set_behavior(Behavior {
        disabled_backends: SevenZip.bit(),
        ..Behavior::default()
    });
    let input = TempDir::create_temp("antares-benchmark-")?;
    let sample = Sample::generate(input.path(), size, &profile, job)?;
    let mut rows = Vec::new();
    for (fmt, kinds) in cases {
        check(job)?;
        let fixture = TempDir::create_temp("antares-reference-")?;
        let reference = kinds[0];
        if let Some(job) = job {
            job.set_label(&format!("{} · {fmt}", name(reference)));
        }
        let encoded = sample.encode(reference, fmt, &fixture);
        let archive = fixture.path().join(format!("sample.{fmt}"));
        for kind in kinds.iter().copied().filter(|k| selected(*k)) {
            check(job)?;
            if let Some(job) = job {
                job.set_label(&format!("{} · {fmt}", name(kind)));
            }
            let mut row = json!({"backend":name(kind),"format":fmt});
            let result = (|| -> AResult<()> {
                if kind == SevenZip && !seven_zip_available() {
                    return fail("archive.this_operation_requires_7_zip_7z");
                }
                let common = encoded.as_ref().map_err(Clone::clone)?;
                let stats = if kind == reference {
                    common.clone()
                } else {
                    let dir = TempDir::create_temp("antares-encode-")?;
                    sample.encode(kind, fmt, &dir)?
                };
                if let Some(stats) = stats {
                    row["encodeMs"] = stats["encodeMs"].clone();
                    row["packedBytes"] = stats["packedBytes"].clone();
                }
                check(job)?;
                let (list, decode) = sample.decode(kind, &archive, job)?;
                row["listMs"] = json!(list);
                row["decodeMs"] = json!(decode);
                Ok(())
            })();
            check(job)?;
            if let Err(e) = result {
                row["error"] = json!(e.message);
            }
            rows.push(row);
        }
    }
    Ok(json!({"rows":rows,"sizeMiB":size,"profile":profile,"files":FILES}))
}
