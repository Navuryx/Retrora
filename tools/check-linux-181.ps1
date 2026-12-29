# Proves the real Windows 1.8.1 on Linux (and so on a Steam Deck) through the Linux launcher, on GitHub's Linux runner
# (tools\linux-181-check.yml): Wine + DXVK on software Vulkan, the launcher's own login gate, screenshots and logs back in
# dist\linux-181-check. Like tools\build-macos.ps1, a temporary PRIVATE repository gets the launcher's and the server's source (the
# same set build-macos.ps1 sends: no bots, keys or data) and the in-game helper built here, and is deleted afterwards. -Keep leaves it.
# -StageOnly prepares the same tree in %TEMP% and stops before GitHub, so it can be built on a local Linux (WSL) first.
param([switch]$Keep, [switch]$StageOnly)
$ErrorActionPreference = "Stop"
$root = Resolve-Path (Join-Path $PSScriptRoot "..")
if (-not $StageOnly) {
    $builder = if ($env:RETRORA_IOS_GH_USER) { $env:RETRORA_IOS_GH_USER } else { "HitBoyXx23-dev" }
    $token = (gh auth token -h github.com -u $builder 2>$null)
    if ($token) { $env:GH_TOKEN = "$token".Trim() } else { Write-Host "gh has no login for $builder; using the active account" }
    $scopes = (gh api -i user 2>$null | Select-String -Pattern "^X-Oauth-Scopes:" | ForEach-Object { $_.Line })
    if ($scopes -notmatch "delete_repo") { throw "The gh account used ($builder) cannot delete repositories (no delete_repo scope). Run: gh auth refresh -h github.com -s delete_repo" }
    $owner = (gh api user --jq .login).Trim()
}
$name = "retrora-linux-181-check-" + (Get-Date -Format "yyyyMMddHHmmss")
$work = Join-Path $env:TEMP $name
$results = Join-Path $root "dist\linux-181-check"

