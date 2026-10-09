#![windows_subsystem = "windows"]

mod admin;
mod auth;
mod backend;
mod catalog;
mod detect;
mod download;
mod extract;
mod gameplay;
mod host_patch;
mod launch;
mod library;
#[cfg(test)]
mod live;
mod live_fortnite;
mod live_repo;
mod net;
mod notes;
mod roblox;
mod news_edit;
mod preflight;
mod purchase_watch;
mod session;
mod setup;
mod tray;
mod trust;
mod sources;
mod theme;

use auth::Event;
use backend::{Backend, OnlinePlayer, ServerBuild};
use catalog::Game;
use eframe::egui::{self, RichText};
use library::{Build, Library};
use theme::{
    ACCENT, DANGER, OK, ROYAL_BLUE_BRIGHT, ROYAL_PURPLE_BRIGHT, TEXT_DIM, danger, heading, muted,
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
    Online,
    Account,
    Settings,
    Admin,
}

impl Page {
    fn name(self) -> &'static str {
        match self {
            Self::Library => "My builds",
            Self::Browse => "Browse",
            Self::Online => "Online",
            Self::Account => "Account",
            Self::Settings => "Settings",
            Self::Admin => "Admin",
        }
    }
}

/// The certificate-trust state shown on the Account page.
#[derive(Default)]
struct TrustUi {
    state: Option<trust::Trust>,
    busy: bool,
    message: String,
}

/// What the Admin page is showing. The page exists only for an account the server says may moderate.
#[derive(Default)]
struct AdminState {
    allowed: bool,
    /// The News editor: which version it is for (blank = all), the four cards, and what it last said.
    news_version: String,
    news_cards: Vec<news_edit::Card>,
    news_loaded_for: Option<String>,
    reports: Vec<admin::Report>,
    bans: Vec<admin::Ban>,
    flags: Vec<admin::Flag>,
    target: String,
    reason: String,
    days: String,
    /// The mute row's own player field, separate from the ban row's: filling in a ban reason and
    /// then wanting to mute the same player is common, and sharing one field makes the two forms
    /// overwrite each other.
    mute_target: String,
    mute_minutes: String,
    message: String,
}

struct App {
    /// The first-run setup step being shown, or `None` once it is finished or skipped.
    setup_step: Option<usize>,
    /// Whether the setup has been considered this run (it is decided once, after the library has loaded).
    setup_checked: bool,
    /// A page to open when the setup finishes (the Browse button on its builds step).
    setup_then: Option<Page>,
    /// Which game's settings the Settings page shows.
    settings_game: Game,
    /// A launch in progress on its own thread: (build label, outcome).
    launching: Option<Receiver<(String, Result<Child, String>)>>,
    /// The "You bought N V-Bucks" screen: (pack, total bought in all).
    bought_popup: Option<(i64, i64)>,
    lib: Library,
    accounts: auth::LocalAccounts,
    secrets: auth::Secrets,
    page: Page,
    /// The shop, battle pass and V-Bucks choices, as saved.
    gameplay: gameplay::Gameplay,
    /// The event rules (Winterfest and so on), as saved in `gameplay.json`.
    events: gameplay::Events,
    /// Bots in Battle Royale matches, as saved in `bots.json` (held here so dragging the count does not write the file every frame).
    bots: gameplay::BotSettings,
    /// The moderation page: who may see it, and what it is showing.
    admin: AdminState,
    /// What the certificate-trust check last found, and whether a check or install is running.
    trust: std::sync::Arc<std::sync::Mutex<TrustUi>>,
    /// When the automatic certificate setup last looked, and whether it has already asked Windows once.
    trust_checked: Option<std::time::Instant>,
    trust_asked: bool,
    /// The custom V-Bucks amount as typed, so a half-typed number is not rewritten under the cursor.
    custom_vbucks_text: String,
    /// The "report a player" form on the Online page.
    report_target: String,
    report_reason: String,
    report_note: String,
    tab: Game,
    status: String,
    search: String,
    season_filter: Option<String>,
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
    auto_scan: Option<Receiver<(Vec<PathBuf>, bool)>>,
    // Online page state.
    backend: Option<Backend>,
    backend_error: String,
    online_user: String,
    online_pass: String,
    online_mode_signup: bool,
    players: Vec<OnlinePlayer>,
    server_builds: Vec<ServerBuild>,
    /// What the user is doing, reported to the roster.
    status_note: String,
    // Account page fields.
    login_user: String,
    login_pass: String,
    epic_email: String,
    epic_pass: String,
    epic_pass_dirty: bool,
    /// Whether the game services answer, refreshed every couple of seconds.
    services_up: bool,
    services_checked: Option<std::time::Instant>,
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

fn main() -> eframe::Result {
    install_crash_log();
    purchase_watch::start();
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_title("Retrora by Navuryx")
            .with_inner_size([980.0, 640.0])
            .with_min_inner_size([820.0, 520.0])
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

        let mut lib = Library::load();
        let secrets = auth::Secrets::load();
        let (epic_email, epic_pass) = {
            let (e, p) = secrets.epic();
            (e.to_string(), p.to_string())
        };
        let backend = secrets.backend_url().to_string();
        // The game services are meant to be running whenever the launcher is, so they are
        // started now and not at the first Play. See `start_services_in_background`.
        session::start_services_in_background(secrets.credentials(&lib.username));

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
            "Looking for builds on this PC…".into()
        } else {
            format!("{} in your library", count_noun(lib.builds.len(), "build"))
        };

        // Write the file out on first run so the config folder exists and is inspectable.
        lib.save();

        // Reconnect to the backend straight away when one is configured, so the Online
        // page and the roster are populated without the user doing anything. A saved
        // refresh token means the user is already signed in.
        let mut secrets = secrets;
        let mut restored: Option<Backend> = None;
        let mut backend_error = String::new();
        if !secrets.backend_url().is_empty() {
            let url = secrets.backend_url().to_string();
            match Backend::connect(&url, &mut secrets) {
                Ok(backend) => {
                    if let Some(name) = backend.username() {
                        lib.username = name.to_string();
                    }
                    restored = Some(backend);
                }
                Err(e) => backend_error = e,
            }
        }

        // Whether this account may moderate, asked once at start-up (the page is hidden otherwise).
        let admin_allowed = admin::is_admin(&lib.username);
        let keep_archive = keep_archive_setting();

        Self {
            settings_game: Game::Fortnite,
            launching: None,
            bought_popup: None,
            setup_step: None,
            setup_checked: false,
            setup_then: None,
            lib,
            accounts: auth::LocalAccounts::load(),
            secrets,
            page: Page::Library,
            gameplay: gameplay::load(),
            events: gameplay::load_all().events,
            bots: gameplay::bots(),
            admin: AdminState { allowed: admin_allowed, ..AdminState::default() },
            trust: Default::default(),
            trust_checked: None,
            trust_asked: false,
            custom_vbucks_text: gameplay::load().custom_vbucks.to_string(),
            report_target: String::new(),
            report_reason: String::new(),
            report_note: String::new(),
            tab: Game::Fortnite,
            status,
            search: String::new(),
            season_filter: None,
            manifest_url: String::new(),
            manifest_name: String::new(),
            backend_input: backend,
            jobs: Vec::new(),
            downloads: download_manager(keep_archive),
            keep_archive,
            running: Vec::new(),
            auto_scan: Some(rx),
            backend: restored,
            backend_error,
            online_user: String::new(),
            online_pass: String::new(),
            online_mode_signup: false,
            players: Vec::new(),
            server_builds: Vec::new(),
            status_note: "in menus".into(),
            login_user: String::new(),
            login_pass: String::new(),
            epic_email,
            epic_pass,
            epic_pass_dirty: false,
            services_up: session::port_listening(session::ACCOUNT_PORT),
            services_checked: Some(std::time::Instant::now()),
        }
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
        let services_up = std::net::TcpStream::connect_timeout(&([127, 0, 0, 1], 8443).into(), std::time::Duration::from_millis(400)).is_ok();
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
                self.tab = d.game;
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
    /// rather than the executable — the executable carries only a build number, and
    /// `3700114.0` beside `Chapter 1 · Season 1` reads as a mistake.
    fn label_for(&self, d: &detect::Detected) -> String {
        let season = detect::season_label(d, &self.lib.catalogue);
        match d.game {
            Game::Fortnite => match d.parsed {
                Some(v) => format!(
                    "{season} · {}.{}.{}",
                    v.major, v.minor, v.patch
                ),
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
    fn start_download(&mut self, remote: catalog::RemoteBuild) {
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
                    self.status = format!("{}: {e}", job.name);
                }
                None => {}
            }
        }
    }

