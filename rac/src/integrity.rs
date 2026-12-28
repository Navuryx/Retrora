//! User-mode integrity inspection for Retrora Anti-Cheat (RAC).
//!
//! Collects honest, read-only, non-destructive signals on Windows for **public online play only**:
//! * Debugger attachment (`IsDebuggerPresent` / `CheckRemoteDebuggerPresent`).
//! * SHA-256 hashes of the RAC service executable and the loaded `xinput1_3.dll` helper (if present).
//! * Running external cheat engines, debuggers, and DLL injectors (exact allow-no-false-positive list).
//! * Suspicious DLLs injected into the game process (known cheat names or temp/download paths).
//! * Observational external ESP overlay windows (`WS_EX_TOPMOST | WS_EX_LAYERED | WS_EX_TRANSPARENT`
//!   covering most of the game window from a non-allowlisted process — soft signal only, never
//!   instant-bans Discord, NVIDIA, Steam, OBS, Xbox Game Bar, RTSS, AMD, Overwolf, etc.).
//!
//! RAC does **not** use a kernel driver and does not modify or delete files on the player's PC.

use crate::obf::{decode_xor, fnv1a_64_lower_bytes, matches_fnv1a_lower};
use crate::{
    obf_bytes, RAC_FLAG_API_HOOK, RAC_FLAG_CHEAT_DRIVER, RAC_FLAG_CHEAT_PROCESS, RAC_FLAG_DEBUGGER,
    RAC_FLAG_HW_BREAKPOINT, RAC_FLAG_RWX_HIGH, RAC_FLAG_SUSPICIOUS_MODULE, RAC_FLAG_TEXT_TAMPER,
    RAC_FLAG_TIMING_ANOMALY, RAC_FLAG_WATCHDOG_LATCH, VERSION,
};
use sha2::{Digest, Sha256};
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};

const MAX_ITEMS: usize = 16;
const MAX_OVERLAYS: usize = 8;
const RWX_SOFT_THRESHOLD: u32 = 8;

/// Latches to `true` when the background watchdog catches a transient debugger, hook, HWBP, or
/// `.text` tamper between launcher polls.
static WATCHDOG_TAMPER_LATCHED: AtomicBool = AtomicBool::new(false);

pub fn watchdog_tamper_latched() -> bool {
    WATCHDOG_TAMPER_LATCHED.load(Ordering::Acquire)
}

const fn h(bytes: &[u8]) -> u64 {
    fnv1a_64_lower_bytes(bytes)
}

/// FNV-1a-64 lowercase hashes of known cheat engines, injectors, and debuggers (no plaintext
/// tool names stored in `.rdata`).
const KNOWN_CHEAT_PROCESS_HASHES: &[u64] = &[
    h(b"cheatengine-x86_64.exe"),
    h(b"cheatengine-i386.exe"),
    h(b"cheatengine-x86_64-sse4-avx2.exe"),
    h(b"cheatengine.exe"),
    h(b"x64dbg.exe"),
    h(b"x32dbg.exe"),
    h(b"ollydbg.exe"),
    h(b"extremeinjector.exe"),
    h(b"extreme injector.exe"),
    h(b"ghinjector.exe"),
    h(b"gh injector.exe"),
    h(b"xenos.exe"),
    h(b"xenos64.exe"),
    h(b"kdmapper.exe"),
    h(b"ksdumper.exe"),
    h(b"frida-server.exe"),
    h(b"artmoney.exe"),
    h(b"squalr.exe"),
    h(b"wemod.exe"),
    h(b"cosmos.exe"),
    h(b"reclass.net.exe"),
    h(b"reclassex.exe"),
    h(b"processhacker.exe"),
    h(b"systeminformer.exe"),
    h(b"dumper7.exe"),
    h(b"dumper-7.exe"),
    h(b"unrealdumper.exe"),
    h(b"gobjects-dumper.exe"),
    h(b"hwidspoofer.exe"),
    h(b"spoofer.exe"),
    h(b"drvmap.exe"),
    h(b"mmap.exe"),
    h(b"manualmap.exe"),
    h(b"sinjector.exe"),
    h(b"scylla_x64.exe"),
    h(b"scylla_x86.exe"),
    h(b"httpdebuggerui.exe"),
    h(b"fiddler.exe"),
    h(b"charles.exe"),
    h(b"ida64.exe"),
    h(b"ida.exe"),
    h(b"dnspy.exe"),
    h(b"ilspy.exe"),
    h(b"apimonitor-x64.exe"),
    h(b"apimonitor-x86.exe"),
    h(b"ghidra.exe"),
];

/// FNV-1a-64 hashes of macro / automation tools reported as **soft observational only**.
const KNOWN_MACRO_TOOL_HASHES: &[u64] = &[
    h(b"tinytask.exe"),
    h(b"autohotkey.exe"),
    h(b"autohotkeyu64.exe"),
    h(b"autohotkey64.exe"),
    h(b"jitbit.exe"),
    h(b"macrorecorder.exe"),
    h(b"keyran.exe"),
    h(b"gsautoclicker.exe"),
    h(b"opautoclicker.exe"),
];

/// FNV-1a-64 hashes of known vulnerable BYOVD / cheat kernel drivers checked via `EnumDeviceDrivers`.
const KNOWN_CHEAT_DRIVER_HASHES: &[u64] = &[
    h(b"iqvw64e.sys"),
    h(b"capcom.sys"),
    h(b"dbutil_2_3.sys"),
    h(b"dbk64.sys"),
    h(b"dbk32.sys"),
    h(b"blackbone.sys"),
    h(b"blackbonedrv10.sys"),
    h(b"gdrv.sys"),
    h(b"ksdumper.sys"),
    h(b"ksdumperdriver.sys"),
    h(b"kdmapper.sys"),
    h(b"eneio64.sys"),
    h(b"mhyprot2.sys"),
    h(b"rtcore64.sys"),
    h(b"asio2.sys"),
    h(b"asio3.sys"),
    h(b"glckio2.sys"),
    h(b"msio64.sys"),
    h(b"winio64.sys"),
    h(b"phymemx64.sys"),
    h(b"speedfan.sys"),
];

/// Substrings checked against loaded game module names, stored XOR-obfuscated.
const SUSPICIOUS_MODULE_PATTERNS_ENC: &[(&[u8], u8)] = &[
    (&obf_bytes!(b"cheatengine", 0x31), 0x31),
    (&obf_bytes!(b"speedhack", 0x37), 0x37),
    (&obf_bytes!(b"vehdebug", 0x41), 0x41),
    (&obf_bytes!(b"aimbot", 0x47), 0x47),
    (&obf_bytes!(b"wallhack", 0x4D), 0x4D),
    (&obf_bytes!(b"triggerbot", 0x53), 0x53),
    (&obf_bytes!(b"frida-agent", 0x59), 0x59),
    (&obf_bytes!(b"frida-gadget", 0x5F), 0x5F),
    (&obf_bytes!(b"xenos", 0x65), 0x65),
    (&obf_bytes!(b"gh_injector", 0x6B), 0x6B),
    (&obf_bytes!(b"ghinjector", 0x71), 0x71),
    (&obf_bytes!(b"d3d11_esp", 0x77), 0x77),
    (&obf_bytes!(b"internal_esp", 0x7D), 0x7D),
    (&obf_bytes!(b"fortnite_esp", 0x83), 0x83),
    (&obf_bytes!(b"fn_esp", 0x89), 0x89),
    (&obf_bytes!(b"fn_cheat", 0x8F), 0x8F),
    (&obf_bytes!(b"imgui_cheat", 0x95), 0x95),
    (&obf_bytes!(b"softaim", 0x9B), 0x9B),
    (&obf_bytes!(b"silentaim", 0xA1), 0xA1),
];

