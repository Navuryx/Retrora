# 1.8.1 in Rust, natively on Windows (plan, 2026-10-30)

The owner asked for "porting 1.8.1 to Rust": Season 1 as our own Rust program, not Epic's executable. Most of it exists. The
browser game (`webport/`, the `retrora_web` crate) is a Rust engine that reads the real 1.8.1 paks, and its `native` feature
compiles it for Windows with DirectX 12. That is how the Xbox app (`xbox/engine`) runs it.

## Where it stands (measured 2026-10-30)

`xbox/engine/examples/desktop.rs` opened a winit window on this PC. It used a folder of hard links to the installed 1.8.1
paks plus `data/heights-1.8.1.bin`:

- DX12 on the RTX 2060; first frame 775 ms; 130 to 280 fps; about 7M triangles a frame; up to 1,212 MB on the GPU at the
  last sample, still growing as the bus flew.
- The streamer stayed inside its 1 GB budget, with 36 map levels and no errors.
- Lobby, then a solo match: 20 bots, the Battle Bus on its route, pickaxe in slot 1, harvest and HUD state reported each
  second.
- Not exercised: jumping from the bus. The example only walks forward, so the whole 45 s was the bus phase.

Build:

```powershell
$env:CARGO_TARGET_DIR = "xbox\engine\target-desktop"
cargo build --release --example desktop --manifest-path xbox\engine\Cargo.toml
```

Then run `desktop.exe <folder with the .pak files and heights-1.8.1.bin> [lobby s] [match s]`.

## What "a proper port" needs

