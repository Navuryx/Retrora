//! Keeps an installed launcher up to date in place, so nobody downloads the setup again for a new version
//! (and nothing else is downloaded again: builds, settings and accounts live elsewhere and are not touched).
//!
//! The site publishes `latest.json` beside the downloads: the launcher's files with each one's SHA-256. At
//! start the launcher compares those with its own files and fetches only the ones that differ, checks
//! each against its hash, then swaps them in: a running program can be renamed on Windows, so the old
//! `Retrora.exe` becomes `Retrora.exe.old` and the new one takes its name. The new version runs from the
//! next start (or at once with "Restart"); the `.old` files are removed then.
//!
//! Only an installed launcher updates itself: one run from a build folder (`target\`) or one without
//! the files the setup installs beside it is left alone, as is a folder this user cannot write
//! (the machine-wide MSI, which its administrator updates). `RETRORA_NO_UPDATE=1` turns it off.

use std::path::{Path, PathBuf};
use std::sync::mpsc::Receiver;

use serde::Deserialize;
use sha2::{Digest, Sha256};

/// Whether this build updates itself at all (the `remote-updates` feature, on in a normal build). Off, it never reads a list of
/// files and stays the version its setup installed; the servers' notice (`notice`) still shows.
pub const REMOTE_UPDATES: bool = cfg!(feature = "remote-updates");
/// Whether an update may replace the in-game helper (`retrora-helper.dll`, the `helper-updates` feature). Off, the launcher still
/// updates itself, the server and its tools, and the helper stays the one its setup installed (the list's helper is skipped).
pub const HELPER_UPDATES: bool = cfg!(feature = "helper-updates");
/// The helper's name in the lists (`FILES`).
pub const HELPER_FILE: &str = "retrora-helper.dll";

/// Where the list of current files is published.
pub const MANIFEST_URL: &str = "https://retrora.org/downloads/update/latest.json";

/// The files the setup installs, and the only names an update may write.
pub const FILES: [&str; 3] = ["Retrora.exe", "retrora-server.exe", "retrora-helper.dll"];

/// Retrora's own 7-Zip (it unpacks RAR 7 archives, which a player's older 7-Zip cannot), kept current from a list of its own:
/// a launcher before 1.0.1 refuses a whole update that names a file outside [`FILES`], so these cannot go in `latest.json`.
pub const TOOLS_URL: &str = "https://retrora.org/downloads/update/tools.json";
pub const TOOL_FILES: [&str; 3] = ["7z.exe", "7z.dll", "7-Zip-License.txt"];

/// Retrora: Season 1 (Rust) (`native181/`) and the island heights it reads beside itself, kept current from a list of their own
/// for the same reason as the tools. A list that is not published yet is not an error: the launcher simply offers no Rust port.
pub const NATIVE_URL: &str = "https://retrora.org/downloads/update/native.json";
pub const NATIVE_FILES: [&str; 3] = ["Retrora181.exe", "heights-1.8.1.bin", "fortnite-lobby.exe"];

/// The Linux launcher's list (also what a Steam Deck runs), written by `tools/publish-update.ps1` from the Linux archive. Linux has
/// one file, as the Linux archive does: the launcher (`~/.local/bin/retrora` from `packaging/linux/install.sh`).
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
pub const LINUX_MANIFEST_URL: &str = "https://retrora.org/downloads/update/latest-linux.json";
pub const LINUX_FILES: [&str; 1] = ["retrora"];

/// The Linux local server (`retrora-server` beside the launcher, 2026-11-06), in a list of its own for the same reason as the
/// Windows tools: a Linux launcher before it refuses a whole `latest-linux.json` that names a file outside [`LINUX_FILES`].
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
pub const LINUX_SERVER_URL: &str = "https://retrora.org/downloads/update/latest-linux-server.json";
pub const LINUX_SERVER_FILES: [&str; 1] = ["retrora-server"];

/// The in-game helper for Proton / Wine on Linux (`retrora-helper.dll` beside the launcher), in a list of its own so older
/// Linux launchers that only know [`LINUX_FILES`] keep updating.
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
pub const LINUX_HELPER_URL: &str = "https://retrora.org/downloads/update/latest-linux-helper.json";
pub const LINUX_HELPER_FILES: [&str; 1] = ["retrora-helper.dll"];

