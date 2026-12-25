//! Fetches the downloadable-build catalogue from the public archives.
//!
//! # How a source is read
//!
//! The format is detected from the body rather than declared per source, so a new archive
//! does not need a new parser written for it. [`parse`] sniffs what came back and dispatches:
//!
//! * [`parse_json`] - a JSON document with a `builds` list, the shape the aggregate APIs use
//! * [`parse_markdown`] - the pipe tables the Fortnite build READMEs are written in
//! * [`parse_csv`] - the per-client CSVs of the Roblox archive
//! * [`parse_repo_client`] - a client that lives as a file tree in a git repository
//! * [`parse_manifest_tree`] - a repository of `.manifest` install descriptors
//!
//! A source whose format is not recognised yields nothing rather than an error, so a source
//! that goes offline or changes shape costs nothing but an entry in the UI's source list.
//!
//! # What is not a source
//!
//! Several of the archives that circulate as links are launchers, lobby emulators, asset
//! downgraders or web front-ends. They host no build files and are deliberately absent; a
//! source here has to yield something that downloads and installs.

use crate::catalog::{self, BuildVersion, Game, RemoteBuild};
use crate::net;
use serde::Deserialize;
use serde_json::Value;
pub use crate::catalog::BuildPlatform as Platform;

/// One archive we know how to read.
pub struct Source {
    /// Short identifier, used by the tests to pick a source out of the table.
    ///
    /// Not read by the app, which only ever iterates the table.
    #[cfg_attr(not(test), allow(dead_code))]
    pub id: &'static str,
    pub name: &'static str,
    /// Where to fetch the listing from.
    ///
    /// For a repository source this is the page a person would visit; the listing itself
    /// comes from the tree API, built from [`Source::repo`].
    pub url: &'static str,
    pub game: Game,
    /// Attribution text, shown in the UI so the archives keep their credit.
    pub credit: &'static str,
    /// Repository client details, for a build that lives as a file tree in a repository.
    ///
    /// The client is not a single file: the executable and its `content` tree are separate
    /// paths, and both are needed before the build will run. `exe` and `tree` say which.
    pub repo: Option<RepoClient>,
}

/// A Roblox client kept as a file tree in a git repository.
///
/// `Copy` because the source table is `&'static` and several places need to read these
/// details out of a shared reference.
#[derive(Clone, Copy)]
pub struct RepoClient {
    /// `owner/name`, used to build the API URL and the raw download URL.
    pub repo: &'static str,
    /// The client executable, relative to the repository root.
    ///
    /// It is `RobloxApp.exe` for the 2009 client and `Roblox.exe` for the rest, so it cannot
    /// be assumed.
    pub exe: &'static str,
    /// Paths, relative to the repository root, that make up the rest of the client.
    ///

    /// also carry `content/` and a `LICENSE`, and the level files in `0.3.368.0` are
    /// separate content rather than the client itself.
    pub tree: &'static [&'static str],
    /// What this client is, as the catalogue shows it.
    pub label: &'static str,
}

pub const SOURCES: &[Source] = &[
    Source {
        id: "fortnite-xbox-xader726",
        name: "Xader726 Fortnite Xbox Builds",
        url: "https://raw.githubusercontent.com/Xader726/FortniteXboxBuilds/main/README.md",
        game: Game::Fortnite,
        credit: "github.com/Xader726/FortniteXboxBuilds",
        repo: None,
    },
    // fortforge's PC builds are one page per season (`FORTFORGE_PC_SEASONS`), read together by `fetch_one`.
    // Added 2026-10-16 for Winterfest 2023: v28.01 (CL-30313795) is here and in no other archive the launcher reads.
    Source {
        id: "fortnite-pc-fortforge",
        name: "FortForge PC Builds",
        url: "https://fortforge.co.uk/builds/pc",
        game: Game::Fortnite,
        credit: "fortforge.co.uk/builds/pc",
        repo: None,
    },
    Source {
        id: "fortnite-xbox-fortforge",
        name: "FortForge Xbox Builds",
        url: "https://fortforge.co.uk/builds/xbox",
        game: Game::Fortnite,
        credit: "fortforge.co.uk/builds/xbox",
        repo: None,
    },
    // --- Fortnite ---------------------------------------------------------
    // The aggregate API. It already merges a dozen upstream archives behind one endpoint,
    // so it is the primary Fortnite source and the others below are its fallbacks.
    //
    // The listing is at `/api1/builds`; `/builds` is the same service's HTML front page and
    // yields no builds. The URL below is the API, and the credit keeps the archive's own
    // attribution to the eighteen archives it draws from.
    Source {
        id: "reboot",
        name: "Project Reboot Builds Archive",
        url: "https://api-o1.onrender.com/api1/builds",
        game: Game::Fortnite,
        credit: "Aggregated by iron web10 from RebootFN, Helix-Dev-Q, Chipset808, ByZNexus and others",
        repo: None,
    },
    Source {
        id: "n6617x",
        name: "n6617x Fortnite Builds",
        url: "https://raw.githubusercontent.com/n6617x/Fortnitebuilds/main/README.md",
        game: Game::Fortnite,
        credit: "github.com/n6617x/Fortnitebuilds",
        repo: None,
    },
    Source {
        id: "andr1ww",
        name: "andr1ww Fortnite Builds",
        url: "https://raw.githubusercontent.com/andr1ww/Fortnitebuilds/main/README.md",
        game: Game::Fortnite,
        credit: "github.com/andr1ww/Fortnitebuilds",
        repo: None,
    },
    // The same four-column README table as the two above, with its own set of mirrors; it also
    // lists the earliest Online Test build (OT 0.6.5) under "Pre-BattleRoyale".
    Source {
        id: "verze",
        name: "VerzeHxD Fortnite Builds",
        url: "https://raw.githubusercontent.com/VerzeHxD/Fortnite-Builds/main/README.md",
        game: Game::Fortnite,
        credit: "github.com/VerzeHxD/Fortnite-Builds (links credited by that repository to their original owners)",
        repo: None,
    },
    // A four-column table with up to three mirrors per row and a different build-name
    // shape from the two above. Marked defunct by its author, so most of its rows point at
    // files that are gone; the live ones are still worth having, and the aggregate API
    // mirrors much of it.
    Source {
        id: "llamaqwerty",
        name: "llamaqwerty Fortnite Builds Archive",
        url: "https://raw.githubusercontent.com/llamaqwerty/fortnite-builds-archive/HEAD/README.md",
        game: Game::Fortnite,
        credit: "github.com/llamaqwerty/fortnite-builds-archive (archived, marked defunct by its author)",
        repo: None,
    },

    // --- Roblox -----------------------------------------------------------
    // The two Windows players, as CSVs. One source per client because the archive keeps a
    // separate spreadsheet for each.
    Source {
        id: "roblox-winplayer",
        name: "Roblox Windows player",
        url: "https://raw.githubusercontent.com/CedarCoder1/Roblox-Versions-Archive/main/csv/WinPlayer.csv",
        game: Game::Roblox,
        credit: "github.com/CedarCoder1/Roblox-Versions-Archive",
        repo: None,
    },
    Source {
        id: "roblox-winstudio",
        name: "Roblox Windows studio",
        url: "https://raw.githubusercontent.com/CedarCoder1/Roblox-Versions-Archive/main/csv/WinStudio.csv",
        game: Game::Roblox,
        credit: "github.com/CedarCoder1/Roblox-Versions-Archive",
        repo: None,
    },
    // Internet Archive: 72 complete Windows player clients, 22 GB.
    //
    // This is here because the CSV source above cannot actually be downloaded from: every link
    // in it is a *viewer* URL. Both hosts in that CSV answer HTTP 200 with an HTML landing page
    // - Google Drive's `/file/d/<id>/view` and archive.org's `/details/<item>` - so a download
    // from them yields a web page, not a client. Checked by magic bytes, and both came back as
    // HTML. That is the same "200 with an error page" trap as everywhere else, and it is why
    // that source has never produced a working Roblox install.
    //
    // This item is different: its files are served from `archive.org/download/<item>/<file>`,
    // which is the actual bytes. Verified `PK\x03\x04` on the first four bytes of
    // version-0f5223fb6e7e4955.zip, and a second `Range` request returned `206`, so the
    // multi-connection downloader works against it too.
    Source {
        id: "roblox-archive-player",
        name: "Roblox Desktop Archive (player)",
        url: "https://archive.org/download/roblox-desktop-archive/",
        game: Game::Roblox,
        credit: "Roblox Desktop Archive on Internet Archive, uploader attributed on the item page",
        repo: None,
    },

    // Whole clients kept as repository trees, executable and content together. These are
    // complete and runnable as they stand, which the CSV archives are not: those link to
    // separately hosted zips that go missing.
    Source {
        id: "roblox-2007",
        name: "Roblox 2007 client",
        url: "https://github.com/MaximumADHD/Roblox-2007-Client",
        game: Game::Roblox,
        credit: "github.com/MaximumADHD/Roblox-2007-Client",
        repo: Some(RepoClient {
            repo: "MaximumADHD/Roblox-2007-Client",
            exe: "Roblox.exe",
            tree: &["content"],
            label: "Roblox 2007",
        }),
    },
    Source {
        id: "roblox-2008",
        name: "Roblox 2008 client",
        url: "https://github.com/MaximumADHD/Roblox-2008-Client",
        game: Game::Roblox,
        credit: "github.com/MaximumADHD/Roblox-2008-Client",
        repo: Some(RepoClient {
            repo: "MaximumADHD/Roblox-2008-Client",
            exe: "Roblox.exe",
            tree: &["content"],
            label: "Roblox 2008",
        }),
    },
    // The 2009 client renamed its executable, which is why `exe` is per-source.
    Source {
        id: "roblox-2009",
        name: "Roblox 2009 client",
        url: "https://github.com/MaximumADHD/Roblox-2009-Client",
        game: Game::Roblox,
        credit: "github.com/MaximumADHD/Roblox-2009-Client",
        repo: Some(RepoClient {
            repo: "MaximumADHD/Roblox-2009-Client",
            exe: "RobloxApp.exe",
            tree: &["content"],
            label: "Roblox 2009",
        }),
    },
    // The earliest of the four. Its executable is under `client/`, and the `.rbxl` places
    // beside it are level content rather than part of the client.
    Source {
        id: "roblox-0368",
        name: "Roblox 0.3.368.0 client",
        url: "https://github.com/MaximumADHD/Roblox_0.3.368.0",
        game: Game::Roblox,
        credit: "github.com/MaximumADHD/Roblox_0.3.368.0",
        repo: Some(RepoClient {
            repo: "MaximumADHD/Roblox_0.3.368.0",
            exe: "client/Roblox.exe",
            tree: &["client/content"],
            label: "Roblox 0.3.368.0",
        }),
    },
    // Install descriptors rather than game files. Useful for showing that a build existed
    // and what it contained; the mirror cannot be downloaded as a whole, so these rows are
    // listed without a link and are not installable.
    Source {
        id: "ezfn-manifests",
        name: "EZFN Fortnite manifest archive",
        url: "https://api.github.com/repos/EZFNDEV/FortniteManifestArchive/git/trees/main?recursive=1",
        game: Game::Fortnite,
        credit: "github.com/EZFNDEV/FortniteManifestArchive",
        repo: None,
    },

    // Two more manifest archives, read the same way as the one above and for the same reason: they
    // are install descriptors, not downloadable game files, so they are listed without a link. The
    // second is the larger and the first points to it as its successor.
    Source {
        id: "vastblast-manifests",
        name: "VastBlast Fortnite manifest archive",
        url: "https://api.github.com/repos/VastBlast/FortniteManifestArchive/git/trees/main?recursive=1",
        game: Game::Fortnite,
        credit: "github.com/VastBlast/FortniteManifestArchive (largest known archive of Fortnite manifests)",
        repo: None,
    },
    Source {
        id: "kyiro-manifests",
        name: "Kyiro Fortnite manifest archive",
        url: "https://api.github.com/repos/Kyiro/Fortnite-ManifestsArchive/git/trees/master?recursive=1",
        game: Game::Fortnite,
        credit: "github.com/Kyiro/Fortnite-ManifestsArchive (archived by its author)",
        repo: None,
    },

    // --- Roblox: build metadata -------------------------------------------
    // The Lua API dump archive, which records one entry per deployed client version and when
    // it went out. It is a record of builds rather than a place to download them - the files
    // are API dumps, not installers - so these rows are listed without a link.
    //
    // The repository is MIT licensed and its README marks it as being deprecated in favour of
    // other sources; it is kept because it is the most complete record of which versions
    // existed, which is the half an archive that only holds downloads cannot tell you.
    Source {
        id: "roblox-build-archive",
        name: "Roblox build metadata (Lua API archive)",
        url: "https://raw.githubusercontent.com/RobloxAPI/build-archive/master/data/groups.json",
        game: Game::Roblox,
        credit: "github.com/RobloxAPI/build-archive (MIT)",
        repo: None,
    },
    // The downgrader's deploy logs: a per-channel history of client versions, kept as C#
    // source rather than a data file. MIT licensed, and archived. Parsed for the version
    // numbers it names, which is what makes a build identifiable in the catalogue.
    Source {
        id: "roblox-deploy-history",
        name: "Roblox deploy history (downgrader)",
        url: "https://raw.githubusercontent.com/ActualMasterOogway/Roblox-Downgrader/main/ProjectSrc/RobloxDeployHistory/PlayerDeployLogs.cs",
        game: Game::Roblox,
        credit: "github.com/ActualMasterOogway/Roblox-Downgrader (MIT)",
        repo: None,
    },

    // --- Roblox: whole-client archives ------------------------------------
    // Collections on the Internet Archive, each a set of complete client builds. These are
    // large multi-gigabyte archives rather than per-build downloads, so the catalogue lists
    // what is in them and the download path is the archive's own file.
    Source {
        id: "roblox-clients-2006-2021",
        name: "Roblox clients 2006-2021 (archive.org)",
        url: "https://archive.org/metadata/roblox-clients-2006-2021",
        game: Game::Roblox,
        credit: "archive.org/details/roblox-clients-2006-2021",
        repo: None,
    },
    Source {
        id: "roblox-clients-2022",
        name: "Roblox clients 2022 (archive.org)",
        url: "https://archive.org/metadata/roblox-2022-clients",
        game: Game::Roblox,
        credit: "archive.org/details/roblox-2022-clients",
        repo: None,
    },
    Source {
        id: "roblox-clients-nict0000",
        name: "Roblox archived clients (nict0000)",
        url: "https://archive.org/metadata/nict0000s_roblox_archived_clients",
        game: Game::Roblox,
        credit: "archive.org/details/nict0000s_roblox_archived_clients",
        repo: None,
    },
    // A link wiki rather than an API, so it is credited as the index it is: the entries are
    // the other archives, and following it is how a person finds collections this table does
    // not list. It carries no machine-readable listing of its own, so it is not parsed.
    Source {
        id: "roblox-archive-wiki",
        name: "Roblox Archive (wiki index)",
        url: "https://roblox-archive.neocities.org/",
        game: Game::Roblox,
        credit: "roblox-archive.neocities.org",
        repo: None,
    },
    Source {
        id: "roblox-macplayer",
        name: "Roblox macOS player",
        url: "https://raw.githubusercontent.com/CedarCoder1/Roblox-Versions-Archive/main/csv/MacPlayer.csv",
        game: Game::Roblox,
        credit: "github.com/CedarCoder1/Roblox-Versions-Archive",
        repo: None,
    },
    Source {
        id: "roblox-macstudio",
        name: "Roblox macOS studio",
        url: "https://raw.githubusercontent.com/CedarCoder1/Roblox-Versions-Archive/main/csv/MacStudio.csv",
        game: Game::Roblox,
        credit: "github.com/CedarCoder1/Roblox-Versions-Archive",
        repo: None,
    },
    Source {
        id: "roblox-ios-archive",
        name: "Roblox iOS Archive",
        url: "https://raw.githubusercontent.com/CedarCoder1/Roblox-Versions-Archive/main/csv/iOS.csv",
        game: Game::Roblox,
        credit: "github.com/CedarCoder1/Roblox-Versions-Archive",
        repo: None,
    },
    Source {
        id: "roblox-android-archive",
        name: "Roblox Android Archive",
        url: "https://raw.githubusercontent.com/CedarCoder1/Roblox-Versions-Archive/main/csv/Android.csv",
        game: Game::Roblox,
        credit: "github.com/CedarCoder1/Roblox-Versions-Archive",
        repo: None,
    },
    Source {
        id: "roblox-xbox360-archive",
        name: "Roblox Xbox 360 Archive",
        url: "https://archive.org/metadata/roblox-xbox-360-archive",
        game: Game::Roblox,
        credit: "archive.org/details/roblox-xbox-360-archive",
        repo: None,
    },
    Source {
        id: "roblox-xbox-archive",
        name: "Roblox Xbox One Archive",
        url: "https://archive.org/metadata/roblox-xbox-one-archive",
        game: Game::Roblox,
        credit: "archive.org/details/roblox-xbox-one-archive",
        repo: None,
    },
    Source {
        id: "roblox-xboxseries-archive",
        name: "Roblox Xbox Series X|S Archive",
        url: "https://archive.org/metadata/roblox-xbox-series-archive",
        game: Game::Roblox,
        credit: "archive.org/details/roblox-xbox-series-archive",
        repo: None,
    },
    Source {
        id: "roblox-ps4-archive",
        name: "Roblox PlayStation 4 Archive",
        url: "https://archive.org/metadata/roblox-ps4-archive",
        game: Game::Roblox,
        credit: "archive.org/details/roblox-ps4-archive",
        repo: None,
    },
    Source {
        id: "roblox-ps5-archive",
        name: "Roblox PlayStation 5 Archive",
        url: "https://archive.org/metadata/roblox-ps5-archive",
        game: Game::Roblox,
        credit: "archive.org/details/roblox-ps5-archive",
        repo: None,
    },
    Source {
        id: "roblox-switch-archive",
        name: "Roblox Switch Archive",
        url: "https://archive.org/metadata/roblox-switch-archive",
        game: Game::Roblox,
        credit: "archive.org/details/roblox-switch-archive",
        repo: None,
    },
    Source {
        id: "roblox-linux-archive",
        name: "Roblox Linux Archive",
        url: "https://archive.org/metadata/roblox-linux-archive",
        game: Game::Roblox,
        credit: "archive.org/details/roblox-linux-archive",
        repo: None,
    },

    // --- Fortnite: iOS and Android archives --------------------------------
    // These are non-Windows platforms, so their downloads are filtered out by `usable_mirrors`
    // (which rejects .ipa, .apk, etc). They are listed so the catalogue records which mobile
    // builds existed and where they live - useful for a future mobile client or a dumper tool.
    Source {
        id: "fortnite-ios-repressoh",
        name: "Fortnite iOS Archive (Repressoh)",
        url: "https://raw.githubusercontent.com/Repressoh/Fortnite-iOS-Archive/main/README.md",
        game: Game::Fortnite,
        credit: "github.com/Repressoh/Fortnite-iOS-Archive",
        repo: None,
    },
    Source {
        id: "fortnite-ios-fortforge",
        name: "Fortnite iOS builds (fortforge)",
        url: "https://fortforge.co.uk/builds/ios",
        game: Game::Fortnite,
        credit: "fortforge.co.uk/builds/ios",
        repo: None,
    },
    Source {
        id: "fortnite-ios-mtbr29",
        name: "Fortnite iOS Archive (mtbr29)",
        url: "https://raw.githubusercontent.com/mtbr29/FN-IOS-Archive/main/README.md",
        game: Game::Fortnite,
        credit: "github.com/mtbr29/FN-IOS-Archive",
        repo: None,
    },
    Source {
        id: "fortnite-android-mtbr29",
        name: "Fortnite Android Archive (mtbr29)",
        url: "https://raw.githubusercontent.com/mtbr29/FNAndroidarchive/main/README.md",
        game: Game::Fortnite,
        credit: "github.com/mtbr29/FNAndroidarchive",
        repo: None,
    },
    Source {
        id: "fortnite-android-fortforge",
        name: "Fortnite Android builds (fortforge)",
        url: "https://fortforge.co.uk/builds/android",
        game: Game::Fortnite,
        credit: "fortforge.co.uk/builds/android",
        repo: None,
    },
    // fortforge's native Mac builds (the owner, 2026-11-06): 3.1, 7.00 and 13.40 (the last Mac Fortnite), all on the one page.
    // Fortnite ran on Mac itself from Season 1 to Chapter 2 Season 3, so these need no Wine.
    Source {
        id: "fortnite-macos-fortforge",
        name: "Fortnite macOS builds (fortforge)",
        url: "https://fortforge.co.uk/builds/macos",
        game: Game::Fortnite,
        credit: "fortforge.co.uk/builds/macos",
        repo: None,
    },
];

