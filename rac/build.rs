use std::env;
use std::path::{Path, PathBuf};
use std::process::Command;

fn main() {
    println!("cargo:rerun-if-changed=assets/rac.ico");
    println!("cargo:rerun-if-changed=signing/ticket.key");
    println!("cargo:rerun-if-changed=build.rs");
    if let Err(problem) = generate_key_shares() {
        panic!("Failed to generate obfuscated RAC key shares: {problem}");
    }
    let windows = env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows");
    let msvc = env::var("CARGO_CFG_TARGET_ENV").as_deref() == Ok("msvc");
    if !windows || !msvc {
        return;
    }
    if let Err(problem) = embed_icon() {
        println!("cargo:warning=Retrora Anti-Cheat is built without its icon: {problem}");
    }
}

/// Splits `signing/ticket.key` into three XOR-masked shares with a rolling byte mixer so the
/// plaintext HMAC key never sits contiguously inside `.rdata`. Reconstructed strictly on the stack
/// for each signing call and zeroized immediately afterward.
fn generate_key_shares() -> Result<(), String> {
    let manifest_dir = PathBuf::from(env::var("CARGO_MANIFEST_DIR").map_err(|e| e.to_string())?);
    let out_dir = PathBuf::from(env::var("OUT_DIR").map_err(|e| e.to_string())?);
    let key_path = manifest_dir.join("signing").join("ticket.key");
    let raw = std::fs::read_to_string(&key_path).map_err(|e| format!("{}: {e}", key_path.display()))?;
    let key = raw.trim().as_bytes();
    if key.len() < 32 {
        return Err("signing/ticket.key must be at least 32 bytes".into());
    }

    // Derive deterministic pseudo-random pad from the key contents and length (no fixed 0xAA byte).
    let mut state: u64 = 0x9e37_79b9_7f4a_7c15 ^ (key.len() as u64).wrapping_mul(0xbf58_476d_1ce4_e5b9);
    for &b in key {
        state = state.rotate_left(13).wrapping_mul(0x94d0_49bb_1331_11eb) ^ (b as u64);
    }
    let mut share_a = Vec::with_capacity(key.len());
    let mut share_b = Vec::with_capacity(key.len());
    let mut share_c = Vec::with_capacity(key.len());
    let mut s = state;
    for (idx, &byte) in key.iter().enumerate() {
        s = s.wrapping_add(0x9e37_79b9_7f4a_7c15);
        let mut z = s;
        z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        z ^= z >> 31;
        let a = (z & 0xff) as u8;
        let b = ((z >> 8) & 0xff) as u8;
        let rot = ((idx as u8).wrapping_mul(37)).wrapping_add(((z >> 16) & 0xff) as u8);
        let c = byte ^ a ^ b ^ rot;
        share_a.push(a);
        share_b.push(b);
        share_c.push(c);
    }

    let mut code = String::with_capacity(2048);
    code.push_str(&format!("pub const KEY_LEN: usize = {};\n", key.len()));
    code.push_str(&format!("const SEED: u64 = 0x{state:016x};\n"));
    code.push_str(&format!("const SHARE_A: [u8; KEY_LEN] = {:?};\n", share_a));
    code.push_str(&format!("const SHARE_B: [u8; KEY_LEN] = {:?};\n", share_b));
    code.push_str(&format!("const SHARE_C: [u8; KEY_LEN] = {:?};\n", share_c));
    code.push_str(
        "pub fn with_ticket_key<R>(f: impl FnOnce(&[u8]) -> R) -> R {\n\
            let mut key = [0u8; KEY_LEN];\n\
            let mut s = SEED;\n\
            let mut i = 0;\n\
            while i < KEY_LEN {\n\
                s = s.wrapping_add(0x9e37_79b9_7f4a_7c15);\n\
                let mut z = s;\n\
                z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);\n\
                z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);\n\
                z ^= z >> 31;\n\
                let rot = ((i as u8).wrapping_mul(37)).wrapping_add(((z >> 16) & 0xff) as u8);\n\
                let a = unsafe { core::ptr::read_volatile(&SHARE_A[i]) };\n\
                let b = unsafe { core::ptr::read_volatile(&SHARE_B[i]) };\n\
                let c = unsafe { core::ptr::read_volatile(&SHARE_C[i]) };\n\
                key[i] = a ^ b ^ c ^ rot;\n\
                i += 1;\n\
            }\n\
            let out = f(&key);\n\
            retrora_rac::zeroize_bytes(&mut key);\n\
            out\n\
        }\n",
    );
    std::fs::write(out_dir.join("key_shares.rs"), code).map_err(|e| e.to_string())?;
    Ok(())
}

fn embed_icon() -> Result<(), String> {
    let manifest_dir = PathBuf::from(env::var("CARGO_MANIFEST_DIR").map_err(|e| e.to_string())?);
    let out_dir = PathBuf::from(env::var("OUT_DIR").map_err(|e| e.to_string())?);
    let icon = manifest_dir.join("assets").join("rac.ico");
    if !icon.is_file() {
        return Err(format!("{} is missing", icon.display()));
    }
    let script = out_dir.join("retrora-rac.rc");
    let icon_path = icon.display().to_string().replace('\\', "\\\\");
    std::fs::write(&script, format!("1 ICON \"{icon_path}\"\n")).map_err(|e| e.to_string())?;
    let compiled = out_dir.join("retrora-rac.res");
    let rc = find_rc().ok_or("rc.exe from the Windows SDK was not found")?;
    let status = Command::new(&rc)
        .arg("/nologo")
        .arg("/fo")
        .arg(&compiled)
        .arg(&script)
        .status()
        .map_err(|e| format!("{}: {e}", rc.display()))?;
    if !status.success() {
        return Err(format!("{} failed with {status}", rc.display()));
    }
    println!("cargo:rustc-link-arg-bins={}", compiled.display());
    Ok(())
}

fn find_rc() -> Option<PathBuf> {
    if let Some(path) = env::var_os("RC").map(PathBuf::from).filter(|p| p.is_file()) {
        return Some(path);
    }
    let host = if cfg!(target_arch = "aarch64") { "arm64" } else { "x64" };
    let roots = [env::var_os("ProgramFiles(x86)"), env::var_os("ProgramFiles")];
    let mut found: Vec<PathBuf> = roots
        .into_iter()
        .flatten()
        .map(|root| Path::new(&root).join("Windows Kits").join("10").join("bin"))
        .filter_map(|bin| std::fs::read_dir(bin).ok())
        .flat_map(|entries| entries.flatten().map(|e| e.path().join(host).join("rc.exe")))
        .filter(|p| p.is_file())
        .collect();
    found.sort();
    found.pop()
}
