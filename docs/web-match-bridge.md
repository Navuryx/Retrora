# Web match bridge

How the browser game at `https://retrora.org/play/` joins a real Retrora match. The browser cannot speak Unreal's UDP
netcode, so the game server exposes a second, much simpler view of the same match over a WebSocket. Browser players send
where they are; the server sends back every pawn, bot, the storm, chests and pickups, and eliminations.

Status (2026-10-09):

- **Done in the web lane:** the protocol (`webport/src/bridge.rs`), the browser client (`webport/src/link.rs`, drawn by
  `gpu.rs`), and a mock server (`webport/examples/mockbridge.rs`) that runs a fake match with the same messages.
- **Server side:** not written. Everything under "What the server lane must add" belongs to the Claude lane, because it
  lives in `server/**`.

## Transport

- A WebSocket at `wss://retrora.org/match/`. nginx proxies it to the game server process on `127.0.0.1:7790`.
  It is same-origin with `/play/`, so there is no CORS and no extra certificate.
- Text frames, one JSON object per frame. The `t` field names the message, in snake_case.
- The server sends `state` at 10 Hz. The client sends `move` at most at 10 Hz.
- WebTransport is not needed yet. At 10 Hz, about 30 actors fit in roughly 3 KB per frame, and the browser hides the
  jitter by drawing 250 ms behind the newest state. Move to WebTransport datagrams only if head-of-line blocking shows up
  in real matches.
- Protocol version: `PROTOCOL = 1`. The server must reply `error` and close the socket when `join.protocol` differs.

## Messages, client to server

| t | fields | notes |
|---|---|---|
| `join` | `protocol`, `token`, `name`, `build` | `token` is the `retrora.access` JWT from the portal sign-in. `build` is `"1.8.1"`. Only the first `join` on a socket counts. |
| `move` | `seq`, `pos` [x, y, z], `yaw`, `pitch` | `pos` is the pawn's centre in Unreal units, the same space as `Conn.pawn_at`. Reject non-finite values and impossible speeds. |
| `leave` | none | Closes the socket cleanly. |

## Messages, server to client

| t | fields | when |
|---|---|---|
| `welcome` | `protocol`, `you`, `match_id`, `tick_ms`, `spawn` [x, y, z] | Straight after a valid `join`. `you` is this player's actor id, which the client uses to skip drawing itself. |
| `state` | `tick`, `time` (server seconds), `actors` [], `storm` or null, `players_left` | Every tick. |
| `items` | `items` [] | After `welcome`, then whenever a chest or ammo box is searched or a pickup appears or goes. Always the full list. |
| `eliminated` | `victim`, `by` (id or null), `cause` (`player`, `bot` or `storm`) | When it happens. |
| `end` | `winner` (id or null) | When the match is over. |
| `error` | `reason` | Before closing for a bad token, a wrong protocol or a full match. |

**Actor:** `{id, kind: "player"|"bot", name, pos: [x,y,z], yaw, health, shield, alive}`

**Storm:** `{center: [x,y], radius, next_center: [x,y], next_radius, phase, shrinking, ends_in, damage}`

**Item:** `{id, kind: "chest"|"ammo_box"|"pickup", pos: [x,y,z], asset, count, opened}`

Example `state` frame:

```json
{"t":"state","tick":812,"time":81.2,"players_left":19,
 "actors":[{"id":3,"kind":"bot","name":"Bot 03","pos":[-1220.5,1730.0,1294.2],"yaw":42.0,"health":100.0,"shield":50.0,"alive":true}],
 "storm":{"center":[-1500.0,1500.0],"radius":24210.0,"next_center":[-1500.0,1500.0],"next_radius":15000.0,"phase":0,"shrinking":true,"ends_in":11.4,"damage":1.0}}
```

## Where the state lives today (read-only notes on `server/src/gameserver.rs` and `bots.rs`)

- `gameserver::run(args)` is a blocking UDP loop. It calls `Conn::handle(bytes)` for each packet and `Conn::tick()` for
  each connection about every 150 ms.
- **Matches are per connection.** `Conn.bot_match: Option<BotMatch>` is created by `Conn::start_bots` when that client's
  bus sets off. Each real client gets its own bots, its own `bots::Storm` and its own `players_left`. Nothing is shared
  between connections. This is the main thing the bridge needs changed.
- `BotMatch` holds:
  - `bots: bots::Bots`, whose `bots: Vec<Bot{id, name, pos, vel, yaw, health, shield, state, kills, outfit}>` and
    `Bot::alive()` map one to one onto `Actor`;
  - `storm: bots::Storm`, where `Storm::at(now) -> StormState{zone, next, phase, shrinking, ends_at, damage}` maps onto
    `Storm` (`ends_in = ends_at - now`);
  - `players_left`, `kills`, `ground`, `bus: BusPath`.
- `BotMatch` is private and has no accessors.
- `Bots::tick(now, dt, bus, ground, player, zone) -> Vec<Event>` takes **one** `Option<Player>`. Bots can only see and
  fight a single human.
- `Conn::tick_bots(elapsed)` drives `Bots::tick` and turns `Event::Eliminated{victim, by: Killer}` into bunches. The
  events are consumed there and not kept anywhere.
- The real client's pawn is `Conn.pawn_at: Option<(f32, f32, f32)>` (pub) and `Conn.view_yaw` (private). The display name
  is `Conn.account` (private).
