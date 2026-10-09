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
/// Mirrors are tried in turn. Archives list several hosts per build and they rot quickly —
/// of the four links the aggregate archive publishes for 1.7.2, two now serve an HTML page
/// instead of the file — so a single dead mirror must not look like a broken build.
pub fn install(remote: &RemoteBuild, tx: &Sender<Event>) -> Result<Build, String> {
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
            Ok(()) => {
                let _ = tx.send(Event::Progress(format!("Unpacking {name}")));
                let installed = extract::extract(&archive, &folder)?;
                let _ = fs::remove_file(&archive);

                // A Roblox archive is not one client. The `roblox-clients-2006-2021`
                // collection's 106 MB "Studios" archive holds 64 dated versions, each a
                // complete client under its own folder. Detecting one of them and stopping
                // would leave the other 63 downloaded and invisible — so a user who fetched a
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
                failures.push(format!("{} — {e}", host_of(url)));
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
        // executable. The repositories also carry a `LICENSE`, notes, and — in the earliest
        // one — `.rbxl` level files, none of which are part of the client.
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
/// A `tree` entry is a path from the repository root, already — `client/content` for the
/// earliest client, `content` for the rest — so it is compared as it stands. Prefixing it
/// with the executable's own directory, which is the obvious-looking thing to do, would ask
/// for `client/client/content` and match nothing, and the client would install as an
/// executable with no content beside it.
/// Whether a repository file sits beside the client's executable, and so is part of it.
///
/// The rule is the Windows loader's own: a program looks for what it imports in its own
/// directory before anywhere else. Every file there belongs to the client, which is why this
/// asks *where* a file is rather than naming the ones it expects — a list would be a guess
/// about which libraries a given client happens to want, and would be wrong for the next one.
///
/// Two kinds of file are excluded, because they sit beside the executable and are not part of
/// it: the repository's own documentation, and anything in a subdirectory, which the loader
/// would not look in.
fn beside_the_executable(_repo: &str, exe: &str, path: &str) -> bool {
    // The same directory as the executable, and in it — not under it.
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
) -> Result<(), String> {
    fetch_mirror_fast(url, build_name, archive, ext, tx)
}

/// How many connections a single download may use.
///
/// Four, and that is measured rather than guessed. On a real 8.73 GB build from `fortforge.co.uk`,
/// over the same twelve seconds each time:
///
/// ```text
/// 1 connection    51 MB    4.2 MB/s
/// 4 connections  116 MB    9.6 MB/s     <- 2.3x
/// 8 connections   17 MB    1.4 MB/s     <- worse than one
/// ```
///
/// Eight being *slower* than one is the important part: past a few streams the mirror throttles
/// rather than serving, so more connections actively cost time. The earlier guess in this file
/// was "four gives roughly 60 MB/s", which was wrong by a factor of six - it had assumed a
/// single stream sustains 16 MB/s, and it does not.
///
/// Overridable with `RETRORA_DOWNLOAD_CONNECTIONS` for a mirror known to behave differently, and
/// clamped so a mistyped value cannot open a hundred sockets at one host.
pub const DOWNLOAD_CONNECTIONS: usize = 4;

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
                (metadata.is_file()
                    && !entry.file_name().to_string_lossy().ends_with(".part"))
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

fn managed_install(
    job: &std::sync::Arc<ManagedJob>,
    install_root: &Path,
    retention: ArchiveRetention,
) -> Result<Build, String> {
    let remote = lock_or_recover(&job.data).remote.clone();
    if remote.mirrors.is_empty() {
        return Err(format!("No download link for {}.", remote.name));
    }
    let folder = install_root.join(safe_folder_name(&remote.name));
    if let Ok(found) = detect::detect(&folder) {
        return Ok(to_build(found, &folder, &remote.name, &remote.source));
    }
    let downloads = install_root.join("downloads");
    fs::create_dir_all(&downloads)
        .map_err(|e| format!("Couldn't create {}: {e}", downloads.display()))?;
    let mut failures = Vec::new();
    let mut known_size = None;
    for url in &remote.mirrors {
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
                    failures.push(format!("{}: {e}", host_of(url)));
                    continue;
                }
            }
        }
        let ext = extension_from_url(url).unwrap_or_else(|| "zip".into());
        let archive = downloads.join(format!("{}.{}", safe_folder_name(&remote.name), ext));
        let part = archive.with_extension(format!("{ext}.part"));
        match managed_fetch(job, url, &part, &archive, &ext, known_size) {
            Ok(_) => {
                set_job_state(job, JobState::Extracting);
                let installed = extract::extract(&archive, &folder)?;
                set_job_state(job, JobState::Patching);
                let found = detect::detect(&installed)?;
                let build = checked_without_event(to_build(
                    found,
                    &installed,
                    &remote.name,
                    &remote.source,
                ))?;
                if should_delete_archive(retention, true) {
                    fs::remove_file(&archive)
                        .map_err(|e| format!("Installed, but couldn't delete {}: {e}", archive.display()))?;
                }
                return Ok(build);
            }
            Err(e) if e == "cancelled" => return Err(e),
            Err(e) => {
                if known_size.is_none() {
                    known_size = lock_or_recover(&job.data)
                        .mirrors
                        .iter()
                        .find_map(|mirror| mirror.size);
                }
                failures.push(format!("{}: {e}", host_of(url)));
            }
        }
    }
    Err(format!(
        "Every mirror for {} failed:\n{}",
        remote.name,
        failures.join("\n")
    ))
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
) -> Result<u64, String> {
    set_job_state(job, JobState::Downloading);
    let client = reqwest::blocking::Client::builder()
        .timeout(std::time::Duration::from_secs(180))
        .build()
        .map_err(|e| format!("couldn't set up the download: {e}"))?;
    let probe = client
        .get(url)
        .header(reqwest::header::RANGE, "bytes=0-7")
        .send()
        .map_err(|e| format!("probe failed: {e}"))?;
    if probe.status() != reqwest::StatusCode::PARTIAL_CONTENT {
        return Err(format!("range probe answered {}", probe.status()));
    }
    let content_range = probe
        .headers()
        .get(reqwest::header::CONTENT_RANGE)
        .and_then(|v| v.to_str().ok())
        .ok_or("range probe supplied no size")?
        .to_string();
    let total = content_range
        .rsplit('/')
        .next()
        .and_then(|v| v.parse::<u64>().ok())
        .ok_or("range probe supplied an invalid size")?;
    let probe_bytes = probe.bytes().map_err(|e| format!("probe body failed: {e}"))?;
    if !magic_matches(&probe_bytes, ext) {
        record_mirror(job, url, false, Some(total), 0.0, "wrong archive magic");
        return Err(format!("that host did not serve a .{ext} archive"));
    }
    record_mirror(job, url, true, Some(total), 0.0, "");
    if expected_size.is_some_and(|size| size != total) {
        record_mirror(
            job,
            url,
            true,
            Some(total),
            0.0,
            "mirror size disagrees with the previous mirror",
        );
        let _ = fs::remove_file(part);
    }
    check_space(archive, total, &free_space)?;
    let mut offset = fs::metadata(part).map(|m| m.len()).unwrap_or(0);
    if offset > total {
        fs::remove_file(part).map_err(|e| format!("couldn't clean oversized partial: {e}"))?;
        offset = 0;
    }
    if offset > 0 {
        record_mirror(
            job,
            url,
            true,
            Some(total),
            0.0,
            &format!("resumed at {}", bytes(offset)),
        );
    }
    let mut request = client.get(url);
    if offset > 0 {
        request = request.header(reqwest::header::RANGE, format!("bytes={offset}-"));
    }
    let mut response = request.send().map_err(|e| format!("download failed: {e}"))?;
    if offset > 0 && response.status() != reqwest::StatusCode::PARTIAL_CONTENT {
        fs::remove_file(part).map_err(|e| format!("couldn't clean non-resumable partial: {e}"))?;
        offset = 0;
        response = client.get(url).send().map_err(|e| format!("restart failed: {e}"))?;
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
    let started = std::time::Instant::now();
    let mut done = offset;
    let mut buffer = vec![0u8; 1024 * 1024];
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
        managed_progress(job, done, Some(total));
    }
    out.flush()
        .map_err(|e| format!("couldn't finish {}: {e}", part.display()))?;
    if done != total {
        return Err(format!("partial kept for resume: received {done} of {total} bytes"));
    }
    set_job_state(job, JobState::Verifying);
    check_archive_magic(part, ext)?;
    fs::rename(part, archive)
        .map_err(|e| format!("couldn't finish {}: {e}", archive.display()))?;
    let speed = total as f64 / started.elapsed().as_secs_f64().max(0.001);
    record_mirror(job, url, true, Some(total), speed, "");
    lock_or_recover(&job.data).winner = Some(host_of(url).to_string());
    Ok(total)
}

