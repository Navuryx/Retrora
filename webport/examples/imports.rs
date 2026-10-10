//! A package's imports of one class: `cargo run --release --example imports -- <package> <class> [filter]`
#[path = "inspect.rs"]
#[allow(dead_code)]
mod inspect;

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let (stem, class) = (&args[0], args.get(1).map(String::as_str).unwrap_or(""));
    let filter = args.get(2).map(|f| f.to_ascii_lowercase()).unwrap_or_default();
    let files = inspect::package_files(stem);
    let header = files.get("uasset").or(files.get("umap")).cloned().expect("no such package");
    let pkg = retrora_web::package::Package::parse(header, files.get("uexp").cloned().unwrap_or_default(), files.get("ubulk").cloned().unwrap_or_default()).unwrap();
    let mut out: Vec<String> = (0..pkg.imports.len())
        .filter(|&k| class.is_empty() || pkg.imports[k].class_name == class)
        .map(|k| format!("{} {}", pkg.imports[k].class_name, pkg.import_path(-(k as i32) - 1)))
        .filter(|l| l.to_ascii_lowercase().contains(&filter))
        .collect();
    out.sort();
    out.dedup();
    for l in out {
        println!("{l}");
    }
}
