#[path = "inspect.rs"]
#[allow(dead_code)]
mod inspect;
fn main() {
    let stem = std::env::args().nth(1).unwrap();
    let n: usize = std::env::args().nth(2).and_then(|v| v.parse().ok()).unwrap_or(512);
    let files = inspect::package_files(&stem);
    println!("files: {:?}", files.iter().map(|(k, v)| (k.clone(), v.len())).collect::<Vec<_>>());
    let pkg = retrora_web::package::Package::parse(files["uasset"].clone(), files.get("uexp").cloned().unwrap_or_default(), files.get("ubulk").cloned().unwrap_or_default()).unwrap();
    for e in &pkg.exports { println!("export {} : {} size {}", e.name, pkg.class_name(e), e.size); }
    let e = pkg.exports.iter().find(|e| pkg.class_name(e) == "SkeletalMesh").unwrap();
    let data = pkg.export_bytes(e);
    let (props, end) = pkg.properties(data).unwrap();
    let mut keys: Vec<_> = props.keys().collect(); keys.sort();
    println!("props {:?} end {end} of {}", keys, data.len());
    for (i, c) in data[end..(end + n).min(data.len())].chunks(16).enumerate() { println!("{:6}: {}", end + i * 16, c.iter().map(|b| format!("{b:02x}")).collect::<Vec<_>>().join(" ")); }
    for (i, nm) in pkg.names.iter().enumerate() { print!("{i}:{nm} "); }
    println!();
}