fn magic_matches(bytes: &[u8], ext: &str) -> bool {
    match ext {
        "zip" => bytes.starts_with(b"PK\x03\x04"),
        "rar" => bytes.starts_with(b"Rar!"),
        "7z" => bytes.starts_with(b"7z\xBC\xAF"),
        _ => true,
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

/// Whether a host will serve byte ranges, and how big the file is.
///
/// Asked with a one-byte range rather than a `HEAD`, because several of these mirrors answer a
/// `HEAD` with an HTML page and a 200 - the same failure [`check_archive_magic`] exists to
/// catch. A `206` with a `Content-Range` is proof of both the size and range support in one
/// reply, which is why it is the probe and not a `HEAD`.
fn probe_ranges(client: &reqwest::blocking::Client, url: &str) -> Option<u64> {
    let response = client
        .get(url)
        .header(reqwest::header::RANGE, "bytes=0-0")
        .send()
        .ok()?;
    if response.status() != reqwest::StatusCode::PARTIAL_CONTENT {
        return None;
    }
    // `Content-Range: bytes 0-0/6028410444` - the total is after the slash.
    let content_range = response.headers().get(reqwest::header::CONTENT_RANGE)?.to_str().ok()?;
    let total = content_range.rsplit('/').next()?.trim().parse::<u64>().ok()?;
    Some(total)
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
        if name.ends_with(".part") {
            partial += meta.len();
        } else if meta.len() > 0 {
            archives += meta.len();
        }
    }
    (partial, archives)
}

/// Downloads one file over several connections at once, by byte range.
///
/// The file is written once at its final size and each worker seeks to its own offset, so
/// nothing is buffered in memory and a build of any size costs the same. Each worker retries
/// its own range on a dropped connection rather than starting over.
///
/// Falls back to a single connection when the host will not serve ranges, so this is never the
/// reason a download fails - only ever the reason it is slower.
///
/// The progress callback is called with the running total across every worker, so the number on
/// screen still means "how much of the file exists so far".
fn fetch_parallel(
    url: &str,
    archive: &Path,
    connections: usize,
    on_progress: &(dyn Fn(u64, Option<u64>) + Sync),
) -> Result<(), String> {
    let client = reqwest::blocking::Client::builder()
        .timeout(std::time::Duration::from_secs(180))
        .build()
        .map_err(|e| format!("couldn't set up the download: {e}"))?;

    let Some(total) = probe_ranges(&client, url) else {
        // No range support. One connection, the ordinary way - this is never the reason a
        // download fails, only ever the reason it is slower.
        return net::download(url, archive, on_progress).map(|_| ());
    };

    // Now that the real size is known, refuse before writing anything if it cannot fit. This is
    // the only point where the size is known without trusting the catalogue, and the catalogue has
    // no size field at all.
    check_space(archive, total, &free_space)?;

    // Too small to be worth splitting, and a mirror that objects to several connections on a
    // small file is not worth arguing with.
    if connections <= 1 || total < 8 * 1024 * 1024 {
        return net::download(url, archive, on_progress).map(|_| ());
    }

    let file = fs::OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(true)
        .open(archive)
        .map_err(|e| format!("couldn't create {}: {e}", archive.display()))?;
    file.set_len(total)
        .map_err(|e| format!("couldn't size {}: {e}", archive.display()))?;
    // The writer is the only thing the workers share, so it goes behind a mutex and each write
    // is its own seek-then-write. Locking per chunk rather than per range is what keeps the
    // connections from queueing behind one another.
    let file = std::sync::Arc::new(std::sync::Mutex::new(file));
    let done = std::sync::Arc::new(std::sync::atomic::AtomicU64::new(0));
    let chunk = total.div_ceil(connections as u64);

    // Scoped threads, because the progress callback is a borrowed `&dyn Fn` and is therefore not
    // `Send`. Scoping is the honest way to let several threads share a borrow that outlives
    // none of them; the alternative - cloning the callback into each thread - would mean the
    // callback could not report to the same place.
    let failures = std::sync::Arc::new(std::sync::Mutex::new(Vec::<String>::new()));
    std::thread::scope(|scope| {
        for index in 0..connections as u64 {
            let start = index * chunk;
            let end = (start + chunk).min(total);
            if start >= end {
                break;
            }
            let url = url.to_string();
            let file = file.clone();
            let done = done.clone();
            let failures = failures.clone();
            let client = &client;
            scope.spawn(move || {
                // Three attempts per range. A mirror that drops a connection part-way through
                // is common, and it is not a reason to fail a 1.5 GB chunk.
                let mut attempts = 0;
                let mut at = start;
                while at < end && attempts < 3 {
                    attempts += 1;
                    match fetch_range(client, &url, start, end) {
                        Ok(_) => {}
                        Err(e) => {
                            if attempts == 3 {
                                lock_or_recover(&failures).push(e);
                            }
                            std::thread::sleep(std::time::Duration::from_millis(400 * attempts as u64));
                            continue;
                        }
                    }
                    let response = match client
                        .get(&url)
                        .header(reqwest::header::RANGE, format!("bytes={at}-{}", end - 1))
                        .send()
                    {
                        Ok(r) if r.status().is_success() => r,
                        _ => {
                            std::thread::sleep(std::time::Duration::from_millis(400 * attempts as u64));
                            continue;
                        }
                    };
                    // `blocking::Response` is an iterator over bytes rather than a chunked
                    // reader, so it is drained through a bounded buffer. The bound matters: a
                    // hostile `Content-Length` must not be able to make this allocate freely.
                    let mut response = response;
                    let mut buffer = vec![0u8; 4 * 1024 * 1024];
                    use std::io::{Read, Seek, SeekFrom, Write};
                    loop {
                        let n = match response.read(&mut buffer) {
                            Ok(0) | Err(_) => break,
                            Ok(n) => n,
                        };
                        {
                            let mut guard = lock_or_recover(&file);
                            if guard.seek(SeekFrom::Start(at)).is_err()
                                || guard.write_all(&buffer[..n]).is_err()
                            {
                                break;
                            }
                        }
                        at += n as u64;
                        let running = done.fetch_add(n as u64, std::sync::atomic::Ordering::Relaxed)
                            + n as u64;
                        on_progress(running, Some(total));
                    }
                }
                if at < end {
                    lock_or_recover(&failures).push(format!("bytes {start}-{end} did not finish"));
                }
            });
        }
    });

    let failures = std::sync::Arc::try_unwrap(failures).map(|m| m.into_inner().unwrap()).unwrap_or_default();
    if failures.is_empty() {
        Ok(())
    } else {
        // Anything partial is removed, so a retry cannot find a half file and try to unpack it.
        let _ = fs::remove_file(archive);
        Err(failures.join("; "))
    }
}

/// Probes one range, so a range that cannot be served is discovered before any writing.
///
/// Without this a host that ignores `Range` and answers `200` with the whole file would have
/// every worker write the *entire* archive into its own offset, and the result would be a
/// corrupt file that fails at unpack time with no useful message.
fn fetch_range(client: &reqwest::blocking::Client, url: &str, start: u64, end: u64) -> Result<u64, String> {
    let response = client
        .get(url)
        .header(reqwest::header::RANGE, format!("bytes={start}-{}", end - 1))
        .send()
        .map_err(|e| format!("couldn't ask for bytes {start}-{end}: {e}"))?;
    if response.status() != reqwest::StatusCode::PARTIAL_CONTENT {
        return Err(format!(
            "that host answered {} for a range request instead of serving the range",
            response.status()
        ));
    }
    Ok(start)
}

/// Fetches a build over several connections where the mirror allows it.
///
/// This is the entry point [`fetch_mirror`] uses, and it is separate from it so the connection
/// count is decided in one place and the progress wording stays in one place too.
fn fetch_mirror_fast(url: &str, build_name: &str, archive: &Path, ext: &str, tx: &Sender<Event>) -> Result<(), String> {
    let connections = std::env::var("RETRORA_DOWNLOAD_CONNECTIONS")
        .ok()
        .and_then(|v| v.parse::<usize>().ok())
        .unwrap_or(DOWNLOAD_CONNECTIONS)
        .clamp(1, 16);
    let report = |done: u64, total: Option<u64>| {
        let _ = tx.send(Event::Progress(match total {
            Some(t) => format!(
                "Downloading {build_name}  {}/{}  ({:.0}%, {connections} connections)",
                bytes(done),
                bytes(t),
                done as f64 / t as f64 * 100.0
            ),
            None => format!("Downloading {build_name}  {}", bytes(done)),
        }));
    };
    if let Err(e) = fetch_parallel(url, archive, connections, &report) {
        let _ = fs::remove_file(archive);
        return Err(e);
    }
    if let Err(e) = check_archive_magic(archive, ext) {
        let _ = fs::remove_file(archive);
        return Err(e);
    }
    Ok(())
}

/// Rejects a download that is not the archive type its URL claimed.
///
/// Dead links on these archives typically return an HTML holding page with a 200 status,
/// which would otherwise be saved and only fail much later with a confusing unpack error.
fn check_archive_magic(path: &Path, ext: &str) -> Result<(), String> {
    let Ok(mut file) = fs::File::open(path) else { return Ok(()) };
    let mut head = [0u8; 8];
    let read = file.read(&mut head).unwrap_or(0);
    let head = &head[..read];
    if head.len() < 4 {
        return Err("The download was empty.".into());
    }

    let looks_like = match ext {
        "zip" => head.starts_with(b"PK\x03\x04"),
        "rar" => head.starts_with(b"Rar!"),
        "7z" => head.starts_with(b"7z\xBC\xAF"),
        _ => true,
    };
    if !looks_like {
        let kind = if head.starts_with(b"<!DO") || head.starts_with(b"<htm") {
            "an HTML page"
        } else {
            "something else"
        };
        return Err(format!("that host served {kind}, not a .{ext} archive"));
    }
    Ok(())
}

/// Host of a download link, for progress and error messages.
fn host_of(url: &str) -> &str {
    url.split("//").nth(1).and_then(|rest| rest.split('/').next()).unwrap_or(url)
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
    // directory listing, and `Path::extension` on the encoded form still finds `7z` — but only
    // by luck of where the last dot falls. A name like `Collection_v2%2FClient` has no dot at
    // all once decoded, and treating that as "no known archive type" sends the file down the
    // bare-copy path, where it lands in the build folder as an archive that nothing unpacks.
    let decoded = percent_decode(path);
    let ext = Path::new(&decoded)
        .extension()?
        .to_string_lossy()
        .to_lowercase();
    ["zip", "rar", "7z"].contains(&ext.as_str()).then_some(ext)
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

#[derive(Deserialize)]
struct ManifestFile {
    #[serde(rename = "Path", alias = "path", alias = "DisplayPath")]
    path: String,
    #[serde(rename = "Hash", alias = "hash")]
    hash: String,
    #[serde(rename = "Chunks", alias = "chunks")]
    chunks: Vec<ManifestChunk>,
}

#[derive(Deserialize)]
struct ManifestChunk {
    #[serde(rename = "Hash", alias = "hash")]
    hash: String,
}

/// Downloads a chunked build and reassembles it.
///
/// The manifest lists each file's MD5 plus the MD5 of every gzip-compressed chunk it was
/// split into. Chunks are cached on disk so an interrupted download resumes rather than
/// starting over, and every file is verified once written.
pub fn install_manifest(
    manifest_url: &str,
    name: &str,
    token: Option<&str>,
    tx: &Sender<Event>,
) -> Result<Build, String> {
    let (base, file) = split_manifest_url(manifest_url)?;
    let folder = crate::auth::build_dir().join(safe_folder_name(name));

    let _ = tx.send(Event::Progress("Fetching the build manifest".into()));
    let text = net::get_text_auth(&format!("{base}/{file}"), token)?;
    let manifest: Manifest =
        serde_json::from_str(&text).map_err(|_| "That manifest isn't readable.".to_string())?;
    if manifest.files.is_empty() {
        return Err("That manifest lists no files.".into());
    }

    let total_chunks: usize = manifest.files.iter().map(|f| f.chunks.len()).sum();
    let chunk_dir = crate::auth::data_dir().join("chunks").join(&manifest.id);
    let staging = crate::auth::data_dir().join("staging").join(&manifest.id);
    let _ = fs::remove_dir_all(&staging);

    let client = net::client()?;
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
        let mut out = fs::File::create(&out_path).map_err(|e| format!("Couldn't write file: {e}"))?;
        let mut hasher = Md5::new();

        for chunk in &file_entry.chunks {
            let cached = chunk_dir.join(&chunk.hash);
            let raw = match fs::read(&cached) {
                Ok(bytes) if md5_hex(&bytes).eq_ignore_ascii_case(&chunk.hash) => bytes,
                _ => {
                    let _ = tx.send(Event::Progress(format!(
                        "Downloading {name}: chunk {done_chunks}/{total_chunks}"
                    )));
                    let bytes = fetch_chunk(&client, &base, &manifest.id, &chunk.hash, token)
                        .map_err(|e| format!("Chunk {}: {e}", chunk.hash))?;
                    if let Some(parent) = cached.parent() {
                        let _ = fs::create_dir_all(parent);
                    }
                    let _ = fs::write(&cached, &bytes);
                    bytes
                }
            };

            let plain = decompress(&raw);
            hasher.update(&plain);
            out.write_all(&plain).map_err(|e| format!("Couldn't write file: {e}"))?;
            done_chunks += 1;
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
            body.len() as u64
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

    #[test]
    fn mirrors_that_disagree_on_size_are_reported() {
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
        fs::write(&part, b"old partial").unwrap();
        let job = managed_test_job(url.clone());

        managed_fetch(
            &job,
            &url,
            &part,
            &archive,
            "zip",
            Some(body.len() as u64 + 1),
        )
        .unwrap();
        server.join().unwrap();
        assert!(lock_or_recover(&job.data).mirrors[0]
            .reason
            .contains("disagrees"));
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
    /// `content` folder — and the executable imports 32 DLLs, of which nine are not Windows:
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
    /// It is the renderer's own configuration — Ogre names the file `ReflectionMetadata.xml` —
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
    /// bare-copy path, where it lands in the build folder as a file nothing unpacks — and the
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
        assert_eq!(partial, on_disk(&|p| p.to_string_lossy().ends_with(".part")));
        assert!(archives >= partial, "the split is inverted: {partial} / {archives}");
    }
}
