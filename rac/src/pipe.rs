use std::sync::atomic::{AtomicBool, Ordering};
use crate::{heartbeat_ok, issue_ticket, now_secs, valid_nonce, Ticket, LEGACY_PIPE_NAME, PIPE_NAME, VERSION};

static SHUTDOWN_REQUESTED: AtomicBool = AtomicBool::new(false);
use windows::core::PCWSTR;
use windows::Win32::Foundation::{CloseHandle, LocalFree, HLOCAL, INVALID_HANDLE_VALUE};
use windows::Win32::Storage::FileSystem::{
    CreateFileW, ReadFile, WriteFile, FILE_ATTRIBUTE_NORMAL, FILE_GENERIC_READ, FILE_GENERIC_WRITE,
    FILE_SHARE_READ, FILE_SHARE_WRITE, OPEN_EXISTING, PIPE_ACCESS_DUPLEX,
};
use windows::Win32::System::Pipes::{
    ConnectNamedPipe, CreateNamedPipeW, DisconnectNamedPipe, WaitNamedPipeW, NAMED_PIPE_MODE,
    PIPE_READMODE_BYTE, PIPE_TYPE_BYTE, PIPE_UNLIMITED_INSTANCES, PIPE_WAIT,
};

fn wide(text: &str) -> Vec<u16> {
    text.encode_utf16().chain(std::iter::once(0)).collect()
}

pub fn request(command: &str) -> Result<String, String> {
    request_on(PIPE_NAME, command).or_else(|_| request_on(LEGACY_PIPE_NAME, command))
}

fn request_on(pipe: &str, command: &str) -> Result<String, String> {
    let name = wide(pipe);
    unsafe {
        let _ = WaitNamedPipeW(PCWSTR(name.as_ptr()), 1500);
        let handle = CreateFileW(
            PCWSTR(name.as_ptr()),
            FILE_GENERIC_READ.0 | FILE_GENERIC_WRITE.0,
            FILE_SHARE_READ | FILE_SHARE_WRITE,
            None,
            OPEN_EXISTING,
            FILE_ATTRIBUTE_NORMAL,
            None,
        )
        .map_err(|e| format!("Retrora Anti-Cheat is not answering ({e})"))?;
        let mut payload = command.as_bytes().to_vec();
        if !payload.ends_with(b"\n") {
            payload.push(b'\n');
        }
        let mut written = 0u32;
        WriteFile(handle, Some(&payload), Some(&mut written), None)
            .map_err(|e| format!("Could not talk to Retrora Anti-Cheat ({e})"))?;
        let mut buf = [0u8; 8192];
        let mut read = 0u32;
        ReadFile(handle, Some(&mut buf), Some(&mut read), None)
            .map_err(|e| format!("Retrora Anti-Cheat did not reply ({e})"))?;
        let _ = CloseHandle(handle);
        let line = String::from_utf8_lossy(&buf[..read as usize])
            .trim()
            .to_string();
        if line.is_empty() {
            Err("Retrora Anti-Cheat sent an empty reply.".into())
        } else {
            Ok(line)
        }
    }
}

pub fn heartbeat() -> bool {
    request("HEARTBEAT").ok().is_some_and(|line| heartbeat_ok(&line))
}

pub fn request_shutdown() -> bool {
    request("SHUTDOWN").ok().is_some_and(|line| line.starts_with("OK"))
}

pub fn request_integrity(game_pid: Option<u32>) -> Result<crate::integrity::IntegrityReport, String> {
    let command = match game_pid {
        Some(pid) => format!("INTEGRITY_JSON {pid}"),
        None => "INTEGRITY_JSON".to_string(),
    };
    let line = request(&command)?;
    if let Some(report) = crate::integrity::IntegrityReport::from_json(&line) {
        return Ok(report);
    }
    // Backwards compatibility with older RAC services that only answer `INTEGRITY`.
    let legacy = request("INTEGRITY")?;
    let debugger = legacy.contains("debugger=true");
    Ok(crate::integrity::IntegrityReport {
        version: VERSION.to_string(),
        rac_pid: 0,
        game_pid,
        debugger,
        hw_breakpoint: false,
        rac_sha256: None,
        helper_sha256: None,
        cheat_processes: Vec::new(),
        suspicious_modules: Vec::new(),
        esp_overlays: Vec::new(),
        cheat_drivers: Vec::new(),
        macro_tools: Vec::new(),
        rwx_regions: 0,
    })
}

