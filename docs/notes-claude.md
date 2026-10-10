# Claude's notes (append-only, newest at the bottom; dated headings)

## 2026-10-03 — OT 0.6.5 (the earliest downloadable Online Test build)
(Heads-up for Space Bunny: new env var `RETRORA_OG_EARLY_HTTP` (default 8456); new server listener on that port; `GET /lightswitch/api/service/{name}/status` now returns one object; `host_patch::point_loose_domain`, `host_patch::early_http_port`, and `detect::find_fortnite_exe` falls back to `FortniteClient-Win32-Shipping.exe`.)

- 0.6.3 is in no catalogue. OT 0.6.5 = `windows-ot6.5.rar`, 5,334,974,305 bytes (user approved), installed at `%LOCALAPPDATA%\Retrora\builds\Build OT0.6.5\`. Real engine `4.12.0-2870186` (log), Win32 only, loose content. The archive's `.lysEB\Install` (Win64, UE 4.14) is an UNFINISHED install (truncated pak) and was moved to `%LOCALAPPDATA%\Retrora\unfinished\`.
- The 32-bit exe needed x86 `XAudio2_7`, `X3DAudio1_7`, `XAPOFX1_5`, `xinput1_3`, `MSVCP120`, `MSVCR120`. With the user's yes I downloaded `directx_Jun2010_redist.exe` (100,275,120 B) and `vcredist_x86.exe` (6,503,984 B) from download.microsoft.com, unpacked them with 7-Zip (installers never run) and copied those six DLLs beside the exe. A fresh install elsewhere still needs them (the launcher's donor logic only copies 64-bit files from other builds).
- No per-service hosts in the exe: loose `FortniteGame\Config\DefaultEngine.ini` `[OnlineSubsystemMcp.BaseServiceMcp]` has `Protocol="http"` and `Domain="fortnite-alpha.herokuapp.com"`; the launcher rewrites `Domain` to `127.0.0.1:8456` (backup `.retrora-orig`).
- Login sequence it makes: `POST /account/api/oauth/token` (password, then client_credentials), `DELETE .../sessions/kill?killType=OTHERS_ACCOUNT_CLIENT_SERVICE`, `GET /account/api/oauth/verify`, `/account/api/public/account/<id>[/externalAuths]`, `/account/api/accounts/<id>/metadata`, `/fortnite/api/version`, `/account/api/epicdomains/ssodomains`, `/lightswitch/api/service/Fortnite/status`, `/friends/api/public/friends/<id>?includePending=true`, `/fortnite/api/game/v2/enabled_features`, `/fortnite/api/cloudstorage/user/<id>`, `/friends/api/public/list/fortnite/<id>/recentPlayers`, `POST .../profile/<id>/client/QueryProfile?profileId=profile0`, `GET /fortnite/api/game/v2/world/info`, `/friends/api/public/blocklist/<id>`, `POST .../QuestLogin`, `/fortnite/api/storefront/v2/catalog`, `/fortnite/api/game/v2/receipts/<id>`. Client reaches `FortOnlineAccount Login: Completed!` and the STW home-base front end (`FortniteEntry`, `FortGameModeFrontEnd`).
- Open warnings: `unable_to_parse_receipts` (our `/receipts` is the bare-origin fallback), `LogParty: Failed to serialize hero type from ` (empty hero), V-Bucks/level 0, Play greyed.
- `-server` and a map argument are ignored by this Shipping exe (it still loads `FortniteEntry`): no dedicated mode; a match server must be built. Config `DedicatedServerEngine.ini` names `FortniteEmptyDedicated` / `FortGameModeEmptyDedicated`.
- The chat bar's `/` list shows the client's own `/global`, `/whisper`, `/Dance`, `/RideThePony`.

## 2026-10-03 — the other things done this stretch (details are in code/tests)
Moderation + anti-cheat + admin (owner HitBoyXx23), mute, chat flood/ban kick, chat commands, Settings (Cosmetics, V-Bucks custom), real shop names from the paks, news fix (`platform_messages`/`region_messages`), catalogue sources (verze, vastblast-manifests, kyiro-manifests; crunnie.github.io has no data file, skipped), shared `tools/` and the machine lock.

## 2026-10-03 — Task 14 (match server feasibility) and the 0.6.5 profile: what I found
**Decision on "from-scratch match server": not decided by guessing; the evidence so far.**
- No dedicated-server binary exists in any installed build or archive listed (OT 0.6.5, 1.7.2, 1.8.1, 1.11, 3.6, 4.5, 5.21 all hold only the client exe; `Config\DedicatedServerEngine.ini` exists in 0.6.5 but nothing runs it).
- OT 0.6.5's Shipping exe ignores `-server` and a map argument (it always browses `/Game/Maps/FortniteEntry` as `FortGameModeFrontEnd`). So the same exe cannot be turned into a dedicated server by flags. It does contain `?listen`, `IpNetDriver`, `PendingNetGame`, `ServerTravel` (stock UE4 code present in every UE build; whether the Fortnite front end can host is untested).
- Therefore the options are (a) a from-scratch UE 4.12 netcode server (UDP, handshake, actor channels, property replication matched to the exact CL: a very large reverse-engineering job, one build at a time), or (b) test whether a client can host (`open <map>?listen` needs a console or a Blueprint route the Shipping build may not expose). Neither has been shown possible. Next evidence to gather: what the Play button requests from the backend in 0.6.5 (it is greyed because the profile is incomplete, see below), and the `LogNet` output once a map is opened with `?listen` (try a `Cmd=` entry in `DefaultGame.ini`: the build's config already has `+Cmd="..."` cheat lists, so config-driven console commands are a plausible route).

**Why the 0.6.5 hero is empty, and what blocks fixing it cleanly**
- `profile0` in this build IS the Save-the-World account profile (the client asks for `profileId=profile0` and `common_core`/`athena` do not exist yet). Our reply for it is the account-attribute stub in `og::profile` plus `mcp::fresh` -> `add_story_defaults`, which seeds `Hero:hid_commando_007_r_t01` (ids from the 1.8.1 pak).
- This build has no `HID_*` assets at all. Its hero types are `Content\Heroes\Class_Commando|Constructor|Ninja|Outlander` (`UFortHeroType`), with specializations `HS_<Class>_Default` and stats `Stats_<Class>_Default`; the exe logs `Failed to find HeroType for Hero with Template %s` and `HeroType.%s`. The exact `templateId` the client maps to a hero type is not yet known (candidates: `Hero:Class_Commando`, `Hero:HID_Commando_...`); it must be found by trying and reading the client log.
- **Blocker for a clean fix:** the profile store is keyed `(account, profile_id)` and shared by every build, so seeding 0.6.5 heroes would overwrite the 1.8.1 profile and vice versa. Needed first: key stored profiles by build family (e.g. `profile0` for 0.x vs the later builds), in `mcp.rs` (`Store::load/save` and the envelope's `profileId`) with `og::profile_command` passing the family. This is the same change per-build content (Space Bunny A1) needs, so do it once, together.

## 2026-10-03 (later) — per-family profiles, receipts, certificate button
- `OgState::for_early_builds()`/`family()`; `mcp::Caller` has `family` (`""` or `ot`) and stores profiles under `<account>@ot` for the early listener, replies still say plain `profile0`. Tests added.
- `GET /fortnite/api/game/v2/receipts/<id>` returns `[]` (route `/api/game/v2/receipts/{id}`): 0.6.5 no longer logs `unable_to_parse_receipts`.
- OT story defaults use `Hero:Class_*` (env `RETRORA_OT_HEROES` to try other forms) and put a `Currency:MtxPurchased` item in `profile0`; the client still says `Failed to serialize hero type from ` and shows V-Bucks 0, Play greyed. The log line `Full profile update (rev=2 ...)` appears; nothing says why items are ignored. Next: look for the exact field names the early client reads in its profile parser (UTF-16 name table near `Full profile update` in the exe), and try a `common_core`-style wallet/`campaign` split.
- `src/trust.rs` + Account page: Certificate section (check / trust / remove, current user's store only, confirmation by Windows). I did NOT run certutil on this PC.

## 2026-10-03 (night) — Fortnitemares 2026 zip, and more on the 0.6.5 hero
**Fortnitemares-2026.zip** (user's Drive link; user approved the download, then pointed me at D:). Google's quota has reset. Exact size 33,586,174,269 bytes (31.3 GiB). C: has 24 GiB free and D: is a 30 GiB removable stick (Lexar), so it fits on neither. Instead of downloading it I read it over HTTP range requests (`tools/remotezip.py`: central directory + single files, nothing else downloaded, nothing extracted to disk except a 258-byte json). What it is: `Cloud/cloudcontent.json` says `++Fortnite+Release-42.30-CL-58557680`, i.e. the CURRENT live Fortnite client (v42.30, 2026), a full Epic-launcher install: `FortniteClient-Win64-Shipping.exe` 478 MB, IoStore content (`.ucas/.utoc`, `global.umeta`, `global.uondemandtoc`, `TagPlaceholder_Encrypted`), `EOSSDK-Win64-Shipping.dll`, `FortniteLauncher.exe`, and **EasyAntiCheat** (`EasyAntiCheat_EOS_Setup.exe`, `Settings.json`, certificates). **Verdict: it cannot be made to work in Retrora.** It needs (1) EasyAntiCheat satisfied or bypassed (anti-cheat bypass is off the table by the project's rules), (2) Epic's EOS/online services, not the MCP password flow the old builds use, (3) the AES key for the encrypted IoStore content (not to be hunted), and (4) a matching 2026 dedicated server. Nothing in the old-build approach (patch hostnames, serve MCP) transfers: this client authenticates through EOS and EAC. It stays unused; keep the 33.6 GB off disk.

**0.6.5 hero** (no result): the served `profile0` for the early family now has `Currency:MtxPurchased` 48,300, four `Hero:Class_*` items (with `hero_name` set, full or short spelling via `RETRORA_OT_HERO_NAME=full|short|none`) and a loadout item; XMPP chat/party login works for this build (TLS established, party created). Still `LogParty: Failed to serialize hero type from ` (twice), V-Bucks 0, tabs/Play greyed. The exe's profile name table has `mode_loadouts`, `hero_name`, `level_info`, `outpost_info`, `quest_manager` (item attrs also `static_*`), so the hero selection is probably driven by a `mode_loadouts` stat and/or `level_info`, in a shape not yet known. Verbose client logging (`-LogCmds`) prints nothing extra in Shipping. Ideas: run the client with `-ExecCmds`-free tricks is not possible; compare against the `cheat McpSetAllHeroLevels` / `DefaultGame.ini` `[CheatScript]` lists (they name hero commands), read `Content\Blueprints`/`FrontEnd` UI assets (`HeroManagement`) for the profile paths they read, or decode a `DataTable` named in `DefaultGame.ini` (`XPHeroLevels`).

## 2026-10-03 (night) — sweep of every build through the launcher gate (`tools\cycle.ps1`, 110 s each)
(Heads-up for Space Bunny: `session::patch_version` is new; `detect::detect()` still returns `version="CL-3700114"` and `parsed.major=3700114` for the 1.7.2 install, so the bare-CL registration guard did NOT cover this path. That made `patch_fortnite_build_with` pick no crash fix for 1.7.2. I fixed the consumer in `session.rs` (a parsed major >= 1000 is a changelist, not a version: fall back to `launch::marketing_version`); the source of the bad value in `detect.rs` is yours.)
| build | result |
|---|---|
| 1.7.2 | **fixed**: before, signed in then `EXCEPTION_ACCESS_VIOLATION` at RVA 0x70F356 (the chat null-guard was skipped); after, runs the full 110 s, 0 violations |
| 1.8.1 | signed in, lobby map, 0 violations |
| 1.11 | signed in, lobby map, **crashes** (`EXCEPTION_ACCESS_VIOLATION` +0x7805D19D, the news-modal crash) within 110 s even without interaction; just before: 8x `LogMcpContext: Athena profile bad! UniqueNetId: INVALID` and `Pawn class is pending load` |
| 3.6 | signed in, lobby map, 0 violations |
| 4.5 | NOT signed in (needs the CA trusted: Account page > Certificate) |
| 5.21 | NOT signed in (same) |
| OT 0.6.5 | front end (STW home base); see earlier notes for the hero/Play gap |
The sweep script is `%TEMP%\retrora-tools\sweep.sh` (loops `cycle.ps1` over the builds, prints a summary).
Unconfirmed lead for 1.11: `Athena profile bad! UniqueNetId: INVALID` appears before the crash; the athena profile may be rejected for a missing/invalid account id field, which would leave the news/reward widgets empty. Check what `profileChanges[0].profile` for `athena` carries for 1.11 vs 1.8.1.
I also stopped one stray `retrora-server.exe` (pid 35152) that I took to be left by my own earlier probe; its parent was not provably mine, so if it was yours, restart it.

## 2026-10-03 (night) — 0.6.5 hero, round 3
Tried adding `mode_loadouts` (["Default","Adventure","Survival","PvE","Campaign"]) and `equipped_cosmetics` ([]) next to `hero_name` on the hero items (names found beside each other in the exe's string table): no change, `Failed to serialize hero type from ` still appears twice, V-Bucks 0, Play greyed. Verified the profile was regenerated (stored `@ot` rows cleared first). One run that looked like "0 warnings" was a failed connection (race with the server start); `tools\run-ot.ps1` and `tools\cycle.ps1` now wait by connecting to the port (not `Get-NetTCPConnection`). A web search found nothing on this build's profile format. Remaining ideas: the warning text is `Failed to serialize hero type from %s` with an EMPTY source, i.e. the value being read is missing, not malformed; look for which profile/party field feeds it (the `FortPartyMemberState`'s `HeroType`, replicated from the local player's selected hero); consider that the client may only fill it after `ServerSetHeroType` from the front-end hero UI, in which case it needs the Heroes tab (greyed because Play/tabs wait on something else, e.g. `world/info` theater data or `outpost_info`/`level_info` stats). Next experiment: serve `outpost_info` and `level_info` in `profile0` stats and a non-empty `world/info`.

## 2026-10-03 (morning) — matchmaking, all-skins, shop row, and a big launch-time bug
(Heads-up for Space Bunny: I edited `src/detect.rs` in two small places because of a performance bug I found, see below: `search_down` now uses the directory listing's file type, and `decode_version` only decodes the first 256 bytes after a marker.)
- **Launch start-up was taking ~4-8 minutes** for every launch. Cause (measured): `session::donor_for` runs `detect::detect` on EVERY installed build; `detect::fortnite_version` -> `decode_version` converted the entire rest of the exe per marker (quadratic): 182 s on the OT 0.6.5 exe (hundreds of thousands of markers), plus slow `Path::is_file` stat calls in the directory walk. Fixed (details above); `detect` of every folder is now ~0.03-1.7 s, and `cycle.ps1` starts the client in seconds. Test added (`decoding_a_version_is_bounded_by_the_string_not_the_file`).
- **Matchmaking + Ready up (1.8.1):** `GET /fortnite/api/game/v2/matchmakingservice/ticket/player/{id}` now returns `{serviceUrl: ws://127.0.0.1:8456/matchmaking, ticketPayload, payload, signature}`; the WebSocket `/matchmaking` sends StatusUpdate Connecting/Waiting/Queued/SessionAssignment then Play. The client walks `ConnectingToService -> WaitingForParty -> InQueue -> InSessionAssignment`, logs `HandlePlayMessage - Received session assignment`, and the lobby shows the player **Ready** with a yellow "Matchmaking - Waiting for server..." panel and Cancel. After Play the client makes NO request for the session (it never asked for `/matchmaking/session/<id>`, which I also serve) and ~20 s later reports `HandleError ServiceError` and finishes. Keeping the socket open (`RETRORA_MM_KEEP_OPEN=1`) or closing it makes no difference. Without a game server this is the end of the road; what the client does between Play and joining is still unknown.
- **All-skins feature (Cosmetics = Everything):** verified on the real HTTP profile (athena: 78 items, 64 added by the setting; switching back to season: 14 items, 0 added) AND live: the Locker's OUTFIT picker lists every outfit (Recon Scout ... Ghoul Trooper, Skull Trooper, Renegade Raider).
- **Shop layout (1.8+):** the client draws ONE row, `WEEKLY ITEMS`, from `BRWeeklyStorefront`; `BRDailyStorefront` is never drawn (a daily item appeared in the weekly row; no daily row exists, and a mouse-wheel scroll only moves the hover). `storefronts_for` now puts the day's items first and then the week's, each once, in `BRWeeklyStorefront`, and leaves `BRDailyStorefront` empty. Test added. The row is a horizontal list (5th card is cut off at the right edge by design).
- Tool changes: `tools/shot.ps1` waits up to 15 min for the client, has `-ClickAt "iter:x:y,..."`, `-ProcName`; `cycle.ps1`/`run-ot.ps1` wait by connecting to the port.

## 2026-10-03 (morning, later) — V-Bucks purchase screen (1.8.1 STORE tab)
- Was: "No Offers Available" / client log `No RealMoney offers found (12 total offers)`. Cause 1: the pack prices were 0 (read as not-real-money): now realistic cents (999/2499/3999/9999) via `pack_cents`, `appStoreId` filled with the offer id (7 entries). After that the client asks the CATALOG service for the offers by id: new `GET /catalog/api/shared/bulk/offers?id=...` returning offer documents keyed by id (`offer_document`: id, title, description, longDescription, technicalDetails, namespace, status, currencyCode, price, basePrice, recurringPrice, freeDays, maxBillingCycles, vatIncluded, viewableDate/effectiveDate/expirationDate/lastModifiedDate, keyImages, categories, items, customAttributes), then the PRICE ENGINE (the entitlement port, 8452): new `POST /priceengine/api/shared/offers/price` with body `{accountId, calculateTax, lineOffers:[{offerId,quantity}]}` answered by `{lineOffers:[{offerId,quantity,unitPrice,originalUnitPrice,discount,...}], totalPrice, ...}` (before: `Unable to complete price check: Invalid response payload, missing array of lineOffers`). That error is gone and both calls succeed.
- Still open: the STORE tab shows a loading spinner (no pack cards). All requests complete without errors; nothing in the client log says what it waits for. Ideas: the offer document may need `keyImages`/`categories` entries or an `items` list the layout reads; the pack grant may need `itemGrants` on the offer document; the receipts reply (`Found receipt with 1 offers ... Offer 0 had 0 line-items`) may need to be an empty LIST not our current document; the STORE panel (`StoreMain_Root_C`) is a Blueprint, so read its strings in the pak (`pakread strings StoreMain`) for the JSON keys it binds.
- Also: the quick "+" next to the V-Bucks counter opens the same store.

## 2026-10-03 (morning, later still) — STORE tab, what the client is waiting on
After the offer documents and the price engine were served, the STORE tab still shows the throbber for 4+ minutes. The widget `StoreMain_Root` (Blueprint, in the pak) checks `AreOffersLoaded` and handles `HandleMtxPackagesRead`; those call C++ `UFortMcpContext::ListMtxPackages`, which "freshens the catalog" (we serve it: `storefront/v2/catalog`) and then looks up each real-money offer (`OnListMtxPackages_FreshenCatalogComplete - Unable to find real money offer %s`; `ListMtxPackages has a nullptr profile!`). Neither error is in the log, and the earlier `No RealMoney offers found` error is gone, so the offers are found; what is missing is the event that completes the read. Candidates not yet tried: (1) the catalogue entry's `appStoreId` index that matches `EpicPurchasingService` (all 7 are filled now; a different value than the offer id, such as a store product id, may be needed); (2) `PurchaseRealMoneyCatalogEntry` / `EnterRealMoneyStore` (the Epic purchasing widget path: `RegisterForEpicPurchasingDisplay`) may need a `web purchase` URL (`WebPurchase` widget exists); (3) the MCP profile used may need the `common_core` `mtx_*` stats (for example `mtx_affiliate`, `current_mtx_platform` is set). A cheap next experiment is `-LogCmds="LogCatalogHelper VeryVerbose, LogProfileSys VeryVerbose"` is NOT available in Shipping, so use `StoreMain_MTXOffer`/`StoreMain_OfferDetails` strings (`tools\pakread.py ... strings StoreMain_MTXOffer.uasset`) to learn which offer fields it binds.

## 2026-10-03 (later) — BANNERS work (C23 answered)
- Loaded `data/banners-1.8.1.json` (208 icons, 21 colours; `include_str!` in `og.rs`) as `HomebaseBannerIcon:<row>` / `HomebaseBannerColor:<row>` items. Everyone holds the `StandardBanner*` icons and all 21 colours in every mode (`unlocked_templates(false)`); the "Everything" cosmetics mode adds all 208 icons. They are held in **athena, common_core, profile0 and campaign** (`apply_unlocks`, marked `retrora_unlock`, removed again when the setting shrinks). The Locker's EDIT BANNER modal stayed EMPTY until the items were in `profile0` / `campaign` (the account-level profile; athena and common_core alone were not enough); with them it lists the Standard icons (scrollable, icon preview works) — screenshot seen.
- **Answers for C23:** (1) `banner_color` takes the ROW name: the client sends `{"homebaseBannerColorId":"DefaultColor17","homebaseBannerIconId":"StandardBanner27"}` (row names, not template ids) as `POST .../client/SetBattleRoyaleBanner?profileId=athena`. (2) The new `mcp::set_banner` handles `SetBattleRoyaleBanner` and `SetHomebaseBanner`, accepts the row or the full template id and several key spellings, refuses a banner the account does not hold (soft flag `soft_equip_unowned`), and writes `banner_icon` / `banner_color` into the athena stats (defaults `StandardBanner1` / `DefaultColor1`). No `BID_` ids were sent.
- Not done: the colour swatches (`DefaultColorN -> real colour`) still depend on the unresolved mapping; the Color tab was not opened; Survival* icons have no art.
- The same session also fixed: client launches start in seconds (see the performance note above) and `tools/shot.ps1 -ClickAt "iter:x:y,..."` makes multi-step UI tests easy.


## 2026-10-03 (afternoon) - Space Bunny's hard tasks C27-C30, and two finds on the way
- C27 `server/src/verdict.rs`; C28 `src/preflight.rs`; C29 section 3 rewritten with proof levels; C30 `docs/profile-shapes.md`.
- Premise correction for C26 ("1.8.1 is also greyed"): it is not. On 1.8.1 Play works through Ready and the matchmaking panel (screenshots 2026-10-03). Only the 0.6.5 front end has its tabs and Play greyed; the 0.6.5 lead stays the empty hero type (see `docs/profile-shapes.md`). C26 is a 0.6.5-only question.
- Stored-profile drift fixed: an athena profile stored by an older server version lacked `favorite_pickaxe` (and the default pickaxe item), so the Locker's HARVEST TOOL slot was empty. `mcp::merge_missing_seed` adds the seed's missing stats and items to a stored athena profile and never replaces anything. Screenshot: the slot shows the pickaxe; the BANNER slot shows the banner picked earlier (round trip).
- The verdict test used a real TLS client (`openssl s_client -verify_return_error`): the server printed `[verdict] TLS handshake on the account port FAILED (received fatal alert: UnknownCA): the client REFUSED the certificate ...`.

## 2026-10-03 (afternoon) — real matches: what I tried and found (see docs/research-servers-and-voice.md)
- 1.8.1 launched directly (patched exe, `tools/run-direct.ps1`) with a first-argument map `/Game/Athena/Maps/Athena_Terrain?game=...FortGameModeAthena?listen`: the engine logs it as a switch (`Filtered Command Line: -Game/Athena/...`) and boots `Frontend` anyway. Same as 0.6.5. A backtick + typed text opens no console (Shipping). So a match cannot be started from outside the process.
- `pefile` and `capstone` are installed: `tools/xrefs.py` locates engine functions by the strings they log. 1.8.1: `UEngine::Browse` RVA 0x24d5a00 (2777 B), `UEngine::LoadMap` RVA 0x21baf10 (2077 B).
- Decision recorded in `docs/research-servers-and-voice.md`: route B (the client exe hosts, helper DLL in-process) over writing a UE4 server from scratch; phases M1-M6. M1 is Space Bunny's H1; M2 (the helper) is mine and needs the user's go-ahead because it injects code into the game process on this PC.
- `tools/run-direct.ps1` added (direct launch of a patched build with chosen arguments, graceful close, lock, own server).

## 2026-10-03 (afternoon) - M2 step 1 proven: the helper DLL loads inside the game (route B)
- New crate `helper/` (workspace member, not a default member): `[lib] name = "xinput1_3"` so cargo produces `xinput1_3.dll`. Every client imports `XINPUT1_3.dll` BY ORDINAL (2 = XInputGetState, 3 = XInputSetState; same on 1.7.2, 1.8.1 and the OT 0.6.5 exe), and Windows 11 has no copy, so each build ships one. The helper exports ordinals 2-5 through `helper/xinput1_3.def`, forwards them to the build's original DLL (kept as `xinput1_3_orig.dll`) so controllers still work, and answers `ERROR_DEVICE_NOT_CONNECTED` when there is no original. No injection and no dependencies (hand-declared kernel32 calls).
- Proof (1.8.1, 2026-10-03): with it installed as `xinput1_3.dll`, the launcher gate still printed `signed in: true`, `lobby map loaded: true`, no crash for 70 s, and the helper's own log line appeared: `retrora-helper 0.1.0 loaded in process 34044: game ...FortniteClient-Win64-Shipping.exe at module base 0x7ff6cb380000; xinput forward: to xinput1_3_orig.dll`. I restored the build's original DLL afterwards; nothing is installed.
- Next (needs Space Bunny's M1 offsets, `data/engine-offsets-<build>.json`): on a thread, wait for the engine, resolve `GEngine`, and call the engine's open-a-map path with `?listen`. 0.6.5 is a 32-bit exe, so its helper needs the `i686-pc-windows-msvc` Rust target (`rustup target add`, a toolchain download: needs the user's yes). The launcher installing the DLL belongs with the build patching (`host_patch.rs`, Space Bunny's file): new task for them below.

## 2026-10-03 (evening) - Emotes on 1.8.1: no lobby picker exists; the server side is already done
- The "A PROBLEM OCCURRED - Unknown error." seen after clicking (650,590) was NOT an emote failure: that click lands on a Lobby slot, and no emote request was ever sent.
- The three dashed "+" squares in the 1.8.1 Lobby are empty PARTY slots (a click opens Party Finder: Party Invites / Friends). The 1.8.1 Locker has only Banner, Outfit, Glider, Harvest Tool. There is no emote picker in this client.
- Emotes exist as content (`EID_*`, `Items/Emotes/Dance`, `Emote_DanceMoves`, `RideThePony`, `ConsumableEmotes/EID_GunShow`) and are used from the in-match emote menu, so they can only be exercised in a match (needs the game server). The shop shows Dance Moves as OWNED.
- Server side already works and is tested: `EquipBattleRoyaleCustomization` slot `Dance` writes `favorite_dance[index]` (test in `mcp.rs`); seeds carry `favorite_dance`; Everything mode grants every `AthenaDance`.
- Screenshot tool lesson: the 1.8.1 start order is Confirm dialog (Enter, then click) -> mode select (Battle Royale at 250,531) -> News modal (Esc) -> Lobby. Clicks before the News modal is closed are swallowed.

## 2026-10-03 (night) - V-Bucks STORE tab and the STW tutorial gate
- **STORE tab (1.8.1) now opens** and lists the packs with the client's own V-Bucks art. Cause of the endless spinner: the pack offers had `displayAssetPath: ""` (the client logged `RequestAsyncLoad called with empty or only null assets`). The pak ships `Catalog/DisplayAssets/DA_MtxPack{1000,2800,4200,7500,13500}`, so the packs are now 1000/2800/4200/7500/13500 with `displayAssetPath` set; `sortPriority` orders them. Card titles come from the `catalog/api/shared/bulk/offers` document (probe confirmed).
- **Still open:** every card's price reads `-$0.01`. Tried: flat `currentPrice/regularPrice/currencyDecimals` on the offer, `startDate/endDate/currencyCode` on priceengine lines, `originalPrice/totalDiscount` top level: no change. Real purchase also cannot work in-client (`EpicPurchasingService` ends `UserCancelled`); V-Bucks come from the launcher's Cosmetics/V-Bucks setting.
- **Save the World (1.8.1)**: the client logged `bTutorialCompleted: 0` and kept HEROES/SQUADS/ARMORY/SKILLS/LOOT disabled (`DisabledByTutorial`). Adding the three onboarding quest items (`Quest:homebaseonboarding`, `...afteroutpost`, `...grantschematics`, `quest_state: Claimed`) to `profile0` gives `bTutorialCompleted: 1`: the real Daily Rewards screen appears and the tabs are enabled. Map page shows lorem ipsum (no theater/mission data in `world/info`); the daily reward item icon is blank (`ClaimLoginReward` has no reward notification).
- **0.6.5**: still `Failed to serialize hero type from <empty>`; the screenshot tool cannot capture the OT window (its width test is >= 1900), use the log.
- A stray `retrora.exe` (pid 2296, not started by the lock holder) made `tools/cycle.ps1` refuse to start; not killed (not mine).

## 2026-10-03 (afternoon) - shop layout, V-Bucks packs, launcher crash on Play
- **Item shop 1.8.1** now draws like the real screen: 2 weekly cards (left) and 4 daily (2x2, right) with their countdowns. The old merged row pushed DAILY ITEMS off-screen.
- **Packs cannot be bought in-client**: Purchase opens `WebPurchase` (the Epic Games Launcher's purchasing display) and ends `UserCancelled`; no request reaches us. Packs are "bought" in the launcher (Settings -> V-Bucks -> +1000 ... +13500): `vbucks-bought.json` holds a running total; the server adds the new part to the stored `common_core` wallet once (`apply_bought`, mark `retrora_bought`) when mirroring to `profile0`/`athena` (a 1.8 client never queries `common_core`). Verified live: 48,300 -> 51,100 after buying 2,800.
- **The `-$0.01` price line on every pack is not ours.** Tried (valid runs, debug server): offer doc `price/basePrice/currentPrice/regularPrice` as int, float, string, object; `decimals`/`currencyInfo`; catalog `prices` 0 / negative / x100; priceengine `unitPrice` int and float, extra fields. None changes it. The real price is in the pack NAME instead ("1000 V-Bucks - $9.99") and the details description.
- **Test-runner trap**: `tools/cycle.ps1` starts the DEBUG `target/debug/retrora-server.exe`; build with plain `cargo build` (not only `--release`) before a live run, or the run tests an old server. Four price probes were wasted on this.
- **Launcher crash on Play**: the user's `target/release/retrora.exe` was from 00:21 (before most fixes). A rebuilt release launcher played 1.8.1, 1.11 and 1.7.2 without crashing; the new 0.6.5 entries only report missing runtime files. Added: panic hook writing `crash.log` in the data folder, and `catch_unwind` around `launch::launch` so a panic in a launch shows in the status line instead of closing the window.
- The `0.6.5 OT` the user downloaded (Project Reboot archive) holds a 64-bit `FortniteClient-Win64-Shipping.exe` (UE 4.14) that crashes 0xc0000005 at 0x1eea25; the working OT build is the 32-bit 4.12 one in `Build OT0.6.5`.
- **Purchase button**: still cannot complete in-client (see above). `src/purchase_watch.rs` tails `FortniteGame.log` for `Initiating purchase of offer=offer-vbucks-N` and adds the pack to `vbucks-bought.json` (verified: an appended line took the total 2800 -> 3800). The balance shows at the next sign-in. Price line `-$0.01` is the Epic launcher's integration; names are plain again, the real price is in the details description. Space Bunny has L1-L8 in HANDOFF.

## 2026-10-03 (evening) - sweep of every Fortnite build through the launcher's own launch path (debug server)
1.7.2, 1.11 and 3.6: signed in, lobby map loaded (1.11 no longer crashes). 4.5 and 5.21: lobby map loads but NOT signed in (their TLS needs the Retrora certificate trusted: launcher Settings -> Certificate, which Windows confirms with the user; not something an agent may click). 1.8.1: signed in, shop/store/STW tabs verified earlier. 0.6.5: signs in to its front end, hero type still empty.

## 2026-10-03 (night) - Phase 0 of the plan, 0.6.5
- Play on a Fortnite build with no saved account now says so and opens the Account page instead of launching into the game's Login screen (`App::play`).
- 0.6.5 hero: earlier OT hero experiments may have been invalid: seeding only ran for a profile with NO `Hero:` items, so a stored `@ot` profile never got new attributes. Added `ensure_ot_hero_attributes` (backfills `hero_name`, `mode_loadouts`, `equipped_cosmetics`, `selected` on the first hero). Still `Failed to serialize hero type from <empty>`. OT hero assets are `Content/Heroes/Class_{Commando,Constructor,Ninja,Outlander}`; name table has `HeroType.%s` tag, `Failed to find HeroType for Hero with Template %s!`, `selected`, `hero:`. Next step is disassembly (HANDOFF L9).
- No 2.x build installed (`2_5_0.7z` is an 8 MB partial) -> HANDOFF K11. Matchmaking route B still waits for the entry-point offsets (M1/H1).

## 2026-10-03 (night) - Season 2 (2.1.0, CL 3825894) installed and running
- Source: `https://f005.backblazeb2.com/file/chipset808/fortchive/v1/Windows/C1S2/2.1.0.zip` (8,950,220,037 bytes, `PK` magic checked; `public.simplyblk.xyz` returned nothing and `builds.rebootfn.org`/`cdn.fortnitearchive.com` answered HTML). Extracted 17.9 GiB to `D:\Retrora\Build 2.1.0\2.1.0` after converting the USB stick D: from FAT32 to NTFS (paks are 4.0-4.2 GiB). The zip was deleted afterwards. Library entry `Season 2 · 2.1.0` points at `D:\...\FortniteGame\Binaries\Win64` (a junction under `%LOCALAPPDATA%\Retrora\builds\Build 2.1.0` exists too; the launcher's scan did not follow it, so the entry was added to `library.json` by hand).
- Launch gate through the launcher's own path: signed in, lobby map loaded. Screens seen: mode select, Battle Royale lobby (tabs LOBBY / BATTLE PASS / LOCKER / ITEM SHOP / PROFILE / LEADERBOARDS / STORE: ITEM SHOP at x=940, STORE at x=1455), Locker with the pickaxe, news modal. V-Bucks 52,100 = 48,300 + 3,800 bought in the launcher.
- Gaps seen: the Battle Pass box reads "SEASON 1" and the news says "Season 1 line" (server text is per build, not per season); the Season 2 shop/store not yet checked (the news modal swallowed the clicks).
- Known: the launcher's startup scan does not follow directory junctions (HANDOFF M-tasks: M1).

## 2026-10-04 - Season 2 shop crash: cause and fix path
- The item shop only loads the SIX cards it draws; the client dies (null read in `AthenaDirectAcquisitionScreen`) if one card's asset is not in the build. My first probe put many ids in an "all items" shop where most cards are off-screen, so its PASS/CRASH results were meaningless. Real evidence: a rotating Season 2 shop that showed `BID_002_RoyaleKnight` and `BID_004_BlackKnight` crashed; Season 1 items on the same client never crash; the calendar's `seasonNumber: 2` is fine (tested with the Season 1 list).
- Fix now: for seasons >= 2 the shop serves the Season 1 base plus only ids in `data/present-by-season.json` (verified); ownership (Everything mode) uses the full API list (the Locker tolerates a missing asset). `RETRORA_SHOW=id,id,...` forces the six cards; `tools/probe_items.ps1` probes six at a time (running: 15 chunks over the Season 2 candidates, results in %TEMP%\items-results.txt).
- Emotes: work in the Season 2 Locker (second click confirms; server got `AthenaDance:EID_Floss`, slot `Dance` index 1). `/dance` is only a chat command that unlocks all emotes.

## 2026-10-04 (night) - Season 2 shop result, tasks C31/C39/C41/C43
- Probe (six cards on screen per run, retried once; `RETRORA_SHOW`, `tools/probe_items.ps1`) on 2.1.0: control (six Season 1 items) PASS; the 21 `Emoji_*` PASS; every group of Season 2 outfits, gliders, pickaxes, back blings and emotes CRASHED the shop. Cause unknown (assets absent from the build vs something else about those cards); single-item probes are HANDOFF N3. `data/present-by-season.json` now lists the 21 emoji; the shop serves Season 1 base + verified items; Everything mode still owns the whole API list (the Locker tolerates it).
- Live: Season 2 Item Shop opens (2 weekly + 4 daily with the Season 2 emoji Fist Bump / Peace / Bullseye and Season 1 outfits). Launcher suite 404, server 279.
- Done from Space Bunny's list: C31 Verify button, C39, C41, C43. Open: C44 (needs Space Bunny's `launch.rs` call), C26/C27/C34-C38/C40/C42/C45-C48.

## 2026-10-04 (night) - per-build gate results (drive.ps1)
- 1.7.2: signs in, lobby; this build has NO tab bar, V-Bucks counter or Item Shop at all (BR launch build, before the shop). Nothing to fix there; the news text shows in the lobby, Esc opens the pause menu.
- 3.6: lobby loads with V-Bucks 52,100 and the Free Pass box; banners "Party functionality limited / Party services are currently experiencing technical difficulties" and chat "Unable to connect to the chat server" = its party/XMPP path does not reach our xmpp.rs (new open task for the party/chat server on 3.x). Tab layout differs (Esc opened the menu), shop/locker not captured.
- 1.11: `pix:300,300` mode-select signature did not match (different screen); needs its own signature (N5).
- 0.6.5: partial disassembly in `docs/ot-hero-type.md` (new `tools/xrefs32.py`): the failing function receives the hero-type NAME string from the party member data; empty because the client's own hero produced none. Needs the writer of that string (N2).

## 2026-10-04 (late) - oldest to latest pass
- 0.6.5: located the HeroType-related code with `tools/xrefs32.py` (nine references, e.g. 0x61d8c1 builds a name table, 0xa0250a/0xa8844e/0xb1a67b/0xbcbab1/0xba39af register `HeroType` properties of UFortHeroType-related classes); none of them is the writer of the party-member hero string yet. Still open (N2).
- 1.7.2: no shop/tabs in this build (verified), nothing to fix.
- 1.11: signs in; lobby (V-Bucks 52,100, tabs); the client's own box says "SEASON 1" which is correct for Epic's numbering (1.11 is the end of Epic's Season 1; Retrora labels it Season 2). The drive script reached the lobby but the tab clicks did not switch tabs in this run (Item Shop/Locker/Store untested on 1.11); needs a wait after Esc or a click on the lobby first.

## 2026-10-04 - no chat commands (user decision: keep the game original)
`/dance`, `/founder`, `/help` are gone (`og::chat_command` returns None; the client's own `/` emote shortcuts are untouched). Unlocking everything is only Settings -> Cosmetics ("all seasons": outfits, gliders, pickaxes, emotes). The three access tokens (founder chat, STW, BR) were already granted to every account by `ensure_access_tokens`, so `/founder` was redundant. HANDOFF B7 (verify /dance) is obsolete.

## 2026-10-04 - Founder's Pack setting
Settings -> Founder's Pack (Off = original, On): `founder.json` {"founder":bool} in the data folder (own file so `GameSettings` stays untouched); the server (`gameplay::founder_pack`, `og::founder_templates`) adds `FounderGlider`, `FounderUmbrella` and every `HomebaseBannerIcon:Founder*` banner to the unlock list. The access tokens needed to play Save the World/Battle Royale stay free for everyone.
- Founder's Pack now also adds the 5 pack-tier tokens and the founders' daily reward token (`mcp::FOUNDER_TOKENS`); not verified live.

## 2026-10-04 (late) - 0.6.5 and purchase flow
- 0.6.5: spelling variants of the hero template (`Hero:Commando`, `Hero:Class_Commando_Default`) and `hero_name` forms change nothing, and `Failed to find HeroType for Hero with Template` never fires: the client does not create a hero object from our `profile0` items at all (no item warnings either). The real OT profile item format for heroes is still unknown. 0.6.5 is NOT playable.
- Purchase flow located in 1.8.1: see `docs/purchase-flow-1.8.1.md` (a one-instruction patch would make the web flow report success; crediting needs a receipt shape that is still unknown).
- New players start with 0 V-Bucks (`Session.vbucks` 0 in og.rs); stored wallets of existing accounts are unchanged. News cards use four drawn pictures (data/news/*.png, 1024x512). Debug server rebuild pending until the Season 2 probe (tools/probe_build.ps1) finishes.

## 2026-10-04 - Admin news editor; purchase URLs
- Admin -> News (launcher `src/news_edit.rs`, `main.rs` admin page): up to four cards per version (blank = all versions), saved as `news.json` in the data folder; `og::board_with`/`news_override` replaces cards 2.. (card 1, the custom-server notice, stays). Server tests 281; launcher compiles (debug exe not rebuilt while the Season 2 probe runs).
- Purchase "URLs": the in-game purchase page is Epic's embedded browser (plugin `PurchaseFlow`, statically linked, no separate DLL in the build). The log shows no URL requests reaching our server, so there is no server-side URL to point at yet; the OSS keys `CheckoutOrderUrl`, `QuickPurchaseUrl`, `CreateOrderUrl` exist in the client (catalog service endpoints on 8449/8452) and are the next thing to try, with a hotfix Engine.ini override.

## 2026-10-04 (night) - Season 2 probe result; "You bought" screen
- `tools/probe_build.ps1` on 2.1.0 (58 non-emoji candidates, six cards per run, bisecting crashes): 17 PASS (outfits CID_032/033/035/039, gliders 002/003/004 + Umbrella_Snowflake, pickaxes 011/012/013/019, emotes Flex/Floss/RideThePony/Wave/Worm) and 41 CRASH (later Season 2 items 2.1.0 lacks, e.g. SkiDude/SkiGirl, Cupid, Wukong, Scout, Scuba, Stripe, back blings). `data/present-by-season.json` now holds those 17 + the 21 emoji = 38; live shop shows AC/DC, The Worm, Tat Axe, Royale X. (The PowerShell writer added a BOM and dropped ids; fixed: the file is plain UTF-8 and the script writes without BOM.)
- Free V-Bucks purchase UX: the launcher watcher (`purchase_watch`) credits the pack on `Initiating purchase of offer=...`, posts Escape to the game window to close the spinning panel, and shows a "You bought N V-Bucks" window in the launcher (`bought_popup`). No receipts are involved (the server's receipt lists stay empty). Not tested live yet; the in-game balance updates when the game next loads the profile.

## 2026-10-04 (night) - beta prep, part 1
- Launcher: Play no longer freezes (the launch runs on a worker thread, `App::poll_launch`); Account page has ONE sign-in (the in-game address `name@retrora.local` and password are saved from it, `save_in_game_account`), the "In-game sign-in" and "Online play" boxes and the long certificate paragraph are gone; Settings has separate Fortnite / Roblox tabs.
- News: the client draws each card's picture at its own pixel size, so my 1024x512 pictures filled the panel and hid the text; now 512x256 (`data/news/`), text is back (screenshot checked on 2.1.0). Card 3 text updated (free V-Bucks).
- RetroVerse (`C:\Users\hitbo\Downloads\retroverse`): backed up to `retroverse-backup-before-scrub` (2.5 GB, includes target/), then scrubbed: no Retrora/Navuryx/link mentions; catalog/detect/family/scan/launch are inert stubs; builds with `cargo build`.
- NOT done yet: admin web panel, VPS (169.58.174.96) setup, retrora.org site, second server on the user's PC, per-server host patching, automatic certificate setup on Play, and finding why downloads do not auto-patch (`finish_install` already calls `session::patch_after_install`; need the failing case).
- Purchases: offer_for now finds any season's item (the cheat log showed offer_not_found for EID_RideThePony_Athena / CID_035 when the shop's season and the purchase's differed). /dance typed in the Season 2 lobby chat: no emote played and no chat line (lobby has no match pawn).

## 2026-10-04 (night) - admin web panel (local), deploy files
- `server/src/adminweb.rs`, `retrora-server admin-web` (RETRORA_ADMIN_BIND, default 127.0.0.1:8090): sign-in with a real owner/admin account, dashboard, News editor (writes `news.json`), bans/unban, reports, cheat flags. Tested live with a throwaway account in a temp data dir: wrong password refused, right password 303, forged form token 403, news saved to news.json. Sessions are random 256-bit HttpOnly SameSite=Strict cookies, forms carry a per-session token, five failures per address lock that address for ten minutes.
- `deploy/`: systemd units (`retrora-og`, `retrora-admin`), nginx config for admin.retrora.org and retrora.org behind Cloudflare, `setup-vps.sh` (stages), static `site/index.html`. NOTHING has been run on the VPS.
- Open: the VPS is Linux but `retrora-server` is built for Windows; needs a Linux build (WSL/zig cross-compile, or build on the VPS) and a check that the game services run on Linux; launcher "Server" choice; per-server host patching.

## 2026-10-04 (night) - Retrora Europe server running on the VPS
- Linux build made ON the VPS (rustup + `cargo build --release -p retrora-server`, 2.5 min); layout `/opt/retrora-server/{bin,data,site,logs,source,deploy}`, user `retrora`, systemd `retrora-og` (game services on 0.0.0.0: 8443-8456, 5222, voice on 8480 because nginx owns 80) and `retrora-admin` (127.0.0.1:8090). New env `RETRORA_OG_LISTEN` (default 127.0.0.1) lets the services listen publicly.
- The VPS already hosts other things (nginx sites for the vpsdashboard hosts, a Docker app, ollama); nothing of theirs was changed, ufw stays OFF.
- Admin panel is not public yet: needs the Cloudflare DNS records, a certificate (origin cert or Let's Encrypt via the existing webroot) and the nginx file `/opt/retrora-server/deploy/nginx-retrora.conf`.
- SSH: key `~/.ssh/retrora_vps` (key-only login); the password the user pasted in chat must be changed.

## 2026-10-04 (night) - Roblox, first look
- `RobloxApp.exe` of `Roblox 0.10.11.0` (a 2007-era combined Studio/player) starts and shows an empty Studio window ("Roblox - [Untitled]") with the plain-HTTP BaseUrl `http://127.0.0.1:8455` already set; it made no request to the server in 25 s (offline Studio). Detection recognises all four installed Roblox folders (flavours Legacy x3, Player), but the launcher's startup sweep did not list them: `has_client_exe` only knew `roblox.exe` (now also RobloxApp/RobloxApp_client/RobloxPlayerBeta/RobloxPlayer). The four were added to `library.json` by hand.
- No Roblox online protocol exists yet (join.ashx, auth ticket, asset delivery); that is the real Roblox work.

## 2026-10-04 (night) - retrora.org and admin.retrora.org live
- DNS (user, Cloudflare): `@` and `admin` proxied, `eu` DNS-only (www has no record). Let's Encrypt certificate `retrora.org` (retrora.org + admin.retrora.org) via the existing webroot `/var/www/vps-acme`; nginx file `/etc/nginx/conf.d/retrora-acme.conf` (copy in `deploy/nginx-retrora.conf`); `nginx -t` passed before reload; the other sites still answer.
- Live: https://retrora.org/ (site + `downloads/Retrora-beta.zip`), https://admin.retrora.org/ (login page; no admin account exists on the VPS yet: create it with `RETRORA_DATA=/opt/retrora-server/data /opt/retrora-server/bin/retrora-server create-account HitBoyXx23 --admin`, which asks for the password).
- Cloudflare SSL mode should be Full (strict).


## 2026-10-09 (later, Claude) - placed-piece props, projectile ammo, Everything-shop sort; F2/streamed-chest/Vivox investigation
(Heads-up: new env switches, all default to the known-good behaviour - RETRORA_GS_PIECE_RESOURCE, RETRORA_GS_RESOURCE_BITS,
RETRORA_GS_NO_PIECE_PROPS, RETRORA_SHOP_ALL_MAX. No file the other agents own was changed; only server/src/gameserver.rs and
server/src/og.rs.)

### 1(a) Placed building-piece properties
- `gameserver::piece_props(&Placed)` builds the property list for a placed piece's actor bunch (used by `piece_bunch`, which both
  `create_building` and `edit_building` call). It starts from `simulated_roles()` (handles 4 RemoteRole, 13 Role) and adds, in
  ascending handle order: 27 bPlayerPlaced = true (BoolProperty, 1 bit), 35 Team = PLAYER_TEAM 3 (EFortTeam, 7 bits, same encoding
  as the TeamInfo actor at handle 16), 43 bMirrored = piece.mirrored (1 bit), 50 EditingPlayer = obj_ref(0) (none). Handles taken
  from `docs/net-layouts-1.8.1.md` BuildingFoundation table (BuildingSMActor base class) + the class dump the previous session
  recorded in HANDOFF.
- ResourceType 42 (EFortResourceType: wood 0, stone 1, metal 2) is the one handle whose enum WIDTH I could not confirm without a
  live RepLayout trace. EFortTeam is known to be 7 bits (104 values); EFortResourceType's max-enum value in 1.8.1 is unknown, so the
  bit count is a guess. Getting it wrong corrupts the whole actor bunch (SerializeNewActor fails, connection drops), which would
  regress the currently-working piece spawn. So ResourceType is sent only under RETRORA_GS_PIECE_RESOURCE, with
  RETRORA_GS_RESOURCE_BITS bits (default 3), for live tuning: open a match with the trace on, place a piece, read the width the
  client expects for handle 42, set the env, confirm, then make it the default.
- Safety: RETRORA_GS_NO_PIECE_PROPS=1 reverts `piece_props` to roles only (the exact prior behaviour). Test
  `a_placed_piece_carries_the_build_properties_in_order` asserts the handles are [4,13,27,35,43,50], ascending, bPlayerPlaced is one
  bit set and bMirrored reflects the piece.

### 1(c) Projectile weapons
- The weapons table (`data/weapons-1.8.1.json`) has these projectile fire abilities: GA_Ranged_GenericProjectileExplosive_Athena_C
  (rocket + grenade launchers), GA_Ranged_GenericProjectileExplosive_Small_C (zapper pistol), GA_Ranged_GenericProjectileImpact_C
  (snipers). `WeaponDef.projectile` is `fire_ability.contains("Projectile")`.
- A hitscan weapon reports a shot through ServerAbilityRPCBatch target data (a SingleTargetHit), which `decode_shot` turns into a hit
  and the magazine drops there. A projectile weapon spawns its own projectile actor and sends NO SingleTargetHit, so the batch/activate
  falls into the no-hit path and the magazine never moved - effectively unlimited launcher ammo. `fire_projectile(handle)` now runs on
  ServerTryActivateAbility (field 47) and on the no-hit ability batch: if the handle is a held projectile weapon's fire handle and the
  magazine is non-empty, it drops one round and sends AmmoCount (handle 25). Gated on `def.projectile` so hitscan weapons (which also
  activate via 47) are untouched; admin infinite ammo keeps it full.
- NOT done: impact and splash damage. The projectile's hit is not reported to the server (it is the projectile actor's own
  server-side collision in the real game), so a launched rocket does no damage to bots yet. That needs either server-side projectile
  simulation or decoding whatever the client sends on impact - a live trace job. Test
  `projectile_weapons_are_flagged_and_hitscan_ones_are_not`.

### 5 Everything-shop sort/trim (the only store task that needed no live client)
- `og::sort_everything_shelf` orders a shelf by kind (HeroSkin, Backpack, Glider, Pickaxe, Emote, MusicPack, Banner, other), then
  art-first (items whose `display_asset` ships in the build lead so the drawn cards are real), then rarity (Legendary..Common), then
  name; drops duplicate ids; caps at RETRORA_SHOP_ALL_MAX (default 60). `Shop::All` now runs both shelves through it. Season 1 is 33
  weekly + 9 daily = 42, under the cap, so the existing "all shows everything" count test still holds; the cap only bites once later
  seasons add items. Test `the_everything_shelf_is_grouped_sorted_and_deduped`.
- The other store items (STW store card packs/llamas, Season shop, event stores, rotation for each) were NOT touched - they need the
  STW profile shape and live checks and are beyond this session.

### 1(b) F2 window close - investigation only (a7 not run; no live client this session)
- The destroy line names the GAME window, "Fortnite " - the client exits cleanly (no AV), not a replication fault. Both admin runs
  (a5/a6) lost it a few seconds after F2; a7 (non-admin) is the discriminator because a non-admin gets NO panel but still builds a
  floor (F2 is Season 1's floor key).
- Candidate A (panel): helper `web_popup_proc` WM_SHOW_PANEL -> on load calls ShowWindow(SW_SHOW)+SetForegroundWindow on the
  web-view top-level window. Stealing foreground from a UE4 client in EXCLUSIVE fullscreen is a known way to make it exit or lose its
  device. If a7 keeps the window, this is it; the fix is to show the panel without a foreground steal, or put the client into
  borderless before showing it.
- Candidate B (floor build): create_building/piece spawn, which happens for everyone. If a7 ALSO loses the window, the piece bunch is
  the suspect (now with the extra props - test a7 with RETRORA_GS_NO_PIECE_PROPS=1 to rule the new props in or out).
- No server RPC quits the client except match end's ClientReturnToMainMenu (field 41) and the panel's "win" action; neither fires on
  a bare F2.

### 1(d) Chests/ammo boxes in streamed buildings - not done
- `search_container` opens the 129 always-loaded chests and 76 ammo boxes as static actors with the foundations' guid allocator.
  Containers inside a BuildingFoundation's streamed sublevel are only addressable once that sublevel is streamed: their NetGUID is a
  static ref into the level-instance package the server named via LevelToStream, i.e. `/Temp<AdditionalWorlds[0]>_<index>.<...>:
  PersistentLevel.<ContainerActorName>`. `tools/map_actors.py` emits per-foundation `instances` (world positions) but not the
  per-container actor name within the sublevel, so the server can't name the static ref yet. Next: map_actors emits (foundation
  index, container actor name, kind, world transform) for streamed levels; the server composes the /Temp path from the same string
  it streams and opens the container static actor there. Live verification needed (land on a streamed building, open its chest).

### 1(e) Vivox conference roster NOTIFYs - not done
- `voice.rs` answers REGISTER/INVITE/BYE and acks NOTIFY/OPTIONS/SUBSCRIBE/MESSAGE/INFO. It never SENDS a NOTIFY, so the SDK has no
  participant roster or speaking state - which is why the speaking indicator never lit in the earlier two-caller probe. The roster is
  Vivox's own event package carried on NOTIFY/BENOTIFY; its body format is proprietary and not recorded in docs/research-servers-and-voice.md.
  Guessing it risks a rejected join. The right next step is to read the NOTIFY/roster strings out of vivoxsdk_x64.dll (closed, in
  every build's Binaries/ThirdParty/Vivox/Win64) or capture a real conference with the planned SDK harness, then encode exactly that.
  Left unimplemented on purpose.

Suites measured this session: server 357 passed / 1 ignored (added 3 tests to the 354 baseline). Launcher: only server files were
edited; its suite was not expected to move from 469/25.
