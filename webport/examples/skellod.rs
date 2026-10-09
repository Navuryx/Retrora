#[path = "inspect.rs"]
#[allow(dead_code)]
mod inspect;
fn main() {
    let stem = std::env::args().nth(1).unwrap();
    let n: usize = std::env::args().nth(2).and_then(|v| v.parse().ok()).unwrap_or(512);
    let files = inspect::package_files(&stem);
    let pkg = retrora_web::package::Package::parse(files["uasset"].clone(), files.get("uexp").cloned().unwrap_or_default(), files.get("ubulk").cloned().unwrap_or_default()).unwrap();
    let e = pkg.exports.iter().find(|e| pkg.class_name(e) == "SkeletalMesh").unwrap();
    let data = pkg.export_bytes(e);
    let h = retrora_web::skeletal::read_header(&pkg, data).unwrap();
    println!("{} materials, {} bones; first: {} {:?} {:?}; lods at {} of {}", h.materials.len(), h.bones.len(), h.bones[2].name, h.bones[2].translation, h.bones[2].rotation, h.lod_offset, data.len());
    let o = h.lod_offset;
    for (i, c) in data[o..(o + n).min(data.len())].chunks(16).enumerate() { println!("{:6}: {}", o + i * 16, c.iter().map(|b| format!("{b:02x}")).collect::<Vec<_>>().join(" ")); }
}
