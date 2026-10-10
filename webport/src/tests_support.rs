use crate::package::Package;
use crate::{pak, Library};
use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};

pub fn local_paks() -> Option<PathBuf> {
    let root = PathBuf::from(std::env::var("LOCALAPPDATA").ok()?).join(r"Retrora\builds\Build 1.8.1\Fortnite\Fortnite\FortniteGame\Content\Paks");
    root.exists().then_some(root)
}

fn read_at(path: &Path, start: u64, len: u64) -> Option<Vec<u8>> {
    let mut f = std::fs::File::open(path).ok()?;
    f.seek(SeekFrom::Start(start)).ok()?;
    let mut out = vec![0u8; len as usize];
    f.read_exact(&mut out).ok()?;
    Some(out)
}

fn pak_files(root: &Path) -> Vec<PathBuf> {
    let mut paks: Vec<PathBuf> = std::fs::read_dir(root).map(|d| d.flatten().map(|e| e.path()).filter(|p| p.extension().is_some_and(|x| x == "pak")).collect()).unwrap_or_default();
    paks.sort();
    paks
}

pub fn local_library(root: &Path) -> Library {
    let mut library = Library::default();
    for p in pak_files(root) {
        let Ok(size) = std::fs::metadata(&p).map(|m| m.len()) else { continue };
        let Some((version, off, len)) = read_at(&p, size - 64, 64).and_then(|t| pak::footer(&t)) else { continue };
        let Some(Ok((_, entries))) = read_at(&p, off, len).map(|i| pak::parse_index(&i, version)) else { continue };
        library.add_entries(version, entries);
    }
    library
}

pub fn file(library: &Library, root: &Path, package: &str, ext: &str) -> Option<Vec<u8>> {
    let (id, version, entry) = library.entry(package, ext)?;
    let (start, len) = pak::span(version, entry);
    pak::extract(version, entry, &read_at(&pak_files(root)[id], start, len)?)
}

pub fn package(library: &Library, root: &Path, package: &str) -> Option<Package> {
    let header = file(library, root, package, "uasset").or_else(|| file(library, root, package, "umap"))?;
    Package::parse(header, file(library, root, package, "uexp").unwrap_or_default(), file(library, root, package, "ubulk").unwrap_or_default())
}
