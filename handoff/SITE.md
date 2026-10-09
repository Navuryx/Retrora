# The live site

## User flow

```mermaid
flowchart LR
  Home["retrora.org home"] -->|Play now| Portal["/portal/ login or signup"]
  Portal --> Seasons["Seasons list (same page, signed in)"]
  Seasons -->|"Play on Season 1 (1.8.1)"| Play["/play/ browser game"]
  Play -->|"not signed in"| PortalLogin["/portal/?login"]
  Play -->|Sign out| Portal
```

- Home: [deploy/site/index.html](../deploy/site/index.html). One button, "Play now", to `/portal/`.
- Portal: [deploy/site/portal/index.html](../deploy/site/portal/index.html). Sign up or log in. Once signed in it shows
  the seasons list. Only Season 1 (1.8.1) has a Play button today, linking to `/play/`; the rest say "Coming soon".
  `?login` opens the Log in tab.
- Play: built from [webport/index.html](../webport/index.html) into [deploy/site/play/](../deploy/site/play/).
  Without a valid login it sends you to `/portal/?login`. Sign out clears the login and returns to `/portal/`.

## Login storage

`localStorage` keys shared by `/portal/` and `/play/`: `retrora.access`, `retrora.refresh`, `retrora.user`.
Both pages call `/api/v1/me`; on failure they try `/api/v1/auth/refresh` once, then forget the keys.

## Auth API (`https://api.retrora.org`)

| call | body | returns |
|---|---|---|
| `POST /api/v1/auth/register` | `{username, password}` | `{username, access, refresh}` |
| `POST /api/v1/auth/login` | `{username, password}` | `{username, access, refresh}` |
| `POST /api/v1/auth/refresh` | `{refresh}` | new `{access, refresh}` (rotates) |
| `GET /api/v1/me` | Bearer access token | profile with `username` |

Usernames: 3 to 24 letters, digits, dash or underscore. Passwords: at least 8 characters.

## Server

- Cloudflare in front of a VPS at `169.58.174.96`. ssh as `root` with the key `~/.ssh/retrora_vps` (already in
  `~/.ssh/config`).
- Site root: `/opt/retrora-server/site` (`index.html`, `portal/`, `play/`, `downloads/`, `web/`, icons).
- Game files: `/opt/retrora-files/1.8.1/` holds the 5 paks (about 17.5 GB), `heights-1.8.1.bin`, `manifest.json`.
  Served at `https://retrora.org/gamefiles/1.8.1/<file>` with HTTP Range (206).
- nginx: `/etc/nginx/conf.d/retrora-acme.conf` (backups `/root/retrora-acme.conf.bak-*`). In the `retrora.org` 443
  block: gzip for wasm, js, css, json, svg; `/play/pkg*` cached for a year as immutable (files are versioned with
  `?v=<hash>`); everything else `no-cache`; `/gamefiles/` only serves `manifest.json`, `*.pak` and `*.bin` names.
  `/downloads/Retrora-macos.dmg` answers 204 until the file exists (the home page shows the Mac button only on 200),
  `site.webmanifest` is served as `application/manifest+json`, and `*.bak` / `*.bak-<digits>` files return 404.
- `www.retrora.org`: its own 443 block 301-redirects to `https://retrora.org$request_uri`. The `retrora.org` cert
  (certbot webroot `/var/www/vps-acme`) covers `retrora.org`, `www`, `admin` and `api`; www is also in the port-80
  ACME block. Without a www block and SAN, Cloudflare (Full strict) shows error 526.
- Backups made by deploys: `/root/play-backup-<timestamp>`, `/root/site-backup-<timestamp>`.
- Cloudflare passes Range requests straight through (`cf-cache-status: DYNAMIC`). A range costs about 1.7 s round trip
  from the owner's machine.

## Test account

`webtest1009` was registered on the live site for automated tests. Its password is not recorded. The owner may delete it.
