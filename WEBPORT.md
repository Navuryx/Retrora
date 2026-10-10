# Fortnite 1.8.1 in the browser (`retrora.org/play/`)

Updated 2026-10-10 (Claude). This replaces the old Remote Play plan that was here: the owner ruled out Remote Play, and
the browser game is now its own engine reading the real 1.8.1 files.

## What it is

`webport/` is a Rust engine compiled to WebAssembly (wgpu: WebGPU, with WebGL2 under `?gl=1`). It reads the 1.8.1
paks straight off the site over HTTP Range requests and draws them. Nothing is modelled or drawn by hand: meshes,
textures, animations, the lobby level, UI art, fonts and strings all come from the build.

The page (`webport/index.html` plus `webport/frontend.js`) is the client's front end rebuilt in HTML, because UMG widgets
cannot run outside Unreal. It uses the widgets' own art, fonts and wording (see `docs/web-assets-1.8.1.md`).

## The flow

1. **Loading screen**: `FORT_Load_BattleRoyale` over Fortnite blue, with real progress.
2. **Log in**: email and password against `api.retrora.org` (the same calls as `/portal/`), or a saved token.
   This is a change from the old rule "sign-in only at `/portal/`": the owner asked for a login screen in `/play/`.
3. **Select Game Mode**: the two tiles of `SubgameSelectScreen` (Battle Royale key art, `FORT_Load_Atlas`). Save the World
   is marked coming soon.
4. **Lobby**: the real 1.8.1 lobby, `Frontend_Lobby_Halloween` (see below), through the `Frontend_Lobby` party camera,
   with your character on the first party spot in the lobby idle. PLAY, LOCKER, ITEM SHOP, CAREER tabs; READY UP.
5. **Ready Up**: joins the shared online match (`wss://retrora.org/match/`); if the server is not reachable within
   6 seconds, an offline match against bots starts instead and says so.
6. **Match**: the battle bus, skydive and glider, walking on the island's own collision, 3 guns and the pickaxe, chests,
   ammo boxes, floor loot, 24 bots, the storm, eliminations, building, the end screen.
7. **Esc** (or Start): Resume, Settings, Controls, Return to Lobby, Change mode, Sign out.
8. **F2**: the admin panel, for admin accounts only (fly, god, infinite ammo and building, heal, 999 materials, give
   weapons, teleport to every POI, win). The server checks every command again.

### Why the lobby is the Halloween one

`/Game/Maps/UI/Frontend_Lobby` chooses the lobby level from its `LobbySelect`. 1.8.1 ships it set to
`FortniteLobby::NewEnumerator1`, and the enum names that entry "Halloween" (1.8 launched Fortnitemares). So the exact 1.8.1
lobby is `/Game/Maps/UI/Frontend_Lobby_Halloween`: pumpkins, graves, iron fences, the moon and pines, at night. The test
`lobby::tests::the_181_lobby_is_the_halloween_one_when_the_paks_are_here` reads that value from the paks.

The engine streams the level like an island level, moved 300,000 units north (`lobby::SHIFT`) so the lobby and the island
are never in each other's streaming reach. The camera and party spots come from `/Game/Maps/Frontend`
(`FortnitePartyBackdrop_Camera`, `PartyCharacterPlacementHelper` Player0..4).

## Controls

| | keyboard and mouse | controller |
|---|---|---|
| move, look | WASD, mouse | left stick, right stick |
| jump, leave the bus, glider | Space | A |
| fire, place a piece | left click | RT |
| aim, change material | right click | LT |
| reload, interact (hold) | R, E | X tap, X hold |
| pickaxe | F | Y |
| weapons, pieces | 1-5, wheel | LB, RB |
| build mode | Q | B |
| wall, floor, stairs, roof | F1, F2, F3, F4 (admins: F2 is the admin panel) | |
| turn a piece | R in build mode | |
| crouch, sprint | Ctrl, Shift | R3, L3 |
| map, menu | M, Esc | View, Start |
| stats overlay | F9 | |

Menus work with the d-pad or left stick, A to press, B to go back.

## Building

`webport/src/build.rs`: a 512 x 512 x 384 grid, the build's own PBW pieces
(`/Game/Packages/PBW/{Wood,Brick,Metal}/L1/PBW_{W1,B1,M1}_{Solid,Floor,StairW,RoofC}`), 10 materials a piece, health
wood 150, stone 300, metal 400. Pieces are solid: you stand on them, walk up stairs and shoot them down. The pickaxe gives
wood from trees, stone from rocks and metal from cars.

Not done yet: editing pieces, and building in the online match (it is offline only for now).

## Code map

| file | what |
|---|---|
| `src/gpu.rs` | the page's `View`: renderer, frame loop, match and lobby modes, every call the page makes |
| `src/stream.rs`, `src/remote.rs`, `src/world.rs` | distance streaming of meshes, materials, textures and animations from the hosted paks |
| `src/scene.rs`, `src/package.rs`, `src/mesh.rs`, `src/skeletal.rs`, `src/materials.rs` | reading cooked 4.19 packages |
| `src/anim.rs`, `src/pose.rs`, `src/characters.rs` | animation decoding, skinning, the baked pose atlas |
| `src/collide.rs`, `src/player.rs` | mesh collision and movement |
| `src/game.rs`, `src/solo.rs`, `src/weapons.rs`, `src/build.rs` | the offline match |
| `src/online.rs`, `src/link.rs`, `src/protocol.rs`, `src/bridge.rs` | the online match (`docs/web-match-bridge.md`) |
| `src/lobby.rs` | the lobby |
| `src/pad.rs` | controller mapping |
| `examples/` | offline tools against the local 1.8.1 paks: `inspect`, `imports`, `matdump`, `levelplace`, `meshbounds`, `texpng`, `pakfile`, `streamprobe`, `animdump`, `skeleton`, `posecheck`, `rangeserve` |

## Build, run, test

```powershell
cd webport
cargo test
.\build.ps1          # writes deploy/site/play (both engines, page, frontend.js) and stamps the build id
```

Local run: `.claude/launch.json` has `play-local` (rangeserve on 8771 over the local paks), `api-local` and `gs-local`.
Open `http://localhost:8771/play/?auth=0&admin=1` for a signed-in admin tester without the API.

A hidden browser tab gets almost no animation frames, and streaming runs per frame, so test with the tab visible.

## Still to do (in order)

1. Building in the online match, then editing.
2. Locker with the build's outfits, gliders and pickaxes; the weapon in your hands; the glider mesh.
3. The spawn island before the bus (`Athena_POI_Lobby_001`).
4. Sound.
5. After 1.8.1 is complete: the other versions.
