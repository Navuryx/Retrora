use std::io::{Read, Seek, SeekFrom};
use std::path::PathBuf;
use std::sync::Mutex;
use std::time::Duration;

/// What the watcher has done, for the launcher to show: one line per purchase.
static MESSAGES: Mutex<Vec<String>> = Mutex::new(Vec::new());
/// Purchases not yet shown on the "You bought" screen: (pack, total bought in all).
static BOUGHT: Mutex<Vec<(i64, i64)>> = Mutex::new(Vec::new());
static COMPLETED_PURCHASES: Mutex<Vec<(String, bool, i64, i64, String)>> = Mutex::new(Vec::new());
static ACTIVE_PLAYER: Mutex<Option<String>> = Mutex::new(None);
static ACTIVE_BACKEND: Mutex<Option<crate::backend::Backend>> = Mutex::new(None);
static NATIVE_CHECKOUT: Mutex<Option<NativeCheckout>> = Mutex::new(None);

struct NativeCheckout {
    player: String,
    amount: i64,
    reference: String,
    token: String,
    created: std::time::Instant,
    response: Option<(bool, String)>,
    finished: bool,
}

fn checkout_token() -> Result<String, String> {
    let mut bytes = [0u8; 32];
    #[cfg(windows)]
    {
        #[link(name = "bcrypt")]
        unsafe extern "system" {
            fn BCryptGenRandom(algorithm: *mut std::ffi::c_void, bytes: *mut u8, length: u32, flags: u32) -> i32;
        }
        if unsafe { BCryptGenRandom(std::ptr::null_mut(), bytes.as_mut_ptr(), bytes.len() as u32, 2) } < 0 {
            return Err("Could not prepare a secure checkout session.".into());
        }
    }
    #[cfg(not(windows))]
    std::fs::File::open("/dev/urandom").and_then(|mut file| file.read_exact(&mut bytes))
        .map_err(|_| "Could not prepare a secure checkout session.".to_string())?;
    Ok(bytes.iter().map(|byte| format!("{byte:02x}")).collect())
}

pub fn set_player(username: &str) {
    *ACTIVE_PLAYER.lock().unwrap_or_else(|poisoned| poisoned.into_inner()) = Some(username.to_string());
}

pub fn set_backend(backend: Option<crate::backend::Backend>) {
    *ACTIVE_BACKEND.lock().unwrap_or_else(|poisoned| poisoned.into_inner()) = backend;
}

fn is_owner(name: &str) -> bool {
    let name = name.trim();
    if name.is_empty() {
        return false;
    }
    if name.eq_ignore_ascii_case("HitBoyXx23") {
        return true;
    }
    std::env::var("RETRORA_OWNER")
        .ok()
        .is_some_and(|owner| !owner.trim().is_empty() && name.eq_ignore_ascii_case(owner.trim()))
}

fn active_admin_player() -> Option<String> {
    if let Some(player) = ACTIVE_PLAYER
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
        .clone()
        .filter(|name| !name.trim().is_empty())
    {
        return Some(player);
    }
    let owner = crate::session::local_owner();
    if !owner.trim().is_empty() {
        return Some(owner);
    }
    if let Some(name) = ACTIVE_BACKEND
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
        .as_ref()
        .and_then(|backend| backend.username())
        .filter(|name| !name.trim().is_empty())
    {
        return Some(name.to_string());
    }
    if crate::session::offline_mode() {
        if let Some(name) = crate::auth::Secrets::load()
            .offline_username()
            .filter(|name| !name.trim().is_empty())
        {
            return Some(name.to_string());
        }
    }
    None
}

fn online_backend_for(player: &str) -> Result<crate::backend::Backend, String> {
    if let Some(backend) = ACTIVE_BACKEND
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
        .clone()
        .filter(|backend| backend.username().is_some_and(|username| username.eq_ignore_ascii_case(player)))
    {
        return Ok(backend);
    }
    let mut secrets = crate::auth::Secrets::load();
    let base = secrets.backend_url().to_string();
    crate::backend::Backend::connect(&base, &mut secrets)
}

fn credit_purchase(amount: i64, purchase_id: &str) -> Result<i64, String> {
    let player = ACTIVE_PLAYER.lock().unwrap_or_else(|poisoned| poisoned.into_inner()).clone()
        .ok_or("Start the game from the Retrora launcher before purchasing a pack.")?;
    if crate::session::uses_local_services() {
        let server = crate::session::server_exe().ok_or("The local server executable is missing.")?;
        let mut command = std::process::Command::new(server);
        command.args(["purchase-vbucks", &player, &amount.to_string(), purchase_id])
            .env("RETRORA_DATA", crate::auth::data_dir());
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            command.creation_flags(0x08000000);
        }
        let output = command.output().map_err(|error| format!("Could not update the local wallet: {error}"))?;
        if !output.status.success() {
            return Err(String::from_utf8_lossy(&output.stderr).trim().to_string());
        }
        return String::from_utf8_lossy(&output.stdout).trim().parse()
            .map_err(|_| "The local server did not confirm the wallet balance.".to_string());
    }
    let mut secrets = crate::auth::Secrets::load();
    let base = secrets.backend_url().to_string();
    let backend = crate::backend::Backend::connect(&base, &mut secrets)?;
    if !backend.username().is_some_and(|username| username.eq_ignore_ascii_case(&player)) {
        return Err(format!("Sign in as {player} in the launcher, then try again."));
    }
    backend.purchase_vbucks(amount, purchase_id)
}

