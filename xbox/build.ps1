param(
    [string]$Version = "1.0.0.0",
    # The two kinds of Retrora (as on Windows, Cargo.toml [features]; the owner picks one before December). A normal build checks
    # retrora.org/downloads/xbox/latest.json at start and offers Update Retrora when a newer package is published (out\latest.json,
    # written below, is that file). -NoRemoteUpdates builds "Retrora Manual Update", without the check: it stays the version that was installed.
    [switch]$NoRemoteUpdates
)

$ErrorActionPreference = "Stop"

$here = $PSScriptRoot
$project = Join-Path $here "RetroraXbox"
$deps = Join-Path $here ".deps"
$work = Join-Path $here ".build"
$out = Join-Path $here "out"
$sdkVersion = "10.0.26100.0"
$kit = Join-Path ${env:ProgramFiles(x86)} "Windows Kits\10\bin\$sdkVersion\x64"
$publisher = "CN=Retrora"
$muxVersion = "2.8.7"
# Only for generating headers: Microsoft.UI.Xaml's metadata refers to WebView2's types. Nothing of
# WebView2 is packaged or used.
$webviewVersion = "1.0.2849.39"
$engine = Join-Path $here "engine"
$vclibsBase = "https://download.visualstudio.microsoft.com/download/pr/d2fa077f-a814-4fb2-b903-1fca7658d17e"
$vclibsMsi = "$vclibsBase/d81ef513210221880a89aa1fcec12715b008a2df99ea59bd8403b49e8c1304a1/VC_CRT.Appx.msi"
$vclibsCab = "$vclibsBase/dd4dbe036d235dd902ef41f2cb3ec7ce7ab1ebf93e6cc26fb6d7283301188e5a/cab1.cab"

function Invoke-Tool {
    param([string]$Path, [string[]]$Arguments)
    # Windows PowerShell 5.1 turns a native tool's stderr (cargo prints "Compiling" there) into a terminating error under
    # "Stop", so only the exit code decides success here.
    $ErrorActionPreference = "Continue"
    & $Path @Arguments 2>&1 | ForEach-Object { "$_" }
    if ($LASTEXITCODE -ne 0) { throw "$(Split-Path $Path -Leaf) failed with exit code $LASTEXITCODE" }
}

function Remove-BuildDirectory {
    param([string]$Path)
    $resolved = [System.IO.Path]::GetFullPath($Path)
    $allowed = @($work, $deps, $out) | ForEach-Object { [System.IO.Path]::GetFullPath($_) }
    $inside = $allowed | Where-Object { $resolved -eq $_ -or $resolved.StartsWith($_ + [System.IO.Path]::DirectorySeparatorChar, [System.StringComparison]::OrdinalIgnoreCase) }
    if (-not $inside) { throw "Build cleanup path is outside the Xbox build directories: $resolved" }
    Remove-Item -LiteralPath $resolved -Recurse -Force
}

function Get-NuGetPackage {
    param([string]$Id, [string]$PackageVersion, [string]$Target)
    if (Test-Path $Target) { return }
    $name = $Id.ToLowerInvariant()
    $zip = "$Target.zip"
    Invoke-Tool curl.exe @("-sSfL", "-o", $zip, "https://api.nuget.org/v3-flatcontainer/$name/$PackageVersion/$name.$PackageVersion.nupkg")
    Expand-Archive $zip $Target -Force
    Remove-Item $zip
}

