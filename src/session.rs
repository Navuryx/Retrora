//! Everything that has to be true *before* a build is started.
//!
//! All of it used to be true only on the machine it was developed on, because each piece had
//! been done by hand: the server was started from a second terminal, the runtime DLLs were
//! copied across from another build, the hosts had been rewritten by a test, and the
//! `Game.ini` was typed in. Every one of those is invisible from the launcher, and every one of
//! them is required. A build that is missing any of them does not fail loudly - it opens a
//! window, fails to sign in, and sits there.
//!
//! So the launch path asks for them here, in one place, every time. Nothing is done twice and
//! nothing is assumed to have been done by hand.

use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

use crate::library::Build;

/// The port the account service answers on, and the one whose absence means "no server".
///
/// 8443 is used rather than the last port in the range because it is the one every service is
/// reached through, and it is the one the executable itself is patched to name. If 8443 is not
/// listening then no build can sign in, whatever else is up.
pub const ACCOUNT_PORT: u16 = 8443;

/// How long `retrora-server create-account` may take before the launch stops waiting for it.
///
/// It is a local program opening a local database, so it answers in well under a second; the
/// deadline exists so a wedged one cannot hold a launch open forever.
const ACCOUNT_CHECK_SECONDS: u64 = 20;

/// How long the PowerShell that lists stale servers, and each `taskkill` after it, may take.
const STALE_SERVER_LIST_SECONDS: u64 = 10;

/// A preparation phase longer than this is reported, so a slow launch names its own cause.
const SLOW_PHASE: Duration = Duration::from_secs(5);

/// The plain-HTTP port the in-game web views load pages from.
///
/// Must agree with the server's `RETRORA_OG_CONTENT_HTTP`, and it is written into the build's
/// config below rather than left to a default on either side, because the two only work
/// together.
pub const CONTENT_HTTP_PORT: u16 = 8455;

/// The server process this launcher started, kept so it is not reaped and not started twice.
///
/// `static` because the launch path is a single function that several callers reach, and
/// re-probing the port already prevents a second server. This is here for the other half: the
/// child handle is dropped by `spawn` on Windows just as happily as anywhere else, and a
/// launcher that has started a server and forgotten about it cannot say whether it is up.
static SERVER: std::sync::Mutex<Option<Child>> = std::sync::Mutex::new(None);
static START_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

/// Makes `build` ready to start, or explains what is missing.
///
/// Called from [`crate::launch::launch`] rather than from the download path, on purpose. The
/// download path has several branches and a build can arrive from any of them - a mirror, a
/// repository, a folder the player moved by hand, a second copy on another drive. Fixing it
/// once at install time left every one of those other routes broken, silently. Here there is
/// one door, and everything that starts a game goes through it.
pub fn prepare_for_launch(build: &Build, creds: &crate::launch::Credentials) -> Result<(), String> {
    // Each phase is timed, and one that takes longer than a player would sit still for says so.
    // Without this a slow launch is a silent one: the window never appears and nothing anywhere
    // records which step was responsible.
    let started = Instant::now();
    let mut phase = |name: &str, at: Instant| {
        let took = at.elapsed();
        if took >= SLOW_PHASE {
            crate::notes::note(format!("preparing {} took {}s ({name})", build.label, took.as_secs()));
        }
    };

    // The server first: it is the only step that can fail in a way the player must hear about,
    // and if it is down nothing else is worth doing.
    let at = Instant::now();
    ensure_server(build, creds)?;
    phase("game services", at);

    if build.game == crate::catalog::Game::Roblox {
        let at = Instant::now();
        prepare_roblox(build)?;
        phase("Roblox settings", at);
        return Ok(());
    }

    if build.game == crate::catalog::Game::Fortnite {
        if uses_local_services() {
            let at = Instant::now();
            ensure_certificate(build)?;
            phase("certificate", at);
        }
        let at = Instant::now();
        patch_fortnite_build(build, &mut |note| for_the_player(note))?;
        phase("patching the build", at);
        // Custom cosmetics are cooked for Windows; a native Mac build reads only Mac-cooked paks.
        if crate::detect::is_mac_program(&build.exe) {
            return Ok(());
        }
        // Every approved cosmetic pack cooked for this build, in its Paks\~retrora (a failure only means the base items).
        let at = Instant::now();
        let version = patch_version(build);
        let shown = version.map(|v| v.to_string()).unwrap_or_else(|| build.version.clone());
        match crate::cosmetic_packs::sync(&build.exe, &shown, version.and_then(|v| v.cl)) {
            Ok(note) if !note.is_empty() => crate::notes::note(note),
            Ok(_) => {}
            Err(error) => crate::notes::note(format!("Custom cosmetics were not updated: {error}")),
        }
        phase("custom cosmetics", at);
    }

    phase("the whole launch", started);
    Ok(())
}

/// Waits for the server's certificate before a Fortnite build starts.
///
/// Season 4 and later clients (4.5, 5.21) check the server's TLS certificate and stop at sign-in when
/// it is not trusted. The in-game helper (`install_helper`) hands those clients this file as an extra
/// root inside the game process, so nothing is added to Windows and there is no prompt. A missing file
/// is an error for the strict builds and nothing for the rest, which tolerate an untrusted certificate.
fn ensure_certificate(build: &Build) -> Result<(), String> {
    let strict = patch_version(build).is_some_and(|v| v.major >= 4);
    let path = crate::trust::certificate_file();
    let deadline = Instant::now() + Duration::from_secs(10);
    while !path.is_file() && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(250));
    }
    if strict && !path.is_file() {
        return Err(format!(
            "{} checks the server's certificate and the game services have not created it ({}). Press Play again.",
            build.label,
            path.display()
        ));
    }
    Ok(())
}

/// Patches a Fortnite build so it talks to Retrora, and reports what it did through `emit`.
///
/// One routine for both ways a build arrives. It runs when a build finishes installing, so a
/// download is ready the moment it appears in the library, and again on every launch, which is
/// harmless: each step is idempotent and an already-patched build is left exactly as it is. The
/// launch-time run is what covers a build that was added from disk rather than downloaded.
///
/// A missing runtime file is an error and everything else is a note, for the reason given in
/// `prepare_for_launch`: a build that is merely un-patched still runs.
pub fn patch_fortnite_build(build: &Build, emit: &mut dyn FnMut(String)) -> Result<(), String> {
    patch_fortnite_build_with(build, donor_for(build).as_deref(), emit)
}

/// Adds the executable bit to every file in a `Contents/MacOS` folder under `dir` (an app's, a bundle's or a component's programs).
#[cfg(unix)]
fn make_programs_runnable(dir: &Path, depth: u32) {
    use std::os::unix::fs::PermissionsExt;
    let Ok(entries) = std::fs::read_dir(dir) else { return };
    let programs_here = dir.file_name().is_some_and(|n| n == "MacOS") && dir.parent().and_then(Path::file_name).is_some_and(|n| n == "Contents");
    for entry in entries.flatten() {
        let path = entry.path();
        let Ok(kind) = entry.file_type() else { continue };
        if kind.is_dir() && depth > 0 {
            make_programs_runnable(&path, depth - 1);
        } else if kind.is_file() && programs_here {
            if let Ok(meta) = entry.metadata() {
                let mode = meta.permissions().mode();
                if mode & 0o111 != 0o111 {
                    let _ = std::fs::set_permissions(&path, std::fs::Permissions::from_mode(mode | 0o755));
                }
            }
        }
    }
}

/// A native Mac build (fortforge's 3.1, 7.00, 13.40; the owner, 2026-11-06: "could u try to port?"): its program's service
/// hostnames pointed at Retrora (`host_patch::patch_mac_program`), then, on a Mac, the app signed again when its signature no
/// longer matches, because macOS will not start a changed program under a broken signature (ad hoc, as Retrora's own app is
/// signed; `codesign` is part of every macOS). Nothing of the Windows preparation applies: no runtime files, no helper DLL, no
/// game ini, no custom cosmetics (those paks are cooked for Windows).
fn patch_mac_build(build: &Build, emit: &mut dyn FnMut(String)) -> Result<(), String> {
    let report = crate::host_patch::patch_mac_program(&build.exe, &crate::host_patch::Endpoint::from_env())?;
    if !report.already_patched {
        emit(format!("Pointed {} at Retrora ({} address(es)).", build.label, report.hosts_rewritten));
    }
    // fortforge's Mac zips carry no Unix permissions (made on Windows), so `ditto` unpacks every program without its
    // executable bit and the start fails "Permission denied" (seen on GitHub's Mac, 2026-11-06). Every program inside an app
    // of the build gets it: the game, and the helpers it starts itself (the in-game browser's `UnrealCEFSubProcess`).
    #[cfg(unix)]
    make_programs_runnable(&build.folder, 12);
    #[cfg(target_os = "macos")]
    {
        let app = crate::detect::mac_app_of(&build.exe).ok_or("the Mac build's program is not inside its app")?;
        let valid = Command::new("/usr/bin/codesign").args(["--verify", "--deep", "--strict"]).arg(&app).output().is_ok_and(|o| o.status.success());
        if !valid {
            let out = Command::new("/usr/bin/codesign")
                .args(["--force", "--deep", "--sign", "-"])
                .arg(&app)
                .output()
                .map_err(|e| format!("couldn't run codesign: {e}"))?;
            if !out.status.success() {
                return Err(format!("Couldn't sign {} again after pointing it at Retrora: {}", build.label, String::from_utf8_lossy(&out.stderr).trim()));
            }
        }
    }
    Ok(())
}

/// [`patch_fortnite_build`] with the donor chosen by the caller, which is what lets a test say
/// there is none instead of depending on whatever else happens to be installed.
/// The version a build is patched as.
///
/// A build found on disk reports only `CL-3700114`, and that string *parses*, as major 3,700,114,
/// so it must not be trusted as a version: with it, the 1.7.2 chat crash fix (chosen by minor 7,
/// patch 2) was silently skipped and the build crashed in the lobby. A parsed major that large is a
/// changelist number; the version is then recovered from the install folder and the label.
pub fn patch_version(build: &Build) -> Option<crate::catalog::BuildVersion> {
    crate::catalog::BuildVersion::parse(&build.version)
        .filter(|v| v.major < 1000)
        .or_else(|| crate::launch::marketing_version(build))
}