/// Takes the purchases to announce, oldest first.
pub fn take_bought() -> Vec<(i64, i64)> {
    std::mem::take(&mut *BOUGHT.lock().unwrap_or_else(|p| p.into_inner()))
}

#[cfg(windows)]
#[link(name = "user32")]
unsafe extern "system" {
    fn FindWindowW(class: *const u16, title: *const u16) -> isize;
    fn PostMessageW(hwnd: isize, msg: u32, wparam: usize, lparam: isize) -> i32;
}

/// Closes the game's "waiting for Epic" purchase panel by sending Escape to the game window (the panel
/// would otherwise sit there; Retrora's own screen replaces it).
#[cfg(not(windows))]
pub fn close_game_panel() {}

#[cfg(windows)]
pub fn close_game_panel() {
    const WM_KEYDOWN: u32 = 0x0100;
    const WM_KEYUP: u32 = 0x0101;
    const VK_ESCAPE: usize = 0x1b;
    let class: Vec<u16> = "UnrealWindow".encode_utf16().chain(std::iter::once(0)).collect();
    unsafe {
        let hwnd = FindWindowW(class.as_ptr(), std::ptr::null());
        if hwnd != 0 {
            PostMessageW(hwnd, WM_KEYDOWN, VK_ESCAPE, 0x0001_0001);
            PostMessageW(hwnd, WM_KEYUP, VK_ESCAPE, 0xC001_0001u32 as isize);
        }
    }
}

/// The pack in a log line, e.g. `offer-vbucks-2800` -> 2800.
pub fn pack_in_line(line: &str) -> Option<i64> {
    let rest = line.split("Initiating purchase of offer=offer-vbucks-").nth(1)?;
    let digits: String = rest.chars().take_while(char::is_ascii_digit).collect();
    let amount: i64 = digits.parse().ok()?;
    crate::gameplay::is_vbucks_pack(amount).then_some(amount)
}

/// Every pack named in `text`, in order.
pub fn packs_in(text: &str) -> Vec<i64> {
    text.lines().filter_map(pack_in_line).collect()
}

fn log_path() -> Option<PathBuf> {
    let base = std::env::var_os("LOCALAPPDATA")?;
    Some(PathBuf::from(base).join("FortniteGame").join("Saved").join("Logs").join("FortniteGame.log"))
}

/// Takes what the watcher wants shown, oldest first.
pub fn take_messages() -> Vec<String> {
    std::mem::take(&mut *MESSAGES.lock().unwrap_or_else(|p| p.into_inner()))
}

/// Starts the watcher thread. It starts at the end of the current log, so purchases from an earlier
/// run are never counted again.
pub fn start() {
    static STARTED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
    if STARTED.swap(true, std::sync::atomic::Ordering::AcqRel) {
        return;
    }
    start_purchase_confirmation_server();
    let Some(path) = log_path() else { return };
    let _ = std::thread::Builder::new().name("purchase-watch".into()).spawn(move || {
        let mut position = std::fs::metadata(&path).map(|m| m.len()).unwrap_or(0);
        loop {
            std::thread::sleep(Duration::from_millis(1500));
            let Ok(mut file) = std::fs::File::open(&path) else { continue };
            let Ok(len) = file.metadata().map(|m| m.len()) else { continue };
            if len < position {
                position = 0;
            }
            if len == position || file.seek(SeekFrom::Start(position)).is_err() {
                continue;
            }
            let mut bytes = Vec::new();
            if file.take(len - position).read_to_end(&mut bytes).is_err() {
                continue;
            }
            // Only whole lines are consumed, so a line half written is read next time.
            let Some(end) = bytes.iter().rposition(|b| *b == b'\n') else { continue };
            position += end as u64 + 1;
            for line in String::from_utf8_lossy(&bytes[..=end]).lines() {
                let Some(amount) = pack_in_line(line) else { continue };
                if crate::gameplay::load().vbucks != crate::gameplay::VBucks::Shop {
                    MESSAGES.lock().unwrap_or_else(|p| p.into_inner()).push("Pick \"V-Bucks shop\" under Settings > V-Bucks to buy packs in the game.".into());
                    continue;
                }
                MESSAGES.lock().unwrap_or_else(|p| p.into_inner())
                    .push(format!("Opening checkout for {amount} V-Bucks."));
            }
        }
    });
}

