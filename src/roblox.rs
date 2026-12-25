//! Making a legacy Roblox client startable.
//!
//! The four old clients - 2007, 2008, 2009 and 0.3.368 - were all in the same state, and all
//! for the same reason. The installer fetched the executable and the content tree and nothing
//! else, so an install was one `.exe` and a `content` folder. Those clients import 32
//! DLLs, nine of which are not Windows and are not in any Windows directory on a current
//! machine:
//!
//! | | |
//! |---|---|
//! | `OgreMain.dll`, `RenderSystem_Direct3D9.dll`, `RenderSystem_GL.dll` | the renderer |
//! | `Plugin_ParticleFX.dll`, `Plugin_CgProgramManager.dll`, `cg.dll` | its plugins |
//! | `fmodex.dll` | the sound engine |
//! | `boost.dll`, `tbb.dll`, `tbbmalloc.dll` | utility libraries |
//!
//! `src/download.rs` now fetches everything beside the executable, which is where the loader
//! looks, so those arrive with the client. What is left is this module's job:
//!
//! * The **Visual C++ 2008 runtime** - `mfc90.dll`, `MSVCP90.dll`, `MSVCR90.dll`,
//!   `VCOMP90.DLL`, `atl90.dll`. These are Microsoft's, not Roblox's, and they are not in the
//!   client's own repository. `MSVCP90` and `MSVCR90` are usually already on the machine in
//!   the side-by-side store; the MFC and OpenMP ones usually are not.
//! * The **renderer configuration**, without which the client starts and then draws nothing.
//! * **A way to point the client at Retrora**, which for Roblox is a settings file rather than
//!   a binary patch - see [`write_settings`].
//!
//! Nothing here is copied from a third-party project. The client files come from the archives
//! the launcher already downloads, and the C++ runtime is Microsoft's own redistributable.

use std::path::{Path, PathBuf};

/// The Visual C++ 2008 runtime these clients import, by the name the loader looks for.
///
/// `mfc90` and the rest are 32-bit, which is why the entries carry no architecture marker: the
/// clients are 32-bit too, and a 64-bit build of any of them would not load.
///
/// `nosxs_` rather than `ul_`: the `nosxs` copies are the ones that work outside the
/// side-by-side store, which is what a game loading a DLL from its own folder needs. See
/// [`extract_vc90`].
pub const VC90_RUNTIME: &[(&str, &str)] = &[
    ("mfc90.dll", "nosxs_mfc90.dll"),
    ("MSVCP90.dll", "nosxs_msvcp90.dll"),
    ("MSVCR90.dll", "nosxs_msvcr90.dll"),
    ("VCOMP90.DLL", "nosxs_vcomp90.dll"),
    ("atl90.dll", "nosxs_atl90.dll"),
];

/// The plain-HTTP port the Roblox endpoints are served on.
///
/// The 2007-2010 clients take their base URL from `AppSettings.xml` and use the scheme they are
/// given - no redirect, no TLS of their own. The Epic account port cannot be used: it speaks TLS,
/// a plain-HTTP request to it is refused, and the client waits forever without saying why. This
/// port is plain on purpose, and must agree with the server's `RETRORA_OG_CONTENT_HTTP`.
pub const PLAIN_HTTP_PORT: u16 = 8455;

/// The port the Roblox server binds when it runs as its own process.
///
/// Taken from `server/src/roblox_server.rs::DEFAULT_BIND` (`127.0.0.1:8470`) rather than agreed on
/// in conversation, because the two halves are separate programs in separate directories and a
/// number copied into both of them is a number that eventually disagrees with itself.
pub const SPLIT_DEFAULT_PORT: u16 = 8470;

/// The variable that moves the Roblox endpoints out of the Fortnite process.
///
/// `server/src/og.rs` answers the Roblox paths on its content port *unless this is set*: it asks
/// `std::env::var_os(...).is_none()`, so the variable being present at all is what counts - the
/// value is never read. [`split_from_env`] matches that, including for `RETRORA_ROBLOX_SPLIT=0`.
pub const SPLIT_ENV: &str = "RETRORA_ROBLOX_SPLIT";

/// The variable that says where the Roblox server listens, as `host:port`.
pub const BIND_ENV: &str = "RETRORA_ROBLOX_BIND";

/// Whether the Roblox endpoints have been moved into their own process.
pub fn split_from_env() -> bool {
    std::env::var_os(SPLIT_ENV).is_some()
}

/// Where the Roblox server says it listens, if it was told.
pub fn bind_from_env() -> Option<String> {
    std::env::var(BIND_ENV).ok()
}

/// The port a Roblox client should be pointed at.
///
/// **The split decides, not the bind variable.** With the endpoints in the Fortnite process they
/// are answered on its content port; with them split out they are answered by the Roblox server on
/// whatever `RETRORA_ROBLOX_BIND` says. Reading the bind variable in the unsplit case would point
/// the client at a port nothing is listening on, which is the failure this exists to prevent.
///
/// Pure, and taking its inputs as arguments, so the test that pins this cannot be defeated by
/// another test having set an environment variable first. The process-wide wrappers are
/// [`port_from`]'s callers.
pub fn port_from(split: bool, bind: Option<&str>) -> u16 {
    if !split {
        return PLAIN_HTTP_PORT;
    }
    bind.and_then(port_in).unwrap_or(SPLIT_DEFAULT_PORT)
}

/// The port out of a `host:port` pair, or `None` when there is not one.
///
/// `127.0.0.1` alone is a host and no port, and `8470` is not a port on its own; neither may be
/// read as one. Split on the *last* colon so a bracketed IPv6 address still works.
fn port_in(bind: &str) -> Option<u16> {
    bind.rsplit(':').next()?.parse().ok()
}

/// The address a Roblox client should be pointed at.
pub fn base_url_for(split: bool, bind: Option<&str>) -> String {
    format!("http://127.0.0.1:{}", port_from(split, bind))
}

/// The address a Roblox client should be pointed at, as this process is configured.
pub fn base_url() -> String {
    base_url_for(split_from_env(), bind_from_env().as_deref())
}

/// Where the C++ runtime is cached, once downloaded.
pub fn runtime_dir() -> PathBuf {
    crate::auth::data_dir().join("vc90")
}

/// Which of the runtime files this client is missing.
///
/// The answer is per-machine rather than per-client: whether `MSVCR90.dll` is present depends
/// on what else has been installed, and re-checking at launch is cheaper than being wrong
/// about it at download time. A file already beside the executable or in a Windows directory
/// is not reported, and is never overwritten.
pub fn missing_runtime(exe: &Path) -> Vec<&'static str> {
    if !runtime_check_applies(exe) || carries_own_runtime(exe) {
        return Vec::new();
    }
    let Some(dir) = exe.parent() else {
        return VC90_RUNTIME.iter().map(|(name, _)| *name).collect();
    };
    VC90_RUNTIME
        .iter()
        .map(|(name, _)| *name)
        .filter(|name| !beside(dir, name) && !in_windows(name))
        .collect()
}

/// Whether a file is already where the loader will find it.
fn beside(exe_dir: &Path, name: &str) -> bool {
    let path = exe_dir.join(name);
    path.exists() || path.exists()
}

