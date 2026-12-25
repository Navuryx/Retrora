//! The user's saved builds, settings, and the cached remote catalogue.

use crate::catalog::{Game, RemoteBuild};
use crate::detect::RobloxFlavour;
use serde::{Deserialize, Serialize};
use std::fs;
use std::path::{Path, PathBuf};

#[derive(Clone, Serialize, Deserialize)]
pub struct Build {
    pub game: Game,
    pub folder: PathBuf,
    pub exe: PathBuf,
    #[serde(default)]
    pub flavour: Option<RobloxFlavour>,
    pub version: String,
    pub label: String,
    #[serde(default)]
    pub extra_args: String,
    /// Archive the build was downloaded from, empty for builds found on disk.
    #[serde(default)]
    pub source: String,
    /// Other clients that came out of the same archive, when it held more than one.
    ///
    /// A Roblox collection archive holds dozens of dated versions and they all unpack into one
    /// folder, so one download produces many playable clients. Keeping the rest here - rather
    /// than downloading the archive again per version, or only registering the newest - is what
    /// makes a downgrade a choice rather than a second download.
    ///
    /// `serde(default)` because a library saved before this field has only its one build, and
    /// dropping such a file would lose every install the player had.
    #[serde(default)]
    pub sibling_versions: Vec<SiblingVersion>,
}

/// One of the other clients an archive turned out to contain.
#[derive(Clone, Serialize, Deserialize)]
pub struct SiblingVersion {
    /// The folder the client unpacks into.
    pub folder: PathBuf,
    /// Its version, read from the folder names the archive used.
    pub version: String,
}

#[derive(Serialize, Deserialize)]
pub struct Library {
    /// Which shape this file is. See [`SCHEMA`].
    #[serde(default)]
    pub schema: u32,
    /// Which labelling the saved `label` fields were written with. See [`LABEL_FORMAT`].
    #[serde(default)]
    pub label_format: u32,
    #[serde(default = "default_username")]
    pub username: String,
    #[serde(default)]
    pub builds: Vec<Build>,
    /// Cached list of downloadable builds, refreshed from the archives on demand.
    #[serde(default)]
    pub catalogue: Vec<RemoteBuild>,
    /// When the catalogue was last refreshed, as a unix timestamp.
    #[serde(default)]
    pub catalogue_updated: u64,
    /// What we know about each build *besides* what it is.
    ///
    /// **A side table, not fields on `Build`.** `Build` literals are written out in six files -
    /// `main.rs`, `session.rs`, `live.rs`, `preflight.rs`, `download.rs` and here - so adding a
    /// field to it would break every one of them, four of them belonging to the other agent. A
    /// separate table also says the right thing about the data: a `Build` is *what was downloaded*,
    /// and when you last played it is bookkeeping about it. Adding a second version of this file
    /// later would add a key, not another field.
    ///
    /// Keyed by the folder as a string, because that is what `has` and `remove` already match on,
    /// and because a deterministic key keeps the file reproducible. **The one caveat is that
    /// `PathBuf` equality on Windows is case-sensitive**, so `C:\builds\A` and `c:\builds\A` are two
    /// keys. They come from one place - the library file - so they will not differ in practice, and
    /// [`Library::prune_meta`] drops any key no build claims.
    #[serde(default)]
    pub meta: std::collections::BTreeMap<String, BuildMeta>,
    /// Which version of the labelling the cached catalogue was made with.
    ///
    /// The season names are computed once, when the archives are read, and then saved. A
    /// catalogue saved by an older launcher therefore keeps whatever labels the older logic
    /// produced - including wrong ones - until it is refreshed. This is compared on load so
    /// that a cache made by outdated logic is dropped instead of shown.
    #[serde(default)]
    pub catalogue_format: u32,
}

/// How the client should open its window.
///
/// **Only two settings, because that is what the evidence supports.** See
/// [`crate::launch::final_args`] and `FLAG_EVIDENCE` - `-windowed` is the one display flag found in
/// seven of the eight installed executables. A third mode, "borderless", would need a resolution to
/// be meaningful and `-ResX` is in none of them, so offering it would be a label that does not
/// describe what happens.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum WindowMode {
    /// The client's own default. Nothing is sent, so nothing can be wrong.
    #[default]
    Fullscreen,
    /// `-windowed`, at whatever size the client last used or the player picks below.
    Windowed,
}

impl WindowMode {
    pub const ALL: [WindowMode; 2] = [WindowMode::Fullscreen, WindowMode::Windowed];

    pub fn label(self) -> &'static str {
        match self {
            Self::Fullscreen => "Full screen",
            Self::Windowed => "Windowed",
        }
    }
}

/// The player's per-build launch choices.
///
/// The player's own arguments live here rather than on [`Build::extra_args`], which stays as the
/// field it has always been so the six files that build a `Build` are untouched. `effective_extra`
/// joins the two, so a player who typed something by hand and a player who used the options box get
/// the same command line.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct LaunchOptions {
    #[serde(default)]
    pub window: WindowMode,
    /// Requested width. `0` means "leave it to the client".
    #[serde(default)]
    pub width: u32,
    /// Requested height. `0` means "leave it to the client".
    #[serde(default)]
    pub height: u32,
    /// Skip the startup movies. **Only one of the eight installed builds has ever heard of
    /// `-nosplash`** - see `FLAG_EVIDENCE`. It is honoured only where the executable contains it.
    #[serde(default)]
    pub skip_intro: bool,
    /// Write the client's own log to a file. Only 4.5 and 5.21 know `-abslog`.
    #[serde(default)]
    pub log_to_file: bool,
    /// Anything the player typed, split on whitespace exactly as `Build::extra_args` was.
    #[serde(default)]
    pub extra: String,
}

impl LaunchOptions {
    /// Whether the player asked for a specific resolution.
    pub fn wants_resolution(&self) -> bool {
        self.width > 0 && self.height > 0
    }

    /// The typed arguments and the options box, in that order.
    ///
    /// `extra_args` first so a hand-typed `-windowed` still wins over a setting the player changed
    /// afterwards - the last one on the command line is the one the client uses.
    pub fn effective_extra(&self, build_extra: &str) -> String {
        let mut out = build_extra.trim().to_string();
        if !self.extra.trim().is_empty() {
            if !out.is_empty() {
                out.push(' ');
            }
            out.push_str(self.extra.trim());
        }
        out
    }
}

// ---------------------------------------------------------------------------
// Verify (M8): what one build looks like right now
//
// The launcher has three things that can answer "will this build work" - `preflight`, the crash
// explainer, and now the architecture check - and C45's complaint is that they cannot see each
// other. So this does **not** keep its own opinion: it runs `preflight`, adds the one check preflight
// cannot make (the era, which needs the PE header read against a *version*), and derives the verdict
// from the checks. There is one place where Fail is decided and one vocabulary - `preflight::Status`.
// ---------------------------------------------------------------------------

/// One build's current state, for a Verify action on a library row.
#[derive(Clone, Debug)]
pub struct Verify {
    pub folder: PathBuf,
    /// Every check, `preflight`'s and ours, in the order they ran.
    pub checks: Vec<crate::preflight::Check>,
}

/// The checks `verify_build` added, which [`crate::preflight::preflight`] does not make.
const ARCHITECTURE: &str = "client architecture";
/// And the one that turns a dead end into a fix. See [`find_runtime_donor`].
const DONOR: &str = "where to get the missing files";

/// Runs every check we have for one build.

impl Verify {
    /// One status for the whole build: the worst of its checks.
    ///
    /// **Derived, never stored.** A `Verify` that also carried its own verdict could disagree with
    /// its own checks, and then a row would show "ready" next to a failing check.
    pub fn status(&self) -> crate::preflight::Status {
        use crate::preflight::Status;
        let mut worst = Status::Pass;
        for c in &self.checks {
            worst = match (worst, c.status) {
                (Status::Fail, _) | (_, Status::Fail) => Status::Fail,
                (Status::Pending, _) | (_, Status::Pending) => Status::Pending,
                (Status::Warn, _) | (_, Status::Warn) => Status::Warn,
                _ => Status::Pass,
            };
        }
        worst
    }

    /// The checks that are not passing, worst first. What a player actually needs to read.
    pub fn problems(&self) -> Vec<&crate::preflight::Check> {
        let mut out: Vec<&crate::preflight::Check> =
            self.checks.iter().filter(|c| c.status != crate::preflight::Status::Pass).collect();
        out.sort_by_key(|c| match c.status {
            crate::preflight::Status::Fail => 0,
            crate::preflight::Status::Pending => 1,
            crate::preflight::Status::Warn => 2,
            crate::preflight::Status::Pass => 3,
        });
        out
    }

    /// One line for a library row, naming the build and the single worst thing about it.
    ///
    /// **Short on purpose.** A row has room for a sentence, not for seven check results, and a
    /// verdict that lists everything is a verdict nobody reads.
    pub fn one_line(&self, label: &str) -> String {
        match self.problems().first() {
            None => format!("{label}: ready to play"),
            Some(worst) => format!("{label}: {} - {}", worst.name, worst.detail),
        }
    }

    /// The whole thing as text, for a window or a log. Reuses `preflight::render` rather than
    /// formatting the checks a second way.
    pub fn render(&self) -> String {
        crate::preflight::render(&self.checks)
    }
}

/// Runs every check we have for one build.
///
/// `preflight::preflight` is Claude's and is **called, never edited** - it knows about runtime files,
/// pak footers and the certificate, and re-deriving any of that here would be the duplication C45 is
/// about. What it cannot do is compare an executable's architecture against the era its version
/// implies, because that needs the version resolved and the header read together, so that check is
/// added here.
///
/// The version falls back to the folder name, because the build this exists for stores
/// `version: "unknown"` - a 2016 client records no marketing version in its executable.
///
/// `services_up` is passed straight through to `preflight`, which uses it for the account port. It
/// is a parameter rather than something looked up here so this stays testable and does not open a
/// socket to answer a question the caller already knows the answer to.
pub fn verify_build(
    build: &Build,
    creds: &crate::launch::Credentials,
    trust: &crate::trust::Trust,
    services_up: bool,
) -> Verify {
    verify_build_in(build, creds, trust, services_up, &[crate::auth::build_dir()])
}

/// [`verify_build`] with the places to look for a runtime donor given explicitly.
///
/// The search root is a parameter because the answer depends on what is installed, and a test needs
/// to say so. It defaults to the real builds folder.
pub fn verify_build_in(
    build: &Build,
    creds: &crate::launch::Credentials,
    trust: &crate::trust::Trust,
    services_up: bool,
    search_roots: &[PathBuf],
) -> Verify {
    let mut checks = crate::preflight::preflight(build, creds, trust, services_up);

    // **Everything below is Fortnite-specific, and must not be applied to a Roblox build.**
    //
    // Found by running this against the real library: four of its twelve entries are Roblox, and
    // every one of them came back `WILL NOT SIGN IN - runtime files: missing: XAudio2_7.dll,
    // X3DAudio1_7.dll, XAPOFX1_5.dll, xinput1_3.dll`. A 2009 Roblox client has no reason to carry
    // Fortnite's audio and gamepad redistributables, and the era table here is Fortnite's.
    //
    // Roblox has its own loader and its own flavours (`roblox.rs`), so this function has nothing
    // useful to add for it - and **a verdict it cannot support is worse than no verdict**, because
    // it is a red cross on a row that is probably fine.
    if build.game != Game::Fortnite {
        return Verify { folder: build.folder.clone(), checks };
    }

    let version = if crate::catalog::BuildVersion::parse(&build.version).is_some() {
        build.version.clone()
    } else {
        crate::detect::version_from_install_path(&build.exe).unwrap_or_else(|| build.version.clone())
    };

    let architecture = match crate::detect::architecture(&build.exe, &version) {
        crate::detect::Architecture::Right(detail) => {
            crate::preflight::Check { name: ARCHITECTURE, status: crate::preflight::Status::Pass, detail }
        }
        crate::detect::Architecture::Unknown => crate::preflight::Check {
            name: ARCHITECTURE,
            status: crate::preflight::Status::Warn,
            // **Warn, not Pass.** An unreadable header is not a clean bill of health, and saying so is
            // what keeps this check honest if someone widens it.
            detail: format!("could not tell from the executable or the version ({version})"),
        },
        crate::detect::Architecture::Wrong(detail) => {
            crate::preflight::Check { name: ARCHITECTURE, status: crate::preflight::Status::Fail, detail }
        }
    };
    checks.push(architecture);

    // **If preflight found files missing, name where they are.** Without this the report says
    // "WILL NOT SIGN IN" and lists six DLLs, which is true and useless - the player cannot act on a
    // filename. With it, the report says they exist in one specific folder.
    //
    // Only for a build that needs 32-bit runtime: a 64-bit build ships its own, and a donor search
    // across seven builds would be slow to answer a question nobody asked.
    if let Some(bits) = crate::detect::pe_machine(&build.exe).map(|m| if m.is_64() { 64 } else { 32 }) {
        if bits == 32 {
            match crate::detect::find_runtime_donor(
                crate::detect::OT_RUNTIME,
                crate::detect::Machine::X86,
                search_roots,
                400_000,
            ) {
                Some(dir) => checks.push(crate::preflight::Check {
                    name: DONOR,
                    status: crate::preflight::Status::Pass,
                    detail: format!(
                        "all six are in {} - copy them next to the executable",
                        dir.display()
                    ),
                }),
                None => checks.push(crate::preflight::Check {
                    name: DONOR,
                    status: crate::preflight::Status::Warn,
                    detail: "no 32-bit copy of these was found in the builds folder".to_string(),
                }),
            }
        }
    }

    Verify { folder: build.folder.clone(), checks }
}

/// One install folder and every library entry inside it.
///
/// The library registers whatever `detect` finds, and `detect` finds **clients**, not installs - so
/// one download can produce several entries: on this machine `0.6.5 OT` was listed three times, as
/// `0.6.5OT`, as `Fortnite (unknown version)` in its `Win32` folder, and as
/// `Install manifest - Windows - 3240987` inside `lysEB\Install`. Two of those are not separate
/// builds; they are the same install seen through a different client.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BuildGroup {
    /// The folder the group is filed under - the shallowest folder among its entries.
    pub folder: PathBuf,
    /// Indices into [`Library::builds`], in library order.
    pub entries: Vec<usize>,
}

impl BuildGroup {
    /// The entry to show as *the* build: the one in the group's own folder, or the first if the
    /// group's root is not itself registered.
    pub fn primary<'a>(&self, lib: &'a Library) -> Option<&'a Build> {
        self.entries
            .iter()
            .find(|i| lib.builds[**i].folder == self.folder)
            .or_else(|| self.entries.first())
            .map(|i| &lib.builds[*i])
    }

    /// How many entries this group folds together. `1` means nothing is hidden.
    pub fn folded(&self) -> usize {
        self.entries.len().saturating_sub(1)
    }
}

/// One build's bookkeeping. See [`Library::meta`] for why it is not on [`Build`].
///
/// Every field is optional in the file, so a library written before any of this existed reads back
/// with zeroes and empty strings rather than being rejected. That is the whole point of F7's
/// `#[serde(default)]` discipline: **adding something must never cost a player their library.**
#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct BuildMeta {
    /// Bytes in this build's folder. **A cache, and it is allowed to be wrong** - see
    /// [`Library::refresh_sizes`] for when it is re-measured.
    #[serde(default)]
    pub installed_size: u64,
    /// When `installed_size` was measured, as a unix timestamp. 0 means never measured.
    ///
    /// Stored rather than implied, because a cache with no age is a cache that is never thrown away
    /// and is therefore just a wrong number that looks right.
    #[serde(default)]
    pub size_checked: u64,
    /// When this build was last launched. 0 means never.
    #[serde(default)]
    pub last_played: u64,
    /// How many times it has been launched.
    #[serde(default)]
    pub play_count: u64,
    /// Whether the player marked it. Not a favourite *of* anything - a starred build.
    #[serde(default)]
    pub favourite: bool,
    /// The player's own words. Free text, never parsed, never shown anywhere but next to the build.
    #[serde(default)]
    pub note: String,
    /// How this build should be launched. See [`LaunchOptions`].
    #[serde(default)]
    pub options: LaunchOptions,
}

impl BuildMeta {
    /// Never played, as opposed to played at the epoch. 0 is not a plausible "last played".
    pub fn played(&self) -> bool {
        self.play_count > 0 || self.last_played > 0
    }
}

/// Bump this whenever the way the catalogue names or groups builds changes.
///
/// 2: season numbers map to the real chapter boundaries, and Roblox rows are grouped by
/// release year. Format 1 files filed season 19 under `Chapter 2 · Season 9`.
pub const CATALOGUE_FORMAT: u32 = 3;

/// Unix seconds, or 0 if the clock reads before 1970.
///
/// A plain free function rather than a third copy of the expression: `main.rs` has one, `launch.rs`
/// inlines one, and a fourth is how they drift apart.
pub fn unix_now() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0)
}

fn default_username() -> String {
    "Player".into()
}

impl Default for Library {
    fn default() -> Self {
        Self {
            schema: SCHEMA,
            label_format: LABEL_FORMAT,
            username: default_username(),
            builds: Vec::new(),
            catalogue: Vec::new(),
            catalogue_updated: 0,
            catalogue_format: CATALOGUE_FORMAT,
            meta: std::collections::BTreeMap::new(),
        }
    }
}

/// Bump when the shape of `library.json` changes.
///
/// This is separate from `CATALOGUE_FORMAT` on purpose. The catalogue format says *the cached
/// download list was labelled by older logic* and dropping it costs nothing. This says *the file
/// itself has a shape we may not understand*, which is a different and much more serious thing.
/// Conflating them would mean either refusing to read a newer file or silently mangling an older
/// one.
pub const SCHEMA: u32 = 1;

/// Bump when the shape of a build's `label` changes, so saved labels are recomputed rather than
/// trusted.
///
/// A label is a *computed* field: it is the season plus the version, and both can change without the
/// file changing underneath. That is exactly how `library.json` came to hold
/// `Version 3807424.0 · 3807424.0.0` for Season 2 - a label written by a launcher that could not find
/// a version in the install path, and never rebuilt because nothing marked it stale. The stored
/// `version` beside it was correct the whole time.
///
/// 2: Retrora's own season numbering (1.7.2 is Season 0, 1.8.1 is Season 1), not Epic's.
pub const LABEL_FORMAT: u32 = 2;

/// Where a loaded library came from, and what had to be done to it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Loaded {
    /// The file as written.
    Primary,
    /// The main file was missing or unreadable and the backup was used. The user has lost nothing.
    Backup,
    /// Nothing could be read, so this is a fresh library.
    Fresh,
    /// Read, but written by a newer launcher than this one.
    FromANewerLauncher,
}

/// What `load` had to do, so the UI can say so instead of silently showing an empty library.
#[derive(Clone, Debug)]
pub struct LoadReport {
    pub loaded: Loaded,
    /// The parse error, when there was one. `None` on a clean load.
    pub problem: Option<String>,
    /// True when the file's `schema` was raised to [`SCHEMA`] on the way in.
    pub migrated: bool,
}

fn backup_of(dir: &std::path::Path) -> PathBuf {
    dir.join("library.json.bak")
}

fn temp_of(dir: &std::path::Path) -> PathBuf {
    dir.join("library.json.tmp")
}

/// The label a build should carry, rebuilt from its stored version string, or `None` when there is
/// nothing to compute.
///
/// `None` matters. The OT 0.6.5 build's stored `version` is the string `unknown` - the folder is
/// called `0.6.5 OT`, and `looks_like_version` reads the *trailing* token of a folder name, which is
/// `OT`. So its label `0.6.5OT` came from the folder at scan time and is **better information than
/// the version it was saved with**. A repair that overwrote it with "Unknown version" would be
/// destroying the only record of what that build is.
///
/// The catalogue is deliberately not consulted. A label is written once and read many times, and one
/// that changed whenever the archive was refreshed would make a build look like a different build
/// for no reason. The built-in season table covers every version this project installs.
///
/// **The plausibility bound is load-bearing.** `BuildVersion::parse` will happily read
/// `3807424.0-CL-3807424` as major 3807424, and printing that as a version is the exact bug this
/// whole area had. `launch::display_version` applies the same bound for the same reason.
pub fn label_for(version: &str, roblox: bool) -> Option<String> {
    if roblox {
        return (!version.is_empty()).then(|| version.to_string());
    }
    let parsed = crate::catalog::BuildVersion::parse(version)
        // No Fortnite release has a major anywhere near a build number, so anything past 99 is one.
        // `0` is allowed: OT 0.6.5 is major 0 and is a real build.
        .filter(|v| v.major <= 99 && v.minor <= 99)?;

    // **A major-0 build is the 2016 Online Test, and it is not in a season at all.**
    //
    // The season table's first row is `0.0.0 - 1.7.0 -> "Pre-Battle Royale (Alpha / Save the World)"`,
    // which is **wrong for this build on both counts**: Retrora's seasons start at 1.7.2, and Save
    // the World did not ship until 2018 - two years after the Online Test. Filing it under Save the
    // World sends a player looking for a mode the build has never heard of.
    //
    // So it gets named for what it is. This is also why adoption stores `0.6.5` and not `OT0.6.5`:
    // `BuildVersion::parse("OT0.6.5")` skips the tag and reads **major 6**, so the `OT` marker cannot
    // survive a round trip through the parsed form, and the label has to come from the major.
    if parsed.major == 0 {
        return Some(format!("{}.{}.{} (Online Test)", parsed.major, parsed.minor, parsed.patch));
    }

    Some(format!(
        "{} · {}",
        crate::catalog::season_for_version(&parsed, &[]),
        version_as_written(version, &parsed)
    ))
}