1. **Its own app** (new crate `native181/`, Claude's): a real window with a title, icon and full screen. Keyboard and mouse as
   1.8.1 binds them: WASD, Space, Ctrl crouch, mouse look and fire, 1-6 slots, F1-F4 build pieces, G edit, B or Q build mode,
   M map, Esc menu, and F8 admin for admins. Controllers keep the Xbox mapping. Today the engine's native entry points take
   only controller axes and buttons (`retrora_engine_frame`), while the browser feeds keys and the mouse through
   `retrora_web`'s own input calls. The desktop app should use those directly.
2. **Menus.** The browser's front end (lobby, locker, mode select) is HTML in `webport/index.html`, which a native window does
   not have. First version: the engine's own lobby scene, plus a small native menu for Play, Settings and Quit. Later, the
   same screens drawn by the engine.
3. **Online.** Online play already works natively (`link_native.rs`, rustls). `RETRORA_MATCH_URL=wss://retrora.org/match/`
   joins the shared matches the browser players are in, so it plays with them.
4. **Launcher.** A library entry "Season 1 (Rust)" that starts `Retrora181.exe` against an installed 1.8.1. It points at the
   build's `Content\Paks` and our `heights-1.8.1.bin`, with no copies. The sign-in comes from the launcher, and the app logs to
   the launcher's log (`applog`).
5. **Ownership.** The gameplay files in `webport/src` (`game.rs`, `solo.rs`, `online.rs`, `build.rs`, `player.rs`,
   `weapons.rs`, ...) are ChatGPT's. Rendering, streaming and assets are Claude's (AGENTS.md). The desktop app is new and
   Claude's. A gameplay change the port needs goes through ChatGPT, or the AGENTS.md split is agreed again with the owner.

Official assets only (memory `official-assets-only`): everything drawn comes from the player's own 1.8.1 paks.

## 2026-10-31: the potato-PC remake, on Fortnite-Rust (the owner's own project)

The owner: "https://github.com/omonkeyz/Fortnite-Rust for the rust remake i want to make a rust remake/optimized version for
potato pc's", then: "author is HitBoyXx23 omonkeyz is my alt". It is the owner's own code, so it comes into Retrora like any of
ours: no third-party license, permission or attribution to track (an earlier note here asked for those; not needed).

What it is (read 2026-10-31, pushed 2026-10-30): "FortniteRuntime-rs", a pure-Rust rewrite of the standalone 1.8 runtime (UE 4.16,
CL 3724489 per its PLAN.md: **1.8, not 1.8.1's CL 3729133**; check what differs). Workspace of about 30 crates: `fn-pak`,
`fn-uasset` (0 hard failures over 113,538 packages of 1.8), `fn-texture`, `fn-mesh`, `fn-anim`, `fn-animgraph` (recovered anim
state machines), `fn-movement` (UCharacterMovementComponent 4.16 port), `fn-camera`, `fn-combat`, `fn-settings`, `fn-game`
(GameSim), `fn-sim` (headless parity harness), `fn-render` (wgpu, HDR, cascaded shadows), `fn-ui`, `fn-audio`, `fn-app` (the
binary). Logic crates depend only on glam.

What "potato PC" needs from it (targets to measure on a real low machine: Intel HD 4000 class, 4 GB RAM, two cores):
- **A renderer that starts on old GPUs.** Its wgpu features are `dx12` and `vulkan` only; add the GL backend (`gles`) as the
  fallback, and test on a machine without DX12.
- A **low preset**: render scale (50 to 100 %), no cascaded shadows, no HDR post, textures capped at 512, mesh LOD 1+, shorter
  view and foliage distance, frame cap (30/60), audio voices capped.
- Memory: stream the island under a hard budget (the browser engine's streamer keeps 1 GB; aim for 512 MB on low).
- It must connect to Retrora's match servers like the real 1.8.1 client (our `server/src/gameserver.rs` speaks the real
  protocol); compare with how the browser engine joins (`webport` online, protocol 2).

How it fits ours: today `native181/` (Retrora181.exe, 769 lines) wraps the browser engine (`retrora_web` native feature). Next chat:
1. Bring Fortnite-Rust in as its own workspace (like `webport/`, excluded from the root workspace), at a pinned commit, with
   attribution.
2. Build it on E: and run it against this PC's 1.8.1 paks; record what works (lobby, match, movement, rendering) and its fps.
3. Decide per part which engine wins (theirs or `retrora_web`), and make Retrora181.exe the potato build: low preset, GL
   fallback, Retrora sign-in and match join.

## 2026-11-13: step 3, which engine wins, part by part

Measured in steps 1 and 2 (`HANDOFF.md`, "Rust chat" sections of 2026-11-08 and 2026-11-13): the remake (`fortnite-rust/`, commit
d61109b) builds, reads the 1.8.1 paks and runs both its programs on this PC. `fortnite-rs` plays a scripted session at 380 fps on a
test field; `fortnite-lobby` runs the full 1.8 lobby. `retrora_web` (what `Retrora181.exe` runs today) has the island, the match,
bots and the online join.

| part | winner | why |
|---|---|---|
| Pak and package reading | the remake (`fn-pak`, `fn-uasset`) | 0 hard failures over every 1.8 package, sweeps in about 1 s; both read 1.8.1 |
| Lobby, Locker, Item Shop, menus (UMG) | the remake (`fortnite-lobby`, `fn-ui`) | the real 1.8 widgets, loading screen and graveyard scene; `retrora_web`'s lobby is hand-built |
| Character, animation, movement, camera | the remake (`fn-animgraph`, `fn-movement`, `fn-camera`) | recovered anim state machines and a port of UE 4.16's movement; parity harness (`fn-sim`) |
| Audio | the remake (`fn-audio`) | SoundCues, music, ambience from the paks |
| HUD | the remake (`fn-ui` HUD, `fn-hud-adapter`) | original widgets and icons; `native181/hud.rs` is ours, simpler |
| Island, streaming, foliage at range | `retrora_web` | the remake has no island yet (test field only); `retrora_web` streams the 1.8.1 map under a budget |
| Match rules, storm, bots, building, editing | `retrora_web` | done there; the remake has none of them |
| Online join (Retrora match servers) | `retrora_web` (protocol 2, `docs/web-match-bridge.md`) | the remake has no network code |
| Renderer on weak GPUs | `retrora_web` for the world for now; the remake's `fn-render` for lobby and character | `fn-render` is high end (HDR, cascades, 768 MiB budget); `retrora_web` already runs on WebGL2-class GPUs |

So `Retrora181.exe` becomes: the remake's lobby and menus (fast to wire: `fortnite-lobby` already exists, its Play button already
starts a separate game process) in front of the match that runs on `retrora_web` as today. The remake's character, animation and
movement then replace `retrora_web`'s inside the match, one part at a time, behind the parity harness. Both halves need the GL
fallback and the low preset: the GL fallback goes into the remake first (`fn-render` / `fn-app` / `fortnite-lobby`), since
`retrora_web` already has a GL path.
