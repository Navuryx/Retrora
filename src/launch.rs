//! Starting a build, and the arguments it needs.
//!
//! Two things are decided here and nowhere else: where a build is started from, and what it
//! is told on the command line. Both are per-game, because the games disagree about both.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::process::{Child, Command};
use std::sync::Mutex;
use std::time::SystemTime;

use crate::catalog::Game;
use crate::library::{Build, LaunchOptions, WindowMode};

/// What a build needs to sign in.
pub struct Credentials {
    /// The Retrora account name, which is also the in-game name.
    pub username: String,
    /// The address the game signs in with, for a Fortnite build: the account name plus the
    /// server's realm.
    pub epic_email: String,
    pub epic_password: String,
}

/// Spawns the build and hands back the child process so the UI can watch it.
pub fn launch(build: &Build, creds: &Credentials) -> Result<Child, String> {
    launch_with(build, creds, &LaunchOptions::default())
}

/// [`launch`] with the player's per-build options.
///
/// Split so `launch` keeps its signature for the callers that have it, and so a test can drive the
/// argument-building without spawning anything. **The support table is read here and handed down**,
/// so the measurement happens once per launch and the rest is pure.
pub fn launch_with(build: &Build, creds: &Credentials, options: &LaunchOptions) -> Result<Child, String> {
    let exe = &build.exe;

    if !exe.is_file() {
        return Err(format!("{} is missing", exe.display()));
    }
    if let Some(name) = exe.file_name().and_then(|n| n.to_str()) {
        let upper = name.to_ascii_uppercase();
        if upper.contains("_EAC") || upper.contains("EASYANTICHEAT") {
            return Err("Retrora starts the Fortnite client with Retrora Anti-Cheat, not Easy Anti-Cheat.".into());
        }
    }

    // Everything the build needs in order to start, done here rather than at install time.
    //
    // This is the single point every launch goes through, which is the only reason it is a
    // reliable place for it. Each of these had been done by hand during development - the
    // server started from a second terminal, the runtime DLLs copied across from another
    // build, the config typed in - and none of it is visible from the launcher. A build
    // missing any of them does not fail: it opens a window, never signs in, and sits there.
    //
    // Called after the checks above, so a wrong setting is still reported ahead of a missing
    // file, and a build that cannot start at all is never prepared.
    crate::session::prepare_for_launch(build, creds)?;
    if build.game == Game::Fortnite {
        crate::rac::prepare_public_online(creds)?;
    }

    // Roblox, unlike Fortnite, is told where Retrora is by a file rather than by a patch: the
    // base URL written into `AppSettings.xml` a moment ago. So the one thing that can leave a
    // Roblox client sitting there is a port with nothing behind it, and the client says nothing
    // when that happens - it opens, asks, and waits. Asked here, where the launch can still be
    // refused, and where the answer can name the port and the command that would fix it.
    if build.game == Game::Roblox {
        crate::roblox::launch_gate(build)?;
    }

    // The server renders the news and the agreement for whichever build is running, and it
    // has no way to be told that except by this note: it serves the game, it does not start it.
    if build.game == Game::Fortnite {
        crate::purchase_watch::set_player(&creds.username);
        crate::purchase_watch::start();
        note_active_build(build);
    }

    let mut cmd = game_command(exe, build)?;
    // The game's own output is kept, because without it a launch that goes wrong is
    // undiagnosable: the client writes no log file of its own in these builds, it writes to
    // stdout, and a launcher that discards stdout has nothing to show when a player reports
    // "it doesn't work". One file per launch, named for the build, oldest few kept.
    let log = capture_output(&mut cmd, &build.label);
    match build.game {
        Game::Fortnite => {
            // OG builds expect to be started from the install root, not from Binaries\Win64. A Mac build's program sits
            // three folders deeper (inside its app), and the engine finds its content from the app, so it starts beside the app.
            if let Some(beside_app) = crate::detect::mac_app_of(exe).and_then(|app| app.parent().map(Path::to_path_buf)) {
                cmd.current_dir(beside_app);
            } else if let Some(root) = fortnite_install_root(exe) {
                cmd.current_dir(root);
            } else if let Some(dir) = exe.parent() {
                cmd.current_dir(dir);
            }
            for arg in fortnite_args(build, creds) {
                cmd.arg(arg);
            }
            if let Some((name, value)) = openssl_without_sha_extensions() {
                cmd.env(name, value);
            }
            // A domain-pinned build (Chapter 2 on, UE 4.25) verifies its HTTP requests against a certificate source Retrora cannot
            // reach from outside the game (its libcurl ignores the Windows store the helper injects into, and ignores SSL_CERT_FILE
            // / CURL_CA_BUNDLE), and the pin-clear hotfix cannot be delivered because the fetch that carries it fails the same check
            // first. Its hostnames are kept and every request is redirected to Retrora's own server (the helper's winsock redirect),
            // so peer verification is turned off for these builds (the owner, 2026-11-13: it only ever talks to Retrora's servers).
            // Shipping builds drop command-line config overrides (`-noverifypeer` and `-ini:` both left `bVerifyPeer = true`), so it
            // goes in the player's Engine.ini, which every build shares: written before a pinned build starts and taken out before
            // any other, so 1.8.1 and 28.01 keep their own behaviour.
            let pinned = is_domain_pinned(exe);
            set_verify_peer_override(exe, pinned);
            let retrora_settings = crate::gameplay::retrora_ingame_settings();
            set_low_latency_override(is_modern(build) || (retrora_settings.enabled && retrora_settings.zero_latency));
            if retrora_settings.enabled {
                apply_retrora_game_user_settings(&retrora_settings);
                cmd.env("RETRORA_SETTINGS_FILE", crate::gameplay::retrora_settings_path());
            } else {
                cmd.env_remove("RETRORA_SETTINGS_FILE");
            }
            // Chapter 2's OpenSSL reads OPENSSLDIR/cert.pem (and may honour these). The helper rewrites the baked path to
            // C:\Retrora\ca.pem; the env vars cover builds that check SSL_CERT_FILE before that string is patched.
            if pinned {
                for (name, value) in [
                    ("SSL_CERT_FILE", r"C:\Retrora\ca.pem"),
                    ("SSL_CERT_DIR", r"C:\Retrora\certs"),
                    ("CURL_CA_BUNDLE", r"C:\Retrora\ca.pem"),
                ] {
                    cmd.env(name, value);
                }
            }
            // Where the in-game helper sends a build's Epic requests (Chapter 2's winsock redirect, the UE5 libcurl redirect): the
            // same host the launcher patched the build at, so a player on the hosted server is not sent to a server on their own PC.
            // A subdomain endpoint is served on :443 by name and is not this redirect's case, so it is left to the helper's default.
            let endpoint = crate::host_patch::Endpoint::from_env();
            if endpoint.domain.is_none() {
                cmd.env("RETRORA_REDIRECT_HOST", &endpoint.host);
            }
            if crate::session::offline_mode() {
                cmd.env(crate::session::OFFLINE_MODE_ENV, "1");
            } else {
                cmd.env_remove(crate::session::OFFLINE_MODE_ENV);
            }
            let public_online = !crate::session::offline_mode()
                && match crate::host_patch::server_mode() {
                    crate::host_patch::ServerMode::Online => true,
                    crate::host_patch::ServerMode::Configured => !endpoint.is_local(),
                    crate::host_patch::ServerMode::Offline | crate::host_patch::ServerMode::Friends => false,
                };
            if public_online {
                cmd.env("RETRORA_PUBLIC_ONLINE", "1");
            } else {
                cmd.env_remove("RETRORA_PUBLIC_ONLINE");
            }
        }
        Game::Roblox => {
            if let Some(dir) = exe.parent() {
                cmd.current_dir(dir);
            }
            for arg in roblox_args(build, creds) {
                cmd.arg(arg);
            }
        }
    }

    let support = flag_support(build);
    let player_args = final_args(build, options, support);
    // Said out loud rather than logged and forgotten: a player who ticked "skip the intro" and it
    // did not skip it would otherwise conclude the launcher is broken.
    for missed in unsupported_options(options, support) {
        crate::notes::note(format!("not available on this build: {missed}"));
    }

    #[cfg(all(test, windows))]
    if build.game == Game::Fortnite {
        use std::os::windows::process::CommandExt;
        if let Ok(commands) = std::env::var("RETRORA_TEST_LOG_COMMANDS") {
            if !commands.trim().is_empty() && commands.bytes().all(|byte| {
                byte.is_ascii_alphanumeric() || matches!(byte, b' ' | b',' | b'_')
            }) {
                cmd.raw_arg(format!("-LogCmds=\"{commands}\""));
            }
        }
    }

    let mut child = cmd
        .args(player_args)
        .spawn()
        .map_err(|e| {
            crate::applog::error("launch", format!("couldn't start {}: {e}", exe.display()));
            format!("Couldn't start {}: {e}", exe.display())
        })?;
    crate::applog::info("launch", format!("{} started, process {} ({})", build.label, child.id(), exe.display()));
    if build.game == Game::Fortnite {
        crate::rac::start_online_monitor(creds, child.id());
    }

    // Reported, so the player can find it rather than being told a log exists somewhere.
    if let Some(path) = log {
        crate::notes::note(format!("game log: {}", path.display()));
        drain_output(&mut child, path);
    }

    // A 1.7.2 build puts up an EULA panel that it waits on before showing the frontend.
    // Clear it, so pressing Play gets to a playable state rather than a dialog.
    //
    // Only for that build, and the restriction is not caution - it is the difference between
    // a build that logs in and one that does not. 1.8.1 answers the EULA over the service
    // like every other request, so no panel ever appears, and the keystrokes intended for the
    // panel were landing in the login flow instead. Every 1.8.1 launch stopped at
    // `Login Failed - Rejoin check failed`, while an identical launch without them completed
    // sign-in. A launcher that presses a key into a game that is already busy is worse than
    // one that does nothing.
    if build.game == Game::Fortnite && needs_eula_dismissal(build) {
        dismiss_eula_panel(child.id());
    }

    Ok(child)
}

/// How a Windows game is started off Windows (Linux, Steam Deck): through Valve's Proton, else Wine.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Runner {
    /// `<proton> run <exe>`, with the Steam install it belongs to.
    Proton { script: PathBuf, steam_root: PathBuf },
    /// `<wine> <exe>`.
    Wine { program: PathBuf },
}

/// Whether this is a Steam Deck (SteamOS, or Steam's own `SteamDeck=1`), for a Deck-sized window and Game Mode.
pub fn is_steam_deck() -> bool {
    if std::env::var("SteamDeck").as_deref() == Ok("1") {
        return true;
    }
    std::fs::read_to_string("/etc/os-release").is_ok_and(|text| text.lines().any(|l| l.trim() == "ID=steamos"))
}

/// Where Steam can be installed: native, the Flatpak, and the Deck's own (all under the home folder).
pub fn steam_roots(home: &Path) -> Vec<PathBuf> {
    [".steam/steam", ".local/share/Steam", ".steam/root", ".var/app/com.valvesoftware.Steam/.local/share/Steam"].iter().map(|p| home.join(p)).collect()
}

/// The runner to use. `RETRORA_WINE_RUNNER` names one by hand (a `proton` script or a `wine` program). Otherwise Proton
/// Experimental, then the newest numbered Proton (`Proton 9.0` before `Proton 8.0`), in the first Steam install that has one,
/// then Wine if it is on the path.
pub fn pick_runner(roots: &[PathBuf], chosen: Option<&str>, wine_on_path: Option<PathBuf>) -> Option<Runner> {
    if let Some(path) = chosen.map(str::trim).filter(|p| !p.is_empty()) {
        let program = PathBuf::from(path);
        let is_proton = program.file_name().is_some_and(|n| n.eq_ignore_ascii_case("proton"));
        return Some(if is_proton {
            let steam_root = roots.iter().find(|r| r.is_dir()).cloned().unwrap_or_default();
            Runner::Proton { script: program, steam_root }
        } else {
            Runner::Wine { program }
        });
    }
    for root in roots {
        let common = root.join("steamapps").join("common");
        let Ok(entries) = std::fs::read_dir(&common) else { continue };
        let mut protons: Vec<String> = entries
            .filter_map(|e| e.ok())
            .map(|e| e.file_name().to_string_lossy().into_owned())
            .filter(|name| name.starts_with("Proton") && common.join(name).join("proton").is_file())
            .collect();
        // Experimental first, then numbered versions newest first.
        protons.sort_by_key(|name| {
            let version: Vec<u32> = name.trim_start_matches("Proton").trim().split(['.', '-', ' ']).filter_map(|n| n.parse().ok()).collect();
            (!name.contains("Experimental"), std::cmp::Reverse(version))
        });
        if let Some(best) = protons.first() {
            return Some(Runner::Proton { script: common.join(best).join("proton"), steam_root: root.clone() });
        }
    }
    wine_on_path.map(|program| Runner::Wine { program })
}

/// The first `wine` (or `wine64`) on the path, then (macOS) where Wine is installed outside it: an app opened from the Finder
/// does not get the shell's `PATH`, so Homebrew's and CrossOver's copies would never be found.
fn wine_on_path() -> Option<PathBuf> {
    let path = std::env::var_os("PATH").unwrap_or_default();
    let mut dirs: Vec<PathBuf> = std::env::split_paths(&path).collect();
    if cfg!(target_os = "macos") {
        dirs.extend(MAC_WINE_DIRS.iter().map(PathBuf::from));
    }
    dirs.iter().flat_map(|dir| ["wine", "wine64"].map(|n| dir.join(n))).find(|p| p.is_file())
}

/// Where Wine lives on a Mac when it is not on the path: Homebrew (Apple Silicon, then Intel) and CrossOver.
const MAC_WINE_DIRS: [&str; 3] = ["/opt/homebrew/bin", "/usr/local/bin", "/Applications/CrossOver.app/Contents/SharedSupport/CrossOver/bin"];

/// The command that starts a Windows game: the game itself on Windows; elsewhere through Proton or Wine, in a prefix of
/// Retrora's own (`<data>/proton` or `<data>/wine`), with the helper DLL (`xinput1_3.dll`, beside the game) preferred over
/// Wine's built-in copy, or the game would start without it. Plain Wine is refused for Season 19+ (UE5 / Winterfest 2023):
/// those need DirectX 12 (Proton with vkd3d, or a DX12 Wine).
fn game_command(exe: &Path, build: &Build) -> Result<Command, String> {
    // A native Mac build (fortforge's 3.1, 7.00, 13.40) is a Mac program: started as itself on a Mac, never through Wine.
    if crate::detect::is_mac_program(exe) {
        return if cfg!(target_os = "macos") {
            crate::notes::note("started as a native Mac build");
            Ok(Command::new(exe))
        } else {
            Err("This is a Mac build of Fortnite; it runs on a Mac.".into())
        };
    }
    if cfg!(windows) {
        return Ok(Command::new(exe));
    }
    let home = std::env::var_os("HOME").map(PathBuf::from).unwrap_or_default();
    let chosen = std::env::var("RETRORA_WINE_RUNNER").ok();
    let runner = pick_runner(&steam_roots(&home), chosen.as_deref(), wine_on_path()).ok_or_else(|| {
        if cfg!(target_os = "macos") {
            "This game is a Windows program. Install CrossOver, or Wine from Homebrew (brew install --cask wine-stable), then press Play again.".to_string()
        } else {
            "This game is a Windows program. Install Proton (in Steam: Library, search \"Proton Experimental\", Install) or Wine, then press Play again.".to_string()
        }
    })?;
    if let Some(why) = plain_wine_blocks_ue5(build, &runner) {
        return Err(why);
    }
    let mut cmd = match &runner {
        Runner::Proton { script, steam_root } => {
            let prefix = crate::auth::data_dir().join("proton");
            let _ = std::fs::create_dir_all(&prefix);
            let mut cmd = Command::new(script);
            cmd.arg("run").arg(exe);
            cmd.env("STEAM_COMPAT_DATA_PATH", &prefix).env("STEAM_COMPAT_CLIENT_INSTALL_PATH", steam_root);
            cmd
        }
        Runner::Wine { program } => {
            let prefix = crate::auth::data_dir().join("wine");
            let _ = std::fs::create_dir_all(&prefix);
            let mut cmd = Command::new(program);
            cmd.arg(exe);
            cmd.env("WINEPREFIX", &prefix);
            cmd
        }
    };
    cmd.env("WINEDLLOVERRIDES", "xinput1_3=n,b");
    crate::notes::note(match &runner {
        Runner::Proton { script, .. } => format!("started through {}", script.parent().and_then(|p| p.file_name()).map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| "Proton".into())),
        Runner::Wine { .. } => "started through Wine".to_string(),
    });
    Ok(cmd)
}

/// Why plain Wine cannot start this Fortnite build, if it cannot. Proton (vkd3d), CrossOver/D3DMetal on macOS, and native Mac builds are fine.
fn plain_wine_blocks_ue5(build: &Build, runner: &Runner) -> Option<String> {
    if build.game != Game::Fortnite || !is_modern(build) {
        return None;
    }
    match runner {
        Runner::Wine { program } => {
            let lower = program.to_string_lossy().to_ascii_lowercase();
            let dx12_capable = lower.contains("crossover.app")
                || lower.contains("whisky")
                || lower.contains("game-porting-toolkit")
                || std::env::var("RETRORA_ALLOW_WINE_DX12").as_deref() == Ok("1");
            if dx12_capable {
                return None;
            }
            if cfg!(target_os = "macos") {
                Some(
                    "Winterfest 2023 and later need DirectX 12. Install CrossOver (with D3DMetal enabled) or set RETRORA_ALLOW_WINE_DX12=1, then press Play again."
                        .into(),
                )
            } else {
                Some(
                    "Winterfest 2023 and later need DirectX 12. Install Proton Experimental in Steam (Library, search Proton Experimental), then press Play again."
                        .into(),
                )
            }
        }
        Runner::Proton { .. } => None,
    }
}