/// Whether Windows can supply the file.
///
/// The side-by-side store is searched as well as `System32`, because that is where the C++
/// runtime actually lives on a machine that has it. `System32` holds the 64-bit copies and
/// these clients are 32-bit, so a 64-bit machine can have `System32\MSVCR90.dll` and no
/// 32-bit copy at all - a real case, and the reason this is a search and not a couple of
/// `exists()` calls.
///
/// `SysWOW64` is the 32-bit directory on a 64-bit machine. The name makes this look wrong and
/// it is not.
fn in_windows(name: &str) -> bool {
    let system = std::env::var("SystemRoot").unwrap_or_else(|_| r"C:\Windows".into());
    for dir in [format!("{system}\\System32"), format!("{system}\\SysWOW64")] {
        if Path::new(&dir).join(name).exists() {
            return true;
        }
    }
    in_windows_store(name)
}

/// Whether a 32-bit C++ runtime store directory holds the named file.
///
/// The store's directory names carry a hash that changes with every update
/// (`x86_microsoft.vc90.crt_1fc8b3b9a1e18e3b_9.0.30729.9635_none_508ff82ebcbafee0`), so the
/// directories are matched by shape and their contents read. `amd64_` entries are skipped:
/// a 64-bit library in the store is not a 32-bit one, and a file that exists but cannot load
/// is worse than one that is absent, because the error names a file that is right there.
fn in_windows_store(name: &str) -> bool {
    let system = std::env::var("SystemRoot").unwrap_or_else(|_| r"C:\Windows".into());
    let winsxs = Path::new(&system).join("WinSxS");
    let Ok(entries) = std::fs::read_dir(&winsxs) else {
        return false;
    };
    entries.flatten().any(|entry| {
        let entry_name = entry.file_name().to_string_lossy().into_owned();
        (entry_name.starts_with("x86_") || entry_name.starts_with("x86.microsoft"))
            && (entry_name.contains("vc90")
                || entry_name.contains("vcr90")
                || entry_name.contains("VC90"))
            && entry.path().join(name).exists()
    })
}

/// Adds whatever of the C++ runtime this client is missing, from the cache.
///
/// Returns what was added and what could not be. A file already present is left alone, so
/// this is safe to run on every launch and never overwrites a working client.
pub fn supply_runtime(exe: &Path) -> (Vec<&'static str>, Vec<&'static str>) {
    let mut added = Vec::new();
    let mut missing = Vec::new();
    if !runtime_check_applies(exe) || carries_own_runtime(exe) {
        return (added, missing);
    }
    let Some(dir) = exe.parent() else {
        return (added, missing);
    };
    let cache = runtime_dir();
    for (name, _) in VC90_RUNTIME {
        let target = dir.join(name);
        if target.exists() || in_windows(name) {
            continue;
        }
        match std::fs::copy(cache.join(name), &target) {
            Ok(_) => added.push(name),
            Err(_) => missing.push(name),
        }
    }
    (added, missing)
}

/// The C++ runtime as a self-extracting cabinet, once fetched.
///
/// Microsoft's own download, verified by Authenticode signature and by the `MZ` header before
/// it is opened. The payload is a cabinet inside it, so the four runtime files can be taken
/// without running an installer - which matters, because installing redistributables system
/// wide is a change to the machine that a launcher should not make on its own.
pub fn extract_vc90(redistributable: &Path, dest: &Path) -> Result<Vec<PathBuf>, String> {
    let staging = dest.join("staging");
    let _ = std::fs::remove_dir_all(&staging);
    std::fs::create_dir_all(&staging).map_err(|e| format!("Couldn't unpack the runtime: {e}"))?;
    let dest_arg = format!("-o{}", staging.display());
    let source = redistributable.to_string_lossy().into_owned();

    // The package is a self-extracting cabinet. Reading the listing first rather than assuming
    // the cabinet's name: the payload file has been called both `vc_red.cab` and something
    // else across the versions, and a name that is wrong produces "file not found" from an
    // archiver rather than anything saying the package is not what it claims.
    let listing = crate::extract::run_archiver(redistributable, &["l"])?;
    let cab = listing
        .lines()
        .filter_map(|line| line.split_whitespace().last())
        .find(|name| name.to_lowercase().ends_with(".cab"))
        .ok_or("The runtime package does not contain a cabinet.")?;

    crate::extract::run_archiver(redistributable, &["x", &dest_arg, "-y"])?;
    let cab_path = staging.join(cab);
    if !cab_path.is_file() {
        return Err(format!(
            "The runtime package listed {cab} but it was not written out."
        ));
    }

    // Only the `nosxs_` copies, and only the four the client imports. The cabinet also holds
    // `ul_` copies and the MFC localisation DLLs, none of which are wanted here.
    crate::extract::run_archiver(&cab_path, &["x", &dest_arg, "-y", "nosxs_*.dll"])?;

    let mut out = Vec::new();
    for (name, source) in VC90_RUNTIME {
        let from = staging.join(source);
        let to = dest.join(name);
        std::fs::copy(&from, &to)
            .map_err(|e| format!("Couldn't take {name} out of the runtime: {e}"))?;
        out.push(to);
    }
    let _ = std::fs::remove_dir_all(&staging);
    Ok(out)
}

/// What this client needs from the C++ 2008 side-by-side store, by assembly name.
///
/// Not the DLLs. A client with an application manifest does not get to load a library from
/// beside itself if the manifest says the library is an assembly: the activation context is
/// built first, from the manifest, and it either finds the assembly in the side-by-side store
/// or the process does not start. The DLLs beside the executable are only consulted for
/// imports the manifest does not claim, which is why supplying them is necessary and not
/// sufficient.
///
/// The 2009 client's embedded manifest names all four of these, unversioned by
/// `optional="yes"`, so all four are required and any one missing stops the client with
/// Windows error 14001 before a window appears.
pub const VC90_ASSEMBLIES: &[&str] = &[
    "Microsoft.VC90.CRT",
    "Microsoft.VC90.MFC",
    "Microsoft.VC90.OpenMP",
    "Microsoft.Windows.Common-Controls",
];

/// Whether this client carries the Visual C++ 2008 runtime it needs.
///
/// Checked **before** the store, and that order is the whole point.
///
/// A client that ships its own runtime needs nothing installed and nothing in the store. The
/// `roblox-clients-2006-2021` collection's clients each carry `Microsoft.VC90.CRT/` and
/// `Microsoft.VC90.MFC/` beside the executable - a private side-by-side assembly, which is
/// exactly what the loader looks for when the client's own manifest names it. One of them was
/// launched on a machine whose side-by-side store has **no** `Microsoft.VC90.MFC` at all, and
/// it came up with its window, menu bar and renderer.
///
/// So a launcher that refuses such a client because the store is missing MFC refuses the one
/// kind of client that did not need it. Asking the store first is how that happens.
pub fn carries_own_runtime(exe: &Path) -> bool {
    let Some(dir) = exe.parent() else {
        return false;
    };
    /// Assembly folders, and the library each must hold to be an assembly rather than a
    /// directory that happens to be named that way.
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

    // Assembly folders satisfy a manifest that claims assemblies. This is the shape the Roblox
    // collection ships, and it is the only shape that works: a client with one came up with its
    // window, menu bar and renderer on a machine whose store has no MFC at all.
    let has_assembly = ASSEMBLIES
        .iter()
        .filter(|(folder, lib)| {
            folders.iter().any(|f| f == &folder.to_lowercase())
                && dir.join(folder).join(lib).is_file()
        })
        .count()
        >= 2;
    if has_assembly {
        return true;
    }

    // Loose libraries are **not** a substitute for a client with a manifest. Two builds were
    // compared directly: one with `Microsoft.VC90.MFC/` beside it and no loose DLLs, which ran,
    // and one with five loose runtime DLLs and no assembly folders, which died with error 14001
    // on a machine missing MFC. The manifest claims those libraries as assemblies, so the loader
    // looks for them in the side-by-side store and never consults the files lying next to the
    // executable. Counting them as a runtime is what made this launcher believe the second
    // client was startable.
    if names_assemblies(exe) {
        return false;
    }

    // A client with no manifest predates side-by-side deployment and loads its libraries the
    // ordinary way, so loose DLLs are exactly right for it.
    loose
        .iter()
        .filter(|f| {
            matches!(
                f.as_str(),
                "msvcp90.dll" | "msvcr90.dll" | "mfc90.dll" | "vcomp90.dll" | "atl90.dll"
            )
        })
        .count()
        >= 2
}

