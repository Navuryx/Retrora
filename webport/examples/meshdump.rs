#[path = "inspect.rs"]
#[allow(dead_code)]
mod inspect;
fn main() {
    let stem = std::env::args().nth(1).unwrap();
    let files = inspect::package_files(&stem);
    println!("files: {:?}", files.iter().map(|(k, v)| (k.clone(), v.len())).collect::<Vec<_>>());
    let pkg = retrora_web::package::Package::parse(files["uasset"].clone(), files.get("uexp").cloned().unwrap_or_default(), files.get("ubulk").cloned().unwrap_or_default()).unwrap();
    for e in &pkg.exports { println!("export {} : {} size {} offset {}", e.name, pkg.class_name(e), e.size, e.offset); }
    let e = pkg.exports.iter().find(|e| pkg.class_name(e) == "StaticMesh").unwrap();
    let data = pkg.export_bytes(e);
    let (props, end) = pkg.properties(data).unwrap();
    println!("props {:?} end {end} of {}", props.keys().collect::<Vec<_>>(), data.len());
    let show = &data[end..(end + 256).min(data.len())];
    for (i, c) in show.chunks(16).enumerate() { println!("{:5}: {}", end + i * 16, c.iter().map(|b| format!("{b:02x}")).collect::<Vec<_>>().join(" ")); }
}