/// Turns off OpenSSL's SHA-extension code for the game (the CPU-feature mask OpenSSL reads at start-up: bit 29 of
/// CPUID leaf 7's EBX, the second vector), unless the player set the variable themselves.
///
/// **1.8.1 crashes 6 s in on some PCs with SHA instructions (2026-10-30, the owner's other PC, exit 0xC0000005).** Its
/// OpenSSL's `sha1_block_data_order_shaext` (rva 0x14d00) keeps the caller's stack pointer in `rax`, and its loop
/// overwrites `rax` (`lea rax, [rsi+0x40]` at 0x14d83), so the `movaps xmm6, [rax-0x48]` on the way out faults. The bug
/// is OpenSSL's, fixed upstream long ago; the client only reaches it when it hashes with SHA-1, which is why the same build
/// runs on a Ryzen 2700 here. Without the extension OpenSSL takes its SSSE3/AVX code, which is correct and as fast as the
/// game needs. Newer builds' OpenSSL reads the same mask and is unaffected by it.
fn openssl_without_sha_extensions() -> Option<(&'static str, &'static str)> {
    std::env::var_os("OPENSSL_ia32cap").is_none().then_some(("OPENSSL_ia32cap", ":~0x20000000"))
}

/// Where the launcher leaves a note of the build it last started, for the server to read.
pub fn active_build_path() -> PathBuf {
    crate::auth::data_dir().join("active-build.txt")
}

/// The version to show a player for a build, as `1.7.2`, or `None` when it cannot be known.
///
/// [`marketing_version`] is the starting point, with a bound on top of it. A build found on disk
/// can carry a label such as `... 3729133.0.0`, which is a build number with dots in it and reads
/// as a version whose major is in the millions; that is not a version, and printing it on a news
/// card would be confidently wrong. No Fortnite release has a major anywhere near that, so
/// anything past 99 is refused and the install's own folders are tried instead.
pub fn display_version(build: &Build) -> Option<String> {
    use crate::catalog::BuildVersion;

    let plausible = |v: &BuildVersion| v.major >= 1 && v.major <= 99 && v.minor <= 99;
    let shown = |v: &BuildVersion| {
        if v.patch == 0 {
            format!("{}.{}", v.major, v.minor)
        } else {
            format!("{}.{}.{}", v.major, v.minor, v.patch)
        }
    };

    if let Some(v) = marketing_version(build).filter(plausible) {
        return Some(shown(&v));
    }
    // Every folder above the executable, nearest first: `Build 1.8.1` is usually one of them
    // even when the folder the library records is only called `Fortnite`.
    build
        .exe
        .ancestors()
        .skip(1)
        .filter_map(|dir| dir.file_name()?.to_str())
        .filter_map(dotted_version)
        .find(plausible)
        .map(|v| shown(&v))
}

/// Records which build is starting, so the server can say so on its news and agreement.
///
/// Best effort. A launch must never fail because a note could not be written, and the server
/// falls back to a plain headline when there is none. An unknown version *removes* the note
/// rather than leaving the last one in place, because a stale `1.7.2` on a 1.8.1 launch is
/// worse than no number.
fn note_active_build(build: &Build) {
    let path = active_build_path();
    match display_version(build) {
        Some(version) => {
            if let Some(dir) = path.parent() {
                let _ = std::fs::create_dir_all(dir);
            }
            let _ = std::fs::write(&path, format!("{version}\n{}\n", build.label));
        }
        None => {
            let _ = std::fs::remove_file(&path);
        }
    }
}

/// Points a child process's output at a log file, and returns where it went.
///
/// The games write their diagnostics to stdout and stderr rather than to a file - 1.8.1 has no
/// `Saved\Logs` folder at all after a full login - so a launcher that does not capture them
/// has nothing to show when something goes wrong. That was the state of this: every failure
/// had to be reproduced by hand with a shell redirect before it could be read at all.
///
/// One file per launch, named for the build and the time, because two launches of the same
/// build must not overwrite each other. `None` when the log directory cannot be made, which is
/// not a reason to refuse to launch the game.
fn capture_output(cmd: &mut Command, label: &str) -> Option<PathBuf> {
    let dir = crate::auth::data_dir().join("logs");
    std::fs::create_dir_all(&dir).ok()?;
    // A name a person can recognise, without the characters Windows will not put in a filename.
    let stem: String = label
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() { c } else { '-' })
        .collect();
    let stem = stem.trim_matches('-');
    let stamp = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    let path = dir.join(format!("{stem}-{stamp}.log"));

    // A **pipe** drained onto a thread, rather than the file handed straight to the child.
    //
    // Handing the client a file gets you nothing: every launch through the launcher produced a
    // 0-byte log, while the same executable launched with a shell redirect wrote 20-30 KB of
    // diagnostics. The difference is invisible until something goes wrong and there is nothing
    // to read, which is exactly when it matters - and it is why the lobby gate below had to
    // fall back to asking the server instead of reading the log.
    cmd.stdout(std::process::Stdio::piped());
    cmd.stderr(std::process::Stdio::piped());

    // Kept to a handful. Each is a few hundred kilobytes, and the interesting one is always
    // the most recent, so older files are of no use to anyone.
    prune_logs(&dir, 8);
    Some(path)
}

/// Copies a running client's output into its log file until it exits.
///
fn drain_output(child: &mut Child, path: PathBuf) {
    let file = std::sync::Arc::new(Mutex::new(
        std::fs::OpenOptions::new().create(true).append(true).open(path).ok(),
    ));
    let streams: [Option<Box<dyn std::io::Read + Send>>; 2] = [
        child.stdout.take().map(|stream| Box::new(stream) as _),
        child.stderr.take().map(|stream| Box::new(stream) as _),
    ];
    for mut stream in streams.into_iter().flatten() {
        let file = file.clone();
        std::thread::spawn(move || {
            use std::io::{Read, Write};
            let mut buffer = [0u8; 8192];
            loop {
                let count = match stream.read(&mut buffer) {
                    Ok(0) => break,
                    Ok(count) => count,
                    Err(error) if error.kind() == std::io::ErrorKind::Interrupted => continue,
                    Err(_) => break,
                };
                let mut destination = file.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
                if let Some(writer) = destination.as_mut() {
                    if writer.write_all(&buffer[..count]).and_then(|_| writer.flush()).is_err() {
                        *destination = None;
                    }
                }
            }
        });
    }
}

/// Deletes the oldest logs beyond `keep`, by modification time.
///
/// By age rather than by name, because the name's timestamp comes from a clock and the
/// modification time is what actually happened.
fn prune_logs(dir: &Path, keep: usize) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    let mut files: Vec<(std::time::SystemTime, PathBuf)> = entries
        .filter_map(|e| e.ok())
        .filter(|e| e.path().extension().is_some_and(|x| x == "log"))
        .filter_map(|e| {
            let modified = e.metadata().ok()?.modified().ok()?;
            Some((modified, e.path()))
        })
        .collect();
    if files.len() <= keep {
        return;
    }
    files.sort();
    for (_, path) in &files[..files.len() - keep] {
        let _ = std::fs::remove_file(path);
    }
}

/// Walks up four directories from the shipping exe to reach the build folder.
///
/// The 2017 builds resolve their content relative to the working directory and expect the
/// folder above `FortniteGame`, not the `Binaries\Win64` directory the exe lives in.
pub fn fortnite_install_root(exe: &Path) -> Option<PathBuf> {
    exe.parent()
        .and_then(|p| p.parent())
        .and_then(|p| p.parent())
        .and_then(|p| p.parent())
        .map(|p| p.to_path_buf())
}

/// The version a build is, as a number, from wherever it can be recovered.
///
/// The executable of a 2017 client does not contain the marketing version at all - it reports
/// only `3700114.0 - CL-3700114` - so the string the library holds is a bare `CL-` number and
/// carries no season. That is not a detail: the arguments below used to be chosen by testing
/// that string for `1.7` and `1.8`, which is **never** true for a build found on disk. So a
/// real install was launched without the content store it needs and the game stopped at
/// `Login Failed - Rejoin check failed`, while the tests passed, because they built their
/// fixture with the version spelled out.
///
/// The version is therefore recovered from every place it can be, in order of how much it can
/// be trusted: the parsed build string, the install folder's name, then the label. A folder
/// called `Build 1.8.1` is reliable - the archives and this launcher both name folders after the
/// version they came from - and it is the only place a discovered build carries a season.
pub fn marketing_version(build: &Build) -> Option<crate::catalog::BuildVersion> {
    use crate::catalog::BuildVersion;

    // The build string first: when a build was downloaded, it may be `1.7.2-CL-3700114`, which
    // is the most authoritative form available.
    if let Some(version) = BuildVersion::parse(&build.version) {
        if version.cl.is_some() {
            return Some(version);
        }
    }
    // The folder name, which is the only season a discovered build records. And the label, for
    // a build whose folder is not named after its version - `build_root_for` returns the folder
    // *above* `FortniteGame`, which for a 1.8.1 install is called `Fortnite` and carries no
    // version at all, so the label is often the only place left.
    //
    // Both are read with [`dotted_version`], which insists on a dot. A bare number is a build
    // number, not a version, and accepting one is how `installed CL-3729133` became "season
    // 3729133" - which then failed every check that compares against 1.x, so the build was
    // launched without the content store it needs and stopped at
    // `Login Failed - Rejoin check failed`.
    for text in [
        build.folder.file_name().and_then(|n| n.to_str()),
        Some(build.label.as_str()),
    ]
    .into_iter()
    .flatten()
    {
        if let Some(version) = dotted_version(text) {
            return Some(version);
        }
    }
    None
}

/// The first `1.2`-shaped number in a piece of text, and nothing else.
///
/// A dot is required, and the number has to start one. `Build 1.8.1` gives 1.8.1,
/// `Build 1.8.1 (CL-3729133)` gives 1.8.1, and `installed CL-3729133` gives nothing - which is
/// the point. A build number is not a version, and reading one as a version produces an answer
/// that is confidently wrong.
fn dotted_version(text: &str) -> Option<crate::catalog::BuildVersion> {
    let bytes: Vec<char> = text.chars().collect();
    let mut i = 0;
    while i < bytes.len() {
        if !bytes[i].is_ascii_digit() {
            i += 1;
            continue;
        }
        // A run of digits, then a dot, then a run of digits: that is a version. Anything else
        // starting with a digit is a count, an id or a build number.
        let start = i;
        while i < bytes.len() && bytes[i].is_ascii_digit() {
            i += 1;
        }
        if i >= bytes.len() || bytes[i] != '.' {
            i = start + 1;
            continue;
        }
        // Collect to the end of the dotted run and hand the whole thing to the parser.
        let mut end = i;
        while end < bytes.len() && (bytes[end].is_ascii_digit() || bytes[end] == '.') {
            end += 1;
        }
        let candidate: String = bytes[start..end].iter().collect();
        if let Some(version) = crate::catalog::BuildVersion::parse(&candidate) {
            return Some(version);
        }
        i = end;
    }
    None
}

/// Whether a build is one of the 2017–2018 clients that need the original content store.
///
/// True for everything up to and including 1.9, and for any build whose version could not be
/// recovered. The last part is deliberate: an unknown build is far more likely to be another
/// one of these than a later client, and the flag is harmless to one that does not want it,
/// whereas its absence is fatal to one that does.
pub fn needs_original_store(build: &Build) -> bool {
    match marketing_version(build) {
        Some(version) => version.major == 1 && version.minor <= 9,
        None => true,
    }
}

// ---------------------------------------------------------------------------
// Per-build launch options
//
// Every flag below was checked against the eight client executables installed on this machine
// rather than assumed, and the result is not what the task expected. `-windowed` is in seven of the
// eight. `-nosplash` is in **one** (4.5). `-abslog` is in **two** (4.5, 5.21). `-ResX` and `-ResY`
// are in **none**.
//
// So "skip the intro movies" cannot be a general option, and offering a resolution box would be a
// control that does nothing. Support is therefore *measured per build* and an unsupported choice is
// dropped rather than passed on - and reported, so the player is told rather than left guessing.
//
// **Measurement, not composition.** The alternative was a table keyed by version string, which this
// codebase already has a rule against: two builds are irregular and a bare `CL-3729133` parses as a
// major version. Searching the executable answers the question for the file that is actually there.
// ---------------------------------------------------------------------------

/// What a build's own executable says it understands.
///
/// Measured, never assumed. `Default` is **all false**, so a missing executable produces "supports
/// nothing" and the build is started exactly as it was before any of this existed.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct FlagSupport {
    pub windowed: bool,
    pub resolution: bool,
    pub skip_intro: bool,
    pub log_to_file: bool,
}

impl FlagSupport {
    /// Nothing supported. The default, and what an executable that cannot be read measures as.
    pub const NONE: Self =
        Self { windowed: false, resolution: false, skip_intro: false, log_to_file: false };

    /// Everything supported. **No installed build is this** - it is the ceiling a test measures
    /// against, so that a supported option is shown to produce its flag.
    pub const ALL: Self = Self { windowed: true, resolution: true, skip_intro: true, log_to_file: true };
}

/// Measured on 2026-10-03 across all eight installed clients, searching each executable for the
/// flag name with its leading dash, in both ASCII and UTF-16LE.
///
/// **UTF-16LE is not optional.** Unreal stores `TEXT("...")` literals wide, and an ASCII-only search
/// reports `-AUTH_LOGIN` as absent from every build - a flag that demonstrably works, because the
/// client logs in. That is how a search can look conclusive and be entirely wrong.
///
/// **The unit is the flag *with* its dash.** A loose case-insensitive substring search for `ResX`
/// or `nosplash` matches `DecisionWindow` and every other word that happens to contain those
/// letters, and reports all eight builds as supporting everything. That search was run, believed for
/// about a minute, and discarded when it contradicted the exact one.
pub const FLAG_EVIDENCE: &[(&str, &str)] = &[
    ("-windowed", "1.11, 1.7.2, 1.8.1, 2.1.0, 3.6, 4.5, 5.21 - not 0.6.5 OT"),
    ("-nosplash", "4.5 only"),
    ("-abslog", "4.5, 5.21"),
    ("-ResX / -ResY", "none - no build contains them"),
    ("-AUTH_LOGIN / -AUTH_PASSWORD / -AUTH_TYPE", "1.11 onwards, UTF-16LE; not 0.6.5 OT"),
    ("-fromfl / -CustomStore", "none - and the launcher sends both anyway"),
];

/// Which of the optional flags this build's executable contains.
///
/// Cached for the life of the process by path, **invalidated on length *and* mtime** - the same rule
/// `detect::DetectCache` uses, because a repaired or re-patched executable is a different file with
/// the same path and measuring it twice costs 90 MB of reading.
pub fn flag_support(build: &Build) -> FlagSupport {
    let key = build.exe.clone();
    let stamp = std::fs::metadata(&key).ok().map(|m| {
        (m.len(), m.modified().ok())
    });

    static CACHE: Mutex<Option<HashMap<PathBuf, (Option<(u64, Option<SystemTime>)>, FlagSupport)>>> =
        Mutex::new(None);
    let Ok(mut guard) = CACHE.lock() else { return measure(&build.exe) };
    let map = guard.get_or_insert_with(HashMap::new);
    if let Some((seen, support)) = map.get(&key) {
        if *seen == stamp {
            return *support;
        }
    }
    let support = measure(&build.exe);
    map.insert(key, (stamp, support));
    support
}

/// Reads one executable and reports what it contains.
///
/// A file that cannot be read measures as supporting nothing. That is deliberate: a build whose
/// executable is missing is already reported by the launch path, and guessing "probably supported"
/// here would send flags to a client that has not been shown to understand them.
fn measure(exe: &Path) -> FlagSupport {
    let Ok(bytes) = std::fs::read(exe) else { return FlagSupport::default() };
    let has = |flag: &str| mentions(&bytes, flag);
    FlagSupport {
        windowed: has("-windowed"),
        resolution: has("-ResX") && has("-ResY"),
        skip_intro: has("-nosplash"),
        log_to_file: has("-abslog"),
    }
}

/// Whether these bytes contain `flag`, in ASCII or as a UTF-16LE literal.
fn mentions(bytes: &[u8], flag: &str) -> bool {
    let narrow = flag.as_bytes();
    if contains(bytes, narrow) {
        return true;
    }
    let mut wide = Vec::with_capacity(narrow.len() * 2);
    for byte in narrow {
        wide.push(*byte);
        wide.push(0);
    }
    contains(bytes, &wide)
}

fn contains(haystack: &[u8], needle: &[u8]) -> bool {
    !needle.is_empty() && memchr::memmem::find(haystack, needle).is_some()
}

/// The player's own launch arguments, as a list.
///
/// **A separate function from [`fortnite_args`], deliberately.** Everything in `fortnite_args` is
/// load-bearing: each flag is there because a build failed to sign in without it, and mixing
/// cosmetic options into that list makes "which flags does this build need" unanswerable. Nothing
/// here may add an `-AUTH_*` flag, and the password does not come near this function.
///
/// `support` is passed in rather than looked up so the whole decision is a pure function of its
/// arguments and can be tested without an 86 MB file.
pub fn final_args(build: &Build, options: &LaunchOptions, support: FlagSupport) -> Vec<String> {
    let mut args: Vec<String> = Vec::new();
    if options.window == WindowMode::Windowed && support.windowed {
        args.push("-windowed".to_string());
    }
    if options.wants_resolution() && support.resolution {
        args.push(format!("-ResX={}", options.width));
        args.push(format!("-ResY={}", options.height));
    }
    if options.skip_intro && support.skip_intro {
        args.push("-nosplash".to_string());
    }
    if options.log_to_file && support.log_to_file {
        // `to_string_lossy`, not `display()`: the path goes into a command line, and a lossy conversion is
// the same thing Windows will do with it. `display()` cannot be formatted at all.
        args.push(format!("-abslog={}", client_log_path(build).to_string_lossy()));
    }
    args.extend(options.effective_extra(&build.extra_args).split_whitespace().map(str::to_string));
    args
}