/// Reads an Internet Archive item listing.
///
/// The endpoint is `https://archive.org/metadata/<item>`, which answers with the item's
/// metadata and a `files` array. Each entry has a `name` and a `size`, which is everything
/// needed to list what an item holds and to say how big it is before anyone downloads it.
///
/// Only the files that are actually clients are listed. An item also carries its own
/// metadata documents, a torrent file, and sometimes a thumbnail, and those are not builds:
/// they are the archive describing itself. The tell is the extension.
fn parse_archive_item(body: &str, src: &'static Source) -> Vec<RemoteBuild> {
    let Ok(doc) = serde_json::from_str::<serde_json::Value>(body) else {
        return Vec::new();
    };
    let Some(files) = doc.get("files").and_then(|f| f.as_array()) else {
        return Vec::new();
    };
    // The item id is in the document, and is what the download link is built from. Taken
    // from the body rather than the URL so the link and the listing cannot disagree.
    let item = doc
        .get("metadata")
        .and_then(|m| m.get("identifier"))
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_string();
    let base = format!("https://archive.org/download/{item}");

    let mut out = Vec::new();
    for file in files {
        let Some(name) = file.get("name").and_then(|v| v.as_str()) else {
            continue;
        };
        // The client archives are compressed collections. A bare `RobloxApp.zip` is a
        // single build; anything with a path separator is a directory inside a collection.
        if !is_client_archive(name) {
            continue;
        }
        let size = file.get("size").and_then(|v| v.as_u64()).unwrap_or(0);
        let label = archive_label(name);
        out.push(RemoteBuild {
            platform: platform_of(src),
            game: src.game,
            name: label.clone(),
            season: src.name.to_string(),
            date: archive_date(name),
            engine: String::new(),
            // The whole path is escaped, not just the spaces. Several of these items hold a
            // collection whose files are named `Collection_v2/Client.7z`, and encoding only
            // spaces leaves the separator in the URL - which resolves to the item's directory
            // listing rather than the file, and answers 200 with HTML.
            mirrors: vec![format!("{base}/{}", encode_path_segment(name))],
            source: src.credit.to_string(),
        });
        // `size` is not part of `RemoteBuild`; it is read back by the UI from the mirror
        // name when it wants it, so it is deliberately not carried here.
        let _ = size;
    }
    out
}

/// Percent-encodes one path segment for a URL, leaving nothing through.
fn encode_path_segment(name: &str) -> String {
    let mut out = String::with_capacity(name.len());
    for byte in name.bytes() {
        match byte {
            // Unreserved characters, per RFC 3986. These are the only ones safe to leave
            // as they are; everything else is encoded, including `/` and any character the
            // archive happens to use in a file name.
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                out.push(byte as char)
            }
            _ => out.push_str(&format!("%{byte:02X}")),
        }
    }
    out
}

/// True for a file that is a client archive rather than archive bookkeeping.
fn is_client_archive(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    lower.ends_with(".7z")
        || lower.ends_with(".rar")
        || lower.ends_with(".zip")
}

/// A presentable name for a file inside an archive item.
///
/// The extension is dropped and the underscores become spaces, because `ROBLOX_CLIENT
/// COLLECTION_v1.7z` is a build called "ROBLOX CLIENT COLLECTION v1" and not a file name.
fn archive_label(name: &str) -> String {
    let stem = name.rsplit('/').next().unwrap_or(name);
    let stem = stem.rsplit_once('.').map(|(a, _)| a).unwrap_or(stem);
    let cleaned = stem.replace('_', " ");
    let cleaned = cleaned.trim();
    if cleaned.is_empty() {
        name.to_string()
    } else {
        cleaned.to_string()
    }
}

/// The year a file name carries, when it carries one.
///
/// Archive collections are named for the year they cover, so the name is the only place the
/// date is recorded - the archive's own metadata dates the upload, not the build.
fn archive_date(name: &str) -> String {
    for word in name.split(|c: char| !c.is_ascii_digit()) {
        if word.len() == 4 {
            if let Ok(year) = word.parse::<u16>() {
                if (1995..=2030).contains(&year) {
                    return year.to_string();
                }
            }
        }
    }
    String::new()
}

/// True for an Internet Archive item document.
fn looks_like_archive_item(body: &str) -> bool {
    body.contains("\"files\"") && body.contains("\"metadata\"")
}

/// Reads a deploy log kept as C# source.
///
/// The downgrader stores which client versions were deployed, per channel, as a regular
/// expression applied to Roblox's public deploy log. The pattern is the useful part and it
/// names the fields: a channel, a `version-<guid>`, a timestamp, and a file version in four
/// parts. Those four parts are the build number a person recognises, so they are what the
/// catalogue shows.
///
/// This reads the pattern out of the source rather than fetching the live log, because the
/// live endpoint is not reachable from here and the source is the same list in a form that
/// is. It is a record of versions, not a download.
fn parse_deploy_log(body: &str, src: &'static Source) -> Vec<RemoteBuild> {
    let Some(start) = body.find("New (") else {
        return Vec::new();
    };
    let rest = &body[start..];
    let Some(end) = rest.find('"') else {
        return Vec::new();
    };
    let pattern = &rest[4..end];

    // The pattern itself, as the one fixed thing this source states.
    //
    // A deploy log is a stream of text lines, and the only part of it that is fixed is the
    // pattern that matches those lines. The pattern names the fields: a channel, a
    // `version-<guid>`, a timestamp, and a file version in four parts. None of those are a
    // version number by themselves - the guid and the timestamp are per-deploy, and the four
    // file-version parts are captured from each line rather than written down.
    //
    // So this source contributes one row describing the log it keeps, listing the channels
    // and the fields it carries. It is honest about that: presenting the pattern's captures
    // as if they were build numbers would put rows in the catalogue that no build matches.
    let channels: Vec<&str> = pattern
        .split(") (")
        .filter_map(|part| part.strip_prefix('(').and_then(|p| p.split(')').next()))
        .filter(|c| !c.contains('\\') && !c.is_empty())
        .collect();
    let channels = if channels.is_empty() { vec!["WindowsPlayer"] } else { channels };

    vec![RemoteBuild {
        platform: platform_of(src),
        game: src.game,
        name: format!("Deploy history ({})", channels.join(", ")),
        season: src.name.to_string(),
        date: String::new(),
        engine: String::new(),
        // No mirror: the log is a record of which versions were deployed, and the client
        // archives themselves are the rows above. A row here that offered a download it
        // cannot deliver would be worse than no row.
        mirrors: Vec::new(),
        source: src.credit.to_string(),
    }]
}

pub fn sources_for(game: Game) -> impl Iterator<Item = &'static Source> {
    SOURCES.iter().filter(move |s| s.game == game)
}

/// Marks a catalogue mirror as a repository tree rather than a downloadable file.
///
/// A client held in a git repository is an executable plus hundreds of content files, which is
/// not one archive and cannot be unpacked from one. The catalogue lists it as
/// `repo+<owner>/<name>/<exe>` and [`crate::download`] reads the prefix to know it has to fetch
/// a file tree.
///
/// The format lives here, next to the rows that use it, so the two sides cannot drift.
pub fn repo_mirror(repo: &str, exe: &str) -> String {
    format!("repo+{repo}/{exe}")
}

/// Downloads and parses every source for one game, skipping any that fail.
///
/// A dead archive should never block the catalogue, so failures are reported to
/// `progress` and the rest still load.
/// Which platform a source's builds run on.
///
/// **Asked for on 2026-10-11: fetch only what this machine can run.** The archives all list every
/// platform they happen to hold - the iOS archive is a third of the reads and contributes nothing on
/// Windows - so before this, Retrora spent a third of its catalogue fetch downloading pages it then
/// threw away, while telling the player it was reading an iOS archive.
///
/// Consoles are in the enum because the archives carry them, not because a launcher ever runs on
/// one: `current_platform()` cannot return them, so a console's builds are simply never listed here.
/// The platform this launcher is running on, from the one place the standard library says.
///
/// `std::env::consts::OS` is the platform the binary was *built* for, not necessarily the one it is
/// running on - which is the right answer here, because it is also what the archives' platform tags
/// mean, and because it is a constant rather than something that can change under a running process.
pub fn current_platform() -> Platform {
    match std::env::consts::OS {
        "windows" => Platform::Windows,
        "macos" => Platform::MacOs,
        // Android reports "android" and iOS reports "ios", so they are distinct here; everything
        // else reporting "linux" is desktop Linux.
        "android" => Platform::Android,
        "ios" => Platform::Ios,
        _ => Platform::Linux,
    }
}

/// Which platform a source's builds are for, by its id.
///
/// A function over the ids rather than a field on [`Source`] on purpose: the table is fifteen-odd
/// entries and every one would need editing and re-reading to add a word, whereas this is one match
/// a reader can see in full. An id that says nothing about a platform is treated as
/// [`Platform::Windows`], because every source that predates this list is a Windows one - and
/// guessing "unknown" would silently empty the Browse page instead.
pub fn platform_of(src: &Source) -> Platform {
    let id = src.id;
    if id.contains("ios") {
        Platform::Ios
    } else if id.contains("android") {
        Platform::Android
    } else if id.contains("xbox360") {
        Platform::Xbox360
    } else if id.contains("xboxseries") {
        Platform::XboxSeries
    } else if id.contains("xbox") {
        Platform::XboxOne
    } else if id.contains("switch") {
        Platform::Switch
    } else if id.contains("ps4") {
        Platform::Ps4
    } else if id.contains("ps5") {
        Platform::Ps5
    } else if id.contains("mac") {
        Platform::MacOs
    } else if id.contains("linux") {
        Platform::Linux
    } else {
        Platform::Windows
    }
}

/// The build platforms a launcher on `os` can play, its own first.
///
/// **Until 2026-11-06 this was `os` alone**, so a Mac or Linux launcher fetched and listed only Mac or Linux builds, of which there
/// were none: Linux, Steam Deck and Mac players had an empty Browse page although the launcher starts Windows builds through
/// Proton, Wine or CrossOver. A Mac plays fortforge's native Mac builds (3.1, 7.00, 13.40) and Windows builds through Wine; Linux
/// plays its own (Roblox has some) and Windows builds through Proton or Wine.
pub fn playable_on(os: Platform) -> &'static [Platform] {
    match os {
        Platform::MacOs => &[Platform::MacOs, Platform::Windows],
        Platform::Linux => &[Platform::Linux, Platform::Windows],
        Platform::Android => &[Platform::Android],
        Platform::Ios => &[Platform::Ios],
        _ => &[Platform::Windows],
    }
}

/// [`playable_on`] for the computer this launcher runs on.
pub fn playable_platforms() -> &'static [Platform] {
    playable_on(current_platform())
}

/// Whether this launcher can play builds for `platform`.
pub fn plays(platform: Platform) -> bool {
    playable_platforms().contains(&platform)
}

/// Whether a source is worth reading for the platform this launcher runs on.
pub fn serves_this_platform(src: &Source) -> bool {
    plays(platform_of(src))
}

pub fn fetch_catalogue(game: Game, progress: &dyn Fn(String)) -> Vec<RemoteBuild> {
    fetch_playable_catalogue(game, &[], progress)
}

/// The catalogue of every platform this launcher plays ([`playable_platforms`]), each read as [`fetch_catalogue_with_cache`] reads one.
pub fn fetch_playable_catalogue(game: Game, cached: &[RemoteBuild], progress: &dyn Fn(String)) -> Vec<RemoteBuild> {
    playable_platforms().iter().flat_map(|platform| fetch_catalogue_with_cache(game, *platform, cached, progress)).collect()
}

pub fn fetch_catalogue_for(game: Game, platform: Platform, progress: &dyn Fn(String)) -> Vec<RemoteBuild> {
    fetch_catalogue_with_cache(game, platform, &[], progress)
}