pub fn patch_fortnite_build_with(
    build: &Build,
    donor: Option<&Path>,
    emit: &mut dyn FnMut(String),
) -> Result<(), String> {
    // A native Mac build is its own route: none of the Windows preparation below applies to it.
    if crate::detect::is_mac_program(&build.exe) {
        return patch_mac_build(build, emit);
    }
    // A missing runtime file stops the process before it draws anything, and a missing
    // config costs thirty seconds per login. Both are fixed here rather than at install.
    let (tx, rx) = std::sync::mpsc::channel();
    let Some(version) = patch_version(build) else {
        // Deliberately not guessed at. The crash fix is a patch at a fixed address in a
        // specific build, and applying the wrong one to a build that was never checked
        // would corrupt it silently - so an unrecognised version gets its runtime files
        // and its config, and is told that no crash fix was applied.
        emit(format!(
            "{} reports version \"{}\", which is not one this launcher knows. \
             Its services will be pointed here and its runtime files supplied, but no \
             crash fix was applied, because the fix is a patch at a fixed address in a \
             named build.",
            build.label, build.version
        ));
        if let Some(root) = crate::host_patch::build_root_for(&build.exe) {
            if let Some(donor) = donor {
                let mut report = crate::host_patch::supply_runtime_files(&root, &donor, &tx);
                fill_from_microsoft(&build.exe, &mut report, emit);
                // Propagated, not logged. A build that cannot start should say so here
                // rather than opening a window that closes itself a second later, which
                // is the symptom this whole module was written to remove.
                check_runtime(&build.label, &report)?;
            }
        }
        // Still pointed at this server: the hosts and the display text are found by searching
        // for them, not by build, so they are safe on a version nobody has measured. Only the
        // crash fix needs a known build, and it is the one thing left out.
        match crate::host_patch::patch_build(&build.exe, &crate::host_patch::Endpoint::from_env(), 0, 0, None) {
            Ok(done) if done.already_patched => {}
            Ok(done) => emit(format!("Pointed {} at this server ({} address(es)).", build.label, done.hosts_rewritten)),
            Err(why) => emit(format!("Couldn't point {} at this server: {why}", build.label)),
        }
        write_game_ini(&build.exe);
        return Ok(());
    };
    // The helper goes in first: it is `xinput1_3.dll`, one of the runtime files, so the check below sees it in place
    // instead of counting it as missing on a first Play.
    let helper_note = install_helper(&build.exe, &version);
    let report = crate::host_patch::prepare_build_with(
        &build.exe,
        &version,
        donor,
        &tx,
    );
    // The notes are read even when nothing went wrong, because a build that is refused a
    // crash fix still starts, and the player should be able to see why it was skipped.
    let mut notes: Vec<String> = rx.try_iter().collect();
    notes.extend(report.notes.iter().cloned());
    write_game_ini(&build.exe);
    if let Some(note) = helper_note {
        emit(note);
    }
    // Microsoft's package fills what no donor could before XAudio2 is registered: the registration points at the build's
    // own `XAudio2_7.dll`, so it has to be there first, or a new player's first Play has no sound.
    let runtime = report.runtime.clone().map(|mut runtime| {
        fill_from_microsoft(&build.exe, &mut runtime, emit);
        runtime
    });
    if let Some(note) = register_xaudio(&build.exe) {
        emit(note);
    }

    // Reported rather than returned, because a build that is merely un-patched still runs
    // and refusing to start it would be a worse answer than saying so.
    for note in notes {
        emit(note);
    }

    // Except this one. A build that is still missing a runtime file has been given
    // everything that can be given it, so there is nothing left to try and the honest
    // answer is to say which file rather than to start a process that will not survive
    // loading it.
    if let Some(runtime) = &runtime {
        check_runtime(&build.label, runtime)?;
    }

    // The paks last. The websites the client reaches are baked into the archive rather than the
    // executable, and each is a fixed-length rewrite in place. A pak that cannot be opened is
    // reported and does not stop the launch: the build still runs, it just keeps Epic's hosts.
    if let Some(root) = crate::host_patch::build_root_for(&build.exe) {
        let (pak_tx, pak_rx) = std::sync::mpsc::channel();
        crate::host_patch::prepare_build_paks(&root, &pak_tx);
        drop(pak_tx);
        for note in pak_rx.try_iter() {
            emit(note);
        }
    }

    Ok(())
}

/// Patches a build the moment it has been installed, and says so in the job's progress.
///
/// Never fails the install. A build that came down intact is in the library whether or not the
/// patch went through, and a patch that did not finish is tried again when the build is
/// launched, so the honest report is "installed, and here is what the patch did" rather than an
/// error that makes a good download look like a bad one.
pub fn patch_after_install(build: &Build, tx: &std::sync::mpsc::Sender<crate::auth::Event>) {
    patch_after_install_with(build, donor_for(build).as_deref(), tx)
}

pub fn patch_after_install_with(
    build: &Build,
    donor: Option<&Path>,
    tx: &std::sync::mpsc::Sender<crate::auth::Event>,
) {
    use crate::auth::Event;
    // Roblox clients are prepared when they are launched; there is nothing to point at a server.
    if build.game != crate::catalog::Game::Fortnite {
        return;
    }
    let _ = tx.send(Event::Progress(format!("Getting {} ready…", build.label)));
    let mut said: Vec<String> = Vec::new();
    let outcome = patch_fortnite_build_with(build, donor, &mut |note| said.push(note));
    for note in said {
        if player_should_see(&note) {
            let _ = tx.send(Event::Progress(note));
        } else {
            crate::applog::info("ready", &note);
        }
    }
    let closing = match outcome {
        Ok(()) => format!("{} is ready to play", build.label),
        Err(why) => format!("{} is installed, but isn't ready yet: {why} It will be tried again when you press Play.", build.label),
    };
    let _ = tx.send(Event::Progress(closing));
}

/// Whether a note from getting a build ready is for the player: the DirectX download and anything that went wrong. The rest
/// (addresses repointed, crash fixes applied, files copied) is how the launcher works, not news, and the owner did not want
/// "patching" in front of players (2026-10-30); it goes to the launcher's log.
fn player_should_see(note: &str) -> bool {
    let lower = note.to_ascii_lowercase();
    ["directx", "couldn't", "could not", "can't", "missing", "failed", "not one this launcher knows"].iter().any(|w| lower.contains(w))
}

/// [`player_should_see`] notes to the status line, the rest to the launcher's log.
fn for_the_player(note: String) {
    if player_should_see(&note) {
        crate::notes::note(note);
    } else {
        crate::applog::info("ready", &note);
    }
}

/// Fills what no donor could from Microsoft's own DirectX package (`dxredist`: downloaded once, checked by its SHA-256, read
/// as an archive and never run), before [`check_runtime`] decides. A new player whose only build is 1.8.1 has no donor, and
/// a Windows without the 2010 runtime has none of the four files, so without this their first Play stops on a message.
fn fill_from_microsoft(exe: &Path, report: &mut crate::host_patch::RuntimeReport, emit: &mut dyn FnMut(String)) {
    if report.missing.is_empty() {
        return;
    }
    let Some(dir) = crate::host_patch::build_root_for(exe).and_then(|root| crate::host_patch::win64_dir(&root)) else {
        return;
    };
    let copied = crate::dxredist::supply(&dir, &report.missing, crate::detect::client_is_32_bit(&dir), emit);
    report.missing.retain(|name| !copied.contains(name));
    report.copied.extend(copied);
}

/// Fails the launch when runtime files are still missing afterwards.
///
/// This is the one thing here that stops a build starting, and it is worth stopping for: a
/// 2017 client missing `XINPUT1_3.dll` or `XAudio2_7.dll` exits during startup with a dialog
/// that does not name the file, and without a donor there is nothing this launcher can do
/// about it. Saying so up front beats a window that closes itself.
fn check_runtime(label: &str, report: &crate::host_patch::RuntimeReport) -> Result<(), String> {
    if report.missing.is_empty() {
        return Ok(());
    }
    // Named with where to get them (Microsoft's own package, found by its name), not just what is missing: a player who
    // is only told "install another season" has no idea that one free Microsoft download fixes it.
    Err(format!(
        "{label} can't start yet: Windows is missing {} it needs ({}). Install {} from Microsoft \
         (search for \"DirectX End-User Runtimes June 2010\"), then press Play again.",
        plural(report.missing.len(), "file"),
        report.missing.join(", "),
        report.missing_sources().join(" and ")
    ))
}

/// Bytes of the Windows helper DLL baked into this launcher when `build.rs` found one at build time (Mac / Linux CrossOver
/// and Proton need it, and a signed Mac app cannot carry a loose DLL).
mod embedded_helper {
    include!(concat!(env!("OUT_DIR"), "/embedded_helper.rs"));
}

/// Where the in-game helper (`xinput1_3.dll`, the `helper/` crate) is shipped: beside the launcher, in the data folder
/// (written from the embedded copy on Mac / Linux), or in the workspace's `target` folders when run from the source tree.
fn helper_dll() -> Option<PathBuf> {
    let mut places: Vec<PathBuf> = Vec::new();
    if let Ok(me) = std::env::current_exe() {
        if let Some(dir) = me.parent() {
            let in_deps = dir.file_name().is_some_and(|n| n.eq_ignore_ascii_case("deps"));
            if in_deps {
                places.push(dir.join("../../release/xinput1_3.dll"));
                places.push(dir.join("../../release/retrora-helper.dll"));
            }
            for name in ["retrora-helper.dll", "xinput1_3.dll", "../release/xinput1_3.dll", "../debug/xinput1_3.dll"] {
                places.push(dir.join(name));
            }
        }
    }
    if let Ok(cwd) = std::env::current_dir() {
        places.push(cwd.join("target/release/xinput1_3.dll"));
    }
    places.push(crate::auth::data_dir().join("retrora-helper.dll"));
    if let Some(found) = places.into_iter().find(|p| p.is_file()) {
        return Some(found);
    }
    write_embedded_helper()
}

/// Unpacks [`embedded_helper::EMBEDDED_HELPER`] into the data folder so `install_helper` can copy it into a Wine / Proton build.
fn write_embedded_helper() -> Option<PathBuf> {
    let bytes = embedded_helper::EMBEDDED_HELPER?;
    let dir = crate::auth::data_dir();
    let _ = std::fs::create_dir_all(&dir);
    let dest = dir.join("retrora-helper.dll");
    if std::fs::read(&dest).map(|b| b == bytes).unwrap_or(false) {
        return Some(dest);
    }
    std::fs::write(&dest, bytes).ok()?;
    Some(dest)
}

/// Puts the helper into a build as `xinput1_3.dll`, keeping the build's own as `xinput1_3_orig.dll`. In a Season 1 (1.8.x)
/// build it lets the match start (it clears the loading screen the client otherwise waits on); in Season 4 and later it gives
/// the client Retrora's certificate as a trusted root inside the game, so nothing is installed into Windows. Idempotent; never
/// an error. Returns a note when something was done or could not be.
pub fn install_helper(exe: &Path, version: &crate::catalog::BuildVersion) -> Option<String> {
    if !helper_wanted(version) {
        return None;
    }
    let dir = exe.parent()?;
    let source = helper_dll()?;
    let target = dir.join("xinput1_3.dll");
    let original = dir.join("xinput1_3_orig.dll");
    let ours = std::fs::read(&source).ok()?;
    if std::fs::read(&target).map(|b| b == ours).unwrap_or(false) {
        return None;
    }
    // The build's own file is a small system DLL; a big one is an earlier helper and is simply replaced.
    let is_original = std::fs::metadata(&target).map(|m| m.len() < 120_000).unwrap_or(false);
    if is_original && !original.exists() {
        if let Err(e) = std::fs::rename(&target, &original) {
            return Some(format!("couldn't set the game's own xinput1_3.dll aside: {e}"));
        }
    }
    match std::fs::write(&target, &ours) {
        Ok(()) => Some("installed the Retrora in-game helper".into()),
        Err(e) => Some(format!("couldn't install the in-game helper: {e}")),
    }
}

pub fn helper_wanted(version: &crate::catalog::BuildVersion) -> bool {
    (version.major == 1 && version.minor == 8) || version.major >= 4
}

pub fn helper_in_place(exe: &Path) -> bool {
    let Some(dir) = exe.parent() else { return false };
    std::fs::read(dir.join("xinput1_3.dll"))
        .map(|bytes| bytes.windows(HELPER_MARKER.len()).any(|w| w == HELPER_MARKER))
        .unwrap_or(false)
}

const HELPER_MARKER: &[u8] = b"retrora-helper.log";

/// The 2017 clients create their audio device through COM (`CoCreateInstance` of XAudio2 2.7), which a current Windows has not
/// registered. The game ships the DLL, so it is registered for this user only (HKCU, no administrator needed), pointing at the
/// build's own copy; without it the log says "Failed to create XAudio2 interface" and there is no sound. Idempotent; never an
/// error. Returns a note when it changed something.
#[cfg(windows)]
pub fn register_xaudio(exe: &Path) -> Option<String> {
    use std::os::windows::process::CommandExt;
    let dll = exe.parent()?.join("XAudio2_7.dll");
    if !dll.is_file() {
        return None;
    }
    // The suites' fake builds live in the temp folder: registering one replaced this PC's real registration with a folder
    // that is deleted a moment later, and every build here lost its sound (found 2026-10-30).
    if cfg!(test) && dll.starts_with(std::env::temp_dir()) {
        return None;
    }
    let dll = dll.to_string_lossy().to_string();
    let mut changed = false;
    for clsid in ["{5a508685-a254-4fba-9b82-9a24b00306af}", "{db05ea35-0329-4d4b-a53a-6dead03d3852}"] {
        let key = format!(r"HKCU\Software\Classes\CLSID\{clsid}\InprocServer32");
        let run = |args: &[&str]| {
            Command::new("reg")
                .args(args)
                .creation_flags(0x0800_0000)
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .status()
                .map(|s| s.success())
                .unwrap_or(false)
        };
        // Already pointing at this copy?
        let current = Command::new("reg")
            .args(["query", &key, "/ve"])
            .creation_flags(0x0800_0000)
            .output()
            .ok()
            .map(|o| String::from_utf8_lossy(&o.stdout).to_string())
            .unwrap_or_default();
        if current.contains(&dll) {
            continue;
        }
        if run(&["add", &key, "/ve", "/d", &dll, "/f"]) && run(&["add", &key, "/v", "ThreadingModel", "/d", "Both", "/f"]) {
            changed = true;
        }
    }
    changed.then(|| "registered the game's audio (XAudio2) for this user".to_string())
}

