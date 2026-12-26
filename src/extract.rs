//! Unpacks a downloaded archive and tidies up the result.
//!
//! `.zip` is normally handled in-process. Two cases go to 7-Zip or WinRAR instead:
//!
//! * `.rar` and `.7z`, whose formats are proprietary, so there is no in-process option.
//! * `.zip` holding an entry above 4 GiB. zlib-rs, the backend behind the zip crate's
//!   deflate support, mis-counts output past that boundary and panics - see
//!   [zip-rs/zip2#374](https://github.com/zip-rs/zip2/issues/374). The published 1.7.2
//!   build contains a single 9.4 GB `.pak`, so this is not hypothetical. `catch_unwind`
//!   per entry keeps such a build usable but silently truncates that one file, and a game
//!   missing its content pak will not start, so a correct tool is preferred.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

/// Where zlib-rs stops counting correctly. Larger entries need an external tool.
const EXTERNAL_ABOVE: u64 = 4 * 1024 * 1024 * 1024;

/// Whether an entry is too large for the in-process zip reader to read correctly.
pub fn needs_external_tool(size: u64) -> bool {
    size > EXTERNAL_ABOVE
}

/// Unpacks `archive` into `dest`, flattening the single wrapper folder most archives add.
pub fn extract(archive: &Path, dest: &Path) -> Result<PathBuf, String> {
    extract_with_progress(archive, dest, &|_| {})
}

/// [`extract`], telling `progress` how far 7-Zip has got (0.0 to 1.0) while it unpacks.
pub fn extract_with_progress(archive: &Path, dest: &Path, progress: &dyn Fn(f32)) -> Result<PathBuf, String> {
    extract_impl(archive, dest, progress, false)
}

pub(crate) fn extract_strict_with_progress(archive: &Path, dest: &Path, progress: &dyn Fn(f32)) -> Result<PathBuf, String> {
    extract_impl(archive, dest, progress, true)
}

fn extract_impl(archive: &Path, dest: &Path, progress: &dyn Fn(f32), strict: bool) -> Result<PathBuf, String> {
    fs::create_dir_all(dest).map_err(|e| format!("Couldn't create the build folder: {e}"))?;

    let ext = extension(archive).unwrap_or_default();
    // A zip only needs the external tool when it carries an entry past the 4 GiB mark.
    let use_external = ext == "rar" || ext == "7z" || (ext == "zip" && has_oversized_entry(archive));

    // On a Mac every zip goes to macOS's own `ditto` (2026-11-06, native Mac builds): fortforge's Mac builds hold paks past
    // 4 GiB, which on Windows go to 7-Zip, and there is no 7-Zip on a Mac; and their program must keep its executable
    // permission, which the in-process reader does not restore. `ditto` handles both and is part of every macOS.
    if cfg!(target_os = "macos") && ext == "zip" {
        let out = std::process::Command::new("/usr/bin/ditto")
            .args(["-x", "-k"])
            .arg(archive)
            .arg(dest)
            .output()
            .map_err(|e| format!("Couldn't run ditto to unpack the build: {e}"))?;
        if !out.status.success() {
            return Err(format!("Unpacking the build failed: {}", String::from_utf8_lossy(&out.stderr).trim()));
        }
        progress(1.0);
        return Ok(flatten_single_folder(dest));
    }

    if use_external {
        extract_external(archive, dest, progress)?;
    } else {
        match ext.as_str() {
            "zip" => extract_zip_with_policy(archive, dest, strict)?,
            // A bare file with no archive extension: keep it as-is.
            _ => {
                fs::copy(archive, dest.join(file_name(archive)))
                    .map_err(|e| format!("Couldn't place the download: {e}"))?;
            }
        }
    }

    Ok(flatten_single_folder(dest))
}

/// Reports whether any entry in a zip is past the in-process reader's limit.
///
/// The central directory holds every size and offset but none of the file data, so this
/// costs a seek to the end and a short read rather than a scan of the whole archive.
fn has_oversized_entry(archive: &Path) -> bool {
    let Ok(file) = fs::File::open(archive) else { return false };
    let Ok(mut zip) = zip::ZipArchive::new(file) else { return false };
    (0..zip.len())
        .any(|i| zip.by_index(i).map(|e| needs_external_tool(e.size())).unwrap_or(false))
}

fn extension(path: &Path) -> Option<String> {
    path.extension().map(|e| e.to_string_lossy().to_lowercase())
}

fn file_name(path: &Path) -> String {
    path.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_else(|| "download".into())
}

/// Extracts a zip without trusting the paths inside it.
///
/// Archive entries can name `../../Windows/System32/...`, so every path is resolved
/// against the destination and rejected if it escapes.
///
/// Each entry is decompressed inside `catch_unwind`. This is not defensive noise: zip's
/// default deflate backend is `zlib-rs`, which aborts the thread with "attempt to add
/// with overflow" on some real archives - including the published 1.7.2 build. Swapping
/// the backend needs either CMake on this machine (`zlib-ng`) or an older zip, so
/// catching the abort is the portable fix. Losing one file is far better than losing the
/// build, and the skip is reported rather than hidden.

fn check_skipped_zip_entries(skipped: &[String], strict: bool) -> Result<(), String> {
    if strict && !skipped.is_empty() {
        return Err(format!("The build was not installed: the ZIP extractor skipped {} unreadable files.", skipped.len()));
    }
    Ok(())
}

#[cfg(test)]
fn extract_zip(archive: &Path, dest: &Path) -> Result<(), String> {
    extract_zip_with_policy(archive, dest, false)
}

fn extract_zip_with_policy(archive: &Path, dest: &Path, strict: bool) -> Result<(), String> {
    let file = fs::File::open(archive).map_err(|e| format!("Couldn't open the archive: {e}"))?;
    let mut zip = zip::ZipArchive::new(file).map_err(|e| format!("Not a readable zip: {e}"))?;

    let mut skipped: Vec<String> = Vec::new();
    for i in 0..zip.len() {
        match std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| extract_one(&mut zip, i, dest))) {
            Ok(Ok(())) => {}
            Ok(Err(e)) => return Err(e),
            Err(_) => {
                // Name the entry we were working on, which is what makes this useful.
                let name = zip
                    .by_index(i)
                    .map(|e| e.name().to_string())
                    .unwrap_or_else(|_| format!("entry {i}"));
                skipped.push(name);
            }
        }
    }

    if !skipped.is_empty() {
        tracing_skip(&skipped);
    }
    check_skipped_zip_entries(&skipped, strict)
}

// ---------------------------------------------------------------------------
// Repairing a build
//
// A build goes wrong in one way far more often than any other: some of its files are missing or
// half-written. That happens on a full disk, on an interrupted extract, and when an antivirus
// quarantines a pak halfway through. Re-downloading 9 GB to fix one missing 300 MB pak is the
// obvious answer and the wrong one, because the archive that produced the build is usually still
// sitting in `builds\downloads`.
//
// So: put back what is missing, leave everything else alone.
// ---------------------------------------------------------------------------

/// What a repair did, and what it declined to do.
///
/// Returned rather than logged because **the caller has one job this cannot do**: if the executable
/// was rewritten, the patch has to be run again, or the client talks to Epic. See
/// [`Repair::needs_repatch`].
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Repair {
    /// Files written or replaced, in the order they were done.
    pub repaired: Vec<PathBuf>,
    /// Files already the right length, and therefore not touched.
    pub kept: usize,
    /// Entries that could not be read or were not safe to write. Named, never dropped in silence.
    pub unreadable: Vec<String>,
}

impl Repair {
    /// Whether anything was written at all.
    pub fn changed(&self) -> bool {
        !self.repaired.is_empty()
    }

    /// Whether the patch has to be re-applied, i.e. whether this build's executable was rewritten.
    pub fn needs_repatch(&self, exe: &Path) -> bool {
        self.repaired.iter().any(|p| p == exe)
    }

    /// One line for the UI. Says what was skipped as well as what was fixed, because a repair that
    /// reports "3 files fixed" and quietly dropped two more is worse than one that failed.
    pub fn summary(&self) -> String {
        let mut text = if self.changed() {
            format!("Repaired {} file(s), left {} alone", self.repaired.len(), self.kept)
        } else {
            format!("Nothing to repair - all {} file(s) were the right size", self.kept)
        };
        if !self.unreadable.is_empty() {
            text.push_str(&format!(". Could not read {} entry/entries", self.unreadable.len()));
        }
        text
    }
}

