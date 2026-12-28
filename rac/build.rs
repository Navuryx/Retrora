use std::env;
use std::path::{Path, PathBuf};
use std::process::Command;

fn main() {
    println!("cargo:rerun-if-changed=assets/rac.ico");
    println!("cargo:rerun-if-changed=signing/ticket.key");
    println!("cargo:rerun-if-changed=build.rs");
    if let Err(problem) = generate_ticket_key_module() {
        panic!("Failed to read RAC ticket key: {problem}");
    }
    let windows = env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows");
    let msvc = env::var("CARGO_CFG_TARGET_ENV").as_deref() == Ok("msvc");
    if !windows || !msvc {
        return;
    }
    if let Err(problem) = embed_bin_resources(
        "RetroraAntiCheat",
        "Retrora Anti-Cheat Service",
        "RetroraAntiCheat.exe",
        "asInvoker",
    ) {
        println!("cargo:warning=RetroraAntiCheat is built without Windows metadata: {problem}");
    }
    if let Err(problem) = embed_bin_resources(
        "RetroraAntiCheatSetup",
        "Retrora Anti-Cheat Setup",
        "RetroraAntiCheatSetup.exe",
        "requireAdministrator",
    ) {
        println!("cargo:warning=RetroraAntiCheatSetup is built without Windows metadata: {problem}");
    }
}

/// Generates `OUT_DIR/key_shares.rs` cleanly without crypter-style XOR obfuscation stubs
/// (which trigger Defender ML false positives on unsigned binaries). HMAC intermediates are still
/// zeroized in memory after signing.
fn generate_ticket_key_module() -> Result<(), String> {
    let manifest_dir = PathBuf::from(env::var("CARGO_MANIFEST_DIR").map_err(|e| e.to_string())?);
    let out_dir = PathBuf::from(env::var("OUT_DIR").map_err(|e| e.to_string())?);
    let key_path = manifest_dir.join("signing").join("ticket.key");
    let raw = std::fs::read_to_string(&key_path).map_err(|e| format!("{}: {e}", key_path.display()))?;
    let key = raw.trim().as_bytes();
    if key.len() < 32 {
        return Err("signing/ticket.key must be at least 32 bytes".into());
    }
    let code = format!(
        "const TICKET_KEY: [u8; {}] = {key:?};\n\
         pub fn with_ticket_key<R>(f: impl FnOnce(&[u8]) -> R) -> R {{\n\
             f(&TICKET_KEY)\n\
         }}\n",
        key.len()
    );
    std::fs::write(out_dir.join("key_shares.rs"), code).map_err(|e| e.to_string())?;
    Ok(())
}

fn embed_bin_resources(
    bin_name: &str,
    description: &str,
    original_filename: &str,
    execution_level: &str,
) -> Result<(), String> {
    let manifest_dir = PathBuf::from(env::var("CARGO_MANIFEST_DIR").map_err(|e| e.to_string())?);
    let out_dir = PathBuf::from(env::var("OUT_DIR").map_err(|e| e.to_string())?);
    let icon = manifest_dir.join("assets").join("rac.ico");
    if !icon.is_file() {
        return Err(format!("{} is missing", icon.display()));
    }
    let manifest_xml = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<assembly xmlns="urn:schemas-microsoft-com:asm.v1" manifestVersion="1.0">
  <assemblyIdentity version="1.0.0.0" processorArchitecture="*" name="Navuryx.Retrora.{bin_name}" type="win32"/>
  <description>{description}</description>
  <trustInfo xmlns="urn:schemas-microsoft-com:asm.v3">
    <security>
      <requestedPrivileges>
        <requestedExecutionLevel level="{execution_level}" uiAccess="false"/>
      </requestedPrivileges>
    </security>
  </trustInfo>
  <compatibility xmlns="urn:schemas-microsoft-com:compatibility.v1">
    <application>
      <supportedOS Id="{{8e0f7a12-bfb3-4fe8-b9a5-48fd50a15a9a}}"/>
    </application>
  </compatibility>
</assembly>
"#
    );
    let manifest_path = out_dir.join(format!("{bin_name}.manifest"));
    std::fs::write(&manifest_path, manifest_xml).map_err(|e| e.to_string())?;

    let icon_path = icon.display().to_string().replace('\\', "\\\\");
    let manifest_rc = manifest_path.display().to_string().replace('\\', "\\\\");
    let rc_script = format!(
        "1 ICON \"{icon_path}\"\n\
         1 24 \"{manifest_rc}\"\n\
         1 VERSIONINFO\n\
         FILEVERSION 1,0,0,0\n\
         PRODUCTVERSION 1,0,0,0\n\
         FILEFLAGSMASK 0x3fL\n\
         FILEFLAGS 0x0L\n\
         FILEOS 0x40004L\n\
         FILETYPE 0x1L\n\
         FILESUBTYPE 0x0L\n\
         BEGIN\n\
           BLOCK \"StringFileInfo\"\n\
           BEGIN\n\
             BLOCK \"040904B0\"\n\
             BEGIN\n\
               VALUE \"CompanyName\", \"Navuryx\\0\"\n\
               VALUE \"FileDescription\", \"{description}\\0\"\n\
               VALUE \"FileVersion\", \"1.0.0\\0\"\n\
               VALUE \"InternalName\", \"{bin_name}\\0\"\n\
               VALUE \"LegalCopyright\", \"Copyright (C) Navuryx\\0\"\n\
               VALUE \"OriginalFilename\", \"{original_filename}\\0\"\n\
               VALUE \"ProductName\", \"Retrora\\0\"\n\
               VALUE \"ProductVersion\", \"1.0.0\\0\"\n\
             END\n\
           END\n\
           BLOCK \"VarFileInfo\"\n\
           BEGIN\n\
             VALUE \"Translation\", 0x0409, 1200\n\
           END\n\
         END\n"
    );
    let script = out_dir.join(format!("{bin_name}.rc"));
    std::fs::write(&script, rc_script).map_err(|e| e.to_string())?;
    let compiled = out_dir.join(format!("{bin_name}.res"));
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
    println!("cargo:rustc-link-arg-bin={bin_name}=/MANIFEST:NO");
    println!("cargo:rustc-link-arg-bin={bin_name}={}", compiled.display());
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