function Get-VCLibs {
    $target = Join-Path $deps "Microsoft.VCLibs.x64.14.00.appx"
    if (Test-Path $target) { return $target }
    $temp = Join-Path $deps "vclibs-msi"
    New-Item -ItemType Directory -Force $temp | Out-Null
    Invoke-Tool curl.exe @("-sSfL", "-o", (Join-Path $temp "VC_CRT.Appx.msi"), $vclibsMsi)
    Invoke-Tool curl.exe @("-sSfL", "-o", (Join-Path $temp "cab1.cab"), $vclibsCab)
    $extract = Join-Path $temp "x"
    $process = Start-Process msiexec.exe -ArgumentList "/a `"$temp\VC_CRT.Appx.msi`" /qn TARGETDIR=`"$extract`"" -Wait -PassThru
    if ($process.ExitCode -ne 0) { throw "Extracting the VCLibs package failed with exit code $($process.ExitCode)" }
    $appx = Get-ChildItem $extract -Recurse -Filter "Microsoft.VCLibs.x64.14.00.appx" | Where-Object { $_.FullName -match "\\Retail\\" } | Select-Object -First 1
    if (-not $appx) { throw "Microsoft.VCLibs.x64.14.00.appx was not found in the VCLibs extension SDK" }
    Copy-Item $appx.FullName $target
    Remove-BuildDirectory $temp
    $target
}

