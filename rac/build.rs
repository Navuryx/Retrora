use std::env;
use std::path::{Path, PathBuf};
use std::process::Command;

fn main() {
    println!("cargo:rerun-if-changed=assets/rac.ico");
    println!("cargo:rerun-if-changed=build.rs");
    let windows = env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows");
    let msvc = env::var("CARGO_CFG_TARGET_ENV").as_deref() == Ok("msvc");
    if !windows || !msvc {
        return;
    }
    if let Err(problem) = embed_icon() {
        println!("cargo:warning=Retrora Anti-Cheat is built without its icon: {problem}");
    }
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
