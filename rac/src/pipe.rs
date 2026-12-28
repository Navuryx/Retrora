use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use crate::{
    heartbeat_ok, issue_ticket, issue_ticket_v2, now_secs, sha256_hex, valid_nonce, Ticket,
    TicketV2, LEGACY_PIPE_NAME, PIPE_NAME, VERSION,
};

static SHUTDOWN_REQUESTED: AtomicBool = AtomicBool::new(false);
static TICKET_SEQ: AtomicU64 = AtomicU64::new(1);

use windows::core::PCWSTR;
use windows::Win32::Foundation::{CloseHandle, LocalFree, HLOCAL, INVALID_HANDLE_VALUE};
use windows::Win32::Storage::FileSystem::{
    CreateFileW, ReadFile, WriteFile, FILE_ATTRIBUTE_NORMAL, FILE_FLAG_FIRST_PIPE_INSTANCE,
    FILE_GENERIC_READ, FILE_GENERIC_WRITE, FILE_SHARE_READ, FILE_SHARE_WRITE, OPEN_EXISTING,
    PIPE_ACCESS_DUPLEX,
};
use windows::Win32::System::Pipes::{
    ConnectNamedPipe, CreateNamedPipeW, DisconnectNamedPipe, GetNamedPipeClientProcessId,
    WaitNamedPipeW, NAMED_PIPE_MODE, PIPE_READMODE_BYTE, PIPE_TYPE_BYTE, PIPE_WAIT,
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
        let mut buf = vec![0u8; 16384];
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
    Err("Retrora Anti-Cheat returned an invalid integrity report.".into())
}

pub fn request_ticket(challenge: &str) -> Result<Ticket, String> {
    if !valid_nonce(challenge) {
        return Err("Retrora Anti-Cheat was given an invalid challenge.".into());
    }
    let line = request(&format!("TICKET {challenge}"))?;
    if let Some(reason) = line.strip_prefix("ERR tamper ") {
        return Err(reason.trim().to_string());
    }
    let ticket = Ticket::parse(&line).ok_or_else(|| "Retrora Anti-Cheat returned an invalid ticket.".to_string())?;
    if ticket.nonce != challenge {
        return Err("Retrora Anti-Cheat answered a different online challenge.".into());
    }
    Ok(ticket)
}

/// Requests an integrity-bound `RAC2` ticket along with the exact serialized `IntegrityReport`
/// JSON covered by `ticket.report_sha256`.
pub fn request_ticket_v2(
    challenge: &str,
    game_pid: Option<u32>,
) -> Result<(TicketV2, String, crate::integrity::IntegrityReport), String> {
    if !valid_nonce(challenge) {
        return Err("Retrora Anti-Cheat was given an invalid challenge.".into());
    }
    let command = match game_pid {
        Some(pid) => format!("TICKET2 {challenge} {pid}"),
        None => format!("TICKET2 {challenge}"),
    };
    let reply = request(&command)?;
    if let Some(reason) = reply.strip_prefix("ERR tamper ") {
        return Err(reason.trim().to_string());
    }
    let (ticket_line, report_json) = reply
        .split_once('\n')
        .ok_or_else(|| "Retrora Anti-Cheat returned an incomplete RAC2 ticket.".to_string())?;
    let ticket = TicketV2::parse(ticket_line.trim())
        .ok_or_else(|| "Retrora Anti-Cheat returned an invalid RAC2 ticket.".to_string())?;
    if ticket.nonce != challenge {
        return Err("Retrora Anti-Cheat answered a different online challenge.".into());
    }
    let report_json = report_json.trim().to_string();
    let report = crate::integrity::IntegrityReport::from_json(&report_json)
        .ok_or_else(|| "Retrora Anti-Cheat returned an unreadable integrity payload.".to_string())?;
    if sha256_hex(report_json.as_bytes()) != ticket.report_sha256 {
        return Err("Retrora Anti-Cheat integrity payload hash mismatch.".into());
    }
    Ok((ticket, report_json, report))
}

/// Serves both the primary and legacy RAC named pipes using a caller-supplied ephemeral key
/// provider so the HMAC secret is only reconstructed on the stack per request and zeroized
/// immediately after signing.
pub fn serve_forever_with<F>(with_key: F)
where
    F: Fn(&mut dyn FnMut(&[u8]) -> String) -> String + Copy + Send + Sync + 'static,
{
    std::thread::spawn(move || serve_named_with(LEGACY_PIPE_NAME, with_key));
    serve_named_with(PIPE_NAME, with_key);
}

pub fn serve_forever(key: &'static [u8]) {
    let key_fn = move |f: &mut dyn FnMut(&[u8]) -> String| f(key);
    std::thread::spawn(move || serve_named_with(LEGACY_PIPE_NAME, key_fn));
    serve_named_with(PIPE_NAME, key_fn);
}