/// The macOS launcher's list (2026-11-06, the owner: "linux and macos os can have remote updates"), written by
/// `tools/publish-update.ps1 -Mac` from the app the macOS build signed. Names are relative to the program's folder
/// (`Retrora.app/Contents/MacOS`), and they are **every file of the app**: the program, its Info.plist, its icon and its seal.
/// The app's signature covers all four, so an update that swapped only the program would leave a broken seal, and signing again
/// on the player's Mac would rewrite the program (its hash would never match the list again, and it would update at every start).
/// Swapping all four puts the build's own signed app in place, byte for byte.
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
pub const MAC_MANIFEST_URL: &str = "https://retrora.org/downloads/update/latest-macos.json";
/// The local server (`retrora-server`) is one of the app's files too (2026-11-06), beside the launcher in `Contents/MacOS`.
pub const MAC_FILES: [&str; 5] = ["retrora", "retrora-server", "../Info.plist", "../Resources/retrora.icns", "../_CodeSignature/CodeResources"];

/// Where Retrora Manual Update sends a player for a new version: this platform's downloads.
pub const DOWNLOADS_PAGE: &str = if cfg!(target_os = "macos") {
    "https://retrora.org/downloads#macos"
} else if cfg!(target_os = "linux") {
    "https://retrora.org/downloads#linux"
} else {
    "https://retrora.org/windows-downloads"
};

/// What updating means on this platform: its list, the files the list may write, the launcher's own file name, and a file that
/// must sit beside it for this to be an installed launcher (the setup's server on Windows). `None` where the launcher does not
/// update itself (any other system).
struct Platform {
    list: &'static str,
    files: &'static [&'static str],
    launcher: &'static str,
    beside: Option<&'static str>,
}

#[cfg(windows)]
const PLATFORM: Option<Platform> = Some(Platform { list: MANIFEST_URL, files: &FILES, launcher: "Retrora.exe", beside: Some("retrora-server.exe") });
#[cfg(target_os = "linux")]
const PLATFORM: Option<Platform> = Some(Platform { list: LINUX_MANIFEST_URL, files: &LINUX_FILES, launcher: "retrora", beside: None });
#[cfg(target_os = "macos")]
const PLATFORM: Option<Platform> = Some(Platform { list: MAC_MANIFEST_URL, files: &MAC_FILES, launcher: "retrora", beside: None });
#[cfg(not(any(windows, target_os = "linux", target_os = "macos")))]
const PLATFORM: Option<Platform> = None;

/// What Retrora's servers tell every launcher about updating (the admin panel's "Remote control", `GET /api/v1/launcher/update`):
/// updates paused (stay on this version), or another list of files to follow (an earlier version's, to roll back).
pub const CONTROL_URL: &str = "https://api.retrora.org/api/v1/launcher/update";
/// The service status with the admin's notice (`GET /api/v1/status`).
pub const STATUS_URL: &str = "https://api.retrora.org/api/v1/status";

#[derive(Debug, Default, PartialEq, Deserialize)]
pub struct Control {
    #[serde(default)]
    pub paused: bool,
    #[serde(default)]
    pub manifest_url: Option<String>,
}

impl Control {
    /// The list of files to read: `RETRORA_UPDATE_URL` (testing) first, then the servers' choice when it is https, then the usual one.
    pub fn manifest_url(&self, testing: Option<String>) -> String {
        testing
            .or_else(|| self.manifest_url.clone().filter(|u| u.starts_with("https://")))
            .unwrap_or_else(|| MANIFEST_URL.to_string())
    }
}

/// The servers' update instructions; none (update as usual) when they cannot be read.
fn control() -> Control {
    let url = std::env::var("RETRORA_UPDATE_CONTROL_URL").unwrap_or_else(|_| CONTROL_URL.to_string());
    fetch(&url).ok().and_then(|bytes| serde_json::from_slice(&bytes).ok()).unwrap_or_default()
}

/// The line every launcher shows at the top (maintenance, and the admin's notice), fetched on its own thread. Nothing is sent
/// when there is nothing to say or the servers cannot be reached.
pub fn notice() -> Receiver<String> {
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let url = std::env::var("RETRORA_STATUS_URL").unwrap_or_else(|_| STATUS_URL.to_string());
        if let Some(text) = fetch(&url).ok().and_then(|bytes| serde_json::from_slice::<serde_json::Value>(&bytes).ok()).map(|doc| notice_text(&doc)) {
            if !text.is_empty() {
                let _ = tx.send(text);
            }
        }
    });
    rx
}

