# Research: game servers, matches and voice

The four research notes that were separate files (`match-plan.md`, `gameserver-plan.md`, `research-nova.md`,
`vivox-research.md`), merged on 2026-10-10 at the owner's request, unchanged below. Each section is a record of what
was measured at the time; `HANDOFF.md` has what changed since.

---

<!-- was docs/match-plan.md -->

## Real matches (plan and evidence, 2026-10-03)

Goal (user): matchmaking that is real, so people can play; 0.6.5 Save the World, 1.7.2 and 1.8+ fully working.

### Where we are (measured today, not assumed)
- Everything up to the game server works on 1.7.2 / 1.8.1: sign-in, lobby, locker, shop, banners, chat, party,
  and the whole matchmaking handshake. The client ends up "Ready" with the panel **"Matchmaking: Waiting for server..."**
  (screenshot 2026-10-03). The ticket (`GET .../matchmakingservice/ticket/player/<id>`), the queue WebSocket
  (`/matchmaking`: Connecting, Waiting, Queued, SessionAssignment, Play) and `GET /matchmaking/session/<id>` are served.
- After the `Play` message the client asks the backend for nothing further (no request for the session in 40+ s);
  with the socket kept open or closed it ends with `ServiceError`. So the "join" step is internal to the client and
  needs a reachable game server named by the session document, which does not exist.
- There is **no dedicated server** anywhere: none of the 7 installed builds ships one, and the Shipping client
  ignores `-server`, ignores a map on the command line (it always browses `Frontend`/`FortniteEntry`), and has no
  console (a backtick opens nothing).
- 0.6.5 Save the World is the same problem plus more: its Play button is greyed because the hero type in the
  profile is not understood (`Failed to serialize hero type from `, see `docs/profile-shapes.md`), and a mission
  needs a server just like a Battle Royale match.

### What a match needs
A process that runs the game rules (Battle Royale: lobby island, bus, drop, storm, building, 100 players; Save the
World: mission, husks, building) and speaks the engine's network protocol to the clients. Two ways to get one:

#### Route A: a game server written from scratch (Rust)
UDP netcode of UE 4.16 / 4.19 / 4.12 (handshake, bunch/channel layer, actor channels, property and RPC
replication matched to each build's class layout) plus the game logic of the mode. Very large (months), one build at
a time, nothing to copy (GPL reference only). Not recommended as the first step.

#### Route B: the client executable as the host (what community servers do) - recommended
The Shipping client already contains the server code (`AFortGameModeAthena`, the net driver, `?listen`,
`ServerTravel`, `IpNetDriver`, `PendingNetGame`: all present as strings). It cannot be told to host from outside
(no `-server`, no console, no map argument), so a small **in-process helper** has to ask the engine to open a map as
a listen server, then every other player's normal client joins it through the session document we serve.
Pieces:
1. **Find the engine entry points in each build's executable** (done for 1.8.1, see below).
2. A **native helper** (a small DLL, Rust `cdylib` or C) loaded into the game process by the launcher
   (`CreateRemoteThread` + `LoadLibraryW`, or a proxy DLL placed beside the exe so no injection is needed). It runs
   once the front end is up and calls the engine function that opens `Athena_Terrain?game=...FortGameModeAthena?listen`
   (for STW the mission map).
3. The **session document** (`GET /matchmaking/session/<id>`) names the host's address; `/matchmaking` hands the
   `Play` order; a host registers itself with the server (`POST` from the helper) so a second player is routed to it.
4. Then the long tail: bus/drop/storm logic runs on the host because it is the game's own code; what breaks is
   whatever the stripped client does not do without Epic's backend (spawn data, loot tiers, the playlist).
It changes memory of a process on the user's own PC. It is not an anti-cheat bypass (these 2016-2018 builds have none:
`-nobe`, no EAC), but it is the user's decision, so it is flagged here.

### Evidence for route B so far (1.8.1, CL 3729133; RVAs in `FortniteClient-Win64-Shipping.exe`, patched or not)
`tools/xrefs.py` (new; pefile + capstone, exact function bounds from `.pdata`) finds a function from a string it logs:
| function (probable) | found from the string | RVA | size |
|---|---|---|---|
| `UEngine::Browse` | `Browse: %s` | `0x24d5a00` | 2777 B |
| `UEngine::LoadMap` | `Failed to enter %s` | `0x21baf10` | 2077 B |
(`Listen failed` and `?listen` are referenced from data tables, not from code directly, so they are found by
following the function that uses the string table; next step.)