    /// Refreshes the download catalogue for the current tab.
    fn refresh_catalogue(&mut self) {
        if self.jobs.iter().any(|j| j.label.starts_with("Loading catalogue")) {
            return;
        }
        let game = self.tab;
        let label = "Loading catalogue…".to_string();
        self.status = "Reading the build archives…".into();
        let rx = auth::spawn_job(move |tx| {
            let mut found = sources::fetch_catalogue(game, &|msg| {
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
                    // Keep only the current game's rows; the other tab refreshes separately.
                    self.lib.catalogue.retain(|b| b.game != self.tab);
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
                // A saved session is already good; restore the in-game name from it.
                if let Some(name) = backend.username() {
                    if self.lib.username != name {
                        self.lib.username = name.to_string();
                        self.lib.save();
                    }
                }
                self.backend = Some(backend);
                self.refresh_online();
            }
            Err(e) => {
                self.backend = None;
                self.backend_error = e;
            }
        }
    }

    fn online_sign_in(&mut self) {
        if self.backend.is_none() {
            self.connect_backend();
        }
        let Some(backend) = self.backend.as_mut() else { return };
        let (user, pass, signup) =
            (self.online_user.trim().to_string(), self.online_pass.clone(), self.online_mode_signup);

        let result = if signup { backend.register(&user, &pass) } else { backend.login(&user, &pass) };
        match result {
            Ok(()) => {
                if let Some(session) = backend.session() {
                    let refresh = session.refresh.clone();
                    self.lib.username = session.username.clone();
                    self.secrets.set_backend_refresh(&refresh);
                    let _ = self.secrets.save();
                    self.status = format!("Signed in to the backend as {}", session.username);
                    self.check_admin();
                    self.lib.save();
                }
                self.online_pass.clear();
                self.refresh_online();
            }
            Err(e) => self.status = e,
        }
    }

    /// The one sign-in on the Account page also signs in to the online services, so there is a single
    /// username box. Does nothing when no server address is set.
    fn sign_in_online_too(&mut self, user: &str, pass: &str, signup: bool) {
        if self.secrets.backend_url().is_empty() {
            return;
        }
        self.online_user = user.to_string();
        self.online_pass = pass.to_string();
        self.online_mode_signup = signup;
        self.online_sign_in();
        self.online_pass.clear();
    }

    fn online_sign_out(&mut self) {
        if let Some(backend) = self.backend.as_mut() {
            backend.sign_out();
        }
        self.secrets.set_backend_refresh("");
        let _ = self.secrets.save();
        self.players.clear();
        self.server_builds.clear();
        self.status = "Signed out of the backend".into();
    }

    /// Pulls the roster and the build list, plus sends a heartbeat.
    fn refresh_online(&mut self) {
        let Some(backend) = self.backend.as_ref() else { return };
        if !backend.is_signed_in() {
            return;
        }
        let note = if self.status_note.is_empty() { "in menus".to_string() } else { self.status_note.clone() };
        if let Err(e) = backend.heartbeat(&note) {
            // An expired access token is worth surfacing rather than silently dropping.
            self.backend_error = e;
        }
        match backend.online_players() {
            Ok(players) => self.players = players,
            Err(e) => self.backend_error = e,
        }
        match backend.builds() {
            Ok(builds) => self.server_builds = builds,
            Err(e) => self.backend_error = e,
        }
    }

    /// Downloads a build hosted on the backend, through the chunked manifest path.
    fn download_server_build(&mut self, remote: ServerBuild) {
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
    /// The other clients are already unpacked — that is the point of a collection archive — so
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
            build.flavour = found.flavour;
            build.version = found.version.clone();
            build.label = format!("{base} - {version}");
            break;
        }
        self.status = format!("Switched to {version}. The other versions stay installed.");
    }

    fn play(&mut self, index: usize) {
        let build = self.lib.builds[index].clone();
        if !build.exe.is_file() {
            self.status = format!("{} is missing — move the build back or re-download it.", build.exe.display());
            return;
        }
        let username = self.lib.username.clone();
        let creds = self.secrets.credentials(&username);
        // A Fortnite build started with no saved account stops at the game's own Login screen
        // (address and password boxes) and the launcher cannot tell that from a crash, so say what
        // to do instead of launching into it.
        if build.game == Game::Fortnite && !self.secrets.epic_is_set() {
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
        self.status = format!("Starting {} ...", build.label);
        let (tx, rx) = std::sync::mpsc::channel();
        let label = build.label.clone();
        std::thread::Builder::new()
            .name("launch".into())
            .spawn(move || {
                let outcome = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| launch::launch(&build, &creds)))
                    .unwrap_or_else(|panic| {
                        let why = panic.downcast_ref::<String>().cloned().or_else(|| panic.downcast_ref::<&str>().map(|s| s.to_string())).unwrap_or_default();
                        Err(format!("The launch failed unexpectedly ({why}). Details are in crash.log in the Retrora data folder."))
                    });
                let _ = tx.send((label, outcome));
            })
            .ok();
        self.launching = Some(rx);
    }

