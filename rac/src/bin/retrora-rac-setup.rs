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
fn wide(text: &str) -> Vec<u16> {
    text.encode_utf16().chain(std::iter::once(0)).collect()
}

#[cfg(windows)]
fn run(action: &str) -> Result<(), String> {
    match action {
        "install" | "repair" => {
            // Elevation is enforced cleanly by the embedded `requireAdministrator` manifest.
            let _ = stop_service(retrora_rac::LEGACY_SERVICE_NAME);
            let _ = delete_service(retrora_rac::LEGACY_SERVICE_NAME);
            let _ = stop_service(retrora_rac::SERVICE_NAME);
            install_service()?;
            start_service(retrora_rac::SERVICE_NAME)
        }
        "start" => start_service(retrora_rac::SERVICE_NAME),
        "stop" => stop_service(retrora_rac::SERVICE_NAME),
        "uninstall" => {
            let _ = stop_service(retrora_rac::LEGACY_SERVICE_NAME);
            let _ = delete_service(retrora_rac::LEGACY_SERVICE_NAME);
            let _ = stop_service(retrora_rac::SERVICE_NAME);
            delete_service(retrora_rac::SERVICE_NAME)
        }
        other => Err(format!("Unknown Retrora Anti-Cheat setup action {other}. Use install, repair, start, stop, or uninstall.")),
    }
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
    use windows::core::PCWSTR;
    use windows::Win32::System::Services::{
        ChangeServiceConfigW, CloseServiceHandle, CreateServiceW, OpenSCManagerW, OpenServiceW,
        SC_MANAGER_CREATE_SERVICE, SERVICE_AUTO_START, SERVICE_CHANGE_CONFIG,
        SERVICE_ERROR_NORMAL, SERVICE_WIN32_OWN_PROCESS,
    };

    let exe = service_exe()?;
    let bin_path = wide(&format!("\"{}\"", exe.display()));
    let svc_name = wide(retrora_rac::SERVICE_NAME);
    let display_name = wide(retrora_rac::DISPLAY_NAME);

    unsafe {
        let scm = OpenSCManagerW(PCWSTR::null(), PCWSTR::null(), SC_MANAGER_CREATE_SERVICE)
            .map_err(|e| format!("Could not open Windows Service Control Manager (run as administrator): {e}"))?;
        let created = CreateServiceW(
            scm,
            PCWSTR(svc_name.as_ptr()),
            PCWSTR(display_name.as_ptr()),
            SERVICE_CHANGE_CONFIG,
            SERVICE_WIN32_OWN_PROCESS,
            SERVICE_AUTO_START,
            SERVICE_ERROR_NORMAL,
            PCWSTR(bin_path.as_ptr()),
            PCWSTR::null(),
            None,
            PCWSTR::null(),
            PCWSTR::null(),
            PCWSTR::null(),
        );
        match created {
            Ok(svc) => {
                let _ = CloseServiceHandle(svc);
                let _ = CloseServiceHandle(scm);
                Ok(())
            }
            Err(_) => {
                let svc = OpenServiceW(scm, PCWSTR(svc_name.as_ptr()), SERVICE_CHANGE_CONFIG)
                    .map_err(|e| {
                        let _ = CloseServiceHandle(scm);
                        format!("Could not update the Retrora Anti-Cheat service: {e}")
                    })?;
                let res = ChangeServiceConfigW(
                    svc,
                    SERVICE_WIN32_OWN_PROCESS,
                    SERVICE_AUTO_START,
                    SERVICE_ERROR_NORMAL,
                    PCWSTR(bin_path.as_ptr()),
                    PCWSTR::null(),
                    None,
                    PCWSTR::null(),
                    PCWSTR::null(),
                    PCWSTR::null(),
                    PCWSTR(display_name.as_ptr()),
                );
                let _ = CloseServiceHandle(svc);
                let _ = CloseServiceHandle(scm);
                res.map_err(|e| format!("Could not update the Retrora Anti-Cheat service configuration: {e}"))
            }
        }
    }
}