pub fn request_ticket(challenge: &str) -> Result<Ticket, String> {
    if !valid_nonce(challenge) {
        return Err("Retrora Anti-Cheat was given an invalid challenge.".into());
    }
    let line = request(&format!("TICKET {challenge}"))?;
    let ticket = Ticket::parse(&line).ok_or_else(|| "Retrora Anti-Cheat returned an invalid ticket.".to_string())?;
    if ticket.nonce != challenge {
        return Err("Retrora Anti-Cheat answered a different online challenge.".into());
    }
    Ok(ticket)
}

pub fn serve_forever(key: &'static [u8]) {
    std::thread::spawn(move || serve_named(LEGACY_PIPE_NAME, key));
    serve_named(PIPE_NAME, key);
}

fn serve_named(pipe: &'static str, key: &'static [u8]) {
    while !SHUTDOWN_REQUESTED.load(Ordering::SeqCst) {
        if let Err(error) = serve_one(pipe, key) {
            eprintln!("RAC pipe: {error}");
            std::thread::sleep(std::time::Duration::from_millis(200));
        }
    }
}

fn descriptor_from_sddl(sddl: &str) -> Option<*mut core::ffi::c_void> {
    use windows::Win32::Security::Authorization::{
        ConvertStringSecurityDescriptorToSecurityDescriptorW, SDDL_REVISION_1,
    };
    use windows::Win32::Security::PSECURITY_DESCRIPTOR;
    let mut descriptor = PSECURITY_DESCRIPTOR::default();
    let text = wide(sddl);
    unsafe {
        ConvertStringSecurityDescriptorToSecurityDescriptorW(
            PCWSTR(text.as_ptr()),
            SDDL_REVISION_1,
            &mut descriptor,
            None,
        )
        .ok()?;
    }
    Some(descriptor.0)
}

fn pipe_security(sddl: &str) -> (windows::Win32::Security::SECURITY_ATTRIBUTES, Option<*mut core::ffi::c_void>) {
    use windows::Win32::Security::SECURITY_ATTRIBUTES;
    let descriptor = descriptor_from_sddl(sddl);
    (
        SECURITY_ATTRIBUTES {
            nLength: std::mem::size_of::<SECURITY_ATTRIBUTES>() as u32,
            lpSecurityDescriptor: descriptor.unwrap_or(std::ptr::null_mut()),
            bInheritHandle: false.into(),
        },
        descriptor,
    )
}

fn create_pipe(name: &[u16]) -> windows::Win32::Foundation::HANDLE {
    // Only SYSTEM and Administrators get full control; clients get read/write only so an
    // unprivileged process cannot hijack or alter the RAC named pipe descriptor.
    for sddl in [
        "D:(A;;GRGW;;;AU)(A;;GA;;;SY)(A;;GA;;;BA)S:(ML;;NW;;;LW)",
        "D:(A;;GRGW;;;WD)(A;;GA;;;SY)(A;;GA;;;BA)",
    ] {
        let (security, descriptor) = pipe_security(sddl);
        let handle = unsafe {
            CreateNamedPipeW(
                PCWSTR(name.as_ptr()),
                PIPE_ACCESS_DUPLEX,
                NAMED_PIPE_MODE(PIPE_TYPE_BYTE.0 | PIPE_READMODE_BYTE.0 | PIPE_WAIT.0),
                PIPE_UNLIMITED_INSTANCES,
                8192,
                512,
                0,
                Some(std::ptr::from_ref(&security)),
            )
        };
        free_descriptor(descriptor);
        if handle != INVALID_HANDLE_VALUE {
            return handle;
        }
    }
    INVALID_HANDLE_VALUE
}

fn free_descriptor(descriptor: Option<*mut core::ffi::c_void>) {
    if let Some(descriptor) = descriptor {
        unsafe {
            let _ = LocalFree(Some(HLOCAL(descriptor)));
        }
    }
}

fn debugger_attached() -> bool {
    #[cfg(windows)]
    unsafe {
        windows::Win32::System::Diagnostics::Debug::IsDebuggerPresent().as_bool()
    }
    #[cfg(not(windows))]
    {
        false
    }
}