/// Retrora Manual Update's own check (the owner, 2026-11-01: "make sure it can auto check if there is a new version"): the version the
/// published list names, when it is newer than this launcher. The player is only told; nothing is downloaded or changed.
pub fn newer_version() -> Receiver<String> {
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let list = std::env::var("RETRORA_UPDATE_URL").ok().unwrap_or_else(|| PLATFORM.as_ref().map_or(MANIFEST_URL, |p| p.list).to_string());
        if let Some(manifest) = fetch(&list).ok().and_then(|bytes| serde_json::from_slice::<Manifest>(&bytes).ok()) {
            if is_newer(&manifest.version, env!("CARGO_PKG_VERSION")) {
                let _ = tx.send(manifest.version);
            }
        }
    });
    rx
}

/// Whether version `published` (`1.0.15`, or a list's `linux-1.0.15`) comes after `own`, number by number.
pub fn is_newer(published: &str, own: &str) -> bool {
    let numbers = |v: &str| -> Vec<u64> {
        let v = v.trim_start_matches(|c: char| !c.is_ascii_digit());
        v.split(|c: char| !c.is_ascii_digit()).filter(|p| !p.is_empty()).filter_map(|p| p.parse().ok()).collect()
    };
    let (p, o) = (numbers(published), numbers(own));
    !p.is_empty() && p > o
}

/// The notice for a status document: the maintenance message first, then the admin's notice.
pub fn notice_text(doc: &serde_json::Value) -> String {
    let mut parts = Vec::new();
    if doc["maintenance"].as_bool() == Some(true) {
        let message = doc["message"].as_str().unwrap_or("").trim();
        parts.push(if message.is_empty() { "Retrora is down for maintenance.".to_string() } else { message.to_string() });
    }
    if let Some(notice) = doc["notice"].as_str().map(str::trim).filter(|n| !n.is_empty()) {
        parts.push(notice.to_string());
    }
    parts.join("  ")
}

#[derive(Debug, Deserialize)]
pub struct Manifest {
    pub version: String,
    pub files: Vec<Entry>,
}

#[derive(Debug, Deserialize)]
pub struct Entry {
    pub name: String,
    pub url: String,
    pub sha256: String,
    pub size: u64,
}

#[derive(Debug, PartialEq, Eq)]
pub enum Outcome {
    UpToDate,
    /// The new files are in place; they run from the next start.
    Updated { version: String, files: Vec<String> },
}

/// The folder of an installed launcher, or `None` when this copy should not update itself.
pub fn install_dir() -> Option<PathBuf> {
    if !REMOTE_UPDATES || PLATFORM.is_none() {
        return None;
    }
    if std::env::var("RETRORA_NO_UPDATE").is_ok_and(|v| v.trim() == "1") {
        return None;
    }
    let platform = PLATFORM.as_ref()?;
    let exe = std::env::current_exe().ok()?;
    let dir = exe.parent()?.to_path_buf();
    // On a Mac only the program inside an app (`Retrora.app/Contents/MacOS`) is an installed launcher: that is what the .dmg
    // installs, and the app's other files are what [`MAC_FILES`] names around it.
    if cfg!(target_os = "macos") && app_bundle(&dir).is_none() {
        return None;
    }
    installed_as(&exe, &dir, platform.launcher, platform.beside).then_some(dir)
}

/// The app a launcher folder belongs to: `X.app` for `X.app/Contents/MacOS`, or `None` for any other folder.
pub fn app_bundle(dir: &Path) -> Option<PathBuf> {
    let contents = dir.parent().filter(|_| dir.file_name().is_some_and(|n| n == "MacOS"))?;
    let app = contents.parent().filter(|_| contents.file_name().is_some_and(|n| n == "Contents"))?;
    app.extension().is_some_and(|e| e.eq_ignore_ascii_case("app")).then(|| app.to_path_buf())
}

#[cfg(test)]
fn installed(exe: &Path, dir: &Path) -> bool {
    installed_as(exe, dir, "Retrora.exe", Some("retrora-server.exe"))
}

