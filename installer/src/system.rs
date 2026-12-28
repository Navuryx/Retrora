use std::ffi::c_void;
use std::fs;
use std::io::Write;
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use crate::plan::{self, RegValue, Shortcut};

const CREATE_NO_WINDOW: u32 = 0x0800_0000;
const PROCESS_TERMINATE: u32 = 0x0001;
const PROCESS_QUERY_LIMITED_INFORMATION: u32 = 0x1000;
const STILL_ACTIVE: u32 = 259;
const WM_CLOSE: u32 = 0x0010;

#[link(name = "kernel32")]
unsafe extern "system" {
    fn K32EnumProcesses(ids: *mut u32, bytes: u32, needed: *mut u32) -> i32;
    fn OpenProcess(access: u32, inherit: i32, id: u32) -> *mut c_void;
    fn CloseHandle(handle: *mut c_void) -> i32;
    fn QueryFullProcessImageNameW(handle: *mut c_void, flags: u32, name: *mut u16, size: *mut u32) -> i32;
    fn GetExitCodeProcess(handle: *mut c_void, code: *mut u32) -> i32;
    fn TerminateProcess(handle: *mut c_void, code: u32) -> i32;
}

#[link(name = "user32")]
unsafe extern "system" {
    fn EnumWindows(callback: extern "system" fn(isize, isize) -> i32, data: isize) -> i32;
    fn GetWindowThreadProcessId(hwnd: isize, pid: *mut u32) -> u32;
    fn PostMessageW(hwnd: isize, message: u32, w: usize, l: isize) -> i32;
}

fn system_tool(relative: &str, fallback: &str) -> PathBuf {
    std::env::var_os("SystemRoot")
        .map(|root| PathBuf::from(root).join(relative))
        .filter(|p| p.is_file())
        .unwrap_or_else(|| PathBuf::from(fallback))
}

pub fn write_file(path: &Path, bytes: &[u8], progress: &mut dyn FnMut(u64)) -> Result<(), String> {
    let name = path.file_name().and_then(|n| n.to_str()).unwrap_or("file");
    let partial = path.with_file_name(format!("{name}.partial"));
    let written = (|| -> std::io::Result<()> {
        let mut file = fs::File::create(&partial)?;
        for chunk in bytes.chunks(256 * 1024) {
            file.write_all(chunk)?;
            progress(chunk.len() as u64);
        }
        file.sync_all()?;
        drop(file);
        fs::rename(&partial, path)
    })();
    written.map_err(|e| {
        let _ = fs::remove_file(&partial);
        format!("Could not write {}: {e}", path.display())
    })
}

pub fn write_uninstall_entry(values: &[(&str, RegValue)]) -> Result<(), String> {
    fn fail(e: impl std::fmt::Display) -> String {
        format!("Could not register Retrora in Installed apps: {e}")
    }
    let key = windows_registry::CURRENT_USER.create(plan::UNINSTALL_KEY).map_err(fail)?;
    for (name, value) in values {
        match value {
            RegValue::Text(text) => key.set_string(*name, text.as_str()),
            RegValue::Number(number) => key.set_u32(*name, *number),
            RegValue::List(items) => {
                let items: Vec<&str> = items.iter().map(String::as_str).collect();
                key.set_multi_string(*name, &items)
            }
        }
        .map_err(fail)?;
    }
    Ok(())
}

fn uninstall_key() -> Option<windows_registry::Key> {
    windows_registry::CURRENT_USER.open(plan::UNINSTALL_KEY).ok()
}

pub fn uninstall_entry_exists() -> bool {
    uninstall_key().is_some()
}

pub fn read_install_location() -> Option<PathBuf> {
    uninstall_key()
        .and_then(|key| key.get_string("InstallLocation").ok())
        .filter(|s| !s.trim().is_empty())
        .map(PathBuf::from)
}

pub fn read_list(name: &str) -> Option<Vec<String>> {
    uninstall_key().and_then(|key| key.get_multi_string(name).ok())
}

pub fn remove_uninstall_entry() -> Result<(), String> {
    if !uninstall_entry_exists() {
        return Ok(());
    }
    windows_registry::CURRENT_USER
        .remove_tree(plan::UNINSTALL_KEY)
        .map_err(|e| format!("Could not remove Retrora from Installed apps: {e}"))
}

