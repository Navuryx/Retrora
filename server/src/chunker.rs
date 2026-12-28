//! Build hosting in the chunker manifest format.
//!
//! A build is split into fixed-size chunks, each gzipped and named by the MD5 of its
//! compressed bytes. The manifest lists every chunk plus the MD5 of each original file, so
//! the client can verify what it reassembles. This is the format `retracmp/chunker`
//! produces and consumes, which means a build uploaded here downloads with Retrora's
//! manifest importer and with the original tool unchanged.

use flate2::write::GzEncoder;
use flate2::Compression;
use serde::{Deserialize, Serialize};
#[cfg(test)]
use std::io::Read;
use std::io::Write;
use std::path::{Path, PathBuf};
/// Target chunk size. Big enough that per-request overhead stays low, small enough that a
/// dropped connection only costs a little work.
const CHUNK_SIZE: usize = 8 * 1024 * 1024;

/// The `.acidmanifest` document, matching the field names chunker writes.
///
/// Go marshals these structs with their field names as declared, so the canonical keys
/// are capitalised. The aliases let manifests from other writers be read back.
#[derive(Serialize, Deserialize, Debug, Clone)]
pub struct Manifest {
    #[serde(rename = "ID", alias = "Id", alias = "id")]
    pub id: String,
    #[serde(rename = "Files", alias = "files")]
    pub files: Vec<ManifestFile>,
}

#[derive(Serialize, Deserialize, Debug, Clone)]
pub struct ManifestFile {
    #[serde(rename = "Name", alias = "name")]
    pub name: String,
    /// Path relative to the build root, as the client writes it back out.
    #[serde(rename = "Path", alias = "path", alias = "DisplayPath")]
    pub path: String,
    /// Uppercase MD5 of the original, uncompressed file.
    #[serde(rename = "Hash", alias = "hash")]
    pub hash: String,
    #[serde(rename = "Size", alias = "size")]
    pub size: u64,
    #[serde(rename = "Chunks", alias = "chunks")]
    pub chunks: Vec<ManifestChunk>,
}

#[derive(Serialize, Deserialize, Debug, Clone)]
pub struct ManifestChunk {
    #[serde(rename = "Offset", alias = "offset")]
    pub offset: u64,
    #[serde(rename = "Size", alias = "size")]
    pub size: u64,
    /// Uppercase MD5 of the gzip-compressed chunk, which is also its filename.
    #[serde(rename = "Hash", alias = "hash")]
    pub hash: String,
}

/// Where a build's chunks and manifest live on disk.
pub fn build_dir(storage: &Path, build_id: &str) -> PathBuf {
    storage.join("builds").join(safe_id(build_id))
}

pub fn manifest_path(storage: &Path, build_id: &str) -> PathBuf {
    build_dir(storage, build_id).join("build.acidmanifest")
}

pub fn chunk_path(storage: &Path, build_id: &str, hash: &str) -> PathBuf {
    build_dir(storage, build_id).join(hash)
}

/// Build ids appear in file paths, so keep them to a safe character set.
///
/// Dots are allowed, because ids like `1.7.2` are common and harmless, but a `..` is
/// collapsed so an id can never walk up out of the build folder. Runs of unsafe
/// characters become a single dash to keep the readable part of the id readable.
fn safe_id(id: &str) -> String {
    let mut out = String::with_capacity(id.len());
    for c in id.chars() {
        let keep = c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.');
        if keep {
            out.push(c);
        } else if !out.ends_with('-') {
            out.push('-');
        }
    }
    // Collapse any parent-directory reference that survived.
    while out.contains("..") {
        out = out.replace("..", "-");
    }
    let trimmed = out.trim_matches(|c| c == '-' || c == '.').to_string();
    if trimmed.is_empty() { "build".into() } else { trimmed.chars().take(64).collect() }
}