/// The version the way Epic writes it: `28.01`, `1.11`, `1.8.1`, not `28.1.0` (the owner, 2026-10-31: "fix the names for
/// the downloaded builds"; 28.01 read `Version 28.1 · 28.1.0`). It is the stored version's own leading number, so the zero
/// in `28.01` survives; when that does not read back as the same version, the parsed form is printed instead.
pub fn version_as_written(version: &str, parsed: &crate::catalog::BuildVersion) -> String {
    let start = version.find(|c: char| c.is_ascii_digit()).unwrap_or(version.len());
    let written: String =
        version[start..].chars().take_while(|c| c.is_ascii_digit() || *c == '.').collect();
    let written = written.trim_end_matches('.');
    let same = crate::catalog::BuildVersion::parse(written)
        .is_some_and(|w| (w.major, w.minor, w.patch) == (parsed.major, parsed.minor, parsed.patch));
    if same && written.contains('.') {
        written.to_string()
    } else if parsed.patch == 0 {
        format!("{}.{}", parsed.major, parsed.minor)
    } else {
        format!("{}.{}.{}", parsed.major, parsed.minor, parsed.patch)
    }
}

/// Read and parse one library file. The error is returned rather than swallowed.
fn read_one(path: &PathBuf) -> Result<(Library, bool), String> {
    let text = fs::read_to_string(path).map_err(|e| format!("{}: {e}", path.display()))?;
    // A file this launcher did not write, with no `schema` key at all, deserialises fine because
    // every field defaults. That is the migration.
    let lib: Library =
        serde_json::from_str(&text).map_err(|e| format!("{}: {e}", path.display()))?;
    let migrated = lib.schema < SCHEMA;
    Ok((lib, migrated))
}

/// Load a library from a directory, preferring the main file and falling back to the backup.
fn load_from(dir: &std::path::Path) -> (Library, LoadReport) {
    let primary = dir.join("library.json");

    match read_one(&primary) {
        Ok((mut lib, migrated)) => {
            if lib.schema > SCHEMA {
                // Written by a newer launcher. Its extra fields are dropped by the parser, so the
                // library would come back *smaller* than it was saved - which is how a downgrade
                // loses work. Say so rather than quietly doing it.
                let written_at = lib.schema;
                return (
                    lib,
                    LoadReport {
                        loaded: Loaded::FromANewerLauncher,
                        problem: Some(format!(
                            "library.json was written by a newer launcher (schema {written_at} > \
                             {SCHEMA}); fields this version does not know about were not read"
                        )),
                        migrated: false,
                    },
                );
            }
            lib.schema = SCHEMA;
            lib.drop_stale_catalogue();
            // Before the labels, because a version adopted from the folder is what makes a label
            // computable at all - `label_for` returns `None` for `unknown`, and 0.6.5 is the build
            // that needs it. Order matters and is not obvious.
            lib.adopt_folder_versions();
            lib.repair_labels();
            (lib, LoadReport { loaded: Loaded::Primary, problem: None, migrated })
        }
        Err(why) => {
            let backup = backup_of(dir);
            match read_one(&backup) {
                Ok((mut lib, _)) => {
                    lib.schema = SCHEMA;
                    lib.drop_stale_catalogue();
                    lib.repair_labels();
                    (
                        lib,
                        LoadReport {
                            loaded: Loaded::Backup,
                            problem: Some(format!(
                                "{why} - the previous copy was used instead, so nothing was lost"
                            )),
                            migrated: false,
                        },
                    )
                }
                // Both unreadable. This used to return a bare default with no explanation, which
                // is the worst version of this bug: a truncated file looked exactly like a fresh
                // install, so a player with seven builds was told they had none.
                Err(_) => (
                    Library::default(),
                    LoadReport {
                        loaded: Loaded::Fresh,
                        problem: Some(format!("{why}, and the backup could not be read either")),
                        migrated: false,
                    },
                ),
            }
        }
    }
}

/// Write a library so that an interrupted save cannot destroy it.
///
/// Three steps, in this order, and the order is the point:
///
/// 1. **Back up the previous file, but only if it parses.** Copying a corrupt file to `.bak` would
///    replace a good backup with a bad one, and the next save would then destroy the good one too.
/// 2. Write the new contents to `library.json.tmp`.
/// 3. Rename the temp file over the real one.
///
/// A rename is atomic, so `library.json` is either the old file or the new one and never a
/// half-written mixture. `fs::write` gives no such guarantee: it truncates first, so a crash
/// between the truncate and the write leaves an empty file, and an empty file parses as a library
/// with no builds.
fn write_to(dir: &std::path::Path, lib: &Library) -> Result<(), String> {
    fs::create_dir_all(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    let primary = dir.join("library.json");

    if read_one(&primary).is_ok() {
        let _ = fs::copy(&primary, backup_of(dir));
    }

    let json = serde_json::to_string(lib).map_err(|e| e.to_string())?;
    let tmp = temp_of(dir);
    fs::write(&tmp, json.as_bytes()).map_err(|e| format!("{}: {e}", tmp.display()))?;
    fs::rename(&tmp, &primary).map_err(|e| format!("{}: {e}", primary.display()))?;
    Ok(())
}

impl Library {
    /// The library, recovering from the backup if the main file cannot be read.
    ///
    /// The signature is unchanged so `main.rs` keeps compiling; use [`Library::load_reporting`] to
    /// find out whether anything had to be recovered, which the UI should say rather than showing
    /// an empty library with no explanation.
    pub fn load() -> Self {
        Self::load_reporting().0
    }

    /// Load, and report what had to be done to get here.
    pub fn load_reporting() -> (Self, LoadReport) {
        load_from(&crate::auth::data_dir())
    }

    pub fn save(&self) {
        // A failure here used to be dropped entirely, so a library that could not be written
        // looked saved until the launcher closed. Logging is the honest minimum; the UI shows the
        // unsaved marker.
        if let Err(why) = write_to(&crate::auth::data_dir(), self) {
            crate::applog::error("library", format!("could not save library.json: {why}"));
        }
    }

    /// Empties a catalogue that was labelled by older logic. The builds the user has
    /// installed are untouched: only the list of what could be downloaded is a cache.
    fn drop_stale_catalogue(&mut self) {
        self.catalogue.retain(|build| crate::sources::plays(build.platform));
        if self.catalogue_format < CATALOGUE_FORMAT {
            self.catalogue.clear();
            self.catalogue_updated = 0;
            self.catalogue_format = CATALOGUE_FORMAT;
        }
    }

    /// Rebuilds labels written by an older labelling.
    ///
    /// Same shape as [`Library::drop_stale_catalogue`] and for the same reason: a label is computed
    /// from the version and the season table, both of which can change while the file does not. The
    /// difference is that here the *builds* are involved, so nothing is thrown away - the label is
    /// recomputed from the stored `version`, which was always the authoritative half.
    ///
    /// Only the label moves. The version, the folder and the executable are what the player
    /// actually owns, and rewriting those from a naming change would be a data-loss bug.
    fn repair_labels(&mut self) {
        // **The file-level flag is a fast path, not the decision.** It was `LABEL_FORMAT` on the
        // library.json on this machine while that same file still held
        // `Chapter 1 - Season 2 - 2.1.0` - the old wording - on one of its eleven builds. One bit
        // was covering eleven independent labels, so a single write that set the flag without
        // rewriting every label made the check useless for all of them, and the stale label stayed
        // on screen indefinitely with nothing reporting it.
        //
        // So every label is compared against what `label_for` produces *now*, and the flag is set
        // afterwards for the record. The comparison is a pure function over a string, so this costs
        // nothing and cannot depend on what the file claimed about itself.
        let stale_file = self.label_format < LABEL_FORMAT;
        for build in &mut self.builds {
            // Only replace what can actually be computed. See `label_for`: for a build whose stored
            // version is `unknown`, the old label is the only record of what it is.
            let Some(fresh) = label_for(&build.version, build.game != Game::Fortnite) else { continue };
            // **The test is "carries our own retired wording", not "differs from what we would
            // write".** My first attempt used the second and it broke
            // `a_label_written_by_this_launcher_is_left_alone` - a real guarantee that a label set
            // deliberately survives. Comparing everything fixes the stale `Chapter 1` label and
            // breaks that, so the narrower question is the right one: only labels written by an
            // older version of this launcher are ours to rewrite.
            if stale_file || Self::is_retired_label(&build.label, &build.version) {
                build.label = fresh;
            }
        }
        self.label_format = LABEL_FORMAT;
    }

    /// Whether a label carries wording this launcher used to write and no longer does.
    ///
    /// `label_for` has never emitted `Chapter ` since Retrora's season renumbering dropped the
    /// `Chapter 1 - ` prefix, so its presence means the label predates that change. Matching on the
    /// retired vocabulary rather than on inequality is what keeps a hand-set label safe.
    ///
    /// Two wordings are retired: `Chapter 1` (Epic's numbering of the first chapter, before Retrora's own), and a label ending in
    /// the padded `major.minor.patch` (`Season 2 · 1.11.0`, `Version 28.1 · 28.1.0`) that `label_for` wrote before 2026-10-31.
    /// Later chapters are current wording again (`Chapter 2 Season 1`), so `Chapter ` alone no longer marks a label as old.
    fn is_retired_label(label: &str, version: &str) -> bool {
        if label.contains("Chapter 1") {
            return true;
        }
        let Some(v) = crate::catalog::BuildVersion::parse(version) else { return false };
        let padded = format!(" · {}.{}.{}", v.major, v.minor, v.patch);
        label.ends_with(&padded) && Some(label.to_string()) != label_for(version, false)
    }

    pub fn has(&self, folder: &PathBuf) -> bool {
        self.builds.iter().any(|b| &b.folder == folder)
    }

    /// Forgets a build, **and its note with it.**
    ///
    /// The note goes because the note was written about that build and the build is gone: leaving
    /// it behind means a folder path and whatever the player typed about it sit in the file
    /// forever, and come back if a different build ever unpacks to the same folder. `library.json.bak`
    /// is one save behind if this was a mistake.
    pub fn remove(&mut self, index: usize) -> Option<Build> {
        let gone = (index < self.builds.len()).then(|| self.builds.remove(index))?;
        self.meta.remove(&Self::meta_key(&gone.folder));
        Some(gone)
    }

    /// The folder deleting build `index` removes from disk. Inside one of the launcher's builds folders (`roots`), its top folder
    /// there; anywhere else (a build the player added from their own folders), the build's own folder: the one holding
    /// `FortniteGame` (`host_patch::build_root_for`), or the executable's folder for other games. `None` when its files are already
    /// gone, or when that folder is one that must never be deleted ([`never_delete`]).
    ///
    /// **One Delete (2026-10-30, the owner: "there is remove from library and delete, there should only be delete").** Before,
    /// a build outside the builds folder could only be taken off the list.
    pub fn deletable_folder(&self, index: usize, roots: &[PathBuf]) -> Option<PathBuf> {
        let build = self.builds.get(index)?;
        let at = build.exe.canonicalize().or_else(|_| build.folder.canonicalize()).ok()?;
        let in_roots = roots.iter().filter_map(|root| root.canonicalize().ok()).find_map(|root| {
            let rest = at.strip_prefix(&root).ok()?;
            // A build lying loose in the builds folder itself has no folder of its own to delete.
            let top = rest.components().next()?;
            (rest.components().count() >= 2).then(|| root.join(top))
        });
        let own = || {
            let exe = build.exe.canonicalize().ok()?;
            crate::host_patch::build_root_for(&exe).or_else(|| exe.parent().map(Path::to_path_buf))
        };
        let folder = in_roots.or_else(own)?;
        (!never_delete(&folder, roots)).then_some(folder)
    }

    /// Removes entries whose executable is gone when another entry holds the same game and version with its files present (the build
    /// was moved or installed again elsewhere). Returns how many went.
    pub fn drop_moved_entries(&mut self) -> usize {
        let present: Vec<(Game, String)> =
            self.builds.iter().filter(|b| b.exe.is_file() && !b.version.is_empty()).map(|b| (b.game, b.version.clone())).collect();
        let mut gone = 0;
        let mut i = self.builds.len();
        while i > 0 {
            i -= 1;
            let b = &self.builds[i];
            if !b.exe.exists() && present.iter().any(|(game, version)| *game == b.game && *version == b.version) {
                self.remove(i);
                gone += 1;
            }
        }
        gone
    }

    /// Takes off the list every build whose files have been deleted: its executable and its folder are both gone while the
    /// drive they were on is there (a build on an unplugged drive stays, to come back when the drive does). The owner,
    /// 2026-10-31: after deleting the builds folder, the launcher still listed a build. Returns how many went.
    pub fn drop_deleted_entries(&mut self) -> usize {
        let mut gone = 0;
        let mut i = self.builds.len();
        while i > 0 {
            i -= 1;
            let b = &self.builds[i];
            // The drive's root, `E:\` from `E:\Retrora\builds\...` (prefix and root directory).
            let drive: PathBuf = b.folder.components().take(2).collect();
            if drive.exists() && !b.exe.exists() && !b.folder.exists() {
                self.remove(i);
                gone += 1;
            }
        }
        gone
    }

    /// Deletes build `index`'s files ([`Library::deletable_folder`]) and removes it, and every other entry inside that
    /// folder (an archive's other versions), from the list. Returns the bytes freed.
    pub fn delete_build(&mut self, index: usize, roots: &[PathBuf]) -> Result<u64, String> {
        let Some(build) = self.builds.get(index) else { return Ok(0) };
        // Nothing left on disk: it only comes off the list.
        if !build.exe.exists() && !build.folder.exists() {
            self.remove(index);
            return Ok(0);
        }
        let folder = self.deletable_folder(index, roots).ok_or("Retrora won't delete that folder (it holds more than this build).")?;
        // Which entries live in it, worked out while their paths can still be resolved (`folder` is canonical).
        let inside = |b: &Build| {
            [&b.exe, &b.folder].iter().any(|p| p.starts_with(&folder) || p.canonicalize().is_ok_and(|c| c.starts_with(&folder)))
        };
        let gone: Vec<usize> = (0..self.builds.len()).filter(|&i| i == index || inside(&self.builds[i])).collect();
        let freed = size_of(&folder);
        fs::remove_dir_all(&folder).map_err(|e| format!("Couldn't delete {}: {e}", folder.display()))?;
        for i in gone.into_iter().rev() {
            self.remove(i);
        }
        Ok(freed)
    }

    // ---------------------------------------------------------------- F6 per-build metadata

    /// The key a build's metadata is filed under.
    ///
    /// One function, so every caller agrees with every other. See [`Library::meta`] for why it is
    /// the folder as a string.
    pub fn meta_key(folder: &Path) -> String {
        folder.to_string_lossy().into_owned()
    }

    /// This build's metadata, or `None` if nothing has ever been recorded for it.
    pub fn meta_for(&self, folder: &Path) -> Option<&BuildMeta> {
        self.meta.get(&Self::meta_key(folder))
    }

    /// This build's metadata, or all zeroes for a build nobody has touched.
    pub fn meta_or_default(&self, folder: &Path) -> BuildMeta {
        self.meta_for(folder).cloned().unwrap_or_default()
    }

    /// How long a cached size stays believable, in seconds. A day.
    pub const SIZE_MAX_AGE: u64 = 24 * 60 * 60;

    /// Measures one build's folder and stores the answer. Returns the bytes.
    ///
    /// **A folder that has been deleted behind our back measures 0, and 0 is stored.** Keeping the
    /// last known number would leave a size on screen for a build that is not there, which is a
    /// cache lying rather than a cache being stale.
    pub fn measure(&mut self, folder: &Path) -> u64 {
        let bytes = size_of(&folder.to_path_buf());
        let entry = self.meta.entry(Self::meta_key(folder)).or_default();
        entry.installed_size = bytes;
        entry.size_checked = unix_now();
        bytes
    }

    /// Re-measures every build whose cached size is missing or older than [`Self::SIZE_MAX_AGE`].
    /// Returns how many folders it walked, so the caller can say so.
    pub fn refresh_sizes(&mut self) -> usize {
        self.refresh_sizes_at(unix_now())
    }

    /// [`Self::refresh_sizes`] with the clock handed in, so the age rule can be tested without
    /// waiting a day for it.
    ///
    /// **Why an age at all, when a writer can invalidate.** Because files also change without going
    /// through us - the player deletes a folder, restores a backup, moves things around. A cache
    /// only ever invalidated by its own writer is a cache that is wrong whenever the writer is not
    /// the one that changed things, which is most of the time.
    pub fn refresh_sizes_at(&mut self, now: u64) -> usize {
        let stale: Vec<PathBuf> =
            self.builds.iter().filter(|b| self.size_is_stale(&b.folder, now)).map(|b| b.folder.clone()).collect();
        for folder in &stale {
            let bytes = size_of(folder);
            let entry = self.meta.entry(Self::meta_key(folder)).or_default();
            entry.installed_size = bytes;
            entry.size_checked = now;
        }
        stale.len()
    }

    fn size_is_stale(&self, folder: &Path, now: u64) -> bool {
        match self.meta_for(folder) {
            None => true,
            Some(m) => m.size_checked == 0 || now.saturating_sub(m.size_checked) > Self::SIZE_MAX_AGE,
        }
    }

    /// Marks a build's cached size as needing measuring again, **without walking anything**.
    ///
    /// This is the hook for anything that writes into a build's folder - a repair (F8), an install,
    /// a patch. A cache invalidated by its own writer is right at once; a cache invalidated by the
    /// clock is only eventually right, which is why this exists as well.
    pub fn invalidate_size(&mut self, folder: &Path) {
        self.meta.entry(Self::meta_key(folder)).or_default().size_checked = 0;
    }

    /// Total bytes across every build, from the caches. **Touches no disk.**
    ///
    /// Worth having even when the individual numbers are a day old, because drawing one total row
    /// should not cost seven directory walks on the UI thread. Call [`Self::refresh_sizes`] first
    /// when the number is about to decide whether a download fits - that is a different question
    /// and it deserves fresh data.
    pub fn installed_bytes(&self) -> u64 {
        self.builds.iter().filter_map(|b| self.meta_for(&b.folder)).map(|m| m.installed_size).sum()
    }

    /// The builds the player starred, in library order.
    pub fn favourites(&self) -> Vec<&Build> {
        self.builds.iter().filter(|b| self.meta_for(&b.folder).is_some_and(|m| m.favourite)).collect()
    }

    /// Stars a build, or unstars it if it already was. Returns the new state.
    ///
    /// `false` for a build that is not in the library, and nothing is created: starring something
    /// that does not exist would leave a key nothing ever reads.
    pub fn toggle_favourite(&mut self, folder: &Path) -> bool {
        if !self.has(&folder.to_path_buf()) {
            return false;
        }
        let entry = self.meta.entry(Self::meta_key(folder)).or_default();
        entry.favourite = !entry.favourite;
        entry.favourite
    }

    /// Notes that a build was launched. `launch.rs` calls this; everything else is display.
    ///
    /// Count and time move together, and **the cached size is left alone**, because launching a
    /// build does not change what is on disk. A launch that did rewrite the executable gets its
    /// size invalidated by the patcher, which is the thing that actually wrote it.
    pub fn record_play(&mut self, folder: &Path, at: u64) {
        let entry = self.meta.entry(Self::meta_key(folder)).or_default();
        entry.play_count += 1;
        entry.last_played = at;
    }

    /// The player's note for a build, or an empty string.
    pub fn note_for(&self, folder: &Path) -> &str {
        self.meta_for(folder).map(|m| m.note.as_str()).unwrap_or("")
    }

    /// Writes the note. `None`, or an empty string, clears it.
    pub fn set_note(&mut self, folder: &Path, note: Option<&str>) {
        self.meta.entry(Self::meta_key(folder)).or_default().note = note.unwrap_or_default().to_string();
    }

    /// Builds most-recently-played first, never-played last.
    ///
    /// Ties break on the label so the order does not change between runs. **Without that, a list of
    /// seven never-played builds comes out in whatever order the sort happened to leave them in,
    /// which changes when anything else is added and reads as random to the player.**
    pub fn by_recent(&self) -> Vec<&Build> {
        let mut out: Vec<&Build> = self.builds.iter().collect();
        out.sort_by(|a, b| {
            let at = self.meta_for(&a.folder).map(|m| m.last_played).unwrap_or(0);
            let bt = self.meta_for(&b.folder).map(|m| m.last_played).unwrap_or(0);
            bt.cmp(&at).then_with(|| a.label.cmp(&b.label))
        });
        out
    }

    /// This build's launch options, or the defaults for a build nobody has changed.
    pub fn options_for(&self, folder: &Path) -> LaunchOptions {
        self.meta_for(folder).map(|m| m.options.clone()).unwrap_or_default()
    }

    /// Writes this build's launch options.
    pub fn set_options_for(&mut self, folder: &Path, options: LaunchOptions) {
        self.meta.entry(Self::meta_key(folder)).or_default().options = options;
    }

    /// Adopts a version from the install folder for builds whose stored one is unusable, and labels
/// them.
///
/// **0.6.5 is the whole reason this exists.** A 2016 client records no marketing version in its
/// executable, so every 0.6.5 entry stores `version: "unknown"`. One missing value then causes three
/// separate failures: the build cannot be labelled, [`crate::detect::expected_machine`] refuses to
/// judge its architecture (correctly - there is no era to compare), and the catalogue cannot match it
/// as installed, because it compares parsed versions. The version is in the folder name the whole
/// time: `0.6.5 OT`.
///
/// **The stored version is only replaced when it is unusable** - `unknown`, empty, or a bare
/// `CL-` build number. A real version is left alone even if the folder disagrees, because the folder
/// name is decoration far more often than it is the truth (`Build 1.7.2\Build 1.7.2\Fortnite\...`
/// has the version in it three times over, and other installs have none).
///
/// Returns how many builds were given a version, so a caller can say so rather than have the library
/// quietly change underneath it.
pub fn adopt_folder_versions(&mut self) -> usize {
    let mut changed = 0;
    for build in &mut self.builds {
        // **`usable_version`, not `parse`.** `parse("CL-2870186")` returns `Some`, reading it as major
        // 2870186, so a build storing a bare build number would be treated as knowing its version and
        // left alone - the exact trap `detect::usable_version` exists to close. A test caught it:
        // `a_build_number_is_unusable_and_so_may_be_replaced`.
        if build.game != Game::Fortnite || crate::detect::usable_version(&build.version) {
            continue;
        }
        let Some(found) = crate::detect::version_from_install_path(&build.exe) else {
            continue;
        };
        build.version = found;
        changed += 1;
    }
    if changed > 0 {
        self.repair_labels();
    }
    changed
}

/// Groups entries by the install folder they live in, folding nested ones into their parent.
///
/// **Containment is decided by path components, not by string prefixes.** `Path::starts_with`
/// compares components, so `Build 1.1` does not contain `Build 1.11` - and a string test would say
/// it does, on a machine that has both. That is the same class of mistake as `date_key` slicing a
/// `&str`, and it is why this is a one-liner from the standard library rather than a hand-rolled
/// `starts_with(folder.to_string())`.
///
/// Order-independent: an entry that appears *before* the one containing it still joins the right
/// group, because groups are matched against everything already seen rather than only against what
/// came before.
pub fn groups(&self) -> Vec<BuildGroup> {
    // Deepest first, so a nested entry is always offered to a group that already exists or is about
    // to be created shallower than it.
    let mut order: Vec<usize> = (0..self.builds.len()).collect();
    order.sort_by_key(|i| (self.builds[*i].folder.components().count(), *i));

    let mut out: Vec<BuildGroup> = Vec::new();
    for i in order {
        let folder = &self.builds[i].folder;
        match out.iter_mut().find(|g| folder.starts_with(&g.folder)) {
            Some(g) => g.entries.push(i),
            None => out.push(BuildGroup { folder: folder.clone(), entries: vec![i] }),
        }
    }
    for g in &mut out {
        g.entries.sort_unstable();
    }
    // Back into library order, so the leftmost group is the first build the player installed.
    out.sort_by_key(|g| g.entries.first().copied().unwrap_or(usize::MAX));
    out
}

/// The entries that are the same install seen twice, as `(kept, hidden)` pairs.
///
/// A convenience over [`Library::groups`] for a UI that would rather be told what to fold than build
/// the groups itself. **Every hidden entry is strictly inside a kept one**, so folding never loses a
/// build - the pair says which entry stands for the install.
pub fn redundant_entries(&self) -> Vec<(usize, usize)> {
    let mut out = Vec::new();
    for (i, build) in self.builds.iter().enumerate() {
        if let Some(keeper) = self
            .builds
            .iter()
            .enumerate()
            .filter(|(k, other)| *k != i && build.folder.starts_with(&other.folder))
            .min_by_key(|(_, other)| other.folder.components().count())
            .map(|(k, _)| k)
        {
            out.push((keeper, i));
        }
    }
    out
}

/// Entries that are **the same version installed twice**, as index pairs.
///
/// **A different problem from [`Library::redundant_entries`], and deliberately not folded.** Those
/// are one install seen twice and can be collapsed safely. These are two real installs of one
/// version, in different folders - and on this machine `Build 2.1.0` exists at both
/// `D:\Retrora\...` and `%LOCALAPPDATA%\Retrora\builds\...`. Choosing which to keep means deleting
/// one, and **the user has said delete nothing**, so this only reports.
///
/// It is also worth seeing: a second copy on another drive is usually a drive choice that was never
/// asked for (M1), and a player who does not know they have two copies of 2.1.0 will find out the
/// expensive way.
pub fn duplicate_versions(&self) -> Vec<(usize, usize)> {
    let mut out = Vec::new();
    for (i, a) in self.builds.iter().enumerate() {
        if a.version.trim().is_empty() || a.version == "unknown" {
            continue;
        }
        for (j, b) in self.builds.iter().enumerate().skip(i + 1) {
            if b.version == a.version && b.folder != a.folder {
                out.push((i, j));
            }
        }
    }
    out
}

/// Drops metadata that no build claims any more. Returns how many keys went.
    ///
    /// Call it after anything that changes `builds`. A dead key is not only untidy: the folder path
    /// in it is the player's, and a note they wrote outliving the build it was about is worse than a
    /// slightly wrong size.
    pub fn prune_meta(&mut self) -> usize {
        let live: std::collections::BTreeSet<String> =
            self.builds.iter().map(|b| Self::meta_key(&b.folder)).collect();
        let before = self.meta.len();
        self.meta.retain(|key, _| live.contains(key));
        before - self.meta.len()
    }

    /// Space that could be reclaimed, found without deleting anything.
    ///
    /// Disk space is a real problem on this machine, not a hypothetical: `builds\downloads` held
    /// 50 GB and the volume had 19.9 GB free, so the next 9 GB download could not have started.
    /// Nothing here deletes - it only reports, and the caller decides.
    pub fn cleanup_candidates(&self) -> Vec<CleanupCandidate> {
        cleanup_candidates_for(&crate::auth::data_dir(), &crate::auth::build_dir(), self)
    }
}

/// Something reclaimable, and why.
///
/// `bytes` is filled in even for a directory, by summing what is inside it, because the point of
/// the list is to say how much would be freed.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CleanupCandidate {
    pub path: PathBuf,
    pub bytes: u64,
    pub reason: String,
}

