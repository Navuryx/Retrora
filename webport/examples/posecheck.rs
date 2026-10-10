//! Poses the default character with an animation and writes side and front silhouettes to a PNG:
//! `cargo run --release --example posecheck -- <out.png> <anim package> [seconds]`
#[path = "inspect.rs"]
#[allow(dead_code)]
mod inspect;

use retrora_web::{anim, package::Package, pose, skeletal};

fn package(stem: &str) -> Package {
    let f = inspect::package_files(stem);
    Package::parse(f.get("uasset").cloned().expect(stem), f.get("uexp").cloned().unwrap_or_default(), f.get("ubulk").cloned().unwrap_or_default()).unwrap()
}

fn png(w: u32, h: u32, rgba: &[u8]) -> Vec<u8> {
    let mut raw = Vec::new();
    for row in rgba.chunks((w * 4) as usize) {
        raw.push(0);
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
    let args: Vec<String> = std::env::args().skip(1).collect();
    let body = skeletal::read(&package("Athena/Heroes/Meshes/Bodies/SK_M_Med_Soldier_04_ATH")).expect("body");
    let head = skeletal::read(&package("Athena/Heroes/Meshes/Heads/SK_M_MED_Head_01_ATH")).expect("head");
    let skeleton = skeletal::skeleton_bones(&package("Characters/Player/Male/Male_Avg_Base/Fortnite_M_Avg_Player_Skeleton")).expect("skeleton");
    let a = anim::read_checked(&package(&args[1])).expect("anim");
    let t: f32 = args.get(2).and_then(|v| v.parse().ok()).unwrap_or(0.0);
    let posed = pose::sample(&a, &skeleton, t);
    let matched = body.bones.iter().filter(|b| posed.contains_key(&b.name.to_ascii_lowercase())).count();
    println!("{} body bones, {} head bones, {} of the body's bones animated, {} tracks, {:.2} s", body.bones.len(), head.bones.len(), matched, a.tracks.len(), a.length);
    let pose_now = pose::component(&body.bones, &posed);
    let b = pose::posed_mesh(&body, &posed);
    let h = pose::follow(&head, &pose::named_pose(&body.bones, &pose_now));
    let (w, hgt) = (512u32, 256u32);
    let mut img = vec![30u8; (w * hgt * 4) as usize];
    let mut plot = |x: f32, y: f32, c: [u8; 3]| {
        let (px, py) = (x as i32, y as i32);
        if px >= 0 && py >= 0 && px < w as i32 && py < hgt as i32 {
            let o = ((py as u32 * w + px as u32) * 4) as usize;
            img[o..o + 4].copy_from_slice(&[c[0], c[1], c[2], 255]);
        }
    };
    let (mut lo, mut hi) = ([f32::MAX; 3], [f32::MIN; 3]);
    for (mesh, colour) in [(&b, [230, 180, 120]), (&h, [120, 200, 255])] {
        for p in mesh.positions.chunks(3) {
            for k in 0..3 {
                lo[k] = lo[k].min(p[k]);
                hi[k] = hi[k].max(p[k]);
            }
            // Left: seen from the side (y across, z up). Right: from the front (x across, z up).
            plot(128.0 + p[1], 230.0 - p[2], colour);
            plot(384.0 + p[0], 230.0 - p[2], colour);
        }
    }
    println!("bounds {:?} .. {:?}", lo.map(|v| v.round()), hi.map(|v| v.round()));
    std::fs::write(&args[0], png(w, hgt, &img)).unwrap();
}
