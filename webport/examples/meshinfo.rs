//! Reads one static mesh from the local 1.8.1 paks and prints what LOD 0 holds.
//!
//!     cargo run --release --example meshinfo -- environments/props/bedroom/meshes/bedroom_queenbed_03

#[path = "inspect.rs"]
#[allow(dead_code)]
mod inspect;

fn main() {
    let stem = std::env::args().nth(1).unwrap();
    let files = inspect::package_files(&stem);
    let pkg = retrora_web::package::Package::parse(files["uasset"].clone(), files.get("uexp").cloned().unwrap_or_default(), files.get("ubulk").cloned().unwrap_or_default()).unwrap();
    match retrora_web::mesh::read(&pkg) {
        Some(m) => {
            let (mut lo, mut hi) = ([f32::MAX; 3], [f32::MIN; 3]);
            for p in m.positions.chunks(3) {
                for k in 0..3 {
                    lo[k] = lo[k].min(p[k]);
                    hi[k] = hi[k].max(p[k]);
                }
            }
            println!("{} vertices, {} triangles, {} sections, bounds {lo:?} .. {hi:?}", m.positions.len() / 3, m.indices.len() / 3, m.sections.len());
            println!("uv0 of the first vertices: {:?}", &m.uvs[..m.uvs.len().min(8)]);
            println!("materials: {:?}", m.materials.iter().map(|&i| pkg.import_path(i)).collect::<Vec<_>>());
        }
        None => println!("could not read the mesh"),
    }
}