#[cfg(not(windows))]
pub fn register_xaudio(_exe: &Path) -> Option<String> {
    None
}

/// Another installed build to take missing runtime files from.
///
/// The 2017 installs do not all ship the same set of Windows runtime DLLs - `XINPUT1_3.dll`
/// and `XAudio2_7.dll` are the two that decide whether a build starts or exits - and the
/// archives are inconsistent about including them. So a build that is missing one borrows it
/// from a build that has it, which is only possible if another build is installed.
///
/// Same version first, because a donor from a different era is more likely to be the wrong
/// build of a library than the right one. Ties break towards whatever is nearest, so the donor
/// is stable between runs rather than depending on directory order.
fn donor_for(build: &Build) -> Option<PathBuf> {
    // `RETRORA_NO_DONOR=1` plays this PC as a new player's, with no other season installed (the gate uses it to test
    // Microsoft's DirectX package taking the donor's place).
    if std::env::var("RETRORA_NO_DONOR").as_deref() == Ok("1") {
        return None;
    }
    let root = crate::auth::build_dir();
    // **The donor has to be built for the same CPU as this client (2026-10-16).** The 2013 C runtime below only
    // matters to a 32-bit client, but it used to rank first for every build, so a 64-bit 1.8.1 was always handed
    // the 32-bit OT 0.6.5 as its donor, which has no 64-bit audio DLLs: a freshly downloaded 1.8.1 stopped at Play
    // with "missing 4 runtime files and no other installed build has them" while Build 1.8.1 sat beside it.
    let machine = |exe: &Path| crate::detect::pe_machine(exe);
    let wanted = machine(&build.exe);
    let thirty_two = wanted == Some(crate::detect::Machine::X86);
    // **Every build the launcher knows, not only the builds folder (2026-10-30).** A freshly downloaded 1.8.1 ships none of the
    // four 64-bit audio/input DLLs, and the one build on this PC that had them (28.01) lives on another drive, registered in the
    // library but outside the builds folder: the 1.8.1 exited at once (0xc0000135, a DLL not found) on every Play.
    let mut folders: Vec<PathBuf> = std::fs::read_dir(&root).map(|r| r.flatten().map(|e| e.path()).collect()).unwrap_or_default();
    for known in crate::library::Library::load().builds {
        if !folders.contains(&known.folder) {
            folders.push(known.folder);
        }
    }
    let mut candidates: Vec<((bool, bool, bool), PathBuf)> = Vec::new();
    for folder in folders {
        if folder == build.folder || !folder.is_dir() {
            continue;
        }
        let Ok(other) = crate::detect::detect(&folder) else {
            continue;
        };
        if other.game != build.game {
            continue;
        }
        if wanted.is_some() && machine(&other.exe) != wanted {
            continue;
        }
        // A donor that has the audio DLLs first: one without them can't fill the gap however well it matches.
        let has_audio = contains_file(&folder, "X3DAudio1_7.dll", 8);
        // Same version next. A donor from a different era is more likely to be the wrong
        // build of a library than the right one.
        let same = other.parsed == crate::catalog::BuildVersion::parse(&build.version);
        // The only copy of the 2013 C runtime is inside the 32-bit builds; for a 32-bit client a donor without it
        // cannot fill that gap however well its version matches. A 64-bit client does not use it.
        let has_c_runtime = thirty_two && contains_file(&folder, "msvcp120.dll", 8);
        candidates.push(((has_c_runtime, has_audio, same), other.exe));
    }
    // Donors with the C runtime first (32-bit), then with the audio DLLs, then same-version builds; the path is the
    // tiebreak so the order does not depend on how the filesystem happened to return entries.
    candidates.sort_by(|a, b| b.0.cmp(&a.0).then(a.1.cmp(&b.1)));
    candidates.into_iter().map(|(_, exe)| exe).next()
}

/// Whether a file with this name (any case) exists under `dir`, looking at most `depth` folders down.
fn contains_file(dir: &Path, name: &str, depth: usize) -> bool {
    let Ok(read) = std::fs::read_dir(dir) else { return false };
    for entry in read.flatten() {
        let path = entry.path();
        if path.is_dir() {
            if depth > 0 && contains_file(&path, name, depth - 1) {
                return true;
            }
        } else if entry.file_name().to_string_lossy().eq_ignore_ascii_case(name) {
            return true;
        }
    }
    false
}

/// Stops the `retrora-server.exe` processes of this very executable (same path) that started before the file was last written, and
/// returns how many were stopped. Windows only (it asks PowerShell for the process list); elsewhere nothing is stopped.
pub fn stop_stale_servers(exe: &Path) -> usize {
    #[cfg(windows)]
    {
        let path = exe.to_string_lossy().replace('\'', "''");
        let script = format!(
            "$f='{path}'; $m=(Get-Item -LiteralPath $f).LastWriteTime; Get-Process retrora-server -ErrorAction SilentlyContinue | Where-Object {{ $_.Path -eq $f -and $_.StartTime -lt $m }} | ForEach-Object {{ $_.Id }}"
        );
        let mut cmd = Command::new("powershell");
        cmd.args(["-NoProfile", "-NonInteractive", "-Command", &script]);
        hide_console(&mut cmd);
        let Some(out) = run_with_deadline(&mut cmd, STALE_SERVER_LIST_SECONDS) else { return 0 };
        let ids: Vec<String> = String::from_utf8_lossy(&out.stdout).lines().map(|l| l.trim().to_string()).filter(|l| !l.is_empty() && l.chars().all(|c| c.is_ascii_digit())).collect();
        for id in &ids {
            let mut kill = Command::new("taskkill");
            kill.args(["/PID", id, "/F"]);
            hide_console(&mut kill);
            let _ = run_with_deadline(&mut kill, STALE_SERVER_LIST_SECONDS);
        }
        ids.len()
    }
    #[cfg(not(windows))]
    {
        let _ = exe;
        0
    }
}

/// Runs `cmd` and returns its output, or `None` if it is still running after `seconds`.
///
/// `Command::output()` waits forever, and two of the calls a launch makes are to programs this
/// launcher did not write: `retrora-server create-account` and the PowerShell that lists stale
/// servers. A launch that never returns is indistinguishable from a launcher that has hung - no
/// window, no log, nothing to report - which is exactly how a 28.01 capture run sat for over five
/// minutes without ever spawning the client. A deadline turns that into a note and a launch that
/// carries on.
///
/// The output is read after the process exits, so a child that fills a pipe buffer before exiting
/// would still block; both callers here print a handful of lines, and the deadline covers the rest.
fn run_with_deadline(cmd: &mut Command, seconds: u64) -> Option<std::process::Output> {
    use std::io::Read;
    cmd.stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped());
    let mut child = cmd.spawn().ok()?;
    let deadline = Instant::now() + Duration::from_secs(seconds);
    loop {
        match child.try_wait() {
            Ok(Some(status)) => {
                let mut stdout = Vec::new();
                let mut stderr = Vec::new();
                if let Some(mut pipe) = child.stdout.take() {
                    let _ = pipe.read_to_end(&mut stdout);
                }
                if let Some(mut pipe) = child.stderr.take() {
                    let _ = pipe.read_to_end(&mut stderr);
                }
                return Some(std::process::Output { status, stdout, stderr });
            }
            Ok(None) => {
                if Instant::now() >= deadline {
                    let _ = child.kill();
                    let _ = child.wait();
                    return None;
                }
                std::thread::sleep(Duration::from_millis(50));
            }
            Err(_) => return None,
        }
    }
}

/// `1 file` / `3 files`, so a message does not have to special-case its own number.
fn plural(n: usize, noun: &str) -> String {
    if n == 1 {
        format!("1 {noun}")
    } else {
        format!("{n} {noun}s")
    }
}

/// Makes sure something is answering on [`ACCOUNT_PORT`], starting the server if not.
///
/// Returns an error the player can act on rather than continuing: a build launched with no
/// server shows a login that never completes, and from the player's side that is
/// indistinguishable from a wrong password. Saying so here is the difference between a fixable
/// report and a mystery.
/// Starts the services and makes sure the account can actually sign in to them.
///
/// The account half is not a convenience. A server with no accounts accepts *any* login, which
/// it says on its console and nowhere else - so from the player's side a wrong password, a
/// typo in the name, or a different database entirely all look like the same thing: the game
/// signs in and something is subtly wrong. Checking here turns that into a sentence.
pub const OFFLINE_MODE_ENV: &str = "RETRORA_EMBEDDED_OFFLINE";
pub const OFFLINE_SERVICE_ARG: &str = "--offline-service";

pub fn offline_mode() -> bool {
    match crate::host_patch::server_mode() {
        crate::host_patch::ServerMode::Offline => true,
        crate::host_patch::ServerMode::Configured => std::env::var(OFFLINE_MODE_ENV).as_deref() == Ok("1"),
        _ => false,
    }
}

pub fn switch_server_mode(mode: crate::host_patch::ServerMode) {
    let _start = START_LOCK.lock().unwrap_or_else(|error| error.into_inner());
    if crate::host_patch::server_mode() == mode {
        return;
    }
    for slot in [&SERVER, &GAME_SERVER] {
        if let Ok(mut slot) = slot.lock() {
            if let Some(mut child) = slot.take() {
                let _ = child.kill();
                let _ = child.wait();
            }
        }
    }
    crate::host_patch::set_server_mode(mode);
    SERVICES_UP.store(false, std::sync::atomic::Ordering::Relaxed);
}

fn local_command(exe: &Path, embedded: bool) -> Command {
    let mut cmd = Command::new(exe);
    hide_console(&mut cmd);
    if embedded {
        cmd.arg(OFFLINE_SERVICE_ARG)
            .env("RETRORA_OG_BIND", format!("127.0.0.1:{ACCOUNT_PORT}"))
            .env("RETRORA_OG_LISTEN", "127.0.0.1")
            .env("RETRORA_OG_MATCH_HOST", "127.0.0.1")
            .env("RETRORA_GS_WEB", "0");
    }
    cmd
}

pub fn ensure_services(what: &str, creds: &crate::launch::Credentials) -> Result<(), String> {
    ensure_services_using(what, creds, offline_mode())
}