/// Legitimate processes that commonly render topmost click-through overlays over games.
const OVERLAY_ALLOWLIST_HASHES: &[u64] = &[
    h(b"discord.exe"),
    h(b"discordptb.exe"),
    h(b"discordcanary.exe"),
    h(b"nvidia share.exe"),
    h(b"nvcontainer.exe"),
    h(b"nvsphelper64.exe"),
    h(b"nvidia overlay.exe"),
    h(b"steamwebhelper.exe"),
    h(b"gameoverlayui.exe"),
    h(b"obs64.exe"),
    h(b"obs32.exe"),
    h(b"gamebar.exe"),
    h(b"xboxgamebar.exe"),
    h(b"gamebarftserver.exe"),
    h(b"dwm.exe"),
    h(b"explorer.exe"),
    h(b"retrora.exe"),
    h(b"retroraanticheat.exe"),
    h(b"rtss.exe"),
    h(b"rtsshooksloader64.exe"),
    h(b"amdow.exe"),
    h(b"radeonsoftware.exe"),
    h(b"medal.exe"),
    h(b"medalencoder.exe"),
    h(b"outplayed.exe"),
    h(b"overwolf.exe"),
    h(b"overwolfhelper64.exe"),
    h(b"steelseriesggclient.exe"),
    h(b"steelseriessonar.exe"),
    h(b"crosshairx.exe"),
    h(b"epicgameslauncher.exe"),
    h(b"epicwebhelper.exe"),
    h(b"microsoft.media.player.exe"),
    h(b"shellexperiencehost.exe"),
    h(b"textinputhost.exe"),
    h(b"searchhost.exe"),
];

/// Snapshot of user-mode anti-cheat integrity checks sent from RAC to the launcher and server.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct IntegrityReport {
    pub version: String,
    pub rac_pid: u32,
    pub game_pid: Option<u32>,
    pub debugger: bool,
    pub hw_breakpoint: bool,
    pub api_hook: bool,
    pub text_tamper: bool,
    pub timing_anomaly: bool,
    pub rac_sha256: Option<String>,
    pub self_text_sha256: Option<String>,
    pub helper_sha256: Option<String>,
    pub cheat_processes: Vec<String>,
    pub suspicious_modules: Vec<String>,
    pub esp_overlays: Vec<String>,
    pub cheat_drivers: Vec<String>,
    pub macro_tools: Vec<String>,
    pub rwx_regions: u32,
}

impl IntegrityReport {
    pub fn flags_bits(&self) -> u32 {
        let mut flags = 0u32;
        if self.debugger {
            flags |= RAC_FLAG_DEBUGGER;
        }
        if self.hw_breakpoint {
            flags |= RAC_FLAG_HW_BREAKPOINT;
        }
        if !self.cheat_processes.is_empty() {
            flags |= RAC_FLAG_CHEAT_PROCESS;
        }
        if !self.suspicious_modules.is_empty() {
            flags |= RAC_FLAG_SUSPICIOUS_MODULE;
        }
        if !self.cheat_drivers.is_empty() {
            flags |= RAC_FLAG_CHEAT_DRIVER;
        }
        if self.api_hook {
            flags |= RAC_FLAG_API_HOOK;
        }
        if self.text_tamper {
            flags |= RAC_FLAG_TEXT_TAMPER;
        }
        if self.timing_anomaly {
            flags |= RAC_FLAG_TIMING_ANOMALY;
        }
        if self.rwx_regions >= RWX_SOFT_THRESHOLD {
            flags |= RAC_FLAG_RWX_HIGH;
        }
        if watchdog_tamper_latched() {
            flags |= RAC_FLAG_WATCHDOG_LATCH;
        }
        flags
    }

    pub fn has_hard_tamper(&self) -> bool {
        self.debugger
            || self.hw_breakpoint
            || self.api_hook
            || self.text_tamper
            || !self.cheat_processes.is_empty()
            || !self.suspicious_modules.is_empty()
            || !self.cheat_drivers.is_empty()
            || watchdog_tamper_latched()
    }

    pub fn tamper_reason(&self) -> Option<String> {
        if self.debugger || self.hw_breakpoint {
            return Some("A debugger is attached to Retrora Anti-Cheat or the game. Close it before entering public online play.".into());
        }
        if self.text_tamper || self.api_hook {
            return Some("Retrora Anti-Cheat detected memory tampering or hooked system APIs. Reinstall Retrora Anti-Cheat cleanly before public online play.".into());
        }
        if let Some(driver) = self.cheat_drivers.first() {
            return Some(format!("A flagged kernel cheat/vulnerable driver ({driver}) is loaded. Unload it or reboot before public online play."));
        }
        if let Some(proc_name) = self.cheat_processes.first() {
            return Some(format!("Close {proc_name} before entering public online play."));
        }
        if let Some(module) = self.suspicious_modules.first() {
            return Some(format!("Suspicious injected module detected in the game ({module}). Restart the game cleanly to play online."));
        }
        if watchdog_tamper_latched() {
            return Some("Retrora Anti-Cheat detected tampering during this session. Restart Retrora Anti-Cheat before entering public online play.".into());
        }
        None
    }

    pub fn to_json(&self) -> String {
        let mut out = String::with_capacity(384);
        out.push('{');
        out.push_str(&format!("\"version\":\"{}\",", json_escape(&self.version)));
        out.push_str(&format!("\"rac_pid\":{},", self.rac_pid));
        match self.game_pid {
            Some(pid) => out.push_str(&format!("\"game_pid\":{pid},")),
            None => out.push_str("\"game_pid\":null,"),
        }
        out.push_str(&format!("\"debugger\":{},", self.debugger));
        out.push_str(&format!("\"hw_breakpoint\":{},", self.hw_breakpoint));
        out.push_str(&format!("\"api_hook\":{},", self.api_hook));
        out.push_str(&format!("\"text_tamper\":{},", self.text_tamper));
        out.push_str(&format!("\"timing_anomaly\":{},", self.timing_anomaly));
        push_opt_str(&mut out, "rac_sha256", self.rac_sha256.as_deref());
        out.push(',');
        push_opt_str(&mut out, "self_text_sha256", self.self_text_sha256.as_deref());
        out.push(',');
        push_opt_str(&mut out, "helper_sha256", self.helper_sha256.as_deref());
        out.push(',');
        push_str_array(&mut out, "cheat_processes", &self.cheat_processes);
        out.push(',');
        push_str_array(&mut out, "suspicious_modules", &self.suspicious_modules);
        out.push(',');
        push_str_array(&mut out, "esp_overlays", &self.esp_overlays);
        out.push(',');
        push_str_array(&mut out, "cheat_drivers", &self.cheat_drivers);
        out.push(',');
        push_str_array(&mut out, "macro_tools", &self.macro_tools);
        out.push_str(&format!(",\"rwx_regions\":{}", self.rwx_regions));
        out.push('}');
        out
    }