fn installed_as(exe: &Path, dir: &Path, launcher: &str, beside: Option<&str>) -> bool {
    let from_a_build = exe.components().any(|c| c.as_os_str().eq_ignore_ascii_case("target"));
    let named = exe.file_name().is_some_and(|n| n.eq_ignore_ascii_case(launcher));
    let beside = beside.is_none_or(|name| dir.join(name).is_file());
    !from_a_build && named && beside && writable(dir)
}

fn writable(dir: &Path) -> bool {
    let probe = dir.join(".retrora-update-probe");
    let ok = std::fs::write(&probe, b"").is_ok();
    let _ = std::fs::remove_file(&probe);
    ok
}

/// Removes what an earlier update left behind (`*.old`, unfinished `*.new`); a file still in use stays for next time.
pub fn clean(dir: &Path) {
    for name in FILES
        .iter()
        .chain(TOOL_FILES.iter())
        .chain(LINUX_FILES.iter())
        .chain(LINUX_SERVER_FILES.iter())
        .chain(LINUX_HELPER_FILES.iter())
        .chain(MAC_FILES.iter())
    {
        for leftover in [format!("{name}.old"), format!("{name}.new")] {
            let _ = std::fs::remove_file(dir.join(leftover));
        }
    }
}

pub fn sha256_hex(bytes: &[u8]) -> String {
    Sha256::digest(bytes).iter().map(|b| format!("{b:02x}")).collect()
}

fn file_hash(path: &Path) -> Option<String> {
    std::fs::read(path).ok().map(|bytes| sha256_hex(&bytes))
}

/// Brings `dir` up to the manifest. `fetch` returns a URL's bytes (injected so tests need no network).
///
/// Every changed file is downloaded and checked before any is swapped in, so a failed download leaves the
/// launcher as it was rather than half old and half new.
pub fn apply(dir: &Path, manifest: &Manifest, fetch: &dyn Fn(&str) -> Result<Vec<u8>, String>) -> Result<Outcome, String> {
    let kept: &[&str] = if HELPER_UPDATES { &[] } else { &[HELPER_FILE] };
    apply_except(dir, manifest, fetch, PLATFORM.as_ref().map_or(&FILES[..], |p| p.files), kept)
}

/// [`apply`] for a list that may write only `allowed`.
pub fn apply_only(dir: &Path, manifest: &Manifest, fetch: &dyn Fn(&str) -> Result<Vec<u8>, String>, allowed: &[&str]) -> Result<Outcome, String> {
    apply_except(dir, manifest, fetch, allowed, &[])
}

/// [`apply_only`], leaving the files named in `kept` as they are even when the list has another version of them (a build without
/// helper updates keeps its setup's helper).
pub fn apply_except(dir: &Path, manifest: &Manifest, fetch: &dyn Fn(&str) -> Result<Vec<u8>, String>, allowed: &[&str], kept: &[&str]) -> Result<Outcome, String> {
    let mut staged = Vec::new();
    for entry in &manifest.files {
        if !allowed.contains(&entry.name.as_str()) {
            return Err(format!("the update names a file it may not write: {}", entry.name));
        }
        if kept.contains(&entry.name.as_str()) {
            continue;
        }
        let want = entry.sha256.to_ascii_lowercase();
        if file_hash(&dir.join(&entry.name)).as_deref() == Some(want.as_str()) {
            continue;
        }
        let bytes = fetch(&entry.url)?;
        if bytes.len() as u64 != entry.size || sha256_hex(&bytes) != want {
            return Err(format!("{} did not download intact; try again later", entry.name));
        }
        let new = dir.join(format!("{}.new", entry.name));
        std::fs::write(&new, &bytes).map_err(|e| format!("couldn't save {}: {e}", new.display()))?;
        // A program on Linux runs only with its execute bit, which a written file does not get.
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&new, std::fs::Permissions::from_mode(0o755)).map_err(|e| format!("couldn't make {} runnable: {e}", new.display()))?;
        }
        staged.push(entry.name.clone());
    }
    if staged.is_empty() {
        return Ok(Outcome::UpToDate);
    }
    for name in &staged {
        let (current, old, new) = (dir.join(name), dir.join(format!("{name}.old")), dir.join(format!("{name}.new")));
        let _ = std::fs::remove_file(&old);
        if current.exists() {
            std::fs::rename(&current, &old).map_err(|e| format!("couldn't set {name} aside: {e}"))?;
        }
        if let Err(e) = std::fs::rename(&new, &current) {
            let _ = std::fs::rename(&old, &current);
            return Err(format!("couldn't put the new {name} in place: {e}"));
        }
        // Inside a Mac app no set-aside file may stay: the seal lists the app's files, and an extra one breaks it. macOS lets a
        // running program's file go (it runs on until it ends).
        if cfg!(target_os = "macos") {
            let _ = std::fs::remove_file(&old);
        }
    }
    Ok(Outcome::Updated { version: manifest.version.clone(), files: staged })
}