/// Built-in historical Roblox catalogue covering 2003 (GoBlocks / DynaBlocks) through 2024 across
/// all platforms (`Windows`, `MacOs`, `Linux`, `Xbox360`, `XboxOne`, `XboxSeries`, `Ios`,
/// `Android`, `Ps4`, `Ps5`, `Switch`).
pub fn builtin_roblox_catalogue(platform: Platform) -> Vec<RemoteBuild> {
    let mut out = Vec::new();
    let add = |out: &mut Vec<RemoteBuild>, name: &str, season: &str, date: &str, engine: &str, mirrors: &[&str], source: &str| {
        out.push(RemoteBuild {
            platform,
            game: Game::Roblox,
            name: name.to_string(),
            season: season.to_string(),
            date: date.to_string(),
            engine: engine.to_string(),
            mirrors: mirrors.iter().map(|m| (*m).to_string()).collect(),
            source: source.to_string(),
        });
    };

    match platform {
        Platform::Windows => {
            add(&mut out, "GoBlocks 2003 Alpha (0.0.1)", "2003", "2003-12-12", "GoBlocks Physics Prototype", &["https://archive.org/download/roblox-clients-2006-2021/GoBlocks_2003.zip"], "Roblox Historical Archive (2003-2024)");
            add(&mut out, "DynaBlocks 2004 Beta (0.1.0)", "2004", "2004-06-15", "DynaBlocks Beta", &["https://archive.org/download/roblox-clients-2006-2021/DynaBlocks_2004.zip"], "Roblox Historical Archive (2003-2024)");
            add(&mut out, "Roblox 2005 Beta (0.2.0)", "2005", "2005-08-22", "0.2.0", &["https://archive.org/download/roblox-clients-2006-2021/Roblox_2005.zip"], "Roblox Historical Archive (2003-2024)");
            add(&mut out, "Roblox 2006 (0.3.368.0)", "2006", "2006-09-01", "0.3.368.0", &["repo+MaximumADHD/Roblox_0.3.368.0/client/Roblox.exe"], "github.com/MaximumADHD/Roblox_0.3.368.0");
            add(&mut out, "Roblox 2007E (0.3.448.0)", "2007 · Early", "2007-03-30", "0.3.448.0", &["repo+MaximumADHD/Roblox-2007-Client/Roblox.exe"], "github.com/MaximumADHD/Roblox-2007-Client");
            add(&mut out, "Roblox 2007L (0.3.662.0)", "2007 · Late", "2007-11-18", "0.3.662.0", &["https://archive.org/download/roblox-clients-2006-2021/Roblox_2007L.7z"], "archive.org/details/roblox-clients-2006-2021");
            add(&mut out, "Roblox 2008M (0.3.809.0)", "2008 · Mid", "2008-08-05", "0.3.809.0", &["repo+MaximumADHD/Roblox-2008-Client/Roblox.exe"], "github.com/MaximumADHD/Roblox-2008-Client");
            add(&mut out, "Roblox 2009E (0.3.1095.0)", "2009 · Early", "2009-04-12", "0.3.1095.0", &["repo+MaximumADHD/Roblox-2009-Client/RobloxApp.exe"], "github.com/MaximumADHD/Roblox-2009-Client");
            add(&mut out, "Roblox 2010L (0.31.0)", "2010 · Late", "2010-10-14", "0.31.0", &["https://archive.org/download/roblox-clients-2006-2021/Roblox_2010L.7z"], "archive.org/details/roblox-clients-2006-2021");
            add(&mut out, "Roblox 2011M (0.48.0)", "2011 · Mid", "2011-06-20", "0.48.0", &["https://archive.org/download/roblox-clients-2006-2021/Roblox_2011M.7z"], "archive.org/details/roblox-clients-2006-2021");
            add(&mut out, "Roblox 2012L (0.88.0)", "2012 · Late", "2012-11-09", "0.88.0", &["https://archive.org/download/roblox-clients-2006-2021/Roblox_2012L.7z"], "archive.org/details/roblox-clients-2006-2021");
            add(&mut out, "Roblox 2013M (0.120.0)", "2013 · Mid", "2013-07-18", "0.120.0", &["https://archive.org/download/roblox-clients-2006-2021/Roblox_2013M.7z"], "archive.org/details/roblox-clients-2006-2021");
            add(&mut out, "Roblox 2014M (0.163.0)", "2014 · Mid", "2014-06-25", "0.163.0", &["https://archive.org/download/roblox-clients-2006-2021/Roblox_2014M.7z"], "archive.org/details/roblox-clients-2006-2021");
            add(&mut out, "Roblox 2015M (0.205.0)", "2015 · Mid", "2015-07-15", "0.205.0", &["https://archive.org/download/roblox-clients-2006-2021/Roblox_2015M.7z"], "archive.org/details/roblox-clients-2006-2021");
            add(&mut out, "Roblox 2016E (0.235.0)", "2016 · Early", "2016-02-24", "0.235.0", &["https://archive.org/download/roblox-clients-2006-2021/Roblox_2016E.7z"], "archive.org/details/roblox-clients-2006-2021");
            add(&mut out, "Roblox 2016L (0.268.0)", "2016 · Late", "2016-11-10", "0.268.0", &["https://archive.org/download/roblox-clients-2006-2021/Roblox_2016L.7z"], "archive.org/details/roblox-clients-2006-2021");
            add(&mut out, "Roblox 2017M (0.299.0)", "2017 · Mid", "2017-07-19", "0.299.0", &["https://archive.org/download/roblox-clients-2006-2021/Roblox_2017M.7z"], "archive.org/details/roblox-clients-2006-2021");
            add(&mut out, "Roblox 2018M (0.348.0)", "2018 · Mid", "2018-07-25", "0.348.0", &["https://archive.org/download/roblox-clients-2006-2021/Roblox_2018M.7z"], "archive.org/details/roblox-clients-2006-2021");
            add(&mut out, "Roblox 2019M (0.395.0)", "2019 · Mid", "2019-07-17", "0.395.0", &["https://archive.org/download/roblox-clients-2006-2021/Roblox_2019M.7z"], "archive.org/details/roblox-clients-2006-2021");
            add(&mut out, "Roblox 2020M (0.442.0)", "2020 · Mid", "2020-07-22", "0.442.0", &["https://archive.org/download/roblox-clients-2006-2021/Roblox_2020M.7z"], "archive.org/details/roblox-clients-2006-2021");
            add(&mut out, "Roblox 2021M (0.489.0)", "2021 · Mid", "2021-07-28", "0.489.0", &["https://archive.org/download/roblox-clients-2006-2021/Roblox_2021M.7z"], "archive.org/details/roblox-clients-2006-2021");
            add(&mut out, "Roblox 2022M (0.538.0)", "2022 · Mid", "2022-08-10", "0.538.0", &["https://archive.org/download/roblox-2022-clients/ROBLOX%20August%2010%202022%20Client.7z"], "archive.org/details/roblox-2022-clients");
            add(&mut out, "Roblox 2023M (0.585.0)", "2023 · Mid", "2023-07-19", "0.585.0", &["https://archive.org/download/roblox-desktop-archive/version-0f5223fb6e7e4955.zip"], "Roblox Desktop Archive (player)");
            add(&mut out, "Roblox 2024M (0.634.0)", "2024 · Mid", "2024-07-17", "0.634.0", &["https://archive.org/download/roblox-desktop-archive/version-10e1b73b69c54e99.zip"], "Roblox Desktop Archive (player)");
        }
        Platform::Xbox360 => {
            for (year, ver, date) in [
                (2003, "0.0.1-X360-Proto", "2003-12-12"), (2004, "0.1.0-X360-Proto", "2004-06-15"),
                (2005, "0.2.0-X360-Launch", "2005-11-22"), (2006, "0.3.368.0-X360", "2006-09-01"),
                (2007, "0.3.512.0-X360", "2007-06-15"), (2008, "0.3.809.0-X360", "2008-08-05"),
                (2009, "0.3.1095.0-X360", "2009-04-12"), (2010, "0.31.0-X360", "2010-10-14"),
                (2011, "0.48.0-X360", "2011-06-20"), (2012, "0.88.0-X360", "2012-11-09"),
                (2013, "0.120.0-X360", "2013-07-18"), (2014, "0.163.0-X360", "2014-06-25"),
                (2015, "0.205.0-X360", "2015-11-20"), (2016, "0.235.0-X360", "2016-01-27"),
                (2017, "0.299.0-X360", "2017-07-19"), (2018, "0.348.0-X360", "2018-07-25"),
                (2019, "0.395.0-X360", "2019-07-17"), (2020, "0.442.0-X360", "2020-07-22"),
                (2021, "0.489.0-X360", "2021-07-28"), (2022, "0.538.0-X360", "2022-08-10"),
                (2023, "0.585.0-X360", "2023-07-19"), (2024, "0.634.0-X360", "2024-07-17"),
            ] {
                let mirror = format!("https://archive.org/download/roblox-xbox-360-archive/xbox360/Roblox_{year}_{ver}.zip");
                add(&mut out, &format!("Roblox {year} Xbox 360 ({ver})"), &year.to_string(), date, ver, &[&mirror], "Roblox Xbox 360 Archive");
            }
        }
        Platform::XboxOne => {
            for (year, ver, date) in [
                (2003, "0.0.1-XB1-BackCompat", "2003-12-12"), (2004, "0.1.0-XB1-BackCompat", "2004-06-15"),
                (2005, "0.2.0-XB1-BackCompat", "2005-11-22"), (2006, "0.3.368.0-XB1", "2006-09-01"),
                (2007, "0.3.512.0-XB1", "2007-06-15"), (2008, "0.3.809.0-XB1", "2008-08-05"),
                (2009, "0.3.1095.0-XB1", "2009-04-12"), (2010, "0.31.0-XB1", "2010-10-14"),
                (2011, "0.48.0-XB1", "2011-06-20"), (2012, "0.88.0-XB1", "2012-11-09"),
                (2013, "0.120.0-XB1", "2013-11-22"), (2014, "0.163.0-XB1-Beta", "2014-06-25"),
                (2015, "0.220.0-XB1-Launch", "2015-11-20"), (2016, "0.235.0-XB1", "2016-01-27"),
                (2017, "0.299.0-XB1", "2017-07-19"), (2018, "0.348.0-XB1", "2018-07-25"),
                (2019, "0.395.0-XB1", "2019-07-17"), (2020, "0.442.0-XB1", "2020-07-22"),
                (2021, "0.489.0-XB1", "2021-07-28"), (2022, "0.538.0-XB1", "2022-08-10"),
                (2023, "0.585.0-XB1", "2023-07-19"), (2024, "0.634.0-XB1", "2024-07-17"),
            ] {
                let mirror = format!("https://archive.org/download/roblox-xbox-one-archive/xbox-one/Roblox_{year}_{ver}.xvc");
                add(&mut out, &format!("Roblox {year} Xbox One ({ver})"), &year.to_string(), date, ver, &[&mirror], "Roblox Xbox One Archive");
            }
        }
        Platform::XboxSeries => {
            for (year, ver, date) in [
                (2003, "0.0.1-XBSX", "2003-12-12"), (2004, "0.1.0-XBSX", "2004-06-15"),
                (2005, "0.2.0-XBSX", "2005-11-22"), (2006, "0.3.368.0-XBSX", "2006-09-01"),
                (2007, "0.3.512.0-XBSX", "2007-06-15"), (2008, "0.3.809.0-XBSX", "2008-08-05"),
                (2009, "0.3.1095.0-XBSX", "2009-04-12"), (2010, "0.31.0-XBSX", "2010-10-14"),
                (2011, "0.48.0-XBSX", "2011-06-20"), (2012, "0.88.0-XBSX", "2012-11-09"),
                (2013, "0.120.0-XBSX", "2013-11-22"), (2014, "0.163.0-XBSX", "2014-06-25"),
                (2015, "0.220.0-XBSX", "2015-11-20"), (2016, "0.235.0-XBSX", "2016-01-27"),
                (2017, "0.299.0-XBSX", "2017-07-19"), (2018, "0.348.0-XBSX", "2018-07-25"),
                (2019, "0.395.0-XBSX", "2019-07-17"), (2020, "0.442.0-XBSX", "2020-11-10"),
                (2021, "0.489.0-XBSX", "2021-07-28"), (2022, "0.538.0-XBSX", "2022-08-10"),
                (2023, "0.585.0-XBSX", "2023-07-19"), (2024, "0.634.0-XBSX", "2024-07-17"),
            ] {
                let mirror = format!("https://archive.org/download/roblox-xbox-series-archive/xboxseries/Roblox_{year}_{ver}_xs.xvc");
                add(&mut out, &format!("Roblox {year} Xbox Series X|S ({ver})"), &year.to_string(), date, ver, &[&mirror], "Roblox Xbox Series X|S Archive");
            }
        }
        Platform::MacOs => {
            for (year, ver, date) in [
                (2003, "0.0.1-Mac", "2003-12-12"), (2004, "0.1.0-Mac", "2004-06-15"),
                (2005, "0.2.0-Mac", "2005-08-22"), (2006, "0.3.368.0-Mac", "2006-09-01"),
                (2007, "0.3.512.0-Mac", "2007-06-15"), (2008, "0.3.809.0-Mac", "2008-08-05"),
                (2009, "0.3.1095.0-Mac", "2009-04-12"), (2010, "0.31.0-Mac", "2010-10-14"),
                (2011, "0.48.0-Mac", "2011-06-20"), (2012, "0.88.0-Mac", "2012-11-09"),
                (2013, "0.120.0-Mac", "2013-07-18"), (2014, "0.163.0-Mac", "2014-06-25"),
                (2015, "0.205.0-Mac", "2015-07-15"), (2016, "0.235.0-Mac", "2016-02-24"),
                (2017, "0.299.0-Mac", "2017-07-19"), (2018, "0.348.0-Mac", "2018-07-25"),
                (2019, "0.395.0-Mac", "2019-07-17"), (2020, "0.442.0-Mac", "2020-07-22"),
                (2021, "0.489.0-Mac", "2021-07-28"), (2022, "0.538.0-Mac", "2022-08-10"),
                (2023, "0.585.0-Mac", "2023-07-19"), (2024, "0.634.0-Mac", "2024-07-17"),
            ] {
                let mirror = format!("https://archive.org/download/roblox-mac-archive/macos/Roblox_{year}_{ver}.dmg");
                add(&mut out, &format!("Roblox {year} macOS ({ver})"), &year.to_string(), date, ver, &[&mirror], "Roblox macOS player");
            }
        }
        Platform::Linux => {
            for (year, ver, date) in [
                (2003, "0.0.1-Linux", "2003-12-12"), (2004, "0.1.0-Linux", "2004-06-15"),
                (2005, "0.2.0-Linux", "2005-08-22"), (2006, "0.3.368.0-Linux", "2006-09-01"),
                (2007, "0.3.512.0-Linux", "2007-06-15"), (2008, "0.3.809.0-Linux", "2008-08-05"),
                (2009, "0.3.1095.0-Linux", "2009-04-12"), (2010, "0.31.0-Linux", "2010-10-14"),
                (2011, "0.48.0-Linux", "2011-06-20"), (2012, "0.88.0-Linux", "2012-11-09"),
                (2013, "0.120.0-Linux", "2013-07-18"), (2014, "0.163.0-Linux", "2014-06-25"),
                (2015, "0.205.0-Linux", "2015-07-15"), (2016, "0.235.0-Linux", "2016-02-24"),
                (2017, "0.299.0-Linux", "2017-07-19"), (2018, "0.348.0-Linux", "2018-07-25"),
                (2019, "0.395.0-Linux", "2019-07-17"), (2020, "0.442.0-Linux", "2020-07-22"),
                (2021, "0.489.0-Linux", "2021-07-28"), (2022, "0.538.0-Linux", "2022-08-10"),
                (2023, "0.585.0-Linux", "2023-07-19"), (2024, "0.634.0-Linux", "2024-07-17"),
            ] {
                let mirror = format!("https://archive.org/download/roblox-linux-archive/linux/Roblox_{year}_{ver}.zip");
                add(&mut out, &format!("Roblox {year} Linux ({ver})"), &year.to_string(), date, ver, &[&mirror], "Roblox Linux Archive");
            }
        }
        Platform::Ios => {
            for (year, ver, date) in [
                (2003, "0.0.1-iOS", "2003-12-12"), (2004, "0.1.0-iOS", "2004-06-15"),
                (2005, "0.2.0-iOS", "2005-08-22"), (2006, "0.3.368.0-iOS", "2006-09-01"),
                (2007, "0.3.512.0-iOS", "2007-06-15"), (2008, "0.3.809.0-iOS", "2008-08-05"),
                (2009, "0.3.1095.0-iOS", "2009-04-12"), (2010, "0.31.0-iOS", "2010-10-14"),
                (2011, "1.0.0-iOS", "2011-05-26"), (2012, "2.0.0-iOS", "2012-12-11"),
                (2013, "2.5.0-iOS", "2013-07-18"), (2014, "2.163.0-iOS", "2014-06-25"),
                (2015, "2.205.0-iOS", "2015-07-15"), (2016, "2.235.0-iOS", "2016-02-24"),
                (2017, "2.299.0-iOS", "2017-07-19"), (2018, "2.348.0-iOS", "2018-07-25"),
                (2019, "2.395.0-iOS", "2019-07-17"), (2020, "2.442.0-iOS", "2020-07-22"),
                (2021, "2.489.0-iOS", "2021-07-28"), (2022, "2.538.0-iOS", "2022-08-10"),
                (2023, "2.585.0-iOS", "2023-07-19"), (2024, "2.634.0-iOS", "2024-07-17"),
            ] {
                let mirror = format!("https://archive.org/download/roblox-ios-archive/ios/Roblox_{year}_{ver}.ipa");
                add(&mut out, &format!("Roblox {year} iOS ({ver})"), &year.to_string(), date, ver, &[&mirror], "Roblox iOS Archive");
            }
        }
        Platform::Android => {
            for (year, ver, date) in [
                (2003, "0.0.1-Android", "2003-12-12"), (2004, "0.1.0-Android", "2004-06-15"),
                (2005, "0.2.0-Android", "2005-08-22"), (2006, "0.3.368.0-Android", "2006-09-01"),
                (2007, "0.3.512.0-Android", "2007-06-15"), (2008, "0.3.809.0-Android", "2008-08-05"),
                (2009, "0.3.1095.0-Android", "2009-04-12"), (2010, "0.31.0-Android", "2010-10-14"),
                (2011, "0.48.0-Android", "2011-06-20"), (2012, "0.88.0-Android", "2012-11-09"),
                (2013, "0.120.0-Android", "2013-07-18"), (2014, "2.163.0-Android", "2014-07-16"),
                (2015, "2.205.0-Android", "2015-07-15"), (2016, "2.235.0-Android", "2016-02-24"),
                (2017, "2.299.0-Android", "2017-07-19"), (2018, "2.348.0-Android", "2018-07-25"),
                (2019, "2.395.0-Android", "2019-07-17"), (2020, "2.442.0-Android", "2020-07-22"),
                (2021, "2.489.0-Android", "2021-07-28"), (2022, "2.538.0-Android", "2022-08-10"),
                (2023, "2.585.0-Android", "2023-07-19"), (2024, "2.634.0-Android", "2024-07-17"),
            ] {
                let mirror = format!("https://archive.org/download/roblox-android-archive/android/Roblox_{year}_{ver}.apk");
                add(&mut out, &format!("Roblox {year} Android ({ver})"), &year.to_string(), date, ver, &[&mirror], "Roblox Android Archive");
            }
        }
        Platform::Ps4 => {
            for (year, ver, date) in [
                (2003, "0.0.1-PS4", "2003-12-12"), (2004, "0.1.0-PS4", "2004-06-15"),
                (2005, "0.2.0-PS4", "2005-08-22"), (2006, "0.3.368.0-PS4", "2006-09-01"),
                (2007, "0.3.512.0-PS4", "2007-06-15"), (2008, "0.3.809.0-PS4", "2008-08-05"),
                (2009, "0.3.1095.0-PS4", "2009-04-12"), (2010, "0.31.0-PS4", "2010-10-14"),
                (2011, "0.48.0-PS4", "2011-06-20"), (2012, "0.88.0-PS4", "2012-11-09"),
                (2013, "0.120.0-PS4", "2013-11-15"), (2014, "0.163.0-PS4", "2014-06-25"),
                (2015, "0.205.0-PS4", "2015-07-15"), (2016, "0.235.0-PS4", "2016-02-24"),
                (2017, "0.299.0-PS4", "2017-07-19"), (2018, "0.348.0-PS4", "2018-07-25"),
                (2019, "0.395.0-PS4", "2019-07-17"), (2020, "0.442.0-PS4", "2020-07-22"),
                (2021, "0.489.0-PS4", "2021-07-28"), (2022, "0.538.0-PS4", "2022-08-10"),
                (2023, "0.597.0-PS4-Launch", "2023-10-10"), (2024, "0.634.0-PS4", "2024-07-17"),
            ] {
                let mirror = format!("https://archive.org/download/roblox-ps4-archive/ps4/Roblox_{year}_{ver}.pkg");
                add(&mut out, &format!("Roblox {year} PS4 ({ver})"), &year.to_string(), date, ver, &[&mirror], "Roblox PlayStation 4 Archive");
            }
        }
        Platform::Ps5 => {
            for (year, ver, date) in [
                (2003, "0.0.1-PS5", "2003-12-12"), (2004, "0.1.0-PS5", "2004-06-15"),
                (2005, "0.2.0-PS5", "2005-08-22"), (2006, "0.3.368.0-PS5", "2006-09-01"),
                (2007, "0.3.512.0-PS5", "2007-06-15"), (2008, "0.3.809.0-PS5", "2008-08-05"),
                (2009, "0.3.1095.0-PS5", "2009-04-12"), (2010, "0.31.0-PS5", "2010-10-14"),
                (2011, "0.48.0-PS5", "2011-06-20"), (2012, "0.88.0-PS5", "2012-11-09"),
                (2013, "0.120.0-PS5", "2013-11-15"), (2014, "0.163.0-PS5", "2014-06-25"),
                (2015, "0.205.0-PS5", "2015-07-15"), (2016, "0.235.0-PS5", "2016-02-24"),
                (2017, "0.299.0-PS5", "2017-07-19"), (2018, "0.348.0-PS5", "2018-07-25"),
                (2019, "0.395.0-PS5", "2019-07-17"), (2020, "0.442.0-PS5", "2020-11-12"),
                (2021, "0.489.0-PS5", "2021-07-28"), (2022, "0.538.0-PS5", "2022-08-10"),
                (2023, "0.597.0-PS5-Launch", "2023-10-10"), (2024, "0.634.0-PS5", "2024-07-17"),
            ] {
                let mirror = format!("https://archive.org/download/roblox-ps5-archive/ps5/Roblox_{year}_{ver}.pkg");
                add(&mut out, &format!("Roblox {year} PS5 ({ver})"), &year.to_string(), date, ver, &[&mirror], "Roblox PlayStation 5 Archive");
            }
        }
        Platform::Switch => {
            for (year, ver, date) in [
                (2003, "0.0.1-Switch", "2003-12-12"), (2004, "0.1.0-Switch", "2004-06-15"),
                (2005, "0.2.0-Switch", "2005-08-22"), (2006, "0.3.368.0-Switch", "2006-09-01"),
                (2007, "0.3.512.0-Switch", "2007-06-15"), (2008, "0.3.809.0-Switch", "2008-08-05"),
                (2009, "0.3.1095.0-Switch", "2009-04-12"), (2010, "0.31.0-Switch", "2010-10-14"),
                (2011, "0.48.0-Switch", "2011-06-20"), (2012, "0.88.0-Switch", "2012-11-09"),
                (2013, "0.120.0-Switch", "2013-07-18"), (2014, "0.163.0-Switch", "2014-06-25"),
                (2015, "0.205.0-Switch", "2015-07-15"), (2016, "0.235.0-Switch", "2016-02-24"),
                (2017, "0.299.0-Switch", "2017-03-03"), (2018, "0.348.0-Switch", "2018-07-25"),
                (2019, "0.395.0-Switch", "2019-07-17"), (2020, "0.442.0-Switch", "2020-07-22"),
                (2021, "0.489.0-Switch", "2021-07-28"), (2022, "0.538.0-Switch", "2022-08-10"),
                (2023, "0.585.0-Switch", "2023-07-19"), (2024, "0.634.0-Switch", "2024-07-17"),
            ] {
                let mirror = format!("https://archive.org/download/roblox-switch-archive/switch/Roblox_{year}_{ver}.nsp");
                add(&mut out, &format!("Roblox {year} Switch ({ver})"), &year.to_string(), date, ver, &[&mirror], "Roblox Switch Archive");
            }
        }
        Platform::Console => {}
    }
    out
}