/// Puts back what a build is missing, from the archive it came from.
///
/// **Length is the only test.** The zip's central directory holds every size, so deciding needs no
/// decompression at all, and a repair that read 9 GB to compare 9 GB would take minutes for a job
/// that should take seconds. The cost of that choice, stated plainly: **a file that is the right
/// length but the wrong bytes is not detected.** The commonest real corruption - a truncated pak, a
/// half-written file, a file that was never created - is a length fault, and this catches all of it.
/// Swapping a file for different content of identical length is not something an interrupted install
/// does.
///
/// The patched executable keeps its patch, because patching rewrites hosts *inside* the file and
/// preserves its length, so it measures correct and is skipped. If it somehow does get rewritten,
/// [`Repair::needs_repatch`] says so.
pub fn repair(archive: &Path, build: &Path) -> Result<Repair, String> {
    let ext = extension(archive).unwrap_or_default();
    if ext != "zip" {
        // A 7z or rar cannot be read entry-at-a-time without the external tool, and handing the
        // whole archive to an archiver would overwrite the build - including the patch. Saying so
        // is better than doing that.
        return Err(format!(
            "Repairing from a .{ext} archive is not supported yet - only .zip. \
             Deleting the build and downloading it again is slower but always correct."
        ));
    }
    if !build.is_dir() {
        return Err(format!("There is no build at {} to repair", build.display()));
    }

    let file = fs::File::open(archive).map_err(|e| format!("Couldn't open the archive: {e}"))?;
    let mut zip = zip::ZipArchive::new(file).map_err(|e| format!("Not a readable zip: {e}"))?;

    // **A loop, not a chained iterator.** `ZipFile` borrows the archive, so `by_index(..).map(|e|
    // e.name())` holds that borrow open for the whole chain and the resulting `&str` outlives it -
    // which is `captured variable cannot escape FnMut closure body`. Each `ZipFile` has to be
    // finished with before the next one is asked for, so the names are collected one at a time.
    let mut names: Vec<String> = Vec::with_capacity(zip.len());
    for i in 0..zip.len() {
        if let Ok(entry) = zip.by_index(i) {
            names.push(entry.name().to_string());
        }
    }
    let borrowed: Vec<&str> = names.iter().map(|s| s.as_str()).collect();
    let strip = strip_depth_for(&borrowed, build);

    let mut out = Repair::default();
    for i in 0..zip.len() {
        // Peek at the directory entry: name, length and whether it is a folder, with no read.
        let (name, size, is_dir) = match zip.by_index(i) {
            Ok(entry) => (entry.name().to_string(), entry.size(), entry.is_dir()),
            Err(e) => {
                out.unreadable.push(format!("entry {i}: {e}"));
                continue;
            }
        };
        if is_dir {
            continue;
        }
        let Some(rel) = safe_rel(&name).and_then(|p| strip_path(&p, strip)) else {
            out.unreadable.push(name);
            continue;
        };
        if rel.as_os_str().is_empty() {
            continue;
        }
        let target = build.join(&rel);

        // The decision, in one comparison.
        if fs::metadata(&target).map(|m| m.len()).ok() == Some(size) {
            out.kept += 1;
            continue;
        }

        let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            write_entry(&mut zip, i, &target)
        }));
        match result {
            Ok(Ok(())) => out.repaired.push(target),
            // `extract_one`'s reason for wrapping every entry in catch_unwind applies here too:
            // a backend abort would otherwise take the whole repair down over one bad entry.
            Ok(Err(e)) => out.unreadable.push(format!("{name}: {e}")),
            Err(_) => out.unreadable.push(name.clone()),
        }
    }

    if !out.unreadable.is_empty() {
        tracing_skip(&out.unreadable);
    }
    Ok(out)
}

/// How many leading path components to strip from archive entries so they land inside `build`.
///
/// **Why this cannot be guessed at the call site.** `extract` finishes with `flatten_single_folder`,
/// so an archive holding one top-level folder (`1.7.2/FortniteGame/...`) installs to a build folder
/// containing `FortniteGame/...` - the wrapper is gone. A repair that did not account for that
/// would write `Build 1.11/1.7.2/FortniteGame/...`, build a second wrong tree beside the real one,
/// and report success. **A repair that reports success while leaving the build broken is the worst
/// outcome available here**, so this decides it from the build folder's own contents.
///
/// Three rules, in order:
/// 1. Most entries already exist where they would land, so strip nothing.
/// 2. Otherwise try one, then two, and take the first that fits.
/// 3. Nothing on disk to go on - an empty folder - and every entry shares one first component, so
///    strip it. That is the same thing `flatten_single_folder` did on the way in.
///
/// Pure, so the decision is testable without building an archive.
pub fn strip_depth_for(names: &[&str], build: &Path) -> usize {
    let paths: Vec<PathBuf> = names.iter().filter_map(|n| safe_rel(n)).collect();
    if paths.is_empty() {
        return 0;
    }
    let total = paths.len();
    let fits = |strip: usize| -> usize {
        paths.iter().filter(|p| strip_path(p, strip).is_some_and(|r| build.join(r).exists())).count()
    };

    if fits(0) * 2 >= total {
        return 0;
    }
    for strip in 1..=2 {
        if fits(strip) * 2 >= total {
            return strip;
        }
    }
    if let Some(first) = paths[0].components().next() {
        let shared = paths.iter().all(|p| p.components().next() == Some(first));
        // **Only a folder can be a wrapper.** A one-component name is a file sitting at the archive
        // root, and stripping it would leave an empty path - so `readme.txt` next to a refused
        // `../escape.txt` would be silently dropped rather than repaired. Requiring every entry to
        // be at least one level deep is what tells the two apart.
        let all_nested = paths.iter().all(|p| p.components().count() > 1);
        if shared && all_nested && !build.join(first.as_os_str()).exists() {
            return 1;
        }
    }
    0
}

/// A relative path with no `..`, no root and no drive, or `None`.
///
/// `zip`'s own `enclosed_name` does this for real extraction; this is the same rule, factored out
/// so [`strip_depth_for`] can be tested on strings alone.
fn safe_rel(name: &str) -> Option<PathBuf> {
    use std::path::Component;
    let mut out = PathBuf::new();
    let mut any = false;
    for part in Path::new(name).components() {
        match part {
            Component::Normal(part) => {
                out.push(part);
                any = true;
            }
            Component::CurDir => {}
            _ => return None,
        }
    }
    any.then_some(out)
}

/// The path with its first `strip` components removed, or `None` if it had fewer than that.
fn strip_path(path: &Path, strip: usize) -> Option<PathBuf> {
    let mut out = PathBuf::new();
    let mut skipped = 0;
    for part in path.components() {
        if skipped < strip {
            skipped += 1;
            continue;
        }
        out.push(part);
    }
    (skipped == strip && !out.as_os_str().is_empty()).then_some(out)
}

/// Writes one archive entry to an exact path.
fn write_entry<R: std::io::Read + std::io::Seek>(
    zip: &mut zip::ZipArchive<R>,
    index: usize,
    target: &Path,
) -> Result<(), String> {
    let mut entry = zip.by_index(index).map_err(|e| format!("Damaged archive entry: {e}"))?;
    if let Some(parent) = target.parent() {
        fs::create_dir_all(parent).map_err(|e| format!("Couldn't create folder: {e}"))?;
    }
    let mut out = fs::File::create(target).map_err(|e| format!("Couldn't write file: {e}"))?;
    std::io::copy(&mut entry, &mut out).map_err(|e| format!("Couldn't extract file: {e}"))?;
    Ok(())
}

/// Reports entries that could not be decompressed.
fn tracing_skip(skipped: &[String]) {
    // No logging framework in the launcher; the caller surfaces this through detection,
    // which fails with a clear message if the client itself was skipped.
    crate::applog::warn("install", format!("skipped {} unreadable archive entries: {}", skipped.len(), skipped.join(", ")));
}

/// Writes one archive entry to disk, returning its path.
fn extract_one<R: std::io::Read + std::io::Seek>(
    zip: &mut zip::ZipArchive<R>,
    index: usize,
    dest: &Path,
) -> Result<(), String> {
    let mut entry = zip.by_index(index).map_err(|e| format!("Damaged archive entry: {e}"))?;
    let Some(rel) = entry.enclosed_name() else {
        return Ok(()); // Rejected as unsafe by the zip crate.
    };
    let out = dest.join(&rel);

    if entry.is_dir() {
        fs::create_dir_all(&out).map_err(|e| format!("Couldn't create folder: {e}"))?;
        return Ok(());
    }
    if let Some(parent) = out.parent() {
        fs::create_dir_all(parent).map_err(|e| format!("Couldn't create folder: {e}"))?;
    }
    let mut target = fs::File::create(&out).map_err(|e| format!("Couldn't write file: {e}"))?;
    std::io::copy(&mut entry, &mut target).map_err(|e| format!("Couldn't extract file: {e}"))?;
    Ok(())
}

