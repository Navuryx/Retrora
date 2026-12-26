//! In-game "Retrora Settings" tab overlay & tweaks (toggleable from the Retrora launcher).
//!
//! Works across both legacy (1.8.1) and modern (28.01) Windows builds without touching UE's
//! internal UFortSettingRegistry assets:
//! - Optional 0-input-delay / low-latency OS tweaks (`timeBeginPeriod(1)`, `HIGH_PRIORITY_CLASS`).
//! - Live Ping / ms HUD badge anchored to the Fortnite game window (real TCP RTT).
//! - "Retrora Settings" tab pill + F10 native Win32 panel with Simple Edit, Simple Build,
//!   Stretched Resolution, Zero Input Delay, Show Ping/ms, and Max FPS controls persisted back
//!   to `%APPDATA%\Retrora\retrora-settings.json`.

use std::net::{TcpStream, ToSocketAddrs};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicI64, AtomicIsize, AtomicU32, Ordering};
use std::time::{Duration, Instant};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Settings {
    enabled: bool,
    simple_edit: bool,
    simple_build: bool,
    stretched_res: bool,
    stretched_width: u32,
    stretched_height: u32,
    zero_latency: bool,
    show_ping: bool,
    max_fps: u32,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            enabled: false,
            simple_edit: false,
            simple_build: false,
            stretched_res: false,
            stretched_width: 1440,
            stretched_height: 1080,
            zero_latency: true,
            show_ping: true,
            max_fps: 0,
        }
    }
}

static STARTED: AtomicBool = AtomicBool::new(false);
static PANEL_OPEN: AtomicBool = AtomicBool::new(false);
static PING_MS: AtomicI64 = AtomicI64::new(-1);
static GAME_HWND: AtomicIsize = AtomicIsize::new(0);
static PANEL_HWND: AtomicIsize = AtomicIsize::new(0);
static PILL_HWND: AtomicIsize = AtomicIsize::new(0);
static HUD_HWND: AtomicIsize = AtomicIsize::new(0);

static OPT_SIMPLE_EDIT: AtomicBool = AtomicBool::new(false);
static OPT_SIMPLE_BUILD: AtomicBool = AtomicBool::new(false);
static OPT_STRETCHED: AtomicBool = AtomicBool::new(false);
static OPT_STRETCH_W: AtomicU32 = AtomicU32::new(1440);
static OPT_STRETCH_H: AtomicU32 = AtomicU32::new(1080);
static OPT_ZERO_LATENCY: AtomicBool = AtomicBool::new(true);
static OPT_SHOW_PING: AtomicBool = AtomicBool::new(true);
static OPT_MAX_FPS: AtomicU32 = AtomicU32::new(0);

const ID_SIMPLE_EDIT: usize = 2001;
const ID_SIMPLE_BUILD: usize = 2002;
const ID_STRETCHED: usize = 2003;
const ID_ZERO_LATENCY: usize = 2004;
const ID_SHOW_PING: usize = 2005;
const ID_PRESET_1440: usize = 2010;
const ID_PRESET_1600: usize = 2011;
const ID_PRESET_1280: usize = 2012;
const ID_PRESET_1920: usize = 2013;
const ID_CLOSE: usize = 2099;

const WM_COMMAND: u32 = 0x0111;
const WM_TIMER: u32 = 0x0113;
const WM_PAINT: u32 = 0x000F;
const WM_DESTROY: u32 = 0x0002;
const WM_LBUTTONDOWN: u32 = 0x0201;
const WM_ERASEBKGND: u32 = 0x0014;
const WS_POPUP: u32 = 0x8000_0000;
const WS_CHILD: u32 = 0x4000_0000;
const WS_VISIBLE: u32 = 0x1000_0000;
const WS_BORDER: u32 = 0x0080_0000;
const BS_AUTOCHECKBOX: u32 = 0x0003;
const WS_EX_TOPMOST: u32 = 0x0000_0008;
const WS_EX_TOOLWINDOW: u32 = 0x0000_0080;
const WS_EX_LAYERED: u32 = 0x0008_0000;
const WS_EX_TRANSPARENT: u32 = 0x0000_0020;
const WS_EX_NOACTIVATE: u32 = 0x0800_0000;
const SW_HIDE: i32 = 0;
const SW_SHOWNOACTIVATE: i32 = 4;
const SWP_NOACTIVATE: u32 = 0x0010;
const SWP_SHOWWINDOW: u32 = 0x0040;
const BM_GETCHECK: u32 = 0x00F0;
const BM_SETCHECK: u32 = 0x00F1;
const BST_CHECKED: usize = 1;
const HIGH_PRIORITY_CLASS: u32 = 0x0000_0080;
const VK_F10: i32 = 0x79;
const VK_LBUTTON: u8 = 0x01;
const KEYEVENTF_KEYUP: u32 = 0x0002;
const LWA_ALPHA: u32 = 0x02;
const TRANSPARENT_BK: i32 = 1;
const DT_LEFT: u32 = 0x0000;
const DT_CENTER: u32 = 0x0001;
const DT_VCENTER: u32 = 0x0004;
const DT_SINGLELINE: u32 = 0x0020;