fn reply_for(command: &str, key: &[u8]) -> String {
    match command {
        "HEARTBEAT" => format!("OK {VERSION} {}\n", std::process::id()),
        "INTEGRITY" => format!(
            "OK {VERSION} pid={} debugger={}\n",
            std::process::id(),
            debugger_attached()
        ),
        "INTEGRITY_JSON" => format!("{}\n", crate::integrity::collect(None).to_json()),
        "SHUTDOWN" => "OK stopping\n".to_string(),
        _ => {
            if let Some(pid_str) = command.strip_prefix("INTEGRITY_JSON ") {
                if let Ok(pid) = pid_str.trim().parse::<u32>() {
                    return format!("{}\n", crate::integrity::collect(Some(pid)).to_json());
                }
                return "ERR invalid pid\n".to_string();
            }
            match command.strip_prefix("TICKET ") {
                Some(challenge) if valid_nonce(challenge) => {
                    format!("{}\n", issue_ticket(key, std::process::id(), now_secs(), challenge).encode())
                }
                _ => "ERR unknown\n".to_string(),
            }
        }
    }
}

fn serve_one(pipe: &str, key: &[u8]) -> Result<(), String> {
    let name = wide(pipe);
    let handle = create_pipe(&name);
    if handle == INVALID_HANDLE_VALUE {
        return Err("could not create the Retrora Anti-Cheat pipe".into());
    }
    let connected = unsafe { ConnectNamedPipe(handle, None) };
    if connected.is_err() {
        let code = connected.unwrap_err().code().0 as u32;
        if code != 535 {
            unsafe {
                let _ = CloseHandle(handle);
            }
            return Err("client did not connect".into());
        }
    }
    let mut buf = [0u8; 256];
    let mut read = 0u32;
    let _ = unsafe { ReadFile(handle, Some(&mut buf), Some(&mut read), None) };
    let command = String::from_utf8_lossy(&buf[..read as usize]);
    let trimmed = command.trim();
    let reply = reply_for(trimmed, key);
    let mut written = 0u32;
    let _ = unsafe { WriteFile(handle, Some(reply.as_bytes()), Some(&mut written), None) };
    unsafe {
        let _ = windows::Win32::Storage::FileSystem::FlushFileBuffers(handle);
        let _ = DisconnectNamedPipe(handle);
        let _ = CloseHandle(handle);
    }
    if trimmed == "SHUTDOWN" {
        SHUTDOWN_REQUESTED.store(true, Ordering::SeqCst);
        // Unblock the sibling pipe listener so serve_forever exits promptly no matter which pipe received SHUTDOWN.
        let sibling = if pipe == PIPE_NAME { LEGACY_PIPE_NAME } else { PIPE_NAME };
        let _ = request_on(sibling, "HEARTBEAT");
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use crate::{verify_ticket, Ticket, VERSION};

    const KEY: &[u8] = b"rac-pipe-test-key-0123456789abcdef";

    #[test]
    fn tickets_are_only_issued_for_a_challenge() {
        assert_eq!(super::reply_for("HEARTBEAT", KEY), format!("OK {VERSION} {}\n", std::process::id()));
        assert_eq!(super::reply_for("TICKET", KEY), "ERR unknown\n");
        assert_eq!(super::reply_for("TICKET not-hex!", KEY), "ERR unknown\n");
        let reply = super::reply_for("TICKET cafe0042", KEY);
        let ticket = Ticket::parse(reply.trim()).expect("ticket");
        assert_eq!(ticket.nonce, "cafe0042");
        assert_eq!(verify_ticket(KEY, &ticket, crate::now_secs()), Ok(()));
        assert!(verify_ticket(b"some-other-key-that-is-long-enough", &ticket, crate::now_secs()).is_err());
    }

    #[test]
    fn world_and_low_integrity_pipe_descriptors_convert() {
        let auth = super::descriptor_from_sddl("D:(A;;GRGW;;;AU)(A;;GA;;;SY)(A;;GA;;;BA)S:(ML;;NW;;;LW)");
        assert!(auth.is_some());
        super::free_descriptor(auth);
        let world = super::descriptor_from_sddl("D:(A;;GRGW;;;WD)(A;;GA;;;SY)(A;;GA;;;BA)");
        assert!(world.is_some());
        super::free_descriptor(world);
        assert!(super::reply_for("INTEGRITY", KEY).starts_with(&format!("OK {VERSION} pid=")));
        let json = super::reply_for("INTEGRITY_JSON", KEY);
        assert!(crate::integrity::IntegrityReport::from_json(&json).is_some());
        assert_eq!(super::reply_for("INTEGRITY_JSON nope", KEY), "ERR invalid pid\n");
    }
}
