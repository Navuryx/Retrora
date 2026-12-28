// The two XInput functions every client imports are imported BY ORDINAL (2 and 3), so the DLL must
// export them with those ordinals; a .def file is the way to pin them.
fn main() {
    let dir = std::env::var("CARGO_MANIFEST_DIR").unwrap();
    println!("cargo:rustc-cdylib-link-arg=/DEF:{dir}/xinput1_3.def");
    println!("cargo:rerun-if-changed=xinput1_3.def");
    let source = std::path::Path::new(&dir).join("../webport/src/bot-policy-v1.json");
    println!("cargo:rerun-if-changed={}", source.display());
    let model: serde_json::Value = serde_json::from_slice(&std::fs::read(source).unwrap()).unwrap();
    assert_eq!((model["inputs"].as_u64(), model["hidden"].as_u64(), model["outputs"].as_u64()), (Some(7), Some(24), Some(5)));
    let mut generated = String::new();
    for (name, length) in [("w1", 168), ("b1", 24), ("w2", 120), ("b2", 5)] {
        write_array(&model[name], name, length, &mut generated);
    }
    let actions = model["actions"].as_array().unwrap();
    assert_eq!(actions.len(), 5);
    let values: Vec<_> = actions.iter().flat_map(|pair| pair.as_array().unwrap().iter().cloned()).collect();
    write_array(&serde_json::Value::Array(values), "actions", 10, &mut generated);
    let out = std::path::Path::new(&std::env::var("OUT_DIR").unwrap()).join("bot_policy_weights.rs");
    std::fs::write(out, generated).unwrap();
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows")
        && std::env::var("CARGO_CFG_TARGET_ENV").as_deref() == Ok("msvc")
    {
        if let Err(problem) = embed_dll_version_info() {
            println!("cargo:warning=retrora-helper.dll is built without VERSIONINFO: {problem}");
        }
    }
}

fn embed_dll_version_info() -> Result<(), String> {
    let out_dir = std::path::PathBuf::from(std::env::var("OUT_DIR").map_err(|e| e.to_string())?);
    let rc_script = "1 VERSIONINFO\n\
        FILEVERSION 1,0,0,0\n\
        PRODUCTVERSION 1,0,0,0\n\
        FILEFLAGSMASK 0x3fL\n\
        FILEFLAGS 0x0L\n\
        FILEOS 0x40004L\n\
        FILETYPE 0x2L\n\
        FILESUBTYPE 0x0L\n\
        BEGIN\n\
          BLOCK \"StringFileInfo\"\n\
          BEGIN\n\
            BLOCK \"040904B0\"\n\
            BEGIN\n\
              VALUE \"CompanyName\", \"Navuryx\\0\"\n\
              VALUE \"FileDescription\", \"Retrora Game Helper\\0\"\n\
              VALUE \"FileVersion\", \"1.0.0\\0\"\n\
              VALUE \"InternalName\", \"retrora-helper\\0\"\n\
              VALUE \"LegalCopyright\", \"Copyright (C) Navuryx\\0\"\n\
              VALUE \"OriginalFilename\", \"retrora-helper.dll\\0\"\n\
              VALUE \"ProductName\", \"Retrora\\0\"\n\
              VALUE \"ProductVersion\", \"1.0.0\\0\"\n\
            END\n\
          END\n\
          BLOCK \"VarFileInfo\"\n\
          BEGIN\n\
            VALUE \"Translation\", 0x0409, 1200\n\
          END\n\
        END\n";
    let script = out_dir.join("retrora-helper.rc");
    std::fs::write(&script, rc_script).map_err(|e| e.to_string())?;
    let compiled = out_dir.join("retrora-helper.res");
    let rc = find_rc().ok_or("rc.exe from the Windows SDK was not found")?;
    let status = std::process::Command::new(&rc)
        .arg("/nologo")
        .arg("/fo")
        .arg(&compiled)
        .arg(&script)
        .status()
        .map_err(|e| format!("{}: {e}", rc.display()))?;
    if !status.success() {
        return Err(format!("{} failed with {status}", rc.display()));
    }
    println!("cargo:rustc-cdylib-link-arg={}", compiled.display());
    Ok(())
}

fn find_rc() -> Option<std::path::PathBuf> {
    if let Some(path) = std::env::var_os("RC").map(std::path::PathBuf::from).filter(|p| p.is_file()) {
        return Some(path);
    }
    let host = if cfg!(target_arch = "aarch64") { "arm64" } else { "x64" };
    let roots = [std::env::var_os("ProgramFiles(x86)"), std::env::var_os("ProgramFiles")];
    let mut found: Vec<std::path::PathBuf> = roots
        .into_iter()
        .flatten()
        .map(|root| std::path::Path::new(&root).join("Windows Kits").join("10").join("bin"))
        .filter_map(|bin| std::fs::read_dir(bin).ok())
        .flat_map(|entries| entries.flatten().map(|e| e.path().join(host).join("rc.exe")))
        .filter(|p| p.is_file())
        .collect();
    found.sort();
    found.pop()
}

fn write_array(value: &serde_json::Value, name: &str, length: usize, output: &mut String) {
    let values = value.as_array().unwrap();
    assert_eq!(values.len(), length);
    output.push_str(&format!("const {}: [f32; {}] = [", name.to_ascii_uppercase(), length));
    for number in values {
        let number = number.as_f64().filter(|number| number.is_finite()).unwrap();
        output.push_str(&format!("{number:.9e}f32,"));
    }
    output.push_str("];\n");
}
