# Fortnite-Rust: the potato-PC 1.8.1 (start here)

For the Claude chat that builds the Rust remake. Written 2026-10-31. Read `AGENTS.md` first (who owns which files), then this.

## The goal

The owner: "a rust remake/optimized version for potato pc's". Retrora's own Rust 1.8.1 that runs on weak PCs, built on the
owner's own project **https://github.com/omonkeyz/Fortnite-Rust** ("author is HitBoyXx23, omonkeyz is my alt": it is our code,
nothing to license or credit).

## What Fortnite-Rust is (read 2026-10-31, last pushed 2026-10-30)

"FortniteRuntime-rs": a pure-Rust rewrite of the standalone 1.8 runtime, about 30 crates in one workspace:

- Files: `fn-pak` (paks v1 to v8), `fn-uasset` (packages and properties; 0 hard failures over 113,538 packages of 1.8),
  `fn-texture`, `fn-mesh`, `fn-anim`, `fn-export`, `fn-inspect` (CLI).
- Game: `fn-movement` (UCharacterMovementComponent 4.16 port), `fn-animgraph` (the recovered anim state machines),
  `fn-camera`, `fn-combat`, `fn-settings`, `fn-game` (GameSim), `fn-sim` (headless parity harness).
- Front end: `fn-render` (wgpu: HDR, cascaded shadows, sky, UE 4.16 tonemapper), `fn-ui`, `fn-ui-wgpu`, `fn-audio`,
  `fn-app` (the binary).
- Its own docs: `README.md`, `PLAN.md`, `CLAUDE_HANDOFF.md`, `MODDING_PLAN.md`, `MODLOG.md` in that repository.

## What the potato build needs

Targets to measure on a real low machine: Intel HD 4000 class GPU, 4 GB RAM, two cores.

1. **Starts on old GPUs.** Its wgpu features are `dx12` and `vulkan` only. Add the GL backend (`gles`) as the fallback and test on
   a machine without DX12.
2. **A low preset**: render scale 50 to 100 %, no cascaded shadows, no HDR post, textures capped at 512, lower mesh LODs,
   shorter view and foliage distance, a 30/60 fps cap, fewer audio voices.
3. **Memory**: stream the island under a hard budget (the browser engine keeps 1 GB; aim for 512 MB on low).
4. **1.8.1, not 1.8.** It targets CL 3724489 (1.8); Retrora's build is 1.8.1, CL 3729133. Find what differs in the paks.
5. **Online**: sign in with a Retrora account and join Retrora's match servers. `server/src/gameserver.rs` speaks the real 1.8.1
   protocol to the Windows client; the browser engine joins with its own protocol (`docs/web-match-bridge.md`, ChatGPT's).

## How it fits Retrora today

- `native181/` is `Retrora181.exe`, "Play Season 1 (Rust)" in the launcher's More menu (769 lines). It wraps the browser game's
  engine (`webport/`, the `retrora_web` crate with its `native` feature). It ships in the setup and updates from `native.json`.
- `docs/native-1.8.1-plan.md`: the native 1.8.1 plan, with this remake's section at the end.
- Build on **E:** (`CARGO_TARGET_DIR=E:\Retrora\cargo\...`): C: fills up.
- The player's installed 1.8.1 on this PC: `%LOCALAPPDATA%\Retrora\builds\1.8.1-CL-3729133\Fortnite\FortniteGame\Content\Paks`.

## First steps

1. Bring Fortnite-Rust into this repository as its own workspace in `fortnite-rust/` (like `webport/`: excluded from the root
   workspace in `Cargo.toml`), at a pinned commit.
2. Build it on E: and run it against this PC's 1.8.1. Write down what works (lobby, match, movement, rendering) and the fps.
3. Decide part by part which engine wins (Fortnite-Rust or `retrora_web`), then make `Retrora181.exe` the potato build: the low
   preset, the GL fallback, Retrora sign-in and match join.

Append what you learn to `HANDOFF.md` (never rewrite it) and keep `cargo test --bin retrora` and the server suite green.
