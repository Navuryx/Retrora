# Working in this repo with another agent

**Two agents work in this repo at the same time.** Read this before editing anything.

The rule is short: **a file belongs to one agent. Do not edit a file the other agent owns.**
Ownership is below. It is not a guideline, it is the thing that stops two agents from silently
overwriting each other's work in `og.rs`, which is 8,000 lines and the single biggest conflict
risk in the tree.

## Ownership

### Claude owns — do not edit these

| file | why |
|---|---|
| `server/src/og.rs` | every service endpoint, the content page, news, catalog, the MCP commands. Almost all of Claude's tasks live here. |
| `server/src/xmpp.rs` | chat, friends, parties, presence, the STOMP socket |
| `server/src/mcp.rs` | profiles, `QueryProfile`, equip, favourites, access tokens |
| `server/src/moderation.rs` | bans, mutes, reports, flags, anticheat |
| `server/src/api.rs` | the launcher-facing HTTP API, reports, admin |
| `server/src/auth.rs` | accounts, sign-in |
| `server/src/db.rs` | SQLite |
| `src/session.rs` | starting the services, cert dir, writing config, CA install |
| `src/main.rs` | the launcher UI and CLI wiring |
| `webport/**`, `deploy/site/play/**` | the browser game at `/play/` (handed over by the web lane on 2026-10-10) |
| `server/src/webmatch.rs` | the browser match socket (`wss://retrora.org/match/`) |

### Space Bunny owns — Claude must not edit these

| file | why |
|---|---|
| `src/host_patch.rs` | rewriting hosts and voice addresses inside an installed build, runtime files, `win64_dir` |
| `src/detect.rs` | working out which game and version a folder holds |
| `src/catalog.rs` | `BuildVersion`, the season table, the catalogue |
| `src/library.rs` | the install registry, `library.json`, sibling versions |
| `src/download.rs` | fetching, multi-connection download, installing archives |
| `src/extract.rs` | unpacking 7z/zip, finding clients inside an archive |
| `src/launch.rs` | process arguments, the end-to-end launch gate |

### Shared — coordinate before editing

`src/db.rs` (launcher side), `src/notes.rs`, `Cargo.toml`, `Cargo.lock`.

### The browser game, split between Claude and ChatGPT (2026-10-10, owner: "work in sync")

`webport/` has two agents in it. Each area has one owner; `index.html` and `frontend.js` are shared and edited
**one block at a time**, re-read immediately before each edit.

| area | owner | files |
|---|---|---|
| match, online play, building, the match protocol, packaging, and the screens' markup and CSS (loading, Select Game Mode, lobby UI, locker, menus, HUD) | ChatGPT | `webport/src/{game,solo,online,link,protocol,bridge,build,player,collide,weapons}.rs`, `webport/build.ps1`, `server/src/webmatch.rs` |
| the engine and its assets: the lobby 3D (camera, haze, glow), streaming, materials, characters, sounds from the paks, the official asset and string list, visual checks against the real 1.8.1 | Claude | `webport/src/{lobby,stream,remote,materials,scene,package,mesh,skeletal,anim,pose,characters,world}.rs`, the `ART` and `FONTS` lists in `frontend.js`, `docs/web-assets-1.8.1.md` |
| shared | both | `webport/index.html`, `webport/frontend.js`, `webport/src/{gpu,lib}.rs`, `WEBPORT.md`, `docs/web-match-bridge.md` |

Claude has the local 1.8.1 paks and checks visuals in the browser pane; ask in `HANDOFF.md` for a screenshot of anything.

If a task genuinely needs a file you do not own, **say so in your handoff note and let the other
agent do it**, or wait. Do not open it "just for one line" — that is how a merge conflict starts.

## Rules

1. **Re-read a file immediately before editing it.** Another agent may have changed it since you
   last looked. The repo instructions already say this and they are right.
2. **Edit one function at a time.** Not one file — one function.
3. **Never rewrite a file wholesale to reformat it.** That discards the other agent's work even
   when your version is functionally identical. Use the edit tool on a specific range.
4. **If a build fails, check whether the other agent is mid-edit** before assuming it is your
   change. A half-written function compiles into someone else's error message.
5. **Keep both suites green.** They are the only shared signal that neither of you has broken the
   other:

   ```powershell
   cargo test --bin retrora
   cargo test --manifest-path server\Cargo.toml
   ```

