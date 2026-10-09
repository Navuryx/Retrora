use retrora_web::pak;
use retrora_web::remote::{safe_name, Manifest, ManifestFile, TAIL_BYTES};
use sha2::{Digest, Sha256};
use std::fs::File;
use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};

const USAGE: &str = "usage: cargo run --release --example manifest -- <Paks folder> [--out manifest.json] [--build 1.8.1] [--sha256]";

struct Options {
    paks: PathBuf,
    out: PathBuf,
    build: String,
    sha256: bool,
}

fn options() -> Result<Options, String> {
    let mut args = std::env::args().skip(1);
    let mut paks = None;
    let mut out = PathBuf::from("manifest.json");
    let mut build = "1.8.1".to_string();
    let mut sha256 = false;
    while let Some(a) = args.next() {
        match a.as_str() {
            "--out" => out = args.next().ok_or("--out needs a path")?.into(),
            "--build" => build = args.next().ok_or("--build needs a name")?,
            "--sha256" => sha256 = true,
            "-h" | "--help" => return Err(USAGE.into()),
            _ if paks.is_none() => paks = Some(PathBuf::from(a)),
            other => return Err(format!("unexpected argument {other:?}\n{USAGE}")),
        }
    }
    let paks = paks.ok_or(USAGE)?;
    if !safe_name(&build) {
        return Err(format!("build name {build:?} must be letters, digits, '.', '_' or '-'"));
    }
    Ok(Options { paks, out, build, sha256 })
}

fn pak_version(path: &Path, size: u64) -> Result<u32, String> {
    let mut f = File::open(path).map_err(|e| format!("{}: {e}", path.display()))?;
    let len = TAIL_BYTES.min(size);
    f.seek(SeekFrom::Start(size - len)).map_err(|e| e.to_string())?;
    let mut tail = vec![0u8; len as usize];
    f.read_exact(&mut tail).map_err(|e| e.to_string())?;
    pak::footer(&tail).map(|(v, _, _)| v).ok_or_else(|| format!("{} has no pak footer", path.display()))
}

fn sha256_of(path: &Path) -> Result<String, String> {
    let mut f = File::open(path).map_err(|e| e.to_string())?;
    let mut hasher = Sha256::new();
    let mut buf = vec![0u8; 8 << 20];
    loop {
        let n = f.read(&mut buf).map_err(|e| e.to_string())?;
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n]);
    }
    Ok(hasher.finalize().iter().map(|b| format!("{b:02x}")).collect())
}

fn run() -> Result<(), String> {
    let o = options()?;
    let mut files = Vec::new();
    let mut names: Vec<_> = std::fs::read_dir(&o.paks).map_err(|e| format!("{}: {e}", o.paks.display()))?.flatten().collect();
    names.sort_by_key(|e| e.file_name());
    for entry in names {
        let name = entry.file_name().to_string_lossy().to_string();
        let meta = entry.metadata().map_err(|e| e.to_string())?;
        if !meta.is_file() || !name.to_ascii_lowercase().ends_with(".pak") {
            continue;
        }
        if !safe_name(&name) {
            eprintln!("skipped {name}: the name has characters a URL would need escaped");
            continue;
        }
        let path = entry.path();
        let version = pak_version(&path, meta.len())?;
        let sha256 = if o.sha256 {
            eprintln!("hashing {name} ({} bytes)", meta.len());
            Some(sha256_of(&path)?)
        } else {
            None
        };
        eprintln!("{name}: {} bytes, pak version {version}", meta.len());
        files.push(ManifestFile { name, size: meta.len(), version: Some(version), sha256 });
    }
    let manifest = Manifest { build: o.build, files };
    manifest.validate()?;
    std::fs::write(&o.out, manifest.to_json() + "\n").map_err(|e| format!("{}: {e}", o.out.display()))?;
    eprintln!("wrote {} ({} paks, {} bytes in total)", o.out.display(), manifest.files.len(), manifest.total_bytes());
    Ok(())
}

fn main() {
    if let Err(e) = run() {
        eprintln!("{e}");
        std::process::exit(1);
    }
}
