param(
    [switch]$SkipLauncherBuild,
    # The two kinds of Retrora (Cargo.toml [features]; the owner decides which ships before December). A normal build updates
    # itself and the in-game helper. -NoRemoteUpdates: a launcher that never updates anything (dist\RetroraSetup-<version>.exe, "Retrora Manual Update").
    # -NoHelperUpdates: a launcher that updates itself but keeps its setup's helper DLL (dist\RetroraSetup-FixedHelper.exe).
    # Such a launcher is built in a target folder of its own, so tools\publish-update.ps1 (which reads the normal release folder)
    # can never publish a launcher that stops updating. tools\build-setups.ps1 builds the normal and the Manual Update setup.
    [switch]$NoRemoteUpdates,
    [switch]$NoHelperUpdates,
    [switch]$RequireRac,
    [switch]$SkipRac,
    [string]$RacInstaller,
    [uri]$RacInstallerUrl,
    [string]$RacSha256,
    [string]$RacSignerThumbprint
)

$ErrorActionPreference = "Stop"
$root = Resolve-Path (Join-Path $PSScriptRoot "..")
$installer = Join-Path $root "installer"
$dist = Join-Path $root "dist"

$RequireRac = -not $SkipRac
if ($RequireRac -and -not ($RacInstaller -or $RacInstallerUrl)) {
    $RacInstaller = "BUILD"
}

