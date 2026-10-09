//! Builds the island's placed meshes from the local 1.8.1 paks, as the page does, and prints what it found.
//!
//!     cargo run --release --example scene

use std::collections::HashMap;
use std::io::{Read, Seek, SeekFrom};

fn read_range(path: &std::path::Path, start: u64, len: u64) -> Vec<u8> {
    let mut f = std::fs::File::open(path).unwrap();
    f.seek(SeekFrom::Start(start)).unwrap();
    let mut out = Vec::new();
    f.take(len).read_to_end(&mut out).unwrap();
    out
}

fn main() {
    let t0 = std::time::Instant::now();
    let root = std::path::PathBuf::from(std::env::var("LOCALAPPDATA").unwrap()).join(r"Retrora\builds\Build 1.8.1\Fortnite\Fortnite\FortniteGame\Content\Paks");
    let mut paks: Vec<_> = std::fs::read_dir(&root).unwrap().flatten().map(|e| e.path()).filter(|p| p.extension().is_some_and(|x| x == "pak")).collect();
    paks.sort();
    // lowercase "/game/x/y" -> ext -> (pak, version, entry)
    let mut index: HashMap<String, HashMap<String, (std::path::PathBuf, u32, retrora_web::pak::Entry)>> = HashMap::new();
    for p in &paks {
        let size = std::fs::metadata(p).unwrap().len();
        let Some((version, off, len)) = retrora_web::pak::footer(&read_range(p, size - 64, 64)) else { continue };
        let Ok((_, entries)) = retrora_web::pak::parse_index(&read_range(p, off, len), version) else { continue };
        for e in entries {
            let low = e.name.to_ascii_lowercase();
            let Some(rest) = low.strip_prefix("fortnitegame/content/") else { continue };
            let Some((stem, ext)) = rest.rsplit_once('.') else { continue };
            index.entry(format!("/game/{stem}")).or_default().insert(ext.to_string(), (p.clone(), version, e));
        }
    }
    let load = |path: &str| -> Option<retrora_web::package::Package> {
        let files = index.get(&path.to_ascii_lowercase())?;
        let get = |ext: &str| files.get(ext).and_then(|(p, v, e)| {
            let (s, l) = retrora_web::pak::span(*v, e);
            retrora_web::pak::extract(*v, e, &read_range(p, s, l))
        });
        retrora_web::package::Package::parse(get("umap").or_else(|| get("uasset"))?, get("uexp").unwrap_or_default(), get("ubulk").unwrap_or_default())
    };
    let mut scene = retrora_web::scene::Scene::default();
    let maps: Vec<String> = index
        .iter()
        .filter(|(k, v)| k.starts_with("/game/athena/maps/") && !k.starts_with("/game/athena/maps/buildings/") && v.contains_key("umap"))
        .map(|(k, _)| k.clone())
        .collect();
    for m in &maps {
        if let Some(pkg) = load(m) {
            scene.add_map_level(m, &pkg);
        }
    }
    println!("{} map levels in {:.1?}", maps.len(), t0.elapsed());
    let mut rounds = 0;
    loop {
        let want = scene.wanted();
        if want.is_empty() || rounds > 12 {
            break;
        }
        rounds += 1;
        println!("round {rounds}: {} packages", want.len());
        for w in want {
            let pkg = load(&w);
            scene.add_package(&w, pkg.as_ref());
        }
    }
    let placed = scene.finish();
    let verts: usize = scene.meshes.iter().map(|(_, m)| m.positions.len() / 3).sum();
    let tris: usize = scene.meshes.iter().map(|(_, m)| m.indices.len() / 3).sum();
    let drawn: usize = scene.meshes.iter().zip(&scene.instances).map(|((_, m), i)| m.indices.len() / 3 * (i.len() / 12)).sum();
    println!("{placed} placed meshes, {} distinct ({verts} vertices, {tris} triangles to upload; {drawn} triangles drawn in all) in {:.1?}", scene.meshes.len(), t0.elapsed());
    let tex_bytes: usize = scene.textures.iter().map(|t| t.2.len()).sum();
    let textured = (0..scene.meshes.len()).filter(|&i| scene.meshes[i].1.sections.iter().any(|sec| scene.section_texture(i, sec.material) >= 0)).count();
    let skinned = scene.groups.iter().filter(|g| g.1 >= 0).count();
    println!("{} textures ({:.1} MB decoded), {textured} of {} meshes textured, {} groups ({skinned} with a building skin)", scene.textures.len(), tex_bytes as f64 / 1e6, scene.meshes.len(), scene.groups.len());
    let mut top: Vec<_> = scene.meshes.iter().zip(&scene.instances).map(|((p, m), i)| (i.len() / 12, m.indices.len() / 3, p.clone())).collect();
    top.sort_by(|a, b| (b.0 * b.1).cmp(&(a.0 * a.1)));
    for t in top.iter().take(12) {
        println!("  {} x {} tris  {}", t.0, t.1, t.2);
    }
}
