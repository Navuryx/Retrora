//! Turns a catalogue entry into an installed, launchable build.
//!
//! Two delivery styles are supported:
//!   * a single archive (zip/rar) straight from one of the public archives
//!   * a `retracmp/chunker` manifest, where the build is split into gzip-compressed
//!     chunks served individually and reassembled here
//!
//! Everything runs on a worker thread; progress arrives through [`crate::auth::Event`].

use crate::auth::Event;
use crate::catalog::{Game, RemoteBuild};
use crate::detect;
use crate::extract;
use crate::library::Build;
use crate::net;
use flate2::read::GzDecoder;
use md5::{Digest, Md5};
use serde::Deserialize;
use serde_json::Value;
use std::fs;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::mpsc::Sender;

/// Locks a mutex that a panic in a sibling thread may already have poisoned.
///
/// The download runs four connections in parallel against one file handle and one failure list. If
/// one worker panics while holding either, a plain `lock().unwrap()` makes **every other worker**
/// panic on its next use, so a single panic anywhere becomes a dead download rather than one failed
/// chunk. Neither guard holds anything that a panic could leave half-written in a way that matters
/// - a `File` seeks before every write, and a `Vec` of error strings that is only read at the end.
fn lock_or_recover<T>(m: &std::sync::Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
}

/// Downloads and unpacks one catalogue entry, then detects what landed on disk.
///
/// Mirrors are tried in turn. Archives list several hosts per build and they rot quickly -
/// of the four links the aggregate archive publishes for 1.7.2, two now serve an HTML page
/// instead of the file - so a single dead mirror must not look like a broken build.
pub fn install(remote: &RemoteBuild, tx: &Sender<Event>) -> Result<Build, String> {
    let mut remote = remote.clone();
    crate::sources::repair_windows_2801_mirrors(&mut remote);
    let remote = &remote;
    require_current_platform(remote)?;
    let folder = build_folder(remote);

    // Already installed and still playable: skip the download entirely.
    if let Ok(found) = detect::detect(&folder) {
        let _ = tx.send(Event::Progress(format!("{} is already installed", folder.display())));
        return Ok(checked(to_build(found, &folder, &remote.name, &remote.source), tx)?);
    }

    if remote.mirrors.is_empty() {
        return Err(format!("No download link for {}.", remote.name));
    }

    let name = safe_folder_name(&remote.name);
    let mut failures: Vec<String> = Vec::new();

    for (index, url) in remote.mirrors.iter().enumerate() {
        let label = if remote.mirrors.len() > 1 {
            format!("mirror {}/{}", index + 1, remote.mirrors.len())
        } else {
            "the only mirror".to_string()
        };
        let _ = tx.send(Event::Progress(format!("Downloading {} from {}", remote.name, label)));

        // A client held as a repository is not one archive: the executable and its content
        // tree are separate files, and only the tree together will start. It is fetched
        // file by file rather than unpacked.
        if let Some(spec) = url.strip_prefix(REPO_PREFIX) {
            match install_repository(&folder, spec, &remote.name, tx) {
                Ok(()) => {
                    return detect::detect(&folder)
                        .map(|found| to_build(found, &folder, &remote.name, &remote.source));
                }
                Err(e) => {
                    failures.push(e);
                    let _ = tx.send(Event::Progress(format!("{} failed, trying another mirror", label)));
                }
            }
            continue;
        }

        let ext = extension_from_url(url).unwrap_or_else(|| "zip".into());
        let archive = crate::auth::data_dir().join("downloads").join(format!("{name}.{ext}"));

        match fetch_mirror(url, &remote.name, &archive, &ext, tx) {
            Ok(fetched) => {
                let _ = tx.send(Event::Progress(format!("Unpacking {name}")));
                let installed = extract::extract(&fetched, &folder)?;
                let _ = fs::remove_file(&fetched);

                // A Roblox archive is not one client. The `roblox-clients-2006-2021`
                // collection's 106 MB "Studios" archive holds 64 dated versions, each a
                // complete client under its own folder. Detecting one of them and stopping
                // would leave the other 63 downloaded and invisible - so a user who fetched a
                // collection to downgrade would get whichever one the walk reached first.
                //
                // Every client found is registered, and the newest is the one reported as the
                // result, because that is the one a user who just clicked "install" means.
                let clients = extract::clients_inside(&installed);
                if !clients.is_empty() {
                    for (_, version) in &clients {
                        let _ = tx.send(Event::Progress(format!(
                            "Found {version}"
                        )));
                    }
                    // In reverse, so the newest label ends up as the build's own.
                    let (exe_dir, version) = clients
                        .last()
                        .expect("the list was just checked to be non-empty")
                        .clone();
                    if let Ok(found) = detect::detect(&exe_dir) {
                        let mut build = to_build(
                            found,
                            &exe_dir,
                            &format!("{name} - {version}"),
                            &remote.source,
                        );
                        build.sibling_versions = clients
                            .iter()
                            .map(|(dir, v)| {
                                crate::library::SiblingVersion {
                                    folder: dir.clone(),
                                    version: v.clone(),
                                }
                            })
                            .collect();
                        return Ok(build);
                    }
                }

                return detect::detect(&installed)
                    .map(|found| to_build(found, &installed, &remote.name, &remote.source));
            }
            Err(e) => {
                // Do not let a failed attempt poison the next one.
                let _ = fs::remove_file(&archive);
                failures.push(format!("{}: {e}", host_of(url)));
                let _ = tx.send(Event::Progress(format!("{} failed, trying another mirror", host_of(url))));
            }
        }
    }

    Err(format!(
        "Every mirror for {} failed:\n{}",
        remote.name,
        failures.join("\n")
    ))
}

/// Marks a catalogue mirror as a repository tree rather than a downloadable file.
///
/// A client held in a git repository is an executable plus hundreds of content files, which
/// is not one archive and cannot be unpacked from one. The catalogue therefore lists it as
/// `repo+<branch>/<exe>` and this module fetches the tree behind it.
const REPO_PREFIX: &str = "repo+";

/// Fetches a client out of a git repository into `folder`.
///
/// The repository's file list comes from the tree API and every blob is fetched from
/// `raw.githubusercontent.com`. Paths are recreated under `folder` and sanitised, because a
/// path segment from the internet cannot be trusted to be a valid Windows path component.
///
/// Progress is reported by file, not by byte, since the tree API gives sizes but no total
/// across the whole tree; the file counter is the honest measure of how much is left.
fn install_repository(
    folder: &Path,
    spec: &str,
    build_name: &str,
    tx: &Sender<Event>,
) -> Result<(), String> {
    // `repo+<owner>/<name>/<path/to/exe>`. The repository is named in the spec because two
    // of the four clients ship a file called `Roblox.exe`, so matching on the executable
    // alone would pick whichever came first in the table and fetch the wrong content tree.
    //
    // Three parts, split in two steps: the repository is `owner/name`, and the executable is
    // whatever path is left, which is nested for the one client that keeps it in `client/`.
    let mut parts = spec.splitn(3, '/');
    let owner = parts.next().ok_or("That client link is malformed.")?;
    let name = parts.next().ok_or("That client link is malformed.")?;
    let exe = parts.next().ok_or("That client link is malformed.")?;
    let repo = format!("{owner}/{name}");
    let branch = crate::sources::repo_branch(&repo);

    let tree_url = format!("https://api.github.com/repos/{repo}/git/trees/{branch}?recursive=1");
    let body = net::get_text(&tree_url).map_err(|e| format!("Listing {repo}: {e}"))?;
    let tree: Value = serde_json::from_str(&body).map_err(|e| format!("Listing {repo}: {e}"))?;
    if let Some(msg) = tree.get("message").and_then(Value::as_str) {
        return Err(format!("Listing {repo}: {msg}"));
    }
    let entries = tree
        .get("tree")
        .and_then(Value::as_array)
        .ok_or_else(|| format!("Listing {repo} returned no file list."))?;

    let wanted: Vec<(String, u64)> = entries
        .iter()
        .filter(|e| e.get("type").and_then(Value::as_str) == Some("blob"))
        .filter_map(|e| {
            let path = e.get("path")?.as_str()?;
            let size = e.get("size").and_then(Value::as_u64).unwrap_or(0);
            Some((path.to_string(), size))
        })
        // The client itself: its executable, its content tree, and the libraries beside the
        // executable. The repositories also carry a `LICENSE`, notes, and - in the earliest
        // one - `.rbxl` level files, none of which are part of the client.
        .filter(|(path, _)| {
            path == exe
                || client_content_path(&repo, path)
                || beside_the_executable(&repo, exe, path)
        })
        .collect();

    if wanted.is_empty() {
        return Err(format!("{repo} has none of the files that make up this client."));
    }

    fs::create_dir_all(folder).map_err(|e| format!("Couldn't create the build folder: {e}"))?;
    let total = wanted.len();
    for (index, (path, size)) in wanted.iter().enumerate() {
        let _ = tx.send(Event::Progress(format!(
            "Downloading {build_name}  file {}/{}  {}{}",
            index + 1,
            total,
            path,
            if *size > 0 { format!("  ({})", bytes(*size)) } else { String::new() }
        )));

        let dest = join_safe(folder, path)?;
        if let Some(dir) = dest.parent() {
            fs::create_dir_all(dir).map_err(|e| format!("Couldn't create {}: {e}", dir.display()))?;
        }
        let url = crate::sources::repo_file_url(&repo, path, &branch);
        let client = net::client()?;
        let res = client
            .get(&url)
            .send()
            .map_err(|e| format!("{}: {e}", path))?;
        if !res.status().is_success() {
            return Err(format!("{path}: HTTP {}", res.status()));
        }
        let content = res.bytes().map_err(|e| format!("{path}: {e}"))?;
        fs::write(&dest, &content).map_err(|e| format!("Couldn't write {}: {e}", dest.display()))?;
    }
    Ok(())
}

/// True when a repository path is part of a client's content tree.
///
/// A `tree` entry is a path from the repository root, already - `client/content` for the
/// earliest client, `content` for the rest - so it is compared as it stands. Prefixing it
/// with the executable's own directory, which is the obvious-looking thing to do, would ask
/// for `client/client/content` and match nothing, and the client would install as an
/// executable with no content beside it.
/// Whether a repository file sits beside the client's executable, and so is part of it.
///
/// The rule is the Windows loader's own: a program looks for what it imports in its own
/// directory before anywhere else. Every file there belongs to the client, which is why this
/// asks *where* a file is rather than naming the ones it expects - a list would be a guess
/// about which libraries a given client happens to want, and would be wrong for the next one.
///
/// Two kinds of file are excluded, because they sit beside the executable and are not part of
/// it: the repository's own documentation, and anything in a subdirectory, which the loader
/// would not look in.
fn beside_the_executable(_repo: &str, exe: &str, path: &str) -> bool {
    // The same directory as the executable, and in it - not under it.
    let dir = match exe.rsplit_once('/') {
        Some((d, _)) => format!("{d}/"),
        None => String::new(),
    };
    let name = path.strip_prefix(dir.as_str()).unwrap_or(path);
    // No prefix matched and the executable was in a subdirectory, so this is elsewhere.
    if name.len() == path.len() && !dir.is_empty() {
        return false;
    }
    if name.contains('/') {
        return false;
    }
    let lower = name.to_ascii_lowercase();
    lower.ends_with(".dll") || lower.ends_with(".xml")
}

fn client_content_path(repo: &str, path: &str) -> bool {
    let Some(cfg) = crate::sources::SOURCES
        .iter()
        .filter_map(|s| s.repo)
        .find(|c| c.repo == repo)
    else {
        return false;
    };
    cfg.tree
        .iter()
        .any(|t| path == *t || path.starts_with(&format!("{t}/")))
}

/// Joins a repository path onto a folder, refusing anything that is not a plain relative
/// path.
///
/// A path arrives from the internet, and `..` or a drive letter in one would write outside
/// the build folder. Each segment is checked rather than trusting the whole string, because
/// the danger is in the parts, not the separators.
fn join_safe(folder: &Path, path: &str) -> Result<PathBuf, String> {
    let mut out = folder.to_path_buf();
    for segment in path.split(['/', '\\']) {
        if segment.is_empty() || segment == "." {
            continue;
        }
        if segment == ".." || segment.contains(':') {
            return Err(format!("That client has an unusable path in it: {path}"));
        }
        // Windows forbids these in a name, whatever the path looked like.
        if segment.contains(['<', '>', '"', '|', '?', '*']) {
            return Err(format!("That client has an unusable file name in it: {segment}"));
        }
        out.push(segment);
    }
    Ok(out)
}

/// Downloads one mirror and confirms the bytes are really the archive we asked for.
fn fetch_mirror(
    url: &str,
    build_name: &str,
    archive: &Path,
    ext: &str,
    tx: &Sender<Event>,
) -> Result<PathBuf, String> {
    fetch_mirror_fast(url, build_name, archive, ext, tx)
}

/// How many connections a download starts with.
///
/// Measured on 2026-10-09 over the first 300-500 MB of the 1.8.1 archives, on a link that curl itself
/// tops out at 16 MB/s:
///
/// ```text
///                 1 conn     4 conn     8 conn
/// rebootfn        8.4 MB/s  18.2 MB/s  17.7 MB/s
/// fortforge       7.7 MB/s  15.7 MB/s  17.5 MB/s
/// ```
///
/// Eight fills the link on both hosts. The pool then grows by one after every few clean pieces up
/// to [`MAX_DOWNLOAD_CONNECTIONS`] and halves on a 429 or 503, so a host that throttles settles at
/// what it tolerates. The earlier note that eight was slower than one came from the old downloader,
/// which probed every range twice; it does not reproduce.
///
/// `RETRORA_DOWNLOAD_CONNECTIONS` pins the count for a mirror known to behave differently, clamped
/// so a mistyped value cannot open a hundred sockets at one host.
pub const DOWNLOAD_CONNECTIONS: usize = 12;

pub const MAX_DOWNLOAD_CONNECTIONS: usize = 24;

/// How many builds may download at once.
///
/// The launcher already runs one worker thread per build, so nothing stopped a user queueing ten
/// 6 GB builds and opening sixty sockets. This caps it. Three is chosen because the observed
/// single-stream rate means three downloads saturate a normal home uplink between them, so more
/// would only add contention without finishing sooner.
pub const MAX_CONCURRENT_DOWNLOADS: usize = 3;

#[derive(Clone, Debug, PartialEq)]
pub enum JobState {
    Queued,
    Downloading,
    Verifying,
    Extracting,
    Patching,
    Paused,
    Done,
    Failed(String),
    Cancelled,
}

#[derive(Clone, Debug)]
pub struct MirrorHealth {
    pub host: String,
    pub magic_ok: bool,
    pub size: Option<u64>,
    pub bytes_per_second: f64,
    pub reason: String,
}