#[repr(C)]
struct PaintStruct {
    hdc: isize,
    f_erase: i32,
    rc_paint: [i32; 4],
    f_restore: i32,
    f_inc_update: i32,
    rgb_reserved: [u8; 32],
}

#[repr(C)]
struct Rect {
    left: i32,
    top: i32,
    right: i32,
    bottom: i32,
}

#[link(name = "winmm")]
unsafe extern "system" {
    fn timeBeginPeriod(period: u32) -> u32;
}

#[link(name = "kernel32")]
unsafe extern "system" {
    fn SetPriorityClass(process: isize, priority_class: u32) -> i32;
}

#[link(name = "gdi32")]
unsafe extern "system" {
    fn CreateSolidBrush(color: u32) -> isize;
    fn DeleteObject(object: isize) -> i32;
    fn SetTextColor(hdc: isize, color: u32) -> u32;
    fn SetBkMode(hdc: isize, mode: i32) -> i32;
    fn CreateFontW(h: i32, w: i32, esc: i32, ori: i32, weight: i32, italic: u32, underline: u32, strike: u32, charset: u32, out_prec: u32, clip_prec: u32, quality: u32, pitch: u32, face: *const u16) -> isize;
    fn SelectObject(hdc: isize, obj: isize) -> isize;
}

#[link(name = "user32")]
unsafe extern "system" {
    fn BeginPaint(hwnd: isize, ps: *mut PaintStruct) -> isize;
    fn EndPaint(hwnd: isize, ps: *const PaintStruct) -> i32;
    fn DrawTextW(hdc: isize, text: *const u16, count: i32, rect: *mut Rect, format: u32) -> i32;
    fn InvalidateRect(hwnd: isize, rect: *const Rect, erase: i32) -> i32;
    fn GetWindowRect(hwnd: isize, rect: *mut Rect) -> i32;
    fn IsWindowVisible(hwnd: isize) -> i32;
    fn IsWindow(hwnd: isize) -> i32;
    fn GetWindowTextW(hwnd: isize, buf: *mut u16, max: i32) -> i32;
    fn GetWindowThreadProcessId(hwnd: isize, pid: *mut u32) -> u32;
    fn EnumWindows(callback: extern "system" fn(isize, isize) -> i32, lparam: isize) -> i32;
    fn SetLayeredWindowAttributes(hwnd: isize, key: u32, alpha: u8, flags: u32) -> i32;
    fn SendMessageW(hwnd: isize, msg: u32, w: usize, l: isize) -> isize;
    fn GetDlgItem(hwnd: isize, id: i32) -> isize;
    fn mouse_event(flags: u32, dx: u32, dy: u32, data: u32, extra: usize);
}

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

fn rgb(r: u8, g: u8, b: u8) -> u32 {
    (r as u32) | ((g as u32) << 8) | ((b as u32) << 16)
}

fn settings_path() -> PathBuf {
    if let Ok(p) = std::env::var("RETRORA_SETTINGS_FILE") {
        let trimmed = p.trim();
        if !trimmed.is_empty() {
            return PathBuf::from(trimmed);
        }
    }
    if let Ok(appdata) = std::env::var("APPDATA") {
        return PathBuf::from(appdata).join("Retrora").join("retrora-settings.json");
    }
    super::own_dir().join("retrora-settings.json")
}

fn json_bool(text: &str, key: &str) -> Option<bool> {
    let needle = format!("\"{key}\"");
    let pos = text.find(&needle)?;
    let rest = text[pos + needle.len()..].trim_start().strip_prefix(':')?.trim_start();
    if rest.starts_with("true") {
        Some(true)
    } else if rest.starts_with("false") {
        Some(false)
    } else {
        None
    }
}

fn json_u32(text: &str, key: &str) -> Option<u32> {
    let needle = format!("\"{key}\"");
    let pos = text.find(&needle)?;
    let rest = text[pos + needle.len()..].trim_start().strip_prefix(':')?.trim_start();
    let digits: String = rest.chars().take_while(|c| c.is_ascii_digit()).collect();
    digits.parse().ok()
}

