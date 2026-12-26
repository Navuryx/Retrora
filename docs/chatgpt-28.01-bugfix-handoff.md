# ChatGPT Bugfix Handoff: Fortnite 28.01, Priority Native Builds & RAC

Updated: 2026-12-26
Status: **Browser webports (`1.8.1` and `28.01` Winterfest) are PAUSED / SET ASIDE.**
Active native Windows focus: **`28.01` (Ch5S1)**, **`12.41` (Ch2S2)**, **`13.40` (Ch2S3)**, **`11.31`/`11.40` (Ch2S1)**, and **`1.8.1` (Ch1S1)**.

---

## 0. Mandatory Repo Rules (Read Before Editing)

> **Active Collaboration Split (2026-12-26):**
> - **Already fixed by Antigravity / Claude (do not overwrite):**
>   - `server/src/og.rs` (`8098-8122`, `8190-8225`, `8292-8306`, `21705-21717`): Item Shop `DenyOnItemOwnership` kept on outfits+backblings, clean type subtitles instead of repeating titles, complete `crew_28_entry()` metadata. Deployed to `retrora-og` (`retrora-server-20261226f`).
>   - `src/catalog.rs`: fixed `Chapter 2 · Season 12 · 12.41` archive heading normalization (`24/24` tests passed).
>   - `rac/`: windowless hardened `RetroraAntiCheat.exe` / `RetroraAntiCheatSetup.exe` live on `rac.retrora.org/lol`.
> - **Please take these next (ChatGPT):**
>   1. `helper/src/modern.rs`: `RetroraCollection` already logs `top_level 12 -> 13` and `RegisterTab -> 1` live! Now verify the tab button label/icon and populate child toggles via `AddSetting` (`0x19c57d4`).
>   2. `server/src/og.rs:7995-8078`: extract real cooked `DAv2_*` paths from `28.01-CL-30313795` IoStore for the 32 missing `2023-12-25` offers (15 Daily items had recycled TMNT spray art in `qa/2801-shop-winterfest.png`). Do not guess paths.
>   3. `server/src/og.rs:19179`: `the_engine_hotfix_sets_up_the_chat_connection` fails on `localhost` (`Domain=localhost:8444` vs expected `127.0.0.1:8444`).
>   4. Runtime playtest verification of `Shatterpoint`, `1v1 Build Fight`, `Creative Island`, `{OPTION}`, `{PLAYERS (SQUADS) LEFT}`, and `retrora-global` chat leave/rejoin.
>   5. Continue `server/src/mfa_factor_storage.rs` and `server/src/tests.rs` updates.

