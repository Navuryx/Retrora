#![cfg_attr(not(test), windows_subsystem = "windows")]

fn main() {
    #[cfg(windows)]
    {
        let action = std::env::args().nth(1).unwrap_or_else(|| "install".into());
        match run(&action) {
            Ok(()) => {}
            Err(error) => {
                eprintln!("{error}");
                std::process::exit(1);
            }
        }
    }
    #[cfg(not(windows))]
    {
        eprintln!("Retrora Anti-Cheat setup is a Windows installer.");
        std::process::exit(1);
    }
}

#[cfg(windows)]
fn run(action: &str) -> Result<(), String> {
    match action {
        "install" | "repair" => {
            ensure_elevated()?;
            let _ = stop_service();
            install_service()?;
            start_service()
        }
        "start" => start_service(),
        "stop" => stop_service(),
        "uninstall" => {
            ensure_elevated()?;
            let _ = stop_service();
            delete_service()
        }
        other => Err(format!("Unknown Retrora Anti-Cheat setup action {other}. Use install, repair, start, stop, or uninstall.")),
    }
}

#[cfg(windows)]
fn ensure_elevated() -> Result<(), String> {
    if is_elevated() {
        return Ok(());
    }
    relaunch_elevated()
}

#[cfg(windows)]
fn is_elevated() -> bool {
    use windows::Win32::Foundation::{CloseHandle, HANDLE};
    use windows::Win32::Security::{GetTokenInformation, TokenElevation, TOKEN_ELEVATION, TOKEN_QUERY};
    use windows::Win32::System::Threading::{GetCurrentProcess, OpenProcessToken};
    unsafe {
        let mut token = HANDLE::default();
        if OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token).is_err() {
            return false;
        }
        let mut elevation = TOKEN_ELEVATION::default();
        let mut returned = 0u32;
        let ok = GetTokenInformation(
            token,
            TokenElevation,
            Some((&mut elevation as *mut TOKEN_ELEVATION).cast()),
            std::mem::size_of::<TOKEN_ELEVATION>() as u32,
            &mut returned,
        )
        .is_ok();
        let _ = CloseHandle(token);
        ok && elevation.TokenIsElevated != 0
    }
}

#[cfg(windows)]
fn relaunch_elevated() -> Result<(), String> {
    use windows::core::PCWSTR;
    use windows::Win32::UI::Shell::ShellExecuteW;
    use windows::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;
    let exe = std::env::current_exe().map_err(|e| format!("Could not find Retrora Anti-Cheat setup: {e}"))?;
    let args: Vec<String> = std::env::args().skip(1).collect();
    let params = if args.is_empty() { "install".to_string() } else { args.join(" ") };
    let exe_w: Vec<u16> = exe.to_string_lossy().encode_utf16().chain(std::iter::once(0)).collect();
    let params_w: Vec<u16> = params.encode_utf16().chain(std::iter::once(0)).collect();
    let verb: Vec<u16> = "runas".encode_utf16().chain(std::iter::once(0)).collect();
    let result = unsafe {
        ShellExecuteW(
            None,
            PCWSTR(verb.as_ptr()),
            PCWSTR(exe_w.as_ptr()),
            PCWSTR(params_w.as_ptr()),
            PCWSTR::null(),
            SW_SHOWNORMAL,
        )
    };
    if result.0 as usize <= 32 {
        return Err("Retrora Anti-Cheat needs administrator permission to install its Windows service.".into());
    }
    std::process::exit(0);
}

#[cfg(windows)]
fn service_exe() -> Result<std::path::PathBuf, String> {
    let setup = std::env::current_exe().map_err(|e| format!("Could not find Retrora Anti-Cheat setup: {e}"))?;
    let dir = setup.parent().ok_or("Retrora Anti-Cheat setup is not in an install folder.")?;
    let exe = dir.join("RetroraAntiCheat.exe");
    if exe.is_file() {
        Ok(exe)
    } else {
        Err(format!("{} is missing.", exe.display()))
    }
}

#[cfg(windows)]
fn install_service() -> Result<(), String> {
    let exe = service_exe()?;
    let bin = format!("\"{}\"", exe.display());
    let _ = sc(&["stop", retrora_rac::LEGACY_SERVICE_NAME]);
    let _ = sc(&["delete", retrora_rac::LEGACY_SERVICE_NAME]);
    let created = sc(&[
        "create",
        retrora_rac::SERVICE_NAME,
        "binPath=",
        &bin,
        "start=",
        "auto",
        "DisplayName=",
        retrora_rac::DISPLAY_NAME,
    ]);
    if created.is_err() {
        sc(&["config", retrora_rac::SERVICE_NAME, "binPath=", &bin, "start=", "auto", "DisplayName=", retrora_rac::DISPLAY_NAME])?;
    }
    Ok(())
}

#[cfg(windows)]
fn start_service() -> Result<(), String> {
    match sc(&["start", retrora_rac::SERVICE_NAME]) {
        Ok(()) => Ok(()),
        Err(error) if error.contains("1056") || error.to_ascii_lowercase().contains("already") => Ok(()),
        Err(error) => Err(error),
    }
}

#[cfg(windows)]
fn stop_service() -> Result<(), String> {
    match sc(&["stop", retrora_rac::SERVICE_NAME]) {
        Ok(()) => Ok(()),
        Err(error) if error.contains("1062") || error.to_ascii_lowercase().contains("not started") => Ok(()),
        Err(error) => Err(error),
    }
}

#[cfg(windows)]
fn delete_service() -> Result<(), String> {
    let _ = sc(&["stop", retrora_rac::LEGACY_SERVICE_NAME]);
    let _ = sc(&["delete", retrora_rac::LEGACY_SERVICE_NAME]);
    match sc(&["delete", retrora_rac::SERVICE_NAME]) {
        Ok(()) => Ok(()),
        Err(error) if error.contains("1060") || error.to_ascii_lowercase().contains("does not exist") => Ok(()),
        Err(error) => Err(error),
    }
}

#[cfg(windows)]
fn sc(args: &[&str]) -> Result<(), String> {
    use std::os::windows::process::CommandExt;
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    let output = std::process::Command::new("sc.exe")
        .args(args)
        .creation_flags(CREATE_NO_WINDOW)
        .output()
        .map_err(|e| format!("Could not run sc.exe: {e}"))?;
    if output.status.success() {
        Ok(())
    } else {
        let text = format!(
            "{}{}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        );
        Err(text.trim().to_string())
    }
}