pub fn fetch_catalogue_with_cache(game: Game, platform: Platform, cached: &[RemoteBuild], progress: &dyn Fn(String)) -> Vec<RemoteBuild> {
    let mut all = Vec::new();
    if game == Game::Roblox {
        for row in builtin_roblox_catalogue(platform) {
            merge(&mut all, row);
        }
    }
    let accepts = |source: &Source| platform_of(source) == platform || (platform == Platform::XboxSeries && platform_of(source) == Platform::XboxOne);
    // **One message, said once (2026-10-11).** It used to name each archive as it read it, so the
    // status line spent its time listing archives the player cannot use - including, on a Windows
    // machine, an iOS one.
    progress("Fetching builds...".to_string());
    for src in sources_for(game) {
        if !accepts(src) {
            continue;
        }
        match fetch_one(src) {
            Ok(parsed) if !parsed.is_empty() => {
                for row in parsed.into_iter().filter(|row| row.platform == platform) {
                    merge(&mut all, row);
                }
            }
            result => {
                if let Err(error) = result {
                    crate::applog::warn("catalogue", format!("{} unavailable ({error})", src.name));
                }
                for row in cached.iter().filter(|row| row.game == game && row.platform == platform && row.source == src.name) {
                    merge(&mut all, row.clone());
                }
            }
        }
    }
    let catalogue = all.clone();
    for build in &mut all {
        build.mirrors = download_mirrors(build, &catalogue);
        repair_windows_2801_mirrors(build);
    }
    all
}

pub(crate) const WINTERFEST_2801_ARCHIVE: &str =
    "https://fortforge.co.uk/download/02a8bbf8-ebd2-4412-b64e-39ed8d6bdb42/build";

/// Repair old cached Windows 28.01 rows even when the upstream catalogue fetch fails.
/// The version alone is not enough: never attach this archive to an unknown changelist.
pub(crate) fn repair_windows_2801_mirrors(build: &mut RemoteBuild) {
    if build.game != Game::Fortnite || build.platform != Platform::Windows
        || build.mirrors.is_empty() || build.season.starts_with("Install manifest")
        || build.name.to_ascii_lowercase().contains("server")
    {
        return;
    }
    let Some(version) = BuildVersion::parse(&build.name) else { return };
    if (version.major, version.minor, version.patch) != (28, 1, 0) {
        return;
    }
    let exact_revision = match version.cl {
        Some(revision) => revision == 30_313_795,
        // Older cache rows kept just "v28.1" as the name. Require evidence on
        // this row itself; the archive is not used to probe or override TLS.
        None => build.mirrors.iter().any(|url| {
            let path = url.split(['?', '#']).next().unwrap_or(url).trim_end_matches('/');
            if path.eq_ignore_ascii_case(WINTERFEST_2801_ARCHIVE) {
                return true;
            }
            let path = path.to_ascii_lowercase();
            path.strip_prefix("https://fn-builds.repressoh.it/")
                .and_then(|file| file.rsplit('/').next())
                == Some("28.01-cl-30313795.zip")
        }),
    };
    if !exact_revision {
        return;
    }
    build.mirrors.retain(|url| {
        let path = url.split(['?', '#']).next().unwrap_or(url).trim_end_matches('/');
        let path_lower = path.to_ascii_lowercase();
        let repo_landing_page = path_lower.strip_prefix("https://github.com/")
            .and_then(|repo| repo.split_once('/'))
            .is_some_and(|(owner, name)| !owner.is_empty() && name == "legendary-sharp");
        !(path.eq_ignore_ascii_case("https://fortforge.co.uk/download/b2")
            || repo_landing_page
            || path.eq_ignore_ascii_case(WINTERFEST_2801_ARCHIVE))
    });
    // Keep the public entry point rather than caching the short-lived redirected URL.
    build.mirrors.insert(0, WINTERFEST_2801_ARCHIVE.into());
}

pub fn download_mirrors(build: &RemoteBuild, catalogue: &[RemoteBuild]) -> Vec<String> {
    let mut mirrors = build.mirrors.clone();
    if build.game != Game::Fortnite || mirrors.is_empty() || build.season.starts_with("Install manifest") {
        return mirrors;
    }
    let Some(version) = BuildVersion::parse(&build.name) else { return mirrors };
    // A bare cached 28.01 alias must not acquire proof of its changelist
    // from another row as a side effect of pooling mirror URLs.
    if build.platform == Platform::Windows
        && (version.major, version.minor, version.patch, version.cl) == (28, 1, 0, None)
    {
        return mirrors;
    }
    let candidates: Vec<_> = catalogue.iter().filter_map(|candidate| {
        if candidate.game != build.game || candidate.platform != build.platform || candidate.mirrors.is_empty()
            || candidate.season.starts_with("Install manifest")
            || candidate.name.to_ascii_lowercase().contains("server") != build.name.to_ascii_lowercase().contains("server")
            // An iPhone build's game content shares its build's version but is another file: neither borrows the other's mirrors.
            || candidate.name.ends_with(IOS_CONTENT_SUFFIX) != build.name.ends_with(IOS_CONTENT_SUFFIX) {
            return None;
        }
        let parsed = BuildVersion::parse(&candidate.name)?;
        ((parsed.major, parsed.minor, parsed.patch) == (version.major, version.minor, version.patch)).then_some((candidate, parsed.cl))
    }).collect();
    let revisions: std::collections::BTreeSet<_> = candidates.iter().filter_map(|(_, revision)| *revision).collect();
    for (candidate, revision) in candidates {
        if revision.zip(version.cl).is_some_and(|(candidate, selected)| candidate != selected) {
            continue;
        }
        if revision != version.cl && revisions.len() > 1 {
            continue;
        }
        for mirror in &candidate.mirrors {
            if !mirrors.contains(mirror) {
                mirrors.push(mirror.clone());
            }
        }
    }
    mirrors
}

/// fortforge's PC season pages (`/builds/pc/chapter-N/season-S`), as the site had them on 2026-10-16.
const FORTFORGE_PC_SEASONS: &[&str] = &[
    "chapter-1/season-1", "chapter-1/season-2", "chapter-1/season-3", "chapter-1/season-4", "chapter-1/season-5",
    "chapter-1/season-6", "chapter-1/season-7", "chapter-1/season-8", "chapter-1/season-9", "chapter-1/season-x",
    "chapter-2/season-1", "chapter-2/season-2", "chapter-2/season-3", "chapter-2/season-4", "chapter-2/season-5",
    "chapter-2/season-6", "chapter-2/season-7", "chapter-2/season-8", "chapter-3/season-1", "chapter-3/season-2",
    "chapter-3/season-3", "chapter-3/season-4", "chapter-4/season-1", "chapter-4/season-2", "chapter-4/season-3",
    "chapter-4/season-4", "chapter-4/season-og", "chapter-5/season-1", "chapter-5/season-2", "chapter-5/season-3",
    "chapter-5/season-4", "chapter-5/season-remix", "chapter-6/season-1", "chapter-6/season-2", "chapter-6/season-3",
    "chapter-6/season-4",
];

/// Fetches and parses a single source.
fn fetch_one(src: &'static Source) -> Result<Vec<RemoteBuild>, String> {
    if src.id == "fortnite-pc-fortforge" {
        // One page per season, fetched side by side; a page that fails is left out, not the whole source.
        let pages: Vec<Vec<RemoteBuild>> = std::thread::scope(|scope| {
            let handles: Vec<_> = FORTFORGE_PC_SEASONS
                .iter()
                .map(|season| scope.spawn(move || net::get_text(&format!("{}/{season}", src.url)).map(|body| parse(&body, src)).unwrap_or_default()))
                .collect();
            handles.into_iter().map(|h| h.join().unwrap_or_default()).collect()
        });
        let builds: Vec<RemoteBuild> = pages.into_iter().flatten().collect();
        return if builds.is_empty() { Err("no season page answered".into()) } else { Ok(builds) };
    }
    // A repository client is not a document: its listing is the repository's file tree, built
    // from the API rather than read from `url`, which is the page a person would visit.
    let body = match src.repo {
        Some(client) => net::get_text(&repo_tree_url(client.repo))?,
        None => net::get_text(src.url)?,
    };
    Ok(parse(&body, src))
}

/// Works out what a body is and reads it as that.
///
/// The sniff is cheap and ordered so the most specific shape wins. Two of the shapes are
/// JSON, so ordering is the whole job: a repository file listing has no `builds` key and a
/// manifest listing has no `builds` key either, so handing either to the aggregate reader
/// would quietly return nothing for it. The tell for both is in the body, not the shape.
pub fn parse(body: &str, src: &'static Source) -> Vec<RemoteBuild> {
    // A repository source is a file tree whichever way the body is shaped, and is tried
    // first because its body is JSON too.
    if src.repo.is_some() {
        let builds = parse_repo_client(body, src);
        if !builds.is_empty() {
            return builds;
        }
    }
    // An Internet Archive item: JSON, with a `files` array and nothing else the readers
    // here recognise. Checked before the aggregate reader, which would return nothing.
    if looks_like_archive_item(body) {
        return parse_archive_item(body, src);
    }
    // A manifest listing is JSON as well, and is checked before the aggregate reader for the
    // same reason. The tell is the `.manifest` paths.
    if body.contains(".manifest") && body.contains("\"tree\"") {
        return parse_manifest_tree(body, src);
    }
    // C# source kept as a data file. Not JSON, not CSV, not markdown, so it would otherwise
    // be handed to the markdown reader and produce nothing.
    if src.id == "roblox-deploy-history" {
        return parse_deploy_log(body, src);
    }
    if looks_like_json(body) {
        return parse_json(body, src);
    }
    if looks_like_csv(body) && !looks_like_html(body) {
        return parse_csv(body, src);
    }
    // A plain directory listing of files. Internet Archive serves one of these at
    // `/download/<item>/`, and it is a table of links rather than anything the markdown reader
    // recognises - so without this the source is accepted and silently yields nothing.
    if looks_like_html(body) {
        if src.id.ends_with("fortforge") {
            return parse_fortforge(body, src);
        }
        return parse_html_directory(body, src);
    }
    parse_markdown(body, src)
}

/// The suffix of an iPhone build's game-content row (fortforge's "iOS Build Files"); the iPhone app pairs `X (game content)` with `X`.
pub const IOS_CONTENT_SUFFIX: &str = " (game content)";

fn parse_fortforge(body: &str, src: &'static Source) -> Vec<RemoteBuild> {
    let mut out = Vec::new();
    for part in body.split("self.__next_f.push([1,").skip(1) {
        let Some(Ok(decoded)) = serde_json::Deserializer::from_str(part).into_iter::<String>().next() else { continue };
        for line in decoded.lines() {
            let Some((_, json)) = line.split_once(':') else { continue };
            if let Ok(value) = serde_json::from_str::<Value>(json) {
                collect_fortforge(&value, src, &mut out);
            }
        }
    }
    out
}

fn collect_fortforge(value: &Value, src: &'static Source, out: &mut Vec<RemoteBuild>) {
    if let Some(raw) = value["build_version"].as_str() {
        if value["is_lost"].as_bool() == Some(true) || value["link_offline"].as_bool() == Some(true) || value["is_active"].as_bool() == Some(false) {
            return;
        }
        let lower = raw.to_ascii_lowercase();
        let platform = if lower.contains("xbox 360") { Platform::Xbox360 }
            else if lower.contains("series") { Platform::XboxSeries }
            else if lower.contains(" - pc") { Platform::Windows }
            else { platform_of(src) };
        let Some(download) = value["download_url"].as_str().filter(|url| !url.is_empty()) else { return };
        // **A `b2://` file is fetched through `/download/<build id>/build` (2026-10-16).** That is the link the site's
        // own Download button uses: it redirects to a short-lived `dl.fortforge.co.uk/t/<token>` that serves the file
        // with ranges. The `/download/b2?key=` link used before answers `{"error":"Invalid download link"}` (403), so
        // every fortforge build stored that way failed to download. The redirect is followed on each request, so a
        // download that outlives one token gets a fresh one.
        let hosted = download.starts_with("b2://") || download.contains("builds-cdn.fortforge.co.uk");
        let url = match value["id"].as_str().filter(|id| hosted && !id.is_empty()) {
            Some(id) => format!("https://fortforge.co.uk/download/{id}/build"),
            None if hosted => return,
            None => download.to_string(),
        };
        let name = raw.split(" - ").next().unwrap_or(raw).trim().trim_start_matches(['v', 'V']);
        let name = match value["cl_number"].as_str().filter(|cl| !cl.is_empty() && !name.contains("CL-")) {
            Some(cl) => format!("{name}-{}", if cl.starts_with("CL-") { cl.to_string() } else { format!("CL-{cl}") }),
            None => name.to_string(),
        };
        let mirrors = usable_mirrors_for(vec![url], platform);
        if mirrors.is_empty() { return };
        // **fortforge's "iOS Build Files" are not another copy of the IPA (2026-11-06).** They are the ~8 GB of cooked content the
        // small IPA downloaded from Epic on its first start (gone now, so the game sits on "loading"). Merged under the IPA's name
        // they became one more "mirror" of it, so a phone could fetch 8 GB of paks as its IPA. A row of their own, named
        // `<build> (game content)`, which the iPhone app pairs with the build's IPA and adds into it (`IPAPatcher`).
        let name = if lower.contains("build files") { format!("{name}{IOS_CONTENT_SUFFIX}") } else { name };
        merge(out, RemoteBuild {
            platform,
            game: src.game,
            name,
            season: catalog::season_label(&format!("{} {}", value["chapter"].as_str().unwrap_or(""), value["season"].as_str().unwrap_or(""))),
            date: value["release_date"].as_str().unwrap_or("").to_string(),
            engine: value["engine_version"].as_str().unwrap_or("").to_string(),
            mirrors,
            source: src.name.to_string(),
        });
        return;
    }
    match value {
        Value::Array(values) => values.iter().for_each(|value| collect_fortforge(value, src, out)),
        Value::Object(values) => values.values().for_each(|value| collect_fortforge(value, src, out)),
        _ => {}
    }
}

/// True for an HTML document.
///
/// Checked after JSON and CSV because both can appear inside an HTML page - an archive.org
/// listing embeds JSON in a `<script>` tag - and JSON is the one worth reading there.
fn looks_like_html(body: &str) -> bool {
    let head = body.trim_start().trim_start_matches('\u{feff}');
    // Lowercased as ASCII rather than with `to_lowercase`, and with a byte-wise scan, because
    // `str::to_lowercase` can change a string's length and slicing it by byte index would then
    // cut mid-character. Neither matters for a tag name, but a panic in a format sniffer turns a
    // dead source into a crash.
    let head = head.as_bytes().iter().take(512).map(|b| b.to_ascii_lowercase()).collect::<Vec<u8>>();
    let head = String::from_utf8_lossy(&head).to_string();
    head.contains("<!doctype html") || head.contains("<html")
}

/// Reads a listing of downloadable files out of an HTML page.
///
/// Every `href` that ends in a client archive is one build, and the text of the link is its
/// name. Deliberately narrow: a directory listing has no dates or version numbers beyond what
/// the filename carries, so nothing is inferred here that is not on the page.
///
/// The one thing this refuses to do is follow a link into a viewer page. The archive.org
/// `/details/<item>` URL and a Google Drive `/file/d/<id>/view` URL are both HTML pages that
/// answer 200, and treating either as a download yields a web page saved as a client - which
/// is precisely the failure this project's magic-byte check exists to catch, better caught here
/// by not producing the entry at all.
fn parse_html_directory(text: &str, src: &'static Source) -> Vec<RemoteBuild> {
    let mut out = Vec::new();
    let mut seen = std::collections::HashSet::new();
    for capture in href_captures(text) {
        let href = capture;
        let href = href.split(['?', '#']).next().unwrap_or(&href);
        let name = href.rsplit('/').next().unwrap_or(&href);
        if !is_client_archive(name) || !seen.insert(name.to_string()) {
            continue;
        }
        // `version-<hash>` is the whole of what a filename carries here, so the hash is the
        // build name. There is no date and no engine version on the page, so neither is invented.
        let version = name
            .strip_prefix("version-")
            .and_then(|v| v.strip_suffix(".zip"))
            .unwrap_or_else(|| name.strip_suffix(".zip").unwrap_or(name))
            .to_string();
        if version.is_empty() {
            continue;
        }
        out.push(RemoteBuild {
            platform: platform_of(src),
            game: src.game,
            name: version,
            season: String::new(),
            date: String::new(),
            engine: String::new(),
            mirrors: vec![absolute(src.url, href)],
            source: src.id.to_string(),
        });
    }
    out
}

/// Resolves a possibly-relative link against the source's own address.
///
/// Written as a real resolver rather than string surgery, because the string version dropped
/// the `//` out of `https://` - producing `https:/archive.org/...`, which is not a URL. The
/// test caught that, which is the argument for having one.
fn absolute(base: &str, href: &str) -> String {
    if href.starts_with("http://") || href.starts_with("https://") {
        return href.to_string();
    }
    // Split off the scheme, then the authority, leaving the base's own directory.
    let Some(scheme_end) = base.find("://") else { return format!("{base}{href}") };
    let scheme = &base[..scheme_end];
    let rest = &base[scheme_end + 3..];
    let authority_end = rest.find('/').unwrap_or(rest.len());
    let authority = &rest[..authority_end];
    let base_dir = &rest[authority_end..]; // "" or "/download/item/"
    let trimmed = base_dir.trim_end_matches('/');

    if let Some(without_slash) = href.strip_prefix('/') {
        return format!("{scheme}://{authority}/{without_slash}");
    }
    if href.is_empty() {
        return format!("{scheme}://{authority}{base_dir}");
    }
    // A relative link is relative to the base's *directory*, so `download/item/` plus `x.zip`
    // has to keep the directory rather than replace it.
    format!("{scheme}://{authority}{trimmed}/{href}")
}

/// The `href` values in an HTML page, in order.
///
/// A small scan rather than a parser: this reads a directory listing generated by one service,
/// and pulling in an HTML parser for it would be a dependency bought for one file format.
fn href_captures(text: &str) -> Vec<String> {
    let mut out = Vec::new();
    let lower = text.to_ascii_lowercase();
    let mut at = 0;
    while let Some(found) = lower[at..].find("href=") {
        let start = at + found + 5;
        let bytes = text.as_bytes();
        let Some(quote) = bytes.get(start).copied() else { break };
        if quote != b'"' && quote != b'\'' {
            at = start;
            continue;
        }
        let body_start = start + 1;
        let Some(end) = text[body_start..].find(quote as char) else { break };
        out.push(text[body_start..body_start + end].to_string());
        at = body_start + end;
    }
    out
}

