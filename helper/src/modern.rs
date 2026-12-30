//! The helper in an Unreal Engine 5 build (Chapter 4 and later; Winterfest 2023 is 28.01). None of the 1.8.1 patches apply there:
//! the helper points the game's web requests at Retrora's services and keeps the launch check (`watch_app_es`) from closing it.
//!
//! A modern client composes its service addresses at run time and checks the server's certificate itself, so rewriting hosts in
//! the executable (`host_patch.rs`, the 1.8.1 way) is not possible. Every request goes through the statically linked libcurl's
//! `curl_easy_setopt` instead, found by its code (it has no symbol): the URL of a request to an Epic host is rewritten to the
//! Retrora service that answers it. Certificate verification and the client's
//! configured certificate callbacks and pinned keys remain active.
//!
//! `RETRORA_REDIRECT_HOST` names the services' host (default `127.0.0.1`, this PC's own server).

use std::ffi::{CStr, CString, c_char};
use super::helios_starts::WARMUP_STARTS;
use std::sync::atomic::{AtomicI64, AtomicU32, AtomicUsize, Ordering};

/// The season of the running build, from the release string compiled into it (`++Fortnite+Release-28.01-CL-30313795`):
/// 28 for Winterfest 2023. A modern build is one from Season 19 on (`MODERN_FROM`).
pub fn release_major(module: usize) -> Option<u32> {
    let text = find_in_module(module, b"++Fortnite+Release-")?;
    let tail = super::read_bytes(text + 19, 8);
    release_major_of(&tail)
}

pub const MODERN_FROM: u32 = 19;

fn release_major_of(tail: &[u8]) -> Option<u32> {
    let digits: String = tail.iter().map(|b| *b as char).take_while(|c| c.is_ascii_digit()).collect();
    digits.parse().ok()
}

/// Whether the build checks that a host it connects to is pinned (Chapter 2 on): it logs and exits with "OSS connection attempt to
/// unpinned protocol ... or domain". Found by that message (UTF-16LE), the same marker the launcher reads to leave the hostnames as
/// Epic's. Such a build needs the libcurl redirect below even when its season is under `MODERN_FROM`.
pub fn has_domain_pinning(module: usize) -> bool {
    let needle: Vec<u8> = "unpinned protocol".encode_utf16().flat_map(u16::to_le_bytes).collect();
    find_in_module(module, &needle).is_some()
}

/// Where `needle` first appears in the module's sections (non-code data sections first, since strings live in `.rdata`).
fn find_in_module(module: usize, needle: &[u8]) -> Option<usize> {
    let secs = sections(module)?;
    for want_code in [false, true] {
        for &(start, size, is_code) in &secs {
            if is_code != want_code || size < needle.len() {
                continue;
            }
            let data = unsafe { std::slice::from_raw_parts(start as *const u8, size) };
            let first = needle[0];
            let mut i = 0;
            while i + needle.len() <= data.len() {
                let Some(rel) = data[i..data.len() - needle.len() + 1].iter().position(|&b| b == first) else {
                    break;
                };
                let at = i + rel;
                if &data[at..at + needle.len()] == needle {
                    return Some(start + at);
                }
                i = at + 1;
            }
        }
    }
    None
}

/// The module's sections in memory: (start, size, is code).
fn sections(module: usize) -> Option<Vec<(usize, usize, bool)>> {
    let header = super::read_bytes(module, 0x1000);
    let pe = u32::from_le_bytes(header.get(0x3c..0x40)?.try_into().ok()?) as usize;
    let count = u16::from_le_bytes(header.get(pe + 6..pe + 8)?.try_into().ok()?) as usize;
    let optional = u16::from_le_bytes(header.get(pe + 20..pe + 22)?.try_into().ok()?) as usize;
    let mut out = Vec::new();
    for i in 0..count {
        let at = pe + 24 + optional + 40 * i;
        let entry = header.get(at..at + 40)?;
        let size = u32::from_le_bytes(entry[8..12].try_into().ok()?) as usize;
        let start = module + u32::from_le_bytes(entry[12..16].try_into().ok()?) as usize;
        let characteristics = u32::from_le_bytes(entry[36..40].try_into().ok()?);
        // Readable sections only.
        if characteristics & 0x4000_0000 != 0 && size > 0 {
            out.push((start, size, characteristics & 0x20 != 0));
        }
    }
    Some(out)
}

/// `curl_easy_setopt(CURL*, CURLoption, ...)`: its argument checks, as compiled into the game (the first byte is the start).
const CURL_EASY_SETOPT: &[Option<u8>] = &[
    Some(0x89), Some(0x54), Some(0x24), Some(0x10), // mov [rsp+10h], edx
    Some(0x4c), Some(0x89), Some(0x44), Some(0x24), Some(0x18), // mov [rsp+18h], r8
    Some(0x4c), Some(0x89), Some(0x4c), Some(0x24), Some(0x20), // mov [rsp+20h], r9
    Some(0x48), Some(0x83), Some(0xec), Some(0x28), // sub rsp, 28h
    Some(0x48), Some(0x85), Some(0xc9), // test rcx, rcx
    Some(0x75), Some(0x08), // jnz
    Some(0x8d), Some(0x41), Some(0x2b), // lea eax, [rcx+2Bh] (CURLE_BAD_FUNCTION_ARGUMENT)
    Some(0x48), Some(0x83), Some(0xc4), Some(0x28), Some(0xc3), // add rsp, 28h; ret
];

const CURLOPT_URL: i32 = 10002;
const CURLOPT_CAINFO: i32 = 10065;
const CURLOPT_HTTPHEADER: i32 = 10023;
const CURLOPT_SSL_VERIFYPEER: i32 = 64;
const CURLOPT_SSL_VERIFYHOST: i32 = 81;
const CURLOPT_SSL_CTX_FUNCTION: i32 = 20108;
const CURLOPT_PINNEDPUBLICKEY: i32 = 10230;

/// Latest live `bearer` access token seen on outbound Epic/Retrora HTTP headers (held in memory only, never logged).
static UE5_AUTH_TOKEN: std::sync::Mutex<Option<String>> = std::sync::Mutex::new(None);
static RAC_ACCOUNT_TOKEN: std::sync::Mutex<Option<String>> = std::sync::Mutex::new(None);
static UE5_ONLINE_RUN: AtomicU32 = AtomicU32::new(0);
static UE5_ONLINE_POSE: std::sync::Mutex<[f64; 4]> = std::sync::Mutex::new([0.0, 0.0, 0.0, 0.0]);
static UE5_ONLINE_POSE_READY: AtomicU32 = AtomicU32::new(0);
static UE5_HELIOS_INPUT_TICK_MS: AtomicUsize = AtomicUsize::new(0);
static UE5_ONLINE_OTHERS: std::sync::Mutex<Vec<HeliosRemote>> = std::sync::Mutex::new(Vec::new());
static UE5_ONLINE_VPS_BOTS: std::sync::Mutex<Option<HeliosVpsFeed>> = std::sync::Mutex::new(None);
static UE5_ONLINE_VPS_PENDING: std::sync::Mutex<HeliosVpsPending> = std::sync::Mutex::new(HeliosVpsPending::zero());
static UE5_ONLINE_OUTBOUND_HITS: std::sync::Mutex<Vec<(u32, f32)>> = std::sync::Mutex::new(Vec::new());
static UE5_ONLINE_ALIVE: AtomicU32 = AtomicU32::new(1);

#[repr(C)]
struct CurlSlist {
    data: *const c_char,
    next: *const CurlSlist,
}

fn rac_account_bearer(token: &str) -> bool {
    token.len() >= 12 && !token.get(..4).is_some_and(|prefix| prefix.eq_ignore_ascii_case("eos_"))
}

fn remember_rac_account_token(token: &str) {
    if !rac_account_bearer(token) {
        return;
    }
    if let Ok(mut slot) = RAC_ACCOUNT_TOKEN.lock() {
        *slot = Some(token.to_string());
    }
}

fn current_rac_account_token() -> Option<String> {
    RAC_ACCOUNT_TOKEN.lock().ok().and_then(|slot| slot.clone())
}

fn bind_public_rac_session(token: &str) {
    if std::env::var("RETRORA_PUBLIC_ONLINE").as_deref() != Ok("1") {
        return;
    }
    remember_rac_account_token(token);
    if current_rac_account_token().is_none() {
        return;
    }
    static STARTED: AtomicU32 = AtomicU32::new(0);
    if STARTED.compare_exchange(0, 1, Ordering::Relaxed, Ordering::Relaxed).is_err() {
        return;
    }
    std::thread::spawn(|| {
        loop {
            let ready = current_rac_account_token()
                .as_deref()
                .is_some_and(bind_public_rac_once);
            if ready {
                unsafe { Sleep(60_000) };
            } else {
                unsafe { Sleep(2_000) };
            }
        }
    });
}

fn rac_challenge(account_token: &str) -> Option<String> {
    let (status, body) = winhttp_get_json(&services_host(), 8444, "/retrora/rac/challenge", Some(account_token))?;
    if status != 200 {
        super::log(&format!("RAC: online challenge request failed status={status}"));
        return None;
    }
    let nonce = json_extract_string(&body, "nonce");
    let well_formed = !nonce.is_empty() && nonce.len() <= 64 && nonce.bytes().all(|b| b.is_ascii_hexdigit());
    well_formed.then_some(nonce)
}

fn bind_public_rac_once(token: &str) -> bool {
    remember_rac_account_token(token);
    let Some(account_token) = current_rac_account_token() else {
        super::log("RAC: waiting for a Retrora account token before binding the online session");
        return false;
    };
    static LAST_ATTEMPT: std::sync::Mutex<Option<(String, std::time::Instant)>> = std::sync::Mutex::new(None);
    if let Ok(mut last) = LAST_ATTEMPT.lock() {
        let now = std::time::Instant::now();
        if last.as_ref().is_some_and(|(previous, instant)| previous == &account_token && now.duration_since(*instant) < std::time::Duration::from_secs(2)) {
            return false;
        }
        *last = Some((account_token.clone(), now));
    }
    let Some(challenge) = rac_challenge(&account_token) else {
        super::log("RAC: could not get an online challenge from the Retrora server");
        return false;
    };
    let my_pid = std::process::id();
    let Some(reply) = super::rac_pipe_request(&format!("TICKET2 {challenge} {my_pid}")) else {
        super::log("RAC: could not read a Retrora Anti-Cheat ticket for the online session");
        return false;
    };
    if let Some(reason) = reply.strip_prefix("ERR tamper ") {
        super::log(&format!("RAC: refused session due to tamper: {reason}"));
        return false;
    }
    let Some((ticket_line, report_json)) = reply.split_once('\n') else {
        super::log("RAC: Retrora Anti-Cheat returned an incomplete RAC2 ticket");
        return false;
    };
    let ticket = ticket_line.trim();
    let report_json = report_json.trim();
    if !ticket.starts_with("RAC2 ") || ticket.split_whitespace().nth(7) != Some(challenge.as_str()) {
        super::log("RAC: Retrora Anti-Cheat returned an invalid RAC2 ticket");
        return false;
    }
    let host = services_host();
    let body = format!(
        "{{\"ticket\":{},\"report_json\":{}}}",
        json_string(ticket),
        json_string(report_json)
    );
    match winhttp_post_read(&host, 8444, "/retrora/rac/session", &account_token, &body) {
        Some((200, _)) => {
            super::log("RAC: online session bound to Retrora Anti-Cheat (RAC2)");
            true
        }
        Some((status, _)) => {
            super::log(&format!("RAC: online session bind failed status={status}"));
            false
        }
        None => {
            super::log("RAC: online session bind had no response");
            false
        }
    }
}

fn json_string(value: &str) -> String {
    let mut out = String::from("\"");
    for ch in value.chars() {
        match ch {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            _ => out.push(ch),
        }
    }
    out.push('"');
    out
}

fn extract_bearer_token(header_line: &str) -> Option<&str> {
    let (name, value) = header_line.split_once(':')?;
    if !name.trim().eq_ignore_ascii_case("authorization") {
        return None;
    }
    let val = value.trim();
    let rest = val.get(..7).filter(|p| p.eq_ignore_ascii_case("bearer "))?;
    let _ = rest;
    let tok = val[7..].trim();
    (tok.len() >= 12 && tok.len() <= 4096 && !tok.chars().any(char::is_whitespace)).then_some(tok)
}

fn capture_auth_headers(slist_ptr: usize) {
    let mut cur = slist_ptr as *const CurlSlist;
    for _ in 0..32 {
        if (cur as usize) <= 0x10000 {
            break;
        }
        let node = unsafe { &*cur };
        if !node.data.is_null() {
            if let Ok(line) = unsafe { CStr::from_ptr(node.data) }.to_str() {
                if let Some(tok) = extract_bearer_token(line) {
                    let was_empty = UE5_AUTH_TOKEN.lock().ok().is_some_and(|slot| slot.is_none());
                    if let Ok(mut slot) = UE5_AUTH_TOKEN.lock() {
                        *slot = Some(tok.to_string());
                    }
                    if was_empty {
                        fetch_equipped_loadout_async();
                    }
                    remember_rac_account_token(tok);
                    bind_public_rac_session(tok);
                    break;
                }
            }
        }
        cur = node.next;
    }
}

/// Posts completed match stats (`POST https://{services_host}:8444/api/game/v2/match/complete`) on a background thread
/// using Windows' built-in `winhttp.dll` so daily quest progress and earned-in-matches V-Bucks credit on the VPS/local backend.
fn report_helios_match_complete_async(match_id: String, eliminations: i32, place: i32, total_players: i32) {
    if match_id.is_empty() {
        return;
    }
    let token = UE5_AUTH_TOKEN.lock().ok().and_then(|g| g.clone());
    let Some(token) = token else {
        super::log("modern build: match completion report skipped (no bearer token captured yet)");
        return;
    };
    let host = services_host();
    std::thread::spawn(move || {
        let body = format!(
            "{{\"matchId\":\"{match_id}\",\"eliminations\":{},\"place\":{},\"totalPlayers\":{}}}",
            eliminations.max(0),
            place.max(1),
            total_players.max(1)
        );
        let status = winhttp_post_json(&host, 8444, "/api/game/v2/match/complete", &token, &body);
        super::log(&format!(
            "modern build: reported match {match_id} to {host}:8444 (place=#{place}/{total_players}, elims={eliminations}) -> status={status}"
        ));
    });
}

fn winhttp_post_json(host: &str, port: u16, path: &str, bearer_token: &str, body: &str) -> u32 {
    type HInternet = *mut std::ffi::c_void;
    type FnOpen = unsafe extern "system" fn(*const u16, u32, *const u16, *const u16, u32) -> HInternet;
    type FnConnect = unsafe extern "system" fn(HInternet, *const u16, u16, u32) -> HInternet;
    type FnOpenReq = unsafe extern "system" fn(HInternet, *const u16, *const u16, *const u16, *const u16, *const *const u16, u32) -> HInternet;
    type FnSend = unsafe extern "system" fn(HInternet, *const u16, u32, *const std::ffi::c_void, u32, u32, usize) -> i32;
    type FnRecv = unsafe extern "system" fn(HInternet, *mut std::ffi::c_void) -> i32;
    type FnQuery = unsafe extern "system" fn(HInternet, u32, *const u16, *mut std::ffi::c_void, *mut u32, *mut u32) -> i32;
    type FnClose = unsafe extern "system" fn(HInternet) -> i32;

    let dll_name = super::wide("winhttp.dll");
    let hmod = unsafe { LoadLibraryW(dll_name.as_ptr()) };
    if hmod == 0 {
        return 0;
    }
    let sym = |name: &[u8]| unsafe { GetProcAddress(hmod, name.as_ptr()) };
    let (p_open, p_conn, p_req, p_send, p_recv, p_qry, p_cls) = (
        sym(b"WinHttpOpen\0"),
        sym(b"WinHttpConnect\0"),
        sym(b"WinHttpOpenRequest\0"),
        sym(b"WinHttpSendRequest\0"),
        sym(b"WinHttpReceiveResponse\0"),
        sym(b"WinHttpQueryHeaders\0"),
        sym(b"WinHttpCloseHandle\0"),
    );
    if p_open == 0 || p_conn == 0 || p_req == 0 || p_send == 0 || p_recv == 0 || p_qry == 0 || p_cls == 0 {
        return 0;
    }
    let f_open: FnOpen = unsafe { std::mem::transmute(p_open) };
    let f_conn: FnConnect = unsafe { std::mem::transmute(p_conn) };
    let f_req: FnOpenReq = unsafe { std::mem::transmute(p_req) };
    let f_send: FnSend = unsafe { std::mem::transmute(p_send) };
    let f_recv: FnRecv = unsafe { std::mem::transmute(p_recv) };
    let f_qry: FnQuery = unsafe { std::mem::transmute(p_qry) };
    let f_cls: FnClose = unsafe { std::mem::transmute(p_cls) };

    let ua = super::wide("RetroraHelper/1.0");
    let session = unsafe { f_open(ua.as_ptr(), 1, std::ptr::null(), std::ptr::null(), 0) };
    if session.is_null() {
        return 0;
    }
    let host_w = super::wide(host);
    let conn = unsafe { f_conn(session, host_w.as_ptr(), port, 0) };
    if conn.is_null() {
        unsafe { f_cls(session) };
        return 0;
    }
    let verb_w = super::wide("POST");
    let path_w = super::wide(path);
    const WINHTTP_FLAG_SECURE: u32 = 0x0080_0000;
    let req = unsafe { f_req(conn, verb_w.as_ptr(), path_w.as_ptr(), std::ptr::null(), std::ptr::null(), std::ptr::null(), WINHTTP_FLAG_SECURE) };
    if req.is_null() {
        unsafe { f_cls(conn); f_cls(session); }
        return 0;
    }
    let headers_w = super::wide(&format!("Content-Type: application/json\r\nAuthorization: bearer {bearer_token}\r\n"));
    let body_bytes = body.as_bytes();
    let ok = unsafe {
        f_send(
            req,
            headers_w.as_ptr(),
            headers_w.len().saturating_sub(1) as u32,
            body_bytes.as_ptr() as *const _,
            body_bytes.len() as u32,
            body_bytes.len() as u32,
            0,
        ) != 0
            && f_recv(req, std::ptr::null_mut()) != 0
    };
    let mut status_code: u32 = 0;
    if ok {
        const WINHTTP_QUERY_STATUS_CODE: u32 = 19;
        const WINHTTP_QUERY_FLAG_NUMBER: u32 = 0x2000_0000;
        let mut len = 4u32;
        unsafe {
            f_qry(
                req,
                WINHTTP_QUERY_STATUS_CODE | WINHTTP_QUERY_FLAG_NUMBER,
                std::ptr::null(),
                &mut status_code as *mut u32 as *mut _,
                &mut len,
                std::ptr::null_mut(),
            );
        }
    }
    unsafe {
        f_cls(req);
        f_cls(conn);
        f_cls(session);
    }
    status_code
}

fn winhttp_post_read(host: &str, port: u16, path: &str, bearer_token: &str, body: &str) -> Option<(u32, String)> {
    type HInternet = *mut std::ffi::c_void;
    type FnOpen = unsafe extern "system" fn(*const u16, u32, *const u16, *const u16, u32) -> HInternet;
    type FnConnect = unsafe extern "system" fn(HInternet, *const u16, u16, u32) -> HInternet;
    type FnOpenReq = unsafe extern "system" fn(HInternet, *const u16, *const u16, *const u16, *const u16, *const *const u16, u32) -> HInternet;
    type FnSetTimeouts = unsafe extern "system" fn(HInternet, i32, i32, i32, i32) -> i32;
    type FnSend = unsafe extern "system" fn(HInternet, *const u16, u32, *const std::ffi::c_void, u32, u32, usize) -> i32;
    type FnRecv = unsafe extern "system" fn(HInternet, *mut std::ffi::c_void) -> i32;
    type FnQuery = unsafe extern "system" fn(HInternet, u32, *const u16, *mut std::ffi::c_void, *mut u32, *mut u32) -> i32;
    type FnQueryAvail = unsafe extern "system" fn(HInternet, *mut u32) -> i32;
    type FnRead = unsafe extern "system" fn(HInternet, *mut std::ffi::c_void, u32, *mut u32) -> i32;
    type FnClose = unsafe extern "system" fn(HInternet) -> i32;

    let dll_name = super::wide("winhttp.dll");
    let hmod = unsafe { LoadLibraryW(dll_name.as_ptr()) };
    if hmod == 0 {
        return None;
    }
    let sym = |name: &[u8]| unsafe { GetProcAddress(hmod, name.as_ptr()) };
    let (p_open, p_conn, p_req, p_to, p_send, p_recv, p_qry, p_avail, p_read, p_cls) = (
        sym(b"WinHttpOpen\0"),
        sym(b"WinHttpConnect\0"),
        sym(b"WinHttpOpenRequest\0"),
        sym(b"WinHttpSetTimeouts\0"),
        sym(b"WinHttpSendRequest\0"),
        sym(b"WinHttpReceiveResponse\0"),
        sym(b"WinHttpQueryHeaders\0"),
        sym(b"WinHttpQueryDataAvailable\0"),
        sym(b"WinHttpReadData\0"),
        sym(b"WinHttpCloseHandle\0"),
    );
    if p_open == 0 || p_conn == 0 || p_req == 0 || p_send == 0 || p_recv == 0 || p_qry == 0 || p_avail == 0 || p_read == 0 || p_cls == 0 {
        return None;
    }
    let f_open: FnOpen = unsafe { std::mem::transmute(p_open) };
    let f_conn: FnConnect = unsafe { std::mem::transmute(p_conn) };
    let f_req: FnOpenReq = unsafe { std::mem::transmute(p_req) };
    let f_send: FnSend = unsafe { std::mem::transmute(p_send) };
    let f_recv: FnRecv = unsafe { std::mem::transmute(p_recv) };
    let f_qry: FnQuery = unsafe { std::mem::transmute(p_qry) };
    let f_avail: FnQueryAvail = unsafe { std::mem::transmute(p_avail) };
    let f_read: FnRead = unsafe { std::mem::transmute(p_read) };
    let f_cls: FnClose = unsafe { std::mem::transmute(p_cls) };

    let ua = super::wide("RetroraHelper/1.0");
    let session = unsafe { f_open(ua.as_ptr(), 1, std::ptr::null(), std::ptr::null(), 0) };
    if session.is_null() {
        return None;
    }
    if p_to != 0 {
        let f_to: FnSetTimeouts = unsafe { std::mem::transmute(p_to) };
        unsafe { f_to(session, 2000, 2000, 2000, 2000) };
    }
    let host_w = super::wide(host);
    let conn = unsafe { f_conn(session, host_w.as_ptr(), port, 0) };
    if conn.is_null() {
        unsafe { f_cls(session) };
        return None;
    }
    let verb_w = super::wide("POST");
    let path_w = super::wide(path);
    const WINHTTP_FLAG_SECURE: u32 = 0x0080_0000;
    let req = unsafe { f_req(conn, verb_w.as_ptr(), path_w.as_ptr(), std::ptr::null(), std::ptr::null(), std::ptr::null(), WINHTTP_FLAG_SECURE) };
    if req.is_null() {
        unsafe { f_cls(conn); f_cls(session); }
        return None;
    }
    if host == "127.0.0.1" || host.eq_ignore_ascii_case("localhost") || host == "::1" {
        let p_opt = sym(b"WinHttpSetOption\0");
        if p_opt != 0 {
            type FnSetOpt = unsafe extern "system" fn(HInternet, u32, *const std::ffi::c_void, u32) -> i32;
            let f_opt: FnSetOpt = unsafe { std::mem::transmute(p_opt) };
            const WINHTTP_OPTION_SECURITY_FLAGS: u32 = 31;
            let flags: u32 = 0x0000_0100 | 0x0000_1000 | 0x0000_2000 | 0x0000_0200;
            unsafe { f_opt(req, WINHTTP_OPTION_SECURITY_FLAGS, &flags as *const u32 as *const std::ffi::c_void, 4) };
        }
    }
    let headers_w = super::wide(&format!("Content-Type: application/json\r\nAuthorization: bearer {bearer_token}\r\n"));
    let body_bytes = body.as_bytes();
    let ok = unsafe {
        f_send(
            req,
            headers_w.as_ptr(),
            headers_w.len().saturating_sub(1) as u32,
            body_bytes.as_ptr() as *const _,
            body_bytes.len() as u32,
            body_bytes.len() as u32,
            0,
        ) != 0
            && f_recv(req, std::ptr::null_mut()) != 0
    };
    let mut status_code: u32 = 0;
    let mut out = Vec::new();
    if ok {
        const WINHTTP_QUERY_STATUS_CODE: u32 = 19;
        const WINHTTP_QUERY_FLAG_NUMBER: u32 = 0x2000_0000;
        let mut len = 4u32;
        unsafe {
            f_qry(
                req,
                WINHTTP_QUERY_STATUS_CODE | WINHTTP_QUERY_FLAG_NUMBER,
                std::ptr::null(),
                &mut status_code as *mut u32 as *mut _,
                &mut len,
                std::ptr::null_mut(),
            );
        }
        while out.len() < 65_536 {
            let mut avail = 0u32;
            if unsafe { f_avail(req, &mut avail) } == 0 || avail == 0 {
                break;
            }
            let want = (avail as usize).min(4096).min(65_536 - out.len());
            let mut buf = vec![0u8; want];
            let mut read = 0u32;
            if unsafe { f_read(req, buf.as_mut_ptr() as *mut _, want as u32, &mut read) } == 0 || read == 0 {
                break;
            }
            out.extend_from_slice(&buf[..read as usize]);
        }
    }
    unsafe {
        f_cls(req);
        f_cls(conn);
        f_cls(session);
    }
    (ok && status_code != 0).then(|| (status_code, String::from_utf8_lossy(&out).into_owned()))
}

fn json_extract_f64(body: &str, key: &str) -> Option<f64> {
    let needle = format!("\"{key}\"");
    let pos = body.find(&needle)?;
    let rest = body[pos + needle.len()..].trim_start().strip_prefix(':')?.trim_start();
    let end = rest.find(|c: char| !(c.is_ascii_digit() || c == '-' || c == '+' || c == '.' || c == 'e' || c == 'E')).unwrap_or(rest.len());
    rest[..end].parse().ok()
}

#[derive(Clone, Debug, Default)]
struct HeliosRemote {
    id: u32,
    pos: [f64; 3],
    yaw: f64,
}

fn parse_helios_others(body: &str) -> Vec<HeliosRemote> {
    let Some(start) = body.find("\"others\"") else { return Vec::new() };
    let rest = &body[start..];
    let mut out = Vec::new();
    let mut from = 0;
    while let Some(rel) = rest[from..].find("\"id\"") {
        let chunk = &rest[from + rel..];
        let id = json_extract_f64(chunk, "id").unwrap_or(0.0) as u32;
        if id != 0 {
            out.push(HeliosRemote {
                id,
                pos: [
                    json_extract_f64(chunk, "x").unwrap_or(0.0),
                    json_extract_f64(chunk, "y").unwrap_or(0.0),
                    json_extract_f64(chunk, "z").unwrap_or(0.0),
                ],
                yaw: json_extract_f64(chunk, "yaw").unwrap_or(0.0),
            });
        }
        from += rel + 4;
        if out.len() >= 99 {
            break;
        }
    }
    out
}

#[derive(Clone, Debug, PartialEq)]
struct HeliosVpsBot {
    id: u32,
    tier: BotTier,
    boss: bool,
    boss_poi: String,
    pos: [f64; 3],
    yaw: f64,
    health: f32,
    shield: f32,
    firing: bool,
    emote: String,
    weapon: String,
    personality: String,
    team: Option<u8>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
struct HeliosVpsStorm {
    center: [f64; 2],
    radius: f64,
    next_center: [f64; 2],
    next_radius: f64,
    phase: i32,
    shrinking: bool,
    seconds_left: f64,
    dps: f32,
}

#[derive(Clone, Debug, Default, PartialEq)]
struct HeliosVpsFeed {
    match_id: String,
    alive: i32,
    total: i32,
    damage: f32,
    kills: i32,
    boss_kills: i32,
    near: Vec<HeliosVpsBot>,
    storm: Option<HeliosVpsStorm>,
    bus: Option<HeliosVpsBus>,
}

#[derive(Clone, Copy, Debug, PartialEq)]
struct HeliosVpsBus {
    route: BusRoute,
    last_drop: f64,
    leaves_at_ms: usize,
}

fn parse_helios_vps_bus(section: &str) -> Option<HeliosVpsBus> {
    let read = |key: &str| json_extract_f64(section, key).filter(|value| value.is_finite());
    let start = (read("busStartX")?, read("busStartY")?);
    let (sin, cos) = read("busYaw")?.to_radians().sin_cos();
    let (speed, duration) = (read("busSpeed")?, read("busDuration")?);
    let leaves_in = read("busLeavesIn")?;
    let last_drop = read("busDropUntil")? / duration;
    let length = speed * duration;
    let valid = (speed - HELIOS_BUS_SPEED).abs() < 1.0
        && (150_000.0..=350_000.0).contains(&length)
        && start.0.abs() < 400_000.0
        && start.1.abs() < 400_000.0
        && last_drop > HELIOS_BUS_FIRST_DROP
        && last_drop <= 1.0
        && (3.0..=120.0).contains(&leaves_in);
    valid.then(|| HeliosVpsBus {
        route: (start, (start.0 + cos * length, start.1 + sin * length)),
        last_drop,
        leaves_at_ms: super::now_ms() + (leaves_in * 1_000.0) as usize,
    })
}

#[derive(Clone, Copy, Debug, Default)]
struct HeliosVpsPending {
    damage: f32,
    kills: i32,
    boss_kills: i32,
}

impl HeliosVpsPending {
    const fn zero() -> Self {
        Self { damage: 0.0, kills: 0, boss_kills: 0 }
    }
}

fn parse_helios_vps_feed(body: &str) -> Option<HeliosVpsFeed> {
    if !body.contains("\"botHost\":\"vps\"") && !body.contains("\"botHost\": \"vps\"") {
        return None;
    }
    let start = body.find("\"vpsBots\"")?;
    let section = &body[start..];
    let after_colon = section.split_once(':')?.1.trim_start();
    if after_colon.starts_with("null") {
        return None;
    }
    let mut near = Vec::new();
    if let Some(near_pos) = section.find("\"near\"") {
        let rest = &section[near_pos..];
        let mut from = 0;
        while let Some(rel) = rest[from..].find("\"bot\"") {
            let chunk_end = rest[from + rel..].find('}').map(|e| from + rel + e + 1).unwrap_or(rest.len());
            let chunk = &rest[from + rel..chunk_end];
            let id = json_extract_f64(chunk, "bot").unwrap_or(0.0) as u32;
            if id != 0 {
                let tier = bot_tier_from_word(&json_extract_string(chunk, "tier")).unwrap_or(BotTier::Mid);
                let boss = chunk
                    .find("\"boss\"")
                    .and_then(|p| chunk[p + 6..].split_once(':'))
                    .is_some_and(|(_, v)| v.trim_start().starts_with('"'));
                near.push(HeliosVpsBot {
                    id,
                    tier,
                    boss,
                    boss_poi: json_extract_string(chunk, "boss"),
                    pos: [
                        json_extract_f64(chunk, "x").unwrap_or(0.0),
                        json_extract_f64(chunk, "y").unwrap_or(0.0),
                        json_extract_f64(chunk, "z").unwrap_or(0.0),
                    ],
                    yaw: json_extract_f64(chunk, "yaw").unwrap_or(0.0),
                    health: json_extract_f64(chunk, "health").unwrap_or(100.0) as f32,
                    shield: json_extract_f64(chunk, "shield").unwrap_or(0.0) as f32,
                    firing: json_extract_bool(chunk, "firing"),
                    emote: json_extract_string(chunk, "emote"),
                    weapon: json_extract_string(chunk, "weapon"),
                    personality: json_extract_string(chunk, "personality"),
                    team: json_extract_f64(chunk, "team").filter(|team| team.fract() == 0.0 && (1.0..=255.0).contains(team)).map(|team| team as u8),
                });
            }
            from += rel + 5;
            if near.len() >= 32 {
                break;
            }
        }
    }
    let storm = if section.contains("\"stormX\"") {
        let shrinking = section.find("\"stormShrinking\"").is_some_and(|p| {
            section[p + 16..]
                .trim_start_matches(|c: char| c.is_whitespace() || c == ':')
                .starts_with("true")
        });
        Some(HeliosVpsStorm {
            center: [
                json_extract_f64(section, "stormX").unwrap_or(0.0),
                json_extract_f64(section, "stormY").unwrap_or(0.0),
            ],
            radius: json_extract_f64(section, "stormRadius").unwrap_or(0.0),
            next_center: [
                json_extract_f64(section, "stormNextX").unwrap_or(0.0),
                json_extract_f64(section, "stormNextY").unwrap_or(0.0),
            ],
            next_radius: json_extract_f64(section, "stormNextRadius").unwrap_or(0.0),
            phase: json_extract_f64(section, "stormPhase").unwrap_or(0.0) as i32,
            shrinking,
            seconds_left: json_extract_f64(section, "stormSecondsLeft").unwrap_or(0.0),
            dps: json_extract_f64(section, "stormDps").unwrap_or(0.0) as f32,
        })
    } else {
        None
    };
    Some(HeliosVpsFeed {
        match_id: json_extract_string(section, "match"),
        alive: json_extract_f64(section, "alive").unwrap_or(0.0) as i32,
        total: json_extract_f64(section, "total").unwrap_or(100.0) as i32,
        damage: json_extract_f64(section, "damage").unwrap_or(0.0) as f32,
        kills: json_extract_f64(section, "kills").unwrap_or(0.0) as i32,
        boss_kills: json_extract_f64(section, "bossKills").unwrap_or(0.0) as i32,
        near,
        storm,
        bus: parse_helios_vps_bus(section),
    })
}

fn helios_vps_feed_now() -> Option<HeliosVpsFeed> {
    UE5_ONLINE_VPS_BOTS.lock().ok().and_then(|g| g.clone())
}

fn helios_vps_boss_spec(poi: &str) -> Option<(&'static str, &'static str, BossDifficulty, BotWeapon)> {
    SOCIETY_BOSSES_CH5S1
        .iter()
        .find(|(_, p, _)| *p == poi)
        .map(|(name, p, weapon)| (*name, *p, BossDifficulty::Insane, *weapon))
}

fn format_helios_pose_body(pose: [f64; 4], alive: bool, hits: &[(u32, f32)]) -> String {
    let mut out = format!(
        "{{\"x\":{:.3},\"y\":{:.3},\"z\":{:.3},\"yaw\":{:.3},\"alive\":{},\"hits\":[",
        pose[0], pose[1], pose[2], pose[3], alive
    );
    for (idx, &(bot, damage)) in hits.iter().enumerate() {
        if idx > 0 {
            out.push(',');
        }
        out.push_str(&format!("{{\"bot\":{bot},\"damage\":{damage:.2}}}"));
    }
    out.push_str("]}");
    out
}

fn store_helios_overlay_reply(body: &str) {
    if let Ok(mut others) = UE5_ONLINE_OTHERS.lock() {
        *others = parse_helios_others(body);
    }
    let parsed = parse_helios_vps_feed(body);
    if let Some(feed) = parsed {
        if let Ok(mut pending) = UE5_ONLINE_VPS_PENDING.lock() {
            pending.damage += feed.damage.max(0.0);
            pending.kills += feed.kills.max(0);
            pending.boss_kills += feed.boss_kills.max(0);
        }
        if let Ok(mut slot) = UE5_ONLINE_VPS_BOTS.lock() {
            *slot = Some(feed);
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
struct EquippedLoadout {
    display_name: String,
    dev_locker: bool,
    character: String,
    backpack: String,
    pickaxe: String,
    glider: String,
    contrail: String,
    emotes: Vec<String>,
}

fn json_extract_bool(body: &str, key: &str) -> bool {
    let needle = format!("\"{key}\"");
    let Some(pos) = body.find(&needle) else { return false };
    let rest = &body[pos + needle.len()..];
    let Some(colon) = rest.find(':') else { return false };
    rest[colon + 1..].trim_start().starts_with("true")
}

static UE5_EQUIPPED_LOADOUT: std::sync::Mutex<Option<EquippedLoadout>> = std::sync::Mutex::new(None);
static UE5_LOADOUT_FETCH_INFLIGHT: AtomicU32 = AtomicU32::new(0);

fn json_extract_string(body: &str, key: &str) -> String {
    let needle = format!("\"{key}\"");
    let Some(pos) = body.find(&needle) else { return String::new() };
    let rest = &body[pos + needle.len()..];
    let Some(colon) = rest.find(':') else { return String::new() };
    let rest = rest[colon + 1..].trim_start();
    let Some(rest) = rest.strip_prefix('"') else { return String::new() };
    let mut out = String::new();
    let mut esc = false;
    for ch in rest.chars() {
        if esc {
            out.push(ch);
            esc = false;
            continue;
        }
        if ch == '\\' {
            esc = true;
            continue;
        }
        if ch == '"' {
            break;
        }
        out.push(ch);
    }
    out.trim().to_string()
}

fn json_extract_string_array(body: &str, key: &str) -> Vec<String> {
    let needle = format!("\"{key}\"");
    let Some(pos) = body.find(&needle) else { return Vec::new() };
    let rest = &body[pos + needle.len()..];
    let Some(colon) = rest.find(':') else { return Vec::new() };
    let rest = rest[colon + 1..].trim_start();
    let Some(rest) = rest.strip_prefix('[') else { return Vec::new() };
    let mut out = Vec::new();
    let mut chars = rest.chars().peekable();
    while let Some(ch) = chars.next() {
        match ch {
            ']' => break,
            '"' => {
                let mut item = String::new();
                let mut esc = false;
                for c in chars.by_ref() {
                    if esc {
                        item.push(c);
                        esc = false;
                    } else if c == '\\' {
                        esc = true;
                    } else if c == '"' {
                        break;
                    } else {
                        item.push(c);
                    }
                }
                let trimmed = item.trim().to_string();
                if !trimmed.is_empty() {
                    out.push(trimmed);
                }
            }
            _ => {}
        }
    }
    out
}

fn parse_equipped_loadout_json(body: &str) -> EquippedLoadout {
    EquippedLoadout {
        display_name: json_extract_string(body, "displayName"),
        dev_locker: json_extract_bool(body, "devLocker"),
        character: json_extract_string(body, "character"),
        backpack: json_extract_string(body, "backpack"),
        pickaxe: json_extract_string(body, "pickaxe"),
        glider: json_extract_string(body, "glider"),
        contrail: json_extract_string(body, "contrail"),
        emotes: json_extract_string_array(body, "emotes"),
    }
}

/// Authoritative fallback admin check for 28.01 when the launcher's `127.0.0.1:8457` session is
/// unavailable or stale. Strictly preserves Retrora's rules:
/// - Embedded offline mode (`RETRORA_EMBEDDED_OFFLINE=1`): allowed for everyone.
/// - Online mode: ONLY allowed when the authenticated server (`eu.retrora.org:8444`) explicitly
///   verified `devLocker: true` (the server owner `HitBoyXx23`). Regular online players and
///   Friends guests are NEVER authorized here.
pub(crate) fn helios_admin_fallback_allowed() -> bool {
    if std::env::var("RETRORA_EMBEDDED_OFFLINE").as_deref() == Ok("1") {
        return true;
    }
    if let Ok(guard) = UE5_EQUIPPED_LOADOUT.lock() {
        if let Some(eq) = guard.as_ref() {
            return eq.dev_locker;
        }
    }
    if UE5_AUTH_TOKEN.lock().ok().and_then(|g| g.clone()).is_some() {
        if let Some(eq) = fetch_equipped_loadout_now() {
            return eq.dev_locker;
        }
    }
    false
}

fn winhttp_get_json(host: &str, port: u16, path: &str, bearer_token: Option<&str>) -> Option<(u32, String)> {
    type HInternet = *mut std::ffi::c_void;
    type FnOpen = unsafe extern "system" fn(*const u16, u32, *const u16, *const u16, u32) -> HInternet;
    type FnConnect = unsafe extern "system" fn(HInternet, *const u16, u16, u32) -> HInternet;
    type FnOpenReq = unsafe extern "system" fn(HInternet, *const u16, *const u16, *const u16, *const u16, *const *const u16, u32) -> HInternet;
    type FnSetTimeouts = unsafe extern "system" fn(HInternet, i32, i32, i32, i32) -> i32;
    type FnSend = unsafe extern "system" fn(HInternet, *const u16, u32, *const std::ffi::c_void, u32, u32, usize) -> i32;
    type FnRecv = unsafe extern "system" fn(HInternet, *mut std::ffi::c_void) -> i32;
    type FnQuery = unsafe extern "system" fn(HInternet, u32, *const u16, *mut std::ffi::c_void, *mut u32, *mut u32) -> i32;
    type FnQueryAvail = unsafe extern "system" fn(HInternet, *mut u32) -> i32;
    type FnRead = unsafe extern "system" fn(HInternet, *mut std::ffi::c_void, u32, *mut u32) -> i32;
    type FnClose = unsafe extern "system" fn(HInternet) -> i32;

    let dll_name = super::wide("winhttp.dll");
    let hmod = unsafe { LoadLibraryW(dll_name.as_ptr()) };
    if hmod == 0 {
        return None;
    }
    let sym = |name: &[u8]| unsafe { GetProcAddress(hmod, name.as_ptr()) };
    let (p_open, p_conn, p_req, p_to, p_send, p_recv, p_qry, p_avail, p_read, p_cls) = (
        sym(b"WinHttpOpen\0"),
        sym(b"WinHttpConnect\0"),
        sym(b"WinHttpOpenRequest\0"),
        sym(b"WinHttpSetTimeouts\0"),
        sym(b"WinHttpSendRequest\0"),
        sym(b"WinHttpReceiveResponse\0"),
        sym(b"WinHttpQueryHeaders\0"),
        sym(b"WinHttpQueryDataAvailable\0"),
        sym(b"WinHttpReadData\0"),
        sym(b"WinHttpCloseHandle\0"),
    );
    if p_open == 0 || p_conn == 0 || p_req == 0 || p_send == 0 || p_recv == 0 || p_qry == 0 || p_avail == 0 || p_read == 0 || p_cls == 0 {
        return None;
    }
    let f_open: FnOpen = unsafe { std::mem::transmute(p_open) };
    let f_conn: FnConnect = unsafe { std::mem::transmute(p_conn) };
    let f_req: FnOpenReq = unsafe { std::mem::transmute(p_req) };
    let f_send: FnSend = unsafe { std::mem::transmute(p_send) };
    let f_recv: FnRecv = unsafe { std::mem::transmute(p_recv) };
    let f_qry: FnQuery = unsafe { std::mem::transmute(p_qry) };
    let f_avail: FnQueryAvail = unsafe { std::mem::transmute(p_avail) };
    let f_read: FnRead = unsafe { std::mem::transmute(p_read) };
    let f_cls: FnClose = unsafe { std::mem::transmute(p_cls) };

    let ua = super::wide("RetroraHelper/1.0");
    let session = unsafe { f_open(ua.as_ptr(), 1, std::ptr::null(), std::ptr::null(), 0) };
    if session.is_null() {
        return None;
    }
    if p_to != 0 {
        let f_to: FnSetTimeouts = unsafe { std::mem::transmute(p_to) };
        unsafe { f_to(session, 2000, 2000, 2000, 2000) };
    }
    let host_w = super::wide(host);
    let conn = unsafe { f_conn(session, host_w.as_ptr(), port, 0) };
    if conn.is_null() {
        unsafe { f_cls(session) };
        return None;
    }
    let verb_w = super::wide("GET");
    let path_w = super::wide(path);
    const WINHTTP_FLAG_SECURE: u32 = 0x0080_0000;
    let req = unsafe { f_req(conn, verb_w.as_ptr(), path_w.as_ptr(), std::ptr::null(), std::ptr::null(), std::ptr::null(), WINHTTP_FLAG_SECURE) };
    if req.is_null() {
        unsafe { f_cls(conn); f_cls(session); }
        return None;
    }
    if host == "127.0.0.1" || host.eq_ignore_ascii_case("localhost") || host == "::1" {
        let p_opt = sym(b"WinHttpSetOption\0");
        if p_opt != 0 {
            type FnSetOpt = unsafe extern "system" fn(HInternet, u32, *const std::ffi::c_void, u32) -> i32;
            let f_opt: FnSetOpt = unsafe { std::mem::transmute(p_opt) };
            const WINHTTP_OPTION_SECURITY_FLAGS: u32 = 31;
            let flags: u32 = 0x0000_0100 | 0x0000_1000 | 0x0000_2000 | 0x0000_0200;
            unsafe { f_opt(req, WINHTTP_OPTION_SECURITY_FLAGS, &flags as *const u32 as *const std::ffi::c_void, 4) };
        }
    }
    let headers_w = bearer_token.map(|tok| super::wide(&format!("Authorization: bearer {tok}\r\n")));
    let (h_ptr, h_len) = match &headers_w {
        Some(w) => (w.as_ptr(), w.len().saturating_sub(1) as u32),
        None => (std::ptr::null(), 0),
    };
    let sent = unsafe { f_send(req, h_ptr, h_len, std::ptr::null(), 0, 0, 0) != 0 };
    let send_error = (!sent).then(|| std::io::Error::last_os_error().raw_os_error().unwrap_or(0));
    let received = sent && unsafe { f_recv(req, std::ptr::null_mut()) != 0 };
    let receive_error = (sent && !received).then(|| std::io::Error::last_os_error().raw_os_error().unwrap_or(0));
    if path == "/retrora/rac/challenge" {
        if let Some(error) = send_error.or(receive_error) {
            super::log(&format!("RAC: online challenge transport failed winhttp_error={error}"));
        }
    }
    let ok = received;
    let mut status_code = 0u32;
    let mut out = Vec::new();
    if ok {
        let mut len = 4u32;
        unsafe { f_qry(req, 19 | 0x2000_0000, std::ptr::null(), &mut status_code as *mut u32 as *mut _, &mut len, std::ptr::null_mut()) };
        while out.len() < 65_536 {
            let mut avail = 0u32;
            if unsafe { f_avail(req, &mut avail) } == 0 || avail == 0 {
                break;
            }
            let want = (avail as usize).min(4096).min(65_536 - out.len());
            let mut buf = vec![0u8; want];
            let mut read = 0u32;
            if unsafe { f_read(req, buf.as_mut_ptr() as *mut _, want as u32, &mut read) } == 0 || read == 0 {
                break;
            }
            out.extend_from_slice(&buf[..read as usize]);
        }
    }
    unsafe {
        f_cls(req);
        f_cls(conn);
        f_cls(session);
    }
    (status_code != 0).then(|| (status_code, String::from_utf8_lossy(&out).into_owned()))
}

fn fetch_equipped_loadout_now() -> Option<EquippedLoadout> {
    let token = UE5_AUTH_TOKEN.lock().ok().and_then(|g| g.clone());
    let host = services_host();
    let (200, body) = winhttp_get_json(&host, 8444, "/api/game/v2/matchmaking/loadout", token.as_deref())? else { return None };
    let parsed = parse_equipped_loadout_json(&body);
    super::log(&format!(
        "modern build: fetched equipped loadout from {host}:8444 -> name='{}' dev_locker={} char='{}' backpack='{}' pickaxe='{}' glider='{}' emotes={:?}",
        parsed.display_name, parsed.dev_locker, parsed.character, parsed.backpack, parsed.pickaxe, parsed.glider, parsed.emotes
    ));
    if let Ok(mut slot) = UE5_EQUIPPED_LOADOUT.lock() {
        *slot = Some(parsed.clone());
    }
    Some(parsed)
}

fn fetch_equipped_loadout_async() {
    if UE5_LOADOUT_FETCH_INFLIGHT.swap(1, Ordering::Relaxed) != 0 {
        return;
    }
    std::thread::spawn(move || {
        let _ = fetch_equipped_loadout_now();
        UE5_LOADOUT_FETCH_INFLIGHT.store(0, Ordering::Relaxed);
    });
}

fn ue5_canonical_ptr(ptr: usize) -> bool {
    ptr > 0x10000 && ptr < 0x0000_7FFF_FFFF_FFFF
}

fn normalize_cosmetic_asset_id(raw: &str) -> Option<&str> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return None;
    }
    let after_colon = trimmed.rsplit(':').next().unwrap_or(trimmed);
    let after_slash = after_colon.rsplit('/').next().unwrap_or(after_colon);
    let id = after_slash.split('.').next().unwrap_or(after_slash).trim();
    if id.is_empty() || !id.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-') {
        return None;
    }
    Some(id)
}

fn cooked_cosmetic_stand_in(asset_id: &str) -> Option<&'static str> {
    match normalize_cosmetic_asset_id(asset_id)? {
        id if id.eq_ignore_ascii_case("CID_Retrora_TravisScott_Galaxy") => Some("CID_703_Athena_Commando_M_Cyclone"),
        _ => None,
    }
}

fn load_ue5_cosmetic_def_at(asset_id: &str, prefixes: &[&str]) -> usize {
    let trimmed = asset_id.trim();
    if trimmed.starts_with('/') && trimmed.contains('.') {
        let obj = static_load_ue5_object(trimmed);
        if ue5_canonical_ptr(obj) {
            return obj;
        }
    }
    let Some(id) = normalize_cosmetic_asset_id(trimmed) else {
        return 0;
    };
    for prefix in prefixes {
        let path = format!("{prefix}/{id}.{id}");
        let obj = static_load_ue5_object(&path);
        if ue5_canonical_ptr(obj) {
            return obj;
        }
    }
    0
}

fn load_ue5_cosmetic_def(asset_id: &str, prefixes: &[&str]) -> usize {
    if let Some(id) = normalize_cosmetic_asset_id(asset_id) {
        if let Some(stripped) = id.strip_suffix("_NPC").or_else(|| id.strip_suffix("_npc")) {
            let loaded = load_ue5_cosmetic_def_at(stripped, prefixes);
            if ue5_canonical_ptr(loaded) {
                super::log(&format!("modern build: {id} uses playable {stripped}"));
                return loaded;
            }
        }
    }
    let direct = load_ue5_cosmetic_def_at(asset_id, prefixes);
    if ue5_canonical_ptr(direct) {
        return direct;
    }
    let Some(stand_in) = cooked_cosmetic_stand_in(asset_id) else {
        return 0;
    };
    let loaded = load_ue5_cosmetic_def_at(stand_in, prefixes);
    if ue5_canonical_ptr(loaded) {
        super::log(&format!("modern build: Galaxy Travis uses cooked {stand_in}"));
    }
    loaded
}

fn load_helios_emote_def(eid: &str) -> usize {
    load_ue5_cosmetic_def(
        eid,
        &[
            "/BRCosmetics/Athena/Items/Cosmetics/Dances",
            "/Game/Athena/Items/Cosmetics/Dances",
            "/BRCosmetics/Athena/Items/Cosmetics/Dances/Emoji",
            "/Game/Athena/Items/Cosmetics/Dances/Emoji",
            "/BRCosmetics/Athena/Items/Cosmetics/Sprays",
            "/Game/Athena/Items/Cosmetics/Sprays",
            "/BRCosmetics/Athena/Items/Cosmetics/Toys",
            "/Game/Athena/Items/Cosmetics/Toys",
        ],
    )
}

fn helios_fallback_emote_ids() -> [&'static str; 6] {
    [
        "EID_Floss",
        "EID_TakeTheL",
        "EID_RideThePony_Athena",
        "EID_DanceMoves",
        "EID_Fresh",
        "EID_BestMates",
    ]
}

static REAL_SETOPT: AtomicUsize = AtomicUsize::new(0);
/// The same function in the Epic Online Services library (`EOSSDK-Win64-Shipping.dll`, its own libcurl 7.55.1), which signs the
/// player in to EOS (`TokenGrantv2`) and which a game-only hook leaves talking to Epic.
static REAL_SETOPT_EOS: AtomicUsize = AtomicUsize::new(0);

/// `FPlatformMisc::RequestExit(bool bForce, const TCHAR* CallSite)` (a non-forced exit becomes `RequestExitWithStatus`).
const REQUEST_EXIT: &[Option<u8>] = &[
    Some(0x48), Some(0x89), Some(0x5c), Some(0x24), Some(0x08), // mov [rsp+8], rbx
    Some(0x48), Some(0x89), Some(0x74), Some(0x24), Some(0x10), // mov [rsp+10h], rsi
    Some(0x57), // push rdi
    Some(0x48), Some(0x83), Some(0xec), Some(0x20), // sub rsp, 20h
    Some(0x33), Some(0xdb), // xor ebx, ebx
    Some(0x0f), Some(0xb6), Some(0xf9), // movzx edi, cl (bForce)
    Some(0x80), Some(0x3d), None, None, None, None, Some(0x05), // cmp byte [LogWindows verbosity], 5
    Some(0x48), Some(0x8b), Some(0xf2), // mov rsi, rdx (CallSite)
];

static REAL_REQUEST_EXIT: AtomicUsize = AtomicUsize::new(0);

const LOBBY_ASSIGN: &[Option<u8>] = &[
    Some(0x48), Some(0x89), Some(0x5c), Some(0x24), Some(0x08),
    Some(0x57),
    Some(0x48), Some(0x83), Some(0xec), Some(0x20),
    Some(0x48), Some(0x8b), Some(0xda),
    Some(0x48), Some(0x8b), Some(0xf9),
    Some(0xe8), None, None, None, None,
    Some(0x8b), Some(0x43), Some(0x10),
    Some(0x48), Some(0x8b), Some(0x5c), Some(0x24), Some(0x30),
    Some(0x89), Some(0x47), Some(0x10),
    Some(0x48), Some(0x8b), Some(0xc7),
    Some(0x48), Some(0x83), Some(0xc4), Some(0x20),
    Some(0x5f),
    Some(0xc3),
];

static REAL_LOBBY_ASSIGN: AtomicUsize = AtomicUsize::new(0);
static LOBBY_ASSIGN_SKIPS: AtomicU32 = AtomicU32::new(0);

const LOBBY_COPY: &[Option<u8>] = &[
    Some(0x48), Some(0x89), Some(0x5c), Some(0x24), Some(0x08),
    Some(0x48), Some(0x89), Some(0x74), Some(0x24), Some(0x10),
    Some(0x57),
    Some(0x48), Some(0x83), Some(0xec), Some(0x20),
    Some(0x48), Some(0x8b), Some(0xd9),
    Some(0x48), Some(0x3b), Some(0xca),
    Some(0x74), Some(0x38),
    Some(0x48), Some(0x63), Some(0x7a), Some(0x08),
];

static REAL_LOBBY_COPY: AtomicUsize = AtomicUsize::new(0);
static LOBBY_COPY_SKIPS: AtomicU32 = AtomicU32::new(0);

const LOBBY_BROADCAST: &[Option<u8>] = &[
    Some(0x48), Some(0x89), Some(0x5c), Some(0x24), Some(0x18),
    Some(0x48), Some(0x89), Some(0x74), Some(0x24), Some(0x20),
    Some(0x55),
    Some(0x57),
    Some(0x41), Some(0x56),
    Some(0x48), Some(0x8d), Some(0xac), Some(0x24), Some(0x50), Some(0xee), Some(0xff), Some(0xff),
    Some(0xb8), Some(0xb0), Some(0x12), Some(0x00), Some(0x00),
    Some(0xe8), None, None, None, None,
];
static REAL_LOBBY_BROADCAST: AtomicUsize = AtomicUsize::new(0);
static LOBBY_BROADCAST_FILLS: AtomicU32 = AtomicU32::new(0);
static LOBBY_EMPTY: [u8; 4096] = [0; 4096];

/// The start-up check that reads the command line (`-caldera=`, `-nobe`, `-noeaceos`) into the object whose list of "closing codes"
/// (bytes at +0x20, count at +0x28) the game acts on after sign-in, with "Fortnite was not started correctly and needs to be
/// closed" and an exit 5 seconds later: 18 is a missing `-caldera=` (Epic's launcher's anti-cheat attestation), 17 the anti-cheat
/// itself not running. Neither can be true against Retrora's servers, so the list is kept empty.
const APP_ES_INIT: &[Option<u8>] = &[
    Some(0x48), Some(0x8b), Some(0xc4), // mov rax, rsp
    Some(0x48), Some(0x89), Some(0x58), Some(0x18), // mov [rax+18h], rbx
    Some(0x55), Some(0x56), Some(0x57), Some(0x41), Some(0x54), Some(0x41), Some(0x55), Some(0x41), Some(0x56), Some(0x41), Some(0x57),
    Some(0x48), Some(0x8d), Some(0x68), Some(0x98), // lea rbp, [rax-68h]
    Some(0x48), Some(0x81), Some(0xec), Some(0x30), Some(0x01), Some(0x00), Some(0x00), // sub rsp, 130h
    Some(0x0f), Some(0x29), Some(0x70), Some(0xb8), // movaps [rax-48h], xmm6
    Some(0x48), Some(0x8b), Some(0x05), None, None, None, None, // mov rax, [__security_cookie]
    Some(0x48), Some(0x33), Some(0xc4), Some(0x48), Some(0x89), Some(0x45), Some(0x18),
    Some(0x8a), Some(0x41), Some(0x5b), // mov al, [rcx+5Bh]
];
static REAL_APP_ES_INIT: AtomicUsize = AtomicUsize::new(0);
static APP_ES: AtomicUsize = AtomicUsize::new(0);

extern "C" fn app_es_init_wrapper(this: usize, a: usize, b: usize) -> usize {
    let first = APP_ES.swap(this, Ordering::Relaxed) == 0;
    let real: extern "C" fn(usize, usize, usize) -> usize = unsafe { std::mem::transmute(REAL_APP_ES_INIT.load(Ordering::Relaxed)) };
    let out = real(this, a, b);
    if first {
        std::thread::spawn(watch_app_es);
    }
    out
}

/// Empties the closing codes whenever one is added (each logged once). `RETRORA_KEEP_CLOSING_CODES=1` leaves them, to see the check.
fn watch_app_es() {
    let clear = std::env::var("RETRORA_KEEP_CLOSING_CODES").as_deref() != Ok("1");
    let mut last: Vec<u8> = Vec::new();
    loop {
        let this = APP_ES.load(Ordering::Relaxed);
        let list = super::read_bytes(this + 0x20, 8);
        let data = usize::from_le_bytes(list.try_into().unwrap_or([0; 8]));
        let count = u32::from_le_bytes(super::read_bytes(this + 0x28, 4).try_into().unwrap_or([0; 4])).min(64) as usize;
        let codes = if data != 0 && count > 0 { super::read_bytes(data, count) } else { Vec::new() };
        if codes != last {
            super::log(&format!("closing codes: {codes:?}{}", if clear && !codes.is_empty() { " (cleared)" } else { "" }));
            if clear && !codes.is_empty() {
                unsafe { std::ptr::write_volatile((this + 0x28) as *mut u32, 0) };
                last = Vec::new();
            } else {
                last = codes;
            }
        }
        unsafe { Sleep(1) };
    }
}
static GAME: AtomicUsize = AtomicUsize::new(0);

/// `UEngine::Browse(UEngine* this, FWorldContext& WorldContext, FURL& URL, FString& Error)` in 28.01 (`rva 0x1d7aee4`).
/// First 21 bytes are pure register pushes + `lea rbp, [rsp - 0x288]` (position-independent).
/// Opt-in via `RETRORA_2801_MAP` (e.g. `/Game/Athena/Helios/Maps/Helios_Terrain`) for Helios server/travel prototyping.
const UE5_BROWSE: &[Option<u8>] = &[
    Some(0x40), Some(0x55),
    Some(0x53), Some(0x56), Some(0x57),
    Some(0x41), Some(0x54), Some(0x41), Some(0x55), Some(0x41), Some(0x56), Some(0x41), Some(0x57),
    Some(0x48), Some(0x8d), Some(0xac), Some(0x24), Some(0x78), Some(0xfd), Some(0xff), Some(0xff),
    Some(0x48), Some(0x81), Some(0xec), Some(0x88), Some(0x03), Some(0x00), Some(0x00),
];
static REAL_UE5_BROWSE: AtomicUsize = AtomicUsize::new(0);
static UE5_FURL_CTOR: AtomicUsize = AtomicUsize::new(0);
static UE5_ENGINE: AtomicUsize = AtomicUsize::new(0);
static UE5_WORLD_CTX: AtomicUsize = AtomicUsize::new(0);
static UE5_GAME_THREAD: AtomicU32 = AtomicU32::new(0);
static UE5_BROWSE_AT_MS: AtomicUsize = AtomicUsize::new(0);
static UE5_BROWSE_FIRED: AtomicU32 = AtomicU32::new(0);
static UE5_BROWSE_TARGET: std::sync::Mutex<Option<String>> = std::sync::Mutex::new(None);
static UE5_MM_FALLBACK_AT_MS: AtomicUsize = AtomicUsize::new(0);
static UE5_HELIOS_PLAYLIST: std::sync::Mutex<String> = std::sync::Mutex::new(String::new());
static REAL_UE5_PEEK: AtomicUsize = AtomicUsize::new(0);

extern "system" fn ue5_peek_message_w(msg: *mut std::ffi::c_void, hwnd: isize, min: u32, max: u32, remove: u32) -> i32 {
    let real: extern "system" fn(*mut std::ffi::c_void, isize, u32, u32, u32) -> i32 =
        unsafe { std::mem::transmute(REAL_UE5_PEEK.load(Ordering::Relaxed)) };
    let out = real(msg, hwnd, min, max, remove);
    let pressed_message = out != 0
        && !msg.is_null()
        && unsafe {
            let addr = msg as usize;
            super::admin_key_message(
                *(addr.wrapping_add(8) as *const u32),
                *(addr.wrapping_add(16) as *const usize),
                *(addr.wrapping_add(24) as *const isize),
            )
        };
    if out == 0 || pressed_message {
        super::poll_admin_key(pressed_message);
    }
    if out == 0 {
        maybe_tick_game_thread();
    }
    out
}

/// `FURL::FURL(FURL* this, const FURL* Base, const TCHAR* TextURL, ETravelType Type)` in 28.01 (`rva 0x1bc0794`).
const UE5_FURL_CTOR_SIG: &[Option<u8>] = &[
    Some(0x48), Some(0x8b), Some(0xc4),
    Some(0x48), Some(0x89), Some(0x58), Some(0x20),
    Some(0x55), Some(0x56), Some(0x57),
    Some(0x41), Some(0x54), Some(0x41), Some(0x55), Some(0x41), Some(0x56), Some(0x41), Some(0x57),
    Some(0x48), Some(0x8d), Some(0xa8), Some(0x28), Some(0xfe), Some(0xff), Some(0xff),
];

extern "C" fn ue5_browse_wrapper(engine: usize, world_ctx: usize, url: usize, error: usize) -> u32 {
    let real: extern "C" fn(usize, usize, usize, usize) -> u32 =
        unsafe { std::mem::transmute(REAL_UE5_BROWSE.load(Ordering::Relaxed)) };
    if url != 0 {
        let map_ptr = unsafe { *((url + 0x28) as *const *const u16) };
        let current = read_wide(map_ptr);
        let host = furl_host(url);
        let port = furl_port(url);
        super::log(&format!("modern build: UEngine::Browse map={current:?} host={host:?} port={port} engine={engine:#x} ctx={world_ctx:#x}"));
        if helios_travel_should_stay(&current, &host, port) {
            if let Ok(mut slot) = UE5_BROWSE_TARGET.lock() {
                if slot.is_none() {
                    let playlist = helios_current_playlist();
                    *slot = Some(format!(
                        "/Game/Athena/Helios/Maps/Helios_Terrain?game=/Script/FortniteGame.FortGameModeAthena?Playlist={playlist}"
                    ));
                }
            }
            UE5_BROWSE_FIRED.store(0, Ordering::Relaxed);
            UE5_BROWSE_AT_MS.store(super::now_ms(), Ordering::Relaxed);
            super::log(&format!("modern build: kept Play on Helios instead of travelling to {current:?}"));
            return 1;
        }
        if current.contains("Frontend") {
            stop_helios_online();
            // Reset match state whenever returning to the Winterfest lobby so clicking Play works repeatedly.
            if UE5_BROWSE_FIRED.swap(0, Ordering::Relaxed) != 0 {
                reset_helios_match_state();
            }
            UE5_ENGINE.store(engine, Ordering::Relaxed);
            UE5_WORLD_CTX.store(world_ctx, Ordering::Relaxed);
            UE5_GAME_THREAD.store(unsafe { GetCurrentThreadId() }, Ordering::Relaxed);
            if should_disable_parental_controls() && !PARENTAL_CDO_CLEARED.swap(true, Ordering::Relaxed) {
                let module = unsafe { GetModuleHandleW(std::ptr::null()) as usize };
                if module != 0 {
                    clear_runtime_content_controls_cdo(module);
                }
            }
            if UE5_BROWSE_AT_MS.load(Ordering::Relaxed) == 0 {
                if let Ok(target) = std::env::var("RETRORA_2801_MAP") {
                    let target = target.trim();
                    if !target.is_empty() {
                        if let Ok(mut slot) = UE5_BROWSE_TARGET.lock() {
                            *slot = Some(target.to_string());
                        }
                        let delay_secs = std::env::var("RETRORA_2801_MAP_DELAY")
                            .ok()
                            .and_then(|v| v.trim().parse::<usize>().ok())
                            .unwrap_or(35);
                        UE5_BROWSE_AT_MS.store(super::now_ms() + delay_secs * 1000, Ordering::Relaxed);
                        fetch_equipped_loadout_async();
                        super::log(&format!("modern build: armed post-login Helios Browse in {delay_secs}s on game thread"));
                    }
                }
            }
        }
    }
    real(engine, world_ctx, url, error)
}

static UE5_READY_AT_MS: AtomicUsize = AtomicUsize::new(0);
static REAL_UE5_READY_TO_START: AtomicUsize = AtomicUsize::new(0);
static UE5_READY_LOGGED: AtomicU32 = AtomicU32::new(0);
static REAL_UE5_POST_LOGIN: AtomicUsize = AtomicUsize::new(0);
static UE5_PLAYER_CONTROLLER: AtomicUsize = AtomicUsize::new(0);
static UE5_PC_ON_READY: AtomicUsize = AtomicUsize::new(0);
static UE5_GET_PLAYLIST_MGR: AtomicUsize = AtomicUsize::new(0);
static UE5_FIND_PLAYLIST: AtomicUsize = AtomicUsize::new(0);
static UE5_ON_REP_PLAYLIST: AtomicUsize = AtomicUsize::new(0);
static UE5_GET_GAMESTATE: AtomicUsize = AtomicUsize::new(0);
static UE5_HELIOS_GM: AtomicUsize = AtomicUsize::new(0);
static UE5_HELIOS_GS: AtomicUsize = AtomicUsize::new(0);
static UE5_PAWN_SPAWNED: AtomicU32 = AtomicU32::new(0);
static UE5_PLAYLIST_LOADED_AT_MS: AtomicUsize = AtomicUsize::new(0);
static UE5_PAWN_SETUP_FOR: AtomicUsize = AtomicUsize::new(0);
static UE5_INV_SEEDED_FOR_PC: AtomicUsize = AtomicUsize::new(0);
static UE5_ABILITIES_GRANTED_FOR_ASC: AtomicUsize = AtomicUsize::new(0);
/// 0 = unstarted, 1 = Starter Island warmup, 3 = Battle Bus, 4 = bus drop, 2 = Helios Main Island match.
static UE5_WARMUP_STAGE: AtomicU32 = AtomicU32::new(0);
static UE5_WARMUP_START_MS: AtomicUsize = AtomicUsize::new(0);
static UE5_LOCAL_PAWN: AtomicUsize = AtomicUsize::new(0);
static UE5_MATCH_PAWN_SEEN: AtomicU32 = AtomicU32::new(0);
static UE5_MATCH_BOTS_SPAWNED: AtomicU32 = AtomicU32::new(0);
static UE5_BUS_ACTOR: AtomicUsize = AtomicUsize::new(0);
static UE5_PHASE_LOGIC: AtomicUsize = AtomicUsize::new(0);
static UE5_STREAMING_SOURCE_PAWN: AtomicUsize = AtomicUsize::new(0);
static UE5_PHASE_LOGIC_RETRY_MS: AtomicUsize = AtomicUsize::new(0);
static UE5_STORM_CIRCLE: AtomicUsize = AtomicUsize::new(0);
static UE5_CLOCK_STAGE: AtomicU32 = AtomicU32::new(0);
static UE5_CLOCK_SYNC_MS: AtomicUsize = AtomicUsize::new(0);
static UE5_JUMP_HELD: AtomicU32 = AtomicU32::new(0);
static UE5_BUS_START_MS: AtomicUsize = AtomicUsize::new(0);
static UE5_DROP_START_MS: AtomicUsize = AtomicUsize::new(0);
static UE5_BUS_RIDER: AtomicUsize = AtomicUsize::new(0);
static UE5_VIEW_TARGET_BUS: AtomicUsize = AtomicUsize::new(0);
static UE5_XINPUT_GET_STATE: AtomicUsize = AtomicUsize::new(usize::MAX);
static UE5_LOCAL_WEAPON: AtomicUsize = AtomicUsize::new(0);
static UE5_BEGIN_SKYDIVING: AtomicUsize = AtomicUsize::new(0);
static UE5_ON_REP_HERO_TYPE: AtomicUsize = AtomicUsize::new(0);
static UE5_ON_REP_CHAR_DATA: AtomicUsize = AtomicUsize::new(0);
static UE5_STATIC_LOAD_OBJ: AtomicUsize = AtomicUsize::new(0);
static UE5_LOAD_ASSET_BLOCKING: AtomicUsize = AtomicUsize::new(0);
static UE5_UPDATE_CHAR_PARTS_VIS: AtomicUsize = AtomicUsize::new(0);
static UE5_K2_GIVE_ABILITY: AtomicUsize = AtomicUsize::new(0);
static UE5_GIVE_ABILITY_ACTIVATE_ONCE: AtomicUsize = AtomicUsize::new(0);
static UE5_GUOBJECT_ARRAY_OBJECTS: AtomicUsize = AtomicUsize::new(0);
static UE5_SET_ACTIVE_MUSIC_PACK: AtomicUsize = AtomicUsize::new(0);
static UE5_LOADING_SCREEN_MUSIC_CVAR: AtomicUsize = AtomicUsize::new(0);
static UE5_GAB_EMOTE_CLS: AtomicUsize = AtomicUsize::new(0);
static UE5_CURRENT_GS: AtomicUsize = AtomicUsize::new(0);
static UE5_CREATE_TEMP_ITEM: AtomicUsize = AtomicUsize::new(0);
static UE5_SET_OWNING_PC: AtomicUsize = AtomicUsize::new(0);
static UE5_HANDLE_INV_LOCAL_UPDATE: AtomicUsize = AtomicUsize::new(0);
static UE5_EQUIP_WEAPON_DEF: AtomicUsize = AtomicUsize::new(0);
static UE5_TARRAY_RESIZE: AtomicUsize = AtomicUsize::new(0);
static UE5_BEGIN_DEFERRED_SPAWN: AtomicUsize = AtomicUsize::new(0);
static UE5_FINISH_SPAWNING_ACTOR: AtomicUsize = AtomicUsize::new(0);
static UE5_INIT_QUICKBARS: AtomicUsize = AtomicUsize::new(0);
static UE5_BROADCAST_QB_INIT: AtomicUsize = AtomicUsize::new(0);
static UE5_ON_REP_PLAYERS_LEFT: AtomicUsize = AtomicUsize::new(0);
static UE5_BROADCAST_DELEGATE: AtomicUsize = AtomicUsize::new(0);
static UE5_ON_REP_EDIT_ACTOR: AtomicUsize = AtomicUsize::new(0);
static UE5_POSSESS: AtomicUsize = AtomicUsize::new(0);
static UE5_SET_HEALTH: AtomicUsize = AtomicUsize::new(0);
static UE5_SET_SHIELD: AtomicUsize = AtomicUsize::new(0);
static UE5_SET_ACTOR_ROT: AtomicUsize = AtomicUsize::new(0);
static UE5_SET_ACTOR_LOC: AtomicUsize = AtomicUsize::new(0);
static UE5_GET_COSMETIC_LOADOUT: AtomicUsize = AtomicUsize::new(0);
static UE5_INV_LOADOUT_KIND: AtomicU32 = AtomicU32::new(0);
static UE5_ON_REP_KILLS: AtomicUsize = AtomicUsize::new(0);
static UE5_ON_REP_WINNING_PS: AtomicUsize = AtomicUsize::new(0);
static UE5_BOT_AR_DEF: AtomicUsize = AtomicUsize::new(0);
static UE5_BOT_SG_DEF: AtomicUsize = AtomicUsize::new(0);
static UE5_BOT_SMG_DEF: AtomicUsize = AtomicUsize::new(0);
static UE5_EDIT_TOOL_DEF: AtomicUsize = AtomicUsize::new(0);
static UE5_BUILDING_CONTAINER_CLS: AtomicUsize = AtomicUsize::new(0);
static UE5_HUD_SYNC_AT_MS: AtomicUsize = AtomicUsize::new(0);
static UE5_BOTS_SPAWNED_FOR: AtomicUsize = AtomicUsize::new(0);
static UE5_BOTS_TICK_MS: AtomicUsize = AtomicUsize::new(0);
static UE5_BOTS_STATE: std::sync::Mutex<HeliosBotsState> = std::sync::Mutex::new(HeliosBotsState::new());

/// Individual combat skill tier for a Helios AI bot (5 real skill tiers matching `server/src/bots.rs`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum BotTier {
    Easy,
    Mid,
    NormalPro,
    Hard,
    FncPro,
    Phantom,
}

impl BotTier {
    fn label(self) -> &'static str {
        match self {
            BotTier::Easy => "easy",
            BotTier::Mid => "mid",
            BotTier::NormalPro => "normal_pro",
            BotTier::Hard => "hard",
            BotTier::FncPro => "fnc_pro",
            BotTier::Phantom => "normal",
        }
    }

    fn move_scale(self) -> f32 {
        match self {
            BotTier::Easy => 0.62,
            BotTier::Mid => 0.80,
            BotTier::Hard => 0.90,
            BotTier::NormalPro => 0.96,
            BotTier::FncPro => 1.00,
            BotTier::Phantom => 1.08,
        }
    }

    fn fire_cooldown_ms(self) -> u64 {
        match self {
            BotTier::Easy => 3_200,
            BotTier::Mid => 2_300,
            BotTier::Hard => 1_700,
            BotTier::NormalPro => 1_200,
            BotTier::FncPro => 850,
            BotTier::Phantom => 320,
        }
    }

    fn burst_ms(self) -> u64 {
        match self {
            BotTier::Easy => 380,
            BotTier::Mid => 550,
            BotTier::Hard => 700,
            BotTier::NormalPro => 900,
            BotTier::FncPro => 1_050,
            BotTier::Phantom => 1_400,
        }
    }

    fn aim_jitter_deg(self) -> f64 {
        match self {
            BotTier::Easy => 11.0,
            BotTier::Mid => 6.5,
            BotTier::Hard => 3.5,
            BotTier::NormalPro => 1.8,
            BotTier::FncPro => 0.6,
            BotTier::Phantom => 0.0,
        }
    }

    fn combat_range(self) -> f64 {
        match self {
            BotTier::Easy => 2_600.0,
            BotTier::Mid => 3_400.0,
            BotTier::Hard => 4_200.0,
            BotTier::NormalPro => 5_100.0,
            BotTier::FncPro => 6_000.0,
            BotTier::Phantom => 12_500.0,
        }
    }

    fn starting_shield(self) -> f32 {
        match self {
            BotTier::Easy | BotTier::Mid => 0.0,
            BotTier::Hard => 25.0,
            BotTier::NormalPro => 40.0,
            BotTier::FncPro => 50.0,
            BotTier::Phantom => 100.0,
        }
    }
}

/// Match-level bot difficulty selection (5 single tiers + Mixed).
/// Public online ALWAYS stays Mixed. The VPS owns that roster.
/// Offline, local, and private hosts honor `%APPDATA%\Retrora\bots.json` so players can pick any of the 6 modes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum BotDifficultyMode {
    Easy,
    Mid,
    NormalPro,
    Hard,
    FncPro,
    Mixed,
}

impl BotDifficultyMode {
    fn from_word(s: &str) -> Option<Self> {
        match s.trim().to_ascii_lowercase().as_str() {
            "easy" => Some(Self::Easy),
            "normal" | "mid" | "medium" => Some(Self::Mid),
            "normal_pro" | "normalpro" => Some(Self::NormalPro),
            "hard" => Some(Self::Hard),
            "fnc_pro" | "fncpro" | "pro" => Some(Self::FncPro),
            "mixed" => Some(Self::Mixed),
            _ => None,
        }
    }

    fn label(self) -> &'static str {
        match self {
            Self::Easy => "easy",
            Self::Mid => "mid",
            Self::NormalPro => "normal_pro",
            Self::Hard => "hard",
            Self::FncPro => "fnc_pro",
            Self::Mixed => "mixed",
        }
    }

    fn fixed_tier(self) -> Option<BotTier> {
        match self {
            Self::Easy => Some(BotTier::Easy),
            Self::Mid => Some(BotTier::Mid),
            Self::NormalPro => Some(BotTier::NormalPro),
            Self::Hard => Some(BotTier::Hard),
            Self::FncPro => Some(BotTier::FncPro),
            Self::Mixed => None,
        }
    }
}

const HELIOS_FNC_PRO_LOBBY_PER_MILLE: u64 = 150;
const HELIOS_NORMAL_PRO_LOBBY_PER_MILLE: u64 = 330;
const HELIOS_NORMAL_PRO_LOBBY_COUNT: usize = 2;
const HELIOS_PHANTOM_LOBBY_PER_MILLE: u64 = 22;

fn helios_mixed_hard_count(count: usize) -> usize {
    (count / 10).max(5).min(count / 3)
}

fn helios_splitmix64(mut x: u64) -> u64 {
    x = (x ^ (x >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
    x = (x ^ (x >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
    x ^ (x >> 31)
}

fn helios_mixed_special_slot(count: usize, hard_count: usize, mix_seed: u64, salt: u64, skip: usize) -> usize {
    let span = count.saturating_sub(hard_count).max(1);
    let mut slot = hard_count + 1 + ((helios_splitmix64(mix_seed ^ salt) >> 16) as usize % span);
    if slot == skip {
        slot = hard_count + 1 + (slot - hard_count) % span;
        if slot == skip {
            slot = if slot < count { slot + 1 } else { hard_count + 1 };
        }
    }
    slot.min(count).max(hard_count + 1)
}

fn helios_phantom_bot_id(count: usize, mix_seed: u64) -> Option<u32> {
    let hard_count = helios_mixed_hard_count(count);
    if count <= hard_count {
        return None;
    }
    let roll = helios_splitmix64(mix_seed ^ 0x51AC_1EF0_8642_0B59);
    if roll % 1000 >= HELIOS_PHANTOM_LOBBY_PER_MILLE {
        return None;
    }
    let mut skip = 0usize;
    let fnc_roll = helios_splitmix64(mix_seed ^ 0xA076_1D64_78BD_642F);
    if fnc_roll % 1000 < HELIOS_FNC_PRO_LOBBY_PER_MILLE {
        skip = hard_count + 1 + ((fnc_roll >> 16) as usize % (count - hard_count));
    }
    let slot = helios_mixed_special_slot(count, hard_count, mix_seed, 0x9E37_79B9_7F4A_7C15, skip);
    Some(slot as u32)
}

fn helios_apply_phantom_tiers(tiers: &mut [BotTier], mix_seed: u64) {
    let count = tiers.len();
    let Some(id) = helios_phantom_bot_id(count, mix_seed) else { return };
    if id > 0 && (id as usize) <= count {
        tiers[(id - 1) as usize] = BotTier::Phantom;
    }
}

fn helios_mixed_tier_for_slot(id: u32, count: usize, mix_seed: u64) -> BotTier {
    let hard_count = helios_mixed_hard_count(count);
    if (id as usize) <= hard_count {
        return BotTier::Hard;
    }
    let mut fnc_slot = 0usize;
    if count > hard_count {
        let m = helios_splitmix64(mix_seed ^ 0xA076_1D64_78BD_642F);
        if m % 1000 < HELIOS_FNC_PRO_LOBBY_PER_MILLE {
            fnc_slot = hard_count + 1 + ((m >> 16) as usize % (count - hard_count));
            if (id as usize) == fnc_slot {
                return BotTier::FncPro;
            }
        }
    }
    if count > hard_count + HELIOS_NORMAL_PRO_LOBBY_COUNT {
        let np = helios_splitmix64(mix_seed ^ 0xC2B2_AE3D_27D4_EB4F);
        if np % 1000 < HELIOS_NORMAL_PRO_LOBBY_PER_MILLE {
            let first = helios_mixed_special_slot(count, hard_count, mix_seed, 0x1656_67B1_9E37_79F9, fnc_slot);
            let second = helios_mixed_special_slot(count, hard_count, mix_seed, 0x85EB_CA77_C2B2_AE63, first);
            if (id as usize) == first || ((id as usize) == second && second != first) {
                return BotTier::NormalPro;
            }
        }
    }
    if id % 3 == 0 { BotTier::Easy } else { BotTier::Mid }
}

fn build_helios_bot_tiers(count: usize, mode: BotDifficultyMode, mix_seed: u64) -> Vec<BotTier> {
    let mut tiers: Vec<BotTier> = (1..=count as u32)
        .map(|id| match mode.fixed_tier() {
            Some(fixed) => fixed,
            None => helios_mixed_tier_for_slot(id, count, mix_seed),
        })
        .collect();
    // Fisher-Yates shuffle so Hard slots (ids 1..=hard_count) aren't all clustered in the opening 12 spawns.
    if tiers.len() > 1 && mode == BotDifficultyMode::Mixed {
        let mut s = mix_seed ^ 0x517C_C1B7_2722_0A95;
        for i in (1..tiers.len()).rev() {
            s = helios_splitmix64(s.wrapping_add(i as u64));
            let j = (s as usize) % (i + 1);
            tiers.swap(i, j);
        }
    }
    tiers
}

/// Separate difficulty for Chapter 5 Season 1 NPC Bosses (Oscar, Peter Griffin, Montague, Nisha, Valeria).
/// - `Easy`: dumbed-down version (lower shield, no armor reserve, relaxed aim, slow regen)
/// - `Hard`: tougher than Easy, still dumbed-down compared to OG boss AI
/// - `Insane`: the authentic OG Chapter 5 Season 1 boss AI (ALWAYS used online on `eu.retrora.org`)
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum BossDifficulty {
    Easy,
    Hard,
    Insane,
}

impl BossDifficulty {
    fn from_word(s: &str) -> Option<Self> {
        match s.trim().to_ascii_lowercase().as_str() {
            "easy" => Some(Self::Easy),
            "hard" | "normal" | "mid" | "medium" | "normal_pro" | "normalpro" | "pro" => Some(Self::Hard),
            "insane" | "season" | "authentic" | "og" | "fnc_pro" | "fncpro" => Some(Self::Insane),
            _ => None,
        }
    }

    fn label(self) -> &'static str {
        match self {
            Self::Easy => "easy",
            Self::Hard => "hard",
            Self::Insane => "insane",
        }
    }

    fn combat_tier(self) -> BotTier {
        match self {
            Self::Easy => BotTier::Easy,
            Self::Hard => BotTier::Hard,
            Self::Insane => BotTier::FncPro,
        }
    }

    fn starting_shield(self) -> f32 {
        match self {
            Self::Easy => 35.0,
            Self::Hard => 70.0,
            Self::Insane => 100.0,
        }
    }

    /// Extra virtual shield pool absorbed before a Society Boss's HP drops (pre-nerf Ch5S1 boss tankiness on Insane).
    fn armor_reserve(self) -> f32 {
        match self {
            Self::Easy => 0.0,
            Self::Hard => 150.0,
            Self::Insane => 500.0,
        }
    }

    /// Shield regeneration per second once the boss has not taken damage for 3.5 seconds (Oscar / Society Medallion).
    fn shield_regen_per_sec(self) -> f32 {
        match self {
            Self::Easy => 3.0,
            Self::Hard => 8.0,
            Self::Insane => 18.0,
        }
    }
}

/// Passive shield cap & regen rate per second for a player carrying 1..=5 Chapter 5 Season 1 Society Medallions.
fn medallion_regen_cap_and_rate(medallions: u8) -> (f32, f32) {
    match medallions {
        0 => (0.0, 0.0),
        n => (100.0, (n.min(5) as f32) * 3.0),
    }
}

/// The 5 authentic Chapter 5 Season 1 (`28.01`) Society Boss NPCs patrolling `Helios_Terrain`.
const SOCIETY_BOSSES_CH5S1: [(&str, &str, BotWeapon); 5] = [
    ("Oscar", "Lavish Lair", BotWeapon::Shotgun),
    ("Peter Griffin", "Snooty Steppes", BotWeapon::Shotgun),
    ("Montague", "Grand Glacier", BotWeapon::AssaultRifle),
    ("Nisha", "Fencing Fields", BotWeapon::AssaultRifle),
    ("Valeria", "Reckless Railways", BotWeapon::Smg),
];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum TeammateDifficultyMode {
    Off,
    Easy,
    Mid,
    Hard,
    FncPro,
    Mixed,
}

impl TeammateDifficultyMode {
    fn from_word(word: &str) -> Option<Self> {
        match word.trim().to_ascii_lowercase().as_str() {
            "off" | "none" | "disabled" => Some(Self::Off),
            "easy" | "rookie" => Some(Self::Easy),
            "mid" | "normal" | "medium" | "balanced" => Some(Self::Mid),
            "hard" | "sharp" => Some(Self::Hard),
            "fnc_pro" | "fncpro" | "pro" | "sweat" => Some(Self::FncPro),
            "mixed" | "random" => Some(Self::Mixed),
            _ => None,
        }
    }

    fn tier_for_slot(self, slot: usize, seed: u64) -> Option<BotTier> {
        match self {
            Self::Off => None,
            Self::Easy => Some(BotTier::Easy),
            Self::Mid => Some(BotTier::Mid),
            Self::Hard => Some(BotTier::Hard),
            Self::FncPro => Some(BotTier::FncPro),
            Self::Mixed => {
                // Match the authentic online Mixed distribution (mostly Easy/Mid, occasional Hard, rare FNC Pro)
                // by mapping each teammate slot to a shuffled 1..=99 slot id instead of cycling 25% FNC Pro.
                let slot_hash = helios_splitmix64(seed ^ ((slot as u64).wrapping_mul(0x9E37_79B9_7F4A_7C15)));
                let shuffled_id = ((slot_hash % 99) as u32) + 1;
                Some(helios_mixed_tier_for_slot(shuffled_id, 99, seed ^ slot_hash))
            }
        }
    }
}

struct HeliosBotPlan {
    online: bool,
    mode: BotDifficultyMode,
    boss_difficulty: BossDifficulty,
    teammate_difficulty: TeammateDifficultyMode,
    count: usize,
}

fn parse_teammate_difficulty_json(text: &str) -> TeammateDifficultyMode {
    if let Some(pos) = text.find("\"teammate_difficulty\"") {
        let tail = text[pos + 21..].trim_start_matches(|c: char| c.is_whitespace() || c == ':');
        if let Some(rest) = tail.strip_prefix('"') {
            if let Some(end) = rest.find('"') {
                if let Some(parsed) = TeammateDifficultyMode::from_word(&rest[..end]) {
                    return parsed;
                }
            }
        }
    }
    TeammateDifficultyMode::Mid
}

fn parse_bots_json(text: &str) -> (bool, usize, BotDifficultyMode, BossDifficulty) {
    let mut enabled = true;
    let mut count = 99usize;
    let mut mode = BotDifficultyMode::Mid;
    let mut boss_diff = BossDifficulty::Insane;
    if let Some(pos) = text.find("\"enabled\"") {
        let tail = text[pos + 9..].trim_start_matches(|c: char| c.is_whitespace() || c == ':');
        if tail.starts_with("false") {
            enabled = false;
        } else if tail.starts_with("true") {
            enabled = true;
        }
    }
    if let Some(pos) = text.find("\"count\"") {
        let tail = text[pos + 7..].trim_start_matches(|c: char| c.is_whitespace() || c == ':');
        let digits: String = tail.chars().take_while(|c| c.is_ascii_digit()).collect();
        if let Ok(n) = digits.parse::<usize>() {
            count = n.min(99);
        }
    }
    if let Some(pos) = text.find("\"difficulty\"") {
        let tail = text[pos + 12..].trim_start_matches(|c: char| c.is_whitespace() || c == ':');
        if let Some(rest) = tail.strip_prefix('"') {
            if let Some(end) = rest.find('"') {
                if let Some(parsed) = BotDifficultyMode::from_word(&rest[..end]) {
                    mode = parsed;
                }
            }
        }
    }
    if let Some(pos) = text.find("\"boss_difficulty\"") {
        let tail = text[pos + 17..].trim_start_matches(|c: char| c.is_whitespace() || c == ':');
        if let Some(rest) = tail.strip_prefix('"') {
            if let Some(end) = rest.find('"') {
                if let Some(parsed) = BossDifficulty::from_word(&rest[..end]) {
                    boss_diff = parsed;
                }
            }
        }
    }
    (enabled, count, mode, boss_diff)
}

fn resolve_helios_bot_plan(_host: &str, bots_json: Option<&str>, env_override: Option<i32>, public_online: bool) -> HeliosBotPlan {
    if public_online {
        return HeliosBotPlan {
            online: true,
            mode: BotDifficultyMode::Mixed,
            boss_difficulty: BossDifficulty::Insane,
            teammate_difficulty: TeammateDifficultyMode::Mixed,
            count: 99,
        };
    }
    let (enabled, cfg_count, mode, boss_difficulty) =
        bots_json.map(parse_bots_json).unwrap_or((true, 99, BotDifficultyMode::Mixed, BossDifficulty::Insane));
    let teammate_difficulty = bots_json.map(parse_teammate_difficulty_json).unwrap_or(TeammateDifficultyMode::Mid);
    let count = match env_override {
        Some(n) => n.clamp(0, 99) as usize,
        None if !enabled => 0,
        None => cfg_count.min(99),
    };
    HeliosBotPlan {
        online: false,
        mode,
        boss_difficulty,
        teammate_difficulty,
        count,
    }
}

fn resolve_current_helios_bot_plan() -> HeliosBotPlan {
    let host = services_host();
    let bots_json = std::env::var("APPDATA")
        .ok()
        .map(|d| std::path::PathBuf::from(d).join("Retrora").join("bots.json"))
        .and_then(|p| std::fs::read_to_string(p).ok());
    let env_override = std::env::var("RETRORA_2801_BOTS")
        .ok()
        .and_then(|s| s.trim().parse::<i32>().ok());
    let public_online = std::env::var("RETRORA_PUBLIC_ONLINE").as_deref() == Ok("1");
    resolve_helios_bot_plan(&host, bots_json.as_deref(), env_override, public_online)
}

fn bot_tier_from_word(word: &str) -> Option<BotTier> {
    match word.trim().to_ascii_lowercase().as_str() {
        "easy" => Some(BotTier::Easy),
        "normal" | "mid" | "medium" => Some(BotTier::Mid),
        "normal_pro" | "normalpro" => Some(BotTier::NormalPro),
        "hard" => Some(BotTier::Hard),
        "fnc_pro" | "fncpro" | "pro" => Some(BotTier::FncPro),
        _ => None,
    }
}

fn parse_vps_bot_tiers(body: &str) -> Option<(Vec<BotTier>, u64)> {
    if !body.contains("\"hosting\":\"vps\"") && !body.contains("\"hosting\": \"vps\"") {
        return None;
    }
    if !body.contains("\"difficulty\":\"mixed\"") && !body.contains("\"difficulty\": \"mixed\"") {
        return None;
    }
    let mut tiers = Vec::new();
    let mut rest = body;
    while let Some(pos) = rest.find("\"tier\"") {
        rest = &rest[pos + 6..];
        let Some(colon) = rest.find(':') else { break };
        let after = rest[colon + 1..].trim_start();
        let Some(quoted) = after.strip_prefix('"') else { continue };
        let Some(end) = quoted.find('"') else { break };
        if let Some(tier) = bot_tier_from_word(&quoted[..end]) {
            tiers.push(tier);
        }
        rest = &quoted[end + 1..];
    }
    let seed = json_extract_f64(body, "seed").map(|value| value as u64).unwrap_or(0);
    (!tiers.is_empty()).then_some((tiers, seed))
}

fn fetch_public_vps_bot_tiers() -> Option<(Vec<BotTier>, u64)> {
    let token = UE5_AUTH_TOKEN.lock().ok().and_then(|g| g.clone());
    let host = services_host();
    let (200, body) = winhttp_get_json(
        &host,
        8444,
        "/api/game/v2/matchmaking/bots?mode=online&humans=1",
        token.as_deref(),
    )? else { return None };
    parse_vps_bot_tiers(&body)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum BotPersonality {
    Aggressive,
    Builder,
    Looter,
    Sneaky,
    Marksman,
    Showboat,
}

impl BotPersonality {
    const ALL: [Self; 6] = [
        Self::Aggressive,
        Self::Builder,
        Self::Looter,
        Self::Sneaky,
        Self::Marksman,
        Self::Showboat,
    ];

    fn for_slot(slot_idx: usize, tier: BotTier) -> Self {
        match tier {
            BotTier::Phantom => Self::Marksman,
            BotTier::FncPro => {
                if slot_idx % 2 == 0 {
                    Self::Builder
                } else {
                    Self::Aggressive
                }
            }
            _ => Self::ALL[slot_idx % Self::ALL.len()],
        }
    }

    fn label(self) -> &'static str {
        match self {
            Self::Aggressive => "Aggressive",
            Self::Builder => "Builder",
            Self::Looter => "Looter",
            Self::Sneaky => "Sneaky",
            Self::Marksman => "Marksman",
            Self::Showboat => "Showboat",
        }
    }

    fn dist_scale(self) -> f64 {
        match self {
            Self::Aggressive => 0.65,
            Self::Builder => 0.90,
            Self::Looter => 1.15,
            Self::Sneaky => 0.95,
            Self::Marksman => 1.30,
            Self::Showboat => 1.00,
        }
    }

    fn speed_scale(self) -> f32 {
        match self {
            Self::Aggressive => 1.15,
            Self::Builder => 1.00,
            Self::Looter => 0.95,
            Self::Sneaky => 0.80,
            Self::Marksman => 0.90,
            Self::Showboat => 1.05,
        }
    }

    fn aim_scale(self) -> f64 {
        match self {
            Self::Marksman => 0.65,
            Self::Aggressive => 0.95,
            Self::Builder => 0.90,
            Self::Sneaky => 0.85,
            Self::Looter => 1.10,
            Self::Showboat => 1.05,
        }
    }

    fn can_build(self, tier: BotTier) -> bool {
        matches!(self, Self::Builder) || matches!(tier, BotTier::Hard | BotTier::FncPro | BotTier::Phantom)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum BotWeapon {
    AssaultRifle,
    Shotgun,
    Smg,
}

impl BotWeapon {
    fn from_server_word(word: &str) -> Option<Self> {
        let lower = word.to_ascii_lowercase();
        if lower.contains("shotgun") {
            Some(Self::Shotgun)
        } else if lower.contains("smg") {
            Some(Self::Smg)
        } else if lower.contains("rifle") {
            Some(Self::AssaultRifle)
        } else {
            None
        }
    }

    fn for_slot(slot_idx: usize) -> Self {
        match slot_idx % 3 {
            0 => Self::AssaultRifle,
            1 => Self::Shotgun,
            _ => Self::Smg,
        }
    }

    fn preferred_dist(self) -> (f64, f64) {
        match self {
            Self::AssaultRifle => (900.0, 1750.0),
            Self::Shotgun => (450.0, 1050.0),
            Self::Smg => (600.0, 1250.0),
        }
    }

    fn max_range(self, tier_range: f64) -> f64 {
        match self {
            Self::AssaultRifle => tier_range,
            Self::Shotgun => tier_range.min(1_550.0),
            Self::Smg => tier_range.min(1_850.0),
        }
    }
}

/// 6-phase shrinking Storm / Safe Zone on `Helios_Terrain` (`elapsed_ms` since match bot fill started).
/// Returns `(phase 0..=5, current_radius_uu, dps_outside_zone)`.
fn helios_storm_state(elapsed_ms: u64) -> (u8, f64, f32) {
    helios_storm_state_for(elapsed_ms, false)
}

fn helios_storm_state_for(elapsed_ms: u64, blitz: bool) -> (u8, f64, f32) {
    let phase_ms = if blitz { HELIOS_BLITZ_STORM_PHASE_MS } else { HELIOS_STORM_PHASE_MS };
    let idx = ((elapsed_ms / phase_ms) as usize).min(HELIOS_STORM_PHASES.len() - 1);
    let frac = if elapsed_ms >= phase_ms * (HELIOS_STORM_PHASES.len() as u64) {
        1.0
    } else {
        (elapsed_ms % phase_ms) as f64 / phase_ms as f64
    };
    let (r0, r1, dps) = HELIOS_STORM_PHASES[idx];
    let scale = if blitz { 0.72 } else { 1.0 };
    let radius = (r0 + (r1 - r0) * frac) * scale;
    let dps = if blitz && dps > 0.0 { dps + 1.0 } else { dps };
    (idx as u8, radius.max(0.0), dps)
}

struct BossNpcState {
    name: &'static str,
    poi: &'static str,
    poi_home: [f64; 2],
    last_hp: f32,
    last_hurt_ms: u64,
    last_regen_ms: u64,
    armor_reserve: f32,
    max_armor_reserve: f32,
    max_shield: f32,
    visual_shield: f32,
    shield_phase_done: bool,
    shield_phase_until_ms: u64,
    regen_per_sec: f32,
    regen_logged: bool,
}

impl BossNpcState {
    fn begin_shield_phase(&mut self, hp: f32, now_ms: u64) -> bool {
        if self.shield_phase_done || self.max_armor_reserve <= 0.0 || !hp.is_finite() || hp <= 0.5 {
            return false;
        }
        if hp + self.armor_reserve >= (100.0 + self.max_armor_reserve) * 0.5 {
            return false;
        }
        self.armor_reserve = self.max_armor_reserve;
        self.visual_shield = self.max_shield;
        self.shield_phase_done = true;
        self.shield_phase_until_ms = now_ms.saturating_add(2_000);
        true
    }

    fn shield_phase_active(&self, now_ms: u64) -> bool {
        now_ms < self.shield_phase_until_ms
    }
}

struct HeliosBot {
    _ctrl: usize,
    roam_home: [f64; 2],
    pawn: usize,
    ps: usize,
    team: u8,
    tier: BotTier,
    personality: BotPersonality,
    weapon: BotWeapon,
    boss: Option<BossNpcState>,
    alive: bool,
    firing: bool,
    weapon_rearmed: bool,
    spawned_ms: u64,
    last_fire_ms: u64,
    last_hp: f32,
    last_shield: f32,
    last_hurt_ms: u64,
    last_emote_ms: u64,
    emoting_until_ms: u64,
    last_build_ms: u64,
    walls_built: u8,
    last_heal_ms: u64,
    last_jump_ms: u64,
    next_strafe_flip_ms: u64,
    roam_waypoint: [f64; 2],
    last_pos: [f64; 3],
    strafe_sign: f64,
    remote_id: u32,
    vps_bot_id: u32,
}

#[derive(Default)]
struct HeliosBotsState {
    warmup_mode: bool,
    vps_hosted: bool,
    match_id: String,
    match_start_ms: u64,
    storm_center: [f64; 2],
    storm_phase: u8,
    last_storm_tick_ms: u64,
    total_players: i32,
    players_left: i32,
    player_kills: i32,
    team_ally_score: i32,
    team_enemy_score: i32,
    player_medallions: u8,
    boss_loot: BossLootLedger,
    player_medallion_shield: f32,
    player_overshield: f32,
    last_player_hp: f32,
    last_player_hurt_ms: u64,
    last_medallion_regen_ms: u64,
    last_overshield_regen_ms: u64,
    player_eliminated: bool,
    report_sent: bool,
    bots_reserve: i32,
    next_team_id: u8,
    next_skin_idx: usize,
    victory_triggered: bool,
    last_island_elim_ms: u64,
    last_reinforce_ms: u64,
    reserve_tiers: Vec<BotTier>,
    pending_bosses: Vec<usize>,
    bots: Vec<HeliosBot>,
}

impl HeliosBotsState {
    fn refresh_alive_count(&mut self, active_players: i32) -> bool {
        self.bots_reserve = self.reserve_tiers.len() as i32;
        let next = i32::from(!self.player_eliminated) + active_players.max(0) + self.bots_reserve;
        let changed = self.players_left != next;
        self.players_left = next;
        changed
    }

    fn without_bots(warmup_mode: bool, now_ms: u64, player_pos: [f64; 3]) -> Self {
        let mut state = Self::new();
        state.warmup_mode = warmup_mode;
        state.match_start_ms = now_ms;
        state.last_storm_tick_ms = now_ms;
        state.storm_center = [player_pos[0] + 600.0, player_pos[1] - 400.0];
        state.total_players = 1;
        state.players_left = 1;
        state
    }

    const fn new() -> Self {
        Self {
            warmup_mode: false,
            vps_hosted: false,
            match_id: String::new(),
            match_start_ms: 0,
            storm_center: [0.0, 0.0],
            storm_phase: 0,
            last_storm_tick_ms: 0,
            total_players: 0,
            players_left: 0,
            player_kills: 0,
            team_ally_score: 0,
            team_enemy_score: 0,
            player_medallions: 0,
            boss_loot: BossLootLedger::new(),
            player_medallion_shield: 0.0,
            player_overshield: 0.0,
            last_player_hp: 100.0,
            last_player_hurt_ms: 0,
            last_medallion_regen_ms: 0,
            last_overshield_regen_ms: 0,
            player_eliminated: false,
            report_sent: false,
            bots_reserve: 0,
            next_team_id: 4,
            next_skin_idx: 0,
            victory_triggered: false,
            last_island_elim_ms: 0,
            last_reinforce_ms: 0,
            reserve_tiers: Vec::new(),
            pending_bosses: Vec::new(),
            bots: Vec::new(),
        }
    }
}
static REAL_UE5_SERVER_EXEC_INV: AtomicUsize = AtomicUsize::new(0);
static REAL_UE5_SERVER_PLAY_EMOTE: AtomicUsize = AtomicUsize::new(0);
static REAL_UE5_PLAY_EMOTE_ITEM: AtomicUsize = AtomicUsize::new(0);
static REAL_UE5_PC_OVERRIDE_LOADOUT: AtomicUsize = AtomicUsize::new(0);
static UE5_SERVER_EMOTE_SEQ: AtomicU32 = AtomicU32::new(0);
static UE5_WHEEL_INJECTED_COUNT: AtomicU32 = AtomicU32::new(0);
static UE5_EQUIPPED_CHAR_DEF: AtomicUsize = AtomicUsize::new(0);
static UE5_EQUIPPED_PICKAXE_DEF: AtomicUsize = AtomicUsize::new(0);
static UE5_EQUIPPED_GLIDER_DEF: AtomicUsize = AtomicUsize::new(0);
static UE5_EQUIPPED_BACKPACK_DEF: AtomicUsize = AtomicUsize::new(0);
static UE5_EQUIPPED_CONTRAIL_DEF: AtomicUsize = AtomicUsize::new(0);
static UE5_MAP_DIAG_LOGGED: AtomicU32 = AtomicU32::new(0);
static UE5_ORIG_MAP_ZOOMER_TICK: AtomicUsize = AtomicUsize::new(0);
static UE5_MAP_ZOOMER_REBUILD_TRIES: AtomicU32 = AtomicU32::new(0);
static UE5_BOT_GAS_DEF: AtomicUsize = AtomicUsize::new(0);
static UE5_BOT_AI_CLASS: AtomicUsize = AtomicUsize::new(0);
static UE5_BOT_FALLBACK_HERO: AtomicUsize = AtomicUsize::new(0);

#[derive(Clone, Copy)]
struct PreloadedBotSkin {
    id: &'static str,
    char_def: usize,
    hero: usize,
    parts: [(u8, usize); 7],
    parts_len: usize,
}

static UE5_PRELOADED_BOT_SKINS: std::sync::Mutex<Vec<PreloadedBotSkin>> = std::sync::Mutex::new(Vec::new());
static UE5_PRELOADED_BOSS_SKINS: std::sync::Mutex<Vec<(&'static str, PreloadedBotSkin)>> = std::sync::Mutex::new(Vec::new());
static UE5_PRELOADED_FNCS_SKIN: std::sync::Mutex<Option<PreloadedBotSkin>> = std::sync::Mutex::new(None);
static UE5_PRELOADED_BOT_EMOTES: std::sync::Mutex<Vec<(&'static str, usize)>> = std::sync::Mutex::new(Vec::new());
static UE5_EQUIPPED_DANCE_DEFS: std::sync::Mutex<Vec<(String, usize)>> = std::sync::Mutex::new(Vec::new());
static UE5_FALLBACK_DANCE_DEF: AtomicUsize = AtomicUsize::new(0);
static UE5_EMOTE_CYCLE_IDX: AtomicU32 = AtomicU32::new(0);
static REAL_UE5_SERVER_RETURN_MENU: AtomicUsize = AtomicUsize::new(0);
static REAL_UE5_SERVER_CREATE_BUILD: AtomicUsize = AtomicUsize::new(0);
static REAL_UE5_SERVER_BEGIN_EDIT: AtomicUsize = AtomicUsize::new(0);
static REAL_UE5_SERVER_EDIT_BUILD: AtomicUsize = AtomicUsize::new(0);
static REAL_UE5_SERVER_END_EDIT: AtomicUsize = AtomicUsize::new(0);
static REAL_UE5_SERVER_REPAIR_BUILD: AtomicUsize = AtomicUsize::new(0);
static REAL_UE5_SERVER_ATTEMPT_INTERACT: AtomicUsize = AtomicUsize::new(0);
static UE5_HOOKED_PC_VT: AtomicUsize = AtomicUsize::new(0);
static UE5_HOOKED_INTERACT_VT: AtomicUsize = AtomicUsize::new(0);
static UE5_MARKER_DIAG_FOR_PC: AtomicUsize = AtomicUsize::new(0);
static REAL_UE5_MARKER_SLOT_4A0: AtomicUsize = AtomicUsize::new(0);
static UE5_HOOKED_MARKER_VT: AtomicUsize = AtomicUsize::new(0);

const UE5_LOAD_ASSET_BLOCKING_SIG: &[Option<u8>] = &[
    Some(0x48), Some(0x89), Some(0x5c), Some(0x24), Some(0x10),
    Some(0x48), Some(0x89), Some(0x6c), Some(0x24), Some(0x18),
    Some(0x56), Some(0x57), Some(0x41), Some(0x56), Some(0x48), Some(0x83),
];
const UE5_UPDATE_CHAR_PARTS_VIS_SIG: &[Option<u8>] = &[
    Some(0x40), Some(0x53), Some(0x48), Some(0x83), Some(0xec), Some(0x40),
    Some(0x48), Some(0x8b), Some(0xd9), Some(0x48), Some(0x85), Some(0xc9),
    Some(0x0f), Some(0x84),
];
const UE5_K2_GIVE_ABILITY_SIG: &[Option<u8>] = &[
    Some(0x40), Some(0x53), Some(0x56), Some(0x57), Some(0x41), Some(0x56), Some(0x41), Some(0x57),
    Some(0x48), Some(0x81), Some(0xec), Some(0x50), Some(0x01), Some(0x00), Some(0x00), Some(0x48),
];
const UE5_GIVE_ABILITY_ACTIVATE_ONCE_SIG: &[Option<u8>] = &[
    Some(0x40), Some(0x55), Some(0x53), Some(0x56), Some(0x57), Some(0x41), Some(0x54), Some(0x41),
    Some(0x56), Some(0x41), Some(0x57), Some(0x48), Some(0x8d), Some(0xac), Some(0x24), Some(0x60),
    Some(0xf8), Some(0xff), Some(0xff), Some(0x48), Some(0x81), Some(0xec), Some(0xa0), Some(0x08),
];
const UE5_WEAK_OBJECT_PTR_GET_SIG: &[Option<u8>] = &[
    Some(0x44), Some(0x8b), Some(0x51), Some(0x04), Some(0x45), Some(0x33), Some(0xc0), Some(0x45),
    Some(0x85), Some(0xd2), Some(0x74), Some(0x43), Some(0x8b), Some(0x01), Some(0x85), Some(0xc0),
];
const UE5_MAP_PANEL_UPDATE_SIG: &[Option<u8>] = &[
    Some(0x48), Some(0x8b), Some(0xc4), Some(0x48), Some(0x89), Some(0x58), Some(0x08), Some(0x48),
    Some(0x89), Some(0x70), Some(0x10), Some(0x57), Some(0x48), Some(0x83), Some(0xec), Some(0x50),
    Some(0x48), Some(0x8b), Some(0xd9), Some(0x0f), Some(0x29), Some(0x70), Some(0xe8), Some(0x48),
    Some(0x81), Some(0xc1), Some(0x80), Some(0x02), Some(0x00), Some(0x00),
];
const UE5_CREATE_TEMP_ITEM_SIG: &[Option<u8>] = &[
    Some(0x40), Some(0x53), Some(0x56), Some(0x57),
    Some(0x48), Some(0x81), Some(0xec), Some(0x00), Some(0x02), Some(0x00), Some(0x00),
    Some(0x48), Some(0x8b), Some(0x05),
];
const UE5_SET_OWNING_PC_SIG: &[Option<u8>] = &[
    Some(0x40), Some(0x53), Some(0x48), Some(0x83), Some(0xec), Some(0x20),
    Some(0x4c), Some(0x8b), Some(0xd1), Some(0x48), Some(0x8b), Some(0xda),
    Some(0x48), Some(0x83), Some(0xc1), Some(0x78),
];
const UE5_HANDLE_INV_LOCAL_UPDATE_SIG: &[Option<u8>] = &[
    Some(0x4c), Some(0x8b), Some(0xdc),
    Some(0x49), Some(0x89), Some(0x5b), Some(0x10),
    Some(0x49), Some(0x89), Some(0x6b), Some(0x18),
    Some(0x49), Some(0x89), Some(0x73), Some(0x20),
    Some(0x57),
];
const UE5_EQUIP_WEAPON_DEF_SIG: &[Option<u8>] = &[
    Some(0x4c), Some(0x8b), Some(0xdc),
    Some(0x49), Some(0x89), Some(0x5b), Some(0x10),
    Some(0x49), Some(0x89), Some(0x6b), Some(0x18),
    Some(0x56), Some(0x57), Some(0x41), Some(0x56), Some(0x48),
];
const UE5_TARRAY_RESIZE_SIG: &[Option<u8>] = &[
    Some(0x89), Some(0x54), Some(0x24), Some(0x10),
    Some(0x53), Some(0x41), Some(0x54), Some(0x41), Some(0x56),
    Some(0x48), Some(0x83), Some(0xec), Some(0x60),
    Some(0x48), Some(0x8b), Some(0x19),
];
const UE5_BEGIN_DEFERRED_SPAWN_SIG: &[Option<u8>] = &[
    Some(0x48), Some(0x89), Some(0x5c), Some(0x24), Some(0x20),
    Some(0x55), Some(0x56), Some(0x57),
    Some(0x41), Some(0x54), Some(0x41), Some(0x55), Some(0x41), Some(0x56), Some(0x41), Some(0x57),
];
const UE5_FINISH_SPAWNING_ACTOR_SIG: &[Option<u8>] = &[
    Some(0x48), Some(0x89), Some(0x5c), Some(0x24), Some(0x10),
    Some(0x57), Some(0x48), Some(0x83), Some(0xec), Some(0x30),
    Some(0x33), Some(0xff), Some(0x48), Some(0x8d), Some(0x05),
];
const UE5_INIT_QUICKBARS_SIG: &[Option<u8>] = &[
    Some(0x48), Some(0x8b), Some(0xc4),
    Some(0x48), Some(0x89), Some(0x58), Some(0x10),
    Some(0x48), Some(0x89), Some(0x70), Some(0x18),
    Some(0x48), Some(0x89), Some(0x78), Some(0x20),
    Some(0x55), Some(0x41), Some(0x54), Some(0x41), Some(0x55),
];
const UE5_BROADCAST_QB_INIT_SIG: &[Option<u8>] = &[
    Some(0x48), Some(0x89), Some(0x5c), Some(0x24), Some(0x08),
    Some(0x48), Some(0x89), Some(0x6c), Some(0x24), Some(0x10),
    Some(0x48), Some(0x89), Some(0x74), Some(0x24), Some(0x18),
    Some(0x57), Some(0x48), Some(0x83), Some(0xec), Some(0x20),
];
const UE5_ON_REP_PLAYERS_LEFT_SIG: &[Option<u8>] = &[
    Some(0x48), Some(0x8b), Some(0xc4),
    Some(0x48), Some(0x89), Some(0x58), Some(0x10),
    Some(0x48), Some(0x89), Some(0x70), Some(0x18),
    Some(0x55), Some(0x57), Some(0x41), Some(0x56),
    Some(0x48), Some(0x8d), Some(0x68), Some(0xa1),
];
const UE5_BROADCAST_DELEGATE_SIG: &[Option<u8>] = &[
    Some(0x48), Some(0x89), Some(0x5c), Some(0x24), Some(0x18),
    Some(0x55), Some(0x56), Some(0x57),
    Some(0x41), Some(0x54), Some(0x41), Some(0x55), Some(0x41), Some(0x56), Some(0x41), Some(0x57),
    Some(0x48), Some(0x8d), Some(0x6c), Some(0x24), Some(0xd9),
];
struct ParentalCodePatch {
    name: &'static str,
    rva: usize,
    original: &'static [u8],
    replacement: &'static [u8],
}
const SUPERVISED_MANAGER_VTABLE_RVA: usize = 0xd033d60;
const SUPERVISED_CONTROLS_ACTIVE_SLOT: usize = 0x2c0;
const SUPERVISED_CONTROLS_ENABLED_SLOT: usize = 0x2c8;
const SUPERVISED_UNDER_18_SLOT: usize = 0x340;
const SUPERVISED_CONTROLS_ACTIVE_RVA: usize = 0x1d81040;
const SUPERVISED_CONTROLS_ENABLED_RVA: usize = 0x3cb0470;
const SUPERVISED_UNDER_18_RVA: usize = 0x9389628;
const VOICE_CHAT_MANAGER_PARENTAL_PERM_SLOT_RVA: usize = 0xe205db8;
const VOICE_CHAT_MANAGER_PARENTAL_PERM_RVA: usize = 0xa803434;
const RETURN_FALSE_RVA: usize = 0x1067d30;
const RETURN_FALSE_CODE: &[u8] = &[0x32, 0xc0, 0xc3];
const VOICE_PERMISSION_EVERYBODY: u8 = 3;
const PARENTAL_CODE_PATCHES: &[ParentalCodePatch] = &[
    ParentalCodePatch {
        name: "voice chat permission",
        rva: 0x8dd526c,
        original: &[0x48, 0x89, 0x5c, 0x24, 0x08, 0x57, 0x48, 0x83, 0xec, 0x40],
        replacement: &[0xb0, VOICE_PERMISSION_EVERYBODY, 0xc3, 0x90, 0x90],
    },
    ParentalCodePatch {
        name: "text chat permission",
        rva: 0x958b6e8,
        original: &[0x48, 0x89, 0x5c, 0x24, 0x08, 0x57, 0x48, 0x83, 0xec, 0x40],
        replacement: &[0xb0, VOICE_PERMISSION_EVERYBODY, 0xc3, 0x90, 0x90],
    },
    ParentalCodePatch {
        name: "voice chat parental restriction",
        rva: 0x21d042c,
        original: &[0x40, 0x53, 0x48, 0x83, 0xec, 0x20, 0x48, 0x8b, 0xd9, 0xe8],
        replacement: &[0x32, 0xc0, 0xc3],
    },
    ParentalCodePatch {
        name: "runtime options bEnableContentControls=false",
        rva: 0x20462f1,
        original: &[0x41, 0xc6, 0x85, 0xec, 0x05, 0x00, 0x00, 0x01],
        replacement: &[0x41, 0xc6, 0x85, 0xec, 0x05, 0x00, 0x00, 0x00],
    },
    ParentalCodePatch {
        name: "runtime options bEnableSqueegee=false",
        rva: 0x204639d,
        original: &[0x41, 0xc6, 0x85, 0x60, 0x06, 0x00, 0x00, 0x01],
        replacement: &[0x41, 0xc6, 0x85, 0x60, 0x06, 0x00, 0x00, 0x00],
    },
    ParentalCodePatch {
        name: "kws disable voice chat locally",
        rva: 0x937cb6c,
        original: &[0x48, 0x89, 0x5c, 0x24, 0x08, 0x57, 0x48, 0x83, 0xec, 0x30],
        replacement: &[0xc3, 0x90, 0x90, 0x90, 0x90],
    },
    ParentalCodePatch {
        name: "vrr disable voice chat if not accepted",
        rva: 0xc6f4e50,
        original: &[0x48, 0x85, 0xd2, 0x0f, 0x84, 0xa9, 0x00, 0x00, 0x00, 0x48],
        replacement: &[0xc3, 0x90, 0x90],
    },
    ParentalCodePatch {
        name: "parental controls screen request",
        rva: 0xa38e600,
        original: &[0x0f, 0x84, 0x41, 0x01, 0x00, 0x00],
        replacement: &[0xe9, 0x42, 0x01, 0x00, 0x00, 0x90],
    },
    ParentalCodePatch {
        name: "parental controls setup screen",
        rva: 0xa7a10e0,
        original: &[0x48, 0x85, 0xc9, 0x0f, 0x84, 0x6d, 0x01, 0x00, 0x00],
        replacement: &[0xc3, 0x90, 0x90],
    },
    ParentalCodePatch {
        name: "text chat request rooms",
        rva: 0x261586c,
        original: &[0x0f, 0x85, 0x41, 0xea, 0x77, 0x02],
        replacement: &[0xe9, 0x42, 0xea, 0x77, 0x02, 0x90],
    },
    ParentalCodePatch {
        name: "text chat restricted check",
        rva: 0x4d942c1,
        original: &[0x74, 0x2f],
        replacement: &[0xeb, 0x2f],
    },
];
const UE5_ON_REP_EDIT_ACTOR_SIG: &[Option<u8>] = &[
    Some(0x40), Some(0x53), Some(0x48), Some(0x83), Some(0xec), Some(0x20),
    Some(0x48), Some(0x8b), Some(0x81), Some(0xf8), Some(0x13), Some(0x00), Some(0x00),
    Some(0x48), Some(0x8b), Some(0xd9), Some(0x48), Some(0x85), Some(0xc0),
];
const UE5_POSSESS_SIG: &[Option<u8>] = &[
    Some(0x48), Some(0x89), Some(0x5c), Some(0x24), Some(0x18),
    Some(0x55), Some(0x56), Some(0x57),
    Some(0x41), Some(0x54), Some(0x41), Some(0x55), Some(0x41), Some(0x56), Some(0x41), Some(0x57),
    Some(0x48), Some(0x8d), Some(0xac), Some(0x24), Some(0xf0), Some(0xf6), Some(0xff), Some(0xff),
];
const UE5_SET_HEALTH_SIG: &[Option<u8>] = &[
    Some(0x40), Some(0x53), Some(0x48), Some(0x83), Some(0xec), Some(0x70),
    Some(0x48), Some(0x8b), Some(0x99), Some(0x00), Some(0x13), Some(0x00), Some(0x00),
    Some(0x0f), Some(0x29), Some(0x74), Some(0x24), Some(0x60), Some(0x0f), Some(0x28), Some(0xf1),
];
const UE5_SET_SHIELD_SIG: &[Option<u8>] = &[
    Some(0x40), Some(0x53), Some(0x48), Some(0x83), Some(0xec), Some(0x70),
    Some(0x48), Some(0x8b), Some(0x99), Some(0x00), Some(0x13), Some(0x00), Some(0x00),
    Some(0x0f), Some(0x29), Some(0x74), Some(0x24), Some(0x60), Some(0x0f), Some(0x28), Some(0xf1),
    Some(0x48), Some(0x85), Some(0xdb), Some(0x74), Some(0x22),
];
const UE5_SET_ACTOR_ROT_SIG: &[Option<u8>] = &[
    Some(0x48), Some(0x83), Some(0xec), Some(0x68),
    Some(0x48), Some(0x8b), Some(0x89), Some(0x98), Some(0x01), Some(0x00), Some(0x00),
    Some(0x33), Some(0xc0), Some(0x0f), Some(0x28), Some(0x02),
];
const UE5_SET_ACTOR_LOC_SIG: &[Option<u8>] = &[
    Some(0x40), Some(0x53), Some(0x48), Some(0x81), Some(0xec), Some(0x70), Some(0x01), Some(0x00),
    Some(0x00), Some(0x48), Some(0x8b), Some(0x89), Some(0x98), Some(0x01), Some(0x00), Some(0x00),
    Some(0x49), Some(0x8b), Some(0xd9), Some(0x48), Some(0x85), Some(0xc9), Some(0x0f), Some(0x84),
];
const UE5_BEGIN_SKYDIVING_SIG: &[Option<u8>] = &[
    Some(0x40), Some(0x53), Some(0x48), Some(0x83), Some(0xec), Some(0x20), Some(0x33), Some(0xdb),
    Some(0x48), Some(0x8d), Some(0x05), None, None, None, None, Some(0x38),
    Some(0x1d), None, None, None, None, Some(0x41), Some(0xb0), Some(0x01),
    Some(0x48), Some(0x0f), Some(0x45), Some(0xc3), Some(0x48), Some(0x89), Some(0x44), Some(0x24),
    Some(0x30), Some(0x8a), Some(0x81), Some(0xa5), Some(0x1f), Some(0x00), Some(0x00), Some(0x41),
    Some(0x84), Some(0xc0),
];
const UE5_GET_COSMETIC_LOADOUT_SIG: &[Option<u8>] = &[
    Some(0x48), Some(0x8b), Some(0x81), Some(0x40), Some(0x1e), Some(0x00), Some(0x00),
    Some(0xc3),
];
const UE5_ON_REP_KILLS_SIG: &[Option<u8>] = &[
    Some(0x48), Some(0x89), Some(0x5c), Some(0x24), Some(0x10),
    Some(0x57), Some(0x48), Some(0x83), Some(0xec), Some(0x30),
    Some(0x80), Some(0x3d), None, None, None, None, Some(0x05),
    Some(0x48), Some(0x8b), Some(0xd9),
];
const UE5_ON_REP_WINNING_PS_SIG: &[Option<u8>] = &[
    Some(0x48), Some(0x89), Some(0x5c), Some(0x24), Some(0x10),
    Some(0x48), Some(0x89), Some(0x74), Some(0x24), Some(0x18),
    Some(0x55), Some(0x57), Some(0x41), Some(0x56),
    Some(0x48), Some(0x8b), Some(0xec), Some(0x48), Some(0x83), Some(0xec), Some(0x50),
];

const UE5_ON_REP_HERO_TYPE_SIG: &[Option<u8>] = &[
    Some(0x48), Some(0x8b), Some(0xc4),
    Some(0x48), Some(0x89), Some(0x58), Some(0x10),
    Some(0x48), Some(0x89), Some(0x70), Some(0x18),
    Some(0x48), Some(0x89), Some(0x78), Some(0x20),
    Some(0x55), Some(0x41), Some(0x54), Some(0x41), Some(0x55),
];
const UE5_ON_REP_CHAR_DATA_SIG: &[Option<u8>] = &[
    Some(0x48), Some(0x8b), Some(0xc4),
    Some(0x48), Some(0x89), Some(0x58), Some(0x10),
    Some(0x48), Some(0x89), Some(0x70), Some(0x18),
    Some(0x48), Some(0x89), Some(0x78), Some(0x20),
    Some(0x55), Some(0x41), Some(0x54), Some(0x41), Some(0x55),
];
const UE5_STATIC_LOAD_OBJ_SIG: &[Option<u8>] = &[
    Some(0x40), Some(0x55), Some(0x53), Some(0x56), Some(0x57),
    Some(0x41), Some(0x54), Some(0x41), Some(0x55), Some(0x41), Some(0x56), Some(0x41), Some(0x57),
    Some(0x48), Some(0x8d), Some(0xac), Some(0x24), Some(0x68), Some(0xed), Some(0xff),
];

const UE5_GET_GAMESTATE_SIG: &[Option<u8>] = &[
    Some(0x48), Some(0x83), Some(0xec), Some(0x28),
    Some(0xe8), None, None, None, None,
    Some(0x48), Some(0x8b), Some(0xc8),
    Some(0x33), Some(0xc0),
    Some(0x48), Some(0x85), Some(0xc9),
    Some(0x74), Some(0x05),
    Some(0xe8), None, None, None, None,
];

const UE5_GET_PLAYLIST_MGR_SIG: &[Option<u8>] = &[
    Some(0x48), Some(0x83), Some(0xec), Some(0x28),
    Some(0xe8), None, None, None, None,
    Some(0x48), Some(0x8b), Some(0x80), Some(0xd0), Some(0x01), Some(0x00), Some(0x00),
];
const UE5_FIND_PLAYLIST_SIG: &[Option<u8>] = &[
    Some(0x48), Some(0x89), Some(0x5c), Some(0x24), Some(0x18),
    Some(0x89), Some(0x54), Some(0x24), Some(0x10),
    Some(0x55), Some(0x56), Some(0x57),
    Some(0x48), Some(0x8b), Some(0xec), Some(0x48),
];
const UE5_ON_REP_PLAYLIST_SIG: &[Option<u8>] = &[
    Some(0x48), Some(0x89), Some(0x5c), Some(0x24), Some(0x08),
    Some(0x48), Some(0x89), Some(0x74), Some(0x24), Some(0x18),
    Some(0x48), Some(0x89), Some(0x7c), Some(0x24), Some(0x20),
    Some(0x55),
];

/// `AFortGameModeAthena::PostLogin(AFortGameModeAthena* this, APlayerController* NewPlayer)` in 28.01 (`rva 0x8515670`).
/// First 16 bytes are register spill + pushes (100% position-independent).
const UE5_POST_LOGIN: &[Option<u8>] = &[
    Some(0x48), Some(0x89), Some(0x5c), Some(0x24), Some(0x18),
    Some(0x55), Some(0x56), Some(0x57),
    Some(0x41), Some(0x54), Some(0x41), Some(0x55), Some(0x41), Some(0x56), Some(0x41), Some(0x57),
    Some(0x48), Some(0x8d), Some(0xac), Some(0x24), Some(0x20), Some(0xf8), Some(0xff), Some(0xff),
];

/// `AFortPlayerController::OnReadyToStartMatch(AFortPlayerController* this)` in 28.01 (`rva 0x20bb704`).
const UE5_PC_ON_READY_SIG: &[Option<u8>] = &[
    Some(0x48), Some(0x89), Some(0x5c), Some(0x24), Some(0x10),
    Some(0x48), Some(0x89), Some(0x74), Some(0x24), Some(0x18),
    Some(0x48), Some(0x89), Some(0x7c), Some(0x24), Some(0x20),
    Some(0x55), Some(0x41), Some(0x54), Some(0x41), Some(0x55), Some(0x41), Some(0x56), Some(0x41), Some(0x57),
];

extern "C" fn ue5_post_login_wrapper(gamemode: usize, pc: usize) {
    if pc != 0 && UE5_BROWSE_FIRED.load(Ordering::Relaxed) != 0 {
        UE5_PLAYER_CONTROLLER.store(pc, Ordering::Relaxed);
        super::log(&format!("modern build: PostLogin captured FortPlayerControllerAthena={pc:#x} (gm={gamemode:#x})"));
    }
    let real: extern "C" fn(usize, usize) =
        unsafe { std::mem::transmute(REAL_UE5_POST_LOGIN.load(Ordering::Relaxed)) };
    real(gamemode, pc)
}

/// `AGameMode::ReadyToStartMatch(AGameMode* this)` in 28.01 (`rva 0x1ff6c90`).
/// First 16 bytes are pure spills + register moves (stops cleanly before `mov edx, [rip+...]`).
const UE5_READY_TO_START: &[Option<u8>] = &[
    Some(0x48), Some(0x89), Some(0x5c), Some(0x24), Some(0x10),
    Some(0x57),
    Some(0x48), Some(0x83), Some(0xec), Some(0x20),
    Some(0x48), Some(0x8b), Some(0x01),
    Some(0x48), Some(0x8b), Some(0xf9),
    Some(0x8b), Some(0x15), None, None, None, None,
];

extern "C" fn ue5_ready_to_start_wrapper(gamemode: usize) -> u8 {
    let real: extern "C" fn(usize) -> u8 =
        unsafe { std::mem::transmute(REAL_UE5_READY_TO_START.load(Ordering::Relaxed)) };
    let res = real(gamemode);
    let ready_at = UE5_READY_AT_MS.load(Ordering::Relaxed);
    if res == 0 && ready_at != 0 && super::now_ms() >= ready_at {
        if UE5_READY_LOGGED.swap(1, Ordering::Relaxed) == 0 {
            let game = GAME.load(Ordering::Relaxed);
            let vt = super::read_u64(gamemode) as usize;
            let vt_rva = vt.wrapping_sub(game);
            let pc = UE5_PLAYER_CONTROLLER.load(Ordering::Relaxed);
            let on_ready = UE5_PC_ON_READY.load(Ordering::Relaxed);
            let get_gs = UE5_GET_GAMESTATE.load(Ordering::Relaxed);
            let gamestate = if get_gs != 0 {
                let f: extern "C" fn(usize) -> usize = unsafe { std::mem::transmute(get_gs) };
                f(gamemode)
            } else {
                0
            };
            let playlist_fname = (super::read_u64(gamemode + 0x3fc) & 0xffff_ffff) as u32;
            let get_mgr = UE5_GET_PLAYLIST_MGR.load(Ordering::Relaxed);
            let find_pl = UE5_FIND_PLAYLIST.load(Ordering::Relaxed);
            let on_rep_pl = UE5_ON_REP_PLAYLIST.load(Ordering::Relaxed);
            let mut playlist_obj = 0usize;
            if gamestate != 0 && playlist_fname != 0 && get_mgr != 0 && find_pl != 0 {
                let gm_mgr: extern "C" fn(usize) -> usize = unsafe { std::mem::transmute(get_mgr) };
                let lookup: extern "C" fn(usize, u32) -> usize = unsafe { std::mem::transmute(find_pl) };
                let mgr = gm_mgr(gamemode);
                if mgr != 0 {
                    playlist_obj = lookup(mgr, playlist_fname);
                }
            }
            super::log(&format!(
                "modern build: ReadyToStartMatch(gm={gamemode:#x}, gs={gamestate:#x}, vt_rva={vt_rva:#x}, pc={pc:#x}, pl_fname={playlist_fname:#x}, pl_obj={playlist_obj:#x})"
            ));
            if gamestate != 0 && playlist_obj == 0 {
                // Fallback to a cooked 28.01 playlist if a custom or ranked mnemonic is absent from local paks
                // so `OnRep_CurrentPlaylistInfo` always fires and the match never hangs on loading screen.
                let fallback_path = helios_fallback_playlist_asset_path(&helios_current_playlist());
                playlist_obj = static_load_ue5_object(fallback_path);
                if playlist_obj == 0 {
                    playlist_obj = static_load_ue5_object("/Game/Athena/Playlists/Playlist_DefaultSolo.Playlist_DefaultSolo");
                }
                super::log(&format!("modern build: ReadyToStartMatch missing playlist -> fallback {fallback_path} ({playlist_obj:#x})"));
            }
            if gamestate != 0 && playlist_obj != 0 {
                unsafe {
                    // Mark AFortGameModeAthena::bWorldIsReady (bit 0) and bTheaterDataIsReady (bit 1) at +0x55c.
                    let flags_ptr = (gamemode + 0x55c) as *mut u32;
                    std::ptr::write_volatile(flags_ptr, std::ptr::read_volatile(flags_ptr) | 0x3);
                    std::ptr::write_volatile((gamestate + 0x23a8) as *mut usize, playlist_obj);
                }
                if on_rep_pl != 0 {
                    let on_rep: extern "C" fn(usize) = unsafe { std::mem::transmute(on_rep_pl) };
                    on_rep(gamestate);
                    let loaded = super::read_bytes(gamestate + 0x1228, 1).first().copied().unwrap_or(0);
                    super::log(&format!(
                        "modern build: OnRep_CurrentPlaylistInfo(gs={gamestate:#x}) done; bPlaylistDataIsLoaded={loaded}"
                    ));
                }
            }
            if pc != 0 {
                unsafe {
                    // AFortPlayerController: bReadyToStartMatch (+0xa08 mask 0x20), bHasClientFinishedLoading (+0xac0), bHasServerFinishedLoading (+0xac1).
                    let pc_bits = (pc + 0xa08) as *mut u32;
                    std::ptr::write_volatile(pc_bits, std::ptr::read_volatile(pc_bits) | 0x20);
                    std::ptr::write_volatile((pc + 0xac0) as *mut u8, 1);
                    std::ptr::write_volatile((pc + 0xac1) as *mut u8, 1);
                }
            }
            if pc != 0 && on_ready != 0 {
                let f: extern "C" fn(usize) = unsafe { std::mem::transmute(on_ready) };
                f(pc);
            }
            UE5_HELIOS_GM.store(gamemode, Ordering::Relaxed);
            UE5_HELIOS_GS.store(gamestate, Ordering::Relaxed);
        }
        return 1;
    }
    res
}

const HELIOS_START_CLEARANCE: f64 = 120.0;
/// Dry grassy ridge near central Helios POI for main-island drop.
const HELIOS_MAIN_ISLAND_SPAWN: (f64, f64) = (17_408.0, 4_600.0);
const HELIOS_BUS_HEIGHT: f64 = 20_000.0;
const HELIOS_BUS_SPEED: f64 = 5_500.0;
const HELIOS_BUS_FROM: (f64, f64) = (-30_000.0, -150_000.0);
const HELIOS_BUS_TO: (f64, f64) = (0.0, 150_000.0);
const HELIOS_BUS_RIDE_OFFSET: f64 = 120.0;
const HELIOS_BUS_EXIT_OFFSET: f64 = -350.0;
const HELIOS_DROP_MIN_MS: usize = 1_500;
const HELIOS_DROP_TIMEOUT_MS: usize = 180_000;
const HELIOS_RESCUE_HEIGHT: f64 = -2_000.0;
const MOVE_NONE: u8 = 0;
const MOVE_WALKING: u8 = 1;
const MOVE_NAV_WALKING: u8 = 2;
const MOVE_FALLING: u8 = 3;
const MOVE_SWIMMING: u8 = 4;
const MOVE_FLYING: u8 = 5;
const HELIOS_BOT_RUN_SPEED: f64 = 480.0;
const HELIOS_WARMUP_RESPAWN_MS: u64 = 3_000;
const HELIOS_STORM_PHASE_MS: u64 = 120_000;
const HELIOS_BLITZ_STORM_PHASE_MS: u64 = 45_000;
const BLITZ_MATERIAL_CAP: i32 = 500;
const HELIOS_BOT_ROTATE_SPEED: f64 = 300.0;
const HELIOS_BOT_ROTATE_MARGIN_SECS: f64 = 20.0;
const HELIOS_STORM_PHASES: [(f64, f64, f32); 6] = [
    (110_000.0, 110_000.0, 0.0),
    (110_000.0, 65_000.0, 1.0),
    (65_000.0, 35_000.0, 2.0),
    (35_000.0, 15_000.0, 5.0),
    (15_000.0, 5_000.0, 8.0),
    (5_000.0, 0.0, 10.0),
];
const HELIOS_HEIGHTS: &[u8] = include_bytes!("../../deploy/site/play/heights-28.01.bin");
const HELIOS_BOSS_HOMES: [[f64; 2]; 5] = [
    [66_000.0, 10_000.0],
    [-48_000.0, -76_000.0],
    [5_000.0, 92_000.0],
    [-34_000.0, -12_000.0],
    [18_000.0, 34_000.0],
];
const HELIOS_BOSS_SPAWN_RANGE: f64 = 9_000.0;
const HELIOS_BOT_SPAWN_CLEARANCE: f64 = 180.0;
const HELIOS_BOT_GROUND_TOLERANCE: f64 = 3_000.0;
const HELIOS_BUS_LAST_DROP: f64 = 0.895;
const GAME_STATE_PHASE_LOGIC_CLASS: usize = 0x2670;
const COMPONENT_TICK_FLAGS: usize = 0x3a;
const TICK_CAN_EVER_TICK: u8 = 0x02;
const PAWN_HEALTH_SET: usize = 0x1300;
const PAWN_MOVEMENT_SET: usize = 0x1318;
const STAT_MAX_HEALTH: usize = 0x58;
const STAT_STRIDE: usize = 0x28;
const COPIED_STAT_SETS: [(usize, usize, usize); 2] = [(PAWN_HEALTH_SET, 0x30, 0x80), (PAWN_MOVEMENT_SET, 0x30, 0x2b0)];
const ADD_COMPONENT_RVA: usize = 0x1930d00;
const ADD_COMPONENT_CODE: &[u8] = &[
    0x48, 0x89, 0x5c, 0x24, 0x18, 0x55, 0x56, 0x57, 0x41, 0x54, 0x41, 0x55, 0x41, 0x56, 0x41, 0x57, 0x48, 0x8d, 0xac, 0x24,
    0x60, 0xf8, 0xff, 0xff, 0x48, 0x81, 0xec, 0xa0, 0x08, 0x00, 0x00,
];
const FINISH_COMPONENT_RVA: usize = 0x1930e4c;
const FINISH_COMPONENT_CODE: &[u8] = &[0x48, 0x85, 0xd2, 0x0f, 0x84, 0xbe, 0x00, 0x00, 0x00, 0x48, 0x8b, 0xc4, 0x48, 0x89, 0x58, 0x08];
const PHASE_LOGIC_SAFE_ZONE: usize = 0x298;
const PHASE_LOGIC_AIRCRAFTS: usize = 0x3b0;
const PHASE_LOGIC_PHASE: usize = 0x3dc;
const PHASE_LOGIC_STEP: usize = 0x3dd;
const PHASE_LOGIC_TIME_LEFT: usize = 0x60c;
const PHASE_LOGIC_WARMUP_START: usize = 0x3f0;
const PHASE_LOGIC_WARMUP_END: usize = 0x3f4;
const PHASE_LOGIC_AIRCRAFT_START: usize = 0x3f8;
const PHASE_LOGIC_SAFE_ZONES_START: usize = 0x408;
const GAME_PHASE_WARMUP: u8 = 2;
const GAME_PHASE_AIRCRAFT: u8 = 3;
const GAME_PHASE_SAFE_ZONES: u8 = 4;
const CIRCLE_CURRENT_PHASE: usize = 0x4e8;
const CIRCLE_PHASE_COUNT: usize = 0x4f4;
const AIRCRAFT_FLIGHT_INFO: usize = 0x338;
const AIRCRAFT_FLIGHT_TIMES: usize = 0x380;
const AIRCRAFT_DROP_START: usize = 0x388;
const AIRCRAFT_DROP_END: usize = 0x38c;
const GAME_STATE_MAP_ROUTES: usize = 0x1698;
const MAP_ROUTE_SIZE: usize = 0x48;
const MAP_ROUTE_VISIBLE: usize = 0x41;
const CREATE_MAP_CIRCLES_RVA: usize = 0x317f458;
const CREATE_MAP_CIRCLES_CODE: &[u8] = &[
    0x40, 0x53, 0x48, 0x83, 0xec, 0x20, 0x48, 0x8b, 0x91, 0xa0, 0x21, 0x00, 0x00, 0x4c, 0x8d, 0x89, 0xe0, 0x1a, 0x00, 0x00,
];
const FULL_MAP_CIRCLE_MATERIAL: usize = 0x1ac8;
const MAP_CIRCLE_MATERIAL_PATH: &str = "/Game/Athena/HUD/MiniMap/MiniMapCircle.MiniMapCircle";
const MAP_NEXT_CIRCLE_MATERIAL_PATH: &str = "/Game/Athena/HUD/MiniMap/MiniMapNextCircle.MiniMapNextCircle";
const PAWN_LOADOUT_READY: usize = 0x32c0;
const CONTROLLER_LOADOUT_READY: usize = 0x18d5;
const AIRCRAFT_COMPONENT_RVA: usize = 0x11bcda4;
const AIRCRAFT_COMPONENT_CODE: &[u8] = &[
    0x48, 0x89, 0x5c, 0x24, 0x10, 0x57, 0x48, 0x83, 0xec, 0x20, 0x48, 0x8b, 0x01, 0x48, 0x8b, 0xd9, 0x48, 0x8b, 0xb8, 0xe8,
    0x06, 0x00, 0x00, 0xe8,
];
const AIRCRAFT_FLIGHT_ELAPSED: usize = 0x398;
const BEGIN_ZIPLINING_RVA: usize = 0x9628b4c;
const BEGIN_ZIPLINING_CODE: &[u8] = &[
    0x48, 0x8b, 0xc4, 0x55, 0x53, 0x56, 0x57, 0x41, 0x54, 0x41, 0x55, 0x41, 0x56, 0x41, 0x57, 0x48, 0x8d, 0xa8, 0x38, 0xfe,
    0xff, 0xff,
];
const PAWN_MESH: usize = 0x318;
const PAWN_IS_ZIPLINING: usize = 0x2540;
const ZIPLINE_ENABLED: usize = 0xc30;
const ZIPLINE_SPLINE: usize = 0xc68;
const SPLINE_POINTS: usize = 0x570;
const SPLINE_POINT_STRIDE: usize = 0x58;
const ZIPLINE_REACH: f64 = 600.0;
const ZIPLINE_LOG_LIMIT: usize = 8;
const ASCENDER_HEIGHT: f64 = 6_000.0;
const FORCE_KILL_RVA: usize = 0x95fbaac;
const FORCE_KILL_CODE: &[u8] = &[
    0x48, 0x89, 0x5c, 0x24, 0x08, 0x48, 0x89, 0x74, 0x24, 0x18, 0x89, 0x54, 0x24, 0x10, 0x55, 0x57, 0x41, 0x56, 0x48, 0x8b,
    0xec, 0x48, 0x83, 0xec,
];
static UE5_PLAYER_ELIMINATED: AtomicU32 = AtomicU32::new(0);
const CONTROLLER_CURRENT_AIRCRAFT: usize = 0xc0;
const HUD_CLOCK_RVA: usize = 0x115184c;
const HUD_CLOCK_CODE: &[u8] = &[0x48, 0x8b, 0xc4, 0x48, 0x89, 0x58, 0x08, 0x48, 0x89, 0x70, 0x10, 0x55, 0x57, 0x41, 0x54, 0x41, 0x56, 0x41, 0x57, 0x48, 0x8d, 0x68, 0xa1, 0x48, 0x81, 0xec, 0xb0, 0x00, 0x00, 0x00];
const EXIT_AIRCRAFT_RVA: usize = 0x8a60470;
const EXIT_AIRCRAFT_CODE: &[u8] = &[0x48, 0x8b, 0xc4, 0x48, 0x89, 0x58, 0x10, 0x48, 0x89, 0x70, 0x18, 0x48, 0x89, 0x78, 0x20, 0x55, 0x41, 0x54, 0x41, 0x55, 0x41, 0x56, 0x41, 0x57, 0x48, 0x8d, 0xa8, 0x28, 0xf8, 0xff, 0xff];
const CIRCLE_PREVIOUS_RADIUS: usize = 0x298;
const CIRCLE_NEXT_RADIUS: usize = 0x29c;
const CIRCLE_NEXT_NEXT_RADIUS: usize = 0x2a0;
const CIRCLE_PREVIOUS_CENTER: usize = 0x2a8;
const CIRCLE_NEXT_CENTER: usize = 0x2c0;
const CIRCLE_NEXT_NEXT_CENTER: usize = 0x2d8;
const CIRCLE_SHRINK_START: usize = 0x4f8;
const CIRCLE_SHRINK_FINISH: usize = 0x4fc;
const CIRCLE_RADIUS: usize = 0x500;
const ON_REP_GAME_PHASE_RVA: usize = 0x169ef1c;
const ON_REP_GAME_PHASE_CODE: &[u8] = &[
    0x48, 0x8b, 0xc4, 0x48, 0x89, 0x58, 0x10, 0x48, 0x89, 0x70, 0x18, 0x48, 0x89, 0x78, 0x20, 0x55, 0x41, 0x54, 0x41, 0x55,
    0x41, 0x56, 0x41, 0x57, 0x48, 0x8d, 0xa8, 0x08, 0xfe, 0xff, 0xff, 0x48, 0x81, 0xec, 0xd0, 0x02, 0x00, 0x00,
];
const ON_REP_WARMUP_END_RVA: usize = 0x35576a4;
const ON_REP_WARMUP_END_CODE: &[u8] = &[
    0x48, 0x89, 0x5c, 0x24, 0x18, 0x48, 0x89, 0x74, 0x24, 0x20, 0x55, 0x57, 0x41, 0x56, 0x48, 0x8d, 0xac, 0x24, 0x70, 0xf7,
    0xff, 0xff, 0x48, 0x81, 0xec, 0x90, 0x09, 0x00, 0x00,
];
const ON_REP_SAFE_ZONE_RVA: usize = 0x290eae4;
const ON_REP_SAFE_ZONE_CODE: &[u8] = &[
    0x33, 0xc0, 0x48, 0x39, 0x42, 0x20, 0x0f, 0x95, 0xc0, 0x48, 0x01, 0x42, 0x20, 0xe9, 0x1a, 0xfe, 0xff, 0xff,
];
const HELIOS_WARMUP_ROAM_RADIUS: f64 = 1_400.0;
const HELIOS_WARMUP_LEG_MS: u64 = 2_600;
const HELIOS_WARMUP_DANCE_MS: u64 = 3_000;
const HELIOS_WARMUP_FIRST_TEAM: u8 = 4;
const HELIOS_STAGE_STARTER: u32 = 1;
const HELIOS_STAGE_MATCH: u32 = 2;
const HELIOS_STAGE_BUS: u32 = 3;
const HELIOS_STAGE_DROP: u32 = 4;

// The hosted-services bot path is still local gameplay; leave its prior
// timing alone. True shared EU readiness is decided by the game server,
// not by turning this timer into a player-count substitute.
fn helios_warmup_policy_ms(host: &str, embedded_offline: bool, warmup: Option<&str>, spawn: Option<&str>) -> usize {
    if spawn.is_some_and(|value| !value.trim().is_empty()) {
        return 0;
    }
    let loopback = host.eq_ignore_ascii_case("127.0.0.1") || host.eq_ignore_ascii_case("localhost");
    let default = if embedded_offline && loopback { 5 } else { 60 };
    warmup.and_then(|s| s.trim().parse::<usize>().ok()).unwrap_or(default).min(60) * 1000
}

fn helios_warmup_duration_ms() -> usize {
    let warmup = std::env::var("RETRORA_2801_WARMUP_SECS").ok();
    let spawn = std::env::var("RETRORA_2801_SPAWN").ok();
    helios_warmup_policy_ms(
        &services_host(),
        std::env::var("RETRORA_EMBEDDED_OFFLINE").as_deref() == Ok("1"),
        warmup.as_deref(),
        spawn.as_deref(),
    )
}

fn helios_initial_stage(warmup_ms: usize) -> u32 {
    if warmup_ms > 0 { HELIOS_STAGE_STARTER } else { HELIOS_STAGE_MATCH }
}

fn helios_stage_after_warmup(warmup_ms: usize) -> u32 {
    if warmup_ms > 0 { HELIOS_STAGE_BUS } else { HELIOS_STAGE_MATCH }
}

fn helios_prematch_stage(stage: u32) -> bool {
    stage == HELIOS_STAGE_STARTER || stage == HELIOS_STAGE_BUS || stage == HELIOS_STAGE_DROP
}

fn helios_loadout_kind(stage: u32, warmup_ms: usize, zero_build: bool) -> u32 {
    let effective = if stage == 0 {
        helios_initial_stage(warmup_ms)
    } else {
        stage
    };
    if helios_prematch_stage(effective) {
        1
    } else if zero_build {
        3
    } else {
        2
    }
}

fn helios_should_mark_eliminated(stage: u32, elapsed_since_match_start_ms: u64, player_hp: f32) -> bool {
    if stage != HELIOS_STAGE_MATCH || elapsed_since_match_start_ms < 3_000 {
        return false;
    }
    player_hp <= 0.5 || !player_hp.is_finite()
}

fn helios_bus_length() -> f64 {
    let (from, to) = helios_bus_route();
    let dx = to.0 - from.0;
    let dy = to.1 - from.1;
    (dx * dx + dy * dy).sqrt()
}

fn helios_bus_duration_ms() -> usize {
    ((helios_bus_length() / HELIOS_BUS_SPEED) * 1000.0).round() as usize
}

fn helios_bus_progress(elapsed_ms: usize) -> f64 {
    let duration = helios_bus_duration_ms().max(1) as f64;
    (elapsed_ms as f64 / duration).clamp(0.0, 1.0)
}

fn helios_starter_spawn() -> [f64; 3] {
    let [x, y, z] = WARMUP_STARTS[super::now_ms() % WARMUP_STARTS.len()];
    [x, y, z + HELIOS_START_CLEARANCE]
}

fn helios_nearest_starts(at: [f64; 3], count: usize) -> Vec<[f64; 3]> {
    let distance = |start: &[f64; 3]| (start[0] - at[0]).hypot(start[1] - at[1]);
    let mut starts: Vec<_> = WARMUP_STARTS.iter().copied().filter(|start| distance(start) > 150.0).collect();
    starts.sort_by(|a, b| distance(a).total_cmp(&distance(b)));
    starts.truncate(count);
    starts
}

fn ue5_bus_flight_ms(bus: usize) -> Option<usize> {
    if !ue5_is_object_alive(bus) {
        return None;
    }
    let seconds = f32::from_le_bytes(super::read_bytes(bus + AIRCRAFT_FLIGHT_ELAPSED, 4).try_into().ok()?);
    (seconds.is_finite() && seconds > 0.0).then(|| (seconds as f64 * 1_000.0) as usize)
}

fn helios_bus_elapsed_ms(now: usize) -> usize {
    ue5_bus_flight_ms(UE5_BUS_ACTOR.load(Ordering::Relaxed))
        .unwrap_or_else(|| now.saturating_sub(UE5_BUS_START_MS.load(Ordering::Relaxed)))
}

const CONTROLLER_THANK_BUS_DRIVER: usize = 0x2bb8;
const PLAYER_STATE_THANKED: usize = 0x124d;

type BusRoute = ((f64, f64), (f64, f64));

static HELIOS_BUS_ROUTE: std::sync::Mutex<BusRoute> = std::sync::Mutex::new((HELIOS_BUS_FROM, HELIOS_BUS_TO));

fn helios_bus_route() -> BusRoute {
    HELIOS_BUS_ROUTE.lock().map(|route| *route).unwrap_or((HELIOS_BUS_FROM, HELIOS_BUS_TO))
}

fn bus_route_point((from, to): BusRoute, progress: f64) -> [f64; 3] {
    let t = progress.clamp(0.0, 1.0);
    [from.0 + (to.0 - from.0) * t, from.1 + (to.1 - from.1) * t, HELIOS_BUS_HEIGHT]
}

static HELIOS_BUS_LAST: std::sync::Mutex<f64> = std::sync::Mutex::new(HELIOS_BUS_LAST_DROP);

fn helios_bus_last_drop() -> f64 {
    HELIOS_BUS_LAST.lock().map(|last| *last).unwrap_or(HELIOS_BUS_LAST_DROP)
}

fn bus_point_is_inland(route: BusRoute, progress: f64) -> bool {
    let [x, y, _] = bus_route_point(route, progress);
    [(0.0, 0.0), (6_000.0, 0.0), (-6_000.0, 0.0), (0.0, 6_000.0), (0.0, -6_000.0)]
        .iter()
        .all(|(dx, dy)| helios_ground(x + dx, y + dy).is_some())
}

fn bus_route_last_drop(route: BusRoute) -> Option<f64> {
    (120..=400).rev().map(|step| step as f64 / 400.0).find(|progress| bus_point_is_inland(route, *progress))
}

fn store_helios_bus_route(route: BusRoute, last_drop: f64) {
    if let Ok(mut slot) = HELIOS_BUS_ROUTE.lock() {
        *slot = route;
    }
    if let Ok(mut slot) = HELIOS_BUS_LAST.lock() {
        *slot = last_drop;
    }
}

fn accepted_vps_route(bus: &HeliosVpsBus) -> Option<(BusRoute, f64)> {
    let last_drop = bus_route_last_drop(bus.route).filter(|_| bus_route_is_safe(bus.route))?;
    Some((bus.route, last_drop.min(bus.last_drop)))
}

fn apply_helios_vps_route(gs: usize, now: usize, warmup_ms: usize) {
    static HANDLED_MATCH: std::sync::Mutex<String> = std::sync::Mutex::new(String::new());
    let Some(feed) = helios_vps_feed_now() else { return };
    let Some(bus) = feed.bus else { return };
    let logic = ue5_phase_logic(gs);
    let server_now = ue5_server_time(gs);
    if feed.match_id.is_empty() || logic == 0 || !server_now.is_finite() || server_now <= 0.0 || bus.leaves_at_ms <= now {
        return;
    }
    let Ok(mut handled) = HANDLED_MATCH.lock() else { return };
    if *handled == feed.match_id {
        return;
    }
    *handled = feed.match_id;
    let Some((route, last_drop)) = accepted_vps_route(&bus) else {
        super::log("modern build: shared Battle Bus route is not safe on this island; keeping the local route");
        return;
    };
    store_helios_bus_route(route, last_drop);
    UE5_WARMUP_START_MS.store(bus.leaves_at_ms.saturating_sub(warmup_ms), Ordering::Relaxed);
    let remaining = (bus.leaves_at_ms - now) as f64 / 1_000.0;
    ue5_write_f32(logic + PHASE_LOGIC_WARMUP_END, (server_now + remaining) as f32);
    ue5_run_notify(ue5_code_at(ON_REP_WARMUP_END_RVA, ON_REP_WARMUP_END_CODE), logic);
    ue5_show_bus_route_on_map(gs);
    super::log(&format!("modern build: Battle Bus route shared by VPS, leaves in {remaining:.0}s, last drop {:.1}%", last_drop * 100.0));
}

fn bus_route_is_safe(route: BusRoute) -> bool {
    bus_point_is_inland(route, HELIOS_BUS_FIRST_DROP)
        && bus_route_last_drop(route).is_some()
        && (0..=200).all(|step| {
            let [x, y, z] = bus_route_point(route, step as f64 / 200.0);
            helios_ground(x, y).is_none_or(|ground| ground < z + HELIOS_BUS_EXIT_OFFSET)
        })
}

fn choose_bus_route(seed: u64) -> BusRoute {
    let mut state = seed | 1;
    let mut roll = || {
        state ^= state << 13;
        state ^= state >> 7;
        state ^= state << 17;
        (state >> 11) as f64 / (1u64 << 53) as f64
    };
    for _ in 0..60 {
        let (sin, cos) = (roll() * std::f64::consts::TAU).sin_cos();
        let offset = (roll() - 0.5) * 80_000.0;
        let middle = (-15_000.0 - sin * offset, cos * offset);
        for half_length in [150_000.0, 140_000.0, 130_000.0, 120_000.0, 110_000.0, 100_000.0] {
            let from = (middle.0 - cos * half_length, middle.1 - sin * half_length);
            let to = (middle.0 + cos * half_length, middle.1 + sin * half_length);
            if bus_route_is_safe((from, to)) {
                return (from, to);
            }
        }
    }
    (HELIOS_BUS_FROM, HELIOS_BUS_TO)
}

fn pick_helios_bus_route() {
    let seed = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|elapsed| elapsed.as_nanos() as u64)
        .unwrap_or(1);
    let route = choose_bus_route(seed.wrapping_mul(0x9e37_79b9_7f4a_7c15));
    let last_drop = bus_route_last_drop(route).unwrap_or(HELIOS_BUS_LAST_DROP);
    store_helios_bus_route(route, last_drop);
    super::log(&format!("modern build: Battle Bus route {:.0?} -> {:.0?}, last drop {:.1}%", route.0, route.1, last_drop * 100.0));
}

fn helios_bus_position(progress: f64) -> [f64; 3] {
    bus_route_point(helios_bus_route(), progress)
}

fn helios_bus_yaw() -> f64 {
    let (from, to) = helios_bus_route();
    (to.1 - from.1).atan2(to.0 - from.0).to_degrees()
}

fn helios_bus_can_jump(elapsed_ms: usize, jump_down: bool) -> bool {
    jump_down && helios_bus_progress(elapsed_ms) >= HELIOS_BUS_FIRST_DROP
}

fn helios_drop_finished(movement_mode: u8, elapsed_ms: usize) -> bool {
    let on_ground = matches!(movement_mode, MOVE_WALKING | MOVE_NAV_WALKING | MOVE_SWIMMING);
    (on_ground && elapsed_ms >= HELIOS_DROP_MIN_MS) || elapsed_ms >= HELIOS_DROP_TIMEOUT_MS
}

const HELIOS_LANDING_CLEARANCE: f64 = 200.0;
const HELIOS_BUS_FIRST_DROP: f64 = 0.125;
const HELIOS_UNKNOWN_GROUND: f64 = 6_000.0;

fn helios_bus_landing(progress: f64) -> [f64; 3] {
    let [x, y, _] = helios_bus_position(progress.clamp(HELIOS_BUS_FIRST_DROP, helios_bus_last_drop()));
    let ground = [(0.0, 0.0), (500.0, 0.0), (-500.0, 0.0), (0.0, 500.0), (0.0, -500.0)]
        .into_iter()
        .filter_map(|(dx, dy)| helios_ground(x + dx, y + dy))
        .reduce(f64::max)
        .unwrap_or(HELIOS_UNKNOWN_GROUND);
    [x, y, ground + HELIOS_LANDING_CLEARANCE]
}

fn helios_playlist_is_zero_build(playlist: &str) -> bool {
    let lower = playlist.to_ascii_lowercase();
    lower.contains("nobuild")
        || lower.contains("no_build")
        || lower.contains("no-build")
        || lower.contains("zerobuild")
        || lower.contains("zero_build")
        || lower.contains("zero-build")
        || lower.contains("shatterpoint_zb")
        || lower.ends_with("_zb")
        || lower.contains("toss")
}

fn helios_playlist_is_non_athena_mode(playlist: &str) -> bool {
    let lower = playlist.to_ascii_lowercase();
    lower.contains("delmar")
        || lower.contains("pilgrim")
        || lower.contains("fmclub")
        || lower.contains("sparks")
        || lower.contains("juno")
        || lower.contains("lego")
}

fn helios_playlist_is_creative(playlist: &str) -> bool {
    let lower = playlist.to_ascii_lowercase();
    lower.contains("playgroundv2") || lower.contains("creative") || lower.contains("boxfight")
}

fn helios_playlist_is_boxfight(playlist: &str) -> bool {
    playlist.to_ascii_lowercase().contains("boxfight")
}

fn helios_playlist_is_toss(playlist: &str) -> bool {
    playlist.to_ascii_lowercase().contains("toss")
}

fn helios_playlist_is_team_rumble(playlist: &str) -> bool {
    let lower = playlist.to_ascii_lowercase();
    lower.contains("respawn") || lower.contains("rumble")
}

fn helios_playlist_is_blitz(playlist: &str) -> bool {
    let lower = playlist.to_ascii_lowercase();
    lower.contains("shatterpoint") || lower.contains("blitz")
}

fn helios_team_rumble_active() -> bool {
    helios_playlist_is_team_rumble(&helios_current_playlist())
}

fn helios_blitz_active() -> bool {
    helios_playlist_is_blitz(&helios_current_playlist())
}

fn helios_real_creative_active() -> bool {
    let pl = helios_current_playlist();
    helios_playlist_is_creative(&pl) && !helios_playlist_is_boxfight(&pl)
}

fn helios_fallback_playlist_asset_path(playlist: &str) -> &'static str {
    let lower = playlist.to_ascii_lowercase();
    if helios_playlist_is_creative(&lower) {
        "/Game/Athena/Playlists/Creative/Playlist_PlaygroundV2.Playlist_PlaygroundV2"
    } else if helios_playlist_is_team_rumble(&lower) {
        "/Rumble/Playlists/Playlist_Respawn_24.Playlist_Respawn_24"
    } else if helios_playlist_is_toss(&lower) {
        if lower.contains("solo") {
            "/Game/Athena/Playlists/Toss/Playlist_Toss_Solo.Playlist_Toss_Solo"
        } else if lower.contains("duo") {
            "/Game/Athena/Playlists/Toss/Playlist_Toss_Duos.Playlist_Toss_Duos"
        } else if lower.contains("trio") {
            "/Game/Athena/Playlists/Toss/Playlist_Toss_Trios.Playlist_Toss_Trios"
        } else {
            "/Game/Athena/Playlists/Toss/Playlist_Toss_Squads.Playlist_Toss_Squads"
        }
    } else if helios_playlist_is_zero_build(&lower) {
        if lower.contains("duo") {
            "/Game/Athena/Playlists/NoBuildBR/Playlist_NoBuildBR_Duo.Playlist_NoBuildBR_Duo"
        } else if lower.contains("trio") {
            "/Game/Athena/Playlists/NoBuildBR/Playlist_NoBuildBR_Trio.Playlist_NoBuildBR_Trio"
        } else if lower.contains("squad") {
            "/Game/Athena/Playlists/NoBuildBR/Playlist_NoBuildBR_Squad.Playlist_NoBuildBR_Squad"
        } else {
            "/Game/Athena/Playlists/NoBuildBR/Playlist_NoBuildBR_Solo.Playlist_NoBuildBR_Solo"
        }
    } else if lower.contains("duo") {
        "/Game/Athena/Playlists/Playlist_DefaultDuo.Playlist_DefaultDuo"
    } else if lower.contains("trio") {
        "/Game/Athena/Playlists/Playlist_Trios.Playlist_Trios"
    } else if lower.contains("squad") {
        "/Game/Athena/Playlists/Playlist_DefaultSquad.Playlist_DefaultSquad"
    } else {
        "/Game/Athena/Playlists/Playlist_DefaultSolo.Playlist_DefaultSolo"
    }
}

fn helios_current_playlist() -> String {
    UE5_HELIOS_PLAYLIST
        .lock()
        .ok()
        .map(|g| g.clone())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "Playlist_DefaultSolo".to_string())
}

fn helios_zero_build_active() -> bool {
    helios_playlist_is_zero_build(&helios_current_playlist())
}

const HELIOS_CREATIVE_ISLAND_Z: f64 = 1_024.0;
const HELIOS_CREATIVE_ISLAND_SPAWN: [f64; 3] = [0.0, 0.0, HELIOS_CREATIVE_ISLAND_Z + 180.0];

fn helios_creative_spawn(attempt: usize) -> [f64; 3] {
    if helios_playlist_is_boxfight(&helios_current_playlist()) {
        return HELIOS_BUILDFIGHT_SPAWN;
    }
    // Real Creative Island (`Creative_NoApollo_Terrain`) spawns directly onto our solid grid-aligned
    // Creative Sandbox Island at (0, 0, 1024) so the player never falls into water or gets stuck in Hub portals.
    if attempt == 0 {
        HELIOS_CREATIVE_ISLAND_SPAWN
    } else {
        [0.0, 0.0, HELIOS_CREATIVE_ISLAND_Z + 130.0]
    }
}

const HELIOS_BUILDFIGHT_CENTER: [f64; 3] = [17_408.0, 4_608.0, 18_432.0];
const HELIOS_BUILDFIGHT_SPAWN: [f64; 3] = [17_408.0 + 256.0, 4_608.0 - 1_024.0, 18_432.0 + 130.0];
const HELIOS_BUILDFIGHT_OPPONENT_SPAWN: [f64; 3] = [17_408.0 + 256.0, 4_608.0 + 1_024.0, 18_432.0 + 130.0];
static UE5_CREATIVE_ISLAND_BUILT: AtomicU32 = AtomicU32::new(0);
static UE5_CREATIVE_LOOT_SPAWNED: AtomicU32 = AtomicU32::new(0);
static UE5_BUILDFIGHT_BUILT: AtomicU32 = AtomicU32::new(0);
static UE5_BUILDFIGHT_LOOT_SPAWNED: AtomicU32 = AtomicU32::new(0);
static UE5_BUILDFIGHT_ROUNDS_WON: AtomicU32 = AtomicU32::new(0);
static UE5_BUILDFIGHT_RESET_AT_MS: AtomicUsize = AtomicUsize::new(0);
static UE5_CREATIVE_FLYING: AtomicU32 = AtomicU32::new(0);
static UE5_CREATIVE_SPACE_LAST_MS: AtomicUsize = AtomicUsize::new(0);
static UE5_CREATIVE_SPACE_HELD: AtomicU32 = AtomicU32::new(0);
static UE5_CREATIVE_LAST_PAD_MS: AtomicUsize = AtomicUsize::new(0);
static UE5_CREATIVE_LAST_RIFT_MS: AtomicUsize = AtomicUsize::new(0);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum CreativeButtonAction {
    ResetBuilds,
    RestockWeapons,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum CreativeRiftDest {
    ToBuildFight,
    ToCreativeHub,
}

static UE5_CREATIVE_TEMP_BUILDS: std::sync::Mutex<Vec<usize>> = std::sync::Mutex::new(Vec::new());
static UE5_CREATIVE_BUTTONS: std::sync::Mutex<Vec<(usize, CreativeButtonAction)>> = std::sync::Mutex::new(Vec::new());
static UE5_CREATIVE_LAUNCHPADS: std::sync::Mutex<Vec<[f64; 3]>> = std::sync::Mutex::new(Vec::new());
static UE5_CREATIVE_RIFTS: std::sync::Mutex<Vec<([f64; 3], CreativeRiftDest)>> = std::sync::Mutex::new(Vec::new());

fn track_creative_temp_build(actor: usize) {
    if actor <= 0x10000 || !helios_creative_active() {
        return;
    }
    if let Ok(mut list) = UE5_CREATIVE_TEMP_BUILDS.lock() {
        if list.len() < 1024 && !list.contains(&actor) {
            list.push(actor);
        }
    }
}

fn replace_creative_temp_build(old_actor: usize, new_actor: usize) {
    if !helios_creative_active() {
        return;
    }
    if let Ok(mut list) = UE5_CREATIVE_TEMP_BUILDS.lock() {
        list.retain(|&a| a != old_actor);
        if new_actor > 0x10000 && list.len() < 1024 {
            list.push(new_actor);
        }
    }
}

fn destroy_creative_temp_builds() -> usize {
    let actors: Vec<usize> = UE5_CREATIVE_TEMP_BUILDS
        .lock()
        .ok()
        .map(|mut list| std::mem::take(&mut *list))
        .unwrap_or_default();
    let mut removed = 0usize;
    for actor in actors {
        if !ue5_is_object_alive(actor) {
            continue;
        }
        let vt = super::read_u64(actor) as usize;
        let destroy_fn = if vt > 0x10000 { super::read_u64(vt + 0x360) as usize } else { 0 };
        if destroy_fn > 0x10000 {
            let f: extern "C" fn(usize) = unsafe { std::mem::transmute(destroy_fn) };
            f(actor);
            removed += 1;
        }
    }
    if removed > 0 {
        super::log(&format!("modern build: cleared {removed} player/bot Creative builds"));
    }
    removed
}

fn ue5_refill_creative_ammo(pc: usize, cap: i32) {
    let mut changed = false;
    for guid in [0x2801_0018u32, 0x2801_0019u32, 0x2801_001au32, 0x2801_001bu32] {
        if ue5_add_item_count(pc, guid, cap, cap) >= 0 {
            changed = true;
        }
    }
    if changed {
        ue5_refresh_inventory(pc, super::read_u64(pc + 0x1cc0), super::read_u64(pc + 0x19c0));
    }
}

fn spawn_arena_building(pc: usize, cls: usize, loc: [f64; 3], yaw_deg: f64, player_placed: bool) -> usize {
    let begin_spawn = UE5_BEGIN_DEFERRED_SPAWN.load(Ordering::Relaxed);
    let finish_spawn = UE5_FINISH_SPAWNING_ACTOR.load(Ordering::Relaxed);
    if pc <= 0x10000 || cls <= 0x10000 || begin_spawn == 0 || finish_spawn == 0 {
        return 0;
    }
    let half = (yaw_deg * 0.5).to_radians();
    let xform = FTransformBuild {
        rot: [0.0, 0.0, half.sin(), half.cos()],
        trans: [loc[0], loc[1], loc[2], 0.0],
        scale: [1.0, 1.0, 1.0, 0.0],
    };
    let begin_fn: extern "C" fn(usize, *const usize, *const FTransformBuild, u8, usize, u8) -> usize =
        unsafe { std::mem::transmute(begin_spawn) };
    let finish_fn: extern "C" fn(usize, *const FTransformBuild, u8) -> usize =
        unsafe { std::mem::transmute(finish_spawn) };
    let spawned = begin_fn(pc, &cls, &xform, 1, 0, 0);
    if spawned <= 0x10000 {
        return 0;
    }
    unsafe {
        std::ptr::write_volatile((spawned + 0x14c) as *mut u8, 3);
        // Mark arena pieces structurally supported before FinishSpawningActor so floating 1v1/Creative
        // platforms never collapse on the first ABuildingStructuralSupportSystem tick.
        let sup = (spawned + 0x7ca) as *mut u8;
        std::ptr::write_volatile(sup, std::ptr::read_volatile(sup) | 0x10);
    }
    let actor = finish_fn(spawned, &xform, 0);
    if actor <= 0x10000 {
        return 0;
    }
    unsafe {
        std::ptr::write_volatile((actor + 0x4c7) as *mut u8, 2);
        let sup = (actor + 0x7ca) as *mut u8;
        std::ptr::write_volatile(sup, std::ptr::read_volatile(sup) | 0x10);
        let placed = (actor + 0x4be) as *mut u8;
        let v = std::ptr::read_volatile(placed);
        std::ptr::write_volatile(placed, if player_placed { v | 0x40 } else { v & !0x40 });
    }
    let actor_vt = super::read_u64(actor) as usize;
    let init_fn = if actor_vt > 0x10000 {
        super::read_u64(actor_vt + 0x980) as usize
    } else {
        0
    };
    if init_fn > 0x10000 {
        let f: extern "C" fn(usize, usize, usize, u8, usize, u8) =
            unsafe { std::mem::transmute(init_fn) };
        // Pass bUsePlayerBuildAnimations = 0 so arena collision is solid immediately on spawn.
        f(actor, 0, pc, 0, 0, 0);
    }
    unsafe {
        let sup = (actor + 0x7ca) as *mut u8;
        std::ptr::write_volatile(sup, std::ptr::read_volatile(sup) | 0x10);
        let placed = (actor + 0x4be) as *mut u8;
        let v = std::ptr::read_volatile(placed);
        std::ptr::write_volatile(placed, if player_placed { v | 0x40 } else { v & !0x40 });
    }
    actor
}

fn spawn_creative_prop(pc: usize, cls: usize, loc: [f64; 3], yaw_deg: f64) -> usize {
    let begin_spawn = UE5_BEGIN_DEFERRED_SPAWN.load(Ordering::Relaxed);
    let finish_spawn = UE5_FINISH_SPAWNING_ACTOR.load(Ordering::Relaxed);
    if pc <= 0x10000 || cls <= 0x10000 || begin_spawn == 0 || finish_spawn == 0 {
        return 0;
    }
    let half = (yaw_deg * 0.5).to_radians();
    let xform = FTransformBuild {
        rot: [0.0, 0.0, half.sin(), half.cos()],
        trans: [loc[0], loc[1], loc[2], 0.0],
        scale: [1.0, 1.0, 1.0, 0.0],
    };
    let begin_fn: extern "C" fn(usize, *const usize, *const FTransformBuild, u8, usize, u8) -> usize =
        unsafe { std::mem::transmute(begin_spawn) };
    let finish_fn: extern "C" fn(usize, *const FTransformBuild, u8) -> usize =
        unsafe { std::mem::transmute(finish_spawn) };
    let spawned = begin_fn(pc, &cls, &xform, 1, 0, 0);
    if spawned <= 0x10000 {
        return 0;
    }
    unsafe {
        std::ptr::write_volatile((spawned + 0x14c) as *mut u8, 3);
    }
    finish_fn(spawned, &xform, 0)
}

fn load_first_ue5_class(paths: &[&str]) -> usize {
    for path in paths {
        let loaded = static_load_ue5_object(path);
        if loaded > 0x10000 {
            return loaded;
        }
    }
    0
}

fn pick_buildfight_classes(gs: usize) -> (usize, usize, usize) {
    // Prefer verified 28.01 cooked Creative dark metallic / glass arena pieces (Obstacle Course / Glass / MilitaryBase)
    // over matte tan GrayBox blockout pieces, before falling back to Battle Royale metal (`PBWA_M1_*`).
    let mut floor = load_first_ue5_class(&[
        "/Game/Building/ActorBlueprints/ObstacleCourse/Floors/Obstacle_Course_Floor_01.Obstacle_Course_Floor_01_C",
        "/Game/Creative/Sets/Glass/BuildingPieces/CP_Glass_Floor.CP_Glass_Floor_C",
        "/Game/Creative/Sets/MilitaryBase/BuildingPieces/MilitaryBase_Floor_Base.MilitaryBase_Floor_Base_C",
    ]);
    let mut stair = load_first_ue5_class(&[
        "/Game/Creative/Sets/Glass/BuildingPieces/CP_Glass_Stair_W.CP_Glass_Stair_W_C",
        "/Game/Building/ActorBlueprints/ObstacleCourse/Stair/Obstacle_Course_Stairs_01.Obstacle_Course_Stairs_01_C",
        "/Game/Building/ActorBlueprints/ObstacleCourse/Roof/Obstacle_Course_RoofS.Obstacle_Course_RoofS_C",
    ]);
    let mut wall = load_first_ue5_class(&[
        "/Game/Creative/Sets/Glass/BuildingPieces/CP_Glass_Solid_Wall.CP_Glass_Solid_Wall_C",
        "/Game/Building/ActorBlueprints/ObstacleCourse/Walls/Obstacle_Course_Solid.Obstacle_Course_Solid_C",
        "/Game/Creative/Sets/MilitaryBase/BuildingPieces/MilitaryBase_SolidWall_01a.MilitaryBase_SolidWall_01a_C",
    ]);
    let classes_ptr = super::read_u64(gs + 0xe20) as usize;
    let classes_num = (super::read_u64(gs + 0xe28) & 0xffff_ffff) as usize;
    let mut metal_floor = 0usize;
    let mut any_floor = 0usize;
    let mut metal_stair = 0usize;
    let mut any_stair = 0usize;
    let mut metal_wall = 0usize;
    let mut any_wall = 0usize;
    if classes_ptr > 0x10000 && classes_num > 0 {
        for i in 0..classes_num.min(64) {
            let cls = super::read_u64(classes_ptr + i * 8) as usize;
            if cls <= 0x10000 {
                continue;
            }
            let name = super::object_name(cls).to_ascii_lowercase();
            let is_metal = name.contains("_m1_") || name.contains("metal");
            if name.contains("floor") {
                if any_floor == 0 { any_floor = cls; }
                if is_metal && metal_floor == 0 { metal_floor = cls; }
            } else if name.contains("stair") {
                if any_stair == 0 { any_stair = cls; }
                if is_metal && metal_stair == 0 { metal_stair = cls; }
            } else if name.contains("solid") || name.contains("wall") {
                if any_wall == 0 { any_wall = cls; }
                if is_metal && metal_wall == 0 { metal_wall = cls; }
            }
        }
    }
    if floor == 0 { floor = if metal_floor != 0 { metal_floor } else { any_floor }; }
    if stair == 0 { stair = if metal_stair != 0 { metal_stair } else { any_stair }; }
    if wall == 0 { wall = if metal_wall != 0 { metal_wall } else { any_wall }; }
    if floor == 0 {
        floor = load_first_ue5_class(&[
            "/Game/Building/ActorBlueprints/Player/Metal/L1/PBWA_M1_Floor.PBWA_M1_Floor_C",
            "/Game/Building/ActorBlueprints/Player/Wood/L1/PBWA_W1_Floor.PBWA_W1_Floor_C",
        ]);
    }
    if stair == 0 {
        stair = load_first_ue5_class(&[
            "/Game/Building/ActorBlueprints/Player/Metal/L1/PBWA_M1_StairW.PBWA_M1_StairW_C",
            "/Game/Building/ActorBlueprints/Player/Wood/L1/PBWA_W1_StairW.PBWA_W1_StairW_C",
        ]);
    }
    if wall == 0 {
        wall = load_first_ue5_class(&[
            "/Game/Building/ActorBlueprints/Player/Metal/L1/PBWA_M1_Solid.PBWA_M1_Solid_C",
            "/Game/Building/ActorBlueprints/Player/Wood/L1/PBWA_W1_Solid.PBWA_W1_Solid_C",
        ]);
    }
    (floor, stair, wall)
}

fn spawn_buildfight_creative_props(pc: usize, cx: f64, cy: f64, cz: f64) {
    let mut rifts = 0usize;
    // Use clean portal/rift actors instead of BP_Creative_Device_Teleporter (which draws a huge
    // white edit-mode wireframe range cylinder outside an active Creative Minigame).
    let rift_cls = load_first_ue5_class(&[
        "/BRCosmetics/Playgrounds/Items/BGA_PartyRiftPortal.BGA_PartyRiftPortal_C",
        "/Game/Creative/BuildingActors/Props/CP_Prop_Island_Portal.CP_Prop_Island_Portal_C",
        "/Game/Creative/BuildingActors/GameplayActors/CP_Kevin_RuneVent.CP_Kevin_RuneVent_C",
    ]);
    if rift_cls != 0 {
        for loc in [[cx - 768.0, cy - 384.0, cz + 12.0], [cx + 256.0, cy + 384.0, cz + 12.0]] {
            if spawn_creative_prop(pc, rift_cls, loc, 0.0) > 0x10000 {
                rifts += 1;
                if let Ok(mut list) = UE5_CREATIVE_RIFTS.lock() {
                    list.push((loc, CreativeRiftDest::ToCreativeHub));
                }
            }
        }
    }
    let mut buttons = 0usize;
    let btn_cls = load_first_ue5_class(&[
        "/Game/Creative/Devices/Button/BP_Creative_Button.BP_Creative_Button_C",
    ]);
    if btn_cls != 0 {
        for (loc, yaw, action) in [
            ([cx - 512.0, cy + 320.0, cz + 12.0], 0.0, CreativeButtonAction::ResetBuilds),
            ([cx, cy - 320.0, cz + 12.0], 180.0, CreativeButtonAction::ResetBuilds),
        ] {
            let actor = spawn_creative_prop(pc, btn_cls, loc, yaw);
            if actor > 0x10000 {
                buttons += 1;
                if let Ok(mut list) = UE5_CREATIVE_BUTTONS.lock() {
                    list.push((actor, action));
                }
            }
        }
    }
    let mut vaults = 0usize;
    let vault_cls = load_first_ue5_class(&[
        "/Game/Building/ActorBlueprints/Prop/CP_Prop_ArtDeco_Vault_1.CP_Prop_ArtDeco_Vault_1_C",
        "/Game/Creative/BuildingActors/Props/CP_Prop_Fortilla_Vault_Door.CP_Prop_Fortilla_Vault_Door_C",
    ]);
    if vault_cls != 0 && spawn_creative_prop(pc, vault_cls, [cx, cy + 4.4 * 512.0, cz + 12.0], 180.0) > 0x10000 {
        vaults = 1;
    }
    let mut pads = 0usize;
    let pad_cls = load_first_ue5_class(&[
        "/Game/Athena/Items/Traps/LaunchPad/Blueprint/Trap_Floor_Player_Launch_Pad.Trap_Floor_Player_Launch_Pad_C",
    ]);
    if pad_cls != 0 {
        for loc in [[cx, cy - 2.5 * 512.0, cz + 10.0], [cx, cy + 2.5 * 512.0, cz + 10.0]] {
            if spawn_creative_prop(pc, pad_cls, loc, 0.0) > 0x10000 {
                pads += 1;
                if let Ok(mut list) = UE5_CREATIVE_LAUNCHPADS.lock() {
                    list.push(loc);
                }
            }
        }
    }
    // Neon / spotlight accents around the arena (replacing the unconfigured Device_Skydome_V2 pedestal).
    let mut lights = 0usize;
    let light_cls = load_first_ue5_class(&[
        "/Game/Creative/Devices/Lights/Concert/BP_CustomizableLight_Concert_Spotlight_x4.BP_CustomizableLight_Concert_Spotlight_x4_C",
        "/Game/Creative/Sets/MilitaryBase/Props/MilitaryBase_LightStand.MilitaryBase_LightStand_C",
    ]);
    if light_cls != 0 {
        for (loc, yaw) in [
            ([cx - 4.0 * 512.0, cy - 4.0 * 512.0, cz + 12.0], 45.0),
            ([cx - 4.0 * 512.0, cy + 4.0 * 512.0, cz + 12.0], -45.0),
            ([cx + 4.0 * 512.0, cy - 4.0 * 512.0, cz + 12.0], 135.0),
            ([cx + 4.0 * 512.0, cy + 4.0 * 512.0, cz + 12.0], -135.0),
        ] {
            if spawn_creative_prop(pc, light_cls, loc, yaw) > 0x10000 { lights += 1; }
        }
    }
    let neon_cls = load_first_ue5_class(&[
        "/PapayaGameplay/Blueprints/Gadgets/BP_Papaya_GlowStrips.BP_Papaya_GlowStrips_C",
        "/CRP_NeonCity/SetupAssets/Blueprints/NeonCity_Signs/CP_NeonSign_Arow_Purple_1.CP_NeonSign_Arow_Purple_1_C",
    ]);
    if neon_cls != 0 {
        for loc in [[cx - 256.0, cy - 512.0, cz + 10.0], [cx - 256.0, cy + 512.0, cz + 10.0]] {
            if spawn_creative_prop(pc, neon_cls, loc, 0.0) > 0x10000 { lights += 1; }
        }
    }
    let mut spawnpads = 0usize;
    let spawnpad_cls = load_first_ue5_class(&[
        "/CRD_PlayerSpawn/BP_Creative_Player_Spawner_Prop.BP_Creative_Player_Spawner_Prop_C",
        "/Game/Creative/BuildingActors/Props/CP_Prop_Island_PlayerSpawnPad_02.CP_Prop_Island_PlayerSpawnPad_02_C",
        "/Game/Creative/BuildingActors/Props/CP_Prop_Island_PlayerSpawnPad.CP_Prop_Island_PlayerSpawnPad_C",
        "/Game/Athena/Items/Traps/MinigameSpawner/Trap_Floor_Minigame_Spawner.Trap_Floor_Minigame_Spawner_C",
        "/Game/Blueprints/Adventures/BP_PlayerSpawnTeleportPad.BP_PlayerSpawnTeleportPad_C",
    ]);
    if spawnpad_cls != 0 {
        for (loc, yaw) in [
            ([HELIOS_BUILDFIGHT_SPAWN[0], HELIOS_BUILDFIGHT_SPAWN[1], cz + 10.0], 90.0),
            ([HELIOS_BUILDFIGHT_OPPONENT_SPAWN[0], HELIOS_BUILDFIGHT_OPPONENT_SPAWN[1], cz + 10.0], 270.0),
        ] {
            if spawn_creative_prop(pc, spawnpad_cls, loc, yaw) > 0x10000 { spawnpads += 1; }
        }
    }
    super::log(&format!(
        "modern build: 1v1 Creative props spawned (rifts={rifts}/2, buttons={buttons}/2, vaults={vaults}/1, launchpads={pads}/2, lights={lights}/6, spawnpads={spawnpads}/2)"
    ));
}

/// Builds the elevated 11x11 dark metallic/glass `1v1 Build Fight` platform with two opposing center
/// ramps and symmetrical spawn-side backstop walls aligned cleanly to Fortnite's 512-unit grid.
fn ensure_buildfight_arena(gs: usize, pc: usize) {
    if UE5_BUILDFIGHT_BUILT.swap(1, Ordering::Relaxed) != 0 {
        return;
    }
    let (floor_cls, stair_cls, wall_cls) = pick_buildfight_classes(gs);
    if floor_cls == 0 {
        UE5_BUILDFIGHT_BUILT.store(0, Ordering::Relaxed);
        super::log("modern build: 1v1 Build Fight arena waiting for BuildingActorClasses");
        return;
    }
    let [cx, cy, cz] = HELIOS_BUILDFIGHT_CENTER;
    let mut floors = 0usize;
    for dx in -5..=5 {
        for dy in -5..=5 {
            let loc = [cx + dx as f64 * 512.0, cy + dy as f64 * 512.0, cz];
            if spawn_arena_building(pc, floor_cls, loc, 0.0, false) > 0x10000 {
                floors += 1;
            }
        }
    }
    let mut ramps = 0usize;
    if stair_cls != 0 {
        // Classic `\/` 1v1 Build Fight ramps per owner confirmation ("1v1 platform is like \/ btw"):
        // LOW edges meet dead-flush along y = cy in the exact same X strip [cx, cx + 512], rising outward
        // toward both spawns (180° rises +Y, 0° rises -Y).
        if spawn_arena_building(pc, stair_cls, [cx, cy - 512.0, cz], 0.0, false) > 0x10000 {
            ramps += 1;
        }
        if spawn_arena_building(pc, stair_cls, [cx + 512.0, cy + 512.0, cz], 180.0, false) > 0x10000 {
            ramps += 1;
        }
    }
    let mut barriers = 0usize;
    if wall_cls != 0 {
        // Continuous symmetrical backstop walls behind both weapon racks (yaw 90/270 spans Y cleanly).
        for dy in -3..=3 {
            if spawn_arena_building(pc, wall_cls, [cx - 5.0 * 512.0, cy + dy as f64 * 512.0, cz], 90.0, false) > 0x10000 {
                barriers += 1;
            }
            if spawn_arena_building(pc, wall_cls, [cx + 5.0 * 512.0, cy + dy as f64 * 512.0, cz], 270.0, false) > 0x10000 {
                barriers += 1;
            }
        }
    }
    spawn_buildfight_creative_props(pc, cx, cy, cz);
    super::log(&format!(
        "modern build: 1v1 Build Fight arena built (floors={floors}/121, ramps={ramps}/2, barriers={barriers}/14, floor_cls={}, stair_cls={})",
        super::object_name(floor_cls),
        if stair_cls != 0 { super::object_name(stair_cls) } else { "none".into() }
    ));
}

/// Builds a full playable Chapter 5 Creative Hub & Sandbox Island at `(0, 0, 1024)` aligned to
/// Fortnite's 512-unit grid: 13x13 metallic/glass plaza, Vault backdrop + Mythic/Legendary weapon
/// wall, Reset/Restock interactive buttons, Launch Pads, spotlights/neon, freebuild practice ramps,
/// and a live Rift Portal straight into `1v1 Build Fight`.
fn ensure_creative_island_platform(gs: usize, pc: usize) {
    if UE5_CREATIVE_ISLAND_BUILT.swap(1, Ordering::Relaxed) != 0 {
        return;
    }
    let (floor_cls, stair_cls, wall_cls) = pick_buildfight_classes(gs);
    if floor_cls == 0 {
        UE5_CREATIVE_ISLAND_BUILT.store(0, Ordering::Relaxed);
        super::log("modern build: Creative Island platform waiting for BuildingActorClasses");
        return;
    }
    let cz = HELIOS_CREATIVE_ISLAND_Z;
    let mut floors = 0usize;
    for dx in -6..=6 {
        for dy in -6..=6 {
            let loc = [dx as f64 * 512.0, dy as f64 * 512.0, cz];
            if spawn_arena_building(pc, floor_cls, loc, 0.0, false) > 0x10000 {
                floors += 1;
            }
        }
    }
    let mut walls = 0usize;
    if wall_cls != 0 {
        for dx in -3..=3 {
            if spawn_arena_building(pc, wall_cls, [dx as f64 * 512.0, 5.0 * 512.0, cz], 0.0, false) > 0x10000 {
                walls += 1;
            }
        }
    }
    let mut ramps = 0usize;
    if stair_cls != 0 {
        // Classic `\/` opposing freebuild ramps (same verified pivot math as 1v1 Build Fight).
        if spawn_arena_building(pc, stair_cls, [-2.0 * 512.0, -3.0 * 512.0 - 512.0, cz], 0.0, false) > 0x10000 { ramps += 1; }
        if spawn_arena_building(pc, stair_cls, [-2.0 * 512.0 + 512.0, -3.0 * 512.0 + 512.0, cz], 180.0, false) > 0x10000 { ramps += 1; }
    }
    let vault_cls = load_first_ue5_class(&[
        "/Game/Building/ActorBlueprints/Prop/CP_Prop_ArtDeco_Vault_1.CP_Prop_ArtDeco_Vault_1_C",
        "/Game/Creative/BuildingActors/Props/CP_Prop_Fortilla_Vault_Door.CP_Prop_Fortilla_Vault_Door_C",
    ]);
    if vault_cls != 0 {
        let _ = spawn_creative_prop(pc, vault_cls, [0.0, 4.7 * 512.0, cz + 12.0], 180.0);
    }
    let light_cls = load_first_ue5_class(&[
        "/Game/Creative/Devices/Lights/Concert/BP_CustomizableLight_Concert_Spotlight_x4.BP_CustomizableLight_Concert_Spotlight_x4_C",
        "/Game/Creative/Sets/MilitaryBase/Props/MilitaryBase_LightStand.MilitaryBase_LightStand_C",
    ]);
    if light_cls != 0 {
        for (loc, yaw) in [
            ([-5.0 * 512.0, -5.0 * 512.0, cz + 12.0], 45.0),
            ([-5.0 * 512.0, 5.0 * 512.0, cz + 12.0], -45.0),
            ([5.0 * 512.0, -5.0 * 512.0, cz + 12.0], 135.0),
            ([5.0 * 512.0, 5.0 * 512.0, cz + 12.0], -135.0),
        ] {
            let _ = spawn_creative_prop(pc, light_cls, loc, yaw);
        }
    }
    let neon_cls = load_first_ue5_class(&[
        "/PapayaGameplay/Blueprints/Gadgets/BP_Papaya_GlowStrips.BP_Papaya_GlowStrips_C",
        "/CRP_NeonCity/SetupAssets/Blueprints/NeonCity_Signs/CP_NeonSign_Arow_Purple_1.CP_NeonSign_Arow_Purple_1_C",
    ]);
    if neon_cls != 0 {
        for loc in [[-512.0, 2.5 * 512.0, cz + 10.0], [512.0, 2.5 * 512.0, cz + 10.0], [3.5 * 512.0, 0.0, cz + 10.0]] {
            let _ = spawn_creative_prop(pc, neon_cls, loc, 0.0);
        }
    }
    let mut rifts = 0usize;
    let rift_cls = load_first_ue5_class(&[
        "/BRCosmetics/Playgrounds/Items/BGA_PartyRiftPortal.BGA_PartyRiftPortal_C",
        "/Game/Creative/BuildingActors/Props/CP_Prop_Island_Portal.CP_Prop_Island_Portal_C",
    ]);
    if rift_cls != 0 {
        // East Rift jumps straight into the `1v1 Build Fight` arena with zero loading screen.
        let bf_rift = [4.0 * 512.0, 0.0, cz + 12.0];
        if spawn_creative_prop(pc, rift_cls, bf_rift, 90.0) > 0x10000 {
            rifts += 1;
            if let Ok(mut list) = UE5_CREATIVE_RIFTS.lock() {
                list.push((bf_rift, CreativeRiftDest::ToBuildFight));
            }
        }
    }
    let mut buttons = 0usize;
    let btn_cls = load_first_ue5_class(&[
        "/Game/Creative/Devices/Button/BP_Creative_Button.BP_Creative_Button_C",
    ]);
    if btn_cls != 0 {
        for (loc, yaw, action) in [
            ([-3.0 * 512.0, -2.0 * 512.0, cz + 12.0], 0.0, CreativeButtonAction::ResetBuilds),
            ([-1.5 * 512.0, 3.2 * 512.0, cz + 12.0], 180.0, CreativeButtonAction::RestockWeapons),
        ] {
            let actor = spawn_creative_prop(pc, btn_cls, loc, yaw);
            if actor > 0x10000 {
                buttons += 1;
                if let Ok(mut list) = UE5_CREATIVE_BUTTONS.lock() {
                    list.push((actor, action));
                }
            }
        }
    }
    let mut pads = 0usize;
    let pad_cls = load_first_ue5_class(&[
        "/Game/Athena/Items/Traps/LaunchPad/Blueprint/Trap_Floor_Player_Launch_Pad.Trap_Floor_Player_Launch_Pad_C",
    ]);
    if pad_cls != 0 {
        for loc in [
            [0.0, -4.5 * 512.0, cz + 10.0],
            [-4.5 * 512.0, 0.0, cz + 10.0],
            [4.5 * 512.0, -3.0 * 512.0, cz + 10.0],
            [4.5 * 512.0, 3.0 * 512.0, cz + 10.0],
        ] {
            if spawn_creative_prop(pc, pad_cls, loc, 0.0) > 0x10000 {
                pads += 1;
                if let Ok(mut list) = UE5_CREATIVE_LAUNCHPADS.lock() {
                    list.push(loc);
                }
            }
        }
    }
    super::log(&format!(
        "modern build: Creative Hub island built (floors={floors}/169, walls={walls}/7, ramps={ramps}/2, rifts={rifts}/1, buttons={buttons}/2, pads={pads}/4 at z={cz:.0}, cls={})",
        super::object_name(floor_cls)
    ));
    probe_creative_portals_once(gs, pc);
}

fn probe_creative_portals_once(gs: usize, pc: usize) {
    static PROBED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
    if PROBED.swap(true, Ordering::Relaxed) {
        return;
    }
    let portal_cls = static_load_ue5_object_once("/Script/FortniteGame.FortAthenaCreativePortal");
    let mgr_cls = static_load_ue5_object_once("/Script/FortniteGame.FortCreativePortalManager");
    let vol_cls = static_load_ue5_object_once("/Script/FortniteGame.FortVolume");
    let plot_cls = static_load_ue5_object_once("/Script/FortniteGame.FortCreativeRealEstatePlotItemDefinition");
    let objects = UE5_GUOBJECT_ARRAY_OBJECTS.load(Ordering::Relaxed);
    let count = if ue5_canonical_ptr(objects) { super::read_u64(objects + 0x14) as u32 as usize } else { 0 };
    let chunks = if count > 0 { super::read_u64(objects) } else { 0 };
    let mut portals = 0usize;
    let mut mgrs = 0usize;
    let mut vols = 0usize;
    let mut plots = Vec::new();
    let mut portal_samples = Vec::new();
    let mut vol_samples = Vec::new();
    if ue5_canonical_ptr(chunks) {
        let mut cursor = 0usize;
        while cursor < count {
            let (range, _) = next_scan_range(cursor, count, ZIPLINE_SCAN_STEP);
            cursor = range.end;
            let chunk = super::read_u64(chunks + (range.start >> 16) * 8);
            if !ue5_canonical_ptr(chunk) {
                continue;
            }
            let items = super::read_bytes(chunk + (range.start & 0xffff) * 24, range.len() * 24);
            for item in items.chunks_exact(24) {
                let obj = usize::from_le_bytes(item[..8].try_into().unwrap_or_default());
                let flags = u32::from_le_bytes(item[8..12].try_into().unwrap_or_default());
                if !ue5_canonical_ptr(obj) || flags & (UE5_FLAG_GARBAGE | UE5_FLAGS_UNREACHABLE) != 0 {
                    continue;
                }
                let obj_flags = super::read_u64(obj + 0x08) as u32;
                if obj_flags & UE5_TEMPLATE_FLAGS != 0 {
                    continue;
                }
                if portal_cls > 0x10000 && ue5_is_a(obj, portal_cls) {
                    portals += 1;
                    if portal_samples.len() < 4 {
                        let open = super::read_bytes(obj + 0xf93, 1).first().copied().unwrap_or(0);
                        let loc = ue5_actor_location(obj);
                        portal_samples.push(format!("{obj:#x}(open={open},loc={loc:?})"));
                    }
                } else if mgr_cls > 0x10000 && ue5_is_a(obj, mgr_cls) {
                    mgrs += 1;
                } else if vol_cls > 0x10000 && ue5_is_a(obj, vol_cls) {
                    vols += 1;
                    if vol_samples.len() < 4 {
                        let state = super::read_bytes(obj + 0x528, 1).first().copied().unwrap_or(0);
                        let loc = ue5_actor_location(obj);
                        vol_samples.push(format!("{obj:#x}(state={state},loc={loc:?})"));
                    }
                } else if plot_cls > 0x10000 && ue5_is_a(obj, plot_cls) && plots.len() < 8 {
                    plots.push(super::object_name(obj));
                }
            }
        }
    }
    let linked_vol = super::read_u64(pc + 0x4638) as usize;
    let pc_3079 = super::read_bytes(pc + 0x3079, 1).first().copied().unwrap_or(0);
    super::log(&format!(
        "modern build: Creative portal probe gs={gs:#x} pc={pc:#x} pc_3079={pc_3079:#x} linked_vol={linked_vol:#x} portal_mgrs={mgrs} portals={portals} {portal_samples:?} vols={vols} {vol_samples:?} plots={plots:?}"
    ));
}

fn creative_weapon_wall_arsenal() -> Vec<LootDrop> {
    let mut drops = buildfight_weapon_arsenal();
    for path in [
        "/PaprikaCoreWeapons/Items/Weapons/PaprikaShotgun_DPS/WID_Shotgun_Auto_Paprika_Athena_UR_Boss",
        "/PaprikaCoreWeapons/Items/Weapons/PaprikaShotgun_Pump/WID_Shotgun_Pump_Paprika_Athena_UR_Boss",
        "/PaprikaCoreWeapons/Items/Weapons/PaprikaAR_Heavy/WID_Assault_Paprika_Heavy_Athena_UR_Boss",
        "/PaprikaCoreWeapons/Items/Weapons/PaprikaAR_DPS/WID_Assault_Paprika_DPS_Athena_UR_Boss",
        "/PaprikaCoreWeapons/Items/Weapons/PaprikaSMG_DPS/WID_SMG_Paprika_DPS_Athena_UR_Boss",
    ] {
        drops.push(LootDrop { path: path.to_string(), count: 1 });
    }
    drops
}

fn ensure_creative_weapon_wall() {
    if UE5_CREATIVE_LOOT_SPAWNED.load(Ordering::Relaxed) != 0 || !ue5_pickups_ready() {
        return;
    }
    if UE5_CREATIVE_LOOT_SPAWNED.swap(1, Ordering::Relaxed) != 0 {
        return;
    }
    let cz = HELIOS_CREATIVE_ISLAND_Z;
    let drops = creative_weapon_wall_arsenal();
    for drop in &drops {
        let _ = ue5_load_loot_asset(&drop.path);
    }
    let spacing = 180.0;
    let mut spawned = 0usize;
    let mut missed = 0usize;
    for (idx, drop) in drops.iter().enumerate() {
        let row = idx / 10;
        let col = idx % 10;
        let x = (col as f64 - 4.5) * spacing;
        let y = 3.8 * 512.0 - row as f64 * 175.0;
        let rest = [x, y, cz + 72.0];
        if ue5_spawn_pickup(drop, [x, y, cz + 110.0], rest, false) {
            spawned += 1;
        } else {
            missed += 1;
        }
    }
    if spawned == 0 {
        UE5_CREATIVE_LOOT_SPAWNED.store(0, Ordering::Relaxed);
    }
    super::log(&format!(
        "modern build: Creative Vault weapon wall spawned {spawned}/{} Mythic & Legendary pickups (missed={missed})",
        drops.len()
    ));
}

fn tick_creative_devices(gs: usize, pc: usize, pawn: usize, now_ms: usize) {
    let Some(ploc) = ue5_actor_location(pawn) else {
        return;
    };
    // Live Launch Pad proximity boost (works cleanly without an active Creative Minigame).
    if now_ms.saturating_sub(UE5_CREATIVE_LAST_PAD_MS.load(Ordering::Relaxed)) >= 1_200 {
        let hit_pad = UE5_CREATIVE_LAUNCHPADS.lock().ok().is_some_and(|pads| {
            pads.iter().any(|p| {
                let dxy = (ploc[0] - p[0]).hypot(ploc[1] - p[1]);
                let dz = (ploc[2] - p[2]).abs();
                dxy < 145.0 && dz < 110.0
            })
        });
        if hit_pad {
            UE5_CREATIVE_LAST_PAD_MS.store(now_ms, Ordering::Relaxed);
            UE5_CREATIVE_FLYING.store(0, Ordering::Relaxed);
            ue5_set_movement_mode(pawn, MOVE_FALLING);
            let mov = ue5_character_movement(pawn);
            if mov > 0x10000 {
                unsafe { std::ptr::write_volatile((mov + 0xc8) as *mut f64, 1_550.0); }
            }
            super::log("modern build: Creative Launch Pad fired (vz=+1550)");
        }
    }
    // Live Rift Portal teleport between Creative Hub and `1v1 Build Fight` with zero loading screen.
    if now_ms.saturating_sub(UE5_CREATIVE_LAST_RIFT_MS.load(Ordering::Relaxed)) >= 2_500 {
        let hit_rift = UE5_CREATIVE_RIFTS.lock().ok().and_then(|rifts| {
            rifts.iter().find_map(|(r, dest)| {
                let dxy = (ploc[0] - r[0]).hypot(ploc[1] - r[1]);
                let dz = (ploc[2] - r[2]).abs();
                (dxy < 150.0 && dz < 150.0).then_some(*dest)
            })
        });
        if let Some(dest) = hit_rift {
            UE5_CREATIVE_LAST_RIFT_MS.store(now_ms, Ordering::Relaxed);
            UE5_CREATIVE_FLYING.store(0, Ordering::Relaxed);
            match dest {
                CreativeRiftDest::ToBuildFight => {
                    if let Ok(mut slot) = UE5_HELIOS_PLAYLIST.lock() {
                        *slot = "playlist_retrora_boxfight".to_string();
                    }
                    destroy_creative_temp_builds();
                    UE5_BUILDFIGHT_RESET_AT_MS.store(0, Ordering::Relaxed);
                    ensure_buildfight_arena(gs, pc);
                    ensure_buildfight_weapon_racks();
                    let movement = ue5_character_movement(pawn);
                    if movement > 0x10000 {
                        unsafe { std::ptr::write_volatile((movement + 0xb8) as *mut [f64; 3], [0.0, 0.0, 0.0]); }
                    }
                    ue5_set_actor_pose(pawn, HELIOS_BUILDFIGHT_SPAWN, 90.0);
                    ue5_restore_player_camera(pc, pawn);
                    ue5_set_player_vitals(pawn);
                    UE5_INV_SEEDED_FOR_PC.store(0, Ordering::Relaxed);
                    seed_helios_inventory(pc, pawn, super::read_u64(pc + 0x1e40 + 0x40));
                    ue5_refill_creative_materials(pc, CREATIVE_MATERIAL_CAP);
                    ue5_refill_creative_ammo(pc, 999);
                    super::log("modern build: Creative Rift -> warped directly to 1v1 Build Fight arena");
                }
                CreativeRiftDest::ToCreativeHub => {
                    if let Ok(mut slot) = UE5_HELIOS_PLAYLIST.lock() {
                        *slot = "playlist_playgroundv2".to_string();
                    }
                    destroy_creative_temp_builds();
                    UE5_BUILDFIGHT_RESET_AT_MS.store(0, Ordering::Relaxed);
                    UE5_MATCH_BOTS_SPAWNED.store(0, Ordering::Relaxed);
                    let mut cleanup_bots = Vec::new();
                    if let Ok(mut st) = UE5_BOTS_STATE.lock() {
                        for b in st.bots.drain(..) {
                            if b.remote_id == 0 {
                                cleanup_bots.push(b.pawn);
                            }
                        }
                        st.players_left = 1;
                    }
                    for p in cleanup_bots {
                        destroy_helios_pawn(p);
                    }
                    ensure_creative_island_platform(gs, pc);
                    ensure_creative_weapon_wall();
                    let movement = ue5_character_movement(pawn);
                    if movement > 0x10000 {
                        unsafe { std::ptr::write_volatile((movement + 0xb8) as *mut [f64; 3], [0.0, 0.0, 0.0]); }
                    }
                    ue5_set_actor_pose(pawn, HELIOS_CREATIVE_ISLAND_SPAWN, 0.0);
                    ue5_restore_player_camera(pc, pawn);
                    ue5_set_player_vitals(pawn);
                    UE5_INV_SEEDED_FOR_PC.store(0, Ordering::Relaxed);
                    seed_helios_inventory(pc, pawn, super::read_u64(pc + 0x1e40 + 0x40));
                    ue5_refill_creative_materials(pc, CREATIVE_MATERIAL_CAP);
                    ue5_refill_creative_ammo(pc, 999);
                    super::log("modern build: 1v1 Rift -> warped back to Creative Hub island");
                }
            }
        }
    }
}

fn ue5_refill_creative_materials(pc: usize, cap: i32) {
    let mut changed = false;
    for guid in [0x2801_0015u32, 0x2801_0016u32, 0x2801_0017u32] {
        if ue5_add_item_count(pc, guid, cap, cap) >= 0 {
            changed = true;
        }
    }
    if changed {
        ue5_refresh_inventory(pc, super::read_u64(pc + 0x1cc0), super::read_u64(pc + 0x19c0));
    }
}

fn tick_creative_flight(pawn: usize, now_ms: usize) {
    if pawn <= 0x10000 || !helios_game_focused() {
        return;
    }
    let space_down = (unsafe { GetAsyncKeyState(0x20) as u16 & 0x8000 != 0 }) || helios_gamepad_button_down(0x1000);
    let was_down = UE5_CREATIVE_SPACE_HELD.swap(u32::from(space_down), Ordering::Relaxed) != 0;
    if space_down && !was_down {
        let prev = UE5_CREATIVE_SPACE_LAST_MS.swap(now_ms, Ordering::Relaxed);
        if prev != 0 && now_ms.saturating_sub(prev) <= 320 {
            let next = if UE5_CREATIVE_FLYING.load(Ordering::Relaxed) == 0 { 1 } else { 0 };
            UE5_CREATIVE_FLYING.store(next, Ordering::Relaxed);
            ue5_set_movement_mode(pawn, if next != 0 { MOVE_FLYING } else { MOVE_FALLING });
            UE5_CREATIVE_SPACE_LAST_MS.store(0, Ordering::Relaxed);
            super::log(&format!("modern build: Creative flight toggled -> {next}"));
        }
    }
    if UE5_CREATIVE_FLYING.load(Ordering::Relaxed) != 0 {
        if ue5_movement_mode(pawn) != MOVE_FLYING {
            ue5_set_movement_mode(pawn, MOVE_FLYING);
        }
        let movement = ue5_character_movement(pawn);
        if movement > 0x10000 {
            let shift_down = unsafe { GetAsyncKeyState(0x10) as u16 & 0x8000 != 0 };
            let speed = if shift_down { 1_360.0f64 } else { 680.0f64 };
            let ctrl_down = unsafe { GetAsyncKeyState(0x11) as u16 & 0x8000 != 0 }
                || unsafe { GetAsyncKeyState(0x43) as u16 & 0x8000 != 0 };
            let vz = if space_down {
                speed
            } else if ctrl_down {
                -speed
            } else {
                0.0f64
            };
            unsafe {
                std::ptr::write_volatile((movement + 0xc8) as *mut f64, vz);
            }
        }
    }
}

fn buildfight_weapon_arsenal() -> Vec<LootDrop> {
    // Package paths (no `.AssetName` suffix) to match `loot_object_path()` / `LOOT_ASSETS` keys.
    let entries: &[(&str, i32)] = &[
        ("/PaprikaCoreWeapons/Items/Weapons/PaprikaAR_DPS/WID_Assault_Paprika_DPS_Athena_SR", 1),
        ("/PaprikaCoreWeapons/Items/Weapons/PaprikaAR_Heavy/WID_Assault_Paprika_Heavy_Athena_SR", 1),
        ("/PaprikaCoreWeapons/Items/Weapons/PaprikaShotgun_Pump/WID_Shotgun_Pump_Paprika_Athena_SR", 1),
        ("/PaprikaCoreWeapons/Items/Weapons/PaprikaShotgun_DPS/WID_Shotgun_Auto_Paprika_Athena_SR", 1),
        ("/PaprikaCoreWeapons/Items/Weapons/PaprikaSMG_Burst/WID_SMG_Paprika_Burst_Athena_SR", 1),
        ("/PaprikaCoreWeapons/Items/Weapons/PaprikaSMG_DPS/WID_SMG_Paprika_DPS_Athena_SR", 1),
        ("/PaprikaCoreWeapons/Items/Weapons/PaprikaSniper/WID_Sniper_Paprika_Athena_SR", 1),
        ("/PaprikaCoreWeapons/Items/Weapons/PaprikaPistol/WID_Pistol_Paprika_Auto_Athena_SR", 1),
        ("/PaprikaConsumables/Gameplay/ShieldSmallRefresh/WID_Paprika_ShieldSmall", 6),
        ("/PaprikaConsumables/Gameplay/ShieldRefresh/WID_Paprika_ShieldPot", 3),
        ("/PaprikaConsumables/Gameplay/MedRefresh/WID_Paprika_MedBox", 3),
        ("/PaprikaConsumables/Gameplay/SlapShot/WID_Paprika_SlapShot", 2),
        ("/Game/Athena/Items/Consumables/ShockwaveGrenade/Athena_ShockGrenade", 6),
        ("/GrappleWeapon/Items/GrappleKnife/V2/WID_GrappleKnife_VR", 1),
    ];
    entries
        .iter()
        .map(|(path, count)| LootDrop { path: (*path).to_string(), count: *count })
        .collect()
}

fn ensure_buildfight_weapon_racks() {
    if UE5_BUILDFIGHT_LOOT_SPAWNED.load(Ordering::Relaxed) != 0 || !ue5_pickups_ready() {
        return;
    }
    if UE5_BUILDFIGHT_LOOT_SPAWNED.swap(1, Ordering::Relaxed) != 0 {
        return;
    }
    let [cx, cy, cz] = HELIOS_BUILDFIGHT_CENTER;
    let drops = buildfight_weapon_arsenal();
    for drop in &drops {
        let _ = ue5_load_loot_asset(&drop.path);
    }
    let spacing = 165.0;
    let mut spawned = 0usize;
    let mut missed = 0usize;
    for side_x in [cx - 3.6 * 512.0, cx + 3.6 * 512.0] {
        for (idx, drop) in drops.iter().enumerate() {
            let row = idx / 7;
            let col = idx % 7;
            let y = cy + (col as f64 - 3.0) * spacing;
            let x = if side_x < cx { side_x - row as f64 * 170.0 } else { side_x + row as f64 * 170.0 };
            let rest = [x, y, cz + 72.0];
            if ue5_spawn_pickup(drop, [x, y, cz + 110.0], rest, false) {
                spawned += 1;
            } else {
                missed += 1;
            }
        }
    }
    if spawned == 0 {
        static LOGGED_FAIL: AtomicU32 = AtomicU32::new(0);
        log_once(&LOGGED_FAIL, &format!("modern build: 1v1 Build Fight spawned 0/{} weapon/heal pickups (missed={missed})", drops.len() * 2));
        UE5_BUILDFIGHT_LOOT_SPAWNED.store(0, Ordering::Relaxed);
    } else {
        super::log(&format!("modern build: 1v1 Build Fight spawned {spawned}/{} weapon/heal pickups on both spawn racks (missed={missed})", drops.len() * 2));
    }
}

fn tick_buildfight_1v1(gs: usize, pc: usize, pawn: usize, now_ms: u64) {
    ensure_buildfight_arena(gs, pc);
    ensure_buildfight_weapon_racks();
    static LAST_MAT_REFILL_MS: AtomicUsize = AtomicUsize::new(0);
    if (now_ms as usize).saturating_sub(LAST_MAT_REFILL_MS.load(Ordering::Relaxed)) >= 4_000 {
        LAST_MAT_REFILL_MS.store(now_ms as usize, Ordering::Relaxed);
        ue5_refill_creative_materials(pc, CREATIVE_MATERIAL_CAP);
        ue5_refill_creative_ammo(pc, 999);
    }
    let has_remote_human = UE5_ONLINE_OTHERS.lock().ok().is_some_and(|list| !list.is_empty());
    let reset_at = UE5_BUILDFIGHT_RESET_AT_MS.load(Ordering::Relaxed) as u64;
    let game = GAME.load(Ordering::Relaxed);
    let pvt = super::read_u64(pawn) as usize;
    let p_get_hp = if pvt > 0x10000 { super::read_u64(pvt + 0xda0) as usize } else { 0 };
    let player_hp = if p_get_hp > game && p_get_hp - game < 0x1200_0000 {
        let f: extern "C" fn(usize) -> f32 = unsafe { std::mem::transmute(p_get_hp) };
        f(pawn)
    } else {
        100.0
    };
    let fell_off = ue5_actor_location(pawn).is_some_and(|at| at[2] < HELIOS_BUILDFIGHT_CENTER[2] - 450.0);
    if fell_off || player_hp <= 0.5 || !player_hp.is_finite() {
        super::log("modern build: 1v1 Build Fight round reset -> player returned to opposing ramp (200 HP, 999 mats)");
        let movement = ue5_character_movement(pawn);
        if movement > 0x10000 {
            unsafe { std::ptr::write_volatile((movement + 0xb8) as *mut [f64; 3], [0.0, 0.0, 0.0]); }
        }
        destroy_creative_temp_builds();
        ue5_set_actor_pose(pawn, HELIOS_BUILDFIGHT_SPAWN, 90.0);
        ue5_restore_player_camera(pc, pawn);
        ue5_set_player_vitals(pawn);
        ue5_refill_creative_materials(pc, CREATIVE_MATERIAL_CAP);
        ue5_refill_creative_ammo(pc, 999);
        // Symmetric round reset: also return any live local 1v1 opponent bot to its opposing ramp with full HP/Shield.
        if !has_remote_human {
            let bot_pawn = UE5_BOTS_STATE.lock().ok().and_then(|st| {
                st.bots.iter().find(|b| b.remote_id == 0 && b.alive).map(|b| b.pawn)
            });
            if let Some(bp) = bot_pawn {
                let bm = ue5_character_movement(bp);
                if bm > 0x10000 {
                    unsafe { std::ptr::write_volatile((bm + 0xb8) as *mut [f64; 3], [0.0, 0.0, 0.0]); }
                }
                ue5_set_actor_pose(bp, HELIOS_BUILDFIGHT_OPPONENT_SPAWN, 270.0);
                ue5_set_player_vitals(bp);
            }
        }
        UE5_BUILDFIGHT_RESET_AT_MS.store((now_ms + 1_200) as usize, Ordering::Relaxed);
    }
    // Manage a live 1v1 Builder opponent bot when no remote human opponent is connected.
    let mut need_spawn_bot = false;
    let mut opponent_won_round = false;
    let mut stale_bots: Vec<usize> = Vec::new();
    if let Ok(mut st) = UE5_BOTS_STATE.lock() {
        st.warmup_mode = false;
        st.vps_hosted = false;
        st.reserve_tiers.clear();
        st.pending_bosses.clear();
        st.total_players = 2;
        if has_remote_human {
            let mut keep_remote = 0usize;
            let mut retained = Vec::new();
            for b in st.bots.drain(..) {
                if b.remote_id != 0 && keep_remote < 1 {
                    keep_remote += 1;
                    retained.push(b);
                } else {
                    stale_bots.push(b.pawn);
                }
            }
            st.bots = retained;
            st.players_left = if keep_remote > 0 { 2 } else { 1 };
        } else {
            // Hard-cap offline 1v1 Build Fight to exactly 1 local Builder opponent bot (2 total players).
            let mut kept_duel_bot = false;
            let mut retained = Vec::new();
            for b in st.bots.drain(..) {
                if !kept_duel_bot && b.remote_id == 0 && b.team == 4 {
                    kept_duel_bot = true;
                    retained.push(b);
                } else {
                    stale_bots.push(b.pawn);
                }
            }
            st.bots = retained;
            match st.bots.first() {
                None if reset_at == 0 || now_ms >= reset_at => {
                    st.players_left = 1;
                    need_spawn_bot = true;
                }
                Some(b) if !b.alive => {
                    st.players_left = 1;
                    opponent_won_round = true;
                    stale_bots.extend(st.bots.drain(..).filter(|x| x.remote_id == 0).map(|x| x.pawn));
                }
                Some(_) => {
                    st.players_left = 2;
                }
                None => {
                    st.players_left = 1;
                }
            }
        }
    }
    for p in stale_bots {
        destroy_helios_pawn(p);
    }
    if opponent_won_round {
        let rounds = UE5_BUILDFIGHT_ROUNDS_WON.fetch_add(1, Ordering::Relaxed) + 1;
        super::log(&format!("modern build: 1v1 Build Fight round #{rounds} won -> resetting fighters & vitals"));
        destroy_creative_temp_builds();
        let movement = ue5_character_movement(pawn);
        if movement > 0x10000 {
            unsafe { std::ptr::write_volatile((movement + 0xb8) as *mut [f64; 3], [0.0, 0.0, 0.0]); }
        }
        ue5_set_actor_pose(pawn, HELIOS_BUILDFIGHT_SPAWN, 90.0);
        ue5_restore_player_camera(pc, pawn);
        ue5_set_player_vitals(pawn);
        ue5_refill_creative_materials(pc, CREATIVE_MATERIAL_CAP);
        ue5_refill_creative_ammo(pc, 999);
        UE5_BUILDFIGHT_RESET_AT_MS.store((now_ms + 1_500) as usize, Ordering::Relaxed);
        return;
    }
    if need_spawn_bot {
        UE5_BUILDFIGHT_RESET_AT_MS.store(0, Ordering::Relaxed);
        let rounds = UE5_BUILDFIGHT_ROUNDS_WON.load(Ordering::Relaxed) as usize;
        if let Some(mut bot) = ue5_spawn_single_helios_bot(
            pc,
            pawn,
            HELIOS_BUILDFIGHT_OPPONENT_SPAWN,
            -std::f64::consts::FRAC_PI_2,
            0.0,
            4,
            rounds,
            BotTier::Hard,
            1, // Builder personality
            None,
        ) {
            bot.personality = BotPersonality::Builder;
            ue5_set_actor_pose(bot.pawn, HELIOS_BUILDFIGHT_OPPONENT_SPAWN, 270.0);
            let set_sh = UE5_SET_SHIELD.load(Ordering::Relaxed);
            if set_sh != 0 {
                let ss: extern "C" fn(usize, f32) = unsafe { std::mem::transmute(set_sh) };
                ss(bot.pawn, 100.0);
            }
            if let Ok(mut st) = UE5_BOTS_STATE.lock() {
                st.warmup_mode = false;
                st.total_players = 2;
                st.players_left = 2;
                st.match_start_ms = now_ms;
                st.bots.push(bot);
            }
            UE5_MATCH_BOTS_SPAWNED.store(1, Ordering::Relaxed);
            UE5_BOTS_SPAWNED_FOR.store(pawn, Ordering::Relaxed);
            super::log("modern build: 1v1 Build Fight opponent spawned on opposing ramp (200 HP, Builder)");
        }
    }
    if !has_remote_human && UE5_MATCH_BOTS_SPAWNED.load(Ordering::Relaxed) != 0 {
        // Keep the 1v1 opponent on the platform if it drops off.
        if let Ok(st) = UE5_BOTS_STATE.lock() {
            for b in &st.bots {
                if b.alive && b.team == 4 && b.remote_id == 0 {
                    if ue5_actor_location(b.pawn).is_some_and(|at| at[2] < HELIOS_BUILDFIGHT_CENTER[2] - 450.0) {
                        ue5_set_actor_pose(b.pawn, HELIOS_BUILDFIGHT_OPPONENT_SPAWN, 270.0);
                    }
                }
            }
        }
        tick_helios_bots(gs, pc, pawn, now_ms);
    }
}

fn helios_creative_active() -> bool {
    helios_playlist_is_creative(&helios_current_playlist())
}

const HELIOS_CREATIVE_SPAWN_ATTEMPTS: u32 = 12;
const CREATIVE_MATERIAL_CAP: i32 = 999;
static UE5_CREATIVE_HAS_SPAWNED: AtomicU32 = AtomicU32::new(0);
static CREATIVE_CAM_RESTORED_FOR: AtomicUsize = AtomicUsize::new(0);
static HELIOS_ADMIN_GOD: AtomicU32 = AtomicU32::new(0);
static HELIOS_ADMIN_FLY: AtomicU32 = AtomicU32::new(0);
static HELIOS_ADMIN_GHOST: AtomicU32 = AtomicU32::new(0);
static HELIOS_ADMIN_AMMO: AtomicU32 = AtomicU32::new(0);
static HELIOS_ADMIN_BUILD: AtomicU32 = AtomicU32::new(0);
static HELIOS_ADMIN_COOLDOWN: AtomicU32 = AtomicU32::new(0);
static HELIOS_ADMIN_BRIDGE_STARTED: AtomicU32 = AtomicU32::new(0);
static HELIOS_ADMIN_QUEUE: std::sync::Mutex<Vec<(String, String)>> = std::sync::Mutex::new(Vec::new());
static HELIOS_ADMIN_GIVE_SEQ: AtomicU32 = AtomicU32::new(1);

fn start_helios_admin_bridge() {
    if HELIOS_ADMIN_BRIDGE_STARTED.swap(1, Ordering::Relaxed) != 0 {
        return;
    }
    std::thread::spawn(|| {
        use std::io::{Read, Write};
        let Ok(listener) = std::net::TcpListener::bind("127.0.0.1:8462") else {
            super::log("modern build: admin bridge failed to bind 127.0.0.1:8462");
            return;
        };
        super::log("modern build: admin bridge listening on 127.0.0.1:8462");
        for incoming in listener.incoming().flatten() {
            std::thread::spawn(move || {
                let mut stream = incoming;
                let _ = stream.set_read_timeout(Some(std::time::Duration::from_secs(2)));
                let mut buf = [0u8; 2048];
                let n = stream.read(&mut buf).unwrap_or(0);
                if n == 0 {
                    return;
                }
                let req = String::from_utf8_lossy(&buf[..n]);
                let target = req.lines().next().and_then(|l| l.split_whitespace().nth(1)).unwrap_or("/");
                let cross_site = req.lines().any(|line| {
                    let lower = line.to_ascii_lowercase();
                    lower.starts_with("origin:")
                        || lower.starts_with("sec-fetch-site: cross-site")
                        || (lower.starts_with("referer:")
                            && !lower.starts_with("referer: http://127.0.0.1:8457/")
                            && !lower.starts_with("referer: http://127.0.0.1:8462/"))
                });
                // Use cached verification so 8462 NEVER calls back into single-threaded 127.0.0.1:8457
                // while 8457 is waiting on 8462 (which deadlocked both ports for 2-15s!).
                let allowed = !cross_site && super::panel_allowed_cached();
                let (status, content_type, body) = if target == "/admin/am-i" {
                    ("200 OK", "text/plain; charset=utf-8", if allowed { "yes".to_string() } else { "no".to_string() })
                } else if !allowed {
                    ("403 Forbidden", "text/plain; charset=utf-8", "forbidden".to_string())
                } else if let Some(query) = target.strip_prefix("/admin/do?") {
                    let mut action = String::new();
                    let mut weapon = String::new();
                    for part in query.split('&') {
                        if let Some(v) = part.strip_prefix("a=") {
                            action = v.to_ascii_lowercase();
                        } else if let Some(v) = part.strip_prefix("w=") {
                            weapon = v.to_ascii_lowercase();
                        }
                    }
                    let msg = if action.is_empty() {
                        "No action specified.".to_string()
                    } else {
                        if let Ok(mut q) = HELIOS_ADMIN_QUEUE.lock() {
                            q.push((action.clone(), weapon.clone()));
                        }
                        format!("Queued: {action}")
                    };
                    ("200 OK", "text/html; charset=utf-8", helios_admin_html(&msg))
                } else if target == "/admin" {
                    ("200 OK", "text/html; charset=utf-8", helios_admin_html("Retrora 28.01 live match controls ready."))
                } else {
                    ("404 Not Found", "text/plain; charset=utf-8", "not found".to_string())
                };
                let resp = format!(
                    "HTTP/1.1 {status}\r\nContent-Type: {content_type}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                );
                let _ = stream.write_all(resp.as_bytes());
            });
        }
    });
}

fn helios_admin_html(message: &str) -> String {
    let on_off = |v: &AtomicU32| if v.load(Ordering::Relaxed) != 0 { "ON" } else { "OFF" };
    let msg = message.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;");
    let mut page = format!(
        "<!doctype html><html><head><meta http-equiv='X-UA-Compatible' content='IE=edge'><title>Retrora admin</title>\
        <style>body{{margin:0;padding:18px;background:#10131c;color:#f5f7ff;font:14px Arial}}\
        a{{display:block;padding:10px 12px;margin:7px 0;color:white;background:#24304d;border-radius:6px;text-decoration:none}}\
        h1{{font-size:21px;margin:0 0 6px}}p{{color:#b8c4e0;margin:6px 0 12px}}</style></head>\
        <body><h1>Retrora 28.01 Admin</h1><p>{msg}</p>"
    );
    let buttons = [
        ("fly", format!("Flight: {}", on_off(&HELIOS_ADMIN_FLY))),
        ("ghost", format!("Collision toggle: {}", on_off(&HELIOS_ADMIN_GHOST))),
        ("ammo", format!("Infinite ammo: {}", on_off(&HELIOS_ADMIN_AMMO))),
        ("build", format!("Free building: {}", on_off(&HELIOS_ADMIN_BUILD))),
        ("cooldown", format!("No cooldowns: {}", on_off(&HELIOS_ADMIN_COOLDOWN))),
        ("god", format!("God mode: {}", on_off(&HELIOS_ADMIN_GOD))),
        ("heal", "Restore health & shield".to_string()),
        ("give&w=rifle", "Give assault rifle".to_string()),
        ("give&w=shotgun", "Give shotgun".to_string()),
        ("give&w=pistol", "Give pistol".to_string()),
        ("win", "Win bot match".to_string()),
    ];
    for (action, label) in buttons {
        page.push_str(&format!("<a href='/admin/do?a={action}'>{label}</a>"));
    }
    page.push_str("<a href='about:blank#close'>Back to the game</a><p>Insert or Esc closes this panel.</p></body></html>");
    page
}

fn drain_helios_admin_cmds(pc: usize, pawn: usize) {
    let cmds: Vec<(String, String)> = HELIOS_ADMIN_QUEUE
        .lock()
        .ok()
        .map(|mut q| std::mem::take(&mut *q))
        .unwrap_or_default();
    for (action, weapon) in cmds {
        match action.as_str() {
            "god" => {
                let next = if HELIOS_ADMIN_GOD.load(Ordering::Relaxed) == 0 { 1 } else { 0 };
                HELIOS_ADMIN_GOD.store(next, Ordering::Relaxed);
                super::log(&format!("modern build: admin god mode -> {next}"));
            }
            "fly" => {
                let next = if HELIOS_ADMIN_FLY.load(Ordering::Relaxed) == 0 { 1 } else { 0 };
                HELIOS_ADMIN_FLY.store(next, Ordering::Relaxed);
                if pawn > 0x10000 {
                    ue5_set_movement_mode(pawn, if next != 0 { MOVE_FLYING } else { MOVE_WALKING });
                }
                super::log(&format!("modern build: admin flight -> {next}"));
            }
            "ghost" => {
                let next = if HELIOS_ADMIN_GHOST.load(Ordering::Relaxed) == 0 { 1 } else { 0 };
                HELIOS_ADMIN_GHOST.store(next, Ordering::Relaxed);
                super::log(&format!("modern build: admin ghost toggle -> {next}"));
            }
            "ammo" => {
                let next = if HELIOS_ADMIN_AMMO.load(Ordering::Relaxed) == 0 { 1 } else { 0 };
                HELIOS_ADMIN_AMMO.store(next, Ordering::Relaxed);
                super::log(&format!("modern build: admin infinite ammo -> {next}"));
            }
            "build" => {
                let next = if HELIOS_ADMIN_BUILD.load(Ordering::Relaxed) == 0 { 1 } else { 0 };
                HELIOS_ADMIN_BUILD.store(next, Ordering::Relaxed);
                super::log(&format!("modern build: admin free building -> {next}"));
            }
            "cooldown" => {
                let next = if HELIOS_ADMIN_COOLDOWN.load(Ordering::Relaxed) == 0 { 1 } else { 0 };
                HELIOS_ADMIN_COOLDOWN.store(next, Ordering::Relaxed);
                super::log(&format!("modern build: admin cooldowns -> {next}"));
            }
            "heal" if pawn > 0x10000 => {
                let set_hp = UE5_SET_HEALTH.load(Ordering::Relaxed);
                if set_hp != 0 {
                    let f: extern "C" fn(usize, f32) = unsafe { std::mem::transmute(set_hp) };
                    f(pawn, 100.0);
                }
                let set_sh = UE5_SET_SHIELD.load(Ordering::Relaxed);
                if set_sh != 0 {
                    let f: extern "C" fn(usize, f32) = unsafe { std::mem::transmute(set_sh) };
                    f(pawn, 100.0);
                }
                super::log("modern build: admin heal -> 100/100");
            }
            "give" if pc > 0x10000 => {
                let world_inv = super::read_u64(pc + 0x1cc0) as usize;
                let (path, ammo) = match weapon.as_str() {
                    "shotgun" => ("/Game/Athena/Items/Weapons/WID_Shotgun_Standard_Athena_UC_Ore_T03.WID_Shotgun_Standard_Athena_UC_Ore_T03", 5),
                    "pistol" => ("/Game/Athena/Items/Weapons/WID_Pistol_AutoHeavyPDW_Athena_C_Ore_T03.WID_Pistol_AutoHeavyPDW_Athena_C_Ore_T03", 15),
                    _ => ("/Game/Athena/Items/Weapons/WID_Assault_Auto_Athena_R_Ore_T03.WID_Assault_Auto_Athena_R_Ore_T03", 30),
                };
                if world_inv > 0x10000 {
                    let def = static_load_ue5_object(path);
                    if def > 0x10000 {
                        let seq = HELIOS_ADMIN_GIVE_SEQ.fetch_add(1, Ordering::Relaxed);
                        let guid = Ue5Guid([0x2801_9000u32.wrapping_add(seq), 1, 1, 9]);
                        let _ = ue5_give_world_item(pc, world_inv, def, 1, ammo, guid, 900 + seq as i32);
                        super::log(&format!("modern build: admin gave {weapon} ({path})"));
                    }
                }
            }
            "win" => {
                let gs = UE5_HELIOS_GS.load(Ordering::Relaxed);
                if gs > 0x10000 {
                    ue5_sync_helios_match_hud(gs, 1, 1, 0);
                }
                super::log("modern build: admin triggered win");
            }
            _ => {}
        }
    }
    if pawn > 0x10000 && HELIOS_ADMIN_GOD.load(Ordering::Relaxed) != 0 {
        let set_hp = UE5_SET_HEALTH.load(Ordering::Relaxed);
        if set_hp != 0 {
            let f: extern "C" fn(usize, f32) = unsafe { std::mem::transmute(set_hp) };
            f(pawn, 100.0);
        }
        let set_sh = UE5_SET_SHIELD.load(Ordering::Relaxed);
        if set_sh != 0 {
            let f: extern "C" fn(usize, f32) = unsafe { std::mem::transmute(set_sh) };
            f(pawn, 100.0);
        }
    }
    if pawn > 0x10000 && HELIOS_ADMIN_FLY.load(Ordering::Relaxed) != 0 {
        if ue5_movement_mode(pawn) != MOVE_FLYING {
            ue5_set_movement_mode(pawn, MOVE_FLYING);
        }
    }
    if pc > 0x10000 && HELIOS_ADMIN_BUILD.load(Ordering::Relaxed) != 0 {
        static LAST_ADMIN_BUILD_MS: AtomicUsize = AtomicUsize::new(0);
        let now = super::now_ms();
        if now.saturating_sub(LAST_ADMIN_BUILD_MS.load(Ordering::Relaxed)) >= 1_500 {
            LAST_ADMIN_BUILD_MS.store(now, Ordering::Relaxed);
            ue5_refill_creative_materials(pc, CREATIVE_MATERIAL_CAP);
        }
    }
    if pc > 0x10000 && HELIOS_ADMIN_AMMO.load(Ordering::Relaxed) != 0 {
        static LAST_ADMIN_AMMO_MS: AtomicUsize = AtomicUsize::new(0);
        let now = super::now_ms();
        if now.saturating_sub(LAST_ADMIN_AMMO_MS.load(Ordering::Relaxed)) >= 1_500 {
            LAST_ADMIN_AMMO_MS.store(now, Ordering::Relaxed);
            for guid in [0x2801_0018u32, 0x2801_0019u32, 0x2801_001au32, 0x2801_001bu32] {
                let _ = ue5_add_item_count(pc, guid, 999, 999);
            }
            ue5_refresh_inventory(pc, super::read_u64(pc + 0x1cc0), super::read_u64(pc + 0x19c0));
        }
    }
}

fn helios_creative_out_of_attempts(attempts: u32) -> bool {
    attempts >= HELIOS_CREATIVE_SPAWN_ATTEMPTS
}

const CONTROLLER_VOLUME_LOADED: usize = 0x3fda;

fn ue5_player_health(pawn: usize) -> f32 {
    if !ue5_is_object_alive(pawn) {
        return 100.0;
    }
    let pvt = super::read_u64(pawn) as usize;
    let get_hp = if ue5_canonical_ptr(pvt) { super::read_u64(pvt + 0xda0) as usize } else { 0 };
    if ue5_canonical_ptr(get_hp) {
        let f: extern "C" fn(usize) -> f32 = unsafe { std::mem::transmute(get_hp) };
        f(pawn)
    } else {
        100.0
    }
}

fn helios_creative_keep_playing(gm: usize, gs: usize, pc: usize, pawn: usize) {
    unsafe { std::ptr::write_volatile((pc + CONTROLLER_VOLUME_LOADED) as *mut u8, 1) };
    UE5_WARMUP_STAGE.store(HELIOS_STAGE_MATCH, Ordering::Relaxed);
    UE5_LOCAL_PAWN.store(pawn, Ordering::Relaxed);
    UE5_CREATIVE_HAS_SPAWNED.store(1, Ordering::Relaxed);
    apply_helios_player_setup(gm, gs, pc, pawn);
    ue5_restore_display_name(pc);
    poll_admin_troll_events(pc, pawn);
    drain_helios_admin_cmds(pc, pawn);
    let is_boxfight = helios_playlist_is_boxfight(&helios_current_playlist());
    let alive = if is_boxfight { 2 } else { 1 };
    ue5_ensure_helios_hud_synced(gs, alive, alive);
    let now = super::now_ms();
    if is_boxfight {
        tick_buildfight_1v1(gs, pc, pawn, now as u64);
        tick_creative_devices(gs, pc, pawn, now);
    } else {
        ensure_creative_island_platform(gs, pc);
        ensure_creative_weapon_wall();
        // Only assert Authority/controller state once per pawn and keep HP topped up only when hurt
        // (avoids per-frame camera/health resets that caused Creative camera shake).
        if CREATIVE_CAM_RESTORED_FOR.swap(pawn, Ordering::Relaxed) != pawn {
            ue5_keep_local_player_playing(pc, pawn);
            ue5_restore_player_camera(pc, pawn);
        }
        tick_creative_flight(pawn, now);
        tick_creative_devices(gs, pc, pawn, now);
        static LAST_CREATIVE_MAT_MS: AtomicUsize = AtomicUsize::new(0);
        if now.saturating_sub(LAST_CREATIVE_MAT_MS.load(Ordering::Relaxed)) >= 4_000 {
            LAST_CREATIVE_MAT_MS.store(now, Ordering::Relaxed);
            ue5_refill_creative_materials(pc, CREATIVE_MATERIAL_CAP);
            ue5_refill_creative_ammo(pc, 999);
        }
        // Prevent lethal one-shot fall damage when exiting high-altitude Creative flight.
        if ue5_movement_mode(pawn) == MOVE_FALLING {
            let mov = ue5_character_movement(pawn);
            if mov > 0x10000 {
                let vz = unsafe { std::ptr::read_volatile((mov + 0xc8) as *const f64) };
                if vz < -850.0 {
                    unsafe { std::ptr::write_volatile((mov + 0xc8) as *mut f64, -850.0); }
                }
            }
        }
        let fell_off_island = ue5_actor_location(pawn).is_some_and(|at| {
            (UE5_CREATIVE_FLYING.load(Ordering::Relaxed) == 0 && at[2] < HELIOS_CREATIVE_ISLAND_Z - 450.0)
                || at[2] < 200.0
        });
        if fell_off_island {
            super::log("modern build: Creative player fell below the island -> returned to Creative Hub spawn");
            let mov = ue5_character_movement(pawn);
            if mov > 0x10000 {
                unsafe { std::ptr::write_volatile((mov + 0xb8) as *mut [f64; 3], [0.0, 0.0, 0.0]); }
            }
            UE5_CREATIVE_FLYING.store(0, Ordering::Relaxed);
            ue5_set_actor_location_only(pawn, helios_creative_spawn(1));
        }
        // Keep Creative sandbox player immune to fall/accidental damage.
        if ue5_player_health(pawn) < 100.0 {
            let set_hp = UE5_SET_HEALTH.load(Ordering::Relaxed);
            if set_hp != 0 {
                let sfn: extern "C" fn(usize, f32) = unsafe { std::mem::transmute(set_hp) };
                sfn(pawn, 100.0);
            }
        }
    }
    if is_boxfight {
        start_helios_online();
        tick_helios_online(pc, pawn);
    }
}

const CREATIVE_REGISTER_TAGS_RVA: usize = 0xb14c880;
const CREATIVE_REGISTER_TAGS_CODE: &[u8] = &[
    0x48, 0x89, 0x5c, 0x24, 0x18, 0x55, 0x56, 0x57, 0x48, 0x83, 0xec, 0x40, 0x48, 0x8b, 0x81, 0x90, 0x00, 0x00, 0x00, 0x48,
    0x8b, 0xf9, 0x80, 0xb8, 0x4c, 0x01, 0x00, 0x00, 0x03, 0x75, 0x20,
];
const CREATIVE_REGISTER_TAGS_BRANCH: usize = 0x1d;

fn helios_creative_guard_tag_recursion() {
    let code = ue5_code_at(CREATIVE_REGISTER_TAGS_RVA, CREATIVE_REGISTER_TAGS_CODE);
    if code == 0 {
        return;
    }
    let branch = (code + CREATIVE_REGISTER_TAGS_BRANCH) as *mut u8;
    let mut old = 0u32;
    unsafe {
        if VirtualProtect(branch as *mut std::ffi::c_void, 1, 0x40, &mut old) == 0 {
            super::log("modern build: Creative ClientRegisterTagsQueries guard could not be written");
            return;
        }
        std::ptr::write_volatile(branch, 0xeb);
        VirtualProtect(branch as *mut std::ffi::c_void, 1, old, &mut old);
    }
    super::log("modern build: Creative ClientRegisterTagsQueries no longer calls itself");
}

fn write_code_patch(site: usize, replacement: &[u8]) -> bool {
    let mut old = 0u32;
    unsafe {
        if VirtualProtect(site as *mut std::ffi::c_void, replacement.len(), 0x40, &mut old) == 0 {
            return false;
        }
        for (i, &byte) in replacement.iter().enumerate() {
            std::ptr::write_volatile((site + i) as *mut u8, byte);
        }
        VirtualProtect(site as *mut std::ffi::c_void, replacement.len(), old, &mut old);
    }
    true
}

fn write_pointer_patch(slot: usize, target: usize) -> bool {
    let mut old = 0u32;
    unsafe {
        if VirtualProtect(slot as *mut std::ffi::c_void, 8, 0x04, &mut old) == 0 {
            return false;
        }
        std::ptr::write_volatile(slot as *mut usize, target);
        VirtualProtect(slot as *mut std::ffi::c_void, 8, old, &mut old);
    }
    true
}

fn disable_supervised_manager_slot(module: usize, offset: usize, original_rva: usize) {
    let slot = module + SUPERVISED_MANAGER_VTABLE_RVA + offset;
    let matches = super::read_bytes(slot, 8) == (module + original_rva).to_le_bytes()
        && super::read_bytes(module + RETURN_FALSE_RVA, RETURN_FALSE_CODE.len()) == RETURN_FALSE_CODE;
    if matches && write_pointer_patch(slot, module + RETURN_FALSE_RVA) {
        super::log(&format!("modern build: parental controls manager slot {offset:#x} now returns false"));
    } else {
        super::log(&format!("modern build: parental controls manager slot {offset:#x} was not patched"));
    }
}

fn force_voice_parental_permission_everybody(module: usize) {
    let slot = module + VOICE_CHAT_MANAGER_PARENTAL_PERM_SLOT_RVA;
    let target = module + VOICE_CHAT_MANAGER_PARENTAL_PERM_RVA;
    if super::read_bytes(slot, 8) != target.to_le_bytes() {
        super::log("modern build: SetVoiceChatParentalPermission vtable slot did not match");
        return;
    }
    let stub = unsafe { super::VirtualAlloc(std::ptr::null_mut(), 16, 0x3000, 0x40) } as *mut u8;
    if stub.is_null() {
        super::log("modern build: failed to allocate SetVoiceChatParentalPermission stub");
        return;
    }
    let mut code = [0u8; 16];
    code[0] = 0xb2; // mov dl, imm8
    code[1] = VOICE_PERMISSION_EVERYBODY;
    code[2] = 0xff; // jmp qword ptr [rip + 0]
    code[3] = 0x25;
    code[8..16].copy_from_slice(&target.to_le_bytes());
    unsafe { std::ptr::copy_nonoverlapping(code.as_ptr(), stub, code.len()); }
    if write_pointer_patch(slot, stub as usize) {
        super::log("modern build: SetVoiceChatParentalPermission now forces everybody");
    } else {
        super::log("modern build: SetVoiceChatParentalPermission vtable patch failed");
    }
}

fn parse_disable_parental_json(text: &str) -> bool {
    let lower = text.to_ascii_lowercase();
    if let Some(pos) = lower.find("\"disable\"") {
        let rest = &lower[pos + 9..];
        let trimmed = rest.trim_start_matches(|c: char| c.is_ascii_whitespace() || c == ':');
        if trimmed.starts_with("false") {
            return false;
        }
        if trimmed.starts_with("true") {
            return true;
        }
    }
    true
}

fn should_disable_parental_controls() -> bool {
    let Some(appdata) = std::env::var_os("APPDATA") else {
        return true;
    };
    let path = std::path::PathBuf::from(appdata).join("Retrora").join("disable-parental.json");
    match std::fs::read_to_string(path) {
        Ok(text) => parse_disable_parental_json(&text),
        Err(_) => true,
    }
}

static PARENTAL_CDO_CLEARED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

fn clear_runtime_content_controls_cdo(module: usize) {
    // UFortRuntimeOptions::GetRuntimeOptions() (rva 0x1156b30) — clears bEnableContentControls (+0x5ec)
    // and bEnableSqueegee (+0x660) so WBP_BladeMenu_MainMenu hides the Parental Controls button even if
    // cooked DefaultGame.ini or a remote hotfix ran earlier.
    let getter = module + 0x1156b30;
    let sig = &[0x48, 0x83, 0xec, 0x28, 0xe8, 0x0f, 0x00, 0x00, 0x00, 0xb2, 0x01, 0x48, 0x8b, 0xc8, 0x48, 0x83];
    if super::read_bytes(getter, sig.len()) != sig {
        return;
    }
    let get_opts: extern "C" fn() -> usize = unsafe { std::mem::transmute(getter) };
    let cdo = get_opts();
    if cdo > 0x10000 {
        unsafe {
            std::ptr::write_volatile((cdo + 0x5ec) as *mut u8, 0);
            std::ptr::write_volatile((cdo + 0x660) as *mut u8, 0);
        }
        super::log("modern build: cleared UFortRuntimeOptions bEnableContentControls & bEnableSqueegee");
    }
}

const SUPERVISED_FIND_SETTING_SLOT: usize = 0x310;
const SUPERVISED_FIND_SETTING_RVA: usize = 0x93829b8;
const SUPERVISED_GET_SETTING_VALUE_SLOT: usize = 0x318;
const SUPERVISED_GET_SETTING_VALUE_RVA: usize = 0x9382cd8;
const SUPERVISED_GET_SETTING_LIMIT_SLOT: usize = 0x328;
const SUPERVISED_GET_SETTING_LIMIT_RVA: usize = 0x9382b04;
const UE5_FSTRING_FROM_WIDE_RVA: usize = 0x1503080;
const UE5_FSTRING_FROM_WIDE_CODE: &[u8] = &[
    0x48, 0x89, 0x5c, 0x24, 0x08, 0x48, 0x89, 0x74, 0x24, 0x10, 0x57, 0x48, 0x83, 0xec, 0x20, 0x33,
];
const UE5_FSTRING_MOVE_ASSIGN_RVA: usize = 0xf53b98;
const UE5_FSTRING_MOVE_ASSIGN_CODE: &[u8] = &[
    0x48, 0x89, 0x5c, 0x24, 0x08, 0x57, 0x48, 0x83, 0xec, 0x20, 0x48, 0x8b, 0xfa, 0x48, 0x8b, 0xd9,
];
static REAL_SUPERVISED_FIND_SETTING: AtomicUsize = AtomicUsize::new(0);
static REAL_SUPERVISED_GET_SETTING_VALUE: AtomicUsize = AtomicUsize::new(0);
static REAL_SUPERVISED_GET_SETTING_LIMIT: AtomicUsize = AtomicUsize::new(0);

fn normalize_voice_option_string(raw: &str) -> Option<&'static str> {
    let trimmed = raw.trim();
    if trimmed.eq_ignore_ascii_case("everyone") || (trimmed.eq_ignore_ascii_case("everybody") && trimmed != "everybody") {
        Some("everybody")
    } else if trimmed.eq_ignore_ascii_case("friends_and_teammates")
        || (trimmed.eq_ignore_ascii_case("friends-and-teammates") && trimmed != "friends-and-teammates")
    {
        Some("friends-and-teammates")
    } else if trimmed.eq_ignore_ascii_case("friends_only")
        || (trimmed.eq_ignore_ascii_case("friends") && trimmed != "friends")
    {
        Some("friends")
    } else if trimmed.eq_ignore_ascii_case("off")
        || (trimmed.eq_ignore_ascii_case("nobody") && trimmed != "nobody")
    {
        Some("nobody")
    } else {
        None
    }
}

fn ue5_read_fstring(addr: usize) -> String {
    if !ue5_canonical_ptr(addr) {
        return String::new();
    }
    let data_ptr = super::read_u64(addr) as usize;
    let len = (super::read_u64(addr + 8) & 0xffff_ffff) as i32;
    if ue5_canonical_ptr(data_ptr) && len > 1 && len <= 128 {
        read_wide(data_ptr as *const u16)
    } else {
        String::new()
    }
}

fn ue5_assign_fstring(dest: usize, value: &str) -> bool {
    if !ue5_canonical_ptr(dest) {
        return false;
    }
    let from_wide = ue5_code_at(UE5_FSTRING_FROM_WIDE_RVA, UE5_FSTRING_FROM_WIDE_CODE);
    let move_assign = ue5_code_at(UE5_FSTRING_MOVE_ASSIGN_RVA, UE5_FSTRING_MOVE_ASSIGN_CODE);
    if from_wide == 0 || move_assign == 0 {
        return false;
    }
    let wide_val = super::wide(value);
    let mut temp = [0u64; 2];
    let ctor: extern "C" fn(*mut [u64; 2], *const u16) -> *mut [u64; 2] = unsafe { std::mem::transmute(from_wide) };
    let assign: extern "C" fn(usize, *mut [u64; 2]) -> usize = unsafe { std::mem::transmute(move_assign) };
    ctor(&mut temp, wide_val.as_ptr());
    assign(dest, &mut temp);
    true
}

fn supervised_most_permissive_option(options: &[String], restrictive_order: u8) -> Option<String> {
    if options.is_empty() {
        return None;
    }
    if let Some(ev) = options.iter().find(|o| o.eq_ignore_ascii_case("everybody")) {
        return Some(ev.clone());
    }
    // Matches `0x95833a5` (`test al, 0xf9; jne -> firstPermissive; cmp al, 6; je -> firstPermissive`):
    // `firstPermissive` lists options permissive -> restrictive, so index 0 is most permissive;
    // `firstRestrictive` lists options restrictive -> permissive, so the last index is most permissive.
    let first_permissive = (restrictive_order & 0xf9) != 0 || restrictive_order == 6;
    if first_permissive {
        options.first().cloned()
    } else {
        options.last().cloned()
    }
}

fn repair_supervised_option_setting(setting: usize) {
    if !ue5_canonical_ptr(setting) {
        return;
    }
    let value_type = unsafe { std::ptr::read_volatile((setting + 0x29) as *const u8) };
    let restrictive_order = unsafe { std::ptr::read_volatile((setting + 0x28) as *const u8) };
    // ValueType 0 = boolean (`0x9583395`): repair empty parentLimit (+0xc8) / enforcedLimit (+0x108)
    // so boolean supervised settings do not collapse to `< {Option} >`.
    if value_type == 0 {
        // `falseRestrictive` (true is permissive) vs `falsePermissive` (false is permissive).
        let target = if restrictive_order == 0 || restrictive_order == 1 || restrictive_order == 3 {
            "true"
        } else {
            "false"
        };
        for limit_off in [0xc8usize, 0x108usize] {
            let cur = ue5_read_fstring(setting + limit_off);
            if !cur.eq_ignore_ascii_case("true") && !cur.eq_ignore_ascii_case("false") {
                let _ = ue5_assign_fstring(setting + limit_off, target);
            }
        }
        let cur_val = ue5_read_fstring(setting + 0xd8);
        if !cur_val.eq_ignore_ascii_case("true") && !cur_val.eq_ignore_ascii_case("false") {
            let _ = ue5_assign_fstring(setting + 0xd8, target);
        }
        return;
    }
    if value_type != 2 {
        return;
    }
    let opts_ptr = super::read_u64(setting + 0x30) as usize;
    let opts_num = (super::read_u64(setting + 0x38) & 0xffff_ffff) as usize;
    if !ue5_canonical_ptr(opts_ptr) || opts_num == 0 || opts_num > 16 {
        return;
    }
    let mut options = Vec::with_capacity(opts_num);
    for idx in 0..opts_num {
        let opt_fstr = opts_ptr + idx * 0x68 + 0x08;
        let mut s = ue5_read_fstring(opt_fstr);
        if let Some(canon) = normalize_voice_option_string(&s) {
            if ue5_assign_fstring(opt_fstr, canon) {
                s = canon.to_string();
            }
        }
        if !s.is_empty() {
            options.push(s);
        }
    }
    let Some(most_permissive) = supervised_most_permissive_option(&options, restrictive_order) else {
        return;
    };
    let mut repaired = false;
    // In `FSupervisedSetting::GetAvailableValues` (`0x9583370`), an empty `parentLimit` (+0xc8) or
    // `enforcedLimit` (+0x108) fails to match any option under `firstPermissive`, causing 0 options
    // to be returned and leaving both `VOICE CHAT [{OPTION}]` and `Voice Chat < {Option} >` broken.
    for limit_off in [0xc8usize, 0x108usize] {
        let cur = ue5_read_fstring(setting + limit_off);
        let cur_canon = normalize_voice_option_string(&cur).map(str::to_string).unwrap_or_else(|| cur.clone());
        let matches_option = !cur_canon.is_empty() && options.iter().any(|o| o.eq_ignore_ascii_case(&cur_canon));
        if !matches_option {
            if ue5_assign_fstring(setting + limit_off, &most_permissive) {
                repaired = true;
            }
        } else if cur != cur_canon {
            if ue5_assign_fstring(setting + limit_off, &cur_canon) {
                repaired = true;
            }
        }
    }
    let cur_val = ue5_read_fstring(setting + 0xd8);
    if let Some(canon) = normalize_voice_option_string(&cur_val) {
        if ue5_assign_fstring(setting + 0xd8, canon) {
            repaired = true;
        }
    } else if cur_val.is_empty() || !options.iter().any(|o| o.eq_ignore_ascii_case(&cur_val)) {
        if ue5_assign_fstring(setting + 0xd8, &most_permissive) {
            repaired = true;
        }
    }
    if repaired {
        static REPAIRED_LOGGED: AtomicU32 = AtomicU32::new(0);
        if REPAIRED_LOGGED.fetch_add(1, Ordering::Relaxed) < 16 {
            super::log(&format!(
                "modern build: repaired FSupervisedSetting option limits -> '{most_permissive}' (options={opts_num}, order={restrictive_order})"
            ));
        }
    }
}

fn log_supervised_probe(kind: &str, setting: usize, setting_fname: u32) {
    static PROBE_COUNT: AtomicU32 = AtomicU32::new(0);
    if !ue5_canonical_ptr(setting) {
        return;
    }
    let vt = unsafe { std::ptr::read_volatile((setting + 0x29) as *const u8) };
    let order = unsafe { std::ptr::read_volatile((setting + 0x28) as *const u8) };
    let opts_num = (super::read_u64(setting + 0x38) & 0xffff_ffff) as usize;
    let cur = ue5_read_fstring(setting + 0xd8);
    let par = ue5_read_fstring(setting + 0xc8);
    let enf = ue5_read_fstring(setting + 0x108);
    if vt == 2 || par.is_empty() || enf.is_empty() || cur.is_empty() {
        let n = PROBE_COUNT.fetch_add(1, Ordering::Relaxed);
        if n < 24 {
            super::log(&format!(
                "supervised probe [{kind}] fname={setting_fname:#x} vt={vt} order={order} opts={opts_num} cur='{cur}' par='{par}' enf='{enf}'"
            ));
        }
    }
}

extern "C" fn supervised_find_setting_wrapper(this: usize, setting_fname: u32) -> usize {
    let real_addr = REAL_SUPERVISED_FIND_SETTING.load(Ordering::Relaxed);
    if real_addr == 0 {
        return 0;
    }
    let real: extern "C" fn(usize, u32) -> usize = unsafe { std::mem::transmute(real_addr) };
    let setting = real(this, setting_fname);
    if ue5_canonical_ptr(setting) {
        log_supervised_probe("find", setting, setting_fname);
        repair_supervised_option_setting(setting);
    }
    setting
}

fn normalize_supervised_fstring_out(out_fstring: usize) {
    if !ue5_canonical_ptr(out_fstring) {
        return;
    }
    let current = ue5_read_fstring(out_fstring);
    if let Some(canonical) = normalize_voice_option_string(&current) {
        if !ue5_assign_fstring(out_fstring, canonical) {
            let data_ptr = super::read_u64(out_fstring) as usize;
            let cap = (super::read_u64(out_fstring + 8) >> 32) as i32;
            let wide_val = super::wide(canonical);
            if ue5_canonical_ptr(data_ptr) && (wide_val.len() as i32) <= cap {
                unsafe {
                    std::ptr::copy_nonoverlapping(wide_val.as_ptr(), data_ptr as *mut u16, wide_val.len());
                    std::ptr::write_volatile((out_fstring + 8) as *mut i32, wide_val.len() as i32);
                }
            }
        }
    }
}

extern "C" fn supervised_get_setting_value_wrapper(
    this: usize,
    out_fstring: usize,
    setting_fname: u32,
    default_fstring: usize,
) -> usize {
    let real_addr = REAL_SUPERVISED_GET_SETTING_VALUE.load(Ordering::Relaxed);
    if real_addr == 0 {
        return out_fstring;
    }
    let find_addr = REAL_SUPERVISED_FIND_SETTING.load(Ordering::Relaxed);
    if find_addr != 0 {
        let find: extern "C" fn(usize, u32) -> usize = unsafe { std::mem::transmute(find_addr) };
        repair_supervised_option_setting(find(this, setting_fname));
    }
    let real: extern "C" fn(usize, usize, u32, usize) -> usize = unsafe { std::mem::transmute(real_addr) };
    let ret = real(this, out_fstring, setting_fname, default_fstring);
    normalize_supervised_fstring_out(out_fstring);
    ret
}

extern "C" fn supervised_get_setting_limit_wrapper(
    this: usize,
    out_fstring: usize,
    setting_fname: u32,
    default_fstring: usize,
) -> usize {
    let real_addr = REAL_SUPERVISED_GET_SETTING_LIMIT.load(Ordering::Relaxed);
    if real_addr == 0 {
        return out_fstring;
    }
    let find_addr = REAL_SUPERVISED_FIND_SETTING.load(Ordering::Relaxed);
    if find_addr != 0 {
        let find: extern "C" fn(usize, u32) -> usize = unsafe { std::mem::transmute(find_addr) };
        repair_supervised_option_setting(find(this, setting_fname));
    }
    let real: extern "C" fn(usize, usize, u32, usize) -> usize = unsafe { std::mem::transmute(real_addr) };
    let ret = real(this, out_fstring, setting_fname, default_fstring);
    normalize_supervised_fstring_out(out_fstring);
    ret
}

fn hook_supervised_get_setting_value(module: usize) {
    let find_slot = module + SUPERVISED_MANAGER_VTABLE_RVA + SUPERVISED_FIND_SETTING_SLOT;
    let find_target = module + SUPERVISED_FIND_SETTING_RVA;
    if super::read_bytes(find_slot, 8) == find_target.to_le_bytes() {
        REAL_SUPERVISED_FIND_SETTING.store(find_target, Ordering::Relaxed);
        if write_pointer_patch(find_slot, supervised_find_setting_wrapper as *const () as usize) {
            super::log("modern build: SupervisedSettingsManager::FindSettingByName (+0x310) hooked (repairing empty option limits)");
        }
    } else {
        super::log("modern build: SupervisedSettingsManager::FindSettingByName (+0x310) slot did not match");
    }

    let val_slot = module + SUPERVISED_MANAGER_VTABLE_RVA + SUPERVISED_GET_SETTING_VALUE_SLOT;
    let val_target = module + SUPERVISED_GET_SETTING_VALUE_RVA;
    if super::read_bytes(val_slot, 8) == val_target.to_le_bytes() {
        REAL_SUPERVISED_GET_SETTING_VALUE.store(val_target, Ordering::Relaxed);
        if write_pointer_patch(val_slot, supervised_get_setting_value_wrapper as *const () as usize) {
            super::log("modern build: SupervisedSettingsManager::GetSettingValue (+0x318) hooked (normalizing voice option tokens)");
        }
    } else {
        super::log("modern build: SupervisedSettingsManager::GetSettingValue (+0x318) slot did not match");
    }

    let lim_slot = module + SUPERVISED_MANAGER_VTABLE_RVA + SUPERVISED_GET_SETTING_LIMIT_SLOT;
    let lim_target = module + SUPERVISED_GET_SETTING_LIMIT_RVA;
    if super::read_bytes(lim_slot, 8) == lim_target.to_le_bytes() {
        REAL_SUPERVISED_GET_SETTING_LIMIT.store(lim_target, Ordering::Relaxed);
        if write_pointer_patch(lim_slot, supervised_get_setting_limit_wrapper as *const () as usize) {
            super::log("modern build: SupervisedSettingsManager::GetSettingLimit (+0x328) hooked (normalizing voice option tokens)");
        }
    } else {
        super::log("modern build: SupervisedSettingsManager::GetSettingLimit (+0x328) slot did not match");
    }
}

const SETTING_REGISTRY_ON_INIT_SLOT_RVA: usize = 0xd8c4ae0;
const SETTING_REGISTRY_ON_INIT_RVA: usize = 0x259ed40;
const SETTING_REGISTRY_REGISTER_RVA: usize = 0x259f038;
const SETTING_COLLECTION_NEW_RVA: usize = 0x25bfd94;
const SETTING_COLLECTION_CLASS_RVA: usize = 0x117cc588;
const SETTING_COLLECTION_SET_DEVNAME_RVA: usize = 0x3cc2db0;
const FTEXT_FROM_STRING_RVA: usize = 0x2736ac0;
const FTEXT_ASSIGN_RVA: usize = 0x3cc322c;
const FTEXT_DTOR_RVA: usize = 0xf244f4;
const FSTRING_DTOR_RVA: usize = 0xf2b520;
const FNAME_FROM_WIDE_RVA: usize = 0x10933bc;
const SETTINGS_TAB_LOOKUP_RVA: usize = 0xa661918;
const SETTINGS_TAB_LOOKUP_PROLOGUE: [u8; 16] = [
    0x8b, 0x02, 0x4c, 0x8b, 0xd1, 0x44, 0x0f, 0xb7,
    0xc8, 0x44, 0x8b, 0xc0, 0x41, 0xc1, 0xe8, 0x10,
];
const TAB_LABEL_INFO_CTOR_RVA: usize = 0x25b3880;
const TAB_LABEL_INFO_COPY_RVA: usize = 0x25b3140;
const CREATE_TEX_FROM_IMAGE_RVA: usize = 0x64494a8;
const CREATE_TEX_FROM_IMAGE_PROLOGUE: [u8; 16] = [
    0x48, 0x89, 0x5c, 0x24, 0x10, 0x57, 0x48, 0x83,
    0xec, 0x60, 0x48, 0x8b, 0xd9, 0x48, 0x8d, 0x54,
];
const FSLATE_BRUSH_CTOR_RVA: usize = 0x14a9870;
const FSLATE_BRUSH_CTOR_PROLOGUE: [u8; 16] = [
    0xc7, 0x41, 0x11, 0x03, 0x00, 0x00, 0x00, 0x48,
    0x8d, 0x05, 0x8a, 0xfa, 0x70, 0x0b, 0x48, 0x89,
];
const FSLATE_BRUSH_DTOR_RVA: usize = 0x14a9c18;
const FSLATE_BRUSH_DTOR_PROLOGUE: [u8; 16] = [
    0x48, 0x8d, 0x05, 0xe9, 0xf6, 0x70, 0x0b, 0x48,
    0x89, 0x01, 0x48, 0x81, 0xc1, 0xb0, 0x00, 0x00,
];
const RETRORA_ICON_WHITE_64_BGRA: &[u8] = include_bytes!("../assets/retrora-icon-white-64.bgra");

#[repr(C)]
struct Ue5ImageView {
    size_x: i32,
    size_y: i32,
    num_slices: i32,
    format: u8,
    gamma_space: u8,
    _pad: [u8; 2],
    raw_data: *const u8,
}

static REAL_SETTING_REGISTRY_ON_INIT: AtomicUsize = AtomicUsize::new(0);
static REAL_SETTINGS_TAB_LOOKUP: AtomicUsize = AtomicUsize::new(0);
static RETRORA_SETTINGS_TAB_ID: AtomicU32 = AtomicU32::new(0);
static RETRORA_SETTINGS_TAB_INFO: AtomicUsize = AtomicUsize::new(0);
static RETRORA_SETTINGS_ICON_TEX: AtomicUsize = AtomicUsize::new(0);
static SETTING_REGISTRY_MODULE: AtomicUsize = AtomicUsize::new(0);

fn ue5_retrora_settings_icon_texture(module: usize) -> usize {
    let cached = RETRORA_SETTINGS_ICON_TEX.load(Ordering::Acquire);
    if cached != 0 {
        return cached;
    }
    let fn_addr = module + CREATE_TEX_FROM_IMAGE_RVA;
    if super::read_bytes(fn_addr, CREATE_TEX_FROM_IMAGE_PROLOGUE.len()) != CREATE_TEX_FROM_IMAGE_PROLOGUE {
        super::log("retrora settings tab: CreateTexture2DFromImage prologue mismatch");
        return 0;
    }
    let view = Ue5ImageView {
        size_x: 64,
        size_y: 64,
        num_slices: 1,
        format: 1, // ERawImageFormat::BGRA8
        gamma_space: 2, // EGammaSpace::sRGB
        _pad: [0, 0],
        raw_data: RETRORA_ICON_WHITE_64_BGRA.as_ptr(),
    };
    let create_tex: extern "C" fn(*const Ue5ImageView) -> usize = unsafe { std::mem::transmute(fn_addr) };
    let tex = create_tex(&view);
    if !ue5_canonical_ptr(tex) {
        super::log("retrora settings tab: CreateTexture2DFromImage returned null");
        return 0;
    }
    let _ = ue5_add_to_root(tex);
    RETRORA_SETTINGS_ICON_TEX.store(tex, Ordering::Release);
    super::log(&format!("retrora settings tab: created white Retrora icon texture {tex:#x} (64x64 BGRA8)"));
    tex
}

fn ue5_retrora_settings_tab_info(tab_data: usize, real_lookup: extern "C" fn(usize, *const u32) -> usize) -> usize {
    let cached = RETRORA_SETTINGS_TAB_INFO.load(Ordering::Acquire);
    if cached != 0 {
        return cached;
    }
    let module = SETTING_REGISTRY_MODULE.load(Ordering::Relaxed);
    if module == 0 || !ue5_canonical_ptr(tab_data) {
        return 0;
    }
    let fname_ctor: extern "C" fn(*mut u64, *const u16, u32) -> *mut u64 =
        unsafe { std::mem::transmute(module + FNAME_FROM_WIDE_RVA) };
    let mut account_fname = 0u64;
    fname_ctor(&mut account_fname, super::wide("AccountCollection").as_ptr(), 1);
    let account = real_lookup(tab_data, &account_fname as *const u64 as *const u32);
    if !ue5_canonical_ptr(account) {
        return 0;
    }
    let mut info = Box::new([0u8; 0x130]);
    unsafe {
        std::ptr::copy_nonoverlapping(account as *const u8, info.as_mut_ptr(), 0x20);
        std::ptr::write_unaligned(info.as_mut_ptr() as *mut u32, RETRORA_SETTINGS_TAB_ID.load(Ordering::Relaxed));
        let order = std::ptr::read_unaligned((account + 4) as *const i32);
        std::ptr::write_unaligned(info.as_mut_ptr().add(4) as *mut i32, order.saturating_add(1));
        std::ptr::write_bytes(info.as_mut_ptr().add(8), 0, 0x10);
    }
    let label = unsafe { info.as_mut_ptr().add(0x20) };
    let label_ctor: extern "C" fn(*mut u8) = unsafe { std::mem::transmute(module + TAB_LABEL_INFO_CTOR_RVA) };
    let label_copy: extern "C" fn(*mut u8, usize) = unsafe { std::mem::transmute(module + TAB_LABEL_INFO_COPY_RVA) };
    label_ctor(label);
    label_copy(label, account + 0x20);
    let from_wide = ue5_code_at(UE5_FSTRING_FROM_WIDE_RVA, UE5_FSTRING_FROM_WIDE_CODE);
    if from_wide != 0 {
        let fstr_ctor: extern "C" fn(*mut [u64; 2], *const u16) -> *mut [u64; 2] = unsafe { std::mem::transmute(from_wide) };
        let ftext_from_fstr: extern "C" fn(*mut [u64; 3], *const [u64; 2]) -> *mut [u64; 3] =
            unsafe { std::mem::transmute(module + FTEXT_FROM_STRING_RVA) };
        let ftext_assign: extern "C" fn(*mut [u64; 3], *const [u64; 3]) =
            unsafe { std::mem::transmute(module + FTEXT_ASSIGN_RVA) };
        let ftext_dtor: extern "C" fn(*mut [u64; 3]) = unsafe { std::mem::transmute(module + FTEXT_DTOR_RVA) };
        let fstr_dtor: extern "C" fn(*mut [u64; 2]) = unsafe { std::mem::transmute(module + FSTRING_DTOR_RVA) };
        let mut name = [0u64; 2];
        fstr_ctor(&mut name, super::wide("Retrora").as_ptr());
        let mut display = [0u64; 3];
        ftext_from_fstr(&mut display, &name);
        ftext_assign(label as *mut [u64; 3], &display);
        ftext_dtor(&mut display);
        fstr_dtor(&mut name);
    }
    let tex = ue5_retrora_settings_icon_texture(module);
    if tex != 0
        && super::read_bytes(module + FSLATE_BRUSH_DTOR_RVA, FSLATE_BRUSH_DTOR_PROLOGUE.len()) == FSLATE_BRUSH_DTOR_PROLOGUE
        && super::read_bytes(module + FSLATE_BRUSH_CTOR_RVA, FSLATE_BRUSH_CTOR_PROLOGUE.len()) == FSLATE_BRUSH_CTOR_PROLOGUE
    {
        let brush = unsafe { label.add(0x20) };
        let brush_dtor: extern "C" fn(*mut u8) = unsafe { std::mem::transmute(module + FSLATE_BRUSH_DTOR_RVA) };
        let brush_ctor: extern "C" fn(*mut u8) = unsafe { std::mem::transmute(module + FSLATE_BRUSH_CTOR_RVA) };
        let fstr_dtor: extern "C" fn(*mut [u64; 2]) = unsafe { std::mem::transmute(module + FSTRING_DTOR_RVA) };
        unsafe {
            let saved_size = std::ptr::read_unaligned(label.add(0x38) as *const [u8; 8]);
            brush_dtor(brush);
            brush_ctor(brush);
            std::ptr::write_unaligned(label.add(0x38) as *mut [u8; 8], saved_size);
            let flags = brush.add(0x10);
            std::ptr::write_unaligned(flags, std::ptr::read_unaligned(flags) | 0x02); // bHasUObject
            std::ptr::write_unaligned(brush.add(0x11), 3u8); // DrawAs = Image
            std::ptr::write_unaligned(brush.add(0x14), 1u8); // ImageType = FullColor
            std::ptr::write_unaligned(brush.add(0x90) as *mut usize, tex); // ResourceObject
            std::ptr::write_unaligned(brush.add(0x98) as *mut u64, 0u64); // ResourceName = NAME_None
            fstr_dtor(label.add(0xf0) as *mut [u64; 2]);
            std::ptr::write_bytes(label.add(0xe0), 0, 0x20); // clear IconResource TSoftObjectPtr
        }
    }
    let entry = Box::into_raw(info) as usize;
    if RETRORA_SETTINGS_TAB_INFO.compare_exchange(0, entry, Ordering::AcqRel, Ordering::Acquire).is_ok() {
        entry
    } else {
        RETRORA_SETTINGS_TAB_INFO.load(Ordering::Acquire)
    }
}

extern "C" fn ue5_settings_tab_lookup_wrapper(tab_data: usize, fname: *const u32) -> usize {
    let real = REAL_SETTINGS_TAB_LOOKUP.load(Ordering::Acquire);
    if real == 0 {
        return 0;
    }
    let lookup: extern "C" fn(usize, *const u32) -> usize = unsafe { std::mem::transmute(real) };
    if fname.is_null() {
        return lookup(tab_data, fname);
    }
    let tab_id = unsafe { std::ptr::read_unaligned(fname) };
    let want = RETRORA_SETTINGS_TAB_ID.load(Ordering::Relaxed);
    static LOOKUP_LOGS: AtomicU32 = AtomicU32::new(0);
    if tab_id != want {
        if LOOKUP_LOGS.fetch_add(1, Ordering::Relaxed) < 20 {
            super::log(&format!("retrora settings tab: FindTab miss id={tab_id:#x} want={want:#x} tab_data={tab_data:#x}"));
        }
        return lookup(tab_data, fname);
    }
    let custom = ue5_retrora_settings_tab_info(tab_data, lookup);
    super::log(&format!("retrora settings tab: FindTab HIT id={tab_id:#x} custom={custom:#x}"));
    if custom != 0 { custom } else { lookup(tab_data, fname) }
}

extern "C" fn ue5_setting_registry_on_init_wrapper(this: usize, local_player: usize) {
    let real = REAL_SETTING_REGISTRY_ON_INIT.load(Ordering::Relaxed);
    if real != 0 {
        let f: extern "C" fn(usize, usize) = unsafe { std::mem::transmute(real) };
        f(this, local_player);
    }
    let module = SETTING_REGISTRY_MODULE.load(Ordering::Relaxed);
    if module == 0 || !ue5_canonical_ptr(this) {
        return;
    }
    let top_count = (super::read_u64(this + 0xa8) & 0xffff_ffff) as u32;
    let account_col = super::read_u64(this + 0x150) as usize;
    super::log(&format!(
        "retrora settings tab: OnInitialize completed (registry={this:#x}, top_level={top_count}, account_col={account_col:#x})"
    ));
    if !super::retrora_settings::load_settings().enabled {
        return;
    }
    let class_ptr = super::read_u64(module + SETTING_COLLECTION_CLASS_RVA) as usize;
    let new_col_addr = module + SETTING_COLLECTION_NEW_RVA;
    let set_name_addr = module + SETTING_COLLECTION_SET_DEVNAME_RVA;
    let register_addr = module + SETTING_REGISTRY_REGISTER_RVA;
    let from_wide_addr = ue5_code_at(UE5_FSTRING_FROM_WIDE_RVA, UE5_FSTRING_FROM_WIDE_CODE);
    if !ue5_canonical_ptr(class_ptr) || from_wide_addr == 0 {
        super::log(&format!(
            "retrora settings tab: class_ptr={class_ptr:#x} from_wide={from_wide_addr:#x} not ready"
        ));
        return;
    }
    let new_col: extern "C" fn(usize) -> usize = unsafe { std::mem::transmute(new_col_addr) };
    let col = new_col(class_ptr);
    if !ue5_canonical_ptr(col) {
        super::log("retrora settings tab: NewObject<UFortSettingCollection> returned null");
        return;
    }
    let fstr_ctor: extern "C" fn(*mut [u64; 2], *const u16) -> *mut [u64; 2] =
        unsafe { std::mem::transmute(from_wide_addr) };
    let set_name: extern "C" fn(usize, *const [u64; 2]) -> usize =
        unsafe { std::mem::transmute(set_name_addr) };
    let ftext_from_fstr: extern "C" fn(*mut [u64; 3], *const [u64; 2]) -> *mut [u64; 3] =
        unsafe { std::mem::transmute(module + FTEXT_FROM_STRING_RVA) };
    let ftext_assign: extern "C" fn(*mut [u64; 3], *const [u64; 3]) =
        unsafe { std::mem::transmute(module + FTEXT_ASSIGN_RVA) };
    let ftext_dtor: extern "C" fn(*mut [u64; 3]) =
        unsafe { std::mem::transmute(module + FTEXT_DTOR_RVA) };
    let fstr_dtor: extern "C" fn(*mut [u64; 2]) =
        unsafe { std::mem::transmute(module + FSTRING_DTOR_RVA) };
    let register: extern "C" fn(usize, usize) =
        unsafe { std::mem::transmute(register_addr) };

    let mut name_fstr = [0u64; 2];
    let wide_name = super::wide("RetroraCollection");
    fstr_ctor(&mut name_fstr, wide_name.as_ptr());
    set_name(col + 0x88, &name_fstr);
    fstr_dtor(&mut name_fstr);

    let mut disp_fstr = [0u64; 2];
    let wide_disp = super::wide("Retrora");
    fstr_ctor(&mut disp_fstr, wide_disp.as_ptr());
    let mut disp_ftext = [0u64; 3];
    ftext_from_fstr(&mut disp_ftext, &disp_fstr);
    ftext_assign((col + 0x98) as *mut [u64; 3], &disp_ftext);
    ftext_dtor(&mut disp_ftext);
    fstr_dtor(&mut disp_fstr);

    if ue5_canonical_ptr(local_player) {
        let col_vt = super::read_u64(col) as usize;
        let init_fn = if col_vt > 0x10000 { super::read_u64(col_vt + 0x2b8) as usize } else { 0 };
        if ue5_canonical_ptr(init_fn) {
            let init: extern "C" fn(usize, usize) = unsafe { std::mem::transmute(init_fn) };
            init(col, local_player);
        }
    }

    let child_count = populate_retrora_settings_children(module, class_ptr, col, local_player);

    register(this, col);
    let after_count = (super::read_u64(this + 0xa8) & 0xffff_ffff) as u32;
    let col_fname = super::read_u64(col + 0x88) as u32;
    let want_fname = RETRORA_SETTINGS_TAB_ID.load(Ordering::Relaxed);
    super::log(&format!(
        "retrora settings tab: registered RetroraCollection col={col:#x} col_fname={col_fname:#x} want={want_fname:#x} children={child_count} (top_level {top_count} -> {after_count})"
    ));
}

const SETTING_ADD_RVA: usize = 0x19c57d4;
const SETTING_NEW_SUBCOL_RVA: usize = 0x25bfd94;
const SETTING_NEW_BOOL_RVA: usize = 0x27be6ec;
const SETTING_NEW_ENUM_RVA: usize = 0x267c984;
const SETTING_ADD_DYN_OPT_RVA: usize = 0x1a75ad0;
const SETTING_BOOL_SET_DEF_RVA: usize = 0x1a75850;
const SETTING_OPT_FSTR_ASSIGN_RVA: usize = 0x1d2e4d4;
const SETTING_DS_STARTUP_RVA: usize = 0x19c4db0;

#[repr(C)]
struct RetroraDataSource {
    vtable: *const [usize; 6],
    key: u8, // 0=simple_edit, 1=simple_build, 2=zero_latency, 3=show_ping, 4=stretched_res, 5=max_fps
}

#[repr(C)]
struct RetroraRefCtrl {
    vtable: *const [usize; 3],
    shared: std::sync::atomic::AtomicI32,
    weak: std::sync::atomic::AtomicI32,
}

extern "C" fn ds_noop(_this: usize) {}
extern "C" fn ds_dtor(this: usize, _flags: u32) -> usize { this }
extern "C" fn ds_resolve(_this: usize, _lp: usize) -> u8 { 1 }

fn retrora_setting_get_string(key: u8) -> String {
    let s = super::retrora_settings::load_settings();
    match key {
        0 => if s.simple_edit { "true" } else { "false" }.into(),
        1 => if s.simple_build { "true" } else { "false" }.into(),
        2 => if s.zero_latency { "true" } else { "false" }.into(),
        3 => if s.show_ping { "true" } else { "false" }.into(),
        4 => if !s.stretched_res {
            "off".into()
        } else {
            format!("{}x{}", s.stretched_width, s.stretched_height)
        },
        5 => s.max_fps.to_string(),
        _ => "false".into(),
    }
}

fn retrora_setting_set_string(key: u8, val: &str) {
    let mut s = super::retrora_settings::load_settings();
    let truthy = val.eq_ignore_ascii_case("true") || val == "1";
    match key {
        0 => s.simple_edit = truthy,
        1 => s.simple_build = truthy,
        2 => s.zero_latency = truthy,
        3 => s.show_ping = truthy,
        4 => match val {
            "1440x1080" => { s.stretched_res = true; s.stretched_width = 1440; s.stretched_height = 1080; }
            "1600x1080" => { s.stretched_res = true; s.stretched_width = 1600; s.stretched_height = 1080; }
            "1720x1080" => { s.stretched_res = true; s.stretched_width = 1720; s.stretched_height = 1080; }
            _ => { s.stretched_res = false; }
        },
        5 => s.max_fps = val.trim().parse::<u32>().unwrap_or(0),
        _ => return,
    }
    super::retrora_settings::save_settings(s);
    super::log(&format!("retrora settings tab: updated key={key} -> {val}"));
}

extern "C" fn ds_get_value(this: usize, out_fstr: *mut [u64; 2], _lp: usize) -> *mut [u64; 2] {
    let from_wide = ue5_code_at(UE5_FSTRING_FROM_WIDE_RVA, UE5_FSTRING_FROM_WIDE_CODE);
    if out_fstr.is_null() {
        return out_fstr;
    }
    unsafe { *out_fstr = [0, 0]; }
    if from_wide == 0 || !ue5_canonical_ptr(this) {
        return out_fstr;
    }
    let key = unsafe { (*(this as *const RetroraDataSource)).key };
    let val = retrora_setting_get_string(key);
    let wide = super::wide(&val);
    let fstr_ctor: extern "C" fn(*mut [u64; 2], *const u16) -> *mut [u64; 2] =
        unsafe { std::mem::transmute(from_wide) };
    fstr_ctor(out_fstr, wide.as_ptr());
    out_fstr
}

extern "C" fn ds_set_value(this: usize, _lp: usize, in_fstr: *const [u64; 2]) {
    if !ue5_canonical_ptr(this) || in_fstr.is_null() {
        return;
    }
    let key = unsafe { (*(this as *const RetroraDataSource)).key };
    if let Some((_, _, chars)) = ue5_read_fstring_utf16(in_fstr as usize) {
        let val: String = chars.iter().copied().take_while(|c| *c != 0)
            .map(|c| char::from_u32(c as u32).unwrap_or('?')).collect();
        retrora_setting_set_string(key, &val);
    }
}

extern "C" fn ds_to_string(this: usize, out_fstr: *mut [u64; 2]) -> *mut [u64; 2] {
    ds_get_value(this, out_fstr, 0)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct RetroraSettingsAvailability {
    simple_edit: bool,
    simple_build: bool,
    zero_latency: bool,
    show_ping: bool,
    stretched_res: bool,
    max_fps: bool,
}

/// Returns only the Retrora settings that the running Fortnite version does NOT already ship
/// natively (e.g. `Frame Rate Limit` is already in `VIDEO`, `Simple Edit` became native in
/// `v33.00`, and `Simple Build` became native in `v39.00–v40.10`).
fn retrora_settings_for_version(major: u32) -> RetroraSettingsAvailability {
    RetroraSettingsAvailability {
        simple_edit: major < 33,
        simple_build: major < 39,
        zero_latency: true,
        show_ping: true,
        stretched_res: true,
        max_fps: major == 0,
    }
}

fn populate_retrora_settings_children(module: usize, class_ptr: usize, root_col: usize, local_player: usize) -> u32 {
    let major = release_major(module).unwrap_or(28);
    let avail = retrora_settings_for_version(major);
    let from_wide_addr = ue5_code_at(UE5_FSTRING_FROM_WIDE_RVA, UE5_FSTRING_FROM_WIDE_CODE);
    if from_wide_addr == 0 {
        return 0;
    }
    let add_setting: extern "C" fn(usize, usize, u8) = unsafe { std::mem::transmute(module + SETTING_ADD_RVA) };
    let new_subcol: extern "C" fn(usize) -> usize = unsafe { std::mem::transmute(module + SETTING_NEW_SUBCOL_RVA) };
    let new_bool: extern "C" fn(usize) -> usize = unsafe { std::mem::transmute(module + SETTING_NEW_BOOL_RVA) };
    let new_enum: extern "C" fn(usize) -> usize = unsafe { std::mem::transmute(module + SETTING_NEW_ENUM_RVA) };
    let add_opt: extern "C" fn(usize, *mut [u64; 2], *mut [u64; 3]) = unsafe { std::mem::transmute(module + SETTING_ADD_DYN_OPT_RVA) };
    let bool_def: extern "C" fn(usize, u8) = unsafe { std::mem::transmute(module + SETTING_BOOL_SET_DEF_RVA) };
    let opt_fstr: extern "C" fn(usize, *mut [u64; 2]) -> usize = unsafe { std::mem::transmute(module + SETTING_OPT_FSTR_ASSIGN_RVA) };
    let fstr_ctor: extern "C" fn(*mut [u64; 2], *const u16) -> *mut [u64; 2] = unsafe { std::mem::transmute(from_wide_addr) };
    let fstr_dtor: extern "C" fn(*mut [u64; 2]) = unsafe { std::mem::transmute(module + FSTRING_DTOR_RVA) };
    let set_name: extern "C" fn(usize, *const [u64; 2]) -> usize = unsafe { std::mem::transmute(module + SETTING_COLLECTION_SET_DEVNAME_RVA) };
    let ftext_from_fstr: extern "C" fn(*mut [u64; 3], *const [u64; 2]) -> *mut [u64; 3] = unsafe { std::mem::transmute(module + FTEXT_FROM_STRING_RVA) };
    let ftext_assign: extern "C" fn(*mut [u64; 3], *const [u64; 3]) = unsafe { std::mem::transmute(module + FTEXT_ASSIGN_RVA) };
    let ftext_dtor: extern "C" fn(*mut [u64; 3]) = unsafe { std::mem::transmute(module + FTEXT_DTOR_RVA) };

    let set_meta = |obj: usize, dev: &str, disp: &str, desc: &str| {
        let mut dev_s = [0u64; 2];
        let wdev = super::wide(dev);
        fstr_ctor(&mut dev_s, wdev.as_ptr());
        set_name(obj + 0x88, &dev_s);
        fstr_dtor(&mut dev_s);

        let mut d_s = [0u64; 2];
        let wd = super::wide(disp);
        fstr_ctor(&mut d_s, wd.as_ptr());
        let mut d_t = [0u64; 3];
        ftext_from_fstr(&mut d_t, &d_s);
        ftext_assign((obj + 0x98) as *mut [u64; 3], &d_t);
        ftext_dtor(&mut d_t);
        fstr_dtor(&mut d_s);

        let mut r_s = [0u64; 2];
        let wr = super::wide(desc);
        fstr_ctor(&mut r_s, wr.as_ptr());
        let mut r_t = [0u64; 3];
        ftext_from_fstr(&mut r_t, &r_s);
        ftext_assign((obj + 0xb8) as *mut [u64; 3], &r_t);
        ftext_dtor(&mut r_t);
        fstr_dtor(&mut r_s);
    };

    let make_ds = |key: u8| -> (usize, usize) {
        let vtable = Box::leak(Box::new([
            ds_dtor as *const () as usize,
            module + SETTING_DS_STARTUP_RVA,
            ds_resolve as *const () as usize,
            ds_get_value as *const () as usize,
            ds_set_value as *const () as usize,
            ds_to_string as *const () as usize,
        ]));
        let ds = Box::leak(Box::new(RetroraDataSource { vtable, key }));
        let ref_vt = Box::leak(Box::new([
            ds_noop as *const () as usize,
            ds_noop as *const () as usize,
            ds_noop as *const () as usize,
        ]));
        let ref_ctrl = Box::leak(Box::new(RetroraRefCtrl {
            vtable: ref_vt,
            shared: std::sync::atomic::AtomicI32::new(0x4000_0000),
            weak: std::sync::atomic::AtomicI32::new(0x4000_0000),
        }));
        (ds as *mut RetroraDataSource as usize, ref_ctrl as *mut RetroraRefCtrl as usize)
    };

    let wire_setting = |setting: usize, key: u8| {
        let (ds, rc) = make_ds(key);
        unsafe {
            std::ptr::write_volatile((setting + 0x188) as *mut usize, ds);
            std::ptr::write_volatile((setting + 0x190) as *mut usize, rc);
            std::ptr::write_volatile((setting + 0x198) as *mut usize, ds);
            std::ptr::write_volatile((setting + 0x1a0) as *mut usize, rc);
        }
        if ue5_canonical_ptr(local_player) {
            let vt = super::read_u64(setting) as usize;
            let init_fn = if vt > 0x10000 { super::read_u64(vt + 0x2b8) as usize } else { 0 };
            if ue5_canonical_ptr(init_fn) {
                let init: extern "C" fn(usize, usize) = unsafe { std::mem::transmute(init_fn) };
                init(setting, local_player);
            }
        }
    };

    let mut added = 0u32;
    if avail.simple_edit || avail.simple_build {
        let gp_col = new_subcol(class_ptr);
        if ue5_canonical_ptr(gp_col) {
            set_meta(gp_col, "RetroraGameplayHeader", "GAMEPLAY", "Modern Fortnite gameplay features missing in this version.");
            if ue5_canonical_ptr(local_player) {
                let vt = super::read_u64(gp_col) as usize;
                let init_fn = if vt > 0x10000 { super::read_u64(vt + 0x2b8) as usize } else { 0 };
                if ue5_canonical_ptr(init_fn) {
                    let init: extern "C" fn(usize, usize) = unsafe { std::mem::transmute(init_fn) };
                    init(gp_col, local_player);
                }
            }
            for (enabled, key, dev, disp, desc, def) in [
                (avail.simple_edit, 0u8, "RetroraSimpleEdit", "Simple Edit", "Single-tap edit helper (native in v33.00+, added here for older builds).", false),
                (avail.simple_build, 1u8, "RetroraSimpleBuild", "Simple Build", "Simplified building input assistant (native in v39+/v40.10, added here for older builds).", false),
            ] {
                if !enabled {
                    continue;
                }
                let st = new_bool(class_ptr);
                if ue5_canonical_ptr(st) {
                    set_meta(st, dev, disp, desc);
                    bool_def(st, u8::from(def));
                    wire_setting(st, key);
                    add_setting(gp_col, st, 0);
                    added += 1;
                }
            }
            add_setting(root_col, gp_col, 0);
        }
    }

    let perf_col = new_subcol(class_ptr);
    if ue5_canonical_ptr(perf_col) {
        set_meta(perf_col, "RetroraPerformanceHeader", "PERFORMANCE & DISPLAY", "Retrora-only latency, ping badge, and stretched resolution options.");
        if ue5_canonical_ptr(local_player) {
            let vt = super::read_u64(perf_col) as usize;
            let init_fn = if vt > 0x10000 { super::read_u64(vt + 0x2b8) as usize } else { 0 };
            if ue5_canonical_ptr(init_fn) {
                let init: extern "C" fn(usize, usize) = unsafe { std::mem::transmute(init_fn) };
                init(perf_col, local_player);
            }
        }
        for (enabled, key, dev, disp, desc, def) in [
            (avail.zero_latency, 2u8, "RetroraZeroLatency", "Zero Latency Mode", "Enable 1ms timer resolution and high process priority.", true),
            (avail.show_ping, 3u8, "RetroraShowPing", "Show Ping HUD", "Show the compact Retrora ping-only badge during matches.", true),
        ] {
            if !enabled {
                continue;
            }
            let st = new_bool(class_ptr);
            if ue5_canonical_ptr(st) {
                set_meta(st, dev, disp, desc);
                bool_def(st, u8::from(def));
                wire_setting(st, key);
                add_setting(perf_col, st, 0);
                added += 1;
            }
        }
        let add_enum = |dev: &str, disp: &str, desc: &str, key: u8, def_val: &str, opts: &[(&str, &str)]| -> bool {
            let st = new_enum(class_ptr);
            if !ue5_canonical_ptr(st) {
                return false;
            }
            set_meta(st, dev, disp, desc);
            for (v, label) in opts {
                let mut v_s = [0u64; 2];
                let wv = super::wide(v);
                fstr_ctor(&mut v_s, wv.as_ptr());
                let mut l_s = [0u64; 2];
                let wl = super::wide(label);
                fstr_ctor(&mut l_s, wl.as_ptr());
                let mut l_t = [0u64; 3];
                ftext_from_fstr(&mut l_t, &l_s);
                fstr_dtor(&mut l_s);
                // AddDynamicOption consumes both v_s and l_t by value.
                add_opt(st, &mut v_s, &mut l_t);
            }
            let mut def_s = [0u64; 2];
            let wd = super::wide(def_val);
            fstr_ctor(&mut def_s, wd.as_ptr());
            opt_fstr(st + 0x1a8, &mut def_s);
            fstr_dtor(&mut def_s);
            wire_setting(st, key);
            add_setting(perf_col, st, 0);
            true
        };
        if avail.stretched_res && add_enum("RetroraStretchedRes", "Stretched Resolution", "Choose a competitive stretched resolution.", 4, "off", &[
            ("off", "Off"),
            ("1440x1080", "1440x1080 (4:3)"),
            ("1600x1080", "1600x1080"),
            ("1720x1080", "1720x1080"),
        ]) {
            added += 1;
        }
        if avail.max_fps && add_enum("RetroraMaxFps", "Max FPS Limit", "Override Fortnite's frame rate limit.", 5, "0", &[
            ("0", "Unlimited"),
            ("60", "60 FPS"),
            ("120", "120 FPS"),
            ("144", "144 FPS"),
            ("165", "165 FPS"),
            ("240", "240 FPS"),
            ("360", "360 FPS"),
        ]) {
            added += 1;
        }
        add_setting(root_col, perf_col, 0);
    }
    super::log(&format!(
        "retrora settings tab: version major={major} -> {} non-duplicate setting(s) (max_fps={}, simple_edit={}, simple_build={})",
        added, avail.max_fps, avail.simple_edit, avail.simple_build
    ));
    added
}

const FRONTEND_NULL_310_RVA: usize = 0xa6752c4;
const FRONTEND_NULL_310_PROLOGUE: [u8; 16] = [
    0x48, 0x8b, 0xc4, 0x48, 0x89, 0x58, 0x10, 0x48,
    0x89, 0x68, 0x18, 0x48, 0x89, 0x70, 0x20, 0x57,
];
static REAL_FRONTEND_NULL_310: AtomicUsize = AtomicUsize::new(0);

extern "C" fn ue5_guard_frontend_null_310_wrapper(this: usize) {
    if !ue5_canonical_ptr(this) {
        return;
    }
    let skip_check = unsafe { std::ptr::read_volatile((this + 0x2f0) as *const u8) } != 0;
    if !skip_check && !ue5_canonical_ptr(super::read_u64(this + 0x310) as usize) {
        super::log("modern build: skipped Frontend teardown null deref at +0xa6752c4 ([this+0x310] == 0)");
        return;
    }
    let real = REAL_FRONTEND_NULL_310.load(Ordering::Relaxed);
    if real != 0 {
        let f: extern "C" fn(usize) = unsafe { std::mem::transmute(real) };
        f(this);
    }
}

fn guard_frontend_null_310(module: usize) {
    let site = module + FRONTEND_NULL_310_RVA;
    if super::read_bytes(site, FRONTEND_NULL_310_PROLOGUE.len()) != FRONTEND_NULL_310_PROLOGUE {
        super::log("modern build: +0xa6752c4 prologue did not match; null guard skipped");
        return;
    }
    match unsafe { super::detour(site, FRONTEND_NULL_310_PROLOGUE.len(), ue5_guard_frontend_null_310_wrapper as *const () as usize) } {
        Ok(tramp) => {
            REAL_FRONTEND_NULL_310.store(tramp, Ordering::Relaxed);
            super::log("modern build: guarded Frontend teardown null deref (+0xa6752c4)");
        }
        Err(err) => super::log(&format!("modern build: +0xa6752c4 null guard failed: {err}")),
    }
}

fn hook_retrora_settings_registry(module: usize) {
    guard_frontend_null_310(module);
    SETTING_REGISTRY_MODULE.store(module, Ordering::Relaxed);
    if super::retrora_settings::load_settings().enabled {
        let mut tab_name = 0u64;
        let fname_ctor: extern "C" fn(*mut u64, *const u16, u32) -> *mut u64 =
            unsafe { std::mem::transmute(module + FNAME_FROM_WIDE_RVA) };
        fname_ctor(&mut tab_name, super::wide("RetroraCollection").as_ptr(), 1);
        RETRORA_SETTINGS_TAB_ID.store(tab_name as u32, Ordering::Relaxed);
        let lookup = module + SETTINGS_TAB_LOOKUP_RVA;
        if super::read_bytes(lookup, SETTINGS_TAB_LOOKUP_PROLOGUE.len()) == SETTINGS_TAB_LOOKUP_PROLOGUE {
            match unsafe { super::detour(lookup, SETTINGS_TAB_LOOKUP_PROLOGUE.len(), ue5_settings_tab_lookup_wrapper as *const () as usize) } {
                Ok(real) => {
                    REAL_SETTINGS_TAB_LOOKUP.store(real, Ordering::Release);
                    super::log("retrora settings tab: FindTab metadata lookup hooked");
                }
                Err(err) => super::log(&format!("retrora settings tab: FindTab hook failed: {err}")),
            }
        } else {
            super::log("retrora settings tab: FindTab prologue did not match");
        }
    }
    let slot = module + SETTING_REGISTRY_ON_INIT_SLOT_RVA;
    let target = module + SETTING_REGISTRY_ON_INIT_RVA;
    if super::read_bytes(slot, 8) != target.to_le_bytes() {
        super::log("retrora settings tab: OnInitialize vtable slot did not match");
        return;
    }
    REAL_SETTING_REGISTRY_ON_INIT.store(target, Ordering::Relaxed);
    if write_pointer_patch(slot, ue5_setting_registry_on_init_wrapper as *const () as usize) {
        super::log("retrora settings tab: UFortGameSettingRegistry::OnInitialize (+0xd8c4ae0) hooked");
    }

}

fn hide_parental_controls_ui(module: usize) {
    let disable_parental = should_disable_parental_controls();
    hook_supervised_get_setting_value(module);
    if disable_parental {
        disable_supervised_manager_slot(module, SUPERVISED_CONTROLS_ACTIVE_SLOT, SUPERVISED_CONTROLS_ACTIVE_RVA);
        disable_supervised_manager_slot(module, SUPERVISED_CONTROLS_ENABLED_SLOT, SUPERVISED_CONTROLS_ENABLED_RVA);
        // Note: do NOT disable slot +0x2d0 (`0x1d81040`); disabling it breaks SupervisedSettingsManager
        // readiness for Panel_VoiceChat, leaving the Voice Chat button stuck on `VOICE CHAT [{OPTION}]`.
        disable_supervised_manager_slot(module, SUPERVISED_UNDER_18_SLOT, SUPERVISED_UNDER_18_RVA);
        force_voice_parental_permission_everybody(module);
        // Deferred until Frontend UEngine::Browse so UE5 critical sections and GUObjectArray are initialized.
    } else {
        super::log("modern build: Parental Controls UI kept enabled per launcher setting (disable-parental.json); still enabling Retrora voice/text chat routes");
    }
    for patch in PARENTAL_CODE_PATCHES {
        let lower = patch.name.to_ascii_lowercase();
        let is_chat_route = lower.contains("vrr ") || lower.contains("kws ") || lower.contains("text chat");
        if !disable_parental && !is_chat_route {
            continue;
        }
        let site = module + patch.rva;
        let outcome = if super::read_bytes(site, patch.original.len()) == patch.original
            && write_code_patch(site, patch.replacement)
        {
            "patched"
        } else {
            "was not patched"
        };
        super::log(&format!("modern build: {} {outcome} (rva {:#x})", patch.name, patch.rva));
    }
}

fn helios_creative_try_spawn(gm: usize, gs: usize, pc: usize, attempts: u32, now: usize) {
    if UE5_PAWN_SPAWNED.compare_exchange(attempts, attempts + 1, Ordering::Relaxed, Ordering::Relaxed).is_err() {
        return;
    }
    helios_creative_guard_tag_recursion();
    let is_boxfight = helios_playlist_is_boxfight(&helios_current_playlist());
    if is_boxfight {
        ensure_buildfight_arena(gs, pc);
    } else {
        ensure_creative_island_platform(gs, pc);
    }
    UE5_PLAYLIST_LOADED_AT_MS.store(now, Ordering::Relaxed);
    ue5_ensure_player_hero_type(pc);
    let spawn_pos = helios_creative_spawn(attempts as usize);
    super::log(&format!(
        "modern build: Creative RestartPlayerAtTransform(gm={gm:#x}, pc={pc:#x}, pos=({},{},{}))",
        spawn_pos[0], spawn_pos[1], spawn_pos[2]
    ));
    let spawned = ue5_restart_player_at(gm, pc, spawn_pos);
    super::log(&format!("modern build: Creative RestartPlayerAtTransform done; pawn={spawned:#x}"));
    if spawned <= 0x10000 {
        return;
    }
    helios_creative_keep_playing(gm, gs, pc, spawned);
    if is_boxfight {
        ue5_set_actor_pose(spawned, HELIOS_BUILDFIGHT_SPAWN, 90.0);
        ue5_restore_player_camera(pc, spawned);
    } else {
        ue5_set_actor_pose(spawned, HELIOS_CREATIVE_ISLAND_SPAWN, 0.0);
        ue5_restore_player_camera(pc, spawned);
    }
}

fn helios_toss_active() -> bool {
    helios_playlist_is_toss(&helios_current_playlist())
}

fn helios_extract_playlist_from_target(target: &str) -> Option<String> {
    let mut found = None;
    let mut link_mnemonic = None;
    for part in target.split(['?', '&']) {
        if let Some((k, v)) = part.split_once('=') {
            let trimmed = v.trim();
            if trimmed.is_empty() {
                continue;
            }
            if k.eq_ignore_ascii_case("playlist") {
                found = Some(trimmed.to_string());
            } else if k.eq_ignore_ascii_case("linkid") || k.eq_ignore_ascii_case("mnemonic") {
                link_mnemonic = Some(trimmed.to_string());
            }
        }
    }
    // Custom Retrora playlists (`playlist_retrora_boxfight`, `playlist_retrora_shatterpoint`) use cooked
    // base playlists so 28.01 accepts them; preserve the custom Retrora mnemonic from linkId/URL.
    if link_mnemonic
        .as_deref()
        .is_some_and(|m| m.to_ascii_lowercase().contains("boxfight"))
        || target.to_ascii_lowercase().contains("boxfight")
    {
        return Some("playlist_retrora_boxfight".to_string());
    }
    if link_mnemonic
        .as_deref()
        .is_some_and(|m| {
            let l = m.to_ascii_lowercase();
            l.contains("shatterpoint") || l.contains("blitz")
        })
        || {
            let l = target.to_ascii_lowercase();
            l.contains("shatterpoint") || l.contains("blitz")
        }
    {
        let m_lower = link_mnemonic.as_deref().unwrap_or("").to_ascii_lowercase();
        let t_lower = target.to_ascii_lowercase();
        let is_zb = m_lower.contains("shatterpoint_zb")
            || m_lower.contains("zerobuild")
            || m_lower.contains("nobuild")
            || m_lower.ends_with("_zb")
            || t_lower.contains("shatterpoint_zb")
            || t_lower.contains("nobuildbr");
        return Some(if is_zb {
            "playlist_retrora_shatterpoint_zb".to_string()
        } else {
            "playlist_retrora_shatterpoint".to_string()
        });
    }
    found.or(link_mnemonic)
}

fn helios_store_playlist_from_target(target: &str) {
    if let Some(playlist) = helios_extract_playlist_from_target(target) {
        if let Ok(mut slot) = UE5_HELIOS_PLAYLIST.lock() {
            *slot = playlist;
        }
    }
}

fn helios_playlist_squad_size(playlist: &str) -> usize {
    let lower = playlist.to_ascii_lowercase();
    if lower.contains("solo") {
        1
    } else if lower.contains("duo") {
        2
    } else if lower.contains("trio") {
        3
    } else if lower.contains("squad") {
        4
    } else {
        1
    }
}

fn helios_fill_option_from_settings(text: &str) -> Option<bool> {
    for line in text.lines() {
        let trimmed = line.trim();
        let Some((key, value)) = trimmed.split_once('=') else {
            continue;
        };
        if key.trim().eq_ignore_ascii_case("LastSelectedFillOption") {
            let value = value.trim();
            if value.eq_ignore_ascii_case("true") || value == "1" {
                return Some(true);
            }
            if value.eq_ignore_ascii_case("false") || value == "0" {
                return Some(false);
            }
        }
    }
    None
}

fn helios_squad_fill_enabled() -> Option<bool> {
    let path = std::env::var("LOCALAPPDATA").ok().map(|dir| {
        std::path::PathBuf::from(dir)
            .join("FortniteGame")
            .join("Saved")
            .join("Config")
            .join("WindowsClient")
            .join("GameUserSettings.ini")
    })?;
    let text = std::fs::read_to_string(path).ok()?;
    helios_fill_option_from_settings(&text)
}

fn helios_fill_teammates_enabled(playlist: &str, fill: Option<bool>) -> bool {
    helios_playlist_squad_size(playlist) > 1 && fill == Some(true)
}

fn helios_fill_bot_teammate_slots(squad_size: usize, overlay_humans: usize) -> usize {
    squad_size.saturating_sub(1).saturating_sub(overlay_humans)
}

fn helios_live_pawn_recorded() -> bool {
    UE5_MATCH_PAWN_SEEN.load(Ordering::Relaxed) != 0 || UE5_LOCAL_PAWN.load(Ordering::Relaxed) > 0x10000
}

fn helios_match_pawn_locked(stage: u32) -> bool {
    let _ = stage;
    helios_live_pawn_recorded()
}

fn helios_restart_at_transform_allowed(stage: u32, warmup_ms: usize) -> bool {
    if helios_live_pawn_recorded() {
        return false;
    }
    stage == HELIOS_STAGE_STARTER || (stage == HELIOS_STAGE_MATCH && warmup_ms == 0)
}

fn helios_prematch_loadout() -> bool {
    helios_loadout_kind(
        UE5_WARMUP_STAGE.load(Ordering::Relaxed),
        helios_warmup_duration_ms(),
        false,
    ) == 1
}

fn helios_should_block_building() -> bool {
    helios_zero_build_active() || helios_prematch_loadout()
}

fn helios_is_building_tool_guid(guid_word: u32) -> bool {
    (0x2801_0010..=0x2801_0014).contains(&guid_word)
}

fn reset_helios_bus() {
    let actor = UE5_BUS_ACTOR.swap(0, Ordering::Relaxed);
    let logic = UE5_PHASE_LOGIC.load(Ordering::Relaxed);
    if ue5_is_object_alive(logic) {
        ue5_tarray_clear_keep_storage(logic + PHASE_LOGIC_AIRCRAFTS);
    }
    if ue5_is_object_alive(actor) {
        unsafe { std::ptr::write_volatile((actor + 0x14c) as *mut u8, 3) };
        destroy_helios_pawn(actor);
        super::log(&format!("modern build: Battle Bus removed={}", !ue5_is_object_alive(actor)));
    }
    UE5_BUS_START_MS.store(0, Ordering::Relaxed);
    UE5_DROP_START_MS.store(0, Ordering::Relaxed);
    UE5_BUS_RIDER.store(0, Ordering::Relaxed);
}

fn ue5_read_fstring_utf16(addr: usize) -> Option<(usize, i32, Vec<u16>)> {
    let data = super::read_u64(addr) as usize;
    let header = super::read_bytes(addr + 8, 8);
    if data <= 0x10000 || data & 1 != 0 || header.len() < 8 {
        return None;
    }
    let num = i32::from_le_bytes(header[0..4].try_into().ok()?);
    let max = i32::from_le_bytes(header[4..8].try_into().ok()?);
    if num < 2 || num > 64 || max < num || max > 256 {
        return None;
    }
    let bytes = super::read_bytes(data, (num as usize) * 2);
    if bytes.len() < (num as usize) * 2 {
        return None;
    }
    let mut chars = Vec::with_capacity(num as usize);
    for chunk in bytes.chunks_exact(2) {
        chars.push(u16::from_le_bytes([chunk[0], chunk[1]]));
    }
    Some((data, max, chars))
}

fn should_restore_display_name(current: &str, wanted: &str) -> bool {
    !wanted.is_empty() && current != wanted && current.eq_ignore_ascii_case(wanted)
}

fn ue5_restore_display_name(pc: usize) {
    static CHECKED_MS: AtomicUsize = AtomicUsize::new(0);
    let now = super::now_ms();
    if now.saturating_sub(CHECKED_MS.load(Ordering::Relaxed)) < 1_000 {
        return;
    }
    CHECKED_MS.store(now, Ordering::Relaxed);
    let wanted = UE5_EQUIPPED_LOADOUT
        .lock()
        .ok()
        .and_then(|slot| slot.as_ref().map(|eq| eq.display_name.clone()))
        .unwrap_or_default();
    if wanted.is_empty() || pc <= 0x10000 {
        return;
    }
    let ps = super::read_u64(pc + 0x298) as usize;
    if ps <= 0x10000 {
        return;
    }
    let mut encoded: Vec<u16> = wanted.encode_utf16().collect();
    encoded.push(0);
    let mut updated = 0usize;
    for off in (0x200..0x900).step_by(8) {
        let Some((data, max, chars)) = ue5_read_fstring_utf16(ps + off) else { continue };
        let current: String = chars
            .iter()
            .copied()
            .filter(|c| *c != 0)
            .map(|c| char::from_u32(c as u32).unwrap_or('?'))
            .collect();
        if !should_restore_display_name(&current, &wanted) || encoded.len() as i32 > max {
            continue;
        }
        unsafe {
            for (i, unit) in encoded.iter().enumerate() {
                std::ptr::write_volatile((data + i * 2) as *mut u16, *unit);
            }
            std::ptr::write_volatile((ps + off + 8) as *mut i32, encoded.len() as i32);
        }
        updated += 1;
    }
    if updated > 0 {
        static LOGGED: AtomicU32 = AtomicU32::new(0);
        if LOGGED.swap(1, Ordering::Relaxed) == 0 {
            super::log(&format!(
                "modern build: restored in-match display name {wanted} ({updated} field(s))"
            ));
        }
    }
}

#[repr(C, align(16))]
struct Ue5Vec3([f64; 4]);

fn ue5_set_actor_location_only(actor: usize, pos: [f64; 3]) {
    if !ue5_canonical_ptr(actor) {
        return;
    }
    let set_location = UE5_SET_ACTOR_LOC.load(Ordering::Relaxed);
    if set_location == 0 {
        return;
    }
    let target = Ue5Vec3([pos[0], pos[1], pos[2], 0.0]);
    let set_location: extern "C" fn(usize, *const Ue5Vec3, u8, usize, u8) -> u8 =
        unsafe { std::mem::transmute(set_location) };
    set_location(actor, &target, 0, 0, 1);
}

fn ue5_set_actor_pose(actor: usize, pos: [f64; 3], yaw: f64) {
    if actor <= 0x10000 {
        return;
    }
    ue5_set_actor_location_only(actor, pos);
    let set_rot_addr = UE5_SET_ACTOR_ROT.load(Ordering::Relaxed);
    if set_rot_addr != 0 {
        let aligned_rot = Ue5Vec3([0.0, yaw, 0.0, 0.0]);
        let sr: extern "C" fn(usize, *const Ue5Vec3, u8) = unsafe { std::mem::transmute(set_rot_addr) };
        sr(actor, &aligned_rot, 1);
    }
}

fn ue5_set_actor_yaw(actor: usize, yaw: f64) {
    let set_rotation = UE5_SET_ACTOR_ROT.load(Ordering::Relaxed);
    if set_rotation == 0 || !ue5_canonical_ptr(actor) {
        return;
    }
    let rotation = Ue5Vec3([0.0, yaw, 0.0, 0.0]);
    let set_rotation: extern "C" fn(usize, *const Ue5Vec3, u8) = unsafe { std::mem::transmute(set_rotation) };
    set_rotation(actor, &rotation, 0);
}

fn ue5_stop_anim_montage(pawn: usize) {
    if !ue5_is_object_alive(pawn) {
        return;
    }
    let vt = super::read_u64(pawn) as usize;
    let stop_montage = super::read_u64(vt + 0x8e0) as usize;
    if stop_montage > 0x10000 {
        let stop_montage: extern "C" fn(usize, usize) = unsafe { std::mem::transmute(stop_montage) };
        stop_montage(pawn, 0);
    }
}

fn helios_warmup_heading(now_ms: u64, slot: usize, from_home: [f64; 2]) -> f64 {
    if from_home[0].hypot(from_home[1]) > HELIOS_WARMUP_ROAM_RADIUS {
        return (-from_home[1]).atan2(-from_home[0]);
    }
    let leg = now_ms / HELIOS_WARMUP_LEG_MS + slot as u64 * 5;
    (leg as f64 * 2.4) % std::f64::consts::TAU
}

fn helios_warmup_bot_dances(slot: usize) -> bool {
    slot % 4 == 3
}

fn ue5_restart_player_at(gm: usize, pc: usize, pos: [f64; 3]) -> usize {
    if !ue5_canonical_ptr(gm) || !ue5_canonical_ptr(pc) {
        return 0;
    }
    let vt = super::read_u64(gm) as usize;
    let restart_xform_fn = if vt != 0 { super::read_u64(vt + 0x888) as usize } else { 0 };
    if restart_xform_fn == 0 {
        return 0;
    }
    #[repr(C, align(16))]
    struct FTransform5 {
        rot: [f64; 4],
        trans: [f64; 4],
        scale: [f64; 4],
    }
    let xform = FTransform5 {
        rot: [0.0, 0.0, 0.0, 1.0],
        trans: [pos[0], pos[1], pos[2], 0.0],
        scale: [1.0, 1.0, 1.0, 0.0],
    };
    let f: extern "C" fn(usize, usize, *const FTransform5) = unsafe { std::mem::transmute(restart_xform_fn) };
    f(gm, pc, &xform);
    super::read_u64(pc + 0x2d0) as usize
}

fn ue5_load_helios_bus_class() -> usize {
    for path in [
        "/Game/Athena/Aircraft/AthenaAircraft.AthenaAircraft_C",
        "/Script/FortniteGame.FortAthenaAircraft",
        "/Game/Athena/Aircraft/Skins/B_BattleBus_Winter_2023.B_BattleBus_Winter_2023_C",
        "/Game/Athena/Aircraft/Skins/B_BattleBus_Booster_Winter.B_BattleBus_Booster_Winter_C",
        "/Game/Athena/Aircraft/Skins/B_StockBattleBus.B_StockBattleBus_C",
        "/BRCosmetics/Athena/Aircraft/Skins/B_StockBattleBus.B_StockBattleBus_C",
    ] {
        let cls = static_load_ue5_object(path);
        if cls > 0x10000 {
            super::log(&format!("modern build: Battle Bus class {path} -> {cls:#x}"));
            return cls;
        }
    }
    0
}

fn ue5_spawn_helios_bus(pc: usize, progress: f64) -> usize {
    let existing = UE5_BUS_ACTOR.load(Ordering::Relaxed);
    if existing > 0x10000 {
        return existing;
    }
    let begin_spawn = UE5_BEGIN_DEFERRED_SPAWN.load(Ordering::Relaxed);
    let finish_spawn = UE5_FINISH_SPAWNING_ACTOR.load(Ordering::Relaxed);
    let cls = ue5_load_helios_bus_class();
    if pc <= 0x10000 || begin_spawn == 0 || finish_spawn == 0 || cls <= 0x10000 {
        super::log("modern build: Battle Bus spawn skipped; class or spawn helpers missing");
        return 0;
    }
    let pos = helios_bus_position(progress);
    let yaw = helios_bus_yaw();
    let half = (yaw * 0.5).to_radians();
    let xform = FTransformBuild {
        rot: [0.0, 0.0, half.sin(), half.cos()],
        trans: [pos[0], pos[1], pos[2], 0.0],
        scale: [1.0, 1.0, 1.0, 0.0],
    };
    let begin_fn: extern "C" fn(usize, *const usize, *const FTransformBuild, u8, usize, u8) -> usize =
        unsafe { std::mem::transmute(begin_spawn) };
    let finish_fn: extern "C" fn(usize, *const FTransformBuild, u8) -> usize =
        unsafe { std::mem::transmute(finish_spawn) };
    let raw = begin_fn(pc, &cls, &xform, 1, 0, 0);
    if raw <= 0x10000 {
        super::log("modern build: Battle Bus BeginDeferredSpawn failed");
        return 0;
    }
    // Keep the visual Battle Bus as SimulatedProxy (1), not Authority (3), so AFortAthenaAircraft::BeginPlay
    // does not trigger server aircraft/game-over elimination logic (`AthenaGameOverWidget`) on boarding.
    unsafe { std::ptr::write_volatile((raw + 0x14c) as *mut u8, 1); }
    let actor = finish_fn(raw, &xform, 0);
    if actor <= 0x10000 {
        super::log("modern build: Battle Bus FinishSpawning failed");
        return 0;
    }
    UE5_BUS_ACTOR.store(actor, Ordering::Relaxed);
    ue5_mark_simulated_proxy(actor);
    ue5_publish_bus_route(actor);
    ue5_bind_helios_bus_to_phase_logic(actor);
    super::log(&format!(
        "modern build: Battle Bus spawned actor={actor:#x} at ({:.0},{:.0},{:.0}) yaw={yaw:.1}",
        pos[0], pos[1], pos[2]
    ));
    actor
}

#[repr(C)]
struct XInputGamepadState {
    packet_number: u32,
    buttons: u16,
    left_trigger: u8,
    right_trigger: u8,
    thumb_left_x: i16,
    thumb_left_y: i16,
    thumb_right_x: i16,
    thumb_right_y: i16,
}

fn helios_gamepad_button_down(button: u16) -> bool {
    let mut get_state = UE5_XINPUT_GET_STATE.load(Ordering::Relaxed);
    if get_state == usize::MAX {
        let dll_name = super::wide("xinput1_4.dll");
        let hmod = unsafe { LoadLibraryW(dll_name.as_ptr()) };
        get_state = if hmod == 0 {
            0
        } else {
            unsafe { GetProcAddress(hmod, b"XInputGetState\0".as_ptr()) }
        };
        UE5_XINPUT_GET_STATE.store(get_state, Ordering::Relaxed);
    }
    if get_state == 0 {
        return false;
    }
    let get_state: unsafe extern "system" fn(u32, *mut XInputGamepadState) -> u32 =
        unsafe { std::mem::transmute(get_state) };
    let mut state = XInputGamepadState {
        packet_number: 0,
        buttons: 0,
        left_trigger: 0,
        right_trigger: 0,
        thumb_left_x: 0,
        thumb_left_y: 0,
        thumb_right_x: 0,
        thumb_right_y: 0,
    };
    unsafe { get_state(0, &mut state) == 0 && state.buttons & button != 0 }
}

fn helios_game_focused() -> bool {
    let hwnd = unsafe { GetForegroundWindow() };
    if hwnd == 0 {
        return false;
    }
    let mut pid = 0u32;
    unsafe { GetWindowThreadProcessId(hwnd, &mut pid) };
    pid == unsafe { GetCurrentProcessId() }
}

fn helios_jump_down() -> bool {
    if !helios_game_focused() {
        return false;
    }
    (unsafe { GetAsyncKeyState(0x20) as u16 & 0x8000 != 0 }) || helios_gamepad_button_down(0x1000)
}

fn helios_thank_pressed() -> bool {
    static HELD: AtomicU32 = AtomicU32::new(0);
    let down = helios_game_focused()
        && ((unsafe { GetAsyncKeyState(0x42) as u16 & 0x8000 != 0 }) || helios_gamepad_button_down(0x0002));
    HELD.swap(u32::from(down), Ordering::Relaxed) == 0 && down
}

fn ue5_thank_bus_driver(pc: usize) {
    if !ue5_canonical_ptr(pc) {
        super::log(&format!("modern build: bus driver not thanked: controller={pc:#x} is not valid"));
        return;
    }
    let state = super::read_u64(pc + 0x298) as usize;
    let thank = super::read_u64(super::read_u64(pc) as usize + CONTROLLER_THANK_BUS_DRIVER) as usize;
    if !ue5_canonical_ptr(state) || thank <= 0x10000 {
        super::log(&format!("modern build: bus driver not thanked: player state={state:#x} function={thank:#x} is not valid"));
        return;
    }
    let thanked = || super::read_bytes(state + PLAYER_STATE_THANKED, 1).first().is_some_and(|bits| bits & 1 != 0);
    if thanked() {
        super::log("modern build: bus driver not thanked: already thanked this match");
        return;
    }
    let thank: extern "C" fn(usize) = unsafe { std::mem::transmute(thank) };
    thank(pc);
    super::log(&format!("modern build: thanked the bus driver recorded={}", thanked()));
}

fn helios_interact_pressed() -> bool {
    static HELD: AtomicU32 = AtomicU32::new(0);
    let down = helios_game_focused()
        && ((unsafe { GetAsyncKeyState(0x45) as u16 & 0x8000 != 0 }) || helios_gamepad_button_down(0x4000));
    HELD.swap(u32::from(down), Ordering::Relaxed) == 0 && down
}

fn distance_to_segment(point: [f64; 3], from: [f64; 3], to: [f64; 3]) -> f64 {
    let line = [to[0] - from[0], to[1] - from[1], to[2] - from[2]];
    let offset = [point[0] - from[0], point[1] - from[1], point[2] - from[2]];
    let length_squared = line.iter().map(|v| v * v).sum::<f64>();
    let along = line.iter().zip(offset).map(|(a, b)| a * b).sum::<f64>();
    let t = if length_squared > 0.0 { (along / length_squared).clamp(0.0, 1.0) } else { 0.0 };
    (0..3).map(|axis| (offset[axis] - line[axis] * t).powi(2)).sum::<f64>().sqrt()
}

fn transform_point(rotation: [f64; 4], origin: [f64; 3], scale: [f64; 3], local: [f64; 3]) -> [f64; 3] {
    let [x, y, z, w] = rotation;
    let v = [local[0] * scale[0], local[1] * scale[1], local[2] * scale[2]];
    let t = [2.0 * (y * v[2] - z * v[1]), 2.0 * (z * v[0] - x * v[2]), 2.0 * (x * v[1] - y * v[0])];
    [
        origin[0] + v[0] + w * t[0] + y * t[2] - z * t[1],
        origin[1] + v[1] + w * t[1] + z * t[0] - x * t[2],
        origin[2] + v[2] + w * t[2] + x * t[1] - y * t[0],
    ]
}

fn read_doubles<const N: usize>(address: usize) -> Option<[f64; N]> {
    let bytes = super::read_bytes(address, N * 8);
    let mut values = [0.0; N];
    for (value, chunk) in values.iter_mut().zip(bytes.chunks_exact(8)) {
        *value = f64::from_le_bytes(chunk.try_into().ok()?);
    }
    (bytes.len() == N * 8 && values.iter().all(|value| value.is_finite())).then_some(values)
}

fn ue5_spline_world_points(spline: usize) -> Option<Vec<[f64; 3]>> {
    let count = super::read_u64(spline + SPLINE_POINTS + 8) as u32 as usize;
    let points = super::read_u64(spline + SPLINE_POINTS);
    if !(2..=256).contains(&count) || !ue5_canonical_ptr(points) {
        return None;
    }
    let rotation = read_doubles::<4>(spline + 0x230)?;
    let origin = read_doubles::<3>(spline + 0x250)?;
    let scale = read_doubles::<3>(spline + 0x270)?;
    (0..count)
        .map(|index| Some(transform_point(rotation, origin, scale, read_doubles::<3>(points + index * SPLINE_POINT_STRIDE + 8)?)))
        .collect()
}

fn ue5_zipline_reach(zipline: usize, spline_class: usize, at: [f64; 3]) -> Option<(f64, usize)> {
    if ue5_is_a(zipline, spline_class) {
        let spline = super::read_u64(zipline + ZIPLINE_SPLINE);
        let points = ue5_is_object_alive(spline).then(|| ue5_spline_world_points(spline)).flatten();
        let nearest = points
            .and_then(|points| points.windows(2).map(|pair| distance_to_segment(at, pair[0], pair[1])).reduce(f64::min));
        if let Some(nearest) = nearest {
            return Some((nearest, spline));
        }
    }
    let base = ue5_actor_location(zipline)?;
    let side = (at[0] - base[0]).hypot(at[1] - base[1]);
    let within_height = (at[2] - base[2]).abs() <= ASCENDER_HEIGHT;
    within_height.then(|| (side, super::read_u64(zipline + 0x198)))
}

fn ue5_log_zipline_candidates(ziplines: &[usize], at: [f64; 3]) {
    let spline_class = static_load_ue5_object_once("/Script/FortniteGame.FortAthenaSplineZipline");
    if spline_class == 0 {
        return;
    }
    for zipline in ziplines.iter().copied().filter(|zipline| ue5_is_object_alive(*zipline)).take(ZIPLINE_LOG_LIMIT) {
        let spline = if ue5_is_a(zipline, spline_class) { super::read_u64(zipline + ZIPLINE_SPLINE) } else { 0 };
        let points = ue5_is_object_alive(spline).then(|| ue5_spline_world_points(spline)).flatten();
        let shape = match points {
            Some(points) => format!("spline points={} first={:.0?} last={:.0?}", points.len(), points[0], points[points.len() - 1]),
            None if spline != 0 => {
                format!("spline {spline:#x} points unreadable count={}", super::read_u64(spline + SPLINE_POINTS + 8) as u32)
            }
            None => "no spline".to_string(),
        };
        let reach = ue5_zipline_reach(zipline, spline_class, at).map_or("none".to_string(), |(reach, _)| format!("{reach:.0}"));
        super::log(&format!("modern build: zipline candidate {zipline:#x} {shape} reach={reach} limit={ZIPLINE_REACH:.0}"));
    }
}

#[derive(Default)]
struct ZiplineScan {
    cursor: usize,
    next_pass_ms: usize,
    verdicts: std::collections::HashMap<usize, bool>,
    passing: Vec<usize>,
    found: Vec<usize>,
}

static ZIPLINE_SCAN: std::sync::LazyLock<std::sync::Mutex<ZiplineScan>> = std::sync::LazyLock::new(Default::default);
const ZIPLINE_SCAN_STEP: usize = 1_000;
const ZIPLINE_SCAN_COOLDOWN_MS: usize = 5_000;
const UE5_TEMPLATE_FLAGS: u32 = 0x30;

fn next_scan_range(cursor: usize, count: usize, step: usize) -> (std::ops::Range<usize>, bool) {
    let start = if cursor >= count { 0 } else { cursor };
    let chunk_end = (start | 0xffff) + 1;
    let end = (start + step).min(count).min(chunk_end);
    (start..end, end >= count)
}

fn tick_zipline_scan(pawn: usize) {
    let base_class = static_load_ue5_object_once("/Script/FortniteGame.FortAthenaZiplineBase");
    let objects = UE5_GUOBJECT_ARRAY_OBJECTS.load(Ordering::Relaxed);
    let count = super::read_u64(objects + 0x14) as u32 as usize;
    if base_class == 0 || count == 0 {
        return;
    }
    let Ok(mut guard) = ZIPLINE_SCAN.lock() else { return };
    let scan = &mut *guard;
    let now = super::now_ms();
    if scan.cursor == 0 && now < scan.next_pass_ms {
        return;
    }
    let (range, finished) = next_scan_range(scan.cursor, count, ZIPLINE_SCAN_STEP);
    let chunk = super::read_u64(super::read_u64(objects) + (range.start >> 16) * 8);
    let items = super::read_bytes(chunk + (range.start & 0xffff) * 24, range.len() * 24);
    for item in items.chunks_exact(24) {
        let object = usize::from_le_bytes(item[..8].try_into().unwrap_or_default());
        let flags = u32::from_le_bytes(item[8..12].try_into().unwrap_or_default());
        if !ue5_canonical_ptr(object) || flags & (UE5_FLAG_GARBAGE | UE5_FLAGS_UNREACHABLE) != 0 {
            continue;
        }
        let class = unsafe { std::ptr::read_volatile((object + 0x10) as *const usize) };
        let is_zipline = *scan.verdicts.entry(class).or_insert_with(|| ue5_is_a(object, base_class));
        if is_zipline && unsafe { std::ptr::read_volatile((object + 8) as *const u32) } & UE5_TEMPLATE_FLAGS == 0 {
            scan.passing.push(object);
        }
    }
    scan.cursor = range.end;
    if finished {
        scan.cursor = 0;
        scan.next_pass_ms = now.saturating_add(ZIPLINE_SCAN_COOLDOWN_MS);
        let previous = scan.found.len();
        scan.found = std::mem::take(&mut scan.passing);
        if scan.found.len() != previous {
            super::log(&format!("modern build: ziplines loaded near the player: {} (was {previous})", scan.found.len()));
            if let Some(at) = ue5_actor_location(pawn) {
                ue5_log_zipline_candidates(&scan.found, at);
            }
        }
    }
}

fn static_load_ue5_object_once(path: &'static str) -> usize {
    static LOADED: std::sync::Mutex<Vec<(&str, usize)>> = std::sync::Mutex::new(Vec::new());
    let Ok(mut loaded) = LOADED.lock() else { return 0 };
    if let Some((_, object)) = loaded.iter().find(|(known, _)| *known == path) {
        return *object;
    }
    let object = static_load_ue5_object(path);
    if object != 0 {
        loaded.push((path, object));
    }
    object
}
fn tick_helios_zipline(pawn: usize) {
    tick_zipline_scan(pawn);
    if !helios_interact_pressed() || !ue5_is_object_alive(pawn) || super::read_bytes(pawn + PAWN_IS_ZIPLINING, 1) != [0] {
        return;
    }
    let begin = ue5_code_at(BEGIN_ZIPLINING_RVA, BEGIN_ZIPLINING_CODE);
    let base_class = static_load_ue5_object_once("/Script/FortniteGame.FortAthenaZiplineBase");
    let spline_class = static_load_ue5_object_once("/Script/FortniteGame.FortAthenaSplineZipline");
    let Some(at) = ue5_actor_location(pawn) else { return };
    if begin == 0 || base_class == 0 || spline_class == 0 {
        super::log("modern build: zipline start is not available in this build");
        return;
    }
    let ziplines: Vec<usize> = ZIPLINE_SCAN
        .lock()
        .map(|scan| scan.found.iter().copied().filter(|zipline| ue5_is_object_alive(*zipline) && ue5_is_a(*zipline, base_class)).collect())
        .unwrap_or_default();
    let mut reachable: Vec<_> = ziplines
        .iter()
        .filter_map(|zipline| ue5_zipline_reach(*zipline, spline_class, at).map(|(reach, part)| (reach, *zipline, part)))
        .collect();
    reachable.sort_by(|a, b| a.0.total_cmp(&b.0));
    let nearby: Vec<String> = reachable
        .iter()
        .take(4)
        .map(|(reach, zipline, _)| format!("{reach:.0} from base {:.0?}", ue5_actor_location(*zipline).unwrap_or_default()))
        .collect();
    super::log(&format!("modern build: zipline search from {at:.0?} -> {}", nearby.join("; ")));
    let Some(&(reach, zipline, part)) = reachable.first() else {
        super::log(&format!("modern build: no zipline placed near the player ({} loaded)", ziplines.len()));
        return;
    };
    let enabled = super::read_bytes(zipline + ZIPLINE_ENABLED, 1) == [1];
    let mesh = super::read_u64(pawn + PAWN_MESH);
    if reach <= ZIPLINE_REACH && ue5_is_object_alive(mesh) && ue5_is_object_alive(part) {
        let begin: extern "C" fn(usize, usize, usize, usize) = unsafe { std::mem::transmute(begin) };
        let role = super::read_bytes(pawn + 0x14c, 1).first().copied().unwrap_or(3);
        unsafe { std::ptr::write_volatile((pawn + 0x14c) as *mut u8, 2); }
        begin(pawn, zipline, mesh, part);
        unsafe { std::ptr::write_volatile((pawn + 0x14c) as *mut u8, role); }
    }
    super::log(&format!(
        "modern build: zipline {zipline:#x} is {reach:.0} units away, enabled={enabled}, {} loaded, riding={}",
        ziplines.len(),
        super::read_bytes(pawn + PAWN_IS_ZIPLINING, 1) == [1]
    ));
}

fn helios_jump_pressed() -> bool {
    let down = helios_jump_down();
    let was = UE5_JUMP_HELD.swap(if down { 1 } else { 0 }, Ordering::Relaxed) != 0;
    down && !was
}

fn helios_bus_ride_position(progress: f64) -> [f64; 3] {
    let pos = helios_bus_position(progress);
    [pos[0], pos[1], pos[2] + HELIOS_BUS_RIDE_OFFSET]
}

fn helios_bus_exit_position(progress: f64) -> [f64; 3] {
    let pos = helios_bus_position(progress);
    [pos[0], pos[1], pos[2] + HELIOS_BUS_EXIT_OFFSET]
}

fn begin_helios_bus_drop(pc: usize, player_pawn: usize, now: usize, reason: &str) {
    let elapsed = helios_bus_elapsed_ms(now);
    let exit = helios_bus_exit_position(helios_bus_progress(elapsed));
    UE5_DROP_START_MS.store(now, Ordering::Relaxed);
    UE5_WARMUP_STAGE.store(HELIOS_STAGE_DROP, Ordering::Relaxed);
    if player_pawn > 0x10000 {
        ue5_leave_helios_bus(pc, player_pawn, exit);
    }
    super::log(&format!(
        "modern build: Battle Bus {reason} -> skydiving from {exit:.0?} movement_mode={}",
        ue5_movement_mode(player_pawn)
    ));
}

fn reset_helios_match_state() {
    super::retrora_settings::set_in_match(false);
    if let Ok(mut pending) = UE5_PENDING_CUSTOM_PLAYLIST.lock() {
        *pending = None;
    }
    UE5_BROWSE_AT_MS.store(0, Ordering::Relaxed);
    UE5_READY_AT_MS.store(0, Ordering::Relaxed);
    UE5_READY_LOGGED.store(0, Ordering::Relaxed);
    UE5_PAWN_SPAWNED.store(0, Ordering::Relaxed);
    UE5_HELIOS_GM.store(0, Ordering::Relaxed);
    UE5_HELIOS_GS.store(0, Ordering::Relaxed);
    UE5_PLAYER_CONTROLLER.store(0, Ordering::Relaxed);
    UE5_PLAYLIST_LOADED_AT_MS.store(0, Ordering::Relaxed);
    UE5_PAWN_SETUP_FOR.store(0, Ordering::Relaxed);
    UE5_INV_SEEDED_FOR_PC.store(0, Ordering::Relaxed);
    UE5_INV_LOADOUT_KIND.store(0, Ordering::Relaxed);
    UE5_MM_FALLBACK_AT_MS.store(0, Ordering::Relaxed);
    UE5_ABILITIES_GRANTED_FOR_ASC.store(0, Ordering::Relaxed);
    UE5_WARMUP_STAGE.store(0, Ordering::Relaxed);
    UE5_WARMUP_START_MS.store(0, Ordering::Relaxed);
    UE5_LOCAL_PAWN.store(0, Ordering::Relaxed);
    UE5_STREAMING_SOURCE_PAWN.store(0, Ordering::Relaxed);
    UE5_MATCH_PAWN_SEEN.store(0, Ordering::Relaxed);
    UE5_MATCH_BOTS_SPAWNED.store(0, Ordering::Relaxed);
    UE5_MATCH_MUSIC_STARTED.store(0, Ordering::Relaxed);
    UE5_BUILDFIGHT_BUILT.store(0, Ordering::Relaxed);
    UE5_BUILDFIGHT_LOOT_SPAWNED.store(0, Ordering::Relaxed);
    UE5_BUILDFIGHT_ROUNDS_WON.store(0, Ordering::Relaxed);
    UE5_BUILDFIGHT_RESET_AT_MS.store(0, Ordering::Relaxed);
    UE5_BOXFIGHT_ONLINE_SKIPPED_LOGGED.store(0, Ordering::Relaxed);
    UE5_CREATIVE_HAS_SPAWNED.store(0, Ordering::Relaxed);
    CREATIVE_CAM_RESTORED_FOR.store(0, Ordering::Relaxed);
    UE5_CREATIVE_ISLAND_BUILT.store(0, Ordering::Relaxed);
    UE5_CREATIVE_LOOT_SPAWNED.store(0, Ordering::Relaxed);
    UE5_CREATIVE_FLYING.store(0, Ordering::Relaxed);
    UE5_CREATIVE_SPACE_LAST_MS.store(0, Ordering::Relaxed);
    UE5_CREATIVE_SPACE_HELD.store(0, Ordering::Relaxed);
    UE5_CREATIVE_LAST_PAD_MS.store(0, Ordering::Relaxed);
    UE5_CREATIVE_LAST_RIFT_MS.store(0, Ordering::Relaxed);
    if let Ok(mut list) = UE5_CREATIVE_TEMP_BUILDS.lock() { list.clear(); }
    if let Ok(mut list) = UE5_CREATIVE_BUTTONS.lock() { list.clear(); }
    if let Ok(mut list) = UE5_CREATIVE_LAUNCHPADS.lock() { list.clear(); }
    if let Ok(mut list) = UE5_CREATIVE_RIFTS.lock() { list.clear(); }
    UE5_WHEEL_INJECTED_COUNT.store(0, Ordering::Relaxed);
    UE5_MAP_DIAG_LOGGED.store(0, Ordering::Relaxed);
    UE5_MARKER_DIAG_FOR_PC.store(0, Ordering::Relaxed);
    UE5_MAP_ZOOMER_REBUILD_TRIES.store(0, Ordering::Relaxed);
    UE5_EQUIPPED_CHAR_DEF.store(0, Ordering::Relaxed);
    UE5_EQUIPPED_PICKAXE_DEF.store(0, Ordering::Relaxed);
    UE5_EQUIPPED_GLIDER_DEF.store(0, Ordering::Relaxed);
    UE5_EQUIPPED_BACKPACK_DEF.store(0, Ordering::Relaxed);
    UE5_EQUIPPED_CONTRAIL_DEF.store(0, Ordering::Relaxed);
    UE5_FALLBACK_DANCE_DEF.store(0, Ordering::Relaxed);
    if let Ok(mut list) = UE5_EQUIPPED_DANCE_DEFS.lock() { list.clear(); }
    reset_helios_bus();
    reset_match_clock();
    reset_floor_loot();
    UE5_BOTS_SPAWNED_FOR.store(0, Ordering::Relaxed);
    UE5_BOTS_TICK_MS.store(0, Ordering::Relaxed);
    if let Ok(mut slot) = UE5_EQUIPPED_LOADOUT.lock() {
        *slot = None;
    }
    if let Ok(mut st) = UE5_BOTS_STATE.lock() {
        destroy_helios_remote_pawns(&st.bots);
        *st = HeliosBotsState::default();
    }
    super::log("modern build: returned to Frontend; Helios match hooks reset for next Play");
}

fn finish_helios_bus_drop(pc: usize, now: usize) {
    let pawn = super::read_u64(pc + 0x2d0) as usize;
    let initial_target = if pawn > 0x10000 { pawn } else { ue5_saved_local_pawn() };
    // Detach ViewTarget from the Battle Bus BEFORE reset_helios_bus() destroys UE5_BUS_ACTOR.
    UE5_VIEW_TARGET_BUS.store(0, Ordering::Relaxed);
    if ue5_is_object_alive(pc) && ue5_is_object_alive(initial_target) {
        ue5_set_view_target(pc, initial_target, 0.0);
    }
    reset_helios_bus();
    ue5_hide_bus_route_on_map(UE5_HELIOS_GS.load(Ordering::Relaxed));
    destroy_all_helios_bots();
    UE5_BOTS_SPAWNED_FOR.store(0, Ordering::Relaxed);
    UE5_HUD_SYNC_AT_MS.store(now + 250, Ordering::Relaxed);
    UE5_WARMUP_STAGE.store(HELIOS_STAGE_MATCH, Ordering::Relaxed);
    UE5_INV_LOADOUT_KIND.store(0, Ordering::Relaxed);
    UE5_PLAYLIST_LOADED_AT_MS.store(now.saturating_sub(2_000), Ordering::Relaxed);
    if pawn > 0x10000 {
        let cur_mm = ue5_movement_mode(pawn);
        if cur_mm == 6 {
            // Hand off out of skydiving (MOVE_Custom 6) through MOVE_FALLING (3) and never slam
            // straight to MOVE_WALKING, so UE5 runs ProcessLanded() -> OnLanded() -> ClearFallingState().
            if let Some(at) = ue5_actor_location(pawn) {
                let ground = helios_ground(at[0], at[1]).unwrap_or(HELIOS_UNKNOWN_GROUND);
                if at[2] - ground < 120.0 {
                    ue5_set_actor_location_only(pawn, [at[0], at[1], ground + 220.0]);
                }
            }
            ue5_set_movement_mode(pawn, MOVE_FALLING);
            let movement = ue5_character_movement(pawn);
            if movement > 0x10000 {
                unsafe { std::ptr::write_volatile((movement + 0xc8) as *mut f64, -550.0); }
            }
        } else if cur_mm == MOVE_NONE || cur_mm == MOVE_FLYING {
            ue5_set_movement_mode(pawn, MOVE_WALKING);
        }
        // Leave MOVE_FALLING untouched so PhysFalling hits real terrain and clears skydiving natively!
        ue5_set_player_vitals(pawn);
        ue5_restore_display_name(pc);
        ue5_keep_local_player_playing(pc, pawn);
        UE5_LOCAL_PAWN.store(pawn, Ordering::Relaxed);
        UE5_MATCH_PAWN_SEEN.store(1, Ordering::Relaxed);
    } else {
        let saved = ue5_saved_local_pawn();
        if saved != 0 {
            ue5_keep_local_player_playing(pc, saved);
            UE5_MATCH_PAWN_SEEN.store(1, Ordering::Relaxed);
        }
    }
    let landed = ue5_saved_local_pawn();
    if ue5_is_object_alive(pc) && ue5_is_object_alive(landed) {
        seed_helios_inventory(pc, landed, super::read_u64(pc + 0x1e40 + 0x40));
        ue5_restore_player_camera(pc, landed);
        ue5_ensure_pawn_streaming_source(pc, landed);
    }
    super::log(&format!(
        "modern build: Battle Bus drop complete -> player is at {:.0?} movement_mode={}",
        ue5_actor_location(pawn),
        ue5_movement_mode(pawn)
    ));
}

fn ue5_actor_location(actor: usize) -> Option<[f64; 3]> {
    if !ue5_canonical_ptr(actor) {
        return None;
    }
    let root = super::read_u64(actor + 0x198) as usize;
    if !ue5_canonical_ptr(root) {
        return None;
    }
    Some(unsafe { std::ptr::read_volatile((root + 0x250) as *const [f64; 3]) })
}

fn ue5_object_class(obj: usize) -> usize {
    if !ue5_canonical_ptr(obj) {
        return 0;
    }
    let cls = super::read_u64(obj + 0x10) as usize;
    if ue5_canonical_ptr(cls) { cls } else { 0 }
}

fn ue5_phase_logic(gs: usize) -> usize {
    let cached = UE5_PHASE_LOGIC.load(Ordering::Relaxed);
    if cached != 0 && ue5_is_object_alive(cached) && super::read_u64(cached + 0x90) == gs {
        return cached;
    }
    UE5_PHASE_LOGIC.store(0, Ordering::Relaxed);
    let now = super::now_ms();
    if gs <= 0x10000 || now < UE5_PHASE_LOGIC_RETRY_MS.load(Ordering::Relaxed) {
        return 0;
    }
    UE5_PHASE_LOGIC_RETRY_MS.store(now + 30_000, Ordering::Relaxed);
    let found = match ue5_find_component(gs, "GamePhaseLogic") {
        0 => ue5_create_phase_logic(gs),
        existing => existing,
    };
    if found != 0 {
        UE5_PHASE_LOGIC.store(found, Ordering::Relaxed);
        if helios_creative_active() {
            ue5_set_game_phase(found, GAME_PHASE_SAFE_ZONES);
        }
        super::log(&format!("modern build: game phase component -> {found:#x}"));
    } else {
        super::log("modern build: game phase component not found; HUD timers stay unbound");
    }
    found
}

fn ue5_create_phase_logic(gs: usize) -> usize {
    let configured = super::read_u64(gs + GAME_STATE_PHASE_LOGIC_CLASS);
    let is_phase_class = ue5_is_object_alive(configured) && super::object_name(configured).contains("GamePhaseLogic");
    let class = if is_phase_class {
        configured
    } else {
        static_load_ue5_object("/Script/FortniteGame.FortGameStateComponent_BattleRoyaleGamePhaseLogic")
    };
    let add = ue5_code_at(ADD_COMPONENT_RVA, ADD_COMPONENT_CODE);
    let finish = ue5_code_at(FINISH_COMPONENT_RVA, FINISH_COMPONENT_CODE);
    super::log(&format!("modern build: creating game phase component class={class:#x} configured={is_phase_class}"));
    if class == 0 || add == 0 || finish == 0 {
        return 0;
    }
    let transform = FTransformBuild {
        rot: [0.0, 0.0, 0.0, 1.0],
        trans: [0.0; 4],
        scale: [1.0, 1.0, 1.0, 0.0],
    };
    let add: extern "C" fn(usize, *const usize, u8, *const FTransformBuild, u8) -> usize =
        unsafe { std::mem::transmute(add) };
    let finish: extern "C" fn(usize, usize, u8, *const FTransformBuild) = unsafe { std::mem::transmute(finish) };
    let component = add(gs, &class, 0, &transform, 1);
    if !ue5_canonical_ptr(component) {
        return 0;
    }
    let tick_flags = (component + COMPONENT_TICK_FLAGS) as *mut u8;
    unsafe { std::ptr::write_volatile(tick_flags, std::ptr::read_volatile(tick_flags) & !TICK_CAN_EVER_TICK) };
    finish(gs, component, 0, &transform);
    component
}

fn ue5_ensure_pawn_streaming_source(pc: usize, pawn: usize) {
    if !ue5_is_object_alive(pawn) || UE5_STREAMING_SOURCE_PAWN.load(Ordering::Relaxed) == pawn {
        return;
    }
    UE5_STREAMING_SOURCE_PAWN.store(pawn, Ordering::Relaxed);

    let pc_loc = ue5_actor_location(pc);
    let pawn_loc = ue5_actor_location(pawn);
    let existing = ue5_find_component(pawn, "WorldPartitionStreamingSource");
    if existing != 0 {
        super::log(&format!(
            "modern build: pawn streaming source already present component={existing:#x} pawn={pawn:#x} pc_loc={pc_loc:.0?} pawn_loc={pawn_loc:.0?}"
        ));
        return;
    }

    let class = static_load_ue5_object("/Script/Engine.WorldPartitionStreamingSourceComponent");
    let add = ue5_code_at(ADD_COMPONENT_RVA, ADD_COMPONENT_CODE);
    let finish = ue5_code_at(FINISH_COMPONENT_RVA, FINISH_COMPONENT_CODE);
    if class == 0 || add == 0 || finish == 0 {
        super::log(&format!(
            "modern build: pawn streaming source unavailable class={class:#x} add={add:#x} finish={finish:#x} pc_loc={pc_loc:.0?} pawn_loc={pawn_loc:.0?}"
        ));
        return;
    }

    let transform = FTransformBuild {
        rot: [0.0, 0.0, 0.0, 1.0],
        trans: [0.0; 4],
        scale: [1.0, 1.0, 1.0, 0.0],
    };
    let add: extern "C" fn(usize, *const usize, u8, *const FTransformBuild, u8) -> usize =
        unsafe { std::mem::transmute(add) };
    let finish: extern "C" fn(usize, usize, u8, *const FTransformBuild) =
        unsafe { std::mem::transmute(finish) };

    let component = add(pawn, &class, 0, &transform, 1);
    if !ue5_canonical_ptr(component) {
        super::log(&format!(
            "modern build: pawn streaming source add failed component={component:#x} pawn={pawn:#x} pc_loc={pc_loc:.0?} pawn_loc={pawn_loc:.0?}"
        ));
        return;
    }
    // Leave COMPONENT_TICK_FLAGS untouched so World Partition streaming source updates stay intact.
    finish(pawn, component, 0, &transform);
    super::log(&format!(
        "modern build: pawn streaming source attached={} component={component:#x} class={class:#x} pawn={pawn:#x} pc_loc={pc_loc:.0?} pawn_loc={pawn_loc:.0?}",
        ue5_is_object_alive(component)
    ));
}

fn ue5_copy_combat_stats(from: usize, to: usize) {
    for (set_offset, first, last) in COPIED_STAT_SETS {
        let source = super::read_u64(from + set_offset);
        let target = super::read_u64(to + set_offset);
        if source == target || !ue5_is_object_alive(source) || !ue5_is_object_alive(target) {
            continue;
        }
        for stat in (first..=last).step_by(STAT_STRIDE) {
            if super::read_u64(source + stat) != super::read_u64(target + stat) {
                continue;
            }
            unsafe {
                std::ptr::copy_nonoverlapping((source + stat + 8) as *const u8, (target + stat + 8) as *mut u8, STAT_STRIDE - 8);
            }
        }
    }
}

fn ue5_max_health(pawn: usize) -> f32 {
    let health = super::read_u64(pawn + PAWN_HEALTH_SET);
    if !ue5_is_object_alive(health) {
        return -1.0;
    }
    super::read_bytes(health + STAT_MAX_HEALTH + 12, 4).try_into().map(f32::from_le_bytes).unwrap_or(-1.0)
}

fn helios_ground(x: f64, y: f64) -> Option<f64> {
    let float = |at: usize| Some(f32::from_le_bytes(HELIOS_HEIGHTS.get(at..at + 4)?.try_into().ok()?) as f64);
    let count = |at: usize| Some(u32::from_le_bytes(HELIOS_HEIGHTS.get(at..at + 4)?.try_into().ok()?) as usize);
    let (columns, rows) = (count(16)?, count(20)?);
    let fx = (x - float(4)?) / float(12)?;
    let fy = (y - float(8)?) / float(12)?;
    if fx < 0.0 || fy < 0.0 || fx > (columns.saturating_sub(1)) as f64 || fy > (rows.saturating_sub(1)) as f64 {
        return None;
    }
    let sample = |cx: usize, cy: usize| -> Option<f64> {
        if cx >= columns || cy >= rows { return None; }
        let at = 24 + (cy * columns + cx) * 4;
        let h = i16::from_le_bytes(HELIOS_HEIGHTS.get(at..at + 2)?.try_into().ok()?);
        (h != i16::MIN).then_some(h as f64)
    };
    let x0 = fx.floor() as usize;
    let y0 = fy.floor() as usize;
    let x1 = (x0 + 1).min(columns.saturating_sub(1));
    let y1 = (y0 + 1).min(rows.saturating_sub(1));
    let tx = fx - x0 as f64;
    let ty = fy - y0 as f64;
    let (h00, h10, h01, h11) = (sample(x0, y0), sample(x1, y0), sample(x0, y1), sample(x1, y1));
    match (h00, h10, h01, h11) {
        (Some(a), Some(b), Some(c), Some(d)) => {
            let top = a + (b - a) * tx;
            let bot = c + (d - c) * tx;
            Some(top + (bot - top) * ty)
        }
        _ => sample(fx.round() as usize, fy.round() as usize),
    }
}

fn helios_bot_spawn_height(x: f64, y: f64, player_z: f64, is_boss: bool) -> f64 {
    let ground = helios_ground(x, y)
        .filter(|ground| is_boss || (ground - player_z).abs() < HELIOS_BOT_GROUND_TOLERANCE)
        .unwrap_or(player_z);
    ground + HELIOS_BOT_SPAWN_CLEARANCE
}

fn helios_storm_center(landing: [f64; 3]) -> [f64; 2] {
    [landing[0] * 0.4, landing[1] * 0.4]
}

fn ue5_spawn_nearby_bosses(pc: usize, player_pawn: usize, now: usize) {
    static CHECKED_MS: AtomicUsize = AtomicUsize::new(0);
    if now.saturating_sub(CHECKED_MS.load(Ordering::Relaxed)) < 1_000 {
        return;
    }
    CHECKED_MS.store(now, Ordering::Relaxed);
    let Some(player) = ue5_actor_location(player_pawn) else { return };
    let claimed = UE5_BOTS_STATE.lock().ok().and_then(|mut st| {
        let slot = st.pending_bosses.iter().position(|boss| {
            let home = HELIOS_BOSS_HOMES[*boss];
            (player[0] - home[0]).hypot(player[1] - home[1]) < HELIOS_BOSS_SPAWN_RANGE
        })?;
        let boss = st.pending_bosses.remove(slot);
        let team = st.next_team_id;
        let skin = st.next_skin_idx;
        st.next_team_id = st.next_team_id.wrapping_add(1).max(4);
        st.next_skin_idx += 1;
        Some((boss, team, skin))
    });
    let Some((boss, team, skin)) = claimed else { return };
    let home = HELIOS_BOSS_HOMES[boss];
    let (name, poi, weapon) = SOCIETY_BOSSES_CH5S1[boss];
    let difficulty = resolve_current_helios_bot_plan().boss_difficulty;
    let at = [home[0], home[1], player[2]];
    let spec = Some((name, poi, difficulty, weapon));
    let spawned = ue5_spawn_single_helios_bot(pc, player_pawn, at, 0.0, 0.0, team, skin, difficulty.combat_tier(), boss, spec);
    super::log(&format!("modern build: Society Boss {name} at {poi} {home:.0?} spawned={}", spawned.is_some()));
    let mut guards_spawned = 0usize;
    let mut new_bots = Vec::new();
    if let Some(bot) = spawned {
        new_bots.push(bot);
        // Spawn 2 Society Legionnaire bodyguards on the boss's team to protect the POI vault.
        for (gidx, (ox, oy)) in [(420.0, 0.0), (-420.0, 240.0)].iter().enumerate() {
            let gat = [home[0] + ox, home[1] + oy, player[2]];
            let gskin = skin + 1 + gidx;
            if let Some(guard) = ue5_spawn_single_helios_bot(pc, player_pawn, gat, 0.0, 0.0, team, gskin, BotTier::Hard, boss + 10 + gidx, None) {
                new_bots.push(guard);
                guards_spawned += 1;
            }
        }
    }
    if !new_bots.is_empty() {
        super::log(&format!("modern build: Society Boss {name} deployed with {guards_spawned}/2 Legionnaire bodyguards"));
        if let Ok(mut st) = UE5_BOTS_STATE.lock() {
            st.bots.extend(new_bots);
        }
    }
}

type LootOption = (&'static str, i32, u32);
type LootRarity = (&'static str, u32);

const LOOT_WEAPON_ROOT: &str = "/PaprikaCoreWeapons/Items/Weapons/";
const CHEST_RARITY: &[LootRarity] = &[("UC", 4082), ("R", 714), ("VR", 163), ("SR", 41)];
const CHEST_SNIPER_RARITY: &[LootRarity] = &[("UC", 3077), ("R", 5385), ("VR", 1231), ("SR", 308)];
const FLOOR_RARITY: &[LootRarity] = &[("C", 3401), ("UC", 1361), ("R", 238)];
const FLOOR_SNIPER_RARITY: &[LootRarity] = &[("UC", 8511), ("R", 1489)];
const BLITZ_CHEST_RARITY: &[LootRarity] = &[("VR", 55), ("SR", 45)];
const BLITZ_FLOOR_RARITY: &[LootRarity] = &[("R", 35), ("VR", 45), ("SR", 20)];
const SHELL_AMMO: &[LootOption] = &[("/Game/Athena/Items/Ammo/AthenaAmmoDataShells", 4, 1)];
const LIGHT_AMMO: &[LootOption] = &[("/Game/Athena/Items/Ammo/AthenaAmmoDataBulletsLight", 20, 1)];
const MEDIUM_AMMO: &[LootOption] = &[
    ("/Game/Athena/Items/Ammo/AthenaAmmoDataBulletsMedium", 10, 1),
    ("/Game/Athena/Items/Ammo/AthenaAmmoDataBulletsMedium", 14, 1),
    ("/Game/Athena/Items/Ammo/AthenaAmmoDataBulletsMedium", 18, 1),
];
const HEAVY_AMMO: &[LootOption] = &[("/Game/Athena/Items/Ammo/AthenaAmmoDataBulletsHeavy", 6, 1)];
const AMMO_BOX_LOOT: &[LootOption] = &[
    ("/Game/Athena/Items/Ammo/AthenaAmmoDataShells", 4, 5),
    ("/Game/Athena/Items/Ammo/AthenaAmmoDataBulletsLight", 20, 8),
    ("/Game/Athena/Items/Ammo/AthenaAmmoDataBulletsMedium", 10, 10),
    ("/Game/Athena/Items/Ammo/AthenaAmmoDataBulletsMedium", 14, 10),
    ("/Game/Athena/Items/Ammo/AthenaAmmoDataBulletsMedium", 18, 10),
    ("/Game/Athena/Items/Ammo/AthenaAmmoDataBulletsHeavy", 6, 2),
];
const FLOOR_AMMO_LOOT: &[LootOption] = &[
    ("/Game/Athena/Items/Ammo/AthenaAmmoDataBulletsLight", 20, 2532),
    ("/Game/Athena/Items/Ammo/AthenaAmmoDataBulletsMedium", 10, 2278),
    ("/Game/Athena/Items/Ammo/AthenaAmmoDataBulletsMedium", 14, 2278),
    ("/Game/Athena/Items/Ammo/AthenaAmmoDataBulletsMedium", 18, 2278),
    ("/Game/Athena/Items/Ammo/AthenaAmmoDataBulletsHeavy", 6, 633),
];
const MATERIAL_LOOT: &[LootOption] = &[
    ("/Game/Items/ResourcePickups/MetalItemData", 30, 1667),
    ("/Game/Items/ResourcePickups/StoneItemData", 30, 3571),
    ("/Game/Items/ResourcePickups/WoodItemData", 30, 4762),
];
const GOLD_LOOT: &str = "/Game/Items/ResourcePickups/Athena_WadsItemData";
const CHEST_CONSUMABLES: &[LootOption] = &[
    ("/EMPGameplay/Items/EMPGrenade/WID_Athena_Grenade_EMP", 3, 1058),
    ("/Game/Athena/Items/Consumables/ShockwaveGrenade/Athena_ShockGrenade", 2, 962),
    ("/ClusterBombGameplay/Gameplay/WID_Paprika_ClusterBomb", 2, 1250),
    ("/PaprikaConsumables/Gameplay/SlapShot/WID_Paprika_SlapShot", 2, 962),
    ("/GrappleWeapon/Items/GrappleKnife/V2/WID_GrappleKnife_VR", 1, 288),
    ("/BallisticShieldGameplay/Gameplay/WID_Paprika_BallisticShield", 1, 288),
    ("/PaprikaConsumables/Gameplay/BandageRefresh/WID_Paprika_Bandage", 5, 1346),
    ("/PaprikaConsumables/Gameplay/MedRefresh/WID_Paprika_MedBox", 1, 1346),
    ("/PaprikaConsumables/Gameplay/ShieldSmallRefresh/WID_Paprika_ShieldSmall", 3, 1346),
    ("/PaprikaConsumables/Gameplay/ShieldRefresh/WID_Paprika_ShieldPot", 1, 1154),
];
const FLOOR_CONSUMABLES: &[LootOption] = &[
    ("/EMPGameplay/Items/EMPGrenade/WID_Athena_Grenade_EMP", 3, 1429),
    ("/Game/Athena/Items/Consumables/ShockwaveGrenade/Athena_ShockGrenade", 2, 952),
    ("/ClusterBombGameplay/Gameplay/WID_Paprika_ClusterBomb", 2, 1429),
    ("/PaprikaConsumables/Gameplay/SlapShot/WID_Paprika_SlapShot", 2, 952),
    ("/GrappleWeapon/Items/GrappleKnife/V2/WID_GrappleKnife_VR", 1, 190),
    ("/BallisticShieldGameplay/Gameplay/WID_Paprika_BallisticShield", 1, 190),
    ("/PaprikaConsumables/Gameplay/BandageRefresh/WID_Paprika_Bandage", 5, 1905),
    ("/PaprikaConsumables/Gameplay/MedRefresh/WID_Paprika_MedBox", 1, 1143),
    ("/PaprikaConsumables/Gameplay/ShieldSmallRefresh/WID_Paprika_ShieldSmall", 3, 1143),
    ("/PaprikaConsumables/Gameplay/ShieldRefresh/WID_Paprika_ShieldPot", 1, 667),
];

struct WeaponFamily {
    models: &'static [&'static str],
    ammo: &'static [LootOption],
    chest_weight: u32,
    chest_rarity: &'static [LootRarity],
    floor_weight: u32,
    floor_rarity: &'static [LootRarity],
}

const WEAPON_FAMILIES: &[WeaponFamily] = &[
    WeaponFamily {
        models: &["PaprikaAR_DPS/WID_Assault_Paprika_DPS_Athena", "PaprikaAR_Heavy/WID_Assault_Paprika_Heavy_Athena"],
        ammo: MEDIUM_AMMO,
        chest_weight: 600,
        chest_rarity: CHEST_RARITY,
        floor_weight: 124,
        floor_rarity: FLOOR_RARITY,
    },
    WeaponFamily {
        models: &["PaprikaSMG_Burst/WID_SMG_Paprika_Burst_Athena", "PaprikaSMG_DPS/WID_SMG_Paprika_DPS_Athena"],
        ammo: LIGHT_AMMO,
        chest_weight: 400,
        chest_rarity: CHEST_RARITY,
        floor_weight: 78,
        floor_rarity: FLOOR_RARITY,
    },
    WeaponFamily {
        models: &["PaprikaShotgun_Pump/WID_Shotgun_Pump_Paprika_Athena", "PaprikaShotgun_DPS/WID_Shotgun_Auto_Paprika_Athena"],
        ammo: SHELL_AMMO,
        chest_weight: 300,
        chest_rarity: CHEST_RARITY,
        floor_weight: 135,
        floor_rarity: FLOOR_RARITY,
    },
    WeaponFamily {
        models: &["PaprikaPistol/WID_Pistol_Paprika_Auto_Athena"],
        ammo: LIGHT_AMMO,
        chest_weight: 150,
        chest_rarity: CHEST_RARITY,
        floor_weight: 52,
        floor_rarity: FLOOR_RARITY,
    },
    WeaponFamily {
        models: &["PaprikaSniper/WID_Sniper_Paprika_Athena"],
        ammo: HEAVY_AMMO,
        chest_weight: 61,
        chest_rarity: CHEST_SNIPER_RARITY,
        floor_weight: 11,
        floor_rarity: FLOOR_SNIPER_RARITY,
    },
];

const FLOOR_WEAPON_SHARE: u32 = 400;
const FLOOR_CONSUMABLE_SHARE: u32 = 240;
const FLOOR_AMMO_SHARE: u32 = 60;
const FLOOR_MATERIAL_SHARE: u32 = 80;
const FLOOR_EMPTY_SHARE: u32 = 260;

#[derive(Clone, Debug, PartialEq)]
struct LootDrop {
    path: String,
    count: i32,
}

struct LootRoll(u64);

impl LootRoll {
    fn below(&mut self, bound: u32) -> u32 {
        self.0 = helios_splitmix64(self.0);
        (self.0 % u64::from(bound.max(1))) as u32
    }

    fn pick<'a, T>(&mut self, options: &'a [T], weight: impl Fn(&T) -> u32) -> &'a T {
        let total = options.iter().map(&weight).sum();
        let mut left = self.below(total);
        for option in options {
            let share = weight(option);
            if left < share {
                return option;
            }
            left -= share;
        }
        &options[options.len() - 1]
    }

    fn item(&mut self, options: &[LootOption]) -> LootDrop {
        let (path, count, _) = *self.pick(options, |option| option.2);
        LootDrop { path: path.to_string(), count }
    }
}

fn loot_weapon_path(model: &str, rarity: &str) -> String {
    format!("{LOOT_WEAPON_ROOT}{model}_{rarity}")
}

fn roll_weapon(roll: &mut LootRoll, family: &WeaponFamily, rarities: &[LootRarity]) -> [LootDrop; 2] {
    let model = roll.pick(family.models, |_| 1);
    let rarity = roll.pick(rarities, |rarity| rarity.1).0;
    [LootDrop { path: loot_weapon_path(model, rarity), count: 1 }, roll.item(family.ammo)]
}

fn roll_chest_loot(roll: &mut LootRoll, materials: bool) -> Vec<LootDrop> {
    let family = roll.pick(WEAPON_FAMILIES, |family| family.chest_weight);
    let rarities = if helios_blitz_active() { BLITZ_CHEST_RARITY } else { family.chest_rarity };
    let mut drops = roll_weapon(roll, family, rarities).to_vec();
    drops.push(roll.item(CHEST_CONSUMABLES));
    if materials {
        drops.push(roll.item(MATERIAL_LOOT));
    }
    if roll.below(2) == 0 {
        drops.push(LootDrop { path: GOLD_LOOT.to_string(), count: 9 });
    }
    drops
}

fn roll_ammo_box_loot(roll: &mut LootRoll) -> Vec<LootDrop> {
    let first = roll.item(AMMO_BOX_LOOT);
    let second = roll.item(AMMO_BOX_LOOT);
    vec![first, second]
}

fn roll_floor_loot(roll: &mut LootRoll, materials: bool) -> Vec<LootDrop> {
    let shares = [FLOOR_WEAPON_SHARE, FLOOR_CONSUMABLE_SHARE, FLOOR_AMMO_SHARE, FLOOR_MATERIAL_SHARE, FLOOR_EMPTY_SHARE];
    let kinds: Vec<(usize, u32)> = shares.into_iter().enumerate().collect();
    match roll.pick(&kinds, |kind| kind.1).0 {
        0 => {
            let family = roll.pick(WEAPON_FAMILIES, |family| family.floor_weight);
            let rarities = if helios_blitz_active() { BLITZ_FLOOR_RARITY } else { family.floor_rarity };
            roll_weapon(roll, family, rarities).to_vec()
        }
        1 => vec![roll.item(FLOOR_CONSUMABLES)],
        2 => vec![roll.item(FLOOR_AMMO_LOOT)],
        3 if materials => vec![roll.item(MATERIAL_LOOT)],
        _ => Vec::new(),
    }
}

fn roll_container_loot(class_name: &str, roll: &mut LootRoll, materials: bool) -> Vec<LootDrop> {
    if class_name.contains("FloorLoot") {
        Vec::new()
    } else if class_name.contains("Ammo") {
        roll_ammo_box_loot(roll)
    } else if class_name.contains("Chest") {
        roll_chest_loot(roll, materials)
    } else {
        Vec::new()
    }
}

const SHIELD_POTION: LootOption = ("/PaprikaConsumables/Gameplay/ShieldRefresh/WID_Paprika_ShieldPot", 1, 1);
const CLUSTER_BOMBS: LootOption = ("/ClusterBombGameplay/Gameplay/WID_Paprika_ClusterBomb", 2, 1);
const SHOCKWAVES: LootOption = ("/Game/Athena/Items/Consumables/ShockwaveGrenade/Athena_ShockGrenade", 2, 1);
const FIREFLIES: LootOption = ("/Game/Athena/Items/Consumables/MolotovCocktail/WID_Athena_Grenade_Molotov", 3, 1);

struct BossLoot {
    name: &'static str,
    code: &'static str,
    mythic: &'static str,
    ammo: &'static [LootOption],
    always: &'static [LootOption],
    one_of: &'static [LootOption],
}

const BOSS_LOOT: [BossLoot; 5] = [
    BossLoot {
        name: "Oscar",
        code: "BengalBasher",
        mythic: "PaprikaShotgun_DPS/WID_Shotgun_Auto_Paprika_Athena",
        ammo: SHELL_AMMO,
        always: &[SHIELD_POTION, CLUSTER_BOMBS],
        one_of: &[],
    },
    BossLoot {
        name: "Peter Griffin",
        code: "ZebraScramble",
        mythic: "PaprikaShotgun_Pump/WID_Shotgun_Pump_Paprika_Athena",
        ammo: SHELL_AMMO,
        always: &[],
        one_of: &[SHIELD_POTION, CLUSTER_BOMBS, SHOCKWAVES],
    },
    BossLoot {
        name: "Montague",
        code: "DiamondHeart",
        mythic: "PaprikaAR_Heavy/WID_Assault_Paprika_Heavy_Athena",
        ammo: MEDIUM_AMMO,
        always: &[],
        one_of: &[SHIELD_POTION, SHOCKWAVES],
    },
    BossLoot {
        name: "Nisha",
        code: "CeremonialGuard",
        mythic: "PaprikaAR_DPS/WID_Assault_Paprika_DPS_Athena",
        ammo: MEDIUM_AMMO,
        always: &[SHIELD_POTION, ("/PaprikaCoreWeapons/Items/Weapons/PaprikaShotgun_Pump/WID_Shotgun_Pump_Paprika_Athena_VR", 1, 1)],
        one_of: &[],
    },
    BossLoot {
        name: "Valeria",
        code: "MadameMoth",
        mythic: "PaprikaSMG_DPS/WID_SMG_Paprika_DPS_Athena",
        ammo: LIGHT_AMMO,
        always: &[],
        one_of: &[SHIELD_POTION, FIREFLIES],
    },
];

fn boss_loot(name: &str) -> Option<&'static BossLoot> {
    BOSS_LOOT.iter().find(|loot| loot.name == name)
}

fn boss_mythic_path(loot: &BossLoot) -> String {
    loot_weapon_path(loot.mythic, "UR_Boss")
}

fn boss_medallion_path(loot: &BossLoot) -> String {
    format!("/TakedownMedallion/Items/Augments/{0}/PAID_TDM_{0}_Regen", loot.code)
}

fn roll_boss_loot(roll: &mut LootRoll, loot: &BossLoot) -> Vec<LootDrop> {
    let mut drops = vec![
        LootDrop { path: boss_medallion_path(loot), count: 1 },
        LootDrop { path: boss_mythic_path(loot), count: 1 },
        roll.item(loot.ammo),
    ];
    drops.extend(loot.always.iter().map(|(path, count, _)| LootDrop { path: path.to_string(), count: *count }));
    if !loot.one_of.is_empty() {
        drops.push(roll.item(loot.one_of));
    }
    drops
}

fn loot_asset_paths() -> Vec<String> {
    let mut paths = vec![GOLD_LOOT.to_string()];
    for loot in &BOSS_LOOT {
        paths.extend([boss_mythic_path(loot), boss_medallion_path(loot)]);
        paths.extend(loot.always.iter().chain(loot.one_of).map(|option| option.0.to_string()));
    }
    for family in WEAPON_FAMILIES {
        for model in family.models {
            let rarities = family.chest_rarity.iter().chain(family.floor_rarity);
            paths.extend(rarities.map(|(rarity, _)| loot_weapon_path(model, rarity)));
        }
    }
    let tables = [AMMO_BOX_LOOT, FLOOR_AMMO_LOOT, MATERIAL_LOOT, CHEST_CONSUMABLES, FLOOR_CONSUMABLES];
    paths.extend(tables.into_iter().flatten().map(|option| option.0.to_string()));
    paths.sort();
    paths.dedup();
    paths
}

fn loot_object_path(path: &str) -> String {
    format!("{path}.{}", path.rsplit('/').next().unwrap_or(path))
}

const PICKUP_CLASS_PATH: &str = "/Script/FortniteGame.FortPickupAthena";
const PICKUP_ENTRY: usize = 0x350;
const PICKUP_REFRESH_SLOT: usize = 0x7e8;
const PICKUP_REFRESH_RVA: usize = 0x179134c;
const PICKUP_REFRESH_CODE: &[u8] = &[0x48, 0x8b, 0x01, 0x48, 0xff, 0xa0, 0xc0, 0x07, 0x00, 0x00];
const PICKUP_SET_TOSS_SLOT: usize = 0x828;
const PICKUP_SET_TOSS_RVA: usize = 0x90cfc08;
const PICKUP_SET_TOSS_CODE: &[u8] = &[0x48, 0x8b, 0xc4, 0x48, 0x89, 0x58, 0x08, 0x48, 0x89, 0x70, 0x10, 0x55, 0x48, 0x8d, 0x68, 0xa9];
const TOSS_PICKUP_RVA: usize = 0x90e9fc4;
const TOSS_PICKUP_CODE: &[u8] = &[
    0x48, 0x89, 0x5c, 0x24, 0x08, 0x48, 0x89, 0x6c, 0x24, 0x10, 0x48, 0x89, 0x74, 0x24, 0x18, 0x57, 0x48, 0x83, 0xec, 0x30,
    0x80, 0xb9, 0x4c, 0x01, 0x00, 0x00, 0x03,
];
const PICKUP_SOURCE_CONTAINER: u8 = 4;
const PAWN_HANDLE_PICKUP_SLOT: usize = 0x1200;
const EMPTY_HANDLER_RVA: usize = 0x1049bb0;
const EMPTY_HANDLER_CODE: &[u8] = &[0xc2, 0x00, 0x00];
const WEAPON_ACTOR_CLASS: usize = 0x8e0;
const WEAPON_STAT_HANDLE: usize = 0x980;
const WEAPON_STAT_CLIP_SIZE: usize = 0xf8;
const DATA_TABLE_ROWS: usize = 0x30;
const DATA_TABLE_ROW_STRIDE: usize = 0x18;
const ITEM_MAX_STACK: usize = 0x1a8;
const LOOT_ROW_SPACING: f64 = 60.0;
const LOOT_FEET_OFFSET: f64 = 70.0;

#[derive(Clone, Copy)]
struct LootAsset {
    def: usize,
    clip: i32,
}

static LOOT_ASSETS: std::sync::LazyLock<std::sync::Mutex<std::collections::HashMap<String, LootAsset>>> =
    std::sync::LazyLock::new(Default::default);
static PICKUP_HANDLER_READY: AtomicU32 = AtomicU32::new(0);
static NEXT_PICKUP_GUID: AtomicU32 = AtomicU32::new(0x2802_0000);

fn log_once(flag: &AtomicU32, message: &str) {
    if flag.swap(1, Ordering::Relaxed) == 0 {
        super::log(message);
    }
}

fn next_pickup_guid() -> Ue5Guid {
    Ue5Guid([NEXT_PICKUP_GUID.fetch_add(1, Ordering::Relaxed), 1, 1, 1])
}

fn loot_asset(path: &str) -> Option<LootAsset> {
    let asset = LOOT_ASSETS.lock().ok()?.get(path).copied()?;
    ue5_is_object_alive(asset.def).then_some(asset)
}

fn valid_clip_size(raw: i32) -> i32 {
    if (1..=200).contains(&raw) { raw } else { 0 }
}

fn ue5_weapon_clip_size(def: usize) -> i32 {
    let table = super::read_u64(def + WEAPON_STAT_HANDLE);
    if !ue5_is_object_alive(table) {
        return 0;
    }
    let wanted = super::read_u64(def + WEAPON_STAT_HANDLE + 8);
    let rows = super::read_u64(table + DATA_TABLE_ROWS);
    let count = super::read_u64(table + DATA_TABLE_ROWS + 8) as u32 as usize;
    if !ue5_canonical_ptr(rows) || count == 0 || count > 20_000 {
        return 0;
    }
    let bytes = super::read_bytes(rows, count * DATA_TABLE_ROW_STRIDE);
    let word = |row: &[u8], at: usize| usize::from_le_bytes(row[at..at + 8].try_into().unwrap_or_default());
    bytes
        .chunks_exact(DATA_TABLE_ROW_STRIDE)
        .find(|row| word(row, 0) == wanted)
        .map(|row| word(row, 8))
        .filter(|row| ue5_canonical_ptr(*row))
        .map_or(0, |row| valid_clip_size(super::read_u64(row + WEAPON_STAT_CLIP_SIZE) as u32 as i32))
}

fn ue5_load_loot_asset(path: &str) -> bool {
    if loot_asset(path).is_some() {
        return true;
    }
    let def = static_load_ue5_object(&loot_object_path(path));
    if !ue5_is_object_alive(def) {
        return false;
    }
    ue5_add_to_root(def);
    let clip = if loot_kind(&super::object_name(def)) == LootKind::Weapon { ue5_weapon_clip_size(def) } else { 0 };
    if let Ok(mut assets) = LOOT_ASSETS.lock() {
        assets.insert(path.to_string(), LootAsset { def, clip });
    }
    true
}

fn ue5_preload_loot_assets() {
    let pickup_class = static_load_ue5_object_once(PICKUP_CLASS_PATH);
    let paths = loot_asset_paths();
    let missing: Vec<&String> = paths.iter().filter(|path| !ue5_load_loot_asset(path)).collect();
    ue5_preload_boss_weapon_actors();
    let clips = LOOT_ASSETS.lock().map(|assets| assets.values().filter(|asset| asset.clip > 0).count()).unwrap_or(0);
    super::log(&format!(
        "modern build: loot ready {}/{} items, {clips} magazines, pickup class={pickup_class:#x}, first missing={:?}",
        paths.len() - missing.len(),
        paths.len(),
        missing.first()
    ));
}

fn ue5_preload_boss_weapon_actors() {
    static READY_BOSS_WEAPONS: AtomicU32 = AtomicU32::new(0);
    for (index, loot) in BOSS_LOOT.iter().enumerate() {
        let bit = 1u32 << index;
        if READY_BOSS_WEAPONS.load(Ordering::Relaxed) & bit != 0 {
            continue;
        }
        let Some(asset) = loot_asset(&boss_mythic_path(loot)) else { continue };
        let actor_class = ue5_load_soft_asset(asset.def + WEAPON_ACTOR_CLASS);
        if ue5_is_object_alive(actor_class) {
            ue5_add_to_root(actor_class);
            READY_BOSS_WEAPONS.fetch_or(bit, Ordering::Relaxed);
        }
    }
    super::log(&format!("modern build: boss mythic weapons ready {}/5", READY_BOSS_WEAPONS.load(Ordering::Relaxed).count_ones()));
}

fn ue5_boss_weapon(name: &str) -> Option<usize> {
    if UE5_WARMUP_STAGE.load(Ordering::Relaxed) == HELIOS_STAGE_STARTER {
        return None;
    }
    loot_asset(&boss_mythic_path(boss_loot(name)?)).map(|asset| asset.def)
}

fn ue5_drop_boss_loot(name: &str, at: [f64; 3]) {
    let looter = UE5_LOCAL_PAWN.load(Ordering::Relaxed);
    let spawned = match (boss_loot(name), ue5_actor_location(looter)) {
        (Some(loot), Some(player)) => {
            let drops = roll_boss_loot(&mut ue5_loot_roll(looter), loot);
            let center = [at[0], at[1], at[2] - LOOT_FEET_OFFSET];
            ue5_spawn_loot_row(&drops, at, center, [at[0] - player[0], at[1] - player[1]])
        }
        _ => Vec::new(),
    };
    let dropped = spawned.iter().filter(|spawned| **spawned).count();
    let has_medallion = spawned.first() == Some(&true);
    super::log(&format!("modern build: boss {name} dropped {dropped} pickups, medallion={has_medallion}"));
    if !has_medallion {
        award_society_medallion();
    }
}

const BOSS_CREDIT_WINDOW_MS: u64 = 3_000;

struct FallenBoss {
    name: &'static str,
    at: [f64; 3],
    seen_ms: u64,
}

#[derive(Default)]
struct BossLootLedger {
    owed: i32,
    owed_since_ms: u64,
    fallen: Vec<FallenBoss>,
}

impl BossLootLedger {
    const fn new() -> Self {
        Self { owed: 0, owed_since_ms: 0, fallen: Vec::new() }
    }

    fn credit(&mut self, kills: i32, now_ms: u64) {
        self.owed = (self.owed + kills).clamp(0, 5);
        self.owed_since_ms = now_ms;
    }

    fn fell(&mut self, name: &'static str, at: [f64; 3], now_ms: u64) {
        self.fallen.retain(|boss| boss.name != name);
        self.fallen.push(FallenBoss { name, at, seen_ms: now_ms });
    }

    fn settle(&mut self, now_ms: u64) -> (Vec<FallenBoss>, i32) {
        self.fallen.retain(|boss| now_ms.saturating_sub(boss.seen_ms) <= BOSS_CREDIT_WINDOW_MS);
        let mut drops = Vec::new();
        while self.owed > 0 {
            let Some(boss) = self.fallen.pop() else { break };
            drops.push(boss);
            self.owed -= 1;
        }
        let expired = self.owed > 0 && now_ms.saturating_sub(self.owed_since_ms) > BOSS_CREDIT_WINDOW_MS;
        let unmatched = if expired { std::mem::take(&mut self.owed) } else { 0 };
        (drops, unmatched)
    }
}

fn ue5_verified_slot(object: usize, slot: usize, rva: usize, expected: &[u8]) -> usize {
    let target = ue5_code_at(rva, expected);
    if target != 0 && super::read_u64(super::read_u64(object) + slot) == target { target } else { 0 }
}

fn ue5_write_pickup_entry(pickup: usize, asset: LootAsset, count: i32) {
    let entry = pickup + PICKUP_ENTRY;
    unsafe {
        std::ptr::write_volatile((pickup + 0x14c) as *mut u8, 3);
        std::ptr::write_volatile((entry + 0x0c) as *mut i32, count);
        std::ptr::write_volatile((entry + 0x18) as *mut usize, asset.def);
        std::ptr::write_volatile((entry + 0x28) as *mut i32, 1);
        std::ptr::write_volatile((entry + 0x2c) as *mut i32, asset.clip);
        std::ptr::write_volatile((entry + 0x68) as *mut Ue5Guid, next_pickup_guid());
    }
}

fn ue5_refresh_pickup(pickup: usize) -> bool {
    let refresh = ue5_verified_slot(pickup, PICKUP_REFRESH_SLOT, PICKUP_REFRESH_RVA, PICKUP_REFRESH_CODE);
    if refresh == 0 {
        return false;
    }
    let refresh: extern "C" fn(usize) = unsafe { std::mem::transmute(refresh) };
    refresh(pickup);
    true
}

fn ue5_toss_pickup(pickup: usize, rest: [f64; 3], count: i32, tossed: bool) -> bool {
    let toss = ue5_code_at(TOSS_PICKUP_RVA, TOSS_PICKUP_CODE);
    if toss == 0 || ue5_verified_slot(pickup, PICKUP_SET_TOSS_SLOT, PICKUP_SET_TOSS_RVA, PICKUP_SET_TOSS_CODE) == 0 {
        return false;
    }
    let toss: extern "C" fn(usize, *const [f64; 3], usize, i32, u8, u8, u8, u8) = unsafe { std::mem::transmute(toss) };
    toss(pickup, &rest, 0, count, u8::from(tossed), 0, PICKUP_SOURCE_CONTAINER, 0);
    ue5_is_object_alive(pickup)
}

fn ue5_pickups_ready() -> bool {
    UE5_WARMUP_STAGE.load(Ordering::Relaxed) == HELIOS_STAGE_MATCH
        && PICKUP_HANDLER_READY.load(Ordering::Relaxed) != 0
        && UE5_BEGIN_DEFERRED_SPAWN.load(Ordering::Relaxed) != 0
        && UE5_FINISH_SPAWNING_ACTOR.load(Ordering::Relaxed) != 0
        && ue5_code_at(TOSS_PICKUP_RVA, TOSS_PICKUP_CODE) != 0
        && ue5_is_object_alive(static_load_ue5_object_once(PICKUP_CLASS_PATH))
}

fn ue5_spawn_pickup(drop: &LootDrop, from: [f64; 3], rest: [f64; 3], tossed: bool) -> bool {
    static NOT_READY: AtomicU32 = AtomicU32::new(0);
    static NOT_VERIFIED: AtomicU32 = AtomicU32::new(0);
    if !ue5_pickups_ready() {
        log_once(&NOT_READY, "modern build: pickups are not available right now; no loot was spawned");
        return false;
    }
    let pc = UE5_PLAYER_CONTROLLER.load(Ordering::Relaxed);
    let Some(asset) = loot_asset(&drop.path) else { return false };
    let class = static_load_ue5_object_once(PICKUP_CLASS_PATH);
    let begin: extern "C" fn(usize, *const usize, *const FTransformBuild, u8, usize, u8) -> usize =
        unsafe { std::mem::transmute(UE5_BEGIN_DEFERRED_SPAWN.load(Ordering::Relaxed)) };
    let finish: extern "C" fn(usize, *const FTransformBuild, u8) -> usize =
        unsafe { std::mem::transmute(UE5_FINISH_SPAWNING_ACTOR.load(Ordering::Relaxed)) };
    let transform = FTransformBuild {
        rot: [0.0, 0.0, 0.0, 1.0],
        trans: [from[0], from[1], from[2], 0.0],
        scale: [1.0, 1.0, 1.0, 0.0],
    };
    let raw = begin(pc, &class, &transform, 1, 0, 0);
    if !ue5_is_object_alive(raw) {
        return false;
    }
    ue5_write_pickup_entry(raw, asset, drop.count);
    let pickup = finish(raw, &transform, 0);
    if !ue5_is_object_alive(pickup) {
        return false;
    }
    if ue5_refresh_pickup(pickup) && ue5_toss_pickup(pickup, rest, drop.count, tossed) {
        return true;
    }
    log_once(&NOT_VERIFIED, "modern build: pickup functions do not match this build; loot was removed");
    destroy_helios_pawn(pickup);
    false
}

fn loot_row_point(center: [f64; 3], facing: [f64; 2], index: usize, count: usize) -> [f64; 3] {
    let length = facing[0].hypot(facing[1]);
    let side = if length > 1.0 { [-facing[1] / length, facing[0] / length] } else { [1.0, 0.0] };
    let offset = (index as f64 - (count.max(1) - 1) as f64 / 2.0) * LOOT_ROW_SPACING;
    [center[0] + side[0] * offset, center[1] + side[1] * offset, center[2]]
}

fn ue5_spawn_loot_row(drops: &[LootDrop], from: [f64; 3], center: [f64; 3], facing: [f64; 2]) -> Vec<bool> {
    drops
        .iter()
        .enumerate()
        .map(|(index, drop)| ue5_spawn_pickup(drop, from, loot_row_point(center, facing, index, drops.len()), true))
        .collect()
}

fn ue5_loot_roll(salt: usize) -> LootRoll {
    let nanos = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|time| time.as_nanos() as u64).unwrap_or(1);
    LootRoll(helios_splitmix64(nanos ^ salt as u64))
}

fn ue5_spawn_container_loot(container: usize, looter: usize) -> usize {
    let (Some(from), Some(player)) = (ue5_actor_location(container), ue5_actor_location(looter)) else { return 0 };
    let class_name = super::object_name(ue5_object_class(container));
    let mut drops = roll_container_loot(&class_name, &mut ue5_loot_roll(container), !helios_zero_build_active());
    if helios_toss_active() {
        drops.retain(|d| !d.path.contains("/Weapons/") && !d.path.contains("/Ammo/"));
        if drops.is_empty() {
            drops.push(LootDrop { path: CLUSTER_BOMBS.0.to_string(), count: 2 });
            drops.push(LootDrop { path: SHOCKWAVES.0.to_string(), count: 2 });
        }
    }
    let center = [(from[0] + player[0]) / 2.0, (from[1] + player[1]) / 2.0, player[2] - LOOT_FEET_OFFSET];
    let facing = [from[0] - player[0], from[1] - player[1]];
    let start = [from[0], from[1], from[2] + LOOT_FEET_OFFSET];
    ue5_spawn_loot_row(&drops, start, center, facing).into_iter().filter(|spawned| *spawned).count()
}

#[derive(Clone, Copy)]
struct FloorSpot {
    actor: usize,
    at: [f64; 3],
}

#[derive(Default)]
struct FloorLootScan {
    game_state: usize,
    cursor: usize,
    next_pass_ms: usize,
    next_spawn_ms: usize,
    verdicts: std::collections::HashMap<usize, bool>,
    passing: Vec<FloorSpot>,
    found: Vec<FloorSpot>,
    done: std::collections::HashSet<[i64; 3]>,
}

static FLOOR_LOOT_SCAN: std::sync::LazyLock<std::sync::Mutex<FloorLootScan>> = std::sync::LazyLock::new(Default::default);
const FLOOR_LOOT_RANGE: f64 = 6_000.0;
const FLOOR_LOOT_SPAWN_INTERVAL_MS: usize = 250;
const FLOOR_LOOT_SPAWNERS_PER_STEP: usize = 2;
const FLOOR_LOOT_CLEARANCE: f64 = 20.0;

fn floor_loot_class(name: &str) -> bool {
    name.contains("Tiered_Athena_FloorLoot") && !name.contains("_Warmup")
}

fn floor_spot_key(at: [f64; 3]) -> [i64; 3] {
    at.map(|axis| (axis / 10.0).round() as i64)
}

fn nearest_floor_spots(spots: &[FloorSpot], done: &std::collections::HashSet<[i64; 3]>, player: [f64; 3]) -> Vec<FloorSpot> {
    let distance = |spot: &FloorSpot| (0..3).map(|axis| (spot.at[axis] - player[axis]).powi(2)).sum::<f64>().sqrt();
    let mut near: Vec<FloorSpot> =
        spots.iter().copied().filter(|spot| distance(spot) <= FLOOR_LOOT_RANGE && !done.contains(&floor_spot_key(spot.at))).collect();
    near.sort_by(|a, b| distance(a).total_cmp(&distance(b)));
    near
}

fn reset_floor_loot() {
    if let Ok(mut scan) = FLOOR_LOOT_SCAN.lock() {
        *scan = FloorLootScan::default();
    }
}

fn scan_floor_loot(scan: &mut FloorLootScan, now: usize) {
    let objects = UE5_GUOBJECT_ARRAY_OBJECTS.load(Ordering::Relaxed);
    let count = super::read_u64(objects + 0x14) as u32 as usize;
    if count == 0 || (scan.cursor == 0 && now < scan.next_pass_ms) {
        return;
    }
    let (range, finished) = next_scan_range(scan.cursor, count, ZIPLINE_SCAN_STEP);
    let chunk = super::read_u64(super::read_u64(objects) + (range.start >> 16) * 8);
    let items = super::read_bytes(chunk + (range.start & 0xffff) * 24, range.len() * 24);
    for item in items.chunks_exact(24) {
        let object = usize::from_le_bytes(item[..8].try_into().unwrap_or_default());
        let flags = u32::from_le_bytes(item[8..12].try_into().unwrap_or_default());
        if !ue5_canonical_ptr(object) || flags & (UE5_FLAG_GARBAGE | UE5_FLAGS_UNREACHABLE) != 0 {
            continue;
        }
        let class = unsafe { std::ptr::read_volatile((object + 0x10) as *const usize) };
        let is_floor_loot = *scan.verdicts.entry(class).or_insert_with(|| floor_loot_class(&super::object_name(class)));
        if is_floor_loot && unsafe { std::ptr::read_volatile((object + 8) as *const u32) } & UE5_TEMPLATE_FLAGS == 0 {
            if let Some(at) = ue5_actor_location(object) {
                scan.passing.push(FloorSpot { actor: object, at });
            }
        }
    }
    scan.cursor = range.end;
    if finished {
        scan.cursor = 0;
        scan.next_pass_ms = now.saturating_add(ZIPLINE_SCAN_COOLDOWN_MS);
        let previous = scan.found.len();
        scan.found = std::mem::take(&mut scan.passing);
        if scan.found.len() != previous {
            super::log(&format!("modern build: floor loot spawners loaded: {} (was {previous})", scan.found.len()));
        }
    }
}

fn claim_floor_spots(scan: &mut FloorLootScan, player: [f64; 3], now: usize) -> Vec<FloorSpot> {
    if now < scan.next_spawn_ms {
        return Vec::new();
    }
    scan.next_spawn_ms = now.saturating_add(FLOOR_LOOT_SPAWN_INTERVAL_MS);
    let mut claimed = nearest_floor_spots(&scan.found, &scan.done, player);
    claimed.retain(|spot| ue5_is_object_alive(spot.actor));
    claimed.truncate(FLOOR_LOOT_SPAWNERS_PER_STEP);
    scan.done.extend(claimed.iter().map(|spot| floor_spot_key(spot.at)));
    claimed
}

fn ue5_spawn_floor_spot(spot: FloorSpot) -> usize {
    let drops = roll_floor_loot(&mut ue5_loot_roll(spot.actor), !helios_zero_build_active());
    drops
        .iter()
        .enumerate()
        .filter(|(index, drop)| {
            let at = [spot.at[0] + *index as f64 * LOOT_ROW_SPACING, spot.at[1], spot.at[2] + FLOOR_LOOT_CLEARANCE];
            ue5_spawn_pickup(drop, at, at, false)
        })
        .count()
}

fn tick_floor_loot(gs: usize, pawn: usize, now: usize) {
    static SPAWNERS: AtomicUsize = AtomicUsize::new(0);
    static PICKUPS: AtomicUsize = AtomicUsize::new(0);
    static LOGGED_MS: AtomicUsize = AtomicUsize::new(0);
    if !ue5_pickups_ready() || helios_real_creative_active() {
        return;
    }
    let Some(player) = ue5_actor_location(pawn) else { return };
    let claimed = {
        let Ok(mut scan) = FLOOR_LOOT_SCAN.lock() else { return };
        if scan.game_state != gs {
            *scan = FloorLootScan { game_state: gs, ..Default::default() };
        }
        scan_floor_loot(&mut scan, now);
        claim_floor_spots(&mut scan, player, now)
    };
    for spot in claimed {
        PICKUPS.fetch_add(ue5_spawn_floor_spot(spot), Ordering::Relaxed);
        SPAWNERS.fetch_add(1, Ordering::Relaxed);
    }
    if now.saturating_sub(LOGGED_MS.load(Ordering::Relaxed)) >= 5_000 && SPAWNERS.load(Ordering::Relaxed) > 0 {
        LOGGED_MS.store(now, Ordering::Relaxed);
        super::log(&format!(
            "modern build: floor loot placed {} pickups from {} spawners",
            PICKUPS.swap(0, Ordering::Relaxed),
            SPAWNERS.swap(0, Ordering::Relaxed)
        ));
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum LootKind {
    Weapon,
    Consumable,
    Ammo,
    Resource,
    Medallion,
}

fn loot_kind(name: &str) -> LootKind {
    if name.starts_with("PAID_TDM_") {
        LootKind::Medallion
    } else if name.contains("AmmoData") {
        LootKind::Ammo
    } else if name.ends_with("ItemData") {
        LootKind::Resource
    } else if ["WID_Assault_", "WID_SMG_", "WID_Pistol_", "WID_Shotgun_", "WID_Sniper_"].iter().any(|prefix| name.starts_with(prefix)) {
        LootKind::Weapon
    } else {
        LootKind::Consumable
    }
}

fn loot_kind_uses_slot(kind: LootKind) -> bool {
    matches!(kind, LootKind::Weapon | LootKind::Consumable)
}

fn default_stack_cap(name: &str, kind: LootKind) -> i32 {
    match kind {
        LootKind::Weapon | LootKind::Medallion => 1,
        LootKind::Ammo => 999,
        LootKind::Resource if name.contains("Wads") => 5_000,
        LootKind::Resource => 500,
        LootKind::Consumable if name.contains("Bandage") => 15,
        LootKind::Consumable if name.contains("MedBox") || name.contains("ShieldPot") => 3,
        LootKind::Consumable if name.contains("GrappleKnife") || name.contains("BallisticShield") => 1,
        LootKind::Consumable => 6,
    }
}

fn ue5_stack_cap(def: usize, name: &str, kind: LootKind) -> i32 {
    let fixed = default_stack_cap(name, kind);
    let curve = super::read_u64(def + ITEM_MAX_STACK + 8);
    let stated = ue5_read_f32(def + ITEM_MAX_STACK);
    if kind == LootKind::Consumable && curve == 0 && (1.0..=99.0).contains(&stated) { stated as i32 } else { fixed }
}

#[derive(Debug, PartialEq)]
struct PickupPlan {
    added: Vec<i32>,
    placed: i32,
    left: i32,
}

fn plan_pickup(kind: LootKind, count: i32, cap: i32, stacks: &[i32], has_free_slot: bool) -> PickupPlan {
    let mut left = count;
    let mut added = Vec::new();
    if kind != LootKind::Weapon {
        for stack in stacks {
            let fits = (cap - stack).clamp(0, left);
            added.push(fits);
            left -= fits;
        }
    }
    let can_place = if loot_kind_uses_slot(kind) { has_free_slot } else { stacks.is_empty() };
    let placed = if can_place { left.min(cap) } else { 0 };
    PickupPlan { added, placed, left: left - placed }
}

#[derive(Clone, Copy)]
struct HeldItem {
    rep_id: i32,
    count: i32,
    def: usize,
    guid_word: u32,
}

fn ue5_held_items(inv: usize) -> Vec<HeldItem> {
    let entries = super::read_u64(inv + 0x2d8 + 0x108);
    let count = super::read_u64(inv + 0x2d8 + 0x110) as u32 as usize;
    if !ue5_canonical_ptr(entries) || count > 256 {
        return Vec::new();
    }
    (0..count)
        .map(|index| entries + index * 0x1a8)
        .map(|entry| HeldItem {
            rep_id: super::read_u64(entry) as u32 as i32,
            count: super::read_u64(entry + 0x0c) as u32 as i32,
            def: super::read_u64(entry + 0x18),
            guid_word: super::read_u64(entry + 0x68) as u32,
        })
        .collect()
}

fn first_free_slot(slots: &[Option<u32>], held: &[u32]) -> Option<usize> {
    slots
        .iter()
        .enumerate()
        .skip(1)
        .take(5)
        .find(|(_, guid)| guid.is_none_or(|guid| !held.contains(&guid)))
        .map(|(index, _)| index)
}

fn ue5_free_primary_slot(quickbars: usize, held: &[HeldItem]) -> Option<usize> {
    if !ue5_is_object_alive(quickbars) {
        return None;
    }
    let slots = super::read_u64(quickbars + 0x298 + 0x10);
    let count = super::read_u64(quickbars + 0x298 + 0x18) as u32 as usize;
    if !ue5_canonical_ptr(slots) || count > 32 {
        return None;
    }
    let guid_in = |slot: usize| {
        let items = super::read_u64(slot);
        let filled = super::read_u64(slot + 8) as u32 as i32 > 0;
        (filled && ue5_canonical_ptr(items)).then(|| super::read_u64(items) as u32)
    };
    let guids: Vec<Option<u32>> = (0..count).map(|index| guid_in(slots + index * 0x28)).collect();
    let owned: Vec<u32> = held.iter().filter(|item| item.count > 0).map(|item| item.guid_word).collect();
    first_free_slot(&guids, &owned)
}

fn ue5_call_controller_slot(pc: usize, slot: usize, argument: u8) {
    let target = super::read_u64(super::read_u64(pc) + slot);
    let game = GAME.load(Ordering::Relaxed);
    if target > game && target - game < 0x1200_0000 {
        let target: extern "C" fn(usize, u8) = unsafe { std::mem::transmute(target) };
        target(pc, argument);
    }
}

fn ue5_mark_primary_slots(quickbars: usize) {
    let slots = super::read_u64(quickbars + 0x298 + 0x10);
    let count = super::read_u64(quickbars + 0x298 + 0x18) as u32 as usize;
    if !ue5_canonical_ptr(slots) {
        return;
    }
    for slot in (0..count.min(6)).map(|index| slots + index * 0x28) {
        unsafe {
            std::ptr::write_volatile((slot + 0x10) as *mut u8, 0x03);
            std::ptr::write_volatile((slot + 0x14) as *mut i32, -1);
        }
    }
}

fn ue5_refresh_inventory(pc: usize, inv: usize, quickbars: usize) {
    unsafe {
        let key = (inv + 0x2d8 + 0x54) as *mut i32;
        std::ptr::write_volatile(key, std::ptr::read_volatile(key).wrapping_add(1));
        std::ptr::write_volatile((inv + 0x4c4) as *mut u8, 1);
    }
    let update = UE5_HANDLE_INV_LOCAL_UPDATE.load(Ordering::Relaxed);
    if update != 0 {
        let update: extern "C" fn(usize) = unsafe { std::mem::transmute(update) };
        update(inv);
    }
    ue5_call_controller_slot(pc, 0x1c80, 0);
    if ue5_is_object_alive(quickbars) {
        ue5_mark_primary_slots(quickbars);
    }
    ue5_call_controller_slot(pc, 0x1028, 0);
}

fn award_society_medallion() -> bool {
    let Ok(mut state) = UE5_BOTS_STATE.try_lock() else { return false };
    state.player_medallions = (state.player_medallions + 1).min(5);
    super::log(&format!("modern build: Society Medallion collected ({}/5)", state.player_medallions));
    true
}

fn ue5_collect_item(pc: usize, def: usize, count: i32, loaded_ammo: i32) -> i32 {
    let name = super::object_name(def);
    let kind = loot_kind(&name);
    if kind == LootKind::Medallion {
        return if award_society_medallion() { 0 } else { count };
    }
    let inv = super::read_u64(pc + 0x1cc0);
    if !ue5_is_object_alive(inv) {
        return count;
    }
    let quickbars = super::read_u64(pc + 0x19c0);
    let held = ue5_held_items(inv);
    let uses_slot = loot_kind_uses_slot(kind);
    let stacks: Vec<HeldItem> = held.iter().copied().filter(|item| item.def == def && (item.count > 0 || !uses_slot)).collect();
    let counts: Vec<i32> = stacks.iter().map(|item| item.count).collect();
    let slot = if uses_slot { ue5_free_primary_slot(quickbars, &held) } else { None };
    let cap = ue5_stack_cap(def, &name, kind);
    let mut plan = plan_pickup(kind, count, cap, &counts, slot.is_some());
    for (item, added) in stacks.iter().zip(&plan.added).filter(|(_, added)| **added > 0) {
        ue5_add_item_count(pc, item.guid_word, *added, cap);
    }
    if plan.placed > 0 {
        let guid = next_pickup_guid();
        let rep_id = held.iter().map(|item| item.rep_id).max().unwrap_or(0).saturating_add(1);
        if ue5_give_world_item(pc, inv, def, plan.placed, loaded_ammo, guid, rep_id) == 0 {
            plan.left += plan.placed;
        } else if let Some(slot) = slot {
            ue5_set_quickbar_slot(quickbars, 0x298, slot, guid);
        }
    }
    if plan.left < count {
        ue5_refresh_inventory(pc, inv, quickbars);
    }
    super::log(&format!("modern build: pickup {name} x{count} collected={} left={} slot={slot:?}", count - plan.left, plan.left));
    plan.left
}

extern "C" fn ue5_server_handle_pickup_wrapper(pawn: usize, pickup: usize, _request: usize) {
    if pawn != UE5_LOCAL_PAWN.load(Ordering::Relaxed)
        || UE5_WARMUP_STAGE.load(Ordering::Relaxed) != HELIOS_STAGE_MATCH
        || !ue5_is_object_alive(pickup)
        || !ue5_is_a(pickup, static_load_ue5_object_once(PICKUP_CLASS_PATH))
    {
        return;
    }
    let pc = UE5_PLAYER_CONTROLLER.load(Ordering::Relaxed);
    let entry = pickup + PICKUP_ENTRY;
    let def = super::read_u64(entry + 0x18);
    let count = super::read_u64(entry + 0x0c) as u32 as i32;
    let loaded_ammo = valid_clip_size(super::read_u64(entry + 0x2c) as u32 as i32);
    if !ue5_is_object_alive(pc) || !ue5_is_object_alive(def) || !(1..=9_999).contains(&count) {
        return;
    }
    let left = ue5_collect_item(pc, def, count, loaded_ammo);
    if left <= 0 {
        destroy_helios_pawn(pickup);
    } else if left < count {
        unsafe { std::ptr::write_volatile((entry + 0x0c) as *mut i32, left) };
        ue5_refresh_pickup(pickup);
    }
}

fn hook_pickup_handler_once(pawn: usize) {
    static UNAVAILABLE: AtomicU32 = AtomicU32::new(0);
    let slot = super::read_u64(pawn) + PAWN_HANDLE_PICKUP_SLOT;
    let wrapper = ue5_server_handle_pickup_wrapper as *const () as usize;
    let current = super::read_u64(slot);
    if current == wrapper {
        PICKUP_HANDLER_READY.store(1, Ordering::Relaxed);
        return;
    }
    let empty = ue5_code_at(EMPTY_HANDLER_RVA, EMPTY_HANDLER_CODE);
    if empty != 0 && current == empty && write_pointer_patch(slot, wrapper) {
        PICKUP_HANDLER_READY.store(1, Ordering::Relaxed);
        super::log("modern build: pickup handler connected for the local player");
        return;
    }
    PICKUP_HANDLER_READY.store(0, Ordering::Relaxed);
    log_once(&UNAVAILABLE, "modern build: pickup handler does not match this build; loot stays off");
}

fn ue5_find_component(owner: usize, class_name: &str) -> usize {
    let is_match = |obj: usize| {
        ue5_is_object_alive(obj)
            && super::read_u64(obj + 0x90) == owner
            && super::object_name(ue5_object_class(obj)).contains(class_name)
    };
    let fields = super::read_bytes(owner, 0x2800);
    let word = |at: usize| usize::from_le_bytes(fields[at..at + 8].try_into().unwrap_or([0; 8]));
    for at in (0x28..fields.len().saturating_sub(16)).step_by(8) {
        let value = word(at);
        if !ue5_canonical_ptr(value) {
            continue;
        }
        if is_match(value) {
            return value;
        }
        let count = word(at + 8) & 0xffff_ffff;
        if (1..=256).contains(&count) {
            let entries = super::read_bytes(value, count * 16);
            for entry in entries.chunks_exact(8) {
                let component = usize::from_le_bytes(entry.try_into().unwrap_or([0; 8]));
                if ue5_canonical_ptr(component) && is_match(component) {
                    return component;
                }
            }
        }
    }
    0
}

fn ue5_code_at(rva: usize, expected: &[u8]) -> usize {
    let address = GAME.load(Ordering::Relaxed) + rva;
    if super::read_bytes(address, expected.len()) == expected { address } else { 0 }
}

fn ue5_run_notify(address: usize, object: usize) {
    if address == 0 {
        return;
    }
    let mut frame = [0usize; 32];
    let notify: extern "C" fn(usize, *mut usize, usize) = unsafe { std::mem::transmute(address) };
    notify(object, frame.as_mut_ptr(), 0);
}

fn ue5_set_game_phase(logic: usize, phase: u8) {
    let previous = super::read_bytes(logic + PHASE_LOGIC_PHASE, 1).first().copied().unwrap_or(0);
    if previous == phase {
        return;
    }
    unsafe { std::ptr::write_volatile((logic + PHASE_LOGIC_PHASE) as *mut u8, phase) };
    let on_rep = ue5_code_at(ON_REP_GAME_PHASE_RVA, ON_REP_GAME_PHASE_CODE);
    if on_rep != 0 {
        let on_rep: extern "C" fn(usize, u8) = unsafe { std::mem::transmute(on_rep) };
        on_rep(logic, previous);
    }
    super::log(&format!("modern build: game phase {previous} -> {phase}"));
}

fn ue5_server_time(gs: usize) -> f64 {
    let vt = super::read_u64(gs);
    let get_time = super::read_u64(vt + 0x718);
    let game = GAME.load(Ordering::Relaxed);
    if get_time <= game || get_time - game >= 0x1200_0000 {
        return 0.0;
    }
    let get_time: extern "C" fn(usize) -> f64 = unsafe { std::mem::transmute(get_time) };
    get_time(gs)
}

fn ue5_write_f32(address: usize, value: f32) {
    unsafe { std::ptr::write_volatile(address as *mut f32, value) };
}

fn helios_bot_should_rotate(elapsed_ms: u64, distance: f64) -> bool {
    let (_, radius, _) = helios_storm_state(elapsed_ms);
    let (_, target, _, closes_at) = helios_storm_leg(elapsed_ms);
    if distance > radius * 0.92 {
        return radius > 50.0;
    }
    let to_run = distance - target * 0.9;
    let seconds_left = closes_at.saturating_sub(elapsed_ms) as f64 / 1_000.0;
    to_run > 0.0 && to_run / HELIOS_BOT_ROTATE_SPEED + HELIOS_BOT_ROTATE_MARGIN_SECS > seconds_left
}

fn helios_storm_leg(elapsed_ms: u64) -> (f64, f64, u64, u64) {
    let last = HELIOS_STORM_PHASES.len() - 1;
    let current = ((elapsed_ms / HELIOS_STORM_PHASE_MS) as usize).min(last);
    let leg = current.max(1);
    let (from, to, _) = HELIOS_STORM_PHASES[leg];
    let starts = leg as u64 * HELIOS_STORM_PHASE_MS;
    (from, to, starts, starts + HELIOS_STORM_PHASE_MS)
}

fn ue5_sync_match_clock(gs: usize, pc: usize, now: usize, warmup_ms: usize) {
    if now.saturating_sub(UE5_CLOCK_SYNC_MS.load(Ordering::Relaxed)) < 250 {
        return;
    }
    UE5_CLOCK_SYNC_MS.store(now, Ordering::Relaxed);
    let logic = ue5_phase_logic(gs);
    let server_now = ue5_server_time(gs);
    if logic == 0 || !server_now.is_finite() || server_now <= 0.0 {
        return;
    }
    let stage = UE5_WARMUP_STAGE.load(Ordering::Relaxed);
    let entered = UE5_CLOCK_STAGE.swap(stage, Ordering::Relaxed) != stage;
    match stage {
        HELIOS_STAGE_STARTER if entered => {
            let elapsed = now.saturating_sub(UE5_WARMUP_START_MS.load(Ordering::Relaxed));
            let remaining = warmup_ms.saturating_sub(elapsed) as f64 / 1_000.0;
            ue5_write_f32(logic + PHASE_LOGIC_WARMUP_START, server_now as f32);
            ue5_write_f32(logic + PHASE_LOGIC_WARMUP_END, (server_now + remaining) as f32);
            ue5_set_game_phase(logic, GAME_PHASE_WARMUP);
            ue5_run_notify(ue5_code_at(ON_REP_WARMUP_END_RVA, ON_REP_WARMUP_END_CODE), logic);
            super::log(&format!("modern build: Battle Bus timer set to {remaining:.0}s"));
            ue5_show_bus_route_on_map(gs);
            ue5_create_map_circles(gs);
        }
        HELIOS_STAGE_BUS if entered => {
            ue5_write_f32(logic + PHASE_LOGIC_AIRCRAFT_START, server_now as f32);
            ue5_set_game_phase(logic, GAME_PHASE_AIRCRAFT);
            ue5_show_bus_route_on_map(gs);
        }
        HELIOS_STAGE_MATCH => {
            if super::read_u64(gs + FULL_MAP_CIRCLE_MATERIAL) == 0 {
                ue5_create_map_circles(gs);
            }
            ue5_sync_storm_circle(logic, pc, now as u64, server_now);
        }
        _ => {}
    }
    ue5_update_hud_clock(logic, stage, server_now as f32, entered);
}

fn ue5_read_f32(address: usize) -> f32 {
    super::read_bytes(address, 4).try_into().map(f32::from_le_bytes).unwrap_or(0.0)
}

fn ue5_hud_clock_target(logic: usize, stage: u32, server_now: f32) -> f32 {
    let bus = UE5_BUS_ACTOR.load(Ordering::Relaxed);
    let circle = UE5_STORM_CIRCLE.load(Ordering::Relaxed);
    match stage {
        HELIOS_STAGE_STARTER => ue5_read_f32(logic + PHASE_LOGIC_WARMUP_END),
        HELIOS_STAGE_BUS | HELIOS_STAGE_DROP if ue5_is_object_alive(bus) => {
            let drop_start = ue5_read_f32(bus + AIRCRAFT_DROP_START);
            if drop_start > server_now { drop_start } else { ue5_read_f32(bus + AIRCRAFT_DROP_END) }
        }
        HELIOS_STAGE_MATCH if ue5_is_object_alive(circle) => {
            let shrink_start = ue5_read_f32(circle + CIRCLE_SHRINK_START);
            if shrink_start > server_now { shrink_start } else { ue5_read_f32(circle + CIRCLE_SHRINK_FINISH) }
        }
        _ => 0.0,
    }
}

const HUD_CLOCK_TOLERANCE_SECS: f32 = 1.0;

fn hud_clock_correction(native: f32, expected: f32, entered: bool) -> Option<f32> {
    let aligned = native.is_finite() && (native - expected).abs() <= HUD_CLOCK_TOLERANCE_SECS;
    (expected > 0.0 && (entered || !aligned)).then_some(expected)
}

fn ue5_update_hud_clock(logic: usize, stage: u32, server_now: f32, entered: bool) {
    static LOGGED: AtomicU32 = AtomicU32::new(0);
    let update = ue5_code_at(HUD_CLOCK_RVA, HUD_CLOCK_CODE);
    if update != 0 {
        let update: extern "C" fn(usize, f32) = unsafe { std::mem::transmute(update) };
        update(logic, 0.25);
    }
    let native = ue5_read_f32(logic + PHASE_LOGIC_TIME_LEFT);
    let expected = (ue5_hud_clock_target(logic, stage, server_now) - server_now).max(0.0);
    if let Some(corrected) = hud_clock_correction(native, expected, entered) {
        ue5_write_f32(logic + PHASE_LOGIC_TIME_LEFT, corrected);
    }
    let step = super::read_bytes(logic + PHASE_LOGIC_STEP, 1).first().copied().unwrap_or(0);
    let state = stage << 8 | u32::from(step);
    if LOGGED.swap(state, Ordering::Relaxed) != state {
        super::log(&format!("modern build: HUD clock stage={stage} step={step} native={native:.0}s expected={expected:.0}s"));
    }
}

fn ue5_write_flight_info(address: usize) {
    let seconds = helios_bus_duration_ms() as f64 / 1_000.0;
    let start = helios_bus_position(0.0);
    let times = [HELIOS_BUS_SPEED, seconds, seconds * HELIOS_BUS_FIRST_DROP, seconds * helios_bus_last_drop()];
    unsafe {
        std::ptr::write_volatile(address as *mut [f64; 3], start);
        std::ptr::write_volatile((address + 0x18) as *mut [f64; 3], [0.0, helios_bus_yaw(), 0.0]);
        std::ptr::write_volatile((address + 0x30) as *mut [f32; 4], times.map(|value| value as f32));
    }
}

fn ue5_publish_bus_route(bus: usize) {
    let gs = UE5_HELIOS_GS.load(Ordering::Relaxed);
    if gs <= 0x10000 || !ue5_is_object_alive(bus) {
        return;
    }
    let started = ue5_server_time(gs);
    let seconds = helios_bus_duration_ms() as f64 / 1_000.0;
    let times = [0.0, 1.0, HELIOS_BUS_FIRST_DROP, helios_bus_last_drop()].map(|part| (started + seconds * part) as f32);
    ue5_write_flight_info(bus + AIRCRAFT_FLIGHT_INFO);
    unsafe { std::ptr::write_volatile((bus + AIRCRAFT_FLIGHT_TIMES) as *mut [f32; 4], times) };
}

const PICKAXE_GUID_WORD: u32 = 0x2801_0001;
const MATCH_START_MATERIALS: i32 = 100;
const MATERIAL_CAP: i32 = 500;
const BUILDING_RESOURCE_TYPE: usize = 0x769;
const BUILDING_DAMAGE_EVENT_RVA: usize = 0x88a5670;
const BUILDING_DAMAGE_EVENT_CODE: &[u8] = &[
    0x48, 0x8b, 0xc4, 0x48, 0x89, 0x58, 0x08, 0x48, 0x89, 0x70, 0x10, 0x57, 0x48, 0x81, 0xec, 0x80, 0x01, 0x00, 0x00,
];
static REAL_BUILDING_DAMAGE: AtomicUsize = AtomicUsize::new(0);

type BuildingDamage = extern "C" fn(usize, f32, usize, usize, usize, usize, usize, usize);

fn harvest_amount(damage: f32) -> i32 {
    ((damage / 10.0).round() as i32).clamp(1, 12)
}

fn material_guid_word(resource: u8) -> Option<u32> {
    match resource {
        0 => Some(0x2801_0015),
        1 => Some(0x2801_0016),
        2 => Some(0x2801_0017),
        _ => None,
    }
}

extern "C" fn building_damage_wrapper(
    building: usize,
    damage: f32,
    tags: usize,
    momentum: usize,
    hit: usize,
    instigator: usize,
    causer: usize,
    context: usize,
) {
    let resource = super::read_bytes(building + BUILDING_RESOURCE_TYPE, 1).first().copied().unwrap_or(u8::MAX);
    let real = REAL_BUILDING_DAMAGE.load(Ordering::Relaxed);
    if real != 0 {
        let real: BuildingDamage = unsafe { std::mem::transmute(real) };
        real(building, damage, tags, momentum, hit, instigator, causer, context);
    }
    credit_harvest(damage, resource, instigator, causer);
}

fn credit_harvest(damage: f32, resource: u8, instigator: usize, causer: usize) {
    static LOGGED: AtomicU32 = AtomicU32::new(0);
    let pc = UE5_PLAYER_CONTROLLER.load(Ordering::Relaxed);
    let pawn = UE5_LOCAL_PAWN.load(Ordering::Relaxed);
    let pickaxe = UE5_LOCAL_WEAPON.load(Ordering::Relaxed);
    let in_match = UE5_WARMUP_STAGE.load(Ordering::Relaxed) == HELIOS_STAGE_MATCH;
    if !in_match || helios_zero_build_active() || helios_creative_active() || !ue5_is_object_alive(pc) || !damage.is_finite() || damage <= 0.0 {
        return;
    }
    if LOGGED.fetch_add(1, Ordering::Relaxed) < 12 {
        super::log(&format!(
            "modern build: building hit damage={damage} resource={resource} instigator={instigator:#x} causer={causer:#x} pc={pc:#x} pawn={pawn:#x} pickaxe={pickaxe:#x}"
        ));
    }
    let by_player = instigator == pc || instigator == pawn;
    let Some(guid) = material_guid_word(resource) else { return };
    if !by_player || !ue5_is_object_alive(pickaxe) || causer != pickaxe {
        return;
    }
    let amount = harvest_amount(damage);
    let total = ue5_add_item_count(pc, guid, amount, MATERIAL_CAP);
    if total < 0 {
        super::log("modern build: harvest had no material entry to credit");
        return;
    }
    ue5_refresh_inventory(pc, super::read_u64(pc + 0x1cc0), super::read_u64(pc + 0x19c0));
    super::log(&format!("modern build: harvested {amount} resource={resource} total={total}"));
}

fn hook_harvesting() {
    let at = ue5_code_at(BUILDING_DAMAGE_EVENT_RVA, BUILDING_DAMAGE_EVENT_CODE);
    if at == 0 {
        super::log("modern build: building damage does not match this build; harvesting stays off");
        return;
    }
    match unsafe { super::detour(at, BUILDING_DAMAGE_EVENT_CODE.len(), building_damage_wrapper as *const () as usize) } {
        Ok(real) => {
            REAL_BUILDING_DAMAGE.store(real, Ordering::Relaxed);
            super::log("modern build: harvesting connected");
        }
        Err(error) => super::log(&format!("modern build: harvesting not connected ({error})")),
    }
}

const MANTLE_CAN_ACTIVATE_SLOT_RVA: usize = 0xcf315b8;
const MANTLE_CAN_ACTIVATE_RVA: usize = 0x92b3750;
const MANTLE_CAN_ACTIVATE_CODE: &[u8] = &[
    0x40, 0x53, 0x48, 0x83, 0xec, 0x20, 0x48, 0x8b, 0xd9, 0x48, 0x83, 0xc1, 0x44, 0xe8,
];

fn mantle_allowed(stage: u32, movement_mode: u8, eliminated: bool, ziplining: bool) -> bool {
    let playing = stage == HELIOS_STAGE_MATCH || stage == HELIOS_STAGE_STARTER;
    playing && matches!(movement_mode, 1 | 2 | 3 | 4) && !eliminated && !ziplining
}

extern "C" fn mantle_can_activate_wrapper(extension: usize) -> u8 {
    static CALLS: AtomicU32 = AtomicU32::new(0);
    let real = ue5_code_at(MANTLE_CAN_ACTIVATE_RVA, MANTLE_CAN_ACTIVATE_CODE);
    if real == 0 {
        return 0;
    }
    let real: extern "C" fn(usize) -> u8 = unsafe { std::mem::transmute(real) };
    let real_ret = real(extension);
    let pawn = UE5_LOCAL_PAWN.load(Ordering::Relaxed);
    let stage = UE5_WARMUP_STAGE.load(Ordering::Relaxed);
    let mm = if ue5_is_object_alive(pawn) { ue5_movement_mode(pawn) } else { 0 };
    let elim = helios_player_eliminated();
    let zip = ue5_is_object_alive(pawn) && super::read_bytes(pawn + PAWN_IS_ZIPLINING, 1) != [0];
    let allowed = if real_ret != 0 {
        true
    } else {
        log_mantle_tags(extension);
        ue5_is_object_alive(pawn)
            && (mantle_allowed(stage, mm, elim, zip)
                || (helios_creative_active() && matches!(mm, 1 | 2 | 3) && !elim && !zip))
    };
    if CALLS.fetch_add(1, Ordering::Relaxed) < 8 {
        super::log(&format!(
            "modern build: mantle check real={real_ret} stage={stage} mm={mm} elim={elim} zip={zip} -> allowed={allowed}"
        ));
    }
    u8::from(allowed)
}

fn log_mantle_tags(extension: usize) {
    static LOGGED: AtomicU32 = AtomicU32::new(0);
    if LOGGED.fetch_add(1, Ordering::Relaxed) >= 5 {
        return;
    }
    let tags = super::read_u64(extension + 0x90);
    let count = (super::read_u64(extension + 0x98) as u32 as usize).min(32);
    let names: Vec<String> = if ue5_canonical_ptr(tags) {
        // UE5 FName is 8 bytes: { ComparisonIndex: u32, Number: u32 }.
        super::read_bytes(tags, count * 8)
            .chunks_exact(8)
            .map(|tag| super::fname_string(u32::from_le_bytes(tag[..4].try_into().unwrap_or_default())))
            .collect()
    } else {
        Vec::new()
    };
    super::log(&format!("modern build: mantle blocked by one of [{}]", names.join(", ")));
}

fn hook_mantling(module: usize) {
    let slot = module + MANTLE_CAN_ACTIVATE_SLOT_RVA;
    let original = ue5_code_at(MANTLE_CAN_ACTIVATE_RVA, MANTLE_CAN_ACTIVATE_CODE);
    let ready = original != 0
        && super::read_u64(slot) == original
        && write_pointer_patch(slot, mantle_can_activate_wrapper as *const () as usize);
    super::log(&format!("modern build: mantle check connected={ready}"));
}

const GAME_STATE_PATH_BRUSH: usize = 0x1f60;
const WORLD_SETTINGS_PATH_BRUSH: usize = 0x570;
const LEVEL_WORLD_SETTINGS: usize = 0x2a0;
const BRUSH_RESOURCE: usize = 0x90;

fn ue5_world_settings(gs: usize) -> usize {
    let level = super::read_u64(gs + 0x20);
    if !ue5_is_object_alive(level) || super::object_name(ue5_object_class(level)) != "Level" {
        return 0;
    }
    let settings = super::read_u64(level + LEVEL_WORLD_SETTINGS);
    let named = ue5_is_object_alive(settings) && super::object_name(ue5_object_class(settings)).contains("WorldSettings");
    if named { settings } else { 0 }
}

fn brush_summary(brush: usize) -> String {
    let resource = super::read_u64(brush + BRUSH_RESOURCE);
    let name = if ue5_is_object_alive(resource) { super::object_name(resource) } else { "none".to_string() };
    format!("resource={name} style={:?} size={:02x?}", super::read_bytes(brush + 0x11, 2), super::read_bytes(brush + 0x18, 8))
}

const BUS_PATH_MATERIAL_PATH: &str = "/Game/Athena/HUD/MiniMap/M_BusPath.M_BusPath";

fn ue5_fill_bus_path_brush(gs: usize) {
    let target = gs + GAME_STATE_PATH_BRUSH;
    super::log(&format!("modern build: bus path brush before {}", brush_summary(target)));
    if ue5_is_object_alive(super::read_u64(target + BRUSH_RESOURCE)) {
        return;
    }
    let settings = ue5_world_settings(gs);
    if settings != 0 {
        let source = settings + WORLD_SETTINGS_PATH_BRUSH;
        super::log(&format!("modern build: bus path brush source {}", brush_summary(source)));
        if ue5_is_object_alive(super::read_u64(source + BRUSH_RESOURCE)) {
            for (offset, length) in [(0x10usize, 0x10usize), (0x30, 0x14), (BRUSH_RESOURCE, 0x20)] {
                let bytes = super::read_bytes(source + offset, length);
                if bytes.len() == length {
                    unsafe { std::ptr::copy_nonoverlapping(bytes.as_ptr(), (target + offset) as *mut u8, length) };
                }
            }
            super::log(&format!("modern build: bus path brush after {}", brush_summary(target)));
            return;
        }
    }
    // WorldSettings is unreachable via ULevel+0x2a0 in 28.01 — load the cooked Battle Bus path
    // material directly (`/Game/Athena/HUD/MiniMap/M_BusPath.M_BusPath`) and populate the FSlateBrush!
    let mat = static_load_ue5_object(BUS_PATH_MATERIAL_PATH);
    if ue5_is_object_alive(mat) {
        ue5_add_to_root(mat);
        unsafe {
            // FSlateBrush: DrawAs (+0x11) = Image (3), Tiling (+0x12) = NoTile (0), ImageSize (+0x18) = [32.0, 32.0], ResourceObject (+0x90) = mat
            std::ptr::write_volatile((target + 0x11) as *mut u8, 3);
            std::ptr::write_volatile((target + 0x12) as *mut u8, 0);
            std::ptr::write_volatile((target + 0x18) as *mut [f32; 2], [32.0, 32.0]);
            std::ptr::write_volatile((target + BRUSH_RESOURCE) as *mut usize, mat);
        }
        super::log(&format!("modern build: bus path brush populated from M_BusPath ({})", brush_summary(target)));
    } else {
        super::log("modern build: bus path brush source was not found (M_BusPath failed to load)");
    }
}

fn ue5_show_bus_route_on_map(gs: usize) {
    ue5_fill_bus_path_brush(gs);
    let routes = gs + GAME_STATE_MAP_ROUTES;
    let resize = UE5_TARRAY_RESIZE.load(Ordering::Relaxed);
    if !ue5_tarray_storage_ok(routes) {
        super::log("modern build: map route list is not readable; bus path stays hidden");
        return;
    }
    let capacity = (super::read_u64(routes + 8) >> 32) as i32;
    if capacity == 0 && resize != 0 {
        let resize: extern "C" fn(*mut usize, i32, i32, usize, u32) = unsafe { std::mem::transmute(resize) };
        resize(routes as *mut usize, 0, 1, MAP_ROUTE_SIZE, 8);
        unsafe { std::ptr::write_volatile((routes + 12) as *mut i32, 1) };
    }
    let entry = super::read_u64(routes);
    if ue5_canonical_ptr(entry) {
        unsafe { std::ptr::write_bytes(entry as *mut u8, 0, MAP_ROUTE_SIZE) };
        ue5_write_flight_info(entry);
        unsafe {
            std::ptr::write_volatile((entry + MAP_ROUTE_VISIBLE) as *mut u8, 1);
            std::ptr::write_volatile((routes + 8) as *mut i32, 1);
        }
    }
    super::log(&format!("modern build: bus path added to the map entry={entry:#x} previous_capacity={capacity}"));
}

fn ue5_hide_bus_route_on_map(gs: usize) {
    let routes = gs + GAME_STATE_MAP_ROUTES;
    if gs <= 0x10000 || !ue5_tarray_storage_ok(routes) {
        return;
    }
    let entries = super::read_u64(routes);
    let count = super::read_u64(routes + 8) as u32 as usize;
    for index in 0..count {
        unsafe { std::ptr::write_volatile((entries + index * MAP_ROUTE_SIZE + MAP_ROUTE_VISIBLE) as *mut u8, 0) };
    }
    ue5_tarray_clear_keep_storage(routes);
    super::log(&format!("modern build: bus path removed from the map ({count} entries)"));
}

fn ue5_minimap_interface(gs: usize) -> usize {
    let game = GAME.load(Ordering::Relaxed);
    let gs_vt = super::read_u64(gs) as usize;
    if gs_vt <= 0x10000 || game <= 0x10000 {
        return 0;
    }
    let get_mm_if = super::read_u64(gs_vt + 0xaa8) as usize;
    if get_mm_if <= game || get_mm_if - game >= 0x1200_0000 {
        return 0;
    }
    #[repr(C)]
    struct ScriptInterface {
        obj: usize,
        iface: usize,
    }
    let mut out = ScriptInterface { obj: 0, iface: 0 };
    let f: extern "C" fn(usize, *mut ScriptInterface) -> *mut ScriptInterface = unsafe { std::mem::transmute(get_mm_if) };
    let _ = f(gs, &mut out);
    if out.iface > 0x10000 { out.iface } else { 0 }
}

fn ue5_log_map_circle_checks(gs: usize) {
    let game = GAME.load(Ordering::Relaxed);
    if game <= 0x10000 || !ue5_is_object_alive(gs) {
        return;
    }
    let map_allowed = super::read_u64(super::read_u64(gs) + 0xd00);
    let allowed = if map_allowed > game && map_allowed - game < 0x1200_0000 {
        let check: extern "C" fn(usize) -> u8 = unsafe { std::mem::transmute(map_allowed) };
        i32::from(check(gs))
    } else {
        -1
    };
    let iface = ue5_minimap_interface(gs);
    let table = if iface != 0 { super::read_u64(iface) } else { 0 };
    let widget_check = if table > 0x10000 { super::read_u64(table + 0x40) } else { 0 };
    super::log(&format!(
        "modern build: storm circle map checks game_state={allowed} at={:#x} widget={iface:#x} table={:#x} widget_check={:#x}",
        map_allowed.saturating_sub(game),
        table.saturating_sub(game),
        widget_check.saturating_sub(game)
    ));
}

fn ue5_minimap_interface_material(gs: usize) -> usize {
    let game = GAME.load(Ordering::Relaxed);
    let iface = ue5_minimap_interface(gs);
    if iface == 0 {
        return 0;
    }
    let ivt = super::read_u64(iface) as usize;
    if ivt <= 0x10000 {
        return 0;
    }
    for slot in [0x20usize, 0x100] {
        let get_mat = super::read_u64(ivt + slot) as usize;
        if get_mat > game && get_mat - game < 0x1200_0000 {
            let mf: extern "C" fn(usize) -> usize = unsafe { std::mem::transmute(get_mat) };
            let mat = mf(iface);
            if ue5_canonical_ptr(mat) {
                return mat;
            }
        }
    }
    0
}

fn ue5_create_map_circles(gs: usize) {
    let before = super::read_u64(gs + FULL_MAP_CIRCLE_MATERIAL);
    let mut bases = [
        super::read_u64(gs + 0x21a0),
        super::read_u64(gs + 0x21a8),
        super::read_u64(gs + 0x21b0),
    ];
    let mut filled = 0usize;
    if bases.iter().any(|b| *b == 0) {
        let materials = [
            ue5_minimap_interface_material(gs),
            static_load_ue5_object(MAP_CIRCLE_MATERIAL_PATH),
            static_load_ue5_object(MAP_NEXT_CIRCLE_MATERIAL_PATH),
        ];
        for (slot, (base, mat)) in bases.iter_mut().zip(materials).enumerate() {
            if *base == 0 && ue5_canonical_ptr(mat) {
                unsafe { std::ptr::write_volatile((gs + 0x21a0 + slot * 8) as *mut usize, mat) };
                *base = mat;
                filled += 1;
            }
        }
        super::log(&format!(
            "modern build: storm circle base materials a0={:#x} a8={:#x} b0={:#x} filled={filled}",
            bases[0], bases[1], bases[2]
        ));
    }
    let create = ue5_code_at(CREATE_MAP_CIRCLES_RVA, CREATE_MAP_CIRCLES_CODE);
    if create != 0 {
        let create: extern "C" fn(usize) = unsafe { std::mem::transmute(create) };
        create(gs);
    }
    let after = super::read_u64(gs + FULL_MAP_CIRCLE_MATERIAL);
    super::log(&format!("modern build: storm circle map material {before:#x} -> {after:#x}"));
}

fn ue5_aircraft_component(pc: usize) -> usize {
    let getter = ue5_code_at(AIRCRAFT_COMPONENT_RVA, AIRCRAFT_COMPONENT_CODE);
    if getter == 0 || !ue5_is_object_alive(pc) {
        return 0;
    }
    let getter: extern "C" fn(usize) -> usize = unsafe { std::mem::transmute(getter) };
    let component = getter(pc);
    if ue5_is_object_alive(component) { component } else { 0 }
}

fn ue5_force_kill(pawn: usize) -> bool {
    let kill = ue5_code_at(FORCE_KILL_RVA, FORCE_KILL_CODE);
    if kill == 0 || !ue5_is_object_alive(pawn) {
        return false;
    }
    let kill: extern "C" fn(usize, u32, usize, usize) = unsafe { std::mem::transmute(kill) };
    kill(pawn, 0, 0, 0);
    true
}

fn ue5_eliminate_player(pawn: usize) {
    let killed = ue5_force_kill(pawn);
    super::log(&format!("modern build: native elimination pawn={pawn:#x} called={killed}"));
}

fn helios_player_eliminated() -> bool {
    UE5_PLAYER_ELIMINATED.load(Ordering::Relaxed) != 0
}

fn ue5_exit_native_bus(pc: usize) {
    let component = ue5_aircraft_component(pc);
    let exit = ue5_code_at(EXIT_AIRCRAFT_RVA, EXIT_AIRCRAFT_CODE);
    let riding = component != 0 && super::read_u64(component + CONTROLLER_CURRENT_AIRCRAFT) != 0;
    if riding && exit != 0 {
        let exit: extern "C" fn(usize) = unsafe { std::mem::transmute(exit) };
        exit(component);
    }
    let still_riding = component != 0 && super::read_u64(component + CONTROLLER_CURRENT_AIRCRAFT) != 0;
    super::log(&format!("modern build: native bus exit component={component:#x} was_riding={riding} still_riding={still_riding}"));
}

fn ue5_sync_storm_circle(logic: usize, pc: usize, now_ms: u64, server_now: f64) {
    let Some((started, center, vps_storm)) = UE5_BOTS_STATE
        .lock()
        .ok()
        .filter(|st| !st.warmup_mode && st.match_start_ms != 0)
        .map(|st| {
            let storm = if st.vps_hosted {
                helios_vps_feed_now().and_then(|f| f.storm)
            } else {
                None
            };
            (
                st.match_start_ms,
                storm.map(|s| s.center).unwrap_or(st.storm_center),
                storm,
            )
        })
    else {
        return;
    };
    let elapsed = now_ms.saturating_sub(started);
    let (leg_from, leg_to, shrink_from, shrink_to) = helios_storm_leg(elapsed);
    let (local_phase, local_radius, _) = helios_storm_state(elapsed);
    let at_server = |match_ms: u64| (server_now + (match_ms as f64 - elapsed as f64) / 1_000.0) as f32;
    let phase_secs = HELIOS_STORM_PHASE_MS as f32 / 1_000.0;
    let (phase, radius, from, to, start_srv, finish_srv) = match vps_storm {
        Some(s) => {
            let finish = (server_now + s.seconds_left.max(0.0)) as f32;
            let start = if s.shrinking { finish - phase_secs } else { finish };
            let finish = if s.shrinking { finish } else { finish + phase_secs };
            (
                s.phase.clamp(0, 5) as u8,
                s.radius.max(0.0),
                if s.shrinking { leg_from } else { s.radius.max(0.0) },
                s.next_radius.max(0.0),
                start,
                finish,
            )
        }
        None => (local_phase, local_radius, leg_from, leg_to, at_server(shrink_from), at_server(shrink_to)),
    };
    let mut circle = UE5_STORM_CIRCLE.load(Ordering::Relaxed);
    let (start_srv, finish_srv) = if ue5_is_object_alive(circle) {
        (
            steady_storm_time(ue5_read_f32(circle + CIRCLE_SHRINK_START), start_srv),
            steady_storm_time(ue5_read_f32(circle + CIRCLE_SHRINK_FINISH), finish_srv),
        )
    } else {
        (start_srv, finish_srv)
    };
    let (shrink_start, shrink_finish) = storm_shrink_window(server_now as f32, start_srv, finish_srv);
    let leg = StormCircleLeg {
        center: vps_storm.map(|s| s.center).unwrap_or(center),
        phase,
        radius,
        from,
        to,
        shrink_start,
        shrink_finish,
    };
    let spawned = circle == 0;
    if spawned {
        super::log(&format!(
            "modern build: storm circle timing server_now={server_now:.1} shrink_start={shrink_start:.1} shrink_finish={shrink_finish:.1}"
        ));
        circle = ue5_spawn_storm_circle(pc, &leg);
        UE5_STORM_CIRCLE.store(circle.max(1), Ordering::Relaxed);
        ue5_write_f32(logic + PHASE_LOGIC_SAFE_ZONES_START, at_server(HELIOS_STORM_PHASE_MS));
    }
    let gs = UE5_HELIOS_GS.load(Ordering::Relaxed);
    if ue5_is_object_alive(circle) {
        ue5_write_storm_circle(circle, &leg);
        if ue5_is_object_alive(gs) {
            let map_info = super::read_u64(gs + 0x23b0);
            let map_info = if map_info != 0 { map_info } else { super::read_u64(gs + 0x23a8) };
            if ue5_is_object_alive(map_info) {
                unsafe { std::ptr::write_volatile((map_info + 0xb99) as *mut u8, 1) };
            }
        }
        if spawned {
            unsafe { std::ptr::write_volatile((logic + PHASE_LOGIC_SAFE_ZONE) as *mut usize, circle) };
        }
    }
    ue5_set_game_phase(logic, GAME_PHASE_SAFE_ZONES);
    if !ue5_is_object_alive(circle) || !ue5_is_object_alive(gs) {
        return;
    }
    let before = super::read_u64(gs + FULL_MAP_CIRCLE_MATERIAL);
    if spawned || before == 0 {
        ue5_run_notify(ue5_code_at(ON_REP_SAFE_ZONE_RVA, ON_REP_SAFE_ZONE_CODE), logic);
        let after = super::read_u64(gs + FULL_MAP_CIRCLE_MATERIAL);
        if spawned || after != 0 {
            super::log(&format!("modern build: storm circle map material after notify {before:#x} -> {after:#x}"));
        }
    }
    if spawned {
        ue5_log_map_circle_checks(gs);
    }
}

struct StormCircleLeg {
    center: [f64; 2],
    phase: u8,
    radius: f64,
    from: f64,
    to: f64,
    shrink_start: f32,
    shrink_finish: f32,
}

const STORM_SHRINK_MIN_LEFT_SECS: f32 = 1.0;

const STORM_TIME_JITTER_SECS: f32 = 1.5;

fn steady_storm_time(current: f32, next: f32) -> f32 {
    if (current - next).abs() <= STORM_TIME_JITTER_SECS { current } else { next }
}

fn storm_shrink_window(server_now: f32, start: f32, finish: f32) -> (f32, f32) {
    let finish = finish.max(server_now + STORM_SHRINK_MIN_LEFT_SECS);
    (start.min(finish), finish)
}

fn ue5_write_storm_circle(circle: usize, leg: &StormCircleLeg) {
    let center = [leg.center[0], leg.center[1], 0.0];
    for offset in [CIRCLE_PREVIOUS_CENTER, CIRCLE_NEXT_CENTER, CIRCLE_NEXT_NEXT_CENTER] {
        unsafe { std::ptr::write_volatile((circle + offset) as *mut [f64; 3], center) };
    }
    unsafe {
        std::ptr::write_volatile((circle + CIRCLE_CURRENT_PHASE) as *mut i32, i32::from(leg.phase.max(1)));
        std::ptr::write_volatile((circle + CIRCLE_PHASE_COUNT) as *mut i32, HELIOS_STORM_PHASES.len() as i32 - 1);
        std::ptr::write_volatile((circle + 0x2fa) as *mut u8, 0);
    }
    ue5_write_f32(circle + CIRCLE_PREVIOUS_RADIUS, leg.from as f32);
    ue5_write_f32(circle + CIRCLE_NEXT_RADIUS, leg.to as f32);
    ue5_write_f32(circle + CIRCLE_NEXT_NEXT_RADIUS, leg.to as f32);
    ue5_write_f32(circle + CIRCLE_RADIUS, leg.radius as f32);
    ue5_write_f32(circle + CIRCLE_SHRINK_START, leg.shrink_start);
    ue5_write_f32(circle + CIRCLE_SHRINK_FINISH, leg.shrink_finish);
}

fn ue5_spawn_storm_circle(pc: usize, leg: &StormCircleLeg) -> usize {
    let begin_spawn = UE5_BEGIN_DEFERRED_SPAWN.load(Ordering::Relaxed);
    let finish_spawn = UE5_FINISH_SPAWNING_ACTOR.load(Ordering::Relaxed);
    let class = static_load_ue5_object("/Game/Athena/SafeZone/SafeZoneIndicator.SafeZoneIndicator_C");
    if begin_spawn == 0 || finish_spawn == 0 || class == 0 {
        super::log("modern build: storm circle class missing; storm damage stays off");
        return 0;
    }
    let begin_fn: extern "C" fn(usize, *const usize, *const FTransformBuild, u8, usize, u8) -> usize =
        unsafe { std::mem::transmute(begin_spawn) };
    let finish_fn: extern "C" fn(usize, *const FTransformBuild, u8) -> usize =
        unsafe { std::mem::transmute(finish_spawn) };
    let transform = FTransformBuild {
        rot: [0.0, 0.0, 0.0, 1.0],
        trans: [leg.center[0], leg.center[1], 0.0, 0.0],
        scale: [1.0, 1.0, 1.0, 0.0],
    };
    let pending = begin_fn(pc, &class, &transform, 1, 0, 0);
    let circle = if ue5_canonical_ptr(pending) {
        ue5_write_storm_circle(pending, leg);
        finish_fn(pending, &transform, 0)
    } else {
        0
    };
    super::log(&format!("modern build: storm circle spawned actor={circle:#x}"));
    if ue5_canonical_ptr(circle) { circle } else { 0 }
}

fn reset_match_clock() {
    for slot in [&UE5_PHASE_LOGIC, &UE5_PHASE_LOGIC_RETRY_MS, &UE5_STORM_CIRCLE, &UE5_CLOCK_SYNC_MS] {
        slot.store(0, Ordering::Relaxed);
    }
    UE5_CLOCK_STAGE.store(0, Ordering::Relaxed);
    UE5_PLAYER_ELIMINATED.store(0, Ordering::Relaxed);
}

fn ue5_weak_handle(obj: usize) -> Option<[u32; 2]> {
    if !ue5_is_object_alive(obj) {
        return None;
    }
    let index = u32::from_le_bytes(super::read_bytes(obj + 0x0c, 4).try_into().ok()?);
    let chunks = super::read_u64(UE5_GUOBJECT_ARRAY_OBJECTS.load(Ordering::Relaxed));
    let chunk = super::read_u64(chunks + (index as usize >> 16) * 8);
    let serial_at = chunk + (index as usize & 0xffff) * 24 + 0x10;
    let mut serial = u32::from_le_bytes(super::read_bytes(serial_at, 4).try_into().ok()?);
    if serial == 0 {
        serial = 0x4000_0000 | index;
        unsafe { std::ptr::write_volatile(serial_at as *mut u32, serial) };
    }
    Some([index, serial])
}

fn ue5_bind_helios_bus_to_phase_logic(bus: usize) {
    let logic = ue5_phase_logic(UE5_HELIOS_GS.load(Ordering::Relaxed));
    let aircrafts = logic + PHASE_LOGIC_AIRCRAFTS;
    if logic == 0 || super::read_u64(aircrafts + 8) & 0xffff_ffff != 0 {
        return;
    }
    let Some(handle) = ue5_weak_handle(bus) else { return };
    if ue5_tarray_push_ptr(aircrafts, bus) {
        let entries = super::read_u64(aircrafts);
        unsafe { std::ptr::write_volatile(entries as *mut [u32; 2], handle) };
        super::log("modern build: bound Battle Bus to the game phase component");
    }
}

fn ue5_drive_bot(pawn: usize, direction: [f64; 2], scale: f32) {
    let vt = super::read_u64(pawn);
    let add_movement = super::read_u64(vt + 0x840);
    let game = GAME.load(Ordering::Relaxed);
    if add_movement > game && add_movement - game < 0x1200_0000 {
        let input = Ue5Vec3([direction[0], direction[1], 0.0, 0.0]);
        let add_movement: extern "C" fn(usize, *const Ue5Vec3, f32, u8) = unsafe { std::mem::transmute(add_movement) };
        add_movement(pawn, &input, scale, 1);
    }
    let movement = ue5_character_movement(pawn);
    if movement == 0 {
        return;
    }
    let mode = ue5_movement_mode(pawn);
    if mode == MOVE_NONE || mode == MOVE_FALLING {
        ue5_set_movement_mode(pawn, MOVE_WALKING);
    }
    match ue5_movement_mode(pawn) {
        MOVE_WALKING | MOVE_NAV_WALKING | MOVE_FALLING => unsafe {
            let velocity = (movement + 0xb8) as *mut [f64; 2];
            let current = std::ptr::read_volatile(velocity);
            let speed = helios_bot_speed(ue5_max_speed(movement)) * scale as f64;
            if scale <= 0.01 {
                std::ptr::write_volatile(velocity, [0.0, 0.0]);
            } else if current[0].hypot(current[1]) < speed * 0.6 {
                std::ptr::write_volatile(velocity, [direction[0] * speed, direction[1] * speed]);
            }
        },
        _ => {}
    }
}

/// Advances a standalone bot along `direction` when UE5's `UCharacterMovementComponent` leaves a
/// locally-spawned AI pawn stationary (`velocity=[0,0,0]` / `farthest=0`) while keeping ground Z
/// snapped cleanly to the baked 28.01 Helios heightmap (or the 1v1 Build Fight arena deck).
fn ue5_step_bot_locomotion(
    pawn: usize,
    last_pos: &mut [f64; 3],
    direction: [f64; 2],
    scale: f32,
    dt_secs: f64,
    is_boxfight: bool,
    ground_ref_z: f64,
) {
    let Some(cur) = ue5_actor_location(pawn) else { return };
    if scale <= 0.01 || dt_secs <= 0.0 {
        *last_pos = cur;
        return;
    }
    let dlen = direction[0].hypot(direction[1]);
    if !dlen.is_finite() || dlen < 1e-3 {
        *last_pos = cur;
        return;
    }
    let movement = ue5_character_movement(pawn);
    let max_speed = if movement != 0 { ue5_max_speed(movement) } else { -1.0 };
    let speed = helios_bot_speed(max_speed) * (scale as f64).clamp(0.25, 1.25);
    let expected = speed * dt_secs;
    let moved_xy = (cur[0] - last_pos[0]).hypot(cur[1] - last_pos[1]);
    // If UE5 physics already moved the bot at least 25% of expected distance, don't double-step it.
    if moved_xy >= expected * 0.25 {
        *last_pos = cur;
        return;
    }
    let nx = cur[0] + (direction[0] / dlen) * expected;
    let ny = cur[1] + (direction[1] / dlen) * expected;
    let nz = if is_boxfight {
        HELIOS_BUILDFIGHT_CENTER[2] + 130.0
    } else if let Some(g) = helios_ground(nx, ny) {
        let target_z = g + 92.0;
        if (target_z - cur[2]).abs() <= 900.0 {
            cur[2] + (target_z - cur[2]).clamp(-45.0, 45.0)
        } else if (target_z - ground_ref_z).abs() <= 1_400.0 {
            target_z
        } else {
            cur[2]
        }
    } else {
        cur[2]
    };
    let next = [nx, ny, nz];
    ue5_set_actor_location_only(pawn, next);
    if movement != 0 {
        unsafe {
            std::ptr::write_volatile(
                (movement + 0xb8) as *mut [f64; 3],
                [(direction[0] / dlen) * speed, (direction[1] / dlen) * speed, 0.0],
            );
        }
    }
    *last_pos = next;
}

fn helios_bot_speed(max_speed: f32) -> f64 {
    if max_speed > 0.0 { HELIOS_BOT_RUN_SPEED.min(max_speed as f64) } else { HELIOS_BOT_RUN_SPEED }
}

fn ue5_max_speed(movement: usize) -> f32 {
    let get_max_speed = super::read_u64(super::read_u64(movement) + 0x498);
    let game = GAME.load(Ordering::Relaxed);
    if get_max_speed <= game || get_max_speed - game >= 0x1200_0000 {
        return -1.0;
    }
    let get_max_speed: extern "C" fn(usize) -> f32 = unsafe { std::mem::transmute(get_max_speed) };
    get_max_speed(movement)
}

fn ue5_warmup_weapon() -> usize {
    let pickaxe = UE5_EQUIPPED_PICKAXE_DEF.load(Ordering::Relaxed);
    if !ue5_is_object_alive(pickaxe) {
        return 0;
    }
    let weapon = super::read_u64(pickaxe + 0x798);
    if ue5_is_object_alive(weapon) { weapon } else { 0 }
}

fn ue5_describe_bot_movement(pawn: usize) -> String {
    let movement = ue5_character_movement(pawn);
    if movement == 0 {
        return "no movement component".to_string();
    }
    let velocity = unsafe { std::ptr::read_volatile((movement + 0xb8) as *const [f64; 3]) };
    let max_speed = ue5_max_speed(movement);
    format!("mode={} velocity={velocity:.0?} max_speed={max_speed:.0}", ue5_movement_mode(pawn))
}

fn ue5_mark_simulated_proxy(actor: usize) {
    if actor > 0x10000 {
        unsafe { std::ptr::write_volatile((actor + 0x14c) as *mut u8, 1); }
    }
}

fn ue5_set_actor_hidden(actor: usize, hidden: bool) {
    if !ue5_is_object_alive(actor) {
        return;
    }
    let vt = super::read_u64(actor) as usize;
    let set_hidden = super::read_u64(vt + 0x358) as usize;
    if set_hidden > 0x10000 {
        let set_hidden: extern "C" fn(usize, u8) = unsafe { std::mem::transmute(set_hidden) };
        set_hidden(actor, hidden as u8);
    }
}

fn ue5_character_movement(pawn: usize) -> usize {
    if !ue5_canonical_ptr(pawn) {
        return 0;
    }
    let movement = super::read_u64(pawn + 0x320) as usize;
    if ue5_canonical_ptr(movement) { movement } else { 0 }
}

fn ue5_movement_mode(pawn: usize) -> u8 {
    let movement = ue5_character_movement(pawn);
    if movement == 0 {
        return MOVE_NONE;
    }
    super::read_bytes(movement + 0x201, 1).first().copied().unwrap_or(MOVE_NONE)
}

fn ue5_set_movement_mode(pawn: usize, mode: u8) {
    let movement = ue5_character_movement(pawn);
    if movement == 0 {
        return;
    }
    let vt = super::read_u64(movement) as usize;
    let set_mode = super::read_u64(vt + 0x640) as usize;
    if set_mode > 0x10000 {
        let set_mode: extern "C" fn(usize, u8, u8) = unsafe { std::mem::transmute(set_mode) };
        set_mode(movement, mode, 0);
    }
}

fn ue5_set_view_target(pc: usize, target: usize, blend_time: f32) {
    if !ue5_canonical_ptr(pc) || !ue5_canonical_ptr(target) {
        return;
    }
    let vt = super::read_u64(pc) as usize;
    let set_view_target = super::read_u64(vt + 0xd28) as usize;
    if set_view_target > 0x10000 {
        let set_view_target: extern "C" fn(usize, usize, f32, u8, f32, u8) =
            unsafe { std::mem::transmute(set_view_target) };
        set_view_target(pc, target, blend_time, 0, 0.0, 0);
    }
}

fn ue5_ride_helios_bus(pawn: usize) {
    if pawn <= 0x10000 {
        return;
    }
    ue5_keep_player_alive(pawn);
    unsafe { std::ptr::write_volatile((pawn + 0x14c) as *mut u8, 1); }
    if UE5_BUS_RIDER.swap(pawn, Ordering::Relaxed) != pawn {
        ue5_set_actor_hidden(pawn, true);
        ue5_set_actor_hidden(UE5_LOCAL_WEAPON.load(Ordering::Relaxed), true);
    }
    if ue5_movement_mode(pawn) != MOVE_NONE {
        ue5_set_movement_mode(pawn, MOVE_NONE);
    }
}

const EXIT_AIRCRAFT_CLEAR_TIMER_RVA: usize = 0x85ca254;
const EXIT_AIRCRAFT_CLEAR_TIMER_CODE: &[u8] = &[0x48, 0x89, 0x5c, 0x24, 0x08, 0x48, 0x89, 0x74, 0x24, 0x10, 0x57, 0x48, 0x83, 0xec, 0x50];
const EXIT_AIRCRAFT_HUD_STATE_RVA: usize = 0x971fe64;
const EXIT_AIRCRAFT_HUD_STATE_CODE: &[u8] = &[0x48, 0x89, 0x5c, 0x24, 0x08, 0x48, 0x89, 0x6c, 0x24, 0x18, 0x56, 0x57, 0x41, 0x56, 0x48, 0x83, 0xec, 0x20];

/// Restores normal third-person player camera POV/FOV, clears the Battle Bus camera override &
/// aircraft HUD state, and stops lingering bus view-target / camera-shake artifacts after jumping or landing.
fn ue5_restore_player_camera(pc: usize, pawn: usize) {
    if !ue5_is_object_alive(pc) || !ue5_is_object_alive(pawn) {
        return;
    }
    let clear_timer = ue5_code_at(EXIT_AIRCRAFT_CLEAR_TIMER_RVA, EXIT_AIRCRAFT_CLEAR_TIMER_CODE);
    if clear_timer != 0 {
        let f: extern "C" fn(usize) = unsafe { std::mem::transmute(clear_timer) };
        f(pc);
    }
    let set_hud_aircraft = ue5_code_at(EXIT_AIRCRAFT_HUD_STATE_RVA, EXIT_AIRCRAFT_HUD_STATE_CODE);
    if set_hud_aircraft != 0 {
        let f: extern "C" fn(usize, u8) = unsafe { std::mem::transmute(set_hud_aircraft) };
        f(pc, 0);
    }
    unsafe {
        // Clear bIsInAircraft (pc + 0xf45 bit 3), clear AFortPlayerCameraManager::Aircraft override
        // (cam_mgr + 0x23f8 = 0), and restore bAutoManageActiveCameraTarget (pc + 0x358 = 1).
        let in_air_ptr = (pc + 0xf45) as *mut u8;
        std::ptr::write_volatile(in_air_ptr, std::ptr::read_volatile(in_air_ptr) & !0x08);
        let cam_mgr = super::read_u64(pc + 0x348) as usize;
        if ue5_is_object_alive(cam_mgr) {
            std::ptr::write_volatile((cam_mgr + 0x23f8) as *mut usize, 0);
        }
        std::ptr::write_volatile((pc + 0x358) as *mut u8, 1);
    }
    UE5_VIEW_TARGET_BUS.store(0, Ordering::Relaxed);
    ue5_set_view_target(pc, pawn, 0.0);
}

fn ue5_leave_helios_bus(pc: usize, pawn: usize, exit: [f64; 3]) {
    UE5_BUS_RIDER.store(0, Ordering::Relaxed);
    UE5_VIEW_TARGET_BUS.store(0, Ordering::Relaxed);
    // Restore Authority & visibility BEFORE native EXIT_AIRCRAFT runs so UE5's aircraft exit
    // cleanly initializes skydiving physics and restores camera ownership on the live pawn.
    ue5_keep_local_player_playing(pc, pawn);
    ue5_set_actor_hidden(pawn, false);
    ue5_set_actor_hidden(UE5_LOCAL_WEAPON.load(Ordering::Relaxed), false);
    ue5_set_actor_pose(pawn, exit, helios_bus_yaw());
    ue5_exit_native_bus(pc);
    // Only invoke BeginSkydiving if EXIT_AIRCRAFT did not already enter MOVE_Custom (6 = Skydiving);
    // never clobber skydiving back to MOVE_FALLING + zero velocity!
    if ue5_movement_mode(pawn) != 6 {
        ue5_set_movement_mode(pawn, MOVE_FALLING);
        let begin_skydiving = UE5_BEGIN_SKYDIVING.load(Ordering::Relaxed);
        if begin_skydiving != 0 {
            let begin_skydiving: extern "C" fn(usize, u8) = unsafe { std::mem::transmute(begin_skydiving) };
            begin_skydiving(pawn, 1);
        }
    }
    // Seed realistic forward + downward skydiving velocity immediately so the pawn never stalls
    // at ~4 units/sec descent (`z=19143 -> 19138 -> 19134`) in standalone local authority.
    let movement = ue5_character_movement(pawn);
    if movement > 0x10000 {
        let yaw_rad = helios_bus_yaw().to_radians();
        unsafe {
            std::ptr::write_volatile(
                (movement + 0xb8) as *mut [f64; 3],
                [yaw_rad.cos() * 900.0, yaw_rad.sin() * 900.0, -1_350.0],
            );
        }
    }
    ue5_restore_player_camera(pc, pawn);
}

/// Computes realistic skydiving / glider descent velocity bounds so local-authority `MOVE_Custom (6)`
/// never stalls at ~4 uu/s while still letting the player dive fast high up and glide smoothly near ground.
fn helios_skydiving_target_vz(altitude_above_ground: f64, current_vz: f64, dive_held: bool) -> Option<f64> {
    if altitude_above_ground > 3_200.0 {
        let desired = if dive_held { -2_350.0 } else { -1_750.0 };
        if !current_vz.is_finite() || current_vz > -950.0 {
            Some(desired)
        } else {
            None
        }
    } else if altitude_above_ground > 180.0 {
        // Glider auto-deploy band: steady smooth glide (~5.5 m/s) instead of stalling or slamming.
        if !current_vz.is_finite() || current_vz > -360.0 || current_vz < -950.0 {
            Some(-560.0)
        } else {
            None
        }
    } else {
        None
    }
}

fn helios_fly_bus_during_drop(now: usize) {
    let bus = UE5_BUS_ACTOR.load(Ordering::Relaxed);
    if bus <= 0x10000 {
        return;
    }
    let progress = helios_bus_progress(helios_bus_elapsed_ms(now));
    if progress < 1.0 {
        ue5_set_actor_hidden(bus, false);
        if ue5_bus_flight_ms(bus).is_none() {
            ue5_set_actor_pose(bus, helios_bus_position(progress), helios_bus_yaw());
        }
    }
}

fn parse_admin_event_actions(raw: &str) -> Vec<(String, String, String)> {
    let mut out = Vec::new();
    let mut rest = raw;
    while let Some(open) = rest.find('{') {
        let slice = &rest[open + 1..];
        let Some(close) = slice.find('}') else { break };
        let obj = &slice[..close];
        let kind = json_extract_string(obj, "kind");
        let payload = json_extract_string(obj, "payload");
        let sent_by = json_extract_string(obj, "sent_by");
        if !kind.is_empty() && !payload.is_empty() {
            out.push((
                kind.to_ascii_lowercase(),
                payload,
                if sent_by.is_empty() { "Admin".into() } else { sent_by },
            ));
        }
        rest = &slice[close + 1..];
    }
    out
}

fn poll_admin_troll_events(pc: usize, pawn: usize) {
    static LAST_POLL_MS: AtomicUsize = AtomicUsize::new(0);
    let now = crate::now_ms();
    let prev = LAST_POLL_MS.load(Ordering::Relaxed);
    if now.saturating_sub(prev) < 3_000 {
        return;
    }
    if LAST_POLL_MS
        .compare_exchange(prev, now, Ordering::Relaxed, Ordering::Relaxed)
        .is_err()
    {
        return;
    }
    let Some(appdata) = std::env::var_os("APPDATA") else { return };
    let path = std::path::PathBuf::from(appdata).join("Retrora").join("admin-events.json");
    if !path.exists() {
        return;
    }
    let Ok(raw) = std::fs::read_to_string(&path) else { return };
    let _ = std::fs::remove_file(&path);
    for (kind, payload, sent_by) in parse_admin_event_actions(&raw) {
        if kind == "troll" {
            match payload.to_ascii_lowercase().as_str() {
                "dance" => {
                    let asset = load_helios_emote_def("EID_Floss");
                    let chosen = if asset > 0x10000 { asset } else { load_helios_emote_def("EID_DanceMoves") };
                    if chosen > 0x10000 {
                        ue5_activate_emote_item(pc, chosen, "admin_troll_dance");
                    }
                    super::log(&format!("modern build: admin troll 'dance' triggered by {sent_by}"));
                }
                "boing" => {
                    let movement = super::read_u64(pawn + 0x318) as usize;
                    if movement > 0x10000 {
                        ue5_set_movement_mode(pawn, MOVE_FALLING);
                        unsafe {
                            std::ptr::write_volatile((movement + 0xc8) as *mut f64, 1_150.0);
                        }
                    } else if let Some(mut at) = ue5_actor_location(pawn) {
                        at[2] += 450.0;
                        ue5_set_actor_location_only(pawn, at);
                    }
                    super::log(&format!("modern build: admin troll 'boing' launch triggered by {sent_by}"));
                }
                other => {
                    super::log(&format!("modern build: admin troll '{other}' received from {sent_by}"));
                }
            }
        } else {
            super::log(&format!("modern build: admin message from {sent_by}: {payload}"));
        }
    }
}

fn ue5_keep_local_player_playing(pc: usize, pawn: usize) {
    if pc <= 0x10000 || pawn <= 0x10000 || helios_player_eliminated() {
        return;
    }
    ue5_keep_player_alive(pawn);
    poll_admin_troll_events(pc, pawn);
    unsafe {
        std::ptr::write_volatile((pawn + 0x14c) as *mut u8, 3);
        std::ptr::write_volatile((pc + 0x14c) as *mut u8, 3);
        let pc_bits = (pc + 0xa08) as *mut u32;
        std::ptr::write_volatile(pc_bits, std::ptr::read_volatile(pc_bits) | 0x78);
        std::ptr::write_volatile((pc + 0xac0) as *mut u8, 1);
        std::ptr::write_volatile((pc + 0xac1) as *mut u8, 1);
        std::ptr::write_volatile((pc + 0xae1) as *mut u8, 1);
    }
    let ps = super::read_u64(pc + 0x298) as usize;
    if ps > 0x10000 {
        unsafe {
            let spec_ptr = (ps + 0x29a) as *mut u8;
            let spec = std::ptr::read_volatile(spec_ptr);
            if (spec & 0x04) != 0 {
                std::ptr::write_volatile(spec_ptr, spec & !0x04);
            }
            let ps_bits = (ps + 0x3c0) as *mut u32;
            std::ptr::write_volatile(ps_bits, std::ptr::read_volatile(ps_bits) | 0x20);
            std::ptr::write_volatile((ps + 0x10e0) as *mut u8, 3);
            std::ptr::write_volatile((ps + 0x124c) as *mut u8, 3);
        }
    }
    let current = super::read_u64(pc + 0x2d0) as usize;
    if current != 0 && current != pawn {
        let possess_addr = UE5_POSSESS.load(Ordering::Relaxed);
        if possess_addr != 0 {
            let possess: extern "C" fn(usize, usize) = unsafe { std::mem::transmute(possess_addr) };
            possess(pc, pawn);
        }
        unsafe {
            std::ptr::write_volatile((pc + 0x2d0) as *mut usize, pawn);
        }
        static LOGGED: AtomicU32 = AtomicU32::new(0);
        if LOGGED.swap(1, Ordering::Relaxed) == 0 {
            super::log(&format!(
                "modern build: restored local play pawn {pawn:#x} (was {current:#x})"
            ));
        }
    }
    let gs = UE5_HELIOS_GS.load(Ordering::Relaxed);
    if gs > 0x10000 {
        let (total_players, players_left) = UE5_BOTS_STATE
            .lock()
            .ok()
            .filter(|st| st.total_players > 0 && st.players_left > 0)
            .map(|st| (st.total_players, st.players_left))
            .unwrap_or_else(|| {
                let pl = helios_current_playlist();
                let desired = if helios_playlist_is_boxfight(&pl) {
                    2
                } else if helios_playlist_is_creative(&pl) {
                    1
                } else {
                    1 + resolve_current_helios_bot_plan().count as i32
                };
                (desired, desired)
            });
        ue5_ensure_helios_hud_synced(gs, total_players, players_left);
    }
}

fn ue5_log_bus_visibility(pc: usize, player_pawn: usize, bus: usize, bus_pos: [f64; 3]) {
    static LOGGED: AtomicU32 = AtomicU32::new(0);
    let n = LOGGED.fetch_add(1, Ordering::Relaxed);
    if n >= 3 {
        return;
    }
    let pawn_loc = ue5_actor_location(player_pawn).unwrap_or([0.0, 0.0, 0.0]);
    let bus_loc = ue5_actor_location(bus).unwrap_or(bus_pos);
    super::log(&format!(
        "modern build: bus visibility pc_pawn={player_pawn:#x} pawn=({:.0},{:.0},{:.0}) bus={bus:#x} bus_loc=({:.0},{:.0},{:.0})",
        pawn_loc[0], pawn_loc[1], pawn_loc[2], bus_loc[0], bus_loc[1], bus_loc[2]
    ));
    let _ = pc;
}

fn tick_helios_bus(pc: usize, player_pawn: usize, now: usize) {
    let stage = UE5_WARMUP_STAGE.load(Ordering::Relaxed);
    if stage == HELIOS_STAGE_BUS {
        if player_pawn > 0x10000 {
            ue5_ride_helios_bus(player_pawn);
        }
        if UE5_BUS_START_MS.load(Ordering::Relaxed) == 0 {
            UE5_BUS_START_MS.store(now, Ordering::Relaxed);
            let _ = ue5_spawn_helios_bus(pc, 0.0);
            super::log("modern build: Battle Bus flight started");
        }
        let elapsed = helios_bus_elapsed_ms(now);
        let progress = helios_bus_progress(elapsed);
        let pos = helios_bus_position(progress);
        let yaw = helios_bus_yaw();
        let mut bus = UE5_BUS_ACTOR.load(Ordering::Relaxed);
        if bus <= 0x10000 {
            bus = ue5_spawn_helios_bus(pc, progress);
        }
        if bus > 0x10000 {
            ue5_mark_simulated_proxy(bus);
            ue5_set_actor_hidden(bus, false);
            if ue5_bus_flight_ms(bus).is_none() {
                ue5_set_actor_pose(bus, pos, yaw);
            }
            ue5_bind_helios_bus_to_phase_logic(bus);
            if UE5_VIEW_TARGET_BUS.swap(bus, Ordering::Relaxed) != bus {
                ue5_set_view_target(pc, bus, 0.0);
                super::log("modern build: camera view target -> Battle Bus");
            }
            if player_pawn > 0x10000 {
                if UE5_BUS_RIDER.load(Ordering::Relaxed) != player_pawn {
                    ue5_ride_helios_bus(player_pawn);
                }
                let ride = ue5_actor_location(bus)
                    .map(|[x, y, z]| [x, y, z + HELIOS_BUS_RIDE_OFFSET])
                    .unwrap_or_else(|| helios_bus_ride_position(progress));
                let cur = ue5_actor_location(player_pawn);
                let drifted = cur.is_none_or(|c| {
                    (c[0] - ride[0]).abs() > 15.0 || (c[1] - ride[1]).abs() > 15.0 || (c[2] - ride[2]).abs() > 15.0
                });
                if drifted {
                    ue5_set_actor_location_only(player_pawn, ride);
                }
            }
        }
        if player_pawn > 0x10000 {
            ue5_restore_display_name(pc);
        }
        ue5_log_bus_visibility(pc, player_pawn, bus, pos);
        if helios_thank_pressed() {
            ue5_thank_bus_driver(pc);
        }
        let jump_edge = helios_jump_pressed();
        if jump_edge {
            super::log(&format!("modern build: Battle Bus jump input at {elapsed}ms"));
        }
        let jump_held = UE5_JUMP_HELD.load(Ordering::Relaxed) != 0;
        if helios_bus_can_jump(elapsed, jump_held) {
            begin_helios_bus_drop(pc, player_pawn, now, "jump");
        } else if progress >= helios_bus_last_drop() {
            begin_helios_bus_drop(pc, player_pawn, now, "route complete");
        }
        return;
    }
    if stage == HELIOS_STAGE_DROP {
        let started = UE5_DROP_START_MS.load(Ordering::Relaxed);
        if started == 0 {
            UE5_DROP_START_MS.store(now, Ordering::Relaxed);
            return;
        }
        let elapsed = now.saturating_sub(started);
        let mut touched_ground = false;
        if player_pawn > 0x10000 {
            ue5_keep_local_player_playing(pc, player_pawn);
            ue5_restore_display_name(pc);
            if let Some(at) = ue5_actor_location(player_pawn) {
                if at[2] < HELIOS_RESCUE_HEIGHT {
                    let bus_elapsed = started.saturating_sub(UE5_BUS_START_MS.load(Ordering::Relaxed));
                    let landing = helios_bus_landing(helios_bus_progress(bus_elapsed));
                    super::log(&format!("modern build: player fell below the island -> rescued to {landing:.0?}"));
                    ue5_set_actor_location_only(player_pawn, landing);
                } else {
                    let ground = helios_ground(at[0], at[1]).unwrap_or(HELIOS_UNKNOWN_GROUND);
                    let alt = at[2] - ground;
                    let mm = ue5_movement_mode(player_pawn);
                    if alt <= 260.0 && elapsed >= HELIOS_DROP_MIN_MS {
                        if mm == 6 {
                            // Transition out of MOVE_Custom (6 = skydiving) into MOVE_FALLING (3) high enough
                            // that PhysFalling hits real ground collision and fires ProcessLanded() -> ClearFallingState().
                            ue5_set_movement_mode(player_pawn, MOVE_FALLING);
                            let movement = ue5_character_movement(player_pawn);
                            if movement > 0x10000 {
                                unsafe { std::ptr::write_volatile((movement + 0xc8) as *mut f64, -550.0); }
                            }
                            static HANDOFF_LOGGED: AtomicU32 = AtomicU32::new(0);
                            log_once(
                                &HANDOFF_LOGGED,
                                &format!("modern build: Battle Bus landing handoff mm=6 -> MOVE_FALLING at alt={alt:.0}"),
                            );
                        } else if mm == MOVE_WALKING || mm == MOVE_SWIMMING {
                            touched_ground = true;
                            let movement = ue5_character_movement(player_pawn);
                            if movement > 0x10000 && mm == MOVE_WALKING {
                                unsafe { std::ptr::write_volatile((movement + 0xc8) as *mut f64, 0.0); }
                            }
                        } else if mm == MOVE_FALLING && alt <= -250.0 {
                            // Deep terrain-miss failsafe: lift cleanly above ground while staying in MOVE_FALLING.
                            ue5_set_actor_location_only(player_pawn, [at[0], at[1], ground + 220.0]);
                            let movement = ue5_character_movement(player_pawn);
                            if movement > 0x10000 {
                                unsafe { std::ptr::write_volatile((movement + 0xc8) as *mut f64, -550.0); }
                            }
                        }
                    } else if mm == 6 || mm == MOVE_FALLING {
                        let movement = ue5_character_movement(player_pawn);
                        if movement > 0x10000 {
                            let cur_vz = unsafe { std::ptr::read_volatile((movement + 0xc8) as *const f64) };
                            let dive_held = helios_game_focused()
                                && (unsafe { GetAsyncKeyState(0x57) as u16 & 0x8000 != 0 });
                            if let Some(target_vz) = helios_skydiving_target_vz(alt, cur_vz, dive_held) {
                                unsafe { std::ptr::write_volatile((movement + 0xc8) as *mut f64, target_vz); }
                            }
                        }
                    }
                }
            }
        }
        helios_fly_bus_during_drop(now);
        if touched_ground || helios_drop_finished(ue5_movement_mode(player_pawn), elapsed) {
            finish_helios_bus_drop(pc, now);
        }
    }
}

fn helios_board_from_starter(pc: usize, pawn: usize, now: usize, warmup_ms: usize) {
    super::log(&format!(
        "modern build: Starter Island warmup complete ({}s) -> boarding Battle Bus",
        warmup_ms / 1000
    ));
    let removed = destroy_all_helios_bots();
    reset_floor_loot();
    super::log(&format!("modern build: removed {removed} Starter Island bot actors before boarding"));
    UE5_BOTS_SPAWNED_FOR.store(0, Ordering::Relaxed);
    UE5_HUD_SYNC_AT_MS.store(super::now_ms().saturating_add(250), Ordering::Relaxed);
    UE5_WARMUP_STAGE.store(helios_stage_after_warmup(warmup_ms), Ordering::Relaxed);
    UE5_BUS_START_MS.store(0, Ordering::Relaxed);
    UE5_MATCH_BOTS_SPAWNED.store(0, Ordering::Relaxed);
    let boarded = if pawn > 0x10000 {
        pawn
    } else {
        ue5_saved_local_pawn()
    };
    if boarded > 0x10000 {
        UE5_LOCAL_PAWN.store(boarded, Ordering::Relaxed);
        ue5_set_player_vitals(boarded);
        ue5_ride_helios_bus(boarded);
        let ride = helios_bus_ride_position(0.0);
        super::log(&format!(
            "modern build: boarded Battle Bus pawn={boarded:#x} at ({:.0},{:.0},{:.0})",
            ride[0], ride[1], ride[2]
        ));
    }
    tick_helios_bus(pc, boarded, now);
    start_helios_online();
    tick_helios_online(pc, boarded);
}

/// Spawns and possesses the local player's pawn once `bPlaylistDataIsLoaded` flips to true on `Helios_Terrain`.
/// Starts on Chapter 5's Starter Island for the local 28.01 warmup policy, then deploys
/// onto the main Helios island for the 100-player match + 5 Society Bosses + Storm.
fn maybe_spawn_helios_pawn() {
    let attempts = UE5_PAWN_SPAWNED.load(Ordering::Relaxed);
    let gm = UE5_HELIOS_GM.load(Ordering::Relaxed);
    let gs = UE5_HELIOS_GS.load(Ordering::Relaxed);
    let pc = UE5_PLAYER_CONTROLLER.load(Ordering::Relaxed);
    if gm == 0 || gs == 0 || pc == 0 {
        return;
    }
    let tid = UE5_GAME_THREAD.load(Ordering::Relaxed);
    if tid == 0 || unsafe { GetCurrentThreadId() } != tid {
        return;
    }
    let loaded = super::read_bytes(gs + 0x1228, 1).first().copied().unwrap_or(0);
    if loaded == 0 {
        return;
    }
    let now = super::now_ms();
    let since = UE5_PLAYLIST_LOADED_AT_MS.load(Ordering::Relaxed);
    if since == 0 {
        let _ = UE5_PLAYLIST_LOADED_AT_MS.compare_exchange(0, now, Ordering::Relaxed, Ordering::Relaxed);
        return;
    }
    let stage_now = UE5_WARMUP_STAGE.load(Ordering::Relaxed);
    let wait_ms = if attempts == 0 {
        1_000
    } else if helios_prematch_stage(stage_now) {
        200
    } else {
        3_000
    };
    if now.saturating_sub(since) < wait_ms {
        return;
    }
    let warmup_ms = helios_warmup_duration_ms();
    let mut stage = UE5_WARMUP_STAGE.load(Ordering::Relaxed);
    let mut stage_just_initialized = false;
    if stage == 0 {
        stage = helios_initial_stage(warmup_ms);
        UE5_WARMUP_STAGE.store(stage, Ordering::Relaxed);
        if stage == HELIOS_STAGE_STARTER {
            UE5_WARMUP_START_MS.store(now, Ordering::Relaxed);
            pick_helios_bus_route();
        }
        stage_just_initialized = true;
    }
    if stage == HELIOS_STAGE_MATCH && helios_player_eliminated() {
        ue5_sync_match_clock(gs, pc, now, warmup_ms);
        let fallen = UE5_LOCAL_PAWN.load(Ordering::Relaxed);
        if ue5_is_object_alive(fallen) {
            tick_helios_bots(gs, pc, fallen, now as u64);
            tick_helios_online(pc, fallen);
        }
        return;
    }
    let mut pawn_before = super::read_u64(pc + 0x2d0) as usize;
    if helios_creative_active() {
        helios_creative_guard_tag_recursion();
        if pawn_before > 0x10000 {
            helios_creative_keep_playing(gm, gs, pc, pawn_before);
        } else if UE5_CREATIVE_HAS_SPAWNED.load(Ordering::Relaxed) != 0 {
            // Post-spawn death in Creative/1v1: reset elimination & respawn cleanly instead of kicking to lobby.
            UE5_PLAYER_ELIMINATED.store(0, Ordering::Relaxed);
            UE5_INV_SEEDED_FOR_PC.store(0, Ordering::Relaxed);
            UE5_PAWN_SPAWNED.store(0, Ordering::Relaxed);
            helios_creative_try_spawn(gm, gs, pc, 0, now);
        } else if helios_creative_out_of_attempts(attempts) {
            super::log("modern build: Creative spawn attempts exhausted -> returning to the lobby");
            UE5_WARMUP_STAGE.store(HELIOS_STAGE_MATCH, Ordering::Relaxed);
            ue5_server_return_to_main_menu_wrapper(pc);
        } else {
            helios_creative_try_spawn(gm, gs, pc, attempts, now);
        }
        return;
    }
    if pawn_before == 0 {
        let saved = ue5_saved_local_pawn();
        if saved != 0 {
            ue5_keep_local_player_playing(pc, saved);
            pawn_before = super::read_u64(pc + 0x2d0) as usize;
            if pawn_before == 0 {
                pawn_before = saved;
            }
        }
    }
    if pawn_before != 0 {
        UE5_LOCAL_PAWN.store(pawn_before, Ordering::Relaxed);
        if !helios_prematch_stage(stage) {
            UE5_MATCH_PAWN_SEEN.store(1, Ordering::Relaxed);
        }
        if stage_just_initialized && stage == HELIOS_STAGE_STARTER {
            ue5_set_actor_pose(pawn_before, helios_starter_spawn(), 0.0);
        }
        apply_helios_player_setup(gm, gs, pc, pawn_before);
        ue5_restore_display_name(pc);
        static LIVE_TICK_LOGGED: AtomicU32 = AtomicU32::new(0);
        if LIVE_TICK_LOGGED.swap(1, Ordering::Relaxed) == 0 {
            super::log("modern build: live pawn tick after restore");
        }
        ue5_sync_match_clock(gs, pc, now, warmup_ms);
        let stage = UE5_WARMUP_STAGE.load(Ordering::Relaxed);
        if stage == HELIOS_STAGE_STARTER && warmup_ms > 0 {
            apply_helios_vps_route(gs, now, warmup_ms);
            let started = UE5_WARMUP_START_MS.load(Ordering::Relaxed);
            if started == 0 {
                UE5_WARMUP_START_MS.store(now, Ordering::Relaxed);
            } else if now.saturating_sub(started) >= warmup_ms {
                helios_board_from_starter(pc, pawn_before, now, warmup_ms);
                return;
            }
        }
        if stage == HELIOS_STAGE_STARTER {
            ue5_keep_local_player_playing(pc, pawn_before);
        }
        if stage == HELIOS_STAGE_BUS || stage == HELIOS_STAGE_DROP {
            tick_helios_bus(pc, pawn_before, now);
            start_helios_online();
            tick_helios_online(pc, pawn_before);
            return;
        }
        let sync_at = UE5_HUD_SYNC_AT_MS.load(Ordering::Relaxed);
        let can_spawn_bots = stage == HELIOS_STAGE_STARTER
            || (stage == HELIOS_STAGE_MATCH && UE5_MATCH_BOTS_SPAWNED.load(Ordering::Relaxed) == 0);
        if can_spawn_bots
            && sync_at != 0
            && now >= sync_at
            && UE5_HUD_SYNC_AT_MS.swap(0, Ordering::Relaxed) != 0
            && gs > 0x10000
        {
            super::log("modern build: live pawn tick spawning warmup or match bots");
            ue5_spawn_helios_bots(gs, pc, pawn_before);
            super::log("modern build: live pawn tick bot spawn returned");
        }
        if stage == HELIOS_STAGE_STARTER || stage == HELIOS_STAGE_MATCH {
            tick_helios_zipline(pawn_before);
            tick_helios_bots(gs, pc, pawn_before, now as u64);
        }
        if stage == HELIOS_STAGE_MATCH {
            ue5_ensure_pawn_streaming_source(pc, pawn_before);
            poll_admin_troll_events(pc, pawn_before);
            ue5_spawn_nearby_bosses(pc, pawn_before, now);
            tick_floor_loot(gs, pawn_before, now);
        }
        start_helios_online();
        tick_helios_online(pc, pawn_before);
        return;
    }
    if stage == HELIOS_STAGE_STARTER && warmup_ms > 0 && !stage_just_initialized {
        let started = UE5_WARMUP_START_MS.load(Ordering::Relaxed);
        if started != 0 && now.saturating_sub(started) >= warmup_ms {
            helios_board_from_starter(pc, ue5_saved_local_pawn(), now, warmup_ms);
            return;
        }
    }
    let saved_pawn = ue5_saved_local_pawn();
    if stage == HELIOS_STAGE_BUS || stage == HELIOS_STAGE_DROP {
        tick_helios_bus(pc, saved_pawn, now);
    }
    if helios_match_pawn_locked(stage) {
        if saved_pawn > 0x10000 && (ue5_is_fort_pawn(saved_pawn) || ue5_canonical_ptr(saved_pawn)) {
            ue5_keep_local_player_playing(pc, saved_pawn);
        }
        static KEPT: AtomicU32 = AtomicU32::new(0);
        if KEPT.swap(1, Ordering::Relaxed) == 0 {
            super::log(&format!(
                "modern build: kept match pawn {saved_pawn:#x}; RestartPlayerAtTransform stays off after a live pawn exists"
            ));
        }
        return;
    }
    if !helios_prematch_stage(stage) && ue5_is_fort_pawn(saved_pawn) {
        ue5_keep_local_player_playing(pc, saved_pawn);
        UE5_MATCH_PAWN_SEEN.store(1, Ordering::Relaxed);
        static KEPT_FORT: AtomicU32 = AtomicU32::new(0);
        if KEPT_FORT.swap(1, Ordering::Relaxed) == 0 {
            super::log(&format!(
                "modern build: kept pawn {saved_pawn:#x} instead of RestartPlayer (that call was the self-elimination)"
            ));
        }
        return;
    }
    if !helios_restart_at_transform_allowed(stage, warmup_ms) {
        static SKIPPED_RESTART: AtomicU32 = AtomicU32::new(0);
        if SKIPPED_RESTART.swap(1, Ordering::Relaxed) == 0 {
            super::log("modern build: RestartPlayerAtTransform skipped; first spawn is Starter Island only and a live pawn is never restarted");
        }
        return;
    }
    if attempts >= 12 {
        return;
    }
    if UE5_PAWN_SPAWNED.compare_exchange(attempts, attempts + 1, Ordering::Relaxed, Ordering::Relaxed).is_err() {
        return;
    }
    UE5_PLAYLIST_LOADED_AT_MS.store(now, Ordering::Relaxed);
    ue5_ensure_player_hero_type(pc);
    let vt = super::read_u64(gm) as usize;
    let mut pawn_after = 0usize;
    if pawn_after == 0 && vt != 0 {
        let restart_xform_fn = super::read_u64(vt + 0x888) as usize;
        if restart_xform_fn != 0 {
            #[repr(C, align(16))]
            struct FTransform5 {
                rot: [f64; 4],
                trans: [f64; 4],
                scale: [f64; 4],
            }
            let (sx, sy, sz) = if stage == HELIOS_STAGE_STARTER {
                let [x, y, z] = helios_starter_spawn();
                (x, y, z)
            } else {
                let default_z = match attempts {
                    0 => 1900.0,
                    1 => 1950.0,
                    2 => 2000.0,
                    _ => 2050.0,
                };
                std::env::var("RETRORA_2801_SPAWN")
                    .ok()
                    .and_then(|s| {
                        let parts: Vec<f64> = s.split(',').filter_map(|p| p.trim().parse().ok()).collect();
                        (parts.len() == 3).then(|| (parts[0], parts[1], parts[2]))
                    })
                    .unwrap_or((HELIOS_MAIN_ISLAND_SPAWN.0, HELIOS_MAIN_ISLAND_SPAWN.1, default_z))
            };
            let xform = FTransform5 {
                rot: [0.0, 0.0, 0.0, 1.0],
                trans: [sx, sy, sz, 0.0],
                scale: [1.0, 1.0, 1.0, 0.0],
            };
            super::log(&format!(
                "modern build: {} RestartPlayerAtTransform(gm={gm:#x}, pc={pc:#x}, pos=({sx},{sy},{sz})) fn={restart_xform_fn:#x}",
                if stage == HELIOS_STAGE_STARTER {
                    "Starter Island warmup"
                } else {
                    "Main Island drop"
                }
            ));
            let f: extern "C" fn(usize, usize, *const FTransform5) = unsafe { std::mem::transmute(restart_xform_fn) };
            f(gm, pc, &xform);
            pawn_after = super::read_u64(pc + 0x2d0) as usize;
            super::log(&format!("modern build: RestartPlayerAtTransform done; pawn={pawn_after:#x}"));
        }
    }
    if pawn_after != 0 {
        if ue5_is_fort_pawn(pawn_after) {
            UE5_LOCAL_PAWN.store(pawn_after, Ordering::Relaxed);
            if !helios_prematch_stage(UE5_WARMUP_STAGE.load(Ordering::Relaxed)) {
                UE5_MATCH_PAWN_SEEN.store(1, Ordering::Relaxed);
            }
            apply_helios_player_setup(gm, gs, pc, pawn_after);
        } else {
            super::log(&format!(
                "modern build: skipping post-spawn setup on non-AFortPawn pawn={pawn_after:#x}"
            ));
        }
    }
}

fn static_load_ue5_object(path: &str) -> usize {
    let f_addr = UE5_STATIC_LOAD_OBJ.load(Ordering::Relaxed);
    if f_addr == 0 {
        return 0;
    }
    let wide_path = super::wide(path);
    let load_fn: extern "C" fn(usize, usize, *const u16, *const u16, u32, usize, u8, usize) -> usize =
        unsafe { std::mem::transmute(f_addr) };
    let obj = load_fn(0, 0, wide_path.as_ptr(), std::ptr::null(), 0, 0, 1, 0);
    if ue5_canonical_ptr(obj) { obj } else { 0 }
}

#[repr(C)]
#[derive(Clone, Copy, PartialEq, Eq)]
struct Ue5Guid([u32; 4]);

fn ue5_load_soft_asset(soft_ptr: usize) -> usize {
    let f_addr = UE5_LOAD_ASSET_BLOCKING.load(Ordering::Relaxed);
    if f_addr == 0 || soft_ptr <= 0x10000 {
        return 0;
    }
    let f: extern "C" fn(usize) -> usize = unsafe { std::mem::transmute(f_addr) };
    f(soft_ptr)
}

fn ue5_tarray_storage_ok(tarray_addr: usize) -> bool {
    if !ue5_canonical_ptr(tarray_addr) {
        return false;
    }
    unsafe {
        let buf = std::ptr::read_volatile(tarray_addr as *const usize);
        let num = std::ptr::read_volatile((tarray_addr + 8) as *const i32);
        let max = std::ptr::read_volatile((tarray_addr + 12) as *const i32);
        if num < 0 || max < 0 || num > 1024 || max > 2048 || num > max {
            return false;
        }
        if buf == 0 {
            return num == 0;
        }
        ue5_canonical_ptr(buf)
    }
}

fn ue5_tarray_clear_keep_storage(tarray_addr: usize) -> bool {
    if !ue5_tarray_storage_ok(tarray_addr) {
        return false;
    }
    unsafe {
        std::ptr::write_volatile((tarray_addr + 8) as *mut i32, 0);
    }
    true
}

fn ue5_tarray_push_ptr(tarray_addr: usize, value: usize) -> bool {
    let resize_addr = UE5_TARRAY_RESIZE.load(Ordering::Relaxed);
    if resize_addr == 0 || !ue5_canonical_ptr(tarray_addr) || !ue5_canonical_ptr(value) {
        return false;
    }
    if !ue5_tarray_storage_ok(tarray_addr) {
        return false;
    }
    unsafe {
        let data_ptr = tarray_addr as *mut usize;
        let num_ptr = (tarray_addr + 8) as *mut i32;
        let max_ptr = (tarray_addr + 12) as *mut i32;
        let num = std::ptr::read_volatile(num_ptr);
        let max = std::ptr::read_volatile(max_ptr);
        if num >= max {
            let new_max = (max.max(8)) * 2;
            let resize: extern "C" fn(*mut usize, i32, i32, usize, u32) = std::mem::transmute(resize_addr);
            resize(data_ptr, max, new_max, 8, 8);
            std::ptr::write_volatile(max_ptr, new_max);
        }
        let buf = std::ptr::read_volatile(data_ptr);
        if !ue5_canonical_ptr(buf) {
            return false;
        }
        std::ptr::write_volatile((buf + (num as usize) * 8) as *mut usize, value);
        std::ptr::write_volatile(num_ptr, num + 1);
        true
    }
}

fn ue5_tarray_push_item_entry(tarray_addr: usize, entry_src: usize) -> bool {
    const ENTRY_SIZE: usize = 0x1a8;
    let resize_addr = UE5_TARRAY_RESIZE.load(Ordering::Relaxed);
    if resize_addr == 0 || !ue5_canonical_ptr(tarray_addr) || !ue5_canonical_ptr(entry_src) {
        return false;
    }
    if !ue5_tarray_storage_ok(tarray_addr) {
        return false;
    }
    unsafe {
        let data_ptr = tarray_addr as *mut usize;
        let num_ptr = (tarray_addr + 8) as *mut i32;
        let max_ptr = (tarray_addr + 12) as *mut i32;
        let num = std::ptr::read_volatile(num_ptr);
        let max = std::ptr::read_volatile(max_ptr);
        if num >= max {
            let new_max = (max.max(8)) * 2;
            let resize: extern "C" fn(*mut usize, i32, i32, usize, u32) = std::mem::transmute(resize_addr);
            resize(data_ptr, max, new_max, ENTRY_SIZE, 16);
            std::ptr::write_volatile(max_ptr, new_max);
        }
        let buf = std::ptr::read_volatile(data_ptr);
        if !ue5_canonical_ptr(buf) {
            return false;
        }
        let dst = (buf + (num as usize) * ENTRY_SIZE) as *mut u8;
        std::ptr::copy_nonoverlapping(entry_src as *const u8, dst, ENTRY_SIZE);
        std::ptr::write_volatile(num_ptr, num + 1);
        true
    }
}

fn ue5_tarray_push_guid(tarray_addr: usize, guid: Ue5Guid) -> bool {
    const GUID_SIZE: usize = 16;
    let resize_addr = UE5_TARRAY_RESIZE.load(Ordering::Relaxed);
    if resize_addr == 0 || !ue5_canonical_ptr(tarray_addr) {
        return false;
    }
    if !ue5_tarray_storage_ok(tarray_addr) {
        return false;
    }
    unsafe {
        let data_ptr = tarray_addr as *mut usize;
        let num_ptr = (tarray_addr + 8) as *mut i32;
        let max_ptr = (tarray_addr + 12) as *mut i32;
        let num = std::ptr::read_volatile(num_ptr);
        let max = std::ptr::read_volatile(max_ptr);
        if num > 64 {
            return false;
        }
        if num >= max {
            let new_max = (max.max(2)) * 2;
            let resize: extern "C" fn(*mut usize, i32, i32, usize, u32) = std::mem::transmute(resize_addr);
            resize(data_ptr, max, new_max, GUID_SIZE, 4);
            std::ptr::write_volatile(max_ptr, new_max);
        }
        let buf = std::ptr::read_volatile(data_ptr);
        if !ue5_canonical_ptr(buf) {
            return false;
        }
        std::ptr::write_volatile((buf + (num as usize) * GUID_SIZE) as *mut Ue5Guid, guid);
        std::ptr::write_volatile(num_ptr, num + 1);
        true
    }
}

fn ue5_ensure_quickbar_slots(qb_actor: usize, qb_offset: usize, min_slots: usize) -> usize {
    const SLOT_SIZE: usize = 0x28;
    const SLOT_DATA_SIZE: usize = 0x80;
    let resize_addr = UE5_TARRAY_RESIZE.load(Ordering::Relaxed);
    if resize_addr == 0 || qb_actor <= 0x10000 || min_slots == 0 || min_slots > 32 {
        return 0;
    }
    let slots_arr = qb_actor + qb_offset + 0x10; // FQuickBar::Slots (+0x10)
    let data_arr = qb_actor + qb_offset + 0x20;  // FQuickBar::DataDefinition.QuickbarSlots (+0x20, sizeof=0x80)
    unsafe {
        let resize: extern "C" fn(*mut usize, i32, i32, usize, u32) = std::mem::transmute(resize_addr);
        // Ensure DataDefinition.QuickbarSlots (+0x20) has at least min_slots zeroed entries so DoesSlotAcceptItemType never dereferences null.
        let d_ptr = data_arr as *mut usize;
        let d_num_ptr = (data_arr + 8) as *mut i32;
        let d_max_ptr = (data_arr + 12) as *mut i32;
        let d_num = std::ptr::read_volatile(d_num_ptr);
        let d_max = std::ptr::read_volatile(d_max_ptr);
        if d_num >= 0 && d_max >= 0 && d_num <= 64 && (d_num as usize) < min_slots {
            if (d_max as usize) < min_slots {
                resize(d_ptr, d_max, min_slots as i32, SLOT_DATA_SIZE, 8);
                std::ptr::write_volatile(d_max_ptr, min_slots as i32);
            }
            let d_buf = std::ptr::read_volatile(d_ptr);
            if d_buf > 0x10000 {
                for i in (d_num as usize)..min_slots {
                    std::ptr::write_bytes((d_buf + i * SLOT_DATA_SIZE) as *mut u8, 0, SLOT_DATA_SIZE);
                }
                std::ptr::write_volatile(d_num_ptr, min_slots as i32);
            }
        }
        let data_ptr = slots_arr as *mut usize;
        let num_ptr = (slots_arr + 8) as *mut i32;
        let max_ptr = (slots_arr + 12) as *mut i32;
        let num = std::ptr::read_volatile(num_ptr);
        let max = std::ptr::read_volatile(max_ptr);
        if num < 0 || max < 0 || num > 64 {
            return 0;
        }
        if (num as usize) >= min_slots {
            return num as usize;
        }
        if (max as usize) < min_slots {
            let new_max = min_slots as i32;
            resize(data_ptr, max, new_max, SLOT_SIZE, 8);
            std::ptr::write_volatile(max_ptr, new_max);
        }
        let buf = std::ptr::read_volatile(data_ptr);
        if buf <= 0x10000 {
            return 0;
        }
        for i in (num as usize)..min_slots {
            let slot_addr = buf + i * SLOT_SIZE;
            std::ptr::write_bytes(slot_addr as *mut u8, 0, SLOT_SIZE);
            std::ptr::write_volatile((slot_addr + 0x10) as *mut u8, 0x01); // bEnabled = true
            std::ptr::write_volatile((slot_addr + 0x14) as *mut i32, -1); // UsedBySlotIndex = INDEX_NONE
        }
        std::ptr::write_volatile(num_ptr, min_slots as i32);
        min_slots
    }
}

fn ue5_set_quickbar_slot(qb_actor: usize, qb_offset: usize, slot_index: usize, guid: Ue5Guid) -> bool {
    const SLOT_SIZE: usize = 0x28;
    if qb_actor <= 0x10000 {
        return false;
    }
    let slots_arr = qb_actor + qb_offset + 0x10; // FQuickBar::Slots (+0x10)
    let slots_ptr = super::read_u64(slots_arr) as usize;
    let slots_num = (super::read_u64(slots_arr + 8) & 0xffff_ffff) as usize;
    if slots_ptr <= 0x10000 || slot_index >= slots_num {
        return false;
    }
    let slot_addr = slots_ptr + slot_index * SLOT_SIZE;
    // Clear existing items in the slot so re-runs never duplicate GUIDs, then push guid and mark enabled+dirty+occupied.
    unsafe {
        std::ptr::write_volatile((slot_addr + 8) as *mut i32, 0);
    }
    if !ue5_tarray_push_guid(slot_addr, guid) {
        return false;
    }
    unsafe {
        // bEnabled (0x01) | bIsDirty (0x02). Never set bIsOccupied (0x08): that hides the slot as the 2nd half of a 2-slot item!
        let flags_ptr = (slot_addr + 0x10) as *mut u8;
        std::ptr::write_volatile(flags_ptr, 0x03);
        std::ptr::write_volatile((slot_addr + 0x14) as *mut i32, -1);
    }
    true
}

fn ue5_give_world_item(pc: usize, inv: usize, def: usize, count: i32, loaded_ammo: i32, guid: Ue5Guid, rep_id: i32) -> usize {
    let create_addr = UE5_CREATE_TEMP_ITEM.load(Ordering::Relaxed);
    if create_addr == 0 || inv <= 0x10000 || def <= 0x10000 {
        return 0;
    }
    let create: extern "C" fn(usize, i32, i32) -> usize = unsafe { std::mem::transmute(create_addr) };
    let item = create(def, count, 1);
    if item <= 0x10000 {
        return 0;
    }
    let set_owner = UE5_SET_OWNING_PC.load(Ordering::Relaxed);
    if set_owner != 0 && pc > 0x10000 {
        let f: extern "C" fn(usize, usize) = unsafe { std::mem::transmute(set_owner) };
        f(item, pc);
    }
    let entry_addr = item + 0xe0; // UFortWorldItem::ItemEntry (+0xe0, size 0x1a8)
    unsafe {
        // FFastArraySerializerItem header: ReplicationID (+0), ReplicationKey (+4), MostRecentArrayReplicationKey (+8)
        std::ptr::write_volatile((entry_addr + 0x00) as *mut i32, rep_id);
        std::ptr::write_volatile((entry_addr + 0x04) as *mut i32, 0);
        std::ptr::write_volatile((entry_addr + 0x08) as *mut i32, -1);
        std::ptr::write_volatile((entry_addr + 0x0c) as *mut i32, count);
        std::ptr::write_volatile((entry_addr + 0x10) as *mut i32, 0);
        std::ptr::write_volatile((entry_addr + 0x18) as *mut usize, def);
        std::ptr::write_volatile((entry_addr + 0x28) as *mut i32, 1);
        std::ptr::write_volatile((entry_addr + 0x2c) as *mut i32, loaded_ammo);
        std::ptr::write_volatile((entry_addr + 0x68) as *mut Ue5Guid, guid);
        std::ptr::write_volatile((entry_addr + 0x78) as *mut Ue5Guid, guid);
    }
    // AFortInventory::Inventory (+0x2d8): ReplicatedEntries (+0x108), ItemInstances (+0x168), RecentlyAdded (+0x2a0)
    let _ = ue5_tarray_push_ptr(inv + 0x2d8 + 0x168, item);
    let _ = ue5_tarray_push_item_entry(inv + 0x2d8 + 0x108, entry_addr);
    let _ = ue5_tarray_push_ptr(inv + 0x2a0, item);
    item
}

fn ue5_struct_chain_matches(chain_ptr: usize, obj_depth: i32, target_chain_addr: usize, target_depth: i32) -> bool {
    if chain_ptr <= 0x10000 || target_chain_addr <= 0x10000 || target_depth < 0 || obj_depth < target_depth {
        return false;
    }
    let entry = super::read_u64(chain_ptr + (target_depth as usize) * 8) as usize;
    entry == target_chain_addr
}

fn ue5_is_fort_pawn(pawn: usize) -> bool {
    static FORT_PAWN_CLASS: AtomicUsize = AtomicUsize::new(0);
    if pawn <= 0x10000 {
        return false;
    }
    let mut base_cls = FORT_PAWN_CLASS.load(Ordering::Relaxed);
    if base_cls <= 0x10000 {
        base_cls = static_load_ue5_object("/Script/FortniteGame.FortPawn");
        if base_cls > 0x10000 {
            FORT_PAWN_CLASS.store(base_cls, Ordering::Relaxed);
        } else {
            return true;
        }
    }
    let obj_cls = super::read_u64(pawn + 0x10) as usize;
    if obj_cls <= 0x10000 {
        return false;
    }
    let base_depth = (super::read_u64(base_cls + 0x38) & 0xffff_ffff) as i32;
    let obj_depth = (super::read_u64(obj_cls + 0x38) & 0xffff_ffff) as i32;
    let chain_ptr = super::read_u64(obj_cls + 0x30) as usize;
    ue5_struct_chain_matches(chain_ptr, obj_depth, base_cls + 0x30, base_depth)
}

fn ue5_ensure_player_hero_type(pc: usize) {
    if pc <= 0x10000 {
        return;
    }
    let ps = super::read_u64(pc + 0x298) as usize;
    if ps <= 0x10000 {
        return;
    }
    unsafe {
        let flags_ptr = (ps + 0x29a) as *mut u8;
        let flags = std::ptr::read_volatile(flags_ptr);
        if (flags & 0x04) != 0 {
            std::ptr::write_volatile(flags_ptr, flags & !0x04);
        }
    }
    let existing = super::read_u64(ps + 0x408) as usize;
    if existing > 0x10000 {
        return;
    }
    let cosmetic_char = super::read_u64(pc + 0x1370) as usize;
    let mut hero = if cosmetic_char > 0x10000 {
        super::read_u64(cosmetic_char + 0x848) as usize
    } else {
        0
    };
    if hero <= 0x10000 {
        for candidate in [
            "/Game/Athena/Heroes/HID_001_Athena_Commando_F.HID_001_Athena_Commando_F",
            "/Game/Athena/Heroes/HID_002_Athena_Commando_F.HID_002_Athena_Commando_F",
        ] {
            let loaded = static_load_ue5_object(candidate);
            if loaded > 0x10000 {
                hero = loaded;
                break;
            }
        }
    }
    if hero > 0x10000 {
        unsafe {
            std::ptr::write_volatile((ps + 0x408) as *mut usize, hero);
        }
    }
}

fn ue5_equip_weapon(pawn: usize, weapon_def: usize, guid: Ue5Guid) -> usize {
    let equip_addr = UE5_EQUIP_WEAPON_DEF.load(Ordering::Relaxed);
    if equip_addr == 0 || pawn <= 0x10000 || weapon_def <= 0x10000 || !ue5_is_fort_pawn(pawn) {
        return 0;
    }
    unsafe {
        // AFortPawn::EquipWeaponDefinition checks Role == ROLE_Authority (3) at pawn + 0x14c.
        std::ptr::write_volatile((pawn + 0x14c) as *mut u8, 3);
    }
    let zero = Ue5Guid([0, 0, 0, 0]);
    let equip: extern "C" fn(usize, usize, *const Ue5Guid, *const Ue5Guid, u8) -> usize =
        unsafe { std::mem::transmute(equip_addr) };
    equip(pawn, weapon_def, &guid, &zero, 0)
}

extern "C" fn ue5_server_execute_inventory_item_wrapper(pc: usize, item_guid: Ue5Guid) {
    if helios_should_block_building() && helios_is_building_tool_guid(item_guid.0[0]) {
        return;
    }
    if pc > 0x10000 && UE5_BROWSE_FIRED.load(Ordering::Relaxed) != 0 {
        let pawn = super::read_u64(pc + 0x2d0) as usize;
        let inv = super::read_u64(pc + 0x1cc0) as usize;
        if pawn > 0x10000 && inv > 0x10000 {
            let entries_ptr = super::read_u64(inv + 0x2d8 + 0x108) as usize;
            let entries_num = (super::read_u64(inv + 0x2d8 + 0x110) & 0xffff_ffff) as usize;
            if entries_ptr > 0x10000 && entries_num <= 256 {
                for i in 0..entries_num {
                    let e = entries_ptr + i * 0x1a8;
                    let g = unsafe { std::ptr::read_volatile((e + 0x68) as *const Ue5Guid) };
                    if g == item_guid {
                        let def = super::read_u64(e + 0x18) as usize;
                        if def > 0x10000 {
                            let w = ue5_equip_weapon(pawn, def, g);
                            if g.0[0] == PICKAXE_GUID_WORD && w > 0x10000 {
                                UE5_LOCAL_WEAPON.store(w, Ordering::Relaxed);
                            }
                            super::log(&format!(
                                "modern build: ServerExecuteInventoryItem(guid={:08x}, def={def:#x}) -> weapon={w:#x}",
                                g.0[0]
                            ));
                        }
                        return;
                    }
                }
            }
        }
    }
    let real = REAL_UE5_SERVER_EXEC_INV.load(Ordering::Relaxed);
    if real != 0 {
        let f: extern "C" fn(usize, Ue5Guid) = unsafe { std::mem::transmute(real) };
        f(pc, item_guid);
    }
}

/// Resolves an `FWeakObjectPtr { ObjectIndex, ObjectSerialNumber }` for a live UObject so
/// `GAB_Emote_Generic_C`'s `GetCurrentSourceObject()` returns the requested `UAthenaDanceItemDefinition`.
fn ue5_make_weak_object_ptr(obj: usize) -> Option<(i32, i32)> {
    let objects_addr = UE5_GUOBJECT_ARRAY_OBJECTS.load(Ordering::Relaxed);
    if obj <= 0x10000 || objects_addr <= 0x10000 {
        return None;
    }
    let idx = unsafe { std::ptr::read_volatile((obj + 0x0c) as *const i32) };
    if idx < 0 {
        return None;
    }
    let chunks = super::read_u64(objects_addr) as usize;
    if chunks <= 0x10000 {
        return None;
    }
    let chunk = super::read_u64(chunks + ((idx as usize) >> 16) * 8) as usize;
    if chunk <= 0x10000 {
        return None;
    }
    let item = chunk + ((idx as usize) & 0xffff) * 24;
    let stored_obj = super::read_u64(item) as usize;
    if stored_obj != obj {
        return None;
    }
    let mut serial = unsafe { std::ptr::read_volatile((item + 0x10) as *const i32) };
    if serial == 0 {
        serial = 1;
        unsafe { std::ptr::write_volatile((item + 0x10) as *mut i32, serial); }
    }
    Some((idx, serial))
}

/// Marks a live UE5 `UObject` with `EInternalObjectFlags::RootSet` (`0x4000_0000`) and
/// `RF_Standalone | RF_MarkAsRootSet` (`0x82`) so UE5's loading-screen GC cannot free
/// preloaded bot skins, `UCustomCharacterPart`s, weapons, or emotes before bots spawn.
fn ue5_add_to_root(obj: usize) -> bool {
    let objects_addr = UE5_GUOBJECT_ARRAY_OBJECTS.load(Ordering::Relaxed);
    if obj <= 0x10000 || objects_addr <= 0x10000 {
        return false;
    }
    let idx = unsafe { std::ptr::read_volatile((obj + 0x0c) as *const i32) };
    if idx < 0 {
        return false;
    }
    let chunks = super::read_u64(objects_addr) as usize;
    if chunks <= 0x10000 {
        return false;
    }
    let chunk = super::read_u64(chunks + ((idx as usize) >> 16) * 8) as usize;
    if chunk <= 0x10000 {
        return false;
    }
    let item = chunk + ((idx as usize) & 0xffff) * 24;
    let stored_obj = super::read_u64(item) as usize;
    if stored_obj != obj {
        return false;
    }
    unsafe {
        let iflags = (item + 0x08) as *mut u32;
        std::ptr::write_volatile(iflags, std::ptr::read_volatile(iflags) | 0x4000_0000);
        let oflags = (obj + 0x08) as *mut u32;
        std::ptr::write_volatile(oflags, std::ptr::read_volatile(oflags) | 0x82);
    }
    true
}

/// Returns true iff `obj` still matches its `GUObjectArray` slot and is not marked Garbage/Unreachable.
fn ue5_is_object_alive(obj: usize) -> bool {
    ue5_object_flags(obj).is_some_and(|flags| flags & (UE5_FLAG_GARBAGE | UE5_FLAGS_UNREACHABLE) == 0)
}

const UE5_FLAG_GARBAGE: u32 = 0x0020_0000;
const UE5_FLAGS_UNREACHABLE: u32 = 0x3000_0000;

fn ue5_object_flags(obj: usize) -> Option<u32> {
    let objects_addr = UE5_GUOBJECT_ARRAY_OBJECTS.load(Ordering::Relaxed);
    if obj <= 0x10000 || objects_addr <= 0x10000 {
        return None;
    }
    let read_u32 = |address: usize| {
        super::read_bytes(address, 4).try_into().ok().map(u32::from_le_bytes)
    };
    let idx = read_u32(obj + 0x0c).filter(|idx| *idx <= i32::MAX as u32)? as usize;
    let chunks = super::read_u64(objects_addr);
    if chunks <= 0x10000 {
        return None;
    }
    let chunk = super::read_u64(chunks + (idx >> 16) * 8);
    if chunk <= 0x10000 {
        return None;
    }
    let item = chunk + (idx & 0xffff) * 24;
    if super::read_u64(item) != obj {
        return None;
    }
    read_u32(item + 0x08)
}

fn ue5_saved_local_pawn() -> usize {
    let saved = UE5_LOCAL_PAWN.load(Ordering::Relaxed);
    if ue5_is_object_alive(saved) { saved } else { 0 }
}

fn helios_match_objects_alive() -> bool {
    let pc = UE5_PLAYER_CONTROLLER.load(Ordering::Relaxed);
    if pc == 0 {
        return true;
    }
    let destroyed = ue5_object_flags(pc).is_none_or(|flags| flags & UE5_FLAG_GARBAGE != 0);
    if destroyed {
        UE5_PLAYER_CONTROLLER.store(0, Ordering::Relaxed);
        UE5_HELIOS_GM.store(0, Ordering::Relaxed);
        UE5_HELIOS_GS.store(0, Ordering::Relaxed);
        UE5_LOCAL_PAWN.store(0, Ordering::Relaxed);
    UE5_STREAMING_SOURCE_PAWN.store(0, Ordering::Relaxed);
        UE5_BUS_ACTOR.store(0, Ordering::Relaxed);
        reset_match_clock();
        super::log(&format!("modern build: player controller {pc:#x} was destroyed; match tick stopped"));
        return false;
    }
    let gm = UE5_HELIOS_GM.load(Ordering::Relaxed);
    let gs = UE5_HELIOS_GS.load(Ordering::Relaxed);
    [pc, gm, gs].into_iter().filter(|obj| *obj != 0).all(ue5_is_object_alive)
}

#[repr(align(16))]
struct Ue5AbilitySpecBuf([u8; 256]);

fn ue5_activate_emote_item(pc: usize, emote_asset: usize, source: &str) {
    let stage = UE5_WARMUP_STAGE.load(Ordering::Relaxed);
    if stage == HELIOS_STAGE_BUS || stage == HELIOS_STAGE_DROP || helios_player_eliminated() {
        return;
    }
    let ps = super::read_u64(pc + 0x298) as usize;
    let pawn = super::read_u64(pc + 0x2d0) as usize;
    let asc = if ps > 0x10000 { super::read_u64(ps + 0xa18) as usize } else { 0 };
    let give_act_addr = UE5_GIVE_ABILITY_ACTIVATE_ONCE.load(Ordering::Relaxed);
    let mut gab_cls = UE5_GAB_EMOTE_CLS.load(Ordering::Relaxed);
    if gab_cls <= 0x10000 {
        gab_cls = static_load_ue5_object("/Game/Abilities/Emotes/GAB_Emote_Generic.GAB_Emote_Generic_C");
        if gab_cls > 0x10000 {
            UE5_GAB_EMOTE_CLS.store(gab_cls, Ordering::Relaxed);
        }
    }
    if asc > 0x10000 && give_act_addr > 0x10000 && gab_cls > 0x10000 {
        let asc_vt = super::read_u64(asc) as usize;
        let build_spec_addr = if asc_vt > 0x10000 { super::read_u64(asc_vt + 0x750) as usize } else { 0 };
        if build_spec_addr > 0x10000 {
            if pawn > 0x10000 {
                unsafe {
                    std::ptr::write_volatile((pawn + 0x14c) as *mut u8, 3);
                    std::ptr::write_volatile((pc + 0x14c) as *mut u8, 3);
                }
            }
            let mut spec = Ue5AbilitySpecBuf([0u8; 256]);
            let build_spec: extern "C" fn(usize, *mut u8, *const usize, i32, i32) =
                unsafe { std::mem::transmute(build_spec_addr) };
            build_spec(asc, spec.0.as_mut_ptr(), &gab_cls, 1, -1);
            let weak = ue5_make_weak_object_ptr(emote_asset);
            if let Some((idx, serial)) = weak {
                unsafe {
                    std::ptr::write_volatile((spec.0.as_mut_ptr().add(0x20)) as *mut i32, idx);
                    std::ptr::write_volatile((spec.0.as_mut_ptr().add(0x24)) as *mut i32, serial);
                }
            }
            let mut handle: i32 = -1;
            let give_act: extern "C" fn(usize, *mut i32, *const u8, usize) -> *mut i32 =
                unsafe { std::mem::transmute(give_act_addr) };
            give_act(asc, &mut handle, spec.0.as_ptr(), 0);
            super::log(&format!(
                "modern build: {source}(emote={emote_asset:#x}, weak={weak:?}, gab={gab_cls:#x}) -> handle={handle}"
            ));
            return;
        }
    }
    super::log(&format!(
        "modern build: {source} skipped (emote={emote_asset:#x}, asc={asc:#x}, give_act={give_act_addr:#x}, gab={gab_cls:#x})"
    ));
}

extern "C" fn ue5_server_play_emote_item_wrapper(pc: usize, emote_asset: usize, _random_number: f32) {
    if pc > 0x10000 && emote_asset > 0x10000 && UE5_BROWSE_FIRED.load(Ordering::Relaxed) != 0 {
        UE5_SERVER_EMOTE_SEQ.fetch_add(1, Ordering::Relaxed);
        ue5_activate_emote_item(pc, emote_asset, "ServerPlayEmoteItem");
        return;
    }
    let real = REAL_UE5_SERVER_PLAY_EMOTE.load(Ordering::Relaxed);
    if real != 0 {
        let f: extern "C" fn(usize, usize, f32) = unsafe { std::mem::transmute(real) };
        f(pc, emote_asset, _random_number);
    }
}

fn ue5_sync_dance_array(tarray_addr: usize, list: &[(String, usize)]) -> u32 {
    if list.is_empty() || !ue5_tarray_storage_ok(tarray_addr) {
        return 0;
    }
    let want: Vec<usize> = list
        .iter()
        .take(6)
        .map(|&(_, def)| def)
        .filter(|&def| ue5_canonical_ptr(def))
        .collect();
    if want.is_empty() {
        return 0;
    }
    let cur_buf = super::read_u64(tarray_addr) as usize;
    let cur_num = unsafe { std::ptr::read_volatile((tarray_addr + 8) as *const i32) };
    if cur_num as usize == want.len() && ue5_canonical_ptr(cur_buf) {
        let mut same = true;
        for (idx, &expected) in want.iter().enumerate() {
            if super::read_u64(cur_buf + idx * 8) as usize != expected {
                same = false;
                break;
            }
        }
        if same {
            return want.len() as u32;
        }
    }
    if !ue5_tarray_clear_keep_storage(tarray_addr) {
        return 0;
    }
    let mut pushed = 0u32;
    for def in want {
        if ue5_tarray_push_ptr(tarray_addr, def) {
            pushed += 1;
        }
    }
    pushed
}

fn helios_resolve_emote_choice(
    emote_asset: usize,
    equipped_dances: &[(String, usize)],
    fallback_def: usize,
    cycle_idx: usize,
) -> (usize, Option<String>, bool) {
    if let Some((nm, _)) = equipped_dances.iter().find(|(_, d)| *d == emote_asset) {
        return (emote_asset, Some(nm.clone()), false);
    }
    if fallback_def > 0x10000 && emote_asset == fallback_def && !equipped_dances.is_empty() {
        let idx = cycle_idx % equipped_dances.len();
        return (equipped_dances[idx].1, Some(equipped_dances[idx].0.clone()), true);
    }
    (emote_asset, None, false)
}

extern "C" fn ue5_pc_override_loadout_wrapper(pc: usize, out_loadout: usize) {
    let real = REAL_UE5_PC_OVERRIDE_LOADOUT.load(Ordering::Relaxed);
    if real != 0 {
        let f: extern "C" fn(usize, usize) = unsafe { std::mem::transmute(real) };
        f(pc, out_loadout);
    }
    if pc <= 0x10000 || out_loadout <= 0x10000 || UE5_BROWSE_FIRED.load(Ordering::Relaxed) == 0 {
        return;
    }
    let ch = UE5_EQUIPPED_CHAR_DEF.load(Ordering::Relaxed);
    let pk = UE5_EQUIPPED_PICKAXE_DEF.load(Ordering::Relaxed);
    let gl = UE5_EQUIPPED_GLIDER_DEF.load(Ordering::Relaxed);
    let bp = UE5_EQUIPPED_BACKPACK_DEF.load(Ordering::Relaxed);
    let ct = UE5_EQUIPPED_CONTRAIL_DEF.load(Ordering::Relaxed);
    unsafe {
        if ue5_is_object_alive(ch) {
            std::ptr::write_volatile((out_loadout + 0x48) as *mut usize, ch);
        }
        if ue5_is_object_alive(pk) {
            std::ptr::write_volatile((out_loadout + 0x40) as *mut usize, pk);
        }
        if ue5_is_object_alive(gl) {
            std::ptr::write_volatile((out_loadout + 0x38) as *mut usize, gl);
        }
        if ue5_is_object_alive(bp) {
            std::ptr::write_volatile((out_loadout + 0x68) as *mut usize, bp);
        }
        if ue5_is_object_alive(ct) {
            std::ptr::write_volatile((out_loadout + 0x30) as *mut usize, ct);
        }
    }
    if let Ok(list) = UE5_EQUIPPED_DANCE_DEFS.lock() {
        let pushed = ue5_sync_dance_array(out_loadout + 0x98, &list);
        if pushed > 0 {
            let prev = UE5_WHEEL_INJECTED_COUNT.swap(pushed, Ordering::Relaxed);
            if prev == 0 {
                super::log(&format!(
                    "modern build: GetCosmeticLoadout(PC_vt+0x1cf8) injected {pushed} Locker Emotes into in-match Emote Wheel"
                ));
            }
        }
    }
}

/// Triggers a real Fortnite emote (`GAB_Emote_Generic_C`) on a live AI bot's AbilitySystemComponent.
fn ue5_bot_play_emote(bot_pawn: usize, bot_ps: usize, emote_idx: usize) -> Option<&'static str> {
    const BOT_EMOTE_IDS: &[&str] = &[
        "EID_Hoppin",
        "EID_Worm",
        "EID_Floss",
        "EID_TakeTheL",
        "EID_RideThePony_Athena",
        "EID_DanceMoves",
        "EID_BoogieDown",
    ];
    if bot_pawn <= 0x10000 || bot_ps <= 0x10000 {
        return None;
    }
    let asc = super::read_u64(bot_ps + 0xa18) as usize;
    let give_act_addr = UE5_GIVE_ABILITY_ACTIVATE_ONCE.load(Ordering::Relaxed);
    let mut gab_cls = UE5_GAB_EMOTE_CLS.load(Ordering::Relaxed);
    if gab_cls <= 0x10000 {
        gab_cls = static_load_ue5_object("/Game/Abilities/Emotes/GAB_Emote_Generic.GAB_Emote_Generic_C");
        if gab_cls > 0x10000 {
            UE5_GAB_EMOTE_CLS.store(gab_cls, Ordering::Relaxed);
        }
    }
    if asc <= 0x10000 || give_act_addr <= 0x10000 || gab_cls <= 0x10000 {
        return None;
    }
    let eid = BOT_EMOTE_IDS[emote_idx % BOT_EMOTE_IDS.len()];
    let mut emote_def = 0usize;
    let mut chosen_id: &'static str = eid;
    if let Ok(list) = UE5_PRELOADED_BOT_EMOTES.lock() {
        if let Some((id, def)) = list.iter().find(|(id, _)| id.eq_ignore_ascii_case(eid)) {
            chosen_id = *id;
            emote_def = *def;
        } else if !list.is_empty() {
            let (id, def) = list[emote_idx % list.len()];
            chosen_id = id;
            emote_def = def;
        }
    }
    if emote_def <= 0x10000 {
        if let Ok(list) = UE5_EQUIPPED_DANCE_DEFS.lock() {
            if let Some((_, def)) = list.iter().find(|(id, _)| id.eq_ignore_ascii_case(eid)) {
                emote_def = *def;
            } else if !list.is_empty() {
                emote_def = list[emote_idx % list.len()].1;
            }
        }
    }
    if emote_def <= 0x10000 {
        emote_def = UE5_FALLBACK_DANCE_DEF.load(Ordering::Relaxed);
    }
    if emote_def <= 0x10000 {
        return None;
    }
    let _ = chosen_id;
    let asc_vt = super::read_u64(asc) as usize;
    let build_spec_addr = if asc_vt > 0x10000 { super::read_u64(asc_vt + 0x750) as usize } else { 0 };
    if build_spec_addr <= 0x10000 {
        return None;
    }
    unsafe {
        std::ptr::write_volatile((bot_pawn + 0x14c) as *mut u8, 3);
    }
    let mut spec = Ue5AbilitySpecBuf([0u8; 256]);
    let build_spec: extern "C" fn(usize, *mut u8, *const usize, i32, i32) =
        unsafe { std::mem::transmute(build_spec_addr) };
    build_spec(asc, spec.0.as_mut_ptr(), &gab_cls, 1, -1);
    if let Some((idx, serial)) = ue5_make_weak_object_ptr(emote_def) {
        unsafe {
            std::ptr::write_volatile((spec.0.as_mut_ptr().add(0x20)) as *mut i32, idx);
            std::ptr::write_volatile((spec.0.as_mut_ptr().add(0x24)) as *mut i32, serial);
        }
    }
    let mut handle: i32 = -1;
    let give_act: extern "C" fn(usize, *mut i32, *const u8, usize) -> *mut i32 =
        unsafe { std::mem::transmute(give_act_addr) };
    give_act(asc, &mut handle, spec.0.as_ptr(), 0);
    if handle > 0 { Some(chosen_id) } else { None }
}

/// Spawns a defensive wood wall between a Builder/Hard/FNC Pro bot and its target using Helios's `BuildingActorClasses`.
fn ue5_bot_spawn_defensive_wall(gs: usize, pc: usize, bloc: [f64; 3], target_loc: [f64; 3], team: u8) -> usize {
    if helios_should_block_building() {
        return 0;
    }
    let begin_spawn = UE5_BEGIN_DEFERRED_SPAWN.load(Ordering::Relaxed);
    let finish_spawn = UE5_FINISH_SPAWNING_ACTOR.load(Ordering::Relaxed);
    if gs <= 0x10000 || pc <= 0x10000 || begin_spawn == 0 || finish_spawn == 0 {
        return 0;
    }
    let classes_ptr = super::read_u64(gs + 0xe20) as usize;
    let classes_num = (super::read_u64(gs + 0xe28) & 0xffff_ffff) as i32;
    if classes_ptr <= 0x10000 || classes_num <= 0 {
        return 0;
    }
    let wall_cls = super::read_u64(classes_ptr) as usize; // slot 0 = Wood Wall (PBWA_W1_Solid_C)
    if wall_cls <= 0x10000 {
        return 0;
    }
    let dx = target_loc[0] - bloc[0];
    let dy = target_loc[1] - bloc[1];
    let dist = (dx * dx + dy * dy).sqrt().max(1.0);
    let nx = dx / dist;
    let ny = dy / dist;
    // Place the wall ~260uu in front of the bot, snapped cleanly to a 90-degree yaw facing the player.
    let wx = ((bloc[0] + nx * 260.0) / 512.0).round() * 512.0;
    let wy = ((bloc[1] + ny * 260.0) / 512.0).round() * 512.0;
    let wz = (bloc[2] - 88.0).max(-2000.0);
    let yaw_deg = (dy.atan2(dx).to_degrees() / 90.0).round() * 90.0;
    let half = (yaw_deg * 0.5).to_radians();
    let xform = FTransformBuild {
        rot: [0.0, 0.0, half.sin(), half.cos()],
        trans: [wx, wy, wz, 0.0],
        scale: [1.0, 1.0, 1.0, 0.0],
    };
    let begin_fn: extern "C" fn(usize, *const usize, *const FTransformBuild, u8, usize, u8) -> usize =
        unsafe { std::mem::transmute(begin_spawn) };
    let finish_fn: extern "C" fn(usize, *const FTransformBuild, u8) -> usize =
        unsafe { std::mem::transmute(finish_spawn) };
    let spawned = begin_fn(pc, &wall_cls, &xform, 1, 0, 0);
    if spawned <= 0x10000 {
        return 0;
    }
    unsafe { std::ptr::write_volatile((spawned + 0x14c) as *mut u8, 3); }
    let actor = finish_fn(spawned, &xform, 0);
    if actor > 0x10000 {
        unsafe { std::ptr::write_volatile((actor + 0x4c7) as *mut u8, team); }
        let actor_vt = super::read_u64(actor) as usize;
        let init_fn = if actor_vt > 0x10000 { super::read_u64(actor_vt + 0x980) as usize } else { 0 };
        if init_fn > 0x10000 {
            let f: extern "C" fn(usize, usize, usize, u8, usize, u8) = unsafe { std::mem::transmute(init_fn) };
            f(actor, 0, pc, 1, 0, 0);
        }
        track_creative_temp_build(actor);
    }
    actor
}

extern "C" fn ue5_play_emote_item_wrapper(pc: usize, emote_asset: usize, skip_pre_checks: u8) {
    let mut chosen = emote_asset;
    let mut chosen_name = String::new();
    if pc > 0x10000 && emote_asset > 0x10000 && UE5_BROWSE_FIRED.load(Ordering::Relaxed) != 0 {
        let fallback_def = UE5_FALLBACK_DANCE_DEF.load(Ordering::Relaxed);
        if let Ok(list) = UE5_EQUIPPED_DANCE_DEFS.lock() {
            let cycle = UE5_EMOTE_CYCLE_IDX.load(Ordering::Relaxed) as usize;
            let (resolved, name, advanced) = helios_resolve_emote_choice(emote_asset, &list, fallback_def, cycle);
            chosen = resolved;
            if let Some(nm) = name {
                chosen_name = nm;
            }
            if advanced {
                UE5_EMOTE_CYCLE_IDX.fetch_add(1, Ordering::Relaxed);
            }
        }
    }
    let before = UE5_SERVER_EMOTE_SEQ.load(Ordering::Relaxed);
    let real = REAL_UE5_PLAY_EMOTE_ITEM.load(Ordering::Relaxed);
    if real != 0 {
        let f: extern "C" fn(usize, usize, u8) = unsafe { std::mem::transmute(real) };
        f(pc, chosen, skip_pre_checks);
    }
    if pc > 0x10000 && chosen > 0x10000 && UE5_BROWSE_FIRED.load(Ordering::Relaxed) != 0 {
        if UE5_SERVER_EMOTE_SEQ.load(Ordering::Relaxed) == before {
            let tag = if chosen_name.is_empty() {
                "PlayEmoteItem(fallback)".to_string()
            } else {
                format!("PlayEmoteItem({chosen_name})")
            };
            ue5_activate_emote_item(pc, chosen, &tag);
        }
    }
}

extern "C" fn ue5_server_return_to_main_menu_wrapper(pc: usize) {
    if helios_prematch_stage(UE5_WARMUP_STAGE.load(Ordering::Relaxed)) {
        super::log("modern build: ServerReturnToMainMenu ignored until the player is on the main island");
        return;
    }
    if UE5_BROWSE_FIRED.load(Ordering::Relaxed) != 0 {
        let report_payload = UE5_BOTS_STATE.lock().ok().and_then(|mut st| {
            let out = if !st.report_sent && !st.match_id.is_empty() && st.total_players > 0 {
                st.report_sent = true;
                Some((st.match_id.clone(), st.player_kills, st.players_left.max(1), st.total_players))
            } else {
                None
            };
            destroy_helios_remote_pawns(&st.bots);
            *st = HeliosBotsState::new();
            out
        });
        if let Some((mid, kills, place, total)) = report_payload {
            report_helios_match_complete_async(mid, kills, place, total);
        }
        super::log("modern build: ServerReturnToMainMenu -> returning to /Game/Maps/Frontend (resetting match state for next queue)");
        reset_helios_match_state();
        if let Ok(mut slot) = UE5_BROWSE_TARGET.lock() {
            *slot = Some("/Game/Maps/Frontend".to_string());
        }
        UE5_BROWSE_FIRED.store(0, Ordering::Relaxed);
        UE5_HUD_SYNC_AT_MS.store(0, Ordering::Relaxed);
        UE5_BOT_GAS_DEF.store(0, Ordering::Relaxed);
        UE5_BOT_AI_CLASS.store(0, Ordering::Relaxed);
        UE5_BOT_FALLBACK_HERO.store(0, Ordering::Relaxed);
        if let Ok(mut v) = UE5_PRELOADED_BOT_SKINS.lock() { v.clear(); }
        if let Ok(mut v) = UE5_PRELOADED_BOSS_SKINS.lock() { v.clear(); }
        if let Ok(mut v) = UE5_PRELOADED_FNCS_SKIN.lock() { *v = None; }
        if let Ok(mut v) = UE5_PRELOADED_BOT_EMOTES.lock() { v.clear(); }
        UE5_BROWSE_AT_MS.store(super::now_ms() + 100, Ordering::Relaxed);
        return;
    }
    let real = REAL_UE5_SERVER_RETURN_MENU.load(Ordering::Relaxed);
    if real != 0 {
        let f: extern "C" fn(usize) = unsafe { std::mem::transmute(real) };
        f(pc);
    }
}

#[repr(C, align(16))]
struct FTransformBuild {
    rot: [f64; 4],
    trans: [f64; 4],
    scale: [f64; 4],
}

fn ue5_set_loading_screen_music_enabled(enabled: bool) {
    let cvar_addr = UE5_LOADING_SCREEN_MUSIC_CVAR.load(Ordering::Relaxed);
    if cvar_addr > 0x10000 {
        unsafe {
            std::ptr::write_volatile(cvar_addr as *mut u32, u32::from(enabled));
        }
    }
}

fn ue5_stop_lobby_music(reason: &str) {
    ue5_set_loading_screen_music_enabled(false);
    let objects_addr = UE5_GUOBJECT_ARRAY_OBJECTS.load(Ordering::Relaxed);
    if objects_addr <= 0x10000 {
        return;
    }
    let chunks = super::read_u64(objects_addr) as usize;
    let num_elements = unsafe { std::ptr::read_volatile((objects_addr + 0x14) as *const i32) };
    if chunks <= 0x10000 || num_elements <= 0 {
        return;
    }
    let music_ctx_cls = static_load_ue5_object("/Script/FortniteGame.FortMusicContext");
    let audio_comp_cls = static_load_ue5_object("/Script/Engine.AudioComponent");
    let set_music_pack_addr = UE5_SET_ACTIVE_MUSIC_PACK.load(Ordering::Relaxed);
    let mut cleared_contexts = 0u32;
    let mut stopped_audio = 0u32;
    let total = (num_elements as usize).min(0x40_0000);
    for idx in 0..total {
        let chunk = super::read_u64(chunks + (idx >> 16) * 8) as usize;
        if chunk <= 0x10000 {
            continue;
        }
        let item = chunk + (idx & 0xffff) * 24;
        let obj = super::read_u64(item) as usize;
        if obj <= 0x10000 {
            continue;
        }
        let iflags = unsafe { std::ptr::read_volatile((item + 0x08) as *const u32) };
        if (iflags & 0x3020_0000) != 0 {
            continue;
        }
        let oflags = unsafe { std::ptr::read_volatile((obj + 0x08) as *const u32) };
        if (oflags & 0x10) != 0 {
            continue;
        }
        if set_music_pack_addr != 0 && music_ctx_cls > 0x10000 && ue5_is_a(obj, music_ctx_cls) {
            let set_pack: extern "C" fn(usize, usize, f32) = unsafe { std::mem::transmute(set_music_pack_addr) };
            set_pack(obj, 0, 0.0);
            cleared_contexts += 1;
            continue;
        }
        if audio_comp_cls > 0x10000 && ue5_is_a(obj, audio_comp_cls) {
            let iface = obj + 0x290;
            let iface_vt = super::read_u64(iface) as usize;
            let is_playing_addr = if iface_vt > 0x10000 { super::read_u64(iface_vt + 0xa8) as usize } else { 0 };
            if is_playing_addr <= 0x10000 {
                continue;
            }
            let is_playing: extern "C" fn(usize) -> u8 = unsafe { std::mem::transmute(is_playing_addr) };
            if is_playing(iface) == 0 {
                continue;
            }
            let vt = super::read_u64(obj) as usize;
            let stop_addr = if vt > 0x10000 { super::read_u64(vt + 0x600) as usize } else { 0 };
            if stop_addr > 0x10000 {
                let stop_fn: extern "C" fn(usize) = unsafe { std::mem::transmute(stop_addr) };
                stop_fn(obj);
                stopped_audio += 1;
            }
        }
    }
    super::log(&format!(
        "modern build: stopped lobby music ({reason}) cleared_contexts={cleared_contexts} stopped_audio={stopped_audio}"
    ));
}

static UE5_MATCH_MUSIC_STARTED: AtomicU32 = AtomicU32::new(0);

fn ue5_start_match_music(pc: usize) {
    if UE5_MATCH_MUSIC_STARTED.load(Ordering::Relaxed) != 0 || pc <= 0x10000 {
        return;
    }
    let cls = static_load_ue5_object("/Script/FortniteGame.FortMusicManager");
    let begin_spawn = UE5_BEGIN_DEFERRED_SPAWN.load(Ordering::Relaxed);
    let finish_spawn = UE5_FINISH_SPAWNING_ACTOR.load(Ordering::Relaxed);
    if cls <= 0x10000 || begin_spawn == 0 || finish_spawn == 0 {
        super::log("modern build: match music manager not started (class or spawn helper missing)");
        return;
    }
    let xform = FTransformBuild {
        rot: [0.0, 0.0, 0.0, 1.0],
        trans: [0.0, 0.0, 0.0, 0.0],
        scale: [1.0, 1.0, 1.0, 0.0],
    };
    let begin_fn: extern "C" fn(usize, *const usize, *const FTransformBuild, u8, usize, u8) -> usize =
        unsafe { std::mem::transmute(begin_spawn) };
    let finish_fn: extern "C" fn(usize, *const FTransformBuild, u8) -> usize =
        unsafe { std::mem::transmute(finish_spawn) };
    let raw = begin_fn(pc, &cls, &xform, 1, 0, 0);
    if raw <= 0x10000 {
        super::log("modern build: match music manager spawn failed");
        return;
    }
    let actor = finish_fn(raw, &xform, 0);
    if actor <= 0x10000 {
        super::log("modern build: match music manager finish failed");
        return;
    }
    UE5_MATCH_MUSIC_STARTED.store(1, Ordering::Relaxed);
    super::log(&format!("modern build: match music manager started actor={actor:#x}"));
}

fn ue5_consume_build_resource(pc: usize, res_type: u8, amount: i32) -> i32 {
    let target_guid_word = match res_type {
        0 => 0x2801_0015u32, // Wood
        1 => 0x2801_0016u32, // Stone
        2 => 0x2801_0017u32, // Metal
        _ => return 0,
    };
    let inv = super::read_u64(pc + 0x1cc0) as usize;
    if inv <= 0x10000 {
        return 0;
    }
    let entries_ptr = super::read_u64(inv + 0x2d8 + 0x108) as usize;
    let entries_num = (super::read_u64(inv + 0x2d8 + 0x110) & 0xffff_ffff) as usize;
    let mut remaining = -1i32;
    if entries_ptr > 0x10000 && entries_num <= 256 {
        for i in 0..entries_num {
            let e = entries_ptr + i * 0x1a8;
            let g = unsafe { std::ptr::read_volatile((e + 0x68) as *const Ue5Guid) };
            if g.0[0] == target_guid_word {
                let count = unsafe { std::ptr::read_volatile((e + 0x0c) as *const i32) };
                if count < amount {
                    return -1;
                }
                remaining = count - amount;
                unsafe {
                    std::ptr::write_volatile((e + 0x0c) as *mut i32, remaining);
                    let rk = (e + 0x04) as *mut i32;
                    std::ptr::write_volatile(rk, std::ptr::read_volatile(rk).wrapping_add(1));
                }
                break;
            }
        }
    }
    if remaining < 0 {
        return -1;
    }
    let items_ptr = super::read_u64(inv + 0x2d8 + 0x168) as usize;
    let items_num = (super::read_u64(inv + 0x2d8 + 0x170) & 0xffff_ffff) as usize;
    if items_ptr > 0x10000 && items_num <= 256 {
        for i in 0..items_num {
            let item = super::read_u64(items_ptr + i * 8) as usize;
            if item > 0x10000 {
                let g = unsafe { std::ptr::read_volatile((item + 0xe0 + 0x68) as *const Ue5Guid) };
                if g.0[0] == target_guid_word {
                    unsafe {
                        std::ptr::write_volatile((item + 0xe0 + 0x0c) as *mut i32, remaining);
                        let rk = (item + 0xe0 + 0x04) as *mut i32;
                        std::ptr::write_volatile(rk, std::ptr::read_volatile(rk).wrapping_add(1));
                    }
                    break;
                }
            }
        }
    }
    unsafe {
        let key_ptr = (inv + 0x2d8 + 0x54) as *mut i32;
        std::ptr::write_volatile(key_ptr, std::ptr::read_volatile(key_ptr).wrapping_add(1));
        std::ptr::write_volatile((inv + 0x4c4) as *mut u8, 1);
    }
    let inv_local = UE5_HANDLE_INV_LOCAL_UPDATE.load(Ordering::Relaxed);
    if inv_local != 0 {
        let f: extern "C" fn(usize) = unsafe { std::mem::transmute(inv_local) };
        f(inv);
    }
    let pc_vt = super::read_u64(pc) as usize;
    if pc_vt > 0x10000 {
        let world_upd = super::read_u64(pc_vt + 0x1c80) as usize;
        if world_upd > 0x10000 {
            let f: extern "C" fn(usize) = unsafe { std::mem::transmute(world_upd) };
            f(pc);
        }
    }
    remaining
}

extern "C" fn ue5_server_create_building_actor_wrapper(pc: usize, data_ptr: usize) {
    if helios_should_block_building() {
        super::log("modern build: ServerCreateBuildingActor blocked for Zero Build or pre-drop");
        return;
    }
    if pc > 0x10000 && data_ptr > 0x10000 && UE5_BROWSE_FIRED.load(Ordering::Relaxed) != 0 {
        let gs = UE5_HELIOS_GS.load(Ordering::Relaxed);
        let begin_spawn = UE5_BEGIN_DEFERRED_SPAWN.load(Ordering::Relaxed);
        let finish_spawn = UE5_FINISH_SPAWNING_ACTOR.load(Ordering::Relaxed);
        if gs > 0x10000 && begin_spawn != 0 && finish_spawn != 0 {
            let handle = unsafe { std::ptr::read_volatile(data_ptr as *const i32) };
            let classes_ptr = super::read_u64(gs + 0xe20) as usize;
            let classes_num = (super::read_u64(gs + 0xe28) & 0xffff_ffff) as i32;
            if classes_ptr > 0x10000 && handle >= 0 && handle < classes_num {
                let cls = super::read_u64(classes_ptr + (handle as usize) * 8) as usize;
                if cls > 0x10000 {
                    let loc = unsafe { std::ptr::read_volatile((data_ptr + 0x08) as *const [f64; 3]) };
                    let rot = unsafe { std::ptr::read_volatile((data_ptr + 0x20) as *const [f64; 3]) };
                    let mirrored = unsafe { std::ptr::read_volatile((data_ptr + 0x38) as *const u8) };
                    let deg2rad = std::f64::consts::PI / 180.0;
                    let (sp, cp) = (rot[0] * 0.5 * deg2rad).sin_cos();
                    let (sy, cy) = (rot[1] * 0.5 * deg2rad).sin_cos();
                    let (sr, cr) = (rot[2] * 0.5 * deg2rad).sin_cos();
                    let xform = FTransformBuild {
                        rot: [
                            cr * sp * sy - sr * cp * cy,
                            -cr * sp * cy - sr * cp * sy,
                            cr * cp * sy - sr * sp * cy,
                            cr * cp * cy + sr * sp * sy,
                        ],
                        trans: [loc[0], loc[1], loc[2], 0.0],
                        scale: [if mirrored != 0 { -1.0 } else { 1.0 }, 1.0, 1.0, 0.0],
                    };
                    let begin_fn: extern "C" fn(usize, *const usize, *const FTransformBuild, u8, usize, u8) -> usize =
                        unsafe { std::mem::transmute(begin_spawn) };
                    let finish_fn: extern "C" fn(usize, *const FTransformBuild, u8) -> usize =
                        unsafe { std::mem::transmute(finish_spawn) };
                    let spawned = begin_fn(pc, &cls, &xform, 1, pc, 0);
                    let mut actor = 0usize;
                    let mut mats_left = -1i32;
                    let mut res_type = 0u8;
                    if spawned > 0x10000 {
                        unsafe { std::ptr::write_volatile((spawned + 0x14c) as *mut u8, 3); }
                        actor = finish_fn(spawned, &xform, 0);
                        if actor > 0x10000 {
                            res_type = unsafe { std::ptr::read_volatile((actor + 0x769) as *const u8) };
                            mats_left = if helios_creative_active() || HELIOS_ADMIN_BUILD.load(Ordering::Relaxed) != 0 {
                                CREATIVE_MATERIAL_CAP
                            } else {
                                ue5_consume_build_resource(pc, res_type, 10)
                            };
                            let actor_vt = super::read_u64(actor) as usize;
                            if mats_left < 0 {
                                let destroy_fn = if actor_vt > 0x10000 { super::read_u64(actor_vt + 0x360) as usize } else { 0 };
                                if destroy_fn > 0x10000 {
                                    let f: extern "C" fn(usize) = unsafe { std::mem::transmute(destroy_fn) };
                                    f(actor);
                                }
                                actor = 0;
                            } else {
                                let ps = super::read_u64(pc + 0x298) as usize;
                                let team = if ps > 0x10000 { unsafe { std::ptr::read_volatile((ps + 0x10e0) as *const u8) } } else { 3 };
                                unsafe { std::ptr::write_volatile((actor + 0x4c7) as *mut u8, team); }
                                let init_fn = if actor_vt > 0x10000 { super::read_u64(actor_vt + 0x980) as usize } else { 0 };
                                if init_fn > 0x10000 {
                                    let f: extern "C" fn(usize, usize, usize, u8, usize, u8) =
                                        unsafe { std::mem::transmute(init_fn) };
                                    f(actor, 0, pc, 1, 0, 0);
                                }
                                track_creative_temp_build(actor);
                            }
                        }
                    }
                    super::log(&format!(
                        "modern build: ServerCreateBuildingActor(handle={handle}, cls={cls:#x}, res={res_type}, mats_left={mats_left}, loc=({:.0},{:.0},{:.0})) -> actor={actor:#x}",
                        loc[0], loc[1], loc[2]
                    ));
                    return;
                }
            }
        }
    }
    let real = REAL_UE5_SERVER_CREATE_BUILD.load(Ordering::Relaxed);
    if real != 0 {
        let f: extern "C" fn(usize, usize) = unsafe { std::mem::transmute(real) };
        f(pc, data_ptr);
    }
}

extern "C" fn ue5_server_begin_edit_wrapper(pc: usize, building_actor: usize) {
    if helios_should_block_building() {
        return;
    }
    if pc > 0x10000 && building_actor > 0x10000 && UE5_BROWSE_FIRED.load(Ordering::Relaxed) != 0 {
        let ps = super::read_u64(pc + 0x298) as usize;
        let pawn = super::read_u64(pc + 0x2d0) as usize;
        let edit_def = UE5_EDIT_TOOL_DEF.load(Ordering::Relaxed);
        if ps > 0x10000 && pawn > 0x10000 && edit_def > 0x10000 {
            unsafe { std::ptr::write_volatile((building_actor + 0xa60) as *mut usize, ps); }
            let actor_vt = super::read_u64(building_actor) as usize;
            let on_rep_ed = if actor_vt > 0x10000 { super::read_u64(actor_vt + 0xef0) as usize } else { 0 };
            if on_rep_ed > 0x10000 {
                let f: extern "C" fn(usize) = unsafe { std::mem::transmute(on_rep_ed) };
                f(building_actor);
            }
            let edit_guid = Ue5Guid([0x2801_0014, 1, 1, 1]);
            let tool = ue5_equip_weapon(pawn, edit_def, edit_guid);
            let active_tool = if tool > 0x10000 { tool } else { super::read_u64(pawn + 0xa20) as usize };
            if active_tool > 0x10000 {
                unsafe {
                    std::ptr::write_volatile((active_tool + 0x13f8) as *mut usize, building_actor);
                    std::ptr::write_volatile((active_tool + 0x1408) as *mut u8, 0);
                }
                let on_rep_ea = UE5_ON_REP_EDIT_ACTOR.load(Ordering::Relaxed);
                if on_rep_ea != 0 {
                    let f: extern "C" fn(usize) = unsafe { std::mem::transmute(on_rep_ea) };
                    f(active_tool);
                }
            }
            super::log(&format!(
                "modern build: ServerBeginEditingBuildingActor(actor={building_actor:#x}, tool={active_tool:#x})"
            ));
            return;
        }
    }
    let real = REAL_UE5_SERVER_BEGIN_EDIT.load(Ordering::Relaxed);
    if real != 0 {
        let f: extern "C" fn(usize, usize) = unsafe { std::mem::transmute(real) };
        f(pc, building_actor);
    }
}

extern "C" fn ue5_server_edit_building_wrapper(
    pc: usize,
    building_actor: usize,
    new_class: usize,
    rot_iterations: u8,
    mirrored: u8,
) {
    if helios_should_block_building() {
        return;
    }
    if pc > 0x10000 && building_actor > 0x10000 && new_class > 0x10000 && UE5_BROWSE_FIRED.load(Ordering::Relaxed) != 0 {
        let begin_spawn = UE5_BEGIN_DEFERRED_SPAWN.load(Ordering::Relaxed);
        let finish_spawn = UE5_FINISH_SPAWNING_ACTOR.load(Ordering::Relaxed);
        let root = super::read_u64(building_actor + 0x198) as usize;
        if begin_spawn != 0 && finish_spawn != 0 && root > 0x10000 {
            let old_q = unsafe { std::ptr::read_volatile((root + 0x230) as *const [f64; 4]) };
            let loc = unsafe { std::ptr::read_volatile((root + 0x250) as *const [f64; 3]) };
            let team = unsafe { std::ptr::read_volatile((building_actor + 0x4c7) as *const u8) };
            let (sz, cz) = ((rot_iterations as f64) * 0.25 * std::f64::consts::PI).sin_cos();
            let new_q = [
                cz * old_q[0] - sz * old_q[1],
                cz * old_q[1] + sz * old_q[0],
                cz * old_q[2] + sz * old_q[3],
                cz * old_q[3] - sz * old_q[2],
            ];
            let xform = FTransformBuild {
                rot: new_q,
                trans: [loc[0], loc[1], loc[2], 0.0],
                scale: [if mirrored != 0 { -1.0 } else { 1.0 }, 1.0, 1.0, 0.0],
            };
            unsafe { std::ptr::write_volatile((building_actor + 0xa60) as *mut usize, 0); }
            let old_vt = super::read_u64(building_actor) as usize;
            let destroy_fn = if old_vt > 0x10000 { super::read_u64(old_vt + 0x360) as usize } else { 0 };
            if destroy_fn > 0x10000 {
                let f: extern "C" fn(usize) = unsafe { std::mem::transmute(destroy_fn) };
                f(building_actor);
            }
            let begin_fn: extern "C" fn(usize, *const usize, *const FTransformBuild, u8, usize, u8) -> usize =
                unsafe { std::mem::transmute(begin_spawn) };
            let finish_fn: extern "C" fn(usize, *const FTransformBuild, u8) -> usize =
                unsafe { std::mem::transmute(finish_spawn) };
            let spawned = begin_fn(pc, &new_class, &xform, 1, pc, 0);
            let mut new_actor = 0usize;
            if spawned > 0x10000 {
                unsafe { std::ptr::write_volatile((spawned + 0x14c) as *mut u8, 3); }
                new_actor = finish_fn(spawned, &xform, 0);
                if new_actor > 0x10000 {
                    unsafe { std::ptr::write_volatile((new_actor + 0x4c7) as *mut u8, team); }
                    let new_vt = super::read_u64(new_actor) as usize;
                    let init_fn = if new_vt > 0x10000 { super::read_u64(new_vt + 0x980) as usize } else { 0 };
                    if init_fn > 0x10000 {
                        let f: extern "C" fn(usize, usize, usize, u8, usize, u8) =
                            unsafe { std::mem::transmute(init_fn) };
                        f(new_actor, 0, pc, 1, 0, 0);
                    }
                    replace_creative_temp_build(building_actor, new_actor);
                }
            }
            let pawn = super::read_u64(pc + 0x2d0) as usize;
            let active_tool = if pawn > 0x10000 { super::read_u64(pawn + 0xa20) as usize } else { 0 };
            if active_tool > 0x10000 && super::read_u64(active_tool + 0x13f8) as usize == building_actor {
                unsafe { std::ptr::write_volatile((active_tool + 0x13f8) as *mut usize, 0); }
                let on_rep_ea = UE5_ON_REP_EDIT_ACTOR.load(Ordering::Relaxed);
                if on_rep_ea != 0 {
                    let f: extern "C" fn(usize) = unsafe { std::mem::transmute(on_rep_ea) };
                    f(active_tool);
                }
            }
            super::log(&format!(
                "modern build: ServerEditBuildingActor(old={building_actor:#x}, new_cls={new_class:#x}, rot={rot_iterations}, mir={mirrored}) -> new={new_actor:#x}"
            ));
            return;
        }
    }
    let real = REAL_UE5_SERVER_EDIT_BUILD.load(Ordering::Relaxed);
    if real != 0 {
        let f: extern "C" fn(usize, usize, usize, u8, u8) = unsafe { std::mem::transmute(real) };
        f(pc, building_actor, new_class, rot_iterations, mirrored);
    }
}

extern "C" fn ue5_server_end_edit_wrapper(pc: usize, building_actor: usize) {
    if helios_should_block_building() {
        return;
    }
    if pc > 0x10000 && building_actor > 0x10000 && UE5_BROWSE_FIRED.load(Ordering::Relaxed) != 0 {
        unsafe { std::ptr::write_volatile((building_actor + 0xa60) as *mut usize, 0); }
        let actor_vt = super::read_u64(building_actor) as usize;
        let on_rep_ed = if actor_vt > 0x10000 { super::read_u64(actor_vt + 0xef0) as usize } else { 0 };
        if on_rep_ed > 0x10000 {
            let f: extern "C" fn(usize) = unsafe { std::mem::transmute(on_rep_ed) };
            f(building_actor);
        }
        let pawn = super::read_u64(pc + 0x2d0) as usize;
        let active_tool = if pawn > 0x10000 { super::read_u64(pawn + 0xa20) as usize } else { 0 };
        if active_tool > 0x10000 && super::read_u64(active_tool + 0x13f8) as usize == building_actor {
            unsafe { std::ptr::write_volatile((active_tool + 0x13f8) as *mut usize, 0); }
            let on_rep_ea = UE5_ON_REP_EDIT_ACTOR.load(Ordering::Relaxed);
            if on_rep_ea != 0 {
                let f: extern "C" fn(usize) = unsafe { std::mem::transmute(on_rep_ea) };
                f(active_tool);
            }
        }
        super::log(&format!(
            "modern build: ServerEndEditingBuildingActor(actor={building_actor:#x})"
        ));
        return;
    }
    let real = REAL_UE5_SERVER_END_EDIT.load(Ordering::Relaxed);
    if real != 0 {
        let f: extern "C" fn(usize, usize) = unsafe { std::mem::transmute(real) };
        f(pc, building_actor);
    }
}

extern "C" fn ue5_server_repair_building_wrapper(pc: usize, building_actor: usize) {
    if helios_should_block_building() {
        return;
    }
    if pc > 0x10000 && building_actor > 0x10000 && UE5_BROWSE_FIRED.load(Ordering::Relaxed) != 0 {
        let actor_vt = super::read_u64(building_actor) as usize;
        let repair_fn = if actor_vt > 0x10000 { super::read_u64(actor_vt + 0xe48) as usize } else { 0 };
        if repair_fn > 0x10000 {
            let f: extern "C" fn(usize, usize, i32) = unsafe { std::mem::transmute(repair_fn) };
            f(building_actor, pc, 0);
            super::log(&format!("modern build: ServerRepairBuildingActor(actor={building_actor:#x})"));
            return;
        }
    }
    let real = REAL_UE5_SERVER_REPAIR_BUILD.load(Ordering::Relaxed);
    if real != 0 {
        let f: extern "C" fn(usize, usize) = unsafe { std::mem::transmute(real) };
        f(pc, building_actor);
    }
}

/// Eliminating the only player in a zero-bot match cannot produce place #2.
fn helios_elimination_placement(total_players: i32, players_left: i32) -> i32 {
    let total = total_players.max(1);
    players_left.clamp(2.min(total), total)
}

fn helios_teams_left_for_playlist(playlist: &str, players_left: i32) -> i32 {
    if helios_playlist_is_team_rumble(playlist) {
        return if players_left > 1 { 2 } else { players_left.max(0) };
    }
    let squad_size = helios_playlist_squad_size(playlist).max(1) as i32;
    if players_left <= 0 {
        0
    } else {
        (players_left + squad_size - 1) / squad_size
    }
}

fn ue5_sync_helios_match_hud(gs: usize, total_players: i32, players_left: i32, _bots_left: i32) {
    if gs <= 0x10000 {
        return;
    }
    // `AFortGameStateAthena::OnRep_PlayersLeft` (`0x15fb2e7`) and the top-right Alive HUD both sum
    // `PlayersLeft (+0x1510)` + `PlayerBotsLeft (+0x24bc)`.
    // `AFortGameStateAthena::TeamsLeft (+0x1660)` drives `{PLAYERS (SQUADS) LEFT}` via
    // `OnRep_TeamsLeft` -> multicast delegate `gs + 0x14d0` (`0x2fcb075`).
    let cur_humans = unsafe { std::ptr::read_volatile((gs + 0x1510) as *const i32) }.clamp(0, players_left.max(0));
    let desired_bots_field = (players_left - cur_humans).max(0);
    let total_bots = (total_players - cur_humans).max(0);
    let teams_left = helios_teams_left_for_playlist(&helios_current_playlist(), players_left);
    unsafe {
        std::ptr::write_volatile((gs + 0x150c) as *mut i32, total_players);
        std::ptr::write_volatile((gs + 0x1510) as *mut i32, cur_humans);
        std::ptr::write_volatile((gs + 0x1660) as *mut i32, teams_left);
        std::ptr::write_volatile((gs + 0x24b8) as *mut i32, total_bots);
        std::ptr::write_volatile((gs + 0x24bc) as *mut i32, desired_bots_field);
    }
    let on_rep_pl = UE5_ON_REP_PLAYERS_LEFT.load(Ordering::Relaxed);
    if on_rep_pl != 0 {
        let f: extern "C" fn(usize) = unsafe { std::mem::transmute(on_rep_pl) };
        f(gs);
    }
    let bcast = UE5_BROADCAST_DELEGATE.load(Ordering::Relaxed);
    if bcast != 0 {
        let mut alive_param = players_left;
        let mut teams_param = teams_left;
        let f: extern "C" fn(usize, *mut i32) = unsafe { std::mem::transmute(bcast) };
        f(gs + 0x14a0, &mut alive_param);
        f(gs + 0x14c0, std::ptr::null_mut());
        f(gs + 0x14d0, &mut teams_param);
    }
}

/// Keeps the top-right Alive counter locked to `players_left` (100 online = 1 player + 99 bots; offline = 1 + chosen bots)
/// even when UE5's `AFortGameModeAthena` resets `PlayersLeft (+0x1510)` back to `0` every tick.
fn ue5_ensure_helios_hud_synced(gs: usize, total_players: i32, players_left: i32) {
    if gs <= 0x10000 || total_players <= 0 || players_left <= 0 {
        return;
    }
    let cur_humans = unsafe { std::ptr::read_volatile((gs + 0x1510) as *const i32) };
    let cur_bots = unsafe { std::ptr::read_volatile((gs + 0x24bc) as *const i32) };
    let cur_teams = unsafe { std::ptr::read_volatile((gs + 0x1660) as *const i32) };
    let want_teams = helios_teams_left_for_playlist(&helios_current_playlist(), players_left);
    if cur_humans + cur_bots != players_left || cur_teams != want_teams {
        ue5_sync_helios_match_hud(gs, total_players, players_left, (players_left - 1).max(0));
    }
}

#[derive(Clone, Copy)]
enum HeliosElimCause {
    PlayerKill,
    Boss(&'static str),
    Storm,
    Eliminated,
}

impl HeliosElimCause {
    fn label(self) -> &'static str {
        match self {
            Self::PlayerKill => "player_kill",
            Self::Boss(_) => "boss_kill",
            Self::Storm => "storm",
            Self::Eliminated => "eliminated",
        }
    }
}

struct HeliosElimEvent {
    killer_ps: usize,
    victim_ps: usize,
    cause: HeliosElimCause,
    weapon: usize,
}

fn ue5_ps_display_name(ps: usize) -> Option<String> {
    if !ue5_is_object_alive(ps) {
        return None;
    }
    let off = UE5_PS_NAME_OFFSET.load(Ordering::Relaxed);
    if off == 0 {
        return None;
    }
    let (_, _, chars) = ue5_read_fstring_utf16(ps + off)?;
    let name: String = chars
        .into_iter()
        .filter(|&c| c != 0)
        .map(|c| char::from_u32(c as u32).unwrap_or('?'))
        .collect();
    (!name.is_empty()).then_some(name)
}

/// Diagnostic kill-feed hook point (called outside `UE5_BOTS_STATE` lock).
fn ue5_log_or_emit_elim(gs: usize, event: &HeliosElimEvent) {
    let killer_name = ue5_ps_display_name(event.killer_ps).unwrap_or_else(|| "none".to_string());
    let victim_name = match event.cause {
        HeliosElimCause::Boss(name) => name.to_string(),
        _ => ue5_ps_display_name(event.victim_ps).unwrap_or_else(|| "unknown".to_string()),
    };
    let weapon_name = if ue5_is_object_alive(event.weapon) {
        super::object_name(event.weapon)
    } else {
        "none".to_string()
    };
    super::log(&format!(
        "modern build: killfeed hook gs={gs:#x} cause={} killer={killer_name}({:#x}) victim={victim_name}({:#x}) weapon={weapon_name}({:#x})",
        event.cause.label(),
        event.killer_ps,
        event.victim_ps,
        event.weapon
    ));
}

fn sanitize_helios_map_zoom(zoom: f32) -> f32 {
    if zoom.is_finite() && zoom > 0.01 {
        zoom
    } else {
        1.0
    }
}

fn should_clear_helios_map_fog(iface_obj: usize, map_info: usize) -> bool {
    iface_obj > 0x10000 && iface_obj != map_info
}

fn ue5_init_helios_map(gs: usize, pc: usize) {
    if gs <= 0x10000 || pc <= 0x10000 {
        return;
    }
    let game = GAME.load(Ordering::Relaxed);
    let map_info = super::read_u64(gs + 0x21e8) as usize;
    let minimap_bg = super::read_u64(gs + 0x21a0) as usize;
    let mm_comp = super::read_u64(pc + 0x29e8) as usize;
    let mm_zoom_before = if mm_comp > 0x10000 {
        unsafe { std::ptr::read_volatile((mm_comp + 0x238) as *const f32) }
    } else {
        -1.0
    };
    let mm_zoom_after = sanitize_helios_map_zoom(mm_zoom_before);
    if mm_comp > 0x10000 && mm_zoom_before != mm_zoom_after {
        unsafe { std::ptr::write_volatile((mm_comp + 0x238) as *mut f32, mm_zoom_after); }
    }
    let mm_inner = if mm_comp > 0x10000 { super::read_u64(mm_comp + 0xb8) as usize } else { 0 };
    let mm_inner_flag = if mm_inner > 0x10000 {
        unsafe { std::ptr::read_volatile((mm_inner + 0x12a) as *const u8) }
    } else {
        0
    };
    let mut iface_obj = 0usize;
    let mut iface_ptr = 0usize;
    let mut can_show: i32 = -1;
    let mut iface_mat = 0usize;
    let mut use_fs_mat: i32 = -1;
    let mut fs_mat = 0usize;
    let mut mask_mat = 0usize;
    let mut map_size: i32 = -1;
    let mut map_opacity: f32 = -1.0;
    let gs_vt = super::read_u64(gs) as usize;
    if gs_vt > 0x10000 {
        let get_mm_if = super::read_u64(gs_vt + 0xaa8) as usize;
        if get_mm_if > game && get_mm_if - game < 0x1200_0000 {
            #[repr(C)]
            struct ScriptInterface {
                obj: usize,
                iface: usize,
            }
            let mut out = ScriptInterface { obj: 0, iface: 0 };
            let f: extern "C" fn(usize, *mut ScriptInterface) -> *mut ScriptInterface =
                unsafe { std::mem::transmute(get_mm_if) };
            let _ = f(gs, &mut out);
            iface_obj = out.obj;
            iface_ptr = out.iface;
            if iface_ptr > 0x10000 {
                let ivt = super::read_u64(iface_ptr) as usize;
                if ivt > 0x10000 {
                    let can_show_fn = super::read_u64(ivt + 0xe0) as usize;
                    if can_show_fn > game && can_show_fn - game < 0x1200_0000 {
                        let cf: extern "C" fn(usize) -> u8 = unsafe { std::mem::transmute(can_show_fn) };
                        can_show = cf(iface_ptr) as i32;
                    }
                    let get_mat_fn = super::read_u64(ivt + 0x20) as usize;
                    if get_mat_fn > game && get_mat_fn - game < 0x1200_0000 {
                        let mf: extern "C" fn(usize) -> usize = unsafe { std::mem::transmute(get_mat_fn) };
                        iface_mat = mf(iface_ptr);
                    }
                    let use_fs_fn = super::read_u64(ivt + 0xf8) as usize;
                    if use_fs_fn > game && use_fs_fn - game < 0x1200_0000 {
                        let uf: extern "C" fn(usize) -> u8 = unsafe { std::mem::transmute(use_fs_fn) };
                        use_fs_mat = uf(iface_ptr) as i32;
                    }
                    let get_fs_fn = super::read_u64(ivt + 0x100) as usize;
                    if get_fs_fn > game && get_fs_fn - game < 0x1200_0000 {
                        let ff: extern "C" fn(usize) -> usize = unsafe { std::mem::transmute(get_fs_fn) };
                        fs_mat = ff(iface_ptr);
                    }
                    let get_mask_fn = super::read_u64(ivt + 0xe8) as usize;
                    if get_mask_fn > game && get_mask_fn - game < 0x1200_0000 {
                        let mk: extern "C" fn(usize) -> usize = unsafe { std::mem::transmute(get_mask_fn) };
                        mask_mat = mk(iface_ptr);
                    }
                    let get_size_fn = super::read_u64(ivt + 0x10) as usize;
                    if get_size_fn > game && get_size_fn - game < 0x1200_0000 {
                        let sf: extern "C" fn(usize) -> i32 = unsafe { std::mem::transmute(get_size_fn) };
                        map_size = sf(iface_ptr);
                    }
                    let get_opacity_fn = super::read_u64(ivt + 0xb8) as usize;
                    if get_opacity_fn > game && get_opacity_fn - game < 0x1200_0000 {
                        let of: extern "C" fn(usize, usize) -> f32 = unsafe { std::mem::transmute(get_opacity_fn) };
                        map_opacity = of(iface_ptr, pc);
                    }
                }
            }
            if should_clear_helios_map_fog(iface_obj, map_info) {
                unsafe {
                    let fog = (iface_obj + 0x2d8) as *mut u8;
                    std::ptr::write_volatile(fog, std::ptr::read_volatile(fog) | 1);
                }
            }
        }
    }
    let mi_mat = if map_info > 0x10000 { super::read_u64(map_info + 0x368) as usize } else { 0 };
    let mi_mid = if map_info > 0x10000 { super::read_u64(map_info + 0x488) as usize } else { 0 };
    let mut game_phase = unsafe { std::ptr::read_volatile((gs + 0x1658) as *const u8) };
    // Ensure GamePhase is at least Warmup (1) so SAthenaMapLayer never hides the map when phase==0.
    if game_phase == 0 {
        unsafe { std::ptr::write_volatile((gs + 0x1658) as *mut u8, GAME_PHASE_WARMUP); }
        game_phase = GAME_PHASE_WARMUP;
    }
    let draw_map_cvar = if game > 0x10000 {
        let f: extern "C" fn() -> u8 = unsafe { std::mem::transmute(game + 0x8ec30e8) };
        f()
    } else {
        0
    };
    let is_campaign = if game > 0x10000 {
        let f: extern "C" fn(usize, u8) -> u8 = unsafe { std::mem::transmute(game + 0x12fc47c) };
        f(pc, 0)
    } else {
        0
    };
    if UE5_MAP_DIAG_LOGGED.swap(1, Ordering::Relaxed) == 0 {
        super::log(&format!(
            "modern build: Helios map state map_info={map_info:#x} (mat={mi_mat:#x} mid={mi_mid:#x}) bg={minimap_bg:#x} phase={game_phase} cvar_draw={draw_map_cvar} is_camp={is_campaign} mm_comp={mm_comp:#x} (zoom={mm_zoom_before:.2} inner={mm_inner:#x} flag12a={mm_inner_flag}) iface=(obj={iface_obj:#x}, ptr={iface_ptr:#x}, can_show={can_show}, size={map_size}, opacity={map_opacity:.2}, mat={iface_mat:#x}, use_fs={use_fs_mat}, fs_mat={fs_mat:#x}, mask={mask_mat:#x})"
        ));
    }
}

/// Wrapper for `SAthenaMapZoomer::Tick` (`0xa6a4004`, vtable slot `0xd081868`).
/// When `SAthenaMapZoomer` was constructed before `AFortMiniMapManager` was ready, its child
/// map widget (`[this + 0x368]`) stayed NULL — leaving the `M` Full-Screen Map blank.
/// Re-running `SAthenaMapZoomer::BuildChildWidgets` (`0x20fa91c`) once the match map interface
/// is live constructs the real `SAthenaMapLayer` child so the Helios map renders on `M`!
extern "C" fn ue5_map_zoomer_tick_wrapper(this: usize, geom: usize, cur_time: f64, dt: f32) {
    let orig = UE5_ORIG_MAP_ZOOMER_TICK.load(Ordering::Relaxed);
    let game = GAME.load(Ordering::Relaxed);
    if this > 0x10000 && game > 0x10000 {
        let mut child_before = super::read_u64(this + 0x368) as usize;
        if child_before == 0 {
            let tries = UE5_MAP_ZOOMER_REBUILD_TRIES.load(Ordering::Relaxed);
            if tries < 4 {
                let get_world: extern "C" fn(usize) -> usize =
                    unsafe { std::mem::transmute(game + 0x149fbd8) };
                let world = get_world(this + 0x280);
                let iface = if world > 0x10000 {
                    let get_if: extern "C" fn(usize) -> usize =
                        unsafe { std::mem::transmute(game + 0x11be2dc) };
                    get_if(world)
                } else {
                    0
                };
                let map_size = unsafe { std::ptr::read_volatile((this + 0x330) as *const i32) };
                if map_size <= 0 {
                    unsafe { std::ptr::write_volatile((this + 0x330) as *mut i32, 1024); }
                }
                if world > 0x10000 && iface > 0x10000 {
                    let tries = UE5_MAP_ZOOMER_REBUILD_TRIES.fetch_add(1, Ordering::Relaxed);
                    let build_children: extern "C" fn(usize) =
                        unsafe { std::mem::transmute(game + 0x20fa91c) };
                    build_children(this);
                    let child_after = super::read_u64(this + 0x368) as usize;
                    let gs = UE5_HELIOS_GS.load(Ordering::Relaxed);
                    let gs_a38 = if gs > 0x10000 { super::read_bytes(gs + 0xa38, 1).first().copied().unwrap_or(0) } else { 0 };
                    super::log(&format!(
                        "modern build: SAthenaMapZoomer::Tick try={} this={:#x} world={:#x} iface={:#x} gs_a38={} map_size={} child_before={:#x} -> child_after={:#x}",
                        tries + 1, this, world, iface, gs_a38, map_size, child_before, child_after
                    ));
                    child_before = child_after;
                }
            }
        }
        if child_before > 0x10000 {
            let map_size_now = unsafe { std::ptr::read_volatile((this + 0x330) as *const i32) };
            if map_size_now <= 0 {
                unsafe { std::ptr::write_volatile((this + 0x330) as *mut i32, 1024); }
            }
            let layer_size = unsafe { std::ptr::read_volatile((child_before + 0x250) as *const i32) };
            if layer_size <= 0 {
                unsafe { std::ptr::write_volatile((child_before + 0x250) as *mut i32, 1024); }
            }
            // Safely sync zoom from the controller's minimap component into SAthenaMapLayer (`child + 0x290`)
            // since `0xa6a4053` skips the unguarded zoom write to prevent null-child crashes.
            let pc = UE5_PLAYER_CONTROLLER.load(Ordering::Relaxed);
            if ue5_is_object_alive(pc) {
                let mm_comp = super::read_u64(pc + 0x29e8) as usize;
                if mm_comp > 0x10000 {
                    let zoom = sanitize_helios_map_zoom(unsafe {
                        std::ptr::read_volatile((mm_comp + 0x238) as *const f32)
                    });
                    unsafe {
                        std::ptr::write_volatile((this + 0x378) as *mut f32, zoom);
                        std::ptr::write_volatile((child_before + 0x290) as *mut f32, zoom);
                    }
                }
            }
            static NONNULL_LOGGED: AtomicU32 = AtomicU32::new(0);
            if NONNULL_LOGGED.swap(1, Ordering::Relaxed) == 0 {
                let map_size = unsafe { std::ptr::read_volatile((this + 0x330) as *const i32) };
                let gs = UE5_HELIOS_GS.load(Ordering::Relaxed);
                let gs_a38 = if gs > 0x10000 { super::read_bytes(gs + 0xa38, 1).first().copied().unwrap_or(0) } else { 0 };
                let brush_res = super::read_u64(child_before + 0x320) as usize;
                let mask_res = super::read_u64(child_before + 0x3e0) as usize;
                super::log(&format!(
                    "modern build: SAthenaMapZoomer::Tick active this={:#x} child={:#x} map_size={} layer_size={} gs_a38={} brush={:#x} mask={:#x}",
                    this, child_before, map_size, layer_size, gs_a38, brush_res, mask_res
                ));
            }
        }
    }
    if orig != 0 {
        let f: extern "C" fn(usize, usize, f64, f32) = unsafe { std::mem::transmute(orig) };
        f(this, geom, cur_time, dt);
    }
}

fn ue5_preload_one_skin(id: &'static str, fallback_hero: usize) -> Option<PreloadedBotSkin> {
    let char_def = load_ue5_cosmetic_def(
        id,
        &[
            "/Game/Athena/Items/Cosmetics/Characters",
            "/BRCosmetics/Athena/Items/Cosmetics/Characters",
        ],
    );
    if char_def <= 0x10000 {
        return None;
    }
    let mut hero = super::read_u64(char_def + 0x848) as usize;
    if hero <= 0x10000 {
        hero = fallback_hero;
    }
    let mut parts = [(0u8, 0usize); 7];
    let mut parts_len = 0usize;
    let mut mask = 0u8;
    let push_soft = |arr_ptr: usize, arr_num: usize, parts: &mut [(u8, usize); 7], parts_len: &mut usize, mask: &mut u8| {
        if arr_ptr <= 0x10000 || arr_num == 0 || arr_num > 16 {
            return;
        }
        for i in 0..arr_num {
            if *parts_len >= 7 {
                break;
            }
            let part = ue5_load_soft_asset(arr_ptr + i * 0x20);
            if part <= 0x10000 {
                continue;
            }
            let pt = unsafe { std::ptr::read_volatile((part + 0x4a) as *const u8) };
            if pt < 7 {
                ue5_add_to_root(part);
                parts[*parts_len] = (pt, part);
                *parts_len += 1;
                *mask |= 1u8 << pt;
            }
        }
    };
    ue5_add_to_root(char_def);
    if hero > 0x10000 {
        ue5_add_to_root(hero);
    }
    let bcp_ptr = super::read_u64(char_def + 0x838) as usize;
    let bcp_num = (super::read_u64(char_def + 0x840) & 0xffff_ffff) as usize;
    push_soft(bcp_ptr, bcp_num, &mut parts, &mut parts_len, &mut mask);
    if (mask & 0x02) == 0 && hero > 0x10000 {
        let specs_ptr = super::read_u64(hero + 0x498) as usize;
        let specs_num = (super::read_u64(hero + 0x4a0) & 0xffff_ffff) as usize;
        if specs_ptr > 0x10000 && specs_num > 0 && specs_num <= 8 {
            let spec = ue5_load_soft_asset(specs_ptr);
            if spec > 0x10000 {
                let cp_ptr = super::read_u64(spec + 0x8) as usize;
                let cp_num = (super::read_u64(spec + 0x10) & 0xffff_ffff) as usize;
                push_soft(cp_ptr, cp_num, &mut parts, &mut parts_len, &mut mask);
            }
        }
    }
    if parts_len == 0 {
        return None;
    }
    Some(PreloadedBotSkin { id, char_def, hero, parts, parts_len })
}

/// Preloads all bot skins, Society Boss skins, bot weapons, AIController class, GAS, and bot emotes
/// ONCE inside `ue5_post_spawn_setup` (safe GameThread inside `RestartPlayerAtTransform`) so that
/// spawning bots later during `PeekMessageW` performs ZERO `StaticLoadObject` / `FlushAsyncLoading` calls.
fn ue5_preload_bot_assets() {
    const PLAYER_BOT_SKINS: &[&str] = &[
        "CID_028_Athena_Commando_F",
        "CID_030_Athena_Commando_M_Halloween",
        "CID_035_Athena_Commando_M_Medieval",
        "CID_161_Athena_Commando_M_Drift",
        "CID_315_Athena_Commando_M_TeriyakiFish",
        "CID_767_Athena_Commando_F_BlackKnight",
        "CID_883_Athena_Commando_M_ChOneJonesy",
        "Character_DriftAvatar",
        "Character_GalaxyKnight",
        "Character_SirWolf",
        "Character_RoseDust",
        "Character_SkeleProbe",
    ];
    const BOSS_SKINS: &[(&str, &str)] = &[
        ("Oscar", "Character_BengalBasher_NPC"),
        ("Peter Griffin", "Character_ZebraScramble_NPC"),
        ("Montague", "Character_DiamondHeart_NPC"),
        ("Nisha", "Character_CeremonialGuard_Fencer_NPC"),
        ("Valeria", "Character_MadameMoth_NPC"),
    ];
    const BOT_EMOTES: &[&str] = &[
        "EID_Hoppin",
        "EID_Worm",
        "EID_Floss",
        "EID_TakeTheL",
        "EID_RideThePony_Athena",
        "EID_DanceMoves",
        "EID_BoogieDown",
    ];
    if UE5_BOT_AI_CLASS.load(Ordering::Relaxed) <= 0x10000 {
        let ai = static_load_ue5_object("/Script/AIModule.AIController");
        if ai > 0x10000 { ue5_add_to_root(ai); UE5_BOT_AI_CLASS.store(ai, Ordering::Relaxed); }
    }
    if UE5_BOT_AR_DEF.load(Ordering::Relaxed) <= 0x10000 {
        let ar = static_load_ue5_object("/Game/Athena/Items/Weapons/WID_Assault_Auto_Athena_R_Ore_T03.WID_Assault_Auto_Athena_R_Ore_T03");
        if ar > 0x10000 { ue5_add_to_root(ar); UE5_BOT_AR_DEF.store(ar, Ordering::Relaxed); }
    }
    if UE5_BOT_SG_DEF.load(Ordering::Relaxed) <= 0x10000 {
        let sg = static_load_ue5_object("/Game/Athena/Items/Weapons/WID_Shotgun_Standard_Athena_UC_Ore_T03.WID_Shotgun_Standard_Athena_UC_Ore_T03");
        if sg > 0x10000 { ue5_add_to_root(sg); UE5_BOT_SG_DEF.store(sg, Ordering::Relaxed); }
    }
    if UE5_BOT_SMG_DEF.load(Ordering::Relaxed) <= 0x10000 {
        let path = loot_weapon_path("PaprikaSMG_DPS/WID_SMG_Paprika_DPS_Athena", "R");
        if ue5_load_loot_asset(&path) {
            if let Some(asset) = loot_asset(&path) {
                UE5_BOT_SMG_DEF.store(asset.def, Ordering::Relaxed);
            }
        }
    }
    // Preload and root the weapon Blueprint actor classes and Battle Bus class too so `EquipWeaponDefinition`
    // and bus boarding never trigger `FlushAsyncLoading` inside `PeekMessageW` and GC never evicts them!
    for bp_path in [
        "/Game/Weapons/FORT_Rifles/Blueprints/Assault/B_Assault_Auto_Athena.B_Assault_Auto_Athena_C",
        "/Game/Weapons/FORT_Shotguns/Blueprints/B_Shotgun_Standard_Athena.B_Shotgun_Standard_Athena_C",
        "/Game/Weapons/FORT_Shotguns/Blueprints/B_Shotgun_Generic.B_Shotgun_Generic_C",
        "/Game/Athena/Aircraft/Skins/B_BattleBus_Winter_2023.B_BattleBus_Winter_2023_C",
    ] {
        let bp = static_load_ue5_object(bp_path);
        if bp > 0x10000 { ue5_add_to_root(bp); }
    }
    if UE5_BOT_GAS_DEF.load(Ordering::Relaxed) <= 0x10000 {
        let gas = static_load_ue5_object("/Game/Abilities/Player/Generic/Traits/DefaultPlayer/GAS_AthenaPlayer.GAS_AthenaPlayer");
        if gas > 0x10000 { ue5_add_to_root(gas); UE5_BOT_GAS_DEF.store(gas, Ordering::Relaxed); }
    }
    if UE5_GAB_EMOTE_CLS.load(Ordering::Relaxed) <= 0x10000 {
        let gab = static_load_ue5_object("/Game/Abilities/Emotes/GAB_Emote_Generic.GAB_Emote_Generic_C");
        if gab > 0x10000 { ue5_add_to_root(gab); UE5_GAB_EMOTE_CLS.store(gab, Ordering::Relaxed); }
    }
    let mut fallback_hero = UE5_BOT_FALLBACK_HERO.load(Ordering::Relaxed);
    if fallback_hero <= 0x10000 {
        fallback_hero = static_load_ue5_object("/Game/Athena/Heroes/HID_001_Athena_Commando_F.HID_001_Athena_Commando_F");
        if fallback_hero > 0x10000 { ue5_add_to_root(fallback_hero); UE5_BOT_FALLBACK_HERO.store(fallback_hero, Ordering::Relaxed); }
    }
    let mut skins_loaded = 0usize;
    if let Ok(mut vec) = UE5_PRELOADED_BOT_SKINS.lock() {
        if vec.is_empty() {
            for &id in PLAYER_BOT_SKINS {
                if let Some(skin) = ue5_preload_one_skin(id, fallback_hero) {
                    vec.push(skin);
                }
            }
        }
        skins_loaded = vec.len();
    }
    if let Ok(mut fncs) = UE5_PRELOADED_FNCS_SKIN.lock() {
        if fncs.is_none() {
            *fncs = ue5_preload_one_skin("Character_JonesyOrangeFNCS", fallback_hero);
        }
    }
    let mut bosses_loaded = 0usize;
    if let Ok(mut bvec) = UE5_PRELOADED_BOSS_SKINS.lock() {
        if bvec.is_empty() {
            for &(boss, id) in BOSS_SKINS {
                if let Some(skin) = ue5_preload_one_skin(id, fallback_hero) {
                    bvec.push((boss, skin));
                }
            }
        }
        bosses_loaded = bvec.len();
    }
    let mut emotes_loaded = 0usize;
    let mut loaded_names: Vec<&'static str> = Vec::new();
    if let Ok(mut evec) = UE5_PRELOADED_BOT_EMOTES.lock() {
        if evec.is_empty() {
            for &eid in BOT_EMOTES {
                let prefixes: &[&str] = if eid.eq_ignore_ascii_case("EID_DanceMoves") {
                    &[
                        "/Game/Athena/Items/Cosmetics/Dances",
                        "/BRCosmetics/Athena/Items/Cosmetics/Dances",
                    ]
                } else {
                    &[
                        "/BRCosmetics/Athena/Items/Cosmetics/Dances",
                        "/Game/Athena/Items/Cosmetics/Dances",
                    ]
                };
                let def = load_ue5_cosmetic_def(eid, prefixes);
                if def > 0x10000 {
                    ue5_add_to_root(def);
                    evec.push((eid, def));
                }
            }
        }
        emotes_loaded = evec.len();
        loaded_names = evec.iter().map(|(id, _)| *id).collect();
    }
    super::log(&format!(
        "modern build: preloaded {skins_loaded} bot skins, {bosses_loaded} boss skins, {emotes_loaded} bot emotes {loaded_names:?} (zero PeekMessageW StaticLoadObject)"
    ));
}

/// Applies a preloaded real 28.01 Fortnite skin (`UAthenaCharacterItemDefinition` + `BaseCharacterParts` + `HeroDefinition`)
/// to a bot or Society Boss pawn using ONLY cached pointers (zero `StaticLoadObject` / `FlushAsyncLoading` inside `PeekMessageW`).
fn ue5_apply_bot_hero_skin(
    pawn: usize,
    ps: usize,
    skin_idx: usize,
    tier: BotTier,
    boss_name: Option<&str>,
) -> u32 {
    if ps <= 0x10000 || pawn <= 0x10000 {
        return 0;
    }
    let mut chosen: Option<PreloadedBotSkin> = None;
    if let Some(bname) = boss_name {
        if let Ok(bvec) = UE5_PRELOADED_BOSS_SKINS.lock() {
            chosen = bvec.iter().find(|(n, _)| *n == bname).map(|(_, s)| *s);
        }
    }
    if chosen.is_none() && matches!(tier, BotTier::FncPro | BotTier::Phantom) {
        if let Ok(fncs) = UE5_PRELOADED_FNCS_SKIN.lock() {
            chosen = *fncs;
        }
    }
    if chosen.is_none() {
        if let Ok(vec) = UE5_PRELOADED_BOT_SKINS.lock() {
            if !vec.is_empty() {
                chosen = Some(vec[skin_idx % vec.len()]);
            }
        }
    }
    let Some(skin) = chosen else {
        return 0;
    };
    if skin.char_def > 0x10000 && ue5_is_object_alive(skin.char_def) {
        for loadout_base in [pawn + 0x2dd8, pawn + 0x2f48, pawn + 0x3138] {
            unsafe {
                std::ptr::write_volatile((loadout_base + 0x48) as *mut usize, skin.char_def);
            }
        }
    }
    let hero_alive = skin.hero > 0x10000 && ue5_is_object_alive(skin.hero);
    if hero_alive {
        unsafe { std::ptr::write_volatile((ps + 0x408) as *mut usize, skin.hero); }
    }
    let pawn_vt = super::read_u64(pawn) as usize;
    let choose_part_fn = if pawn_vt > 0x10000 { super::read_u64(pawn_vt + 0x11a8) as usize } else { 0 };
    unsafe {
        for pt in 0..7usize {
            std::ptr::write_volatile((ps + 0x5a8 + pt * 8) as *mut usize, 0);
            std::ptr::write_volatile((ps + 0x630 + pt * 8) as *mut usize, 0);
        }
        std::ptr::write_volatile((ps + 0x5a0) as *mut u8, 0);
    }
    let mut loaded = 0u32;
    for &(pt_u8, part) in &skin.parts[..skin.parts_len] {
        let pt = pt_u8 as usize;
        if part <= 0x10000 || pt >= 7 || !ue5_is_object_alive(part) {
            continue;
        }
        unsafe {
            std::ptr::write_volatile((ps + 0x5a8 + pt * 8) as *mut usize, part);
            std::ptr::write_volatile((ps + 0x630 + pt * 8) as *mut usize, part);
            let flags = (ps + 0x5a0) as *mut u8;
            std::ptr::write_volatile(flags, std::ptr::read_volatile(flags) | (1u8 << pt));
        }
        if choose_part_fn > 0x10000 {
            let choose: extern "C" fn(usize, u8, usize) = unsafe { std::mem::transmute(choose_part_fn) };
            choose(pawn, pt_u8, part);
        }
        loaded += 1;
    }
    let on_rep_hero = UE5_ON_REP_HERO_TYPE.load(Ordering::Relaxed);
    if on_rep_hero != 0 && hero_alive {
        let f: extern "C" fn(usize) = unsafe { std::mem::transmute(on_rep_hero) };
        f(ps);
    }
    let on_rep_cd = UE5_ON_REP_CHAR_DATA.load(Ordering::Relaxed);
    if on_rep_cd != 0 {
        let f: extern "C" fn(usize) = unsafe { std::mem::transmute(on_rep_cd) };
        f(ps);
    }
    let vis = UE5_UPDATE_CHAR_PARTS_VIS.load(Ordering::Relaxed);
    if vis != 0 {
        let f: extern "C" fn(usize) = unsafe { std::mem::transmute(vis) };
        f(ps);
    }
    if skin_idx == 0 {
        super::log(&format!(
            "modern build: bot[0] skin='{}' parts={loaded} char={:#x} hero={:#x}",
            skin.id, skin.char_def, skin.hero
        ));
    }
    loaded
}

const HELIOS_BOT_NAMES: &[&str] = &[
    "FrostyPeely42", "ShadowLlama", "CrispyBoi99", "TacoNinja", "TurboJonesy",
    "GlacierWolf", "MistyRaven", "PixelDrift", "SnowyKnight", "BlizzardFox",
    "ArcticSpark", "MintyClaw", "CloudSweat", "ZeroPulse", "SlurpKing",
    "ChugChugger", "CrankMaster", "TiltedPro", "LootGoblin", "StormRunner",
    "BusDriverFan", "SkyBaseKid", "PolarPanda", "IceBreaker", "WinterVibe",
    "GingerSnap", "CobaltCat", "NovaHawk", "NeonViper", "DriftLord",
    "RiftWalker", "ApexTomato",
];
static UE5_PS_NAME_OFFSET: AtomicUsize = AtomicUsize::new(0);

fn ue5_detect_ps_name_offset(player_ps: usize) -> usize {
    let cached = UE5_PS_NAME_OFFSET.load(Ordering::Relaxed);
    if cached != 0 {
        return cached;
    }
    if player_ps <= 0x10000 {
        return 0;
    }
    let wanted = UE5_EQUIPPED_LOADOUT
        .lock()
        .ok()
        .and_then(|slot| slot.as_ref().map(|eq| eq.display_name.clone()))
        .unwrap_or_default();
    if wanted.is_empty() {
        return 0;
    }
    for off in (0x200..0x900).step_by(8) {
        let Some((_, _, chars)) = ue5_read_fstring_utf16(player_ps + off) else { continue };
        let current: String = chars
            .iter()
            .copied()
            .filter(|c| *c != 0)
            .map(|c| char::from_u32(c as u32).unwrap_or('?'))
            .collect();
        if current.eq_ignore_ascii_case(&wanted) {
            UE5_PS_NAME_OFFSET.store(off, Ordering::Relaxed);
            super::log(&format!("modern build: detected PlayerNamePrivate offset {off:#x} (matched {wanted})"));
            return off;
        }
    }
    0
}

fn ue5_set_bot_display_name(player_ps: usize, bot_ps: usize, skin_idx: usize, boss_name: Option<&str>) {
    let off = ue5_detect_ps_name_offset(player_ps);
    let module = SETTING_REGISTRY_MODULE.load(Ordering::Relaxed);
    let from_wide = ue5_code_at(UE5_FSTRING_FROM_WIDE_RVA, UE5_FSTRING_FROM_WIDE_CODE);
    if off == 0 || module == 0 || from_wide == 0 || bot_ps <= 0x10000 {
        return;
    }
    let bot_name = boss_name.unwrap_or(HELIOS_BOT_NAMES[skin_idx % HELIOS_BOT_NAMES.len()]);
    let fstr_ctor: extern "C" fn(*mut [u64; 2], *const u16) -> *mut [u64; 2] =
        unsafe { std::mem::transmute(from_wide) };
    let fstr_dtor: extern "C" fn(*mut [u64; 2]) =
        unsafe { std::mem::transmute(module + FSTRING_DTOR_RVA) };
    unsafe {
        let field = (bot_ps + off) as *mut [u64; 2];
        fstr_dtor(field);
        let wide = super::wide(bot_name);
        fstr_ctor(field, wide.as_ptr());
    }
}

/// Spawns one live Helios AI bot or Society Boss NPC actor (Pawn + AIController + PlayerState + GAS + health/shield + skin + weapon).
#[allow(clippy::too_many_arguments)]
fn ue5_spawn_single_helios_bot(
    pc: usize,
    player_pawn: usize,
    ploc: [f64; 3],
    angle: f64,
    radius: f64,
    team: u8,
    skin_idx: usize,
    tier: BotTier,
    stagger_idx: usize,
    boss_spec: Option<(&'static str, &'static str, BossDifficulty, BotWeapon)>,
) -> Option<HeliosBot> {
    let begin_spawn = UE5_BEGIN_DEFERRED_SPAWN.load(Ordering::Relaxed);
    let finish_spawn = UE5_FINISH_SPAWNING_ACTOR.load(Ordering::Relaxed);
    let possess_addr = UE5_POSSESS.load(Ordering::Relaxed);
    if begin_spawn == 0 || finish_spawn == 0 || possess_addr == 0 {
        return None;
    }
    let pawn_cls = super::read_u64(player_pawn + 0x10) as usize;
    let player_ps = super::read_u64(pc + 0x298) as usize;
    let ps_cls = if player_ps > 0x10000 { super::read_u64(player_ps + 0x10) as usize } else { 0 };
    let ai_cls = UE5_BOT_AI_CLASS.load(Ordering::Relaxed);
    if pawn_cls <= 0x10000 || ps_cls <= 0x10000 || ai_cls <= 0x10000 {
        return None;
    }
    let ar_def = UE5_BOT_AR_DEF.load(Ordering::Relaxed);
    let sg_def = UE5_BOT_SG_DEF.load(Ordering::Relaxed);
    let gas = UE5_BOT_GAS_DEF.load(Ordering::Relaxed);
    let give_ab = UE5_K2_GIVE_ABILITY.load(Ordering::Relaxed);
    let set_health_addr = UE5_SET_HEALTH.load(Ordering::Relaxed);
    let set_shield_addr = UE5_SET_SHIELD.load(Ordering::Relaxed);

    let begin_fn: extern "C" fn(usize, *const usize, *const FTransformBuild, u8, usize, u8) -> usize =
        unsafe { std::mem::transmute(begin_spawn) };
    let finish_fn: extern "C" fn(usize, *const FTransformBuild, u8) -> usize =
        unsafe { std::mem::transmute(finish_spawn) };
    let possess_fn: extern "C" fn(usize, usize) = unsafe { std::mem::transmute(possess_addr) };

    let bx = ploc[0] + angle.cos() * radius;
    let by = ploc[1] + angle.sin() * radius;
    let bz = helios_bot_spawn_height(bx, by, ploc[2], boss_spec.is_some());
    let face_yaw = (ploc[1] - by).atan2(ploc[0] - bx) * 0.5;
    let xform = FTransformBuild {
        rot: [0.0, 0.0, face_yaw.sin(), face_yaw.cos()],
        trans: [bx, by, bz, 0.0],
        scale: [1.0, 1.0, 1.0, 0.0],
    };
    let raw_pawn = begin_fn(pc, &pawn_cls, &xform, 1, 0, 0);
    if raw_pawn <= 0x10000 {
        return None;
    }
    unsafe { std::ptr::write_volatile((raw_pawn + 0x14c) as *mut u8, 3); }
    let bot_pawn = finish_fn(raw_pawn, &xform, 0);
    if bot_pawn <= 0x10000 {
        return None;
    }
    let raw_ctrl = begin_fn(pc, &ai_cls, &xform, 1, 0, 0);
    if raw_ctrl <= 0x10000 {
        return None;
    }
    unsafe { std::ptr::write_volatile((raw_ctrl + 0x14c) as *mut u8, 3); }
    let bot_ctrl = finish_fn(raw_ctrl, &xform, 0);
    if bot_ctrl <= 0x10000 {
        return None;
    }
    let mut bot_ps = super::read_u64(bot_ctrl + 0x298) as usize;
    if bot_ps <= 0x10000 {
        let raw_ps = begin_fn(pc, &ps_cls, &xform, 1, bot_ctrl, 0);
        if raw_ps > 0x10000 {
            unsafe {
                std::ptr::write_volatile((raw_ps + 0x140) as *mut usize, bot_ctrl);
                std::ptr::write_volatile((raw_ps + 0x14c) as *mut u8, 3);
            }
            bot_ps = finish_fn(raw_ps, &xform, 0);
            if bot_ps > 0x10000 {
                unsafe { std::ptr::write_volatile((bot_ctrl + 0x298) as *mut usize, bot_ps); }
            }
        }
    }
    if bot_ps > 0x10000 {
        unsafe {
            let ps_bits = (bot_ps + 0x3c0) as *mut u32;
            std::ptr::write_volatile(ps_bits, std::ptr::read_volatile(ps_bits) | 0x20);
            std::ptr::write_volatile((bot_ps + 0x10e0) as *mut u8, team);
            std::ptr::write_volatile((bot_ps + 0x124c) as *mut u8, team);
        }
        ue5_set_bot_display_name(player_ps, bot_ps, skin_idx, boss_spec.map(|b| b.0));
    }
    possess_fn(bot_ctrl, bot_pawn);
    unsafe {
        std::ptr::write_volatile((bot_pawn + 0x14c) as *mut u8, 3);
        if bot_ps > 0x10000 {
            let asc = super::read_u64(bot_ps + 0xa18) as usize;
            if asc > 0x10000 {
                if super::read_u64(bot_pawn + 0x1380) == 0 {
                    std::ptr::write_volatile((bot_pawn + 0x1380) as *mut usize, asc);
                }
                if give_ab != 0 && gas > 0x10000 {
                    let ab_ptr = super::read_u64(gas + 0x38) as usize;
                    let ab_num = (super::read_u64(gas + 0x40) & 0xffff_ffff) as usize;
                    if ab_ptr > 0x10000 && ab_num <= 128 {
                        let give: extern "C" fn(usize, *mut i32, *const usize, i32, i32) -> *mut i32 =
                            std::mem::transmute(give_ab);
                        for i in 0..ab_num {
                            let cls = super::read_u64(ab_ptr + i * 8) as usize;
                            if cls > 0x10000 {
                                let mut handle = 0i32;
                                give(asc, &mut handle, &cls, -1, 1);
                            }
                        }
                    }
                }
            }
        }
    }
    let untouched_max = ue5_max_health(bot_pawn);
    ue5_copy_combat_stats(player_pawn, bot_pawn);
    ue5_set_movement_mode(bot_pawn, MOVE_WALKING);
    if stagger_idx == 0 {
        super::log(&format!(
            "modern build: bot max health {untouched_max:.0} -> {:.0}; {}",
            ue5_max_health(bot_pawn),
            ue5_describe_bot_movement(bot_pawn)
        ));
    }
    if set_health_addr != 0 {
        let sh: extern "C" fn(usize, f32) = unsafe { std::mem::transmute(set_health_addr) };
        sh(bot_pawn, 100.0);
    }
    let shield = match boss_spec {
        Some((_, _, bdiff, _)) => bdiff.starting_shield(),
        None => tier.starting_shield(),
    };
    if shield > 0.0 && set_shield_addr != 0 {
        let ss: extern "C" fn(usize, f32) = unsafe { std::mem::transmute(set_shield_addr) };
        ss(bot_pawn, shield);
    }
    let _ = ue5_apply_bot_hero_skin(bot_pawn, bot_ps, skin_idx, tier, boss_spec.map(|b| b.0));
    let weapon = boss_spec.map(|(_, _, _, w)| w).unwrap_or_else(|| BotWeapon::for_slot(skin_idx));
    let mythic = boss_spec.and_then(|spec| ue5_boss_weapon(spec.0));
    let smg_def = UE5_BOT_SMG_DEF.load(Ordering::Relaxed);
    let wdef = match weapon {
        _ if mythic.is_some() => mythic.unwrap_or(0),
        _ if UE5_WARMUP_STAGE.load(Ordering::Relaxed) == HELIOS_STAGE_STARTER => ue5_warmup_weapon(),
        BotWeapon::Shotgun if sg_def > 0x10000 => sg_def,
        BotWeapon::Smg if smg_def > 0x10000 => smg_def,
        _ if ar_def > 0x10000 => ar_def,
        _ => sg_def,
    };
    if wdef > 0x10000 {
        let _ = ue5_equip_weapon(bot_pawn, wdef, Ue5Guid([0x2801_b000 + skin_idx as u32, 1, 1, 1]));
    }
    let spawn_t = super::now_ms() as u64;
    let personality = if boss_spec.is_some() {
        BotPersonality::Aggressive
    } else {
        BotPersonality::for_slot(skin_idx, tier)
    };
    let boss = boss_spec.map(|(name, poi, bdiff, _)| {
        let reserve = bdiff.armor_reserve();
        BossNpcState {
            name,
            poi,
            poi_home: [bx, by],
            last_hp: 100.0,
            last_hurt_ms: spawn_t,
            last_regen_ms: spawn_t,
            armor_reserve: reserve,
            max_armor_reserve: reserve,
            max_shield: shield,
            visual_shield: shield,
            shield_phase_done: false,
            shield_phase_until_ms: 0,
            regen_per_sec: bdiff.shield_regen_per_sec(),
            regen_logged: false,
        }
    });
    Some(HeliosBot {
        _ctrl: bot_ctrl,
        roam_home: [bx, by],
        pawn: bot_pawn,
        ps: bot_ps,
        team,
        tier,
        personality,
        weapon,
        boss,
        alive: true,
        firing: false,
        weapon_rearmed: false,
        spawned_ms: spawn_t,
        last_fire_ms: spawn_t + (stagger_idx as u64) * 350,
        last_hp: 100.0,
        last_shield: 0.0,
        last_hurt_ms: spawn_t,
        last_emote_ms: spawn_t + (stagger_idx as u64) * 650,
        emoting_until_ms: 0,
        last_build_ms: spawn_t,
        walls_built: 0,
        last_heal_ms: spawn_t,
        last_jump_ms: spawn_t,
        next_strafe_flip_ms: spawn_t + 1_300 + ((stagger_idx as u64) * 290) % 1_400,
        roam_waypoint: [
            bx + (((stagger_idx as f64) * 2.1).cos() * 1_600.0),
            by + (((stagger_idx as f64) * 2.1).sin() * 1_600.0),
        ],
        last_pos: [bx, by, bz],
        strafe_sign: if skin_idx % 2 == 0 { 1.0 } else { -1.0 },
        remote_id: 0,
        vps_bot_id: 0,
    })
}

/// Spawns live AI bots on `Helios_Terrain` to fill a 100-player match (default 99 bots: 12 active around the player + 87 reserve).
/// Public online reads the VPS Mixed roster. Native pawns still spawn in the helper because 28.01 has no bot replication yet.
/// Offline and private hosts read `%APPDATA%\Retrora\bots.json` supporting all 6 tiers.
/// Local/private only: set `RETRORA_2801_BOTS=0` to disable bots or use a custom count.
fn ue5_spawn_helios_bots(gs: usize, pc: usize, player_pawn: usize) {
    if helios_creative_active() {
        return;
    }
    let stage_now = UE5_WARMUP_STAGE.load(Ordering::Relaxed);
    if stage_now == HELIOS_STAGE_BUS || stage_now == HELIOS_STAGE_DROP {
        return;
    }
    if stage_now != HELIOS_STAGE_STARTER && UE5_MATCH_BOTS_SPAWNED.load(Ordering::Relaxed) != 0 {
        return;
    }
    if UE5_BOTS_SPAWNED_FOR.load(Ordering::Relaxed) == player_pawn {
        return;
    }
    let player_root = super::read_u64(player_pawn + 0x198) as usize;
    if player_root <= 0x10000 {
        UE5_HUD_SYNC_AT_MS.store(super::now_ms().saturating_add(500), Ordering::Relaxed);
        return;
    }
    if UE5_BOTS_SPAWNED_FOR.swap(player_pawn, Ordering::Relaxed) == player_pawn {
        return;
    }
    let ploc = unsafe { std::ptr::read_volatile((player_root + 0x250) as *const [f64; 3]) };
    let stage = UE5_WARMUP_STAGE.load(Ordering::Relaxed);
    let warmup_mode = stage == HELIOS_STAGE_STARTER;
    let plan = resolve_current_helios_bot_plan();
    let desired_bots = plan.count as i32;
    let total_players = 1 + desired_bots;
    ue5_sync_helios_match_hud(gs, total_players, total_players, desired_bots);
    ue5_init_helios_map(gs, pc);
    if helios_prematch_stage(stage) && !warmup_mode {
        if let Ok(mut st) = UE5_BOTS_STATE.lock() {
            *st = HeliosBotsState::without_bots(true, super::now_ms() as u64, ploc);
        }
        return;
    }
    if desired_bots == 0 {
        if let Ok(mut st) = UE5_BOTS_STATE.lock() {
            *st = HeliosBotsState::without_bots(warmup_mode, super::now_ms() as u64, ploc);
        }
        super::log(&format!(
            "modern build: bot fill disabled on Helios_Terrain [{} {}] -> total_players=1 (0 bots)",
            if plan.online { "ONLINE" } else { "OFFLINE" },
            plan.mode.label()
        ));
        return;
    }
    let pq = unsafe { std::ptr::read_volatile((player_root + 0x230) as *const [f64; 4]) };
    let forward_yaw = (2.0 * (pq[3] * pq[2] + pq[0] * pq[1])).atan2(1.0 - 2.0 * (pq[1] * pq[1] + pq[2] * pq[2]));

    if warmup_mode {
        let warmup_count = plan.count.min(8);
        let mut spawned_bots = Vec::with_capacity(warmup_count);
        for (idx, start) in helios_nearest_starts(ploc, warmup_count).into_iter().enumerate() {
            if let Some(bot) = ue5_spawn_single_helios_bot(pc, player_pawn, start, 0.0, 0.0, HELIOS_WARMUP_FIRST_TEAM + idx as u8, idx, BotTier::Easy, idx, None) {
                spawned_bots.push(bot);
            }
        }
        let now_u64 = super::now_ms() as u64;
        if let Ok(mut st) = UE5_BOTS_STATE.lock() {
            *st = HeliosBotsState::new();
            st.warmup_mode = true;
            st.match_start_ms = now_u64;
            st.total_players = total_players;
            st.players_left = total_players;
            st.bots = spawned_bots;
        }
        super::log(&format!(
            "modern build: Starter Island warmup active at ({:.0},{:.0},{:.0}) -> {} warmup bots roaming (damage disabled until Battle Bus drop)",
            ploc[0], ploc[1], ploc[2], warmup_count
        ));
        return;
    }

    // Cleanly destroy any leftover Starter Island warmup bots before spawning Main Island bots
    // so no orphaned warmup pawns remain in unloaded World Partition cells after Battle Bus drop.
    let stale_warmup_actors: Vec<usize> = UE5_BOTS_STATE
        .lock()
        .ok()
        .map(|mut st| {
            if st.warmup_mode {
                st.bots.drain(..).flat_map(|b| [b.pawn, b._ctrl, b.ps]).collect()
            } else {
                Vec::new()
            }
        })
        .unwrap_or_default();
    for actor in stale_warmup_actors {
        if actor > 0x10000 && ue5_is_object_alive(actor) {
            let vt = super::read_u64(actor) as usize;
            let destroy_fn = if vt > 0x10000 { super::read_u64(vt + 0x360) as usize } else { 0 };
            if destroy_fn > 0x10000 {
                let f: extern "C" fn(usize) = unsafe { std::mem::transmute(destroy_fn) };
                f(actor);
            }
        }
    }

    UE5_MATCH_BOTS_SPAWNED.store(1, Ordering::Relaxed);
    let seed = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos() as u64)
        .unwrap_or(0x2801)
        ^ ((super::now_ms() as u64).wrapping_mul(0x9E37_79B9_7F4A_7C15));
    let vps_feed = helios_vps_feed_now();
    let vps_hosted = vps_feed.is_some();
    if let Some(feed) = &vps_feed {
        super::log(&format!(
            "modern build: online match hosted by VPS match={} alive={}; bots run on the server and pawns mirror its feed",
            feed.match_id,
            feed.alive
        ));
    } else if plan.online {
        super::log("modern build: online plan but no VPS bot feed yet; local bot fill spawned as fallback");
    }
    let (mut all_tiers, roster_seed) = if plan.online {
        fetch_public_vps_bot_tiers().unwrap_or_else(|| (build_helios_bot_tiers(plan.count, plan.mode, seed), seed))
    } else {
        (build_helios_bot_tiers(plan.count, plan.mode, seed), seed)
    };
    if plan.online && plan.mode == BotDifficultyMode::Mixed {
        let mix = if roster_seed != 0 { roster_seed } else { seed };
        helios_apply_phantom_tiers(&mut all_tiers, mix);
    }
    if all_tiers.len() > plan.count {
        all_tiers.truncate(plan.count);
    }
    let (mut c_easy, mut c_mid, mut c_npro, mut c_hard, mut c_fnc) = (0usize, 0usize, 0usize, 0usize, 0usize);
    for &t in &all_tiers {
        match t {
            BotTier::Easy => c_easy += 1,
            BotTier::Mid | BotTier::Phantom => c_mid += 1,
            BotTier::NormalPro => c_npro += 1,
            BotTier::Hard => c_hard += 1,
            BotTier::FncPro => c_fnc += 1,
        }
    }

    let active_count = if vps_hosted { 0 } else { plan.count.min(12) };
    let active_tiers: Vec<BotTier> = all_tiers.drain(..active_count).collect();
    let is_rumble = helios_team_rumble_active();
    let mut spawned_bots = Vec::with_capacity(active_count);
    let mut next_team = 4u8;
    let mut next_skin = 0usize;
    for (idx, tier) in active_tiers.into_iter().enumerate() {
        // Spread bots naturally across varied distances & angles (instead of a tight robotic ring)
        // so encounters feel organic across nearby POIs and cover.
        let h = helios_splitmix64(seed ^ (idx as u64).wrapping_mul(0x517c_c1b7_2722_0a95));
        let jitter_ang = ((h & 0xffff) as f64 / 65535.0 - 0.5) * 0.55;
        let jitter_rad = (((h >> 16) & 0xffff) as f64 / 65535.0) * 1_450.0;
        let (angle, radius) = match idx {
            0 => (forward_yaw + jitter_ang * 0.6, 1_550.0 + jitter_rad * 0.4),
            1 => (forward_yaw - 0.55 + jitter_ang, 1_900.0 + jitter_rad * 0.6),
            2 => (forward_yaw + 0.55 + jitter_ang, 2_050.0 + jitter_rad * 0.6),
            _ => {
                let frac = (idx - 3) as f64 / (active_count.saturating_sub(3).max(1)) as f64;
                (
                    forward_yaw + 0.75 + frac * (std::f64::consts::TAU - 1.5) + jitter_ang * 0.4,
                    2_200.0 + ((idx % 4) as f64) * 650.0 + jitter_rad * 0.5,
                )
            }
        };
        let bot_team = if is_rumble {
            if idx % 2 == 0 { 3 } else { 4 }
        } else {
            next_team
        };
        if let Some(bot) = ue5_spawn_single_helios_bot(pc, player_pawn, ploc, angle, radius, bot_team, next_skin, tier, idx, None) {
            spawned_bots.push(bot);
            if !is_rumble {
                next_team = next_team.wrapping_add(1).max(4);
            }
            next_skin += 1;
        } else {
            all_tiers.push(tier);
        }
    }
    let spawned_player_bots = spawned_bots.len();
    let reserve = all_tiers.len() as i32;
    let now_u64 = super::now_ms() as u64;
    let match_id = format!("helios-{:016x}", helios_splitmix64(seed ^ now_u64));
    let storm_center = vps_feed.as_ref().and_then(|f| f.storm).map(|s| s.center).unwrap_or_else(|| helios_storm_center(ploc));
    if let Ok(mut st) = UE5_BOTS_STATE.lock() {
        st.warmup_mode = false;
        st.match_id = match_id.clone();
        st.match_start_ms = now_u64;
        st.storm_center = storm_center;
        st.storm_phase = 0;
        st.last_storm_tick_ms = now_u64;
        st.total_players = total_players;
        st.players_left = 1 + spawned_player_bots as i32 + reserve;
        st.player_kills = 0;
        st.team_ally_score = 0;
        st.team_enemy_score = 0;
        st.player_medallions = 0;
        st.boss_loot = BossLootLedger::new();
        st.player_medallion_shield = 0.0;
        st.player_overshield = if helios_zero_build_active() || helios_blitz_active() { 50.0 } else { 0.0 };
        super::retrora_settings::set_in_match(true);
        st.last_player_hp = 100.0;
        st.last_player_hurt_ms = now_u64;
        st.last_medallion_regen_ms = now_u64;
        st.last_overshield_regen_ms = now_u64;
        st.player_eliminated = false;
        UE5_PLAYER_ELIMINATED.store(0, Ordering::Relaxed);
        st.report_sent = false;
        st.victory_triggered = false;
        st.bots_reserve = if vps_hosted { 0 } else { reserve };
        st.vps_hosted = vps_hosted;
        st.next_team_id = next_team;
        st.next_skin_idx = next_skin;
        st.last_island_elim_ms = now_u64;
        st.last_reinforce_ms = now_u64;
        st.reserve_tiers = if vps_hosted { Vec::new() } else { all_tiers };
        st.pending_bosses = if vps_hosted { Vec::new() } else { (0..SOCIETY_BOSSES_CH5S1.len()).collect() };
        st.bots = spawned_bots;
    }
    super::log(&format!(
        "modern build: bot fill active on Helios_Terrain [{} {}] match={match_id} -> total_players={total_players} (1 player + {desired_bots} bots: easy={c_easy} mid={c_mid} normal_pro={c_npro} hard={c_hard} fnc_pro={c_fnc}; {spawned_player_bots} spawned nearby, {reserve} island reserve; society bosses wait at their locations, boss_diff={} [Oscar, Peter Griffin, Montague, Nisha, Valeria]; storm center=({:.0},{:.0}))",
        if plan.online { "ONLINE" } else { "OFFLINE" },
        plan.mode.label(),
        plan.boss_difficulty.label(),
        storm_center[0],
        storm_center[1]
    ));
    ue5_seat_helios_fill_teammates(pc, player_pawn, ploc, forward_yaw, next_skin);
}

fn ue5_seat_helios_fill_teammates(pc: usize, player_pawn: usize, ploc: [f64; 3], forward_yaw: f64, skin_base: usize) {
    let playlist = helios_current_playlist();
    let squad_size = helios_playlist_squad_size(&playlist);
    let fill = helios_squad_fill_enabled();
    if squad_size <= 1 {
        super::log("modern build: solo playlist; no teammate bots");
        return;
    }
    match fill {
        Some(false) => {
            super::log(&format!(
                "modern build: Fill off for {playlist}; teammate slots stay empty"
            ));
            return;
        }
        None => {
            super::log("modern build: fill teammate hook: LastSelectedFillOption unreadable; squad left unfilled");
            return;
        }
        Some(true) => {}
    }
    let remotes = UE5_ONLINE_OTHERS.lock().ok().map(|g| g.clone()).unwrap_or_default();
    let slots = squad_size.saturating_sub(1);
    let mut humans = 0usize;
    for remote in remotes.iter().take(slots) {
        if let Some(mut spawned) = ue5_spawn_single_helios_bot(
            pc,
            player_pawn,
            remote.pos,
            0.0,
            80.0,
            3,
            remote.id as usize,
            BotTier::Mid,
            remote.id as usize,
            None,
        ) {
            spawned.remote_id = remote.id;
            if let Ok(mut st) = UE5_BOTS_STATE.lock() {
                st.bots.push(spawned);
            }
            humans += 1;
        }
    }
    let bot_slots = helios_fill_bot_teammate_slots(squad_size, humans);
    if humans == 0 {
        super::log("modern build: fill teammate hook: overlay others empty; a human join cannot replace a bot teammate until others are visible");
    } else {
        super::log(&format!(
            "modern build: fill teammates seated humans first ({humans} overlay humans, {bot_slots} bot slots of {slots})"
        ));
    }
    let plan = resolve_current_helios_bot_plan();
    if !plan.online && plan.teammate_difficulty == TeammateDifficultyMode::Off {
        super::log("modern build: offline bot teammates disabled in bots.json");
        return;
    }
    let mut spawned = 0usize;
    let seed = super::now_ms() as u64;
    for idx in 0..bot_slots {
        let Some(mate_tier) = plan.teammate_difficulty.tier_for_slot(idx, seed) else {
            break;
        };
        let angle = forward_yaw + 0.55 + (idx as f64) * 0.7;
        let radius = 420.0 + (idx as f64) * 180.0;
        if let Some(bot) = ue5_spawn_single_helios_bot(
            pc,
            player_pawn,
            ploc,
            angle,
            radius,
            3,
            skin_base + idx,
            mate_tier,
            idx,
            None,
        ) {
            let pers = bot.personality.label();
            if let Ok(mut st) = UE5_BOTS_STATE.lock() {
                st.bots.push(bot);
            }
            super::log(&format!(
                "modern build: seated bot teammate #{idx} (tier={mate_tier:?}, personality={pers}) on team 3"
            ));
            spawned += 1;
        }
    }
    super::log(&format!(
        "modern build: Fill on for {playlist}; seated {spawned} bot teammate(s) on team 3"
    ));
}

fn ue5_replace_warmup_bot(pc: usize, player_pawn: usize, height: f64, slot: usize, home: [f64; 2], team: u8) {
    let at = [home[0], home[1], height];
    let replacement = ue5_spawn_single_helios_bot(pc, player_pawn, at, 0.0, 0.0, team, slot, BotTier::Easy, slot, None);
    let Some(replacement) = replacement else { return };
    let fallen = UE5_BOTS_STATE
        .lock()
        .ok()
        .and_then(|mut st| st.bots.get_mut(slot).map(|bot| std::mem::replace(bot, replacement)));
    let Some(fallen) = fallen else { return };
    for actor in [fallen.pawn, fallen._ctrl, fallen.ps] {
        if ue5_is_object_alive(actor) {
            destroy_helios_pawn(actor);
        }
    }
    super::log(&format!("modern build: Starter Island bot[{slot}] was knocked out; replaced"));
}

fn tick_helios_bots(gs: usize, pc: usize, player_pawn: usize, now_ms: u64) {
    if UE5_BOTS_SPAWNED_FOR.load(Ordering::Relaxed) != player_pawn && UE5_MATCH_BOTS_SPAWNED.load(Ordering::Relaxed) == 0 {
        return;
    }
    let prev = UE5_BOTS_TICK_MS.load(Ordering::Relaxed) as u64;
    if now_ms.saturating_sub(prev) < 16 {
        return;
    }
    let dt_secs = (now_ms.saturating_sub(prev) as f64 / 1_000.0).clamp(0.016, 0.12);
    UE5_BOTS_TICK_MS.store(now_ms as usize, Ordering::Relaxed);
    let player_root = super::read_u64(player_pawn + 0x198) as usize;
    if player_root <= 0x10000 {
        return;
    }
    let ploc = unsafe { std::ptr::read_volatile((player_root + 0x250) as *const [f64; 3]) };
    let game = GAME.load(Ordering::Relaxed);
    let mut hud_dirty = false;
    let mut new_player_kills = 0i32;

    let Ok(mut guard) = UE5_BOTS_STATE.lock() else {
        return;
    };
    let st = &mut *guard;

    if st.warmup_mode {
        ue5_keep_player_alive(player_pawn);
        let total_players = st.total_players;
        let players_left = st.players_left;
        let mut warmup_emotes: Vec<(usize, usize, usize, u8, &'static str)> = Vec::new();
        let mut finished_dances: Vec<usize> = Vec::new();
        let mut hits: Vec<(usize, f32)> = Vec::new();
        let mut downed: Vec<(usize, [f64; 2], u8)> = Vec::new();
        let mut sample_pawn = 0usize;
        let mut farthest = 0.0f64;
        for (idx, bot) in st.bots.iter_mut().enumerate() {
            if !bot.alive || bot.pawn <= 0x10000 {
                continue;
            }
            let bvt = super::read_u64(bot.pawn) as usize;
            let Some(bloc) = ue5_actor_location(bot.pawn) else { continue };
            if bvt <= 0x10000 {
                continue;
            }
            let get_hp = super::read_u64(bvt + 0xda0) as usize;
            if get_hp > game && get_hp - game < 0x1200_0000 {
                let get_hp: extern "C" fn(usize) -> f32 = unsafe { std::mem::transmute(get_hp) };
                let hp = get_hp(bot.pawn);
                if hp <= 0.5 {
                    if now_ms.saturating_sub(bot.spawned_ms) >= HELIOS_WARMUP_RESPAWN_MS {
                        downed.push((idx, bot.roam_home, bot.team));
                    }
                    continue;
                }
                if hp < 99.5 {
                    hits.push((idx, 100.0 - hp));
                }
            }
            ue5_keep_player_alive(bot.pawn);
            let from_home = [bloc[0] - bot.roam_home[0], bloc[1] - bot.roam_home[1]];
            farthest = farthest.max(from_home[0].hypot(from_home[1]));
            if helios_warmup_bot_dances(idx)
                && bot.emoting_until_ms == 0
                && now_ms.saturating_sub(bot.spawned_ms) >= 6_000
            {
                bot.last_emote_ms = now_ms;
                bot.emoting_until_ms = now_ms + HELIOS_WARMUP_DANCE_MS;
                warmup_emotes.push((bot.pawn, bot.ps, idx, bot.team, bot.personality.label()));
                continue;
            }
            if now_ms < bot.emoting_until_ms {
                continue;
            }
            if bot.emoting_until_ms > 1 {
                bot.emoting_until_ms = 1;
                finished_dances.push(bot.pawn);
            }
            let heading = helios_warmup_heading(now_ms, idx, from_home);
            let dir = [heading.cos(), heading.sin()];
            ue5_set_actor_yaw(bot.pawn, heading.to_degrees());
            ue5_drive_bot(bot.pawn, dir, 1.0);
            ue5_step_bot_locomotion(bot.pawn, &mut bot.last_pos, dir, 1.0, dt_secs, false, ploc[2]);
            sample_pawn = bot.pawn;
        }
        let bot_count = st.bots.len();
        drop(guard);
        ue5_ensure_helios_hud_synced(gs, total_players, players_left);
        for pawn in finished_dances {
            ue5_stop_anim_montage(pawn);
        }
        for (idx, home, team) in downed {
            ue5_replace_warmup_bot(pc, player_pawn, ploc[2], idx, home, team);
        }
        for (idx, damage) in hits {
            super::log(&format!("modern build: Starter Island bot[{idx}] was hit for {damage:.0}; health restored"));
        }
        static ROAM_LOGGED_MS: AtomicUsize = AtomicUsize::new(0);
        if now_ms.saturating_sub(ROAM_LOGGED_MS.load(Ordering::Relaxed) as u64) >= 5_000 {
            ROAM_LOGGED_MS.store(now_ms as usize, Ordering::Relaxed);
            super::log(&format!(
                "modern build: Starter Island {bot_count} bots roaming; farthest is {farthest:.0} units from its spawn; {}",
                ue5_describe_bot_movement(sample_pawn)
            ));
        }
        for (bpawn, bps, eidx, team, pers) in warmup_emotes {
            if let Some(eid) = ue5_bot_play_emote(bpawn, bps, eidx) {
                super::log(&format!(
                    "modern build: Starter Island bot (team={team}, personality={pers}) emoting {eid}"
                ));
            }
        }
        return;
    }

    let vps_storm = if st.vps_hosted {
        helios_vps_feed_now().and_then(|f| f.storm)
    } else {
        None
    };
    let is_blitz = helios_blitz_active();
    let (storm_phase, storm_radius, storm_dps) = match vps_storm {
        Some(s) => (s.phase.clamp(0, 5) as u8, s.radius.max(0.0), s.dps),
        None => helios_storm_state_for(now_ms.saturating_sub(st.match_start_ms), is_blitz),
    };
    if storm_phase != st.storm_phase {
        st.storm_phase = storm_phase;
        super::log(&format!(
            "modern build: storm phase {storm_phase} active (radius={:.0}m, dps={storm_dps:.0} HP/s)",
            storm_radius / 100.0
        ));
    }
    let storm_center = vps_storm.map(|s| s.center).unwrap_or(st.storm_center);
    let storm_elapsed = now_ms.saturating_sub(st.match_start_ms);
    let storm_tick = storm_dps > 0.0 && now_ms / 1_000 != prev / 1_000;
    let mut storm_downed: Vec<usize> = Vec::new();
    let player_ps = super::read_u64(pc + 0x298) as usize;
    let _ = ue5_detect_ps_name_offset(player_ps);
    let mut elim_events: Vec<HeliosElimEvent> = Vec::new();
    let player_storm_dist = ((ploc[0] - storm_center[0]).powi(2) + (ploc[1] - storm_center[1]).powi(2)).sqrt();
    let mut apply_storm_damage = 0.0f32;
    if !st.player_eliminated
        && !st.victory_triggered
        && storm_dps > 0.0
        && ue5_is_object_alive(UE5_STORM_CIRCLE.load(Ordering::Relaxed))
        && player_storm_dist > storm_radius
        && now_ms.saturating_sub(st.last_storm_tick_ms) >= 1_000
    {
        st.last_storm_tick_ms = now_ms;
        apply_storm_damage = storm_dps;
    }

    // Check local player HP for defeat / elimination detection.
    let pvt = super::read_u64(player_pawn) as usize;
    let p_get_hp = if pvt > 0x10000 { super::read_u64(pvt + 0xda0) as usize } else { 0 };
    let player_hp = if p_get_hp > game && p_get_hp - game < 0x1200_0000 {
        let f: extern "C" fn(usize) -> f32 = unsafe { std::mem::transmute(p_get_hp) };
        f(player_pawn)
    } else {
        100.0
    };
    let mut match_report: Option<(String, i32, i32, i32)> = None;
    if player_hp < st.last_player_hp - 0.5 {
        st.last_player_hurt_ms = now_ms;
    }
    st.last_player_hp = player_hp;
    let mut apply_player_medallion_shield: Option<f32> = None;
    let is_zero_build = helios_zero_build_active();
    let is_rumble = helios_team_rumble_active();
    let is_boxfight = helios_playlist_is_boxfight(&helios_current_playlist());
    if is_boxfight {
        apply_storm_damage = 0.0;
    }
    if !st.player_eliminated
        && !st.victory_triggered
        && st.player_medallions > 0
        && now_ms.saturating_sub(st.last_medallion_regen_ms) >= 1_000
    {
        let (cap, rate) = medallion_regen_cap_and_rate(st.player_medallions);
        if let Some(current_shield) = ue5_pawn_shield(player_pawn) {
            st.player_medallion_shield = current_shield.min(cap);
            if st.player_medallion_shield < cap {
                st.player_medallion_shield = (st.player_medallion_shield + rate).min(cap);
                st.last_medallion_regen_ms = now_ms;
                apply_player_medallion_shield = Some(st.player_medallion_shield);
            }
        }
    }
    // Zero Build, Ship It Express & Retrora Blitz: rechargeable 50-HP Tactical Overshield (+15/s).
    let overshield_delay_ms = if is_blitz { 5_000 } else { 6_500 };
    if (is_zero_build || is_blitz)
        && !st.player_eliminated
        && !st.victory_triggered
        && now_ms.saturating_sub(st.last_player_hurt_ms) >= overshield_delay_ms
        && now_ms.saturating_sub(st.last_overshield_regen_ms) >= 1_000
    {
        let cur_sh = ue5_pawn_shield(player_pawn).unwrap_or(0.0);
        if st.player_overshield < 50.0 || cur_sh < 50.0 {
            st.player_overshield = (st.player_overshield + 15.0).min(50.0);
            st.last_overshield_regen_ms = now_ms;
            let desired = cur_sh.max(st.player_overshield);
            apply_player_medallion_shield = Some(apply_player_medallion_shield.map_or(desired, |v| v.max(desired)));
        }
    }
    // Retrora Blitz/Shatterpoint: avoid 60Hz Velocity.XY overwrites that fight CalcVelocity and cause sprint camera jitter.
    let _ = is_blitz;
    let match_elapsed_ms = now_ms.saturating_sub(st.match_start_ms);
    let stage = UE5_WARMUP_STAGE.load(Ordering::Relaxed);
    let mut restore_landing_vitals = false;
    let mut eliminated_now = false;
    let mut rumble_respawn_now = false;
    if !st.player_eliminated && !st.victory_triggered && (player_hp <= 0.5 || !player_hp.is_finite()) {
        if is_rumble && match_elapsed_ms >= 3_000 {
            st.team_enemy_score += 1;
            rumble_respawn_now = true;
            super::log(&format!(
                "modern build: Team Rumble respawn! Score Ally={} vs Enemy={}",
                st.team_ally_score, st.team_enemy_score
            ));
        } else if helios_should_mark_eliminated(stage, match_elapsed_ms, player_hp) {
            st.player_eliminated = true;
            eliminated_now = true;
            let in_storm = !is_boxfight
                && storm_dps > 0.0
                && ue5_is_object_alive(UE5_STORM_CIRCLE.load(Ordering::Relaxed))
                && player_storm_dist > storm_radius;
            elim_events.push(HeliosElimEvent {
                killer_ps: 0,
                victim_ps: player_ps,
                cause: if in_storm { HeliosElimCause::Storm } else { HeliosElimCause::Eliminated },
                weapon: 0,
            });
            let place = helios_elimination_placement(st.total_players, st.players_left);
            super::log(&format!(
                "modern build: player eliminated on Helios_Terrain -> placement #{place} / {} (kills={})",
                st.total_players, st.player_kills
            ));
            if !st.report_sent && !st.match_id.is_empty() {
                st.report_sent = true;
                match_report = Some((st.match_id.clone(), st.player_kills, place, st.total_players));
            }
        } else {
            restore_landing_vitals = true;
        }
    }

    if st.vps_hosted {
        if let Some(feed) = helios_vps_feed_now() {
            let mut outbound: Vec<(u32, f32)> = Vec::new();
            let mut stale: Vec<usize> = Vec::new();
            let boss_loot = &mut st.boss_loot;
            st.bots.retain(|bot| {
                if bot.vps_bot_id != 0 && !feed.near.iter().any(|v| v.id == bot.vps_bot_id) {
                    if let (true, Some(boss), Some(at)) = (bot.alive, bot.boss.as_ref(), ue5_actor_location(bot.pawn)) {
                        boss_loot.fell(boss.name, at, now_ms);
                    }
                    stale.push(bot.pawn);
                    false
                } else {
                    true
                }
            });
            for pawn in stale {
                destroy_helios_pawn(pawn);
            }
            for vbot in &feed.near {
                if let Some(bot) = st.bots.iter_mut().find(|b| b.vps_bot_id == vbot.id) {
                    if let Some(hit) = apply_helios_vps_bot(bot, vbot) {
                        outbound.push((vbot.id, hit));
                    }
                    if vbot.health <= 0.5 {
                        if let (true, Some(boss)) = (bot.alive, bot.boss.as_ref()) {
                            st.boss_loot.fell(boss.name, vbot.pos, now_ms);
                        }
                        bot.alive = false;
                    }
                    continue;
                }
                let boss_spec = if vbot.boss { helios_vps_boss_spec(&vbot.boss_poi) } else { None };
                let team = vbot.team.unwrap_or(4 + (vbot.id % 40) as u8);
                if let Some(mut spawned) = ue5_spawn_single_helios_bot(pc, player_pawn, vbot.pos, 0.0, 0.0, team, vbot.id as usize, vbot.tier, vbot.id as usize, boss_spec) {
                    spawned.vps_bot_id = vbot.id;
                    spawned.last_hp = vbot.health;
                    let _ = apply_helios_vps_bot(&mut spawned, vbot);
                    st.bots.push(spawned);
                }
            }
            if !outbound.is_empty() {
                if let Ok(mut hits) = UE5_ONLINE_OUTBOUND_HITS.lock() {
                    hits.extend(outbound);
                }
            }
        }
    }
    let set_hp_addr = UE5_SET_HEALTH.load(Ordering::Relaxed);
    let set_sh_addr = UE5_SET_SHIELD.load(Ordering::Relaxed);
    let mut new_boss_kills = 0i32;
    let mut boss_drops: Vec<(&'static str, [f64; 3])> = Vec::new();
    let mut build_wall_reqs: Vec<([f64; 3], u8, &'static str)> = Vec::new();
    let mut bot_emote_reqs: Vec<(usize, usize, usize, u8, &'static str)> = Vec::new();
    let building_blocked = helios_should_block_building();
    let player_alive = !st.player_eliminated;
    let enemy_locs: Vec<[f64; 3]> = st
        .bots
        .iter()
        .filter(|b| b.alive && b.team != 3 && b.pawn > 0x10000)
        .filter_map(|b| {
            let broot = super::read_u64(b.pawn + 0x198) as usize;
            (broot > 0x10000).then(|| unsafe { std::ptr::read_volatile((broot + 0x250) as *const [f64; 3]) })
        })
        .collect();
    for (bidx, bot) in st.bots.iter_mut().enumerate() {
        if !bot.alive {
            continue;
        }
        if bot.remote_id != 0 {
            apply_helios_remote(bot);
            continue;
        }
        if bot.vps_bot_id != 0 {
            continue;
        }
        let is_ally = bot.team == 3;
        if bot.pawn <= 0x10000 {
            bot.alive = false;
            continue;
        }
        if is_ally {
            let bvt = super::read_u64(bot.pawn) as usize;
            let broot = super::read_u64(bot.pawn + 0x198) as usize;
            if bvt <= 0x10000 || broot <= 0x10000 {
                bot.alive = false;
                continue;
            }
            let get_hp = super::read_u64(bvt + 0xda0) as usize;
            let hp = if get_hp > game && get_hp - game < 0x1200_0000 {
                let f: extern "C" fn(usize) -> f32 = unsafe { std::mem::transmute(get_hp) };
                f(bot.pawn)
            } else {
                100.0
            };
            if hp <= 0.5 || !hp.is_finite() {
                bot.alive = false;
                if bot.firing {
                    let stop_fire = super::read_u64(bvt + 0xdf8) as usize;
                    if stop_fire > game && stop_fire - game < 0x1200_0000 {
                        let f: extern "C" fn(usize, u8) = unsafe { std::mem::transmute(stop_fire) };
                        f(bot.pawn, 0);
                    }
                    bot.firing = false;
                }
                continue;
            }
            if hp < 50.0 && now_ms.saturating_sub(bot.last_hurt_ms) >= 4_500 && now_ms.saturating_sub(bot.last_heal_ms) >= 9_000 {
                bot.last_heal_ms = now_ms;
                if set_sh_addr != 0 {
                    let ss: extern "C" fn(usize, f32) = unsafe { std::mem::transmute(set_sh_addr) };
                    ss(bot.pawn, 50.0);
                }
                if hp < 45.0 && set_hp_addr != 0 {
                    let sh: extern "C" fn(usize, f32) = unsafe { std::mem::transmute(set_hp_addr) };
                    sh(bot.pawn, (hp + 30.0).min(100.0));
                }
            }
            if hp < bot.last_hp - 1.5 && hp.is_finite() {
                bot.last_hurt_ms = now_ms;
            }
            bot.last_hp = hp;
            let bloc = unsafe { std::ptr::read_volatile((broot + 0x250) as *const [f64; 3]) };
            let storm_dx = storm_center[0] - bloc[0];
            let storm_dy = storm_center[1] - bloc[1];
            let storm_d = (storm_dx * storm_dx + storm_dy * storm_dy).sqrt().max(1.0);
            let in_storm = helios_bot_should_rotate(storm_elapsed, storm_d);
            let nearest_enemy = enemy_locs
                .iter()
                .map(|el| (*el, (el[0] - bloc[0]).hypot(el[1] - bloc[1])))
                .filter(|(_, d)| *d <= 6_500.0)
                .min_by(|a, b| a.1.total_cmp(&b.1));
            let (goal_x, goal_y, goal_d, engage) = if in_storm {
                (storm_center[0], storm_center[1], storm_d, false)
            } else if let Some((el, ed)) = nearest_enemy {
                (el[0], el[1], ed.max(1.0), true)
            } else {
                let pdx = ploc[0] - bloc[0];
                let pdy = ploc[1] - bloc[1];
                (ploc[0], ploc[1], pdx.hypot(pdy).max(1.0), false)
            };
            let dx = goal_x - bloc[0];
            let dy = goal_y - bloc[1];
            ue5_set_actor_yaw(bot.pawn, dy.atan2(dx).to_degrees());
            let (mx, my, speed) = if engage {
                let nx = dx / goal_d;
                let ny = dy / goal_d;
                if goal_d > 1_600.0 {
                    (nx * 0.85 + (-ny) * bot.strafe_sign * 0.35, ny * 0.85 + nx * bot.strafe_sign * 0.35, 0.85)
                } else {
                    ((-ny) * bot.strafe_sign, nx * bot.strafe_sign, 0.75)
                }
            } else if in_storm || goal_d > 650.0 {
                (dx / goal_d, dy / goal_d, if goal_d > 1_800.0 { 1.0 } else { 0.78 })
            } else {
                (0.0, 0.0, 0.0)
            };
            ue5_drive_bot(bot.pawn, [mx, my], speed);
            ue5_step_bot_locomotion(bot.pawn, &mut bot.last_pos, [mx, my], speed, dt_secs, is_boxfight, ploc[2]);
            let elapsed = now_ms.saturating_sub(bot.last_fire_ms);
            let max_range = bot.weapon.max_range(bot.tier.combat_range());
            if engage && goal_d > 250.0 && goal_d < max_range {
                if !bot.firing && elapsed >= bot.tier.fire_cooldown_ms() {
                    let start_fire = super::read_u64(bvt + 0x738) as usize;
                    if start_fire > game && start_fire - game < 0x1200_0000 {
                        let f: extern "C" fn(usize, u8) = unsafe { std::mem::transmute(start_fire) };
                        f(bot.pawn, 0);
                        bot.firing = true;
                        bot.last_fire_ms = now_ms;
                    }
                } else if bot.firing && elapsed >= bot.tier.burst_ms() {
                    let stop_fire = super::read_u64(bvt + 0xdf8) as usize;
                    if stop_fire > game && stop_fire - game < 0x1200_0000 {
                        let f: extern "C" fn(usize, u8) = unsafe { std::mem::transmute(stop_fire) };
                        f(bot.pawn, 0);
                        bot.firing = false;
                        bot.strafe_sign = -bot.strafe_sign;
                        bot.last_fire_ms = now_ms;
                    }
                }
            } else if bot.firing {
                let stop_fire = super::read_u64(bvt + 0xdf8) as usize;
                if stop_fire > game && stop_fire - game < 0x1200_0000 {
                    let f: extern "C" fn(usize, u8) = unsafe { std::mem::transmute(stop_fire) };
                    f(bot.pawn, 0);
                }
                bot.firing = false;
            }
            continue;
        }
        let bvt = super::read_u64(bot.pawn) as usize;
        if bvt <= 0x10000 {
            bot.alive = false;
            continue;
        }
        // Check AFortPawn::GetHealth (vt + 0xda0)
        let get_hp = super::read_u64(bvt + 0xda0) as usize;
        let mut hp = if get_hp > game && get_hp - game < 0x1200_0000 {
            let f: extern "C" fn(usize) -> f32 = unsafe { std::mem::transmute(get_hp) };
            f(bot.pawn)
        } else {
            100.0
        };
        let mut just_hurt = false;
        if hp < bot.last_hp - 1.5 && hp.is_finite() {
            bot.last_hurt_ms = now_ms;
            bot.emoting_until_ms = 0; // cancel emote immediately when shot!
            just_hurt = true;
        }
        // Realistic healing: Looters heal early (<75 HP), and all other non-boss bots pop shields/heals
        // when wounded (<50 HP) after breaking combat for 4+ seconds, just like real players!
        let heal_threshold = if bot.personality == BotPersonality::Looter { 75.0 } else { 50.0 };
        let heal_delay = if bot.personality == BotPersonality::Looter { 3_500 } else { 4_500 };
        if bot.boss.is_none()
            && hp > 0.5
            && hp < heal_threshold
            && now_ms.saturating_sub(bot.last_hurt_ms) >= heal_delay
            && now_ms.saturating_sub(bot.last_heal_ms) >= 9_000
        {
            bot.last_heal_ms = now_ms;
            if set_sh_addr != 0 {
                let cur_sh = ue5_pawn_shield(bot.pawn).unwrap_or(0.0);
                let target_sh = cur_sh.max(if matches!(bot.tier, BotTier::NormalPro | BotTier::Hard | BotTier::FncPro | BotTier::Phantom) { 75.0 } else { 50.0 });
                let ss: extern "C" fn(usize, f32) = unsafe { std::mem::transmute(set_sh_addr) };
                ss(bot.pawn, target_sh);
            }
            if hp < 45.0 && set_hp_addr != 0 {
                let sh: extern "C" fn(usize, f32) = unsafe { std::mem::transmute(set_hp_addr) };
                sh(bot.pawn, (hp + 30.0).min(100.0));
                hp = (hp + 30.0).min(100.0);
            }
        }
        bot.last_hp = hp;
        // Society Boss NPC armor pool & out-of-combat Medallion shield regeneration (like Oscar in Ch5S1).
        if let Some(boss) = bot.boss.as_mut() {
            let cur_sh = ue5_pawn_shield(bot.pawn).unwrap_or(boss.visual_shield);
            if cur_sh < boss.visual_shield - 0.5 && cur_sh.is_finite() {
                boss.last_hurt_ms = now_ms;
                if boss.armor_reserve <= 0.0 {
                    boss.visual_shield = cur_sh.max(0.0);
                }
            }
            if boss.shield_phase_active(now_ms) {
                hp = boss.last_hp.max(1.0);
                if set_hp_addr != 0 {
                    let set_health: extern "C" fn(usize, f32) = unsafe { std::mem::transmute(set_hp_addr) };
                    set_health(bot.pawn, hp);
                }
                if set_sh_addr != 0 {
                    let set_shield: extern "C" fn(usize, f32) = unsafe { std::mem::transmute(set_sh_addr) };
                    set_shield(bot.pawn, boss.visual_shield);
                }
            } else if hp < boss.last_hp - 0.5 && hp.is_finite() {
                let dmg = (boss.last_hp - hp).max(0.0);
                boss.last_hurt_ms = now_ms;
                // Absorb damage through Society armor reserve even on lethal 100+ headshots (prevents one-shot bypass).
                if boss.armor_reserve > 0.0 {
                    let absorbed = dmg.min(boss.armor_reserve);
                    boss.armor_reserve -= absorbed;
                    hp = (hp + absorbed).clamp(25.0, 100.0);
                    if set_hp_addr != 0 {
                        let sfn: extern "C" fn(usize, f32) = unsafe { std::mem::transmute(set_hp_addr) };
                        sfn(bot.pawn, hp);
                    }
                    let ratio = if boss.max_armor_reserve > 0.0 {
                        (boss.armor_reserve / boss.max_armor_reserve).clamp(0.0, 1.0)
                    } else {
                        0.0
                    };
                    boss.visual_shield = boss.max_shield * ratio;
                    if set_sh_addr != 0 {
                        let ss: extern "C" fn(usize, f32) = unsafe { std::mem::transmute(set_sh_addr) };
                        ss(bot.pawn, boss.visual_shield);
                    }
                }
            } else if hp > 0.5
                && boss.regen_per_sec > 0.0
                && now_ms.saturating_sub(boss.last_hurt_ms) >= 3_500
                && now_ms.saturating_sub(boss.last_regen_ms) >= 1_000
                && (boss.armor_reserve < boss.max_armor_reserve || boss.visual_shield < boss.max_shield)
            {
                boss.last_regen_ms = now_ms;
                if boss.max_armor_reserve > 0.0 {
                    boss.armor_reserve = (boss.armor_reserve + boss.regen_per_sec).min(boss.max_armor_reserve);
                }
                boss.visual_shield = (boss.visual_shield + boss.regen_per_sec).min(boss.max_shield);
                if set_sh_addr != 0 {
                    let ss: extern "C" fn(usize, f32) = unsafe { std::mem::transmute(set_sh_addr) };
                    ss(bot.pawn, boss.visual_shield);
                }
                if !boss.regen_logged {
                    boss.regen_logged = true;
                    super::log(&format!(
                        "modern build: Society Boss {} ({}) regenerating medallion shield (+{:.0}/s)",
                        boss.name, boss.poi, boss.regen_per_sec
                    ));
                }
            }
            if boss.begin_shield_phase(hp, now_ms) && set_sh_addr != 0 {
                let set_shield: extern "C" fn(usize, f32) = unsafe { std::mem::transmute(set_sh_addr) };
                set_shield(bot.pawn, boss.visual_shield);
            }
            boss.last_hp = hp;
        }
        if hp <= 0.5 || !hp.is_finite() {
            bot.alive = false;
            if bot.firing {
                let stop_fire = super::read_u64(bvt + 0xdf8) as usize;
                if stop_fire > game && stop_fire - game < 0x1200_0000 {
                    let f: extern "C" fn(usize, u8) = unsafe { std::mem::transmute(stop_fire) };
                    f(bot.pawn, 0);
                }
                bot.firing = false;
            }
            let player_weapon = super::read_u64(player_pawn + 0xa20) as usize;
            if let Some(boss) = bot.boss.as_ref() {
                boss_drops.push((boss.name, ue5_actor_location(bot.pawn).unwrap_or(ploc)));
                st.player_kills += 1;
                new_player_kills += 1;
                new_boss_kills += 1;
                elim_events.push(HeliosElimEvent {
                    killer_ps: player_ps,
                    victim_ps: bot.ps,
                    cause: HeliosElimCause::Boss(boss.name),
                    weapon: player_weapon,
                });
                super::log(&format!("modern build: SOCIETY BOSS ELIMINATED: {} ({})", boss.name, boss.poi));
            } else {
                st.player_kills += 1;
                new_player_kills += 1;
                elim_events.push(HeliosElimEvent {
                    killer_ps: player_ps,
                    victim_ps: bot.ps,
                    cause: HeliosElimCause::PlayerKill,
                    weapon: player_weapon,
                });
                super::log(&format!(
                    "modern build: bot eliminated (team={}, tier={}, personality={}, pawn={:#x})",
                    bot.team, bot.tier.label(), bot.personality.label(), bot.pawn
                ));
            }
            continue;
        }
        // Re-equip the bot's assigned weapon (AR or Shotgun) once 2.5s after spawn (after CharacterParts & AnimInstance finish streaming)
        // so every bot enters full Chapter 5 weapon-holding combat stance instead of A-pose.
        if !bot.weapon_rearmed && now_ms.saturating_sub(bot.spawned_ms) >= 2_500 {
            let mythic = bot.boss.as_ref().and_then(|boss| ue5_boss_weapon(boss.name));
            let wdef = match bot.weapon {
                _ if mythic.is_some() => mythic.unwrap_or(0),
                _ if UE5_WARMUP_STAGE.load(Ordering::Relaxed) == HELIOS_STAGE_STARTER => ue5_warmup_weapon(),
                BotWeapon::Shotgun => {
                    let sg = UE5_BOT_SG_DEF.load(Ordering::Relaxed);
                    if sg > 0x10000 { sg } else { UE5_BOT_AR_DEF.load(Ordering::Relaxed) }
                }
                BotWeapon::Smg => {
                    let smg = UE5_BOT_SMG_DEF.load(Ordering::Relaxed);
                    if smg > 0x10000 { smg } else { UE5_BOT_AR_DEF.load(Ordering::Relaxed) }
                }
                BotWeapon::AssaultRifle => UE5_BOT_AR_DEF.load(Ordering::Relaxed),
            };
            if wdef > 0x10000 {
                let _ = ue5_equip_weapon(bot.pawn, wdef, Ue5Guid([0x2801_c000 + bot.team as u32, 1, 1, 1]));
            }
            bot.weapon_rearmed = true;
        }
        if !player_alive {
            if bot.firing {
                let stop_fire = super::read_u64(bvt + 0xdf8) as usize;
                if stop_fire > game && stop_fire - game < 0x1200_0000 {
                    let f: extern "C" fn(usize, u8) = unsafe { std::mem::transmute(stop_fire) };
                    f(bot.pawn, 0);
                }
                bot.firing = false;
            }
            // Surviving bots celebrate with an emote when the player is eliminated!
            if bot.boss.is_none()
                && now_ms.saturating_sub(bot.last_emote_ms) >= 5_000
                && bot_emote_reqs.len() < 2
            {
                bot.last_emote_ms = now_ms;
                bot.emoting_until_ms = now_ms + 3_500;
                bot_emote_reqs.push((bot.pawn, bot.ps, bidx, bot.team, bot.personality.label()));
            }
            continue;
        }
        let broot = super::read_u64(bot.pawn + 0x198) as usize;
        if broot <= 0x10000 {
            continue;
        }
        let bloc = unsafe { std::ptr::read_volatile((broot + 0x250) as *const [f64; 3]) };
        let dx = ploc[0] - bloc[0];
        let dy = ploc[1] - bloc[1];
        let dist = (dx * dx + dy * dy).sqrt().max(1.0);
        // Builder / Hard / FNC Pro bots place real protective wood walls when damaged or opening combat!
        if !building_blocked
            && bot.boss.is_none()
            && bot.personality.can_build(bot.tier)
            && bot.walls_built < 4
            && dist > 450.0
            && dist < 2_400.0
            && now_ms.saturating_sub(bot.last_build_ms) >= 6_500
            && (just_hurt
                || (bot.personality == BotPersonality::Builder
                    && now_ms.saturating_sub(bot.spawned_ms) >= 4_000
                    && dist < 1_750.0))
            && build_wall_reqs.len() < 2
        {
            bot.last_build_ms = now_ms;
            bot.walls_built += 1;
            build_wall_reqs.push((bloc, bot.team, bot.personality.label()));
        }
        let b_storm_dx = storm_center[0] - bloc[0];
        let b_storm_dy = storm_center[1] - bloc[1];
        let b_storm_dist = (b_storm_dx * b_storm_dx + b_storm_dy * b_storm_dy).sqrt().max(1.0);
        let in_storm = helios_bot_should_rotate(storm_elapsed, b_storm_dist);
        if storm_tick && bot.boss.is_none() && b_storm_dist > storm_radius {
            let remaining = hp - storm_dps;
            if remaining <= 0.5 {
                bot.alive = false;
                storm_downed.push(bot.pawn);
                elim_events.push(HeliosElimEvent {
                    killer_ps: 0,
                    victim_ps: bot.ps,
                    cause: HeliosElimCause::Storm,
                    weapon: 0,
                });
                continue;
            }
            if set_hp_addr != 0 {
                let set_health: extern "C" fn(usize, f32) = unsafe { std::mem::transmute(set_hp_addr) };
                set_health(bot.pawn, remaining);
            }
        }
        if bot.boss.as_ref().is_some_and(|boss| boss.shield_phase_active(now_ms)) {
            if bot.firing {
                let stop_fire = super::read_u64(bvt + 0xdf8) as usize;
                if stop_fire > game && stop_fire - game < 0x1200_0000 {
                    let stop: extern "C" fn(usize, u8) = unsafe { std::mem::transmute(stop_fire) };
                    stop(bot.pawn, 0);
                }
                bot.firing = false;
                bot.last_fire_ms = now_ms;
            }
            ue5_drive_bot(bot.pawn, [0.0, 0.0], 0.0);
            continue;
        }
        // Showboat personality emotes on Main Island when roaming/taunting at safe distance!
        if bot.boss.is_none()
            && bot.personality == BotPersonality::Showboat
            && !in_storm
            && !bot.firing
            && dist > 1_250.0
            && dist < 3_200.0
            && now_ms.saturating_sub(bot.spawned_ms) >= 3_500
            && now_ms.saturating_sub(bot.last_hurt_ms) >= 4_000
            && now_ms >= bot.emoting_until_ms
            && now_ms.saturating_sub(bot.last_emote_ms) >= 9_000
            && bot_emote_reqs.len() < 2
        {
            bot.last_emote_ms = now_ms;
            bot.emoting_until_ms = now_ms + 2_800;
            bot_emote_reqs.push((bot.pawn, bot.ps, bidx + ((now_ms / 5_000) as usize), bot.team, bot.personality.label()));
        }
        if now_ms < bot.emoting_until_ms && dist > 1_150.0 && !in_storm {
            let yaw_deg = dy.atan2(dx).to_degrees();
            ue5_set_actor_yaw(bot.pawn, yaw_deg);
            continue;
        }
        // If outside the safe zone, steer inward toward storm center; otherwise engage player at weapon/personality range.
        // Society Bosses patrol their home POI until the player enters 45m aggro range OR pokes them at any range.
        let boss_patrol = bot
            .boss
            .as_ref()
            .filter(|b| !in_storm && dist > 4_500.0 && now_ms.saturating_sub(b.last_hurt_ms) > 10_000)
            .map(|b| {
            let pdx = b.poi_home[0] - bloc[0];
            let pdy = b.poi_home[1] - bloc[1];
            let pdist = (pdx * pdx + pdy * pdy).sqrt().max(1.0);
            if pdist > 600.0 {
                (pdx / pdist, pdy / pdist)
            } else {
                let orbit = ((now_ms / 1800) as f64) + (bot.team as f64);
                (orbit.cos(), orbit.sin())
            }
        });
        // Dynamic human-like strafe rhythm & close-quarters combat jump-shots!
        if now_ms >= bot.next_strafe_flip_ms {
            let h = helios_splitmix64(now_ms ^ (bidx as u64).wrapping_mul(0x9e37_79b9_7f4a_7c15));
            bot.strafe_sign = if (h & 1) == 0 { 1.0 } else { -1.0 };
            bot.next_strafe_flip_ms = now_ms + 1_100 + (h % 1_600);
        }
        if bot.boss.is_none()
            && dist < 1_350.0
            && (bot.weapon == BotWeapon::Shotgun || just_hurt)
            && now_ms.saturating_sub(bot.last_jump_ms) >= 2_400
            && ue5_movement_mode(bot.pawn) == MOVE_WALKING
        {
            let bmov = ue5_character_movement(bot.pawn);
            if bmov > 0x10000 {
                ue5_set_movement_mode(bot.pawn, MOVE_FALLING);
                unsafe { std::ptr::write_volatile((bmov + 0xc8) as *mut f64, 490.0); }
                bot.last_jump_ms = now_ms;
            }
        }
        // Out-of-sightline scavenging/roaming waypoint when far from the player so bots explore naturally
        // instead of beelining straight through terrain from 300m away.
        let scavenge_dir = if bot.boss.is_none() && !in_storm && dist > 3_400.0 && now_ms.saturating_sub(bot.last_hurt_ms) > 5_000 {
            let wdx = bot.roam_waypoint[0] - bloc[0];
            let wdy = bot.roam_waypoint[1] - bloc[1];
            let wdist = wdx.hypot(wdy);
            if wdist < 320.0 {
                let h = helios_splitmix64(now_ms ^ ((bidx as u64) << 8));
                let ang = ((h & 0xffff) as f64 / 65535.0) * std::f64::consts::TAU;
                let step = 1_200.0 + (((h >> 16) & 0xffff) as f64 / 65535.0) * 1_600.0;
                // Bias slightly toward safe zone center so scavengers rotate naturally inward.
                bot.roam_waypoint = [
                    bloc[0] + ang.cos() * step * 0.7 + (b_storm_dx / b_storm_dist) * 650.0,
                    bloc[1] + ang.sin() * step * 0.7 + (b_storm_dy / b_storm_dist) * 650.0,
                ];
            }
            let wdx = bot.roam_waypoint[0] - bloc[0];
            let wdy = bot.roam_waypoint[1] - bloc[1];
            let wdist = wdx.hypot(wdy).max(1.0);
            Some((wdx / wdist, wdy / wdist))
        } else {
            None
        };
        // Tier- and personality-scaled aim jitter (Marksman tracks tighter, Easy sprays wider).
        let jitter_phase = ((now_ms / 250) as f64 + (bot.team as f64) * 1.7).sin();
        let yaw_deg = if in_storm {
            b_storm_dy.atan2(b_storm_dx).to_degrees()
        } else if let Some((px, py)) = boss_patrol {
            py.atan2(px).to_degrees()
        } else if let Some((sx, sy)) = scavenge_dir {
            sy.atan2(sx).to_degrees()
        } else {
            dy.atan2(dx).to_degrees() + jitter_phase * bot.tier.aim_jitter_deg() * bot.personality.aim_scale()
        };
        ue5_set_actor_yaw(bot.pawn, yaw_deg);
        // Walk/strafe/flank smoothly using APawn::AddMovementInput (vt + 0x840) scaled by tier, weapon & personality.
        let add_mov = super::read_u64(bvt + 0x840) as usize;
        if add_mov > game && add_mov - game < 0x1200_0000 {
            let (mx, my) = if in_storm {
                (b_storm_dx / b_storm_dist, b_storm_dy / b_storm_dist)
            } else if let Some((px, py)) = boss_patrol {
                (px, py)
            } else if let Some((sx, sy)) = scavenge_dir {
                (sx, sy)
            } else {
                let nx = dx / dist;
                let ny = dy / dist;
                let (base_min, base_max) = bot.weapon.preferred_dist();
                let dscale = bot.personality.dist_scale();
                let min_d = base_min * dscale;
                let max_d = base_max * dscale;
                let learned = if bot.boss.is_none() {
                    let range = bot.weapon.max_range(bot.tier.combat_range());
                    let ready = if now_ms.saturating_sub(bot.last_fire_ms) >= bot.tier.fire_cooldown_ms() { 1.0 } else { 0.0 };
                    let hurt_age = now_ms.saturating_sub(bot.last_hurt_ms) as f32 / 1000.0;
                    let input = super::bot_policy::features(dist as f32, ((min_d + max_d) * 0.5) as f32, range as f32, hp, 0.0, 1.0, ready, hurt_age);
                    super::bot_policy::infer(&input).and_then(|action| super::bot_policy::guided_movement(action, bot.strafe_sign, dist, min_d, max_d))
                } else {
                    None
                };
                let needs_retreat = bot.boss.is_none() && dist < 1_800.0
                    && (hp < 35.0 || (bot.personality == BotPersonality::Looter && hp < 55.0));
                if needs_retreat {
                    (-nx * 0.8 + (-ny) * bot.strafe_sign * 0.5, -ny * 0.8 + nx * bot.strafe_sign * 0.5)
                } else if bot.personality == BotPersonality::Sneaky && dist > min_d {
                    // Wide 55-degree flanking arc around sightlines before engaging!
                    (nx * 0.57 + (-ny) * bot.strafe_sign * 0.82, ny * 0.57 + nx * bot.strafe_sign * 0.82)
                } else if let Some([along, across]) = learned {
                    (nx * along - ny * across, ny * along + nx * across)
                } else if dist > max_d {
                    (nx * 0.85 + (-ny) * bot.strafe_sign * 0.35, ny * 0.85 + nx * bot.strafe_sign * 0.35)
                } else if dist < min_d {
                    (-nx * 0.6 + (-ny) * bot.strafe_sign * 0.8, -ny * 0.6 + nx * bot.strafe_sign * 0.8)
                } else {
                    ((-ny) * bot.strafe_sign, nx * bot.strafe_sign)
                }
            };
            let speed = if boss_patrol.is_some() {
                0.55
            } else {
                (bot.tier.move_scale() * bot.personality.speed_scale()).clamp(0.45, 1.25)
            };
            ue5_drive_bot(bot.pawn, [mx, my], speed);
            ue5_step_bot_locomotion(bot.pawn, &mut bot.last_pos, [mx, my], speed, dt_secs, is_boxfight, ploc[2]);
        }
        // Tier- and weapon-scaled combat range, fire cooldown, and burst duration.
        let elapsed = now_ms.saturating_sub(bot.last_fire_ms);
        let max_range = bot.weapon.max_range(bot.tier.combat_range());
        let min_range = 80.0;
        let fire_cd = if bot.boss.is_some() {
            (bot.tier.fire_cooldown_ms() * 6 / 10).max(280)
        } else if bot.personality == BotPersonality::Aggressive {
            bot.tier.fire_cooldown_ms() * 8 / 10
        } else {
            bot.tier.fire_cooldown_ms()
        };
        let burst_dur = if bot.boss.is_some() {
            bot.tier.burst_ms().max(1_200)
        } else {
            bot.tier.burst_ms()
        };
        if !in_storm && boss_patrol.is_none() && dist > min_range && dist < max_range {
            if !bot.firing && elapsed >= fire_cd {
                let start_fire = super::read_u64(bvt + 0x738) as usize;
                if start_fire > game && start_fire - game < 0x1200_0000 {
                    let f: extern "C" fn(usize, u8) = unsafe { std::mem::transmute(start_fire) };
                    f(bot.pawn, 0);
                    bot.firing = true;
                    bot.last_fire_ms = now_ms;
                }
            } else if bot.firing && elapsed >= burst_dur {
                let stop_fire = super::read_u64(bvt + 0xdf8) as usize;
                if stop_fire > game && stop_fire - game < 0x1200_0000 {
                    let f: extern "C" fn(usize, u8) = unsafe { std::mem::transmute(stop_fire) };
                    f(bot.pawn, 0);
                    bot.firing = false;
                    bot.strafe_sign = -bot.strafe_sign;
                    bot.last_fire_ms = now_ms;
                }
            }
        } else if bot.firing {
            let stop_fire = super::read_u64(bvt + 0xdf8) as usize;
            if stop_fire > game && stop_fire - game < 0x1200_0000 {
                let f: extern "C" fn(usize, u8) = unsafe { std::mem::transmute(stop_fire) };
                f(bot.pawn, 0);
            }
            bot.firing = false;
            bot.last_fire_ms = now_ms;
        }
    }
    let reinforce_req: Option<(BotTier, u8, usize)> = if st.vps_hosted && !is_boxfight {
        UE5_ONLINE_ALIVE.store(u32::from(player_alive), Ordering::Relaxed);
        if let Some(feed) = UE5_ONLINE_VPS_BOTS.lock().ok().and_then(|g| g.clone()) {
            let next_total = feed.total.max(1);
            let next_left = (i32::from(player_alive) + feed.alive.max(0)).max(i32::from(player_alive));
            if st.total_players != next_total || st.players_left != next_left {
                st.total_players = next_total;
                st.players_left = next_left;
                hud_dirty = true;
            }
            if !feed.match_id.is_empty() {
                st.match_id = feed.match_id;
            }
        }
        if let Ok(mut pending) = UE5_ONLINE_VPS_PENDING.lock() {
            if pending.damage > 0.0 {
                apply_storm_damage += pending.damage;
                pending.damage = 0.0;
            }
            if pending.kills > 0 {
                st.player_kills += pending.kills;
                new_player_kills += pending.kills;
                pending.kills = 0;
            }
            if pending.boss_kills > 0 {
                st.boss_loot.credit(pending.boss_kills, now_ms);
                new_boss_kills += pending.boss_kills;
                pending.boss_kills = 0;
            }
        }
        let (fallen, unmatched) = st.boss_loot.settle(now_ms);
        boss_drops.extend(fallen.into_iter().map(|boss| (boss.name, boss.at)));
        if unmatched > 0 {
            st.player_medallions = st.player_medallions.saturating_add(unmatched as u8).min(5);
            super::log(&format!("modern build: boss kill credited without a nearby boss; medallions {}/5", st.player_medallions));
        }
        None
    } else {
        let active_alive = st.bots.iter().filter(|b| b.alive && b.boss.is_none() && b.remote_id == 0 && b.vps_bot_id == 0 && b.team != 3).count() as i32;
        let request = if active_alive < 12
            && !st.reserve_tiers.is_empty()
            && now_ms.saturating_sub(st.last_reinforce_ms) >= 4_000
            && !st.player_eliminated
            && !is_rumble
            && !is_boxfight
        {
            let tier = st.reserve_tiers.pop().unwrap();
            let team = st.next_team_id;
            let skin = st.next_skin_idx;
            st.next_team_id = st.next_team_id.wrapping_add(1).max(4);
            st.next_skin_idx += 1;
            st.last_reinforce_ms = now_ms;
            Some((tier, team, skin))
        } else {
            None
        };
        hud_dirty |= st.refresh_alive_count(active_alive + i32::from(request.is_some()));
        if is_boxfight {
            st.total_players = 2;
            st.players_left = st.players_left.clamp(1, 2);
        }
        request
    };
    let total_players = st.total_players;
    let players_left = st.players_left;
    let bots_left = (players_left - i32::from(player_alive)).max(0);
    if is_rumble && new_player_kills > 0 {
        st.team_ally_score += new_player_kills;
    }
    let trigger_victory = !st.victory_triggered
        && !st.player_eliminated
        && !is_boxfight
        && (if is_rumble {
            st.team_ally_score >= 100
        } else {
            players_left == 1 && total_players > 1
        });
    if trigger_victory {
        st.victory_triggered = true;
        if !st.report_sent && !st.match_id.is_empty() {
            st.report_sent = true;
            match_report = Some((st.match_id.clone(), st.player_kills, 1, total_players));
        }
    }
    drop(guard);

    if rumble_respawn_now {
        let ground = helios_ground(ploc[0], ploc[1]).unwrap_or(HELIOS_UNKNOWN_GROUND);
        let sky = [ploc[0], ploc[1], ground + 3_400.0];
        ue5_set_player_vitals(player_pawn);
        ue5_set_actor_location_only(player_pawn, sky);
        ue5_set_movement_mode(player_pawn, MOVE_FALLING);
        let begin_skydiving = UE5_BEGIN_SKYDIVING.load(Ordering::Relaxed);
        if begin_skydiving != 0 {
            let f: extern "C" fn(usize, u8) = unsafe { std::mem::transmute(begin_skydiving) };
            f(player_pawn, 0);
        }
        ue5_refill_creative_materials(pc, 150);
    }

    for (name, at) in boss_drops {
        ue5_drop_boss_loot(name, at);
    }
    for (bloc, team, pers) in build_wall_reqs {
        let wall = ue5_bot_spawn_defensive_wall(gs, pc, bloc, ploc, team);
        if wall > 0x10000 {
            super::log(&format!(
                "modern build: bot (team={team}, personality={pers}) built defensive wood wall {wall:#x}"
            ));
        }
    }
    for (bpawn, bps, eidx, team, pers) in bot_emote_reqs {
        if let Some(eid) = ue5_bot_play_emote(bpawn, bps, eidx) {
            super::log(&format!(
                "modern build: Main Island bot (team={team}, personality={pers}) emoting {eid}"
            ));
        }
    }

    if restore_landing_vitals {
        ue5_keep_local_player_playing(pc, player_pawn);
    }
    for pawn in storm_downed {
        ue5_force_kill(pawn);
        super::log(&format!("modern build: storm eliminated bot pawn={pawn:#x}"));
    }
    for event in &elim_events {
        ue5_log_or_emit_elim(gs, event);
    }
    if eliminated_now {
        UE5_PLAYER_ELIMINATED.store(1, Ordering::Relaxed);
        ue5_eliminate_player(player_pawn);
        if let Some((mid, kills, place, total)) = match_report {
            report_helios_match_complete_async(mid, kills, place, total);
        }
        ue5_sync_helios_match_hud(gs, total_players, players_left, bots_left);
        return;
    }

    if apply_storm_damage > 0.0 {
        let set_hp = UE5_SET_HEALTH.load(Ordering::Relaxed);
        if set_hp != 0 && player_hp > 0.5 {
            let sfn: extern "C" fn(usize, f32) = unsafe { std::mem::transmute(set_hp) };
            sfn(player_pawn, (player_hp - apply_storm_damage).max(0.0));
        }
    }

    if let Some(new_shield) = apply_player_medallion_shield {
        let set_sh = UE5_SET_SHIELD.load(Ordering::Relaxed);
        if set_sh != 0 {
            let ss: extern "C" fn(usize, f32) = unsafe { std::mem::transmute(set_sh) };
            ss(player_pawn, new_shield);
        }
    }

    if let Some((mid, kills, place, total)) = match_report {
        report_helios_match_complete_async(mid, kills, place, total);
    }

    if let Some((tier, team, skin)) = reinforce_req {
        let roll = helios_splitmix64(now_ms ^ skin as u64);
        let angle = (roll as f64 / u64::MAX as f64) * std::f64::consts::TAU;
        let radius = 2_600.0 + ((roll >> 32) % 2_800) as f64;
        let spawned = ue5_spawn_single_helios_bot(pc, player_pawn, ploc, angle, radius, team, skin, tier, skin, None);
        if let Ok(mut st) = UE5_BOTS_STATE.lock() {
            if let Some(bot) = spawned {
                st.bots.push(bot);
                super::log(&format!("modern build: reserve bot reinforced (tier={tier:?}, team={team}, active={})", st.bots.len()));
            } else {
                st.reserve_tiers.push(tier);
                st.last_reinforce_ms = now_ms.saturating_sub(3_000);
            }
        }
    }

    if new_player_kills > 0 {
        let player_ps = super::read_u64(pc + 0x298) as usize;
        if player_ps > 0x10000 {
            unsafe {
                let ks = (player_ps + 0x10f4) as *mut i32;
                let tks = (player_ps + 0x10f8) as *mut i32;
                std::ptr::write_volatile(ks, std::ptr::read_volatile(ks) + new_player_kills);
                std::ptr::write_volatile(tks, std::ptr::read_volatile(tks) + new_player_kills);
            }
            let on_rep_kills = UE5_ON_REP_KILLS.load(Ordering::Relaxed);
            if on_rep_kills != 0 {
                let f: extern "C" fn(usize) = unsafe { std::mem::transmute(on_rep_kills) };
                f(player_ps);
            }
        }
        // Siphon: Retrora Blitz grants 50 HP/Shield siphon + 50/50/50 mats (cap 500);
        // standard BR grants +50/+30/+20 mats + 25 HP + ammo (plus bonus boss loot!).
        let mat_cap = if helios_blitz_active() { BLITZ_MATERIAL_CAP } else { 999 };
        let (w_gain, s_gain, m_gain) = if helios_blitz_active() {
            (50 * new_player_kills + 50 * new_boss_kills, 50 * new_player_kills + 70 * new_boss_kills, 50 * new_player_kills + 80 * new_boss_kills)
        } else {
            (50 * new_player_kills + 50 * new_boss_kills, 30 * new_player_kills + 70 * new_boss_kills, 20 * new_player_kills + 80 * new_boss_kills)
        };
        let _ = ue5_add_item_count(pc, 0x2801_0015, w_gain, mat_cap);
        let _ = ue5_add_item_count(pc, 0x2801_0016, s_gain, mat_cap);
        let _ = ue5_add_item_count(pc, 0x2801_0017, m_gain, mat_cap);
        let _ = ue5_add_item_count(pc, 0x2801_0019, 30 * new_player_kills + 30 * new_boss_kills, 999);
        let _ = ue5_add_item_count(pc, 0x2801_001b, 4 * new_player_kills + 8 * new_boss_kills, 999);
        let pvt = super::read_u64(player_pawn) as usize;
        let get_hp = if pvt > 0x10000 { super::read_u64(pvt + 0xda0) as usize } else { 0 };
        let set_hp = UE5_SET_HEALTH.load(Ordering::Relaxed);
        let set_sh = UE5_SET_SHIELD.load(Ordering::Relaxed);
        if get_hp > game && get_hp - game < 0x1200_0000 && set_hp != 0 {
            let gfn: extern "C" fn(usize) -> f32 = unsafe { std::mem::transmute(get_hp) };
            let sfn: extern "C" fn(usize, f32) = unsafe { std::mem::transmute(set_hp) };
            let cur_hp = gfn(player_pawn);
            if cur_hp > 0.0 {
                let siphon_total = if helios_blitz_active() { 100.0 } else { 25.0 } * new_player_kills as f32;
                let hp_needed = (100.0 - cur_hp).max(0.0);
                let hp_gain = siphon_total.min(hp_needed);
                if hp_gain > 0.0 {
                    sfn(player_pawn, (cur_hp + hp_gain).min(100.0));
                }
                let overflow_shield = (siphon_total - hp_gain).max(0.0);
                if helios_blitz_active() && overflow_shield > 0.0 && set_sh != 0 {
                    let cur_sh = ue5_pawn_shield(player_pawn).unwrap_or(0.0);
                    let ss: extern "C" fn(usize, f32) = unsafe { std::mem::transmute(set_sh) };
                    ss(player_pawn, (cur_sh + overflow_shield).min(100.0));
                }
            }
        }
    }
    if hud_dirty {
        ue5_sync_helios_match_hud(gs, total_players, players_left, bots_left);
    } else if player_alive {
        ue5_ensure_helios_hud_synced(gs, total_players, players_left);
    }
    if trigger_victory {
        let player_ps = super::read_u64(pc + 0x298) as usize;
        if gs > 0x10000 && player_ps > 0x10000 {
            unsafe {
                std::ptr::write_volatile((gs + 0x1720) as *mut usize, player_ps);
                std::ptr::write_volatile((gs + 0x1738) as *mut i32, 3);
            }
            let on_rep_win = UE5_ON_REP_WINNING_PS.load(Ordering::Relaxed);
            if on_rep_win != 0 {
                let f: extern "C" fn(usize) = unsafe { std::mem::transmute(on_rep_win) };
                f(gs);
            }
        }
        let pc_vt = super::read_u64(pc) as usize;
        let notify_won = if pc_vt > 0x10000 { super::read_u64(pc_vt + 0x2cc8) as usize } else { 0 };
        if notify_won > game && notify_won - game < 0x1200_0000 {
            let f: extern "C" fn(usize, usize, usize, u8) = unsafe { std::mem::transmute(notify_won) };
            f(pc, player_pawn, 0, 0);
        }
        super::log("modern build: VICTORY ROYALE triggered on Helios_Terrain (players_left=1)");
    }
}

fn ue5_is_a(obj: usize, target_cls: usize) -> bool {
    if obj <= 0x10000 || target_cls <= 0x10000 {
        return false;
    }
    let mut cls = super::read_u64(obj + 0x10) as usize; // UObject::ClassPrivate
    for _ in 0..24 {
        if cls <= 0x10000 {
            return false;
        }
        if cls == target_cls {
            return true;
        }
        cls = super::read_u64(cls + 0x40) as usize; // UStruct::SuperStruct
    }
    false
}

fn ue5_add_item_count(pc: usize, target_guid_word: u32, delta: i32, max_cap: i32) -> i32 {
    let inv = super::read_u64(pc + 0x1cc0) as usize;
    if inv <= 0x10000 || delta <= 0 {
        return -1;
    }
    let entries_ptr = super::read_u64(inv + 0x2d8 + 0x108) as usize;
    let entries_num = (super::read_u64(inv + 0x2d8 + 0x110) & 0xffff_ffff) as usize;
    let mut updated = -1i32;
    if entries_ptr > 0x10000 && entries_num <= 256 {
        for i in 0..entries_num {
            let e = entries_ptr + i * 0x1a8;
            let g = unsafe { std::ptr::read_volatile((e + 0x68) as *const Ue5Guid) };
            if g.0[0] == target_guid_word {
                let count = unsafe { std::ptr::read_volatile((e + 0x0c) as *const i32) };
                let next = (count + delta).min(max_cap);
                if next <= count {
                    return -1;
                }
                updated = next;
                unsafe {
                    std::ptr::write_volatile((e + 0x0c) as *mut i32, updated);
                    let rk = (e + 0x04) as *mut i32;
                    std::ptr::write_volatile(rk, std::ptr::read_volatile(rk).wrapping_add(1));
                }
                break;
            }
        }
    }
    if updated < 0 {
        return -1;
    }
    let items_ptr = super::read_u64(inv + 0x2d8 + 0x168) as usize;
    let items_num = (super::read_u64(inv + 0x2d8 + 0x170) & 0xffff_ffff) as usize;
    if items_ptr > 0x10000 && items_num <= 256 {
        for i in 0..items_num {
            let item = super::read_u64(items_ptr + i * 8) as usize;
            if item > 0x10000 {
                let g = unsafe { std::ptr::read_volatile((item + 0xe0 + 0x68) as *const Ue5Guid) };
                if g.0[0] == target_guid_word {
                    unsafe {
                        std::ptr::write_volatile((item + 0xe0 + 0x0c) as *mut i32, updated);
                        let rk = (item + 0xe0 + 0x04) as *mut i32;
                        std::ptr::write_volatile(rk, std::ptr::read_volatile(rk).wrapping_add(1));
                    }
                    break;
                }
            }
        }
    }
    updated
}

extern "C" fn ue5_server_attempt_interact_wrapper(
    comp: usize,
    receiving_actor: usize,
    interact_comp: usize,
    interact_type: u8,
    optional_obj: usize,
    interaction_being_attempted: u8,
    request_id: i32,
) {
    if comp > 0x10000 && receiving_actor > 0x10000 && UE5_BROWSE_FIRED.load(Ordering::Relaxed) != 0 && helios_creative_active() {
        let btn_action = UE5_CREATIVE_BUTTONS
            .lock()
            .ok()
            .and_then(|list| list.iter().find(|(actor, _)| *actor == receiving_actor).map(|(_, a)| *a));
        if let Some(action) = btn_action {
            let pc = UE5_PLAYER_CONTROLLER.load(Ordering::Relaxed);
            let pawn = UE5_LOCAL_PAWN.load(Ordering::Relaxed);
            match action {
                CreativeButtonAction::ResetBuilds => {
                    let cleared = destroy_creative_temp_builds();
                    if pc > 0x10000 {
                        ue5_refill_creative_materials(pc, CREATIVE_MATERIAL_CAP);
                        ue5_refill_creative_ammo(pc, 999);
                    }
                    if pawn > 0x10000 {
                        ue5_set_player_vitals(pawn);
                    }
                    super::log(&format!("modern build: Creative Reset Button pressed (cleared={cleared} builds, refilled mats/ammo/HP)"));
                }
                CreativeButtonAction::RestockWeapons => {
                    UE5_CREATIVE_LOOT_SPAWNED.store(0, Ordering::Relaxed);
                    UE5_BUILDFIGHT_LOOT_SPAWNED.store(0, Ordering::Relaxed);
                    if pc > 0x10000 {
                        ue5_refill_creative_ammo(pc, 999);
                    }
                    if helios_playlist_is_boxfight(&helios_current_playlist()) {
                        ensure_buildfight_weapon_racks();
                        super::log("modern build: 1v1 Restock Button pressed -> weapon racks refreshed");
                    } else {
                        ensure_creative_weapon_wall();
                        super::log("modern build: Creative Restock Button pressed -> weapon wall refreshed");
                    }
                }
            }
            return;
        }
    }
    if comp > 0x10000 && receiving_actor > 0x10000 && UE5_BROWSE_FIRED.load(Ordering::Relaxed) != 0 && !helios_real_creative_active() {
        let container_cls = UE5_BUILDING_CONTAINER_CLS.load(Ordering::Relaxed);
        if ue5_is_a(receiving_actor, container_cls) {
            let searched_ptr = (receiving_actor + 0xd92) as *mut u8;
            let searched = unsafe { std::ptr::read_volatile(searched_ptr) };
            if (searched & 0x04) == 0 {
                let looter = UE5_LOCAL_PAWN.load(Ordering::Relaxed);
                let dropped = ue5_spawn_container_loot(receiving_actor, looter);
                if dropped == 0 {
                    let cls = super::object_name(ue5_object_class(receiving_actor));
                    if !cls.contains("Chest") && !cls.contains("Ammo") {
                        // Fall through to native handling for safes, coolers, produce boxes, supply drops, etc.
                        let real = REAL_UE5_SERVER_ATTEMPT_INTERACT.load(Ordering::Relaxed);
                        if real != 0 {
                            let f: extern "C" fn(usize, usize, usize, u8, usize, u8, i32) = unsafe { std::mem::transmute(real) };
                            f(comp, receiving_actor, interact_comp, interact_type, optional_obj, interaction_being_attempted, request_id);
                        }
                        return;
                    }
                    super::log(&format!(
                        "modern build: container {cls} had no drops; left closed"
                    ));
                    return;
                }
                unsafe { std::ptr::write_volatile(searched_ptr, std::ptr::read_volatile(searched_ptr) | 0x04); }
                let actor_vt = super::read_u64(receiving_actor) as usize;
                let game = GAME.load(Ordering::Relaxed);
                if actor_vt > 0x10000 {
                    let on_rep_searched = super::read_u64(actor_vt + 0x1098) as usize;
                    if on_rep_searched > game && on_rep_searched - game < 0x1200_0000 {
                        let f: extern "C" fn(usize) = unsafe { std::mem::transmute(on_rep_searched) };
                        f(receiving_actor);
                    }
                    let bounce = super::read_u64(actor_vt + 0x10b0) as usize;
                    if bounce > game && bounce - game < 0x1200_0000 {
                        let f: extern "C" fn(usize) = unsafe { std::mem::transmute(bounce) };
                        f(receiving_actor);
                    }
                }
                super::log(&format!(
                    "modern build: container {} opened -> {dropped} pickups",
                    super::object_name(ue5_object_class(receiving_actor))
                ));
                return;
            }
        }
        super::log(&format!(
            "modern build: ServerAttemptInteract(actor={receiving_actor:#x}, type={interact_type}, req={request_id})"
        ));
    }
    let real = REAL_UE5_SERVER_ATTEMPT_INTERACT.load(Ordering::Relaxed);
    if real != 0 {
        let f: extern "C" fn(usize, usize, usize, u8, usize, u8, i32) = unsafe { std::mem::transmute(real) };
        f(comp, receiving_actor, interact_comp, interact_type, optional_obj, interaction_being_attempted, request_id);
    }
}

fn hook_interact_component_vtable_once() {
    let cls = static_load_ue5_object("/Script/FortniteGame.FortControllerComponent_Interaction");
    let container_cls = static_load_ue5_object("/Script/FortniteGame.BuildingContainer");
    if container_cls > 0x10000 {
        UE5_BUILDING_CONTAINER_CLS.store(container_cls, Ordering::Relaxed);
    }
    if cls <= 0x10000 {
        return;
    }
    // Locate UClass::ClassDefaultObject cleanly by scanning +0x100..+0x150 for the UObject whose ClassPrivate (+0x10) == cls.
    let mut cdo = 0usize;
    for off in (0x100usize..=0x150usize).step_by(8) {
        let cand = super::read_u64(cls + off) as usize;
        if cand > 0x10000 && super::read_u64(cand + 0x10) as usize == cls {
            cdo = cand;
            break;
        }
    }
    if cdo <= 0x10000 {
        return;
    }
    let vt = super::read_u64(cdo) as usize;
    if vt <= 0x10000 || UE5_HOOKED_INTERACT_VT.swap(vt, Ordering::Relaxed) == vt {
        return;
    }
    let game = GAME.load(Ordering::Relaxed);
    let slot_ptr = (vt + 0x568) as *mut usize;
    let orig = unsafe { std::ptr::read_volatile(slot_ptr) };
    let wrapper = ue5_server_attempt_interact_wrapper as *const () as usize;
    if orig > game && orig - game < 0x1200_0000 && orig != wrapper {
        unsafe {
            let mut old = 0u32;
            if VirtualProtect(slot_ptr as *mut std::ffi::c_void, 8, 0x04, &mut old) != 0 {
                REAL_UE5_SERVER_ATTEMPT_INTERACT.store(orig, Ordering::Relaxed);
                std::ptr::write_volatile(slot_ptr, wrapper);
                VirtualProtect(slot_ptr as *mut std::ffi::c_void, 8, old, &mut old);
            }
        }
        super::log(&format!(
            "modern build: hooked InteractionComponent vtable {vt:#x} (ServerAttemptInteract={orig:#x}, container_cls={container_cls:#x})"
        ));
    }
}

fn ue5_find_marker_component_on_pc(pc: usize, marker_cls: usize) -> (usize, Option<usize>) {
    if !ue5_canonical_ptr(pc) || !ue5_canonical_ptr(marker_cls) {
        return (0, None);
    }
    for off in (0x28usize..0x4000).step_by(8) {
        let cand = super::read_u64(pc + off);
        if ue5_canonical_ptr(cand) && ue5_is_object_alive(cand) && ue5_is_a(cand, marker_cls) {
            let outer = super::read_u64(cand + 0x20);
            let owner = super::read_u64(cand + 0x90);
            if outer == pc || owner == pc {
                return (cand, Some(off));
            }
        }
    }
    let objects = UE5_GUOBJECT_ARRAY_OBJECTS.load(Ordering::Relaxed);
    let count = if ue5_canonical_ptr(objects) {
        super::read_u64(objects + 0x14) as u32 as usize
    } else {
        0
    };
    let chunks = if count > 0 { super::read_u64(objects) } else { 0 };
    if !ue5_canonical_ptr(chunks) {
        return (0, None);
    }
    let mut cursor = 0usize;
    while cursor < count {
        let (range, _) = next_scan_range(cursor, count, ZIPLINE_SCAN_STEP);
        cursor = range.end;
        let chunk = super::read_u64(chunks + (range.start >> 16) * 8);
        if !ue5_canonical_ptr(chunk) {
            continue;
        }
        let items = super::read_bytes(chunk + (range.start & 0xffff) * 24, range.len() * 24);
        for item in items.chunks_exact(24) {
            let obj = usize::from_le_bytes(item[..8].try_into().unwrap_or_default());
            let flags = u32::from_le_bytes(item[8..12].try_into().unwrap_or_default());
            if !ue5_canonical_ptr(obj) || flags & (UE5_FLAG_GARBAGE | UE5_FLAGS_UNREACHABLE) != 0 {
                continue;
            }
            let obj_flags = super::read_u64(obj + 0x08) as u32;
            if obj_flags & UE5_TEMPLATE_FLAGS != 0 || !ue5_is_a(obj, marker_cls) {
                continue;
            }
            let outer = super::read_u64(obj + 0x20);
            let owner = super::read_u64(obj + 0x90);
            if outer == pc || owner == pc {
                return (obj, None);
            }
        }
    }
    (0, None)
}

extern "C" fn ue5_marker_slot_4a0_wrapper(
    this: usize,
    arg1: usize,
    arg2: usize,
    arg3: usize,
) -> usize {
    static LOGGED: AtomicU32 = AtomicU32::new(0);
    if LOGGED.fetch_add(1, Ordering::Relaxed) < 32 {
        let owner = if ue5_canonical_ptr(this) { super::read_u64(this + 0x90) } else { 0 };
        super::log(&format!(
            "modern build: AthenaMarkerComponent+0x4a0 called this={this:#x} owner={owner:#x} a1={arg1:#x} a2={arg2:#x} a3={arg3:#x}"
        ));
    }
    let real = REAL_UE5_MARKER_SLOT_4A0.load(Ordering::Relaxed);
    if real != 0 {
        let f: extern "C" fn(usize, usize, usize, usize) -> usize = unsafe { std::mem::transmute(real) };
        f(this, arg1, arg2, arg3)
    } else {
        0
    }
}

fn hook_marker_component_vtable_once(cdo_vt: usize) {
    if !ue5_canonical_ptr(cdo_vt) || UE5_HOOKED_MARKER_VT.swap(cdo_vt, Ordering::Relaxed) == cdo_vt {
        return;
    }
    let game = GAME.load(Ordering::Relaxed);
    let wrapper = ue5_marker_slot_4a0_wrapper as *const () as usize;
    let orig = unsafe { std::ptr::read_volatile((cdo_vt + 0x4a0) as *const usize) };
    if orig <= game || orig.saturating_sub(game) >= 0x1200_0000 || orig == wrapper {
        super::log(&format!(
            "modern build: AthenaMarkerComponent+0x4a0 skip hook vt={cdo_vt:#x} orig={orig:#x}"
        ));
        return;
    }
    REAL_UE5_MARKER_SLOT_4A0.store(orig, Ordering::Relaxed);
    write_pointer_patch(cdo_vt + 0x4a0, wrapper);
    super::log(&format!(
        "modern build: hooked AthenaMarkerComponent+0x4a0 vt={cdo_vt:#x} orig={orig:#x} (rva={:#x})",
        orig - game
    ));
}

const MARKER_ROLE_GUARDS: &[(&str, usize, [u8; 13])] = &[
    // `cmp byte ptr [reg + 0x14c], 3 ; je rel32` — client prediction exits early on Helios
    // because the local player controller runs with `Role == ROLE_Authority (3)`.
    ("AddOrUpdateMarker", 0x86aa84d, [0x80, 0xbd, 0x4c, 0x01, 0x00, 0x00, 0x03, 0x0f, 0x84, 0x18, 0x01, 0x00, 0x00]),
    ("MarkActorOnClient", 0x86b06fa, [0x80, 0xbf, 0x4c, 0x01, 0x00, 0x00, 0x03, 0x0f, 0x84, 0xaa, 0x00, 0x00, 0x00]),
    ("WorldPing", 0x86a9216, [0x80, 0xbf, 0x4c, 0x01, 0x00, 0x00, 0x03, 0x0f, 0x84, 0xaf, 0x07, 0x00, 0x00]),
    ("RemoveMarkerInstance", 0x8699fee, [0x80, 0xbb, 0x4c, 0x01, 0x00, 0x00, 0x03, 0x0f, 0x84, 0x9f, 0x00, 0x00, 0x00]),
    ("MarkerCleanup", 0x869a2ce, [0x80, 0xbd, 0x4c, 0x01, 0x00, 0x00, 0x03, 0x0f, 0x84, 0x98, 0x00, 0x00, 0x00]),
];
static MARKER_ROLE_GUARDS_PATCHED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

fn patch_marker_role_guards_once(game: usize) {
    if game <= 0x10000 || MARKER_ROLE_GUARDS_PATCHED.swap(true, Ordering::Relaxed) {
        return;
    }
    let mut patched = 0usize;
    let mut skipped = Vec::new();
    for &(name, rva, expected) in MARKER_ROLE_GUARDS {
        let site = game + rva;
        let actual = super::read_bytes(site, expected.len());
        if actual == expected {
            if write_code_patch(site + 7, &[0x90; 6]) {
                patched += 1;
            } else {
                skipped.push(format!("{name}(wp)"));
            }
        } else if actual.len() == expected.len() && actual[7..] == [0x90; 6] {
            patched += 1;
        } else {
            skipped.push(format!("{name}(sig)"));
        }
    }
    super::log(&format!(
        "modern build: AthenaMarkerComponent Role==3 guards patched={patched}/{} skipped={skipped:?}",
        MARKER_ROLE_GUARDS.len()
    ));
}

fn ue5_ensure_marker_player_id(pc: usize) -> i32 {
    let ps = super::read_u64(pc + 0x298) as usize;
    if !ue5_canonical_ptr(ps) {
        return 0;
    }
    let cur = unsafe { std::ptr::read_volatile((ps + 0x294) as *const i32) };
    if cur == 0 {
        unsafe { std::ptr::write_volatile((ps + 0x294) as *mut i32, 1); }
        super::log(&format!("modern build: PlayerState->PlayerId (+0x294) was 0 on ps={ps:#x}; set to 1 for map pings"));
        1
    } else {
        cur
    }
}

fn ue5_probe_marker_component_once(pc: usize) {
    if !ue5_canonical_ptr(pc) {
        return;
    }
    let _player_id = ue5_ensure_marker_player_id(pc);
    if UE5_MARKER_DIAG_FOR_PC.swap(pc, Ordering::Relaxed) == pc {
        return;
    }
    let cls = static_load_ue5_object_once("/Script/FortniteGame.AthenaMarkerComponent");
    let mut cdo = 0usize;
    if ue5_canonical_ptr(cls) {
        for off in (0x100usize..=0x150usize).step_by(8) {
            let cand = super::read_u64(cls + off);
            if ue5_canonical_ptr(cand) && super::read_u64(cand + 0x10) == cls {
                cdo = cand;
                break;
            }
        }
    }
    let game = GAME.load(Ordering::Relaxed);
    patch_marker_role_guards_once(game);
    let cdo_vt = if ue5_canonical_ptr(cdo) { super::read_u64(cdo) } else { 0 };
    let cdo_vt_rva = cdo_vt.checked_sub(game).filter(|&r| r < 0x1200_0000).unwrap_or(0);
    let (comp, pc_off) = ue5_find_marker_component_on_pc(pc, cls);
    let inst_vt = if ue5_canonical_ptr(comp) { super::read_u64(comp) } else { 0 };
    let outer = if ue5_canonical_ptr(comp) { super::read_u64(comp + 0x20) } else { 0 };
    let owner = if ue5_canonical_ptr(comp) { super::read_u64(comp + 0x90) } else { 0 };
    let pc_role = super::read_bytes(pc + 0x14c, 1).first().copied().unwrap_or(0xff);
    let owner_role = if ue5_canonical_ptr(owner) {
        super::read_bytes(owner + 0x14c, 1).first().copied().unwrap_or(0xff)
    } else {
        0xff
    };
    let comp_cls_name = if ue5_canonical_ptr(comp) {
        super::object_name(ue5_object_class(comp))
    } else {
        "none".to_string()
    };
    let pc_off_str = pc_off.map_or_else(|| "none".to_string(), |o| format!("+{o:#x}"));
    super::log(&format!(
        "modern build: AthenaMarkerComponent probe pc={pc:#x} pc_role={pc_role} player_id={_player_id} cls={cls:#x} cdo={cdo:#x} cdo_vt={cdo_vt:#x} (rva={cdo_vt_rva:#x}) exists={} comp={comp:#x} class={comp_cls_name} pc_off={pc_off_str} inst_vt={inst_vt:#x} outer={outer:#x} owner={owner:#x} owner_role={owner_role}",
        comp != 0
    ));
    hook_marker_component_vtable_once(cdo_vt as usize);
}

fn hook_pc_vtable_once(pc: usize) {
    if pc <= 0x10000 {
        return;
    }
    let vt = super::read_u64(pc) as usize;
    if vt <= 0x10000 || UE5_HOOKED_PC_VT.swap(vt, Ordering::Relaxed) == vt {
        return;
    }
    unsafe {
        // Real _Implementation slots verified from AFortPlayerControllerAthena exec thunks:
        // +0xfb0 ServerPlayEmoteItem, +0x1150 ServerExecuteInventoryItem, +0x1230 ServerRepairBuildingActor,
        // +0x1250 ServerCreateBuildingActor, +0x1260 ServerEditBuildingActor, +0x1278 ServerEndEditingBuildingActor,
        // +0x1288 ServerBeginEditingBuildingActor, +0x13d0 ServerReturnToMainMenu.
        for (slot_off, wrapper, saved) in [
            (0x0fb0usize, ue5_server_play_emote_item_wrapper as *const () as usize, &REAL_UE5_SERVER_PLAY_EMOTE),
            (0x1f18usize, ue5_play_emote_item_wrapper as *const () as usize, &REAL_UE5_PLAY_EMOTE_ITEM),
            (0x1cf8usize, ue5_pc_override_loadout_wrapper as *const () as usize, &REAL_UE5_PC_OVERRIDE_LOADOUT),
            (0x1150usize, ue5_server_execute_inventory_item_wrapper as *const () as usize, &REAL_UE5_SERVER_EXEC_INV),
            (0x1230usize, ue5_server_repair_building_wrapper as *const () as usize, &REAL_UE5_SERVER_REPAIR_BUILD),
            (0x1250usize, ue5_server_create_building_actor_wrapper as *const () as usize, &REAL_UE5_SERVER_CREATE_BUILD),
            (0x1260usize, ue5_server_edit_building_wrapper as *const () as usize, &REAL_UE5_SERVER_EDIT_BUILD),
            (0x1278usize, ue5_server_end_edit_wrapper as *const () as usize, &REAL_UE5_SERVER_END_EDIT),
            (0x1288usize, ue5_server_begin_edit_wrapper as *const () as usize, &REAL_UE5_SERVER_BEGIN_EDIT),
            (0x13d0usize, ue5_server_return_to_main_menu_wrapper as *const () as usize, &REAL_UE5_SERVER_RETURN_MENU),
        ] {
            let slot_ptr = (vt + slot_off) as *mut usize;
            let orig = std::ptr::read_volatile(slot_ptr);
            if orig > 0x10000 && orig != wrapper {
                let mut old = 0u32;
                if VirtualProtect(slot_ptr as *mut std::ffi::c_void, 8, 0x04, &mut old) != 0 {
                    saved.store(orig, Ordering::Relaxed);
                    std::ptr::write_volatile(slot_ptr, wrapper);
                    VirtualProtect(slot_ptr as *mut std::ffi::c_void, 8, old, &mut old);
                }
            }
        }
    }
    super::log(&format!(
        "modern build: hooked PC vtable {vt:#x} (ServerPlayEmoteItem={:#x}, PlayEmoteItem={:#x}, OverrideCosmeticLoadout={:#x}, ServerExecuteInventoryItem={:#x}, ServerCreateBuildingActor={:#x}, ServerEditBuildingActor={:#x}, ServerReturnToMainMenu={:#x})",
        REAL_UE5_SERVER_PLAY_EMOTE.load(Ordering::Relaxed),
        REAL_UE5_PLAY_EMOTE_ITEM.load(Ordering::Relaxed),
        REAL_UE5_PC_OVERRIDE_LOADOUT.load(Ordering::Relaxed),
        REAL_UE5_SERVER_EXEC_INV.load(Ordering::Relaxed),
        REAL_UE5_SERVER_CREATE_BUILD.load(Ordering::Relaxed),
        REAL_UE5_SERVER_EDIT_BUILD.load(Ordering::Relaxed),
        REAL_UE5_SERVER_RETURN_MENU.load(Ordering::Relaxed)
    ));
    hook_interact_component_vtable_once();
}

/// Completes post-spawn 28.01 character customization (real skin + AnimBP instead of fallback A-pose),
/// grants GAS_AthenaPlayer abilities, populates WorldInventory (pickaxe, building tools, mats, weapons),
/// equips the pickaxe, and wires hotbar switching + Return to Lobby on `Helios_Terrain`.
fn apply_helios_player_setup(gm: usize, gs: usize, pc: usize, pawn: usize) {
    ue5_start_match_music(pc);
    if UE5_PAWN_SETUP_FOR.swap(pawn, Ordering::Relaxed) == pawn {
        return;
    }
    if gm > 0x10000 {
        let _ = ue5_tarray_push_ptr(gm + 0xfd8, pc); // AFortGameModeAthena::AlivePlayers
    }
    if gs > 0x10000 {
        UE5_CURRENT_GS.store(gs, Ordering::Relaxed);
        let alive_total = if helios_creative_active() {
            if helios_playlist_is_boxfight(&helios_current_playlist()) { 2 } else { 1 }
        } else {
            1 + resolve_current_helios_bot_plan().count as i32
        };
        ue5_sync_helios_match_hud(gs, alive_total, alive_total, (alive_total - 1).max(0));
        ue5_init_helios_map(gs, pc);
        UE5_HUD_SYNC_AT_MS.store(super::now_ms() + 3_000, Ordering::Relaxed);
    }
    let ps = super::read_u64(pc + 0x298) as usize;
    let mut cosmetic_pickaxe = super::read_u64(pc + 0x1e40 + 0x40) as usize;
    let mut cosmetic_char = super::read_u64(pc + 0x1e40 + 0x48) as usize;
    // Fetch & apply the player's actual equipped Chapter 5 Locker skin & pickaxe from Retrora's MCP loadout!
    let equipped = UE5_EQUIPPED_LOADOUT
        .lock()
        .ok()
        .and_then(|g| g.clone())
        .or_else(fetch_equipped_loadout_now);
    let mut applied_char_id = String::new();
    let mut applied_pickaxe_id = String::new();
    if let Some(eq) = &equipped {
        if !eq.character.is_empty() {
            let loaded_char = load_ue5_cosmetic_def(
                &eq.character,
                &[
                    "/BRCosmetics/Athena/Items/Cosmetics/Characters",
                    "/Game/Athena/Items/Cosmetics/Characters",
                ],
            );
            if loaded_char > 0x10000 {
                cosmetic_char = loaded_char;
                applied_char_id = eq.character.clone();
                unsafe {
                    std::ptr::write_volatile((pc + 0x1e40 + 0x48) as *mut usize, loaded_char);
                }
            }
        }
        if !eq.pickaxe.is_empty() {
            let loaded_pickaxe = load_ue5_cosmetic_def(
                &eq.pickaxe,
                &[
                    "/BRCosmetics/Athena/Items/Cosmetics/Pickaxes",
                    "/Game/Athena/Items/Cosmetics/PickAxes",
                    "/BRCosmetics/Athena/Items/Cosmetics/PickAxes",
                ],
            );
            if loaded_pickaxe > 0x10000 {
                cosmetic_pickaxe = loaded_pickaxe;
                applied_pickaxe_id = eq.pickaxe.clone();
            }
        }
    }
    // Populate CosmeticLoadoutPC (`pc + 0x1e40`) AND AFortPlayerPawn's Base/Applied/CosmeticLoadout
    // (`pawn + 0x2dd8`, `0x2f48`, `0x3138`) with all equipped cosmetics & Locker Emotes (Hoppin Dih, etc.)
    // so both the pawn customization AND the in-match `FortEmotePicker` (`B`) display all 6 Locker Emotes.
    let mut loaded_glider = 0usize;
    let mut loaded_backpack = 0usize;
    let mut loaded_contrail = 0usize;
    if let Some(eq) = &equipped {
        if !eq.glider.is_empty() {
            loaded_glider = load_ue5_cosmetic_def(
                &eq.glider,
                &[
                    "/BRCosmetics/Athena/Items/Cosmetics/Gliders",
                    "/Game/Athena/Items/Cosmetics/Gliders",
                ],
            );
        }
        if !eq.backpack.is_empty() {
            loaded_backpack = load_ue5_cosmetic_def(
                &eq.backpack,
                &[
                    "/BRCosmetics/Athena/Items/Cosmetics/Backpacks",
                    "/Game/Athena/Items/Cosmetics/Backpacks",
                ],
            );
        }
        if !eq.contrail.is_empty() {
            loaded_contrail = load_ue5_cosmetic_def(
                &eq.contrail,
                &[
                    "/BRCosmetics/Athena/Items/Cosmetics/Contrails",
                    "/Game/Athena/Items/Cosmetics/Contrails",
                ],
            );
        }
    }
    let has_equipped_emotes = equipped.as_ref().is_some_and(|eq| !eq.emotes.is_empty());
    let emote_ids: Vec<String> = equipped
        .as_ref()
        .filter(|eq| !eq.emotes.is_empty())
        .map(|eq| eq.emotes.clone())
        .unwrap_or_else(|| {
            helios_fallback_emote_ids()
                .into_iter()
                .map(str::to_string)
                .collect()
        });
    let mut dance_defs: Vec<(String, usize)> = Vec::new();
    for eid in emote_ids.iter().take(6) {
        let def = load_helios_emote_def(eid);
        if ue5_canonical_ptr(def) {
            let clean_id = normalize_cosmetic_asset_id(eid).unwrap_or(eid).to_string();
            if clean_id.eq_ignore_ascii_case("EID_DanceMoves") {
                UE5_FALLBACK_DANCE_DEF.store(def, Ordering::Relaxed);
            }
            dance_defs.push((clean_id, def));
        }
    }
    if dance_defs.is_empty() && has_equipped_emotes {
        for fallback in helios_fallback_emote_ids() {
            let def = load_helios_emote_def(fallback);
            if ue5_canonical_ptr(def) {
                if fallback.eq_ignore_ascii_case("EID_DanceMoves") {
                    UE5_FALLBACK_DANCE_DEF.store(def, Ordering::Relaxed);
                }
                dance_defs.push((fallback.to_string(), def));
            }
        }
    }
    if !ue5_canonical_ptr(UE5_FALLBACK_DANCE_DEF.load(Ordering::Relaxed)) {
        let dm = load_helios_emote_def("EID_DanceMoves");
        if ue5_canonical_ptr(dm) {
            ue5_add_to_root(dm);
            UE5_FALLBACK_DANCE_DEF.store(dm, Ordering::Relaxed);
        }
    }
    for &(_, def) in &dance_defs {
        ue5_add_to_root(def);
    }
    if let Ok(mut slot) = UE5_EQUIPPED_DANCE_DEFS.lock() {
        *slot = dance_defs.clone();
    }
    if cosmetic_char > 0x10000 {
        ue5_add_to_root(cosmetic_char);
        UE5_EQUIPPED_CHAR_DEF.store(cosmetic_char, Ordering::Relaxed);
    }
    if cosmetic_pickaxe > 0x10000 {
        ue5_add_to_root(cosmetic_pickaxe);
        UE5_EQUIPPED_PICKAXE_DEF.store(cosmetic_pickaxe, Ordering::Relaxed);
    }
    if loaded_glider > 0x10000 {
        ue5_add_to_root(loaded_glider);
        UE5_EQUIPPED_GLIDER_DEF.store(loaded_glider, Ordering::Relaxed);
    }
    if loaded_backpack > 0x10000 {
        ue5_add_to_root(loaded_backpack);
        UE5_EQUIPPED_BACKPACK_DEF.store(loaded_backpack, Ordering::Relaxed);
    }
    if loaded_contrail > 0x10000 {
        ue5_add_to_root(loaded_contrail);
        UE5_EQUIPPED_CONTRAIL_DEF.store(loaded_contrail, Ordering::Relaxed);
    }
    UE5_EMOTE_CYCLE_IDX.store(0, Ordering::Relaxed);
    let dances_loaded = dance_defs.len() as u32;
    for loadout_base in [pc + 0x1e40, pawn + 0x2dd8, pawn + 0x2f48, pawn + 0x3138] {
        unsafe {
            if cosmetic_char > 0x10000 {
                std::ptr::write_volatile((loadout_base + 0x48) as *mut usize, cosmetic_char);
            }
            if cosmetic_pickaxe > 0x10000 {
                std::ptr::write_volatile((loadout_base + 0x40) as *mut usize, cosmetic_pickaxe);
            }
            if loaded_glider > 0x10000 {
                std::ptr::write_volatile((loadout_base + 0x38) as *mut usize, loaded_glider);
            }
            if loaded_backpack > 0x10000 {
                std::ptr::write_volatile((loadout_base + 0x68) as *mut usize, loaded_backpack);
            }
            if loaded_contrail > 0x10000 {
                std::ptr::write_volatile((loadout_base + 0x30) as *mut usize, loaded_contrail);
            }
        }
        let _ = ue5_sync_dance_array(loadout_base + 0x98, &dance_defs);
    }
    if cosmetic_char > 0x10000 {
        unsafe {
            std::ptr::write_volatile((pawn + PAWN_LOADOUT_READY) as *mut u8, 1);
            let ready = (pc + CONTROLLER_LOADOUT_READY) as *mut u8;
            std::ptr::write_volatile(ready, std::ptr::read_volatile(ready) | 1);
        }
    }
    if UE5_GAB_EMOTE_CLS.load(Ordering::Relaxed) <= 0x10000 {
        let gab = static_load_ue5_object("/Game/Abilities/Emotes/GAB_Emote_Generic.GAB_Emote_Generic_C");
        if gab > 0x10000 {
            UE5_GAB_EMOTE_CLS.store(gab, Ordering::Relaxed);
        }
    }
    let world_inv = super::read_u64(pc + 0x1cc0) as usize;
    let start_items_num = (super::read_u64(gm + 0x948 + 8) & 0xffff_ffff) as u32;
    let ps_hero_before = if ps > 0x10000 { super::read_u64(ps + 0x408) as usize } else { 0 };
    let ps_asc = if ps > 0x10000 { super::read_u64(ps + 0xa18) as usize } else { 0 };
    let pawn_role_before = unsafe { std::ptr::read_volatile((pawn + 0x14c) as *const u8) };
    super::log(&format!(
        "modern build: post-spawn setup pawn={pawn:#x} role={pawn_role_before} ps={ps:#x} char={cosmetic_char:#x} ('{applied_char_id}') pickaxe={cosmetic_pickaxe:#x} ('{applied_pickaxe_id}') dances={dances_loaded} gab_emote={:#x} hero={ps_hero_before:#x} asc={ps_asc:#x} inv={world_inv:#x} start_items={start_items_num}",
        UE5_GAB_EMOTE_CLS.load(Ordering::Relaxed)
    ));

    unsafe {
        // Ensure Authority role so EquipWeaponDefinition, inventory updates, and customization run locally.
        std::ptr::write_volatile((pawn + 0x14c) as *mut u8, 3);
        std::ptr::write_volatile((pc + 0x14c) as *mut u8, 3);
        if world_inv > 0x10000 {
            std::ptr::write_volatile((world_inv + 0x14c) as *mut u8, 3);
        }
        // AFortPlayerController flags: bHasInitiallySpawned (0x08) | bAssignedStartSpawn (0x10) | bReadyToStartMatch (0x20) | bClientPawnIsLoaded (0x40).
        let pc_bits = (pc + 0xa08) as *mut u32;
        std::ptr::write_volatile(pc_bits, std::ptr::read_volatile(pc_bits) | 0x78);
        std::ptr::write_volatile((pc + 0xac0) as *mut u8, 1); // bHasClientFinishedLoading
        std::ptr::write_volatile((pc + 0xac1) as *mut u8, 1); // bHasServerFinishedLoading
        std::ptr::write_volatile((pc + 0xae1) as *mut u8, 1); // bLoadingScreenDropped
        if ps > 0x10000 {
            let ps_bits = (ps + 0x3c0) as *mut u32;
            std::ptr::write_volatile(ps_bits, std::ptr::read_volatile(ps_bits) | 0x20); // bHasStartedPlaying
            std::ptr::write_volatile((ps + 0x10e0) as *mut u8, 3); // AFortPlayerStateAthena::TeamIndex
            std::ptr::write_volatile((ps + 0x124c) as *mut u8, 3); // AFortPlayerStateAthena::SquadId
        }
        // Bind PlayerState's AbilitySystemComponent onto AFortPawn::AbilitySystemComponent (+0x1380) if null.
        if ps_asc > 0x10000 && super::read_u64(pawn + 0x1380) == 0 {
            std::ptr::write_volatile((pawn + 0x1380) as *mut usize, ps_asc);
        }
    }

    // 1. Load real UCustomCharacterPart assets from CosmeticLoadoutPC.Character->BaseCharacterParts (+0x838)
    //    and HeroType->Specializations[0]->CharacterParts (+0x498 -> +0x8), then apply to PlayerState + Pawn!
    if ps > 0x10000 {
        let mut hero = if cosmetic_char > 0x10000 {
            super::read_u64(cosmetic_char + 0x848) as usize
        } else {
            0
        };
        if hero <= 0x10000 {
            hero = ps_hero_before;
        }
        if hero <= 0x10000 {
            for candidate in [
                "/Game/Athena/Heroes/HID_001_Athena_Commando_F.HID_001_Athena_Commando_F",
                "/Game/Athena/Heroes/HID_002_Athena_Commando_F.HID_002_Athena_Commando_F",
            ] {
                let loaded = static_load_ue5_object(candidate);
                if loaded > 0x10000 {
                    hero = loaded;
                    break;
                }
            }
        }
        if hero > 0x10000 {
            unsafe { std::ptr::write_volatile((ps + 0x408) as *mut usize, hero); }
        }

        let pawn_vt = super::read_u64(pawn) as usize;
        let choose_part_fn = if pawn_vt > 0x10000 { super::read_u64(pawn_vt + 0x11a8) as usize } else { 0 };
        let mut parts_loaded = 0u32;
        let mut parts_mask = 0u8;

        let apply_part_soft_array = |arr_ptr: usize, arr_num: usize, loaded: &mut u32, mask: &mut u8| {
            if arr_ptr <= 0x10000 || arr_num == 0 || arr_num > 16 {
                return;
            }
            for i in 0..arr_num {
                let part = ue5_load_soft_asset(arr_ptr + i * 0x20);
                if part <= 0x10000 {
                    continue;
                }
                let pt = unsafe { std::ptr::read_volatile((part + 0x4a) as *const u8) } as usize;
                if pt < 7 {
                    unsafe {
                        std::ptr::write_volatile((ps + 0x5a8 + pt * 8) as *mut usize, part);
                        std::ptr::write_volatile((ps + 0x630 + pt * 8) as *mut usize, part);
                        let flags = (ps + 0x5a0) as *mut u8;
                        std::ptr::write_volatile(flags, std::ptr::read_volatile(flags) | (1u8 << pt));
                    }
                    if choose_part_fn > 0x10000 {
                        let choose: extern "C" fn(usize, u8, usize) = unsafe { std::mem::transmute(choose_part_fn) };
                        choose(pawn, pt as u8, part);
                    }
                    *mask |= 1u8 << pt;
                    *loaded += 1;
                }
            }
        };

        if cosmetic_char > 0x10000 {
            if !applied_char_id.is_empty() {
                // Clear any default character part slots on PlayerState before applying the equipped skin.
                unsafe {
                    for pt in 0..7usize {
                        std::ptr::write_volatile((ps + 0x5a8 + pt * 8) as *mut usize, 0);
                        std::ptr::write_volatile((ps + 0x630 + pt * 8) as *mut usize, 0);
                    }
                    std::ptr::write_volatile((ps + 0x5a0) as *mut u8, 0);
                }
            }
            let bcp_ptr = super::read_u64(cosmetic_char + 0x838) as usize;
            let bcp_num = (super::read_u64(cosmetic_char + 0x840) & 0xffff_ffff) as usize;
            apply_part_soft_array(bcp_ptr, bcp_num, &mut parts_loaded, &mut parts_mask);
        }
        if (parts_mask & 0x02) == 0 && hero > 0x10000 {
            let specs_ptr = super::read_u64(hero + 0x498) as usize;
            let specs_num = (super::read_u64(hero + 0x4a0) & 0xffff_ffff) as usize;
            if specs_ptr > 0x10000 && specs_num > 0 && specs_num <= 8 {
                let spec = ue5_load_soft_asset(specs_ptr);
                if spec > 0x10000 {
                    let cp_ptr = super::read_u64(spec + 0x8) as usize;
                    let cp_num = (super::read_u64(spec + 0x10) & 0xffff_ffff) as usize;
                    apply_part_soft_array(cp_ptr, cp_num, &mut parts_loaded, &mut parts_mask);
                }
            }
        }
        super::log(&format!(
            "modern build: character parts loaded={parts_loaded} mask={parts_mask:#x} (head={} body={})",
            (parts_mask & 1) != 0,
            (parts_mask & 2) != 0
        ));

        let on_rep_hero = UE5_ON_REP_HERO_TYPE.load(Ordering::Relaxed);
        if on_rep_hero != 0 && hero > 0x10000 {
            let f: extern "C" fn(usize) = unsafe { std::mem::transmute(on_rep_hero) };
            f(ps);
        }
        let on_rep_cd = UE5_ON_REP_CHAR_DATA.load(Ordering::Relaxed);
        if on_rep_cd != 0 {
            let f: extern "C" fn(usize) = unsafe { std::mem::transmute(on_rep_cd) };
            f(ps);
        }
        let vis = UE5_UPDATE_CHAR_PARTS_VIS.load(Ordering::Relaxed);
        if vis != 0 {
            let f: extern "C" fn(usize) = unsafe { std::mem::transmute(vis) };
            f(ps);
        }
    }

    // 2. Grant core Chapter 5 gameplay abilities:
    //    - `GAS_AthenaPlayer`: jump, sprint, slide, harvest, build, shoot, glide
    //    - `/ClamberingContent/AS_Clamber`: Chapter 5 mantling / clambering (Item #9)
    //    - `/TacOvershield/Gameplay/AS_Athena_TacOvershield`: Zero Build / Ship It Express 50-HP Overshield (Item #11)
    if ps_asc > 0x10000 && UE5_ABILITIES_GRANTED_FOR_ASC.swap(ps_asc, Ordering::Relaxed) != ps_asc {
        let give_ab = UE5_K2_GIVE_ABILITY.load(Ordering::Relaxed);
        if give_ab != 0 {
            let give: extern "C" fn(usize, *mut i32, *const usize, i32, i32) -> *mut i32 =
                unsafe { std::mem::transmute(give_ab) };
            let grant_ability_set = |asset_path: &str| -> (usize, u32) {
                let set_obj = static_load_ue5_object(asset_path);
                let mut granted = 0u32;
                if set_obj > 0x10000 {
                    let ab_ptr = super::read_u64(set_obj + 0x38) as usize;
                    let ab_num = (super::read_u64(set_obj + 0x40) & 0xffff_ffff) as usize;
                    if ab_ptr > 0x10000 && ab_num <= 128 {
                        for i in 0..ab_num {
                            let cls = super::read_u64(ab_ptr + i * 8) as usize;
                            if cls > 0x10000 {
                                let mut handle = 0i32;
                                give(ps_asc, &mut handle, &cls, -1, 1);
                                granted += 1;
                            }
                        }
                    }
                }
                (set_obj, granted)
            };
            let (gas, granted) = grant_ability_set(
                "/Game/Abilities/Player/Generic/Traits/DefaultPlayer/GAS_AthenaPlayer.GAS_AthenaPlayer",
            );
            let (clamber, clamber_granted) = grant_ability_set("/ClamberingContent/AS_Clamber.AS_Clamber");
            // Ensure the Chapter 5 clamber movement-mode extension class is loaded in memory as well.
            let _ = static_load_ue5_object("/ClamberingContent/Gameplay/FMM_ExtClamber.FMM_ExtClamber_C");
            let (overshield_set, overshield_granted) = if helios_zero_build_active() {
                grant_ability_set("/TacOvershield/Gameplay/AS_Athena_TacOvershield.AS_Athena_TacOvershield")
            } else {
                (0, 0)
            };
            let pl = helios_current_playlist();
            let (creative_gas, creative_granted) = if helios_playlist_is_creative(&pl) || helios_playlist_is_boxfight(&pl) {
                grant_ability_set("/Game/Athena/Playlists/Creative/GAS_Creative.GAS_Creative")
            } else {
                (0, 0)
            };
            super::log(&format!(
                "modern build: GAS_AthenaPlayer={gas:#x} ({granted}) AS_Clamber={clamber:#x} ({clamber_granted}) AS_TacOvershield={overshield_set:#x} ({overshield_granted}) GAS_Creative={creative_gas:#x} ({creative_granted}) granted to asc={ps_asc:#x}"
            ));
        }
    }

    hook_pickup_handler_once(pawn);
    seed_helios_inventory(pc, pawn, cosmetic_pickaxe);
    hook_pc_vtable_once(pc);
    ue5_probe_marker_component_once(pc);
    ue5_set_player_vitals(pawn);
    ue5_restore_display_name(pc);
    ue5_preload_bot_assets();
    ue5_preload_loot_assets();
}

/// NOTE: do NOT set `bIsCreativeModeEnabled` (`pc + 0x3079 |= 0x01`) or fire
/// `OnRep_IsCreativeQuickbarEnabled` without a linked `AFortVolume` (`CreativePlotLinkedVolume`
/// at `pc + 0x4638`); live `28.01` verification (`PID=16752`, `0x3079: 0x1e -> 0x1f`) proved doing
/// so hides primary quickbar slots 1..5 in both Creative Hub (`WID_CreativeTool`) and `1v1 Build
/// Fight` after Rift warp. `bIsCreativeQuickbarEnabled` (`0x02`) and `bIsCreativeQuickmenuEnabled`
/// (`0x08`) are already set on entry (`old_flags = 0x1e`).
#[allow(dead_code)]
fn ue5_creative_mode_offsets_note() {}

fn seed_helios_inventory(pc: usize, pawn: usize, cosmetic_pickaxe: usize) {
    let world_inv = super::read_u64(pc + 0x1cc0);
    // 3. Populate WorldInventory (pickaxe, building tools, materials, ammo, consumables, weapons) and equip pickaxe!
    let mut pickaxe_def = if cosmetic_pickaxe > 0x10000 {
        super::read_u64(cosmetic_pickaxe + 0x798) as usize
    } else {
        0
    };
    if pickaxe_def <= 0x10000 {
        pickaxe_def = static_load_ue5_object(
            "/Game/Athena/Items/Weapons/WID_Harvest_Pickaxe_Athena_C_T01.WID_Harvest_Pickaxe_Athena_C_T01",
        );
    }
    let pickaxe_guid = Ue5Guid([PICKAXE_GUID_WORD, 1, 1, 1]);
    let mut items_added = 0u32;
    let loadout_kind = helios_loadout_kind(
        UE5_WARMUP_STAGE.load(Ordering::Relaxed),
        helios_warmup_duration_ms(),
        helios_zero_build_active(),
    );
    if UE5_INV_LOADOUT_KIND.swap(loadout_kind, Ordering::Relaxed) != loadout_kind {
        UE5_INV_SEEDED_FOR_PC.store(0, Ordering::Relaxed);
    }
    if world_inv > 0x10000 && UE5_INV_SEEDED_FOR_PC.swap(pc, Ordering::Relaxed) != pc {
        let _ = ue5_tarray_clear_keep_storage(world_inv + 0x2d8 + 0x108);
        let _ = ue5_tarray_clear_keep_storage(world_inv + 0x2d8 + 0x168);
        let _ = ue5_tarray_clear_keep_storage(world_inv + 0x2a0);
        let pc_vt = super::read_u64(pc) as usize;
        let mut client_qb = super::read_u64(pc + 0x19c0) as usize;
        if client_qb <= 0x10000 {
            let begin_spawn = UE5_BEGIN_DEFERRED_SPAWN.load(Ordering::Relaxed);
            let finish_spawn = UE5_FINISH_SPAWNING_ACTOR.load(Ordering::Relaxed);
            if begin_spawn != 0 && finish_spawn != 0 {
                let mut qb_cls = static_load_ue5_object("/Script/FortniteGame.FortQuickBarsAthena");
                if qb_cls <= 0x10000 {
                    qb_cls = static_load_ue5_object("/Script/FortniteGame.FortQuickBars");
                }
                if qb_cls > 0x10000 {
                    #[repr(C, align(16))]
                    struct FTransformQb {
                        rot: [f64; 4],
                        trans: [f64; 4],
                        scale: [f64; 4],
                    }
                    let xform = FTransformQb {
                        rot: [0.0, 0.0, 0.0, 1.0],
                        trans: [0.0, 0.0, 0.0, 0.0],
                        scale: [1.0, 1.0, 1.0, 0.0],
                    };
                    let begin_fn: extern "C" fn(usize, *const usize, *const FTransformQb, u8, usize, u8) -> usize =
                        unsafe { std::mem::transmute(begin_spawn) };
                    let finish_fn: extern "C" fn(usize, *const FTransformQb, u8) -> usize =
                        unsafe { std::mem::transmute(finish_spawn) };
                    let spawned = begin_fn(pc, &qb_cls, &xform, 1, pc, 0);
                    if spawned > 0x10000 {
                        unsafe {
                            std::ptr::write_volatile((spawned + 0x140) as *mut usize, pc);
                            std::ptr::write_volatile((spawned + 0x14c) as *mut u8, 3);
                        }
                        let qb = finish_fn(spawned, &xform, 0);
                        if qb > 0x10000 {
                            unsafe {
                                std::ptr::write_volatile((qb + 0x140) as *mut usize, pc);
                                std::ptr::write_volatile((qb + 0x14c) as *mut u8, 3);
                                std::ptr::write_volatile((pc + 0x19c0) as *mut usize, qb);
                            }
                            let init_qb = UE5_INIT_QUICKBARS.load(Ordering::Relaxed);
                            if init_qb != 0 {
                                let f: extern "C" fn(usize) = unsafe { std::mem::transmute(init_qb) };
                                f(qb);
                            }
                            unsafe {
                                std::ptr::write_volatile((pc + 0x19c8) as *mut u8, 1);
                            }
                            if pc_vt > 0x10000 {
                                let bind_hud = super::read_u64(pc_vt + 0x1b90) as usize;
                                if bind_hud > 0x10000 {
                                    let f: extern "C" fn(usize) = unsafe { std::mem::transmute(bind_hud) };
                                    f(pc);
                                }
                            }
                            let bcast = UE5_BROADCAST_QB_INIT.load(Ordering::Relaxed);
                            if bcast != 0 {
                                let f: extern "C" fn(usize) = unsafe { std::mem::transmute(bcast) };
                                f(pc + 0x1bc0);
                            }
                            client_qb = qb;
                        }
                    }
                }
                super::log(&format!(
                    "modern build: spawned ClientQuickBars cls={qb_cls:#x} qb={client_qb:#x}"
                ));
            }
        }
        let p_slots = ue5_ensure_quickbar_slots(client_qb, 0x298, 6);
        let s_slots = ue5_ensure_quickbar_slots(client_qb, 0x328, 5);
        if client_qb > 0x10000 {
            for (qb_off, start_idx, count) in [
                (0x298usize, if loadout_kind == 1 { 1usize } else { 0usize }, 6usize),
                (0x328usize, 0usize, 5usize),
            ] {
                if qb_off == 0x298 && loadout_kind != 1 {
                    continue;
                }
                let s_ptr = super::read_u64(client_qb + qb_off + 0x10) as usize;
                let s_num = (super::read_u64(client_qb + qb_off + 0x18) & 0xffff_ffff) as usize;
                if s_ptr > 0x10000 {
                    for idx in start_idx..count.min(s_num) {
                        let slot_addr = s_ptr + idx * 0x28;
                        unsafe {
                            std::ptr::write_volatile((slot_addr + 8) as *mut i32, 0);
                        }
                    }
                }
            }
        }
        let mut qb_slotted = 0u32;
        let mut slot_in_qb = |guid: Ue5Guid, qb: u8, slot: usize| {
            let qb_off = if qb == 0 { 0x298 } else { 0x328 };
            if ue5_set_quickbar_slot(client_qb, qb_off, slot, guid) {
                qb_slotted += 1;
            }
        };
        let mut next_rep_id = 1i32;
        if pickaxe_def > 0x10000 {
            let item = ue5_give_world_item(pc, world_inv, pickaxe_def, 1, 0, pickaxe_guid, next_rep_id);
            if item != 0 {
                slot_in_qb(pickaxe_guid, 0, 0); // Primary slot 0 = Pickaxe
                items_added += 1;
                next_rep_id += 1;
            }
        }
        // (asset_path, count, loaded_ammo, Option<(quickbar: 0=Primary/1=Secondary, slot)>)
        let is_creative = helios_creative_active();
        let is_boxfight = helios_playlist_is_boxfight(&helios_current_playlist());
        let is_real_creative = is_creative && !is_boxfight;
        let is_rumble = helios_team_rumble_active();
        let is_blitz = helios_blitz_active();
        let start_mats = if is_creative {
            CREATIVE_MATERIAL_CAP
        } else if is_rumble || is_blitz {
            150
        } else {
            MATCH_START_MATERIALS
        };
        let starter_assets: &[(&str, i32, i32, Option<(u8, usize)>)] = &[
            ("/Game/Items/Weapons/BuildingTools/BuildingItemData_Wall.BuildingItemData_Wall", 1, 0, Some((1, 0))),
            ("/Game/Items/Weapons/BuildingTools/BuildingItemData_Floor.BuildingItemData_Floor", 1, 0, Some((1, 1))),
            ("/Game/Items/Weapons/BuildingTools/BuildingItemData_Stair_W.BuildingItemData_Stair_W", 1, 0, Some((1, 2))),
            ("/Game/Items/Weapons/BuildingTools/BuildingItemData_RoofS.BuildingItemData_RoofS", 1, 0, Some((1, 3))),
            ("/Game/Items/Weapons/BuildingTools/EditTool.EditTool", 1, 0, None),
            ("/Game/Items/ResourcePickups/WoodItemData.WoodItemData", start_mats, 0, None),
            ("/Game/Items/ResourcePickups/StoneItemData.StoneItemData", start_mats, 0, None),
            ("/Game/Items/ResourcePickups/MetalItemData.MetalItemData", start_mats, 0, None),
            ("/Game/Athena/Items/Ammo/AthenaAmmoDataBulletsLight.AthenaAmmoDataBulletsLight", 300, 0, None),
            ("/Game/Athena/Items/Ammo/AthenaAmmoDataBulletsMedium.AthenaAmmoDataBulletsMedium", 300, 0, None),
            ("/Game/Athena/Items/Ammo/AthenaAmmoDataBulletsHeavy.AthenaAmmoDataBulletsHeavy", 50, 0, None),
            ("/Game/Athena/Items/Ammo/AthenaAmmoDataShells.AthenaAmmoDataShells", 60, 0, None),
            ("/Game/Athena/Items/Weapons/WID_Assault_Auto_Athena_R_Ore_T03.WID_Assault_Auto_Athena_R_Ore_T03", 1, 30, Some((0, 1))),
            ("/Game/Athena/Items/Weapons/WID_Shotgun_Standard_Athena_UC_Ore_T03.WID_Shotgun_Standard_Athena_UC_Ore_T03", 1, 5, Some((0, 2))),
            ("/Game/Athena/Items/Consumables/ShieldSmall/Athena_ShieldSmall.Athena_ShieldSmall", 6, 0, Some((0, 3))),
            ("/Game/Athena/Items/Consumables/Medkit/Athena_Medkit.Athena_Medkit", 3, 0, Some((0, 4))),
        ];
        let live_prematch = helios_prematch_stage(UE5_WARMUP_STAGE.load(Ordering::Relaxed));
        let loot_on_island = ue5_pickups_ready() && !is_creative && !is_rumble;
        // Real Creative Mode (`playlist_playgroundv2`): grant ONLY Pickaxe + Creative Phone (`WID_CreativeTool`)
        // + building tools & 999 materials (NO Battle Royale weapons, ammo, shields, or medkits!).
        if is_real_creative && !live_prematch {
            let phone_def = static_load_ue5_object("/Game/Athena/Items/Weapons/Prototype/WID_CreativeTool.WID_CreativeTool");
            if phone_def > 0x10000 {
                let phone_guid = Ue5Guid([0x2801_0009, 1, 1, 1]);
                if ue5_give_world_item(pc, world_inv, phone_def, 1, 0, phone_guid, next_rep_id) != 0 {
                    slot_in_qb(phone_guid, 0, 1);
                    items_added += 1;
                    next_rep_id += 1;
                    super::log("modern build: granted Creative Phone (WID_CreativeTool) in slot 1 (no BR loot)");
                }
            }
        }
        if helios_toss_active() && loadout_kind != 1 && !live_prematch {
            let toss_slots: &[(&[&str], i32, (u8, usize))] = &[
                (
                    &[
                        "/ClusterBombGameplay/Gameplay/WID_Paprika_ClusterBomb.WID_Paprika_ClusterBomb",
                        "/Game/Athena/Items/Consumables/StickyGrenade/Athena_StickyGrenade.Athena_StickyGrenade",
                        "/Game/Athena/Items/Consumables/Grenade/Athena_Grenade.Athena_Grenade",
                    ],
                    6,
                    (0, 1),
                ),
                (
                    &[
                        "/Ice/Gameplay/IceGrenade/Athena_TrueIceGrenade.Athena_TrueIceGrenade",
                        "/Game/Athena/Items/Consumables/ShockwaveGrenade/Athena_ShockGrenade.Athena_ShockGrenade",
                        "/Game/Athena/Items/Consumables/Grenade/Athena_Grenade.Athena_Grenade",
                    ],
                    6,
                    (0, 2),
                ),
                (
                    &[
                        "/EMPGameplay/Items/EMPGrenade/WID_Athena_Grenade_EMP.WID_Athena_Grenade_EMP",
                        "/Game/Athena/Items/Consumables/Grenade/Athena_Grenade.Athena_Grenade",
                    ],
                    6,
                    (0, 3),
                ),
                (
                    &[
                        "/SilkWalker/GoodGift/Athena_HolidayGiftBox_SilkWalker.Athena_HolidayGiftBox_SilkWalker",
                        "/BigBushGrenade/Items/Athena_BushGrenade.Athena_BushGrenade",
                        "/Game/Athena/Items/Consumables/SuperTowerGrenade/Levels/GiftBox/HolidayGiftBox/Athena_HolidayGiftBox.Athena_HolidayGiftBox",
                    ],
                    2,
                    (0, 4),
                ),
                (
                    &[
                        "/PaprikaConsumables/Gameplay/ShieldSmallRefresh/WID_Paprika_ShieldSmall.WID_Paprika_ShieldSmall",
                        "/Game/Athena/Items/Consumables/ShieldSmall/Athena_ShieldSmall.Athena_ShieldSmall",
                    ],
                    6,
                    (0, 5),
                ),
            ];
            for (idx, (paths, count, (qb, slot))) in toss_slots.iter().enumerate() {
                let def = paths
                    .iter()
                    .map(|p| static_load_ue5_object(p))
                    .find(|&d| d > 0x10000)
                    .unwrap_or(0);
                if def > 0x10000 {
                    let guid = Ue5Guid([0x2801_0040 + idx as u32, 1, 1, 1]);
                    let item = ue5_give_world_item(pc, world_inv, def, *count, 0, guid, next_rep_id);
                    if item != 0 {
                        slot_in_qb(guid, *qb, *slot);
                        items_added += 1;
                        next_rep_id += 1;
                    }
                }
            }
        } else {
            for (idx, (path, count, ammo, qb_slot)) in starter_assets.iter().enumerate() {
                if loadout_kind == 1 || live_prematch {
                    continue;
                }
                let is_building_kit = path.contains("BuildingTools") || path.contains("ResourcePickups");
                let is_ammo = path.contains("/Ammo/");
                if loadout_kind == 3 && is_building_kit {
                    continue;
                }
                if is_real_creative && !is_building_kit && !is_ammo {
                    continue;
                }
                if is_boxfight && !is_building_kit && !is_ammo {
                    // Leave hotbar slots 1..=5 open for Chapter 5 Paprika weapons from the 1v1 racks.
                    continue;
                }
                if loot_on_island && !is_building_kit {
                    continue;
                }
                let def = static_load_ue5_object(path);
                if def > 0x10000 {
                    if idx == 4 {
                        UE5_EDIT_TOOL_DEF.store(def, Ordering::Relaxed);
                    }
                    let guid = Ue5Guid([0x2801_0010 + idx as u32, 1, 1, 1]);
                    let item = ue5_give_world_item(pc, world_inv, def, *count, *ammo, guid, next_rep_id);
                    if item != 0 {
                        if let Some((qb, slot)) = qb_slot {
                            slot_in_qb(guid, *qb, *slot);
                        }
                        items_added += 1;
                        next_rep_id += 1;
                    }
                }
            }
        }
        unsafe {
            // Increment FFastArraySerializer::ArrayReplicationKey (+0x54) and set bRequiresLocalUpdate (+0x4c4) = true
            let key_ptr = (world_inv + 0x2d8 + 0x54) as *mut i32;
            std::ptr::write_volatile(key_ptr, std::ptr::read_volatile(key_ptr).wrapping_add(1));
            std::ptr::write_volatile((world_inv + 0x4c4) as *mut u8, 1);
            if client_qb > 0x10000 {
                // Mark PrimaryQuickBar::CurrentFocusedSlot = 0 (Pickaxe)
                std::ptr::write_volatile((client_qb + 0x298) as *mut i32, 0);
            }
        }
        let inv_local = UE5_HANDLE_INV_LOCAL_UPDATE.load(Ordering::Relaxed);
        if inv_local != 0 {
            let f: extern "C" fn(usize) = unsafe { std::mem::transmute(inv_local) };
            f(world_inv);
        }
        if pc_vt > 0x10000 {
            let world_upd = super::read_u64(pc_vt + 0x1c80) as usize;
            if world_upd > 0x10000 {
                let f: extern "C" fn(usize) = unsafe { std::mem::transmute(world_upd) };
                f(pc);
            }
            // Re-assert bEnabled|bIsDirty (0x03, NOT bIsOccupied=0x08) on all quickbar slots after HandleWorldInventoryLocalUpdate.
            if client_qb > 0x10000 {
                let secondary_flags = if loadout_kind == 2 { 0x03u8 } else { 0x02u8 };
                for (qb_off, count, flags) in [
                    (0x298usize, 6usize, 0x03u8),
                    (0x328usize, 5usize, secondary_flags),
                ] {
                    let s_ptr = super::read_u64(client_qb + qb_off + 0x10) as usize;
                    let s_num = (super::read_u64(client_qb + qb_off + 0x18) & 0xffff_ffff) as usize;
                    if s_ptr > 0x10000 {
                        for idx in 0..count.min(s_num) {
                            unsafe {
                                std::ptr::write_volatile((s_ptr + idx * 0x28 + 0x10) as *mut u8, flags);
                                std::ptr::write_volatile((s_ptr + idx * 0x28 + 0x14) as *mut i32, -1);
                            }
                        }
                    }
                }
            }
            let force_qb = super::read_u64(pc_vt + 0x1028) as usize;
            if force_qb > 0x10000 {
                let f: extern "C" fn(usize, u8) = unsafe { std::mem::transmute(force_qb) };
                f(pc, 0); // Primary QuickBar (Pickaxe + Weapons + Consumables)
                f(pc, 1); // Secondary QuickBar (Wall/Floor/Stair/Roof + Trap)
            }
        }
        super::log(&format!(
            "modern build: WorldInventory populated with {items_added} items (kind={loadout_kind}, playlist={}, inv={world_inv:#x}, qb={client_qb:#x}, p_slots={p_slots}, s_slots={s_slots}, slotted={qb_slotted})",
            helios_current_playlist()
        ));
    }
    // 5. Equip the player's pickaxe!
    if pickaxe_def > 0x10000 && !helios_playlist_is_non_athena_mode(&helios_current_playlist()) {
        let weapon = ue5_equip_weapon(pawn, pickaxe_def, pickaxe_guid);
        UE5_LOCAL_WEAPON.store(weapon, Ordering::Relaxed);
        super::log(&format!(
            "modern build: EquipWeaponDefinition(pawn={pawn:#x}, def={pickaxe_def:#x}) -> weapon={weapon:#x}"
        ));
    }
}

fn ue5_keep_player_alive(pawn: usize) {
    if pawn <= 0x10000 {
        return;
    }
    let health = ue5_player_health(pawn);
    if !health.is_finite() || health < 99.5 {
        let set_hp = UE5_SET_HEALTH.load(Ordering::Relaxed);
        if set_hp != 0 {
            let sfn: extern "C" fn(usize, f32) = unsafe { std::mem::transmute(set_hp) };
            sfn(pawn, 100.0);
        }
    }
}

fn ue5_refresh_emote_wheel(pc: usize) {
    if pc <= 0x10000 {
        return;
    }
    if let Ok(list) = UE5_EQUIPPED_DANCE_DEFS.lock() {
        if list.is_empty() {
            return;
        }
        let pushed = ue5_sync_dance_array(pc + 0x1e40 + 0x98, &list);
        let pawn = super::read_u64(pc + 0x2d0) as usize;
        if pawn > 0x10000 {
            for loadout_base in [pawn + 0x2dd8, pawn + 0x2f48, pawn + 0x3138] {
                let _ = ue5_sync_dance_array(loadout_base + 0x98, &list);
            }
        }
        if pushed > 0 {
            static REFRESH_LOGGED: AtomicU32 = AtomicU32::new(0);
            if REFRESH_LOGGED.swap(1, Ordering::Relaxed) == 0 {
                super::log(&format!(
                    "modern build: refreshed PC/Pawn Dances arrays with {pushed} Locker Emotes"
                ));
            }
        }
    }
}

fn ue5_set_player_vitals(pawn: usize) {
    if pawn <= 0x10000 {
        return;
    }
    let shield = if helios_playlist_is_boxfight(&helios_current_playlist()) {
        100.0
    } else if (helios_zero_build_active() || helios_blitz_active())
        && UE5_WARMUP_STAGE.load(Ordering::Relaxed) == HELIOS_STAGE_MATCH
    {
        50.0
    } else {
        0.0
    };
    let set_hp = UE5_SET_HEALTH.load(Ordering::Relaxed);
    if set_hp != 0 {
        let sfn: extern "C" fn(usize, f32) = unsafe { std::mem::transmute(set_hp) };
        sfn(pawn, 100.0);
    }
    let set_sh = UE5_SET_SHIELD.load(Ordering::Relaxed);
    if set_sh != 0 {
        let ss: extern "C" fn(usize, f32) = unsafe { std::mem::transmute(set_sh) };
        ss(pawn, shield);
    }
    super::log(&format!("modern build: player vitals set to 100 health / {shield:.0} shield"));
}

/// Called from `XInputGetState` / `PeekMessageW` on the game thread: triggers the deferred post-login `UEngine::Browse` when armed.
pub fn maybe_tick_game_thread() {
    if UE5_IN_SETOPT.load(Ordering::Relaxed) != 0 {
        return;
    }
    if UE5_BROWSE_FIRED.load(Ordering::Relaxed) != 0 {
        let now = super::now_ms();
        let last = UE5_HELIOS_INPUT_TICK_MS.load(Ordering::Relaxed);
        if now.saturating_sub(last) < 8 {
            return;
        }
        UE5_HELIOS_INPUT_TICK_MS.store(now, Ordering::Relaxed);
        if unsafe { GetCurrentThreadId() } != UE5_GAME_THREAD.load(Ordering::Relaxed) || !helios_match_objects_alive() {
            return;
        }
        maybe_spawn_helios_pawn();
        let pc = UE5_PLAYER_CONTROLLER.load(Ordering::Relaxed);
        if pc > 0x10000 {
            ue5_refresh_emote_wheel(pc);
            let pawn = super::read_u64(pc + 0x2d0) as usize;
            drain_helios_admin_cmds(pc, pawn);
        }
        return;
    }
    if UE5_BROWSE_AT_MS.load(Ordering::Relaxed) == 0 {
        let fallback = UE5_MM_FALLBACK_AT_MS.load(Ordering::Relaxed);
        if fallback != 0 && super::now_ms() >= fallback {
            UE5_MM_FALLBACK_AT_MS.store(0, Ordering::Relaxed);
            UE5_BROWSE_AT_MS.store(super::now_ms(), Ordering::Relaxed);
            super::log("modern build: matchmaking wait elapsed -> arming Helios Browse");
        }
    }
    let armed = UE5_BROWSE_AT_MS.load(Ordering::Relaxed);
    if armed == 0 {
        return;
    }
    if super::now_ms() < armed {
        return;
    }
    let tid = UE5_GAME_THREAD.load(Ordering::Relaxed);
    if tid == 0 || unsafe { GetCurrentThreadId() } != tid {
        return;
    }
    if UE5_BROWSE_FIRED.swap(1, Ordering::Relaxed) != 0 {
        return;
    }
    let target = UE5_BROWSE_TARGET
        .lock()
        .ok()
        .and_then(|mut s| s.take())
        .or_else(|| std::env::var("RETRORA_2801_MAP").ok())
        .unwrap_or_default();
    let target = target.trim();
    if target.is_empty() {
        UE5_BROWSE_FIRED.store(0, Ordering::Relaxed);
        return;
    }
    helios_store_playlist_from_target(target);
    let engine = UE5_ENGINE.load(Ordering::Relaxed);
    let world_ctx = UE5_WORLD_CTX.load(Ordering::Relaxed);
    let ctor_addr = UE5_FURL_CTOR.load(Ordering::Relaxed);
    let browse_addr = REAL_UE5_BROWSE.load(Ordering::Relaxed);
    if engine == 0 || world_ctx == 0 || ctor_addr == 0 || browse_addr == 0 {
        UE5_BROWSE_FIRED.store(0, Ordering::Relaxed);
        return;
    }
    let ctor: extern "C" fn(*mut u8, *const u8, *const u16, u32) -> *mut u8 =
        unsafe { std::mem::transmute(ctor_addr) };
    let browse: extern "C" fn(usize, usize, *mut u8, *mut u8) -> u32 =
        unsafe { std::mem::transmute(browse_addr) };
    let mut url_buf = [0u8; 0x100];
    let mut err_buf = [0u8; 0x20];
    let wide_url = super::wide(target);
    ctor(url_buf.as_mut_ptr(), std::ptr::null(), wide_url.as_ptr(), 0);
    let valid = i32::from_le_bytes(url_buf[0x24..0x28].try_into().unwrap_or([0; 4]));
    super::log(&format!("modern build: firing post-login UEngine::Browse({target:?}) valid={valid}"));
    if valid != 0 {
        let leaving_lobby = !target.contains("Frontend");
        if leaving_lobby {
            ue5_stop_lobby_music("pre-browse match");
        } else {
            ue5_set_loading_screen_music_enabled(true);
            stop_helios_online();
            UE5_BROWSE_FIRED.store(0, Ordering::Relaxed);
            reset_helios_match_state();
        }
        let res = browse(engine, world_ctx, url_buf.as_mut_ptr(), err_buf.as_mut_ptr());
        super::log(&format!("modern build: post-login UEngine::Browse returned {res}"));
        if leaving_lobby {
            ue5_stop_lobby_music("post-browse match");
        }
        if res == 0 && leaving_lobby {
            UE5_READY_AT_MS.store(super::now_ms() + 4_000, Ordering::Relaxed);
        }
    } else {
        UE5_BROWSE_FIRED.store(0, Ordering::Relaxed);
    }
}

#[link(name = "user32")]
unsafe extern "system" {
    fn GetAsyncKeyState(key: i32) -> i16;
    fn GetForegroundWindow() -> isize;
    fn GetWindowThreadProcessId(hwnd: isize, pid: *mut u32) -> u32;
}

#[link(name = "kernel32")]
unsafe extern "system" {
    fn LoadLibraryW(name: *const u16) -> isize;
    fn GetProcAddress(module: isize, name: *const u8) -> usize;
    fn GetModuleHandleW(name: *const u16) -> isize;
    fn Sleep(ms: u32);
    fn RtlCaptureStackBackTrace(skip: u32, count: u32, frames: *mut usize, hash: *mut u32) -> u16;
    fn VirtualProtect(address: *mut std::ffi::c_void, size: usize, new: u32, old: *mut u32) -> i32;
    fn SetEnvironmentVariableW(name: *const u16, value: *const u16) -> i32;
    fn GetCurrentProcessId() -> u32;
    fn K32EnumProcessModules(process: isize, modules: *mut usize, cb: u32, needed: *mut u32) -> i32;
    fn GetModuleFileNameW(module: isize, name: *mut u16, size: u32) -> u32;
    fn GetCurrentThread() -> isize;
    fn GetCurrentThreadId() -> u32;
    fn CreateToolhelp32Snapshot(flags: u32, process: u32) -> isize;
    fn Thread32First(snapshot: isize, entry: *mut ThreadEntry32) -> i32;
    fn Thread32Next(snapshot: isize, entry: *mut ThreadEntry32) -> i32;
    fn OpenThread(access: u32, inherit: i32, id: u32) -> isize;
    fn SuspendThread(thread: isize) -> u32;
    fn ResumeThread(thread: isize) -> u32;
    fn CloseHandle(handle: isize) -> i32;
    fn GetThreadContext(thread: isize, ctx: *mut Context64) -> i32;
    fn SetThreadContext(thread: isize, ctx: *const Context64) -> i32;
    fn AddVectoredExceptionHandler(first: u32, handler: Option<unsafe extern "system" fn(*mut ExceptionPointers) -> i32>) -> *mut std::ffi::c_void;
}

#[repr(C)]
struct ThreadEntry32 {
    size: u32,
    usage: u32,
    thread_id: u32,
    owner: u32,
    base_priority: i32,
    delta_priority: i32,
    flags: u32,
}

/// AMD64 `CONTEXT` (first fields through `Rip`, then padding to the real 0x4D0 size). Used only for debug registers.
#[repr(C, align(16))]
struct Context64 {
    _home: [u64; 6],
    context_flags: u32,
    _mx_csr: u32,
    _segs: [u16; 6],
    eflags: u32,
    dr0: u64,
    dr1: u64,
    dr2: u64,
    dr3: u64,
    dr6: u64,
    dr7: u64,
    _gp: [u64; 16],
    rip: u64,
    _rest: [u8; 0x3D0],
}
const _: () = assert!(std::mem::size_of::<Context64>() == 0x4D0);
const _: () = assert!(std::mem::offset_of!(Context64, dr0) == 0x48);
const _: () = assert!(std::mem::offset_of!(Context64, rip) == 0xF8);

#[repr(C)]
struct ExceptionRecord {
    code: u32,
    _flags: u32,
    _record: usize,
    address: usize,
    _nparams: u32,
}

#[repr(C)]
struct ExceptionPointers {
    record: *mut ExceptionRecord,
    context: *mut Context64,
}

const CONTEXT_DEBUG_CONTROL: u32 = 0x0010_0011;
const EXCEPTION_SINGLE_STEP: u32 = 0x8000_0004;
const EXCEPTION_CONTINUE_EXECUTION: i32 = -1;
const EXCEPTION_CONTINUE_SEARCH: i32 = 0;
/// Local+global enable on DR0 + RW=execute (00b) + LEN=1 byte (00b). Global survives some thread switches the local bit misses.
const DR7_EXEC_DR0: u64 = 0x3;
const THREAD_CTX_ACCESS: u32 = 0x001F;
/// `curl_easy_setopt` address armed via a hardware execute breakpoint (Chapter 2 .text integrity leaves it alone).
static SETOPT_HWBP: AtomicUsize = AtomicUsize::new(0);

fn helios_request_exit_should_hold(force: u8, call_site: usize, first_rva: Option<usize>, browse_fired: bool, stage: u32, hold_unforced: bool) -> bool {
    let helios_timer_exit = browse_fired && call_site == 0 && first_rva == Some(0x108b26e);
    helios_prematch_stage(stage) || helios_timer_exit || (force == 0 && hold_unforced)
}

/// Who asks the game to close: each request's callers are logged (as offsets in the game), so an unexpected exit names its
/// cause. With `RETRORA_HOLD_EXIT=1` a request that is not forced is refused, so the game stays up to be looked at.
extern "C" fn request_exit_wrapper(force: u8, call_site: usize) {
    let mut frames = [0usize; 12];
    let n = unsafe { RtlCaptureStackBackTrace(1, frames.len() as u32, frames.as_mut_ptr(), std::ptr::null_mut()) } as usize;
    let game = GAME.load(Ordering::Relaxed);
    let chain: Vec<String> = frames[..n].iter().map(|f| if *f > game && *f - game < 0x2000_0000 { format!("{:#x}", f - game) } else { format!("abs {f:#x}") }).collect();
    let first_rva = frames.first().and_then(|&f| (f > game && f - game < 0x2000_0000).then_some(f - game));
    let hold = helios_request_exit_should_hold(
        force,
        call_site,
        first_rva,
        UE5_BROWSE_FIRED.load(Ordering::Relaxed) != 0,
        UE5_WARMUP_STAGE.load(Ordering::Relaxed),
        std::env::var("RETRORA_HOLD_EXIT").as_deref() == Ok("1"),
    );
    super::log(&format!("exit requested (force {force}, call site {call_site:#x}){}: {}", if hold { ", held" } else { "" }, chain.join(" < ")));
    if hold {
        return;
    }
    let real: extern "C" fn(u8, usize) = unsafe { std::mem::transmute(REAL_REQUEST_EXIT.load(Ordering::Relaxed)) };
    real(force, call_site)
}

extern "C" fn lobby_assign_wrapper(dest: usize, src: usize) -> usize {
    if src < 0x10000 {
        let n = LOBBY_ASSIGN_SKIPS.fetch_add(1, Ordering::Relaxed);
        if n < 4 {
            super::log(&format!("modern build: skipped null lobby assign src={src:#x} dest={dest:#x}"));
        }
        return dest;
    }
    let real: extern "C" fn(usize, usize) -> usize = unsafe { std::mem::transmute(REAL_LOBBY_ASSIGN.load(Ordering::Relaxed)) };
    real(dest, src)
}

extern "C" fn lobby_copy_wrapper(dest: usize, src: usize) -> usize {
    if src < 0x10000 {
        let n = LOBBY_COPY_SKIPS.fetch_add(1, Ordering::Relaxed);
        if n < 4 {
            super::log(&format!("modern build: skipped null lobby copy src={src:#x} dest={dest:#x}"));
        }
        return dest;
    }
    let real: extern "C" fn(usize, usize) -> usize = unsafe { std::mem::transmute(REAL_LOBBY_COPY.load(Ordering::Relaxed)) };
    real(dest, src)
}

extern "C" fn lobby_broadcast_wrapper(dest: usize, src: usize) -> usize {
    let src = if src < 0x10000 {
        let n = LOBBY_BROADCAST_FILLS.fetch_add(1, Ordering::Relaxed);
        if n < 4 {
            super::log(&format!("modern build: empty lobby broadcast src={src:#x} dest={dest:#x}"));
        }
        LOBBY_EMPTY.as_ptr() as usize
    } else {
        src
    };
    let real: extern "C" fn(usize, usize) -> usize = unsafe { std::mem::transmute(REAL_LOBBY_BROADCAST.load(Ordering::Relaxed)) };
    real(dest, src)
}

/// The Retrora service port for an Epic host: the same table as the launcher's `host_patch::SERVICES` (by the host's first label),
/// and the main game service for anything else.
pub fn service_port(host: &str) -> u16 {
    const SERVICES: &[(&str, u16)] = &[
        ("account-public-service", 8443),
        ("accountportal-website", 8443),
        ("fortnite-public-service", 8444),
        ("payment-website", 8444),
        ("eulatracking", 8445),
        ("lightswitch", 8446),
        ("ue4-public-service", 8446),
        ("fortnitewaitingroom", 8446),
        ("friends", 8447),
        ("persona", 8448),
        ("catalog", 8449),
        ("fulfillment", 8450),
        ("datarouter", 8451),
        ("ut-public-service", 8452),
        ("entitlement-public-service", 8452),
        ("priceengine", 8452),
        ("metric-public-service", 8452),
        ("notifications-service", 8453),
        ("xmpp-service", 8453),
    ];
    SERVICES.iter().find(|(fragment, _)| host.contains(fragment)).map(|(_, port)| *port).unwrap_or(8444)
}

/// Whether a host is Epic's (and so one of Retrora's services answers it).
pub fn is_epic_host(host: &str) -> bool {
    let host = host.to_ascii_lowercase();
    ["epicgames.com", "epicgames.dev", "epicgames.net", "unrealengine.com", "fortnite.com"].iter().any(|d| host == *d || host.ends_with(&format!(".{d}")))
}

/// The URL a request is sent to instead: `https://<services host>:<port>/<path>` for an Epic host, `None` to leave it.
pub fn redirected(url: &str, services_host: &str) -> Option<String> {
    // A path with no host: EOS builds its service addresses from base URLs that the SDK settings (served by Retrora) do not
    // carry, and was left with `/auth/v1/oauth/token` alone ("URL malformed"). Every EOS service is answered on the main port.
    if url.starts_with('/') {
        return Some(format!("https://{services_host}:8444{url}"));
    }
    let (scheme, rest) = url.split_once("://")?;
    if !scheme.eq_ignore_ascii_case("https") && !scheme.eq_ignore_ascii_case("http") {
        return None;
    }
    let (authority, path) = match rest.find('/') {
        Some(i) => (&rest[..i], &rest[i..]),
        None => (rest, "/"),
    };
    let host = authority.rsplit_once('@').map(|(_, h)| h).unwrap_or(authority);
    let host = host.split(':').next().unwrap_or(host);
    if !is_epic_host(host) {
        return None;
    }
    if host.to_ascii_lowercase().contains("payment-website") {
        return Some(format!("http://127.0.0.1:{VBUCKS_PAGE_PORT}{path}"));
    }
    Some(format!("https://{services_host}:{}{path}", service_port(host)))
}

fn services_host() -> String {
    std::env::var("RETRORA_REDIRECT_HOST").ok().filter(|h| !h.trim().is_empty()).unwrap_or_else(|| "127.0.0.1".into())
}

/// When set, [`setopt`] only turns SSL verification off — winsock already carries Epic hosts to Retrora
/// (Chapter 2). Rewriting CURLOPT_URL to `127.0.0.1` fights domain pinning and has crashed 12.41 after login.
static SETOPT_VERIFY_ONLY: AtomicU32 = AtomicU32::new(0);

static UE5_IN_SETOPT: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);

extern "C" fn setopt_wrapper(handle: usize, option: i32, arg: usize) -> i32 {
    static SEEN: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
    let n = SEEN.fetch_add(1, Ordering::Relaxed);
    if n < 8 {
        super::log(&format!("setopt: hit #{n} option={option}"));
    }
    UE5_IN_SETOPT.fetch_add(1, Ordering::Relaxed);
    let result = setopt(&REAL_SETOPT, handle, option, arg);
    UE5_IN_SETOPT.fetch_sub(1, Ordering::Relaxed);
    result
}

extern "C" fn setopt_wrapper_eos(handle: usize, option: i32, arg: usize) -> i32 {
    UE5_IN_SETOPT.fetch_add(1, Ordering::Relaxed);
    let result = setopt(&REAL_SETOPT_EOS, handle, option, arg);
    UE5_IN_SETOPT.fetch_sub(1, Ordering::Relaxed);
    result
}

fn helios_custom_playlist_browse_target(mnemonic: &str) -> Option<String> {
    let lower = mnemonic.trim().to_ascii_lowercase();
    if lower.contains("boxfight") {
        // Creative_NoApollo_Terrain is the standalone Creative persistent world (includes sky, ocean,
        // AFortAthenaMapInfo, and UI Director readiness). FlatGrid_Island_105x105 is a sublevel that
        // stalls on "The UI Director is still waiting for game state to be ready" if booted as root.
        return Some(
            "/Game/Creative/Maps/Creative_NoApollo_Terrain?game=/Script/FortniteGame.FortGameModeAthena?Playlist=Playlist_PlaygroundV2?linkId=playlist_retrora_boxfight".to_string(),
        );
    }
    if lower.contains("shatterpoint") || lower.contains("blitz") {
        let is_zb = lower.contains("shatterpoint_zb") || lower.contains("zerobuild") || lower.contains("nobuild") || lower.ends_with("_zb");
        let base = if is_zb {
            if lower.contains("duo") {
                "Playlist_NoBuildBR_Duo"
            } else if lower.contains("trio") {
                "Playlist_NoBuildBR_Trio"
            } else if lower.contains("squad") {
                "Playlist_NoBuildBR_Squad"
            } else {
                "Playlist_NoBuildBR_Solo"
            }
        } else if lower.contains("duo") {
            "Playlist_DefaultDuo"
        } else if lower.contains("trio") {
            "Playlist_Trios"
        } else if lower.contains("squad") {
            "Playlist_DefaultSquad"
        } else {
            "Playlist_DefaultSolo"
        };
        let link = if is_zb { "playlist_retrora_shatterpoint_zb" } else { "playlist_retrora_shatterpoint" };
        return Some(format!(
            "/Game/Athena/Helios/Maps/Helios_Terrain?game=/Script/FortniteGame.FortGameModeAthena?Playlist={base}?linkId={link}"
        ));
    }
    None
}

const MM_FLOW_INIT_PLAYLIST_RVA: usize = 0x941ea1c;
const MM_FLOW_INIT_PLAYLIST_PROLOGUE: &[u8] = &[
    0x48, 0x89, 0x5c, 0x24, 0x18, 0x55, 0x56, 0x57, 0x41, 0x54, 0x41, 0x55, 0x41, 0x56, 0x41, 0x57,
];
static REAL_MM_FLOW_INIT_PLAYLIST: AtomicUsize = AtomicUsize::new(0);
static UE5_PENDING_CUSTOM_PLAYLIST: std::sync::Mutex<Option<String>> = std::sync::Mutex::new(None);

extern "C" fn ue5_mm_flow_init_playlist_wrapper(this: usize, arg2: usize) {
    if helios_local_match_enabled() && ue5_canonical_ptr(this) {
        let mnemonic = ue5_read_fstring(this + 0x370);
        if let Some(target) = helios_custom_playlist_browse_target(&mnemonic) {
            if UE5_BROWSE_FIRED.load(Ordering::Relaxed) != 0 && !helios_match_objects_alive() {
                UE5_BROWSE_FIRED.store(0, Ordering::Relaxed);
                reset_helios_match_state();
            }
            if let Ok(mut pending) = UE5_PENDING_CUSTOM_PLAYLIST.lock() {
                *pending = Some(target.clone());
            }
            // Populate `CurrentMatchmakingRequest.DesiredPlaylist` (`this + 0x308`) with the cooked base
            // playlist so Fortnite runs the real Ready -> Checking for Updates -> Matchmaking -> Cancel flow
            // instead of aborting with "Requested to Matchmake with null playlist."
            let mut populated = false;
            let weak_idx = super::read_u64(this + 0x308) as i32;
            if weak_idx > 0 {
                populated = true;
            } else {
                let base_path = helios_fallback_playlist_asset_path(&mnemonic);
                let pl_obj = static_load_ue5_object(base_path);
                if let Some((idx, serial)) = ue5_make_weak_object_ptr(pl_obj) {
                    unsafe {
                        std::ptr::write_volatile((this + 0x308) as *mut i32, idx);
                        std::ptr::write_volatile((this + 0x30c) as *mut i32, serial);
                    }
                    populated = true;
                    super::log(&format!(
                        "modern build: Play clicked (custom Retrora playlist '{mnemonic}') -> populated DesiredPlaylist with {base_path} for native Ready/Matchmaking flow"
                    ));
                }
            }
            if !populated && UE5_BROWSE_FIRED.load(Ordering::Relaxed) == 0 {
                helios_store_playlist_from_target(&target);
                if let Ok(mut slot) = UE5_BROWSE_TARGET.lock() {
                    *slot = Some(target.clone());
                }
                fetch_equipped_loadout_async();
                UE5_MM_FALLBACK_AT_MS.store(super::now_ms() + 150, Ordering::Relaxed);
                super::log(&format!(
                    "modern build: Play clicked (custom Retrora playlist '{mnemonic}', fallback load failed) -> arming Helios Browse: {target}"
                ));
            }
        } else if let Ok(mut pending) = UE5_PENDING_CUSTOM_PLAYLIST.lock() {
            *pending = None;
        }
    }
    let real = REAL_MM_FLOW_INIT_PLAYLIST.load(Ordering::Relaxed);
    if real != 0 {
        let f: extern "C" fn(usize, usize) = unsafe { std::mem::transmute(real) };
        f(this, arg2);
    }
}

fn hook_custom_matchmaking_flow(module: usize) {
    let site = module + MM_FLOW_INIT_PLAYLIST_RVA;
    if super::read_bytes(site, MM_FLOW_INIT_PLAYLIST_PROLOGUE.len()) != MM_FLOW_INIT_PLAYLIST_PROLOGUE {
        super::log("modern build: FlowStep_InitializePlaylistSelection prologue did not match");
        return;
    }
    match unsafe { super::detour(site, MM_FLOW_INIT_PLAYLIST_PROLOGUE.len(), ue5_mm_flow_init_playlist_wrapper as usize) } {
        Ok(tramp) => {
            REAL_MM_FLOW_INIT_PLAYLIST.store(tramp, Ordering::Relaxed);
            super::log("modern build: FlowStep_InitializePlaylistSelection hooked (custom Retrora playlists: 1v1 Build Fight & Shatterpoint)");
        }
        Err(err) => super::log(&format!("modern build: FlowStep_InitializePlaylistSelection detour failed ({err})")),
    }
}

const DEMO_NET_DRIVER_TICK_FLUSH_RVA: usize = 0x63a633c;
const DEMO_NET_DRIVER_TICK_FLUSH_CODE: &[u8] = &[
    0x48, 0x89, 0x5c, 0x24, 0x08, 0x57, 0x48, 0x83, 0xec, 0x40, 0x0f, 0x29, 0x74, 0x24, 0x30,
];

/// Disables `UDemoNetDriver::TickFlush` (`STAT_ReplayRecordTime`, rva `0x63a633c`) on 28.01.
/// Automatic client replay recording starts on Battle Royale / Zero Build matches and crashes
/// inside `FRepLayout::CompareProperties` -> `VCRUNTIME140.dll!memcpy(dst, NULL)` on the first
/// record tick (`EXCEPTION_ACCESS_VIOLATION reading 0x0`).
fn disable_demo_replay_recording(module: usize) {
    let site = module + DEMO_NET_DRIVER_TICK_FLUSH_RVA;
    if super::read_bytes(site, DEMO_NET_DRIVER_TICK_FLUSH_CODE.len()) != DEMO_NET_DRIVER_TICK_FLUSH_CODE {
        super::log("modern build: UDemoNetDriver::TickFlush prologue did not match");
        return;
    }
    if write_code_patch(site, &[0xc3]) {
        super::log("modern build: disabled UDemoNetDriver::TickFlush (rva 0x63a633c) to prevent BR/ZB replay crash");
    } else {
        super::log("modern build: failed to patch UDemoNetDriver::TickFlush");
    }
}

fn helios_browse_target_from_ticket_url(url: &str) -> Option<String> {
    if !url.contains("/matchmakingservice/ticket/player/") {
        return None;
    }
    if let Some(custom) = helios_custom_playlist_browse_target(url) {
        return Some(custom);
    }
    let mut playlist = "Playlist_DefaultSolo".to_string();
    if let Some((_, query)) = url.split_once('?') {
        for pair in query.split('&') {
            if let Some((k, v)) = pair.split_once('=') {
                if k.eq_ignore_ascii_case("bucketId") {
                    let decoded = v.replace("%3A", ":").replace("%3a", ":");
                    if let Some(pl) = decoded.split(':').nth(3) {
                        if pl.get(..9).is_some_and(|prefix| prefix.eq_ignore_ascii_case("playlist_"))
                            && pl.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
                        {
                            if helios_playlist_is_non_athena_mode(pl) {
                                return None;
                            }
                            playlist = pl.to_string();
                        }
                    }
                }
            }
        }
    }
    // Route real Creative (`playlist_playgroundv2`) to the cooked Creative Hub/Island map
    // (`/Game/Creative/Maps/Creative_NoApollo_Terrain`) instead of the Battle Royale island.
    let map = if helios_playlist_is_creative(&playlist) && !helios_playlist_is_boxfight(&playlist) {
        "/Game/Creative/Maps/Creative_NoApollo_Terrain"
    } else {
        "/Game/Athena/Helios/Maps/Helios_Terrain"
    };
    Some(format!(
        "{map}?game=/Script/FortniteGame.FortGameModeAthena?Playlist={playlist}"
    ))
}

fn helios_local_match_allowed(_host: &str, _embedded_offline: bool, disabled: bool) -> bool {
    !disabled
}

fn helios_local_match_enabled() -> bool {
    helios_local_match_allowed(
        &services_host(),
        std::env::var("RETRORA_EMBEDDED_OFFLINE").as_deref() == Ok("1"),
        std::env::var("RETRORA_2801_NO_LOCAL_MATCH").as_deref() == Ok("1"),
    )
}

fn helios_travel_should_stay_on_map(map: &str) -> bool {
    helios_travel_should_stay(map, "", 0)
}

fn helios_travel_should_stay(map: &str, host: &str, _port: u16) -> bool {
    if !helios_local_match_enabled() || map.contains("Frontend") {
        return false;
    }
    if helios_playlist_is_non_athena_mode(&helios_current_playlist())
        || helios_playlist_is_non_athena_mode(map)
    {
        return false;
    }
    if !host.trim().is_empty() {
        return true;
    }
    if map.contains(':') && !map.contains('/') {
        return true;
    }
    !map.contains("Helios") && !map.contains("Creative")
}

fn furl_host(url: usize) -> String {
    if url <= 0x10000 {
        return String::new();
    }
    let ptr = unsafe { *((url + 0x10) as *const *const u16) };
    read_wide(ptr)
}

fn furl_port(url: usize) -> u16 {
    if url <= 0x10000 {
        return 0;
    }
    unsafe { *((url + 0x20) as *const i32) as u16 }
}

fn destroy_all_helios_bots() -> usize {
    let bots = UE5_BOTS_STATE
        .lock()
        .map(|mut st| std::mem::replace(&mut *st, HeliosBotsState::new()).bots)
        .unwrap_or_default();
    let mut removed = 0;
    for actor in bots.iter().flat_map(|bot| [bot.pawn, bot._ctrl, bot.ps]) {
        if ue5_is_object_alive(actor) {
            destroy_helios_pawn(actor);
            removed += 1;
        }
    }
    removed
}

fn destroy_helios_pawn(pawn: usize) {
    if !ue5_is_object_alive(pawn) {
        return;
    }
    let vt = super::read_u64(pawn) as usize;
    let destroy_fn = if vt > 0x10000 { super::read_u64(vt + 0x360) as usize } else { 0 };
    if destroy_fn > 0x10000 {
        let f: extern "C" fn(usize) = unsafe { std::mem::transmute(destroy_fn) };
        f(pawn);
    }
}

fn destroy_helios_remote_pawns(bots: &[HeliosBot]) {
    for bot in bots {
        if bot.remote_id != 0 || bot.vps_bot_id != 0 {
            destroy_helios_pawn(bot.pawn);
        }
    }
}

fn stop_helios_online() {
    if UE5_ONLINE_RUN.swap(0, Ordering::Relaxed) == 0 {
        return;
    }
    UE5_ONLINE_POSE_READY.store(0, Ordering::Relaxed);
    UE5_ONLINE_ALIVE.store(1, Ordering::Relaxed);
    if let Ok(mut others) = UE5_ONLINE_OTHERS.lock() {
        others.clear();
    }
    if let Ok(mut vps) = UE5_ONLINE_VPS_BOTS.lock() {
        *vps = None;
    }
    if let Ok(mut pending) = UE5_ONLINE_VPS_PENDING.lock() {
        *pending = HeliosVpsPending::zero();
    }
    if let Ok(mut hits) = UE5_ONLINE_OUTBOUND_HITS.lock() {
        hits.clear();
    }
    let token = UE5_AUTH_TOKEN.lock().ok().and_then(|g| g.clone());
    if let Some(token) = token {
        let host = services_host();
        std::thread::spawn(move || {
            let _ = winhttp_post_read(&host, 8444, "/retrora/2801/helios/leave", &token, "{}");
        });
    }
}

static UE5_BOXFIGHT_ONLINE_SKIPPED_LOGGED: AtomicU32 = AtomicU32::new(0);

fn start_helios_online() {
    if !helios_local_match_enabled() {
        return;
    }
    if UE5_ONLINE_RUN.compare_exchange(0, 1, Ordering::Relaxed, Ordering::Relaxed).is_err() {
        return;
    }
    if helios_playlist_is_boxfight(&helios_current_playlist()) {
        UE5_ONLINE_RUN.store(0, Ordering::Relaxed);
        if UE5_BOXFIGHT_ONLINE_SKIPPED_LOGGED.swap(1, Ordering::Relaxed) == 0 {
            super::log("modern build: Helios online BR bot overlay skipped for 1v1 Build Fight");
        }
        return;
    }
    let token = UE5_AUTH_TOKEN.lock().ok().and_then(|g| g.clone());
    let Some(token) = token else {
        UE5_ONLINE_RUN.store(0, Ordering::Relaxed);
        super::log("modern build: Helios online overlay skipped (no bearer token captured yet)");
        return;
    };
    let host = services_host();
    std::thread::spawn(move || {
        let mut token = token;
        let mut joined = None;
        for _ in 0..8 {
            if std::env::var("RETRORA_PUBLIC_ONLINE").as_deref() == Ok("1") {
                let _ = bind_public_rac_once(&token);
            }
            joined = winhttp_post_read(&host, 8444, "/retrora/2801/helios/join", &token, "{}");
            match &joined {
                Some((200, _)) => break,
                Some((401, _)) => {
                    if let Some(refreshed) = UE5_AUTH_TOKEN.lock().ok().and_then(|slot| slot.clone()).filter(|candidate| candidate != &token) {
                        token = refreshed;
                    } else {
                        unsafe { Sleep(250) };
                    }
                }
                Some((403, _)) => unsafe { Sleep(250) },
                _ => break,
            }
        }
        match joined {
            Some((200, body)) => {
                super::log(&format!("modern build: Helios online overlay joined ({})", body.chars().take(120).collect::<String>()));
                store_helios_overlay_reply(&body);
            }
            Some((status, body)) => {
                super::log(&format!("modern build: Helios online overlay join failed status={status} {body}"));
                UE5_ONLINE_RUN.store(0, Ordering::Relaxed);
                return;
            }
            None => {
                super::log("modern build: Helios online overlay join had no response");
                UE5_ONLINE_RUN.store(0, Ordering::Relaxed);
                return;
            }
        }
        while UE5_ONLINE_RUN.load(Ordering::Relaxed) != 0 {
            let started = super::now_ms();
            if UE5_ONLINE_POSE_READY.load(Ordering::Relaxed) != 0 {
                let pose = UE5_ONLINE_POSE.lock().ok().map(|g| *g).unwrap_or([0.0; 4]);
                let alive = UE5_ONLINE_ALIVE.load(Ordering::Relaxed) != 0;
                let hits = UE5_ONLINE_OUTBOUND_HITS
                    .lock()
                    .map(|mut g| std::mem::take(&mut *g))
                    .unwrap_or_default();
                let body = format_helios_pose_body(pose, alive, &hits);
                let response = winhttp_post_read(&host, 8444, "/retrora/2801/helios/pose", &token, &body);
                let retry_hits = matches!(response.as_ref(), Some((401 | 403 | 409, _)));
                match response {
                    Some((200, reply)) => {
                        store_helios_overlay_reply(&reply);
                    }
                    Some((401, _)) => {
                        if let Some(refreshed) = UE5_AUTH_TOKEN.lock().ok().and_then(|slot| slot.clone()).filter(|candidate| candidate != &token) {
                            token = refreshed;
                        }
                    }
                    Some((403, _)) => {
                        if std::env::var("RETRORA_PUBLIC_ONLINE").as_deref() == Ok("1") {
                            let _ = bind_public_rac_once(&token);
                        }
                    }
                    Some((409, _)) => {
                        if let Some((200, reply)) = winhttp_post_read(&host, 8444, "/retrora/2801/helios/join", &token, "{}") {
                            store_helios_overlay_reply(&reply);
                        }
                    }
                    _ => {}
                }
                if retry_hits && UE5_ONLINE_RUN.load(Ordering::Relaxed) != 0 && !hits.is_empty() {
                    if let Ok(mut pending) = UE5_ONLINE_OUTBOUND_HITS.lock() {
                        let mut queued = hits;
                        queued.extend(std::mem::take(&mut *pending));
                        *pending = queued;
                    }
                }
            }
            let elapsed = super::now_ms().saturating_sub(started);
            if elapsed < 8 {
                unsafe { Sleep((8 - elapsed) as u32) };
            }
        }
    });
}

fn tick_helios_online(pc: usize, player_pawn: usize) {
    if UE5_ONLINE_RUN.load(Ordering::Relaxed) == 0 {
        return;
    }
    let player_root = super::read_u64(player_pawn + 0x198) as usize;
    if player_root <= 0x10000 {
        return;
    }
    let ploc = unsafe { std::ptr::read_volatile((player_root + 0x250) as *const [f64; 3]) };
    let pq = unsafe { std::ptr::read_volatile((player_root + 0x230) as *const [f64; 4]) };
    let yaw = (2.0 * (pq[3] * pq[2] + pq[0] * pq[1])).atan2(1.0 - 2.0 * (pq[1] * pq[1] + pq[2] * pq[2])).to_degrees();
    if let Ok(mut pose) = UE5_ONLINE_POSE.lock() {
        *pose = [ploc[0], ploc[1], ploc[2], yaw];
    }
    UE5_ONLINE_POSE_READY.store(1, Ordering::Relaxed);
    let remotes = UE5_ONLINE_OTHERS.lock().ok().map(|g| g.clone()).unwrap_or_default();
    let playlist = helios_current_playlist();
    let fill_teammates = helios_fill_teammates_enabled(&playlist, helios_squad_fill_enabled());
    let teammate_slots = helios_playlist_squad_size(&playlist).saturating_sub(1);
    let Ok(mut guard) = UE5_BOTS_STATE.lock() else { return };
    let st = &mut *guard;
    if remotes.is_empty() {
        static HOOK_LOGGED: AtomicU32 = AtomicU32::new(0);
        if HOOK_LOGGED.swap(1, Ordering::Relaxed) == 0 {
            super::log("modern build: fill teammate hook: overlay others empty; human squad replacement waits on Helios overlay others");
        }
    }
    let mut seated_teammates = st.bots.iter().filter(|bot| bot.team == 3 && bot.remote_id != 0).count();
    let is_boxfight_online = helios_playlist_is_boxfight(&playlist);
    let max_remotes = if is_boxfight_online { 1 } else { usize::MAX };
    for remote in remotes.iter().take(max_remotes) {
        if st.bots.iter().any(|bot| bot.remote_id == remote.id) {
            continue;
        }
        let team = if fill_teammates && seated_teammates < teammate_slots {
            if let Some(idx) = st.bots.iter().position(|bot| bot.team == 3 && bot.remote_id == 0 && bot.alive) {
                let bot_pawn = st.bots[idx].pawn;
                destroy_helios_pawn(bot_pawn);
                st.bots.remove(idx);
                super::log(&format!(
                    "modern build: human {} replaced a bot teammate",
                    remote.id
                ));
            }
            seated_teammates += 1;
            3
        } else {
            4
        };
        if let Some(mut spawned) = ue5_spawn_single_helios_bot(pc, player_pawn, remote.pos, 0.0, 80.0, team, remote.id as usize, BotTier::Mid, remote.id as usize, None) {
            spawned.remote_id = remote.id;
            st.bots.push(spawned);
            super::log(&format!("modern build: Helios online overlay spawned remote player {}", remote.id));
        }
    }
    for bot in &mut st.bots {
        if bot.remote_id != 0 {
            apply_helios_remote(bot);
        }
    }
}

const REMOTE_GLIDE_BLEND: f64 = 0.12;
const REMOTE_GLIDE_SECONDS: f64 = 0.13;
const REMOTE_SNAP_DISTANCE: f64 = 2_500.0;

fn glide_step(from: [f64; 3], to: [f64; 3]) -> [f64; 3] {
    let gap = [to[0] - from[0], to[1] - from[1], to[2] - from[2]];
    if gap.iter().map(|v| v * v).sum::<f64>().sqrt() > REMOTE_SNAP_DISTANCE {
        return to;
    }
    [0, 1, 2].map(|axis| from[axis] + gap[axis] * REMOTE_GLIDE_BLEND)
}

fn glide_yaw(from: f64, to: f64) -> f64 {
    let turn = (to - from + 180.0).rem_euclid(360.0) - 180.0;
    from + turn * REMOTE_GLIDE_BLEND
}

fn quaternion_yaw([x, y, z, w]: [f64; 4]) -> f64 {
    (2.0 * (w * z + x * y)).atan2(1.0 - 2.0 * (y * y + z * z)).to_degrees()
}

fn ue5_glide_actor(pawn: usize, target: [f64; 3], yaw: f64) {
    let Some(from) = ue5_actor_location(pawn) else { return };
    let root = super::read_u64(pawn + 0x198);
    let current_yaw = quaternion_yaw(unsafe { std::ptr::read_volatile((root + 0x230) as *const [f64; 4]) });
    let next = glide_step(from, target);
    ue5_set_actor_pose(pawn, next, glide_yaw(current_yaw, yaw));
    let movement = ue5_character_movement(pawn);
    if movement != 0 && next != target {
        let velocity = [0, 1].map(|axis| ((target[axis] - from[axis]) / REMOTE_GLIDE_SECONDS).clamp(-700.0, 700.0));
        unsafe { std::ptr::write_volatile((movement + 0xb8) as *mut [f64; 2], velocity) };
    }
}

fn apply_helios_vps_bot(bot: &mut HeliosBot, vbot: &HeliosVpsBot) -> Option<f32> {
    let broot = super::read_u64(bot.pawn + 0x198) as usize;
    if broot <= 0x10000 {
        return None;
    }
    let game = GAME.load(Ordering::Relaxed);
    let bvt = super::read_u64(bot.pawn) as usize;
    let mut local_hit = None;
    if bvt > 0x10000 {
        let get_hp = super::read_u64(bvt + 0xda0) as usize;
        if get_hp > game && get_hp - game < 0x1200_0000 {
            let f: extern "C" fn(usize) -> f32 = unsafe { std::mem::transmute(get_hp) };
            let cur_hp = f(bot.pawn);
            let cur_shield = ue5_pawn_shield(bot.pawn).unwrap_or(bot.last_shield);
            local_hit = vps_damage_dealt(bot.last_hp, cur_hp, bot.last_shield, cur_shield);
        }
    }
    // Keep local pawn HP at 100 while an authoritative VPS Society Boss still has >100 HP remaining
    // so a single local shotgun headshot can never kill/ragdoll the client pawn prematurely.
    let target_hp = if vbot.health > 100.0 { 100.0 } else { vbot.health.clamp(1.0, 100.0) };
    let set_hp_addr = UE5_SET_HEALTH.load(Ordering::Relaxed);
    if set_hp_addr != 0 {
        let sh: extern "C" fn(usize, f32) = unsafe { std::mem::transmute(set_hp_addr) };
        sh(bot.pawn, target_hp);
    }
    let set_sh_addr = UE5_SET_SHIELD.load(Ordering::Relaxed);
    if set_sh_addr != 0 {
        let ss: extern "C" fn(usize, f32) = unsafe { std::mem::transmute(set_sh_addr) };
        ss(bot.pawn, vbot.shield.clamp(0.0, 250.0));
    }
    bot.last_hp = target_hp;
    bot.last_shield = ue5_pawn_shield(bot.pawn).unwrap_or(0.0);
    if local_hit.is_some() && bot.boss.is_some() {
        static BOSS_HIT_LOGGED: AtomicU32 = AtomicU32::new(0);
        log_once(&BOSS_HIT_LOGGED, &format!("modern build: first boss hit reported to the server: {:.0}", local_hit.unwrap_or(0.0)));
    }
    if bot.boss.is_none() && !bot.firing {
        if let Some(weapon) = BotWeapon::from_server_word(&vbot.weapon).filter(|weapon| *weapon != bot.weapon) {
            let definition = match weapon {
                BotWeapon::AssaultRifle => UE5_BOT_AR_DEF.load(Ordering::Relaxed),
                BotWeapon::Shotgun => UE5_BOT_SG_DEF.load(Ordering::Relaxed),
                BotWeapon::Smg => UE5_BOT_SMG_DEF.load(Ordering::Relaxed),
            };
            if definition > 0x10000 && ue5_equip_weapon(bot.pawn, definition, Ue5Guid([0x2801_d000 + vbot.id, 1, 1, 1])) > 0x10000 {
                bot.weapon = weapon;
            }
        }
    }
    if vbot.firing != bot.firing && bvt > 0x10000 {
        let offset = if vbot.firing { 0x738 } else { 0xdf8 };
        let fire = super::read_u64(bvt + offset) as usize;
        if fire > game && fire - game < 0x1200_0000 {
            let call: extern "C" fn(usize, u8) = unsafe { std::mem::transmute(fire) };
            call(bot.pawn, 0);
            bot.firing = vbot.firing;
        }
    }
    let emote = match vbot.emote.as_str() {
        "Floss" => Some((2, "EID_Floss")),
        "Take the L" => Some((3, "EID_TakeTheL")),
        "Orange Justice" => Some((6, "EID_BoogieDown")),
        _ => None,
    };
    let now_ms = super::now_ms() as u64;
    if let Some((index, id)) = emote.filter(|_| !bot.firing && now_ms >= bot.emoting_until_ms && now_ms.saturating_sub(bot.last_emote_ms) >= 7_000) {
        let loaded = UE5_PRELOADED_BOT_EMOTES.lock().is_ok_and(|emotes| emotes.iter().any(|(name, _)| *name == id));
        if loaded && ue5_bot_play_emote(bot.pawn, bot.ps, index).is_some() {
            bot.last_emote_ms = now_ms;
            bot.emoting_until_ms = now_ms + 6_000;
        }
    }
    ue5_glide_actor(bot.pawn, vbot.pos, vbot.yaw);
    local_hit
}

fn ue5_pawn_shield(pawn: usize) -> Option<f32> {
    let get_shield = super::read_u64(super::read_u64(pawn) + 0xdb0);
    let game = GAME.load(Ordering::Relaxed);
    if get_shield <= game || get_shield - game >= 0x1200_0000 {
        return None;
    }
    let get_shield: extern "C" fn(usize) -> f32 = unsafe { std::mem::transmute(get_shield) };
    Some(get_shield(pawn)).filter(|shield| shield.is_finite())
}

fn vps_damage_dealt(last_hp: f32, hp: f32, last_shield: f32, shield: f32) -> Option<f32> {
    if !hp.is_finite() || !shield.is_finite() {
        return None;
    }
    let dealt = (last_hp - hp).max(0.0) + (last_shield - shield).max(0.0);
    (dealt > 0.5).then_some(dealt)
}

fn apply_helios_remote(bot: &mut HeliosBot) {
    let remotes = UE5_ONLINE_OTHERS.lock().ok().map(|g| g.clone()).unwrap_or_default();
    let Some(remote) = remotes.iter().find(|remote| remote.id == bot.remote_id) else {
        bot.alive = false;
        return;
    };
    let broot = super::read_u64(bot.pawn + 0x198) as usize;
    if broot <= 0x10000 {
        return;
    }
    ue5_glide_actor(bot.pawn, remote.pos, remote.yaw);
}

fn helios_session_join_url(url: &str) -> bool {
    url.contains("/matchmaking/session/") && url.contains("/join")
}

fn maybe_arm_play_browse(url: &str) {
    if !helios_local_match_enabled() {
        return;
    }
    if REAL_UE5_BROWSE.load(Ordering::Relaxed) == 0
        || UE5_ENGINE.load(Ordering::Relaxed) == 0
    {
        return;
    }
    if UE5_BROWSE_FIRED.load(Ordering::Relaxed) != 0 {
        if helios_match_objects_alive() {
            return;
        }
        // Returned to the lobby without hitting the Browse hook — clear stale match state so re-queueing works.
        UE5_BROWSE_FIRED.store(0, Ordering::Relaxed);
        reset_helios_match_state();
        super::log("modern build: cleared stale UE5_BROWSE_FIRED on new matchmaking ticket in lobby");
    }
    let Some(target) = helios_browse_target_from_ticket_url(url) else {
        // Non-Athena modes (DelMar / Pilgrim / Sparks / Juno / LEGO) must not reuse a stale Helios target.
        if let Some((_, query)) = url.split_once('?') {
            for pair in query.split('&') {
                if let Some((k, v)) = pair.split_once('=') {
                    if k.eq_ignore_ascii_case("bucketId") {
                        let decoded = v.replace("%3A", ":").replace("%3a", ":");
                        if let Some(pl) = decoded.split(':').nth(3) {
                            if helios_playlist_is_non_athena_mode(pl) {
                                if let Ok(mut slot) = UE5_HELIOS_PLAYLIST.lock() {
                                    *slot = pl.to_string();
                                }
                                if let Ok(mut slot) = UE5_BROWSE_TARGET.lock() {
                                    *slot = None;
                                }
                                UE5_MM_FALLBACK_AT_MS.store(0, Ordering::Relaxed);
                            }
                        }
                    }
                }
            }
        }
        return;
    };
    let pending_custom = UE5_PENDING_CUSTOM_PLAYLIST.lock().ok().and_then(|mut g| g.take());
    let target = if let Some(custom) = pending_custom {
        custom
    } else if let Some((head, playlist)) = target.rsplit_once("Playlist=") {
        let playlist = if playlist.eq_ignore_ascii_case("playlist_defaulttrio") || playlist.eq_ignore_ascii_case("playlist_trios") {
            "Playlist_Trios"
        } else {
            playlist
        };
        format!("{head}Playlist={playlist}")
    } else {
        target
    };
    helios_store_playlist_from_target(&target);
    if let Ok(mut slot) = UE5_BROWSE_TARGET.lock() {
        *slot = Some(target.clone());
    }
    if let Ok(mut slot) = UE5_EQUIPPED_LOADOUT.lock() {
        *slot = None;
    }
    fetch_equipped_loadout_async();
    UE5_MM_FALLBACK_AT_MS.store(super::now_ms() + 22_000, Ordering::Relaxed);
    super::log(&format!("modern build: Play clicked (matchmaking ticket) -> waiting for matchmaking before Helios: {target}"));
}

fn maybe_shorten_mm_wait_after_join(url: &str) {
    if !helios_local_match_enabled() || !helios_session_join_url(url) {
        return;
    }
    if UE5_BROWSE_FIRED.load(Ordering::Relaxed) != 0 {
        return;
    }
    let fallback = UE5_MM_FALLBACK_AT_MS.load(Ordering::Relaxed);
    if fallback == 0 {
        return;
    }
    static LOGGED: AtomicU32 = AtomicU32::new(0);
    if LOGGED.swap(1, Ordering::Relaxed) == 0 {
        super::log("modern build: session join accepted -> waiting for native travel or Helios fallback");
    }
}

fn setopt(original: &AtomicUsize, handle: usize, option: i32, arg: usize) -> i32 {
    let real: extern "C" fn(usize, i32, usize) -> i32 = unsafe { std::mem::transmute(original.load(Ordering::Relaxed)) };
    let verify_only = SETOPT_VERIFY_ONLY.load(Ordering::Relaxed) != 0;
    let (want_peer, want_host) = if verify_only { (0, 0) } else { (1, 2) };
    if option != CURLOPT_SSL_VERIFYPEER && option != CURLOPT_SSL_VERIFYHOST {
        let peer = real(handle, CURLOPT_SSL_VERIFYPEER, want_peer);
        if peer != 0 { return peer; }
        let host = real(handle, CURLOPT_SSL_VERIFYHOST, want_host);
        if host != 0 { return host; }
    }
    match option {
        CURLOPT_URL if arg != 0 && !verify_only => {
            let url = unsafe { CStr::from_ptr(arg as *const c_char) }.to_string_lossy().into_owned();
            maybe_arm_play_browse(&url);
            maybe_shorten_mm_wait_after_join(&url);
            let destination = services_host();
            if let Some(new) = redirected(&url, &destination) {
                if destination == "127.0.0.1" || destination == "localhost" {
                    let ca_path = super::server_certificate_file();
                    let ca_path = match CString::new(ca_path.to_string_lossy().as_bytes()) {
                        Ok(path) => path,
                        Err(_) => return 77,
                    };
                    let result = real(handle, CURLOPT_CAINFO, ca_path.as_ptr() as usize);
                    if result != 0 {
                        return result;
                    }
                }
                note_request(&url, &new);
                if let Ok(c) = CString::new(new) {
                    // libcurl copies the string, so this one may go once the call returns.
                    return real(handle, option, c.as_ptr() as usize);
                }
            }
            real(handle, option, arg)
        }
        CURLOPT_HTTPHEADER if arg != 0 => {
            capture_auth_headers(arg);
            real(handle, option, arg)
        }
        CURLOPT_SSL_VERIFYPEER => real(handle, option, want_peer),
        CURLOPT_SSL_VERIFYHOST => real(handle, option, want_host),
        10230 if verify_only => 0, // CURLOPT_PINNEDPUBLICKEY (UE4 Ch2S2 only)
        20108 if verify_only => 0, // CURLOPT_SSL_CTX_FUNCTION (UE4 Ch2S2 only)
        _ => real(handle, option, arg),
    }
}

/// Logs each redirected address once (by host and the path's first two segments), so the log shows what a build asks for.
fn note_request(from: &str, to: &str) {
    static SEEN: std::sync::Mutex<Vec<String>> = std::sync::Mutex::new(Vec::new());
    let key: String = from.split('?').next().unwrap_or(from).split('/').take(5).collect::<Vec<_>>().join("/");
    let Ok(mut seen) = SEEN.lock() else { return };
    if seen.len() < 500 && !seen.contains(&key) {
        seen.push(key);
        super::log(&format!("redirect: {from} -> {to}"));
    }
}

/// Checks if `pattern` matches the bytes at `addr` (within readable sections of `module`).
fn matches_pattern_at(module: usize, addr: usize, pattern: &[Option<u8>]) -> bool {
    let Some(secs) = sections(module) else { return false };
    let in_code = secs.iter().any(|&(s, sz, code)| code && addr >= s && addr + pattern.len() <= s + sz);
    if !in_code {
        return false;
    }
    let data = unsafe { std::slice::from_raw_parts(addr as *const u8, pattern.len()) };
    pattern.iter().enumerate().all(|(k, b)| b.is_none_or(|b| data[k] == b))
}

/// Checks `hint_rva` in O(1) first (so 28.01 installs its hooks in <1ms before `AppES` runs), falling back to a full scan.
fn find_code_hinted(module: usize, pattern: &[Option<u8>], hint_rva: usize) -> Option<usize> {
    if hint_rva != 0 && matches_pattern_at(module, module + hint_rva, pattern) {
        return Some(module + hint_rva);
    }
    find_code(module, pattern)
}

/// The first place in the module's code that matches `pattern` (None for any byte).
fn find_code(module: usize, pattern: &[Option<u8>]) -> Option<usize> {
    let first = pattern[0]?;
    for (start, size, code) in sections(module)? {
        if !code || size < pattern.len() {
            continue;
        }
        let data = unsafe { std::slice::from_raw_parts(start as *const u8, size) };
        let limit = data.len() - pattern.len() + 1;
        let mut i = 0;
        while i < limit {
            let Some(rel) = data[i..limit].iter().position(|&b| b == first) else {
                break;
            };
            let at = i + rel;
            if pattern[1..].iter().enumerate().all(|(k, b)| b.is_none_or(|b| data[at + 1 + k] == b)) {
                return Some(start + at);
            }
            i = at + 1;
        }
    }
    None
}

/// Finds `curl_easy_setopt(CURL*, CURLoption, ...)` in the game's statically linked libcurl, by its prologue.
///
/// Only a prologue in `CURL_EASY_SETOPT_PROLOGUES` is accepted, because the hook steals exactly its first 14 bytes to the
/// trampoline, and those must be whole instructions with no relative address among them. A build whose libcurl is compiled with a
/// prologue not listed here (12.41 / the Chapter 2 era differs from UE5's) is **not** wrapped: its requests are left going to Epic
/// rather than detouring an unverified address, which crashes the game. Add this era's prologue here once it is read from a build.
fn locate_setopt(module: usize) -> Option<usize> {
    if let Some(at) = CURL_EASY_SETOPT_PROLOGUES.iter().find_map(|p| find_code(module, p)) {
        return Some(at);
    }
    // The verified prologues did not match (an older libcurl compile, 12.x / 13.x). The game's .text is encrypted in the file and
    // only decrypted in memory, so the real prologue cannot be read from the file - the helper logs it from the running process
    // here (the function found by its CURLOPT_URL call sites) so it can be added to CURL_EASY_SETOPT_PROLOGUES. Logging only; it
    // is **not** wrapped, because the safe stolen length for a new prologue is not yet known (a wrong detour crashes the game).
    if let Some(candidate) = setopt_by_callsite(module) {
        let bytes = super::read_bytes(candidate, 32);
        let hex: String = bytes.iter().map(|b| format!("{b:02x} ")).collect();
        super::log(&format!("modern build: curl_easy_setopt's prologue is not one of the known ones; the call sites point at rva {:#x}, bytes: {hex}(add this prologue to CURL_EASY_SETOPT_PROLOGUES, not wrapped yet)", candidate - module));
    }
    None
}

/// The function most `curl_easy_setopt(handle, option, ...)` call sites share for a given `CURLOPT_*` immediate in `edx`.
fn setopt_by_option_imm(module: usize, imm: [u8; 4], min_hits: u32) -> Option<usize> {
    let secs = sections(module)?;
    let in_code = |addr: usize| secs.iter().any(|(s, sz, code)| *code && addr >= *s && addr < *s + *sz);
    let mut load = [0xBA, imm[0], imm[1], imm[2], imm[3]];
    let _ = &mut load;
    let mut tally: std::collections::HashMap<usize, u32> = std::collections::HashMap::new();
    for (start, size, code) in &secs {
        if !*code {
            continue;
        }
        let data = unsafe { std::slice::from_raw_parts(*start as *const u8, *size) };
        let mut i = 0;
        while i + 5 <= data.len() {
            if data[i..i + 5] == load {
                let end = (i + 29).min(data.len());
                let mut j = i + 5;
                while j + 5 <= end {
                    if data[j] == 0xE8 {
                        let target = (start + j + 5)
                            .wrapping_add(i32::from_le_bytes([data[j + 1], data[j + 2], data[j + 3], data[j + 4]]) as usize);
                        if in_code(target) {
                            *tally.entry(target).or_default() += 1;
                        }
                        break;
                    }
                    j += 1;
                }
            }
            i += 1;
        }
    }
    tally
        .into_iter()
        .filter(|(_, n)| *n >= min_hits)
        .max_by_key(|(_, n)| *n)
        .map(|(addr, _)| addr)
}

/// Prefer the setopt that receives `CURLOPT_SSL_VERIFYPEER` (64) — that is the live verify path on 12.41.
/// Fall back to `CURLOPT_URL` (10002) call sites (often a dead / special-cased stub at rva `0x182f60`).
fn setopt_by_callsite(module: usize) -> Option<usize> {
    if let Some(at) = setopt_by_option_imm(module, [64, 0, 0, 0], 1) {
        return Some(at);
    }
    setopt_by_option_imm(module, [0x12, 0x27, 0, 0], 3)
}

/// The verified, 14-byte-safe prologues of `curl_easy_setopt` across the builds' libcurl compiles.
const CURL_EASY_SETOPT_PROLOGUES: &[&[Option<u8>]] = &[CURL_EASY_SETOPT];

/// `curl_easy_setopt` in UE 4.25 / Chapter 2 (12.41 live dump, rva `0x182f60`): same three home-area spills as UE5, then
/// `push rbx; sub rsp, 30h` instead of UE5's `sub rsp, 28h; test rcx, rcx`. The stolen trampoline length stays 14 bytes
/// (the three spills only). The UE5 pattern must not be searched on these builds: it false-matches and crashes.
const CURL_EASY_SETOPT_UE4: &[Option<u8>] = &[
    Some(0x89), Some(0x54), Some(0x24), Some(0x10), // mov [rsp+10h], edx
    Some(0x4c), Some(0x89), Some(0x44), Some(0x24), Some(0x18), // mov [rsp+18h], r8
    Some(0x4c), Some(0x89), Some(0x4c), Some(0x24), Some(0x20), // mov [rsp+20h], r9
    Some(0x53), // push rbx
    Some(0x48), Some(0x83), Some(0xec), Some(0x30), // sub rsp, 30h
];
const CURL_EASY_SETOPT_PROLOGUES_UE4: &[&[Option<u8>]] = &[CURL_EASY_SETOPT_UE4];

// ---- Winsock redirect, for a domain-pinned UE4 build (12.x / 13.x) -------------------------------------------------------------
//
// The game keeps its Epic hostnames (so its domain-pinning check passes), and its libcurl cannot be hooked here without crashing
// the game, so the redirect is in Windows' own networking imports, which the game does not guard. Each Epic host resolves to a
// loopback address that encodes the Retrora service port it belongs to (127.<port hi>.<port lo>.1), and `connect` rewrites that to
// 127.0.0.1 on that port. The hostname the game uses for SNI and the certificate check is unchanged, and Retrora's service
// certificate already names *.ol.epicgames.com. The services host is this PC's server (`127.0.0.1`) or the hosted one: the
// launcher names it in `RETRORA_REDIRECT_HOST`, and `connect` sends each request to that host's address on the service's own port
// (one port per service, as 1.8.1 uses), so neither needs a :443 front. Peer verification for these builds is turned off by the
// launcher (`launch.rs::set_verify_peer_override`), because the game's libcurl cannot be made to trust Retrora's certificate.

static REAL_GETADDRINFO_W: AtomicUsize = AtomicUsize::new(0);
static REAL_GETADDRINFO: AtomicUsize = AtomicUsize::new(0);
static REAL_GETADDRINFOEX_W: AtomicUsize = AtomicUsize::new(0);
static REAL_CONNECT: AtomicUsize = AtomicUsize::new(0);
static REAL_CONNECTEX: AtomicUsize = AtomicUsize::new(0);
static REAL_WSAIOCTL: AtomicUsize = AtomicUsize::new(0);
static REAL_GETPROC: AtomicUsize = AtomicUsize::new(0);
/// UE5 builds (28.01) connect XMPP over WebSocket (`wss://xmpp-service-prod.ol.epicgames.com:5222`) via libwebsockets,
/// which bypasses libcurl. Rewrite `:5222` on the `8453` notifications/XMPP synthetic IP to Retrora's TLS WS port `8453`.
static UE5_XMPP_OVER_WS: AtomicU32 = AtomicU32::new(0);

fn rewritten_connect_port(original_port: u16, service_port: u16, ue5_xmpp_ws: bool) -> u16 {
    if original_port == 443 || (ue5_xmpp_ws && service_port == 8453 && original_port == 5222) {
        service_port
    } else {
        original_port
    }
}

#[repr(C)]
#[derive(Clone, Copy)]
struct SockAddrIn {
    family: u16,
    port: u16, // network byte order
    addr: [u8; 4],
    zero: [u8; 8],
}

/// The loopback address that stands in for an Epic host, encoding the service port (8443-8453, so the high byte is >= 0x20) it is
/// served on. Never 127.0.0.1 (a real address has a zero high byte), so a genuine loopback connection is left alone.
fn synthetic_addr(port: u16) -> [u8; 4] {
    [127, (port >> 8) as u8, (port & 0xff) as u8, 1]
}

/// The service port encoded in a synthetic address, or `None` for any other address.
fn decoded_port(addr: [u8; 4]) -> Option<u16> {
    (addr[0] == 127 && addr[3] == 1 && addr[1] >= 0x20).then(|| ((addr[1] as u16) << 8) | addr[2] as u16)
}

fn read_wide(ptr: *const u16) -> String {
    if ptr.is_null() {
        return String::new();
    }
    let mut out = Vec::new();
    unsafe {
        for i in 0..512isize {
            let c = *ptr.offset(i);
            if c == 0 {
                break;
            }
            out.push(c);
        }
    }
    String::from_utf16_lossy(&out)
}

fn lookup_host_name(host: &str) -> String {
    let trimmed = host.trim().trim_end_matches('.');
    let host = trimmed.rsplit_once('@').map(|(_, name)| name).unwrap_or(trimmed);
    let host = host.split('%').next().unwrap_or(host);
    let host = if let Some(rest) = host.strip_prefix('[') {
        rest.split(']').next().unwrap_or(rest)
    } else {
        host.split(':').next().unwrap_or(host)
    };
    host.trim().trim_end_matches('.').to_ascii_lowercase()
}

/// What an Epic host resolves to: a synthetic loopback name (the local server), or the services host (a hosted backend).
fn redirect_host(host: &str) -> Option<String> {
    let name = lookup_host_name(host);
    let payment = name.contains("payment-website");
    if !payment && !is_epic_host(&name) {
        return None;
    }
    let port = if payment { 8444 } else { service_port(&name) };
    if !payment && UE5_XMPP_OVER_WS.load(Ordering::Relaxed) != 0 && port != 8453 {
        return None;
    }
    let a = synthetic_addr(port);
    Some(format!("{}.{}.{}.{}", a[0], a[1], a[2], a[3]))
}

/// The services host's IPv4 address, looked up once. `127.0.0.1` for this PC's own server, or when the name cannot be resolved
/// (then the connection fails the same way it would have with no redirect). Looked up through Rust's own resolver, which calls
/// Windows directly and not through the game's imports, so it never comes back into [`getaddrinfo_wrapper`].
fn services_ipv4() -> [u8; 4] {
    static ADDRESS: std::sync::OnceLock<[u8; 4]> = std::sync::OnceLock::new();
    *ADDRESS.get_or_init(|| {
        let host = services_host();
        if let Ok(ip) = host.parse::<std::net::Ipv4Addr>() {
            return ip.octets();
        }
        use std::net::ToSocketAddrs;
        let found = (host.as_str(), 443).to_socket_addrs().ok().and_then(|mut addrs| {
            addrs.find_map(|a| match a {
                std::net::SocketAddr::V4(v4) => Some(v4.ip().octets()),
                _ => None,
            })
        });
        match found {
            Some(ip) => {
                super::log(&format!("winsock: services host {host} is {}.{}.{}.{}", ip[0], ip[1], ip[2], ip[3]));
                ip
            }
            None => {
                super::log(&format!("winsock: services host {host} could not be resolved; using 127.0.0.1"));
                [127, 0, 0, 1]
            }
        }
    })
}

extern "system" fn getaddrinfo_w_wrapper(node: *const u16, service: *const u16, hints: usize, result: usize) -> i32 {
    let real: extern "system" fn(*const u16, *const u16, usize, usize) -> i32 = unsafe { std::mem::transmute(REAL_GETADDRINFO_W.load(Ordering::Relaxed)) };
    if let Some(to) = redirect_host(&read_wide(node)) {
        note_redirect(&read_wide(node), &to);
        let w = super::wide(&to);
        return real(w.as_ptr(), service, hints, result);
    }
    real(node, service, hints, result)
}

extern "system" fn getaddrinfoex_w_wrapper(
    name: *const u16,
    service: *const u16,
    namespace: u32,
    nsp: usize,
    hints: usize,
    result: usize,
    timeout: usize,
    overlapped: usize,
    completion: usize,
    name_handle: usize,
) -> i32 {
    let real: extern "system" fn(*const u16, *const u16, u32, usize, usize, usize, usize, usize, usize, usize) -> i32 =
        unsafe { std::mem::transmute(REAL_GETADDRINFOEX_W.load(Ordering::Relaxed)) };
    let host = read_wide(name);
    if let Some(to) = redirect_host(&host) {
        note_redirect(&host, &to);
        let wide = super::wide(&to);
        return real(wide.as_ptr(), service, namespace, nsp, hints, result, timeout, overlapped, completion, name_handle);
    }
    real(name, service, namespace, nsp, hints, result, timeout, overlapped, completion, name_handle)
}

extern "system" fn getaddrinfo_wrapper(node: *const c_char, service: *const c_char, hints: usize, result: usize) -> i32 {
    let real: extern "system" fn(*const c_char, *const c_char, usize, usize) -> i32 = unsafe { std::mem::transmute(REAL_GETADDRINFO.load(Ordering::Relaxed)) };
    let host = if node.is_null() { String::new() } else { unsafe { CStr::from_ptr(node) }.to_string_lossy().into_owned() };
    if let Some(to) = redirect_host(&host) {
        note_redirect(&host, &to);
        if let Ok(c) = CString::new(to) {
            return real(c.as_ptr(), service, hints, result);
        }
    }
    real(node, service, hints, result)
}

extern "system" fn connect_wrapper(s: usize, name: *const SockAddrIn, namelen: i32) -> i32 {
    let real: extern "system" fn(usize, *const SockAddrIn, i32) -> i32 = unsafe { std::mem::transmute(REAL_CONNECT.load(Ordering::Relaxed)) };
    if !name.is_null() && namelen as usize >= std::mem::size_of::<SockAddrIn>() {
        let sa = unsafe { std::ptr::read_unaligned(name) };
        // AF_INET, to a synthetic address: send it to the services host (this PC's server, or the hosted one), and :443 (the Epic
        // services) to the encoded service port. Any other port (the chat on 5222) keeps its port - only the address is corrected.
        if sa.family == 2 {
            if let Some(port) = decoded_port(sa.addr) {
                let mut copy = sa;
                copy.addr = services_ipv4();
                let target_port = rewritten_connect_port(
                    u16::from_be(sa.port),
                    port,
                    UE5_XMPP_OVER_WS.load(Ordering::Relaxed) != 0,
                );
                copy.port = target_port.to_be();
                note_connect(sa.addr, u16::from_be(sa.port), target_port);
                return real(s, &copy, namelen);
            }
        }
    }
    real(s, name, namelen)
}

fn rewritten_socket_address(name: *const SockAddrIn, namelen: i32) -> Option<SockAddrIn> {
    if name.is_null() || (namelen as usize) < std::mem::size_of::<SockAddrIn>() {
        return None;
    }
    let sa = unsafe { std::ptr::read_unaligned(name) };
    if sa.family != 2 {
        return None;
    }
    let port = decoded_port(sa.addr)?;
    let mut copy = sa;
    copy.addr = services_ipv4();
    let target_port = rewritten_connect_port(u16::from_be(sa.port), port, UE5_XMPP_OVER_WS.load(Ordering::Relaxed) != 0);
    copy.port = target_port.to_be();
    note_connect(sa.addr, u16::from_be(sa.port), target_port);
    Some(copy)
}

extern "system" fn connectex_wrapper(sock: usize, name: *const SockAddrIn, namelen: i32, send_buf: usize, send_len: u32, sent: *mut u32, overlapped: usize) -> i32 {
    let real: extern "system" fn(usize, *const SockAddrIn, i32, usize, u32, *mut u32, usize) -> i32 =
        unsafe { std::mem::transmute(REAL_CONNECTEX.load(Ordering::Relaxed)) };
    if let Some(copy) = rewritten_socket_address(name, namelen) {
        return real(sock, &copy, namelen, send_buf, send_len, sent, overlapped);
    }
    real(sock, name, namelen, send_buf, send_len, sent, overlapped)
}

extern "system" fn wsaioctl_wrapper(
    sock: usize,
    code: u32,
    input: *const u8,
    input_len: u32,
    output: *mut usize,
    output_len: u32,
    returned: *mut u32,
    overlapped: usize,
    completion: usize,
) -> i32 {
    let real: extern "system" fn(usize, u32, *const u8, u32, *mut usize, u32, *mut u32, usize, usize) -> i32 =
        unsafe { std::mem::transmute(REAL_WSAIOCTL.load(Ordering::Relaxed)) };
    let status = real(sock, code, input, input_len, output, output_len, returned, overlapped, completion);
    const SIO_GET_EXTENSION: u32 = 0xC8000006;
    const CONNECTEX_GUID: [u8; 16] = [0xb9, 0x07, 0xa2, 0x25, 0xf3, 0xdd, 0x60, 0x46, 0x8e, 0xe9, 0x76, 0xe5, 0x8c, 0x74, 0x06, 0x3e];
    if status == 0 && code == SIO_GET_EXTENSION && input_len >= 16 && !input.is_null() && !output.is_null() && output_len >= 8 {
        let mut guid = [0u8; 16];
        unsafe { std::ptr::copy_nonoverlapping(input, guid.as_mut_ptr(), 16) };
        if guid == CONNECTEX_GUID {
            let found = unsafe { *output };
            if found != 0 && found != connectex_wrapper as usize {
                let _ = REAL_CONNECTEX.compare_exchange(0, found, Ordering::Relaxed, Ordering::Relaxed);
                unsafe { *output = connectex_wrapper as usize };
            }
        }
    }
    status
}

extern "system" fn getproc_wrapper(module: isize, name: *const u8) -> usize {
    let real_addr = REAL_GETPROC.load(Ordering::Relaxed);
    if real_addr == 0 {
        return 0;
    }
    let real: extern "system" fn(isize, *const u8) -> usize = unsafe { std::mem::transmute(real_addr) };
    let resolved = real(module, name);
    if name.is_null() || (name as usize) <= 0xffff {
        return resolved;
    }
    let label = unsafe { CStr::from_ptr(name as *const c_char) }.to_bytes();
    let swap = |slot: &AtomicUsize, wrapper: usize| {
        if resolved != 0 && resolved != wrapper {
            let _ = slot.compare_exchange(0, resolved, Ordering::Relaxed, Ordering::Relaxed);
        }
        wrapper
    };
    match label {
        b"GetAddrInfoExW" => swap(&REAL_GETADDRINFOEX_W, getaddrinfoex_w_wrapper as usize),
        b"GetAddrInfoW" => swap(&REAL_GETADDRINFO_W, getaddrinfo_w_wrapper as usize),
        b"getaddrinfo" => swap(&REAL_GETADDRINFO, getaddrinfo_wrapper as usize),
        b"connect" => swap(&REAL_CONNECT, connect_wrapper as usize),
        b"WSAIoctl" => swap(&REAL_WSAIOCTL, wsaioctl_wrapper as usize),
        _ => resolved,
    }
}

fn note_connect(from: [u8; 4], from_port: u16, to_port: u16) {
    static SEEN: std::sync::Mutex<Vec<u16>> = std::sync::Mutex::new(Vec::new());
    if let Ok(mut seen) = SEEN.lock() {
        if seen.len() < 40 && !seen.contains(&to_port) {
            seen.push(to_port);
            let to = services_ipv4();
            super::log(&format!("winsock: connect {}.{}.{}.{}:{from_port} -> {}.{}.{}.{}:{to_port}", from[0], from[1], from[2], from[3], to[0], to[1], to[2], to[3]));
        }
    }
}

fn note_redirect(from: &str, to: &str) {
    static SEEN: std::sync::Mutex<Vec<String>> = std::sync::Mutex::new(Vec::new());
    if let Ok(mut seen) = SEEN.lock() {
        if seen.len() < 200 && !seen.iter().any(|h| h == from) {
            seen.push(from.to_string());
            super::log(&format!("winsock: {from} -> {to}"));
        }
    }
}

extern "C" fn setopt_ssl_only_wrapper(handle: usize, option: i32, arg: usize) -> i32 {
    let real: extern "C" fn(usize, i32, usize) -> i32 = unsafe { std::mem::transmute(REAL_SETOPT.load(Ordering::Relaxed)) };
    if option != CURLOPT_SSL_VERIFYPEER && option != CURLOPT_SSL_VERIFYHOST {
        let peer = real(handle, CURLOPT_SSL_VERIFYPEER, 0);
        if peer != 0 { return peer; }
        let host = real(handle, CURLOPT_SSL_VERIFYHOST, 0);
        if host != 0 { return host; }
    }
    match option {
        CURLOPT_SSL_VERIFYPEER => real(handle, option, 0),
        CURLOPT_SSL_VERIFYHOST => real(handle, option, 0),
        _ => real(handle, option, arg),
    }
}

/// Writes a 14-byte `jmp [rip+0]; dq wrapper` over `at` (used to retarget a 5-byte jmp thunk + int3 pad).
unsafe fn write_abs_jump(at: usize, wrapper: usize) -> Result<(), String> {
    let mut patch = [0x90u8; 14];
    patch[0] = 0xff;
    patch[1] = 0x25;
    patch[6..14].copy_from_slice(&wrapper.to_le_bytes());
    unsafe {
        let mut old = 0u32;
        if VirtualProtect(at as *mut std::ffi::c_void, 14, 0x40, &mut old) == 0 {
            return Err("could not make the jmp thunk writable".into());
        }
        std::ptr::copy_nonoverlapping(patch.as_ptr(), at as *mut u8, 14);
        VirtualProtect(at as *mut std::ffi::c_void, 14, old, &mut old);
    }
    Ok(())
}

/// Rewrites the 14-byte absolute jump at `target` every 2s so a .text integrity restore cannot keep curl_easy_setopt unhooked.
fn rearm_setopt_jump(target: usize, wrapper: usize) {
    let mut patch = [0x90u8; 14];
    patch[0] = 0xff;
    patch[1] = 0x25;
    patch[6..14].copy_from_slice(&wrapper.to_le_bytes());
    let mut restored = 0u32;
    loop {
        unsafe {
            Sleep(2_000);
            let mut old = 0u32;
            if VirtualProtect(target as *mut std::ffi::c_void, 14, 0x40, &mut old) == 0 {
                continue;
            }
            let now = super::read_bytes(target, 14);
            if now != patch {
                restored += 1;
                if restored <= 5 || restored % 30 == 0 {
                    super::log(&format!("modern build: re-armed curl_easy_setopt jump (restore #{restored})"));
                }
                std::ptr::copy_nonoverlapping(patch.as_ptr(), target as *mut u8, 14);
            }
            VirtualProtect(target as *mut std::ffi::c_void, 14, old, &mut old);
        }
    }
}

/// Whether the first `n` bytes of a function can be stolen into a trampoline: no relative call/jump among them.
fn stealable_prologue(bytes: &[u8], n: usize) -> bool {
    if bytes.len() < n || n < 5 {
        return false;
    }
    let mut i = 0;
    while i < n {
        match bytes[i] {
            0xE8 | 0xE9 => return false,
            0x0F if i + 1 < n && (0x80..=0x8F).contains(&bytes[i + 1]) => return false,
            _ => i += 1,
        }
    }
    true
}

/// If `at` is a `jmp rel32` thunk (common for CURLOPT_* call sites), return the absolute target; else `at`.
fn follow_jmp_thunk(at: usize) -> usize {
    let bytes = super::read_bytes(at, 5);
    if bytes.len() == 5 && bytes[0] == 0xE9 {
        let rel = i32::from_le_bytes([bytes[1], bytes[2], bytes[3], bytes[4]]);
        at.wrapping_add(5).wrapping_add(rel as usize)
    } else {
        at
    }
}

fn clear_dr0(dr7: u64) -> u64 {
    dr7 & !(0x1 | (0xF << 16))
}

fn arm_dr0_on_handle(thread: isize, target: usize) -> bool {
    unsafe {
        let mut ctx: Context64 = std::mem::zeroed();
        ctx.context_flags = CONTEXT_DEBUG_CONTROL;
        if GetThreadContext(thread, &mut ctx) == 0 {
            return false;
        }
        ctx.dr0 = target as u64;
        ctx.dr7 = clear_dr0(ctx.dr7) | DR7_EXEC_DR0;
        if SetThreadContext(thread, &ctx) == 0 {
            return false;
        }
        // Read back: some builds strip debug registers; treat that as a failed arm.
        let mut check: Context64 = std::mem::zeroed();
        check.context_flags = CONTEXT_DEBUG_CONTROL;
        if GetThreadContext(thread, &mut check) == 0 {
            return false;
        }
        check.dr0 == target as u64 && (check.dr7 & 0x3) != 0
    }
}

fn arm_dr0_current() {
    let target = SETOPT_HWBP.load(Ordering::Relaxed);
    if target == 0 {
        return;
    }
    let _ = arm_dr0_on_handle(unsafe { GetCurrentThread() }, target);
}

fn arm_dr0_all_threads(target: usize) -> u32 {
    let mut armed = 0u32;
    unsafe {
        let me = GetCurrentThreadId();
        let pid = GetCurrentProcessId();
        let snapshot = CreateToolhelp32Snapshot(0x4, 0);
        if snapshot == 0 || snapshot == -1 {
            return 0;
        }
        let mut entry = ThreadEntry32 {
            size: std::mem::size_of::<ThreadEntry32>() as u32,
            usage: 0,
            thread_id: 0,
            owner: 0,
            base_priority: 0,
            delta_priority: 0,
            flags: 0,
        };
        let mut more = Thread32First(snapshot, &mut entry);
        while more != 0 {
            if entry.owner == pid {
                let ok = if entry.thread_id == me {
                    arm_dr0_on_handle(GetCurrentThread(), target)
                } else {
                    let h = OpenThread(THREAD_CTX_ACCESS, 0, entry.thread_id);
                    if h != 0 {
                        SuspendThread(h);
                        let ok = arm_dr0_on_handle(h, target);
                        ResumeThread(h);
                        CloseHandle(h);
                        ok
                    } else {
                        false
                    }
                };
                if ok {
                    armed += 1;
                }
            }
            more = Thread32Next(snapshot, &mut entry);
        }
        CloseHandle(snapshot);
    }
    armed
}

unsafe extern "system" fn setopt_veh(info: *mut ExceptionPointers) -> i32 {
    unsafe {
        let info = &*info;
        let rec = &*info.record;
        if rec.code != EXCEPTION_SINGLE_STEP {
            return EXCEPTION_CONTINUE_SEARCH;
        }
        let ctx = &mut *info.context;
        let target = SETOPT_HWBP.load(Ordering::Relaxed);
        let rip = ctx.rip as usize;
        let at = rec.address;
        if target != 0 && (rip == target || at == target) {
            ctx.dr7 = clear_dr0(ctx.dr7);
            ctx.rip = setopt_hwbp_wrapper as *const () as usize as u64;
            return EXCEPTION_CONTINUE_EXECUTION;
        }
        // Foreign SINGLE_STEP (TF / other DR). CONTINUE_SEARCH ends the process with 0x80000004 on 12.41.
        static MISS: AtomicU32 = AtomicU32::new(0);
        let n = MISS.fetch_add(1, Ordering::Relaxed);
        if n < 8 {
            super::log(&format!("setopt hwbp: swallowed SINGLE_STEP #{n} rip={rip:#x} addr={at:#x} dr0={target:#x}"));
        }
        ctx.eflags &= !0x100;
        EXCEPTION_CONTINUE_EXECUTION
    }
}

extern "C" fn setopt_hwbp_wrapper(handle: usize, option: i32, arg: usize) -> i32 {
    static SEEN: AtomicU32 = AtomicU32::new(0);
    let n = SEEN.fetch_add(1, Ordering::Relaxed);
    if n < 8 {
        super::log(&format!("setopt hwbp: hit #{n} option={option}"));
    }
    let out = setopt(&REAL_SETOPT, handle, option, arg);
    arm_dr0_current();
    out
}

/// Chapter 2: arm an execute hardware breakpoint on `curl_easy_setopt` instead of rewriting .text. 12.41 restores patched
/// prologues within ~2s (detour + re-arm never saw `setopt: hit`); DR0/DR7 are not in that checksum.
fn delayed_ssl_hwbp(module: usize) {
    // t=1s .text detours crash init; hwbp does not rewrite .text. Arm as soon as the UE4 prologue is visible so oauth
    // retries (and the first attempt) are covered — 12.41 often burns auth before t=30s.
    const WRAP_AFTER_SECS: u32 = 8;
    for attempt in 0..480 {
        unsafe { Sleep(1_000) };
        if attempt + 1 < WRAP_AFTER_SECS {
            if attempt % 4 == 3 {
                super::log(&format!("modern build: SSL hwbp holding until t={WRAP_AFTER_SECS}s (now {}s)", attempt + 1));
            }
            continue;
        }
        let verify_site = setopt_by_option_imm(module, [64, 0, 0, 0], 1);
        let prologue = CURL_EASY_SETOPT_PROLOGUES_UE4.iter().find_map(|p| find_code(module, p));
        let callsite = setopt_by_callsite(module);
        let entry = match (verify_site, prologue, callsite) {
            (Some(v), _, _) => v,
            (None, Some(p), Some(c)) if p != c => {
                super::log(&format!(
                    "modern build: SSL hwbp prologue rva {:#x} != callsite rva {:#x}; arming callsite",
                    p - module,
                    c - module
                ));
                c
            }
            (None, Some(p), _) => p,
            (None, None, Some(c)) => c,
            (None, None, None) => {
                if attempt % 4 == 3 {
                    super::log(&format!("modern build: SSL hwbp still waiting for UE4 curl_easy_setopt (t={}s)", attempt + 1));
                }
                continue;
            }
        };
        // Entry from the VERIFYPEER imm scan is often a dead jmp thunk (never executed). Arm DR0 on the
        // absolute target; VEH clears DR7 before the wrapper runs so calling REAL does not re-enter.
        let real = follow_jmp_thunk(entry);
        if real != entry {
            super::log(&format!(
                "modern build: SSL hwbp entry rva {:#x} is jmp thunk -> arming real {:#x}",
                entry - module,
                real - module
            ));
        }
        SETOPT_VERIFY_ONLY.store(1, Ordering::Relaxed);
        REAL_SETOPT.store(real, Ordering::Relaxed);
        SETOPT_HWBP.store(real, Ordering::Relaxed);
        let veh = unsafe { AddVectoredExceptionHandler(1, Some(setopt_veh)) };
        if veh.is_null() {
            super::log("modern build: SSL hwbp VEH failed; libcurl still verifies");
            return;
        }
        let n = arm_dr0_all_threads(real);
        super::log(&format!(
            "modern build: SSL hwbp on UE4 curl_easy_setopt at rva {:#x} (t={}s); armed {n} thread(s); re-arming every 1s",
            real - module,
            attempt + 1
        ));
        if n == 0 {
            super::log("modern build: SSL hwbp: SetThreadContext did not stick (anti-debug may clear DR*); falling through without verify-off");
        }
        std::thread::spawn(move || {
            let mut tick = 0u32;
            loop {
                // 1s is enough: suspending every thread 5x/sec was thrashing 12.41 into foreign SINGLE_STEPs.
                unsafe { Sleep(1_000) };
                let armed = arm_dr0_all_threads(real);
                tick += 1;
                if tick <= 3 || tick % 30 == 0 {
                    super::log(&format!("modern build: SSL hwbp re-arm: {armed} thread(s)"));
                }
            }
        });
        return;
    }
    super::log("modern build: SSL hwbp gave up; libcurl still verifies Retrora's certificate");
}

/// After winsock redirect is in place, wrap the live `curl_easy_setopt` so SSL verification is turned off.
/// Prefer the address shared by CURLOPT_URL call sites (the prologue list at rva `0x182f60` is never entered on 12.41).
/// Wait past engine init (early detours AV); 12.41 auth retries land around lobby (~40–90s).
fn delayed_ssl_wrap(module: usize) {
    // Scan .text once — repeating it every second on a 100MB+ image starves the helper thread.
    let mut cached: Option<usize> = None;
    const WRAP_AFTER_SECS: u32 = 25;
    for attempt in 0..480 {
        unsafe { Sleep(1_000) };
        if cached.is_none() && attempt >= 5 {
            let verify_site = setopt_by_option_imm(module, [64, 0, 0, 0], 1);
            let url_site = setopt_by_option_imm(module, [0x12, 0x27, 0, 0], 3);
            let bytes_of = |at: usize| {
                let bytes = super::read_bytes(at, 32);
                bytes.iter().map(|b| format!("{b:02x} ")).collect::<String>()
            };
            if let Some(v) = verify_site {
                super::log(&format!(
                    "modern build: CURLOPT_SSL_VERIFYPEER call sites -> rva {:#x}, bytes: {}(wrap after {WRAP_AFTER_SECS}s)",
                    v - module,
                    bytes_of(v)
                ));
                cached = Some(v);
            } else if let Some(u) = url_site {
                super::log(&format!(
                    "modern build: CURLOPT_URL call sites -> rva {:#x}, bytes: {}(wrap after {WRAP_AFTER_SECS}s; no VERIFYPEER imm found)",
                    u - module,
                    bytes_of(u)
                ));
                cached = Some(u);
            } else {
                super::log("modern build: no CURLOPT_SSL_VERIFYPEER/URL call sites yet; will retry once more later");
                cached = CURL_EASY_SETOPT_PROLOGUES_UE4.iter().find_map(|p| find_code(module, p));
            }
        }
        if attempt + 1 < WRAP_AFTER_SECS {
            if attempt % 20 == 19 {
                super::log(&format!("modern build: delayed SSL wrap holding until t={WRAP_AFTER_SECS}s (now {}s)", attempt + 1));
            }
            continue;
        }
        let raw = cached.or_else(|| CURL_EASY_SETOPT_PROLOGUES_UE4.iter().find_map(|p| find_code(module, p)));
        let Some(raw) = raw else {
            if attempt % 20 == 19 {
                super::log(&format!("modern build: delayed SSL wrap still waiting for curl_easy_setopt (t={}s)", attempt + 1));
            }
            // One more scan if the first was empty (code may decrypt late).
            if cached.is_none() {
                cached = setopt_by_option_imm(module, [64, 0, 0, 0], 1)
                    .or_else(|| setopt_by_option_imm(module, [0x12, 0x27, 0, 0], 3));
            }
            continue;
        };
        let bytes = super::read_bytes(raw, 32);
        let hex: String = bytes.iter().map(|b| format!("{b:02x} ")).collect();
        // Prefer retargeting a `jmp rel32` thunk (Ch2 call sites): keep REAL_SETOPT as the absolute
        // target and overwrite the thunk (+ int3 pad) with a 14-byte abs jump to our wrapper.
        // Detouring the follow target stole the wrong prologue (setopt options like -1965466640, AV).
        if bytes.first() == Some(&0xE9) {
            let real = follow_jmp_thunk(raw);
            SETOPT_VERIFY_ONLY.store(1, Ordering::Relaxed);
            REAL_SETOPT.store(real, Ordering::Relaxed);
            let wrapper = setopt_wrapper as usize;
            match unsafe { write_abs_jump(raw, wrapper) } {
                Ok(()) => {
                    super::log(&format!(
                        "modern build: retargeted CURLOPT jmp thunk rva {:#x} -> real {:#x}, wrap {:#x} (t={}s); re-arming",
                        raw - module,
                        real - module,
                        wrapper,
                        attempt + 1
                    ));
                    std::thread::spawn(move || rearm_setopt_jump(raw, wrapper));
                }
                Err(e) => super::log(&format!(
                    "modern build: jmp thunk retarget failed at rva {:#x} ({e}); bytes: {hex}",
                    raw - module
                )),
            }
            return;
        }
        if !stealable_prologue(&bytes, 14) {
            super::log(&format!("modern build: curl_easy_setopt at rva {:#x} is not stealable; bytes: {hex}", raw - module));
            return;
        }
        SETOPT_VERIFY_ONLY.store(1, Ordering::Relaxed);
        match unsafe { super::detour(raw, 14, setopt_wrapper as usize) } {
            Ok(real) => {
                REAL_SETOPT.store(real, Ordering::Relaxed);
                super::log(&format!(
                    "modern build: delayed setopt verify-only wrap at rva {:#x} (t={}s); re-arming jump every 2s",
                    raw - module,
                    attempt + 1
                ));
                let target = raw;
                let wrapper = setopt_wrapper as usize;
                std::thread::spawn(move || rearm_setopt_jump(target, wrapper));
            }
            Err(e) => super::log(&format!("modern build: delayed setopt wrap failed ({e}); bytes were: {hex}")),
        }
        return;
    }
    super::log("modern build: delayed SSL wrap gave up; libcurl still verifies Retrora's certificate");
}

/// Stage Retrora's CA and set `SSL_CERT_FILE` / `CURL_CA_BUNDLE` / `SSL_CERT_DIR` in the process environment.
/// Returns `(file_path, dir_path)` for callers that also want to patch OpenSSL's baked strings.
fn stage_openssl_ca_env() -> Option<(&'static str, Option<&'static str>)> {
    let src = super::server_certificate_file();
    let Ok(mut pem) = std::fs::read(&src) else {
        super::log(&format!("modern build: could not read CA from {}", src.display()));
        return None;
    };
    if !pem.ends_with(b"\n") {
        pem.push(b'\n');
    }
    // Append Windows ROOT CAs (incl. ISRG Root X1 for Let's Encrypt) so OpenSSL trusts public hosts too.
    let roots_pem = super::windows_root_certificates_pem(&[]);
    if !roots_pem.is_empty() {
        pem.extend_from_slice(&roots_pem);
    }
    let file_candidates = [r"C:\Retrora\ca.pem", r"E:\Retrora\ca.pem"];
    let dir_candidates = [r"C:\Retrora\certs", r"E:\Retrora\certs"];
    let write_atomic = |dest: &str, bytes: &[u8]| -> bool {
        let tmp = format!("{dest}.tmp");
        if std::fs::write(&tmp, bytes).is_ok() {
            if std::fs::rename(&tmp, dest).is_ok() {
                return true;
            }
            let _ = std::fs::remove_file(&tmp);
        }
        std::fs::write(dest, bytes).is_ok()
    };
    let retrora_only = std::fs::read(&src).unwrap_or_default();
    let mut file_path: Option<&'static str> = None;
    for path in file_candidates {
        if let Some(parent) = std::path::Path::new(path).parent() {
            let _ = std::fs::create_dir_all(parent);
        }
        if write_atomic(path, &pem) {
            file_path = Some(path);
            break;
        }
    }
    let mut dir_path: Option<&'static str> = None;
    for path in dir_candidates {
        if std::fs::create_dir_all(path).is_ok() {
            let _ = write_atomic(&format!(r"{path}\ca.pem"), &pem);
            let _ = write_atomic(&format!(r"{path}\retrora.0"), &retrora_only);
            // OpenSSL X509_LOOKUP_hash_dir requires `<subject_hash>.0` filenames (SHA-1 new / MD5 old).
            let _ = write_atomic(&format!(r"{path}\fe080f8b.0"), &retrora_only);
            let _ = write_atomic(&format!(r"{path}\eea84cb0.0"), &retrora_only);
            dir_path = Some(path);
            break;
        }
    }
    let Some(path) = file_path else {
        super::log("modern build: could not stage CA at C:\\Retrora\\ca.pem or E:\\Retrora\\ca.pem");
        return None;
    };
    // Prefer env overrides: curl / OpenSSL 1.1 honour these immediately without scanning the exe.
    set_process_env("SSL_CERT_FILE", path);
    set_process_env("CURL_CA_BUNDLE", path);
    if let Some(dir) = dir_path {
        set_process_env("SSL_CERT_DIR", dir);
    }
    super::log(&format!(
        "modern build: staged Retrora CA + Windows ROOT bundle ({} bytes) -> {path} (from {})",
        pem.len(),
        src.display()
    ));
    Some((path, dir_path))
}

/// Stage Retrora's CA and rewrite OpenSSL's baked `C:\Windows/cert.pem` / `C:\Windows/certs` strings so
/// `SSL_CTX_set_default_verify_paths` loads it. Data-only — not .text.
fn patch_openssl_ca_file(module: usize) {
    let Some((path, dir_path)) = stage_openssl_ca_env() else {
        return;
    };
    let mut dir_hits = 0usize;
    if let Some(dir) = dir_path {
        for baked in [b"C:\\Windows/certs".as_slice(), b"C:\\Windows\\certs".as_slice()] {
            dir_hits += patch_baked_string_all(module, baked, dir.as_bytes());
        }
    }
    let mut file_hits = 0usize;
    for baked in [b"C:\\Windows/cert.pem".as_slice(), b"C:\\Windows\\cert.pem".as_slice()] {
        file_hits += patch_baked_string_all(module, baked, path.as_bytes());
    }
    super::log(&format!(
        "modern build: OpenSSL CA paths patched (cert.pem hits={file_hits} -> {path}, certs dir hits={dir_hits} -> {})",
        dir_path.unwrap_or("none")
    ));
}

fn set_process_env(name: &str, value: &str) {
    use std::os::windows::ffi::OsStrExt;
    let name_w: Vec<u16> = std::ffi::OsStr::new(name).encode_wide().chain(std::iter::once(0)).collect();
    let value_w: Vec<u16> = std::ffi::OsStr::new(value).encode_wide().chain(std::iter::once(0)).collect();
    unsafe {
        SetEnvironmentVariableW(name_w.as_ptr(), value_w.as_ptr());
        // Rust 2024: `set_var` is unsafe (races with other getenv); only the helper thread touches these.
        std::env::set_var(name, value);
    }
}

fn patch_baked_string_all(module: usize, baked: &[u8], replacement: &[u8]) -> usize {
    if replacement.len() > baked.len() {
        return 0;
    }
    let mut bytes = replacement.to_vec();
    while bytes.len() < baked.len() {
        bytes.push(0);
    }
    let mut hits = 0usize;
    while hits < 16 {
        let Some(at) = find_in_module(module, baked) else {
            break;
        };
        unsafe {
            let mut old = 0u32;
            if VirtualProtect(at as *mut std::ffi::c_void, bytes.len(), 0x04, &mut old) == 0 {
                break;
            }
            std::ptr::copy_nonoverlapping(bytes.as_ptr(), at as *mut u8, bytes.len());
            VirtualProtect(at as *mut std::ffi::c_void, bytes.len(), old, &mut old);
        }
        hits += 1;
    }
    hits
}

fn winsock_redirect(module: usize) {
    let mut hooked = Vec::new();
    for (function, wrapper, slot) in [
        ("GetAddrInfoW", getaddrinfo_w_wrapper as usize, &REAL_GETADDRINFO_W),
        ("GetAddrInfoExW", getaddrinfoex_w_wrapper as usize, &REAL_GETADDRINFOEX_W),
        ("getaddrinfo", getaddrinfo_wrapper as usize, &REAL_GETADDRINFO),
        ("WSAIoctl", wsaioctl_wrapper as usize, &REAL_WSAIOCTL),
    ] {
        match unsafe { super::hook_import(module, "ws2_32.dll", function, wrapper) } {
            Ok(original) => {
                slot.store(original, Ordering::Relaxed);
                hooked.push(function);
            }
            Err(e) => super::log(&format!("winsock: {function} not hooked ({e})")),
        }
    }
    // `connect` is ws2_32 ordinal 4, imported by ordinal (not by name), so it needs the ordinal hook. Without it the game reaches
    // the synthetic loopback address but on port 443, where nothing listens.
    match unsafe { super::hook_import_ordinal(module, "ws2_32.dll", 4, connect_wrapper as usize) } {
        Ok(original) => {
            REAL_CONNECT.store(original, Ordering::Relaxed);
            hooked.push("connect");
        }
        Err(e) => {
            // Some builds import it by name too; try that before giving up.
            match unsafe { super::hook_import(module, "ws2_32.dll", "connect", connect_wrapper as usize) } {
                Ok(original) => {
                    REAL_CONNECT.store(original, Ordering::Relaxed);
                    hooked.push("connect");
                }
                Err(e2) => super::log(&format!("winsock: connect not hooked (ordinal: {e}; by name: {e2})")),
            }
        }
    }
    super::log(&format!("modern build: domain-pinned UE4 build; Epic's requests are redirected in Windows' networking ({}) to {}", hooked.join(", "), services_host()));
    start_winsock_module_scan();
}

fn remember_winsock(slot: &AtomicUsize, original: usize, wrapper: usize) {
    if original != 0 && original != wrapper {
        let _ = slot.compare_exchange(0, original, Ordering::Relaxed, Ordering::Relaxed);
    }
}

fn hook_winsock_module(module: usize) -> bool {
    let mut hooked = false;
    if let Ok(original) = unsafe { super::hook_import(module, "ws2_32.dll", "GetAddrInfoExW", getaddrinfoex_w_wrapper as usize) } {
        remember_winsock(&REAL_GETADDRINFOEX_W, original, getaddrinfoex_w_wrapper as usize);
        hooked = true;
    }
    if let Ok(original) = unsafe { super::hook_import(module, "ws2_32.dll", "GetAddrInfoW", getaddrinfo_w_wrapper as usize) } {
        remember_winsock(&REAL_GETADDRINFO_W, original, getaddrinfo_w_wrapper as usize);
        hooked = true;
    }
    if let Ok(original) = unsafe { super::hook_import(module, "ws2_32.dll", "getaddrinfo", getaddrinfo_wrapper as usize) } {
        remember_winsock(&REAL_GETADDRINFO, original, getaddrinfo_wrapper as usize);
        hooked = true;
    }
    if let Ok(original) = unsafe { super::hook_import(module, "ws2_32.dll", "connect", connect_wrapper as usize) } {
        remember_winsock(&REAL_CONNECT, original, connect_wrapper as usize);
        hooked = true;
    }
    if let Ok(original) = unsafe { super::hook_import_ordinal(module, "ws2_32.dll", 4, connect_wrapper as usize) } {
        remember_winsock(&REAL_CONNECT, original, connect_wrapper as usize);
        hooked = true;
    }
    if let Ok(original) = unsafe { super::hook_import(module, "ws2_32.dll", "WSAIoctl", wsaioctl_wrapper as usize) } {
        remember_winsock(&REAL_WSAIOCTL, original, wsaioctl_wrapper as usize);
        hooked = true;
    }
    for dll in ["kernel32.dll", "kernelbase.dll"] {
        if let Ok(original) = unsafe { super::hook_import(module, dll, "GetProcAddress", getproc_wrapper as usize) } {
            remember_winsock(&REAL_GETPROC, original, getproc_wrapper as usize);
            hooked = true;
        }
    }
    hooked
}

fn start_winsock_module_scan() {
    static STARTED: AtomicU32 = AtomicU32::new(0);
    if STARTED.compare_exchange(0, 1, Ordering::Relaxed, Ordering::Relaxed).is_err() {
        return;
    }
    std::thread::spawn(|| {
        let mut seen = std::collections::HashSet::<usize>::new();
        for _ in 0..3600 {
            let mut modules = [0usize; 256];
            let mut needed = 0u32;
            let ok = unsafe { K32EnumProcessModules(-1, modules.as_mut_ptr(), (modules.len() * std::mem::size_of::<usize>()) as u32, &mut needed) };
            if ok != 0 {
                let count = (needed as usize / std::mem::size_of::<usize>()).min(modules.len());
                for &module in &modules[..count] {
                    if module == 0 || !seen.insert(module) {
                        continue;
                    }
                    if hook_winsock_module(module) {
                        let mut name = [0u16; 260];
                        let len = unsafe { GetModuleFileNameW(module as isize, name.as_mut_ptr(), name.len() as u32) } as usize;
                        let label = String::from_utf16_lossy(&name[..len]);
                        super::log(&format!("winsock: payment browser lookup hooked in {label}"));
                    }
                }
            }
            unsafe { Sleep(1000) };
        }
    });
}

/// The helper's work in a modern build.
pub fn main(module: usize) {
    GAME.store(module, Ordering::Relaxed);
    // The start-up check and RequestExit patterns are the UE5 builds' (the caldera / EOS anti-cheat attestation that a UE4 build,
    // 12.x / 13.x, does not have). Their byte patterns can false-match elsewhere in a UE4 build and detouring that corrupts it, so
    // they run only for a real UE5 build; a domain-pinned UE4 build needs only the request redirect below.
    let ue5 = release_major(module).is_some_and(|season| season >= MODERN_FROM);
    if ue5 {
        if let Some(at) = find_code_hinted(module, APP_ES_INIT, 0x2020afc) {
            match unsafe { super::detour(at, 14, app_es_init_wrapper as usize) } {
                Ok(real) => {
                    REAL_APP_ES_INIT.store(real, Ordering::Relaxed);
                    super::log(&format!("modern build: the start-up check at rva {:#x} is watched", at - module));
                }
                Err(e) => super::log(&format!("modern build: the start-up check not watched ({e})")),
            }
        }
        if let Some(at) = find_code_hinted(module, REQUEST_EXIT, 0x3558718) {
            // The first four instructions (15 bytes) move to the trampoline: no relative addresses among them.
            match unsafe { super::detour(at, 15, request_exit_wrapper as usize) } {
                Ok(real) => {
                    REAL_REQUEST_EXIT.store(real, Ordering::Relaxed);
                    super::log(&format!("modern build: RequestExit at rva {:#x} is watched", at - module));
                }
                Err(e) => super::log(&format!("modern build: RequestExit not watched ({e})")),
            }
        }
        if let Some(at) = find_code_hinted(module, LOBBY_ASSIGN, 0x50421b8) {
            match unsafe { super::detour(at, 16, lobby_assign_wrapper as usize) } {
                Ok(real) => {
                    REAL_LOBBY_ASSIGN.store(real, Ordering::Relaxed);
                    super::log(&format!("modern build: null lobby assign at rva {:#x} is guarded", at - module));
                }
                Err(e) => super::log(&format!("modern build: null lobby assign not guarded ({e})")),
            }
        }
        if let Some(at) = find_code_hinted(module, LOBBY_COPY, 0x3cc2db0) {
            match unsafe { super::detour(at, 15, lobby_copy_wrapper as usize) } {
                Ok(real) => {
                    REAL_LOBBY_COPY.store(real, Ordering::Relaxed);
                    super::log(&format!("modern build: null lobby copy at rva {:#x} is guarded", at - module));
                }
                Err(e) => super::log(&format!("modern build: null lobby copy not guarded ({e})")),
            }
        }
        if let Some(at) = find_code_hinted(module, LOBBY_BROADCAST, 0x853e8e4) {
            match unsafe { super::detour(at, 14, lobby_broadcast_wrapper as usize) } {
                Ok(real) => {
                    REAL_LOBBY_BROADCAST.store(real, Ordering::Relaxed);
                    super::log(&format!("modern build: null lobby broadcast at rva {:#x} uses an empty source", at - module));
                }
                Err(e) => super::log(&format!("modern build: null lobby broadcast not guarded ({e})")),
            }
        }
        if helios_local_match_enabled() {
            hook_harvesting();
            hook_mantling(module);
            if let (Some(at), Some(furl_ctor)) = (
                find_code_hinted(module, UE5_BROWSE, 0x1d7aee4),
                find_code_hinted(module, UE5_FURL_CTOR_SIG, 0x1bc0794),
            ) {
                UE5_FURL_CTOR.store(furl_ctor, Ordering::Relaxed);
                match unsafe { super::detour(at, 21, ue5_browse_wrapper as usize) } {
                    Ok(real) => {
                        REAL_UE5_BROWSE.store(real, Ordering::Relaxed);
                        if let Ok(peek) = unsafe { super::hook_import(module, "user32.dll", "PeekMessageW", ue5_peek_message_w as usize) } {
                            REAL_UE5_PEEK.store(peek, Ordering::Relaxed);
                        }
                        super::log(&format!(
                            "modern build: UEngine::Browse at rva {:#x} is hooked (FURL::FURL at {:#x}, PeekMessageW={:#x})",
                            at - module,
                            furl_ctor - module,
                            REAL_UE5_PEEK.load(Ordering::Relaxed)
                        ));
                    }
                    Err(e) => super::log(&format!("modern build: UEngine::Browse not hooked ({e})")),
                }
            }
            if let Some(at) = find_code_hinted(module, UE5_READY_TO_START, 0x1ff6c90) {
                match unsafe { super::detour(at, 16, ue5_ready_to_start_wrapper as usize) } {
                    Ok(real) => {
                        REAL_UE5_READY_TO_START.store(real, Ordering::Relaxed);
                        super::log(&format!("modern build: ReadyToStartMatch at rva {:#x} is hooked", at - module));
                    }
                    Err(e) => super::log(&format!("modern build: ReadyToStartMatch not hooked ({e})")),
                }
            }
            if let Some(at) = find_code_hinted(module, UE5_POST_LOGIN, 0x8515670) {
                match unsafe { super::detour(at, 16, ue5_post_login_wrapper as usize) } {
                    Ok(real) => {
                        REAL_UE5_POST_LOGIN.store(real, Ordering::Relaxed);
                        super::log(&format!("modern build: PostLogin at rva {:#x} is hooked", at - module));
                    }
                    Err(e) => super::log(&format!("modern build: PostLogin not hooked ({e})")),
                }
            }
            if let Some(at) = find_code_hinted(module, UE5_PC_ON_READY_SIG, 0x20bb704) {
                UE5_PC_ON_READY.store(at, Ordering::Relaxed);
                super::log(&format!("modern build: OnReadyToStartMatch located at rva {:#x}", at - module));
            }
            if let Some(at) = find_code_hinted(module, UE5_GET_PLAYLIST_MGR_SIG, 0x8e5861c) {
                UE5_GET_PLAYLIST_MGR.store(at, Ordering::Relaxed);
            }
            if let Some(at) = find_code_hinted(module, UE5_FIND_PLAYLIST_SIG, 0x2612548) {
                UE5_FIND_PLAYLIST.store(at, Ordering::Relaxed);
            }
            if let Some(at) = find_code_hinted(module, UE5_ON_REP_PLAYLIST_SIG, 0x277000c) {
                UE5_ON_REP_PLAYLIST.store(at, Ordering::Relaxed);
            }
            if let Some(at) = find_code_hinted(module, UE5_GET_GAMESTATE_SIG, 0x85a3668) {
                UE5_GET_GAMESTATE.store(at, Ordering::Relaxed);
            }
            if let Some(at) = find_code_hinted(module, UE5_ON_REP_HERO_TYPE_SIG, 0x2665e58) {
                UE5_ON_REP_HERO_TYPE.store(at, Ordering::Relaxed);
            }
            if let Some(at) = find_code_hinted(module, UE5_ON_REP_CHAR_DATA_SIG, 0x97aa2b4) {
                UE5_ON_REP_CHAR_DATA.store(at, Ordering::Relaxed);
            }
            if let Some(at) = find_code_hinted(module, UE5_STATIC_LOAD_OBJ_SIG, 0x1e56cd0) {
                UE5_STATIC_LOAD_OBJ.store(at, Ordering::Relaxed);
            }
            if let Some(at) = find_code_hinted(module, UE5_LOAD_ASSET_BLOCKING_SIG, 0x108f448) {
                UE5_LOAD_ASSET_BLOCKING.store(at, Ordering::Relaxed);
            }
            if let Some(at) = find_code_hinted(module, UE5_UPDATE_CHAR_PARTS_VIS_SIG, 0x12a82b0) {
                UE5_UPDATE_CHAR_PARTS_VIS.store(at, Ordering::Relaxed);
            }
            if let Some(at) = find_code_hinted(module, UE5_K2_GIVE_ABILITY_SIG, 0x727d640) {
                UE5_K2_GIVE_ABILITY.store(at, Ordering::Relaxed);
            }
            if let Some(at) = find_code_hinted(module, UE5_CREATE_TEMP_ITEM_SIG, 0x2e3c688) {
                UE5_CREATE_TEMP_ITEM.store(at, Ordering::Relaxed);
            }
            if let Some(at) = find_code_hinted(module, UE5_SET_OWNING_PC_SIG, 0x90bf274) {
                UE5_SET_OWNING_PC.store(at, Ordering::Relaxed);
            }
            if let Some(at) = find_code_hinted(module, UE5_HANDLE_INV_LOCAL_UPDATE_SIG, 0x19e0c84) {
                UE5_HANDLE_INV_LOCAL_UPDATE.store(at, Ordering::Relaxed);
            }
            if let Some(at) = find_code_hinted(module, UE5_EQUIP_WEAPON_DEF_SIG, 0x95fa8d4) {
                UE5_EQUIP_WEAPON_DEF.store(at, Ordering::Relaxed);
            }
            if let Some(at) = find_code_hinted(module, UE5_TARRAY_RESIZE_SIG, 0x112dc20) {
                UE5_TARRAY_RESIZE.store(at, Ordering::Relaxed);
            }
            if let Some(at) = find_code_hinted(module, UE5_BEGIN_DEFERRED_SPAWN_SIG, 0x276c5f4) {
                UE5_BEGIN_DEFERRED_SPAWN.store(at, Ordering::Relaxed);
            }
            if let Some(at) = find_code_hinted(module, UE5_FINISH_SPAWNING_ACTOR_SIG, 0x1a0c3b4) {
                UE5_FINISH_SPAWNING_ACTOR.store(at, Ordering::Relaxed);
            }
            if let Some(at) = find_code_hinted(module, UE5_INIT_QUICKBARS_SIG, 0x1f13d40) {
                UE5_INIT_QUICKBARS.store(at, Ordering::Relaxed);
            }
            if let Some(at) = find_code_hinted(module, UE5_BROADCAST_QB_INIT_SIG, 0x3cc3f70) {
                UE5_BROADCAST_QB_INIT.store(at, Ordering::Relaxed);
            }
            if let Some(at) = find_code_hinted(module, UE5_ON_REP_PLAYERS_LEFT_SIG, 0x15fb1b4) {
                UE5_ON_REP_PLAYERS_LEFT.store(at, Ordering::Relaxed);
            }
            if let Some(at) = find_code_hinted(module, UE5_BROADCAST_DELEGATE_SIG, 0xfef40c) {
                UE5_BROADCAST_DELEGATE.store(at, Ordering::Relaxed);
            }
            if let Some(at) = find_code_hinted(module, UE5_ON_REP_EDIT_ACTOR_SIG, 0x9c11b64) {
                UE5_ON_REP_EDIT_ACTOR.store(at, Ordering::Relaxed);
            }
            if let Some(at) = find_code_hinted(module, UE5_POSSESS_SIG, 0x6353188) {
                UE5_POSSESS.store(at, Ordering::Relaxed);
            }
            if let Some(at) = find_code_hinted(module, UE5_SET_HEALTH_SIG, 0x960ccdc) {
                UE5_SET_HEALTH.store(at, Ordering::Relaxed);
            }
            if let Some(at) = find_code_hinted(module, UE5_SET_SHIELD_SIG, 0x960d7b8) {
                UE5_SET_SHIELD.store(at, Ordering::Relaxed);
            }
            if let Some(at) = find_code_hinted(module, UE5_SET_ACTOR_ROT_SIG, 0x292abe8) {
                UE5_SET_ACTOR_ROT.store(at, Ordering::Relaxed);
            }
            if let Some(at) = find_code_hinted(module, UE5_SET_ACTOR_LOC_SIG, 0x1a065c0) {
                UE5_SET_ACTOR_LOC.store(at, Ordering::Relaxed);
                super::log(&format!("modern build: SetActorLocation located at rva {:#x}", at - module));
            }
            if let Some(at) = find_code_hinted(module, UE5_BEGIN_SKYDIVING_SIG, 0x96288f4) {
                UE5_BEGIN_SKYDIVING.store(at, Ordering::Relaxed);
                super::log(&format!("modern build: BeginSkydiving located at rva {:#x}", at - module));
            }
            if let Some(at) = find_code_hinted(module, UE5_GET_COSMETIC_LOADOUT_SIG, 0xf598e3) {
                UE5_GET_COSMETIC_LOADOUT.store(at, Ordering::Relaxed);
                super::log(&format!("modern build: GetCosmeticLoadout located at rva {:#x}", at - module));
            }
            if let Some(at) = find_code_hinted(module, UE5_ON_REP_KILLS_SIG, 0x1c81570) {
                UE5_ON_REP_KILLS.store(at, Ordering::Relaxed);
            }
            if let Some(at) = find_code_hinted(module, UE5_ON_REP_WINNING_PS_SIG, 0x3236b14) {
                UE5_ON_REP_WINNING_PS.store(at, Ordering::Relaxed);
            }
            if let Some(at) = find_code_hinted(module, UE5_GIVE_ABILITY_ACTIVATE_ONCE_SIG, 0x727afa8) {
                UE5_GIVE_ABILITY_ACTIVATE_ONCE.store(at, Ordering::Relaxed);
            }
            if let Some(at) = find_code_hinted(module, UE5_WEAK_OBJECT_PTR_GET_SIG, 0xf86304) {
                let disp = unsafe { std::ptr::read_unaligned((at + 0x2a) as *const i32) };
                let objects_addr = ((at + 0x2e) as isize + disp as isize) as usize;
                UE5_GUOBJECT_ARRAY_OBJECTS.store(objects_addr, Ordering::Relaxed);
            } else {
                UE5_GUOBJECT_ARRAY_OBJECTS.store(module + 0x1175a240, Ordering::Relaxed);
            }
            const UE5_SET_ACTIVE_MUSIC_PACK_SIG: &[Option<u8>] = &[
                Some(0xf3), Some(0x0f), Some(0x11), Some(0x54), Some(0x24), Some(0x18), Some(0x55), Some(0x53),
                Some(0x56), Some(0x57), Some(0x41), Some(0x56), Some(0x48), Some(0x8d), Some(0x6c), Some(0x24),
                Some(0xc9), Some(0x48), Some(0x81), Some(0xec), Some(0xb0), Some(0x00), Some(0x00), Some(0x00),
            ];
            const UE5_GET_LOADING_SCREEN_MUSIC_SIG: &[Option<u8>] = &[
                Some(0x40), Some(0x53), Some(0x48), Some(0x83), Some(0xec), Some(0x20), Some(0x83), Some(0x3d),
                None, None, None, None, Some(0x00), Some(0x0f), Some(0x84), None, None, None, None,
                Some(0x48), Some(0x8b), Some(0x99), Some(0x08), Some(0x01), Some(0x00), Some(0x00),
            ];
            if let Some(at) = find_code_hinted(module, UE5_SET_ACTIVE_MUSIC_PACK_SIG, 0x1e76a18) {
                UE5_SET_ACTIVE_MUSIC_PACK.store(at, Ordering::Relaxed);
            }
            if let Some(at) = find_code_hinted(module, UE5_GET_LOADING_SCREEN_MUSIC_SIG, 0x31e6144) {
                let disp = unsafe { std::ptr::read_unaligned((at + 8) as *const i32) };
                let cvar_addr = ((at + 13) as isize + disp as isize) as usize;
                UE5_LOADING_SCREEN_MUSIC_CVAR.store(cvar_addr, Ordering::Relaxed);
            }
            if let Some(at) = find_code_hinted(module, UE5_MAP_PANEL_UPDATE_SIG, 0xa6a4004) {
                // At `at + 0x4f` (`0xa6a4053`), `74 27` (`je +0x27` -> `0xa6a407c`) skips the block that
                // dereferences `[rbx+0x368]` (null on local Helios_Terrain, crashing at `[0+0x290]`).
                // Patching `74 27` -> `eb 27` (`jmp +0x27`) skips only that null widget sync while letting
                // the rest of the Full-Screen Map update (`0xa6a407c..0xa6a416f`) run normally!
                unsafe {
                    let jcc = (at + 0x4f) as *mut u8;
                    if std::ptr::read_volatile(jcc) == 0x74 && std::ptr::read_volatile(jcc.add(1)) == 0x27 {
                        let mut old = 0u32;
                        if VirtualProtect(jcc as *mut std::ffi::c_void, 2, 0x40, &mut old) != 0 {
                            std::ptr::write_volatile(jcc, 0xeb);
                            VirtualProtect(jcc as *mut std::ffi::c_void, 2, old, &mut old);
                            super::log(&format!(
                                "modern build: patched FullScreenMapPanel null-widget jcc at rva {:#x} (74 27 -> eb 27)",
                                (at + 0x4f) - module
                            ));
                        }
                    }
                    // Also hook `SAthenaMapZoomer::Tick` vtable slot (`0xd081868`) so if `[this + 0x368]`
                    // stayed NULL during early widget construction, we rebuild its child map layer once
                    // `AFortMiniMapManager` is live so `M` renders the full Chapter 5 Helios island!
                    let vt_slot = (module + 0xd081868) as *mut usize;
                    if super::read_u64(vt_slot as usize) as usize == at {
                        let mut old_vt = 0u32;
                        if VirtualProtect(vt_slot as *mut std::ffi::c_void, 8, 0x04, &mut old_vt) != 0 {
                            UE5_ORIG_MAP_ZOOMER_TICK.store(at, Ordering::Relaxed);
                            std::ptr::write_volatile(vt_slot, ue5_map_zoomer_tick_wrapper as *const () as usize);
                            VirtualProtect(vt_slot as *mut std::ffi::c_void, 8, old_vt, &mut old_vt);
                            super::log("modern build: hooked SAthenaMapZoomer::Tick vtable slot 0xd081868");
                        }
                    }
                    // Guard `0x8a70ea1` against `Owner->RootComponent == NULL` during World Partition cell
                    // unload (replaces 12B `mov rax,rdx; neg rax; sbb rcx,rcx; and rcx,rdx` with
                    // `test rdx,rdx; jz 0x8a710c9; mov rcx,rdx` so `[rcx+0xf8]` never dereferences NULL).
                    let null_root_site = (module + 0x8a70ea1) as *mut u8;
                    let orig_12: [u8; 12] = [0x48, 0x8b, 0xc2, 0x48, 0xf7, 0xd8, 0x48, 0x1b, 0xc9, 0x48, 0x23, 0xca];
                    let mut cur_12 = [0u8; 12];
                    for i in 0..12 {
                        cur_12[i] = std::ptr::read_volatile(null_root_site.add(i));
                    }
                    if cur_12 == orig_12 {
                        let patch_12: [u8; 12] = [0x48, 0x85, 0xd2, 0x0f, 0x84, 0x1f, 0x02, 0x00, 0x00, 0x48, 0x8b, 0xca];
                        let mut old_nr = 0u32;
                        if VirtualProtect(null_root_site as *mut std::ffi::c_void, 12, 0x40, &mut old_nr) != 0 {
                            for (i, &b) in patch_12.iter().enumerate() {
                                std::ptr::write_volatile(null_root_site.add(i), b);
                            }
                            VirtualProtect(null_root_site as *mut std::ffi::c_void, 12, old_nr, &mut old_nr);
                            super::log("modern build: patched null-RootComponent guard at rva 0x8a70ea1");
                        }
                    }
                }
            }
            hide_parental_controls_ui(module);
            hook_retrora_settings_registry(module);
            hook_custom_matchmaking_flow(module);
            disable_demo_replay_recording(module);
            if std::env::var("RETRORA_NO_ADMIN_PANEL").as_deref() != Ok("1") {
                start_helios_admin_bridge();
            }
            super::log(&format!(
                "modern build: playlist helpers gs={:#x} mgr={:#x} find={:#x} on_rep={:#x} hero_rep={:#x} char_rep={:#x} load_obj={:#x} soft_load={:#x} vis={:#x} give_ab={:#x} temp_item={:#x} inv_upd={:#x} equip={:#x} resize={:#x}",
                UE5_GET_GAMESTATE.load(Ordering::Relaxed).saturating_sub(module),
                UE5_GET_PLAYLIST_MGR.load(Ordering::Relaxed).saturating_sub(module),
                UE5_FIND_PLAYLIST.load(Ordering::Relaxed).saturating_sub(module),
                UE5_ON_REP_PLAYLIST.load(Ordering::Relaxed).saturating_sub(module),
                UE5_ON_REP_HERO_TYPE.load(Ordering::Relaxed).saturating_sub(module),
                UE5_ON_REP_CHAR_DATA.load(Ordering::Relaxed).saturating_sub(module),
                UE5_STATIC_LOAD_OBJ.load(Ordering::Relaxed).saturating_sub(module),
                UE5_LOAD_ASSET_BLOCKING.load(Ordering::Relaxed).saturating_sub(module),
                UE5_UPDATE_CHAR_PARTS_VIS.load(Ordering::Relaxed).saturating_sub(module),
                UE5_K2_GIVE_ABILITY.load(Ordering::Relaxed).saturating_sub(module),
                UE5_CREATE_TEMP_ITEM.load(Ordering::Relaxed).saturating_sub(module),
                UE5_HANDLE_INV_LOCAL_UPDATE.load(Ordering::Relaxed).saturating_sub(module),
                UE5_EQUIP_WEAPON_DEF.load(Ordering::Relaxed).saturating_sub(module),
                UE5_TARRAY_RESIZE.load(Ordering::Relaxed).saturating_sub(module),
            ));
        }
    }
    if std::env::var("RETRORA_NO_REDIRECT").as_deref() == Ok("1") {
        super::log("modern build: requests are left alone (RETRORA_NO_REDIRECT=1)");
        return;
    }
    // The libcurl redirect (a .text detour) is only safe at start-up on the UE5 builds. On a domain-pinned UE 4.25 build
    // (12.x / 13.x) an immediate curl_easy_setopt detour crashes during engine init, so those builds are redirected in
    // Windows' networking imports instead (`winsock_redirect`). Peer verification still fails (libcurl error 60): the game's
    // OpenSSL CA list is not the Windows store the helper injects into, and `n.VerifyPeer=0` is re-forced by packaged config.
    // After the frontend is up, a delayed wrap turns only SSL verify off (winsock already carries the hosts). Skip with
    // `RETRORA_NO_DELAYED_SSL=1`. `RETRORA_FORCE_CURL_WRAP=1` wraps immediately instead (diagnostic; can crash at init).
    if !ue5 && std::env::var("RETRORA_FORCE_CURL_WRAP").as_deref() != Ok("1") {
        winsock_redirect(module);
        // OpenSSL ignores the Windows store the helper fills; point its baked OPENSSLDIR cert.pem at Retrora's CA.
        patch_openssl_ca_file(module);
        // Curl latches bVerifyPeer=true before ini CVars apply. .text abs-jmps into the helper AV under CFG
        // (0xc0000005, zero setopt hits). HWBP on the VERIFYPEER imm call-site never fired and swallowed
        // foreign SINGLE_STEPs. Default: winsock + OPENSSLDIR CA(+leaf) bundle only — enough for 13.40
        // Completing Sign-in (2026-11-20). Opt in: RETRORA_CH2_HWBP=1 or RETRORA_CH2_TEXT_WRAP=1.
        if std::env::var("RETRORA_CH2_HWBP").as_deref() == Ok("1") {
            std::thread::spawn(move || delayed_ssl_hwbp(module));
        } else if std::env::var("RETRORA_CH2_TEXT_WRAP").as_deref() == Ok("1")
            || std::env::var("RETRORA_FORCE_CURL_WRAP").as_deref() == Ok("1")
        {
            std::thread::spawn(move || delayed_ssl_wrap(module));
        }
        return;
    }
    let Some(setopt) = find_code_hinted(module, CURL_EASY_SETOPT, 0x4185ca0).or_else(|| locate_setopt(module)) else {
        super::log("modern build: curl_easy_setopt not found; requests go to Epic");
        return;
    };
    // The first three instructions (14 bytes) move to the trampoline: no relative addresses among them.
    match unsafe { super::detour(setopt, 14, setopt_wrapper as usize) } {
        Ok(real) => {
            REAL_SETOPT.store(real, Ordering::Relaxed);
            super::log(&format!("modern build: curl_easy_setopt at rva {:#x} is wrapped; Epic's hosts go to {}", setopt - module, services_host()));
        }
        Err(e) => super::log(&format!("modern build: curl_easy_setopt not wrapped ({e})")),
    }
    // EOS loads early: spawn its watcher BEFORE scanning the 150MB exe for OpenSSL strings so TokenGrantv2 is never missed.
    std::thread::spawn(|| {
        let name: Vec<u16> = "EOSSDK-Win64-Shipping.dll\0".encode_utf16().collect();
        for _ in 0..60_000 {
            let eos = unsafe { GetModuleHandleW(name.as_ptr()) } as usize;
            if eos != 0 {
                match find_code(eos, CURL_EASY_SETOPT).map(|at| (at, unsafe { super::detour(at, 14, setopt_wrapper_eos as usize) })) {
                    Some((at, Ok(real))) => {
                        REAL_SETOPT_EOS.store(real, Ordering::Relaxed);
                        super::log(&format!("modern build: EOS's curl_easy_setopt at rva {:#x} is wrapped", at - eos));
                    }
                    Some((_, Err(e))) => super::log(&format!("modern build: EOS's curl_easy_setopt not wrapped ({e})")),
                    None => super::log("modern build: EOS's curl_easy_setopt not found"),
                }
                return;
            }
            unsafe { Sleep(5) };
        }
        super::log("modern build: EOS never loaded");
    });
    // UE5 XMPP (`wss://xmpp-service-prod.ol.epicgames.com:443` / `:5222`) uses libwebsockets + OpenSSL rather than libcurl.
    // Redirect only XMPP/notifications (8453) in Winsock and stage Retrora's CA via SSL_CERT_FILE (no 150MB exe scan).
    UE5_XMPP_OVER_WS.store(1, Ordering::Relaxed);
    winsock_redirect(module);
    let _ = stage_openssl_ca_env();
    start_vbucks_purchase_watch();
    start_vbucks_page();
}

const VBUCKS_PAGE_PORT: u16 = 8461;
static PENDING_VBUCKS_PACK: AtomicI64 = AtomicI64::new(0);

fn vbucks_page_html(pack: i64) -> String {
    let pack = match pack {
        1000 | 2800 | 4200 | 5000 | 7500 | 13500 => pack,
        _ => 1000,
    };
    let formatted = match pack {
        1000 => "1,000",
        2800 => "2,800",
        4200 => "4,200",
        5000 => "5,000",
        7500 => "7,500",
        13500 => "13,500",
        _ => "1,000",
    };
    let reference = format!("RTR-{pack}");
    let receipt = format!(
        r#"{{"TransactionState":"Purchased","TransactionId":"{reference}","Offers":[{{"OfferNamespace":"fn","OfferId":"offer-vbucks-{pack}","Items":[{{"EntitlementId":"{reference}","ItemId":"vbucks-{pack}","ValidationInfo":""}}]}}]}}"#
    );
    let mut page = String::new();
    page.push_str("<!doctype html><html style='background:#000'><head><meta charset=utf-8><meta http-equiv='X-UA-Compatible' content='IE=edge'><meta name=viewport content='width=device-width,initial-scale=1'><title>Purchase confirmation</title>");
    page.push_str("<style>html,body{margin:0;min-height:100%;background:#000000;color:#fff;font:400 20px Arial,sans-serif;overflow:hidden}main{position:absolute;left:50%;top:50%;width:560px;max-width:88%;padding:24px 0;margin-left:-280px;margin-top:-170px;text-align:center}.brand{font-size:11px;font-weight:600;line-height:1.5;letter-spacing:4px;margin:0 0 40px;color:#fff}.status{font-size:13px;line-height:1.5;color:#aaa;margin:0 0 14px}h1{margin:0;font-size:20px;line-height:1.5;font-weight:400;color:#ddd}strong{display:block;margin-top:10px;font-size:64px;line-height:1.15;font-weight:600;letter-spacing:-1.5px;color:#fff}p{font-size:15px;line-height:1.5;color:#bbb;margin:12px 0 0}.details{max-width:380px;margin:32px auto 0;border-top:1px solid #252525;padding-top:22px}.details p{font-size:11px;line-height:1.5;margin:0;color:#888;letter-spacing:1px}.details span{display:block;margin-top:8px;color:#bbb;word-break:break-all;font:400 12px/1.6 Consolas,monospace;letter-spacing:0}.returning{margin:28px 0 0;font-size:12px;line-height:1.5;color:#777}</style></head><body bgcolor=\"#000000\" style='background:#000000;color:#fff'>");
    page.push_str(&format!("<main role=status aria-live=polite><p class=brand>RETRORA</p><p class=status>Purchase complete</p><h1>You received {pack} V-Bucks</h1><strong>{formatted} V-Bucks</strong><p>No charge. Retrora receipt.</p><div class=details><p>Invoice ID <span>{reference}</span></p></div><p class=returning>Returning to the V-Bucks store&hellip;</p></main><script>"));
    page.push_str("function deliver(){var receipt=");
    page.push_str(&receipt);
    page.push_str(";var payload;try{payload=JSON.stringify(receipt);}catch(e){payload='';}");
    page.push_str("function hit(bridge){if(!bridge||typeof bridge!=='object')return;for(var method in bridge){if(typeof bridge[method]!=='function')continue;var name=String(method).toLowerCase();if(name==='receipt'||name==='purchaseflowreceipt'){try{bridge[method](payload);}catch(e1){}try{bridge[method](receipt);}catch(e2){}}if(name==='requestclose'){try{bridge[method]('{}');}catch(e3){}}}}");
    page.push_str("try{var root=window.ue||{};hit(root.purchaseflow);hit(root.payment);hit(root.paymentweb);for(var key in root)hit(root[key]);}catch(e){}}setTimeout(function(){deliver();setTimeout(deliver,200);setTimeout(deliver,780);},220);</script></body></html>");
    page
}

fn http_message(status: u16, content_type: &str, body: &str) -> Vec<u8> {
    let reason = match status {
        200 => "OK",
        404 => "Not Found",
        502 => "Bad Gateway",
        _ => "OK",
    };
    let head = format!(
        "HTTP/1.1 {status} {reason}\r\nContent-Type: {content_type}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
        body.len()
    );
    let mut out = head.into_bytes();
    out.extend_from_slice(body.as_bytes());
    out
}

fn request_header<'a>(request: &'a str, name: &str) -> &'a str {
    request
        .lines()
        .find_map(|line| {
            let (key, value) = line.split_once(':')?;
            key.eq_ignore_ascii_case(name).then(|| value.trim())
        })
        .unwrap_or("")
}

fn content_length_of(head: &str) -> usize {
    for line in head.lines() {
        let Some((key, value)) = line.split_once(':') else { continue };
        if key.eq_ignore_ascii_case("content-length") {
            return value.trim().parse::<usize>().unwrap_or(0);
        }
    }
    0
}

fn http_request_complete(buf: &[u8]) -> bool {
    let Some(split) = buf.windows(4).position(|window| window == b"\r\n\r\n") else {
        return false;
    };
    let head = String::from_utf8_lossy(&buf[..split]);
    buf.len() >= split + 4 + content_length_of(&head)
}

fn read_http_request(stream: &mut std::net::TcpStream) -> String {
    use std::io::Read;
    let mut buf = Vec::new();
    let mut tmp = [0u8; 2048];
    while buf.len() < 65536 {
        match stream.read(&mut tmp) {
            Ok(0) | Err(_) => break,
            Ok(n) => {
                buf.extend_from_slice(&tmp[..n]);
                if http_request_complete(&buf) {
                    break;
                }
            }
        }
    }
    String::from_utf8_lossy(&buf).into_owned()
}

fn payment_content_type(body: &str) -> &'static str {
    let trimmed = body.trim_start();
    if trimmed.starts_with("<!") || trimmed.starts_with('<') {
        "text/html; charset=utf-8"
    } else {
        "application/json; charset=utf-8"
    }
}

fn vbucks_page_response(request: &str) -> Vec<u8> {
    let start = request.lines().next().unwrap_or("");
    let mut parts = start.split_whitespace();
    let method = parts.next().unwrap_or("");
    let target = parts.next().unwrap_or("/");
    let path = target.split('?').next().unwrap_or(target);
    let token = request_header(request, "authorization").split_whitespace().nth(1).filter(|s| !s.is_empty());
    if method.eq_ignore_ascii_case("GET") && path == "/payment/v1/purchase" {
        if !cfg!(test) {
            if let Some((status, text)) = winhttp_get_json(&services_host(), 8444, target, token) {
                if status == 200 && !text.trim().is_empty() {
                    return http_message(200, payment_content_type(&text), &text);
                }
                return http_message(status as u16, payment_content_type(&text), &text);
            }
            return http_message(502, "text/html; charset=utf-8", "<!doctype html><html style='background:#000'><body style='background:#000;color:#fff;font-family:Arial,sans-serif;text-align:center;padding-top:20%'><h1>Retrora could not reach the store</h1><p>Please try again in a moment.</p></body></html>");
        }
        let page = vbucks_page_html(PENDING_VBUCKS_PACK.load(Ordering::Relaxed));
        return http_message(200, "text/html; charset=utf-8", &page);
    }
    if method.eq_ignore_ascii_case("POST") && (path == "/payment/v1/purchaseToken" || path == "/payment/v1/confirm") {
        let body = request.split("\r\n\r\n").nth(1).unwrap_or("");
        return match winhttp_post_read(&services_host(), 8444, target, token.unwrap_or(""), body) {
            Some((status, text)) => http_message(status as u16, payment_content_type(&text), &text),
            None => http_message(502, "text/plain; charset=utf-8", "Retrora did not answer"),
        };
    }
    http_message(404, "text/plain; charset=utf-8", "not found")
}

fn start_vbucks_page() {
    static STARTED: AtomicU32 = AtomicU32::new(0);
    if STARTED.compare_exchange(0, 1, Ordering::Relaxed, Ordering::Relaxed).is_err() {
        return;
    }
    std::thread::spawn(|| {
        let listener = match std::net::TcpListener::bind((std::net::Ipv4Addr::LOCALHOST, VBUCKS_PAGE_PORT)) {
            Ok(listener) => listener,
            Err(error) => {
                super::log(&format!("purchase page: not listening ({error})"));
                return;
            }
        };
        super::log(&format!("purchase page: http://127.0.0.1:{VBUCKS_PAGE_PORT}/payment/v1/purchase"));
        for stream in listener.incoming() {
            let Ok(mut stream) = stream else { continue };
            let _ = stream.set_read_timeout(Some(std::time::Duration::from_secs(3)));
            let _ = stream.set_write_timeout(Some(std::time::Duration::from_secs(3)));
            let request = read_http_request(&mut stream);
            if request.is_empty() {
                continue;
            }
            let response = vbucks_page_response(&request);
            let _ = std::io::Write::write_all(&mut stream, &response);
        }
    });
}

fn start_vbucks_purchase_watch() {
    static STARTED: AtomicU32 = AtomicU32::new(0);
    if STARTED.compare_exchange(0, 1, Ordering::Relaxed, Ordering::Relaxed).is_err() {
        return;
    }
    std::thread::spawn(|| {
        let log_path = std::env::var_os("LOCALAPPDATA")
            .map(std::path::PathBuf::from)
            .unwrap_or_default()
            .join("FortniteGame")
            .join("Saved")
            .join("Logs")
            .join("FortniteGame.log");
        let mut seen = 0u64;
        loop {
            if let Ok(mut file) = std::fs::File::open(&log_path) {
                use std::io::{Read, Seek, SeekFrom};
                let len = file.metadata().map(|m| m.len()).unwrap_or(0);
                if len < seen {
                    seen = 0;
                }
                if len > seen && file.seek(SeekFrom::Start(seen)).is_ok() {
                    let mut buf = Vec::with_capacity((len - seen).min(1 << 20) as usize);
                    if file.read_to_end(&mut buf).is_ok() {
                        seen = seen.saturating_add(buf.len() as u64);
                        let fresh = String::from_utf8_lossy(&buf);
                        if fresh.lines().any(matchmaking_cancel_log_line) {
                            if let Ok(mut pending) = UE5_PENDING_CUSTOM_PLAYLIST.lock() {
                                *pending = None;
                            }
                            disarm_play_browse();
                        }
                        if let Some(pack) = fresh.lines().rev().find_map(vbucks_pack_from_log_line) {
                            note_vbucks_pack(pack);
                        }
                    }
                }
            }
            unsafe { Sleep(100) };
        }
    });
}

fn matchmaking_cancel_log_line(line: &str) -> bool {
    let lower = line.to_ascii_lowercase();
    lower.contains("cancelmatchmaking")
        || lower.contains("canceling matchmaking")
        || lower.contains("matchmaking canceled")
        || lower.contains("matchmaking cancelled")
        || lower.contains("leaving matchmaking")
        || lower.contains("aborted matchmaking")
}

fn disarm_play_browse() {
    if UE5_MM_FALLBACK_AT_MS.swap(0, Ordering::Relaxed) != 0 {
        if let Ok(mut slot) = UE5_BROWSE_TARGET.lock() {
            *slot = None;
        }
        super::log("modern build: matchmaking canceled -> Helios fallback disarmed");
    }
}

fn vbucks_pack_from_log_line(line: &str) -> Option<i64> {
    let marker = "Initiating purchase of offer=offer-vbucks-";
    let rest = line.split(marker).nth(1)?;
    let digits: String = rest.chars().take_while(|c| c.is_ascii_digit()).collect();
    digits.parse().ok().filter(|pack| *pack > 0)
}

fn note_vbucks_pack(pack: i64) {
    PENDING_VBUCKS_PACK.store(pack, Ordering::Relaxed);
    // Do NOT also hit the legacy launcher `/checkout/begin` endpoint (port 8457) for 28.01:
    // that created a second purchase_id, double-credited packs, and raced `common_core.rvn`.
    let host = services_host();
    let body = format!("{{\"pack\":{pack}}}");
    for _ in 0..30 {
        let Some(token) = current_rac_account_token().or_else(|| UE5_AUTH_TOKEN.lock().ok().and_then(|slot| slot.clone())) else {
            unsafe { Sleep(100) };
            continue;
        };
        match winhttp_post_read(&host, 8444, "/retrora/2801/vbucks/begin", &token, &body) {
            Some((200, _)) => {
                super::log(&format!("purchase: {pack} V-Bucks pack is waiting for the Retrora receipt"));
                return;
            }
            Some((status, _)) => {
                super::log(&format!("purchase: V-Bucks pack start returned {status}"));
                return;
            }
            None => unsafe { Sleep(100) },
        }
    }
    super::log("purchase: V-Bucks pack start did not reach Retrora");
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn certificate_checks_stay_enabled_and_preserve_client_pins() {
        static CALLS: std::sync::Mutex<Vec<(i32, usize)>> = std::sync::Mutex::new(Vec::new());
        extern "C" fn record(handle: usize, option: i32, arg: usize) -> i32 {
            CALLS.lock().unwrap().push((option, arg));
            if handle == 1 && option == CURLOPT_SSL_VERIFYPEER { 60 } else { 0 }
        }
        let original = AtomicUsize::new(record as *const () as usize);
        assert_eq!(setopt(&original, 0, CURLOPT_SSL_VERIFYPEER, 0), 0);
        assert_eq!(setopt(&original, 0, CURLOPT_SSL_VERIFYHOST, 0), 0);
        assert_eq!(setopt(&original, 0, CURLOPT_PINNEDPUBLICKEY, 123), 0);
        assert_eq!(setopt(&original, 0, CURLOPT_SSL_CTX_FUNCTION, 456), 0);
        assert_eq!(
            *CALLS.lock().unwrap(),
            vec![
                (CURLOPT_SSL_VERIFYPEER, 1),
                (CURLOPT_SSL_VERIFYHOST, 2),
                (CURLOPT_SSL_VERIFYPEER, 1),
                (CURLOPT_SSL_VERIFYHOST, 2),
                (CURLOPT_PINNEDPUBLICKEY, 123),
                (CURLOPT_SSL_VERIFYPEER, 1),
                (CURLOPT_SSL_VERIFYHOST, 2),
                (CURLOPT_SSL_CTX_FUNCTION, 456),
            ]
        );
        CALLS.lock().unwrap().clear();
        assert_eq!(setopt(&original, 1, CURLOPT_PINNEDPUBLICKEY, 123), 60);
        assert_eq!(*CALLS.lock().unwrap(), vec![(CURLOPT_SSL_VERIFYPEER, 1)]);
    }

    #[test]
    fn epic_hosts_go_to_their_services_and_others_are_left() {
        assert_eq!(
            redirected("https://account-public-service-prod.ol.epicgames.com/account/api/oauth/token", "127.0.0.1").as_deref(),
            Some("https://127.0.0.1:8443/account/api/oauth/token")
        );
        assert_eq!(redirected("https://fngw-mcp-gc-livefn.ol.epicgames.com/fortnite/api/game/v2/profile/x?rvn=-1", "eu.retrora.org").as_deref(), Some("https://eu.retrora.org:8444/fortnite/api/game/v2/profile/x?rvn=-1"));
        assert_eq!(redirected("https://lightswitch-public-service-prod.ol.epicgames.com", "127.0.0.1").as_deref(), Some("https://127.0.0.1:8446/"));
        assert_eq!(redirected("https://api.epicgames.dev:443/epic/oauth/v2/token", "127.0.0.1").as_deref(), Some("https://127.0.0.1:8444/epic/oauth/v2/token"));
        assert!(redirected("https://example.com/epicgames.com", "127.0.0.1").is_none());
        assert!(redirected("https://notepicgames.com/x", "127.0.0.1").is_none());
        assert!(redirected("wss://xmpp-service-prod.ol.epicgames.com", "127.0.0.1").is_none());
        assert_eq!(redirected("/auth/v1/oauth/token", "127.0.0.1").as_deref(), Some("https://127.0.0.1:8444/auth/v1/oauth/token"), "EOS's host-less paths");
        assert_eq!(
            redirected("https://payment-website-pci.ol.epicgames.com/payment/v1/purchase", "127.0.0.1").as_deref(),
            Some("http://127.0.0.1:8461/payment/v1/purchase")
        );
        assert_eq!(
            redirected("https://payment-website-pci.ol.epicgames.com/payment/v1/purchaseToken", "eu.retrora.org").as_deref(),
            Some("http://127.0.0.1:8461/payment/v1/purchaseToken")
        );
    }

    #[test]
    fn vbucks_page_paints_the_winterfest_packs() {
        let page = vbucks_page_html(5000);
        assert!(page.contains("background:#000000"));
        assert!(page.contains("RETRORA"));
        assert!(page.contains("Purchase complete"));
        assert!(page.contains("5,000 V-Bucks"));
        assert!(page.contains("RTR-5000"));
        assert!(page.contains("offer-vbucks-5000"));
        assert!(page.contains("No charge. Retrora receipt."));
        assert!(!page.contains("#1ec8e6"));
        assert!(!page.contains("background:#fff"));
        assert_eq!(payment_content_type("<!doctype html><html></html>"), "text/html; charset=utf-8");
        assert_eq!(payment_content_type(r#"{"token":"abc"}"#), "application/json; charset=utf-8");
        let response = String::from_utf8(vbucks_page_response("GET /payment/v1/purchase?purchaseToken=rtr HTTP/1.1\r\nHost: 127.0.0.1\r\n\r\n")).unwrap();
        assert!(response.starts_with("HTTP/1.1 200"));
        assert!(response.contains("text/html"));
        assert!(response.contains("No charge. Retrora receipt."));
    }

    #[test]
    fn payment_website_resolves_to_the_og_receipt_port() {
        let previous = UE5_XMPP_OVER_WS.swap(0, Ordering::Relaxed);
        let while_http_still_redirects = redirect_host("payment-website-pci.ol.epicgames.com");
        UE5_XMPP_OVER_WS.store(1, Ordering::Relaxed);
        let receipt = redirect_host("payment-website-pci.ol.epicgames.com");
        let with_port = redirect_host("payment-website-pci.ol.epicgames.com:443");
        let dotted = redirect_host("Payment-Website-PCI.ol.epicgames.com.");
        let account = redirect_host("account-public-service-prod.ol.epicgames.com");
        let xmpp = redirect_host("xmpp-service-prod.ol.epicgames.com");
        let other = redirect_host("example.com");
        UE5_XMPP_OVER_WS.store(previous, Ordering::Relaxed);
        let expected = {
            let a = synthetic_addr(8444);
            format!("{}.{}.{}.{}", a[0], a[1], a[2], a[3])
        };
        let xmpp_expected = {
            let a = synthetic_addr(8453);
            format!("{}.{}.{}.{}", a[0], a[1], a[2], a[3])
        };
        assert_eq!(service_port("payment-website-pci.ol.epicgames.com"), 8444);
        assert_eq!(while_http_still_redirects.as_deref(), Some(expected.as_str()));
        assert_eq!(receipt.as_deref(), Some(expected.as_str()));
        assert_eq!(with_port.as_deref(), Some(expected.as_str()));
        assert_eq!(dotted.as_deref(), Some(expected.as_str()));
        assert!(account.is_none());
        assert_eq!(xmpp.as_deref(), Some(xmpp_expected.as_str()));
        assert!(other.is_none());
        assert_eq!(rewritten_connect_port(443, 8444, true), 8444);
    }

    #[test]
    fn prematch_request_exit_is_held_until_the_main_island() {
        assert!(helios_request_exit_should_hold(1, 1, Some(0x2eaa57b), true, HELIOS_STAGE_STARTER, false));
        assert!(helios_request_exit_should_hold(1, 1, Some(0x2eaa57b), true, HELIOS_STAGE_BUS, false));
        assert!(helios_request_exit_should_hold(1, 1, Some(0x2eaa57b), true, HELIOS_STAGE_DROP, false));
        assert!(!helios_request_exit_should_hold(1, 1, Some(0x2eaa57b), true, HELIOS_STAGE_MATCH, false));
        assert!(!helios_request_exit_should_hold(1, 1, Some(0x2eaa57b), false, 0, false));
        assert!(helios_request_exit_should_hold(0, 1, None, false, HELIOS_STAGE_MATCH, true));
        assert!(helios_request_exit_should_hold(1, 0, Some(0x108b26e), true, HELIOS_STAGE_MATCH, false));
    }

    #[test]
    fn the_season_is_read_from_the_release_string() {
        assert_eq!(release_major_of(b"28.01-CL"), Some(28));
        assert_eq!(release_major_of(b"Cert-CL-"), None, "1.8.1's string carries no season");
    }

    #[test]
    fn ue5_xmpp_websocket_port_5222_maps_to_8453_while_ue4_keeps_5222() {
        assert_eq!(rewritten_connect_port(443, 8444, false), 8444);
        assert_eq!(rewritten_connect_port(5222, 8453, false), 5222);
        assert_eq!(rewritten_connect_port(5222, 8453, true), 8453);
        assert_eq!(rewritten_connect_port(5222, 8444, true), 5222);
    }

    #[test]
    fn helios_play_browse_runs_unless_disabled() {
        for host in ["127.0.0.1", "eu.retrora.org", "192.168.1.15"] {
            assert!(helios_local_match_allowed(host, true, false));
            assert!(helios_local_match_allowed(host, false, false));
            assert!(!helios_local_match_allowed(host, true, true));
        }
        assert!(!"/Game/Athena/Helios/Maps/Helios_Terrain".contains("Frontend"));
        assert!("127.0.0.1:7777".contains(':'));
        assert!(!helios_travel_should_stay_on_map("/Game/Athena/Helios/Maps/Helios_Terrain") || !helios_local_match_enabled());
        assert!(!helios_travel_should_stay_on_map("/Game/Maps/Frontend"));
        assert!(helios_travel_should_stay("/Game/Athena/Helios/Maps/Helios_Terrain", "127.0.0.1", 7777) || !helios_local_match_enabled());
        assert!(helios_travel_should_stay("127.0.0.1:7777", "", 0) || !helios_local_match_enabled());
        assert!(!helios_travel_should_stay("/Game/Maps/Frontend", "127.0.0.1", 7777));
    }

    #[test]
    fn helios_online_overlay_reads_other_players() {
        let others = parse_helios_others(r#"{"you":1,"others":[{"id":2,"name":"Bravo","x":10.5,"y":-3.0,"z":20.0,"yaw":45.0}]}"#);
        assert_eq!(others.len(), 1);
        assert_eq!(others[0].id, 2);
        assert!((others[0].pos[0] - 10.5).abs() < 0.001);
        assert!((others[0].yaw - 45.0).abs() < 0.001);
    }

    #[test]
    fn matchmaking_ticket_url_arms_helios_browse_with_playlist() {
        assert_eq!(
            helios_browse_target_from_ticket_url("https://fngw-mcp-gc-livefn.ol.epicgames.com/fortnite/api/game/v2/matchmakingservice/ticket/player/0001?bucketId=30313795%3A1%3AEU%3APlaylist_NobuildBR_Solo"),
            Some("/Game/Athena/Helios/Maps/Helios_Terrain?game=/Script/FortniteGame.FortGameModeAthena?Playlist=Playlist_NobuildBR_Solo".to_string())
        );
        assert_eq!(
            helios_browse_target_from_ticket_url("https://fngw-mcp-gc-livefn.ol.epicgames.com/fortnite/api/game/v2/matchmakingservice/ticket/player/0001?bucketId=30313795:1:EU:playlist_defaultduo"),
            Some("/Game/Athena/Helios/Maps/Helios_Terrain?game=/Script/FortniteGame.FortGameModeAthena?Playlist=playlist_defaultduo".to_string())
        );
        assert_eq!(
            helios_browse_target_from_ticket_url("https://fngw-mcp-gc-livefn.ol.epicgames.com/fortnite/api/game/v2/matchmakingservice/ticket/player/0001"),
            Some("/Game/Athena/Helios/Maps/Helios_Terrain?game=/Script/FortniteGame.FortGameModeAthena?Playlist=Playlist_DefaultSolo".to_string())
        );
        assert_eq!(
            helios_browse_target_from_ticket_url("https://fngw-mcp-gc-livefn.ol.epicgames.com/fortnite/api/storefront/v2/catalog"),
            None
        );
    }

    #[test]
    fn online_bots_stay_mixed_with_mostly_easy_mid_few_hard_and_rare_fnc_pro() {
        // Even if local bots.json disables bots or picks fnc_pro, online mode (eu.retrora.org) ALWAYS uses Mixed with 99 bots.
        let plan = resolve_helios_bot_plan(
            "eu.retrora.org",
            Some(r#"{"enabled":false,"count":20,"difficulty":"fnc_pro"}"#),
            None,
            true,
        );
        assert!(plan.online);
        assert_eq!(plan.mode, BotDifficultyMode::Mixed);
        assert_eq!(plan.count, 99);

        let tiers = build_helios_bot_tiers(plan.count, plan.mode, 42);
        assert_eq!(tiers.len(), 99);
        let easy = tiers.iter().filter(|&&t| t == BotTier::Easy).count();
        let mid = tiers.iter().filter(|&&t| matches!(t, BotTier::Mid | BotTier::Phantom)).count();
        let hard = tiers.iter().filter(|&&t| t == BotTier::Hard).count();
        assert_eq!(hard, 9, "99-bot mixed match reserves 9 Hard bots");
        assert!(easy + mid >= 80, "mostly Easy and Mid bots (got easy={easy}, mid={mid})");
        let mut games_with_fnc = 0usize;
        let mut games_with_normal_pro = 0usize;
        let mut plain_lobbies = 0usize;
        for seed in 1u64..=1000 {
            let roster = build_helios_bot_tiers(plan.count, plan.mode, seed);
            let n_fnc = roster.iter().filter(|&&t| t == BotTier::FncPro).count();
            let n_np = roster.iter().filter(|&&t| t == BotTier::NormalPro).count();
            let common = roster.iter().filter(|&&t| matches!(t, BotTier::Easy | BotTier::Mid | BotTier::Hard | BotTier::Phantom)).count();
            assert!(n_fnc <= 1, "at most 1 FNC Pro per mixed game");
            assert!(n_np <= HELIOS_NORMAL_PRO_LOBBY_COUNT, "Normal Pro stays a handful");
            assert!(common >= 90, "most bots stay easy/normal/hard, got {common}");
            if n_fnc > 0 {
                games_with_fnc += 1;
            }
            if n_np > 0 {
                games_with_normal_pro += 1;
            }
            if n_fnc == 0 && n_np == 0 {
                plain_lobbies += 1;
            }
        }
        assert!((120..=180).contains(&games_with_fnc), "expected ~150/1000 mixed games with FNC Pro (15%), got {games_with_fnc}");
        assert!((300..=350).contains(&games_with_normal_pro), "expected ~330/1000 mixed games with Normal Pro (33%), got {games_with_normal_pro}");
        assert!(plain_lobbies >= 500, "most mixed lobbies stay easy/normal/hard, got {plain_lobbies}");
    }

    #[test]
    fn private_and_offline_can_choose_bot_difficulty_including_mixed() {
        let hard = resolve_helios_bot_plan(
            "192.168.1.15",
            Some(r#"{"enabled":true,"count":40,"difficulty":"hard"}"#),
            None,
            false,
        );
        assert!(!hard.online);
        assert_eq!(hard.mode, BotDifficultyMode::Hard);
        assert_eq!(hard.count, 40);
        let mixed = resolve_helios_bot_plan(
            "127.0.0.1",
            Some(r#"{"enabled":true,"count":40,"difficulty":"mixed"}"#),
            None,
            false,
        );
        assert_eq!(mixed.mode, BotDifficultyMode::Mixed);
        let lan_not_public = resolve_helios_bot_plan(
            "eu.retrora.org",
            Some(r#"{"enabled":true,"count":12,"difficulty":"easy"}"#),
            None,
            false,
        );
        assert!(!lan_not_public.online);
        assert_eq!(lan_not_public.mode, BotDifficultyMode::Easy);
        assert_eq!(lan_not_public.count, 12);
    }

    #[test]
    fn public_vps_roster_json_is_mixed_and_hosted_on_the_vps() {
        let body = r#"{"hosting":"vps","difficulty":"mixed","bots":[{"id":1,"tier":"hard"},{"id":2,"tier":"easy"},{"id":3,"tier":"normal_pro"}]}"#;
        let (tiers, _) = parse_vps_bot_tiers(body).expect("vps mixed roster");
        assert_eq!(tiers, vec![BotTier::Hard, BotTier::Easy, BotTier::NormalPro]);
        assert!(parse_vps_bot_tiers(r#"{"hosting":"local","difficulty":"hard","bots":[{"tier":"hard"}]}"#).is_none());
    }

    #[test]
    fn only_explicit_embedded_offline_loopback_defaults_to_five_seconds() {
        assert_eq!(helios_warmup_policy_ms("127.0.0.1", true, None, None), 5_000);
        assert_eq!(helios_warmup_policy_ms("LOCALHOST", true, None, None), 5_000);
        assert_eq!(helios_warmup_policy_ms("127.0.0.1", false, None, None), 60_000);
        assert_eq!(helios_warmup_policy_ms("eu.retrora.org", false, None, None), 60_000);
        assert_eq!(helios_warmup_policy_ms("eu.retrora.org", true, None, None), 60_000);
    }

    #[test]
    fn existing_warmup_overrides_keep_priority_and_limits() {
        assert_eq!(helios_warmup_policy_ms("localhost", true, Some(" 8 "), None), 8_000);
        assert_eq!(helios_warmup_policy_ms("localhost", true, Some("invalid"), None), 5_000);
        assert_eq!(helios_warmup_policy_ms("eu.retrora.org", false, Some("100"), None), 60_000);
        assert_eq!(helios_warmup_policy_ms("localhost", true, Some("8"), Some("set")), 0);
        assert_eq!(helios_warmup_policy_ms("localhost", true, None, Some(" ")), 5_000);
    }

    #[test]
    fn starter_island_bots_roam_near_home_and_only_some_dance() {
        assert_ne!(helios_warmup_heading(0, 1, [0.0, 0.0]), helios_warmup_heading(HELIOS_WARMUP_LEG_MS, 1, [0.0, 0.0]));
        let homeward = helios_warmup_heading(0, 1, [HELIOS_WARMUP_ROAM_RADIUS + 1.0, 0.0]);
        assert!(homeward.cos() < -0.99);
        assert_eq!((0..8).filter(|slot| helios_warmup_bot_dances(*slot)).count(), 2);
        assert_ne!(HELIOS_WARMUP_FIRST_TEAM, 3);
    }

    #[test]
    fn warmup_starts_are_on_the_starter_island_off_the_west_coast() {
        assert!(WARMUP_STARTS.iter().all(|[x, y, z]| (120_000.0..150_000.0).contains(x) && (-253_000.0..-214_000.0).contains(y) && *z > 0.0));
        assert!(WARMUP_STARTS.iter().all(|[x, y, _]| helios_ground(*x, *y).is_none()));
        let start = WARMUP_STARTS[40];
        let nearby = helios_nearest_starts(start, 8);
        assert_eq!(nearby.len(), 8);
        assert!(nearby.iter().all(|other| *other != start));
    }

    #[test]
    fn bus_crosses_the_island_above_the_ground() {
        for step in 0..=200 {
            let [x, y, z] = helios_bus_position(step as f64 / 200.0);
            assert!(helios_ground(x, y).is_none_or(|ground| ground < z + HELIOS_BUS_EXIT_OFFSET));
        }
    }

    #[test]
    fn bus_routes_vary_and_always_drop_on_land() {
        let routes: Vec<BusRoute> = (1..=300u64).map(|seed| choose_bus_route(seed.wrapping_mul(0x9e37_79b9_7f4a_7c15))).collect();
        assert!(routes.iter().all(|route| bus_route_is_safe(*route)));
        let fallback = routes.iter().filter(|route| **route == (HELIOS_BUS_FROM, HELIOS_BUS_TO)).count();
        let mut sectors = [0usize; 8];
        for (from, to) in &routes {
            let angle = (to.1 - from.1).atan2(to.0 - from.0).rem_euclid(std::f64::consts::TAU);
            sectors[(angle / std::f64::consts::FRAC_PI_4) as usize % 8] += 1;
        }
        println!("route sectors {sectors:?} fallback {fallback}");
        assert!(fallback < 15);
        assert!(sectors.iter().all(|count| *count > 0), "{sectors:?}");
    }

    #[test]
    fn last_bus_drop_is_the_final_inland_point_of_each_route() {
        for seed in 1..=100u64 {
            let route = choose_bus_route(seed.wrapping_mul(0x9e37_79b9_7f4a_7c15));
            let last = bus_route_last_drop(route).unwrap();
            assert!(last > HELIOS_BUS_FIRST_DROP && bus_point_is_inland(route, last));
            let later = ((last * 400.0).round() as usize + 1)..=400;
            assert!(later.into_iter().all(|step| !bus_point_is_inland(route, step as f64 / 400.0)));
        }
        assert_eq!(bus_route_last_drop(((900_000.0, 900_000.0), (990_000.0, 900_000.0))), None);
    }

    #[test]
    fn shared_bus_route_is_optional_and_validated() {
        let section = |speed: &str, drop_until: &str, leaves_in: &str| {
            format!(
                r#""bus":{{"busStartX":-155000,"busStartY":0,"busYaw":0,"busSpeed":{speed},"busDuration":50.9,"busDropUntil":{drop_until},"busLeavesIn":{leaves_in}}}"#
            )
        };
        let bus = parse_helios_vps_bus(&section("5500", "45.0", "20")).unwrap();
        assert_eq!(bus.route.0, (-155_000.0, 0.0));
        assert!((bus.route.1 .0 - 124_950.0).abs() < 1.0 && bus.route.1 .1.abs() < 1.0);
        assert!((bus.last_drop - 45.0 / 50.9).abs() < 1e-9);
        for (speed, drop_until, leaves_in) in [
            ("4000", "45.0", "20"),
            ("1e999", "45.0", "20"),
            ("NaN", "45.0", "20"),
            ("5500", "60.0", "20"),
            ("5500", "1.0", "20"),
            ("5500", "45.0", "-5"),
            ("5500", "45.0", "900"),
        ] {
            assert_eq!(parse_helios_vps_bus(&section(speed, drop_until, leaves_in)), None);
        }
        assert_eq!(parse_helios_vps_bus(&section("5500", "45.0", "20").replace("50.9", "0")), None);
        assert_eq!(parse_helios_vps_bus(r#""near":[],"stormX":1"#), None);
        let feed = parse_helios_vps_feed(r#"{"botHost":"vps","vpsBots":{"match":"m","alive":9,"near":[]}}"#).unwrap();
        assert_eq!(feed.bus, None);
        let at_sea = HeliosVpsBus { route: ((900_000.0, 0.0), (990_000.0, 0.0)), ..bus };
        assert_eq!(accepted_vps_route(&at_sea), None);
    }

    #[test]
    fn chests_give_a_weapon_with_its_ammo_and_a_consumable() {
        for seed in 1..=500 {
            let drops = roll_container_loot("Tiered_Chest_Athena_C", &mut LootRoll(seed), true);
            let kinds: Vec<LootKind> = drops.iter().map(|drop| loot_kind(drop.path.rsplit('/').next().unwrap())).collect();
            assert_eq!(kinds[..4], [LootKind::Weapon, LootKind::Ammo, LootKind::Consumable, LootKind::Resource]);
            let family = WEAPON_FAMILIES.iter().find(|family| family.models.iter().any(|model| drops[0].path.contains(model))).unwrap();
            assert!(family.ammo.iter().any(|ammo| ammo.0 == drops[1].path && ammo.1 == drops[1].count));
            assert!(drops.iter().all(|drop| drop.count > 0));
            let zero_build = roll_container_loot("Tiered_Chest_Athena_C", &mut LootRoll(seed), false);
            assert!(!zero_build.iter().any(|drop| MATERIAL_LOOT.iter().any(|material| material.0 == drop.path)));
        }
    }

    #[test]
    fn ammo_boxes_and_floor_loot_roll_from_their_own_tables() {
        let mut empty = 0;
        for seed in 1..=1_000 {
            let ammo = roll_container_loot("Tiered_Ammo_Athena_C", &mut LootRoll(seed), true);
            assert_eq!(ammo.len(), 2);
            assert!(ammo.iter().all(|drop| drop.path.contains("AmmoData")));
            let floor = roll_floor_loot(&mut LootRoll(seed), true);
            assert!(floor.len() <= 2);
            empty += usize::from(floor.is_empty());
        }
        assert!((180..=320).contains(&empty), "{empty}");
        assert!(roll_container_loot("Tiered_Athena_FloorLoot_01_C", &mut LootRoll(1), true).is_empty());
        assert!(roll_container_loot("Prop_Fridge_C", &mut LootRoll(1), true).is_empty());
    }

    #[test]
    fn every_loot_roll_uses_a_preloaded_item() {
        let known = loot_asset_paths();
        for seed in 1..=500 {
            let mut roll = LootRoll(seed);
            let mut drops = roll_chest_loot(&mut roll, true);
            drops.extend(roll_ammo_box_loot(&mut roll));
            drops.extend(roll_floor_loot(&mut roll, true));
            drops.extend(BOSS_LOOT.iter().flat_map(|loot| roll_boss_loot(&mut roll, loot)));
            assert!(drops.iter().all(|drop| known.contains(&drop.path)));
        }
    }

    #[test]
    fn pickups_stack_and_a_full_bar_leaves_the_item() {
        assert_eq!(plan_pickup(LootKind::Ammo, 20, 999, &[30], false), PickupPlan { added: vec![20], placed: 0, left: 0 });
        assert_eq!(plan_pickup(LootKind::Ammo, 20, 999, &[], false), PickupPlan { added: vec![], placed: 20, left: 0 });
        assert_eq!(plan_pickup(LootKind::Resource, 30, 500, &[490], false), PickupPlan { added: vec![10], placed: 0, left: 20 });
        assert_eq!(plan_pickup(LootKind::Weapon, 1, 1, &[1], false), PickupPlan { added: vec![], placed: 0, left: 1 });
        assert_eq!(plan_pickup(LootKind::Weapon, 1, 1, &[1], true), PickupPlan { added: vec![], placed: 1, left: 0 });
        assert_eq!(plan_pickup(LootKind::Consumable, 3, 6, &[5], false), PickupPlan { added: vec![1], placed: 0, left: 2 });
        assert_eq!(plan_pickup(LootKind::Consumable, 3, 6, &[5], true), PickupPlan { added: vec![1], placed: 2, left: 0 });
        assert_eq!(first_free_slot(&[None, Some(1), None, Some(3), None, None], &[1, 3]), Some(2));
        assert_eq!(first_free_slot(&[None, Some(1), Some(2), Some(3), Some(4), Some(5)], &[1, 2, 3, 4, 5]), None);
        assert_eq!(first_free_slot(&[None, Some(1), Some(2), Some(3), Some(4), Some(5)], &[1, 2, 4, 5]), Some(3));
    }

    #[test]
    fn mirrored_bot_damage_counts_shield_and_health() {
        assert_eq!(vps_damage_dealt(100.0, 100.0, 200.0, 165.0), Some(35.0));
        assert_eq!(vps_damage_dealt(100.0, 80.0, 30.0, 0.0), Some(50.0));
        assert_eq!(vps_damage_dealt(100.0, 90.0, 0.0, 50.0), Some(10.0));
        assert_eq!(vps_damage_dealt(100.0, 99.8, 50.0, 49.9), None);
        assert_eq!(vps_damage_dealt(100.0, f32::NAN, 50.0, 0.0), None);
        assert_eq!(vps_damage_dealt(100.0, 0.0, 50.0, f32::INFINITY), None);
    }

    #[test]
    fn boss_drops_have_one_medallion_and_the_boss_mythic() {
        for (name, _, _) in SOCIETY_BOSSES_CH5S1 {
            let loot = boss_loot(name).unwrap();
            let drops = roll_boss_loot(&mut LootRoll(7), loot);
            assert_eq!(drops.iter().filter(|drop| drop.path.contains("PAID_TDM_")).count(), 1);
            assert!(drops[0].path.contains(loot.code) && drops[1].path.ends_with("_UR_Boss"));
        }
    }

    #[test]
    fn boss_kills_drop_once_and_fall_back_to_the_counter() {
        let mut ledger = BossLootLedger::new();
        ledger.fell("Oscar", [1.0, 2.0, 3.0], 1_000);
        assert_eq!(ledger.settle(1_100).0.len(), 0);
        ledger.credit(1, 1_200);
        let (drops, unmatched) = ledger.settle(1_200);
        assert_eq!((drops.len(), drops[0].name, drops[0].at, unmatched), (1, "Oscar", [1.0, 2.0, 3.0], 0));
        assert_eq!(ledger.settle(9_000).1, 0);
        ledger.credit(1, 10_000);
        assert_eq!(ledger.settle(12_000).1, 0);
        assert_eq!(ledger.settle(13_001).1, 1);
        assert_eq!(ledger.settle(20_000).1, 0);
        ledger.fell("Nisha", [0.0; 3], 30_000);
        ledger.credit(1, 40_000);
        assert!(ledger.settle(40_000).0.is_empty());
    }

    #[test]
    fn floor_spawners_are_used_once_and_only_nearby() {
        assert!(floor_loot_class("Tiered_Athena_FloorLoot_01_C"));
        assert!(!floor_loot_class("Tiered_Athena_FloorLoot_Warmup_C"));
        assert!(!floor_loot_class("Tiered_Chest_Athena_C"));
        let spot = |x: f64| FloorSpot { actor: 1, at: [x, 0.0, 0.0] };
        let spots = [spot(3_000.0), spot(500.0), spot(6_500.0)];
        let mut done = std::collections::HashSet::new();
        let near: Vec<f64> = nearest_floor_spots(&spots, &done, [0.0; 3]).iter().map(|spot| spot.at[0]).collect();
        assert_eq!(near, [500.0, 3_000.0]);
        done.insert(floor_spot_key([500.4, 0.0, 0.0]));
        assert_eq!(nearest_floor_spots(&spots, &done, [0.0; 3]).len(), 1);
    }

    #[test]
    fn mirrored_bots_glide_and_only_snap_when_far_away() {
        let mut at = [0.0, 0.0, 0.0];
        for _ in 0..60 {
            at = glide_step(at, [400.0, 0.0, 0.0]);
        }
        assert!((at[0] - 400.0).abs() < 1.0);
        assert_eq!(glide_step([0.0; 3], [9_000.0, 0.0, 0.0]), [9_000.0, 0.0, 0.0]);
        assert!(glide_yaw(170.0, -170.0) > 170.0);
        let half = std::f64::consts::FRAC_1_SQRT_2;
        assert!((quaternion_yaw([0.0, 0.0, half, half]) - 90.0).abs() < 1e-6);
        assert!((quaternion_yaw([0.0, 0.0, -half, half]) + 90.0).abs() < 1e-6);
        assert_eq!(helios_bot_speed(350.0), 350.0);
        assert_eq!(helios_bot_speed(0.0), HELIOS_BOT_RUN_SPEED);
    }

    #[test]
    fn creative_spawns_above_the_terrain() {
        let [x, y, z0] = helios_creative_spawn(0);
        assert_eq!((x, y), (0.0, 0.0), "real Creative spawns on Creative_NoApollo_Terrain origin");
        assert!(z0 > 1_000.0 && z0 <= 2_500.0, "initial Creative spawn must be safely above hub floor");
        assert!((1..12).all(|attempt| {
            let z = helios_creative_spawn(attempt)[2];
            z > 0.0 && z < z0
        }), "Creative respawns must stay safely above floor without climbing forever");
    }

    #[test]
    fn creative_gives_up_after_its_last_spawn_attempt() {
        assert!(!helios_creative_out_of_attempts(0));
        assert!(!helios_creative_out_of_attempts(HELIOS_CREATIVE_SPAWN_ATTEMPTS - 1));
        assert!(helios_creative_out_of_attempts(HELIOS_CREATIVE_SPAWN_ATTEMPTS));
    }

    #[test]
    fn parental_controls_patches_fit_their_verified_sites() {
        for patch in PARENTAL_CODE_PATCHES {
            assert!(patch.replacement.len() <= patch.original.len(), "{}", patch.name);
            assert_ne!(patch.replacement, &patch.original[..patch.replacement.len()], "{}", patch.name);
        }
    }

    #[test]
    fn parental_controls_manager_slots_point_at_the_enabled_checks() {
        assert_eq!(SUPERVISED_MANAGER_VTABLE_RVA + SUPERVISED_CONTROLS_ACTIVE_SLOT, 0xd034020);
        assert_eq!(SUPERVISED_MANAGER_VTABLE_RVA + SUPERVISED_CONTROLS_ENABLED_SLOT, 0xd034028);
        assert_eq!(SUPERVISED_MANAGER_VTABLE_RVA + SUPERVISED_UNDER_18_SLOT, 0xd0340a0);
        assert_eq!(RETURN_FALSE_CODE, &[0x32, 0xc0, 0xc3]);
    }

    #[test]
    fn voice_and_vrr_parental_patches_match_verified_rvas() {
        let cases: &[(usize, &[u8])] = &[
            (0x21d042c, &[0x32, 0xc0, 0xc3]),
            (0x20462f1, &[0x41, 0xc6, 0x85, 0xec, 0x05, 0x00, 0x00, 0x00]),
            (0x204639d, &[0x41, 0xc6, 0x85, 0x60, 0x06, 0x00, 0x00, 0x00]),
            (0x937cb6c, &[0xc3]),
            (0xc6f4e50, &[0xc3]),
            (0x261586c, &[0xe9, 0x42, 0xea, 0x77, 0x02, 0x90]),
            (0x4d942c1, &[0xeb, 0x2f]),
        ];
        for (rva, prefix) in cases {
            let patch = PARENTAL_CODE_PATCHES.iter().find(|patch| patch.rva == *rva).unwrap();
            assert_eq!(&patch.replacement[..prefix.len()], *prefix, "{}", patch.name);
        }
    }

    #[test]
    fn chat_permissions_return_everybody() {
        for rva in [0x8dd526c, 0x958b6e8] {
            let patch = PARENTAL_CODE_PATCHES.iter().find(|patch| patch.rva == rva).unwrap();
            assert_eq!(patch.replacement[..3], [0xb0, VOICE_PERMISSION_EVERYBODY, 0xc3]);
        }
    }

    #[test]
    fn parental_screen_request_jumps_to_the_same_exit_as_its_branch() {
        let patch = PARENTAL_CODE_PATCHES.iter().find(|patch| patch.rva == 0xa38e600).unwrap();
        let branch = i32::from_le_bytes(patch.original[2..6].try_into().unwrap());
        let jump = i32::from_le_bytes(patch.replacement[1..5].try_into().unwrap());
        assert_eq!(branch + 6, jump + 5);
    }

    #[test]
    fn parental_patches_leave_shared_and_streaming_code_alone() {
        for rva in [0x3c408b0, 0x8ab51f0, SUPERVISED_CONTROLS_ACTIVE_RVA] {
            assert!(PARENTAL_CODE_PATCHES.iter().all(|patch| patch.rva != rva));
        }
    }

    #[test]
    fn creative_tag_guard_points_at_the_authority_branch() {
        assert_eq!(CREATIVE_REGISTER_TAGS_CODE[CREATIVE_REGISTER_TAGS_BRANCH..], [0x75, 0x20]);
    }

    #[test]
    fn creative_stage_allows_closing_the_game() {
        assert!(helios_request_exit_should_hold(0, 1, Some(0x11ed825), true, HELIOS_STAGE_STARTER, false));
        assert!(!helios_request_exit_should_hold(0, 1, Some(0x11ed825), true, HELIOS_STAGE_MATCH, false));
        assert!(!helios_prematch_stage(HELIOS_STAGE_MATCH));
    }

    #[test]
    fn zipline_scan_covers_every_object_once_and_stays_inside_a_chunk() {
        let (count, mut cursor, mut covered) = (70_000, 0, 0);
        loop {
            let (range, finished) = next_scan_range(cursor, count, 3_000);
            assert_eq!(range.start, covered);
            assert_eq!(range.start >> 16, (range.end - 1) >> 16);
            covered = range.end;
            cursor = range.end;
            if finished {
                break;
            }
        }
        assert_eq!(covered, count);
        assert_eq!(next_scan_range(80_000, count, 3_000).0, 0..3_000);
    }

    #[test]
    fn zipline_distance_follows_the_line_and_its_transform() {
        assert_eq!(distance_to_segment([50.0, 30.0, 0.0], [0.0, 0.0, 0.0], [100.0, 0.0, 0.0]), 30.0);
        assert_eq!(distance_to_segment([130.0, 40.0, 0.0], [0.0, 0.0, 0.0], [100.0, 0.0, 0.0]), 50.0);
        assert_eq!(distance_to_segment([3.0, 4.0, 0.0], [0.0; 3], [0.0; 3]), 5.0);
        let half = std::f64::consts::FRAC_1_SQRT_2;
        let turned = transform_point([0.0, 0.0, half, half], [10.0, 0.0, 5.0], [2.0, 1.0, 1.0], [1.0, 0.0, 0.0]);
        assert!((turned[0] - 10.0).abs() < 1e-9 && (turned[1] - 2.0).abs() < 1e-9 && (turned[2] - 5.0).abs() < 1e-9);
    }

    #[test]
    fn forced_bus_drop_and_boss_homes_are_on_dry_land() {
        for progress in [HELIOS_BUS_FIRST_DROP, HELIOS_BUS_LAST_DROP] {
            let drop = helios_bus_position(progress);
            for (x, y) in [(0.0, 0.0), (6_000.0, 0.0), (-6_000.0, 0.0), (0.0, 6_000.0), (0.0, -6_000.0)] {
                assert!(helios_ground(drop[0] + x, drop[1] + y).is_some());
            }
        }
        assert!(HELIOS_BOSS_HOMES.iter().all(|home| helios_ground(home[0], home[1]).is_some()));
        assert_eq!(helios_ground(1.0e9, 0.0), None);
    }

    #[test]
    fn bots_ignore_ground_far_from_the_player_but_bosses_do_not() {
        let [x, y] = HELIOS_BOSS_HOMES[0];
        let ground = helios_ground(x, y).unwrap();
        let far = ground + 50_000.0;
        assert_eq!(helios_bot_spawn_height(x, y, ground + 500.0, false), ground + HELIOS_BOT_SPAWN_CLEARANCE);
        assert_eq!(helios_bot_spawn_height(x, y, far, false), far + HELIOS_BOT_SPAWN_CLEARANCE);
        assert_eq!(helios_bot_spawn_height(x, y, far, true), ground + HELIOS_BOT_SPAWN_CLEARANCE);
    }

    #[test]
    fn storm_circle_legs_match_the_damage_radius() {
        assert_eq!(helios_storm_leg(0), (110_000.0, 65_000.0, HELIOS_STORM_PHASE_MS, 2 * HELIOS_STORM_PHASE_MS));
        for phase in 1..HELIOS_STORM_PHASES.len() as u64 {
            let (from, to, starts, ends) = helios_storm_leg(phase * HELIOS_STORM_PHASE_MS);
            assert_eq!(helios_storm_state(starts).1, from);
            assert!((helios_storm_state(ends - 1).1 - to).abs() < 1.0);
        }
    }

    #[test]
    fn storm_shrink_always_finishes_after_the_server_clock() {
        assert_eq!(storm_shrink_window(100.0, 220.0, 340.0), (220.0, 340.0));
        assert_eq!(storm_shrink_window(100.0, 40.0, 160.0), (40.0, 160.0));
        assert_eq!(storm_shrink_window(900.0, 600.0, 720.0), (600.0, 901.0));
        assert_eq!(storm_shrink_window(900.0, 780.0, 900.0), (780.0, 901.0));
        assert_eq!(storm_shrink_window(10.0, 50.0, 5.0), (11.0, 11.0));
    }

    #[test]
    fn storm_times_ignore_clock_jitter_but_follow_a_new_leg() {
        assert_eq!(steady_storm_time(246.8, 247.0), 246.8);
        assert_eq!(steady_storm_time(246.8, 245.9), 246.8);
        assert_eq!(steady_storm_time(246.8, 366.8), 366.8);
        assert_eq!(steady_storm_time(f32::NAN, 366.8), 366.8);
    }

    #[test]
    fn hud_clock_is_corrected_on_entry_and_when_it_drifts() {
        assert_eq!(hud_clock_correction(57.0, 57.4, false), None);
        assert_eq!(hud_clock_correction(57.0, 57.4, true), Some(57.4));
        assert_eq!(hud_clock_correction(0.0, 60.0, false), Some(60.0));
        assert_eq!(hud_clock_correction(8.0, 49.0, false), Some(49.0));
        assert_eq!(hud_clock_correction(f32::NAN, 12.0, false), Some(12.0));
        assert_eq!(hud_clock_correction(38.0, 0.0, true), None);
    }

    #[test]
    fn starter_island_warmup_boards_the_battle_bus() {
        assert_eq!(helios_stage_after_warmup(22_000), HELIOS_STAGE_BUS);
        assert_eq!(helios_stage_after_warmup(5_000), HELIOS_STAGE_BUS);
        assert_eq!(helios_stage_after_warmup(0), HELIOS_STAGE_MATCH);
        assert!(helios_prematch_stage(HELIOS_STAGE_STARTER));
        assert!(helios_prematch_stage(HELIOS_STAGE_BUS));
        assert!(helios_prematch_stage(HELIOS_STAGE_DROP));
        assert!(!helios_prematch_stage(HELIOS_STAGE_MATCH));
        assert_eq!(helios_playlist_squad_size("playlist_defaultsolo"), 1);
        assert_eq!(helios_playlist_squad_size("Playlist_DefaultDuo"), 2);
        assert_eq!(helios_playlist_squad_size("playlist_defaulttrio"), 3);
        assert_eq!(helios_playlist_squad_size("Playlist_DefaultSquad"), 4);
        assert_eq!(helios_fill_option_from_settings("LastSelectedFillOption=True\n"), Some(true));
        assert_eq!(helios_fill_option_from_settings("LastSelectedFillOption=False\n"), Some(false));
        assert_eq!(helios_fill_option_from_settings("Other=True\n"), None);
        assert!(helios_fill_teammates_enabled("Playlist_DefaultDuo", Some(true)));
        assert!(!helios_fill_teammates_enabled("Playlist_DefaultDuo", Some(false)));
        assert!(!helios_fill_teammates_enabled("Playlist_DefaultSolo", Some(true)));
        assert!(!helios_fill_teammates_enabled("Playlist_DefaultSquad", None));
        assert_eq!(helios_fill_bot_teammate_slots(2, 0), 1);
        assert_eq!(helios_fill_bot_teammate_slots(4, 1), 2);
        assert_eq!(helios_fill_bot_teammate_slots(4, 3), 0);
        assert_eq!(helios_fill_bot_teammate_slots(1, 0), 0);
        let start = helios_bus_position(0.0);
        let end = helios_bus_position(1.0);
        assert_eq!(start, [HELIOS_BUS_FROM.0, HELIOS_BUS_FROM.1, HELIOS_BUS_HEIGHT]);
        assert_eq!(end, [HELIOS_BUS_TO.0, HELIOS_BUS_TO.1, HELIOS_BUS_HEIGHT]);
        assert_eq!(end[0], HELIOS_BUS_TO.0);
        assert_eq!(end[1], HELIOS_BUS_TO.1);
        let mid = helios_bus_position(0.5);
        assert!((mid[0] + 15_000.0).abs() < 1.0);
        assert!(mid[1].abs() < 1.0);
        assert!(!helios_bus_can_jump(250, true));
        assert!(!helios_bus_can_jump(1_500, true));
        let doors = (helios_bus_duration_ms() as f64 * HELIOS_BUS_FIRST_DROP) as usize;
        assert!(!helios_bus_can_jump(doors - 1, true));
        assert!(helios_bus_can_jump(doors + 1, true));
        assert!(!helios_bus_can_jump(doors + 1, false));
        let landing = helios_bus_landing(0.5);
        assert_eq!([landing[0], landing[1]], [mid[0], mid[1]]);
        assert!(landing[2] >= helios_ground(mid[0], mid[1]).unwrap() + HELIOS_LANDING_CLEARANCE);
        assert_eq!(helios_bus_landing(0.05), helios_bus_landing(HELIOS_BUS_FIRST_DROP));
        assert_eq!(helios_bus_landing(1.0), helios_bus_landing(HELIOS_BUS_LAST_DROP));
        assert!(helios_bus_exit_position(0.5)[2] < HELIOS_BUS_HEIGHT);
        assert!(!helios_drop_finished(MOVE_WALKING, 100));
        assert!(!helios_drop_finished(MOVE_FALLING, 30_000));
        assert!(helios_drop_finished(MOVE_WALKING, 30_000));
        assert!(helios_drop_finished(MOVE_SWIMMING, 30_000));
        assert!(helios_drop_finished(MOVE_FALLING, HELIOS_DROP_TIMEOUT_MS));
        assert!(helios_bus_duration_ms() > 20_000);
        let ride = helios_bus_ride_position(0.0);
        assert_eq!(ride[2], HELIOS_BUS_HEIGHT + HELIOS_BUS_RIDE_OFFSET);
        assert!(helios_playlist_is_zero_build("playlist_nobuildbr_duo"));
        assert!(!helios_playlist_is_zero_build("playlist_defaultsolo"));
        assert!(helios_session_join_url(
            "https://fngw-mcp-gc-livefn.ol.epicgames.com/fortnite/api/matchmaking/session/9f8e7d6c5b4a39281706f5e4d3c2b1a0/join?accountId=00000000000000000000000000000001"
        ));
        assert!(!helios_session_join_url(
            "https://fngw-mcp-gc-livefn.ol.epicgames.com/fortnite/api/matchmaking/session/9f8e7d6c5b4a39281706f5e4d3c2b1a0"
        ));
    }

    #[test]
    fn offline_bots_support_all_six_difficulty_modes_from_bots_json() {
        for (word, expected_mode, expected_tier) in [
            ("easy", BotDifficultyMode::Easy, Some(BotTier::Easy)),
            ("normal", BotDifficultyMode::Mid, Some(BotTier::Mid)),
            ("mid", BotDifficultyMode::Mid, Some(BotTier::Mid)),
            ("normal_pro", BotDifficultyMode::NormalPro, Some(BotTier::NormalPro)),
            ("hard", BotDifficultyMode::Hard, Some(BotTier::Hard)),
            ("fnc_pro", BotDifficultyMode::FncPro, Some(BotTier::FncPro)),
            ("mixed", BotDifficultyMode::Mixed, None),
        ] {
            let json = format!(r#"{{"enabled":true,"count":40,"difficulty":"{word}"}}"#);
            let plan = resolve_helios_bot_plan("127.0.0.1", Some(&json), None, false);
            assert!(!plan.online);
            assert_eq!(plan.mode, expected_mode);
            assert_eq!(plan.count, 40);
            let tiers = build_helios_bot_tiers(plan.count, plan.mode, 7);
            assert_eq!(tiers.len(), 40);
            if let Some(fixed) = expected_tier {
                assert!(tiers.iter().all(|&t| t == fixed), "all offline bots should match {word}");
            } else {
                assert!(tiers.contains(&BotTier::Hard));
                assert!(tiers.contains(&BotTier::Easy));
                assert!(tiers.contains(&BotTier::Mid));
            }
        }
        let off = resolve_helios_bot_plan("127.0.0.1", Some(r#"{"enabled":false,"count":99,"difficulty":"mixed"}"#), None, false);
        assert_eq!(off.count, 0);
    }

    #[test]
    fn helios_elimination_placement_stays_inside_the_roster() {
        assert_eq!(helios_elimination_placement(1, 1), 1);
        assert_eq!(helios_elimination_placement(1, 0), 1);
        assert_eq!(helios_elimination_placement(100, 100), 100);
        assert_eq!(helios_elimination_placement(100, 10), 10);
        assert_eq!(helios_elimination_placement(100, 1), 2);
        assert_eq!(helios_elimination_placement(100, 101), 100);
    }

    #[test]
    fn offline_configured_zero_bots_keeps_one_player() {
        let cfg = Some(r#"{"enabled":true,"count":0}"#);
        let offline = resolve_helios_bot_plan("127.0.0.1", cfg, None, false);
        assert_eq!(1 + offline.count, 1);
        let online = resolve_helios_bot_plan("eu.retrora.org", cfg, None, true);
        assert_eq!(1 + online.count, 100);
    }

    #[test]
    fn eu_bot_fill_does_not_use_offline_count_overrides() {
        let cfg = Some(r#"{"enabled":false,"count":5,"difficulty":"hard","boss_difficulty":"easy","teammate_difficulty":"off"}"#);
        for override_count in [None, Some(0), Some(5)] {
            let eu = resolve_helios_bot_plan("eu.retrora.org", cfg, override_count, true);
            assert!(eu.online);
            assert_eq!(1 + eu.count, 100);
            assert_eq!(eu.mode, BotDifficultyMode::Mixed);
            assert_eq!(eu.boss_difficulty, BossDifficulty::Insane);
            assert_eq!(eu.teammate_difficulty, TeammateDifficultyMode::Mixed);
        }
        let offline = resolve_helios_bot_plan("127.0.0.1", cfg, Some(0), false);
        let private = resolve_helios_bot_plan("10.0.0.8", cfg, Some(0), false);
        assert!(!private.online);
        assert_eq!(1 + private.count, 1);
        assert!(!offline.online);
        assert_eq!(1 + offline.count, 1);
    }

    #[test]
    fn helios_alive_counter_clears_missing_last_bot_without_counting_bosses() {
        let mut state = HeliosBotsState::new();
        state.reserve_tiers.extend([BotTier::Easy; 87]);
        assert!(state.refresh_alive_count(12));
        assert_eq!(state.players_left, 100);
        state.reserve_tiers.clear();
        assert!(state.refresh_alive_count(1));
        assert_eq!(state.players_left, 2);
        assert!(state.refresh_alive_count(0));
        assert_eq!(state.players_left, 1);
        assert!(!state.refresh_alive_count(0));
    }

    #[test]
    fn helios_alive_counter_removes_eliminated_player_once() {
        let mut state = HeliosBotsState::new();
        state.reserve_tiers.push(BotTier::Easy);
        state.refresh_alive_count(2);
        assert_eq!(state.players_left, 4);
        state.player_eliminated = true;
        assert!(state.refresh_alive_count(2));
        assert_eq!(state.players_left, 3);
        assert!(!state.refresh_alive_count(2));
        state.reserve_tiers.clear();
        assert!(state.refresh_alive_count(0));
        assert_eq!(state.players_left, 0);
    }

    #[test]
    fn zero_bots_keeps_the_helios_storm_at_a_fresh_match_clock() {
        let now = 320_000_u64;
        let player = [17_408.0, 4_600.0, 1_900.0];
        for warmup in [true, false] {
            let state = HeliosBotsState::without_bots(warmup, now, player);
            assert_eq!(state.warmup_mode, warmup);
            assert_eq!(state.total_players, 1);
            assert_eq!(state.players_left, 1);
            assert_eq!(state.bots_reserve, 0);
            assert!(state.bots.is_empty() && state.reserve_tiers.is_empty());
            assert!(state.match_id.is_empty());
            assert_eq!(state.storm_center, [18_008.0, 4_200.0]);
            assert_eq!(state.last_storm_tick_ms, now);
            assert_eq!(helios_storm_state(now - state.match_start_ms).2, 0.0);
        }
    }

    #[test]
    fn helios_bots_leave_before_the_storm_reaches_them() {
        let shrinking = HELIOS_STORM_PHASE_MS;
        assert!(!helios_bot_should_rotate(shrinking, 20_000.0));
        assert!(helios_bot_should_rotate(shrinking, 109_000.0));
        assert!(!helios_bot_should_rotate(shrinking, 60_000.0));
        assert!(helios_bot_should_rotate(shrinking + 110_000, 60_000.0));
        assert!(helios_bot_should_rotate(shrinking, 95_000.0));
    }

    #[test]
    fn helios_storm_phases_shrink_monotonically_and_escalate_dps() {
        let mut prev_r = f64::INFINITY;
        let mut prev_dps = -1.0f32;
        for step in 0..=6 {
            let (phase, r, dps) = helios_storm_state(step * HELIOS_STORM_PHASE_MS + 1_000);
            assert!(r <= prev_r + 1e-6, "radius must shrink monotonically (step={step})");
            assert!(dps >= prev_dps, "storm DPS must escalate (step={step})");
            if step == 0 {
                assert_eq!(phase, 0);
                assert_eq!(dps, 0.0);
            }
            prev_r = r;
            prev_dps = dps;
        }
        let (final_phase, final_r, final_dps) = helios_storm_state(10 * HELIOS_STORM_PHASE_MS);
        assert_eq!(final_phase, 5);
        assert_eq!(final_r, 0.0);
        assert_eq!(final_dps, 10.0);
    }

    #[test]
    fn extract_bearer_token_reads_auth_header_only() {
        assert_eq!(extract_bearer_token("Authorization: bearer abcdef1234567890"), Some("abcdef1234567890"));
        assert_eq!(extract_bearer_token("authorization: Bearer ZZZZ999988887777"), Some("ZZZZ999988887777"));
        assert_eq!(extract_bearer_token("Content-Type: application/json"), None);
        assert_eq!(extract_bearer_token("Authorization: basic dXNlcjpwYXNz"), None);
        assert_eq!(extract_bearer_token("Authorization: bearer short"), None);
    }

    #[test]
    fn rac_bind_keeps_the_account_token_and_ignores_eos_bearers() {
        assert!(rac_account_bearer("eg1_abcdef123456"));
        assert!(!rac_account_bearer("eos_abcdef123456"));
        assert!(!rac_account_bearer("EOS_abcdef123456"));
        remember_rac_account_token("eos_abcdef123456");
        remember_rac_account_token("eg1_accounttoken1");
        remember_rac_account_token("eos_replacedtoken");
        assert_eq!(current_rac_account_token().as_deref(), Some("eg1_accounttoken1"));
        remember_rac_account_token("eg1_accounttoken2");
        assert_eq!(current_rac_account_token().as_deref(), Some("eg1_accounttoken2"));
    }

    #[test]
    fn local_boss_shield_phase_refills_once_and_expires() {
        let mut boss = BossNpcState {
            name: "Oscar",
            poi: "Lavish Lair",
            poi_home: [0.0, 0.0],
            last_hp: 100.0,
            last_hurt_ms: 0,
            last_regen_ms: 0,
            armor_reserve: 300.0,
            max_armor_reserve: 300.0,
            max_shield: 100.0,
            visual_shield: 100.0,
            shield_phase_done: false,
            shield_phase_until_ms: 0,
            regen_per_sec: 12.0,
            regen_logged: false,
        };
        assert!(!boss.begin_shield_phase(100.0, 1_000));
        boss.armor_reserve = 90.0;
        boss.visual_shield = 30.0;
        assert!(boss.begin_shield_phase(100.0, 2_000));
        assert_eq!((boss.armor_reserve, boss.visual_shield), (300.0, 100.0));
        assert!(boss.shield_phase_active(3_999));
        assert!(!boss.shield_phase_active(4_000));
        boss.armor_reserve = 0.0;
        assert!(!boss.begin_shield_phase(100.0, 5_000));
    }

    #[test]
    fn society_bosses_stay_insane_og_online_and_easy_hard_insane_offline() {
        // Online always forces authentic OG Chapter 5 Season 1 boss AI (Insane) even if local bots.json picks Easy.
        let online_plan = resolve_helios_bot_plan(
            "eu.retrora.org",
            Some(r#"{"enabled":true,"count":50,"difficulty":"easy","boss_difficulty":"easy"}"#),
            None,
            true,
        );
        assert_eq!(online_plan.boss_difficulty, BossDifficulty::Insane);
        assert_eq!(online_plan.boss_difficulty.combat_tier(), BotTier::FncPro);
        assert_eq!(online_plan.boss_difficulty.armor_reserve(), 500.0);
        assert_eq!(online_plan.boss_difficulty.shield_regen_per_sec(), 18.0);

        // Offline offers ONLY 3 boss difficulties: Easy (dumbed down), Hard (bit harder, still dumbed down), Insane (pre-nerf OG boss AI).
        for (word, expected, tier, reserve) in [
            ("easy", BossDifficulty::Easy, BotTier::Easy, 0.0),
            ("hard", BossDifficulty::Hard, BotTier::Hard, 150.0),
            ("insane", BossDifficulty::Insane, BotTier::FncPro, 500.0),
        ] {
            let json = format!(r#"{{"enabled":true,"count":99,"difficulty":"mixed","boss_difficulty":"{word}"}}"#);
            let plan = resolve_helios_bot_plan("127.0.0.1", Some(&json), None, false);
            assert_eq!(plan.boss_difficulty, expected);
            assert_eq!(plan.boss_difficulty.combat_tier(), tier);
            assert_eq!(plan.boss_difficulty.armor_reserve(), reserve);
        }
        assert_eq!(SOCIETY_BOSSES_CH5S1.len(), 5);
        assert_eq!(SOCIETY_BOSSES_CH5S1[0].0, "Oscar");
        // Confirmed monotonic order: Easy -> Mid (Normal) -> Hard -> Normal Pro -> FNC Pro.
        let order = [BotTier::Easy, BotTier::Mid, BotTier::Hard, BotTier::NormalPro, BotTier::FncPro];
        for pair in order.windows(2) {
            let (lo, hi) = (pair[0], pair[1]);
            assert!(lo.move_scale() < hi.move_scale(), "{lo:?} vs {hi:?} move_scale");
            assert!(lo.fire_cooldown_ms() > hi.fire_cooldown_ms(), "{lo:?} vs {hi:?} fire_cooldown_ms");
            assert!(lo.burst_ms() < hi.burst_ms(), "{lo:?} vs {hi:?} burst_ms");
            assert!(lo.aim_jitter_deg() > hi.aim_jitter_deg(), "{lo:?} vs {hi:?} aim_jitter_deg");
            assert!(lo.combat_range() < hi.combat_range(), "{lo:?} vs {hi:?} combat_range");
            assert!(lo.starting_shield() <= hi.starting_shield(), "{lo:?} vs {hi:?} starting_shield");
        }
        assert_eq!(medallion_regen_cap_and_rate(0), (0.0, 0.0));
        assert_eq!(medallion_regen_cap_and_rate(1), (100.0, 3.0));
        assert_eq!(medallion_regen_cap_and_rate(2), (100.0, 6.0));
        assert_eq!(medallion_regen_cap_and_rate(5), (100.0, 15.0));
    }

    #[test]
    fn parse_equipped_loadout_json_extracts_canonical_cosmetics() {
        let body = r#"{"accountId":"00000000000000000000000000000001","displayName":"HitBoyXx23","devLocker":true,"itemCount":9272,"character":"Character_SkeleProbe","backpack":"Backpack_SkeleProbe","pickaxe":"Pickaxe_ID_508_HistorianMale_6BQSW","glider":"Glider_Warthog","contrail":"Contrail_WinterFire","emotes":["EID_Hoppin","EID_Worm","EID_Floss"]}"#;
        let eq = parse_equipped_loadout_json(body);
        assert_eq!(eq.display_name, "HitBoyXx23");
        assert_eq!(eq.character, "Character_SkeleProbe");
        assert_eq!(eq.backpack, "Backpack_SkeleProbe");
        assert_eq!(eq.pickaxe, "Pickaxe_ID_508_HistorianMale_6BQSW");
        assert_eq!(eq.glider, "Glider_Warthog");
        assert_eq!(eq.contrail, "Contrail_WinterFire");
        assert_eq!(eq.emotes, vec!["EID_Hoppin", "EID_Worm", "EID_Floss"]);
    }

    #[test]
    fn destroyed_objects_are_not_alive() {
        let mut object = [0u64; 4];
        let address = object.as_mut_ptr() as usize;
        let mut items = [0u64; 3];
        items[0] = address as u64;
        let mut chunks = [items.as_ptr() as u64];
        let objects = [chunks.as_mut_ptr() as u64];
        UE5_GUOBJECT_ARRAY_OBJECTS.store(objects.as_ptr() as usize, Ordering::Relaxed);
        let items_ptr = items.as_mut_ptr();
        let set_item = |slot: usize, value: u64| unsafe { std::ptr::write_volatile(items_ptr.add(slot), value) };

        assert!(ue5_is_object_alive(address));
        set_item(1, u64::from(UE5_FLAG_GARBAGE));
        assert!(!ue5_is_object_alive(address));
        set_item(1, 0);
        set_item(0, 0);
        assert!(!ue5_is_object_alive(address));
        assert!(!ue5_is_object_alive(0x0000_7000_0000_0000));
        UE5_GUOBJECT_ARRAY_OBJECTS.store(0, Ordering::Relaxed);
    }

    #[test]
    fn ue5_canonical_ptr_rejects_failed_loads_and_poisoned_arrays() {
        assert!(!ue5_canonical_ptr(0));
        assert!(!ue5_canonical_ptr(0x10000));
        assert!(!ue5_canonical_ptr(usize::MAX));
        assert!(!ue5_canonical_ptr(0xffff_ffff_ffff_ffff));
        assert!(ue5_canonical_ptr(0x0000_0001_0000_1000));
        assert_eq!(helios_fallback_emote_ids()[0], "EID_Floss");
        assert_eq!(helios_fallback_emote_ids().len(), 6);
    }

    #[test]
    fn vps_bot_feed_parses_nearby_bots_without_polluting_human_peers() {
        let body = r#"{"others":[{"id":2,"name":"Bravo","x":100.0,"y":200.0,"z":300.0,"yaw":45.0}],"botHost":"vps","vpsBots":{"match":"helios-vps-0001","alive":98,"total":100,"damage":30.0,"shots":2,"kills":1,"bossKills":0,"near":[{"bot":7,"name":"Bot7","tier":"normal_pro","boss":null,"x":1000.0,"y":2000.0,"z":50.0,"yaw":90.0,"health":70.0,"shield":25.0,"air":false},{"bot":1001,"name":"Oscar","tier":"hard","boss":"Lavish Lair","x":3000.0,"y":4000.0,"z":60.0,"yaw":180.0,"health":400.0,"shield":400.0,"air":false}]}}"#;
        let peers = parse_helios_others(body);
        assert_eq!(peers.len(), 1);
        assert_eq!(peers[0].id, 2);
        let feed = parse_helios_vps_feed(body).expect("vps bot feed");
        assert_eq!(feed.match_id, "helios-vps-0001");
        assert_eq!((feed.alive, feed.total, feed.damage, feed.kills, feed.boss_kills), (98, 100, 30.0, 1, 0));
        assert_eq!(feed.near.len(), 2);
        assert_eq!((feed.near[0].id, feed.near[0].tier, feed.near[0].boss), (7, BotTier::NormalPro, false));
        assert_eq!((feed.near[1].id, feed.near[1].tier, feed.near[1].boss), (1001, BotTier::Hard, true));
        let local = r#"{"others":[],"botHost":"local","vpsBots":null}"#;
        assert!(parse_helios_vps_feed(local).is_none());
        let wire = format_helios_pose_body([1.0, 2.0, 3.0, 4.0], true, &[(7, 30.0), (1001, 80.0)]);
        assert!(wire.contains("\"alive\":true") && wire.contains("\"bot\":7") && wire.contains("\"bot\":1001"));
    }

    #[test]
    fn vps_bot_feed_parses_combat_and_team_fields() {
        let body = r#"{"botHost":"vps","vpsBots":{"near":[{"bot":7,"tier":"hard","firing":true,"emote":"Floss","weapon":"SMG","personality":"sweaty","team":3}]}}"#;
        let feed = parse_helios_vps_feed(body).unwrap();
        let bot = &feed.near[0];
        assert!(bot.firing);
        assert_eq!(bot.emote, "Floss");
        assert_eq!(bot.weapon, "SMG");
        assert_eq!(bot.personality, "sweaty");
        assert_eq!(bot.team, Some(3));
        assert_eq!(BotWeapon::from_server_word(&bot.weapon), Some(BotWeapon::Smg));
        assert_eq!(BotWeapon::from_server_word("frenzy auto shotgun"), Some(BotWeapon::Shotgun));
        assert_eq!(BotWeapon::from_server_word("unknown"), None);
    }

    #[test]
    fn harvesting_gives_a_bounded_amount_of_known_materials() {
        assert_eq!(harvest_amount(50.0), 5);
        assert_eq!(harvest_amount(0.5), 1);
        assert_eq!(harvest_amount(100_000.0), 12);
        assert_eq!([0, 1, 2, 3, u8::MAX].map(material_guid_word), [Some(0x2801_0015), Some(0x2801_0016), Some(0x2801_0017), None, None]);
    }

    #[test]
    fn mantling_is_only_allowed_while_playing_on_foot() {
        assert!(mantle_allowed(HELIOS_STAGE_MATCH, 1, false, false));
        assert!(mantle_allowed(HELIOS_STAGE_MATCH, 2, false, false));
        assert!(mantle_allowed(HELIOS_STAGE_STARTER, 3, false, false));
        assert!(!mantle_allowed(HELIOS_STAGE_BUS, 1, false, false));
        assert!(!mantle_allowed(HELIOS_STAGE_MATCH, 5, false, false));
        assert!(!mantle_allowed(HELIOS_STAGE_MATCH, 1, true, false));
        assert!(!mantle_allowed(HELIOS_STAGE_MATCH, 1, false, true));
        assert!(helios_playlist_is_creative("Playlist_Retrora_BoxFight"));
        assert!(helios_playlist_is_boxfight("playlist_retrora_boxfight"));
        assert_eq!(
            helios_extract_playlist_from_target("?linkId=playlist_retrora_boxfight&playlist=playlist_playgroundv2").as_deref(),
            Some("playlist_retrora_boxfight")
        );
        assert_eq!(
            helios_extract_playlist_from_target("?playlist=playlist_defaultsquad").as_deref(),
            Some("playlist_defaultsquad")
        );
        assert!(parse_disable_parental_json(""));
        assert!(parse_disable_parental_json(r#"{"disable":true}"#));
        assert!(!parse_disable_parental_json(r#"{"disable":false}"#));
        assert!(!parse_disable_parental_json(r#"{"disable": false}"#));
        let parsed = parse_admin_event_actions(
            r#"[{"kind":"message","payload":"hi there","sent_by":"HitBoyXx23"},{"kind":"troll","payload":"dance","sent_by":"Admin"}]"#,
        );
        assert_eq!(parsed.len(), 2);
        assert_eq!(parsed[0], ("message".into(), "hi there".into(), "HitBoyXx23".into()));
        assert_eq!(parsed[1], ("troll".into(), "dance".into(), "Admin".into()));
    }

    #[test]
    fn prematch_loadout_blocks_weapons_before_bus_drop_even_when_stage_uninitialized() {
        assert_eq!(helios_initial_stage(22_000), HELIOS_STAGE_STARTER);
        assert_eq!(helios_initial_stage(0), HELIOS_STAGE_MATCH);
        assert_eq!(helios_loadout_kind(0, 22_000, false), 1);
        assert_eq!(helios_loadout_kind(0, 22_000, true), 1);
        assert_eq!(helios_loadout_kind(HELIOS_STAGE_STARTER, 22_000, false), 1);
        assert_eq!(helios_loadout_kind(HELIOS_STAGE_BUS, 22_000, false), 1);
        assert_eq!(helios_loadout_kind(HELIOS_STAGE_DROP, 22_000, false), 1);
        assert_eq!(helios_loadout_kind(HELIOS_STAGE_MATCH, 22_000, false), 2);
        assert_eq!(helios_loadout_kind(HELIOS_STAGE_MATCH, 22_000, true), 3);
        assert_eq!(helios_loadout_kind(0, 0, false), 2);
        assert_eq!(helios_loadout_kind(0, 0, true), 3);
        assert!(HELIOS_BUS_RIDE_OFFSET > 0.0 && HELIOS_BUS_RIDE_OFFSET < 1_000.0);
        assert_eq!(std::mem::align_of::<Ue5Vec3>(), 16);
    }

    #[test]
    fn elimination_detection_ignores_prematch_and_landing_grace() {
        assert!(!helios_should_mark_eliminated(HELIOS_STAGE_STARTER, 10_000, 0.0));
        assert!(!helios_should_mark_eliminated(HELIOS_STAGE_BUS, 10_000, 0.0));
        assert!(!helios_should_mark_eliminated(HELIOS_STAGE_DROP, 10_000, 0.0));
        assert!(!helios_should_mark_eliminated(HELIOS_STAGE_MATCH, 0, 0.0));
        assert!(!helios_should_mark_eliminated(HELIOS_STAGE_MATCH, 2_999, 0.0));
        assert!(!helios_should_mark_eliminated(HELIOS_STAGE_MATCH, 3_000, 100.0));
        assert!(helios_should_mark_eliminated(HELIOS_STAGE_MATCH, 3_000, 0.0));
        assert!(helios_should_mark_eliminated(HELIOS_STAGE_MATCH, 5_000, f32::NAN));
    }

    #[test]
    fn zero_build_playlist_and_building_tool_guards_cover_all_variants() {
        for pl in [
            "Playlist_NobuildBR_Solo",
            "playlist_no_build_duo",
            "playlist_no-build_squads",
            "Playlist_ZeroBuild_Solo",
            "playlist_zero_build_trio",
            "playlist_zero-build_ranked",
        ] {
            assert!(helios_playlist_is_zero_build(pl), "{pl}");
        }
        assert!(!helios_playlist_is_zero_build("Playlist_DefaultSolo"));
        assert!(!helios_playlist_is_zero_build("Playlist_ShowdownAlt_Solo"));
        assert_eq!(
            helios_extract_playlist_from_target(
                "/Game/Athena/Helios/Maps/Helios_Terrain?game=/Script/FortniteGame.FortGameModeAthena?Playlist=Playlist_ZeroBuild_Solo&region=EU"
            ).as_deref(),
            Some("Playlist_ZeroBuild_Solo")
        );
        assert_eq!(
            helios_extract_playlist_from_target(
                "/Game/Athena/Helios/Maps/Helios_Terrain?playlist=playlist_nobuildbr_duo"
            ).as_deref(),
            Some("playlist_nobuildbr_duo")
        );
        assert!(helios_is_building_tool_guid(0x2801_0010));
        assert!(helios_is_building_tool_guid(0x2801_0014));
        assert!(!helios_is_building_tool_guid(0x2801_0001));
        assert!(!helios_is_building_tool_guid(0x2801_001c));
    }

    #[test]
    fn equipped_emote_normalization_and_choice_honor_locker_slots() {
        assert_eq!(
            cooked_cosmetic_stand_in("AthenaCharacter:CID_Retrora_TravisScott_Galaxy"),
            Some("CID_703_Athena_Commando_M_Cyclone")
        );
        assert_eq!(cooked_cosmetic_stand_in("CID_703_Athena_Commando_M_Cyclone"), None);
        assert_eq!(cooked_cosmetic_stand_in("AthenaDance:EID_Hoppin"), None);
        assert_eq!(normalize_cosmetic_asset_id("EID_Hoppin"), Some("EID_Hoppin"));
        assert_eq!(normalize_cosmetic_asset_id("AthenaDance:EID_Floss"), Some("EID_Floss"));
        assert_eq!(
            normalize_cosmetic_asset_id("/BRCosmetics/Athena/Items/Cosmetics/Dances/EID_Worm.EID_Worm"),
            Some("EID_Worm")
        );
        assert_eq!(normalize_cosmetic_asset_id("  "), None);
        assert_eq!(normalize_cosmetic_asset_id("bad id!"), None);

        let equipped = vec![
            ("EID_Hoppin".to_string(), 0x2000_0001usize),
            ("EID_Worm".to_string(), 0x2000_0002usize),
        ];
        let fallback_def = 0x2000_00ffusize;
        assert_eq!(
            helios_resolve_emote_choice(0x2000_0002, &equipped, fallback_def, 0),
            (0x2000_0002, Some("EID_Worm".to_string()), false)
        );
        assert_eq!(
            helios_resolve_emote_choice(fallback_def, &equipped, fallback_def, 0),
            (0x2000_0001, Some("EID_Hoppin".to_string()), true)
        );
        assert_eq!(
            helios_resolve_emote_choice(fallback_def, &equipped, fallback_def, 1),
            (0x2000_0002, Some("EID_Worm".to_string()), true)
        );
        let with_default = vec![
            ("EID_Hoppin".to_string(), 0x2000_0001usize),
            ("EID_DanceMoves".to_string(), fallback_def),
        ];
        assert_eq!(
            helios_resolve_emote_choice(fallback_def, &with_default, fallback_def, 0),
            (fallback_def, Some("EID_DanceMoves".to_string()), false)
        );
        assert_eq!(
            helios_resolve_emote_choice(0x2000_0099, &equipped, fallback_def, 0),
            (0x2000_0099, None, false)
        );
    }

    #[test]
    fn display_name_restoration_preserves_mixed_case() {
        assert!(should_restore_display_name("HITBOYXX23", "HitBoyXx23"));
        assert!(should_restore_display_name("hitboyxx23", "HitBoyXx23"));
        assert!(!should_restore_display_name("HitBoyXx23", "HitBoyXx23"));
        assert!(!should_restore_display_name("OtherPlayer", "HitBoyXx23"));
        assert!(!should_restore_display_name("HITBOYXX23", ""));
    }

    #[test]
    fn helios_map_init_helpers_sanitize_zoom_and_fog_target() {
        assert_eq!(sanitize_helios_map_zoom(0.0), 1.0);
        assert_eq!(sanitize_helios_map_zoom(-2.0), 1.0);
        assert_eq!(sanitize_helios_map_zoom(f32::NAN), 1.0);
        assert_eq!(sanitize_helios_map_zoom(f32::INFINITY), 1.0);
        assert_eq!(sanitize_helios_map_zoom(1.5), 1.5);
        assert!(should_clear_helios_map_fog(0x2000_1000, 0x2000_2000));
        assert!(!should_clear_helios_map_fog(0x2000_1000, 0x2000_1000));
        assert!(!should_clear_helios_map_fog(0, 0x2000_2000));
    }

    #[test]
    fn delmar_is_excluded_from_helios_browse_and_toss_is_zero_build() {
        assert!(helios_playlist_is_non_athena_mode("Playlist_DelMar_Competitive"));
        assert!(helios_playlist_is_non_athena_mode("playlist_pilgrimquickplay"));
        assert!(!helios_playlist_is_non_athena_mode("Playlist_Toss_Squads"));
        assert!(helios_playlist_is_zero_build("Playlist_Toss_Squads"));
        assert!(helios_browse_target_from_ticket_url(
            "https://fngw-mcp-gc-livefn.ol.epicgames.com/fortnite/api/game/v2/matchmakingservice/ticket/player/0001?bucketId=29883529%3A1%3AEU%3Aplaylist_delmar_competitive"
        ).is_none());
        let toss = helios_browse_target_from_ticket_url(
            "https://fngw-mcp-gc-livefn.ol.epicgames.com/fortnite/api/game/v2/matchmakingservice/ticket/player/0001?bucketId=29883529%3A1%3AEU%3Aplaylist_toss_squads"
        ).unwrap();
        assert!(toss.contains("Playlist=playlist_toss_squads"), "{toss}");
    }

    #[test]
    fn online_always_fills_to_100_players_while_offline_honors_custom_bot_count() {
        let disabled = r#"{"enabled":false,"count":0,"difficulty":"easy","boss_difficulty":"easy"}"#;
        let custom_25 = r#"{"enabled":true,"count":25,"difficulty":"mixed","boss_difficulty":"hard"}"#;
        let over_cap = r#"{"enabled":true,"count":150,"difficulty":"hard","boss_difficulty":"insane"}"#;

        for cfg in [None, Some(disabled), Some(custom_25), Some(over_cap)] {
            let online = resolve_helios_bot_plan("eu.retrora.org", cfg, Some(5), true);
            assert!(online.online);
            assert_eq!(online.count, 99);
            assert_eq!(1 + online.count, 100);
            assert_eq!(online.mode, BotDifficultyMode::Mixed);
            assert_eq!(online.boss_difficulty, BossDifficulty::Insane);
        }

        let off_disabled = resolve_helios_bot_plan("127.0.0.1", Some(disabled), None, false);
        assert!(!off_disabled.online);
        assert_eq!(off_disabled.count, 0);
        assert_eq!(1 + off_disabled.count, 1);

        let off_25 = resolve_helios_bot_plan("127.0.0.1", Some(custom_25), None, false);
        assert_eq!(off_25.count, 25);
        assert_eq!(1 + off_25.count, 26);

        let off_cap = resolve_helios_bot_plan("127.0.0.1", Some(over_cap), None, false);
        assert_eq!(off_cap.count, 99);
        assert_eq!(1 + off_cap.count, 100);
    }

    #[test]
    fn bot_personalities_cover_all_six_archetypes_and_tier_overrides() {
        let labels: Vec<&str> = (0..6)
            .map(|slot| BotPersonality::for_slot(slot, BotTier::Mid).label())
            .collect();
        assert_eq!(
            labels,
            vec!["Aggressive", "Builder", "Looter", "Sneaky", "Marksman", "Showboat"]
        );
        assert_eq!(BotPersonality::for_slot(0, BotTier::FncPro), BotPersonality::Builder);
        assert_eq!(BotPersonality::for_slot(1, BotTier::FncPro), BotPersonality::Aggressive);
        assert_eq!(BotPersonality::for_slot(3, BotTier::Phantom), BotPersonality::Marksman);
    }

    #[test]
    fn creative_and_boxfight_route_to_creative_map() {
        let creative = helios_browse_target_from_ticket_url(
            "https://fngw-mcp-gc-livefn.ol.epicgames.com/fortnite/api/game/v2/matchmakingservice/ticket/player/0001?bucketId=30313795%3A1%3AEU%3Aplaylist_playgroundv2"
        ).unwrap();
        assert!(creative.starts_with("/Game/Creative/Maps/Creative_NoApollo_Terrain?"), "{creative}");
        assert!(creative.contains("Playlist=playlist_playgroundv2"), "{creative}");
        let boxfight = helios_browse_target_from_ticket_url(
            "https://fngw-mcp-gc-livefn.ol.epicgames.com/fortnite/api/game/v2/matchmakingservice/ticket/player/0001?bucketId=30313795%3A1%3AEU%3Aplaylist_retrora_boxfight"
        ).unwrap();
        assert!(boxfight.starts_with("/Game/Creative/Maps/Creative_NoApollo_Terrain?"), "{boxfight}");
        assert!(boxfight.contains("linkId=playlist_retrora_boxfight"), "{boxfight}");
        let sp = helios_browse_target_from_ticket_url(
            "https://fngw-mcp-gc-livefn.ol.epicgames.com/fortnite/api/game/v2/matchmakingservice/ticket/player/0001?bucketId=30313795%3A1%3AEU%3Aplaylist_retrora_shatterpoint"
        ).unwrap();
        assert!(sp.starts_with("/Game/Athena/Helios/Maps/Helios_Terrain?"), "{sp}");
        assert!(sp.contains("Playlist=Playlist_DefaultSolo?linkId=playlist_retrora_shatterpoint"), "{sp}");
        assert_eq!(helios_extract_playlist_from_target(&sp).as_deref(), Some("playlist_retrora_shatterpoint"));
        assert!(!helios_playlist_is_zero_build("playlist_retrora_shatterpoint"));
        assert!(helios_playlist_is_blitz("playlist_retrora_shatterpoint"));
        let sp_zb = helios_browse_target_from_ticket_url(
            "https://fngw-mcp-gc-livefn.ol.epicgames.com/fortnite/api/game/v2/matchmakingservice/ticket/player/0001?bucketId=30313795%3A1%3AEU%3Aplaylist_retrora_shatterpoint_zb"
        ).unwrap();
        assert!(sp_zb.starts_with("/Game/Athena/Helios/Maps/Helios_Terrain?"), "{sp_zb}");
        assert!(sp_zb.contains("Playlist=Playlist_NoBuildBR_Solo?linkId=playlist_retrora_shatterpoint_zb"), "{sp_zb}");
        assert_eq!(helios_extract_playlist_from_target(&sp_zb).as_deref(), Some("playlist_retrora_shatterpoint_zb"));
        assert!(helios_playlist_is_zero_build("playlist_retrora_shatterpoint_zb"));
        assert!(helios_playlist_is_blitz("playlist_retrora_shatterpoint_zb"));
        assert_eq!(
            helios_fallback_playlist_asset_path("playlist_playgroundv2"),
            "/Game/Athena/Playlists/Creative/Playlist_PlaygroundV2.Playlist_PlaygroundV2"
        );
        assert_eq!(
            helios_fallback_playlist_asset_path("playlist_respawn_24"),
            "/Rumble/Playlists/Playlist_Respawn_24.Playlist_Respawn_24"
        );
        assert_eq!(
            helios_fallback_playlist_asset_path("playlist_toss_squads"),
            "/Game/Athena/Playlists/Toss/Playlist_Toss_Squads.Playlist_Toss_Squads"
        );
        assert!(helios_playlist_is_team_rumble("playlist_respawn_24"));
    }

    #[test]
    fn voice_option_normalization_and_squads_left_and_skydiving_descent() {
        assert_eq!(normalize_voice_option_string("everyone"), Some("everybody"));
        assert_eq!(normalize_voice_option_string("EVERYBODY"), Some("everybody"));
        assert_eq!(normalize_voice_option_string("everybody"), None);
        assert_eq!(normalize_voice_option_string("friends_only"), Some("friends"));
        assert_eq!(normalize_voice_option_string("Off"), Some("nobody"));
        assert_eq!(normalize_voice_option_string("true"), None);

        assert_eq!(helios_teams_left_for_playlist("playlist_toss_squads", 100), 25);
        assert_eq!(helios_teams_left_for_playlist("playlist_defaultduo", 99), 50);
        assert_eq!(helios_teams_left_for_playlist("playlist_defaultsolo", 77), 77);
        assert_eq!(helios_teams_left_for_playlist("playlist_respawn_24", 24), 2);

        // Stalled 4 units/sec skydiving descent (`-4.0`) must be accelerated downward!
        assert_eq!(helios_skydiving_target_vz(12_000.0, -4.0, false), Some(-1_750.0));
        assert_eq!(helios_skydiving_target_vz(12_000.0, -4.0, true), Some(-2_350.0));
        assert_eq!(helios_skydiving_target_vz(12_000.0, -1_800.0, false), None);
        // Glider band keeps smooth descent speed (~-560 uu/s)
        assert_eq!(helios_skydiving_target_vz(1_500.0, -4.0, false), Some(-560.0));
        assert_eq!(helios_skydiving_target_vz(1_500.0, -550.0, false), None);
        // Black loading screen background in vbucks purchase page
        let page = vbucks_page_html(1000);
        assert!(page.contains("background:#000000"), "{page}");
        assert!(!page.contains("#123a78"), "{page}");
    }

    #[test]
    fn retrora_settings_exclude_native_fortnite_duplicates_by_version() {
        let v28 = retrora_settings_for_version(28);
        assert!(v28.simple_edit && v28.simple_build && v28.zero_latency && v28.show_ping && v28.stretched_res);
        assert!(!v28.max_fps, "28.01 already ships Frame Rate Limit in VIDEO -> DISPLAY");

        let v33 = retrora_settings_for_version(33);
        assert!(!v33.simple_edit, "v33.00+ ships native Simple Edit");
        assert!(v33.simple_build);

        let v40 = retrora_settings_for_version(40);
        assert!(!v40.simple_edit && !v40.simple_build, "v40.10+ ships both Simple Edit and Simple Build natively");
        assert!(v40.zero_latency && v40.show_ping && v40.stretched_res);
    }

    #[test]
    fn voice_limits_blitz_and_custom_playlist_flow() {
        let fp = vec![
            "everybody".to_string(),
            "friends-and-teammates".to_string(),
            "friends".to_string(),
            "nobody".to_string(),
        ];
        assert_eq!(supervised_most_permissive_option(&fp, 1).as_deref(), Some("everybody"));
        let fr = vec![
            "nobody".to_string(),
            "friends".to_string(),
            "friends-and-teammates".to_string(),
            "everybody".to_string(),
        ];
        assert_eq!(supervised_most_permissive_option(&fr, 0).as_deref(), Some("everybody"));
        let non_voice = vec!["high".to_string(), "low".to_string()];
        assert_eq!(supervised_most_permissive_option(&non_voice, 1).as_deref(), Some("high"));
        assert_eq!(supervised_most_permissive_option(&non_voice, 0).as_deref(), Some("low"));

        // Custom playlists (1v1 Build Fight & Retrora Blitz) map directly to valid Helios Browse targets
        let bf = helios_custom_playlist_browse_target("playlist_retrora_boxfight").unwrap();
        assert!(bf.contains("Playlist=Playlist_PlaygroundV2"), "{bf}");
        assert!(bf.contains("?linkId=playlist_retrora_boxfight"), "{bf}");
        assert_eq!(helios_extract_playlist_from_target(&bf).as_deref(), Some("playlist_retrora_boxfight"));

        let shatter = helios_custom_playlist_browse_target("playlist_retrora_shatterpoint").unwrap();
        assert!(shatter.contains("Playlist=Playlist_DefaultSolo"), "{shatter}");
        assert!(shatter.contains("?linkId=playlist_retrora_shatterpoint"), "{shatter}");
        assert_eq!(helios_extract_playlist_from_target(&shatter).as_deref(), Some("playlist_retrora_shatterpoint"));
        assert!(helios_playlist_is_blitz("playlist_retrora_shatterpoint"));

        // Blitz storm is faster & tighter than standard BR storm
        let (std_phase, std_r, _) = helios_storm_state_for(60_000, false);
        let (blitz_phase, blitz_r, _) = helios_storm_state_for(60_000, true);
        assert!(blitz_phase > std_phase, "blitz_phase={blitz_phase} std_phase={std_phase}");
        assert!(blitz_r < std_r, "blitz_r={blitz_r} std_r={std_r}");
    }
}