# The helper, built here (it is a Windows DLL), as tools\build-linux-zig.ps1 packs it.
$helperTarget = if ($env:RETRORA_HELPER_TARGET) { $env:RETRORA_HELPER_TARGET } elseif (Test-Path "E:\") { "E:\Retrora\cargo\helper-release" } else { Join-Path $root "target-helper" }
$saved = $env:CARGO_TARGET_DIR
$env:CARGO_TARGET_DIR = $helperTarget
Push-Location $root
cmd /c "cargo build --release -p retrora-helper 2>&1" | Select-Object -Last 2
Pop-Location
$env:CARGO_TARGET_DIR = $saved
if ($LASTEXITCODE -ne 0) { throw "the helper build failed (above)" }

New-Item -ItemType Directory -Path $work | Out-Null
foreach ($item in "Cargo.lock", "LICENSE", "build.rs", "src", "assets", "rac") { Copy-Item (Join-Path $root $item) $work -Recurse }
Remove-Item (Join-Path $work "assets\7zip") -Recurse -Force -ErrorAction SilentlyContinue
foreach ($file in "deploy\vps\og-chat.crt", "deploy\Caddyfile", "server\src\redirect.rs", "packaging\macos\Info.plist") {
    $to = Join-Path $work $file
    New-Item -ItemType Directory -Path (Split-Path $to) -Force | Out-Null
    Copy-Item (Join-Path $root $file) $to
}
# Not server\data: it is a database (retrora.db), and the build does not read it.
foreach ($item in "server\Cargo.toml", "server\build.rs", "server\src") {
    $to = Join-Path $work $item
    New-Item -ItemType Directory -Path (Split-Path $to) -Force | Out-Null
    if (Test-Path $to -PathType Container) { Copy-Item (Join-Path $root "$item\*") $to -Recurse -Force }
    else { Copy-Item (Join-Path $root $item) $to -Recurse }
}
$borrowed = Select-String -Path (Join-Path $root "server\src\*.rs") -Pattern '#\[path = "\.\./\.\./([^"]+)"\]' |
    ForEach-Object { $_.Matches[0].Groups[1].Value } | Sort-Object -Unique
$included = Select-String -Path (Join-Path $root "server\src\*.rs") -Pattern 'include_(?:bytes|str)!\("\.\./\.\./([^"]+)"\)' -AllMatches |
    ForEach-Object { $_.Matches } | ForEach-Object { $_.Groups[1].Value } | Sort-Object -Unique
$macroIncluded = Select-String -Path (Join-Path $root "server\src\*.rs") -Pattern 'account_bin_asset!\([^"]*"([^"]+)"\)' -AllMatches |
    ForEach-Object { $_.Matches } | ForEach-Object { $_.Groups[1].Value } | Sort-Object -Unique
$serverData = @(Get-ChildItem (Join-Path $root "server\data\*.json") -File -EA SilentlyContinue | ForEach-Object { "server\data\$($_.Name)" })
$embedded = @($borrowed) + @($included) + @($macroIncluded) + $serverData
$queue = [System.Collections.Generic.Queue[string]]::new()
foreach ($file in $borrowed) { $queue.Enqueue($file) }
while ($queue.Count -gt 0) {
    $file = $queue.Dequeue()
    $source = Join-Path $root $file
    if (-not (Test-Path $source)) { continue }
    $dir = Split-Path $file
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
New-Item -ItemType Directory -Path (Join-Path $work "helper") -Force | Out-Null
Copy-Item (Join-Path $helperTarget "release\xinput1_3.dll") (Join-Path $work "helper\retrora-helper.dll")
$manifest = Get-Content (Join-Path $root "Cargo.toml") -Raw
$manifest = $manifest -replace '(?m)^members\s*=\s*\[[^\]]*\]', 'members = ["server", "rac"]' -replace '(?m)^default-members\s*=\s*\[[^\]]*\]', 'default-members = [".", "server"]'
[System.IO.File]::WriteAllText((Join-Path $work "Cargo.toml"), $manifest, (New-Object System.Text.UTF8Encoding $false))
New-Item -ItemType Directory -Path (Join-Path $work ".github\workflows") -Force | Out-Null
Copy-Item (Join-Path $root "tools\linux-181-check.yml") (Join-Path $work ".github\workflows\linux-181-check.yml")
Set-Content -Path (Join-Path $work ".gitignore") -Value "target/"
if ($StageOnly) {
    Write-Host "Staged in $work (nothing sent to GitHub)"
    return
}
$ErrorActionPreference = "Continue"
Push-Location $work
try {
    git init -q -b main
    git add -A
    git -c user.name="Retrora build" -c user.email="build@retrora.org" commit -q -m "Retrora 1.8.1 on Linux check"
    gh repo create "$owner/$name" --private --source . --push | Out-Null
    if ($LASTEXITCODE -ne 0) { throw "couldn't create the repository" }
    Write-Host "Checking in $owner/$name (private)"
    $run = $null
    for ($i = 0; $i -lt 30 -and -not $run; $i++) {
        Start-Sleep 4
        $run = (gh run list -R "$owner/$name" --limit 1 --json databaseId --jq ".[0].databaseId")
    }
    if (-not $run) { throw "the check did not start" }
    gh run watch $run -R "$owner/$name" --interval 60 | Out-Null
    if (Test-Path $results) { Remove-Item $results -Recurse -Force }
    gh run download $run -R "$owner/$name" -n linux-181-check -D $results 2>$null
    gh run view $run -R "$owner/$name" --log-failed 2>$null | Select-Object -Last 40
    Get-Content (Join-Path $results "download.txt"), (Join-Path $results "vulkan.txt") -ErrorAction SilentlyContinue
    Get-Content (Join-Path $results "gate.txt") -ErrorAction SilentlyContinue | Select-String "aborted login|signed in|lobby map|EXITED|panicked|gate exit|still running" | ForEach-Object { $_.Line }
    Write-Host "Results (screenshots, game and DXVK logs) are in $results"
}
finally {
    $ErrorActionPreference = "Continue"
    Pop-Location
    if (-not $Keep) {
        gh repo delete "$owner/$name" --yes 2>$null | Out-Null
        if ($LASTEXITCODE -eq 0) { Write-Host "Deleted $owner/$name" } else { Write-Host "Could not delete $owner/$name; delete it on GitHub" }
    }
    Remove-Item $work -Recurse -Force -ErrorAction SilentlyContinue
}