/// The key that opens the in-game admin panel, as a Windows virtual-key code (the game's helper asks for it at `/admin/key`). Set at
/// admin.retrora.org and read from Retrora's API at most every five minutes; the last answer is kept in the data folder for when the
/// API cannot be reached, and Insert (0x2d) is the default (F8 until 2026-10-31; F2 is the game's floor piece). The saved answer
/// from before that date says F8 only because F8 was the default then, so it is not trusted over the new default: only a fresh
/// answer from the API can choose F8 now.
static ADMIN_KEY_CACHE: Mutex<Option<(std::time::Instant, u32)>> = Mutex::new(None);

fn local_admin_key_path() -> std::path::PathBuf {
    crate::auth::data_dir().join("admin-panel-key.txt")
}

pub fn saved_admin_key() -> Option<u32> {
    let vk = std::fs::read_to_string(local_admin_key_path()).ok()?.trim().parse().ok()?;
    ((1..0xff).contains(&vk) && vk != 0x71).then_some(vk)
}

pub fn set_admin_panel_key(vk: u32) -> Result<(), String> {
    if !(1..0xff).contains(&vk) || vk == 0x71 {
        return Err("Choose another key. F2 places a floor.".into());
    }
    std::fs::create_dir_all(crate::auth::data_dir()).map_err(|error| error.to_string())?;
    std::fs::write(local_admin_key_path(), vk.to_string()).map_err(|error| error.to_string())?;
    *ADMIN_KEY_CACHE.lock().unwrap_or_else(|poisoned| poisoned.into_inner()) = None;
    Ok(())
}

pub fn admin_key_name(vk: u32) -> String {
    match vk {
        0x2d => "Insert".into(),
        0x24 => "Home".into(),
        0x23 => "End".into(),
        0x2e => "Delete".into(),
        0x21 => "Page Up".into(),
        0x22 => "Page Down".into(),
        0x70..=0x7b => format!("F{}", vk - 0x70 + 1),
        _ => format!("key {vk}"),
    }
}

pub fn admin_panel_vk() -> u32 {
    if let Some(vk) = saved_admin_key() {
        return vk;
    }
    if let Some((at, vk)) = *ADMIN_KEY_CACHE.lock().unwrap_or_else(|p| p.into_inner()) {
        if at.elapsed() < Duration::from_secs(300) {
            return vk;
        }
    }
    let saved = crate::auth::data_dir().join("client-settings.json");
    let read = |text: &str| serde_json::from_str::<serde_json::Value>(text).ok().and_then(|doc| doc.get("admin_panel_vk")?.as_u64()).map(|vk| vk as u32).filter(|vk| (1..0xff).contains(vk));
    let base = crate::auth::Secrets::load().backend_url().trim_end_matches('/').to_string();
    let fetched = (!base.is_empty())
        .then(|| reqwest::blocking::Client::builder().timeout(Duration::from_secs(3)).build().ok())
        .flatten()
        .and_then(|client| client.get(format!("{base}/api/v1/game/client-settings")).send().ok())
        .filter(|response| response.status().is_success())
        .and_then(|response| response.text().ok())
        .filter(|text| read(text).is_some());
    if let Some(text) = &fetched {
        let _ = std::fs::write(&saved, text);
    }
    let saved_vk = std::fs::read_to_string(&saved).ok().as_deref().and_then(read).filter(|vk| *vk != 0x77);
    let vk = fetched.as_deref().and_then(read).or(saved_vk).unwrap_or(0x2d);
    *ADMIN_KEY_CACHE.lock().unwrap_or_else(|p| p.into_inner()) = Some((std::time::Instant::now(), vk));
    vk
}

/// Whose a Retrora sign-in (an access token from the account API) is, asked of that API (`GET /api/v1/me`).
fn central_username(token: &str) -> Option<String> {
    if token.is_empty() || token.len() > 4096 || token.chars().any(|c| c.is_whitespace() || c.is_control()) {
        return None;
    }
    let base = crate::auth::Secrets::load().backend_url().trim_end_matches('/').to_string();
    let base = if base.is_empty() { crate::auth::DEFAULT_BACKEND_URL.to_string() } else { base };
    let client = reqwest::blocking::Client::builder().timeout(Duration::from_secs(8)).build().ok()?;
    let reply = client.get(format!("{base}/api/v1/me")).bearer_auth(token).send().ok()?;
    if !reply.status().is_success() {
        return None;
    }
    let me: serde_json::Value = reply.json().ok()?;
    me["username"].as_str().map(str::to_string).filter(|n| !n.is_empty())
}

