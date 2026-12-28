use std::env;
use std::fmt::Write as _;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    println!("cargo:rerun-if-changed=../assets/logo.png");
    println!("cargo:rerun-if-changed=../assets/icon.ico");
    println!("cargo:rerun-if-env-changed=RETRORA_PAYLOAD_DIR");
    println!("cargo:rerun-if-env-changed=RETRORA_PAYLOAD_VERSION");
    println!("cargo:rerun-if-env-changed=RETRORA_SETUP_KIND");

    let manifest_dir = PathBuf::from(env::var("CARGO_MANIFEST_DIR").expect("CARGO_MANIFEST_DIR"));
    let out_dir = PathBuf::from(env::var("OUT_DIR").expect("OUT_DIR"));
    let assets = manifest_dir.join("..").join("assets");

    let mut generated = String::new();
    write_payload(&mut generated);
    write_logo(&mut generated, &assets.join("logo.png"), &out_dir);
    fs::write(out_dir.join("generated.rs"), generated).expect("write generated.rs");

    let windows = env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows");
    let msvc = env::var("CARGO_CFG_TARGET_ENV").as_deref() == Ok("msvc");
    if windows && msvc {
        if let Err(problem) = embed_resources(&assets.join("icon.ico"), &out_dir) {
            println!("cargo:warning=RetroraSetup.exe is built without its icon and manifest: {problem}");
        }
    }
}

fn payload_version() -> String {
    env::var("RETRORA_PAYLOAD_VERSION")
        .ok()
        .filter(|v| !v.trim().is_empty())
        .unwrap_or_else(|| env::var("CARGO_PKG_VERSION").unwrap_or_else(|_| "0.0.0".into()))
}