/// Splits a build folder into chunks and writes the manifest.
///
/// Returns the manifest. Existing chunks whose contents already hash correctly are left
/// alone, so re-uploading an updated build only transfers what changed.
pub fn publish(source: &Path, storage: &Path, build_id: &str) -> Result<Manifest, String> {
    let dest = build_dir(storage, build_id);
    std::fs::create_dir_all(&dest).map_err(|e| format!("Couldn't create the build folder: {e}"))?;

    let mut files = Vec::new();
    for path in walk(source) {
        let relative = path
            .strip_prefix(source)
            .map_err(|_| "Couldn't work out a file's path".to_string())?
            .to_string_lossy()
            .replace('\\', "/");
        if relative.is_empty() || relative.contains("..") {
            continue;
        }

        let raw = std::fs::read(&path).map_err(|e| format!("Couldn't read {}: {e}", path.display()))?;
        let file_hash = md5_upper(&raw);

        let mut chunks = Vec::new();
        for (index, part) in raw.chunks(CHUNK_SIZE).enumerate() {
            let offset = (index * CHUNK_SIZE) as u64;
            let stored = compress_chunk(part)?;
            let hash = md5_upper(&stored);
            let out = chunk_path(storage, build_id, &hash);

            // Skip writing when the chunk is already stored correctly.
            let already = std::fs::read(&out).map(|b| md5_upper(&b) == hash).unwrap_or(false);
            if !already {
                std::fs::write(&out, &stored).map_err(|e| format!("Couldn't write a chunk: {e}"))?;
            }
            chunks.push(ManifestChunk { offset, size: part.len() as u64, hash });
        }

        files.push(ManifestFile {
            name: file_name(&relative),
            path: relative,
            hash: file_hash,
            size: raw.len() as u64,
            chunks,
        });
    }

    if files.is_empty() {
        return Err("That folder has no files to publish.".into());
    }

    let manifest = Manifest { id: safe_id(build_id), files };
    let json = serde_json::to_vec_pretty(&manifest).map_err(|e| format!("Couldn't write the manifest: {e}"))?;
    std::fs::write(manifest_path(storage, build_id), json)
        .map_err(|e| format!("Couldn't write the manifest: {e}"))?;
    Ok(manifest)
}

/// Every file under `root`, in a stable order.
fn walk(root: &Path) -> Vec<PathBuf> {
    let mut out = Vec::new();
    let mut stack = vec![root.to_path_buf()];
    while let Some(dir) = stack.pop() {
        let Ok(entries) = std::fs::read_dir(&dir) else { continue };
        for entry in entries.flatten() {
            let path = entry.path();
            if path.is_dir() {
                stack.push(path);
            } else {
                out.push(path);
            }
        }
    }
    out.sort();
    out
}

fn file_name(relative: &str) -> String {
    relative.rsplit('/').next().unwrap_or(relative).to_string()
}

fn gzip(data: &[u8]) -> Result<Vec<u8>, String> {
    let mut encoder = GzEncoder::new(Vec::new(), Compression::default());
    encoder.write_all(data).map_err(|e| format!("Couldn't compress a chunk: {e}"))?;
    encoder.finish().map_err(|e| format!("Couldn't compress a chunk: {e}"))
}

/// Compresses a chunk with gzip, or stores it raw when gzip does not save at least 5%.
///
/// The launcher checks the gzip magic number (`0x1f, 0x8b`) and passes plain chunks straight
/// through, so already-Oodle-compressed UE5 `.ucas` blocks skip wasted CPU and header bloat
/// while uncompressed `.pak` / `.exe` chunks still shrink heavily.
fn compress_chunk(data: &[u8]) -> Result<Vec<u8>, String> {
    let compressed = gzip(data)?;
    if compressed.len().saturating_mul(100) < data.len().saturating_mul(95) {
        Ok(compressed)
    } else {
        Ok(data.to_vec())
    }
}

/// Returns true for optional UE5 IoStore packages that can be skipped from a minimal core
/// download (`ondemandoptional`, `optional`, `ondemand`, and DX12 `sm6` shader chunks).
pub fn is_optional_chunk_file(relative: &str) -> bool {
    let name = file_name(relative).to_ascii_lowercase();
    if !name.ends_with(".ucas") && !name.ends_with(".utoc") && !name.ends_with(".pak") && !name.ends_with(".sig") {
        return false;
    }
    name.contains("ondemandoptional")
        || name.contains("optional-")
        || name.contains("ondemand-")
        || name.contains("sm6-")
}

/// MD5, uppercased, because that is what the manifest format specifies.
///
/// MD5 is not a security choice here: it identifies chunks so a truncated or mixed-up
/// download is caught, not to resist an attacker.
pub fn md5_upper(data: &[u8]) -> String {
    use md5::{Digest, Md5};
    Md5::digest(data).iter().map(|b| format!("{b:02X}")).collect()
}

/// Reads a published manifest.
pub fn load_manifest(storage: &Path, build_id: &str) -> Result<Manifest, String> {
    let path = manifest_path(storage, build_id);
    let raw = std::fs::read(&path).map_err(|_| "That build has no manifest yet.".to_string())?;
    serde_json::from_slice(&raw).map_err(|_| "That manifest is corrupt.".to_string())
}