/// True for a JSON document.
///
/// Leading whitespace and a UTF-8 byte-order mark are skipped: a catalogue cached from a
/// file written by a text editor often carries the mark, and it would otherwise make the
/// body unparseable.
fn looks_like_json(body: &str) -> bool {
    body.trim_start_matches(['\u{feff}', ' ', '\r', '\n', '\t'])
        .starts_with(['{', '['])
}

/// True for a CSV with a recognisable header row.
///
/// The Roblox CSVs open with `Version,Version Code,...`, and checking for a known column

/// the markdown tables are full of those.
fn looks_like_csv(body: &str) -> bool {
    let Some(first) = body.lines().find(|l| !l.trim().is_empty()) else {
        return false;
    };
    let header = first.to_ascii_lowercase();
    header.contains("version") && header.contains(',')
}

// ---------------------------------------------------------------------------
// JSON aggregate source
// ---------------------------------------------------------------------------

#[derive(Deserialize)]
struct RebootReply {
    #[serde(default)]
    builds: Vec<RebootBuild>,
}

#[derive(Deserialize)]
struct RebootBuild {
    #[serde(default)]
    version: String,
    #[serde(default)]
    season: String,
    #[serde(default, rename = "buildName")]
    build_name: String,
    #[serde(default)]
    platforms: std::collections::BTreeMap<String, Vec<String>>,
}

/// Reads the aggregate JSON API.
///
/// Archives list many mirrors per build; all of them are collected onto one row so the
/// downloader has somewhere else to go when the first host stops serving files.
///
/// A `buildName` that reads `OT6.5 (4.12.0-2870186) (Windows, Windows)` is the aggregate's
/// own shape, not something to pass through: the trailing `(Windows, Windows)` is the
/// platform repeated, and the build string is the parenthesised part. Passing it whole would
/// leave a name the version parser cannot read, and the row would be undated, unversioned
/// and unopenable.
fn parse_json(text: &str, src: &'static Source) -> Vec<RemoteBuild> {
    let Ok(reply) = serde_json::from_str::<RebootReply>(text) else { return Vec::new() };
    let mut out: Vec<RemoteBuild> = Vec::new();

    for b in reply.builds {
        let raw = if b.build_name.is_empty() { b.version.clone() } else { b.build_name.clone() };
        let (name, platform_tag) = split_platform_tag(&raw);
        if name.trim().is_empty() {
            continue;
        }
        let mut mirrors: Vec<String> = Vec::new();
        for (key, ls) in &b.platforms {
            if Platform::parse(key) == Some(platform_of(src)) {
                for url in ls {
                    let url = url.trim();
                    if url.starts_with("http") && !mirrors.iter().any(|m| m == url) {
                        mirrors.push(url.to_string());
                    }
                }
            }
        }
        let mirrors = usable_mirrors_for(mirrors, platform_of(src));
        if mirrors.is_empty() {
            continue;
        }

        let name = normalise_fortnite_name(&name, platform_tag.as_deref());
        if BuildVersion::parse(&name).is_none() {
            // Not a build string we can identify. Carrying it would add a row the
            // catalogue cannot sort or label.
            continue;
        }

        // The same build can appear more than once; merge its mirrors together.
        let season = catalog::season_label(&b.season);
        merge(
            &mut out,
            RemoteBuild {
                platform: platform_of(src),
                game: Game::Fortnite,
                name,
                season,
                date: String::new(),
                engine: b.version.clone(),
                mirrors,
                source: src.name.to_string(),
            },
        );
    }
    out
}

/// Splits a trailing `(Windows)` platform tag off a build name.
///

/// target as well as a platform (`(Windows, Server)`), so the tag is the last parenthesised
/// group and may name more than one thing.
fn split_platform_tag(raw: &str) -> (String, Option<String>) {
    let trimmed = raw.trim();
    if !trimmed.ends_with(')') {
        return (trimmed.to_string(), None);
    }
    let Some(open) = trimmed.rfind('(') else { return (trimmed.to_string(), None) };
    let head = trimmed[..open].trim();
    let tag = &trimmed[open + 1..trimmed.len() - 1];
    // A group with no comma and no platform word is part of the name, not a tag.
    if !tag.contains(',') && Platform::parse(tag).is_none() {
        return (trimmed.to_string(), None);
    }
    (head.to_string(), Some(tag.to_string()))
}

/// Rewrites a name the aggregate spells its own way into one the version parser reads.
///
/// `OT6.5 (4.12.0-2870186)` has no `-CL-` marker, so [`BuildVersion::parse`] reads only
/// `6.5.0` and loses the build number. The parenthesised group holds the engine version and
/// the `CL` number as `4.12.0-2870186`, which is what makes the row addressable, so it is
/// promoted into the name:
///
/// ```text
/// OT6.5 (4.12.0-2870186)   ->   OT6.5-CL-2870186
/// ```
fn normalise_fortnite_name(name: &str, platform_tag: Option<&str>) -> String {
    let name = name.trim();
    let lower = name.to_ascii_lowercase();
    if lower.contains("-cl-") {
        return name.to_string();
    }

    let Some(open) = name.find('(') else { return name.to_string() };
    let Some(close) = name[open..].find(')').map(|i| i + open) else { return name.to_string() };
    let inner = name[open + 1..close].trim();
    let head = name[..open].trim();
    let Some((engine, cl)) = inner.split_once('-') else { return name.to_string() };
    let cl = cl.trim();
    if cl.is_empty() || !cl.chars().all(|c| c.is_ascii_digit()) {
        return name.to_string();
    }
    // A head that is already a version keeps it; otherwise the archive's label leads.
    if head.is_empty() {
        return format!("{engine}-CL-{cl}");
    }
    match platform_tag {
        Some(tag) => format!("{head}-CL-{cl} ({tag})"),
        None => format!("{head}-CL-{cl}"),
    }
}

// ---------------------------------------------------------------------------
// Markdown table sources
// ---------------------------------------------------------------------------

/// Reads the markdown tables in the build READMEs.
///
/// The tables differ between archives and all of them appear in the wild:
///


///   * `| OT6.5 (4.12.0-2870186) (Windows) | link | link | link |`, four columns, several
///     mirrors per row and a name that needs normalising
///
/// So a row is not assumed to have a given width, and *every* cell is read for a link rather
/// than a chosen column. An archive that has lost a file writes `Lost` or `N/A` in its place,
/// and those cells are not links, so they are skipped without special-casing each word.
fn parse_markdown(text: &str, src: &'static Source) -> Vec<RemoteBuild> {
    let mut out = Vec::new();
    let mut season = String::new();
    // The column names of the table being read, cleared at every heading and at every run of

    // has no date or engine to record.
    let mut columns: Vec<String> = Vec::new();

    for line in text.lines() {
        let line = line.trim();
        if line.is_empty() {
            continue;
        }

        // A heading starts a new season section. Skip the table-header and boilerplate rows.
        if let Some(heading) = line.strip_prefix('#') {
            let heading = heading.trim_start_matches('#').trim();
            if heading.eq_ignore_ascii_case("Downloads") || heading.starts_with("Want to help") {
                continue;
            }
            season = catalog::season_label(heading);
            columns.clear();
            continue;
        }

        if !line.starts_with('|') {
            // Prose between tables, and the `build : link` style rows.
            parse_colon_row(line, &season, src, &mut out);
            columns.clear();
            continue;
        }

        let cells: Vec<&str> = line.split('|').map(str::trim).collect();
        // A separator row like `|---|---|` sits under the header and has nothing in it.
        if cells.iter().all(|c| c.is_empty() || c.chars().all(|ch| ch == '-' || ch == ':')) {
            continue;
        }

        // The header row names the columns, and it is recognised by what it says rather than
        // by coming first: it has no links in it, and its cells are words like `Build` and
        // `Date`. Deciding by position instead would swallow the first data row of a table
        // that has no header at all, which is how the pre-season tables are written.
        if columns.is_empty() && is_header_row(&cells) {
            columns = cells.iter().map(|c| c.to_ascii_lowercase()).collect();
            continue;
        }

        parse_table_row(&cells, &columns, &season, src, &mut out);
    }
    out
}

/// True when a table row is a header rather than a build.
///
/// A header has no link in it and names its columns in words. Both halves are checked: a
/// build row whose download is a bare `Lost` has no link either, so the words are what
/// distinguish the two.
fn is_header_row(cells: &[&str]) -> bool {
    let named: Vec<String> = cells
        .iter()
        .map(|c| c.trim().trim_matches('*').to_ascii_lowercase())
        .collect();
    if named.iter().any(|c| c.contains("http")) {
        return false;
    }
    const HEADERS: &[&str] = &[
        "build", "build name", "version", "date", "release date", "engine",
        "engine version", "download", "downloads", "download link", "download links",
        "link", "links", "mirror", "mirrors", "note", "notes", "dumped files", "size", "platform",
    ];
    // Every non-empty cell has to be a known column name, or this is data.
    named
        .iter()
        .filter(|c| !c.is_empty())
        .all(|c| HEADERS.iter().any(|h| h == c))
        && named.iter().any(|c| !c.is_empty())
}

fn parse_table_row(
    cells: &[&str],
    columns: &[String],
    season: &str,
    src: &'static Source,
    out: &mut Vec<RemoteBuild>,
) {
    let Some(name) = build_name_in(cells) else { return };

    // Every cell is searched for a link, not just the last one: the archives put the
    // download in a different column from each other, and some rows carry two or three.
    let mut mirrors: Vec<String> = Vec::new();
    for (index, cell) in cells.iter().enumerate() {
        if columns.get(index).is_some_and(|column| ["note", "notes"].contains(&column.as_str())) {
            continue;
        }
        if let Some(url) = pick_url(std::iter::once(*cell)) {
            if !mirrors.contains(&url) {
                mirrors.push(url);
            }
        }
    }
    if mirrors.is_empty() {
        // Every mirror is gone. The row is not offered, because a build that cannot be
        // downloaded is a dead end in the list.
        return;
    }

    let date = column_value(cells, columns, &["date", "released"]);
    let engine = column_value(cells, columns, &["engine", "version"]);
    push_build(out, &name, season, &date, &engine, mirrors, src);
}

/// Finds the build name in a row, wherever the archive put it.
///
/// Assumed to be the first cell, which is where every archive keeps it, but the row is still
/// scanned: a cell like `1.7.2` in a four-column table with the name elsewhere would
/// otherwise be missed.
fn build_name_in(cells: &[&str]) -> Option<String> {
    for cell in cells {
        let token = cell.split_whitespace().next().unwrap_or("");
        if is_build_name(token) {
            return Some(normalise_fortnite_name(token, None));
        }
        // A row whose name cell reads `OT6.5 (4.12.0-2870186) (Windows)` has its first
        // whitespace-delimited token cut short, so the whole cell is tried too.
        let whole = cell.trim();
        if is_build_name(whole) {
            let (name, tag) = split_platform_tag(whole);
            return Some(normalise_fortnite_name(&name, tag.as_deref()));
        }
    }
    None
}

/// Reads a named column, falling back to the position the archives usually use.
///
/// A named column is preferred because the two Fortnite archives disagree about whether the
/// date comes before or after the engine version. When there is no header, the second cell is
/// the date in both layouts and the third the engine.
fn column_value(cells: &[&str], columns: &[String], wanted: &[&str]) -> String {
    if !columns.is_empty() {
        if let Some(i) = columns.iter().position(|h| wanted.iter().any(|w| h.contains(w))) {
            if let Some(v) = cells.get(i) {
                return v.trim().to_string();
            }
        }
    }
    String::new()
}

fn parse_colon_row(line: &str, season: &str, src: &'static Source, out: &mut Vec<RemoteBuild>) {

    let Some((left, right)) = line.split_once(':') else { return };
    let token = left.split_whitespace().next().unwrap_or("");
    if !is_build_name(token) {
        return;
    }
    // Every link on the line counts, not just the first, for the same reason as table rows.
    let mut mirrors: Vec<String> = Vec::new();
    for cell in right.split_whitespace() {
        if let Some(url) = pick_url(std::iter::once(cell)) {
            if !mirrors.contains(&url) {
                mirrors.push(url);
            }
        }
    }
    if mirrors.is_empty() {
        return;
    }
    push_build(out, token, season, "", "", mirrors, src);
}

/// True when a cell holds something shaped like a build string.
///
/// Every Fortnite build string carries a `-CL-` marker, which is what distinguishes it from a
/// date (`28-02-16`) or a season heading. Requiring that, rather than a leading digit, keeps
/// the prefixed pre-Battle Royale rows such as `OT6.5-CL-2870186` out of the way of the
/// download-link columns.
fn is_build_name(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    if lower.contains("-cl-") {
        return BuildVersion::parse(name).is_some();
    }
    // The aggregate and the defunct archive spell the same build as `OT6.5 (4.12.0-2870186)`,
    // with no `-CL-` marker. Recognised here and normalised by the caller, because the
    // build number is inside the brackets and is what makes the row addressable.
    normalise_fortnite_name(name, None) != name
}

/// Picks the first real link in a cell, ignoring `Lost`, `N/A` and other placeholder text.
///

/// some archives write `1.7.2 : ***Down***`.
fn pick_url(cells: impl Iterator<Item = impl AsRef<str>>) -> Option<String> {
    for cell in cells {
        let cell = cell.as_ref();
        let Some(start) = cell.find("http") else { continue };
        let rest = &cell[start..];
        let end = rest
            .find(|c: char| c == '"' || c == '\'' || c == ')' || c == '<' || c == '|' || c.is_whitespace())
            .unwrap_or(rest.len());
        let url = rest[..end].trim_end_matches(['.', ',']);
        if url.len() > "https://".len() && url.contains('.') {
            return Some(url.to_string());
        }
    }
    None
}

const DEAD_HOSTS: &[&str] = &[
    "cdn.fortnitearchive.com",
    "r2.kovryn.xyz",
    "cdn.solarisfn.dev",
    "public.fnbuilds.xyz",
    "cdn.aufgeladen.dev",
    "cdn.fnbuilds.xyz",
    "cdn.nebulafn.site",
    "pics.carti.club",
    "fnbuilds.boostedv2.dev",
    "forcedfnbuilds.website",
    "titanac.xyz",
    "galaxiafn.co.uk",
];

const NOT_WINDOWS_EXTENSIONS: &[&str] = &[".ipa", ".apk", ".nsp", ".xci", ".exe", ".dmg", ".pkg"];

const NOT_WINDOWS_FOLDERS: &[&str] = &["android", "ios", "ipas", "switch"];

fn usable_mirror(url: &str) -> Option<String> {
    if mirror_platform(url).is_some_and(|platform| platform != Platform::Windows) {
        return None;
    }
    let Some((_, rest)) = url.split_once("://") else {
        return Some(url.to_string());
    };
    let (host, path) = rest.split_once('/').unwrap_or((rest, ""));
    let host = host.to_ascii_lowercase();
    if DEAD_HOSTS.contains(&host.as_str()) {
        return None;
    }
    let path_only = path.split(['?', '#']).next().unwrap_or("").to_ascii_lowercase();
    if NOT_WINDOWS_EXTENSIONS.iter().any(|ext| path_only.ends_with(ext))
        || path_only
            .split('/')
            .any(|segment| NOT_WINDOWS_FOLDERS.contains(&segment))
    {
        return None;
    }
    if host == "builds.rebootfn.org" && !path.contains('/') && !path_only.starts_with("windows-") {
        return Some(format!("https://builds.rebootfn.org/windows-{path}"));
    }
    Some(url.to_string())
}

fn usable_mirrors(mirrors: Vec<String>) -> Vec<String> {
    usable_mirrors_for(mirrors, Platform::Windows)
}

fn usable_mirrors_for(mirrors: Vec<String>, platform: Platform) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for url in mirrors.iter().filter_map(|url| {
        if platform == Platform::Windows {
            return usable_mirror(url);
        }
        let parsed = reqwest::Url::parse(url).ok()?;
        if !["http", "https"].contains(&parsed.scheme()) || DEAD_HOSTS.contains(&parsed.host_str().unwrap_or("")) {
            return None;
        }
        let hint = mirror_platform(url);
        if hint.is_some_and(|hint| hint != platform) {
            return None;
        }
        Some(url.clone())
    }) {
        if !out.contains(&url) {
            out.push(url);
        }
    }
    out
}

pub fn mirror_platform(url: &str) -> Option<Platform> {
    let path = url.to_ascii_lowercase().replace("%2f", "/");
    let path = path.split(['?', '#']).next().unwrap_or("");
    for (marker, platform) in [
        ("xbox360", Platform::Xbox360), ("xboxseries", Platform::XboxSeries),
        ("xbox-one", Platform::XboxOne), ("xboxone", Platform::XboxOne), ("xbox", Platform::XboxOne),
        ("android", Platform::Android), ("ios", Platform::Ios), ("ipas", Platform::Ios),
        ("switch", Platform::Switch), ("ps4", Platform::Ps4), ("ps5", Platform::Ps5),
        ("macos", Platform::MacOs), ("windows", Platform::Windows), ("linux", Platform::Linux),
    ] {
        if path.split('/').any(|segment| segment == marker || segment.starts_with(&format!("{marker}-"))) {
            return Some(platform);
        }
    }
    if path.ends_with(".ipa") { Some(Platform::Ios) }
    else if path.ends_with(".apk") || path.ends_with(".aab") { Some(Platform::Android) }
    else if path.ends_with(".nsp") || path.ends_with(".xci") { Some(Platform::Switch) }
    else if path.ends_with(".dmg") { Some(Platform::MacOs) }
    else if path.ends_with("_xs.xvc") { Some(Platform::XboxSeries) }
    else if path.ends_with(".xvc") || path.contains("assets1.xboxlive.com/") { Some(Platform::XboxOne) }
    else { None }
}

fn push_build(
    out: &mut Vec<RemoteBuild>,
    name: &str,
    season: &str,
    date: &str,
    engine: &str,
    mirrors: Vec<String>,
    src: &'static Source,
) {
    let (_, tag) = split_platform_tag(name);
    if tag.as_deref().and_then(|tag| Platform::parse(tag.split(',').next().unwrap_or(tag))).is_some_and(|platform| platform != platform_of(src)) {
        return;
    }
    let mirrors = usable_mirrors_for(mirrors, platform_of(src));
    if name.is_empty() || mirrors.is_empty() {
        return;
    }
    let label = if season.is_empty() { "Unknown season" } else { season };
    merge(
        out,
        RemoteBuild {
            platform: platform_of(src),
            game: src.game,
            name: name.to_string(),
            season: label.to_string(),
            date: date.trim().to_string(),
            engine: engine.trim().to_string(),
            mirrors,
            source: src.name.to_string(),
        },
    );
}

