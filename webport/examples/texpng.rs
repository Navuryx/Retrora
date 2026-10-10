//! Writes a texture from the local 1.8.1 paks to a PNG: `cargo run --release --example texpng -- <out dir> UI/Path/T_Name ...`
#[path = "inspect.rs"]
#[allow(dead_code)]
mod inspect;

fn png(w: u32, h: u32, rgba: &[u8]) -> Vec<u8> {
    let mut raw = Vec::with_capacity(rgba.len() + h as usize);
    for row in rgba.chunks((w * 4) as usize) {
        raw.push(0u8);
        raw.extend_from_slice(row);
    }
    let chunk = |out: &mut Vec<u8>, kind: &[u8], data: &[u8]| {
        out.extend_from_slice(&(data.len() as u32).to_be_bytes());
        let mut body = kind.to_vec();
        body.extend_from_slice(data);
        let mut crc = 0xffff_ffffu32;
        for b in &body {
            crc ^= *b as u32;
            for _ in 0..8 {
                crc = if crc & 1 != 0 { 0xedb8_8320 ^ (crc >> 1) } else { crc >> 1 };
            }
        }
        out.extend_from_slice(&body);
        out.extend_from_slice(&(!crc).to_be_bytes());
    };
    let mut out = vec![0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A];
    let mut ihdr = w.to_be_bytes().to_vec();
    ihdr.extend_from_slice(&h.to_be_bytes());
    ihdr.extend_from_slice(&[8, 6, 0, 0, 0]);
    chunk(&mut out, b"IHDR", &ihdr);
    chunk(&mut out, b"IDAT", &miniz_oxide::deflate::compress_to_vec_zlib(&raw, 6));
    chunk(&mut out, b"IEND", &[]);
    out
}

fn main() {
    let mut args = std::env::args().skip(1);
    let dir = std::path::PathBuf::from(args.next().expect("out dir"));
    for stem in args {
        let files = inspect::package_files(&stem);
        let Some(header) = files.get("uasset").cloned() else {
            println!("{stem}: not found");
            continue;
        };
        let pkg = retrora_web::package::Package::parse(header, files.get("uexp").cloned().unwrap_or_default(), files.get("ubulk").cloned().unwrap_or_default()).unwrap();
        match retrora_web::scene::decode_texture_max(&pkg, 4096) {
            Some((w, h, rgba)) => {
                let name = stem.rsplit('/').next().unwrap_or(&stem);
                std::fs::write(dir.join(format!("{name}.png")), png(w, h, &rgba)).unwrap();
                println!("{stem}: {w}x{h}");
            }
            None => println!("{stem}: not decoded"),
        }
    }
}