fn serve_named_with<F>(pipe: &'static str, with_key: F)
where
    F: Fn(&mut dyn FnMut(&[u8]) -> String) -> String,
{
    let name = wide(pipe);
    let handle = create_pipe(&name);
    if handle == INVALID_HANDLE_VALUE {
        eprintln!("RAC pipe: could not claim exclusive named pipe {pipe}");
        return;
    }
    // Reuse a single exclusive pipe handle across requests to eliminate the Close/Create squat
    // TOCTOU window.
    while !SHUTDOWN_REQUESTED.load(Ordering::SeqCst) {
        let connected = unsafe { ConnectNamedPipe(handle, None) };
        if connected.is_err() {
            let code = connected.unwrap_err().code().0 as u32;
            if code != 535 {
                std::thread::sleep(std::time::Duration::from_millis(100));
                continue;
            }
        }
        let caller_pid = unsafe {
            let mut pid = 0u32;
            if GetNamedPipeClientProcessId(handle, &mut pid).is_ok() {
                Some(pid)
            } else {
                None
            }
        };
        let mut buf = [0u8; 256];
        let mut read = 0u32;
        let _ = unsafe { ReadFile(handle, Some(&mut buf), Some(&mut read), None) };
        let command = String::from_utf8_lossy(&buf[..read as usize]);
        let trimmed = command.trim();
        let reply = reply_for_with(trimmed, caller_pid, &with_key);
        let mut written = 0u32;
        let _ = unsafe { WriteFile(handle, Some(reply.as_bytes()), Some(&mut written), None) };
        unsafe {
            let _ = windows::Win32::Storage::FileSystem::FlushFileBuffers(handle);
            let _ = DisconnectNamedPipe(handle);
        }
        if trimmed == "SHUTDOWN" && reply.starts_with("OK") {
            SHUTDOWN_REQUESTED.store(true, Ordering::SeqCst);
            let sibling = if pipe == PIPE_NAME { LEGACY_PIPE_NAME } else { PIPE_NAME };
            let _ = request_on(sibling, "HEARTBEAT");
        }
    }
    unsafe {
        let _ = CloseHandle(handle);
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
    // Exclusively claim the first pipe instance (`FILE_FLAG_FIRST_PIPE_INSTANCE`, maxInstances=1)
    // so another user-mode process cannot squat or intercept RAC commands.
    for sddl in [
        "D:(A;;GRGW;;;AU)(A;;GA;;;SY)(A;;GA;;;BA)S:(ML;;NW;;;LW)",
        "D:(A;;GRGW;;;WD)(A;;GA;;;SY)(A;;GA;;;BA)",
    ] {
        let (security, descriptor) = pipe_security(sddl);
        let handle = unsafe {
            CreateNamedPipeW(
                PCWSTR(name.as_ptr()),
                PIPE_ACCESS_DUPLEX | FILE_FLAG_FIRST_PIPE_INSTANCE,
                NAMED_PIPE_MODE(PIPE_TYPE_BYTE.0 | PIPE_READMODE_BYTE.0 | PIPE_WAIT.0),
                1,
                16384,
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

fn caller_is_authorized_for_shutdown(caller_pid: Option<u32>) -> bool {
    let Some(pid) = caller_pid else {
        return false;
    };
    if pid == std::process::id() {
        return true;
    }
    use windows::core::PWSTR;
    use windows::Win32::System::Threading::{
        OpenProcess, QueryFullProcessImageNameW, PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION,
    };
    unsafe {
        let Ok(handle) = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid) else {
            return false;
        };
        let mut buf = vec![0u16; 1024];
        let mut size = buf.len() as u32;
        let ok = QueryFullProcessImageNameW(handle, PROCESS_NAME_WIN32, PWSTR(buf.as_mut_ptr()), &mut size).is_ok();
        let _ = CloseHandle(handle);
        if !ok || size == 0 {
            return false;
        }
        let path = String::from_utf16_lossy(&buf[..size as usize]);
        let name = path.rsplit(['\\', '/']).next().unwrap_or("").to_ascii_lowercase();
        matches!(name.as_str(), "retrora.exe" | "retroraanticheatsetup.exe" | "retroraanticheat.exe")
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

#[cfg(test)]
fn reply_for(command: &str, key: &[u8]) -> String {
    let with_key = |f: &mut dyn FnMut(&[u8]) -> String| f(key);
    reply_for_with(command, Some(std::process::id()), &with_key)
}

fn reply_for_with<F>(command: &str, caller_pid: Option<u32>, with_key: &F) -> String
where
    F: Fn(&mut dyn FnMut(&[u8]) -> String) -> String,
{
    match command {
        "HEARTBEAT" => format!("OK {VERSION} {}\n", std::process::id()),
        "INTEGRITY" => format!(
            "OK {VERSION} pid={} debugger={}\n",
            std::process::id(),
            debugger_attached()
        ),
        "INTEGRITY_JSON" => format!("{}\n", crate::integrity::collect(None).to_json()),
        "SHUTDOWN" => {
            if caller_is_authorized_for_shutdown(caller_pid) {
                "OK stopping\n".to_string()
            } else {
                "ERR unauthorized\n".to_string()
            }
        }
        _ => {
            if let Some(pid_str) = command.strip_prefix("INTEGRITY_JSON ") {
                if let Ok(pid) = pid_str.trim().parse::<u32>() {
                    return format!("{}\n", crate::integrity::collect(Some(pid)).to_json());
                }
                return "ERR invalid pid\n".to_string();
            }
            if let Some(rest) = command.strip_prefix("TICKET2 ") {
                let mut parts = rest.split_whitespace();
                let Some(challenge) = parts.next() else {
                    return "ERR unknown\n".to_string();
                };
                if !valid_nonce(challenge) {
                    return "ERR unknown\n".to_string();
                }
                let game_pid = match parts.next() {
                    Some(p) => match p.parse::<u32>() {
                        Ok(pid) => Some(pid),
                        Err(_) => return "ERR invalid pid\n".to_string(),
                    },
                    None => None,
                };
                let report = crate::integrity::collect(game_pid);
                if let Some(reason) = report.tamper_reason() {
                    return format!("ERR tamper {reason}\n");
                }
                let report_json = report.to_json();
                let report_hash = sha256_hex(report_json.as_bytes());
                let seq = TICKET_SEQ.fetch_add(1, Ordering::SeqCst);
                let flags = report.flags_bits();
                let my_pid = std::process::id();
                let gpid = game_pid.unwrap_or(0);
                let now = now_secs();
                let mut sign = |key: &[u8]| {
                    let ticket = issue_ticket_v2(
                        key,
                        my_pid,
                        gpid,
                        seq,
                        now,
                        challenge,
                        flags,
                        report.self_text_sha256.as_deref(),
                        report.helper_sha256.as_deref(),
                        &report_hash,
                    );
                    format!("{}\n{report_json}\n", ticket.encode())
                };
                return with_key(&mut sign);
            }
            match command.strip_prefix("TICKET ") {
                Some(challenge) if valid_nonce(challenge) => {
                    let report = crate::integrity::collect(None);
                    if let Some(reason) = report.tamper_reason() {
                        return format!("ERR tamper {reason}\n");
                    }
                    let my_pid = std::process::id();
                    let now = now_secs();
                    let mut sign = |key: &[u8]| {
                        format!("{}\n", issue_ticket(key, my_pid, now, challenge).encode())
                    };
                    with_key(&mut sign)
                }
                _ => "ERR unknown\n".to_string(),
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use crate::{verify_ticket, verify_ticket_v2, sha256_hex, Ticket, TicketV2, VERSION};

    const KEY: &[u8] = b"rac-pipe-test-key-0123456789abcdef";

    #[test]
    fn tickets_are_only_issued_for_a_challenge() {
        assert_eq!(super::reply_for("HEARTBEAT", KEY), format!("OK {VERSION} {}\n", std::process::id()));
        assert_eq!(super::reply_for("TICKET", KEY), "ERR unknown\n");
        assert_eq!(super::reply_for("TICKET not-hex!", KEY), "ERR unknown\n");
        let reply = super::reply_for("TICKET cafe0042", KEY);
        if reply.starts_with("RAC1 ") {
            let ticket = Ticket::parse(reply.trim()).expect("ticket");
            assert_eq!(ticket.nonce, "cafe0042");
            assert_eq!(verify_ticket(KEY, &ticket, crate::now_secs()), Ok(()));
            assert!(verify_ticket(b"some-other-key-that-is-long-enough", &ticket, crate::now_secs()).is_err());
        } else {
            assert!(reply.starts_with("ERR tamper "), "unexpected reply: {reply}");
        }
        let reply2 = super::reply_for("TICKET2 deadbeef", KEY);
        if reply2.starts_with("RAC2 ") {
            let (line, json) = reply2.split_once('\n').expect("two-line RAC2 reply");
            let ticket = TicketV2::parse(line.trim()).expect("RAC2 ticket");
            assert_eq!(ticket.nonce, "deadbeef");
            assert_eq!(ticket.report_sha256, sha256_hex(json.trim().as_bytes()));
            assert_eq!(verify_ticket_v2(KEY, &ticket, crate::now_secs()), Ok(()));
        } else {
            assert!(reply2.starts_with("ERR tamper "), "unexpected RAC2 reply: {reply2}");
        }
    }

    #[test]
    fn shutdown_rejects_unknown_caller() {
        let with_key = |f: &mut dyn FnMut(&[u8]) -> String| f(KEY);
        assert_eq!(super::reply_for_with("SHUTDOWN", None, &with_key), "ERR unauthorized\n");
        assert_eq!(super::reply_for_with("SHUTDOWN", Some(std::process::id()), &with_key), "OK stopping\n");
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