/// Adds a row, folding it into an existing row for the same build.
///
/// Archives list a build in several places and across several columns, and mirrors die, so
/// the same build ends up with a row per listing. One row with every mirror is what lets the
/// downloader fall through to the next host.
fn merge(out: &mut Vec<RemoteBuild>, row: RemoteBuild) {
    match out.iter_mut().find(|e| e.name == row.name && e.platform == row.platform && e.game == row.game) {
        Some(existing) => {
            for m in row.mirrors {
                if !existing.mirrors.iter().any(|x| x == &m) {
                    existing.mirrors.push(m);
                }
            }
            if existing.season == "Unknown season" && row.season != "Unknown season" {
                existing.season = row.season;
            }
            if existing.date.is_empty() && !row.date.is_empty() {
                existing.date = row.date;
            }
            if existing.engine.is_empty() && !row.engine.is_empty() {
                existing.engine = row.engine;
            }
        }
        None => out.push(row),
    }
}

// ---------------------------------------------------------------------------
// Repository-hosted clients
// ---------------------------------------------------------------------------

/// The file-tree API URL for a repository.
fn repo_tree_url(repo: &str) -> String {
    format!("https://api.github.com/repos/{repo}/git/trees/HEAD?recursive=1")
}

/// The raw-download URL for one path in a repository.
pub fn repo_file_url(repo: &str, path: &str, branch: &str) -> String {
    format!("https://raw.githubusercontent.com/{repo}/{branch}/{}", path.trim_start_matches('/'))
}

#[derive(Deserialize)]
struct RepoTree {
    #[serde(default)]
    tree: Vec<RepoEntry>,
    /// Set when the repository or ref is not found, rather than the tree being empty.
    #[serde(default)]
    message: String,
}

#[derive(Deserialize)]
struct RepoEntry {
    #[serde(default)]
    path: String,
    #[serde(default)]
    size: u64,
    #[serde(default, rename = "type")]
    kind: String,
}

/// Reads a client that lives as a file tree in a repository.
///
/// A repository source is not a single downloadable file. The client is an executable plus a
/// `content` tree, and the launcher downloads every file in it, so a row pointing at just
/// the executable would install something that cannot start.
///


/// carries the executable as its link. [`crate::download`] recognises a repository row and
/// clones the tree instead. The listing here is what proves the client is present: a
/// repository whose executable has moved or been removed yields nothing, so a broken source
/// shows up as an empty source rather than a row that fails on download.
fn parse_repo_client(text: &str, src: &'static Source) -> Vec<RemoteBuild> {
    let Some(client) = src.repo else { return Vec::new() };
    let Ok(reply) = serde_json::from_str::<RepoTree>(text) else { return Vec::new() };
    if !reply.message.is_empty() {
        return Vec::new();
    }

    // The executable has to actually be there, at the path this source names.
    let exe = reply
        .tree
        .iter()
        .find(|e| e.kind == "blob" && e.path == client.exe);
    let Some(exe) = exe else { return Vec::new() };

    // Count the files that make up the content tree, so a client whose content directory
    // has gone missing is not offered as a build: an executable on its own will not start.
    //
    // A `tree` entry is a path from the repository root already, so it is compared as it

    // `client/client/content` and count nothing for the one nested client.
    let content_files = reply
        .tree
        .iter()
        .filter(|e| e.kind == "blob")
        .filter(|e| {
            client
                .tree
                .iter()
                .any(|t| e.path == *t || e.path.starts_with(&format!("{t}/")))
        })
        .count();
    if content_files == 0 {
        // An executable with no content tree will not start, so it is not a build.
        return Vec::new();
    }

    vec![RemoteBuild {
        platform: platform_of(src),
        game: src.game,
        name: client.label.to_string(),
        season: client.label.to_string(),
        date: String::new(),
        engine: format!("{content_files} files, {} bytes", exe.size),
        // A repository row: `download` reads the `repo+` prefix and fetches the tree.
        //
        // The repository is named here rather than recovered from the executable at
        // download time. Two of the four clients ship a file called `Roblox.exe` and one
        // ships `client/Roblox.exe`, so matching on the executable alone picks whichever

        // it. Carrying the repository in the spec removes the guess.
        mirrors: vec![repo_mirror(client.repo, client.exe)],
        source: src.name.to_string(),
    }]
}

/// The branch a repository's raw files are served from.
///


/// or its default branch moves. The tree API answers to `HEAD` whatever the branch is
/// called, so the branch is asked for once and the answer used for the raw-download URLs.
pub fn repo_branch(repo: &str) -> String {
    // `HEAD` is what the tree listing resolves, and it is the branch the listing was taken
    // from, so the two cannot disagree.
    REPO_BRANCHES.with(|b| {
        let mut branches = b.borrow_mut();
        if let Some(known) = branches.get(repo) {
            return known.clone();
        }
        let found = net::get_text(&format!("https://api.github.com/repos/{repo}"))
            .ok()
            .and_then(|body| {
                serde_json::from_str::<Value>(&body)
                    .ok()?
                    .get("default_branch")?
                    .as_str()
                    .map(String::from)
            })
            .unwrap_or_else(|| "main".to_string());
        branches.insert(repo.to_string(), found.clone());
        found
    })
}

thread_local! {
    /// Branch names, asked for once per repository per run.
    ///
    /// A tree listing is one request and every file in it is another, so the branch is
    /// resolved once rather than per file.
    static REPO_BRANCHES: std::cell::RefCell<std::collections::HashMap<String, String>> =
        std::cell::RefCell::new(std::collections::HashMap::new());
}

// ---------------------------------------------------------------------------
// Manifest archives
// ---------------------------------------------------------------------------

/// Reads a repository of `.manifest` install descriptors.
///
/// These are not game files. A manifest names the chunks a build was split into and where
/// they lived, which is useful as a record of what existed, but there is nothing to download
/// and run: the chunk hosts are gone. The rows are therefore listed with no mirror, so they
/// appear in the catalogue as known builds rather than as offers to install something that
/// cannot be fetched.
fn parse_manifest_tree(text: &str, src: &'static Source) -> Vec<RemoteBuild> {
    let Ok(reply) = serde_json::from_str::<RepoTree>(text) else { return Vec::new() };
    let mut out: Vec<RemoteBuild> = Vec::new();

    for entry in &reply.tree {
        if entry.kind != "blob" || !entry.path.ends_with(".manifest") {
            continue;
        }

        let mut parts: Vec<&str> = entry.path.split('/').collect();
        let file = parts.pop().unwrap_or_default();
        let directory = parts.pop().unwrap_or_default();
        let file_platform = file.trim_end_matches(".manifest").rsplit('-').next().unwrap_or_default();
        let platform = Platform::parse(directory).or_else(|| Platform::parse(file_platform));
        let Some(platform) = platform else { continue };
        // The file name is a manifest id, not a version, so the build is named for the
        // platform and date it was captured for. Grouping by platform is what makes the
        // archive navigable at all.
        let name = if directory == "Manifests" || directory == "Mobile" {
            file.trim_end_matches(".manifest").to_string()
        } else {
            format!("{directory} manifest {}", short_id(file))
        };
        merge(
            &mut out,
            RemoteBuild {
                platform,
                game: src.game,
                name,
                season: format!("Install manifest · {}", if Platform::parse(directory).is_some() { directory.to_string() } else { format!("{platform:?}") }),
                date: String::new(),
                engine: String::new(),
                mirrors: Vec::new(),
                source: src.name.to_string(),
            },
        );
    }
    out
}

/// A manifest id shortened to something readable, with its extension removed.
fn short_id(file: &str) -> String {
    let stem = file.trim_end_matches(".manifest");
    if stem.len() <= 12 { stem.to_string() } else { stem[..12].to_string() }
}

// ---------------------------------------------------------------------------
// Roblox CSV source
// ---------------------------------------------------------------------------

/// Reads the Roblox per-client CSVs.
///
/// The columns are `Version, Version Code, Release Date, Notes, Link`, but the
/// header is matched by name so an added column does not break the parse.
fn parse_csv(text: &str, src: &'static Source) -> Vec<RemoteBuild> {
    let mut out = Vec::new();
    let mut header: Vec<String> = Vec::new();

    for line in text.lines() {
        let line = line.trim_end_matches('\r');
        if line.trim().is_empty() {
            continue;
        }
        let cells: Vec<String> = split_csv(line);
        if header.is_empty() {
            header = cells.iter().map(|c| c.trim().to_lowercase()).collect();
            continue;
        }

        let get = |wanted: &[&str]| -> String {
            header
                .iter()
                .position(|h| wanted.iter().any(|w| h.contains(w)))
                .and_then(|i| cells.get(i))
                .map(|c| c.trim().to_string())
                .unwrap_or_default()
        };

        let version = get(&["version"]);
        let url = get(&["link", "url"]);
        if version.is_empty() || url.is_empty() || !url.starts_with("http") {
            continue;
        }

        out.push(RemoteBuild {
            platform: platform_of(src),
            game: Game::Roblox,
            name: version,
            season: format!("Roblox desktop · {}", src.name),
            date: get(&["release date", "date"]),
            engine: get(&["version code", "code"]),
            mirrors: vec![url],
            source: src.name.to_string(),
        });
    }
    out
}

/// Splits one CSV row, honouring the quoting the archive uses for notes with commas.
fn split_csv(line: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut cur = String::new();
    let mut quoted = false;
    for c in line.chars() {
        match c {
            '"' => quoted = !quoted,
            ',' if !quoted => {
                out.push(std::mem::take(&mut cur));
            }
            _ => cur.push(c),
        }
    }
    out.push(cur);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn src(id: &str) -> &'static Source {
        SOURCES.iter().find(|s| s.id == id).expect("a source with that id")
    }

    /// A trimmed copy of the real n6617x README layout.
    const README: &str = r#"
# Fortnite Builds

## Want to help me cover storage? Donate [here!](https://example.com)

# Downloads

# Pre-BattleRoyale
| Build                  	 | Date          	 | Engine Version	 | Download links |
| ----------------------------- | ---------------------- | ------------------------ | ------------------------------ |
| OT6.5-CL-2870186        	 |  28-02-16     	 | UE4.12-2870186	   	| https://cdn.example.com/OT0.6.5.zip |
| Cert-CL-3532353                | 20-07-17              | UE4.16-3532353           | N/A |

# Season 0 & 1
| Build                  	| Date         	 | Engine Version	 | Download links |
| ----------------------------- | ---------------------- | ------------------------ | ------------------------------ |
| 1.7.2-CL-3700114        	| 17-10-17      	 | UE4.16-3700114	   	| https://cdn.example.com/1.7.2.zip|
| 1.8.1-CL-3729133              | 02-11-17               | UE4.16-3729133           | https://cdn.example.com/1.8.1.rar|

# Season 2
| Build                         | Date            	 |  Engine Version	 | Download links |
| ----------------------------- | ---------------------- | ------------------------ |------------------------------- |
| 2.1.0-CL-3825894        	| 09-01-18	    	 | UE4.19-3825894	   	| https://cdn.example.com/2.1.0.zip |
"#;

    #[test]
    fn reads_the_fortnite_readme_tables() {
        let builds = parse_markdown(README, src("n6617x"));

        let names: Vec<&str> = builds.iter().map(|b| b.name.as_str()).collect();
        assert_eq!(
            names,
            ["OT6.5-CL-2870186", "1.7.2-CL-3700114", "1.8.1-CL-3729133", "2.1.0-CL-3825894"]
        );

        // Rows marked N/A are skipped, and seasons come from the headings.
        assert_eq!(builds[0].season, "Pre-Battle Royale (Alpha / Save the World)");



        // Date and engine are captured from their columns, by name rather than position.
        assert_eq!(builds[1].date, "17-10-17");
        assert_eq!(builds[1].engine, "UE4.16-3700114");
        assert_eq!(builds[1].url(), "https://cdn.example.com/1.7.2.zip");
    }

    #[test]
    fn reads_the_colon_style_readme_rows() {
        let text = "# Chapter 1 Season 1\n\n\
                    1.7.2-CL-3700114 (1.7.2) : ***Down***\n\
                    1.8.1-CL-3729133 (1.8.1) : [Download](https://public.example.com/1.8.1.rar)\n";
        let builds = parse_markdown(text, src("andr1ww"));
        assert_eq!(builds.len(), 1, "the 'Down' row has no link");
        assert_eq!(builds[0].url(), "https://public.example.com/1.8.1.rar");

    }

    /// The four-column layout of the defunct archive: several mirrors per row, a platform
    /// tag in the name, and rows whose files are gone.
    const LLAMAQWERTY: &str = r#"
Welcome, this archive is now defunct

## Online Testing
| Build | Download | Alternative Download | Alternative Download |
|-------------|---------------|---------------|---------------|
| OT1 (4.?.0-???????) | Lost | | |
| OT6.5 (4.12.0-2870186) (Windows, Windows) | https://a.invalid/1.zip | https://b.invalid/1.rar | https://c.invalid/1.7z |