fn fetch(url: &str) -> Result<Vec<u8>, String> {
    let client = crate::net::client()?;
    let response = client.get(url).send().map_err(|e| format!("update: {e}"))?;
    if !response.status().is_success() {
        return Err(format!("update: HTTP {}", response.status()));
    }
    response.bytes().map(|b| b.to_vec()).map_err(|e| format!("update: {e}"))
}

/// Checks for an update on its own thread, when this is an installed launcher. `None` when it is not.
pub fn start() -> Option<Receiver<Result<Outcome, String>>> {
    let dir = install_dir()?;
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        clean(&dir);
        let control = control();
        if control.paused {
            crate::applog::info("update", "paused by Retrora's servers");
            let _ = tx.send(Ok(Outcome::UpToDate));
            return;
        }
        // `RETRORA_UPDATE_URL` points the check at another list (a local copy, for testing an update end to end). The servers'
        // rollback list is a Windows list, so the other platforms keep their own.
        let testing = std::env::var("RETRORA_UPDATE_URL").ok();
        let url = match PLATFORM.as_ref() {
            Some(platform) if platform.list != MANIFEST_URL => testing.unwrap_or_else(|| platform.list.to_string()),
            _ => control.manifest_url(testing),
        };
        let result = fetch(&url)
            .and_then(|bytes| serde_json::from_slice::<Manifest>(&bytes).map_err(|e| format!("update: {e}")))
            .and_then(|manifest| apply(&dir, &manifest, &fetch));
        // The Linux local server and helper, from their own lists; like the Windows tools, a failure only means the next start tries again.
        if cfg!(target_os = "linux") {
            if let Err(e) = fetch(LINUX_SERVER_URL)
                .and_then(|bytes| serde_json::from_slice::<Manifest>(&bytes).map_err(|e| format!("update: {e}")))
                .and_then(|manifest| apply_only(&dir, &manifest, &fetch, &LINUX_SERVER_FILES))
            {
                crate::applog::info("update", format!("local server: {e}"));
            }
            if let Err(e) = fetch(LINUX_HELPER_URL)
                .and_then(|bytes| serde_json::from_slice::<Manifest>(&bytes).map_err(|e| format!("update: {e}")))
                .and_then(|manifest| apply_only(&dir, &manifest, &fetch, &LINUX_HELPER_FILES))
            {
                crate::applog::info("update", format!("helper: {e}"));
            }
        }
        if !cfg!(windows) {
            let _ = tx.send(result);
            return;
        }
        // The tools need no restart; a failure only means the next start tries again.
        if let Err(e) = fetch(TOOLS_URL)
            .and_then(|bytes| serde_json::from_slice::<Manifest>(&bytes).map_err(|e| format!("update: {e}")))
            .and_then(|manifest| apply_only(&dir, &manifest, &fetch, &TOOL_FILES))
        {
            crate::applog::warn("update", format!("tools: {e}"));
        }
        if let Err(e) = fetch(NATIVE_URL)
            .and_then(|bytes| serde_json::from_slice::<Manifest>(&bytes).map_err(|e| format!("update: {e}")))
            .and_then(|manifest| apply_only(&dir, &manifest, &fetch, &NATIVE_FILES))
        {
            crate::applog::info("update", format!("Season 1 (Rust): {e}"));
        }
        let _ = tx.send(result);
    });
    Some(rx)
}

