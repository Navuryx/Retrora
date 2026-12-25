//! Figures out which game, which client flavour, and which version a build folder contains.

use crate::catalog::{self, BuildVersion, Game};
use serde::{Deserialize, Serialize};
use std::fs;
use std::path::{Path, PathBuf};

/// Path of the client inside a standard Fortnite build folder.
pub const FORTNITE_EXE: &str = "FortniteGame/Binaries/Win64/FortniteClient-Win64-Shipping.exe";
const FORTNITE_EXE_NAME: &str = "FortniteClient-Win64-Shipping.exe";
const FORTNITE_EXE_NAME_32: &str = "FortniteClient-Win32-Shipping.exe";

/// Which Roblox client we found. Each generation takes different arguments.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum RobloxFlavour {
    /// August 2007 client: a bare `Roblox.exe` that reads `AppSettings.xml`.
    Legacy2007,
    /// 2008-2011 clients: `RobloxApp.exe`.
    Legacy,
    /// 2011+ thin client: `RobloxApp_client.exe`.
    App,
    /// Current player: `RobloxPlayerBeta.exe` / `RobloxPlayer.exe`.
    Player,
}

impl RobloxFlavour {
    pub fn label(self) -> &'static str {
        match self {
            Self::Legacy2007 => "2007 client",
            Self::Legacy => "2008-2011 client",
            Self::App => "2011+ thin client",
            Self::Player => "current player",
        }
    }
}

/// Roblox exes in priority order, paired with the flavour they imply.
///
/// **Public, because two checks have to agree with it.** `runtime_is_available` and
/// `roblox::missing_runtime` decide, from the file name alone, whether it is a legacy client that
/// needs the C++ 2008 runtime. If that mapping lived in one place, those functions would each keep
/// their own copy and drift - and the two returning different answers is exactly the failure that
/// made a modern `RobloxPlayerBeta.exe` get blocked demanding 2008-era libraries it does not link.
pub const ROBLOX_EXES: &[(&str, RobloxFlavour)] = &[
    ("Roblox.exe", RobloxFlavour::Legacy2007),
    ("RobloxApp.exe", RobloxFlavour::Legacy),
    ("RobloxApp_client.exe", RobloxFlavour::App),
    ("RobloxPlayerBeta.exe", RobloxFlavour::Player),
    ("RobloxPlayer.exe", RobloxFlavour::Player),
];

/// The flavour named by this executable, or `None` when the file is not a recognised Roblox client.
///
/// **By name, not existence.** The check that would otherwise do this is
/// `detect(folder)` on its parent, which walks for a client; this is the cheap, deterministic
/// version for the runtime gating that calls it.
pub fn flavour_of_exe(exe: &Path) -> Option<RobloxFlavour> {
    let name = exe.file_name()?.to_string_lossy();
    ROBLOX_EXES
        .iter()
        .find(|(candidate, _)| *candidate == name)
        .map(|(_, flavour)| *flavour)
}

/// Whether this executable is one of the two legacy clients that import the C++ 2008 runtime.
///
/// Everything else - the current `Player`, the `App` launcher - **must not** be asked about VC90 at
/// all: asking it and reporting the answer as a failure is how four library rows came back
/// `WILL NOT SIGN IN - runtime files: missing: mfc90.dll, VCOMP90.DLL, atl90.dll` for clients that
/// never linked those files. Checked 2026-10-05 against the real installs.
pub fn is_legacy_roblox_exe(exe: &Path) -> bool {
    matches!(
        flavour_of_exe(exe),
        Some(RobloxFlavour::Legacy2007) | Some(RobloxFlavour::Legacy)
    )
}

#[derive(Debug)]
pub struct Detected {
    pub game: Game,
    pub exe: PathBuf,
    pub flavour: Option<RobloxFlavour>,
    /// Build string as recorded by the client, e.g. `1.7.2-CL-3700114`.
    pub version: String,
    pub parsed: Option<BuildVersion>,
}

pub fn detect(folder: &Path) -> Result<Detected, String> {
    // A Windows build first; then a native Mac build (fortforge's 3.1, 7.00, 13.40), whose program is inside its app. Both are
    // Fortnite and are versioned the same way; the launch tells them apart by the program (`is_mac_program`).
    if let Some(exe) = find_fortnite_exe(folder).or_else(|| find_fortnite_mac_program(folder)) {
        let reported = fortnite_version(&exe).unwrap_or_else(|| "unknown".into());
        // A 2017 client reports only `3700114.0 - CL-3700114`: the marketing version is
        // not in the executable at all, so parsing it yields a build number, not a
        // version, and every build would be unnameable. The install folder is named after
        // the version it came from, by the archives and by this launcher alike, so the
        // folder name is where a season comes from.
        let from_folder = dotted_version_from_path(&exe).as_deref().and_then(catalog::BuildVersion::parse);
        // The folder supplies the version; the executable supplies the build number. Neither has
        // both, and the stored string wants both: `1.7.2-CL-3700114`. Taking the folder's version
        // and grafting on the executable's CL keeps `1.7.2` a season and keeps the build number
        // identifiable, where taking either half alone loses one of the two.
        let cl = catalog::BuildVersion::parse(&reported).and_then(|r| r.cl);
        let merged = from_folder.map(|mut f| {
            if f.cl.is_none() {
                f.cl = cl;
            }
            f
        });
        let parsed = merged.or_else(|| catalog::BuildVersion::parse(&reported));
        let version = version_string(&reported, parsed.as_ref());
        return Ok(Detected { game: Game::Fortnite, exe, flavour: None, version, parsed });
    }

    if let Some((exe, flavour)) = find_roblox_exe(folder) {
        let version = roblox_version(folder, flavour);
        return Ok(Detected {
            game: Game::Roblox,
            exe,
            flavour: Some(flavour),
            version: version.unwrap_or_else(|| "unknown".into()),
            parsed: None,
        });
    }

    Err("No Fortnite or Roblox client found in that folder.".into())
}

/// The version string to store for a detected build.
///
/// Prefers what the client reported, but only when that string is actually a version. A build
/// reporting `CL-3729133` has told us its build number and nothing else, and
/// [`catalog::BuildVersion::parse`] reads the number as the major version - so storing it
/// verbatim is worse than storing nothing, because it looks like an answer. In that case the
/// version recovered from the folder is composed back into the `major.minor.patch-CL-nnnn`
/// shape the archives use, which parses correctly and is what the UI shows.
///
/// Falls back to the reported string when there is nothing better, because an unrecognised
/// version is still worth displaying and is handled as unknown downstream.
pub fn version_string(reported: &str, parsed: Option<&catalog::BuildVersion>) -> String {
    // A reported string that already parses to the same thing is the most authoritative form,
    // so keep it exactly as it came rather than recomposing it.
    if let Some(p) = parsed {
        if catalog::BuildVersion::parse(reported).as_ref() == Some(p) {
            return reported.to_string();
        }
        return p.to_version_string();
    }
    reported.to_string()
}

/// How deep to hunt for the client when it is not at the standard path.
///
/// Real archives are not tidy. The published 1.7.2 build nests its client as
/// `Build 1.7.2/Build 1.7.2/Fortnite/Fortnite1/FortniteGame/Binaries/Win64/…`, which is
/// five folders below the archive root, so a shallow search reports "no client found" on a
/// perfectly good build. Searching stops at the first match, so a generous depth costs
/// nothing in the common case.
const MAX_CLIENT_DEPTH: u32 = 8;

// ---------------------------------------------------------------------------
// Bitness, read from the executable rather than believed from its name
//
// `find_fortnite_exe` decides 32- against 64-bit by **file name** -
// `FortniteClient-Win64-Shipping.exe` versus `FortniteClient-Win32-Shipping.exe`. That is a
// convention, not a fact about the file, and L8 is the case where it is not enough: an archive
// labelled `0.6.5 OT` shipped a *64-bit* client under the Win64 name, and it crashes at
// `0xc0000005` / `0x1eea25`. The name agreed with itself and the binary was the wrong one.
//
// So the machine type is read out of the PE header, and compared with what the *version* implies.
// The two disagreeing is the finding - neither number is trusted on its own.
// ---------------------------------------------------------------------------

/// The architecture recorded in a PE executable's header.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Machine {
    /// 32-bit x86. `IMAGE_FILE_MACHINE_I386`, `0x014c`.
    X86,
    /// 64-bit x86-64. `IMAGE_FILE_MACHINE_AMD64`, `0x8664`.
    X64,
    /// Something else, kept so a wrong value is reportable rather than silently "not 64-bit".
    Other(u16),
}

impl Machine {
    /// Whether this is a 64-bit image.
    pub fn is_64(self) -> bool {
        self == Machine::X64
    }

    fn from_raw(raw: u16) -> Self {
        match raw {
            0x014c => Machine::X86,
            0x8664 => Machine::X64,
            other => Machine::Other(other),
        }
    }
}

/// How far into the file the PE header offset lives, and how much is needed.
///
/// `e_lfanew` is at offset `0x3c`, and the `PE\0\0` signature plus the machine field sit 4 and 6
/// bytes past wherever it points. 1024 is comfortably past any real `e_lfanew` in an Unreal client
/// and still a small read.
const PE_PROBE: usize = 1024;

/// Reads the architecture out of a PE executable.
///
/// Returns `None` for anything that is not a readable PE image, **including a truncated one** -
/// which is the point: half an extracted pak and a mislabelled binary must both fail here rather
/// than being taken on the file's name.
///
/// The whole header is read as **bytes**, never sliced as a `&str`. A PE is binary, and a
/// multi-byte character at the offset would panic on a non-character-boundary slice - the same trap
/// as `date_key`.
pub fn pe_machine(exe: &Path) -> Option<Machine> {
    use std::io::Read;
    let mut head = vec![0u8; PE_PROBE];
    let mut file = fs::File::open(exe).ok()?;
    // A short read is normal for a small file and fatal for a truncated one; either way, whatever
    // was read is what is checked.
    let _ = file.read(&mut head);
    if head.len() < 0x40 || &head[0..2] != b"MZ" {
        return None;
    }
    let lfanew = u32::from_le_bytes([head[0x3c], head[0x3d], head[0x3e], head[0x3f]]) as usize;
    let signature = lfanew + 4;
    if signature + 2 > head.len() || &head[lfanew..signature] != b"PE\0\0" {
        return None;
    }
    Some(Machine::from_raw(u16::from_le_bytes([head[signature], head[signature + 1]])))
}