fn write_payload(generated: &mut String) {
    let mut files: Vec<PathBuf> = Vec::new();
    if let Some(dir) = env::var_os("RETRORA_PAYLOAD_DIR").map(PathBuf::from) {
        let entries = fs::read_dir(&dir).unwrap_or_else(|e| panic!("RETRORA_PAYLOAD_DIR {}: {e}", dir.display()));
        files = entries.flatten().map(|e| e.path()).filter(|p| p.is_file()).collect();
        files.sort();
        if files.is_empty() {
            panic!("RETRORA_PAYLOAD_DIR {} holds no files", dir.display());
        }
    }
    writeln!(generated, "pub const PAYLOAD_VERSION: &str = {:?};", payload_version()).unwrap();
    writeln!(generated, "pub static PAYLOAD: &[(&str, &[u8])] = &[").unwrap();
    for file in &files {
        println!("cargo:rerun-if-changed={}", file.display());
        let name = file.file_name().and_then(|n| n.to_str()).expect("payload file names are UTF-8");
        let absolute = fs::canonicalize(file).unwrap_or_else(|_| file.clone());
        let literal = absolute.display().to_string().trim_start_matches(r"\\?\").to_string();
        writeln!(generated, "    ({name:?}, include_bytes!({literal:?})),").unwrap();
    }
    writeln!(generated, "];").unwrap();
}

fn write_logo(generated: &mut String, png_path: &Path, out_dir: &Path) {
    let file = fs::File::open(png_path).unwrap_or_else(|e| panic!("{}: {e}", png_path.display()));
    let mut decoder = png::Decoder::new(std::io::BufReader::new(file));
    decoder.set_transformations(png::Transformations::normalize_to_color8() | png::Transformations::ALPHA);
    let mut reader = decoder.read_info().expect("logo.png header");
    let mut buffer = vec![0; reader.output_buffer_size().expect("logo.png size")];
    let frame = reader.next_frame(&mut buffer).expect("logo.png pixels");
    let pixels = &buffer[..frame.buffer_size()];
    let rgba: Vec<u8> = match frame.color_type {
        png::ColorType::Rgba => pixels.to_vec(),
        png::ColorType::GrayscaleAlpha => pixels.chunks_exact(2).flat_map(|p| [p[0], p[0], p[0], p[1]]).collect(),
        other => panic!("logo.png decoded to {other:?}, expected RGBA"),
    };
    fs::write(out_dir.join("logo.rgba"), rgba).expect("write logo.rgba");
    writeln!(generated, "pub const LOGO_SIZE: [usize; 2] = [{}, {}];", frame.width, frame.height).unwrap();
    writeln!(generated, "pub static LOGO_RGBA: &[u8] = include_bytes!(concat!(env!(\"OUT_DIR\"), \"/logo.rgba\"));").unwrap();
}

const MANIFEST: &str = r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<assembly xmlns="urn:schemas-microsoft-com:asm.v1" manifestVersion="1.0">
  <assemblyIdentity type="win32" name="Navuryx.Retrora.Setup" version="1.0.0.0"/>
  <description>Retrora Setup</description>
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
  <dependency>
    <dependentAssembly>
      <assemblyIdentity type="win32" name="Microsoft.Windows.Common-Controls" version="6.0.0.0" processorArchitecture="*" publicKeyToken="6595b64144ccf1df" language="*"/>
    </dependentAssembly>
  </dependency>
</assembly>
"#;

fn rc_path(path: &Path) -> String {
    path.display().to_string().replace('\\', "\\\\")
}

fn embed_resources(icon: &Path, out_dir: &Path) -> Result<(), String> {
    if !icon.is_file() {
        return Err(format!("{} is missing", icon.display()));
    }
    let manifest = out_dir.join("setup.manifest");
    let version = payload_version();
    let mut numbers: Vec<u16> = version.split('.').map(|p| p.parse().unwrap_or(0)).collect();
    numbers.resize(4, 0);
    let dotted = numbers.iter().map(|n| n.to_string()).collect::<Vec<_>>().join(".");
    let manifest_xml = MANIFEST.replacen(
        "name=\"Navuryx.Retrora.Setup\" version=\"1.0.0.0\"",
        &format!("name=\"Navuryx.Retrora.Setup\" version=\"{dotted}\""),
        1,
    );
    fs::write(&manifest, manifest_xml).map_err(|e| e.to_string())?;
    let comma = numbers.iter().map(|n| n.to_string()).collect::<Vec<_>>().join(",");
    let script = format!(
        "1 ICON \"{icon}\"\n\
         1 24 \"{manifest}\"\n\
         1 VERSIONINFO\n\
         FILEVERSION {comma}\n\
         PRODUCTVERSION {comma}\n\
         FILEOS 0x40004\n\
         FILETYPE 0x1\n\
         BEGIN\n\
         BLOCK \"StringFileInfo\"\n\
         BEGIN\n\
         BLOCK \"040904B0\"\n\
         BEGIN\n\
         VALUE \"CompanyName\", \"Navuryx\"\n\
         VALUE \"FileDescription\", \"Retrora Setup\"\n\
         VALUE \"FileVersion\", \"{version}\"\n\
         VALUE \"InternalName\", \"RetroraSetup\"\n\
         VALUE \"LegalCopyright\", \"Copyright (c) 2026 Navuryx\"\n\
         VALUE \"ProductName\", \"Retrora\"\n\
         VALUE \"ProductVersion\", \"{version}\"\n\
         VALUE \"OriginalFilename\", \"RetroraSetup.exe\"\n\
         END\n\
         END\n\
         BLOCK \"VarFileInfo\"\n\
         BEGIN\n\
         VALUE \"Translation\", 0x409, 1200\n\
         END\n\
         END\n",
        icon = rc_path(icon),
        manifest = rc_path(&manifest),
    );
    let script_path = out_dir.join("setup.rc");
    fs::write(&script_path, script).map_err(|e| e.to_string())?;
    let compiled = out_dir.join("setup.res");
    let rc = find_rc().ok_or("rc.exe from the Windows SDK was not found")?;
    let status = Command::new(&rc)
        .arg("/nologo")
        .arg("/fo")
        .arg(&compiled)
        .arg(&script_path)
        .status()
        .map_err(|e| format!("{}: {e}", rc.display()))?;
    if !status.success() {
        return Err(format!("{} failed with {status}", rc.display()));
    }
    println!("cargo:rustc-link-arg-bins={}", compiled.display());
    println!("cargo:rustc-link-arg-bins=/MANIFEST:NO");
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
        .filter_map(|bin| fs::read_dir(bin).ok())
        .flat_map(|entries| entries.flatten().map(|e| e.path().join(host).join("rc.exe")))
        .filter(|p| p.is_file())
        .collect();
    found.sort();
    found.pop()
}