fn start_purchase_confirmation_server() {
    let _ = std::thread::Builder::new().name("purchase-confirmation".into()).spawn(|| {
        let Ok(listener) = std::net::TcpListener::bind(("127.0.0.1", 8457)) else { return };
        for incoming in listener.incoming() {
            let Ok(mut stream) = incoming else { continue };
            let _ = stream.set_read_timeout(Some(Duration::from_secs(5)));
            let mut request = [0u8; 4096];
            let Ok(length) = stream.read(&mut request) else { continue };
            let request = String::from_utf8_lossy(&request[..length]);
            let method = request.lines().next().and_then(|line| line.split_whitespace().next()).unwrap_or("");
            let target = request.lines().next().and_then(|line| line.split_whitespace().nth(1)).unwrap_or("/");
            let browser_request = request.lines().any(|line| {
                let line = line.to_ascii_lowercase();
                line.starts_with("origin:") || line.starts_with("referer:") || line.starts_with("sec-fetch-site: cross-site")
            });
            let local_panel = !request.lines().any(|line| {
                let lower = line.to_ascii_lowercase();
                lower.starts_with("origin:") || lower.starts_with("sec-fetch-site: cross-site")
                    || (lower.starts_with("referer:") && !lower.starts_with("referer: http://127.0.0.1:8457/admin"))
            });
            let result = if target == "/admin/key" {
                (true, admin_panel_vk().to_string())
            } else if target == "/central-verify" && method == "POST" && !browser_request {
                // This PC's match socket asks whose a Retrora sign-in is (an Xbox or web player joining through the relay).
                let body = request.split("\r\n\r\n").nth(1).unwrap_or("").trim().to_string();
                match central_username(&body) {
                    Some(name) => (true, name),
                    None => (false, String::new()),
                }
            } else if target.starts_with("/admin") {
                serve_admin_panel(target, local_panel)
            } else if target.starts_with("/checkout") {
                let local_host = request.lines().any(|line| ["host: 127.0.0.1", "host: 127.0.0.1:8457", "host: localhost:8457"].contains(&line.to_ascii_lowercase().as_str()));
                if local_host { serve_native_checkout(target, method, !browser_request) }
                else { confirmation_page(false, 0, 0, "Open checkout from the game.") }
            } else {
                serve_purchase_confirmation(target, !browser_request)
            };
            let status = if result.0 { "200 OK" } else { "400 Bad Request" };
            let credited = result.0 && (target.starts_with("/checkout/confirm") || target.starts_with("/purchase?") || target.starts_with("/confirmation?"));
            let marker = if credited { "X-Retrora-Credited: true\r\n" } else { "X-Retrora-Credited: false\r\n" };
            let response = format!(
                "HTTP/1.1 {status}\r\nContent-Type: text/html; charset=utf-8\r\n{marker}Cache-Control: no-store\r\nX-Frame-Options: DENY\r\nConnection: close\r\nContent-Length: {}\r\n\r\n{}",
                result.1.len(), result.1
            );
            use std::io::Write;
            let _ = stream.write_all(response.as_bytes());
        }
    });
}

fn begin_native_checkout(amount: i64, reference: &str, trusted_client: bool) -> Result<(), String> {
    if !trusted_client || !crate::gameplay::is_vbucks_pack(amount) || reference.is_empty() || reference.len() > 96
        || !reference.bytes().all(|byte| byte.is_ascii_alphanumeric() || byte == b'-' || byte == b'_')
    {
        return Err("Start a valid purchase from the in-game Store.".into());
    }
    let player = ACTIVE_PLAYER.lock().unwrap_or_else(|poisoned| poisoned.into_inner()).clone()
        .ok_or("Start the game from the Retrora launcher first.")?;
    let token = checkout_token()?;
    *NATIVE_CHECKOUT.lock().unwrap_or_else(|poisoned| poisoned.into_inner()) = Some(NativeCheckout {
        player, amount, reference: reference.into(), token, created: std::time::Instant::now(), response: None, finished: false,
    });
    Ok(())
}

fn serve_native_checkout(target: &str, method: &str, trusted_client: bool) -> (bool, String) {
    serve_native_checkout_with(target, method, trusted_client, credit_purchase, finish_native_purchase)
}

