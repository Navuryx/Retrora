//! Writes one package's raw files (any extension) out of the local 1.8.1 paks:
//! `cargo run --release --example pakfile -- <out dir> localization/game/en/game`
#[path = "inspect.rs"]
#[allow(dead_code)]
mod inspect;

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let out = std::path::PathBuf::from(&args[0]);
    std::fs::create_dir_all(&out).unwrap();
    for stem in &args[1..] {
        let name = stem.rsplit('/').next().unwrap_or(stem);
        for (ext, bytes) in inspect::package_files(stem) {
            let path = out.join(format!("{name}.{ext}"));
            std::fs::write(&path, &bytes).unwrap();
            println!("{} ({} bytes)", path.display(), bytes.len());
        }
    }
}