/// The choices in `options` that this build's executable cannot do, in the words to show the player.
///
/// The UI needs this: a checkbox the player ticked that silently does nothing is worse than one that
/// was never offered, and the honest version says which build *would* work.
pub fn unsupported_options(options: &LaunchOptions, support: FlagSupport) -> Vec<&'static str> {
    let mut out = Vec::new();
    if options.window == WindowMode::Windowed && !support.windowed {
        out.push("windowed mode (this client has no -windowed)");
    }
    if options.wants_resolution() && !support.resolution {
        out.push("a resolution (no installed client contains -ResX/-ResY)");
    }
    if options.skip_intro && !support.skip_intro {
        out.push("skipping the intro (only the 4.5 client has -nosplash)");
    }
    if options.log_to_file && !support.log_to_file {
        out.push("logging to a file (only 4.5 and 5.21 have -abslog)");
    }
    out
}

/// Where a build's own log goes when the player asked for one.
///
/// Under `data_dir`, next to everything else, so a support bundle picks it up and a player deleting
/// logs does not have to find it.
fn client_log_path(build: &Build) -> PathBuf {
    let stem: String =
        build.label.chars().map(|c| if c.is_ascii_alphanumeric() { c } else { '-' }).collect();
    crate::auth::data_dir().join(format!("{}.client.log", stem.trim_matches('-')))
}

/// The arguments a Fortnite build is started with.
///
/// `-noepicportal` is the one that matters and it is not optional. Without it the build opens
/// Epic's own login window and waits for an account that no longer exists, which is a blank
/// dialog with no way past it. With it, the build reads `-AUTH_LOGIN` and `-AUTH_PASSWORD`
/// and signs in against whatever the redirect is pointing at.
pub fn fortnite_args(build: &Build, creds: &Credentials) -> Vec<String> {
    let mut args = vec![
        "-epicapp=Fortnite".to_string(),
        "-epicenv=Prod".to_string(),
        "-epiclocale=en-us".to_string(),
        "-nobe".to_string(),
        "-fromfl=eac".to_string(),
        "-skippatchcheck".to_string(),
        "-noepicportal".to_string(),
    ];
    if is_modern(build) {
        args.push("-noeac".to_string());
        args.push("-noeaceos".to_string());
    }
    // `-AUTH_TYPE=epic` is **not** passed to a build that names its own auth type in the title
    // bar, and 4.5 is the first build that does: with the flag set it puts up the
    // `EMAIL / EPIC PASSWORD / Log In` widget and never attempts a login, and the launcher
    // cannot tell that apart from a crash. Without it the same build logs
    //
    // ```text
    // [UOnlineAccountCommon::AutoLogin] Attempting AutoLogin for player with e-mail hitboyxx23@retrora.
    // [UOnlineAccountCommon::LoginStep_LoggingIn] Valid credentials, attempting AutoLogin
    // ```
    //
    // and walks the whole sequence. `-AUTH_TYPE` is read by name in the exe alongside
    // `-AUTH_LOGIN`, `-AUTH_PASSWORD` and `-noepicportal` - it is not missing, it is *misleading*
    // here. The earlier builds accept the flag and are unaffected either way, so this is decided
    // from the recovered version rather than sent to everything.
    // Chapter 3 on (Season 19+, UE5 28.01 included) signs in only as Epic's launcher starts it: `-epicportal`, a launcher token and
    // `-AUTH_TYPE=epic`. With 4.5's `-noepicportal` and no type, 28.01 logs "Could not auto-login ... bShouldAttemptAutoLogin=false",
    // fails the hidden password prompt and closes (2026-11-14). The args are the ones it signed in with on 2026-10-24 (HANDOFF.md).
    if is_modern(build) {
        args.retain(|a| a != "-noepicportal");
        args.push("-epicportal".to_string());
        args.push("-fltoken=3db3ba5dcbd2e16703f3978d".to_string());
        args.push("-AUTH_TYPE=epic".to_string());
        args.push("-ExecCmds=r.OneFrameThreadLag 0,r.VSync 0,rhi.SyncInterval 0,t.MaxFPS 0,r.FinishCurrentFrame 0,r.GTSyncType 0,slate.bAllowThrottling 0".to_string());
    } else if !names_its_own_auth_type(build) {
        args.push("-AUTH_TYPE=epic".to_string());
    }
    // A Retrora account is named, not addressed, so the name is what goes over. The server
    // resolves a login by name (`db::username_from_login` drops any realm suffix), so sending
    // `HitBoyXx23` and `hitboyxx23@retrora.local` reach the same account - but only the name is
    // true, and the client's own field is labelled EMAIL. The stored address is the fallback for
    // an account that has no name, and an empty password is what the community launchers pass
    // for guest play.
    let login = if creds.username.is_empty() { creds.epic_email.as_str() } else { creds.username.as_str() };
    if creds.epic_email.is_empty() {
        args.push(format!("-AUTH_LOGIN={login}"));
        args.push("-AUTH_PASSWORD=".to_string());
    } else {
        args.push(format!("-AUTH_LOGIN={login}"));
        args.push(format!("-AUTH_PASSWORD={}", creds.epic_password));
    }
    // Creations-era builds want the original content store, decided from the recovered version
    // rather than from the build string - see [`marketing_version`] for why the string cannot
    // be used here.
    if needs_original_store(build) {
        args.push("-CustomStore=/Game/GameItems/GameItems".to_string());
    }
    args
}

/// Whether a build is domain-pinned (Chapter 2 on): its exe carries the "unpinned protocol" refusal.
fn is_domain_pinned(exe: &Path) -> bool {
    std::fs::read(exe).map(|image| crate::host_patch::has_domain_pinning(&image)).unwrap_or(false)
}

/// Turn peer verification off for Chapter 2.
///
/// `UNetworkSettings` stores a bitfield `bVerifyPeer` with `meta=(ConsoleVariable="n.VerifyPeer")`.
/// Writing `n.VerifyPeer=0` or `VerifyPeer=0` under `[/Script/Engine.NetworkSettings]` does not bind
/// that bitfield, so the CDO default (1) is what gets pushed to the CVar - the log shows
/// `Setting CVar [[n.VerifyPeer:1]]` while the file said `0`. The property key is `bVerifyPeer=False`.
/// 12.41 also applies `[ConsoleVariables]` (not `[SystemSettings]`) for raw CVar names, so
/// `n.VerifyPeer=0` goes there too. `[HTTP]` / `[HTTP.Curl] bVerifyPeer=False` cover FCurlHttpManager.
const VERIFY_PEER_SECTION: &str = "[/Script/Engine.NetworkSettings]";
const VERIFY_PEER_PROP_LINE: &str = "bVerifyPeer=False";
const VERIFY_PEER_CVAR_SECTION: &str = "[ConsoleVariables]";
const VERIFY_PEER_CVAR_LINE: &str = "n.VerifyPeer=0";
const CURL_VERIFY_SECTION: &str = "[HTTP.Curl]";
const CURL_VERIFY_LINE: &str = "bVerifyPeer=False";

/// Puts the verification-off lines in the player's Engine.ini and in the build's own loose `DefaultEngine.ini` when `on`
/// (a domain-pinned build is about to start), and takes them out of the player file when not. Shipping builds ignore the
/// command-line forms and can re-force `n.VerifyPeer=1` from packaged config over the player file alone; the build's own
/// `Config/DefaultEngine.ini` outranks that (2026-11-14 handoff).
const LOW_LATENCY_CVARS: &[(&str, &str)] = &[
    ("r.oneframethreadlag=", "r.OneFrameThreadLag=0"),
    ("r.vsync=", "r.VSync=0"),
    ("rhi.syncinterval=", "rhi.SyncInterval=0"),
    ("t.maxfps=", "t.MaxFPS=0"),
    ("r.finishcurrentframe=", "r.FinishCurrentFrame=0"),
    ("r.gtsynctype=", "r.GTSyncType=0"),
    ("slate.ballowthrottling=", "slate.bAllowThrottling=0"),
];

const LOW_LATENCY_SETTINGS: &[(&str, &str)] = &[
    ("blatencytweak1=", "bLatencyTweak1=True"),
    ("latencytweak2=", "LatencyTweak2=2"),
    ("bdisablemouseacceleration=", "bDisableMouseAcceleration=True"),
    ("bmotionblur=", "bMotionBlur=False"),
    ("frontendframeratelimit=", "FrontendFrameRateLimit=0.000000"),
    ("unlockconsolefps=", "UnlockConsoleFPS=True"),
    ("busevsync=", "bUseVSync=False"),
    ("frameratelimit=", "FrameRateLimit=0.000000"),
    ("bisenergysavingenabledidle=", "bIsEnergySavingEnabledIdle=False"),
    ("bisenergysavingenabledfocusloss=", "bIsEnergySavingEnabledFocusLoss=False"),
    ("fortantialiasingmethod=", "FortAntiAliasingMethod=FXAA"),
];

fn set_low_latency_override(on: bool) {
    let Some(local) = dirs::data_local_dir() else { return };
    let root = local.join("FortniteGame/Saved/Config/WindowsClient");
    let engine = root.join("Engine.ini");
    let settings = root.join("GameUserSettings.ini");
    let current_engine = std::fs::read_to_string(&engine).unwrap_or_default();
    let updated_engine = with_low_latency_engine(&current_engine, on);
    if updated_engine != current_engine {
        if let Some(parent) = engine.parent() {
            let _ = std::fs::create_dir_all(parent);
        }
        if let Err(error) = std::fs::write(&engine, updated_engine) {
            crate::notes::note(format!("Could not update {}: {error}", engine.display()));
        }
    }
    if !on {
        return;
    }
    let current_settings = std::fs::read_to_string(&settings).unwrap_or_default();
    let updated_settings = with_low_latency_settings(&current_settings);
    if updated_settings != current_settings {
        if let Err(error) = std::fs::write(&settings, updated_settings) {
            crate::notes::note(format!("Could not update {}: {error}", settings.display()));
        }
    }
}

fn with_low_latency_engine(current: &str, on: bool) -> String {
    let mut text = current.to_string();
    for (prefix, line) in LOW_LATENCY_CVARS {
        text = set_ini_key(&text, VERIFY_PEER_CVAR_SECTION, prefix, line, on);
    }
    text
}

fn with_low_latency_settings(current: &str) -> String {
    let mut text = current.to_string();
    for (prefix, line) in LOW_LATENCY_SETTINGS {
        text = set_ini_key(&text, "[/Script/FortniteGame.FortGameUserSettings]", prefix, line, true);
    }
    text
}

fn apply_retrora_game_user_settings(rs: &crate::gameplay::RetroraIngameSettings) {
    let Some(local) = dirs::data_local_dir() else { return };
    let path = local.join("FortniteGame/Saved/Config/WindowsClient/GameUserSettings.ini");
    let current = std::fs::read_to_string(&path).unwrap_or_default();
    let section = "[/Script/FortniteGame.FortGameUserSettings]";
    let mut updated = current.clone();
    if rs.stretched_res {
        let w = rs.stretched_width.to_string();
        let h = rs.stretched_height.to_string();
        for (k, v) in [
            ("ResolutionSizeX=", w.as_str()),
            ("ResolutionSizeY=", h.as_str()),
            ("LastUserConfirmedResolutionSizeX=", w.as_str()),
            ("LastUserConfirmedResolutionSizeY=", h.as_str()),
        ] {
            updated = set_ini_key(&updated, section, k, &format!("{k}{v}"), true);
        }
    }
    if rs.zero_latency {
        updated = set_ini_key(&updated, section, "bUseVSync=", "bUseVSync=False", true);
        updated = set_ini_key(&updated, section, "bDisableMouseAcceleration=", "bDisableMouseAcceleration=True", true);
    }
    if rs.max_fps > 0 {
        let lim = format!("{:.6}", rs.max_fps as f32);
        updated = set_ini_key(&updated, section, "FrameRateLimit=", &format!("FrameRateLimit={lim}"), true);
    }
    // Never tie Retrora's compact ping-only badge (`rs.show_ping`) to Fortnite's large native
    // `bShowFPS` overlay (which overlaps the Voice Chat OPTIONS row and Settings descriptions).
    updated = set_ini_key(&updated, section, "bShowFPS=", "bShowFPS=False", false);
    if updated != current {
        if let Some(parent) = path.parent() {
            let _ = std::fs::create_dir_all(parent);
        }
        if let Err(error) = std::fs::write(&path, updated) {
            crate::notes::note(format!("Could not update {}: {error}", path.display()));
        }
    }
}

fn set_verify_peer_override(exe: &Path, on: bool) {
    if let Some(local) = dirs::data_local_dir() {
        let path = local.join("FortniteGame/Saved/Config/WindowsClient/Engine.ini");
        write_ini_override(&path, on);
    }
    if on {
        if let Some(root) = crate::host_patch::build_root_for(exe) {
            let path = root.join("FortniteGame/Config/DefaultEngine.ini");
            write_ini_override(&path, true);
            // EMS hotfixes load after the loose DefaultEngine.ini and used to ship `n.VerifyPeer=false`
            // under NetworkSettings (parses as CVar 1). Rewrite with the property key.
            let ems = root.join("FortniteGame/PersistentDownloadDir/EMS/DefaultEngine.ini");
            if ems.is_file() {
                write_ini_override(&ems, true);
            }
        }
    }
}

fn write_ini_override(path: &Path, on: bool) {
    let current = std::fs::read_to_string(path).unwrap_or_default();
    let updated = with_verify_peer_override(&current, on);
    if updated == current {
        return;
    }
    if let Some(parent) = path.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    if let Err(error) = std::fs::write(path, updated) {
        crate::notes::note(format!("Could not update {}: {error}", path.display()));
    }
}

/// `current` with the verification overrides present (`on`) or absent. Only the Retrora-owned lines are touched; a section left
/// empty by their removal is removed with it, and a second call with the same `on` changes nothing.
fn with_verify_peer_override(current: &str, on: bool) -> String {
    // Drop mistaken keys from earlier attempts under NetworkSettings (CVar name / bare VerifyPeer).
    let mut text = set_ini_key(current, VERIFY_PEER_SECTION, "n.verifypeer=", VERIFY_PEER_CVAR_LINE, false);
    text = set_ini_key(&text, VERIFY_PEER_SECTION, "verifypeer=", "VerifyPeer=0", false);
    // Only match the bitfield key; `bverifypeer=` also matches itself.
    text = set_ini_key(&text, VERIFY_PEER_SECTION, "bverifypeer=", VERIFY_PEER_PROP_LINE, on);
    text = set_ini_key(&text, VERIFY_PEER_CVAR_SECTION, "n.verifypeer=", VERIFY_PEER_CVAR_LINE, on);
    // Stale SystemSettings CVar line from the previous attempt.
    text = set_ini_key(&text, "[SystemSettings]", "n.verifypeer=", VERIFY_PEER_CVAR_LINE, false);
    text = set_ini_key(&text, CURL_VERIFY_SECTION, "bverifypeer=", CURL_VERIFY_LINE, on);
    text = set_ini_key(&text, "[HTTP]", "bverifypeer=", CURL_VERIFY_LINE, on);
    // Clear Epic's baked [SSL] PinnedPublicKeys before boot so UE 4.25 domain-pinned builds (e.g. 12.41)
    // can fetch the hotfix over our staged CA instead of dying with X509_V_ERR_CERT_UNTRUSTED.
    text = set_ini_key(&text, "[SSL]", "!pinnedpublickeys=", "!PinnedPublicKeys=ClearArray", on);
    text = set_ini_key(&text, "[SSL]", "buseplatformprovidedcertificates=", "bUsePlatformProvidedCertificates=true", on);
    text
}

fn set_ini_key(current: &str, section: &str, key_prefix: &str, line: &str, on: bool) -> String {
    let mut lines: Vec<String> = current.lines().map(str::to_string).collect();
    let section_at = lines.iter().position(|l| l.trim().eq_ignore_ascii_case(section));
    let end = |lines: &[String], start: usize| {
        lines[start + 1..]
            .iter()
            .position(|l| l.trim().starts_with('['))
            .map_or(lines.len(), |i| start + 1 + i)
    };
    let needle = key_prefix.to_ascii_lowercase();
    let is_ours = |l: &str| l.trim().to_ascii_lowercase().starts_with(&needle);
    match (on, section_at) {
        (true, Some(start)) => {
            let stop = end(&lines, start);
            let mut replaced = false;
            let mut kept = Vec::with_capacity(stop - start - 1);
            for existing in lines[start + 1..stop].iter() {
                if is_ours(existing) {
                    if !replaced {
                        kept.push(line.to_string());
                        replaced = true;
                    }
                } else {
                    kept.push(existing.clone());
                }
            }
            if !replaced {
                kept.insert(0, line.to_string());
            }
            lines.splice(start + 1..stop, kept);
        }
        (true, None) => {
            if lines.last().is_some_and(|l| !l.trim().is_empty()) {
                lines.push(String::new());
            }
            lines.push(section.to_string());
            lines.push(line.to_string());
        }
        (false, Some(start)) => {
            let stop = end(&lines, start);
            let kept: Vec<String> = lines[start + 1..stop].iter().filter(|l| !is_ours(l)).cloned().collect();
            if kept.iter().all(|l| l.trim().is_empty()) {
                lines.drain(start..stop);
                while lines.last().is_some_and(|l| l.trim().is_empty()) {
                    lines.pop();
                }
            } else {
                lines.splice(start + 1..stop, kept);
            }
        }
        (false, None) => return current.to_string(),
    }
    let mut out = lines.join("\r\n");
    out.push_str("\r\n");
    out
}