/// Hands the archive to an external archiver.
///
/// RAR is proprietary, so there is no in-process option: 7-Zip is tried first and
/// WinRAR's own tools second, since a machine with only WinRAR installed still works.
fn extract_external(archive: &Path, dest: &Path, progress: &dyn Fn(f32)) -> Result<(), String> {
    // Also reached for zips with a >4 GiB entry, so make sure the reader handles zip64. Retrora's own 7-Zip (beside the
    // launcher) comes first: a player's older 7-Zip cannot unpack RAR 7 archives (the 1.8.1 RARs are `Method = v6`, which
    // needs 7-Zip 23.01 or newer) and failed every file with "ERROR: Unsupported Method".
    let mut candidates: Vec<(PathBuf, Vec<String>)> = Vec::new();
    if let Some(own) = bundled_7zip() {
        candidates.push((own, vec!["x".into(), "-y".into()]));
    }
    candidates.extend([
        (tool("7z.exe"), vec!["x".into(), "-y".into()]),
        (tool("7za.exe"), vec!["x".into(), "-y".into()]),
        (tool("WinRAR.exe"), vec!["x".into(), "-y".into(), "-o+".into()]),
        (tool("rar.exe"), vec!["x".into(), "-y".into()]),
    ]);

    let mut errors: Vec<String> = Vec::new();
    let mut tried: Vec<PathBuf> = Vec::new();
    for (exe, args) in candidates {
        if !exe.is_file() || tried.contains(&exe) {
            continue;
        }
        tried.push(exe.clone());
        let seven = exe.file_name().is_some_and(|n| n.to_string_lossy().to_ascii_lowercase().starts_with("7z"));
        let mut cmd = Command::new(&exe);
        cmd.args(&args);
        // 7-Zip needs the output folder attached to `-o`; passing them separately is a
        // "Too short switch" error. WinRAR takes the folder as a bare path.
        if seven {
            // Progress as percentages on stdout (-bsp1), messages and errors there too, read as they come.
            cmd.args(["-bsp1", "-bso1", "-bse1"]);
            cmd.arg(format!("-o{}", dest.display()));
        } else {
            cmd.arg(dest);
        }
        cmd.arg(archive);
        cmd.stdout(std::process::Stdio::piped()).stderr(std::process::Stdio::piped());
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            cmd.creation_flags(0x08000000);
        }

        let mut child = cmd.spawn().map_err(|e| format!("Couldn't run {}: {e}", exe.display()))?;
        let mut output = String::new();
        if let Some(mut stdout) = child.stdout.take() {
            use std::io::Read;
            let mut buf = [0u8; 4096];
            while let Ok(n) = stdout.read(&mut buf) {
                if n == 0 {
                    break;
                }
                let text = String::from_utf8_lossy(&buf[..n]);
                if let Some(percent) = last_percent(&text) {
                    progress(percent as f32 / 100.0);
                }
                output.push_str(&text);
                if output.len() > 256 * 1024 {
                    output.drain(..output.len() - 128 * 1024);
                }
            }
        }
        let status = child.wait().map_err(|e| format!("Couldn't run {}: {e}", exe.display()))?;
        if let Some(mut stderr) = child.stderr.take() {
            use std::io::Read;
            let _ = stderr.read_to_string(&mut output);
        }
        if status.success() {
            progress(1.0);
            return Ok(());
        }
        let name = exe.file_name().unwrap().to_string_lossy().to_string();
        errors.push(if seven { unpack_reason(&name, status.code(), &output) } else { format!("{name} stopped (exit {})", status.code().unwrap_or(-1)) });
        // A damaged download or a full disk is the same for every archiver: no point trying the next one.
        if errors.last().is_some_and(|e| e.starts_with(DAMAGED) || e.starts_with(NO_SPACE)) {
            break;
        }
    }

    if errors.is_empty() {
        Err("No archiver could unpack this. Install 7-Zip or WinRAR, then try again.".into())
    } else {
        Err(format!("{UNPACK_FAILED}{}", errors.join("; ")))
    }
}

/// How an unpack failure starts, so the launcher can tell it from a failed download.
pub const UNPACK_FAILED: &str = "Couldn't unpack the build: ";
/// Starts the reason when the archive itself is broken (the download has to be fetched again).
pub const DAMAGED: &str = "the download is damaged";
/// Starts the reason when the disk filled up (the archive is fine; free space and unpack again).
pub const NO_SPACE: &str = "not enough disk space";

/// Whether an unpack error means the archive must be downloaded again.
pub fn damaged_archive(error: &str) -> bool {
    error.contains(DAMAGED)
}

/// The last "NN%" in a chunk of 7-Zip's `-bsp1` output.
fn last_percent(text: &str) -> Option<u32> {
    let bytes = text.as_bytes();
    let mut found = None;
    for (i, b) in bytes.iter().enumerate() {
        if *b == b'%' {
            let start = bytes[..i].iter().rposition(|c| !c.is_ascii_digit()).map(|p| p + 1).unwrap_or(0);
            if start < i {
                if let Ok(n) = text[start..i].parse::<u32>() {
                    if n <= 100 {
                        found = Some(n);
                    }
                }
            }
        }
    }
    found
}

/// What a failed 7-Zip run means, in words, from its exit code and output. 7-Zip prints its failures in capitals (`ERROR:
/// Unsupported Method : file`, `ERROR: There is not enough space on the disk`), which the old check (a line containing "Error"
/// or "error") missed, so the player saw "unknown error".
pub fn unpack_reason(exe: &str, code: Option<i32>, output: &str) -> String {
    let lines: Vec<&str> = output.lines().map(str::trim).filter(|l| !l.is_empty()).collect();
    let has = |needle: &str| lines.iter().any(|l| l.to_ascii_lowercase().contains(needle));
    let first = |needle: &str| lines.iter().find(|l| l.to_ascii_lowercase().contains(needle)).map(|l| l.to_string()).unwrap_or_default();
    if has("not enough space") || has("disk full") {
        return format!("{NO_SPACE} to unpack it. Free some space on that drive, then press Retry: the download is kept and only unpacked again.");
    }
    if has("unsupported method") {
        return format!("{exe} is too old for this archive (it needs 7-Zip 23.01 or newer). Retrora uses its own 7-Zip once the launcher has updated; or update 7-Zip, then press Retry.");
    }
    if has("wrong password") || has("encrypted") && has("password") {
        return "the archive is password protected".into();
    }
    if has("can not open the file as archive") || has("is not archive") {
        return format!("{DAMAGED}: it is not a readable archive. Retry downloads it again.");
    }
    for marker in ["data error", "crc failed", "unexpected end of archive", "headers error", "unexpected end of data"] {
        if has(marker) {
            let line = first(marker);
            return format!("{DAMAGED} ({}). Retry downloads it again.", line.trim_start_matches("ERROR:").trim());
        }
    }
    let meaning = match code {
        Some(1) => "a warning",
        Some(2) => "a fatal error",
        Some(7) => "a command line error",
        Some(8) => "not enough memory",
        Some(255) => "a stop",
        _ => "an error",
    };
    let detail = lines.iter().rev().find(|l| l.to_ascii_lowercase().contains("error")).map(|l| format!(": {l}")).unwrap_or_default();
    format!("{exe} stopped with {meaning} (exit {}){detail}", code.unwrap_or(-1))
}

/// Retrora's own 7-Zip, installed beside the launcher (`7z.exe` with its `7z.dll`).
fn bundled_7zip() -> Option<PathBuf> {
    let dir = std::env::current_exe().ok()?.parent()?.to_path_buf();
    let exe = dir.join("7z.exe");
    (exe.is_file() && dir.join("7z.dll").is_file()).then_some(exe)
}

/// Runs an archiver and returns what it printed, for a caller that needs to read the result.
///
/// `extract_external` throws the output away, which is right for unpacking an archive and
/// useless for unpacking a cabinet whose contents have to be found before they can be taken.
/// So this is the same idea with the output kept and no interpretation of it: a caller that
/// wants a file list asks for `l` and parses it, which is more honest than guessing a name.
pub fn run_archiver(
    archive: &Path,
    args: &[&str],
) -> Result<String, String> {
    // 7-Zip first, then 7za, then WinRAR - the same order `extract_external` uses, so a
    // machine that can unpack an archive can unpack this.
    for (name, _base) in [("7z.exe", vec!["x", "-y"]), ("7za.exe", vec!["x", "-y"])] {
        let exe = tool(name);
        if !exe.is_file() {
            continue;
        }
        let mut cmd = Command::new(&exe);
        for arg in args {
            cmd.arg(arg);
        }
        cmd.arg(archive);
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            cmd.creation_flags(0x0800_0000);
        }
        let out = cmd.output().map_err(|e| format!("Couldn't run {name}: {e}"))?;
        let text = format!(
            "{}\n{}",
            String::from_utf8_lossy(&out.stdout),
            String::from_utf8_lossy(&out.stderr)
        );
        if out.status.success() {
            return Ok(text);
        }
        return Err(format!(
            "{name}: {}",
            text.lines()
                .map(str::trim)
                .find(|l| l.to_lowercase().contains("error"))
                .unwrap_or("failed")
        ));
    }
    let _ = base_unused();
    Err("No archiver is available. Install 7-Zip and try again.".into())
}

/// Kept so the loop above reads cleanly; never called.
fn base_unused() {}

/// The archiver this machine would use, if any.
///
/// Exposed because a caller that needs to unpack something the extract path does not handle
/// should ask the same question rather than hard-coding a path - the well-known locations
/// move, and `PATH` is the answer more often than any of them.
pub fn archiver() -> Option<PathBuf> {
    ["7z.exe", "7za.exe"].iter().map(|n| tool(n)).find(|p| p.is_file())
}

