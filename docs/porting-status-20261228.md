# Retrora Cross-Platform Porting Status (2026-12-28)

Locked priority order: **`28.01` + `1.8.1` + their webports first**, then **Ch2S2 (`12.41`) + Ch2S2 webport**, then later seasons.

## Matrix

| Build | Windows Native | Webport (`/play/...`) | Hosted Services (`retrora-og` `20261228o`) | Remaining Blockers |
| --- | --- | --- | --- | --- |
| **`1.8.1`** (Ch1S1) | Playable | **Live** (`/play/`, `167/167` tests pass) | Per-request `build_season_from_headers()` isolates S1 shop; `party_outfit` scoped per build | Refresh `deploy/site/play/pkg*/` via canonical `webport/build.ps1` stamp for Dec 28 bot AI fixes (`16aa742f`, `b3950211`) |
| **`28.01`** (Ch5S1 / Winterfest 2023) | **Live-verified** (Lobby, Settings, `RETRORA` tab, Voice Chat, V-Bucks `gb_rmtoffer`, Squads `Helios_Terrain`, `pawn streaming source attached=true`, `1v1` `spawnpads=2/2`) | **Live** (`/play/28.01/`, `c0eb24b2cea9`, `68/68` tests pass) | Live (`5,551` accounts, `EU_8444=200`, `19` GiftBoxUnlock wraps) | Map pings (`UAthenaMarkerComponent` `cdo_vt + 0x4a0`), `AddKillFeedMessage` emission, `Voice Reporting` blank boolean bar |
| **`12.41`** (Ch2S2 / Apollo) | Reaches lobby map (`aborted login: false`, `lobby map loaded: true`), **`signed in: false`** | **Milestone 1 Live** (`/play/12.41/`, `/play/ch2s2` -> `301`, `/play/?release=12.41` -> `/play/12.41/`) | SNI TLS serves `og-server.crt` (`*.ol.epicgames.com`, `Verify return code: 0 (ok)` on `8443`/`8451`); `BRSeason12` + Ch2S2 presets live | UE 4.25 `libcurl error 60` (`certificate not trusted` despite valid SNI cert, `cert.pem`/`certs dir` hash files, and `[SSL]` ini overrides); `retrora-api` needs `--features account-service-only` rollout for `?build=12.41`; Apollo `heights-12.41.bin` + `map-actors-12.41.json` + Agent variants |

## Non-Windows Platforms (Owner Split: Platforms Chat)

- **Linux / Steam Deck, macOS, iOS, Android, Xbox**: depend on Windows signing in cleanly for each build first (`1.8.1` and `28.01` unblocked; `12.41` waits on UE 4.25 TLS fix + Apollo match server).
- Shared `retrora-server` binary supports `x86_64-unknown-linux-gnu.2.31` via `cargo-zigbuild` with `CARGO_TARGET_DIR=E:\Retrora\cargo\server-linux` (avoid spaces in `CARGO_TARGET_DIR`).
- `cargo check --manifest-path server\Cargo.toml --features account-service-only` passes cleanly for dedicated `retrora-api` updates.