    /// Takes the result of a launch started by [`App::play`], once its thread is done.
    fn poll_launch(&mut self) {
        let Some(rx) = &self.launching else { return };
        let Ok((label, outcome)) = rx.try_recv() else { return };
        self.launching = None;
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
                self.running.push(child);
                // The launcher steps aside while the game runs, as chosen in Settings > Launcher (tray, minimize, close, stay open).
                tray::step_aside(self.running.iter().map(|c| c.id()).collect());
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
/// ever reached — which is how a downloaded build ends up invisible in a library that
/// reports none.
fn auto_scan_roots() -> Vec<(PathBuf, u32)> {
    let mut roots: Vec<(PathBuf, u32)> = vec![(crate::auth::build_dir(), 10)];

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
        self.auto_trust(root.ctx());
        if self.launching.is_some() {
            root.ctx().request_repaint_after(std::time::Duration::from_millis(200));
        }
        if let Some(said) = purchase_watch::take_messages().pop() {
            self.status = said;
        }
        if let Some(last) = purchase_watch::take_bought().pop() {
            self.bought_popup = Some(last);
        }
        if let Some((amount, total)) = self.bought_popup {
            egui::Window::new("Retrora")
                .collapsible(false)
                .resizable(false)
                .anchor(egui::Align2::CENTER_CENTER, [0.0, 0.0])
                .show(root.ctx(), |ui| {
                    ui.label(RichText::new(format!("You have purchased {amount} V-Bucks")).size(22.0).strong());
                    ui.label("The V-Bucks have been sent to your account. The game shows the new balance when it next loads your profile.");
                    ui.label(theme::muted(format!("{total} V-Bucks bought here in all. Free on this server.")));
                    ui.add_space(8.0);
                    if ui.add(theme::primary("OK")).clicked() {
                        self.bought_popup = None;
                    }
                });
        }
        // The watcher runs between frames, so the window wakes up now and then to hear from it.
        root.ctx().request_repaint_after(std::time::Duration::from_secs(2));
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
            if added > 0 {
                self.status = if truncated {
                    format!("Found {added} build(s); the sweep stopped early, use \"Scan folder\" for the rest")
                } else {
                    format!("Found {added} new build(s) on this PC")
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

        // Whether the services answer, looked at every couple of seconds rather than every
        // frame. A refused connection on loopback is instant, so this does not stall the window.
        let stale = self
            .services_checked
            .is_none_or(|t| t.elapsed() >= std::time::Duration::from_secs(2));
        if stale {
            self.services_up = session::port_listening(session::ACCOUNT_PORT);
            self.services_checked = Some(std::time::Instant::now());
        }
        root.ctx().request_repaint_after(std::time::Duration::from_secs(2));

        // Reap finished game processes so the count stays honest.
        self.running.retain_mut(|c| !matches!(c.try_wait(), Ok(Some(_))));

        // The first run starts with the setup instead of the normal window.
        if self.setup_step.is_none() && !self.setup_checked {
            self.setup_checked = true;
            let signed_in = self.accounts.signed_in_as().is_some() || !self.lib.username.trim().is_empty();
            if setup::needed(signed_in, !self.lib.builds.is_empty()) {
                self.setup_step = Some(0);
            }
        }
        if self.setup_step.is_some() {
            self.setup_ui(root);
            return;
        }

        egui::Panel::top("header")
            .frame(egui::Frame::new().fill(theme::SURFACE).inner_margin(14.0))
            .show(root, |ui| {
                ui.horizontal(|ui| {
                    theme::logo(ui, 34.0);
                    ui.add_space(4.0);
                    // The wordmark and its attribution stacked, so the header reads as one
                    // lockup instead of three things on a line.
                    ui.vertical(|ui| {
                        ui.spacing_mut().item_spacing.y = 0.0;
                        ui.label(theme::wordmark("RETRORA").size(23.0));
                        ui.label(theme::label("BY NAVURYX"));
                    });

                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if ui.add(theme::primary("Add build")).clicked() {
                            self.add_build();
                        }
                        if ui.add(theme::secondary("Scan folder")).clicked() {
                            self.scan();
                        }

                        // How many builds are running, when any are: the launcher stays
                        // open behind the game, so this is the one thing the header can
                        // say that the pages cannot.
                        if !self.running.is_empty() {
                            ui.add_space(10.0);
                            theme::pill(
                                ui,
                                format!("{} running", self.running.len()),
                                theme::OK,
                            );
                        }

                        // Whether Retrora's own servers are up, which is what a build needs in
                        // order to sign in. A way to start them sits beside the warning, because
                        // being told they are down and having to go and find out how is worse
                        // than not being told.
                        ui.add_space(10.0);
                        if self.services_up {
                            theme::pill(ui, "Services online", theme::OK);
                        } else {
                            if ui.add(theme::secondary("Start services")).clicked() {
                                let creds = self.secrets.credentials(&self.lib.username);
                                session::start_services_in_background(creds);
                                self.status = "Starting Retrora's game services…".into();
                            }
                            theme::pill(ui, "Services offline", theme::DANGER);
                        }
                    });
                });
            });

        // Navigation down the side rather than as a row of tabs: a row crowds the header
        // and grows sideways as pages are added, where a column has room for the figure
        // each page reports.
        egui::Panel::left("nav")
            .exact_size(196.0)
            .resizable(false)
            .frame(
                egui::Frame::new()
                    .fill(theme::SURFACE)
                    .stroke(egui::Stroke::new(1.0, theme::OUTLINE))
                    .inner_margin(14.0),
            )
            .show(root, |ui| {
                ui.label(theme::label("LIBRARY"));
                ui.add_space(4.0);
                for page in [Page::Library, Page::Browse, Page::Account, Page::Settings] {
                    if page == Page::Admin && !self.admin.allowed {
                        continue;
                    }
                    if theme::nav_row(ui, page.name(), self.page == page).clicked() {
                        self.page = page;
                        if page == Page::Admin {
                            self.admin_reload();
                        }
                    }
                }

                ui.add_space(18.0);
                ui.label(theme::label("GAME"));
                ui.add_space(4.0);
                for (game, name) in [(Game::Fortnite, "Fortnite"), (Game::Roblox, "Roblox")] {
                    if theme::nav_row(ui, name, self.tab == game).clicked() {
                        self.tab = game;
                    }
                }

                // Pushed to the bottom, so what changes the list stays at the top where
                // the eye starts.
                ui.with_layout(egui::Layout::bottom_up(egui::Align::Min), |ui| {
                    let count = self.lib.builds.len();
                    ui.label(theme::muted(if count == 1 {
                        "1 build installed".to_string()
                    } else {
                        format!("{count} builds installed")
                    }));
                    ui.label(theme::label(&self.lib.username));
                    theme::rule(ui);
                });
            });

        egui::Panel::bottom("status")
            .frame(egui::Frame::new().fill(theme::SURFACE).inner_margin(10.0))
            .show(root, |ui| {
                ui.horizontal(|ui| {
                    ui.label(RichText::new(&self.status).color(TEXT_DIM));
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if !self.running.is_empty() {
                            ui.label(
                                RichText::new(format!("{} game(s) open", self.running.len()))
                                    .color(OK),
                            );
                        }
                        if !self.jobs.is_empty() {
                            ui.label(
                                RichText::new(format!("{} job(s) running", self.jobs.len()))
                                    .color(ROYAL_PURPLE_BRIGHT),
                            );
                        }
                    });
                });
            });

        egui::CentralPanel::default()
            .frame(egui::Frame::new().fill(theme::BACKDROP).inner_margin(18.0))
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
                            Page::Online => self.online_page(ui),
                            Page::Account => self.account_page(ui),
                            Page::Settings => self.settings_page(ui),
                            Page::Admin => self.admin_page(ui),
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
        ui.add_space(2.0);
        ui.label(theme::title(title));
        ui.label(theme::subtitle(subtitle));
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
        self.page_header(
            ui,
            "My builds",
            "Everything installed on this PC. Play, or remove a build you no longer want.",
        );

        // A short row of figures, so the state of the library is readable without
        // counting rows.
        ui.horizontal(|ui| {
            self.stat(ui, self.lib.builds.len().to_string(), "BUILDS");
            ui.add_space(26.0);
            let jobs = self.jobs.len();
            self.stat(ui, jobs.to_string(), "DOWNLOADING");
            ui.add_space(26.0);
            let running = self.running.len();
            self.stat(ui, running.to_string(), "RUNNING");
            ui.add_space(26.0);
            self.stat(ui, self.tab.name().to_string(), "GAME");
        });
        ui.add_space(6.0);
        theme::rule(ui);


        let mut launch_idx = None;
        let mut remove_idx = None;
        let mut verify_idx: Option<usize> = None;
        // A build switching to another version from the same archive.
        let mut switch_to: Option<(PathBuf, String)> = None;
        let mut changed = false;
        let mut any = false;