fn parse_settings(text: &str) -> Settings {
    let mut s = Settings::default();
    if let Some(b) = json_bool(text, "enabled") { s.enabled = b; }
    if let Some(b) = json_bool(text, "simple_edit") { s.simple_edit = b; }
    if let Some(b) = json_bool(text, "simple_build") { s.simple_build = b; }
    if let Some(b) = json_bool(text, "stretched_res") { s.stretched_res = b; }
    if let Some(n) = json_u32(text, "stretched_width") { s.stretched_width = n.clamp(640, 7680); }
    if let Some(n) = json_u32(text, "stretched_height") { s.stretched_height = n.clamp(480, 4320); }
    if let Some(b) = json_bool(text, "zero_latency") { s.zero_latency = b; }
    if let Some(b) = json_bool(text, "show_ping") { s.show_ping = b; }
    if let Some(n) = json_u32(text, "max_fps") { s.max_fps = n.min(1000); }
    s
}

fn load_settings() -> Settings {
    std::fs::read_to_string(settings_path())
        .ok()
        .map(|t| parse_settings(&t))
        .unwrap_or_default()
}

fn current_settings() -> Settings {
    Settings {
        enabled: true,
        simple_edit: OPT_SIMPLE_EDIT.load(Ordering::Relaxed),
        simple_build: OPT_SIMPLE_BUILD.load(Ordering::Relaxed),
        stretched_res: OPT_STRETCHED.load(Ordering::Relaxed),
        stretched_width: OPT_STRETCH_W.load(Ordering::Relaxed),
        stretched_height: OPT_STRETCH_H.load(Ordering::Relaxed),
        zero_latency: OPT_ZERO_LATENCY.load(Ordering::Relaxed),
        show_ping: OPT_SHOW_PING.load(Ordering::Relaxed),
        max_fps: OPT_MAX_FPS.load(Ordering::Relaxed),
    }
}

fn store_settings(s: Settings) {
    OPT_SIMPLE_EDIT.store(s.simple_edit, Ordering::Relaxed);
    OPT_SIMPLE_BUILD.store(s.simple_build, Ordering::Relaxed);
    OPT_STRETCHED.store(s.stretched_res, Ordering::Relaxed);
    OPT_STRETCH_W.store(s.stretched_width, Ordering::Relaxed);
    OPT_STRETCH_H.store(s.stretched_height, Ordering::Relaxed);
    OPT_ZERO_LATENCY.store(s.zero_latency, Ordering::Relaxed);
    OPT_SHOW_PING.store(s.show_ping, Ordering::Relaxed);
    OPT_MAX_FPS.store(s.max_fps, Ordering::Relaxed);
}

fn save_settings(s: Settings) {
    let path = settings_path();
    if let Some(parent) = path.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    let json = format!(
        "{{\"enabled\":{},\"simple_edit\":{},\"simple_build\":{},\"stretched_res\":{},\"stretched_width\":{},\"stretched_height\":{},\"zero_latency\":{},\"show_ping\":{},\"max_fps\":{}}}",
        s.enabled, s.simple_edit, s.simple_build, s.stretched_res,
        s.stretched_width, s.stretched_height, s.zero_latency, s.show_ping, s.max_fps
    );
    let _ = std::fs::write(&path, json);
    apply_game_user_settings_ini(s);
}

fn set_ini_kv(text: &str, key: &str, value: &str) -> String {
    let mut lines: Vec<String> = text.lines().map(|l| l.to_string()).collect();
    let prefix = format!("{key}=");
    let mut found = false;
    for line in &mut lines {
        if line.trim_start().starts_with(&prefix) {
            *line = format!("{key}={value}");
            found = true;
            break;
        }
    }
    if !found {
        let section = "[/Script/FortniteGame.FortGameUserSettings]";
        if let Some(idx) = lines.iter().position(|l| l.trim().eq_ignore_ascii_case(section)) {
            lines.insert(idx + 1, format!("{key}={value}"));
        } else {
            if !lines.is_empty() && !lines.last().unwrap().is_empty() {
                lines.push(String::new());
            }
            lines.push(section.to_string());
            lines.push(format!("{key}={value}"));
        }
    }
    let mut out = lines.join("\r\n");
    out.push_str("\r\n");
    out
}

