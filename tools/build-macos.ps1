# Builds Retrora for macOS (dist\Retrora-macos.dmg: one app for Apple Silicon and Intel) on GitHub's Mac runners, the way
# tools\build-ios.ps1 builds the iOS app: a temporary PRIVATE repository gets the launcher's source and the workflow
# (packaging\macos\macos.yml), the build runs and checks the app (the headless catalogue export, and a screenshot of its window),
# the results come back to dist\macos-check, and the repository is deleted again. -Keep leaves it.
# Only the launcher goes up: Cargo.toml (its workspace cut down to the launcher), Cargo.lock, build.rs, src, assets, the macOS
# packaging, and the three files src embeds from elsewhere. Not the server, the bots, the helper, keys or data.
# Needs the GitHub CLI signed in with the repo, workflow and delete_repo scopes (RETRORA_IOS_GH_USER picks the account, as for iOS).
# -Check runs packaging\macos\mac-build-check.yml instead: a native Mac Fortnite build (fortforge's 3.1) played through the launcher
# on the Mac, its results in dist\macos-build-check. Nothing is built for release then.
param([switch]$Keep, [switch]$Check)

$ErrorActionPreference = "Stop"
$root = Resolve-Path (Join-Path $PSScriptRoot "..")
$builder = if ($env:RETRORA_IOS_GH_USER) { $env:RETRORA_IOS_GH_USER } else { "HitBoyXx23-dev" }
$token = (gh auth token -h github.com -u $builder 2>$null)
if ($token) { $env:GH_TOKEN = "$token".Trim() } else { Write-Host "gh has no login for $builder; using the active account" }
$scopes = (gh api -i user 2>$null | Select-String -Pattern "^X-Oauth-Scopes:" | ForEach-Object { $_.Line })
if ($scopes -notmatch "delete_repo") { throw "The gh account used ($builder) cannot delete repositories (no delete_repo scope), so the build repository would be left on GitHub. Run: gh auth refresh -h github.com -s delete_repo" }
$owner = (gh api user --jq .login).Trim()
$name = "retrora-macos-build-" + (Get-Date -Format "yyyyMMddHHmmss")
$work = Join-Path $env:TEMP $name
$dist = Join-Path $root "dist"

New-Item -ItemType Directory -Path $work | Out-Null
foreach ($item in "Cargo.lock", "LICENSE", "build.rs", "src", "assets") { Copy-Item (Join-Path $root $item) $work -Recurse }
# Include retrora-rac sources (needed by retrora-server), never rac/signing/.
foreach ($item in "rac\Cargo.toml", "rac\build.rs", "rac\assets", "rac\src") {
    $to = Join-Path $work $item
    New-Item -ItemType Directory -Path (Split-Path $to) -Force | Out-Null
    Copy-Item (Join-Path $root $item) $to -Recurse -Force
}
# assets\7zip holds Windows programs the Mac build never uses.
Remove-Item (Join-Path $work "assets\7zip") -Recurse -Force -ErrorAction SilentlyContinue
foreach ($file in "deploy\vps\og-chat.crt", "deploy\Caddyfile", "server\src\redirect.rs", "packaging\macos\Info.plist") {
    $to = Join-Path $work $file
    New-Item -ItemType Directory -Path (Split-Path $to) -Force | Out-Null
    Copy-Item (Join-Path $root $file) $to
}
# The local server too (2026-11-06: offline play and hosting on a Mac), as tools\deploy-server-and-relay.ps1 sends it to the VPS:
# its sources, the files it borrows from the launcher and the web engine (read off its own `#[path = "../../..."]` lines, never a
# hand list), and the data it embeds. No database, no keys.
# Not server\data: it is a database (retrora.db), and the build does not read it.
foreach ($item in "server\Cargo.toml", "server\build.rs", "server\src") {
    $to = Join-Path $work $item
    New-Item -ItemType Directory -Path (Split-Path $to) -Force | Out-Null
    # server\src already exists (redirect.rs went in above), and Copy-Item into an existing folder nests it as server\src\src,
    # which left the server with no main.rs on the Mac runner (2026-11-08). Copy the contents in that case.
    if (Test-Path $to -PathType Container) { Copy-Item (Join-Path $root "$item\*") $to -Recurse -Force }
    else { Copy-Item (Join-Path $root $item) $to -Recurse }
}
$borrowed = Select-String -Path (Join-Path $root "server\src\*.rs") -Pattern '#\[path = "\.\./\.\./([^"]+)"\]' |
    ForEach-Object { $_.Matches[0].Groups[1].Value } | Sort-Object -Unique