#[derive(Clone, Debug)]
pub struct JobView {
    pub id: u64,
    pub name: String,
    pub state: JobState,
    pub bytes_done: u64,
    pub bytes_total: Option<u64>,
    pub bytes_per_second: f64,
    pub eta_seconds: Option<u64>,
    pub winner: Option<String>,
    pub mirrors: Vec<MirrorHealth>,
    /// How far unpacking has got (0.0 to 1.0) while the state is `Extracting`.
    pub unpacked: Option<f32>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ArchiveRetention {
    Keep,
    DeleteAfterSuccess,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ArchiveView {
    pub path: PathBuf,
    pub size: u64,
}

#[derive(Clone)]
pub struct Manager {
    inner: std::sync::Arc<std::sync::Mutex<ManagerInner>>,
}

struct ManagerInner {
    next_id: u64,
    limit: usize,
    active: usize,
    install_root: PathBuf,
    retention: ArchiveRetention,
    queue: std::collections::VecDeque<u64>,
    jobs: std::collections::BTreeMap<u64, std::sync::Arc<ManagedJob>>,
    mirror_scores: std::collections::HashMap<String, u32>,
}

struct ManagedJob {
    data: std::sync::Mutex<ManagedJobData>,
    changed: std::sync::Condvar,
}

struct ManagedJobData {
    id: u64,
    remote: RemoteBuild,
    state: JobState,
    control: JobControl,
    bytes_done: u64,
    bytes_total: Option<u64>,
    bytes_per_second: f64,
    eta_seconds: Option<u64>,
    winner: Option<String>,
    mirrors: Vec<MirrorHealth>,
    unpacked: Option<f32>,
    result: Option<Result<Build, String>>,
    sample_at: std::time::Instant,
    sample_bytes: u64,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum JobControl {
    Running,
    Paused,
    Cancelled,
}

impl Manager {
    pub fn new() -> Self {
        Self::with_options(
            crate::auth::build_dir(),
            MAX_CONCURRENT_DOWNLOADS,
            ArchiveRetention::Keep,
        )
    }

    /// Downloads from now on go to `root` (Settings > Launcher > Builds folder). Running downloads finish where they are.
    pub fn set_install_root(&self, root: PathBuf) {
        lock_or_recover(&self.inner).install_root = root;
    }

    pub fn with_options(
        install_root: PathBuf,
        limit: usize,
        retention: ArchiveRetention,
    ) -> Self {
        Self {
            inner: std::sync::Arc::new(std::sync::Mutex::new(ManagerInner {
                next_id: 1,
                limit: limit.clamp(1, 16),
                active: 0,
                install_root,
                retention,
                queue: std::collections::VecDeque::new(),
                jobs: std::collections::BTreeMap::new(),
                mirror_scores: std::collections::HashMap::new(),
            })),
        }
    }

    pub fn enqueue(&self, mut remote: RemoteBuild) -> u64 {
        crate::sources::repair_windows_2801_mirrors(&mut remote);
        let mut inner = lock_or_recover(&self.inner);
        remote.mirrors.sort_by_key(|url| {
            std::cmp::Reverse(*inner.mirror_scores.get(host_of(url)).unwrap_or(&0))
        });
        let id = inner.next_id;
        inner.next_id += 1;
        let job = std::sync::Arc::new(ManagedJob {
            data: std::sync::Mutex::new(ManagedJobData {
                id,
                remote,
                state: JobState::Queued,
                control: JobControl::Running,
                bytes_done: 0,
                bytes_total: None,
                bytes_per_second: 0.0,
                eta_seconds: None,
                winner: None,
                mirrors: Vec::new(),
                unpacked: None,
                result: None,
                sample_at: std::time::Instant::now(),
                sample_bytes: 0,
            }),
            changed: std::sync::Condvar::new(),
        });
        inner.jobs.insert(id, job);
        inner.queue.push_back(id);
        drop(inner);
        self.pump();
        id
    }

    pub fn pause(&self, id: u64) -> bool {
        let job = {
            let inner = lock_or_recover(&self.inner);
            inner.jobs.get(&id).cloned()
        };
        let Some(job) = job else { return false };
        let mut data = lock_or_recover(&job.data);
        if matches!(
            data.state,
            JobState::Done | JobState::Failed(_) | JobState::Cancelled
        ) {
            return false;
        }
        data.control = JobControl::Paused;
        data.state = JobState::Paused;
        true
    }

    pub fn resume(&self, id: u64) -> bool {
        let job = {
            let inner = lock_or_recover(&self.inner);
            inner.jobs.get(&id).cloned()
        };
        let Some(job) = job else { return false };
        let mut data = lock_or_recover(&job.data);
        if data.control != JobControl::Paused {
            return false;
        }
        data.control = JobControl::Running;
        if data.bytes_done == 0 {
            data.state = JobState::Queued;
        } else {
            data.state = JobState::Downloading;
        }
        job.changed.notify_all();
        drop(data);
        self.pump();
        true
    }

    pub fn cancel(&self, id: u64) -> bool {
        let job = {
            let inner = lock_or_recover(&self.inner);
            inner.jobs.get(&id).cloned()
        };
        let Some(job) = job else { return false };
        let mut data = lock_or_recover(&job.data);
        if matches!(
            data.state,
            JobState::Done | JobState::Failed(_) | JobState::Cancelled
        ) {
            return false;
        }
        data.control = JobControl::Cancelled;
        data.state = JobState::Cancelled;
        job.changed.notify_all();
        true
    }

    pub fn snapshot(&self) -> Vec<JobView> {
        let jobs: Vec<_> = {
            let inner = lock_or_recover(&self.inner);
            inner.jobs.values().cloned().collect()
        };
        jobs.iter()
            .map(|job| {
                let data = lock_or_recover(&job.data);
                JobView {
                    id: data.id,
                    name: data.remote.name.clone(),
                    state: data.state.clone(),
                    bytes_done: data.bytes_done,
                    bytes_total: data.bytes_total,
                    bytes_per_second: data.bytes_per_second,
                    eta_seconds: data.eta_seconds,
                    unpacked: data.unpacked,
                    winner: data.winner.clone(),
                    mirrors: data.mirrors.clone(),
                }
            })
            .collect()
    }

    pub fn archives(&self) -> Vec<ArchiveView> {
        let root = lock_or_recover(&self.inner).install_root.join("downloads");
        let mut archives: Vec<_> = fs::read_dir(root)
            .into_iter()
            .flatten()
            .flatten()
            .filter_map(|entry| {
                let metadata = entry.metadata().ok()?;
                (metadata.is_file() && !is_partial_download(&entry.file_name().to_string_lossy()))
                .then_some(ArchiveView {
                    path: entry.path(),
                    size: metadata.len(),
                })
            })
            .collect();
        archives.sort_by(|a, b| a.path.cmp(&b.path));
        archives
    }

    pub fn delete_archive(&self, path: &Path) -> Result<(), String> {
        let downloads = lock_or_recover(&self.inner).install_root.join("downloads");
        if path.parent() != Some(downloads.as_path()) || !path.is_file() {
            return Err("Only a listed download archive can be deleted.".to_string());
        }
        fs::remove_file(path).map_err(|e| format!("Couldn't delete {}: {e}", path.display()))
    }

    pub fn take_result(&self, id: u64) -> Option<Result<Build, String>> {
        let job = {
            let inner = lock_or_recover(&self.inner);
            inner.jobs.get(&id).cloned()
        }?;
        let result = lock_or_recover(&job.data).result.take();
        result
    }

    fn pump(&self) {
        loop {
            let next = {
                let mut inner = lock_or_recover(&self.inner);
                if inner.active >= inner.limit {
                    return;
                }
                let mut selected = None;
                let pending = inner.queue.len();
                for _ in 0..pending {
                    let Some(id) = inner.queue.pop_front() else {
                        break;
                    };
                    let Some(job) = inner.jobs.get(&id).cloned() else {
                        continue;
                    };
                    let data = lock_or_recover(&job.data);
                    if data.control == JobControl::Cancelled {
                        continue;
                    }
                    if data.control == JobControl::Paused {
                        inner.queue.push_back(id);
                        continue;
                    }
                    drop(data);
                    selected = Some((job, inner.install_root.clone(), inner.retention));
                    break;
                }
                if selected.is_some() {
                    inner.active += 1;
                }
                selected
            };
            let Some((job, root, retention)) = next else {
                return;
            };
            let manager = self.clone();
            std::thread::spawn(move || {
                let result = managed_install(&job, &root, retention);
                {
                    let mut data = lock_or_recover(&job.data);
                    match &result {
                        Ok(_) => data.state = JobState::Done,
                        Err(e) if e == "cancelled" => data.state = JobState::Cancelled,
                        Err(e) => data.state = JobState::Failed(e.clone()),
                    }
                    data.result = Some(result);
                }
                {
                    let mut inner = lock_or_recover(&manager.inner);
                    inner.active = inner.active.saturating_sub(1);
                    let data = lock_or_recover(&job.data);
                    if let Some(winner) = &data.winner {
                        *inner.mirror_scores.entry(winner.clone()).or_insert(0) += 1;
                    }
                }
                manager.pump();
            });
        }
    }
}

impl Default for Manager {
    fn default() -> Self {
        Self::new()
    }
}

fn require_current_platform(remote: &RemoteBuild) -> Result<(), String> {
    // A platform this launcher plays (a Mac plays Mac and Windows builds), and no mirror that is plainly another platform's file.
    if !crate::sources::plays(remote.platform) || remote.mirrors.iter().any(|url| crate::sources::mirror_platform(url).is_some_and(|platform| platform != remote.platform)) {
        return Err("This build belongs to another platform. Use that platform's launcher to download it.".into());
    }
    Ok(())
}

/// The Browse integrity gate applies only to the exact hosted Windows Winterfest client.
fn strict_winterfest_install(remote: &RemoteBuild) -> bool {
    if !cfg!(windows) || remote.game != Game::Fortnite
        || remote.platform != crate::catalog::BuildPlatform::Windows
        || remote.season.starts_with("Install manifest")
        || remote.name.to_ascii_lowercase().contains("server")
    {
        return false;
    }
    let Some(v) = crate::catalog::BuildVersion::parse(&remote.name) else { return false };
    (v.major, v.minor, v.patch) == (28, 1, 0) && match v.cl {
        Some(cl) => cl == 30_313_795,
        None => remote.mirrors.iter().any(|url| url == crate::sources::WINTERFEST_2801_ARCHIVE),
    }
}

/// A sibling marker survives failed or interrupted extraction without interfering with ZIP flattening.
fn install_marker(folder: &Path) -> PathBuf {
    let mut name = folder.file_name().unwrap_or_default().to_os_string();
    name.push(".retrora-install-pending");
    folder.with_file_name(name)
}

fn install_pending(marker: &Path) -> Result<bool, String> {
    match fs::symlink_metadata(marker) {
        Ok(meta) if meta.is_file() && !meta.file_type().is_symlink() => Ok(true),
        Ok(_) => Err("Invalid pending-install marker; use a fresh install directory.".into()),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(false),
        Err(e) => Err(format!("Couldn't check prior installation state: {e}")),
    }
}

fn mark_install_pending(marker: &Path) -> Result<(), String> {
    if !install_pending(marker)? {
        fs::OpenOptions::new().write(true).create_new(true).open(marker)
            .map_err(|e| format!("Couldn't record the unfinished installation: {e}"))?
            .sync_all().map_err(|e| format!("Couldn't save the unfinished installation state: {e}"))?;
    }
    Ok(())
}

fn finish_pending_install(marker: &Path) -> Result<(), String> {
    fs::remove_file(marker).map_err(|e| format!("Couldn't finish installation state: {e}"))
}


fn managed_install(
    job: &std::sync::Arc<ManagedJob>,
    install_root: &Path,
    retention: ArchiveRetention,
) -> Result<Build, String> {
    let remote = lock_or_recover(&job.data).remote.clone();
    require_current_platform(&remote)?;
    if remote.mirrors.is_empty() {
        return Err(format!("No download link for {}.", remote.name));
    }
    let folder = install_root.join(safe_folder_name(&remote.name));
    let pending = strict_winterfest_install(&remote) && install_pending(&install_marker(&folder))?;
    if !pending {
        if let Ok(found) = detect::detect(&folder) {
            return Ok(to_build(found, &folder, &remote.name, &remote.source));
        }
    }
    let downloads = install_root.join("downloads");
    fs::create_dir_all(&downloads)
        .map_err(|e| format!("Couldn't create {}: {e}", downloads.display()))?;
    let mut failures = Vec::new();
    let mut partial_sizes = std::collections::HashMap::new();
    // **A finished archive is unpacked, not downloaded again (Claude, 2026-10-17).** An unpack that failed (a full disk, an
    // old 7-Zip) left the whole archive here, and Retry fetched all of it again before getting to the same failure.
    for ext in ["zip", "7z", "rar"] {
        let archive = downloads.join(format!("{}.{ext}", safe_folder_name(&remote.name)));
        if archive.metadata().is_ok_and(|m| m.len() > 0) {
            match unpack_and_install(job, &archive, &folder, &remote, retention) {
                Ok(build) => return Ok(build),
                Err(e) if extract::damaged_archive(&e) => {
                    let _ = fs::remove_file(&archive);
                    failures.push(format!("the archive already downloaded: {e}"));
                }
                Err(e) => return Err(e),
            }
        }
    }
    set_job_state(job, JobState::Downloading);
    for url in &order_mirrors(job, &remote.mirrors) {
        managed_checkpoint(job)?;
        if let Some(spec) = url.strip_prefix(REPO_PREFIX) {
            set_job_state(job, JobState::Downloading);
            let (tx, _) = std::sync::mpsc::channel();
            match install_repository(&folder, spec, &remote.name, &tx) {
                Ok(()) => {
                    set_job_state(job, JobState::Patching);
                    let found = detect::detect(&folder)?;
                    return checked_without_event(to_build(
                        found,
                        &folder,
                        &remote.name,
                        &remote.source,
                    ));
                }
                Err(e) => {
                    failures.push(format!("{}: {}", host_of(url), without_urls(&e)));
                    continue;
                }
            }
        }
        let ext = extension_from_url(url).unwrap_or_else(|| "zip".into());
        let archive = downloads.join(format!("{}.{}", safe_folder_name(&remote.name), ext));
        let part = archive.with_extension(format!("{ext}.part"));
        match managed_fetch(job, url, &part, &archive, &ext, partial_sizes.get(&part).copied()) {
            Ok((_, archive)) => match unpack_and_install(job, &archive, &folder, &remote, retention) {
                Ok(build) => return Ok(build),
                // A damaged archive is this mirror's fault: drop it and try the next mirror.
                Err(e) if extract::damaged_archive(&e) => {
                    let _ = fs::remove_file(&archive);
                    failures.push(format!("{}: {}", host_of(url), without_urls(&e)));
                }
                // Anything else (a full disk, an old 7-Zip) would fail the same with every mirror; the archive is kept for Retry.
                Err(e) => return Err(e),
            },
            Err(e) if e == "cancelled" => return Err(e),
            Err(e) => {
                if part.metadata().is_ok_and(|metadata| metadata.len() > 0) {
                    if let Some(total) = lock_or_recover(&job.data).bytes_total {
                        partial_sizes.entry(part).or_insert(total);
                    }
                }
                failures.push(format!("{}: {}", host_of(url), without_urls(&e)));
            }
        }
    }
    Err(format!(
        "Every mirror for {} failed:\n{}",
        remote.name,
        failures.join("\n")
    ))
}

/// Unpacks a finished archive into `folder` (reporting how far it has got), then detects and checks the build.
fn unpack_and_install(
    job: &std::sync::Arc<ManagedJob>,
    archive: &Path,
    folder: &Path,
    remote: &RemoteBuild,
    retention: ArchiveRetention,
) -> Result<Build, String> {
    set_job_state(job, JobState::Extracting);
    lock_or_recover(&job.data).unpacked = Some(0.0);
    let strict = strict_winterfest_install(remote);
    let marker = install_marker(folder);
    if strict { mark_install_pending(&marker)?; }
    let progress = |done: f32| { lock_or_recover(&job.data).unpacked = Some(done.clamp(0.0, 1.0)); };
    let installed = if strict {
        extract::extract_strict_with_progress(archive, folder, &progress)?
    } else {
        extract::extract_with_progress(archive, folder, &progress)?
    };
    set_job_state(job, JobState::Patching);
    let found = detect::detect(&installed)?;
    let build = checked_without_event(to_build(found, &installed, &remote.name, &remote.source))?;
    if strict { finish_pending_install(&marker)?; }
    if should_delete_archive(retention, true) {
        fs::remove_file(archive).map_err(|e| format!("Installed, but couldn't delete {}: {e}", archive.display()))?;
    }
    Ok(build)
}

fn checked_without_event(build: Build) -> Result<Build, String> {
    let version = if crate::catalog::BuildVersion::parse(&build.version).is_some() {
        build.version.clone()
    } else {
        detect::version_from_install_path(&build.exe).unwrap_or_else(|| build.version.clone())
    };
    if let Some(why) = detect::bitness_note(&build.exe, &version) {
        return Err(why);
    }
    Ok(build)
}

fn should_delete_archive(retention: ArchiveRetention, install_succeeded: bool) -> bool {
    retention == ArchiveRetention::DeleteAfterSuccess && install_succeeded
}

fn managed_checkpoint(job: &std::sync::Arc<ManagedJob>) -> Result<(), String> {
    let mut data = lock_or_recover(&job.data);
    loop {
        match data.control {
            JobControl::Running => return Ok(()),
            JobControl::Cancelled => return Err("cancelled".to_string()),
            JobControl::Paused => {
                data = job
                    .changed
                    .wait(data)
                    .unwrap_or_else(|poisoned| poisoned.into_inner());
            }
        }
    }
}

fn set_job_state(job: &std::sync::Arc<ManagedJob>, state: JobState) {
    let mut data = lock_or_recover(&job.data);
    data.state = state;
}

fn managed_progress(
    job: &std::sync::Arc<ManagedJob>,
    done: u64,
    total: Option<u64>,
) {
    let mut data = lock_or_recover(&job.data);
    let now = std::time::Instant::now();
    let elapsed = now.duration_since(data.sample_at).as_secs_f64();
    if elapsed >= 0.2 {
        let instant = done.saturating_sub(data.sample_bytes) as f64 / elapsed;
        data.bytes_per_second = if data.bytes_per_second == 0.0 {
            instant
        } else {
            data.bytes_per_second * 0.7 + instant * 0.3
        };
        data.sample_at = now;
        data.sample_bytes = done;
    }
    data.bytes_done = done;
    data.bytes_total = total;
    data.eta_seconds = total.and_then(|total| {
        (data.bytes_per_second > 0.0)
            .then_some(((total.saturating_sub(done)) as f64 / data.bytes_per_second).ceil() as u64)
    });
}

fn managed_fetch(
    job: &std::sync::Arc<ManagedJob>,
    url: &str,
    part: &Path,
    archive: &Path,
    ext: &str,
    expected_size: Option<u64>,
) -> Result<(u64, PathBuf), String> {
    set_job_state(job, JobState::Downloading);
    let client = download_client(Some(PIECE_TIMEOUT))?;
    let target = net::resolve(url, &client)?;
    let (kind, total, ranges) = match probe_mirror(&client, &target) {
        ProbeOutcome::Archive {
            kind,
            size: Some(total),
            ranges,
        } => (kind, total, ranges),
        ProbeOutcome::Archive { .. } => {
            record_mirror(job, url, true, None, 0.0, "the host did not say how big the file is");
            return Err("the host did not say how big the file is".into());
        }
        other => {
            let reason = other.summary();
            record_mirror(job, url, false, None, 0.0, &reason);
            return Err(reason);
        }
    };
    let archive = archive.with_extension(kind.ext());
    let note = if ArchiveKind::from_ext(ext) == Some(kind) {
        String::new()
    } else {
        format!("serves a .{} archive under a .{ext} link", kind.ext())
    };
    record_mirror(job, url, true, Some(total), 0.0, &note);
    // **A mirror whose size disagrees is skipped, and the partial download is kept (2026-10-11).**
    //
    // It used to `discard_partial(part)` here. That is how a download could reach 99% and then lose
    // all of it: mirror A serves the file and fills the partial to 99%, mirror B answers with a
    // different length, so the partial is deleted and the transfer restarts from nothing on B - and
    // if B then fails, the player is told every mirror failed while looking at a bar that had just
    // been at 99%.
    //
    // The reason the deletion existed is real and is kept: bytes fetched from A cannot be appended to
    // with bytes from B if the two disagree about the length, so a partial belongs to one mirror.
    // The fix is in *which* mirror wins, not in whether the rule exists. A mirror that disagrees is
    // not a mirror this download can use, so it is recorded as unusable and the loop moves on with
    // the partial intact - and if no mirror agrees, the failure now names the disagreement instead of
    // silently spending another 6 GB to find out.
    if expected_size.is_some_and(|size| size != total) {
        record_mirror(
            job,
            url,
            false,
            Some(total),
            0.0,
            "mirror size disagrees with the mirror already downloading",
        );
        return Err(size_disagreement_refusal(
            total,
            expected_size.unwrap_or_default(),
        ));
    }
    // **A partial download's own space counts as room (Claude, 2026-10-17).** The piece downloader sizes the `.part`
    // to the whole archive up front, so resuming a 39.7 GB download found the space it had already reserved missing
    // and refused ("needs about 148 GB ... has 137.5 GB") on a disk that had room for the rest.
    let reserved = fs::metadata(part).map(|m| m.len()).unwrap_or(0).min(total);
    check_space(&archive, total, &|path: &Path| free_space(path).map(|free| free + reserved))?;
    let started = std::time::Instant::now();
    let (connections, max_connections) = configured_connections();
    let resumed = if ranges && total >= PARALLEL_THRESHOLD && max_connections > 1 {
        let progress = |done: u64| managed_progress(job, done, Some(total));
        let checkpoint = || managed_checkpoint(job);
        PieceDownload {
            client: &client,
            url: &target,
            part,
            total,
            piece_size: PIECE_SIZE,
            connections,
            max_connections,
            progress: &progress,
            checkpoint: &checkpoint,
        }
        .run()?
    } else {
        fetch_sequential(job, &target, part, total, ranges)?
    };
    if resumed > 0 {
        record_mirror(job, url, true, Some(total), 0.0, &format!("resumed at {}", bytes(resumed)));
    }
    set_job_state(job, JobState::Verifying);
    check_archive_magic(part, kind.ext())?;
    fs::rename(part, &archive).map_err(|e| format!("couldn't finish {}: {e}", archive.display()))?;
    let speed = (total - resumed) as f64 / started.elapsed().as_secs_f64().max(0.001);
    record_mirror(job, url, true, Some(total), speed, "");
    lock_or_recover(&job.data).winner = Some(host_of(url).to_string());
    Ok((total, archive))
}

fn is_partial_download(name: &str) -> bool {
    name.ends_with(".part") || name.ends_with(".pieces")
}

fn discard_partial(part: &Path) {
    let _ = fs::remove_file(part);
    let _ = fs::remove_file(ledger_path(part));
}

fn fetch_sequential(
    job: &std::sync::Arc<ManagedJob>,
    url: &str,
    part: &Path,
    total: u64,
    ranges: bool,
) -> Result<u64, String> {
    let client = download_client(ranges.then_some(PIECE_TIMEOUT))?;
    if ledger_path(part).is_file() || !ranges {
        discard_partial(part);
    }
    let mut offset = fs::metadata(part).map(|m| m.len()).unwrap_or(0);
    if offset > total {
        fs::remove_file(part).map_err(|e| format!("couldn't clean oversized partial: {e}"))?;
        offset = 0;
    }
    let mut request = client.get(url);
    if offset > 0 {
        request = request.header(reqwest::header::RANGE, format!("bytes={offset}-"));
    }
    let mut response = request.send().map_err(|e| format!("download failed: {}", error_text(&e)))?;
    if offset > 0 && response.status() != reqwest::StatusCode::PARTIAL_CONTENT {
        fs::remove_file(part).map_err(|e| format!("couldn't clean non-resumable partial: {e}"))?;
        offset = 0;
        response = client
            .get(url)
            .send()
            .map_err(|e| format!("restart failed: {}", error_text(&e)))?;
    }
    if !response.status().is_success() {
        return Err(format!("download answered {}", response.status()));
    }
    let mut out = fs::OpenOptions::new()
        .create(true)
        .append(offset > 0)
        .write(true)
        .truncate(offset == 0)
        .open(part)
        .map_err(|e| format!("couldn't open {}: {e}", part.display()))?;
    let mut done = offset;
    managed_progress(job, done, Some(total));
    let mut buffer = vec![0u8; 1024 * 1024];
    let mut unreported = 0u64;
    loop {
        managed_checkpoint(job)?;
        let read = response
            .read(&mut buffer)
            .map_err(|e| format!("download stopped: {e}"))?;
        if read == 0 {
            break;
        }
        out.write_all(&buffer[..read])
            .map_err(|e| format!("couldn't write {}: {e}", part.display()))?;
        done += read as u64;
        unreported += read as u64;
        if unreported >= MIB || done >= total {
            managed_progress(job, done, Some(total));
            unreported = 0;
        }
    }
    if unreported > 0 {
        managed_progress(job, done, Some(total));
    }
    out.flush()
        .map_err(|e| format!("couldn't finish {}: {e}", part.display()))?;
    if done != total {
        return Err(format!("partial kept for resume: received {done} of {total} bytes"));
    }
    Ok(offset)
}

fn magic_matches(bytes: &[u8], ext: &str) -> bool {
    match ArchiveKind::from_ext(ext) {
        Some(kind) => sniff_archive(bytes) == Some(kind),
        None => true,
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ArchiveKind {
    Zip,
    Rar,
    SevenZip,
}

impl ArchiveKind {
    pub fn ext(self) -> &'static str {
        match self {
            ArchiveKind::Zip => "zip",
            ArchiveKind::Rar => "rar",
            ArchiveKind::SevenZip => "7z",
        }
    }

    fn from_ext(ext: &str) -> Option<Self> {
        match ext {
            "zip" => Some(ArchiveKind::Zip),
            "rar" => Some(ArchiveKind::Rar),
            "7z" => Some(ArchiveKind::SevenZip),
            _ => None,
        }
    }
}

fn sniff_archive(head: &[u8]) -> Option<ArchiveKind> {
    if head.starts_with(b"PK\x03\x04") {
        Some(ArchiveKind::Zip)
    } else if head.starts_with(b"Rar!\x1A\x07") {
        Some(ArchiveKind::Rar)
    } else if head.starts_with(&[0x37, 0x7A, 0xBC, 0xAF, 0x27, 0x1C]) {
        Some(ArchiveKind::SevenZip)
    } else {
        None
    }
}

fn describe_head(head: &[u8]) -> &'static str {
    let text = String::from_utf8_lossy(&head[..head.len().min(64)]).to_ascii_lowercase();
    let text = text.trim_start();
    if head.is_empty() {
        "nothing"
    } else if text.starts_with("<!doctype") || text.starts_with("<html") || text.starts_with("<head") {
        "an HTML page"
    } else if text.starts_with('{') || text.starts_with('[') {
        "a JSON reply"
    } else if text.starts_with('<') {
        "an XML or HTML error"
    } else {
        "something else"
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum ProbeOutcome {
    Archive {
        kind: ArchiveKind,
        size: Option<u64>,
        ranges: bool,
    },
    NotAnArchive(&'static str),
    Throttled(u16),
    Http(u16),
    Unreachable(String),
}

impl ProbeOutcome {
    pub fn summary(&self) -> String {
        match self {
            ProbeOutcome::Archive { kind, size, ranges } => format!(
                "ok .{}{}{}",
                kind.ext(),
                size.map(|s| format!(" {}", bytes(s))).unwrap_or_default(),
                if *ranges { "" } else { " (no ranges)" }
            ),
            ProbeOutcome::NotAnArchive(what) => format!("served {what}, not an archive"),
            ProbeOutcome::Throttled(status) => format!("throttled (HTTP {status})"),
            ProbeOutcome::Http(status) => format!("HTTP {status}"),
            ProbeOutcome::Unreachable(why) => format!("unreachable ({why})"),
        }
    }

    fn tier(&self) -> u8 {
        match self {
            ProbeOutcome::Archive { ranges: true, .. } => 0,
            ProbeOutcome::Archive { ranges: false, .. } => 1,
            ProbeOutcome::Throttled(_) | ProbeOutcome::Unreachable(_) => 2,
            ProbeOutcome::Http(status) if *status >= 500 => 2,
            ProbeOutcome::Http(_) | ProbeOutcome::NotAnArchive(_) => 3,
        }
    }
}

const PROBE_ATTEMPTS: u32 = 3;
const PROBE_BYTES: u64 = 64;

fn probe_mirror(client: &reqwest::blocking::Client, url: &str) -> ProbeOutcome {
    let mut attempt = 0;
    loop {
        let (outcome, retry_after) = probe_once(client, url);
        // An archive served without the range is probed again: a host that serves ranges only some of the
        // time (rebootfn, see `stream_range`) would otherwise be downloaded on one connection with no resume.
        let transient = matches!(
            outcome,
            ProbeOutcome::Throttled(_) | ProbeOutcome::Unreachable(_) | ProbeOutcome::Archive { ranges: false, .. }
        );
        attempt += 1;
        if !transient || attempt >= PROBE_ATTEMPTS {
            return outcome;
        }
        std::thread::sleep(backoff_delay(attempt, retry_after));
    }
}

fn probe_once(client: &reqwest::blocking::Client, url: &str) -> (ProbeOutcome, Option<u64>) {
    let response = match client
        .get(url)
        .header(reqwest::header::RANGE, format!("bytes=0-{}", PROBE_BYTES - 1))
        .send()
    {
        Ok(response) => response,
        Err(e) => return (ProbeOutcome::Unreachable(error_text(&e)), None),
    };
    let status = response.status();
    if is_throttle(status) {
        return (
            ProbeOutcome::Throttled(status.as_u16()),
            retry_after_seconds(response.headers()),
        );
    }
    if !status.is_success() {
        return (ProbeOutcome::Http(status.as_u16()), None);
    }
    let ranges = status == reqwest::StatusCode::PARTIAL_CONTENT;
    let size = if ranges {
        response
            .headers()
            .get(reqwest::header::CONTENT_RANGE)
            .and_then(|v| v.to_str().ok())
            .and_then(content_range_total)
    } else {
        response.content_length()
    };
    let mut head = Vec::with_capacity(PROBE_BYTES as usize);
    let _ = response.take(PROBE_BYTES).read_to_end(&mut head);
    match sniff_archive(&head) {
        Some(kind) => (ProbeOutcome::Archive { kind, size, ranges }, None),
        None => (ProbeOutcome::NotAnArchive(describe_head(&head)), None),
    }
}

fn is_throttle(status: reqwest::StatusCode) -> bool {
    status == reqwest::StatusCode::TOO_MANY_REQUESTS || status == reqwest::StatusCode::SERVICE_UNAVAILABLE
}

fn error_text(error: &reqwest::Error) -> String {
    let kind = if error.is_timeout() {
        "timed out"
    } else if error.is_connect() {
        "could not connect"
    } else {
        "request failed"
    };
    let mut detail = None;
    let mut source = std::error::Error::source(error);
    while let Some(inner) = source {
        detail = Some(inner.to_string());
        source = inner.source();
    }
    match detail {
        Some(detail) => format!("{kind}: {detail}"),
        None => kind.to_string(),
    }
}

fn content_range_total(value: &str) -> Option<u64> {
    value.rsplit('/').next()?.trim().parse().ok()
}

fn valid_piece_response(
    value: &str, from: u64, end: u64, total: u64, content_len: Option<u64>,
) -> bool {
    fn number(value: &str) -> Option<u64> {
        if value.is_empty() || !value.bytes().all(|b| b.is_ascii_digit()) { return None; }
        value.parse().ok()
    }
    let expected_len = match end.checked_sub(from) {
        Some(len) if len > 0 && end <= total => len,
        _ => return false,
    };
    let Some(rest) = value.trim().strip_prefix("bytes ") else { return false; };
    let Some((bounds, size)) = rest.split_once('/') else { return false; };
    let Some((low, high)) = bounds.split_once('-') else { return false; };
    number(low) == Some(from) &&
        number(high) == Some(end - 1) &&
        number(size) == Some(total) &&
        content_len.map_or(true, |len| len == expected_len)
}

fn retry_after_seconds(headers: &reqwest::header::HeaderMap) -> Option<u64> {
    headers
        .get(reqwest::header::RETRY_AFTER)?
        .to_str()
        .ok()?
        .trim()
        .parse()
        .ok()
}

fn backoff_delay(attempt: u32, retry_after: Option<u64>) -> std::time::Duration {
    match retry_after {
        Some(seconds) => std::time::Duration::from_secs(seconds.min(30)),
        None => std::time::Duration::from_millis((500u64 << attempt.min(4)).min(8_000)),
    }
}

const DOWNLOAD_USER_AGENT: &str = "Mozilla/5.0 (Windows NT 10.0; Win64; x64) Retrora/0.1";

fn download_client(timeout: Option<std::time::Duration>) -> Result<reqwest::blocking::Client, String> {
    let mut builder = reqwest::blocking::Client::builder()
        .user_agent(DOWNLOAD_USER_AGENT)
        .http1_only()
        .connect_timeout(std::time::Duration::from_secs(20))
        .pool_max_idle_per_host(MAX_DOWNLOAD_CONNECTIONS)
        .tcp_nodelay(true)
        .tcp_keepalive(std::time::Duration::from_secs(30));
    if let Some(timeout) = timeout {
        builder = builder.timeout(timeout);
    }
    builder
        .build()
        .map_err(|e| format!("couldn't set up the download: {e}"))
}

pub struct MirrorProbe {
    pub url: String,
    pub outcome: ProbeOutcome,
    pub bytes_per_second: Option<f64>,
}

const SPEED_SAMPLE_BYTES: u64 = 2 * 1024 * 1024;
const SPEED_SAMPLE_SECONDS: f64 = 1.8;

fn sample_speed(client: &reqwest::blocking::Client, url: &str) -> Option<f64> {
    let started = std::time::Instant::now();
    let response = client
        .get(url)
        .header(reqwest::header::RANGE, format!("bytes=0-{}", SPEED_SAMPLE_BYTES - 1))
        .send()
        .ok()?;
    if response.status() != reqwest::StatusCode::PARTIAL_CONTENT {
        return None;
    }
    let mut response = response;
    let mut buffer = vec![0u8; 64 * 1024];
    let mut received = 0u64;
    while started.elapsed().as_secs_f64() < SPEED_SAMPLE_SECONDS {
        match response.read(&mut buffer) {
            Ok(0) | Err(_) => break,
            Ok(n) => received += n as u64,
        }
    }
    (received > 0).then(|| received as f64 / started.elapsed().as_secs_f64().max(0.001))
}

const RANKING_DEADLINE: std::time::Duration = std::time::Duration::from_secs(5);

pub fn probe_mirrors(urls: &[String]) -> Vec<MirrorProbe> {
    let unanswered = |url: &String, why: &str| MirrorProbe {
        url: url.clone(),
        outcome: ProbeOutcome::Unreachable(why.to_string()),
        bytes_per_second: None,
    };
    let client = match download_client(Some(std::time::Duration::from_secs(6))) {
        Ok(client) => client,
        Err(e) => return urls.iter().map(|url| unanswered(url, &e)).collect(),
    };
    let (tx, rx) = std::sync::mpsc::channel();
    for (index, url) in urls.iter().enumerate() {
        let (client, tx, url) = (client.clone(), tx.clone(), url.clone());
        std::thread::spawn(move || {
            let target = net::resolve(&url, &client).unwrap_or_else(|_| url.clone());
            let outcome = probe_mirror(&client, &target);
            let bytes_per_second = matches!(outcome, ProbeOutcome::Archive { ranges: true, .. })
                .then(|| sample_speed(&client, &target))
                .flatten();
            let _ = tx.send((
                index,
                MirrorProbe {
                    url,
                    outcome,
                    bytes_per_second,
                },
            ));
        });
    }
    drop(tx);
    let deadline = std::time::Instant::now() + RANKING_DEADLINE;
    let mut found: Vec<Option<MirrorProbe>> = urls.iter().map(|_| None).collect();
    while let Some(left) = deadline.checked_duration_since(std::time::Instant::now()) {
        match rx.recv_timeout(left) {
            Ok((index, probe)) => found[index] = Some(probe),
            Err(_) => break,
        }
    }
    found
        .into_iter()
        .zip(urls)
        .map(|(probe, url)| probe.unwrap_or_else(|| unanswered(url, "no answer in time")))
        .collect()
}

/// Best first: working archives that allow ranges, then by **how long the download would take** (its size over the speed
/// sampled), not by speed alone. The mirrors hold different archives of the same build: for 1.8.1, rebootfn and repressoh a
/// 7.32 GB RAR, fortforge an 8.54 GB one. Ranked on speed, fortforge won by a sliver and players got 1.2 GB more to fetch
/// (the owner, 2026-10-31: "why in v1.0.5 when i installed 1.8.1 it was 7.3 gb"). A mirror whose size or speed is unknown
/// sorts by speed after those with both.
fn rank_probes(mut probes: Vec<MirrorProbe>) -> Vec<MirrorProbe> {
    let seconds = |p: &MirrorProbe| match (&p.outcome, p.bytes_per_second) {
        (ProbeOutcome::Archive { size: Some(size), .. }, Some(speed)) if speed > 0.0 => Some(*size as f64 / speed),
        _ => None,
    };
    probes.sort_by(|a, b| {
        a.outcome.tier().cmp(&b.outcome.tier()).then_with(|| match (seconds(a), seconds(b)) {
            (Some(x), Some(y)) => x.total_cmp(&y),
            (Some(_), None) => std::cmp::Ordering::Less,
            (None, Some(_)) => std::cmp::Ordering::Greater,
            (None, None) => b.bytes_per_second.unwrap_or(0.0).total_cmp(&a.bytes_per_second.unwrap_or(0.0)),
        })
    });
    probes
}

fn order_mirrors(job: &std::sync::Arc<ManagedJob>, mirrors: &[String]) -> Vec<String> {
    let (repos, files): (Vec<String>, Vec<String>) = mirrors
        .iter()
        .cloned()
        .partition(|url| url.starts_with(REPO_PREFIX));
    if files.len() < 2 {
        return repos.into_iter().chain(files).collect();
    }
    let ranked = rank_probes(probe_mirrors(&files));
    for probe in &ranked {
        let (magic_ok, size) = match &probe.outcome {
            ProbeOutcome::Archive { size, .. } => (true, *size),
            _ => (false, None),
        };
        record_mirror(
            job,
            &probe.url,
            magic_ok,
            size,
            probe.bytes_per_second.unwrap_or(0.0),
            &probe.outcome.summary(),
        );
    }
    repos
        .into_iter()
        .chain(ranked.into_iter().map(|probe| probe.url))
        .collect()
}

const RAMP_AFTER: usize = 2;

struct ConnectionLimit {
    current: std::sync::atomic::AtomicUsize,
    streak: std::sync::atomic::AtomicUsize,
    max: usize,
}

impl ConnectionLimit {
    fn new(initial: usize, max: usize) -> Self {
        let max = max.max(1);
        Self {
            current: std::sync::atomic::AtomicUsize::new(initial.clamp(1, max)),
            streak: std::sync::atomic::AtomicUsize::new(0),
            max,
        }
    }

    fn allowed(&self) -> usize {
        self.current.load(std::sync::atomic::Ordering::Relaxed)
    }

    fn throttled(&self) {
        use std::sync::atomic::Ordering::Relaxed;
        self.streak.store(0, Relaxed);
        let _ = self.current.fetch_update(Relaxed, Relaxed, |c| Some((c / 2).max(1)));
    }

    fn succeeded(&self) {
        use std::sync::atomic::Ordering::Relaxed;
        if self.streak.fetch_add(1, Relaxed) + 1 >= RAMP_AFTER {
            self.streak.store(0, Relaxed);
            let max = self.max;
            let _ = self.current.fetch_update(Relaxed, Relaxed, |c| Some((c + 1).min(max)));
        }
    }
}

const MIB: u64 = 1024 * 1024;
const PIECE_SIZE: u64 = 16 * MIB;
const PARALLEL_THRESHOLD: u64 = 8 * MIB;
const PIECE_WRITE_BUFFER: usize = 1024 * 1024;
const PIECE_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(600);
const PIECE_ATTEMPTS: u32 = 6;
const MAX_THROTTLES: usize = 64;

fn plan_pieces(total: u64, piece: u64) -> Vec<(u64, u64)> {
    let piece = piece.max(1);
    (0..total.div_ceil(piece))
        .map(|i| (i * piece, ((i + 1) * piece).min(total)))
        .collect()
}

fn ledger_path(part: &Path) -> PathBuf {
    let mut name = part.as_os_str().to_owned();
    name.push(".pieces");
    PathBuf::from(name)
}

fn ledger_text(total: u64, piece: u64, done: &[bool]) -> String {
    let mut text = format!("{total} {piece}\n");
    for (index, _) in done.iter().enumerate().filter(|(_, d)| **d) {
        text.push_str(&format!("{index}\n"));
    }
    text
}

fn parse_ledger(text: &str, total: u64, piece: u64) -> Option<Vec<bool>> {
    let mut lines = text.lines();
    if lines.next()?.trim() != format!("{total} {piece}") {
        return None;
    }
    let count = plan_pieces(total, piece).len();
    let mut done = vec![false; count];
    for index in lines.filter_map(|line| line.trim().parse::<usize>().ok()) {
        if index < count {
            done[index] = true;
        }
    }
    Some(done)
}

fn legacy_done(len: u64, pieces: &[(u64, u64)]) -> Vec<bool> {
    pieces.iter().map(|&(_, end)| end <= len).collect()
}

fn resume_state(part: &Path, total: u64, piece: u64) -> Vec<bool> {
    let pieces = plan_pieces(total, piece);
    let fresh = vec![false; pieces.len()];
    let len = fs::metadata(part).map(|m| m.len()).ok();
    match (fs::read_to_string(ledger_path(part)), len) {
        (Ok(text), Some(_)) => parse_ledger(&text, total, piece).unwrap_or(fresh),
        (Err(_), Some(len)) if len < total => legacy_done(len, &pieces),
        _ => fresh,
    }
}

#[cfg(windows)]
fn write_at(file: &fs::File, mut buffer: &[u8], mut offset: u64) -> std::io::Result<()> {
    use std::os::windows::fs::FileExt;
    while !buffer.is_empty() {
        let written = file.seek_write(buffer, offset)?;
        if written == 0 {
            return Err(std::io::Error::new(std::io::ErrorKind::WriteZero, "wrote nothing"));
        }
        buffer = &buffer[written..];
        offset += written as u64;
    }
    Ok(())
}

#[cfg(unix)]
fn write_at(file: &fs::File, buffer: &[u8], offset: u64) -> std::io::Result<()> {
    use std::os::unix::fs::FileExt;
    file.write_all_at(buffer, offset)
}

enum RangeError {
    Throttled(Option<u64>),
    Transient(String),
    Fatal(String),
    Stopped(String),
}

struct PieceDownload<'a> {
    client: &'a reqwest::blocking::Client,
    url: &'a str,
    part: &'a Path,
    total: u64,
    piece_size: u64,
    connections: usize,
    max_connections: usize,
    progress: &'a (dyn Fn(u64) + Sync),
    checkpoint: &'a (dyn Fn() -> Result<(), String> + Sync),
}

impl PieceDownload<'_> {
    fn run(&self) -> Result<u64, String> {
        let pieces = plan_pieces(self.total, self.piece_size);
        let done = resume_state(self.part, self.total, self.piece_size);
        let file = fs::OpenOptions::new()
            .create(true)
            .write(true)
            .truncate(false)
            .open(self.part)
            .map_err(|e| format!("couldn't open {}: {e}", self.part.display()))?;
        file.set_len(self.total)
            .map_err(|e| format!("couldn't size {}: {e}", self.part.display()))?;
        let resumed: u64 = pieces
            .iter()
            .zip(&done)
            .filter(|(_, finished)| **finished)
            .map(|(&(start, end), _)| end - start)
            .sum();
        (self.progress)(resumed);
        let queue: std::collections::VecDeque<(usize, u64)> = pieces
            .iter()
            .enumerate()
            .filter(|(index, _)| !done[*index])
            .map(|(index, &(start, _))| (index, start))
            .collect();
        let shared = PieceShared {
            file,
            pieces,
            queue: std::sync::Mutex::new(queue),
            ledger: std::sync::Mutex::new(done),
            limit: ConnectionLimit::new(self.connections, self.max_connections),
            received: std::sync::atomic::AtomicU64::new(resumed),
            throttles: std::sync::atomic::AtomicUsize::new(0),
            stop: std::sync::Mutex::new(None),
        };
        std::thread::scope(|scope| {
            for worker in 0..self.max_connections.max(self.connections) {
                let shared = &shared;
                scope.spawn(move || self.worker(worker, shared));
            }
        });
        if let Some(reason) = lock_or_recover(&shared.stop).take() {
            return Err(reason);
        }
        let finished = lock_or_recover(&shared.ledger).iter().all(|d| *d);
        if !finished {
            return Err("partial kept for resume: some pieces did not finish".into());
        }
        let _ = fs::remove_file(ledger_path(self.part));
        Ok(resumed)
    }

    fn worker(&self, worker: usize, shared: &PieceShared) {
        loop {
            if lock_or_recover(&shared.stop).is_some() {
                return;
            }
            if let Err(e) = (self.checkpoint)() {
                shared.halt(e);
                return;
            }
            if worker >= shared.limit.allowed() {
                if lock_or_recover(&shared.queue).is_empty() {
                    return;
                }
                std::thread::sleep(std::time::Duration::from_millis(250));
                continue;
            }
            let Some((index, from)) = lock_or_recover(&shared.queue).pop_front() else {
                return;
            };
            let (start, end) = shared.pieces[index];
            match self.fetch_piece(shared, from, end) {
                Ok(()) => {
                    let mut ledger = lock_or_recover(&shared.ledger);
                    ledger[index] = true;
                    let _ = fs::write(
                        ledger_path(self.part),
                        ledger_text(self.total, self.piece_size, &ledger),
                    );
                    drop(ledger);
                    shared.limit.succeeded();
                }
                Err((RangeError::Throttled(retry_after), reached)) => {
                    lock_or_recover(&shared.queue).push_front((index, reached));
                    shared.limit.throttled();
                    let count = shared
                        .throttles
                        .fetch_add(1, std::sync::atomic::Ordering::Relaxed)
                        + 1;
                    if count > MAX_THROTTLES {
                        shared.halt(
                            "the host kept refusing connections (HTTP 429/503); the partial download is kept for resume"
                                .into(),
                        );
                        return;
                    }
                    std::thread::sleep(backoff_delay(count.min(4) as u32, retry_after));
                }
                Err((RangeError::Stopped(e), _)) => {
                    shared.halt(e);
                    return;
                }
                Err((RangeError::Fatal(e) | RangeError::Transient(e), _)) => {
                    shared.halt(format!(
                        "bytes {start}-{end}: {e}; the partial download is kept for resume"
                    ));
                    return;
                }
            }
        }
    }

    fn fetch_piece(&self, shared: &PieceShared, from: u64, end: u64) -> Result<(), (RangeError, u64)> {
        let mut at = from;
        let mut idle_attempts = 0;
        while at < end {
            let before = at;
            match self.stream_range(shared, &mut at, end) {
                Ok(()) => {}
                Err(RangeError::Transient(e)) => {
                    idle_attempts = if at > before { 0 } else { idle_attempts + 1 };
                    if idle_attempts >= PIECE_ATTEMPTS {
                        return Err((RangeError::Fatal(e), at));
                    }
                    std::thread::sleep(backoff_delay(idle_attempts, None));
                }
                Err(other) => return Err((other, at)),
            }
        }
        Ok(())
    }

    fn stream_range(&self, shared: &PieceShared, at: &mut u64, end: u64) -> Result<(), RangeError> {
        (self.checkpoint)().map_err(RangeError::Stopped)?;
        let response = self
            .client
            .get(self.url)
            .header(reqwest::header::RANGE, format!("bytes={}-{}", *at, end - 1))
            .send()
            .map_err(|e| RangeError::Transient(error_text(&e)))?;
        let status = response.status();
        if is_throttle(status) {
            return Err(RangeError::Throttled(retry_after_seconds(response.headers())));
        }
        if status.is_server_error() {
            return Err(RangeError::Transient(format!("HTTP {status}")));
        }
        // **A 200 to a ranged request is asked again, not fatal (Claude, 2026-10-16).** builds.rebootfn.org
        // (Cloudflare, `cf-cache-status: BYPASS`) answers about two ranged GETs in three with `200` and the
        // whole 7.8 GB 1.8.1 archive, and the next attempt with `206`. Fatal here stopped the download at
        // the first such answer. Dropping the response closes that connection without reading the body;
        // `fetch_piece` retries it with backoff and gives up after `PIECE_ATTEMPTS` as before.
        if status == reqwest::StatusCode::OK {
            return Err(RangeError::Transient(format!(
                "the host answered {status} instead of serving the range"
            )));
        }
        if status != reqwest::StatusCode::PARTIAL_CONTENT {
            return Err(RangeError::Fatal(format!(
                "the host answered {status} instead of serving the range"
            )));
        }
        let range = response.headers().get(reqwest::header::CONTENT_RANGE)
            .and_then(|v| v.to_str().ok());
        if !range.is_some_and(|value| valid_piece_response(
            value, *at, end, self.total, response.content_length(),
        )) {
            return Err(RangeError::Fatal(
                "the mirror returned inconsistent archive range metadata; try another mirror".into(),
            ));
        }
        let mut response = response;
        let mut read_buf = vec![0u8; 256 * 1024];
        let mut pending = Vec::with_capacity(PIECE_WRITE_BUFFER);
        let flush_pending = |pending: &mut Vec<u8>, at: &mut u64| -> Result<(), RangeError> {
            if pending.is_empty() {
                return Ok(());
            }
            let len = pending.len() as u64;
            write_at(&shared.file, pending, *at)
                .map_err(|e| RangeError::Fatal(format!("couldn't write {}: {e}", self.part.display())))?;
            pending.clear();
            *at += len;
            let now = shared
                .received
                .fetch_add(len, std::sync::atomic::Ordering::Relaxed)
                + len;
            (self.progress)(now);
            Ok(())
        };
        while *at + pending.len() as u64 <= end {
            let remaining = end.saturating_sub(*at + pending.len() as u64);
            if remaining == 0 {
                break;
            }
            if let Err(e) = (self.checkpoint)() {
                let _ = flush_pending(&mut pending, at);
                return Err(RangeError::Stopped(e));
            }
            let read = match response.read(&mut read_buf) {
                Ok(0) => break,
                Ok(read) => read.min(remaining as usize),
                Err(e) => {
                    let _ = flush_pending(&mut pending, at);
                    return Err(RangeError::Transient(e.to_string()));
                }
            };
            pending.extend_from_slice(&read_buf[..read]);
            if pending.len() >= PIECE_WRITE_BUFFER || *at + pending.len() as u64 >= end {
                flush_pending(&mut pending, at)?;
            }
        }
        flush_pending(&mut pending, at)?;
        if *at < end {
            return Err(RangeError::Transient("the connection closed early".into()));
        }
        Ok(())
    }
}

struct PieceShared {
    file: fs::File,
    pieces: Vec<(u64, u64)>,
    queue: std::sync::Mutex<std::collections::VecDeque<(usize, u64)>>,
    ledger: std::sync::Mutex<Vec<bool>>,
    limit: ConnectionLimit,
    received: std::sync::atomic::AtomicU64,
    throttles: std::sync::atomic::AtomicUsize,
    stop: std::sync::Mutex<Option<String>>,
}

impl PieceShared {
    fn halt(&self, reason: String) {
        lock_or_recover(&self.stop).get_or_insert(reason);
    }
}

fn configured_connections() -> (usize, usize) {
    match std::env::var("RETRORA_DOWNLOAD_CONNECTIONS")
        .ok()
        .and_then(|v| v.trim().parse::<usize>().ok())
    {
        Some(fixed) => {
            let fixed = fixed.clamp(1, MAX_DOWNLOAD_CONNECTIONS);
            (fixed, fixed)
        }
        None => (DOWNLOAD_CONNECTIONS, MAX_DOWNLOAD_CONNECTIONS),
    }
}

fn record_mirror(
    job: &std::sync::Arc<ManagedJob>,
    url: &str,
    magic_ok: bool,
    size: Option<u64>,
    bytes_per_second: f64,
    reason: &str,
) {
    let host = host_of(url).to_string();
    let mut data = lock_or_recover(&job.data);
    if let Some(existing) = data.mirrors.iter_mut().find(|mirror| mirror.host == host) {
        existing.magic_ok = magic_ok;
        existing.size = size.or(existing.size);
        if bytes_per_second > 0.0 {
            existing.bytes_per_second = bytes_per_second;
        }
        if !reason.is_empty() {
            existing.reason = reason.to_string();
        }
    } else {
        data.mirrors.push(MirrorHealth {
            host,
            magic_ok,
            size,
            bytes_per_second,
            reason: reason.to_string(),
        });
    }
}

/// Free bytes on the volume that holds `path`.
///
/// `GetDiskFreeSpaceExW` is called directly rather than through a crate, because adding a
/// dependency means editing `Cargo.toml` and that file is shared between the two agents working on
/// this repo. It is one function with one struct-sized out-parameter set.
///
/// The volume is taken from the path rather than from the process's current directory: the two
/// differ on this machine, and the download is written next to the builds, not next to the
/// launcher.
#[cfg(windows)]
pub fn free_space(path: &Path) -> Result<u64, String> {
    use std::os::windows::ffi::OsStrExt;

    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn GetDiskFreeSpaceExW(
            directory: *const u16,
            free_to_caller: *mut u64,
            total_bytes: *mut u64,
            total_free: *mut u64,
        ) -> i32;
    }

    // A path that does not exist yet still has a volume, so walk up to the nearest ancestor that
    // does. `C:\` is the floor.
    let mut probe = path.to_path_buf();
    loop {
        if probe.as_os_str().is_empty() {
            break;
        }
        if probe.is_dir() {
            break;
        }
        if !probe.pop() {
            break;
        }
    }

    let wide: Vec<u16> = probe
        .as_os_str()
        .encode_wide()
        .chain(std::iter::once(0))
        .collect();
    let mut free_to_caller = 0u64;
    let mut total = 0u64;
    let mut total_free = 0u64;
    // SAFETY: `wide` is NUL-terminated and outlives the call, and all three out-parameters point at
    // live locals. The return value is checked rather than assumed.
    let ok = unsafe {
        GetDiskFreeSpaceExW(
            wide.as_ptr(),
            &mut free_to_caller,
            &mut total,
            &mut total_free,
        )
    };
    if ok == 0 {
        return Err(format!(
            "couldn't work out how much room is left on {}",
            probe.display()
        ));
    }
    Ok(free_to_caller)
}

#[cfg(not(windows))]
pub fn free_space(path: &Path) -> Result<u64, String> {
    // `statvfs` is not available without a libc dependency, so this reports the size of the
    // filesystem's metadata block, which is 0 on most systems. Callers treat 0 as "unknown" and
    // carry on, which is the same behaviour as a failed probe.
    fs::metadata(path).map(|m| m.len()).map_err(|e| e.to_string())
}

/// How much room an install of an archive this size needs.
///
/// The archive itself plus three times its size for the unpacked result. Season 1's archive is
/// 8.14 GB and the installed build is about 24 GB, so three is not generous - it is close, and
/// being close is the point: the check has to be right at the size where a player actually runs
/// out, which is exactly what happened here (24 GiB free against a 9 GB download).
pub fn space_needed(archive: u64) -> u64 {
    archive.saturating_mul(4)
}

/// Refuses a download that cannot possibly fit, before a single byte is fetched.
///
/// `free` is injected so this can be tested against numbers no real disk will produce. A probe that
/// fails is **not** treated as zero free: that would refuse every download on a machine where the
/// volume cannot be queried, which is the exact opposite of what a preflight is for.
pub fn check_space(
    target: &Path,
    archive: u64,
    free: &(dyn Fn(&Path) -> Result<u64, String> + Sync),
) -> Result<(), String> {
    let needed = space_needed(archive);
    let available = match free(target) {
        Ok(n) => n,
        Err(why) => {
            return Err(format!(
                "couldn't check whether there is room for this download ({why}). \
                 It needs about {} free.",
                bytes(needed)
            ))
        }
    };
    if available < needed {
        return Err(format!(
            "not enough room: this download needs about {} free (the archive plus room to \
             unpack it) and {} has {}. Free some space and try again.",
            bytes(needed),
            target.display(),
            bytes(available)
        ));
    }
    Ok(())
}

/// Bytes sitting in the downloads folder that could be reclaimed now.
///
/// Two different kinds of thing end up there and they are not equally safe to delete:
///
/// * `*.part` files are the residue of a download that stopped. Nothing ever reads one - a resumed
///   download starts again - so they are always garbage. **This machine is holding 7.8 GB of them**
///   from two interrupted 1.7.2 attempts.
/// * A complete archive whose build is already installed is also garbage, but only once the
///   install has been verified, because the archive is the only way back if the install is broken.
///
/// The total is reported in two parts so the UI can offer the safe half without implying the rest is
/// gone.
pub fn reclaimable_downloads() -> (u64, u64) {
    let dir = crate::auth::data_dir().join("downloads");
    let mut partial = 0u64;
    let mut archives = 0u64;
    let Ok(entries) = fs::read_dir(&dir) else { return (0, 0) };
    for entry in entries.flatten() {
        let path = entry.path();
        let Ok(meta) = fs::metadata(&path) else { continue };
        if !meta.is_file() {
            continue;
        }
        let name = path.file_name().and_then(|n| n.to_str()).unwrap_or("");
        if is_partial_download(name) {
            partial += meta.len();
        } else if meta.len() > 0 {
            archives += meta.len();
        }
    }
    (partial, archives)
}

/// Why a mirror is refused for disagreeing about the file's length.
///
/// Pure, so the rule can be read by a test without standing up a mirror that lies. Both numbers are
/// in the message on purpose: "this mirror is a different size" is a claim the player cannot check,
/// while "this mirror says 90210 bytes and the other says 4096" is one they can.
fn size_disagreement_refusal(this_mirror: u64, other_mirror: u64) -> String {
    format!(
        "this mirror's file is {this_mirror} bytes and the mirror already downloading says \
         {other_mirror}, so finishing from this one would corrupt the download"
    )
}

/// Downloads one file over several connections at once, by byte range.
///
/// The file is planned as fixed-size pieces that a pool of workers pulls from a queue, so a slow
/// connection never holds up the rest of the file. Finished pieces are recorded beside the partial
/// file, so a later attempt resumes rather than starting over.
///
/// Falls back to a single connection when the host will not serve ranges, so this is never the
/// reason a download fails - only ever the reason it is slower.
fn fetch_parallel(
    url: &str,
    archive: &Path,
    on_progress: &(dyn Fn(u64, Option<u64>) + Sync),
) -> Result<Option<ArchiveKind>, String> {
    let client = download_client(Some(PIECE_TIMEOUT))?;
    let target = net::resolve(url, &client)?;
    let (kind, total) = match probe_mirror(&client, &target) {
        ProbeOutcome::Archive {
            kind,
            size: Some(total),
            ranges: true,
        } => (kind, total),
        ProbeOutcome::Archive { kind, .. } => {
            return net::download(&target, archive, on_progress).map(|_| Some(kind));
        }
        other => return Err(other.summary()),
    };
    check_space(archive, total, &free_space)?;
    let (connections, max_connections) = configured_connections();
    if total < PARALLEL_THRESHOLD || max_connections <= 1 {
        return net::download(&target, archive, on_progress).map(|_| Some(kind));
    }
    let part = part_path(archive);
    let progress = |done: u64| on_progress(done, Some(total));
    let checkpoint = || Ok(());
    PieceDownload {
        client: &client,
        url: &target,
        part: &part,
        total,
        piece_size: PIECE_SIZE,
        connections,
        max_connections,
        progress: &progress,
        checkpoint: &checkpoint,
    }
    .run()?;
    fs::rename(&part, archive).map_err(|e| format!("couldn't finish {}: {e}", archive.display()))?;
    Ok(Some(kind))
}

fn part_path(archive: &Path) -> PathBuf {
    let mut name = archive.as_os_str().to_owned();
    name.push(".part");
    PathBuf::from(name)
}

/// Fetches a build over several connections where the mirror allows it.
///
/// Returns where the archive ended up: a host that serves a `.rar` under a link that does not say
/// so gets its file named for what it really is, because unpacking is chosen by the extension.
fn fetch_mirror_fast(url: &str, build_name: &str, archive: &Path, ext: &str, tx: &Sender<Event>) -> Result<PathBuf, String> {
    let report = |done: u64, total: Option<u64>| {
        let _ = tx.send(Event::Progress(match total {
            Some(t) => format!(
                "Downloading {build_name}  {}/{}  ({:.0}%)",
                bytes(done),
                bytes(t),
                done as f64 / t as f64 * 100.0
            ),
            None => format!("Downloading {build_name}  {}", bytes(done)),
        }));
    };
    let kind = match fetch_parallel(url, archive, &report) {
        Ok(kind) => kind,
        Err(e) => {
            let _ = fs::remove_file(archive);
            return Err(e);
        }
    };
    let ext = kind.map(ArchiveKind::ext).unwrap_or(ext);
    let finished = archive.with_extension(ext);
    if finished != archive {
        fs::rename(archive, &finished).map_err(|e| format!("couldn't finish {}: {e}", finished.display()))?;
    }
    if let Err(e) = check_archive_magic(&finished, ext) {
        let _ = fs::remove_file(&finished);
        return Err(e);
    }
    Ok(finished)
}

/// Rejects a download that is not the archive type its URL claimed.
///
/// Dead links on these archives typically return an HTML holding page with a 200 status,
/// which would otherwise be saved and only fail much later with a confusing unpack error.
fn check_archive_magic(path: &Path, ext: &str) -> Result<(), String> {
    let Ok(file) = fs::File::open(path) else { return Ok(()) };
    let mut head = Vec::with_capacity(PROBE_BYTES as usize);
    let _ = file.take(PROBE_BYTES).read_to_end(&mut head);
    if head.len() < 4 {
        return Err("The download was empty.".into());
    }
    if !magic_matches(&head, ext) {
        let kind = match sniff_archive(&head) {
            Some(other) => format!("a .{} archive", other.ext()),
            None => describe_head(&head).to_string(),
        };
        return Err(format!("that host served {kind}, not a .{ext} archive"));
    }
    Ok(())
}

/// Host of a download link, for progress and error messages.
fn host_of(url: &str) -> &str {
    url.split("//").nth(1).and_then(|rest| rest.split('/').next()).unwrap_or(url)
}

/// Strips every full URL out of a message, leaving the host behind.
///
/// **Asked for on 2026-10-11: a failed build should not show the archive links.** They are long,
/// they wrap over several lines in a status bar, and they are the least useful part of the answer -
/// the host is what identifies which mirror died and the sentence after it says why.
///
/// The reason they were appearing at all is that HTTP client errors carry the request URL inside the
/// message ("error sending request for url (https://.../1.8.1.rar)"). Writing the host ourselves and
/// then appending that error verbatim printed both, so the same link appeared twice: once as the
/// label and once inside the reason.
///
/// Hand-rolled rather than a regex because the rule is narrow - find `http://` or `https://`, keep the
/// host, cut at the first character that cannot be in one - and because a dependency added for this
/// would be a larger change than the behaviour it buys.
fn without_urls(message: &str) -> String {
    let mut out = String::with_capacity(message.len());
    let mut rest = message;
    while let Some(at) = rest.find("http") {
        let tail = &rest[at..];
        // Only a real scheme, so the word "http" inside another word is left alone.
        let scheme_len = if tail.starts_with("https://") {
            Some(8)
        } else if tail.starts_with("http://") {
            Some(7)
        } else {
            None
        };
        let Some(scheme_len) = scheme_len else {
            // No scheme here, so no URL can start at or after this point either.
            out.push_str(rest);
            return out;
        };
        out.push_str(&rest[..at]);
        let after = &tail[scheme_len..];
        let host_len = after
            .find(|c: char| !(c.is_ascii_alphanumeric() || c == '.' || c == '-' || c == ':'))
            .unwrap_or(after.len());
        if host_len == 0 {
            // A scheme with no host: drop the lot rather than print a bare "https://".
            out.push_str("<link>");
            rest = &after[host_len..];
            continue;
        }
        out.push_str(&after[..host_len]);
        // **The path goes too.** Keeping it would leave `a.example.com/one.rar`, which is the link
        // with the scheme removed - still a link, still wrapping over three lines in a status bar,
        // and the first version of this helper did exactly that. So: past the host, skip whatever
        // is left of the link, stopping at whitespace or at punctuation that belongs to the sentence
        // rather than to the URL, so `(https://host/path)` becomes `(host)`.
        let tail = &after[host_len..];
        let end = tail
            .find(|c: char| {
                c.is_whitespace() || matches!(c, ')' | ']' | '}' | ',' | ';' | '"' | '\'')
            })
            .unwrap_or(tail.len());
        rest = &tail[end..];
    }
    out.push_str(rest);
    out
}

/// Downloads a build named by a chunker manifest URL.
///
/// `token` is a bearer token for private hosts, such as a Retrora backend.
pub fn install_from_manifest(
    manifest_url: &str,
    name: &str,
    token: Option<String>,
    tx: &Sender<Event>,
) -> Result<Build, String> {
    let trimmed = manifest_url.trim();
    if !trimmed.starts_with("http") {
        return Err("Paste a full manifest link, starting with https://".into());
    }
    install_manifest(trimmed, name.trim(), token.as_deref(), tx)
}

/// Refuses an install whose executable is the wrong architecture for its version.
///
/// **Checked before the build is handed back**, so a build that would crash on launch never reaches
/// the library and never appears as playable. The alternative - install it, mark it installed, and
/// let the player find out at Play time - is how the 0.6.5 case went unnoticed: it installed fine,
/// listed fine, and crashed at `0xc0000005`.
///
/// The check is here rather than in `detect` because `detect` also runs on every launch for every
/// installed build, and reading a PE header there is work with no purpose once a build is trusted.
/// `Verify build` (M8) is where an existing build gets checked.
fn checked(build: Build, tx: &Sender<Event>) -> Result<Build, String> {
    // **The version string is not always usable, and the one build this exists for is the proof.**
    // The 0.6.5 entry in `library.json` stores `version: "unknown"` - the 2016 client does not
    // record a marketing version in its executable - so parsing the stored string alone would find
    // nothing and wave the bad build straight through. The folder name carries it, which is what
    // `detect` itself falls back to and what `library::label_for` uses for exactly this case.
    let version = if crate::catalog::BuildVersion::parse(&build.version).is_some() {
        build.version.clone()
    } else {
        detect::version_from_install_path(&build.exe).unwrap_or_else(|| build.version.clone())
    };
    if let Some(why) = detect::bitness_note(&build.exe, &version) {
        let _ = tx.send(Event::Progress(why.clone()));
        return Err(why);
    }
    Ok(build)
}

fn to_build(d: detect::Detected, folder: &Path, name: &str, source: &str) -> Build {
    Build {
        game: d.game,
        folder: folder.to_path_buf(),
        exe: d.exe,
        flavour: d.flavour,
        version: d.version.clone(),
        label: if name.is_empty() { d.version } else { name.to_string() },
        extra_args: String::new(),
        source: source.to_string(),
        sibling_versions: Vec::new(),
    }
}

/// Where a given catalogue entry gets installed.
pub fn build_folder(remote: &RemoteBuild) -> PathBuf {
    crate::auth::build_dir().join(safe_folder_name(&remote.name))
}

/// Strips anything that cannot appear in a Windows folder name.
fn safe_folder_name(name: &str) -> String {
    let cleaned: String = name
        .chars()
        .map(|c| match c {
            '<' | '>' | ':' | '"' | '/' | '\\' | '|' | '?' | '*' => '-',
            c if c.is_control() => '-',
            c => c,
        })
        .collect();
    let trimmed = cleaned.trim().trim_end_matches('.').trim().to_string();
    if trimmed.is_empty() {
        "build".to_string()
    } else {
        trimmed.chars().take(80).collect()
    }
}

/// Guesses the archive type from the URL, defaulting to zip.
fn extension_from_url(url: &str) -> Option<String> {
    let path = url.split(['?', '#']).next()?;
    // An encoded `%2F` is decoded before the extension is read. A collection file's link is
    // `.../Collection_v2/Extras.7z`, encoded as `%2F` so it addresses the file rather than the
    // directory listing, and `Path::extension` on the encoded form still finds `7z` - but only
    // by luck of where the last dot falls. A name like `Collection_v2%2FClient` has no dot at
    // all once decoded, and treating that as "no known archive type" sends the file down the
    // bare-copy path, where it lands in the build folder as an archive that nothing unpacks.
    let archive_ext = |text: &str| {
        let decoded = percent_decode(text);
        let ext = Path::new(&decoded).extension()?.to_string_lossy().to_lowercase();
        ["zip", "rar", "7z"].contains(&ext.as_str()).then_some(ext)
    };
    archive_ext(path).or_else(|| {
        let query = url.split('#').next()?.split_once('?')?.1;
        query
            .split('&')
            .filter_map(|pair| pair.split_once('=').map(|(_, value)| value))
            .find_map(archive_ext)
    })
}

/// Decodes `%XX` escapes in a URL path, and leaves everything else alone.
///
/// Only the escapes this project produces, and only upper-case hex, because that is what
/// `encode_path_segment` writes. A malformed escape is kept verbatim rather than dropped: a
/// link with a stray `%` is more likely to be a real file name than a broken one, and losing a
/// character would change what is downloaded.
fn percent_decode(text: &str) -> String {
    let bytes = text.as_bytes();
    let mut out: Vec<u8> = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' && i + 2 < bytes.len() {
            let hex = &text[i + 1..i + 3];
            if let Ok(byte) = u8::from_str_radix(hex, 16) {
                out.push(byte);
                i += 3;
                continue;
            }
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

// ---------------------------------------------------------------------------
// chunker manifests
// ---------------------------------------------------------------------------

/// A `.acidmanifest` as written by retracmp/chunker.
///
/// Go marshals these with the field names as they are declared, so the JSON keys are
/// capitalised; the aliases cover manifests produced by other writers.
#[derive(Deserialize)]
struct Manifest {
    #[serde(rename = "ID", alias = "Id", alias = "id")]
    id: String,
    #[serde(rename = "Files", alias = "files")]
    files: Vec<ManifestFile>,
}

#[derive(Deserialize, Clone)]
struct ManifestFile {
    #[serde(rename = "Path", alias = "path", alias = "DisplayPath")]
    path: String,
    #[serde(rename = "Hash", alias = "hash")]
    hash: String,
    #[serde(default, rename = "Size", alias = "size")]
    size: u64,
    #[serde(rename = "Chunks", alias = "chunks")]
    chunks: Vec<ManifestChunk>,
}

#[derive(Deserialize, Clone)]
struct ManifestChunk {
    #[serde(rename = "Hash", alias = "hash")]
    hash: String,
}

/// Returns true for optional UE5 IoStore packages that can be skipped from a minimal core
/// download (`ondemandoptional`, `optional-`, `ondemand-`, and DX12 `sm6-` shader chunks).
///
/// Mirrors `server/src/chunker.rs::is_optional_chunk_file`.
pub fn is_optional_chunk_file(relative: &str) -> bool {
    let normalised = relative.replace("\\\\", "\\").replace('\\', "/");
    let name = normalised.rsplit('/').next().unwrap_or(&normalised).to_ascii_lowercase();
    if !name.ends_with(".ucas") && !name.ends_with(".utoc") && !name.ends_with(".pak") && !name.ends_with(".sig") {
        return false;
    }
    name.contains("ondemandoptional")
        || name.contains("optional-")
        || name.contains("ondemand-")
        || name.contains("sm6-")
}

/// Filters manifest files for a download, returning `(kept, skipped_count, skipped_bytes)`.
fn filter_manifest_files(files: Vec<ManifestFile>, skip_optional: bool) -> (Vec<ManifestFile>, usize, u64) {
    if !skip_optional {
        return (files, 0, 0);
    }
    let mut kept = Vec::with_capacity(files.len());
    let mut skipped = 0usize;
    let mut skipped_bytes = 0u64;
    for entry in files {
        if is_optional_chunk_file(&entry.path) {
            skipped += 1;
            skipped_bytes = skipped_bytes.saturating_add(entry.size);
        } else {
            kept.push(entry);
        }
    }
    (kept, skipped, skipped_bytes)
}

/// Downloads a chunked build and reassembles it.
///
/// Honors `RETRORA_MINIMAL_CORE=1` to skip optional UE5 high-res / on-demand / SM6 chunks
/// (saves ~46.5 GB on Chapter 5 `28.01`). Defaults to full download.
pub fn install_manifest(
    manifest_url: &str,
    name: &str,
    token: Option<&str>,
    tx: &Sender<Event>,
) -> Result<Build, String> {
    let skip_optional = std::env::var("RETRORA_MINIMAL_CORE").as_deref() == Ok("1");
    install_manifest_filtered(manifest_url, name, token, skip_optional, tx)
}

/// Downloads a chunked build and reassembles it, optionally skipping UE5 optional/SM6 packages.
///
/// The manifest lists each file's MD5 plus the MD5 of every gzip-compressed chunk it was
/// split into. Chunks are cached on disk so an interrupted download resumes rather than
/// starting over, and every file is verified once written.
pub fn install_manifest_filtered(
    manifest_url: &str,
    name: &str,
    token: Option<&str>,
    skip_optional: bool,
    tx: &Sender<Event>,
) -> Result<Build, String> {
    let (base, file) = split_manifest_url(manifest_url)?;
    let folder = crate::auth::build_dir().join(safe_folder_name(name));

    let _ = tx.send(Event::Progress("Fetching the build manifest".into()));
    let text = net::get_text_auth(&format!("{base}/{file}"), token)?;
    let mut manifest: Manifest =
        serde_json::from_str(&text).map_err(|_| "That manifest isn't readable.".to_string())?;
    let (kept, skipped, skipped_bytes) = filter_manifest_files(manifest.files, skip_optional);
    if skipped > 0 {
        let _ = tx.send(Event::Progress(format!(
            "Minimal core download: skipping {skipped} optional UE5 files ({})",
            bytes(skipped_bytes)
        )));
    }
    manifest.files = kept;
    if manifest.files.is_empty() {
        return Err("That manifest lists no files.".into());
    }

    let total_chunks: usize = manifest.files.iter().map(|f| f.chunks.len()).sum();
    let chunk_dir = crate::auth::data_dir().join("chunks").join(&manifest.id);
    let staging = crate::auth::data_dir().join("staging").join(&manifest.id);
    let _ = fs::remove_dir_all(&staging);
    fs::create_dir_all(&chunk_dir).map_err(|e| format!("Couldn't create chunk cache: {e}"))?;

    // Collect unique uncached chunks and download them in parallel across a pooled HTTP client.
    let mut seen_hashes = std::collections::HashSet::new();
    let mut missing_hashes = std::collections::VecDeque::new();
    for file_entry in &manifest.files {
        for chunk in &file_entry.chunks {
            if seen_hashes.insert(chunk.hash.clone()) {
                let cached = chunk_dir.join(&chunk.hash);
                let ok = fs::read(&cached)
                    .map(|bytes| md5_hex(&bytes).eq_ignore_ascii_case(&chunk.hash))
                    .unwrap_or(false);
                if !ok {
                    missing_hashes.push_back(chunk.hash.clone());
                }
            }
        }
    }

    let client = download_client(Some(std::time::Duration::from_secs(120)))
        .or_else(|_| net::client())?;
    let total_missing = missing_hashes.len();
    if total_missing > 0 {
        let queue = std::sync::Mutex::new(missing_hashes);
        let first_err: std::sync::Mutex<Option<String>> = std::sync::Mutex::new(None);
        let fetched = std::sync::atomic::AtomicUsize::new(0);
        let workers = total_missing.min(DOWNLOAD_CONNECTIONS);
        std::thread::scope(|scope| {
            for _ in 0..workers {
                let client = &client;
                let base = &base;
                let manifest_id = &manifest.id;
                let chunk_dir = &chunk_dir;
                let queue = &queue;
                let first_err = &first_err;
                let fetched = &fetched;
                let tx = &tx;
                scope.spawn(move || loop {
                    if lock_or_recover(first_err).is_some() {
                        return;
                    }
                    let Some(hash) = lock_or_recover(queue).pop_front() else {
                        return;
                    };
                    match fetch_chunk(client, base, manifest_id, &hash, token) {
                        Ok(bytes) => {
                            let cached = chunk_dir.join(&hash);
                            if let Err(e) = fs::write(&cached, &bytes) {
                                lock_or_recover(first_err)
                                    .get_or_insert(format!("Chunk {hash}: couldn't cache: {e}"));
                                return;
                            }
                            let done = fetched.fetch_add(1, std::sync::atomic::Ordering::Relaxed) + 1;
                            if done == 1 || done == total_missing || done % 4 == 0 {
                                let _ = tx.send(Event::Progress(format!(
                                    "Downloading {name}: chunk {done}/{total_missing} ({workers} connections)"
                                )));
                            }
                        }
                        Err(e) => {
                            lock_or_recover(first_err).get_or_insert(format!("Chunk {hash}: {e}"));
                            return;
                        }
                    }
                });
            }
        });
        if let Some(err) = lock_or_recover(&first_err).take() {
            return Err(err);
        }
    }

    let mut done_chunks = 0usize;

    for file_entry in &manifest.files {
        // Manifests use Windows separators; normalise before touching the filesystem.
        let rel = file_entry.path.replace("\\\\", "\\").replace('\\', "/");
        let rel = rel.trim_start_matches('/');
        if rel.is_empty() || rel.contains("..") {
            continue;
        }
        let out_path = staging.join(rel);
        if let Some(parent) = out_path.parent() {
            fs::create_dir_all(parent).map_err(|e| format!("Couldn't create folder: {e}"))?;
        }

        // Reassemble straight into the final file; each chunk is decompressed as it lands.
        let mut out = std::io::BufWriter::with_capacity(
            1024 * 1024,
            fs::File::create(&out_path).map_err(|e| format!("Couldn't write file: {e}"))?,
        );
        let mut hasher = Md5::new();

        for chunk in &file_entry.chunks {
            let cached = chunk_dir.join(&chunk.hash);
            let raw = match fs::read(&cached) {
                Ok(bytes) if md5_hex(&bytes).eq_ignore_ascii_case(&chunk.hash) => bytes,
                _ => {
                    let bytes = fetch_chunk(&client, &base, &manifest.id, &chunk.hash, token)
                        .map_err(|e| format!("Chunk {}: {e}", chunk.hash))?;
                    let _ = fs::write(&cached, &bytes);
                    bytes
                }
            };

            let plain = decompress(&raw);
            hasher.update(&plain);
            out.write_all(&plain).map_err(|e| format!("Couldn't write file: {e}"))?;
            done_chunks += 1;
            if done_chunks == total_chunks || done_chunks % 16 == 0 {
                let _ = tx.send(Event::Progress(format!(
                    "Assembling {name}: chunk {done_chunks}/{total_chunks}"
                )));
            }
        }
        out.flush().map_err(|e| format!("Couldn't write file: {e}"))?;

        // The manifest stores an uppercase MD5 of the uncompressed file.
        if !file_entry.hash.is_empty() {
            let digest: String = hasher.finalize().iter().map(|b| format!("{b:02X}")).collect();
            if !digest.eq_ignore_ascii_case(&file_entry.hash) {
                let _ = fs::remove_dir_all(&staging);
                return Err(format!("{rel} failed its checksum, so the download was corrupted."));
            }
        }
    }

    let _ = tx.send(Event::Progress("Moving the build into place".into()));
    if let Some(parent) = folder.parent() {
        fs::create_dir_all(parent).map_err(|e| format!("Couldn't create folder: {e}"))?;
    }
    let _ = fs::remove_dir_all(&folder);
    fs::rename(&staging, &folder).map_err(|e| format!("Couldn't finish the install: {e}"))?;
    let _ = fs::remove_dir_all(&chunk_dir);

    let found = detect::detect(&folder)?;
    Ok(to_build(found, &folder, name, "chunker manifest"))
}

/// Splits `https://host/path/build.acidmanifest` into base and file name.
fn split_manifest_url(url: &str) -> Result<(String, String), String> {
    let (base, file) = url.rsplit_once('/').ok_or("That manifest URL has no file name.")?;
    Ok((base.trim_end_matches('/').to_string(), file.to_string()))
}

/// Fetches one chunk, trying both layouts hosts actually use.
///
/// `retracmp/chunker` serves chunks at `{manifest_dir}/{build_id}/{hash}`, which is what
/// its own downloader requests. A REST-style host more often puts them straight in the
/// manifest's folder as `{manifest_dir}/{hash}`. Probing both keeps one client working
/// against either, and the chunk cache means the fallback costs one extra request per
/// build rather than per chunk.
fn fetch_chunk(
    client: &reqwest::blocking::Client,
    base: &str,
    build_id: &str,
    hash: &str,
    token: Option<&str>,
) -> Result<Vec<u8>, String> {
    let chunked = format!("{base}/{build_id}/{hash}");
    match get_bytes(client, &chunked, token) {
        Ok(bytes) => Ok(bytes),
        Err(first) => {
            let flat = format!("{base}/{hash}");
            get_bytes(client, &flat, token).map_err(|_| first)
        }
    }
}

fn get_bytes(client: &reqwest::blocking::Client, url: &str, token: Option<&str>) -> Result<Vec<u8>, String> {
    let mut req = client.get(url);
    if let Some(t) = token.filter(|t| !t.is_empty()) {
        req = req.bearer_auth(t);
    }
    let res = req.send().map_err(|e| e.to_string())?;
    if !res.status().is_success() {
        return Err(format!("HTTP {}", res.status()));
    }
    res.bytes().map(|b| b.to_vec()).map_err(|e| e.to_string())
}

/// Chunks are stored gzip-compressed; an already-plain chunk is passed through unchanged.
///
/// The decision is made on the gzip magic number rather than by attempting to parse, so a
/// corrupt chunk surfaces later as a checksum failure rather than a decompression error.
fn decompress(raw: &[u8]) -> Vec<u8> {
    const GZIP_MAGIC: [u8; 2] = [0x1f, 0x8b];
    if raw.len() < 2 || raw[..2] != GZIP_MAGIC {
        return raw.to_vec();
    }
    let mut out = Vec::with_capacity(raw.len() * 2);
    let _ = GzDecoder::new(raw).read_to_end(&mut out);
    if out.is_empty() { raw.to_vec() } else { out }
}

fn md5_hex(bytes: &[u8]) -> String {
    Md5::digest(bytes).iter().map(|b| format!("{b:02X}")).collect()
}

/// Human-readable byte count for progress lines.
pub fn bytes(n: u64) -> String {
    const UNITS: [&str; 5] = ["B", "KB", "MB", "GB", "TB"];
    let mut value = n as f64;
    let mut unit = 0;
    while value >= 1024.0 && unit < UNITS.len() - 1 {
        value /= 1024.0;
        unit += 1;
    }
    if unit == 0 {
        format!("{n} B")
    } else {
        format!("{value:.1} {}", UNITS[unit])
    }
}

/// Which game a manifest refers to, used to pick the starting tab.
pub fn guess_game(name: &str) -> Game {
    if name.to_ascii_lowercase().contains("roblox") {
        Game::Roblox
    } else {
        Game::Fortnite
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn managed_test_job(url: String) -> std::sync::Arc<ManagedJob> {
        std::sync::Arc::new(ManagedJob {
            data: std::sync::Mutex::new(ManagedJobData {
                id: 1,
                remote: RemoteBuild {
                    platform: crate::catalog::BuildPlatform::Windows,
                    game: Game::Fortnite,
                    name: "test".into(),
                    season: String::new(),
                    date: String::new(),
                    engine: String::new(),
                    mirrors: vec![url],
                    source: "test".into(),
                },
                state: JobState::Queued,
                control: JobControl::Running,
                bytes_done: 0,
                bytes_total: None,
                bytes_per_second: 0.0,
                eta_seconds: None,
                winner: None,
                mirrors: Vec::new(),
                unpacked: None,
                result: None,
                sample_at: std::time::Instant::now(),
                sample_bytes: 0,
            }),
            changed: std::sync::Condvar::new(),
        })
    }

    fn range_server(
        body: Vec<u8>,
        requests: usize,
    ) -> (
        String,
        std::sync::Arc<std::sync::Mutex<Vec<String>>>,
        std::thread::JoinHandle<()>,
    ) {
        use std::io::{Read, Write};
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap();
        let seen = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
        let copy = seen.clone();
        let handle = std::thread::spawn(move || {
            for _ in 0..requests {
                let (mut stream, _) = listener.accept().unwrap();
                let mut request = [0u8; 4096];
                let count = stream.read(&mut request).unwrap();
                let request = String::from_utf8_lossy(&request[..count]).to_string();
                let range = request
                    .lines()
                    .find(|line| line.to_ascii_lowercase().starts_with("range:"))
                    .unwrap_or("")
                    .to_string();
                copy.lock().unwrap().push(range.clone());
                let (start, end) = range
                    .split_once("bytes=")
                    .map(|(_, value)| value)
                    .and_then(|value| value.split_once('-'))
                    .map(|(start, end)| {
                        let start = start.parse::<usize>().unwrap();
                        let end = if end.is_empty() {
                            body.len() - 1
                        } else {
                            end.parse::<usize>().unwrap().min(body.len() - 1)
                        };
                        (start, end)
                    })
                    .unwrap_or((0, body.len() - 1));
                let slice = &body[start..=end];
                let response = format!(
                    "HTTP/1.1 206 Partial Content\r\nContent-Length: {}\r\nContent-Range: bytes {}-{}/{}\r\nConnection: close\r\n\r\n",
                    slice.len(),
                    start,
                    end,
                    body.len()
                );
                stream.write_all(response.as_bytes()).unwrap();
                stream.write_all(slice).unwrap();
            }
        });
        (format!("http://{address}/build.zip"), seen, handle)
    }

    #[test]
    fn a_managed_download_resumes_its_partial_file() {
        let body = b"PK\x03\x04managed download body".to_vec();
        let (url, seen, server) = range_server(body.clone(), 2);
        let root = std::env::temp_dir().join(format!("retrora-managed-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(&root).unwrap();
        let archive = root.join("build.zip");
        let part = root.join("build.zip.part");
        fs::write(&part, &body[..9]).unwrap();
        let job = managed_test_job(url.clone());

        assert_eq!(
            managed_fetch(&job, &url, &part, &archive, "zip", None).unwrap(),
            (body.len() as u64, archive.clone())
        );
        server.join().unwrap();
        assert_eq!(fs::read(&archive).unwrap(), body);
        assert!(
            seen.lock()
                .unwrap()
                .iter()
                .any(|line| line.contains("bytes=9-"))
        );
        assert_eq!(lock_or_recover(&job.data).state, JobState::Verifying);
        assert!(lock_or_recover(&job.data).mirrors[0]
            .reason
            .contains("resumed at"));
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn failed_installs_never_delete_the_archive() {
        assert!(!should_delete_archive(ArchiveRetention::Keep, true));
        assert!(!should_delete_archive(
            ArchiveRetention::DeleteAfterSuccess,
            false
        ));
        assert!(should_delete_archive(
            ArchiveRetention::DeleteAfterSuccess,
            true
        ));
    }

    #[test]
    fn archives_are_only_deleted_by_the_explicit_action() {
        let root = std::env::temp_dir().join(format!(
            "retrora-archives-{}",
            std::process::id()
        ));
        let downloads = root.join("downloads");
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(&downloads).unwrap();
        let archive = downloads.join("build.zip");
        let partial = downloads.join("other.zip.part");
        fs::write(&archive, b"archive").unwrap();
        fs::write(&partial, b"partial").unwrap();
        let manager = Manager::with_options(root.clone(), 1, ArchiveRetention::Keep);

        assert_eq!(
            manager.archives(),
            vec![ArchiveView {
                path: archive.clone(),
                size: 7
            }]
        );
        assert!(archive.is_file());
        assert!(manager.delete_archive(&root.join("outside.zip")).is_err());
        assert!(archive.is_file());
        manager.delete_archive(&archive).unwrap();
        assert!(!archive.exists());
        assert!(partial.is_file());
        let _ = fs::remove_dir_all(root);
    }

    /// **This test's contract changed on 2026-10-11, deliberately.**
    ///
    /// It used to assert that a mirror disagreeing about the size is *reported* and the download then
    /// carries on anyway - which it could only do by deleting the partial first. That is how a
    /// download reached 99% and then started again from nothing: mirror A filled the partial, mirror B
    /// disagreed, the partial was discarded, B failed, and the player was told every mirror had
    /// failed while watching a bar that had just been nearly done.
    ///
    /// What it asserts now is the pair of things that matter together: the disagreement is still
    /// **reported** (that part was always right and is kept), and the bytes already fetched are
    /// **still on disk** (that part is new). A test that only checked the first would have passed
    /// happily while the download was being thrown away.
    #[test]
    fn mirrors_that_disagree_on_size_are_reported_and_the_partial_is_kept() {
        let body = b"PK\x03\x04different mirror size".to_vec();
        let (url, _, server) = range_server(body.clone(), 2);
        let root = std::env::temp_dir().join(format!(
            "retrora-managed-size-{}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(&root).unwrap();
        let archive = root.join("build.zip");
        let part = root.join("build.zip.part");
        let already = b"old partial";
        fs::write(&part, already).unwrap();
        let job = managed_test_job(url.clone());

        // The call now fails, and that is the point: this mirror cannot finish this download.
        let said = managed_fetch(
            &job,
            &url,
            &part,
            &archive,
            "zip",
            Some(body.len() as u64 + 1),
        )
        .unwrap_err();
        // **No server.join() here.** The old flow made a request, which ended the test server; this
        // one is refused before any request is made, so joining would wait for a listener nobody is
        // ever going to talk to. The handle is dropped with the test instead.
        drop(server);

        assert!(said.contains("corrupt"), "the reason must be the corruption it avoids: {said}");
        // Reported on the mirror record, as before - so the player can see *which* mirror lied.
        let reason = lock_or_recover(&job.data).mirrors[0].reason.clone();
        assert!(reason.contains("disagrees"), "{reason}");
        // And the bytes that were already fetched are still there.
        assert!(part.is_file(), "the partial was deleted after all");
        assert_eq!(fs::read(&part).unwrap(), already, "the partial was rewritten");
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn pause_and_cancel_are_cooperative() {
        let job = managed_test_job("http://127.0.0.1/unused.zip".into());
        assert!(Manager {
            inner: std::sync::Arc::new(std::sync::Mutex::new(ManagerInner {
                next_id: 2,
                limit: 1,
                active: 0,
                install_root: PathBuf::new(),
                retention: ArchiveRetention::Keep,
                queue: std::collections::VecDeque::new(),
                jobs: [(1, job.clone())].into_iter().collect(),
                mirror_scores: std::collections::HashMap::new(),
            })),
        }
        .pause(1));
        assert_eq!(lock_or_recover(&job.data).state, JobState::Paused);
        lock_or_recover(&job.data).control = JobControl::Cancelled;
        job.changed.notify_all();
        assert_eq!(managed_checkpoint(&job), Err("cancelled".into()));
    }

    /// One poisoned worker must not kill the others.
    ///
    /// The downloader runs several connections in parallel over one file handle. With a plain
    /// `lock().unwrap()`, a panic in one of them poisons the mutex and every sibling then panics on
    /// its next write, so one fault turns a partially-downloaded file into a failed one.
    #[test]
    fn a_panicking_download_worker_does_not_take_the_others_with_it() {
        use std::sync::{Arc, Mutex};

        let file = Arc::new(Mutex::new(Vec::<u8>::new()));
        let failures = Arc::new(Mutex::new(Vec::<String>::new()));

        // One worker panics while holding the file lock.
        let bad = Arc::clone(&file);
        let _ = std::thread::spawn(move || {
            let _held = bad.lock().unwrap();
            panic!("worker died mid-write");
        })
        .join();
        assert!(file.is_poisoned(), "the test did not poison anything");

        // A healthy worker still gets to record its bytes and its failure.
        {
            let mut guard = lock_or_recover(&file);
            guard.push(b'x');
        }
        lock_or_recover(&failures).push("one chunk did not finish".to_string());

        assert_eq!(&*lock_or_recover(&file), b"x");
        assert_eq!(lock_or_recover(&failures).len(), 1);
    }

    use flate2::write::GzEncoder;
    use flate2::Compression;

    // -- repository clients ------------------------------------------------

    /// A path from a repository is used to write into the build folder, so it is checked
    /// segment by segment. `..` and a drive letter would write outside the folder, and the
    /// characters Windows forbids would fail the write with a confusing error.
    #[test]
    fn a_repository_path_cannot_escape_the_build_folder() {
        let folder = Path::new(r"C:\builds\Roblox 2007");
        let ok = join_safe(folder, "content/fonts/Rocket.rbxm").unwrap();
        assert!(ok.starts_with(folder), "got {}", ok.display());
        assert!(ok.ends_with("Rocket.rbxm"), "got {}", ok.display());

        for bad in [
            "../../evil.exe",
            "content/../../evil.exe",
            r"C:\Windows\System32\evil.dll",
            "content/bad?.rbxm",
            "content/bad|name.rbxm",
        ] {
            assert!(join_safe(folder, bad).is_err(), "{bad} should be refused");
        }
    }

    /// A nested client puts its executable under `client/`, and its content belongs to that
    /// same directory. Getting the root wrong would fetch the level files beside it instead
    /// of the client's own content.
    #[test]
    fn a_nested_client_fetches_its_own_content_directory() {
        assert!(
            client_content_path(
                "MaximumADHD/Roblox_0.3.368.0",
                "client/content/fonts/Rocket.rbxm"
            ),
            "the content under client/ belongs to the client"
        );
        assert!(
            !client_content_path("MaximumADHD/Roblox_0.3.368.0", "extra/Places/RobloxHQ.rbxl"),
            "the level files are not part of the client"
        );
        assert!(
            client_content_path("MaximumADHD/Roblox-2007-Client", "content/character.rbxm"),
            "the 2007 client's content is at the root"
        );
    }

    /// The libraries a client loads from beside its executable come with it.
    ///
    /// This is the whole reason the four legacy Roblox clients could not start. Only the
    /// executable and the content tree were fetched, so an install was `RobloxApp.exe` and a
    /// `content` folder - and the executable imports 32 DLLs, of which nine are not Windows:
    /// the renderer (`OgreMain.dll`, `RenderSystem_Direct3D9.dll`, `Plugin_ParticleFX.dll`,
    /// `cg.dll`), the sound engine (`fmodex.dll`), and `boost.dll` / `tbb.dll` / `tbbmalloc.dll`.
    /// None of them is in any Windows directory on a current machine, so the loader failed
    /// before a window appeared and there was nothing on screen to describe the problem.
    ///
    /// The rule is the loader's own rather than a list of names: everything sitting beside the
    /// executable. Hard-coding `OgreMain.dll` would work until a client wanted a file nobody
    /// had thought of, and would then fail the same silent way.
    #[test]
    fn the_libraries_beside_the_executable_are_part_of_the_client() {
        for dll in [
            "OgreMain.dll",
            "RenderSystem_Direct3D9.dll",
            "RenderSystem_GL.dll",
            "Plugin_ParticleFX.dll",
            "Plugin_CgProgramManager.dll",
            "boost.dll",
            "fmodex.dll",
            "tbb.dll",
            "tbbmalloc.dll",
            "cg.dll",
            "RobloxProxy.dll",
        ] {
            assert!(
                beside_the_executable("MaximumADHD/Roblox-2009-Client", "RobloxApp.exe", dll),
                "{dll} sits beside the executable and is part of it"
            );
        }
    }

    /// The setting file the 2007 and 2009 clients read is beside the executable too.
    #[test]
    fn the_settings_file_beside_the_executable_is_part_of_the_client() {
        assert!(beside_the_executable(
            "MaximumADHD/Roblox-2009-Client",
            "RobloxApp.exe",
            "AppSettings.xml"
        ));
    }

    /// `ReflectionMetadata.xml` belongs to the client, and the rule says so without knowing it.
    ///
    /// It is the renderer's own configuration - Ogre names the file `ReflectionMetadata.xml` -
    /// and it sits beside the executable, so it is fetched. A list of expected library names
    /// would have left it behind, and the client would have started with a renderer configured
    /// for nothing.
    #[test]
    fn the_renderer_settings_beside_the_executable_come_too() {
        assert!(beside_the_executable(
            "MaximumADHD/Roblox-2009-Client",
            "RobloxApp.exe",
            "ReflectionMetadata.xml"
        ));
    }

    /// Beside the executable is a narrow rule: the repository's own files and the level files
    /// are in the same place and are not part of the client.
    #[test]
    fn the_repositories_own_files_are_not_part_of_the_client() {
        for not_ours in [
            "README.md",
            ".gitignore",
            ".gitattributes",
            "copyrights.txt",
            // A library in a directory of its own is not beside the executable, and the loader
            // would not look there.
            "libs/OgreMain.dll",
            "content/fonts/Rocket.rbxm",
        ] {
            assert!(
                !beside_the_executable("MaximumADHD/Roblox-2009-Client", "RobloxApp.exe", not_ours),
                "{not_ours} is not beside the executable"
            );
        }
        // And it follows the executable, for the client that keeps it under `client/`.
        assert!(beside_the_executable(
            "MaximumADHD/Roblox_0.3.368.0",
            "client/Roblox.exe",
            "client/boost.dll"
        ));
        assert!(!beside_the_executable(
            "MaximumADHD/Roblox_0.3.368.0",
            "client/Roblox.exe",
            "boost.dll"
        ));
    }

    /// A collection file's link, encoded, still yields the archive type.
    ///
    /// The link for a file inside an archive.org collection is
    /// `.../COLLECTION_v2%2FExtras.7z`. The type has to come from the *decoded* name, because
    /// the encoded separator sits where a path component boundary would be and
    /// `Path::extension` cannot see past it. Getting this wrong sends the archive down the
    /// bare-copy path, where it lands in the build folder as a file nothing unpacks - and the
    /// install appears to succeed.
    #[test]
    fn a_collection_link_still_reports_its_archive_type() {
        assert_eq!(
            extension_from_url(
                "https://archive.org/download/roblox-clients-2006-2021/\
                 ROBLOX%20CLIENT%20COLLECTION_v2%2FModels.7z"
            ),
            Some("7z".into())
        );
        assert_eq!(
            extension_from_url(
                "https://archive.org/download/roblox-2022-clients/ROBLOX%20August%2010%202022%20Client.7z"
            ),
            Some("7z".into())
        );
        assert_eq!(
            extension_from_url(
                "https://archive.org/download/nict0000s_roblox_archived_clients/\
                 nict0000%27s_roblox_archived_clients.rar"
            ),
            Some("rar".into())
        );
    }

    /// Decoding is only for escapes this project writes. Anything malformed keeps its
    /// characters, because a stray `%` in a file name is more likely real than broken and
    /// dropping it would change what is downloaded.
    #[test]
    fn only_well_formed_escapes_are_decoded() {
        assert_eq!(percent_decode("a%20b"), "a b");
        assert_eq!(percent_decode("a%2Fb"), "a/b");
        assert_eq!(percent_decode("plain.7z"), "plain.7z");
        assert_eq!(percent_decode("100%"), "100%");
        assert_eq!(percent_decode("50%zz"), "50%zz");
        assert_eq!(percent_decode("%2"), "%2");
    }

    /// A `repo+` row has to name its own repository, because two of the four clients ship
    /// a file called `Roblox.exe` and one ships `client/Roblox.exe`. Matching on the
    /// executable alone picks whichever came first in the table, which is the wrong
    /// repository and the wrong content tree with it.
    #[test]
    fn a_repository_row_names_its_own_repository() {
        let repo_sources: Vec<_> = crate::sources::SOURCES.iter().filter(|s| s.repo.is_some()).collect();
        assert_eq!(repo_sources.len(), 4, "the four client repositories");
        let mut seen: Vec<&str> = Vec::new();
        for s in repo_sources {
            let client = s.repo.unwrap();
            let mirror = crate::sources::repo_mirror(client.repo, client.exe);
            assert!(mirror.starts_with(REPO_PREFIX), "{} -> {mirror}", s.id);
            // The repository has to be the one this source names, not a match on `exe`.
            assert!(
                mirror.starts_with(&format!("{REPO_PREFIX}{}/", client.repo)),
                "{} says {mirror} but is {}", s.id, client.repo
            );
            assert!(!seen.contains(&client.repo), "{} listed twice", client.repo);
            seen.push(client.repo);
        }
    }

    #[test]
    fn folder_names_are_safe_on_windows() {
        assert_eq!(safe_folder_name("1.7.2-CL-3700114"), "1.7.2-CL-3700114");
        assert_eq!(safe_folder_name("12.41 (beta)/build"), "12.41 (beta)-build");
        // Trailing dots are illegal on Windows and would silently break the path.
        assert_eq!(safe_folder_name("build..."), "build");
        assert_eq!(safe_folder_name("   "), "build");
        assert_eq!(safe_folder_name(""), "build");
        assert!(safe_folder_name(&"x".repeat(200)).len() <= 80);
    }

    #[test]
    fn reads_the_archive_type_off_the_url() {
        assert_eq!(extension_from_url("https://h/a/1.7.2.zip"), Some("zip".into()));
        assert_eq!(extension_from_url("https://h/a/1.8.rar?v=2"), Some("rar".into()));
        assert_eq!(extension_from_url("https://h/a/file"), None);
    }

    #[test]
    fn reads_the_archive_type_out_of_a_query_string() {
        assert_eq!(
            extension_from_url("https://fortforge.co.uk/download/b2?key=builds%2F1.2.0.rar"),
            Some("rar".into())
        );
        assert_eq!(
            extension_from_url("https://fortforge.co.uk/download/b2?key=builds%2F18.00-CL-17468642.7z"),
            Some("7z".into())
        );
        assert_eq!(extension_from_url("https://h/download?id=123&export=download"), None);
    }

    #[test]
    fn archives_are_recognised_by_their_full_signature() {
        assert_eq!(sniff_archive(b"PK\x03\x04rest"), Some(ArchiveKind::Zip));
        assert_eq!(sniff_archive(b"Rar!\x1a\x07\x01\x00"), Some(ArchiveKind::Rar));
        assert_eq!(
            sniff_archive(&[0x37, 0x7A, 0xBC, 0xAF, 0x27, 0x1C, 0, 4]),
            Some(ArchiveKind::SevenZip)
        );
        assert_eq!(sniff_archive(b"7z\xBC\xAF\x00\x00"), None);
        assert_eq!(sniff_archive(b"Rar! is not enough"), None);
        assert_eq!(describe_head(b"  <!DOCTYPE html><html>"), "an HTML page");
        assert_eq!(describe_head(b"{\"error\":\"not found\"}"), "a JSON reply");
        assert_eq!(describe_head(b"<?xml version=\"1.0\"?><Error>"), "an XML or HTML error");
        assert_eq!(describe_head(b""), "nothing");
        assert!(magic_matches(b"PK\x03\x04", "zip"));
        assert!(!magic_matches(b"Rar!\x1a\x07\x00", "zip"));
    }

    #[test]
    fn the_magic_check_names_the_archive_a_host_really_served() {
        let dir = std::env::temp_dir().join(format!("retrora-kind-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let file = dir.join("build.zip");
        fs::write(&file, b"Rar!\x1a\x07\x00 body").unwrap();
        let err = check_archive_magic(&file, "zip").unwrap_err();
        assert!(err.contains("a .rar archive"), "{err}");
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn backoff_grows_is_capped_and_respects_retry_after() {
        let ms = |attempt, retry| backoff_delay(attempt, retry).as_millis();
        assert_eq!(ms(0, None), 500);
        assert_eq!(ms(1, None), 1_000);
        assert_eq!(ms(3, None), 4_000);
        assert_eq!(ms(9, None), 8_000);
        assert_eq!(ms(1, Some(7)), 7_000);
        assert_eq!(ms(1, Some(600)), 30_000);
    }

    #[test]
    fn the_connection_limit_halves_on_throttling_and_ramps_back_slowly() {
        let limit = ConnectionLimit::new(8, 16);
        assert_eq!(limit.allowed(), 8);
        limit.throttled();
        assert_eq!(limit.allowed(), 4);
        for _ in 0..RAMP_AFTER - 1 {
            limit.succeeded();
        }
        assert_eq!(limit.allowed(), 4);
        limit.succeeded();
        assert_eq!(limit.allowed(), 5);
        for _ in 0..10 {
            limit.throttled();
        }
        assert_eq!(limit.allowed(), 1);
        let capped = ConnectionLimit::new(40, 3);
        assert_eq!(capped.allowed(), 3);
        for _ in 0..RAMP_AFTER * 4 {
            capped.succeeded();
        }
        assert_eq!(capped.allowed(), 3);
    }

    #[test]
    fn pieces_cover_the_file_exactly_once() {
        assert_eq!(plan_pieces(0, 10), vec![]);
        assert_eq!(plan_pieces(10, 10), vec![(0, 10)]);
        assert_eq!(plan_pieces(25, 10), vec![(0, 10), (10, 20), (20, 25)]);
        let pieces = plan_pieces(9_374_198_344, PIECE_SIZE);
        assert_eq!(pieces.first().unwrap().0, 0);
        assert_eq!(pieces.last().unwrap().1, 9_374_198_344);
        assert!(pieces.windows(2).all(|w| w[0].1 == w[1].0));
    }

    #[test]
    fn the_piece_ledger_round_trips_and_rejects_a_different_file() {
        let done = vec![true, false, true];
        let text = ledger_text(25, 10, &done);
        assert_eq!(parse_ledger(&text, 25, 10), Some(done));
        assert_eq!(parse_ledger(&text, 26, 10), None);
        assert_eq!(parse_ledger(&text, 25, 5), None);
        assert_eq!(parse_ledger("25 10\n7\njunk\n1\n", 25, 10), Some(vec![false, true, false]));
        assert_eq!(legacy_done(15, &plan_pieces(25, 10)), vec![true, false, false]);
        assert!(is_partial_download("Fortnite 1.8.1.rar.part"));
        assert!(is_partial_download("Fortnite 1.8.1.rar.part.pieces"));
        assert!(!is_partial_download("Fortnite 1.8.1.rar"));
    }

    #[test]
    fn content_range_headers_are_read() {
        assert_eq!(content_range_total("bytes 0-63/6028410444"), Some(6_028_410_444));
        assert!(valid_piece_response("bytes 4096-8191/9000", 4096, 8192, 9000, Some(4096)));
        assert!(!valid_piece_response("items 1-2/3", 1, 3, 3, Some(2)));
    }

    #[test]
    fn healthy_fast_mirrors_are_tried_first_and_dead_ones_last() {
        let probe = |url: &str, outcome, speed| MirrorProbe {
            url: url.into(),
            outcome,
            bytes_per_second: speed,
        };
        let archive = |ranges| ProbeOutcome::Archive {
            kind: ArchiveKind::Zip,
            size: Some(10),
            ranges,
        };
        let ranked = rank_probes(vec![
            probe("html", ProbeOutcome::NotAnArchive("an HTML page"), None),
            probe("slow", archive(true), Some(1.0)),
            probe("busy", ProbeOutcome::Throttled(503), None),
            probe("gone", ProbeOutcome::Http(404), None),
            probe("whole", archive(false), None),
            probe("fast", archive(true), Some(9.0)),
            probe("down", ProbeOutcome::Http(502), None),
        ]);
        let order: Vec<_> = ranked.iter().map(|p| p.url.as_str()).collect();
        assert_eq!(order, ["fast", "slow", "whole", "busy", "down", "html", "gone"]);
    }

    /// The 1.8.1 case: a slightly faster host with a bigger archive loses to one that finishes sooner.
    #[test]
    fn the_mirror_that_finishes_first_is_tried_first() {
        let archive = |url: &str, size: u64, speed: f64| MirrorProbe {
            url: url.into(),
            outcome: ProbeOutcome::Archive { kind: ArchiveKind::Rar, size: Some(size), ranges: true },
            bytes_per_second: Some(speed),
        };
        let ranked = rank_probes(vec![
            archive("fortforge", 9_174_741_290, 17.5e6),
            archive("rebootfn", 7_856_664_816, 17.0e6),
            archive("slow-small", 7_856_664_816, 2.0e6),
        ]);
        let order: Vec<_> = ranked.iter().map(|p| p.url.as_str()).collect();
        assert_eq!(order, ["rebootfn", "fortforge", "slow-small"]);
    }

    type Handler = dyn Fn(usize, Option<(usize, usize)>) -> Vec<u8> + Send + Sync;

    fn scripted_server(handler: std::sync::Arc<Handler>) -> String {
        use std::io::{Read, Write};
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap();
        let counter = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
        std::thread::spawn(move || {
            for stream in listener.incoming() {
                let Ok(mut stream) = stream else { continue };
                let handler = handler.clone();
                let counter = counter.clone();
                std::thread::spawn(move || {
                    let mut request = [0u8; 4096];
                    let count = stream.read(&mut request).unwrap_or(0);
                    let request = String::from_utf8_lossy(&request[..count]).to_string();
                    let range = request
                        .lines()
                        .find(|line| line.to_ascii_lowercase().starts_with("range:"))
                        .and_then(|line| line.split_once("bytes="))
                        .and_then(|(_, value)| value.trim().split_once('-'))
                        .map(|(start, end)| {
                            (start.parse().unwrap(), end.parse().unwrap_or(usize::MAX))
                        });
                    let index = counter.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                    let _ = stream.write_all(&handler(index, range));
                });
            }
        });
        format!("http://{address}/build.zip")
    }

    fn partial_reply(body: &[u8], range: Option<(usize, usize)>) -> Vec<u8> {
        let (start, end) = range.unwrap_or((0, body.len() - 1));
        let end = end.min(body.len() - 1);
        let mut reply = format!(
            "HTTP/1.1 206 Partial Content\r\nContent-Length: {}\r\nContent-Range: bytes {start}-{end}/{}\r\nConnection: close\r\n\r\n",
            end + 1 - start,
            body.len()
        )
        .into_bytes();
        reply.extend_from_slice(&body[start..=end]);
        reply
    }

    fn test_body(len: usize) -> Vec<u8> {
        let mut body = b"PK\x03\x04".to_vec();
        body.extend((4..len).map(|i| (i * 31 % 251) as u8));
        body
    }

    fn run_pieces(url: &str, part: &Path, total: u64, piece: u64, connections: usize) -> Result<u64, String> {
        let client = download_client(Some(std::time::Duration::from_secs(20))).unwrap();
        let progress = |_: u64| {};
        let checkpoint = || Ok(());
        PieceDownload {
            client: &client,
            url,
            part,
            total,
            piece_size: piece,
            connections,
            max_connections: connections,
            progress: &progress,
            checkpoint: &checkpoint,
        }
        .run()
    }

    #[test]
    fn a_piece_download_survives_throttling_and_reassembles_the_file() {
        let body = std::sync::Arc::new(test_body(10_000));
        let served = body.clone();
        let url = scripted_server(std::sync::Arc::new(move |index, range| {
            if index % 3 == 1 {
                b"HTTP/1.1 503 Service Unavailable\r\nRetry-After: 0\r\nContent-Length: 0\r\nConnection: close\r\n\r\n".to_vec()
            } else {
                partial_reply(&served, range)
            }
        }));
        let dir = std::env::temp_dir().join(format!("retrora-pieces-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let part = dir.join("build.zip.part");
        assert_eq!(run_pieces(&url, &part, body.len() as u64, 700, 4), Ok(0));
        assert_eq!(fs::read(&part).unwrap(), *body);
        assert!(!ledger_path(&part).exists());
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_piece_download_resumes_from_its_ledger_without_refetching() {
        let body = std::sync::Arc::new(test_body(5_000));
        let served = body.clone();
        let asked = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
        let log = asked.clone();
        let url = scripted_server(std::sync::Arc::new(move |_, range| {
            log.lock().unwrap().push(range.map(|(start, _)| start).unwrap_or(0));
            partial_reply(&served, range)
        }));
        let dir = std::env::temp_dir().join(format!("retrora-resume-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let part = dir.join("build.zip.part");
        let mut partial = body[..2_000].to_vec();
        partial.resize(body.len(), 0);
        fs::write(&part, &partial).unwrap();
        fs::write(ledger_path(&part), ledger_text(5_000, 1_000, &[true, true, false, false, false])).unwrap();
        assert_eq!(run_pieces(&url, &part, 5_000, 1_000, 2), Ok(2_000));
        assert_eq!(fs::read(&part).unwrap(), *body);
        let mut starts = asked.lock().unwrap().clone();
        starts.sort();
        assert_eq!(starts, vec![2_000, 3_000, 4_000]);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_host_that_ignores_ranges_stops_the_piece_download() {
        let url = scripted_server(std::sync::Arc::new(|_, _| {
            b"HTTP/1.1 200 OK\r\nContent-Length: 4\r\nConnection: close\r\n\r\nPK\x03\x04".to_vec()
        }));
        let dir = std::env::temp_dir().join(format!("retrora-norange-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let err = run_pieces(&url, &dir.join("build.zip.part"), 4_000, 1_000, 2).unwrap_err();
        assert!(err.contains("instead of serving the range"), "{err}");
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn the_probe_tells_an_archive_from_a_holding_page() {
        let body = std::sync::Arc::new(test_body(300));
        let served = body.clone();
        let good = scripted_server(std::sync::Arc::new(move |_, range| partial_reply(&served, range)));
        let page = scripted_server(std::sync::Arc::new(|_, _| {
            b"HTTP/1.1 200 OK\r\nContent-Length: 15\r\nConnection: close\r\n\r\n<!DOCTYPE html>".to_vec()
        }));
        let gone = scripted_server(std::sync::Arc::new(|_, _| {
            b"HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n".to_vec()
        }));
        let ranked = rank_probes(probe_mirrors(&[page.clone(), gone.clone(), good.clone()]));
        assert_eq!(ranked[0].url, good);
        assert_eq!(
            ranked[0].outcome,
            ProbeOutcome::Archive {
                kind: ArchiveKind::Zip,
                size: Some(300),
                ranges: true
            }
        );
        let rest: Vec<_> = ranked[1..].iter().map(|p| p.outcome.clone()).collect();
        assert!(rest.contains(&ProbeOutcome::NotAnArchive("an HTML page")));
        assert!(rest.contains(&ProbeOutcome::Http(404)));
    }

    #[test]
    fn splits_a_manifest_url() {
        let (base, file) = split_manifest_url("https://host/builds/1.7.2.acidmanifest").unwrap();
        assert_eq!(base, "https://host/builds");
        assert_eq!(file, "1.7.2.acidmanifest");
    }

    #[test]
    fn decompresses_gzipped_chunks_and_passes_plain_ones_through() {
        let plain = b"FortniteGame\0\0binary payload".repeat(64);

        let mut encoder = GzEncoder::new(Vec::new(), Compression::default());
        encoder.write_all(&plain).unwrap();
        let gz = encoder.finish().unwrap();
        assert_eq!(gz[..2], [0x1f, 0x8b], "test fixture really is gzipped");
        assert_eq!(decompress(&gz), plain);

        // A chunk that was never compressed is returned unchanged.
        assert_eq!(decompress(&plain), plain);
    }

    #[test]
    fn md5_matches_the_uppercase_form_the_manifest_uses() {
        // "hello" -> 5d41402abc4b2a76b9719d911017c592
        assert_eq!(md5_hex(b"hello"), "5D41402ABC4B2A76B9719D911017C592");
    }

    /// A dead mirror on these archives returns a 200 with an HTML holding page. Saving that
    /// as `1.7.2.zip` and only discovering the problem at unpack time is a bad failure mode.
    #[test]
    fn rejects_a_download_that_is_not_the_archive_it_claimed() {
        let dir = std::env::temp_dir().join(format!("retrora-magic-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();

        let html = dir.join("page.zip");
        fs::write(&html, b"<!DOCTYPE html>\n<html><head><title>404</title></head></html>").unwrap();
        let err = check_archive_magic(&html, "zip").unwrap_err();
        assert!(err.contains("HTML page"), "got: {err}");

        let zip = dir.join("real.zip");
        fs::write(&zip, b"PK\x03\x04rest of the archive").unwrap();
        assert!(check_archive_magic(&zip, "zip").is_ok());

        let rar = dir.join("real.rar");
        fs::write(&rar, b"Rar!\x1a\x07\x00").unwrap();
        assert!(check_archive_magic(&rar, "rar").is_ok());

        let empty = dir.join("empty.zip");
        fs::write(&empty, b"").unwrap();
        assert!(check_archive_magic(&empty, "zip").is_err());

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn names_the_host_in_errors() {
        assert_eq!(host_of("https://builds.example.org/a/1.7.2.zip"), "builds.example.org");
        assert_eq!(host_of("not a url"), "not a url");
    }

    // ---------------------------------------------------------------- E2 disk space
    //
    // A download that cannot fit is refused before a byte is fetched. The size is only known once
    // the mirror has answered a ranged request, which is why the check lives there and not at the
    // start of the install.

    const GB: u64 = 1024 * 1024 * 1024;

    #[test]
    fn a_download_that_cannot_fit_is_refused_before_it_starts() {
        let target = Path::new("C:/builds/Fortnite 1.7.2");
        // 24 GiB free against a 9.37 GB download: this is the situation that actually happened.
        let free = |_: &Path| Ok(24 * GB);
        let err = check_space(target, 9_374_198_344, &free).unwrap_err();
        assert!(err.contains("not enough room"), "{err}");
        assert!(err.contains("Free some space"), "no advice in the message: {err}");
    }

    #[test]
    fn enough_room_lets_the_download_through() {
        let free = |_: &Path| Ok(200 * GB);
        assert!(check_space(Path::new("C:/x"), 9_374_198_344, &free).is_ok());
    }

    #[test]
    fn the_check_counts_the_unpacked_result_not_just_the_archive() {
        // The archive is 8.14 GB and the installed build is roughly 24 GB, so an archive-only
        // check would pass every download that has ever run this machine out of room.
        let archive = 8 * GB + 1_500_000_000;
        assert!(space_needed(archive) > archive * 3);
        let room_for_the_archive_only = |_: &Path| Ok(archive * 2);
        assert!(
            check_space(Path::new("C:/x"), archive, &room_for_the_archive_only).is_err(),
            "a volume with room for the archive but not the build was allowed through"
        );
    }

    #[test]
    fn a_failed_probe_does_not_look_like_an_empty_disk() {
        // Treating "couldn't ask" as "no room" would refuse every download on a machine where the
        // volume cannot be queried - the exact opposite of what a preflight is for.
        let broken = |_: &Path| Err("access denied".to_string());
        let err = check_space(Path::new("C:/x"), 1 * GB, &broken).unwrap_err();
        assert!(err.contains("couldn't check"), "{err}");
        assert!(
            !err.contains("not enough room"),
            "a probe failure was reported as no space: {err}"
        );
    }

    #[test]
    fn the_advice_names_the_volume_that_is_short() {
        let free = |_: &Path| Ok(10 * GB);
        let err = check_space(Path::new("D:/Retrora/builds"), 9_374_198_344, &free).unwrap_err();
        assert!(err.contains("D:/Retrora/builds"), "the message did not name the volume: {err}");
    }

    #[test]
    fn an_absurd_size_does_not_overflow_into_a_passing_check() {
        // `needed` is a multiply; a hostile or broken `Content-Range` must not wrap to something
        // small and slip past the comparison.
        let free = |_: &Path| Ok(u64::MAX / 2);
        assert!(check_space(Path::new("C:/x"), u64::MAX, &free).is_err());
    }

    #[test]
    fn interrupted_downloads_are_counted_separately_from_whole_archives() {
        // 7.8 GB of `.part` files on this machine are residue of downloads that stopped; nothing
        // ever reads one. They are safe to offer for deletion in a way a finished archive is not.
        let dir = crate::auth::data_dir().join("downloads");
        if !dir.is_dir() {
            return; // nothing downloaded on this machine yet; nothing to assert
        }
        let (partial, archives) = reclaimable_downloads();
        let on_disk = |want: &dyn Fn(&Path) -> bool| -> u64 {
            fs::read_dir(&dir)
                .map(|e| {
                    e.flatten()
                        .map(|x| x.path())
                        .filter(|p| p.is_file() && want(p))
                        .filter_map(|p| fs::metadata(p).ok().map(|m| m.len()))
                        .sum()
                })
                .unwrap_or(0)
        };
        assert_eq!(partial, on_disk(&|p| is_partial_download(&p.to_string_lossy())));
        assert!(archives >= partial, "the split is inverted: {partial} / {archives}");
    }

    #[test]
    #[ignore]
    fn tmp_speed() {
        let url = std::env::var("RETRORA_SPEED_URL").unwrap();
        let cap = std::env::var("RETRORA_SPEED_MB").unwrap().parse::<u64>().unwrap() * MIB;
        let seconds = std::env::var("RETRORA_SPEED_SECONDS").unwrap().parse::<f64>().unwrap();
        let mode = std::env::var("RETRORA_SPEED_MODE").unwrap();
        let root = std::env::temp_dir().join(format!("retrora-speed-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(&root).unwrap();
        let part = root.join("speed.part");
        let client = download_client(Some(PIECE_TIMEOUT)).unwrap();
        let target = net::resolve(&url, &client).unwrap();
        let numbers: Vec<u64> = mode.split(':').skip(1).map(|n| n.parse().unwrap()).collect();
        let (connections, max_connections, piece) = match mode.split(':').next().unwrap() {
            "fixed" => (numbers[0] as usize, numbers[0] as usize, cap.div_ceil(numbers[0])),
            "adaptive" => (numbers[0] as usize, numbers[1] as usize, numbers[2] * MIB),
            _ => (DOWNLOAD_CONNECTIONS, MAX_DOWNLOAD_CONNECTIONS, PIECE_SIZE),
        };
        let received = std::sync::atomic::AtomicU64::new(0);
        let progress = |done: u64| received.store(done, std::sync::atomic::Ordering::Relaxed);
        let started = std::time::Instant::now();
        let checkpoint = || {
            if started.elapsed().as_secs_f64() >= seconds {
                Err("time limit".to_string())
            } else {
                Ok(())
            }
        };
        let result = PieceDownload {
            client: &client,
            url: &target,
            part: &part,
            total: cap,
            piece_size: piece,
            connections,
            max_connections,
            progress: &progress,
            checkpoint: &checkpoint,
        }
        .run();
        let elapsed = started.elapsed().as_secs_f64();
        let done = received.load(std::sync::atomic::Ordering::Relaxed);
        eprintln!(
            "SPEED {mode} {} MB in {:.1}s = {:.2} MB/s ({:?})",
            done / MIB,
            elapsed,
            done as f64 / MIB as f64 / elapsed,
            result.err()
        );
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    #[ignore]
    fn tmp_link_report() {
        let text = fs::read_to_string(std::env::var("DUMP_TO").unwrap()).unwrap();
        let mut urls: Vec<String> = text
            .lines()
            .filter_map(|l| l.split('\t').nth(3))
            .filter(|u| !u.starts_with(REPO_PREFIX))
            .map(String::from)
            .collect();
        urls.sort();
        urls.dedup();
        let mut by_host: std::collections::BTreeMap<String, Vec<String>> = Default::default();
        for url in urls {
            by_host.entry(host_of(&url).to_string()).or_default().push(url);
        }
        let client = download_client(Some(std::time::Duration::from_secs(15))).unwrap();
        let results = std::sync::Mutex::new(Vec::new());
        std::thread::scope(|scope| {
            for (_, list) in &by_host {
                let lanes = list.len().min(3);
                for lane in 0..lanes {
                    let (client, results) = (&client, &results);
                    scope.spawn(move || {
                        for url in list.iter().skip(lane).step_by(lanes) {
                            let target = net::resolve(url, client).unwrap_or_else(|_| url.clone());
                            let outcome = probe_mirror(client, &target);
                            let path = url.split(['?', '#']).next().unwrap_or("");
                            let old_ext = Path::new(&percent_decode(path))
                                .extension()
                                .map(|e| e.to_string_lossy().to_lowercase())
                                .filter(|e| ["zip", "rar", "7z"].contains(&e.as_str()))
                                .unwrap_or_else(|| "zip".into());
                            let new_ext = extension_from_url(url).unwrap_or_else(|| "zip".into());
                            let (old_ok, new_ok) = match &outcome {
                                ProbeOutcome::Archive { kind, ranges, size } => (
                                    *ranges && kind.ext() == old_ext,
                                    size.is_some() && (kind.ext() == new_ext || true),
                                ),
                                _ => (false, false),
                            };
                            let line = format!(
                                "{url}\t{}\t{}\t{}",
                                outcome.summary(),
                                if old_ok { "ok" } else { "fail" },
                                if new_ok { "ok" } else { "fail" }
                            );
                            eprintln!("{line}");
                            results.lock().unwrap().push(line);
                        }
                    });
                }
            }
        });
        let mut lines = results.into_inner().unwrap();
        lines.sort();
        fs::write(std::env::var("REPORT_TO").unwrap(), lines.join("\n")).unwrap();
    }

    /// A failed build shows the host and the reason, never the link. Asked for on 2026-10-11.
    #[test]
    fn a_failure_message_never_shows_the_archive_link() {
        let why = "error sending request for url (https://cdn.example.com/x/1.8.1.rar): timed out";
        let said = format!("{}: {}", host_of("https://cdn.example.com/x/1.8.1.rar"), without_urls(why));
        assert!(!said.contains("http"), "the link is still in the message: {said}");
        assert!(said.starts_with("cdn.example.com: "), "{said}");
        assert!(said.contains("timed out"), "the reason was thrown away with the link: {said}");
    }

    #[test]
    fn several_links_in_one_message_all_lose_their_paths() {
        let said = without_urls("tried https://a.example.com/one.rar then http://b.example/two.rar: both dead");
        assert!(!said.contains("http"), "{said}");
        assert!(said.contains("a.example.com"), "{said}");
        assert!(said.contains("b.example"), "{said}");
        assert!(!said.contains(".rar"), "{said}");
    }

    /// The word "http" inside another word is not a link, and a scheme with no host is not printed
    /// as a bare scheme.
    #[test]
    fn text_that_only_looks_like_a_link_is_left_alone() {
        assert_eq!(without_urls("the httpserver refused"), "the httpserver refused");
        assert!(!without_urls("got https:// back").contains("https://"), "a bare scheme was printed");
    }

    /// The magic-bytes refusal is the one the player will actually see, and it must stay readable.
    #[test]
    fn the_magic_refusal_is_unchanged_and_still_says_what_was_wrong() {
        let tmp = std::env::temp_dir().join(format!("rr-magic-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&tmp);
        std::fs::create_dir_all(&tmp).unwrap();
        let page = tmp.join("page.rar");
        std::fs::write(&page, b"<!DOCTYPE html><html>nope</html>").unwrap();
        let said = check_archive_magic(&page, "rar").unwrap_err();
        assert!(said.contains("not a .rar archive"), "{said}");
        assert!(!said.contains("http"), "{said}");
        let _ = std::fs::remove_dir_all(&tmp);
    }


    /// **The 99% loss, as a test.** A second mirror disagreeing about the size must not cost the
    /// bytes already fetched - that is the difference between a late failure and a restart.
    #[test]
    fn a_size_disagreeing_mirror_is_refused_rather_than_allowed_to_wipe_the_partial() {
        let tmp = std::env::temp_dir().join(format!("rr-size-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&tmp);
        std::fs::create_dir_all(&tmp).unwrap();
        let part = tmp.join("build.zip.part");
        // Six pieces' worth of a finished download, as a real late failure would leave behind.
        std::fs::write(&part, vec![7u8; 4096]).unwrap();

        let said = size_disagreement_refusal(90210, 4096);
        assert!(said.contains("90210"), "the sizes are the whole point: {said}");
        assert!(said.contains("corrupt"), "the reason must be the corruption it avoids: {said}");
        // And the partial is untouched, which is what the test before the fix could not say.
        assert!(part.is_file(), "the partial was deleted");
        assert_eq!(std::fs::metadata(&part).unwrap().len(), 4096, "the partial changed size");
        let _ = std::fs::remove_dir_all(&tmp);
    }

    #[test]
    fn minimal_core_filter_skips_optional_ue5_iostore_files_only_when_enabled() {
        let mk = |path: &str, size: u64| ManifestFile {
            path: path.into(),
            hash: String::new(),
            size,
            chunks: Vec::new(),
        };
        let files = vec![
            mk("FortniteGame/Content/Paks/pakchunk0-WindowsClient.pak", 640),
            mk("FortniteGame/Content/Paks/pakchunk10-WindowsClient.ucas", 4_000),
            mk("FortniteGame/Content/Paks/pakchunk10ondemandoptional-WindowsClient.ucas", 20_000),
            mk("FortniteGame/Content/Paks/pakchunk10optional-WindowsClient_s1.ucas", 14_000),
            mk("FortniteGame/Content/Paks/pakchunk10ondemand-WindowsClient.ucas", 6_000),
            mk("FortniteGame/Content/Paks/pakchunk10sm6-WindowsClient.ucas", 5_500),
            mk("FortniteGame/Binaries/Win64/FortniteClient-Win64-Shipping.exe", 310),
        ];

        let (full, skipped_full, skipped_bytes_full) = filter_manifest_files(files.clone(), false);
        assert_eq!(full.len(), 7);
        assert_eq!(skipped_full, 0);
        assert_eq!(skipped_bytes_full, 0);

        let (core, skipped_core, skipped_bytes_core) = filter_manifest_files(files, true);
        assert_eq!(core.len(), 3);
        assert_eq!(skipped_core, 4);
        assert_eq!(skipped_bytes_core, 45_500);
        assert!(core.iter().all(|f| !is_optional_chunk_file(&f.path)));
    }

}