    pub fn from_json(raw: &str) -> Option<Self> {
        let s = raw.trim();
        if !s.starts_with('{') || !s.ends_with('}') {
            return None;
        }
        let version = extract_json_str(s, "version")?;
        let rac_pid = extract_json_u32(s, "rac_pid")?;
        let game_pid = extract_json_u32(s, "game_pid");
        let debugger = extract_json_bool(s, "debugger")?;
        let hw_breakpoint = extract_json_bool(s, "hw_breakpoint").unwrap_or(false);
        let api_hook = extract_json_bool(s, "api_hook").unwrap_or(false);
        let text_tamper = extract_json_bool(s, "text_tamper").unwrap_or(false);
        let timing_anomaly = extract_json_bool(s, "timing_anomaly").unwrap_or(false);
        let rac_sha256 = extract_json_str(s, "rac_sha256");
        let self_text_sha256 = extract_json_str(s, "self_text_sha256");
        let helper_sha256 = extract_json_str(s, "helper_sha256");
        let cheat_processes = extract_json_str_array(s, "cheat_processes");
        let suspicious_modules = extract_json_str_array(s, "suspicious_modules");
        let esp_overlays = extract_json_str_array(s, "esp_overlays");
        let cheat_drivers = extract_json_str_array(s, "cheat_drivers");
        let macro_tools = extract_json_str_array(s, "macro_tools");
        let rwx_regions = extract_json_u32(s, "rwx_regions").unwrap_or(0);
        Some(Self {
            version,
            rac_pid,
            game_pid,
            debugger,
            hw_breakpoint,
            api_hook,
            text_tamper,
            timing_anomaly,
            rac_sha256,
            self_text_sha256,
            helper_sha256,
            cheat_processes,
            suspicious_modules,
            esp_overlays,
            cheat_drivers,
            macro_tools,
            rwx_regions,
        })
    }
}

pub fn is_known_cheat_process(exe_name: &str) -> bool {
    matches_fnv1a_lower(basename(exe_name), KNOWN_CHEAT_PROCESS_HASHES)
}

pub fn is_known_macro_tool(exe_name: &str) -> bool {
    matches_fnv1a_lower(basename(exe_name), KNOWN_MACRO_TOOL_HASHES)
}

pub fn is_known_cheat_driver(driver_name: &str) -> bool {
    matches_fnv1a_lower(basename(driver_name), KNOWN_CHEAT_DRIVER_HASHES)
}

pub fn is_allowlisted_overlay_process(exe_name: &str) -> bool {
    matches_fnv1a_lower(basename(exe_name), OVERLAY_ALLOWLIST_HASHES)
}

pub fn is_suspicious_module_name(name: &str) -> bool {
    let lower = basename(name).to_ascii_lowercase();
    if lower == "xinput1_3.dll" || lower == "retrora-helper.dll" {
        return false;
    }
    SUSPICIOUS_MODULE_PATTERNS_ENC
        .iter()
        .any(|(enc, key)| lower.contains(&decode_xor(enc, *key)))
}

/// Flags DLLs loaded into the game directly from volatile user folders (`\temp\`, `\downloads\`,
/// `\desktop\`) when they aren't Retrora's exact known helper or Windows system/runtime files.
pub fn is_suspicious_module_path(path: &str) -> bool {
    let lower = path.replace('/', "\\").to_ascii_lowercase();
    let name = basename(&lower);
    if !name.ends_with(".dll") || name == "xinput1_3.dll" || name == "retrora-helper.dll" {
        return false;
    }
    // Never flag game-install binaries, Windows system dirs, Program Files, or GPU drivers.
    if lower.contains("\\windows\\")
        || lower.contains("\\program files\\")
        || lower.contains("\\program files (x86)\\")
        || lower.contains("\\fortnitegame\\")
        || lower.contains("\\engine\\binaries\\")
        || lower.contains("\\nvidia")
        || lower.contains("\\amd\\")
    {
        return false;
    }
    lower.contains("\\appdata\\local\\temp\\")
        || lower.contains("\\windows\\temp\\")
        || lower.contains("\\downloads\\")
        || lower.contains("\\desktop\\")
}

/// Returns `true` when an external topmost click-through overlay covers at least 70% of the
/// game window area (classic external ESP/radar overlay geometry).
pub fn overlay_matches_esp_profile(game_rect: (i32, i32, i32, i32), overlay_rect: (i32, i32, i32, i32)) -> bool {
    let (gl, gt, gr, gb) = game_rect;
    let (ol, ot, or_, ob) = overlay_rect;
    let gw = (gr - gl).max(0) as i64;
    let gh = (gb - gt).max(0) as i64;
    let game_area = gw * gh;
    if game_area < 400 * 300 {
        return false;
    }
    let ix = (gr.min(or_) - gl.max(ol)).max(0) as i64;
    let iy = (gb.min(ob) - gt.max(ot)).max(0) as i64;
    let overlap_area = ix * iy;
    overlap_area * 100 >= game_area * 70
}

pub fn sha256_file(path: &Path) -> Option<String> {
    let bytes = std::fs::read(path).ok()?;
    let digest = Sha256::digest(&bytes);
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let mut out = String::with_capacity(digest.len() * 2);
    for b in digest {
        out.push(HEX[(b >> 4) as usize] as char);
        out.push(HEX[(b & 0x0f) as usize] as char);
    }
    Some(out)
}

fn basename(path: &str) -> &str {
    path.rsplit(['\\', '/']).next().unwrap_or(path)
}

fn push_unique(list: &mut Vec<String>, item: String, max: usize) {
    if list.len() >= max {
        return;
    }
    if !list.iter().any(|existing| existing.eq_ignore_ascii_case(&item)) {
        list.push(item);
    }
}

fn json_escape(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    for ch in input.chars() {
        match ch {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if c.is_control() => {}
            c => out.push(c),
        }
    }
    out
}

fn push_opt_str(out: &mut String, key: &str, value: Option<&str>) {
    out.push('"');
    out.push_str(key);
    out.push_str("\":");
    match value {
        Some(v) => {
            out.push('"');
            out.push_str(&json_escape(v));
            out.push('"');
        }
        None => out.push_str("null"),
    }
}

fn push_str_array(out: &mut String, key: &str, items: &[String]) {
    out.push('"');
    out.push_str(key);
    out.push_str("\":[");
    for (i, item) in items.iter().enumerate() {
        if i > 0 {
            out.push(',');
        }
        out.push('"');
        out.push_str(&json_escape(item));
        out.push('"');
    }
    out.push(']');
}

fn find_json_value<'a>(json: &'a str, key: &str) -> Option<&'a str> {
    let needle = format!("\"{key}\":");
    let start = json.find(&needle)? + needle.len();
    Some(json[start..].trim_start())
}

fn parse_json_string_at(s: &str) -> Option<(String, &str)> {
    let rest = s.strip_prefix('"')?;
    let mut out = String::new();
    let mut chars = rest.char_indices();
    while let Some((idx, ch)) = chars.next() {
        if ch == '\\' {
            let (_, escaped) = chars.next()?;
            match escaped {
                '"' => out.push('"'),
                '\\' => out.push('\\'),
                'n' => out.push('\n'),
                'r' => out.push('\r'),
                't' => out.push('\t'),
                other => out.push(other),
            }
        } else if ch == '"' {
            return Some((out, &rest[idx + 1..]));
        } else {
            out.push(ch);
        }
    }
    None
}