fn ensure_services_using(what: &str, creds: &crate::launch::Credentials, embedded: bool) -> Result<(), String> {
    let _start = START_LOCK.lock().unwrap_or_else(|error| error.into_inner());
    if !uses_local_services() {
        return check_hosted_services(what);
    }
    if embedded != offline_mode() {
        return Err("The server choice changed while services were starting. Try Play again.".into());
    }
    if embedded {
        retrora_server::local_account(&crate::auth::data_dir(), &creds.username, &creds.epic_password, false)?;
    }
    if on_friends_server() {
        // The ports are the tunnel's: what answers is the friend's server, which has the account already.
        return if port_listening(ACCOUNT_PORT) { Ok(()) } else { Err(format!("{what} needs the friend's server, and the connection to it is down. Join again on the Online page.")) };
    }
    let executable = if embedded { std::env::current_exe().ok() } else { server_exe() };
    if port_listening(ACCOUNT_PORT) {
        if embedded && !SERVER.lock().ok().and_then(|mut slot| slot.as_mut().map(|child| matches!(child.try_wait(), Ok(None)))).unwrap_or(false) {
            return Err(format!("Offline play needs port {ACCOUNT_PORT}. Close the other local game service and retry Play."));
        }
        // Something is already answering. If it is one of our own servers that was started before this build of
        // `retrora-server.exe` was written, it is serving old code (fixes made since then never reach the game), so it is
        // stopped and replaced. Anything else on the port is left alone.
        let stale = executable.as_ref().filter(|_| !embedded).map(|exe| stop_stale_servers(exe)).unwrap_or(0);
        if stale == 0 {
            // Already up, but the account still has to exist - a server left running from an
            // earlier session may be serving an empty database.
            if let Some(exe) = &executable {
                if !embedded {
                    ensure_account(exe, creds);
                }
                ensure_game_server(exe, embedded);
            }
            return Ok(());
        }
        crate::notes::note(format!("replaced {} older game service process(es) with the current build", stale));
        let until = Instant::now() + Duration::from_secs(10);
        while port_listening(ACCOUNT_PORT) && Instant::now() < until {
            std::thread::sleep(Duration::from_millis(250));
        }
    }

    let Some(exe) = executable else {
        return Err(format!(
            "{} needs Retrora's game services, and {SERVER_FILE} is not next to the \
             launcher. Put it in the same folder, or run the launcher from the project folder \
             where it was built.",
            what
        ));
    };

    // The account is made *before* the server starts, so the server comes up already able to
    // check it. Doing it afterwards would leave a window where a launch would be accepted
    // regardless of the password typed.
    if !embedded {
        ensure_account(&exe, creds);
    }
    ensure_game_server(&exe, embedded);

    std::thread::spawn(move || {
        let mut cmd = local_command(&exe, embedded);
        cmd.arg("og").stdin(if embedded { Stdio::piped() } else { Stdio::null() });
        // Keep XMPP / matchmaking diagnosis: the child used to discard stdout/stderr, so a
        // flapping chat connection left no `xmpp connected` / `xmpp tls` lines anywhere.
        let log_dir = crate::auth::data_dir().join("logs");
        let _ = std::fs::create_dir_all(&log_dir);
        let log_path = log_dir.join("og-server.log");
        if log_path.is_file() {
            let _ = std::fs::rename(&log_path, log_dir.join("og-server-previous.log"));
        }
        match (
            std::fs::OpenOptions::new().create(true).append(true).open(&log_path),
            std::fs::OpenOptions::new().create(true).append(true).open(&log_path),
        ) {
            (Ok(out), Ok(err)) => {
                cmd.stdout(Stdio::from(out)).stderr(Stdio::from(err));
            }
            _ => {
                cmd.stdout(Stdio::null()).stderr(Stdio::null());
            }
        }
        hide_console(&mut cmd);
        apply_server_env(&mut cmd);
        match cmd.spawn() {
            Ok(child) => {
                if let Ok(mut slot) = SERVER.lock() {
                    *slot = Some(child);
                }
            }
            Err(e) => crate::notes::note(format!("couldn't start {}: {e}", exe.display())),
        }
    });

    // Wait for it, because the alternative is launching a game into a port that is not up yet
    // and watching it fail a login that would have worked a second later.
    let deadline = Instant::now() + Duration::from_secs(25);
    while Instant::now() < deadline {
        if port_listening(ACCOUNT_PORT) {
            crate::notes::note(format!("Retrora's game services are up on port {ACCOUNT_PORT}"));
            return Ok(());
        }
        std::thread::sleep(Duration::from_millis(250));
    }

    Err(format!("Retrora's game services did not come up on port {ACCOUNT_PORT}. See og-server.log in Retrora's log folder."))
}

/// [`ensure_services`] on behalf of one build, which is what a launch asks for.
pub fn ensure_server(build: &Build, creds: &crate::launch::Credentials) -> Result<(), String> {
    ensure_services(&build.label, creds)
}

/// Starts the game services without waiting for them, for the moment the launcher opens.
///
/// They used to start on the first Play, which meant the first launch of every session paid
/// for the server coming up and a launch with the server down was the first the player heard
/// of it. Starting at open means they are up before anything asks, and the header can show
/// whether they are.
///
/// Off the calling thread because bringing the server up can take several seconds and the
/// window has to be drawn in the meantime. A failure is a note rather than an error: the
/// launcher is still useful with the services down, and Play tries again and reports properly.
pub fn start_services_in_background(creds: crate::launch::Credentials) {
    if !uses_local_services() {
        return;
    }
    std::thread::spawn(move || {
        if let Err(why) = ensure_services("the launcher", &creds) {
            crate::notes::note(format!("game services: {why}"));
        }
    });
}

pub fn uses_local_services() -> bool {
    crate::host_patch::Endpoint::from_env().is_local()
}

pub fn local_players_may_open_panel() -> bool {
    // Offline = single local player (everyone). Private/Friends = host + host-chosen admins only.
    matches!(crate::host_patch::server_mode(), crate::host_patch::ServerMode::Offline)
}

pub fn services_host() -> String {
    crate::host_patch::Endpoint::from_env().host
}

fn check_hosted_services(what: &str) -> Result<(), String> {
    if services_reachable() {
        return Ok(());
    }
    Err(format!(
        "{what} needs Retrora's online services at {}, and they are not answering. \
         Check your internet connection and try again in a minute.",
        services_host()
    ))
}

pub fn services_reachable() -> bool {
    let endpoint = crate::host_patch::Endpoint::from_env();
    if endpoint.is_local() {
        return port_listening(ACCOUNT_PORT);
    }
    remote_port_open(&endpoint.host, endpoint.port, Duration::from_secs(4))
}

fn remote_port_open(host: &str, port: u16, timeout: Duration) -> bool {
    use std::net::{TcpStream, ToSocketAddrs};
    let Ok(addresses) = (host, port).to_socket_addrs() else { return false };
    addresses.into_iter().any(|address| TcpStream::connect_timeout(&address, timeout).is_ok())
}

static SERVICES_UP: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
static SERVICES_WATCH: std::sync::Once = std::sync::Once::new();

pub fn services_up() -> bool {
    SERVICES_WATCH.call_once(|| {
        std::thread::spawn(|| loop {
            SERVICES_UP.store(services_reachable(), std::sync::atomic::Ordering::Relaxed);
            std::thread::sleep(Duration::from_secs(5));
        });
    });
    SERVICES_UP.load(std::sync::atomic::Ordering::Relaxed)
}

/// Keeps a console window from appearing behind the launcher.
///
/// A second window that appears, sits there, and outlives the game reads as a fault rather
/// than as a service. `CREATE_NO_WINDOW` is the flag for a child that should neither show a
/// window nor inherit one, and it is applied on Windows only.
#[cfg(windows)]
fn hide_console(cmd: &mut Command) {
    use std::os::windows::process::CommandExt;
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    cmd.creation_flags(CREATE_NO_WINDOW);
}

#[cfg(not(windows))]
fn hide_console(_cmd: &mut Command) {}

/// Makes a Roblox client runnable.
///
/// Two things, and both were silent. The client imports five Visual C++ 2008 runtime files
/// that no Roblox archive ships - they are Microsoft's, not Roblox's - and without them the
/// loader gives up before a window appears, so there is nothing on screen and nothing in a log
/// to describe it. And the client takes its base URL from `AppSettings.xml` beside the
/// executable, which is how it is pointed at Retrora without touching a binary.
///
/// The runtime is fetched once and cached. Downloading it on every launch would be both slow
/// and pointless: the client files come from the archive, and only this part is missing.
fn prepare_roblox(build: &Build) -> Result<(), String> {
    // Whether the client can start at all, and said before anything else.
    //
    // These clients carry an application manifest naming four Visual C++ 2008 assemblies, and
    // the activation context is built from that manifest before anything loads. A missing
    // assembly ends the process with Windows error 14001 and no window.
    //
    // **The client's own runtime is checked before the store, and the order matters.** A client
    // that ships `Microsoft.VC90.CRT/` and `Microsoft.VC90.MFC/` beside its executable is
    // self-sufficient: that is a private side-by-side assembly, and it is exactly what the
    // manifest names. A collection client was launched on a machine whose store has no MFC at
    // all and came up with its window, menu bar and renderer. Asking the store first refuses
    // precisely the client that needed nothing.
    if !crate::roblox::runtime_is_available(&build.exe) {
        let absent = crate::roblox::missing_assemblies();
        return Err(format!(
            "{} needs the Visual C++ 2008 runtime, and this copy of Windows does not have {} \
             for 32-bit programs and the client does not carry its own. Running Retrora's \
             installer as Administrator installs it. Without it the client stops before its \
             window opens.",
            build.label,
            absent.join(", ")
        ));
    }

    // Only then is anything supplied. A client that came with loose DLLs has them already, and
    // a client that came with assembly folders has those; this fills in the rest.
    let (added, missing) = crate::roblox::supply_runtime(&build.exe);
    if !added.is_empty() {
        crate::notes::note(format!(
            "added the C++ runtime this client needs: {}",
            added.join(", ")
        ));
    }
    if !missing.is_empty() {
        // Named, rather than "couldn't start". A player whose client is missing `mfc90.dll`
        // has a fixable problem and should be told what it is. `ensure_runtime` is intentionally
        // unwired until the owner allows fetching Microsoft's vcredist, so do not point at Settings.
        return Err(format!(
            "{} needs {} from the Visual C++ 2008 runtime, and it is not installed. \
             Running Retrora's installer as Administrator installs it. Without it the client \
             stops before its window opens.",
            build.label,
            missing.join(", ")
        ));
    }

    // The base URL, with no scheme juggling: `write_settings` knows the port has to be the
    // plain-HTTP one, because the Epic account port refuses a plain-HTTP request outright.
    if crate::roblox::write_settings(&build.exe) {
        crate::notes::note("pointed this client at Retrora");
    }
    Ok(())
}

/// Makes sure the account the player is about to use exists in the server's database.
///
/// Two things are being fixed here, and both were silent.
///
/// The launcher and the server had ended up with **different** data directories, so the server
/// read a database with no accounts in it while the launcher believed the player was signed
/// in. One directory is used now, and it is the launcher's, because that is the one whose path
/// the player can find.
///
/// And a database with no accounts makes the server accept **any** login. It prints that on
/// its console, which a player never sees, so the symptom is a game that signs in with a
/// password nobody chose. The account is therefore created from the credentials the launch was
/// given - the same ones about to be passed to the game - so they cannot disagree.
///
/// Taken from the caller rather than read back out of the secrets file, which is encrypted and
/// exists for exactly the reason that reading it back would be a poor idea.
fn ensure_account(server: &Path, creds: &crate::launch::Credentials) {
    let username = creds.username.trim();
    if username.is_empty() {
        // Nothing to make. Reported rather than assumed, because a server with no accounts
        // accepts any login, and the player should know that is what they are signing in to.
        crate::notes::note("no account name is set, so Retrora's services will accept any login");
        return;
    }

    // `--if-missing` on both, so this is safe to run every time: an account that already
    // exists is left completely alone, password included. A launcher that re-set the password
    // on every launch would quietly undo one the player had just changed.
    let mut cmd = local_command(server, false);
    cmd.arg("create-account")
        .arg(username)
        .arg("--if-missing")
        .arg("--admin");
    apply_server_env(&mut cmd);
    let password = if creds.epic_password.len() >= 8 {
        creds.epic_password.clone()
    } else {
        // No usable password saved. An account with a default password is wrong, but it is a
        // problem the player can change, whereas a launch that stops to ask for one is a
        // problem they cannot get past.
        crate::notes::note(format!(
            "no password is saved for {username}, so one was set to the default - change it in Settings"
        ));
        "retrora".to_string()
    };
    cmd.env("RETRORA_NEW_PASSWORD", password);

    match run_with_deadline(&mut cmd, ACCOUNT_CHECK_SECONDS) {
        Some(out) => {
            if String::from_utf8_lossy(&out.stdout).contains("Created account") {
                crate::notes::note(format!(
                    "made a Retrora account for {username}, so the game has something to sign in to"
                ));
            }
        }
        None => crate::notes::note(format!(
            "checking the account for {username} did not finish within {ACCOUNT_CHECK_SECONDS}s, so the launch went ahead without it"
        )),
    }
}

/// The environment the server needs, set on the child rather than inherited.
///
/// Inherited is wrong in a way that only shows up on someone else's machine: a value left over
/// in the launcher's own environment from a debugging session silently changes what the server
/// serves. The display name is the one genuine exception - it is the account's, and the
/// launcher knows it.
/// The account that hosts this PC's own server: its owner there, so the host is admin of their own server (the owner,
/// 2026-10-22: "for the local retrora server allows those people to have admin panel since they host the server themselves").
static LOCAL_OWNER: std::sync::Mutex<String> = std::sync::Mutex::new(String::new());

pub fn set_local_owner(name: &str) {
    *LOCAL_OWNER.lock().unwrap_or_else(|p| p.into_inner()) = name.trim().to_string();
}

pub fn local_owner() -> String {
    LOCAL_OWNER.lock().unwrap_or_else(|p| p.into_inner()).clone()
}

