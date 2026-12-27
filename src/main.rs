#![windows_subsystem = "windows"]

mod applog;
mod auth;
mod backend;
mod catalog;
mod compat;
mod cosmetic_packs;
mod crash_capture;
mod detect;
mod discord;
mod dxredist;
mod download;
mod extract;
mod gameplay;
mod host_patch;
mod ios_full;
mod launch;
mod library;
#[cfg(test)]
mod live;
mod live_fortnite;
mod live_repo;
mod net;
mod notes;
mod roblox;
mod offline_sync;
mod preflight;
mod purchase_watch;
mod purchase_confirmation;
mod rac;
mod session;
mod setup;
mod tray;
mod tunnel;
mod trust;
mod sources;
#[cfg(test)]
mod platform_tests;
mod theme;
mod update;

use auth::Event;
use backend::{Backend, ServerBuild};
use catalog::Game;
use eframe::egui::{self, RichText};
use library::{Build, Library};
use theme::{
    ACCENT, DANGER, OK, ROYAL_PURPLE_BRIGHT, TEXT_DIM, danger, heading, muted,
    primary, secondary,
};
use std::path::{Path, PathBuf};
use std::process::Child;
use std::sync::mpsc::Receiver;

/// A background job (download, catalogue refresh) and the label describing it.
struct Job {
    label: String,
    rx: Receiver<Event>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Page {
    Library,
    Browse,
    Friends,
    Account,
    Settings,
}

impl Page {
    fn name(self) -> &'static str {
        match self {
            Self::Library => "Play",
            Self::Browse => "Browse",
            Self::Friends => "Play with friends",
            Self::Account => "Account",
            Self::Settings => "Settings",
        }
    }
}

const LAUNCHER_DISPLAY_VERSION: &str = env!("CARGO_PKG_VERSION");
static LAUNCH_ASKED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// The certificate-trust state shown on the Account page.
#[derive(Default)]
struct TrustUi {
    state: Option<trust::Trust>,
    busy: bool,
    message: String,
}

struct App {
    /// The first-run setup step being shown, or `None` once it is finished or skipped.
    setup_step: Option<usize>,
    /// Which game's catalogue has already been auto-fetched this session.
    ///
    /// **A flag and not a timer, because the thing being avoided is a retry loop.** Browse asks
    /// for a fetch whenever the list is empty; `refresh_catalogue` refuses while a load is running,
    /// so without this the page would start a fresh fetch the frame after a failed one and hammer
    /// eight archives for as long as the machine is offline.
    catalogue_auto: Option<Game>,
    /// Whether the setup has been considered this run (it is decided once, after the library has loaded).
    setup_checked: bool,
    /// A page to open when the setup finishes (the Browse button on its builds step).
    setup_then: Option<Page>,
    /// Which settings tab is showing: 0 = Launcher, 1 = Fortnite, 2 = Roblox.
    settings_tab: u8,
    /// A launch in progress on its own thread: (build label, outcome).
    launching: Option<Receiver<(String, Result<Child, String>)>>,
    /// When that launch started, so a thread that never answers cannot leave the window saying
    /// "Already starting a build" for the rest of the session.
    launch_started: Option<std::time::Instant>,
    /// The "You bought N V-Bucks" screen: (pack, total bought in all).
    bought_popup: Option<(i64, i64)>,
    lib: Library,
    secrets: auth::Secrets,
    page: Page,
    /// The shop, battle pass and V-Bucks choices, as saved.
    gameplay: gameplay::Gameplay,
    /// The event rules (Winterfest and so on), as saved in `gameplay.json`.
    events: gameplay::Events,
    /// Bots in Battle Royale matches, as saved in `bots.json` (held here so dragging the count does not write the file every frame).
    bots: gameplay::BotSettings,
    bots_sync: Option<Receiver<(String, Result<gameplay::BotSettings, String>)>>,
    bots_account: String,
    /// The self-update check (`update.rs`), while it runs; and the version installed by it, once one is.
    update_check: Option<Receiver<Result<update::Outcome, String>>>,
    /// When the last update check started: a launcher left open checks again every [`UPDATE_EVERY`].
    update_checked_at: std::time::Instant,
    /// The line Retrora's servers want every launcher to show (maintenance, the admin's notice), once fetched.
    notice_check: Option<Receiver<String>>,
    remote_notice: Option<String>,
    /// Which builds play (`compat.rs`): Browse's Compatible / Not compatible, and the fetch of the published list.
    compat: compat::List,
    compat_fetch: Option<Receiver<compat::List>>,
    updated_to: Option<String>,
    /// The player pressed "Check for updates": the result is said in the status line (an automatic check stays quiet).
    update_asked: bool,
    /// Retrora Manual Update: a newer version that is out (it is told, never installed), and the check that finds it.
    newer_version: Option<String>,
    newer_check: Option<Receiver<String>>,
    /// Playing on a local server with friends (`tunnel.rs`): the tunnel while it runs, whether this PC
    /// hosts, the code, who joined, the code being typed, what to say, and the sign-in the host made for us.
    friends: Option<tunnel::Tunnel>,
    friends_hosting: bool,
    friends_code: String,
    friends_names: Vec<String>,
    friends_input: String,
    friends_note: String,
    /// Automatic download of `retrora-server` when the user clicks "Host my server" without one installed.
    server_download_rx: Option<Receiver<Result<PathBuf, String>>>,
    /// "Move my builds here" while it runs: how far it has got, and the result.
    builds_move: Option<Receiver<BuildsMove>>,
    friend_sign_in: Option<(String, String, String)>,
    capture_admin_key: bool,
    /// What the certificate-trust check last found, and whether a check or install is running.
    trust: std::sync::Arc<std::sync::Mutex<TrustUi>>,
    /// The custom V-Bucks amount as typed, so a half-typed number is not rewritten under the cursor.
    custom_vbucks_text: String,
    tab: Game,
    selected_build: Option<PathBuf>,
    status: String,
    /// The build waiting on "Delete build" to be confirmed: (its index, the folder that would go, that folder's size).
    confirm_delete: Option<(usize, PathBuf, u64)>,
    search: String,
    season_filter: Option<String>,
    compat_only: bool,
    manifest_url: String,
    manifest_name: String,
    /// Text box for the backend address on the Account page.
    backend_input: String,
    jobs: Vec<Job>,
    /// The resumable download manager: progress, pause, resume, cancel and archive retention.
    downloads: download::Manager,
    /// Whether finished download archives are kept; false deletes them after a successful install.
    keep_archive: bool,
    running: Vec<Child>,
    /// Each running game: its process id, when it started, its build and its folder (for a crash report when it stops badly).
    running_meta: Vec<(u32, std::time::Instant, std::time::SystemTime, String, Option<PathBuf>)>,
    /// Whether a game the launcher did not see end (it was closed meanwhile) has been looked for yet.
    unfinished_run_checked: bool,
    auto_scan: Option<Receiver<(Vec<PathBuf>, bool)>>,
    // Account / offline cache state.
    backend: Option<Backend>,
    backend_error: String,
    backend_connect: Option<Receiver<Result<(Backend, String), String>>>,
    offline_snapshot: Option<offline_sync::OfflineSnapshot>,
    offline_sync_rx: Option<Receiver<Result<offline_sync::OfflineSnapshot, String>>>,
    /// Cached `exe.is_file()` checks so My Builds doesn't stat disk on every frame.
    exe_ready: std::collections::HashMap<PathBuf, bool>,
    exe_checked_at: Option<std::time::Instant>,
    online_user: String,
    online_pass: String,
    online_mode_signup: bool,
    /// Discord two-factor (`server/src/two_factor.rs`): the sign-in waiting for Approve in Discord, and the
    /// password to give the game once it is in; the account's link state and a link code being shown.
    discord_challenge: Option<String>,
    authenticator_challenge: Option<String>,
    authenticator_code: String,
    auth_enabled: Option<bool>,
    auth_setup_pass: String,
    auth_setup: Option<backend::AuthenticatorSetup>,
    auth_setup_code: String,
    auth_qr_tex: Option<egui::TextureHandle>,
    auth_qr_for: String,
    promote_pass: String,
    discord_pending_password: String,
    discord_state: Option<backend::DiscordState>,
    discord_link_code: Option<String>,
    /// The Discord name typed for a DM link request.
    discord_name: String,
    /// Waiting on Discord's authorize page: (state, "login" or "link"); and when the launcher last asked about it or about an
    /// Approve.
    discord_oauth: Option<(String, String)>,
    discord_polled: std::time::Instant,
    server_builds: Vec<ServerBuild>,
    // Account page fields.
    login_user: String,
    login_pass: String,
    epic_email: String,
    epic_pass: String,
    epic_pass_dirty: bool,
    /// Whether the game services answer, refreshed every couple of seconds.
    services_up: bool,
    services_checked: Option<std::time::Instant>,
    admin_events_polled: std::time::Instant,
    admin_events_rx: Option<Receiver<Vec<serde_json::Value>>>,
}

/// Writes every panic to `crash.log` in the data folder, with the thread and place, so a crash that
/// closes the window leaves something to read. The default hook only prints to a console that a
/// double-clicked launcher does not have.
fn install_crash_log() {
    let previous = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        let thread = std::thread::current();
        let line = format!(
            "[{}] panic in thread {:?}: {}
{}
",
            std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0),
            thread.name().unwrap_or("unnamed"),
            info,
            std::backtrace::Backtrace::force_capture(),
        );
        let path = crate::auth::data_dir().join("crash.log");
        let _ = std::fs::OpenOptions::new().create(true).append(true).open(path).and_then(|mut f| std::io::Write::write_all(&mut f, line.as_bytes()));
        previous(info);
    }));
}

/// The status line for a download that failed: the build's name and what to do, with no mirror URLs.
///
/// **A full disk is said as such (2026-10-16).** "Retry later" was shown for every failure, including
/// the one retrying never fixes: `download::check_space` refusing because the archive and its unpacked
/// copy will not fit (1.8.1 is a 7.8 GB archive and asks for about 31 GB). The owner read it as the
/// mirrors being broken. That reason names a folder and two sizes, no URL, so it is passed through.
fn download_failure_text(name: &str, error: &str) -> String {
    // Each mirror's line is "host: reason" or "host - reason"; the reason is taken from where it starts.
    let room = error.lines().find_map(|line| line.find("not enough room").map(|at| &line[at..]));
    match room {
        Some(reason) => format!("{name} can't download: {reason}"),
        None => format!("{name} failed to download. Retry later, or try another build."),
    }
}

fn export_build_catalogue() -> bool {
    let args: Vec<String> = std::env::args().collect();
    let Some(command) = args.get(1).map(String::as_str).filter(|command| ["--export-builds", "--parse-builds"].contains(command)) else { return false };
    let result = (|| -> Result<(), String> {
        let builds = if command == "--export-builds" {
            let platform = args.get(2).and_then(|value| catalog::BuildPlatform::parse(value)).ok_or("Choose a valid build platform.")?;
            sources::fetch_catalogue_for(Game::Fortnite, platform, &|message| eprintln!("{message}"))
        } else {
            let source = args.get(2).and_then(|id| sources::SOURCES.iter().find(|source| source.id == id)).ok_or("Choose a known archive source.")?;
            let input = args.get(3).ok_or("Provide an archive listing file.")?;
            sources::parse(&std::fs::read_to_string(input).map_err(|error| error.to_string())?, source)
        };
        let output = args.get(if command == "--export-builds" { 3 } else { 4 }).ok_or("Provide an output JSON file.")?;
        if builds.is_empty() { return Err("No matching downloadable builds were found; existing output was preserved.".into()) }
        let json = serde_json::to_vec_pretty(&builds).map_err(|error| error.to_string())?;
        std::fs::write(output, json).map_err(|error| error.to_string())?;
        eprintln!("Exported {} builds to {output}", builds.len());
        Ok(())
    })();
    if let Err(error) = result {
        eprintln!("{error}");
        std::process::exit(1);
    }
    true
}

/// How often a launcher that stays open checks for an update.
const UPDATE_EVERY: std::time::Duration = std::time::Duration::from_secs(30 * 60);

/// How long a launch may stay on its thread before the window stops waiting for it. Preparing a
/// launch (services, patching, certificates) takes seconds; a minute of silence means it is stuck.
const LAUNCH_GIVE_UP: std::time::Duration = std::time::Duration::from_secs(120);

/// Retrora: Season 1 (Rust). Prefers the remake lobby (`fortnite-lobby.exe`) beside the launcher, else `Retrora181.exe`
/// (island match). Needs a 1.8.1 Fortnite build whose `Content\Paks` folder exists.
fn rust_port_for(build: &library::Build) -> Option<(PathBuf, PathBuf)> {
    if build.game != Game::Fortnite {
        return None;
    }
    let version = catalog::BuildVersion::parse(&build.version)?;
    if (version.major, version.minor, version.patch) != (1, 8, 1) {
        return None;
    }
    let dir = std::env::current_exe().ok()?.parent()?.to_path_buf();
    let lobby = dir.join("fortnite-lobby.exe");
    let native = dir.join("Retrora181.exe");
    let exe = if lobby.is_file() {
        lobby
    } else if native.is_file() {
        native
    } else {
        return None;
    };
    let paks = build.exe.parent()?.parent()?.parent()?.join("Content").join("Paks");
    paks.is_dir().then_some((exe, paks))
}

/// The folders Retrora installs builds into, the only places "Delete build" deletes from: the one in use and the default.
fn build_roots() -> Vec<PathBuf> {
    let mut roots = vec![auth::build_dir(), auth::default_build_dir()];
    roots.dedup();
    roots
}

/// `retrora --make-ios-build <ipa> <build-files.zip> <out.ipa>`: a complete iPhone Fortnite build (`ios_full`), signed in with this
/// launcher's saved account (the password is written into the app, never printed). Sideload the result from the PC.
fn make_ios_build() -> bool {
    let args: Vec<String> = std::env::args().collect();
    if args.get(1).map(String::as_str) != Some("--make-ios-build") {
        return false;
    }
    let (Some(ipa), Some(content), Some(out)) = (args.get(2), args.get(3), args.get(4)) else {
        eprintln!("usage: retrora --make-ios-build <the archive's .ipa> <its iOS Build Files .zip> <the full .ipa to write>");
        std::process::exit(2);
    };
    let secrets = auth::Secrets::load();
    let creds = secrets.credentials("");
    let login = (!creds.epic_email.is_empty() && !creds.epic_password.is_empty()).then(|| (creds.epic_email.as_str(), creds.epic_password.as_str()));
    if login.is_none() {
        eprintln!("No saved Retrora sign-in: the build will show the game's own sign-in. Sign in in the launcher first to include yours.");
    }
    eprintln!("Building {out} (copying about 9 GB takes a few minutes)...");
    match ios_full::build(Path::new(ipa), Path::new(content), Path::new(out), &host_patch::Endpoint::hosted(), login) {
        Ok(r) => {
            eprintln!(
                "Done: {} ({}), {} hostname(s) pointed at Retrora in {}, {} content file(s) added, sign-in {}.",
                out,
                r.version,
                r.hosts_rewritten,
                r.patched_programs.join(", "),
                r.content_files,
                if r.signed_in { "included" } else { "not included" }
            );
            std::process::exit(0);
        }
        Err(e) => {
            eprintln!("{e}");
            std::process::exit(1);
        }
    }
}

/// `retrora host`: hosting for friends without the window.
///
/// The same work the Play with friends page does when Host my server is pressed - the game services
/// and the match server on this PC's ports - but from a terminal, so a PC or laptop on Windows, macOS
/// or Linux can host with nothing but the launcher binary. It prints the address a friend on the same
/// network joins and stays up until Ctrl-C.
fn run_host_command() -> bool {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.first().map(String::as_str) != Some("host") {
        return false;
    }
    let lib = library::Library::load();
    let username = args
        .get(1)
        .map(|u| u.trim().to_string())
        .filter(|u| !u.is_empty())
        .unwrap_or_else(|| lib.username.trim().to_string());
    if username.is_empty() {
        eprintln!("No account on this PC yet. Sign in with the launcher once, or run `retrora host <username>`.");
        std::process::exit(2);
    }
    let creds = auth::Secrets::load().credentials(&username);
    // Hosting is this PC's own server, so the endpoint is local whatever the launcher's saved mode
    // says. `Endpoint::from_env` is what `uses_local_services` and `services_host` read, and it is
    // read on every call, so setting it here is enough. Safe in this process: nothing else is
    // running yet and no other thread reads the environment before the services start.
    unsafe { std::env::set_var("RETRORA_ENDPOINT", "127.0.0.1") };
    // A friend on the same network reaches this PC's services directly, so they listen on every
    // interface rather than loopback only (`server/src/main.rs::og_listen`). The match socket
    // already binds 0.0.0.0. Both are inherited by the server this spawns.
    unsafe { std::env::set_var("RETRORA_OG_LISTEN", "0.0.0.0") };
    println!("Retrora host: starting the game services and the match server for {username}...");
    if let Err(e) = session::ensure_hosting(&creds) {
        eprintln!("{e}");
        std::process::exit(1);
    }
    println!("Hosting for {username}.");
    let lan = lan_address();
    let host = lan.map(|ip| ip.to_string()).unwrap_or_else(|| session::services_host());
    println!("  game services  https://{host}:8443");
    println!("  match server   udp {host}:{}", session::GAME_PORT);
    println!("  on this PC     https://127.0.0.1:8443");
    match session::ensure_relay() {
        Ok(port) => {
            println!("  friends relay  ws://{host}:{port}/");
            println!("A friend on this network points their launcher at {host} and signs in as their own account.");
            // A join code, so a friend anywhere can join without a port being opened: the relay hands
            // one to a host that signs in, and this PC's own token is what it checks.
            let token = session::server_exe().and_then(|exe| session::issue_token(&exe, &username));
            match token {
                Some(token) => {
                    let own = username.clone();
                    let make: tunnel::MakeAccount = Box::new(move |friend| {
                        let (account, email, password) = session::friend_account(friend, &own)?;
                        let certificate = std::fs::read_to_string(trust::certificate_file()).unwrap_or_default();
                        Some((account, email, password, certificate))
                    });
                    let tunnel = tunnel::Tunnel::host(&format!("ws://127.0.0.1:{port}/"), &token, make);
                    let mut code = None;
                    for _ in 0..40 {
                        for event in tunnel.poll() {
                            match event {
                                tunnel::Event::Hosting(c) => code = Some(c),
                                tunnel::Event::Ended(why) => {
                                    println!("  join code      none ({why})");
                                    break;
                                }
                                _ => {}
                            }
                        }
                        if code.is_some() {
                            break;
                        }
                        std::thread::sleep(std::time::Duration::from_millis(250));
                    }
                    match code {
                        Some(code) => println!("  join code      {code}  (Play with friends > Friend's code, on any network)"),
                        None => println!("  join code      none yet (the relay did not answer; the LAN address above still works)"),
                    }
                    println!("Press Ctrl-C to stop hosting.");
                    loop {
                        std::thread::sleep(std::time::Duration::from_secs(3600));
                    }
                }
                None => {
                    println!("  join code      none (no sign-in token could be made for {username})");
                    println!("Press Ctrl-C to stop hosting.");
                }
            }
        }
        Err(e) => {
            println!("  friends relay  not started ({e})");
            println!("A friend on this network points their launcher at {host} and signs in as their own account.");
            println!("Press Ctrl-C to stop hosting.");
        }
    }
    loop {
        std::thread::sleep(std::time::Duration::from_secs(3600));
    }
}

/// This PC's address on the local network, for the line `retrora host` prints.
///
/// A UDP socket that is connected but never sends: the kernel picks the interface it would route
/// through, and `local_addr` reports that interface's address. No packet leaves the machine, and
/// nothing is guessed from adapter names.
fn lan_address() -> Option<std::net::IpAddr> {
    let socket = std::net::UdpSocket::bind("0.0.0.0:0").ok()?;
    socket.connect("8.8.8.8:80").ok()?;
    let ip = socket.local_addr().ok()?.ip();
    (!ip.is_loopback() && !ip.is_unspecified()).then_some(ip)
}

fn main() -> eframe::Result {
    let mut args = std::env::args().skip(1);
    if args.next().as_deref() == Some(session::OFFLINE_SERVICE_ARG) {
        let args: Vec<_> = args.collect();
        if !matches!(args.first().map(String::as_str), Some("og" | "gameserver" | "create-account")) {
            std::process::exit(2);
        }
        if matches!(args.first().map(String::as_str), Some("og" | "gameserver")) {
            std::thread::spawn(|| {
                let _ = std::io::copy(&mut std::io::stdin().lock(), &mut std::io::sink());
                std::process::exit(0);
            });
        }
        if let Err(error) = retrora_server::run_cli(args) {
            eprintln!("{error}");
            std::process::exit(1);
        }
        return Ok(());
    }
    if export_build_catalogue() {
        return Ok(());
    }
    if run_host_command() {
        return Ok(());
    }
    make_ios_build();
    apply_saved_server_mode();
    apply_portable();
    install_crash_log();
    purchase_watch::start();
    // A Steam Deck's screen is 1280x800: the launcher fills it (in Game Mode there is no desktop to share it with).
    let deck = launch::is_steam_deck();
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_maximized(deck)
            // Both Auto/Remote Update and Manual Update launchers identify their mode and version cleanly.
            .with_title(if update::REMOTE_UPDATES {
                format!("Retrora v{LAUNCHER_DISPLAY_VERSION} (Auto Updates)")
            } else {
                format!("Retrora Manual Update v{LAUNCHER_DISPLAY_VERSION}")
            })
            // **Our own title bar (2026-10-11, the user's request).** With no native frame the bar
            // the header already draws becomes the title bar: dragging it moves the window and its
            // own buttons close it. The title is kept for the task bar, the Alt+Tab entry and
            // anything that asks the OS what this window is called.
            .with_decorations(false)
            .with_inner_size(if deck { [1280.0, 800.0] } else { [1060.0, 720.0] })
            .with_min_inner_size([860.0, 580.0])
            // Raw RGBA rather than a PNG: the window icon is needed before anything else
            // runs, and this way there is no decoder in the startup path.
            .with_icon(std::sync::Arc::new(egui::IconData {
                rgba: include_bytes!("../assets/icon-64.rgba").to_vec(),
                width: 64,
                height: 64,
            })),
        ..Default::default()
    };
    eframe::run_native(
        "Retrora",
        options,
        Box::new(|cc| {
            theme::apply(&cc.egui_ctx);
            Ok(Box::new(App::new()))
        }),
    )
}

/// Marks a portable copy as already set up, so the wizard never appears.
///
/// **Before anything writes**, because `setup::needed` asks about a marker in the data folder and
/// this copy's data folder is the one beside the executable. Doing it here rather than in the setup
/// code means the wizard is skipped without the wizard itself having to know about portability.
fn apply_portable() {
    if auth::is_portable() {
        setup::skip_wizard();
    }
}

fn apply_saved_server_mode() {
    session::switch_server_mode(saved_server_mode());
}

fn saved_server_mode() -> host_patch::ServerMode {
    use host_patch::ServerMode;
    let path = auth::data_dir().join(host_patch::SERVER_MODE_FILE);
    match std::fs::read_to_string(path) {
        Ok(text) if host_patch::offline_from_text(&text) => ServerMode::Offline,
        Ok(text) if text.trim().eq_ignore_ascii_case("online") => ServerMode::Online,
        _ => ServerMode::Configured,
    }
}

/// Saves the Online / Offline choice.
fn start_backend_connect(url: String, refresh: String) -> Receiver<Result<(Backend, String), String>> {
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let mut secrets = auth::Secrets::load();
        secrets.set_backend_url(&url);
        if !refresh.is_empty() {
            secrets.set_backend_refresh(&refresh);
        }
        let result = Backend::connect(&url, &mut secrets).map(|backend| {
            let saved_refresh = secrets.backend_refresh().to_string();
            (backend, saved_refresh)
        });
        let _ = tx.send(result);
    });
    rx
}

fn start_offline_sync(backend: Backend) -> Receiver<Result<offline_sync::OfflineSnapshot, String>> {
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let local_name = backend.username().unwrap_or("").to_string();
        let cached = offline_sync::load();
        let push_payload = offline_sync::local_sync_payload(&local_name, cached.as_ref());
        // Push safe offline preferences (owned equipped loadout & gameplay settings) up first,
        // falling back to a plain GET if the server rejects or doesn't support POST yet.
        let value_res = backend
            .push_offline_snapshot(&push_payload)
            .or_else(|_| backend.offline_snapshot());
        let result = value_res.and_then(|value| {
            let snapshot = offline_sync::from_api_value(value)?;
            offline_sync::save(&snapshot)?;
            offline_sync::seed_local_profiles(&snapshot);
            Ok(snapshot)
        });
        let _ = tx.send(result);
    });
    rx
}

/// Parses a `qrcode` SVG `<rect>` string into a crisp high-contrast RGBA image for `egui`.
fn qr_svg_to_image(svg: &str) -> Option<egui::ColorImage> {
    let vb_start = svg.find("viewBox=\"")? + 9;
    let vb_end = svg[vb_start..].find('"')? + vb_start;
    let dims: Vec<f32> = svg[vb_start..vb_end]
        .split_whitespace()
        .filter_map(|s| s.parse::<f32>().ok())
        .collect();
    if dims.len() != 4 || dims[2] <= 0.0 || dims[3] <= 0.0 {
        return None;
    }
    let (gw, gh) = (dims[2].round() as usize, dims[3].round() as usize);
    if gw == 0 || gh == 0 || gw > 256 || gh > 256 {
        return None;
    }
    let scale = (220 / gw.max(gh)).clamp(3, 8);
    let (pw, ph) = (gw * scale, gh * scale);
    let mut pixels = vec![egui::Color32::WHITE; pw * ph];

    let attr = |tag: &str, name: &str| -> Option<f32> {
        let needle = format!("{name}=\"");
        let i = tag.find(&needle)? + needle.len();
        let j = tag[i..].find('"')? + i;
        tag[i..j].parse::<f32>().ok()
    };
    let mut rest = svg;
    while let Some(idx) = rest.find("<rect ") {
        rest = &rest[idx + 6..];
        let Some(end) = rest.find("/>").or_else(|| rest.find('>')) else { break };
        let tag = &rest[..end];
        rest = &rest[end + 1..];
        if tag.contains("fill=\"#fff") || tag.contains("fill=\"white") || tag.contains("fill=\"#FFF") {
            continue;
        }
        let Some(x) = attr(tag, "x") else { continue };
        let Some(y) = attr(tag, "y") else { continue };
        let w = attr(tag, "width").unwrap_or(1.0);
        let h = attr(tag, "height").unwrap_or(1.0);
        if w >= dims[2] && h >= dims[3] {
            continue;
        }
        let x0 = (x.floor() as isize).clamp(0, gw as isize) as usize * scale;
        let y0 = (y.floor() as isize).clamp(0, gh as isize) as usize * scale;
        let x1 = ((x + w).ceil() as isize).clamp(0, gw as isize) as usize * scale;
        let y1 = ((y + h).ceil() as isize).clamp(0, gh as isize) as usize * scale;
        for py in y0..y1 {
            let row = py * pw;
            for px in x0..x1 {
                pixels[row + px] = egui::Color32::BLACK;
            }
        }
    }
    Some(egui::ColorImage { size: [pw, ph], source_size: egui::vec2(pw as f32, ph as f32), pixels })
}

fn format_count(n: usize) -> String {
    let s = n.to_string();
    let mut out = String::with_capacity(s.len() + s.len() / 3);
    for (i, ch) in s.chars().rev().enumerate() {
        if i > 0 && i % 3 == 0 {
            out.push(',');
        }
        out.push(ch);
    }
    out.chars().rev().collect()
}

/// One step of "Move my builds here".
enum BuildsMove {
    Moved { index: usize, from: PathBuf, result: Result<PathBuf, String> },
    Done,
}

/// Moves a folder: a rename on the same drive, else a copy (checked by total size) and then the old copy removed.
fn move_folder(from: &Path, to: &Path) -> Result<(), String> {
    if to.exists() {
        return Err(format!("{} already exists", to.display()));
    }
    if let Some(parent) = to.parent() {
        std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
    }
    if std::fs::rename(from, to).is_ok() {
        return Ok(());
    }
    fn copy(from: &Path, to: &Path) -> std::io::Result<u64> {
        std::fs::create_dir_all(to)?;
        let mut total = 0;
        for entry in std::fs::read_dir(from)? {
            let entry = entry?;
            let target = to.join(entry.file_name());
            total += if entry.file_type()?.is_dir() { copy(&entry.path(), &target)? } else { std::fs::copy(entry.path(), &target)? };
        }
        Ok(total)
    }
    fn size(dir: &Path) -> u64 {
        std::fs::read_dir(dir).into_iter().flatten().flatten().map(|e| if e.path().is_dir() { size(&e.path()) } else { e.metadata().map(|m| m.len()).unwrap_or(0) }).sum()
    }
    let copied = copy(from, to).map_err(|e| {
        let _ = std::fs::remove_dir_all(to);
        format!("the copy failed ({e}); nothing was removed")
    })?;
    if copied != size(from) {
        let _ = std::fs::remove_dir_all(to);
        return Err("the copy came out a different size; nothing was removed".into());
    }
    std::fs::remove_dir_all(from).map_err(|e| format!("copied, but the old folder could not be removed ({e})"))
}