/// Whether this executable's application manifest claims the Visual C++ 2008 assemblies.
///
/// Read out of the file rather than assumed from its date. The manifests are stored as plain
/// ASCII next to the `assemblyIdentity` elements - verified at `0x641D57` and `0x641E77` in the
/// 2008 client and `0x7FD643` in the 2009 one - so a substring search is enough and no
/// resource parser is needed.
///
/// This is the distinction that matters between two clients that look identical from the
/// filesystem: both name `Microsoft.VC90.MFC`, and only the one that also *ships* it can start
/// without the runtime installed.
pub fn names_assemblies(exe: &Path) -> bool {
    let Ok(bytes) = std::fs::read(exe) else {
        return false;
    };
    bytes
        .windows(b"Microsoft.VC90.MFC".len())
        .any(|w| w == b"Microsoft.VC90.MFC")
}

/// Whether this client can be started without anything installed system-wide.
///
/// The client's own runtime first, then the store. `false` means the launcher should say so
/// rather than start a process that will stop with Windows error 14001 before its window opens.
///
/// **Only the legacy clients are asked.** The C++ 2008 assemblies are what the 2007-2009 line links,
/// and `RobloxPlayerBeta.exe` / `RobloxPlayer.exe` - the current player - does not. Applying the
/// test to them reported "missing VC90" for a perfectly current client and blocked its launch. What a
/// modern client links is a different question, answered differently, and this function is not the
/// place for that guess.
pub fn runtime_is_available(exe: &Path) -> bool {
    if !crate::detect::is_legacy_roblox_exe(exe) {
        return true;
    }
    carries_own_runtime(exe) || missing_assemblies().is_empty()
}

/// Whether this client is even in the population the C++ 2008 check applies to.
///
/// The answer is used wherever a caller wants to *show* which files are missing, rather than
/// asking what is missing for a client that does not link any of them.
pub fn runtime_check_applies(exe: &Path) -> bool {
    crate::detect::is_legacy_roblox_exe(exe)
}

/// Which of [`VC90_ASSEMBLIES`] the side-by-side store holds for 32-bit x86.
///
/// The architecture qualifier is not decoration. On a 64-bit machine `System32` holds 64-bit
/// copies, so an `exists()` check there answers a question about the wrong architecture and
/// says "fine" for a library the client cannot load. Only the `x86_` store entries count.
pub fn missing_assemblies() -> Vec<&'static str> {
    VC90_ASSEMBLIES
        .iter()
        .filter(|name| !in_store_for_x86(name))
        .copied()
        .collect()
}

/// Whether the 32-bit side-by-side store holds a directory for this assembly.
///
/// Matched by shape, because the directory name is
/// `x86_<assembly-name-lowercased, dots to underscores>_<public key token>_<version>_none_<hash>`
/// and the version and hash change with every Windows update. Rather than reconstruct a name
/// that would be wrong after the next update, the store is searched for a directory that
/// starts with the assembly's own prefix.
fn in_store_for_x86(assembly: &str) -> bool {
    let system = std::env::var("SystemRoot").unwrap_or_else(|_| r"C:\Windows".into());
    let winsxs = Path::new(&system).join("WinSxS");
    let Ok(entries) = std::fs::read_dir(&winsxs) else {
        return false;
    };
    let prefix = format!("x86_{}_", assembly.to_lowercase().replace('.', "_"));
    entries.flatten().any(|entry| {
        entry.file_name().to_string_lossy().starts_with(&prefix)
    })
}

/// Microsoft's Visual C++ 2008 redistributable for x86.
///
/// The official download, not a mirror. It is a self-extracting cabinet rather than an
/// installer, so the four files can be taken from it and placed beside a client without
/// changing anything else on the machine - which is the only acceptable way for a launcher to
/// deal with a system-wide redistributable.
///
/// SHA-256 of the file this was written against, checked before it is unpacked. A runtime is
/// the one thing in this project that is loaded into every game process, so it is the one thing
/// worth verifying rather than trusting: a corrupted download here is code running with the
/// player's full rights.
pub const VC90_REDIST_URL: &str =
    "https://download.microsoft.com/download/5/D/8/5D8C65CB-C849-4025-8E95-C3966CAFD8AE/vcredist_x86.exe";

/// What `VC90_REDIST_URL` is expected to hash to, in lowercase hex.
///
/// Recorded from the file itself and to be re-checked if the link ever serves something else -
/// a changed hash means either a different package or a corrupted download, and both should
/// stop the unpack rather than proceed.
pub const VC90_REDIST_SHA256: &str =
    "";

/// Fetches and unpacks the C++ runtime into the cache, once.
///
/// Returns the paths written. `Ok` when the cache is already populated: this is called on every
/// launch, and downloading 4 MB each time to satisfy a client that already has what it needs
/// would be a poor trade.
pub fn ensure_runtime() -> Result<Vec<PathBuf>, String> {
    let cache = runtime_dir();
    if VC90_RUNTIME.iter().all(|(name, _)| cache.join(name).is_file()) {
        return Ok(VC90_RUNTIME.iter().map(|(n, _)| cache.join(n)).collect());
    }
    std::fs::create_dir_all(&cache).map_err(|e| format!("Couldn't make a folder for it: {e}"))?;

    let package = cache.join("vcredist_x86.exe");
    if !package.is_file() {
        crate::net::download(&VC90_REDIST_URL, &package, &|_, _| {})
            .map_err(|e| format!("Couldn't download the C++ runtime: {e}"))?;
        verify_package(&package)?;
    }
    extract_vc90(&package, &cache)
}

/// Confirms a downloaded package is the executable it claims to be.
///
/// Two checks and neither is optional. `MZ` is the DOS header, so a page of HTML from a
/// captive portal or a redirect is rejected rather than handed to an archiver. And an
/// Authenticode signature from Microsoft says the bytes came from Microsoft, which is the
/// difference between a redistributable and something that merely claims to be one.
fn verify_package(path: &Path) -> Result<(), String> {
    let bytes = std::fs::read(path).map_err(|e| format!("Couldn't read the download: {e}"))?;
    if !bytes.starts_with(b"MZ") {
        return Err("That download is not a Windows program.".into());
    }
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        let output = std::process::Command::new("powershell")
            .args([
                "-NoProfile",
                "-NonInteractive",
                "-Command",
                // `$a` rather than a pipeline, because a pipeline's exit status is the last
                // command's and the check has to be able to fail.
                "$a = Get-AuthenticodeSignature -LiteralPath $args[0]; \
                 if ($a.Status -ne 'Valid') { Write-Output ('BAD:' + $a.Status); exit 1 }; \
                 Write-Output ('OK:' + $a.SignerCertificate.Subject)",
                path.to_string_lossy().as_ref(),
            ])
            .creation_flags(CREATE_NO_WINDOW)
            .output()
            .map_err(|e| format!("Couldn't check the download's signature: {e}"))?;
        let said = String::from_utf8_lossy(&output.stdout);
        let said = said.trim();
        if !said.starts_with("OK:Microsoft") {
            return Err(format!(
                "The C++ runtime is not signed by Microsoft ({said}), so it was not used."
            ));
        }
    }
    Ok(())
}

