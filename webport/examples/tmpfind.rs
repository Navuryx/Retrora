use std::io::{Read, Seek, SeekFrom};

fn read_range(path: &std::path::Path, start: u64, len: u64) -> Vec<u8> {
    let mut f = std::fs::File::open(path).unwrap();
    f.seek(SeekFrom::Start(start)).unwrap();
    let mut out = Vec::new();
    f.take(len).read_to_end(&mut out).unwrap();
    out
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).map(|a| a.to_ascii_lowercase()).collect();
    let root = std::path::PathBuf::from(std::env::var("LOCALAPPDATA").unwrap()).join(r"Retrora\builds\Build 1.8.1\Fortnite\Fortnite\FortniteGame\Content\Paks");
    let mut paks: Vec<_> = std::fs::read_dir(&root).unwrap().flatten().map(|e| e.path()).filter(|p| p.extension().is_some_and(|x| x == "pak")).collect();
    paks.sort();
    let mut names = std::collections::BTreeMap::new();
    for p in &paks {
        let size = std::fs::metadata(p).unwrap().len();
        let Some((version, off, len)) = retrora_web::pak::footer(&read_range(p, size - 64, 64)) else { continue };
        let Ok((_, entries)) = retrora_web::pak::parse_index(&read_range(p, off, len), version) else { continue };
        for e in entries {
            let low = e.name.to_ascii_lowercase();
            if args.iter().all(|a| a.split('|').any(|alt| low.contains(alt))) {
                names.insert(e.name.clone(), e.usize);
            }
        }
    }
    for (n, s) in names.iter().take(400) {
        println!("{s:>10} {n}");
    }
    println!("{} matches", names.len());
}
