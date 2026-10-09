param(
    [switch]$SkipLauncherBuild
)

$ErrorActionPreference = "Stop"
$root = Resolve-Path (Join-Path $PSScriptRoot "..")
$installer = Join-Path $root "installer"
$dist = Join-Path $root "dist"

function Invoke-Cargo {
    param([string[]]$CargoArgs)
    & cargo @CargoArgs
    if ($LASTEXITCODE -ne 0) {
        throw "cargo $($CargoArgs -join ' ') failed with exit code $LASTEXITCODE"
    }
}

Push-Location $root
try {
    if (-not $SkipLauncherBuild) {
        Write-Host "Building the launcher and the in-game helper (release)"
        Invoke-Cargo @("build", "--release", "-p", "retrora", "--bin", "retrora")
        Invoke-Cargo @("build", "--release", "-p", "retrora-helper")
    }

    $metadata = & cargo metadata --format-version 1 --no-deps | ConvertFrom-Json
    $release = Join-Path $metadata.target_directory "release"
    $payloadSources = [ordered]@{
        "Retrora.exe"        = Join-Path $release "retrora.exe"
        "retrora-helper.dll" = Join-Path $release "xinput1_3.dll"
    }

    $staging = Join-Path $installer "target\payload"
    if (Test-Path $staging) {
        Remove-Item $staging -Recurse -Force
    }
    New-Item -ItemType Directory -Path $staging | Out-Null
    foreach ($name in $payloadSources.Keys) {
        $source = $payloadSources[$name]
        if (-not (Test-Path $source -PathType Leaf)) {
            throw "$source is missing. Build it first or run without -SkipLauncherBuild."
        }
        $magic = [System.IO.File]::ReadAllBytes($source)[0..1]
        if ($magic[0] -ne 0x4D -or $magic[1] -ne 0x5A) {
            throw "$source is not a Windows executable."
        }
        Copy-Item $source (Join-Path $staging $name)
        Write-Host ("  {0,-20} {1,12:N0} bytes  from {2}" -f $name, (Get-Item $source).Length, $source)
    }

    $version = (Select-String -Path (Join-Path $root "Cargo.toml") -Pattern '^version\s*=\s*"([^"]+)"' | Select-Object -First 1).Matches[0].Groups[1].Value

    Write-Host "Building RetroraSetup.exe $version"
    $saved = @{
        CARGO_TARGET_DIR        = $env:CARGO_TARGET_DIR
        RETRORA_PAYLOAD_DIR     = $env:RETRORA_PAYLOAD_DIR
        RETRORA_PAYLOAD_VERSION = $env:RETRORA_PAYLOAD_VERSION
    }
    try {
        $env:CARGO_TARGET_DIR = Join-Path $installer "target"
        $env:RETRORA_PAYLOAD_DIR = $staging
        $env:RETRORA_PAYLOAD_VERSION = $version
        Invoke-Cargo @("build", "--release", "--manifest-path", (Join-Path $installer "Cargo.toml"))
    }
    finally {
        foreach ($key in $saved.Keys) {
            if ($null -eq $saved[$key]) {
                Remove-Item "Env:$key" -ErrorAction SilentlyContinue
            }
            else {
                Set-Item "Env:$key" $saved[$key]
            }
        }
    }

    New-Item -ItemType Directory -Path $dist -Force | Out-Null
    $output = Join-Path $dist "RetroraSetup.exe"
    Copy-Item (Join-Path $installer "target\release\retrora-setup.exe") $output -Force
    Remove-Item $staging -Recurse -Force

    $file = Get-Item $output
    $hash = (Get-FileHash $output -Algorithm SHA256).Hash
    Write-Host ("Wrote {0} ({1:N0} bytes, SHA256 {2})" -f $file.FullName, $file.Length, $hash)
}
finally {
    Pop-Location
}
