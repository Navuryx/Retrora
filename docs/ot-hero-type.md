# 0.6.5: `Failed to serialize hero type from <empty>` (partial analysis, 2026-10-04, Claude)

Tool: `tools/xrefs32.py` (new, 32-bit companion of `xrefs.py`) on `FortniteClient-Win32-Shipping.exe`
of `Build OT0.6.5`.

## What the failing function does (virtual addresses, image base shown by pefile)
The string `Failed to serialize hero type from %s` is pushed at `0x82f56f`, inside a function that ends
at `0x82f59e` (`ret 4`). In outline:
1. `esi` points at an `FString` (`[esi]` data, `[esi+4]` length): the **incoming hero type text**. If its
   length is 0 the code jumps to `0x82f55b`, which logs the error with an empty string and leaves.
2. If it is non-empty it copies the text, calls `0x6eeae0` (an object lookup by name), then checks the
   result is a `UFortHeroType` (`push 0x2668a10; call 0x93c8d0` = the class object; the `+0x58 / +0x5c`
   compare is an `IsA` test) and stores the hero type pointer at `[ebx + 0x80]` of the party member
   state (`FortPartyMemberState`).
3. So the party member state is handed a hero-type **name string**, and ours is empty.

## What that means
The string is read from the party member's data (`com.epicgames.party.memberdata` over XMPP, our
`server/src/xmpp.rs`) that the client itself publishes for the local player; an empty text means the
client's own "current hero" produced no hero type name when it built that data. The profile is
queried before the party is created (`QueryProfile profile0` rev 3, then `QuestLogin`), so what the
client reads is the profile's hero item for the selected loadout.

## Next steps (for Space Bunny L9 / N2)
- Find the code that WRITES the member data's hero type: search the exe for the UTF-16 string
  `HeroType` / `HeroTypeRefName` (both are in the name table) and `GetHeroTypeBP`/`GetCurrentHero`;
  disassemble the function that fills the string and see which profile item field (an item attribute,
  the item's `templateId`, or the loadout's `crew_members.commanderslot` item) it follows.
- Check what `0x6eeae0` looks the name up in (hero type objects live under `/Game/Heroes/Class_*`, so
  the expected text is probably `Class_Commando` / the asset path, not `Hero:Class_Commando`).
- Tried server-side without effect: heroes `Hero:Class_*` with `hero_name`, `mode_loadouts`,
  `equipped_cosmetics`, `selected`; `CampaignHeroLoadout:defaultloadout` with `commanderslot`;
  `selected_hero_loadout`; backfill of stored profiles (`mcp::ensure_ot_hero_attributes`).