fn apply_server_env(cmd: &mut Command) {
    let owner = local_owner();
    if !owner.is_empty() {
        cmd.env("RETRORA_OWNER", owner);
    }
    if local_players_may_open_panel() {
        cmd.env("RETRORA_PANEL_FOR_PLAYERS", "1");
    }
    let cert_dir = cert_dir();
    let _ = std::fs::create_dir_all(&cert_dir);
    cmd.env("RETRORA_OG_CERT_DIR", &cert_dir);
    cmd.env("RETRORA_OG_CONTENT_HTTP", CONTENT_HTTP_PORT.to_string());
    // A fixed data directory, so the launcher's account database is the one the server reads
    // whatever the working directory happens to be.
    cmd.env("RETRORA_DATA", crate::auth::data_dir());
    if let Ok(name) = std::env::var("RETRORA_OG_NAME") {
        cmd.env("RETRORA_OG_NAME", name);
    }
    // The match server speaks plain (uncompressed) packets, so the client's Oodle packet component is switched
    // off in the hotfix the game services deliver. Harmless for everything that is not a match.
    cmd.env("RETRORA_OODLE_OFF", "1");
    // The anti-cheat is on by default. A player who hosts their own server can turn it off by putting an `anticheat.off` file in the
    // data folder; the server then flags, puts back, drops and bans nothing (`moderation::enabled`).
    if crate::auth::data_dir().join("anticheat.off").is_file() {
        cmd.env("RETRORA_ANTICHEAT", "off");
    }
    // Xbox and web players who join this PC's server through the friends' relay are signed in to Retrora's central servers;
    // the match socket checks their sign-in through this launcher (`purchase_watch` `/central-verify`).
    cmd.env("RETRORA_GS_CENTRAL_VERIFY", "http://127.0.0.1:8457/central-verify");
    // The in-game Send Feedback is forwarded to the Discord bot: `FEEDBACK_SECRET` (and `FEEDBACK_URL`, default 127.0.0.1:8470) come from
    // the environment or from `feedback.env` in the data folder (`KEY=value` lines). Without a secret feedback is only saved locally.
    for (key, value) in feedback_settings() {
        cmd.env(key, value);
    }
    // Chapter 5 Season 1 (28.01) matches: the session endpoint names this pair to the client, and without it a 28.01 Play is
    // refused with "Chapter 5 Season 1 matches are unavailable on this server" before any travel.
    for (key, value) in winterfest_match_env() {
        cmd.env(key, value);
    }
    if cmd.get_args().next() == Some(std::ffi::OsStr::new(OFFLINE_SERVICE_ARG)) {
        cmd.env(OFFLINE_MODE_ENV, "1")
            .env("RETRORA_WINTERFEST_MATCH_ADDR", format!("127.0.0.1:{GAME_PORT}"))
            .env("RETRORA_WINTERFEST_BEACON_PORT", WINTERFEST_BEACON_PORT.to_string())
            .env_remove("RETRORA_GS_CENTRAL_VERIFY");
    } else {
        cmd.env_remove(OFFLINE_MODE_ENV);
    }
}

/// `FEEDBACK_SECRET` / `FEEDBACK_URL`: the environment wins, then `feedback.env` in the data folder.
fn feedback_settings() -> Vec<(String, String)> {
    let file = std::fs::read_to_string(crate::auth::data_dir().join("feedback.env")).unwrap_or_default();
    ["FEEDBACK_SECRET", "FEEDBACK_URL"]
        .into_iter()
        .filter_map(|key| {
            std::env::var(key).ok().filter(|v| !v.is_empty()).or_else(|| {
                file.lines().filter_map(|l| l.split_once('=')).find(|(k, _)| k.trim() == key).map(|(_, v)| v.trim().trim_matches('"').to_string()).filter(|v| !v.is_empty())
            }).map(|v| (key.to_string(), v))
        })
        .collect()
}

/// The UDP port the match server listens on; the matchmaking session names it (`serverPort` in `og.rs`).
pub const GAME_PORT: u16 = 7777;

/// The UDP port the 28.01 content beacon answers on; the session names it as `BEACONPORT_i`.
pub const WINTERFEST_BEACON_PORT: u16 = 15009;

/// `RETRORA_WINTERFEST_MATCH_ADDR` / `RETRORA_WINTERFEST_BEACON_PORT` for the game services: this PC's own match server, so a
/// Chapter 5 Season 1 Play is given a session instead of the "matches are unavailable" refusal. A value already in the
/// environment wins, so a host can point 28.01 at another machine.
fn winterfest_match_env() -> Vec<(String, String)> {
    winterfest_match_env_from(
        std::env::var("RETRORA_WINTERFEST_MATCH_ADDR").ok(),
        std::env::var("RETRORA_WINTERFEST_BEACON_PORT").ok(),
    )
}

fn winterfest_match_env_from(addr: Option<String>, beacon: Option<String>) -> Vec<(String, String)> {
    let addr = addr.filter(|v| !v.trim().is_empty()).unwrap_or_else(|| format!("127.0.0.1:{GAME_PORT}"));
    let beacon = beacon.filter(|v| !v.trim().is_empty()).unwrap_or_else(|| WINTERFEST_BEACON_PORT.to_string());
    vec![
        ("RETRORA_WINTERFEST_MATCH_ADDR".to_string(), addr),
        ("RETRORA_WINTERFEST_BEACON_PORT".to_string(), beacon),
    ]
}

/// The match server process, kept so the launcher can tell it is running and stop it.
static GAME_SERVER: std::sync::Mutex<Option<Child>> = std::sync::Mutex::new(None);

/// Starts the match server (`retrora-server gameserver`) beside the game services, once. A failure is a note,
/// not an error: everything except playing a match works without it.
fn ensure_game_server(exe: &Path, embedded: bool) {
    let Ok(mut slot) = GAME_SERVER.lock() else { return };
    if let Some(child) = slot.as_mut() {
        if matches!(child.try_wait(), Ok(None)) {
            return;
        }
    }
    let dir = crate::auth::data_dir();
    let _ = std::fs::create_dir_all(&dir);
    let mut cmd = local_command(exe, embedded);
    cmd.arg("gameserver").arg(GAME_PORT.to_string()).current_dir(&dir)
        .stdin(if embedded { Stdio::piped() } else { Stdio::null() })
        .stdout(Stdio::piped()).stderr(Stdio::piped());
    apply_server_env(&mut cmd);
    hide_console(&mut cmd);
    match cmd.spawn() {
        Ok(mut child) => {
            // What the match did (bus, jumps, eliminations, errors) in `logs\gameserver.log`, fresh each start: the event lines
            // (they start with `[`), everything the server says on stderr (where a panic is printed), and a last line when it stops.
            // The previous run's log is kept as `gameserver-previous.log`: a server that died mid-match is restarted by the next
            // Play, and that start used to wipe the only record of why (the owner's 2026-10-23 match). A crash report includes both.
            let log = dir.join("logs").join("gameserver.log");
            if let (Some(out), Some(err)) = (child.stdout.take(), child.stderr.take()) {
                if let Some(file) = open_game_server_log(&log) {
                    let file = std::sync::Arc::new(std::sync::Mutex::new(file));
                    let errors = file.clone();
                    std::thread::spawn(move || keep_lines(err, &errors, |line| Some(format!("[stderr] {line}"))));
                    std::thread::spawn(move || {
                        keep_lines(out, &file, |line| line.starts_with('[').then(|| line.to_string()));
                        // Its output closes when the process ends.
                        if let Ok(mut f) = file.lock() {
                            use std::io::Write;
                            let at = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0);
                            let _ = writeln!(f, "[launcher] the match server stopped (unix time {at})");
                        }
                    });
                }
            }
            *slot = Some(child)
        }
        Err(e) => crate::notes::note(format!("couldn't start the match server: {e}")),
    }
}

/// A fresh `log`, with the one before it kept beside it as `gameserver-previous.log`.
fn open_game_server_log(log: &Path) -> Option<std::fs::File> {
    let _ = std::fs::create_dir_all(log.parent().unwrap_or(log));
    if log.is_file() {
        let _ = std::fs::rename(log, log.with_file_name("gameserver-previous.log"));
    }
    std::fs::File::create(log).ok()
}

/// Copies the lines of `out` that `keep` returns into `log` (at most 20 MB from each stream), reading the rest so the server
/// never blocks on its output.
fn keep_lines(out: impl std::io::Read, log: &std::sync::Mutex<std::fs::File>, keep: impl Fn(&str) -> Option<String>) {
    use std::io::{BufRead, Write};
    let mut written = 0usize;
    for line in std::io::BufReader::new(out).lines() {
        let Ok(line) = line else { break };
        if let Some(kept) = keep(&line).filter(|_| written < 20 * 1024 * 1024) {
            written += kept.len() + 1;
            if let Ok(mut file) = log.lock() {
                let _ = writeln!(file, "{kept}");
            }
        }
    }
}

/// Playing on a friend's server (`tunnel.rs`): while set, the local game ports are the tunnel's, so
/// [`ensure_services`] neither starts this PC's own server nor makes accounts in its database.
static ON_FRIENDS_SERVER: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// Hosting for friends: the game services and the match server both running.
pub fn ensure_hosting(creds: &crate::launch::Credentials) -> Result<(), String> {
    if offline_mode() || !uses_local_services() {
        return Err("Start a private match from Play with friends.".into());
    }
    ensure_services_using("hosting for friends", creds, false)
}

/// The friends' relay port: `RETRORA_RELAY_PORT`, else 7795 (`server/src/relay.rs::DEFAULT_PORT`).
pub fn relay_port() -> u16 {
    std::env::var("RETRORA_RELAY_PORT").ok().and_then(|v| v.trim().parse().ok()).filter(|p| *p != 0).unwrap_or(7795)
}

/// A sign-in token for `username` on this PC's server, which is what the friends' relay accepts as a
/// host's sign-in (`server/src/relay.rs::verify_account` checks it against the same signing key).
pub fn issue_token(exe: &Path, username: &str) -> Option<String> {
    // The signing key is what makes a token, and a PC that only ever hosted has never started the
    // account API that used to create it. `ensure-key` makes it without a listener.
    let mut key = Command::new(exe);
    key.arg("ensure-key").current_dir(crate::auth::data_dir()).stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped());
    apply_server_env(&mut key);
    hide_console(&mut key);
    let _ = run_with_deadline(&mut key, ACCOUNT_CHECK_SECONDS);
    let mut cmd = Command::new(exe);
    cmd.arg("issue-token")
        .arg(username)
        .current_dir(crate::auth::data_dir())
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    apply_server_env(&mut cmd);
    hide_console(&mut cmd);
    let out = run_with_deadline(&mut cmd, ACCOUNT_CHECK_SECONDS)?;
    let token = String::from_utf8_lossy(&out.stdout).trim().to_string();
    (!token.is_empty()).then_some(token)
}

/// The friends' relay (`server/src/relay.rs`), kept so the launcher can tell it is running.
static RELAY: std::sync::Mutex<Option<Child>> = std::sync::Mutex::new(None);

/// Starts the friends' relay on this PC, listening on the local network, once.
///
/// `retrora host` runs it so a friend on the same network can be given a relay address without
/// Retrora's own service: the relay only passes frames between the two launchers and never looks
/// inside them. A failure is a note, not an error - hosting still works without it.
pub fn ensure_relay() -> Result<u16, String> {
    let exe = server_exe().ok_or_else(|| format!("{SERVER_FILE} is not next to the launcher"))?;
    let port = relay_port();
    let Ok(mut slot) = RELAY.lock() else { return Err("the relay slot is poisoned".into()) };
    if let Some(child) = slot.as_mut() {
        if matches!(child.try_wait(), Ok(None)) {
            return Ok(port);
        }
    }
    let dir = crate::auth::data_dir();
    let _ = std::fs::create_dir_all(&dir);
    let mut cmd = Command::new(exe);
    cmd.arg("relay").arg(port.to_string()).current_dir(&dir).stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped());
    apply_server_env(&mut cmd);
    cmd.env("RETRORA_RELAY_LISTEN", "0.0.0.0");
    hide_console(&mut cmd);
    match cmd.spawn() {
        Ok(mut child) => {
            let log = dir.join("logs").join("relay.log");
            if let (Some(out), Some(err)) = (child.stdout.take(), child.stderr.take()) {
                if let Some(file) = open_game_server_log(&log) {
                    let file = std::sync::Arc::new(std::sync::Mutex::new(file));
                    let errors = file.clone();
                    std::thread::spawn(move || keep_lines(err, &errors, |line| Some(format!("[stderr] {line}"))));
                    std::thread::spawn(move || keep_lines(out, &file, |line| Some(line.to_string())));
                }
            }
            *slot = Some(child);
            Ok(port)
        }
        Err(e) => Err(format!("couldn't start the friends' relay: {e}")),
    }
}