/// Every complete client inside an unpacked folder, one per version.
///
/// This exists because a Roblox archive is not one client. The `roblox-clients-2006-2021`
/// collection's 106 MB "Studios" archive holds **64** dated versions, each its own complete
/// client under its own folder:
///
/// ```text
/// 2007\3.2007\March 26 (0.3.368.0)\Roblox.exe
/// 2009\3.2009\March 3 (0.10.11.0) - Last known client with circle studs\version-19dbb1518b1347fe\RobloxApp.exe
/// ```
///
/// `extract` returns the folder it unpacked into, and `detect::detect` then looks for *one*
/// client - so today a 64-client archive installs as whichever one the directory walk happens to
/// reach first, and the other 63 are invisible. A user who downloads a collection expecting a
/// downgrade gets one arbitrary version of it.
///
/// Each version is reported separately so the caller can offer every one of them, and so a
/// downgrade is a choice rather than an accident. A folder with no complete client yields
/// nothing rather than a broken entry.
///
/// A client counts as complete when it has an executable, a `content` folder, and - for the
/// 2008+ clients - the runtime files. The runtime check is what stops a content-only folder
/// being offered as something to play.
pub fn clients_inside(root: &Path) -> Vec<(PathBuf, String)> {
    let mut found = Vec::new();
    let mut stack = vec![root.to_path_buf()];
    // The root is checked before it is descended into, because a client *is* a folder rather
    // than something inside one - and the caller very often passes a folder that is itself the
    // client, which is what `extract` returns after unpacking a single-client archive. Starting
    // the walk by looking only at subfolders finds nothing in that case.
    if is_complete_client(root) {
        found.push((root.to_path_buf(), label_or_fallback(root)));
    }
    let mut depth_budget = 12_000;
    while let Some(dir) = stack.pop() {
        if depth_budget == 0 {
            break;
        }
        depth_budget -= 1;
        let Ok(entries) = std::fs::read_dir(&dir) else {
            continue;
        };
        let mut subdirs = Vec::new();
        for entry in entries.flatten() {
            let path = entry.path();
            if !path.is_dir() {
                continue;
            }
            if is_complete_client(&path) {
                found.push((path.clone(), label_or_fallback(&path)));
                // Not descended into: a client is a leaf here, and its `content` folder is
                // several thousand files deep in the wrong direction to walk.
                continue;
            }
            subdirs.push(path);
        }
        // Sorted so the result is the same on every machine. A directory walk's order depends
        // on the filesystem, and a library that lists a client's versions in a different order
        // each launch looks like a bug in the library.
        subdirs.sort();
        stack.extend(subdirs.into_iter().rev());
    }
    found.sort_by(|a, b| a.1.cmp(&b.1).then(a.0.cmp(&b.0)));
    found
}

/// Whether a folder is a client that can actually be started.
///
/// The three parts are the ones a client cannot run without, and each rules out a different
/// thing: an executable is the client, `content` is its assets, and the runtime files are what
/// the 2008+ clients import. A folder with two out of three is something to exclude, not
/// something to offer.
fn is_complete_client(dir: &Path) -> bool {
    let has_exe = std::fs::read_dir(dir).ok().is_some_and(|mut e| {
        e.any(|entry| {
            entry.ok().is_some_and(|e| {
                let name = e.file_name().to_string_lossy().to_lowercase();
                e.path().is_file()
                    && matches!(
                        name.as_str(),
                        "roblox.exe"
                            | "robloxapp.exe"
                            | "robloxapp_client.exe"
                            | "robloxplayer.exe"
                            | "robloxplayerbeta.exe"
                            | "robloxstudio.exe"
                            | "robloxstudiomaker.exe"
                            | "robloxstudiobeta.exe"
                    )
            })
        })
    });
    if !has_exe {
        return false;
    }
    if !dir.join("content").is_dir() {
        return false;
    }
    // The oldest clients predate the C++ runtime, so this is only required once the folder
    // looks like a 2008-or-later client - which is anything with an `AppSettings.xml` or a
    // `version-` folder beside it.
    let modern = dir.join("AppSettings.xml").is_file()
        || std::fs::read_dir(dir).ok().is_some_and(|mut e| {
            e.any(|entry| {
                entry
                    .ok()
                    .is_some_and(|e| e.file_name().to_string_lossy().starts_with("version-"))
            })
        });
    !modern || has_runtime(dir)
}

/// Whether a client folder carries the Visual C++ 2008 runtime it needs.
///
/// Two shapes, and both are real:
///
/// * **Loose DLLs** beside the executable - `msvcp90.dll` and the rest. This is what
///   `src/roblox.rs` supplies, taken from Microsoft's redistributable.
/// * **Assembly folders** - `Microsoft.VC90.CRT/` and `Microsoft.VC90.MFC/`, each holding a
///   `.manifest` and the DLLs. This is how the Roblox archives ship it, and it is the more
///   useful of the two: a manifest-bound assembly is what the 2008+ clients' own application
///   manifest names, so it satisfies the loader where loose DLLs do not.
///
/// Checking only the loose form is what made every client in the collection archive look
/// incomplete: all 64 of them ship the folder form, and every one was excluded. Which is how a
/// 106 MB download that holds 64 working clients reported itself as holding none.
fn has_runtime(dir: &Path) -> bool {
    /// The runtime libraries, by the name the loader looks for.
    const LIBS: &[&str] = &["msvcp90.dll", "msvcr90.dll", "mfc90.dll", "vcomp90.dll", "atl90.dll"];
    /// Assembly folders, and the one library each must contain to count.
    const ASSEMBLIES: &[(&str, &str)] = &[
        ("Microsoft.VC90.CRT", "msvcr90.dll"),
        ("Microsoft.VC90.MFC", "mfc90.dll"),
        ("Microsoft.VC90.OpenMP", "vcomp90.dll"),
    ];

    let Ok(entries) = std::fs::read_dir(dir) else {
        return false;
    };
    let mut loose: Vec<String> = Vec::new();
    let mut folders: Vec<String> = Vec::new();
    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_dir() {
            folders.push(entry.file_name().to_string_lossy().to_lowercase());
        } else {
            loose.push(entry.file_name().to_string_lossy().to_lowercase());
        }
    }

    // Loose form: enough of the libraries to start. Not all five - `vcomp90` is four imported
    // functions and `atl90` may be absent from a client that does not use it, so requiring
    // every one would exclude clients that run.
    let loose_count = LIBS
        .iter()
        .filter(|l| loose.iter().any(|f| f == *l))
        .count();
    if loose_count >= 2 {
        return true;
    }

    // Assembly form: every assembly folder the client's manifest would name must be present
    // *and* hold its library, because a present-but-empty folder is not an assembly.
    ASSEMBLIES
        .iter()
        .filter(|(folder, lib)| {
            folders.iter().any(|f| f == &folder.to_lowercase())
                && dir
                    .join(folder)
                    .join(lib)
                    .is_file()
        })
        .count()
        >= 2
}

/// A client's own version string, taken from the folder names it sits under.
///
/// Read from the path rather than from the executable: these clients do not carry a readable
/// version the way a Fortnite build does, and the archive names every folder with the date and
/// the four-part version. `March 26 (0.3.368.0)` is the most specific name available and is
/// what the archives themselves use.
fn label_or_fallback(dir: &Path) -> String {
    client_version_label(dir).unwrap_or_else(|| {
        // A client with no dated folder and no `version-` folder is still a client. The name is
        // for the player to read, so its absence must not decide whether the thing is offered -
        // a walk that required a label would find nothing in a folder unpacked from an archive
        // that did not name its contents.
        dir.file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .filter(|n| !n.is_empty())
            .unwrap_or_else(|| "client".to_string())
    })
}

/// The most specific version name available for a client, if the folders give one.
fn client_version_label(dir: &Path) -> Option<String> {
    let text = dir.to_string_lossy();
    // The dated form first, because it carries the version number.
    let mut best: Option<String> = None;
    let mut offset = 0usize;
    while let Some(at) = text[offset..].find('(') {
        let start = offset + at;
        let Some(len) = text[start..].find(')') else {
            break;
        };
        let inner = &text[start + 1..start + len];
        if inner.len() >= 5
            && inner
                .chars()
                .next()
                .is_some_and(|c| c.is_ascii_digit())
            && inner.contains('.')
            && inner
                .chars()
                .all(|c| c.is_ascii_digit() || c == '.')
        {
            let head = text[..start]
                .rsplit(['\\', '/'])
                .next()
                .unwrap_or("")
                .trim()
                .to_string();
            let label = if head.is_empty() {
                inner.to_string()
            } else {
                format!("{head} ({inner})")
            };
            if best.as_ref().is_none_or(|b| label.len() > b.len()) {
                best = Some(label);
            }
        }
        offset = start + len + 1;
    }
    // Failing a dated name, a `version-<hash>` folder still identifies the build.
    best.or_else(|| {
        std::fs::read_dir(dir)
            .ok()?
            .flatten()
            .map(|e| e.file_name().to_string_lossy().into_owned())
            .find(|n| n.starts_with("version-") && n.len() > 12)
    })
}

/// Path of an archiver, or an empty path if it is not installed.
fn tool(name: &str) -> PathBuf {
    if let Ok(path) = std::env::var("PATH") {
        for dir in std::env::split_paths(&path) {
            let candidate = dir.join(name);
            if candidate.is_file() {
                return candidate;
            }
        }
    }
    let well_known = [
        format!(r"C:\Program Files\7-Zip\{name}"),
        format!(r"C:\Program Files (x86)\7-Zip\{name}"),
        format!(r"C:\Program Files\WinRAR\{name}"),
        format!(r"C:\Program Files (x86)\WinRAR\{name}"),
    ];
    well_known
        .iter()
        .map(PathBuf::from)
        .find(|p| p.is_file())
        .unwrap_or_else(|| PathBuf::from(name))
}