fn serve_native_checkout_with(target: &str, method: &str, trusted_client: bool,
    mut credit: impl FnMut(i64, &str) -> Result<i64, String>, mut finish: impl FnMut(bool, bool)) -> (bool, String) {
    let route = target.split('?').next().unwrap_or("");
    let query: std::collections::HashMap<&str, &str> = target.split_once('?').map(|(_, query)| query).unwrap_or("")
        .split('&').filter_map(|part| part.split_once('=')).collect();
    let result = (|| -> Result<(bool, String), String> {
        if route == "/checkout/begin" && method == "GET" {
            let amount = query.get("pack").and_then(|amount| amount.parse().ok()).unwrap_or(0);
            begin_native_checkout(amount, query.get("id").copied().unwrap_or(""), trusted_client)?;
            return Ok((true, "ok".into()));
        }
        if route == "/checkout" && method == "GET" {
            let needs_begin = NATIVE_CHECKOUT.lock().unwrap_or_else(|poisoned| poisoned.into_inner()).is_none();
            if needs_begin {
                if let Some(amount) = query.get("offers").and_then(|offer| offer.strip_prefix("offer-vbucks-")).and_then(|digits| digits.parse::<i64>().ok()) {
                    let reference = format!("web-{}-{}", amount, std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_millis()).unwrap_or(0));
                    let _ = begin_native_checkout(amount, &reference, trusted_client);
                }
            }
        }
        let mut pending = NATIVE_CHECKOUT.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
        let checkout = pending.as_mut().ok_or("No purchase is waiting. Return to the Store and select a pack.")?;
        let player = ACTIVE_PLAYER.lock().unwrap_or_else(|poisoned| poisoned.into_inner()).clone();
        if player.as_deref() != Some(checkout.player.as_str()) || checkout.created.elapsed() > Duration::from_secs(600) {
            return Err("This checkout session expired. Return to the Store and try again.".into());
        }
        if route == "/checkout" && method == "GET" {
            if let Some(offer) = query.get("offers") {
                if *offer != format!("offer-vbucks-{}", checkout.amount) {
                    return Err("This checkout does not match the selected pack.".into());
                }
            }
            return Ok((true, crate::purchase_confirmation::processing(checkout.amount, &format!("/checkout/confirm?token={}", checkout.token))));
        }
        if method != "POST" || query.get("token").copied() != Some(checkout.token.as_str()) {
            return Err("This checkout could not be verified.".into());
        }
        if route == "/checkout/confirm" {
            if let Some(response) = &checkout.response {
                return Ok(response.clone());
            }
            let result = credit(checkout.amount, &checkout.reference);
            let (success, message) = match result { Ok(_) => (true, String::new()), Err(error) => (false, error) };
            let response = (success, crate::purchase_confirmation::receipt(success, checkout.amount, &message,
                &format!("RTR-{}", checkout.reference.to_ascii_uppercase()), Some(&format!("/checkout/finish?token={}", checkout.token))));
            checkout.response = Some(response.clone());
            return Ok(response);
        }
        if route == "/checkout/finish" {
            if !checkout.finished {
                checkout.finished = true;
                let credited = checkout.response.as_ref().is_some_and(|response| response.0);
                finish(query.get("close").copied() != Some("0"), credited);
            }
            return Ok((true, "ok".into()));
        }
        Err("This checkout link is invalid.".into())
    })();
    result.unwrap_or_else(|error| confirmation_page(false, 0, 0, &error))
}

#[cfg(windows)]
fn finish_native_purchase(close: bool, refresh: bool) {
    if close { close_game_panel(); }
    if refresh {
        let class: Vec<u16> = "UnrealWindow".encode_utf16().chain(std::iter::once(0)).collect();
        unsafe {
            let window = FindWindowW(class.as_ptr(), std::ptr::null());
            if window != 0 { PostMessageW(window, 0x8021, 0x52545241, 0); }
        }
    }
}

#[cfg(not(windows))]
fn finish_native_purchase(_close: bool, _refresh: bool) {}

