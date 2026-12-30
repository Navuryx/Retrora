param(
    [string]$Out = "",
    [switch]$ReuseEngines,
    [string]$Bindgen = "wasm-bindgen",
    [string]$PracticeEngines = "",
    [string]$LobbyMotionEngine = "",
    [string]$EngineDirectory = ""
)

$ErrorActionPreference = "Stop"
$webport = $PSScriptRoot
$repo = Split-Path -Parent $webport
if (-not $EngineDirectory) { $EngineDirectory = $webport }
node --test (Join-Path $webport "tests\frontend.test.mjs")
if ($LASTEXITCODE -ne 0) { throw "Frontend validation failed; no browser package was produced." }
node --test (Join-Path $webport "tests\winterfest-*.test.mjs") (Join-Path $webport "tests\asset-cache.test.mjs") (Join-Path $webport "tests\ch2s2-*.test.mjs")
if ($LASTEXITCODE -ne 0) { throw "Winterfest/Ch2S2 validation failed; no browser package was produced." }
$worldFiles = @("world-1.8.1.bin", "world-1.8.1.json")
foreach ($name in $worldFiles) {
    if (-not (Test-Path -LiteralPath (Join-Path $webport $name))) { throw "The original island startup assets are missing. Prepare them with the world_startup181 example before packaging." }
}
if (-not $Out) { $Out = Join-Path $repo "deploy\site\play" }
$target = if ($env:CARGO_TARGET_DIR) { $env:CARGO_TARGET_DIR } else { Join-Path $webport "target" }
$wasm = Join-Path $target "wasm32-unknown-unknown\release\retrora_web.wasm"
$builds = @(
    @{ Folder = "pkg"; Features = @() },
    @{ Folder = "pkg-gl"; Features = @("--features", "webgl") }
)

if ($ReuseEngines) {
    foreach ($build in $builds) {
        foreach ($name in "retrora_web.js", "retrora_web_bg.wasm") {
            if (-not (Test-Path (Join-Path $EngineDirectory "$($build.Folder)\$name"))) { throw "The existing $($build.Folder) engine is missing $name." }
        }
    }
} else {
    $lockText = [System.IO.File]::ReadAllText((Join-Path $webport "Cargo.lock"))
    $bindgenMatch = [regex]::Match($lockText, '(?m)^name = "wasm-bindgen"\r?\nversion = "([^"]+)"')
    if (-not $bindgenMatch.Success) { throw "The WebAssembly package version is missing from Cargo.lock." }
    $expectedBindgen = $bindgenMatch.Groups[1].Value
    $bindgenVersion = & $Bindgen --version
    if ($LASTEXITCODE -ne 0 -or "$bindgenVersion".Trim() -ne "wasm-bindgen $expectedBindgen") {
        throw "This build requires wasm-bindgen $expectedBindgen. Use -Bindgen with the path to the matching tool."
    }
    Push-Location $webport
    $ErrorActionPreference = "Continue"
    try {
        foreach ($build in $builds) {
            cargo build --release --target wasm32-unknown-unknown --lib @($build.Features)
            if ($LASTEXITCODE -ne 0) { throw "cargo build failed (exit $LASTEXITCODE)." }
            & $Bindgen --target web --out-dir (Join-Path $EngineDirectory $build.Folder) $wasm
            if ($LASTEXITCODE -ne 0) { throw "wasm-bindgen failed (exit $LASTEXITCODE). Install it with: cargo install wasm-bindgen-cli --version 0.2.127" }
        }
    } finally {
        Pop-Location
        $ErrorActionPreference = "Stop"
    }
}

