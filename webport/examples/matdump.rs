//! Prints a material's whole parameter list (textures, vectors, scalars) and its parent, from the local 1.8.1 paks:
//! `cargo run --release --example matdump -- environments/props/trees/materials/pp2/mi_tree_large_01_ambient_leaves`
#[path = "inspect.rs"]
#[allow(dead_code)]
mod inspect;
use retrora_web::package::Value;

fn main() {
    for stem in std::env::args().skip(1) {
        let files = inspect::package_files(&stem);
        let Some(header) = files.get("uasset").cloned() else { println!("{stem}: missing"); continue };
        let pkg = retrora_web::package::Package::parse(header, files.get("uexp").cloned().unwrap_or_default(), files.get("ubulk").cloned().unwrap_or_default()).unwrap();
        println!("== {stem}");
        let name_of = |i: i32| if i < 0 { pkg.import_path(i) } else { pkg.ref_name(i).unwrap_or("").to_string() };
        for e in &pkg.exports {
            let Some((props, _)) = pkg.properties(pkg.export_bytes(e)) else { continue };
            println!("  {} : {}", e.name, pkg.class_name(e));
            if let Some(Value::Ref(p)) = props.get("Parent") {
                println!("    parent {}", name_of(*p));
            }
            for key in ["TextureParameterValues", "VectorParameterValues", "ScalarParameterValues"] {
                let Some(Value::Structs(list)) = props.get(key) else { continue };
                for p in list {
                    let n = match p.get("ParameterName") { Some(Value::Name(n)) => n.clone(), _ => String::new() };
                    let v = match p.get("ParameterValue") { Some(Value::Ref(i)) => name_of(*i), Some(other) => format!("{other:?}"), None => String::new() };
                    println!("    {key:<22} {n:<40} {v}");
                }
            }
            for key in ["BlendMode", "TwoSided", "BasePropertyOverrides"] {
                if let Some(v) = props.get(key) {
                    println!("    {key} = {v:?}");
                }
            }
        }
    }
}
