use std::env;
use std::path::{Path, PathBuf};
use std::process::Command;

fn main() {
    println!("cargo:rerun-if-changed=assets/icon.ico");
    println!("cargo:rerun-if-changed=build.rs");
    println!("cargo:rerun-if-env-changed=RETRORA_HELPER_DLL");
    println!("cargo:rerun-if-changed=target/release/xinput1_3.dll");
    if let Err(problem) = write_embedded_helper() {
        println!("cargo:warning=launcher built without an embedded helper: {problem}");
    }
    let windows = env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows");
    let msvc = env::var("CARGO_CFG_TARGET_ENV").as_deref() == Ok("msvc");
    if !windows || !msvc {
        return;
    }
    if let Err(problem) = embed_resources() {
        println!("cargo:warning=Retrora.exe is built without its Windows metadata: {problem}");
    }
}

/// Writes `OUT_DIR/embedded_helper.rs`.
/// On Windows builds, `xinput1_3.dll` ships cleanly beside `Retrora.exe` rather than being embedded
/// as raw unsigned PE bytes in `.rdata` (a major AV `TrojanDropper` false-positive trigger).
/// Non-Windows builds (Mac CrossOver / Wine, Linux Proton) still embed it when supplied.
fn write_embedded_helper() -> Result<(), String> {
    let out_dir = PathBuf::from(env::var("OUT_DIR").map_err(|e| e.to_string())?);
    let rs = out_dir.join("embedded_helper.rs");
    if env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows") {
        std::fs::write(&rs, "pub static EMBEDDED_HELPER: Option<&'static [u8]> = None;\n").map_err(|e| e.to_string())?;
        return Ok(());
    }
    let source = env::var_os("RETRORA_HELPER_DLL")
        .map(PathBuf::from)
        .filter(|p| p.is_file())
        .or_else(|| {
            let p = PathBuf::from("target/release/xinput1_3.dll");
            p.is_file().then_some(p)
        });
    match source {
        Some(src) => {
            let dest = out_dir.join("retrora_helper.dll");
            std::fs::copy(&src, &dest).map_err(|e| format!("copy {}: {e}", src.display()))?;
            let path = dest.display().to_string().replace('\\', "\\\\");
            std::fs::write(
                &rs,
                format!("pub static EMBEDDED_HELPER: Option<&'static [u8]> = Some(include_bytes!(r\"{path}\"));\n"),
            )
            .map_err(|e| e.to_string())?;
            println!("cargo:rerun-if-changed={}", src.display());
            Ok(())
        }
        None => {
            std::fs::write(&rs, "pub static EMBEDDED_HELPER: Option<&'static [u8]> = None;\n").map_err(|e| e.to_string())?;
            Ok(())
        }
    }
}

fn embed_resources() -> Result<(), String> {
    let manifest_dir = PathBuf::from(env::var("CARGO_MANIFEST_DIR").map_err(|e| e.to_string())?);
    let out_dir = PathBuf::from(env::var("OUT_DIR").map_err(|e| e.to_string())?);
    let icon = manifest_dir.join("assets").join("icon.ico");
    if !icon.is_file() {
        return Err(format!("{} is missing", icon.display()));
    }
    let manifest_xml = r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<assembly xmlns="urn:schemas-microsoft-com:asm.v1" manifestVersion="1.0">
  <assemblyIdentity version="1.0.0.0" processorArchitecture="*" name="Navuryx.Retrora.Launcher" type="win32"/>
  <description>Retrora Launcher</description>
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
    let manifest_path = out_dir.join("retrora.manifest");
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
               VALUE \"FileDescription\", \"Retrora Launcher\\0\"\n\
               VALUE \"FileVersion\", \"1.0.0\\0\"\n\
               VALUE \"InternalName\", \"retrora\\0\"\n\
               VALUE \"LegalCopyright\", \"Copyright (C) Navuryx\\0\"\n\
               VALUE \"OriginalFilename\", \"retrora.exe\\0\"\n\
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
    let script = out_dir.join("retrora.rc");
    std::fs::write(&script, rc_script).map_err(|e| e.to_string())?;
    let compiled = out_dir.join("retrora.res");
    let rc = find_rc().ok_or("rc.exe from the Windows SDK was not found")?;
    let status = Command::new(&rc).arg("/nologo").arg("/fo").arg(&compiled).arg(&script).status().map_err(|e| format!("{}: {e}", rc.display()))?;
    if !status.success() {
        return Err(format!("{} failed with {status}", rc.display()));
    }
    println!("cargo:rustc-link-arg-bins=/MANIFEST:NO");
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