fn apply_game_user_settings_ini(s: Settings) {
    let Ok(local) = std::env::var("LOCALAPPDATA") else { return };
    let path = PathBuf::from(local).join("FortniteGame/Saved/Config/WindowsClient/GameUserSettings.ini");
    let mut text = std::fs::read_to_string(&path).unwrap_or_default();
    if s.stretched_res {
        let w = s.stretched_width.to_string();
        let h = s.stretched_height.to_string();
        text = set_ini_kv(&text, "ResolutionSizeX", &w);
        text = set_ini_kv(&text, "ResolutionSizeY", &h);
        text = set_ini_kv(&text, "LastUserConfirmedResolutionSizeX", &w);
        text = set_ini_kv(&text, "LastUserConfirmedResolutionSizeY", &h);
    }
    if s.zero_latency {
        text = set_ini_kv(&text, "bUseVSync", "False");
        text = set_ini_kv(&text, "bDisableMouseAcceleration", "True");
    }
    text = set_ini_kv(&text, "bShowFPS", if s.show_ping { "True" } else { "False" });
    if s.max_fps > 0 {
        text = set_ini_kv(&text, "FrameRateLimit", &format!("{:.6}", s.max_fps as f32));
    }
    if let Some(parent) = path.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    let _ = std::fs::write(&path, text);
}

fn apply_zero_latency_os() {
    unsafe {
        timeBeginPeriod(1);
        SetPriorityClass(super::GetCurrentProcess(), HIGH_PRIORITY_CLASS);
    }
    super::log("retrora settings: zero-latency OS tweaks active (timeBeginPeriod(1), HIGH_PRIORITY_CLASS)");
}

fn probe_target() -> (String, u16) {
    if let Ok(host) = std::env::var("RETRORA_REDIRECT_HOST") {
        let h = host.trim();
        if !h.is_empty() && h != "127.0.0.1" && h != "localhost" {
            return (h.to_string(), 443);
        }
        if !h.is_empty() {
            return (h.to_string(), 8443);
        }
    }
    if std::env::var("RETRORA_OFFLINE_MODE").as_deref() == Ok("1") {
        return ("127.0.0.1".to_string(), 8443);
    }
    ("retrora.org".to_string(), 443)
}

fn start_ping_probe() {
    std::thread::spawn(|| {
        loop {
            let (host, port) = probe_target();
            let ms = match (host.as_str(), port).to_socket_addrs().ok().and_then(|mut it| it.next()) {
                Some(addr) => {
                    let start = Instant::now();
                    if TcpStream::connect_timeout(&addr, Duration::from_millis(900)).is_ok() {
                        start.elapsed().as_millis().min(999) as i64
                    } else {
                        -1
                    }
                }
                None => -1,
            };
            PING_MS.store(ms, Ordering::Relaxed);
            std::thread::sleep(Duration::from_millis(1500));
        }
    });
}

extern "system" fn find_fortnite_cb(hwnd: isize, lparam: isize) -> i32 {
    unsafe {
        let my_pid = super::GetCurrentProcessId();
        let mut pid = 0u32;
        GetWindowThreadProcessId(hwnd, &mut pid);
        if pid != my_pid || IsWindowVisible(hwnd) == 0 {
            return 1;
        }
        let mut buf = [0u16; 128];
        let len = GetWindowTextW(hwnd, buf.as_mut_ptr(), buf.len() as i32) as usize;
        if len > 0 {
            let title = String::from_utf16_lossy(&buf[..len]);
            if title.starts_with("Fortnite") {
                *(lparam as *mut isize) = hwnd;
                return 0;
            }
        }
    }
    1
}

fn locate_game_hwnd() -> isize {
    let cached = GAME_HWND.load(Ordering::Relaxed);
    if cached != 0 && unsafe { IsWindow(cached) } != 0 {
        return cached;
    }
    let mut found: isize = 0;
    unsafe { EnumWindows(find_fortnite_cb, &mut found as *mut isize as isize); }
    if found != 0 {
        GAME_HWND.store(found, Ordering::Relaxed);
    }
    found
}

fn is_game_focused() -> bool {
    let game = locate_game_hwnd();
    if game == 0 { return false; }
    let fg = unsafe { super::GetForegroundWindow() };
    let panel = PANEL_HWND.load(Ordering::Relaxed);
    let pill = PILL_HWND.load(Ordering::Relaxed);
    fg == game || (panel != 0 && fg == panel) || (pill != 0 && fg == pill)
}

fn toggle_panel() {
    let panel = PANEL_HWND.load(Ordering::Relaxed);
    if panel == 0 { return; }
    let open = !PANEL_OPEN.load(Ordering::Relaxed);
    PANEL_OPEN.store(open, Ordering::Relaxed);
    unsafe {
        if open {
            sync_panel_controls(panel);
            let game = locate_game_hwnd();
            let mut r = Rect { left: 0, top: 0, right: 1280, bottom: 720 };
            if game != 0 { GetWindowRect(game, &mut r); }
            let pw = 360;
            let ph = 310;
            let x = (r.left + r.right - pw) / 2;
            let y = (r.top + r.bottom - ph) / 2;
            super::SetWindowPos(panel, -1, x.max(20), y.max(20), pw, ph, SWP_SHOWWINDOW);
            super::SetForegroundWindow(panel);
        } else {
            super::ShowWindow(panel, SW_HIDE);
            let game = locate_game_hwnd();
            if game != 0 { super::SetForegroundWindow(game); }
        }
    }
}