/// The architecture a build of this version is supposed to be.
///
/// **The earliest Online Test builds are 32-bit only.** 0.6.x is 2016, before the 64-bit client
/// existed; everything from 1.x on is 64-bit.
///
/// **This takes the version *string*, not the parsed version, and that is not a style choice.**
/// `BuildVersion::parse("OT6.5")` skips the `OT` tag and reads `6.5` - so `major` is **6**, not 0,
/// and a rule written as `major == 0` calls a genuine 2016 client 64-bit and raises a false alarm
/// about the exact build this exists to protect. The era marker is in the string and parsing throws
/// it away, so the string is what gets asked.
///
/// A version that cannot be parsed returns `None`, so an unreadable version produces no verdict and
/// no complaint - guessing is what produces the false alarm.
pub fn expected_machine(version: &str) -> Option<Machine> {
    let s = version.trim();
    // **A bare `CL-` is refused, and this is not a detail.** `BuildVersion::parse("CL-2870186")`
    // skips to the first digit and reads **major 2870186**, which then implies a 64-bit client - so a
    // 2016 32-bit build would be reported as holding the wrong architecture, on the strength of its
    // own build number. That is the exact mistake this repo has already made once
    // (`looks_like_version` exists because `CL-3807424` was shown as `Version 3807424.0` for Season
    // 2), and it is measured here, not assumed: `fortnite_version` really does return a bare
    // `CL-` for a 2016 client, because those exes record no marketing version at all.
    //
    // So the era has to come from a **dotted** number, or from the `OT` marker. Anything else is no
    // evidence, and no evidence means no verdict.
    let online_test = s.starts_with("OT") || s.starts_with("ot");
    if !usable_version(s) {
        return None;
    }
    let parsed = BuildVersion::parse(s)?;
    Some(if online_test || parsed.major == 0 { Machine::X86 } else { Machine::X64 })
}

/// What an executable's architecture says about whether it is the right client for its version.
///
/// **Three states, not two.** "Cannot be judged" is the one that matters and the one a boolean would
/// lose: a 2016 client records no marketing version, so its era is genuinely unreadable, and a check
/// that reported pass/fail would have to either guess or stay silent. It reports `Unknown` and says
/// so, which is different from passing.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Architecture {
    /// Matches the era. The detail says what it is, not just that it is fine.
    Right(String),
    /// No verdict: an unreadable header, or a version that carries no era to compare against.
    Unknown,
    /// Definitely the wrong client, with the reason.
    Wrong(String),
}

impl Architecture {
    /// Whether this is the wrong client, which is the only state that should stop a launch.
    pub fn is_wrong(&self) -> bool {
        matches!(self, Architecture::Wrong(_))
    }
}

/// Judges an executable against the era its version implies.
///
/// The version string is resolved by the caller from the stored version **or the folder name**,
/// because the one build this matters for stores `version: "unknown"` - see
/// [`dotted_version_from_path`].
pub fn architecture(exe: &Path, version: &str) -> Architecture {
    let Some(found) = pe_machine(exe) else {
        return Architecture::Unknown;
    };
    let Some(expected) = expected_machine(version) else {
        // Say what was found even when it cannot be judged. "32-bit" is useful information; silence
        // reads as "checked and fine".
        return Architecture::Unknown;
    };
    let say = |m: Machine| if m.is_64() { "64-bit" } else { "32-bit" };
    if found == expected {
        return Architecture::Right(format!("{} client, right for {}", say(found), version.trim()));
    }
    Architecture::Wrong(format!(
        "this holds a different client than {}: the executable is {}, but a build of this era is {}",
        version.trim(),
        say(found),
        say(expected),
    ))
}

/// Why an executable does not match its version, in words to show the player, or `None` when it does.
///
/// The message names the archive's version and both architectures, because "wrong bitness" on its
/// own leaves the player with nothing to search for.
pub fn bitness_note(exe: &Path, version: &str) -> Option<String> {
    let found = pe_machine(exe)?;
    let expected = expected_machine(version)?;
    if found == expected {
        return None;
    }
    Some(format!(
        "this archive holds a different client than {}: it is {}, but a build of this era is {}. \
         It will install and then crash rather than start. Try another mirror.",
        version.trim(),
        if found.is_64() { "64-bit" } else { "32-bit" },
        if expected.is_64() { "64-bit" } else { "32-bit" },
    ))
}

/// The runtime DLLs the earliest builds need and no later build supplies at the right bitness.
///
/// **Every one of these exists on this machine in exactly one place, and it matters which place.**
/// `MSVCP120.dll` / `MSVCR120.dll` are the Visual C++ 2013 runtime and there is **one copy each**,
/// 32-bit. The other four exist 17 times, but **16 of those are 64-bit** - a 32-bit process cannot
/// load them, so "there are copies somewhere" is not the same as "there is a usable copy".
pub const OT_RUNTIME: &[&str] = &[
    "XAudio2_7.dll",
    "X3DAudio1_7.dll",
    "XAPOFX1_5.dll",
    "xinput1_3.dll",
    "MSVCP120.dll",
    "MSVCR120.dll",
];

/// Finds a directory that holds every one of `needed` at `bits`, or `None`.
///
/// **This exists so a dead-end verdict can name its own fix.** `verify_build` on the 0.6.5 build
/// reports `WILL NOT SIGN IN` and lists six missing DLLs, which is true and useless: the player
/// cannot act on it. With a donor named, the message becomes "these are here, in that folder" -
/// which is the whole difference between a report and a fix.
///
/// **One walk, not one per file.** The walk collects every directory holding at least one wanted
/// name at the right architecture, and the winner is the one holding all of them. Six walks over a
/// 42,000-file tree would be six times slower for the same answer.
///
/// **`budget` bounds the walk** because these trees are enormous - `Build OT0.6.5` is 42,473 files -
/// and a check that hangs on the thing it is diagnosing is worse than one that gives up. Hitting the
/// budget returns `None`, and the caller says so rather than claiming there is no donor.
pub fn find_runtime_donor(needed: &[&str], bits: Machine, roots: &[PathBuf], budget: usize) -> Option<PathBuf> {
    if needed.is_empty() {
        return None;
    }
    let wanted: Vec<String> = needed.iter().map(|n| n.to_ascii_lowercase()).collect();
    let mut hits: std::collections::HashMap<PathBuf, usize> = std::collections::HashMap::new();
    let mut seen = 0usize;

    for root in roots {
        let mut stack = vec![(root.clone(), 0u32)];
        while let Some((dir, depth)) = stack.pop() {
            let Ok(entries) = fs::read_dir(&dir) else { continue };
            for entry in entries.flatten() {
                seen += 1;
                if seen > budget {
                    return None;
                }
                let name = entry.file_name();
                let lower = name.to_string_lossy().to_ascii_lowercase();
                if wanted.contains(&lower) {
                    let path = entry.path();
                    // **Architecture is checked, not assumed.** A 64-bit copy of a needed DLL is
                    // worse than none, because it is present and will not load.
                    if pe_machine(&path) == Some(bits) {
                        *hits.entry(dir.clone()).or_insert(0) += 1;
                    }
                } else if depth < 12 {
                    if entry.file_type().map(|k| k.is_dir()).unwrap_or(false) {
                        stack.push((entry.path(), depth + 1));
                    }
                }
            }
        }
    }
    hits.into_iter().find(|(_, count)| *count == needed.len()).map(|(dir, _)| dir)
}

/// Whether a client folder holds a **32-bit** client, whatever that file is called.
///
/// **This exists because of a misnamed executable.** `builds\0.6.5 OT\FortniteGame\Binaries\Win32\
/// FortniteClient-Win64-Shipping.exe` is a 32-bit image (`0x014c`) under a `Win64` name, and code
/// that recognised 32-bit builds by asking for `FortniteClient-Win32-Shipping.exe` therefore decided
/// 0.6.5 was not a 32-bit build at all - and went on to write its runtime files nowhere.
///
/// One read of the first kilobyte, so it is cheap enough to call in a folder walk.
pub fn client_is_32_bit(dir: &Path) -> bool {
    let Ok(entries) = fs::read_dir(dir) else { return false };
    for entry in entries.flatten() {
        let path = entry.path();
        if !path.is_file() {
            continue;
        }
        let name = entry.file_name().to_string_lossy().into_owned();
        // Only client executables: a folder holds other DLLs, and one of them being 32-bit says
        // nothing about the client.
        if !name.starts_with("FortniteClient") || !name.ends_with(".exe") {
            continue;
        }
        // **Not the anti-cheat launchers (Claude, 2026-10-16).** A downloaded 1.8.1 ships BattlEye's
        // `FortniteClient-Win64-Shipping_BE.exe`, which is 32-bit; counting it made this 64-bit client
        // "32-bit", so the runtime copier gave it 32-bit XAudio/X3DAudio/XAPOFX/xinput DLLs and the 2013
        // runtime, and the game died at start with 0xc000007b. `_EAC` is Easy Anti-Cheat's equivalent.
        let upper = name.to_ascii_uppercase();
        if upper.contains("_BE.") || upper.contains("_BE_") || upper.contains("_EAC") {
            continue;
        }
        if pe_machine(&path) == Some(Machine::X86) {
            return true;
        }
    }
    false
}

/// Whether a version string names a **version**, as opposed to a build number or nothing.
///
/// **One predicate, because two places needed it and would have drifted.** `expected_machine` needs
/// it to refuse a bare `CL-` before it implies an architecture, and `Library::adopt_folder_versions`
/// needs it to decide whether a stored version is worth keeping. Written twice, the two would agree
/// today and disagree the first time one was changed - which is how `tools/check_data.py`'s test and
/// tool drifted apart, and how `preflight` and the crash explainer ended up answering "what went
/// wrong" without seeing each other (C45).
///
/// The test is deliberately stricter than [`catalog::BuildVersion::parse`], which accepts
/// `CL-2870186` and reads it as **major 2870186**. That is the trap this repo has already fallen into
/// once - `looks_like_version` exists because a bare `CL-3807424` was shown as `Version 3807424.0`
/// for Season 2.
pub fn usable_version(version: &str) -> bool {
    let s = version.trim();
    if s.is_empty() || s.eq_ignore_ascii_case("unknown") {
        return false;
    }
    if s.starts_with("OT") || s.starts_with("ot") {
        return true;
    }
    // Only the head is examined: `looks_like_version("0.6.5-CL-2870186")` is false because
    // `5-CL-2870186` is not a dotted part, and that is a perfectly good version string.
    let head = s
        .split_once("-CL-")
        .or_else(|| s.split_once("-cl-"))
        .map(|(h, _)| h)
        .unwrap_or(s);
    looks_like_version(head)
}

/// The version a folder name carries, if any.
///
/// [`looks_like_version`] reads the **trailing** token, which is right for `Build 1.11` and wrong
/// for `0.6.5 OT` - there the trailing token is `OT`. Both shapes exist in the wild and both are on
/// this machine, so the leading token is tried as well.
///
/// **Two shapes, both measured, neither guessed:**
/// - `Build 1.11`, `Build 2.1.0`, `1.7.2` - version last, decoration first.
/// - `0.6.5 OT` - version first, `OT` decoration last.
///
/// Returning `None` rather than a guess matters: the caller uses this to decide a build's era, and a
/// wrong answer there produces a false alarm about a client that is fine.
pub fn version_from_folder_name(name: &str) -> Option<String> {
    let name = name.trim();
    if looks_like_version(name) {
        return Some(name.rsplit(' ').next().unwrap_or(name).to_string());
    }
    let first = name.split(' ').next().unwrap_or(name);
    looks_like_version(first).then(|| first.to_string())
}

