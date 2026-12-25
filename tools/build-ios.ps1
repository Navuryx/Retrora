# Builds Retrora for iOS (dist\Retrora.ipa, unsigned, for AltStore / SideStore / Sideloadly) on GitHub's macOS runners:
# makes a temporary PRIVATE repository, pushes the ios\ folder with the workflow, waits for the build, downloads the
# .ipa, and deletes the repository again (the owner's way, 2026-10-16: no Mac needed, nothing left on GitHub).
# Needs the GitHub CLI signed in with the repo, workflow and delete_repo scopes. -Keep leaves the repository.
param([switch]$Keep)

$ErrorActionPreference = "Stop"
$root = Resolve-Path (Join-Path $PSScriptRoot "..")
# Build under an account that may delete the repository afterwards, whatever account gh has active: on 2026-10-17 the active
# one (Navuryx) had no delete_repo scope, and the temporary repository stayed on GitHub. RETRORA_IOS_GH_USER picks another.
$builder = if ($env:RETRORA_IOS_GH_USER) { $env:RETRORA_IOS_GH_USER } else { "HitBoyXx23-dev" }
$token = (gh auth token -h github.com -u $builder 2>$null)
if ($token) { $env:GH_TOKEN = "$token".Trim() } else { Write-Host "gh has no login for $builder; using the active account" }
$scopes = (gh api -i user 2>$null | Select-String -Pattern "^X-Oauth-Scopes:" | ForEach-Object { $_.Line })
if ($scopes -notmatch "delete_repo") { throw "The gh account used ($builder) cannot delete repositories (no delete_repo scope), so the build repository would be left on GitHub. Run: gh auth refresh -h github.com -s delete_repo" }
$owner = (gh api user --jq .login).Trim()
$name = "retrora-ios-build-" + (Get-Date -Format "yyyyMMddHHmmss")
$work = Join-Path $env:TEMP $name
$dist = Join-Path $root "dist"

New-Item -ItemType Directory -Path $work | Out-Null
Copy-Item (Join-Path $root "ios\*") $work -Recurse
# Season 1's engine (ios/engine over xbox/engine over webport) with the files it compiles in, mirrored under _src/ so its relative
# paths resolve as in this repository. No build outputs, no game files.
$src = Join-Path $work "_src"
foreach ($part in @("webport\src", "webport\audio", "webport\data", "webport\textures", "xbox\engine\src", "assets\custom-cosmetics\leviathan", "assets\custom-emotes\hoppindih")) {
    New-Item -ItemType Directory -Path (Split-Path (Join-Path $src $part)) -Force | Out-Null
    Copy-Item (Join-Path $root $part) (Join-Path $src $part) -Recurse
}
foreach ($file in @("webport\Cargo.toml", "webport\Cargo.lock", "webport\frontend.js", "xbox\engine\Cargo.toml", "xbox\engine\build.rs")) {
    New-Item -ItemType Directory -Path (Split-Path (Join-Path $src $file)) -Force | Out-Null
    Copy-Item (Join-Path $root $file) (Join-Path $src $file)
}
New-Item -ItemType Directory -Path (Join-Path $src "data") -Force | Out-Null
Copy-Item (Join-Path $root "data\*-1.8.1.*") (Join-Path $src "data")
# Winterfest 2023 (28.01) heights when present (deploy/site/play or data); engine opens either beside the paks.
foreach ($heights in @(
    (Join-Path $root "data\heights-28.01.bin"),
    (Join-Path $root "deploy\site\play\heights-28.01.bin")
)) {
    if (Test-Path $heights) {
        Copy-Item $heights (Join-Path $src "data\heights-28.01.bin") -Force
        break
    }
}
Copy-Item (Join-Path $root "data\*-28.01.*") (Join-Path $src "data") -ErrorAction SilentlyContinue
Remove-Item (Join-Path $work "remake") -Recurse -Force -ErrorAction SilentlyContinue   # the Fortnite-Rust route is not used by the app
New-Item -ItemType Directory -Path (Join-Path $work ".github\workflows") -Force | Out-Null
Copy-Item (Join-Path $work "ci\ios.yml") (Join-Path $work ".github\workflows\ios.yml")

# From here on every step is a native tool (git, gh) checked by its exit code: Windows PowerShell 5.1 would otherwise stop
# on any warning they print to stderr (git's "LF will be replaced by CRLF", 2026-11-08).
$ErrorActionPreference = "Continue"
Push-Location $work
try {
    git init -q -b main
    git add -A
    git -c user.name="Retrora build" -c user.email="build@retrora.org" commit -q -m "Retrora for iOS"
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
    if (-not $ok) {
        gh run view $run -R "$owner/$name" --log-failed | Select-Object -Last 80
        # Whatever the run did produce (screenshots, the patcher's output) is still worth having.
        gh run download $run -R "$owner/$name" -n Retrora-ipa -D (Join-Path $root "dist\ios-check-failed") 2>$null
        throw "the iOS build failed (log above)"
    }
    $results = Join-Path $work "results"
    gh run download $run -R "$owner/$name" -n Retrora-ipa -D $results
    New-Item -ItemType Directory -Path $dist -Force | Out-Null
    Copy-Item (Join-Path $results "Retrora.ipa") (Join-Path $dist "Retrora.ipa") -Force
    # The simulator screenshots of every page, and the patcher's run on a real Fortnite IPA.
    $shots = Join-Path $dist "ios-check"
    if (Test-Path $shots) { Remove-Item $shots -Recurse -Force }
    New-Item -ItemType Directory -Path $shots | Out-Null
    Get-ChildItem $results -File | Where-Object { $_.Extension -in ".png", ".txt" } | Copy-Item -Destination $shots
    Get-Content (Join-Path $shots "patch.txt") -ErrorAction SilentlyContinue
    Write-Host ("Wrote {0} ({1:N0} bytes)" -f (Join-Path $dist "Retrora.ipa"), (Get-Item (Join-Path $dist "Retrora.ipa")).Length)
}
finally {
    Pop-Location
    if (-not $Keep) {
        gh repo delete "$owner/$name" --yes 2>$null | Out-Null
        if ($LASTEXITCODE -eq 0) { Write-Host "Deleted $owner/$name" } else { Write-Host "Could not delete $owner/$name; delete it on GitHub" }
    }
    Remove-Item $work -Recurse -Force -ErrorAction SilentlyContinue
}
