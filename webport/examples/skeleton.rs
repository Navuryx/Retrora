//! A Skeleton asset's bones: `cargo run --release --example skeleton -- <package>`
#[path = "inspect.rs"]
#[allow(dead_code)]
mod inspect;

fn main() {
    let stem = std::env::args().nth(1).expect("package");
    let files = inspect::package_files(&stem);
    let pkg = retrora_web::package::Package::parse(files["uasset"].clone(), files.get("uexp").cloned().unwrap_or_default(), Vec::new()).unwrap();
    let bones = retrora_web::skeletal::skeleton_bones(&pkg).expect("bones");
    println!("{} bones", bones.len());
    for (k, b) in bones.iter().enumerate().take(12) {
        println!("{k:3} {:24} parent {:3} t {:?}", b.name, b.parent, b.translation.map(|v| v.round()));
    }
    println!("86 = {}", bones.get(86).map(|b| b.name.as_str()).unwrap_or("-"));
}