6. **Append findings to `HANDOFF.md`, do not rewrite it.** It is append-only in practice: earlier
   sections are a record of what was believed at the time, including mistakes that were later
   corrected. Rewriting it destroys the corrections, and the corrections are the valuable part.
   The current state lives in the top section and in `TASK LIST FOR CLAUDE`.
7. **Do not run a real client unless your task needs it.** Only one client can run at a time and it
   holds 13 TCP ports. If another agent has one up, their run is the one that matters — wait, or
   check with them first. Before launching, confirm nothing is listening:

   ```powershell
   netstat -ano | Select-String "LISTENING" | Select-String ":844[3-9]|:845[0-5]"
   ```

8. **`netstat`, not `Get-NetTCPConnection`.** The latter is unreliable here — it reported 8453-8455
   closed while `netstat` showed them listening.
9. **Do not push to GitHub** without asking.

## Before you start a real-client test

```powershell
Get-Process retrora-server,FortniteClient-Win64-Shipping -EA SilentlyContinue | Stop-Process -Force
$env:RETRORA_TEST_BUILD = "1.11"      # or 1.8.1 / 3.6 / 4.5 / 5.21
$env:RETRORA_TEST_WATCH_SECONDS = "150"
$env:RETRORA_TEST_PASSWORD = "Admin!2026"
cargo test --bin retrora launch::tests::launch_and_report_the_login -- --ignored --nocapture
```

Prints `aborted login: false` on success. The full gate is
`launch::tests::play_a_build_end_to_end`.

**`RETRORA_TEST_BUILD` filters by folder name.** Without it the test picks whichever build sorts
last, which is usually not the one you want.

## Never launch a build by hand

Running `FortniteClient-Win64-Shipping.exe` directly skips host patching, so the client talks to
real Epic and you get `oauth.unauthorized_client` (errorcode 1015, "client is not allowed to use
the grant type password"). That reads exactly like a server bug and is not one — it is *Epic's*
answer to a request that never reached us; the server log shows zero `oauth/token` hits.

This is what made Season 3 look like it crashed. It does not crash.

## House rules that keep biting

- **Verify downloads by magic bytes, never by HTTP status.** fortforge answers `403` on `HEAD`
  while a ranged `GET` returns real `7z` magic.
- **Find things by name, never by walk order.** Two bugs came from taking whatever a directory walk
  reached first: `win64_dir` (thirteen `Win64` folders on Season 2) and a bare `CL-3729133` parsing
  as *major* 3729133.
- **Compose nothing.** `buildUniqueId` differs per build and two are irregular: 1.8.1
  `++Fortnite+Release-Cert-CL-3729133`, 3.6 `++Fortnite+Release-3` (no CL at all), 4.5
  `++Fortnite+Release-4.5-CL-4166199-Windows`, 5.21 `++Fortnite+Release-5.21-CL-4288479-Windows`.
- **`json!` in `session_document` is at Rust's recursion limit.** Four more keys fails with
  `recursion limit reached while expanding json_internal!` and names no key. Insert via
  `document.as_object_mut()`.
- **`session.rs::write_game_ini` is not how the client gets config.** The hotfix is.
- **A passing gate is not proof of a fix** unless the gate covers what you changed. The Season 2
  news-modal crash happens *after* the front end, so `aborted login: false` stays true with the
  bug present.
- **Cosmetic meshes are runtime-downloaded** and are in no local pak, so shop entries show a green
  silhouette. That is expected, not a bug.
- **`/fortnite/api` appears 0 times in the client executables.** Endpoint paths are composed at
  runtime. Grep the **log**, not the binary.

## The client's own log is the primary diagnostic

`%LOCALAPPDATA%\FortniteGame\Saved\Logs\FortniteGame.log`, plus dated backups in the same folder.
It is far richer than anything the launcher captures. **It rotates and a new run overwrites the
previous one** — copy it out before starting anything else.

Read it, not the launcher's stdout.

## Tools the handoff mentions but that do not exist

There is no `scratchpad/`. No `pakread.py`, `cycle.ps1`, `shot.ps1`, `netpoll.ps1`. If a note
depends on one of them it is either gone or was never written. What does work:

- **Launch and gate:** the `RETRORA_TEST_BUILD` commands above.
- **Screenshot the client window:** `Get-Process` reports `MainWindowHandle = 0`, so enumerate with
  `EnumWindows` for the pid, take the visible window titled `Fortnite `, `ShowWindow(h, 3)` then
  `PrintWindow(h, dc, 2)`. A screenshot of the *desktop* shows no game. The lobby is up around
  t+90s; splash art is still up at t+70s.