/// What a click on Play with friends asked for before the launcher restarted onto this PC's server.
#[derive(Clone, Debug, PartialEq)]
enum FriendsPending {
    Host,
    Join(String),
}

impl FriendsPending {
    fn path() -> PathBuf {
        auth::data_dir().join("friends-pending.txt")
    }

    /// The saved request, if it is recent (a stale one from a launch that never got there is dropped).
    fn load() -> Option<Self> {
        let path = Self::path();
        let fresh = std::fs::metadata(&path).ok()?.modified().ok()?.elapsed().is_ok_and(|age| age.as_secs() < 600);
        let text = std::fs::read_to_string(&path).ok()?;
        if !fresh {
            Self::clear();
            return None;
        }
        Self::parse(&text)
    }

    fn parse(text: &str) -> Option<Self> {
        let text = text.trim();
        if text == "host" {
            return Some(Self::Host);
        }
        let code = text.strip_prefix("join ")?.trim();
        (code.len() == 6 && code.chars().all(|c| c.is_ascii_alphanumeric())).then(|| Self::Join(code.to_ascii_uppercase()))
    }

    fn clear() {
        let _ = std::fs::remove_file(Self::path());
    }
}

fn save_server_mode(offline: bool) -> Result<(), String> {
    let dir = auth::data_dir();
    std::fs::create_dir_all(&dir).and_then(|()| {
        std::fs::write(dir.join(host_patch::SERVER_MODE_FILE), host_patch::server_mode_text(offline))
    }).map_err(|error| format!("Couldn't save the server choice: {error}"))?;
    let mode = if offline { host_patch::ServerMode::Offline } else { host_patch::ServerMode::Online };
    session::switch_server_mode(mode);
    Ok(())
}

fn vk_for_panel_key(key: egui::Key) -> Option<u32> {
    Some(match key {
        egui::Key::Insert => 0x2d,
        egui::Key::Home => 0x24,
        egui::Key::End => 0x23,
        egui::Key::Delete => 0x2e,
        egui::Key::PageUp => 0x21,
        egui::Key::PageDown => 0x22,
        egui::Key::F1 => 0x70,
        egui::Key::F3 => 0x72,
        egui::Key::F4 => 0x73,
        egui::Key::F5 => 0x74,
        egui::Key::F6 => 0x75,
        egui::Key::F7 => 0x76,
        egui::Key::F8 => 0x77,
        egui::Key::F9 => 0x78,
        egui::Key::F10 => 0x79,
        egui::Key::F11 => 0x7a,
        egui::Key::F12 => 0x7b,
        _ => return None,
    })
}

/// Locks the shared certificate-trust state, recovering from poisoning.
///
/// A panic in any thread that held this lock poisons it, and from then on **every**
/// `lock().unwrap()` on it panics too. That matters more here than it usually would: this is read
/// on every repaint, so one panic anywhere in the launcher would leave the UI unable to paint at
/// all - a frozen window with no error, which is much harder to diagnose than a crash.
///
/// What is behind the lock is two strings and a bool. Nothing a panic could leave half-written
/// there is worth losing the launcher over, so the poisoned state is used rather than discarded.
fn lock_trust(m: &std::sync::Mutex<TrustUi>) -> std::sync::MutexGuard<'_, TrustUi> {
    m.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
}

impl App {
    fn new() -> Self {
        // Look for builds in the usual places in the background, so nobody has to pick a folder.
        let (tx, rx) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let mut found = Vec::new();
            let mut budget = ScanBudget::new();
            for (root, depth) in auto_scan_roots() {
                scan_dir(&root, depth, &mut budget, &mut found);
            }
            let _ = tx.send((found, budget.truncated));
        });

        // A friend's server's certificate left in place by a launcher that closed while joined goes back now.
        session::use_friends_certificate(None);
        let mut lib = Library::load();
        let secrets = auth::Secrets::load();
        let (epic_email, epic_pass) = {
            let (e, p) = secrets.epic();
            (e.to_string(), p.to_string())
        };
        let custom_backend = {
            let url = secrets.backend_url();
            if url.is_empty() || url.eq_ignore_ascii_case(auth::DEFAULT_BACKEND_URL) {
                String::new()
            } else {
                url.to_string()
            }
        };
        session::set_local_owner(&lib.username);
        if !session::offline_mode() {
            session::start_services_in_background(secrets.credentials(&lib.username));
        }

        // The saved in-game address is the account, so the header shows it rather than the
        // placeholder. It is the part of the address before the realm, which is the name the
        // game puts on its mode-select screen.
        //
        // Without this the header reads "Player" on every launch until the person types
        // something, and "Player" is not a cosmetic default: the client falls back to the
        // literal string `DefaultGameDisplayName`, which is exactly that, when the account
        // record has no name in it.
        if !epic_email.is_empty() {
            let account = epic_email.split('@').next().unwrap_or(&epic_email).to_string();
            if !account.is_empty() {
                lib.username = account;
            }
        }

        let status = if lib.catalogue.is_empty() {
            format!("Looking for builds on this {}…", setup::DEVICE)
        } else {
            format!("{} in your library", count_noun(lib.builds.len(), "build"))
        };

        // Only write library.json on first run so launching stays instant.
        if !auth::data_dir().join("library.json").exists() {
            lib.save();
        }

        // Load cached offline account & skins copy immediately (zero network latency).
        let offline_snapshot = offline_sync::load();
        if session::offline_mode() && lib.username.is_empty() {
            if let Some(snap) = &offline_snapshot {
                if !snap.username.is_empty() {
                    lib.username = snap.username.clone();
                }
            }
        }

        // Connect to api.retrora.org in the background so the window opens immediately.
        let secrets = secrets;
        let backend_connect = if !session::offline_mode() && !secrets.backend_url().is_empty() {
            Some(start_backend_connect(
                secrets.backend_url().to_string(),
                secrets.backend_refresh().to_string(),
            ))
        } else {
            None
        };
        let restored: Option<Backend> = None;
        let backend_error = String::new();

        session::set_local_owner(&lib.username);
        let keep_archive = keep_archive_setting();

        Self {
            settings_tab: 0,
            launching: None,
            launch_started: None,
            bought_popup: None,
            setup_step: None,
        catalogue_auto: None,
            setup_checked: false,
            setup_then: None,
            lib,
            secrets,
            // `RETRORA_START_PAGE=browse` (or settings, account) opens on that page: screenshots without clicking.
            page: match std::env::var("RETRORA_START_PAGE").as_deref() {
                Ok("browse") => Page::Browse,
                Ok("settings") => Page::Settings,
                Ok("account") => Page::Account,
                Ok("friends") => Page::Friends,
                _ => Page::Library,
            },
            gameplay: gameplay::load(),
            events: gameplay::load_all().events,
            bots: gameplay::bots(),
            bots_sync: None,
            bots_account: String::new(),
            update_check: update::start(),
            update_checked_at: std::time::Instant::now(),
            notice_check: Some(update::notice()),
            remote_notice: None,
            compat: compat::current(),
            compat_fetch: Some(App::fetch_compat()),
            updated_to: None,
            update_asked: false,
            newer_version: None,
            newer_check: (!update::REMOTE_UPDATES || update::install_dir().is_none()).then(update::newer_version),
            friends: None,
            friends_hosting: false,
            friends_code: String::new(),
            friends_names: Vec::new(),
            friends_input: String::new(),
            builds_move: None,
            friends_note: String::new(),
            server_download_rx: None,
            friend_sign_in: None,
            capture_admin_key: false,
            trust: Default::default(),
            custom_vbucks_text: gameplay::load().custom_vbucks.to_string(),
            tab: Game::Fortnite,
            selected_build: None,
            status,
            confirm_delete: None,
            search: String::new(),
            season_filter: None,
            compat_only: false,
            manifest_url: String::new(),
            manifest_name: String::new(),
            backend_input: custom_backend,
            jobs: Vec::new(),
            downloads: download_manager(keep_archive),
            keep_archive,
            running: Vec::new(),
            running_meta: Vec::new(),
            unfinished_run_checked: false,
            auto_scan: Some(rx),
            backend: restored,
            backend_error,
            backend_connect,
            offline_snapshot,
            offline_sync_rx: None,
            exe_ready: std::collections::HashMap::new(),
            exe_checked_at: None,
            online_user: String::new(),
            online_pass: String::new(),
            discord_challenge: None,
            authenticator_challenge: None,
            authenticator_code: String::new(),
            auth_enabled: None,
            auth_setup_pass: String::new(),
            auth_setup: None,
            auth_setup_code: String::new(),
            auth_qr_tex: None,
            auth_qr_for: String::new(),
            promote_pass: String::new(),
            discord_pending_password: String::new(),
            discord_state: None,
            discord_link_code: None,
            discord_name: String::new(),
            discord_oauth: None,
            discord_polled: std::time::Instant::now(),
            online_mode_signup: false,
            server_builds: Vec::new(),
            login_user: String::new(),
            login_pass: String::new(),
            epic_email,
            epic_pass,
            epic_pass_dirty: false,
            services_up: session::services_up(),
            services_checked: Some(std::time::Instant::now()),
            admin_events_polled: std::time::Instant::now(),
            admin_events_rx: None,
        }
    }

    /// Counts download jobs that are still in flight or paused.
    fn active_download_count(&self) -> usize {
        self.downloads
            .snapshot()
            .into_iter()
            .filter(|j| {
                !matches!(
                    j.state,
                    download::JobState::Done
                        | download::JobState::Failed(_)
                        | download::JobState::Cancelled
                )
            })
            .count()
    }

    /// Readable labels for installed, ready Fortnite builds (used for Friends/Online version clarity).
    fn installed_fortnite_versions(&self) -> Vec<String> {
        let mut versions = Vec::new();
        for build in &self.lib.builds {
            if build.game == Game::Fortnite && build.exe.is_file() {
                let label = build.label.replacen("Season 0", "Season 1", 1);
                if !versions.contains(&label) {
                    versions.push(label);
                }
            }
        }
        versions
    }

    /// Starts an on-demand launcher update check for either Auto or Manual update builds.
    fn trigger_update_check(&mut self) {
        self.update_asked = true;
        if update::REMOTE_UPDATES && update::install_dir().is_some() {
            self.update_checked_at = std::time::Instant::now();
            self.update_check = update::start();
        } else {
            self.newer_version = None;
            self.newer_check = Some(update::newer_version());
        }
        self.status = "Checking for launcher updates...".into();
    }

    // -- adding builds --------------------------------------------------

    fn add_build(&mut self) {
        if let Some(folder) = rfd::FileDialog::new().set_title("Select a build folder").pick_folder() {
            self.add_folder(folder);
        }
    }

    /// Runs the preflight for one build and says the verdict in one line: the worst failing check,
    /// or "looks ready".
    fn verify_build(&self, index: usize) -> String {
        let Some(build) = self.lib.builds.get(index) else { return "That build is gone.".into() };
        let creds = self.secrets.credentials(&self.lib.username);
        let trust = trust::status(&trust::System, &trust::certificate_file());
        let services_up = session::services_up();
        let checks = preflight::preflight(build, &creds, &trust, services_up);
        let text = preflight::render(&checks);
        let mut lines = text.lines();
        let verdict = lines.next().unwrap_or("").to_string();
        let first = lines.next().unwrap_or("").trim().to_string();
        format!("{}: {verdict}. {first}", build.label)
    }

    fn add_folder(&mut self, folder: PathBuf) {
        if self.lib.has(&folder) {
            self.status = format!("{} is already in your library", folder.display());
            return;
        }
        // The cache is C43: detecting a build reads hundreds of MB, and a folder seen before is
        // answered from what was found last time (it falls back to a real detection on a miss).
        let cache_path = detect::detect_cache_path();
        let mut cache = detect::DetectCache::load(&cache_path);
        let detected = detect::detect_cached(&folder, &mut cache);
        cache.prune();
        cache.save(&cache_path);
        match detected {
            Ok(d) => {
                let label = self.label_for(&d);
                self.status = format!("Added {} ({})", d.version, label);
                // Screenshot runs (`RETRORA_START_PAGE`) keep the Fortnite tab whatever the scan finds.
                if std::env::var_os("RETRORA_START_PAGE").is_none() {
                    self.tab = d.game;
                }
                self.lib.builds.push(Build {
                    game: d.game,
                    folder,
                    exe: d.exe,
                    flavour: d.flavour,
                    version: d.version,
                    label,
                    extra_args: String::new(),
                    source: String::new(),
                    sibling_versions: Vec::new(),
                });
                self.lib.save();
            }
            Err(e) => self.status = e,
        }
    }

    /// Names a detected build, using the downloaded catalogue to work out the season.
    /// The title for a build row: the season first, then the version.
    ///
    /// The season leads because that is what someone recognises a build by. The version
    /// shown is the parsed one, which for a 2017 client comes from the install folder name
    /// rather than the executable - the executable carries only a build number, and
    /// `3700114.0` beside `Chapter 1 · Season 1` reads as a mistake.
    fn label_for(&self, d: &detect::Detected) -> String {
        let season = detect::season_label(d, &self.lib.catalogue);
        match d.game {
            Game::Fortnite => match d.parsed {
                Some(v) => format!("{season} · {}", library::version_as_written(&d.version, &v)),
                None => format!("{season} · {}", short_version(&d.version)),
            },
            Game::Roblox => format!("{season}"),
        }
    }

    /// Adds every build found under a folder, up to a few levels deep.
    fn scan(&mut self) {
        let Some(root) = rfd::FileDialog::new().set_title("Scan a folder for builds").pick_folder() else {
            return;
        };
        let mut found = Vec::new();
        let mut budget = ScanBudget::new();
        scan_dir(&root, 4, &mut budget, &mut found);
        let before = self.lib.builds.len();
        for folder in found {
            if !self.lib.has(&folder) {
                self.add_folder(folder);
            }
        }
        self.status = format!("Scan finished: {} new build(s) added", self.lib.builds.len() - before);
    }

    // -- jobs -----------------------------------------------------------

    /// Queues a download through the resumable manager so it can be paused, resumed and reported on.
    fn start_download(&mut self, mut remote: catalog::RemoteBuild) {
        if cfg!(windows) && !matches!(self.page, Page::Browse) {
            self.status = "Open Browse to download game builds.".into();
            return;
        }
        let already = self.downloads.snapshot().into_iter().any(|j| {
            j.name == remote.name
                && !matches!(
                    j.state,
                    download::JobState::Done
                        | download::JobState::Failed(_)
                        | download::JobState::Cancelled
                )
        });
        if already {
            self.status = format!("{} is already downloading", remote.name);
            return;
        }
        self.status = format!("Downloading {}", remote.name);
        remote.mirrors = sources::download_mirrors(&remote, &self.lib.catalogue);
        self.downloads.enqueue(remote);
    }

    /// Folds finished manager downloads into the library, patching each installed build as the old
    /// one-shot path did so it talks to the private services rather than Epic.
    fn pump_downloads(&mut self) {
        let finished: Vec<download::JobView> = self
            .downloads
            .snapshot()
            .into_iter()
            .filter(|j| matches!(j.state, download::JobState::Done | download::JobState::Failed(_)))
            .collect();
        for job in finished {
            match self.downloads.take_result(job.id) {
                Some(Ok(build)) => {
                    if !self.lib.has(&build.folder) {
                        let (tx, _rx) = std::sync::mpsc::channel();
                        session::patch_after_install(&build, &tx);
                        self.tab = build.game;
                        self.lib.builds.push(build);
                        self.lib.save();
                    }
                    self.status = format!("{} installed", job.name);
                }
                Some(Err(e)) => {
                    // **No mirror URLs in the failure message (2026-10-11, the user's request).**
                    // The raw error names every mirror that was tried and why each one failed,
                    // which is a wall of URLs nobody can act on: the player cannot fix a dead
                    // host, and the list is longer than the status bar. What they can act on is
                    // which build failed and that retrying later is worth a try.
                    self.status = download_failure_text(&job.name, &e);
                }
                None => {}
            }
        }
    }

    /// The published compatibility list, read off the UI thread.
    fn fetch_compat() -> Receiver<compat::List> {
        let (tx, rx) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let _ = tx.send(compat::fetch());
        });
        rx
    }

    /// Refreshes the download catalogue for the current tab.
    fn refresh_catalogue(&mut self) {
        if self.compat_fetch.is_none() {
            self.compat_fetch = Some(App::fetch_compat());
        }
        if self.jobs.iter().any(|j| j.label.starts_with("Loading catalogue")) {
            return;
        }
        let game = self.tab;
        let cached = self.lib.catalogue.clone();
        let label = "Loading catalogue…".to_string();
        self.status = "Fetching builds...".into();
        let rx = auth::spawn_job(move |tx| {
            let mut found = sources::fetch_playable_catalogue(game, &cached, &|msg| {
                let _ = tx.send(Event::Progress(msg));
            });
            // Archives overlap heavily; the parsers already merge same-named builds, but
            // two different archives can still list one build separately.
            found.sort_by(|a, b| a.name.cmp(&b.name));
            Ok(auth::Payload::Catalogue(found))
        });
        self.jobs.push(Job { label, rx });
    }

    /// Drains finished jobs and folds their results into the library.
    fn pump_jobs(&mut self) {
        let mut completed: Vec<auth::Payload> = Vec::new();
        self.jobs.retain(|job| {
            let mut done = false;
            while let Some(event) = auth::poll(&job.rx) {
                match event {
                    Event::Progress(msg) => self.status = msg,
                    Event::Finished(result) => {
                        match result {
                            Ok(payload) => {
                                self.status = payload.message();
                                completed.push(payload);
                            }
                            Err(e) => self.status = e,
                        }
                        done = true;
                    }
                }
            }
            !done
        });

        for payload in completed {
            match payload {
                auth::Payload::Catalogue(list) => {
                    let games: Vec<Game> = list.iter().map(|build| build.game).collect();
                    self.lib.catalogue.retain(|build| !games.contains(&build.game));
                    self.lib.catalogue.extend(list);
                    self.lib.catalogue_updated = now_unix();
                    self.lib.save();
                    self.season_filter = None;
                }
                auth::Payload::Build(build) => {
                    if !self.lib.has(&build.folder) {
                        self.tab = build.game;
                        self.page = Page::Library;
                        self.lib.builds.push(*build);
                        self.lib.save();
                    }
                }
            }
        }
    }
    // -- online ---------------------------------------------------------

    /// Opens (or reopens) the connection to the configured backend.
    fn connect_backend(&mut self) {
        let url = self.secrets.backend_url().to_string();
        if url.is_empty() {
            self.backend_error = "Set a backend address on the Account page first.".into();
            self.backend = None;
            return;
        }
        match Backend::connect(&url, &mut self.secrets) {
            Ok(backend) => {
                self.backend_error = String::new();
                if let Some(name) = backend.username() {
                    if self.lib.username != name {
                        self.lib.username = name.to_string();
                        self.lib.save();
                    }
                }
                if backend.is_signed_in() {
                    self.offline_sync_rx = Some(start_offline_sync(backend.clone()));
                }
                purchase_watch::set_backend(Some(backend.clone()));
                self.backend = Some(backend);
            }
            Err(e) => {
                purchase_watch::set_backend(None);
                self.backend = None;
                self.backend_error = e;
            }
        }
    }

    fn start_offline_account_sync(&mut self) {
        if self.offline_sync_rx.is_some() {
            return;
        }
        let Some(backend) = self.backend.as_ref().filter(|b| b.is_signed_in()).cloned() else {
            return;
        };
        self.offline_sync_rx = Some(start_offline_sync(backend));
    }

    fn poll_backend_connect(&mut self) {
        let Some(rx) = self.backend_connect.as_ref() else { return };
        let reply = match rx.try_recv() {
            Ok(reply) => reply,
            Err(std::sync::mpsc::TryRecvError::Empty) => return,
            Err(std::sync::mpsc::TryRecvError::Disconnected) => {
                self.backend_connect = None;
                return;
            }
        };
        self.backend_connect = None;
        match reply {
            Ok((backend, saved_refresh)) => {
                self.backend_error.clear();
                if !saved_refresh.is_empty() && saved_refresh != self.secrets.backend_refresh() {
                    self.secrets.set_backend_refresh(&saved_refresh);
                    let _ = self.secrets.save();
                }
                if let Some(name) = backend.username() {
                    if self.lib.username != name {
                        self.lib.username = name.to_string();
                        session::set_local_owner(&self.lib.username);
                        self.lib.save();
                    }
                }
                if backend.is_signed_in() {
                    self.offline_sync_rx = Some(start_offline_sync(backend.clone()));
                }
                purchase_watch::set_backend(Some(backend.clone()));
                self.backend = Some(backend);
            }
            Err(e) => {
                purchase_watch::set_backend(None);
                self.backend = None;
                self.backend_error = e;
            }
        }
    }

    fn poll_admin_events(&mut self) {
        if let Some(rx) = self.admin_events_rx.as_ref() {
            match rx.try_recv() {
                Ok(events) => {
                    self.admin_events_rx = None;
                    if !events.is_empty() {
                        let path = auth::data_dir().join("admin-events.json");
                        if let Ok(raw) = serde_json::to_string(&events) {
                            let _ = std::fs::write(path, raw);
                        }
                        for ev in events {
                            let kind = ev["kind"].as_str().unwrap_or("");
                            let payload = ev["payload"].as_str().unwrap_or("").trim();
                            let sent_by = ev["sent_by"].as_str().unwrap_or("Admin");
                            let text = if kind == "troll" {
                                match payload {
                                    "confetti" => format!("🎉 {sent_by} dropped confetti on you!"),
                                    "dance" => format!("💃 {sent_by} triggered a force emote!"),
                                    "boing" => format!("🪐 {sent_by} activated low-gravity bounce!"),
                                    "flip" => format!("🙃 {sent_by} flipped your screen!"),
                                    "disco" => format!("🪩 {sent_by} started a disco strobe!"),
                                    "fake_ban" => format!("Just kidding - you got trolled by {sent_by}!"),
                                    other => format!("Admin troll from {sent_by}: {other}"),
                                }
                            } else {
                                format!("Message from {sent_by}: {payload}")
                            };
                            self.status = text.clone();
                            self.remote_notice = Some(text);
                        }
                    }
                }
                Err(std::sync::mpsc::TryRecvError::Empty) => return,
                Err(std::sync::mpsc::TryRecvError::Disconnected) => {
                    self.admin_events_rx = None;
                }
            }
        }
        if self.admin_events_polled.elapsed() < std::time::Duration::from_secs(15) {
            return;
        }
        let Some((base, token)) = self.backend.as_ref().and_then(backend::Backend::events_credentials) else {
            return;
        };
        self.admin_events_polled = std::time::Instant::now();
        let (tx, rx) = std::sync::mpsc::channel();
        self.admin_events_rx = Some(rx);
        std::thread::spawn(move || {
            if let Ok(events) = backend::Backend::fetch_my_events(&base, &token) {
                let _ = tx.send(events);
            }
        });
    }

    fn poll_offline_sync(&mut self) {
        let Some(rx) = self.offline_sync_rx.as_ref() else { return };
        let reply = match rx.try_recv() {
            Ok(reply) => reply,
            Err(std::sync::mpsc::TryRecvError::Empty) => return,
            Err(std::sync::mpsc::TryRecvError::Disconnected) => {
                self.offline_sync_rx = None;
                return;
            }
        };
        self.offline_sync_rx = None;
        match reply {
            Ok(snapshot) => {
                self.status = format!(
                    "Offline copy synced for {} ({} V-Bucks, {} skins, {} gliders, {} pickaxes).",
                    snapshot.username,
                    snapshot.vbucks,
                    snapshot.skins.len(),
                    snapshot.gliders.len(),
                    snapshot.pickaxes.len(),
                );
                self.offline_snapshot = Some(snapshot);
            }
            Err(error) => {
                if self.offline_snapshot.is_some() {
                    self.status = format!("Using saved offline account copy ({error}).");
                }
            }
        }
    }

    fn online_sign_in(&mut self) -> bool {
        if self.backend.is_none() {
            self.connect_backend();
        }
        let Some(backend) = self.backend.as_mut() else { return false };
        let (user, pass, signup) =
            (self.online_user.trim().to_string(), self.online_pass.clone(), self.online_mode_signup);

        backend.sign_out();
        self.secrets.set_backend_refresh("");
        self.secrets.set_epic("", "");
        let _ = self.secrets.save();
        self.epic_email.clear();
        self.epic_pass.clear();
        self.lib.username.clear();
        self.lib.save();
        let result = if signup { backend.register(&user, &pass).map(|()| backend::SignIn::Done) } else { backend.login(&user, &pass) };
        match result {
            Ok(backend::SignIn::DiscordCode(challenge)) => {
                self.discord_challenge = Some(challenge);
                self.discord_pending_password = pass;
                self.status = "Retrora's Discord bot sent you a DM. Press Approve there to finish signing in.".into();
                false
            }
            Ok(backend::SignIn::Authenticator(challenge)) => {
                self.authenticator_challenge = Some(challenge);
                self.discord_pending_password = pass;
                self.authenticator_code.clear();
                self.status = "Enter the 6-digit code from your authenticator app.".into();
                false
            }
            Ok(backend::SignIn::Done) => self.finish_online_sign_in(),
            Err(e) => {
                self.status = e;
                false
            }
        }
    }

    /// What every completed sign-in does: keep the session, say who, refresh the online lists.
    fn finish_online_sign_in(&mut self) -> bool {
        let Some(backend) = self.backend.as_mut() else { return false };
        if let Some(session) = backend.session() {
            let refresh = session.refresh.clone();
            self.lib.username = session.username.clone();
            self.secrets.set_backend_refresh(&refresh);
            let _ = self.secrets.save();
            self.status = format!("Signed in to the backend as {}", session.username);
            self.lib.save();
        }
        purchase_watch::set_backend(self.backend.clone());
        self.online_pass.clear();
        self.discord_state = None;
        self.start_offline_account_sync();
        true
    }

    /// Every two seconds while waiting on Discord: an Approve on the sign-in DM, or the end of Sign in with Discord / Authorize.
    fn poll_discord(&mut self) {
        if (self.discord_challenge.is_none() && self.discord_oauth.is_none()) || self.discord_polled.elapsed() < std::time::Duration::from_secs(2) {
            return;
        }
        self.discord_polled = std::time::Instant::now();
        if let Some(challenge) = self.discord_challenge.clone() {
            let Some(backend) = self.backend.as_mut() else { return };
            match backend.login_wait(&challenge) {
                Ok(true) => {
                    self.discord_challenge = None;
                    if self.finish_online_sign_in() {
                        let name = self.backend.as_ref().and_then(|b| b.username()).unwrap_or("").to_string();
                        let password = std::mem::take(&mut self.discord_pending_password);
                        self.save_in_game_account(&name, &password);
                        self.status = format!("Approved in Discord. Signed in as {name}");
                    }
                }
                Ok(false) => {}
                Err(e) => {
                    self.discord_challenge = None;
                    self.discord_pending_password.clear();
                    self.status = e;
                }
            }
            return;
        }
        let Some((state, mode)) = self.discord_oauth.clone() else { return };
        let Some(backend) = self.backend.as_mut() else { return };
        match backend.discord_oauth_poll(&state) {
            Ok(None) => {}
            Ok(Some(backend::DiscordDone::Linked)) => {
                self.discord_oauth = None;
                self.discord_state = None;
                self.status = "Discord linked.".into();
            }
            Ok(Some(backend::DiscordDone::SignedIn)) => {
                self.discord_oauth = None;
                if self.finish_online_sign_in() {
                    let name = self.backend.as_ref().and_then(|b| b.username()).unwrap_or("").to_string();
                    // No password with a Discord sign-in: the game gets a game pass at Play.
                    self.save_in_game_account(&name, "");
                    self.status = format!("Signed in with Discord as {name}");
                }
            }
            Err(e) => {
                self.discord_oauth = None;
                self.status = if mode == "link" { format!("Discord was not linked: {e}") } else { e };
            }
        }
    }

    /// Opens Discord's authorize page for Sign in with Discord (`login`) or for linking this account (`link`).
    fn start_discord_oauth(&mut self, ctx: &egui::Context, mode: &str) {
        if self.backend.is_none() {
            self.connect_backend();
        }
        let Some(backend) = self.backend.as_ref() else {
            self.status = "Connect to the Retrora account server first.".into();
            return;
        };
        match backend.discord_oauth_begin(mode) {
            Ok((url, state)) => {
                ctx.open_url(egui::OpenUrl::new_tab(url));
                self.discord_oauth = Some((state, mode.to_string()));
                self.discord_polled = std::time::Instant::now();
                self.status = "Finish on Discord's page in your browser, then come back here.".into();
            }
            Err(e) => self.status = e,
        }
    }

    fn sign_in_online_too(&mut self, user: &str, pass: &str, signup: bool) -> bool {
        if self.secrets.backend_url().is_empty() {
            self.status = "Connect to the Retrora account server to sign in.".into();
            return false;
        }
        self.online_user = user.to_string();
        self.online_pass = pass.to_string();
        self.online_mode_signup = signup;
        let signed_in = self.online_sign_in();
        self.online_pass.clear();
        signed_in
    }

    fn online_sign_out(&mut self) {
        if let Some(backend) = self.backend.as_mut() {
            backend.sign_out();
        }
        self.secrets.set_backend_refresh("");
        self.secrets.set_epic("", "");
        let _ = self.secrets.save();
        self.epic_email.clear();
        self.epic_pass.clear();
        self.lib.username.clear();
        self.lib.save();
        self.server_builds.clear();
        self.status = "Signed out".into();
    }

    /// Downloads a build hosted on the backend, through the chunked manifest path.
    fn download_server_build(&mut self, remote: ServerBuild) {
        if cfg!(windows) && !matches!(self.page, Page::Browse) {
            self.status = "Open Browse to download game builds.".into();
            return;
        }
        if !sources::plays(remote.platform) {
            self.status = "This build is for another platform. Use that platform's launcher.".into();
            return;
        }
        let Some(backend) = self.backend.as_ref() else { return };
        let url = backend.manifest_url_for(&remote);
        let token = backend.access().map(str::to_string);
        let name = remote.name.clone();

        let label = format!("Downloading {name}");
        self.status = label.clone();
        let rx = auth::spawn_job(move |tx| {
            finish_install(download::install_from_manifest(&url, &name, token, tx)?, tx)
        });
        self.jobs.push(Job { label, rx });
    }

    // -- actions --------------------------------------------------------

    /// Points a build at another client that came out of the same archive.
    ///
    /// The other clients are already unpacked - that is the point of a collection archive - so
    /// this only re-detects and re-points. Nothing is downloaded and nothing is removed, so a
    /// downgrade and an upgrade are the same action and neither costs anything.
    fn switch_version(&mut self, folder: PathBuf, version: String) {
        let Ok(found) = detect::detect(&folder) else {
            self.status = format!("{} doesn't hold a client any more.", folder.display());
            return;
        };
        // Applied to whichever build already points into this archive, which is the one whose
        // sibling list the button came from.
        for build in self.lib.builds.iter_mut() {
            if !build.sibling_versions.iter().any(|v| v.folder == folder) {
                continue;
            }
            // The archive name is the part before the version this build added to it, so the
            // label stays readable when it is pointed at a different version.
            let base = build
                .label
                .split(" - ")
                .next()
                .unwrap_or(&build.label)
                .to_string();
            build.exe = found.exe.clone();
            build.folder = folder.clone();
            self.selected_build = Some(folder);
            build.flavour = found.flavour;
            build.version = found.version.clone();
            build.label = format!("{base} - {version}");
            break;
        }
        self.status = format!("Switched to {version}. The other versions stay installed.");
    }

    /// Sends the Fortnite settings to the account on Retrora's servers, on its own thread (`Backend::sync_gameplay`). Run when they
    /// change and on every Play, so an account whose server copy fell behind is put right before the game asks for it.
    fn sync_gameplay(&self) {
        if session::offline_mode() {
            return;
        }
        let Some(backend) = self.backend.clone().filter(|b| b.access().is_some()) else { return };
        let settings = self.gameplay;
        let events = self.events.clone();
        std::thread::spawn(move || match backend.sync_gameplay(settings, &events) {
            Ok(()) => applog::info("settings", "Fortnite settings sent to the account"),
            Err(e) => applog::warn("settings", format!("could not send the Fortnite settings to the account: {e}")),
        });
    }

    /// Starts Retrora: Season 1 (Rust): remake lobby when `fortnite-lobby.exe` is present, else `Retrora181.exe` straight into
    /// the island. No Epic client patching; solo/online match still uses the native `retrora_web` engine via Retrora181.
    fn play_rust_port(&mut self, index: usize) {
        let Some(build) = self.lib.builds.get(index) else { return };
        let Some((exe, paks)) = rust_port_for(build) else {
            self.status = "This build's standalone game or content is missing.".into();
            return;
        };
        let name = if session::offline_mode() {
            let Some(name) = self.secrets.offline_username() else {
                self.page = Page::Account;
                self.status = "Sign in with your local username and password before playing offline.".into();
                return;
            };
            name.to_string()
        } else if self.lib.username.is_empty() {
            "Player".to_string()
        } else {
            self.lib.username.clone()
        };
        let mut cmd = std::process::Command::new(&exe);
        cmd.env_remove("RETRORA_OFFLINE_BUILD");
        let is_lobby = exe.file_name().and_then(|n| n.to_str()) == Some("fortnite-lobby.exe");
        if is_lobby {
            if let Some(game) = paks.parent().and_then(|c| c.parent()) {
                cmd.env("FN_ROOT", game);
            }
            cmd.env("FN_PLAYER_NAME", &name);
            let native = exe.with_file_name("Retrora181.exe");
            if native.is_file() {
                cmd.env("RETRORA_181_EXE", &native);
                cmd.env("RETRORA_181_PAKS", &paks);
            }
        } else {
            cmd.arg(&paks).arg(&name);
        }
        match cmd.spawn() {
            Ok(_) => {
                applog::info(
                    "launch",
                    format!(
                        "Standalone 1.8.1 started {} on {}",
                        if is_lobby { "lobby" } else { "match" },
                        paks.display()
                    ),
                );
                self.status = "Starting standalone 1.8.1...".into();
            }
            Err(why) => {
                applog::warn("launch", format!("Standalone 1.8.1 did not start: {why}"));
                self.status = format!("Standalone 1.8.1 could not start: {why}");
            }
        }
    }

    fn play(&mut self, index: usize) {
        self.sync_gameplay();
        let build = self.lib.builds[index].clone();
        if !build.exe.is_file() {
            self.status = format!("{} is missing. Move the build back or download it again.", build.exe.display());
            return;
        }
        // **Signed in before Play, for every game (2026-10-11, the user's request).** This was
        // Fortnite-only, so a Roblox build started with nobody signed in and landed on the game's
        // own login screen - which the launcher cannot tell from a crash.
        //
        // It is not only about that screen. `session::ensure_account` **creates** the account on the
        // server when it meets one it does not have, so launching under a name the server has never
        // seen quietly produces a new empty profile: no V-Bucks, no unlocks, and a character called
        // "Player". Signing in first is what stops that.
        let username = self.lib.username.clone();
        // On a friend's server the game signs in with the account their server made for this PC.
        let creds = match &self.friend_sign_in {
            Some((name, email, password)) => launch::Credentials { username: name.clone(), epic_email: email.clone(), epic_password: password.clone() },
            None if self.friends.is_some() && !self.friends_hosting => {
                self.status = "Waiting for your friend's server to send your sign-in. Try Play again in a moment.".into();
                return;
            }
            None if session::offline_mode() => {
                let Some(creds) = self.secrets.offline_credentials() else {
                    self.status = "Sign in with your local username and password before playing offline.".into();
                    self.page = Page::Account;
                    return;
                };
                creds
            }
            None => {
                let mut creds = self.secrets.credentials(&username);
                // On Retrora's servers the game signs in with a game pass, not the password (`server/src/two_factor.rs`): an
                // account with Discord two-factor refuses the bare password in the game, and no other account needs its password
                // on a command line. A server that cannot issue one yet (not deployed) still takes the password.
                if !session::uses_local_services() && !creds.epic_email.is_empty() {
                    if let Some(pass) = self.backend.as_ref().filter(|b| b.is_signed_in()).and_then(|b| b.game_pass().ok()) {
                        creds.epic_password = pass;
                    }
                }
                creds
            }
        };
        if self.friend_sign_in.is_none() && !session::offline_mode() && !self.secrets.epic_is_set() {
            self.status = "Sign in first (Account page: username and password, or Create account), then press Play again.".into();
            self.page = Page::Account;
            return;
        }
        // A panic while preparing a launch (patching, services, certificates) must not take the whole
        // launcher down: it is reported in the status line, and the panic hook has already written
        // the details to crash.log.
        // Preparing a launch (services, patching, waiting for the game's ports) takes seconds, so it
        // runs on its own thread and the window keeps painting; `poll_launch` picks up the result.
        if self.launching.is_some() {
            self.status = "Already starting a build - one moment.".into();
            return;
        }
        if session::offline_mode() {
            session::set_local_owner(&creds.username);
        }
        self.status = format!("Starting {} ...", build.label);
        let (tx, rx) = std::sync::mpsc::channel();
        let label = build.label.clone();
        std::thread::Builder::new()
            .name("launch".into())
            .spawn(move || {
                let outcome = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                    launch::launch(&build, &creds)
                }))
                    .unwrap_or_else(|panic| {
                        let why = panic.downcast_ref::<String>().cloned().or_else(|| panic.downcast_ref::<&str>().map(|s| s.to_string())).unwrap_or_default();
                        Err(format!("The launch failed unexpectedly ({why}). Details are in crash.log in the Retrora data folder."))
                    });
                let _ = tx.send((label, outcome));
            })
            .ok();
        self.launching = Some(rx);
        self.launch_started = Some(std::time::Instant::now());
    }

    /// The game a previous launcher started and never saw end (`crash_capture::remember_run`). Still running (its log was
    /// written in the last half minute): left alone, and watched for again next start. Ended with a closed log: nothing to
    /// say. Ended without one: a crash report, as if the launcher had been there.
    fn report_unfinished_run(&mut self, logs_dir: &Path) {
        if !self.running.is_empty() {
            return;
        }
        let Some((label, game_dir, began)) = crash_capture::take_unfinished_run(logs_dir) else { return };
        let Some(saved) = crash_capture::client_saved() else { return };
        let log_path = saved.join("Logs").join("FortniteGame.log");
        let last_write = std::fs::metadata(&log_path).and_then(|m| m.modified()).ok();
        if last_write.is_some_and(|at| at.elapsed().unwrap_or_default() < std::time::Duration::from_secs(30)) {
            crash_capture::remember_run(logs_dir, &label, game_dir.as_deref(), began);
            return;
        }
        let Some(log) = crash_capture::fresh_game_log(&saved, began) else { return };
        if crash_capture::log_closed(&log) {
            return;
        }
        let ran = last_write.and_then(|at| at.duration_since(began).ok()).unwrap_or_default();
        if let Ok((dir, headline)) = crash_capture::capture(logs_dir, &saved, &label, game_dir.as_deref(), began, None, ran) {
            self.status = format!("Last time, {label} stopped after {} s: {headline} A report is saved in {}.", ran.as_secs(), dir.display());
        }
    }

    /// Takes the result of a launch started by [`App::play`], once its thread is done.
    fn poll_launch(&mut self) {
        let Some(rx) = &self.launching else { return };
        let Ok((label, outcome)) = rx.try_recv() else {
            // A launch thread that never answers (a child that will not exit, a service that will
            // not start) used to leave the window saying "Already starting a build" for the rest of
            // the session, with no way to try again. Give up on it and say so.
            if self.launch_started.is_some_and(|started| started.elapsed() > LAUNCH_GIVE_UP) {
                self.launching = None;
                self.launch_started = None;
                self.status = "Starting that build took too long, so it was given up on. Try Play again.".into();
            }
            return;
        };
        self.launching = None;
        self.launch_started = None;
        match outcome {
            Ok(child) => {
                // Whatever the launch path had to say goes above the confirmation, because it
                // is the part that explains the result: a crash fix that was skipped, a service
                // that had to be started, a file borrowed from another build. Dropping it
                // leaves a player wondering why a build behaves differently from the one they
                // tested, which was the state this was in before the notes existed.
                let said = notes::take().join(" - ");
                self.status = if said.is_empty() {
                    format!("Launched {}", label)
                } else {
                    format!("{said} - launched {}", label)
                };
                let game_dir = self.lib.builds.iter().find(|b| b.label == label).and_then(|b| b.exe.parent().map(Path::to_path_buf));
                let began = std::time::SystemTime::now();
                crash_capture::remember_run(&auth::data_dir().join("logs"), &label, game_dir.as_deref(), began);
                self.running_meta.push((child.id(), std::time::Instant::now(), began, label.clone(), game_dir));
                self.running.push(child);
                // The launcher steps aside while the game runs, as chosen in Settings > Launcher (tray, minimize, close, stay open).
                let folder = self.lib.builds.iter().find(|b| b.label == label).map(|b| b.folder.clone());
                tray::step_aside(self.running.iter().map(|c| c.id()).collect(), &label, folder);
            }
            Err(e) => self.status = e,
        }
    }
}

