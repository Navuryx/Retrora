use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::time::Duration;

use crate::launch::Credentials;

pub fn public_online_required() -> bool {
    if crate::session::offline_mode() {
        return false;
    }
    match crate::host_patch::server_mode() {
        crate::host_patch::ServerMode::Online => true,
        crate::host_patch::ServerMode::Configured => !crate::host_patch::Endpoint::from_env().is_local(),
        crate::host_patch::ServerMode::Offline | crate::host_patch::ServerMode::Friends => false,
    }
}

pub fn prepare_public_online(creds: &Credentials) -> Result<(), String> {
    if !public_online_required() {
        return Ok(());
    }
    ensure_running()?;
    // Fail closed: integrity inspection and integrity-bound `RAC2` attestation are mandatory.
    let client = rac_client()?;
    let access = sign_in(&client, creds)?;
    let challenge = request_challenge(&client, &access)?;
    let (ticket, report_json, report) = request_ticket_v2(&challenge, None)?;
    if let Some(reason) = report.tamper_reason() {
        return Err(reason);
    }
    bind_ticket_v2(&client, &access, &ticket.encode(), &report_json)?;
    send_integrity(&client, &access, &report)?;
    crate::notes::note("Retrora Anti-Cheat is running for this online launch");
    Ok(())
}

/// Runs a continuous user-mode integrity monitor + periodic `RAC2` re-attestation heartbeat while
/// a public online Fortnite match is open. Never runs in offline, friends, or private/local modes.
pub fn start_online_monitor(creds: &Credentials, game_pid: u32) {
    if !public_online_required() || game_pid == 0 {
        return;
    }
    let login = if creds.username.is_empty() {
        creds.epic_email.clone()
    } else {
        creds.username.clone()
    };
    let password = creds.epic_password.clone();
    std::thread::Builder::new()
        .name("rac-monitor".into())
        .spawn(move || {
            std::thread::sleep(Duration::from_secs(15));
            let Ok(client) = rac_client() else { return };
            let mut access = sign_in_with(&client, &login, &password).ok();
            let mut ticks = 0u32;
            while process_alive(game_pid) && public_online_required() {
                if access.is_none() {
                    access = sign_in_with(&client, &login, &password).ok();
                }
                if let Some(token) = access.as_deref() {
                    // Every 60s (every other 30s cycle), refresh the integrity-bound `RAC2` session.
                    if ticks % 2 == 0 {
                        match request_challenge(&client, token)
                            .and_then(|nonce| request_ticket_v2(&nonce, Some(game_pid)))
                        {
                            Ok((ticket, report_json, report)) => {
                                if let Some(reason) = report.tamper_reason() {
                                    crate::applog::error("rac", reason);
                                }
                                if bind_ticket_v2(&client, token, &ticket.encode(), &report_json).is_err() {
                                    access = sign_in_with(&client, &login, &password).ok();
                                }
                            }
                            Err(err) => {
                                crate::applog::error("rac", err);
                            }
                        }
                    } else if let Ok(report) = request_integrity(Some(game_pid)) {
                        if let Some(reason) = report.tamper_reason() {
                            crate::applog::error("rac", reason);
                        }
                        if send_integrity(&client, token, &report).is_err() {
                            access = sign_in_with(&client, &login, &password).ok();
                        }
                    }
                }
                ticks = ticks.wrapping_add(1);
                for _ in 0..30 {
                    if !process_alive(game_pid) {
                        return;
                    }
                    std::thread::sleep(Duration::from_secs(1));
                }
            }
        })
        .ok();
}

pub fn stop_if_running() {
    #[cfg(windows)]
    {
        if !heartbeat() {
            return;
        }
        if retrora_rac::pipe::request_shutdown() {
            for _ in 0..30 {
                if !heartbeat() {
                    return;
                }
                std::thread::sleep(Duration::from_millis(50));
            }
            return;
        }
        if let Some(setup) = setup_path() {
            use std::os::windows::process::CommandExt;
            let _ = Command::new(&setup)
                .arg("stop")
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .creation_flags(0x0800_0000)
                .status();
        }
    }
}

fn ensure_running() -> Result<(), String> {
    if heartbeat() {
        return Ok(());
    }
    if start_installed() {
        for _ in 0..40 {
            if heartbeat() {
                return Ok(());
            }
            std::thread::sleep(Duration::from_millis(250));
        }
    }
    Err("Public online play needs Retrora Anti-Cheat running. Run Retrora Setup to install or update it, then press Play.".into())
}