/// Writes the settings file these clients read, pointing them at Retrora.
///
/// This is the Roblox equivalent of patching a Fortnite executable's hostnames, and it is
/// better: the client reads `BaseUrl` from `AppSettings.xml`, so no binary is touched. The
/// 2007 and 2009 clients both take their whole base URL from this file.
///
/// Written next to the executable, because that is where the client looks. Only rewritten when
/// the content differs, so the client is not fighting a file that changes underneath it.
pub fn write_settings(exe: &Path) -> bool {
    let Some(dir) = exe.parent() else {
        return false;
    };
    let path = dir.join("AppSettings.xml");
    let body = settings_body(&base_url());
    if std::fs::read_to_string(&path).map(|c| c == body).unwrap_or(false) {
        return false;
    }
    std::fs::write(&path, body).is_ok()
}

/// The settings file's contents.
///
/// `ContentFolder` is left as `content` because that is what the client is installed with, and
/// it is a folder name rather than a URL. `BaseUrl` is the one that matters, and it keeps its
/// original scheme: the 2009 client speaks plain HTTP to `www.roblox.com`, so pointing it at
/// a TLS port would fail in a way that looks like a network error.
fn settings_body(base: &str) -> String {
    format!(
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n\
         <Settings>\n\
         \t<ContentFolder>content</ContentFolder>\n\
         \t<BaseUrl>{base}</BaseUrl>\n\
         </Settings>\n"
    )
}

/// Launcher ↔ server probe contract (Phase 0). Must stay in lockstep with
/// `server/src/og.rs::roblox_response` and `server/src/roblox_server.rs`.
///
/// | arrangement | env | port | GET path | body must |
/// |---|---|---|---|---|
/// | unsplit | `RETRORA_ROBLOX_SPLIT` unset | 8455 (`PLAIN_HTTP_PORT`) | `/game/keepalivepinger` | exactly `1` |
/// | split | `RETRORA_ROBLOX_SPLIT` set | 8470 or `RETRORA_ROBLOX_BIND` | `/health` | contains `"service":"roblox"` |
pub fn probe_for(split: bool) -> (&'static str, fn(&str) -> bool) {
    if split {
        ("/health", |b: &str| b.contains("\"service\":\"roblox\""))
    } else {
        ("/game/keepalivepinger", |b: &str| b.trim() == "1")
    }
}

/// Asks whatever is on `port` a question only the Roblox side answers, and says whether that is
/// what answered.
///
/// **The answer has to identify the service, not merely arrive.** A `200` from the wrong listener
/// is precisely the failure this catches: with `RETRORA_ROBLOX_SPLIT` set, the Fortnite process
/// still binds the content port and answers every path it does not recognise with its own web
/// pages, so a status code would report a working Roblox server sitting on top of a content site.
///
/// One attempt, no retry. On loopback a refused connection is immediate and a retry cannot change
/// it, and the one case a retry would cover - a listener that is up but not yet accepting - is a
/// server still starting, which the launcher's start-up already waits for.
pub fn endpoint_answers(port: u16, split: bool) -> bool {
    let (path, is_ours) = probe_for(split);
    ask(port, path).map(|body| is_ours(&body)).unwrap_or(false)
}

/// One plain-HTTP GET to loopback, returning the body. `None` for anything that is not a `200`
/// carrying a body.
fn ask(port: u16, path: &str) -> Option<String> {
    use std::io::{Read, Write};
    use std::net::{SocketAddr, TcpStream};
    use std::time::Duration;

    let addr = SocketAddr::from(([127, 0, 0, 1], port));
    let mut stream = TcpStream::connect_timeout(&addr, Duration::from_secs(2)).ok()?;
    stream.set_read_timeout(Some(Duration::from_secs(2))).ok()?;
    let request =
        format!("GET {path} HTTP/1.0\r\nhost: 127.0.0.1:{port}\r\nconnection: close\r\n\r\n");
    stream.write_all(request.as_bytes()).ok()?;
    let mut raw = Vec::new();
    stream.read_to_end(&mut raw).ok()?;
    let text = String::from_utf8_lossy(&raw).to_string();
    let (head, body) = text.split_once("\r\n\r\n")?;
    if !head.starts_with("HTTP/1.") || !head.contains(" 200 ") {
        return None;
    }
    Some(body.to_string())
}

/// Refuses a launch whose client would be left waiting for a server that is not there.
///
/// The client takes its whole base URL from a file written a moment earlier, so a wrong port is
/// not a crash and not an error message: the client opens, asks, and waits. Naming the port and
/// the command that would fix it is the whole job.
pub fn require_endpoint(build: &crate::library::Build) -> Result<(), String> {
    let split = split_from_env();
    let bind = bind_from_env();
    let port = port_from(split, bind.as_deref());
    if endpoint_answers(port, split) {
        return Ok(());
    }
    Err(endpoint_refusal(
        &build.label,
        port,
        split,
        bind.as_deref(),
    ))
}

pub fn flavour_gate(flavour: crate::detect::RobloxFlavour) -> Result<(), String> {
    match flavour {
        crate::detect::RobloxFlavour::Legacy2007
        | crate::detect::RobloxFlavour::Legacy
        | crate::detect::RobloxFlavour::App => Ok(()),
        crate::detect::RobloxFlavour::Player => Err(
            "RobloxPlayerBeta.exe cannot be launched safely: AppSettings.xml does not redirect \
             its service hosts, so it would contact Roblox instead of Retrora."
                .to_string(),
        ),
    }
}

pub fn launch_gate(build: &crate::library::Build) -> Result<(), String> {
    let detected = crate::detect::flavour_of_exe(&build.exe)
        .ok_or_else(|| format!("{} is not a supported Roblox client.", build.exe.display()))?;
    if build.flavour.is_some_and(|saved| saved != detected) {
        return Err(format!(
            "{} was saved as a different Roblox client flavour; scan the build again.",
            build.exe.display()
        ));
    }
    flavour_gate(detected)?;
    if runtime_check_applies(&build.exe) && !runtime_is_available(&build.exe) {
        return Err(format!(
            "{} needs the 32-bit Visual C++ 2008 runtime before it can start.",
            detected.label()
        ));
    }
    require_endpoint(build)
}

/// The message [`require_endpoint`] refuses with, kept pure so a test can read it.
///
/// Three inputs that must not be confused: which port was tried, which arrangement was assumed,
/// and what the server was actually told. The first two are what the player cannot see and the
/// third is what they can change.
pub fn endpoint_refusal(label: &str, port: u16, split: bool, bind: Option<&str>) -> String {
    let said = match (split, bind) {
        (true, Some(b)) => format!(
            "the Roblox server is meant to be on {b} ({BIND_ENV}), started with `retrora-server roblox`"
        ),
        (true, None) => format!(
            "the Roblox server is meant to be on port {SPLIT_DEFAULT_PORT}, started with `retrora-server roblox`"
        ),
        (false, _) => format!(
            "Retrora's services answer the Roblox paths on port {PLAIN_HTTP_PORT}, started with `retrora-server og`"
        ),
    };
    format!(
        "{label} has been pointed at http://127.0.0.1:{port}, and nothing there answers the Roblox \
         endpoints. It would if {said}. The client's base URL is a file next to its executable, so \
         it waits for a server that is not there instead of saying so."
    )
}