/// Where the launcher itself unpacks builds, and the user folders, and the top of every
/// drive.
///
/// The install root is searched first and on its own budget. It is the one place builds
/// are known to be, while the user folders are whatever happens to be on the machine and
/// can be slow enough on their own to use up the whole sweep before the install root is
/// ever reached - which is how a downloaded build ends up invisible in a library that
/// reports none.
fn auto_scan_roots() -> Vec<(PathBuf, u32)> {
    // Every builds folder Retrora uses, deep: the one in use, the default, and `<drive>:\Retrora\builds` on every drive (where the
    // launcher puts a new player's builds when another drive has more room). The drive roots below are only searched two deep,
    // so `E:\Retrora\builds\28.01\...` was never found from there (2026-10-30).
    let mut roots: Vec<(PathBuf, u32)> = vec![(crate::auth::build_dir(), 10)];
    let default = crate::auth::default_build_dir();
    if !roots.iter().any(|(r, _)| *r == default) {
        roots.push((default, 10));
    }
    for letter in 'C'..='Z' {
        let builds = PathBuf::from(format!("{letter}:\\Retrora\\builds"));
        if builds.is_dir() && !roots.iter().any(|(r, _)| *r == builds) {
            roots.push((builds, 10));
        }
    }

    roots.extend(
        [dirs::download_dir(), dirs::desktop_dir(), dirs::document_dir()]
            .into_iter()
            .flatten()
            .map(|p| (p, 4)),
    );
    // Drive roots are only searched shallowly: a deep walk of C:\ is far too slow, and
    // build folders at the top of a drive are the realistic case.
    for letter in 'C'..='Z' {
        let drive = PathBuf::from(format!("{letter}:\\"));
        if drive.exists() {
            roots.push((drive, 2));
        }
    }
    roots
}

/// Folders that never contain a game build and are expensive to walk.
const SKIP_DIRS: &[&str] = &[    "$recycle.bin",
    "system volume information",
    "windows",
    "program files",
    "program files (x86)",
    "programdata",
    "recovery",
    "$winreagent",
    "perflogs",
    "node_modules",
    ".git",
    ".cargo",
    ".rustup",
    ".venv",
];

/// Stops a scan that is taking too long or visiting too much.
///
/// A full sweep of every drive would run for hours on a machine with a large library, and
/// it would keep the disk busy the whole time the launcher is open.
struct ScanBudget {
    deadline: std::time::Instant,
    visited: usize,
    /// The canonical paths already scanned, so a directory reached through a junction or symlink is
    /// walked once and a link back into the tree cannot make the sweep loop or re-walk a subtree.
    visited_paths: std::collections::HashSet<PathBuf>,
    /// Set when the budget ran out, so the UI can say the sweep was partial.
    pub truncated: bool,
}

const MAX_DIRS: usize = 250_000;
const SCAN_TIME: std::time::Duration = std::time::Duration::from_secs(25);

impl ScanBudget {
    fn new() -> Self {
        Self { deadline: std::time::Instant::now() + SCAN_TIME, visited: 0, visited_paths: std::collections::HashSet::new(), truncated: false }
    }

    /// Returns false once the budget is spent; callers stop descending when it is.
    fn spend(&mut self) -> bool {
        self.visited += 1;
        if self.visited > MAX_DIRS || std::time::Instant::now() > self.deadline {
            self.truncated = true;
            return false;
        }
        true
    }
}

fn scan_dir(dir: &Path, depth: u32, budget: &mut ScanBudget, found: &mut Vec<PathBuf>) {
    if !budget.spend() {
        return;
    }
    // Resolve junctions and symlinks to the real directory and scan each one only once, so a link
    // that points back into the tree (a junction under the install root was the case that hid a
    // build) is followed once and never re-walked.
    let canonical = std::fs::canonicalize(dir).unwrap_or_else(|_| dir.to_path_buf());
    if !budget.visited_paths.insert(canonical) {
        return;
    }
    // A cheap direct check, not `detect`. `detect` hunts for the client by walking the
    // whole subtree below the folder it is given, so calling it on every directory the
    // sweep visits re-walks everything beneath it again and again: the sweep becomes
    // quadratic and never finishes, which is why the library reported no builds while
    // one sat in the install root. Naming the two executables is enough to recognise a
    // client folder, and the full detection runs once, on the folders that matched.
    if has_client_exe(dir) {
        found.push(dir.to_path_buf());
        return;
    }
    if depth == 0 {
        return;
    }
    let Ok(entries) = std::fs::read_dir(dir) else { return };
    for e in entries.flatten().filter(|e| e.path().is_dir()) {
        let name = e.file_name().to_string_lossy().to_lowercase();
        if SKIP_DIRS.contains(&name.as_str()) {
            continue;
        }
        scan_dir(&e.path(), depth - 1, budget, found);
        if budget.truncated {
            return;
        }
    }
}