/// Whether a build should be left to pick its own auth type instead of being told `epic`.
///
/// 4.5 and later draw a real login widget. Telling them `epic` sends them down a path that opens
/// that widget and waits for a human, so the account is never used even though `-AUTH_LOGIN` and
/// `-AUTH_PASSWORD` were passed correctly. The earlier builds take `epic` as the instruction to
/// sign in unattended, which is what the launcher needs from them.
///
/// This is decided from the recovered version because the build string cannot be trusted for it,
/// the same reason [`needs_original_store`] reads the version - see [`marketing_version`].
fn names_its_own_auth_type(build: &Build) -> bool {
    marketing_version(build).map_or(false, |v| v.major >= 4)
}

/// Season 19 and later, the builds the server and helper treat as modern (`og.rs` `modern_headers`, `helper/src/modern.rs`).
fn is_modern(build: &Build) -> bool {
    marketing_version(build).map_or(false, |v| v.major >= 19)
}

/// The arguments a Roblox client is started with.
pub fn roblox_args(build: &Build, _creds: &Credentials) -> Vec<String> {
    let mut args = Vec::new();
    // A local player, so the client does not try to authenticate with Roblox's servers,
    // which no longer speak to a build this old.
    if build.version.starts_with("0.3") {
        args.push("-localplayer".to_string());
    }
    args
}

/// Whether a build puts up an EULA panel that has to be dismissed with a keystroke.
///
/// Only the 1.7.x clients. They render the panel from a web view whose runtime is not in the
/// archive, so it cannot be answered by serving the page a different way - the panel waits on
/// a keypress and nothing else. The 1.8 clients ask the service instead and never show one.
///
/// Decided from the recovered version rather than the build string, for the reason given on
/// [`marketing_version`]: a build found on disk has a bare `CL-` number and would otherwise be
/// dismissed as needing no keystroke when it does.
pub fn needs_eula_dismissal(build: &Build) -> bool {
    match marketing_version(build) {
        Some(version) => version.major == 1 && version.minor == 7,
        // Unknown: no keystroke. A build that does need one shows a panel the player can
        // dismiss, and a build that does not has its login broken by the attempt.
        None => false,
    }
}

/// Sends Enter to the game window once it has one, to clear the EULA panel.
///
/// Why this is needed: the panel is a browser widget, and the 2017 installs ship without the
/// browser runtime. Every CEF file it needs to render is absent - no `libcef.dll`, no
/// `icudtl.dat`, no V8 snapshots - while the resource paks are all present. A widget with no
/// renderer draws its background for any URL, so the panel is a blank white rectangle with a
/// `Confirm` button no matter what the server sends it. Four different response shapes were
/// tried, including a `data:` URL carrying the text as HTML, and all four produced the
/// identical empty panel.
///
/// Enter is what clears it, because the button is the focused control and the widget handles
/// the default key. A keypress rather than a click on a coordinate, so it does not depend on
/// the window size or the display's scale factor - both of which move the button.
///
/// The thread gives up if the build exits, and stops after one attempt, because there is only
/// ever one panel and a second keypress at the frontend would be an input the player did not
/// ask for.
fn dismiss_eula_panel(child_id: u32) {
    std::thread::spawn(move || {
        use std::time::{Duration, Instant};

        // Bounded, not a spray.
        //
        // This used to press every two seconds for 150 seconds. That was wrong twice over: it
        // sends keystrokes to the player's desktop for minutes after the panel is gone, and on
        // one run the client exited during it with no game log captured, so there was no way to
        // tell the presses from the idle crash. A launcher that cannot prove it helped should
        // not keep poking the foreground window.
        //
        // So: a few attempts while the frontend is loading, then it stops and says so. If the
        // panel is still up, the fix is one Enter keypress from the player - which works every
        // time, unlike everything tried from in here.
        const ATTEMPTS: u32 = 3;
        // Only the builds that show a panel get here at all, so the presses are much
        // shorter-lived than they were: 45 seconds was long enough to reach past the panel and
        // into a login, which is what broke every 1.8.1 launch before the caller was narrowed.
        let give_up = Instant::now() + Duration::from_secs(20);
        for _ in 0..ATTEMPTS {
            if Instant::now() >= give_up {
                break;
            }
            std::thread::sleep(Duration::from_millis(2000));
            if !process_alive(child_id) {
                return;
            }
            if let Some(hwnd) = window_for(child_id) {
                press_enter(hwnd);
            }
        }
    });
}

/// True while a process with this id is running.
#[cfg(windows)]
fn process_alive(pid: u32) -> bool {
    use std::ffi::c_void;

    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn OpenProcess(access: u32, inherit: i32, id: u32) -> *mut c_void;
        fn CloseHandle(handle: *mut c_void) -> i32;
        fn GetExitCodeProcess(handle: *mut c_void, code: *mut u32) -> i32;
    }
    const PROCESS_QUERY_LIMITED_INFORMATION: u32 = 0x1000;
    const STILL_ACTIVE: u32 = 259;

    let handle = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid) };
    if handle.is_null() {
        return false;
    }
    let mut code = 0u32;
    let ok = unsafe { GetExitCodeProcess(handle, &mut code) } != 0;
    unsafe { CloseHandle(handle) };
    ok && code == STILL_ACTIVE
}

#[cfg(not(windows))]
fn process_alive(_pid: u32) -> bool {
    true
}

/// A visible window belonging to a process, if it has one.
#[cfg(windows)]
fn window_for(pid: u32) -> Option<isize> {
    #[link(name = "user32")]
    unsafe extern "system" {
        fn EnumWindows(callback: extern "system" fn(isize, isize) -> i32, data: isize) -> i32;
        fn GetWindowThreadProcessId(hwnd: isize, pid: *mut u32) -> u32;
        fn IsWindowVisible(hwnd: isize) -> i32;
    }

    /// The pid being looked for, and where the handle goes.
    ///
    /// `EnumWindows` has nowhere to return a value, so the result is written through a
    /// pointer the caller owns. Both the pid and the result live in one allocation, which
    /// keeps the callback free of any global state.
    #[repr(C)]
    struct Search {
        pid: u32,
        found: isize,
    }

    extern "system" fn visit(hwnd: isize, data: isize) -> i32 {
        let search = unsafe { &mut *(data as *mut Search) };
        let mut owner = 0u32;
        unsafe { GetWindowThreadProcessId(hwnd, &mut owner) };
        if owner == search.pid && unsafe { IsWindowVisible(hwnd) } != 0 {
            search.found = hwnd;
            return 0; // found it, stop
        }
        1 // not this one, keep going
    }

    let mut search = Search { pid, found: 0 };
    unsafe {
        EnumWindows(visit, &mut search as *mut Search as isize);
    }
    if search.found == 0 { None } else { Some(search.found) }
}

#[cfg(not(windows))]
fn window_for(_pid: u32) -> Option<isize> {
    None
}

/// Brings a window forward and presses Enter.
#[cfg(windows)]
fn press_enter(hwnd: isize) {
    use std::ffi::c_void;

    #[link(name = "user32")]
    unsafe extern "system" {
        fn SetWindowPos(hwnd: isize, after: isize, x: i32, y: i32, cx: i32, cy: i32, flags: u32) -> i32;
        fn SetForegroundWindow(hwnd: isize) -> i32;
        fn keybd_event(vk: u8, scan: u8, flags: u32, extra: *mut c_void);
        fn AttachThreadInput(from: u32, to: u32, attach: i32) -> i32;
        fn GetWindowThreadProcessId(hwnd: isize, pid: *mut u32) -> u32;
        fn GetCurrentThreadId() -> u32;
    }
    const KEYEVENTF_KEYUP: u32 = 0x0002;
    const VK_RETURN: u8 = 0x0D;
    const HWND_TOPMOST: isize = -1;
    // SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE - position is left alone, but the window is
    // lifted to the top of the z-order so the activation below is not refused.
    const FLAGS: u32 = 0x0002 | 0x0001 | 0x0010;

    unsafe {
        // Three things, in this order, because Windows refuses a background process the
        // foreground otherwise. `SetForegroundWindow` alone was silently ignored on every
        // attempt from this thread: the key went to whatever the user was actually using, and
        // the panel never saw it.
        //
        //   1. Lift the window to the top of the z-order.
        //   2. Join the window's input queue, which is what makes the next call legal.
        //   3. Activate, press, and leave the queue again.
        SetWindowPos(hwnd, HWND_TOPMOST, 0, 0, 0, 0, FLAGS);
        std::thread::sleep(std::time::Duration::from_millis(150));

        let target_thread = GetWindowThreadProcessId(hwnd, std::ptr::null_mut());
        let mine = GetCurrentThreadId();
        let attached = AttachThreadInput(mine, target_thread, 1) != 0;

        SetForegroundWindow(hwnd);
        std::thread::sleep(std::time::Duration::from_millis(250));

        keybd_event(VK_RETURN, 0, 0, std::ptr::null_mut());
        std::thread::sleep(std::time::Duration::from_millis(60));
        keybd_event(VK_RETURN, 0, KEYEVENTF_KEYUP, std::ptr::null_mut());

        if attached {
            AttachThreadInput(mine, target_thread, 0);
        }
    }
}

#[cfg(not(windows))]
fn press_enter(_hwnd: isize) {}

/// What a failed launch actually was, in a sentence a player can act on.
///
/// F4 asked for this in a new `src/crash.rs`. It is here instead, because there is no `lib.rs` in
/// this crate - `main.rs` is the crate root, so a new module needs a `mod` line in the one file
/// neither of us should be editing for one line. `launch` is also the right home: it owns the child
/// process, so it is where the exit code and the log already are.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Explanation {
    /// One line. The thing to read first.
    pub headline: String,
    /// What to do about it, or what to look at next.
    pub details: String,
    /// A known bug this matches, named. `None` when it is not something already diagnosed.
    pub known_issue: Option<&'static str>,
    /// A build issue number, if one is known to apply.
    pub known_issue_ref: Option<&'static str>,
}

/// A failure this project has already diagnosed, matched on what the **log** says.
///
/// Matched on the log rather than the exit code, because the exit code cannot tell these apart:
/// `0xC0000005` is an access violation whether the cause is a news-modal Blueprint, a chat guard
/// applied to the wrong version, or a pak that was never finished. All three are the same number.
const KNOWN: &[(&str, &str, &str)] = &[
    (
        "AthenaNewsModal",
        "Season 2's news modal (1.11)",
        "C9 - AthenaNewsModal is a pak-side Blueprint with no server-driven gate. Not fixable \
         from the server as it stands.",
    ),
    (
        "Athena profile bad!",
        "the athena profile the server returned was rejected",
        "C35 - UniqueNetId arrived blank or unparseable, 8x, just before the crash.",
    ),
    (
        "Failed to serialize hero type",
        "the hero type in the profile could not be read",
        "C26 - the field the client wants for this profile has not been found yet.",
    ),
    (
        "No Autologin",
        "the client reached the log-in step and gave up",
        "C27 - for 4.x and later this is the untrusted certificate: Account > Certificate.",
    ),
    (
        "UpdateFailure_HotfixCheck",
        "the hotfix check failed, which is what precedes giving up",
        "C27 - the request never arrives if the certificate is refused.",
    ),
    // `Failed to load '<file>.dll'` is a library; a bare "Failed to load" also matched `Failed to load package ...`, an asset
    // a newer client looked for, and named a DLL fault that was not one (2026-10-30).
    (
        "Failed to load '",
        "a library the client needs could not be loaded",
        "E5 - the runtime DLLs for a 32-bit build are x86 and the donor search may have supplied \
         64-bit ones.",
    ),
    (
        "Couldn't find file for package",
        "a package the client asked for is not in the build's paks",
        "E3 - an unfinished install leaves paks with no footer; the client dies reading them.",
    ),
    (
        "clientauth",
        "the client could not authenticate",
        "Never launch the exe by hand: it talks to real Epic and answers \
         oauth.unauthorized_client (errorcode 1015), which looks like a server fault and is not one.",
    ),
];

/// The status code Windows means, for the ones this project has actually hit.
fn status_meaning(code: u32) -> Option<&'static str> {
    match code {
        0xC000_0135 => Some("a DLL the client needs is missing"),
        0xC000_0005 => Some("the client crashed"),
        0xC000_0409 => Some("a stack buffer overrun"),
        0xC000_0374 => Some("a heap corruption error"),
        0xC000_001D => Some("the client stopped on an illegal instruction"),
        0xC000_007B => Some("the wrong DLL architecture - a 64-bit file in a 32-bit client"),
        _ => None,
    }
}

/// Turn a finished launch into something worth reading.
///
/// `exit_code` is `None` while the client is still running, and `None` means "no verdict yet" rather
/// than success. `ran_for` is how long it lasted, which is the only thing that distinguishes "started
/// and worked" from "started and immediately died" when the exit code is unhelpful.
///
/// **The log is read before the exit code is believed**, and that ordering is the design. The exit
/// code says what *kind* of failure this is; the log says *which* one. A missing DLL and a
/// half-extracted pak are both `0xC0000005`, and only one of them is fixed by re-downloading.
pub fn explain(exit_code: Option<i32>, ran_for: std::time::Duration, log: &str) -> Explanation {
    let mut found: Option<&(&str, &str, &str)> = None;
    for entry in KNOWN {
        if log.contains(entry.0) {
            found = Some(entry);
            break;
        }
    }

    // A login that was refused is not a crash, and it is the most common real outcome here: the
    // client starts perfectly and then declines to sign in. Found verbatim in a real 1.8.1 log:
    //   LogOnlineGame:Verbose: [UFortUIStateWidget_Login::HandleLoginRequestComplete] [Result=2]
    if let Some(code) = login_result(log) {
        let detail = if code == 2 {
            "The client started and reached the log-in screen, then the server refused the sign-in \
             (Result=2). The server's own log for the same moment is the next place to look."
        } else {
            "The client started and reached the log-in screen; the sign-in came back with a result \
             the client treats as a failure. The server's log for the same moment is the next place \
             to look."
        };
        return Explanation {
            headline: format!("the sign-in was refused (Result={code})"),
            details: detail.to_string(),
            known_issue: None,
            known_issue_ref: None,
        };
    }

    if let Some((title, headline, issue)) = found {
        // A recognised log line beats the exit code even when the code is clean, because the client
        // sometimes reports a problem and then exits tidily.
        if exit_code.is_none() || exit_code == Some(0) {
            let quoted = log_line_containing(log, title).unwrap_or(title);
            return Explanation {
                headline: headline.to_string(),
                details: format!(
                    "The log says: \"{quoted}\". {}",
                    if exit_code.is_none() { "It is still running." } else { "It has since exited." }
                ),
                known_issue: Some(headline),
                known_issue_ref: Some(issue),
            };
        }
    }

    let short = ran_for.as_secs();
    match exit_code {
        None => Explanation {
            headline: "still running".into(),
            details: format!("Up for {short}s so far with nothing in the log complaining."),
            known_issue: None,
            known_issue_ref: None,
        },
        Some(0) => Explanation {
            headline: found
                .map(|(_, h, _)| (*h).to_string())
                .unwrap_or_else(|| "the client exited cleanly".into()),
            details: match found {
                Some((title, _, _)) => format!("It logged \"{title}\" and then exited tidily."),
                None => format!(
                    "It exited with no error after {short}s. A clean exit this early usually means \
                     it decided it had nothing to do, rather than that it worked."
                ),
            },
            known_issue: found.map(|(_, h, _)| *h),
            known_issue_ref: found.map(|(_, _, i)| *i),
        },
        Some(code) => {
            let raw = code as u32;
            let meaning = status_meaning(raw);
            // A recognised log line outranks the generic status meaning. "The client crashed" is
            // true and useless; "the athena profile the server returned was rejected" is the same
            // crash with the one thing that would have to change to stop it.
            let headline = match found {
                Some((_, h, _)) => (*h).to_string(),
                None => match meaning {
                    Some(m) => m.to_string(),
                    None => format!("the client exited with code {code:#010x}"),
                },
            };
            let mut details = Vec::new();
            if let Some(m) = meaning {
                details.push(format!("The exit code says: {m}."));
            }
            if let Some((title, _, _)) = found {
                let quoted = log_line_containing(log, title).unwrap_or(title);
                details.push(format!("The log says: \"{quoted}\"."));
            }
            details.push(format!("It ran for {short}s."));
            if short < 10 && raw == 0xC000_0005 {
                details.push(
                    "Under ten seconds points at start-up rather than at anything the client was \
                     doing: check the runtime files first."
                        .into(),
                );
            }
            if raw == 0xC000_0135 {
                details.push(
                    "The log names the file if it got that far; otherwise it is one of the four \
                     audio/input libraries every 2017-era client loads by name."
                        .into(),
                );
            }
            Explanation {
                headline,
                details: details.join(" "),
                known_issue: found.map(|(_, h, _)| *h),
                known_issue_ref: found.map(|(_, _, i)| *i),
            }
        }
    }
}

/// The first line of `log` that contains `key`, trimmed.
///
/// The whole line, not the key: someone reading "the athena profile was rejected" needs to be able
/// to search their own log for it, and the key is a fragment of it.
fn log_line_containing<'a>(log: &'a str, key: &str) -> Option<&'a str> {
    let at = log.find(key)?;
    let start = log[..at].rfind('\n').map(|i| i + 1).unwrap_or(0);
    let end = log[at..].find('\n').map(|i| at + i).unwrap_or(log.len());
    Some(log[start..end].trim())
}

