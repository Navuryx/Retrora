//! The player's own installed 1.8.1, read in place: its paks' index, and any package by path. Nothing is copied out of the game
//! except what the Skin Studio shows and the player paints (the official assets rule: only real 1.8.1 files, never shipped).

use retrora_web::package::Package;
use std::collections::HashMap;
use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};

fn read_at(path: &Path, start: u64, len: u64) -> Option<Vec<u8>> {
    let mut f = std::fs::File::open(path).ok()?;
    f.seek(SeekFrom::Start(start)).ok()?;
    let mut out = Vec::new();
    f.take(len).read_to_end(&mut out).ok()?;
    Some(out)
}

/// Every file of a build's paks by its lowercase path under FortniteGame/Content (a later pak wins, as in the game).
pub struct Paks {
    pub folder: PathBuf,
    paks: Vec<PathBuf>,
    files: HashMap<String, (usize, u32, retrora_web::pak::Entry)>,
}

impl Paks {
    pub fn open(folder: &Path) -> Result<Paks, String> {
        let mut paks: Vec<PathBuf> = std::fs::read_dir(folder)
            .map_err(|e| format!("Could not open {}: {e}", folder.display()))?
            .flatten()
            .map(|e| e.path())
            .filter(|p| p.extension().is_some_and(|x| x.eq_ignore_ascii_case("pak")))
            .collect();
        paks.sort();
        let mut files = HashMap::new();
        for (id, p) in paks.iter().enumerate() {
            let Ok(size) = std::fs::metadata(p).map(|m| m.len()) else { continue };
            let Some((version, off, len)) = read_at(p, size.saturating_sub(64), 64).and_then(|t| retrora_web::pak::footer(&t)) else { continue };
            let Some(Ok((_, entries))) = read_at(p, off, len).map(|i| retrora_web::pak::parse_index(&i, version)) else { continue };
            for e in entries {
                let name = e.name.to_ascii_lowercase();
                let name = name.strip_prefix("fortnitegame/content/").map(str::to_string).unwrap_or(name);
                files.insert(name, (id, version, e));
            }
        }
        if files.is_empty() {
            return Err(format!("No game files were found in {}. Choose the build's FortniteGame\\Content\\Paks folder.", folder.display()));
        }
        Ok(Paks { folder: folder.to_path_buf(), paks, files })
    }

    fn file(&self, package: &str, ext: &str) -> Option<Vec<u8>> {
        let stem = package.trim_start_matches('/').to_ascii_lowercase();
        let stem = stem.strip_prefix("game/").unwrap_or(&stem);
        let stem = stem.split('.').next().unwrap_or(stem);
        let (id, version, entry) = self.files.get(&format!("{stem}.{ext}"))?;
        let (start, len) = retrora_web::pak::span(*version, entry);
        retrora_web::pak::extract(*version, entry, &read_at(&self.paks[*id], start, len)?)
    }

    /// Every package's path (lowercase, under Content, without its extension), sorted: the asset viewer's list.
    pub fn paths(&self) -> Vec<String> {
        let mut out: Vec<String> = self
            .files
            .keys()
            .filter_map(|k| k.strip_suffix(".uasset").or_else(|| k.strip_suffix(".umap")))
            .map(str::to_string)
            .collect();
        out.sort();
        out.dedup();
        out
    }

    /// A package by its game path (`/Game/Athena/Heroes/Meshes/Bodies/CP_001_Athena_Body`, with or without `.Object`).
    pub fn package(&self, path: &str) -> Option<Package> {
        let header = self.file(path, "uasset").or_else(|| self.file(path, "umap"))?;
        Package::parse(header, self.file(path, "uexp").unwrap_or_default(), self.file(path, "ubulk").unwrap_or_default())
    }
}

/// The 1.8.1 paks folder of a build the launcher knows (`%APPDATA%\Retrora\library.json`), if there is one.
pub fn find_181() -> Option<PathBuf> {
    let library = PathBuf::from(std::env::var_os("APPDATA")?).join("Retrora").join("library.json");
    let doc: serde_json::Value = serde_json::from_str(&std::fs::read_to_string(library).ok()?).ok()?;
    doc["builds"].as_array()?.iter().filter(|b| b["version"].as_str().is_some_and(|v| v.starts_with("1.8.1"))).find_map(|b| {
        let folder = PathBuf::from(b["folder"].as_str()?);
        paks_beside(&folder)
    })
}

/// The `Content\Paks` folder for a build folder anywhere from the build's root down to `Binaries\Win64`.
pub fn paks_beside(folder: &Path) -> Option<PathBuf> {
    let mut at = Some(folder);
    while let Some(dir) = at {
        for candidate in [dir.join("FortniteGame").join("Content").join("Paks"), dir.join("Content").join("Paks"), dir.join("Paks")] {
            if candidate.is_dir() {
                return Some(candidate);
            }
        }
        at = dir.parent();
    }
    None
}
