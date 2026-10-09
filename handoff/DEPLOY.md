# Build, test, deploy, roll back

## Test

```powershell
cargo test --manifest-path webport\Cargo.toml
cargo test --bin retrora
cargo test --manifest-path server\Cargo.toml
```

## Build the browser game

```powershell
powershell -NoProfile -ExecutionPolicy Bypass -File webport\build.ps1
```

Output goes to `deploy\site\play` (`index.html`, `pkg\`, `pkg-gl\`). The script prints the build hash used in `?v=`.
A full build takes about 5 minutes.

## Deploy `/play/`

Back up, upload to a temp folder, swap:

```powershell
$s="/opt/retrora-server/site"; $stamp=Get-Date -Format yyyyMMddHHmmss
ssh -o BatchMode=yes root@169.58.174.96 "cp -a $s/play /root/play-backup-$stamp && rm -rf /tmp/play-new && mkdir -p /tmp/play-new/pkg /tmp/play-new/pkg-gl"
scp -o BatchMode=yes "deploy\site\play\index.html" "root@169.58.174.96:/tmp/play-new/index.html"
scp -o BatchMode=yes "deploy\site\play\pkg\retrora_web.js" "deploy\site\play\pkg\retrora_web_bg.wasm" "root@169.58.174.96:/tmp/play-new/pkg/"
scp -o BatchMode=yes "deploy\site\play\pkg-gl\retrora_web.js" "deploy\site\play\pkg-gl\retrora_web_bg.wasm" "root@169.58.174.96:/tmp/play-new/pkg-gl/"
ssh -o BatchMode=yes root@169.58.174.96 "rm -rf $s/play && mv /tmp/play-new $s/play && chmod -R a+rX $s/play"
```

## Deploy a single page (portal, home)

```powershell
$s="/opt/retrora-server/site"; $stamp=Get-Date -Format yyyyMMddHHmmss
ssh -o BatchMode=yes root@169.58.174.96 "mkdir -p /root/site-backup-$stamp && cp -a $s/portal /root/site-backup-$stamp/"
scp -o BatchMode=yes "deploy\site\portal\index.html" "root@169.58.174.96:$s/portal/index.html"
```

The live home page `index.html` has been patched in place before; diff it against the repo copy before overwriting.

## Verify

```powershell
curl.exe -s -o NUL -w "%{http_code} %{size_download}`n" https://retrora.org/play/
curl.exe -s -D - -o NUL "https://retrora.org/play/pkg/retrora_web.js?v=<hash>" | Select-String cache-control
curl.exe -s -o NUL -r 0-63 -w "%{http_code}`n" https://retrora.org/gamefiles/1.8.1/pakchunk0-WindowsClient.pak
```

Expect 200, `immutable`, and 206.

## Roll back

```powershell
ssh root@169.58.174.96 "ls -dt /root/play-backup-* | head -3"
ssh root@169.58.174.96 "rm -rf /opt/retrora-server/site/play && cp -a /root/play-backup-<stamp> /opt/retrora-server/site/play"
```

## nginx changes

Edit `/etc/nginx/conf.d/retrora-acme.conf` only after copying it to `/root/retrora-acme.conf.bak-<stamp>`, then
`nginx -t && systemctl reload nginx`.

## Commits

Focused commits, clear messages, no push without the owner's yes. Commit source changes and the rebuilt
`deploy/site/play` bundle separately.
