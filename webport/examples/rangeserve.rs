use std::fs::File;
use std::io::{BufRead, BufReader, Read, Seek, SeekFrom, Write};
use std::net::{TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::sync::Arc;

const USAGE: &str = "usage: cargo run --release --example rangeserve -- [--port 8771] [--isolate] [--ignore-range] --mount /url/prefix/=<folder or file> ...";

struct Config {
    port: u16,
    mounts: Vec<(String, PathBuf)>,
    isolate: bool,
    ignore_range: bool,
}

fn config() -> Result<Config, String> {
    let mut args = std::env::args().skip(1);
    let mut c = Config { port: 8771, mounts: Vec::new(), isolate: false, ignore_range: false };
    while let Some(a) = args.next() {
        match a.as_str() {
            "--port" => c.port = args.next().and_then(|p| p.parse().ok()).ok_or("--port needs a number")?,
            "--isolate" => c.isolate = true,
            "--ignore-range" => c.ignore_range = true,
            "--mount" => {
                let m = args.next().ok_or("--mount needs /prefix/=path")?;
                let (prefix, path) = m.split_once('=').ok_or("--mount needs /prefix/=path")?;
                if !prefix.starts_with('/') {
                    return Err(format!("mount prefix {prefix:?} must start with /"));
                }
                c.mounts.push((prefix.to_string(), PathBuf::from(path)));
            }
            _ => return Err(USAGE.into()),
        }
    }
    if c.mounts.is_empty() {
        return Err(USAGE.into());
    }
    Ok(c)
}

fn resolve(mounts: &[(String, PathBuf)], url_path: &str) -> Option<PathBuf> {
    let path = url_path.split(['?', '#']).next().unwrap_or("");
    let path = percent_decode(path)?;
    for (prefix, target) in mounts {
        if target.is_file() {
            if path == *prefix {
                return Some(target.clone());
            }
            continue;
        }
        let Some(rest) = path.strip_prefix(prefix.as_str()) else { continue };
        let rest = if rest.is_empty() || rest.ends_with('/') { format!("{rest}index.html") } else { rest.to_string() };
        if rest.split('/').any(|s| s.is_empty() || s == "." || s == ".." || s.contains('\\') || s.contains(':')) {
            return None;
        }
        let candidate = target.join(rest);
        if candidate.is_file() {
            return Some(candidate);
        }
    }
    None
}

fn percent_decode(s: &str) -> Option<String> {
    let bytes = s.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' {
            let hex = std::str::from_utf8(bytes.get(i + 1..i + 3)?).ok()?;
            out.push(u8::from_str_radix(hex, 16).ok()?);
            i += 3;
        } else {
            out.push(bytes[i]);
            i += 1;
        }
    }
    String::from_utf8(out).ok()
}

fn content_type(path: &Path) -> &'static str {
    match path.extension().and_then(|e| e.to_str()).unwrap_or("").to_ascii_lowercase().as_str() {
        "html" => "text/html; charset=utf-8",
        "js" => "text/javascript; charset=utf-8",
        "wasm" => "application/wasm",
        "json" => "application/json",
        "css" => "text/css",
        "png" => "image/png",
        _ => "application/octet-stream",
    }
}

fn parse_range(value: &str, size: u64) -> Option<(u64, u64)> {
    let spec = value.trim().strip_prefix("bytes=")?;
    if spec.contains(',') || size == 0 {
        return None;
    }
    let (a, b) = spec.split_once('-')?;
    let (start, end) = match (a.trim(), b.trim()) {
        ("", n) => {
            let n: u64 = n.parse().ok()?;
            (size.saturating_sub(n), size - 1)
        }
        (a, "") => (a.parse().ok()?, size - 1),
        (a, b) => (a.parse().ok()?, b.parse::<u64>().ok()?.min(size - 1)),
    };
    (start <= end && start < size).then_some((start, end))
}