function Import-BuildEnvironment {
    $vswhere = Join-Path ${env:ProgramFiles(x86)} "Microsoft Visual Studio\Installer\vswhere.exe"
    $vs = & $vswhere -latest -products * -requires Microsoft.VisualStudio.Component.VC.Tools.x86.x64 -property installationPath
    if (-not $vs) { throw "Visual Studio or Build Tools with the x64 C++ compiler is required" }
    $vcvars = Join-Path $vs "VC\Auxiliary\Build\vcvarsall.bat"
    # vcvarsall runs vswhere.exe by bare name, so its folder goes on PATH; its stderr goes to nul so Windows PowerShell 5.1
    # does not stop on a warning.
    $env:PATH = "$(Split-Path $vswhere);$env:PATH"
    $lines = cmd /c "`"$vcvars`" x64 store $sdkVersion >nul 2>nul && set"
    if ($LASTEXITCODE -ne 0) { throw "vcvarsall.bat x64 store $sdkVersion failed" }
    foreach ($line in $lines) {
        if ($line -match "^([^=]+)=(.*)$") { Set-Item "env:$($Matches[1])" $Matches[2] }
    }
}

function Get-SigningCertificate {
    $codeSigning = "1.3.6.1.5.5.7.3.3"
    $cert = Get-ChildItem Cert:\CurrentUser\My |
        Where-Object { $_.Subject -eq $publisher -and $_.HasPrivateKey -and $_.NotAfter -gt (Get-Date) -and ($_.EnhancedKeyUsageList.ObjectId -contains $codeSigning) } |
        Sort-Object NotAfter -Descending | Select-Object -First 1
    if ($cert) { return $cert }
    New-SelfSignedCertificate -Type Custom -Subject $publisher -FriendlyName "Retrora Xbox package signing" `
        -KeyUsage DigitalSignature -CertStoreLocation Cert:\CurrentUser\My -NotAfter (Get-Date).AddYears(5) `
        -TextExtension @("2.5.29.37={text}$codeSigning", "2.5.29.19={text}")
}

function Invoke-Sign {
    param($Cert, [string]$File)
    Invoke-Tool (Join-Path $kit "signtool.exe") @("sign", "/q", "/fd", "SHA256", "/sha1", $Cert.Thumbprint, "/s", "My", $File)
}

if ($Version -notmatch "^\d+\.\d+\.\d+\.0$") { throw "Version must look like 1.2.3.0 (the last part must be 0 for Store-style packages)" }
# The version on retrora.org/downloads/xbox today. Windows only installs a package newer than the one already on the console, so a
# release built at or below this one silently fails to update anybody; the default 1.0.0.0 is for local test installs.
$published = [version]"1.3.18.0"
if ([version]$Version -le $published) {
    Write-Host "Note: $Version is not above the published $published. Fine for a test install; a release needs -Version 1.3.19.0 or later."
}

New-Item -ItemType Directory -Force $deps, $work, $out | Out-Null
Write-Host "Fetching dependencies"
Get-NuGetPackage "Microsoft.UI.Xaml" $muxVersion (Join-Path $deps "mux")
Get-NuGetPackage "Microsoft.Web.WebView2" $webviewVersion (Join-Path $deps "wv2")
$vclibs = Get-VCLibs
$muxAppx = Join-Path $deps "mux\tools\AppX\x64\Release\Microsoft.UI.Xaml.2.8.appx"
$muxWinmd = Join-Path $deps "mux\lib\uap10.0\Microsoft.UI.Xaml.winmd"
$webviewWinmd = Join-Path $deps "wv2\lib\Microsoft.Web.WebView2.Core.winmd"

$generated = Join-Path $work "winrt-$muxVersion"
if (-not (Test-Path (Join-Path $generated "winrt\Microsoft.UI.Xaml.Controls.h"))) {
    Write-Host "Generating C++/WinRT headers"
    Invoke-Tool (Join-Path $kit "cppwinrt.exe") @("-input", $sdkVersion, "-input", $muxWinmd, "-input", $webviewWinmd, "-output", $generated)
}

# Retrora's engine (xbox/engine): the webport's Rust engine, compiled for UWP. Needs the nightly
# toolchain with rust-src (`rustup toolchain install nightly --component rust-src`).
Write-Host "Building the engine"
Push-Location $engine
# On E: when there is one (C: filled up on 2026-10-31 and this build died writing `core`'s metadata).
$engineTarget = if (Test-Path "E:\") { "E:\Retrora\cargo\xbox-engine" } else { Join-Path $engine "target" }
$savedEngineTarget = $env:CARGO_TARGET_DIR
try {
    $env:CARGO_INCREMENTAL = "0"
    $env:CARGO_TARGET_DIR = $engineTarget
    Invoke-Tool cargo.exe @("+nightly", "build", "--release", "-Zbuild-std=std,panic_unwind", "--target", "x86_64-uwp-windows-msvc", "--lib")
} finally {
    if ($null -eq $savedEngineTarget) { Remove-Item Env:CARGO_TARGET_DIR -ErrorAction SilentlyContinue } else { $env:CARGO_TARGET_DIR = $savedEngineTarget }
    Pop-Location
}
$engineDll = Join-Path $engineTarget "x86_64-uwp-windows-msvc\release\retrora_engine.dll"

Write-Host "Compiling"
Import-BuildEnvironment
$objects = Join-Path $work "obj"
New-Item -ItemType Directory -Force $objects | Out-Null
$exe = Join-Path $objects "RetroraXbox.exe"
Push-Location $objects
try {
    Invoke-Tool cl.exe @("/nologo", "/c", "/std:c++20", "/EHsc", "/O2", "/MD", "/permissive-", "/bigobj", "/utf-8", "/W3",
        "/DWINAPI_FAMILY=WINAPI_FAMILY_APP", "/DNOMINMAX", "/DWIN32_LEAN_AND_MEAN", "/DUNICODE", "/D_UNICODE",
        $(if ($NoRemoteUpdates) { "/DRETRORA_NO_REMOTE_UPDATES" } else { "/DRETRORA_REMOTE_UPDATES" }),
        "/I$generated", (Join-Path $project "App.cpp"))
    Invoke-Tool link.exe @("/nologo", "/APPCONTAINER", "/SUBSYSTEM:WINDOWS", "/DYNAMICBASE", "/NXCOMPAT", "/OPT:REF", "/OPT:ICF",
        "/OUT:$exe", "App.obj", "WindowsApp.lib")
} finally {
    Pop-Location
}

Write-Host "Laying out the package"
$layout = Join-Path $work "layout"
if (Test-Path $layout) { Remove-BuildDirectory $layout }
New-Item -ItemType Directory -Force $layout | Out-Null
Copy-Item $exe, $engineDll, (Join-Path $project "xbox-builds.json") $layout
Copy-Item (Join-Path $project "Assets") $layout -Recurse
$audioSrc = Join-Path (Split-Path -Parent $PSScriptRoot) "webport\audio"
if (Test-Path -LiteralPath $audioSrc) {
    $audioDst = Join-Path $layout "Assets\Audio"
    New-Item -ItemType Directory -Force -Path $audioDst | Out-Null
    Copy-Item -Force (Join-Path $audioSrc "*.m4a") $audioDst
}
$manifest = Get-Content (Join-Path $project "Package.appxmanifest") -Raw
$manifest = $manifest -replace '(<Identity [^>]*Version=")[^"]+(")', "`${1}$Version`${2}"
if (-not $NoRemoteUpdates) {
    # Installing its own update (PackageManager.AddPackageAsync) needs packageManagement, a restricted capability that Developer
    # Mode honours for sideloaded apps. The app falls back to naming the package to install by hand if a console refuses.
    $manifest = $manifest -replace 'IgnorableNamespaces="uap"', 'xmlns:rescap="http://schemas.microsoft.com/appx/manifest/foundation/windows10/restrictedcapabilities" IgnorableNamespaces="uap rescap"'
    $manifest = $manifest -replace '(<Capability Name="internetClient" />)', "`${1}`r`n    <rescap:Capability Name=`"packageManagement`" />"
}
Set-Content (Join-Path $layout "AppxManifest.xml") $manifest -Encoding UTF8