unsafe fn sync_panel_controls(panel: isize) {
    let s = current_settings();
    let set_chk = |id: usize, on: bool| {
        let h = unsafe { GetDlgItem(panel, id as i32) };
        if h != 0 {
            unsafe { SendMessageW(h, BM_SETCHECK, if on { BST_CHECKED } else { 0 }, 0); }
        }
    };
    set_chk(ID_SIMPLE_EDIT, s.simple_edit);
    set_chk(ID_SIMPLE_BUILD, s.simple_build);
    set_chk(ID_STRETCHED, s.stretched_res);
    set_chk(ID_ZERO_LATENCY, s.zero_latency);
    set_chk(ID_SHOW_PING, s.show_ping);
}

extern "system" fn hud_wnd_proc(hwnd: isize, msg: u32, w: usize, l: isize) -> isize {
    match msg {
        WM_ERASEBKGND => 1,
        WM_PAINT => unsafe {
            let mut ps: PaintStruct = std::mem::zeroed();
            let hdc = BeginPaint(hwnd, &mut ps);
            let mut r = Rect { left: 0, top: 0, right: 86, bottom: 26 };
            let bg = CreateSolidBrush(rgb(14, 17, 26));
            super::FillRect(hdc, &[r.left, r.top, r.right, r.bottom], bg);
            DeleteObject(bg);
            let ms = PING_MS.load(Ordering::Relaxed);
            let (label, color) = if ms < 0 {
                ("-- ms".to_string(), rgb(180, 186, 200))
            } else if ms <= 45 {
                (format!("{ms} ms"), rgb(72, 232, 130))
            } else if ms <= 95 {
                (format!("{ms} ms"), rgb(245, 206, 66))
            } else {
                (format!("{ms} ms"), rgb(245, 86, 86))
            };
            SetBkMode(hdc, TRANSPARENT_BK);
            SetTextColor(hdc, color);
            let face = wide("Segoe UI");
            let font = CreateFontW(-14, 0, 0, 0, 700, 0, 0, 0, 1, 0, 0, 0, 0, face.as_ptr());
            let old = SelectObject(hdc, font);
            let txt = wide(&label);
            DrawTextW(hdc, txt.as_ptr(), -1, &mut r, DT_CENTER | DT_VCENTER | DT_SINGLELINE);
            SelectObject(hdc, old);
            DeleteObject(font);
            EndPaint(hwnd, &ps);
            0
        },
        _ => unsafe { super::DefWindowProcW(hwnd, msg, w, l) },
    }
}

extern "system" fn pill_wnd_proc(hwnd: isize, msg: u32, w: usize, l: isize) -> isize {
    match msg {
        WM_ERASEBKGND => 1,
        WM_LBUTTONDOWN => {
            toggle_panel();
            0
        }
        WM_PAINT => unsafe {
            let mut ps: PaintStruct = std::mem::zeroed();
            let hdc = BeginPaint(hwnd, &mut ps);
            let mut r = Rect { left: 0, top: 0, right: 152, bottom: 26 };
            let bg = CreateSolidBrush(rgb(28, 34, 62));
            super::FillRect(hdc, &[r.left, r.top, r.right, r.bottom], bg);
            DeleteObject(bg);
            SetBkMode(hdc, TRANSPARENT_BK);
            SetTextColor(hdc, rgb(232, 236, 255));
            let face = wide("Segoe UI");
            let font = CreateFontW(-12, 0, 0, 0, 600, 0, 0, 0, 1, 0, 0, 0, 0, face.as_ptr());
            let old = SelectObject(hdc, font);
            let txt = wide("Retrora Settings [F10]");
            DrawTextW(hdc, txt.as_ptr(), -1, &mut r, DT_CENTER | DT_VCENTER | DT_SINGLELINE);
            SelectObject(hdc, old);
            DeleteObject(font);
            EndPaint(hwnd, &ps);
            0
        },
        _ => unsafe { super::DefWindowProcW(hwnd, msg, w, l) },
    }
}