1. **Read `AGENTS.md` first** and never edit files owned by another active task without coordinating through `HANDOFF.md` (append-only).
2. **Always sync helper DLL to ALL paths** after building `helper`:
   - `target\release\xinput1_3.dll`
   - `target\release\retrora-helper.dll` *(CRITICAL: `Retrora.exe` overwrites the build's `xinput1_3.dll` from this file on every launch!)*
   - `E:\Retrora\builds\28.01-CL-30313795\28.01-CL-30313795\FortniteGame\Binaries\Win64\xinput1_3.dll`
   - `E:\Retrora\builds\12.41-CL-12905909\v12.41\FortniteGame\Binaries\Win64\xinput1_3.dll`
   - `%LOCALAPPDATA%\Retrora\builds\1.8.1-CL-3729133\Fortnite\FortniteGame\Binaries\Win64\xinput1_3.dll`
   - `dist\Retrora-Portable-ManualUpdate-1.0.0\retrora-helper.dll`
   - `%LOCALAPPDATA%\Programs\Retrora\retrora-helper.dll`
3. **Never launch `FortniteClient-Win64-Shipping.exe` directly** (skips host patching and hits Epic error `1015`). Always launch through `Retrora.exe` (or `RETRORA_PLAY=28.01`).
4. **Keep all builds at version `v1.0.0`** until `28.01` ships.
5. **No console windows** on any non-server binary (`retrora.exe`, `RetroraSetup*.exe`, `RetroraAntiCheat.exe`, `RetroraAntiCheatSetup.exe`, `Retrora181.exe`, `RetroraAdmin.exe`, `retrora-creator.exe`). Only `retrora-server.exe` keeps a console.
6. **Zero em dashes** on launcher and website UI copy. Square UI (`border-radius: 0`) on download/RAC pages.
7. **Always verify live & push to both remotes**: `origin master` (`Navuryx/Retrora.git`) and `source main` (`Navuryx/retrora-source.git`, detached worktree `E:\Retrora\tmp\retrora-source-wt`). Never force-push or commit `rac/signing/ticket.key`, `.env`, keystores, or `dist/`.
8. **Use PowerShell 5.1 syntax** (`;`, not `&&`). Run tests:
   - `cargo test --manifest-path helper\Cargo.toml`
   - `cargo test --manifest-path rac\Cargo.toml`
   - `cargo test --manifest-path server\Cargo.toml`
   - `cargo test --bin retrora`

---

## 1. Native `Retrora` Settings Tab (`28.01`)

### What is already done (`helper/src/modern.rs:4288-4485`, commit `b9da8147`)
- Verified PE RVAs in `FortniteClient-Win64-Shipping.exe` (`28.01-CL-30313795`):
  - `UFortGameSettingRegistry::OnInitialize`: vtable slot `0xd8c4ae0` -> `0x259ed40` (confirmed firing hook log).
  - `RegisterSetting`: `0x259f038`
  - `NewObject<UFortSettingCollection>`: `0x25bfd94`, class global `0x117cc588`
  - `DevName` (`FString`) setter at `col + 0x88`: `0x3cc2db0`
  - `DisplayName` (`FText`) at `col + 0x98`: `FText::FromString` `0x2736ac0`, `FText::operator=` `0x3cc322c`, `FText::~FText` `0xf244f4`, `FString::~FString` `0xf2b520`
  - `UGameSetting::Initialize(LocalPlayer)`: vtable slot `+0x2b8`
  - `UGameSettingCollection::AddSetting`: `0x19c57d4` (`fn(col, setting, b_add_to_front: u8)`)
  - `UFortSettingsScreen::NativeOnActivated`: vtable slot `0xcdcb1d8` -> `0xa6697e4` (confirmed firing hook log)
  - `TabLookup` (`TMap<FName, FFortSettingsTabDataEntry>::Find`): `0xa661918` (on `this + 0x5f8`)
  - `UFortTabListWidgetBase::RegisterTab`: `0x25b1b48` (`fn(tab_list, tab_name_id, button_class_ptr, label_info_ptr, content_instance) -> u8`)
  - `FFortTabButtonLabelInfo`: ctor `0x25b3880`, copy `0x25b3140`, dtor `0x25b2e70`, `DisplayName` `FText` at `+0x0`, `IconBrush` at `+0x20`, size `0x108`
  - `FName` from wide: `0x10933bc` (`fn(*mut u64, *const u16, u32)`)
- **No `F10` hotkey and no floating pill popup** — the user explicitly rejected both. Tab goes in the slot immediately right of Account & Privacy.

### Remaining bugs to fix here
1. **Verify tab button label & icon render cleanly** when `Settings` is opened (`retrora-helper.log` must show `RegisterTab(RetroraCollection, id=...) -> 1`). Note: `UFortSettingsScreen::HandleTabButtonCreated` (`0x9e4d2a0`) also calls `TabLookup(this + 0x5f8, &TabName)` — if the button renders blank/missing icon, either insert `RetroraCollection` into the `TabData` `TMap` before calling original `NativeOnActivated` OR set label info on the tab button returned by `GetTabButtonBaseByID` right after `RegisterTab`.
2. **Prevent duplicate tab registration** if `NativeOnActivated` fires multiple times (guard per `tab_list` or verify `RegisterTab` rejects duplicates cleanly).
3. **Populate actual child settings inside `RetroraCollection`** using `UGameSettingCollection::AddSetting` (`0x19c57d4`), reading and writing `%APPDATA%\Retrora\retrora-settings.json` (`helper/src/retrora_settings.rs`):
   - `Simple Edit` (toggle)
   - `Simple Build` (toggle)
   - `Stretched Resolution` (toggle + `1440x1080` preset)
   - `Zero Input Delay / Tweaks` (toggle)
   - `Show Ping (ms)` (toggle — **must stay hidden outside active matches!**)
   - `Max FPS` (`0` = unlimited, `120`, `144`, `165`, `240`, `360`)

---

## 2. `Shatterpoint` Mode (`playlist_retrora_shatterpoint`)

### What is already done (`server/src/og.rs` & `helper/src/modern.rs`, commit `5c1dad1d`)
- Replaced `Retrora Blitz` with original mode **`Shatterpoint`** under **`By Retrora`** (zero `"Blitz"` naming).
- Configured rules: full `100` siphon + overflow shield, weapon upgrade flag, low-gravity surge boost flag, `1.45x` Fracture Zone storm speed, rare starting tier.

### Remaining bugs to check & fix
1. **Discover tile UI**: verify `Shatterpoint` appears cleanly under `By Retrora` with valid thumbnail artwork (no broken image / green silhouette / missing title / missing description).
2. **Verify `Ready -> Checking for Updates -> Matchmaking -> Cancel` flow** works identically to stock BR (`UE5_PENDING_CUSTOM_PLAYLIST` in `maybe_arm_play_browse()`), rather than skipping straight to the loading screen.
3. **Verify in-match rules actually fire at runtime**:
   - Full `100` siphon + overflow shield on elimination.
   - Low-gravity surge boost active in match.
   - Fracture Zone storm ticks at `1.45x`.
   - Rare starting weapon tier + upgrade behavior.
4. **Remove Ranked from the general mode list UI** (Ranked should only be controlled by the Ranked toggle).

---

## 3. UI Bugs (`28.01` & Launcher)

1. **`{OPTION}` / `{Option}` placeholders in Settings** (`server/src/og.rs` & `helper/src/modern.rs`):
   - Fixed KWS `definition.ageBracket` (`{ "defaultValue", "enforcedLimit" }`), `"falseRestrictive"` on `"true"` booleans, `translations: { label, userNotice, parentNotice }`, 8 missing KWS keys, `GET /profile/privacy_settings`, `PATCH`/`PUT /party/.../privacy`, and `repair_supervised_option_setting()` for `value_type == 0`.
   - **Verify live in Settings -> Audio / Voice Chat / Account & Privacy** that **zero** `{OPTION}` or `{Option}` tokens remain anywhere!
2. **`{PLAYERS (SQUADS) LEFT}` HUD token** (`helper/src/modern.rs:9451-9509`):
   - `ue5_sync_helios_match_hud` writes `PlayersLeft (+0x1510)`, `PlayerBotsLeft (+0x24bc)`, and `TeamsLeft (+0x1660)` and broadcasts `gs + 0x14d0`.
   - **Verify in-match HUD** shows `100` alive online (`1` human + `99` filler bots; offline = `1` + chosen bot count) and clean numeric team/squad label instead of literal `{PLAYERS (SQUADS) LEFT}`.
3. **FPS/Ping counter overlap in Settings**:
   - `retrora_settings::set_in_match(bool)` hides our red `XX ms` badge outside active matches (already wired to `reset_helios_match_state()` and match start).
   - Check Fortnite's own top-right `bShowFPS` overlay (`221.63 FPS / 4.51 ms`) overlapping `OPTIONS >` in Voice Chat panel and `Window Mode` description in Settings (`retrora_settings.rs:291` sets `bShowFPS` based on `show_ping`). Consider keeping `bShowFPS` independent or suppressing in menus.
4. **`LogTextFormatter` warning for `{MinFPS}`** (seen in `FortniteGame.log:21825`):
   - `Note: Changing the framerate setting above "{MinFPS}" might lower your Quality Presets.` — minor polish if reproducible on screen.
5. **Launcher Play tab label bug (`12.41` Ch2S2)**:
   - Live screenshot `retrora-playtest-launch.png` showed **`Chapter 2 · Season 12 · 12.41`** instead of **`Chapter 2 · Season 2 · 12.41`**.
   - Inspect `src/catalog.rs:363` (`season_label`), `src/library.rs`, and where `build.label` is composed/migrated from `library.json` (`"Chapter 2 Season 2 · 12.41"` -> make sure `season_label` doesn't parse `"12"` from `"12.41"` or double-prefix `Chapter 2`!).
6. **Launcher console audit**:
   - Verify `target\release\retrora.exe`, `RetroraSetup*.exe`, `RetroraAntiCheat.exe`, `RetroraAntiCheatSetup.exe`, `Retrora181.exe`, `RetroraAdmin.exe`, and `retrora-creator.exe` ALL stay PE subsystem `2` (`GUI`), and every child `Command::new` (`sc.exe`, `retrora-server.exe`, `RetroraAntiCheat.exe`) passes `CREATE_NO_WINDOW` (`0x0800_0000`).

---

## 4. Gameplay & Feature Bugs (`28.01`)

1. **`1v1 Build Fight` floating arena (`helper/src/modern.rs:3217-3371, 3455-3566`)**:
   - Fixed root cause of 18 consecutive round resets: set `bForciblyStructurallySupported` (`*(actor + 0x7ca) |= 0x10`) before `FinishSpawningActor` and after `InitializeKismetSpawnedBuildingActor`, set `bPlayerPlaced` (`*(actor + 0x4be) |= 0x40`), and passed `bUsePlayerBuildAnimations = 0`.
   - **Verify live**: spawn on opposing V-ramp, fight the Builder bot (or remote human), confirm floor never collapses, and add a center-floor liveness check in `tick_buildfight_1v1` if `fell_off` triggers repeatedly.
   - **Check Ready flow**: clicking Play on `1v1 Build Fight` must show `Ready` / matchmaking state before loading screen.
2. **Creative Mode (`helper/src/modern.rs:3376-3419`)**:
   - Uses the same `spawn_arena_building` fix for the `11x11` sandbox platform at `Z=1024`.
   - Verify Creative does **not** dump the player on BR island with unwanted BR loot or camera shake, and confirm double-jump flight works cleanly.
   - Ensure Creative is categorized as a Fortnite mode (NOT `By Retrora`).
3. **V-Bucks Shop, Receipt, Battle Stars, Crew & Item Shop (12/25/2023)**:
   - `CurrencyStorefront` is now **completely omitted** unless `V-Bucks shop (free)` is selected (`server/src/og.rs`).
   - V-Bucks receipt uses IE11 Edge emulation (`FEATURE_BROWSER_EMULATION=11001`) + monochrome black-and-white receipt (no count-up animation, no blue card fallback).
   - **Verify live**:
     - Buying V-Bucks shows black loading screen -> monochrome receipt -> wallet updates cleanly with zero `WE HIT A ROADBLOCK` errors.
     - Buying Battle Stars works and grants tiers/rewards immediately.
     - Buying Fortnite Crew works.
     - Item Shop matches the 12/25/2023 rotation (no V-Bucks packs mixed into cosmetic shop when V-Bucks shop mode is disabled).
4. **In-game `Insert` (`0x2d`) Admin Menu**:
   - Confirm `Insert` opens the admin menu for `HitBoyXx23` (online admin/owner), everyone in offline mode, and host/allowed players on private servers.
5. **Core BR Gameplay & Physics**:
   - Verify **mantling**, **Battle Bus path/line**, **camera/FOV after landing** (no lingering bus camera shake or skin window), **map rendering**, **inventory/hotbar**, **emotes** (including `Hoppin Dih`), **Ship It Express**, **Team Rumble**, **BR Build**, and **BR Zero Build** (check for any crash on BR start).
6. **Bots & Difficulty**:
   - Keep **player bots** to the original 5 + Pro (`FNC Pro` rare `1-5%` spawn rate).
   - Separate **Boss AI difficulty** (Easy / Hard / Insane = OG season AI, online uses OG season AI like Oscar regenerating in Ch5S1).
   - Ensure bots have personalities, can emote, and online mode counts **`100` players** (`1` human + `99` filler bots; offline = user-selected bot count + separate teammate bot difficulty setting).

---

## 5. Voice Chat & Text Chat Bugs (`28.01`)

1. **Global Text Chat (`retrora-global`)**:
   - `FortniteGame.log:20805` previously showed `MUC: JoinPublicRoom failed. Another operation already pending for room retrora-global` after leaving the room.
   - **Fixed in `server/src/og.rs:6065-6082, 6269-6278`** (deployed as `retrora-server-20261226e` on `retrora-og`): `type="unavailable"` MUC presence now returns `type="unavailable"` + status `110` and removes the member via `xmpp_ws_leave_room`.
   - **Verify live**: join lobby -> enter match -> return to lobby -> confirm `retrora-global` leaves and rejoins cleanly with **zero** `Another operation already pending` warnings in `FortniteGame.log`.
2. **Voice Chat**:
   - Confirm `UFortVoiceSettingsDisplay::IsVoiceChatAllowed - bParentalControlsEnabled: 0 - CanUseVoiceChat: 1 - DisabledByParentalControls? 0 - DisabledBySocialBan? 0` remains green when parental controls are disabled.
   - Verify **Parental Controls button** disappears completely when `disable_parental` is `true` and works normally when `false`.
   - Verify **Voice Chat** panel shows real selectable options (NOT `{OPTION}`), connects cleanly to voice channel in Party & Game without errors, and never bans admins/owners while still allowing RAC monitoring of chat/voice.
3. **Cross-version Chat & Locker**:
   - Check `1.8.1` chat server and skin display (owner reported skin spot empty + chat server broken on `1.8.1`).
   - Verify locker items/V-Bucks sync across versions while **equipped loadout stays per-version** unless optional `sync equipped` toggle is enabled.

---

## 6. Pre-Existing `server` Test Failures to Fix (5 total)

From `cargo test --manifest-path server\Cargo.toml` (`967 passed, 6 failed`; 1 intentional `CurrencyStorefront` test already fixed):
1. `auth::staged_mfa::tests::enrollment_remains_inert_until_confirm_and_cannot_replace_factor` (`server/src/mfa_factor_storage.rs:500`)
2. `og::tests::creator_custom_match_keys_stay_off_public_playlists` (`server/src/og.rs:20783`)
3. `og::tests::the_engine_hotfix_sets_up_the_chat_connection` (`server/src/og.rs:19145` - `payment_service_ini("")` now emits `OnlineAccountSocialTagsServiceMcp` block even for empty host; decide whether to update the test or guard the empty-host return)
4. `og::tests::dev_locker_follows_the_named_account_across_native_builds_and_platforms` (`server/src/og.rs:19657`)
5. `tests::vbucks_pack_purchase_credits_the_account_wallet_once` (`server/src/tests.rs:203` - missing `@modern` `common_core` row)

---

## 7. Priority Native Build Matrix (`1.8.1`, `Ch2S1`, `Ch2S2`, `Ch2S3`, `28.01`)

| Build | Season | Installed Locally? | Next Step |
| --- | --- | --- | --- |
| `28.01` (`CL-30313795`) | Ch5S1 Winterfest | Yes (`E:\Retrora\builds\28.01-CL-30313795`) | Complete playtest items in Sections 1-5 |
| `12.41` (`CL-12905909`) | Ch2S2 | Yes (`E:\Retrora\builds\12.41-CL-12905909`) | Fix `Chapter 2 · Season 12` label, smoke-test launch/auth/skin/match with `80226F6D` helper |
| `1.8.1` (`CL-3729133`) | Ch1S1 | Yes (`%LOCALAPPDATA%\Retrora\builds\1.8.1-CL-3729133`) | Smoke-test skin display, locker sync, and chat server on `80226F6D` helper |
| `13.40` (`CL-14008768`) | Ch2S3 | No (server table wired at `og.rs:9587`) | Download locally & verify UE 4.25 `curl_easy_setopt` / login / locker / match |
| `11.31` / `11.40` | Ch2S1 | No (server table wired at `og.rs:9569,9571`) | Download locally & verify UE 4.24 `curl_easy_setopt` / login / locker / match |

---

## 8. RAC (Retrora Anti-Cheat) Notes

- See `docs/rac-hardening-and-kernel-roadmap.md` for full details and honest ring-0 kernel driver roadmap (EV cert + Microsoft WHCP attestation signing).
- Both `RetroraAntiCheat.exe` and `RetroraAntiCheatSetup.exe` are now **`SUBSYSTEM:WINDOWS` (`2`, zero console)**, stripped, thin-LTO, single-CGU, with rolling-XOR string obfuscation (`rac/src/obf.rs`), `NtQueryInformationProcess`, `DR0..DR3` hardware breakpoint checks, unbacked RWX memory scan (soft signal), and expanded BYOVD driver list.
- Live manual install page: `https://rac.retrora.org/lol` and `https://rac.retrora.lol/lol`.
- Note: `rwx_regions` returned `13` on a clean `28.01` launch (UE5/GPU/Discord/helper naturally create RWX pages) — **never** turn `rwx_regions` into an instant auto-ban!
- Investigate why launching `Retrora.exe` after starting `RetroraAntiCheat.exe --console` stopped PID `5820` once (check whether `Retrora.exe` sends `SHUTDOWN` on exit or restart).