### Phases
- **M1 (analysis, no helper): entry points.** For each of 1.7.2, 1.8.1, 1.11, 3.6 (and 0.6.5) locate with `xrefs.py`:
  `UEngine::Browse`, `UEngine::LoadMap`, `UWorld::Listen`/the net driver start, `GEngine`, the `FURL` constructor,
  `UEngine::Exec` (the `open` command). Output: `data/engine-offsets-<build>.json` (RVA + how it was found + a byte
  signature that survives patching). Owner: Space Bunny (analysis) with Claude reviewing.
- **M2: the helper.** `helper/` crate: loads, waits for the front end, resolves `GEngine` and the world, calls
  `Exec("open <map>?listen")` (or Browse with a built FURL). Proof = the log shows `LogNet: Browse: ...?listen` then
  `Bringing World ... up for play` for `Athena_Terrain` and the process stays up. Owner: Claude.
- **M3: the join.** Second client joins by address; session document and `Play` routing; one host registry in the server.
- **M4: a Battle Royale match that can be played** (bus, drop, storm, victory), fixing what the stripped client lacks.
- **M5: Save the World mission**, then 0.6.5 (UE 4.12: its own offsets; its hero/profile problem first).
- **M6: the launcher button** "Host a match" / "Join".

### Honest expectations
M1-M2 are days of careful work and may hit a wall per build (an engine function inlined or a structure that differs).
M4/M5 are open-ended: nobody can promise a full match until M3 works. 0.6.5 Save the World needs its profile
(hero type) fixed independently of any server; that is a separate, smaller task and is next in my list.

### M2 progress, 2026-10-04 (Claude)
- `helper/src/lib.rs` now has host mode: only when the game is started with `-RetroraHost` or the environment variable `RETRORA_HOST=1` (set by the launcher); the single command it can ever run is the constant `HOST_COMMAND` (`open /Game/Athena/Maps/Athena_Terrain?listen`); no file, network or environment input can change it. Without the flag it does nothing at all.
- 1.8.1 facts found: `UEngine::Exec(this, UWorld*, const wchar_t* cmd, FOutputDevice&)` at RVA `0x24de010` (unique 31-byte signature, `EXEC_SIGNATURE`); it is the only function with an `OPEN` command handler beside the tiny FExec wrapper at `0x21a4a40`; its vtable slot is 355 of the vtable at RVA `0x481f828`. The shipping client has NO console and no `-ExecCmds` support (the string is absent).
- A permanent hook with a trampoline CRASHES the client within seconds (access violation; trampoline code has no unwind info). The one-shot variant (patch, on first call restore the original bytes, then run the command and the original call) is stable, but the game never calls `UEngine::Exec` while idle in the lobby, so the one-shot never fires.
- What is missing for M2: a way to run `Exec` on the game thread with the right `this` (GEngine). Options: (a) find the global `GEngine` (a static `UEngine*`; look for the RIP-relative global read at the top of functions that take no `this`, for example the Kismet `ExecuteConsoleCommand` path) and call `Exec` from a per-frame callback that already exists (our proxy `XInputGetState` is polled every frame on the game thread); (b) hook a function the lobby calls every frame and take the engine from it.
- Update (same day): `0x24de010` has exactly one direct caller (`0x2183a6e`, inside a function `0x21839c4-0x2183b1d` that is an Exec override for an object whose `this-0x28` is the owning UObject, so `0x24de010` is reached with an interface-adjusted pointer, not necessarily the UEngine). The `this` it needs is therefore not simply GEngine. Next step: disassemble the function at `0x1424e1350` (called with `rbx-0x28`) and the owners of the vtable at `0x481f828` to learn what object `0x24de010` really wants, or pick the engine's console entry that takes a plain `UWorld*` (`UKismetSystemLibrary::ExecuteConsoleCommand`) and drive it from `XInputGetState` (polled every frame on the game thread).

### M2 RESULT, 2026-10-04 (Claude): the helper can run a command in the game, and the client cannot host
**What now works (1.8.1, `helper/`, `RETRORA_HOST=1`):**
- The old hook crashed the game because its `jmp [rip+0]` patch left the four displacement bytes as nop filler (`0x90909090`), sending the jump to a wild address. Fixed (`install_exec_hook`).
- With the fix, `UEngine::Exec` is called once by the game at start with `STAT fps`; the detour captures `this` and `world` there (log: `this=0x... world=0x... cmd="STAT fps"`).
- The game's own `PeekMessageW` import is redirected through the helper (`hook_import`, an import-table change, no code patch), which gives a per-frame call on the game thread (the XInput poll happens once only: no controller). From it the helper runs `open /Game/Athena/Maps/Athena_Terrain?listen` through the captured `Exec`: `command returned 1`, the engine does `Browse`, loads `Athena_Terrain`, creates `Athena_GameMode_C`, adds the local player (`PostLogin`, player count 1, `Match State ... WaitingToStart`).
- Test: `RETRORA_HOST=1 RETRORA_HOST_DELAY=50 tools/run-direct.ps1 -Build 1.8.1 -Watch 100 -Extra "-log -forcelogflush"`, helper log in the build's `Binaries/Win64/retrora-helper.log`. The old helper DLL is kept as `xinput1_3.dll.helper-prev`.