extern "system" fn panel_wnd_proc(hwnd: isize, msg: u32, w: usize, l: isize) -> isize {
    match msg {
        WM_COMMAND => {
            let id = w & 0xFFFF;
            let mut s = current_settings();
            let mut changed = true;
            match id {
                ID_SIMPLE_EDIT => {
                    s.simple_edit = unsafe { SendMessageW(GetDlgItem(hwnd, ID_SIMPLE_EDIT as i32), BM_GETCHECK, 0, 0) } as usize == BST_CHECKED;
                }
                ID_SIMPLE_BUILD => {
                    s.simple_build = unsafe { SendMessageW(GetDlgItem(hwnd, ID_SIMPLE_BUILD as i32), BM_GETCHECK, 0, 0) } as usize == BST_CHECKED;
                }
                ID_STRETCHED => {
                    s.stretched_res = unsafe { SendMessageW(GetDlgItem(hwnd, ID_STRETCHED as i32), BM_GETCHECK, 0, 0) } as usize == BST_CHECKED;
                }
                ID_ZERO_LATENCY => {
                    s.zero_latency = unsafe { SendMessageW(GetDlgItem(hwnd, ID_ZERO_LATENCY as i32), BM_GETCHECK, 0, 0) } as usize == BST_CHECKED;
                    if s.zero_latency { apply_zero_latency_os(); }
                }
                ID_SHOW_PING => {
                    s.show_ping = unsafe { SendMessageW(GetDlgItem(hwnd, ID_SHOW_PING as i32), BM_GETCHECK, 0, 0) } as usize == BST_CHECKED;
                }
                ID_PRESET_1440 => { s.stretched_res = true; s.stretched_width = 1440; s.stretched_height = 1080; unsafe { sync_panel_controls(hwnd); } }
                ID_PRESET_1600 => { s.stretched_res = true; s.stretched_width = 1600; s.stretched_height = 1080; unsafe { sync_panel_controls(hwnd); } }
                ID_PRESET_1280 => { s.stretched_res = true; s.stretched_width = 1280; s.stretched_height = 1024; unsafe { sync_panel_controls(hwnd); } }
                ID_PRESET_1920 => { s.stretched_res = false; s.stretched_width = 1920; s.stretched_height = 1080; unsafe { sync_panel_controls(hwnd); } }
                ID_CLOSE => {
                    toggle_panel();
                    changed = false;
                }
                _ => changed = false,
            }
            if changed {
                store_settings(s);
                save_settings(s);
                super::log(&format!(
                    "retrora settings saved: simple_edit={} simple_build={} stretched={} ({}x{}) zero_latency={} show_ping={}",
                    s.simple_edit, s.simple_build, s.stretched_res, s.stretched_width, s.stretched_height, s.zero_latency, s.show_ping
                ));
            }
            0
        }
        WM_TIMER => {
            static PREV_F10: AtomicBool = AtomicBool::new(false);
            static PREV_EDIT: AtomicBool = AtomicBool::new(false);
            static PREV_BUILD: AtomicBool = AtomicBool::new(false);

            let f10_down = unsafe { (super::GetAsyncKeyState(VK_F10) as u16) & 0x8000 != 0 };
            if f10_down && !PREV_F10.swap(true, Ordering::Relaxed) {
                toggle_panel();
            } else if !f10_down {
                PREV_F10.store(false, Ordering::Relaxed);
            }

            let game = locate_game_hwnd();
            let focused = is_game_focused();
            let hud = HUD_HWND.load(Ordering::Relaxed);
            let pill = PILL_HWND.load(Ordering::Relaxed);

            if game != 0 && focused {
                let mut r = Rect { left: 0, top: 0, right: 1280, bottom: 720 };
                unsafe { GetWindowRect(game, &mut r); }
                if hud != 0 {
                    if OPT_SHOW_PING.load(Ordering::Relaxed) {
                        unsafe {
                            super::SetWindowPos(hud, -1, r.left + 14, r.top + 42, 86, 26, SWP_NOACTIVATE | SWP_SHOWWINDOW);
                            InvalidateRect(hud, std::ptr::null(), 0);
                        }
                    } else {
                        unsafe { super::ShowWindow(hud, SW_HIDE); }
                    }
                }
                if pill != 0 {
                    unsafe {
                        super::SetWindowPos(pill, -1, (r.right - 166).max(r.left + 10), r.top + 42, 152, 26, SWP_NOACTIVATE | SWP_SHOWWINDOW);
                        InvalidateRect(pill, std::ptr::null(), 0);
                    }
                }

                // Simple Edit assistant (G key single-tap select + confirm on older builds).
                if !PANEL_OPEN.load(Ordering::Relaxed) && OPT_SIMPLE_EDIT.load(Ordering::Relaxed) {
                    let g_down = unsafe { (super::GetAsyncKeyState(0x47) as u16) & 0x8000 != 0 };
                    if g_down && !PREV_EDIT.swap(true, Ordering::Relaxed) {
                        unsafe {
                            mouse_event(0x0002, 0, 0, 0, 0); // LEFTDOWN
                            super::Sleep(10);
                            mouse_event(0x0004, 0, 0, 0, 0); // LEFTUP
                            super::keybd_event(0x47, 0, 0, 0);
                            super::keybd_event(0x47, 0, KEYEVENTF_KEYUP, 0);
                        }
                    } else if !g_down {
                        PREV_EDIT.store(false, Ordering::Relaxed);
                    }
                }
                // Simple Build assistant (Q/F1-F4 instant placement tap on older builds).
                if !PANEL_OPEN.load(Ordering::Relaxed) && OPT_SIMPLE_BUILD.load(Ordering::Relaxed) {
                    let b_down = unsafe {
                        ((super::GetAsyncKeyState(0x70) as u16) | (super::GetAsyncKeyState(0x71) as u16)
                            | (super::GetAsyncKeyState(0x72) as u16) | (super::GetAsyncKeyState(0x73) as u16))
                            & 0x8000 != 0
                    };
                    if b_down && !PREV_BUILD.swap(true, Ordering::Relaxed) {
                        unsafe {
                            super::Sleep(12);
                            mouse_event(0x0002, 0, 0, 0, 0);
                            super::Sleep(8);
                            mouse_event(0x0004, 0, 0, 0, 0);
                            let _ = VK_LBUTTON;
                        }
                    } else if !b_down {
                        PREV_BUILD.store(false, Ordering::Relaxed);
                    }
                }
            } else {
                unsafe {
                    if hud != 0 { super::ShowWindow(hud, SW_HIDE); }
                    if pill != 0 { super::ShowWindow(pill, SW_HIDE); }
                }
            }
            0
        }
        WM_PAINT => unsafe {
            let mut ps: PaintStruct = std::mem::zeroed();
            let hdc = BeginPaint(hwnd, &mut ps);
            let bg = CreateSolidBrush(rgb(18, 21, 32));
            super::FillRect(hdc, &[0, 0, 360, 310], bg);
            DeleteObject(bg);
            SetBkMode(hdc, TRANSPARENT_BK);
            SetTextColor(hdc, rgb(240, 244, 255));
            let face = wide("Segoe UI");
            let font = CreateFontW(-16, 0, 0, 0, 700, 0, 0, 0, 1, 0, 0, 0, 0, face.as_ptr());
            let old = SelectObject(hdc, font);
            let mut title_rc = Rect { left: 16, top: 12, right: 344, bottom: 38 };
            let title = wide("Retrora Settings");
            DrawTextW(hdc, title.as_ptr(), -1, &mut title_rc, DT_LEFT | DT_VCENTER | DT_SINGLELINE);
            SelectObject(hdc, old);
            DeleteObject(font);
            EndPaint(hwnd, &ps);
            0
        },
        WM_DESTROY => unsafe {
            super::PostQuitMessage(0);
            0
        },
        _ => unsafe { super::DefWindowProcW(hwnd, msg, w, l) },
    }
}

