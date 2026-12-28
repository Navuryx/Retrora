use std::env;
use std::path::{Path, PathBuf};
use std::process::Command;

/// Embeds the Retrora icon into `retrora-server.exe`.
///
/// **Why this file exists (2026-10-11).** The launcher had one of these and the server did not, so
/// `retrora.exe` showed the R logo and `retrora-server.exe` showed the default Windows icon - the
/// one thing about the two binaries that a player can see at a glance and that only one of them
/// got right. Verified by extracting the associated icon from each and comparing the pixels:
/// `retrora.exe` matched `RetroraSetup.exe`, and `retrora-server.exe` matched neither.
///
/// **A failure here is a warning, not an error.** Without the Windows SDK's `rc.exe` there is no
/// icon, and refusing to build the server over a missing icon would be a worse outcome than an
/// undecorated binary.
fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    println!("cargo:rerun-if-changed=../assets/icon.ico");
    let windows = env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows");
    let msvc = env::var("CARGO_CFG_TARGET_ENV").as_deref() == Ok("msvc");
    if !windows || !msvc {
        return;
    }
    if let Err(problem) = embed_icon() {
        println!("cargo:warning=retrora-server.exe is built without its icon: {problem}");
    }
}

fn embed_icon() -> Result<(), String> {
    let manifest_dir = PathBuf::from(env::var("CARGO_MANIFEST_DIR").map_err(|e| e.to_string())?);
    let out_dir = PathBuf::from(env::var("OUT_DIR").map_err(|e| e.to_string())?);
    let icon = manifest_dir.join("..").join("assets").join("icon.ico");
    if !icon.is_file() {
        return Err(format!("{} is missing", icon.display()));
    }
    let manifest_xml = r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<assembly xmlns="urn:schemas-microsoft-com:asm.v1" manifestVersion="1.0">
  <assemblyIdentity version="1.0.0.0" processorArchitecture="*" name="Navuryx.Retrora.Server" type="win32"/>
  <description>Retrora Local Services</description>
  <trustInfo xmlns="urn:schemas-microsoft-com:asm.v3">
    <security>
      <requestedPrivileges>
        <requestedExecutionLevel level="asInvoker" uiAccess="false"/>
      </requestedPrivileges>
    </security>
  </trustInfo>
  <compatibility xmlns="urn:schemas-microsoft-com:compatibility.v1">
    <application>
      <supportedOS Id="{8e0f7a12-bfb3-4fe8-b9a5-48fd50a15a9a}"/>
    </application>
  </compatibility>
</assembly>
"#;
    let manifest_path = out_dir.join("retrora-server.manifest");
    std::fs::write(&manifest_path, manifest_xml).map_err(|e| e.to_string())?;
    let script = out_dir.join("retrora-server.rc");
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
               VALUE \"FileDescription\", \"Retrora Local Services\\0\"\n\
               VALUE \"FileVersion\", \"1.0.0\\0\"\n\
               VALUE \"InternalName\", \"retrora-server\\0\"\n\
               VALUE \"LegalCopyright\", \"Copyright (C) Navuryx\\0\"\n\
               VALUE \"OriginalFilename\", \"retrora-server.exe\\0\"\n\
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
    std::fs::write(&script, rc_script).map_err(|e| e.to_string())?;
    let compiled = out_dir.join("retrora-server.res");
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
    println!("cargo:rustc-link-arg-bins=/MANIFEST:NO");
    println!("cargo:rustc-link-arg-bins={}", compiled.display());
    Ok(())
}

/// The newest `rc.exe` under the Windows Kits, the same search the launcher's build script does.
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