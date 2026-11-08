# Retrora Creator Suite

Tools for making your own Fortnite-style content: maps, lobbies, modes, seasons and cosmetics. Kept separate from the
launcher, the same way the IPA tools are. Written 2026-10-29 (Claude).

Everything here works on **official assets the player already has** (their own installed builds) and on **original art**
people make. Nothing ships Epic's files, and no tool copies a character from another franchise.

## Built so far

The suite is a **desktop app**, `retrora-creator` (the `creator/` crate, beside the launcher; a copy is
`dist/Retrora Creator Suite.exe`). Same look as the launcher, its own window, its own exe.

- **Skin Studio** (2026-10-31, the app's first page): pick any 1.8.1 outfit from the player's own installed build (found through
  the launcher's library, or a chosen folder); it loads each character part's real mesh, the materials the part puts on it and
  the socket a hat hangs from, and each material's colour texture. Paint with a brush, erase back to the original, recolour every
  part of one colour (keeping its shading), pick colours, undo; a 3D preview you can turn shows the paint as you go. Saves a
  cosmetic pack: the outfit as its base, the main texture as `texture`, other painted textures as `material-texture`, and an icon
  rendered from the preview. Custom textures show in the browser version and the locker page; on PC the item is its base outfit
  until a pak can be cooked from them (next step for PC skins).
- **Season page**: the season's shop (weekly and daily, prices, card names, add or replace), battle pass rewards (tier, item,
  paid), sign-in message, launcher notice and maintenance, with the server's own checks (`remote_config.rs` `check`). Saves and
  opens `season.json`; each top-level part is a section for admin.retrora.org > Remote control or
  `PUT /api/v1/admin/config/<section>`.
- **Cosmetic pack page**: kind, name, description, rarity, base item, everyone; texture, icon and model files; the server's
  upload checks; saves and opens pack zips.
- **Asset viewer** (2026-11-08): search the installed 1.8.1's packages, see a texture, turn a static or skeletal mesh in 3D,
  play a sound (when Windows has an Ogg codec), and read every export's properties. View only.
- **Editor** (2026-11-08), the lightweight editor: the map maker, the mode maker and the asset viewer as tabs around one
  project (`*.rproj.json`: a map and its mode, checked together). A static mesh from the asset viewer can be placed in the map
  as a game prop: the map names its package, the editor draws it from the player's own build, and exports never carry it.
- **Mode maker** (2026-11-08): a game mode as a file (`*.rmode.json`): playlist id, teams and players, bots, building,
  respawning, time limit and score, storm circles, starting kit, loot. Checked for mistakes. The server does not load mode
  files yet (its playlists are `og.rs` `MODE_SETS`); the request is in `HANDOFF.md`.
- **Webport converter** (2026-11-08): a page that writes a build's `manifest.json` for the browser game (pak names, sizes,
  versions and SHA-256, hashed in the background), through the engine's own `remote::Manifest` and its `validate`, so it matches
  `webport/examples/manifest.rs`. The paks are not copied; serving them stays `docs/site-and-deploy.md`.
- **Map and lobby maker** (2026-11-07): props, spawns, loot, lamps, party spots, a lobby camera, terrain (generated islands,
  sculpt and paint brushes, water), trees and scatter. Saves a Retrora map; matches cannot load one yet.
- **Blender add-on** (`blender/retrora_creator.zip`, 1.1, 2026-11-08): packs from inside Blender (with a song as `audio`, and the
  same default bases as the Creator Suite), and Retrora maps both ways: import a map's terrain (sculpt it), water, lamps (point
  lights) and items (empties to move, turn and scale), export it back for the map maker. Tested without Blender
  (`python blender/test_retrora_pack.py`, `test_retrora_map.py`, and `test_addon_maps.py` against a stand-in for `bpy`); not yet
  run inside Blender itself.

Tests: `cargo test -p retrora-creator`.

## What it is made of

| Tool | What it does | Built on |
|---|---|---|
| **Asset viewer** | Browse a build's paks: meshes, textures, sounds, strings. Our own FModel-style viewer. | The webport engine already reads 1.8.1 paks (`webport/src/package.rs`, `mesh.rs`, `skeletal.rs`). Add IoStore (UE5) for Chapter 4+. |
| **Map and lobby maker** | Place props, set spawns and loot, light a lobby, pick a camera. Save as a Retrora map. | The browser engine's renderer and its scene format (`webport/src/scene.rs`, `world.rs`). Runs in the browser, so every platform gets it. |
| **Mode and season maker** | A mode: playlist rules, squad size, storm, loot. A season: name, dates, battle pass tiers, shop rotation, lobby track. | Already half there: `remote_config.rs` (shop, pass rewards, hotfix lines) and the playlist links (`og.rs` `link_entry`, `MODE_SETS`). |
| **Cosmetic maker** | Skins, pickaxes, back bling, gliders, wraps, music. | The locker creator v2 (`deploy/site/locker`) and cosmetic packs (`docs/cosmetic-packs.md`). |
| **Webport converter** | Turns a Windows build's map and assets into what the browser game streams. | `webport/examples/manifest.rs`, `streamprobe.rs`. One command per build. |
| **Blender add-on** | Import a Retrora map or cosmetic, edit it, export it back. | glTF both ways, plus our pack metadata. Python, in this folder. |
| **Lightweight editor** | A small UEFN-like editor: the map maker, the mode maker and the asset viewer in one window, without the full Unreal Editor. | The above tools, joined. Desktop build of the browser engine. |

## Order

1. **Asset viewer** first. Every other tool needs to see what a build holds.
2. **Mode and season maker.** Mostly server work that already exists; gives custom seasons soonest.
3. **Map and lobby maker**, on the browser engine.
4. **Blender add-on**, once the map and cosmetic formats settle.
5. **Webport converter** as a proper command (today it is a set of examples).
6. **Lightweight editor**, joining them.

## Custom seasons and chapters

A season is data: a mode set, a map, a pass, a shop, a lobby. The server already serves modes by link (`playlist_*`,
`set_*`), so a custom season is new links, a remote-config pass and shop, and a map the match server loads. The match server
loading a custom map is the large piece; it starts with props on an existing island.

## Cosmetics from other franchises

Not made here. A skin copying a character from a show or game (for example Shadow from *The Eminence in Shadow*) uses
someone else's character, so the suite does not make or ship one. The **original** shadow-themed outfit ("Umbral": dark coat,
hood, glowing purple blade) is in the cosmetic maker as a preset, and anyone can make their own original designs.

## Not in scope

- Decrypting console or App Store game files (PlayStation, Switch, Xbox, FairPlay iOS). That is breaking copy protection,
  so the archive tool works on files the player has already dumped and decrypted on their own device with their own
  homebrew tools, and only catalogues, hashes, unpacks and converts them.
