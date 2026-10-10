# The site, the VPS, and deploying

Merged on 2026-10-10 from the old web-lane handoff (`HANDOFF-WEB.md` and `handoff/`), with what has changed since
corrected. The browser game itself is described in `WEBPORT.md`.

## Owner rules

- Match the surrounding code style. No emojis in code.
- No pointless txt files. Delete temp files and scripts when done.
- Never print, log or store credentials, tokens or keys, and never put them in docs.
- Do not push to GitHub without asking.
- No Remote Play. No "Play on PC" button on `/portal/`. No `play.retrora.org`.
- No em dashes in site text (titles, footers, buttons).
- In the game, no controls bar: everybody knows Fortnite's controls. Esc opens a menu, and the controls are in it.
- Kill only processes you started, by PID, never by image name.
- Back up before any change on the VPS. Large downloads from the internet need the owner's yes (file, source, size).
- Do not look for the pak encryption key. Machine-wide changes (certificates, system files) need a yes.
- Ask when something is genuinely unclear; otherwise do the work.

Changed 2026-10-10 by the owner: `/play/` has its own login screen (it used to send signed-out visitors to
`/portal/?login`). Both pages share the same stored login.

## User flow

- Home `deploy/site/index.html`: one button, "Play now", to `/portal/`.
- `/portal/` `deploy/site/portal/index.html`: sign up or log in, then the seasons list. Season 1 (1.8.1) has Play, to
  `/play/`; the rest say coming soon. `?login` opens the Log in tab.
- `/play/`: built from `webport/` into `deploy/site/play/`. Loading screen, login (or the saved one), Select Game Mode,
  lobby, match. See `WEBPORT.md`.

## Login

`localStorage` keys shared by `/portal/` and `/play/`: `retrora.access`, `retrora.refresh`, `retrora.user`. Both call
`/api/v1/me`; on failure they try `/api/v1/auth/refresh` once, then forget the keys.

| call (`https://api.retrora.org`) | body | returns |
|---|---|---|
| `POST /api/v1/auth/register` | `{username, password}` | `{username, access, refresh}` |
| `POST /api/v1/auth/login` | `{username, password}` | `{username, access, refresh}` |
| `POST /api/v1/auth/refresh` | `{refresh}` | new `{access, refresh}` (rotates) |
| `GET /api/v1/me` | Bearer access token | profile: `username`, `is_admin` (admin or owner) |

Usernames: 3 to 24 letters, digits, dash or underscore. Passwords: at least 8 characters.

## The VPS

- Cloudflare in front of `169.58.174.96`; ssh as `root` with `~/.ssh/retrora_vps` (in `~/.ssh/config`).
- Site root `/opt/retrora-server/site`: `index.html`, `portal/`, `play/`, `downloads/`, icons.
- Game files `/opt/retrora-files/1.8.1/`: the 5 paks (about 17.5 GB), `heights-1.8.1.bin`, `manifest.json`, served at
  `https://retrora.org/gamefiles/1.8.1/<file>` with HTTP Range (206). Cloudflare passes ranges through uncached
  (about 1.7 s a round trip from the owner's machine; about 1 in 200 drops and is retried).
- nginx `/etc/nginx/conf.d/retrora-acme.conf`. In the `retrora.org` 443 block: gzip for wasm, js, css, json, svg;
  `/play/pkg*` cached a year as immutable (versioned by `?v=<hash>`); everything else `no-cache`; `/gamefiles/` serves
  only `manifest.json`, `*.pak`, `*.bin`. `www` 301-redirects to `retrora.org` (its own 443 block and SAN, or
  Cloudflare shows 526). The cert (certbot webroot `/var/www/vps-acme`) covers `retrora.org`, `www`, `admin`, `api`.
- The online match: `location /match/` proxies to `127.0.0.1:7790` (WebSocket upgrade, long read timeout), served by
  the `retrora-gameserver` service (`docs/web-match-bridge.md`).

## Deploy `/play/`

Run the tests and the build first (`WEBPORT.md`). Then back up, upload to a temp folder, swap. The page needs
`index.html`, `frontend.js`, `map-actors-1.8.1.json` and both engines; the swap replaces the whole folder, so all of
them go up.

```powershell
$s="/opt/retrora-server/site"; $stamp=Get-Date -Format yyyyMMddHHmmss
ssh -o BatchMode=yes root@169.58.174.96 "cp -a $s/play /root/play-backup-$stamp && rm -rf /tmp/play-new && mkdir -p /tmp/play-new/pkg /tmp/play-new/pkg-gl"
scp -o BatchMode=yes "deploy\site\play\index.html" "deploy\site\play\frontend.js" "deploy\site\play\map-actors-1.8.1.json" "root@169.58.174.96:/tmp/play-new/"
scp -o BatchMode=yes "deploy\site\play\pkg\retrora_web.js" "deploy\site\play\pkg\retrora_web_bg.wasm" "root@169.58.174.96:/tmp/play-new/pkg/"
scp -o BatchMode=yes "deploy\site\play\pkg-gl\retrora_web.js" "deploy\site\play\pkg-gl\retrora_web_bg.wasm" "root@169.58.174.96:/tmp/play-new/pkg-gl/"
ssh -o BatchMode=yes root@169.58.174.96 "rm -rf $s/play && mv /tmp/play-new $s/play && chmod -R a+rX $s/play"
```

A single page (portal, home): back it up to `/root/site-backup-<stamp>/` and copy it over. The live home page has been
patched in place before; diff it against the repo copy first.

PowerShell mangles complex quoting inside `ssh "..."`: for multi-line remote scripts, pipe a single-quoted here-string
into `ssh host "bash -s"`.

## Verify, roll back

```powershell
curl.exe -s -o NUL -w "%{http_code} %{size_download}`n" https://retrora.org/play/
curl.exe -s -D - -o NUL "https://retrora.org/play/pkg/retrora_web.js?v=<hash>" | Select-String cache-control
curl.exe -s -o NUL -r 0-63 -w "%{http_code}`n" https://retrora.org/gamefiles/1.8.1/pakchunk0-WindowsClient.pak
```

Expect 200, `immutable`, and 206. To roll back:

```powershell
ssh root@169.58.174.96 "ls -dt /root/play-backup-* | head -3"
ssh root@169.58.174.96 "rm -rf /opt/retrora-server/site/play && cp -a /root/play-backup-<stamp> /opt/retrora-server/site/play"
```

nginx: copy the conf to `/root/retrora-acme.conf.bak-<stamp>` first, then `nginx -t && systemctl reload nginx`.

## Platforms (2026-10-10)

| platform | how you play |
|---|---|
| any browser with WebGPU or WebGL2 (Windows, Mac, Linux, Android, iPhone and iPad, Xbox Edge) | `retrora.org/play/`; keyboard and mouse, touch, or a controller |
| Windows | the launcher, `/downloads/RetroraSetup.exe`, with the real builds |
| Linux | the launcher, `/downloads/Retrora-linux-x86_64.tar.gz` (glibc 2.38+); games through Wine or Proton are planned in `MAC-LINUX.md` |
| macOS | the browser; `.github/workflows/platform-builds.yml` can build an unsigned `Retrora.app` once pushed |
| PlayStation, Switch | no route: closed platforms with no usable browser |

The real clients are Windows x86-64 Direct3D 11 programs; consoles and iOS only run code signed by their platform
holder, which is why the browser engine is the way onto those devices.