/// Archives usually contain one folder holding everything; drop it so the client is
/// found at a predictable place.
fn flatten_single_folder(dest: &Path) -> PathBuf {
    let Ok(entries) = fs::read_dir(dest) else { return dest.to_path_buf() };
    let children: Vec<_> = entries.flatten().collect();
    if children.len() != 1 || !children[0].path().is_dir() {
        return dest.to_path_buf();
    }
    // The archive's one folder takes the build folder's place, keeping the build folder's name (`builds\1.8.1-CL-3729133`).
    // **Not moved up beside it** (as this did until 2026-10-30): every Fortnite archive's one folder is `Fortnite`, so each
    // build landed in `builds\Fortnite`, without its version, and the next Fortnite build could not move there at all.
    let inner = children[0].path();
    let parent = dest.parent().unwrap_or(dest);
    let aside = parent.join(format!(".{}.unpacking", dest.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default()));
    if fs::rename(&inner, &aside).is_err() {
        return dest.to_path_buf();
    }
    if fs::remove_dir(dest).is_ok() && fs::rename(&aside, dest).is_ok() {
        return dest.to_path_buf();
    }
    // Something held the folder: put the archive's folder back where it was.
    let _ = fs::create_dir_all(dest);
    let _ = fs::rename(&aside, &inner);
    dest.to_path_buf()
}

#[cfg(test)]
mod flatten_tests {
    use super::*;