/// Starts the launcher again from its (now updated) file and ends this one.
pub fn restart() -> Result<(), String> {
    crate::rac::stop_if_running();
    let exe = std::env::current_exe().map_err(|e| e.to_string())?;
    // After the swap `current_exe` may name the `.old` file; the program to start is the one with the real name.
    let name = PLATFORM.as_ref().map_or("Retrora.exe", |p| p.launcher);
    let exe = exe.parent().map(|d| d.join(name)).filter(|p| p.is_file()).unwrap_or(exe);
    std::process::Command::new(exe).spawn().map_err(|e| format!("couldn't restart: {e}"))?;
    std::process::exit(0);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_program_inside_a_mac_app_counts_as_installed() {
        let inside = Path::new("/Applications/Retrora.app/Contents/MacOS");
        assert_eq!(app_bundle(inside), Some(PathBuf::from("/Applications/Retrora.app")));
        assert_eq!(app_bundle(Path::new("/Applications/Retrora Manual Update.app/Contents/MacOS")), Some(PathBuf::from("/Applications/Retrora Manual Update.app")));
        assert_eq!(app_bundle(Path::new("/Users/me/Downloads")), None, "a loose program");
        assert_eq!(app_bundle(Path::new("/Applications/Retrora.app/Contents")), None);
        assert_eq!(app_bundle(Path::new("/Users/me/Retrora/Contents/MacOS")), None, "not an app");
        assert_eq!(MAC_FILES[0], "retrora", "the program the app runs (Info.plist CFBundleExecutable)");
    }

    #[test]
    fn a_mac_update_swaps_every_file_of_the_app_beside_the_program() {
        // The program's folder inside a stand-in app: the list's ../ names land in Contents, as on a Mac.
        let app = std::env::temp_dir().join(format!("retrora-mac-update-{}", std::process::id())).join("Retrora.app");
        let dir = app.join("Contents/MacOS");
        for sub in ["MacOS", "Resources", "_CodeSignature"] {
            std::fs::create_dir_all(app.join("Contents").join(sub)).unwrap();
        }
        for name in MAC_FILES {
            std::fs::write(dir.join(name), b"old").unwrap();
        }
        let files = MAC_FILES
            .iter()
            .map(|name| Entry { name: name.to_string(), url: format!("https://x/{name}"), sha256: sha256_hex(name.as_bytes()), size: name.len() as u64 })
            .collect();
        let manifest = Manifest { version: "macos-1.0.15".into(), files };
        let fetch = |url: &str| Ok(url.trim_start_matches("https://x/").as_bytes().to_vec());
        assert!(matches!(apply_only(&dir, &manifest, &fetch, &MAC_FILES).unwrap(), Outcome::Updated { .. }));
        for name in MAC_FILES {
            assert_eq!(std::fs::read(dir.join(name)).unwrap(), name.as_bytes(), "{name} is the build's");
        }
        assert_eq!(std::fs::read(app.join("Contents/Info.plist")).unwrap(), b"../Info.plist");
        assert_eq!(apply_only(&dir, &manifest, &fetch, &MAC_FILES).unwrap(), Outcome::UpToDate, "no update loop: the next start matches the list");
        let _ = std::fs::remove_dir_all(app.parent().unwrap());
    }

    #[test]
    fn the_servers_can_pause_updates_or_point_at_another_list() {
        let none: Control = serde_json::from_str("{}").unwrap();
        assert_eq!((none.paused, none.manifest_url(None)), (false, MANIFEST_URL.to_string()));
        let rollback: Control = serde_json::from_str(r#"{"manifest_url":"https://retrora.org/downloads/update/2026.10.20.1200/latest.json"}"#).unwrap();
        assert!(rollback.manifest_url(None).contains("2026.10.20.1200"));
        assert_eq!(rollback.manifest_url(Some("http://127.0.0.1/latest.json".into())), "http://127.0.0.1/latest.json", "a test list wins");
        let plain: Control = serde_json::from_str(r#"{"manifest_url":"http://example.com/latest.json"}"#).unwrap();
        assert_eq!(plain.manifest_url(None), MANIFEST_URL, "only https lists are followed");
        assert!(serde_json::from_str::<Control>(r#"{"paused":true}"#).unwrap().paused);
        assert_eq!(notice_text(&serde_json::json!({ "maintenance": true, "message": "Back at 6", "notice": "New skins!" })), "Back at 6  New skins!");
        assert_eq!(notice_text(&serde_json::json!({ "maintenance": false, "message": "", "notice": "" })), "");
    }

    fn folder(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("retrora-update-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn manifest(files: &[(&str, &[u8])]) -> Manifest {
        Manifest {
            version: "2".into(),
            files: files.iter().map(|(name, bytes)| Entry { name: name.to_string(), url: format!("https://x/{name}"), sha256: sha256_hex(bytes), size: bytes.len() as u64 }).collect(),
        }
    }

    #[test]
    fn only_changed_files_are_fetched_and_the_old_ones_are_set_aside() {
        let dir = folder("changed");
        std::fs::write(dir.join("Retrora.exe"), b"old launcher").unwrap();
        std::fs::write(dir.join("retrora-server.exe"), b"same server").unwrap();
        let m = manifest(&[("Retrora.exe", b"new launcher"), ("retrora-server.exe", b"same server")]);
        let fetched = std::cell::RefCell::new(Vec::new());
        let fetch = |url: &str| {
            fetched.borrow_mut().push(url.to_string());
            Ok(b"new launcher".to_vec())
        };
        let outcome = apply(&dir, &m, &fetch).unwrap();
        assert_eq!(outcome, Outcome::Updated { version: "2".into(), files: vec!["Retrora.exe".into()] });
        assert_eq!(*fetched.borrow(), vec!["https://x/Retrora.exe".to_string()]);
        assert_eq!(std::fs::read(dir.join("Retrora.exe")).unwrap(), b"new launcher");
        assert_eq!(std::fs::read(dir.join("Retrora.exe.old")).unwrap(), b"old launcher");
        assert_eq!(apply(&dir, &m, &fetch).unwrap(), Outcome::UpToDate);
        clean(&dir);
        assert!(!dir.join("Retrora.exe.old").exists());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_damaged_download_changes_nothing() {
        let dir = folder("damaged");
        std::fs::write(dir.join("Retrora.exe"), b"old launcher").unwrap();
        let m = manifest(&[("Retrora.exe", b"new launcher")]);
        let error = apply(&dir, &m, &|_| Ok(b"new launcheR".to_vec())).unwrap_err();
        assert!(error.contains("did not download intact"), "{error}");
        assert_eq!(std::fs::read(dir.join("Retrora.exe")).unwrap(), b"old launcher");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn an_update_cannot_write_other_files() {
        let dir = folder("names");
        let m = manifest(&[("..\\evil.exe", b"x")]);
        assert!(apply(&dir, &m, &|_| Ok(b"x".to_vec())).is_err());
        assert!(!dir.join("..\\evil.exe").exists());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_newer_published_version_is_told_apart() {
        assert!(is_newer("1.0.15", "1.0.14"));
        assert!(is_newer("1.1.0", "1.0.14"));
        assert!(is_newer("linux-1.0.15", "1.0.14"));
        assert!(!is_newer("1.0.14", "1.0.14"));
        assert!(!is_newer("1.0.9", "1.0.14"), "numbers, not text");
        assert!(!is_newer("", "1.0.14"));
    }

    #[test]
    fn a_build_without_helper_updates_keeps_its_setups_helper() {
        let dir = folder("kept");
        std::fs::write(dir.join("Retrora.exe"), b"old launcher").unwrap();
        std::fs::write(dir.join(HELPER_FILE), b"setup helper").unwrap();
        let m = manifest(&[("Retrora.exe", b"new launcher"), (HELPER_FILE, b"new helper")]);
        let fetch = |url: &str| Ok(if url.ends_with(".dll") { b"new helper".to_vec() } else { b"new launcher".to_vec() });
        let outcome = apply_except(&dir, &m, &fetch, &FILES, &[HELPER_FILE]).unwrap();
        assert_eq!(outcome, Outcome::Updated { version: "2".into(), files: vec!["Retrora.exe".into()] });
        assert_eq!(std::fs::read(dir.join(HELPER_FILE)).unwrap(), b"setup helper");
        // A normal build takes both.
        assert_eq!(apply_only(&dir, &m, &fetch, &FILES).unwrap(), Outcome::Updated { version: "2".into(), files: vec![HELPER_FILE.into()] });
        assert_eq!(std::fs::read(dir.join(HELPER_FILE)).unwrap(), b"new helper");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_launcher_run_from_a_build_folder_does_not_update() {
        let dir = folder("installed");
        std::fs::write(dir.join("retrora-server.exe"), b"s").unwrap();
        assert!(installed(&dir.join("Retrora.exe"), &dir));
        assert!(!installed(&dir.join("target").join("release").join("retrora.exe"), &dir));
        assert!(!installed(&dir.join("Retrora-Portable.exe"), &dir));
        std::fs::remove_file(dir.join("retrora-server.exe")).unwrap();
        assert!(!installed(&dir.join("Retrora.exe"), &dir));
        let _ = std::fs::remove_dir_all(&dir);
    }
}