pub fn create_shortcut(shortcut: &Shortcut) -> Result<(), String> {
    if let Some(parent) = shortcut.link.parent() {
        fs::create_dir_all(parent).map_err(|e| format!("Could not create {}: {e}", parent.display()))?;
    }
    let script = "$s = (New-Object -ComObject WScript.Shell).CreateShortcut($env:RETRORA_LNK); \
                  $s.TargetPath = $env:RETRORA_TARGET; $s.WorkingDirectory = $env:RETRORA_WORKDIR; \
                  $s.IconLocation = $env:RETRORA_ICON; $s.Description = 'Retrora'; $s.Save()";
    let output = Command::new(system_tool(r"System32\WindowsPowerShell\v1.0\powershell.exe", "powershell.exe"))
        .args(["-NoProfile", "-NonInteractive", "-ExecutionPolicy", "Bypass", "-Command", script])
        .env("RETRORA_LNK", &shortcut.link)
        .env("RETRORA_TARGET", &shortcut.target)
        .env("RETRORA_WORKDIR", &shortcut.working_dir)
        .env("RETRORA_ICON", &shortcut.icon)
        .stdin(Stdio::null())
        .creation_flags(CREATE_NO_WINDOW)
        .output()
        .map_err(|e| format!("Could not start PowerShell to create {}: {e}", shortcut.link.display()))?;
    if output.status.success() && shortcut.link.is_file() {
        return Ok(());
    }
    let said = String::from_utf8_lossy(&output.stderr);
    let first = said.lines().map(str::trim).find(|l| !l.is_empty()).unwrap_or("no error was reported");
    Err(format!("Could not create the shortcut {}: {first}", shortcut.link.display()))
}

fn process_path(pid: u32) -> Option<PathBuf> {
    let handle = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid) };
    if handle.is_null() {
        return None;
    }
    let mut buffer = vec![0u16; 32_768];
    let mut size = buffer.len() as u32;
    let ok = unsafe { QueryFullProcessImageNameW(handle, 0, buffer.as_mut_ptr(), &mut size) } != 0;
    unsafe { CloseHandle(handle) };
    ok.then(|| PathBuf::from(String::from_utf16_lossy(&buffer[..size as usize])))
}

fn all_process_ids() -> Vec<u32> {
    let mut ids = vec![0u32; 4096];
    loop {
        let bytes = (ids.len() * 4) as u32;
        let mut needed = 0u32;
        if unsafe { K32EnumProcesses(ids.as_mut_ptr(), bytes, &mut needed) } == 0 {
            return Vec::new();
        }
        if needed < bytes {
            ids.truncate(needed as usize / 4);
            return ids;
        }
        ids.resize(ids.len() * 2, 0);
    }
}

pub fn processes_in(dir: &Path) -> Vec<u32> {
    let me = std::process::id();
    all_process_ids()
        .into_iter()
        .filter(|&pid| pid != 0 && pid != me)
        .filter(|&pid| process_path(pid).is_some_and(|path| plan::is_inside(&path, dir)))
        .collect()
}

pub fn process_alive(pid: u32) -> bool {
    let handle = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid) };
    if handle.is_null() {
        return false;
    }
    let mut code = 0u32;
    let ok = unsafe { GetExitCodeProcess(handle, &mut code) } != 0;
    unsafe { CloseHandle(handle) };
    ok && code == STILL_ACTIVE
}

fn windows_of(pid: u32) -> Vec<isize> {
    struct Search {
        pid: u32,
        found: Vec<isize>,
    }
    extern "system" fn visit(hwnd: isize, data: isize) -> i32 {
        let search = unsafe { &mut *(data as *mut Search) };
        let mut owner = 0u32;
        unsafe { GetWindowThreadProcessId(hwnd, &mut owner) };
        if owner == search.pid {
            search.found.push(hwnd);
        }
        1
    }
    let mut search = Search { pid, found: Vec::new() };
    unsafe { EnumWindows(visit, &mut search as *mut Search as isize) };
    search.found
}

pub fn close_processes(pids: &[u32], patience: Duration) -> Vec<u32> {
    for &pid in pids {
        for hwnd in windows_of(pid) {
            unsafe { PostMessageW(hwnd, WM_CLOSE, 0, 0) };
        }
    }
    let deadline = Instant::now() + patience;
    while Instant::now() < deadline && pids.iter().any(|&pid| process_alive(pid)) {
        std::thread::sleep(Duration::from_millis(200));
    }
    for &pid in pids.iter().filter(|&&pid| process_alive(pid)) {
        let handle = unsafe { OpenProcess(PROCESS_TERMINATE, 0, pid) };
        if !handle.is_null() {
            unsafe { TerminateProcess(handle, 1) };
            unsafe { CloseHandle(handle) };
        }
    }
    let deadline = Instant::now() + Duration::from_secs(3);
    while Instant::now() < deadline && pids.iter().any(|&pid| process_alive(pid)) {
        std::thread::sleep(Duration::from_millis(100));
    }
    pids.iter().copied().filter(|&pid| process_alive(pid)).collect()
}

/// Starts the installed launcher on its own: detached from this setup (and from a job the setup may run in, as when a browser
/// started it, so closing the setup cannot take the launcher with it). Waits a moment to see it is still running. The error
/// says what happened in words a player can act on (the owner, 2026-10-31: "open launcher when i click finish doesnt work").
pub fn run_wait(exe: &Path, dir: &Path, arg: &str) -> Result<(), String> {
    let status = Command::new(exe)
        .current_dir(dir)
        .arg(arg)
        .stdin(Stdio::null())
        .creation_flags(CREATE_NO_WINDOW)
        .status()
        .map_err(|e| format!("Could not start {}: {e}", exe.display()))?;
    if status.success() {
        Ok(())
    } else {
        Err(format!("{} {arg} failed with exit code {}.", exe.display(), status.code().unwrap_or(-1)))
    }
}

