//! Against a real 1.8.1 install (ignored unless asked for): the Rust port reads the same island the Python bake did.
//!
//!     cargo test --release -- --ignored --nocapture

use std::io::{Read, Seek, SeekFrom};

fn read_range(path: &std::path::Path, start: u64, len: u64) -> Vec<u8> {
    let mut f = std::fs::File::open(path).unwrap();
    f.seek(SeekFrom::Start(start)).unwrap();
    let mut out = Vec::new();
    f.take(len).read_to_end(&mut out).unwrap();
    out
}

#[test]
#[ignore]
fn the_island_bakes_like_the_python_tools_did() {
    let root = std::path::PathBuf::from(std::env::var("LOCALAPPDATA").unwrap()).join(r"Retrora\builds\Build 1.8.1\Fortnite\Fortnite\FortniteGame\Content\Paks");
    let mut paks: Vec<_> = std::fs::read_dir(&root).unwrap().flatten().map(|e| e.path()).filter(|p| p.extension().is_some_and(|x| x == "pak")).collect();
    paks.sort();
    let mut levels: std::collections::BTreeMap<String, std::collections::HashMap<String, Vec<u8>>> = Default::default();
    let mut minimap: std::collections::HashMap<String, Vec<u8>> = Default::default();
    for p in &paks {
        let size = std::fs::metadata(p).unwrap().len();
        let tail = read_range(p, size - 64, 64);
        let Some((version, off, len)) = retrora_web::pak::footer(&tail) else { continue };
        let index = read_range(p, off, len);
        let Ok((_, entries)) = retrora_web::pak::parse_index(&index, version) else { continue };
        for e in &entries {
            let low = e.name.to_ascii_lowercase();
            let is_level = low.starts_with("fortnitegame/content/athena/maps/landscape/athena_terrain_ls_");
            let is_map = low.starts_with("fortnitegame/content/athena/hud/minimap/minimapathena.");
            if !is_level && !is_map {
                continue;
            }
            let (s, l) = retrora_web::pak::span(version, e);
            let raw = read_range(p, s, l);
            let data = retrora_web::pak::extract(version, e, &raw).unwrap_or_else(|| panic!("could not unpack {}", e.name));
            let (stem, ext) = e.name.rsplit_once('.').unwrap();
            if is_level {
                levels.entry(stem.to_string()).or_default().insert(ext.to_string(), data);
            } else {
                minimap.insert(ext.to_string(), data);
            }
        }
    }
    let mut island = retrora_web::Island::new();
    for files in levels.values() {
        if let Some(umap) = files.get("umap") {
            island.add_level(umap.clone(), files.get("uexp").cloned().unwrap_or_default(), files.get("ubulk").cloned().unwrap_or_default());
        }
    }
    println!("{} levels, {} components", levels.len(), island.components());
    let grid = island.bake(200.0).ok().unwrap();
    let (x0, y0, nx, ny) = (grid[0], grid[1], grid[3] as usize, grid[4] as usize);
    println!("grid {nx} x {ny} from ({x0}, {y0})");
    // The Python bake's terrain.bin: "RWT1", x0, y0, step, nx, ny, then the heights.
    let reference = std::fs::read(concat!(env!("CARGO_MANIFEST_DIR"), "/data/terrain.bin")).unwrap();
    let f = |at: usize| f32::from_le_bytes(reference[at..at + 4].try_into().unwrap());
    let (rnx, rny) = (u32::from_le_bytes(reference[16..20].try_into().unwrap()) as usize, u32::from_le_bytes(reference[20..24].try_into().unwrap()) as usize);
    // f32 bounds can give one more row or column than the Python floats did; the shared cells must agree.
    assert!(nx.abs_diff(rnx) <= 1 && ny.abs_diff(rny) <= 1);
    assert!((x0 - f(4)).abs() < 1.0 && (y0 - f(8)).abs() < 1.0);
    let mut worst = 0f32;
    for iy in (0..ny.min(rny)).step_by(7) {
        for ix in (0..nx.min(rnx)).step_by(11) {
            worst = worst.max((grid[5 + iy * nx + ix] - f(24 + 4 * (iy * rnx + ix))).abs());
        }
    }
    println!("largest height difference from the Python bake: {worst}");
    assert!(worst < 1.0);
    let tex = retrora_web::texture_rgba(minimap["uasset"].clone(), minimap.get("uexp").cloned().unwrap_or_default(), minimap.get("ubulk").cloned().unwrap_or_default()).ok().unwrap();
    let (w, h) = (u32::from_le_bytes(tex[0..4].try_into().unwrap()), u32::from_le_bytes(tex[4..8].try_into().unwrap()));
    println!("minimap {w} x {h}");
    assert_eq!((w, h), (2048, 2048));
}