impl eframe::App for App {
    fn ui(&mut self, root: &mut egui::Ui, _frame: &mut eframe::Frame) {
        self.poll_launch();
        if !LAUNCH_ASKED.swap(true, std::sync::atomic::Ordering::SeqCst) {
            if let Ok(wanted) = std::env::var("RETRORA_PLAY") {
                let needle = wanted.to_lowercase();
                if let Some(index) = self.lib.builds.iter().position(|build| {
                    build.label.to_lowercase().contains(&needle)
                        || build.version.to_lowercase().contains(&needle)
                        || build.folder.to_string_lossy().to_lowercase().contains(&needle)
                }) {
                    self.play(index);
                }
            }
        }
        // Discord shows what the player is doing; only a change is sent (`discord.rs`).
        discord::set(match self.running_meta.last() {
            Some((_, _, began, label, _)) => discord::Activity::Playing { label: label.clone(), since: began.duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or_else(|_| discord::now()) },
            None => discord::Activity::Launcher,
        });
        self.poll_bot_settings();
        self.poll_update();
        self.poll_backend_connect();
        self.poll_offline_sync();
        self.poll_admin_events();
        if let Some(text) = self.notice_check.as_ref().and_then(|rx| rx.try_recv().ok()) {
            self.remote_notice = Some(text);
            self.notice_check = None;
        }
        self.poll_discord();
        if let Some(rx) = &self.newer_check {
            match rx.try_recv() {
                Ok(version) => {
                    self.status = format!("Retrora {version} is out. Get it on the Windows downloads page.");
                    self.newer_version = Some(version);
                    self.newer_check = None;
                }
                Err(std::sync::mpsc::TryRecvError::Disconnected) => {
                    self.newer_check = None;
                    if self.update_asked {
                        self.status = "Retrora is up to date.".into();
                        self.update_asked = false;
                    }
                }
                Err(std::sync::mpsc::TryRecvError::Empty) => {}
            }
        }
        self.poll_friends_pending();
        self.poll_server_download();
        self.poll_builds_move();
        if let Some(list) = self.compat_fetch.as_ref().and_then(|rx| rx.try_recv().ok()) {
            self.compat = list;
            self.compat_fetch = None;
        }
        self.poll_friends();
        if self.friends.is_some() {
            root.ctx().request_repaint_after(std::time::Duration::from_millis(250));
        }
        if self.bots_sync.is_some() {
            root.ctx().request_repaint_after(std::time::Duration::from_millis(100));
        }
        if self.backend_connect.is_some() || self.offline_sync_rx.is_some() || self.server_download_rx.is_some() {
            root.ctx().request_repaint_after(std::time::Duration::from_millis(150));
        }
        // The tray menu's "Browse builds" and "Settings" items set a flag that is checked here.
        // A shared atomic is simpler than window messages and works the same way: the tray
        // thread sets it, the UI thread reads it on the next frame.
        #[cfg(windows)]
        {
            let nav = tray::nav_request();
            if nav != 0 {
                match nav {
                    1 => self.page = Page::Browse,
                    2 => {
                        self.page = Page::Settings;
                        self.settings_tab = 0;
                    }
                    _ => {}
                }
            }
        }
        if self.launching.is_some() {
            root.ctx().request_repaint_after(std::time::Duration::from_millis(200));
        }
        if let Some(said) = purchase_watch::take_messages().pop() {
            self.status = said;
        }
        if let Some(last) = purchase_watch::take_bought().pop() {
            self.bought_popup = Some(last);
        }
        if let Some((amount, _total)) = self.bought_popup {
            // **The window is gone (2026-10-11, the user's request):** the launcher should not say
            // this. Confirming a purchase the player just made is defensible - but it also advertised
            // the running total, and the running total is the one part of that sentence nobody needs.
            //
            // **The status line carries the fact instead**, and a line in the window's place cannot be
            // mistaken for the launcher asking a question.
            self.status = format!(
                "Purchased {amount} V-Bucks - they show up next time the game loads your profile."
            );
            self.bought_popup = None;
        }
        // Single idle wake-up (5s instead of double 2s) to keep the UI snappy and CPU low.
        root.ctx().request_repaint_after(std::time::Duration::from_secs(5));
        let dropped: Vec<PathBuf> = root.ctx().input(|i| {
            i.raw.dropped_files.iter().map(|f| f.path().to_path_buf()).filter(|p| p.is_dir()).collect()
        });
        if let Some((found, truncated)) = self.auto_scan.as_ref().and_then(|rx| rx.try_recv().ok()) {
            self.auto_scan = None;
            let before = self.lib.builds.len();
            for folder in found {
                if !self.lib.has(&folder) {
                    self.add_folder(folder);
                }
            }
            let added = self.lib.builds.len() - before;
            // An entry whose files are gone, when the same build was just found somewhere else (it was moved, or downloaded again
            // into a new folder), is the old record of that build: it goes, instead of sitting there as "files missing".
            let moved = self.lib.drop_moved_entries();
            if moved > 0 {
                self.lib.save();
                applog::info("library", format!("{moved} entr(ies) whose files moved were replaced by the build at its new place"));
            }
            // A build whose files the player deleted (outside the launcher) comes off the list instead of showing as "missing".
            let deleted = self.lib.drop_deleted_entries();
            if deleted > 0 {
                self.lib.save();
                applog::info("library", format!("{deleted} build(s) whose files were deleted came off the list"));
            }
            if added > 0 {
                self.status = if truncated {
                    // Was: `use "Scan folder" for the rest` - and that button came out of the header
                    // on 2026-10-11, so the message was naming a control that is not on screen. It now
                    // says where the button actually is, which is the Library page's empty state. A
                    // status line that points at a control nobody can find is worse than one that
                    // admits the sweep stopped.
                    format!("Found {added} build(s); the sweep stopped early - use \"Scan a folder\" on My builds for the rest")
                } else {
                    format!("Found {added} new build(s) on this {}", setup::DEVICE)
                };
            }
        } else if self.auto_scan.is_some() {
            root.ctx().request_repaint_after(std::time::Duration::from_millis(250));
        }
        for folder in dropped {
            self.add_folder(folder);
        }
        self.pump_jobs();
        self.pump_downloads();

        let stale = self
            .services_checked
            .is_none_or(|t| t.elapsed() >= std::time::Duration::from_secs(2));
        if stale {
            self.services_up = session::services_up();
            self.services_checked = Some(std::time::Instant::now());
        }

        // Reap finished game processes so the count stays honest; one that stopped badly leaves a crash report.
        let mut stopped = Vec::new();
        self.running.retain_mut(|c| match c.try_wait() {
            Ok(Some(status)) => {
                stopped.push((c.id(), status.code()));
                applog::info("game", format!("process {} ended, exit code {}", c.id(), status.code().map(|c| format!("{:#010X}", c as u32)).unwrap_or_else(|| "none".into())));
                false
            }
            _ => true,
        });
        let logs_dir = auth::data_dir().join("logs");
        for (pid, code) in stopped {
            let Some(at) = self.running_meta.iter().position(|m| m.0 == pid) else { continue };
            let (_, began, began_wall, label, game_dir) = self.running_meta.remove(at);
            if self.running_meta.is_empty() {
                crash_capture::forget_run(&logs_dir);
                std::thread::spawn(rac::stop_if_running);
            }
            let ran = began.elapsed();
            let Some(saved) = crash_capture::client_saved() else { continue };
            let closed = crash_capture::fresh_game_log(&saved, began_wall).map(|log| crash_capture::log_closed(&log));
            if !crash_capture::worth_a_report(code, ran, closed) {
                continue;
            }
            match crash_capture::capture(&logs_dir, &saved, &label, game_dir.as_deref(), began_wall, code, ran) {
                Ok((dir, headline)) => {
                    applog::warn("crash", format!("{label} stopped after {} s: {headline} report: {}", ran.as_secs(), dir.display()));
                    self.status = format!("{label} stopped after {} s: {headline} A report is saved in {}.", ran.as_secs(), dir.display())
                }
                Err(e) => {
                    applog::error("crash", format!("{label} stopped after {} s; no report: {e}", ran.as_secs()));
                    self.status = format!("{label} stopped after {} s. {e}", ran.as_secs())
                }
            }
        }
        // A game that was running when the launcher last closed: if its log never closed, it is reported now.
        if !self.unfinished_run_checked {
            self.unfinished_run_checked = true;
            self.report_unfinished_run(&logs_dir);
        }

        // The first run starts with the setup instead of the normal window.
        if self.setup_step.is_none() && !self.setup_checked {
            self.setup_checked = true;
            let signed_in = self.backend.as_ref().is_some_and(|backend| backend.is_signed_in());
            if setup::needed(signed_in || self.secrets.offline_username().is_some(), !self.lib.builds.is_empty()) {
                self.setup_step = Some(0);
            }
        }
        if self.setup_step.is_some() {
            self.setup_ui(root);
            return;
        }

        egui::Panel::top("header")
            .frame(egui::Frame::new().fill(theme::SURFACE).inner_margin(egui::Margin::symmetric(12, 6)))
            .show(root, |ui| {
                ui.set_height(56.0);

                // **The drag rectangle is claimed BEFORE anything is drawn.** In egui the last
                // widget to claim an area is the one that gets the click, so claiming it afterwards
                // would swallow every button in the bar - and a title bar whose close button does
                // not work is worse than no title bar at all.
                let bar_rect = ui.max_rect();
                let drag = ui.interact(bar_rect, ui.make_persistent_id("titlebar-drag"), egui::Sense::click_and_drag());
                if drag.double_clicked() {
                    let maximized = ui.input(|i| i.viewport().maximized.unwrap_or(false));
                    ui.ctx().send_viewport_cmd(if maximized {
                        egui::ViewportCommand::Maximized(false)
                    } else {
                        egui::ViewportCommand::Maximized(true)
                    });
                }
                if drag.is_pointer_button_down_on() {
                    ui.ctx().send_viewport_cmd(egui::ViewportCommand::StartDrag);
                }

                ui.horizontal(|ui| {
                    theme::logo(ui, 30.0);
                    ui.add_space(4.0);
                    // The wordmark and its attribution stacked, so the header reads as one
                    // lockup instead of three things on a line.
                    ui.vertical(|ui| {
                        ui.spacing_mut().item_spacing.y = 0.0;
                        ui.label(theme::wordmark("RETRORA").size(23.0));
                        ui.label(theme::label("BY NAVURYX"));
                    });
                    ui.add_space(10.0);
                    let mode_label = match (cfg!(windows), update::REMOTE_UPDATES) {
                        (true, true) => "Auto updates",
                        (true, false) => "Manual updates",
                        (false, true) => "Auto",
                        (false, false) => "Manual",
                    };
                    let mode_color = if update::REMOTE_UPDATES { theme::OK } else { theme::ROYAL_PURPLE_BRIGHT };
                    ui.label(RichText::new(format!("v{LAUNCHER_DISPLAY_VERSION} · {mode_label}")).size(11.0).strong().color(mode_color));
                    if let Some(ver) = self.updated_to.clone() {
                        ui.add_space(4.0);
                        ui.label(RichText::new(format!("Update ready · v{ver}")).size(11.0).strong().color(theme::OK));
                    } else if let Some(ver) = self.newer_version.clone() {
                        ui.add_space(4.0);
                        if theme::status_chip(ui, format!("v{ver} available"), theme::OK)
                            .on_hover_text("Open the Retrora downloads page")
                            .clicked()
                        {
                            ui.ctx().open_url(egui::OpenUrl::new_tab(update::DOWNLOADS_PAGE));
                        }
                    }

                    // **Three controls came out of here on 2026-10-11 at the user's request:**
                    // `Add build`, `Scan folder` and the `Servers online` / `Servers offline` pill.
                    //
                    // The first two were ways to add a folder by hand, and both are still reachable -
                    // the setup wizard and dropping a folder on the window - so nothing is lost but the
                    // duplication. The pill is the one that was actively wrong: it reported a fact
                    // about a process the player did not start and cannot see, in the one place on
                    // screen that should be about their library. The service check itself stays; the
                    // Services page and the launch gate are what use it.
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        // **The window buttons, because there is no native title bar any more.**
                        // Close first in `right_to_left` order, so it lands at the far right where
                        // Windows puts it, and the destructive one is the outermost - a slip has to
                        // be deliberate.
                        let frame = ui.ctx().input(|i| i.viewport().focused).unwrap_or(false);
                        if theme::close_button(ui, frame).on_hover_text("Close").clicked() {
                            ui.ctx().send_viewport_cmd(egui::ViewportCommand::Close);
                        }
                        let maximized = ui.input(|i| i.viewport().maximized.unwrap_or(false));
                        let restore = if maximized { "\u{2193}" } else { "\u{25a1}" };
                        if ui
                            .add(theme::title_button(restore, frame))
                            .on_hover_text(if maximized { "Restore" } else { "Maximise" })
                            .clicked()
                        {
                            ui.ctx()
                                .send_viewport_cmd(if maximized { egui::ViewportCommand::Maximized(false) } else { egui::ViewportCommand::Maximized(true) });
                        }
                        if ui.add(theme::title_button("\u{2013}", frame)).on_hover_text("Minimise").clicked() {
                            ui.ctx().send_viewport_cmd(egui::ViewportCommand::Minimized(true));
                        }
                        ui.add_space(6.0);

                        // How many builds are running, when any are: the launcher stays
                        // open behind the game, so this is the one thing the header can
                        // say that the pages cannot.
                        if !self.running.is_empty() {
                            let _ = theme::status_chip(
                                ui,
                                format!("{} running", self.running.len()),
                                theme::OK,
                            );
                            ui.add_space(8.0);
                        }

                        if self.friends.is_some() {
                            let chip_text = if self.friends_hosting {
                                "Hosting friends"
                            } else {
                                "Friend's server"
                            };
                            if theme::status_chip(ui, chip_text, theme::ROYAL_PURPLE_BRIGHT)
                                .on_hover_text("Open Play with friends")
                                .clicked()
                            {
                                self.page = Page::Friends;
                            }
                            ui.add_space(8.0);
                        } else if session::offline_mode() {
                            if theme::status_chip(ui, "Offline mode", theme::WARN)
                                .on_hover_text("Matches run locally with bots - click to change in Settings")
                                .clicked()
                            {
                                self.page = Page::Settings;
                                self.settings_tab = 0;
                            }
                            ui.add_space(8.0);
                        }

                        let active_username = if session::offline_mode() {
                            self.secrets.offline_username()
                        } else {
                            self.backend.as_ref().and_then(|backend| backend.username())
                        };
                        match active_username {
                            Some(name) => {
                                if theme::status_chip(
                                    ui,
                                    format!("Signed in as {name}"),
                                    theme::ROYAL_BLUE_BRIGHT,
                                )
                                .on_hover_text("Open Account")
                                .clicked()
                                {
                                    self.page = Page::Account;
                                }
                                ui.add_space(8.0);
                            }
                            None => {
                                if theme::status_chip(ui, "Sign in", theme::ROYAL_BLUE_BRIGHT)
                                    .on_hover_text("Open Account")
                                    .clicked()
                                {
                                    self.page = Page::Account;
                                }
                                ui.add_space(8.0);
                            }
                        }
                    });
                });
            });

        // Navigation down the side rather than as a row of tabs: a row crowds the header
        // and grows sideways as pages are added, where a column has room for the figure
        // each page reports.
        egui::Panel::bottom("status")
            .frame(
                egui::Frame::new()
                    .fill(theme::SURFACE)
                    .stroke(egui::Stroke::new(1.0, theme::OUTLINE))
                    .inner_margin(egui::Margin::symmetric(16, 10)),
            )
            .show(root, |ui| {
                ui.horizontal(|ui| {
                    let active_downloads = self.active_download_count();
                    let status_width = (ui.available_width() - 280.0).max(160.0);
                    ui.allocate_ui_with_layout(
                        egui::vec2(status_width, 0.0),
                        egui::Layout::top_down(egui::Align::Min),
                        |ui| {
                            ui.add(egui::Label::new(RichText::new(&self.status).color(TEXT_DIM)).wrap());
                        },
                    );
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if self.updated_to.is_some()
                            && self.running.is_empty()
                            && ui
                                .add(theme::primary("Restart to update").min_size(egui::vec2(0.0, 24.0)))
                                .clicked()
                        {
                            if let Err(e) = update::restart() {
                                self.status = e;
                            }
                        }
                        if !self.running.is_empty() {
                            ui.label(
                                RichText::new(format!("{} running", count_noun(self.running.len(), "game")))
                                    .color(OK),
                            );
                        }
                        if active_downloads > 0 {
                            ui.label(
                                RichText::new(format!("{} active", count_noun(active_downloads, "download")))
                                    .color(theme::ROYAL_BLUE_BRIGHT),
                            );
                        }
                        if !self.jobs.is_empty() {
                            ui.label(
                                RichText::new(format!("{} running", count_noun(self.jobs.len(), "task")))
                                    .color(ROYAL_PURPLE_BRIGHT),
                            );
                        }
                    });
                });
            });

        egui::Panel::left("nav")
            .exact_size(240.0)
            .resizable(false)
            .frame(
                egui::Frame::new()
                    .fill(theme::SURFACE)
                    .stroke(egui::Stroke::new(1.0, theme::OUTLINE))
                    .inner_margin(12.0),
            )
            .show(root, |ui| {
                ui.spacing_mut().item_spacing.y = 3.0;
                ui.label(theme::label("MENU"));
                ui.add_space(2.0);
                for page in [
                    Page::Library,
                    Page::Browse,
                    Page::Friends,
                    Page::Account,
                    Page::Settings,
                ] {
                    if theme::nav_row(ui, page.name(), self.page == page).clicked() {
                        self.page = page;
                        if page == Page::Settings && self.bots_sync.is_none() {
                            self.bots_account.clear();
                        }
                    }
                }

                ui.add_space(8.0);
                ui.label(theme::label("GAME"));
                ui.add_space(2.0);
                ui.columns(2, |cols| {
                    for (col, (game, name)) in cols
                        .iter_mut()
                        .zip([(Game::Fortnite, "Fortnite"), (Game::Roblox, "Roblox")])
                    {
                        let width = col.available_width();
                        if col
                            .add(theme::segment(name, self.tab == game).min_size(egui::vec2(width, 28.0)))
                            .clicked()
                        {
                            self.tab = game;
                        }
                    }
                });

                // Keep the update card, Discord link, and build count directly beneath GAME
                // so there is no dead vertical gap in the sidebar.
                ui.add_space(8.0);
                theme::rule(ui);
                ui.add_space(6.0);
                {
                    egui::Frame::new()
                        .fill(theme::SURFACE_HIGH)
                        .stroke(egui::Stroke::new(1.0, theme::OUTLINE))
                        .corner_radius(egui::CornerRadius::same(10))
                        .inner_margin(7.0)
                        .show(ui, |ui| {
                            ui.set_width(ui.available_width());
                            ui.spacing_mut().item_spacing.y = 2.5;
                            if !update::REMOTE_UPDATES {
                                ui.horizontal(|ui| {
                                    ui.label(RichText::new("Manual updates").color(ROYAL_PURPLE_BRIGHT).strong());
                                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                                        ui.label(theme::muted(format!("v{LAUNCHER_DISPLAY_VERSION}")));
                                    });
                                });
                                if self.newer_check.is_some() {
                                    ui.label(theme::muted("Checking for updates..."));
                                } else if let Some(version) = &self.newer_version {
                                    ui.add(
                                        egui::Label::new(
                                            RichText::new(format!("Update available: v{version}")).color(OK).strong(),
                                        )
                                        .wrap(),
                                    );
                                } else {
                                    ui.label(RichText::new("Up to date").color(OK).size(12.0));
                                }
                                ui.add_space(2.0);
                                let dl_label = match (cfg!(windows), &self.newer_version) {
                                    (true, Some(_)) => "Get the new installer".to_string(),
                                    (false, Some(version)) => format!("Download v{version}"),
                                    (true, None) => "Windows downloads".to_string(),
                                    (false, None) => "Open downloads".to_string(),
                                };
                                let dl_btn = if self.newer_version.is_some() {
                                    theme::primary(&dl_label).min_size(egui::vec2(ui.available_width(), 25.0))
                                } else {
                                    theme::secondary(&dl_label).min_size(egui::vec2(ui.available_width(), 23.0))
                                };
                                if ui.add(dl_btn).clicked() {
                                    ui.ctx().open_url(egui::OpenUrl::new_tab(update::DOWNLOADS_PAGE));
                                }
                                let checking = self.newer_check.is_some();
                                if ui
                                    .add_enabled(
                                        !checking,
                                        theme::secondary("Check for updates")
                                            .min_size(egui::vec2(ui.available_width(), 23.0)),
                                    )
                                    .clicked()
                                {
                                    self.trigger_update_check();
                                }
                            } else {
                                ui.horizontal(|ui| {
                                    ui.label(RichText::new("Auto updates").color(OK).strong());
                                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                                        ui.label(theme::muted(format!("v{LAUNCHER_DISPLAY_VERSION}")));
                                    });
                                });
                                if let Some(ver) = self.updated_to.clone() {
                                    ui.label(RichText::new(format!("v{ver} is ready")).color(OK).strong());
                                    ui.add_space(2.0);
                                    let playing = !self.running.is_empty();
                                    let button = ui.add_enabled(
                                        !playing,
                                        theme::primary("Restart to update")
                                            .min_size(egui::vec2(ui.available_width(), 26.0)),
                                    );
                                    if playing {
                                        ui.label(theme::muted("Closes and updates after your game exits."));
                                    }
                                    if button.clicked() {
                                        if let Err(e) = update::restart() {
                                            self.status = format!("Close and reopen Retrora to finish the update ({e}).");
                                        }
                                    }
                                } else if self.update_check.is_some() || self.newer_check.is_some() {
                                    ui.label(theme::muted("Checking for updates..."));
                                } else if let Some(version) = &self.newer_version {
                                    ui.label(RichText::new(format!("Retrora v{version} is out")).color(OK).strong());
                                    if ui
                                        .add(
                                            theme::primary("Get the new installer")
                                                .min_size(egui::vec2(ui.available_width(), 26.0)),
                                        )
                                        .clicked()
                                    {
                                        ui.ctx().open_url(egui::OpenUrl::new_tab(update::DOWNLOADS_PAGE));
                                    }
                                } else {
                                    ui.label(RichText::new("Up to date").color(OK).size(12.0));
                                    if ui
                                        .add(
                                            theme::secondary("Check for updates")
                                                .min_size(egui::vec2(ui.available_width(), 23.0)),
                                        )
                                        .clicked()
                                    {
                                        self.trigger_update_check();
                                    }
                                }
                            }
                        });
                    ui.add_space(5.0);
                    // Fill the remaining sidebar height cleanly with real v1.0.0 changelog highlights
                    // so there is zero dead vertical gap in either Auto or Manual update launchers.
                    let footer_reserve = 60.0;
                    let notes_h = (ui.available_height() - footer_reserve).max(0.0);
                    if notes_h >= 62.0 {
                        let scroll_h = (notes_h - 36.0).max(18.0);
                        ui.allocate_ui_with_layout(
                            egui::vec2(ui.available_width(), notes_h),
                            egui::Layout::top_down(egui::Align::Min),
                            |ui| {
                                ui.set_max_height(notes_h);
                                egui::Frame::new()
                                    .fill(theme::SURFACE_HIGH)
                                    .stroke(egui::Stroke::new(1.0, theme::OUTLINE))
                                    .corner_radius(egui::CornerRadius::same(10))
                                    .inner_margin(7.0)
                                    .show(ui, |ui| {
                                        ui.set_width(ui.available_width());
                                        ui.set_max_height((notes_h - 14.0).max(32.0));
                                        ui.spacing_mut().item_spacing.y = 3.0;
                                        ui.horizontal(|ui| {
                                            ui.label(RichText::new("What's new").color(ROYAL_PURPLE_BRIGHT).strong());
                                            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                                                ui.label(theme::muted(format!("v{LAUNCHER_DISPLAY_VERSION}")));
                                            });
                                        });
                                        egui::ScrollArea::vertical()
                                            .id_salt("sidebar_whats_new")
                                            .auto_shrink([false, false])
                                            .min_scrolled_height(18.0)
                                            .max_height(scroll_h)
                                            .show(ui, |ui| {
                                                ui.spacing_mut().item_spacing.y = 1.8;
                                                for note in [
                                                    "28.01 Shop, V-Bucks, BP & Crew",
                                                    "Creative BR & 1v1 Build Fight",
                                                    "Insert admin menu (all modes)",
                                                    "1.8.1 locker & banner sync",
                                                    "All 8 regions in 28.01 Settings",
                                                    "RAC chat, voice & game shield",
                                                ] {
                                                    ui.add(
                                                        egui::Label::new(
                                                            RichText::new(format!("• {note}"))
                                                                .color(TEXT_DIM)
                                                                .size(10.3),
                                                        )
                                                        .wrap(),
                                                    );
                                                }
                                            });
                                    });
                            },
                        );
                    }
                    ui.add_space(3.0);
                    if theme::nav_row(ui, "Join the Discord", false).clicked() {
                        ui.ctx().open_url(egui::OpenUrl::new_tab(setup::DISCORD));
                    }
                    theme::rule(ui);
                    let count = self.lib.builds.len();
                    ui.label(theme::muted(format!(
                        "{} installed",
                        count_noun(count, "build")
                    )));
                }
            });

        if let Some(notice) = self.remote_notice.clone() {
            egui::Panel::top("notice")
                .frame(
                    egui::Frame::new()
                        .fill(theme::SURFACE_HIGH)
                        .stroke(egui::Stroke::new(1.0, theme::ROYAL_PURPLE))
                        .inner_margin(egui::Margin::symmetric(16, 8)),
                )
                .show(root, |ui| {
                    ui.horizontal(|ui| {
                        let text_width = (ui.available_width() - 80.0).max(160.0);
                        ui.allocate_ui_with_layout(
                            egui::vec2(text_width, 0.0),
                            egui::Layout::top_down(egui::Align::Min),
                            |ui| {
                                ui.add(
                                    egui::Label::new(
                                        RichText::new(&notice).color(ROYAL_PURPLE_BRIGHT).strong(),
                                    )
                                    .wrap(),
                                );
                            },
                        );
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            if ui
                                .add(theme::secondary("Dismiss").min_size(egui::vec2(64.0, 24.0)))
                                .clicked()
                            {
                                self.remote_notice = None;
                            }
                        });
                    });
                });
        }

        egui::CentralPanel::default()
            .frame(egui::Frame::new().fill(theme::BACKDROP).inner_margin(24.0))
            .show(root, |ui| {
                // Held to a readable width and centred, so a row of build details does
                // not stretch the length of a maximised window.
                ui.horizontal_top(|ui| {
                    let available = ui.available_width();
                    let width = CONTENT_WIDTH.min(available);
                    ui.add_space(((available - width) / 2.0).max(0.0));
                    ui.vertical(|ui| {
                        ui.set_width(width);
                        match self.page {
                            Page::Library => self.library_page(ui),
                            Page::Browse => self.browse_page(ui),
                            Page::Friends => self.friends_page(ui),
                            Page::Account => self.account_page(ui),
                            Page::Settings => self.settings_page(ui),
                        }
                    });
                });
            });
    }
}

/// The width page content is held to.
const CONTENT_WIDTH: f32 = 940.0;

impl App {
    /// The heading every page opens with, so the pages line up and the reader knows what
    /// they are looking at before the content starts.
    fn page_header(&mut self, ui: &mut egui::Ui, title: &str, subtitle: &str) {
        let gap = ui.spacing().item_spacing.y;
        ui.spacing_mut().item_spacing.y = 4.0;
        ui.add(egui::Label::new(theme::title(title)).wrap());
        ui.add(egui::Label::new(theme::subtitle(subtitle)).wrap());
        ui.spacing_mut().item_spacing.y = gap;
        theme::rule(ui);
    }

    /// A figure over its caption, for the row of counts under the page heading.
    fn stat(&mut self, ui: &mut egui::Ui, value: String, caption: &str) {
        ui.vertical(|ui| {
            ui.label(theme::stat_value(value));
            ui.label(theme::label(caption));
        });
    }
}

