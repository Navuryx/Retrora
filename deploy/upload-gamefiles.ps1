param(
    [string]$Build = "1.8.1",
    [string]$Paks = "",
    [string]$Server = "root@169.58.174.96",
    [string]$RemoteRoot = "/opt/retrora-files",
    [string]$PublicUrl = "https://files.retrora.org",
    [switch]$Sha256,
    [switch]$Yes,
    [switch]$DryRun
)

$ErrorActionPreference = "Stop"
$repo = Split-Path -Parent $PSScriptRoot

if ($Build -notmatch '^[A-Za-z0-9._-]+$') { throw "Build name '$Build' may only use letters, digits, '.', '_' and '-'." }
if (-not $Paks) {
    $Paks = Join-Path $env:LOCALAPPDATA "Retrora\builds\Build $Build\Fortnite\Fortnite\FortniteGame\Content\Paks"
}
if (-not (Test-Path -LiteralPath $Paks -PathType Container)) {
    throw "No Paks folder at '$Paks'. Pass -Paks <...\FortniteGame\Content\Paks> for build $Build."
}
foreach ($tool in "cargo", "ssh", "scp") {
    if (-not (Get-Command $tool -ErrorAction SilentlyContinue)) { throw "'$tool' is not installed or not on PATH." }
}

$work = Join-Path $env:TEMP "retrora-upload-$Build"
New-Item -ItemType Directory -Force -Path $work | Out-Null
$manifestPath = Join-Path $work "manifest.json"

Write-Host "Writing the manifest for $Paks (no game file is copied)..."
$manifestArgs = @("run", "--release", "--quiet", "--manifest-path", (Join-Path $repo "webport\Cargo.toml"), "--example", "manifest", "--", $Paks, "--out", $manifestPath, "--build", $Build)
if ($Sha256) { $manifestArgs += "--sha256" }
& cargo @manifestArgs
if ($LASTEXITCODE -ne 0) { throw "The manifest could not be written (cargo exit $LASTEXITCODE)." }

$manifest = Get-Content -LiteralPath $manifestPath -Raw | ConvertFrom-Json
$total = ($manifest.files | Measure-Object -Property size -Sum).Sum
$heights = Join-Path $repo "data\heights-$Build.bin"
$remoteDir = "$RemoteRoot/$Build"

Write-Host ""
Write-Host "Build:        $Build"
Write-Host "Destination:  ${Server}:$remoteDir/"
Write-Host ("Paks:         {0} files, {1:N1} GB" -f $manifest.files.Count, ($total / 1GB))
foreach ($f in $manifest.files) { Write-Host ("  {0,-40} {1,16:N0} bytes" -f $f.name, $f.size) }
if (Test-Path -LiteralPath $heights) { Write-Host "Terrain:      $heights" } else { Write-Host "Terrain:      none (data\heights-$Build.bin not found; the page falls back to its own copy)" }
Write-Host ""

if ($DryRun) { Write-Host "Dry run: nothing was uploaded."; return }
if (-not $Yes) {
    $answer = Read-Host "Upload these files to $Server? Type UPLOAD to continue"
    if ($answer -ne "UPLOAD") { Write-Host "Nothing was uploaded."; return }
}

function Invoke-Remote([string]$command) {
    & ssh $Server $command
    if ($LASTEXITCODE -ne 0) { throw "ssh failed (exit $LASTEXITCODE): $command" }
}

function Get-RemoteSize([string]$name) {
    $size = & ssh $Server "stat -c %s '$remoteDir/$name' 2>/dev/null || echo -1"
    return [int64]($size | Select-Object -Last 1)
}

function Send-File([string]$local, [string]$name) {
    $part = "$remoteDir/.$name.part"
    & scp $local "${Server}:$part"
    if ($LASTEXITCODE -ne 0) { throw "scp failed for $name (exit $LASTEXITCODE)." }
    Invoke-Remote "mv -f '$part' '$remoteDir/$name'"
}

Invoke-Remote "mkdir -p '$remoteDir' && chmod 755 '$RemoteRoot' '$remoteDir'"

foreach ($f in $manifest.files) {
    $local = Join-Path $Paks $f.name
    if ((Get-RemoteSize $f.name) -eq [int64]$f.size) {
        Write-Host "$($f.name): already on the server with the same size, skipped."
        continue
    }
    Write-Host ("Uploading {0} ({1:N1} GB)..." -f $f.name, ($f.size / 1GB))
    Send-File $local $f.name
}

if (Test-Path -LiteralPath $heights) {
    Write-Host "Uploading heights-$Build.bin..."
    Send-File $heights "heights-$Build.bin"
}

Write-Host "Uploading manifest.json last, so the page never sees a half-uploaded build..."
Send-File $manifestPath "manifest.json"
Invoke-Remote "chmod 644 '$remoteDir'/*.pak '$remoteDir'/manifest.json; chmod 644 '$remoteDir'/*.bin 2>/dev/null; true"

Write-Host ""
Write-Host "Checking a byte range through $PublicUrl ..."
$first = $manifest.files[0].name
try {
    $response = Invoke-WebRequest -Uri "$PublicUrl/$Build/$first" -Headers @{ Range = "bytes=0-63"; Origin = "https://retrora.org" } -UseBasicParsing
    Write-Host "HTTP $($response.StatusCode), Content-Range: $($response.Headers['Content-Range']), Access-Control-Allow-Origin: $($response.Headers['Access-Control-Allow-Origin'])"
    if ($response.StatusCode -ne 206) { Write-Warning "Expected 206 Partial Content. Check deploy/nginx-gamefiles.conf is installed." }
} catch {
    Write-Warning "Could not reach $PublicUrl/$Build/$first : $($_.Exception.Message)"
}
Write-Host "Done. Open https://retrora.org/play/engine/ to try it."
