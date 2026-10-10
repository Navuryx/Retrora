//! The native part of an AnimSequence after its tagged properties, as hex: `cargo run --release --example animdump -- <package>`
#[path = "inspect.rs"]
#[allow(dead_code)]
mod inspect;

fn main() {
    for stem in std::env::args().skip(1) {
        let files = inspect::package_files(&stem);
        let Some(header) = files.get("uasset").cloned() else {
            println!("{stem}: not found");
            continue;
        };
        let pkg = retrora_web::package::Package::parse(header, files.get("uexp").cloned().unwrap_or_default(), files.get("ubulk").cloned().unwrap_or_default()).unwrap();
        let e = pkg.exports.iter().find(|e| pkg.class_name(e) == "AnimSequence").expect("an AnimSequence");
        let data = pkg.export_bytes(e);
        let (props, end) = pkg.properties(data).unwrap();
        let tracks = match props.get("TrackToSkeletonMapTable") {
            Some(retrora_web::package::Value::Structs(l)) => l.len(),
            _ => 0,
        };
        println!("== {stem}: export {} bytes, properties end at {end}, {tracks} tracks, ubulk {}", data.len(), files.get("ubulk").map(|b| b.len()).unwrap_or(0));
        let i32_at = |p: usize| i32::from_le_bytes(data[p..p + 4].try_into().unwrap());
        let mut p = end + 4 + 16 + 2 + 4;
        println!("formats {:?}", &data[p..p + 4]);
        p += 4;
        let n = i32_at(p) as usize;
        let offsets: Vec<i32> = (0..n).map(|k| i32_at(p + 4 + k * 4)).collect();
        p += 4 + n * 4;
        println!("track offsets {n}: {:?}", &offsets[..offsets.len().min(16)]);
        let ns = i32_at(p) as usize;
        println!("scale offsets {ns} at {p}, strip size {}: {:?}", i32_at(p + 4 + ns * 4), (0..ns.min(20)).map(|k| i32_at(p + 4 + k * 4)).collect::<Vec<_>>());
        println!("all track offsets: {:?}", &offsets[..offsets.len().min(40)]);
        p += 4 + ns * 4 + 4;
        let nm = i32_at(p) as usize;
        println!("track to skeleton {nm} at {p}");
        p += 4 + nm * 4;
        for q in p..data.len().saturating_sub(4) {
            let v = i32_at(q);
            if v > 64 && (q + 4 + v as usize) <= data.len() && data.len() - (q + 4 + v as usize) < 64 {
                println!("byte stream candidate at {q}: {v} bytes, {} left after", data.len() - (q + 4 + v as usize));
            }
        }
        let _ = p;
        let stream_at = (p..data.len() - 8).find(|&q| { let v = i32_at(q); v > 0 && q + 4 + v as usize + 4 == data.len() }).unwrap();
        let stream = &data[stream_at + 4..];
        for shift in -40i32..=40 {
            let ok = offsets.iter().filter(|o| **o >= 0).filter(|o| {
                let at = stream_at as i32 + 4 + **o + shift;
                if at < 0 || at as usize + 4 > data.len() { return false }
                let h = u32::from_le_bytes(data[at as usize..at as usize + 4].try_into().unwrap());
                (h >> 28) <= 6 && (h & 0xFFFFFF) >= 1 && (h & 0xFFFFFF) <= 19
            }).count();
            if ok > 20 { println!("  shift {shift}: {ok} of {} headers plausible", offsets.iter().filter(|o| **o >= 0).count()); }
        }
        for row in 0..5 {
            let at = stream_at - 32 + row * 16;
            let hex: Vec<String> = data[at..at + 16].iter().map(|b| format!("{b:02x}")).collect();
            println!("  {at:6} {}", hex.join(" "));
        }
        for (k, o) in offsets.iter().enumerate() {
            if *o < 0 { continue }
            let at = stream_at + 4 - 12 + *o as usize;
            let h = u32::from_le_bytes(data[at..at + 4].try_into().unwrap());
            if k < 16 {
                println!("  odd offset[{k}] = {o}: format {} flags {:04b} keys {} (raw {h:08x})", h >> 28, (h >> 24) & 15, h & 0xFFFFFF);
            }
        }
        for row in 0..9 {
            let rel = 380 + row * 16;
            let at = stream_at + 4 - 12 + rel;
            let hex: Vec<String> = data[at..at + 16].iter().map(|b| format!("{b:02x}")).collect();
            println!("  rel {rel:5} {}", hex.join(" "));
        }
        {
            let base = stream_at + 4 - 12;
            let mut rel = 12usize;
            let mut starts = Vec::new();
            while base + rel + 4 <= data.len() - 4 && starts.len() < 400 {
                let h = u32::from_le_bytes(data[base + rel..base + rel + 4].try_into().unwrap());
                let (fmt, flags, keys) = (h >> 28, (h >> 24) & 15, (h & 0xFFFFFF) as usize);
                if fmt > 6 || keys == 0 || keys > 19 { println!("  walk stops at rel {rel}: {h:08x}"); break; }
                let mask = if flags & 7 == 0 { 7 } else { flags & 7 };
                let n = [3usize, 1, 1, 2, 1, 2, 2, 3][(flags & 7) as usize];
                let comps = match fmt { 0 => 4, 4 | 5 => 3, 1 | 2 | 3 => n, _ => 0 };
                let per_comp: usize = std::env::var("FIXED").ok().and_then(|v| v.parse().ok()).unwrap_or(8);
                let fixed = if fmt == 3 { per_comp * (0..3).filter(|c| mask & (1 << c) != 0).count() } else { 0 };
                let per = match fmt { 0 | 1 | 5 => 4 * comps, 2 => 2 * comps, 3 | 4 => 4, _ => 0 };
                let mut end = rel + 4 + fixed + per * keys;
                if flags & 8 != 0 && keys > 1 { end = ((end + 3) & !3) + keys; }
                end = (end + 3) & !3;
                starts.push((rel, fmt, flags, keys));
                rel = end;
            }
            let union: Vec<i32> = offsets.iter().copied().filter(|o| *o >= 0).collect();
            let hits = union.iter().filter(|o| starts.iter().any(|s| s.0 as i32 == **o)).count();
            println!("walk: {} chunks, {hits} of {} track offsets are chunk starts", starts.len(), union.len());
        }
        for (k, o) in offsets.iter().enumerate().take(0) {
            if *o < 0 { continue }
            let h = u32::from_le_bytes(stream[*o as usize..*o as usize + 4].try_into().unwrap());
            println!("  offset[{k}] = {o}: format {} flags {:04b} keys {}", h >> 28, (h >> 24) & 15, h & 0xFFFFFF);
        }
        match retrora_web::anim::read_checked(&pkg) {
            Err(why) => println!("not decoded: {why}"),
            Ok(a) => {
                println!("decoded: {} frames, {:.2} s, additive {}, {} tracks", a.frames, a.length, a.additive, a.tracks.len());
                let norms: Vec<f32> = a.tracks.iter().flat_map(|t| t.rotation.iter().map(|q| (q[0] * q[0] + q[1] * q[1] + q[2] * q[2] + q[3] * q[3]).sqrt())).collect();
                let bad = norms.iter().filter(|n| (*n - 1.0).abs() > 0.02).count();
                println!("rotation keys {}, off unit length {bad}", norms.len());
                for t in a.tracks.iter().take(8) {
                    println!("  bone {:3} rot {:2} keys {:?} times {}  trans {:2} keys {:?}", t.bone, t.rotation.len(), t.rotation.first().map(|q| q.map(|v| (v * 1000.0).round() / 1000.0)), t.rotation_frames.is_some(), t.translation.len(), t.translation.first().map(|v| v.map(|c| c.round())));
                }
            }
        }
    }
}