$priConfig = Join-Path $work "priconfig.xml"
Invoke-Tool (Join-Path $kit "makepri.exe") @("createconfig", "/cf", $priConfig, "/dq", "en-US", "/o")
Invoke-Tool (Join-Path $kit "makepri.exe") @("new", "/pr", $layout, "/cf", $priConfig, "/mn", (Join-Path $layout "AppxManifest.xml"), "/of", (Join-Path $layout "resources.pri"), "/o")

Write-Host "Packing and signing"
$cert = Get-SigningCertificate
$bundleInput = Join-Path $work "bundle"
if (Test-Path $bundleInput) { Remove-BuildDirectory $bundleInput }
New-Item -ItemType Directory -Force $bundleInput | Out-Null
$package = Join-Path $bundleInput "Retrora-Xbox_${Version}_x64.msix"
Invoke-Tool (Join-Path $kit "makeappx.exe") @("pack", "/o", "/h", "SHA256", "/d", $layout, "/p", $package)
Invoke-Sign $cert $package

if (Test-Path $out) { Remove-BuildDirectory $out }
New-Item -ItemType Directory -Force (Join-Path $out "Dependencies\x64") | Out-Null
$singlePackage = Join-Path $out "Retrora-Xbox_${Version}_x64.msix"
Copy-Item $package $singlePackage
$bundle = Join-Path $out "Retrora-Xbox_${Version}_x64.msixbundle"
Invoke-Tool (Join-Path $kit "makeappx.exe") @("bundle", "/o", "/bv", $Version, "/d", $bundleInput, "/p", $bundle)
Invoke-Sign $cert $bundle

Export-Certificate -Cert $cert -FilePath (Join-Path $out "Retrora-Xbox.cer") -Type CERT | Out-Null
Copy-Item $vclibs, $muxAppx (Join-Path $out "Dependencies\x64")

if ($NoRemoteUpdates) {
    # The same package identity under a name that says what it is, so the two kinds are never mixed up in downloads/xbox.
    Rename-Item $singlePackage "Retrora-Xbox-ManualUpdate_${Version}_x64.msix"
    Rename-Item $bundle "Retrora-Xbox-ManualUpdate_${Version}_x64.msixbundle"
}
else {
    # What a normal build's update check reads, once these files are on the site (retrora.org/downloads/xbox/): upload the bundle
    # and the two dependency packages first, latest.json last, so an Xbox never reads a list whose files are not there yet.
    $site = "https://retrora.org/downloads/xbox"
    $latest = [ordered]@{
        version      = $Version
        url          = "$site/Retrora-Xbox_${Version}_x64.msixbundle"
        dependencies = @("$site/Microsoft.VCLibs.x64.14.00.appx", "$site/Microsoft.UI.Xaml.2.8.appx")
    } | ConvertTo-Json -Depth 3
    [System.IO.File]::WriteAllText((Join-Path $out "latest.json"), $latest, (New-Object System.Text.UTF8Encoding $false))
}

Get-ChildItem $out -Recurse -File | ForEach-Object {
    "{0,-70} {1,10}  {2}" -f $_.FullName.Substring($out.Length + 1), $_.Length, (Get-FileHash $_.FullName -Algorithm SHA256).Hash
}