#[cfg(windows)]
fn start_service(name: &str) -> Result<(), String> {
    use windows::core::PCWSTR;
    use windows::Win32::System::Services::{
        CloseServiceHandle, OpenSCManagerW, OpenServiceW, StartServiceW,
        SC_MANAGER_CONNECT, SERVICE_START,
    };

    let svc_name = wide(name);
    unsafe {
        let scm = OpenSCManagerW(PCWSTR::null(), PCWSTR::null(), SC_MANAGER_CONNECT)
            .map_err(|e| format!("Could not open Windows Service Control Manager: {e}"))?;
        let svc = OpenServiceW(scm, PCWSTR(svc_name.as_ptr()), SERVICE_START)
            .map_err(|e| {
                let _ = CloseServiceHandle(scm);
                format!("Could not open service {name}: {e}")
            })?;
        let res = StartServiceW(svc, None);
        let _ = CloseServiceHandle(svc);
        let _ = CloseServiceHandle(scm);
        match res {
            Ok(()) => Ok(()),
            // ERROR_SERVICE_ALREADY_RUNNING (1056)
            Err(e) if e.code().0 as u32 == 0x8007_0420 => Ok(()),
            Err(e) => Err(format!("Could not start service {name}: {e}")),
        }
    }
}

#[cfg(windows)]
fn stop_service(name: &str) -> Result<(), String> {
    use windows::core::PCWSTR;
    use windows::Win32::System::Services::{
        CloseServiceHandle, ControlService, OpenSCManagerW, OpenServiceW,
        SC_MANAGER_CONNECT, SERVICE_CONTROL_STOP, SERVICE_STATUS, SERVICE_STOP,
    };

    let svc_name = wide(name);
    unsafe {
        let scm = OpenSCManagerW(PCWSTR::null(), PCWSTR::null(), SC_MANAGER_CONNECT)
            .map_err(|e| format!("Could not open Windows Service Control Manager: {e}"))?;
        let svc = match OpenServiceW(scm, PCWSTR(svc_name.as_ptr()), SERVICE_STOP) {
            Ok(s) => s,
            Err(_) => {
                let _ = CloseServiceHandle(scm);
                return Ok(());
            }
        };
        let mut status = SERVICE_STATUS::default();
        let res = ControlService(svc, SERVICE_CONTROL_STOP, &mut status);
        let _ = CloseServiceHandle(svc);
        let _ = CloseServiceHandle(scm);
        match res {
            Ok(()) => Ok(()),
            // ERROR_SERVICE_NOT_ACTIVE (1062)
            Err(e) if e.code().0 as u32 == 0x8007_0426 => Ok(()),
            Err(e) => Err(format!("Could not stop service {name}: {e}")),
        }
    }
}

#[cfg(windows)]
fn delete_service(name: &str) -> Result<(), String> {
    use windows::core::PCWSTR;
    use windows::Win32::Foundation::GENERIC_WRITE;
    use windows::Win32::System::Services::{
        CloseServiceHandle, DeleteService, OpenSCManagerW, OpenServiceW, SC_MANAGER_CONNECT,
    };

    const DELETE_RIGHT: u32 = 0x0001_0000;
    let svc_name = wide(name);
    unsafe {
        let scm = OpenSCManagerW(PCWSTR::null(), PCWSTR::null(), SC_MANAGER_CONNECT)
            .map_err(|e| format!("Could not open Windows Service Control Manager: {e}"))?;
        let svc = match OpenServiceW(scm, PCWSTR(svc_name.as_ptr()), DELETE_RIGHT | GENERIC_WRITE.0) {
            Ok(s) => s,
            Err(_) => {
                let _ = CloseServiceHandle(scm);
                return Ok(());
            }
        };
        let res = DeleteService(svc);
        let _ = CloseServiceHandle(svc);
        let _ = CloseServiceHandle(scm);
        res.map_err(|e| format!("Could not remove service {name}: {e}"))
    }
}
