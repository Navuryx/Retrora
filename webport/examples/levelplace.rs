//! Prints the meshes a level places and where: `cargo run --release --example levelplace -- maps/ui/frontend_lobby_default`
#[path = "inspect.rs"]
#[allow(dead_code)]
mod inspect;

fn main() {
    for stem in std::env::args().skip(1) {
        let files = inspect::package_files(&stem);
        let Some(header) = files.get("umap").cloned() else { println!("{stem}: missing"); continue };
        let pkg = retrora_web::package::Package::parse(header, files.get("uexp").cloned().unwrap_or_default(), files.get("ubulk").cloned().unwrap_or_default()).unwrap();
        let mut scene = retrora_web::scene::Scene::default();
        scene.add_map_level(&stem, &pkg);
        let (done, need) = scene.take_resolved();
        println!("== {stem}: {} placed, {} waiting on classes", done.len(), need.len());
        for r in done {
            let x = r.at;
            let scale = (x[0] * x[0] + x[1] * x[1] + x[2] * x[2]).sqrt();
            let yaw = x[1].atan2(x[0]).to_degrees();
            println!("  {:60} at [{:.0}, {:.0}, {:.0}] yaw {:.0} scale {:.2} materials {:?}", r.mesh, x[9], x[10], x[11], yaw, scale, r.materials.iter().flatten().map(|m| m.rsplit('/').next().unwrap_or("")).collect::<Vec<_>>());
            if std::env::var("LEVELPLACE_AXES").is_ok() { println!("      axes x {:?} y {:?} z {:?}", &x[0..3], &x[3..6], &x[6..9]); }
        }
        for (pkg, at) in need {
            println!("  needs {pkg} at {at:?}");
        }
    }
}