## Update 2026-10-04 (evening): where the empty string comes from
- The failing function starts at `0x82f3b0`; callers: `0x805230`, `0x81dd59`, `0x833dad`.
- `0x81dd59` (the local player's own data): it calls a virtual method (`vtable+0x150`) on the object at `[edi+0x30c]` and passes the returned name string in. If that object pointer is null the call is skipped; if the method returns empty, the error is logged. `[edi+0x30c]` is therefore the local player's current hero object (a `UFortHero` built from the profile), and `+0x150` is the method returning its hero-type name.
- `0x805230` / `0x833dad` re-apply the string stored in the member state at `+0x68` (received member data).
- Experiments that did NOT change anything (fresh `@ot` profile each time): `hero_name` as `Class_Commando` and as `Commando`; `selected: true` on the first hero.
- So the question is how the client picks its current hero from `profile0` (a hero item "selected" by an attribute or loadout it did not find). Next: disassemble the function that fills `[edi+0x30c]` (writer of that field; search for `mov [reg+0x30c]`) and read what profile data it uses. Names near it in the client's table: `FortSavedModeLoadout`, `HeroModeLoadout`, `CachedModeLoadout`, `CachedPlayerLoadout`, `FortWorldPlayerLoadout`, `playerLoadout`, `ServerSetHero`, `SetHeroModeLoadout`, `Mode_Loadouts`.

## Update 2026-10-04 (night, Claude): who fills `[edi+0x30c]`
- The function at `0x81dd59` is the loop that rebuilds the member data of every party member; `edi` is the party context, `[edi+0x30c]` the local player's hero-type object and `[edi+0x32c]` a neighbouring value.
- The writer of that field that matches the layout is at `0x8ae48c` (`mov [esi+0x30c], ebx`): `ebx` is the result of a virtual call `[obj]+0x174` on another object (`edi` there), accepted only if it passes an `IsA` test against the class at `0x2668a10` (the same `UFortHeroType` class the failing function checks), else it is stored as null. The next line stores `call 0x752d30` at `+0x32c`.
- So the empty text means `[obj]+0x174` returned null for the local player: the client could not turn the profile's selected hero into a `UFortHeroType`. If the field were null, the `0x81dd59` call is skipped (no log); the error then comes from `0x805230` / `0x833dad`, which re-apply the stored member text (empty).
- Loose content has the hero types as `Content/Heroes/Class_{Commando,Constructor,Ninja,Outlander}.uasset` and the hero item class is not among them (`Content/Items` has no Heroes folder), so the hero **item** template may be resolved by a different path than `Hero:Class_<Name>`.
- Not done: identify the class of `obj` at `0x8ae45d` and read its method at vtable `+0x174`; run the client with a profile variant per hypothesis. Both need the launcher and `retrora-server` (pid 9348 when this was written) closed, because only one client and one set of ports can be up.

## Update 2026-10-04 (13:25 local, Claude): live runs, and what they rule out
- Method that works now: `tools/run-ot.ps1 -Watch 80 -Extra '-forcelogflush'` (without `-forcelogflush` the 0.6.5 log is cut at 4096 bytes because the window cannot be closed gracefully). Both servers and the launcher must be closed first.
- The function at `0x8ae3d0` is "copy the player state into the party member": `edi` = the local `AFortPlayerState`, `[edi]+0x174` = its hero type (null here), `[edi]+0x1c0` = a name string, results stored at `+0x30c`/`+0x32c`.
- Run 1: the stored profile (hero items `Hero:Class_*`, loadout, `selected_hero_loadout`): `Full profile update` completes, `Failed to serialize hero type from` twice, **no** `Failed to find HeroType for Hero with Template`.
- Run 2 (fresh empty data folder, hero template `Hero:HID_Commando_ShockDamage_SR_T01`, a name that cannot exist): same, and again **no** `Failed to find HeroType...`. A nonexistent template would log that if the client built hero objects from the profile on load. So heroes are not built at profile load; the client builds them later (home base / hero management) or from something other than `profile0` items. Spelling variants of the template therefore cannot be the fix; whatever triggers hero creation is.
- Next experiment that can decide it: find the caller of the `Failed to find HeroType for Hero with Template %s!` function (string at `0x232f340`, use `tools/xrefs32.py`) and read what calls it (item factory vs hero management), then supply what that path needs.
- The `Failed to find HeroType for Hero with Template %s!` message is in the function at `0x75ad20` (vtable `0x2733f74`, slot 28 = `UFortHero`'s per-item initialiser; it calls `0x75af50` to resolve the type into `[this+0x54]`). It never runs on login, so no `UFortHero` is created from our `profile0` heroes. `Content/Items` of this build has no `Heroes` folder (only Badges, CardPacks, Currency, Gadgets, Weapons, Workers), so a hero item has no definition asset to resolve against; the hero types exist only as `Content/Heroes/Class_*`.
- Name table near `hero_name`: `DefaultHeroName`, `attached_character_id`, `primary_trait_abilities`, `secondary_trait_{alpha,beta,gamma,delta}_abilities`, `equipped_cosmetics`, `mode_loadouts`, `static_full_path`. `DefaultHeroName` is not a profile field we set. Next: find who reads `DefaultHeroName` (string `utf16 ~0x2327..`) and whether the front end falls back to it when the profile has no hero.

## Update 2026-10-04 (13:45, Claude): how a hero template is resolved, and more runs that change nothing
- `UFortHero` derives from the worker class. `0x75ad20` (hero) calls `0x75af50` (worker), which calls `0x75a600`: it clears `[this+0x54]`, takes the template id string via `vtable+0x1c4`, normalises it (`0x6f8a70`) and looks it up in a registry at `[manager+0x470]` (`0x6edbc0`, manager from `0x6ee4a0`); a hit gives an object name that `0x6eeae0` loads and checks is a `UFortWorkerType`/hero type, stored at `[this+0x54]`. A miss leaves `+0x54` null, and the log line (`Failed to find ... with Template %s!`) is only printed when the category verbosity is >= 3, so its absence in our logs proves nothing.
- `0x8ae3d0` (the party hero-type writer) takes a **hero item** (not the player state): `[hero+0x44]`/`+0x48` are level values, `[hero]+0x174` the hero type read from `+0x54`. So the empty text means the local hero item exists but its template id is not in the registry.
- The registry is not in `profile0`; it is filled from the build's game data. `Content/Balance/DefaultGameData.uasset` holds `DefaultHero = /Game/Heroes/Class_Commando` and a `DefaultHeroName` field. The key under which a hero is registered is the open question: it is not `Hero:Class_Commando` (any casing), `Hero:class_commando`, nor a made-up id, as the runs below show.
- Runs (fresh data folder each, 75 s, `-forcelogflush`): templates `Hero:Class_*` (stored), `Hero:HID_Commando_ShockDamage_SR_T01`, `Hero:class_commando` + short names, `Hero:Class_Commando` without `hero_name`, plus bogus Worker/Currency/CardPack/Quest ids: login completes every time; `Failed to serialize hero type from <empty>` every time.
- Debug hook added to the server for further tries: `RETRORA_OT_EXTRA_ITEMS=Type:Name,...` adds items (early family only); `RETRORA_OT_HEROES` and `RETRORA_OT_HERO_NAME` already existed. `tools/run-ot.ps1` always uses the real data folder; the scratch copy used here sets `RETRORA_DATA` elsewhere.
- Next: find what fills `[manager+0x470]` (a writer of that field / the function that calls `0x1e77480`'s insert counterpart) and read which key it builds for assets under `/Game/Heroes`.

## FIXED 2026-10-04 (14:30 local, Claude): the hero type error is gone
**Cause:** the early client reads a template id as `Type.Name` (dot), not `Type:Name`. With colons it could not even
split the id, so hero items were silently dropped (that is why no `Failed to find ...` ever appeared). Evidence:
`Config/Fortnite/AssetMigrations.ini` (`Schematic.Trap_...`, `HeroType` -> `Hero`) and the delimiter `"."` in
`0x26eb55c` used by the template splitter at `0x6f8a70`. Found by sending `Hero.Class_Commando` and reading the new
log lines: `Failed to populate item hero-Class_Commando of type Hero.Class_Commando which was mapped to class FortHero`
and `JsonValueToUProperty - Attempted to import UStruct from non-object JSON key for property Mode_Loadouts`.

**Fix (`server/src/mcp.rs`):**
- `ot_wire_form`: the profile sent to the early client has every `Type:Name` template id as `Type.Name`, and each
  hero's `mode_loadouts` as a list of objects (`[{}]`; `RETRORA_OT_MODELOADOUT` overrides with other JSON). The stored profile
  keeps the `Type:Name` form every other build uses.
- `repair_ot_heroes`: a stored profile keeps exactly the four real hero types (a hero whose type the build lacks, such as
  the made-up `Class_Commando_Default` left by earlier experiments, **crashes the client**), the commander slot names one of
  them, and the claimed onboarding quests and `Token:campaignaccess` (no definition in this build) are removed.
- Tests: `early_build_tests` (2), server suite 292.

**Result (real data folder):** `Failed to serialize hero type` count 0; the home base loads with V-Bucks 51,600 and the
HEROES tab open. VAULT, STORE and PLAY are still greyed.

**What is left for Play (Space Bunny can take this):** those three tabs are `DisabledByTutorial`. Claiming the onboarding
quests (`quest-homebaseonboarding`, `...afteroutpost`, with `completion_hbonboarding_*` counters = 1; env `RETRORA_OT_QUESTS`
turns them on for a test) does not enable them: the client starts its tutorial ("Starting Tutorial..." with a third quest
that does not exist in this build, then a blank cloud screen with just the two). Names to read next in the exe:
`Tutorial.TutorialCompleted`, `Homebase_TutorialCompleted`, `Homebase_TutorialStep`, `Homebase_CompletedTutorialLevel1`,
`StartOnboardingMission`, `Failed to start onboarding matchmaking.`, `Onboarding.CinematicSkipped`, and the log line
`Invalid tile info when attempting matchmaking`, which says the tutorial wants a theater tile from `world/info`.

**How to test:** close the launcher and `retrora-server`, then `tools/run-ot.ps1 -Watch 90 -Extra '-forcelogflush'`. Screenshot:
enumerate the process's windows, take the visible one titled `FortniteGame (32-bit...)`, `ShowWindow(h,3)`, `PrintWindow(h,dc,2)`.

## 2026-10-04 (15:10, Claude): what the Play/tutorial gate really is
- **Heroes tab works completely** (screenshot checked): four heroes, levels, stats, ability trees, "Delete Hero". Vault, Store and Play stay greyed.
- The greyed tabs are the **new-player onboarding**, not a missing flag. With quest `Quest.homebaseonboarding` **Active** and its objective counters `completion_hbonboarding_{buildherobuilding,namehomebase,recruithero,watchsatellitecine}` = 1 (`completezone` absent = the tutorial mission itself) the client does what a new player's client does: it sends `MarkNewQuestNotificationSent` and `SetDefaultHero {"defaultHeroId":"hero-Class_Commando"}` (our server answers with the unchanged profile) and shows **"Starting Tutorial..."**. Test switches: `RETRORA_OT_QUESTS=homebaseonboarding RETRORA_OT_ACTIVE=1` (server). With the quests Claimed it goes to a blank cloud screen instead. The default (no quests) leaves the home base with Heroes only.
- "Starting Tutorial..." makes **no network request** and logs `LogParty:Warning: Invalid tile info when attempting matchmaking.` The tutorial start needs a **theater tile**, and `GET /world/info` has `theaters: []`.
- The client's theater structs (from its JSON errors): `FortActiveTheaterInfo.Theaters[] : FortTheaterMapData { UniqueId, DisplayName, TheaterSlot, TheaterType (enum EFortTheaterType: Standard, PvP, PvP2, Tutorial, TutorialGate, Test), bIsTestTheater, Tiles[] : FortTheaterMapTileData { TileType (enum EFortTheaterMapTileType: Normal, CriticalMission, AlwaysActive, Outpost, NonMission), XCoordinate, YCoordinate, TileIndex, Requirements, Missions... }, Regions[] : FortTheaterMapRegionData }`. The client fetches the list as a "Theater Download" and rejects an invalid one with `theater_json_invalid` (so `TileType: "Tutorial"` is wrong; the enum values above are right).
- `RETRORA_OT_THEATERS='[...]'` (server) replaces the list for experiments. A theater of type `Tutorial` with one `CriticalMission` or `NonMission` tile parses but **crashes the client** a few seconds after the home base appears (`Critical error`, no callstack in the log; the minidump in `%LOCALAPPDATA%\FortniteGame\Saved\Crashes` is the way to find which object is null, probably the tile's zone/mission data or the missing `Regions`).
- After the tile is accepted the next step is a **session for the tutorial map**: that is the game-server/host problem of the other builds (`docs/research-servers-and-voice.md`), here for a 32-bit client, where the helper does not exist yet. Candidate shortcut to check first: whether `StartOnboardingMission` opens its map locally (the build has `FortniteHomebase_Cine`, `SatelliteConnection_Cine`, `WorldLightingOnboarding`, `FortniteEmptyDedicated`).

## 2026-10-04 (15:25, Claude): any non-empty theater list crashes the client
Runs with `RETRORA_OT_THEATERS` (each 70 s, fresh data): `[]` fine; `[{}]`, `[{"UniqueId":"t1"}]`, a Standard theater with no tiles and no regions, a Tutorial theater with no tiles, and the same with one `NonMission` or `CriticalMission` tile **all** end in `Critical error` / exit code 3 about a minute in (on the home base). The JSON itself parses (no `LogJson` errors once enum values are right), so the crash is in what the client does with a theater, not in parsing. The client wrote no crash dump this time and the log has an empty `Fatal error!`. To go further one of these is needed: a debugger on the 32-bit client (x32dbg/WinDbg, a download the user must approve), or Windows Error Reporting `LocalDumps` for `FortniteClient-Win32-Shipping.exe` (a registry setting the user must approve).