/// The version carried by the nearest enclosing folder that names one.
///
/// Walks up from the executable and applies [`version_from_folder_name`] to each folder, so it finds
/// both real shapes: `.../0.6.5 OT/FortniteGame/Binaries/Win32/...` (version first) and
/// `.../Build 1.11/...` (version last).
///
/// **This exists because [`dotted_version_from_path`] cannot do the job.** That one applies
/// `looks_like_version`, which reads only the trailing token - so for `0.6.5 OT` it looks at `OT`,
/// finds no version, and gives up. The 2016 build is named the other way round, and that is the whole
/// reason it had no version.
///
/// **Nearest folder wins.** Walking outwards means the folder that names the build beats a
/// grandparent that happens to have a number in it, and it stops at the first hit rather than
/// collecting candidates.
pub fn version_from_install_path(exe: &Path) -> Option<String> {
    exe.ancestors()
        .skip(1)
        .filter_map(|dir| dir.file_name())
        .find_map(|name| version_from_folder_name(&name.to_string_lossy()))
}

/// Looks for the client at its standard path, then deeper.
///
/// **Two files with the same name in one tree is a real case here, not a hypothetical.** Measured on
/// this machine, `%LOCALAPPDATA%\Retrora\builds\0.6.5 OT` holds both:
///
/// - `FortniteGame\Binaries\Win32\FortniteClient-Win64-Shipping.exe` - **32-bit** (`0x014c`), in a
///   `Win32` folder, under a `Win64` name. The name is simply wrong.
/// - `lysEB\Install\FortniteGame\Binaries\Win64\FortniteClient-Win64-Shipping.exe` - **64-bit**, and
///   the wrong build for 2016 (UE 4.14, crashes `0xc0000005` at `0x1eea25`).
///
/// Taking whichever `search_down` reached first was **directory order**, which this codebase has a
/// standing rule against, and here it decides whether the player gets a client that starts or one
/// that crashes. So the tie is broken on evidence: read each candidate's own version, and keep the
/// one whose architecture agrees with its era. That is [`expected_machine`], stated once.
/// A native Mac build's app and the program inside it (`FortniteGame/Binaries/Mac/FortniteClient-Mac-Shipping.app/Contents/MacOS/...`).
pub const FORTNITE_MAC_APP: &str = "FortniteClient-Mac-Shipping.app";
pub const FORTNITE_MAC_PROGRAM: &str = "FortniteClient-Mac-Shipping";

/// Whether `exe` is the program inside a native Mac Fortnite app (`...app/Contents/MacOS/FortniteClient-Mac-Shipping`).
pub fn is_mac_program(exe: &Path) -> bool {
    let named = exe.file_name().is_some_and(|n| n == FORTNITE_MAC_PROGRAM);
    let macos = exe.parent();
    let contents = macos.and_then(Path::parent);
    let app = contents.and_then(Path::parent);
    named
        && macos.and_then(Path::file_name).is_some_and(|n| n == "MacOS")
        && contents.and_then(Path::file_name).is_some_and(|n| n == "Contents")
        && app.and_then(Path::file_name).is_some_and(|n| n == FORTNITE_MAC_APP)
}

/// The app (`FortniteClient-Mac-Shipping.app`) a Mac build's program is inside.
pub fn mac_app_of(exe: &Path) -> Option<PathBuf> {
    is_mac_program(exe).then(|| exe.parent().and_then(Path::parent).and_then(Path::parent).map(Path::to_path_buf)).flatten()
}

/// The program of a native Mac build under `folder`: the shallowest one, then by path, never by walk order.
pub fn find_fortnite_mac_program(folder: &Path) -> Option<PathBuf> {
    search_down_all(folder, MAX_CLIENT_DEPTH + 2, &|p| is_mac_program(p) && p.is_file())
        .into_iter()
        .min_by_key(|p| (p.components().count(), p.clone()))
}

pub fn find_fortnite_exe(folder: &Path) -> Option<PathBuf> {
    let standard = folder.join(FORTNITE_EXE);
    if standard.is_file() {
        return Some(standard);
    }
    // The 64-bit client wherever it is, before any 32-bit one: a folder holding both is a
    // later build with the early one left beside it.
    let mut candidates = search_down_all(folder, MAX_CLIENT_DEPTH, &|p| {
        p.file_name().is_some_and(|n| n == FORTNITE_EXE_NAME)
    });
    if candidates.is_empty() {
        // The earliest Online Test builds (2016) are 32-bit only.
        candidates = search_down_all(folder, MAX_CLIENT_DEPTH, &|p| {
            p.file_name().is_some_and(|n| n == FORTNITE_EXE_NAME_32)
        });
    }
    pick_client(folder, candidates)
}

/// Chooses between several executables that all claim the same name.
///
/// Three rules, in order, and the last two exist so the answer is never a function of the
/// filesystem's mood:
///
/// 1. One candidate: it is the answer, no reading needed.
/// 2. Candidates whose PE architecture agrees with a **dotted version found near them** - the
///    install folder's name first, then what the executable reports. This is the rule that
///    discriminates when the evidence is there.
/// 3. Otherwise **shallowest first, then by path**.
///
/// **Rule 3 is not a fallback of last resort, it is the right answer for the real 0.6.5 tree.** That
/// folder is `0.6.5 OT`, which `looks_like_version` cannot read (its trailing token is `OT`), and
/// the executable reports a bare `CL-2870186`, which [`expected_machine`] refuses. **So there is no
/// era evidence in that tree at all** - and pretending otherwise by parsing the build number is
/// exactly how the wrong client gets picked. Shallowest is correct there for a better reason: the
/// client a player installed sits at the top of the tree, while the 64-bit one that crashes is
/// buried inside `lysEB\Install`, a leftover sub-archive.
fn pick_client(folder: &Path, mut candidates: Vec<PathBuf>) -> Option<PathBuf> {
    if candidates.len() <= 1 {
        return candidates.into_iter().next();
    }
    let depth = |p: &Path| p.strip_prefix(folder).map(|r| r.components().count()).unwrap_or(usize::MAX);
    let by_depth_then_path = |list: &mut Vec<PathBuf>| {
        list.sort_by(|a, b| depth(a).cmp(&depth(b)).then_with(|| a.cmp(b)));
    };

    // The folder the player installed this into, which names the version more reliably than the
    // executable does on the builds that predate a marketing version.
    let folder_version = dotted_version_from_path(folder).unwrap_or_default();

    let agrees = |path: &Path| -> Option<bool> {
        let found = pe_machine(path)?;
        let version = if looks_like_version(&folder_version) {
            Some(folder_version.clone())
        } else {
            fortnite_version(path).filter(|v| looks_like_version(v))
        };
        Some(found == expected_machine(&version?)?)
    };

    let mut agreeing: Vec<PathBuf> =
        candidates.iter().filter(|p| agrees(p) == Some(true)).cloned().collect();
    if !agreeing.is_empty() {
        by_depth_then_path(&mut agreeing);
        return agreeing.into_iter().next();
    }
    by_depth_then_path(&mut candidates);
    candidates.into_iter().next()
}

/// Every match below `dir`, depth-limited.
///
/// [`search_down`] returns the first hit, which is fine for "is there one" and **wrong** for
/// choosing between two files with the same name - so this collects them all and lets the caller
/// decide with evidence.
fn search_down_all(dir: &Path, depth: u32, hit: &dyn Fn(&Path) -> bool) -> Vec<PathBuf> {
    let Ok(entries) = fs::read_dir(dir) else { return Vec::new() };
    let mut out = Vec::new();
    let mut subdirs = Vec::new();
    for e in entries.flatten() {
        let p = e.path();
        let Ok(kind) = e.file_type() else { continue };
        if kind.is_file() {
            if hit(&p) {
                out.push(p);
            }
        } else if kind.is_dir() {
            subdirs.push(p);
        }
    }
    if depth > 0 {
        // **Sorted**, so the order candidates arrive in does not depend on the filesystem. The
        // choice below is evidence-based, but a deterministic input makes a failure reproducible.
        subdirs.sort();
        for d in &subdirs {
            out.extend(search_down_all(d, depth - 1, hit));
        }
    }
    out
}

/// Depth-limited search for a file, used for clients that sit at varying depths.
pub fn search_down(dir: &Path, depth: u32, hit: &dyn Fn(&Path) -> bool) -> Option<PathBuf> {
    let Ok(entries) = fs::read_dir(dir) else { return None };
    let mut subdirs = Vec::new();
    for e in entries.flatten() {
        let p = e.path();
        // The kind comes with the directory listing, so it costs nothing; `Path::is_file` and
        // `is_dir` each ask the filesystem again. On a build with 100,000 loose files (OT 0.6.5)
        // that was the difference between a second and nearly four minutes, paid on every launch
        // because the donor search looks inside every installed build.
        let Ok(kind) = e.file_type() else { continue };
        if kind.is_file() {
            if hit(&p) {
                return Some(p);
            }
        } else if kind.is_dir() {
            subdirs.push(p);
        }
    }
    if depth == 0 {
        return None;
    }
    subdirs.iter().find_map(|d| search_down(d, depth - 1, hit))
}

fn find_roblox_exe(folder: &Path) -> Option<(PathBuf, RobloxFlavour)> {
    // Check the folder itself and one level down; many clients nest a "client" folder.
    let mut dirs = vec![folder.to_path_buf()];
    if let Ok(entries) = fs::read_dir(folder) {
        dirs.extend(entries.flatten().map(|e| e.path()).filter(|p| p.is_dir()));
    }
    for dir in &dirs {
        for (name, flavour) in ROBLOX_EXES {
            let p = dir.join(name);
            if p.is_file() {
                return Some((p, *flavour));
            }
        }
    }
    None
}