fn heartbeat() -> bool {
    #[cfg(windows)]
    {
        retrora_rac::pipe::heartbeat()
    }
    #[cfg(not(windows))]
    {
        false
    }
}

fn request_ticket_v2(
    challenge: &str,
    game_pid: Option<u32>,
) -> Result<(retrora_rac::TicketV2, String, retrora_rac::integrity::IntegrityReport), String> {
    #[cfg(windows)]
    {
        retrora_rac::pipe::request_ticket_v2(challenge, game_pid)
    }
    #[cfg(not(windows))]
    {
        let _ = (challenge, game_pid);
        Err("Retrora Anti-Cheat runs on Windows.".into())
    }
}

fn request_integrity(game_pid: Option<u32>) -> Result<retrora_rac::integrity::IntegrityReport, String> {
    #[cfg(windows)]
    {
        retrora_rac::pipe::request_integrity(game_pid)
    }
    #[cfg(not(windows))]
    {
        let _ = game_pid;
        Err("Retrora Anti-Cheat runs on Windows.".into())
    }
}

fn process_alive(pid: u32) -> bool {
    #[cfg(windows)]
    unsafe {
        use windows::Win32::Foundation::{CloseHandle, STILL_ACTIVE};
        use windows::Win32::System::Threading::{GetExitCodeProcess, OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION};
        let Ok(handle) = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid) else {
            return false;
        };
        let mut code = 0u32;
        let ok = GetExitCodeProcess(handle, &mut code).is_ok();
        let _ = CloseHandle(handle);
        ok && code == STILL_ACTIVE.0 as u32
    }
    #[cfg(not(windows))]
    {
        let _ = pid;
        false
    }
}

fn setup_path() -> Option<PathBuf> {
    for dir in candidate_dirs() {
        for name in ["RetroraAntiCheatSetup.exe", "RetroraRACSetup.exe"] {
            let path = dir.join(name);
            if path.is_file() {
                return Some(path);
            }
        }
        let nested = dir.join("RAC").join("RetroraAntiCheatSetup.exe");
        if nested.is_file() {
            return Some(nested);
        }
    }
    None
}

fn candidate_dirs() -> Vec<PathBuf> {
    let mut dirs = Vec::new();
    if let Some(dir) = std::env::current_exe().ok().and_then(|exe| exe.parent().map(|dir| dir.to_path_buf())) {
        dirs.push(dir);
    }
    if let Some(local) = std::env::var_os("LOCALAPPDATA") {
        dirs.push(PathBuf::from(local).join("Programs").join("Retrora"));
    }
    dirs
}

fn installed_service() -> Option<PathBuf> {
    for dir in candidate_dirs() {
        for name in ["RetroraAntiCheat.exe", "RetroraRAC.exe"] {
            let path = dir.join(name);
            if path.is_file() {
                return Some(path);
            }
        }
    }
    None
}

fn start_installed() -> bool {
    let Some(exe) = installed_service() else {
        return false;
    };
    let mut cmd = Command::new(exe);
    cmd.arg("--console")
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x0800_0000);
    }
    cmd.spawn().is_ok()
}

fn rac_client() -> Result<reqwest::blocking::Client, String> {
    reqwest::blocking::Client::builder()
        .timeout(Duration::from_secs(20))
        .build()
        .map_err(|e| format!("Could not start the Retrora Anti-Cheat check: {e}"))
}

fn sign_in(client: &reqwest::blocking::Client, creds: &Credentials) -> Result<String, String> {
    let login = if creds.username.is_empty() {
        creds.epic_email.as_str()
    } else {
        creds.username.as_str()
    };
    sign_in_with(client, login, &creds.epic_password)
}

fn sign_in_with(client: &reqwest::blocking::Client, login: &str, password: &str) -> Result<String, String> {
    let endpoint = crate::host_patch::Endpoint::from_env();
    let account = format!("https://{}/account/api/oauth/token", endpoint.authority_for(8443));
    let token_body = client
        .post(&account)
        .header("content-type", "application/x-www-form-urlencoded")
        .body(format!(
            "grant_type=password&username={}&password={}",
            urlencoding(login),
            urlencoding(password)
        ))
        .send()
        .map_err(|e| format!("Could not sign in for the Retrora Anti-Cheat check: {e}"))?;
    if !token_body.status().is_success() {
        return Err("Public online play could not confirm this account for Retrora Anti-Cheat.".into());
    }
    let token_json: serde_json::Value = token_body
        .json()
        .map_err(|_| "Public online play could not read the Retrora Anti-Cheat sign-in.".to_string())?;
    token_json["access_token"]
        .as_str()
        .map(str::to_string)
        .ok_or_else(|| "Public online play could not read the Retrora Anti-Cheat sign-in.".to_string())
}