fn extract_json_str(json: &str, key: &str) -> Option<String> {
    let val = find_json_value(json, key)?;
    if val.starts_with("null") {
        return None;
    }
    parse_json_string_at(val).map(|(s, _)| s)
}

fn extract_json_u32(json: &str, key: &str) -> Option<u32> {
    let val = find_json_value(json, key)?;
    if val.starts_with("null") {
        return None;
    }
    let digits: String = val.chars().take_while(|c| c.is_ascii_digit()).collect();
    digits.parse().ok()
}

fn extract_json_bool(json: &str, key: &str) -> Option<bool> {
    let val = find_json_value(json, key)?;
    if val.starts_with("true") {
        Some(true)
    } else if val.starts_with("false") {
        Some(false)
    } else {
        None
    }
}

fn extract_json_str_array(json: &str, key: &str) -> Vec<String> {
    let Some(mut rest) = find_json_value(json, key).and_then(|v| v.strip_prefix('[')) else {
        return Vec::new();
    };
    let mut items = Vec::new();
    loop {
        rest = rest.trim_start();
        if rest.starts_with(']') || rest.is_empty() {
            break;
        }
        let Some((item, after)) = parse_json_string_at(rest) else {
            break;
        };
        items.push(item);
        rest = after.trim_start();
        if let Some(next) = rest.strip_prefix(',') {
            rest = next;
        } else {
            break;
        }
    }
    items
}

pub fn collect(game_pid: Option<u32>) -> IntegrityReport {
    #[cfg(windows)]
    {
        win::collect(game_pid)
    }
    #[cfg(not(windows))]
    {
        IntegrityReport {
            version: VERSION.to_string(),
            rac_pid: std::process::id(),
            game_pid,
            debugger: false,
            hw_breakpoint: false,
            api_hook: false,
            text_tamper: false,
            timing_anomaly: false,
            rac_sha256: std::env::current_exe().ok().and_then(|p| sha256_file(&p)),
            self_text_sha256: None,
            helper_sha256: None,
            cheat_processes: Vec::new(),
            suspicious_modules: Vec::new(),
            esp_overlays: Vec::new(),
            cheat_drivers: Vec::new(),
            macro_tools: Vec::new(),
            rwx_regions: 0,
        }
    }
}

/// Best-effort process DACL hardening on Windows: restricts `PROCESS_VM_READ`/`WRITE`/`OPERATION`
/// and `PROCESS_TERMINATE` from non-admin processes.
pub fn harden_process_dacl() {
    #[cfg(windows)]
    win::harden_process_dacl();
}

/// Starts a lightweight background watchdog thread that continuously monitors RAC for debugger
/// attachment, hardware breakpoints, API prologue hooks, and in-memory `.text` patching.
pub fn start_watchdog() {
    #[cfg(windows)]
    win::start_watchdog();
}

#[cfg(windows)]
mod win {
    use super::*;
    use std::path::PathBuf;
    use windows::core::{BOOL, PWSTR};
    use windows::Win32::Foundation::{CloseHandle, HWND, INVALID_HANDLE_VALUE, LPARAM, RECT};
    use windows::Win32::System::Diagnostics::Debug::{CheckRemoteDebuggerPresent, IsDebuggerPresent};
    use windows::Win32::System::Diagnostics::ToolHelp::{
        CreateToolhelp32Snapshot, Module32FirstW, Module32NextW, Process32FirstW, Process32NextW,
        MODULEENTRY32W, PROCESSENTRY32W, TH32CS_SNAPMODULE, TH32CS_SNAPMODULE32, TH32CS_SNAPPROCESS,
    };
    use windows::Win32::System::Threading::{
        OpenProcess, QueryFullProcessImageNameW, PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION,
    };
    use windows::Win32::UI::WindowsAndMessaging::{
        EnumWindows, GetWindowLongW, GetWindowRect, GetWindowThreadProcessId, IsWindowVisible,
        GWL_EXSTYLE, WS_EX_LAYERED, WS_EX_TOPMOST, WS_EX_TRANSPARENT,
    };

    fn utf16_to_string(buf: &[u16]) -> String {
        let len = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
        String::from_utf16_lossy(&buf[..len])
    }