/// Decodes a chunk for serving, verifying it on the way out.
pub fn read_chunk(storage: &Path, build_id: &str, hash: &str) -> Result<Vec<u8>, String> {
    // Only ever join a hash we generated, never caller-supplied path text.
    if !hash.chars().all(|c| c.is_ascii_hexdigit()) || hash.len() != 32 {
        return Err("Not a valid chunk id.".into());
    }
    let path = chunk_path(storage, build_id, hash);
    let data = std::fs::read(&path).map_err(|_| "That chunk is missing.".to_string())?;
    if md5_upper(&data) != hash.to_ascii_uppercase() {
        return Err("That chunk is corrupt on the server.".into());
    }
    Ok(data)
}

/// Decompresses a chunk. Only used by the tests and the verify tool.
#[cfg(test)]
pub fn gunzip(data: &[u8]) -> Result<Vec<u8>, String> {
    let mut out = Vec::new();
    flate2::read::GzDecoder::new(data)
        .read_to_end(&mut out)
        .map_err(|e| format!("Couldn't decompress: {e}"))?;
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn scratch() -> tempfile::TempDir {
        tempfile::tempdir().unwrap()
    }

    fn write_build(root: &Path) {
        std::fs::create_dir_all(root.join("FortniteGame/Binaries/Win64")).unwrap();
        std::fs::create_dir_all(root.join("content")).unwrap();
        // Big enough to span several chunks.
        let big: Vec<u8> = (0..CHUNK_SIZE * 2 + 1234).map(|i| (i % 251) as u8).collect();
        std::fs::write(root.join("FortniteGame/Binaries/Win64/client.exe"), &big).unwrap();
        std::fs::write(root.join("content/sky.bin"), b"sky").unwrap();
        std::fs::write(root.join("notes.txt"), b"hello").unwrap();
    }

    #[test]
    fn publishes_a_build_as_chunks_and_a_manifest() {
        let temp = scratch();
        let source = temp.path().join("build");
        write_build(&source);

        let manifest = publish(&source, temp.path(), "1.7.2").unwrap();
        assert_eq!(manifest.id, "1.7.2");
        assert_eq!(manifest.files.len(), 3);

        // Paths are relative and use forward slashes.
        let names: Vec<&str> = manifest.files.iter().map(|f| f.path.as_str()).collect();
        assert!(names.contains(&"FortniteGame/Binaries/Win64/client.exe"));
        assert!(names.contains(&"notes.txt"));

        // The big file spans three chunks, the small ones one each.
        let big = manifest.files.iter().find(|f| f.size > CHUNK_SIZE as u64).unwrap();
        assert_eq!(big.chunks.len(), 3);
        let offsets: Vec<u64> = big.chunks.iter().map(|c| c.offset).collect();
        assert_eq!(offsets, vec![0, CHUNK_SIZE as u64, CHUNK_SIZE as u64 * 2]);
    }

    #[test]
    fn chunks_are_named_by_the_md5_of_their_compressed_bytes() {
        let temp = scratch();
        let source = temp.path().join("build");
        write_build(&source);
        let manifest = publish(&source, temp.path(), "1.7.2").unwrap();

        for file in &manifest.files {
            for chunk in &file.chunks {
                let stored = read_chunk(temp.path(), "1.7.2", &chunk.hash).unwrap();
                assert_eq!(md5_upper(&stored), chunk.hash.to_ascii_uppercase());
            }
        }
    }

    /// Reassembling the chunks must reproduce the original bytes and file hash exactly,
    /// which is the whole contract the client relies on.
    #[test]
    fn reassembling_chunks_reproduces_the_original_files() {
        let temp = scratch();
        let source = temp.path().join("build");
        write_build(&source);
        let original: Vec<(String, Vec<u8>)> = walk(&source)
            .iter()
            .map(|p| {
                (
                    p.strip_prefix(&source).unwrap().to_string_lossy().replace('\\', "/"),
                    std::fs::read(p).unwrap(),
                )
            })
            .collect();

        let manifest = publish(&source, temp.path(), "1.7.2").unwrap();
        for file in &manifest.files {
            let stored: Vec<u8> = file
                .chunks
                .iter()
                .flat_map(|c| {
                    let bytes = read_chunk(temp.path(), "1.7.2", &c.hash).unwrap();
                    if bytes.starts_with(&[0x1f, 0x8b]) {
                        gunzip(&bytes).unwrap()
                    } else {
                        bytes
                    }
                })
                .collect();

            assert_eq!(stored.len() as u64, file.size, "{} size", file.path);
            assert_eq!(md5_upper(&stored), file.hash, "{} hash", file.path);

            let expected = original.iter().find(|(p, _)| p == &file.path).unwrap();
            assert_eq!(stored.as_slice(), expected.1.as_slice(), "{} contents", file.path);
        }
    }

    #[test]
    fn republishing_reuses_chunks_that_already_match() {
        let temp = scratch();
        let source = temp.path().join("build");
        write_build(&source);
        publish(&source, temp.path(), "1.7.2").unwrap();

        // Corrupt one stored chunk, then republish: it must be rewritten.
        let manifest = load_manifest(temp.path(), "1.7.2").unwrap();
        let victim = &manifest.files[0].chunks[0].hash;
        std::fs::write(chunk_path(temp.path(), "1.7.2", victim), b"broken").unwrap();
        assert!(read_chunk(temp.path(), "1.7.2", victim).is_err());

        publish(&source, temp.path(), "1.7.2").unwrap();
        assert!(read_chunk(temp.path(), "1.7.2", victim).is_ok(), "corrupt chunk was not replaced");
    }

    #[test]
    fn refuses_chunk_ids_that_are_not_hashes() {
        let temp = scratch();
        // A traversal attempt must not escape the build folder.
        for bad in ["../../secrets", "..%2f..%2fsecrets", "short", "0123456789abcdef0123456789abcdeg"] {
            assert!(read_chunk(temp.path(), "1.7.2", bad).is_err(), "accepted {bad}");
        }
    }

    #[test]
    fn keeps_build_ids_safe_for_paths() {
        // Dots survive, because version-like ids are the common case.
        assert_eq!(safe_id("1.7.2"), "1.7.2");
        // A traversal attempt must not escape the build folder.
        assert_eq!(safe_id("../../etc/passwd"), "etc-passwd");
        assert!(!safe_id("../../etc/passwd").contains(".."));
        assert!(!safe_id("a/../../b").contains(".."));
        assert_eq!(safe_id(""), "build");
        assert_eq!(safe_id("..."), "build");
        assert_eq!(safe_id(&"x".repeat(200)).len(), 64);
    }

    #[test]
    fn compress_chunk_skips_incompressible_data_and_shrinks_compressible_data() {
        let compressible = vec![b'A'; 128 * 1024];
        let packed = compress_chunk(&compressible).unwrap();
        assert!(packed.starts_with(&[0x1f, 0x8b]));
        assert!(packed.len() < compressible.len() / 10);

        let mut state: u64 = 0x9e37_79b9_7f4a_7c15;
        let random: Vec<u8> = (0..(128 * 1024))
            .map(|_| {
                state ^= state << 13;
                state ^= state >> 7;
                state ^= state << 17;
                (state >> 24) as u8
            })
            .collect();
        let kept = compress_chunk(&random).unwrap();
        assert_eq!(kept, random, "incompressible chunk must be stored raw");
    }

    #[test]
    fn classifies_optional_ue5_iostore_chunks_without_dropping_core_files() {
        assert!(is_optional_chunk_file("FortniteGame/Content/Paks/pakchunk10ondemandoptional-WindowsClient.ucas"));
        assert!(is_optional_chunk_file("FortniteGame/Content/Paks/pakchunk10optional-WindowsClient_s2.ucas"));
        assert!(is_optional_chunk_file("FortniteGame/Content/Paks/pakchunk10ondemand-WindowsClient.ucas"));
        assert!(is_optional_chunk_file("FortniteGame/Content/Paks/pakchunk10sm6-WindowsClient.ucas"));
        assert!(!is_optional_chunk_file("FortniteGame/Content/Paks/pakchunk10-WindowsClient.ucas"));
        assert!(!is_optional_chunk_file("FortniteGame/Content/Paks/pakchunk20-WindowsClient.ucas"));
        assert!(!is_optional_chunk_file("FortniteGame/Content/Paks/pakchunk0-WindowsClient.pak"));
        assert!(!is_optional_chunk_file("FortniteGame/Content/Paks/pakChunkEarly-WindowsClient.ucas"));
        assert!(!is_optional_chunk_file("FortniteGame/Binaries/Win64/FortniteClient-Win64-Shipping.exe"));
    }
}