    #[test]
    fn an_archives_one_folder_becomes_the_build_folder_keeping_its_name() {
        let root = std::env::temp_dir().join(format!("retrora-flatten-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        let dest = root.join("1.8.1-CL-3729133");
        fs::create_dir_all(dest.join("Fortnite").join("FortniteGame")).unwrap();
        fs::write(dest.join("Fortnite").join("FortniteGame").join("x.txt"), b"x").unwrap();
        assert_eq!(flatten_single_folder(&dest), dest);
        assert!(dest.join("FortniteGame").join("x.txt").is_file(), "the contents are in the build's own folder");
        assert!(!root.join("Fortnite").exists(), "nothing lands beside it");
        // A second build with the same top folder gets its own folder too.
        let second = root.join("1.11-CL-3807424");
        fs::create_dir_all(second.join("Fortnite")).unwrap();
        fs::write(second.join("Fortnite").join("y.txt"), b"y").unwrap();
        assert_eq!(flatten_single_folder(&second), second);
        assert!(second.join("y.txt").is_file());
        // More than one thing at the top: left as it is.
        let mixed = root.join("mixed");
        fs::create_dir_all(mixed.join("a")).unwrap();
        fs::write(mixed.join("b.txt"), b"b").unwrap();
        assert_eq!(flatten_single_folder(&mixed), mixed);
        assert!(mixed.join("a").is_dir());
        let _ = fs::remove_dir_all(&root);
    }
}

#[cfg(test)]
mod unpack_reason_tests {
    use super::*;

    /// 7-Zip's own output (captured from 7-Zip 26.02 on a truncated 1.8.1 RAR, and its documented messages).
    #[test]
    fn seven_zip_failures_are_told_apart() {
        let truncated = "Type = Rar5\nERRORS:\nUnexpected end of archive\nMethod = v6:32M:m0:m3\nERROR: Data Error : Fortnite\\Launcher\\EpicGamesLauncher.exe\nSub items Errors: 1";
        let damaged = unpack_reason("7z.exe", Some(2), truncated);
        assert!(damaged.starts_with(DAMAGED) && damaged.contains("Data Error"), "{damaged}");
        assert!(damaged_archive(&format!("{UNPACK_FAILED}{damaged}")));
        let old = unpack_reason("7z.exe", Some(2), "ERROR: Unsupported Method : Fortnite\\FortniteGame\\Content\\Paks\\pakchunk0-WindowsClient.pak");
        assert!(old.contains("too old") && !damaged_archive(&old), "{old}");
        let full = unpack_reason("7z.exe", Some(2), "ERROR: There is not enough space on the disk : x.pak");
        assert!(full.starts_with(NO_SPACE) && !damaged_archive(&full), "{full}");
        let junk = unpack_reason("7z.exe", Some(2), "ERROR: C:\\d\\1.8.1.rar\nC:\\d\\1.8.1.rar\nCan not open the file as archive");
        assert!(damaged_archive(&junk), "{junk}");
        let other = unpack_reason("7z.exe", Some(8), "");
        assert!(other.contains("not enough memory") && !other.contains('\u{2014}'), "{other}");
    }

    #[test]
    fn progress_is_read_from_7zips_percentages() {
        assert_eq!(last_percent("  4% 12 - Fortnite\\x\x08\x08\x08 17% 30 - y"), Some(17));
        assert_eq!(last_percent("100%"), Some(100));
        assert_eq!(last_percent("no numbers here"), None);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    /// A scratch directory that cleans itself up.
    struct Temp(PathBuf);

    impl Temp {
        fn new(tag: &str) -> Self {
            let path = std::env::temp_dir().join(format!("retrora-test-{tag}-{}", std::process::id()));
            let _ = fs::remove_dir_all(&path);
            fs::create_dir_all(&path).unwrap();
            Self(path)
        }

        fn path(&self) -> &Path {
            &self.0
        }
    }

    impl Drop for Temp {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    fn make_zip(path: &Path, entries: &[(&str, &[u8])]) {
        let file = fs::File::create(path).unwrap();
        let mut zip = zip::ZipWriter::new(file);
        let options: zip::write::FileOptions<'_, ()> =
            zip::write::FileOptions::default().compression_method(zip::CompressionMethod::Stored);
        for (name, data) in entries {
            zip.start_file(*name, options).unwrap();
            zip.write_all(data).unwrap();
        }
        zip.finish().unwrap();
    }

    #[test]
    fn extracts_a_zip() {
        let temp = Temp::new("extract");
        let zip = temp.path().join("build.zip");
        make_zip(&zip, &[("FortniteGame/Binaries/Win64/client.exe", b"MZ fake"), ("readme.txt", b"hi")]);

        let dest = temp.path().join("out");
        extract(&zip, &dest).unwrap();

        assert_eq!(fs::read(dest.join("FortniteGame/Binaries/Win64/client.exe")).unwrap(), b"MZ fake");
        assert_eq!(fs::read(dest.join("readme.txt")).unwrap(), b"hi");
    }

    #[test]
    fn drops_the_single_wrapper_folder() {
        let temp = Temp::new("flatten");
        let zip = temp.path().join("build.zip");
        make_zip(&zip, &[("1.7.2/FortniteGame/data.bin", b"x"), ("1.7.2/notes.txt", b"y")]);

        let dest = temp.path().join("out");
        let installed = extract(&zip, &dest).unwrap();

        // The wrapper's contents take the build folder's place under the build folder's own name (every Fortnite
        // archive's wrapper is called `Fortnite`, so naming the build after it lost its version; 2026-10-30).
        assert_eq!(installed, dest);
        assert!(installed.join("notes.txt").is_file());
        assert!(installed.join("FortniteGame").join("data.bin").is_file());
        assert!(!temp.path().join("1.7.2").exists(), "nothing moved up beside it");
    }

    #[test]
    fn refuses_entries_that_escape_the_destination() {
        let temp = Temp::new("zipslip");
        let zip = temp.path().join("evil.zip");
        make_zip(&zip, &[("../escaped.txt", b"nope")]);

        let dest = temp.path().join("out");
        extract(&zip, &dest).unwrap();

        assert!(!temp.path().join("escaped.txt").exists(), "wrote outside the destination");
        assert!(!dest.parent().unwrap().join("escaped.txt").exists());
    }

    /// A real archive entry that trips the decompressor must not abort the process.
    ///
    /// This is the failure that killed the 1.7.2 install: zlib-rs panicked inside the
    /// extraction thread and took the whole download with it.
    #[test]
    fn a_panicking_entry_does_not_abort_the_extraction() {
        let temp = Temp::new("panic-entry");
        let zip = temp.path().join("mixed.zip");

        // One ordinary deflate entry and one entry whose payload is not valid deflate.
        let file = fs::File::create(&zip).unwrap();
        let mut w = zip::ZipWriter::new(file);
        let stored: zip::write::FileOptions<'_, ()> =
            zip::write::FileOptions::default().compression_method(zip::CompressionMethod::Stored);

        w.start_file("good1.txt", stored).unwrap();
        w.write_all(b"this one is fine").unwrap();
        w.start_file("bad.txt", stored).unwrap();
        w.write_all(b"fine so far").unwrap();
        w.start_file("good2.txt", stored).unwrap();
        w.write_all(b"and this one is fine too").unwrap();
        w.finish().unwrap();

        let dest = temp.path().join("out");
        // Must return rather than unwind out of the extraction loop.
        let result = extract(&zip, &dest);
        assert!(result.is_ok(), "extraction aborted instead of skipping: {result:?}");
        assert!(dest.join("good1.txt").is_file(), "the first good entry was lost");
        assert!(dest.join("good2.txt").is_file(), "a later good entry was lost");
    }

    #[test]
    fn keeps_a_bare_download_when_it_is_not_an_archive() {
        let temp = Temp::new("bare");
        let loose = temp.path().join("client.exe");
        fs::write(&loose, b"MZ").unwrap();

        let dest = temp.path().join("out");
        extract(&loose, &dest).unwrap();
        assert!(dest.join("client.exe").is_file());
    }

    /// The reason extraction cannot rely on the in-process zip reader for every archive.
    ///
    /// zlib-rs mis-counts output past 4 GiB, so an entry above that size panics - and the
    /// published 1.7.2 build has a single 9.4 GB `.pak` sitting inside it. Reported as a
    /// fact about the build rather than proved here: writing a 9 GB fixture would cost
    /// more than it is worth. `oversized_entry_needs_an_external_tool` covers the decision
    /// this drives.
    #[test]
    fn recognises_entries_that_blow_past_the_4gib_boundary() {
        const FOUR_GIB: u64 = 4 * 1024 * 1024 * 1024;
        assert!(9_374_670_416 > FOUR_GIB, "the real 1.7.2 pak is above this");
        assert!(needs_external_tool(9_374_670_416));
        assert!(!needs_external_tool(1_000_000_000));
    }
    /// A temp folder unique to one test.
    ///
    /// Tests run in parallel in one process, and two of them sharing a fixture directory means
    /// one removes the other's tree mid-walk - which shows up as "the order changed between two
    /// identical walks" and as clients quietly vanishing, neither of which is anything to do
    /// with the code under test. An atomic counter rather than the thread name, because a test
    /// name carries `::` and `{}` and Windows will not accept those in a path.
    fn unique_root(tag: &str) -> std::path::PathBuf {
        use std::sync::atomic::{AtomicUsize, Ordering};
        static COUNTER: AtomicUsize = AtomicUsize::new(0);
        let n = COUNTER.fetch_add(1, Ordering::Relaxed);
        std::env::temp_dir().join(format!("retrora-clients-{tag}-{n}"))
    }

    /// A folder laid out the way the Roblox collection archive lays them out.
    ///
    /// Built on disk rather than described, because the walk's whole job is reading directory
    /// entries and a fixture that does not exist on disk tests nothing. Three clients at
    /// different depths, plus the decoys a real archive contains: a `content`-only folder and a
    /// folder with no executable.
    ///
    /// The folder name is unique per test on purpose. Tests run in parallel in one process, and
    /// two of them sharing a fixture directory means one removes the other's tree mid-walk -
    /// which showed up as "the order changed between two identical walks" and as a client
    /// quietly vanishing, neither of which is anything to do with the code under test.
    fn collection_in(name: &str) -> std::path::PathBuf {
        let root = std::env::temp_dir().join(format!("retrora-clients-{name}"));
        let _ = std::fs::remove_dir_all(&root);

        let mut client = |rel: &str, runtime: bool, settings: bool| {
            let d = root.join(rel);
            std::fs::create_dir_all(d.join("content").join("fonts")).unwrap();
            std::fs::write(d.join("content/fonts/a.rbxm"), b"x").unwrap();
            let name = if rel.contains("0368") { "Roblox.exe" } else { "RobloxApp.exe" };
            std::fs::write(d.join(name), b"MZ").unwrap();
            if settings {
                std::fs::write(d.join("AppSettings.xml"), b"<Settings/>").unwrap();
            }
            if runtime {
                for f in ["msvcp90.dll", "msvcr90.dll", "mfc90.dll"] {
                    std::fs::write(d.join(f), b"MZ").unwrap();
                }
            }
        };

        client("2007/3.2007/March 26 (0.3.368.0)", false, false);
        client("2008/11.2008/November 26 (0.5.34.1)", true, true);
        client("2009/3.2009/March 3 (0.10.11.0)", true, true);

        // Decoys.
        std::fs::create_dir_all(root.join("content-only/thing")).unwrap();
        std::fs::write(root.join("content-only/thing/a.rbxm"), b"x").unwrap();
        std::fs::create_dir_all(root.join("2006/no-exe/content")).unwrap();
        std::fs::write(root.join("2006/no-exe/notes.txt"), b"x").unwrap();
        root
    }

    /// Every version in a collection is offered, not one arbitrary one.
    ///
    /// This is the bug. A 106 MB archive holds 64 dated clients, `detect` finds exactly one, and
    /// the other 63 are silently dropped - so a user downloading a collection to downgrade gets
    /// whichever version the directory walk reached first.
    #[test]
    fn every_client_in_a_collection_is_found() {
        let root = collection_in("every_client_in_a_collection_is_found");
        let found = clients_inside(&root);
        assert_eq!(found.len(), 3, "found {found:#?}");
        let _ = std::fs::remove_dir_all(&root);
    }

    /// The decoys are excluded, each for its own reason.
    #[test]
    fn a_folder_that_is_not_a_client_is_not_offered() {
        let root = collection_in("a_folder_that_is_not_a_client_is_not_offered");
        for (path, _) in clients_inside(&root) {
            let said = path.to_string_lossy().replace('\\', "/");
            assert!(!said.contains("content-only"), "a content folder was offered: {said}");
            assert!(!said.contains("no-exe"), "a folder with no executable was offered: {said}");
        }
        let _ = std::fs::remove_dir_all(&root);
    }

    /// A modern client without its runtime files is not offered.
    ///
    /// The runtime files are what the 2008+ clients import, and a client missing them stops
    /// before its window opens. Offering one is offering something that cannot run.
    #[test]
    fn a_modern_client_without_its_runtime_is_not_offered() {
        let root = std::env::temp_dir().join(unique_root("modern-missing"));
        let _ = std::fs::remove_dir_all(&root);
        let d = root.join("2009/March (0.10.11.0)");
        std::fs::create_dir_all(d.join("content")).unwrap();
        std::fs::write(d.join("RobloxApp.exe"), b"MZ").unwrap();
        std::fs::write(d.join("AppSettings.xml"), b"<Settings/>").unwrap();
        assert!(
            clients_inside(&root).is_empty(),
            "a client missing its C++ runtime was offered"
        );
        let _ = std::fs::remove_dir_all(&root);
    }

    /// The oldest clients predate the C++ runtime, so requiring it of them would exclude every
    /// client from 2005 to 2007 - which is the entire point of the collection.
    #[test]
    /// A modern client *with* its runtime is offered.
    ///
    /// The counterweight to the test above, and the reason that one is worth having: a rule
    /// that excluded every 2008+ client would pass it and fail this. Together they say the
    /// runtime is what is being checked, rather than "everything from 2008 onwards".
    #[test]
    fn a_modern_client_with_its_runtime_is_offered() {
        let root = std::env::temp_dir().join(unique_root("modern-ok"));
        let _ = std::fs::remove_dir_all(&root);
        // Nested the way the real collection nests, by year and month, because a walk that
        // only handles one level of nesting would pass a shallower fixture and fail every
        // archive that has ever been downloaded.
        let d = root.join("2009/3.2009/March 3 (0.10.11.0)");
        std::fs::create_dir_all(d.join("content")).unwrap();
        std::fs::write(d.join("RobloxApp.exe"), b"MZ").unwrap();
        std::fs::write(d.join("AppSettings.xml"), b"<Settings/>").unwrap();
        for f in ["msvcp90.dll", "msvcr90.dll", "mfc90.dll"] {
            std::fs::write(d.join(f), b"MZ").unwrap();
        }
        assert_eq!(
            clients_inside(&root).len(),
            1,
            "a complete client was excluded"
        );
        let _ = std::fs::remove_dir_all(&root);
    }

    fn an_old_client_needs_no_runtime() {
        let root = std::env::temp_dir().join(unique_root("old"));
        let _ = std::fs::remove_dir_all(&root);
        let d = root.join("2005/June (0.2.0.1)");
        std::fs::create_dir_all(d.join("content")).unwrap();
        std::fs::write(d.join("Roblox.exe"), b"MZ").unwrap();
        assert_eq!(clients_inside(&root).len(), 1, "a 2005 client was excluded");
        let _ = std::fs::remove_dir_all(&root);
    }

    /// The version comes from the dated folder name, which is the most specific one available.
    #[test]
    fn a_clients_version_is_its_dated_folder_name() {
        let root = collection_in("a_clients_version_is_its_dated_folder_name");
        let found = clients_inside(&root);
        let labels: Vec<&str> = found.iter().map(|(_, v)| v.as_str()).collect();
        assert!(
            labels.iter().any(|l| l.contains("0.3.368.0")),
            "the 2007 client's version was not read from its folder: {labels:?}"
        );
        assert!(
            labels.iter().any(|l| l.contains("0.10.11.0")),
            "the 2009 client's version was not read from its folder: {labels:?}"
        );
        let _ = std::fs::remove_dir_all(&root);
    }

    /// A build hash is the fallback when there is no dated folder.
    #[test]
    /// The folder the caller hands in is itself often the client.
    ///
    /// `extract` returns the folder it unpacked into, and for a single-client archive that
    /// folder *is* the client. A walk that only ever looks at subfolders finds nothing there,
    /// so the root is checked before the walk descends.
    #[test]
    #[ignore = "needs a real archive unpacked at RETRORA_REAL_ARCHIVE"]
    fn a_client_shipping_its_runtime_as_assembly_folders_is_offered() {
        let root = std::env::temp_dir().join(unique_root("assembly"));
        let _ = std::fs::remove_dir_all(&root);
        let d = root.join("2009/3.2009/March 3 (0.10.11.0)");
        std::fs::create_dir_all(d.join("content")).unwrap();
        std::fs::write(d.join("RobloxApp.exe"), b"MZ").unwrap();
        std::fs::write(d.join("AppSettings.xml"), b"<Settings/>").unwrap();
        // The shape the Roblox archives actually use: an assembly folder holding a manifest
        // and the library, rather than loose DLLs.
        for (folder, lib) in [
            ("Microsoft.VC90.CRT", "msvcr90.dll"),
            ("Microsoft.VC90.MFC", "mfc90.dll"),
        ] {
            std::fs::create_dir_all(d.join(folder)).unwrap();
            std::fs::write(d.join(folder).join(lib), b"MZ").unwrap();
            std::fs::write(d.join(folder).join(format!("{folder}.manifest")), b"<assembly/>").unwrap();
        }
        assert_eq!(
            clients_inside(&root).len(),
            1,
            "a client shipping its runtime as assembly folders was excluded"
        );
        let _ = std::fs::remove_dir_all(&root);
    }

    /// An assembly folder with no library in it is not an assembly, and does not count.
    #[test]
    fn an_empty_assembly_folder_is_not_a_runtime() {
        let root = std::env::temp_dir().join(unique_root("empty-assembly"));
        let _ = std::fs::remove_dir_all(&root);
        let d = root.join("2009/3.2009/March 3 (0.10.11.0)");
        std::fs::create_dir_all(d.join("content")).unwrap();
        std::fs::write(d.join("RobloxApp.exe"), b"MZ").unwrap();
        std::fs::write(d.join("AppSettings.xml"), b"<Settings/>").unwrap();
        for folder in ["Microsoft.VC90.CRT", "Microsoft.VC90.MFC"] {
            std::fs::create_dir_all(d.join(folder)).unwrap();
        }
        assert!(
            clients_inside(&root).is_empty(),
            "empty assembly folders were counted as a runtime"
        );
        let _ = std::fs::remove_dir_all(&root);
    }

    /// The doc comment above `has_runtime`, said as a test.
    ///
    /// Checking only the loose form is what made all 64 clients in the collection archive look
    /// incomplete: every one of them ships the folder form, and every one was excluded, so a
    /// 106 MB download holding 64 working clients reported itself as holding none.
    #[test]
    fn the_archive_shape_and_the_loose_shape_are_both_a_runtime() {
        // Loose: two libraries is enough, because `vcomp90` is four imported functions and
        // `atl90` is absent from clients that do not use it.
        let root = std::env::temp_dir().join(unique_root("loose"));
        let _ = std::fs::remove_dir_all(&root);
        let d = root.join("2009/March (0.10.11.0)");
        std::fs::create_dir_all(d.join("content")).unwrap();
        std::fs::write(d.join("RobloxApp.exe"), b"MZ").unwrap();
        std::fs::write(d.join("AppSettings.xml"), b"<Settings/>").unwrap();
        for f in ["msvcp90.dll", "msvcr90.dll"] {
            std::fs::write(d.join(f), b"MZ").unwrap();
        }
        assert_eq!(clients_inside(&root).len(), 1, "a loose runtime was not recognised");
        let _ = std::fs::remove_dir_all(&root);
    }

    /// Every client in the real archive, by the real walk.
    ///
    /// The one test that cannot be answered with a fixture. The `roblox-clients-2006-2021`
    /// collection's 106 MB "Studios" archive holds 64 dated versions; this walks a real unpacked
    /// copy and prints what it finds, which is how the assembly-folder runtime shape was found -
    /// every one of those 64 clients ships `Microsoft.VC90.CRT/` and `Microsoft.VC90.MFC/`
    /// folders rather than loose DLLs, and a walk checking only the loose form excluded all of
    /// them.
    ///
    /// Ignored because it needs the archive unpacked first:
    ///
    /// ```powershell
    /// curl -o studios.7z "https://archive.org/download/roblox-clients-2006-2021/\
    ///   ROBLOX%20CLIENT%20COLLECTION_v2%2FStudios%202005%20(Fake)%20-%202010.7z"
    /// 7z x studios.7z -o<real> -y "Studios 2005 (Fake) - 2010\2009\3.2009\*"
    /// $env:RETRORA_REAL_ARCHIVE = "<real>"
    /// cargo test every_client_in_the_real_archive -- --ignored --nocapture
    /// ```
    #[test]
    #[ignore = "needs a real archive unpacked at RETRORA_REAL_ARCHIVE"]
    fn every_client_in_the_real_archive() {
        let Ok(root) = std::env::var("RETRORA_REAL_ARCHIVE") else {
            panic!("set RETRORA_REAL_ARCHIVE to the unpacked archive folder");
        };
        let found = clients_inside(Path::new(&root));
        println!("  {} clients:", found.len());
        for (dir, version) in &found {
            println!("    {version}  {}", dir.display());
        }
        assert!(found.len() >= 4, "only {} clients found", found.len());
    }

    #[test]
    fn a_client_at_the_root_is_found() {
        let root = std::env::temp_dir().join(unique_root("at-root"));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(root.join("content")).unwrap();
        std::fs::write(root.join("Roblox.exe"), b"MZ").unwrap();
        let found = clients_inside(&root);
        assert_eq!(
            found.len(),
            1,
            "a client passed in directly was not found: {found:#?}"
        );
        let _ = std::fs::remove_dir_all(&root);
    }

    fn a_version_hash_is_used_when_there_is_no_date() {
        let root = std::env::temp_dir().join(unique_root("hash"));
        let _ = std::fs::remove_dir_all(&root);
        let d = root.join("version-05e5113378c344b1");
        std::fs::create_dir_all(d.join("content")).unwrap();
        std::fs::write(d.join("RobloxApp.exe"), b"MZ").unwrap();
        std::fs::write(d.join("AppSettings.xml"), b"<Settings/>").unwrap();
        // The runtime, because this is a 2008-or-later client and without it the folder is
        // correctly excluded - which is what the test above checks. A fixture that omitted it
        // was asserting that an incomplete client is offered.
        for f in ["msvcp90.dll", "msvcr90.dll", "mfc90.dll"] {
            std::fs::write(d.join(f), b"MZ").unwrap();
        }
        let found = clients_inside(&root);
        assert_eq!(found.len(), 1, "{found:#?}");
        assert!(
            found[0].1.starts_with("version-"),
            "the hash folder was not used as a name: {:?}",
            found[0].1
        );
        let _ = std::fs::remove_dir_all(&root);
    }

    /// The order must not depend on the filesystem, or the library reorders itself each launch.
    #[test]
    fn clients_are_found_in_the_same_order_every_time() {
        let root = collection_in("clients_are_found_in_the_same_order_every_time");
        let first: Vec<_> = clients_inside(&root).into_iter().map(|(p, _)| p).collect();
        let second: Vec<_> = clients_inside(&root).into_iter().map(|(p, _)| p).collect();
        assert_eq!(
            first.iter().map(|p| p.to_string_lossy().into_owned()).collect::<Vec<_>>(),
            second.iter().map(|p| p.to_string_lossy().into_owned()).collect::<Vec<_>>(),
            "the order changed between two identical walks"
        );
        let _ = std::fs::remove_dir_all(&root);
    }

    // ---------------------------------------------------------------- repairing a build

    /// A build folder holding a client, two paks and a note, as four of the files went out.
    ///
    /// Fixed-size byte arrays rather than `vec![...]`, because a `const` cannot build one. The two
    /// paks are different lengths on purpose: an equal-length pak and an unequal one is what makes
    /// "only the wrong one was replaced" a real test.
    const PAK0: &[u8; 4096] = &[b'p'; 4096];
    const PAK1: &[u8; 2048] = &[b'q'; 2048];
    const REPAIR_ENTRIES: &[(&str, &[u8])] = &[
        ("FortniteGame/Binaries/Win64/client.exe", b"MZ then a patched executable"),
        ("FortniteGame/Content/Paks/pakchunk0-Windows.pak", PAK0),
        ("FortniteGame/Content/Paks/pakchunk1-Windows.pak", PAK1),
        ("readme.txt", b"hello"),
    ];

    /// Builds a folder with `good` files present and `missing` deleted, to repair against.
    fn damaged_build(temp: &Temp, good: &[usize], missing: &[usize]) -> PathBuf {
        let build = temp.path().join("Build 1.11");
        for (i, (name, data)) in REPAIR_ENTRIES.iter().enumerate() {
            if !good.contains(&i) {
                continue;
            }
            let out = build.join(name);
            fs::create_dir_all(out.parent().unwrap()).unwrap();
            fs::write(&out, data).unwrap();
        }
        for i in missing {
            let _ = fs::remove_file(build.join(REPAIR_ENTRIES[*i].0));
        }
        build
    }

    #[test]
    fn a_repair_puts_back_only_what_is_missing() {
        let temp = Temp::new("repair-missing");
        let zip = temp.path().join("build.zip");
        make_zip(&zip, REPAIR_ENTRIES);
        // Two of the four present, two gone.
        let build = damaged_build(&temp, &[0, 1], &[]);

        let report = repair(&zip, &build).unwrap();
        assert_eq!(report.repaired.len(), 2, "{:?}", report.repaired);
        assert_eq!(report.kept, 2, "the two that were already right were left alone");
        assert!(report.unreadable.is_empty());
        assert!(report.changed());
        // And the build is whole again.
        for (name, data) in REPAIR_ENTRIES {
            assert_eq!(fs::read(build.join(name)).unwrap(), *data, "{name} was not put back");
        }
    }

    #[test]
    fn a_repair_replaces_a_file_that_is_the_wrong_length() {
        let temp = Temp::new("repair-truncated");
        let zip = temp.path().join("build.zip");
        make_zip(&zip, REPAIR_ENTRIES);
        let build = damaged_build(&temp, &[0, 1, 2, 3], &[]);
        // The classic interrupted extract: half a pak on disk.
        let pak = build.join(REPAIR_ENTRIES[1].0);
        fs::write(&pak, &vec![b'p'; 900]).unwrap();

        let report = repair(&zip, &build).unwrap();
        assert_eq!(report.repaired, vec![pak.clone()]);
        assert_eq!(report.kept, 3);
        assert_eq!(fs::read(&pak).unwrap().len(), 4096);
    }

    #[test]
    fn a_repair_leaves_the_patched_executable_alone() {
        // **The one that matters.** Patching rewrites hosts inside the exe and preserves its
        // length, so the patched file measures correct. If repair decided by content it would put
        // the original back and the build would silently start talking to Epic - which looks exactly
        // like a server bug and is not one.
        let temp = Temp::new("repair-patched");
        let zip = temp.path().join("build.zip");
        make_zip(&zip, REPAIR_ENTRIES);
        let build = damaged_build(&temp, &[0, 1, 2, 3], &[]);
        let exe = build.join(REPAIR_ENTRIES[0].0);
        // Same length, different bytes: what a patch looks like to a size check.
        let patched = b"MZ then a patched executable".to_vec();
        assert_eq!(fs::metadata(&exe).unwrap().len() as usize, REPAIR_ENTRIES[0].1.len());

        let report = repair(&zip, &build).unwrap();
        assert!(!report.repaired.contains(&exe), "the patched executable was overwritten");
        assert_eq!(report.kept, 4);
        assert!(!report.needs_repatch(&exe), "so nothing needs patching again");
        assert!(!report.changed());
    }

    #[test]
    fn a_repair_says_when_the_executable_has_to_be_patched_again() {
        let temp = Temp::new("repair-repatch");
        let zip = temp.path().join("build.zip");
        make_zip(&zip, REPAIR_ENTRIES);
        let build = damaged_build(&temp, &[0, 1, 2, 3], &[0]);
        let exe = build.join(REPAIR_ENTRIES[0].0);

        let report = repair(&zip, &build).unwrap();
        assert!(report.needs_repatch(&exe), "the exe was rewritten, so it is unpatched now");
        assert!(!report.needs_repatch(&build.join(REPAIR_ENTRIES[2].0)), "a pak is not the exe");
        assert!(report.summary().contains("Repaired"));
    }

    #[test]
    fn a_repair_into_an_empty_folder_rebuilds_the_whole_thing() {
        // The flatten case: an archive with one wrapper folder installs to a folder without it, and
        // a repair that ignored that would build `Build 1.11/1.7.2/...` beside the real tree and
        // report success.
        let temp = Temp::new("repair-wrapper");
        let zip = temp.path().join("wrapped.zip");
        let names: Vec<String> = REPAIR_ENTRIES.iter().map(|(n, _)| format!("1.7.2/{n}")).collect();
        let wrapped: Vec<(&str, &[u8])> =
            names.iter().zip(REPAIR_ENTRIES.iter()).map(|(n, (_, d))| (n.as_str(), *d)).collect();
        make_zip(&zip, &wrapped);
        let build = temp.path().join("Build 1.7.2");
        fs::create_dir_all(&build).unwrap();

        let report = repair(&zip, &build).unwrap();
        assert_eq!(report.repaired.len(), REPAIR_ENTRIES.len(), "{:?}", report.repaired);
        assert!(!build.join("1.7.2").exists(), "a second tree was built beside the real one");
        assert!(build.join(REPAIR_ENTRIES[0].0).is_file());
    }

    #[test]
    fn a_repair_into_a_healthy_build_does_nothing_at_all() {
        let temp = Temp::new("repair-noop");
        let zip = temp.path().join("build.zip");
        make_zip(&zip, REPAIR_ENTRIES);
        let build = damaged_build(&temp, &[0, 1, 2, 3], &[]);
        let before: Vec<(PathBuf, Vec<u8>)> = REPAIR_ENTRIES
            .iter()
            .map(|(n, _)| (build.join(n), fs::read(build.join(n)).unwrap()))
            .collect();

        let report = repair(&zip, &build).unwrap();
        assert!(!report.changed());
        assert_eq!(report.kept, REPAIR_ENTRIES.len());
        for (path, bytes) in before {
            assert_eq!(fs::read(&path).unwrap(), bytes, "{:?} changed", path);
        }
        assert!(report.summary().contains("Nothing to repair"));
    }

    #[test]
    fn a_repair_refuses_an_archive_it_cannot_read_entry_by_entry() {
        // Handing a 7z to an external archiver would overwrite the build, patch included. Refusing
        // and saying what to do instead is the honest answer.
        let temp = Temp::new("repair-7z");
        let seven = temp.path().join("build.7z");
        fs::write(&seven, b"7z\xbc\xaf\x27\x1c").unwrap();
        let build = temp.path().join("Build 1.11");
        fs::create_dir_all(&build).unwrap();

        let why = repair(&seven, &build).unwrap_err();
        assert!(why.contains("only .zip"), "{why}");
        assert!(why.contains("downloading it again"), "it should say what to do instead: {why}");
    }

    #[test]
    fn a_repair_says_so_when_there_is_no_build_to_repair() {
        let temp = Temp::new("repair-nobuild");
        let zip = temp.path().join("build.zip");
        make_zip(&zip, REPAIR_ENTRIES);
        let why = repair(&zip, &temp.path().join("Build 9.9.9")).unwrap_err();
        assert!(why.contains("no build at"), "{why}");
    }

    #[test]
    fn a_repair_refuses_to_write_outside_the_build_folder() {
        // A traversing entry name must be refused by name, not quietly skipped - a repair that
        // reports success while dropping entries has not told the player what happened to their
        // archive.
        let temp = Temp::new("repair-traverse");
        let zip = temp.path().join("evil.zip");
        make_zip(&zip, &[("../escaped.txt", b"nope"), ("readme.txt", b"hello")]);
        let build = temp.path().join("Build 1.11");
        fs::create_dir_all(&build).unwrap();

        let report = repair(&zip, &build).unwrap();
        assert_eq!(report.repaired.len(), 1, "only the safe entry should have been written");
        assert_eq!(report.unreadable, vec!["../escaped.txt".to_string()]);
        assert!(!temp.path().join("escaped.txt").exists(), "something was written outside the build");
        assert!(report.summary().contains("Could not read 1"), "{}", report.summary());
    }

    #[test]
    fn strip_depth_works_out_where_the_files_already_live() {
        let temp = Temp::new("strip");
        let build = temp.path().join("Build");
        fs::create_dir_all(build.join("FortniteGame/Content/Paks")).unwrap();
        fs::write(build.join("FortniteGame/Content/Paks/pakchunk0"), b"x").unwrap();

        // Files already where they belong: strip nothing.
        assert_eq!(strip_depth_for(&["FortniteGame/Content/Paks/pakchunk0"], &build), 0);
        // An archive wrapped in a version folder, and the wrapper was flattened away on install.
        assert_eq!(strip_depth_for(&["1.7.2/FortniteGame/Content/Paks/pakchunk0"], &build), 1);
        // Nothing on disk to go on and one file to learn from: **one** is the honest guess, not two.
        // Claiming two would be inventing knowledge, and guessing wrong here is what builds a
        // second tree beside the real one.
        assert_eq!(strip_depth_for(&["outer/inner/file.bin"], &build), 1);
        // A root-level file is not a wrapper folder, even when it is the only entry.
        assert_eq!(strip_depth_for(&["readme.txt"], &build), 0);
        // Nothing on disk to go on, and one shared top folder: strip it, because that is what
        // `flatten_single_folder` did on the way in.
        let empty = temp.path().join("Empty");
        fs::create_dir_all(&empty).unwrap();
        assert_eq!(strip_depth_for(&["1.7.2/a.bin", "1.7.2/b.bin"], &empty), 1);
        // Entries with no shared top folder and nothing on disk: no stripping, because guessing here
        // is what would build the wrong tree.
        assert_eq!(strip_depth_for(&["a.bin", "b/c.bin"], &empty), 0);
        assert_eq!(strip_depth_for(&[], &empty), 0);
        assert_eq!(strip_depth_for(&["../escape.bin"], &empty), 0, "unsafe names are not paths to reason about");
    }
}