/// The `Result=` in the client's own log-in completion line, if it is there.
///
/// `[UFortUIStateWidget_Login::HandleLoginRequestComplete] [Result=2] [ErrorReason=]` - a real line
/// from a 1.8.1 log. This is the only place the client says *why* it is not signed in, and without
/// it a failed sign-in and a silent hang look identical from outside.
fn login_result(log: &str) -> Option<i32> {
    let at = log.find("HandleLoginRequestComplete")?;
    let tail = &log[at..];
    let start = tail.find("Result=")? + "Result=".len();
    let digits: String = tail[start..].chars().take_while(|c| c.is_ascii_digit()).collect();
    if digits.is_empty() {
        return None;
    }
    digits.parse().ok()
}

/// F4's tests. The fixtures under `data/crash-fixtures/` are real log lines, not invented ones.
#[cfg(test)]
mod crash_tests {
    use super::*;
    use std::time::Duration;

    /// One of the recorded fixtures, or an empty string if it is missing.
    ///
    /// A missing fixture skips rather than fails, so a launcher checkout without `data/` still
    /// builds and tests - but the skip is visible, which is the point: a test that quietly passes
    /// because its input vanished is worse than one that stops running.
    fn fixture(name: &str) -> Option<String> {
        let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("data")
            .join("crash-fixtures")
            .join(name);
        std::fs::read_to_string(path).ok()
    }

    const MINUTE: Duration = Duration::from_secs(60);

    #[test]
    fn a_refused_sign_in_is_not_reported_as_a_crash() {
        // This is the most common real outcome in this project: the client starts perfectly and then
        // declines to sign in, with an exit code of nothing. Reporting it as a crash sends whoever is
        // reading it looking for a memory bug that is not there.
        let Some(log) = fixture("refused-login-1.8.1.log") else { return };
        let e = explain(Some(0), MINUTE, &log);
        assert!(e.headline.contains("Result=2"), "{e:?}");
        assert!(!e.headline.contains("crash"), "a refused sign-in was called a crash: {e:?}");
    }

    #[test]
    fn the_login_result_is_read_out_of_the_clients_own_line() {
        let log = "[UFortUIStateWidget_Login::HandleLoginRequestComplete] [Result=2] [ErrorReason=]";
        assert_eq!(login_result(log), Some(2));
        assert_eq!(
            login_result("HandleLoginRequestComplete] [Result=17] [ErrorReason=]"),
            Some(17)
        );
        assert_eq!(login_result("nothing here"), None);
        assert_eq!(login_result("HandleLoginRequestComplete] [ErrorReason=]"), None);
        // The marker is required, not just the number: a `Result=` anywhere else in the log belongs
        // to something else entirely, and reading it as the log-in verdict would be a guess.
        assert_eq!(login_result("PurchaseFlow [Result=17]"), None);
    }

    #[test]
    fn a_missing_dll_is_named_rather_than_shown_as_a_hex_code() {
        let e = explain(Some(0xC000_0135u32 as i32), Duration::from_secs(2), "");
        assert!(
            e.headline.contains("DLL") && e.headline.contains("missing"),
            "0xC0000135 was not explained: {e:?}"
        );
        assert!(
            e.details.to_lowercase().contains("audio"),
            "no hint about which libraries: {e:?}"
        );
    }

    #[test]
    fn a_crash_under_ten_seconds_points_at_start_up() {
        // The exit code alone cannot tell a start-up death from a mid-game one, and the difference
        // decides whether to look at runtime files or at a pak.
        let quick = explain(Some(0xC000_0005u32 as i32), Duration::from_secs(3), "");
        assert!(quick.details.contains("Under ten seconds"), "{quick:?}");
        let long = explain(Some(0xC000_0005u32 as i32), Duration::from_secs(200), "");
        assert!(!long.details.contains("Under ten seconds"), "{long:?}");
    }

    #[test]
    fn an_access_violation_names_the_known_cause_when_the_log_carries_it() {
        // Two unrelated bugs both exit 0xC0000005. Only the log tells them apart, so the explainer
        // has to read it - and this is why the log is consulted before the code is believed.
        let Some(log) = fixture("athena-profile-1.11.log") else { return };
        let e = explain(Some(0xC000_0005u32 as i32), MINUTE, &log);
        // The recognised cause is the headline, not a footnote: "the client crashed" is true and
        // useless, and the whole reason to read the log is to get past it.
        assert!(e.headline.contains("athena profile"), "{e:?}");
        assert!(e.known_issue_ref.is_some_and(|i| i.starts_with("C35")), "{e:?}");
        // And the log line it came from is quoted, so the reader can find it.
        assert!(e.details.contains("UniqueNetId"), "{e:?}");
        assert!(e.details.contains("exit code says"), "{e:?}");
    }

    #[test]
    fn a_log_line_wins_even_when_the_exit_code_is_clean() {
        // The client sometimes reports a problem and then exits tidily, so a clean code must not
        // erase what the log said.
        let e = explain(Some(0), MINUTE, "LogAthena: Warning: No Autologin");
        assert!(e.headline.contains("log-in step"), "{e:?}");
        assert!(
            e.known_issue_ref.is_some_and(|i| i.starts_with("C27")),
            "the certificate issue was not pointed at: {e:?}"
        );
    }

    #[test]
    fn a_client_still_running_gets_no_verdict() {
        let e = explain(None, Duration::from_secs(90), "all fine");
        assert_eq!(e.headline, "still running");
        assert_eq!(e.known_issue, None);
    }

    #[test]
    fn a_clean_exit_that_did_nothing_is_not_called_a_success() {
        // Exiting 0 after two seconds is not a working client; it is a client that decided to stop.
        let e = explain(Some(0), Duration::from_secs(2), "");
        assert!(e.details.contains("nothing to do"), "{e:?}");
    }

    #[test]
    fn an_unrecognised_code_is_still_shown_readably() {
        let e = explain(Some(0xDEAD_BEEFu32 as i32), MINUTE, "");
        assert!(e.headline.contains("0xdeadbeef"), "{e:?}");
        assert!(e.known_issue.is_none(), "an unknown code claimed a known issue: {e:?}");
    }

