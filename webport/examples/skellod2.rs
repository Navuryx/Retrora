#[path = "inspect.rs"]
#[allow(dead_code)]
mod inspect;
fn main() {
    let stem = std::env::args().nth(1).unwrap();
    let n: usize = std::env::args().nth(2).and_then(|v| v.parse().ok()).unwrap_or(256);
    let files = inspect::package_files(&stem);
    let pkg = retrora_web::package::Package::parse(files["uasset"].clone(), files.get("uexp").cloned().unwrap_or_default(), files.get("ubulk").cloned().unwrap_or_default()).unwrap();
    let e = pkg.exports.iter().find(|e| pkg.class_name(e) == "SkeletalMesh").unwrap();
    let data = pkg.export_bytes(e);
    let h = retrora_web::skeletal::read_header(&pkg, data).unwrap();
    let (secs, idx, at) = retrora_web::skeletal::read_sections(data, h.lod_offset).unwrap();
    for s in &secs { println!("section material {} base {} tris {} base vertex {} verts {} bones {}", s.material, s.base_index, s.triangles, s.base_vertex, s.vertices, s.bone_map.len()); }
    println!("{} indices, max {}; next at {at}", idx.len(), idx.iter().max().unwrap());
    let at = std::env::args().nth(3).and_then(|v| v.parse().ok()).unwrap_or(at);
    for (i, c) in data[at..(at + n).min(data.len())].chunks(16).enumerate() { println!("{:6}: {}", at + i * 16, c.iter().map(|b| format!("{b:02x}")).collect::<Vec<_>>().join(" ")); }
}
