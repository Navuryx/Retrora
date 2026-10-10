#[path = "inspect.rs"]
#[allow(dead_code)]
mod inspect;
use retrora_web::package::Value;

fn main() {
    for stem in std::env::args().skip(1) {
        let files = inspect::package_files(&stem);
        let Some(header) = files.get("uasset").or(files.get("umap")).cloned() else { println!("{stem}: missing"); continue };
        let pkg = retrora_web::package::Package::parse(header, files.get("uexp").cloned().unwrap_or_default(), files.get("ubulk").cloned().unwrap_or_default()).unwrap();
        println!("== {stem}");
        for (k, im) in pkg.imports.iter().enumerate() {
            if im.class_name.contains("Texture") || im.class_name.contains("Material") {
                println!("  import {} {}", im.class_name, pkg.import_path(-(k as i32) - 1));
            }
        }
        for (k, e) in pkg.exports.iter().enumerate() {
            if pkg.class_name(e) == "Texture2D" {
                if let Some((f, w, h, d)) = retrora_web::island::texture_mip(&pkg, k, 256) {
                    if f == "PF_DXT1" || f == "PF_DXT5" {
                        let rgba = if f == "PF_DXT1" { retrora_web::island::decode_bc1(&d, w, h) } else { retrora_web::island::decode_bc3(&d, w, h) };
                        let mut raw = Vec::new();
                        for y in 0..h {
                            raw.push(0u8);
                            for c in 0..4 {
                                for x in 0..w {
                                    let p = &rgba[(y * w + x) * 4..];
                                    let v = if c == 3 { [p[0], p[1], p[2]] } else { [p[c], p[c], p[c]] };
                                    raw.extend_from_slice(&v);
                                }
                            }
                        }
                        let chunk = |out: &mut Vec<u8>, kind: &[u8], data: &[u8]| {
                            out.extend_from_slice(&(data.len() as u32).to_be_bytes());
                            let mut body = kind.to_vec();
                            body.extend_from_slice(data);
                            out.extend_from_slice(&body);
                            let mut crc = 0xffff_ffffu32;
                            for b in &body {
                                crc ^= *b as u32;
                                for _ in 0..8 {
                                    crc = if crc & 1 != 0 { 0xedb8_8320 ^ (crc >> 1) } else { crc >> 1 };
                                }
                            }
                            out.extend_from_slice(&(!crc).to_be_bytes());
                        };
                        let mut png = vec![0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A];
                        let mut ihdr = ((w * 4) as u32).to_be_bytes().to_vec();
                        ihdr.extend_from_slice(&(h as u32).to_be_bytes());
                        ihdr.extend_from_slice(&[8, 2, 0, 0, 0]);
                        chunk(&mut png, b"IHDR", &ihdr);
                        chunk(&mut png, b"IDAT", &miniz_oxide::deflate::compress_to_vec_zlib(&raw, 6));
                        chunk(&mut png, b"IEND", &[]);
                        std::fs::write(format!("{}/tmp-{}.png", std::env::var("TEMP").unwrap(), e.name), png).unwrap();
                    }
                }
                if let Some((f, w, h, d)) = retrora_web::island::texture_mip(&pkg, k, 64) {
                    println!("  texture {} {f} {w}x{h} {} bytes", e.name, d.len());
                    if f == "PF_DXT1" || f == "PF_DXT5" {
                        let rgba = if f == "PF_DXT1" { retrora_web::island::decode_bc1(&d, w, h) } else { retrora_web::island::decode_bc3(&d, w, h) };
                        for c in 0..4 {
                            let vals: Vec<u8> = rgba.chunks(4).map(|p| p[c]).collect();
                            let low = vals.iter().filter(|v| **v < 25).count() * 100 / vals.len();
                            let high = vals.iter().filter(|v| **v > 230).count() * 100 / vals.len();
                            let mean = vals.iter().map(|v| *v as u32).sum::<u32>() / vals.len() as u32;
                            println!("    channel {c}: low {low}% high {high}% mean {mean}");
                        }
                    }
                }
            }
            let Some((props, _)) = pkg.properties(pkg.export_bytes(e)) else { continue };
            println!("  export {} : {}", e.name, pkg.class_name(e));
            for (key, v) in &props {
                match v {
                    Value::Structs(list) => {
                        for s in list {
                            let name = match s.get("ParameterName") { Some(Value::Name(n)) => n.clone(), _ => String::new() };
                            let val = match s.get("ParameterValue") { Some(Value::Ref(i)) => pkg.import_path(*i), Some(o) => format!("{o:?}"), None => format!("{s:?}") };
                            println!("    {key}: {name} = {val}");
                        }
                    }
                    Value::Ref(i) if *i < 0 => println!("    {key} -> {}", pkg.import_path(*i)),
                    other => println!("    {key} = {other:?}"),
                }
            }
        }
    }
}
