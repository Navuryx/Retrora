# Web match bridge (protocol 2)

How the browser game at `https://retrora.org/play/` plays a shared online match. The browser cannot speak Unreal's UDP
netcode, so the game server runs the match for browser players itself and talks to them over a WebSocket. Updated
2026-10-10 (Claude); the protocol 1 notes that were here are out of date and gone.

## Where it lives

| side | file |
|---|---|
| messages (both ends) | `webport/src/protocol.rs`, built by the browser as `crate::protocol` and included by the server with `#[path]` in `server/src/main.rs`, so the two cannot drift |
| weapon stats (both ends) | `webport/src/weapons.rs`, included the same way |
| browser | `webport/src/online.rs` (your pawn, predicted locally), `link.rs` (the socket), `bridge.rs` (drawing others, interpolation) |
| server | `server/src/webmatch.rs` (`SharedMatch`, the socket), started from `gameserver::run` |

## Transport

- `wss://retrora.org/match/`, proxied by nginx to the game server on `127.0.0.1:7790` (`RETRORA_GS_WEB_PORT`).
  Same origin as `/play/`.
- Text frames, one JSON object each, tagged by `t` in snake_case. At most 64 KB a frame.
- The server ticks every 100 ms (`TICK_MS`); the browser sends `move` at the same rate.
- `PROTOCOL = 2`. A `join` with another number gets `error` and the socket closes.

## Client to server

| t | fields | server checks |
|---|---|---|
| `join` | `protocol`, `token`, `name`, `build` | the token is the `retrora.access` JWT; refused when the server has no `signing.key` (never makes one up). Closes 8 s before the drop window ends (`a match is in progress`), so late joiners wait for the next match. At most 16 browser players. |
| `move` | `seq`, `pos`, `yaw`, `pitch`, `pose` | `pos` is the pawn's centre. A step longer than 2,500 units in a tick is refused and the player is sent back (`teleport`). `pose` is the animation (0 idle, 1 jog, 2 skydive, 3 glide, 4 crouch, 5 lobby, 6 sprint). |
| `fire` | `seq`, `slot`, `origin`, `dir` | the slot holds that weapon with rounds in it, the weapon's fire interval has passed, `origin` is within 450 of the eye; the server traces the shot against bots and players and the island, and applies the damage (shield first). |
| `interact` | `item` | within 300 units (500 up) of an unopened chest or ammo box, or a pickup. |
| `reload` | `slot` | |
| `admin` | `command` | only for accounts that are admin or owner in the DB: `fly`, `god`, `ammo`, `heal`, `give:<rifle,shotgun,pistol>`, `tp:<x>,<y>`, `win`. |
| `leave` | | |

## Server to client

| t | fields | when |
|---|---|---|
| `welcome` | `protocol`, `you`, `match_id`, `tick_ms`, `spawn`, `time`, `bus`, `admin` | after a good `join`. `time` lines the clocks up; `bus` is the route and drop window. |
| `state` | `tick`, `time`, `actors`, `storm`, `players_left` | every tick |
| `items` | `items` | the full list once, after `welcome` |
| `items_changed` | `items` | only the items that changed (opened, dropped, taken) |
| `inventory` | `inventory {slots, ammo}`, `got` | after anything changes your hotbar or ammo |
| `hit` | `target`, `damage`, `eliminated` | one of your shots hit |
| `eliminated` | `victim`, `by`, `cause` (`player`, `bot`, `storm`) | |
| `teleport` | `pos` | the server moved you (a refused move, or an admin teleport) |
| `cheats` | `cheats {fly, god, ammo}`, `said` | after an admin command |
| `end` | `winner` | |
| `error` | `reason` | before closing |

**Actor:** `{id, kind, name, pos, yaw, health, shield, alive, pose}` (`pose` left out when 0).
**Item:** `{id, kind: "chest"|"ammo_box"|"pickup", pos, asset, count, opened}`; a pickup's `asset` is its WID.
**Bus:** `{from, to, depart_at, duration, drop_from, drop_until}` in server seconds.

## Browser behaviour

- Ready Up connects; if there is no `welcome` within 6 seconds, or the server says the match is in progress, full, or
  the login is stale, the page starts an offline match against bots and says why.
- Your own pawn moves locally with the same `player.rs` physics as offline (so it feels instant), and the server's
  `teleport` corrects it. Other actors are drawn 250 ms behind the newest state, interpolated per id.
- The access token is only sent to the page's own host or `retrora.org`.

## Not in the protocol yet

Building and editing (offline only so far), healing items, PC and browser players in the same match.

## Running it locally

`.claude/launch.json`: `gs-local` runs the game server with the web socket on 7791, `api-local` the API on 8797,
`play-local` the page on 8771. Then:
`http://localhost:8771/play/?api=http://127.0.0.1:8797&match=ws://127.0.0.1:7791/` (the `?api=` and `?match=`
overrides only work on localhost).
