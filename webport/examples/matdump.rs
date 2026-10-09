#[path = "inspect.rs"]
#[allow(dead_code)]
mod inspect;
use retrora_web::package::Reader;
fn main() {
    let stem = std::env::args().nth(1).unwrap();
    let files = inspect::package_files(&stem);
    let pkg = retrora_web::package::Package::parse(files["uasset"].clone(), files.get("uexp").cloned().unwrap_or_default(), files.get("ubulk").cloned().unwrap_or_default()).unwrap();
    let e = pkg.exports.iter().find(|e| pkg.class_name(e) == "StaticMesh").unwrap();
    let data = pkg.export_bytes(e);
    let mut r = Reader::new(data, 0);
    loop {
        let at = r.p;
        let name = pkg.fname(&mut r).unwrap();
        if name == "None" { break; }
        let ty = pkg.fname(&mut r).unwrap();
        let size = r.i32().unwrap();
        let idx = r.i32().unwrap();
        println!("@{at} {name} {ty} size {size} idx {idx}");
        let show = &data[r.p..(r.p + 120).min(data.len())];
        println!("   {}", show.iter().map(|b| format!("{b:02x}")).collect::<Vec<_>>().join(" "));
        // skip: type extras + guid flag + value
        match ty.as_str() {
            "StructProperty" => { pkg.fname(&mut r); r.guid(); }
            "BoolProperty" => { r.u8(); }
            "ByteProperty" | "EnumProperty" | "ArrayProperty" => { let i = pkg.fname(&mut r).unwrap(); println!("   inner {i}"); }
            _ => {}
        }
        if r.u8() == Some(1) { r.guid(); }
        r.p += size as usize;
    }
    for (i, n) in pkg.names.iter().enumerate().skip(79) { print!("{i}:{n} "); }
    println!();
}