fn handle(mut stream: TcpStream, config: &Config) -> std::io::Result<()> {
    let mut reader = BufReader::new(stream.try_clone()?);
    loop {
        let mut line = String::new();
        if reader.read_line(&mut line)? == 0 {
            return Ok(());
        }
        let mut parts = line.split_whitespace();
        let (method, target) = (parts.next().unwrap_or("").to_string(), parts.next().unwrap_or("/").to_string());
        let mut range = None;
        let mut close = false;
        loop {
            let mut h = String::new();
            if reader.read_line(&mut h)? == 0 || h == "\r\n" || h == "\n" {
                break;
            }
            let (k, v) = h.split_once(':').unwrap_or((&h, ""));
            match k.trim().to_ascii_lowercase().as_str() {
                "range" => range = Some(v.trim().to_string()),
                "connection" if v.trim().eq_ignore_ascii_case("close") => close = true,
                _ => {}
            }
        }
        let mut headers = vec![
            ("Access-Control-Allow-Origin", "*".to_string()),
            ("Access-Control-Allow-Methods", "GET, HEAD, OPTIONS".to_string()),
            ("Access-Control-Allow-Headers", "Range".to_string()),
            ("Access-Control-Expose-Headers", "Content-Range, Content-Length, Accept-Ranges".to_string()),
            ("Cross-Origin-Resource-Policy", "cross-origin".to_string()),
            ("Cache-Control", "no-store".to_string()),
        ];
        if config.isolate {
            headers.push(("Cross-Origin-Opener-Policy", "same-origin".to_string()));
            headers.push(("Cross-Origin-Embedder-Policy", "require-corp".to_string()));
        }
        let (status, body): (&str, Option<(File, u64, u64)>) = if method == "OPTIONS" {
            ("204 No Content", None)
        } else if method != "GET" && method != "HEAD" {
            ("405 Method Not Allowed", None)
        } else if let Some(path) = resolve(&config.mounts, &target) {
            let mut file = File::open(&path)?;
            let size = file.metadata()?.len();
            headers.push(("Content-Type", content_type(&path).to_string()));
            if !config.ignore_range {
                headers.push(("Accept-Ranges", "bytes".to_string()));
            }
            match range.as_deref().filter(|_| !config.ignore_range) {
                Some(r) => match parse_range(r, size) {
                    Some((start, end)) => {
                        headers.push(("Content-Range", format!("bytes {start}-{end}/{size}")));
                        file.seek(SeekFrom::Start(start))?;
                        ("206 Partial Content", Some((file, start, end - start + 1)))
                    }
                    None => {
                        headers.push(("Content-Range", format!("bytes */{size}")));
                        ("416 Range Not Satisfiable", None)
                    }
                },
                None => ("200 OK", Some((file, 0, size))),
            }
        } else {
            ("404 Not Found", None)
        };
        let length = body.as_ref().map(|b| b.2).unwrap_or(0);
        let mut head = format!("HTTP/1.1 {status}\r\nContent-Length: {length}\r\n");
        for (k, v) in &headers {
            head.push_str(&format!("{k}: {v}\r\n"));
        }
        head.push_str("\r\n");
        stream.write_all(head.as_bytes())?;
        println!("{method} {target} range={} -> {status} {length} bytes", range.as_deref().unwrap_or("-"));
        if let (Some((file, _, len)), true) = (body, method == "GET") {
            let mut limited = file.take(len);
            if std::io::copy(&mut limited, &mut stream).is_err() {
                println!("  client stopped reading");
                return Ok(());
            }
        }
        if close {
            return Ok(());
        }
    }
}

fn main() {
    let config = match config() {
        Ok(c) => Arc::new(c),
        Err(e) => {
            eprintln!("{e}");
            std::process::exit(1);
        }
    };
    let listener = TcpListener::bind(("127.0.0.1", config.port)).unwrap_or_else(|e| {
        eprintln!("cannot listen on 127.0.0.1:{}: {e}", config.port);
        std::process::exit(1);
    });
    println!("serving on http://127.0.0.1:{}/ (ranges {})", config.port, if config.ignore_range { "IGNORED" } else { "on" });
    for (prefix, path) in &config.mounts {
        println!("  {prefix} -> {}", path.display());
    }
    for stream in listener.incoming().flatten() {
        let config = config.clone();
        std::thread::spawn(move || {
            let _ = handle(stream, &config);
        });
    }
}