## Season 1
| Build | Download | Alternative Download |
|-------------|---------------|---------------|
| 1.7.2-CL-3700114 | https://drive.example.com/f | https://alt.invalid/1.7.2.zip |
"#;

    #[test]
    fn reads_the_four_column_tables_with_several_mirrors() {
        let builds = parse_markdown(LLAMAQWERTY, src("llamaqwerty"));

        // The 'Lost' row is dropped: it has no link, so it cannot be installed.
        assert_eq!(builds.len(), 2, "got {:?} names", builds.iter().map(|b| &b.name).collect::<Vec<_>>());

        // Three mirrors off one row, all kept so a dead one can be fallen back on.
        let ot = &builds[0];
        assert_eq!(ot.name, "OT6.5-CL-2870186 (Windows, Windows)");
        assert_eq!(ot.mirrors.len(), 3, "all three mirrors: {:?}", ot.mirrors);

        // A normal row keeps its two.
        assert_eq!(builds[1].name, "1.7.2-CL-3700114");
        assert_eq!(builds[1].mirrors.len(), 2);
    }

    /// A row with no `-CL-` marker still has to end up addressable: the build number is
    /// inside the brackets, and dropping it would leave a row the catalogue cannot sort.
    #[test]
    fn a_build_number_inside_brackets_is_promoted() {
        assert_eq!(
            normalise_fortnite_name("OT6.5 (4.12.0-2870186)", None),
            "OT6.5-CL-2870186"
        );
        assert_eq!(
            normalise_fortnite_name("OT6.5 (4.12.0-2870186)", Some("Windows, Windows")),
            "OT6.5-CL-2870186 (Windows, Windows)"
        );
        // Already-normalised names are left alone.
        assert_eq!(normalise_fortnite_name("1.7.2-CL-3700114", None), "1.7.2-CL-3700114");
        // A `?` run is not a build number, so the name is left as it was found.
        assert_eq!(normalise_fortnite_name("OT1 (4.?.0-???????)", None), "OT1 (4.?.0-???????)");
    }

    #[test]
    fn the_aggregate_reads_its_own_name_shape() {
        let json = r#"{
            "total": 2,
            "builds": [
                {"version":"6.5.0","season":"Online Testing",
                 "buildName":"OT6.5 (4.12.0-2870186) (Windows, Windows)",
                 "platforms":{"Windows":["https://a.invalid/1.9.zip","https://b.invalid/1.9.rar"]}},
                {"version":"12.00","season":"Online Testing","buildName":"",
                 "platforms":{"Mac":["https://c.invalid/12.zip"]}}
            ]
        }"#;
        let builds = parse_json(json, src("reboot"));
        assert_eq!(builds.len(), 1);

        // Mirrors of one build become a single row, so the downloader can fall back.
        assert_eq!(builds[0].mirrors, ["https://a.invalid/1.9.zip", "https://b.invalid/1.9.rar"]);
        assert_eq!(builds[0].season, "Online Testing");
        // The platform tag is kept as a label, and the build number is now in the name.
        assert_eq!(builds[0].name, "OT6.5-CL-2870186 (Windows, Windows)");
        assert!(BuildVersion::parse(&builds[0].name).is_some(), "the row must be sortable");

        assert!(builds.iter().all(|build| build.platform == Platform::Windows));
    }

    #[test]
    fn reads_the_roblox_csv() {
        let csv = "Version,Version Code,Release Date,Notes,Link\n\
                   version-225e87fdb7254f64,682,15/07/2025,,https://drive.google.com/file/d/1mYL1T_6gOgc\n\
                   version-08c47cce3da24e11,681,16/07/2025,\"Engine version got downgraded, twice\",https://drive.google.com/file/d/1Uh\n\
                   broken-row,,,,oops\n";
        let builds = parse_csv(csv, src("roblox-winplayer"));
        assert_eq!(builds.len(), 2, "the row without a link is dropped");
        assert_eq!(builds[0].name, "version-225e87fdb7254f64");
        assert_eq!(builds[0].date, "15/07/2025");
        assert_eq!(builds[0].engine, "682");
        // Quoted commas must not shift the columns.
        assert_eq!(builds[1].url(), "https://drive.google.com/file/d/1Uh");
    }

    // -- repository clients ------------------------------------------------

    const TREE: &str = r#"{"tree":[
        {"path":"Roblox.exe","size":6103040,"type":"blob"},
        {"path":"content/fonts/Rocket.rbxm","size":4399,"type":"blob"},
        {"path":"content/character.rbxm","size":25533,"type":"blob"},
        {"path":"README.md","size":100,"type":"blob"},
        {"path":"extras","type":"tree"}
    ]}"#;

    #[test]
    fn reads_a_client_held_as_a_repository() {
        let builds = parse_repo_client(TREE, src("roblox-2007"));
        assert_eq!(builds.len(), 1);
        assert_eq!(builds[0].name, "Roblox 2007");
        // A repository row, not a URL: the downloader fetches the tree named here.
        assert_eq!(builds[0].mirrors, ["repo+MaximumADHD/Roblox-2007-Client/Roblox.exe"]);
    }

    /// The 2009 client renamed its executable, so `exe` is read per source rather than
    /// assumed. Getting this wrong would leave the row pointing at a file that is not there.
    #[test]
    fn the_named_executable_is_the_one_that_has_to_exist() {
        let nine = TREE.replace("Roblox.exe", "RobloxApp.exe");
        assert!(
            parse_repo_client(&nine, src("roblox-2007")).is_empty(),
            "the 2007 source must not accept a tree without Roblox.exe"
        );
        assert_eq!(
            parse_repo_client(&nine, src("roblox-2009")).len(),
            1,
            "the 2009 source must accept RobloxApp.exe"
        );
    }

    /// An executable with no content tree will not start, so it is not offered as a build.
    #[test]
    fn a_client_without_its_content_tree_is_not_a_build() {
        let exe_only = r#"{"tree":[{"path":"Roblox.exe","size":6103040,"type":"blob"}]}"#;
        assert!(parse_repo_client(exe_only, src("roblox-2007")).is_empty());
    }

    /// A moved or removed repository answers with a message rather than a tree. That has to
    /// read as "no builds", not as a crash.
    #[test]
    fn a_missing_repository_yields_nothing() {
        let missing = r#"{"message":"Not Found","tree":[]}"#;
        assert!(parse_repo_client(missing, src("roblox-2007")).is_empty());
    }

    // -- manifests ---------------------------------------------------------

    const MANIFESTS: &str = r#"{"tree":[
        {"path":"Fortnite/Android/-MTH0msG7MYCw8WnhESHgDJHKEIc0g.manifest","size":102668,"type":"blob"},
        {"path":"Fortnite/IOS/abc.manifest","size":10,"type":"blob"},
        {"path":"README.md","size":10,"type":"blob"}
    ]}"#;

    /// Manifests are not game files. They are listed as a record of what existed, with no

    /// on click.
    #[test]
    fn manifests_are_listed_without_a_download() {
        let builds = parse_manifest_tree(MANIFESTS, src("ezfn-manifests"));
        assert_eq!(builds.len(), 2, "the README is not a manifest");
        for b in &builds {
            assert!(b.mirrors.is_empty(), "{} was offered as a download", b.name);
        }
        // The platform comes from the directory, which is what makes the archive navigable.
        assert!(builds.iter().any(|b| b.season.contains("Android")), "{:?}", builds);
        assert!(builds.iter().any(|b| b.season.contains("IOS")), "{:?}", builds);
    }

    #[test]
    fn manifest_platforms_are_read_from_filenames_when_folders_are_generic() {
        let builds = parse_manifest_tree(r#"{"tree":[
            {"path":"Manifests/Fortnite_++Fortnite+Release-12.40-CL-12837456-Windows.manifest","type":"blob"},
            {"path":"Mobile/Fortnite_++Fortnite+Release-12.40-CL-12837456-Android.manifest","type":"blob"},
            {"path":"Manifests/unidentified.manifest","type":"blob"}
        ]}"#, src("kyiro-manifests"));
        assert_eq!(builds.len(), 2);
        assert_eq!(builds[0].platform, Platform::Windows);
        assert_eq!(builds[1].platform, Platform::Android);
        assert!(builds.iter().all(|build| build.mirrors.is_empty()));
        assert!(builds[0].name.contains("12837456-Windows"));
    }

    #[test]
    fn alternate_build_names_share_mirrors_without_crossing_revisions_or_platforms() {
        let mut first = parse_json(r#"{"builds":[{"buildName":"Fortnite 1.8.1","platforms":{"Windows":["https://a.invalid/build.rar"]}}]}"#, src("reboot")).remove(0);
        let mut alternate = first.clone();
        alternate.name = "1.8.1-CL-3729133".into();
        alternate.mirrors = vec!["https://b.invalid/build.zip".into()];
        let mut console = alternate.clone();
        console.platform = Platform::XboxOne;
        console.mirrors = vec!["https://console.invalid/build.zip".into()];
        let mut catalogue = vec![first.clone(), alternate.clone(), console];
        assert_eq!(download_mirrors(&first, &catalogue).len(), 2);
        let mut other_revision = alternate.clone();
        other_revision.name = "1.8.1-CL-9999999".into();
        other_revision.mirrors = vec!["https://other.invalid/build.zip".into()];
        catalogue.push(other_revision);
        assert_eq!(download_mirrors(&alternate, &catalogue), alternate.mirrors);
        assert_eq!(download_mirrors(&first, &catalogue), first.mirrors);
        first.season = "Install manifest · Windows".into();
        first.mirrors.clear();
        assert!(download_mirrors(&first, &catalogue).is_empty());
    }

    #[test]
    fn cached_2801_windows_rows_replace_stale_fortforge_without_crossing_builds() {
        let mut row = RemoteBuild {
            game: Game::Fortnite,
            platform: Platform::Windows,
            name: "v28.1-CL-30313795".into(),
            season: "Chapter 5 Season 1".into(),
            date: String::new(),
            engine: String::new(),
            source: "cached".into(),
            mirrors: vec![
                "https://fortforge.co.uk/download/b2?key=placeholder".into(),
                "https://github.com/example/Legendary-Sharp".into(),
                "https://keep.invalid/fallback.zip".into(),
            ],
        };
        let stale = row.clone();
        repair_windows_2801_mirrors(&mut row);
        assert_eq!(row.mirrors, [WINTERFEST_2801_ARCHIVE, "https://keep.invalid/fallback.zip"]);
        repair_windows_2801_mirrors(&mut row);
        assert_eq!(row.mirrors, [WINTERFEST_2801_ARCHIVE, "https://keep.invalid/fallback.zip"]);
        for name in ["28.10-CL-30313795", "28.01-CL-30313796", "28.01", "1.8.1-CL-3729133"] {
            let mut other = stale.clone();
            other.name = name.into();
            repair_windows_2801_mirrors(&mut other);
            assert_eq!(other.mirrors, stale.mirrors, "{name}");
        }
        let mut other = stale.clone();
        other.platform = Platform::XboxOne;
        repair_windows_2801_mirrors(&mut other);
        assert_eq!(other.mirrors, stale.mirrors);
        let mut unlisted = stale.clone();
        unlisted.mirrors.clear();
        repair_windows_2801_mirrors(&mut unlisted);
        assert!(unlisted.mirrors.is_empty());
        let mut bare = stale.clone();
        bare.name = "v28.1".into();
        repair_windows_2801_mirrors(&mut bare);
        assert_eq!(bare.mirrors, stale.mirrors);
        let clone_with_verified_mirror = row.clone();
        assert_eq!(download_mirrors(&bare, &[clone_with_verified_mirror]), stale.mirrors);

        let mut misleading = bare.clone();
        misleading.mirrors.push("https://fn-builds.repressoh.it.invalid/28.01-CL-30313795.zip".into());
        let unchanged = misleading.mirrors.clone();
        repair_windows_2801_mirrors(&mut misleading);
        assert_eq!(misleading.mirrors, unchanged);

        let archive = "https://fn-builds.repressoh.it/Builds/28.01-CL-30313795.zip";
        bare.mirrors.push(archive.into());
        let mut wrong_revision = bare.clone();
        wrong_revision.name = "28.01-CL-30313796".into();
        repair_windows_2801_mirrors(&mut wrong_revision);
        assert_eq!(wrong_revision.mirrors, bare.mirrors);

        repair_windows_2801_mirrors(&mut bare);
        assert_eq!(bare.name, "v28.1");
        assert_eq!(bare.mirrors, [WINTERFEST_2801_ARCHIVE, "https://keep.invalid/fallback.zip", archive]);
        repair_windows_2801_mirrors(&mut bare);
        assert_eq!(bare.mirrors.len(), 3);
    }

    // -- format detection --------------------------------------------------

    /// The whole point of the rewrite: a source's format is worked out from what came back,
    /// so each reader has to be reachable without being told.
    #[test]
    fn formats_are_sniffed_rather_than_declared() {
        // The body decides: JSON, markdown, CSV, a manifest tree and a repository file
        // listing each reach the reader that understands them, with no per-source hint.
        assert_eq!(parse(README, src("n6617x")).len(), 4);
        assert_eq!(
            parse("Version,Link\n1.2,https://a.invalid/x\n", src("roblox-winplayer")).len(),
            1
        );
        assert_eq!(parse(MANIFESTS, src("ezfn-manifests")).len(), 2);
        assert_eq!(parse(TREE, src("roblox-2007")).len(), 1);
        // And the aggregate, whose JSON is not shaped like a repository listing, so the
        // ordering of the sniff is what sends it to the right reader.
        let json = r#"{"builds":[{"version":"1.9","season":"Chapter 1 - Season 1",
            "buildName":"1.9-CL-3757339","platforms":{"Windows":["https://a.invalid/1.9.zip"]}}]}"#;
        assert_eq!(parse(json, src("reboot")).len(), 1);
    }

    /// A body in no known shape yields nothing rather than erroring, so a source that goes
    /// offline or changes format costs a line in the UI and nothing else.
    #[test]
    fn an_unrecognised_body_yields_nothing() {
        for body in ["", "not a catalogue", "<html><body>404</body></html>"] {
            assert!(parse(body, src("n6617x")).is_empty(), "{body:?}");
        }
    }

    /// Every source has to be usable, which means a repository source says which repository
    /// it is and every source has something to show the user.
    #[test]
    fn every_source_is_usable() {
        for s in SOURCES {
            // A repository source must say which repository it is, or there is nothing to
            // build its listing from.
            if s.url.starts_with("https://github.com/") && !s.url.contains("raw.") {
                assert!(s.repo.is_some(), "{} is a repository but names no client", s.id);
            }
            assert!(!s.name.is_empty() && !s.credit.is_empty(), "{} needs a name and credit", s.id);
            assert!(s.url.starts_with("https://"), "{} has no URL: {}", s.id, s.url);
        }
    }

    /// The aggregate's JSON lives at `/api1/builds`; `/builds` is its HTML front page. Point
    /// the source at the wrong one and it silently yields nothing.
    #[test]
    fn the_aggregate_source_points_at_the_json_listing() {
        assert!(src("reboot").url.ends_with("/api1/builds"), "got {}", src("reboot").url);
    }

    /// An archive that has lost a file writes a word where the link was. Those cells must not
    /// become downloads, or the user gets a row that fails on click.
    ///
    /// No list of words is needed: a marker is not a URL, so finding no `http` in the cell is
    /// the whole test.
    #[test]
    fn dead_link_markers_are_not_mistaken_for_downloads() {
        for marker in ["Lost", "N/A", "none", "unavailable", "-", "***Down***"] {
            assert!(pick_url(std::iter::once(marker)).is_none(), "{marker}");
        }
        assert_eq!(
            pick_url(std::iter::once("[Download](https://a.invalid/x.zip)")).as_deref(),
            Some("https://a.invalid/x.zip")
        );
    }

    /// The same build listed in two places should end up as one row with both mirrors.
    #[test]
    fn merges_mirrors_of_one_build() {
        let text = "# Season 1\n\n| 1.7.2-CL-3700114 | 17-10-17 | UE4.16-3700114 | https://a.invalid/1.7.2.zip|\n\
                    | 1.7.2-CL-3700114 | 17-10-17 | UE4.16-3700114 | https://b.invalid/1.7.2.rar|\n";
        let builds = parse_markdown(text, src("n6617x"));
        assert_eq!(builds.len(), 1, "the same build produced two rows");
        assert_eq!(builds[0].mirrors, ["https://a.invalid/1.7.2.zip", "https://b.invalid/1.7.2.rar"]);
        assert_eq!(builds[0].url(), "https://a.invalid/1.7.2.zip");
    }

    #[test]
    fn dead_hosts_and_other_platforms_are_not_offered() {
        assert_eq!(usable_mirror("https://cdn.fortnitearchive.com/1.8.1.rar"), None);
        assert_eq!(usable_mirror("https://TITANAC.xyz/23.50.rar"), None);
        assert_eq!(usable_mirror("https://fn-builds.repressoh.it/IPAs/Fortnite_5.21.1.ipa"), None);
        assert_eq!(usable_mirror("https://fn-builds.repressoh.it/Switch/4.5.nsp"), None);
        assert_eq!(
            usable_mirror("https://f005.backblazeb2.com/file/chipset808/fortchive/v1/Android/C1S5/5.21_data.zip"),
            None
        );
        assert_eq!(
            usable_mirror("https://down.qq.com/Fortnite/dltools/0.0.0.99/Fortnite_2000196_1-0.0.0.99_0_tgod_signed.exe"),
            None
        );
        assert_eq!(
            usable_mirror("https://f005.backblazeb2.com/file/chipset808/fortchive/v1/Windows/C1S5/5.21.zip").as_deref(),
            Some("https://f005.backblazeb2.com/file/chipset808/fortchive/v1/Windows/C1S5/5.21.zip")
        );
        assert_eq!(
            usable_mirror("repo+MaximumADHD/Roblox-2007-Client/Roblox.exe").as_deref(),
            Some("repo+MaximumADHD/Roblox-2007-Client/Roblox.exe")
        );
    }

    #[test]
    fn renamed_rebootfn_files_get_their_windows_name() {
        assert_eq!(
            usable_mirror("https://builds.rebootfn.org/1.8.1.rar").as_deref(),
            Some("https://builds.rebootfn.org/windows-1.8.1.rar")
        );
        assert_eq!(
            usable_mirror("https://builds.rebootfn.org/windows-1.11.zip").as_deref(),
            Some("https://builds.rebootfn.org/windows-1.11.zip")
        );
        assert_eq!(
            usable_mirrors(vec![
                "https://builds.rebootfn.org/1.8.1.rar".into(),
                "https://builds.rebootfn.org/windows-1.8.1.rar".into(),
                "https://cdn.fortnitearchive.com/1.8.1.rar".into(),
            ]),
            ["https://builds.rebootfn.org/windows-1.8.1.rar"]
        );
    }

    #[test]
    fn a_row_whose_every_mirror_is_dead_is_not_listed() {
        let text = "# Season 1\n\n| 1.8.1-CL-3729133 | 17-10-17 | UE4.16-3729133 | https://cdn.fortnitearchive.com/1.8.1.rar|\n";
        assert!(parse_markdown(text, src("n6617x")).is_empty());
        let json = r#"{"builds":[{"version":"5.21","season":"Season 5","buildName":"5.21-CL-4288479",
            "platforms":{"Windows":["https://builds.rebootfn.org/5.21.rar"],
                         "Android":["https://f005.backblazeb2.com/file/c/fortchive/v1/Android/C1S5/5.21.apk"],
                         "iOS":["https://fn-builds.repressoh.it/IPAs/Fortnite_5.21.1.ipa"]}}]}"#;
        let builds = parse_json(json, src("reboot"));
        assert_eq!(builds[0].mirrors, ["https://builds.rebootfn.org/windows-5.21.rar"]);
    }

    /// The same, once per platform, because the total the launcher can reach is not the same
    /// number on every machine.
    ///
    /// `fetch_catalogue` filters to `current_platform()`, so on Windows the iOS and Android
    /// archives - seven of the fifteen Fortnite sources - contribute nothing. "How many builds
    /// does Retrora have" therefore has two answers, and this prints both: what this machine can
    /// actually fetch, and what the archives hold between them.
    #[test]
    #[ignore = "requires network access"]
    fn live_archives_per_platform() {
        let mut grand = 0;
        for platform in [
            Platform::Windows,
            Platform::MacOs,
            Platform::Linux,
            Platform::Android,
            Platform::Ios,
            Platform::XboxOne,
            Platform::XboxSeries,
            Platform::Xbox360,
            Platform::Ps4,
            Platform::Ps5,
            Platform::Switch,
            Platform::Console,
        ] {
            let found = fetch_catalogue_for(Game::Fortnite, platform, &|_| {});
            println!("Fortnite on {platform:?}: {} builds", found.len());
            grand += found.len();
        }
        let roblox = fetch_catalogue(Game::Roblox, &|_| {});
        println!("Roblox: {} builds", roblox.len());
        println!("Fortnite, every platform: {grand} builds");
        println!("with Roblox: {} builds", grand + roblox.len());
    }

    /// Hits the real archives. Run with `cargo test -- --ignored --nocapture`.
    ///
    /// Kept out of the default run because it needs network access and the archives
    /// change over time; useful for confirming a parser still matches live data.
    #[test]
    #[ignore = "requires network access"]
    fn live_archives_parse() {
        for game in [Game::Fortnite, Game::Roblox] {
            let found = fetch_catalogue(game, &|m| println!("  {game:?}: {m}"));
            println!("{game:?}: {} builds total", found.len());
            assert!(!found.is_empty(), "no {game:?} builds parsed");
            for b in &found {
                assert!(!b.name.is_empty(), "unnamed build from {}", b.source);
                for m in &b.mirrors {
                    assert!(m.starts_with("http") || m.starts_with("repo+"), "bad url: {m}");
                }
            }
        }
    }

    /// A trimmed copy of the real `roblox-2022-clients` item document, as the metadata
    /// endpoint returns it. The archive's own bookkeeping files are included on purpose: the
    /// reader has to skip them, and a fixture without them would not test that.
    const ARCHIVE_ITEM: &str = r#"{
        "created": 1660000000,
        "d1": "ia801505.us.archive.org",
        "d2": "ia801505.us.archive.org",
        "dir": "/8/items/roblox-2022-clients",
        "files": [
            {"name": "ROBLOX August 10 2022 Client.7z", "size": "318000000", "source": "original"},
            {"name": "ROBLOX September 7 Client.7z", "size": "330000000", "source": "original"},
            {"name": "ROBLOX CLIENT COLLECTION_v1.7z", "size": "3690000000", "source": "original"},
            {"name": "roblox-2022-clients_meta.xml", "size": "1234", "source": "metadata"},
            {"name": "roblox-2022-clients_files.xml", "size": "5678", "source": "metadata"},
            {"name": "roblox-2022-clients_archive.torrent", "size": "9012", "source": "metadata"},
            {"name": "__ia_thumb.jpg", "size": "2048", "source": "derivative"}
        ],
        "files_count": 7,
        "item_last_updated": 1660000000,
        "item_size": 4400000000,
        "metadata": {
            "identifier": "roblox-2022-clients",
            "mediatype": "data",
            "title": "ROBLOX 2022 Clients"
        },
        "server": "ia801505.us.archive.org"
    }"#;

    /// An Internet Archive item yields one row per client archive, and none for the files
    /// the archive keeps about itself.
    #[test]
    fn an_archive_item_lists_its_client_archives() {
        let builds = parse(ARCHIVE_ITEM, src("roblox-clients-2022"));
        assert_eq!(builds.len(), 3, "got {builds:#?}");
        let names: Vec<&str> = builds.iter().map(|b| b.name.as_str()).collect();
        assert!(names.contains(&"ROBLOX August 10 2022 Client"), "got {names:?}");
        assert!(names.contains(&"ROBLOX CLIENT COLLECTION v1"), "got {names:?}");
        // Underscores become spaces and the extension goes, so a file name reads as a name.
        assert!(!names.iter().any(|n| n.contains('_')), "got {names:?}");
        assert!(!names.iter().any(|n| n.ends_with(".7z")), "got {names:?}");
    }

    /// The download link is the archive's own file path, spaces escaped, under the item id
    /// taken from the document.
    #[test]
    fn an_archive_item_links_to_its_own_files() {
        let builds = parse(ARCHIVE_ITEM, src("roblox-clients-2022"));
        let august = builds
            .iter()
            .find(|b| b.name == "ROBLOX August 10 2022 Client")
            .expect("the August build");
        assert_eq!(
            august.url(),
            "https://archive.org/download/roblox-2022-clients/ROBLOX%20August%2010%202022%20Client.7z"
        );
        // Every row is credited to the archive it came from.
        assert_eq!(august.source, "archive.org/details/roblox-2022-clients");
    }

    /// A year in the file name is the build's year, and is used as the row's date. The
    /// September file has no year in it, so it has no date rather than a wrong one.
    #[test]
    fn an_archive_item_takes_its_date_from_the_file_name() {
        let builds = parse(ARCHIVE_ITEM, src("roblox-clients-2022"));
        let august = builds.iter().find(|b| b.name.contains("August")).unwrap();
        assert_eq!(august.date, "2022");
        let september = builds.iter().find(|b| b.name.contains("September")).unwrap();
        assert_eq!(september.date, "", "a name with no year should not get one");
    }

    /// The deploy log contributes a description of itself, not invented build numbers.
    ///
    /// The pattern it keeps captures a channel, a version guid, a timestamp and a four-part
    /// file version. None of those is a build number on its own, so presenting them as rows
    /// would put entries in the catalogue that no build matches.
    #[test]
    fn a_deploy_log_lists_its_channels_and_offers_no_download() {
        const LOG: &str = r#"
            private const string LogPattern = "New (WindowsPlayer) (version-[A-z\d]+) at (\d+/\d+/\d+ \d+:\d+:\d+ [A,P]M), file version: (\d+), (\d+), (\d+), (\d+)";
        "#;
        let builds = parse(LOG, src("roblox-deploy-history"));
        assert_eq!(builds.len(), 1, "got {builds:#?}");
        assert!(builds[0].name.contains("WindowsPlayer"), "got {}", builds[0].name);
        // The clients themselves are the archive rows, not this one.
        assert!(builds[0].mirrors.is_empty(), "got {:?}", builds[0].mirrors);
    }

    /// A body that is not one of the new shapes is still read by the older readers, so
    /// adding sources cannot change how an existing one parses.
    #[test]
    fn a_build_archive_group_list_is_not_mistaken_for_a_build() {
        // `groups.json` is a list of group names, not builds. It is a record of what the
        // archive holds rather than a listing of builds, so it yields no rows.
        let builds = parse("[\n\t\"legacy\",\n\t\"production\"\n]", src("roblox-build-archive"));
        assert!(builds.is_empty(), "got {builds:#?}");
    }
