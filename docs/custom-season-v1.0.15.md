# Retrora Custom Season Blueprint (`v1.0.15`)

A practical architecture for running a **100% custom Retrora season** on top of the existing launcher, server, Creator Suite, and helper stack (`28.01` UE5 or `1.8.1` classic).

> This builds directly on what already works in Retrora: `server/src/og.rs`, `server/src/mcp.rs`, `server/src/gameplay.rs`, `server/src/cosmetic_packs.rs` (`GET /api/v1/cosmetics/packs`), `helper/src/modern.rs`, and Creator Suite (`creator/`).

## Goals for `v1.0.15`

1. **One file defines a season (`season.json`)** — title, dates, theme, Battle Pass, shop rotation, playlists, loot pool, boss AI preset, bot mix, live events, and content mirrors.
2. **Safe, SHA-256-verified mirrors (`vibin-launcher` style)** — custom cosmetic packs, custom maps/POIs, loading screens, and themes are downloaded from approved `https://` mirrors into `Paks\~retrora` only after SHA-256 validation (never arbitrary executables).
3. **Zero-crash cross-version isolation** — modern/custom `CID_Retrora_*` items only ship to builds whose manifest declares matching cooked payloads (or fallback `base` template), preserving our `1.8.1` (`CID_001`–`CID_030`) safety guard in `server/src/mcp.rs` and `server/src/og.rs`.
4. **Hot-swappable & reversible** — if `season.json` is missing or fails validation, the server logs a warning and falls back cleanly to the stock season (`28.01` Winterfest / `1.8.1` Season 1).

## Core Components

| Layer | File / Endpoint | Role in Custom Season |
|---|---|---|
| Season Manifest & Validator | `server/src/custom_season.rs` | Loads and validates `season.json` (format `1`, dates, `https://` mirrors, 64-hex SHA-256, Battle Pass tiers, modes, shop, AI presets). |
| Starter Template | `data/custom-season.example.json` | Editable example the owner can copy to `%APPDATA%\Retrora\custom-season.json` (or VPS `/opt/retrora-server/data/custom-season.json`). |
| Cosmetics & Maps | `server/src/cosmetic_packs.rs` + `creator/` | Packs outfits (e.g. Galaxy Travis), emotes (e.g. Hoppin Dih), gliders, pickaxes, icons, and optional `.pak`/`.glb` payloads via `cosmetic.json`. |
| Discovery & Shop | `server/src/og.rs` | Renders custom mode rows, thumbnails, creator codes (e.g. `hitboyxx23`), featured/daily shop rotation, and event calendars from the active manifest. |
| Battle Pass & Crew | `server/src/mcp.rs` | Grants custom tier rewards, Battle Stars, Crew pack, and daily gifts while preserving cross-version V-Bucks/skin/glider/pickaxe sync. |
| Bots, Bosses & Events | `helper/src/modern.rs` + `server/src/bots.rs` | Applies per-season boss difficulty (`easy`, `hard`, `insane` OG AI), bot tier weights (`Easy`/`Mid`/`Hard`/`FNC Pro`), loot overrides, and custom skybox/arena rules (e.g. `1v1 Build Fight`). |
| Launcher Mirror Loader | `src/` (planned for `v1.0.10`–`v1.0.15`) | Reads `mirrors[]` from the signed season manifest, downloads packs with resume + SHA-256 check, and stages into `FortniteGame\Content\Paks\~retrora` with `.sig` handling. |

## Custom Season Lifecycle

```mermaid
flowchart LR
    A["Author in Creator Suite + season.json"] --> B["Validate schema & SHA-256 hashes"]
    B --> C["Publish packs to HTTPS mirror"]
    C --> D["Admin activates season in Admin Panel"]
    D --> E["Launcher fetches manifest & verifies SHA-256"]
    E --> F["Game loads custom shop, pass, modes, cosmetics & AI"]
```

## Rollout Milestones

- **v1.0.10 (Mirrors & Mod Loader foundation)**:
  - Launcher reads approved HTTPS mirror list with SHA-256 verification and separate **Available** vs **Coming soon** content cards.
  - Per-build isolation + automatic rollback when a pack hash fails or is removed.
- **v1.0.12 (Custom Map / Skybox / Loot Overrides)**:
  - Extract verified `28.01` asset paths from `pakchunk0-WindowsClient.utoc` for `1v1 Build Fight` polish (cosmic galaxy skybox, `100` reset button pillars, rifts, pink pad, vault prop).
  - Add JSON-driven POI loot pools, storm phases, and boss spawn rules.
- **v1.0.15 (Full Custom Season Launch)**:
  - Custom Battle Pass (`100` tiers + bonus pages + Crew pack).
  - Custom Item Shop schedule + Creator Code support (`hitboyxx23`).
  - Live Event scheduler (UTC countdown, skybox shift, reward grant).
  - Admin Panel / `RetroraAdmin.exe` **Season Studio** tab to validate, preview, activate, and roll back seasons with one click.

## Safety & Rules

- Only approved `https://` mirrors (no plain `http://`, no URL userinfo, no `..` path traversal).
- Every downloadable pack requires a 64-character lowercase/uppercase hex `sha256`.
- Official Epic template IDs are never overwritten by custom packs.
- Offline & private servers keep RAC flagging disabled (`RETRORA_EMBEDDED_OFFLINE=1`, `RETRORA_PRIVATE_SERVER=1`, `RETRORA_SERVER_MODE=offline|private|local`).
