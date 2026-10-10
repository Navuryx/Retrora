//! Static meshes' bounds: `cargo run --release --example meshbounds -- <package> ...`
#[path = "inspect.rs"]
#[allow(dead_code)]
mod inspect;

fn main() {
    for stem in std::env::args().skip(1) {
        let f = inspect::package_files(&stem);
        let Some(h) = f.get("uasset").cloned() else { println!("{stem}: missing"); continue };
        let pkg = retrora_web::package::Package::parse(h, f.get("uexp").cloned().unwrap_or_default(), f.get("ubulk").cloned().unwrap_or_default()).unwrap();
        let Some(m) = retrora_web::mesh::read(&pkg).or_else(|| retrora_web::skeletal::read(&pkg).map(|s| s.into_static())) else { println!("{stem}: not a mesh"); continue };
        let (mut lo, mut hi) = ([f32::MAX; 3], [f32::MIN; 3]);
        for p in m.positions.chunks(3) {
            for k in 0..3 {
                lo[k] = lo[k].min(p[k]);
                hi[k] = hi[k].max(p[k]);
            }
        }
        println!("{:28} {:?} .. {:?}  {} tris, materials {:?}", stem.rsplit('/').next().unwrap(), lo.map(|v| v.round()), hi.map(|v| v.round()), m.indices.len() / 3, m.material_paths.iter().map(|p| p.rsplit('/').next().unwrap_or("")).collect::<Vec<_>>());
    }
}