fn serve_admin_panel(target: &str, trusted_client: bool) -> (bool, String) {
    let result = (|| -> Result<String, String> {
        if !trusted_client {
            return Err("untrusted request (Open the admin panel with its key in the game — Insert unless changed).".into());
        }
        let player = active_admin_player()
            .ok_or("no active player (start the game from the Retrora launcher first).")?;
        let is_owner = is_owner(&player);
        if crate::session::uses_local_services() {
            if !crate::session::local_players_may_open_panel() && !is_owner {
                let server = crate::session::server_exe().ok_or("The local server executable is missing.")?;
                let mut command = std::process::Command::new(server);
                command.args(["is-admin", &player]).env("RETRORA_DATA", crate::auth::data_dir());
                let local_owner = crate::session::local_owner();
                if !local_owner.is_empty() {
                    command.env("RETRORA_OWNER", local_owner);
                }
                #[cfg(windows)]
                {
                    use std::os::windows::process::CommandExt;
                    command.creation_flags(0x0800_0000);
                }
                let role = command.output().map_err(|error| format!("local is-admin failed to run: {error}"))?;
                let stdout = String::from_utf8_lossy(&role.stdout).trim().to_string();
                let stderr = String::from_utf8_lossy(&role.stderr).trim().to_string();
                if !role.status.success() || stdout != "yes" {
                    return Err(format!(
                        "local is-admin denied '{player}' (status={}, stdout='{stdout}', stderr='{stderr}')",
                        role.status
                    ));
                }
            }
            if target == "/admin/am-i" {
                return Ok("yes".into());
            }
            let port = std::env::var("RETRORA_GS_CONTROL").ok().and_then(|value| value.parse::<u16>().ok()).unwrap_or(7778);
            let helios_port: u16 = 8462;
            let client = reqwest::blocking::Client::builder().timeout(Duration::from_secs(3)).no_proxy().build().map_err(|error| error.to_string())?;
            let probe = |p: u16| {
                client.get(format!("http://127.0.0.1:{p}/admin/am-i")).send().and_then(|response| response.text()).is_ok_and(|text| text.trim() == "yes")
            };
            let active_port = if probe(port) {
                Some(port)
            } else if probe(helios_port) {
                Some(helios_port)
            } else {
                None
            };
            // In a match the match server's own panel (or the 28.01 helper bridge on 8462); between matches this page.
            if target == "/admin" {
                if let Some(p) = active_port {
                    if let Ok(page) = client.get(format!("http://127.0.0.1:{p}/admin")).send().and_then(|response| response.text()) {
                        return Ok(page);
                    }
                }
                return Ok(admin_panel_page("Join a match to use these actions."));
            }
            let Some(p) = active_port else {
                return Err("This player cannot use the admin panel. Join a match with an admin account.".into());
            };
            if target != "/admin" && !target.starts_with("/admin/do?") {
                return Err("This admin link is invalid.".into());
            }
            return client.get(format!("http://127.0.0.1:{p}{target}")).send().and_then(|response| response.text()).map_err(|error| error.to_string());
        }
        if target == "/admin/am-i" && is_owner {
            return Ok("yes".into());
        }
        let backend = match online_backend_for(&player) {
            Ok(backend) => Some(backend),
            Err(error) if is_owner => {
                crate::applog::info("admin", format!("admin panel continuing for owner '{player}' without backend session: {error}"));
                None
            }
            Err(error) => return Err(format!("could not connect to backend for '{player}': {error}")),
        };
        if !is_owner {
            let Some(backend) = backend.as_ref() else {
                return Err(format!("no backend session for '{player}'"));
            };
            let signed_in = backend.username().unwrap_or("");
            if !signed_in.eq_ignore_ascii_case(&player) {
                return Err(format!("backend signed in as '{signed_in}', does not match active player '{player}'"));
            }
            let native_allowed = backend.native_admin(None);
            let me_admin = backend.is_admin();
            let allowed = native_allowed.as_ref().copied().unwrap_or(false)
                || me_admin.as_ref().copied().unwrap_or(false);
            if !allowed {
                return Err(format!(
                    "server denied admin for '{player}' (native_admin={native_allowed:?}, is_admin={me_admin:?})"
                ));
            }
        }
        if target == "/admin/am-i" {
            return Ok("yes".into());
        }
        let helios_client = reqwest::blocking::Client::builder().timeout(Duration::from_secs(2)).no_proxy().build().ok();
        let message = if target.starts_with("/admin/do?") {
            let mut applied_local = false;
            if let Some(client) = &helios_client {
                if let Ok(resp) = client.get(format!("http://127.0.0.1:8462{target}")).send() {
                    if resp.status().is_success() {
                        applied_local = true;
                        if let Ok(page) = resp.text() {
                            return Ok(page);
                        }
                    }
                }
            }
            let remote_ok = backend.as_ref().and_then(|b| b.native_admin(Some(target)).ok()).unwrap_or(false);
            if !applied_local && !remote_ok {
                return Err("The admin action was not accepted.".into());
            }
            "Action queued for your active match."
        } else if target == "/admin" {
            if let Some(client) = &helios_client {
                if let Ok(resp) = client.get("http://127.0.0.1:8462/admin").send() {
                    if resp.status().is_success() {
                        if let Ok(page) = resp.text() {
                            return Ok(page);
                        }
                    }
                }
            }
            "Changes apply to your active match."
        } else {
            return Err("This admin link is invalid.".into());
        };
        Ok(admin_panel_page(message))
    })();
    match result {
        Ok(page) => (true, page),
        Err(reason) if target == "/admin/am-i" => {
            crate::applog::warn("admin", format!("127.0.0.1:8457/admin/am-i returned no: {reason}"));
            (true, "no".into())
        }
        Err(message) => {
            crate::applog::warn("admin", format!("127.0.0.1:8457{target} refused: {message}"));
            (false, admin_panel_page(&message))
        }
    }
}

