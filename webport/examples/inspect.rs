//! Lists a package's exports (class, name, outer) and the object references in their properties, from the local 1.8.1 paks.
//!
//!     cargo run --release --example inspect -- athena/maps/buildings/3x3/athena_sub_3x3_house_a [filter]

use std::io::{Read, Seek, SeekFrom};

fn read_range(path: &std::path::Path, start: u64, len: u64) -> Vec<u8> {
    let mut f = std::fs::File::open(path).unwrap();
    f.seek(SeekFrom::Start(start)).unwrap();
    let mut out = Vec::new();
    f.take(len).read_to_end(&mut out).unwrap();
    out
}

/// Every file of one package (by its path under FortniteGame/Content, lowercase, no extension), later paks winning.
pub fn package_files(stem: &str) -> std::collections::HashMap<String, Vec<u8>> {
    let root = std::path::PathBuf::from(std::env::var("LOCALAPPDATA").unwrap()).join(r"Retrora\builds\Build 1.8.1\Fortnite\Fortnite\FortniteGame\Content\Paks");
    let mut paks: Vec<_> = std::fs::read_dir(&root).unwrap().flatten().map(|e| e.path()).filter(|p| p.extension().is_some_and(|x| x == "pak")).collect();
    paks.sort();
    let want = format!("fortnitegame/content/{}.", stem.to_ascii_lowercase());
    let mut out = std::collections::HashMap::new();
    for p in &paks {
        let size = std::fs::metadata(p).unwrap().len();
        let Some((version, off, len)) = retrora_web::pak::footer(&read_range(p, size - 64, 64)) else { continue };
        let Ok((_, entries)) = retrora_web::pak::parse_index(&read_range(p, off, len), version) else { continue };
        for e in entries.iter().filter(|e| e.name.to_ascii_lowercase().starts_with(&want)) {
            let (s, l) = retrora_web::pak::span(version, e);
            if let Some(d) = retrora_web::pak::extract(version, e, &read_range(p, s, l)) {
                out.insert(e.name.rsplit('.').next().unwrap().to_string(), d);
            }
        }
    }
    out
}

fn main() {
    let args: Vec<String> = std::env::args().collect();
    let files = package_files(&args[1]);
    let filter = args.get(2).cloned().unwrap_or_default().to_ascii_lowercase();
    let header = files.get("umap").or(files.get("uasset")).expect("no such package").clone();
    let pkg = retrora_web::package::Package::parse(header, files.get("uexp").cloned().unwrap_or_default(), files.get("ubulk").cloned().unwrap_or_default()).unwrap();
    println!("{} exports, {} imports", pkg.exports.len(), pkg.imports.len());
    let name_of = |i: i32| if i < 0 { pkg.import_path(i) } else { pkg.ref_name(i).unwrap_or("").to_string() };
    for (k, e) in pkg.exports.iter().enumerate() {
        let class = pkg.class_name(e).to_string();
        if !filter.is_empty() && !class.to_ascii_lowercase().contains(&filter) && !e.name.to_ascii_lowercase().contains(&filter) {
            continue;
        }
        println!("#{} {} : {} (outer {})", k + 1, e.name, class, e.outer);
        if let Some((props, _)) = pkg.properties(pkg.export_bytes(e)) {
            let mut keys: Vec<_> = props.keys().cloned().collect();
            keys.sort();
            for key in keys {
                let v = &props[&key];
                let shown = match v {
                    retrora_web::package::Value::Ref(i) => format!("-> {}", name_of(*i)),
                    retrora_web::package::Value::Refs(v) => format!("[{}]", v.iter().take(6).map(|i| name_of(*i)).collect::<Vec<_>>().join(", ")),
                    retrora_web::package::Value::Structs(v) => v.iter().map(|p| { let mut ks: Vec<String> = p.iter().map(|(k, x)| match x { retrora_web::package::Value::Ref(i) => format!("{k}->{}", name_of(*i)), other => format!("{k}={other:?}") }).collect(); ks.sort(); format!("{{{}}}", ks.join(" ")) }).collect::<Vec<_>>().join(" | "),
                    other => format!("{other:?}"),
                };
                let cut = std::env::var("INSPECT_WIDTH").ok().and_then(|v| v.parse().ok()).unwrap_or(160usize);
                println!("    {key} = {}", shown.chars().take(cut).collect::<String>());
            }
        }
    }
}
