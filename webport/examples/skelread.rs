#[path = "inspect.rs"]
#[allow(dead_code)]
mod inspect;
fn main() {
    for stem in std::env::args().skip(1) {
        let files = inspect::package_files(&stem);
        let pkg = retrora_web::package::Package::parse(files["uasset"].clone(), files.get("uexp").cloned().unwrap_or_default(), files.get("ubulk").cloned().unwrap_or_default()).unwrap();
        match retrora_web::skeletal::read(&pkg) {
            Some(m) => {
                let (mut lo, mut hi) = ([f32::MAX; 3], [f32::MIN; 3]);
                for p in m.positions.chunks(3) { for k in 0..3 { lo[k] = lo[k].min(p[k]); hi[k] = hi[k].max(p[k]); } }
                let wsum: Vec<u32> = (0..3).map(|v| m.skin_weights[v * 8..v * 8 + 8].iter().map(|&w| w as u32).sum()).collect();
                println!("{stem}: {} verts, {} tris, {} bones, bounds {lo:?}..{hi:?}, weight sums {wsum:?}, materials {:?}", m.positions.len() / 3, m.indices.len() / 3, m.bones.len(), m.material_paths);
            }
            None => println!("{stem}: could not read"),
        }
    }
}