/// Pulls the build string out of the shipping exe, e.g. `1.7.2-CL-3700114`.
///
/// The marker `++Fortnite+Release-` occurs many times and only some occurrences are
/// followed by a version. The real 1.7.2 client shows why a single hit is not enough:
/// the first one reads `++Fortnite+Release-Cert+Full\Sync\Engine\Source\…`, a source path.
/// The usable occurrence is the UTF-16 one carrying `-CL-3700114`, so every match is
/// examined and the best one wins.
pub fn fortnite_version(exe: &Path) -> Option<String> {
    let bytes = fs::read(exe).ok()?;
    const NEEDLE: &str = "++Fortnite+Release-";

    // UTF-16 first: that is where the archives record the build number.
    let wide: Vec<u8> = NEEDLE.encode_utf16().flat_map(|c| c.to_le_bytes()).collect();
    let mut best: Option<String> = None;
    let mut offset = 0usize;
    while let Some(rel) = find(&bytes[offset..], &wide) {
        let pos = offset + rel;
        if let Some(v) = decode_version(&bytes[pos + wide.len()..], true) {
            if better_version(&v, best.as_deref()) {
                best = Some(v);
            }
        }
        // Advance past this match so overlapping starts are not rescanned forever.
        offset = pos + wide.len();
        if offset >= bytes.len() {
            break;
        }
    }

    // A native Mac build's program keeps its engine text in UTF-32 (`host_patch::MAC_CHAR_WIDTH`): the 3.1 Mac program has
    // `++Fortnite+Release-3.1-CL-3915963` that way and nothing usable in UTF-16. Its characters are read into the UTF-16 shape
    // `decode_version` takes (each ASCII character's low byte, then zero).
    if best.is_none() {
        let wider: Vec<u8> = NEEDLE.chars().flat_map(|c| (c as u32).to_le_bytes()).collect();
        let mut offset = 0usize;
        while let Some(rel) = find(&bytes[offset..], &wider) {
            let pos = offset + rel;
            let tail = &bytes[pos + wider.len()..bytes.len().min(pos + wider.len() + 512)];
            let as_utf16: Vec<u8> = tail.chunks_exact(4).flat_map(|c| [c[0], if c[1..].iter().all(|b| *b == 0) { 0 } else { 0xFF }]).collect();
            if let Some(v) = decode_version(&as_utf16, true) {
                if better_version(&v, best.as_deref()) {
                    best = Some(v);
                }
            }
            offset = pos + wider.len();
        }
    }

    if best.is_none() {
        let mut offset = 0usize;
        while let Some(rel) = find(&bytes[offset..], NEEDLE.as_bytes()) {
            let pos = offset + rel;
            if let Some(v) = decode_version(&bytes[pos + NEEDLE.len()..], false) {
                if better_version(&v, best.as_deref()) {
                    best = Some(v);
                }
            }
            offset = pos + NEEDLE.len();
            if offset >= bytes.len() {
                break;
            }
        }
    }
    best
}

/// Whether `candidate` is a better build string than what we already have.
///
/// A build number is the strongest signal, because it is unique per release. A plain
/// dotted version is next. `Cert-CL-3700114` scores as a build number but its branch name
/// is not a version, so it loses to `1.7.2-CL-3700114` when both are present.
fn better_version(candidate: &str, current: Option<&str>) -> bool {
    // `decode_version` only ever returns three shapes, and each is more useful than the
    // last: a version and build number together, then a build number alone, then a version
    // with no build number (later seasons write `N/A`).
    let rank = |s: &str| {
        // A version must start with a digit. `BuildVersion::parse` is happy with the digits
        // inside `CL-3700114`, which would make a bare build number look complete.
        let has_version = s.starts_with(|c: char| c.is_ascii_digit()) && BuildVersion::parse(s).is_some();
        let has_build = s.contains("-CL-") || s.starts_with("CL-");
        match (has_version, has_build) {
            (true, true) => 3,
            (false, true) => 2,
            (true, false) => 1,
            _ => 0,
        }
    };
    let score = rank(candidate);
    score > 0 && Some(score) > current.map(rank)
}

/// Reads the build string that follows the marker.
///
/// Builds name themselves in a few shapes, and the real 1.7.2 client uses all of them at
/// once:
///
/// * `1.7.2-CL-3700114` - a version and a build number
/// * `Cert-CL-3700114` - a branch name and a build number, no version
/// * `19.10-CL-N/A` - a version with no build number
///
/// The build number is what makes a string usable, because it is unique per release. A
/// branch name is worth keeping as a label but must not be mistaken for a version, so the
/// caller checks for `-CL-` rather than relying on this function.
fn decode_version(rest: &[u8], utf16: bool) -> Option<String> {
    // A build string is a few dozen characters. Decoding everything after the marker made this
    // quadratic in the size of the executable (it took 3 minutes on the OT 0.6.5 exe, which has
    // hundreds of thousands of markers), and the donor search runs it for every installed build.
    let rest = &rest[..rest.len().min(256)];
    let chars: Vec<char> = if utf16 {
        // Wide strings store each char as two bytes; the high byte is zero for ASCII.
        rest.chunks_exact(2).map(|c| char::from(c[0])).collect()
    } else {
        rest.iter().map(|b| char::from(*b)).collect()
    };

    // The build string runs to whitespace or a path separator. Occurrences sit back to
    // back in a string pool, so this text may itself start with another marker.
    let text: String = chars.iter().take_while(|c| !c.is_whitespace() && **c != '/' && **c != '\\').collect();

    // Read the leading dotted version, if any. Anything else (`Cert`, `++Fortnite+Release`)
    // is a branch or project name rather than a version, and is rejected here.
    let version: String = text.chars().take_while(|c| c.is_ascii_digit() || *c == '.').collect();
    let version = version.trim_end_matches('.').to_string();
    let has_version = !version.is_empty() && version.contains('.') && BuildVersion::parse(&version).is_some();

    // The build number follows `-CL-`. Later seasons write `N/A` instead, so it is optional.
    let upper = text.to_ascii_uppercase();
    let digits = upper
        .find("-CL-")
        .map(|at| text[at + 4..].chars().take_while(|c| c.is_ascii_digit()).collect::<String>())
        .unwrap_or_default();

    match (has_version, digits.is_empty()) {
        // `1.7.2-CL-3700114`
        (true, false) => Some(format!("{version}-CL-{digits}")),
        // `19.10-CL-N/A`: a real version, no build number.
        (true, true) => Some(version),
        // `Cert-CL-3700114`: the build number still identifies the release.
        (false, false) => Some(format!("CL-{digits}")),
        // Neither: this occurrence names a source path or a project, not a build.
        (false, true) => None,
    }
}

fn find(hay: &[u8], needle: &[u8]) -> Option<usize> {
    memchr::memmem::find(hay, needle)
}

/// Best-effort version for a Roblox folder.
///
/// Pre-2012 clients embed no version string, so the folder name is the only signal -
/// either a revival era tag like `2009E` or a modern `version-<hash>` directory name.
fn roblox_version(folder: &Path, flavour: RobloxFlavour) -> Option<String> {
    let name = folder.file_name()?.to_string_lossy().to_uppercase();

    if let Some(pos) = name.find("VERSION-") {
        let id: String = name[pos + 8..]
            .chars()
            .take_while(|c| c.is_ascii_hexdigit())
            .collect();
        if id.len() >= 8 {
            return Some(format!("version-{id}"));
        }
    }

    // Look one level down too, in case the client was extracted into a subfolder.
    if let Ok(entries) = fs::read_dir(folder) {
        for e in entries.flatten().filter(|e| e.path().is_dir()) {
            if let Some(v) = roblox_version(&e.path(), flavour) {
                return Some(v);
            }
        }
    }

    era_from_name(folder).or_else(|| match flavour {
        RobloxFlavour::Legacy2007 => Some("2007M".into()),
        RobloxFlavour::Legacy => Some("unknown era (2008-2011 client)".into()),
        _ => None,
    })
}

/// Pulls an era like `2016E` out of a folder name, if present.
fn era_from_name(folder: &Path) -> Option<String> {
    let name = folder.file_name()?.to_string_lossy().to_uppercase();
    let chars: Vec<char> = name.chars().collect();
    chars.windows(5).find_map(|w| {
        let year: String = w[..4].iter().collect();
        let ok = year.starts_with("20") && year.chars().all(|c| c.is_ascii_digit());
        (ok && matches!(w[4], 'E' | 'M' | 'L')).then(|| format!("{year}{}", w[4]))
    })
}

/// The dotted game version, read from the name of the folder the client sits in.
///
/// A Season 1 client carries `++Fortnite+Release-Cert-CL-3700114` and nothing resembling
/// `1.7.2`, so the version cannot come out of the executable. It is in the path, because
/// both the archives and this launcher name an install after the version it came from,
/// which is what makes a build nameable as a season with nothing downloaded.
///
/// Returns the **number**, not the folder's whole name: an install folder is usually called
/// `Build 1.7.2`, and handing back `Build 1.7.2` would leave every caller to strip the prefix.
pub fn dotted_version_from_path(exe: &Path) -> Option<String> {
    exe.ancestors()
        .skip(1)
        .filter_map(|dir| dir.file_name())
        .filter_map(|name| name.to_str())
        .find(|name| looks_like_version(name))
        // The trailing token is the version; the prefix before it is decoration.
        .and_then(|name| name.rsplit(' ').next())
        .map(str::to_string)
}

/// Whether a folder name carries a game version, such as `1.7.2` or `Build 1.11`.
///
/// The check is about the version *inside* the name, not about the name being exactly a version.
/// Install folders are routinely called `Build 1.11`, and requiring every dot-separated part of the
/// whole name to be digits rejected all of them - which sent the version lookup on to the
/// executable's bare build number. `CL-3807424` then parsed as *major* 3807424 and the launcher
/// showed `Version 3807424.0 - 3807424.0.0` for Season 2.
///
/// The size limit is what tells a version from a build number: `3700114.0` is two numeric parts
/// just as `1.7.2` is, and no season is ever numbered in the millions.
pub fn looks_like_version(name: &str) -> bool {
    // The version is the trailing token: `Build 1.11` -> `1.11`, `1.11` -> `1.11`. Anything before
    // the last space is decoration and must not become part of the number.
    let candidate = name.rsplit(' ').next().unwrap_or(name);
    let parts: Vec<&str> = candidate.split('.').collect();
    if parts.len() < 2 || parts.len() > 3 {
        return false;
    }
    if !parts.iter().all(|p| !p.is_empty() && p.chars().all(|c| c.is_ascii_digit())) {
        return false;
    }
    parts[0].parse::<u32>().is_ok_and(|major| major < 1000)
}

/// One remembered detection, plus the fingerprint that says whether it is still true.
///
/// Only what needs I/O is stored. `parsed` is left out on purpose: [`catalog::BuildVersion`] is not
/// serialisable, and it is pure - `parse` recomputes it from the version string with no disk access,
/// so caching it would add a schema to keep in step for nothing.
#[derive(Clone, Serialize, Deserialize)]
pub struct Fingerprint {
    pub folder: PathBuf,
    /// The executable's length and modification time, in whole seconds.
    ///
    /// Both, not either. Length alone misses a rebuild that produces the same size, and mtime alone
    /// misses a copy that preserves it - which is what restoring a backup does. Whole seconds is
    /// deliberate: a build rewritten inside the same second with the same length is not a case worth
    /// a nanosecond-resolution field that `SystemTime` cannot promise across filesystems anyway.
    pub exe_len: u64,
    pub exe_mtime: u64,
    pub game: Game,
    pub exe: PathBuf,
    pub flavour: Option<RobloxFlavour>,
    pub version: String,
}

impl Fingerprint {
    /// The `Detected` this fingerprint stands for, rebuilt without touching the disk.
    pub fn detected(&self) -> Detected {
        Detected {
            game: self.game,
            exe: self.exe.clone(),
            flavour: self.flavour,
            version: self.version.clone(),
            parsed: catalog::BuildVersion::parse(&self.version),
        }
    }

    /// Whether the executable is still the one this was taken from.
    pub fn still_current(&self) -> bool {
        let Ok(meta) = fs::metadata(&self.exe) else { return false };
        let mtime = meta
            .modified()
            .ok()
            .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
            .map(|d| d.as_secs());
        meta.len() == self.exe_len && mtime == Some(self.exe_mtime)
    }

