param(
    [switch]$Upload,
    # Also publish the Linux launcher from dist\Retrora-linux-x86_64.tar.gz. Only right after tools\build-linux.ps1 built that
    # archive from this same source: an older archive would roll every Linux launcher back to it.
    [switch]$Linux,
    # Publish only the Linux list (with -Upload implied), leaving the Windows lists as they are: for a version already published
    # on Windows whose Linux build came later.
    [switch]$LinuxOnly,
    # Also publish the macOS launcher from dist\macos\update (tools\build-macos.ps1 saves the signed app's files there), in
    # latest-macos.json. Refused unless that build is this same version.
    [switch]$Mac,
    # Publish only the macOS list (with -Upload implied), like -LinuxOnly.
    [switch]$MacOnly,
    # Allow republishing the same Cargo.toml version (e.g. while staying on 1.0.0 before release)
    # using a unique timestamped subfolder so Cloudflare never serves cached stale .exe/.dll bytes.
    [switch]$AllowSameVersion
)
if ($LinuxOnly) { $Linux = [switch]$true; $Upload = [switch]$true }
if ($MacOnly) { $Mac = [switch]$true; $Upload = [switch]$true }
# Only the extra platforms' lists: the Windows lists stay as they are.
$extraOnly = $LinuxOnly -or $MacOnly

# Publishes the launcher's self-update (src/update.rs): stages Retrora.exe, retrora-server.exe and
# retrora-helper.dll from target\release into dist\update\<version>\ and writes dist\update\latest.json
# with each file's size and SHA-256. With -Upload, copies both to the site
# (https://retrora.org/downloads/update/), the version folder first and latest.json last, so an
# installed launcher never reads a list whose files are not there yet.
#
# The files sit in a folder named for the version because Cloudflare caches .exe and .dll by URL: a new
# file under an old URL could be served stale for hours, and its hash would not match the list.
#
# Build first:
#   cargo build --release -p retrora --bin retrora
#   cargo build --release -p retrora-helper
#   cargo build --release --manifest-path server\Cargo.toml

$ErrorActionPreference = "Stop"
$root = Resolve-Path (Join-Path $PSScriptRoot "..")
# The release build: `CARGO_TARGET_DIR` when set (C: is short of space, so releases are built on E:), else the repository's target.
$release = if ($env:CARGO_TARGET_DIR) { Join-Path $env:CARGO_TARGET_DIR "release" } else { Join-Path $root "target\release" }
# The launcher's own version (Cargo.toml: the number the launcher and the setup show), not a date. Each published update
# needs a new one: bump `version` in Cargo.toml (1.0.0 -> 1.0.1 for fixes, 1.1.0 for features), build, then publish.
$version = (Select-String -Path (Join-Path $root "Cargo.toml") -Pattern '^version\s*=\s*"([^"]+)"' | Select-Object -First 1).Matches[0].Groups[1].Value
if (-not $version) { throw "Cargo.toml has no version." }
if ($Upload -and -not $extraOnly) {
    try { $live = (Invoke-WebRequest -UseBasicParsing "https://retrora.org/downloads/update/latest.json?v=$(Get-Random)").Content | ConvertFrom-Json } catch { $live = $null }
    if ($live -and $live.version -eq $version -and -not $AllowSameVersion) { throw "Retrora $version is already published. Bump version in Cargo.toml (or pass -AllowSameVersion to publish to a fresh cache-busted folder), build, and publish again." }
}
$stamp = if ($AllowSameVersion) { (Get-Date).ToUniversalTime().ToString("yyyyMMddHHmm") } else { "" }
$winFolder = if ($stamp) { "$version-$stamp" } else { $version }
$out = Join-Path $root "dist\update"
$stage = Join-Path $out $winFolder
$base = "https://retrora.org/downloads/update"
$vps = "root@169.58.174.96"
$remote = "/opt/retrora-server/site/downloads/update"