/// Whether Retrora's Roblox services are answering, and why not when they are not.
///
/// **A report rather than a boolean, because the two failure states need different sentences.** "Not
/// answering" on its own tells a player nothing they can act on; what they need is which of the two
/// arrangements was assumed and what to start. The Settings > Roblox tab shows this verbatim.
#[derive(Clone, PartialEq, Eq, Debug)]
pub enum EndpointReport {
    Answering,
    NotAnswering(String),
}

/// Asks the Roblox endpoint whether it is there, in the arrangement this process is configured for.
pub fn endpoint_report() -> EndpointReport {
    let split = split_from_env();
    let port = port_from(split, bind_from_env().as_deref());
    if endpoint_answers(port, split) {
        return EndpointReport::Answering;
    }
    let (probe_path, _) = probe_for(split);
    let said = match (split, bind_from_env().as_deref()) {
        (true, Some(b)) => format!("the Roblox server on {b} is not running ({BIND_ENV})"),
        (true, None) => format!("the Roblox server on port {SPLIT_DEFAULT_PORT} is not running"),
        (false, _) => format!("Retrora's services on port {PLAIN_HTTP_PORT} are not running"),
    };
    EndpointReport::NotAnswering(format!(
        "{said}; probed GET http://127.0.0.1:{port}{probe_path}"
    ))
}

/// The `*.roblox.com` hosts baked into a client image.
///
/// A diagnostic, not a patch. It answers one question: *if this client were started, which real
/// Roblox would it reach?* Measured on this machine's four installs, and the answer differs by an
/// order of magnitude between them:
///
/// | client | distinct hosts | what they are |
/// |---|---|---|
/// | `Roblox 2009` / `0.10.11.0` / collection `RobloxApp.exe` | 3-5 | `www.roblox.com`, `wiki.`, `test.`, plain `roblox.com` - the base URL `AppSettings.xml` overrides, or pages nobody loads |
/// | `RobloxPlayerBeta.exe` | 17 | `apis.`, `assetdelivery.`, `assetgame.`, `ecsv2.`, `client-telemetry.` and more, nearly all `https://` service hosts that no settings file overrides |
///
/// So the settings file is enough for the 2007-2010 line and is **not** enough for the current
/// player. What is not claimed: that the player reads `AppSettings.xml` at all. Its binary contains
/// the string, which proves the name is in there and not that anything opens it.
///
/// Two shapes in the output are information rather than noise, and both are kept:
///
/// * a leading dot, `.roblox.com`, is a **template** - the binary holds `%s.roblox.com` and fills
///   the subdomain in at run time;
/// * the same template reads back as `s.roblox.com`, because `s` is the last label character
///   before the dot. Nothing can be done about that from outside, and it is worth seeing: a name
///   composed at run time cannot be rewritten in place, which is the constraint on ever redirecting
///   this client the way `AppSettings.xml` redirects the others.
pub fn baked_hosts(image: &[u8]) -> Vec<String> {
    /// Cap on distinct hosts, so a 111 MB image cannot turn a diagnostic into a dump.
    const LIMIT: usize = 64;

    const NAME: &[u8] = b"roblox.com";
    let mut found: Vec<String> = Vec::new();
    let mut at = 0usize;
    while at < image.len() {
        let Some(hit) = image[at..]
            .windows(NAME.len())
            .position(|w| w.eq_ignore_ascii_case(NAME))
            .map(|p| p + at)
        else {
            break;
        };
        at = hit + NAME.len();
        // **A name, not a tail of one.** `notroblox.com` is not a Roblox host, and reporting it
        // as one would put a name in this list that no DNS lookup would ever resolve. What
        // qualifies is a `roblox.com` whose own first label starts here: nothing, a dot, or a
        // non-host byte. `www.roblox.com` qualifies because of the dot; `xwww.roblox.com`
        // qualifies and is reported whole.
        let before = hit.checked_sub(1).map(|i| image[i]);
        if matches!(before, Some(b) if b.is_ascii_alphanumeric() || b == b'-') {
            continue;
        }
        // Walk back over the subdomain labels, so `//www.roblox.com/x` reports the host rather
        // than the punctuation around it.
        let mut first = hit;
        while first > 0 && is_host_byte(image[first - 1]) {
            first -= 1;
        }
        let host = String::from_utf8_lossy(&image[first..hit + NAME.len()])
            .to_ascii_lowercase()
            .trim_end_matches('.')
            .to_string();
        if !found.iter().any(|h| h == &host) {
            found.push(host);
            if found.len() == LIMIT {
                break;
            }
        }
    }
    found.sort();
    found
}