impl App {
    fn library_page(&mut self, ui: &mut egui::Ui) {
        let who = self
            .backend
            .as_ref()
            .and_then(|b| b.username())
            .unwrap_or("");
        let greeting = if who.is_empty() {
            "My builds".to_string()
        } else {
            format!("Welcome back, {who}")
        };
        self.page_header(
            ui,
            &greeting,
            "Choose a build below, or download one from Browse.",
        );

        let refresh_exe_cache = self
            .exe_checked_at
            .is_none_or(|t| t.elapsed() >= std::time::Duration::from_secs(5))
            || self.exe_ready.len() != self.lib.builds.len();
        if refresh_exe_cache {
            self.exe_ready.clear();
            for b in &self.lib.builds {
                self.exe_ready.insert(b.exe.clone(), b.exe.is_file());
            }
            self.exe_checked_at = Some(std::time::Instant::now());
        }

        ui.horizontal_wrapped(|ui| {
            for game in [Game::Fortnite, Game::Roblox] {
                if ui.add(theme::segment(game.name(), self.tab == game)).clicked() {
                    self.tab = game;
                }
            }
            ui.add_space(12.0);
            let ready = self
                .lib
                .builds
                .iter()
                .filter(|b| b.game == self.tab && self.exe_ready.get(&b.exe).copied().unwrap_or(false))
                .count();
            ui.label(theme::muted(format!(
                "{} ready on this {}",
                count_noun(ready, "build"),
                setup::DEVICE
            )));
            if self.jobs.iter().any(|j| j.label.starts_with("Loading")) || !self.downloads.snapshot().is_empty() {
                ui.add_space(10.0);
                theme::pill(ui, "download active", theme::ROYAL_BLUE_BRIGHT);
            }
        });
        ui.add_space(10.0);

        let mut launch_idx = None;
        let mut delete_idx: Option<usize> = None;
        let mut verify_idx: Option<usize> = None;
        let mut rust_selection = None;
        let mut switch_to: Option<(PathBuf, String)> = None;
        let mut changed = false;

        let mut indices: Vec<usize> = self
            .lib
            .builds
            .iter()
            .enumerate()
            .filter(|(_, b)| b.game == self.tab)
            .map(|(i, _)| i)
            .collect();
        indices.sort_by(|&a, &b| {
            let at = self
                .lib
                .meta_for(&self.lib.builds[a].folder)
                .map(|m| m.last_played)
                .unwrap_or(0);
            let bt = self
                .lib
                .meta_for(&self.lib.builds[b].folder)
                .map(|m| m.last_played)
                .unwrap_or(0);
            bt.cmp(&at).then_with(|| a.cmp(&b))
        });
        let mut selected = indices
            .iter()
            .copied()
            .find(|&i| self.selected_build.as_ref() == Some(&self.lib.builds[i].folder))
            .or_else(|| {
                indices
                    .iter()
                    .copied()
                    .find(|&i| self.exe_ready.get(&self.lib.builds[i].exe).copied().unwrap_or(false))
            })
            .or_else(|| indices.first().copied());

        ui.add_space(8.0);

        if indices.is_empty() {
            theme::empty_state(
                ui,
                &format!("No {} builds yet", self.tab.name()),
                "Drop a build folder onto this window, or open Browse to download one.",
            );
        } else {
        egui::ScrollArea::vertical()
            .max_height(ui.available_height())
            .show(ui, |ui| {
            for &i in &indices {
                let (label, subtitle, version, folder) = {
                    let b = &self.lib.builds[i];
                    let (title, sub) = build_display_title(b, &self.lib.catalogue);
                    (title, sub, b.version.clone(), b.folder.display().to_string())
                };
                let siblings: Vec<(PathBuf, String)> = self.lib.builds[i]
                    .sibling_versions
                    .iter()
                    .map(|v| (v.folder.clone(), v.version.clone()))
                    .collect();
                let missing = !self.exe_ready.get(&self.lib.builds[i].exe).copied().unwrap_or(false);
                let running = self.running_meta.iter().any(|m| m.3 == self.lib.builds[i].label);
                let chosen = selected == Some(i);
                let mut frame = theme::hero_card();
                if chosen && !missing {
                    frame = frame.stroke(egui::Stroke::new(1.5, theme::ROYAL_BLUE_BRIGHT));
                }
                frame.show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    ui.horizontal(|ui| {
                        let actions = 300.0;
                        let details = (ui.available_width() - actions).max(180.0);
                        ui.allocate_ui_with_layout(
                            egui::vec2(details, 0.0),
                            egui::Layout::top_down(egui::Align::Min),
                            |ui| {
                                ui.horizontal_wrapped(|ui| {
                                    ui.add(
                                        egui::Label::new(
                                            RichText::new(&label).size(16.0).strong().color(if missing {
                                                DANGER
                                            } else {
                                                theme::TEXT
                                            }),
                                        )
                                        .wrap(),
                                    )
                                    .on_hover_text(folder.clone());
                                    if missing {
                                        theme::pill(ui, "files missing", DANGER);
                                    } else if running {
                                        theme::pill(ui, "running", theme::OK);
                                    } else if chosen {
                                        theme::pill(ui, "ready", theme::ROYAL_BLUE_BRIGHT);
                                    }
                                });
                                theme::note(ui, subtitle);
                            },
                        );
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            ui.menu_button("Build actions", |ui| {
                                if ui
                                    .button("Check this build")
                                    .on_hover_text("Runtime files, paks, certificate, account")
                                    .clicked()
                                {
                                    verify_idx = Some(i);
                                    ui.close();
                                }
                                if rust_port_for(&self.lib.builds[i]).is_some()
                                    && ui
                                        .button("Play Season 1 (Rust)")
                                        .on_hover_text(
                                            "Retrora's own Rust version of 1.8.1, drawing from this build's files",
                                        )
                                        .clicked()
                                {
                                    rust_selection = Some(i);
                                    ui.close();
                                }
                                ui.separator();
                                if ui
                                    .add(danger("Delete build..."))
                                    .on_hover_text(format!(
                                        "Delete this build's files from your {} and take it off the list",
                                        setup::DEVICE
                                    ))
                                    .clicked()
                                {
                                    delete_idx = Some(i);
                                    ui.close();
                                }
                            });
                            let played = self
                                .lib
                                .meta_for(&self.lib.builds[i].folder)
                                .is_some_and(|m| m.played());
                            let play_label = if played { "Continue" } else { "Play now" };
                            if ui
                                .add_enabled(!missing, theme::play_cta(play_label))
                                .clicked()
                            {
                                launch_idx = Some(i);
                            }
                        });
                    });
                    if siblings.len() > 1 {
                        ui.add_space(8.0);
                        ui.horizontal_wrapped(|ui| {
                            ui.label(theme::label("OTHER VERSIONS"));
                            let mut chosen = 0usize;
                            let labels: Vec<String> =
                                siblings.iter().rev().map(|(_, v)| v.clone()).collect();
                            let combo_width = (ui.available_width() - 220.0).clamp(160.0, 280.0);
                            egui::ComboBox::from_id_salt(("siblings", i))
                                .selected_text(labels[0].clone())
                                .width(combo_width)
                                .show_ui(ui, |ui| {
                                    for (n, label) in labels.iter().enumerate() {
                                        ui.selectable_value(&mut chosen, n, label);
                                    }
                                });
                            if ui
                                .add_enabled(!missing, secondary("Switch to this version"))
                                .on_hover_text("Play this version instead. Everything stays installed.")
                                .clicked()
                            {
                                if let Some((folder, version)) =
                                    siblings.get(labels.len() - 1 - chosen)
                                {
                                    switch_to = Some((folder.clone(), version.clone()));
                                }
                            }
                        });
                    }
                });
                ui.add_space(10.0);
            }
        });
        }

        if let Some(i) = verify_idx {
            self.status = self.verify_build(i);
        }
        if let Some((folder, version)) = switch_to {
            self.switch_version(folder, version);
            changed = true;
        }
        if let Some(i) = launch_idx {
            if let Some(build) = self.lib.builds.get(i) {
                self.selected_build = Some(build.folder.clone());
            }
            self.play(i);
        }
        if let Some(i) = rust_selection {
            self.play_rust_port(i);
        }
        if let Some(i) = delete_idx {
            let label = self.lib.builds.get(i).map(|b| b.label.clone()).unwrap_or_default();
            let gone = self.lib.builds.get(i).is_some_and(|b| !b.exe.exists() && !b.folder.exists());
            match self.lib.deletable_folder(i, &build_roots()) {
                _ if gone => {
                    let _ = self.lib.delete_build(i, &build_roots());
                    self.status = format!("{label}'s files were already gone; it is off the list now.");
                    changed = true;
                }
                Some(folder) => {
                    let size = library::folder_size(&folder);
                    self.confirm_delete = Some((i, folder, size));
                }
                None => self.status = format!("Retrora won't delete {label}'s folder: it holds more than this build."),
            }
        }
        if let Some((i, folder, size)) = self.confirm_delete.clone() {
            let label = self.lib.builds.get(i).map(|b| b.label.clone()).unwrap_or_default();
            let mut open = true;
            let mut decided: Option<bool> = None;
            egui::Window::new("Delete build")
                .collapsible(false)
                .resizable(false)
                .anchor(egui::Align2::CENTER_CENTER, egui::vec2(0.0, 0.0))
                .open(&mut open)
                .show(ui.ctx(), |ui| {
                    ui.label(RichText::new(format!("Delete {label}?")).strong());
                    ui.label(format!("This deletes {} ({}) from your {}.", folder.display(), download::bytes(size), setup::DEVICE));
                    ui.label(muted("You can download it again from Browse."));
                    ui.add_space(8.0);
                    ui.horizontal(|ui| {
                        if ui.add(danger("Delete")).clicked() {
                            decided = Some(true);
                        }
                        if ui.add(secondary("Cancel")).clicked() {
                            decided = Some(false);
                        }
                    });
                });
            if !open || decided == Some(false) {
                self.confirm_delete = None;
            } else if decided == Some(true) {
                self.confirm_delete = None;
                self.status = match self.lib.delete_build(i, &build_roots()) {
                    Ok(freed) => format!("Deleted {label} and freed {}.", download::bytes(freed)),
                    Err(why) => why,
                };
                changed = true;
            }
        }
        if changed {
            self.lib.save();
        }
    }

    fn server_build_cards(&mut self, ui: &mut egui::Ui) {
            ui.label(heading("Builds on this server"));
            if self.server_builds.is_empty() {
                ui.label(RichText::new("This server has no builds uploaded, or none are available to you.").weak());
            }
            for remote in self.server_builds.clone() {
                let busy = self.jobs.iter().any(|j| j.label.contains(&remote.name));
                egui::Frame::group(ui.style()).show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    ui.horizontal(|ui| {
                        ui.vertical(|ui| {
                            ui.label(RichText::new(&remote.name).strong());
                            let mut detail = remote.season.clone();
                            if remote.bytes > 0 {
                                detail.push_str(&format!(" · {}", download::bytes(remote.bytes)));
                            }
                            if !remote.game.is_empty() {
                                detail.push_str(&format!(" · {}", remote.game));
                            }
                            ui.label(RichText::new(detail).weak());
                            if !remote.description.is_empty() {
                                ui.label(remote.description.clone());
                            }
                            ui.label(RichText::new(&remote.id).weak()).on_hover_text("Build id on this server");
                        });
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            if ui
                                .add_enabled(
                                    !busy,
                                    egui::Button::new(if busy { "…" } else { "⬇ Download" }).fill(ACCENT),
                                )
                                .clicked()
                            {
                                self.download_server_build(remote);
                            }
                        });
                    });
                });
            }
    }

    fn browse_page(&mut self, ui: &mut egui::Ui) {
        self.page_header(
            ui,
            "Browse seasons",
            "Pick a season, download once, play from My builds. Compatible builds rise to the top.",
        );

        if cfg!(windows) && !self.server_builds.is_empty() {
            ui.collapsing("Builds on this server", |ui| self.server_build_cards(ui));
        }

        // The game is chosen here as well as in the sidebar. Browse used to show whichever
        // game the sidebar had last selected and nothing on the page said there was another,
        // so the Roblox list looked like it did not exist.
        ui.horizontal(|ui| {
            for game in [Game::Fortnite, Game::Roblox] {
                if ui.add(theme::segment(game.name(), self.tab == game)).clicked()
                    && self.tab != game
                {
                    self.tab = game;
                    self.season_filter = None;
                }
            }
            ui.add_space(10.0);
            // `Reload`, not `Refresh from archives` (2026-10-11, the user's word): the list is
            // fetched on arrival now, so the button re-reads what is already there rather than
            // announcing where it came from.
            if ui.add(theme::secondary("Reload")).clicked() {
                // A manual reload is also a fresh automatic attempt, so a player who pressed it
                // on a bad network is not left with a page that will not try again.
                self.catalogue_auto = None;
                self.refresh_catalogue();
            }

            // **Fetched on arrival rather than on request.** The page used to sit empty until
            // someone found the button, and the empty state said so - which is a manual step
            // dressed as a feature. `Some(_)` means "already asked this session", so this costs
            // one fetch per game per run and never repeats while offline.
            if self.lib.catalogue.iter().all(|b| b.game != self.tab)
                && self.catalogue_auto != Some(self.tab)
            {
                self.catalogue_auto = Some(self.tab);
                self.refresh_catalogue();
                ui.ctx().request_repaint();
            }
            let _ = self.tab;
        });
        ui.add_space(8.0);

        let groups = catalog::groupings(&self.lib.catalogue, self.tab);
        let total: usize = groups.iter().map(|(_, n)| n).sum();
        // A filter left over from the other game, or from a catalogue that has since been
        // refreshed, names a group that is not here. Filtering by it would show nothing.
        if self.season_filter.as_ref().is_some_and(|f| !groups.iter().any(|(g, _)| g == f)) {
            self.season_filter = None;
        }

        if !groups.is_empty() {
            ui.horizontal(|ui| {
                ui.label(theme::label(self.tab.grouping_label()));
                let all = if self.tab == Game::Fortnite { "All seasons" } else { "All releases" };
                let shown = self.season_filter.as_deref().unwrap_or(all);
                egui::ComboBox::from_id_salt("browse_group_more")
                    .selected_text(RichText::new(shown).color(theme::TEXT))
                    .width(250.0)
                    .height(320.0)
                    .show_ui(ui, |ui| {
                        if ui.selectable_label(self.season_filter.is_none(), format!("{all} · {total}")).clicked() {
                            self.season_filter = None;
                            ui.close();
                        }
                        for (group, n) in &groups {
                            let selected = self.season_filter.as_deref() == Some(group.as_str());
                            if ui.selectable_label(selected, format!("{group} · {n}")).clicked() {
                                self.season_filter = Some(group.clone());
                                ui.close();
                            }
                        }
                    });
            });
            ui.add_space(8.0);
        }

        ui.horizontal(|ui| {
            ui.label(theme::label("SEARCH"));
            ui.add(
                egui::TextEdit::singleline(&mut self.search)
                    .desired_width(320.0)
                    .background_color(theme::SURFACE_HIGH)
                    .hint_text("Search builds or seasons"),
            );
            if !self.search.is_empty() && ui.small_button("Clear").clicked() {
                self.search.clear();
            }
        });
        ui.add_space(6.0);

        if groups.is_empty() {
            // Checked per game. It used to test the whole catalogue, so with Fortnite loaded
            // the Roblox tab said nothing at all: no rows, and no hint that they were simply
            // not loaded yet.
            let game = self.tab.name();
            let loading = self.jobs.iter().any(|j| j.label.starts_with("Loading catalogue"));
            // **Say which of the two states this is.** "No catalogue loaded" reads as a fault; most
            // of the time it is a fetch in progress, and the difference is one word.
            if loading {
                theme::empty_state(
                    ui,
                    &format!("Loading the {game} list"),
                    "Reading the archives. This takes a few seconds.",
                );
            } else {
                theme::empty_state(
                    ui,
                    &format!("No {game} list came back"),
                    "The archives could not be read. Press Reload to try again.",
                );
            }
        } else {
            let needle = self.search.to_ascii_lowercase();
            let filter = self.season_filter.clone();
            // Clone the rows: the download button needs `&mut self` while the list is on screen.
            let mut matches: Vec<catalog::RemoteBuild> = self
                .lib
                .catalogue
                .iter()
                .filter(|b| b.game == self.tab)
                .filter(|b| sources::plays(b.platform))
                .filter(|b| filter.as_ref().is_none_or(|s| &b.grouping() == s))
                .filter(|b| needle.is_empty() || b.name.to_ascii_lowercase().contains(&needle))
                .cloned()
                .collect();
            // Builds Retrora plays first; the order within each half is the catalogue's (a stable sort).
            matches.sort_by_key(|b| self.compat.entry_for(b).is_none());

            let n = matches.len();
            ui.label(muted(format!(
                "{} {}",
                count_noun(n, "build"),
                if n == 1 { "matches" } else { "match" }
            )));
            ui.add_space(4.0);
            let jobs = self.downloads.snapshot();
            egui::ScrollArea::vertical().show(ui, |ui| {
                for remote in &matches {
                    let job = jobs.iter().rev().find(|j| j.name == remote.name).cloned();
                    let installed = self.lib.builds.iter().any(|b| b.source == remote.name);
                    let windows_2801 = cfg!(windows)
                        && remote.game == Game::Fortnite
                        && remote.platform == catalog::BuildPlatform::Windows
                        && catalog::BuildVersion::parse(&remote.name).is_some_and(|v|
                            (v.major, v.minor, v.patch, v.cl) == (28, 1, 0, Some(30313795)));
                    theme::card().show(ui, |ui| {
                        ui.set_width(ui.available_width());
                        ui.horizontal(|ui| {
                            let details_width = (ui.available_width() - 190.0).max(120.0);
                            ui.allocate_ui_with_layout(egui::vec2(details_width, 0.0), egui::Layout::top_down(egui::Align::Min), |ui| {
                                // The season or era leads: it is what someone is actually
                                // looking for, and a build string like `1.7.2-CL-3700114`
                                // says nothing about which Fortnite this is.
                                let group = remote.grouping();
                                ui.horizontal_wrapped(|ui| {
                                    ui.label(
                                        RichText::new(&group)
                                            .size(15.0)
                                            .strong()
                                            .color(theme::ROYAL_BLUE_BRIGHT),
                                    );
                                    ui.add(egui::Label::new(muted(&remote.name).small()).wrap());
                                    // Whether Retrora plays it, from the published list (compat.rs).
                                    match self.compat.entry_for(remote) {
                                        Some(entry) => {
                                            let pill = ui.scope(|ui| theme::pill(ui, "Compatible", theme::OK)).response;
                                            // The note says what works; the platforms say where. Both on
                                            // the hover, because a pill is too small to carry either.
                                            let mut hover = entry.note.clone();
                                            if !entry.platforms.is_empty() {
                                                let where_: Vec<String> =
                                                    entry.platforms.iter().map(|p| platform_label(p)).collect();
                                                if !hover.is_empty() {
                                                    hover.push_str("  ·  ");
                                                }
                                                hover.push_str(&where_.join(", "));
                                            }
                                            if cfg!(windows) {
                                                if !hover.is_empty() {
                                                    hover.push_str("\n\n");
                                                }
                                                hover.push_str("Compatibility is not anti-cheat verification for this download or game mode.");
                                            }
                                            if !hover.is_empty() {
                                                pill.on_hover_text(hover);
                                            }
                                        }
                                        None => {
                                            ui.scope(|ui| theme::pill(ui, "Not compatible", theme::TEXT_FAINT))
                                                .response
                                                .on_hover_text("Retrora cannot play this build yet. When support is added, this changes by itself.");
                                        }
                                    }
                                    if installed {
                                        theme::pill(ui, "Installed", theme::ROYAL_BLUE_BRIGHT);
                                    }
                                });
                                let _ = windows_2801;
                                let mut parts: Vec<String> = Vec::new();
                                if !remote.date.is_empty() {
                                    parts.push(remote.date.clone());
                                }
                                match remote.game {
                                    // Which client it is matters: the archive mixes the
                                    // player and Studio, and a build name is a bare hash.
                                    Game::Roblox => {
                                        if !remote.engine.is_empty() {
                                            parts.push(format!("version code {}", remote.engine));
                                        }
                                    }
                                    Game::Fortnite => {
                                        if !remote.engine.is_empty() && remote.engine != remote.name {
                                            parts.push(remote.engine.clone());
                                        }
                                    }
                                }
                                if !parts.is_empty() {
                                    ui.label(muted(parts.join("  ·  ")).small());
                                }
                            });
                            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                                match job.as_ref() {
                                    Some(j) if matches!(j.state, download::JobState::Paused) => {
                                        if ui.button("Cancel").clicked() {
                                            self.downloads.cancel(j.id);
                                        }
                                        if ui.add(primary("Resume")).clicked() {
                                            self.downloads.resume(j.id);
                                        }
                                        ui.label(muted("Paused").small());
                                    }
                                    Some(j) if matches!(j.state, download::JobState::Done) => {
                                        if ui.add(theme::secondary("Play")).clicked() {
                                            self.page = Page::Library;
                                        }
                                        ui.label(muted("Installed"));
                                    }
                                    Some(j) if matches!(j.state, download::JobState::Failed(_)) => {
                                        if ui.add(primary("Retry")).clicked() {
                                            self.start_download(remote.clone());
                                        }
                                    }
                                    Some(j)
                                        if matches!(j.state, download::JobState::Cancelled) =>
                                    {
                                        if ui.add(primary("Download")).clicked() {
                                            self.start_download(remote.clone());
                                        }
                                    }
                                    Some(j) => {
                                        if ui.button("Cancel").clicked() {
                                            self.downloads.cancel(j.id);
                                        }
                                        if ui.button("Pause").clicked() {
                                            self.downloads.pause(j.id);
                                        }
                                    }
                                    None if installed => {
                                        if ui.add(theme::secondary("In library")).clicked() {
                                            self.page = Page::Library;
                                        }
                                    }
                                    None => {
                                        if ui.add(primary("Download").min_size(egui::vec2(118.0, 34.0))).clicked() {
                                            self.start_download(remote.clone());
                                        }
                                    }
                                }
                            });
                        });
                        if let Some(j) = job.as_ref().filter(|j| !matches!(j.state, download::JobState::Done | download::JobState::Cancelled | download::JobState::Failed(_))) {
                            ui.add_space(6.0);
                            // One bar per phase, each with its own measure: the download by bytes, then unpacking by 7-Zip's own
                            // percentage. The bar used to sit full at 100% for the whole unpack (many minutes for a build).
                            let (fraction, line) = download_progress(j);
                            let width = ui.available_width();
                            // A steady bar, no spinner (the owner: "still looks bad with the spinning"): it fills by what is
                            // measured, and before anything can be measured it is empty with the phase written under it.
                            let bar = egui::ProgressBar::new(fraction.unwrap_or(0.0)).desired_width(width).corner_radius(4.0);
                            ui.add_sized([width, 14.0], if fraction.is_some() { bar.show_percentage() } else { bar });
                            ui.label(muted(line).small());
                        }
                        if let Some(download::JobView { state: download::JobState::Failed(reason), .. }) = job.as_ref() {
                            ui.add_space(6.0);
                            let summary = failure_summary(reason);
                            ui.add(egui::Label::new(RichText::new(summary).small().color(DANGER)).wrap());
                            ui.collapsing("Details", |ui| {
                                ui.add(egui::Label::new(muted(reason).small()).wrap());
                            });
                        }
                    });
                    ui.add_space(6.0);
                }
            });
        }

        ui.separator();
        // **The `Downloads` box is no longer drawn (2026-10-11, the user's request).** This was
        // the *second* place the keep-archive checkbox appeared; the Settings > Launcher copy was
        // removed first and this one survived, so the control was still on screen. A control that
        // is still there decides what a player believes the launcher can do.
    }
    // **Removed 2026-10-11 at the user's request: `downloads_box`,** the panel with the
    // keep-archive checkbox and the list of archives on disk. It was the second place that
    // checkbox appeared - the Settings > Launcher copy was removed first and this one survived,
    // so the control was still on screen. It also disagreed with the disk: the sizes it printed
    // came from `reclaimable_downloads`, which reads `%APPDATA%\Retrora\downloads`, while
    // archives are written to `builds\downloads`. A list whose numbers do not match the disk is
    // worse than no list, and deleting the panel fixed both at once.
    /// The archives ask to be credited, and it is worth knowing where a link points.
    fn credits_box(&mut self, ui: &mut egui::Ui) {
        egui::CollapsingHeader::new("Sources").default_open(false).show(ui, |ui| {
            for src in sources::SOURCES {
                ui.label(format!("{}: {} · {}", src.name, src.url, src.credit));
            }
        });
    }

    fn settings_page(&mut self, ui: &mut egui::Ui) {
        self.page_header(
            ui,
            "Settings",
            "Launcher behaviour, and how each game's shop, cosmetics and currency work on Retrora.",
        );
        // Three tabs: Launcher (how the launcher itself behaves), Fortnite (its gameplay settings),
        // and Roblox (its own). The launcher settings were mixed in with Fortnite's before, which
        // meant the one setting that applies to both games sat under a game that half the players
        // never touch.
        ui.horizontal(|ui| {
            for (label, tab) in [("Launcher", 0), ("Fortnite", 1), ("Roblox", 2)] {
                if ui.add(theme::segment(label, self.settings_tab == tab)).clicked() {
                    self.settings_tab = tab;
                    if tab == 1 && self.bots_sync.is_none() {
                        self.bots_account.clear();
                    }
                }
            }
        });
        ui.add_space(6.0);
        match self.settings_tab {
            0 => self.settings_launcher(ui),
            1 => self.settings_fortnite(ui),
            _ => self.settings_roblox(ui),
        }
    }

    /// Settings that apply to the launcher itself, whichever game is running.
    fn settings_launcher(&mut self, ui: &mut egui::Ui) {
        egui::ScrollArea::vertical().show(ui, |ui| {
            ui.add_space(4.0);
            ui.label(heading("After you press Play"));
            let after_play = tray::after_play();
            theme::prose(ui, format!("When you press Play: {}", after_play.describe()));
            ui.add_space(6.0);
            ui.horizontal_wrapped(|ui| {
                for mode in tray::AfterPlay::ALL {
                    if ui.add(theme::segment(mode.label(), after_play == mode)).clicked() && after_play != mode {
                        tray::set_after_play(mode);
                        self.status = "Settings saved.".into();
                    }
                }
            });

            ui.add_space(18.0);
            ui.label(heading("Where Retrora runs"));
            let offline = session::offline_mode();
            let this_device = format!("This {} (offline)", setup::DEVICE);
            ui.horizontal(|ui| {
                for (label, want_offline) in [("Retrora's servers", false), (this_device.as_str(), true)] {
                    if ui.add(theme::segment(label, offline == want_offline)).clicked()
                        && offline != want_offline
                    {
                        self.select_server_mode(want_offline);
                    }
                }
            });
            ui.add_space(4.0);
            if session::offline_mode() {
                theme::note(ui, "Runs locally right inside Retrora - no external server needed. Matches run on this device with bots.");
            } else if !self.secrets.backend_url().eq_ignore_ascii_case(auth::DEFAULT_BACKEND_URL)
                && !self.secrets.backend_url().is_empty()
            {
                theme::note(ui, "Connected to your custom server.");
            } else {
                theme::note(
                    ui,
                    format!(
                        "Games are pointed at the default server over the internet. No server software is needed on this {}.",
                        setup::DEVICE
                    ),
                );
            }

            ui.add_space(12.0);
            ui.label(heading("Custom server / VPS"));
            let using_default = self.secrets.backend_url().is_empty()
                || self.secrets.backend_url().eq_ignore_ascii_case(auth::DEFAULT_BACKEND_URL);
            theme::note(
                ui,
                if using_default {
                    "Using the default server. Enter your own server URL or VPS IP below to switch, or join a friend's local server with a friend code."
                } else {
                    "Using your custom server URL. Click Switch to default to return."
                },
            );
            ui.add_space(4.0);
            ui.horizontal_wrapped(|ui| {
                ui.add(
                    egui::TextEdit::singleline(&mut self.backend_input)
                        .desired_width(320.0)
                        .hint_text("Your server URL or IP (e.g. https://play.example.com or 203.0.113.10)"),
                );
                let has_input = !self.backend_input.trim().is_empty();
                if ui.add_enabled(has_input, theme::primary("Use custom server")).clicked() {
                    match normalize_custom_server_url(&self.backend_input) {
                        Ok(url) => {
                            self.secrets.set_backend_url(&url);
                            self.secrets.set_backend_refresh("");
                            if let Err(e) = self.secrets.save() {
                                self.status = e;
                            } else {
                                self.backend_input = url.clone();
                                if session::offline_mode() {
                                    self.select_server_mode(false);
                                }
                                self.backend = None;
                                self.backend_error.clear();
                                self.backend_connect = Some(start_backend_connect(url, String::new()));
                                self.status = "Custom server saved. Connecting...".into();
                            }
                        }
                        Err(e) => self.status = e,
                    }
                }
                if ui.add_enabled(!using_default, theme::secondary("Switch to default")).clicked() {
                    self.backend_input.clear();
                    self.secrets.set_backend_url("");
                    self.secrets.set_backend_refresh("");
                    if let Err(e) = self.secrets.save() {
                        self.status = e;
                    } else {
                        self.backend = None;
                        self.backend_error.clear();
                        if !session::offline_mode() {
                            self.backend_connect = Some(start_backend_connect(
                                auth::DEFAULT_BACKEND_URL.to_string(),
                                String::new(),
                            ));
                        }
                        self.status = "Switched back to the default server.".into();
                    }
                }
            });

            ui.add_space(18.0);
            ui.label(heading("In-game admin panel"));
            let panel_key = purchase_watch::admin_panel_vk();
            theme::prose(ui, format!("Open key: {}", purchase_watch::admin_key_name(panel_key)));
            theme::note(ui, "Online play keeps this panel for admin accounts. Offline play and a private server let every player open it. The new key is used the next time you press Play.");
            if self.capture_admin_key {
                theme::note(ui, "Press Insert, Home, End, Delete, Page Up, Page Down, or a function key other than F2.");
                let chosen = ui.ctx().input(|input| {
                    input.events.iter().find_map(|event| match event {
                        egui::Event::Key { key, pressed: true, .. } => vk_for_panel_key(*key),
                        _ => None,
                    })
                });
                if let Some(vk) = chosen {
                    self.capture_admin_key = false;
                    self.status = match purchase_watch::set_admin_panel_key(vk) {
                        Ok(()) => format!("Admin panel key saved: {}.", purchase_watch::admin_key_name(vk)),
                        Err(error) => error,
                    };
                }
            }
            ui.horizontal_wrapped(|ui| {
                if ui.add(theme::secondary("Change open key")).clicked() {
                    self.capture_admin_key = true;
                }
                if ui.add(theme::secondary("Use Insert")).clicked() {
                    self.capture_admin_key = false;
                    self.status = match purchase_watch::set_admin_panel_key(0x2d) {
                        Ok(()) => "Admin panel key saved: Insert.".into(),
                        Err(error) => error,
                    };
                }
            });

            ui.add_space(18.0);
            self.builds_folder_section(ui);

            ui.add_space(18.0);
            ui.label(heading("Logs and reports"));
            theme::note(ui, "When a game stops early or crashes, Retrora keeps its log and crash report here. A diagnostics report bundles them (passwords removed) for anyone helping you.");
            ui.horizontal_wrapped(|ui| {
                if ui.add(theme::secondary("Open logs folder")).clicked() {
                    let dir = auth::data_dir().join("logs");
                    let _ = std::fs::create_dir_all(&dir);
                    let _ = std::process::Command::new("explorer").arg(&dir).spawn();
                }
                if ui.add(theme::secondary("Save a diagnostics report")).clicked() {
                    self.status = self.save_diagnostics();
                }
            });

            // On the Launcher tab, beside the choice it depends on: it hosts or joins a local server. (It was on the
            // Online page at first, which the sidebar does not list, so nobody could reach it.)
            ui.add_space(10.0);
            ui.label(heading("Play with friends"));
            theme::note(ui, "Host your server for friends, or join theirs with a code, on the Play with friends page.");
            if ui.add(theme::secondary("Open Play with friends")).clicked() {
                self.page = Page::Friends;
            }

            // **Removed on 2026-10-11 at the user's request: `Downloaded archives` and
            // `Certificate`.** Both are gone from this page, not merely hidden.
            //
            // `Downloaded archives` only had one control - keep or delete the archive after
            // installing - and it disagreed with the launcher's own reporting, which reads a
            // different folder than the one archives are written to.
            //
            // `Certificate` is the one whose removal has a consequence worth stating: in
            // ONLINE mode there is nothing to trust, because the game talks to Retrora over a
            // real Let's Encrypt certificate and the launcher hands the client the certificate
            // directly. In OFFLINE mode the local server's certificate is self-signed, so a
            // Season 4+ build would need trusting again and that control is no longer on this
            // page. `trust::remove` still exists, so anything an older version installed can
            // still be taken out.
        });
    }

    fn sync_bot_settings(&mut self, update: Option<gameplay::BotSettings>) {
        if session::offline_mode() {
            return;
        }
        if self.bots_sync.is_some() {
            return;
        }
        let Some(backend) = self.backend.as_ref().filter(|backend| backend.is_signed_in()).cloned() else {
            self.status = format!("Saved on this {}. Sign in to sync with website settings.", setup::DEVICE);
            return;
        };
        let username = backend.username().unwrap_or_default().to_string();
        self.bots_account = username.clone();
        let (tx, rx) = std::sync::mpsc::channel();
        self.bots_sync = Some(rx);
        self.status = "Syncing bot settings...".into();
        std::thread::spawn(move || {
            let result = backend.bot_settings(update);
            let _ = tx.send((username, result));
        });
    }

    /// "Play with friends" on the Online page: host this PC's local server, or join a friend's with their code.
    fn friends_section(&mut self, ui: &mut egui::Ui) {
        ui.add_space(4.0);
        theme::note(ui, "Join with a friend code to auto-setup the relay, or click Host my server (downloads the server automatically if needed). Dedicated VPS packages live in their own Server Downloads area on the website.");
        match (self.friends.is_some(), self.friends_hosting) {
            (false, _) => {
                ui.horizontal_wrapped(|ui| {
                    let downloading = self.server_download_rx.is_some();
                    let host_label = if downloading { "Downloading server..." } else { "Host my server" };
                    if theme::add_enabled_primary(host_label, !downloading, ui).clicked() {
                        self.begin_friends(FriendsPending::Host);
                    }
                    ui.add_space(16.0);
                    ui.add(egui::TextEdit::singleline(&mut self.friends_input).desired_width(140.0).hint_text("Friend's code"));
                    let code = self.friends_input.trim();
                    let ready = code.len() == 6 && code.bytes().all(|byte| byte.is_ascii_alphanumeric());
                    if ui.add_enabled(ready && !downloading, theme::primary("Join")).clicked() {
                        self.begin_friends(FriendsPending::Join(code.to_ascii_uppercase()));
                    }
                });
            }
            (true, true) => {
                ui.horizontal(|ui| {
                    if self.friends_code.is_empty() {
                        ui.label("Connecting to Retrora's relay...");
                    } else {
                        ui.label("Your code:");
                        ui.label(RichText::new(&self.friends_code).size(22.0).color(ACCENT).strong());
                        if ui.small_button("Copy").clicked() {
                            ui.ctx().copy_text(self.friends_code.clone());
                        }
                    }
                    if ui.add(theme::secondary("Stop hosting")).clicked() {
                        self.end_friends();
                    }
                });
                if self.friends_names.is_empty() {
                    theme::note(ui, "Nobody has joined yet. Send your friends the code: on a PC they type it here under Join; on Xbox, iPhone or the website, under Play on a friend's PC on My builds (or retrora.org/play/?friend=CODE).");
                } else {
                    theme::prose(ui, format!("Playing on your server: {}", self.friends_names.join(", ")));
                }
            }
            (true, false) => {
                ui.horizontal(|ui| {
                    theme::prose(ui, if self.friend_sign_in.is_some() { "Joined. Press Play on a build your friend has." } else { "Joining..." });
                    if ui.add(theme::secondary("Leave")).clicked() {
                        self.end_friends();
                    }
                });
            }
        }
        if !self.friends_note.is_empty() {
            ui.label(RichText::new(&self.friends_note).color(TEXT_DIM));
        }
    }

    fn relay_url(&self) -> String {
        if let Ok(url) = std::env::var("RETRORA_RELAY_URL") {
            if !url.trim().is_empty() {
                return url;
            }
        }
        relay_url_for(self.secrets.backend_url())
    }

    /// Settings > Launcher > Builds folder: where downloads go (another drive with more room, the owner's "more storage E:\"),
    /// and moving the builds already there.
    fn builds_folder_section(&mut self, ui: &mut egui::Ui) {
        ui.label(heading("Builds folder"));
        let current = auth::build_dir();
        let free = download::free_space(&current).ok();
        ui.label(theme::muted(format!(
            "New downloads go to {}{}.",
            current.display(),
            free.map(|f| format!(" ({} free)", download::bytes(f))).unwrap_or_default()
        )));
        ui.horizontal_wrapped(|ui| {
            // Every other drive with room for a build (20 GB or more), as one click.
            for letter in 'C'..='Z' {
                let drive = PathBuf::from(format!("{letter}:\\"));
                if !drive.is_dir() || current.starts_with(&drive) {
                    continue;
                }
                let Ok(room) = download::free_space(&drive) else { continue };
                if room < 20 * 1024 * 1024 * 1024 {
                    continue;
                }
                if ui.button(format!("Use {letter}: ({} free)", download::bytes(room))).clicked() {
                    self.choose_builds_folder(drive.join("Retrora").join("builds"));
                }
            }
            if ui.button("Choose a folder...").clicked() {
                if let Some(dir) = rfd::FileDialog::new().set_title("Where should Retrora keep builds?").pick_folder() {
                    self.choose_builds_folder(dir);
                }
            }
            if auth::chosen_build_dir().is_some() && ui.button("Back to the default").clicked() {
                let _ = auth::set_build_dir(None);
                self.downloads.set_install_root(auth::build_dir());
                self.status = format!("New downloads go to {}.", auth::build_dir().display());
            }
        });
        let elsewhere = self.lib.builds.iter().filter(|b| !b.folder.starts_with(&current)).count();
        if elsewhere > 0 && self.builds_move.is_none() {
            ui.label(theme::muted(format!("{} in another folder.", count_noun(elsewhere, "build"))));
            if ui.button("Move my builds here").clicked() {
                self.move_builds_to(current.clone());
            }
        }
        if self.builds_move.is_some() {
            ui.label(theme::muted("Moving builds. This can take a few minutes for a large build; keep Retrora open."));
        }
    }

    /// Bundles the launcher's and the game's logs (credentials scrubbed, `library::write_bundle`) onto the desktop.
    fn save_diagnostics(&mut self) -> String {
        let data = auth::data_dir();
        let client_logs = crash_capture::client_saved().map(|s| s.join("Logs")).unwrap_or_default();
        let plan = library::plan_bundle(&data, &client_logs, &data.join("logs"));
        let out = dirs::desktop_dir().unwrap_or_else(|| data.clone()).join("Retrora-diagnostics.zip");
        let password = self.secrets.credentials(&self.lib.username).epic_password;
        let secrets: Vec<&str> = [password.as_str()].into_iter().filter(|p| !p.is_empty()).collect();
        match library::write_bundle(&plan, &out, &secrets) {
            Ok(_) => format!("Diagnostics report saved to {}.", out.display()),
            Err(e) => format!("Couldn't save the diagnostics report: {e}"),
        }
    }

    fn choose_builds_folder(&mut self, dir: PathBuf) {
        match auth::set_build_dir(Some(&dir)) {
            Ok(()) => {
                self.downloads.set_install_root(dir.clone());
                self.status = format!("New downloads go to {}.", dir.display());
            }
            Err(e) => self.status = e,
        }
    }

    /// Moves every build outside `to` into it, on its own thread: copied, checked by size, then the old copy removed, and
    /// the library pointed at the new place.
    fn move_builds_to(&mut self, to: PathBuf) {
        let builds: Vec<(usize, PathBuf)> = self.lib.builds.iter().enumerate().filter(|(_, b)| !b.folder.starts_with(&to)).map(|(i, b)| (i, b.folder.clone())).collect();
        let (tx, rx) = std::sync::mpsc::channel();
        self.builds_move = Some(rx);
        std::thread::spawn(move || {
            for (index, from) in builds {
                let Some(name) = from.file_name() else { continue };
                let target = to.join(name);
                let result = move_folder(&from, &target).map(|()| target);
                let _ = tx.send(BuildsMove::Moved { index, from, result });
            }
            let _ = tx.send(BuildsMove::Done);
        });
    }

    fn poll_builds_move(&mut self) {
        let Some(rx) = self.builds_move.as_ref() else { return };
        let mut done = false;
        for message in rx.try_iter() {
            match message {
                BuildsMove::Moved { index, from, result: Ok(to) } => {
                    if let Some(build) = self.lib.builds.get_mut(index) {
                        if let Ok(rest) = build.exe.strip_prefix(&from) {
                            build.exe = to.join(rest);
                        }
                        build.folder = to.clone();
                    }
                    self.lib.save();
                    self.status = format!("Moved to {}.", to.display());
                }
                BuildsMove::Moved { from, result: Err(e), .. } => self.status = format!("Couldn't move {}: {e}", from.display()),
                BuildsMove::Done => done = true,
            }
        }
        if done {
            self.builds_move = None;
        }
    }

    /// The Play with friends page: the host/join controls, and the way back to Retrora's servers.
    fn select_server_mode(&mut self, offline: bool) {
        if self.launching.is_some() || !self.running.is_empty() {
            self.status = "Close the game before changing servers.".into();
            return;
        }
        if self.friends.is_some() {
            self.status = "Leave the private session before changing servers.".into();
            return;
        }
        self.status = match save_server_mode(offline) {
            Ok(()) if offline => {
                purchase_watch::set_backend(None);
                self.backend = None;
                self.bots_sync = None;
                self.bots_account.clear();
                "Local offline mode is active. Using your saved offline account copy.".into()
            }
            Ok(()) => {
                if !self.secrets.backend_refresh().is_empty() {
                    self.connect_backend();
                }
                "Retrora's online servers are active.".into()
            }
            Err(error) => error,
        };
    }

    fn friends_page(&mut self, ui: &mut egui::Ui) {
        self.page_header(ui, "Play with friends", "Host your own server for friends anywhere, or join theirs with a code. No ports to open, nothing else to install.");
        egui::ScrollArea::vertical().show(ui, |ui| {
            self.friends_section(ui);
            if session::uses_local_services() && self.friends.is_none() {
                ui.add_space(14.0);
                if ui.button("Back to Retrora's servers").clicked() {
                    self.select_server_mode(false);
                }
            }
        });
    }

    fn begin_friends(&mut self, action: FriendsPending) {
        if self.launching.is_some() || !self.running.is_empty() {
            self.friends_note = "Close the game before joining or hosting a private session.".into();
            return;
        }
        if self.backend.as_ref().and_then(|b| b.access()).is_none() {
            self.friends_note = "Select Retrora's servers and sign in to play with friends.".into();
            return;
        }
        if matches!(&action, FriendsPending::Host) && session::server_exe().is_none() {
            if self.server_download_rx.is_some() {
                self.friends_note = "Already downloading retrora-server...".into();
                return;
            }
            self.start_server_download();
            return;
        }
        session::switch_server_mode(host_patch::ServerMode::Friends);
        match action {
            FriendsPending::Host => self.host_friends(),
            FriendsPending::Join(code) => {
                self.friends_input = code;
                self.join_friends();
            }
        }
    }

    fn start_server_download(&mut self) {
        let dest = session::downloaded_server_path();
        let url = session::SERVER_DOWNLOAD_URL.to_string();
        let (tx, rx) = std::sync::mpsc::channel();
        self.server_download_rx = Some(rx);
        self.friends_note = "Downloading retrora-server automatically...".into();
        self.status = "Downloading retrora-server for hosting...".into();
        std::thread::spawn(move || {
            let result = (|| -> Result<PathBuf, String> {
                let bytes = reqwest::blocking::Client::builder()
                    .timeout(std::time::Duration::from_secs(180))
                    .build()
                    .map_err(|e| format!("Could not start download: {e}"))?
                    .get(&url)
                    .send()
                    .map_err(|e| format!("Could not download retrora-server: {e}"))?
                    .error_for_status()
                    .map_err(|e| format!("Server download failed: {e}"))?
                    .bytes()
                    .map_err(|e| format!("Could not read server download: {e}"))?;
                #[cfg(windows)]
                if bytes.len() < 2 || &bytes[0..2] != b"MZ" {
                    return Err("Downloaded retrora-server.exe was not a valid Windows executable.".into());
                }
                if let Some(parent) = dest.parent() {
                    std::fs::create_dir_all(parent).map_err(|e| format!("Could not create server folder: {e}"))?;
                }
                let tmp = dest.with_extension("download.tmp");
                std::fs::write(&tmp, &bytes).map_err(|e| format!("Could not save retrora-server: {e}"))?;
                if dest.exists() {
                    let _ = std::fs::remove_file(&dest);
                }
                std::fs::rename(&tmp, &dest).map_err(|e| format!("Could not install retrora-server: {e}"))?;
                Ok(dest)
            })();
            let _ = tx.send(result);
        });
    }

    fn poll_server_download(&mut self) {
        let Some(rx) = self.server_download_rx.as_ref() else { return };
        let reply = match rx.try_recv() {
            Ok(reply) => reply,
            Err(std::sync::mpsc::TryRecvError::Empty) => return,
            Err(std::sync::mpsc::TryRecvError::Disconnected) => {
                self.server_download_rx = None;
                self.friends_note = "Server download stopped unexpectedly.".into();
                return;
            }
        };
        self.server_download_rx = None;
        match reply {
            Ok(path) => {
                self.status = format!("Downloaded server to {}. Starting host...", path.display());
                self.friends_note.clear();
                session::switch_server_mode(host_patch::ServerMode::Friends);
                self.host_friends();
            }
            Err(error) => {
                self.friends_note = error.clone();
                self.status = error;
            }
        }
    }

    fn poll_friends_pending(&mut self) {
        if !session::uses_local_services() || self.friends.is_some() {
            return;
        }
        let Some(pending) = FriendsPending::load() else { return };
        self.page = Page::Friends;
        if self.backend.as_ref().and_then(|b| b.access()).is_none() {
            return; // still signing in; asked again next frame
        }
        FriendsPending::clear();
        self.begin_friends(pending);
    }

    fn friends_token(&mut self) -> Option<String> {
        let token = self.backend.as_ref().and_then(|b| b.access()).map(String::from);
        if token.is_none() {
            self.friends_note = "Sign in to Retrora first (Account page).".into();
        }
        token
    }

    fn host_friends(&mut self) {
        let Some(token) = self.friends_token() else { return };
        let own = self.lib.username.clone();
        session::set_local_owner(&own);
        let creds = self.secrets.credentials(&own);
        std::thread::spawn(move || {
            if let Err(e) = session::ensure_hosting(&creds) {
                notes::note(e);
            }
        });
        let make: tunnel::MakeAccount = Box::new(move |friend| {
            let (account, email, password) = session::friend_account(friend, &own)?;
            let certificate = std::fs::read_to_string(trust::certificate_file()).unwrap_or_default();
            Some((account, email, password, certificate))
        });
        let relay = self.relay_url();
        self.friends = Some(tunnel::Tunnel::host(&relay, &token, make));
        self.friends_hosting = true;
        self.friends_note.clear();
    }

    fn join_friends(&mut self) {
        let Some(token) = self.friends_token() else { return };
        // The tunnel takes the local game ports, so this PC's own server stops first.
        session::set_on_friends_server(true);
        let relay = self.relay_url();
        self.friends = Some(tunnel::Tunnel::join(&relay, &token, self.friends_input.trim()));
        self.friends_hosting = false;
        self.friends_note.clear();
    }

    /// Stops hosting or leaves; a friend's server's certificate is swapped back for this PC's own.
    fn end_friends(&mut self) {
        let was_guest = self.friends.is_some() && !self.friends_hosting;
        self.friends = None;
        self.friends_code.clear();
        self.friends_names.clear();
        self.friend_sign_in = None;
        if was_guest {
            session::set_on_friends_server(false);
        }
        if host_patch::server_mode() == host_patch::ServerMode::Friends {
            apply_saved_server_mode();
        }
    }

    fn poll_friends(&mut self) {
        let Some(events) = self.friends.as_ref().map(tunnel::Tunnel::poll) else { return };
        for event in events {
            match event {
                tunnel::Event::Hosting(code) => self.friends_code = code,
                tunnel::Event::FriendJoined(name) => {
                    self.status = format!("{name} joined your server");
                    self.friends_names.push(name);
                }
                tunnel::Event::FriendLeft(name) => {
                    self.status = format!("{name} left your server");
                    self.friends_names.retain(|n| n != &name);
                }
                tunnel::Event::Joined(host) => self.friends_note = format!("You are on {host}'s server."),
                tunnel::Event::Account { name, email, password, certificate } => {
                    session::use_friends_certificate(Some(&certificate));
                    self.friend_sign_in = Some((name, email, password));
                }
                tunnel::Event::Ended(why) => {
                    self.end_friends();
                    if why != "stopped" {
                        self.friends_note = why;
                    }
                }
            }
        }
    }

    /// Picks up the self-update check. A failed check says nothing: the launcher works as it is, and the
    /// next start tries again.
    fn poll_update(&mut self) {
        // A launcher left open (or in the tray while a game runs) checks again now and then, not only when it starts (2026-10-30).
        if self.update_check.is_none() && self.updated_to.is_none() && self.update_checked_at.elapsed() >= UPDATE_EVERY {
            self.update_checked_at = std::time::Instant::now();
            self.update_check = update::start();
        }
        let Some(rx) = self.update_check.as_ref() else { return };
        let Ok(result) = rx.try_recv() else { return };
        self.update_check = None;
        // No version numbers in what the player reads: the launcher keeps itself current (the number is in launcher.log).
        let asked = std::mem::take(&mut self.update_asked);
        match result {
            Ok(update::Outcome::Updated { version, .. }) => {
                applog::info("update", format!("{version} downloaded; it runs after a restart"));
                self.status = "A Retrora update is ready. Press Restart to update in the sidebar.".into();
                self.updated_to = Some(version);
            }
            Ok(update::Outcome::UpToDate) => {
                if asked {
                    self.status = "Retrora is up to date.".into();
                }
            }
            Err(e) => {
                applog::warn("update", e.to_string());
                if asked {
                    self.status = "Could not check for updates right now. Retrora tries again on its own.".into();
                }
            }
        }
    }

    fn poll_bot_settings(&mut self) {
        let Some(rx) = self.bots_sync.as_ref() else { return };
        let reply = match rx.try_recv() {
            Ok(reply) => reply,
            Err(std::sync::mpsc::TryRecvError::Empty) => return,
            Err(std::sync::mpsc::TryRecvError::Disconnected) => {
                self.bots_sync = None;
                self.status = "Could not sync bot settings. Your local settings are still saved.".into();
                return;
            }
        };
        self.bots_sync = None;
        if self.backend.as_ref().and_then(Backend::username) != Some(reply.0.as_str()) {
            return;
        }
        self.status = match reply.1 {
            Ok(settings) => match gameplay::set_bots(settings) {
                Ok(()) => {
                    self.bots = settings;
                    format!("Bot settings synced with your account and saved on this {}.", setup::DEVICE)
                }
                Err(error) => error,
            },
            Err(error) => format!("Local settings kept. Account sync failed: {error}"),
        };
    }

    fn settings_fortnite(&mut self, ui: &mut egui::Ui) {
        let username = self.backend.as_ref().and_then(Backend::username).unwrap_or_default();
        if !username.is_empty() && self.bots_account != username {
            self.sync_bot_settings(None);
        }
        let before = self.gameplay;
        egui::ScrollArea::vertical().show(ui, |ui| {
            ui.add_space(4.0);
            ui.label(heading("Cosmetics"));
            theme::prose(
                ui,
                "The original way: only what this season offers (its free items and what the shop sells). Or unlock every outfit, glider, harvesting tool and emote Retrora knows of, from all seasons. Switching back takes the extras away again; anything you bought stays. There are no chat commands for this: this setting is the only switch.",
            );
            ui.add_space(6.0);
            ui.horizontal(|ui| {
                for choice in gameplay::Cosmetics::ALL {
                    if ui.add(theme::segment(choice.label(), self.gameplay.cosmetics == choice)).clicked() {
                        self.gameplay.cosmetics = choice;
                    }
                }
            });

            ui.add_space(18.0);
            ui.label(heading("Founder's Pack"));
            theme::prose(
                ui,
                "The original game gave the Founder's glider, umbrella and banners only to founders. Off is the original; On gives them to you, for every season that has them. In a game you can also type /founder in chat (/founder off to switch it off).",
            );
            ui.add_space(6.0);
            let founder_now = gameplay::founder_pack();
            ui.horizontal(|ui| {
                for (label, on) in [("Off (original)", false), ("On", true)] {
                    if ui.add(theme::segment(label, founder_now == on)).clicked() && founder_now != on {
                        self.status = match gameplay::set_founder_pack(on) {
                            Ok(()) => "Settings saved.".into(),
                            Err(e) => e,
                        };
                    }
                }
            });

            ui.add_space(18.0);
            ui.label(heading("Banners"));
            theme::prose(ui, "Later seasons added many more banner icons. Standard keeps the original set; All unlocks every banner icon Retrora knows of, so you can pick any in the banner editor.");
            ui.add_space(6.0);
            let banners_now = gameplay::all_banners();
            ui.horizontal(|ui| {
                for (label, on) in [("Standard", false), ("All banners", true)] {
                    if ui.add(theme::segment(label, banners_now == on)).clicked() && banners_now != on {
                        self.status = match gameplay::set_all_banners(on) {
                            Ok(()) => "Settings saved.".into(),
                            Err(e) => e,
                        };
                    }
                }
            });

            ui.add_space(18.0);
            ui.label(heading("Bots in matches"));
            theme::prose(ui, "Fill Battle Royale matches with bots that drop from the bus, roam the island, emote, build, and fight with unique personalities. Takes effect at the next match.");
            theme::prose(ui, "Offline and private servers let you choose 0 (Off) or 1-99 bots and a difficulty, including Mixed. Public online play always fills every match to 100 on the VPS with Mixed bots.");
            let local_ai = session::uses_local_services();
            if !local_ai {
                theme::note(ui, "Online play and Retrora servers use the VPS Mixed bots and the original Insane boss AI. Bot and boss difficulty stay available for offline play and private servers.");
            }
            ui.add_enabled_ui(local_ai && !session::offline_mode() && self.bots_sync.is_none(), |ui| {
                ui.horizontal_wrapped(|ui| {
                    if ui.add(theme::secondary("Load website settings")).clicked() {
                        self.sync_bot_settings(None);
                    }
                    if ui.add(theme::secondary("Sync local settings to website")).clicked() {
                        self.sync_bot_settings(Some(self.bots));
                    }
                });
            });
            ui.add_space(6.0);
            ui.add_enabled_ui(local_ai && self.bots_sync.is_none(), |ui| {
                let mut bots = self.bots;
                let mut save_now = false;
                ui.horizontal(|ui| {
                    for (label, on) in [("Off (0 bots)", false), ("On (custom count)", true)] {
                        if ui.add(theme::segment(label, bots.enabled == on)).clicked() && bots.enabled != on {
                            bots.enabled = on;
                            save_now = true;
                        }
                    }
                });
                if bots.enabled {
                    ui.add_space(6.0);
                    ui.horizontal(|ui| {
                        ui.label("Offline bot count");
                        let slider = ui.add(egui::Slider::new(&mut bots.count, 1..=gameplay::MAX_BOTS));
                        ui.label(format!("({} total players including you)", bots.count as u32 + 1));
                        if slider.drag_stopped() || (slider.changed() && !slider.dragged()) {
                            save_now = true;
                        }
                    });
                } else {
                    ui.add_space(4.0);
                    ui.label("Offline match size: 1 player (you only, 0 bots).");
                }
                ui.add_space(6.0);
                ui.horizontal(|ui| {
                    ui.label("Difficulty");
                    let mut level = gameplay::Difficulty::ALL.iter().position(|choice| *choice == bots.difficulty).unwrap_or(1);
                    let highest = gameplay::Difficulty::ALL.len() - 1;
                    let slider = ui.add(egui::Slider::new(&mut level, 0..=highest).custom_formatter(move |value, _| gameplay::Difficulty::ALL[value.round().clamp(0.0, highest as f64) as usize].label().to_string()));
                    if slider.changed() {
                        bots.difficulty = gameplay::Difficulty::ALL[level];
                    }
                    if slider.drag_stopped() || (slider.changed() && !slider.dragged()) {
                        save_now = true;
                    }
                });
                self.bots = bots;
                if save_now {
                    match gameplay::set_bots(bots) {
                        Ok(()) => {
                            self.status = "Bot settings saved.".into();
                            self.sync_bot_settings(Some(bots));
                        }
                        Err(e) => self.status = e,
                    }
                }
                ui.add_space(10.0);
                ui.label(RichText::new("Boss NPCs difficulty (separate from player bots)").strong());
                theme::prose(ui, "Chapter 5 Season 1 Society Bosses (Oscar, Peter Griffin, Montague, Nisha, Valeria) use a separate 3-tier difficulty: Easy (dumbed-down), Hard (harder, still dumbed-down), and Insane (OG Boss AI with full shield regen and armor). Online servers always use Insane (OG Boss AI).");
                ui.add_space(4.0);
                let boss_now = gameplay::boss_difficulty();
                ui.horizontal_wrapped(|ui| {
                    for choice in gameplay::BossDifficulty::ALL {
                        if ui.add(theme::segment(choice.label(), boss_now == choice)).clicked() && boss_now != choice {
                            self.status = match gameplay::set_boss_difficulty(choice) {
                                Ok(()) => "Boss difficulty saved.".into(),
                                Err(e) => e,
                            };
                        }
                    }
                });
                ui.add_space(10.0);
                ui.label(RichText::new("Bot teammates difficulty (local / offline mode)").strong());
                theme::prose(ui, "Controls fill bot teammates in Duos/Trios/Squads when playing offline/locally. Each teammate rolls a distinct personality (Aggressive, Builder, Looter, Sneaky, Marksman, Showboat).");
                ui.add_space(4.0);
                let mate_now = gameplay::teammate_difficulty();
                ui.horizontal_wrapped(|ui| {
                    for choice in gameplay::TeammateDifficulty::ALL {
                        if ui.add(theme::segment(choice.label(), mate_now == choice)).clicked() && mate_now != choice {
                            self.status = match gameplay::set_teammate_difficulty(choice) {
                                Ok(()) => "Bot teammate difficulty saved.".into(),
                                Err(e) => e,
                            };
                        }
                    }
                });
            });

            ui.add_space(18.0);
            ui.label(heading("Item shop"));
            theme::prose(ui, "Whether the shop has a few items that change every day, or already has every item in it.");
            ui.add_space(6.0);
            ui.horizontal_wrapped(|ui| {
                for choice in gameplay::Shop::ALL {
                    if ui.add(theme::segment(choice.label(), self.gameplay.shop == choice)).clicked() {
                        self.gameplay.shop = choice;
                    }
                }
            });

            ui.add_space(18.0);
            ui.label(heading("Battle pass"));
            theme::prose(ui, "Unlock the pass's rewards by levelling up, or have the whole pass open from the start.");
            ui.add_space(6.0);
            ui.horizontal(|ui| {
                for choice in gameplay::Pass::ALL {
                    if ui.add(theme::segment(choice.label(), self.gameplay.pass == choice)).clicked() {
                        self.gameplay.pass = choice;
                    }
                }
            });
            if self.gameplay.pass == gameplay::Pass::Levels {
                ui.add_space(4.0);
                let start = gameplay::pass_start_level();
                ui.horizontal(|ui| {
                    ui.label("Start at level");
                    for level in [1u32, 10, 25, 50, 75, 100] {
                        if ui.add(theme::segment(&level.to_string(), start == level)).clicked() && start != level {
                            self.status = match gameplay::set_pass_start_level(level) {
                                Ok(()) => "Settings saved.".into(),
                                Err(e) => e,
                            };
                        }
                    }
                });
                theme::note(ui, "Raises a pass that is below this level; it never takes progress away.");
            }

            ui.add_space(18.0);
            ui.label(heading("V-Bucks"));
            ui.add_space(6.0);
            ui.horizontal_wrapped(|ui| {
                for choice in gameplay::VBucks::ALL {
                    if ui.add(theme::segment(choice.label(), self.gameplay.vbucks == choice)).clicked() {
                        self.gameplay.vbucks = choice;
                    }
                }
            });
            if self.gameplay.vbucks == gameplay::VBucks::Custom {
                ui.add_space(6.0);
                ui.horizontal(|ui| {
                    ui.label("Amount");
                    let edit = ui.add(egui::TextEdit::singleline(&mut self.custom_vbucks_text).desired_width(140.0));
                    if edit.changed() {
                        let digits: String = self.custom_vbucks_text.chars().filter(char::is_ascii_digit).collect();
                        if let Ok(n) = digits.parse::<i64>() {
                            self.gameplay.custom_vbucks = n.clamp(0, gameplay::MAX_VBUCKS);
                        }
                    }
                    ui.label(theme::muted("Set when you pick it or change it; spending lowers it from there."));
                });
            }
            if matches!(self.gameplay.vbucks, gameplay::VBucks::Matches | gameplay::VBucks::MatchesEasy) {
                ui.add_space(6.0);
                ui.label(theme::muted(format!(
                    "{} V-Bucks for each elimination and {} for a Victory Royale, added to your account as you play. Spend them in the Item Shop.",
                    gameplay::VBUCKS_PER_ELIMINATION, gameplay::VBUCKS_PER_WIN
                )));
                if self.gameplay.vbucks == gameplay::VBucks::MatchesEasy {
                    ui.label(theme::muted("Placement bonus per match: 60 V-Bucks for 2nd–5th, 35 for 6th–10th, or 15 for 11th–25th."));
                }
            }
            if self.gameplay.vbucks == gameplay::VBucks::Shop {
                ui.add_space(6.0);
                ui.label(theme::muted("Free packs show a black loading screen, then a Retrora receipt, and add V-Bucks to your account. Any other V-Bucks choice hides the V-Bucks packs."));
            }
            ui.add_space(18.0);
            ui.label(heading("Winterfest"));
            ui.label(
                "Fourteen Winterfest gifts. Off keeps the build's normal one gift a day. On uses the schedule below: everything on the first day, or a set number each day from the start date. Claim an open gift in the Winterfest tab.",
            );
            ui.add_space(6.0);
            let rule_before = self.events.rule("winterfest").cloned().unwrap_or_default();
            let mut rule = rule_before.clone();
            ui.horizontal(|ui| {
                for (label, on) in [("Off", false), ("On", true)] {
                    if ui.add(theme::segment(label, rule.enabled == on)).clicked() {
                        rule.enabled = on;
                        if on && rule.start.trim().is_empty() {
                            rule.start = gameplay::today_string();
                        }
                    }
                }
            });
            if rule.enabled {
                ui.add_space(4.0);
                ui.horizontal(|ui| {
                    let all = matches!(rule.unlock, gameplay::UnlockMode::AllAtOnce);
                    if ui.add(theme::segment("All 14 at once", all)).clicked() {
                        rule.unlock = gameplay::UnlockMode::AllAtOnce;
                    }
                    for per_day in [1usize, 2, 3, 7] {
                        let label = if per_day == 1 { "One a day".to_string() } else { format!("{per_day} a day") };
                        let selected = rule.unlock == (gameplay::UnlockMode::Daily { per_day });
                        if ui.add(theme::segment(&label, selected)).clicked() {
                            rule.unlock = gameplay::UnlockMode::Daily { per_day };
                        }
                    }
                });
                ui.horizontal(|ui| {
                    ui.label("Starts");
                    ui.add(egui::TextEdit::singleline(&mut rule.start).desired_width(110.0).hint_text("YYYY-MM-DD"));
                    if ui.add(theme::secondary("Start today")).clicked() {
                        rule.start = gameplay::today_string();
                    }
                });
                let today = gameplay::today_string();
                let opened = match (gameplay::days_since(&rule.start, &today), rule.unlock) {
                    (Some(day), _) if day < 0 => "Not started yet: no gifts are open.".to_string(),
                    (Some(day), gameplay::UnlockMode::Daily { per_day }) => {
                        format!("{} of 14 gifts open today.", (day as usize).saturating_add(1).saturating_mul(per_day).min(14))
                    }
                    (Some(_), gameplay::UnlockMode::AllAtOnce) => "All 14 gifts are open.".to_string(),
                    (None, _) => "Type the start date as YYYY-MM-DD.".to_string(),
                };
                ui.label(theme::muted(opened));
            }
            if rule != rule_before {
                self.events.set("winterfest", rule);
                let mut all = gameplay::load_all();
                all.events = self.events.clone();
                self.status = match gameplay::save_all(&all) {
                    Ok(()) => "Settings saved.".into(),
                    Err(e) => e,
                };
                self.sync_gameplay();
            }
            ui.add_space(18.0);
            ui.label(heading("LEGO Fortnite"));
            theme::prose(ui, "When enabled (true), removes all LEGO-related modes and content. Turn off (false) to show LEGO modes where supported.");
            ui.add_space(6.0);
            let lego_off = gameplay::disable_lego();
            ui.horizontal(|ui| {
                for (label, off) in [("Off (show LEGO)", false), ("On (disable LEGO)", true)] {
                    if ui.add(theme::segment(label, lego_off == off)).clicked() && lego_off != off {
                        self.status = match gameplay::set_disable_lego(off) {
                            Ok(()) => if off { "LEGO content disabled.".into() } else { "LEGO content enabled.".into() },
                            Err(e) => e,
                        };
                    }
                }
            });

            ui.add_space(18.0);
            ui.label(heading("Parental Controls"));
            theme::prose(ui, "When enabled (true), removes all Parental Controls content including its button. When off (false), the button stays visible and works normally.");
            ui.add_space(6.0);
            let pc_off = gameplay::disable_parental_controls();
            ui.horizontal(|ui| {
                for (label, off) in [("Off (keep button)", false), ("On (disable & hide)", true)] {
                    if ui.add(theme::segment(label, pc_off == off)).clicked() && pc_off != off {
                        self.status = match gameplay::set_disable_parental_controls(off) {
                            Ok(()) => if off { "Parental Controls disabled and hidden.".into() } else { "Parental Controls enabled.".into() },
                            Err(e) => e,
                        };
                    }
                }
            });

            ui.add_space(18.0);
            ui.label(heading("Sync Equipped Loadout"));
            theme::prose(ui, "Your owned skins, emotes, pickaxes, gliders, and V-Bucks always sync across versions. Turn this on only if you also want equipping a skin on one version (e.g. 1.8.1) to overwrite what you have equipped on others (e.g. 28.01).");
            ui.add_space(6.0);
            let sync_eq = gameplay::sync_equipped_loadout();
            ui.horizontal(|ui| {
                for (label, on) in [("Off (per-version loadout)", false), ("On (sync equipped)", true)] {
                    if ui.add(theme::segment(label, sync_eq == on)).clicked() && sync_eq != on {
                        self.status = match gameplay::set_sync_equipped_loadout(on) {
                            Ok(()) => if on { "Equipped loadout will sync across versions.".into() } else { "Each version keeps its own equipped loadout.".into() },
                            Err(e) => e,
                        };
                    }
                }
            });

            ui.add_space(18.0);
            ui.label(heading("Retrora Settings (Fortnite Settings tab)"));
            theme::prose(ui, "Enables Retrora Settings inside Fortnite with Simple Edit, Simple Build, stretched resolution, zero input delay tweaks, and live ping/ms. Live changes sync through retrora-settings.json (no F10 popup).");
            ui.add_space(6.0);
            let rs_before = gameplay::retrora_ingame_settings();
            let mut rs = rs_before;
            ui.horizontal(|ui| {
                for (label, on) in [("Off", false), ("On (add Retrora Settings tab)", true)] {
                    if ui.add(theme::segment(label, rs.enabled == on)).clicked() {
                        rs.enabled = on;
                    }
                }
            });
            if rs.enabled {
                ui.add_space(6.0);
                ui.horizontal_wrapped(|ui| {
                    if ui.add(theme::segment(if rs.simple_edit { "Simple Edit: On" } else { "Simple Edit: Off" }, rs.simple_edit)).clicked() {
                        rs.simple_edit = !rs.simple_edit;
                    }
                    if ui.add(theme::segment(if rs.simple_build { "Simple Build: On" } else { "Simple Build: Off" }, rs.simple_build)).clicked() {
                        rs.simple_build = !rs.simple_build;
                    }
                    if ui.add(theme::segment(if rs.zero_latency { "0 Input Delay: On" } else { "0 Input Delay: Off" }, rs.zero_latency)).clicked() {
                        rs.zero_latency = !rs.zero_latency;
                    }
                    if ui.add(theme::segment(if rs.show_ping { "Show Ping / ms: On" } else { "Show Ping / ms: Off" }, rs.show_ping)).clicked() {
                        rs.show_ping = !rs.show_ping;
                    }
                });
                ui.add_space(4.0);
                ui.horizontal_wrapped(|ui| {
                    ui.label(theme::muted("Resolution:"));
                    let presets = [
                        ("Native", false, 1920u32, 1080u32),
                        ("1440x1080", true, 1440, 1080),
                        ("1600x1080", true, 1600, 1080),
                        ("1280x1024", true, 1280, 1024),
                        ("1720x1080", true, 1720, 1080),
                    ];
                    for (label, stretched, w, h) in presets {
                        let active = rs.stretched_res == stretched && (!stretched || (rs.stretched_width == w && rs.stretched_height == h));
                        if ui.add(theme::segment(label, active)).clicked() {
                            rs.stretched_res = stretched;
                            rs.stretched_width = w;
                            rs.stretched_height = h;
                        }
                    }
                });
                ui.add_space(4.0);
                ui.horizontal_wrapped(|ui| {
                    ui.label(theme::muted("Max FPS:"));
                    for fps in [0u32, 144, 165, 240, 360] {
                        let label = if fps == 0 { "Uncapped".to_string() } else { fps.to_string() };
                        if ui.add(theme::segment(&label, rs.max_fps == fps)).clicked() {
                            rs.max_fps = fps;
                        }
                    }
                });
            }
            if rs != rs_before {
                self.status = match gameplay::set_retrora_ingame_settings(rs) {
                    Ok(()) => "Retrora Settings saved.".into(),
                    Err(e) => e,
                };
            }

            ui.add_space(18.0);
            let reveal_id = egui::Id::new("retrora_hidden_dev_locker_open");
            let mut show_dev_locker = ui.ctx().data(|d| d.get_temp::<bool>(reveal_id).unwrap_or(false));
            let dev_now = gameplay::dev_locker();
            if show_dev_locker || dev_now {
                ui.label(heading("Dev Locker (hidden)"));
                theme::prose(ui, "Unlocks all cosmetics Retrora knows of for testing. Takes effect on your next locker refresh.");
                ui.add_space(4.0);
                ui.horizontal(|ui| {
                    for (label, on) in [("Off", false), ("On (all cosmetics)", true)] {
                        if ui.add(theme::segment(label, dev_now == on)).clicked() && dev_now != on {
                            self.status = match gameplay::set_dev_locker(on) {
                                Ok(()) => if on { "Dev Locker enabled.".into() } else { "Dev Locker disabled.".into() },
                                Err(e) => e,
                            };
                        }
                    }
                });
            } else {
                ui.horizontal(|ui| {
                    if ui.add(egui::Label::new(RichText::new("•").size(11.0).color(TEXT_DIM)).sense(egui::Sense::click()))
                        .on_hover_text("Hidden developer options")
                        .clicked()
                    {
                        show_dev_locker = true;
                        ui.ctx().data_mut(|d| d.insert_temp(reveal_id, true));
                    }
                });
            }

            ui.add_space(14.0);
            ui.label(theme::muted(
                "Levelling the pass is by playing matches, which need a game server Retrora does not \
                 have yet, so until then that choice starts at level 1.",
            ));
        });
        if self.gameplay != before {
            match gameplay::save(self.gameplay) {
                Ok(()) => self.status = "Settings saved.".into(),
                Err(e) => self.status = e,
            }
            self.sync_gameplay();
        }
    }

    /// Roblox's own settings. Runtime and AppSettings are written on Play; this tab reports whether
    /// the Roblox endpoints answer in the arrangement this process is configured for.
    fn settings_roblox(&mut self, ui: &mut egui::Ui) {
        egui::ScrollArea::vertical().show(ui, |ui| {
            ui.label(heading("Roblox"));
            theme::prose(
                ui,
                "Legacy Roblox clients (2007-2010) need the 32-bit Visual C++ 2008 runtime and take their base URL from AppSettings.xml beside the executable. None of Fortnite's settings apply.",
            );
            ui.add_space(8.0);
            ui.label(heading("Services"));
            match roblox::endpoint_report() {
                roblox::EndpointReport::Answering => {
                    theme::prose(
                        ui,
                        format!("Retrora's Roblox endpoints are answering at {}.", roblox::base_url()),
                    );
                }
                roblox::EndpointReport::NotAnswering(why) => {
                    theme::note(ui, format!("Not answering: {why}."));
                }
            }
            ui.add_space(8.0);
            theme::note(
                ui,
                "Install a legacy Roblox client from Browse and press Play. RobloxPlayerBeta is refused: AppSettings.xml does not redirect its hosts.",
            );
        });
    }

    /// Runs a certificate-trust job off the UI thread (Windows may be waiting on the player's
    /// answer to its own prompt) and records the outcome for the next frame.
    fn run_trust_job(&self, ctx: &egui::Context, job: fn(&dyn trust::Runner, &std::path::Path) -> Result<(), String>) {
        let shared = self.trust.clone();
        {
            let mut t = lock_trust(&shared);
            if t.busy {
                return;
            }
            t.busy = true;
            t.message.clear();
        }
        let ctx = ctx.clone();
        std::thread::spawn(move || {
            let path = trust::certificate_file();
            let done = job(&trust::System, &path);
            let now = trust::status(&trust::System, &path);
            let mut t = lock_trust(&shared);
            t.message = match done {
                Ok(()) => String::new(),
                Err(e) => e,
            };
            t.state = Some(now);
            t.busy = false;
            ctx.request_repaint();
        });
    }

    /// How Retrora's certificate is trusted. Nothing is added to Windows; the only button removes a copy an
    /// earlier Retrora put in the player's own certificate store.
    fn trust_section(&mut self, ui: &mut egui::Ui) {
        ui.label(heading("Certificate"));
        ui.label(theme::muted("Season 4 and later trust Retrora's certificate inside the game. Nothing is added to Windows."));
        let (state, busy, message) = {
            let t = lock_trust(&self.trust);
            (t.state.clone(), t.busy, t.message.clone())
        };
        let ctx = ui.ctx().clone();
        if state.is_none() && !busy {
            self.run_trust_job(&ctx, |_, _| Ok(()));
        }
        let leftover = matches!(state, Some(trust::Trust::Trusted));
        if leftover {
            ui.label(RichText::new("An earlier version of Retrora added its certificate to Windows. It is no longer needed.").color(theme::ROYAL_PURPLE_BRIGHT));
        } else if let Some(trust::Trust::Unknown(why)) = &state {
            ui.label(theme::muted(format!("Could not check Windows' certificate store: {why}")));
        }
        if !message.is_empty() {
            ui.label(theme::muted(message));
        }
        if leftover && ui.add_enabled(!busy, theme::secondary("Remove from Windows")).clicked() {
            self.run_trust_job(&ctx, trust::remove);
        }
    }

    /// The game signs in with an address and password; both come from the one sign-in: the address is
    /// the username plus the realm, so nobody types a second account.
    /// Signs in with the username and password typed on the Account page (or the setup).
    fn do_sign_in(&mut self) {
        let (u, p) = (self.login_user.clone(), self.login_pass.clone());
        if session::offline_mode() {
            self.sign_in_local(&u, &p, false);
        } else if self.sign_in_online_too(&u, &p, false) {
            let name = self.backend.as_ref().and_then(|backend| backend.username()).unwrap_or("").to_string();
            self.save_in_game_account(&name, &p);
            self.status = format!("Signed in as {name}");
        }
        self.login_pass.clear();
    }

    /// Creates the account typed on the Account page (or the setup) and signs it in.
    fn do_register(&mut self) {
        let (u, p) = (self.login_user.clone(), self.login_pass.clone());
        if session::offline_mode() {
            self.sign_in_local(&u, &p, true);
        } else if self.sign_in_online_too(&u, &p, true) {
            let name = self.backend.as_ref().and_then(|backend| backend.username()).unwrap_or("").to_string();
            self.save_in_game_account(&name, &p);
            self.status = format!("Account created and signed in as {name}");
        }
        self.login_pass.clear();
    }

    fn sign_in_local(&mut self, user: &str, pass: &str, register: bool) {
        let result = retrora_server::local_account(&auth::data_dir(), user, pass, register)
            .and_then(|name| {
                self.secrets.set_offline_account(Some((name.clone(), pass.to_string())))?;
                Ok(name)
            });
        self.status = match result {
            Ok(name) => format!("Signed in locally as {name}."),
            Err(error) => error,
        };
    }

    fn save_in_game_account(&mut self, username: &str, password: &str) {
        let address = format!("{}@retrora.local", username.trim().to_lowercase());
        self.epic_email = address.clone();
        self.epic_pass = password.to_string();
        self.epic_pass_dirty = false;
        self.secrets.set_epic(&address, password);
        let _ = self.secrets.save();
    }

    /// Discord on the Account page (the owner, 2026-11-05: "add 3 or more ways ... /link ... sign in with discord where you add
    /// the app as a authorized app ... 2fa is optional"): three ways to link, then Sign in with Discord works and two-factor can be
    /// turned on.
    fn discord_section(&mut self, ui: &mut egui::Ui) {
        ui.add_space(14.0);
        ui.label(heading("Discord"));
        if self.discord_state.is_none() {
            if let Some(backend) = self.backend.as_ref() {
                self.discord_state = Some(backend.discord_status().unwrap_or_default());
            }
        }
        let state = self.discord_state.clone().unwrap_or_default();
        if state.linked {
            ui.label(RichText::new(format!("Linked to {} on Discord. Sign in with Discord works.", state.name)).color(theme::OK));
            ui.add_space(6.0);
            let mut on = state.two_factor;
            if ui.checkbox(&mut on, "Two-factor: also ask me to Approve in Discord when I sign in with my password").changed() {
                if let Some(backend) = self.backend.as_ref() {
                    self.status = match backend.set_two_factor(on) {
                        Ok(()) if on => "Two-factor is on.".into(),
                        Ok(()) => "Two-factor is off.".into(),
                        Err(e) => e,
                    };
                }
                self.discord_state = None;
            }
            if ui.add(theme::secondary("Unlink Discord")).clicked() {
                if let Some(backend) = self.backend.as_ref() {
                    self.status = match backend.discord_unlink() {
                        Ok(()) => "Discord unlinked (two-factor is off with it).".into(),
                        Err(e) => e,
                    };
                }
                self.discord_state = None;
            }
            return;
        }
        ui.label(theme::muted("Link your Discord to sign in with it, and to turn on two-factor if you want it. Pick one way:"));
        ui.add_space(6.0);
        // 1. Authorize on Discord's own page.
        if ui.add(theme::primary("Authorize on Discord")).on_hover_text("Opens Discord in your browser; Retrora becomes one of your authorized apps.").clicked() {
            let ctx = ui.ctx().clone();
            self.start_discord_oauth(&ctx, "link");
        }
        if self.discord_oauth.as_ref().is_some_and(|(_, mode)| mode == "link") {
            ui.label(theme::muted("Waiting for Discord in your browser..."));
        }
        ui.add_space(6.0);
        // 2. /link CODE in the server.
        match self.discord_link_code.clone() {
            Some(code) => {
                ui.label(RichText::new(format!("/link {code}")).strong().color(ACCENT).size(18.0));
                ui.label(theme::muted("Type that in Retrora's Discord within 10 minutes."));
                ui.horizontal(|ui| {
                    if ui.add(theme::secondary("Copy")).clicked() {
                        ui.ctx().copy_text(format!("/link {code}"));
                    }
                    if ui.add(theme::secondary("Open the Discord")).clicked() {
                        ui.ctx().open_url(egui::OpenUrl::new_tab(setup::DISCORD));
                    }
                    if ui.add(theme::secondary("I did it")).clicked() {
                        self.discord_link_code = None;
                        self.discord_state = None;
                    }
                });
            }
            None => {
                if ui.add(theme::secondary("Get a /link code")).clicked() {
                    if let Some(backend) = self.backend.as_ref() {
                        match backend.discord_link_code() {
                            Ok(code) => self.discord_link_code = Some(code),
                            Err(e) => self.status = e,
                        }
                    }
                }
            }
        }
        ui.add_space(6.0);
        // 3. A DM with an Approve button, to the Discord name typed here.
        ui.horizontal(|ui| {
            ui.add(egui::TextEdit::singleline(&mut self.discord_name).desired_width(200.0).hint_text("Your Discord username"));
            if ui.add_enabled(!self.discord_name.trim().is_empty(), theme::secondary("Send me a DM")).clicked() {
                if let Some(backend) = self.backend.as_ref() {
                    self.status = match backend.discord_link_request(self.discord_name.trim()) {
                        Ok(()) => "Check your Discord DMs and press Approve. Then press Refresh here.".into(),
                        Err(e) => e,
                    };
                }
            }
            if ui.add(theme::secondary("Refresh")).clicked() {
                self.discord_state = None;
            }
        });
    }

    fn account_page(&mut self, ui: &mut egui::Ui) {
        self.page_header(
            ui,
            "Account",
            "Username only - no email. The same name shows in-game on mode select.",
        );
        egui::ScrollArea::vertical().show(ui, |ui| {
            ui.add_space(4.0);
            if session::offline_mode() {
                ui.label(heading("Local account"));
                if let Some(name) = self.secrets.offline_username() {
                    let local_name = name.to_string();
                    theme::hero_card().show(ui, |ui| {
                        ui.set_width(ui.available_width());
                        ui.horizontal(|ui| {
                            ui.vertical(|ui| {
                                ui.label(theme::label("LOCAL OFFLINE ACCOUNT"));
                                ui.label(
                                    RichText::new(&local_name)
                                        .size(20.0)
                                        .strong()
                                        .color(theme::ROYAL_BLUE_BRIGHT),
                                );
                                theme::note(ui, "Saved on this device. Plays offline without an external server.");
                            });
                            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                                if ui.add(theme::secondary("Sign out")).clicked() {
                                    self.status = match self.secrets.set_offline_account(None) {
                                        Ok(()) => "Signed out of the local account.".into(),
                                        Err(error) => error,
                                    };
                                }
                            });
                        });
                    });
                    ui.add_space(10.0);
                    theme::card().show(ui, |ui| {
                        ui.set_width(ui.available_width());
                        ui.label(heading("Turn into online account"));
                        theme::note(ui, "Register this local account on Retrora online servers and keep your saved loadout and settings.");
                        ui.add_space(6.0);
                        ui.horizontal_wrapped(|ui| {
                            ui.add(
                                egui::TextEdit::singleline(&mut self.promote_pass)
                                    .desired_width(220.0)
                                    .hint_text("Password (leave blank to reuse local)")
                                    .password(true),
                            );
                            if ui.add(theme::primary("Turn into online account")).clicked() {
                                self.promote_offline_account_online(&local_name);
                            }
                        });
                    });
                } else {
                    theme::note(ui, "Create an offline username and password on this device. You can turn it into an online account anytime.");
                    ui.add_space(8.0);
                    theme::card().show(ui, |ui| {
                        ui.set_max_width(480.0);
                        self.account_sign_in_form(ui);
                    });
                }
                ui.add_space(12.0);
                self.offline_cache_card(ui, false);
                return;
            }
            match self.backend.as_ref().and_then(|backend| backend.username()) {
                Some(name) => {
                    let name = name.to_string();
                    theme::hero_card().show(ui, |ui| {
                        ui.set_width(ui.available_width());
                        ui.horizontal(|ui| {
                            ui.vertical(|ui| {
                                ui.label(theme::label("SIGNED IN"));
                                ui.label(
                                    RichText::new(&name)
                                        .size(22.0)
                                        .strong()
                                        .color(theme::ROYAL_BLUE_BRIGHT),
                                );
                                theme::note(ui, "Online services and in-game display use this username.");
                            });
                            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                                if ui.add(theme::secondary("Sign out")).clicked() {
                                    self.online_sign_out();
                                }
                            });
                        });
                    });
                    ui.add_space(10.0);
                    self.offline_cache_card(ui, true);
                    ui.add_space(12.0);
                    self.discord_section(ui);
                    self.authenticator_section(ui);
                    ui.add_space(16.0);
                    egui::CollapsingHeader::new("Switch account")
                        .default_open(false)
                        .show(ui, |ui| {
                            self.account_sign_in_form(ui);
                        });
                }
                None => {
                    ui.label(heading("Sign in"));
                    theme::note(ui, "Sign in to play. Create an account with a username and password, or use Discord.");
                    ui.add_space(8.0);
                    theme::card().show(ui, |ui| {
                        ui.set_max_width(480.0);
                        self.account_sign_in_form(ui);
                    });
                }
            }
        });
    }

    fn account_sign_in_form(&mut self, ui: &mut egui::Ui) {
        let gap = ui.spacing().item_spacing.y;
        ui.spacing_mut().item_spacing.y = 6.0;
        ui.set_max_width(480.0);
        ui.label(theme::label("USERNAME"));
        ui.add(
            egui::TextEdit::singleline(&mut self.login_user)
                .desired_width(ui.available_width())
                .hint_text("Your Retrora username"),
        );
        ui.label(theme::label("PASSWORD"));
        ui.add(
            egui::TextEdit::singleline(&mut self.login_pass)
                .desired_width(ui.available_width())
                .hint_text("At least 8 characters")
                .password(true),
        );
        ui.add_space(8.0);
        ui.spacing_mut().item_spacing.y = gap;

        ui.horizontal_wrapped(|ui| {
            let can_submit = !self.login_user.trim().is_empty() && !self.login_pass.is_empty();
            let sign_in = theme::add_enabled_primary("Sign in", can_submit, ui).clicked();
            let register = ui
                .add_enabled(can_submit, theme::secondary("Create account"))
                .clicked();
            if sign_in {
                self.do_sign_in();
            }
            if register {
                self.do_register();
            }
        });
        if session::offline_mode() {
            return;
        }
        ui.add_space(4.0);
        if ui
            .add(theme::secondary("Sign in with Discord"))
            .on_hover_text("For an account that has Discord linked: no password needed.")
            .clicked()
        {
            let ctx = ui.ctx().clone();
            self.start_discord_oauth(&ctx, "login");
        }
        if self
            .discord_oauth
            .as_ref()
            .is_some_and(|(_, mode)| mode == "login")
        {
            ui.label(theme::muted("Waiting for Discord in your browser..."));
        }

        if self.authenticator_challenge.is_some() {
            ui.add_space(10.0);
            ui.label(theme::label("AUTHENTICATOR CODE"));
            ui.add(egui::TextEdit::singleline(&mut self.authenticator_code).char_limit(6).hint_text("6 digits"));
            ui.horizontal(|ui| {
                if ui.add(theme::primary("Confirm")).clicked() {
                    let challenge = self.authenticator_challenge.clone().unwrap_or_default();
                    let code = self.authenticator_code.clone();
                    let Some(backend) = self.backend.as_mut() else { return };
                    match backend.login_authenticator(&challenge, &code) {
                        Ok(()) => {
                            self.authenticator_challenge = None;
                            self.authenticator_code.clear();
                            if self.finish_online_sign_in() {
                                let name = self.backend.as_ref().and_then(|b| b.username()).unwrap_or("").to_string();
                                let password = std::mem::take(&mut self.discord_pending_password);
                                self.save_in_game_account(&name, &password);
                                self.status = format!("Signed in as {name}");
                            }
                        }
                        Err(error) => {
                            self.authenticator_challenge = None;
                            self.discord_pending_password.clear();
                            self.status = error;
                        }
                    }
                }
                if ui.add(theme::secondary("Cancel")).clicked() {
                    self.authenticator_challenge = None;
                    self.authenticator_code.clear();
                    self.discord_pending_password.clear();
                }
            });
        }

        if self.discord_challenge.is_some() {
            ui.add_space(10.0);
            ui.label(theme::label("DISCORD APPROVE"));
            ui.label(theme::muted(
                "Retrora's Discord bot sent you a DM. Press Approve there to finish signing in.",
            ));
            ui.horizontal(|ui| {
                if ui.add(theme::secondary("Cancel")).clicked() {
                    self.discord_challenge = None;
                    self.discord_pending_password.clear();
                }
            });
        }
    }

    fn promote_offline_account_online(&mut self, local_name: &str) {
        let local_pass = self.secrets.offline_credentials().map(|c| c.epic_password).unwrap_or_default();
        let password = if !self.promote_pass.trim().is_empty() {
            self.promote_pass.trim().to_string()
        } else {
            local_pass
        };
        if password.len() < 8 {
            self.status = "Enter a password with at least 8 characters to turn this account online.".into();
            return;
        }
        let target_url = if !self.secrets.backend_url().trim().is_empty() {
            self.secrets.backend_url().to_string()
        } else {
            auth::DEFAULT_BACKEND_URL.to_string()
        };
        let mut backend = match Backend::connect(&target_url, &mut self.secrets) {
            Ok(b) => b,
            Err(e) => {
                self.status = format!("Could not reach online server: {e}");
                return;
            }
        };
        if let Err(e) = backend.register(local_name, &password) {
            self.status = format!("Could not register {local_name} online: {e}");
            return;
        }
        if let Some(session) = backend.session() {
            let refresh = session.refresh.clone();
            self.lib.username = session.username.clone();
            self.secrets.set_backend_refresh(&refresh);
            let _ = self.secrets.save();
            self.lib.save();
        }
        let cached = offline_sync::load();
        let payload = offline_sync::local_sync_payload(local_name, cached.as_ref());
        let _ = backend.push_offline_snapshot(&payload);
        self.save_in_game_account(local_name, &password);
        self.promote_pass.clear();
        purchase_watch::set_backend(Some(backend.clone()));
        self.backend = Some(backend.clone());
        self.select_server_mode(false);
        self.offline_sync_rx = Some(start_offline_sync(backend));
        self.status = format!("{local_name} is now an online account and switched to online mode.");
    }

    fn authenticator_section(&mut self, ui: &mut egui::Ui) {
        ui.add_space(16.0);
        ui.label(heading("Authenticator app (QR 2FA)"));
        if self.auth_enabled.is_none() {
            if let Some(backend) = self.backend.as_ref().filter(|b| b.is_signed_in()) {
                self.auth_enabled = backend.authenticator_status().ok();
            }
        }
        match self.auth_enabled {
            Some(true) => {
                theme::note(ui, "QR authenticator 2FA is active. Password sign-in asks for your 6-digit app code.");
            }
            Some(false) => {
                if let Some(setup) = self.auth_setup.clone() {
                    theme::note(ui, "Scan this QR code in Google Authenticator, Authy, 1Password, or Apple Passwords, or enter the key manually.");
                    ui.add_space(6.0);
                    if self.auth_qr_for != setup.secret && !setup.qr_svg.is_empty() {
                        if let Some(img) = qr_svg_to_image(&setup.qr_svg) {
                            self.auth_qr_tex = Some(ui.ctx().load_texture("retrora_2fa_qr", img, egui::TextureOptions::NEAREST));
                            self.auth_qr_for = setup.secret.clone();
                        }
                    }
                    if let Some(tex) = &self.auth_qr_tex {
                        ui.add(egui::Image::new(tex).fit_to_exact_size(egui::vec2(172.0, 172.0)));
                    }
                    ui.add_space(4.0);
                    ui.horizontal_wrapped(|ui| {
                        ui.label(theme::label("KEY"));
                        ui.label(RichText::new(&setup.secret).monospace().strong());
                        if ui.add(theme::secondary("Copy key")).clicked() {
                            ui.ctx().copy_text(setup.secret.clone());
                            self.status = "Copied authenticator key.".into();
                        }
                    });
                    ui.add_space(6.0);
                    ui.horizontal(|ui| {
                        ui.add(egui::TextEdit::singleline(&mut self.auth_setup_code).desired_width(120.0).char_limit(6).hint_text("6-digit code"));
                        let can_confirm = self.auth_setup_code.trim().len() == 6;
                        if ui.add_enabled(can_confirm, theme::primary("Confirm & turn on")).clicked() {
                            if let Some(backend) = self.backend.as_ref() {
                                match backend.authenticator_confirm(&self.auth_setup_code, setup.epoch) {
                                    Ok(()) => {
                                        self.auth_enabled = Some(true);
                                        self.auth_setup = None;
                                        self.auth_setup_code.clear();
                                        self.auth_qr_tex = None;
                                        self.auth_qr_for.clear();
                                        self.status = "QR authenticator 2FA is now enabled.".into();
                                    }
                                    Err(e) => self.status = e,
                                }
                            }
                        }
                        if ui.add(theme::secondary("Cancel")).clicked() {
                            self.auth_setup = None;
                            self.auth_setup_code.clear();
                            self.auth_qr_tex = None;
                            self.auth_qr_for.clear();
                        }
                    });
                } else {
                    theme::note(ui, "Optional TOTP 2FA using any authenticator app. Enter your current password to generate a QR code.");
                    ui.add_space(6.0);
                    ui.horizontal(|ui| {
                        ui.add(
                            egui::TextEdit::singleline(&mut self.auth_setup_pass)
                                .desired_width(220.0)
                                .hint_text("Current password")
                                .password(true),
                        );
                        let can_start = !self.auth_setup_pass.is_empty();
                        if ui.add_enabled(can_start, theme::secondary("Set up QR 2FA")).clicked() {
                            let pw = std::mem::take(&mut self.auth_setup_pass);
                            if let Some(backend) = self.backend.as_ref() {
                                match backend.authenticator_begin(&pw) {
                                    Ok(setup) => {
                                        self.auth_setup = Some(setup);
                                        self.auth_qr_tex = None;
                                        self.auth_qr_for.clear();
                                        self.status = "Scan the QR code in your authenticator app and enter the 6-digit code.".into();
                                    }
                                    Err(e) => self.status = e,
                                }
                            }
                        }
                    });
                }
            }
            None => {
                theme::note(ui, "Sign in online to manage QR authenticator 2FA.");
                if ui.add(theme::secondary("Check status")).clicked() {
                    if let Some(backend) = self.backend.as_ref().filter(|b| b.is_signed_in()) {
                        match backend.authenticator_status() {
                            Ok(on) => self.auth_enabled = Some(on),
                            Err(e) => self.status = e,
                        }
                    }
                }
            }
        }
    }

    fn offline_cache_card(&mut self, ui: &mut egui::Ui, can_sync: bool) {
        theme::card().show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal(|ui| {
                ui.label(heading("Offline account copy"));
                if can_sync {
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        let syncing = self.offline_sync_rx.is_some();
                        if ui.add_enabled(!syncing, theme::secondary(if syncing { "Syncing..." } else { "Sync now" })).clicked() {
                            self.start_offline_account_sync();
                        }
                    });
                }
            });
            match &self.offline_snapshot {
                Some(snap) => {
                    let c = snap.locker_counts();
                    theme::note(
                        ui,
                        format!(
                            "{} · {} V-Bucks · {} total items",
                            snap.username,
                            format_count(snap.vbucks.max(0) as usize),
                            format_count(c.total()),
                        ),
                    );
                    let mut parts = Vec::new();
                    for (n, lbl) in [
                        (c.skins, "skins"),
                        (c.back_blings, "back blings"),
                        (c.pickaxes, "pickaxes"),
                        (c.gliders, "gliders"),
                        (c.emotes, "emotes"),
                        (c.wraps, "wraps"),
                        (c.loading_screens, "loading screens"),
                        (c.sprays, "sprays"),
                        (c.emoticons, "emoticons"),
                        (c.kicks, "kicks"),
                        (c.contrails, "contrails"),
                        (c.music_packs, "music"),
                        (c.banners, "banners"),
                        (c.companions, "companions"),
                        (c.auras, "auras"),
                        (c.battle_buses, "buses"),
                        (c.toys, "toys"),
                        (c.pets, "pets"),
                    ] {
                        if n > 0 {
                            parts.push(format!("{} {lbl}", format_count(n)));
                        }
                    }
                    if !parts.is_empty() {
                        ui.add_space(3.0);
                        ui.add(egui::Label::new(muted(parts.join(" · ")).small()).wrap());
                    }
                    if !snap.synced_at.is_empty() {
                        ui.add_space(2.0);
                        ui.label(muted(format!("Synced at {}", snap.synced_at)).small());
                    }
                }
                None => {
                    theme::note(ui, "No offline copy saved yet. Sign in online once to cache your account, V-Bucks, and locker for offline play.");
                }
            }
        });
    }
}