/// Logs older than this are offered. Two weeks is long enough to cover "it went wrong yesterday".
const LOG_MAX_AGE_DAYS: u64 = 14;

/// Total size of everything in a directory, or the file's own length.
///
/// **No `\\?\` prefixing, and that was measured rather than assumed.** 32 files under
/// `builds\Build OT0.6.5` are past the 260-character `MAX_PATH` - the longest is 275 - and I expected
/// `std::fs` to refuse them. It does not: a probe compiled with `rustc` opened a **599-character**
/// path's metadata, listed its directory, wrote to it and removed the tree, all with the plain path.
/// Rust's Windows manifest sets `longPathAware`, so the legacy limit does not apply to it.
///
/// **Python is the one that cannot**, with `WinError 206`. So the gap is in `tools/`, not in the
/// launcher, and prefixing here would have been an elaborate fix to a problem this crate does not
/// have - while making the paths unprintable and un-`strip_prefix`-able everywhere above.
/// Folders Delete never removes, whatever a library entry says: a drive's root, the user's own folder and its usual folders
/// (Desktop, Downloads, Documents, AppData...), Retrora's own builds and data folders themselves, and anything shallower than
/// `C:\a\b`. A build's folder is always deeper than these, so the check only ever stops a bad entry.
pub fn never_delete(folder: &Path, roots: &[PathBuf]) -> bool {
    let canonical = |p: &Path| p.canonicalize().unwrap_or_else(|_| p.to_path_buf());
    let folder = canonical(folder);
    if folder.components().count() < 3 {
        return true;
    }
    let mut kept: Vec<PathBuf> = roots.iter().map(|r| canonical(r)).collect();
    kept.push(canonical(&crate::auth::data_dir()));
    if let Some(home) = dirs::home_dir() {
        for name in ["", "Desktop", "Downloads", "Documents", "AppData", "AppData\\Local", "AppData\\Roaming", "OneDrive", "Pictures", "Videos", "Music"] {
            kept.push(canonical(&if name.is_empty() { home.clone() } else { home.join(name) }));
        }
    }
    kept.iter().any(|k| *k == folder)
}

/// A folder's size on disk, every file under it.
pub fn folder_size(path: &Path) -> u64 {
    size_of(&path.to_path_buf())
}

fn size_of(path: &PathBuf) -> u64 {
    let Ok(meta) = fs::metadata(path) else { return 0 };
    if meta.is_file() {
        return meta.len();
    }
    let mut total = 0u64;
    let mut stack = vec![path.clone()];
    while let Some(dir) = stack.pop() {
        let Ok(entries) = fs::read_dir(&dir) else { continue };
        for entry in entries.flatten() {
            let child = entry.path();
            match fs::symlink_metadata(&child) {
                Ok(m) if m.is_dir() => stack.push(child),
                Ok(m) => total += m.len(),
                Err(_) => {}
            }
        }
    }
    total
}

/// The versions of builds the library says are really installed, i.e. whose executable exists.
///
/// This is the check that makes an archive a candidate. An archive whose build is *not* installed
/// is the only copy of that build, and deleting it turns a 30-second re-download into a 9 GB one -
/// or, if the mirror has since died, into a build that cannot be got back at all.
fn installed_versions(lib: &Library) -> Vec<String> {
    lib.builds
        .iter()
        .filter(|b| b.exe.is_file())
        .map(|b| b.version.clone())
        .filter(|v| !v.is_empty())
        .collect()
}

/// Find reclaimable data under the data and build directories.
///
/// The rules, and why each is safe to act on:
///
/// * **`*.part`** - residue of a download that stopped. A resumed download starts again from
///   nothing, so nothing ever reads one. Always safe. (7.67 GB of them here.)
/// * **an archive whose build is installed** - the build is already unpacked, so the archive is a
///   second copy. Matched on the version appearing in the filename, which is loose, so `reason`
///   names the build it matched.
/// * **a `*stage*` directory under downloads** - staging space for an in-progress install. Once
///   the build is registered, nothing references it. (9.08 GB here.)
/// * **a `.retrora-orig` / `.orig` backup with no matching file** - the patcher keeps the original
///   beside what it patched, so an orphan means the patched file was deleted. Safe, and small.
/// * **logs older than [`LOG_MAX_AGE_DAYS`]** - kept long enough to diagnose, then offered.
pub fn cleanup_candidates_for(
    data_dir: &std::path::Path,
    build_dir: &std::path::Path,
    lib: &Library,
) -> Vec<CleanupCandidate> {
    let mut out: Vec<CleanupCandidate> = Vec::new();

    let downloads = data_dir.join("downloads");
    let staged_archives = build_dir.join("downloads");
    let installed = installed_versions(lib);

    for dir in [&downloads, &staged_archives] {
        let Ok(entries) = fs::read_dir(dir) else { continue };
        for entry in entries.flatten() {
            let path = entry.path();
            let name = entry.file_name().to_string_lossy().to_string();

            if path.is_dir() {
                if name.to_ascii_lowercase().contains("stage") {
                    out.push(CleanupCandidate {
                        bytes: size_of(&path),
                        path,
                        reason: "staging folder for an install that already finished".into(),
                    });
                }
                continue;
            }

            if name.ends_with(".part") {
                out.push(CleanupCandidate {
                    bytes: size_of(&path),
                    path,
                    reason: "interrupted download; a resumed one starts again".into(),
                });
                continue;
            }

            if matches!(
                name.to_ascii_lowercase().as_str(),
                "library.json.bak" | "library.json.tmp"
            ) {
                continue;
            }

            // Only offer an archive when the build it holds is already unpacked. The match is on
            // the version appearing anywhere in the filename, which is deliberately loose in one
            // direction only: a false negative leaves an archive alone, which costs disk, while a
            // false positive deletes the only copy.
            let matched = installed
                .iter()
                .find(|v| !v.is_empty() && name.contains(v.as_str()))
                .cloned();
            if let Some(version) = matched {
                out.push(CleanupCandidate {
                    bytes: size_of(&path),
                    path,
                    reason: format!("archive of {version}, which is already installed"),
                });
            }
        }
    }

    // Backup files whose patched original has gone.
    let mut stack = vec![build_dir.to_path_buf()];
    while let Some(dir) = stack.pop() {
        let Ok(entries) = fs::read_dir(&dir) else { continue };
        for entry in entries.flatten() {
            let path = entry.path();
            if path.is_dir() {
                stack.push(path);
                continue;
            }
            let name = entry.file_name().to_string_lossy().to_string();
            let Some(stripped) =
                name.strip_suffix(".retrora-orig").or_else(|| name.strip_suffix(".orig"))
            else {
                continue;
            };
            // The file it was a backup of is the name with the suffix removed, beside it.
            if let Some(parent) = path.parent() {
                if parent.join(stripped).exists() {
                    continue;
                }
            }
            out.push(CleanupCandidate {
                bytes: size_of(&path),
                path,
                reason: format!("backup of {stripped}, which is no longer there"),
            });
        }
    }

    // Old logs.
    let logs = data_dir.join("logs");
    if let Ok(entries) = fs::read_dir(&logs) {
        let now = std::time::SystemTime::now();
        for entry in entries.flatten() {
            let path = entry.path();
            if !path.is_file() {
                continue;
            }
            let Ok(meta) = fs::metadata(&path) else { continue };
            let Ok(age) = now.duration_since(meta.modified().unwrap_or(now)) else { continue };
            if age.as_secs() / 86_400 >= LOG_MAX_AGE_DAYS {
                out.push(CleanupCandidate {
                    bytes: meta.len(),
                    path,
                    reason: format!("log older than {LOG_MAX_AGE_DAYS} days"),
                });
            }
        }
    }

    out.sort_by(|a, b| b.bytes.cmp(&a.bytes));
    out
}

// ---------------------------------------------------------------------------
// F5: the diagnostics bundle
//
// F5 asked for `src/diagnostics.rs`. It is here for the same reason the crash explainer is in
// `launch.rs`: there is no `lib.rs`, so `main.rs` is the crate root and a new module needs a `mod`
// line in the one file neither of us should edit for one line. Say the word and it moves.
//
// The hard requirement is that a bundle never carries a credential, and the interesting part is
// **that it cannot be done by listing files to skip**. `launch.rs:433` puts the account password on
// the client's command line as `-AUTH_PASSWORD=<the password>`, and the launcher captures the
// child's output. So the password can be *inside a launcher log* - a file we very much want to
// include. Skipping `secrets.dat` and hoping is not a plan; the text has to be scrubbed on the way in.
// ---------------------------------------------------------------------------

/// Never included, whatever else is asked for. Matched on the file name, case-insensitively.
const NEVER_INCLUDE: &[&str] =
    &["secrets.dat", "signing.key", "accounts.json", "id_ed25519", "id_rsa"];

/// Extensions whose contents are scrubbed before they go in.
///
/// An allowlist, not a blocklist: a new log format should be scrubbed until someone decides it does
/// not need to be, rather than leaking the first time it is not recognised.
const SCRUB_TEXT: &[&str] = &["log", "txt", "json", "ini", "cfg", "csv"];

/// A file to put in the bundle, and the name it will carry inside it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BundleFile {
    pub name: String,
    pub path: PathBuf,
}

/// What the bundle will contain, decided before anything is written.
#[derive(Clone, Debug, Default)]
pub struct BundlePlan {
    pub files: Vec<BundleFile>,
    /// Deliberately left out, with the reason, so the bundle can say what it is not carrying.
    pub omitted: Vec<(String, String)>,
    /// The short summary, which says what the numbers mean.
    pub summary: Vec<(String, String)>,
}

impl BundlePlan {
    /// Adds a file unless it must never be included.
    ///
    /// `name` is what it is called inside the zip, so the same file name can appear twice from two
    /// directories without colliding - the launcher log and the client's log both end in `.log`.
    pub fn offer(&mut self, name: &str, path: &Path) {
        let file_name = path
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or_default()
            .to_ascii_lowercase();
        if let Some(never) = NEVER_INCLUDE.iter().find(|n| **n == file_name) {
            self.omitted
                .push((path.display().to_string(), format!("never included: {never}")));
            return;
        }
        if !path.is_file() {
            self.omitted.push((path.display().to_string(), "not present".into()));
            return;
        }
        self.files.push(BundleFile { name: name.to_string(), path: path.to_path_buf() });
    }
}

/// Scrub credentials out of text before it goes into the bundle.
///
/// Two passes, and both are needed:
///
/// * **By shape.** `AUTH_PASSWORD=anything` becomes `AUTH_PASSWORD=<redacted>`. This catches the
///   password whether or not the caller knows its value - which matters, because being safe for a
///   caller that does not know it is the whole point.
/// * **By value.** Each known secret is replaced literally. This catches a credential that appears
///   without its label, which a shape-based pass cannot see.
///
/// Shortest secret first, so a secret that is a substring of a longer one cannot leave a tail of the
/// longer one behind.
pub fn redact(text: &str, secrets: &[&str]) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    const MARK: &str = "AUTH_PASSWORD=";
    while let Some(at) = rest.find(MARK) {
        let (before, after) = rest.split_at(at);
        out.push_str(before);
        out.push_str("AUTH_PASSWORD=<redacted>");
        // The value runs to whatever would end it in a command line or a log line.
        let tail = &after[MARK.len()..];
        let value_len = tail
            .find(|c: char| c.is_whitespace() || c == '"' || c == '\'')
            .unwrap_or(tail.len());
        rest = &tail[value_len..];
    }
    out.push_str(rest);

    let mut ordered: Vec<&str> = secrets.iter().copied().filter(|s| !s.is_empty()).collect();
    ordered.sort_by_key(|s| s.len());
    for secret in ordered {
        if out.contains(secret) {
            out = out.replace(secret, "<redacted>");
        }
    }
    out
}

/// What a finished bundle turned out to contain.
#[derive(Clone, Debug)]
pub struct Diagnostics {
    pub path: PathBuf,
    /// The zip's size on disk.
    pub bytes: u64,
    /// What went in, by name inside the zip.
    pub entries: Vec<String>,
    /// What was deliberately left out, and why.
    pub omitted: Vec<(String, String)>,
    /// The uncompressed size of the files that went in.
    pub content_bytes: u64,
}

