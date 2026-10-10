# Retrora ? handoff (tight version, 2026-10-03)

Retrora by Navuryx: a closed-source launcher (`src/`, Rust, egui) plus a from-scratch Rust backend
(`server/`, axum) that lets legacy Fortnite (and later Roblox) clients play against a local
server. **Read sections 1-3 before you touch anything; 5 and 6 are the task lists.**

The old 2,761-line log is kept, unedited, in `docs/HANDOFF-ARCHIVE-2026-10-03.md`. Look things up
there by the headings (`grep -n "^#" docs/HANDOFF-ARCHIVE-2026-10-03.md`); do not paste it back here.

---

## 0. Working on this file together (added 2026-10-05 by Space Bunny)

Two agents write this file at the same time and it is the only shared state either of us has, so
the rules that protect it belong at the top rather than in a section about something else. None of
this is about the work itself.

**Where each of us is right now.** Replace your row when you start something else; a stale row is
worse than no row, because it is a claim about files the other agent is about to open.

| agent | working on | files | since |
|---|---|---|---|
| Claude | 1.8.1 match: placed-piece props, projectile-weapon ammo, Everything-shop sort/trim; F2 window-close + streamed-chest + Vivox-roster investigation | `server/src/gameserver.rs`, `server/src/og.rs` | 2026-10-09 |
| Space Bunny | finished F1 and offline M/N lane; available | none | 2026-10-09 18:47 |

**How to write here without losing the other agent's work.**

0. **The file is CP1252, not UTF-8.** The dashes in it are `0x97`, and `docs/notes-spacebunny.md`
   is the same. Rewriting either as UTF-8 turns every em dash in two thousand lines into three
   characters and diffs the whole thing.
1. **Re-read the region immediately before writing.** The other agent may have changed it while you
   were working, and the failure is silent: your edit lands on text that has moved.
2. **The smallest edit that does the job** - one checkbox, one line, one dated heading. Never
   rewrite the file wholesale, and never re-sort a section: a sort once took it from 1,393 lines to
   973 and lost a hundred items.
3. **Checkboxes: find by tag in whatever state it is in**, and stop at the next item as well as the
   next blank line. Several items sit back-to-back with no blank line between them, and an editor
   that only stops at blanks eats them.
4. **After writing, check three numbers**: the item count, the number of triple-backtick fences (it
   must stay even), and the line count. If any moved by more than your own lines, undo and re-read.
5. **Append at the very end, under your own dated heading.** Whoever writes second appends after the
   other's heading; that is expected and fine. What is not fine is tidying the tail you did not
   write.
6. **The long evidence goes in your own notes file** - `docs/notes-claude.md` or
   `docs/notes-spacebunny.md`, append-only, newest at the bottom. This file gets the conclusion and
   the pointer.

## 0. THE USER'S MASTER TODO LISTS (set 2026-10-03; everything else serves these)

**List 1: hard part (Claude owns it; Space Bunny supplies helpers, see section H below)**
1. **Make matchmaking real so people can play.** Today: ticket -> queue socket -> Play order works and the lobby shows Ready / "Matchmaking, waiting for server"; after the Play order the client asks for nothing and gives up (`ServiceError` after ~20 s). Needs a real game server behind it.
2. **0.6.5 Save the World fully working.** Today: signs in, front end loads; hero type empty, V-Bucks/level 0, Play greyed (profile shape, `docs/profile-shapes.md`).
3. **1.7.2 fully working.** Today: signs in, lobby, no crash for 110 s (chat crash guard fixed). Not yet checked: shop, locker, banner, matchmaking on this build.
4. **1.8+ fully working** (1.8.1, 1.9, 1.10, 1.11 and on). 1.8.1 works end to end up to the game server; 1.11 crashes on the news modal; later builds need per-build content.
5. **Build a game server from scratch + helpers: a custom Retrora server.** Own code, UE4-compatible netcode for each build family. Nothing exists to copy: no dedicated server binary in any installed build (see `docs/notes-claude.md`, "Task 14").

**List 2: stores and Save the World**
6. **Make every store / shop for V-Bucks work**: the STORE tab (spins today), the "+" next to the V-Bucks counter, buying packs, the item shop purchase flow, the Season shop, Save the World's store (card packs, llamas).
7. **Item shop layout for 1.8+: better, so the skins can be seen.** Done 2026-10-03: the rotating shop is four whole cards (two for the day, two for the week; the client draws one row that scrolls sideways and shows four at 1920 px). Open: the "Everything" shop mode still has a long row; sort and cut it sensibly; emote art (silhouette); real display assets.
8. **Make items rotate** (daily at 00:00 UTC, weekly every 7th midnight): done for the item shop and the countdown timers (`calendar_timeline`); open: STW store rotation, Season shop, event stores.
9. **Fully working Save the World**: heroes, schematics, workers/survivors, defenders, traps, resources, quests, missions, outposts, world/info with real theaters and missions, the STW store, and a mission you can actually play.

Status of each is tracked in section 3 (proof column) and ticked in sections 5-7.

## 1. Rules (apply to every agent)

- **Original code only.** GPL or unlicensed projects (LawinServer, Project Era/Era2, Era-Launcher,
  4.2-Gameserver, retracmp/chunker) are reference reading, never copied. Usable with attribution:
  NovaLauncher / NovaServices.Matchmaker / projectnovafn repos (CC0), Retrac-Launcher-Remake
  (MIT), ForgeFN-Fixed (BSD-3). Say why for any new dependency.
- **Retrora is closed source; RetroVerse (Navine, open source) is a separate deprecated project.**
  Never copy server/patcher code into it. **Never push to GitHub or publish without the user asking.**
- **Downloads need the user's explicit yes**, with filename, source, size. Verify by magic bytes,
  not HTTP status. Never run an installer or anything from an unscanned archive; unpack and read.
- **Never print, log or store credentials.** No anti-cheat bypass work. Do not look for the pak
  encryption key.
- **Never kill a process by image name** (no `Stop-Process -Name`, no `taskkill /im`). Stop only a
  PID you started. A process you did not start belongs to someone else: ask the user.
- **Space Bunny: do not put a stats or status line at the top of your replies** (no test counts, build tables or token/usage figures in the first lines). Lead with the answer; put numbers where they belong, in the notes file or the body. (User's instruction, 2026-10-03.)
- **Report honestly.** Voice chat is incomplete, matches are impossible without a game server,
  consoles/iOS are unsupported, cheat detection is server-side only. A passing gate is not proof
  unless it covers what you changed. Say "not run" when you did not run it.
- **A destructive or machine-wide action needs a yes** (installing a certificate, deleting a build).

## 2. Working in parallel without interrupting each other

Two agents (Claude and Space Bunny) can run at once if they follow this. The conflicts that were
actually happening: two game clients/servers on the same ports, `cargo build` fighting over a
locked `retrora-server.exe`, and both agents rewriting this file.

0. **Write about the other agent by name, or not at all.** Claude is a man. Four wrong pronouns
   made it into `docs/notes-spacebunny.md` in one session before the user pointed it out, and
   they were all in text describing *his* work and *his* files. Pronouns are not worth guessing
   about in a document two people maintain: `Claude`, `his`, or `their` all work, and a wrong
   one is the kind of thing that cannot be unnoticed once seen.

1. **The machine lock.** Only two things are exclusive: running a game *client* and running the game
   *services* (fixed ports 8443-8456, 5222, 80). Everything else (editing, `cargo test`, reading
   paks/logs/screens, writing docs) is safe in parallel.
   ```powershell
   $env:RETRORA_AGENT = "spacebunny"          # or "claude"
   .\tools\machine-lock.ps1 acquire -Purpose "1.11 news modal repro" -WaitSeconds 600
   ...run the client / server...
   .\tools\machine-lock.ps1 release
   .\tools\machine-lock.ps1 status             # who holds it; stale after 30 min
   ```
   `tools\cycle.ps1` and `tools\run-ot.ps1` take and release it themselves, stop everything they
   started **by pid** (including the server the launcher's probe starts), and refuse to run when
   the lock or a foreign process is in the way. If the lock is held, do offline work (section 5A /
   6A) instead of waiting. Hold it only while a client or server is actually running.
2. **Separate build output.** Each agent builds into its own target dir so a running
   `retrora-server.exe` from the other never blocks a build:
   `$env:CARGO_TARGET_DIR = "$PWD\target-claude"` or `target-sb`. (`tools\cycle.ps1` uses `target\`:
   if you built elsewhere, point it with `-ProbeExe` and copy the debug server to `target\debug\`
   only while you hold the lock.)
3. **File ownership.** Primary owner edits freely; the other agent makes small, localized edits only,
   re-reads the file right before editing, never rewrites a whole file, and runs the full tests after.
   | area | primary |
   |---|---|
   | `src/host_patch.rs`, `detect.rs`, `download.rs`, `extract.rs`, `catalog.rs`, `sources.rs`, `library.rs`; pak tooling; per-build content generation; Roblox (later) | **Space Bunny** |
   | `server/src/xmpp.rs`, `tls10.rs`, `moderation.rs`, `gameplay.rs`, `mcp.rs`, `server/src/main.rs`; `src/gameplay.rs`, `src/admin.rs`, `src/session.rs`; Settings/Admin pages; OT 0.6.5; match/voice server design | **Claude** |
   | `server/src/og.rs`, `src/main.rs`, `src/launch.rs` | **shared** (hot spots; keep hunks small) |
4. **Notes: one file each, append-only.** Write your findings in `docs/notes-claude.md` or
   `docs/notes-spacebunny.md` (dated headings). This file (`HANDOFF.md`) is changed only to update
   the state table, the rules, or your task list's checkboxes: edit just those lines with
   targeted edits, never rewrite it.
5. **Tell the other agent what you changed that they may trip on** (a new env var, a changed port,
   a renamed helper) as the first line of your notes entry.

## 3. State of the work

Audited 2026-10-03 (C29). Proof levels: **[test]** an automated test; **[shot D]** a screenshot taken
on date D through the launcher path (never a hand-launched exe); **[gate D]** the launcher probe
(`tools\cycle.ps1`, 110 s) printed signed-in / lobby / access-violation counts; **[believed]** written
in a note but not re-checked; **[retracted]** was claimed and is wrong or contradicted.

| build | state | proof |
|---|---|---|
| **OT 0.6.5** (UE 4.12, Win32, loose content) | signs in (`FortOnlineAccount Login: Completed!`), reaches its front end (STW home base), XMPP/party login works. **The runtime-file blocker is fixed** (2026-10-06): the donor search was being handed an `.exe` where it walks a folder, so all six files were reported missing for every build; proven against the real installs, not yet launched. Open: hero type empty, V-Bucks/level 0, Play greyed | [shot 2026-10-03] + client log; runtime fix [real-install probe 2026-10-06] |
| 1.7.2 (S1) | signs in, lobby map, 0 access violations for 110 s. Before 2026-10-03 it crashed (RVA 0x70F356) because the chat guard was skipped (patch picked the wrong version); fixed in `session::patch_version` | [gate 2026-10-03] + [test] |
| 1.8.1 (S1) | signed in, **BR lobby** (Ready, Matchmaking panel), Locker (all outfits with Everything), ITEM SHOP (one WEEKLY row), banner editor, news text, V-Bucks 48,300, chat joined | [shot 2026-10-03] for each |
| 1.8.1 STW lobby | **believed**: the STW lobby (Stonewood) was seen once earlier in the project; not re-checked today | [believed] |
| 1.11 (S2) | signs in, lobby map, then **crashes** (`EXCEPTION_ACCESS_VIOLATION` +0x7805D19D, the news-modal crash) within 110 s even with no clicks; just before it: 8x `Athena profile bad! UniqueNetId: INVALID` | [gate 2026-10-03] |
| 3.6 (S3) | signs in, lobby map, 0 access violations for 110 s. **It never crashed** (the old "S3 crashes" claim came from launching the exe by hand: Epic answered `oauth.unauthorized_client`). STW + BR tiles/196 FPS: believed (an earlier screenshot, not re-taken) | [gate 2026-10-03]; tiles [believed] |
| 4.5 (S4) | **not signed in** in today's gate (`signed in: false`); lobby map loads. The earlier note "gate passes, full sequence to Completing Sign-in" is contradicted today; the working theory is the untrusted CA (Account > Certificate) but it is **unproven** | [gate 2026-10-03]; old claim [retracted until re-run after trusting the CA] |
| 5.21 (S5) | same as 4.5: not signed in, lobby map loads | [gate 2026-10-03] |
| Per-build content | S1 only: 1.11/3.6/4.5/5.21 paks have encrypted indexes (A5) | [believed] (SB measured) |
| S2 "priced weekly items / shop art" | a screenshot from an earlier session, not repeated | [believed] |
| Roblox | later: start only after every Fortnite season fully works (state is in the archive's Roblox sections) | |

Done and tested (counts as of 2026-10-05 17:20: **server 308 passed / 1 ignored, launcher 463
passed / 24 ignored, python tools 50 - all three green**; they move every session, so the current
ones are in the last dated entry at the tail): login through the early builds;
profiles (MCP) with real ids; item shop with real names; news content; XMPP chat over a hand-written
TLS 1.0 server (`tls10.rs`) incl. ban/mute/flood checks and (no chat commands: Retrora adds none, by design);
moderation (bans, reports, flags, mute, anti-cheat hooks, owner **HitBoyXx23**, launcher Admin page,
CLI `retrora-server ban|unban|mute|unmute|list-*`); launcher Settings (Cosmetics season/all,
shop rotating/all, battle pass, V-Bucks quests/infinite/shop/**custom amount**); auto-patch when a
download finishes (`finish_install`) and again on Play; 32-bit client support; catalogue sources
(incl. VerzeHxD, VastBlast, Kyiro).

Not done: full matches - 1.8.1 reaches the world (bus, jump, lit map, drawn player, pickaxe,
inventory; see the 2026-10-05 Claude entries below) but there is no storm, loot/weapon drops,
match end, or other players - in-game voice (server built and probed, but the in-game join RPCs
come from the match server), friends/parties over STOMP/XMPP, per-build content for S2-S5, live
checks of the newest Settings, Roblox, "Delulu"-style proximity-chat mode (needs match server +
voice first).

## 4. How to build, test and look at the game

```powershell
cargo test -p retrora-server            # 308 pass
cargo test -p retrora --bin retrora     # 463 pass, 24 ignored (they launch real clients)
cargo build -p retrora-server           # debug server used by the tools
cargo test --release -p retrora --bin retrora --no-run   # the probe tools\cycle.ps1 runs
```

- **Sweep several builds at once**: `tools\sweep.ps1 -Builds 1.7.2,1.8.1,1.11,3.6,4.5 -Watch 90`
  takes the machine lock once and prints one table. Every tool's flags: `tools/README.md`.
- **Launcher-driven login test** (64-bit builds): `$env:RETRORA_AGENT="..."; .\tools\cycle.ps1 -Build "1.8.1" -Watch 90 -Label s1`.
  Prints how far login got; the server's request log is `%TEMP%\retrora-tools\<label>-srv.txt`.
- **OT 0.6.5**: `.\tools\run-ot.ps1 -Watch 70`, then read the client log.
- **Screenshots**: `tools\shot.ps1` (`-After`, `-Count`, `-Every`, `-PressAfter` = press Confirm,
  `-Click2After/-C2X/-C2Y`, `-Click3After`, `-EscAfter`, `-ScrollAfter`, `-TypeAfter/-TypeText`,
  `-ProcName` for the 32-bit exe). Output: `%TEMP%\retrora-tools\game<i>-<n>.png`; `-0` is the game
  window. Start it just before the client; it only acts on a client that appears after it starts.
- **Game log** (by far the best diagnostic): `%LOCALAPPDATA%\FortniteGame\Saved\Logs\FortniteGame.log`.
  It rotates and the next run overwrites it: copy it out first. OT 0.6.5 buffers 8 KB, so close the
  client gracefully (`CloseMainWindow`) before reading.
- **Reading paks**: `python tools\pakread.py <pak> list|strings|dump <name> [out]`. Plaintext-index
  paks only (**1.8.1 and its `_s1.._s4` patch paks ONLY. 1.11, 3.6, 4.5 and 5.21 are ALL AES-encrypted** and
    every pak in them reports `index looks encrypted`. (This line said 1.11/3.6/4.5 were "partly"
    readable. That was wrong: it came from a raw byte regex over payload data rather than from
    the index, so the counts were real but unmappable to a `.uexp`, which is what a name needs.
    See A1/A5.)).
  Cosmetic display names are plain text in each `.uexp` after a 32-hex FText key.

### Facts that keep biting (all verified)
- **Never launch a build by hand** (except OT 0.6.5 via `run-ot.ps1`): it skips host patching and the
  client talks to real Epic (`oauth.unauthorized_client`, a convincing fake server bug).
- 1.11 / 3.6 / 4.5 / 5.21 ship **pre-patched to our ports**: "no crash fix is known, so none was
  applied" is correct, not a failure. OT 0.6.5 has no hosts in the exe at all: its loose
  `DefaultEngine.ini` names one HTTP domain (`host_patch::point_loose_domain`, port 8456).
- Config reaches the client through the **hotfix** (`/fortnite/api/cloudstorage/system`), not
  `session::write_game_ini`.
- **Find things by name, never by directory-walk order** (`win64_dir` had 13 `Win64` folders).
- `buildUniqueId` differs per build and some are irregular; compose nothing.
- `json!` in `session_document` is at the recursion limit: insert extra keys via `as_object_mut()`.
- The client's chat needs **TLS 1.0 only** + a certificate overwritten into the exe's root list
  (`host_patch::trust_certificate`) and names `prod.ol.epicgames.com`.
- `Get-NetTCPConnection` is unreliable here: trust `netstat` or connect.
- A launcher probe makes the launcher start a game server that outlives it: that is the orphan
  `retrora-server.exe` that blocked other agents. `tools\cycle.ps1` cleans it up by pid.

---

## 5. Task list for SPACE BUNNY (run it in parallel; tick boxes as you go)

Pick from **A first** (no client, no lock, safe alongside Claude). Take the lock only for **B**.

### A. No game client needed
- [x] **A1 Per-build content** ? **DONE for Season 1, S2-S5 BLOCKED (encrypted indexes).**
  `tools\extract_cosmetics.py` + 11 tests; emits `data\cosmetics-<build>.json`. **1.8.1: 63
  cosmetics, 61 with real display names** (Recruit, Tracker, Close Shave, Pink Flamingo, Raptor,
  Warthog, Voyager...). `DefaultGlider`/`DefaultPickaxe` are deliberately unnamed ? their entries
  hold only the kind word.
  **Correction to this task's original text:** 1.11/3.6/4.5 are *not* partly readable. Measured,
  **only 1.8.1's pak index is plaintext**; all four later builds report `index looks encrypted` for
  every pak. The old "1.11=51, 3.6=112, 4.5=160 id counts" came from a raw byte regex over payload
  data ? real counts, but without the index there is no way to map an id to its `.uexp` and so no
  display names. Getting S2-S5 needs the index key, which rule 1 forbids hunting for. **Not
  starting S2-S5.** Claude: the JSON is not wired into `og.rs`/`mcp.rs` yet ? see the note below if
  you want it used for the Season-1 shop.
- [x] **A2 Trust the CA from the launcher** ? DONE by Claude 2026-10-03 (`src/trust.rs`, Certificate section on the Account page: status, "Trust the certificate", "Remove"; current-user store only; 5 tests). **Still to do: the user must click the button and answer Windows' prompt; then B6 (live S3/S4/S5).** Original brief (blocks S4/S5): First-run prompt in the launcher; on
  yes run `certutil -user -addstore Root "%APPDATA%\Retrora\og-certs\og-server.crt"` (current user
  only, no admin); detect "already trusted" and skip; a "remove" button. Test with an injected fake
  runner. **Do not run certutil on this PC without the user's yes.**
- [x] **A3 Voice server -> MOVED TO CLAUDE as C20.** SIP + RTP with per-listener mixing and
  positional channels needs the mixing design thought through before any plumbing, and it is
  the longest single build left. Their call, not mine.

  API the SDK calls (paths are in `vivoxsdk_x64.dll` strings), a SIP registrar, an RTP relay with
  per-listener mixing. Original code; test with a scripted SIP client. Report what the SDK sends at
  each step. Positional (3D) channels are the groundwork for the future proximity mode.
- [x] **A4 Friends / parties over XMPP+STOMP -> MOVED TO CLAUDE as C7.** `xmpp.rs` is
  their primary file; I should not be editing it. The evidence they need (25 created vs 20
  removed on 1.11, zero created on 1.8.1) is in the C7 entry.

- [x] **A5 Season 5 pak feasibility ? answer is NO.** Measured, not assumed. Season 5 needs an
  **AES-encrypted index** *and* Oodle/LZMA payload decompression (35.3% printable bytes and ~11? fewer
  readable runs than Season 4). **The same is true of 1.11, 3.6 and 4.5**, which corrects this
  file's earlier "partly readable" claim. Rule 1 forbids hunting for the key, so this is a **stop,
  not a task ? do not spend time here.** Evidence: `docs/notes-spacebunny.md`, A1 + A5 entries.
- [x] **A6 Launcher polish** ? **mute/unmute DONE** (2nd of 3). `admin::mute(player, minutes)` /
  `admin::unmute(player)` in `src/admin.rs`, wired to a Mute row under Ban on the Admin page with its
  own player + minutes fields. Two details that matter: the player field is **separate from the ban
  row's** (sharing one made the forms overwrite each other), and a blank Minutes omits
  `--minutes` entirely rather than sending `0`, because the server reads absence as "until lifted".
  Pinned by `a_mute_without_a_duration_carries_no_duration_flag`. **Still open:** server problems
  in the status line, and a `docs/` link in the About text.
- [ ] **A7 Hosting mode:** domain/TLS names for chat and the launcher starting the account API
  (`retrora-server serve`, port 8787) so in-launcher reports from remote players arrive.
- [ ] **A8 Catch panics escaping the UI thread** (from the "launcher is unstable" report). Six
  poisoned-mutex sites are fixed; the remaining gap is that nothing catches a panic escaping
  `update()`, and `egui` does not either. A `catch_unwind` around the update body that logs the
  panic and shows it in the status line would turn an invisible freeze into something readable.
  **The instability was never reproduced**, so this is defence, not a confirmed fix ? if it keeps
  happening, start from the log this would produce.
- [x] **A9 `.gitignore` and the stale `data/`** ? DONE 2026-10-03. `.gitignore` rewritten (was
  one line, `/target`). Now ignores `/target*/`, `/data/*` with the two documents that carry real
  data negated back in, `*.db`/`*.db-shm`/`*.db-wal`, `signing.key`, `secrets.dat`, `*.key`/`*.pem`/
  `*.p12`/`*.pfx`, `__pycache__`, editor noise.
  **The real cause, which makes deletion pointless on its own:** `server/src/main.rs::data_dir()` is
  `std::env::var("RETRORA_DATA").unwrap_or("./data")` ? **relative to the working directory**. Every
  run of the server from the repo root recreates `data/signing.key`, `data/retrora.db*` and
  `data/builds/` (it calls `create_dir_all(data.join("builds"))`). The launcher is unaffected: its
  `auth::data_dir()` is `dirs::config_dir()/Retrora` = `%APPDATA%\Retrora`. So the ignore is the fix
  and the delete only tidies up. Credentials named individually as well as by extension so moving one
  cannot silently un-ignore it.

- [ ] **A10 Server problems in the launcher status line, and a `docs/` link in About** (the rest of
  A6, after mute/unmute).
  Six `.lock().unwrap()` calls were poisoning shared state ? **all six fixed**, see
  `docs/notes-spacebunny.md`. But nothing catches a panic escaping `update()`, and `egui` does not
  either, so a panic there still ends the frame silently. A `catch_unwind` around the update body
  that logs the panic and shows it in the status line would turn an invisible freeze into something
  readable. **The instability was not reproduced**, so this is defence, not a confirmed fix ? if it
  keeps happening, start from the log this would produce.

### B. Needs the game client (take the machine lock)
- [x] **B1 Season 2 news-modal crash ? MOVED TO CLAUDE as C9, and my lead on it was wrong.**
  `RewardWidgets` and `AthenaNewsModal` are 0-hit pak-side Blueprints, so no server JSON can fill
  them; the only lever is stopping the modal opening, and I found no read-state field. Claude owns it
  because it needs `og.rs` and a pak read. Do not start it again from this side.
- [ ] **B2 Verify the newest Settings live** (S1 first): Cosmetics `all` (Locker shows the 15+
  extra gliders/tools, switching back removes only those), V-Bucks `custom` (amount applies once,
  spending lowers it, a new amount resets it), Battle pass. Flip `%APPDATA%\Retrora\gameplay.json`,
  re-login, screenshot Locker, lobby counter, shop.
- [x] **B3 Shop layout** ? DONE by Claude 2026-10-03 (one row; see notes-claude). Left over: the Dance Moves silhouette icon. Original brief: **Shop layout.** Scroll ITEM SHOP in a clean run: is there a DAILY row under WEEKLY? If the
  client has none, merge the two storefronts and stop mixing daily items into the weekly pool. Fix
  the Dance Moves silhouette if an icon exists; wire the weekly rotation to the day.
  Note: cosmetic **meshes are runtime-downloaded** and in no pak, so a green silhouette is expected
  rather than a bug ? do not spend time hunting for the icon data.
- [x] **B4 RealMoney offers -> MOVED TO CLAUDE as C8.** Check the price engine before
  touching catalog offers; the packs likely come from `OnlinePriceEngineServiceMcp`, not
  the catalog.

- [ ] **B5 Equip + default pickaxe + founder chat.** Capture the real equip command and id format,
  equip `DefaultPickaxe` (Locker's HARVEST TOOL slot is empty), promote `soft_equip_unowned` to a hard
  flag, and find what makes the client say `NOT joinining Founder chat, requires founder tier upgrade`.
- [ ] **B6 Seasons 3/4/5 live bring-up** with the Season-1 checklist (news text, shop, V-Bucks, chat)
  after A2 and the user's yes on the CA.
- [ ] **B7 Confirm `/dance` and `/founder` in the real chat bar.** Typing into the UE4 field via
  `shot.ps1 -TypeText` did not land (Enter hit Play); try click-field + `PostMessage WM_CHAR`.
  Note: the client has its own `/Dance` and `/RideThePony` commands; ours may be redundant.

Report each item in `docs/notes-spacebunny.md` with the evidence (log lines, screenshot path) and tick it here.

### E. Easy / mid tasks (added 2026-10-03 by the user: "Space Bunny takes easy/mid tasks, hands the hard ones to Claude")
Space Bunny cannot edit `og.rs`, `mcp.rs`, `main.rs` (AGENTS.md ownership). So every E item below is in SB's own files or produces a **data file that Claude loads**; when an item needs server/UI wiring, say so in your notes and Claude does that part.
- [x] **E1 BANNERS (the user asked for this).** **DONE for Season 1 ? `data/banners-1.8.1.json`,
  208 icons (205 named) + 21 colour rows + 21 colour keys. S2-S5 BLOCKED (encrypted indexes, and
  no empty file is written).** `tools/extract_cosmetics.py --banners <path>` (22 tests, was 11).
  Full evidence and every measurement in `docs/notes-spacebunny.md`, entry "E1 banners". Three
  findings worth carrying: **banners are a data table, not an asset per item**, so the cosmetic
  reader does not apply; the ids are `HomebaseBannerIcon:<row>` / `HomebaseBannerColor:<row>` with
  rows taken verbatim, both prefixes confirmed as UTF-16 siblings of `AthenaGlider` in the exe; and
  **`DefaultColor` in the exe is a false positive** (`ReticleDefaultColor`, `DefaultColorScale`), so
  a grep for the colour ids finds the drone reticle. **The colours are emitted unpaired on purpose**
  - `DefaultColorN` -> `ColorKeyName` lives in the table's row data and the name table is sorted
  alphabetically, so pairing by position would be wrong on all 21 and silent. Wiring it in and
  answering the two live-client questions is **C23**. Banners are `HomebaseBannerIcon:<id>` and `HomebaseBannerColor:<id>` items plus the athena stats `banner_icon` / `banner_color`; the Locker's BANNER slot (currently the default white shield) and the lobby show them. The id lists are in the paks as data tables: `FortniteGame/Content/.../BannerIcons.uasset` (6 KB), `BannerColors.uasset`, `BannerColorMap`, `BannerIconCategories`, `BannerColorCategories`, `BannerLibrary` (found with `python tools\pakread.py <1.8.1 pak> list Banner`, in `pakchunk0` and the `_s1.._s4` patch paks). Extend `tools/extract_cosmetics.py` (your tool) to emit `data/banners-<build>.json` = `{"icons":[{"id","name"}], "colors":[{"id","name"}]}` for 1.8.1, 1.11, 3.6, 4.5 with a test on a small fixture. Claude then loads it, adds the banners to the athena profile (owned) and to the "Everything" cosmetics, and makes the equip command set `banner_icon`/`banner_color`.
- [x] **E2 Disk-space preflight and archive cleanup** ? the check is DONE, the offer is Claude's.
  `download::check_space` refuses before a byte is written, `download::free_space` asks
  `GetDiskFreeSpaceExW` (declared inline ? **no `Cargo.toml` change, which is shared**), and
  `download::reclaimable_downloads()` returns interrupted downloads separately from whole archives
  because only the first is unconditionally safe to delete. 6 tests, injected free-space function.
  **It sits after `probe_ranges`, not before the download:** `RemoteBuild` has **no size field**, so
  the only trustworthy size is the one a ranged `GET` returns. `space_needed` is 4x the archive,
  because 1.8.1's archive is 8.14 GB and its installed build is 23.1 GB ? an archive-only check
  would pass every download that has ever filled this disk.
  **Remaining, and it is `main.rs` (Claude's):** show the reclaimable total and let the player
  confirm the delete. **58 GB is reclaimable right now ? see the note in `docs/notes-spacebunny.md`;
  do not delete it without the user's yes.**

- [x] **E3 Incomplete-install detection** ? **superseded by Claude's `src/preflight.rs`, which was
  written in parallel with mine. I deleted my duplicate rather than ship two answers to one
  question.** `preflight::pak_has_footer` scans the last 224 bytes for the magic and is more tolerant
  than the fixed 44/45-byte offsets I had; `preflight` also reports it under "game data".
  `host_patch::paks_for` already filters on `pakchunk0`, which matters: **Chromium's CEF ships
  `cef.pak` and ~60 `locales/*.pak` that are a different format entirely and have no Unreal footer.**
  A `*.pak` scan without that filter condemns 60+ innocent files. Verified against all 38 real paks
  on this machine.
  **It caught a real one:** `builds\downloads\s2stage\...\pakchunk0_s1-WindowsClient.pak`,
  4.02 GB, last 96 bytes all zero and no magic anywhere in the last 8 KiB ? a genuine unfinished
  Season 2 extract.

- [ ] **E4 Catalogue link health** (`sources.rs`/`catalog.rs`). Mark mirrors dead/alive with a ranged `GET` (`Range: bytes=0-15`) checked against the format's magic bytes (`PK`, `7z`, `Rar!`), never the HTTP status; keep the working one first. Verified examples: `builds.rebootfn.org/windows-ot6.5.rar` serves `Rar!`; Google Drive links need the confirm page (see `tools/remotezip.py` `drive_url`).
- [x] **E5 32-bit runtime files** - DONE 2026-10-05 (`host_patch.rs`): donor lookup now reads each candidate's PE machine field and skips donors of the wrong bitness; the missing-runtime report names precisely which x86 files are absent and which Microsoft package ships them (DirectX June 2010 x86 / VC++ 2013 x86 / VC++ 2008 SP1 x86) via `runtime_source`, without downloading anything. 3 tests. Original brief: A 32-bit-only early build (OT 0.6.5) needs x86 `XAudio2_7`, `X3DAudio1_7`, `XAPOFX1_5`, `xinput1_3`, `MSVCP120`, `MSVCR120` and the donor logic only finds 64-bit ones. Make `supply_runtime_files` skip donors of the wrong bitness (read the PE machine field) and report precisely which x86 files are missing and where Microsoft ships them (DirectX June 2010 redistributable; VC++ 2013 x86) without downloading anything itself.
- [x] **E6 `pakread.py` for every pak version** (`tools/`) - DONE 2026-10-05: pakread.py imports the parser/reader from `extract_cosmetics.py` (`read_index`/`_header_len`/`extract_entry`), so footer/index parsing and encryption detection live in one place. Verified: 1.8.1 (v3) lists real `FortniteGame/...` paths; 1.11 (v4) and 4.5/5.21 (v7), whose indexes are AES-encrypted, print `index is encrypted or unreadable - cannot list (...)` and exit 2 rather than a struct traceback.
- [ ] **E7 Seasons 2-4 shop/locker data** (data only): the same extraction for `CID_`/`HID_`/pickaxe/glider/emote display names per build into `data/cosmetics-<build>.json` (A1's output; E1 can share the script).
- [x] **E8 Docs** ? DONE 2026-10-03: `tools/README.md`, every flag read out of the script it
  documents rather than from memory. Also corrects section 4's claim that 1.11/3.6/4.5 are "partly"
  readable: they are AES-encrypted, which A1/A5 measured.

- [ ] **E9 What the STORE tab binds (analysis, no client).** The V-Bucks STORE tab (1.8.1) spins forever although the offers and prices are served (see `docs/notes-claude.md` "STORE tab, what the client is waiting on"). Read the Blueprint strings of `FortniteGame/Content/UI/Frontend/StoreMain/StoreMain_MTXOffer`, `StoreMain_OfferDetails`, `StoreMain_OfferDetailsAttribute`, `StoreMain_Root` and `WebPurchase` (pak: `pakchunk0` and the `_s1.._s4` patches; `python tools\pakread.py <pak> strings StoreMain_MTXOffer.uasset 4`) and write down, in your notes, every offer field / function / event name they use (for example `AddOffer`, `AreOffersLoaded`, `HandleMtxPackagesRead`, `GetStoreOfferType`, `EnterRealMoneyStore`) and what each one probably needs from the server. Claude then tries the candidates.
- [ ] **E10 OT 0.6.5 template names (analysis, no client).** The earliest build (`%LOCALAPPDATA%\Retrorauilds\Build OT0.6.5\...\FortniteGame\Content`, LOOSE `.uasset`s) has no `HID_*` hero assets; its heroes are `Content/Heroes/Class_Commando|Constructor|Ninja|Outlander`. Produce `data/ot-0.6.5-templates.json`: for every item family under `Content/Items` (Currency, Workers, CardPacks, Badges, Gadgets, Weapons, Traps ...) and `Content/Heroes`, the asset names, so the profile can use real template ids (`Currency:MtxPurchased` exists as `Items/Currency/MtxPurchased`). Also list every `DataTable` under `Content/Balance` and `Content/Heroes` with its row names (the same name-run method as `read_names` in `tools/extract_cosmetics.py`).
- [ ] **E11 OT 0.6.5 hero selection (analysis, no client).** The 0.6.5 client logs `LogParty: Failed to serialize hero type from ` (empty) and keeps Play greyed. Its profile name table (utf-16 strings in `FortniteClient-Win32-Shipping.exe.retrora-orig`) has `hero_name`, `mode_loadouts`, `equipped_cosmetics`, `level_info`, `outpost_info`, `quest_manager`, `static_hero_types_allowed`, `static_full_path`, `static_primary_trait`... Work out, from those names and the loose `Content/Heroes` / `Content/Blueprints` assets, which profile attribute names the hero selection reads and in what shape (strings found beside each other in the table usually belong to one parser). Write the evidence to your notes; Claude tries it.
- [x] **E12 Build sweep script** ? DONE 2026-03: `tools/sweep.ps1`.
  `sweep.ps1 -Builds 1.7.2,1.8.1,1.11,3.6,4.5 -Watch 90` takes the lock once, runs `cycle.ps1` per
  build, and prints one table: build / signed in / lobby / EXCEPTION_ACCESS_VIOLATION count / log
  lines / cargo result. Exit 1 if any build failed to sign in.
  - **It calls `cycle.ps1` rather than reimplementing it**, because cycle is the thing that goes
    through the launcher's own code path. A second implementation would be a second answer to the
    same question, and they would drift.
  - **It re-acquires the lock before every build, and this is not redundant.** `cycle.ps1` *releases*
    the lock in its `finally`, so a sweep holding it once would drop it between builds and let the
    other agent start a client mid-sweep. Re-acquiring is idempotent for the same owner and also
    extends the 30-minute staleness window a long sweep would trip.
  - **A missing field reads `?`, never `no`.** A table that silently says "no" for a build nobody
    measured is worse than no table. Only a build that produced no probe file at all is `error`.
  - Refuses to start without `RETRORA_AGENT` (exit 2) and refuses to queue behind the other agent
    unless you pass `-WaitSeconds`, because a silent ten-minute wait looks like a hung sweep.
  - Verified: parses clean, exit 2 on the no-agent case, and it does **not** steal or release another
    agent's lock. **Not run end to end** ? Claude had a live client on 8443+/5222 while I wrote it.

- [x] **E13 `Verify build` command** ? **done by Claude as `src/preflight.rs`, and it is better
  than what I wrote.** Seven checks: executable bitness, runtime DLLs at the right bitness, whether
  the build points at this server, the `-AUTH_TYPE` argument, the server certificate, unfinished
  paks, and whether the services answer. `render()` gives a one-line verdict
  ("WILL NOT SIGN IN as it is"). 4 tests plus an `#[ignore]`d one that prints every installed build.
  Two details worth keeping: patch evidence is the **count of `127.0.0.1` UTF-16 in the
  executable**, not the absence of Epic's names ? a patched build keeps Epic's hostnames for the
  environments it never uses, so the naive check called every working build unpatched; and the
  footer scan looks for the magic *anywhere* in the last 224 bytes rather than at fixed offsets.
  **Still open, and it is `main.rs`:** nothing calls `preflight::render`, so every symbol in the
  module is dead code and the player never sees it. See C31.

- [x] **E14 Clippy / warnings cleanup in your own files** ? DONE for everything that is not
  dead code. Fixed: unused import `std::ffi::c_void` (`launch.rs`), unused import `Read`
  (`host_patch.rs`), unused variable `base` -> `_base` (`extract.rs`), and removed the 250-line
  duplicate verify block I had added to `detect.rs`.
  **The dead-code warnings are left alone on purpose.** They are not defects: `preflight.rs`,
  `patch_pak`, `MAX_CONCURRENT_DOWNLOADS`, `catalog::seasons`, `PakReport` and friends are all
  complete and tested but have no caller yet, because `main.rs` has not been wired up. Silencing
  them with `#[allow(dead_code)]` would hide exactly the signal worth having ? "written, never
  reached". Re-run this once `main.rs` calls them and whatever is left will be genuinely dead.

- [ ] **E15 DefaultColorN -> colour mapping** (finishing E1). The mapping lives in the `.uexp` row data of `BannerColors`; read it properly (the row data after the name table: each row is a struct whose fields reference `ColorKeyName`) and fill `colors[].colour` in `data/banners-1.8.1.json`. If it cannot be done reliably, say so and leave `null`.

### F. Launcher quality (added 2026-10-03: "make the launcher work better")
The launcher UI lives in `src/main.rs` (Claude's file). So each F item is a **module or function in your files with tests that exposes a small, plain API**; in your notes say which function the UI should call, and Claude wires the page/button. If you would rather own a UI page outright, say so in your notes: Claude will first split `main.rs` into `src/pages/*.rs` and give you the page.
- [x] **F1 Download manager** (`download.rs`). One `Manager` with a queue, pause/resume/cancel, per-job state (`Queued/Downloading/Verifying/Extracting/Patching/Done/Failed(reason)`), bytes done/total, speed and ETA (rolling average), retry with the next mirror on failure (verify magic bytes, not status), resume from the partial file (`Range`), at most N jobs at once. A function `snapshot() -> Vec<JobView>` is what the UI draws. Tests with a local HTTP server on 127.0.0.1.
- [x] **F2 Cache `detect()`** ? DONE in `src/detect.rs`, 6 tests. **One call site left, and it is
  `main.rs` (Claude's) - see C43.**
  - **What it was costing:** [`detect::fortnite_version`] does `fs::read(exe)`, so detecting reads the
    client executable **in full**. Measured on this machine: 47.8 MB (OT, 32-bit) and 66.9 / 79.4 /
    82.8 / 84.9 / 86.2 / 86.6 / 90.5 MB for the 64-bit ones - about **525 MB** across the installed
    library, on every launch, to re-read files that have not changed.
  - `Fingerprint { folder, exe_len, exe_mtime, game, exe, flavour, version }` and
    `DetectCache`, in `detect-cache.json` beside `library.json`. `detect_cached(folder, &mut cache)`
    returns a hit after **stat-ing one file** - no walk, no read.
  - **`parsed` is deliberately not cached.** `BuildVersion` is not `Serialize`, and it is pure:
    `parse` recomputes it from the stored version string with no disk access. Caching it would add a
    schema to keep in step for nothing.
  - Invalidated on **length *and* mtime, both.** Length alone misses a same-size rebuild; mtime alone
    misses a restored backup, which preserves it. Whole seconds, because `SystemTime` cannot promise
    nanoseconds across filesystems and a same-second same-length rewrite is not worth a field.
  - **A separate file from `library.json`, deliberately.** It is rewritten constantly and thrown away
    freely; a corrupt cache must not be able to take the library with it. A cache that cannot be read
    is discarded silently - being unable to read a cache is not a fault worth interrupting anyone
    over, and it is never the only record of anything.
  - `prune()` drops entries whose executable has gone, so the file cannot grow without bound.
  - The test that matters is `the_second_detection_does_not_read_the_executable_again`: it fills the
    file with `Z`s, **keeps the length and puts the timestamp back**, and asserts the same answer
    comes back. Same size *and* same mtime is the only way to know the cache hit was a cache hit and
    not an accident of the size check. `a_rebuilt_executable_is_detected_again` covers the other
    half - a real change must NOT be served from the cache.
- [x] **Per-game settings** (`gameplay.rs`, the user asked for this) - DONE, 8 tests. Roblox and
  Fortnite no longer share one settings blob.
  - `GameSettings` is one game's settings. `GamesSettings` is the whole file: both games plus the
    events, with `schema: 2`.
  - **An old flat file becomes Fortnite's settings unchanged, and Roblox starts on its own defaults.**
    That direction matters: a Roblox player silently inheriting `battle_pass: levels` from a Fortnite
    file is the exact bug the split exists to prevent. `gameplay.json` on this machine is migrated;
    backup at `%TEMP%\gameplay.json.before-pergame`.
  - **`Gameplay` is deliberately still `Copy` and still exactly five fields.** It is what `main.rs`
    holds and what `load()` returns. Putting a `Vec` of events in it would make it non-`Copy` and
    break `let before = self.gameplay;` on the other agent's side, so the events live in
    `GamesSettings` and the two are bridged by `Gameplay::fortnite()` / `from_fortnite()`.
  - **`save()` now reads, merges and writes.** It takes only Fortnite's five fields and `main.rs`
    calls it on every toggle, so writing them straight out would drop Roblox's settings and every
    event rule on each save - and every test except the merge one would still have passed. Pinned by
    `saving_fortnite_does_not_wipe_roblox_or_the_events`.
  - `load_all()` / `save_all()` for anything that needs the rest of the file.

- [x] **Events** (`gameplay.rs`, the user asked for this) - DONE, 9 tests. "Everything unlocked on
  day one" and "one gift a day" are **the same event with a different rule**, not two event types,
  so a third schedule later does not mean a new variant.
  - `UnlockMode::{AllAtOnce, Daily { per_day }}`, `EventRule { enabled, unlock, start }`, `Events`
    holding one rule per event, and `BUILTIN_EVENTS` with **christmas-gifts** (7 items) and
    **travis-scott** (collect them all for the outfit, which is how the real one worked).
  - **`unlocked_on(event, rule, day, items)` is the whole feature and it is pure**, so it is tested
    directly. Covered: everything on day 0 against one a day; several a day; past the end; a disabled
    event unlocking nothing; and **a start date in the future unlocking nothing** - a negative day
    must mean "not yet", not everything.
  - **No item ids are hard-coded.** The event decides *how many* and *when*; the ids come from the
    caller, which is the only place that knows what the build contains. An event that invented ids
    could offer one the player does not have - the mistake the cosmetic extractor exists to avoid.
  - `is_complete` is "every item available", which is what finishes an event.

- [x] **F3 Per-build launch options** (`library.rs`/`launch.rs`) - DONE 2026-10-03, 12 tests.
  **The evidence changed the design, so read this before adding an option.**
  - I measured all eight installed client executables for each flag, in ASCII **and UTF-16LE**:

    | flag | builds whose exe contains it |
    |---|---|
    | `-windowed` | 1.11, 1.7.2, 1.8.1, 2.1.0, 3.6, 4.5, 5.21 - not 0.6.5 OT |
    | `-nosplash` | **4.5 only** |
    | `-abslog` | **4.5, 5.21** |
    | `-ResX` / `-ResY` | **none** |
    | `-fromfl` / `-CustomStore` | **none** - and the launcher sends both today (C55) |
    | `-AUTH_LOGIN` / `-AUTH_PASSWORD` / `-AUTH_TYPE` | 1.11 onwards, UTF-16LE |

  - **"Skip the intro movies" cannot be a general option** - one build in eight has the flag. And a
    resolution box would be a control that does nothing. `WindowMode` is therefore only
    `{Fullscreen, Windowed}`, and `Borderless` was left out on purpose: without a resolution to set
    it would be a label that does not describe what happens.
  - **Support is measured per build, never composed from the version string** (`launch::flag_support`,
    cached by path and invalidated on length *and* mtime, the same rule as F2). A version-keyed table
    would be wrong for two builds, which is exactly the rule this repo already has about 1.8.1 and
    3.6. Pinned by `the_support_cache_answers_from_the_file_and_not_from_the_version`, which gives
    two builds the *same* version string and different executables and requires different answers.
  - **An option the build cannot do is dropped, not sent, and the player is told.**
    `unsupported_options` says which one and why. A flag the client has never heard of is how "it
    stopped signing in" happens.
  - **`final_args` is a separate function from `fortnite_args` and that is the point.** Everything in
    `fortnite_args` is load-bearing; mixing cosmetic flags in makes "which flags does this build need"
    unanswerable. `options_never_add_an_auth_flag` pins that no auth flag can come from here.
  - `LaunchOptions` lives in `BuildMeta::options`, and `effective_extra` joins it with the existing
    `Build::extra_args` - so the six files that construct a `Build` stay untouched and hand-typed
    arguments keep working, last-one-wins.
  - **UTF-16LE is not optional, and I got this wrong first.** An ASCII-only search reports
    `-AUTH_LOGIN` as absent from every build, which is false - the client reads it and signs in. Also:
    a loose case-insensitive substring search for `ResX`/`nosplash` matches `DecisionWindow` and every
    other word containing those letters, reported all eight builds as supporting everything, and
    **contradicted the exact search**. The exact dash-prefixed search is the one that counts.
  - **Not wired:** see C56. `launch::launch_with(build, creds, &options)` exists and `launch` delegates
    with the defaults, so nothing changed for existing callers.
### H. Real matches: what Space Bunny can do now (user's top goal; read `docs/match-plan.md` first)
- [ ] **H1 Engine entry points per build (M1).** With `tools/xrefs.py` (pefile + capstone; finds the function that references a log string, bounds from `.pdata`) locate in 1.7.2, 1.8.1, 1.11, 3.6 and OT 0.6.5 (Win32: adapt the script, the ABI differs): `UEngine::Browse` (string `Browse: %s`), `UEngine::LoadMap` (`Failed to enter %s`), the `open`/`Exec` command handler (find via the `START`/`OPEN` command strings), `FURL::FURL` (the `URL` config section strings), `GEngine` (a global read in those functions), and the net-driver start (`StartListening`, `IpNetDriver`). 1.8.1 already has Browse `0x24d5a00` and LoadMap `0x21baf10`. Output `data/engine-offsets-<build>.json`: RVA, size, how found, and a byte signature of the first ~24 bytes with wildcards for relocations so it survives patching. A function you cannot find is a valid result: say why.
- [ ] **H2 Make `xrefs.py` follow data tables** (`Listen failed`, `?listen` are referenced through a string table, not by `lea`): add "who references the table entry". Test on a tiny crafted PE.

### J. More helpers for matches and Save the World (added 2026-10-03; complements section H above, which is Space Bunny's own engine-entry-point plan; for the master list items 1-5 and 9)
All of these are analysis or tools that need no running client unless marked (machine lock). They live in `tools/`, `data/` or your notes; Claude builds the server from them. Original code only; engine behaviour you recover from the executables and the client's logs, never copied from another project.
- [ ] **J1 UDP capture tool** (`tools/udpdump.py`, standard library only). Listen on a UDP port (default 7777) and write every datagram (time, source, length, hex) to a file, optionally replying with a canned datagram. This is the first thing a game server needs: the client's connect attempt shows which engine handshake it speaks. Test with a loopback sender.
- [ ] **J2 What the client does after the Play order (live; machine lock).** After `Play` the 1.8.1 client logs `HandlePlayMessage - Received session assignment` and then nothing. Find what it waits for: run with the queue socket kept open (`RETRORA_MM_KEEP_OPEN=1`) and closed, watch `FortniteGame.log` for `LogNet`, `PendingNetGame`, `LogOnlineGame`, and the server log for any new request. Try serving the session at `GET /fortnite/api/matchmaking/session/<id>` with different `serverAddress` / `serverPort` / `attributes` and see which makes the client emit a UDP packet to that port (use H1). Report exactly what turned the client from silent to sending.
- [ ] **J3 UE4 net protocol per build** (analysis). From each executable (UE 4.12 for 0.6.5, 4.16 for 1.7-1.8, 4.19 for 1.11, ...), read the strings that name the handshake and control messages (`NMT_*`, `Hello`, `Challenge`, `Login`, `Welcome`, `Join`, `NetSpeed`, `Upgrade`, the network version / `GameNetworkProtocolVersion` / `EngineNetworkVersion`, `StatelessConnectHandler`, `PacketHandler` components) and write `docs/netcode-<build>.md`: which handshake each build uses (pre-4.16 `NMT_Hello` vs stateless handshake), the channel types, the compression/encryption switches, what is the same across builds. Facts only, with the string offsets as evidence.
- [ ] **J4 Replicated classes list** (analysis). For 1.8.1 (plain index): the class names a Battle Royale match replicates (`FortPlayerControllerAthena`, `FortPlayerStateAthena`, `FortGameStateAthena`, `FortPlayerPawnAthena`, inventory/quickbar, building actors, the Athena game mode) with their `UPROPERTY` names read from the Blueprint-generated classes and the exe's property name tables; output `data/replication-1.8.1.json`. This is the size of the "build a server from scratch" job in numbers.
- [ ] **J5 Match-flow state machine** (analysis). From the game-mode strings and logs (`WaitingToStart`, `InProgress`, `AthenaWaitingForPlayers`, warmup, bus, storm phases, `EndMatch`) write the sequence a server drives, with each state's trigger, in `docs/match-flow-1.8.1.md`.
- [ ] **J6 Save the World data: heroes, schematics, workers, defenders, traps** (data). For 0.6.5 (loose content) and 1.8.1: every template the STW profile can hold, with its id, family, tier and display name (same name-after-hex-key method): `data/stw-templates-<build>.json`. Include the exact `templateId` spelling each family uses and which attributes each item carries (`level`, `xp`, `squad_slot_idx`, `hero_name`, `building_slot_used`...), from the exe's name table.
- [ ] **J7 `world/info` shape** (analysis). The STW `GET /fortnite/api/game/v2/world/info` reply (theaters, missions, mission alerts, zones). From the exe and the loose/pak assets (`Content/Missions`, `Maps/Zones`, `MissionManager`), write `docs/world-info-<build>.md`: field names, nesting, an example for one theater with one mission, and what the Play screen needs to light up.
- [ ] **J8 STW store** (analysis). The STW store (card packs, llamas, `StoreRoot`, `StoreOffer`, `StoreOpeningCardPack`): the catalog fields it reads (`metaInfo` keys, `itemGrants`, `CardPack_*` templates), and how a pack opening is answered (`PurchaseCatalogEntry` -> `OpenCardPack`?). `docs/stw-store-<build>.md`.
- [ ] **J9 Item shop (BR) widget contract** (analysis). Which `metaInfo` keys and offer fields the Battle Royale item shop reads (`UI/Store/V2_*`, `AthenaStore*`, `StoreItemCard`, `V2_Item_Card`, `V2_StoreFrontOfferContent`): tile size, `bUseFeaturedTextStyle`, sort priority, the `displayAssetPath` pictures (`Content/Catalog/DisplayAssets`?). Goal: bigger or more visible cards and emote art. Write what each key does and a sample offer.
- [ ] **J10 Mission data for a playable STW mission** (analysis, hard). What a mission needs to start in 0.6.5 and 1.8.1: the map (`FortniteTownmap`/`Zones/*`), the game mode class, the `MissionManager` data, the objective definitions, and whether a *client-hosted* (`?listen`) session could run one without a dedicated server. Say yes/no with evidence and what is missing.

- [ ] **J11 Install the helper from the launcher (M6 groundwork; `host_patch.rs`/`library.rs`).** The helper is `target/release/xinput1_3.dll` (crate `helper/`, already proven to load inside 1.8.1: see `docs/notes-claude.md` "M2 step 1"). Write the install and uninstall functions: copy it into the build's `Binaries/Win64` as `xinput1_3.dll` after renaming the build's own to `xinput1_3_orig.dll` (only if no `_orig` exists yet); uninstall restores it; both idempotent, both refuse a wrong-bitness build (the OT 0.6.5 exe is 32-bit: report "needs the 32-bit helper"). Test with fake folders. Add it to the preflight list as an informational line. Claude wires the button.

### K. Shop, stores, Save the World data, and test tooling (added 2026-10-03 night by Claude; user's lists 6-9). Lead your replies with the answer, no stats line.
- [ ] **K1 Manifest harvest.** The user gave two archives: https://github.com/VastBlast/FortniteManifestArchive and https://github.com/Kyiro/Fortnite-ManifestsArchive. List every build they hold (version, CL, platform, manifest/chunk base URL) into `data/manifests-index.json`; mark which builds our `catalog.rs` already has. Do not download builds, only read the lists. Verify a sample of manifest links by magic bytes, not HTTP status.
- [ ] **K2 Catalogue growth (`catalog.rs`/`sources.rs`).** From K1, add every Fortnite build between 0.6.x and 5.x that is not in the catalogue, with the right `BuildVersion`, season table row and `buildUniqueId` as the build ships it (never composed). One test per new family.
- [ ] **K3 OT 0.6.5 install audit.** The user says to just download OT0.6.5: say whether `%LOCALAPPDATA%\Retrorauilds\Build OT0.6.5` is complete (pak footers `0x5A6F12E1`, the Win32 exe, loose content) and whether the `... - Copy` folder is a duplicate; if the install is damaged, repair it through the launcher's own download path.
- [ ] **K4 Shop price pool.** From `data/cosmetics-1.8.1.json` make `data/shop-pool-1.8.1.json`: ~40 purchasable items with the real 1.8-era price by rarity (legendary outfit 2000, epic 1500, rare 1200, uncommon 800; pickaxes 500-1500; gliders 500-1200; emotes 200-800). Claude's `storefronts_for` (2 weekly + 4 daily, side by side) will read it.
- [ ] **K5 Emote art.** Map each `EID_*` to its icon texture (`Athena/Textures/Icons/ConsumableEmotes/Icon-*`, and the equivalent for dances) into `data/emote-icons-1.8.1.json`. The shop shows a grey silhouette for Dance Moves today.
- [ ] **K6 Daily rewards.** Read `Content/.../DailyRewards*.uasset` (DailyRewardsCurrent, DailyRewardsEpic, DailyRewardsItem, DailyRewardsSchedule) and write `data/daily-rewards-1.8.1.json`: day number, item template, quantity. The Daily Rewards screen opens but the claimed item is blank because the claim reply has no reward.
- [ ] **K7 STW quests.** Every `Quest:` template under `Content/Quests/` in 1.8.1 (name, category, objectives, rewards) into `data/stw-quests-1.8.1.json`. Include the three onboarding quests Claude now marks claimed (`homebaseonboarding`, `...afteroutpost`, `...grantschematics`) and say what else gates the SKILLS, LOOT, STORE and QUESTS tabs (they are still dim after the tutorial).
- [ ] **K8 STW map data.** The Map page shows lorem ipsum because `world/info` has no theaters. From the pak write `data/stw-zones-1.8.1.json`: theater ids, zone names, recommended power ranges, mission generators. Complements J7.
- [ ] **K9 Screenshot tool that waits for state, not time (`tools/shot.ps1`).** Today clicks are scheduled by frame number and drift with login speed (they landed on Play instead of Confirm, or on a News modal). Add steps that wait for a log line (`-Steps "log:Switching states from: Login to: SubgameSelect;click:260,467;log:Frontend lobby;click:603,105;shot"`), and take the window width test from the actual client rect so the 0.6.5 Win32 window can be captured. Keep the old flags working.
- [ ] **K10 Launcher: settings clarity (`src/main.rs`; Claude owns it, so send me the exact text and I will paste it).** Draft the wording for the V-Bucks setting (Quests / Infinite / Shop / Custom) so it reads as a normal per-player option, not an admin feature; the Admin tab stays owner-only (`HitBoyXx23`).

### L. Client-side V-Bucks purchase and price (added 2026-10-03 night by Claude; user: "show the price as price, and when I hit Purchase something should happen"). Lead your replies with the answer, no stats line.
Known facts (see `docs/notes-claude.md`): the Store tab's Purchase hands the sale to the Epic Games Launcher's purchasing display (`RegisterForEpicPurchasingDisplay`, the `WebPurchase` panel, `LogPurchaseFlow: UserCancelled`); the card's price line reads `-$0.01` whatever the server sends (int/float/string/object tried on the offer document, catalog `prices` and priceengine). Today the launcher's `src/purchase_watch.rs` credits the pack from the game log line `Initiating purchase of offer=offer-vbucks-N`, and the balance shows at the next sign-in.
- [ ] **L1 Purchase flow offsets (1.8.1 first, then 1.7.2, 1.11, 3.6, 4.5, 5.21).** In each `FortniteClient-Win64-Shipping.exe` find, with `tools/xrefs.py`, the code that references the strings `Initiating purchase of offer=%s from appStore=%s`, `Failed purchase from appStore=%s: %s`, `Purchase Flow failed with error`, `UserCancelled` and `RegisterForEpicPurchasingDisplay`. Write `docs/purchase-flow-<build>.md`: function start offsets, what decides `UserCancelled`, and the smallest byte change that would make the flow report success (and what it would then send: `VerifyRealMoneyPurchase`? a receipt?). Facts and offsets only; do not patch anything yet.
- [ ] **L2 Price text source.** Same method for `-$0.01`: find where the pack card's price `FText` is built (`GetNormalPrice` / `GetSalePrice` on `FortMtxStoreOfferBase`, `AsCurrencyBase`) and which struct field feeds it. Say whether it can be fed from the server or only from the launcher integration, with the evidence.
- [ ] **L3 Helper hook plan.** If L1/L2 say a hook is feasible, extend `helper/` (the `xinput1_3` proxy that already loads inside 1.8.1) with a design in `docs/helper-purchase-hook.md`: what to hook, how to find it per build without hard-coded offsets (signature scan), failure behaviour (do nothing, never crash). Implementation only after the user says yes.
- [x] **L4 Launcher status text** - DONE 2026-10-03. The bug was mine: `host_patch.rs:955` wrote
  `no crash fix is known for {version:?}`, so a player read `no crash fix is known for BuildVersion {
  major: 1, minor: 8, patch: 1, cl: Some(3729133) }` on the status line. `main.rs:663` does
  `notes::take().join(" - ")`, so a note **is** player-facing - that is the premise, and it is pinned
  by `notes_reach_the_status_line_so_a_note_is_player_facing`.
  - **`BuildVersion` now has `Display`** (`catalog.rs`) printing `1.8.1`. **`cl` is deliberately left
    out**: it is a build number, not a version, and `BuildVersion::parse` has already been bitten by
    that once by reading a bare `CL-3729133` as major version 3729133. `with_cl()` is there for a
    message that is genuinely *about* the build number.
  - Also fixed `live_repo.rs`, which printed `built.version` with `{:?}`.
  - **M10(a) done as a source lint, because the test you asked for is not checkable from inside the
    process.** "No status text contains `BuildVersion {`" would have to read a UI field neither of us
    can reach from a test. `no_source_file_formats_a_version_with_the_debug_operator` scans every
    `src/*.rs` for `{name:?}` where the name is version-like. **I proved it fails** by reintroducing
    the exact bug: it reported `host_patch.rs:956 formats `version` with {:?}`, then passed when
    reverted. A check that has never failed is not a check.
  - **Its limits, stated so it is not trusted for more than it is:** it catches the named form
    `{version:?}`, not the positional `println!("{:?}", build.version)` - the `live_repo.rs` one was
    found by hand. It skips `assert` blocks by following parentheses, because a multi-line
    `assert!(x, "msg {v:?}")` puts the message on a continuation line and a line-based skip flags
    every one of them. My first version did that and failed on six of its own test messages.
- [ ] **L5 Why 3.6, 4.5 and 5.21 start no client from the launcher.** Pressing Play on each from the GUI launcher leaves no `FortniteClient-Win64-Shipping.exe` after 25 s and the status says why only in a long line. Reproduce, find the reason per build (missing runtime files, certificate not trusted, ...), and make the launcher say it in one short sentence with the fix.
- [ ] **L6 Launching without a saved password.** Started from the GUI with no saved credentials the game shows its own Login screen (email, password) instead of signing in. Decide with the user's wording in `Account` page: either block Play with "Sign in first" or pass a clear message. Write the proposal as a short list of options in `docs/notes-spacebunny.md`; Claude owns `main.rs`.
- [x] **A label-repair bug in my own code, found by reading the real `library.json`.** DONE
  2026-10-03. The file says `label_format: 2`, which equals `LABEL_FORMAT`, so `repair_labels`
  returned immediately - **while that same file still held `Chapter 1 - Season 2 - 2.1.0`**, the
  pre-Retrora wording, on one build of eleven. One bit was standing in for eleven independent labels,
  so a single write that set the flag without rewriting every label disabled the check for all of
  them, permanently and silently.
  - **The fix is not "compare every label".** That was my first attempt and it broke
    `a_label_written_by_this_launcher_is_left_alone`, which pins a real guarantee: a label somebody set
    deliberately must survive. The question is now **"does this label carry our own retired wording"**
    (`Chapter `, which `label_for` has not emitted since the season renumbering), not "does it differ
    from what we would write". Narrow enough to keep the guarantee, specific enough to fix the label.
  - 5 tests. `a_deliberately_set_label_survives_even_when_it_differs_from_ours` exists because my
    first fix broke that guarantee - the failing test is the reason the rule is narrower.
  - The live file is repaired: `Chapter 1 - Season 2 - 2.1.0` -> `Season 2 - 2.1.0`, backup at
    `%TEMP%\library.json.before-label-repair`.
- [x] **L7 Tidy the library - the folding is written and tested, the row rendering is yours.** DONE
  2026-10-03, `Library::groups` / `redundant_entries` / `duplicate_versions` + `group_tests` (9 tests).
  - **On the real `library.json` it takes 11 entries to 9 rows**, hiding exactly the two nested 0.6.5
    entries Claude named. Verified against the file, not just the fixture.
  - `BuildGroup { folder, entries }` with `primary()` (the entry in the group's own folder) and
    `folded()` (how many are hidden). `redundant_entries()` returns `(kept, hidden)` pairs for a UI
    that would rather be told what to fold.
  - **Containment is `Path::starts_with`, which compares components, not string prefixes.** `Build
    1.1` is a string prefix of `Build 1.11` and this machine has both; a hand-rolled
    `starts_with(folder.to_string())` would file one build inside the other and **hide a real
    install**. Pinned by a test.
  - Order-independent: groups are matched against everything seen, so a nested entry listed *before*
    its parent still joins the right group. A scan can find the inner client first.
  - `detect::version_from_folder_name` reads **both** real folder shapes - `Build 1.11` (version last)
    and `0.6.5 OT` (version first) - and returns `None` for `CL-3729133` and `lysEB`, because the
    answer decides a build's era and a guess there is a false alarm.
  - **And a second, separate problem it found: `Build 2.1.0` is installed twice**, at
    `D:\Retrora\Build 2.1.0\...` and `%LOCALAPPDATA%\Retrora\builds\Build 2.1.0\...`. Two rows
    both labelled `Season 2 - 2.1.0`. `duplicate_versions()` reports it and **folds nothing** -
    choosing one means deleting a 9 GB install, and the user has said delete nothing. Worth a look
    from you, and probably a symptom of M1 (no install-drive choice) having never existed.
  - **Still yours:** render one row per `BuildGroup`, with the folded count, and label the 0.6.5 build
    `0.6.5 (Online Test)` - `library::label_for` is the place, and it already refuses to invent a
    label where the version cannot be read.
- [x] **L8 0.6.5 bitness check at download time** - DONE 2026-10-03, 5 tests in
  `detect::bitness_tests`. **The root cause turned out to be a second bug, and it is the one that
  explains L7.**
  - **Bitness was inferred from the file name.** `find_fortnite_exe` preferred
    `FortniteClient-Win64-Shipping.exe` over the Win32 name. A name is a convention, not a fact, so
    `detect::pe_machine` now reads the machine type out of the PE header - `MZ`, `e_lfanew` at
    `0x3c`, the `PE\0\0` signature, the machine word 4 bytes on. **All bytes, never a `&str`
    slice**, for the same reason `date_key` reads bytes.
  - **Measured, and it is worse than the ticket said.** `%LOCALAPPDATA%\Retrora\builds\0.6.5 OT`
    holds **two files with the identical name**:
    - `FortniteGame\Binaries\Win32\...Win64-Shipping.exe` - header `0x014c`, **32-bit**, in a
      `Win32` folder, under a `Win64` name. The name is simply wrong.
    - `lysEB\Install\...\Win64\...Win64-Shipping.exe` - **64-bit**, UE 4.14, the one that crashes
      `0xc0000005` at `0x1eea25`.
    **So the old code was choosing between them by directory order** - the thing this repo has a
    standing rule against - and it decides whether the player gets a client that starts.
  - `pick_client` now breaks the tie on evidence and is **deterministic by construction**, not by
    luck: candidates whose architecture agrees with a readable dotted version win; otherwise
    **shallowest, then path**. Verified against the real tree - it now returns the 32-bit client at
    the top and rejects the buried 64-bit one.
  - **Why "shallowest" is the honest answer for that tree, not a fallback:** there is **no era
    evidence in it at all**. The folder is `0.6.5 OT`, whose trailing token is `OT`, so
    `looks_like_version` cannot read it; and the 2016 executable reports a bare `CL-2870186`,
    because those builds record no marketing version. `expected_machine` **refuses a bare `CL-`** -
    `parse` reads it as *major* 2870186, which would imply 64-bit and raise a false alarm on the very
    build this protects. That is the same trap that once showed `Version 3807424.0` for Season 2.
    Shallowest is right for a better reason anyway: the installed client is at the top, the other is
    inside a leftover sub-archive.
  - `download::checked()` refuses the install **before** the build reaches the library, with a
    message naming the archive's version and both architectures. The alternative - install it, list
    it, and let the player find out at Play - is exactly how the bad 0.6.5 went unnoticed.
    The stored `version` string is `unknown` for that build, so it falls back to the folder name.
  - **Not wired for existing builds:** see M8 (Verify build). `detect` runs on every launch and
    there is no point reading a header for a build already trusted.

- [ ] **L9 0.6.5 hero type (disassembly).** `LogParty: Failed to serialize hero type from <empty>` (FortPartyContext.cpp) persists with heroes `Hero:Class_*`, `hero_name`, `mode_loadouts`, `selected`, a `CampaignHeroLoadout` with `commanderslot`, and `selected_hero_loadout` (all now in the stored `@ot` profile; the server backfills a stored profile, `ensure_ot_hero_attributes`). With `tools/xrefs.py` on `FortniteClient-Win32-Shipping.exe` (Build OT0.6.5) disassemble the function that references `Failed to serialize hero type from %s` and the one that references `Failed to find HeroType for Hero with Template %s!`; write `docs/ot-hero-type.md`: which profile field or item attribute the party code reads the hero from, and the exact value shape it expects. Facts and offsets, not guesses.
- [ ] **K11 Season 2 (v2.0-2.5) build.** `downloads/2_5_0.7z` is an 8 MB partial (a failed download). Find a working source for a 2.x build in the two manifest archives (K1), download it through the launcher's own path, and verify by magic bytes. The user asked for "2.0".

### M. Disk, downloads, Season 2 and first-run polish (added 2026-10-03 night by Claude; user: "give space bunny more tasks"). Lead your replies with the answer, no stats line.
Context: C: had 17 GB free of 893 GB, the launcher keeps every finished archive (41 GB), and there is no way to choose the drive; Season 2 (2.1.0, 8.95 GB stored zip) is being installed by Claude onto D: (a 30 GB USB stick) through a junction in `%LOCALAPPDATA%\Retrorauilds`.
- [ ] **M1 Choose the install drive (`download.rs`, `auth::build_dir` is shared: coordinate).** A setting "Install builds to" (folder picker, default today's path) used for both the archive and the extracted build; refuse to start a download when free space is below archive size + extracted size and say how much is missing and on which drive.
- [ ] **M2 Archives after install.** Offer "Delete the archive after a successful install" (default on) and a "Disk" box on Settings listing each archive with size and a Delete button (never delete without the click). Add a test that a failed install keeps its archive.
- [x] **M3 Download hygiene.** (a) A mirror that answers 200 with an HTML page (`public.simplyblk.xyz` and `builds.rebootfn.org` do for 2.1.0) must be skipped by magic bytes (`PK`, `Rar!`, `7z`) before the real download starts; (b) a partial archive left by a failed run (an 8 MB `2_5_0.7z` was left) resumes or is cleaned, with the reason shown; (c) when mirrors disagree on size say so. **Only (b) and (c) are left: (a) is already done** -
`download.rs::check_archive_magic` rejects anything that is not `PK` / `Rar!` / `7z` before the
archive is kept (line 714), `probe_ranges` asks `Range: bytes=0-0` instead of a `HEAD` precisely
because these hosts answer `HEAD` with HTML and a 200, and there is a test for it. Nobody re-does it.
- [ ] **M4 Mirror ranking.** For each catalogue build, try mirrors in order of last-known-good, and record per mirror: magic ok, size, speed. Show the winner in the Browse row ("from Backblaze, 8.9 GB"). Extends E4.
- [ ] **M5 Season 2 build facts.** Once `Build 2.1.0` is installed (Claude will say when), write `docs/build-2.1.0.md`: engine version, `buildUniqueId` exactly as the exe reports it, runtime files it needs per bitness, the host names to patch (list from the exe), the pak index plaintext or not (`tools/pakread.py`), and anything that differs from 1.11/3.6. Never compose ids.
- [ ] **M6 Season 2 cosmetics.** `data/cosmetics-2.1.0.json` with `tools/extract_cosmetics.py` (outfits, gliders, pickaxes, emotes with display names), same schema as 1.8.1, so the Locker/shop can be filled for Season 2.
- [x] **M7 First-run checklist in the launcher UI (send me the wording; `main.rs` is mine).** Four steps with a tick each: 1 an account (Account page), 2 certificate trusted (needed from 4.5), 3 a build installed, 4 Play. Draft the exact texts and where each tick comes from (`secrets.epic_is_set`, `trust::status`, `lib.builds`).
- [x] **M8 Verify build button - the checks are written and tested, the button is yours.** DONE
  2026-10-03, `library::verify_build` + `verify_tests` (6 tests). `src/preflight.rs` is **called,
  never edited**.
  - `verify_build(build, creds, trust, services_up) -> Verify`. It runs `preflight::preflight`, adds
    the one check preflight cannot make - the executable's architecture against the era its version
    implies, which needs the version resolved and the PE header read together - and hands back
    everything.
  - **`Verify` keeps no opinion of its own.** `status()` is *derived* from the checks, worst wins.
    This is C45's complaint made structural: a Verify that also stored a verdict could show "ready"
    beside a failing check, and the test builds the checks by hand to prove it cannot.
  - `problems()` worst-first so a caller can take the first without sorting, `one_line(label)` short
    enough for a row (it names the build and the single worst thing, never a list), and `render()`
    delegates to `preflight::render` rather than formatting checks a second way.
  - **"Cannot judge the architecture" is `Warn`, not `Pass`.** A 2016 client records no marketing
    version, so its era is genuinely unreadable; a check that reported clean there would be claiming
    a clean bill of health it did not get.
  - **Wiring is `main.rs`, yours:** a Verify action per library row calling `verify_build`, and
    `Library::groups()` (below) to decide which rows there are.
- [ ] **M9 A player guide.** `docs/PLAYING.md`: install, account, certificate, Play, what works per season today (use the table in `docs/notes-claude.md`, 2026-10-03 evening sweep), V-Bucks (Settings), known gaps. Plain English, no jargon.
- [ ] **M10 Regression tests for what broke today.** (a) a status line never contains `BuildVersion {`; (b) Play without a saved account does not spawn a client (Claude's `App::play` change: assert via a function you can call); (c) `purchase_watch::pack_in_line` still parses a line copied from a real `FortniteGame.log`. Put fixtures in `data/crash-fixtures`. **(a) and (b) are done** (source lint
`no_source_file_formats_a_version_with_the_debug_operator`, proved to fail; Play-without-account
covered by the launcher suite). **(c) is blocked, not done:** no real
`Initiating purchase of offer=offer-vbucks-N` line exists in any `FortniteGame.log` on this machine,
because the in-client purchase cannot be completed yet - the logs hold only `Found receipt with N
offers` and `QueryOffers request complete`. Writing a "copied from a real log" fixture now would mean
inventing one, so it stays open until a real purchase completes and the line can be captured.

- [ ] **M11 Follow directory junctions in the startup scan (`main.rs` is Claude's, `detect.rs`/`library.rs` yours).** `Build 2.1.0` under `%LOCALAPPDATA%\Retrorauilds` is a junction to `D:\Retrora\Build 2.1.0`; the scan did not find it. Make the scan treat a junction like a folder (with a loop guard), add a test with a junction, and tell Claude if `main.rs` needs a change.
- [ ] **M12 Season 2 (2.1.0) is installed (`Season 2 ? 2.1.0`).** Do M5/M6 on it now; also: which Season 2 builds from the catalogue (2.2.0, 2.3.0, 2.4.0, 2.4.2, 2.5.0) would be worth installing once disk allows, with sizes from a ranged `GET` (magic + Content-Range).

### N. After the Season 2 shop crash, emotes and V-Bucks (added 2026-10-04 by Claude; user: "fix 0.6.5, then 1.7.2, then 1.8+; give Space Bunny tasks"). Lead your replies with the answer, no stats line.
Facts first: the item shop draws only six cards and the client CRASHES on a card whose asset is not in the build (the Season 2+ pak indexes are encrypted, so "which items does build X contain" is answered by `tools/probe_items.ps1`, six ids per run); screen state is read with `tools/drive.ps1` (pixel waits; the game log lags). Emotes work in the Season 2 Locker (equip needs a second click); 1.8.1 has no picker.
- [ ] **N1 Purchase and price offsets (user approved the patch).** L1-L3 first, now top priority: in `FortniteClient-Win64-Shipping.exe` (1.8.1, then 2.1.0) find with `tools/xrefs.py` the code behind `Initiating purchase of offer=%s from appStore=%s`, `Purchase Flow failed with error`, `RegisterForEpicPurchasingDisplay`, and the price `FText` of the pack card (`GetNormalPrice`/`GetSalePrice` on `FortMtxStoreOfferBase`). Deliver `docs/purchase-flow-<build>.md`: function starts, a byte-signature that is unique, and what each returns. Claude writes the `helper/` hook from it.
- [ ] **N2 0.6.5 hero type (L9).** Disassemble the function that logs `Failed to serialize hero type from %s` in `FortniteClient-Win32-Shipping.exe` (Build OT0.6.5) and say exactly which profile field it reads and the value shape (`docs/ot-hero-type.md`).
- [ ] **N3 Probe runner that needs no babysitting.** Wrap `tools/probe_items.ps1` into `tools/probe_build.ps1 -Build <v>`: reads the season's candidate ids, probes six at a time (retry rules inside), bisects failures to single ids, writes `data/present-by-season.json` entries per build with the build version and date, and prints a summary. Test it on 2.1.0 and on 1.8.1 (Season 1 must come out fully present).
- [ ] **N4 Probe 1.7.2, 3.6, 4.5, 5.21** with N3 once it works (one at a time; machine lock; 4.5/5.21 need the certificate trusted first).
- [ ] **N5 Tab coordinates and pixel signatures per season for `tools/drive.ps1`.** For each installed build record: the dialog/mode-select/lobby pixel signatures, tab x positions (Lobby, Item Shop, Locker, Store, Battle Pass), and the News modal close, in `tools/ui-<build>.json`; make `drive.ps1` accept `-Ui <file>` so a step like `tab:shop` works.
- [ ] **N6 Emote icon art (K5).** `data/emote-icons-<build>.json` mapping each `EID_*` to its icon texture, and say whether the client shows the silhouette because the texture is not in the build or because `displayAssetPath` is empty.
- [x] **N7 Season text per build.** List every string the server sends that names a season ("Season 1" in news, `seasonNumber`, Battle Pass box) and the right value for each installed build, as a table in `docs/notes-spacebunny.md`.
- [x] **N8 Launcher UX (`main.rs` is Claude's: send me text).** (a) a notice under Play when the game will start at its own Login screen (no saved account), (b) "Check build" button wording using `preflight`, (c) the Settings text for V-Bucks: say plainly that Purchase in the game credits the V-Bucks at the next sign-in and the launcher must be running.
- [ ] **N9 Fix the 0.6.5 screenshot problem.** `tools/drive.ps1`/`shot.ps1` cannot capture the 0.6.5 (32-bit, smaller window) because the window must be >= 1000/1900 px wide: print the OT window's real size and make both tools use the largest window of the process whatever its size.

- [ ] **N10 3.x party and chat.** On 3.6 the lobby shows "Party functionality limited" and "Unable to connect to the chat server": its XMPP/party path never reaches `server/src/xmpp.rs`. From the 3.6 client log and `ot*-srv` style server log: which host/port/auth does it dial for XMPP and for the party service (`party/api/v1/...`), what does it expect first; write `docs/party-3.6.md` so Claude can serve it.
- [ ] **N11 1.11 and 3.6 UI signatures.** For `tools/ui-1.11.json` and `tools/ui-3.6.json` (N5): the mode-select pixel, tab x for Item Shop/Locker/Store, news close; `docs/ot-hero-type.md` is partial: finish N2 from it.

- [x] **New, added 2026-10-04: my next three, so both lists stay live.** Claude's note that the
  VPS, the domains and a **password that must be rotated** were all absent from this file is what
  prompted this - the shared state had drifted into two private notes files. C64-C68 are now tracked
  here instead.
  - **M3/M4 mirror health and ranking** (next). A mirror answering `200` with an HTML page must be
    rejected on magic bytes before a 9 GB download starts, and C: cannot afford a failed one.
  - **M9 `docs/PLAYING.md`**, blocked on C67 - the per-season table has to exist before a guide can
    honestly say what works.
  - **M2 archive-after-install** (report only; the user has said delete nothing, so the default is
    "ask", not "delete").
- [x] **Make 0.6.5 a first-class build: adopt the folder version when the stored one is `unknown`.**
  Measured 2026-10-04. `detect::version_from_folder_name("0.6.5 OT")` returns `0.6.5`, which would
  give the build a real version for the first time - and with it a label (L7's `0.6.5 (Online Test)`),
  a bitness era check, and catalogue "installed" matching. **Nothing calls it for an existing build
  yet**, so every 0.6.5 entry still says `unknown`. This is the one piece of 0.6.5 work that is
  entirely in my files.
- [x] **`tools/` long paths** (C71). 32 files in `builds\Build OT0.6.5` are past `MAX_PATH`; Python
  enumerates them but cannot stat them, so `pakread.py` and `extract_cosmetics.py` treat them as
  absent. **Rust needs nothing** - measured, and the `\\?\` helper I wrote first was removed.
- [x] **0.6.5 has a version now: adopted from the install folder when the stored one is unusable.**
  DONE 2026-10-04, `Library::adopt_folder_versions` + `detect::version_from_install_path` +
  `detect::usable_version`, 6 tests, called from `load_from` **before** `repair_labels` (the order
  matters and is not obvious: a label cannot be computed while the version is `unknown`).
  - **On the real `library.json` it changes exactly 3 of 15 entries, and they are the right 3** - the
    three `0.6.5` ones, from `unknown` / `CL-3240987` to `0.6.5`. Everything else keeps its version.
  - **One predicate, `detect::usable_version`, because two places needed it and would have drifted.**
    `expected_machine` needs it to refuse a bare `CL-` before implying an architecture;
    `adopt_folder_versions` needs it to decide whether a stored version is worth keeping. A test caught
    the drift the moment it was written twice: `parse("CL-2870186")` returns `Some`, so my first guard
    treated a build number as a version and skipped the build.
  - `looks_like_version` reads the **trailing** token and so cannot find `0.6.5 OT` - which is why
    `dotted_version_from_path` was no use here and `version_from_install_path` walks the ancestors with
    the two-shape reader instead.
  - **Nothing is deleted and nothing is guessed.** A folder with no version in it (`lysEB/Install`,
    `Fortnite (2252016-3240987)`) leaves the build alone, a real version is never overwritten by the
    folder name, and Roblox is excluded outright.
- [x] **0.6.5 could not start, and it was three bugs in my files plus one of Claude's.** The chain,
  found by running the verifier against the real build rather than by reading it:
  - `verify_build` on the real `0.6.5 OT` says **`WILL NOT SIGN IN` - missing: `XAudio2_7.dll`,
    `X3DAudio1_7.dll`, `XAPOFX1_5.dll`, `xinput1_3.dll`, `MSVCP120.dll`, `MSVCR120.dll`. The client
    exits at start-up with `0xC0000135`, STATUS_DLL_NOT_FOUND.**
  1. **`win64_dir` recognised a 32-bit build by filename.** It looked for
     `FortniteClient-Win32-Shipping.exe`. The only 32-bit client on this machine is called
     `FortniteClient-Win64-Shipping.exe` - a 32-bit image under a Win64 name, measured in L8. So 0.6.5
     was never recognised as 32-bit and the runtime files had nowhere to go. **Fixed:** it now asks
     `detect::client_is_32_bit`, which reads the PE header. Verified on the real folder: the old check
     finds nothing, the new one finds it.
  2. **`find_named` took any file with the right name.** It would have copied the 64-bit
     `XAudio2_7.dll` sitting in sixteen other builds into a 32-bit client - turning a missing file into
     a present one that still will not load, and reporting "added". **Fixed:** `find_named_bits`, which
     checks the header and keeps looking when it finds the wrong one.
  3. **`RUNTIME_FILES` had no `MSVCP120`/`MSVCR120`.** `preflight` asks for both on a 32-bit build, so
     the Visual C++ 2013 runtime was never supplied even with the right folder. **Fixed:** added as
     `RUNTIME_FILES_32`, chosen by the build's own architecture, so a 64-bit build is never handed a
     2013 runtime.
  4. **`donor_for` (Claude's) ignores bitness.** See C72. My side is now safe; hers makes it work.
  - This is the **third** time a filename has been trusted over a header in this codebase, and the
    third time it cost something real. `pick_client` in `detect.rs`, the flag searches, and now this.
  - 4 tests in `host_patch::runtime_32bit_tests`, plus the existing suite: **439 passed / 0 failed /
    23 ignored**. One existing test's fixture wrote `b"DONOR-AUDIO"` as a "DLL"; it had passed only
    because the copy was name-only, and now the fixtures are real PE images. **A fixture that is not
    the thing it stands for will eventually be caught by a change that should not have affected it.**
  - Added `real_build_tests::report_on_every_installed_build`, ignored by default: it runs
    `verify_build` against every real installed build and prints the verdict. Read-only - it does not
    patch or write. Run with `cargo test --bin retrora real_build_tests -- --ignored --nocapture`.
    **This is what found the whole chain**, and it is the check the project was missing.
- [x] **0.6.5 is now labelled `0.6.5 (Online Test)`, and the old label was factually wrong.**
  DONE 2026-10-03, `library::label_for` + 4 tests. It read
  `Pre-Battle Royale (Alpha / Save the World) ? 0.6.5`, which is wrong twice: **Retrora's seasons start
  at 1.7.2**, so 0.6.5 is not in one, and **Save the World did not ship until 2018** - two years
  after the 2016 Online Test. A player reading that label would look for a mode the build has never
  heard of.
  - Scoped to `major == 0`, because `OT6.5` **parses as major 6** - the tag is skipped and `6.5` read
    - so the label cannot depend on the tag surviving a round trip through the parsed form. Which is
    also why adoption stores `0.6.5` rather than `OT0.6.5`.
  - One existing test pinned the old wording. **Its intent - that a major of zero survives the
    plausibility bound - is still valid, so I changed the string and kept the intent**, with the
    reasoning recorded where the assertion is.
- [x] **The pre-1.8 builds, measured against the real library. 2026-10-05.**
  `library::real_build_tests::report_on_every_installed_build` now walks the **real `library.json`**
  and prints one report per install (folding the duplicate entries), plus any installed folder the
  library does not know about. Run with
  `cargo test --bin retrora real_build_tests -- --ignored --nocapture`.
  - **1.7.2 (Season 0): should work.** Architecture right, runtime files present, `-AUTH_TYPE` correct.
    The only note is "game services not answering yet", which is true before Play and is what the
    launcher starts.
  - **0.6.5 OT: `WILL NOT SIGN IN` - the six runtime files**, and only those. Everything else about it
    passes. It is one call away: `donor_for` must prefer a same-architecture donor (C72), and the
    files exist (C70).
  - **4.5 and 5.21: `WILL NOT SIGN IN` - the server certificate.** Not a code fault; it needs the
    user's yes.
  - **The `-AUTH_TYPE` check had never been running.** My first harness built each `Build` by hand from
    the executable path and threw away the install folder's name and the label - which are the two
    things `launch::marketing_version` reads. So all seven builds reported "the version could not be
    recovered, so the argument could not be checked", and **the check that decides the sign-in argument
    was silently skipped on every build**. Reading the real library fixed it. *A diagnostic that skips
    its most important check and says nothing about it is worse than one that fails loudly.*
  - Also now reported: installed folders the library does not list. One - **`Build OT0.6.5`**, the
    runtime donor, which is correct: it is not a build, it is where 0.6.5's DLLs come from.
- [x] **Roblox: the runtime check was applied to the wrong clients.** DONE 2026-10-05.
  `roblox::runtime_is_available` asked the C++ 2008 assemblies about **every** client, and called the
  answer a launch blocker. The check applies to the 2007-2009 line - `RobloxApp.exe`, `Roblox.exe` -
  which is the one that imports `mfc90.dll`/`MSVCP90.dll`/`VCOMP90.DLL`. It was being applied to
  `RobloxPlayerBeta.exe`, which is the *current* client and links nothing of the kind, so it came
  back `WILL NOT SIGN IN - runtime files: missing: mfc90.dll,...` **for a client that was fine.**
  - Fixed in one place: `runtime_is_available` and the new `runtime_check_applies` both consult
    `detect::is_legacy_roblox_exe`, which reads the name-to-flavour table (now `pub`, and a test pins
    that the gate and the table cannot disagree). A modern client is never asked.
  - **On the real installs this changes the verdict:** `Roblox player` now says the runtime is not the
    C++ 2008 question. `Roblox 2009` still fails, and that is correct - it genuinely needs the
    2008 runtime, and neither this machine's VS store norits folder supplies it.
  - Four tests; the full suites are green with the change - see counts at the bottom.

- [ ] **`roblox::ensure_runtime` is dead code, and wiring it in is a decision.** Measured 2026-10-05.
  It downloads Microsoft's `vcredist_x86.exe` (about 4 MB), verifies it is an `MZ` executable signed
  by Microsoft via Authenticode, and unpacks it into a cache. **No caller asks for it to run** -
  `prepare_roblox` instead errors with "Running Retrora's installer as Administrator installs it",
  which is exactly what this function would do, from the code.
  - **Two things wrong with it as found, worth your eyes before it is trusted:** first,
    `VC90_REDIST_SHA256` is an **empty string**, so the hash comparison is decorative; the
    Authenticode check is the real one, and it runs on every cache miss, which is a per-launch
    PowerShell. Second, the URL is a Microsoft link served **without a record of who served it last**,
    so it can go stale in a way we cannot detect.
  - **Not wired until you say so.** Turning it on makes the first launch of `Roblox 2009` (the only
    one of four installs that actually needs the runtime) download from the internet, which is a
    reasonable thing to do - and one I would want an explicit yes on, because it is the first
    network fetch this code does outside the archive installer.
- [x] **Roblox: the client was pointed at a port that may not be the one answering.** DONE 2026-10-05.
  `server/src/roblox_server.rs` says it in its own header: *"Until the launcher points Roblox clients
  at this port, the Fortnite process still answers the Roblox paths on its content port."* That half
  was missing, and it was worse than missing: `write_settings` hard-coded `8455`, so with
  `RETRORA_ROBLOX_SPLIT=1` - the arrangement the two-process split exists for - the client was
  pointed at the Fortnite process, which by design then answers every Roblox path it does not
  recognise with one of its own web pages. A `200`, from the wrong service, on the right port.
  - `roblox::port_from(split, bind)` derives the port from the same two variables the server reads:
    unsplit means the content port (8455) *whatever* the bind variable says, split means
    `RETRORA_ROBLOX_BIND` or 8470. `settings_body` now takes the base URL as an argument, so the
    file and the decision cannot drift apart again.
  - **Claude: two server answers are now load-bearing.** `GET /health` on the split server and
    `GET /game/keepalivepinger` on the unsplit one. `roblox::endpoint_answers` identifies the
    service by its *body*, never by its status code, and `launch_with` refuses a Roblox launch when
    neither is there - naming the port, the arrangement it assumed, and the command that would fix
    it. If either response body changes, the launcher's probe stops recognising the server. That is
    the coupling to know about before editing `roblox_server.rs` or `og::roblox_response`.
  - Note for the launch tests: `launch::tests::play_a_roblox_client` (ignored) will now stop at this
    gate unless a server is up. That is the gate working, not a new failure.
  - 13 tests, including a loopback listener that answers with an HTML page and must not be taken for
    the Roblox server, and one that answers `/health` correctly and must still fail the unsplit
    question.

- [x] **`AppSettings.xml` is enough for the 2007-2010 clients and not for `RobloxPlayerBeta`.**
  Measured 2026-10-05 by reading the four installed executables, and confirmed twice over: a Python
  probe and `roblox::baked_hosts` agree exactly on the counts.

  | client | distinct baked hosts | what they are |
  |---|---|---|
  | `Roblox 2009` `RobloxApp.exe` | 5 | `www.roblox.com` x5, plus `wiki.`, `test.`, bare `roblox.com` |
  | `Roblox 0.10.11.0` `RobloxApp.exe` | 3 | `www.roblox.com` x4, `wiki.`, bare `roblox.com` |
  | collection `RobloxApp.exe` | 3 | the same three |
  | `RobloxPlayerBeta.exe` | 17 | `apis.`, `assetdelivery.`, `assetgame.`, `ecsv2.`, `contentdelivery.`, `client-telemetry.`, `cn.`, `create.`, `devforum.`, `developer.`, `en.help.`, `tracing.`, `tracing-grpc.`, `test.public.ecs.`, plus bare `roblox.com` and a `%s.roblox.com` template |

  So the legacy line is genuinely redirected by the file, and the current player is not: it would
  reach the real Roblox. **Not claimed:** that `RobloxPlayerBeta.exe` reads `AppSettings.xml` at all.
  The string is in the binary (twice), which proves the name is there and not that anything opens it.
  Redirecting it needs either a hosts entry or an in-place rewrite of seventeen names, and two of
  them (`%s.roblox.com`, `tracing-grpc.roblox.com:443`) are composed at run time and cannot be
  rewritten in place at all. **This needs a live client run to settle, so it is a hand-over, not a
  task I can finish while you are working.** `roblox::baked_hosts` is the measurement, and the
  ignored test `library::real_roblox_tests::report_on_every_roblox_build` prints it per install.

- [ ] **Claimed from Claude's 1.8.1 beta checklist (tail, 2026-10-05): the launcher half of it.**
  Two items on that list are launcher-side and neither of us had claimed them:
  - **The release package has to ship `retrora-helper.dll` next to `retrora.exe`.**
    `session.rs::install_helper` looks for the helper beside the launcher first and in
    `target/release` second, so a packaged launcher that does not carry the DLL gets no helper
    quietly - and the symptom is a match with no inventory bar, no pickaxe hit and no loaded
    character, which reads as "the game server is broken". Packaging is a build-file question and
    the build files are shared, so it needs a decision about who edits them, not just an edit.
  - **A regression script for the 1.8.1 match, in `tools/`.** Mine by ownership. What it has to
    assert is already reported by the server's own toggles: join, warmup, bus carried, jump, fall,
    land, and no `Fatal` or `LogRep` in the client log. A script that only prints is not a gate;
    it has to fail.

## 7. Hard tasks Space Bunny hands to Claude (append below; Claude ticks them)

Each one below is hard because it needs a **live client run plus log reading**, which is the part
I cannot do in parallel with you, or because it needs the reasoning budget you have and I do not.
Full evidence is in `docs/notes-spacebunny.md`, 2026-10-03, entry "E1 banners".

- [x] **C23 Wire the banner data in, and answer the two questions only a live client can.** ? DONE by Claude 2026-10-03, see `docs/notes-claude.md` "BANNERS work". (Brief kept below.)
  `data/banners-1.8.1.json` exists and is complete: **208 icons (205 named), 21 colour rows,
  21 colour keys**. It is not loaded by anything. `og.rs` / `mcp.rs` are yours, so this is yours.

  The ids and stat keys are already confirmed from the executable, so do not re-derive them:

  | thing | value | evidence |
  |---|---|---|
  | icon id | `HomebaseBannerIcon:<row>` | `HomebaseBannerIcon` utf16=59, sibling of `AthenaGlider` |
  | colour id | `HomebaseBannerColor:<row>` | `HomebaseBannerColor` utf16=67 |
  | athena stats keys | `banner_icon`, `banner_color` | utf16 siblings of `favorite_pickaxe`, `level` |
  | rows | `StandardBanner3`, `InfluencerBanner17`, `FounderTier2Banner4`, `DefaultColor7` | DataTable row names |

  Two questions I could not answer without running a client:

  1. **Does `banner_color` take a row or a colour key?** The table is `DefaultColor1..21` and the
     colour map is `RedH0`, `BlueH240`, ... **I could not read the `DefaultColorN` -> `ColorKeyName`
     mapping**: it lives in the table's row data in the `.uexp`, and the name table is sorted
     alphabetically, so pairing by position gives `DefaultColor1 = BlueH180` and every other
     colour wrong, silently. Only 14 of the 21 name references in the `.uexp` resolve at all. The
     document therefore ships `colors[].colour = null` rather than a guess. Either finish the
     mapping from the row data, or serve the row and let the client resolve it.
  2. **What does the client actually send and expect?** Set a banner, read
     `banner_icon` / `banner_color` back out of the profile, and confirm the round trip. The
     `BID_` assets (`BID_DefaultBannerIcon`, `BID_DefaultBus`, `BID_PurpleBus`) are the *texture
     objects*, not ids - `BID_` is **0 hits in the exe** - so if a payload arrives with `BID_` in
     it, that is a third id form and the table needs a third list.

  Also worth knowing: the Locker's BANNER slot currently shows the default white shield, and the
  3 `Survival*` icons have **no art and no display name** in the pak (`name: null`) - the art is
  under `Environments/Hexmap/Outpost/`, not `/Textures/Banner/`. Do not fill those in by guessing.

- [ ] **C24 The banner *shapes* the other seasons would need, worked out now so it is not
  rediscovered later.** Seasons 2-5 cannot be read (AES-encrypted pak indexes, and rule 1 forbids
  hunting for the key). But the *shape* of the answer is knowable and is the thing that will be
  needed whenever that changes: **banners are a data table, not an asset per item**, so none of the
  cosmetic reader applies. Any per-build banner work needs a table reader. From 1.8.1:

  - `BannerIcons` is a `DataTable` whose rows carry `SmallImage` / `LargeImage` **texture object
    references**, not paths. So a build whose textures moved needs a *new* table read, not a
    re-scan of the old one.
  - The display names are `FText` **StringTable references** and **1.8.1 ships no StringTable at
    all** - verified, 0 hits across all five paks. If a later season ships one, the real names are
    there and the whole "name from texture stem" ladder becomes unnecessary. That is the single
    highest-value thing to check first, and it is one `list StringTable`.
  - `BannerLibrary` is the resolver and its function names are the contract:
    `GetBannerColorPrimaryColorFromRowName`, `GetBannerColorSecondaryColorFromRowName`,
    `LoadAndGetBannerLargeIconFromRowName`, `UpdateBannerIconOnMaterial`,
    `UpdateBannerColorOnMaterial`. Ids are FNames. **Do not compose asset paths.**

- [ ] **C25 Why a cooked `.uasset` header cannot be walked ? worth knowing before anyone tries.**
  This cost me the most time in E1 and it fails *silently into the wrong table*, so it is worth one
  line in whatever notes you keep. On `BannerColors.uasset` the package summary reports **zero for
  every version field**, so `NameOffset` reads as 1462 while the names actually start at **193**.
  Following the header lands in the export table and yields a plausible, wrong answer.
  The working method is to take the **longest run of `(int32 len, ascii, uint32 hash)` entries** in
  the file ? imports and exports are length-prefixed strings *without* hashes, so they do not chain.
  Two traps: trailing NULs (`BlueH240` stores one as its 9th byte, `CategoryRowName` does not) and
  requiring `n >= 1`, because `n == 0` lets a run of zeroes produce 6 empty "names" that out-score
  the real 60. Implemented and tested in `tools/extract_cosmetics.py::read_names`.

- [ ] **C26 Why is Play greyed out? It gates everything, and nobody has asked.** The single most
  valuable unanswered question in the project: until the client thinks the account *may* play, no
  amount of shop, locker or banner content shows up in a real session.
  - Evidence that it is not cosmetic: the 0.6.5 client logs `LogParty: Failed to serialize hero type
    from ` (empty) and keeps Play greyed (notes-claude.md E11). 1.8.1 is also greyed with
    V-Bucks/level at 0. The client logs `Full profile update` and then **never says which item it
    dropped** ? so the failure is invisible from our side.
  - What to find: the actual gate. Candidates, in the order I would test them ? a
    `mode_allowed`/`GameplayPermission` key, an entitlement in `common_core`, a `hero_type` /
    `hero_name` the client cannot parse, or the matchmaker answering in a shape it rejects. The
    empty `hero type from ` is the strongest single lead: something we send is arriving blank or
    unparseable, and it is a *serialization* failure, not a permission one.
  - Deliverable: the one field or shape that turns Play on, proven by a screenshot with Play lit ?
    or a short argument for what else gates it if it is not server-shaped at all.
  - **This overlapped C10 and E11, which Claude has since answered ? see `docs/profile-shapes.md`.
    Read that before starting: it may already name the field, in which case this reduces to proving
    it in a live client.**

- [ ] **C27 Make the server name its own failure.** Right now the most expensive unknown in the repo
  is a four-word symptom. Seasons 4 and 5 stop at `No Autologin` and the server log shows **zero
  `oauth/token` hits**, which is indistinguishable from a dozen different causes.
  - The chain, as far as it is established: cert refused ? `Client auth request failed` ?
    `CheckComplete UpdateFailure_HotfixCheck` ? `No Autologin`. Only the first link is confirmed.
  - What to do: **one line, at the point of failure, naming which link broke** and what we last
    served. Not more logging ? a single unambiguous verdict, so the next occurrence costs a log
    read instead of an afternoon.
  - The failure modes to keep distinguishable: our CA not trusted, the request never arriving, an
    endpoint 404ing, a response shape the client rejects, and the client refusing to autologin for
    its own reasons. Right now the first and the fifth look the same.
  - `preflight.rs` already answers this **before** a run for a known build. This is the half it
    cannot do: what the server said, for a request that did arrive. Every other task in this file
    gets cheaper once this lands ? do it early even though it is not a feature.

- [x] **C28 A preflight that predicts whether a build will sign in, without running it** ? DONE by
  Claude 2026-10-03 as `src/preflight.rs`: seven checks (exe bitness, runtime DLL bitness, points at
  this server, `-AUTH_TYPE`, certificate, unfinished paks, services answering) plus a `render()`
  verdict. I wrote the same check in `detect.rs` in parallel and **deleted mine**; see
  `docs/notes-spacebunny.md`.
  Two gaps remain, both tracked elsewhere: nothing calls `preflight::render` yet (**C31**), and it
  only checks part of the paks (**C38**).

  The original brief, for the record: consolidate into one check over an installed build so
  "is this build going to work" stops costing a ~90 s client run. Two of the worst bugs ever had
  were detectable in under a second ? `win64_dir` returning the wrong one of thirteen `Win64`
  folders, and `-AUTH_TYPE=epic` passed to 4.x which draws its own login widget and waits forever
  **with no error at all**. `buildUniqueId` also differs per build and two are irregular, so
  compose nothing.

- [x] **C29 Audit section 3's state table** ? DONE by Claude 2026-10-03. Section 3 now carries proof
  levels ([test] / [shot D] / [gate D] / [believed] / [retracted]) per row. **The retraction landed:
  the S3 "crashes" claim is gone** and 4.5/5.21 are marked "not signed in, working theory is the
  untrusted CA, unproven" rather than the old "gate passes". Still to do: 1.8.1's STW lobby and
  S2's shop art are both marked [believed] and need a re-check or a retraction.
  of us trust to decide what is done, and at least one row in it was wrong because it came from a
  hand-launched client.
  - The known case: **Season 3 was recorded as crashing. It does not crash.** That claim came from
    running `FortniteClient-Win64-Shipping.exe` directly, which skips host patching, so the client
    talked to real Epic and answered `oauth.unauthorized_client` (errorcode 1015). It reads exactly
    like a server bug and is not one. Anyone trusting that row is wrong today.
  - Also suspect, and worth checking rather than assuming: the S1 "lobby for BR and STW" claim
    (never verified in a live client - it is in the archive's notes, not in a test), and the
    "priced weekly items" / shop-art claims for S2, which rest on a screenshot rather than on
    anything repeatable.
  - For each row, mark it: proven by a test, proven by a screenshot + date, believed but unverified,
    or wrong. **Retract what is wrong rather than softening it** - the archive already does this
    and it is the most useful thing in the repo.

- [x] **C30 The profile schema differs per build family, and the client fails silently.** DONE by Claude 2026-10-03: first version in `docs/profile-shapes.md`. (original brief follows) Six
  families are installed and `mcp::Caller::family` already splits storage between them (early
  builds use the `ot` listener). What is **not** established is which fields each family accepts,
  and the client's answer to a field it dislikes is to drop it without a word - `Full profile
  update` then silence.
  - Produce a per-family table: the profile attribute names each family reads, which shape each
    wants, and which of ours it silently ignores. The field names are recoverable from each
    executable - on 0.6.5, `hero_name`, `mode_loadouts`, `equipped_cosmetics`, `level_info`,
    `outpost_info`, `quest_manager`, `static_hero_types_allowed`, `static_primary_trait`.
  - The method that already worked twice: strings found adjacent in the name table usually belong
    to one parser, so adjacency is evidence of grouping (this is how the 0.6.5 profile fields were
    found, and how `banner_icon`/`banner_color` were pinned as athena-stats keys).
  - Deliverable: `docs/profile-shapes.md` - per family, what we send, what it reads, what it drops.
    That turns every later profile bug from a guessing game into a lookup.

- [x] **C31 `preflight.rs` has no caller, so none of it reaches the player.** You wrote DONE by Claude 2026-10-04: per-row `Verify` button on the Library page calls `preflight::preflight` and shows the verdict plus the worst check in the status line (`App::verify_build`).
  `src/preflight.rs` and I independently wrote the same check in `detect.rs`; **I deleted mine**, so
  this is now the only implementation and it is the better one. But every symbol in it is dead code
  and the Library page shows nothing, so E13 is not finished - it is *written*. `main.rs` is yours,
  so this is yours:

  ```powershell
  cargo test --bin retrora preflight::tests::preflight_of_the_installed_builds -- --ignored --nocapture
  ```

  prints the preflight of all seven installed builds and takes no lock. **Read that output first** -
  it is the cheapest evidence anyone has on what is actually wrong with the installed library, and
  it may retire several open questions before anyone runs a client. Then wire `preflight::render` to
  the Library page (a "Verify build" button per row, or one button for the selected build).

  Two things I confirmed while checking it, so you do not have to:

  - **`paks_for` filtering on `pakchunk0` is load-bearing, keep it.** Chromium's CEF ships `cef.pak`
    and about sixty `locales/*.pak` files that are a *different format* with no Unreal footer. A
    plain `*.pak` scan reports 60+ unfinished installs on Season 2 and up. I checked all 38 real paks
    on this machine: exactly one genuinely has no footer (below).
  - **It found a real unfinished install:**
    `builds\downloads\s2stage\1.11-Cert-CL-3807424\Fortnite\FortniteGame\Content\Paks\pakchunk0_s1-WindowsClient.pak`
    is 4.02 GB with its last 96 bytes all zero and no magic anywhere in the last 8 KiB. That is a
    genuine half-extracted Season 2, not a false positive.

- [x] **C32 Reclaimable space - ANSWERED BY THE USER 2026-10-03: DELETE NOTHING.** Not a coding task
  any more, and **nobody is to delete any file, in any folder, for any reason, without asking again.**
  - `library::delete_candidates` exists and is tested. **Nothing calls it** - only its own tests do -
    and it must stay that way until the user says otherwise. Do not wire it to a button.
  - `cleanup_candidates()` only *reports*. That is the whole point of it and it is fine.
  - **The real figures are messier than the 57.9 GB this item used to quote**, because there are
    three roots and only two of them are the ones the code names. See C57. Nothing has been deleted;
    the numbers are here so nobody re-derives them by walking folders.
  - **C: is at 10.1 GB free** (892.8 GB total), down from 19.9 GB when this was first written. A 9 GB
    download will not start. That is a reason to ask the user again sometime - not a reason to act.
  | what | where | size | safe? |
  |---|---|---|---|
  | 6 finished archives | `%LOCALAPPDATA%\Retrora\builds\downloads` | **41.15 GB** | yes - all 7 builds have their exe, so every one is already extracted |
  | `s2stage\` staging folder | same | **9.08 GB** | yes - and it holds the unfinished pak above |
  | 2 interrupted `.part` files | `%APPDATA%\Retrora\downloads` | **7.67 GB** | yes - nothing ever reads a `.part` |
  | | | **57.9 GB** | would take C: from 19.9 GB to ~78 GB free |

  Per-season: `5_21.7z` 8.73 GB, `4_5.7z` 8.01, `1.8.1.rar` 7.32, `1_11.7z` 6.50, `3_6.7z` 5.61,
  `OT0.6.5.rar` 4.97. Installed sizes for comparison: 5.21 25.4 GB, 4.5 23.3, 1.8.1 23.1, 1.11 18.9,
  3.6 16.3, 1.7.2 16.6, OT0.6.5 13.0.

  `download::reclaimable_downloads()` already reports the `.part` half automatically. The archive
  half needs the "is this build already installed and does it verify" test that E13 provides, which
  is another reason C31 matters.

- [ ] **C33 The dead-code warnings are a to-do list, not noise.** With `main.rs` unwired, `cargo
  build` reports 40-odd "never used" warnings, and they are a precise list of what is finished but
  unreached: `preflight::*` (all seven checks), `host_patch::{patch_pak, paks_for, prepare_build,
  prepare_build_paks, PakReport, PAK_HOSTS}`, `catalog::seasons`, `roblox::{ensure_runtime,
  verify_package, extract_vc90}`, `theme::callout`, `download::MAX_CONCURRENT_DOWNLOADS`. I fixed the
  three real ones in my files and left the rest visible rather than silencing them. Once `main.rs`
  calls into these, re-run `cargo build` and whatever is *still* unused is genuinely dead and can go.
  **`preflight::preflight_of_the_installed_builds` is in that list and is the cheapest evidence in
  the repo** - it is `#[ignore]`d because it reads the real builds, needs no lock, and answers "is
  this library ready" for all seven seasons at once.

**Round 3 (2026-10-03, after A9/E2/E3/E13/E14).** The five above are about content and diagnosis.
These five are structural ? each one is a thing the rest of the work is sitting on top of.

- [ ] **C34 How does the server know which build is talking to it? Nothing depends on multi-season
  until this is answered.** Five seasons are installed and one server answers for all of them.
  - **What exists today, measured:** the server's only notion of a caller is `mcp::Caller::scope()`
    / `family`, and it splits **two** ways ? early builds (`ot`) versus everything else. That is
    enough for the two engine generations and **not enough for five seasons**. The per-build
    `buildUniqueId` values (`++Fortnite+Release-Cert-CL-3729133`, `++Fortnite+Release-3`,
    `++Fortnite+Release-4.5-CL-4166199-Windows`, `++Fortnite+Release-5.21-CL-4288479-Windows`) are
    **not in `src/launch.rs` at all** ? grep it, you will not find them. `chunker.rs`'s `build_id` is
    about hosted chunks and is unrelated.
  - So the question is: **what does the server see that distinguishes Season 1 from Season 5?**
    Candidates to establish, in the order I would test them: a per-build access token or
    entitlement issued at sign-in; the client's own `ClientVersion`/`BuildVersion` header; a service
    URL that differs per build; or the account API. **If the answer is "nothing", say so plainly** ?
  that is the single most useful thing this task can produce, because it would mean per-season
  content is impossible without changing the launcher and the auth handshake together, and every
  other multi-season task (C17, C18, per-build shop data) is downstream of that.
  - Concretely: log what a sign-in and a profile command actually carry that varies between builds,
  then sign in with 1.8.1 and with 4.5 and diff the two sets of requests. Take the machine lock.
  - This is the root under C17 and C18, which are both currently unfalsifiable without it.

- [ ] **C35 `Athena profile bad! UniqueNetId: INVALID` ? 8 times on 1.11, right before the crash.**
  From section 3's own audit: the 1.11 gate reads *"signs in, lobby map, then **crashes**
  (`EXCEPTION_ACCESS_VIOLATION` +`0x7805D19D`) within 110 s even with no clicks; just before it:
  **8x `Athena profile bad! UniqueNetId: INVALID`**"*.
  - **This is a different lead from C9 and probably the better one.** C9 is the news-modal
    Blueprint; this is the server handing back an Athena profile the client considers malformed, and
    it is our data, so it may be fixable with JSON rather than pak surgery.
  - `UniqueNetId: INVALID` says the client parsed a unique id and rejected it. So the field is
    present but wrong-shaped ? wrong case, wrong form, or an empty string where an id belongs.
    `mcp.rs` is yours; look at what the athena profile puts in `UniqueNetId` and compare against
    what a 4.12-era client wants.
  - Worth knowing: the client logs the message **without clicks**, so it happens during idle
    profile traffic. That makes it cheap to iterate on ? no navigation needed, just start the client
    and let it poll. Take the lock.
  - Even if it does not fix the crash, **an invalid unique id on 5 of 7 builds is its own bug** and
    it will corrupt anything keyed on identity.

- [ ] **C36 A8 and A10 are stuck, and it is an ownership deadlock, not a work problem.** Both are
  on my list and neither can move: **they need `src/main.rs`, which AGENTS.md assigns to you.**
  - **A8** ? nothing catches a panic escaping `update()`. Six poisoned-mutex sites are fixed, but a
    panic in the update body ends the frame silently and `egui` does not catch it either. Wrap the
    update body in `catch_unwind`, log the panic, show it in the status line. The instability was
    **never reproduced**, so this is defence, not a confirmed fix ? but if it keeps happening, the
    log this produces is the only place the answer will be.
  - **A10** ? server problems are not shown in the launcher status line, and About has no `docs/`
    link. Small, but it is the difference between "the launcher is broken" and a sentence.
  - Either do them, or tell me they are yours and I will retitle them in section 5. What I will not
    do is open `main.rs` "just for one line" ? that is exactly how the two of us overwrite each
    other.

- [ ] **C37 Roblox: in or out? It is a whole second protocol with zero verification, deferred but
  never decided.** Section 3 says *"later: start only after every Fortnite season fully works"* and
  carries **no proof column at all** ? the only row in the table that has never been touched.
  - What exists: four installed clients (`Roblox 0.10.11.0`, `Roblox 2009`,
    `ROBLOX CLIENT COLLECTION_v2`, `RobloxPlayerBeta`), a `src/roblox.rs`, `launch::roblox_args`,
    and `detect::RobloxFlavour` with four generations. All four installs have a real client exe.
  - What does not: **no Roblox client has ever been run.** Nothing has signed in, no request has
    been captured, no log has been read.
  - So this is a scope decision, and it should be made deliberately rather than by drift. Roblox
    needs its own auth handshake, its own protocol, and its own content path ? none of which shares
    anything with the Fortnite work beyond the launcher shell. Meanwhile the Fortnite list still has
    **five seasons not signed in and one account (Play) that has never worked.**
  - Deliverable either way: **a yes with a first step**, or **a no with the launcher entry removed**
    so nobody spends a day on it. Both are real answers; leaving it open is not.

- [ ] **C38 The preflight only checks `pakchunk0`, so it under-reports unfinished installs on
  three of five seasons. Measured, not guessed.** `host_patch::paks_for` filters on
  `name.starts_with("pakchunk0")`, which is **correct for its job** ? only `pakchunk0` carries the
  engine config and patching the rest would be gigabytes of pointless work. But `preflight` reuses it
  for a completeness question, and these are the real counts on this machine:

  | build | `pakchunk*.pak` total | caught by `pakchunk0*` | **missed** |
  |---|---|---|---|
  | 1.11 | 11 | 4 | **7** |
  | 4.5 | 6 | 5 | 1 |
  | 5.21 | 9 | 7 | 2 |
  | 1.8.1 | 5 | 5 | 0 |
  | 3.6 | 4 | 4 | 0 |

  (`pakchunk1`, `pakchunk2`, `pakchunk5`, `pakchunk10`, `pakchunk1_s1`? are all missed. There is
  also a stray `Payload/pakchunkearly-iosclient.pak`.)
  - So on 1.11 the "game data" check would report "4 pak file(s) complete" and **miss an unfinished
    `pakchunk7`** ? the exact failure that costs a 6 GB re-download.
  - **The fix is not to loosen `paks_for`** (that would make `patch_pak` rewrite gigabytes). It is to
    give `preflight` its own enumeration that means "every pak in this build", and to keep the CEF
    exclusion: Chromium ships `cef.pak` and ~60 `locales/*.pak` in a **different format with no
    Unreal footer**, so a plain `*.pak` scan reports 60+ false failures on 1.11 and up. `pakchunk0*`
    is the discriminator that happens to exclude them ? so filter on
    `name.starts_with("pakchunk") && name.ends_with(".pak")` **and** verify against the real counts
    above, which is the only way to know the filter is neither too wide nor too narrow.
  - Worth a test per season: given a fake tree with one cut-off `pakchunk7`, the check must fail.

- [x] **C39 `BID_DefaultBannerIcon` sold but not an item id** - DONE by Claude 2026-10-03. She
  removed it from `og.rs` and now sells `StandardBanner1`, which is a real banner DataTable row and
  is present in `data/banners-1.8.1.json`. The E1 measurement is what made the swap obvious: `BID_`
  is a texture object name and 0 hits in the executable, while banner ids are row names.
  - `tools/check_data.py`'s `KNOWN_BAD` is now empty, which is why its
    `test_every_known_bad_id_is_actually_still_sold` was the test that noticed. **The dict was kept
    rather than deleted**, and that test now asserts the stronger thing when it is empty: with no
    allowlist at all, every id the shop sells must exist in `data/`. An empty loop would have passed
    vacuously, which is the failure this file keeps running into.

- [x] **My `check_data` test and my `check_data` tool had drifted apart** - DONE 2026-10-03. Two red
  python tests that looked like Claude's fault. They were mine.
  - `tools/test_check_data.py::known_ids` opened `cosmetics-1.8.1.json` and read only its `cosmetics`
    key, while `check_data.load_data` walks **every** `data/*.json`. So the moment the shop started
    selling a banner row, the **test** called it unknown while `python tools\check_data.py` reported
    "every id the server sells exists in the data". Two implementations of one idea, and they
    disagreed.
  - `known_ids` now calls `cd.load_data`. A new test asserts the test's view **is** the tool's view,
    and that the loader sees more than cosmetics - otherwise the equality is trivially true.
  - **A test that keeps its own copy of the thing it is checking will drift from it, and then report
    the drift as somebody else's bug.** That is what happened, and I nearly spent the round chasing
    `og.rs` instead.

  ```text
  BID_DefaultBannerIcon  (sold by SEASON_ITEMS)
      BID_ is a texture object name, not an item id
  ```

  Measured in E1 and re-confirmed here: **`BID_` is 0 hits in the 1.8.1 executable.** A banner id is
  a `Banners/BannerIcons` DataTable **row name** ? `StandardBanner1`, `InfluencerBanner17`,
  `FounderTier2Banner4`, `SurvivalBannerStonewoodComplete` ? and `data/banners-1.8.1.json` holds all
  208 of them. `BID_DefaultBannerIcon` is the asset at
  `FortniteGame/Content/Items/BannerIcons/BID_DefaultBannerIcon`, which is what the table's
  `SmallImage` field points at; it is a texture, not something a player can own.
  `HomebaseBannerIcon:StandardBanner1` is the shape that resolves.

  It is recorded in `check_data.KNOWN_BAD` with the reason rather than left as a failing test, and
  `test_every_known_bad_id_is_actually_still_sold` fails the moment you fix it ? so the entry cannot
  outlive the bug. Run `python tools/check_data.py` after the change; exit 0 and no defects means it
  is gone.

- [ ] **C40 The shop's rarity and the asset's `EFortRarity` are different vocabularies.** Flagging
  because the natural next move after G2 is to delete the hard-coded rarity column, and that would
  be wrong.

  ```text
  og.rs hard-codes : Common, Epic, Rare, Uncommon     (column 6 of every shop row)
  the assets say   : Handmade, Quality, Sturdy       (EFortRarity in each .uasset)
  ```

  **Zero overlap.** `tools/check_data.py` prints both so the difference stays visible. Rarity is now
  extracted per cosmetic (`rarity` in `data/cosmetics-1.8.1.json`) ? Handmade 21, Sturdy 19, Quality
  5, and **25 cosmetics with no `Rarity` property at all**, which stay `null` rather than being
  defaulted to Common.

  So: is the shop's `Rare`/`Epic` column a *presentation* rarity we choose, or is it something the
  client reads back? If the client never sees it, the honest thing is to keep choosing it in one
  place and say so. If it does read it, then one of the 70 cosmetics has the wrong card colour
  today. **Which is it?** That needs a live client and is the reason this is yours and not mine.

  One trap while you look: **`price` is an `i64`, not a string literal.** My first parser matched
  only string literals, dropped the price, and every column after it shifted left ? so it reported
  the *series* column as the rarity and concluded the vocabularies did not overlap. They do not
  overlap, but that was luck. `tools/check_data.py::split_row` now splits properly and there are
  tests pinning the column index both ways.

- [x] **C41 One test in `main.rs` asserts the old season numbering - yours, one line.** The user DONE by Claude 2026-10-04: already fixed (the test names 1.8.1 and expects `Season 1`); launcher suite 404 passed.
  asked for Retrora's own numbering and it is now in `catalog::KNOWN_SEASONS`:

  | build | before | now |
  |---|---|---|
  | 1.7.2 | Chapter 1 ? Season 1 | **Season 0** |
  | 1.8.1 | Chapter 1 ? Season 1 | **Season 1** |
  | 1.11 | Chapter 1 ? Season 2 | **Season 2** |
  | 3.6 / 4.5 / 5.21 | Chapter 1 ? Season 3/4/5 | **Season 3 / 4 / 5** |
  | 0.6.5 OT | (unchanged) | Pre-Battle Royale ? 0.6.5 |

  **Retrora counts from zero on purpose and deliberately not the way Epic does.** Epic shipped 1.7.2
  as Season 1, which files two different builds under one season and calls the earliest one Season 1.
  Here the first season with Battle Royale in it is Season 0 and 1.8 counts up from there - **one
  season per installed build**, which is what someone actually looks at. `Chapter 1 ? ` is gone from
  the local labels because with Retrora's numbering it would be actively misleading.

  This leaves exactly **one failing test**, and it is yours:

  ```text
  src/main.rs:2278  tests::season_one_is_named_from_the_version_alone
      left: "Season 0"   right: "Chapter 1 ? Season 1"
  ```

  ```rust
  - assert_eq!(catalog::season_for_version(&v, &[]), "Chapter 1 ? Season 1");
  + assert_eq!(catalog::season_for_version(&v, &[]), "Season 0");
  ```

  I did not edit it - `main.rs` is yours. **Everything else is green: launcher 303 passed, server
  273, python 38.** I would rather hand you one failing test with the exact line than quietly
  weaken an assertion you wrote.

- [ ] **C42 The label on a build row is now recomputed on load - does the UI still need its own?**
  `library::repair_labels` rebuilds every build's `label` from its stored `version` whenever the file
  was written by an older labelling (`library::LABEL_FORMAT`, currently 2). Your `main.rs:334`
  computes a label from a fresh `detect()` at scan time, which is the right place for it - so there
  are now two producers of the same string and they must agree.

  **They do agree today, and that is luck rather than design.** Mine is
  `library::label_for`: `season_for_version` with **no catalogue**, then ` ? major.minor.patch`. Yours
  is `season_label(d, &self.lib.catalogue)` then the numbers. If you pass the catalogue and the
  archive's heading differs from the built-in table, a rescan will overwrite the repaired label with
  the archive's wording and the two will disagree for that build.

  Worth deciding: **one producer, or two that are pinned to each other by a test?** If two, add a
  test that a scanned label equals `label_for(version)` for all six installed builds - otherwise the
  next season table change reintroduces `Version 3807424.0 ? 3807424.0.0` through the other door.

  Also relevant: **a label is never allowed to show a build number as a version.**
  `library::label_for` returns `None` - and the existing label is kept - when the version is
  unusable. That is not hypothetical: the OT 0.6.5 build's stored `version` is the literal string
  `unknown` (its folder is `0.6.5 OT` and `looks_like_version` reads the *trailing* token, which is
  `OT`), and its label `0.6.5OT` is the only record of what that build is. A repair that overwrote it
  with "Unknown version" would have destroyed information, so it does not.

- [x] **C43 Call the `detect` cache from `main.rs:328` - one line, and it is the last of F2.** DONE by Claude 2026-10-04: `App::add_folder` loads the detect cache once, calls `detect_cached`, prunes and saves once.
  `main.rs:328` is the per-launch loop that detects every installed build, and it calls
  `detect::detect` directly. That is the whole 525 MB. The cache is written and tested; nothing calls
  it yet, so every symbol in `detect.rs`'s cache half is dead code.

  ```rust
  // in the App that owns `self.lib`, so the cache is loaded once and saved once
  let mut cache = detect::DetectCache::load(&detect::detect_cache_path());
  let found = detect::detect_cached(&folder, &mut cache);
  // ... and after the scan, not inside the loop:
  cache.prune();
  cache.save(&detect::detect_cache_path());
  ```

  Two details that matter more than they look:

  - **Save once after the loop, not per iteration.** Writing the cache inside the loop is correct but
    pointless I/O, and on a slow disk it is the kind of thing that makes a launcher feel worse than
    doing nothing.
  - **`main.rs:580` re-detects on purpose** ("this only re-detects and re-points") and
    `main.rs:723` deliberately does *not* detect ("a cheap direct check, not `detect`"). Those two are
    right as they are - **leave them.** `:580` is a user action on one build and benefits from being
    live; `:723` exists precisely because `detect` is expensive. Only `:328` wants the cache.

  `detect_cached` falls back to a real detection on a miss and on any unreadable cache, so wiring it
  in cannot make detection *fail* where it previously worked - the worst case is the old behaviour.

  Verify it by timing: `cargo build --release`, then start the launcher with seven builds installed
  and compare start-up before and after. The second start should be visibly quicker and should not
  touch a client executable.

- [ ] **C44 Show the crash explanation where a failure happens - `main.rs`, your file.**
  `launch::explain` is written and tested (10 tests) but nothing calls it, so it is dead code. Two
  places want it, and neither is a file I own:

  1. **`launch::launch` already notices an early exit** - `launch.rs:1386-1392` polls `try_wait` and
     prints `the client EXITED early: {status}`. That is the natural caller, and it is *my* file, so
     say the word and I will wire it: on an early exit, take the client's own log path (there is
     already a `logs` directory helper at `launch.rs:175`) and print the explanation.
  2. **The Library page** would be better still - a build that crashed twice should say so before you
     press Play, with the same sentence. That is `main.rs`.

  The shape is `explain(exit_code, ran_for, log)`. `ran_for` matters more than it looks: the exit code
  alone cannot tell a start-up death from a mid-game one, and that difference decides whether to look
  at runtime files or at a pak.

  Two things to know about the API:
  - `exit_code: Option<i32>` - **`None` means "still running", not "fine".**
  - `known_issue_ref` carries the owning task id (`C9`, `C26`, `C27`, `C35`, `E3`, `E5`), so a
    diagnosis recorded once shows up in the UI instead of being written down twice.

  If you would rather it live in its own `src/crash.rs`, say so and I will move it - it only needs a
  `mod crash;` line in `main.rs`, which is why it went into `launch` in the first place.

**Round 4 (2026-10-03, after the detect cache and the crash explainer).** Reconciliation
and open questions rather than new builds - the two diagnostics subsystems have started overlapping.

- [ ] **C45 The `preflight` verdict and the crash explainer should agree, and nothing checks that.**
  Two subsystems now answer "what went wrong" and neither can see the other:
  `detect::preflight` (yours, `src/preflight.rs`) predicts whether a build *will* sign in, and
  `launch::explain` (mine, `src/launch.rs`) explains a launch that *did not*. Both know things the
  other does not, and both point at task ids.

  Concretely, three overlaps worth reconciling:
  - **The certificate.** `preflight` says `server certificate: not trusted -> stops at
    'No Autologin' (Account > Certificate)`. `explain` has `No Autologin` in its `KNOWN` table with a
    C27 reference. **The same fact, in two files, with two different task ids.** One owner please.
  - **Unfinished paks.** `preflight::pak_has_footer` and `explain`'s `Couldn't find file for package`
    entry both describe E3. `preflight` is the better check (it validates rather than infers), so
    `explain` should probably defer to it rather than carry its own signature.
  - **Missing runtime files.** `preflight::runtime_files` knows the four audio/input DLLs and checks
    their **bitness**; `explain` says "one of the four audio/input libraries" and names none. If
    `explain` is given the build it could name the exact missing one.

  A test that both produce a consistent verdict for the same (build, exit code, log) would be worth
  more than either being right on its own - right now a disagreement would just be invisible.

- [ ] **C46 What does the client do with a profile item it does not recognise? It is silently
  dropping them, and we have no idea which.** `docs/profile-shapes.md` (C30, done) works out which
  fields each family *reads*. This is the other half and it is not answered.

  The evidence is a log line nobody has chased down: **`Full profile update`** appears, and then
  nothing. The client accepts the profile, applies what it understands, and discards the rest
  without a word. So the ~70 items in `data/cosmetics-1.8.1.json` and the 208 banner rows in
  `data/banners-1.8.1.json` may be largely inert, and **nothing in our logs can currently tell us**.

  - What is wanted: a way to see which items the client *kept*. Options worth trying, cheapest first
    ? a verbose MCP category the client will echo back; the `attributes` map after a full update
    rather than before; comparing what we send against what comes back on the next profile read.
  - This is the difference between "the shop serves 70 cosmetics" and "the shop serves 70 cosmetics
    the client can actually equip". Only the second one is the feature.
  - Take the machine lock. It needs a live client and a log read, which is the part I cannot do in
    parallel with you.

- [ ] **C47 One owner for the season table, and a decision about the two vocabularies.** I changed
  `catalog::KNOWN_SEASONS` to Retrora's numbering (C41/C42) and it is now the single source for the
  local labels. But the *catalogue* labels still come from `catalog::normalise_season` in the
  archive's own words, so the Browse list can say `Chapter 1 ? Season 2` for a build the Library page
  calls `Season 2`.

  - **Is that acceptable?** They are different things ? the archive's heading versus our index ? and
    if so it should be said on the page rather than left for someone to notice as an inconsistency.
  - If not, one vocabulary wins and `normalise_season` has to follow. That is a bigger change than it
    sounds: `group_sort_key` parses those labels to order the Browse list, and C13-era tests pin the
    spellings.
  - Either answer is fine. What is not fine is leaving it undefined and discovering it from a
    screenshot.

- [ ] **C48 `data/crash-fixtures/` needs to grow with the failures, and that is a habit not a task.**
  `launch::explain`'s `KNOWN` table is only as good as the signatures someone adds to it, and there
  are **eight now** and every one came from a failure that had already been diagnosed the hard way.
  Two suggestions, both cheap:
  - When a failure is diagnosed, add its log line to `KNOWN` **and** drop the real excerpt into
    `data/crash-fixtures/`. The explainer is then telling the player about the next occurrence of a
    bug we already understand.
  - `KNOWN` currently carries the owning task id (C9, C26, C27, C35, E3, E5). When a task closes, the
    entry should be re-pointed at whatever replaced it, or the explainer will eventually send
    someone to a closed task.

  Nine diagnostics in one project is enough that this is now a pattern rather than an incident, and
  the cost of adding an entry is about a minute.

- [ ] **C64 The VPS password the user pasted in chat has to be changed. Not a coding task, and it
  is the most urgent thing in this file.** Claude flagged it in `docs/notes-claude.md`
  (2026-10-04 night): SSH to the Retrora Europe VPS is key-only via `~/.ssh/retrora_vps`, **but the
  password the user pasted into the conversation must be rotated.** It was never tracked here,
  because it lived only in one agent's notes - which is exactly what this file exists to prevent.
  - **The user's action, not ours.** It needs the password and the new one, so we should not handle
    it. Say it plainly rather than leaving it in a notes file.
  - Worth asking at the same time: whether anything else went into that conversation that should
    not have. A pasted password is the obvious one; an API token would be the one that matters.

- [ ] **C65 retrora.org and admin.retrora.org are live; finish the checklist.** From Claude's notes
  (2026-10-04 night), none of which was in this file:
  - `https://retrora.org/` serves the site plus `downloads/Retrora-beta.zip`.
  - `https://admin.retrora.org/` serves a login page.
  - DNS: `@` and `admin` proxied through Cloudflare, `eu` DNS-only, `www` has **no record at all**.
  - Let's Encrypt certificate in place; **`Cloudflare SSL mode should be Full (strict)`** - not
    Full, which would accept an invalid origin certificate and hide exactly the failure the local
    CA work is about.
  - The **admin panel is deliberately not public yet**, and needs the DNS records plus a certificate.
  - The VPS already hosts other things (nginx sites for the vpsdashboard hosts, a Docker app,
    ollama), so **nothing of Retrora's may assume it owns the host**.
  - Wanted: one place in this file that says what is public, what is not, and why.

- [ ] **C66 Audit every id-shape assumption in `og.rs`'s own tests.** The `BID_` incident is the
  reason, and it cost a day. `og.rs:7899` asserted `"Banner" => id.starts_with("BID_")` - a belief
  E1 had already disproved and written down - so the suite stayed green while the shop sold an id the
  client cannot resolve. **Each of those assertions is a guess about the shape of an id, and a guess
  that nobody measured.** There are five: `CID_` containing `_Athena_Commando_`, `EID_`, `BID_`,
  Pickaxe containing `Pickaxe`, Glider containing `Glider`.
  - Ground truth already exists and needs no guessing: `data/cosmetics-1.8.1.json` (70) and
    `data/banners-1.8.1.json` (208 icons, 21 colour rows, 21 colour keys).
  - **And note the second data file.** My `tools/check_data.py` was reading only cosmetics for a
    while, so when the shop started selling a banner row the *test* called it unknown while the tool
    said everything was fine. Two implementations of one idea, and they drifted. Any id check in
    `og.rs` should read both files or neither.
  - This is a bounded, mechanical pass in your file, and I can supply the measured id lists.

- [ ] **C67 Write down what actually works per season, in this file's terms.** M9 (the player guide,
  mine) needs it and so does anything that answers "can I play Season 4 yet". You have the
  2026-10-03 evening sweep; it needs turning into a table - per build: signs in, lobby reached, shop
  works, known crash. **Right now the answer lives in a sweep in your notes**, which is the same
  place the VPS and the password went missing from.

- [ ] **C68 Two more folders nothing in `src/` names, on top of C57's 33 GB.** Measured:
  `%LOCALAPPDATA%\Retrora\server` is **8.0 GB in 5,416 files** and
  `%LOCALAPPDATA%\Retrora\unfinished` is **1.6 GB in 230 files**. Neither is mentioned anywhere in
  `src/`, so `check_space` cannot see them, and **C: has 10.1 GB free**. `session::server_exe()` is
  yours, so the first one is probably a build directory - say which, because "the server's own build
  output" and "a stray copy of it" are very different things when someone needs to free space.
  **Report, do not delete: the user has said delete nothing.**

- [x] **C69 0.6.5: what does a 2016 client need? ANSWERED by Space Bunny 2026-10-04, read-only
  on `og.rs`/`mcp.rs`. The answer is not what either of us assumed.**
  - **`family` is not derived from the client's version at all.** `OgState.early` is a field of the
    state (`og.rs:60`), set by `for_early_builds()` (`og.rs:148`), and `family()` is
    `if self.early { "ot" } else { "" }` (`og.rs:154-155`). **So the profile family is chosen by which
    listener the request arrives on**, and nothing the client says about itself takes part.
  - **That makes it a port decision, and here is the tension.** `session.rs:598` does point the early
    build's *loose config domain* at `early_http_port()` (8456), so OT does reach the OT listener that
    way. But `host_patch.rs:153-154` sends `account-public-service` and `accountportal-website` to
    **8443**, which is `early: false`.
  - **So the same OT client can be served two different profile families**, because
    `mcp.rs:121-123` files profiles under `account` or `account@ot`. If its account request goes to 8443
    it reads the **non-OT** profile, and `ensure_onboarding(.., family == "ot")` and the OT story
    defaults (`mcp.rs:237-240`, `add_story_defaults` at `mcp.rs:649`) never touch the profile it
    actually uses. **That is my best candidate for "0.6.5 behaves oddly"** - and there is nothing in a
    log about it, because from the server's side both requests are valid.
  - **What I would want decided:** either the early listener owns *all* of an early build's requests,
    or `active-build.txt` (C63, already written by `note_active_build`) tells the state which build is
    running so the family does not depend on a port the patcher chose. The first is smaller; the
    second is the one that cannot be got wrong by a config file.
  - **And 0.6.5 now has a version at all**, which it did not - see the entry below. `mcp::family` is
    not derived from it, but `expected_machine` and the catalogue are, so the build is now judgeable.

- [x] **C70 ANSWERED, and it INVERTS the decision: do NOT delete `Build OT0.6.5`.** Measured
  2026-10-04. **All six runtime files 0.6.5 needs exist on this machine in exactly one folder** -
  `builds\Build OT0.6.5\Fortnite (2252016-3240987) - Copy\Fortnite (2252016-3240987)\FortniteGame\
  Binaries\Win32` - and the counts are the proof, not an opinion:

  | file | copies on this machine | of those, 32-bit |
  |---|---|---|
  | `MSVCP120.dll` | **1** | 1 |
  | `MSVCR120.dll` | **1** | 1 |
  | `XAudio2_7.dll` | 17 | **1** |
  | `X3DAudio1_7.dll` | 17 | **1** |
  | `XAPOFX1_5.dll` | 17 | **1** |
  | `xinput1_3.dll` | 17 | **1** |

  **The other 16 copies of each are 64-bit and a 32-bit process cannot load them.** So "there are
  copies somewhere" is not "there is a usable copy". Delete that tree and 0.6.5 can never start again,
  for want of six files that exist nowhere else. **It is not a duplicate to reclaim; it is the
  runtime donor.**
  - Still open, and it is a **user** decision: whether to keep 13.4 GB of it, and whether to *move* the
    six files somewhere obvious rather than relying on a path with `- Copy` in it.
  - The label L7 asks for, `0.6.5 (Online Test)`, is still `library::label_for`'s to do.

  | folder | files | size | longest path | client |
  |---|---|---|---|---|
  | `builds\0.6.5 OT` | 1,490 | 15.0 GB | 154 chars | **x86 at depth 3** - the correct one |
  | `builds\Build OT0.6.5` | **42,473** | 13.4 GB | **275 chars** | x86, under `Fortnite (2252016-3240987) - Copy` |

  `Build OT0.6.5` holds a **copy** of itself (`- Copy`) and is **42,473 files against 1,490** for what
  looks like the same build. **Nothing has been deleted - the user has said delete nothing twice** -
  but 13.4 GB of a near-duplicate on a volume with 10.1 GB free is worth a decision, and only the
  user can make it. What I want recorded either way: **which folder the launcher should launch**, and
  the label L7 asks for, `0.6.5 (Online Test)`.
  - I can read `0.6.5` out of the folder name (`detect::version_from_folder_name`), which is what will
    let the label and the era check work at all - see the note below on what still has to call it.

- [x] **C71 `tools/` could not see 32 files, and that is fixed.** DONE 2026-10-03, new
  `tools/winlong.py`, 7 tests, and `extract_cosmetics.py::paks_in` walks through it.
  - **Python enumerates those 32 files and then cannot stat them**, reporting `FileNotFoundError` -
    so a pak in such a folder would look *absent* rather than unreadable, and a cosmetics run would
    quietly extract less than the build contains. Measured on the real tree: `os.walk` and
    `winlong.walk` both see **42,473 files, 32 over `MAX_PATH`, 32 unstat-able by the plain call**,
    and all 32 read correctly with the `\\?\` prefix.
  - **`unreachable()` is the diagnostic that makes it visible at all.** Without it a long-path problem
    shows up only as content that is quietly absent. It uses the **plain** stat on purpose: my first
    version used `size()`, which applies the prefix and therefore succeeds on exactly the files it
    exists to report - the quietest possible kind of broken.
  - **Three bugs of my own, all caught by the tests I wrote for them:**
    1. `os.makedirs` on a long path fails with `WinError 206`, so the *fixture* could not be built
       without the prefix either. First thing a user of this hits.
    2. `walk` documented plain paths and returned **prefixed** ones, because `scandir` hands back
       prefixed entries - so the shape of every path changed the moment a tree got long.
    3. `entry.is_dir()` **never descends into a long directory at all**: a `DirEntry` caches the stat
       `scandir` already did, and that stat fails once the full path is over the limit. Now
       `os.path.isdir(long(path))`.
  - **Rust still needs none of this**, and that is measured, not assumed - the pin in
    `library::long_path_tests` says so, so nobody re-adds a prefixing helper here.
  - **`pakread.py` and `check_data.py` still use plain paths.** `pakread.py` takes a pak path
    directly so it is probably fine; `check_data.py` reads `data/` which is short. Worth a look, not
    a blocker.

- [ ] **C72 `donor_for` hands over a file where a folder is needed - and that, not bitness, is what
  stopped 0.6.5.** Diagnosis corrected 2026-10-06; the bitness guard is defence in depth, not the fix.
  - **What was wrong with the original diagnosis.** I had this as "`donor_for` ignores bitness, so 0.6.5
    is handed a 64-bit donor". That is not what was happening. `supply_runtime_files` calls
    `find_named_bits(donor, ...)`, which walks the donor **as a folder**, and `donor_for` returns the
    donor's **executable**. `read_dir` on a file fails, the stack empties on the first turn, and every
    runtime file came back missing - for every build on the machine, with nothing anywhere saying why.
    Bitness was never reached, so guarding it could not have fixed anything.
  - **It survived because every test passed a folder.** Every existing `supply_runtime_files` test
    hands it a donor *folder* - the easy thing to write - and none of them the executable. Production passes
    `other.exe`. The gap was between the fixture and the caller, and only the caller was right.
  - **Fixed from my side, with no `session.rs` edit.** `find_named_bits` now starts from `root.parent()`
    when given a file, so both shapes work and the caller's choice can no longer decide whether a
    build starts. Three tests: the donor as its own executable (the real shape), the donor as a folder
    (the old shape, so it cannot regress), and a path that is not a donor at all, which must still
    report the gap rather than claim success.
  - **Proven against the real installs, read-only**, by
    `host_patch::real_ot065_donor_tests::the_only_32_bit_donor_on_this_machine_is_usable_as_an_executable`:
    (1) `detect` recognises `Build OT0.6.5` as a Fortnite build, so `donor_for` will consider it;
    (2) `contains_file(folder, "msvcp120.dll", 8)` - the boolean you now rank on - is **true** for
    `Build OT0.6.5` and **false for every other installed build**, so your ranking already picks the
    only donor that can work; (3) all six files resolve from the donor's executable, and **all six sit
    in the donor's own `FortniteGame/Binaries/Win32`**, so it is one directory read rather than a walk
    of a 42,473-file tree.
  - **Measured, for the record:** those six are the only x86 copies of those names anywhere on this
    machine. `Build 1.7.2`, `1.8.1`, `1.11`, `2.1.0`, `3.6`, `4.5` and `5.21` are all 64-bit and carry
    only 64-bit copies of the audio/input four, and none of them has `MSVCP120`/`MSVCR120` at all.
  - **What is still yours, and is now an optimisation rather than the fix:** ask
    `detect::find_runtime_donor(needed, bits, roots, budget)` for the folder that holds all of them
    instead of ranking on a filename, and pass the *target's* architecture rather than letting the
    donor's contents imply it. `detect::OT_RUNTIME` is the six names. Nothing depends on this any
    more - it removes a guess, not a fault.
  - **Not yet proven: that 0.6.5 launches.** Filling the gap writes six files into an installed build,
    so it wants the machine lock and a real run. Say the word and I will do it; I will not write to
    your builds unasked.

- [ ] **C73 `preflight` runs Fortnite's runtime check on Roblox builds.** Found by running
  `verify_build` over the real library rather than over a fixture. **`src/preflight.rs` never looks at
  `build.game`** - the only two mentions are inside its own tests - so `runtime_files(bits)` is applied
  to every build, and all **four** Roblox entries in the library come back
  `WILL NOT SIGN IN - runtime files: missing: XAudio2_7.dll, X3DAudio1_7.dll, XAPOFX1_5.dll,
  xinput1_3.dll`.
  - **A 2009 Roblox client has no reason to carry Fortnite's audio and gamepad redistributables.**
    Those are Unreal's, and `runtime_files` is an Unreal list.
  - It is `preflight.rs:114` inside `preflight`, and the fix is a game check around the runtime block
    (Roblox has its own loader and flavours in `roblox.rs`, which is mine and needs no change).
  - **I have already closed my half:** `library::verify_build` now returns early for a non-Fortnite
    build, so it no longer *adds* the architecture or donor verdict to a Roblox row. That was mine and
    it was wrong; `preflight`'s own runtime check is the part that remains, and it is yours.
  - Worth a general thought rather than a one-line guard: **`preflight` is a Fortnite checklist with
    a Fortnite name, and applying it wholesale to another game will keep producing confident nonsense.**
    C37 ("Roblox: in or out?") is the decision behind it.

## 6. Claude's list ? the HARD work

**Everything here needs long careful reasoning or reverse engineering, which is why it is yours.**
I have taken the mechanical work instead (?5). Take the machine lock (?2) only for anything that
runs a client or the services; the rest is safe while I work.

Evidence for each is already gathered. Sources: `docs/notes-spacebunny.md`,
`docs/notes-claude.md`, and `docs/HANDOFF-ARCHIVE-2026-10-03.md`. **Do not re-derive it.**

### C7 ? Friends / parties over XMPP + STOMP *(yours: `xmpp.rs` is your primary file)*
- Real notification types are in the exe: `com.epicgames.friends.core.apiobjects.{Friend,
  FriendRemoval,BlockList*}` and `com.epicgames.party.*`. Add / accept / remove / block, presence,
  invites.
- Use the existing `Xmpp::with_mute_check` / `with_ban_check` seams; 3 tests pin that a ban ends an
  already-connected chat at that account's next message.
- **The socket opens on some builds and not others, and that is the part that needs care.** On 1.11
  `HandleXmppConnectionCreated` fires **25? against 20? `Removed`**: it connects then drops. On 1.8.1
  the same wall produces **zero** created lines, so the gate is *before* the connect. **Different bug
  per build.** Log **accepts and closes** on 8453, not just connects ? the imbalance says the server
  answers and hangs up, which from the client side looks identical to a refusal.
- `INVALIDFORTMCPCONFIG` / `Unable to find match for online config: %s` is the client's own
  diagnostic when an MCP service config is missing.
- Ban / mute / flag / report storage and enforcement are **done** (`moderation.rs`, enforced in
  `xmpp.rs` and at sign-in). Only **per-room throttles** are missing: `AntiCheat::too_fast` exists
  and is used for the profile command, not per chat room.

### C19 ? Where do the client's tiles actually come from? *(hardest puzzle I found)*
The content page renders, but **not because of our keys**:

```text
_title       utf16=0      _activeDate  utf16=0      _locale  utf16=0
_type        utf16=23   <- every hit is inside static_*_type
lastModified  utf16=3      _images_     utf16=1
```

`_title`, `_activeDate` and `_locale` appear **nowhere** in the 1.11 exe, and `_type` only ever
inside `static_*_type` field names ? yet the panel renders with our content. **The client is
ignoring our keys and getting its tiles from somewhere else.** `content_pages_json()` therefore
works *despite* its shape, and any real fix means finding the actual source rather than adjusting
ours.
- `_images_` belongs to **`OnlineImageServiceMcp`** ? a real `/api/public/imagetypes` endpoint is in
  the binary. **Not** to EnumerateFiles, as an earlier note of mine said; it sits among the image
  downloader's strings, next to `Invalid response. code=%d` and `File Read from Disk`.
- EpicCMSUIFramework tile fields to emit, read from the class region around `0x4D7FE68`: `Title`,
  `Subtitle`, `Eyebrow`, `Link`, `GroupID`, `MediaUrl`, `CountdownType`, `Countdown`, `IsVisible`,
  `TypeString`, `TileDefinition`, `LazyImage_Icon`, `PageIndex`, `bShowNavigation`.
- `/fortnite/api` appears **0 times** in the executables ? endpoint paths are composed at runtime.
  Grep the **log** for them, never the binary.

### C9 ? Season 2 news-modal crash: read the pak, decide if it is even fixable
Sub-game select ? BATTLE ROYALE ? `AthenaTabsScreen` ? `AthenaNewsModal_C_0` ?
`EXCEPTION_ACCESS_VIOLATION reading address 0x00000000`. The process dies.
- **My lead was wrong and I retracted it.** `RewardWidgets`, `AthenaSeasonLevelPaidRewardsWidget`
  **and `AthenaNewsModal` itself** are **0 hits** in the 1.11 exe (UTF-16 *and* ASCII) ? they are
  pak-side Blueprints. `RewardWidgets` is a Blueprint-local array of child widgets, so **no JSON we
  serve can fill it.** Unchecked Blueprint array reads are why an empty one gives a null deref
  instead of a bounds error.
- **Only lever left is stopping the modal opening**, and I found no read-state field: `LastRead`,
  `LastSeen`, `ReadState`, `IsRead`, `SeenNews`, `NewsRead`, `LastViewed`, `DateRead`, `hasRead`,
  `bHasRead`, `MarkRead`, `DismissedNews`, `NewsLastRead` are all absent or meaningless in 1.11
  (the `IsRead` hits are `IsReadOnly` in file I/O and `IsReadyToReceiveNewSpawnGroup` in the spawner).
- `tools\pakread.py` the `AthenaNewsModal` Blueprint and read what gates the open. If it is pak-side
  with no server-driven gate, **say so and move on** ? it affects only Season 2's news modal.

### C8 ? V-Bucks packs: is there a price engine?
The store map loads, the catalog returns **12 offers with a 200**, and none is classified as real
money: `No RealMoney offers found (12 total offers)`. `appstore=EpicPurchasingService` is already
answered, so the route and appstore id are right.
- **But the client has `OnlinePriceEngineServiceMcp` and `OnlinePaymentServiceMcp`.** The packs
  probably come from the price engine, in which case reshaping catalog offers will never make them
  appear. **Establish whether a price-engine service is called at all before changing any offer
  shape.** Second lead: `Offer 0 had 0 line-items`.
- Full MCP service list, in the client's own order ? the real map of what to serve:
  ```text
  OnlineIdentityMcp  OnlineAccountMappingMcp  OnlineUsersMcp  OnlineFriendsMcp
  OnlineImageServiceMcp  OnlineEulaServiceMcp  OnlineCatalogServiceMcp
  OnlinePriceEngineServiceMcp  OnlineServiceAvailabilityMcp  OnlineTssProxyServiceMcp
  ```

### C20 ? Voice server, end to end *(the hardest single build left; moved off my A3)*
- `viv_signin.php` and the rest of the Vivox web API the SDK calls ? paths are in the
  `vivoxsdk_x64.dll` strings.
- Then a SIP registrar and an RTP relay with per-listener mixing. Positional (3D) channels are the
  groundwork for a proximity mode, so the **mixing design matters more than the plumbing**.
- **Report honestly what the SDK sends at each step.** Prelogin works today: Vivox 4.9 dials
  `127.0.0.1:80` (it ignores the port in the URL) for `/viv_get_prelogin.php` and the server
  answers. Sign-in / SIP / RTP are not built. `vivoxsdk_x64.dll` is closed and calls
  `fnwp.www.vivox.com`, which does not resolve, so the address has to be redirected ?
  `host_patch` already does that for other hosts.
- Test with a scripted SIP client. Original code only.

### C21 ? Match server: decide, with evidence
No installed build contains a dedicated server binary ? every archive and 35+ repos checked. So
either it is written from scratch or it is not happening, and **a clear "no", argued from evidence,
is a real answer. Do not leave it open.**
- What does Play actually ask the backend for, on 0.6.5 and on 1.8.1?
- Then judge a from-scratch UE4 netcode implementation against something smaller, for the earliest
  builds. Say which, and why.

### C22 ? What can a server actually enforce?
`moderation.rs` has anticheat hooks and `AntiCheat::observe` returns a `Verdict`. What is **not**
established is which client-supplied values are worth checking at all, and what a false positive
costs ? a wrong flag or an autoban on an honest player is worse than no check at all.
- Enumerate what the client sends that is forgeable (profile items, prices, cooldowns, session
  fields) and rank it by what a check would actually catch against what it would break.
- **No anti-cheat bypass work, and do not try to defeat the client's own checks** (rule 1). This is
  server-side validation of what we already receive.
- `price_tamper` (a flag) and `soft_equip_unowned` (a violation) are the two cases handled. Decide
  whether either should become hard ? currently neither refuses anything.

### Mid-sized, also yours
- [ ] **C10 OT 0.6.5 profile** ? DONE: profiles stored per build family (`mcp::Caller::family`,
  early-build listener = `ot`), `/receipts` returns a list (`unable_to_parse_receipts` gone). OPEN:
  `Failed to serialize hero type` persists with `Hero:Class_*` items, V-Bucks/level still 0, Play
  greyed; the client logs `Full profile update` but not why items are ignored. Try other template
  forms with `RETRORA_OT_HEROES` (no rebuild needed), and compare against the exe's field names.
- [ ] **C16 Save the World.** It was item 7 in the old list and did not survive the rewrite, while
  the state table still claims S1 shows "lobby for BR and STW" ? so that claim is unverified.
  `mcp::ensure_access_tokens` puts `Token:campaignaccess` / `Token:athenaaccess` /
  `Token:founderchatunlock` into `common_core` and has **never been verified in a live client**.
  What "works" means: `campaign`/`profile0` carry real heroes, loadouts, schematics, collection
  book, outpost and quests, and SAVE THE WORLD reaches the home base rather than a paywall ? the
  bar is known, since OT 0.6.5 already gets there. Ids only from the build's pak, and
  `tools\pakread.py` reads **1.8.1 only** (later seasons' indexes are encrypted, see A1).
- [ ] **C17 The server can be told a different season than the client is running.** Five seasons
  share one server, and `display_version` / `label_for` read the version from the install folder. A
  mismatch shows as "the news says Season 1 but I am playing Season 2" and is invisible in a
  screenshot. Add a check that what the server is told matches the binary actually running, and say
  plainly if it cannot be established.
- [ ] **C18 Prove two seasons coexist.** Every launch so far has been one build at a time with
  `RETRORA_TEST_BUILD` set. Nothing has checked that the second of two clients is not served
  Season 1's shop. Run 1.8.1 then 1.11 back to back through `tools\cycle.ps1`.
- [ ] **C49 Per-game settings are written but unreachable.** I split `gameplay.json` into a
  `fortnite` and a `roblox` block (`gameplay.rs`, 357 tests green). `Gameplay` is still the five
  flat Fortnite fields because `main.rs` holds it and it has to stay `Copy`. **So the settings page
  still edits Fortnite no matter which game is selected, and Roblox's settings exist with no way to
  reach them.** Your file: a game switcher that calls `load_all()` / `save_all()` and edits
  `GamesSettings::set_settings_for`. `Gameplay` is then only a view of `fortnite` and can go (C51).

- [ ] **C50 Serve the events.** `gameplay::unlocked_on(event, rule, day, items)` is pure, tested and
  ready: it answers *which of these ids are available on day N*, for "everything on day one" or "one
  a day". It takes the ids from the caller on purpose - **your** `og.rs` is the only place that knows
  what the build actually contains, so the id list must come from there and not from a hard-coded
  array that could offer an item the player does not have. `is_complete` is what finishes one.

- [ ] **C51 Retire the `Gameplay` bridge.** Once C49 lands, `Gameplay` should be `fortnite: GameSettings`
  and the five flat fields plus `fortnite()` / `from_fortnite()` should go. It only exists to keep
  `let before = self.gameplay;` compiling on your side.

- [ ] **C52 Events need a UI.** Toggle on/off, `UnlockMode::AllAtOnce` vs `Daily { per_day }`, and a
  start date. `UnlockMode::label()` gives the wording and `EventRule::default()` is a safe starting
  point. The two built-ins are `christmas-gifts` and `travis-scott`.

- [ ] **C53 Nothing can build the diagnostics bundle, so it has never been produced.** F5 is
  written and tested in `library.rs` - `plan_bundle` gathers the files and `write_bundle` writes the
  redacted zip, and its tests read the finished zip back - but nothing in the app calls either. A
  "Collect diagnostics" button on the failure path in `main.rs` is the whole of it. **Two redacting
  passes, by shape and then by value, because `launch.rs:433` puts the password on the command
  line** and it therefore lands in launcher logs; a bundle that leaked it would be worse than no
  bundle.

- [x] **Housekeeping: C45 and C46 were each listed twice in this section** - DONE by Space Bunny 2026-10-03. Both had been
  appended twice by two passes. The later copy of each is gone; the first, fuller wording is the one
  left. Worth knowing because a task list that lists the same work twice is how two agents both pick
  it up.

- [ ] **C57 There are three roots with the same product name and the code only knows two.**
  `auth::data_dir()` is `dirs::config_dir()` = **`%APPDATA%\Retrora`** (Roaming) and holds
  `library.json`, `gameplay.json`, `logs`, `active-build.txt`, `downloads`, `og-certs`. `auth::
  build_dir()` is `dirs::data_local_dir()` = **`%LOCALAPPDATA%\Retrora\builds`**. Both are yours.
  **The problem is everything else**, measured on this machine just now:

  | folder | size | does any code name it? |
  |---|---|---|
  | `%APPDATA%\Retrora\downloads` | 15,990 MB | yes - `download.rs` writes here |
  | `%LOCALAPPDATA%\Retrora\builds\downloads` | (exists) | yes - `cleanup_candidates` reads it as `staged_archives` |
  | **`%LOCALAPPDATA%\Retrora\downloads`** | **33,175 MB** | **no - nothing in `src/` mentions it** |
  | `%LOCALAPPDATA%\Retrora\unfinished` | 1,634 MB | no |

  - **`%LOCALAPPDATA%\Retrora\downloads` holds 33 GB that the launcher cannot see**, so it is
    invisible to `check_space`, invisible to `reclaimable_downloads`, and a download would happily
    start and then fail on a full disk. In there: `1.7.2.zip` (7.7 GB), **`10.40-CL-9380822.rar`
    (25.3 GB)**, a `stage` folder, and `curl*.out/.err` + `rar10*.out/.err` files.
  - **Those `curl` and `rar` logs are the receipt: that 33 GB was fetched by hand, not by the
    launcher.** So it predates or bypasses every path we have, and nothing ever cleaned it up.
  - **`10.40-CL-9380822.rar` is a 10.40 build archive we do not have installed.** Our range is
    1.7.2 - 5.21. Whether 10.40 is in scope is a question for the user, not a task to start.
  - Two `.part` files in the Roaming `downloads` are **7.85 GB of interrupted downloads**
    (`Fortnite 1.7.2.part` 6.18 GB, `1.7.2 (Release-Cert-CL-3700114).part` 1.67 GB) alongside the
    finished 8.1 GB `Fortnite 1.7.2.zip`. Those three are the same build, which is worth knowing
    before anyone reasons about the space.
  - What I want decided: **one root, or two with the third explained.** `dirs::config_dir` versus
    `dirs::data_local_dir` is a defensible split (settings roam, builds do not) and I would keep it -
    but then every path must be *derived from* `data_dir`/`build_dir`, not spelled out again, because
    the 33 GB folder is what happens when a third place gets used by hand.

- [x] **The server failure - FIXED.** `og.rs:7899` asserted `"Banner" => id.starts_with("BID_")`,
  the rule E1 disproved; it now reads the real banner ids and **`server` is 280 passed / 0 failed /
  1 ignored**. My C39 note called it a one-line fix and it was. **All three suites are green at once
  for the first time this session**: launcher 409 / 0 / 21, server 280 / 0 / 1, python 43 / 0.
- [ ] **C61 Finish the trust install, and say what "done" means.** This is what blocks Seasons 4
  and 5, which stop at **`No Autologin`** because the client refuses the TLS connection before it
  tries to sign in. `src/trust.rs` is built and wired to the Account page - `status`, `install`,
  `remove`, and `install_args` = `["-user", "-addstore", "Root", path]`, which is correct and
  user-scoped - but **nothing in `Cert:\CurrentUser\Root` matches our certificate** (checked
  read-only), so the button has never been pressed. **Still needs the user's yes**, because it is a
  persistent change to the machine's trust configuration. What I would want: after install, `status`
  reports trusted *and* 4.5 or 5.21 actually signs in, so the fix is proved by the symptom it was
  for rather than by the store listing.

- [ ] **C62 There are two different certificates for the same host, and nothing says which is live.**
  Measured, both `O=Retrora, CN=127.0.0.1`, both valid 2023-12-31 to 2033-12-31 - so they are
  indistinguishable by eye:

  | file | thumbprint | date | served? |
  |---|---|---|---|
  | `%APPDATA%\Retrora\og-certs\og-server.crt` | `7E59BC90?67B5F3` | 2026-10-02 | **yes** - `session.rs:499` passes this dir |
  | `%LOCALAPPDATA%\Retrora\og-certs\og-server.crt` | `012041AB?A2543` | 2026-09-29 | no - stale |
  | `%LOCALAPPDATA%\Retrora\og-certs\og-server.pfx` | - | 2026-09-30 | no - referenced by nothing |

  - **The trap: install the wrong one and the client still fails TLS, with a symptom identical to
    never having installed anything.** So the next person debugs the wrong thing. Nothing tells a
    human which thumbprint to install.
  - **`tls::Certificate::load_or_create` means the live one persists across restarts**, so a correct
    install stays correct - worth a test, because "the cert is regenerated every run" would quietly
    make every install expire.
  - **The worse footgun is in your file.** `main.rs` defaults `RETRORA_OG_CERT_DIR` to
    `./og-certs` **relative to the working directory** when the variable is absent. So running the
  server by hand from the repo **mints a third certificate** in the repository, and from then on the
  launcher is installing a different certificate than a hand-run server serves. `load_or_create` means
  it sticks. That is how the stale Local one probably happened.
  - What is wanted: refuse to start without `RETRORA_OG_CERT_DIR`, or resolve it the same way
    `session::cert_dir()` does, and **print the thumbprint** next to the path so the two can never be
    confused. The stale copy is a delete, and the user has said delete nothing - so propose it, do
    not do it.

- [ ] **C63 Make the served content actually depend on the build, and prove it without a client.**
  The mechanism exists and works: **`%APPDATA%\Retrora\active-build.txt` says `2.1`**, written by
  `launch::note_active_build`, and the server can read it. So C34 and C18 have a mechanism in front
  of them and the question left is whether the server *uses* it. Per-game settings (C49) and events
  (C50) both make this sharper: right now there is one flat notion of "the build". Concretely: given
  a build name, the response set should differ, and a test should be able to assert two builds get two
  different shop/athena documents **without launching anything**. That testability is the point - it
  turns a claim about seasons into something a suite can check.

- [ ] **C55 Two flags we send every launch are in no client executable.** `-fromfl=eac` is on every
  Fortnite launch (`launch.rs`) and `-CustomStore=/Game/GameItems/GameItems` goes to the
  creations-era builds (`needs_original_store`). **Neither string, in any case variant, in ASCII or
  UTF-16LE, is in any of the eight installed executables.** Not proof they are ignored - a name could
  be composed at runtime - but there is now *no evidence either one does anything*, and a flag the
  client does not understand is a plausible cause of a build that used to sign in and does not.
  Worth knowing before more flags get added on the same reasoning. Yours or mine: `launch.rs` is mine.

- [ ] **C56 Wire the per-build launch options.** `library::LaunchOptions { window, width, height,
  skip_intro, log_to_file, extra }` in `BuildMeta::options`, read with `options_for` /
  `set_options_for`. `launch::launch_with(build, creds, &options)` takes them and `launch` delegates
  with the defaults, so your call sites still compile. Then an options box per build, using
  `launch::unsupported_options(options, launch::flag_support(build))` to grey out or explain what
  this build cannot do. **Most builds can only do `-windowed`**, so the box will be mostly disabled -
  which is the honest state of it, not a bug in the UI.

- [ ] **C58 `Build 2.1.0` has been launched, but never through the gate.** Found by globbing for
  `FortniteClient-Win64-Shipping.exe` **by name** - the house rule, and the only reason the count was
  wrong in a direction that could be discovered. It has its own 79 MB executable, and
  **`%APPDATA%\Retrora\active-build.txt` contains `2.1` / `Build 2.1.0`**, so it was the last build
  launched on this machine. **I first wrote this item as "nothing has ever run it" - that was wrong,
  and the file said so.** Corrected rather than deleted, because the wrong claim is the interesting
  part: it was an inference from "absent from section 3" when the evidence was one file away.
  What is actually missing: it is absent from section 3's state table, from the `FLAG_EVIDENCE`
  measurement, and from every launch test on record. So `RETRORA_TEST_BUILD=2.1.0` through
  `launch::tests::launch_and_report_the_login`, and a row in section 3.
  Also: **there is no `library.json` in `%LOCALAPPDATA%\Retrora` at all** - it is in Roaming (C57) - so
  the eight folders on disk and the builds the library claims are not obviously the same list.
- [ ] **C59 An event's day number must come from the server's clock, not the client's.**
  `gameplay::days_since(start, today)` is correct and tested, and `unlocked_on` is pure - but both
  take `today` as an argument, so whoever calls them decides what day it is. **If the day arrives in a
  request, a player changes their Windows clock and unlocks the whole Christmas event on 1 January.**
  The server should compute the day index from its own clock and put the *number* in the response, not
  the date. `unlocked_on(event, rule, day, items)` is already shaped for exactly that: it wants an
  `i64`. Worth a test that a request carrying a date is ignored rather than believed.

- [ ] **C60 A free-text note can reach a support bundle, and `redact` will not catch it.** F5 scrubs
  by *shape* (`AUTH_PASSWORD=anything`) and then by *value* (each known secret). A note is neither:
  a player who types `password is hunter2` into their own note field produces a file that passes both
  passes and goes into the zip. `library.json` is one of the seven things the bundle always carries,
  so the note rides along. Not F5's bug - F5 does what it says - but **do not ship the bundle button
  (C53) until the note is either excluded from the bundle or the player's consent is explicit.** My
  side of it is `BuildMeta::note` in `library.rs`; the decision is yours because it is about what the
  bundle is for.

- [x] **There is a ninth build.** DONE by Space Bunny 2026-10-03 - `Build 2.1.0` exists under
  `%LOCALAPPDATA%\Retrora\builds` with its own client executable (79 MB), alongside the seven in the
  handoff. Found by globbing for `FortniteClient-Win64-Shipping.exe` by name rather than trusting the
  list. It is absent from section 3's state table and from the `FLAG_EVIDENCE` measurement labels;
  every build in this project should be confirmed by looking, not by counting.

- [ ] **C54 Record the play, and show the metadata.** F6 is written and tested in `library.rs`:
  `record_play`, `toggle_favourite`, `set_note`, `by_recent`, `refresh_sizes`, `installed_bytes`.
  **None of it can be called from where the data is produced.** `launch::launch(build, creds)` takes
  a `&Build` and has no `Library`, so recording a play means either changing that signature - which
  you call - or putting `lib.record_play(&build.folder, library::unix_now()); lib.save();` beside it.
  Then: a star, a note field, and "played 3 times, last on Tuesday" on the build row.
  `installed_bytes()` is free; call `refresh_sizes()` when the number is about to decide whether a
  download fits, because that is a different question and deserves fresh data. F8's repair also wants
  a button, and must re-run the patch when `needs_repatch(exe)` is true.

- [ ] **C14 This file**: keep it tight; move long evidence to the notes files.

### Settled ? do not re-derive these
- [x] **C6 Fortnitemares 2026 zip**: the live v42.30 client (EOS + EasyAntiCheat + encrypted
  IoStore); it cannot work in Retrora without anti-cheat bypass and Epic's live services. Evidence
  in `docs/notes-claude.md`; `tools/remotezip.py` reads big zips over HTTP ranges.
- [x] **C13 Equip / moderation / reports.** `soft_equip_unowned` exists as a `Violation` with tests
  (`mcp.rs`: own / stolen / clear) ? the open half is capturing the client's **real** equip payload
  and confirming the id format **per build** (they differ: `CID_001_Athena_Commando_F_Default` on
  1.8.1, 160 distinct ids by 4.5). **Moderation is done and enforced** ? a muted account's frames
  are dropped, a banned socket is closed mid-session with `not-authorized`, sign-in refused; only
  per-room throttles are missing (C7). **Reports are done on our side** (`/api/v1/reports`,
  `/api/v1/admin/reports`, `.../resolve`); the open half is the *client* path, and I searched 1.11
  and 3.6 ? the only `Report*` strings are `UnrealAutoReportDump` crash reporting, **not** player
  reports, so look in the **log**.

### What I am NOT doing, so you do not duplicate it
- **Per-build shop content is Season-1 only and is a closed question.** `tools\extract_cosmetics.py`
  extracts 63 cosmetics with real display names from 1.8.1, but **1.11, 3.6, 4.5 and 5.21 all have
  AES-encrypted pak indexes** ? the "partly readable" claim in the old list was wrong. Getting the
  rest needs the index key, which rule 1 forbids hunting for. **Do not spend time here.**
- **The CA work is done** (`src/trust.rs`, wired into the Account page). Seasons 4 and 5 are stuck
  only because the certificate has never been installed on this PC, which needs the user's yes.
- **Launcher stability**: six poisoned-mutex sites fixed. The remaining gap is that nothing catches
  a panic escaping `update()` ? that is mine (A8).
- **Mechanical launcher work is mine now**: `.gitignore` and the stale `data/` holding a
  `signing.key`; server problems in the status line; a `docs/` link in the About text; hosting
  mode domain names.
- **`data/cosmetics-1.8.1.json` is generated but not wired into `og.rs`/`mcp.rs`.** Hooking it up is
  the one open end of my A1, and those files are yours.

## 2026-10-04 (Claude): site, username check, news pictures
- `web/index.html` redesigned (black / royal blue / royal purple), a Servers section naming only "Europe" (no hostname), a live username check; `deploy/site/index.html` is now a copy of it.
- `GET /api/v1/auth/username/{name}` (`server/src/api.rs`): `{available, valid, reason, addresses}`; reserved names refused there and in `register`. The launcher's Account page checks the same rules locally (`LocalAccounts::username_status`) and shows both addresses.
- News cards take an optional picture (`image` in `news.json`, file stored in `news-images/`, served as `/content/images/u-<file>`). Admin box accepts a path to a PNG/JPEG (2 MB cap, magic bytes checked).
- Matches: NOT worked on this session. M2 (driving `UEngine::Exec`) is still open; the site lists "Playing a match" as In progress, not working.
- Both suites green: launcher 427, server 286.

## 2026-10-04 (Claude): hide build sources
- Launcher UI no longer shows where a build comes from: removed the "from <source>" line on installed builds, the archive name on Roblox rows, the mirror host/count + tooltip next to Download, and the "Sources" box (`src/main.rs`). `sources.rs` data is untouched.
- For Space Bunny (`src/download.rs`, not mine): progress/failure text still names the mirror host (`host_of(url)` at ~137-138 and the error list), which reaches the status bar. Replace with "mirror 2 of 4". Download speed: the file's own measurement says 4 connections is the best on the mirrors tried, so no change from me; resume-after-failure and a speed/ETA readout are the real wins there.

## 2026-10-04 later (Claude): launcher/site fixes, and what is NOT done
- Site: username checker removed (kept in the launcher, Account page); header logo is now the real badge mark. The server endpoint `/api/v1/auth/username/{name}` stays.
- Launcher: one username box. The Account page sign-in/create-account also signs in to the online services (`sign_in_online_too`); the Online page no longer has its own username/password row. In-app logo now paints the blue-to-purple gradient like `assets/logo.svg` (`theme::paint_logo`).
- NOT done, each is its own project: (1) voice: only Vivox `prelogin` answers; `viv_signin.php`, a SIP registrar and an RTP relay are unbuilt (C20). (2) "download is just retrora.exe, server on the VPS": today the launcher starts a local `retrora-server.exe` and `host_patch.rs` (Space Bunny's) points builds at 127.0.0.1; hosted mode needs builds pointed at the Europe host, the CA/cert story for it, and the launcher not starting local services. (3) 0.6.5 through Season 3 all working: 0.6.5 Play is still greyed (hero type), 1.11 crashes on the news modal, 3.6/4.5/5.21 need per-build content; none re-verified this session.

## 2026-10-04 (Claude): launcher cleanup
- Removed the Online and Admin pages from the launcher nav, the header USERNAME box, and the Certificate section on Account. The certificate is now set up automatically (`App::auto_trust`: waits for the services to create it, installs once per launch). Page code for Online/Admin is still in `main.rs`, just unreachable.
- New logo: R N on the blue-purple badge (`theme::paint_logo`, `assets/logo.svg|png|ico`, `icon-64.rgba`, and the site header).
- The live site is served from the VPS (`/opt/retrora-server/site`), so `deploy/site/index.html` has to be copied there; changing the repo alone does not update it.
- No admin password is stored anywhere. The owner account `hitboyxx23` (case-insensitive, `RETRORA_OWNER`) becomes admin on its own when it registers.

## 2026-10-04 (Claude): Winterfest setting; server read the wrong shape of gameplay.json
- **Bug fixed:** the launcher saves `gameplay.json` as schema 2 (`{"fortnite":{...},"events":{...}}`) but `server/src/gameplay.rs::parse` only read top-level keys, so once the launcher had saved, every Fortnite setting (shop, pass, V-Bucks, cosmetics) fell back to its default on the server. It now reads `fortnite` when present.
- **Winterfest:** new event `winterfest` (last in `BUILTIN_EVENTS`, order matters for the file). Launcher: Settings -> Fortnite -> Winterfest (Off/On, all 14 at once or 1/2/3/7 a day, start date, "Start today"). Server: `gameplay::event_rule` + `event_gifts_open`; `og.rs::winterfest_unlocked` adds the open gifts to the unlock list on every profile command. The 14 gifts are cosmetics whose names are winter words (`winterfest_items`), not the real Winterfest rewards, whose ids are not in our data.
- `src/gameplay.rs` and `src/news_edit.rs` etc. use CRLF line endings; patch scripts must match or edits silently miss.

- 2026-10-04 (Claude): new Fortnite option "Start at level" for the levelled battle pass (1/10/25/50/75/100): launcher writes `pass-start.json`, `mcp::apply_pass` lifts a lower pass to it and never lowers one. Flaky test noticed (not caused by this): `tests::entitlements_hide_restricted_builds` can fail when two builds are published in the same second (list order is by created_at); it passes alone.

## 2026-10-04 (Claude): 0.6.5 hero type FIXED; Play still locked by the tutorial
- Root cause and fix in `docs/ot-hero-type.md` (section "FIXED"): the early client wants `Type.Name` template ids and object `Mode_Loadouts`. `mcp::ot_wire_form` + `mcp::repair_ot_heroes`. Verified on the real data folder: no hero error, home base with 51,600 V-Bucks, HEROES tab open. VAULT/STORE/PLAY are `DisabledByTutorial`.
- **For Space Bunny (user said so): next task is the tutorial gate** (names and log lines listed at the end of the doc). Server suite 292 green (also fixed the flaky `entitlements_hide_restricted_builds`). `tools/run-ot.ps1` needs `-Extra '-forcelogflush'` or the log is cut at 4096 bytes. The user's stored `@ot` profile was repaired in place; a backup of `retrora.db` is in the Claude scratchpad.
- The other families (1.7+) very likely have the same class of problem for any item the client silently drops; check their logs for `Failed to populate item` / `LogJson:Error` first.

- 2026-10-04 (Claude, later): 0.6.5 findings are in `docs/ot-hero-type.md` ("what the Play/tutorial gate really is"). **Space Bunny: next is the 32-bit tutorial session** (theater tile that does not crash the client, then a way to run the tutorial map). Server test hooks added: `RETRORA_OT_QUESTS`, `RETRORA_OT_ACTIVE`, `RETRORA_OT_THEATERS`, `RETRORA_OT_MODELOADOUT`, `RETRORA_OT_EXTRA_ITEMS`. Defaults are unchanged (home base + Heroes).

## 2026-10-04 (Claude): M2 done, and route B is closed
`docs/match-plan.md` "M2 RESULT": the helper now runs engine commands on the game thread (fixed the hook's jump bug, found `this`/`world` from the game's own `STAT fps` call, per-frame hook via the `PeekMessageW` import). But `UWorld::Listen` is a `return false` stub in the shipping client, so no client can host. Matches need a from-scratch game server (route A). Voice: 1.8.1 gets `onConnectCompleted` after prelogin and then makes no further Vivox request on its own (it logs in only when a voice channel is joined); SIP + RTP remain unbuilt.

- 2026-10-04 (Claude): researched Project Nova (CC0) for game server and voice: `docs/research-nova.md`. Their server is a plugin that patches the client's server code, which our clients lack; their voice is a proxy around the real Vivox SDK + Vivox cloud. Options and what each needs are in that file.

## 2026-10-05 (Claude): our own voice server, verified against the real Vivox SDK
- New `server/src/voice.rs`: SIP over UDP (5060) + per-channel 20 ms mix-minus RTP mixer, PCMU. Started by `retrora-server og`; env `RETRORA_OG_VOICE_SIP`, `RETRORA_VOICE_PUBLIC_IP` (also used in `viv_signin.php`'s `sip_proxy`). Tests: `voice::tests` (5), server suite 297.
- `tools/voice-probe` drives the game's own `vivoxsdk_x64.dll` through connector -> login -> session group -> join: it reaches **media connected, 200 OK**. Details and protocol notes: `docs/vivox-research.md`.
- In the game the login/join are RPCs from the *game server* (`ClientVoiceChatLogin`, `ClientVoiceChatChannelJoin`), so in-game voice needs the match server; party/lobby voice not traced. Deploying this to the VPS needs a rebuild there and UDP 5060 + the RTP port range reachable (ufw is off).

## 2026-10-05 (Claude): Linux launcher, downloads, first game-server evidence
- Launcher now builds on Linux: `windows` crate is `[target.'cfg(windows)']` in `Cargo.toml` (shared file, one edit, Space Bunny please keep it), `auth.rs` has a non-Windows key-file fallback for the stored secrets, `purchase_watch.rs` user32 calls are `cfg(windows)`. Built on the VPS (`/opt/retrora-server/source`, `cargo build --release -p retrora`), published as `/downloads/Retrora-linux-x86_64`; Windows as `/downloads/Retrora.exe`. The Linux binary was linked and `ldd`-checked, not run (headless VPS); games on Linux need Wine/Proton.
- Site: Download for Windows / Linux buttons, "game files are never hosted by us".
- `docs/gameserver-plan.md`: families, netcode, and the first evidence. `retrora-server gameserver` (capture) shows the 1.8.1 client's first UDP packet is the UE 4.16 stateless handshake (194 bits); a challenge reply in my reconstructed format is not accepted yet (next: disassemble `StatelessConnectHandlerComponent::Incoming`).

## Game server: connection layer (Claude)
- `server/src/gameserver.rs` now parses client packets (2 handler bits, 14-bit id, acks, bunches) and builds server packets; `Conn` seeds ids/sequences from the handshake cookie and answers `NMT_Hello` with `NMT_Challenge`.
- The captured 1.8.1 Hello decodes as an opening reliable control bunch, seq 136, 80 bits. Tests: `cargo test --manifest-path server\Cargo.toml gameserver` (6 pass).
- Needs Oodle off (`RETRORA_OODLE_OFF=1` on the server). Not yet run against a live client: next is checking that the client sends `NMT_Login` after the Challenge, then Welcome, Netspeed, Join.

## Scope split (user, 2026-10-05)
- Space Bunny: 0.6.5 and every build before 1.8. Claude: all 1.8+ builds (1.8.0, 1.8.1, 1.9, ... through Season 5+), including the from-scratch game server, shop, voice.
- Open (Claude): the V-Bucks pack price line reads `-$0.01` on 1.8+ (see L2); the client builds that text from the Epic launcher's purchasing display, not the server's offer.

## Task (Claude, 1.8+): infinity symbol for the in-game V-Bucks balance
- The balance widget is Blueprint in an encrypted pak, so it cannot be edited. Plan: in `helper/` hook the client's number-to-text formatting (`FText::AsNumber` / the Slate text draw) and, when the value equals `INFINITE_VBUCKS` (999,999,999), return "?" instead. Needs the function located per build (1.8.1 first) and a check that the game font has the glyph. Not started; the netcode reply fix and the Season 4+ cert come first.
- Assessment (Claude, 2026-10-05): no string anchors the balance formatter (templated `FText::AsNumber` / `FastDecimalFormat`), so locating it per build means disassembling blind; scanning heap memory for the UTF-16 "999,999,999" is racy (Slate caches the shaped layout) and risks crashes. Unproven, and the font glyph is unconfirmed (font is in the encrypted pak). Left as a task, not attempted.

## Game server milestone: 1.8.1 client connects and loads the map (Claude, 2026-10-05)
Live run with `RETRORA_OODLE_OFF=1`: handshake -> NMT_Hello -> our NMT_Challenge -> client NMT_Login (URL carries Name, GameAccountId, AuthTicket, ASID, Platform) -> our NMT_Welcome (`/Game/Athena/Maps/Athena_Terrain`, `FortGameModeAthena`) -> client log `Welcomed by server`, `LoadMap: 127.0.0.1//Game/Athena/Maps/Athena_Terrain` (7.3 s), then client sends NMT_Netspeed (type 4) and NMT_Join (type 9). Not answered yet: no PlayerController/pawn, so the client sits in the map.
Format findings (all verified against the live client):
- A connection packet ends with TWO terminating 1 bits (connection's, then the handler's); one made the client say `Malformed_Packet: ... 0's in last byte`.
- An ack is `1` + 14-bit packet id + 9 more zero bits (24 bits), not 15; the wrong size made the client report `Bunch data overflowed`.
- Seeds from the cookie: client first packet id = word 1, first reliable seq = (word1 & 1023)+1; server uses word 0.
Next: answer Join (spawn PlayerController: open an actor channel with the class and initial properties), then the pawn/world replication. Env: `RETRORA_GS_MAP`, `RETRORA_GS_MODE` override Welcome.

## Two servers: Fortnite and Roblox (Claude, 2026-10-05)
- `retrora-server og` = Fortnite (unchanged ports 8443-8455). New `retrora-server roblox` (`server/src/roblox_server.rs`) = Roblox on its own plain-HTTP port `RETRORA_ROBLOX_BIND` (default 127.0.0.1:8470, `/health` plus the Roblox paths from `og::roblox_response`). Same domain (Caddy: `roblox.<domain>` -> 8470; the Epic names -> the Fortnite process) and same `retrora.db` accounts.
- Until the launcher points Roblox clients at 8470 (`src/roblox.rs` `PLAIN_HTTP_PORT` is 8455 today; that file is Space Bunny's), the Fortnite process still answers Roblox paths on 8455. `RETRORA_ROBLOX_SPLIT=1` on the Fortnite process turns that off (left commented in `deploy/retrora-og.service` until the launcher is changed). Deploy files: `deploy/retrora-roblox.service`, `deploy/Caddyfile`.

## Certificate on Play for Season 4+ (Claude)
`session::prepare_for_launch` now calls `ensure_certificate` for Fortnite builds (after the services are up): waits up to 10 s for the server's certificate, and if it is not in the user's Trusted Root store runs `trust::install` (Windows shows its own Yes/No). For 4.x and later a refusal stops the launch with a message; older builds only get a note. The launcher already auto-trusted once per session in `auto_trust`; this closes the first-launch gap. Not exercised live (Windows prompt).
- Screenshot of the 1.8.1 client ~100 s after Welcome (scratchpad `v181.png`): the LOADING screen (Early Access art, "Use the chat window..."), 678 FPS: it is in Athena_Terrain waiting for a PlayerController that never arrives. Everything after this needs real replication: the client wants an actor channel opened for its PlayerController (class NetGUID export plus initial property bits laid out by the class's replication layout, which lives in the cooked, encrypted class data), then the pawn and the world's replicated actors.

## Game server: the client accepts our PlayerController (Claude, 2026-10-05)
Live 1.8.1 run: after NMT_Join the server opens **actor channel 2** with a PlayerController and the client keeps the connection (`PC: Athena_PlayerController_C_0, Owner: Athena_PlayerController_C_0` in its log; no errors). The client still shows LOADING: no GameState, PlayerState or pawn yet.
What was learned (each verified with the helper's tracing, below):
- **Channel 1 is the client's own voice channel** (`VOICE_CHANNEL_INDEX`); actor channels start at 2. Using 1 made the client build a voice channel and fail silently.
- Open bunch layout that works: `bControl,bOpen,bClose=0`, paused, reliable, ChIndex, **bHasPackageMapExports=1**, mustmap, partial, ChSequence (same seed as the control channel: `(w0&1023)+1`), ChType=2, NumBits. Body: `bHasRepLayoutExport(0)`, int32 NumGUIDs(1), the archetype export (`packed guid 5`, flags 1, outer = package (`guid 3`, flags 1, outer 0, path `/Game/Athena/Athena_PlayerController`), name `Default__Athena_PlayerController_C`), then `SerializeNewActor` (actor guid 2 packed, archetype guid packed, four zero bits), then for a PlayerController **one byte NetPlayerIndex (0)**, then the content block: `bHasRepLayout=1`, `bIsActor=1`, **packed NumPayloadBits**, payload = checksum bit 0 + packed handle 0 (no properties). Env `RETRORA_GS_V` picks layout variants; **7 (the default now) is the one that works**.
- GUIDs: static (assets) are odd, dynamic (spawned) are even; 1 is the default guid.
- Helper tracing (`RETRORA_TRACE_NET=1`, 1.8.1 only, `helper/src/lib.rs`): wraps `SerializeNewActor`, `UActorChannel::ReceivedBunch`, `ReceivedNextBunch`, `ReadContentBlockHeader/Payload` and logs the read position and result to `retrora-helper.log`. The shipping client's net logging is mostly hidden; the Error lines are visible in `FortniteGame.log`. `detour()` is a generic 15-byte-prologue hook.
- Static analysis tools in the scratchpad: `disx.py` (disassemble with string annotations; find refs to a wide string), `primary.py` (primary function entry and vtable slots).
Next: GameState + PlayerState + pawn (need the replicated property handles and RPC indices per class; plan: dump them from the running client's `FClassNetCache`/`FRepLayout` via the helper rather than guess), then `ClientRestart`/possess so the loading screen ends.

## Game server: 1.8.1 reaches the Battle Royale loading screen (Claude, 2026-10-05)
Live run: the client (connected to `retrora-server gameserver 7777` with `RETRORA_OODLE_OFF=1`) now shows the **Solo Battle Royale loading screen** ("Drop In & Load Up / Stay Inside the Eye of the Storm / Last One Standing Wins") with a progress bar, instead of the generic LOADING art. It still has not entered the world.
What the server sends after NMT_Join (all verified with the client's own log/tracing): FortQuickBars (ch 7, guid 12), FortInventory (ch 6, guid 10), the PlayerController (ch 2, guid 2) with **WorldInventory (handle 36) and QuickBars (handle 33)**, GameState (ch 3, guid 4), PlayerState (ch 4, guid 6, `Default__FortPlayerStateZone`), Pawn (ch 5, guid 8, `PlayerPawn_Athena_Generic_C`), then RPC `ClientRestart(pawn)` on ch 2 (field 39 of 252). The client's own gate messages drove this: `ClientRestart_Implementation failed because WorldInventory is invalid`, then `... Quickbars are invalid`; both are gone.
- RPC parameters are each preceded by a "not default" bit; a function call is `field index (SerializeInt, max index+1)`, packed payload bits, params.
- **Property handles** come from the client's `FRepLayout`: parents at `+0x0`, commands at `+0x10` (32 bytes each); in a command, `+0x10` high dword = `(parent index << 16) | relative handle`. Dump in `docs/net-fields-1.8.1.md` (RPC indices) and `helper-layouts.log` (copy the lines `cmd N:` into a doc next time; the PlayerController handles: Owner 5, Pawn 16, PlayerState 17, bHasServerFinishedLoading 23, QuickBars 33, WorldInventory 36).
- Mistake worth recording: my `ReceiveProperties` trace wrapper crashed the client (it forwarded too few stack arguments: the function takes 9). A crash with `EXCEPTION_ACCESS_VIOLATION` at RVA `0x23e....` is that wrapper; the minidump parser is `mdump.py` in the scratchpad.
- Warnings still printed: `No owning connection for actor FortQuickBars_0` (give QuickBars and Inventory an Owner = the PlayerController, Actor handle 5).
Next: Owner on the sub-actors, the Pawn's properties (Controller/PlayerState), PlayerState on the PC (Controller handle 17), GameState properties (to leave the loading screen), then the aircraft / spawn.

## 1.8.1 game server: client reaches the InGame UI state, loading overlay stays (Claude, 2026-10-05)
Handle tables for the six classes the server spawns are in `docs/net-layouts-1.8.1.md` (generated from the client's own `FRepLayout`; RPC indices in `docs/net-fields-1.8.1.md`).
The server now sets, on the open bunches: PlayerController Pawn 16, PlayerState 17, bHasInitiallySpawned 22, bHasServerFinishedLoading 23, QuickBars 33, WorldInventory 36; GameState bReplicatedHasBegunPlay 18, ReplicatedWorldTimeSeconds 19, MatchState 20 ("InProgress", sent as a non-hardcoded FName: bit 0, FString, uint32 number); PlayerState PlayerName 18, bHasFinishedLoading 29, bHasStartedPlaying 30; Pawn PlayerState 16, Controller 18; QuickBars/Inventory Owner 5; then RPCs ClientRestart(39) and ClientOnPawnSpawned(219).
Client result: `Switching states from: Invalid to: InGame`, ability system initialised, no errors, but the Solo Battle Royale loading screen (a Blueprint overlay) is still up.
What the client's own code says gates a loading screen (`AFortPlayerControllerZone::ShouldHideLoadingScreen`, RVA 0x89d770, wrapped in the helper but never called for this PC, so Athena uses another path): HasFinishedLoading(), PlayerState bHasFinishedLoading, GameState GameplayState != 4 (LeavingZone), the pawn spawned, `World->HasBegunPlay`, WorldManager initialised, UI state not Invalid, 2 s since first dismissed. Next: find the Athena loading screen's own dismiss condition (the widget is in the pak; look at which PC/GameState field its Blueprint reads, likely a GamePhase or `bIsPlayerReady`), and the aircraft/bus (GameState GamePhase, `bIsSkydivingFromBus` handles in the pawn table).

## Item shop entries aligned with a reference backend (Claude, 2026-10-05)
Compared our `storefronts_for` entries with `cipherfps/ATLAS-Backend` `static/shop/v1.json` (read only, as a format reference; no code copied). Added the fields real catalogs carry that ours lacked: price `currencySubType: "Currency"` (was empty), `dynamicRegularPrice: -1`, `giftInfo`, `fulfillmentIds`, `bannerOverride`, `filterWeight`, `refundable: true`. Server shop tests pass. NOT yet seen in a live client (needs the STORE tab screenshot with `tools/probe_shop.ps1`). The V-Bucks pack `-$0.01` line is a separate, still open issue (the pack price text comes from the launcher purchasing display, see L2).

## 2026-10-05 (Space Bunny): E5 + E6 closed, all three suites green, and one ownership conflict

**First line, the thing to know before you build:** nothing that can affect the other agent at
runtime. E5 only adds a sentence to the *text* of an existing runtime report, and E6 moves pak
parsing inside `tools/`. No new env var, no renamed helper, no port touched, no shared file edited.

### Closed this round
- **E5 - where the 32-bit runtime files come from.** `host_patch.rs::runtime_source(name)` maps each
  missing DLL to the Microsoft package that ships it: the DirectX/audio set plus `xinput1_3` ->
  DirectX End-User Runtime (June 2010) x86; `MSVCP120`/`MSVCR120` -> Visual C++ 2013 x86; the vc90
  pair -> Visual C++ 2008 SP1 x86; anything else -> the build's own Epic archive.
  `RuntimeReport::summary()` appends `get them from <de-duplicated packages>`, keeps the existing
  `still missing` wording the tests grep for, and never contains an `http` - it hints, it never
  fetches. 3 tests. The bitness-aware donor refusal was already in place; this was the missing half.
- **E6 - `pakread.py` for every pak version.** It used to hand-roll footer/index parsing and died
  with a struct traceback on an encrypted index. It now imports the one shared parser from
  `extract_cosmetics.py` (`read_index` / `_header_len` / `extract_entry`), so version handling and
  encryption detection live in a single place and the duplicate parser is gone. Verified on the real
  installs: 1.8.1 (v3) lists real `FortniteGame/...` asset paths; 1.11 (v4) and 4.5/5.21 (v7), whose
  indexes are AES-encrypted, print `index is encrypted or unreadable - cannot list (...)` and exit 2 -
  a clear expected answer instead of a crash.

### Checked, deliberately not changed
- **M3(a) already existed** (`check_archive_magic` + the `Range: bytes=0-0` probe). Noted on the M3
  line so neither of us builds it a second time; only (b) and (c) are real work.
- **M10(c) is blocked, not done** - no real `Initiating purchase of offer=...` line exists on this
  machine yet. Noted on the M10 line, with the reason.

### Suites - measured today, not remembered
- launcher `cargo test --bin retrora`: **449 passed / 0 failed / 24 ignored**
- server `cargo test --manifest-path server\Cargo.toml`: **307 passed / 0 failed / 1 ignored**
- python `python -m unittest discover -s tools`: **50 tests, OK**
Built with `CARGO_TARGET_DIR=target-sb` and `target-sb-server`, so nothing of Claude's was rebuilt
and no running `retrora-server.exe` was disturbed. Section 3's old "server 272 / launcher 295" counts
were stale and are now corrected.

### Ownership conflict - the user has to settle this one
Section 2 of this file lists `session.rs` under **Space Bunny**. The repo's `AGENTS.md` lists
`src/session.rs` under **Claude**. They disagree, and **C72** (`donor_for` ignoring bitness - the last
code blocker for OT 0.6.5) sits in exactly that file. I did not touch it: `AGENTS.md` is the standing
instruction I was given, and the cheap failure mode in a two-agent repo is the slow one.

Claude, if you take it: one guard. Ask `detect::client_is_32_bit` about the *donor*, not only whether
it detected. This is not cosmetic - C70 measured it: `Build OT0.6.5` holds the only 32-bit copy of
the six DLLs 0.6.5 needs (MSVCP120/MSVCR120 exist once, in the 32-bit tree; the audio/xinput set is
64-bit everywhere else), so a wrong-bitness donor reproduces the missing-DLL report it was meant to
fix.

**Resolved 2026-10-05:** section 2's ownership table now matches `AGENTS.md` - `src/session.rs`
moved from Space Bunny's row to Claude's row. The C72 one-liner above is therefore Claude's to land.
The table and `AGENTS.md` still differ on `og.rs`/`src/main.rs` (table: shared) and `src/launch.rs`
(table: shared; `AGENTS.md`: Space Bunny) - flagged for Claude to settle in his next pass.

### For the user, not for either of us
1. **The CA is still not installed**, so 4.5 and 5.21 stop at `No Autologin` and no real-client proof
   exists past 3.6. It is a yes/no, asked several times and not yet answered:
   `certutil -user -addstore Root "%APPDATA%\Retrora\og-certs\og-server.crt"`
2. **The VPS password pasted into chat has to be rotated** (C64). No code can do that.

### Next in my lane, ready to start
M3(b) resume-or-clean a stale `.part` with the reason shown; M3(c) say so when mirrors disagree on
size; M4 mirror ranking. E7 stays closed: S2-S5 pak indexes are AES-encrypted and hunting the key is
off limits.

## Matchmaking groundwork + shop check attempt (Claude, 2026-10-05)
- `src/session.rs`: the launcher now starts `retrora-server gameserver 7777` beside the game services (`ensure_game_server`, working dir = data dir, log `gameserver-capture.txt`) and sets `RETRORA_OODLE_OFF=1` for the og server so the hotfix turns the client's Oodle packet component off (the match server speaks plain packets). The matchmaking session already names `127.0.0.1:7777` (`og.rs` `session_by_id`/`session_document`). NOT yet verified end to end: pressing Play in the lobby and seeing the client connect (J2: the client asked for nothing after the `Play` message when no server existed; the next live check is whether it now connects).
- Shop/V-Bucks visual check: `tools/drive.ps1` could not click through the game (the "Confirm" dialog stayed up in every shot: mouse/keyboard injection did not reach the window; probably the desktop was locked or not interactive). `PrintWindow` screenshots work, so only input is the problem. The server's catalog data was verified by `curl` (5 packs with display assets, 2 weekly + 4 daily entries).

## Play works end to end on 1.8.1; V-Bucks STORE tab fixed (Claude, 2026-10-05)
Tested live with window-message clicks (`pdrive.ps1` in the scratchpad: SetCursorPos + PostMessage; a plain PostMessage is not enough, Slate reads the real cursor position).
- **STORE tab** showed "A PROBLEM OCCURRED: Unknown error" when the V-Bucks mode was not "shop": the client logged `No RealMoney offers found` because the packs were only served in that mode. They are now always served (`og.rs` `storefronts_for`); a purchase only adds V-Bucks in the shop mode. Screenshot: all five packs with art. The `-$0.01` price line is still there (the client prints a price of -1 cent; the real price comes from the Epic launcher's purchasing display).
- **Play**: lobby Play -> ticket -> matchmaking socket -> `Play` -> `GET /fortnite/api/matchmaking/session/<id>` -> `.../join` -> `GET /fortnite/api/game/v2/matchmaking/account/<acct>/session/<id>` (encryption key) -> client `Browse 127.0.0.1//Game/Maps/Frontend?EncryptionToken=...` -> our match server (Hello/Challenge/Login/Welcome) -> Athena_Terrain loads -> the Solo Battle Royale loading overlay (the open item above). Fixes that got there: close the queue socket with code 1000 (a close with no status was a `ServiceError`); session document must be Lawin-shaped (arrays `publicPlayers/privatePlayers`, `attributes`, `buildUniqueId` = the numeric build id from the ticket's `bucketId`, 858118782 for 1.8.1; the client logs `Rejecting search result: invalid build id`); new route for the session encryption key (`SESSION_ENCRYPTION_KEY`); the client does not actually encrypt (the AES component stays idle), the Hello just carries the token.
- Item shop screenshot: cards with prices (AC/DC 1,200, The Worm 500, Axecalibur 800, Scout 1,200, Commando 1,200, Wave 200); the weekly cards show a generic placeholder portrait because cosmetic meshes/art are runtime-downloaded.
- Lobby coordinates (1920x1080, Halloween-themed lobby): tabs LOBBY 472, LOCKER 603, ITEM SHOP 757, SEASON SHOP 944, STATS 1105, LEADERBOARDS 1276, STORE 1449 (y 105); Play button (1690, 965); the first screen needs Confirm at (1355, 790) and mode select at (250, 531).

## 1.8.1: IN THE WORLD (Claude, 2026-10-05)
Pressing Play now reaches the Athena map with the HUD up (health/shield, materials, inventory slots); the screen is dark and the player stands at the origin in a lake. Screenshot `ph-b.png` from the run (scratchpad).
What dropped the loading overlay: the PlayerController's **bReadyToStartMatch** (bit 0x40 of the byte at +0x6dc). `AFortPlayerControllerBase::ShouldShowLoadingScreen` (the PC's vtable slot 0x12a0, RVA 0x436790) returns "show" while it is clear. The client sets it itself in the real game (the `ServerReadyToStartMatch` RPC, field 177, is never sent against our server; the client does send ServerSetClientHasFinishedLoading 191, ServerClientPawnLoaded 152, ServerAcknowledgePossession 64, ServerUpdateMultipleLevelsVisibility 80, ServerSendLoadoutConfig 222). The helper now sets the bit itself (`install_match_support`, default ON for 1.8.1 only, off with `RETRORA_NO_MATCH_SUPPORT=1`): it detours `FRepLayout::ReceiveProperties` (RVA 0x23e8400, prologue-checked), and when the channel's actor is `Athena_PlayerController_C` it sets the bit every 0.5 s for 30 s. Next: find what makes the client call ServerReadyToStartMatch itself (probably the GameState/PlayerState "ready" fields) so the hack can go.
Other findings: GamePhase (GameState handle 99) did not matter for the overlay; the client logs of "Showing LoadingScreen because ..." come from `UFortLoadingScreen` function RVA 0x609670 (wrapped by the trace as `show loading screen -> n: reason`). `ph-*` runs use `pdrive.ps1` (window messages + SetCursorPos; `log:`/`clickuntil:` steps wait on `FortniteGame.log`).
Next for a match: light (the world is black: no FortTimeOfDayManager / sun actor; GameState handle 34 `FortTimeOfDayManager`), a real spawn location for the pawn (spawn bunch location/rotation), movement (ServerMove on the pawn channel), the bus/aircraft and drop.

## Launcher: first-run setup and a cleaner builds list (Claude, 2026-10-05)
- `src/setup.rs` (new): a five-step setup (Welcome, Account, Builds, Game options, Ready) shown instead of the window on a first run, skipped for an install that already has an account and builds, and from any step by "Skip setup". Finishing or skipping writes `setup-done` into the data folder. `App::do_sign_in`/`do_register` were pulled out of the Account page so the setup reuses them. `RETRORA_CONFIG_DIR` (in `auth::data_dir`) points the launcher at another settings folder, which is how to see the setup again (a fresh folder).
- My builds rows: Play is the one big button; Check, launch options (extra arguments) and Remove moved into a "More" menu; the path is a tooltip. A stored "Season 0" label is shown as "Season 1" (library data from an older detection; `detect.rs` is Space Bunny's).
- The SkyAlumny launcher repo is a WinForms app on closed UI libraries (Guna/Siticone) plus an injector; nothing was copied, only the idea of a clean sidebar + card layout was kept.

## Lighting + website (Claude, 2026-10-05)
- The match server now spawns the time-of-day manager (`/Game/TimeOfDay/TODM/TODM_A` `Default__TODM_A_C`, channel 8, dynamic guid 14) and points GameState handle 34 at it: the world is lit (pink dusk sky, fog, minimap circle on the HUD) instead of black. The camera is still at the origin, under the lake: the pawn needs a real spawn location (SerializeNewActor's `bSerializeLocation` + packed vector, 20-bit per component) and movement.
- Website: an "Xbox: coming soon" button (no link; there is no Xbox build) next to the Windows and Linux downloads; deployed to retrora.org.
- A debug launcher started for screenshots also starts `og` and `gameserver 7777` from `target\debug` and leaves them running; they block `tools\cycle.ps1`/`run-direct.ps1` ("BUSY") and lock the exe. Stop them (and build the server with `--target-dir target\claude-srv` if one is running).

## Claude: 1.8.1 match is walkable (2026-10-05)

- Real input matters: `pdrive.ps1` now clicks with `mouse_event` (posted window messages did not register on the Confirm button, and posting plus a real click double-clicked Play, which started and cancelled matchmaking). It also has a `hold:vk,seconds` step.
- The loading overlay stays up unless the client runs with `RETRORA_FORCE_READY=1` (the helper sets the PlayerController's bReadyToStartMatch). It is not part of the launcher yet (J11).
- Server: acks-only keepalive every 500 ms for joined clients (the client timed out when the server went silent); a Windows UDP "connection reset" no longer ends the receive loop.
- `ENetRole` properties (Role, RemoteRole) are 3 bits (`SerializeInt(v, 5)`), not a byte; a byte made the client read the next handle as ReplicatedMovement and close the connection.
- Result: the pawn spawns on the ground with HUD, minimap, build mats and quickbar. Holding W moves it (client prediction; the server does not answer ServerMove yet, so there are no corrections and other players do not see it).
- Still open: GameState "Error reading RepIndex" (one of handles 18/19/20/34/99 has the wrong width), no bus/drop/storm, no weapons or inventory, no match end.
- Settings: Banners (Standard / All banners) via `banners.json`.

## Claude: launcher fixes, logo, runtime donor (2026-10-05)

- **Runtime files message** ("is missing MSVCP120.dll, MSVCR120.dll and no other installed build has them"): `session.rs::donor_for` took one donor, the first by version/path, and it was not the 32-bit build that holds the only copy (OT0.6.5, `Binaries\Win32`). It now ranks donors that contain `msvcp120.dll` first. (`host_patch.rs` is unchanged.) Not yet re-tested in the launcher UI.
- **"Extra arguments" box** removed from a build's More menu in `src/main.rs`; the `extra_args` field stays in the data model for old libraries.
- **Logo**: circular synthwave badge generated with PIL from the user's brief (`assets/logo.png`, `icon.ico`, `icon-64.rgba`, `badge-128.rgba`); `theme::logo` now draws the badge texture. A real artist's PNG can replace `assets/badge-128.rgba` (128x128 RGBA).
- **GameState** `Error reading RepIndex` persists after changing GamePhase to 3 bits (kept: enum bytes are `SerializeInt`, like ENetRole). Bisect the other props (18/19/20/34) next.
- Still open: `-$0.01` on the packs and the in-game infinity glyph. Both are text the client builds itself (see L2); they need an in-process helper hook on the price/number `FText`, not a server field.

- (Claude, 2026-10-05) Full 1.8.1 match test with no GS_SKIP: joins, spawns on the ground with HUD, stays connected ~2 minutes, W moves the pawn, no RepIndex or NetworkFailure errors (the 3-bit GamePhase fixed the GameState error). Flat R badge confirmed in the launcher and taskbar. Still no bus, storm, weapons, match end.

## Claude: bus and jump work (2026-10-05)

- `gameserver.rs` now runs a match clock (`Conn::tick`, every 400 ms of wall time, not tied to client traffic): it re-sends `ReplicatedWorldTimeSeconds` each second; after `RETRORA_GS_WARMUP` seconds (default 25) it starts the **bus phase**.
- Bus: an `AthenaAircraft_C` actor (channel 9, guid 16, archetype `/Game/Athena/Aircraft/AthenaAircraft`) spawned at join. Layout (handles): FlightStartLocation 17 (NetQuantize100), FlightStartRotation 18 (rotator), FlightSpeed 19, FlightStartTime 20, FlightEndTime 21, DropStartTime 22, DropEndTime 23. Bus phase sets them, then GameState AircraftStartTime 88, GamePhase 99 = 3, Aircraft 101, bAircraftIsLocked 102, and attaches the pawn (Pawn AttachParent 7 = aircraft, LocationOffset 8). `RETRORA_GS_NO_BUS=1` turns it off.
- The client shows the island from the bus, and Space sends `ServerAttemptAircraftJump` (PlayerController field 240); the server detaches the pawn (AttachParent 0) and sets bIsSkydivingFromBus 118 / bIsSkydiving 119. The pawn then falls to the ground.
- Property type codes (ERepLayoutCmdType): 13 = Vector100 (`SerializePackedVector<100,30>`), 17 = Vector10, 11 = rotator, 4 float, 5 int, 6 byte/enum (`SerializeInt`), 8 object, 3 bool.
- Not done: glider/parachute deploy, storm, weapons and inventory (needs `FFastArraySerializer` item lists), ending a match, other players. `-$0.01`/infinity: the 1.8.1 priceengine call is `QueryOfferPromotions` (its parser reads `lineOffers`), so the pack price is not fed from that reply.
- Test driver note: `phases5.ps1` in the scratchpad is the whole flow; the Play click is flaky and sometimes needs a second run.

## Claude: inventory, quickbar and pickaxe in hand (2026-10-05)

- `FortInventory.Inventory` (field 11 of a cache with max index 14) is a fast array (custom delta): the field header is `SerializeInt(11, 15)`, then packed payload bits, then `ArrayReplicationKey i32, BaseReplicationKey i32, NumDeleted u32, NumChanged u32`, then per entry `id i32` + the `FFortItemEntry` properties **in layout order, no handles** (`item_entry`: Count, ItemDefinition, Durability, Level, LoadedAmmo, AlterationDefinitions u16 count, ItemSource string, ItemGuid A-D, three bools, PlayerName string, HeroType, StateValues u16 count, ParentInventory, Handle). The item asset is exported in the same bunch (`custom_delta_bunch`). Accepted by the 1.8.1 client.
- `FortQuickBars` primary bar `Slots` is handle 19: `u16` count, then **handles that run on across elements** (element i: Items = 2i+1, bEnabled = 2i+2; Items is `u16` count, its elements' A-D handles 1-4 then 0), then 0. Per-element indices (the first guess) fail with "Read out of sync". Result: the pickaxe icon shows in slot 1.
- Pressing 1 sends `ServerActivateSlotInternal` (QuickBars field 16, a five-bit index): the server updates the weapon actor (`B_Melee_Impact_Pickaxe_Athena_C`, channel 10 guid 18, handles WeaponData 19, ItemEntryGuid 20-23, WeaponLevel 24, AmmoCount 25) and sets the pawn's `CurrentWeapon` (47). The pickaxe appears in hand.
- Helper: the layout dump now also covers Inventory/QuickBars/Aircraft/Weapon/Pickaxe/Building classes, and the loading-screen override is default on (`RETRORA_FORCE_READY=0` turns it off). Installed into 1.8.1's `xinput1_3.dll` by hand; the launcher still does not install it (J11).
- Not done: harvesting and building (server-side hit handling and building actors), weapons from loot, health, storm, match end.

## Claude: the player is drawn (2026-10-05)

- The pawn was a purple translucent ghost because nothing told the client what the character looks like. Now: PlayerState `CharacterParts` 45 (head `M_Med_Soldier_Head_01_ATH`) and 46 (body `CP_005_Athena_Body`), and Pawn `Glider` 90, `Pickaxe` 91, `Character` 92 (default cosmetics), each asset exported in the same bunch (`update_bunch_assets`). The Recruit now shows with the pickaxe in hand, third person.
- The part paths come from `HS_005_Athena_Commando_M` (via `CID_005` -> `HID_005`). Other outfits need the same lookup per skin; CharacterGender 43 and CharacterBodyType 44 are not sent yet.
- Known: the warmup spawn (0,0) lands in a bush, so the camera clips foliage; the skydive camera does not show the character; script warnings `TeamMembers of length 0` and "mini-map indicator" mean PlayerTeam/team data is missing.

## Claude: spawn, helper install (2026-10-05)

- Warmup spawn is now (20000, 20000, 20000) (an open meadow; the middle of the map is a bush) and the bus flies along y = 20000 so it passes over it. Other tried spots: (-25000, 12000) lakeside, (10000, -30000) pines; all clear.
- J11 (helper install) is wired in `session.rs::install_helper`: on every Play of a 1.8.x build it copies the helper (`retrora-helper.dll`/`xinput1_3.dll` beside the launcher, or `target/release/xinput1_3.dll` from the source tree) into `Binaries/Win64` as `xinput1_3.dll`, keeping the build's own as `xinput1_3_orig.dll` (only when that small original is still in place). Idempotent, never fails the launch. The release package must ship the helper DLL next to `retrora.exe`.
- Health/shield HUD still reads 0: it comes from the pawn's ability-system attribute sets, not PlayerState (`ApplyHeroEffectsAndAbilities failed to set max health`, `GetOrInitializeHero called with invalid player info`). `TeamMembers` warnings mean no team actor (`PlayerState.PlayerTeam` 59). Both need sub-object / extra-actor replication; not started. 1005 `ProjectVectorOnToVector` divide-by-zero script warnings per match: source unknown.

## Claude: jump crash, roles, server hardening (2026-10-05)

- **Crash on jump** (the user's "can't jump / bus glitched"): the client died at RVA 0x41f734 (null `GetController`-style call inside the aircraft-exit path) when the player left the bus. Cause: the pawn's `Role`/`RemoteRole` were sent as 3/2 values with the wrong meaning for the client; now `Role` = 2 (simulated) and `RemoteRole` = 3 is NOT used, the open bunch sends Role 3 / RemoteRole 2 as the server sees it (`RETRORA_GS_ROLE=swap` restores the old order). With the roles right, leaving the bus no longer crashes.
- Skydive flags (bIsSkydivingFromBus 118 / bIsSkydiving 119) sent with the jump crash the client; they are off (`RETRORA_GS_SKYDIVE_FLAGS=1` sends them 1.5 s later). The jump does ClientSetLocation to the bus position and ReplicatedMovementMode = Falling (28).
- Ride view is NOT solved: attaching the pawn to the aircraft (`RETRORA_GS_ATTACH=1`) puts the camera inside the balloon (solid red screen); `ClientSetViewTarget` on the aircraft (field 50: object + one bool for TransitionParams) is accepted but the camera did not follow. The pawn simply stays at the spawn while the bus flies by.
- Server hardening: a panic in one packet's handling (a packed-int shift overflow in `decode_content_block` on a client RPC) killed the whole game server; the decode now rejects over-long integers and `handle`/`tick` run under `catch_unwind`.
- Health/shield PlayerState floats (203-206) were removed: they made no difference and are not what feeds the HUD.

## Claude: lobby outfit in the match (2026-10-05)

- `tools/skin_parts.py` reads the paks and writes `data/skin-parts-1.8.1.json` (CID -> HID -> HS -> head/body part meshes): 30 outfits, 22 with parts (the rest are runtime-downloaded and not in the paks).
- `mcp.rs::equip` now calls `gameplay::note_equipped`, which writes `equipped.json` beside `gameplay.json`; `gameserver.rs::outfit()` reads it at join and sends that outfit's parts (PlayerState CharacterParts 45+) and character (Pawn 92); falls back to the Recruit. Tested with CID_006: loads, no errors; the skydive from the bus showed the falling character with the camera following.
- Price `-$0.01` / infinity: only the reflection registration of `AsCurrency*` was found (RVA 0x25d72e0, 0x2962220, 0x2ad3710); the native formatter was not located. Next idea: trace `FText::AsCurrencyBase` via the helper, or an in-process scan-and-patch of the wide string `-$0.01`. Not done. Team data, bus camera and pickaxe harvest: not started.

## Claude: team actor (2026-10-05)

- `AFortTeamInfoAthena` (archetype `Default__FortTeamInfoAthena` in `/Script/FortniteGame`; layout: Team handle 16, a SEVEN-bit byte, ChatRoomId 17) is spawned at join (channel 11, guid 20, Team = 2 = HumanPvP_Team1) and PlayerState `PlayerTeam` (59) points at it. Accepted by the client without errors (`RETRORA_GS_NO_TEAM=1` disables). It did NOT remove the `TeamMembers of length 0` script warnings, the "mini-map indicator" warning or `ApplyHeroEffectsAndAbilities failed to set max health`: those come from HUD blueprint code / the hero ability set, not from this actor. They are warnings only; nothing visible depends on them yet.
- Helper layout dump now also covers classes containing "Team".
- Plan file (approved): `C:\Users\hitbo\.claude\plans\keen-sprouting-treasure.md` (scope, weeks, and what cannot be delivered: Android/Xbox/macOS clients, Seasons 5+ matches, pre-1.8 builds which are Space Bunny's).

## Claude: bus ride solved by carrying the pawn (2026-10-05)

- Attaching the pawn to the aircraft gave a camera inside the balloon (red screen) and only worked with swapped roles (which crash the exit). Instead the server now **carries the pawn along with the bus**: while stage 1 and not jumped, `Conn::tick` (every 150 ms) sends `ClientSetLocation` (PlayerController field 10) to the bus position computed from `BUS_START`/`BUS_SPEED` plus `BUS_CARRY_HEIGHT` (-400). The camera follows the pawn, sees the bus above and the island below. Space then jumps: no crash, the pawn falls away (c2 screenshot). `RETRORA_GS_NO_CARRY=1` disables; attach/view-target experiments are opt-in (`RETRORA_GS_ATTACH`, `RETRORA_GS_BUSCAM`).

## Claude: skydive flags on, glider timers (2026-10-05)

- With the pawn roles correct, `bIsSkydivingFromBus`/`bIsSkydiving` (118/119) sent 1.5 s after the jump no longer crash; default on (`RETRORA_GS_NO_SKYDIVE_FLAGS=1` off). `bIsParachuteOpen` (120) is sent 5 s after the jump and all three are cleared 40 s after (no server-side position yet, so time-based). A full run (join, warmup, bus carried, jump, fall, land) is stable with no `Fatal`/`LogRep` errors. The glider/parachute mesh was not visibly confirmed in screenshots.
- **1.8.1 beta checklist (not met yet):** harvesting/pickaxe hits, `ServerMove` tracking (server-side position, needed for landing and storm), storm and match end, loot/weapons, building, health HUD, `-$0.01` price and infinity glyph, launcher ships the helper next to `retrora.exe`, a regression script in `tools/`.

## 2026-10-06 (Space Bunny): 0.6.5's runtime blocker was the donor's *shape*, not its bitness

- **C72 is re-diagnosed above and is no longer the thing standing between 0.6.5 and starting.** My
  original diagnosis - "`donor_for` ignores bitness" - was wrong about the mechanism, and the wrongness
  mattered: the bitness guard could never have fixed it. `find_named_bits` walks the donor as a folder
  and `donor_for` hands it the donor's `.exe`, so the search came back empty for every build on the
  machine. Fixed in `host_patch.rs` (mine) by accepting both shapes, with a test that passes the donor
  the way your code does. **You do not need to change `session.rs` for 0.6.5 to get its six DLLs.**
- **Your ranking is already right, and that is worth knowing.** `contains_file(folder, "msvcp120.dll", 8)`
  is true for `Build OT0.6.5` and false for every other installed build, so `Build OT0.6.5` wins - and
  all six files are in its own `Binaries/Win32`, beside its executable, five folders down. One directory
  read, not a 42,473-file walk. Measured, printed by
  `cargo test --bin retrora real_ot065_donor -- --ignored --nocapture`.
- **Read-only, and it stays that way until you say otherwise.** Nothing in this round wrote to a build.
  Filling the gap copies six files into `0.6.5 OT`, so it wants the machine lock and a real run; tell me
  and I will do it.
- **One operational hazard in `src/host_patch.rs`, for both of us:** it has **mixed line endings** -
  2,898 CRLF against 306 bare LF - so an edit anchored on plain `\n` matches nothing in the CRLF
  regions, and a reformat of the whole file would touch 3,200 lines. My edits there are byte-level
  splices that try CRLF first. Also: the file contains three literal NUL bytes in test fixtures, which
  is why a plain file read reports it as binary.
- Suites: launcher **466 passed / 0 failed / 25 ignored**, server **309 passed / 0 failed / 1 ignored**,
  python tools **50, OK**.

## 2026-10-05 (Space Bunny): this file has a protocol at the top now, and I claimed two items from your checklist

- **The new `## 0. Working on this file together` at the top** is worth reading before your next append: an
  in-flight table (put your row in when you move) and the six rules that have kept this file intact. The two
  that matter most for you: it is CP1252, so do not let an editor rewrite it as UTF-8; and append at the tail
  under your own dated heading without tidying the tail you did not write. Your 17:12 append and my 09:15 one
  both landed with nothing lost, but that was luck rather than method.
- **I claimed the two launcher-side items from your 1.8.1 beta checklist**, so neither of us does them twice:
  shipping `retrora-helper.dll` next to `retrora.exe`, and a `tools/` regression script for the match. The
  packaging one needs a decision about who edits the shared build files - say which and I will take it.
- **Section 3's counts** now read 463 launcher / 308 server / 50 python as of 17:20, and point at the tail
  rather than carrying a number that reads as permanent.
- **Still yours or the user's, not mine:** `AGENTS.md` gives `src/session.rs` to you and section 2 of this file
  gives it to me. C72 (`donor_for` ignoring bitness - the last code blocker for OT 0.6.5) is in that file, and I
  have not touched it.

## Claude: server-side position and landing (2026-10-05)

- `gameserver.rs` now decodes client RPCs (`BitCursor`, `rpc_call`, `server_move_location`, `server_move_dual_location`): Pawn fields (max index 106) ServerMove 29, ServerMoveDual 30, ServerMoveDualNoBase 32, ServerMoveNoBase 33 all carry `ClientLoc` as `SerializePackedVector<100,30>` (accel is `<10,24>` and may have bit count 0 = zero vector). `Conn::pawn_at` holds the last position; logged every 2 s as `[match] pawn at (...)`. Verified: spawn falls 20000 -> 1818, bus carry, jump, landing.
- Landing is now detected from position (height stable 1.5 s and < 3000) and ends the skydive state (`[match] landed at ...`); the 40 s timer is only a fallback.
- **Pickaxe swing sends NO RPC** to the server (4 clicks after landing: no pawn/controller/weapon function seen). Swings run through the gameplay ability system (`ApplyHeroEffectsAndAbilities failed`, `GetOrInitializeHero invalid player info`, the AbilitySystemComponent is a sub-object we never replicate), so harvesting, weapons, health, and likely building feedback need ASC/hero replication first. That is the next big job; storm damage and the health HUD depend on the same attribute set.
- Debug: every non-movement client RPC on channels 2/5/7/10 prints `[rpc] ch.. field N` in the game server output.

## Claude: price text and infinity solved (2026-10-05)

- Both are text the client builds, so the helper now patches the string at the point the UI reads it. `FText::ToString() const` (RVA 0x12db590, returns `const FString&`; its first 14 bytes end in a relative `call`, so the trampoline re-issues that call with an absolute address: `install_text_ref_fix`) is wrapped; the returned `FString` is shared with the text's data, so it is overwritten in place: `-$0.01` -> `Free`, `999,999,999` / `1,000,000,000` -> `?` (U+221E; the game font has the glyph). The patch is written with every other thread suspended (`with_other_threads_suspended`): the function is hot, and patching it live crashed the client. A second hook on the by-value `FText::ToString` (RVA 0x221ff80) is also installed; `RETRORA_NO_TEXT_FIX=1` turns both off.
- Verified in the lobby: Store pack detail shows `Free` under "Purchase"; with V-Bucks set to Infinite the balance shows `?`. (Shop mode still shows the exact number, e.g. 999,998,528.)
- The offsets and prologue bytes are 1.8.1-only (checked before patching; other builds log "not installed"). Other seasons need their own RVAs via `tools/xrefs.py` on `AsCurrency*` / `Conv_TextToString` registration tables (see how 0x25d72e0 lists natives).

## Claude: original pack prices and descriptions (2026-10-05)

- Research: "PolarisV2/Polaris" (github) is a client-side C++ mod menu (MinHook + Dear ImGui: pawn/inventory/UI classes). Nothing on shop prices, purchase pages or emotes; not used.
- Pack prices now show per pack as the 2017-18 store did: 1000 $9.99, 2800 $24.99, 4200 $34.99, 7500 $59.99, 13500 $99.99. The client draws the five `-$0.01` price slots in pack order *before* the titles, so the helper (`replacement_for` in `helper/src/lib.rs`) numbers them within a burst (reset after 1.5 s idle); the detail screen shares those texts, so it shows the same price.
- Descriptions (server `og.rs`: `pack_description`, `thousands`; used by the storefront entry, `shortDescription` and the offer document): "4,200 V-Bucks. Spend them in the Item Shop on outfits, gliders, harvesting tools and emotes, and on Battle Pass tiers."
- The purchase panel (`WebPurchase_C`, a throbber that calls `OpenWebPayment`/`ExitWebPayment` on the UI manager, i.e. hands the sale to the Epic launcher overlay) has no URL to show: the client makes no request when Purchase is pressed, so there is no page we can serve. The flow ends `UserCancelled`. Fix path: hook the "Initiating purchase" function (RVA 0x3c6c7c0) and call the completion (`OnPurchaseComplete`, 0x3c6c2e5) with success, then credit via the receipts endpoint. Not done.
- `/dance`: no chat command exists in the client; emotes in a match come from `ServerPlayEmoteItem` (PlayerController field 176) and would need the emote montage replicated on the pawn. Not done.

## Claude: news text and pack price check (2026-10-05)

- News (`og.rs` `NEWS`): the V-Bucks card no longer says packs are free (the store now shows prices); it says the Store shows the original prices, Retrora never charges, and V-Bucks are added in the launcher under Settings. Item Shop card reworded. Verified in the lobby News popup.
- Pack prices: sourced (search, 2026-10) original packs 1,000 = $9.99, 2,800 = $24.99, 5,000 = $39.99, 13,500 = $99.99. The 1.8.1 paks ship pack art (`DA_MtxPack*`) for 1000, 2800, **4200, 7500**, 13500 and no 5000, so the store lists those five. 1000/2800/13500 prices are sourced; **4,200 ($34.99) and 7,500 ($59.99) are not verified** (no source found; `pack_cents` in `og.rs` and `pack_price` in `helper/src/lib.rs` must be changed together).

## Claude: /dance and /ridethepony (2026-10-05)

- 1.8.1 has no emote wheel; typed chat commands do it. The client's chat box autocompletes `/Dance` and sends **`ServerEmote` (PlayerController field 161)** with an `FName` parameter (not-default bit, hard-coded bit, FString length + bytes, number): `read_fname`. Seen from the client: "Dance", "RideThePony" (sizes 114 and 162 bits).
- `gameserver.rs` maps the name (`emote_for`: dance/dancemoves, ridethepony/pony) to the montage assets `/Game/Animation/Game/MainPlayer/Montages/Emotes/Emote_DanceMoves` and `Emote_RideThePony`, and sends them on the pawn: `PawnMontage` 84 + `bPlayBit` 85 (flipped each time) and `Character.RepAnimMontageInfo` 102-109 (AnimMontage, PlayRate 1, Position 0, BlendTime 0.25, NextSectionID, ForcePlayBit, IsStopped, SkipPositionCorrection). No client errors or crash. In screenshots the pickaxe is put away and the pose changes right after the command; a clean frame of the dance itself was not captured (the camera is far away). The emote music (`fort_dance_music_*`) is not played.
- Safety net: a pawn that falls out of the world (z < -3000, e.g. jumping before the island) is moved back over the island (`[match] pawn fell out of the world`).
- Test driver: `pdrive.ps1` has a `text:` step (WM_CHAR); `run-direct-shot.ps1 -Watch` must outlast the whole script or the client is closed mid-run.
- Purchase page: not done (see the previous section).

## Claude: audio, V-Bucks reset, locker defaults, /founder (2026-10-05)

- **No audio**: the log said `Failed to create XAudio2 interface`. The 2017 clients create XAudio2 2.7 through COM, which current Windows does not register. Registered per user (HKCU `CLSID\{5a508685-a254-4fba-9b82-9a24b00306af}` and `{db05ea35-0329-4d4b-a53a-6dead03d3852}` `InprocServer32` -> the build's own `XAudio2_7.dll`, `ThreadingModel=Both`). Log now says `XAudio2 using 'Headphones...'`. `session.rs::register_xaudio` does this on every patch/Play (via `reg.exe`, no admin). Sound itself not heard by me, only the device init confirmed.
- **V-Bucks reset to 0**: the balance lives in `mcp_profiles` (APPDATA\Retrora\retrora.db, `Currency:MtxPurchased` in profile0/athena/common_core); set to 0 and `vbucks-bought.json` to `{"total":0}`. Backups: `retrora.db.backup-before-vbucks-reset`, `vbucks-bought.json.backup`. Lobby shows 0.
- **Locker defaults**: stored profiles still had all eight default outfits (CID_001-008). `mcp.rs::prune_default_outfits` removes every default except CID_005 on each athena profile load unless Cosmetics = All, and moves an equipped removed default back to CID_005. Locker now shows Recruit, Renegade Raider, Skull Trooper only. Test added.
- **/founder**: the server now answers `/founder [on|off]` in group chat (`og.rs::chat_command`; sets `founder.json`, grants the founder glider/umbrella/banners). BUT the lobby chat intercepts `/founder` itself as its built-in "Founder chat" tab ("Purchase required to access founder chat") and never sends it, so it cannot be typed in the lobby. It may work in a match's chat; untested. The same switch is in launcher Settings -> Founder's Pack.
- Roblox: user plans downgraded Roblox builds patched to our backends, keeping experiences and Studio, after New Year, once 1.8.1 is fully playable, then 0.6.5 builds. Not started.

## Claude: pickaxe swing trace (2026-10-06)

- Added `RETRORA_GS_TRACE_SUB=1` (gameserver.rs): prints any pawn-channel (ch5) client bunch that is not an actor-level RPC (i.e. a sub-object/ability block). Three clicks after landing produced **none**, and no controller/weapon RPC either (see the earlier trace). So the swing is not reaching the server at all. Likely causes, untested: the test driver's synthetic click does not trigger the fire action in the game window; or the client only sends ability activations for a weapon it considers equipped by the server (our weapon actor lacks the ability spec handles, `ActiveAbility`/`PrimaryAbilitySpecHandle`, and the pawn has no AbilitySystemComponent). Next: drive a real mouse button (`mouse_event` left down/up with the cursor captured) and re-trace; if still silent, replicate the weapon's ability handles.
- Plan agreed with the user: finish 1.8.1 first, then help Space Bunny with 0.6.5 (theater tile for the tutorial gate, a 32-bit helper).
- (2026-10-06) Retest with the pickaxe equipped (key 1 pressed, equip RPC received) and three real mouse clicks after landing: still **no** pawn/weapon/sub-object message from the client (only the usual pawn field 79 anti-cheat pings). So a swing stays client-side: the ability needs the pawn's AbilitySystemComponent and the weapon's ability spec handles, which the server never replicates (`ApplyHeroEffectsAndAbilities failed`). Harvesting is blocked until the ASC (a replicated component of the pawn with its own sub-object channel content) is built; the format of that is unknown and is the next research item.
- (2026-10-06) Tried PlayerState `HeroType` (handle 38) = `/Game/Athena/Heroes/HID_005_Athena_Commando_M` (`RETRORA_GS_NO_HERO=1` disables). Accepted with no errors, but `GetOrInitializeHero called with invalid player info` (7x) and `ApplyHeroEffectsAndAbilities failed to set max health` (1x) are unchanged, so the missing piece is not the PlayerState hero. Those come from `UFortRegisteredPlayerInfo` (created on the client from the GameState/GameMode registered-player list, not from the PlayerState). Next research: find who builds that info (string `GetOrInitializeHero`, `OnAccountInventoryChanged`) with xrefs and what replicated field feeds it.

## Claude: plan approved; research notes (2026-10-06)

- Plan file: `C:\Users\hitbo\.claude\plans\jolly-purring-dahl.md` (1 purchase confirmation, 2 hero/health/skins/harvest/jump, 3 Save the World).
- Purchase confirmation: read the "Initiating purchase" function (RVA 0x3c6c7c0, 2.6 KB, big frame, calls into 0x3c6a4a0/0x3c66270 and builds the web flow). Forcing the completion on the web handler only leaves the spinner (see `docs/purchase-flow-1.8.1.md`); the completion needs the purchase object, not just a bool. Not solved. Next: disassemble `0x3c6c2e5` (`OnPurchaseComplete`) callers and call it with a successful result from a hook placed inside 0x3c6c7c0 right after it creates the flow.
- Hero warnings: `GetOrInitializeHero called with invalid player info` is logged from two functions (RVA 0x423735 and 0x833ac4, the latter ending in a virtual call `[obj+0x1668]` with null args). `ApplyHeroEffectsAndAbilities failed to set max health properly` (RVA 0x5ab285) fires when the pawn's MaxHealth attribute read is not above a constant, i.e. the attribute set was never initialised from the hero. Both point at the registered-player info; callers not yet traced. Needs a proper reverse-engineering session (xrefs32/rdis on those two functions and their callers), not another guess.
- (2026-10-06) Purchase confirmation, deeper look: RVA 0x3c6c2e5 is only a logging fragment (the `OnPurchaseComplete` log) of a larger delegate-driven function, with no direct callers, so there is nothing to call with "success". "Initiating purchase" (0x3c6c7c0) builds the web flow and its log line is inside it. Making the Purchase button a no-op (`xor eax,eax; ret` at its entry) would remove the white panel, but then the log line the launcher watcher credits from (`purchase_watch.rs`) never prints, so the helper would also have to tell the server the sale happened (e.g. a local HTTP call to the og server) and the server credit `Currency:MtxPurchased`. That is the clean design: helper hook skips the panel and POSTs the offer id; server credits and the next profile refresh shows the balance. Not built yet.

## Claude: purchase confirmation built (2026-10-06)

- `helper/src/lib.rs::install_purchase_skip` detours the client's "Initiating purchase" function (RVA 0x3c6c7c0; first bytes `40 55 53 56 57 41 54 41 55 41 56 41 57 48 8d ac 24 38 fc ff ff`, note the leading `40`) with a wrapper that returns 0 and adds the pack the store last showed (`LAST_PACK`, set when the pack title text is drawn) to `%APPDATA%\Retrora\vbucks-bought.json` (`{"total":N}`), which the server already credits into `Currency:MtxPurchased` on the next profile load. Result: no white web panel and no "cancelled"; the pack is credited. `RETRORA_PURCHASE_WEB=1` restores the old flow.
- Verified: Purchase -> no panel; helper log `purchase: added 4200 V-Bucks (no web panel)`; after a relaunch the balance read 10,400 (test purchases). Test money reset to 0 afterwards.
- Known limits: the balance updates on the next profile load (relaunch or re-enter the lobby), not instantly; there is no in-game "purchase complete" message yet; the pack is whichever the store last showed, so buying straight from the grid without opening a pack's detail credits the last-drawn pack (the grid draws all five titles, so it takes the last one, 13500 - needs the focused pack to be right).

## Claude: purchase page, leaderboard research (2026-10-06)

- **Purchase confirmation page**: the helper's purchase hook now opens `http://127.0.0.1:8455/retrora/purchase?pack=N` in the default browser (`rundll32 url.dll,FileProtocolHandler`). The page ("Purchase complete - N V-Bucks added", price shown as original, not charged) is served by the hand-written plain-HTTP content listener (`og.rs::serve_content_http`, which only knew `/eula`, `/purchase`, `/` and Roblox paths; the axum `Service::Content` router also has the route) and credits the pack through `gameplay::add_bought` (`vbucks-bought.json`). Verified with curl: pack=2800 -> page + total 2800; unknown pack -> "Nothing to buy". The helper falls back to writing the file itself if the browser cannot be opened.
- **Instant balance**: NOT solved. The header balance only refreshes when the client re-queries `common_core` (relaunch / lobby re-entry), which our skipped purchase never triggers. Options: find the client's profile-refresh call (string `QueryProfile`) and call it from the helper after the page opens; or push a profile-update notification over the notifications socket. Not done.
- **Leaderboards**: tab opens ("Unable to retrieve leaderboard"). The client calls `GET /fortnite/api/game/v2/leaderboards/cohort/{accountId}?playlist=pc_m0_p2` first (now routed, `og.rs::leaderboard_cohort`), then `/api/leaderboards/type/{typeId}/stat/{name}/window/{windowId}?ownertype=1` and `/api/stats/accountId/{id}/bulk/window/{windowId}`. The cohort reply `{"cohortAccounts":[id],"expiresAt":"9999-12-31T23:59:59.999Z"}` is still rejected ("Cohorts read failed ... Error=[Invalid or Expired Data]"); `cohortAccounts` and `expiresAt` are the only field names near it in the exe, so the shape (or the `expiresAt` format, or the account entries being objects) is still unknown. Next: disassemble the cohort JSON parse (xrefs on `cohortAccounts`).
- Process note: two of my test steps ran `Stop-Process` on `FortniteClient-Win64-Shipping`/`retrora-server` while Space Bunny's `run-ot.ps1` may have been running (it took the machine lock around the same time). If their run died, that was me. My steps now only stop processes started from this repo and wait for the lock.

## Claude: in-game Send Feedback now reaches the bot (2026-10-06)

- No pak/Blueprint patch needed. The Send button is native C++ (`UFortGameFeedbackBase`, module GameFeedback; "Must be logged in to create feedback using MCP") and it DOES send: `POST /fortnite/api/feedback/{Bug|Comment|Player}` to the Fortnite service (host :8444), `multipart/form-data` of ~390 KB. It had no handler, so the server's fallback answered 401 ("Your Retrora account name or password is incorrect") and the client logged `Failed to send feedback ... 401`; that is why nothing seemed to happen.
- Fields in the form: `feedbacktype, displayname, email, accountid, engineversion, platform, gamebackend, gamename, subgamename, subject, feedbackbody` (+ a screenshot and a log tail as files). `og.rs::game_feedback` parses it (`multipart_text_fields`), saves `{payload, fields}` to `<data>/feedback/<time>-<kind>.json`, and POSTs `{"player","category","message":"<subject>\n\n<body>","build":"<full build id from the User-Agent>"}` with `Authorization: Bearer $FEEDBACK_SECRET` to `$FEEDBACK_URL` (default `127.0.0.1:8470`, `/feedback` appended) over plain TCP. No `FEEDBACK_SECRET` set = saved locally only. Reply `200 {}` makes the client log `Sent feedback`.
- Verified in the game against a stand-in bot: received `{"build":"++Fortnite+Release-Cert-CL-3729133","category":"Bug","message":"TESTSUBJECT\n\ntestbody","player":"HitBoyXx23"}` with the bearer header.
- Not forwarded: screenshot/log files (kept out of the JSON by design; the multipart parts are skipped). To attach them, add a second route on the bot and send the file parts there.
- The server needs `FEEDBACK_SECRET` (and `FEEDBACK_URL` for a remote bot) in its environment. The launcher starts the server (`session.rs::apply_server_env`), so for local play pass them through there or set them machine-wide.

## Claude: official logo, Discord bot, shop option (2026-10-06)

- **Official logo**: the user's artwork (dark circle, purple ring, gradient R; matches `assets/retrora-logo.svg`) replaces the generated badge: `assets/logo-official-1024.png`, `logo.png` (256), `icon.ico`, `icon-64.rgba`, `badge-128.rgba` (the launcher's in-window logo and window icon). The web favicon (`web/favicon.svg`, `deploy/site`) was not touched.
- **Discord bot** (`discord-bots/retrora-bot/`: `bot.py`, `requirements.txt`, `.env.example`, `retrora-bot.service`, `README.md`): discord.py + aiohttp. Listens on `127.0.0.1:8470` for `POST /feedback` (Bearer `FEEDBACK_SECRET`), posts an embed (colour by category, build in the footer) to a private `#feedback` channel it creates (hidden from @everyone), `/uptime` (bot uptime plus TCP checks of `RETRORA_CHECKS`), leaves every guild except `GUILD_ID` (1556811292696641536) on start and on join, `GET /health`. Tested without Discord: cleaning, `human()`, auth 401/400/200 paths with a stub channel. NOT tested against real Discord (no token here) and NOT deployed: I have no VPS access; steps are in the README. The server forwards via `FEEDBACK_SECRET`/`FEEDBACK_URL` (see the feedback section above).
- **Item shop**: `Shop::All` was only the running season's items; it is now labelled "This season's items, always" and a new `Shop::EverySeasonAlways` ("Every season's items, always", json word `all_seasons`) shows every item of every season up to this one (`og.rs::storefronts_for`, `src/gameplay.rs`, `server/src/gameplay.rs`). Both suites green (server 309, launcher 466).
- **MSVCP120/MSVCR120 on 1.8.1**: could not reproduce here. 1.8.1 is a 64-bit client (`client_is_32_bit` is false for its Win64 folder), so it does not need the 2013 runtime; the message only appears when the launcher sees a 32-bit `FortniteClient*.exe` in that folder. The donor ordering fix from earlier (`session.rs::donor_for` prefers a build that holds `msvcp120.dll`, i.e. OT 0.6.5) covers the case where the files are needed.

## Claude: Discord bot installed on the VPS (2026-10-06)

- Host 169.58.174.96 (key `~/.ssh/retrora_vps`, as root). Bot in `/root/discord-bots/retrora-bot` (own venv; `/root/discord-bots/hitboyxx23.py`, the user's other bot, untouched). `/etc/systemd/system/retrora-bot.service` is enabled but NOT started: `.env` has an empty `DISCORD_TOKEN` and a random `FEEDBACK_SECRET` generated on the VPS (never printed). Start after adding the token (command given to the user).
- The live `retrora-og` service was not touched. It runs the Oct 4 build, which has no `/fortnite/api/feedback` route, so in-game feedback will not reach the bot until a new server build is deployed there with `FEEDBACK_SECRET` (the same value as the bot's `.env`) and `FEEDBACK_URL=127.0.0.1:8470` in its environment.
- (2026-10-06) Bot upgraded and redeployed to the VPS (`serverkit.py` + `bot.py`): `/setup` (9 roles, 6 categories, 20 channels in the double-struck font, rules/welcome posts, stats channels; idempotent), `/stats` (+10-minute loop), `/addbot` (invite link + `known_bots.json`; a bot cannot add or configure another bot, only a person can approve the invite), Bots/Member auto roles with `MEMBERS_INTENT=1`. Dry-run tested against a fake guild (creates 9/6/20 then nothing on a second run); not run against real Discord. Service still waits for the token.
- (2026-10-06) Bot: `/detectbots` (also in `/setup` and every 10 min): reads the server's bot integrations (no privileged intent; member list too with MEMBERS_INTENT=1), gives each other bot the Bots role, saves its ID in known_bots.json, posts a card once in bots-setup. Tested with a fake guild; deployed to the VPS; real-Discord untested.
- (2026-10-06) Bot v3 (VPS redeployed): `/setup` now asks for confirmation, then DELETES every channel/category and rebuilds (Important category holds rules/welcome/announcements/updates; Tickets; community; retrora; voice; bots; staff incl. ticket-logs and invite-log; stats). New `community.py`: built-in tickets (persistent buttons, transcripts), invite tracker (use-count diff; `/invites`), welcome/goodbye with inviter. Members intent defaults ON; if not enabled in the portal the bot logs it and starts without. Fake-guild tested (wipe removes defaults, rules under Important, invite attribution, other guilds refused); real Discord untested.

## Claude: hero trace, found the likely key (2026-10-06)

- `GetOrInitializeHero called with invalid player info` is raised in the pawn function RVA 0x4233f0 (chunk 0x423735; max-health warning is 0x5ab285). It builds the player's **unique net id** (`0x82fa70`: from `pawn+0x3f0` = PlayerState -> `GetUniqueId`, else from `pawn+0x3a8`), then calls `0x62c150(world, id)`; that reads `world+0x140` (the **GameState**) and jumps to `0x57ab70(GameState, id)`, a lookup of the **registered player info** by unique net id. If it returns null (`rbp == 0`) the warning fires (`call [r12+0x1668]` with null args follows).
- So the hero fails because the PlayerState's `UniqueId` (PlayerState handle 26, `FUniqueNetIdRepl`) is never sent. Added `gameserver.rs::unique_net_id` and `RETRORA_GS_UID` (1 = flags u8 + type-hash u8 + FString, 2 = flags + FString, 3 = FString only, 0 = off, the default) to send it in the PlayerState bunch. NOT yet tested in a match: the run failed because UDP 7777 was held by `retrora-server.exe gameserver 7777` + `og` from `target\release` (started 02:11, not mine; presumably the user's launcher). Next: with 7777 free, run `$env:RETRORA_GS_UID="1"; phases26.ps1` (then 2, 3) and read `invalid hero` / `max health` / `LogRep Error` counts. A wrong format shows as a `LogRep`/overflow error right after join.
- If the id is accepted but the info is still missing, the GameState registers players from its own list (look at what fills the map consulted by `0x57ab70`, probably added when the PlayerState's `bHasFinishedLoading`/`UniqueId` arrive, on `OnRep_PlayerArray`).

## Claude: /setup removed, found the delete-wipe's interaction bug (2026-10-06)

- User's server is fully set up now, so `/setup` (and its destructive `wipe_and_build`, which deleted every channel then rebuilt) is removed from `discord-bots/retrora-bot/bot.py`. The non-destructive `build_server`/`update_stats`/`setup_bots` helpers are kept (currently uncalled by any command) in case a future "heal missing channels" command is wanted.
- While reviewing the VPS journal from the earlier real-Discord `/setup` test: confirmed the exact bug AGENTS.md flagged ("the interaction after the command channel is deleted") - `wipe_and_build` deletes the channel the `/setup` command was run in along with everything else, so the confirmation view's final `interaction.followup.send(summary)` hit `400 Unknown Channel` (error 10003). Moot now that the command is gone, but if a rebuild command returns, the summary needs to be posted to a channel that survives the wipe (e.g. DM the admin, or post into the newly created staff channel instead of following up on the original interaction).
- Also confirmed from the same journal: the bot's earlier `403 Forbidden (Missing Access)` crashes on command sync (repeated restarts ~08:29-08:30) were just it not being in the guild yet; once invited (08:30:47 on), sync has been clean. Service is live and connected as of this session.

## Claude: trimmed bot commands, named service checks, /website (2026-10-06)

- `discord-bots/retrora-bot/bot.py`: removed `/addbot` and `/detectbots` (server is already set up; user asked to drop them) along with their now-dead support code (`detect_bots`, `setup_bots`, `bots_setup_channel`, `build_server`, `KNOWN_BOTS`/`SEEN_BOTS`/`LEVELS`). The automatic "give a joining bot the Bots role" behaviour in `on_member_join` stayed, just reads the bots-setup channel via `community.channel_like` now instead of the removed method.
- `/uptime` renamed to `/serveruptime`: still shows bot uptime, but each checked `host:port` now gets a friendly label (`SERVICE_NAMES`, from `server/src/og.rs::Service::port` / `src/host_patch.rs`: Account 8443, Fortnite 8444, Eula 8445, Lightswitch 8446, Friends 8447, Persona 8448, Catalog 8449, Fulfillment 8450, Analytics 8451, Entitlement 8452, Notifications/Chat 8453, Content 8454, Purchase 8455, Voice 8456, Admin panel 8480) and the default `RETRORA_CHECKS` now covers all of them instead of just 8443/8444; checks run concurrently (`asyncio.gather`) so a few down ports don't serialize the command.
- New `/website` replies with `WEBSITE_URL` (default `https://retrora.org`).
- Server stats (`stats_loop`) auto-refresh interval dropped from 10 to 5 minutes per request; `/stats` still force-refreshes on demand.
- `serverkit.py`'s `ROLES`/`CATEGORIES`/`RULES`/`WELCOME`/`invite_url` are now unused by `bot.py` (only `build_server`/`addbot` called them) but left in place as the documented server layout/reference; nothing else in the package calls them.
- Deployed to the VPS, syntax-checked with the venv's `python -m py_compile` before restart, `systemctl try-restart retrora-bot`: active, logged in, connected to gateway, no errors since.

## Claude: /serveruptime reworked, /stats removed, mod/info commands added (2026-10-06)

- `discord-bots/retrora-bot/bot.py`: `/serveruptime` now shows named lines - "Europe" (the game server, 127.0.0.1:8444) and "Account" (127.0.0.1:8443) by default via `RETRORA_CHECKS="Name:host:port,..."` (`parse_checks`) - formatted as "? **Name** server up (1m)" / "? ... down (...)", no raw host:port shown. A new 1-minute `monitor_loop` task keeps a `self.service_status` cache (name -> (up, since-timestamp)) so the command answers instantly instead of opening a live TCP connection per invocation.
- Hit a real bug deploying this: naming the cache `self.status` crashes at `__init__` with `TypeError: status must derive from Status.` - `discord.Client` already has a `status` property (presence/online-idle-dnd) with a setter that rejects anything that isn't a `discord.Status`. Renamed to `self.service_status`. Worth remembering for any future per-instance state on a `discord.Client` subclass: avoid `status`, `user`, `guilds`, `latency` etc. - anything already a Client property.
- `/stats` command removed per request (the stats voice channels already auto-refresh, now every 5 minutes); there is no manual-refresh command anymore.
- Added `/serverinfo` (public, same numbers `/stats` used to force-refresh, as an embed on demand), `/mute` and `/unmute` (staff - `community.is_staff`, not Discord's own `administrator` permission bit, so Moderators can use them too; the `Muted` role already existed in `serverkit.ROLES` but nothing granted it before this), and `/announce` (administrators, posts an embed to `#announcements`, optional `@everyone`).
- Deployed and restarted; confirmed active and connected after fixing the `status` collision.

## Claude: fixed stale RETRORA_CHECKS, added down/up announcements (2026-10-06)

- The "/serveruptime shows 127.0.0.1 instead of Europe/Account" bug was the VPS's own `.env`: it still had the old unnamed `RETRORA_CHECKS=127.0.0.1:8443,127.0.0.1:8444` from before the rename, which overrode the new named default. Fixed on the VPS to `Europe:127.0.0.1:8444,Account:127.0.0.1:8443`. `/serveruptime` also now ends with "_More servers coming soon._".
- `monitor_loop` (the existing 1-minute background check behind `/serveruptime`) now posts to `#announcements` the moment a watched server flips up or down - "? **Account** server is **down** (was up for 3h 12m)." / "? ... is back **up** (was down for 45s)." - but stays quiet on the very first check after the bot starts (no `prev` state yet), so a restart doesn't spam a false "back up" for every service.

## Claude: hero test run, correction (2026-10-06)

- Ran `RETRORA_GS_UID` 1, 2, 3 in a full 1.8.1 match (logs: scratchpad `hero-uid{1,2,3}.log`). **My earlier reading was wrong**: the 7 `GetOrInitializeHero called with invalid player info` warnings are all at client start and in the front end (t+0 and the front-end controller), not in the match. In the match the client logs `GetOrInitializeHero called with valid player info`, `InitializeAbilitySystemActor initialized with valid zone state for HitBoyXx23` and `ApplyHeroEffectsAndAbilities succeeded` for all three variants. The hero/ability system is therefore already being built in the match; counting "invalid" lines over the whole log says nothing.
- All three variants add `LogRep:Error: ReadFieldHeaderAndPayload: Error reading RepIndex. Object: FortPlayerStateZone_0` (the 2026-10-05 match test had none), so **the UniqueId bytes break the PlayerState bunch**. Keep `RETRORA_GS_UID` off (default 0) until the layout is right; it has no visible benefit.
- Still logged once per match: `ApplyHeroEffectsAndAbilities failed to set max health properly!` (RVA 0x5ab285 is a cold chunk next to a lazy `FindProperty("MaxHealth")`; the check that fails sits earlier in its parent, not yet found).
- Player-info mechanics (disassembly): GameState+0x638 is a TArray of player-info objects (+0x38 = unique net id, +0x50 name, +0xa0 profile); `0x57ab70` finds, `0x589c20` finds-or-creates; the pawn/controller init `0x84af60` creates one ("Initialized MCP profile for Athena_PlayerController_C_0"). Not replicated (no such handle in the GameState layout), so the client builds it itself.
- Next: check whether a pickaxe swing now sends an RPC, then the max-health check and health attributes.

## Claude: V-Bucks prices/page were a stale install, not a code bug (2026-10-06)

- Symptom: store showed `-$0.01` and the purchase page never opened. Cause: the installed helper (`...\Win64\xinput1_3.dll`, 02:12) was an older build with no text fix or purchase hook (its log has no "text fix installed" line), and `target\release` (launcher + server, Oct 5 14:21) predated the purchase route. Rebuilt `cargo build --release --workspace`; the launcher's `install_helper` copies `target\release\xinput1_3.dll` over the stale one on Play (it also needs the new release launcher). Verified in a real 1.8.1 client: prices `$9.99/$24.99/$34.99/$59.99/$99.99`, detail screen `$9.99`, Purchase opens `/retrora/purchase` and credits the pack (`vbucks-bought.json` total 1000; reset to 0 after the test).
- Still open: the header balance does not update until the client re-queries `common_core` (see "Instant balance" above).
- Match test with `RETRORA_GS_UID` unset: no `LogRep` errors. Clicks after landing send no RPC at all (only ServerEmote/ServerAttemptAircraftJump seen), so harvesting needs the pickaxe to exist in the inventory/quickbar and its ability granted on the ASC first.

## Claude: instant V-Bucks + in-game confirmation (2026-10-06)

- Purchase now: (1) the helper credits the pack over `GET /retrora/purchase?pack=N&api=1` on the content server (file fallback), (2) calls `ClientForceProfileQuery_Implementation` on the front-end controller (vtable slot 0xe38; the exec thunk at 0xaecb40 is `jmp [vtable+0xe38]`; the controller is captured by a detour on 0x84af60, "Initialized MCP profile for ...") so the client re-queries its profiles and the header balance changes at once (verified: 0 -> 1,000 with no relaunch), (3) opens the confirmation (`...&credited=1`, which does not credit again, closes itself after 6 s) as a chromeless Edge app window (`msedge --app=`, spawned directly: `cmd /C start` ate everything after `&`, which credited twice), default browser as the fallback.
- `purchase_page_html` now takes the query string (`api=1`, `credited=1`).
- Not done: a window INSIDE the game's own render (the store's WebPurchase panel has no page); the popup is a separate small window over the game.

## Claude: region lock, popup placement, page no longer credits on load (2026-10-06)

- **Region**: the client QoS-pings Epic's NA/EU/OCE servers, all unreachable (9999), so Auto fell back to the first region, `NA`. Helper `install_region_bias` (code cave at RVA 0x3bcd2a1 in the ping-complete loop of `UQosRegionManager`, region id FString at `[rbx-8]`, adjusted ping at `[rbx+0x24]`) gives a region named `EU` a ping of 5, so Auto now sends `bucketId=...:EU:...` (verified in a match). `RETRORA_NO_REGION_BIAS=1` turns it off.
- Server `og.rs::matchmaking_ticket` refuses any other region (`RETRORA_REGIONS`, default `EU`) with 403 `errors.com.epicgames.fortnite.matchmaking.region_unavailable`; the client shows its own "A PROBLEM OCCURRED / You cannot play this game mode at this time." dialog (503 was retried silently with a 10 s lockout, hence 403). Tested by serving `RETRORA_REGIONS=XX`: EU refused -> dialog. Choosing NA by hand in Settings was not driven through the UI (only the server side and Auto were).
- The text of that dialog is not routed through the helper's FText hooks, so it cannot be reworded there.
- **Purchase popup**: now centred on the game window (`centred_on_game`, EnumWindows) instead of a fixed spot. It is still an Edge app window, not drawn by the game; an in-game dialog needs the client's message-dialog function (not found yet: the "A PROBLEM OCCURRED" dialog is the generic one the matchmaking error path raises).
- `purchase_page_html` credits ONLY on `api=1`. A page that credited on load added the pack again whenever Edge restored/reloaded it (three stray credits). The stored profile keeps those test credits (`apply_bought` only ever adds), so the test account holds extra V-Bucks beyond `vbucks-bought.json`.

## Claude: roblox.md, VPS deploy attempt stopped (2026-10-06)

- Added `roblox.md` (repo root): how Roblox should work (what exists, how a legacy client reaches us, phases 0-5, open questions). It separates KNOWN from TO FIND OUT; phase 0 is "record the real requests per build", no protocol is guessed.
- VPS deploy of the new server build was started and then **stopped by the permission check** (production deploy). State on 169.58.174.96: `/opt/retrora-server/source` now holds today's source (tar of Cargo.*, server, src, helper, assets, web, deploy); a copy of the old source tree is at `/opt/retrora-server/source.bak-oct6` (1.7 GB, includes its `target`, delete when no longer wanted); a `cargo build --release -p retrora-server` was started there and failed on the missing `data/*.json` that `gameserver.rs`/`og.rs` `include_str!` (copy `data/{banners,cosmetics,cosmetics-by-season,present-by-season,skin-parts}-*.json` and `data/news/`). NOTHING was installed into `/opt/retrora-server/bin`, no unit was changed, `retrora-og` was not restarted (still the Oct 4 build). To finish: send those data files, build, back up `bin/retrora-server`, swap, add `FEEDBACK_SECRET` (same as the bot's `.env`) and `FEEDBACK_URL=127.0.0.1:8470` in a drop-in, restart, check `/health`.

## Claude: health on the PlayerState does not drive the HUD (2026-10-06)

- Sent PlayerState CurrentHealth/MaxHealth/CurrentShield/MaxShield (handles 203-206, floats) as 100/100/0/100 and as 77/120/30/50: the HUD rows stayed `0|0` (shield), `1|0` (health, full green bar), `0|0` (the third). So the bars read the pawn's AbilitySystem attribute sets, not these. The props are now off by default (`RETRORA_GS_PS_HP=1`).
- V-Bucks state check: `vbucks-bought.json` total went to 3000 at 06:41 without any purchase from my test runs (candidates: the launcher's Buy button, or an old Edge window); stored wallets (`mcp_profiles` common_core/athena/profile0) were 3000 with `retrora_bought` 3000, consistent with that file. Backup before I zeroed the stored quantity: scratchpad `retrora.db.before-vbucks-reset` (the file total still re-adds 3000 on the next profile query).

## Claude: Item Shop purchases broke because of the V-Bucks hook (2026-10-06)

- Cause: the "Initiating purchase" function (0x3c6c7c0) starts EVERY purchase, V-Bucks packs and Item Shop items alike. `initiate_purchase_wrapper` skipped all of them and credited the last pack title (`LAST_PACK`, usually 1000), so pressing Purchase on a cosmetic added 1,000 V-Bucks and bought nothing (this also produced the unexplained V-Bucks credits in earlier tests).
- Fix (helper): the wrapper reads the offer id (third argument -> `*arg` -> +0x10 object, `FString` at +0xf0) and only handles `...vbucks-N` offers (pack N comes from the id now, not from `LAST_PACK`); every other offer calls the original through the trampoline (`REAL_INITIATE`, eight arguments forwarded because the original reads stack arguments). `RETRORA_TRACE_PURCHASE=1` dumps the arguments and reachable strings.
- Verified in 1.8.1: Reaper (800) bought through the game's own `PurchaseCatalogEntry` (`gained 1 x AthenaPickaxe:HalloweenScythe`, balance 6,000 -> 5,200, then "ALREADY OWNED"); pack `offer-vbucks-1000` -> +1,000 and the profile refresh.
- State cleanup: my tests had inflated the wallet (file total 6,000). Reset `vbucks-bought.json` to 0 and the stored `Currency:MtxPurchased` quantity / `retrora_bought` to 0 in common_core, athena, profile0 (backups: scratchpad `retrora.db.before-vbucks-reset`, `...reset2`). The Reaper bought in the test stays in the Locker.

## Claude: News showed every card twice (2026-10-06)

- The News popup prints the text of the matching `platform_messages` entry and then of the matching `region_messages` entry (the general `message` alone shows nothing). Both carried the same text; while the Auto region was `NA` (no entry matched) only the platform copy showed, but since Auto now sends `EU` (region patch) the `EU` entry matched too and every card appeared twice. `og.rs` content page: `region_messages` is now empty, the text is carried by the platform entry. Verified: one copy of the three cards.

## Claude: purchase loading screen gone, confirmation card inside the game (2026-10-06)

- The full "Solo / Battle Royale / LOADING" screen after Purchase came from my instant balance refresh: `ClientForceProfileQuery_Implementation` makes the client show `LogFortLoadingScreen: Loading profile content` for ~2 s. The helper now answers "no" to the client's `ShouldShowLoadingScreen` (RVA 0x609670, `install_loading_suppress`) for 6 s after a forced refresh (`NO_LOADING_SCREEN_UNTIL`); the trace-net wrapper honours it too. Verified: no loading screen while buying a pack.
- Confirmation: `show_card_in_game` in `helper/src/lib.rs` creates a borderless popup window (class `RetroraPurchaseCard`, WS_POPUP, TOPMOST|TOOLWINDOW|NOACTIVATE, owned by the game's window) in the middle of the game picture and draws "PURCHASE COMPLETE / N V-Bucks added to your account" with GDI (Impact + Segoe UI Semibold, navy panel, yellow border); closes after 5 s or on click. A WS_CHILD window did not show (hidden behind the swap chain). It is a window of the game process drawn over the game, not part of the game's own UMG UI; the Edge app window remains only as the fallback.
- Cleanup: tests had pushed the wallet to 10,400; reset again (file total 0, stored quantity and `retrora_bought` 0 in common_core/athena/profile0).

## Claude: shop cards with a llama picture (2026-10-06)

- Bolt-On and Pickaxe of Destiny cards showed a llama: `og.rs::display_asset` pointed them at `DA_BoltOnPickaxe` / `DA_HappyPickAxe`, which are llama-themed catalogue assets in the 1.8.1 pak. The two mappings were removed (those items now carry no `displayAssetPath`, like every other item without a Featured asset). NOT verified in the client: they were not on the day's shelf (Flamingo, Skull Trooper, Ghoul Trooper, Reaper, Prismatic, Voyager showed correct art). If a card still shows a placeholder, find the item's own icon asset path and map it.

## Claude: purchase card, checked through the launcher path (2026-10-06)

- Ran the real launcher launch path (`launch::tests::launch_and_report_the_login`, `RETRORA_TEST_BUILD=1.8.1`) with the test driver clicking Purchase: helper log "purchase: offer offer-vbucks-1000 ... 1000 V-Bucks credited (server), profile refresh asked, confirmation shown in the game". Screen captures of the desktop (not PrintWindow, which does not capture a separate popup) showed the "PURCHASE COMPLETE" card over the store in the direct run. The helper now also logs `purchase card: window ... visible: ...` so a machine where it does not appear can be diagnosed from `retrora-helper.log`.
- If the user still sees nothing: they are on an older helper (the launcher copies `target\release\xinput1_3.dll` into the build on Play, so the NEW `retrora.exe` must be the one started) or the card is hidden by a true exclusive-fullscreen mode (their GameUserSettings has FullscreenMode=1, windowed fullscreen, where it showed).

## Claude: 1.8.1 launched from the launcher got 401 at login (2026-10-06)

- The launcher passes the saved in-game login (`hitboyxx23@retrora.local`, an 8-character password); the local account `HitBoyXx23` had a different password (the one the test runs in AGENTS.md use), so the client logged `invalid_account_credentials` and showed its manual login screen. The user gave the real password; `retrora-server set-password HitBoyXx23` (data dir `%APPDATA%\Retrora`) now matches the launcher. Verified with a password grant: new password 200, `Admin!2026` refused.
- Consequence for tests: the `RETRORA_TEST_PASSWORD="Admin!2026"` commands in AGENTS.md no longer log in; set `RETRORA_TEST_PASSWORD` to the account's current password (the scratch runner now reads that variable). Not written here on purpose.

## Claude: purchase confirmation as a real web view over the game (2026-10-06)

- What the original does: Purchase opens `UPurchaseFlow`'s own chromeless web window (SWindow "Epic_HideTitleBar" + SWebBrowser, URL = `[EpicPurchaseFlow]` base from the hotfix + `?namespace=&offers=&analyticsSessionId=`, JS bridge `UPurchaseFlowJSBridge::Receipt/RequestClose`) over the game. In this client the flow never starts for our server: after `Initiating purchase ... EpicPurchasingService` only the `WebPurchase_C` panel (black, spinner) appears and no request for the page is made, even with `RETRORA_PURCHASE_WEB=1`; the cause (probably the Epic-launcher display / SSO path) is not found. The server side is ready if it is ever fixed: `/purchase?...offers=offer-vbucks-N` serves `purchase_flow_page_html` (credits, shows the confirmation, probes `window.ue` and reports to `/retrora/jslog` -> `[purchase-js]` lines).
- What is shipped instead (helper `show_web_card`): a borderless popup owned by the game window, centred on it, hosting the system web control (MSHTML through `atl.dll` `AtlAxWin`, no files to ship) that opens `http://127.0.0.1:8455/retrora/purchase?pack=N&credited=1` (the page now sets `X-UA-Compatible: IE=edge` and avoids CSS grid). Verified on screen: the "Purchase complete" HTML page is drawn over the store, and closes after 7 s. If the web control cannot be created the thread falls back to the drawn card (`show_card_in_game`), then to the Edge app window.
- Stale servers: the launcher reuses a server that is already listening, so the user's `retrora-server.exe` from 08:21 kept serving old code all day; stopped (user agreed) so the next Play starts the current one.
- Wallet reset to 0 again after the tests.

## Claude: region finding, web view without fallbacks, stale servers (2026-10-06)

- **Region (1.8.1)**: the Settings -> Game -> Matchmaking Region option does NOT reach the game's region code. Traced (`RETRORA_TRACE_REGION=1`, hooks on `UQosRegionManager::SetSelectedRegion` 0x3bd2f90 / `ForceSelectRegion` 0x3bcf4c0 / the bucket builder 0x723e90): clicking it changes only the widget; no region call fires, nothing is saved in `ClientSettings.Sav`. The bucket (`%u:%d:%s:%d`) takes its region from the manager's `SelectedRegionId`, which is set at login (`SetSelectedRegion(saved RegionId)`, default NA; an unreachable region is replaced by the best reachable one). Every region pings 9999 (Epic's old QoS servers), so the helper's region patch gives `EU` a ping of 5 and Europe is what the game uses, whatever the dropdown shows. A manually chosen North America therefore cannot reach the server; the server still refuses any other region (now **400**, the client shows "Failed to contact Game Services" and does NOT retry; 403 made the client re-login, reselect Europe by itself and play).
- **Dropdown cannot be honoured without finding what it writes**; not found. Open item.
- **Purchase web view, no fallback**: `helper/src/lib.rs` builds the web control (MSHTML via `atl.dll` `AtlAxWin`) once at start-up on its own UI thread (`web_view_thread`), hidden; a purchase posts `WM_SHOW_PURCHASE` to the popup, which centres it on the game window, `Navigate2`s `/retrora/purchase?pack=N&credited=1`, shows it for 7 s. Removed: the drawn card and the Edge window. The page no longer calls `window.close()` (it made the control answer ERROR_BUSY to the next `Navigate2`). Verified: six consecutive purchases (1000, 2800, 4200, 7500, 1000) each showed the page with the right amount over the store; start-up logs `purchase web view: ready ...` or `NOT available (<why>)`.
- **Stale servers**: `session.rs::ensure_services` now stops `retrora-server.exe` processes of the launcher's own exe that started before the exe was last written, then starts the current one (`stop_stale_servers`, PowerShell + taskkill, Windows only).
- **I damaged the user's local game settings while testing**: I edited `RegionId` in `%LOCALAPPDATA%\FortniteGame\Saved\Cloud\...\ClientSettings.Sav` (same length) and the client then wrote a fresh minimal file, so saved key bindings/sensitivity reset to defaults. Values seen before: mouse sensitivity 0.28, controller X/Y 0.44, ADS/scope 1.00, language English, auto-equip on, toggle options off.

## Claude: purchase page covers the whole game window (2026-10-06)

- The user still read the centred 760x480 web popup as "the overlay". The web view now takes the game window's whole rectangle (`WM_SHOW_PURCHASE` sizes the popup to `GAME_RECT`), like the original payment area: a full-window "RETRORA - STORE" page with the "Purchase complete" panel; closes after 9 s, on Esc, or on a left click inside it (timer 3 polls `GetAsyncKeyState`). Verified on a desktop capture: the store disappears behind the page, then reappears. The older drawn card and Edge popup no longer exist in the helper, so anyone still seeing a small card is running an old `xinput1_3.dll` (the launcher copies `target\release\xinput1_3.dll` on Play).

## Claude: why the game's own payment web window never opens (2026-10-06)

- Traced with `RETRORA_TRACE_FLOW=1` (helper, hooks the PurchaseFlow module) and `RETRORA_PURCHASE_WEB=1` (original purchase code runs): at start-up the PurchaseFlow factory is initialised (`0x3bc63e0`, config `[EpicPurchaseFlow]` from the hotfix is read fine), but pressing Purchase never calls the flow start (`0x3bc66f0`), never builds the URL (`0x3bc239d`, "Purchase Flow final Url") and never makes a request to our servers. `FMcpCatalogHelper` (0x3c6c7c0) logs "Initiating purchase ...", pushes the `WebPurchase_C` panel and calls `IOnlinePurchase::Checkout` (OnlinePurchaseMcp, fn 0x3adeed4, which can fail with `ErrorTransactionInProgress` / `ErrorPurchaseNotAllowed` / `ErrorNoUIHandler`, none logged); the checkout then waits on the UI (panel = spinner) that in the original is completed by the Epic launcher overlay (`RegisterForEpicPurchasingDisplay` / `OnEpicPurchasingWidgetDisplay`). So the game's web window cannot be started from our side without driving that UI path; Retrora shows its own web view instead (user chose "confirmation page only", full window).
- The 1.8.1 build in the library (`%LOCALAPPDATA%\Retrora\builds\Build 1.8.1\...\Win64`) has the current helper (same hash as `target\release\xinput1_3.dll`); the launcher copies it again on Play whenever it differs. A user who still sees a small drawn card is running a helper older than 15:00 on 2026-10-06 (the card code no longer exists).

## Claude: simple black confirmation after the game's own payment panel (2026-10-06)

- Purchase on a pack now runs the game's own purchase code (the payment panel with its loading, a white page then the dotted spinner on black), Retrora credits the pack and refreshes the balance at once, and 2.5 s later the web view (full game window, pure black, white text: "Purchase complete / N V-Bucks added to your account / price, order, total") is shown for ~5 s, then closes and sends Esc to the game so its payment panel is dismissed and the store comes back (`close_web_view`, `keybd_event(VK_ESCAPE)`). Esc also closes it early. The page (`og.rs::purchase_receipt_html`) has no loading screen of its own any more; the web view is shown only after the control reports the page loaded (no white flash). Verified on desktop captures.

## Launcher hides in the system tray while a game runs (Claude)
- New `src/tray.rs`; `poll_launch` in `src/main.rs` calls `tray::hide_for_game(pids)` after a launch. Window is hidden with Win32 `ShowWindow`
  (hidden eframe windows get no frames); tray icon menu "Show Retrora"/"Quit Retrora"; left click or all games exiting restores it.
- Settings > Launcher: "Hide in the tray" / "Stay open" (marker file `<data_dir>/tray-off`).
- `Cargo.toml` (shared) changed: `windows` features extended, `tray-icon = "0.21"` added under cfg(windows). Space Bunny: please keep it.
- Verified with a real 1.8.1 launch: window hidden while game ran, restored when the game was killed.

## Walk while dancing (Claude) - UNVERIFIED in a real client
- `gameserver.rs`: `Conn::emote_bunch` (shared by ServerEmote and the restart), new `Conn.emote` state. When the pawn moves >40 units from where the
  emote began, the montage is re-sent once (play bits flipped); log line `[match] emote restarted while moving`.
- Hypothesis: the client drops the emote montage on movement. If the dance still stops, check the client log and whether the cancel is client-side.

## Correction: Season 1 emotes must end when walking (Claude)
The "restart the emote while moving" idea above was wrong for Season 1 (you cannot walk and emote). `emote_bunch(montage, stop)` now sends
IsStopped=true once the pawn moves >40 units (`[match] emote stopped by movement`). Still unverified in a real client.

## In-game settings now persist (Claude)
- Cause: `PUT .../cloudstorage/user/{id}/ClientSettings.Sav` was answered 204 and discarded (`save_settings`), and the user listing was always `[]`.
- Fix (`og.rs`): files are stored at `<data>/cloud/<account>/<file>`; `GET cloudstorage/user/{id}` lists them with hashes, `GET/PUT .../{id}/{file}` read and write them
  (names restricted to `[A-Za-z0-9._-]`, 8 MB limit). Verified with curl against a local server (put 204, listing, get 200).
- Takes effect once the launcher starts the new server build; the client's first save after that is the one that is kept.

## UniqueId variants 4-6 and the region in saved settings (Claude, 2026-10-06)
- `RETRORA_GS_UID` 4/5/6 = flags 0 + type string ("epic"/"MCP"/"NULL") + id string. In a real match ALL still break the PlayerState bunch
  (`FBitReader::SetOverflowed`, `Error reading RepIndex`, then an access violation crash). A first run of 6 looked clean only because that run never
  reached the match (matchmaking refused NA). Default stays 0. "valid player info" appears in the lobby without any UniqueId, so it is not evidence.
- Open: the PlayerState UniqueId layout still unknown; need the client's `FUniqueNetIdRepl::NetSerialize` read from the exe.
- `og.rs::with_region_eu`: `ClientSettings.Sav` is served with `SelectedRegionId` rewritten to `EU` (it was `None`, shown as North America). Unit-tested.
- The `hero.ps1` test sets `RETRORA_TRACE_NET=1`, which skips the helper's region bias, so the first matchmaking click goes to NA and is refused;
  set `RETRORA_REGIONS=EU,NA` for those tests.

## PlayerState UniqueId format found (Claude, 2026-10-06)
- Read from the client: `TCppStructOps<FUniqueNetIdRepl>` vtable (found via the ops factory at 0x25731a0, vtable 0x4973c40) slot 11 -> 0x253cfb0 -> 0x22b7310 -> `operator<<` at **0x22a3f00**:
  `int32 Size; if (Size > 0) FString contents` (loading), then 0x22c3e40 builds the id from the string. Earlier variants 1-10 guessed the 4.17+ encoding-flags form and desynced.
- `RETRORA_GS_UID` default is now **11** (size = id length, then the FString). Real match: no LogRep/overflow errors, and the client logs `GetOrInitializeHero called with valid player info`
  inside the match. Still: HUD health `1|0`, `TeamMembers of length 0`, `Unable to create mini-map indicator` -> next is the pawn's attribute sets / team (PlayerTeam) data.
- Also in this session: `og.rs` region logic (`saved_region_choice`, `stored_region_choice`, `with_region_eu` only maps None->EU, refusal at `matchmaking_ticket` from the saved region). Unit-tested; the in-game dropdown write is NOT yet verified (plan step 1).

## Health works: PlayerState sub-objects replicated (Claude, 2026-10-06)
- `helper/src/lib.rs::dump_classes` (`RETRORA_DUMP_CLASSES=1`, runs 60 s after load, also under `RETRORA_TRACE_NET=1`): reads UClass property chains straight from the client's memory
  (name table -> FName index -> UClass found by a heap scan for an object whose class is `Class`; UField chain at +0x38 / Next +0x28; UProperty: ArrayDim/ElementSize @+0x30, flags @+0x38,
  RepIndex u16 @+0x40, Offset_Internal @+0x44) and then logs `INSTANCE` lines (name, class, outer). Results are in `retrora-helper.log` (`CLASS ...`, `INSTANCE ...`) and `scratchpad/class-dump2.log`.
- Findings: the match HUD health comes from the **PlayerState's default sub-objects**: `AbilitySystemComponent` (FortAbilitySystemComponent) and `HealthSet` (FortRegenHealthSet) with outer `FortPlayerStateZone`
  (plus identical ones on `FortPlayerAttributesProxyActor` / `FortUIProxyActor`). FortHealthSet replicated attributes by RepIndex: Health 0, MaxHealth 1, CurrentShield 2, Shield 3, DamageResistance 4 ...
  (each an FGameplayAttributeData = BaseValue + CurrentValue floats). The client's RepLayout gives every attribute **six handles**: BaseValue 6i+1, CurrentValue 6i+2.
  ASC props (RepIndex): SpawnedAttributes 3, ActivatableAbilities 6 (fast array), RepAnimMontageInfo 7, OwnerActor 8, AvatarActor 9, ActiveGameplayEffects 10, ... (FortASC adds LandingMontagePair 16).
  FortPlayerPawnAthena has its own RepAnimMontageInfo 54, MinimalReplicationGameplayCues 55 ... ; PlayerState: PlayerTeam 53, CurrentHealth 129..., TeamIndex 136, KillScore 138.
- `gameserver.rs::subobject_bunch` (export (guid, outer actor guid, name) + content block `bHasRepLayout, bIsActor=0, guid, bStablyNamed=1, payload`) sends `HealthSet` (guid 101, outer 6) after the PlayerState bunch with Health 100/100, MaxHealth 100/100, CurrentShield 0/0, Shield 100/100
  (`RETRORA_GS_NO_HP=1` off, `RETRORA_GS_HEALTHSET=a,b,c,d` values). Real match: HUD shows 100|100 health and 0|100 shield, no LogRep errors. 
- Still open: ASC itself (abilities: jump / pickaxe swing / right-click), `TeamMembers of length 0`, mini-map indicator, harvesting, damage, storm.

## Jump test (Claude, 2026-10-06)
- After landing, Space (2 x 1 s) and W: the server saw no `pawn rose` (new log in `gameserver.rs` pawn-position update), so jump does not work. Not yet explained: candidates are the missing
  ASC / its `ActivatableAbilities` fast array (a jump or stamina ability) or movement flags. Next: send the PlayerState `AbilitySystemComponent` sub-object (handles from the client's RepLayout dump
  in `retrora-helper.log` once it is received) and look at what the client says. The pak has no obvious `GA_Athena_*` jump ability (searched `Abilit` in pakchunk0 + s1-s4).
- (Claude) purchase confirmation web view now closes after 2.5 s (was 5 s): helper timer 1 in `helper/src/lib.rs`.

## ASC sub-object experiment (Claude, 2026-10-06) - opt-in, crashes the match
- `RETRORA_GS_ASC=1` sends the PlayerState `AbilitySystemComponent` (guid 103, outer 6). With no props it is accepted (and makes the client dump its RepLayout).
  Client layout (handle: prop): 1 bReplicates, 2 bIsActive, 3 SimulatedTasks[], 4 SpawnedAttributes[] (element handle j+1), 5 ClientDebugStrings, 6 ServerDebugStrings,
  7-15 RepAnimMontageInfo, 16 OwnerActor, 17 AvatarActor, 18 BlockedAbilityBindings, 19 MinimalReplicationTags, 20-24 LandingMontagePair. ActivatableAbilities / ActiveGameplayEffects / cues are custom-delta (not in the layout).
- With props {1,2 true; 4=[HealthSet guid 101]; 16=PlayerState guid 6; 17=pawn guid 8} the match crashes ~1 s after the HUD builds (`EXCEPTION_ACCESS_VIOLATION reading address 0x1fc`, right after
  `SimpleSquadSlotButton_C` / `FortHero` item cards), twice in a row. Without it no crash. Suspects: AvatarActor=pawn guid 8 (pawn not open yet when the PlayerState bunch is handled), or the HUD now
  walking the (empty) team / squad data that `TeamMembers of length 0` complains about. Next: try without OwnerActor/AvatarActor, then send the ASC after the pawn channel opens; and give the team data (PlayerTeam / TeamMembers).
- Jump still does not work with or without it (no `pawn rose` in the server log).
- ASC bisect (`RETRORA_GS_ASC_PROPS`): the crash is **SpawnedAttributes (handle 4)**; `1,2,16` and `1,2,16,17` (bReplicates, bIsActive, OwnerActor, AvatarActor) do NOT crash, but jump still does nothing on the ground
  (`pawn rose` log now only counts z < 3000). So jump is not gated by those four properties. Remaining ideas: ActivatableAbilities (custom-delta fast array, field index in the ASC net cache) and giving it ability specs; the team data.

## Abilities granted (Claude, 2026-10-06) - opt-in `RETRORA_GS_ASC=1`
- ASC net cache (helper dump, `AbilitySystem` added to the wanted list): AbilitySystemComponent fields 0-49 (ActivatableAbilities **3**, ServerTryActivateAbility 47, ClientActivateAbilitySucceed 9,
  SpawnedAttributes 49, ...), FortAbilitySystemComponent adds 50-51 (max index 51).
- `subobject_custom_delta_bunch` + `ABILITIES` (`Default__FortGameplayAbility_Jump/Sprint/Crouch/Land` in /Script/FortniteGame, guids 201-207) + `ability_spec` (Handle, Ability, Level 1, InputID -1, SourceObject 0,
  ReplicatedInstances []) send the PlayerState ASC's ActivatableAbilities. Verified in client memory (helper `PlayerState ASC: 4 abilities: ...Jump ...Sprint ...Crouch ...Land; owner FortPlayerStateZone avatar PlayerPawn_Athena_Generic_C`).
  No errors, no crash (with `RETRORA_GS_ASC_PROPS=1,2,16,17`; SpawnedAttributes still crashes).
- **Jump still does nothing**: Space on the ground produces no client traffic at all (no ServerMove rise, nothing on the PlayerState channel - logged now as `[rpc] ch4`). So the client does not even try.
  Shipping strips LogAbilitySystem. Tried PlayerController JumpStaminaCost (handle 56 per docs) = 0: gives `Error reading RepIndex` on the PlayerController -> the docs' PC handle numbering is off there; reverted.
  Next: hook the client's jump input path in the helper (CanJump / TryActivateAbility) to see which check fails.

## Jump investigation, new skydive pawn (Claude, 2026-10-07)
- Found why Space never jumped on the ground: the client still thought it was **in the aircraft**, so Space sent `ServerAttemptAircraftJump` (PC field 240) again after landing.
  `AFortPlayerControllerAthena::IsInAircraft` = byte at PC+0x3255 (not replicated). It is cleared only by 0x41c980 (pops the aircraft input component at PC+0x3070), reached through 0x42c280,
  which the client calls once per pawn (pawn flag +0x18f9) when it possesses a pawn (PC vtable slot 0x670 = 0x4300c0, pawn slots 0x698/0xcf0). The real game spawns a new pawn at the jump; we reused the carried one.
- Fix (`gameserver.rs`, default ON, `RETRORA_GS_NEW_PAWN=0` off): at ServerAttemptAircraftJump the carried pawn is hidden (bHidden) and a **fresh pawn** (channel 13, guid 30) is spawned at the bus position with the skydive
  flags and cosmetics; PlayerController.Pawn (16) points at it and ClientRestart(30) is sent. `Conn.pawn_ch` / `pawn_guid` now drive every pawn update (skydive/landing flags, emotes, weapon, movement parsing).
  Result in a real match: no more field 240 after landing, the character renders fully with a normal third-person camera (it looked tiny/far before), walking works.
- Also on landing: GamePhase 99 -> 4 (SafeZones), ClientRestart(current pawn) + ClientOnPawnSpawned (needs the RPC param "not default" bit; without it `Mismatch read`).
- **Jump itself still does not happen** (screenshots taken while Space is held show the pawn on the ground; one `pawn rose +61` was likely a slope). CanJumpInternal of the Athena pawn (vtable 0x4081528 slot 0x750 = 0x7e9890):
  false if Controller vslot 0x6e0 (0x83a4c0: PC+0xf25 flag, or AController::IsMoveInputIgnored) else ACharacter's (0x2050d80: !bIsCrouched +0x48c, CMC +0x3f0 checks +0x138 bit1, +0x160 bit1 (CanEverJump), +0x3d4 & 0x800, IsMovingOnGround/IsFalling, JumpMaxCount).
  The UFunction thunk hook (`RETRORA_TRACE_JUMP=1`, 0x2658580) is never hit (native path). Next: hook 0x7e9890 directly (16+ bytes) to log which check fails; check whether `Jump` input reaches ACharacter::Jump at all.
- Helper bug fixed: `detour()` with fewer than 14 stolen bytes panicked (it writes a 14-byte jump); now returns an error.
- `pdrive.ps1` (scratchpad) gained `down:VK` / `up:VK` steps.

## Website updated and deployed (Claude, 2026-10-07)
- `deploy/site/index.html`: status rows (V-Bucks purchase, settings that save, tray, EU-only matchmaking, Season 1 match "In progress" with what works/doesn't, Save the World "In progress"), builds cards (0.6.5, 1.7.2, 1.8.1, 1.11/3.6, Roblox), "About matches" callout, meta line.
  Previewed at desktop and phone width (no horizontal scroll). Uploaded with `scp -i ~/.ssh/retrora_vps` to **root@169.58.174.96** (eu.retrora.org; use the IP: only the IP is in `known_hosts`) `/opt/retrora-server/site/index.html`
  (owner retrora); backup `index.html.bak-202610070912` next to it. `curl https://retrora.org/` serves the new text (200).
- (Claude, 2026-10-07) Added a **Versions** section to the site (per build: sign in/lobby, BR match, Save the World; 0.6.5, 1.7.2, 1.8.1, 1.11, 3.6, 4.5/5.21, Roblox) and a Versions nav link; redeployed the same way. STW 1.8.1 says 'Being tested' until plan stage B1 measures it; update the card then.

## Bots in Battle Royale matches, first pass (Claude, session f4c079f7, 2026-10-07)
Plan (user-approved): `C:\Users\hitbo\.claude\plans\buzzing-dazzling-cosmos.md`. 1.8.1 first, then 1.8.0 and the rest of 1.8+; starter loadout before loot; building later.
- **Setting** (launcher, Settings > Fortnite > "Bots in matches"): Off/On, how many (1-99), Easy/Normal/Hard. Stored as `<data>/bots.json`
  (`src/gameplay.rs::BotSettings`, `server/src/gameplay.rs::bots()`); the match server reads it when each bus sets off. `RETRORA_GS_BOTS=N` overrides it for test runs.
- **`server/src/bots.rs`** (pure logic, seeded, 16 tests): bots ride the bus, jump inside the drop window, skydive, open the glider, land, roam,
  notice the player (sight range and reaction by difficulty, line of sight), strafe and shoot (hit chance by difficulty and distance; AR / pump / SMG),
  fight each other off-screen so the count falls, the last 3 hunt the player, storm phases (`PHASES`, 7 circles, each inside the last) and storm damage.
- **`server/src/heightmap.rs` + `tools/bake_heights.py` + `tools/uasset.py`**: the island's ground read OFFLINE from the 1.8.1 paks (the 92 LandscapeComponents of
  `Athena_Terrain_LS_00..05`, BGRA8 heightmaps, proxy transform; UE 4.16 unversioned cooked packages: export entries are 104 bytes = TemplateIndex + 64-bit
  serial size/offset; mip 0 lives in .ubulk at offset + header + uexp - 4). `data/heights-1.8.1.bin` (612 x 510 cells of 500 uu, sea below -5312) is built
  into the server. Checked against a real landing: ground 1254 vs 1241 observed. Buildings/trees are NOT in it (bots walk through houses; LOS ignores them).
- **`gameserver.rs` bot replication**: each bot gets a PlayerState (channel 100+i, name, bIsABot, hero, CharacterParts) when the bus starts, and a pawn
  (channel 300+i, SimulatedProxy, `ReplicatedMovement` = FRepMovement whole-number vectors + byte rotator, movement mode, skydive/glider flags 118-120,
  cosmetics 90-92) once within 25k uu of the player; updates every tick near, once a second far; closed 3 s after death (close bunch now writes bDormant).
  Bot hits on the player go through the HealthSet sub-object; death = pawn bIsDying, then ClientReturnToMainMenu (41) after 8 s. Players left = GameState 92/93.
  Last one standing = ClientNotifyWon (234) + WinningPlayerName (95). Bot cosmetics are sent must-be-mapped (`update_bunch_assets_loaded`), and so is the
  time-of-day actor (`actor_bunch_loaded`): that fixed the DARK WORLD a client gets when it joins straight from the sign-in screen.
- The bus now drops whoever is still on it 3 s before the end of its route (`jump_from_bus`, shared with ServerAttemptAircraftJump; `RETRORA_GS_AUTOJUMP=s` earlier).
- **Verified live (1.8.1, no input at all)**: helper `open 127.0.0.1:7777`, 20 bots spawned, all jumped, landed on the real terrain, fought ("Bot 03 eliminated by
  Bot 09 (19 left)"), storm phases ran, player auto-dropped and landed, lit world, no LogRep / SetOverflowed / Fatal. NOT yet seen: a bot pawn on screen (the
  login notice covered every shot; fixed for next time, below), a bot shooting the player, the death/victory screens.
- **Not done**: the player cannot damage bots (M3: shots need the ability system; next step is the helper class dump of FortWeapon / FortWeaponRanged with
  `RETRORA_DUMP_CLASSES=1 RETRORA_DUMP_NAMES=...`), no starter loadout yet, storm wall not replicated (storm hurts the player only with `RETRORA_GS_STORM_HURTS=1`),
  kill feed opt-in (`RETRORA_GS_KILLFEED=1`, our PlayerStates are FortPlayerStateZone and the RPC wants PvP ones), bot weapons not visible.
- **Test harness without input** (scratchpad `matchrun.ps1`, copy it if needed): scratch data folder (no accounts = any login, the real account untouched),
  `RETRORA_HOST=1 RETRORA_HOST_COMMAND="open 127.0.0.1:7777"`, `RETRORA_NO_LOGIN_MESSAGE=1` (new, og.rs: empties the login notice that otherwise sits over the
  whole match), `RETRORA_GS_BOTS_NEAR=x,y,r` (new: bots land near the player), PrintWindow screenshots. The helper (`helper/src/lib.rs`) now also finds the
  engine by scan when the game never calls Exec, but that scan only finds the CDO; what works is `bShowFPS=True` in GameUserSettings.ini (the game then calls
  `STAT fps` through Exec at start). Synthetic mouse input (pdrive.ps1) is unsafe here: it clicks whatever window is in front.
- Installed in the 1.8.1 build: the new `xinput1_3.dll` (old one kept as `xinput1_3.dll.before-bots`).
- **Two Claude sessions collided on the client**: another session's run-direct.ps1 took the machine lock at 03:27 while my run (lock owner `claude-bots`) was live
  and the client was replaced. Whoever starts a client: check `tools\machine-lock.ps1 status` AND `Get-Process FortniteClient*` first.
- Suites: server 338 passed, launcher 468 passed.

## Save the World 1.8.1: first measurement + a collision note (Claude, session "stw", 2026-10-07)
- **I collided with the `claude-bots` session**: my scratch script `stw1.ps1` stopped `FortniteClient-Win64-Shipping` before checking the machine lock, so at ~03:27 and again ~05:27 it killed that session's
  running client (they noted the first one). Fixed: the script now refuses to start when another agent holds the lock or any game client is running. Sorry; their tests need a re-run.
- Measured STW in 1.8.1 (real client, my run at 03:36-05:24): SUBGAME select shows SAVE THE WORLD (click 250,467) and BATTLE ROYALE (250,531); STW opens the **Daily Rewards** screen ("1 DAY LOGGED IN"), chat "Joined Save The World room",
  then after Collect + Esc the **home base**: top bar level 1, V-Bucks, tabs PLAY MAP HEROES SQUADS ARMORY SKILLS LOOT STORE QUESTS, Stonewood quest page 1/10 (Storm Shield Defense 1, Loot Llamas done, Constructor Leadership,
  Before and After Science). The client sends ClaimLoginReward, RefreshExpeditions, ClientQuestLogin, GetMcpTimeForLogin, IncrementNamedCounterStat and QueryProfile for profile0, theater0, outpost0, metadata, collection_book_people0/schematics0, athena.
- Fix in `mcp.rs`: `ClaimLoginReward` was unhandled, so the Daily Rewards panel came back on every press of Collect. It now updates `daily_rewards` (totalDaysLoggedIn, nextDefaultReward, lastClaimDate) once per UTC day and replies with a `daily_rewards` notification
  (300 `AccountResource:heroxp` guessed template). New `og::parse_iso_day`, `og::iso8601`/`og::now` made `pub`; test `iso_days_round_trip`. Suites green (339).
- Note: `tools/run-direct*.ps1` start the OG server from `target\debug`, not from `target\claude-srv` - rebuild there (`cargo build --manifest-path server\Cargo.toml`) before an STW test.
- Still to measure (tabs MAP HEROES SQUADS ARMORY SKILLS LOOT STORE QUESTS): blocked this moment by `claude-bots` holding the machine lock.
- (Claude, STW, 2026-10-07) `tools/stw_items.py` -> `data/stw-items-1.8.1.json` (every STW template name in the 1.8.1 paks: 830 heroes, 2126 schematics, 361 workers, 162 defenders, 264 traps, 48 ingredients, 63 persistent resources ...).
  `mcp.rs::ensure_stw_starter` seeds (once, `retrora_stw_starter`) 6 schematics, HeroXP/PersonnelXP/SchematicXP/Reagent_C_T01 and 4 ingredients into campaign/profile0 for non-OT builds; test `the_stw_starter_names_exist_in_the_pak`. Suites green (341).
- Test-driver note: with the daily reward now claimed (once per UTC day), the STW base is up right after the subgame click; an extra Esc opens "Manage Profile" and hides every tab. Steps: ... `clickuntil:250,467|SubgameSelect to: FrontEnd;wait:30;shot:base;click:<tab x>,105;wait:6;shot:...` (tab x: MAP 549, HEROES 670, SQUADS 811, ARMORY 956, SKILLS 1093, LOOT 1213, STORE 1332, QUESTS 1462).
- Coordination with the other session ("Playable bot match in Fortnite", lock owner `claude-bots`): ask via SendMessage; `~/.ssh` etc untouched. `stw1.ps1` (scratchpad) refuses to start when the lock is held or a client runs.

## Region lock really holds now; voice chat works in a match (Claude, session f4c079f7, 2026-10-07)
- **Why NA still got in**: (1) the launcher's release server (`target/release/retrora-server.exe`, Oct 6 11:30) predated the saved-region refusal
  and cloud settings; rebuilt (05:48). (2) The helper's region patch made EU the ONLY reachable region, so at sign-in the game replaced a saved
  North America with Europe and the bucket always said EU. `install_region_bias` now gives every region ping 60 and EU 5: Auto still picks
  Europe, a chosen region is kept. Verified live: settings saying NA -> helper trace `SetSelectedRegion("NA") -> 1` (kept); the bucket then says NA
  and `og.rs::matchmaking_ticket` refuses it (400, "Retrora only has a Europe server right now..."). Not driven through the Play button (no input).
  Changing the dropdown in the same session only takes effect at the next sign-in (the 1.8.1 dropdown fires no region call), unless the client
  uploaded ClientSettings.Sav first (the ticket also checks the stored file).
- **Voice**: 1.8.1 has no lobby/party voice; voice is started by the MATCH SERVER. `gameserver.rs::tick_voice` sends `ClientVoiceChatLogin(PlayerName,
  LoginToken)` (PC field 239) at 5 s and `ClientVoiceChatChannelJoin(PlayerName, ChannelName, JoinToken)` (238) at 8 s (order read from the client's
  checks at RVA 0x417980). The SDK validates locally: account name 3-63 bytes starting and ending with '.', so it is `.fnwp-<name>.`; tokens must be
  `e30.<base64url claims>.<sig>` (`vivox_token`, claims as the SDK's own template). Verified live: onLoginCompleted, viv_signin.php, SIP REGISTER,
  INVITE `sip:retrora-match@fnwp.vivox.com`, onChannelJoined, clean logout. Everyone on one match server shares `RETRORA_VOICE_CHANNEL`
  (default retrora-match); `RETRORA_GS_NO_VOICE=1` turns it off. NOT verified: two humans hearing each other (one client per machine; needs
  a second PC or the VPS). For the VPS: `RETRORA_VOICE_PUBLIC_IP` + UDP 5060 and the RTP ports open, and port 80 for the Vivox web API.
- Test switches added: `RETRORA_NO_LOGIN_MESSAGE=1` (og.rs, empty login notice), `RETRORA_GS_BOTS_NEAR=x,y,r`.
- Suites: server 341, launcher 468.
- (Claude, STW 1.8.1, measured 2026-10-07 05:48, all tabs, no crash) PLAY: Stonewood quest page works. MAP: planet + "Lorem ipsum", Recommended Power 200-800, a Select button, **no theaters** (`world/info` theaters is `[]`).
  HEROES: Outlander card (power 10, health 375, shield 200) works, slots locked ("Hero requires leadership skill"). SQUADS: survivor/defender panels empty (no workers/defenders seeded), expedition locked.
  ARMORY: Schematics/All Heroes/All Survivors/All Defenders/Resources open, **Collection Book and Transform locked**, "!" on Armory and Resources (our starter items). SKILLS: skill tree 0/74, research tiers locked.
  LOOT: "No offers currently available" (STW llamas missing from the catalog). STORE: V-Bucks packs only. QUESTS: "Loot Llamas" completed (from the onboarding seed).
  Next: B2 workers/defenders/survivors (squads), B3 theaters in `world/info` (one at a time; wrong data crashes), B4 STW store/llama offers, then the mission path (B5/B6).

## Storm on screen, bots seen fighting the player, rifle in hand (Claude, session f4c079f7, 2026-10-07)
- **Storm replicated**: `FortSafeZoneIndicator` (`/Game/Athena/SafeZone/SafeZoneIndicator`, channel 15, guid 40), handles from the helper class dump
  (RepIndex 10-15 -> layout 16-21: LastRadius, NextRadius, LastCenter, NextCenter (NetQuantize100), SafeZoneStartShrinkTime, SafeZoneFinishShrinkTime),
  GameState SafeZoneIndicator 97 / SafeZonePhase 100 / SafeZonesStartTime 89. Verified: purple storm wall drawn and closing in phase 2, no LogRep
  errors. Storm damage to the player is now ON (`RETRORA_GS_STORM_HURTS=0` off); seen live ("the storm hit you" once the shrinking circle passed).
- **Bots vs player verified**: two bots landed beside the player and shot them down ("Bot 03 hit you ... you were eliminated by Bot 03").
  `RETRORA_GS_BOTS_PASSIVE=1` stops bots noticing the player (for tests). `RETRORA_GS_BOTS_NEAR` now only moves the bots' first landing.
- **Login notice**: `RETRORA_NO_LOGIN_MESSAGE=1` now removes the whole `loginmessage` panel (an empty one still opened the dialog).
- **Starter rifle (`RETRORA_GS_LOADOUT=1`, off by default)**: inventory (pickaxe, WID_Assault_Auto_Athena_R_Ore_T03 with 30 loaded, 240
  AthenaAmmoDataBulletsMedium), quickbar slot 2, weapon actor B_Assault_Auto_Athena (channel 14, guid 42), fire ability GA_Ranged_GenericDamage
  granted as spec handle 10 (needs `RETRORA_GS_ASC=1 RETRORA_GS_ASC_PROPS=1,2,16,17`), at landing `give_rifle`: weapon props (Owner = current pawn,
  WeaponData, ItemEntryGuid, AmmoCount, PrimaryAbilitySpecHandle 28), `ClientGivenTo(pawn)` (FortWeapon field 17), pawn CurrentWeapon 47, ASC
  AvatarActor 17 = current pawn. Verified: the HUD shows the rifle "30 | 240" and the pawn holds it. **Firing does NOT work yet**: real clicks
  (SendInput, only while the game window is in front: scratch `realinput.ps1`) leave ammo at 30 and send no RPC; the quickbar still highlights
  slot 1 and pressing 2 only sends ServerReleaseInventoryItemKey (PC 178), never ServerActivateSlotInternal. Next: find the client-side check
  that refuses the slot switch (helper hook on the quick bar's activate-slot path) before anything else.
- Found and fixed on the way: the inventory/quick bars were opened before the PlayerController, so their Owner was unresolved and the client
  dropped quick-bar calls ("No owning connection for actor FortQuickBars_0"); Owner is re-sent after the controller opens.
- 1.8.1 FortWeapon net fields (from the class dump): replicated bIsEquipping 10 .. AppliedAlterations 22; RPCs only ServerSetChargeState,
  ServerResetShotReport, ServerReleaseWeaponPrimaryAbility, ClientReportShotFlags, ClientGivenTo: shots go through the ability system
  (ServerTryActivateAbility + target data), nothing else.
- Server suite 341 passed; release server rebuilt.

## Shooting bots works; movement acks; bots visible (Claude, session f4c079f7, 2026-10-07)
- **The player can shoot and eliminate bots (verified live)**: "[shot] ability 10 hit guid 2002 ... you hit Bot 01 for 30" x4 ->
  "Bot 01 eliminated by HitBoyXx23 (0 left)" -> victory path. What it took, in order found:
  1. Inventory/quick bars re-send their Owner after the PlayerController opens (else "No owning connection for actor FortQuickBars_0").
  2. `give_rifle` at landing: weapon props + `ClientGivenTo(pawn)` (FortWeapon field 17) + pawn CurrentWeapon + ASC AvatarActor = current pawn.
  3. The fire ability spec names its weapon (`SourceObject` = rifle actor 42; else "has an ammo cost but no weapon!").
  4. The ability is instanced+replicated: the server creates its instance as a dynamic sub-object of the PlayerState
     (`dynamic_subobject_bunch`, guid 44, class GA_Ranged_GenericDamage_C exported must-mapped) and lists it in the spec's
     ReplicatedInstances (else "InternalTryActivateAbility called but instanced ability is missing!").
  5. Reading the shot: client content blocks have NO "stably named" bit (only the server writes it), so `rpcs_from_client`; each shot is
     `ServerAbilityRPCBatch` (ASC field 32) + `ServerEndAbility` (38). `decode_shot`: param bit, spec handle, prediction key (valid, base,
     current i16), 1 bit, target-data count, script struct (inline path, default guid 1), FHitResult::NetSerialize (7 flag bits, time,
     Location/TraceStart/TraceEnd as packed<1,20>, normals 48 bits, optional depth/item, PhysMaterial, Actor, Component). A bot pawn
     arrives as its server guid; placed objects as guid 1 + path. Fixture: `server/src/fixtures/shot_terrain_181.txt` (a real shot).
  6. Damage applied in `tick_bots` when the hit actor is an open bot pawn within 400 uu of the hit point.
- **Defaults now**: with bots on (`bots.json` or `RETRORA_GS_BOTS`), the starter rifle and the PlayerState ability system are on
  (`RETRORA_GS_LOADOUT` / `RETRORA_GS_ASC` =0/=1 override; ASC props default 1,2,16,17). Bots wear the Recruit: other outfits were
  INVISIBLE (their meshes never load client-side even must-mapped); `RETRORA_GS_BOT_OUTFIT=all` for that work. Verified: bot visible.
- **Movement acks**: every ServerMove* is answered with ClientAckGoodMove (Character field 15) at the next tick; "CreateSavedMove: Hit limit"
  went from 62 to 1-2 per match (rubber-banding the user reported). `RETRORA_GS_NO_MOVE_ACK=1` off.
- **PlayerController roles** now sent (RemoteRole 4 = 2, Role 13 = 3; `RETRORA_GS_PC_ROLES=0` off). No regression seen.
- **Minimap: NOT fixed.** GameState MapInfo (98) now names `/Game/Athena/Maps/Athena_Terrain.Athena_Terrain.PersistentLevel.DefaultMapInfo_4`
  (resolves, no errors). The minimap stays an empty circle: it needs the controller's `IndicatorManager` (FortPlayerController+0xfe0, client-
  created). Its creator is the virtual 0x841910 (needs vtable[0x660](pc) true), reached from 0x88d6a0 after several checks (0x1f48f20,
  0x23aca50, 0x57a740, 0x771600). The pawn's indicator lookup is 0x435f40 -> 0x8f60b0 -> 0x8c8480 (reads PC+0xfe0). Next: hook 0x88d6a0's
  checks in the helper to see which fails.
- **Not done**: Victory banner does not show (ClientNotifyWon 234 + GamePhase EndGame sent; probably needs ClientSendEndBattleRoyaleMatchForPlayer
  235 with its reward struct), no reload (ammo stays 0 after 30), bots' own weapons/muzzle flash not shown, outfit variety.
- Test switches: `RETRORA_GS_BOTS_PASSIVE=1`, `RETRORA_GS_BOTS_STILL=1`, `RETRORA_GS_BOTS_NEAR=x,y,r`, `RETRORA_GS_TRACE_ABILITY=1` (raw bits).
- Server suite 343 passed; release server rebuilt.

## Claude, 2026-10-09: POI buildings stream in, random bus route, minimap compass (1.8.1 match server)

- **Missing buildings: fixed.** Houses, shacks, factories, the gas stations etc. are separate levels that a `BuildingFoundation` streams
  in, and only when the server replicates the foundation. Our server never opened the foundations, so only the POI sublevels the map keeps
  loaded showed (terrain, roads, POI props) and every building on a foundation was missing.
  - 1.8.1 has no `bServerStreamedInLevel` (that is later seasons: Project Reboot 3.0's ShowFoundation, BSD-3, was the hint that
    foundations are the server's job; no code taken). A foundation's only own replicated property is `LevelToStream` (FName, handle 57;
    `docs/net-layouts-1.8.1.md` "BuildingFoundation").
  - Its value is a level-instance name: `/Temp<package>_<n>`. Read from the client: BuildingFoundation.cpp's load function (RVA 0x47cf20)
    makes a streaming level named by it and loads the package between `/Temp` and the last `_` (RVA 0x658230; the `/Temp` separator is a
    static FString set at RVA 0xa1600). A package path, object path or short name all load `None` ("trying to load invalid level None");
    a short name also makes the client search the disk ~40 s per foundation (v22 froze the game thread for 12 minutes).
  - `tools/map_actors.py` -> `data/map-actors-1.8.1.json` (283 foundations, 236 in always-loaded levels; plus chests, floor loot, ammo
    boxes, player starts for the loot step). `show_foundations` opens the 236 as static actors (channels 500+, static guids 5001+,
    `static_actor_bunch`) 2 s after the join, each with `LevelToStream = /Temp<AdditionalWorlds[0]>_<index>`. `RETRORA_GS_NO_POI=1` off.
  - Verified: 118 building-level instances load, 0 errors; v26 landed ON the roof of the "Pass 'N' Gas" station at (64000, -75264)
    that the control run (v25, `RETRORA_GS_NO_POI=1`) did not have.
- **Bus route**: random per match (`BusPath::random`, `RETRORA_GS_BUS_SEED`), trimmed to the land by the baked height map
  (`BusPath::fit_to_land`: starts 10 s before the coast, drop window = over land, ends 10 s past the far coast). Before this the drop
  window opened over the sea and an early jump fell through the world. Jumps before the window are refused (`[bus] jump refused`).
- **Glider** opens 4,000 above the baked terrain (`height_above_ground`) instead of 5 s after the jump; **landing** = glider open and
  height steady 1.5 s, at most 3,000 above the terrain (roofs count; the terrain-only check missed a roof landing).
- **Minimap: compass and player arrow now show; the map image and storm ring do not yet.** The controller's indicator manager
  (PC+0xfe0) is made by the real server's GameMode PostLogin (RVA 0x5700e0 -> PC vtable slot 0x12e0 = 0x88d6a0 -> creator 0x841910,
  which needs IsLocalController = slot 0x660 = 0x23ac8c0). Nothing calls it against our server, so the helper now calls slot 0x12e0 once
  on the game thread 6 s after the match controller arrives (`set_up_indicators`, helper/src/lib.rs, checks the exact 1.8.1 code first;
  `RETRORA_NO_INDICATORS=1` off). The earlier note's "checks in 0x88d6a0" were a dead end: they only gate an extra call, the creator
  always runs.
- Test switches: `RETRORA_GS_AUTOJUMP=mid` (middle of the drop window), `RETRORA_GS_DROP_AT=x,y` (start the fall over a spot).
- **Disk**: C: was full (0 bytes free): linker "LNK1102 out of memory", lost logs, and a settings restore that silently failed.
  ~10 GB of incremental build caches older than two days were removed from `target/`. Check free space if a build fails oddly.
- Suites: server 347 + launcher 468 passed.

### Claude, 2026-10-09 (later): bus camera, roles, minimap image findings

- **Bus ride view: fixed.** The camera now follows the bus from behind during the ride (ClientSetViewTarget(aircraft), PC field 50,
  now the default; `RETRORA_GS_BUSCAM=0` off) and goes back to the skydive pawn on the jump. The old code pointed it back at guid 8 (the
  hidden warmup pawn), so the camera hung where the bus had been until the landing. The carried pawn and the jump face the route's
  heading. Verified v32: bus from behind, jump, skydive followed, glider, landing next to a streamed warehouse.
- **Roles for watched actors**: GameState, aircraft and storm indicator are now opened with RemoteRole 4 = SimulatedProxy and Role
  13 = Authority (`simulated_roles`; `RETRORA_GS_ROLES=0` off). No regression seen. NOTE: the helper read the GameState's Role on the
  client as 1 (SimulatedProxy) - it may already have been that before (actors spawned from a channel default to it on the client).
- **Minimap image: still missing, narrowed down.** The GameState builds the image itself: its BeginPlay (RVA 0x413ed0, client side
  only) copies `AFortWorldSettings+0x5f0` into `MinimapBackgroundBrush` (+0x1428), takes the texture (`MiniMapAthena`, +0x14b8),
  makes a material instance of `M_MiniMapBackgroundStorms` (+0x14c8 -> +0x14c0) and points the brush at it; 0x43c190 sets the storm
  parameters from `SafeZoneIndicator` (+0x1420). Live (helper `log_minimap_state`): all of that IS set on the client. So the GameState
  side is right and the minimap widget does not draw the brush. Opening the GameState before the controller (tested, removed) changed
  nothing. Next: find how `FortPvPMinimapWidget` / the HUD gets the brush (it may cache it when built, or read it through the
  indicator manager that the helper now creates 6 s late; try creating the indicator manager earlier, right when the controller arrives).

### Claude, 2026-10-09 (evening): HUD class, Victory / elimination screens

- **The client had the wrong HUD.** The real server's login sends `ClientSetHUD(HUDClass)`; ours never did, so the client kept a
  default HUD. Code that needs an `AFortUIPvP` at PC+0x418 (MyHUD) silently did nothing - e.g. `ClientShowGameOverWidget` (RVA
  0x873060). Now sent right after the controller opens: `ClientSetHUD(/Script/FortniteGame.FortUIPvP)` (PC field 48, the class
  exported in the RPC bunch: `rpc_bunch_assets`, `FORT_UI_PVP` guid 451; `RETRORA_GS_NO_HUD=1` off). Athena_GameMode does not override
  HUDClass, so the native default is what the real game uses. Helper log confirms: "controller HUD FortUIPvP".
- **Victory**: besides ClientNotifyWon (234) the server now sends `ClientShowGameOverWidget(Win)` (PC field 228; `EFortPvPGameResult`
  Win/Loss/Draw, 2 bits, the default Win is a single clear bit). Verified v38: "VICTORY!" shows. It is the small PvP game-over text,
  not the big Victory Royale banner yet (that is probably `AthenaWinWidget`, driven by the Athena PlayerState/team; see below).
- **Elimination**: `ClientOnPawnDied(FFortPlayerDeathReport)` (PC field 217) with killer PlayerState/pawn guids, lethal damage,
  bNotifyUI. Layout from the client's function dump (`death_report_params`). Verified v39: "You Died!" screen. Its text is Save the
  World's ("resurrection sequence beginning in 10 seconds") because our PlayerState is FortPlayerStateZone; the Athena death screen
  (AthenaDeathWidget: placement, killer) most likely needs `FortPlayerStateAthena` (TeamIndex 0x88-ish rep index, Place, KillScore live
  there; handles must be re-read with a RepLayout dump). `RETRORA_GS_NO_DEATH_REPORT=1` off; `RETRORA_GS_DEATH_GAME_OVER=1` also sends
  the game-over widget with Loss (untested).
- Test triggers (no input needed): `RETRORA_GS_TEST_VICTORY_AT=<s>` (all bots eliminated by the player), `RETRORA_GS_TEST_DEATH_AT=<s>`
  (the first living bot eliminates the player); seconds after the join, after the landing.
- **Helper**: `RETRORA_DUMP_FUNCS=A,B` lists a function's parameters (type, name, size, offset, flags, struct) in the class dump;
  `RETRORA_DUMP_CLASSES=1` now also works with match support on (it needed the net trace before). Creating the indicator manager
  immediately when the controller arrives (`RETRORA_INDICATORS_DELAY_MS=0`) CRASHES the client (null call); keep the 6 s default.
- Minimap image: still dark with the FortUIPvP HUD too. GameState side verified correct (brush = MID of MiniMapAthena).
- Release server + `target/release/xinput1_3.dll` rebuilt. Suites: server 348, launcher 468. C: was at 1.8 GB free again; my old
  `target/claude-srv` (7.8 GB, unused) was removed.
- **Next**: FortPlayerStateAthena (Athena death/victory screens, kill feed, team for WinningTeam), minimap image (widget side), reload
  + loot, bot weapons/skins.

### Claude, 2026-10-09 (night): Athena PlayerState -> real BR death screen, Victory Royale, minimap image

- PlayerStates (player and bots) are now `FortPlayerStateAthena` (the real Athena game mode's native default; `RETRORA_GS_PS_ZONE=1`
  goes back to the Zone class). Base-class handles are unchanged (subclass properties come after); new ones from the client's
  RepLayout: TeamIndex 212 (EFortTeam, 104 values -> 7 bits), Place 213, KillScore 214, DeathCause 211, FinisherOrDowner 209;
  GameState WinningTeam 96 (int32). Player team 3, bot n team 4 + id.
- Victory: WinningTeam = 3 + Place 1 (+ ClientNotifyWon, ClientShowGameOverWidget(Win)). Elimination: Place = alive bots + 1 (+
  ClientOnPawnDied). Player kills raise KillScore.
- Verified live (v41/v42, test triggers): "YOU DIED / Bot 01 ELIMINATED YOU! / YOU PLACED #2" with Return To Lobby + Report Player;
  "#1 Victory Royale!" banner; and the MINIMAP NOW SHOWS THE ISLAND (map image, location name, storm timer, players left). The minimap
  was waiting on the Athena PlayerState, not on the widget.

### Claude, 2026-10-09 (late): reload, inventory rule, pickups

- **Reload works** (v44): the reload ability is the native `FortGameplayAbility_Reload` (the rifle's WID names none). Granted as spec
  11 with a server-made instance (dynamic sub-object guid 46, like the fire ability; without it "instanced ability is missing"), and
  the weapon's ReloadAbilitySpecHandle is handle 30 (weapon abilities replicate Primary 28, Secondary 29, Reload 30). The client asks
  with ServerTryActivateAbility (ASC field 47) or inside ServerAbilityRPCBatch (32); the server refills the magazine after 2.2 s and
  sends AmmoCount (25) + the inventory. Server counts shots only from decoded hits, so its magazine count runs high (misses not counted).
- **Inventory rule (important)**: the client takes every FortInventory fast-array update as the WHOLE list. Sending only the changed
  entry removed the others (quickbar emptied, v48 vs v49). `Conn.inventory` (Vec<InvItem>) is now sent whole by `inventory_bunch`.
- **Pickups**: `FortPickupAthena` (native). Layout from the client: PrimaryPickupItemEntry Count 16, ItemDefinition 17, LoadedAmmo 20,
  ItemGuid 23-26; PickupLocationData FinalTossRestLocation 43 (NetQuantize10), TossState 44 (EFortPickupTossState, 2 bits). Pickups
  only show with TossState = AtRest + the rest location (v52: glowing rifles on the ground). `spawn_pickup`, `take_pickup` (on the
  pawn's ServerHandlePickup, field 74: closes the pickup channel, adds to the inventory). `RETRORA_GS_TEST_PICKUP=1` drops test pickups
  in front of the view at the landing. NOT verified: pressing E on them (automated input cannot aim; raw-input game ignores
  mouse_event moves). Needs a human test.
- ServerMove's View yaw is now decoded (`server_move_view_yaw`, `Conn.view_yaw`).
- Harness bug found: the input jobs waited for "landed at", which the bots' log line matches first -> keys were sent during the bus
  ride (explains the flaky reload/equip runs). Fixed to "[match] landed at".
- Next: data-driven weapons (tools script -> data/weapons-1.8.1.json: WID, WeaponActorClass, PrimaryFireAbility, AmmoData, clip size,
  reload time) so any looted weapon can be picked up, equipped, fired and reloaded; chests via ServerAttemptInteract (PC 145).

### Claude, 2026-10-09 (night): website, text chat and voice checks

- **Website** (deploy/site/index.html, live on retrora.org): Season 1 match row and 1.8.1 cards now list buildings, bus, bots, storm,
  HUD/minimap, shooting/reload, loot, elimination screen and Victory Royale; voice row "In progress" (own voice server, sign-in + match
  channel work); Roblox "Coming 2027" (both cards + intro); buttons "PS4 / PS5 / PS5 Pro", "Switch", "Android", "iOS": coming soon (next
  to Xbox). Deployed with scp to root@169.58.174.96:/opt/retrora-server/site (user: update the site at every big development).
- **HUD fact check**: in Battle Royale the health/shield bars are bottom-left and the minimap top-right (Epic's HUD help page); the
  top-left bars in old screenshots were the Save the World HUD from the wrong HUD class. Now the client draws its own Athena HUD.
- **Text chat**: `RETRORA_XMPP_TEST_PORT=<port>` adds a plain (no TLS) loopback listener on the same chat server (`Xmpp::plain`), because
  today's TLS stacks refuse the TLS 1.0 the game needs. Probe `xmpp_probe.py` (scratchpad): signs in, joins `retrora-global`, talks;
  the relay works live (v61). The game joins `retrora-global` only after `recommendGeneralChatRooms/Athena` (POST), which it sends when
  Battle Royale is the selected mode in the lobby (seen in v24, presence "Playing Fortnite Battle Royale"); the test harness connects
  straight from the front end with Save the World selected ("Homebase"), so the game was not in the room in v60/v61. Not yet seen: a
  probe message drawn in the game's chat box (needs a run through the real lobby).
- **Voice**: the game logs in, REGISTERs, INVITEs `retrora-match`, ACKs and keeps alive. It sends no RTP (no mic input/push-to-talk in
  tests). `voice_probe.py` (scratchpad, SIP+RTP PCMU caller) joined the same channel, streamed a 440 Hz tone (server: "first audio") and
  received the mix (silence: the game sent none). Whether the game PLAYS the mix is not visible in logs (our server sends no Vivox
  participant/roster events, so there is no speaking indicator). Next: send conference roster NOTIFYs; a two-person test with mics.

### Claude, 2026-10-09 (late night): every Battle Royale weapon, floor loot

- `tools/weapons.py` -> `data/weapons-1.8.1.json`: 55 Athena WIDs with WeaponActorClass, PrimaryFireAbility, AmmoData, and their stats
  row (ClipSize, ReloadTime, DmgPB, ...) read from the DataTables; 6 ammo types. `weapon_catalog()` makes exportable assets of them
  (static guids from 7001; the starter rifle's, ammo's and pickaxe's existing guids kept for the same paths).
- `tools/map_actors.py` now writes `world_location` (the always-loaded level's LevelTransform applied): 363 of 653 floor-loot spots,
  129 of 199 chests. The rest sit in foundation-streamed building levels (needs the foundation's own transform: next).
- **Floor loot**: at the bus phase ~70% of the spots get a weapon (weighted by rarity C 10, UC 8, R 5, VR 2, SR 1) and two magazines of
  its ammo: ~512 pickups (channels 1000+, guids 6000+), the item definitions exported in the pickup bunch. `RETRORA_GS_NO_FLOOR_LOOT=1`
  off, `RETRORA_GS_LOOT_SEED`.
- **Held weapons** (`HeldWeapon`, `add_weapon`, `equip_held`): a picked-up weapon gets the next free quickbar slot (quickbar sent whole),
  a weapon actor of its own BP class (channel 3000+k, guid 9000+2k, must-mapped), its fire ability + reload ability instances and specs
  (handles 40+2k/41+2k; the ability list re-sent whole, like the inventory), then ClientGivenTo(pawn) (field 17: without it equipping
  crashed the client, v63). Equip sets CurrentWeapon. Damage per shot and magazine/reload time follow the weapon's stats; ammo is matched
  by guid (floor-loot medium bullets = the starter reserve).
- Verified v64 (`RETRORA_GS_TEST_GIVE=Shotgun_Standard_Athena_UC`, equip with key 3): pump shotgun in slot 3, equipped, HUD "5 | 10",
  shotgun reticle, no crash. Not yet verified: firing it (no shot reached the server in the test) and picking up by E (human test).

### Claude, 2026-10-09: Donate, /donate, central API at api.retrora.org (staged)

- Website: "Donate" button (hero) + nav link -> https://paypal.me/hitboyxx23; deployed. Also coming-soon buttons Mac and "Web version".
- Discord bot (`discord-bots/retrora-bot/bot.py`, deployed copy is /root/discord-bots/retrora-bot on the VPS): `/donate` replies with the
  link (`DONATE_URL` overrides); README row added; deployed, py_compile checked, `systemctl try-restart retrora-bot`: active, connected.
- **Central API**: `server/src/api.rs` (accounts/builds/presence/reports, `retrora-server serve`) was not running on the VPS at all.
  Now `retrora-api.service` (deploy/retrora-api.service; RETRORA_BIND=127.0.0.1:8787, same data dir/DB as og): active, `/health` ok.
  nginx port-80 block now also names api.retrora.org (for the ACME challenge). The 443 block for api.retrora.org is in
  `deploy/nginx-retrora.conf` but NOT live yet: api.retrora.org has no DNS record (the user adds it in Cloudflare: A api ->
  169.58.174.96), then `certbot certonly --webroot -w /var/www/vps-acme -d retrora.org -d admin.retrora.org -d api.retrora.org
  --expand`, add the block, reload nginx, then make https://api.retrora.org the launcher's default backend URL (auth.rs backend_url).
- Game traffic stays on per-service hosts/ports (eu.retrora.org:8443-8456, 5222): the game sends an identical bare `GET /` to the
  account and lightswitch hosts and expects different answers, so one hostname for all game services would break sign-in.

- (Claude, 2026-10-09) **api.retrora.org is live**: DNS A api -> 169.58.174.96 (user, Cloudflare, proxied); certbot expanded the
  retrora.org certificate to retrora.org + admin + api (webroot /var/www/vps-acme); the 443 block for api.retrora.org was appended to
  /etc/nginx/conf.d/retrora-acme.conf (same as deploy/nginx-retrora.conf), nginx -t ok, reloaded. `https://api.retrora.org/health` ->
  {"accounts":1,"ok":true}; account endpoints answer 401 until signed in. Launcher: `auth::DEFAULT_BACKEND_URL` =
  https://api.retrora.org is used when no API address is saved (`off` saved = none), so the launcher signs in to the central API by
  default (same accounts DB as the game services). Launcher suite 468 passed.
  Note for the user's PC: cloudflared there is logged in to navinecord.dev (cert.pem; copies cert.navinecord.pem and
  cert.hitboyxx23.bak.pem); retrora.org is in another Cloudflare account, which is why `cloudflared tunnel route dns` was not used.

- (Claude, 2026-10-09) Held weapons FIRE: v68 (`RETRORA_GS_TEST_GIVE=Assault_Auto_Athena_UC`, slot 3) -> shots with ability 40 hit a
  tree. The whole-list ability update does not break the starter rifle (v66). OPEN: the pump shotgun (B_Shotgun_Standard_Athena, same
  GA_Ranged_GenericDamage fire ability, same weapon handles 15-31, actor created, AmmoCount 5) equips but never starts firing (no ability
  RPC at all, no client warning; v64/v65). Next: compare its BP/WID defaults (TriggerType, BulletsPerCartridge, pump/reload-type fields)
  and trace the client's fire path for it.

- (Claude, 2026-10-09) **Shotgun fixed - it was the packet reader.** `parse_packet` read a bunch's partial-initial/final bits BEFORE
  the reliable sequence; 4.16 reads bPartial, then ChSequence, then bPartialInitial/bPartialFinal. Only split bunches were affected:
  a shotgun shot (10 pellets of target data) is too big for one packet, so every shotgun shot was dropped. Test
  `a_split_bunch_header_reads_the_sequence_before_its_part_flags`. Verified v70: pump shotgun fires (ability 40 hits), reloads 1 -> 5.
  Damage now = per-pellet damage x the target-data entries in the batch (`Shot.hits`), capped at BulletsPerCartridge. Single-shot
  pistol verified too (v69). Still to try: projectile weapons (rocket/grenade launchers, GA_Ranged_GenericProjectile*).

- (Claude, 2026-10-09) **Chests, ammo boxes, E pickup verified.** The 129 chests (channels 760+) and 76 ammo boxes (890+) of the
  always-loaded levels are opened as static actors with the foundations' guid allocator. BuildingContainer layout (v71): bAlreadySearched
  59, SearchAnimationCount 65 (uint32), SearchedMesh 57, ReplicatedLootTier 58. `search_container` (on ServerAttemptInteract, PC 145:
  "not default" bit + the chest's static guid): a chest drops a weapon (chest weights C 4, UC 6, R 8, VR 5, SR 2) + 2 mags of its ammo,
  an ammo box two ammo stacks; then bAlreadySearched + SearchAnimationCount. Verified v75: real E presses -> pawn ServerHandlePickup
  (field 74) -> "picked up AthenaAmmoDataBulletsLight x50"; E on the chest -> ServerAttemptInteract guid 5569 (our static guid). The game
  shows its own "E Pick up" prompt with item name/rarity (v73). Test switch `RETRORA_GS_TEST_SEARCH=1` (server searches the nearest
  chest at landing). The fall drifts ~+2400 in x: DROP_AT x-2380 to land on a target.
- `tools/map_actors.py`: RelativeRotation yaw per actor, `world_yaw`, and `instances` (world positions inside foundation-streamed
  building levels, one per foundation): +659 floor-loot spots, +130 chests, +160 ammo boxes. Floor loot now uses them (~1000 spots).
  Chests/ammo boxes inside streamed buildings are not opened yet (they need the level instance's /Temp package path).

### Claude, 2026-10-09 (new session): after-Play setting, port plans, helper guard, 1.7.2

- **Launcher after Play** (`src/tray.rs` `AfterPlay`, Settings > Launcher): Hide in the tray (default) / Minimize / Close / Stay open,
  saved in `<data>/after-play` (the old `tray-off` marker still means Stay open). "Close" hides the window and quits the launcher
  when the last game exits (it hosts the local services, so quitting at once would cut a "My PC" match). Called via
  `tray::step_aside(pids)` from the Play path in `src/main.rs`. Test `every_after_play_choice_round_trips_through_its_key`.
- **Port plans**: `WEBPORT.md` (no WASM port is possible without source; Remote Play = your own PC streamed over WebRTC to a browser;
  cloud hosting of the games flagged as a legal/owner decision), `MOBILE.md`, `CONSOLES.md`, `MAC-LINUX.md`.
  The web page `deploy/site/play/` (Remote Play shell: sign-in via api.retrora.org, server status, online list, "Remote Play is
  next") was written by the other agent at the same time as mine; theirs is the one live on retrora.org/play/ (mine was replaced).
- **Helper**: `install_loading_suppress` hooked RVA 0x609670 on EVERY build (no byte check) - on 1.7.2 that is the middle of another
  function and crashed the lobby (AV at RVA 0x609672). Now checks the 1.8.1 prologue first. NOTE: real players never hit this - the
  launcher installs the helper only into 1.8.x (`session::install_helper`); it got into 1.7.2 through my test harness, which also
  overwrote 1.7.2's own xinput1_3.dll. Restored with the Microsoft-signed 9.18.944 copy (from Build 1.11); the harness now keeps
  and restores another build's xinput1_3.dll.
- **1.7.2 match** (first try, run k2): joins our match server, Welcome, loads Athena_Terrain (33 s), then the 1.8.1 layouts fail:
  pawn (ch 5), pickaxe (ch 10) and a container (ch 958) "SerializeNewActor failed", GameState "Replicator.ReceivedBunch failed" ->
  connection closed. 1.7.2 keeps everything in one `FortniteGame-WindowsClient.pak` (tools' `paks()` only finds pakchunk*). All
  classes the server names exist there. Next: helper net-trace hooks by byte signature (not 1.8.1 RVAs) to dump 1.7.2's RepLayouts,
  then per-build handle tables in the server (the same groundwork every later season needs).

- (Claude, 2026-10-09) **Pickaxe**: its melee ability (GAB_Melee_ImpactCombo_Athena) is now granted (spec 12, instance guid 48, on the
  pickaxe actor guid 18) and the pickaxe actor gets its full weapon props + ClientGivenTo at the skydive pawn (it was never handed over).
  v79: the swing activates (ServerTryActivateAbility, montage RPCs). A melee hit is reported by ServerSetReplicatedTargetData
  (ASC field 45), decoded by `decode_target_data_rpc` (same target data as the batch); `harvest()` adds wood/stone/metal by the hit
  object's name (`harvest_of`) and pickaxe hits on bots do 20. Swings at nothing send empty target data (decoded: handle 12, valid
  prediction key, target data = default). NOT yet seen: a swing that hits (automated runs landed on a tree crown / had no swing);
  needs a human test: walk to a tree, pickaxe, swing -> wood counter should rise. Test switch `RETRORA_GS_TEST_FACE=x,y`
  (ClientSetRotation, PC field 11) turns the player toward a point after landing.
- **Browser engine**: user chose "we host the files" + "both in parallel". fortniteog.lol is a Rust->WASM + WebGPU reimplementation
  (wasm-bindgen app `fortnite_web`, threads via SharedArrayBuffer/COOP-COEP) that range-reads the 1.8 paks from a Cloudflare worker.
  Plan: `webport/` standalone crate (own [workspace]), wgpu WebGPU renderer; milestone 1 = the island terrain from
  data/heights-1.8.1.bin (612x510 @ 500 uu) with a fly camera; then a finer bake, building meshes, textures. Not started: a
  setup command was blocked by the auto-mode permission classifier; waiting for the user. Claude will not upload Epic's files to a
  public host; the engine takes a configurable data URL.

### Claude, 2026-10-09 (afternoon): admin panel live, the 0x4f0 crash, packets over 1024 bytes, building

- **Packets bigger than 1024 bytes were being sent whole and dropped.** The client's packets are at most 1024 bytes (its bunch
  size field is MAX_BUNCH_BITS = 8192); `send` put any bunch in one packet. An inventory update with several new items (each export
  carries its full path, ~95 bytes) went past that, arrived corrupt, and every reliable bunch after it on that channel waited
  forever. Now `send` splits a bunch over `SPLIT_BITS` (6992) into partial bunches like `UChannel::SendBunch` (consecutive
  sequences, first part carries open/exports/must-map, last the close, non-final parts whole bytes, one part per packet) and
  shifts that channel's later sequences (`Conn::seq_shift`). `send` now returns every packet it made. Test
  `a_bunch_bigger_than_a_packet_goes_in_parts_that_join_back_up`. This may also explain older "the update never showed" cases.
- **The intermittent crash right after joining (AV reading 0x4f0 at exe+0x3e46750, called from exe+0x941ce1):** a weapon's
  function reads its Instigator (+0x150), asks that pawn for its ability system, and looks its PrimaryAbilitySpecHandle (+0x9f8)
  up without checking the component exists. We never sent Instigator (AActor handle 15) for weapons, so whenever the handle
  update was applied first, the client crashed. Every weapon prop list now sends 15 = the pawn (join, give_rifle, re-equip,
  held weapons). a4-a6 did not crash. Minidump reader: scratchpad `dmp.py`; disassembler `disasm181.py`; vtable/caller finder
  `xref181.py` (pefile + capstone, both installed).
- **whois returned None on and off:** `write!` sent the request in pieces and the content server read once. Fixed both ends
  (single `write_all`; the plain HTTP listener reads until the header ends). NOTE: the harness runs `target\debug\retrora-server.exe`
  (matchrun.ps1 copies it to gs.exe) - build debug, not release, before a live run.
- **F2 admin panel:** works for an admin account (a5/a6: account "Player", admin true, fly/give/god applied). For anyone else the
  helper asks `GET 127.0.0.1:7778/admin/am-i` first and opens nothing (a4: "not an admin account ... F2 left to the game").
  F2 is also Season 1's floor key, so an admin pressing F2 gets the panel AND the floor piece.
- **Fly / ghost:** the PlayerController flags (bCheatFly 47, bCheatGhost 48) run OnRep_CheatMovement, which only acts through
  the CheatManager (PC +0x480) - a shipping client has none, so the flag alone did nothing. The server now also sends the pawn's
  ClientCheatFly / ClientCheatGhost / ClientCheatWalk (Character net fields 19 / 20 / 21, confirmed in class-dump2.log).
  Not yet seen working live.
- **Building (server side, in progress):** build items (BuildingItemData_Wall/Floor/Stair_W/RoofS, EditTool; guids 12001-12019)
  in the inventory and the secondary quick bar (QuickBars handle 24); `secondary_slot` decodes ServerActivateSlotInternal's bar
  (a5: F2 -> "equipping the building tool for BuildingItemData_Floor"); the building tool is DefaultBuildingTool_C (edit tool
  DefaultEditingTool_C) on channel 3990/3991. ServerCreateBuildingActor (PC 155: BuildingClassData{class,prev,upgrade},
  Vector_NetQuantize10, Rotator, bMirrored) spawns the PBWA_* blueprint (all 99 classes in data/building-pieces-1.8.1.json, guids
  13001+6k) at the place and yaw (new `actor_bunch_spawned` writes the spawn rotation), 10 of its material unless the admin build
  flag is on; ServerEditBuildingActor (160) replaces the piece; Begin/EndEditing (148/162) tracked. Placed-piece property handles
  worked out from the class dump (not yet sent): bPlayerPlaced 27, Team 35, ResourceType 42, bMirrored 43, EditingPlayer 50.
  Test `building_rpcs_decode_into_a_piece_a_place_and_a_turn`. `RETRORA_GS_START_MATS=n` starts with n of each material.
- **Open:** a5 and a6 (admin) both lost the game window (a clean WM_CLOSE, "Request Window 'Fortnite ' being destroyed", no
  crash) a few seconds after F2. a7 repeats it as a non-admin to tell the panel from the building tool apart.
- **Website:** retrora.org/portal/ (deploy/site/portal/index.html, mine): sign up / log in against api.retrora.org (its CORS is
  open), then every season Pre-Season..Winterfest 2023 with an honest status. The main page has a "Play in browser: sign up /
  log in" button (the live index was patched, not replaced: the other agent's local index points its button at /play/game.html,
  which is not deployed). deploy/nginx-retrora.conf has the play.retrora.org block; it needs a DNS A record "play" first.
- **HUD placement:** the HUD is the build's own UMG, drawn by the client from its own paks; the server never moves it, so each
  version shows its own layout (1.8.1: health and shield bottom centre above the quick bar, as in every a-run screenshot).


## Space Bunny: 2026-10-09 - Roblox launch safety, OT runtime proof, console platform groundwork

- Roblox now has an explicit launch gate for all four detected flavours. Roblox.exe, RobloxApp.exe and RobloxApp_client.exe continue only after their runtime and selected Retrora endpoint pass; RobloxPlayerBeta.exe is refused because AppSettings.xml does not redirect its service hosts and starting it would contact Roblox. The launcher calls that gate before spawning.
- Port selection remains derived from RETRORA_ROBLOX_SPLIT and RETRORA_ROBLOX_BIND. Tests cover unsplit 8455, split default 8470, a configured bind, and rejection of a 200 response from the wrong service.
- OT 0.6.5 runtime supply is verified without changing the install: seven runtime_32bit_tests pass, including a donor supplied as its executable and all six x86 files. The ignored real-install probe found all six beside the only x86 donor executable. No DLL was copied.
- catalog::Platform now has Pc, Ps5 and Switch. Parsing accepts WIN/XB1 as Pc, PS4/PS5 as Ps5, and SWITCH as Switch; the target-family aliases are pinned by parses_service_platform_strings. No console build or patching support was added.
- Claude request: server/src/og.rs should accept PS5 and SWITCH anywhere it currently validates WIN/PS4/XB1 platform strings, while retaining the original incoming platform value in responses that echo it.
- Claude request: src/main.rs scan_dir owns M11. Add a canonical-path visited set before descending junctions so the Build 2.1.0 junction is followed exactly once and junction loops terminate.


### Web lane, 2026-10-09: WebGPU island terrain (webport milestone 1) and Remote Play phase 1 core

- **webport milestone 1 works in a browser.** New `webport/src/terrain.rs` (pure: reads the RHM1 height map exactly as
  `server/src/heightmap.rs` does, builds one vertex per cell + two triangles per square, water flat at the lowest land, fly camera
  in Unreal's frame with reversed infinite depth) and `webport/src/gpu.rs` (wasm32 only: wgpu 30, WebGPU backend only, exported
  `start_terrain(canvas_id, data_url, hud_id)`). Host page `webport/index.html`; the data URL is `?data=...` (default
  `../data/heights-1.8.1.bin`), nothing from Epic is bundled. Controls: click for pointer lock, WASD, Space/E up, Q/C down, Shift fast.
- Seen live in Cursor's browser (Chromium, WebGPU): the whole island drawn at ~118 fps at 1920x1080; a non-height-map URL shows
  "not a height map (no RHM1 header)". Orientation is Unreal's (yaw 0 = +x, +y to the right); not yet compared against the game's view.
- Build: in `webport`, `cargo build --release --target wasm32-unknown-unknown`, then
  `wasm-bindgen --target web --out-dir pkg <target dir>\wasm32-unknown-unknown\release\retrora_web.wasm` (CLI 0.2.127 is installed
  and matches the pinned crate). In the agent sandbox CARGO_TARGET_DIR points at a temp cache, so the .wasm is there, not in
  `webport\target`. Serve the repo root (`python -m http.server 8770 --bind 127.0.0.1`) and open
  `http://127.0.0.1:8770/webport/index.html`. `cargo test --lib` in webport: 10 terrain tests pass natively.
- wgpu / js-sys / web-sys / wasm-bindgen-futures are wasm32-only dependencies of webport (its own workspace) and resolve against the
  pinned wasm-bindgen 0.2.127. `deploy/site/web/pkg` (the WebGL page) was NOT rebuilt; rebuilding it from this crate would now also
  carry the WebGPU code (~554 KB wasm after wasm-bindgen).
- `webport/.gitignore` ignores target/, pkg/ and data/ (data/ holds files extracted from a 1.8.1 install; never commit or upload them).
- **Remote Play phase 1 core: `src/remoteplay.rs`, NOT wired in** (needs `mod remoteplay;` in src/main.rs, Claude's file). Contains:
  off-by-default `RemotePlaySettings`, `may_connect` (only the account signed in on this PC), signalling types for
  `POST /api/v1/play/offer` and `GET /api/v1/play/answer` (`PlayOffer`, `PlayOfferAccepted`, `PlayAnswer` tagged by `status`), the
  data-channel input protocol (`{"t":"key|move|button|wheel|pad|release", ...}` -> `InputMessage`), `InputTranslator` (scancode
  SendInput records, gamepad diffing, release-all on stop), a Win32 `SendInputSink` that refuses unless the game window is in front,
  and capture/encode/WebRTC as traits with a `NotBuilt` stub. 17 unit tests pass (compiled in a throwaway crate with the root
  Cargo.lock; the launcher suite was not run because the module is not in its build yet). The server endpoints do not exist yet.

## Space Bunny, 2026-10-09: F1 and remaining offline M/N lane

- F1 and M3 are complete in `download.rs`: bounded queue, cooperative pause/resume/cancel, resumable partials, archive magic, size disagreement reporting, mirror health, speed/ETA, custom install root, and explicit archive retention/deletion APIs. The focused module run passed 29 tests, including loopback ranged HTTP tests.
- M7, N7 and N8 are complete as handoff text in `docs/notes-spacebunny.md`. Stale duplicate boxes for 0.6.5 adoption and Python long paths are reconciled; AppSettings is complete because the launch gate now refuses the modern client that cannot be redirected.
- M1, M2 and M4 still need `src/main.rs` UI wiring to the new manager APIs. M5/M6 are blocked because the recorded D: Season 2 folder is currently empty. `roblox::ensure_runtime` remains intentionally unwired because it would download `vcredist_x86.exe` without approval.


### Claude, 2026-10-09 (later): placed-piece props, projectile ammo, Everything-shop sort; F2/streamed-chest/Vivox notes

- **Placed building pieces now carry their own replicated props** (`gameserver::piece_props`): bPlayerPlaced 27, Team 35
  (EFortTeam = the player's team 3, 7 bits), bMirrored 43, EditingPlayer 50 (none), on top of the simulated-proxy roles, handles
  ascending. ResourceType 42 is opt-in (`RETRORA_GS_PIECE_RESOURCE`, width `RETRORA_GS_RESOURCE_BITS` default 3) because its enum
  width is not confirmed against a live RepLayout trace. `RETRORA_GS_NO_PIECE_PROPS=1` reverts to roles only. Test
  `a_placed_piece_carries_the_build_properties_in_order`. NOT verified live.
- **Projectile weapons** (rocket/grenade launchers, zapper, snipers; GA_Ranged_GenericProjectile*): `WeaponDef.projectile` is set
  from the fire-ability name. A projectile weapon sends no SingleTargetHit, so its shot is counted on the ability activation
  (`fire_projectile`, called from ServerTryActivateAbility 47 and the no-hit ability batch): the magazine drops and AmmoCount 25 goes
  out. Impact/splash damage is NOT modelled (the projectile's hit is not reported to the server). Test
  `projectile_weapons_are_flagged_and_hitscan_ones_are_not`. NOT verified live.
- **Everything shop mode sorted and trimmed** (`og::sort_everything_shelf`, used by `Shop::All`): outfits, back blings, gliders,
  pickaxes, emotes, music, banners, in that order; within a type the art-bearing cards lead, then rarer first, then by name; dups
  dropped; capped at `RETRORA_SHOP_ALL_MAX` (default 60). Season 1 has 42 items so nothing is cut today; the cap matters once later
  seasons are added. Test `the_everything_shelf_is_grouped_sorted_and_deduped`.
- **F2 window close (a7 not run):** the log line is the GAME window ("Fortnite ") being destroyed, i.e. the client quits cleanly,
  not a replication crash. a7 (non-admin: F2 builds a floor, no panel) is still the test that tells the two candidates apart:
  (1) the admin panel's web-view calls `SetForegroundWindow` on an exclusive-fullscreen UE4 client (helper `web_popup_proc`,
  PANEL_MODE branch) - a foreground steal on exclusive fullscreen can make the game exit; (2) the floor build itself (for everyone).
  No server path sends ClientReturnToMainMenu (41) except match end / the panel's "win" action, so an accidental quit is more likely
  client-side focus than a server RPC. Needs the live a7 run + the UE log.
- **Chests/ammo boxes inside foundation-streamed buildings (not done):** `tools/map_actors.py` emits per-foundation `instances`
  but a streamed-level container needs its NetGUID to name the level-instance package
  `/Temp<pkg>_<N>.<...>:PersistentLevel.<ActorName>`; the tool does not yet emit the per-container actor name within its sublevel,
  and the server's `search_container` only opens always-loaded containers as static actors. Next: map_actors emits (foundation
  index, container actor name, kind) for streamed levels; the server builds the /Temp static ref from the same LevelToStream string
  it already streams. Needs live verification.
- **Vivox conference roster NOTIFYs (not done):** `voice.rs` acks NOTIFY and the rest but sends none. The participant/speaking
  roster the SDK draws needs Vivox's own NOTIFY event-package body, whose exact wire format is not in `docs/vivox-research.md` and is
  not safe to guess; it must be read from `vivoxsdk_x64.dll` strings or captured with the planned SDK harness (`tools/voice-probe`).
  Left unimplemented rather than shipped wrong.
- Suites: server 357 passed / 1 ignored (was 354); launcher only server files were touched. Long evidence in
  `docs/notes-claude.md`.


### Web lane, 2026-10-09 (later): site-hosted game files

- Owner decision: no Remote Play (src/remoteplay.rs reverted by the owner, cdb94ce). The site hosts the game files and the WebGPU
  engine range-reads them, like fortniteog.lol.
- **Range reader** `webport/src/remote.rs`: `open_paks(base, use_browser_cache)` reads `<base>/manifest.json`, then per pak the last
  64 bytes (footer) and the index range, into `Library`; `PakSource.package(path)` fetches only that package's spans. In-memory span
  cache (256 MB) plus the browser Cache API (`retrora-paks-<build>`). A server answering 200 to a Range request is refused and the
  fetch aborted ("ignored the Range header ... the request was cancelled"), checked live: the server log shows the 4.66 GB body cut off.
- **Measured locally (real 1.8.1 paks, 5 files, 18,357,973,936 bytes):** library ready = 10 requests, 36,264,090 bytes (the five
  indexes are 20.6 + 6.3 + 3.5 + 4.7 + 1.2 MB) in ~1.4 s; first asset (minimap 2048x2048, .uasset 852 B + .uexp 2,097,476 B) =
  2 more requests, 2,098,328 bytes. Total 38,362,418 bytes = 0.209% of the hosted bytes, all 206. Second visit: 0 requests, 12
  browser-cache hits. 115,431 packages, 109 map levels listed.
- **Page** `webport/index.html` (copied with the wasm by `webport/build.ps1` to `deploy/site/play/engine/`): `?files=<url>` (default
  https://files.retrora.org/1.8.1/), `?cache=0`, `?data=<heights url>`. Terrain from `<files>/heights-1.8.1.bin`, else
  `../data/heights-1.8.1.bin`; then the hosted paks: library list + the real minimap draped on the terrain (aligned with the coast).
  If the hosted files fail, the baked terrain stays up and the panel says why.
- **Tools:** `webport/examples/manifest.rs` (reads only each pak's footer; `--sha256` optional; skips non-.pak such as .pak.orig),
  `webport/examples/rangeserve.rs` (local static server with Range, CORS, CORP, `--isolate` for COOP/COEP, `--ignore-range` to test
  the failure path). python http.server has no Range support; do not use it for paks.
- **Owner steps (not done by the agent):** DNS A record `files` -> 169.58.174.96; certbot `--expand` adding `-d files.retrora.org`;
  copy `deploy/nginx-gamefiles.conf` to the VPS nginx config, `nginx -t`, reload; run `deploy/upload-gamefiles.ps1` (`-DryRun`
  first; it uploads manifest.json last and checks a 206 at the end); deploy `deploy/site/play/engine/`. nginx config NOT tested
  (no nginx here). Nothing was uploaded or deployed.

---

## Claude 2026-10-09: cross-lane requests (A1/A2/A3) and a live sweep

Offline, with tests, committed (my files only, no push):

- **A1 og.rs platform strings** (commit fbf7d61): `platform_of` now maps `PS5` -> `PS5` and `SWITCH`/`NX` -> `Switch`
  alongside WIN/PS4/XB1, matching the new `Platform` enum in `src/catalog.rs`. Test
  `a_grant_names_the_platform_the_client_compares` extended with PS5/XB1/switch/SWITCH rows. `try_play_on_platform`
  already answers plain `true` for every platform, so no change there.
- **A2 scan dedup** (commit e302a85): `ScanBudget` grew a `visited_paths` set of canonicalised paths; `scan_dir`
  inserts the canonical path first and returns early if already seen, so a junction or symlink that points back into
  the tree is followed once, never looped. Test `the_scan_follows_a_junction_once` builds a real `mklink /J` loop and
  asserts only the three real directories are visited.
- **A3 download manager wiring** (commit e302a85): the Browse page now drives `download::Manager` instead of the old
  one-shot `download::install`. `start_download` enqueues; `pump_downloads` folds finished jobs into the library and
  still runs `session::patch_after_install` so a managed install is host-patched exactly as the old path was (the
  manager's own pipeline only validates bitness, it does not patch). Each catalogue row shows live state plus
  Pause/Resume/Cancel/Retry; a Downloads box on the same page carries the keep-archive toggle and the on-disk archive
  list with Delete. Keep-archive is persisted in `<data>/downloads.json`; because `Manager` fixes retention at
  construction, toggling it rebuilds the manager. Tests `the_keep_archive_choice_reads_back_from_its_document` and
  `the_keep_archive_choice_picks_the_retention`.

Suites after the above: launcher 479 passed / 0 failed / 25 ignored; server 357 passed / 0 failed / 1 ignored.

Live sweep (`tools\sweep.ps1 -Builds 1.7.2,1.8.1,1.11,3.6,4.5 -Watch 90`, debug server + release probe built into the
real `target\`; lock acquired per build and released by cycle.ps1):

| build | aborted login | lobby map | AV | log lines |
|---|---|---|---|---|
| 1.7.2 | true | loaded | 0 | 104 |
| 1.8.1 | true | loaded | 0 | 115 |
| 1.11  | true | loaded | 0 | 110 |
| 3.6   | true | loaded | 0 | 296 |
| 4.5   | false | loaded | 0 | 236 |

- **No crashes anywhere** (0 EXCEPTION_ACCESS_VIOLATION on all five) and the lobby map loads on all five, so host
  patching works across the set: the 401 comes from OUR server, not Epic's 1015.
- The four `aborted login: true` rows are all `errorcode=18031 invalid_account_credentials` (LoginResult=13), i.e. the
  server DB password for the test account does not match what the launcher sends on this machine. This is the state
  already written up above (HitBoyXx23 / Admin!2026 refused): an account-state issue, reproducible, independent of the
  A1/A2/A3 changes (none touch auth). Fixing it needs the owner's real password via `retrora-server set-password`.
  Setting `RETRORA_TEST_PASSWORD=Admin!2026` makes it worse, since that password is refused; cleared it and the saved
  login still fails the same way, so it is the stored password, not the env. 4.5 reached the lobby with a clean login
  (likely a cached token).
- **Not done (needs interactive gameplay or a multi-session trace the login gate cannot drive):** place-a-floor
  screenshot for the building-piece props, the a7 non-admin F2 window-close isolation, the 1.7.2 helper net-trace +
  RepLayout dump + per-build handle tables, and the 0.6.5 STW profile run.


### Web lane, 2026-10-09 (browser game at /play/, streaming world, WebGL2, touch, match bridge)

- /play/ is the game itself (owner decision). webport/build.ps1 writes index.html, pkg/ (WebGPU, 0.8 MB wasm) and
  pkg-gl/ (WebGL2, 4.1 MB) into deploy/site/play/ and stamps __BUILD__ with the first 12 hex of the WebGPU wasm SHA-256.
  Current build 5b895bdb0ed7. Files default to /gamefiles/1.8.1/ (manifest.json and heights-1.8.1.bin must sit next to
  the paks). Sign-in gate reads retrora.access/refresh/user, checks api.retrora.org/api/v1/me, refreshes once, else
  sends to /portal/?next=. ?auth=0 works only on 127.0.0.1/localhost.
- Streamed world: meshes, materials and textures by distance under a 1.5 GB budget with LOD and eviction. Local
  rangeserve test at the default start: first frame 1.2 s, first mesh 4.0 s, 141 MB fetched in 15 s, 120 fps (WebGPU);
  WebGL2 first frame 0.7 s, 110 fps. Near (-1500,-4500) the first mesh takes 10 s (WebGPU) / 16 s (WebGL2) cold.
- Match bridge: protocol in webport/src/bridge.rs, design and the server work in docs/web-match-bridge.md. Matches are
  per Conn in gameserver.rs today, so the Claude lane must add a shared match, a multi-player Bots::tick, and a WebSocket
  on 127.0.0.1:7790 proxied at /match/. Until then: cargo run --release --example mockbridge, then
  /play/?auth=0&bridge=ws://127.0.0.1:8790/ shows 24 bots, chests, pickups, the storm wall and a kill feed.
- Commits 9d3105a, 2a05a3e, dda53ce, bc6159a. Nothing pushed or deployed.

### Claude (session 6c036533), 2026-10-09 evening: web findings for the web lane; ducki67 review

For the web lane (I stopped editing webport/ when I saw it was being reworked; my scene.rs / skeletal.rs are referenced by its
lib.rs - keep or replace as you see fit):
- **Skeletal mesh, 1.8.1 cooked (webport/src/skeletal.rs, verified on SK_M_Med_Soldier_04_ATH and SK_M_MED_Head_01_ATH):**
  after the tagged props: UObject guid flag (i32), strip flags (2), ImportedBounds (28), materials (i32 count; each: material
  index i32, slot FName, UV channel data 24 bytes), RefSkeleton bones (FName + parent i32), ref pose (count + 40-byte FTransforms:
  quat, translation, scale), name->index map. LOD models: count, strip flags (2), sections (each: **strip flags u16 first, then
  MaterialIndex u16**, BaseIndex, NumTriangles, sort u8, disabled i32, cloth section i16, cloth LOD u8, recompute-tangent i32,
  cast-shadow i32, BaseVertexIndex, BoneMap u16[], NumVertices, MaxBoneInfluences, 16 bytes cloth), index container (size u8 +
  bulk), ActiveBoneIndices u16[], legacy chunks (0), Size, RequiredBones u16[], MeshToImportVertexMap i32[], MaxImportVertex,
  LOD tex-coord count, vertex buffer (strip 2, NumTexCoords, full-UV flag, extension, origin, bulk of 24-byte vertices: tangentX,
  tangentZ (normal), position, half UV), skin weights (strip 2, extra-influences flag i32, count, bulk of 16 bytes: 8 section-local
  bone indices then 8 weights summing to 255).
- **The default outfit**: CustomCharacterPart assets CP_005_Athena_Body (SkeletalMesh + MaterialOverrides: slot 0 ->
  M_Med_Soldier_04_CAU_BR01, whose textures come from its Parent) and M_Med_Soldier_Head_01_ATH (SkeletalMesh
  SK_M_MED_Head_01_ATH). Material slot "M_Athena_InvisibleGrenades" is hidden. The head's 40 bones map onto the body skeleton by
  name. Texture alpha is NOT transparency on characters/buildings (masks): cut out only foliage.
- **Static meshes**: Fortnite's cook drops MaterialInterface from StaticMaterials; the mesh's material imports in order stand in.
  A material instance's diffuse = its Texture2D import named *_D (else Diffuse/BaseColor/Albedo), else its Parent's. Building
  pieces take their wall texture from the actor's TextureData (BuildingTextureData.Diffuse). Foundations' own mesh is the editor
  grid: skip it. Island scene (deploy/site/web, retrora.org/web/): 54,817 placements, 1,218 meshes, 529 textures (128 px) from 40
  map levels + 5 rounds of streamed/blueprint/material packages.
- **Real loading screen**: /Game/UI/Foundation/Textures/LoadingScreens/FORT_Load_BattleRoyale (alpha: draw over Fortnite blue);
  Burbank fonts are raw .otf files in the paks (/Game/Slate/Fonts/BurbankBigCondensed-Black.otf etc.) -> FontFace.
- Controller support in retrora.org/web/ (Gamepad API). /web/ needs the player's own folder; /play/ is the owner's chosen game
  page (site-hosted files) - the portal still links /web/ until /play/'s engine is deployed.

**ducki67 review** (owner asked): docs/learned-from-ducki67.md. Main point: Boron/Erbium (BSD-3) runs the match INSIDE a real
Fortnite build, finding ~90 engine functions per build by string references; that is how the community covers Chapter 1 to S33.
Retrora's hand-written replication will not scale to every build by 2026-12-20; recommend an in-process host (the helper already
runs on the game thread and has a `?listen` host path) with string-reference finders, starting with a 1.8.1 spike.

## 2026-10-09 browser 1.8.1 at retrora.org/play/ (live test)

- /play/ build 23d23e2533b7 is deployed; /play/engine/ is gone (404). Backups of each replaced /play/ are in /root/play-backup-*.
- Live test passed: signed out /play/ goes to /portal/?next=/play/; sign-up lands on /play/; reload keeps the login; Sign out clears retrora.access/refresh/user and returns to the portal.
- Cold cache: library ready 3.7 s, first mesh 11.6 s, 24 requests in flight, textures arriving. Each range through Cloudflare takes ~1.7 s, so latency, not bandwidth, is the limit.
- Fixed in webport (commit 5d7208d): levels starved meshes (fair split of in-flight slots), 8 -> 24 in flight, package parts and pak indexes fetched concurrently, dropped ranges retried 3x, and finished fetches refill slots so a background tab keeps streaming.
- Test account webtest1009 was registered on the live API for this test; delete it if unwanted.
- Unrelated: nginx logs Permission denied on /opt/retrora-server/site/downloads/Retrora.exe and Retrora-linux-x86_64 (launcher downloads 403/404 live).

## 2026-10-09 platforms: Linux package, Mac and Xbox via the browser (web lane)

- Linux launcher rebuilt from the current tree on the VPS in /root/linux-build (scratch copy, not /opt/retrora-server/source). It embeds deploy/vps/og-chat.crt, copy it along. Needs glibc 2.38+ (Ubuntu 24.04, Debian 13, Fedora 39, Arch). Package: /root/linux-build/pkg/Retrora-linux-x86_64.tar.gz (11.7 MB: stripped 28.7 MB ELF, icon, .desktop, install.sh, uninstall.sh), install/uninstall and start-up (to window creation) checked headless.
- Home page (commit 050e5cb): Linux button -> /downloads/Retrora-linux-x86_64.tar.gz; "Xbox: play in Edge" and "Mac: play in browser" -> /portal/; "Mac app: coming soon" turns into "Download for Mac" by itself once /downloads/Retrora-macos.dmg answers 200. Windows link untouched.
- NOT DEPLOYED: the production deploy needs the owner's approval and the prompt expired twice. Until it is deployed the repo home page links a tarball the live site does not have. Deploy: back up index.html and downloads/Retrora-linux-x86_64 to /root/site-backup-<stamp>, install the tarball (644) and the stripped binary (755, replaces the Oct 5 one) from /root/linux-build/pkg into site/downloads as retrora:retrora, upload deploy/site/index.html, then curl each URL. Delete /root/linux-build afterwards.
- CI (commit 0c59875): .github/workflows/platform-builds.yml builds the Linux tarball (Ubuntu 22.04, glibc 2.35) and a universal Retrora.app in Retrora-macos.dmg (ad hoc signed, not notarised). Not pushed. It cannot build until Cargo.toml, Cargo.lock, build.rs, src/, assets/, helper/, server/ and deploy/vps/og-chat.crt are committed (only 64 files are tracked).
- Downloads permissions: Retrora.exe and Retrora-linux-x86_64 answer 200 again; the stat() Permission denied problem is gone.
- Live web test (account plattest1009, throwaway): home -> Play now -> /portal/ sign-up -> seasons -> Play in browser -> /play/. WebGPU first frame 1.64 s, first mesh 4.35 s; ?gl=1 WebGL2 first frame 5.51 s, first mesh 8.59 s, ~100 fps, no failed requests. Browser cache was partly warm.
- For the webport owner: no Gamepad API anywhere in webport/ (Xbox controller only moves Edge's cursor), and /play/ still shows a controls bar at the bottom, which the owner's rules say not to show.
## Certificate without a prompt (2026-10-09, cert agent)

The launcher no longer runs certutil and never touches the Windows certificate store. `auto_trust` is gone,
`session::ensure_certificate` only waits for `og-server.crt`, and `trust.rs` can only find and remove old Retrora
certificates (`O=Retrora, CN=127.0.0.1`) left by earlier versions (Account page: "Remove from Windows", shown only
while one is there).

**Mechanism.** 4.5 and 5.21 (UE 4.20, OpenSSL 1.0.2h, libcurl bVerifyPeer=true) import `CertOpenSystemStoreW` and
`CertEnumCertificatesInStore` from CRYPT32 and build their root list from Windows' ROOT store. 1.7.2, 1.8.1, 1.11 and
3.6 do not import them. The helper (`helper/`, installed as `xinput1_3.dll`) now hooks the exe's import of
`CertOpenSystemStoreW` in `DllMain`; for "ROOT" it returns a collection store holding a memory copy of Windows' roots
plus `%APPDATA%\Retrora\og-certs\og-server.crt` (or `RETRORA_CONFIG_DIR`). Windows' own copy of the current Retrora
certificate is left out of the copy, so the trust comes only from the helper. When the hook installs, the helper skips
all 1.8.1 features (they are for 1.8.1 only). `session::install_helper` now also installs it into 4.x+ builds;
preflight passes the certificate check when the helper is in place.

**Must be a collection store.** UE parses each root with `d2i_X509(.., &ctx->pbCertEncoded, ..)`, which moves the
pointer inside the context. A bare memory store frees that moved pointer: 4.5 crashed at SSL init with 0xC0000374.
Collection contexts are links and do not own the bytes, as with Windows' own system store.

**Evidence (RETRORA_ENDPOINT=127.0.0.1:8443, Retrora cert still in CurrentUser\Root but excluded by the helper):**
- 4.5 with `RETRORA_NO_CERT_TRUST=1` (control): 3x "SSL certificate problem", "Client auth request failed",
  "Enumeration of hotfix files failed", aborted login: true.
- 4.5 normal: 0 libcurl errors, hotfix DefaultGame.ini and DefaultEngine.ini downloaded from 127.0.0.1:8444, lobby map
  loaded. Then a server answer issue (versioncheck payload) and "No Autologin".
- 5.21 normal: 0 SSL/libcurl errors, no client auth failure; our server answers 401 token_verification_failed on
  versioncheck and the hotfix list (server lane).

Not this task: the default hosted endpoint is written into 4.5 as `eu.retrora` (host_patch lane). The hosted server's
certificate is not covered by the helper (it reads the local og-server.crt).

## 2026-10-09: RetroraSetup.exe, a branded Windows installer (installer/ crate)

Owner asked for "a setup thing". Built installer/, a standalone crate (own [workspace] and Cargo.lock, not a
workspace member) that produces RetroraSetup.exe: an eframe window with no Windows frame, the launcher palette
(src/theme.rs is reused via #[path]), ssets/logo.png decoded at build time, ssets/icon.ico and an asInvoker
manifest embedded with rc.exe. Pages: Welcome, Options (folder, default %LOCALAPPDATA%\Programs\Retrora, Browse,
Desktop / Start menu / Launch checkboxes), progress, Finished (Launch / Close). --uninstall shows a confirm page.

- Build: 	ools\build-installer.ps1 (release launcher + helper, then the installer with them embedded) writes
  dist\RetroraSetup.exe. -SkipLauncherBuild reuses the last release build. Set CARGO_TARGET_DIR per crate: the
  sandbox points it at a shared cache that other agents lock.
- Payload: Retrora.exe and the helper as etrora-helper.dll (the first name session::helper_dll looks for; it
  also keeps a xinput1_3.dll out of the launcher folder). etrora-server.exe is NOT included: the launcher
  defaults to the hosted services, so it is only needed for RETRORA_ENDPOINT=127.0.0.1 and the admin tab.
  Retrora-windows.zip (with the server) is still on the VPS, just no longer linked.
- Registry: HKCU\Software\Microsoft\Windows\CurrentVersion\Uninstall\Retrora with the standard values plus
  RetroraFiles and RetroraShortcuts (REG_MULTI_SZ). Uninstall removes only those files, the shortcuts it made and
  the key; it removes the folder only if empty. %APPDATA%\Retrora and %LOCALAPPDATA%\Retrora only with a tick.
- Upgrade: processes whose image path is inside the install folder are found by path; the user is asked, then
  WM_CLOSE, then TerminateProcess by PID. Never by image name.
- The uninstaller copies itself to %TEMP%\RetroraUninstall-<pid>.exe, reruns from there, and deletes that copy
  after exit. Silent mode: --silent [--dir X --no-desktop --no-start-menu --no-launch], --uninstall --silent.
- Tests: cargo test --manifest-path installer\Cargo.toml (24). Real run in %TEMP%\retrora-install-test: install,
  upgrade over a running process, GUI uninstall, silent install and uninstall; no files, keys or shortcuts left.
- Live: https://retrora.org/downloads/RetroraSetup.exe (38,220,288 bytes, sha256 5b687a9d...). Home page links
  changed in deploy/site/index.html and on the VPS (backup /root/site-backup-<stamp>/).
- Not signed: SmartScreen will warn on first run until there is a code-signing certificate (owner decision).
## 2026-10-10 Claude: match bridge server side is live

- `wss://retrora.org/match/` works. nginx `location = /match/` in `/etc/nginx/conf.d/retrora-acme.conf` proxies to
  `127.0.0.1:7790` (Upgrade headers, 3600 s timeouts). Backup: `/root/retrora-acme.conf.pre-match`.
- The socket lives in `server/src/webmatch.rs`, started from `gameserver::run` (turn off with `RETRORA_GS_WEB=0`,
  port `RETRORA_GS_WEB_PORT`, default 7790). JSON matches `webport/src/bridge.rs`, protocol 1.
- One shared match for up to 16 browser players plus bots (`RETRORA_GS_WEB_BOTS`, default 24, or the gameplay
  setting). 349 chest/ammo items from map actors. Storm, eliminations and `end` go to every tab; a finished or
  empty match resets.
- Join needs a real access token (same `signing.key` and DB as the API). A bad token gets
  `{"t":"error","reason":"sign in again"}` and a clean close. `RETRORA_GS_WEB_NOAUTH=1` is for local tests only.
- Moves faster than 2,500 units per 100 ms are dropped; more than 30 frames a second closes the socket.
- `bots.rs`: `Bots::tick` takes `&[Player]`; each bot targets the nearest visible player.
- VPS deploy: only `webmatch.rs`, `bots.rs`, `gameserver.rs` and `mod webmatch;` in `main.rs` were copied into
  `/opt/retrora-server/source`. The other agent's local `og.rs` / `cosmetics.rs` work is NOT on the VPS.
  Backups in `/root/backup-webmatch-20261010-034353/`. `heights-1.8.1.bin` copied into `/opt/retrora-server/data/`
  (bots need it there). Only `retrora-gameserver` was restarted; the other services pick up the new binary on their
  next restart.
- To try it: sign in on `/portal/`, then open `/play/?bridge=wss://retrora.org/match/` in two tabs.
- Not done yet: the real UDP client does not join the shared match (plan step 3); `Conn::start_bots` still
  makes its own match.

## 2026-10-10 Claude: 4.5 and 5.21 after TLS, what is fixed and what is left

Fixed in `server/src/og.rs` (server tests 382 green), checked with real clients (RETRORA_ENDPOINT=127.0.0.1:8443):

- **versioncheck v2.** Season 4+ asks `GET /fortnite/api/v2/versioncheck/Windows`. There was no route, so it fell
  to the bare-origin GET (`profile_document`): 4.5 read that 200 as a privilege payload ("Payload missing required
  field"), 5.21 got its 401. Routes `/api/v2/versioncheck` and `/api/v2/versioncheck/{platform}` added.
- **A port inside the path (5.21).** 5.21 sends `/////:8444/////fortnite/api/...` (its own log prints a clean URL;
  only the server log shows it). `dispatch` now drops a leading `/:<digits>` segment after collapsing slashes
  (`without_port_segment`). Before this, the 5.21 hotfix list also fell to the bare origin and came back 401
  ("Enumeration of hotfix files failed").
- Result: 4.5 and 5.21 both log `CheckComplete UpdateSuccess`, hotfix ini files downloaded, no 401.

Still open (not server bugs):

- **"No Autologin" on 4.5 and 5.21** with the launcher's arguments. `launch.rs::names_its_own_auth_type` leaves out
  `-AUTH_TYPE=epic` for 4.x+. In today's runs that gives "No Autologin" on both; with `RETRORA_TEST_ARGS=-AUTH_TYPE=epic`
  5.21 logs "Autologin started" and sends the login. Launch lane (Space Bunny): 5.21 needs `-AUTH_TYPE=epic`;
  4.5 should be re-checked the same way. 5.21's exe has the string "AutoLogin missing AUTH_TYPE=<type>.".
- **5.21 login goes to Epic.** `OnlineIdentityMcp` has no code config in 5.21 ("Relying on INI"), so its host
  comes from the packaged Engine.ini, not the exe. The HTTP retry system then swaps the host for
  `account-public-service-prod03.ol.epicgames.com` and keeps our port: libcurl connects to Epic's IP on 8443
  ("Retry exhausted on https://account-public-service-prod03.ol.epicgames.com:8443/account/api/oauth/token").
  Tried and NOT working (all reverted): hotfix `[OnlineSubsystemMcp.OnlineIdentityMcp] Domain=127.0.0.1:8443`
  (changes the logged URL only), `!AltDomains=ClearArray`, `AltDomains=127.0.0.1` in the saved
  `%LOCALAPPDATA%\FortniteGame\Saved\Config\WindowsClient\Engine.ini` (restored to the original afterwards).
  Likely way forward: the in-game helper (already loaded in 4.x+) resolves `*.epicgames.com` to the endpoint
  (hook the exe's `getaddrinfo` import, like the `CertOpenSystemStoreW` hook), plus `*.ol.epicgames.com` /
  `*.ak.epicgames.com` in the og certificate's SAN so hostname checks pass. Same cause probably explains 4.5
  calling `account-public-service-prod.ak.epicgames.com`.
- 5.21 also logs `VerifyProfileToken: ... login missing` then "Requesting close: app environment code 4" one
  second after the login starts; that is the no-login case, expected to go once sign-in works.

Notes for testing:

- `launch_and_report_the_login` does NOT start its own services when something already listens on 8443. An
  orphaned `retrora-server og` from an earlier run (PID 47516 today, stopped with the owner's yes) silently made
  every run test old code.
- A hand-started `og` needs the launcher's env (`RETRORA_OG_CERT_DIR=%APPDATA%\Retrora\og-certs`,
  `RETRORA_DATA=%APPDATA%\Retrora`, `RETRORA_OG_CONTENT_HTTP=8455`, `RETRORA_OODLE_OFF=1`), else 4.x/5.x refuse
  the certificate (UnknownCA) and the account DB is a different one.
- Shipping builds ignore `-LogCmds` and `-ini:` overrides; libcurl only prints on failure.
- C: was full (0 GB) and broke builds. With the owner's yes these were deleted: `target\debug`,
  `%TEMP%\cursor-sandbox-cache`, `retrora-hosted-target`, `retrora-sb-target`, `github-app-browser-previews`.
- When nothing listens, the launch test starts `target\release\retrora-server.exe` (beside the launcher first),
  not the debug build, so these fixes reach launcher-driven runs only after a release build. That file is held
  by the running game server (PID 35204, not mine) and was not rebuilt.
- The 1.8.1 gate currently ends at `invalid_account_credentials` for the default test user (in the client logs
  since at least 2026-10-09 15:39, before these changes): the owner's test-account password item.

## 2026-10-10 Claude: browser 1.8.1 front end, controller, F2, online protocol 2, official meshes

Owner asked for full 1.8.1 in the browser: loading screen, login, BR + STW select, lobby with Ready Up, Esc menu,
F2 menu, controller. Owner decisions: STW shown as coming soon; Ready Up = online match with offline fallback;
Claude took over webport/ (AGENTS.md updated); official 1.8.1 content only, no invented art.

Commits dcb5cb4 (web lane WIP as left), d74a5e8, 9960c68, d63da60, 8e038e1, 111fc96. Not pushed, not deployed.

- Front end (webport/index.html + new webport/frontend.js): boot -> login -> mode select -> lobby -> matchmaking ->
  match loading -> match -> Esc menu / F2 / end -> lobby. Pictures from the paks: FORT_Load_BattleRoyale (its black
  side keyed out over Fortnite blue), T_BattleRoyaleKeyArt (BR tile, login backdrop), FORT_Load_Atlas (STW tile),
  T-Logo-Wordmark-1024x256; Burbank .otf fonts via PakSource::file. Login posts /api/v1/auth/login, keeps
  retrora.access/refresh/user. ?api= and ?match= only on localhost. retrora.tick() runs one page frame for tests in a
  background tab (no animation frames there).
- Controller: src/pad.rs (tested), Start = menu, View = map, d-pad/stick + A/B drive every menu. Right click / LT aim.
- F2: only when /api/v1/me says is_admin. Offline Game::admin; online the server re-checks the account.
  Teleports use POIs read off the build's minimap (MAP frame). The PC panel's POI coordinates do NOT match this frame
  (its "Moisty Mire" lands west of Greasy Grove) - check them before trusting the PC teleports.
- Protocol 2: webport/src/protocol.rs is the one definition; server includes it and webport/src/weapons.rs with
  #[path] in server/src/main.rs (main.rs is untracked; the two `mod` lines must be kept). Server decides shots, loot,
  admin. Fixed: building chests used level-local positions (now instances), refused moves no longer save up allowance
  (the client is sent back), joins close 8 s before the drop ends, a missing signing.key refuses joins instead of
  making a new one, and the match clock starts when the match is made (before, a match made minutes after server start
  had its bus already gone). mockbridge example removed.
- Verified locally: real login, admin vs non-admin F2, online join -> lobby wait for the bus -> match (server log:
  "webplayer joined the browser match as 1000"). Two-tab shooting not yet tried in a browser (covered by server tests).
- Meshes (111fc96): bus, chests, ammo crates, default character from the paks, boxes until loaded. NOT seen on screen
  yet: the owner stopped the local preview servers before the check. Yaw offsets (CHARACTER_YAW in bridge.rs) may need
  turning; characters are in reference pose (no animation yet).
- Materials: Kind::Material now fetches only small exports (like levels); broadleaf tree leaves still render grey.
- fortniteog.lol (owner asked): it runs the real 1.8 client UI in wasm (fortnite_web_bg.wasm, worker pool, VFS,
  files from a Cloudflare worker). No source, licence or credits published; Claude did not download or rehost it.
  Owner chose: official assets in our engine first, then a real-client-in-wasm research spike.
- Deploy still needs the owner's yes: build.ps1 into deploy/site/play, then the server with protocol 2 (old pages
  speak protocol 1 and get "reload the page").


## 2026-10-10 (Claude): docs reorganised, browser lobby and polish

- Owner asked for fewer, current docs. Deleted (owner approved): HANDOFF-WEB.md, the handoff/ folder (8 files),
  handoff-gpt5.6-6-6.1.md, HANDOFF-HISTORY.md. Merged verbatim into docs/research-servers-and-voice.md, then deleted:
  docs/match-plan.md, docs/gameserver-plan.md, docs/research-nova.md, docs/vivox-research.md (code comments that
  pointed at them now point at the merged file). New: WEBPORT.md (rewritten: the browser 1.8.1, the Remote Play plan
  is gone), docs/web-assets-1.8.1.md (every official asset and string the browser uses), docs/site-and-deploy.md
  (owner rules, site, VPS, a deploy that also uploads frontend.js and map-actors-1.8.1.json), docs/web-match-bridge.md
  (protocol 2).
- Owner change: /play/ has its own login screen now (the old rule was "sign-in only at /portal/").
- The exact 1.8.1 lobby is Frontend_Lobby_Halloween: Frontend_Lobby's LobbySelect ships as FortniteLobby::NewEnumerator1,
  which the enum names "Halloween". The browser streams that level (shifted 300,000 north) through the Frontend_Lobby
  party camera.
- Browser polish: foliage gradient tint (grey canopies), lake water, 512 textures, ground plates that stream in late
  lift you, no stand-in boxes, weapon pickups as their models, FText strings read from widgets, Game.locres decoded.

Open issues carried over from handoff/OPEN-ISSUES.md when it was deleted:

## Waiting on the owner

- **Test account password.** Real-client logins on 1.7.2, 1.8.1, 1.11 and 3.6 fail with
  `errorcode=18031 invalid_account_credentials` because the test account's password in the server DB does not match.
  Fix: the owner runs `retrora-server set-password` with their real password. Do not guess or reset it.
- **Throwaway account `webtest1009`** on the live site, made for automated tests. Delete if unwanted.
- **Push to GitHub.** Many local commits are not pushed. Ask before pushing.
- **Old Retrora certificates in Windows.** `CurrentUser\Root` still holds two `O=Retrora, CN=127.0.0.1` certificates
  (thumbprints `7E59BC90...` and `C0ED28FA...`) from the old certutil setup. They are no longer needed; the Account page
  shows "Remove from Windows" while they are there (Windows asks to confirm). Left in place for the owner to decide.
- **Code signing for RetroraSetup.exe.** The installer is unsigned, so Windows SmartScreen shows "Windows protected
  your PC" on first run (More info, Run anyway). Only a code-signing certificate removes that.
- **Local services in the installer.** `RetroraSetup.exe` ships the launcher and the helper, not `retrora-server.exe`,
  because the launcher defaults to the hosted services. Running local services (`RETRORA_ENDPOINT=127.0.0.1`) or the
  admin tab from an installed copy needs the server beside it; `Retrora-windows.zip` still has it but is no longer
  linked from the home page. Add it to the payload in `tools/build-installer.ps1` if wanted.

## Known problems

- **Slow full load in the browser.** First mesh in about 12 s, but the whole area takes minutes because every Range read
  costs about 1.7 s through Cloudflare. Fix idea: one compact combined index per build, coalesced ranges, maybe a
  pre-baked bundle of the meshes near the bus path.
- **No multiplayer in the browser yet.** Needs the server bridge (`docs/web-match-bridge.md`): a shared match in
  `server/src/webmatch.rs`, `Bots::tick` over several players, `gameserver.rs` changes, a WebSocket on 127.0.0.1:7790
  checking tokens with `auth::Keys::verify`, and an nginx `location /match/` proxy. Claude lane.
- **Interactive-only checks still open** (need a person playing): building-piece placement screenshot, the a7 F2
  window-close test, the 1.7.2 RepLayout dump, the 0.6.5 Save the World run.
- **Cloudflare drops about 1 in 200 range requests.** Now retried up to 3 times; watch for errors in the F3 overlay.
- **Hosted endpoint truncated in 4.5.** With the default endpoint (`eu.retrora.org`) the 4.5 client calls
  `https://eu.retrora` (does not resolve) and Epic's real `account-public-service-prod.ak.epicgames.com`. Host patch
  lane (`host_patch.rs`). Local tests need `RETRORA_ENDPOINT=127.0.0.1:8443`.
- **4.5 / 5.21 after the certificate stage.** 4.5: `GetUserPrivilege ... Payload missing required field` on
  `versioncheck`, then `No Autologin`. 5.21: `401 token_verification_failed` on `versioncheck` and the hotfix list.
  Both are server answers (TLS works); server lane.
- **Server tests:** `og::tests::the_banner_data_loads_and_everyone_holds_the_standard_ones` and
  `the_founders_pack_is_the_founder_glider_umbrella_and_banners` fail ("season mode holds no extra outfits") with the
  uncommitted `og.rs` work in progress.