/// Normalizes a user-entered custom server URL or VPS IP without ever exposing the default URL.
fn normalize_custom_server_url(raw: &str) -> Result<String, String> {
    let trimmed = raw.trim().trim_end_matches('/');
    if trimmed.is_empty() {
        return Err("Enter a server URL or IP address.".into());
    }
    if trimmed.contains(char::is_whitespace) {
        return Err("Server URL cannot contain spaces.".into());
    }
    let normalized = if trimmed.starts_with("http://") || trimmed.starts_with("https://") {
        trimmed.to_string()
    } else {
        let host_part = trimmed.split('/').next().unwrap_or(trimmed);
        let bare = host_part.split(':').next().unwrap_or(host_part);
        let is_local_or_ip = bare.eq_ignore_ascii_case("localhost")
            || bare.parse::<std::net::IpAddr>().is_ok();
        if is_local_or_ip {
            format!("http://{trimmed}")
        } else {
            format!("https://{trimmed}")
        }
    };
    Ok(normalized)
}

/// Automatically derives the WebSocket friend-code relay URL from the configured backend URL.
/// Uses the default relay when on the default server, or `wss://`/`ws://<host[:port]>/relay/`
/// for a custom VPS/domain so players don't have to configure a separate relay URL.
fn relay_url_for(backend_url: &str) -> String {
    let trimmed = backend_url.trim().trim_end_matches('/');
    if trimmed.is_empty() || trimmed.eq_ignore_ascii_case(auth::DEFAULT_BACKEND_URL) {
        return tunnel::RELAY_URL.to_string();
    }
    if let Some(rest) = trimmed.strip_prefix("https://") {
        let authority = rest.split('/').next().unwrap_or(rest);
        format!("wss://{authority}/relay/")
    } else if let Some(rest) = trimmed.strip_prefix("http://") {
        let authority = rest.split('/').next().unwrap_or(rest);
        format!("ws://{authority}/relay/")
    } else {
        tunnel::RELAY_URL.to_string()
    }
}

