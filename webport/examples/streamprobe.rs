use retrora_web::package::Package;
use retrora_web::stream::{level_ranges, Config, Kind, Streamer, DEFAULT_RADIUS};
use retrora_web::{pak, Library};
use std::fs::File;
use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::time::Instant;

struct Source {
    files: Vec<File>,
    library: Library,
    bytes: [u64; Kind::ALL.len()],
    requests: [u64; Kind::ALL.len()],
}

fn read_at(file: &mut File, start: u64, len: u64) -> std::io::Result<Vec<u8>> {
    file.seek(SeekFrom::Start(start))?;
    let mut buf = vec![0u8; len as usize];
    file.read_exact(&mut buf)?;
    Ok(buf)
}

impl Source {
    fn open(folder: &Path) -> Result<Source, String> {
        let mut paths: Vec<PathBuf> = std::fs::read_dir(folder)
            .map_err(|e| format!("{}: {e}", folder.display()))?
            .filter_map(|e| e.ok().map(|e| e.path()))
            .filter(|p| p.extension().and_then(|x| x.to_str()) == Some("pak"))
            .collect();
        paths.sort();
        let mut source = Source { files: Vec::new(), library: Library::default(), bytes: [0; Kind::ALL.len()], requests: [0; Kind::ALL.len()] };
        for path in paths {
            let mut file = File::open(&path).map_err(|e| format!("{}: {e}", path.display()))?;
            let size = file.metadata().map_err(|e| e.to_string())?.len();
            let tail = read_at(&mut file, size.saturating_sub(64), 64.min(size)).map_err(|e| e.to_string())?;
            let Some((version, offset, len)) = pak::footer(&tail) else { continue };
            let index = read_at(&mut file, offset, len).map_err(|e| e.to_string())?;
            let (_, entries) = pak::parse_index(&index, version)?;
            source.library.add_entries(version, entries);
            source.files.push(file);
        }
        Ok(source)
    }

    fn package(&mut self, path: &str, bulk: bool, kind: Kind, verbose: bool) -> Option<Package> {
        let parts = self.library.package_parts(path, kind.needs_body(), bulk);
        if parts.is_empty() {
            return None;
        }
        let mut out: [Vec<u8>; 3] = Default::default();
        for (slot, id, version, entry) in parts {
            let (start, len) = pak::span(version, &entry);
            let raw = read_at(&mut self.files[id], start, len).ok()?;
            self.bytes[kind.index()] += len;
            self.requests[kind.index()] += 1;
            if verbose && len >= 1_048_576 {
                println!("  {} {:.2} MB {}", kind.name(), len as f64 / 1_048_576.0, entry.name);
            }
            out[slot] = pak::extract(version, &entry, &raw)?;
        }
        let [header, uexp, ubulk] = out;
        Package::parse(header, uexp, ubulk)
    }

    fn level(&mut self, path: &str, verbose: bool) -> Option<Package> {
        let k = Kind::Level.index();
        let mut header = Vec::new();
        for (_, id, version, entry) in self.library.package_parts(path, false, false) {
            let (start, len) = pak::span(version, &entry);
            let raw = read_at(&mut self.files[id], start, len).ok()?;
            self.bytes[k] += len;
            self.requests[k] += 1;
            header = pak::extract(version, &entry, &raw)?;
        }
        let outline = Package::parse(header.clone(), Vec::new(), Vec::new())?;
        let wanted = level_ranges(&outline);
        let (id, size, runs) = self.library.sparse_parts(path, "uexp", &wanted)?;
        let mut uexp = vec![0u8; size];
        let mut fetched = 0;
        for run in &runs {
            let raw = read_at(&mut self.files[id], run.file_start, run.file_len).ok()?;
            fetched += run.file_len;
            self.requests[k] += 1;
            pak::fill_run(run, &raw, &mut uexp)?;
        }
        self.bytes[k] += fetched;
        if verbose && fetched >= 1_048_576 {
            println!("  level {:.2} MB of {:.2} MB in {} runs {path}", fetched as f64 / 1_048_576.0, size as f64 / 1_048_576.0, runs.len());
        }
        Package::parse(header, uexp, Vec::new())
    }
}

fn arg(args: &[String], name: &str) -> Option<String> {
    args.iter().position(|a| a == name).and_then(|i| args.get(i + 1)).cloned()
}

fn point(text: &str) -> Result<[f32; 3], String> {
    let v: Vec<f32> = text.split(',').map(|s| s.trim().parse::<f32>().map_err(|_| format!("not a number: {s}"))).collect::<Result<_, _>>()?;
    match v.as_slice() {
        [x, y, z] => Ok([*x, *y, *z]),
        _ => Err(format!("expected x,y,z: {text}")),
    }
}