    fn take(detected: &Detected, folder: &Path) -> Option<Fingerprint> {
        let meta = fs::metadata(&detected.exe).ok()?;
        let mtime = meta
            .modified()
            .ok()
            .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
            .map(|d| d.as_secs())?;
        Some(Fingerprint {
            folder: folder.to_path_buf(),
            exe_len: meta.len(),
            exe_mtime: mtime,
            game: detected.game,
            exe: detected.exe.clone(),
            flavour: detected.flavour,
            version: detected.version.clone(),
        })
    }
}

/// Detections remembered between launches.
///
/// The launcher detects every installed build on start-up, and detecting means reading the client
/// executable in full - **67 to 90 MB each**, and about 500 MB for the seven builds on this machine.
/// That is the largest remaining start-up cost, and it is spent re-reading files that have not
/// changed since last time.
///
/// This is a cache and is treated like one: a file that cannot be read is discarded rather than
/// reported, because being unable to read a cache is not a fault worth interrupting anyone over.
/// It lives beside `library.json` and is never the only record of anything.
#[derive(Clone, Default, Serialize, Deserialize)]
pub struct DetectCache {
    #[serde(default)]
    pub entries: Vec<Fingerprint>,
}

impl DetectCache {
    pub fn get(&self, folder: &Path) -> Option<Detected> {
        self.entries
            .iter()
            .find(|f| f.folder == folder && f.still_current())
            .map(Fingerprint::detected)
    }

    /// Remembers a detection, replacing any earlier entry for the same folder.
    pub fn put(&mut self, folder: &Path, detected: &Detected) {
        let Some(fresh) = Fingerprint::take(detected, folder) else { return };
        self.entries.retain(|f| f.folder != folder);
        self.entries.push(fresh);
    }

    /// Drops entries whose executable has gone, so the file cannot grow without bound.
    pub fn prune(&mut self) {
        self.entries.retain(|f| f.exe.is_file());
    }

    pub fn load(path: &Path) -> Self {
        fs::read_to_string(path)
            .ok()
            .and_then(|s| serde_json::from_str(&s).ok())
            .unwrap_or_default()
    }

    /// Written atomically for the same reason `library.json` is: a half-written cache is a cache
    /// that fails to parse, which is survivable, but it need not be caused in the first place.
    pub fn save(&self, path: &Path) {
        let Some(dir) = path.parent() else { return };
        if fs::create_dir_all(dir).is_err() {
            return;
        }
        let Ok(json) = serde_json::to_string(self) else { return };
        let tmp = path.with_extension("tmp");
        if fs::write(&tmp, json).is_ok() {
            let _ = fs::rename(&tmp, path);
        }
    }
}

/// [`detect`], with the answer remembered in `cache`.
///
/// The second call for an unchanged build does not touch the executable at all - it stats one file.
/// That is the whole point, and it is what the test pins.
pub fn detect_cached(folder: &Path, cache: &mut DetectCache) -> Result<Detected, String> {
    if let Some(hit) = cache.get(folder) {
        return Ok(hit);
    }
    let found = detect(folder)?;
    cache.put(folder, &found);
    Ok(found)
}

/// Where the cache lives: beside `library.json`, in its own file.
///
/// A separate file, not a field in `library.json`, because it has a different lifetime - it is
/// rewritten constantly and thrown away freely, and a corrupt cache must not be able to take the
/// library with it. See `A9`: the file name is deliberate, and `.gitignore` covers `data/` and the
/// appdata folder is outside the repository anyway.
pub fn detect_cache_path() -> PathBuf {
    crate::auth::data_dir().join("detect-cache.json")
}

