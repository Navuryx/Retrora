#![cfg_attr(not(test), windows_subsystem = "windows")]

mod key_shares {
    include!(concat!(env!("OUT_DIR"), "/key_shares.rs"));
}

fn with_ticket_key(f: &mut dyn FnMut(&[u8]) -> String) -> String {
    key_shares::with_ticket_key(|key| f(key))
}

fn main() {
    #[cfg(windows)]
    windows_main();
    #[cfg(not(windows))]
    {
        eprintln!("Retrora Anti-Cheat is a Windows service.");
        std::process::exit(1);
    }
}

#[cfg(windows)]
fn windows_main() {
    // Harden process DACL and launch the continuous anti-tamper watchdog before serving IPC.
    retrora_rac::integrity::harden_process_dacl();
    retrora_rac::integrity::start_watchdog();

    let args: Vec<String> = std::env::args().collect();
    if args.iter().any(|arg| arg == "--console") {
        retrora_rac::pipe::serve_forever_with(with_ticket_key);
        return;
    }
    if let Err(error) = service::run() {
        eprintln!("{error}");
        std::process::exit(1);
    }
}

#[cfg(windows)]
mod service {
    use std::sync::atomic::{AtomicIsize, Ordering};
    use windows::core::PCWSTR;
    use windows::Win32::Foundation::{ERROR_CALL_NOT_IMPLEMENTED, NO_ERROR};
    use windows::Win32::System::Services::{
        RegisterServiceCtrlHandlerW, SetServiceStatus, StartServiceCtrlDispatcherW,
        SERVICE_ACCEPT_STOP, SERVICE_CONTROL_STOP, SERVICE_RUNNING, SERVICE_START_PENDING,
        SERVICE_STATUS, SERVICE_STATUS_CURRENT_STATE, SERVICE_STATUS_HANDLE, SERVICE_STOPPED,
        SERVICE_STOP_PENDING, SERVICE_TABLE_ENTRYW, SERVICE_WIN32_OWN_PROCESS,
    };

    static STATUS: AtomicIsize = AtomicIsize::new(0);

    fn wide(text: &str) -> Vec<u16> {
        text.encode_utf16().chain(std::iter::once(0)).collect()
    }

    pub fn run() -> Result<(), String> {
        let mut name = wide(retrora_rac::SERVICE_NAME);
        let table = [
            SERVICE_TABLE_ENTRYW {
                lpServiceName: windows::core::PWSTR(name.as_mut_ptr()),
                lpServiceProc: Some(service_main),
            },
            SERVICE_TABLE_ENTRYW::default(),
        ];
        unsafe { StartServiceCtrlDispatcherW(table.as_ptr()) }
            .map_err(|e| format!("Retrora Anti-Cheat must be started by Windows Service Control Manager or with --console ({e})"))
    }

    unsafe extern "system" fn service_main(_argc: u32, _argv: *mut windows::core::PWSTR) {
        let name = wide(retrora_rac::SERVICE_NAME);
        let handle = unsafe { RegisterServiceCtrlHandlerW(PCWSTR(name.as_ptr()), Some(handler)) };
        let Ok(handle) = handle else { return };
        STATUS.store(handle.0 as isize, Ordering::SeqCst);
        set_state(handle, SERVICE_START_PENDING, 0);
        set_state(handle, SERVICE_RUNNING, SERVICE_ACCEPT_STOP);
        retrora_rac::pipe::serve_forever_with(super::with_ticket_key);
        set_state(handle, SERVICE_STOPPED, 0);
    }

    unsafe extern "system" fn handler(control: u32) {
        let handle = SERVICE_STATUS_HANDLE(STATUS.load(Ordering::SeqCst) as *mut core::ffi::c_void);
        if control == SERVICE_CONTROL_STOP {
            set_state(handle, SERVICE_STOP_PENDING, 0);
            set_state(handle, SERVICE_STOPPED, 0);
            std::process::exit(0);
        } else {
            let _ = ERROR_CALL_NOT_IMPLEMENTED;
            let _ = NO_ERROR;
        }
    }

    fn set_state(handle: SERVICE_STATUS_HANDLE, state: SERVICE_STATUS_CURRENT_STATE, accepted: u32) {
        let status = SERVICE_STATUS {
            dwServiceType: SERVICE_WIN32_OWN_PROCESS,
            dwCurrentState: state,
            dwControlsAccepted: accepted,
            dwWin32ExitCode: 0,
            dwServiceSpecificExitCode: 0,
            dwCheckPoint: 0,
            dwWaitHint: 3000,
        };
        unsafe {
            let _ = SetServiceStatus(handle, &status);
        }
    }
}