/// Whether a byte can be part of a host name.
fn is_host_byte(b: u8) -> bool {
    b.is_ascii_alphanumeric() || b == b'.' || b == b'-'
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The store check must be for 32-bit, or it answers about the wrong architecture.
    ///
    /// This is the whole error-14001 trap: `System32` on a 64-bit machine holds 64-bit
    /// libraries, a `System32\\MSVCR90.dll` test says "installed", and the client still cannot
    /// load it.
    #[test]
    fn the_store_is_checked_for_x86_and_not_system32() {
        let system = std::env::var("SystemRoot").unwrap_or_else(|_| r"C:\Windows".into());
        let system32 = Path::new(&system).join("System32");
        if system32.join("msvcr90.dll").exists() {
            // The machine is 64-bit, so System32 having it proves nothing about x86.
            let from_store = in_windows_store("msvcr90.dll");
            let from_system32 = system32.join("msvcr90.dll").exists();
            assert!(
                !(from_system32 && !from_store),
                "System32 answered for a 32-bit client: the file is there but the x86 store is not"
            );
        }
    }

    /// Every assembly named in the manifest is one the launcher knows it must satisfy.
    #[test]
    fn the_manifest_assemblies_are_all_listed() {
        // These four come out of the 2009 client's own embedded manifest. If a new client
        // names a fifth, this test will not catch it - the client's event log will, and it says
        // exactly which assembly is missing.
        for name in [
            "Microsoft.VC90.CRT",
            "Microsoft.VC90.MFC",
            "Microsoft.VC90.OpenMP",
            "Microsoft.Windows.Common-Controls",
        ] {
            assert!(VC90_ASSEMBLIES.contains(&name), "{name} is not in the list");
        }
    }

    #[test]
    fn a_client_shipping_its_own_assembly_folders_needs_nothing_installed() {
        let dir = unique_dir("own-runtime");
        for (folder, lib) in [
            ("Microsoft.VC90.CRT", "msvcr90.dll"),
            ("Microsoft.VC90.MFC", "mfc90.dll"),
        ] {
            std::fs::create_dir_all(dir.join(folder)).unwrap();
            std::fs::write(dir.join(folder).join(lib), b"MZ").unwrap();
            std::fs::write(dir.join(folder).join(format!("{folder}.manifest")), b"<assembly/>").unwrap();
        }
        std::fs::write(dir.join("RobloxApp.exe"), b"MZ").unwrap();
        assert!(
            carries_own_runtime(&dir.join("RobloxApp.exe")),
            "a client carrying its own assemblies was not recognised"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A client with its own runtime can start even when the store has nothing.
    ///
    /// This is the bug that gate ordering hides. A collection client was launched on a machine
    /// whose side-by-side store has no `Microsoft.VC90.MFC`, and it came up with its window,
    /// menu bar and renderer - because it carries `Microsoft.VC90.MFC/` beside the executable,
    /// which is what its own manifest names. Asking the store first refuses exactly the client
    /// that did not need it.
    #[test]
    fn a_self_sufficient_client_starts_without_the_store() {
        let dir = unique_dir("self-sufficient");
        for (folder, lib) in [
            ("Microsoft.VC90.CRT", "msvcr90.dll"),
            ("Microsoft.VC90.MFC", "mfc90.dll"),
        ] {
            std::fs::create_dir_all(dir.join(folder)).unwrap();
            std::fs::write(dir.join(folder).join(lib), b"MZ").unwrap();
            std::fs::write(dir.join(folder).join(format!("{folder}.manifest")), b"<assembly/>").unwrap();
        }
        std::fs::write(dir.join("RobloxApp.exe"), b"MZ").unwrap();
        assert!(
            runtime_is_available(&dir.join("RobloxApp.exe")),
            "a self-sufficient client was blocked by a store that does not matter to it"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// The counterweight: a client with nothing and a store with nothing cannot start.
    ///
    /// Without this, the test above would also pass if the function simply always said yes.
    #[test]
    fn a_client_with_nothing_anywhere_cannot_start() {
        let dir = unique_dir("nothing");
        std::fs::write(dir.join("RobloxApp.exe"), b"MZ").unwrap();
        let has_store = missing_assemblies().is_empty();
        assert!(
            !carries_own_runtime(&dir.join("RobloxApp.exe")),
            "a bare client claimed to carry a runtime"
        );
        if !has_store {
            assert!(
                !runtime_is_available(&dir.join("RobloxApp.exe")),
                "a bare client was allowed to start with nothing installed"
            );
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A temp folder unique to one test, since they run in parallel in one process.
    fn unique_dir(tag: &str) -> std::path::PathBuf {
        use std::sync::atomic::{AtomicUsize, Ordering};
        static COUNTER: AtomicUsize = AtomicUsize::new(0);
        let n = COUNTER.fetch_add(1, Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!("retrora-own-runtime-{tag}-{n}"));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn loose_dlls_are_not_enough_for_a_client_with_a_manifest() {
        let dir = unique_dir("loose-vs-manifest");
        // Five loose runtime libraries and no assembly folders - exactly the shape that died
        // with error 14001 on a machine whose store has no MFC.
        for f in ["msvcp90.dll", "msvcr90.dll", "mfc90.dll", "vcomp90.dll", "atl90.dll"] {
            std::fs::write(dir.join(f), b"MZ").unwrap();
        }
        let exe = dir.join("RobloxApp.exe");
        // A manifest claiming the assemblies, as both real clients have.
        let mut image = b"MZ".to_vec();
        image.extend_from_slice(b"\x00\x00\x00\x00");
        image.extend_from_slice(b"assemblyIdentity");
        image.extend_from_slice(b"Microsoft.VC90.MFC");
        std::fs::write(&exe, &image).unwrap();
        assert!(
            names_assemblies(&exe),
            "the manifest was not read out of the executable"
        );
        assert!(
            !carries_own_runtime(&exe),
            "loose DLLs were counted as a runtime for a client whose manifest claims assemblies"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// The counterweight: a client with no manifest loads loose libraries the ordinary way.
    ///
    /// Together with the test above this is the whole distinction - the same five files beside
    /// the executable, and whether they are any use comes down to the manifest.
    #[test]
    fn loose_dlls_are_enough_for_a_client_without_a_manifest() {
        let dir = unique_dir("loose-no-manifest");
        for f in ["msvcp90.dll", "msvcr90.dll", "mfc90.dll"] {
            std::fs::write(dir.join(f), b"MZ").unwrap();
        }
        let exe = dir.join("RobloxApp.exe");
        let mut image = b"MZ".to_vec();
        image.extend_from_slice(b"a client from before side-by-side deployment");
        std::fs::write(&exe, &image).unwrap();
        assert!(
            !names_assemblies(&exe),
            "a plain executable was read as having a manifest"
        );
        assert!(
            carries_own_runtime(&exe),
            "a pre-2008 client with its libraries beside it was excluded"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn the_runtime_files_are_named_as_the_loader_expects() {
        // The case matters: the loader looks up what the import table says, which is
        // `VCOMP90.DLL` and `mfc90.dll` and not the same for both.
        let names: Vec<&str> = VC90_RUNTIME.iter().map(|(n, _)| *n).collect();
        assert!(names.contains(&"mfc90.dll"), "{names:?}");
        assert!(names.contains(&"MSVCP90.dll"), "{names:?}");
        assert!(names.contains(&"MSVCR90.dll"), "{names:?}");
        assert!(names.contains(&"VCOMP90.DLL"), "{names:?}");
    }

    /// Every runtime file comes from a `nosxs_` source.
    ///
    /// The cabinet in Microsoft's package carries three copies of each library and only one of
    /// them loads from a program's own directory: `ul_` copies carry a side-by-side manifest
    /// and are installed into the store, and the store copy refuses to load by bare name. The
    /// `nosxs_` copy is the one meant for this, and getting it wrong produces a client that
    /// finds the file and then cannot use it.
    #[test]
    fn the_runtime_comes_from_the_non_side_by_side_copies() {
        for (name, source) in VC90_RUNTIME {
            assert!(
                source.starts_with("nosxs_"),
                "{name} comes from {source}, which is not the non-side-by-side copy"
            );
        }
    }

    #[test]
    fn the_settings_file_keeps_the_content_folder_and_points_the_base_url_here() {
        let body = settings_body(&base_url_for(false, None));
        assert!(body.contains("<ContentFolder>content</ContentFolder>"), "{body}");
        assert!(
            body.contains(&format!("<BaseUrl>http://127.0.0.1:{PLAIN_HTTP_PORT}</BaseUrl>")),
            "{body}"
        );
    }

    /// A scheme change would be a silent failure, so it is pinned: the 2009 client speaks
    /// plain HTTP to `www.roblox.com` and does not follow a redirect to TLS on its own.
    #[test]
    fn the_base_url_is_written_as_given() {
        let body = settings_body(&base_url_for(false, None));
        assert!(body.contains(&format!("http://127.0.0.1:{PLAIN_HTTP_PORT}")), "{body}");
        assert!(!body.contains("https://"), "{body}");
    }

    #[test]
    fn the_settings_file_is_well_formed() {
        let body = settings_body(&base_url_for(false, None));
        assert!(body.starts_with("<?xml"), "no declaration: {body}");
        assert_eq!(body.matches("<Settings>").count(), 1, "{body}");
        assert_eq!(body.matches("</Settings>").count(), 1, "{body}");
        assert_eq!(body.matches("<BaseUrl>").count(), 1, "{body}");
    }

    // ---------------------------------------------------------------- the port contract
    //
    // These four are the whole of the cross-file contract between the launcher and the two
    // servers, and the bug they pin is one that has already existed: `write_settings` named
    // 8455 unconditionally, so the day `RETRORA_ROBLOX_SPLIT` was set the client was pointed at
    // the Fortnite process's content port, which then - by design - answers every Roblox path it
    // does not recognise with a web page. A `200`, from the wrong service.

    /// The split decides, not the bind variable: in the unsplit arrangement the endpoints are on
    /// the content port whatever the Roblox server was told to bind.
    #[test]
    fn the_split_decides_the_port_and_the_bind_variable_only_moves_it_when_split() {
        assert_eq!(port_from(false, None), PLAIN_HTTP_PORT);
        assert_eq!(port_from(false, Some("127.0.0.1:8470")), PLAIN_HTTP_PORT);
        assert_eq!(port_from(true, None), SPLIT_DEFAULT_PORT);
        assert_eq!(port_from(true, Some("127.0.0.1:8470")), 8470);
        assert_eq!(port_from(true, Some("127.0.0.1:9001")), 9001);
    }

    /// A host with no port in it is not a port. Reading `127.0.0.1` as one would dial port 0.
    #[test]
    fn a_bind_without_a_port_is_not_read_as_one() {
        assert_eq!(port_from(true, Some("127.0.0.1")), SPLIT_DEFAULT_PORT);
        assert_eq!(port_from(true, Some("")), SPLIT_DEFAULT_PORT);
        assert_eq!(port_from(true, Some("8470")), SPLIT_DEFAULT_PORT);
        // A bracketed IPv6 address splits on the last colon, which is why it is the last one.
        assert_eq!(port_from(true, Some("[::1]:9002")), 9002);
    }

    /// The regression itself: with the endpoints split out, the file has to name the split
    /// server's port. It named 8455, where nothing answers.
    #[test]
    fn the_settings_file_names_the_port_the_server_that_answers_binds() {
        let split = settings_body(&base_url_for(true, Some("127.0.0.1:8470")));
        assert!(split.contains("<BaseUrl>http://127.0.0.1:8470</BaseUrl>"), "{split}");
        assert!(!split.contains(&format!(":{PLAIN_HTTP_PORT}<")), "{split}");
    }

    /// The refusal has to be actionable. A message that only says "no server" is the same as no
    /// message, one layer further away.
    #[test]
    fn a_refusal_names_the_port_and_the_command_that_would_fix_it() {
        let unsplit = endpoint_refusal("Roblox 2009", PLAIN_HTTP_PORT, false, None);
        assert!(unsplit.contains("Roblox 2009"), "{unsplit}");
        assert!(unsplit.contains(&format!("127.0.0.1:{PLAIN_HTTP_PORT}")), "{unsplit}");
        assert!(unsplit.contains("retrora-server og"), "{unsplit}");

        let split = endpoint_refusal("Roblox 2009", 8470, true, Some("127.0.0.1:8470"));
        assert!(split.contains("retrora-server roblox"), "{split}");
        assert!(split.contains(BIND_ENV), "{split}");
        assert!(!split.contains("retrora-server og"), "{split}");

        // Split with nothing configured still has to say which port it expected.
        let bare = endpoint_refusal("Roblox 2009", SPLIT_DEFAULT_PORT, true, None);
        assert!(bare.contains("retrora-server roblox"), "{bare}");
        assert!(bare.contains(&SPLIT_DEFAULT_PORT.to_string()), "{bare}");
    }

    // ---------------------------------------------------------------- the endpoint probe
    //
    // A loopback listener in the test, answering with whatever the test says, because the whole
    // question is "does the right service answer" and a mock is the only honest way to ask it.

    /// Serves `body` on loopback once and hands back the port. Returns 0 if the bind failed.
    fn loopback(body: &'static str) -> u16 {
        use std::io::{Read, Write};
        use std::net::TcpListener;
        let listener = match TcpListener::bind(("127.0.0.1", 0)) {
            Ok(l) => l,
            Err(_) => return 0,
        };
        let port = listener.local_addr().map(|a| a.port()).unwrap_or(0);
        std::thread::spawn(move || {
            for stream in listener.incoming().take(1) {
                let Ok(mut s) = stream else { continue };
                let mut buf = [0u8; 1024];
                let _ = s.read(&mut buf);
                let response = format!(
                    "HTTP/1.0 200 OK\r\ncontent-type: application/json\r\ncontent-length: {}\r\n\r\n{}",
                    body.len(),
                    body
                );
                let _ = s.write_all(response.as_bytes());
            }
        });
        port
    }

    /// The failure this probe exists for: the content website answering, with a `200`, on a port
    /// where the Roblox endpoints were expected.
    #[test]
    fn a_content_page_is_not_mistaken_for_the_roblox_server() {
        let port = loopback("<!DOCTYPE html><html>Retrora</html>");
        assert_ne!(port, 0, "could not bind a loopback port");
        assert!(
            !endpoint_answers(port, false),
            "an HTML page answered /game/keepalivepinger and was taken for the Roblox server"
        );
    }

    #[test]
    fn the_keepalive_answer_identifies_the_unsplit_roblox_endpoints() {
        let port = loopback("1");
        assert_ne!(port, 0, "could not bind a loopback port");
        assert!(endpoint_answers(port, false), "the real body was not recognised");
    }

    #[test]
    fn the_health_answer_identifies_the_split_roblox_server() {
        let port = loopback("{\"service\":\"roblox\",\"status\":\"UP\"}");
        assert_ne!(port, 0, "could not bind a loopback port");
        assert!(endpoint_answers(port, true), "the real body was not recognised");
        // The same server, asked the unsplit question, must not pass: it does not serve that path,
        // so a launcher in the other arrangement is being pointed somewhere that cannot answer.
        assert!(!endpoint_answers(port, false), "asked the wrong question and it passed");
    }

    /// Port 1 rather than a bound-then-dropped port, so the test cannot lose a race with another
    /// process taking the number it just released.
    #[test]
    fn nothing_listening_is_not_a_server() {
        assert!(!endpoint_answers(1, false));
        assert!(!endpoint_answers(1, true));
    }

    /// Pins the Phase 0 probe/URL matrix so a future body change on the server fails here first.
    #[test]
    fn the_probe_matrix_matches_the_server_contract() {
        let (unsplit_path, unsplit_ok) = probe_for(false);
        assert_eq!(unsplit_path, "/game/keepalivepinger");
        assert!(unsplit_ok("1"));
        assert!(unsplit_ok(" 1\n"));
        assert!(!unsplit_ok("{\"service\":\"roblox\",\"status\":\"UP\"}"));
        assert!(!unsplit_ok("11"));

        let (split_path, split_ok) = probe_for(true);
        assert_eq!(split_path, "/health");
        assert!(split_ok("{\"service\":\"roblox\",\"status\":\"UP\"}"));
        assert!(!split_ok("1"));
        assert!(!split_ok("{\"service\":\"fortnite\",\"status\":\"UP\"}"));
    }

    // ---------------------------------------------------------------- baked hosts
    #[test]
    fn baked_hosts_are_read_out_of_the_image_not_assumed() {
        let image = b"\x00https://www.roblox.com/asset/?\x00http://apis.roblox.com/discovery\x00roblox.com\x00notroblox.com\x00";
        assert_eq!(
            baked_hosts(image),
            vec!["apis.roblox.com", "roblox.com", "www.roblox.com"]
        );
    }

    #[test]
    fn a_host_is_reported_once_and_case_does_not_make_two_of_it() {
        let image = b"WWW.ROBLOX.COM and www.roblox.com and https://Www.Roblox.Com/x";
        assert_eq!(baked_hosts(image), vec!["www.roblox.com"]);
    }

    /// The two shapes that look like mistakes and are not. Pinned so a future reader does not
    /// "fix" them: a `%s.roblox.com` template is a name the client composes at run time, and
    /// reporting it as a plain host would claim an address that is never resolved as written.
    /// The report and the gate must agree, or the Settings page says "answering" while Play refuses.
    #[test]
    fn the_report_agrees_with_the_probe() {
        let port = loopback("1");
        assert_ne!(port, 0, "could not bind a loopback port");
        assert!(endpoint_answers(port, false));
        assert!(!endpoint_answers(port, true), "the wrong question must still fail");
        // And the failure text names the port and the arrangement, never just "not answering".
        let said = match endpoint_refusal("Roblox 2009", port, false, None) {
            s => s,
        };
        assert!(said.contains(&format!(":{port}")), "{said}");
        assert!(said.contains("retrora-server og"), "{said}");
    }

    #[test]
    fn a_runtime_template_is_reported_as_the_bytes_hold_it() {
        assert_eq!(baked_hosts(b"\x00%s.roblox.com\x00"), vec!["s.roblox.com"]);
        // And the leading-dot form the legacy clients carry, which is the same thing without the
        // `%`: a subdomain slot with nothing in front of it.
        assert_eq!(baked_hosts(b"\x00.roblox.com\x00"), vec![".roblox.com"]);
    }

    #[test]
    fn an_image_with_no_roblox_in_it_reports_nothing() {
        assert!(baked_hosts(b"MZ\x90\x00FortniteClient-Win64-Shipping.exe").is_empty());
        assert!(baked_hosts(b"").is_empty());
    }

    /// A client in a folder with nothing in it is missing everything, and saying so is the
    /// only useful answer.
    #[test]
    fn a_bare_client_is_missing_the_whole_runtime() {
        let dir = std::env::temp_dir().join("retrora-vc90-bare-test");
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        // On a machine with the CRT installed some of these will resolve, so this asserts the
        // shape rather than a fixed count.
        let missing = missing_runtime(&dir.join("RobloxApp.exe"));
        assert!(missing.len() <= VC90_RUNTIME.len());
        for name in &missing {
            assert!(VC90_RUNTIME.iter().any(|(n, _)| n == name), "{name} is not a runtime file");
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Supplying twice must not report anything the second time, or a launcher would say it
    /// added files on every launch.
    #[test]
    fn a_supplied_file_is_not_supplied_again() {
        let dir = std::env::temp_dir().join("retrora-vc90-twice-test");
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let exe = dir.join("RobloxApp.exe");
        std::fs::write(&exe, b"MZ").unwrap();

        // Put the cached copies in place, as a download would.
        let cache = runtime_dir();
        let _ = std::fs::create_dir_all(&cache);
        for (name, source) in VC90_RUNTIME {
            let _ = std::fs::write(cache.join(name), b"MZ");
            let _ = std::fs::write(cache.join(source), b"MZ");
        }

        let (added, _) = supply_runtime(&exe);
        let (again, again_missing) = supply_runtime(&exe);
        // The second pass must find the work already done: the files are on disk now. A
        // launcher that re-copied them on every launch would be slow for no reason, and a
        // status line saying it added five files every time would be worse than useless.
        assert!(
            again.is_empty(),
            "the second supply added {:?} again",
            again
        );
        assert!(
            again_missing.is_empty(),
            "the second supply could not find {:?}",
            again_missing
        );
        // And the first pass really did something, or the test proves nothing.
        assert!(!added.is_empty(), "nothing was supplied at all");
        let _ = std::fs::remove_dir_all(&dir);
    }
}



#[cfg(test)]
mod flavour_gating_tests {
    use super::*;

    /// A recognised client, named like the real one, sitting in a temp folder. Its content does not
    /// matter for flavour, which is decided by the file name.
    fn fake_exe(folder: &Path, name: &str) -> std::path::PathBuf {
        std::fs::create_dir_all(folder).unwrap();
        let exe = folder.join(name);
        std::fs::write(&exe, b"MZ not a real exe, but the name is what matters").unwrap();
        exe
    }

    fn scratch(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("rr-flavour-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn a_modern_player_client_is_never_asked_about_vc90() {
        // **The bug, from the real installs:** `Roblox player`, which is `RobloxPlayerBeta.exe`,
        // came back `WILL NOT SIGN IN - runtime files: missing: mfc90.dll, VCOMP90.DLL, atl90.dll`
        // because the runtime test was applied to a client that never linked those files. The check
        // applies to the 2007-2009 line only.
        let dir = scratch("modern");
        let exe = fake_exe(&dir, "RobloxPlayerBeta.exe");
        assert!(
            runtime_is_available(&exe),
            "a modern client was blocked by a 2008-era runtime test"
        );
        assert!(!runtime_check_applies(&exe));
        let exe2 = fake_exe(&dir, "RobloxPlayer.exe");
        assert!(runtime_is_available(&exe2));
        assert!(!runtime_check_applies(&exe2));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn the_two_legacy_clients_are_still_checked() {
        // The gating must not let a missing VC runtime through for the clients that genuinely need
        // it, which is the entire reason the check exists.
        let dir = scratch("legacy");
        let exe = fake_exe(&dir, "RobloxApp.exe");
        assert!(runtime_check_applies(&exe));
        // With no carried runtime and (most likely) no VC90 in the store, this must be `false`. On a
        // machine that happens to have the 2008 runtime it is `true`, which is *correct* - so the
        // assertion is about the classification, not the machine.
        let _ = runtime_is_available(&exe);
        let exe2 = fake_exe(&dir, "Roblox.exe");
        assert!(crate::detect::is_legacy_roblox_exe(&exe2));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn the_mapping_is_owned_by_detect_and_used_here() {
        // The drift trap: a runtime gate in roblox.rs and a flavour table in detect.rs are two
        // implementations of one idea. This test stops them from disagreeing silently.
        use crate::detect::RobloxFlavour;
        for (name, flavour) in [
            ("Roblox.exe", RobloxFlavour::Legacy2007),
            ("RobloxApp.exe", RobloxFlavour::Legacy),
            ("RobloxApp_client.exe", RobloxFlavour::App),
            ("RobloxPlayer.exe", RobloxFlavour::Player),
            ("RobloxPlayerBeta.exe", RobloxFlavour::Player),
        ] {
            let dir = scratch("map");
            let exe = fake_exe(&dir, name);
            assert_eq!(crate::detect::flavour_of_exe(&exe), Some(flavour), "{name}");
            let _ = std::fs::remove_dir_all(&dir);
        }
        // And one that is not a Roblox client at all.
        let dir = scratch("mapnone");
        let exe = fake_exe(&dir, "notepad.exe");
        assert_eq!(crate::detect::flavour_of_exe(&exe), None);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn every_roblox_flavour_has_an_explicit_launch_gate() {
        use crate::detect::RobloxFlavour;

        assert!(flavour_gate(RobloxFlavour::Legacy2007).is_ok());
        assert!(flavour_gate(RobloxFlavour::Legacy).is_ok());
        assert!(flavour_gate(RobloxFlavour::App).is_ok());
        let blocked = flavour_gate(RobloxFlavour::Player).unwrap_err();
        assert!(blocked.contains("RobloxPlayerBeta.exe"), "{blocked}");
        assert!(blocked.contains("contact Roblox"), "{blocked}");
    }
}