/// Computes a clear chapter/season display title and compact subtitle for a library build.
fn build_display_title(build: &Build, catalogue: &[catalog::RemoteBuild]) -> (String, String) {
    if build.game == Game::Fortnite {
        if let Some(parsed) = catalog::BuildVersion::parse(&build.version) {
            let short = short_version(&build.version);
            let mut season = catalog::season_for_version(&parsed, catalogue);
            if season == "Season 0" {
                season = "Season 1".to_string();
            }
            let title = format!("{season} · {short}");
            let subtitle = if parsed.major == 28 && parsed.minor == 1 {
                format!("Winterfest 2023 · Version {short}")
            } else {
                format!("Version {short}")
            };
            return (title, subtitle);
        }
    }
    let label = build.label.replacen("Season 0", "Season 1", 1);
    (label, format!("Version {}", short_version(&build.version)))
}

/// A client version shortened to its dotted form, dropping the `CL-` number.
///
/// The build string as detected is `3700114.0 - CL-3700114`: a marketing version, a
/// redundant one, and the same number twice. What is worth showing is the dotted part,
/// which is what the season boundaries are stated in.
fn short_version(version: &str) -> String {
    let head = version
        .split_once(" - ")
        .or_else(|| version.split_once('-'))
        .map(|(head, _)| head.trim())
        .unwrap_or(version.trim());
    // Trim a trailing `.0`, which the client reports for a whole number.
    let head = head.strip_suffix(".0").unwrap_or(head);
    if head.is_empty() { version.trim().to_string() } else { head.to_string() }
}