fn request_challenge(client: &reqwest::blocking::Client, access: &str) -> Result<String, String> {
    let endpoint = crate::host_patch::Endpoint::from_env();
    for port in [8443, 8444] {
        let url = format!("https://{}/retrora/rac/challenge", endpoint.authority_for(port));
        let Ok(response) = client.get(&url).header("authorization", format!("Bearer {access}")).send() else {
            continue;
        };
        if !response.status().is_success() {
            continue;
        }
        let body: serde_json::Value = response
            .json()
            .map_err(|_| "Public online play could not read the Retrora Anti-Cheat challenge.".to_string())?;
        return body["nonce"]
            .as_str()
            .map(str::to_string)
            .filter(|nonce| retrora_rac::valid_nonce(nonce))
            .ok_or_else(|| "Public online play could not read the Retrora Anti-Cheat challenge.".to_string());
    }
    Err("Public online play could not get a Retrora Anti-Cheat challenge from the server.".into())
}

fn bind_ticket_v2(
    client: &reqwest::blocking::Client,
    access: &str,
    ticket: &str,
    report_json: &str,
) -> Result<(), String> {
    let endpoint = crate::host_patch::Endpoint::from_env();
    let payload = serde_json::json!({
        "ticket": ticket,
        "report_json": report_json,
    })
    .to_string();
    for port in [8443, 8444] {
        let url = format!("https://{}/retrora/rac/session", endpoint.authority_for(port));
        let Ok(response) = client
            .post(&url)
            .header("authorization", format!("Bearer {access}"))
            .header("content-type", "application/json")
            .body(payload.clone())
            .send()
        else {
            continue;
        };
        if response.status().is_success() {
            return Ok(());
        }
        if response.status() == reqwest::StatusCode::CONFLICT {
            return Err("Update Retrora Anti-Cheat, then try online play again.".into());
        }
        if response.status() == reqwest::StatusCode::FORBIDDEN {
            return Err("Public online play was refused by Retrora Anti-Cheat integrity verification.".into());
        }
    }
    Err("Public online play was refused because Retrora Anti-Cheat is not verified for this account.".into())
}

fn send_integrity(
    client: &reqwest::blocking::Client,
    access: &str,
    report: &retrora_rac::integrity::IntegrityReport,
) -> Result<(), String> {
    let endpoint = crate::host_patch::Endpoint::from_env();
    let payload = report.to_json();
    for port in [8443, 8444] {
        let url = format!("https://{}/retrora/rac/integrity", endpoint.authority_for(port));
        let Ok(response) = client
            .post(&url)
            .header("authorization", format!("Bearer {access}"))
            .header("content-type", "application/json")
            .body(payload.clone())
            .send()
        else {
            continue;
        };
        if response.status().is_success() {
            return Ok(());
        }
        if response.status() == reqwest::StatusCode::FORBIDDEN {
            return Err("Public online play was refused by Retrora Anti-Cheat.".into());
        }
    }
    Err("Public online play could not deliver Retrora Anti-Cheat telemetry.".into())
}

fn urlencoding(value: &str) -> String {
    let mut out = String::new();
    for byte in value.bytes() {
        match byte {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => out.push(byte as char),
            _ => out.push_str(&format!("%{byte:02X}")),
        }
    }
    out
}

#[cfg(test)]
mod tests {
    #[test]
    fn rac_is_required_only_for_public_online() {
        assert!(!super::public_online_required() || crate::host_patch::server_mode() != crate::host_patch::ServerMode::Offline);
        crate::host_patch::set_server_mode(crate::host_patch::ServerMode::Offline);
        assert!(!super::public_online_required());
        crate::host_patch::set_server_mode(crate::host_patch::ServerMode::Friends);
        assert!(!super::public_online_required());
        crate::host_patch::set_server_mode(crate::host_patch::ServerMode::Online);
        assert!(super::public_online_required());
        crate::host_patch::set_server_mode(crate::host_patch::ServerMode::Configured);
    }
}
