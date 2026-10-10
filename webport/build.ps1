param(
    [string]$Out = ""
)

$ErrorActionPreference = "Stop"
$webport = $PSScriptRoot
$repo = Split-Path -Parent $webport
if (-not $Out) { $Out = Join-Path $repo "deploy\site\play" }
$target = if ($env:CARGO_TARGET_DIR) { $env:CARGO_TARGET_DIR } else { Join-Path $webport "target" }
$wasm = Join-Path $target "wasm32-unknown-unknown\release\retrora_web.wasm"
$builds = @(
    @{ Folder = "pkg"; Features = @() },
    @{ Folder = "pkg-gl"; Features = @("--features", "webgl") }
)

Push-Location $webport
$ErrorActionPreference = "Continue"
try {
    foreach ($build in $builds) {
        cargo build --release --target wasm32-unknown-unknown --lib @($build.Features)
        if ($LASTEXITCODE -ne 0) { throw "cargo build failed (exit $LASTEXITCODE)." }
        wasm-bindgen --target web --out-dir (Join-Path $webport $build.Folder) $wasm
        if ($LASTEXITCODE -ne 0) { throw "wasm-bindgen failed (exit $LASTEXITCODE). Install it with: cargo install wasm-bindgen-cli --version 0.2.127" }
    }
} finally {
    Pop-Location
    $ErrorActionPreference = "Stop"
}

foreach ($build in $builds) {
    $folder = Join-Path $Out $build.Folder
    New-Item -ItemType Directory -Force -Path $folder | Out-Null
    foreach ($name in "retrora_web.js", "retrora_web_bg.wasm") {
        Copy-Item -Force (Join-Path $webport "$($build.Folder)\$name") (Join-Path $folder $name)
    }
}
Copy-Item -Force (Join-Path $repo "data\map-actors-1.8.1.json") (Join-Path $Out "map-actors-1.8.1.json")
$version = (Get-FileHash -Algorithm SHA256 (Join-Path $webport "pkg\retrora_web_bg.wasm")).Hash.Substring(0, 12).ToLowerInvariant()
$page = [System.IO.File]::ReadAllText((Join-Path $webport "index.html")).Replace("__BUILD__", $version)
[System.IO.File]::WriteAllText((Join-Path $Out "index.html"), $page, (New-Object System.Text.UTF8Encoding $false))
Write-Host "Page and both engines (WebGPU, WebGL2) written to $Out, build $version"