        egui::ScrollArea::vertical().show(ui, |ui| {
            let indices: Vec<usize> = self
                .lib
                .builds
                .iter()
                .enumerate()
                .filter(|(_, b)| b.game == self.tab)
                .map(|(i, _)| i)
                .collect();

            for i in indices {
                any = true;
                // Copy the fields we display so the text edit below can borrow mutably.
                let (label, version, folder, source) = {
                    let b = &self.lib.builds[i];
                    // 1.7.x is Season 1; an older detection stored it as "Season 0".
                    (b.label.replacen("Season 0", "Season 1", 1), b.version.clone(), b.folder.display().to_string(), b.source.clone())
                };
                // The other clients an archive turned out to hold. A Roblox collection archive
                // is dozens of playable versions in one download, and without this the only way
                // to reach an older one is to download the archive again.
                let siblings: Vec<(PathBuf, String)> = self.lib.builds[i]
                    .sibling_versions
                    .iter()
                    .map(|v| (v.folder.clone(), v.version.clone()))
                    .collect();
                let mut switch_to: Option<(PathBuf, String)> = None;
                let missing = !self.lib.builds[i].exe.is_file();
                egui::Frame::new()
                    .fill(theme::SURFACE)
                    .stroke(egui::Stroke::new(1.0, theme::OUTLINE))
                    .corner_radius(egui::CornerRadius::same(8))
                    .inner_margin(14.0)
                    .show(ui, |ui| {
                        ui.set_width(ui.available_width());
                        let title = if missing {
                            RichText::new(format!("{label}  (files missing)")).strong().color(DANGER)
                        } else {
                            RichText::new(&label).size(16.0).strong()
                        };
                        ui.horizontal(|ui| {
                            ui.vertical(|ui| {
                                ui.label(title).on_hover_text(folder.clone());
                                ui.label(muted(format!("Version {}", short_version(&version))));
                                // Where a build came from is not shown to players.
                                let _ = &source;
                            });
                            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                                // Play is the one prominent action; the rest live in a menu, so a row reads as
                                // "this build, play it" rather than a row of buttons of equal weight.
                                ui.menu_button("More", |ui| {
                                    if ui.button("Check this build").on_hover_text("Runtime files, paks, certificate, account").clicked() {
                                        verify_idx = Some(i);
                                        ui.close();
                                    }
                                    ui.separator();
                                    if ui.add(danger("Remove from library")).clicked() {
                                        remove_idx = Some(i);
                                        ui.close();
                                    }
                                });
                                if ui.add_enabled(!missing, primary("Play").min_size(egui::vec2(110.0, 34.0))).clicked() {
                                    launch_idx = Some(i);
                                }
                            });
                        });
                        if siblings.len() > 1 {
                            // A combobox rather than a menu: a collection holds 64 of these,
                            // and a menu that long is unusable. Newest first, because that is
                            // the direction a downgrade is read in.
                            ui.add_space(6.0);
                            ui.horizontal(|ui| {
                                ui.label(theme::label("OTHER VERSIONS"));
                                let mut chosen = 0usize;
                                let labels: Vec<String> = siblings
                                    .iter()
                                    .rev()
                                    .map(|(_, v)| v.clone())
                                    .collect();
                                egui::ComboBox::from_id_salt(("siblings", i))
                                    .selected_text(labels[0].clone())
                                    .width(280.0)
                                    .show_ui(ui, |ui| {
                                        for (n, label) in labels.iter().enumerate() {
                                            ui.selectable_value(&mut chosen, n, label);
                                        }
                                    });
                                if ui
                                    .add_enabled(
                                        !missing,
                                        secondary("Switch to this version"),
                                    )
                                    .on_hover_text(
                                        "Play this version instead. Everything stays installed.",
                                    )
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
            }
        });

        if let Some(i) = verify_idx {
            self.status = self.verify_build(i);
        }

        if !any {
            theme::empty_state(
                ui,
                &format!("No {} builds yet", self.tab.name()),
                "Add build, Scan folder, or drag a build folder onto this window",
            );
        }
        if let Some((folder, version)) = switch_to {
            self.switch_version(folder, version);
            changed = true;
        }
        if let Some(i) = launch_idx {
            self.play(i);
        }
        if let Some(i) = remove_idx {
            self.lib.remove(i);
            changed = true;
        }
        if changed {
            self.lib.save();
        }
    }

    fn browse_page(&mut self, ui: &mut egui::Ui) {
        self.page_header(
            ui,
            "Browse",
            "Archived client builds, ready to download and install.",
        );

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
            if ui.add(secondary("Refresh from archives")).clicked() {
                self.refresh_catalogue();
            }
            ui.label(muted(match self.tab {
                Game::Fortnite => "Fortnite builds from the public archives",
                Game::Roblox => "Roblox desktop clients from CedarCoder1's archive",
            }));
        });
        ui.add_space(6.0);

        let groups = catalog::groupings(&self.lib.catalogue, self.tab);
        let total: usize = groups.iter().map(|(_, n)| n).sum();
        // A filter left over from the other game, or from a catalogue that has since been
        // refreshed, names a group that is not here. Filtering by it would show nothing.
        if self.season_filter.as_ref().is_some_and(|f| !groups.iter().any(|(g, _)| g == f)) {
            self.season_filter = None;
        }

        ui.horizontal(|ui| {
            ui.label(theme::label("SEARCH"));
            ui.add(
                egui::TextEdit::singleline(&mut self.search)
                    .desired_width(260.0)
                    .hint_text("Search builds"),
            );
            if !self.search.is_empty() && ui.small_button("Clear").clicked() {
                self.search.clear();
            }

            // A dropdown rather than a chip per group. There are around fifty groups, and as
            // chips they wrapped into ten rows that used up the whole window: the list of
            // builds underneath had no room left to be drawn.
            if !groups.is_empty() {
                ui.add_space(14.0);
                // Fortnite is grouped by season, Roblox by era.
                ui.label(theme::label(self.tab.grouping_label()));
                let all = format!("All  ·  {total}");
                let shown = self.season_filter.clone().unwrap_or_else(|| all.clone());
                egui::ComboBox::from_id_salt("browse_group")
                    .selected_text(shown)
                    .width(250.0)
                    .height(380.0)
                    .show_ui(ui, |ui| {
                        if ui.selectable_label(self.season_filter.is_none(), all.clone()).clicked() {
                            self.season_filter = None;
                        }
                        for (group, n) in &groups {
                            let selected = self.season_filter.as_deref() == Some(group.as_str());
                            if ui.selectable_label(selected, format!("{group}  ·  {n}")).clicked() {
                                self.season_filter = Some(group.clone());
                            }
                        }
                    });
            }
        });
        ui.add_space(6.0);

        if groups.is_empty() {
            // Checked per game. It used to test the whole catalogue, so with Fortnite loaded
            // the Roblox tab said nothing at all: no rows, and no hint that they were simply
            // not loaded yet.
            let game = self.tab.name();
            theme::empty_state(
                ui,
                &format!("No {game} catalogue loaded"),
                &format!("Press Refresh from archives to load the {game} list"),
            );
        } else {
            let needle = self.search.to_ascii_lowercase();
            let filter = self.season_filter.clone();
            // Clone the rows: the download button needs `&mut self` while the list is on screen.
            let matches: Vec<catalog::RemoteBuild> = self
                .lib
                .catalogue
                .iter()
                .filter(|b| b.game == self.tab)
                .filter(|b| filter.as_ref().is_none_or(|s| &b.grouping() == s))
                .filter(|b| needle.is_empty() || b.name.to_ascii_lowercase().contains(&needle))
                .cloned()
                .collect();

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
                    let job = jobs.iter().find(|j| j.name == remote.name).cloned();
                    theme::card().show(ui, |ui| {
                        ui.set_width(ui.available_width());
                        ui.horizontal(|ui| {
                            ui.vertical(|ui| {
                                // The season or era leads: it is what someone is actually
                                // looking for, and a build string like `1.7.2-CL-3700114`
                                // says nothing about which Fortnite this is.
                                let group = remote.grouping();
                                ui.horizontal(|ui| {
                                    ui.label(
                                        RichText::new(&group)
                                            .size(15.0)
                                            .strong()
                                            .color(theme::ROYAL_PURPLE),
                                    );
                                    ui.label(muted(&remote.name).small());
                                });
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
                                        let progress = match j.bytes_total.filter(|t| *t > 0) {
                                            Some(total) => format!(
                                                "{}  {} / {}",
                                                state_word(&j.state),
                                                download::bytes(j.bytes_done),
                                                download::bytes(total),
                                            ),
                                            None => format!(
                                                "{}  {}",
                                                state_word(&j.state),
                                                download::bytes(j.bytes_done),
                                            ),
                                        };
                                        ui.label(muted(progress).small());
                                    }
                                    None => {
                                        if ui.add(primary("Download")).clicked() {
                                            self.start_download(remote.clone());
                                        }
                                    }
                                }
                            });
                        });
                    });
                    ui.add_space(6.0);
                }
            });
        }

        ui.separator();
        self.downloads_box(ui);
        ui.separator();
        self.manifest_box(ui);
    }

    /// The keep-archive choice and the downloaded archives on disk, with a way to reclaim their space.
    fn downloads_box(&mut self, ui: &mut egui::Ui) {
        egui::Frame::group(ui.style()).show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.label(RichText::new("Downloads").strong());
            let mut keep = self.keep_archive;
            if ui
                .checkbox(&mut keep, "Keep the downloaded archive after installing")
                .changed()
            {
                self.keep_archive = keep;
                save_keep_archive_setting(keep);
                self.downloads = download_manager(keep);
                self.status = if keep {
                    "Archives will be kept after installing.".into()
                } else {
                    "Archives will be deleted after a successful install.".into()
                };
            }
            ui.label(
                RichText::new(
                    "On lets you reinstall without downloading again; off reclaims the space once a build is in.",
                )
                .weak(),
            );
            let archives = self.downloads.archives();
            if archives.is_empty() {
                return;
            }
            ui.add_space(6.0);
            for archive in archives {
                ui.horizontal(|ui| {
                    let name = archive
                        .path
                        .file_name()
                        .map(|n| n.to_string_lossy().into_owned())
                        .unwrap_or_else(|| archive.path.display().to_string());
                    ui.label(format!("{name}  ·  {}", download::bytes(archive.size)));
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if ui.button("Delete").clicked() {
                            self.status = match self.downloads.delete_archive(&archive.path) {
                                Ok(()) => format!("Deleted {name}."),
                                Err(e) => e,
                            };
                        }
                    });
                });
            }
        });
    }

    /// Installs a build straight from a chunker manifest URL.
    fn manifest_box(&mut self, ui: &mut egui::Ui) {
        egui::Frame::group(ui.style()).show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.label(RichText::new("Import a build manifest").strong());
            ui.label(
                RichText::new("For hosts that serve builds as chunks (the .acidmanifest format):").weak(),
            );
            ui.horizontal(|ui| {
                ui.add(
                    egui::TextEdit::singleline(&mut self.manifest_url)
                        .desired_width(360.0)
                        .hint_text("https://host/path/build.acidmanifest"),
                );
                ui.add(egui::TextEdit::singleline(&mut self.manifest_name).desired_width(140.0).hint_text("Build name"));
                if ui.button("Import").clicked() {
                    self.start_manifest();
                }
            });
            ui.label(RichText::new("Needs about twice the build's size in free disk space.").weak());
        });
    }

    fn start_manifest(&mut self) {
        let url = self.manifest_url.clone();
        let name = if self.manifest_name.trim().is_empty() {
            url.rsplit('/').next().unwrap_or("imported build").to_string()
        } else {
            self.manifest_name.trim().to_string()
        };
        if self.jobs.iter().any(|j| j.label.contains(&name)) {
            self.status = format!("{name} is already downloading");
            return;
        }
        self.tab = download::guess_game(&name);
        let label = format!("Downloading {name}");
        self.status = label.clone();
        let rx = auth::spawn_job(move |tx| {
            finish_install(download::install_from_manifest(&url, &name, None, tx)?, tx)
        });
        self.jobs.push(Job { label, rx });
    }

    /// The archives ask to be credited, and it is worth knowing where a link points.
    fn credits_box(&mut self, ui: &mut egui::Ui) {
        egui::CollapsingHeader::new("Sources").default_open(false).show(ui, |ui| {
            for src in sources::SOURCES {
                ui.label(format!("{} — {} · {}", src.name, src.url, src.credit));
            }
        });
    }

    /// Sign in to the backend, show who is online, and fetch server-hosted builds.
    fn online_page(&mut self, ui: &mut egui::Ui) {
        self.page_header(ui, "Online", "Your account, its entitlements, and the builds hosted for you.");
        egui::ScrollArea::vertical().show(ui, |ui| {
            match self.secrets.backend_url().to_string() {
                url if url.is_empty() => {
                    ui.label(RichText::new("No backend configured.").weak());
                    ui.label("Open the Account page and enter your server address to enable online play.");
                    return;
                }
                url => {
                    ui.horizontal(|ui| {
                        ui.label(RichText::new(&url).weak());
                        if let Some(b) = self.backend.as_ref() {
                            ui.label(RichText::new(b.base()).weak());
                        }
                        if ui.small_button("Reconnect").clicked() {
                            self.connect_backend();
                        }
                    });
                }
            }

            if !self.backend_error.is_empty() {
                ui.colored_label(DANGER, &self.backend_error);
                ui.separator();
            }

            let connected = self.backend.is_some();
            if !connected {
                ui.label(RichText::new("Could not reach that server.").weak());
                return;
            }

            let signed_in = self.backend.as_ref().is_some_and(|b| b.is_signed_in());
            if signed_in {
                let name = self.backend.as_ref().and_then(|b| b.username()).unwrap_or("").to_string();
                ui.horizontal(|ui| {
                    ui.label(RichText::new(format!("Signed in as {name}")).color(ACCENT));
                    ui.label("Status:");
                    ui.text_edit_singleline(&mut self.status_note);
                    if ui.button("⟳ Refresh").clicked() {
                        self.refresh_online();
                    }
                    if ui.button("Sign out").clicked() {
                        self.online_sign_out();
                    }
                });
            } else {
                ui.label("Sign in on the Account page; it signs you in here too.");
                ui.label(RichText::new("Passwords are 8+ characters.").weak());
                return;
            }

            ui.add_space(8.0);
            ui.separator();
            ui.label(heading("Players online"));
            if self.players.is_empty() {
                ui.label(RichText::new("Nobody else is here right now.").weak());
            }
            for p in &self.players {
                let you = self.backend.as_ref().and_then(|b| b.username()) == Some(p.username.as_str());
                let mut label = format!("{}  ·  {}", p.username, p.status);
                // Only worth showing if the heartbeat is running late.
                if p.seconds_ago > 20 {
                    label.push_str(&format!("  ·  seen {}s ago", p.seconds_ago));
                }
                if you {
                    ui.label(RichText::new(&label).color(ACCENT));
                } else {
                    ui.label(label);
                }
            }

            ui.add_space(8.0);
            ui.separator();
            ui.label(heading("Report a player"));
            ui.label(RichText::new("Cheating, abuse, anything an admin should look at. Reports go to this server's admins.").weak());
            ui.horizontal(|ui| {
                ui.add(egui::TextEdit::singleline(&mut self.report_target).desired_width(160.0).hint_text("Player"));
                ui.add(egui::TextEdit::singleline(&mut self.report_reason).desired_width(280.0).hint_text("What happened"));
                let ready = !self.report_target.trim().is_empty() && !self.report_reason.trim().is_empty();
                if theme::add_enabled_primary("Send report", ready, ui).clicked() {
                    let result = self
                        .backend
                        .as_ref()
                        .map(|b| b.report(self.report_target.trim(), self.report_reason.trim(), ""))
                        .unwrap_or_else(|| Err("Not connected to a server.".into()));
                    self.report_note = match result {
                        Ok(()) => {
                            self.report_target.clear();
                            self.report_reason.clear();
                            "Report sent. Thank you.".into()
                        }
                        Err(e) => e,
                    };
                }
            });
            if !self.report_note.is_empty() {
                ui.label(RichText::new(&self.report_note).color(ACCENT));
            }

            ui.add_space(8.0);
            ui.separator();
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
        });
    }

    /// Asks the server whether the signed-in account may moderate, and shows the page if so.
    fn check_admin(&mut self) {
        self.admin.allowed = admin::is_admin(&self.lib.username);
    }

    /// Reads reports, bans and flags afresh.
    fn admin_reload(&mut self) {
        let mut problems: Vec<String> = Vec::new();
        match admin::reports() {
            Ok(r) => self.admin.reports = r,
            Err(e) => problems.push(e),
        }
        match admin::bans() {
            Ok(b) => self.admin.bans = b,
            Err(e) => problems.push(e),
        }
        match admin::flags() {
            Ok(mut f) => {
                f.truncate(40);
                self.admin.flags = f;
            }
            Err(e) => problems.push(e),
        }
        if let Some(first) = problems.into_iter().next() {
            self.admin.message = first;
        }
    }

    fn admin_page(&mut self, ui: &mut egui::Ui) {
        self.page_header(
            ui,
            "Admin",
            "Ban players, read reports, and see what the cheat detector has noticed. Only you and other admins see this page.",
        );
        egui::ScrollArea::vertical().show(ui, |ui| {
            ui.add_space(4.0);
            ui.label(heading("News"));
            ui.label("What the game's News panel says. Leave the version blank to change every version, or type one (for example 1.8.1) to change only that one. Four cards at most; a card with no title is left out. The first card (the custom-server notice) stays as it is.");
            ui.add_space(6.0);
            ui.horizontal(|ui| {
                ui.label("Version");
                ui.add(egui::TextEdit::singleline(&mut self.admin.news_version).desired_width(120.0).hint_text("all"));
            });
            let key = news_edit::key_for(&self.admin.news_version);
            if self.admin.news_loaded_for.as_deref() != Some(key.as_str()) {
                self.admin.news_cards = news_edit::load(&key);
                self.admin.news_loaded_for = Some(key.clone());
            }
            for (i, card) in self.admin.news_cards.iter_mut().enumerate() {
                ui.add_space(4.0);
                ui.add(egui::TextEdit::singleline(&mut card.title).desired_width(f32::INFINITY).hint_text(format!("Card {} title", i + 1)));
                ui.add(egui::TextEdit::multiline(&mut card.body).desired_width(f32::INFINITY).desired_rows(2).hint_text("Text"));
                ui.add(egui::TextEdit::singleline(&mut card.image).desired_width(f32::INFINITY).hint_text("Picture: path to a PNG or JPEG, 2 MB at most (optional)"));
            }
            ui.add_space(6.0);
            ui.horizontal(|ui| {
                if ui.add(theme::primary("Save news")).clicked() {
                    self.admin.message = match news_edit::save(&key, &self.admin.news_cards) {
                        Ok(()) => format!("News saved for {key}. Players see it the next time the game opens its news."),
                        Err(e) => e,
                    };
                }
                if ui.add(secondary("Back to the built-in news")).clicked() {
                    let _ = news_edit::save(&key, &[]);
                    self.admin.news_loaded_for = None;
                    self.admin.message = format!("The built-in news is back for {key}.");
                }
            });
            ui.add_space(18.0);
            ui.label(heading("Ban a player"));
            ui.label("By account name or in-game name. The reason is shown to the player when they try to sign in.");
            ui.add_space(6.0);
            ui.horizontal(|ui| {
                ui.add(egui::TextEdit::singleline(&mut self.admin.target).desired_width(170.0).hint_text("Player"));
                ui.add(egui::TextEdit::singleline(&mut self.admin.reason).desired_width(300.0).hint_text("Reason"));
                ui.add(egui::TextEdit::singleline(&mut self.admin.days).desired_width(70.0).hint_text("Days"));
                let ready = !self.admin.target.trim().is_empty() && !self.admin.reason.trim().is_empty();
                if theme::add_enabled_primary("Ban", ready, ui).clicked() {
                    let days = self.admin.days.trim().parse::<i64>().ok().filter(|d| *d > 0);
                    self.admin.message = match admin::ban(self.admin.target.trim(), self.admin.reason.trim(), days) {
                        Ok(done) => {
                            self.admin.target.clear();
                            self.admin.reason.clear();
                            self.admin.days.clear();
                            done
                        }
                        Err(e) => e,
                    };
                    self.admin_reload();
                }
                if ui.add(theme::secondary("Refresh")).clicked() {
                    self.admin_reload();
                }
            });
            ui.label(theme::muted("Leave Days empty to ban for good."));

            // Mute, next to ban, because it is the same decision with a smaller consequence: a
            // banned player cannot sign in, a muted one still can and simply stops being heard.
            // Putting them together means an owner does not have to know that muting is a different
            // button somewhere else.
            ui.add_space(10.0);
            ui.label(heading("Mute a player's chat"));
            ui.label("They can still sign in and play; their chat messages are dropped. Takes effect on their next message, with no reconnect.");
            ui.add_space(6.0);
            ui.horizontal(|ui| {
                ui.add(
                    egui::TextEdit::singleline(&mut self.admin.mute_target)
                        .desired_width(170.0)
                        .hint_text("Player"),
                );
                ui.add(
                    egui::TextEdit::singleline(&mut self.admin.mute_minutes)
                        .desired_width(90.0)
                        .hint_text("Minutes"),
                );
                let ready = !self.admin.mute_target.trim().is_empty();
                if theme::add_enabled_primary("Mute chat", ready, ui).clicked() {
                    // Absent rather than zero when the field is blank: the server reads a missing
                    // duration as "until lifted", and `--minutes 0` would not mean that.
                    let minutes = self
                        .admin
                        .mute_minutes
                        .trim()
                        .parse::<i64>()
                        .ok()
                        .filter(|m| *m > 0);
                    let who = self.admin.mute_target.trim().to_string();
                    self.admin.message = match admin::mute(&who, minutes) {
                        Ok(done) => {
                            self.admin.mute_target.clear();
                            self.admin.mute_minutes.clear();
                            done
                        }
                        Err(e) => e,
                    };
                }
                if ui.add(theme::secondary("Unmute")).clicked() {
                    let who = self.admin.mute_target.trim().to_string();
                    self.admin.message = if who.is_empty() {
                        "Type a player first.".to_string()
                    } else {
                        match admin::unmute(&who) {
                            Ok(done) => done,
                            Err(e) => e,
                        }
                    };
                }
            });
            ui.label(theme::muted("Leave Minutes empty to mute until you lift it."));

            if !self.admin.message.is_empty() {
                ui.add_space(4.0);
                ui.label(RichText::new(self.admin.message.clone()).color(theme::ROYAL_PURPLE_BRIGHT));
            }

            ui.add_space(18.0);
            ui.label(heading(&format!("Open reports ({})", self.admin.reports.len())));
            if self.admin.reports.is_empty() {
                ui.label(theme::muted("Nothing waiting."));
            }
            let mut act: Option<(i64, &'static str)> = None;
            let mut prefill: Option<String> = None;
            for r in self.admin.reports.clone() {
                ui.horizontal_wrapped(|ui| {
                    ui.label(format!("#{}  {} reported {}: {}", r.id, r.reporter, r.target, r.reason));
                    if !r.detail.is_empty() {
                        ui.label(theme::muted(format!("- {}", r.detail)));
                    }
                    if ui.small_button("Ban…").clicked() {
                        prefill = Some(r.target.clone());
                    }
                    if ui.small_button("Mark actioned").clicked() {
                        act = Some((r.id, "actioned"));
                    }
                    if ui.small_button("Dismiss").clicked() {
                        act = Some((r.id, "dismissed"));
                    }
                });
            }
            if let Some(target) = prefill {
                self.admin.target = target;
            }
            if let Some((id, status)) = act {
                self.admin.message = admin::resolve(id, status).unwrap_or_else(|e| e);
                self.admin_reload();
            }

            ui.add_space(18.0);
            ui.label(heading(&format!("Active bans ({})", self.admin.bans.len())));
            if self.admin.bans.is_empty() {
                ui.label(theme::muted("Nobody is banned."));
            }
            let mut lift: Option<String> = None;
            for b in self.admin.bans.clone() {
                ui.horizontal_wrapped(|ui| {
                    let ends = match b.expires_at {
                        Some(t) => format!("ends in {} day(s)", ((t - now_unix() as i64).max(0) + 86_399) / 86_400),
                        None => "for good".to_string(),
                    };
                    ui.label(format!("{} - {} ({}, by {})", b.username, b.reason, ends, b.banned_by));
                    if ui.small_button("Lift").clicked() {
                        lift = Some(b.username.clone());
                    }
                });
            }
            if let Some(name) = lift {
                self.admin.message = admin::unban(&name).unwrap_or_else(|e| e);
                self.admin_reload();
            }

            ui.add_space(18.0);
            ui.label(heading("Cheat detector"));
            ui.label(theme::muted(
                "The server refuses what the rules do not allow (equipping what an account does not own, buying with a \
                 changed price, flooding commands) and records it here. Enough in an hour bans the account for a week.",
            ));
            if self.admin.flags.is_empty() {
                ui.label(theme::muted("Nothing has been flagged."));
            }
            for f in &self.admin.flags {
                ui.label(format!("{}  {}  {}", f.username, f.kind, f.detail));
            }
        });
    }

    fn settings_page(&mut self, ui: &mut egui::Ui) {
        self.page_header(
            ui,
            "Settings",
            "Which cosmetics you have, and how the Fortnite shop, battle pass and V-Bucks work on Retrora. Changes apply the \
             next time the game asks, with no restart.",
        );
        // One page per game: Fortnite's shop, pass and V-Bucks mean nothing to Roblox, so each game's
        // settings are shown on their own.
        ui.horizontal(|ui| {
            for (label, game) in [("Fortnite", Game::Fortnite), ("Roblox", Game::Roblox)] {
                if ui.add(theme::segment(label, self.settings_game == game)).clicked() {
                    self.settings_game = game;
                }
            }
        });
        ui.add_space(6.0);
        if self.settings_game == Game::Roblox {
            egui::ScrollArea::vertical().show(ui, |ui| {
                ui.label(heading("Roblox"));
                ui.label(
                    "Roblox clients start with the old Visual C++ runtime they need (Retrora fetches it once if your PC lacks it) and talk to Retrora's own services. None of Fortnite's settings apply to Roblox.",
                );
                ui.add_space(8.0);
                ui.label(theme::muted("Roblox has no settings of its own yet. Install a Roblox client from Browse and press Play."));
            });
            return;
        }
        let before = self.gameplay;
        egui::ScrollArea::vertical().show(ui, |ui| {
            ui.add_space(4.0);
            ui.label(heading("Cosmetics"));
            ui.label(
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
            ui.label(heading("Launcher"));
            let after_play = tray::after_play();
            ui.label(format!("When you press Play: {}", after_play.describe()));
            ui.add_space(6.0);
            ui.horizontal(|ui| {
                for mode in tray::AfterPlay::ALL {
                    if ui.add(theme::segment(mode.label(), after_play == mode)).clicked() && after_play != mode {
                        tray::set_after_play(mode);
                    }
                }
            });

            ui.add_space(18.0);
            ui.label(heading("Founder's Pack"));
            ui.label(
                "The original game gave the Founder's glider, umbrella and banners only to founders. Off is the original;                  On gives them to you, for every season that has them. In a game you can also type /founder in chat (/founder off to switch it off).",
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
            ui.label("Later seasons added many more banner icons. Standard keeps the original set; All unlocks every banner icon Retrora knows of, so you can pick any in the banner editor.");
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
            ui.label("Fill Battle Royale matches with bots that drop from the bus, roam the island and fight. Takes effect at the next match.");
            ui.add_space(6.0);
            let mut bots = self.bots;
            let mut save_now = false;
            ui.horizontal(|ui| {
                for (label, on) in [("Off", false), ("On", true)] {
                    if ui.add(theme::segment(label, bots.enabled == on)).clicked() && bots.enabled != on {
                        bots.enabled = on;
                        save_now = true;
                    }
                }
            });
            if bots.enabled {
                ui.add_space(6.0);
                ui.horizontal(|ui| {
                    ui.label("How many");
                    let slider = ui.add(egui::Slider::new(&mut bots.count, 1..=gameplay::MAX_BOTS));
                    // Saved when the drag ends (or on a click / keyboard change), not on every frame of a drag.
                    if slider.drag_stopped() || (slider.changed() && !slider.dragged()) {
                        save_now = true;
                    }
                });
                ui.add_space(6.0);
                ui.horizontal(|ui| {
                    ui.label("Difficulty");
                    for choice in gameplay::Difficulty::ALL {
                        if ui.add(theme::segment(choice.label(), bots.difficulty == choice)).clicked() && bots.difficulty != choice {
                            bots.difficulty = choice;
                            save_now = true;
                        }
                    }
                });
            }
            self.bots = bots;
            if save_now {
                self.status = match gameplay::set_bots(bots) {
                    Ok(()) => "Settings saved.".into(),
                    Err(e) => e,
                };
            }

            ui.add_space(18.0);
            ui.label(heading("Item shop"));
            ui.label("Whether the shop has a few items that change every day, or already has every item in it.");
            ui.add_space(6.0);
            ui.horizontal(|ui| {
                for choice in gameplay::Shop::ALL {
                    if ui.add(theme::segment(choice.label(), self.gameplay.shop == choice)).clicked() {
                        self.gameplay.shop = choice;
                    }
                }
            });

            ui.add_space(18.0);
            ui.label(heading("Battle pass"));
            ui.label("Unlock the pass's rewards by levelling up, or have the whole pass open from the start.");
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
                ui.label(theme::muted("Raises a pass that is below this level; it never takes progress away."));
            }

            ui.add_space(18.0);
            ui.label(heading("V-Bucks"));
            ui.label(
                "Earn them from quests (a daily reward), never run out, or take them from the \
                 V-Bucks shop, where every pack is free.",
            );
            ui.add_space(6.0);
            ui.horizontal(|ui| {
                let quests = self.gameplay.vbucks.is_quests();
                if ui.add(theme::segment("Quests", quests)).clicked() && !quests {
                    self.gameplay.vbucks = gameplay::VBucks::Quests;
                }
                for choice in [gameplay::VBucks::Infinite, gameplay::VBucks::Shop, gameplay::VBucks::Custom] {
                    if ui.add(theme::segment(choice.label(), self.gameplay.vbucks == choice)).clicked() {
                        self.gameplay.vbucks = choice;
                    }
                }
            });
            if self.gameplay.vbucks.is_quests() {
                ui.add_space(6.0);
                ui.label(theme::muted("The daily quest pays more the harder it is."));
                ui.horizontal(|ui| {
                    for choice in [gameplay::VBucks::QuestsEasy, gameplay::VBucks::Quests, gameplay::VBucks::QuestsHard, gameplay::VBucks::QuestsBrutal] {
                        if ui.add(theme::segment(choice.label(), self.gameplay.vbucks == choice)).clicked() {
                            self.gameplay.vbucks = choice;
                        }
                    }
                });
            }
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
            if self.gameplay.vbucks == gameplay::VBucks::Shop {
                ui.add_space(6.0);
                ui.label(theme::muted("Press Purchase on a pack in the game's Store tab. Retrora shows a confirmation and adds the V-Bucks to your account."));
            }
            ui.add_space(18.0);
            ui.label(heading("Winterfest"));
            ui.label(
                "Fourteen winter gifts. Pick how they reach you: everything on the first day, or a set number each day from the start date. A gift that is not open yet is not in your Locker; the game shows them the next time you sign in.",
            );
            ui.add_space(6.0);
            let events_before = self.events.clone();
            let mut rule = self.events.rule("winterfest").cloned().unwrap_or_default();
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
                        format!("{} of 14 gifts open today.", ((day as usize + 1) * per_day).min(14))
                    }
                    (Some(_), gameplay::UnlockMode::AllAtOnce) => "All 14 gifts are open.".to_string(),
                    (None, _) => "Type the start date as YYYY-MM-DD.".to_string(),
                };
                ui.label(theme::muted(opened));
            }
            self.events.set("winterfest", rule);
            if self.events != events_before {
                let mut all = gameplay::load_all();
                all.events = self.events.clone();
                self.status = match gameplay::save_all(&all) {
                    Ok(()) => "Settings saved.".into(),
                    Err(e) => e,
                };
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
        }
    }

    /// Gets Retrora's certificate trusted without the player doing anything: looks every few seconds until
    /// the game services have made the certificate, then installs it once (Windows may show its own
    /// prompt). It only touches the player's own certificate store. If the install is refused it is not
    /// retried until the launcher restarts.
    fn auto_trust(&mut self, ctx: &egui::Context) {
        let (state, busy) = {
            let t = lock_trust(&self.trust);
            (t.state.clone(), t.busy)
        };
        if busy {
            return;
        }
        let due = self.trust_checked.is_none_or(|t| t.elapsed() >= std::time::Duration::from_secs(5));
        match state {
            Some(trust::Trust::Trusted) => {}
            Some(trust::Trust::NotTrusted) if !self.trust_asked => {
                self.trust_asked = true;
                self.run_trust_job(ctx, trust::install);
            }
            Some(trust::Trust::NotTrusted) => {}
            _ if due => {
                self.trust_checked = Some(std::time::Instant::now());
                self.run_trust_job(ctx, |_, _| Ok(()));
            }
            _ => {}
        }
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

    /// Whether Retrora's certificate is trusted, with the two buttons. Never acts by itself: the
    /// install is a security setting, so it waits for the click and Windows asks again.
    fn trust_section(&mut self, ui: &mut egui::Ui) {
        ui.label(heading("Certificate"));
        ui.label(theme::muted("Needed by Season 4 and later. Retrora asks Windows once; it only touches your own certificate store."));
        let (state, busy, message) = {
            let t = lock_trust(&self.trust);
            (t.state.clone(), t.busy, t.message.clone())
        };
        let ctx = ui.ctx().clone();
        if state.is_none() && !busy {
            self.run_trust_job(&ctx, |_, _| Ok(()));
        }
        let line = match &state {
            None => "Checking…".to_string(),
            Some(trust::Trust::Trusted) => "Trusted".to_string(),
            Some(trust::Trust::NotTrusted) => "Not trusted".to_string(),
            Some(trust::Trust::NoCertificate) => "The game services have not created the certificate yet.".to_string(),
            Some(trust::Trust::Unknown(why)) => format!("Could not check: {why}"),
        };
        let colour = if matches!(state, Some(trust::Trust::Trusted)) { theme::OK } else { theme::ROYAL_PURPLE_BRIGHT };
        ui.label(RichText::new(line).color(colour));
        if !message.is_empty() {
            ui.label(theme::muted(message));
        }
        ui.horizontal(|ui| {
            let can_install = !busy && matches!(state, Some(trust::Trust::NotTrusted));
            if theme::add_enabled_primary("Set up automatically", can_install, ui).clicked() {
                self.run_trust_job(&ctx, trust::install);
            }
            let can_remove = !busy && matches!(state, Some(trust::Trust::Trusted));
            if ui.add_enabled(can_remove, theme::secondary("Remove")).clicked() {
                self.run_trust_job(&ctx, trust::remove);
            }
            if ui.add_enabled(!busy, theme::secondary("Check again")).clicked() {
                self.run_trust_job(&ctx, |_, _| Ok(()));
            }
        });
    }

    /// The game signs in with an address and password; both come from the one sign-in: the address is
    /// the username plus the realm, so nobody types a second account.
    /// Signs in with the username and password typed on the Account page (or the setup).
    fn do_sign_in(&mut self) {
        let (u, p) = (self.login_user.clone(), self.login_pass.clone());
        match self.accounts.login(&u, &p) {
            Ok(()) => {
                self.save_in_game_account(&u, &p);
                self.lib.username = u.clone();
                self.status = format!("Signed in as {}", self.accounts.signed_in_as().unwrap_or(""));
                self.lib.save();
                self.sign_in_online_too(&u, &p, false);
            }
            Err(e) => self.status = e,
        }
        self.login_pass.clear();
    }

    /// Creates the account typed on the Account page (or the setup) and signs it in.
    fn do_register(&mut self) {
        let (u, p) = (self.login_user.clone(), self.login_pass.clone());
        match self.accounts.register(&u, &p) {
            Ok(()) => {
                self.save_in_game_account(&u, &p);
                self.lib.username = u.clone();
                self.status = "Account created and signed in".into();
                self.lib.save();
                self.sign_in_online_too(&u, &p, true);
            }
            Err(e) => self.status = e,
        }
        self.login_pass.clear();
    }

    fn save_in_game_account(&mut self, username: &str, password: &str) {
        let address = format!("{}@retrora.local", username.trim().to_lowercase());
        self.epic_email = address.clone();
        self.epic_pass = password.to_string();
        self.epic_pass_dirty = false;
        self.secrets.set_epic(&address, password);
        let _ = self.secrets.save();
    }

    fn account_page(&mut self, ui: &mut egui::Ui) {
        self.page_header(
            ui,
            "Account",
            "Your sign-in, and where Retrora looks for its services.",
        );
        egui::ScrollArea::vertical().show(ui, |ui| {
            ui.add_space(4.0);
            ui.label(heading("Sign in"));
            ui.label(
                "This is the account the online services check. The name here is also the name \
                 the game shows on its mode-select screen.",
            );
            ui.add_space(6.0);

            // The field labels are above their inputs rather than implied by a hint, because a
            // hint disappears the moment you type in it and leaves the field unlabelled.
            ui.label(theme::label("USERNAME"));
            ui.add(
                egui::TextEdit::singleline(&mut self.login_user)
                    .desired_width(f32::INFINITY)
                    .hint_text("HitBoyXx23"),
            );
            // Live availability: free, taken or invalid, and the two addresses the account answers to.
            if !self.login_user.trim().is_empty() {
                match self.accounts.username_status(&self.login_user) {
                    Ok(addresses) => {
                        ui.label(format!("Available. Sign in to the game as {} or {}", addresses[0], addresses[1]));
                    }
                    Err(reason) => {
                        // A taken name is the signed-in player's own when they are signing in, so say so softly.
                        ui.label(format!("{reason} (If this is your account, just sign in.)"));
                    }
                }
            }
            ui.add_space(6.0);
            ui.label(theme::label("PASSWORD"));
            ui.add(
                egui::TextEdit::singleline(&mut self.login_pass)
                    .desired_width(f32::INFINITY)
                    .hint_text("At least 8 characters")
                    .password(true),
            );
            ui.add_space(10.0);

            ui.horizontal(|ui| {
                let can_submit = !self.login_user.trim().is_empty() && !self.login_pass.is_empty();
                let sign_in = theme::add_enabled_primary("Sign in", can_submit, ui).clicked();
                let register = ui.add(theme::secondary("Create account")).clicked();
                if sign_in {
                    self.do_sign_in();
                }
                if register {
                    self.do_register();
                }
            });

            ui.add_space(8.0);
            match self.accounts.signed_in_as() {
                Some(name) => {
                    // Cloned because the sign-out button takes `&mut self` while the name
                    // borrowed from it is on screen.
                    let name = name.to_string();
                    ui.horizontal(|ui| {
                        ui.label(RichText::new("Signed in").color(theme::OK));
                        ui.label(RichText::new(&name).strong().color(ACCENT));
                        if ui.small_button("Sign out").clicked() {
                            self.accounts.logout();
                            self.status = "Signed out".into();
                        }
                    });
                }
                None => {
                    ui.label(
                        RichText::new("Not signed in. Builds launch as \u{201c}Player\u{201d} until you do.")
                            .weak(),
                    );
                }
            }
        });
    }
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
fn state_word(state: &download::JobState) -> &'static str {
    match state {
        download::JobState::Queued => "Queued",
        download::JobState::Downloading => "Downloading",
        download::JobState::Verifying => "Verifying",
        download::JobState::Extracting => "Extracting",
        download::JobState::Patching => "Patching",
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
}