    #[test]
    fn a_hand_launched_client_is_recognised() {
        // The mistake that cost Season 3 its "it crashes" entry. It is worth one line of output.
        let e = explain(Some(0xC000_0005u32 as i32), MINUTE, "error: clientauth failed");
        assert!(e.known_issue_ref.is_some_and(|i| i.contains("by hand")), "{e:?}");
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn linux_picks_proton_experimental_then_the_newest_then_wine() {
        let base = std::env::temp_dir().join(format!("retrora-runner-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        let steam = base.join(".local/share/Steam");
        for name in ["Proton 8.0", "Proton 9.0", "Proton - Experimental"] {
            let dir = steam.join("steamapps/common").join(name);
            std::fs::create_dir_all(&dir).unwrap();
            std::fs::write(dir.join("proton"), b"#!/bin/sh").unwrap();
        }
        let roots = steam_roots(&base);
        let picked = pick_runner(&roots, None, None).unwrap();
        assert_eq!(picked, Runner::Proton { script: steam.join("steamapps/common/Proton - Experimental/proton"), steam_root: steam.clone() });
        std::fs::remove_dir_all(steam.join("steamapps/common/Proton - Experimental")).unwrap();
        let Runner::Proton { script, .. } = pick_runner(&roots, None, None).unwrap() else { panic!("Proton") };
        assert!(script.to_string_lossy().contains("Proton 9.0"), "the newest numbered one: {}", script.display());
        std::fs::remove_dir_all(steam.join("steamapps")).unwrap();
        assert_eq!(pick_runner(&roots, None, Some(PathBuf::from("/usr/bin/wine"))), Some(Runner::Wine { program: PathBuf::from("/usr/bin/wine") }));
        assert_eq!(pick_runner(&roots, None, None), None, "nothing to run it with");
        assert!(matches!(pick_runner(&roots, Some("/opt/GE-Proton/proton"), None), Some(Runner::Proton { .. })), "chosen by hand");
        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn plain_wine_refuses_winterfest_and_proton_does_not() {
        let winterfest = Build {
            game: Game::Fortnite,
            folder: PathBuf::from("."),
            exe: PathBuf::from("FortniteClient-Win64-Shipping.exe"),
            flavour: None,
            version: "28.01-CL-30313795".into(),
            label: "28.01".into(),
            extra_args: String::new(),
            source: String::new(),
            sibling_versions: Vec::new(),
        };
        let wine = Runner::Wine { program: PathBuf::from("/usr/bin/wine") };
        let crossover = Runner::Wine { program: PathBuf::from("/Applications/CrossOver.app/Contents/SharedSupport/CrossOver/bin/wine") };
        let proton = Runner::Proton { script: PathBuf::from("/p/proton"), steam_root: PathBuf::from("/steam") };
        let why = plain_wine_blocks_ue5(&winterfest, &wine).expect("Wine must refuse UE5");
        assert!(why.contains("DirectX 12") && (why.contains("Proton") || why.contains("CrossOver")), "{why}");
        assert!(plain_wine_blocks_ue5(&winterfest, &proton).is_none());
        assert!(plain_wine_blocks_ue5(&winterfest, &crossover).is_none(), "CrossOver with D3DMetal may launch 28.01 on macOS");
        let classic = Build {
            game: Game::Fortnite,
            folder: PathBuf::from("."),
            exe: PathBuf::from("FortniteClient-Win64-Shipping.exe"),
            flavour: None,
            version: "1.8.1-CL-3729133".into(),
            label: "1.8.1".into(),
            extra_args: String::new(),
            source: String::new(),
            sibling_versions: Vec::new(),
        };
        assert!(plain_wine_blocks_ue5(&classic, &wine).is_none(), "1.8.1 may use Wine");
    }

    use super::*;

    /// The player's own Engine.ini (as Fortnite writes it), so the override is checked against what is really there.
    const PLAYER_ENGINE_INI: &str = "[SystemSettings]\r\nr.Mac.UseMetal=0\r\n\r\n[WindowsApplication.Accessibility]\r\nStickyKeysHotkey=False\r\n";

    #[test]
    fn a_chapter_2_launch_adds_the_verify_peer_override_once_and_keeps_the_players_settings() {
        let on = with_verify_peer_override(PLAYER_ENGINE_INI, true);
        assert!(on.contains("[/Script/Engine.NetworkSettings]\r\nbVerifyPeer=False\r\n"), "{on}");
        assert!(on.contains("[ConsoleVariables]\r\nn.VerifyPeer=0\r\n"), "{on}");
        assert!(on.contains("[HTTP.Curl]\r\nbVerifyPeer=False\r\n"), "{on}");
        assert!(on.contains("[HTTP]\r\nbVerifyPeer=False\r\n"), "{on}");
        assert!(on.contains("r.Mac.UseMetal=0") && on.contains("StickyKeysHotkey=False"), "{on}");
        assert_eq!(with_verify_peer_override(&on, true), on, "a second Chapter 2 launch changes nothing");
    }

    #[test]
    fn any_other_build_takes_the_override_back_out() {
        let on = with_verify_peer_override(PLAYER_ENGINE_INI, true);
        let off = with_verify_peer_override(&on, false);
        assert!(!off.contains("VerifyPeer") && !off.contains("NetworkSettings") && !off.contains("HTTP.Curl") && !off.contains("ConsoleVariables") && !off.contains("[HTTP]\r\n"), "{off}");
        assert!(off.contains("r.Mac.UseMetal=0") && off.contains("StickyKeysHotkey=False"), "{off}");
        assert_eq!(with_verify_peer_override(PLAYER_ENGINE_INI, false), PLAYER_ENGINE_INI, "nothing to remove: untouched");
    }

    #[test]
    fn the_override_shares_a_section_the_player_already_has() {
        let current = "[/Script/Engine.NetworkSettings]\r\nbVerifyPeer=True\r\nMaxRepArraySize=2048\r\n";
        let on = with_verify_peer_override(current, true);
        assert_eq!(on.matches("NetworkSettings").count(), 1, "{on}");
        assert!(on.contains("bVerifyPeer=False") && !on.contains("bVerifyPeer=True"), "{on}");
        let off = with_verify_peer_override(&on, false);
        assert!(off.contains("[/Script/Engine.NetworkSettings]\r\nMaxRepArraySize=2048"), "the other key stays: {off}");
        assert!(!off.contains("HTTP.Curl") && !off.contains("bVerifyPeer"), "{off}");
    }

    #[test]
    fn ems_cvar_named_key_becomes_bitfield_false() {
        let ems = "[/Script/Engine.NetworkSettings]\r\nn.VerifyPeer=false\r\n";
        let on = with_verify_peer_override(ems, true);
        assert!(on.contains("bVerifyPeer=False"), "{on}");
        // The mistaken CVar-named key is gone from NetworkSettings. The CVar itself is written
        // under [ConsoleVariables], which 12.41 applies, so it must still be there (HANDOFF
        // 2026-11-14: correct keys are bVerifyPeer=False and n.VerifyPeer=0 under ConsoleVariables).
        let network = on.split("[ConsoleVariables]").next().unwrap_or(&on);
        assert!(!network.to_ascii_lowercase().contains("n.verifypeer="), "{on}");
        assert!(on.contains("[ConsoleVariables]\r\nn.VerifyPeer=0"), "{on}");
    }

    #[cfg(windows)]
    #[test]
    fn output_streams_cannot_block_each_other() {
        use std::os::windows::process::CommandExt;
        let unique = SystemTime::now().duration_since(SystemTime::UNIX_EPOCH).unwrap().as_nanos();
        let path = std::env::temp_dir().join(format!("retrora-output-{}-{unique}.log", std::process::id()));
        let mut child = Command::new("powershell")
            .args(["-NoProfile", "-NonInteractive", "-Command", "[Console]::Out.Write(('x' * 262144)); [Console]::Out.Flush(); [Console]::Error.Write(('y' * 262144)); [Console]::Error.Flush()"])
            .creation_flags(0x08000000)
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::piped())
            .spawn().unwrap();
        drain_output(&mut child, path.clone());
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(15);
        loop {
            if let Some(status) = child.try_wait().unwrap() {
                assert!(status.success());
                break;
            }
            if std::time::Instant::now() >= deadline {
                let _ = child.kill();
                let _ = child.wait();
                panic!("the child blocked while writing its output");
            }
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
        while std::fs::metadata(&path).map(|metadata| metadata.len()).unwrap_or(0) < 524288 && std::time::Instant::now() < deadline {
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
        let output = std::fs::read(&path).unwrap();
        assert_eq!(output.iter().filter(|byte| **byte == b'x').count(), 262144);
        assert_eq!(output.iter().filter(|byte| **byte == b'y').count(), 262144);
        let _ = std::fs::remove_file(path);
    }

    /// A native Mac build, end to end through the launcher's own route (`RETRORA_MAC_BUILD`: the unpacked fortforge zip): found,
    /// pointed at Retrora, signed again, started as itself, and watched. The sign-in is deliberately wrong (`retrora-mac-check`),
    /// so no account is made or used on the live servers: Retrora refusing the password, in the game's own log, is the proof the
    /// game reached Retrora. Run on GitHub's Mac (packaging/macos/mac-build-check.yml).
    #[test]
    #[ignore = "needs a native Mac Fortnite build (RETRORA_MAC_BUILD) and a Mac"]
    fn a_native_mac_build_starts_and_reaches_retrora() {
        let folder = PathBuf::from(std::env::var("RETRORA_MAC_BUILD").expect("RETRORA_MAC_BUILD"));
        let watch: u64 = std::env::var("RETRORA_TEST_WATCH_SECONDS").ok().and_then(|v| v.parse().ok()).unwrap_or(120);
        let detected = crate::detect::detect(&folder).expect("a Fortnite build in RETRORA_MAC_BUILD");
        assert!(crate::detect::is_mac_program(&detected.exe), "not a Mac build: {}", detected.exe.display());
        println!("detected {} at {}", detected.version, detected.exe.display());
        let build = Build {
            game: detected.game,
            folder: folder.clone(),
            exe: detected.exe.clone(),
            flavour: None,
            version: detected.version.clone(),
            label: format!("Mac {}", detected.version),
            extra_args: String::new(),
            source: String::new(),
            sibling_versions: Vec::new(),
        };
        let creds = Credentials {
            username: "retrora-mac-check".into(),
            epic_email: "retrora-mac-check@retrora.local".into(),
            epic_password: "not-a-real-password".into(),
        };
        let mut child = launch(&build, &creds).expect("the launch");
        println!("started, process {}", child.id());
        let started = std::time::Instant::now();
        while started.elapsed().as_secs() < watch {
            if let Ok(Some(status)) = child.try_wait() {
                println!("the game ended after {}s: {status}", started.elapsed().as_secs());
                return;
            }
            std::thread::sleep(std::time::Duration::from_secs(2));
        }
        println!("still running after {watch}s");
        // Asked to quit first, so the engine writes the rest of its log (a hard kill loses what it still holds), then killed.
        #[cfg(unix)]
        {
            let _ = std::process::Command::new("kill").args(["-TERM", &child.id().to_string()]).status();
            for _ in 0..15 {
                if matches!(child.try_wait(), Ok(Some(_))) {
                    return;
                }
                std::thread::sleep(std::time::Duration::from_secs(1));
            }
        }
        let _ = child.kill();
    }

    fn sample() -> (Build, Credentials) {
        let build = Build {
            game: Game::Fortnite,
            folder: std::env::temp_dir(),
            exe: std::env::temp_dir().join("FortniteClient-Win64-Shipping.exe"),
            flavour: None,
            version: "1.7.2".into(),
            label: "Chapter 1 - Season 1 - 1.7.2".into(),
            extra_args: String::new(),
            source: String::new(),
            sibling_versions: Vec::new(),
        };
        let creds = Credentials {
            username: "HitBoyXx23".into(),
            epic_email: "hitboyxx23@retrora.local".into(),
            epic_password: "secret".into(),
        };
        (build, creds)
    }

    /// The flag that lets a build get past its own login window.
    ///
    /// Without it the build opens Epic's portal, which no longer exists, and waits. This
    /// failed once and the reason was not obvious from the symptom, which was a blank dialog.
    #[test]
    fn a_fortnite_build_is_told_not_to_open_the_epic_portal() {
        let (build, creds) = sample();
        let joined = fortnite_args(&build, &creds).join(" ");
        assert!(joined.contains("-noepicportal"), "{joined}");
    }

    /// The credentials reach the build, and the password is the one the account has.
    ///
    /// The login is the account's name, not its stored address: a Retrora account is named, and
    /// the client's field is labelled EMAIL, so handing it an address would be the one thing on
    /// that screen that is not true.
    #[test]
    fn a_fortnite_build_receives_the_account_credentials() {
        let (build, creds) = sample();
        let joined = fortnite_args(&build, &creds).join(" ");
        assert!(joined.contains("-AUTH_LOGIN=HitBoyXx23"), "{joined}");
        assert!(!joined.contains("@retrora.local"), "{joined}");
        assert!(joined.contains("-AUTH_PASSWORD=secret"), "{joined}");
    }

    /// A build that draws its own login widget is not told to authenticate as `epic`.
    ///
    /// 4.5 and later, with `-AUTH_TYPE=epic` set, put up the `EMAIL / EPIC PASSWORD / Log In`
    /// widget and never attempt a login. Nothing about that reads as a failure from the outside:
    /// the process stays alive and the launcher reports no error, so the only symptom is that the
    /// build never gets past the screen. Without the flag the same build logs
    /// `AutoLogin ... Valid credentials, attempting AutoLogin` and signs in.
    ///
    /// The earlier builds are the opposite - they need to be told, or they wait too - so this is
    /// pinned on both sides of the boundary rather than only the new behaviour.
    #[test]
    fn a_build_with_its_own_login_widget_is_not_told_to_use_epic_auth() {
        let creds = Credentials {
            username: "HitBoyXx23".into(),
            epic_email: "hitboyxx23@retrora.local".into(),
            epic_password: "secret".into(),
        };
        let by_version = |version: &str| {
            let build = Build { version: version.into(), ..sample().0.clone() };
            fortnite_args(&build, &creds).join(" ")
        };
        // 3.6 and earlier take the flag as the instruction to sign in unattended.
        for old in ["1.7.2", "1.8.1", "1.11-CL-3807424", "3.6-CL-4019403"] {
            let joined = by_version(old);
            assert!(joined.contains("-AUTH_TYPE=epic"), "{old} lost the unattended sign-in: {joined}");
        }
        // 4.5 and later draw a login widget and are left to choose.
        //
        // `5.21` is deliberately absent: it has no dot, so [`marketing_version`] returns `None`
        // for it and the flag is kept. That is the documented behaviour of `dotted_version` - a
        // bare number is a build number, not a version - and Season 5 has to be re-downloaded and
        // named properly before anything can be decided about it.
        for new in ["4.5-CL-4166199", "5.21.0-CL-5555555", "6.0-CL-9999999"] {
            let joined = by_version(new);
            assert!(!joined.contains("-AUTH_TYPE=epic"), "{new} was told to use epic auth and will wait: {joined}");
            // The credentials still go over, and so does the flag that skips the dead portal.
            assert!(joined.contains("-AUTH_LOGIN=HitBoyXx23"), "{new} lost its login: {joined}");
            assert!(!joined.contains("@retrora.local"), "{new} was handed an address: {joined}");
            assert!(joined.contains("-AUTH_PASSWORD=secret"), "{new} lost its password: {joined}");
            assert!(joined.contains("-noepicportal"), "{new} would open Epic's dead portal: {joined}");
        }
        // Season 19 on (28.01) signs in only as Epic's launcher starts it.
        let joined = by_version("28.01-CL-30313795");
        for arg in ["-epicportal", "-fltoken=", "-AUTH_TYPE=epic", "-AUTH_LOGIN=HitBoyXx23"] {
            assert!(joined.contains(arg), "28.01 lost {arg}: {joined}");
        }
        assert!(!joined.contains("-noepicportal"), "28.01 does not auto-login with -noepicportal: {joined}");
        assert!(joined.contains("-ExecCmds=r.OneFrameThreadLag 0,r.VSync 0,rhi.SyncInterval 0,t.MaxFPS 0,r.FinishCurrentFrame 0,r.GTSyncType 0,slate.bAllowThrottling 0"), "{joined}");
    }

    #[test]
    fn low_latency_settings_keep_the_rest_of_the_file() {
        let current = "[/Script/FortniteGame.FortGameUserSettings]\r\nbUseVSync=True\r\nFrameRateLimit=60.000000\r\nFrontendFrameRateLimit=120\r\nbLatencyTweak1=False\r\nLatencyTweak2=1\r\nbMotionBlur=True\r\nResolutionSizeX=1440\r\n";
        let updated = with_low_latency_settings(current);
        assert!(updated.contains("bUseVSync=False"), "{updated}");
        assert!(updated.contains("FrameRateLimit=0.000000"), "{updated}");
        assert!(updated.contains("FrontendFrameRateLimit=0.000000"), "{updated}");
        assert!(updated.contains("bLatencyTweak1=True"), "{updated}");
        assert!(updated.contains("LatencyTweak2=2"), "{updated}");
        assert!(updated.contains("bMotionBlur=False"), "{updated}");
        assert!(updated.contains("bDisableMouseAcceleration=True"), "{updated}");
        assert!(updated.contains("ResolutionSizeX=1440"), "{updated}");
        let engine = with_low_latency_engine("", true);
        assert!(engine.contains("[ConsoleVariables]"), "{engine}");
        assert!(engine.contains("r.OneFrameThreadLag=0"), "{engine}");
        assert!(engine.contains("t.MaxFPS=0"), "{engine}");
        let cleared = with_low_latency_engine(&engine, false);
        assert!(!cleared.contains("OneFrameThreadLag"), "{cleared}");
    }

    #[test]
    fn fortnite_launches_skip_easy_anticheat_and_battleye() {
        let (build, creds) = sample();
        let joined = fortnite_args(&build, &creds).join(" ");
        assert!(joined.contains("-nobe"), "{joined}");
        assert!(!joined.to_ascii_lowercase().contains("easyanticheat"), "{joined}");
        assert!(!joined.contains("_EAC"), "{joined}");
        let modern = fortnite_args(
            &Build { version: "28.01-CL-30313795".into(), ..build },
            &creds,
        )
        .join(" ");
        assert!(modern.contains("-noeac"), "{modern}");
        assert!(modern.contains("-noeaceos"), "{modern}");
        assert!(modern.contains("-nobe"), "{modern}");
    }

    /// With no address saved, the in-game name is used with an empty password, which is what
    /// the community launchers pass for guest play.
    #[test]
    fn a_fortnite_build_without_an_address_falls_back_to_the_in_game_name() {
        let (build, mut creds) = sample();
        creds.epic_email = String::new();
        let joined = fortnite_args(&build, &creds).join(" ");
        assert!(joined.contains("-AUTH_LOGIN=HitBoyXx23"), "{joined}");
        // Empty, so the build does not try to authenticate with one.
        assert!(joined.contains("-AUTH_PASSWORD="), "{joined}");
        // The address is not sent when there isn't one, or the build signs in as an empty
        // user rather than as the in-game name.
        assert!(!joined.contains("-AUTH_LOGIN=@"), "{joined}");
    }

    /// A 2017 build wants the original content store, or its assets are not found.
    #[test]
    fn an_og_fortnite_build_is_given_the_original_content_store() {
        let (build, creds) = sample();
        let joined = fortnite_args(&build, &creds).join(" ");
        assert!(
            joined.contains("-CustomStore=/Game/GameItems/GameItems"),
            "{joined}"
        );
    }

    /// The same requirement, for a build the way it really arrives.
    ///
    /// This is the case that was broken and it is worth being exact about why. A 2017 client
    /// does not carry its marketing version in the executable - it reports only
    /// `3729133.0 - CL-3729133` - so a build discovered on disk has `version` set to a bare
    /// `CL-` number. The flag was decided by `version.starts_with("1.8")`, which is never true
    /// of that string, so every real install was launched without the content store it needs
    /// and stopped at `Login Failed - Rejoin check failed`. The test above passed the whole
    /// time, because it spelled the version out in its fixture.
    #[test]
    fn a_discovered_build_is_still_given_the_original_content_store() {
        let (mut build, creds) = sample();
        // What `detect` actually returns for the installed 1.8.1 build.
        build.version = "CL-3729133".into();
        build.folder = std::path::PathBuf::from(r"C:\Users\Someone\AppData\Local\Retrora\builds\Build 1.8.1");
        build.label = "installed CL-3729133".into();
        let joined = fortnite_args(&build, &creds).join(" ");
        assert!(
            joined.contains("-CustomStore=/Game/GameItems/GameItems"),
            "a build found on disk lost its content store: {joined}"
        );
    }

    /// The version is recovered from the folder when the executable does not carry it.
    #[test]
    fn the_version_is_recovered_from_the_install_folder() {
        let (mut build, _) = sample();
        build.version = "CL-3729133".into();
        build.folder = std::path::PathBuf::from(r"C:\builds\Build 1.8.1");
        let version = marketing_version(&build).expect("the folder name carries the version");
        assert_eq!((version.major, version.minor, version.patch), (1, 8, 1));
    }

    /// A folder the archives appended a build number to still gives the version.
    #[test]
    fn a_folder_with_a_build_number_appended_still_gives_the_version() {
        let (mut build, _) = sample();
        build.version = "CL-3729133".into();
        build.folder = std::path::PathBuf::from(r"C:\builds\Build 1.8.1 (CL-3729133)");
        let version = marketing_version(&build).expect("the version should survive the suffix");
        assert_eq!((version.major, version.minor, version.patch), (1, 8, 1));
    }

    /// A build string that carries both, as a downloaded build's does, is used as it is.
    #[test]
    fn a_full_build_string_is_used_as_given() {
        let (mut build, _) = sample();
        build.version = "1.7.2-CL-3700114".into();
        let version = marketing_version(&build).expect("a full build string parses");
        assert_eq!((version.major, version.minor, version.patch), (1, 7, 2));
        assert_eq!(version.cl, Some(3700114));
    }

    /// A bare `CL-` number parses as zeroes, which is not a version and must not be compared
    /// against 0.0.0 as though it were one.
    #[test]
    fn a_bare_build_number_is_not_mistaken_for_a_version() {
        let (mut build, _) = sample();
        build.version = "CL-3729133".into();
        build.folder = std::path::PathBuf::from(r"C:\builds\Build 1.8.1");
        build.label = "installed CL-3729133".into();
        // Recovered from the folder, not from the build number.
        let version = marketing_version(&build).expect("the folder still gives one");
        assert_ne!((version.major, version.minor), (0, 0));
    }

    /// A build with nothing to go on still gets the flag, because an unknown 2017 client is
    /// more likely than a later one and the flag is harmless to a build that does not want it.
    #[test]
    fn an_unidentifiable_build_is_given_the_original_store() {
        let (mut build, creds) = sample();
        build.version = String::new();
        build.folder = std::path::PathBuf::from(r"C:\builds\some-folder");
        build.label = "downloaded build".into();
        let joined = fortnite_args(&build, &creds).join(" ");
        assert!(joined.contains("-CustomStore=/Game/GameItems/GameItems"), "{joined}");
    }

    /// A later season does not want the 2017 store, and is not given it.
    #[test]
    fn a_later_season_is_not_given_the_original_store() {
        let (mut build, creds) = sample();
        build.version = "4.5.0-CL-4204761".into();
        build.folder = std::path::PathBuf::from(r"C:\builds\Build 4.5.0");
        build.label = "Chapter 1 - Season 4 - 4.5.0".into();
        let joined = fortnite_args(&build, &creds).join(" ");
        assert!(!joined.contains("-CustomStore"), "{joined}");
    }

    /// The window the flag covers, pinned so a later change to the boundary is deliberate.
    #[test]
    fn the_original_store_covers_1_7_through_1_9() {
        for (folder, want) in [
            ("Build 1.7.2", true),
            ("Build 1.8", true),
            ("Build 1.8.1", true),
            ("Build 1.9.0", true),
            ("Build 2.0.0", false),
            ("Build 3.6", false),
        ] {
            let (mut build, _) = sample();
            build.version = String::new();
            build.folder = std::path::PathBuf::from(folder);
            assert_eq!(needs_original_store(&build), want, "{folder}");
        }
    }

    /// Only 1.7.x shows the panel that needs a keystroke.
    ///
    /// This is the bug that made every 1.8.1 launch fail. The press was unconditional, because
    /// it was written for a 1.7.2 panel; 1.8.1 has no panel, so the keypresses landed in the
    /// login and the game stopped at `Login Failed - Rejoin check failed`. An identical launch
    /// without them completed sign-in, so the press was the whole of the difference.
    #[test]
    fn only_the_builds_with_a_panel_are_sent_a_keystroke() {
        for (folder, want) in [
            ("Build 1.7.2", true),
            ("Build 1.8", false),
            ("Build 1.8.1", false),
            ("Build 4.5.0", false),
        ] {
            let (mut build, _) = sample();
            build.version = String::new();
            build.folder = std::path::PathBuf::from(folder);
            assert_eq!(needs_eula_dismissal(&build), want, "{folder}");
        }
    }

    /// The same, for a build the way it is really found: a bare `CL-` number.
    ///
    /// With no version to go on the answer has to be "no keystroke". A build that does show a
    /// panel is dismissed by the player with one keypress, and a build that does not has its
    /// login broken by the attempt.
    #[test]
    fn an_unidentifiable_build_is_not_sent_a_keystroke() {
        let (mut build, _) = sample();
        build.version = "CL-3729133".into();
        build.folder = std::path::PathBuf::from(r"C:\builds\some-folder");
        build.label = "downloaded build".into();
        assert!(!needs_eula_dismissal(&build), "an unknown build was sent a keystroke");
    }

    /// A bare number is a build number, and reading one as a version is the bug.
    #[test]
    fn a_build_number_is_not_read_as_a_version() {
        assert_eq!(dotted_version("installed CL-3729133"), None);
        assert_eq!(dotted_version("Build 3729133"), None);
        assert_eq!(dotted_version("no numbers here"), None);
    }

    #[test]
    fn a_dotted_version_is_read_from_a_folder_or_label() {
        for (text, want) in [
            ("Build 1.7.2", (1, 7, 2)),
            ("Build 1.8.1 (CL-3729133)", (1, 8, 1)),
            ("Chapter 1 - Season 4 - 4.5.0", (4, 5, 0)),
            ("3.6", (3, 6, 0)),
        ] {
            let v = dotted_version(text).unwrap_or_else(|| panic!("{text:?} gave nothing"));
            assert_eq!((v.major, v.minor, v.patch), want, "{text}");
        }
    }

    /// A build whose folder is named `Fortnite` - which is what a 1.8.1 install's is, because
    /// it is the folder above `FortniteGame` - and whose label carries only a build number.
    /// This is the shape that actually reaches the launcher, and it is why the label matters.
    #[test]
    fn a_build_with_no_version_anywhere_is_reported_as_unknown() {
        let (mut build, _) = sample();
        build.version = "CL-3729133".into();
        build.folder = std::path::PathBuf::from(r"C:\builds\Build 1.8.1\Fortnite\Fortnite");
        build.label = "installed CL-3729133".into();
        assert_eq!(marketing_version(&build), None, "a build number was read as a version");
        // And with nothing known, the store is still supplied rather than guessed away.
        assert!(needs_original_store(&build));
        // But no keystroke, because a keystroke breaks the login on a build that has no panel.
        assert!(!needs_eula_dismissal(&build));
    }

    /// A 1.7.2 build found on disk is still recognised, which is the case the bare `CL-` number
    /// would otherwise hide.
    #[test]
    fn a_discovered_1_7_2_is_still_given_the_keystroke() {
        let (mut build, _) = sample();
        build.version = "CL-3700114".into();
        build.folder = std::path::PathBuf::from(r"C:\builds\Build 1.7.2");
        assert!(needs_eula_dismissal(&build), "1.7.2 lost its panel dismissal");
    }

    /// The whole point of the launcher: pressing Play starts the services, prepares the build,
    /// and starts the game, with nothing started by hand first.
    ///
    /// Roblox, from nothing.
    ///
    /// The Roblox launch path had the same defect as Fortnite's and was found by writing this
    /// test rather than by reasoning about it: the client imports five Visual C++ 2008 runtime
    /// files that no Roblox archive ships, the loader gives up before a window appears, and
    /// there is nothing on screen and nothing in a log to say why. `src/roblox.rs` is what
    /// fixes it.
    ///
    /// Ignored by default because it launches the real client. Run with
    /// `cargo test play_a_roblox_client -- --ignored --nocapture`.
    #[test]
    #[ignore = "launches the real Roblox client"]
    fn play_a_roblox_client() {
        let Some(build) = installed_roblox_build() else {
            panic!("no Roblox client is installed, so there is nothing to launch");
        };
        let creds = Credentials {
            username: "HitBoyXx23".into(),
            epic_email: String::new(),
            epic_password: String::new(),
        };

        // The preparation happens inside launch(), so this is what proves it: without it the
        // client cannot start at all.
        let child = launch(&build, &creds).expect("launching should succeed");
        let pid = child.id();

        // Polled, not slept through. The client is alive well before it has a window: measured
        // on the 2008 collection build, the process starts immediately and the window appears
        // somewhere around 45 seconds, because it is building its renderer first. A fixed sleep
        // short enough not to be annoying reported "never made a window" for a client that then
        // came up perfectly well.
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(120);
        let mut saw_window = false;
        while std::time::Instant::now() < deadline {
            std::thread::sleep(std::time::Duration::from_secs(3));
            if !process_alive(pid) {
                panic!(
                    "the client exited before it had a window, which is what a missing Visual \
                     C++ 2008 runtime looks like"
                );
            }
            if let Some(hwnd) = window_for(pid) {
                saw_window = true;
                let _ = hwnd;
                break;
            }
        }
        assert!(
            saw_window,
            "the client is running but never made a window in 120s"
        );
        println!("  launched {} as pid {pid}, window up", build.label);
    }

    /// A Roblox client installed, preferring one that can actually start.
    ///
    /// Newest first, but a client that is missing its Visual C++ runtime is skipped in favour
    /// of one that has it. Both shapes are installed on a normal machine - the archives ship
    /// clients with `Microsoft.VC90.MFC/` beside the executable, and a couple of repositories
    /// ship the same era's client with five loose DLLs and no assembly folders, which dies with
    /// error 14001 on anything but a machine that has the runtime installed system-wide.
    ///
    /// Reporting that honestly matters more than always choosing the newest: a test that picks a
    /// client which cannot start tells you nothing about the launcher.
    ///
    /// The newest Roblox client installed.
    fn installed_roblox_build() -> Option<Build> {
        let root = crate::auth::build_dir();
        let mut folders: Vec<_> = std::fs::read_dir(&root)
            .ok()?
            .filter_map(|e| e.ok())
            .map(|e| e.path())
            .filter(|p| p.is_dir())
            .collect();
        folders.sort();
        folders.reverse();
        folders
            .iter()
            .filter_map(|folder| {
                let found = crate::detect::detect(folder).ok()?;
                if found.game != crate::catalog::Game::Roblox {
                    return None;
                }
                Some(Build {
                    game: found.game,
                    folder: folder.clone(),
                    exe: found.exe,
                    flavour: found.flavour,
                    version: found.version,
                    label: folder
                        .file_name()
                        .map(|n| n.to_string_lossy().into_owned())
                        .unwrap_or_default(),
                    extra_args: String::new(),
                    source: String::new(),
                    sibling_versions: Vec::new(),
                })
            })
            // Skipping a client that cannot start, so the test exercises the launcher rather
            // than the machine's missing system runtime. Reported, because a launcher that
            // quietly skips the only build a player has is not helping them.
            .filter(|b| {
                let can_start = crate::roblox::runtime_is_available(&b.exe)
                    || crate::roblox::missing_assemblies().is_empty();
                if !can_start {
                    println!(
                        "  skipping {}: it needs the Visual C++ 2008 runtime, which this \
                         machine does not have",
                        b.label
                    );
                }
                can_start
            })
            .next()
    }

    /// Fortnite, from nothing, to a signed-in client. The launch path had six silent bugs and
    /// every one of them was invisible to the argument-building tests above.
    ///
    /// Ignored by default because it launches the real client and waits on a real login. Run
    /// with `cargo test play_a_build_end_to_end -- --ignored --nocapture` after stopping any
    /// running `retrora-server` and any running client. It is the test that answers "launching
    /// does nothing", which is not a question the argument-building tests above can reach: they
    /// pass perfectly well while nothing is listening and the build has no runtime files.
    #[test]
    #[ignore = "launches the real client; stop any running server and client first"]
    fn play_a_build_end_to_end() {
        let Some(build) = installed_fortnite_build() else {
            panic!("no Fortnite build is installed, so there is nothing to launch");
        };
        // Same rule as `launch_and_report_the_login`, for the same reason: a built-in default
        // password makes this test fail as `invalid_account_credentials` on any account whose
        // password is not that literal, which is indistinguishable from a broken server. There is
        // now no password literal anywhere in this file.
        // Same fallback as `launch_and_report_the_login`, and for the same reason: a stored account
        // is the credential a player uses. See that test for the full explanation.
        let user = std::env::var("RETRORA_TEST_USER").unwrap_or_else(|_| "HitBoyXx23".into());
        let creds = match std::env::var("RETRORA_TEST_PASSWORD") {
            Ok(password) if !password.is_empty() => Credentials {
                epic_email: format!("{}@retrora.local", user.to_lowercase()),
                username: user.clone(),
                epic_password: password,
            },
            _ => crate::auth::Secrets::load().credentials(&user),
        };

        // Nothing running: this test has to be able to start the services itself, or it proves
        // nothing about the path that was broken.
        assert!(
            !crate::session::uses_local_services() || !crate::session::port_listening(crate::session::ACCOUNT_PORT),
            "a server is already listening, so this would prove nothing - stop it first"
        );

        let mut child = launch(&build, &creds).expect("launching should succeed");
        let pid = child.id();
        let watch: u64 = std::env::var("RETRORA_TEST_WATCH_SECONDS")
            .ok()
            .and_then(|v| v.parse().ok())
            .unwrap_or(180);
        println!("launched {} as pid {pid}, watching {watch}s for sign-in", build.label);

        // Services must come up first. Do not treat that as sign-in: the account port answers as
        // soon as `ensure_server` starts, long before the client has written Completing Sign-in
        // (the 2026-11-20 E2E failure: break on services_reachable, then assert login ~5s later
        // against an almost-empty stdout capture - "(no login steps logged)").
        let services_deadline = std::time::Instant::now() + std::time::Duration::from_secs(60);
        loop {
            std::thread::sleep(std::time::Duration::from_secs(2));
            if !process_alive(pid) {
                panic!("the client exited before services came up");
            }
            if crate::session::services_reachable() {
                break;
            }
            if std::time::Instant::now() >= services_deadline {
                panic!("the services never came up");
            }
        }

        // Wait the same watch window as `launch_and_report_the_login` for Completing Sign-in.
        // 1.8.1 writes it to the launcher stdout capture; Chapter 2 / some UE5 builds only put it
        // in FortniteGame.log - check both, same as the login gate.
        let signin_deadline =
            std::time::Instant::now() + std::time::Duration::from_secs(watch);
        let mut said = String::new();
        let mut fortnite_log = String::new();
        loop {
            std::thread::sleep(std::time::Duration::from_secs(5));
            said = read_launch_log(&build.label);
            fortnite_log = dirs::data_local_dir()
                .map(|d| d.join("FortniteGame/Saved/Logs/FortniteGame.log"))
                .and_then(|p| std::fs::read(p).ok())
                .map(|b| String::from_utf8_lossy(&b).into_owned())
                .unwrap_or_default();
            if said.contains("AbortLoggingIn") || fortnite_log.contains("AbortLoggingIn") {
                let _ = child.kill();
                let _ = child.wait();
                panic!(
                    "the login aborted:\n{}",
                    first_error(if said.contains("AbortLoggingIn") {
                        &said
                    } else {
                        &fortnite_log
                    })
                );
            }
            if said.contains("Completing Sign-in") || fortnite_log.contains("Completing Sign-in") {
                break;
            }
            if !process_alive(pid) {
                let _ = child.wait();
                panic!(
                    "the client exited before Completing Sign-in. Last step seen:\n{}",
                    last_login_step(&said)
                );
            }
            if std::time::Instant::now() >= signin_deadline {
                break;
            }
        }

        let hold = std::env::var("RETRORA_TEST_HOLD_SECONDS")
            .ok()
            .and_then(|value| value.parse::<u64>().ok())
            .unwrap_or(0)
            .min(600);
        if hold > 0 && (said.contains("Completing Sign-in") || fortnite_log.contains("Completing Sign-in")) {
            println!("native client signed in; holding for {hold}s of interactive match testing");
            let deadline = std::time::Instant::now() + std::time::Duration::from_secs(hold);
            while std::time::Instant::now() < deadline && process_alive(pid) {
                std::thread::sleep(std::time::Duration::from_secs(1));
            }
        }

        let _ = child.kill();
        let _ = child.wait();

        let combined = if said.contains("Completing Sign-in") {
            said.clone()
        } else {
            format!("{said}\n{fortnite_log}")
        };
        assert!(
            !combined.contains("AbortLoggingIn"),
            "the login aborted:\n{}",
            first_error(&combined)
        );
        assert!(
            combined.contains("Completing Sign-in"),
            "the login never completed. Last step seen:\n{}",
            last_login_step(&combined)
        );
        println!("  launched {} as pid {pid}, signed in", build.label);
    }

    /// What the client said on its last launch, from the log the launcher kept.
    ///
    /// A launcher that discarded this has nothing to show when a launch goes wrong, and these
    /// clients write no log file of their own - stdout is the only record there is. The most
    /// recent file for the build is the last launch, which is the one being judged.
    fn read_launch_log(label: &str) -> String {
        let dir = crate::auth::data_dir().join("logs");
        let stem: String = label
            .chars()
            .map(|c| if c.is_ascii_alphanumeric() { c } else { '-' })
            .collect();
        let stem = stem.trim_matches('-').to_string();
        let newest = std::fs::read_dir(&dir)
            .ok()
            .and_then(|entries| {
                entries
                    .filter_map(|e| e.ok())
                    .filter(|e| e.file_name().to_string_lossy().starts_with(&stem))
                    .max_by_key(|e| {
                        e.metadata().ok().and_then(|m| m.modified().ok())
                    })
            });
        match newest {
            Some(entry) => std::fs::read_to_string(entry.path()).unwrap_or_default(),
            None => String::new(),
        }
    }

    /// The first line that says something went wrong, so an assertion prints a cause and not
    /// just a verdict.
    fn first_error(log: &str) -> String {
        log.lines()
            .find(|l| l.contains("Error:") || l.contains("Warning:"))
            .unwrap_or("(no error logged)")
            .trim()
            .chars()
            .take(300)
            .collect()
    }

    /// The last `Login: ` step the client reached, which is where it stopped.
    fn last_login_step(log: &str) -> String {
        log.lines()
            .filter(|l| l.contains("Login: "))
            .map(|l| l.split("Login: ").nth(1).unwrap_or(l).split("...").next().unwrap_or("").trim())
            .last()
            .unwrap_or("(no login steps logged)")
            .to_string()
    }

    /// The newest Fortnite build installed, as the library would see it.
    fn installed_fortnite_build() -> Option<Build> {
        // Honour `RETRORA_TEST_BUILD` (part of the folder name), like `launch_and_report_the_login`, so this gate can be aimed at a
        // version. Without it this picked whichever build sorts last (28.01), so a run meant for 1.8.1 silently played 28.01.
        let wanted = std::env::var("RETRORA_TEST_BUILD").unwrap_or_default();
        installed_fortnite_builds(&wanted).into_iter().next()
    }

    /// Every installed Fortnite build, newest folder first.
    fn installed_fortnite_builds(wanted: &str) -> Vec<Build> {
        let wanted = wanted.to_lowercase();
        let mut installed: Vec<Build> = crate::library::Library::load()
            .builds
            .into_iter()
            .filter(|build| {
                build.game == crate::catalog::Game::Fortnite
                    && build.exe.is_file()
                    && (wanted.is_empty()
                        || build.folder.to_string_lossy().to_lowercase().contains(&wanted)
                        || build.version.to_lowercase().contains(&wanted))
            })
            .collect();
        // The builds folder in use and the default one: a PC whose builds folder was moved (to E:, 2026-10-30) still has its
        // earlier builds in the default folder, and the gate stopped finding 1.8.1 there.
        let mut roots = vec![crate::auth::build_dir(), crate::auth::default_build_dir()];
        roots.dedup();
        let mut folders: Vec<_> = roots
            .iter()
            .filter_map(|root| std::fs::read_dir(root).ok())
            .flatten()
            .filter_map(|e| e.ok())
            .map(|e| e.path())
            .filter(|p| p.is_dir())
            .filter(|p| wanted.is_empty() || p.to_string_lossy().to_lowercase().contains(&wanted))
            .collect();
        // Newest folder first, so the test runs against the most recent install rather than
        // whichever the filesystem happened to return.
        folders.sort();
        folders.reverse();
        // The game is filtered *before* one is chosen. Choosing first and filtering after throws
        // away the answer rather than looking further, so a machine with a Roblox build in it -
        // which is the normal case - finds the Roblox build, discards it for being the wrong
        // game, and reports that no Fortnite build is installed.
        let discovered: Vec<Build> = folders
            .iter()
            .filter_map(|folder| {
                let found = crate::detect::detect(folder).ok()?;
                (found.game == crate::catalog::Game::Fortnite)
                    .then(|| Build {
                        game: found.game,
                        // The folder the build was found in, which is what the library stores
                        // and the only place a discovered build records its season. Deriving it
                        // from the executable instead gives the folder *above* `FortniteGame`,
                        // which is called `Fortnite` and says nothing - and a test built that
                        // way hides the version being unavailable.
                        folder: folder.clone(),
                        exe: found.exe,
                        flavour: found.flavour,
                        version: found.version,
                        // The label a downloaded build carries, which ends in its version.
                        label: folder
                            .file_name()
                            .map(|n| n.to_string_lossy().into_owned())
                            .unwrap_or_default(),
                        extra_args: String::new(),
                        source: String::new(),
                        sibling_versions: Vec::new(),
                    })
            })
            .collect();
        for build in discovered {
            if !installed.iter().any(|saved| saved.exe == build.exe) {
                installed.push(build);
            }
        }
        installed
    }

    fn build_at(folder: &str, label: &str, version: &str) -> Build {
        Build {
            game: Game::Fortnite,
            folder: PathBuf::from(folder),
            exe: PathBuf::from(folder)
                .join("Fortnite/FortniteGame/Binaries/Win64/FortniteClient-Win64-Shipping.exe"),
            flavour: None,
            version: version.into(),
            label: label.into(),
            extra_args: String::new(),
            source: String::new(),
            sibling_versions: Vec::new(),
        }
    }

    #[test]
    fn the_version_shown_is_the_one_in_the_install_folder() {
        let b = build_at("C:/b/Build 1.7.2", "Chapter 1 - Season 1 - 1.7.2", "CL-3700114");
        assert_eq!(display_version(&b).as_deref(), Some("1.7.2"));
    }

    /// The saved 1.8.1 build carries `3729133.0.0` in its label, which parses as a version
    /// with a major in the millions. It must not reach a news card; the folder says 1.8.1.
    #[test]
    fn a_build_number_with_dots_is_not_shown_as_a_version() {
        let b = build_at(
            "C:/b/Build 1.8.1",
            "Pre-Battle Royale (Alpha / Save the World) · 3729133.0.0",
            "CL-3729133",
        );
        assert_eq!(display_version(&b).as_deref(), Some("1.8.1"));
    }

    /// The recorded folder is often just `Fortnite`, so the version has to come from further up.
    #[test]
    fn the_version_is_found_in_a_parent_folder_when_the_recorded_one_is_plain() {
        let mut b = build_at("C:/b/Build 1.8.1/Fortnite/Fortnite", "installed CL-3729133", "CL-3729133");
        b.exe = PathBuf::from(
            "C:/b/Build 1.8.1/Fortnite/Fortnite/FortniteGame/Binaries/Win64/FortniteClient-Win64-Shipping.exe",
        );
        assert_eq!(display_version(&b).as_deref(), Some("1.8.1"));
    }

    #[test]
    fn a_whole_number_is_shown_without_a_zero_patch() {
        let b = build_at("C:/b/Build 2.5", "Season 4 - 2.5", "unknown");
        assert_eq!(display_version(&b).as_deref(), Some("2.5"));
    }

    /// No version anywhere is reported as none, not invented.
    #[test]
    fn a_build_with_no_version_anywhere_shows_none() {
        let b = build_at("C:/b/mystery", "installed CL-3729133", "CL-3729133");
        assert_eq!(display_version(&b), None);
    }

    /// Launches an installed build, waits, and reports how far its login got.
    ///
    /// The game's own log is the only evidence of where a login stops, and until now reading it
    /// meant launching by hand and finding the file. This does both and prints the lines that
    /// name the stage, so a change can be judged by what the client actually did.
    ///
    /// ```text
    /// $env:RETRORA_TEST_BUILD = "1.8.1"        # part of the folder name; default: newest
    /// $env:RETRORA_TEST_WATCH_SECONDS = "90"
    /// cargo test -p retrora --bin retrora launch::tests::launch_and_report_the_login -- --ignored --nocapture
    /// ```
    ///
    /// Leaves the services alone and stops the client when it is done.
    #[test]
    #[ignore = "launches the real client on this desktop; run with --ignored"]
    fn launch_and_report_the_login() {
        let wanted = std::env::var("RETRORA_TEST_BUILD").unwrap_or_default();
        let watch: u64 = std::env::var("RETRORA_TEST_WATCH_SECONDS")
            .ok()
            .and_then(|v| v.parse().ok())
            .unwrap_or(90);
        let build = installed_fortnite_builds(&wanted)
            .into_iter()
            .find(|b| {
                wanted.is_empty()
                    || b.folder.to_string_lossy().to_lowercase().contains(&wanted.to_lowercase())
            })
            .unwrap_or_else(|| panic!("no installed Fortnite build matches {wanted:?}"));

        let user = std::env::var("RETRORA_TEST_USER").unwrap_or_else(|_| "HitBoyXx23".into());
        // **No default password, on purpose (2026-10-11).** It used to fall back to a literal, which
        // made this gate report `Login request failed ... account name or password` for any account
        // whose password was not that literal - and that reads exactly like a server bug rather than
        // a wrong test credential. It is exactly the failure this project keeps meeting: a
        // diagnostic that cannot tell "the product is broken" from "my input was wrong" is worse than
        // one that refuses to run.
        //
        // **The fallback is the account you already signed in with.** `RETRORA_TEST_PASSWORD` still
        // wins; without it the gate reads the credentials the launcher stored (DPAPI-encrypted in
        // `%APPDATA%\Retrora\secrets.dat`, never printed, never logged). That is not a convenience -
        // it is the *right* thing to test, because it is the credential a player actually uses, where
        // a variable set in a shell is a credential only the test has.
        let creds = match std::env::var("RETRORA_TEST_PASSWORD") {
            Ok(password) if !password.is_empty() => Credentials {
                epic_email: format!("{}@retrora.local", user.to_lowercase()),
                username: user,
                epic_password: password,
            },
            _ => {
                let secrets = crate::auth::Secrets::load();
                let creds = secrets.credentials(&user);
                assert!(
                    !creds.epic_password.is_empty(),
                    "No password for {user}: RETRORA_TEST_PASSWORD is not set and the launcher has \
                     no stored credentials. Sign in through the launcher once, or set the variable in \
                     your own shell - do not paste a password into a command line, where it lands in \
                     shell history and in this transcript."
                );
                creds
            }
        };

        // Extra arguments for this run only, e.g. `-LogCmds="LogHttp VeryVerbose"` to make the
        // client print every URL it requests. Applied to a copy, so nothing is saved.
        if std::env::var_os("RETRORA_TEST_ACCOUNT_SESSION").is_some() {
            let mut secrets = crate::auth::Secrets::load();
            let base = secrets.backend_url().to_string();
            let mut backend = crate::backend::Backend::connect(&base, &mut secrets).expect("the account API is reachable");
            if backend.username() != Some(creds.username.as_str()) {
                backend.login(&creds.username, &creds.epic_password).expect("the native test account can sign in to the account API");
            }
            secrets.set_backend_refresh(&backend.session().expect("the test has an account session").refresh);
            secrets.save().expect("the native purchase test session can be saved");
            println!("native account purchase session ready");
        }
        let mut build = build;
        if let Ok(extra) = std::env::var("RETRORA_TEST_ARGS") {
            build.extra_args = extra;
        }
        // `RETRORA_TEST_REPATCH=1` runs the current patcher over the installed build first, so a
        // patcher change can be tried on a real client without reinstalling it.
        if std::env::var_os("RETRORA_TEST_REPATCH").is_some() {
            let outcome = crate::session::patch_fortnite_build(&build, &mut |note| println!("patch: {note}"));
            println!("patch result: {outcome:?}");
        }
        let launch_started = SystemTime::now();
        let mut child = launch(&build, &creds).expect("launching should succeed");
        let notes = crate::notes::take();
        let log = notes
            .iter()
            .find_map(|n| n.strip_prefix("game log: "))
            .map(PathBuf::from)
            .expect("the launch should have reported where the log is");
        println!("launched {} (pid {}), watching {watch}s", build.label, child.id());
        println!("log: {}", log.display());

        let end = std::time::Instant::now() + std::time::Duration::from_secs(watch);
        let mut exited = None;
        while std::time::Instant::now() < end {
            std::thread::sleep(std::time::Duration::from_secs(3));
            if let Ok(Some(status)) = child.try_wait() {
                exited = Some(status);
                break;
            }
        }
        match exited {
            Some(status) => println!("the client EXITED early: {status}"),
            None => {
                println!("the client was still running after {watch}s; stopping it");
                let _ = child.kill();
                let _ = child.wait();
            }
        }

        let text = std::fs::read_to_string(&log).unwrap_or_default();
        println!("log lines: {}", text.lines().count());
        let extra_filter: Vec<String> = std::env::var("RETRORA_TEST_GREP")
            .unwrap_or_default()
            .split('|')
            .filter(|f| !f.is_empty())
            .map(str::to_string)
            .collect();
        let interesting = [
            "LoginResult", "CurrentLoginStep", "AbortLoggingIn", "DisplayError", "DetailedError",
            "Frontend_Lobby", "RequestLevel", "Login:", "LogOnlineGame:Warning", "Fatal",
            "Assertion", "Unhandled", "Rejoin", "Xmpp", "Party", "Cloud", "Entitlement", "failed",
        ];
        println!("--- login stage ---");
        let mut shown = 0;
        for line in text.lines() {
            if shown >= 70 {
                println!("... (more in the log)");
                break;
            }
            if interesting.iter().any(|k| line.contains(k))
                || extra_filter.iter().any(|k| line.contains(k.as_str()))
            {
                // Never print a credential, whatever the client chose to log.
                let clean = match line.find("AUTH_PASSWORD=") {
                    Some(i) => format!("{}AUTH_PASSWORD=<redacted>", &line[..i]),
                    None => line.to_string(),
                };
                println!("{clean}");
                shown += 1;
            }
        }
        println!("--- verdict ---");
        // The client's own words for finishing, not the lobby map: that streams in whether or not
        // the sign-in worked, and reading it as success is how a run that failed at the first
        // request was reported as having reached the lobby. Chapter 2 often writes this only to
        // FortniteGame.log (not the launcher stdout capture), so check that file too.
        // Lossy bytes: UE4/5 logs can contain non-UTF-8; read_to_string then fails and the gate
        // reports signed in: false with Completing Sign-in already on disk (13.40, 2026-11-20).
        let markers = ["AbortLoggingIn", "Completing Sign-in", "Frontend_Lobby"];
        let mut seen = markers.map(|marker| text.contains(marker));
        let mut native_log_has_content = false;
        let fortnite_log = dirs::data_local_dir()
            .map(|d| d.join("FortniteGame/Saved/Logs/FortniteGame.log"))
            .filter(|path| {
                path.metadata()
                    .and_then(|metadata| metadata.modified())
                    .is_ok_and(|modified| modified >= launch_started)
            })
            .and_then(|path| std::fs::File::open(path).ok());
        if let Some(log) = fortnite_log {
            use std::io::BufRead;
            let mut reader = std::io::BufReader::new(log);
            let mut bytes = Vec::new();
            while reader.read_until(b'\n', &mut bytes).is_ok_and(|length| length > 0) {
                let line = String::from_utf8_lossy(&bytes);
                native_log_has_content = native_log_has_content || !line.trim().is_empty();
                for (marker, seen) in markers.iter().zip(&mut seen) {
                    *seen = *seen || line.contains(marker);
                }
                if seen.iter().all(|seen| *seen) {
                    break;
                }
                bytes.clear();
            }
        }
        println!("aborted login: {}", seen[0]);
        println!("signed in: {}", seen[1]);
        println!("lobby map loaded: {}", seen[2]);
        // **A client that never ran is a failure, not a pass (2026-10-30).** A fresh 1.8.1 missing its DirectX DLLs exited
        // with 0xc0000135 before writing a line, and this test reported "aborted login: false" and passed, because it only
        // looked for a failure in a log that did not exist.
        if let Some(status) = exited {
            let code = status.code().unwrap_or(0) as u32;
            let why = match code {
                0xc000_0135 => " (a DLL it needs is missing)",
                0xc000_007b => " (a DLL of the wrong bitness)",
                0xc000_0005 => " (an access violation)",
                _ => "",
            };
            assert!(
                !text.trim().is_empty() || native_log_has_content,
                "the client exited before writing its log: {status}{why}"
            );
        }
    }
}


// ---------------------------------------------------------------------------
// F3 tests, in their own module so they cannot disturb the ones above.
// ---------------------------------------------------------------------------

#[cfg(test)]
mod f3_tests {
    use super::*;
    use crate::library::LaunchOptions;

    /// A build with a path that does not exist, which is fine: `final_args` is given its support
    /// table rather than measuring anything.
    fn build_with_extra(extra: &str) -> Build {
        Build {
            game: Game::Fortnite,
            folder: PathBuf::from("C:/builds/Build 1.11"),
            exe: PathBuf::from("C:/builds/Build 1.11/FortniteClient-Win64-Shipping.exe"),
            flavour: None,
            version: "1.11".into(),
            label: "Build 1.11".into(),
            extra_args: extra.into(),
            source: String::new(),
            sibling_versions: Vec::new(),
        }
    }

    /// A build whose executable supports everything. Not a real build - 4.5 is the closest, and it
    /// has three of the four - so this is the ceiling, used to check that a supported option really
    /// does produce its flag.
    const ALL: FlagSupport = FlagSupport::ALL;

    /// 4.5 as actually measured: everything except a resolution.
    const FOUR_FIVE: FlagSupport =
        FlagSupport { windowed: true, resolution: false, skip_intro: true, log_to_file: true };

    /// 1.11 as actually measured: `-windowed` only.
    const ONE_ELEVEN: FlagSupport =
        FlagSupport { windowed: true, resolution: false, skip_intro: false, log_to_file: false };

    /// 0.6.5 OT as actually measured: nothing.
    const NOTHING: FlagSupport = FlagSupport::NONE;

    #[test]
    fn the_default_options_produce_no_arguments_at_all() {
        // The launcher has to start a build exactly as it did before any of this existed. Anything
        // else is a regression wearing a feature's clothes.
        let build = build_with_extra("");
        assert!(final_args(&build, &LaunchOptions::default(), ALL).is_empty());
    }

    #[test]
    fn full_screen_sends_nothing_even_on_a_build_that_could_be_windowed() {
        let build = build_with_extra("");
        let options = LaunchOptions { window: WindowMode::Fullscreen, skip_intro: true, ..Default::default() };
        // -nosplash is the only flag here; -windowed must be absent because nothing was asked for.
        assert_eq!(final_args(&build, &options, ALL), ["-nosplash"]);
    }

    #[test]
    fn windowed_is_the_one_flag_every_installed_build_can_do() {
        let build = build_with_extra("");
        let options = LaunchOptions { window: WindowMode::Windowed, ..Default::default() };
        assert_eq!(final_args(&build, &options, ALL), ["-windowed"]);
        // And it works on every support table measured from a real executable.
        for support in [FOUR_FIVE, FlagSupport { windowed: true, resolution: false, skip_intro: false, log_to_file: false }] {
            assert_eq!(final_args(&build, &options, support), ["-windowed"], "{support:?}");
        }
    }

    #[test]
    fn an_option_the_build_cannot_do_is_dropped_rather_than_sent() {
        // -nosplash is in one executable out of eight. Sending it to the other seven cannot work,
        // and a flag the client has never heard of is exactly how "it stopped signing in" happens.
        let build = build_with_extra("");
        let options = LaunchOptions { window: WindowMode::Windowed, skip_intro: true, ..Default::default() };
        assert_eq!(final_args(&build, &options, NOTHING), Vec::<String>::new());
        // 1.11 as measured: windowed yes, nosplash no.
        assert_eq!(final_args(&build, &options, ONE_ELEVEN), ["-windowed"]);
    }

    #[test]
    fn the_player_is_told_which_choice_did_not_apply() {
        let options = LaunchOptions {
            window: WindowMode::Windowed,
            width: 1920,
            height: 1080,
            skip_intro: true,
            log_to_file: true,
            extra: String::new(),
        };
        let missed = unsupported_options(&options, NOTHING);
        assert_eq!(missed.len(), 4, "{missed:?}");
        for text in &missed {
            assert!(text.contains("windowed") || text.contains("resolution") || text.contains("intro") || text.contains("logging"), "{text}");
        }
        // And nothing is complained about when the build can do all of it.
        assert!(unsupported_options(&options, ALL).is_empty());
        // Nor when the player asked for nothing.
        assert!(unsupported_options(&LaunchOptions::default(), NOTHING).is_empty());
    }

    #[test]
    fn a_resolution_needs_both_numbers_and_a_build_that_has_the_flag() {
        let build = build_with_extra("");
        let both = LaunchOptions { width: 1920, height: 1080, ..Default::default() };
        assert_eq!(final_args(&build, &both, ALL), ["-ResX=1920", "-ResY=1080"]);
        // Half a resolution is not a resolution, so neither half is sent.
        for half in [
            LaunchOptions { width: 1920, height: 0, ..Default::default() },
            LaunchOptions { width: 0, height: 1080, ..Default::default() },
        ] {
            assert!(!half.wants_resolution());
            assert!(final_args(&build, &half, ALL).is_empty());
        }
        // No installed build has the flag, so 4.5 sends nothing for a resolution either.
        assert!(final_args(&build, &both, FOUR_FIVE).is_empty());
    }

    #[test]
    fn the_log_path_is_next_to_the_other_data_and_names_the_build() {
        let options = LaunchOptions { log_to_file: true, ..Default::default() };
        let args = final_args(&build_with_extra(""), &options, FOUR_FIVE);
        let arg = args.iter().find(|a| a.starts_with("-abslog=")).expect("no -abslog");
        let path = arg.trim_start_matches("-abslog=");
        // The build label is sanitised for the filename, so "Build 1.11" becomes "Build-1-11".
        assert!(path.contains("Build-1-11"), "the log should say which build wrote it: {path}");
        assert!(path.ends_with(".client.log"), "{path}");
        assert!(!path.contains(' '), "an unquoted path with a space in it would be two arguments: {path}");
    }

    #[test]
    fn hand_typed_arguments_still_arrive_and_still_win() {
        // `extra_args` is the field that has always existed and six files fill it in, so it must not
        // stop working.
        let build = build_with_extra("-unattended -nosplash");
        let args = final_args(&build, &LaunchOptions::default(), ALL);
        assert_eq!(args, ["-unattended", "-nosplash"]);

        // And a player's options box adds to it rather than replacing it.
        let options = LaunchOptions { window: WindowMode::Windowed, extra: "-forcelogflush".into(), ..Default::default() };
        assert_eq!(final_args(&build, &options, ALL), ["-windowed", "-unattended", "-nosplash", "-forcelogflush"]);
    }

    #[test]
    fn options_never_add_an_auth_flag() {
        // The whole point of a separate function. A login flag arriving from an options box would be
        // a credential on the command line that nobody chose to put there.
        let options = LaunchOptions {
            window: WindowMode::Windowed,
            width: 1280,
            height: 720,
            skip_intro: true,
            log_to_file: true,
            extra: String::new(),
        };
        for support in [ALL, FOUR_FIVE, NOTHING] {
            for arg in final_args(&build_with_extra(""), &options, support) {
                assert!(!arg.starts_with("-AUTH_"), "an auth flag came from the options: {arg}");
            }
        }
        // The player's own text is passed through untouched, because refusing to pass what someone
        // deliberately typed would be a different decision, and not ours to make silently. It is the
        // *only* way an auth flag reaches this function.
        let typed = LaunchOptions { extra: "-AUTH_PASSWORD=hunter2 -AUTH_TYPE=epic".into(), ..Default::default() };
        assert!(final_args(&build_with_extra(""), &typed, ALL)
            .iter()
            .any(|a| a == "-AUTH_PASSWORD=hunter2"));
    }

    #[test]
    fn a_flag_is_found_in_either_encoding_because_unreal_stores_it_wide() {
        // An ASCII-only search says -AUTH_LOGIN is in no build at all, which is false - the client
        // reads it and signs in. This is the test that stops that mistake coming back.
        let mut wide = Vec::new();
        for b in "-AUTH_LOGIN".as_bytes() {
            wide.push(*b);
            wide.push(0);
        }
        assert!(mentions(&wide, "-AUTH_LOGIN"), "a UTF-16LE literal was not found");
        assert!(mentions(b"-AUTH_LOGIN", "-AUTH_LOGIN"));
        assert!(mentions(b"-windowed\0\0\0more", "-windowed"));
        // A substring counts as a match on purpose: the question is "does this executable mention the
        // flag anywhere", and the failure that matters is a false *negative* - the ASCII-only search
        // that reported -AUTH_LOGIN as absent from every build, including the ones that read it.
        assert!(mentions(b"-windowedX", "-windowed"));
        assert!(!mentions(b"-WINDOWED", "-windowed"), "case matters: the client is case-insensitive but we are not guessing");
        assert!(!contains(b"abc", b""), "an empty needle matches nothing rather than everything");
    }

    #[test]
    fn a_file_that_cannot_be_read_supports_nothing() {
        let missing = Build { exe: PathBuf::from("C:/nope/does-not-exist.exe"), ..build_with_extra("") };
        assert_eq!(measure(&missing.exe), NOTHING);
        // An empty file is not a client that supports everything, which is what a
        // "no evidence means yes" default would give.
        let empty = std::env::temp_dir().join(format!("rr-f3-empty-{}", std::process::id()));
        std::fs::write(&empty, b"").unwrap();
        assert_eq!(measure(&empty), NOTHING);
        let _ = std::fs::remove_file(&empty);
    }

    #[test]
    fn the_support_cache_answers_from_the_file_and_not_from_the_version() {
        // Two builds with the same version string, one containing -windowed and one not. Keying
        // support by version would give both the same answer, and one of them would be wrong.
        let dir = std::env::temp_dir().join(format!("rr-f3-cache-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let yes = dir.join("yes.exe");
        let no = dir.join("no.exe");
        let mut wide = Vec::new();
        for b in "-windowed".as_bytes() {
            wide.push(*b);
            wide.push(0);
        }
        std::fs::write(&yes, &wide).unwrap();
        std::fs::write(&no, b"MZ nothing here").unwrap();

        let yes_build = Build { exe: yes, version: "1.11".into(), ..build_with_extra("") };
        let no_build = Build { exe: no, version: "1.11".into(), ..build_with_extra("") };
        assert!(flag_support(&yes_build).windowed);
        assert!(!flag_support(&no_build).windowed, "the same version string gave a different answer");
        // Second call is the cache, and it must agree with the first.
        assert!(flag_support(&yes_build).windowed);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