- `Conn.containers: Vec<Container{guid, channel, actor: MapActor, searched}>` gives position (`actor`) and opened state
  (`searched`) for chests and ammo boxes.
- `Conn.pickups: Vec<Pickup>` stores channel, guid, asset and count, but **no position**. The position is only passed to
  `pickup_bunch(..., at)` and then dropped.
- `map_actors(kind)` with `chest`, `ammobox`, `floorloot`, `playerstart` and `foundation` is public and already gives the
  static item positions.
- Sign-in: `auth::Keys::verify(&Db, token) -> Result<Account, String>` validates the same JWT the portal stores as
  `retrora.access`.

## What the server lane must add

All of this is in files the web lane must not edit (`server/src/gameserver.rs`, `server/src/bots.rs`,
`server/src/auth.rs`, `server/src/main.rs`). Suggested names and signatures:

1. **A shared match, `server/src/webmatch.rs`** (new):
   - `pub struct SharedMatch { bots: bots::Bots, storm: bots::Storm, bus: bots::BusPath, ground: Box<dyn bots::Ground>, players: HashMap<u32, WebPlayer>, items: Vec<bridge::Item>, events: Vec<Elimination>, started_at: f32 }`
   - `pub fn SharedMatch::new(settings: &gameplay::BotSettings, seed: u64) -> Result<SharedMatch, String>`. It reuses
     `bot_ground()`, `island_zone()` and `Storm::new()`; make the first two `pub(crate)`.
   - `pub fn tick(&mut self, now: f32, dt: f32)`. It runs bots against **all** players (see item 2), applies storm
     damage to web players, and pushes `Elimination`s.
   - `pub fn snapshot(&self, now: f32) -> Snapshot { actors, storm, players_left }`.
   - `pub fn take_events(&mut self) -> Vec<Elimination>`.
   - `pub fn join(&mut self, account: &str) -> (u32, [f32; 3])`, `pub fn moved(&mut self, id: u32, pos: [f32; 3], yaw: f32) -> Result<(), String>`
     (with a speed check), and `pub fn leave(&mut self, id: u32)`.
2. **`bots.rs`:** let `Bots::tick` take `players: &[Player]` instead of `player: Option<Player>`, with an `id` on
   `Player` so `Killer::Player` can carry it. Today's single-client path then passes a one-element slice.
3. **`gameserver.rs`:**
   - `Conn::start_bots` attaches to the process-wide `Arc<Mutex<SharedMatch>>` instead of building its own `BotMatch`,
     so UDP clients and browser players are in the same match.
   - Add `pub fn Conn::web_player(&self) -> Option<(String, [f32; 3], f32)>`, built from `account`, `pawn_at` and
     `view_yaw`, so real-client pawns show up for browser players.
   - In `Conn::tick_bots`, read bot positions from the shared match and send bunches for browser players as if they
     were bots. They can reuse the bot PlayerState and pawn channels; this is the step that makes browser players
     visible inside the real client.
   - Store the position in `Pickup` (`at: (f32, f32, f32)`) so it can be listed in `items`.
4. **The socket**, in `gameserver::run`: spawn a thread that listens on `RETRORA_GS_WEB_PORT` (default 7790,
   127.0.0.1 only). For each connection it:
   - takes `join`;
   - verifies the token with `auth::Keys::verify` (the game server needs the same JWT secret and the DB path the API
     uses);
   - calls `join`, then applies each `move` to the shared match;
   - every 100 ms writes `state`, `items` when they change, `eliminated` from `take_events`, and `end`.

   The JSON shapes must match `webport/src/bridge.rs` exactly; copying `ServerMessage` and `ClientMessage` from there is
   the easiest way. axum's `ws` feature is already a dependency if the socket goes into the async side instead.
5. **nginx** (owner): add this to the `retrora.org` server block:

   ```nginx
   location /match/ {
       proxy_pass http://127.0.0.1:7790/;
       proxy_http_version 1.1;
       proxy_set_header Upgrade $http_upgrade;
       proxy_set_header Connection "upgrade";
       proxy_read_timeout 3600s;
   }
   ```

6. **Limits:**
   - cap web players per match (for example 16);
   - drop a socket that sends more than 30 frames a second or a frame over 64 KB;
   - reject a `move` that is farther than 2,500 units from the previous one within 100 ms (skydiving speed is about
     1,500 units per second).

## The browser side (done)

- `/play/?bridge=wss://retrora.org/match/` joins. The access token is sent only when the bridge host is the page's own
  host or `retrora.org`, so a crafted link cannot collect tokens.
- `bridge::Snapshots` keeps 2 s of states and draws each actor 250 ms behind the newest one, interpolated per id (yaw
  takes the short way round). It never extrapolates.
- Pawns are tinted boxes, 70 x 70 x 180 (blue for players, orange for bots). Chests are gold, ammo boxes green and
  pickups cyan, and searched containers turn grey. The storm is a translucent purple cylinder, and the terrain and
  meshes outside the circle are tinted.
- The match panel shows players left, the storm phase and countdown, and the last six eliminations.
  `retrora.match` in the console holds the raw status.

## Running it locally

```powershell
cd webport
cargo run --release --example mockbridge -- --port 8790 --bots 24
```

Then open `http://127.0.0.1:8771/play/?auth=0&bridge=ws://127.0.0.1:8790/`. Two tabs see each other as blue boxes.