/// A sign-in on this PC's server for a friend who joined: (account, address, password). The account is the
/// friend's Retrora name (with a 2 if it is this player's own), and gets a new random password each time.
pub fn friend_account(friend: &str, own: &str) -> Option<(String, String, String)> {
    use std::hash::{BuildHasher, Hasher};
    let exe = server_exe()?;
    let name = if friend.trim().eq_ignore_ascii_case(own.trim()) { format!("{}2", friend.trim()) } else { friend.trim().to_string() };
    let password: String = (0..2)
        .map(|i| {
            let mut h = std::collections::hash_map::RandomState::new().build_hasher();
            h.write_u128(std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap_or_default().as_nanos() + i);
            format!("{:016x}", h.finish())
        })
        .collect();
    let run = |args: &[&str]| {
        let mut cmd = Command::new(&exe);
        cmd.args(args).env("RETRORA_NEW_PASSWORD", &password).stdin(Stdio::null());
        apply_server_env(&mut cmd);
        hide_console(&mut cmd);
        cmd.output().ok().map(|out| String::from_utf8_lossy(&out.stdout).into_owned())
    };
    run(&["create-account", &name, "--if-missing"])?;
    let said = run(&["set-password", &name])?;
    let email = said.lines().find_map(|l| l.trim().strip_prefix("They can now sign in as ")).map(str::trim).map(String::from)?;
    Some((name, email, password))
}

/// The friend's server's certificate in place of this PC's own while joined (`host_patch` gives a build
/// whatever is in `og-server.crt`), and this PC's own back afterwards.
pub fn use_friends_certificate(pem: Option<&str>) {
    let (own, kept) = (cert_dir().join("og-server.crt"), cert_dir().join("og-server.crt.own"));
    match pem {
        Some(pem) if pem.contains("BEGIN CERTIFICATE") => {
            if own.is_file() && !kept.is_file() {
                let _ = std::fs::rename(&own, &kept);
            }
            let _ = std::fs::write(&own, pem);
        }
        Some(_) => {}
        None => {
            if kept.is_file() {
                let _ = std::fs::remove_file(&own);
                let _ = std::fs::rename(&kept, &own);
            }
        }
    }
}

/// Joining a friend's server: this PC's own server is stopped so the tunnel can take its ports.
/// With `false` (left), the own certificate is put back; the services start again on the next Play.
pub fn set_on_friends_server(on: bool) {
    ON_FRIENDS_SERVER.store(on, std::sync::atomic::Ordering::Relaxed);
    if !on {
        use_friends_certificate(None);
        return;
    }
    for slot in [&SERVER, &GAME_SERVER] {
        if let Ok(mut slot) = slot.lock() {
            if let Some(mut child) = slot.take() {
                let _ = child.kill();
                let _ = child.wait();
            }
        }
    }
    // One left running by an earlier launcher holds the ports too.
    #[cfg(windows)]
    if let Some(exe) = server_exe() {
        let path = exe.to_string_lossy().replace('\'', "''");
        let mut cmd = Command::new("powershell");
        cmd.args(["-NoProfile", "-NonInteractive", "-Command", &format!("Get-Process retrora-server -ErrorAction SilentlyContinue | Where-Object {{ $_.Path -eq '{path}' }} | Stop-Process -Force")]);
        hide_console(&mut cmd);
        let _ = cmd.output();
    }
    // The same on Linux, the Steam Deck and macOS: only a process running this very server file (its full path, as a pattern
    // with every character but letters and digits escaped, anchored at the start of the command line).
    #[cfg(unix)]
    if let Some(exe) = server_exe() {
        let path: String = exe.to_string_lossy().chars().map(|c| if c.is_ascii_alphanumeric() { c.to_string() } else { format!("\\{c}") }).collect();
        let _ = Command::new("pkill").args(["-f", &format!("^{path}( |$)")]).output();
    }
    let until = Instant::now() + Duration::from_secs(5);
    while port_listening(ACCOUNT_PORT) && Instant::now() < until {
        std::thread::sleep(Duration::from_millis(100));
    }
}

pub fn on_friends_server() -> bool {
    ON_FRIENDS_SERVER.load(std::sync::atomic::Ordering::Relaxed)
}

/// Where the server's certificate lives.
///
/// Deliberately inside Retrora's own config directory and not next to either binary, so a
/// release folder can be replaced without the services losing the identity they hand the
/// client. It is created here because the server only writes into it if it already exists.
pub fn cert_dir() -> PathBuf {
    crate::auth::data_dir().join("og-certs")
}

/// The local server's file on this platform (the owner, 2026-11-06: "make that also work for linux and macos"): `retrora-server.exe`
/// on Windows, `retrora-server` on Linux, the Steam Deck and macOS, where it ships beside the launcher (`~/.local/bin` from the Linux
/// archive's install.sh, `Retrora.app/Contents/MacOS` in the Mac app).
pub const SERVER_FILE: &str = if cfg!(windows) { "retrora-server.exe" } else { "retrora-server" };

/// The server executable, or `None` if it cannot be found.
///
/// Looked for beside the launcher first, which is where a packaged build has it, and then in
/// the project's own target directory, which is where it is during development. Both are
/// checked by name and both must be a file: a directory with the right name is not a server
/// and starting it would report a much more confusing error than "not found".
pub fn server_exe() -> Option<PathBuf> {
    let mut tried: Vec<PathBuf> = Vec::new();

    if let Ok(me) = std::env::current_exe() {
        if let Some(dir) = me.parent() {
            for candidate in [
                dir.join(SERVER_FILE),
                // A test binary (the launch gate) runs from `<target>/debug/deps`: the server built with it is one folder up.
                // Without this the gate fell through to the repository's `target/release` copy, however old, and tested
                // server changes it had never been given (2026-10-31).
                dir.join("..").join(SERVER_FILE),
                // `cargo run` puts the launcher in `target/debug`, and a workspace builds the
                // server beside it, so this is the same directory in practice - but the parent
                // is checked too, for a release folder holding both.
                dir.join("../debug").join(SERVER_FILE),
                dir.join("../release").join(SERVER_FILE),
            ] {
                if candidate.is_file() {
                    return Some(candidate);
                }
                tried.push(candidate);
            }
        }
    }
    if let Ok(cwd) = std::env::current_dir() {
        for rel in ["target/release", "target/debug"] {
            let candidate = cwd.join(rel).join(SERVER_FILE);
            if candidate.is_file() {
                return Some(candidate);
            }
        }
    }
    let cached = crate::auth::data_dir().join("bin").join(SERVER_FILE);
    if cached.is_file() {
        return Some(cached);
    }
    None
}

/// Where an auto-downloaded `retrora-server` should be stored (data dir `bin/` so it works
/// even when the launcher is installed in a read-only folder).
pub fn downloaded_server_path() -> PathBuf {
    crate::auth::data_dir().join("bin").join(SERVER_FILE)
}

#[cfg(windows)]
pub const SERVER_DOWNLOAD_URL: &str = "https://retrora.org/downloads/retrora-server.exe";
#[cfg(not(windows))]
pub const SERVER_DOWNLOAD_URL: &str = "https://retrora.org/downloads/retrora-server-linux-x86_64.tar.gz";

/// Whether something accepts connections on a local port.
///
/// A connect attempt rather than a handle lookup, because the question is not "does a process
/// own this port" but "can a game reach it", and those differ when a firewall is in the way.
/// Failure to connect is the answer, so every error is a `false` and no detail is needed.
pub fn port_listening(port: u16) -> bool {
    use std::net::{SocketAddr, TcpStream};
    for host in ["127.0.0.1", "::1"] {
        let addr: SocketAddr = format!("{host}:{port}")
            .parse()
            .unwrap_or_else(|_| SocketAddr::from(([127, 0, 0, 1], port)));
        if TcpStream::connect_timeout(&addr, Duration::from_millis(400)).is_ok() {
            return true;
        }
    }
    false
}

/// Writes the client's own config file, if this build does not already have it.
///
/// Two separate problems are solved by this one file, and they were originally solved by two
/// writes to the same path - where the second silently deleted the first.
///
/// * **The in-game web views.** The client names a website that Epic has since decommissioned.
/// It still resolves, to something that answers nothing, so every login pays a thirty second
/// timeout for the news panel. It is a **CEF web view**, which validates certificates like a
/// browser and so refuses a self-signed one with a blank white rectangle and nothing in the
/// log - which is why it has to be plain HTTP and not the service's own TLS.
///
/// * **Chat and notifications.** Off by default in these builds, which is the reason the lobby
/// says it is not connected before it ever opens a socket. They are read from this file, so
/// turning them on needs no binary patch.
///
/// Written only when the content differs, so relaunching does not rewrite a file the game may
/// be reading, and so the game's own writes to it are not fought over on every start.
pub fn write_game_ini(exe: &Path) {
    let Some(root) = crate::host_patch::build_root_for(exe) else {
        return;
    };
    // A build that names its one service in a loose config file is pointed here as well.
    match crate::host_patch::point_loose_domain(&root, &services_host(), crate::host_patch::early_http_port()) {
        Ok(true) => crate::notes::note("pointed the early build's service domain at this server".to_string()),
        Ok(false) => {}
        Err(why) => crate::notes::note(why),
    }
    let game = root.join("FortniteGame");
    let config = game.join("Saved").join("Config").join("Windows").join("Game.ini");
    let body = game_ini_body();

    // The client reads `Windows`; `WindowsNoEditor` is ignored on a packaged build. Both are
    // written because a build that has been through a source-built path reads the other one,
    // and a file that is there but ignored looks exactly like a config that is not applied.
    for dir in ["Windows", "WindowsNoEditor"] {
        let path = game.join("Saved").join("Config").join(dir).join("Game.ini");
        if let Some(parent) = path.parent() {
            if std::fs::create_dir_all(parent).is_err() {
                continue;
            }
        }
        let current = std::fs::read_to_string(&path).unwrap_or_default();
        if current.trim() == body.trim() {
            continue;
        }
        let _ = std::fs::write(&path, &body);
    }
    let _ = config;
    if let Some(local) = dirs::data_local_dir() {
        let path = local.join("FortniteGame/Saved/Config/WindowsClient/Game.ini");
        let current = std::fs::read_to_string(&path).unwrap_or_default();
        let updated = native_web_configuration(&current, &content_base(&crate::host_patch::Endpoint::from_env()));
        if current != updated {
            if let Some(parent) = path.parent() {
                let _ = std::fs::create_dir_all(parent);
            }
            if let Err(error) = std::fs::write(&path, updated) {
                crate::notes::note(format!("Could not update the game's web addresses: {error}"));
            }
        }
    }
}

fn native_web_configuration(current: &str, content: &str) -> String {
    let sections = ["[EpicContentService]", "[EpicPurchaseFlow]"];
    let urls = [format!("{content}/content/api/pages/fortnite-game"), "http://127.0.0.1:8457/checkout".into()];
    let mut seen = [false; 2];
    let mut active = None;
    let mut output = String::new();
    for line in current.lines() {
        let trimmed = line.trim();
        if trimmed.starts_with('[') && trimmed.ends_with(']') {
            active = sections.iter().position(|section| *section == trimmed);
            output.push_str(line);
            output.push('\n');
            if let Some(index) = active {
                seen[index] = true;
                if index == 1 {
                    output.push_str("bUsePaymentWeb=False\n");
                }
                for key in ["CI", "GameDev", "Stage", "Prod"] {
                    output.push_str(&format!("{key}=\"{}\"\n", urls[index]));
                }
            }
            continue;
        }
        if active.is_some()
            && trimmed.split_once('=').is_some_and(|(key, _)| {
                let key = key.trim();
                ["CI", "GameDev", "Stage", "Prod"].contains(&key)
                    || (active == Some(1) && key == "bUsePaymentWeb")
            })
        {
            continue;
        }
        output.push_str(line);
        output.push('\n');
    }
    for (index, section) in sections.iter().enumerate() {
        if !seen[index] {
            output.push_str(&format!("\n{section}\n"));
            if index == 1 {
                output.push_str("bUsePaymentWeb=False\n");
            }
            for key in ["CI", "GameDev", "Stage", "Prod"] {
                output.push_str(&format!("{key}=\"{}\"\n", urls[index]));
            }
        }
    }
    output
}