foreach ($build in $builds) {
    $folder = Join-Path $Out $build.Folder
    New-Item -ItemType Directory -Force -Path $folder | Out-Null
    foreach ($name in "retrora_web.js", "retrora_web_bg.wasm") {
        Copy-Item -Force (Join-Path $EngineDirectory "$($build.Folder)\$name") (Join-Path $folder $name)
    }
}
Copy-Item -Force (Join-Path $repo "data\map-actors-1.8.1.json") (Join-Path $Out "map-actors-1.8.1.json")
Copy-Item -Force (Join-Path $repo "data\heights-1.8.1.bin") (Join-Path $Out "heights-1.8.1.bin")
Copy-Item -Force (Join-Path $repo "data\map-actors-12.00.json") (Join-Path $Out "map-actors-12.00.json")
Copy-Item -Force (Join-Path $repo "data\heights-12.00.bin") (Join-Path $Out "heights-12.00.bin")
Copy-Item -Force (Join-Path $repo "data\map-actors-28.01.json") (Join-Path $Out "map-actors-28.01.json")
Copy-Item -Force (Join-Path $repo "data\heights-28.01.bin") (Join-Path $Out "heights-28.01.bin")
Copy-Item -Force (Join-Path $webport "boot-1.8.1.png") (Join-Path $Out "boot-1.8.1.png")
$winterfestSrc = Join-Path $webport "winterfest"
if (Test-Path -LiteralPath $winterfestSrc) {
    $chapterOut = Join-Path $Out "28.01"
    foreach ($legacy in @("28.01", "ch5s1", "winterfest")) {
        $p = Join-Path $Out $legacy
        if (Test-Path -LiteralPath $p) {
            $item = Get-Item -LiteralPath $p -Force
            if ($item.Attributes -band [System.IO.FileAttributes]::ReparsePoint) {
                [System.IO.Directory]::Delete($p, $false)
            }
        }
    }
    New-Item -ItemType Directory -Force -Path $chapterOut | Out-Null
    Copy-Item -Force -Recurse (Join-Path $winterfestSrc "*") $chapterOut
    $creatorEmote = Join-Path $repo "assets/custom-emotes/hoppindih/emote.glb"
    Copy-Item -LiteralPath $creatorEmote -Destination (Join-Path $chapterOut "ui/hoppindih-creator.glb") -Force
    foreach ($build in $builds) {
        $practiceFolder = Join-Path $chapterOut "$($build.Folder)-creative"
        New-Item -ItemType Directory -Force -Path $practiceFolder | Out-Null
        $engineSource = if ($PracticeEngines) { Join-Path $PracticeEngines "$($build.Folder)-creative" } else { Join-Path $Out $build.Folder }
        foreach ($name in "retrora_web.js", "retrora_web_bg.wasm") {
            Copy-Item -Force (Join-Path $engineSource $name) (Join-Path $practiceFolder $name)
        }
    }
    $motionEngineSource = if ($LobbyMotionEngine) { $LobbyMotionEngine } else { Join-Path $Out "pkg-gl" }
    $motionEngineFolder = Join-Path $chapterOut "pkg-lobby-motion"
    New-Item -ItemType Directory -Force -Path $motionEngineFolder | Out-Null
    foreach ($name in "retrora_web.js", "retrora_web_bg.wasm") {
        Copy-Item -Force (Join-Path $motionEngineSource $name) (Join-Path $motionEngineFolder $name)
    }
}
$audioOut = Join-Path $Out "audio"
New-Item -ItemType Directory -Force -Path $audioOut | Out-Null
Copy-Item -Force (Join-Path $webport "audio\*") $audioOut
$cosmeticsOut = Join-Path $Out "cosmetics"
New-Item -ItemType Directory -Force -Path $cosmeticsOut | Out-Null
Copy-Item -Force (Join-Path $webport "cosmetics\*") $cosmeticsOut
$texturesOut = Join-Path $Out "textures"
New-Item -ItemType Directory -Force -Path $texturesOut | Out-Null
Copy-Item -Force (Join-Path $webport "textures\*") $texturesOut
$fontsOut = Join-Path $Out "fonts"
New-Item -ItemType Directory -Force -Path $fontsOut | Out-Null
if (Test-Path (Join-Path $webport "fonts")) { Copy-Item -Force (Join-Path $webport "fonts\*") $fontsOut }
foreach ($name in $worldFiles) { Copy-Item -LiteralPath (Join-Path $webport $name) -Destination (Join-Path $Out $name) -Force }
# The version covers both engines and the page files, so a change to any of them gets past the browser cache.
$stamped = @(
    @{ Src = "index.html"; Dst = "index.html" },
    @{ Src = "frontend.js"; Dst = "frontend.js" },
    @{ Src = "observer.html"; Dst = "observer.html" },
    @{ Src = "observer.js"; Dst = "observer.js" }
)
if (Test-Path -LiteralPath $winterfestSrc) {
    foreach ($wfFile in @("index.html", "app.js", "match-settings.js", "controls.js", "lobby.js", "world-view.js")) {
        $stamped += @{ Src = "winterfest/$wfFile"; Dst = "28.01/$wfFile" }
    }
}
$ch2s2Src = Join-Path $webport "ch2s2"
if (Test-Path -LiteralPath $ch2s2Src) {
    $ch2s2Out = Join-Path $Out "12.00"
    New-Item -ItemType Directory -Force -Path $ch2s2Out | Out-Null
    Copy-Item -Force -Recurse (Join-Path $ch2s2Src "*") $ch2s2Out
    Copy-Item -Force (Join-Path $repo "data\heights-12.00.bin") (Join-Path $ch2s2Out "heights-12.00.bin")
    Copy-Item -Force (Join-Path $repo "data\map-actors-12.00.json") (Join-Path $ch2s2Out "map-actors-12.00.json")
    foreach ($cFile in @("index.html", "app.js", "account.js", "locker.js", "shop.js")) {
        $stamped += @{ Src = "ch2s2/$cFile"; Dst = "12.00/$cFile" }
    }
}
$parts = @((Join-Path $Out "pkg\retrora_web_bg.wasm"), (Join-Path $Out "pkg-gl\retrora_web_bg.wasm"), (Join-Path $Out "pkg\retrora_web.js"), (Join-Path $Out "pkg-gl\retrora_web.js"), (Join-Path $repo "data\map-actors-1.8.1.json"), (Join-Path $repo "data\map-actors-28.01.json"), (Join-Path $webport "boot-1.8.1.png")) + ($stamped | ForEach-Object { Join-Path $webport $_.Src }) + (Get-ChildItem (Join-Path $webport "audio") -File | Sort-Object Name | ForEach-Object { $_.FullName }) + (Get-ChildItem (Join-Path $webport "cosmetics") -File | Sort-Object Name | ForEach-Object { $_.FullName })
$parts += Join-Path $repo "data\heights-1.8.1.bin"
$parts += Join-Path $repo "data\heights-28.01.bin"
$parts += Join-Path $webport "build.ps1"
$parts += $worldFiles | ForEach-Object { Join-Path $webport $_ }
if (Test-Path -LiteralPath $winterfestSrc) {
    $parts += $creatorEmote
    $parts += Join-Path $motionEngineFolder "retrora_web.js"
    $parts += Join-Path $motionEngineFolder "retrora_web_bg.wasm"
    foreach ($build in $builds) {
        $parts += Join-Path $chapterOut "$($build.Folder)-creative/retrora_web_bg.wasm"
        $parts += Join-Path $chapterOut "$($build.Folder)-creative/retrora_web.js"
    }
    $parts += @("startup.css", "social.css", "startup.js", "lobby.js", "character.js", "controls.js", "modes.js", "shop.js", "store.js", "account.js", "locker.js", "social.js", "replays.js", "world-view.js", "ui/shop/art.json", "ui/mode-thumbnail.png", "ui/battle-royale-mode.jpg", "ui/zero-build-mode.jpg", "ui/creative-mode.jpg", "ui/boxfight-mode.jpg") | ForEach-Object { Join-Path $winterfestSrc $_ }
}
if (Test-Path -LiteralPath $ch2s2Src) {
    $parts += @("modes.js", "ch2s2.css") | ForEach-Object { Join-Path $ch2s2Src $_ }
    $parts += @("heights-12.00.bin", "map-actors-12.00.json") | ForEach-Object { Join-Path $repo "data\$_" }
}
$parts += Get-ChildItem (Join-Path $webport "textures") -File | Sort-Object Name | ForEach-Object { $_.FullName }
if (Test-Path (Join-Path $webport "fonts")) { $parts += Get-ChildItem (Join-Path $webport "fonts") -File | Sort-Object Name | ForEach-Object { $_.FullName } }
$joined = ($parts | ForEach-Object { (Get-FileHash -Algorithm SHA256 $_).Hash }) -join ""
$sha = [System.Security.Cryptography.SHA256]::Create()
$version = (-join ($sha.ComputeHash([System.Text.Encoding]::ASCII.GetBytes($joined)) | ForEach-Object { $_.ToString("x2") })).Substring(0, 12)
foreach ($build in $builds) {
    $folder = Join-Path $Out $build.Folder
    Copy-Item -Force -LiteralPath (Join-Path $folder "retrora_web.js") -Destination (Join-Path $folder "retrora_web-$version.js")
    Copy-Item -Force -LiteralPath (Join-Path $folder "retrora_web_bg.wasm") -Destination (Join-Path $folder "retrora_web_bg-$version.wasm")
}
foreach ($entry in $stamped) {
    $text = [System.IO.File]::ReadAllText((Join-Path $webport $entry.Src)).Replace("__BUILD__", $version)
    [System.IO.File]::WriteAllText((Join-Path $Out $entry.Dst), $text, (New-Object System.Text.UTF8Encoding $false))
}
$publicPlay = [System.IO.Path]::GetFullPath((Join-Path $repo "deploy/site/play"))
if ([System.IO.Path]::GetFullPath($Out).TrimEnd('\', '/') -eq $publicPlay.TrimEnd('\', '/')) {
    $publicStandalone = Join-Path $Out "Retrora-1.8.1.html"
    if (Test-Path -LiteralPath $publicStandalone) { Remove-Item -LiteralPath $publicStandalone }
    Write-Host "Page and both engines written to $Out, build $version. Standalone HTML is excluded."
    return
}

$singleFile = [System.IO.File]::ReadAllText((Join-Path $Out "index.html"))
$singleFile = $singleFile.Replace('const standalone = false;', 'const standalone = true;')
$singleFile = $singleFile.Replace('const playRelease = (bootParams.get("release") || "").trim();', 'const playRelease = (bootParams.get("release") || "1.8.1").trim();')
$grassImage = [Convert]::ToBase64String([System.IO.File]::ReadAllBytes((Join-Path $webport "textures\grasslands.png")))
$singleFile = $singleFile.Replace('fetch(`./textures/grasslands.png?v=${BUILD}`)', "fetch('data:image/png;base64,$grassImage')")
$bootImage = [Convert]::ToBase64String([System.IO.File]::ReadAllBytes((Join-Path $webport "boot-1.8.1.png")))
$singleFile = $singleFile.Replace('url("./boot-1.8.1.png")', "url(`"data:image/png;base64,$bootImage`")")
$frontend = [System.IO.File]::ReadAllText((Join-Path $webport "frontend.js"))
$exports = [regex]::Matches($frontend, "(?m)^export\s+(?:async\s+)?(?:const|function|class)\s+([A-Za-z_$][\w$]*)") | ForEach-Object { $_.Groups[1].Value }
$frontend = [regex]::Replace($frontend, "(?m)^export\s+", "")
$frontendModule = "const fe = await (async () => {`n$frontend`nreturn { $($exports -join ', ') };`n})();"
$singleFile = $singleFile.Replace('import * as fe from "./frontend.js?v=' + $version + '";', $frontendModule)
$singleFile = [regex]::Replace($singleFile, '(?m)^<link rel="modulepreload".*\r?\n', "")
$singleFile = [regex]::Replace($singleFile, '(?m)^<link rel="preload" as="fetch".*\r?\n', "")
$mapActors = [System.IO.File]::ReadAllText((Join-Path $repo "data\map-actors-1.8.1.json"))
$mapActorsJson = ConvertTo-Json -InputObject $mapActors -Compress
$singleFile = $singleFile.Replace('fetch(`./map-actors-1.8.1.json?v=${BUILD}`).then((r) => (r.ok ? r.text() : null)).catch(() => null)', 'Promise.resolve(' + $mapActorsJson + ')')
$engineSources = @{}
foreach ($build in $builds) {
    $folder = Join-Path $Out $build.Folder
    $js = [Convert]::ToBase64String([System.IO.File]::ReadAllBytes((Join-Path $folder "retrora_web.js")))
    $wasmBytes = [Convert]::ToBase64String([System.IO.File]::ReadAllBytes((Join-Path $folder "retrora_web_bg.wasm")))
    $engineSources[$build.Folder] = @{ JavaScript = $js; Wasm = $wasmBytes }
}
$singleFileLoader = @"
const embeddedEngines = {
  webgpu: { module: "data:text/javascript;base64,$($engineSources["pkg"].JavaScript)", wasm: "$($engineSources["pkg"].Wasm)" },
  webgl: { module: "data:text/javascript;base64,$($engineSources["pkg-gl"].JavaScript)", wasm: "$($engineSources["pkg-gl"].Wasm)" },
};
function embeddedWasm(encoded) {
  const raw = atob(encoded);
  const bytes = new Uint8Array(raw.length);
  for (let i = 0; i < raw.length; i++) bytes[i] = raw.charCodeAt(i);
  return bytes;
}
async function loadEngine(gl) {
  const embedded = gl ? embeddedEngines.webgl : embeddedEngines.webgpu;
  const module = await import(embedded.module);
  await module.default({ module_or_path: embeddedWasm(embedded.wasm) });
  return module;
}
"@
$singleFile = [regex]::Replace($singleFile, '(?ms)^async function loadEngine\(gl\) \{.*?^\}', [System.Text.RegularExpressions.MatchEvaluator]{ param($match) $singleFileLoader.TrimEnd() })
$singleFile = $singleFile.Replace("<link rel=`"icon`" type=`"image/svg+xml`" href=`"/favicon.svg`">", "")
$singlePath = Join-Path $Out "Retrora-1.8.1.html"
[System.IO.File]::WriteAllText($singlePath, $singleFile, (New-Object System.Text.UTF8Encoding $false))
Write-Host "Page and both engines (WebGPU, WebGL2) written to $Out, build $version"
Write-Host "Single-file share page written to $singlePath"