#[derive(Clone, Copy)]
struct Options {
    verbose: bool,
    full_levels: bool,
}

fn settle(streamer: &mut Streamer, source: &mut Source, camera: [f32; 3], o: Options) -> usize {
    let mut rounds = 0;
    loop {
        let wanted = streamer.plan(camera, 8);
        if wanted.is_empty() {
            return rounds;
        }
        rounds += 1;
        for r in wanted {
            let pkg = if matches!(r.kind, Kind::Level | Kind::Material) && !o.full_levels { source.level(&r.path, o.verbose) } else { source.package(r.package(), r.bulk, r.kind, o.verbose) };
            streamer.add(&r, pkg.as_ref());
        }
        streamer.take_jobs();
    }
}

fn report(label: &str, streamer: &Streamer, source: &Source, camera: [f32; 3], seconds: f64) {
    let c = streamer.counts();
    let m = streamer.memory();
    let list = streamer.draw_list(camera, [1.0, 0.0, 0.0]);
    let mb = |b: u64| b as f64 / 1_048_576.0;
    println!("== {label} at {:?} ({seconds:.1} s)", camera);
    for k in Kind::ALL {
        println!("  {:<9} {:>6} reads {:>10.2} MB", k.name(), source.requests[k.index()], mb(source.bytes[k.index()]));
    }
    println!("  fetched total {:.2} MB in {} reads", mb(source.bytes.iter().sum()), source.requests.iter().sum::<u64>());
    println!("  meshes ready {} of {}, textures ready {} of {}, placements {}, map levels {}", c[0], c[1], c[2], c[3], c[4], c[5]);
    println!("  memory {:.1} MB (meshes {:.1}, textures {:.1}, placements {:.1}), evictions {}", mb(m.total()), mb(m.meshes), mb(m.textures), mb(m.placements), streamer.evictions);
    println!("  draw list facing +x: {} draws, {} instances, {} triangles", list.draws.len(), list.instances.len() / 16, list.triangles);
}

fn main() -> Result<(), String> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let folder = args.first().ok_or("usage: streamprobe <Paks folder> [--at x,y,z] [--to x,y,z] [--budget MB] [--radius uu] [--verbose] [--full-levels]")?;
    let at = arg(&args, "--at").map(|s| point(&s)).transpose()?.unwrap_or([0.0, 0.0, 3_000.0]);
    let budget = arg(&args, "--budget").and_then(|s| s.parse::<u64>().ok()).map(|mb| mb * 1_048_576);
    let radius = arg(&args, "--radius").and_then(|s| s.parse::<f32>().ok()).unwrap_or(DEFAULT_RADIUS);
    let mut config = Config { radius, ..Config::default() };
    if let Some(b) = budget {
        config.budget = b;
    }
    let started = Instant::now();
    let mut source = Source::open(Path::new(folder))?;
    println!("{} paks, {} packages, budget {} MB, radius {radius}", source.files.len(), source.library.package_count(), config.budget / 1_048_576);
    let options = Options { verbose: args.iter().any(|a| a == "--verbose"), full_levels: args.iter().any(|a| a == "--full-levels") };
    let mut streamer = Streamer::new(config);
    // `--lobby`: the 1.8.1 lobby level where the browser puts it, seen from the party camera.
    let lobby = args.iter().any(|a| a == "--lobby");
    let at = if lobby {
        streamer.add_map_level(retrora_web::lobby::LEVEL, retrora_web::lobby::level_place());
        retrora_web::lobby::shifted(retrora_web::lobby::CAMERA)
    } else {
        at
    };
    let rounds = settle(&mut streamer, &mut source, at, options);
    report(&format!("settled after {rounds} rounds"), &streamer, &source, at, started.elapsed().as_secs_f64());
    if let Some(filter) = arg(&args, "--show") {
        for line in streamer.mesh_report(&filter) {
            println!("  {line}");
        }
    }
    if let Some(to) = arg(&args, "--to").map(|s| point(&s)).transpose()? {
        let steps = 10;
        for k in 1..=steps {
            let t = k as f32 / steps as f32;
            let p = [at[0] + (to[0] - at[0]) * t, at[1] + (to[1] - at[1]) * t, at[2] + (to[2] - at[2]) * t];
            settle(&mut streamer, &mut source, p, options);
        }
        report("after moving", &streamer, &source, to, started.elapsed().as_secs_f64());
    }
    Ok(())
}