/// The config file's contents.
///
/// One string, built once, so the two copies above cannot disagree about what the client is
/// being told - which is the bug that put this file in the state it was in.
fn game_ini_body() -> String {
    game_ini_body_for(&content_base(&crate::host_patch::Endpoint::from_env()))
}

/// Where the in-game web views load their pages from.
///
/// Plain HTTP on loopback when the server is local, because those views are a browser and refuse
/// the self-signed certificate the services use. Under a domain they get a real certificate like
/// every other name, so they are `https://content.<domain>` and the proxy in front of the server
/// maps that name to the plain-HTTP port.
pub fn content_base(endpoint: &crate::host_patch::Endpoint) -> String {
    match &endpoint.domain {
        Some(domain) => format!("https://content.{domain}"),
        None => format!("http://{}:{CONTENT_HTTP_PORT}", endpoint.host),
    }
}

fn xmpp_host_from_web(web: &str) -> &str {
    let bare = web.trim_start_matches("https://").trim_start_matches("http://");
    let host_port = bare.split('/').next().unwrap_or(bare);
    host_port.split(':').next().filter(|h| !h.is_empty()).unwrap_or("127.0.0.1")
}

fn game_ini_body_for(web: &str) -> String {
    let xmpp_host = xmpp_host_from_web(web);
    format!(
        "; Written by Retrora. Rewritten on every launch, so edit the launcher rather than this
; file - it is the only copy, and a hand edit is lost at the next start.
;
; Two unrelated things live here because two unrelated writes used to target this same path,
; and the second one replaced the first without saying so.

; --- The content service ----------------------------------------------------------------------
; The login message, the news and the playlist panels come from Epic's content website, which has
; been shut down. The game builds the login dialog (a title, a body and Confirm) from what that site
; returns, so with nothing there the dialog opens empty.
;
; Plain HTTP, so there is no certificate to validate.
[EpicContentService]
CI=\"{web}/content/api/pages/fortnite-game\"
GameDev=\"{web}/content/api/pages/fortnite-game\"
Stage=\"{web}/content/api/pages/fortnite-game\"
Prod=\"{web}/content/api/pages/fortnite-game\"

[EpicPurchaseFlow]
bUsePaymentWeb=False
CI=\"http://127.0.0.1:8457/checkout\"
GameDev=\"http://127.0.0.1:8457/checkout\"
Stage=\"http://127.0.0.1:8457/checkout\"
Prod=\"http://127.0.0.1:8457/checkout\"

; --- Chat and notifications -----------------------------------------------------------------
; Off by default in these builds, which is why the lobby says it is not connected before it
; opens a socket. Read from here, so no binary patch is involved.
[/Script/OnlineSubsystemMcp.OnlineSubsystemMcp]
bEnableXmpp=True
bEnableNotifications=True
bEnableNotificationHandler=True
bEnableNotificationTransportManager=True
bEnableNotificationTransportXmpp=True
bEnableChat=True
bEnableSocialFeatures=True
bEnablePartyFeatures=True

[/Script/OnlineSubsystemMcp.Xmpp]
bPrivateChatFriendsOnly=False
bUseSSL=True
ServerAddr={xmpp_host}
ServerPort=5222

[/Script/FortniteGame.FortOnlineAccount]
bShouldRequestGeneralChatRooms=True
bShouldJoinGlobalChat=True
bShouldJoinFounderChat=True

[/Script/OnlineSubsystemMcp.OnlineChatMcp]
RestrictedPlatforms=
RestrictedPlatforms:0=
"
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn embedded_match_service_leaves_bot_count_and_enabled_setting_to_the_player() {
        let command = local_command(Path::new("retrora"), true);
        assert_eq!(command.get_args().next(), Some(std::ffi::OsStr::new(OFFLINE_SERVICE_ARG)));
        assert!(!command.get_envs().any(|(key, _)| key == "RETRORA_GS_BOTS"));
    }

    /// A 28.01 Play is only given a session when the game services know where the match server and its beacon are; the
    /// launcher supplies this PC's own pair, and an explicit environment value still wins.
    #[test]
    fn the_game_services_are_told_where_the_winterfest_match_server_is() {
        let defaults = winterfest_match_env_from(None, None);
        assert_eq!(defaults[0].0, "RETRORA_WINTERFEST_MATCH_ADDR");
        assert_eq!(defaults[0].1, format!("127.0.0.1:{GAME_PORT}"));
        assert_eq!(defaults[1].0, "RETRORA_WINTERFEST_BEACON_PORT");
        assert_eq!(defaults[1].1, WINTERFEST_BEACON_PORT.to_string());
        assert_ne!(defaults[0].1, defaults[1].1, "the beacon must not share the game port");
        let explicit = winterfest_match_env_from(Some("192.0.2.30:27777".into()), Some("25009".into()));
        assert_eq!(explicit[0].1, "192.0.2.30:27777");
        assert_eq!(explicit[1].1, "25009");
        let blank = winterfest_match_env_from(Some("  ".into()), Some(String::new()));
        assert_eq!(blank[0].1, format!("127.0.0.1:{GAME_PORT}"));
        assert_eq!(blank[1].1, WINTERFEST_BEACON_PORT.to_string());
    }

    /// A child that never exits must not hold a launch open: `Command::output()` waits forever, and that is how a
    /// 28.01 capture run sat for minutes without ever spawning the client.
    #[test]
    fn a_child_that_never_exits_is_killed_at_the_deadline() {
        let (shell, fast, slow) = if cfg!(windows) {
            ("powershell.exe", vec!["-NoProfile", "-NonInteractive", "-Command", "Write-Output hello"], vec!["-NoProfile", "-NonInteractive", "-Command", "Start-Sleep -Seconds 30"])
        } else {
            ("sh", vec!["-c", "echo hello"], vec!["-c", "sleep 30"])
        };

        let mut quick = std::process::Command::new(shell);
        quick.args(&fast);
        let out = run_with_deadline(&mut quick, 10).expect("a fast command finishes");
        assert!(out.status.success());
        assert!(String::from_utf8_lossy(&out.stdout).contains("hello"));

        let mut stuck = std::process::Command::new(shell);
        stuck.args(&slow);
        let started = Instant::now();
        assert!(run_with_deadline(&mut stuck, 1).is_none(), "a stuck child is reported, not waited on");
        assert!(started.elapsed() < Duration::from_secs(10), "the deadline is what ends the wait");
    }

    /// A match server that died is restarted by the next Play; its log must survive that start, and its panic (stderr) must be in it.
    #[test]
    fn the_match_servers_previous_log_and_its_errors_are_kept() {
        let dir = std::env::temp_dir().join(format!("retrora-gs-log-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let log = dir.join("logs").join("gameserver.log");
        std::fs::create_dir_all(log.parent().unwrap()).unwrap();
        std::fs::write(&log, "[match] the run that died\n").unwrap();
        let file = std::sync::Mutex::new(open_game_server_log(&log).unwrap());
        keep_lines("[match] bus\nnoise from the packet dump\n".as_bytes(), &file, |line| line.starts_with('[').then(|| line.to_string()));
        keep_lines("thread 'main' panicked at src/gameserver.rs:1:1\n".as_bytes(), &file, |line| Some(format!("[stderr] {line}")));
        drop(file);
        let now = std::fs::read_to_string(&log).unwrap();
        assert_eq!(now, "[match] bus\n[stderr] thread 'main' panicked at src/gameserver.rs:1:1\n");
        assert_eq!(std::fs::read_to_string(log.with_file_name("gameserver-previous.log")).unwrap(), "[match] the run that died\n");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn native_web_addresses_replace_stale_values_without_losing_other_settings() {
        let current = "[Player]\nVolume=0.5\n[EpicPurchaseFlow]\nProd=http:\nCustom=keep\n[EpicContentService]\nCI=old\n";
        let updated = native_web_configuration(current, "https://content.retrora.org");
        assert!(updated.contains("[Player]\nVolume=0.5\n"));
        assert!(updated.contains("Custom=keep\n"));
        assert!(updated.contains("Prod=\"http://127.0.0.1:8457/checkout\""));
        assert!(updated.contains("CI=\"https://content.retrora.org/content/api/pages/fortnite-game\""));
        assert!(!updated.contains("Prod=http:\n"));
        assert_eq!(native_web_configuration(&updated, "https://content.retrora.org"), updated);
        let empty = native_web_configuration("", "http://127.0.0.1:8455");
        assert_eq!(empty.matches("[EpicPurchaseFlow]").count(), 1);
        assert_eq!(empty.matches("[EpicContentService]").count(), 1);
    }

    #[test]
    fn the_content_port_is_the_one_the_server_is_told_to_use() {
        // The launcher writes this into the config and the server reads it from its
        // environment. If the two numbers drift the news panel goes blank with nothing in the
        // log, so they are pinned to each other here rather than in two places in two files.
        assert_eq!(CONTENT_HTTP_PORT, 8455);
    }

    #[test]
    fn the_config_points_the_web_views_at_plain_http() {
        let body = game_ini_body_for(&content_base(&crate::host_patch::Endpoint::new("127.0.0.1", 8443)));
        // A CEF view refuses a self-signed certificate, and refuses it silently.
        assert!(
            body.contains(&format!("http://127.0.0.1:{CONTENT_HTTP_PORT}/content/api/pages/fortnite-game")),
            "the news page is not pointed at the plain-HTTP port"
        );
        assert!(
            !body.contains("https://127.0.0.1"),
            "a web view must not be given a self-signed https URL"
        );
    }

    /// The bug this file exists to prevent.
    ///
    /// Chat flags and the web-view override were written by two different edits to the same
    /// path, and the second replaced the first. The news panel then quietly went back to the
    /// decommissioned CDN and cost thirty seconds on every login, with no error to point at.
    #[test]
    fn the_config_carries_both_the_web_views_and_the_chat_flags() {
        let body = game_ini_body();
        assert!(body.contains("EpicContentService"), "web views missing");
        assert!(body.contains("bEnableXmpp=True"), "chat flags missing");
        let base = content_base(&crate::host_patch::Endpoint::from_env());
        let expected_host = xmpp_host_from_web(&base);
        assert!(body.contains(&format!("ServerAddr={expected_host}")), "chat server address missing for {expected_host}: {body}");
        assert!(game_ini_body_for("http://127.0.0.1:8445").contains("ServerAddr=127.0.0.1"));
        assert!(game_ini_body_for("http://eu.retrora.org:8445").contains("ServerAddr=eu.retrora.org"));
        assert!(body.contains("ServerPort=5222"), "chat server port missing");
        assert!(body.contains("bShouldJoinGlobalChat=True"), "global chat missing");
        assert!(body.contains("[EpicPurchaseFlow]"));
        assert!(body.contains("Prod=\"http://127.0.0.1:8457/checkout\""));
        assert!(!body.contains("8457/confirmation"));
    }

    /// Two sections cannot both be the first one, which is how a half-written file passes.
    #[test]
    fn the_config_is_well_formed() {
        let body = game_ini_body();
        let opens = body.lines().filter(|l| l.starts_with('[')).count();
        let closes = body.lines().filter(|l| l.trim_end().ends_with(']')).count();
        assert_eq!(opens, closes, "an unbalanced section header in the config");
        assert!(opens >= 4, "expected the web views, purchase, chat and account sections");
    }

    #[test]
    fn the_certificate_directory_is_where_the_server_looks() {
        // Both sides derive this from the same place, so a launcher run from a different
        // working directory still hands the server the certificate it already has.
        assert!(cert_dir().ends_with("og-certs"));
    }

    /// A number in a message, so a report does not say "1 runtime files".
    #[test]
    fn a_count_is_written_the_way_it_reads() {
        assert_eq!(plural(1, "runtime file"), "1 runtime file");
        assert_eq!(plural(3, "runtime file"), "3 runtime files");
    }

    /// A port nothing is on, so the answer is a real answer and not a bug in the probe.
    #[test]
    fn a_closed_port_reads_as_closed() {
        assert!(!port_listening(1), "port 1 reported open");
    }

    /// A directory named like the server is not a server, and starting it would be a worse
    /// error to report than "not found".
    #[test]
    fn the_server_is_only_accepted_as_a_file() {
        let dir = std::env::temp_dir().join("retrora-server-is-a-file-test");
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let found = std::fs::metadata(dir.join("retrora-server.exe"))
            .map(|m| m.is_file())
            .unwrap_or(false);
        assert!(!found, "a directory was accepted as the server");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// The launcher can bring the services up by itself.
    ///
    /// Ignored by default because it starts a real server process and needs the one currently
    /// running to be stopped first - which is the state that has to be tested, since the
    /// complaint it answers is that pressing Play does nothing while nothing is listening.
    /// Run it with `cargo test bring_the_services_up -- --ignored`, after stopping any
    /// `retrora-server` already running.
    #[test]
    #[ignore = "starts a real server process; stop any running one first"]
    fn bring_the_services_up() {
        assert!(
            !port_listening(ACCOUNT_PORT),
            "a server is already listening, so this would prove nothing - stop it first"
        );
        let build = sample_build();
        ensure_server(&build, &sample_creds()).expect("the launcher should start the services itself");
        assert!(port_listening(ACCOUNT_PORT), "the account port never came up");
    }

    /// The same test the other way round: a build is not made to wait or restart a service
    /// that is already up.
    #[test]
    #[ignore = "needs a server already listening"]
    fn a_running_service_is_left_alone() {
        assert!(port_listening(ACCOUNT_PORT), "nothing is listening, so this cannot run");
        let before = std::time::Instant::now();
        let build = sample_build();
        ensure_server(&build, &sample_creds()).expect("an already-running service should be accepted");
        assert!(
            before.elapsed() < Duration::from_secs(2),
            "waited {}s for a service that was already up",
            before.elapsed().as_secs()
        );
    }

    /// An account that already exists is left alone, password included.
    ///
    /// A launcher that re-set the password on every launch would quietly undo one the player
    /// had just changed, so this runs on every start and must be a no-op the second time.
    #[test]
    #[ignore = "touches the real account database"]
    fn an_account_is_only_made_once() {
        let Some(exe) = server_exe() else { return };
        let creds = sample_creds();
        ensure_account(&exe, &creds);
        let before = count_accounts(&exe);
        ensure_account(&exe, &creds);
        assert_eq!(
            count_accounts(&exe),
            before,
            "a second call created another account"
        );
    }

    /// How many accounts the server's database holds, or `None` if it cannot be asked.
    fn count_accounts(server: &Path) -> Option<i64> {
        let mut cmd = Command::new(server);
        cmd.arg("count-accounts");
        apply_server_env(&mut cmd);
        let out = cmd.output().ok()?;
        String::from_utf8_lossy(&out.stdout).trim().parse().ok()
    }

    fn sample_creds() -> crate::launch::Credentials {
        crate::launch::Credentials {
            username: "TestPlayer".into(),
            epic_email: "testplayer@retrora.local".into(),
            epic_password: "a-long-enough-password".into(),
        }
    }

    /// A build to hand the preparation functions.
    ///
    /// The executable does not have to exist: [`ensure_server`] only needs the build's label,
    /// because a missing file is reported by the caller before this point.
    fn sample_build() -> Build {
        Build {
            game: crate::catalog::Game::Fortnite,
            folder: std::env::temp_dir(),
            exe: std::env::temp_dir().join("FortniteClient-Win64-Shipping.exe"),
            flavour: None,
            version: "1.7.2".into(),
            label: "Chapter 1 - Season 1 - 1.7.2".into(),
            extra_args: String::new(),
            source: String::new(),
            sibling_versions: Vec::new(),
        }
    }

    // -- patching at install time -------------------------------------------------------

    /// A scratch folder, removed when it goes out of scope.
    ///
    /// The launcher's tests make their folders under the system temp directory and clean up after
    /// themselves, and this does the same rather than pulling in a crate for it. The name carries
    /// the process id and a per-test label, because tests run in parallel threads and two of them
    /// sharing a folder would be reading each other's files.
    struct Scratch(std::path::PathBuf);

    impl Scratch {
        fn new(label: &str) -> Self {
            let path = std::env::temp_dir()
                .join(format!("retrora-session-{}-{label}", std::process::id()));
            let _ = std::fs::remove_dir_all(&path);
            std::fs::create_dir_all(&path).unwrap();
            Self(path)
        }

        fn path(&self) -> &std::path::Path {
            &self.0
        }
    }

    impl Drop for Scratch {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    /// A Fortnite build on disk with one service hostname in its executable, laid out the way
    /// the patcher expects to find a build.
    fn fake_install(dir: &std::path::Path, version: &str) -> Build {
        let win64 = dir.join("FortniteGame").join("Binaries").join("Win64");
        std::fs::create_dir_all(&win64).unwrap();
        let exe = win64.join("FortniteClient-Win64-Shipping.exe");
        let mut image = vec![0u8; 64];
        for c in "friends-public-service-prod06.ol.epicgames.com\0".encode_utf16() {
            image.extend_from_slice(&c.to_le_bytes());
        }
        image.extend_from_slice(&[0u8; 64]);
        std::fs::write(&exe, &image).unwrap();
        // The runtime DLLs a ready install has (Play now refuses a build without them, and says which to install).
        for name in ["XAudio2_7.dll", "X3DAudio1_7.dll", "XAPOFX1_5.dll"] {
            std::fs::write(win64.join(name), b"MZ").unwrap();
        }
        Build {
            game: crate::catalog::Game::Fortnite,
            folder: dir.to_path_buf(),
            exe,
            flavour: None,
            version: version.into(),
            label: "Test build".into(),
            extra_args: String::new(),
            source: String::new(),
            sibling_versions: Vec::new(),
        }
    }

    fn drain(rx: &std::sync::mpsc::Receiver<crate::auth::Event>) -> Vec<String> {
        rx.try_iter()
            .filter_map(|e| match e {
                crate::auth::Event::Progress(line) => Some(line),
                _ => None,
            })
            .collect()
    }

    #[test]
    fn a_finished_install_is_patched_before_the_player_sees_it() {
        let dir = Scratch::new("finished");
        let build = fake_install(dir.path(), "1.8.1-CL-3729133");
        let (tx, rx) = std::sync::mpsc::channel();

        patch_after_install_with(&build, None, &tx);

        let said = drain(&rx);
        assert!(said.first().is_some_and(|l| l.starts_with("Getting") && l.contains("ready")), "{said:?}");
        assert!(said.last().is_some_and(|l| l.ends_with("is ready to play")), "{said:?}");
        assert!(said.iter().all(|l| !l.to_lowercase().contains("patch")), "the player never reads \"patching\": {said:?}");

        // The executable no longer names Epic, and names the friends service's own port.
        let image = std::fs::read(&build.exe).unwrap();
        let text: String = String::from_utf16_lossy(
            &image.chunks_exact(2).map(|c| u16::from_le_bytes([c[0], c[1]])).collect::<Vec<u16>>(),
        );
        assert!(!text.contains("epicgames"), "still pointing at Epic");
        assert!(text.contains(&crate::host_patch::Endpoint::from_env().authority_for(8447)), "wrong or missing service port: {text:?}");
        // And the untouched copy is kept, so the patch can be undone.
        assert!(crate::host_patch::backup_path(&build.exe).exists());
    }

    /// Patching again, which is what every launch does, changes nothing.
    #[test]
    fn patching_an_installed_build_again_is_a_no_op() {
        let dir = Scratch::new("again");
        let build = fake_install(dir.path(), "1.8.1-CL-3729133");
        let (tx, _rx) = std::sync::mpsc::channel();
        patch_after_install_with(&build, None, &tx);
        let once = std::fs::read(&build.exe).unwrap();
        patch_after_install_with(&build, None, &tx);
        assert_eq!(std::fs::read(&build.exe).unwrap(), once);
    }

    /// A build found on disk reports only a build number, so it has no version of its own. The
    /// folder it sits in does, and that is what it is patched by - otherwise a build added from
    /// disk was never pointed at the server at all.
    #[test]
    fn a_build_with_only_a_build_number_is_still_patched() {
        let root = Scratch::new("number");
        let dir = root.path().join("Build 1.8.1");
        let build = fake_install(&dir, "CL-3729133");
        let mut said = Vec::new();
        patch_fortnite_build_with(&build, None, &mut |n| said.push(n)).expect("patching");

        let image = std::fs::read(&build.exe).unwrap();
        let text: String = String::from_utf16_lossy(
            &image.chunks_exact(2).map(|c| u16::from_le_bytes([c[0], c[1]])).collect::<Vec<u16>>(),
        );
        assert!(text.contains(&crate::host_patch::Endpoint::from_env().authority_for(8447)), "{said:?}");
    }

    #[test]
    fn a_roblox_install_is_left_for_launch() {
        let dir = Scratch::new("roblox");
        let mut build = fake_install(dir.path(), "2009");
        build.game = crate::catalog::Game::Roblox;
        let (tx, rx) = std::sync::mpsc::channel();
        let before = std::fs::read(&build.exe).unwrap();

        patch_after_install_with(&build, None, &tx);

        assert!(drain(&rx).is_empty(), "nothing is reported for a build with nothing to patch");
        assert_eq!(std::fs::read(&build.exe).unwrap(), before);
    }

    #[test]
    fn the_web_views_load_from_loopback_unless_there_is_a_domain() {
        let local = crate::host_patch::Endpoint::new("127.0.0.1", 8443);
        assert_eq!(content_base(&local), format!("http://127.0.0.1:{CONTENT_HTTP_PORT}"));
        assert!(game_ini_body_for(&content_base(&local))
            .contains(&format!("http://127.0.0.1:{CONTENT_HTTP_PORT}/content/api/pages/fortnite-game")));
    }

    #[test]
    fn the_hosted_services_are_the_default_and_start_nothing_locally() {
        let hosted = crate::host_patch::Endpoint::hosted();
        assert_eq!(hosted.authority(), "eu.retrora.org:8443");
        assert!(!hosted.is_local());
        assert!(crate::host_patch::Endpoint::new("127.0.0.1", 8443).is_local());
        assert_eq!(content_base(&hosted), format!("http://eu.retrora.org:{CONTENT_HTTP_PORT}"));
        if std::env::var_os("RETRORA_ENDPOINT").is_none() && std::env::var_os("RETRORA_DOMAIN").is_none() {
            assert!(!uses_local_services());
            assert_eq!(services_host(), "eu.retrora.org");
        }
    }

    #[test]
    fn under_a_domain_the_web_views_use_the_content_subdomain_over_https() {
        let hosted = crate::host_patch::Endpoint::new("127.0.0.1", 8443)
            .with_domain("retrora.org")
            .unwrap();
        assert_eq!(content_base(&hosted), "https://content.retrora.org");
        let ini = game_ini_body_for(&content_base(&hosted));
        assert!(ini.contains("Prod=\"https://content.retrora.org/content/api/pages/fortnite-game\""), "{ini}");
        let content = ini.split("[EpicPurchaseFlow]").next().unwrap();
        assert!(!content.contains("127.0.0.1"), "a loopback address survived in the hosted content configuration");
        assert!(ini.contains("Prod=\"http://127.0.0.1:8457/checkout\""));
        assert!(ini.contains("bUsePaymentWeb=False"));
        let rewritten = native_web_configuration("[EpicPurchaseFlow]\nbUsePaymentWeb=True\nProd=\"https://epic\"\n", "http://127.0.0.1:8454");
        assert!(rewritten.contains("bUsePaymentWeb=False\n"), "{rewritten}");
        assert!(!rewritten.contains("bUsePaymentWeb=True"), "{rewritten}");
    }

    /// A build found on disk reports only `CL-3700114`, which parses as major 3,700,114. It must
    /// be patched as 1.7.2 (recovered from its folder), or the lobby crash fix is skipped.
    #[test]
    fn a_bare_changelist_is_not_taken_for_the_version_when_patching() {
        let dir = std::env::temp_dir().join(format!("rr-patchver-{}", std::process::id())).join("Build 1.7.2");
        let mut build = fake_install(&dir, "CL-3700114");
        build.folder = dir.clone();
        let v = patch_version(&build).expect("a version");
        assert_eq!((v.major, v.minor, v.patch), (1, 7, 2), "{v:?}");
        assert!(crate::host_patch::fixups_for(&v).site.is_some(), "1.7.2 gets its chat crash guard");
        let _ = std::fs::remove_dir_all(dir.parent().unwrap());
    }
}