    fn process_image_path(pid: u32) -> Option<PathBuf> {
        unsafe {
            let handle = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid).ok()?;
            let mut buf = vec![0u16; 1024];
            let mut size = buf.len() as u32;
            let ok = QueryFullProcessImageNameW(handle, PROCESS_NAME_WIN32, PWSTR(buf.as_mut_ptr()), &mut size).is_ok();
            let _ = CloseHandle(handle);
            if ok && size > 0 {
                Some(PathBuf::from(String::from_utf16_lossy(&buf[..size as usize])))
            } else {
                None
            }
        }
    }

    fn remote_debugger_attached(pid: u32) -> bool {
        unsafe {
            let Ok(handle) = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid) else {
                return false;
            };
            let mut present = BOOL(0);
            let ok = CheckRemoteDebuggerPresent(handle, &mut present).is_ok();
            let _ = CloseHandle(handle);
            ok && present.as_bool()
        }
    }

    fn scan_processes() -> (Vec<String>, Vec<String>) {
        let mut cheats = Vec::new();
        let mut macros = Vec::new();
        unsafe {
            let Ok(snap) = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) else {
                return (cheats, macros);
            };
            if snap == INVALID_HANDLE_VALUE {
                return (cheats, macros);
            }
            let mut entry = PROCESSENTRY32W {
                dwSize: std::mem::size_of::<PROCESSENTRY32W>() as u32,
                ..Default::default()
            };
            if Process32FirstW(snap, &mut entry).is_ok() {
                loop {
                    let name = utf16_to_string(&entry.szExeFile);
                    if is_known_cheat_process(&name) {
                        push_unique(&mut cheats, name, MAX_ITEMS);
                    } else if is_known_macro_tool(&name) {
                        push_unique(&mut macros, name, MAX_ITEMS);
                    }
                    if Process32NextW(snap, &mut entry).is_err() {
                        break;
                    }
                }
            }
            let _ = CloseHandle(snap);
        }
        (cheats, macros)
    }

    fn scan_cheat_drivers() -> Vec<String> {
        use windows::Win32::System::ProcessStatus::{EnumDeviceDrivers, GetDeviceDriverBaseNameW};
        let mut found = Vec::new();
        let mut drivers = vec![std::ptr::null_mut::<core::ffi::c_void>(); 1024];
        let mut needed = 0u32;
        let ok = unsafe {
            EnumDeviceDrivers(
                drivers.as_mut_ptr(),
                (drivers.len() * std::mem::size_of::<*mut core::ffi::c_void>()) as u32,
                &mut needed,
            )
            .is_ok()
        };
        if !ok {
            return found;
        }
        let count = (needed as usize / std::mem::size_of::<*mut core::ffi::c_void>()).min(drivers.len());
        let mut name_buf = [0u16; 260];
        for base in &drivers[..count] {
            if base.is_null() {
                continue;
            }
            let len = unsafe { GetDeviceDriverBaseNameW(*base, &mut name_buf) };
            if len > 0 {
                let name = String::from_utf16_lossy(&name_buf[..len as usize]);
                if is_known_cheat_driver(&name) {
                    push_unique(&mut found, name, MAX_ITEMS);
                }
            }
        }
        found
    }

    fn scan_game_modules(game_pid: u32) -> Vec<String> {
        let mut found = Vec::new();
        unsafe {
            let Ok(snap) = CreateToolhelp32Snapshot(TH32CS_SNAPMODULE | TH32CS_SNAPMODULE32, game_pid) else {
                return found;
            };
            if snap == INVALID_HANDLE_VALUE {
                return found;
            }
            let mut entry = MODULEENTRY32W {
                dwSize: std::mem::size_of::<MODULEENTRY32W>() as u32,
                ..Default::default()
            };
            if Module32FirstW(snap, &mut entry).is_ok() {
                loop {
                    let name = utf16_to_string(&entry.szModule);
                    let path = utf16_to_string(&entry.szExePath);
                    if is_suspicious_module_name(&name) || is_suspicious_module_path(&path) {
                        push_unique(&mut found, name, MAX_ITEMS);
                    }
                    if Module32NextW(snap, &mut entry).is_err() {
                        break;
                    }
                }
            }
            let _ = CloseHandle(snap);
        }
        found
    }

    struct OverlayScanCtx {
        game_pid: u32,
        game_rect: Option<(i32, i32, i32, i32)>,
        overlays: Vec<String>,
    }

    unsafe extern "system" fn find_game_window(hwnd: HWND, lparam: LPARAM) -> BOOL {
        let ctx = unsafe { &mut *(lparam.0 as *mut OverlayScanCtx) };
        if !unsafe { IsWindowVisible(hwnd) }.as_bool() {
            return BOOL(1);
        }
        let mut pid = 0u32;
        unsafe { GetWindowThreadProcessId(hwnd, Some(&mut pid)) };
        if pid != ctx.game_pid {
            return BOOL(1);
        }
        let mut rect = RECT::default();
        if unsafe { GetWindowRect(hwnd, &mut rect) }.is_err() {
            return BOOL(1);
        }
        let area = (rect.right - rect.left).max(0) as i64 * (rect.bottom - rect.top).max(0) as i64;
        let current = ctx
            .game_rect
            .map(|(l, t, r, b)| (r - l).max(0) as i64 * (b - t).max(0) as i64)
            .unwrap_or(0);
        if area > current && area >= 400 * 300 {
            ctx.game_rect = Some((rect.left, rect.top, rect.right, rect.bottom));
        }
        BOOL(1)
    }

    unsafe extern "system" fn scan_overlay_window(hwnd: HWND, lparam: LPARAM) -> BOOL {
        let ctx = unsafe { &mut *(lparam.0 as *mut OverlayScanCtx) };
        let Some(game_rect) = ctx.game_rect else {
            return BOOL(0);
        };
        if !unsafe { IsWindowVisible(hwnd) }.as_bool() {
            return BOOL(1);
        }
        let mut pid = 0u32;
        unsafe { GetWindowThreadProcessId(hwnd, Some(&mut pid)) };
        if pid == 0 || pid == ctx.game_pid || pid == std::process::id() {
            return BOOL(1);
        }
        let ex_style = unsafe { GetWindowLongW(hwnd, GWL_EXSTYLE) } as u32;
        let esp_flags = WS_EX_TOPMOST.0 | WS_EX_LAYERED.0 | WS_EX_TRANSPARENT.0;
        if (ex_style & esp_flags) != esp_flags {
            return BOOL(1);
        }
        let mut rect = RECT::default();
        if unsafe { GetWindowRect(hwnd, &mut rect) }.is_err() {
            return BOOL(1);
        }
        let overlay_rect = (rect.left, rect.top, rect.right, rect.bottom);
        if !overlay_matches_esp_profile(game_rect, overlay_rect) {
            return BOOL(1);
        }
        if let Some(path) = process_image_path(pid) {
            let exe_name = path
                .file_name()
                .map(|n| n.to_string_lossy().to_string())
                .unwrap_or_default();
            if !exe_name.is_empty() && !is_allowlisted_overlay_process(&exe_name) {
                push_unique(&mut ctx.overlays, exe_name, MAX_OVERLAYS);
            }
        }
        BOOL(1)
    }

    fn scan_esp_overlays(game_pid: u32) -> Vec<String> {
        let mut ctx = OverlayScanCtx {
            game_pid,
            game_rect: None,
            overlays: Vec::new(),
        };
        unsafe {
            let _ = EnumWindows(Some(find_game_window), LPARAM(&mut ctx as *mut OverlayScanCtx as isize));
            if ctx.game_rect.is_some() {
                let _ = EnumWindows(Some(scan_overlay_window), LPARAM(&mut ctx as *mut OverlayScanCtx as isize));
            }
        }
        ctx.overlays
    }

    fn nt_debug_detected(handle: windows::Win32::Foundation::HANDLE) -> bool {
        use crate::obf::decode_xor;
        use crate::obf_bytes;
        use windows::core::{PCSTR, PCWSTR};
        use windows::Win32::System::LibraryLoader::{GetModuleHandleW, GetProcAddress};

        type NtQueryInfoFn = unsafe extern "system" fn(
            windows::Win32::Foundation::HANDLE,
            u32,
            *mut core::ffi::c_void,
            u32,
            *mut u32,
        ) -> i32;

        const NTDLL_ENC: [u8; 9] = obf_bytes!(b"ntdll.dll", 0x5A);
        const NTQIP_ENC: [u8; 25] = obf_bytes!(b"NtQueryInformationProcess", 0x73);
        let ntdll_name: Vec<u16> = decode_xor(&NTDLL_ENC, 0x5A)
            .encode_utf16()
            .chain(std::iter::once(0))
            .collect();
        let mut proc_name = decode_xor(&NTQIP_ENC, 0x73).into_bytes();
        proc_name.push(0);

        unsafe {
            let Ok(module) = GetModuleHandleW(PCWSTR(ntdll_name.as_ptr())) else {
                return false;
            };
            let Some(addr) = GetProcAddress(module, PCSTR(proc_name.as_ptr())) else {
                return false;
            };
            let query: NtQueryInfoFn = std::mem::transmute(addr);
            // ProcessDebugPort (7)
            let mut debug_port: usize = 0;
            let mut ret = 0u32;
            if query(handle, 7, (&mut debug_port as *mut usize).cast(), std::mem::size_of::<usize>() as u32, &mut ret) == 0
                && debug_port != 0
            {
                return true;
            }
            // ProcessDebugObjectHandle (30): STATUS_SUCCESS with non-null handle means debugged.
            let mut debug_obj: usize = 0;
            if query(handle, 30, (&mut debug_obj as *mut usize).cast(), std::mem::size_of::<usize>() as u32, &mut ret) == 0
                && debug_obj != 0
            {
                return true;
            }
            // ProcessDebugFlags (31): 0 means a debugger is currently attached.
            let mut debug_flags: u32 = 1;
            if query(handle, 31, (&mut debug_flags as *mut u32).cast(), std::mem::size_of::<u32>() as u32, &mut ret) == 0
                && debug_flags == 0
            {
                return true;
            }
        }
        false
    }

    fn peb_debug_detected() -> bool {
        #[cfg(target_arch = "x86_64")]
        unsafe {
            let peb: *const u8;
            core::arch::asm!("mov {}, gs:[0x60]", out(reg) peb, options(nostack, readonly, preserves_flags));
            if peb.is_null() {
                return false;
            }
            // PEB.BeingDebugged at +0x02
            let being_debugged = core::ptr::read_volatile(peb.add(0x02));
            if being_debugged != 0 {
                return true;
            }
            // PEB.NtGlobalFlag at +0xBC (FLG_HEAP_ENABLE_TAIL_CHECK | FREE_CHECK | VALIDATE_PARAMETERS = 0x70)
            let nt_global_flag = core::ptr::read_volatile(peb.add(0xBC) as *const u32);
            if (nt_global_flag & 0x70) != 0 {
                return true;
            }
        }
        false
    }

    fn prologue_looks_hooked(addr: *const u8) -> bool {
        if addr.is_null() {
            return false;
        }
        unsafe {
            let b0 = core::ptr::read_volatile(addr);
            let b1 = core::ptr::read_volatile(addr.add(1));
            // Classic inline hooks / software breakpoints: INT3, JMP rel32, JMP rel8, JMP [rip+disp32]
            if b0 == 0xCC || b0 == 0xE9 || b0 == 0xEB {
                return true;
            }
            if b0 == 0xFF && b1 == 0x25 {
                return true;
            }
            // mov rax, imm64; jmp rax (48 B8 .. .. FF E0)
            if b0 == 0x48 && b1 == 0xB8 && core::ptr::read_volatile(addr.add(10)) == 0xFF && core::ptr::read_volatile(addr.add(11)) == 0xE0 {
                return true;
            }
        }
        false
    }

    fn api_hooks_detected() -> bool {
        use windows::core::{PCSTR, PCWSTR};
        use windows::Win32::System::LibraryLoader::{GetModuleHandleW, GetProcAddress};

        const NTDLL_ENC: [u8; 9] = obf_bytes!(b"ntdll.dll", 0x5A);
        const K32_ENC: [u8; 12] = obf_bytes!(b"kernel32.dll", 0x62);
        const CHECKS: &[(&[u8], u8, &[u8], u8)] = &[
            (&NTDLL_ENC, 0x5A, &obf_bytes!(b"NtQueryInformationProcess", 0x73), 0x73),
            (&K32_ENC, 0x62, &obf_bytes!(b"IsDebuggerPresent", 0x79), 0x79),
            (&K32_ENC, 0x62, &obf_bytes!(b"CheckRemoteDebuggerPresent", 0x81), 0x81),
            (&K32_ENC, 0x62, &obf_bytes!(b"GetThreadContext", 0x87), 0x87),
        ];

        unsafe {
            for (dll_enc, dll_key, fn_enc, fn_key) in CHECKS {
                let dll_w: Vec<u16> = decode_xor(dll_enc, *dll_key)
                    .encode_utf16()
                    .chain(std::iter::once(0))
                    .collect();
                let mut fn_a = decode_xor(fn_enc, *fn_key).into_bytes();
                fn_a.push(0);
                let Ok(module) = GetModuleHandleW(PCWSTR(dll_w.as_ptr())) else {
                    continue;
                };
                let Some(proc_fn) = GetProcAddress(module, PCSTR(fn_a.as_ptr())) else {
                    continue;
                };
                if prologue_looks_hooked(proc_fn as *const u8) {
                    return true;
                }
            }
        }
        false
    }

    fn compute_self_text_sha256() -> Option<String> {
        use windows::Win32::System::LibraryLoader::GetModuleHandleW;
        unsafe {
            let base = GetModuleHandleW(None).ok()?.0 as *const u8;
            if base.is_null() || *(base as *const u16) != 0x5A4D {
                return None;
            }
            let e_lfanew = *(base.add(0x3C) as *const i32) as usize;
            let nt = base.add(e_lfanew);
            if *(nt as *const u32) != 0x0000_4550 {
                return None;
            }
            let num_sections = *(nt.add(6) as *const u16) as usize;
            let opt_size = *(nt.add(20) as *const u16) as usize;
            let mut sec = nt.add(24 + opt_size);
            for _ in 0..num_sections {
                let name = core::slice::from_raw_parts(sec, 8);
                if name.starts_with(b".text\0") || name == b".text\0\0\0" {
                    let virt_size = *(sec.add(8) as *const u32) as usize;
                    let virt_addr = *(sec.add(12) as *const u32) as usize;
                    if virt_size > 0 && virt_size <= 64 * 1024 * 1024 {
                        let slice = core::slice::from_raw_parts(base.add(virt_addr), virt_size);
                        return Some(crate::sha256_hex(slice));
                    }
                    return None;
                }
                sec = sec.add(40);
            }
        }
        None
    }

    fn check_self_text_integrity() -> (Option<String>, bool) {
        use std::sync::OnceLock;
        static BASELINE: OnceLock<Option<String>> = OnceLock::new();
        let current = compute_self_text_sha256();
        let baseline = BASELINE.get_or_init(|| current.clone());
        let tampered = match (baseline.as_deref(), current.as_deref()) {
            (Some(b), Some(c)) => b != c,
            _ => false,
        };
        (current, tampered)
    }

    fn timing_anomaly_detected() -> bool {
        use windows::Win32::System::Performance::{QueryPerformanceCounter, QueryPerformanceFrequency};
        let mut freq = 0i64;
        let mut t0 = 0i64;
        let mut t1 = 0i64;
        unsafe {
            if QueryPerformanceFrequency(&mut freq).is_err() || freq <= 0 {
                return false;
            }
            if QueryPerformanceCounter(&mut t0).is_err() {
                return false;
            }
            let mut acc = 0x517c_c1b7_2722_0a95u64;
            for i in 0..256u64 {
                acc = acc.rotate_left(7).wrapping_add(i ^ 0x9e37_79b9_7f4a_7c15);
                core::hint::black_box(acc);
            }
            if QueryPerformanceCounter(&mut t1).is_err() {
                return false;
            }
        }
        let elapsed_ms = ((t1.saturating_sub(t0)) as u128 * 1000) / (freq as u128);
        // Conservative 500ms threshold avoids false positives on heavily loaded PCs/VMs while still
        // catching interactive single-stepping through the watchdog loop.
        elapsed_ms > 500
    }

    fn hardware_breakpoints_present() -> bool {
        #[cfg(target_arch = "x86_64")]
        unsafe {
            use windows::Win32::System::Diagnostics::Debug::{GetThreadContext, CONTEXT, CONTEXT_DEBUG_REGISTERS_AMD64};
            use windows::Win32::System::Diagnostics::ToolHelp::{Thread32First, Thread32Next, TH32CS_SNAPTHREAD, THREADENTRY32};
            use windows::Win32::System::Threading::{GetCurrentProcessId, GetCurrentThread, GetCurrentThreadId, OpenThread, THREAD_GET_CONTEXT};

            // Current thread first.
            let mut ctx = CONTEXT::default();
            ctx.ContextFlags = CONTEXT_DEBUG_REGISTERS_AMD64;
            if GetThreadContext(GetCurrentThread(), &mut ctx).is_ok()
                && (ctx.Dr0 | ctx.Dr1 | ctx.Dr2 | ctx.Dr3) != 0
            {
                return true;
            }

            // Scan all sibling threads in our own process.
            let my_pid = GetCurrentProcessId();
            let my_tid = GetCurrentThreadId();
            if let Ok(snap) = CreateToolhelp32Snapshot(TH32CS_SNAPTHREAD, 0) {
                if snap != INVALID_HANDLE_VALUE {
                    let mut entry = THREADENTRY32 {
                        dwSize: std::mem::size_of::<THREADENTRY32>() as u32,
                        ..Default::default()
                    };
                    if Thread32First(snap, &mut entry).is_ok() {
                        loop {
                            if entry.th32OwnerProcessID == my_pid && entry.th32ThreadID != my_tid {
                                if let Ok(th) = OpenThread(THREAD_GET_CONTEXT, false, entry.th32ThreadID) {
                                    let mut tctx = CONTEXT::default();
                                    tctx.ContextFlags = CONTEXT_DEBUG_REGISTERS_AMD64;
                                    let hit = GetThreadContext(th, &mut tctx).is_ok()
                                        && (tctx.Dr0 | tctx.Dr1 | tctx.Dr2 | tctx.Dr3) != 0;
                                    let _ = CloseHandle(th);
                                    if hit {
                                        let _ = CloseHandle(snap);
                                        return true;
                                    }
                                }
                            }
                            if Thread32Next(snap, &mut entry).is_err() {
                                break;
                            }
                        }
                    }
                    let _ = CloseHandle(snap);
                }
            }
        }
        false
    }

    pub fn hide_current_thread_from_debugger() {
        #[cfg(not(test))]
        unsafe {
            use windows::core::{PCSTR, PCWSTR};
            use windows::Win32::System::LibraryLoader::{GetModuleHandleW, GetProcAddress};
            use windows::Win32::System::Threading::GetCurrentThread;
            type NtSetInfoThreadFn = unsafe extern "system" fn(
                windows::Win32::Foundation::HANDLE,
                u32,
                *const core::ffi::c_void,
                u32,
            ) -> i32;
            const NTDLL_ENC: [u8; 9] = obf_bytes!(b"ntdll.dll", 0x5A);
            const NTSIT_ENC: [u8; 22] = obf_bytes!(b"NtSetInformationThread", 0x91);
            let dll_w: Vec<u16> = decode_xor(&NTDLL_ENC, 0x5A)
                .encode_utf16()
                .chain(std::iter::once(0))
                .collect();
            let mut fn_a = decode_xor(&NTSIT_ENC, 0x91).into_bytes();
            fn_a.push(0);
            if let Ok(module) = GetModuleHandleW(PCWSTR(dll_w.as_ptr())) {
                if let Some(addr) = GetProcAddress(module, PCSTR(fn_a.as_ptr())) {
                    let set_fn: NtSetInfoThreadFn = std::mem::transmute(addr);
                    // ThreadHideFromDebugger = 0x11
                    let _ = set_fn(GetCurrentThread(), 0x11, core::ptr::null(), 0);
                }
            }
        }
    }

    pub fn harden_process_dacl() {
        use windows::core::PCWSTR;
        use windows::Win32::Foundation::{LocalFree, HLOCAL};
        use windows::Win32::Security::Authorization::{
            ConvertStringSecurityDescriptorToSecurityDescriptorW, SetSecurityInfo,
            SDDL_REVISION_1, SE_KERNEL_OBJECT,
        };
        use windows::Win32::Security::{
            GetSecurityDescriptorDacl, ACL, DACL_SECURITY_INFORMATION, PSECURITY_DESCRIPTOR,
        };
        use windows::Win32::System::Threading::GetCurrentProcess;

        // Grant SYSTEM & Administrators full access; grant Authenticated Users only
        // PROCESS_QUERY_LIMITED_INFORMATION (0x1000) + SYNCHRONIZE (0x00100000) so normal user
        // processes cannot ReadProcessMemory, WriteProcessMemory, or TerminateProcess RAC.
        let sddl: Vec<u16> = "D:P(A;;GA;;;SY)(A;;GA;;;BA)(A;;0x101000;;;AU)"
            .encode_utf16()
            .chain(std::iter::once(0))
            .collect();
        unsafe {
            let mut sd = PSECURITY_DESCRIPTOR::default();
            if ConvertStringSecurityDescriptorToSecurityDescriptorW(
                PCWSTR(sddl.as_ptr()),
                SDDL_REVISION_1,
                &mut sd,
                None,
            )
            .is_err()
            {
                return;
            }
            let mut present = BOOL(0);
            let mut defaulted = BOOL(0);
            let mut dacl: *mut ACL = core::ptr::null_mut();
            if GetSecurityDescriptorDacl(sd, &mut present, &mut dacl, &mut defaulted).is_ok()
                && present.as_bool()
            {
                let _ = SetSecurityInfo(
                    GetCurrentProcess(),
                    SE_KERNEL_OBJECT,
                    DACL_SECURITY_INFORMATION,
                    None,
                    None,
                    Some(dacl),
                    None,
                );
            }
            let _ = LocalFree(Some(HLOCAL(sd.0)));
        }
    }

    pub fn start_watchdog() {
        use std::sync::Once;
        static ONCE: Once = Once::new();
        ONCE.call_once(|| {
            // Establish baseline `.text` hash immediately on startup.
            let _ = check_self_text_integrity();
            let _ = std::thread::Builder::new()
                .name("rac-wd".into())
                .spawn(|| {
                    hide_current_thread_from_debugger();
                    loop {
                        let dbg = unsafe { IsDebuggerPresent().as_bool() }
                            || peb_debug_detected()
                            || nt_debug_detected(unsafe { windows::Win32::System::Threading::GetCurrentProcess() });
                        let hwbp = hardware_breakpoints_present();
                        let hook = api_hooks_detected();
                        let (_, text_bad) = check_self_text_integrity();
                        if dbg || hwbp || hook || text_bad {
                            WATCHDOG_TAMPER_LATCHED.store(true, Ordering::Release);
                        }
                        std::thread::sleep(std::time::Duration::from_secs(5));
                    }
                });
        });
    }

    fn scan_unbacked_rwx_regions(game_pid: u32) -> u32 {
        use windows::Win32::System::Memory::{
            VirtualQueryEx, MEMORY_BASIC_INFORMATION, MEM_COMMIT, MEM_PRIVATE, PAGE_EXECUTE_READWRITE,
        };
        use windows::Win32::System::Threading::PROCESS_QUERY_INFORMATION;
        const MAX_RWX_COUNT: u32 = 64;
        const MIN_REGION_BYTES: usize = 4096;
        let Ok(handle) = (unsafe { OpenProcess(PROCESS_QUERY_INFORMATION, false, game_pid) }) else {
            return 0;
        };
        let mut count = 0u32;
        let mut addr = 0usize;
        let mut mbi = MEMORY_BASIC_INFORMATION::default();
        while addr < 0x7FFF_FFFF_0000usize && count < MAX_RWX_COUNT {
            let ret = unsafe {
                VirtualQueryEx(
                    handle,
                    Some(addr as *const core::ffi::c_void),
                    &mut mbi,
                    std::mem::size_of::<MEMORY_BASIC_INFORMATION>(),
                )
            };
            if ret == 0 || mbi.RegionSize == 0 {
                break;
            }
            if mbi.State == MEM_COMMIT
                && mbi.Type == MEM_PRIVATE
                && mbi.Protect == PAGE_EXECUTE_READWRITE
                && mbi.RegionSize >= MIN_REGION_BYTES
            {
                count = count.saturating_add(1);
            }
            match (mbi.BaseAddress as usize).checked_add(mbi.RegionSize) {
                Some(next) if next > addr => addr = next,
                _ => break,
            }
        }
        unsafe { let _ = CloseHandle(handle); }
        count
    }

    pub fn collect(game_pid: Option<u32>) -> IntegrityReport {
        use windows::Win32::System::Threading::GetCurrentProcess;
        let self_dbg = unsafe { IsDebuggerPresent().as_bool() }
            || peb_debug_detected()
            || nt_debug_detected(unsafe { GetCurrentProcess() });
        let game_dbg = game_pid.is_some_and(|pid| {
            if remote_debugger_attached(pid) {
                return true;
            }
            unsafe {
                OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid)
                    .ok()
                    .is_some_and(|h| {
                        let d = nt_debug_detected(h);
                        let _ = CloseHandle(h);
                        d
                    })
            }
        });
        let hw_breakpoint = hardware_breakpoints_present();
        let api_hook = api_hooks_detected();
        let (self_text_sha256, text_tamper) = check_self_text_integrity();
        let timing_anomaly = timing_anomaly_detected();
        let rac_sha256 = std::env::current_exe().ok().and_then(|p| sha256_file(&p));
        let helper_sha256 = game_pid
            .and_then(process_image_path)
            .and_then(|exe| exe.parent().map(|dir| dir.join("xinput1_3.dll")))
            .filter(|dll| dll.is_file())
            .and_then(|dll| sha256_file(&dll));
        let (cheat_processes, macro_tools) = scan_processes();
        let cheat_drivers = scan_cheat_drivers();
        let suspicious_modules = game_pid.map(scan_game_modules).unwrap_or_default();
        let esp_overlays = game_pid.map(scan_esp_overlays).unwrap_or_default();
        let rwx_regions = game_pid.map(scan_unbacked_rwx_regions).unwrap_or(0);
        if self_dbg || game_dbg || hw_breakpoint || api_hook || text_tamper {
            WATCHDOG_TAMPER_LATCHED.store(true, Ordering::Release);
        }
        IntegrityReport {
            version: VERSION.to_string(),
            rac_pid: std::process::id(),
            game_pid,
            debugger: self_dbg || game_dbg,
            hw_breakpoint,
            api_hook,
            text_tamper,
            timing_anomaly,
            rac_sha256,
            self_text_sha256,
            helper_sha256,
            cheat_processes,
            suspicious_modules,
            esp_overlays,
            cheat_drivers,
            macro_tools,
            rwx_regions,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn json_round_trip_preserves_every_field() {
        let report = IntegrityReport {
            version: VERSION.to_string(),
            rac_pid: 4242,
            game_pid: Some(9001),
            debugger: true,
            hw_breakpoint: true,
            api_hook: true,
            text_tamper: false,
            timing_anomaly: false,
            rac_sha256: Some("abc123".into()),
            self_text_sha256: Some("0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef".into()),
            helper_sha256: None,
            cheat_processes: vec!["x64dbg.exe".into()],
            suspicious_modules: vec!["aimbot.dll".into()],
            esp_overlays: vec!["overlay\"test.exe".into()],
            cheat_drivers: vec!["iqvw64e.sys".into()],
            macro_tools: vec!["tinytask.exe".into()],
            rwx_regions: 3,
        };
        let encoded = report.to_json();
        let parsed = IntegrityReport::from_json(&encoded).expect("valid json");
        assert_eq!(parsed, report);
        assert!(parsed.has_hard_tamper());
        assert_ne!(parsed.flags_bits() & RAC_FLAG_API_HOOK, 0);
        assert!(parsed.tamper_reason().unwrap().contains("debugger"));
        assert!(is_known_cheat_driver("iqvw64e.sys"));
        assert!(is_known_cheat_driver("dbk64.sys"));
        assert!(is_known_cheat_driver("mhyprot2.sys"));
        assert!(is_known_cheat_driver("rtcore64.sys"));
        assert!(!is_known_cheat_driver("ntoskrnl.exe"));
        assert!(is_known_macro_tool("AutoHotkeyU64.exe"));
        assert!(!is_known_macro_tool("Discord.exe"));
        // Backwards compatibility with older RAC JSON payloads without new hardening fields.
        let legacy = r#"{"version":"1.0.0","rac_pid":1,"game_pid":null,"debugger":false,"rac_sha256":null,"helper_sha256":null,"cheat_processes":[],"suspicious_modules":[],"esp_overlays":[],"cheat_drivers":[],"macro_tools":[]}"#;
        let legacy_parsed = IntegrityReport::from_json(legacy).expect("legacy json");
        assert!(!legacy_parsed.hw_breakpoint);
        assert!(!legacy_parsed.api_hook);
        assert!(!legacy_parsed.text_tamper);
        assert_eq!(legacy_parsed.rwx_regions, 0);
        assert!(!legacy_parsed.has_hard_tamper());
    }

    #[test]
    fn cheat_process_and_module_detection_avoids_false_positives() {
        assert!(is_known_cheat_process("C:\\Tools\\CheatEngine-x86_64.exe"));
        assert!(is_known_cheat_process("x64dbg.exe"));
        assert!(is_known_cheat_process("ExtremeInjector.exe"));
        assert!(!is_known_cheat_process("FortniteClient-Win64-Shipping.exe"));
        assert!(!is_known_cheat_process("Discord.exe"));
        assert!(!is_known_cheat_process("Retrora.exe"));

        assert!(is_suspicious_module_name("internal_esp.dll"));
        assert!(is_suspicious_module_name("speedhack-x86_64.dll"));
        assert!(is_suspicious_module_name("retrora_aimbot.dll"), "blanket retrora* prefix bypass removed");
        assert!(is_suspicious_module_name("retrora_internal_esp.dll"), "blanket retrora* prefix bypass removed");
        assert!(!is_suspicious_module_name("xinput1_3.dll"));
        assert!(!is_suspicious_module_name("retrora-helper.dll"));
        assert!(!is_suspicious_module_name("d3d11.dll"));

        assert!(is_suspicious_module_path(r"C:\Users\bob\Downloads\inject.dll"));
        assert!(is_suspicious_module_path(r"C:\Users\bob\AppData\Local\Temp\esp.dll"));
        assert!(is_suspicious_module_path(r"C:\Users\bob\Downloads\retrora_fake.dll"));
        assert!(!is_suspicious_module_path(r"C:\Users\bob\Downloads\xinput1_3.dll"));
        assert!(!is_suspicious_module_path(r"C:\Windows\System32\d3d11.dll"));
        assert!(!is_suspicious_module_path(r"E:\Retrora\builds\28.01\FortniteGame\Binaries\Win64\tbb.dll"));
    }

    #[test]
    fn esp_overlay_profile_and_allowlist_work_as_intended() {
        assert!(is_allowlisted_overlay_process("Discord.exe"));
        assert!(is_allowlisted_overlay_process("NVIDIA Overlay.exe"));
        assert!(is_allowlisted_overlay_process("obs64.exe"));
        assert!(is_allowlisted_overlay_process("GameBar.exe"));
        assert!(is_allowlisted_overlay_process("RTSS.exe"));
        assert!(!is_allowlisted_overlay_process("mystery_esp.exe"));

        assert!(overlay_matches_esp_profile((0, 0, 1920, 1080), (0, 0, 1920, 1080)));
        assert!(overlay_matches_esp_profile((100, 100, 1700, 1000), (120, 120, 1680, 980)));
        assert!(!overlay_matches_esp_profile((0, 0, 1920, 1080), (0, 0, 300, 200)), "small HUD widget is not a full-screen ESP");
        assert!(!overlay_matches_esp_profile((0, 0, 200, 150), (0, 0, 200, 150)), "minimized game window ignored");
    }
}