$sources = [ordered]@{
    "Retrora.exe"        = Join-Path $release "retrora.exe"
    "retrora-server.exe" = Join-Path $release "retrora-server.exe"
    "retrora-helper.dll" = Join-Path $release "xinput1_3.dll"
}

if (Test-Path $out) { Remove-Item $out -Recurse -Force }
New-Item -ItemType Directory -Path $stage -Force | Out-Null
$files = @()
foreach ($name in $sources.Keys) {
    $source = $sources[$name]
    if (-not (Test-Path $source -PathType Leaf)) { throw "$source is missing; build it first." }
    $magic = [System.IO.File]::ReadAllBytes($source)[0..1]
    if ($magic[0] -ne 0x4D -or $magic[1] -ne 0x5A) { throw "$source is not a Windows executable." }
    $target = Join-Path $stage $name
    Copy-Item $source $target
    $files += [ordered]@{
        name   = $name
        url    = "$base/$winFolder/$name"
        sha256 = (Get-FileHash $target -Algorithm SHA256).Hash.ToLowerInvariant()
        size   = (Get-Item $target).Length
    }
    Write-Host ("  {0,-20} {1,12:N0} bytes" -f $name, (Get-Item $target).Length)
}
$manifest = [ordered]@{ version = $version; files = $files } | ConvertTo-Json -Depth 4
[System.IO.File]::WriteAllText((Join-Path $out "latest.json"), $manifest, (New-Object System.Text.UTF8Encoding $false))
Write-Host "Staged Retrora $version in $out"