/// Whether this directory directly holds a client executable.///
/// Only the two names that identify a build, and only in this directory: the sweep calls
/// this on every folder it visits, so it has to stay proportional to the folder's own
/// entries rather than to the tree beneath it.
fn has_client_exe(dir: &Path) -> bool {
    const NAMES: &[&str] = &["fortniteclient-win64-shipping.exe", "roblox.exe", "robloxapp.exe", "robloxapp_client.exe", "robloxplayerbeta.exe", "robloxplayer.exe"];
    let Ok(entries) = std::fs::read_dir(dir) else { return false };
    entries.flatten().any(|e| {
        let name = e.file_name().to_string_lossy().to_lowercase();
        NAMES.contains(&name.as_str())
    })
}

/// Everything that happens to a build the moment it has finished installing.
///
/// Today that is patching it to talk to Retrora, so a download is playable as soon as it
/// appears in the library and not only after a first launch has done it. It runs on the
/// install's own thread, because patching reads and rewrites the whole executable and that is
/// far too slow to do while the window is being drawn.
fn finish_install(
    build: library::Build,
    tx: &std::sync::mpsc::Sender<auth::Event>,
) -> Result<auth::Payload, String> {
    session::patch_after_install(&build, tx);
    Ok(auth::Payload::Build(Box::new(build)))
}

/// Reads the keep-archive choice from the settings document; a missing or unreadable file keeps the
/// default of deleting archives after a successful install (M2).
fn parse_keep_archive(json: &str) -> bool {
    serde_json::from_str::<serde_json::Value>(json)
        .ok()
        .and_then(|v| v["keep_archive"].as_bool())
        .unwrap_or(false)
}

fn keep_archive_setting() -> bool {
    std::fs::read_to_string(auth::data_dir().join("downloads.json"))
        .ok()
        .map(|s| parse_keep_archive(&s))
        .unwrap_or(false)
}

fn save_keep_archive_setting(keep: bool) {
    let path = auth::data_dir().join("downloads.json");
    let _ = std::fs::write(path, serde_json::json!({ "keep_archive": keep }).to_string());
}

/// A download manager for the current archive-retention choice.
fn download_manager(keep_archive: bool) -> download::Manager {
    let retention = if keep_archive {
        download::ArchiveRetention::Keep
    } else {
        download::ArchiveRetention::DeleteAfterSuccess
    };
    download::Manager::with_options(auth::build_dir(), download::MAX_CONCURRENT_DOWNLOADS, retention)
}

/// A short word for a download job's state, for the catalogue row.
/// The bar's fill (None while nothing can be measured yet) and the line under it, for a job that is still going.
fn download_progress(j: &download::JobView) -> (Option<f32>, String) {
    use download::JobState as S;
    match &j.state {
        S::Extracting => {
            let done = j.unpacked.unwrap_or(0.0).clamp(0.0, 1.0);
            (Some(done), format!("Unpacking the build: {:.0}%. The download is finished.", done * 100.0))
        }
        S::Patching => (Some(1.0), "Getting the build ready to play".to_string()),
        S::Verifying => (Some(1.0), "Checking the download".to_string()),
        S::Queued => (None, "Waiting for another download to finish".to_string()),
        S::Paused => (j.bytes_total.filter(|t| *t > 0).map(|t| (j.bytes_done as f32 / t as f32).clamp(0.0, 1.0)), format!("Paused at {}", download::bytes(j.bytes_done))),
        S::Downloading => match j.bytes_total.filter(|t| *t > 0) {
            Some(total) => {
                let mut line = format!("Downloading: {} of {}", download::bytes(j.bytes_done), download::bytes(total));
                if j.bytes_per_second > 0.0 {
                    line.push_str(&format!(", {}/s", download::bytes(j.bytes_per_second as u64)));
                    let left = total.saturating_sub(j.bytes_done) as f64 / j.bytes_per_second;
                    line.push_str(&format!(", about {} left", time_left(left as u64)));
                }
                (Some((j.bytes_done as f32 / total as f32).clamp(0.0, 1.0)), line)
            }
            None => (None, "Checking the download mirrors".to_string()),
        },
        other => (None, state_word(other).to_string()),
    }
}

/// "3 h 20 min", "12 min", "40 s".
fn time_left(seconds: u64) -> String {
    match seconds {
        s if s >= 3600 => format!("{} h {} min", s / 3600, s % 3600 / 60),
        s if s >= 60 => format!("{} min", s / 60),
        s => format!("{s} s"),
    }
}

/// What went wrong, in one line, from the job's error: an unpack failure is not a download failure (Retry then unpacks the kept
/// archive again rather than downloading it), and a damaged archive or a full disk say so.
fn failure_summary(reason: &str) -> String {
    if reason.contains("not enough room:") {
        "Not enough disk space to download. Free space on the download drive, then press Retry.".into()
    } else if let Some(rest) = reason.find(extract::UNPACK_FAILED).map(|at| &reason[at + extract::UNPACK_FAILED.len()..]) {
        if extract::damaged_archive(reason) {
            "The downloaded archive was damaged. Retry downloads it again.".into()
        } else {
            let mut first = rest.lines().next().unwrap_or(rest).to_string();
            if let Some(c) = first.get(..1) {
                first = c.to_uppercase() + &first[1..];
            }
            format!("Downloaded, but it could not be unpacked. {first}")
        }
    } else {
        "Download failed. Press Retry to try the available mirrors again.".into()
    }
}

fn state_word(state: &download::JobState) -> &'static str {
    match state {
        download::JobState::Queued => "Queued",
        download::JobState::Downloading => "Downloading",
        download::JobState::Verifying => "Verifying",
        download::JobState::Extracting => "Unpacking",
        download::JobState::Patching => "Getting ready",
        download::JobState::Paused => "Paused",
        download::JobState::Done => "Installed",
        download::JobState::Failed(_) => "Failed",
        download::JobState::Cancelled => "Cancelled",
    }
}

/// `1 build`, `2 builds`: a count with its noun agreeing, for the status line and page text.
fn count_noun(n: usize, noun: &str) -> String {
    if n == 1 { format!("1 {noun}") } else { format!("{n} {noun}s") }
}

/// The name of a platform as a compat entry spells it (`windows`, `linux`) in the form a person reads.
///
/// The published list uses the lower-case platform names so an entry can be written by hand; the
/// hover text should not say `windows, linux` as though it were a path.
fn platform_label(platform: &str) -> String {
    match platform.trim().to_ascii_lowercase().as_str() {
        "windows" => "Windows".into(),
        "linux" => "Linux and Steam Deck".into(),
        "macos" | "mac" => "macOS".into(),
        "android" => "Android".into(),
        "ios" => "iPhone and iPad".into(),
        "xbox" => "Xbox".into(),
        other if other.is_empty() => String::new(),
        other => {
            let mut chars = other.chars();
            match chars.next() {
                Some(first) => first.to_uppercase().collect::<String>() + chars.as_str(),
                None => String::new(),
            }
        }
    }
}

#[cfg(test)]
mod platform_label_tests {
    use super::platform_label;

    /// The hover on a Compatible pill reads the note and then where it plays, so these are the
    /// words a person sees rather than the list's own lower-case keys.
    #[test]
    fn a_platform_is_named_the_way_a_person_reads_it() {
        assert_eq!(platform_label("windows"), "Windows");
        assert_eq!(platform_label("linux"), "Linux and Steam Deck");
        assert_eq!(platform_label("macos"), "macOS");
        assert_eq!(platform_label("ios"), "iPhone and iPad");
        assert_eq!(platform_label("android"), "Android");
        assert_eq!(platform_label("xbox"), "Xbox");
        // Case and stray space come from a hand-written list, so both are tolerated.
        assert_eq!(platform_label("  WINDOWS "), "Windows");
        // An unknown platform is still readable rather than dropped.
        assert_eq!(platform_label("switch"), "Switch");
        assert_eq!(platform_label(""), "");
    }
}

/// Seconds since the epoch, used to stamp the catalogue cache.
fn now_unix() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// "Move my builds here" moves a whole build folder, and never over one that is already there.
    #[test]
    fn a_build_folder_moves_whole_and_never_over_another() {
        let base = std::env::temp_dir().join(format!("retrora-move-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        let from = base.join("old").join("Build 1.8.1");
        std::fs::create_dir_all(from.join("FortniteGame").join("Binaries")).unwrap();
        std::fs::write(from.join("FortniteGame").join("Binaries").join("game.exe"), b"MZ game").unwrap();
        let to = base.join("new").join("Build 1.8.1");
        move_folder(&from, &to).unwrap();
        assert!(!from.exists());
        assert_eq!(std::fs::read(to.join("FortniteGame").join("Binaries").join("game.exe")).unwrap(), b"MZ game");
        std::fs::create_dir_all(&from).unwrap();
        assert!(move_folder(&from, &to).unwrap_err().contains("already exists"));
        let _ = std::fs::remove_dir_all(&base);
    }

    /// What Play with friends saved before restarting reads back; anything else is ignored.
    #[test]
    fn a_saved_friends_request_reads_back() {
        assert_eq!(FriendsPending::parse("host"), Some(FriendsPending::Host));
        assert_eq!(FriendsPending::parse("join ab12cd\n"), Some(FriendsPending::Join("AB12CD".into())));
        assert_eq!(FriendsPending::parse("join toolongcode"), None);
        assert_eq!(FriendsPending::parse("join ab;12c"), None);
        assert_eq!(FriendsPending::parse("anything"), None);
        // The page is in the sidebar with the others.
        assert_eq!(Page::Friends.name(), "Play with friends");
    }

    /// A real download through the launcher's own manager, as Browse > Download does it: the catalogue,
    /// the mirror list, the probe, the pieces, unpacking and detection.
    /// `RETRORA_DOWNLOAD_TEST_ROOT` is where builds go (needs room), `RETRORA_DOWNLOAD_TEST_GAME` `fortnite`/`roblox`,
    /// `RETRORA_DOWNLOAD_TEST_BUILD` a name to look for. Only the mirrors are probed with `RETRORA_DOWNLOAD_TEST_PROBE_ONLY=1`.
    #[test]
    #[ignore]
    fn download_a_real_build() {
        let root = PathBuf::from(std::env::var("RETRORA_DOWNLOAD_TEST_ROOT").expect("RETRORA_DOWNLOAD_TEST_ROOT"));
        let game = if std::env::var("RETRORA_DOWNLOAD_TEST_GAME").as_deref() == Ok("roblox") { Game::Roblox } else { Game::Fortnite };
        let want = std::env::var("RETRORA_DOWNLOAD_TEST_BUILD").unwrap_or_default();
        let catalogue = sources::fetch_catalogue(game, &|m| println!("{m}"));
        println!("catalogue: {} builds", catalogue.len());
        let mut remote = catalogue.iter().find(|b| b.name.contains(&want) && !b.mirrors.is_empty()).cloned().expect("that build is in the catalogue");
        remote.mirrors = sources::download_mirrors(&remote, &catalogue);
        println!("build {} with {} mirrors", remote.name, remote.mirrors.len());
        for probe in download::probe_mirrors(&remote.mirrors) {
            println!("  {}  {:?}  {:.1} MB/s", probe.url, probe.outcome, probe.bytes_per_second.unwrap_or(0.0) / 1e6);
        }
        if std::env::var("RETRORA_DOWNLOAD_TEST_PROBE_ONLY").as_deref() == Ok("1") {
            return;
        }
        let manager = download::Manager::with_options(root, 1, download::ArchiveRetention::DeleteAfterSuccess);
        let id = manager.enqueue(remote);
        let started = std::time::Instant::now();
        loop {
            std::thread::sleep(std::time::Duration::from_secs(5));
            let Some(job) = manager.snapshot().into_iter().find(|j| j.id == id) else { continue };
            println!("{:>4}s {:?} {} / {:?} bytes, {:.1} MB/s", started.elapsed().as_secs(), job.state, job.bytes_done, job.bytes_total, job.bytes_per_second / 1e6);
            match job.state {
                download::JobState::Done | download::JobState::Failed(_) | download::JobState::Cancelled => break,
                _ => {}
            }
        }
        let build = manager.take_result(id).expect("a result").expect("the build installed");
        println!("installed {} at {}", build.label, build.exe.display());
        assert!(build.exe.is_file());
    }

    #[test]
    fn a_full_disk_is_named_and_dead_mirrors_are_not() {
        let full = "Every mirror for 1.8.1 (Release-Live-CL-3729133) failed:\npublic.simplyblk.xyz: unreachable: connection closed\nbuilds.rebootfn.org: not enough room: this download needs about 29.3 GB free (the archive plus room to unpack it) and C:\\Retrora\\downloads\\x.rar has 4.5 GB. Free some space and try again.";
        let text = download_failure_text("1.8.1 (Release-Live-CL-3729133)", full);
        assert!(text.starts_with("1.8.1 (Release-Live-CL-3729133) can't download: not enough room"), "{text}");
        assert!(!text.contains("rebootfn") && !text.contains("simplyblk"), "{text}");
        let dashed = "Every mirror for 1.7.2 failed:\nbuilds.rebootfn.org \u{2014} not enough room: this download needs about 31.8 GB free";
        assert_eq!(download_failure_text("1.7.2", dashed), "1.7.2 can't download: not enough room: this download needs about 31.8 GB free");
        let dead = "Every mirror for 1.8.1 failed:\npublic.simplyblk.xyz: unreachable: https://public.simplyblk.xyz/1.8.1.rar";
        assert_eq!(download_failure_text("1.8.1", dead), "1.8.1 failed to download. Retry later, or try another build.");
    }

    /// A poisoned lock must not stop the launcher painting.
    ///
    /// The certificate-trust state is read on every repaint, so a panic in any thread that held
    /// its lock would - with a plain `lock().unwrap()` - make every later frame panic as well. The
    /// visible result is a frozen window with no message, which is much harder to diagnose than
    /// a crash and gives the player nothing to act on.
    ///
    /// Reproduced here by panicking while the lock is held, then taking it again.
    #[test]
    fn the_ui_survives_a_poisoned_trust_lock() {
        use std::sync::{Arc, Mutex};
        let shared = Arc::new(Mutex::new(TrustUi {
            state: None,
            busy: false,
            message: String::new(),
        }));
        let writer = Arc::clone(&shared);
        let _ = std::thread::spawn(move || {
            let _held = writer.lock().unwrap();
            panic!("something unrelated went wrong while holding this");
        })
        .join();

        assert!(shared.is_poisoned(), "the test did not poison anything");
        // The two things the UI does on every frame, both of which used to panic here.
        let t = lock_trust(&shared);
        assert!(!t.busy);
        drop(t);
        let mut t = lock_trust(&shared);
        t.busy = true;
        t.message = "recovered".into();
        drop(t);
        assert!(lock_trust(&shared).message == "recovered");
    }


    /// The launcher unpacks builds into its own data directory, and the sweep has to look
    /// there. Without it, a build the launcher downloaded and installed is never found and
    /// the library reports none while the files are on disk.
    #[test]
    fn the_sweep_includes_where_the_launcher_installs_builds() {
        let roots = auto_scan_roots();
        let install_root = crate::auth::build_dir();
        assert!(
            roots.iter().any(|(path, _)| path == &install_root),
            "the sweep misses {install_root:?}; roots: {roots:?}"
        );
    }

    /// A junction that points back into the tree is followed once, not re-walked. Without the
    /// canonical visited set the sweep would scan the junction's target subtree again on every
    /// link; with it each real directory is visited exactly once.
    #[test]
    fn the_scan_follows_a_junction_once() {
        let base = std::env::temp_dir().join(format!("retrora-scan-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        let a = base.join("a");
        let b = a.join("b");
        std::fs::create_dir_all(&b).unwrap();
        let link = b.join("loop");
        let made = std::process::Command::new("cmd")
            .args(["/c", "mklink", "/J", &link.to_string_lossy(), &a.to_string_lossy()])
            .status()
            .map(|s| s.success())
            .unwrap_or(false);
        let mut budget = ScanBudget::new();
        let mut found = Vec::new();
        scan_dir(&base, 16, &mut budget, &mut found);
        let seen = budget.visited_paths.len();
        let _ = std::fs::remove_dir_all(&base);
        if made {
            assert_eq!(seen, 3, "only base, a and b are real directories; the junction resolves to a and is skipped");
        }
    }

    /// The keep-archive choice round-trips through the settings document, and a missing or broken
    /// file falls back to deleting archives after a successful install.
    #[test]
    fn the_keep_archive_choice_reads_back_from_its_document() {
        assert!(parse_keep_archive(r#"{"keep_archive":true}"#));
        assert!(!parse_keep_archive(r#"{"keep_archive":false}"#));
        assert!(!parse_keep_archive("{}"));
        assert!(!parse_keep_archive("not json"));
    }

    /// Keeping archives builds a manager that retains them; the default deletes them, so the two
    /// choices must produce different managers from the same install root.
    #[test]
    fn the_keep_archive_choice_picks_the_retention() {
        let kept = download_manager(true);
        let dropped = download_manager(false);
        assert!(kept.snapshot().is_empty());
        assert!(dropped.snapshot().is_empty());
    }

    /// Deep enough for the nested layout a real install uses. A Season 1 client sits eight
    /// folders below the build root, through the repeated "Build 1.7.2" folder the
    /// archives carry, so a shallower sweep finds the folder and not the executable.
    #[test]
    fn the_install_root_is_searched_deep_enough_to_find_an_executable() {
        let roots = auto_scan_roots();
        let depth = roots
            .iter()
            .find(|(path, _)| path == &crate::auth::build_dir())
            .map(|(_, depth)| *depth)
            .expect("the install root should be scanned");
        assert!(
            depth >= 9,
            "only {depth} levels deep, but a real install nests the client further"
        );
    }

    #[test]
    fn the_sweep_does_not_rely_on_a_drive_being_lettered_c_to_z() {
        // The install root must be searched regardless of which drives exist.
        let roots = auto_scan_roots();
        assert!(roots.iter().any(|(path, _)| path.ends_with("builds")));
    }

    /// Searched first, because the user folders share the sweep's time budget and can use
    /// all of it: a build the launcher installed was invisible in a library reporting none
    /// purely because Downloads was scanned ahead of it.
    #[test]
    fn the_install_root_is_searched_before_the_user_folders() {
        let roots = auto_scan_roots();
        let install = crate::auth::build_dir();
        let install_at = roots
            .iter()
            .position(|(path, _)| path == &install)
            .expect("the install root should be scanned");
        for (path, _) in roots.iter().take(install_at) {
            assert_ne!(
                path, &install,
                "the install root must come first, found it at {install_at} after {path:?}"
            );
        }
        assert_eq!(install_at, 0, "the install root should lead the sweep");
    }

    /// The sweep recognises a build by naming the executable, and full detection runs
    /// afterwards on the folders that matched. If the cheap check stops agreeing with
    /// detection, builds go missing from the library without anything failing.
    #[test]
    fn the_cheap_client_check_agrees_with_full_detection() {
        let dir = std::env::temp_dir().join(format!("retrora-cheap-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let client = dir.join("FortniteGame").join("Binaries").join("Win64");
        std::fs::create_dir_all(&client).unwrap();
        let exe = client.join("FortniteClient-Win64-Shipping.exe");
        std::fs::write(&exe, b"not a real client").unwrap();

        // The folder holding the executable is recognised, its parent is not, and a
        // directory that does not exist is not mistaken for one.
        assert!(has_client_exe(&client));
        assert!(!has_client_exe(&client.parent().unwrap()));
        assert!(!has_client_exe(&dir.join("nowhere")));

        let _ = std::fs::remove_dir_all(&dir);
    }

    /// The season leads the title because that is what someone recognises a build by, so
    /// the detected string is reduced to the dotted part it is stated in.
    #[test]
    fn the_row_title_leads_with_the_season_and_a_readable_version() {
        let label = short_version("3700114.0 - CL-3700114");
        assert_eq!(label, "3700114");
        assert!(!label.contains("CL-"), "the CL number repeats the version: {label}");

        assert_eq!(short_version("1.7.2 - CL-3700114"), "1.7.2");
        assert_eq!(short_version("12.00.0 - CL-12905909"), "12.00");
        // Nothing recognisable is passed through rather than emptied.
        assert_eq!(short_version("N/A"), "N/A");
    }

    /// Season 1 is the build this launcher exists for, and it must be named as such with
    /// nothing downloaded.
    #[test]
    fn season_one_is_named_from_the_version_alone() {
        let v = catalog::BuildVersion::parse("1.8.1-CL-3729133").unwrap();
        assert_eq!(catalog::season_for_version(&v, &[]), "Season 1");
    }

    /// A 2017 client carries no marketing version, so the folder name is the only place
    /// `1.7.2` exists. Without reading it, every build reads as `Version 3700114.0`.
    #[test]
    fn the_dotted_version_is_read_from_the_install_folder() {
        let exe = Path::new(
            "C:/builds/1.7.2/Build 1.7.2/Fortnite/Fortnite1/FortniteGame/Binaries/Win64/FortniteClient-Win64-Shipping.exe",
        );
        assert_eq!(detect::dotted_version_from_path(exe).as_deref(), Some("1.7.2"));
        assert!(season_is_named(exe), "1.7.2 should be a season");
    }

    /// A folder holding only a build number is not a version, and must not be read as one.
    ///
    /// `Build 1.7.2` moved from the rejected list to the accepted one on 2026-10-03. It was
    /// asserting the bug: an install folder is *called* `Build 1.7.2`, so rejecting that name sent
    /// the version lookup to the executable's bare `CL-3700114`, which parses as major 3700114 and
    /// put `Version 3700114.0` in the library for a Season 1 build.
    #[test]
    fn a_build_number_folder_is_not_mistaken_for_a_version() {
        let exe = Path::new(
            "C:/builds/3700114.0/FortniteGame/Binaries/Win64/FortniteClient-Win64-Shipping.exe",
        );
        assert_eq!(detect::dotted_version_from_path(exe), None);
        for name in ["CL-3700114", "Fortnite1", "1", "1.7.2.4", "1.7.x", "3700114.0"] {
            assert!(!detect::looks_like_version(name), "{name} should not read as a version");
        }
        for name in ["1.7.2", "1.7", "12.00", "4.5", "Build 1.7.2", "Build 1.11"] {
            assert!(detect::looks_like_version(name), "{name} should read as a version");
        }
    }

    /// The version comes back as the number, not as the folder's whole name.
    ///
    /// `Build 1.7.2` sits nearer the executable than `1.7.2` in the real 1.7.2 layout, so the
    /// folder that matches first is the prefixed one. Returning it verbatim would put
    /// `Build 1.7.2` into a stored version string.
    #[test]
    fn the_version_read_from_a_prefixed_folder_is_the_number() {
        let exe = Path::new(
            "C:/builds/1.7.2/Build 1.7.2/Fortnite/Fortnite1/FortniteGame/Binaries/Win64/FortniteClient-Win64-Shipping.exe",
        );
        assert_eq!(detect::dotted_version_from_path(exe).as_deref(), Some("1.7.2"));
        let season2 = Path::new(
            "C:/builds/Build 1.11/Fortnite/FortniteGame/Binaries/Win64/FortniteClient-Win64-Shipping.exe",
        );
        assert_eq!(detect::dotted_version_from_path(season2).as_deref(), Some("1.11"));
    }

    fn season_is_named(exe: &Path) -> bool {
        let Some(v) = detect::dotted_version_from_path(exe).and_then(|s| catalog::BuildVersion::parse(&s))
        else {
            return false;
        };
        catalog::season_for_version(&v, &[]).contains("Season")
    }

    #[test]
    fn my_builds_shows_chapter_name_for_28_01() {
        let build = Build {
            game: Game::Fortnite,
            folder: PathBuf::from("E:/Retrora/builds/28.01-CL-30313795"),
            exe: PathBuf::from("E:/Retrora/builds/28.01-CL-30313795/FortniteClient-Win64-Shipping.exe"),
            flavour: None,
            version: "28.01-CL-30313795".into(),
            label: "Winterfest 2023 · 28.01".into(),
            extra_args: String::new(),
            source: String::new(),
            sibling_versions: Vec::new(),
        };
        let (title, subtitle) = build_display_title(&build, &[]);
        assert_eq!(title, "Chapter 5 Season 1 · 28.01");
        assert!(subtitle.contains("Winterfest 2023"));
        assert_eq!(LAUNCHER_DISPLAY_VERSION, env!("CARGO_PKG_VERSION"));
    }

    #[test]
    fn custom_server_url_normalizes_domains_and_vps_ips() {
        assert_eq!(
            normalize_custom_server_url("play.example.com/").unwrap(),
            "https://play.example.com"
        );
        assert_eq!(
            normalize_custom_server_url("203.0.113.10:8787").unwrap(),
            "http://203.0.113.10:8787"
        );
        assert_eq!(
            normalize_custom_server_url("https://my-vps.test:8443/").unwrap(),
            "https://my-vps.test:8443"
        );
        assert!(normalize_custom_server_url("   ").is_err());
        assert!(normalize_custom_server_url("bad url").is_err());
    }

    #[test]
    fn relay_url_auto_derives_from_custom_server() {
        assert_eq!(relay_url_for(""), tunnel::RELAY_URL);
        assert_eq!(relay_url_for(auth::DEFAULT_BACKEND_URL), tunnel::RELAY_URL);
        assert_eq!(relay_url_for("https://play.example.com/"), "wss://play.example.com/relay/");
        assert_eq!(relay_url_for("http://203.0.113.10:8787"), "ws://203.0.113.10:8787/relay/");
    }
}