**What does not work, and why it ends route B:** the engine then logs `LoadMap: failed to Listen`. `UWorld::Listen` in the 1.8.1 client (`0x142462f50`) is a stub that returns false (`xor al,al; ret`), and the string `IpNetDriver listening on port %i` has no code reference: the server-side network code was compiled out of this client. No setting, ini or command can make this executable accept connections, so **a client cannot host a match for other players**. The same is expected of the other shipping clients (not checked per build). The solo map load stays on the loading screen (nothing to start the match).

**So playable matches need route A**: a game server written from scratch that speaks the client's UDP netcode (handshake, channels, replication for each build's class layout) and runs the game rules. Nothing in this repository or in the installed builds can stand in for it.

---

<!-- was docs/gameserver-plan.md -->

## From-scratch game servers: plan and evidence (Claude, 2026-10-05)

Goal: `retrora-server gameserver` becomes a UE-compatible dedicated server per build family, so clients can play. Order you asked for: 0.6.5, then 1.7.2, then 1.8+ and the rest.

### Why this order has to bend a little
The one tool that makes a real client connect to a chosen address on demand is the helper (`helper/`, `RETRORA_HOST=1`, `RETRORA_HOST_COMMAND="open 127.0.0.1:7777"`). It exists for the **64-bit** builds (1.7.2+). 0.6.5 is a 32-bit exe: its helper needs the `i686-pc-windows-msvc` Rust target (a toolchain download you have to approve) and its own offsets. 1.7.2 and 1.8.1 are the same family (UE 4.16, NetCL 3603940), so they share one server: I start there, where the evidence can be captured, and 0.6.5 (UE 4.12, older netcode, plain-HTTP origin) follows with its own handshake.

### Families and netcode (from the clients' own strings)
| family | builds | engine | notes |
|---|---|---|---|
| early | 0.6.5 | UE 4.12 | 32-bit; pre-PacketHandler netcode; STW only |
| S1 | 1.7.2, 1.8.1 | UE 4.16 | `EngineNetVer 2, GameNetVer 0, NetCL 3603940`; PacketHandler stack **Oodle, AES, StatelessConnect** |
| later | 1.11, 3.6, 4.5, 5.21 | 4.18-4.21 | handshake packet grows (secret id bit, 20-byte cookie) |

### Stage 1 done: the capture server (`server/src/gameserver.rs`)
`retrora-server gameserver [port]` listens on UDP (7777) and logs every datagram. With a 1.8.1 client told to `open 127.0.0.1:7777` (through the helper) it received, repeatedly (about once per second), this 25-byte packet:

`01 00*23 04`

which is exactly the UE 4.16 **stateless handshake** initial packet: bit 0 = "handshake packet", bit 1 = "restart handshake" (0), an 8-byte timestamp (0), a 16-byte cookie (zeros), then the terminating 1 bit (194 data bits). `BitWriter`/`BitReader` and `build_handshake`/`parse_handshake` reproduce it byte for byte (tests). Client log: `Loaded PacketHandler component: OodleHandlerComponent, AESHandlerComponent, StatelessConnectHandlerComponent`.