# Retrora's own 7-Zip, in a list of its own (tools.json, src/update.rs TOOL_FILES): a launcher before 1.0.1 refuses a whole
# latest.json that names a file it does not know, so these must not go in latest.json.
$sevenZip = Join-Path $root "assets\7zip"
$toolsVersion = "7zip-" + (Get-Item (Join-Path $sevenZip "7z.exe")).VersionInfo.ProductVersion.Trim()
$toolsStage = Join-Path $out "tools\$toolsVersion"
New-Item -ItemType Directory -Path $toolsStage -Force | Out-Null
$toolFiles = @()
foreach ($name in @("7z.exe", "7z.dll", "7-Zip-License.txt")) {
    $target = Join-Path $toolsStage $name
    Copy-Item (Join-Path $sevenZip $name) $target
    $toolFiles += [ordered]@{
        name   = $name
        url    = "$base/tools/$toolsVersion/$name"
        sha256 = (Get-FileHash $target -Algorithm SHA256).Hash.ToLowerInvariant()
        size   = (Get-Item $target).Length
    }
}
$toolsManifest = [ordered]@{ version = $toolsVersion; files = $toolFiles } | ConvertTo-Json -Depth 4
[System.IO.File]::WriteAllText((Join-Path $out "tools.json"), $toolsManifest, (New-Object System.Text.UTF8Encoding $false))
Write-Host "Staged $toolsVersion"
# Season 1 (Rust) (native181/, src/update.rs NATIVE_FILES), in a list of its own like the tools. Built by tools\build-installer.ps1
# (or: cargo build --release --manifest-path native181\Cargo.toml with CARGO_TARGET_DIR=E:\Retrora\cargo\native181).
$nativeTarget = if ($env:RETRORA_NATIVE_TARGET) { $env:RETRORA_NATIVE_TARGET } elseif (Test-Path "E:\") { "E:\Retrora\cargo\native181" } else { Join-Path $root "native181\target" }
$lobbyTarget = if ($env:RETRORA_LOBBY_TARGET) { $env:RETRORA_LOBBY_TARGET } elseif (Test-Path "E:\Retrora\cargo\fortnite-rust\release\fortnite-lobby.exe") { "E:\Retrora\cargo\fortnite-rust\release\fortnite-lobby.exe" } else { Join-Path $root "fortnite-rust\target\release\fortnite-lobby.exe" }
$nativeSources = [ordered]@{
    "Retrora181.exe" = Join-Path $nativeTarget "release\Retrora181.exe"
    "heights-1.8.1.bin" = Join-Path $root "data\heights-1.8.1.bin"
}
if (Test-Path $lobbyTarget -PathType Leaf) {
    $nativeSources["fortnite-lobby.exe"] = $lobbyTarget
}
$nativeStage = $null
if (Test-Path $nativeSources["Retrora181.exe"] -PathType Leaf) {
    $nativeVersion = "native-$version"
    $nativeStage = Join-Path $out "native\$nativeVersion"
    New-Item -ItemType Directory -Path $nativeStage -Force | Out-Null
    $nativeFiles = @()
    foreach ($name in $nativeSources.Keys) {
        $target = Join-Path $nativeStage $name
        Copy-Item $nativeSources[$name] $target
        $nativeFiles += [ordered]@{
            name   = $name
            url    = "$base/native/$nativeVersion/$name"
            sha256 = (Get-FileHash $target -Algorithm SHA256).Hash.ToLowerInvariant()
            size   = (Get-Item $target).Length
        }
    }
    $nativeManifest = [ordered]@{ version = $nativeVersion; files = $nativeFiles } | ConvertTo-Json -Depth 4
    [System.IO.File]::WriteAllText((Join-Path $out "native.json"), $nativeManifest, (New-Object System.Text.UTF8Encoding $false))
    Write-Host "Staged $nativeVersion"
} else {
    Write-Host "Season 1 (Rust) is not built ($($nativeSources['Retrora181.exe'])); native.json is left as it is."
}
# The Linux launcher (also the Steam Deck's), from the archive tools\build-linux.ps1 made, in latest-linux.json (src/update.rs
# LINUX_FILES: one file, `retrora`). Only with -Linux; otherwise the Linux list is left as it is.
$linuxArchive = Join-Path $root "dist\Retrora-linux-x86_64.tar.gz"
$linuxStage = $null
if ($Linux -and -not (Test-Path $linuxArchive -PathType Leaf)) { throw "-Linux: $linuxArchive is missing; run tools\build-linux.ps1 first." }
if ($Linux) {
    $linuxVersion = if ($stamp) { "linux-$version-$stamp" } else { "linux-$version" }
    $linuxManifestVersion = "linux-$version"
    $linuxStage = Join-Path $out "linux\$linuxVersion"
    $unpack = Join-Path $out "linux-unpack"
    New-Item -ItemType Directory -Path $linuxStage, $unpack -Force | Out-Null
    tar.exe -xzf $linuxArchive -C $unpack
    if ($LASTEXITCODE -ne 0) { throw "couldn't unpack $linuxArchive" }
    $linuxBinary = Join-Path $unpack "Retrora-linux-x86_64\retrora"
    $elf = [System.IO.File]::ReadAllBytes($linuxBinary)[0..3]
    if ($elf[0] -ne 0x7F -or $elf[1] -ne 0x45 -or $elf[2] -ne 0x4C -or $elf[3] -ne 0x46) { throw "$linuxBinary is not a Linux program." }
    Copy-Item $linuxBinary (Join-Path $linuxStage "retrora")
    # The local server, in a list of its own (src/update.rs LINUX_SERVER_URL): older Linux launchers refuse a latest-linux.json
    # that names it. An archive from before 2026-11-06 has no server, and then that list is left as it is.
    $linuxServer = Join-Path $unpack "Retrora-linux-x86_64\retrora-server"
    $withServer = Test-Path $linuxServer -PathType Leaf
    if ($withServer) { Copy-Item $linuxServer (Join-Path $linuxStage "retrora-server") }
    # Helper DLL for Proton / Wine (src/update.rs LINUX_HELPER_URL), separate list so older launchers keep updating.
    $linuxHelper = Join-Path $unpack "Retrora-linux-x86_64\retrora-helper.dll"
    $withHelper = Test-Path $linuxHelper -PathType Leaf
    if ($withHelper) { Copy-Item $linuxHelper (Join-Path $linuxStage "retrora-helper.dll") }
    Remove-Item $unpack -Recurse -Force
    $target = Join-Path $linuxStage "retrora"
    $linuxManifest = [ordered]@{ version = $linuxManifestVersion; files = @([ordered]@{
        name   = "retrora"
        url    = "$base/linux/$linuxVersion/retrora"
        sha256 = (Get-FileHash $target -Algorithm SHA256).Hash.ToLowerInvariant()
        size   = (Get-Item $target).Length
    }) } | ConvertTo-Json -Depth 4
    [System.IO.File]::WriteAllText((Join-Path $out "latest-linux.json"), $linuxManifest, (New-Object System.Text.UTF8Encoding $false))
    if ($withServer) {
        $serverTarget = Join-Path $linuxStage "retrora-server"
        $serverManifest = [ordered]@{ version = $linuxManifestVersion; files = @([ordered]@{
            name   = "retrora-server"
            url    = "$base/linux/$linuxVersion/retrora-server"
            sha256 = (Get-FileHash $serverTarget -Algorithm SHA256).Hash.ToLowerInvariant()
            size   = (Get-Item $serverTarget).Length
        }) } | ConvertTo-Json -Depth 4
        [System.IO.File]::WriteAllText((Join-Path $out "latest-linux-server.json"), $serverManifest, (New-Object System.Text.UTF8Encoding $false))
    }
    if ($withHelper) {
        $helperTarget = Join-Path $linuxStage "retrora-helper.dll"
        $helperManifest = [ordered]@{ version = $linuxManifestVersion; files = @([ordered]@{
            name   = "retrora-helper.dll"
            url    = "$base/linux/$linuxVersion/retrora-helper.dll"
            sha256 = (Get-FileHash $helperTarget -Algorithm SHA256).Hash.ToLowerInvariant()
            size   = (Get-Item $helperTarget).Length
        }) } | ConvertTo-Json -Depth 4
        [System.IO.File]::WriteAllText((Join-Path $out "latest-linux-helper.json"), $helperManifest, (New-Object System.Text.UTF8Encoding $false))
    }
    Write-Host "Staged $linuxVersion"
} else {
    Write-Host "Linux not included (-Linux after tools\build-linux.ps1); latest-linux.json is left as it is."
}

# The macOS launcher, in latest-macos.json (src/update.rs MAC_FILES): every file of the app the macOS build signed, named relative to
# the program's folder (Contents/MacOS), so an update leaves the app exactly as that build sealed it. Only with -Mac.
$macSource = Join-Path $root "dist\macos\update"
$macStage = $null
$macNames = [ordered]@{ "retrora" = "retrora"; "retrora-server" = "retrora-server"; "Info.plist" = "../Info.plist"; "retrora.icns" = "../Resources/retrora.icns"; "CodeResources" = "../_CodeSignature/CodeResources" }
if ($Mac) {
    foreach ($file in @($macNames.Keys) + "version.txt") {
        if (-not (Test-Path (Join-Path $macSource $file) -PathType Leaf)) { throw "-Mac: $macSource\$file is missing; run tools\build-macos.ps1 first." }
    }
    $built = (Get-Content (Join-Path $macSource "version.txt") -Raw).Trim()
    if ($built -ne $version) { throw "-Mac: the macOS build in $macSource is $built, not $version; run tools\build-macos.ps1 first." }
    $fat = [System.IO.File]::ReadAllBytes((Join-Path $macSource "retrora"))[0..3]
    if ($fat[0] -ne 0xCA -or $fat[1] -ne 0xFE -or $fat[2] -ne 0xBA -or $fat[3] -ne 0xBE) { throw "-Mac: $macSource\retrora is not a universal macOS program." }
    $macVersion = "macos-$version"
    $macStage = Join-Path $out "macos\$macVersion"
    New-Item -ItemType Directory -Path $macStage -Force | Out-Null
    $macFiles = @()
    foreach ($file in $macNames.Keys) {
        $target = Join-Path $macStage $file
        Copy-Item (Join-Path $macSource $file) $target
        $macFiles += [ordered]@{
            name   = $macNames[$file]
            url    = "$base/macos/$macVersion/$file"
            sha256 = (Get-FileHash $target -Algorithm SHA256).Hash.ToLowerInvariant()
            size   = (Get-Item $target).Length
        }
    }
    $macManifest = [ordered]@{ version = $macVersion; files = $macFiles } | ConvertTo-Json -Depth 4
    [System.IO.File]::WriteAllText((Join-Path $out "latest-macos.json"), $macManifest, (New-Object System.Text.UTF8Encoding $false))
    Write-Host "Staged $macVersion"
} else {
    Write-Host "macOS not included (-Mac after tools\build-macos.ps1); latest-macos.json is left as it is."
}

if ($Upload -and -not $extraOnly) {
    # OpenSSH scp treats `{...}` in local paths as brace expansion. Repos named like
    # `Navuryx {name}` therefore fail mid-upload unless we scp from a brace-free copy.
    $uploadRoot = $out
    if ("$out" -match '[{}]') {
        $uploadRoot = Join-Path $env:TEMP ("retrora-pub-" + $version)
        if (Test-Path $uploadRoot) { Remove-Item $uploadRoot -Recurse -Force }
        New-Item -ItemType Directory -Path $uploadRoot -Force | Out-Null
        Copy-Item -Recurse (Join-Path $out "*") $uploadRoot
        Write-Host "Upload copy: $uploadRoot (repo path has braces; scp cannot use it)"
    }
    $uploadStage = Join-Path $uploadRoot $winFolder
    $uploadTools = Join-Path $uploadRoot "tools\$toolsVersion"
    ssh -o BatchMode=yes $vps "mkdir -p $remote/$winFolder"
    if ($LASTEXITCODE -ne 0) { throw "ssh failed" }
    scp -o BatchMode=yes (Get-ChildItem $uploadStage -File | ForEach-Object FullName) "${vps}:$remote/$winFolder/"
    if ($LASTEXITCODE -ne 0) { throw "scp of the files failed" }
    scp -o BatchMode=yes (Join-Path $uploadRoot "latest.json") "${vps}:$remote/latest.json.new"
    if ($LASTEXITCODE -ne 0) { throw "scp of latest.json failed" }
    ssh -o BatchMode=yes $vps "mkdir -p $remote/tools/$toolsVersion"
    scp -o BatchMode=yes (Get-ChildItem $uploadTools -File | ForEach-Object FullName) "${vps}:$remote/tools/$toolsVersion/"
    if ($LASTEXITCODE -ne 0) { throw "scp of the tools failed" }
    scp -o BatchMode=yes (Join-Path $uploadRoot "tools.json") "${vps}:$remote/tools.json"
    if ($LASTEXITCODE -ne 0) { throw "scp of tools.json failed" }
    if ($nativeStage) {
        $uploadNative = Join-Path $uploadRoot "native\$nativeVersion"
        ssh -o BatchMode=yes $vps "mkdir -p $remote/native/$nativeVersion"
        scp -o BatchMode=yes (Get-ChildItem $uploadNative -File | ForEach-Object FullName) "${vps}:$remote/native/$nativeVersion/"
        if ($LASTEXITCODE -ne 0) { throw "scp of Season 1 (Rust) failed" }
        scp -o BatchMode=yes (Join-Path $uploadRoot "native.json") "${vps}:$remote/native.json"
        if ($LASTEXITCODE -ne 0) { throw "scp of native.json failed" }
    }
    ssh -o BatchMode=yes $vps "mv $remote/latest.json.new $remote/latest.json && chmod -R a+rX $remote && ls -t $remote | tail -n +6 | grep -v -x -E 'latest.json|tools.json|tools|native.json|native|latest-linux.json|latest-linux-server.json|latest-linux-helper.json|linux|latest-macos.json|macos' | sed 's|^|$remote/|' | xargs -r rm -rf"
    if ($LASTEXITCODE -ne 0) { throw "publishing latest.json failed" }
    if ($uploadRoot -ne $out -and (Test-Path $uploadRoot)) { Remove-Item $uploadRoot -Recurse -Force }
    Write-Host "Published: $base/latest.json"
}
# The Linux list: its file first, the list last, readable by the site.
if ($Upload -and $linuxStage) {
    $linuxUploadRoot = $out
    if ("$out" -match '[{}]') {
        $linuxUploadRoot = Join-Path $env:TEMP ("retrora-pub-linux-" + $linuxVersion)
        if (Test-Path $linuxUploadRoot) { Remove-Item $linuxUploadRoot -Recurse -Force }
        New-Item -ItemType Directory -Path $linuxUploadRoot -Force | Out-Null
        Copy-Item -Recurse (Join-Path $out "linux") $linuxUploadRoot
        Get-ChildItem $out -Filter "latest-linux*.json" | ForEach-Object { Copy-Item $_.FullName $linuxUploadRoot }
    }
    $linuxUploadStage = Join-Path $linuxUploadRoot "linux\$linuxVersion"
    ssh -o BatchMode=yes $vps "mkdir -p $remote/linux/$linuxVersion"
    scp -o BatchMode=yes (Get-ChildItem $linuxUploadStage -File | ForEach-Object FullName) "${vps}:$remote/linux/$linuxVersion/"
    if ($LASTEXITCODE -ne 0) { throw "scp of the Linux launcher failed" }
    scp -o BatchMode=yes (Join-Path $linuxUploadRoot "latest-linux.json") "${vps}:$remote/latest-linux.json"
    if ($LASTEXITCODE -ne 0) { throw "scp of latest-linux.json failed" }
    if ($withServer) {
        scp -o BatchMode=yes (Join-Path $linuxUploadRoot "latest-linux-server.json") "${vps}:$remote/latest-linux-server.json"
        if ($LASTEXITCODE -ne 0) { throw "scp of latest-linux-server.json failed" }
    }
    if ($withHelper) {
        scp -o BatchMode=yes (Join-Path $linuxUploadRoot "latest-linux-helper.json") "${vps}:$remote/latest-linux-helper.json"
        if ($LASTEXITCODE -ne 0) { throw "scp of latest-linux-helper.json failed" }
    }
    ssh -o BatchMode=yes $vps "chmod -R a+rX $remote/linux $remote/latest-linux*.json"
    if ($linuxUploadRoot -ne $out -and (Test-Path $linuxUploadRoot)) { Remove-Item $linuxUploadRoot -Recurse -Force }
    Write-Host "Published: $base/latest-linux.json"
}
# The macOS list: the app's files first, the list last.
if ($Upload -and $macStage) {
    ssh -o BatchMode=yes $vps "mkdir -p $remote/macos/$macVersion"
    scp -o BatchMode=yes (Get-ChildItem $macStage -File | ForEach-Object FullName) "${vps}:$remote/macos/$macVersion/"
    if ($LASTEXITCODE -ne 0) { throw "scp of the macOS app's files failed" }
    scp -o BatchMode=yes (Join-Path $out "latest-macos.json") "${vps}:$remote/latest-macos.json"
    if ($LASTEXITCODE -ne 0) { throw "scp of latest-macos.json failed" }
    ssh -o BatchMode=yes $vps "chmod -R a+rX $remote/macos $remote/latest-macos.json"
    Write-Host "Published: $base/latest-macos.json"
}