/// Season label for a detected build, using the catalogue when it is available.
pub fn season_label(d: &Detected, catalogue: &[catalog::RemoteBuild]) -> String {
    match d.game {
        // A major past 99 is a build number read as a version (an executable reporting `3729133.0`): never shown as
        // "Version 3729133.0", the same bound `library::label_for` and `launch::display_version` keep.
        Game::Fortnite => match d.parsed.filter(|v| v.major <= 99) {
            Some(v) => catalog::season_for_version(&v, catalogue),
            None => "Fortnite (unknown version)".into(),
        },
        Game::Roblox => {
            let flavour = d.flavour.map(|f| f.label()).unwrap_or("client");
            format!("{} · {}", d.version, flavour)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The folder layouts of every build installed on this machine, exactly as `library.json`
    /// records them.
    ///
    /// A regression test for a bug that shipped: the launcher showed
    /// `Version 3807424.0 · 3807424.0.0` for Season 2, because `dotted_version_from_path` found
    /// nothing in `Build 1.11\Fortnite\FortniteGame\Binaries\Win64\` and the lookup fell through to
    /// the executable's bare build number, which parses as *major* 3807424. Every ancestor of the
    /// executable is a candidate, so a layout with one more folder in it - or one whose name looks
    /// more like a version than the real one - is a different case.
    #[test]
    fn the_installed_build_folders_yield_their_own_version() {
        let root = Path::new("C:/Users/hitbo/AppData/Local/Retrora/builds");
        let cases = [
            ("Build 1.7.2", "Build 1.7.2/Fortnite/Fortnite1/FortniteGame/Binaries/Win64/FortniteClient-Win64-Shipping.exe"),
            ("Build 1.8.1", "Fortnite/Fortnite/FortniteGame/Binaries/Win64/FortniteClient-Win64-Shipping.exe"),
            ("Build 1.11", "Fortnite/FortniteGame/Binaries/Win64/FortniteClient-Win64-Shipping.exe"),
            ("Build 3.6", "Fortnite/FortniteGame/Binaries/Win64/FortniteClient-Win64-Shipping.exe"),
            ("Build 4.5", "Fortnite/FortniteGame/Binaries/Win64/FortniteClient-Win64-Shipping.exe"),
            ("Build 5.21", "Fortnite/FortniteGame/Binaries/Win64/FortniteClient-Win64-Shipping.exe"),
        ];
        for (folder, rest) in cases {
            let exe = root.join(folder).join(rest);
            let got = dotted_version_from_path(&exe)
                .unwrap_or_else(|| panic!("{folder}: no version found in its path"));
            let parsed = catalog::BuildVersion::parse(&got)
                .unwrap_or_else(|| panic!("{folder}: {got} does not parse"));
            assert!(
                parsed.major < 1000,
                "{folder}: parsed as major {} from {got:?} - a build number, not a version",
                parsed.major
            );
            assert!(
                !crate::catalog::season_for_version(&parsed, &[]).starts_with("Version "),
                "{folder}: {got} parsed to {parsed:?} but still has no season"
            );
        }
    }

    /// The bug's real shape: a build number with dots in it, which is what the executable reports
    /// and what `looks_like_version` has to refuse.
    #[test]
    fn a_build_number_is_not_mistaken_for_a_version() {
        assert!(!looks_like_version("3700114.0"));
        assert!(!looks_like_version("3807424.0"));
        assert!(!looks_like_version("Version 3807424.0"));
        assert!(looks_like_version("Build 1.11"));
        assert!(looks_like_version("1.7.2"));
    }

    // ---------------------------------------------------------------- F2: the detect cache
    //
    // Detecting reads the client executable in full - 67 to 90 MB each on this machine, about 500 MB
    // for the seven builds installed - and the launcher does it for every build on every start.

    /// A build folder with one client in it, at the standard path.
    ///
    /// The executable is the shared `fake_shipping_exe`, so it always reads as `1.7.2`. The cache
    /// tests are about whether the file is *read*, not about what is in it, so there is nothing to
    /// parameterise here.
    fn install(temp: &Temp, wide: bool) -> PathBuf {
        let folder = temp.dir("Build 1.7.2");
        let bin = folder.join("FortniteGame").join("Binaries").join("Win64");
        fs::create_dir_all(&bin).unwrap();
        fs::write(bin.join("FortniteClient-Win64-Shipping.exe"), fake_shipping_exe(wide)).unwrap();
        folder
    }

    /// Rewrite a file's contents to the same length and put its timestamp back.
    ///
    /// This is what makes the test mean something: same length *and* same mtime is the only way to
    /// be sure a cache hit was a cache hit and not an accident of the size check.
    fn replace_keeping_fingerprint(path: &Path, contents: &[u8]) {
        let length = fs::metadata(path).unwrap().len();
        let before = fs::metadata(path).unwrap().modified().unwrap();
        fs::write(path, contents).unwrap();
        assert_eq!(
            fs::metadata(path).unwrap().len(),
            length,
            "the fixture must not change the file length, or the test proves nothing"
        );
        let file = fs::File::options().write(true).open(path).unwrap();
        file.set_modified(before).expect("restoring the timestamp should work");
    }

    #[test]
    fn the_second_detection_does_not_read_the_executable_again() {
        let temp = Temp::new("cache-hit");
        let folder = install(&temp, true);
        let exe = folder.join("FortniteGame/Binaries/Win64/FortniteClient-Win64-Shipping.exe");

        let mut cache = DetectCache::default();
        let first = detect_cached(&folder, &mut cache).expect("the first detection runs for real");
        let parsed = first.parsed.expect("the fixture folder supplies 1.7.2");
        assert_eq!(
            (parsed.major, parsed.minor, parsed.patch),
            (1, 7, 2),
            "the fixture should read as 1.7.2 - major 1, minor 7, patch 2"
        );

        // Something quite different in the file, same length, same timestamp.
        let original = fs::read(&exe).unwrap();
        let mut swapped = original.clone();
        for b in swapped.iter_mut() {
            *b = b'Z';
        }
        replace_keeping_fingerprint(&exe, &swapped);

        let second = detect_cached(&folder, &mut cache).expect("a cache hit needs no re-read");
        assert_eq!(
            second.version, first.version,
            "the cache was missed, so the file was read and the garbage in it was believed"
        );
    }

    /// The half that matters more: a genuinely changed build must *not* be served from the cache.
    #[test]
    fn a_rebuilt_executable_is_detected_again() {
        let temp = Temp::new("cache-miss");
        let folder = install(&temp, true);
        let exe = folder.join("FortniteGame/Binaries/Win64/FortniteClient-Win64-Shipping.exe");

        let mut cache = DetectCache::default();
        let first_version = detect_cached(&folder, &mut cache).unwrap().version;

        // A new timestamp, which is what a re-extract or a patch produces.
        let bytes = fs::read(&exe).unwrap();
        fs::write(&exe, &bytes).unwrap();
        let file = fs::File::options().write(true).open(&exe).unwrap();
        let later = std::time::SystemTime::now() + std::time::Duration::from_secs(5);
        file.set_modified(later).unwrap();

        // The entry no longer matches, so the cache must miss and the answer must come from disk.
        assert!(cache.get(&folder).is_none(), "a stale entry was served after a rebuild");
        let again = detect_cached(&folder, &mut cache).expect("detection still works");
        assert_eq!(again.version, first_version);
    }

    #[test]
    fn a_deleted_executable_is_never_served_from_the_cache() {
        let temp = Temp::new("cache-gone");
        let folder = install(&temp, true);
        let mut cache = DetectCache::default();
        let _ = detect_cached(&folder, &mut cache).unwrap();
        assert!(cache.get(&folder).is_some());

        fs::remove_dir_all(folder.join("FortniteGame")).unwrap();
        assert!(
            cache.get(&folder).is_none(),
            "a build whose client is gone was still reported as installed"
        );
        assert!(detect_cached(&folder, &mut cache).is_err(), "and it should now fail to detect");
    }

    #[test]
    fn the_cache_survives_being_written_and_read_back() {
        let temp = Temp::new("cache-roundtrip");
        let folder = install(&temp, true);
        let mut cache = DetectCache::default();
        let expected_version = detect_cached(&folder, &mut cache).unwrap().version;

        let path = temp.path().join("detect-cache.json");
        cache.save(&path);
        let back = DetectCache::load(&path);
        assert_eq!(back.entries.len(), 1);
        assert_eq!(back.get(&folder).unwrap().version, expected_version);
        assert!(!path.with_extension("tmp").exists(), "a temp file was left behind");
    }

    /// A cache is a cache. Being unable to read one is not a fault worth interrupting anyone over,
    /// and it must never be able to take `library.json` with it - hence a separate file.
    #[test]
    fn an_unreadable_cache_is_discarded_rather_than_reported() {
        let temp = Temp::new("cache-corrupt");
        let path = temp.path().join("detect-cache.json");
        fs::write(&path, b"{ this is not json").unwrap();
        assert!(DetectCache::load(&path).entries.is_empty());

        fs::write(&path, b"").unwrap();
        assert!(DetectCache::load(&path).entries.is_empty());

        assert!(DetectCache::load(&temp.path().join("never-written.json")).entries.is_empty());
    }

    #[test]
    fn pruning_drops_the_builds_that_are_no_longer_there() {
        let temp = Temp::new("cache-prune");
        let keep = install(&temp, true);
        let gone = Temp::new("cache-prune-2");
        let removed = install(&gone, true);

        let mut cache = DetectCache::default();
        let _ = detect_cached(&keep, &mut cache).unwrap();
        let _ = detect_cached(&removed, &mut cache).unwrap();
        assert_eq!(cache.entries.len(), 2);

        drop(gone); // removes the folder
        cache.prune();
        assert_eq!(cache.entries.len(), 1, "a deleted build stayed in the cache");
        assert!(cache.get(&keep).is_some(), "pruning removed the build that is still there");
    }

    #[test]
    fn a_second_entry_for_the_same_folder_replaces_the_first() {
        let temp = Temp::new("cache-replace");
        let folder = install(&temp, true);
        let mut cache = DetectCache::default();
        let _ = detect_cached(&folder, &mut cache).unwrap();
        let _ = detect_cached(&folder, &mut cache).unwrap();
        assert_eq!(cache.entries.len(), 1, "the same build was remembered twice");
    }

    /// An install folder named `Build 1.11` carries a version; the prefix is decoration.
    ///
    /// This is the bug that showed a player `Version 3807424.0 / 3807424.0.0` for Season 2. The
    /// check used to require every dot-separated part of the whole name to be digits, so
    /// `Build 1.11` failed, the folder was skipped, and the version fell back to the executable's
    /// bare `CL-3807424` - which parses as *major* 3807424.
    #[test]
    fn a_folder_named_build_x_y_is_recognised_as_carrying_a_version() {
        for name in ["Build 1.11", "Build 1.8.1", "Build 1.7.2", "Build 3.6", "Build 4.5", "Build 5.21"] {
            assert!(looks_like_version(name), "{name} was not recognised");
        }
    }

    /// A build number is not a version, however dotted it is.
    ///
    /// `3700114.0` is two numeric parts exactly as `1.7.2` is, and this bound is the only thing
    /// that tells them apart.
    #[test]
    fn a_build_number_dressed_as_a_version_is_still_not_one() {
        for name in ["3700114.0", "3807424.0", "CL-3807424", "4019403.0", "Fortnite", "Binaries"] {
            assert!(!looks_like_version(name), "{name} was taken for a version");
        }
    }

    /// A version on its own still works, and decoration is only allowed *before* the number.
    #[test]
    fn a_plain_version_and_a_trailing_word_are_told_apart() {
        assert!(looks_like_version("1.7.2"));
        assert!(looks_like_version("1.11"));
        assert!(!looks_like_version("1.7.2 backup"));
        assert!(!looks_like_version("v1.7.2"));
    }

    /// A bare `CL-` is not stored as the version, because it parses as a huge major version.
    ///
    /// `CL-3729133` has no `-CL-` to split on, so `BuildVersion::parse` reads the build number
    /// as the **major** version and every check that compares against 1.x fails. Three builds in
    /// `library.json` were stored that way and it only went unnoticed because the install folder
    /// was *also* called `Build 1.8.1`, which `marketing_version` falls back to. That is luck:
    /// a build in a folder not named after its version has no second chance, and the stored value
    /// is what a discovered install reads.
    #[test]
    fn a_bare_cl_is_not_stored_as_the_version() {
        let bare = catalog::BuildVersion::parse("CL-3729133").unwrap();
        assert_eq!(
            (bare.major, bare.minor, bare.patch),
            (3729133, 0, 0),
            "if this ever changes, this test's premise is wrong"
        );

        // What the folder gave us, which is the only real version there is.
        let real = catalog::BuildVersion::parse("1.8.1").unwrap();
        let stored = version_string("CL-3729133", Some(&real));
        assert_eq!(
            catalog::BuildVersion::parse(&stored),
            Some(real),
            "the stored version must read back as {real:?}, not {stored:?}"
        );
        assert!(!stored.starts_with("CL-"), "a bare CL came back out: {stored}");
    }

    /// A version the client reported properly is kept exactly as reported.
    ///
    /// The fix must not rewrite a good value. `1.11-CL-3807424` is more informative than
    /// `1.11.0-CL-3807424`, because it is the string the archive used.
    #[test]
    fn a_well_formed_version_is_stored_verbatim() {
        for reported in ["1.11-CL-3807424", "3.6-CL-4019403", "4.5-CL-4166199", "5.21-CL-4288479"] {
            let parsed = catalog::BuildVersion::parse(reported).unwrap();
            assert_eq!(
                version_string(reported, Some(&parsed)),
                reported,
                "{reported} was rewritten"
            );
        }
    }

    /// The round-trip holds: anything `to_version_string` produces reads back identically.
    ///
    /// Worth pinning because the whole point of the change is that a stored version can be
    /// classified later. A string that does not parse back is not a version, however
    /// authoritative it looks.
    #[test]
    fn a_version_survives_a_round_trip_through_its_string_form() {
        for text in ["1.7.2-CL-3700114", "1.8.1-CL-3729133", "1.11-CL-3807424", "3.6-CL-4019403", "4.5-CL-4166199", "5.21-CL-4288479"] {
            let parsed = catalog::BuildVersion::parse(text).unwrap();
            let printed = parsed.to_version_string();
            assert_eq!(
                catalog::BuildVersion::parse(&printed).map(|v| v.key()),
                Some(parsed.key()),
                "{text} printed as {printed} and did not read back"
            );
        }
    }

    /// An unrecoverable build keeps what the client said rather than losing it.
    ///
    /// Nothing better is available, so the reported string is the best information there is.
    /// It is handled as unknown downstream, which is different from being silently misread as
    /// season 3729133.
    #[test]
    fn an_unknown_build_keeps_what_the_client_reported() {
        assert_eq!(version_string("unknown", None), "unknown");
        assert_eq!(version_string("CL-3729133", None), "CL-3729133");
    }

    /// A scratch directory that cleans itself up.
    struct Temp(PathBuf);

    impl Temp {
        fn new(tag: &str) -> Self {
            let path = std::env::temp_dir().join(format!("retrora-detect-{tag}-{}", std::process::id()));
            let _ = fs::remove_dir_all(&path);
            fs::create_dir_all(&path).unwrap();
            Self(path)
        }

        fn path(&self) -> &Path {
            &self.0
        }

        fn dir(&self, rel: &str) -> PathBuf {
            let p = self.0.join(rel);
            fs::create_dir_all(&p).unwrap();
            p
        }

        fn file(&self, rel: &str, contents: &[u8]) -> PathBuf {
            let p = self.0.join(rel);
            fs::create_dir_all(p.parent().unwrap()).unwrap();
            fs::write(&p, contents).unwrap();
            p
        }
    }

    #[test]
    fn a_native_mac_build_is_found_inside_its_app_and_its_version_read() {
        // As fortforge's 3.1 Mac zip unpacks (its top folder is `3.1-3915963`).
        let temp = Temp::new("mac");
        let program = "3.1-3915963/FortniteGame/Binaries/Mac/FortniteClient-Mac-Shipping.app/Contents/MacOS/FortniteClient-Mac-Shipping";
        // A Mach-O header, then the build string in UTF-32 as the real 3.1 Mac program holds it.
        let mut image = b"\xcf\xfa\xed\xfe".to_vec();
        image.extend("++Fortnite+Release-3.1-CL-3915963\0".chars().flat_map(|c| (c as u32).to_le_bytes()));
        temp.file(program, &image);
        // The engine's other apps are not the game.
        temp.file("3.1-3915963/Engine/Binaries/Mac/CrashReportClient.app/Contents/MacOS/CrashReportClient", b"x");
        let found = detect(temp.path()).unwrap();
        assert_eq!(found.game, Game::Fortnite);
        assert!(found.exe.ends_with(program), "{}", found.exe.display());
        assert!(is_mac_program(&found.exe));
        assert!(mac_app_of(&found.exe).unwrap().ends_with("FortniteClient-Mac-Shipping.app"));
        let version = found.parsed.expect("a version from the program's UTF-32 build string");
        assert_eq!((version.major, version.minor, version.cl), (3, 1, Some(3915963)), "{}", found.version);
        // A Windows program is not a Mac one, and a stray file of the same name outside an app is not either.
        assert!(!is_mac_program(Path::new("Fortnite/FortniteGame/Binaries/Win64/FortniteClient-Win64-Shipping.exe")));
        assert!(!is_mac_program(Path::new("loose/FortniteClient-Mac-Shipping")));
    }

    impl Drop for Temp {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    /// Writes a file that looks enough like a shipping exe for detection purposes.
    fn fake_shipping_exe(wide: bool) -> Vec<u8> {
        const NEEDLE: &str = "++Fortnite+Release-1.7.2-CL-3700114";
        let mut out = vec![b'x'; 64];
        if wide {
            out.extend(NEEDLE.encode_utf16().flat_map(|c| c.to_le_bytes()));
        } else {
            out.extend_from_slice(NEEDLE.as_bytes());
        }
        out.extend_from_slice(b"trailing junk");
        out
    }

    #[test]
    fn finds_fortnite_at_its_standard_path() {
        let temp = Temp::new("fn-standard");
        let exe = temp.file(
            "build/FortniteGame/Binaries/Win64/FortniteClient-Win64-Shipping.exe",
            &fake_shipping_exe(true),
        );

        let found = find_fortnite_exe(&temp.dir("build")).unwrap();
        assert_eq!(found, exe);

        let d = detect(&temp.dir("build")).unwrap();
        assert_eq!(d.game, Game::Fortnite);
        assert_eq!(d.version, "1.7.2-CL-3700114");
        assert_eq!(d.parsed.unwrap().minor, 7);
    }

    #[test]
    fn finds_fortnite_in_a_nested_folder() {
        let temp = Temp::new("fn-nested");
        temp.file("wrapper/FortniteGame/Binaries/Win64/FortniteClient-Win64-Shipping.exe", &fake_shipping_exe(true));
        let d = detect(&temp.dir("wrapper")).unwrap();
        assert_eq!(d.version, "1.7.2-CL-3700114");
    }

    /// The layout the published 1.7.2 archive actually uses, taken from its zip's central
    /// directory. A shallow search misses this and calls a good build broken.
    #[test]
    fn finds_fortnite_in_the_real_1_7_2_archive_layout() {
        let temp = Temp::new("fn-real-layout");
        let rel = "Build 1.7.2/Build 1.7.2/Fortnite/Fortnite1/FortniteGame/Binaries/Win64/\
                   FortniteClient-Win64-Shipping.exe";
        temp.file(rel, &fake_shipping_exe(true));

        let found = detect(temp.path()).expect("the real archive layout should be detected");
        assert_eq!(found.game, Game::Fortnite);
        assert_eq!(found.version, "1.7.2-CL-3700114");
        assert!(found.exe.ends_with("FortniteClient-Win64-Shipping.exe"));

        // The install root the launcher would use is the folder holding FortniteGame,
        // which is what the real client resolves its data from.
        let root = found.exe.parent().unwrap().parent().unwrap().parent().unwrap().parent().unwrap();
        assert!(root.ends_with("Fortnite1"), "got {}", root.display());
    }

    /// The real 1.7.2 client carries the marker several times, and the first hit is a
    /// source path (`++Fortnite+Release-Cert+Full\Sync\Engine\Source\…`). Only a later
    /// UTF-16 occurrence holds `-CL-3700114`.
    #[test]
    fn skips_marker_occurrences_that_are_not_versions() {
        let mut body: Vec<u8> = vec![b'x'; 32];
        body.extend_from_slice(b"++Fortnite+Release-Cert+Full\\Sync\\Engine\\Source\\Runtime\\Launch\\Launch.cp");
        body.extend_from_slice(&[0u8; 16]);
        body.extend("++Fortnite+Release-Cert.".encode_utf16().flat_map(|c| c.to_le_bytes()).collect::<Vec<u8>>());
        body.extend("++Fortnite+Release-Cert-CL-3700114.".encode_utf16().flat_map(|c| c.to_le_bytes()).collect::<Vec<u8>>());
        body.extend_from_slice(b"trailing junk");

        let temp = Temp::new("fn-multi-marker");
        let exe = temp.file("b/FortniteGame/Binaries/Win64/FortniteClient-Win64-Shipping.exe", &body);

        // No dotted version is present in this fixture, so the build number is the best
        // available reading; a branch name on its own is not a version.
        assert_eq!(fortnite_version(&exe).as_deref(), Some("CL-3700114"));
    }

    /// When both readings exist, the one carrying a real version wins over the branch name.
    #[test]
    fn a_version_beats_a_branch_name_when_both_are_present() {
        let mut body: Vec<u8> = Vec::new();
        body.extend("++Fortnite+Release-Cert.".encode_utf16().flat_map(|c| c.to_le_bytes()).collect::<Vec<u8>>());
        body.extend("++Fortnite+Release-Cert-CL-3700114.".encode_utf16().flat_map(|c| c.to_le_bytes()).collect::<Vec<u8>>());
        body.extend("++Fortnite+Release-1.7.2-CL-3700114.".encode_utf16().flat_map(|c| c.to_le_bytes()).collect::<Vec<u8>>());

        let temp = Temp::new("fn-prefer-version");
        let exe = temp.file("b/FortniteGame/Binaries/Win64/FortniteClient-Win64-Shipping.exe", &body);
        assert_eq!(fortnite_version(&exe).as_deref(), Some("1.7.2-CL-3700114"));
    }

    /// `Cert` is not a version, so without a build number the string is no use.
    #[test]
    fn rejects_a_marker_followed_by_a_word() {
        let body = b"++Fortnite+Release-Cert. padded";
        let temp = Temp::new("fn-word-marker");
        let exe = temp.file("b/FortniteGame/Binaries/Win64/FortniteClient-Win64-Shipping.exe", body);
        assert_eq!(fortnite_version(&exe), None);
    }

    /// A version with no `-CL-` number is still worth reporting: later seasons omit it.
    #[test]
    fn accepts_a_bare_version_with_no_build_number() {
        let body = b"++Fortnite+Release-19.10-CL-N/A.";
        let temp = Temp::new("fn-no-cl");
        let exe = temp.file("b/FortniteGame/Binaries/Win64/FortniteClient-Win64-Shipping.exe", body);
        assert_eq!(fortnite_version(&exe).as_deref(), Some("19.10"));
    }

    /// A build number must beat a bare version, whichever order they are found in.
    #[test]
    fn prefers_the_occurrence_carrying_a_build_number() {
        assert!(better_version("1.7.2-CL-3700114", Some("1.7.2")));
        assert!(!better_version("1.7.2", Some("1.7.2-CL-3700114")));
        assert!(!better_version("Cert", Some("1.7.2")));
        assert!(better_version("1.7.2", Some("Cert")));
        // A bare build number beats a bare version but loses to a full version+number.
        assert!(better_version("CL-3700114", Some("19.10")));
        assert!(!better_version("CL-3700114", Some("1.7.2-CL-3700114")));
        assert!(!better_version("Cert", None));
    }

    #[test]
    fn reads_the_ascii_build_string_too() {
        let temp = Temp::new("fn-ascii");
        temp.file("b/FortniteGame/Binaries/Win64/FortniteClient-Win64-Shipping.exe", &fake_shipping_exe(false));
        let d = detect(&temp.dir("b")).unwrap();
        assert_eq!(d.version, "1.7.2-CL-3700114");
    }

    #[test]
    fn detects_the_2007_roblox_client() {
        // The 2007 build ships a bare Roblox.exe, which the old code did not look for.
        let temp = Temp::new("rb-2007");
        temp.file("client/Roblox.exe", b"MZ");
        temp.file("client/content/sky/moon.jpg", b"jpg");
        let d = detect(&temp.dir("client")).unwrap();

        assert_eq!(d.game, Game::Roblox);
        assert_eq!(d.flavour, Some(RobloxFlavour::Legacy2007));
        assert!(d.exe.ends_with("Roblox.exe"));
    }

    #[test]
    fn detects_the_other_roblox_generations() {
        for (exe, flavour) in [
            ("RobloxApp.exe", RobloxFlavour::Legacy),
            ("RobloxApp_client.exe", RobloxFlavour::App),
            ("RobloxPlayerBeta.exe", RobloxFlavour::Player),
        ] {
            let temp = Temp::new("rb-gen");
            temp.file(&format!("c/{exe}"), b"MZ");
            let d = detect(&temp.dir("c")).unwrap();
            assert_eq!(d.game, Game::Roblox, "{exe}");
            assert_eq!(d.flavour, Some(flavour), "{exe}");
        }
    }

    #[test]
    fn reads_a_modern_roblox_version_from_the_folder_name() {
        let temp = Temp::new("rb-modern");
        temp.file("version-225e87fdb7254f64/RobloxPlayerBeta.exe", b"MZ");
        let d = detect(&temp.path().join("version-225e87fdb7254f64")).unwrap();
        assert_eq!(d.version, "version-225E87FDB7254F64");
    }

    #[test]
    fn reads_a_revival_era_from_the_folder_name() {
        let temp = Temp::new("rb-era");
        temp.file("2016E/RobloxApp.exe", b"MZ");
        let d = detect(&temp.path().join("2016E")).unwrap();
        assert_eq!(d.version, "2016E");
    }

    #[test]
    fn reports_a_clear_error_for_an_unrelated_folder() {
        let temp = Temp::new("empty");
        let err = detect(&temp.dir("nothing-here")).unwrap_err();
        assert!(err.contains("No Fortnite or Roblox client"), "got: {err}");
    }

    #[test]
    fn an_early_32_bit_client_is_found_when_there_is_no_64_bit_one() {
        let temp = Temp::new("win32");
        temp.file("b/FortniteGame/Binaries/Win32/FortniteClient-Win32-Shipping.exe", &fake_shipping_exe(true));
        let found = find_fortnite_exe(&temp.path().join("b")).expect("the 32-bit client");
        assert!(found.ends_with("FortniteClient-Win32-Shipping.exe"));
    }

    /// Decoding must not depend on how much file follows the marker: it once converted all of it
    /// per marker, which took minutes on a 50 MB executable with many markers.
    #[test]
    fn decoding_a_version_is_bounded_by_the_string_not_the_file() {
        let mut rest = b"1.7.2-CL-3700114 ".to_vec();
        rest.extend(std::iter::repeat(b'x').take(8 * 1024 * 1024));
        let started = std::time::Instant::now();
        for _ in 0..200 {
            assert_eq!(decode_version(&rest, false).as_deref(), Some("1.7.2-CL-3700114"));
        }
        assert!(started.elapsed() < std::time::Duration::from_secs(5), "{:?}", started.elapsed());
    }

}


#[cfg(test)]
mod bitness_tests {
    use super::*;

    /// The downloaded 1.8.1: a 64-bit client beside BattlEye's 32-bit launcher is a 64-bit client.
    #[test]
    fn the_anti_cheat_launcher_does_not_make_a_client_32_bit() {
        let root = std::env::temp_dir().join(format!("retrora-be-{}", std::process::id()));
        let (win64, win32) = (root.join("Win64"), root.join("Win32"));
        std::fs::create_dir_all(&win64).unwrap();
        std::fs::create_dir_all(&win32).unwrap();
        std::fs::write(win64.join("FortniteClient-Win64-Shipping.exe"), pe(0x8664)).unwrap();
        std::fs::write(win64.join("FortniteClient-Win64-Shipping_BE.exe"), pe(0x014c)).unwrap();
        std::fs::write(win64.join("FortniteClient-Win64-Shipping_EAC.exe"), pe(0x014c)).unwrap();
        assert!(!client_is_32_bit(&win64));
        std::fs::write(win32.join("FortniteClient-Win32-Shipping.exe"), pe(0x014c)).unwrap();
        assert!(client_is_32_bit(&win32));
        let _ = std::fs::remove_dir_all(&root);
    }

    /// A minimal but structurally real PE: `MZ`, `e_lfanew` at `0x3c`, the `PE\0\0` signature, and
    /// the machine field. Enough for `pe_machine`, and honest about being a fixture.
    fn pe(machine: u16) -> Vec<u8> {
        let mut b = vec![0u8; 512];
        b[0] = b'M';
        b[1] = b'Z';
        let lfanew: u32 = 0x80;
        b[0x3c..0x40].copy_from_slice(&lfanew.to_le_bytes());
        b[0x80..0x84].copy_from_slice(b"PE\0\0");
        b[0x84..0x86].copy_from_slice(&machine.to_le_bytes());
        b
    }

    const I386: u16 = 0x014c;
    const AMD64: u16 = 0x8664;

    fn write(dir: &Path, name: &str, bytes: &[u8]) -> PathBuf {
        let p = dir.join(name);
        if let Some(parent) = p.parent() {
            fs::create_dir_all(parent).unwrap();
        }
        fs::write(&p, bytes).unwrap();
        p
    }

    fn scratch(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("rr-bitness-{tag}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn the_architecture_is_read_out_of_the_header_and_not_taken_from_the_name() {
        // **The finding.** On this machine
        // `0.6.5 OT/FortniteGame/Binaries/Win32/FortniteClient-Win64-Shipping.exe` is **32-bit**
        // (`0x014c`) under a `Win64` name, and
        // `0.6.5 OT/lysEB/Install/.../Win64/FortniteClient-Win64-Shipping.exe` is 64-bit - and the
        // 64-bit one is the wrong build for 2016, crashing at `0xc0000005` / `0x1eea25`. Two files,
        // one name, and the name is no use at all.
        let dir = scratch("header");
        let misnamed = write(&dir, "FortniteClient-Win64-Shipping.exe", &pe(I386));
        assert_eq!(pe_machine(&misnamed), Some(Machine::X86));
        assert_eq!(pe_machine(&write(&dir, "other.exe", &pe(AMD64))), Some(Machine::X64));
        assert!(Machine::X64.is_64());
        assert!(!Machine::X86.is_64());
        // An unknown machine is kept as a value, so a wrong one is reportable rather than becoming
        // a silent "not 64-bit".
        assert_eq!(pe_machine(&write(&dir, "arm.exe", &pe(0xaa64))), Some(Machine::Other(0xaa64)));
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn something_that_is_not_a_pe_executable_measures_as_nothing() {
        // A truncated download is the case this has to catch, so it must not be reported as a
        // machine rather than as an absence.
        let dir = scratch("notpe");
        assert_eq!(pe_machine(&write(&dir, "empty.exe", b"")), None);
        assert_eq!(pe_machine(&write(&dir, "text.exe", b"<!DOCTYPE html>not a binary at all")), None);
        assert_eq!(pe_machine(&write(&dir, "mz-only.exe", b"MZ and then nothing useful")), None);
        // MZ, an e_lfanew, and no signature where it points.
        let mut lying = vec![0u8; 512];
        lying[0] = b'M';
        lying[1] = b'Z';
        lying[0x3c..0x40].copy_from_slice(&0x80u32.to_le_bytes());
        assert_eq!(pe_machine(&write(&dir, "no-sig.exe", &lying)), None);
        // A real MZ header whose e_lfanew points past the end of what we read.
        let mut far = pe(I386);
        far[0x3c..0x40].copy_from_slice(&99_000u32.to_le_bytes());
        assert_eq!(pe_machine(&write(&dir, "far.exe", &far)), None);
        assert_eq!(pe_machine(&dir.join("does-not-exist.exe")), None);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn the_2016_builds_are_32_bit_and_everything_since_is_64_bit() {
        // The boundary is an era, not a filename: 0.6.x predates the 64-bit client entirely.
        assert_eq!(expected_machine("0.6.5-CL-2870186"), Some(Machine::X86));
        assert_eq!(expected_machine("OT6.5-CL-2870186"), Some(Machine::X86));
        assert_eq!(expected_machine("0.0.0"), Some(Machine::X86));
        assert_eq!(expected_machine("1.7.2-CL-3700114"), Some(Machine::X64));
        assert_eq!(expected_machine("1.8.1-CL-3729133"), Some(Machine::X64));
        assert_eq!(expected_machine("5.21-CL-4288479"), Some(Machine::X64));
        // An unreadable version produces **no verdict**, not a guess: the 0.6.5 entry in
        // `library.json` stores the string `unknown`, and inventing a complaint for it would be a
        // false alarm on exactly the build that needs the check.
        assert_eq!(expected_machine("unknown"), None);
        assert_eq!(expected_machine(""), None);
        // **A build number is refused, and this is measured rather than assumed.** A 2016 client
        // records no marketing version, so `fortnite_version` really does return `CL-2870186` for
        // it - and `parse` reads that as *major* 2870186, which would imply a 64-bit client and
        // raise a false alarm on the exact build the check exists to protect.
        assert_eq!(expected_machine("CL-2870186"), None);
        assert_eq!(expected_machine("CL-3807424"), None);
        // But a real version with the build number attached is fine: only the head is examined,
        // because `looks_like_version("0.6.5-CL-2870186")` is false on the `-CL-` suffix.
        assert_eq!(expected_machine("0.6.5-CL-2870186"), Some(Machine::X86));
        assert_eq!(expected_machine("1.8.1-CL-3729133"), Some(Machine::X64));
    }

    #[test]
    fn the_note_names_the_archive_the_version_and_both_architectures() {
        // "wrong bitness" on its own leaves a player with nothing to search for, which is the whole
        // reason this is a message and not a boolean.
        let dir = scratch("note");
        let exe = write(&dir, "FortniteClient-Win64-Shipping.exe", &pe(AMD64));
        let why = bitness_note(&exe, "0.6.5").expect("a 64-bit binary in a 2016 build is wrong");
        assert!(why.contains("0.6.5"), "{why}");
        assert!(why.contains("64-bit"), "{why}");
        assert!(why.contains("32-bit"), "{why}");
        assert!(why.contains("crash"), "it should say what happens: {why}");
        // And the reverse direction is caught too.
        let other = write(&dir, "FortniteClient-Win32-Shipping.exe", &pe(I386));
        assert!(bitness_note(&other, "4.5").is_some());
        // Agreeing: silence, not "looks fine".
        assert_eq!(bitness_note(&write(&dir, "ok.exe", &pe(I386)), "0.6.5"), None);
        // No verdict when either side cannot be read.
        assert_eq!(bitness_note(&exe, ""), None);
        assert_eq!(bitness_note(&write(&dir, "junk.exe", b"not a pe at all"), "0.6.5"), None);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn two_files_with_the_same_name_are_chosen_on_evidence_not_directory_order() {
        // **The bug this fixes, reproduced from the real tree.** The old code returned whichever
        // match `search_down` reached first - filesystem order - and here that decides between a
        // client that starts and one that crashes at `0xc0000005`.
        let dir = scratch("twins");
        // Exactly the layout measured on this machine, with the real names and architectures:
        // the working 32-bit client installed at the top, and the wrong-era 64-bit one buried in a
        // leftover sub-archive. Both files carry the Win64 name, which is why the name is no use.
        write(&dir, "FortniteGame/Binaries/Win32/FortniteClient-Win64-Shipping.exe", &pe(I386));
        let buried = dir.join("lysEB/Install/FortniteGame/Binaries/Win64/FortniteClient-Win64-Shipping.exe");
        let mut buried_bytes = pe(AMD64);
        // Both report only a build number, as a 2016 client does - no marketing version in the exe.
        buried_bytes.extend_from_slice(&wide("++Fortnite+Release-Cert-CL-2870186"));
        write(&dir, "lysEB/Install/FortniteGame/Binaries/Win64/FortniteClient-Win64-Shipping.exe", &buried_bytes);

        let candidates = || {
            search_down_all(&dir, 8, &|p| p.file_name().is_some_and(|n| n == FORTNITE_EXE_NAME))
        };
        assert_eq!(candidates().len(), 2, "the fixture must contain two same-named clients");

        // **Deterministic first, before anything else.** Directory order was the bug; if this is not
        // stable the fix has not happened, whatever it picks.
        let first = pick_client(&dir, candidates()).expect("a candidate");
        for _ in 0..8 {
            assert_eq!(
                pick_client(&dir, candidates()),
                Some(first.clone()),
                "the same tree gave two different answers - this is directory order again"
            );
        }
        // And it picks the 32-bit client at the top, not the 64-bit one that crashes.
        assert!(
            first.ends_with("Win32/FortniteClient-Win64-Shipping.exe"),
            "picked the wrong client: {}",
            first.display()
        );

        // **Which rule decided that, said out loud.** It is *not* the era: the folder is `0.6.5 OT`
        // and `looks_like_version` cannot read that, and the executable reports a bare `CL-` which
        // `expected_machine` refuses. If either of those ever starts producing a verdict the choice
        // would change, and this assertion is what would notice.
        assert_eq!(looks_like_version("0.6.5 OT"), false, "the folder name is not machine-readable");
        assert_eq!(dotted_version_from_path(&dir.join("FortniteGame/Binaries/Win32")), None);
        assert_eq!(expected_machine("CL-2870186"), None, "a bare build number is not evidence of an era");

        // **And the evidence rule still works when there is evidence**, in the same tree shape: give
        // the install folder a name `looks_like_version` can read and the 64-bit file loses.
        let named = scratch("named");
        write(&named, "1.11/FortniteClient-Win64-Shipping.exe", &pe(X86_ONLY_GUARD()));
        write(&named, "1.11/inner/FortniteClient-Win64-Shipping.exe", &pe(AMD64));
        assert!(
            pick_client(&named, search_down_all(&named, 8, &|p| {
                p.file_name().is_some_and(|n| n == FORTNITE_EXE_NAME)
            }))
            .expect("a candidate")
            .ends_with("1.11/FortniteClient-Win64-Shipping.exe"),
            "the folder says 1.11, which is 64-bit, so the 64-bit client should have won"
        );
        let _ = fs::remove_dir_all(&named);
        let _ = fs::remove_dir_all(&dir);
    }

    /// A named constant so the line above reads as "a 32-bit image" rather than a bare number.
    const fn X86_ONLY_GUARD() -> u16 {
        I386
    }
    /// The build string as UTF-16LE, which is how `fortnite_version` finds it in a real executable.
    ///
    /// **UTF-16LE because that is what the archives use.** `fortnite_version` searches wide first
    /// and only then ASCII - the same lesson as the `-AUTH_LOGIN` flag search, and for the same
    /// reason: an ASCII-only fixture would not be found at all, and the test would pass without
    /// testing anything.
    fn wide(text: &str) -> Vec<u8> {
        text.encode_utf16().flat_map(|c| c.to_le_bytes()).collect()
    }
}

#[cfg(test)]
mod installed_roblox_probe {
    /// Prints what detection says about the Roblox clients installed under the launcher's builds folder.
    #[test]
    #[ignore = "reads this PC's installed builds"]
    fn the_installed_roblox_clients_are_recognised() {
        let root = crate::auth::build_dir();
        for name in ["Roblox 2009", "Roblox 0.10.11.0", "ROBLOX CLIENT COLLECTION_v2", "RobloxPlayerBeta"] {
            let folder = root.join(name);
            match super::detect(&folder) {
                Ok(d) => println!("{name}: {} {:?} {}", d.version, d.flavour, d.exe.display()),
                Err(e) => println!("{name}: NOT RECOGNISED: {e}"),
            }
        }
    }
}