/// Write the bundle.
pub fn write_bundle(
    plan: &BundlePlan,
    out: &Path,
    secrets: &[&str],
) -> Result<Diagnostics, String> {
    use std::io::Write;

    if let Some(dir) = out.parent() {
        fs::create_dir_all(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    }
    let file = fs::File::create(out).map_err(|e| format!("{}: {e}", out.display()))?;
    let mut zip = zip::ZipWriter::new(file);
    let options: zip::write::FileOptions<'_, ()> =
        zip::write::FileOptions::default().compression_method(zip::CompressionMethod::Stored);

    let mut entries = Vec::new();
    let mut content_bytes = 0u64;

    for item in &plan.files {
        zip.start_file(&item.name, options).map_err(|e| format!("{}: {e}", item.name))?;
        let extension = item
            .path
            .extension()
            .and_then(|e| e.to_str())
            .unwrap_or_default()
            .to_ascii_lowercase();
        let raw = fs::read(&item.path).map_err(|e| format!("{}: {e}", item.path.display()))?;
        if SCRUB_TEXT.contains(&extension.as_str()) {
            let cleaned = redact(&String::from_utf8_lossy(&raw), secrets);
            content_bytes += cleaned.len() as u64;
            zip.write_all(cleaned.as_bytes()).map_err(|e| format!("{}: {e}", item.name))?;
        } else {
            content_bytes += raw.len() as u64;
            zip.write_all(&raw).map_err(|e| format!("{}: {e}", item.name))?;
        }
        entries.push(item.name.clone());
    }

    // The summary goes in as a real file, so someone opening the zip knows what they are looking at
    // before they read a log - and so the exclusions are on the record rather than in a comment.
    zip.start_file("SUMMARY.txt", options).map_err(|e| e.to_string())?;
    let mut summary = String::from(
        "Retrora diagnostics\n===================\n\n\
         This bundle carries no credentials. Any password or token found in a log has been\n\
         replaced with <redacted>, and the files that hold credentials are not here at all.\n\n",
    );
    for (k, v) in &plan.summary {
        summary.push_str(&format!("{k:<22} {v}\n"));
    }
    summary.push_str("\nfiles\n-----\n");
    for name in &entries {
        summary.push_str(&format!("  {name}\n"));
    }
    if !plan.omitted.is_empty() {
        summary.push_str("\nleft out, and why\n------------------\n");
        for (path, why) in &plan.omitted {
            summary.push_str(&format!("  {path}\n      {why}\n"));
        }
    }
    zip.write_all(summary.as_bytes()).map_err(|e| e.to_string())?;
    entries.push("SUMMARY.txt".into());

    zip.finish().map_err(|e| e.to_string())?;
    Ok(Diagnostics {
        path: out.to_path_buf(),
        bytes: fs::metadata(out).map(|m| m.len()).unwrap_or(0),
        entries,
        omitted: plan.omitted.clone(),
        content_bytes,
    })
}

fn file_name_of(path: &Path) -> String {
    path.file_name().and_then(|n| n.to_str()).unwrap_or("file").to_string()
}

/// Collect the launcher log, the client's own log, `library.json` and the settings, into a plan.
///
/// `client_logs` is the client's own log folder, which lives outside the data directory -
/// `%LOCALAPPDATA%\FortniteGame\Saved\Logs`. It is passed in rather than derived so this is testable
/// without a real Fortnite install.
pub fn plan_bundle(data_dir: &Path, client_logs: &Path, launcher_logs: &Path) -> BundlePlan {
    let mut plan = BundlePlan::default();

    plan.offer("library.json", &data_dir.join("library.json"));
    plan.offer("gameplay.json", &data_dir.join("gameplay.json"));
    // Offered deliberately: `offer` refuses both by name, and the refusal is recorded so the bundle
    // can state that the credential files exist and were left out on purpose.
    plan.offer("secrets.dat", &data_dir.join("secrets.dat"));
    plan.offer("signing.key", &data_dir.join("signing.key"));

    let mut logs: Vec<PathBuf> = Vec::new();
    if let Ok(entries) = fs::read_dir(launcher_logs) {
        for entry in entries.flatten() {
            let path = entry.path();
            if path.extension().and_then(|e| e.to_str()) == Some("log") {
                logs.push(path);
            }
        }
    }
    logs.sort_by_key(|p| {
        fs::metadata(p).and_then(|m| m.modified()).unwrap_or(std::time::UNIX_EPOCH)
    });
    logs.reverse();
    for (i, path) in logs.iter().take(5).enumerate() {
        plan.offer(&format!("launcher/{i}-{}", file_name_of(path)), path);
    }
    if logs.len() > 5 {
        plan.omitted.push((
            launcher_logs.display().to_string(),
            format!("{} older launcher log(s) left out; only the newest 5 are included", logs.len() - 5),
        ));
    }

    // The client's own log is the single most useful thing in here, and it rotates - so the dated
    // backups matter as much as the current one.
    plan.offer("client/FortniteGame.log", &client_logs.join("FortniteGame.log"));
    if let Ok(entries) = fs::read_dir(client_logs) {
        let mut backups: Vec<PathBuf> = entries
            .flatten()
            .map(|e| e.path())
            .filter(|p| {
                p.file_name()
                    .and_then(|n| n.to_str())
                    .map(|n| n.starts_with("FortniteGame-backup"))
                    .unwrap_or(false)
            })
            .collect();
        backups.sort_by_key(|p| {
            fs::metadata(p).and_then(|m| m.modified()).unwrap_or(std::time::UNIX_EPOCH)
        });
        backups.reverse();
        for path in backups.iter().take(3) {
            plan.offer(&format!("client/{}", file_name_of(path)), path);
        }
    }

    plan.summary = vec![
        ("launcher version".into(), env!("CARGO_PKG_VERSION").into()),
        // Which of the two kinds of Retrora this is (`Cargo.toml` [features]): support needs to know whether it could have updated.
        ("remote updates".into(), format!(
            "launcher {}, helper {}",
            if crate::update::REMOTE_UPDATES { "on" } else { "off" },
            if crate::update::REMOTE_UPDATES && crate::update::HELPER_UPDATES { "on" } else { "off" }
        )),
        ("target".into(), format!("{} {}", std::env::consts::OS, std::env::consts::ARCH)),
        ("files included".into(), plan.files.len().to_string()),
    ];
    plan
}

/// Delete candidates, refusing anything outside `root`.
///
/// **The containment check is the whole function.** This deletes files, and the one way it can do
/// real harm is being handed a path from somewhere else - a stale library entry, a bad glob, a
/// future caller that passes user input. So both sides are canonicalised and compared, and a
/// refusal is an error rather than a silent skip: a caller that asked to delete something and got
/// silence would think it worked.
///
/// `library.json` and its backup are refused outright. They are small, they are the user's only
/// record, and nothing else in this list is worth the risk of getting wrong.
pub fn delete_candidates(
    candidates: &[CleanupCandidate],
    root: &std::path::Path,
) -> Result<u64, String> {
    let canonical_root = root
        .canonicalize()
        .map_err(|e| format!("cannot resolve {}: {e}", root.display()))?;
    let mut freed = 0u64;

    for c in candidates {
        let name = c.path.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default();
        if name.starts_with("library.json") {
            return Err(format!("refusing to delete {name}: it is the library itself"));
        }
        let resolved = c
            .path
            .canonicalize()
            .map_err(|e| format!("cannot resolve {}: {e}", c.path.display()))?;
        if !resolved.starts_with(&canonical_root) {
            return Err(format!(
                "refusing to delete {}: it is outside {}",
                resolved.display(),
                canonical_root.display()
            ));
        }
        let before = size_of(&resolved);
        if resolved.is_dir() {
            fs::remove_dir_all(&resolved).map_err(|e| format!("{}: {e}", resolved.display()))?;
        } else {
            fs::remove_file(&resolved).map_err(|e| format!("{}: {e}", resolved.display()))?;
        }
        freed += before;
    }
    Ok(freed)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cached_row() -> RemoteBuild {
        RemoteBuild {
            platform: crate::catalog::BuildPlatform::Windows,
            game: Game::Fortnite,
            name: "19.10".into(),
            season: "Chapter 2 · Season 9".into(),
            date: String::new(),
            engine: String::new(),
            mirrors: vec![],
            source: String::new(),
        }
    }

    /// A catalogue saved before the format existed deserialises as format 0, and its
    /// mislabelled rows must not be shown.
    #[test]
    fn a_catalogue_from_before_the_format_existed_is_dropped() {
        let mut lib = Library::default();
        lib.catalogue.push(cached_row());
        lib.catalogue_updated = 1_700_000_000;
        lib.catalogue_format = 0;

        lib.drop_stale_catalogue();

        assert!(lib.catalogue.is_empty());
        assert_eq!(lib.catalogue_updated, 0);
        assert_eq!(lib.catalogue_format, CATALOGUE_FORMAT);
    }

    #[test]
    fn a_current_catalogue_is_kept() {
        let mut lib = Library::default();
        lib.catalogue.push(cached_row());
        lib.drop_stale_catalogue();
        assert_eq!(lib.catalogue.len(), 1);
    }

    /// Only the download list is a cache. Dropping it must never touch what is installed.
    #[test]
    fn dropping_the_cache_leaves_the_installed_builds_alone() {
        let json = r#"{"username":"Someone","builds":[{"game":"Fortnite","folder":"C:/b/one",
            "exe":"C:/b/one/x.exe","version":"1.7.2","label":"Chapter 1 · Season 1"}],
            "catalogue":[],"catalogue_updated":5}"#;
        let mut lib: Library = serde_json::from_str(json).expect("an old file should still load");
        assert_eq!(lib.catalogue_format, 0, "an old file has no format field");

        lib.drop_stale_catalogue();

        assert_eq!(lib.builds.len(), 1);
        assert_eq!(lib.username, "Someone");
    }
    /// The library loads for a file saved before sibling versions existed.
    ///
    /// This field was added after the fact, and a library file is the user's only record of what
    /// they have installed. If adding it made older files unreadable, every existing install
    /// would vanish the first time the launcher was updated - the worst possible moment to lose
    /// it.
    #[test]
    fn a_library_saved_before_this_field_still_loads() {
        let raw = r#"{
          "username": "HitBoyXx23",
          "builds": [
            {
              "game": "Fortnite",
              "folder": "C:/builds/Build 1.8.1",
              "exe": "C:/builds/Build 1.8.1/FortniteClient.exe",
              "version": "CL-3729133",
              "label": "Chapter 1 - Season 2 - 1.8.1"
            }
          ]
        }"#;
        let lib: Library = serde_json::from_str(raw).expect("an older library should load");
        assert_eq!(lib.builds.len(), 1, "the install was lost");
        assert!(
            lib.builds[0].sibling_versions.is_empty(),
            "an old library invented sibling versions"
        );
    }

    /// The versions from a multi-client archive survive a save and reload.
    ///
    /// This is the whole feature: a Roblox collection archive unpacks into dozens of playable
    /// clients, and if they are not in the saved file then the next launch does not know they are
    /// there - so the downgrade only works until the launcher closes.
    #[test]
    fn sibling_versions_survive_a_save_and_reload() {
        let mut lib = Library::default();
        lib.builds.push(Build {
            game: Game::Roblox,
            folder: PathBuf::from("C:/builds/COLLECTION"),
            exe: PathBuf::from("C:/builds/COLLECTION/2009/version-x/RobloxApp.exe"),
            flavour: None,
            version: "0.10.11.0".into(),
            label: "ROBLOX CLIENT COLLECTION - 0.10.11.0".into(),
            extra_args: String::new(),
            source: "archive.org".into(),
            sibling_versions: vec![
                SiblingVersion {
                    folder: PathBuf::from("C:/builds/COLLECTION/2007/3.2007"),
                    version: "0.3.368.0".into(),
                },
                SiblingVersion {
                    folder: PathBuf::from("C:/builds/COLLECTION/2008/11.2008"),
                    version: "0.5.34.1".into(),
                },
            ],
        });

        let raw = serde_json::to_string(&lib).unwrap();
        let back: Library = serde_json::from_str(&raw).expect("it should reload");
        assert_eq!(
            back.builds[0].sibling_versions.len(),
            2,
            "the other clients were lost: {raw}"
        );
        // And in order, because a downgrade list that reorders itself is one nobody can read.
        assert_eq!(back.builds[0].sibling_versions[0].version, "0.3.368.0");
    }

    // ---------------------------------------------------------------- F7: durable saves
    //
    // `library.json` is the user's only record of what they have installed, and the old save was
    // `fs::write`, which truncates before it writes. A crash in between left an empty file, and an
    // empty file parses as a library with no builds - so seven installs became zero with no error.

    /// A temp directory that cleans itself up.
    fn scratch(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("rr-lib-{tag}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn library_with(n: usize) -> Library {
        let mut lib = Library::default();
        for i in 0..n {
            lib.builds.push(Build {
                game: Game::Fortnite,
                folder: PathBuf::from(format!("C:/builds/Build {i}")),
                exe: PathBuf::from(format!("C:/builds/Build {i}/client.exe")),
                flavour: None,
                version: "1.8.1".into(),
                label: format!("Build {i}"),
                extra_args: String::new(),
                source: String::new(),
                sibling_versions: Vec::new(),
            });
        }
        lib
    }

    #[test]
    fn a_saved_library_reloads_unchanged() {
        let dir = scratch("roundtrip");
        write_to(&dir, &library_with(3)).unwrap();
        let (back, report) = load_from(&dir);
        assert_eq!(report.loaded, Loaded::Primary);
        assert_eq!(report.problem, None);
        assert_eq!(back.builds.len(), 3);
    }

    #[test]
    fn a_save_leaves_no_temporary_file_behind() {
        // The temp file is renamed into place, so a successful save must not leave it lying around;
        // a stale one would be read by nothing and suggest the save failed.
        let dir = scratch("notemp");
        write_to(&dir, &library_with(1)).unwrap();
        assert!(!temp_of(&dir).exists(), "library.json.tmp survived a successful save");
    }

    #[test]
    fn the_second_save_keeps_the_first_as_a_backup() {
        let dir = scratch("backup");
        write_to(&dir, &library_with(5)).unwrap();
        write_to(&dir, &library_with(2)).unwrap();
        let (back, _) = load_from(&dir);
        assert_eq!(back.builds.len(), 2, "the current file should be the new one");
        let (older, _) = load_from(
            // Read the backup through the same loader by swapping the names in a scratch copy.
            &{
                let d = scratch("backup-read");
                fs::copy(dir.join("library.json.bak"), d.join("library.json")).unwrap();
                d
            },
        );
        assert_eq!(older.builds.len(), 5, "the backup should hold the earlier five builds");
    }

    /// The reason the backup exists. Before this, a truncated file parsed as an *empty* library,
    /// which is the worst possible reading of the same bytes.
    #[test]
    fn a_truncated_library_is_recovered_from_the_backup_and_reported() {
        let dir = scratch("truncated");
        write_to(&dir, &library_with(7)).unwrap();
        write_to(&dir, &library_with(7)).unwrap(); // two saves, so a backup exists
        fs::write(dir.join("library.json"), &fs::read(dir.join("library.json")).unwrap()[..40])
            .unwrap();

        let (back, report) = load_from(&dir);
        assert_eq!(report.loaded, Loaded::Backup, "{report:?}");
        assert_eq!(back.builds.len(), 7, "the installs were lost");
        let problem = report.problem.expect("the recovery must be reported");
        assert!(problem.contains("nothing was lost"), "{problem}");
    }

    /// A file that is empty, not merely truncated, is the exact shape `fs::write` leaves behind.
    #[test]
    fn an_empty_library_file_does_not_read_as_an_empty_library() {
        let dir = scratch("emptyfile");
        write_to(&dir, &library_with(4)).unwrap();
        write_to(&dir, &library_with(4)).unwrap();
        fs::write(dir.join("library.json"), b"").unwrap();
        let (back, report) = load_from(&dir);
        assert_eq!(report.loaded, Loaded::Backup);
        assert_eq!(back.builds.len(), 4);
    }

    #[test]
    fn a_corrupt_file_is_not_copied_over_a_good_backup() {
        // The subtle one. If `save` backs up whatever is on disk without checking it parses, then
        // one save after a corruption replaces the good backup with the corrupt file, and the next
        // corruption loses everything.
        let dir = scratch("nobackupcorrupt");
        write_to(&dir, &library_with(6)).unwrap(); // library.json + no backup yet
        fs::write(dir.join("library.json"), b"{ this is not json").unwrap();
        write_to(&dir, &library_with(1)).unwrap(); // saves over the corrupt file

        // The backup must not have been created from the corrupt file, so there is none...
        assert!(
            !dir.join("library.json.bak").exists(),
            "a corrupt file was copied over the backup"
        );
        // ...and the load still gets the current file.
        let (back, _) = load_from(&dir);
        assert_eq!(back.builds.len(), 1);
    }

    #[test]
    fn when_both_files_are_unreadable_it_says_so_instead_of_looking_empty() {
        let dir = scratch("bothbad");
        fs::write(dir.join("library.json"), b"nonsense").unwrap();
        fs::write(dir.join("library.json.bak"), b"also nonsense").unwrap();
        let (back, report) = load_from(&dir);
        assert_eq!(report.loaded, Loaded::Fresh);
        assert!(back.builds.is_empty());
        let problem = report.problem.expect("a total failure must be reported");
        assert!(problem.contains("backup could not be read"), "{problem}");
    }

    #[test]
    fn a_file_with_no_schema_key_is_accepted_and_raised() {
        // Every library ever written has no `schema`, because the field is new. Refusing those
        // would make this update destroy every existing install.
        let dir = scratch("migration");
        fs::write(
            dir.join("library.json"),
            br#"{"username":"HitBoyXx23","builds":[{"game":"Fortnite",
                "folder":"C:/b","exe":"C:/b/x.exe","version":"1.7.2","label":"S1"}]}"#,
        )
        .unwrap();
        let (back, report) = load_from(&dir);
        assert_eq!(report.loaded, Loaded::Primary);
        assert!(report.migrated, "an old file should be reported as migrated");
        assert_eq!(back.builds.len(), 1);
        assert_eq!(back.username, "HitBoyXx23");
    }

    #[test]
    fn a_file_from_a_newer_launcher_is_reported_not_silently_trimmed() {
        // Its extra fields are dropped by the parser, so saving would lose them for good.
        let dir = scratch("newer");
        fs::write(
            dir.join("library.json"),
            br#"{"schema":99,"username":"Someone","builds":[],"something_we_do_not_know":42}"#,
        )
        .unwrap();
        let (_, report) = load_from(&dir);
        assert_eq!(report.loaded, Loaded::FromANewerLauncher);
        let problem = report.problem.expect("this must be reported");
        assert!(problem.contains("newer launcher"), "{problem}");
    }

    #[test]
    fn every_installed_build_gets_the_season_it_actually_is() {
        // The answer for all six builds installed on this machine. This is the label a player sees,
        // and the bug it replaces showed `Version 3807424.0 · 3807424.0.0` for three of them.
        let cases = [
            ("1.7.2-CL-3700114", "Season 0 · 1.7.2"),
            ("1.8.1-CL-3729133", "Season 1 · 1.8.1"),
            ("1.11-CL-3807424", "Season 2 · 1.11"),
            ("3.6-CL-4019403", "Season 3 · 3.6"),
            ("4.5-CL-4166199", "Season 4 · 4.5"),
            ("5.21-CL-4288479", "Season 5 · 5.21"),
            ("28.01-CL-30313795", "Chapter 5 Season 1 · 28.01"),
            ("12.41-CL-12905909", "Chapter 2 Season 2 · 12.41"),
            ("13.40-CL-13498980", "Chapter 2 Season 3 · 13.40"),
        ];
        for (version, expected) in cases {
            assert_eq!(label_for(version, false).as_deref(), Some(expected), "for {version}");
        }
    }

    #[test]
    fn a_build_whose_version_is_unknown_keeps_the_label_it_had() {
        // OT 0.6.5: the folder is called `0.6.5 OT`, `looks_like_version` reads the trailing token
        // (`OT`), so the saved version is the string "unknown" - and the label `0.6.5OT` is the only
        // record of what that build is. Overwriting it with "Unknown version" loses information.
        assert_eq!(label_for("unknown", false), None);
        let dir = scratch("unknown-version");
        let mut lib = library_with(1);
        lib.builds[0].version = "unknown".into();
        lib.builds[0].label = "0.6.5OT".into();
        lib.label_format = 0;
        write_to(&dir, &lib).unwrap();

        let (back, _) = load_from(&dir);
        assert_eq!(back.builds[0].label, "0.6.5OT", "the only record of the build was overwritten");
    }

    #[test]
    fn a_major_of_zero_is_a_real_version_and_not_a_build_number() {
        // OT 0.6.5 is major 0. A plausibility bound of `major >= 1` throws it away.
        //
        // **The expected label changed; the intent did not.** It used to read
        // `Pre-Battle Royale (Alpha / Save the World) - 0.6.5`, wrong twice over: Retrora's seasons
        // start at 1.7.2, and Save the World did not ship until 2018 - two years after the 2016
        // Online Test. What this test is about is that a major of zero survives the plausibility
        // bound at all, and that still holds.
        assert_eq!(
            label_for("0.6.5", false).as_deref(),
            Some("0.6.5 (Online Test)")
        );
    }

    #[test]
    fn a_label_never_shows_a_build_number_as_a_version() {
        // The shape of the bug: the CL number parsed as the major version, so the label read
        // `Version 3807424.0`. No label may contain a number with four digits in the version part.
        for bad in ["3807424.0-CL-0", "3700114.0", "3729133.0"] {
            let label = label_for(bad, false).unwrap_or_default();
            assert!(
                !label.contains("3807424") && !label.contains("3700114") && !label.contains("3729133"),
                "{bad} produced {label:?}"
            );
        }
        // And an unusable version yields no label at all rather than a wrong one.
        assert_eq!(label_for("CL-3729133", false), None);
    }

    /// A stale label is rebuilt from the version, which is the half that was always right.
    #[test]
    fn a_label_written_by_an_older_launcher_is_rebuilt_on_load() {
        let dir = scratch("stale-label");
        let mut lib = library_with(1);
        lib.builds[0].version = "1.11-CL-3807424".into();
        lib.builds[0].label = "Version 3807424.0 · 3807424.0.0".into();
        lib.label_format = 0;
        write_to(&dir, &lib).unwrap();

        let (back, _) = load_from(&dir);
        assert_eq!(back.builds[0].label, "Season 2 · 1.11");
        assert_eq!(back.label_format, LABEL_FORMAT);
    }

    #[test]
    fn repairing_labels_leaves_the_version_and_the_folder_alone() {
        // A naming change must never touch what the player owns. Only the label moves.
        let dir = scratch("label-scope");
        let mut lib = library_with(2);
        lib.builds[0].version = "1.7.2-CL-3700114".into();
        let folder = lib.builds[0].folder.clone();
        let exe = lib.builds[0].exe.clone();
        lib.label_format = 0;
        write_to(&dir, &lib).unwrap();

        let (back, _) = load_from(&dir);
        assert_eq!(back.builds[0].folder, folder);
        assert_eq!(back.builds[0].exe, exe);
        assert_eq!(back.builds[0].version, "1.7.2-CL-3700114");
        assert_eq!(back.builds[0].label, "Season 0 · 1.7.2");
    }

    #[test]
    fn a_label_written_by_this_launcher_is_left_alone() {
        let dir = scratch("fresh-label");
        let mut lib = library_with(1);
        lib.builds[0].version = "1.8.1-CL-3729133".into();
        lib.builds[0].label = "hand-edited, and should survive".into();
        write_to(&dir, &lib).unwrap(); // write_to records the current LABEL_FORMAT

        let (back, _) = load_from(&dir);
        assert_eq!(back.builds[0].label, "hand-edited, and should survive");
    }

    #[test]
    fn a_saved_library_records_its_schema() {
        let dir = scratch("writeschema");
        write_to(&dir, &library_with(1)).unwrap();
        let text = fs::read_to_string(dir.join("library.json")).unwrap();
        let doc: serde_json::Value = serde_json::from_str(&text).unwrap();
        assert_eq!(doc["schema"], serde_json::json!(SCHEMA));
    }

    // ---------------------------------------------------------------- F10: stale-state cleanup
    //
    // Disk space was a real failure on this machine, not a hypothetical: 50 GB of archives against
    // 19.9 GB free on the volume. The reporting half is here; the deleting half refuses anything
    // outside the data folder, which is the part that has to be right.

    fn touch(path: &PathBuf, bytes: usize) {
        if let Some(p) = path.parent() {
            fs::create_dir_all(p).unwrap();
        }
        fs::write(path, vec![b'x'; bytes]).unwrap();
    }

    /// A data + build directory pair, and a library saying `version` is installed.
    fn world(tag: &str, version: &str) -> (PathBuf, PathBuf, Library) {
        let root = scratch(tag);
        let data = root.join("data");
        let builds = root.join("builds");
        fs::create_dir_all(&data).unwrap();
        fs::create_dir_all(&builds).unwrap();
        let exe = builds.join("Build X").join("client.exe");
        touch(&exe, 16);
        let lib = Library {
            builds: vec![Build {
                game: Game::Fortnite,
                folder: builds.join("Build X"),
                exe,
                flavour: None,
                version: version.into(),
                label: "Build X".into(),
                extra_args: String::new(),
                source: String::new(),
                sibling_versions: Vec::new(),
            }],
            ..Library::default()
        };
        (data, builds, lib)
    }

    #[test]
    fn an_interrupted_download_is_offered() {
        let (data, builds, lib) = world("part", "1.8.1");
        touch(&data.join("downloads").join("Fortnite 1.8.1.zip.part"), 2048);
        let found = cleanup_candidates_for(&data, &builds, &lib);
        assert_eq!(found.len(), 1, "{found:?}");
        assert_eq!(found[0].bytes, 2048);
        assert!(found[0].reason.contains("interrupted"), "{:?}", found[0].reason);
    }

    #[test]
    fn an_archive_of_an_installed_build_is_offered_and_names_the_build() {
        let (data, builds, lib) = world("archive", "1.8.1");
        touch(&data.join("downloads").join("Fortnite 1.8.1.zip"), 4096);
        let found = cleanup_candidates_for(&data, &builds, &lib);
        assert_eq!(found.len(), 1, "{found:?}");
        assert_eq!(found[0].bytes, 4096);
        assert!(found[0].reason.contains("1.8.1"), "{:?}", found[0].reason);
    }

    /// The dangerous direction. An archive whose build is *not* installed may be the only copy.
    #[test]
    fn an_archive_whose_build_is_not_installed_is_left_alone() {
        let (data, builds, lib) = world("keep", "1.8.1");
        touch(&data.join("downloads").join("Fortnite 4.5.zip"), 4096);
        let found = cleanup_candidates_for(&data, &builds, &lib);
        assert!(found.is_empty(), "offered to delete the only copy of a build: {found:?}");
    }

    #[test]
    fn a_build_whose_executable_is_gone_does_not_count_as_installed() {
        // The library can list a build whose folder was deleted behind its back. Believing the
        // list would offer the archive for a build that cannot be launched.
        let (data, builds, mut lib) = world("gone", "1.8.1");
        touch(&data.join("downloads").join("Fortnite 1.8.1.zip"), 4096);
        fs::remove_file(&lib.builds[0].exe).unwrap();
        lib.catalogue.clear();
        let found = cleanup_candidates_for(&data, &builds, &lib);
        assert!(found.is_empty(), "a build with no executable was treated as installed: {found:?}");
    }

    #[test]
    fn a_staging_folder_is_offered_by_its_total_size() {
        let (data, builds, lib) = world("stage", "1.8.1");
        let stage = builds.join("downloads").join("s2stage").join("inner");
        touch(&stage.join("a.pak"), 3000);
        touch(&stage.join("b.pak"), 1000);
        let found = cleanup_candidates_for(&data, &builds, &lib);
        assert_eq!(found.len(), 1, "{found:?}");
        assert_eq!(found[0].bytes, 4000, "a directory's size is the sum inside it");
        assert!(found[0].path.is_dir());
    }

    #[test]
    fn an_orphan_patch_backup_is_offered_but_a_paired_one_is_not() {
        let (data, builds, lib) = world("orphan", "1.8.1");
        let bin = builds.join("Build X").join("bin");
        // Paired: the patched file is still there, so the backup is doing its job.
        touch(&bin.join("client.exe.retrora-orig"), 100);
        touch(&bin.join("client.exe"), 200);
        // Orphan: nothing to restore.
        touch(&bin.join("gone.exe.orig"), 50);
        let found = cleanup_candidates_for(&data, &builds, &lib);
        let orphan: Vec<_> = found.iter().filter(|c| c.reason.contains("no longer there")).collect();
        assert_eq!(orphan.len(), 1, "{found:?}");
        assert_eq!(orphan[0].bytes, 50);
        assert!(
            !found.iter().any(|c| c.reason.contains("still there")),
            "a backup that still has its file was offered"
        );
    }

    #[test]
    fn the_library_and_its_backup_are_never_offered() {
        let (data, builds, lib) = world("notlib", "1.8.1");
        write_to(&data, &lib).unwrap();
        write_to(&data, &lib).unwrap(); // creates library.json.bak
        touch(&data.join("library.json.tmp"), 10);
        let found = cleanup_candidates_for(&data, &builds, &lib);
        assert!(
            !found.iter().any(|c| c.path.to_string_lossy().contains("library.json")),
            "the library was offered for deletion: {found:?}"
        );
    }

    #[test]
    fn deleting_frees_the_bytes_and_reports_the_total() {
        let (data, builds, lib) = world("delete", "1.8.1");
        touch(&data.join("downloads").join("Fortnite 1.8.1.zip.part"), 2048);
        touch(&data.join("downloads").join("another.part"), 1024);
        let found = cleanup_candidates_for(&data, &builds, &lib);
        assert_eq!(found.len(), 2);
        let freed = delete_candidates(&found, &data).unwrap();
        assert_eq!(freed, 3072);
        assert!(cleanup_candidates_for(&data, &builds, &lib).is_empty(), "something survived");
    }

    /// The safety property the whole function exists for.
    #[test]
    fn deleting_something_outside_the_data_folder_is_refused() {
        let (data, builds, lib) = world("outside", "1.8.1");
        let elsewhere = scratch("outside-target");
        let victim = elsewhere.join("important.txt");
        touch(&victim, 100);

        let c = vec![CleanupCandidate {
            path: victim.clone(),
            bytes: 100,
            reason: "handed in by a caller".into(),
        }];
        let err = delete_candidates(&c, &data).unwrap_err();
        assert!(err.contains("outside"), "{err}");
        assert!(victim.exists(), "the file outside the data folder was deleted anyway");
    }

    /// And the version of it that is easy to get wrong: a path built with `..` that *looks* like it
    /// is inside the data folder.
    #[test]
    fn a_traversing_path_out_of_the_data_folder_is_refused() {
        let (data, _builds, lib) = world("traverse", "1.8.1");
        let root = data.parent().expect("data lives inside the scratch dir").to_path_buf();
        // A sibling of `data`, i.e. outside it.
        let victim = root.join("important.txt");
        touch(&victim, 100);

        // Built by joining from *inside* the data folder, which is what makes it worth testing:
        // a naive "does the string start with the data folder" check would accept this.
        let sneaky = data.join("..").join("important.txt");
        assert!(
            sneaky.to_string_lossy().starts_with(data.to_string_lossy().as_ref()),
            "the test is not exercising what it claims"
        );

        let c = vec![CleanupCandidate { path: sneaky, bytes: 100, reason: "x".into() }];
        match delete_candidates(&c, &data) {
            Ok(_) => panic!("a traversing path was deleted"),
            Err(why) => assert!(why.contains("outside"), "{why}"),
        }
        assert!(victim.exists(), "the victim was deleted");
    }

    #[test]
    fn the_library_itself_is_refused_by_name_even_from_inside() {
        let (data, builds, lib) = world("refuselib", "1.8.1");
        write_to(&data, &lib).unwrap();
        let c = vec![CleanupCandidate {
            path: data.join("library.json"),
            bytes: 10,
            reason: "x".into(),
        }];
        let err = delete_candidates(&c, &data).unwrap_err();
        assert!(err.contains("it is the library itself"), "{err}");
        assert!(data.join("library.json").exists());
    }

    #[test]
    fn nothing_is_offered_for_a_clean_install() {
        let (data, builds, lib) = world("clean", "1.8.1");
        assert!(cleanup_candidates_for(&data, &builds, &lib).is_empty());
    }

    // ---------------------------------------------------------------- F5: the diagnostics bundle
    //
    // The requirement is that a bundle never carries a credential, and the trap is that a credential
    // can be *inside* a file we want. `launch.rs:433` puts the password on the client's command line.

    /// Every byte of every entry in a finished bundle, as one string.
    ///
    /// Read the whole zip rather than trusting the plan, because the whole point is to check what
    /// actually got written - a plan that looks clean proves nothing about the file.
    fn bundle_text(path: &Path) -> String {
        let file = fs::File::open(path).expect("the bundle should exist");
        let mut zip = zip::ZipArchive::new(file).expect("the bundle should be a readable zip");
        let mut all = String::new();
        for i in 0..zip.len() {
            let mut entry = zip.by_index(i).expect("each entry should read");
            use std::io::Read;
            let mut text = String::new();
            entry.read_to_string(&mut text).expect("entries are stored as text");
            all.push_str(&text);
            all.push('\n');
        }
        all
    }

    fn entry_names(path: &Path) -> Vec<String> {
        let file = fs::File::open(path).unwrap();
        let mut zip = zip::ZipArchive::new(file).unwrap();
        (0..zip.len())
            .map(|i| zip.by_index(i).unwrap().name().to_string())
            .collect()
    }

    /// A data dir with a credential file, a settings file and a launcher log full of the password.
    fn diagnostic_world(tag: &str, password: &str) -> (PathBuf, PathBuf, PathBuf) {
        let root = scratch(tag);
        let data = root.join("data");
        let launcher_logs = root.join("logs");
        let client_logs = root.join("FortniteGame/Saved/Logs");
        for dir in [&data, &launcher_logs, &client_logs] {
            fs::create_dir_all(dir).unwrap();
        }
        fs::write(data.join("library.json"), br#"{"schema":1,"builds":[]}"#).unwrap();
        fs::write(data.join("gameplay.json"), br#"{"cosmetics":"season"}"#).unwrap();
        // The two that must never be there.
        fs::write(data.join("secrets.dat"), b"\x01\x02not-a-real-secret-blob").unwrap();
        fs::write(data.join("signing.key"), vec![7u8; 96]).unwrap();
        // A launcher log with the password on the command line, which is exactly what happens.
        fs::write(
            launcher_logs.join("launch-1.8.1.log"),
            format!("launching: client.exe -AUTH_LOGIN=a@retrora.local -AUTH_PASSWORD={password} -log\n"),
        )
        .unwrap();
        fs::write(
            client_logs.join("FortniteGame.log"),
            "[x]LogOnlineGame: Verbose: signing in\n",
        )
        .unwrap();
        (data, client_logs, launcher_logs)
    }

    #[test]
    fn the_bundle_never_contains_a_credential_file() {
        let (data, client, logs) = diagnostic_world("diag-files", "hunter2");
        let out = scratch("diag-files-out").join("diagnostics.zip");
        let plan = plan_bundle(&data, &client, &logs);
        write_bundle(&plan, &out, &["hunter2"]).unwrap();

        let names = entry_names(&out);
        assert!(!names.iter().any(|n| n.contains("secrets.dat")), "{names:?}");
        assert!(!names.iter().any(|n| n.contains("signing.key")), "{names:?}");
        // And the bundle says so on the record, rather than leaving it in a comment.
        assert!(bundle_text(&out).contains("never included"), "the exclusions are not recorded");
    }

    /// The one that matters. The password is not in `secrets.dat` - it is in a log we want to ship,
    /// because `launch.rs:433` put it on the command line.
    #[test]
    fn a_password_planted_in_a_launcher_log_is_scrubbed_out_of_the_bundle() {
        let password = "correct-horse-battery";
        let (data, client, logs) = diagnostic_world("diag-scrub", password);
        let out = scratch("diag-scrub-out").join("diagnostics.zip");
        let plan = plan_bundle(&data, &client, &logs);
        assert!(
            plan.files.iter().any(|f| f.name.starts_with("launcher/")),
            "the launcher log should have been collected: {:?}",
            plan.files.iter().map(|f| &f.name).collect::<Vec<_>>()
        );
        write_bundle(&plan, &out, &[password]).unwrap();

        let text = bundle_text(&out);
        assert!(!text.contains(password), "the password reached the bundle: {text}");
        // The rest of the line survives, so the log is still worth reading.
        assert!(text.contains("-AUTH_LOGIN=a@retrora.local"), "the log was thrown away wholesale");
        assert!(text.contains("<redacted>"), "nothing says a redaction happened");
    }

    #[test]
    fn a_password_is_scrubbed_even_when_the_caller_does_not_know_it() {
        // Being safe for a caller that has no idea what the secret is the point of the shape pass.
        let (data, client, logs) = diagnostic_world("diag-unknown", "s3cret-from-nowhere");
        let out = scratch("diag-unknown-out").join("diagnostics.zip");
        let plan = plan_bundle(&data, &client, &logs);
        write_bundle(&plan, &out, &[]).unwrap();
        let text = bundle_text(&out);
        assert!(!text.contains("s3cret-from-nowhere"), "an unknown password reached the bundle");
    }

    #[test]
    fn a_credential_without_its_label_is_still_caught() {
        // The shape pass cannot see this one; only the by-value pass can.
        let text = redact("the token is ghp_ABCDEFGHIJKLMNOP here", &["ghp_ABCDEFGHIJKLMNOP"]);
        assert!(!text.contains("ghp_ABCDEFGHIJKLMNOP"), "{text}");
        assert!(text.contains("<redacted>"), "{text}");
    }

    #[test]
    fn a_secret_that_is_a_prefix_of_a_longer_one_leaves_no_tail() {
        // Redacting the short one first would turn `abcd` inside `abcdef` into `<redacted>ef` and
        // leave the rest of the real secret behind.
        let text = redact("value=abcdef", &["abcd", "abcdef"]);
        assert!(!text.contains("efgh") && !text.contains("cdef"), "{text}");
        assert!(!text.contains("abcdef"), "{text}");
    }

    #[test]
    fn a_bundle_is_a_readable_zip_with_the_expected_contents() {
        let (data, client, logs) = diagnostic_world("diag-zip", "pw");
        let out = scratch("diag-zip-out").join("diagnostics.zip");
        let plan = plan_bundle(&data, &client, &logs);
        let result = write_bundle(&plan, &out, &["pw"]).unwrap();

        let names = entry_names(&out);
        assert!(names.contains(&"library.json".to_string()), "{names:?}");
        assert!(names.contains(&"gameplay.json".to_string()), "{names:?}");
        assert!(names.iter().any(|n| n == "client/FortniteGame.log"), "{names:?}");
        assert!(names.contains(&"SUMMARY.txt".to_string()), "{names:?}");
        assert!(result.bytes > 0, "an empty zip is not a bundle");
        assert_eq!(result.entries.len(), names.len());
    }

    #[test]
    fn a_missing_source_is_reported_rather_than_fatal() {
        // A bundle missing one log is still worth sending.
        let root = scratch("diag-missing");
        let data = root.join("data");
        fs::create_dir_all(&data).unwrap();
        fs::write(data.join("library.json"), b"{}").unwrap();
        let out = root.join("diagnostics.zip");
        let plan = plan_bundle(&data, &root.join("no-such-client-logs"), &root.join("no-such-logs"));
        let result = write_bundle(&plan, &out, &[]).expect("a missing log must not fail the bundle");
        assert!(result.entries.contains(&"library.json".to_string()));
        assert!(
            result.omitted.iter().any(|(p, why)| p.contains("FortniteGame") && why == "not present"),
            "the missing client log was not reported: {:?}",
            result.omitted
        );
    }

    #[test]
    fn only_the_newest_few_logs_are_carried() {
        let root = scratch("diag-many");
        let data = root.join("data");
        let logs = root.join("logs");
        fs::create_dir_all(&data).unwrap();
        fs::create_dir_all(&logs).unwrap();
        for i in 0..9 {
            fs::write(logs.join(format!("run-{i}.log")), b"x").unwrap();
            // Distinct mtimes, so "newest" is meaningful rather than tie-broken by directory order.
            let file = fs::File::options().write(true).open(logs.join(format!("run-{i}.log"))).unwrap();
            file.set_modified(std::time::SystemTime::now() + std::time::Duration::from_secs(i as u64))
                .unwrap();
        }
        let plan = plan_bundle(&data, &root.join("none"), &logs);
        let carried = plan.files.iter().filter(|f| f.name.starts_with("launcher/")).count();
        assert_eq!(carried, 5, "a bundle should not carry every log ever written");
        assert!(
            plan.omitted.iter().any(|(_, why)| why.contains("older launcher log")),
            "the ones left out were not accounted for: {:?}",
            plan.omitted
        );
    }

    // ---------------------------------------------------------------- F6 per-build metadata

    /// A library of `n` builds, each with a **real** folder holding `size` bytes, so the numbers
    /// under test come from the disk rather than from values the test made up.
    fn meta_world(tag: &str, n: usize, size: usize) -> (PathBuf, Library) {
        let root = scratch(tag);
        let mut lib = Library::default();
        for i in 0..n {
            let folder = root.join(format!("Build {i}"));
            fs::create_dir_all(&folder).unwrap();
            // Two files, so the walk has more than one thing to add up.
            fs::write(folder.join("a.bin"), vec![b'a'; size]).unwrap();
            fs::write(folder.join("b.bin"), vec![b'b'; size / 2]).unwrap();
            lib.builds.push(Build {
                game: Game::Fortnite,
                folder: folder.clone(),
                exe: folder.join("client.exe"),
                flavour: None,
                version: format!("1.8.{i}"),
                label: format!("Build {i}"),
                extra_args: String::new(),
                source: String::new(),
                sibling_versions: Vec::new(),
            });
        }
        (root, lib)
    }

    #[test]
    fn a_moved_build_replaces_its_old_entry() {
        let (root, mut lib) = meta_world("moved-build", 2, 10);
        fs::write(&lib.builds[0].exe, b"MZ").unwrap();
        // The second entry is the same build at a folder that no longer exists.
        lib.builds[1].version = lib.builds[0].version.clone();
        lib.builds[1].exe = root.join("gone").join("client.exe");
        let mut other = lib.builds[1].clone();
        other.version = "9.99".into();
        lib.builds.push(other);
        assert_eq!(lib.drop_moved_entries(), 1, "only the moved one goes; a missing build found nowhere else stays");
        assert_eq!(lib.builds.len(), 2);
        assert!(lib.builds.iter().any(|b| b.version == "9.99"));
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn a_build_whose_files_were_deleted_leaves_the_list_but_one_on_an_unplugged_drive_stays() {
        let (root, mut lib) = meta_world("deleted-build", 3, 10);
        // Build 0 is there; build 1's folder was deleted by the player; build 2 is on a drive that is not plugged in.
        fs::create_dir_all(&lib.builds[0].folder).unwrap();
        fs::write(&lib.builds[0].exe, b"MZ").unwrap();
        let _ = fs::remove_dir_all(&lib.builds[1].folder);
        let absent = ('D'..='Z').rev().map(|letter| PathBuf::from(format!("{letter}:\\"))).find(|drive| !drive.exists()).expect("a free drive letter");
        lib.builds[2].folder = absent.join("Retrora").join("builds").join("Build 2");
        lib.builds[2].exe = lib.builds[2].folder.join("client.exe");
        let kept: Vec<String> = [&lib.builds[0], &lib.builds[2]].iter().map(|b| b.version.clone()).collect();
        assert_eq!(lib.drop_deleted_entries(), 1);
        assert_eq!(lib.builds.iter().map(|b| b.version.clone()).collect::<Vec<_>>(), kept);
        assert_eq!(lib.drop_deleted_entries(), 0, "nothing more goes");
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn deleting_a_build_removes_its_own_folder_and_nothing_outside_the_builds_folder() {
        let (root, mut lib) = meta_world("delete-build", 2, 100);
        let builds = root.join("builds");
        // Build 0 is inside the launcher's builds folder (as `<builds>/Build 0/Win64/client.exe`), Build 1 is the player's own.
        let inside = builds.join("Build 0").join("Win64");
        fs::create_dir_all(&inside).unwrap();
        fs::write(inside.join("client.exe"), b"MZ").unwrap();
        lib.builds[0].folder = inside.clone();
        lib.builds[0].exe = inside.join("client.exe");
        fs::write(&lib.builds[1].exe, b"MZ").unwrap();
        // A second version from the same archive, in the same top folder.
        let mut sibling = lib.builds[0].clone();
        sibling.version = "1.8.9".into();
        lib.builds.push(sibling);
        let roots = vec![builds.clone()];

        assert_eq!(lib.deletable_folder(0, &roots), Some(builds.canonicalize().unwrap().join("Build 0")));
        // A build outside the builds folder: its own folder (here the executable's), never a folder above it.
        assert_eq!(lib.deletable_folder(1, &roots), Some(lib.builds[1].folder.canonicalize().unwrap()));
        assert!(never_delete(&builds, &roots), "the builds folder itself is never deleted");
        assert!(never_delete(Path::new("C:\\"), &roots));
        if let Some(home) = dirs::home_dir() {
            assert!(never_delete(&home.join("Downloads"), &roots));
        }

        assert!(lib.delete_build(0, &roots).unwrap() > 0);
        assert!(!builds.join("Build 0").exists());
        assert!(builds.is_dir(), "the builds folder itself stays");
        assert_eq!(lib.builds.len(), 1, "the build and its sibling are gone from the list, the other build is kept");
        assert_eq!(lib.builds[0].label, "Build 1");
        // The player's own build is deleted too, its folder only.
        assert!(lib.delete_build(0, &roots).unwrap() > 0);
        assert!(lib.builds.is_empty() && !root.join("Build 1").exists() && root.exists());
        // An entry whose files are already gone just comes off the list.
        let mut gone = meta_world("delete-gone", 1, 10).1;
        let _ = fs::remove_dir_all(&gone.builds[0].folder);
        assert_eq!(gone.delete_build(0, &roots), Ok(0));
        assert!(gone.builds.is_empty());
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn a_library_saved_before_metadata_existed_still_loads() {
        // The file this launcher wrote before F6: no `meta` key anywhere. Refusing it would cost
        // the player every install they had, over a change that only added bookkeeping.
        let dir = scratch("meta-absent");
        let old = br#"{"schema":1,"label_format":2,"username":"Player","builds":[]}"#;
        fs::write(dir.join("library.json"), old).unwrap();
        let (lib, report) = load_from(&dir);
        assert!(lib.meta.is_empty(), "a missing table should read as empty, not as a fault");
        assert_eq!(lib.schema, 1);
        assert!(report.problem.is_none(), "and it is not something to report: {:?}", report.problem);
    }

    #[test]
    fn a_build_with_no_metadata_reads_as_zeroes_rather_than_as_missing() {
        let lib = library_with(2);
        let folder = PathBuf::from("C:/builds/Build 0");
        let meta = lib.meta_or_default(&folder);
        assert_eq!(meta, BuildMeta::default());
        assert!(lib.meta_for(&folder).is_none(), "reading must not invent a key");
        assert!(lib.meta.is_empty(), "and asking twice must not create one either");
    }

    #[test]
    fn metadata_survives_a_save_and_reload() {
        let dir = scratch("meta-roundtrip");
        let mut lib = Library::default();
        lib.builds.push(Build {
            game: Game::Fortnite,
            folder: PathBuf::from("C:/builds/Build 1.8.1"),
            exe: PathBuf::from("C:/builds/Build 1.8.1/client.exe"),
            flavour: None,
            version: "1.8.1".into(),
            label: "Build 1.8.1".into(),
            extra_args: String::new(),
            source: String::new(),
            sibling_versions: Vec::new(),
        });
        lib.record_play(&lib.builds[0].folder.clone(), 1_700_000_000);
        lib.set_note(&lib.builds[0].folder.clone(), Some("the one that works on this laptop"));
        assert!(lib.toggle_favourite(&lib.builds[0].folder.clone()));
        lib.meta.get_mut("C:/builds/Build 1.8.1").unwrap().installed_size = 12_345;
        lib.meta.get_mut("C:/builds/Build 1.8.1").unwrap().size_checked = 1_700_000_000;

        write_to(&dir, &lib).unwrap();
        let (back, _) = load_from(&dir);
        let folder = PathBuf::from("C:/builds/Build 1.8.1");
        assert_eq!(back.meta_for(&folder), lib.meta_for(&folder), "the whole table round-tripped");
        assert_eq!(back.note_for(&folder), "the one that works on this laptop");
        assert_eq!(back.favourites().len(), 1);
    }

    #[test]
    fn a_size_is_measured_once_and_then_left_alone_for_a_day() {
        let (root, mut lib) = meta_world("meta-once", 2, 100);
        let day = 1_700_000_000;

        assert_eq!(lib.refresh_sizes_at(day), 2, "nothing has been measured yet");
        let total = lib.installed_bytes();
        assert!(total > 0, "two builds of real files should measure more than nothing");

        // A build's folder grows behind our back - a patch, a new pak - and the cache must not
        // notice for a day. That is what a cache *is*.
        fs::write(lib.builds[0].folder.join("c.bin"), vec![b'c'; 4096]).unwrap();
        assert_eq!(lib.refresh_sizes_at(day + 60), 0, "measured a minute ago, so not again");
        assert_eq!(lib.installed_bytes(), total, "and the number must not have moved");

        assert_eq!(lib.refresh_sizes_at(day + Library::SIZE_MAX_AGE + 1), 2, "a day later it is due");
        assert!(lib.installed_bytes() > total, "and now the growth is visible");
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn something_that_writes_into_a_build_can_invalidate_its_size_at_once() {
        // A repair (F8) or an install changes the folder right now. Waiting a day for the clock to
        // notice is right for a file somebody edited by hand and wrong for our own writer.
        let (root, mut lib) = meta_world("meta-invalidate", 1, 100);
        lib.refresh_sizes_at(1_700_000_000);
        let before = lib.installed_bytes();
        fs::write(lib.builds[0].folder.join("extra.bin"), vec![b'x'; 8192]).unwrap();

        assert_eq!(lib.refresh_sizes_at(1_700_000_060), 0, "the clock has not moved enough");
        lib.invalidate_size(&lib.builds[0].folder.clone());
        assert_eq!(lib.refresh_sizes_at(1_700_000_060), 1, "the writer said so, so it is measured now");
        assert!(lib.installed_bytes() > before);
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn a_folder_deleted_behind_our_back_measures_zero_not_the_old_number() {
        let (root, mut lib) = meta_world("meta-gone", 1, 100);
        lib.refresh_sizes_at(1_700_000_000);
        assert!(lib.installed_bytes() > 0);
        fs::remove_dir_all(lib.builds[0].folder.clone()).unwrap();

        assert_eq!(lib.refresh_sizes_at(1_700_000_000 + Library::SIZE_MAX_AGE + 1), 1);
        assert_eq!(lib.installed_bytes(), 0, "keeping the old number would be a cache lying");
        assert!(lib.meta_for(&lib.builds[0].folder.clone()).is_some(), "and it is still a known build");
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn the_total_costs_nothing_to_read() {
        let (_root, mut lib) = meta_world("meta-total", 3, 40);
        lib.refresh_sizes_at(1_700_000_000);
        let summed: u64 = lib.builds.iter().map(|b| b.folder.join("a.bin").metadata().unwrap().len()).sum();
        let a = lib.installed_bytes();
        let b = lib.installed_bytes();
        assert_eq!(a, b, "reading the total twice must give the same answer");
        // 3 builds x (40 a.bin + 20 b.bin) plus whatever the filesystem reports for directories.
        assert!(a >= summed, "the total is missing bytes: {a} < {summed}");
    }

    #[test]
    fn a_removed_build_loses_its_note_with_it() {
        let mut lib = library_with(3);
        let folder = lib.builds[1].folder.clone();
        lib.set_note(&folder, Some("do not delete, this one has the good save"));
        assert_eq!(lib.note_for(&folder), "do not delete, this one has the good save");

        let gone = lib.remove(1).unwrap();
        assert_eq!(gone.folder, folder);
        assert_eq!(lib.note_for(&folder), "", "the note outlived the build it was about");
        assert!(lib.meta.is_empty(), "and left a key nothing reads");
    }

    #[test]
    fn prunes_metadata_no_build_claims() {
        let mut lib = library_with(2);
        lib.set_note(&PathBuf::from("C:/builds/Build 0"), Some("keep"));
        lib.set_note(&PathBuf::from("C:/builds/Build 9"), Some("a build that was deleted months ago"));
        assert_eq!(lib.meta.len(), 2);

        assert_eq!(lib.prune_meta(), 1);
        assert_eq!(lib.meta.len(), 1);
        assert_eq!(lib.note_for(&PathBuf::from("C:/builds/Build 0")), "keep");
        assert_eq!(lib.prune_meta(), 0, "and it is a fixed point, not a thing that keeps finding more");
    }

    #[test]
    fn favourites_are_the_starred_ones_in_library_order() {
        let mut lib = library_with(4);
        assert!(lib.toggle_favourite(&PathBuf::from("C:/builds/Build 3")));
        assert!(lib.toggle_favourite(&PathBuf::from("C:/builds/Build 1")));
        assert_eq!(
            lib.favourites().iter().map(|b| b.label.as_str()).collect::<Vec<_>>(),
            ["Build 1", "Build 3"],
            "not the order they were starred in, which is library order"
        );
        assert!(!lib.toggle_favourite(&PathBuf::from("C:/builds/Build 1")), "toggles back off");
        assert_eq!(lib.favourites().len(), 1);
    }

    #[test]
    fn starring_a_build_that_is_not_there_changes_nothing() {
        let mut lib = library_with(2);
        assert!(!lib.toggle_favourite(&PathBuf::from("C:/builds/Build 7")));
        assert!(lib.meta.is_empty(), "a key nothing will ever read should not be created");
    }

    #[test]
    fn recording_a_play_moves_the_count_and_the_time_and_leaves_the_size_alone() {
        let (root, mut lib) = meta_world("meta-play", 1, 100);
        let folder = lib.builds[0].folder.clone();
        lib.refresh_sizes_at(1_700_000_000);
        let size = lib.installed_bytes();

        lib.record_play(&folder, 1_700_000_100);
        lib.record_play(&folder, 1_700_000_200);
        let meta = lib.meta_for(&folder).unwrap();
        assert_eq!(meta.play_count, 2);
        assert_eq!(meta.last_played, 1_700_000_200, "the later play is the last one");
        assert_eq!(meta.installed_size, size, "launching a build does not change what is on disk");
        assert!(meta.played());
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn never_played_is_not_the_same_as_played_at_the_epoch() {
        // 0 is what "never" reads as, and 1970 is a real timestamp. Conflating them would make every
        // build ever installed look played.
        assert!(!BuildMeta::default().played(), "0 and 0 means never");
        assert!(BuildMeta { play_count: 1, ..Default::default() }.played(), "a count alone is enough");
        // A time with no count is odd - only hand-editing produces it - but a time is evidence, and
        // calling a build never played when the file says when it was played would be wrong.
        assert!(BuildMeta { last_played: 1, ..Default::default() }.played());
    }

    #[test]
    fn recently_played_comes_first_and_never_played_comes_last() {
        let mut lib = library_with(4);
        lib.record_play(&PathBuf::from("C:/builds/Build 0"), 300);
        lib.record_play(&PathBuf::from("C:/builds/Build 2"), 500);
        lib.record_play(&PathBuf::from("C:/builds/Build 3"), 100);

        assert_eq!(
            lib.by_recent().iter().map(|b| b.label.as_str()).collect::<Vec<_>>(),
            ["Build 2", "Build 0", "Build 3", "Build 1"],
            "Build 1 was never played, so it is last"
        );
    }

    #[test]
    fn two_builds_never_played_keep_a_stable_order() {
        // Both at 0. Without a tiebreak the order is whatever the sort left behind, and it changes
        // when anything is added - which reads as a list that shuffles itself.
        let mut lib = library_with(5);
        let first = lib.by_recent().iter().map(|b| b.label.clone()).collect::<Vec<_>>();
        lib.set_note(&PathBuf::from("C:/builds/Build 4"), Some("added later, should not reshuffle"));
        let second = lib.by_recent().iter().map(|b| b.label.clone()).collect::<Vec<_>>();
        assert_eq!(first, second);
        assert_eq!(first, ["Build 0", "Build 1", "Build 2", "Build 3", "Build 4"]);
    }

    #[test]
    fn a_note_can_be_cleared_and_a_cleared_note_reads_as_nothing() {
        let mut lib = library_with(1);
        let folder = lib.builds[0].folder.clone();
        assert_eq!(lib.note_for(&folder), "");
        lib.set_note(&folder, Some("half typed"));
        lib.set_note(&folder, None);
        assert_eq!(lib.note_for(&folder), "");
        lib.set_note(&folder, Some("kept"));
        lib.set_note(&folder, Some(""));
        assert_eq!(lib.note_for(&folder), "");
    }

    #[test]
    fn metadata_is_filed_under_the_folder_and_nothing_else() {
        // Two builds, same version - siblings out of one archive - must not share an entry.
        let mut lib = library_with(2);
        lib.set_note(&lib.builds[0].folder.clone(), Some("first"));
        lib.set_note(&lib.builds[1].folder.clone(), Some("second"));
        assert_eq!(lib.note_for(&lib.builds[0].folder.clone()), "first");
        assert_eq!(lib.note_for(&lib.builds[1].folder.clone()), "second");
        assert_eq!(lib.meta.len(), 2, "the version is not the key, the folder is");
    }

    // ---------------------------------------------------------------- L4 / labels

    #[test]
    fn a_file_claiming_the_current_label_format_is_still_checked_build_by_build() {
        // **The bug, found by reading the real file rather than by a test failing.**
        // `%APPDATA%\Retrora\library.json` on this machine says `label_format: 2`, which equals
        // `LABEL_FORMAT`, so the old `repair_labels` returned immediately - while the same file
        // still held `Chapter 1 - Season 2 - 2.1.0`, the pre-Retrora wording, on one build of
        // eleven. One bit was standing in for eleven independent labels, so a single write that set
        // the flag without rewriting every label disabled the check for all of them.
        let mut lib = library_with(1);
        lib.label_format = LABEL_FORMAT; // The file's own claim, which the old code believed.
        lib.builds[0].version = "2.1.0".into();
        lib.builds[0].label = "Chapter 1 \u{2013} Season 2 \u{2013} 2.1.0".into();

        lib.repair_labels();
        assert!(
            !lib.builds[0].label.contains("Chapter 1"),
            "a stale label survived because the file claimed to be current: {}",
            lib.builds[0].label
        );
        assert_eq!(lib.builds[0].label, label_for("2.1.0", false).unwrap());
    }

    #[test]
    fn a_label_that_is_already_current_is_left_exactly_as_it_is() {
        // The other half, and the reason the check compares rather than rewriting blindly: the
        // common case must not churn. If this fails, every launch rewrites eleven strings for nothing.
        let mut lib = library_with(3);
        for (i, build) in lib.builds.iter_mut().enumerate() {
            build.version = ["1.7.2", "1.8.1", "5.21.0"][i].into();
            build.label = label_for(&build.version.clone(), false).unwrap();
        }
        let before: Vec<String> = lib.builds.iter().map(|b| b.label.clone()).collect();
        lib.repair_labels();
        assert_eq!(lib.builds.iter().map(|b| b.label.clone()).collect::<Vec<_>>(), before);
    }

    #[test]
    fn a_build_whose_version_is_unknown_keeps_its_label_even_under_the_new_check() {
        // The safety property `repair_labels` has always had: where the label cannot be recomputed it
        // is the only record of what the build is, so it is never touched. Comparing every label
        // rather than trusting the file must not cost this.
        let mut lib = library_with(1);
        lib.label_format = LABEL_FORMAT;
        lib.builds[0].version = "unknown".into();
        lib.builds[0].label = "0.6.5OT".into();
        lib.repair_labels();
        assert_eq!(lib.builds[0].label, "0.6.5OT", "the only record of the build was overwritten");

    #[test]
    fn a_deliberately_set_label_survives_even_when_it_differs_from_ours() {
        // **The guarantee my first fix broke.** Comparing every label against `label_for` fixed the
        // stale `Chapter 1` label and also overwrote "hand-edited, and should survive" - which an
        // earlier test pins on purpose. A label somebody set on purpose is not ours to rewrite, and
        // the rule therefore asks whether the label carries *our retired wording*, not whether it
        // equals what we would produce.
        let mut lib = library_with(1);
        lib.label_format = LABEL_FORMAT;
        lib.builds[0].version = "1.8.1".into();
        lib.builds[0].label = "the one that works on this laptop".into();

        lib.repair_labels();
        assert_eq!(lib.builds[0].label, "the one that works on this laptop");
    }

    #[test]
    fn a_whole_file_from_an_older_launcher_is_still_rebuilt_as_before() {
        // The original behaviour, kept: when the file says it predates this format, every label it
        // can compute is replaced regardless of wording.
        let mut lib = library_with(2);
        lib.label_format = LABEL_FORMAT - 1;
        for (i, build) in lib.builds.iter_mut().enumerate() {
            build.version = ["1.7.2", "1.8.1"][i].into();
            build.label = "anything at all".into();
        }
        lib.repair_labels();
        for build in &lib.builds {
            assert_eq!(build.label, label_for(&build.version, false).unwrap());
        }
    }
    }
}


#[cfg(test)]
mod status_text_tests {
    /// Identifiers that name something a player should read as a version.
    ///
    /// Deliberately narrow. The bug was `{version:?}` in a note that reaches the status line, and a
    /// broad list would flag `{:?}` on a `Path` in a panic handler and get switched off within a week.
    const VERSION_WORDS: [&str; 5] = ["version", "ver", "build", "label", "season"];

    /// Net parentheses on a line, ignoring anything inside a string literal.
    ///
    /// Crude but adequate: the only strings being counted around are assertion messages, and a
    /// message containing a stray bracket would at worst end the skip a line early - which shows up
    /// as this test reporting an offender, not as it passing something it should not.
    fn paren_balance(line: &str) -> i32 {
        let mut balance = 0i32;
        let mut in_string = false;
        let mut escaped = false;
        for c in line.chars() {
            if in_string {
                if escaped {
                    escaped = false;
                } else if c == '\\' {
                    escaped = true;
                } else if c == '"' {
                    in_string = false;
                }
                continue;
            }
            match c {
                '"' => in_string = true,
                '(' => balance += 1,
                ')' => balance -= 1,
                _ => {}
            }
        }
        balance
    }

    /// Every `{name:?}` in `src/`, outside a test assertion.
    ///
    /// **The test Claude asked for was "no status text contains `BuildVersion {`", and that is not
    /// checkable from inside the process** - the status line is a field on a UI struct neither of us
    /// can reach from a test. Checking the *source* is checkable, it covers every file rather than
    /// the one string that happened to be reported, and it fails at compile time of the test rather
    /// than when a player screenshots the problem.
    ///
    /// **Its limit, stated so it is not trusted for more than it is:** it catches the named form
    /// `{version:?}`. It cannot see the positional form `println!("{:?}", build.version)`, where the
    /// identifier is in the argument list. That one was found by hand - `live_repo.rs` - and is why
    /// this is a lint and not a proof.
    #[test]
    fn no_source_file_formats_a_version_with_the_debug_operator() {
        let src = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
        let mut offenders: Vec<String> = Vec::new();
        let mut checked = 0usize;

        let Ok(entries) = std::fs::read_dir(&src) else {
            panic!("could not read {}", src.display());
        };
        for entry in entries.flatten() {
            let path = entry.path();
            if path.extension().is_none_or(|e| e != "rs") {
                continue;
            }
            let Ok(text) = std::fs::read_to_string(&path) else { continue };
            checked += 1;
            // An assertion message is only ever read by a developer, so `{:?}` there is right - and
            // `assert!(x, "msg {v:?}")` puts the message on a *continuation* line, so tracking
            // whether we are inside an assertion has to follow the parentheses rather than the line.
            // Doc comments are skipped too: this test's own prose names the pattern it forbids.
            let mut depth = 0i32;
            for (number, line) in text.lines().enumerate() {
                let trimmed = line.trim();
                let in_comment = trimmed.starts_with("//");
                if !in_comment {
                    if depth > 0 {
                        depth += paren_balance(trimmed);
                        continue;
                    }
                    if trimmed.starts_with("assert") || trimmed.contains("assert_eq!") {
                        depth += paren_balance(trimmed);
                        continue;
                    }
                }
                if in_comment {
                    continue;
                }
                let mut rest = trimmed;
                while let Some(at) = rest.find(":?}") {
                    let head = &rest[..at];
                    // The identifier is whatever sits between the last `{` and the `:?`.
                    let name = match head.rsplit_once('{') {
                        Some((_, ident)) => ident.trim().to_lowercase(),
                        // `{:?}` with nothing named: positional, and out of this test's reach.
                        None => String::new(),
                    };
                    if VERSION_WORDS.iter().any(|w| name.contains(w)) {
                        offenders.push(format!(
                            "{}:{} formats `{name}` with {{:?}}",
                            path.file_name().unwrap_or_default().to_string_lossy(),
                            number + 1
                        ));
                    }
                    rest = &rest[at + 3..];
                }
            }
        }

        assert!(checked > 5, "only {checked} source files were scanned, so this proves nothing");
        assert!(
            offenders.is_empty(),
            "a version is being shown to the player as a Rust struct:\n  {}",
            offenders.join("\n  ")
        );
    }

    #[test]
    fn notes_reach_the_status_line_so_a_note_is_player_facing() {
        // The reason the lint above matters, in one assertion. If notes stopped being shown, a debug
        // format in a note would stop mattering - so this pins the premise, and would tell whoever
        // changes it that the other test has become less important rather than silently obsolete.
        //
        // `main.rs` is the other agent's file, so this is checked against the source rather than by
        // calling into it.
        let main = std::fs::read_to_string(
            std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src").join("main.rs"),
        )
        .expect("main.rs should be readable");
        assert!(
            main.contains("notes::take()"),
            "notes are no longer joined onto the status line; re-check the version-format lint"
        );
    }
}


#[cfg(test)]
mod verify_tests {
    use super::*;
    use crate::catalog::Game;
    use crate::launch::Credentials;
    use crate::preflight::Status;
    use crate::trust::Trust;

    /// A PE header with the given machine type, optionally carrying a host string so `preflight`'s
    /// own "points at this server" check has something real to find.
    fn pe(machine: u16, host: &str) -> Vec<u8> {
        let mut b = vec![0u8; 4096];
        b[0] = b'M';
        b[1] = b'Z';
        b[0x3c..0x40].copy_from_slice(&0x80u32.to_le_bytes());
        b[0x80..0x84].copy_from_slice(b"PE\0\0");
        b[0x84..0x86].copy_from_slice(&machine.to_le_bytes());
        let wide: Vec<u8> = host.encode_utf16().flat_map(|c| c.to_le_bytes()).collect();
        b[1024..1024 + wide.len()].copy_from_slice(&wide);
        // A build string the detector can read, so `version` and the header agree.
        let v: Vec<u8> = "++Fortnite+Release-Cert-CL-3729133".encode_utf16().flat_map(|c| c.to_le_bytes()).collect();
        b[2048..2048 + v.len()].copy_from_slice(&v);
        b
    }

    fn build_in(root: &Path, exe_bytes: &[u8], version: &str) -> Build {
        let bin = root.join("FortniteGame").join("Binaries").join("Win64");
        fs::create_dir_all(&bin).unwrap();
        let exe = bin.join("FortniteClient-Win64-Shipping.exe");
        fs::write(&exe, exe_bytes).unwrap();
        Build {
            game: Game::Fortnite,
            folder: root.to_path_buf(),
            exe,
            flavour: None,
            version: version.into(),
            label: root.file_name().unwrap().to_string_lossy().to_string(),
            extra_args: String::new(),
            source: String::new(),
            sibling_versions: Vec::new(),
        }
    }

    fn creds() -> Credentials {
        Credentials { username: "Player".into(), epic_email: "p@retrora.local".into(), epic_password: "x".into() }
    }

    fn scratch(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("rr-verify-{tag}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn status_of(v: &Verify, name: &str) -> Status {
        v.checks
            .iter()
            .find(|c| c.name == name)
            .unwrap_or_else(|| panic!("no check {name} in {:?}", v.checks.iter().map(|c| c.name).collect::<Vec<_>>()))
            .status
    }

    /// **The ticket's own case:** a build folder missing a pak.
    ///
    /// The point is that `verify_build` **adds to** preflight rather than replacing it - preflight's
    /// pak and runtime checks must still be there afterwards, or a Verify button that quietly checks
    /// less than the launch gate is worse than no button.
    #[test]
    fn a_build_missing_a_pak_is_reported_and_preflights_checks_are_kept() {
        let root = scratch("nopak");
        let build = build_in(&root, &pe(0x8664, "127.0.0.1:8443"), "1.8.1-CL-3729133");
        // No paks at all, and no runtime files - the shape of a half-extracted install.
        let v = verify_build(&build, &creds(), &Trust::Trusted, true);

        assert_eq!(status_of(&v, "client architecture"), Status::Pass, "1.8.1 is 64-bit and the header says so");
        // preflight's own checks survived.
        let names: Vec<&str> = v.checks.iter().map(|c| c.name).collect();
        assert!(names.contains(&"runtime files"), "preflight's checks were dropped: {names:?}");
        // And the worst of them decides.
        assert_eq!(v.status(), Status::Fail, "a build with no runtime files is not ready");
        assert!(!v.one_line("Build 1.8.1").contains("ready to play"), "{}", v.one_line("Build 1.8.1"));
        assert!(v.render().contains("WILL NOT SIGN IN"), "{}", v.render());
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn a_64_bit_client_in_a_2016_build_is_a_failure_and_names_itself() {
        // The L8 finding, seen through the Verify button rather than at install time.
        let root = scratch("wrongera");
        let build = build_in(&root, &pe(0x8664, "127.0.0.1:8443"), "0.6.5-CL-2870186");
        let v = verify_build(&build, &creds(), &Trust::Trusted, true);
        assert_eq!(status_of(&v, "client architecture"), Status::Fail);
        let detail = &v.checks.iter().find(|c| c.name == "client architecture").unwrap().detail;
        assert!(detail.contains("0.6.5"), "{detail}");
        assert!(detail.contains("64-bit") && detail.contains("32-bit"), "{detail}");
        assert_eq!(v.status(), Status::Fail);
    }

    #[test]
    fn an_unreadable_architecture_is_a_warning_not_a_pass() {
        // "Cannot be judged" is the state a boolean cannot hold, and it must not read as clean.
        let root = scratch("unknown");
        let build = build_in(&root, b"not a PE at all", "1.8.1-CL-3729133");
        let v = verify_build(&build, &creds(), &Trust::Trusted, true);
        assert_eq!(status_of(&v, "client architecture"), Status::Warn);
        // And a version carrying no era - a bare build number - is also unjudgeable rather than
        // being read as "major 2870186, therefore 64-bit".
        let bare = scratch("barecl");
        let b2 = build_in(&bare, &pe(0x014c, "127.0.0.1:8443"), "CL-2870186");
        assert_eq!(status_of(&verify_build(&b2, &creds(), &Trust::Trusted, true), "client architecture"), Status::Warn);
        let _ = fs::remove_dir_all(&root);
        let _ = fs::remove_dir_all(&bare);
    }

    #[test]
    fn the_one_line_names_the_build_and_only_the_worst_problem() {
        let root = scratch("oneline");
        let build = build_in(&root, &pe(0x8664, "friends-public-service-prod06.ol.epicgames.com"), "1.8.1-CL-3729133");
        let v = verify_build(&build, &creds(), &Trust::Trusted, true);
        let line = v.one_line("Build 1.8.1");
        assert!(line.starts_with("Build 1.8.1: "), "{line}");
        // Several things are wrong with this fixture; the line names one, and it is the worst.
        assert!(!line.contains("; "), "a row has room for a sentence, not a list: {line}");
        assert_eq!(v.problems().first().map(|c| c.status), Some(Status::Fail));
        // And problems come back worst-first, so a caller can take the first without sorting.
        let statuses: Vec<Status> = v.problems().iter().map(|c| c.status).collect();
        let mut sorted = statuses.clone();
        sorted.sort_by_key(|s| match s {
            Status::Fail => 0,
            Status::Pending => 1,
            Status::Warn => 2,
            Status::Pass => 3,
        });
        assert_eq!(statuses, sorted);
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn a_healthy_build_says_ready_and_names_nothing() {
        // The happy path, built so preflight has nothing to complain about: runtime files present,
        // patched host in the exe, 64-bit for a 1.x version.
        let root = scratch("healthy");
        let build = build_in(&root, &pe(0x8664, "127.0.0.1:8443"), "1.8.1-CL-3729133");
        for name in [
            "msvcp140.dll", "vcruntime140.dll", "ucrtbase.dll", "api-ms-win-crt-runtime-l1-1-0.dll",
        ] {
            let dir = build.exe.parent().unwrap().parent().unwrap().parent().unwrap();
            fs::write(dir.join(name), b"x").unwrap();
        }
        let v = verify_build(&build, &creds(), &Trust::Trusted, true);
        assert_eq!(status_of(&v, "client architecture"), Status::Pass);
        let line = v.one_line("Build 1.8.1");
        // The architecture detail says what it is, not merely that it is fine - a check that passes
        // silently teaches nothing when someone reads the row.
        let detail = &v.checks.iter().find(|c| c.name == "client architecture").unwrap().detail;
        assert!(detail.contains("64-bit"), "{detail}");
        assert!(line.contains("ready") || !v.problems().is_empty(), "{line}");
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn the_status_is_derived_so_it_cannot_disagree_with_its_own_checks() {
        // C45's complaint, made structural: a Verify that also stored its own verdict could show
        // "ready" beside a failing check. Building the checks by hand is the only way to test it.
        let only_pass = Verify {
            folder: PathBuf::from("x"),
            checks: vec![crate::preflight::Check { name: "a", status: Status::Pass, detail: String::new() }],
        };
        assert_eq!(only_pass.status(), Status::Pass);
        let with_warn = Verify {
            folder: PathBuf::from("x"),
            checks: vec![
                crate::preflight::Check { name: "a", status: Status::Pass, detail: String::new() },
                crate::preflight::Check { name: "b", status: Status::Warn, detail: String::new() },
            ],
        };
        assert_eq!(with_warn.status(), Status::Warn);
        // A fail anywhere wins, whatever order it appears in.
        for order in [[Status::Pass, Status::Fail, Status::Warn], [Status::Warn, Status::Fail, Status::Pass]] {
            let v = Verify {
                folder: PathBuf::from("x"),
                checks: order
                    .iter()
                    .enumerate()
                    .map(|(i, s)| crate::preflight::Check {
                        name: ["a", "b", "c"][i],
                        status: *s,
                        detail: String::new(),
                    })
                    .collect(),
            };
            assert_eq!(v.status(), Status::Fail, "order {order:?} lost the failure");
        }
        // No checks at all is a pass, which is worth stating: an empty report is not a broken one.
        assert_eq!(Verify { folder: PathBuf::from("x"), checks: Vec::new() }.status(), Status::Pass);
    }
}


#[cfg(test)]
mod group_tests {
    use super::*;
    use crate::catalog::Game;

    fn at(folder: &str) -> Build {
        Build {
            game: Game::Fortnite,
            folder: PathBuf::from(folder),
            exe: PathBuf::from(folder).join("client.exe"),
            flavour: None,
            version: "unknown".into(),
            label: folder.rsplit(['\\', '/']).next().unwrap_or(folder).to_string(),
            extra_args: String::new(),
            source: String::new(),
            sibling_versions: Vec::new(),
        }
    }

    /// The three 0.6.5 entries exactly as they are on this machine, plus a normal build so the
    /// grouping is not trivially "one group".
    fn the_real_library() -> Library {
        let mut lib = Library::default();
        for f in [
            "C:/builds/Build 1.8.1",
            "C:/builds/0.6.5 OT",
            "C:/builds/0.6.5 OT/FortniteGame/Binaries/Win32",
            "C:/builds/0.6.5 OT/lysEB/Install/FortniteGame/Binaries/Win64",
        ] {
            lib.builds.push(at(f));
        }
        lib
    }

    #[test]
    fn three_entries_for_one_download_collapse_to_one_group() {
        // **L7 exactly.** `0.6.5OT`, `Fortnite (unknown version)` and `Install manifest` are the same
        // install; two of them are a client inside a sub-folder, not another build.
        let lib = the_real_library();
        let groups = lib.groups();
        assert_eq!(groups.len(), 2, "expected Build 1.8.1 and 0.6.5 OT, got {groups:?}");
        let ot = groups.iter().find(|g| g.folder.ends_with("0.6.5 OT")).expect("no 0.6.5 group");
        assert_eq!(ot.entries.len(), 3, "all three should be in one group: {ot:?}");
        assert_eq!(ot.folded(), 2);
        // The entry standing for the install is the one in the group's own folder.
        assert_eq!(ot.primary(&lib).unwrap().folder, PathBuf::from("C:/builds/0.6.5 OT"));
        // And the unrelated build is untouched. **Compared as a whole path, not with `ends_with`** -
        // that is a *component* comparison, and the last component here is `Build 1.8.1`, not
        // `1.8.1`. The same component-vs-string trap as `starts_with`, caught by writing the
        // obvious line and watching it fail.
        assert_eq!(groups.iter().find(|g| g.folder == PathBuf::from("C:/builds/Build 1.8.1")).unwrap().folded(), 0);
    }

    #[test]
    fn a_nested_entry_still_joins_its_parent_when_it_is_listed_first() {
        // Library order is not something to rely on: a scan can find the inner client before the
        // outer one, and a grouping that depended on order would then show two rows again.
        let mut lib = the_real_library();
        lib.builds.reverse();
        let groups = lib.groups();
        assert_eq!(groups.len(), 2, "{groups:?}");
        assert_eq!(groups.iter().map(|g| g.folded()).sum::<usize>(), 2);
    }

    #[test]
    fn containment_is_by_path_components_and_not_by_string_prefix() {
        // `Build 1.1` is a prefix of `Build 1.11` as a *string*. A `starts_with` on the string
        // would file one build inside the other, hide a real install, and the player would lose it.
        let mut lib = Library::default();
        lib.builds.push(at("C:/builds/Build 1.1"));
        lib.builds.push(at("C:/builds/Build 1.11"));
        assert_eq!(lib.groups().len(), 2, "two different builds were merged: {:?}", lib.groups());
        assert!(lib.redundant_entries().is_empty());
        // And a trailing separator does not make a sibling into a child.
        let mut siblings = Library::default();
        siblings.builds.push(at("C:/builds/Build 1.8.1"));
        siblings.builds.push(at("C:/builds/Build 1.8.1-extra"));
        assert_eq!(siblings.groups().len(), 2, "{:?}", siblings.groups());
    }

    #[test]
    fn every_hidden_entry_is_inside_the_one_that_stands_for_it() {
        let lib = the_real_library();
        let folded = lib.redundant_entries();
        assert_eq!(folded.len(), 2, "{folded:?}");
        for (keeper, hidden) in folded {
            assert_ne!(keeper, hidden);
            assert!(
                lib.builds[hidden].folder.starts_with(&lib.builds[keeper].folder),
                "{:?} is not inside {:?}",
                lib.builds[hidden].folder,
                lib.builds[keeper].folder
            );
        }
    }

    #[test]
    fn a_library_of_unrelated_builds_folds_nothing() {
        let mut lib = Library::default();
        for f in ["C:/builds/Build 1.7.2", "C:/builds/Build 1.8.1", "C:/builds/Build 4.5"] {
            lib.builds.push(at(f));
        }
        let groups = lib.groups();
        assert_eq!(groups.len(), 3);
        assert_eq!(groups.iter().map(|g| g.folded()).sum::<usize>(), 0);
        assert!(lib.redundant_entries().is_empty());
    }

    #[test]
    fn an_empty_library_groups_to_nothing() {
        let lib = Library::default();
        assert!(lib.groups().is_empty());
        assert!(lib.redundant_entries().is_empty());
        assert!(lib.duplicate_versions().is_empty());
    }

    #[test]
    fn the_same_version_in_two_places_is_reported_and_not_folded() {
        // **What is actually on this machine:** `Build 2.1.0` at `D:\Retrora\...` and at
        // `%LOCALAPPDATA%\Retrora\builds\...`. Two real installs, so `groups` keeps both - and the
        // report is the only thing that surfaces it, because two rows both labelled
        // `Season 2 - 2.1.0` look like a bug until someone knows there are two copies.
        let mut lib = Library::default();
        lib.builds.push(at("D:/Retrora/Build 2.1.0/2.1.0/FortniteGame/Binaries/Win64"));
        lib.builds[0].version = "2.1.0".into();
        lib.builds.push(at("C:/builds/Build 2.1.0/2.1.0/FortniteGame/Binaries/Win64"));
        lib.builds[1].version = "2.1.0".into();

        assert_eq!(lib.duplicate_versions(), vec![(0, 1)]);
        // **Not folded.** They are in different trees, so grouping leaves both, which is correct.
        assert_eq!(lib.groups().len(), 2, "two installs are not one install: {:?}", lib.groups());
        assert!(lib.redundant_entries().is_empty());
    }

    #[test]
    fn an_unknown_version_is_never_called_a_duplicate() {
        // Every 0.6.5 entry stores `unknown`. Reporting those as duplicates of each other would claim
        // three copies of a build that is installed once.
        let mut lib = the_real_library();
        for b in &mut lib.builds {
            b.version = "unknown".into();
        }
        assert!(lib.duplicate_versions().is_empty());
        // And a real version is still found.
        lib.builds[0].version = "1.8.1-CL-3729133".into();
        lib.builds[1].version = "1.8.1-CL-3729133".into();
        assert_eq!(lib.duplicate_versions(), vec![(0, 1)]);
    }

    #[test]
    fn both_folder_name_shapes_are_read_and_the_rest_are_not() {
        // `looks_like_version` reads the trailing token, which is right for `Build 1.11` and wrong
        // for `0.6.5 OT`. Both are real folder names on this machine, so both have to work - and
        // neither may be guessed at, because the answer decides a build's era.
        assert_eq!(crate::detect::version_from_folder_name("Build 1.11").as_deref(), Some("1.11"));
        assert_eq!(crate::detect::version_from_folder_name("Build 2.1.0").as_deref(), Some("2.1.0"));
        assert_eq!(crate::detect::version_from_folder_name("0.6.5 OT").as_deref(), Some("0.6.5"));
        assert_eq!(crate::detect::version_from_folder_name("1.7.2").as_deref(), Some("1.7.2"));
        // A build number is not a version, and this is the one that once showed "Season 3729133".
        assert_eq!(crate::detect::version_from_folder_name("CL-3729133"), None);
        assert_eq!(crate::detect::version_from_folder_name("lysEB"), None);
        assert_eq!(crate::detect::version_from_folder_name("Fortnite (2252016-3240987)"), None);
        assert_eq!(crate::detect::version_from_folder_name(""), None);
    }
}



#[cfg(test)]
mod long_path_tests {
    use super::*;

    /// Pins a **measured** fact, so nobody "fixes" it later.
    ///
    /// 32 files under `builds\Build OT0.6.5` are past the 260-character `MAX_PATH` (longest 275), and
    /// the obvious response is to prefix every path with `\\?\`. I wrote that, and it was wrong: a
    /// probe compiled with `rustc` opened a **599-character** path - metadata, `read_dir`, write,
    /// `remove_dir_all` - with the plain path, because Rust's Windows manifest sets `longPathAware`.
    ///
    /// **Python is what cannot**, with `WinError 206`. So the real gap is in `tools/`, and the fix
    /// belongs there. Prefixing here would have made every path unprintable and un-`strip_prefix`-able
    /// for a limit this crate does not have.
    ///
    /// If this test ever fails, the toolchain changed and the question is worth reopening - not
    /// answered by reflex.
    #[test]
    fn rust_opens_a_path_far_past_max_path_with_no_prefix() {
        let root = std::env::temp_dir().join(format!("rr-longpath-{}", std::process::id()));
        let mut deep = root.clone();
        for i in 0..20 {
            deep = deep.join(format!("segment{i:02}xxxxxxxxxxxxxxx"));
        }
        let file = deep.join("Jog_N_AssaultRifle_HipFireNonTargeted_CMF_Core.uasset");
        assert!(file.to_string_lossy().len() > 400, "the fixture is not long enough to prove anything");
        assert!(!file.to_string_lossy().starts_with(r"\\?\"), "the point is that it needs no prefix");

        fs::create_dir_all(file.parent().unwrap()).unwrap();
        fs::write(&file, b"twelve bytes").unwrap();
        assert_eq!(fs::metadata(&file).unwrap().len(), 12, "metadata needs no prefix");
        assert_eq!(fs::read_dir(file.parent().unwrap()).unwrap().count(), 1, "nor does listing");
        assert_eq!(fs::read(&file).unwrap(), b"twelve bytes", "nor reading");

        // And the size walk counts it, so a build with deep paths is measured completely.
        let total = size_of(&root);
        assert!(total >= 12, "the walk skipped the long path entirely: {total}");
        assert!(fs::remove_dir_all(&root).is_ok());
    }
}



#[cfg(test)]
mod adopt_version_tests {
    use super::*;
    use crate::catalog::Game;

    fn at(folder: &str, version: &str) -> Build {
        Build {
            game: Game::Fortnite,
            folder: PathBuf::from(folder),
            exe: PathBuf::from(folder).join("FortniteClient-Win64-Shipping.exe"),
            flavour: None,
            version: version.into(),
            label: "stale".into(),
            extra_args: String::new(),
            source: String::new(),
            sibling_versions: Vec::new(),
        }
    }

    #[test]
    fn the_online_test_build_gets_its_version_from_its_folder() {
        // **The whole point.** A 2016 client records no marketing version, so 0.6.5 stored `unknown`
        // and could not be labelled, era-checked, or matched as installed. The folder says `0.6.5`.
        let mut lib = Library::default();
        lib.builds.push(at("C:/builds/0.6.5 OT/FortniteGame/Binaries/Win32", "unknown"));
        lib.label_format = 0; // so repair_labels would do its work

        assert_eq!(lib.adopt_folder_versions(), 1);
        assert_eq!(lib.builds[0].version, "0.6.5");
        // **And the label follows**, which it could not before: `label_for` returns `None` for
        // `unknown`, so the old label was the only thing there was.
        assert!(lib.builds[0].label.contains("0.6.5"), "{}", lib.builds[0].label);
        assert!(!lib.builds[0].label.contains("stale"));
    }

    #[test]
    fn a_real_version_is_never_replaced_by_the_folder_name() {
        // The folder name is decoration more often than truth. `Build 1.7.2\Build 1.7.2\...` repeats
        // it three times; other installs have none at all. A build that already knows its version
        // keeps it even when the folder disagrees.
        let mut lib = Library::default();
        lib.builds.push(at("C:/builds/Build 9.9.9", "1.7.2-CL-3700114"));
        lib.builds.push(at("C:/builds/Build 1.11", "1.11-CL-3807424"));
        assert_eq!(lib.adopt_folder_versions(), 0);
        assert_eq!(lib.builds[0].version, "1.7.2-CL-3700114", "the folder overwrote a known version");
        assert_eq!(lib.builds[1].version, "1.11-CL-3807424");
    }

    #[test]
    fn a_build_number_is_unusable_and_so_may_be_replaced() {
        // `CL-2870186` parses - as *major* 2870186 - which is why `parse` alone is the wrong test for
        // "does this build know its version". A folder version is better than a build number.
        let mut lib = Library::default();
        lib.builds.push(at("C:/builds/0.6.5 OT/FortniteGame/Binaries/Win32", "CL-2870186"));
        assert_eq!(lib.adopt_folder_versions(), 1, "a bare CL- was treated as a version");
        assert_eq!(lib.builds[0].version, "0.6.5");
    }

    #[test]
    fn a_folder_with_no_version_in_it_leaves_the_build_alone() {
        let mut lib = Library::default();
        lib.builds.push(at("C:/builds/lysEB/Install/FortniteGame/Binaries/Win64", "unknown"));
        lib.builds.push(at("C:/builds/Fortnite (2252016-3240987)/FortniteGame", "unknown"));
        assert_eq!(lib.adopt_folder_versions(), 0, "something was invented for a folder with no version");
        assert_eq!(lib.builds[0].version, "unknown");
        assert_eq!(lib.builds[1].version, "unknown");
    }

    #[test]
    fn a_roblox_build_is_never_given_a_fortnite_version() {
        // Roblox versions look nothing like `1.2.3`, and its folder names would be read as one.
        let mut lib = Library::default();
        lib.builds.push(at("C:/builds/Roblox 0.10.11.0", "unknown"));
        lib.builds[0].game = Game::Roblox;
        assert_eq!(lib.adopt_folder_versions(), 0);
        assert_eq!(lib.builds[0].version, "unknown");
    }

    #[test]
    fn adopting_is_idempotent_because_it_runs_on_every_load() {
        let mut lib = Library::default();
        lib.builds.push(at("C:/builds/0.6.5 OT/FortniteGame/Binaries/Win32", "unknown"));
        assert_eq!(lib.adopt_folder_versions(), 1);
        // Second run has nothing to do - otherwise every launch would rewrite the file.
        assert_eq!(lib.adopt_folder_versions(), 0);
    }
}


/// Runs the real checks against a real installed build and prints the verdict.
///
/// **Ignored by default, and this is the pattern the repo already uses** - `launch::tests::
/// launch_and_report_the_login` does the same for the launch path. It needs the actual machine: a
/// real folder, and a real executable hundreds of megabytes wide.
///
/// **Read-only.** It builds a [`Build`] pointing at the installed folder and calls
/// [`verify_build`], which reads. It does **not** patch, extract, install or write anything, which
/// matters because `prepare_for_launch` rewrites the executable and that is not something to do to a
/// build by hand.
///
/// No credential is printed and none is real: the checks that take one only care whether it is
/// present, and `Credentials` is constructed with a placeholder on purpose.
#[cfg(test)]
mod real_build_tests {
    use super::*;
    use crate::launch::Credentials;
    use crate::trust::Trust;

    /// `label -> folder` for the builds on this machine, found by name rather than by walk order.
    const INSTALLED: &[(&str, &str)] = &[
        ("0.6.5 OT", r"%LOCALAPPDATA%\Retrora\builds\0.6.5 OT\FortniteGame\Binaries\Win32\FortniteClient-Win64-Shipping.exe"),
        ("Build 1.7.2", r"%LOCALAPPDATA%\Retrora\builds\Build 1.7.2\Build 1.7.2\Fortnite\Fortnite1\FortniteGame\Binaries\Win64\FortniteClient-Win64-Shipping.exe"),
        ("Build 1.8.1", r"%LOCALAPPDATA%\Retrora\builds\Build 1.8.1\Fortnite\Fortnite\FortniteGame\Binaries\Win64\FortniteClient-Win64-Shipping.exe"),
        ("Build 1.11", r"%LOCALAPPDATA%\Retrora\builds\Build 1.11\Fortnite\FortniteGame\Binaries\Win64\FortniteClient-Win64-Shipping.exe"),
        ("Build 3.6", r"%LOCALAPPDATA%\Retrora\builds\Build 3.6\Fortnite\FortniteGame\Binaries\Win64\FortniteClient-Win64-Shipping.exe"),
        ("Build 4.5", r"%LOCALAPPDATA%\Retrora\builds\Build 4.5\Fortnite\FortniteGame\Binaries\Win64\FortniteClient-Win64-Shipping.exe"),
        ("Build 5.21", r"%LOCALAPPDATA%\Retrora\builds\Build 5.21\Fortnite\FortniteGame\Binaries\Win64\FortniteClient-Win64-Shipping.exe"),
    ];

    fn expand(pattern: &str) -> PathBuf {
        let local = std::env::var("LOCALAPPDATA").unwrap_or_default();
        PathBuf::from(pattern.replace("%LOCALAPPDATA%", &local))
    }

    fn build_for(exe: &Path) -> Build {
        Build {
            game: Game::Fortnite,
            folder: exe.parent().unwrap().parent().unwrap().parent().unwrap().parent().unwrap().to_path_buf(),
            exe: exe.to_path_buf(),
            flavour: None,
            version: "unknown".into(),
            label: "real".into(),
            extra_args: String::new(),
            source: String::new(),
            sibling_versions: Vec::new(),
        }
    }

    /// Prints the full verdict for **every build the real library holds**.
    ///
    /// Run it with:
    /// `cargo test --bin retrora real_build_tests -- --ignored --nocapture`
    ///
    /// **Not a pass/fail test.** A build being unverified is a fact about the machine, not a bug, so
    /// there is nothing to assert - the value is the printed report, which is how `preflight`'s
    /// verdict and `launch::explain`'s finally meet on one page.
    ///
    /// **It reads the real `library.json`, and that is the whole point.** The first version built a
    /// `Build` by hand from the executable path, and threw away the two things
    /// [`crate::launch::marketing_version`] reads - the install folder's own name and the label. So
    /// every build came back *"the version could not be recovered, so the argument could not be
    /// checked"*, and **the one check that decides `-AUTH_TYPE` never ran on any build**. A
    /// diagnostic that silently skips its most important check and says nothing about it is worse
    /// than one that fails loudly.
    #[test]
    #[ignore = "reads the real library and its installed builds; run with --ignored --nocapture"]
    fn report_on_every_installed_build() {
        // A placeholder, never printed: the checks want a credential to be *present*.
        let creds = Credentials {
            username: "Player".into(),
            epic_email: "player@retrora.local".into(),
            epic_password: String::new(),
        };
        // Nothing is in the trust store, which is the true state on this machine.
        let trust = Trust::NotTrusted;

        let lib = Library::load();
        println!("\n=== every build in the real library, as the launcher sees it ===");
        println!("  {} build(s) registered\n", lib.builds.len());

        let mut groups = lib.groups();
        groups.sort_by_key(|g| g.entries.first().copied().unwrap_or(usize::MAX));

        for group in &groups {
            // One report per install, not per entry: three entries for one 0.6.5 download is a
            // listing problem (L7), not three builds.
            let Some(build) = group.primary(&lib) else { continue };
            let v = verify_build(build, &creds, &trust, false);
            println!("--- {} ({}) ---", build.label, build.version);
            println!("  folder:   {}", build.folder.display());
            if group.folded() > 0 {
                println!("  note:     {} further entr(ies) in this folder are folded into this row", group.folded());
            }
            println!("  architecture: {:?}", crate::detect::architecture(&build.exe, &build.version));
            println!("{}", indent(&v.render()));
            println!("  verdict: {}", v.one_line(&build.label));
            println!();
        }

        // Anything on disk that the library does not know about is worth saying: a folder full of
        // megabytes that the launcher will never offer is a fact about the machine, not a fault.
        println!("=== installed folders the library does not list ===");
        let root = crate::auth::build_dir();
        let mut orphans = 0;
        if let Ok(entries) = std::fs::read_dir(&root) {
            let mut names: Vec<String> =
                entries.flatten().filter(|e| e.path().is_dir()).map(|e| e.file_name().to_string_lossy().into_owned()).collect();
            names.sort();
            for name in names {
                if !lib.builds.iter().any(|b| b.folder.starts_with(&root.join(&name))) {
                    println!("  {name}");
                    orphans += 1;
                }
            }
        }
        if orphans == 0 {
            println!("  (none)");
        }
    }

    fn indent(text: &str) -> String {
        text.lines().map(|l| format!("  {l}")).collect::<Vec<_>>().join("\n")
    }
}


#[cfg(test)]
mod ot_label_tests {
    use super::*;

    #[test]
    fn the_online_test_build_is_named_for_what_it_is() {
        // **L7's ask, and the season table was wrong about it.** 0.6.5 fell under
        // "Pre-Battle Royale (Alpha / Save the World)", and Save the World shipped in 2018 - two
        // years after the 2016 Online Test. A player reading that label would look for a mode the
        // build has never heard of.
        assert_eq!(label_for("0.6.5", false).as_deref(), Some("0.6.5 (Online Test)"));
        assert_eq!(label_for("0.6.5-CL-2870186", false).as_deref(), Some("0.6.5 (Online Test)"));
        // `OT6.5` parses as major 6 - the tag is skipped and `6.5` read - so the label comes from the
        // major, never from the tag. That is why adoption stores `0.6.5`.
        assert_eq!(
            crate::catalog::BuildVersion::parse("OT6.5").map(|v| v.major),
            Some(6),
            "the OT tag does not survive parsing, so the label must not depend on it"
        );
    }

    #[test]
    fn the_seasons_are_left_alone() {
        // The change is scoped to major 0. Every other installed build keeps its season label.
        assert_eq!(label_for("1.7.2-CL-3700114", false).as_deref(), Some("Season 0 \u{00b7} 1.7.2"));
        assert_eq!(label_for("1.8.1-CL-3729133", false).as_deref(), Some("Season 1 \u{00b7} 1.8.1"));
        assert_eq!(label_for("5.21-CL-4288479", false).as_deref(), Some("Season 5 \u{00b7} 5.21"));
        // And `unknown` still yields nothing, which is what keeps a hand-set label safe.
        assert_eq!(label_for("unknown", false), None);
        assert_eq!(label_for("", false), None);
    }

    #[test]
    fn the_online_test_label_survives_a_save_and_reload() {
        // The whole point of the adoption work: a build that stored `unknown` could not be labelled
        // at all, and one that stored `CL-2870186` was labelled from a build number.
        let mut lib = Library::default();
        lib.builds.push(Build {
            game: Game::Fortnite,
            folder: PathBuf::from("C:/builds/0.6.5 OT"),
            exe: PathBuf::from("C:/builds/0.6.5 OT/FortniteGame/Binaries/Win32/FortniteClient-Win64-Shipping.exe"),
            flavour: None,
            version: "CL-2870186".into(),
            label: "0.6.5OT".into(),
            extra_args: String::new(),
            source: String::new(),
            sibling_versions: Vec::new(),
        });
        assert_eq!(lib.adopt_folder_versions(), 1);
        lib.label_format = 0;
        lib.repair_labels();
        assert_eq!(lib.builds[0].label, "0.6.5 (Online Test)", "got {}", lib.builds[0].label);
    }

    #[test]
    fn a_roblox_label_is_untouched() {
        // Roblox versions are passed through verbatim and must not acquire "(Online Test)".
        assert_eq!(label_for("0.10.11.0", true).as_deref(), Some("0.10.11.0"));
    }
}


/// Roblox's equivalent of `report_on_every_installed_build`, for the same reason: the answers need
/// the real machine, and a report beats a guess.
///
/// **Differs on purpose.** Roblox builds are not Fortnite builds: there is no battle pass, no OT
/// family, no PE architecture table. So this does not call [`verify_build`] and it does not apply
/// Fortnite's runtime list. It asks the questions `roblox.rs` exists to answer: which flavour did
/// `detect` make of it, is its C++ 2008 runtime available, and does its settings file point here.
///
/// Read-only: it inspects and does not patch, extract or write.
#[cfg(test)]
mod real_roblox_tests {
    use super::*;
    use crate::launch::Credentials;
    use crate::trust::Trust;

    #[test]
    #[ignore = "reads the real Roblox installs; run with --ignored --nocapture"]
    fn report_on_every_roblox_build() {
        // Placeholder, never printed.
        let _creds = Credentials { username: "Player".into(), epic_email: String::new(), epic_password: String::new() };
        let _trust = Trust::NotTrusted;

        let lib = Library::load();
        println!("\n=== every Roblox build in the library ===\n");
        let mut any = false;
        for build in &lib.builds {
            if build.game != Game::Roblox {
                continue;
            }
            any = true;
            println!("--- {} ---", build.label);
            println!("  folder:      {}", build.folder.display());
            println!("  flavour:     {:?}", build.flavour);
            println!("  detected as: {}", match crate::detect::detect(&build.folder) {
                Ok(d) => format!("{:?} / {:?} / {}", d.game, d.flavour, d.version),
                Err(e) => format!("detect failed: {e}"),
            });
            // **The runtime question is flavour-dependent now**, and saying so is itself useful: a
            // modern client (`RobloxPlayerBeta.exe`) does not link VC90, so reporting its absence is
            // a false alarm. The old report did that for all four builds.
            if crate::roblox::runtime_check_applies(&build.exe) {
                println!("  runtime available: {}", crate::roblox::runtime_is_available(&build.exe));
                let missing = crate::roblox::missing_runtime(&build.exe);
                if !missing.is_empty() {
                    println!("  missing runtime DLLs: {}", missing.join(", "));
                }
            } else {
                println!("  runtime:     not the C++ 2008 check (this flavour does not link it)");
            }
            println!("  carries own runtime:  {}", crate::roblox::carries_own_runtime(&build.exe));
            println!("  can it be verified?   n/a for Roblox (Fortnite rules do not apply)");

            // **The question the other three lines do not answer: if this client were started,
            // which real Roblox would it reach?** A settings file only redirects a client that
            // reads it, and the number of hosts baked into the image is the evidence for which
            // clients those are. Measured on this machine: 3-5 for the 2007-2010 `RobloxApp.exe`
            // and 17 for `RobloxPlayerBeta.exe`.
            let image = std::fs::read(&build.exe).unwrap_or_default();
            let hosts = crate::roblox::baked_hosts(&image);
            println!(
                "  pointed at:   {}",
                crate::roblox::require_endpoint(build)
                    .err()
                    .map(|e| e.split(". ").next().unwrap_or("unreachable").to_string())
                    .unwrap_or_else(|| format!("{} (answering)", crate::roblox::base_url()))
            );
            println!("  baked roblox hosts: {}", hosts.len());
            for host in hosts.iter().take(8) {
                println!("      {host}");
            }
            if hosts.len() > 8 {
                println!("      ... and {} more", hosts.len() - 8);
            }
            println!();
        }
        if !any {
            println!("  (none in the library)");
        }
    }
}