unsafe fn add_control(parent: isize, class: &str, text: &str, style: u32, x: i32, y: i32, w: i32, h: i32, id: usize) {
    let cls = wide(class);
    let txt = wide(text);
    unsafe {
        super::CreateWindowExW(0, cls.as_ptr(), txt.as_ptr(), WS_CHILD | WS_VISIBLE | style, x, y, w, h, parent, id as isize, 0, std::ptr::null());
    }
}

pub fn maybe_start() {
    let s = load_settings();
    if !s.enabled {
        return;
    }
    if STARTED.swap(true, Ordering::SeqCst) {
        return;
    }
    store_settings(s);
    if s.zero_latency {
        apply_zero_latency_os();
    }
    apply_game_user_settings_ini(s);
    start_ping_probe();
    std::thread::spawn(|| unsafe {
        let hud_cls = wide("RetroraPingHud");
        let pill_cls = wide("RetroraSettingsPill");
        let panel_cls = wide("RetroraSettingsTab");
        let bg = CreateSolidBrush(rgb(18, 21, 32));
        for (name, proc_) in [
            (&hud_cls, hud_wnd_proc as extern "system" fn(isize, u32, usize, isize) -> isize),
            (&pill_cls, pill_wnd_proc),
            (&panel_cls, panel_wnd_proc),
        ] {
            let wc = super::WndClass {
                style: 0,
                proc_,
                class_extra: 0,
                window_extra: 0,
                instance: 0,
                icon: 0,
                cursor: super::LoadCursorW(0, 32512),
                background: bg,
                menu: std::ptr::null(),
                class_name: name.as_ptr(),
            };
            super::RegisterClassW(&wc);
        }

        let hud = super::CreateWindowExW(
            WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_LAYERED | WS_EX_TRANSPARENT | WS_EX_NOACTIVATE,
            hud_cls.as_ptr(),
            wide("").as_ptr(),
            WS_POPUP,
            14, 42, 86, 26, 0, 0, 0, std::ptr::null(),
        );
        if hud != 0 {
            SetLayeredWindowAttributes(hud, 0, 220, LWA_ALPHA);
            HUD_HWND.store(hud, Ordering::Relaxed);
        }

        let pill = super::CreateWindowExW(
            WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_LAYERED | WS_EX_NOACTIVATE,
            pill_cls.as_ptr(),
            wide("Retrora Settings").as_ptr(),
            WS_POPUP | WS_BORDER,
            200, 42, 152, 26, 0, 0, 0, std::ptr::null(),
        );
        if pill != 0 {
            SetLayeredWindowAttributes(pill, 0, 235, LWA_ALPHA);
            PILL_HWND.store(pill, Ordering::Relaxed);
        }

        let panel = super::CreateWindowExW(
            WS_EX_TOPMOST | WS_EX_TOOLWINDOW,
            panel_cls.as_ptr(),
            wide("Retrora Settings").as_ptr(),
            WS_POPUP | WS_BORDER,
            200, 200, 360, 310, 0, 0, 0, std::ptr::null(),
        );
        if panel == 0 {
            super::log("retrora settings: failed to create settings window");
            return;
        }
        PANEL_HWND.store(panel, Ordering::Relaxed);

        add_control(panel, "BUTTON", "Simple Edit (one-key edit)", BS_AUTOCHECKBOX, 18, 48, 320, 24, ID_SIMPLE_EDIT);
        add_control(panel, "BUTTON", "Simple Build (instant place on tap)", BS_AUTOCHECKBOX, 18, 76, 320, 24, ID_SIMPLE_BUILD);
        add_control(panel, "BUTTON", "Stretched Resolution", BS_AUTOCHECKBOX, 18, 104, 320, 24, ID_STRETCHED);
        add_control(panel, "BUTTON", "Zero Input Delay tweaks", BS_AUTOCHECKBOX, 18, 132, 320, 24, ID_ZERO_LATENCY);
        add_control(panel, "BUTTON", "Show Ping / ms HUD", BS_AUTOCHECKBOX, 18, 160, 320, 24, ID_SHOW_PING);

        add_control(panel, "BUTTON", "1440x1080", 0, 18, 196, 76, 28, ID_PRESET_1440);
        add_control(panel, "BUTTON", "1600x1080", 0, 100, 196, 76, 28, ID_PRESET_1600);
        add_control(panel, "BUTTON", "1280x1024", 0, 182, 196, 76, 28, ID_PRESET_1280);
        add_control(panel, "BUTTON", "Native", 0, 264, 196, 76, 28, ID_PRESET_1920);
        add_control(panel, "BUTTON", "Close [F10]", 0, 18, 250, 322, 34, ID_CLOSE);
        sync_panel_controls(panel);

        super::SetTimer(panel, 1, 60, 0);
        super::ShowWindow(hud, SW_SHOWNOACTIVATE);
        super::ShowWindow(pill, SW_SHOWNOACTIVATE);
        super::log("retrora settings: in-game Retrora Settings tab active (F10 or tab pill)");

        let mut msg: super::WinMsg = std::mem::zeroed();
        while super::GetMessageW(&mut msg, 0, 0, 0) > 0 {
            super::TranslateMessage(&msg);
            super::DispatchMessageW(&msg);
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_retrora_settings_json() {
        let s = parse_settings(
            r#"{"enabled":true,"simple_edit":true,"simple_build":true,"stretched_res":true,"stretched_width":1440,"stretched_height":1080,"zero_latency":true,"show_ping":true,"max_fps":240}"#,
        );
        assert!(s.enabled);
        assert!(s.simple_edit);
        assert!(s.simple_build);
        assert!(s.stretched_res);
        assert_eq!((s.stretched_width, s.stretched_height), (1440, 1080));
        assert!(s.zero_latency);
        assert!(s.show_ping);
        assert_eq!(s.max_fps, 240);
    }

    #[test]
    fn updates_game_user_settings_ini_cleanly() {
        let updated = set_ini_kv(
            "[/Script/FortniteGame.FortGameUserSettings]\r\nResolutionSizeX=1920\r\n",
            "ResolutionSizeX",
            "1440",
        );
        assert!(updated.contains("ResolutionSizeX=1440"));
        assert!(!updated.contains("ResolutionSizeX=1920"));
    }
}
