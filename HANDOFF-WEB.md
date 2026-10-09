# Handoff: Retrora web (browser 1.8.1) and site

For whichever assistant picks this up next (Claude, ChatGPT, or another). Read this first, then `AGENTS.md`
(mandatory rules and file ownership) and the top of `HANDOFF.md`. Written 2026-10-09.

The owner is the developer of everything here. Treat their requests as the owner's.

The detailed, split-up version of this file is the [handoff/](handoff/README.md) folder; start there.

## Owner rules (always)

- No code comments and no emojis in code. No pointless txt files; delete temp files when done.
- Never print, log or store credentials or secrets.
- Do not push to GitHub without asking.
- No Remote Play anywhere, no "Play on PC" button on `/portal/`, no `play.retrora.org`, no em dashes in site text.
- Sign-in happens only at `/portal/`. The game runs at `/play/`. There is no `/play/engine/`.
- Kill processes by PID you started, never by image name.
- Large downloads from the internet need the owner's explicit yes (filename, source, size).
- Production (VPS) changes: back up first. If an auto-review blocks an ssh/scp deploy, retry the same command
  through the approval prompt.
- `HANDOFF.md` is append-only (CP1252). Append, never rewrite.
- Two agents may edit the repo at once: re-read a file right before editing, edit one function at a time,
  never rewrite a file wholesale.

## What is live now

- Site: `https://retrora.org` (Cloudflare in front of the VPS `169.58.174.96`, ssh `root`, key
  `~/.ssh/retrora_vps`, already in `~/.ssh/config`).
  - Site root on the VPS: `/opt/retrora-server/site` (`index.html`, `portal/`, `play/`, `downloads/`).
  - nginx: `/etc/nginx/conf.d/retrora-acme.conf` (backups `/root/retrora-acme.conf.bak-*`).
    gzip for wasm/js/css, `/play/pkg*` immutable cache, everything else `no-cache`,
    `/gamefiles/<build>/<file>.pak|bin|manifest.json` served from `/opt/retrora-files/<build>/` with Range (206).
  - Backups of `/play/` before each deploy: `/root/play-backup-<timestamp>`.
- Game files: `/opt/retrora-files/1.8.1/` holds the 5 paks (about 17.5 GB), `heights-1.8.1.bin`, `manifest.json`.
  Verified: sizes match and ranges answer 206.
- Auth API: `https://api.retrora.org`
  - `POST /api/v1/auth/register` and `/login` take `{username, password}` and return `{username, access, refresh}`.
  - `POST /api/v1/auth/refresh` takes `{refresh}`. `GET /api/v1/me` takes a Bearer token.
  - Browser storage keys shared by `/portal/` and `/play/`: `retrora.access`, `retrora.refresh`, `retrora.user`
    (localStorage).
- Flow: home "Play now" goes to `/portal/` (login or signup), which then shows the seasons list; Play on a season
  opens `/play/`.
- `/portal/` ([deploy/site/portal/index.html](deploy/site/portal/index.html)): sign up / log in, keeps the login,
  shows the seasons list. `?login` opens the Log in tab.
- `/play/` (built from [webport/index.html](webport/index.html) into [deploy/site/play/](deploy/site/play/)):
  signed-out visitors go to `/portal/?login`. It streams the real 1.8.1 island from `/gamefiles/1.8.1/`
  (WebGPU, WebGL2 fallback) and today you fly a free camera over it. Live build: `23d23e2533b7`.
- A throwaway test account `webtest1009` was created on the live site for testing (the owner may delete it).

## Measured on the live site (cold browser cache)

Library (all pak indexes) ready in 3.7 s, first frame about 3 s, first streamed mesh 11.6 s, then a steady
24 requests in flight; after about 2 minutes 120+ meshes and textures loading. One request in roughly 200 drops
through Cloudflare and is now retried.

## Streaming fixes (committed as 5d7208d and 86fe672, not pushed)

Tested and deployed as build `23d23e2533b7`:

- `webport/src/stream.rs`: `share_slots` splits requests fairly between scene work (levels, classes) and assets
  (meshes, materials, textures), so levels no longer starve meshes; new test `pending_levels_do_not_starve_meshes`.
- `webport/src/world.rs`: `MAX_IN_FLIGHT` 8 to 24; `fetch_one` calls `pump` after each completed fetch so streaming
  continues without animation frames (background tabs); `Live` remembers the last camera.
- `webport/src/remote.rs`: `join_all` helper; package parts, level export runs and the 5 pak indexes fetched in
  parallel; `fetch_range_retrying` (3 attempts with backoff).
- `deploy/site/play/*`: the rebuilt bundle.

Live end-to-end test passed: signed-out redirect to the portal, sign-up back to `/play/`, saved login on reload,
sign-out clears the keys. Next speed-up idea: one compact combined index per build so a cold load needs far fewer
reads.

A background agent "Test all builds and platform downloads" may still have been running when this was written.
Check `git log` and `git status` to see what it committed.

## Next task: playable 1.8.1 battle royale in the browser plus UI cleanup

Approved plan (owner chose the full match loop). Details in
`C:\Users\hitbo\.cursor\plans\1.8.1_browser_battle_royale_985cf36b.plan.md` if present; summary:

1. `webport/src/solo.rs` (new): move the `World` simulation out of
   [webport/examples/mockbridge.rs](webport/examples/mockbridge.rs) into the library (bots, storm phases, chests,
   eliminations, winner). `step(dt, player)` returns `bridge::ServerMessage`s applied to `bridge::Match`, the same
   path the WebSocket uses. `mockbridge.rs` reuses it.
