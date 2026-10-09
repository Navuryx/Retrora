# Next task: a playable 1.8.1 battle royale at /play/

Approved by the owner on 2026-10-09 ("full match loop"). Today `/play/` streams the real island and you fly a free
camera. Make it a solo match against bots, and clean up the UI.

## Owner's words

- "make a working web version right now for 1.8.1 and fix the ui to not show controls and stuff"
- "the controls shouldnt show since everybody knows fortnite controls also when you press esc isnt it supposed to show
  like the menu and stuff"

## Build

1. `webport/src/solo.rs` (new). Move the `World` simulation out of `webport/examples/mockbridge.rs` into the library:
   bots (about 24), chests and ammo boxes from the same item data, storm phases, eliminations, winner.
   `step(dt, player) -> Vec<bridge::ServerMessage>`, applied to `bridge::Match` the same way the WebSocket path does.
   `mockbridge.rs` then calls `solo.rs` so there is one copy.
2. `webport/src/player.rs` (new). Phases `Bus`, `Skydive`, `Glide` (opens by itself near the ground), `Ground`.
   WASD, Shift sprint, Space jump with gravity, Ctrl crouch. Ground from `HeightMap::ground_at`; never below
   `sea_level`. Third-person camera behind the player. Health 100, shield 0 to 100, storm damage outside the circle.
3. Combat and loot. Pickaxe, assault rifle, shotgun, pistol (damage, fire rate, magazine, ammo). Left click hitscan
   against bot capsules, R reload, 1 to 5 and the wheel switch slots, E opens chests and ammo boxes and picks up.
   Bots shoot back with the same damage model.
4. `webport/src/gpu.rs`. `App::step` drives player and solo instead of `camera.fly`. Draw the player with
   `bridge::actor_instances`. New exports: `start_solo`, `hud_state` (JSON: health, shield, weapon, ammo, slot,
   players left, storm timer, phase, kill feed, won or eliminated by whom and place), `pause`, `set_sensitivity`.
   Keep the free camera behind `?fly=1`.
5. `webport/index.html`.
   - Hide the `#help` controls bar, the top `#hud` stats line and the `#files` panel. F3 toggles one debug overlay.
   - Full-screen loading screen with a progress bar, then "Click to drop".
   - HUD: health and shield bars (bottom centre), weapon slots and ammo (bottom right), minimap from the real minimap
     texture with the storm circle, players left and storm timer (top right), kill feed, crosshair.
   - Esc menu (releases the mouse, pauses): Resume, Settings (sensitivity, invert Y, field of view, graphics quality;
     saved in localStorage), Controls (shown only on demand), Leave match, Sign out.
   - End screens: "#1 Victory Royale" or "Eliminated by X, placed #N", with Play again and Back to seasons (`/portal/`).
   - Touch: stick plus jump, fire, interact, reload buttons. No help text.

## Done means

- Unit tests: gravity and landing, glide trigger, sprint speed, staying out of water, storm damage, winner when one
  remains, hitscan hit and miss, chest loot. `cargo test --manifest-path webport\Cargo.toml` green.
- Built with `build.ps1`, deployed per [DEPLOY.md](DEPLOY.md).
- Live run on `https://retrora.org/play/` through `/portal/`: drop from the bus, land, loot, eliminate a bot, take
  storm damage, open and close Esc, reach an end screen. Screenshots and timings in the report.
- Focused commits, no push. A short note appended to `HANDOFF.md`.

## Out of scope for this pass

- Real multiplayer: needs the server bridge in `docs/web-match-bridge.md`, which lives in `server/` (Claude lane).
- Collision with buildings and trees (terrain only for now).
- Building, real character models, skins.