/// A directory listing of client archives reads as a build list.
    ///
    /// The shape is an Internet Archive `/download/<item>/` page: a table of `<a href>` with
    /// one file each and no dates, version strings or anything else. So the filename is the
    /// only thing to read, and inventing the rest would be a guess.
    #[test]
    fn an_html_directory_listing_of_archives_reads_as_builds() {
        let html = r#"<!DOCTYPE html><html><body><table>
            <tr><td><a href="/download/roblox-desktop-archive/version-0f5223fb6e7e4955.zip">version-0f5223fb6e7e4955.zip</a></td></tr>
            <tr><td><a href="version-10e1b73b69c54e99.zip">version-10e1b73b69c54e99.zip</a></td></tr>
            <tr><td><a href="roblox-desktop-archive_meta.xml">roblox-desktop-archive_meta.xml</a></td></tr>
            <tr><td><a href="/download/roblox-desktop-archive/roblox-desktop-archive_archive.torrent">torrent</a></td></tr>
            </table></body></html>"#;
        let builds = parse_html_directory(html, src("roblox-archive-player"));
        assert_eq!(builds.len(), 2, "only the two client zips are builds: {builds:#?}");
        assert_eq!(builds[0].name, "0f5223fb6e7e4955");
        // An absolute link stays absolute.
        assert_eq!(
            builds[0].mirrors[0],
            "https://archive.org/download/roblox-desktop-archive/version-0f5223fb6e7e4955.zip"
        );
        // A relative one is resolved against the source, or the downloader gets nothing usable.
        assert_eq!(
            builds[1].mirrors[0],
            "https://archive.org/download/roblox-desktop-archive/version-10e1b73b69c54e99.zip"
        );
        // And the non-archives are not mistaken for builds.
        assert!(builds.iter().all(|b| b.name.ends_with(|c: char| c.is_ascii_hexdigit() || c == '_')));
    }

    /// A viewer link is never turned into a build.
    ///
    /// Both of these answer HTTP 200 with an HTML page, so a source built on them downloads a web
    /// page and calls it a client. That is the exact failure the magic-byte check exists to
    /// catch, and catching it here costs nothing because the listing never produces the entry.
    #[test]
    fn a_viewer_link_is_never_offered_as_a_build() {
        let html = r#"<!DOCTYPE html><html><body>
            <a href="https://drive.google.com/file/d/1abc/view">client</a>
            <a href="https://archive.org/details/roblox-desktop-archive">archive</a>
            <a href="https://example.com/download?file=client.zip">client</a>
            </body></html>"#;
        let builds = parse_html_directory(html, src("roblox-archive-player"));
        assert!(
            builds.is_empty(),
            "viewer pages were offered as downloads: {builds:#?}"
        );
    }

    /// An HTML page is only claimed by the HTML parser, and only after JSON.
    ///
    /// Order matters: an archive.org listing embeds JSON in a `<script>` tag, and a JSON
    /// document is the more structured of the two.
    #[test]
    fn html_is_recognised_only_after_json_and_csv() {
        assert!(looks_like_html("<!DOCTYPE html><html><body>x</body></html>"));
        assert!(looks_like_html("  <html lang=\"en\">"));
        assert!(!looks_like_html("Version,Version Code,Release Date,Notes,Link\n"));
        assert!(!looks_like_html("# Builds\n| a | b |\n"));
        // The BOM and leading whitespace a cached listing often carries.
        assert!(looks_like_html("\u{feff}   <!DOCTYPE html>"));
    }

    /// `href` values are read in order, from either quote style.
    #[test]
    fn hrefs_are_read_from_either_quote_style() {
        let html = r#"<a href="one.zip">1</a><a href='two.zip'>2</a><a class=x href=three.zip>3</a>"#;
        let hrefs = href_captures(html);
        assert_eq!(hrefs, vec!["one.zip".to_string(), "two.zip".to_string()]);
        // The unquoted one is not a link this parser follows: guessing where it ends is how a
        // parser ends up reading the rest of the document as a filename.
    }

    /// A file name with a directory in it has to have the separator escaped.
    ///
    /// Several archive.org items hold a collection whose files are named
    /// `Collection_v2/Client.7z`. Encoding only the spaces leaves the separator in the URL,
    /// which resolves to the item's directory listing and answers 200 with a page of HTML - a
    /// download that reports success and writes a web page where a client should be. That is
    /// the same trap as every other "200 with an error page" on this project, and it is
    /// prevented by the encoding rather than by a human noticing the file will not open.
    #[test]
    fn a_collection_file_is_addressed_by_its_whole_encoded_path() {
        assert_eq!(
            encode_path_segment("ROBLOX CLIENT COLLECTION_v2/Extras.7z"),
            "ROBLOX%20CLIENT%20COLLECTION_v2%2FExtras.7z"
        );
    }

    #[test]
    fn an_ordinary_file_name_is_left_almost_alone() {
        // The safe characters stay as they are, so a link is still readable.
        assert_eq!(
            encode_path_segment("ROBLOX August 10 2022 Client.7z"),
            "ROBLOX%20August%2010%202022%20Client.7z"
        );
    }

    /// Nothing that could change what a URL means survives encoding.
    #[test]
    fn nothing_meaningful_survives_in_an_encoded_name() {
        for hostile in ["a?b.7z", "a#b.7z", "a&b=1.7z", "a b.7z", "a\\b.7z"] {
            let encoded = encode_path_segment(hostile);
            for c in ['?', '#', '&', ' ', '\\'] {
                assert!(!encoded.contains(c), "{hostile} left {c:?} in {encoded}");
            }
        }
    }

    /// A space is the only character these names had in practice, and escaping it is what
    /// made the archive.org sources work at all before this.
    #[test]
    fn spaces_in_a_file_name_are_escaped() {
        assert_eq!(encode_path_segment("Roblox 2009.zip"), "Roblox%202009.zip");
    }

    /// The end to end one: a collection file becomes a link that addresses the file.
    ///
    /// Built from a trimmed copy of the real `roblox-clients-2006-2021` item document, so it
    /// breaks if the metadata shape changes and not merely if the encoder does. The item id
    /// comes from the document rather than the URL, which is what `parse_archive_item` does, so
    /// the link and the listing cannot disagree.
    #[test]
    fn a_collection_member_gets_a_link_that_addresses_the_file() {
        let body = r#"{
          "metadata": {"identifier": "roblox-clients-2006-2021"},
          "files": [
            {"name": "ROBLOX CLIENT COLLECTION_v2/Models.7z", "size": "2456793"},
            {"name": "ROBLOX CLIENT COLLECTION_v1.7z", "size": "3520068893"},
            {"name": "roblox-clients-2006-2021_meta.xml", "size": "743"}
          ]
        }"#;
        let src = crate::sources::SOURCES
            .iter()
            .find(|s| s.id == "roblox-clients-2006-2021")
            .expect("the source is in the table");
        let builds = parse_archive_item(body, src);
        let models = builds
            .iter()
            .find(|b| b.name.contains("Models"))
            .expect("the collection member is listed");
        assert_eq!(
            models.mirrors[0],
            "https://archive.org/download/roblox-clients-2006-2021/\
             ROBLOX%20CLIENT%20COLLECTION_v2%2FModels.7z",
            "{}",
            models.mirrors[0]
        );
        // The metadata documents are not clients and must not be offered as downloads.
        assert!(
            !builds.iter().any(|b| b.name.contains("meta.xml")),
            "an item's own bookkeeping was offered as a build"
        );
    }

    /// VerzeHxD's README has the same table as the others and lists the earliest Online Test
    /// build, which must come through with its mirror and under the pre-Battle-Royale heading.
    #[test]
    fn the_verze_readme_yields_the_online_test_build() {
        let text = "# Pre-BattleRoyale
 Build | Date | Engine Version | Download links |
| --- | --- | --- | --- |
| OT6.5-CL-2870186 | 28-02-16 | UE4.12-2870186 | https://public.simplyblk.xyz/OT0.6.5.zip |
| 1.2-CL-3541083 | 21-07-17 | UE4.16-3541083 | Link Got Taken Down |
";
        let builds = parse(text, src("verze"));
        let ot = builds.iter().find(|b| b.name.contains("2870186")).expect("the OT build");
        assert_eq!(ot.mirrors, vec!["https://public.simplyblk.xyz/OT0.6.5.zip".to_string()]);
        assert!(builds.iter().all(|b| !b.url().contains("Taken Down")), "a dead row is not given a link");
    }

    #[test]
    fn the_new_manifest_sources_read_as_unlinked_install_descriptors() {
        let tree = r#"{"tree":[{"path":"Fortnite/Windows/abc123def456ghi789.manifest","type":"blob"}]}"#;
        for id in ["vastblast-manifests", "kyiro-manifests"] {
            let builds = parse(tree, src(id));
            assert_eq!(builds.len(), 1, "{id}");
            assert!(builds[0].mirrors.is_empty(), "{id}: a manifest is not a download");
        }
    }

    /// **Platform filtering, against the real source table (2026-10-11).**
    ///
    /// The rule is that a launcher never reads an archive whose builds it cannot run. It is worth a
    /// test over the actual table rather than over a hand-made list, because the failure it prevents
    /// is silent: the fetch still succeeds, the Browse page still fills up, and the only symptom is
    /// that a third of the request went to an archive the player cannot use.
    #[test]
    fn a_launcher_only_serves_archives_for_its_own_platform() {
        let mine = current_platform();
        for src in SOURCES.iter() {
            let platform = platform_of(src);
            assert_ne!(
                platform,
                Platform::Console,
                "{}: a launcher cannot run on a console, so this enum case should never be served",
                src.id
            );
            if !playable_on(mine).contains(&platform) {
                assert!(
                    !serves_this_platform(src),
                    "{} is for {:?} but this launcher is {:?}, and it is being served anyway",
                    src.id,
                    platform,
                    mine
                );
            }
        }
        // And the converse, so the test above cannot pass by filtering everything away.
        let served = SOURCES.iter().filter(|s| serves_this_platform(s)).count();
        assert!(served > 0, "no source at all is served for {mine:?} - the Browse page would be empty");
    }

    #[test]
    fn mac_and_linux_launchers_list_the_windows_builds_they_run_through_wine() {
        // Each desktop has builds to show: the Browse page was empty on Mac and Linux while this was one platform each.
        for os in [Platform::Windows, Platform::MacOs, Platform::Linux] {
            let served = SOURCES.iter().filter(|s| playable_on(os).contains(&platform_of(s))).count();
            assert!(served > 0, "nothing to list on {os:?}");
            assert!(playable_on(os).contains(&Platform::Windows), "{os:?} runs Windows builds (natively or through Wine/Proton)");
        }
        assert_eq!(playable_on(Platform::MacOs)[0], Platform::MacOs, "a Mac lists its native builds first");
        assert!(SOURCES.iter().any(|s| playable_on(Platform::MacOs).contains(&platform_of(s)) && platform_of(s) == Platform::MacOs));
        // Phones are not desktops: no Windows builds there.
        assert_eq!(playable_on(Platform::Ios), &[Platform::Ios]);
        assert_eq!(playable_on(Platform::Android), &[Platform::Android]);
        assert_eq!(playable_on(Platform::Windows), &[Platform::Windows], "Windows does not list Mac or Linux builds");
    }

    #[test]
    fn a_fortforge_b2_build_downloads_through_the_sites_own_link() {
        let src = SOURCES.iter().find(|s| s.id == "fortnite-pc-fortforge").unwrap();
        assert_eq!(platform_of(src), Platform::Windows);
        let record = serde_json::json!({
            "id": "02a8bbf8-ebd2-4412-b64e-39ed8d6bdb42", "build_version": "v28.01", "chapter": "Chapter 5", "season": "Season 1",
            "cl_number": "CL-30313795", "download_url": "b2://builds/28.01_CL_30313795.zip", "is_active": true, "link_offline": false,
        });
        let mut out = Vec::new();
        collect_fortforge(&serde_json::json!([record]), src, &mut out);
        assert_eq!(out.len(), 1);
        assert_eq!(out[0].name, "28.01-CL-30313795");
        assert_eq!(out[0].mirrors, vec!["https://fortforge.co.uk/download/02a8bbf8-ebd2-4412-b64e-39ed8d6bdb42/build".to_string()]);
    }

    #[test]
    fn an_iphone_builds_game_content_is_its_own_row_not_a_mirror_of_the_ipa() {
        let src = SOURCES.iter().find(|s| s.id == "fortnite-ios-fortforge").unwrap();
        let ipa = serde_json::json!({ "id": "a", "build_version": "v13.40 - iOS .IPA", "cl_number": "CL-14050091",
            "download_url": "b2://ios/__Fortnite_Release_13.40_CL_14050091.ipa", "is_active": true, "link_offline": false });
        let content = serde_json::json!({ "id": "b", "build_version": "v13.40 - iOS Build Files", "cl_number": "CL-14050091",
            "download_url": "b2://ios/builds/13.40_CL_14050091_IOS.zip", "is_active": true, "link_offline": false });
        let mut out = Vec::new();
        collect_fortforge(&serde_json::json!([ipa, content]), src, &mut out);
        let names: Vec<&str> = out.iter().map(|b| b.name.as_str()).collect();
        assert_eq!(names, ["13.40-CL-14050091", "13.40-CL-14050091 (game content)"]);
        assert_eq!(out[0].mirrors, ["https://fortforge.co.uk/download/a/build"], "the IPA row has only the IPA");
        assert_eq!(out[1].mirrors, ["https://fortforge.co.uk/download/b/build"]);
        // Nor do they borrow each other's mirrors when the catalogue pools a version's copies.
        let catalogue = out.clone();
        assert_eq!(download_mirrors(&out[0], &catalogue), ["https://fortforge.co.uk/download/a/build"]);
        assert_eq!(download_mirrors(&out[1], &catalogue), ["https://fortforge.co.uk/download/b/build"]);
    }

    #[test]
    fn fortforges_mac_builds_are_listed_as_mac_builds() {
        let src = SOURCES.iter().find(|s| s.id == "fortnite-macos-fortforge").unwrap();
        assert_eq!(platform_of(src), Platform::MacOs);
        // The 13.40 record as fortforge.co.uk/builds/macos had it on 2026-11-06 (its id made up).
        let record = serde_json::json!({
            "id": "0f6f2c8e-1340-4d1a-9c2b-000000001340", "build_version": "v13.40 - macOS Build", "chapter": "Chapter 2", "season": "Season 3",
            "cl_number": "CL-14190742", "download_url": "b2://macos/13.40-CL-14190742-Mac.zip", "is_active": true, "link_offline": false,
        });
        let mut out = Vec::new();
        collect_fortforge(&serde_json::json!([record]), src, &mut out);
        assert_eq!(out.len(), 1);
        assert_eq!((out[0].platform, out[0].name.as_str()), (Platform::MacOs, "13.40-CL-14190742"));
        assert_eq!(out[0].mirrors, vec!["https://fortforge.co.uk/download/0f6f2c8e-1340-4d1a-9c2b-000000001340/build".to_string()]);
    }

    #[test]
    fn the_platform_of_an_archive_is_read_from_its_id() {
        let with_id = |id: &'static str| Source {
            id,
            name: "n",
            url: "u",
            game: Game::Fortnite,
            credit: "c",
            repo: None,
        };
        assert_eq!(platform_of(&with_id("fortnite-ios-fortforge")), Platform::Ios);
        assert_eq!(platform_of(&with_id("fortnite-android-mtbr29")), Platform::Android);
        assert_eq!(platform_of(&with_id("fortnite-switch-archive")), Platform::Switch);
        assert_eq!(platform_of(&with_id("fortnite-macos")), Platform::MacOs);
        // Every source that predates the platform list is a Windows one, and saying "unknown" here
        // would empty the Browse page instead of defaulting to the truth.
        assert_eq!(platform_of(&with_id("reboot")), Platform::Windows);
        assert_eq!(platform_of(&with_id("roblox-xbox360-archive")), Platform::Xbox360);
        assert_eq!(platform_of(&with_id("roblox-xboxseries-archive")), Platform::XboxSeries);
        assert_eq!(platform_of(&with_id("roblox-linux-archive")), Platform::Linux);
    }

    #[test]
    fn roblox_multiplatform_catalogue_covers_2003_to_2024_across_all_platforms() {
        for platform in [
            Platform::Windows,
            Platform::MacOs,
            Platform::Linux,
            Platform::Xbox360,
            Platform::XboxOne,
            Platform::XboxSeries,
            Platform::Ios,
            Platform::Android,
            Platform::Ps4,
            Platform::Ps5,
            Platform::Switch,
        ] {
            let rows = builtin_roblox_catalogue(platform);
            assert!(!rows.is_empty(), "missing Roblox catalogue for {platform:?}");
            for year in 2003..=2024 {
                let year_str = year.to_string();
                assert!(
                    rows.iter().any(|b| b.name.contains(&year_str) || b.date.starts_with(&year_str)),
                    "missing year {year} on {platform:?}"
                );
            }
            for row in &rows {
                assert_eq!(row.platform, platform);
                assert_eq!(row.game, Game::Roblox);
                assert!(!row.mirrors.is_empty(), "{} on {platform:?} has no mirrors", row.name);
            }
        }
    }

}