pub fn launch(exe: &Path, dir: &Path) -> Result<(), String> {
    const DETACHED_PROCESS: u32 = 0x0000_0008;
    const CREATE_NEW_PROCESS_GROUP: u32 = 0x0000_0200;
    const CREATE_BREAKAWAY_FROM_JOB: u32 = 0x0100_0000;
    if !exe.is_file() {
        return Err(format!(
            "Retrora is not at {}. If Windows Security removed it, restore it from Protection history and press Finish again.",
            exe.display()
        ));
    }
    let start = |flags: u32| Command::new(exe).current_dir(dir).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).creation_flags(flags).spawn();
    let mut child = start(DETACHED_PROCESS | CREATE_NEW_PROCESS_GROUP | CREATE_BREAKAWAY_FROM_JOB)
        // A job that does not allow breaking away refuses that flag; then it starts as an ordinary child.
        .or_else(|_| start(DETACHED_PROCESS | CREATE_NEW_PROCESS_GROUP))
        .map_err(|e| launch_problem(exe, &e))?;
    std::thread::sleep(Duration::from_millis(1500));
    match child.try_wait() {
        Ok(Some(status)) if !status.success() => Err(format!(
            "Retrora started and closed again at once (exit code {}). Start it from the Start menu or desktop shortcut; if it closes \
             again, the details are in launcher.log in Retrora's logs folder.",
            status.code().unwrap_or(-1)
        )),
        // Still running, or it handed over to a Retrora that was already open and ended cleanly.
        _ => Ok(()),
    }
}

/// What to tell the player when the launcher could not be started at all.
fn launch_problem(exe: &Path, error: &std::io::Error) -> String {
    match error.raw_os_error() {
        // ERROR_VIRUS_INFECTED, ERROR_VIRUS_DELETED: Windows Security stopped it.
        Some(225) | Some(226) => format!(
            "Windows Security stopped Retrora from starting ({}). It is a false alarm on a new, unsigned program: open Windows \
             Security, Protection history, and allow or restore it, then start Retrora from the Start menu.",
            exe.display()
        ),
        Some(5) => format!("Windows would not let setup start {} (access denied). Start Retrora from the Start menu.", exe.display()),
        _ => format!("Could not start {}: {error}", exe.display()),
    }
}

pub fn relaunch_from_temp(install_dir: &Path, silent: bool) -> Result<(), String> {
    let me = std::env::current_exe().map_err(|e| format!("Could not find the uninstaller itself: {e}"))?;
    let copy = std::env::temp_dir().join(format!("RetroraUninstall-{}.exe", std::process::id()));
    fs::copy(&me, &copy).map_err(|e| format!("Could not prepare the uninstaller in {}: {e}", copy.display()))?;
    let mut command = Command::new(&copy);
    command.arg("--uninstall").arg("--relaunched").arg("--dir").arg(install_dir);
    if silent {
        command.arg("--silent");
    }
    command.spawn().map(|_| ()).map_err(|e| {
        let _ = fs::remove_file(&copy);
        format!("Could not start the uninstaller: {e}")
    })
}

pub fn delete_after_exit(path: &Path) {
    // Schedule removal cleanly via Win32 `MoveFileExW` instead of spawning hidden `cmd.exe /c del`.
    const MOVEFILE_DELAY_UNTIL_REBOOT: u32 = 0x0000_0004;
    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn MoveFileExW(existing: *const u16, new_name: *const u16, flags: u32) -> i32;
    }
    let wide_path: Vec<u16> = path.to_string_lossy().encode_utf16().chain(std::iter::once(0)).collect();
    unsafe {
        let _ = MoveFileExW(wide_path.as_ptr(), std::ptr::null(), MOVEFILE_DELAY_UNTIL_REBOOT);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_shortcut_is_written_where_it_was_planned() {
        let dir = std::env::temp_dir().join(format!("retrora-setup-test-link-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        let target = system_tool(r"System32\notepad.exe", "notepad.exe");
        let shortcut = Shortcut {
            link: dir.join("nested").join(plan::SHORTCUT_FILE),
            target: target.clone(),
            working_dir: std::env::temp_dir(),
            icon: format!("{},0", target.display()),
        };
        create_shortcut(&shortcut).unwrap();
        let bytes = fs::read(&shortcut.link).unwrap();
        assert_eq!(&bytes[..4], &[0x4C, 0, 0, 0], "not a shell link");
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn our_own_process_is_never_reported_as_running_retrora() {
        let me = std::env::current_exe().unwrap();
        assert!(!processes_in(me.parent().unwrap()).contains(&std::process::id()));
        assert!(process_alive(std::process::id()));
    }
}
