# Retrora by Navuryx

**Website:** [https://retrora.org](https://retrora.org)

A launcher for old Fortnite and Roblox clients, plus a backend for accounts, build hosting
and an online roster.

```
cargo build --release --workspace
target\release\retrora.exe            # the launcher
target\release\retrora-server.exe     # the backend
```

## What was wrong before

The original launcher compiled, but several things did not work:

- **Fortnite builds launched with the wrong arguments.** `EonOGFN/Eon-Launcher`'s
  `FNLaunchHelper.cs` showed that the client has to start from the *install root* — four
  directories above the shipping exe — not from the exe's own folder, which is where the
  old code started it, so OG builds could not boot.
- **Every pre-2012 Roblox client was invisible.** The detector looked for
  `RobloxApp.exe`/`RobloxPlayerBeta.exe` but not `Roblox.exe`, which is what the 2007 client
  actually ships.
- **Versions were truncated.** Reading `++Fortnite+Release-1.7.2-CL-3700114` stopped at the
  dash and produced `1.7.2`.
- **The season table was guesswork**, with a duplicate entry and a filter that matched
  nothing. Seasons now come from the archives themselves.
- **The startup sweep walked every drive to depth 4**, which on a real machine is hours of
  disk churn.
- **There was no downloading at all**, despite the project being built around build archives.

## The launcher

Four pages: **My builds**, **Download**, **Online**, **Account**.

### Detection

`detect.rs` identifies a folder as a Fortnite or Roblox build:

- Fortnite is found at `FortniteGame/Binaries/Win64/FortniteClient-Win64-Shipping.exe` or
  anywhere up to eight levels down. Real archives are not tidy: the published 1.7.2 build
  nests its client as
  `Build 1.7.2/Build 1.7.2/Fortnite/Fortnite1/FortniteGame/Binaries/Win64/…`, five folders
  below the archive root, and a shallow search calls that a good build broken. The search
  stops at the first match, so the generous depth costs nothing in the common case.
- The build string is read out of the exe, UTF-16 or ASCII.
- Roblox exes are matched in priority order, and each generation is recorded as a distinct
  flavour because they take different arguments:

  | Exe | Flavour |
  |---|---|
  | `Roblox.exe` | August 2007 client |
  | `RobloxApp.exe` | 2008–2011 |
  | `RobloxApp_client.exe` | 2011+ thin client |
  | `RobloxPlayerBeta.exe` | current player |

- Pre-2012 Roblox clients embed no version, so the folder name is the only signal — a revival
  tag (`2016E`) or a modern `version-<hash>` directory.

### Launching

`launch.rs` follows the reference implementations:

- Working directory is the install root, not `Binaries\Win64`.
- `-epicapp=Fortnite -epicenv=Prod -epiclocale=en-us -epicportal -nobe -fromfl=eac
  -skippatchcheck -AUTH_TYPE=epic`, then the Retrora account address and password, or the
  guest name if none is saved.
- **No anti-cheat or patch-check token is sent at all.** Retrora carries none and no longer
  has a field for one: a token is issued to whoever requested it, so shipping another
  project's would put someone else's credential in this repository, and one minted years
  ago has expired anyway.
- Roblox 2007 and 2008–2011 clients take no arguments; modern ones get `-robloxusername`
  and `-noFullscreen`.

### Downloading

**Download** pulls from five archives. All are parsed live, no bundled list:

| Source | What it gives |
|---|---|
| `api-o1.onrender.com/api1/builds` | 385 builds; already aggregates RebootFN, Helix-Dev-Q, Chipset808, Repressoh, iOS, China and others |
| `n6617x/Fortnitebuilds` | 87 builds with authoritative `CL-` numbers |
| `andr1ww/Fortnitebuilds` | 71 more |
| `CedarCoder1` `WinPlayer.csv` | 63 Roblox player versions |
| `CedarCoder1` `WinStudio.csv` | 97 Roblox studio versions |

Each build carries **every mirror the archives list for it**, and the downloader falls
through them in turn. This is not decoration. Of the seven links the aggregate archive
publishes for 1.7.2, two now return an HTML holding page with a 200 status and one times
out entirely. Before this, the first dead mirror produced a downloaded file called
`1.7.2.zip` that happened to be HTML, which only failed later with a confusing unpack
error. The downloader now checks the file's magic number against the type its URL claimed
and moves to the next mirror, reporting every host it tried.

Google Drive links are resolved through their large-file confirm token; MediaFire is
attempted and falls back to the browser when the page only offers an encrypted link. `.zip`
is unpacked in-process with zip-slip protection; `.rar` needs 7-Zip or WinRAR, which is
reported clearly if absent.

Extraction is per-entry and panic-tolerant, and zips with an entry over 4 GiB go to 7-Zip
instead. Both come from the same investigation. The published 1.7.2 build contains a single
15.9 GB `.pak`, and zlib-rs — the backend behind zip's default deflate support — aborts the
thread with *"attempt to add with overflow"* on anything past 4 GiB
([zip-rs/zip2#374](https://github.com/zip-rs/zip2/issues/374), open since July 2025).
Switching backends is not portable: zip 8.6 offers no miniz route and its zlib-ng option
needs CMake. So the central directory is read first, and an archive with an oversized entry
is handed to 7-Zip or WinRAR, which handle zip64 correctly. `catch_unwind` per entry stays
as a second line of defence.

**Import a build manifest** handles hosts that serve builds as `.acidmanifest` chunk sets —
the format `retracmp/chunker` produces. Chunks are cached by hash so an interrupted
download resumes, and every file is MD5-verified after reassembly. Two chunk layouts are
probed, since hosts differ: chunker's `{dir}/{buildId}/{hash}` and the flatter
`{dir}/{hash}`.

### Accounts

The saved Retrora account address and password are stored through **Windows DPAPI**
(`CryptProtectData`), so the file is readable only by your Windows account. Retrora's own
local accounts are salted, stretched SHA-256.

Every build signs in with a **Retrora account**: an account on the server, checked by the OG
services. There is no second route. An earlier version offered a sign-in through the game's
own login window, but the services an OG Fortnite or legacy Roblox client would sign in to
were retired years ago, so that choice could only ever have ended on a login screen that
cannot succeed, and it was removed.

### Patching, and the services

- **A build is patched when it finishes installing**, not at its first launch, so a download is
  ready to play as soon as it is in the library. Patching is idempotent, and it runs again on
  every launch, which also covers a build that was added from disk instead of downloaded.
- **The game services start when the launcher opens**, not at the first Play. The header shows
  whether they are up, with a **Start services** button when they are not.
- Each service hostname in a build is rewritten to that service's own port, taken from the
  server's table. A test compares the launcher's table with the server's source, so the two
  cannot drift apart without a test failing.

### Hosting under a domain

By default every service is a port on `127.0.0.1`. Set `RETRORA_DOMAIN` (for example
`retrora.org`) and the patcher gives each service a hostname of its own on the standard HTTPS
port instead: `account.`, `game.`, `chat.`, `store.` and so on under that domain.

`deploy/Caddyfile` is the other half. It maps each name to the port the server listens on, and
Caddy obtains a certificate for each name by itself. A test fails if the Caddyfile and the
patcher disagree about which names exist.

```text
RETRORA_DOMAIN=retrora.org caddy run --config deploy/Caddyfile
```

This needs a domain, DNS records for each name pointing at the machine, and a host with the
ports reachable. None of that is something the code can provide, and none of it has been tried
against a real domain: what is verified is that the patcher writes the right names and that the
Caddyfile names the same ones.

## The backend

`cargo run -p retrora-server`, then point the launcher at it under **Account → Online play**.

| Variable | Default | Meaning |
|---|---|---|
| `RETRORA_BIND` | `127.0.0.1:8787` | Address to listen on |
| `RETRORA_DATA` | `./data` | Database, signing key, and build chunks |
| `RETRORA_CORS` | any | Comma-separated origins, `*` for all |

Endpoints, all under `/api/v1`:

| Method | Path | Notes |
|---|---|---|
| `POST` | `/auth/register` | The **first** account becomes the admin |
| `POST` | `/auth/login` | Same message for a bad user and a bad password |
| `POST` | `/auth/refresh` | Single-use; rotates |
| `GET` | `/me` | |
| `GET` | `/builds` | Filtered by entitlement |
| `POST` | `/builds` | Admin: publish a server-side folder |
| `GET` | `/builds/{id}/manifest` | `.acidmanifest` document |
| `GET` | `/builds/{id}/{hash}` | One gzipped chunk, verified on the way out |
| `GET`/`POST` | `/presence` | Roster and heartbeat |

Passwords are Argon2id. Access tokens are HS256 JWTs valid for an hour; the refresh token is
a 32-byte random value stored hashed-by-lookup and dropped on use. Build ids and chunk ids
are both sanitised before they touch the filesystem, so neither can traverse out of the
storage folder.

Publishing splits a build into 8 MB gzip chunks named by the MD5 of the compressed bytes,
and records the MD5 of each original file — the same format `retracmp/chunker` reads and
writes, so a build uploaded here is downloadable with that tool unchanged. Chunks that
already hash correctly are not rewritten, so re-uploading an updated build only transfers
what changed.

## Tests

```
cargo test --workspace                          # 65 tests
cargo test -p retrora-server -- --ignored       # end-to-end publish and reassemble
cargo test -- --ignored                         # also hits the live build archives
```

The unit tests cover the parts where being wrong is silent: version and season parsing,
every archive format, mirror merging, zip-slip rejection, dead-mirror detection, launch
arguments and install-root resolution, folder-name sanitising, DPAPI round-trips, chunk
checksums, path traversal, and the auth endpoints including entitlements. They caught
eleven real bugs while this was written, including a deadlock where `take_refresh_token`
re-locked the database mutex it was already holding, and a search depth that reported the
real 1.7.2 build as broken.

Two of those bugs were found only by running against the real world, not by the unit tests:
the client was posting form-encoded bodies to a JSON-only endpoint, so it could never have
signed in, and the detector could not see the real 1.7.2 archive layout. Both are now
covered by tests.

`src/live.rs` and the server's `--ignored` tests exercise real processes and real HTTP:

| Test | What it does |
|---|---|
| `download_from_a_running_backend` | Signs in to a live server and downloads one of its builds |
| `download_a_real_build_from_the_archives` | Fetches the live catalogue and downloads a named build from the public archives |
| `extract_cached_archive` | Re-unpacks an already-downloaded build, skipping the transfer |
| `launch_an_installed_build` | Starts an installed client and watches what the process does, then reports its logs |
| `live_archives_parse` (sources) | Parses every archive against current live data |

`extract_cached_archive` is worth calling out: downloading 1.7.2 is 7.95 GB and about half
an hour, while re-unpacking it is a few minutes. Debugging an unpack problem through the
download is needlessly slow.

## The OG services (`retrora-server og`)

Chapter 1 Season 1 authenticates against Epic and then asks Epic's `fortnite` service for a
profile. The account service still answers; the profile service returns 404, which is what
the client reports:

```
"errorCode": "errors.com.epicgames.common.not_found",
"originatingService": "fortnite"
```

`retrora-server og` answers the subset of those endpoints the client needs: token, account,
profile, matchmaking-session, party. Field names and grant types come from strings read out
of the client binary, so they match what it sends:

```
grant_type=password&username=%s&password=%s
grant_type=exchange_code&exchange_code=%s
grant_type=refresh_token&refresh_token=%s
```

```powershell
retrora-server og --redirect    # prints the hosts entries, does not apply them
```

| Setting | Default |
|---|---|
| `RETRORA_OG_BIND` | `127.0.0.1:8443` |
| `RETRORA_OG_NAME` | `Player` |

### What this is not

Not a Fortnite server. There is no matchmaking, no replication and no game state, because
those live in the removed matchmaking service and in Unreal's networking layer rather than in
an HTTP API. What it does is stop the client failing at the front end and give it somewhere
real to talk to. `PrepareMatchmakingSession` returns `"status": "INVALID"` on purpose —
reporting a queue that does not exist would be worse than saying so.

### Pointing the client at it

Two deliberate steps, neither of which the server does for you:

1. **Name resolution.** Add the hosts entries printed by `--redirect` to
   `C:\Windows\System32\drivers\etc\hosts` as Administrator.
2. **TLS.** The client speaks HTTPS and will not fall back to plain HTTP, so those names need
   a certificate it trusts. That means either trusting a local certificate authority on the
   machine or intercepting the client. Both change trust beyond this program, which is why
   neither happens automatically.

Verify what the server does before worrying about that:

```powershell
$env:RETRORA_OG_NAME = "HitBoyXx23"
retrora-server og
curl -X POST "http://127.0.0.1:8443/account/api/oauth/token?grant_type=password&username=a&password=b"
```

## Running 2017 builds on Windows 10/11

Season 1 installs cleanly and the client is detected correctly as `CL-3700114`, but it will
not start on a current Windows without help. Its exit code is `0xc0000135`
(`STATUS_DLL_NOT_FOUND`).

The build bundles its own C++ runtime but not the legacy multimedia libraries it links
against. Three are needed and two come from Microsoft's official *DirectX End-User Runtime
(June 2010)*, which unpacks cleanly with `expand.exe` — no installer needed:

| DLL | Source | Placed |
|---|---|---|
| `XAudio2_7.dll` | `Jun2010_XAudio_x64.cab` | beside the client |
| `XAPOFX1_5.dll` | `Jun2010_XAudio_x64.cab` | beside the client |
| `X3DAudio1_7.dll` | `Feb2010_X3DAudio_x64.cab` | beside the client |

Drop them in the folder holding `FortniteClient-Win64-Shipping.exe`. Nothing needs to be
copied into `System32` and `PATH` is untouched, so the change is per-build and disappears
when the build is deleted.

**`xinput1_3.dll` is the one that remains, and it is not obtainable legitimately.** It
shipped only with Games for Windows and the old Xbox Live runtime, is in no Microsoft
redistributable, and is not on a current Windows. The only sources are third-party DLL sites
serving unsigned binaries, which is not something to fetch on your behalf. Get it from a
source you trust, or supply the six missing legacy runtimes yourself.

The remaining engine DLLs the client references — `libcef.dll`, `physx3_x64.dll`,
`oo2core_1_win64.dll`, `libvorbisfile_64.dll` — are all present inside the build under
`Engine/Binaries/ThirdParty`, so they need no action.

A diagnostic worth keeping: `0xc0000135` means a missing DLL, not a bad install. Checking
which one takes two steps — enumerate the `*.dll` strings in the exe, then try to load each
with `LoadLibrary` and report the failures.

## Limitations worth knowing

- **`.rar` extraction needs an external tool.** The format is proprietary; 7-Zip or WinRAR
  must be installed.
- **Chunked builds need roughly twice the build size in free disk space** — chunks and the
  reassembled copy coexist. `retracmp/chunker` says the same about its own downloader.
- **No anti-cheat or patch-check token ships with Retrora, and there is no field for one.**
  Tokens are issued per requester and expire, so a borrowed one is both someone else's
  credential and, before long, useless.
- **Online play here means accounts, entitlements, a roster and presence.** It is not a
  Fortnite or Roblox server: the clients speak Epic's and Roblox's own protocols, so
  actually hosting matches needs an existing community server emulator. Retrora provides
  the account and hosting layer around it, not a replacement for it.
- **Most of these builds will not reach a match on their own.** Epic shut down the original
  Chapter 1 matchmaking years ago. A repacked OG build such as 1.7.2 normally ships without
  the data needed to reach anything and is meant to be pointed at a private server — which
  is why `Therealsxlar/Retrac-Launcher-Remake` injects a `CycloServer.dll` before launching.
  Retrora starts the client correctly; it cannot resurrect a server Epic turned off. The
  2007 Roblox client says the same thing about itself: *"DO NOT USE THIS AS A MULTIPLAYER
  CLIENT."*
- **`pubnub/eon` in the original link list is an unrelated chart library**, and `eonfn`,
  `EZFNDEV`, `NeoniteDev` and `ProjectNovaFN` are users, not repositories.