$racPayload = $null
$racService = $null
if ($RacInstaller -eq "BUILD") {
    Write-Host "Building unsigned Retrora Anti-Cheat"
} elseif ($RacInstaller -or $RacInstallerUrl -or $RacSha256 -or $RacSignerThumbprint) {
    if ([bool]$RacInstaller -eq [bool]$RacInstallerUrl -or $RacSha256 -notmatch '^[0-9a-fA-F]{64}$') {
        throw "RAC packaging needs one installer path or URL and its approved SHA-256."
    }
    if ($RacSignerThumbprint -and $RacSignerThumbprint -notmatch '^[0-9a-fA-F]{40}$') {
        throw "RAC signer thumbprint must be 40 hex characters when a certificate is used."
    }
    if ($RacInstallerUrl) {
        $racHosts = @('rac.retrora.org', 'rac.retrora.lol', 'retrora.org', 'retrora.lol')
        if (!$RacInstallerUrl.IsAbsoluteUri -or $RacInstallerUrl.Scheme -ne 'https' -or
            !$RacInstallerUrl.IsDefaultPort -or $RacInstallerUrl.UserInfo -or
            $RacInstallerUrl.DnsSafeHost -notin $racHosts) {
            throw "RAC downloads must use an approved Retrora HTTPS host."
        }
        $racCache = Join-Path $root "target/rac-downloads"
        New-Item -ItemType Directory -Path $racCache -Force | Out-Null
        $racPayload = Join-Path $racCache ("RAC-" + [guid]::NewGuid().ToString("N") + ".exe")
        try {
            Invoke-WebRequest -Uri $RacInstallerUrl -MaximumRedirection 0 -TimeoutSec 120 -OutFile $racPayload
        }
        catch {
            if (Test-Path -LiteralPath $racPayload) { Remove-Item -LiteralPath $racPayload }
            throw
        }
    } else {
        $racPayload = (Get-Item -LiteralPath $RacInstaller -ErrorAction Stop).FullName
    }
    if ((Get-FileHash -LiteralPath $racPayload -Algorithm SHA256).Hash -ne $RacSha256) {
        if ($RacInstallerUrl) { Remove-Item -LiteralPath $racPayload }
        throw "RAC installer SHA-256 does not match the approved release."
    }
    if ($RacSignerThumbprint) {
        $signature = Get-AuthenticodeSignature -LiteralPath $racPayload
        if ($signature.Status -ne 'Valid' -or $signature.SignerCertificate.Thumbprint -ne $RacSignerThumbprint) {
            if ($RacInstallerUrl) { Remove-Item -LiteralPath $racPayload }
            throw "RAC installer does not have the approved Authenticode signature."
        }
    }
}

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
        Write-Host "Building the launcher, game server, and in-game helper (release)"
        Invoke-Cargo @("build", "--release", "-p", "retrora", "--bin", "retrora")
        Invoke-Cargo @("build", "--release", "-p", "retrora-server", "--bin", "retrora-server")
        Invoke-Cargo @("build", "--release", "-p", "retrora-helper")
        Invoke-Cargo @("build", "--release", "-p", "retrora-rac")
    }

    # Retrora: Season 1 (Rust), `native181/` (its own workspace). Built on E: when there is one: its engine is large and C: is short of space.
    $nativeTarget = if ($env:RETRORA_NATIVE_TARGET) { $env:RETRORA_NATIVE_TARGET } elseif (Test-Path "E:\") { "E:\Retrora\cargo\native181" } else { Join-Path $root "native181\target" }
    if (-not $SkipLauncherBuild) {
        Write-Host "Building Season 1 (Rust) (release)"
        $savedTarget = $env:CARGO_TARGET_DIR
        try {
            $env:CARGO_TARGET_DIR = $nativeTarget
            Invoke-Cargo @("build", "--release", "--manifest-path", (Join-Path $root "native181\Cargo.toml"))
        }
        finally {
            if ($null -eq $savedTarget) { Remove-Item Env:CARGO_TARGET_DIR -ErrorAction SilentlyContinue } else { $env:CARGO_TARGET_DIR = $savedTarget }
        }
    }

    if ($RacInstaller -eq "BUILD" -and $SkipLauncherBuild) {
        Invoke-Cargo @("build", "--release", "-p", "retrora-rac")
    }

    # Through cmd, with cargo's warnings dropped: under "Stop" a warning on stderr (a member's [profile] section) ended the script.
    $metadata = (& cmd /c "cargo metadata --format-version 1 --no-deps 2>nul") | ConvertFrom-Json
    $release = Join-Path $metadata.target_directory "release"

    $launcher = Join-Path $release "retrora.exe"
    $setupName = "RetroraSetup.exe"
    if ($NoRemoteUpdates -or $NoHelperUpdates) {
        $features = @()
        $variant = "manual-update"
        # Named for its version (the owner, 2026-11-01: "the manual setup should be called retrorasetup-{version number}.exe"):
        # it never updates, so the version is what tells two of them apart. Set once the version is read, below.
        $setupName = "RetroraSetup-VERSION.exe"
        if (-not $NoRemoteUpdates) {
            $features = @("remote-updates")
            $variant = "fixed-helper"
            $setupName = "RetroraSetup-FixedHelper.exe"
        }
        $variantTarget = "$($metadata.target_directory)-$variant"
        Write-Host "Building the launcher without $(if ($NoRemoteUpdates) { 'remote updates' } else { 'helper updates' }) (release, $variantTarget)"
        $savedTarget = $env:CARGO_TARGET_DIR
        try {
            $env:CARGO_TARGET_DIR = $variantTarget
            $cargoArgs = @("build", "--release", "-p", "retrora", "--bin", "retrora", "--no-default-features")
            if ($features.Count -gt 0) { $cargoArgs += @("--features", ($features -join ",")) }
            Invoke-Cargo $cargoArgs
        }
        finally {
            if ($null -eq $savedTarget) { Remove-Item Env:CARGO_TARGET_DIR -ErrorAction SilentlyContinue } else { $env:CARGO_TARGET_DIR = $savedTarget }
        }
        $launcher = Join-Path $variantTarget "release\retrora.exe"
    }

    $payloadSources = [ordered]@{
        "Retrora.exe"        = $launcher
        "retrora-helper.dll" = Join-Path $release "xinput1_3.dll"
        "retrora-server.exe" = Join-Path $release "retrora-server.exe"
        # Retrora's own 7-Zip: unpacks RAR 7 archives (the 1.8.1 RARs), which a player's older 7-Zip cannot.
        "7z.exe"             = Join-Path $root "assets/7zip/7z.exe"
        "7z.dll"             = Join-Path $root "assets/7zip/7z.dll"
        "7-Zip-License.txt"  = Join-Path $root "assets/7zip/7-Zip-License.txt"
        # Season 1 (Rust): the launcher offers it for an installed 1.8.1 ("Play Season 1 (Rust)"); it reads the island's
        # heights from beside itself and everything else from that build's paks.
        "Retrora181.exe"     = Join-Path $nativeTarget "release\Retrora181.exe"
        "heights-1.8.1.bin"  = Join-Path $root "data\heights-1.8.1.bin"
    }

    if ($RacInstaller -eq "BUILD") {
        $racService = Join-Path $release "RetroraAntiCheat.exe"
        $racPayload = Join-Path $release "RetroraAntiCheatSetup.exe"
        $RacSha256 = (Get-FileHash -LiteralPath $racPayload -Algorithm SHA256).Hash
    }
    if ($racPayload) {
        $payloadSources["RetroraAntiCheatSetup.exe"] = $racPayload
        if (-not $racService) {
            $beside = Join-Path (Split-Path -Parent $racPayload) "RetroraAntiCheat.exe"
            if (Test-Path -LiteralPath $beside) { $racService = $beside }
        }
        if (-not $racService) {
            throw "RetroraAntiCheat.exe is missing beside RetroraAntiCheatSetup.exe."
        }
        $payloadSources["RetroraAntiCheat.exe"] = $racService
    }

    # The setup is built on E: when there is one, as the releases are: C: is short of space (it filled up on 2026-10-31).
    $installerTarget = if ($env:RETRORA_INSTALLER_TARGET) { $env:RETRORA_INSTALLER_TARGET } elseif (Test-Path "E:\") { "E:\Retrora\cargo\installer" } else { Join-Path $installer "target" }
    $staging = Join-Path $installerTarget "payload"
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
        if (($name -like "*.exe" -or $name -like "*.dll") -and ($magic[0] -ne 0x4D -or $magic[1] -ne 0x5A)) {
            throw "$source is not a Windows executable."
        }
        Copy-Item $source (Join-Path $staging $name)
        if ($name -eq "RetroraAntiCheatSetup.exe" -and (Get-FileHash -LiteralPath (Join-Path $staging $name) -Algorithm SHA256).Hash -ne $RacSha256) {
            throw "RAC payload changed while staging."
        }
        Write-Host ("  {0,-20} {1,12:N0} bytes  from {2}" -f $name, (Get-Item $source).Length, $source)
    }

    $packageVersion = (Select-String -Path (Join-Path $root "Cargo.toml") -Pattern '^version\s*=\s*"([^"]+)"' | Select-Object -First 1).Matches[0].Groups[1].Value
    if ([string]::IsNullOrWhiteSpace($packageVersion)) {
        throw "Cargo.toml has no package version."
    }
    $version = $packageVersion

    $setupName = $setupName.Replace("VERSION", $version)
    Write-Host "Building $setupName $version"
    $saved = @{
        CARGO_TARGET_DIR        = $env:CARGO_TARGET_DIR
        RETRORA_PAYLOAD_DIR     = $env:RETRORA_PAYLOAD_DIR
        RETRORA_PAYLOAD_VERSION = $env:RETRORA_PAYLOAD_VERSION
        RETRORA_SETUP_KIND      = $env:RETRORA_SETUP_KIND
    }
    try {
        $env:CARGO_TARGET_DIR = $installerTarget
        $env:RETRORA_PAYLOAD_DIR = $staging
        $env:RETRORA_PAYLOAD_VERSION = $version
        # The setup says which kind it is (installer/src/ui.rs welcome page).
        $env:RETRORA_SETUP_KIND = if ($NoRemoteUpdates) { "manual" } else { "remote" }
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
    $output = Join-Path $dist $setupName
    Copy-Item (Join-Path $installerTarget "release\retrora-setup.exe") $output -Force
    $namedSetup = $output
    if ($setupName -eq "RetroraSetup.exe") {
        $namedSetup = Join-Path $dist "Retrora-Setup-$version.exe"
        Copy-Item $output $namedSetup -Force
    }

    $portableName = "Retrora-Portable-$version"
    if ($NoRemoteUpdates) {
        $portableName = "Retrora-Portable-ManualUpdate-$version"
    }
    elseif ($NoHelperUpdates) {
        $portableName = "Retrora-Portable-FixedHelper-$version"
    }
    $portableRoot = Join-Path $dist $portableName
    if (Test-Path -LiteralPath $portableRoot) {
        Remove-Item -LiteralPath $portableRoot -Recurse -Force
    }
    New-Item -ItemType Directory -Path $portableRoot | Out-Null
    Copy-Item -Path (Join-Path $staging "*") -Destination $portableRoot -Force
    # Manual Update shares %APPDATA%\Retrora\library.json and offline-account.json with Auto Updates;
    # only the dedicated portable build writes the retrora-portable isolation marker.
    if (-not $NoRemoteUpdates) {
        New-Item -ItemType File -Path (Join-Path $portableRoot "retrora-portable") -Force | Out-Null
    }
    Copy-Item -LiteralPath (Join-Path $installer "msi-payload\README.txt") -Destination (Join-Path $portableRoot "README.txt") -Force
    $zip = Join-Path $dist "$portableName.zip"
    if (Test-Path -LiteralPath $zip) {
        Remove-Item -LiteralPath $zip -Force
    }
    Compress-Archive -Path $portableRoot -DestinationPath $zip -CompressionLevel Optimal
    Remove-Item $staging -Recurse -Force

    foreach ($written in @($output, $namedSetup, $portableRoot, $zip)) {
        $item = Get-Item -LiteralPath $written
        if ($item.PSIsContainer) {
            $bytes = (Get-ChildItem -LiteralPath $item.FullName -Recurse -File | Measure-Object -Property Length -Sum).Sum
            Write-Host ("Wrote {0} ({1:N0} bytes)" -f $item.FullName, $bytes)
        }
        else {
            $hash = (Get-FileHash -LiteralPath $item.FullName -Algorithm SHA256).Hash
            Write-Host ("Wrote {0} ({1:N0} bytes, SHA256 {2})" -f $item.FullName, $item.Length, $hash)
        }
    }
}
finally {
    Pop-Location
    if ($RacInstallerUrl -and $racPayload -and (Test-Path -LiteralPath $racPayload)) {
        Remove-Item -LiteralPath $racPayload
    }
}