fn admin_panel_page(message: &str) -> String {
    let message = message.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;").replace('"', "&quot;");
    let mut page = format!("<!doctype html><html><head><meta http-equiv='X-UA-Compatible' content='IE=edge'><title>Retrora admin</title><style>body{{margin:0;padding:20px;background:#10131c;color:white;font:15px Arial}}a{{display:block;padding:12px;margin:8px 0;color:white;background:#29344c;text-decoration:none}}h1{{font-size:24px}}p{{line-height:1.5}}</style></head><body><h1>Retrora admin</h1><p>{message}</p>");
    for (action, label) in [("fly", "Toggle flight"), ("ghost", "Toggle collision"), ("ammo", "Toggle infinite ammo"), ("build", "Toggle free building"), ("cooldown", "Toggle cooldowns"), ("god", "Toggle god mode"), ("heal", "Restore health"), ("give&w=rifle", "Give assault rifle"), ("give&w=shotgun", "Give shotgun"), ("give&w=pistol", "Give pistol"), ("win", "Win bot match")] {
        page.push_str(&format!("<a href='/admin/do?a={action}'>{label}</a>"));
    }
    page.push_str("<a href='about:blank#close'>Back to the game</a><p>The admin key or Esc closes this panel.</p></body></html>");
    page
}

fn serve_purchase_confirmation(target: &str, trusted_client: bool) -> (bool, String) {
    let route = target.split('?').next().unwrap_or_default();
    let Some(query) = target.split_once('?').map(|(_, query)| query) else {
        return confirmation_page(false, 0, 0, "This purchase link is invalid.");
    };
    let values: std::collections::HashMap<&str, &str> = query
        .split('&')
        .filter_map(|part| part.split_once('='))
        .collect();
    let amount = values.get("pack").and_then(|value| value.parse::<i64>().ok()).unwrap_or(0);
    let purchase_id = values.get("id").copied().unwrap_or("");
    if !crate::gameplay::is_vbucks_pack(amount)
        || purchase_id.is_empty()
        || purchase_id.len() > 96
        || !purchase_id.bytes().all(|byte| byte.is_ascii_alphanumeric() || byte == b'-' || byte == b'_')
    {
        return confirmation_page(false, amount, 0, "This V-Bucks pack could not be verified.");
    }
    if route == "/confirmation" {
        let completed = COMPLETED_PURCHASES.lock().unwrap_or_else(|p| p.into_inner());
        return completed
            .iter()
            .find(|(id, _, stored_amount, _, _)| id == purchase_id && *stored_amount == amount)
            .map(|(_, success, stored_amount, balance, message)| confirmation_page(*success, *stored_amount, *balance, message))
            .unwrap_or_else(|| confirmation_page(false, amount, 0, "This purchase confirmation has expired. Try again from the Store."));
    }
    if route != "/purchase" || !trusted_client {
        return confirmation_page(false, amount, 0, "Open the Store in the game to confirm this purchase.");
    }
    let result = credit_purchase(amount, purchase_id);
    let (success, balance, message) = match result {
        Ok(balance) => (true, balance, "Your account wallet has been updated.".to_string()),
        Err(error) => (false, 0, error),
    };
    let mut completed = COMPLETED_PURCHASES.lock().unwrap_or_else(|p| p.into_inner());
    completed.retain(|(id, _, _, _, _)| id != purchase_id);
    if completed.len() >= 64 {
        completed.remove(0);
    }
    completed.push((purchase_id.to_string(), success, amount, balance, message.clone()));
    confirmation_page(success, amount, balance, &message)
}

fn confirmation_page(success: bool, amount: i64, _balance: i64, message: &str) -> (bool, String) {
    (success, crate::purchase_confirmation::page(success, amount, message))
}

#[cfg(test)]
mod tests {
    use super::*;

    static TEST_PLAYER_LOCK: Mutex<()> = Mutex::new(());