# What it embeds, read off its own include_bytes! / include_str! / account_bin_asset! lines (data/melee-hit-1.8.1.txt is a .txt,
# so no extension filter would have it). Also include server/data/*.json (never retrora.db).
$included = Select-String -Path (Join-Path $root "server\src\*.rs") -Pattern '(?:include_(?:bytes|str)|account_bin_asset)!\("\.\./\.\./([^"]+)"' -AllMatches |
    ForEach-Object { $_.Matches } | ForEach-Object { $_.Groups[1].Value } | Sort-Object -Unique
$serverData = Select-String -Path (Join-Path $root "server\src\*.rs") -Pattern '(?:include_(?:bytes|str)|account_bin_asset)!\("\.\./(data/[^"]+)"' -AllMatches |
    ForEach-Object { $_.Matches } | ForEach-Object { "server/" + $_.Groups[1].Value } | Sort-Object -Unique
$embedded = @($borrowed) + @($included) + @($serverData)
# A borrowed file can borrow in turn, relative to its own folder (webport\src\collide.rs has #[path = "collision_cache.rs"],
# which the Mac runner could not find, 2026-11-08). Follow those until nothing new turns up.
$queue = [System.Collections.Generic.Queue[string]]::new()
foreach ($file in $borrowed) { $queue.Enqueue($file) }
while ($queue.Count -gt 0) {
    $file = $queue.Dequeue()
    $source = Join-Path $root $file
    if (-not (Test-Path $source)) { continue }
    $dir = Split-Path $file
    # Its embedded data too (webport\src\bot_policy.rs: include_str!("bot-policy-v1.json"), 2026-11-13).
    foreach ($m in (Select-String -Path $source -Pattern '#\[path = "([^"]+)"\]|include_(?:bytes|str)!\("([^"]+)"\)' -AllMatches | ForEach-Object { $_.Matches })) {
        $rel = if ($m.Groups[1].Success) { $m.Groups[1].Value } else { $m.Groups[2].Value }
        $next = [System.IO.Path]::GetFullPath((Join-Path (Join-Path $root $dir) $rel)).Substring(([string]$root).Length).TrimStart('\', '/')
        if ($embedded -notcontains $next) { $embedded += $next; if ($next -like "*.rs") { $queue.Enqueue($next) } }
    }
}
foreach ($file in $embedded) {
    $to = Join-Path $work $file
    New-Item -ItemType Directory -Path (Split-Path $to) -Force | Out-Null
    Copy-Item (Join-Path $root $file) $to -Force
}
# The launcher and the server: the other workspace members are not sent.
$manifest = Get-Content (Join-Path $root "Cargo.toml") -Raw
$manifest = $manifest -replace '(?m)^members\s*=\s*\[[^\]]*\]', 'members = ["server", "rac"]' -replace '(?m)^default-members\s*=\s*\[[^\]]*\]', 'default-members = [".", "server"]'
[System.IO.File]::WriteAllText((Join-Path $work "Cargo.toml"), $manifest, (New-Object System.Text.UTF8Encoding $false))
New-Item -ItemType Directory -Path (Join-Path $work ".github\workflows") -Force | Out-Null
$workflow = if ($Check) { "mac-build-check.yml" } else { "macos.yml" }
Copy-Item (Join-Path $root "packaging\macos\$workflow") (Join-Path $work ".github\workflows\$workflow")
Set-Content -Path (Join-Path $work ".gitignore") -Value "target/"

# From here on every step is a native tool (git, gh) checked by its exit code: Windows PowerShell 5.1 would otherwise stop
# on any warning they print to stderr (git's "LF will be replaced by CRLF", 2026-11-08).
$ErrorActionPreference = "Continue"
Push-Location $work
try {
    git init -q -b main
    git add -A
    git -c user.name="Retrora build" -c user.email="build@retrora.org" commit -q -m "Retrora for macOS"
    gh repo create "$owner/$name" --private --source . --push | Out-Null
    if ($LASTEXITCODE -ne 0) { throw "couldn't create the repository" }
    Write-Host "Building in $owner/$name (private)"
    $run = $null
    for ($i = 0; $i -lt 30 -and -not $run; $i++) {
        Start-Sleep 4
        $run = (gh run list -R "$owner/$name" --limit 1 --json databaseId --jq ".[0].databaseId")
    }
    if (-not $run) { throw "the build did not start" }
    gh run watch $run -R "$owner/$name" --exit-status | Out-Null
    $ok = $LASTEXITCODE -eq 0
    $results = Join-Path $dist $(if ($Check) { "macos-build-check" } else { "macos-check" })
    if (Test-Path $results) { Remove-Item $results -Recurse -Force }
    gh run download $run -R "$owner/$name" -n $(if ($Check) { "Retrora-mac-build-check" } else { "Retrora-macos" }) -D $results 2>$null
    if ($Check) {
        if (-not $ok) { gh run view $run -R "$owner/$name" --log-failed | Select-Object -Last 60 }
        Get-Content (Join-Path $results "machine.txt"), (Join-Path $results "launch.txt"), (Join-Path $results "what-it-said.txt") -ErrorAction SilentlyContinue
        Write-Host "The check's results are in $results"
        return
    }
    if (-not $ok) {
        gh run view $run -R "$owner/$name" --log-failed | Select-Object -Last 80
        throw "the macOS build failed (log above; whatever it produced is in $results)"
    }
    # Both kinds, and the signed app's files the update list publishes (tools\publish-update.ps1 -Mac).
    foreach ($dmg in "Retrora-macos.dmg", "Retrora-macos-ManualUpdate.dmg") {
        Move-Item (Join-Path $results $dmg) (Join-Path $dist $dmg) -Force
        Write-Host ("Wrote {0} ({1:N0} bytes)" -f (Join-Path $dist $dmg), (Get-Item (Join-Path $dist $dmg)).Length)
    }
    $update = Join-Path $dist "macos\update"
    if (Test-Path $update) { Remove-Item $update -Recurse -Force }
    New-Item -ItemType Directory -Path $update -Force | Out-Null
    Copy-Item (Join-Path $results "update\*") $update
    Copy-Item (Join-Path $results "version.txt") $update
    Get-Content (Join-Path $results "lipo.txt"), (Join-Path $results "export.txt"), (Join-Path $results "update.txt") -ErrorAction SilentlyContinue
    Write-Host "The update's files are in $update; the window's screenshot is $(Join-Path $results 'window.png')"
}
finally {
    # A gh or git warning on stderr must not stop the clean-up (Windows PowerShell turns redirected stderr into errors).
    $ErrorActionPreference = "Continue"
    Pop-Location
    if (-not $Keep) {
        gh repo delete "$owner/$name" --yes 2>$null | Out-Null
        if ($LASTEXITCODE -eq 0) { Write-Host "Deleted $owner/$name" } else { Write-Host "Could not delete $owner/$name; delete it on GitHub" }
    }
    Remove-Item $work -Recurse -Force -ErrorAction SilentlyContinue
}