### Where it stands / next
- A server reply with the same layout (handshake=1, restart=0, timestamp 1000.0, 16-byte cookie) **is not accepted**: the client keeps repeating its first packet and times out after 45 s. So something about a challenge differs from my reconstruction (candidates: extra reserved bits that Oodle/AES add, a secret/ack bit, the cookie size or timestamp rules, the packet needing the 4.16 "restart" form).
- Next step (needs the client's code, not guesses): disassemble `StatelessConnectHandlerComponent::Incoming` in the 1.8.1 exe (the handshake parser accepts a packet only if its remaining bit count equals a fixed constant, which fixes the layout), or hook it with the helper and log what it rejects. After the handshake: control-channel messages (`Hello`, `Challenge`, `Login`, `Welcome`, `Join`), then replication of GameState / PlayerController / pawn for `Athena_Terrain`, which needs each replicated class's property order from the client at runtime.
- Honest size: the handshake is days; a world a player can stand in is weeks; a full match is a long project. Nothing shortcuts it for these builds (see `docs/research-nova.md`).

### "Playable builds" and storage
Retrora does not host game files, and should not: a build is gigabytes. The launcher downloads builds from public archives (mirror list in `src/sources.rs`; sources are no longer shown in the UI). What we host is only the launcher (one ~22 MB file per platform) and the server.

### UPDATE 2026-10-05 (later): THE HANDSHAKE COMPLETES against the real 1.8.1 client
Read from the client's own code (`StatelessConnectHandlerComponent`, RVA 0x22d557f receive, 0x22d6d3c first packet, 0x22db7c0 response, 0x22e0920 resend tick):
- Handshake packet = bit `1`, a second bit, a **4-byte float timestamp**, a **20-byte cookie**, terminator (194 data bits; the client rejects any other size).
- First client packet: timestamp 0, cookie zeros. **Challenge** (server -> client): timestamp > 0, any cookie. The client answers by echoing both, and keeps resending that once a second until it is acknowledged.
- **Ack** (server -> client): timestamp **< 0** (we send -1.0) with the same cookie. The client then seeds its packet sequence numbers from the first two 14-bit words of the cookie (`InitSequence`), marks the handshake complete and starts normal traffic.
- `retrora-server gameserver` does exactly this (cookie = SHA-256(secret, client address, timestamp)[..20], checked statelessly). Capture after the ack: the client sends a 17-byte packet (the first control-channel traffic, probably `NMT_Hello`) and then a 3-byte packet roughly every second whose first byte steps by 8 (packet ids with acks). Next: read the packet layer (`UNetConnection::ReceivedPacket`: packet id, ack entries, bunch headers) and answer `Hello` -> `Challenge`; then `Login`/`Welcome`/`Join`.

---

<!-- was docs/research-nova.md -->

## What the other projects do (Project Nova repos, CC0), and what applies here (2026-10-04, Claude)

Read from github.com/projectnovafn (CC0-1.0; attribution is courteous, nothing was copied into this repository):

- **Nova** ("the core game server for Project Nova", 2022-2025) is **not a standalone server**. It is a set of Unreal Engine plugin sources (`Engine/Plugins/Runtime/Nova/Private/Patches/*`: `WorldPatch`, `NetDriverPatch`, `FortGameModeAthenaPatch`, `FortGameSessionDedicatedAthenaPatch`, `MatchmakingServiceDedicatedServerPatch`, ...) that is loaded into a real Fortnite process and detours the game's own server code (it finds `UWorld::Listen`, `UNetDriver::TickFlush`, ... by name through an offsets library and patches around them). It works because the target executables contain the engine's server code.
- **vivox** is a **wrapper around the real Vivox SDK** (`vivoxsdk_x64.dll` proxy with the SDK embedded, `vx_issue_request` forwarding, `sessiongroup_add_session` parameter rewriting, anonymous-login handle capture, one patched "Failed to get join token: OSS Unavailable" branch). It does not host voice: audio goes through the real Vivox cloud service with anonymous login.
- **NovaServices.Matchmaker** (C#), **Sinum** (URL redirector), **NovaLauncher.Client**: backend, redirect and launcher pieces.

What we measured on our builds and why that differs:
- In every installed client (1.7.2, 1.8.1, 1.11, 3.6, 4.5, 5.21) the string `IpNetDriver listening on port %i` has **no code reference**, and in 1.8.1 `UWorld::Listen` is `xor al,al; ret`. The server half of the netcode is compiled out, so Nova's approach (patch the server code that is there) has nothing to patch. A client cannot host here (`docs/match-plan.md`, "M2 RESULT").
- Playable matches for these builds therefore need either (a) a server written from scratch that speaks the client's UDP protocol, or (b) re-adding the missing server netcode into the client. Nothing public does this for Seasons 1-3 that we could find.
- Voice: the usable idea from Nova is **use the real Vivox cloud with anonymous login** through a proxy `vivoxsdk_x64.dll`, instead of self-hosting SIP/RTP. That needs a Vivox (Unity Gaming Services) project's server URL/issuer/domain, created by the account owner, and a proxy DLL built for our SDK version (4.9.0002). Our 1.8.1 client already makes it past `onConnectCompleted` (prelogin) and logs in to Vivox only when a voice channel is joined.

---

<!-- was docs/vivox-research.md -->

## How Vivox 4.9 works, from the SDK itself (Claude, 2026-10-05)

Source: strings and structure of `vivoxsdk_x64.dll` (4.9.0002, 5.2 MB, in every installed build's `Binaries/ThirdParty/Vivox/Win64`) and the game's own strings. Nothing here is guessed from other projects; Project Nova's `vivox` repo (CC0) is a proxy around the real SDK and does not host voice (`docs/research-nova.md`).

### Three layers
1. **Web API over HTTP** (the SDK is given one base URL; it drops the port and dials 80): `viv_get_prelogin.php`, `viv_signin.php`, `viv_signout.php`, `viv_buddy*.php`, `viv_chan_cmd.php`, `viv_multi_chan_cmd.php`, `viv_chan_dir.php`, `viv_chan_mod.php`, `viv_channel_fav*.php`, `viv_chan_search.php`, `viv_get_acct.php`, `viv_set_acct.php`, `viv_session_fonts.php`, `viv_call_stats.php`, `viv_client_events.php`, `viv_report_config.php`, ... Answers are XML, `//response/level0/body/...`, with `status`/`code`/`msg`. Sign-in form fields: `userid`, `pwd`, `auth_token`, `app_token`, `access_token`, `user_app`, `displayname`, `send_sip_creds`; reply elements read: `auth_token`, `displayname`, `sip_uri`, `account_id`, `sip_password`, `//sip_proxy/level3`, `buddylist_uri`, `//VCConfiguration/DefaultSIPProxy`.
2. **SIP** (eXosip 3.1 / antisip) to the proxy named in `sip_proxy`: `REGISTER` for the account, then `INVITE sip:confctl-<id>@<domain>` per channel with an SDP offer, `BYE`, plus `OPTIONS/SUBSCRIBE/MESSAGE/INFO/NOTIFY/REFER` and the extension method `BENOTIFY`. Digest auth is supported by the SDK (`realm`, `nonce`, `cnonce`).
3. **RTP** audio. The SDK's SDP builder lists `PCMU/8000`, `PCMA/8000`, `G729`, `GSM`, `speex`, `SIREN/16000` (pt 111), `G7221/16000` (pt 112), `red/8000`, `telephone-event/8000`; internally Siren7, Siren14 (3D), Speex, Opus. Participants hear one mixed stream per call from the conference server (`confctl`).

### What Retrora does (server/src/voice.rs, new)
SIP over UDP (default `0.0.0.0:5060`, `RETRORA_OG_VOICE_SIP`), `REGISTER` accepted with `Contact;expires=1200`, `INVITE` answered with an SDP offering **PCMU only** (+ telephone-event), a per-call RTP socket, 20 ms **mix-minus** conference mixing per channel, symmetric RTP, `BYE` ends the call, every other method answered `200 OK`. `RETRORA_VOICE_PUBLIC_IP` is the address given in the SDP and in `viv_signin.php`'s `sip_proxy` (127.0.0.1 locally; the VPS address when hosted: UDP 5060 and the RTP ports must be reachable).

### Verified and not verified
- Verified (unit/integration test `voice::tests`): mu-law codec, SDP offer/answer, mix-minus, two simulated callers in one channel hear each other and not themselves, a caller in another channel hears neither, `BYE` removes the call.
- **Verified against the real SDK (2026-10-05)** with `tools/voice-probe`: the game's own `vivoxsdk_x64.dll` 4.9 connects (`viv_get_prelogin.php`), signs in (`viv_signin.php` -> `sip:.player1.@fnwp.vivox.com`), `REGISTER`s, `INVITE`s `sip:confctl-1@...`, accepts our PCMU answer, sends `ACK`, and reports **media state 2 (connected), status 200 OK**. No digest challenge was needed. Audio itself was not exercised (the headless probe has no capture device), and the mixer was verified only with simulated RTP.
- **Not verified in the game.** In the game, `ClientVoiceChatLogin`/`ClientVoiceChatChannelJoin` are RPCs the **game server** sends to a client during a match (login token, channel name, join token), so the real SDK only logs in and joins once a match server exists. Party/lobby voice may use `VoiceChatToken` in the party data; not traced.
- The next test that needs no game: a harness that loads `vivoxsdk_x64.dll` and drives `vx_issue_request` (connector create, login, session group, channel join) against this server; Nova's `stub/Vxc*.h` (CC0) document the request structs.
- Open risks: the SDK may insist on digest authentication (401 challenge), on specific SIP headers in the `200 OK` for `INVITE`, or on codecs other than PCMU for the mixed stream; each shows up as a failed join in the SDK log and is a small change in `handle_request`.

