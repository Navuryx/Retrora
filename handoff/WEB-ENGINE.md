# The browser engine (`webport/`)

Rust compiled to WebAssembly. It reads the real 1.8.1 paks over HTTP Range and draws the island with wgpu
(WebGPU, with a WebGL2 build as fallback). No game code runs; it is our own renderer for Epic's shipped assets.

## Files

| file | what it does |
|---|---|
| `src/remote.rs` | Manifest, Range fetches, the 256 MB memory span cache, the browser Cache API store (`retrora-paks-1.8.1`), retries, `join_all` for parallel reads, `open_paks` (reads all 5 pak indexes in parallel). |
| `src/pak.rs`, `src/package.rs` | Pak footer and index parsing, entry extraction, UE package parsing. |
| `src/lib.rs` | `Library`: every package across the paks, by path. |
| `src/stream.rs` | `Streamer`: decides what to fetch next (levels, classes, meshes, materials, skins, textures) by distance from the camera under a memory budget; `share_slots` keeps levels from starving meshes; eviction; draw lists with LOD. |
| `src/world.rs` | `Live`: in-flight requests (`MAX_IN_FLIGHT` 24), `fetch_one` refills its slot after each fetch so streaming continues without frames, GPU upload jobs, stats JSON. |
| `src/scene.rs`, `src/mesh.rs`, `src/skeletal.rs` | Level actors and transforms, static meshes, skeletal meshes, texture decoding (DXT1, DXT5, BGRA8). |
| `src/terrain.rs` | `HeightMap` from `heights-1.8.1.bin` (`ground_at`, `sea_level`), the terrain mesh, `Camera` and `FlyInput` (free camera). |
| `src/gpu.rs` | Renderer, input (`Controls`), `App::step` per frame, `TerrainView` wasm exports used by the page. |
| `src/bridge.rs`, `src/link.rs` | Match protocol and WebSocket client for multiplayer (`?bridge=`); draws actors, items, storm wall. |
| `index.html` | The page: login check, engine choice (WebGPU or WebGL2), loading, HUD, panels, touch controls. |
| `build.ps1` | Builds `pkg` and `pkg-gl` into `deploy\site\play` and stamps `?v=<sha>` cache busting. |

## Data flow

```mermaid
flowchart LR
  Manifest[manifest.json] --> OpenPaks[open_paks]
  OpenPaks --> Library
  Camera --> Plan["Streamer.plan"]
  Library --> Plan
  Plan --> Fetch["fetch_one x24"]
  Fetch --> ReadSpan["read_span: memory cache, Cache API, Range GET with retry"]
  ReadSpan --> Add["Streamer.add"]
  Add --> Jobs["GPU jobs"]
  Jobs --> Draw["gpu.rs draw"]
  Fetch -->|"slot freed"| Plan
```

## Performance (live, cold cache, 2026-10-09)

Library ready 3.7 s, first frame about 3 s, first streamed mesh 11.6 s, then 24 requests in flight continuously.
A full settle around the default spot needs about 6,600 reads (measured natively with `streamprobe`), so with 1.7 s
per round trip the area fills in over a few minutes. Best next speed-up: a compact combined index per build (one
file instead of 5 pak indexes, about 36 MB today) and coalescing neighbouring ranges.

## Local tools

- `cargo test --manifest-path webport\Cargo.toml` (30+ tests).
- `examples/streamprobe.rs <Paks folder> --at x,y,z` runs the streamer natively against local paks and reports what
  it would fetch. Local 1.8.1 paks: `%LOCALAPPDATA%\Retrora\builds\Build 1.8.1\Fortnite\Fortnite\FortniteGame\Content\Paks`.
- `examples/rangeserve.rs` serves local paks with Range for testing the page without the VPS.
- `examples/mockbridge.rs` runs a fake match server for the `?bridge=` client.
- Page flags: `?files=<url>` picks a game files folder, `?bridge=<wss url>` joins a match server.

## Testing in Cursor's browser

- The embedded browser only paints when a screenshot is taken, so `requestAnimationFrame` work looks stalled. Take a
  screenshot to make it run, or read numbers from page JavaScript.
- Snapshots after a click can be stale. Check `location.href` from page JavaScript.
- Clear the pak cache for a cold test: `caches.delete("retrora-paks-1.8.1")` in page JavaScript.
