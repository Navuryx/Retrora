param(
    [string]$Out = ""
)

$ErrorActionPreference = "Stop"
$webport = $PSScriptRoot
$repo = Split-Path -Parent $webport
if (-not $Out) { $Out = Join-Path $repo "deploy\site\play\engine" }

Push-Location $webport
try {
    cargo build --release --target wasm32-unknown-unknown
    if ($LASTEXITCODE -ne 0) { throw "cargo build failed (exit $LASTEXITCODE)." }
    $target = if ($env:CARGO_TARGET_DIR) { $env:CARGO_TARGET_DIR } else { Join-Path $webport "target" }
    $wasm = Join-Path $target "wasm32-unknown-unknown\release\retrora_web.wasm"
    wasm-bindgen --target web --out-dir (Join-Path $webport "pkg") $wasm
    if ($LASTEXITCODE -ne 0) { throw "wasm-bindgen failed (exit $LASTEXITCODE). Install it with: cargo install wasm-bindgen-cli --version 0.2.127" }
} finally {
    Pop-Location
}

New-Item -ItemType Directory -Force -Path (Join-Path $Out "pkg") | Out-Null
Copy-Item -Force (Join-Path $webport "index.html") (Join-Path $Out "index.html")
foreach ($name in "retrora_web.js", "retrora_web_bg.wasm") {
    Copy-Item -Force (Join-Path $webport "pkg\$name") (Join-Path $Out "pkg\$name")
}
Write-Host "Page and engine copied to $Out"