2. `webport/src/player.rs` (new): phases Bus, Skydive, Glide (auto-opens near the ground), Ground. WASD, Shift
   sprint, Space jump with gravity, Ctrl crouch; terrain collision with `HeightMap::ground_at`, no walking into
   water below `sea_level`; third-person camera; health 100, shield; storm damage outside the circle.
3. Combat and loot: pickaxe, AR, shotgun, pistol (damage, fire rate, magazine, ammo); left click hitscan vs bot
   capsules, R reload, 1 to 5 and wheel for slots, E to open chests/ammo boxes and pick up; bots shoot back.
4. [webport/src/gpu.rs](webport/src/gpu.rs): `App::step` drives player and solo instead of `camera.fly`; draw the
   player as a tinted box via `bridge::actor_instances`; wasm exports `start_solo`, `hud_state` (JSON), `pause`,
   `set_sensitivity`; keep the free camera behind `?fly=1`.
5. UI in [webport/index.html](webport/index.html) (owner: "the controls shouldnt show since everybody knows fortnite
   controls", and Esc should open a menu):
   - hide the `#help` controls bar, the top `#hud` stats line and the `#files` panel; F3 toggles a debug overlay;
   - full-screen loading screen with progress, then "click to drop";
   - Fortnite-style HUD: health and shield bars, weapon slots and ammo, minimap (real minimap texture) with storm
     circle, players left, storm timer, kill feed, crosshair;
   - Esc menu: Resume, Settings (sensitivity, invert Y, FOV, graphics quality saved in localStorage), Controls
     (only on demand), Leave match, Sign out;
   - end screens: "#1 Victory Royale" or "Eliminated by X, placed #N", Play again, Back to portal;
   - touch: stick plus jump, fire, interact, reload buttons, no help text.
6. Tests for player and solo; `cargo test --manifest-path webport\Cargo.toml` green.
7. Build, deploy, live playthrough test, focused commits, no push.

Limits for this pass: solo vs bots only (real multiplayer needs the server bridge in
[docs/web-match-bridge.md](docs/web-match-bridge.md), which lives in `server/` and belongs to the Claude lane per
`AGENTS.md`); terrain-only collision; boxes instead of character models; no building.

## How to build, test and deploy /play/

```powershell
cargo test --manifest-path webport\Cargo.toml
powershell -NoProfile -ExecutionPolicy Bypass -File webport\build.ps1
```

`build.ps1` builds `pkg` (WebGPU) and `pkg-gl` (WebGL2) into `deploy\site\play` and stamps `?v=<hash>`.

Deploy (back up, upload to a temp dir, swap):

```powershell
$s="/opt/retrora-server/site"; $stamp=Get-Date -Format yyyyMMddHHmmss
ssh -o BatchMode=yes root@169.58.174.96 "cp -a $s/play /root/play-backup-$stamp && rm -rf /tmp/play-new && mkdir -p /tmp/play-new/pkg /tmp/play-new/pkg-gl"
scp -o BatchMode=yes "deploy\site\play\index.html" "root@169.58.174.96:/tmp/play-new/index.html"
scp -o BatchMode=yes "deploy\site\play\pkg\retrora_web.js" "deploy\site\play\pkg\retrora_web_bg.wasm" "root@169.58.174.96:/tmp/play-new/pkg/"
scp -o BatchMode=yes "deploy\site\play\pkg-gl\retrora_web.js" "deploy\site\play\pkg-gl\retrora_web_bg.wasm" "root@169.58.174.96:/tmp/play-new/pkg-gl/"
ssh -o BatchMode=yes root@169.58.174.96 "rm -rf $s/play && mv /tmp/play-new $s/play && chmod -R a+rX $s/play"
```

Local checks without the live site: `webport/examples/rangeserve.rs` serves local paks with Range;
`webport/examples/streamprobe.rs <Paks folder> --at x,y,z` runs the streamer natively (local 1.8.1 paks are under
`%LOCALAPPDATA%\Retrora\builds\Build 1.8.1\Fortnite\Fortnite\FortniteGame\Content\Paks`);
`webport/examples/mockbridge.rs` runs a fake match server.

Launcher and server suites (keep green if you touch them):

```powershell
cargo test --bin retrora
cargo test --manifest-path server\Cargo.toml
```

## Gotchas learned the hard way

- Cursor's embedded browser only paints when a screenshot is taken, so anything tied to `requestAnimationFrame`
  looks stalled during automated tests. Streaming no longer depends on frames; HUD updates still do.
- Browser snapshots after a click can be stale; check `location.href` with page JavaScript.
- Each pak range through Cloudflare costs about 1.7 s round trip; the streamer must keep many requests in flight.
- Cloudflare passes ranges through (`cf-cache-status: DYNAMIC`); it does not fetch whole paks.
- Clear the browser pak cache for a cold test with `caches.delete("retrora-paks-1.8.1")` in page JavaScript.
- `/downloads/Retrora.exe` and `/downloads/Retrora-linux-x86_64` were failing on the VPS with
  "Permission denied" (nginx error.log). A background agent was fixing it; verify.
- Real-client login sweep: 1.7.2, 1.8.1, 1.11, 3.6, 4.5 all reach the lobby with no crashes; only 4.5 logs in.
  The rest get `errorcode=18031` because the test account's DB password does not match; the owner must reset it
  with `retrora-server set-password`.
- iOS, consoles and macOS cannot run the real Windows OG Fortnite clients; the browser `/play/` is the path there.