    #[test]
    fn native_checkout_requires_an_intent_and_credits_each_purchase_once() {
        let _guard = TEST_PLAYER_LOCK.lock().unwrap_or_else(|p| p.into_inner());
        use std::cell::{Cell, RefCell};
        let credits = Cell::new(0);
        let finishes = RefCell::new(Vec::new());
        let request = |target: &str, method: &str, trusted| serve_native_checkout_with(target, method, trusted,
            |amount, reference| {
                assert_eq!(amount, 1000);
                assert_eq!(reference, "native-checkout-test");
                credits.set(credits.get() + 1);
                Ok(1000)
            }, |close, refresh| finishes.borrow_mut().push((close, refresh)));
        *NATIVE_CHECKOUT.lock().unwrap() = None;
        set_player("SyntheticCheckoutPlayer");
        assert!(!request("/checkout", "GET", true).0);
        assert!(!request("/checkout/begin?pack=1000&id=native-checkout-test", "GET", false).0);
        assert!(request("/checkout/begin?pack=1000&id=native-checkout-test", "GET", true).0);
        let token = NATIVE_CHECKOUT.lock().unwrap().as_ref().unwrap().token.clone();
        let page = request("/checkout?offers=offer-vbucks-1000", "GET", false);
        assert!(page.0 && page.1.contains("Processing your purchase"));
        assert_eq!(credits.get(), 0);
        assert!(!request("/checkout?offers=offer-vbucks-2800", "GET", false).0);
        assert!(!request("/checkout/confirm?token=wrong", "POST", false).0);
        let confirm = format!("/checkout/confirm?token={token}");
        assert!(!request(&confirm, "GET", false).0);
        set_player("AnotherSyntheticPlayer");
        assert!(!request(&confirm, "POST", false).0);
        set_player("SyntheticCheckoutPlayer");
        let receipt = request(&confirm, "POST", false);
        assert!(receipt.0 && receipt.1.contains("You have purchased"));
        assert!(receipt.1.contains("Invoice ID"));
        assert!(!receipt.1.contains("Payment ID"));
        assert!(!receipt.1.contains("Delivery") && !receipt.1.contains("No charge"));
        assert_eq!(request(&confirm, "POST", false), receipt);
        assert_eq!(credits.get(), 1);
        assert!(finishes.borrow().is_empty());
        let finish = format!("/checkout/finish?token={token}&close=1");
        assert!(request(&finish, "POST", false).0);
        assert!(request(&finish, "POST", false).0);
        assert_eq!(*finishes.borrow(), vec![(true, true)]);
        if let Some(path) = std::env::var_os("RETRORA_TEST_RECEIPT_DIR") {
            let path = PathBuf::from(path);
            std::fs::create_dir_all(&path).unwrap();
            std::fs::write(path.join("confirmation.html"), &receipt.1).unwrap();
            std::fs::write(path.join("processing.html"), &page.1).unwrap();
        }
        *NATIVE_CHECKOUT.lock().unwrap() = None;
        *ACTIVE_PLAYER.lock().unwrap() = None;
    }

    #[test]
    fn admin_panel_refuses_foreign_requests_and_escapes_errors() {
        assert_eq!(serve_admin_panel("/admin/am-i", false), (true, "no".to_string()));
        assert!(!serve_admin_panel("/admin/do?a=god", false).0);
        let page = admin_panel_page("<script>bad</script>");
        assert!(!page.contains("<script>"));
        assert!(page.contains("&lt;script&gt;bad&lt;/script&gt;"));
    }

    #[test]
    fn admin_am_i_allows_owner_case_insensitively() {
        let _guard = TEST_PLAYER_LOCK.lock().unwrap_or_else(|p| p.into_inner());
        let prev_mode = crate::host_patch::server_mode();
        for name in ["HitBoyXx23", "hitboyxx23", "HITBOYXX23"] {
            set_player(name);
            crate::host_patch::set_server_mode(crate::host_patch::ServerMode::Online);
            assert_eq!(serve_admin_panel("/admin/am-i", true), (true, "yes".to_string()));
            crate::host_patch::set_server_mode(crate::host_patch::ServerMode::Offline);
            assert_eq!(serve_admin_panel("/admin/am-i", true), (true, "yes".to_string()));
        }
        crate::host_patch::set_server_mode(prev_mode);
        *ACTIVE_PLAYER.lock().unwrap() = None;
    }

    #[test]
    fn confirmation_links_cannot_credit_an_unverified_purchase() {
        for target in ["/confirmation?pack=1000&id=missing", "/purchase?pack=1000&id=browser", "/purchase?pack=999999&id=invalid"] {
            let (success, page) = serve_purchase_confirmation(target, false);
            assert!(!success);
            assert!(page.contains("PURCHASE NOT COMPLETED"));
            assert!(!page.contains("V-BUCKS ADDED"));
        }
    }

    #[test]
    fn confirmation_errors_escape_backend_text() {
        let (success, page) = confirmation_page(false, 1000, 0, "<script>alert('bad')</script>");
        assert!(!success);
        assert!(!page.contains("<script>"));
        assert!(page.contains("&lt;script&gt;"));
        assert!(page.contains("about:blank#close"));
    }

    #[test]
    fn a_purchase_line_names_its_pack() {
        let line = "[2026.10.03-15.39.22:050][287]LogCatalogHelper: Initiating purchase of offer=offer-vbucks-2800 from appStore=EpicPurchasingService";
        assert_eq!(pack_in_line(line), Some(2800));
        assert_eq!(pack_in_line("LogCatalogHelper: Failed purchase from appStore=EpicPurchasingService: UserCancelled"), None);
        assert_eq!(pack_in_line("Initiating purchase of offer=offer-vbucks-999999 from appStore=X"), None, "not a pack we list");
        assert_eq!(pack_in_line("Initiating purchase of offer=offer-ranger from appStore=X"), None);
    }

    #[test]
    fn several_lines_give_several_packs_in_order() {
        let text = "a\nInitiating purchase of offer=offer-vbucks-1000 from x\nb\nInitiating purchase of offer=offer-vbucks-13500 from x\n";
        assert_eq!(packs_in(text), vec![1000, 13500]);
    }
}
