# Builds Retrora for Android (dist\android: Retrora-Android-<v>.apk, Retrora-Android-ManualUpdate-<v>.apk, latest.json) on
# GitHub's runners, the way tools\build-ios.ps1 and build-macos.ps1 do: a temporary PRIVATE repository gets android\ and the
# workflow (android\ci\android.yml), the signing key goes up only as two encrypted secrets of that repository, the build
# checks the APKs and runs the app on an emulator (screenshots in dist\android\check), and the repository is deleted again.
#
# The signing key: made once, here, kept in %LOCALAPPDATA%\Retrora\signing (android-release.jks and its password file). Every
# later APK must be signed with it, or Android refuses to update an installed Retrora: back that folder up.
# Needs the GitHub CLI signed in with the repo, workflow and delete_repo scopes (RETRORA_IOS_GH_USER picks the account).
param([switch]$Keep)

$ErrorActionPreference = "Stop"
$root = Resolve-Path (Join-Path $PSScriptRoot "..")
$dist = Join-Path $root "dist\android"

# The signing key.
$signing = Join-Path $env:LOCALAPPDATA "Retrora\signing"
$keystore = Join-Path $signing "android-release.jks"
$passwordFile = Join-Path $signing "android-release.password"
if (-not (Test-Path $keystore)) {
    New-Item -ItemType Directory -Path $signing -Force | Out-Null
    $bytes = New-Object byte[] 24
    [System.Security.Cryptography.RandomNumberGenerator]::Create().GetBytes($bytes)
    $password = [Convert]::ToBase64String($bytes) -replace '[+/=]', 'x'
    [System.IO.File]::WriteAllText($passwordFile, $password)
    $keytool = Join-Path (Split-Path (Get-Command java).Source) "keytool.exe"
    & $keytool -genkeypair -keystore $keystore -storetype PKCS12 -alias retrora -keyalg RSA -keysize 4096 -validity 10000 `
        -storepass $password -keypass $password -dname "CN=Retrora, O=Navuryx" | Out-Null
    if ($LASTEXITCODE -ne 0 -or -not (Test-Path $keystore)) { throw "keytool could not make the signing key" }
    Write-Host "Made the Android signing key in $signing. Back this folder up: every update must be signed with it."
}
$password = (Get-Content $passwordFile -Raw).Trim()

$builder = if ($env:RETRORA_IOS_GH_USER) { $env:RETRORA_IOS_GH_USER } else { "HitBoyXx23-dev" }
$token = (gh auth token -h github.com -u $builder 2>$null)
if ($token) { $env:GH_TOKEN = "$token".Trim() } else { Write-Host "gh has no login for $builder; using the active account" }
$scopes = (gh api -i user 2>$null | Select-String -Pattern "^X-Oauth-Scopes:" | ForEach-Object { $_.Line })
if ($scopes -notmatch "delete_repo") { throw "The gh account used ($builder) cannot delete repositories (no delete_repo scope), so the build repository would be left on GitHub. Run: gh auth refresh -h github.com -s delete_repo" }
$owner = (gh api user --jq .login).Trim()
$name = "retrora-android-build-" + (Get-Date -Format "yyyyMMddHHmmss")
$work = Join-Path $env:TEMP $name

New-Item -ItemType Directory -Path $work | Out-Null
Copy-Item (Join-Path $root "android\*") $work -Recurse
Get-ChildItem (Join-Path $work "engine") -Directory -Filter "target*" -ErrorAction SilentlyContinue | Remove-Item -Recurse -Force -ErrorAction SilentlyContinue
# Season 1's engine (android/engine over xbox/engine over webport) with the files it compiles in, mirrored under _src/
# so its relative paths resolve as in this repository. No build outputs, no game files.
$src = Join-Path $work "_src"
foreach ($part in @("webport\src", "webport\audio", "webport\data", "webport\textures", "xbox\engine\src", "assets\custom-cosmetics\leviathan", "assets\custom-emotes\hoppindih")) {
    $from = Join-Path $root $part
    if (Test-Path $from) {
        New-Item -ItemType Directory -Path (Split-Path (Join-Path $src $part)) -Force | Out-Null
        Copy-Item $from (Join-Path $src $part) -Recurse
    }
}
foreach ($file in @("webport\Cargo.toml", "webport\Cargo.lock", "webport\frontend.js", "xbox\engine\Cargo.toml", "xbox\engine\Cargo.lock", "xbox\engine\build.rs")) {
    $from = Join-Path $root $file
    if (Test-Path $from) {
        New-Item -ItemType Directory -Path (Split-Path (Join-Path $src $file)) -Force | Out-Null
        Copy-Item $from (Join-Path $src $file)
    }
}
New-Item -ItemType Directory -Path (Join-Path $src "data") -Force | Out-Null
Copy-Item (Join-Path $root "data\*-1.8.1.*") (Join-Path $src "data") -ErrorAction SilentlyContinue
# Winterfest 2023 (28.01) heights when present; same engine folder convention as Xbox/iOS.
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
New-Item -ItemType Directory -Path (Join-Path $work ".github\workflows") -Force | Out-Null
Copy-Item (Join-Path $work "ci\android.yml") (Join-Path $work ".github\workflows\android.yml")
Set-Content -Path (Join-Path $work ".gitignore") -Value "build/", ".gradle/", "local.properties", "app/src/main/jniLibs/", "target/", "target-*/"

# From here on every step is a native tool (git, gh) checked by its exit code: Windows PowerShell 5.1 would otherwise stop
# on any warning they print to stderr (git's "LF will be replaced by CRLF", 2026-11-08).
$ErrorActionPreference = "Continue"
Push-Location $work
try {
    git init -q -b main
    git add -A
    git -c user.name="Retrora build" -c user.email="build@retrora.org" commit -q -m "Retrora for Android"
    # The repository first, then its secrets, then the push that starts the build.
    # (Passed with -b, not piped: Windows PowerShell adds a line break to piped text, and the password would not match.)
    gh repo create "$owner/$name" --private --source . | Out-Null
    if ($LASTEXITCODE -ne 0) { throw "couldn't create the repository" }
    gh secret set RETRORA_KEYSTORE_B64 -R "$owner/$name" -b ([Convert]::ToBase64String([System.IO.File]::ReadAllBytes($keystore)))
    if ($LASTEXITCODE -ne 0) { throw "couldn't set the signing key secret" }
    gh secret set RETRORA_KEYSTORE_PASSWORD -R "$owner/$name" -b $password
    if ($LASTEXITCODE -ne 0) { throw "couldn't set the signing password secret" }
    git push -q -u origin main
    if ($LASTEXITCODE -ne 0) { throw "couldn't push" }
    Write-Host "Building in $owner/$name (private)"
    $run = $null
    for ($i = 0; $i -lt 30 -and -not $run; $i++) {
        Start-Sleep 4
        $run = (gh run list -R "$owner/$name" --limit 1 --json databaseId --jq ".[0].databaseId")
    }
    if (-not $run) { throw "the build did not start" }
    gh run watch $run -R "$owner/$name" --exit-status | Out-Null
    $ok = $LASTEXITCODE -eq 0
    $check = Join-Path $dist "check"
    if (Test-Path $check) { Remove-Item $check -Recurse -Force }
    New-Item -ItemType Directory -Path $check -Force | Out-Null
    gh run download $run -R "$owner/$name" -n Retrora-android -D $check 2>$null
    if (-not $ok) {
        gh run view $run -R "$owner/$name" --log-failed | Select-Object -Last 80
        throw "the Android build failed (log above; whatever it produced is in $check)"
    }

    # The version from the app's build file, the APKs named for it, and the update list.
    $gradle = Get-Content (Join-Path $root "android\app\build.gradle") -Raw
    $code = [int]([regex]::Match($gradle, "retroraVersionCode\s*=\s*(\d+)").Groups[1].Value)
    $version = [regex]::Match($gradle, "retroraVersionName\s*=\s*'([^']+)'").Groups[1].Value
    $apk = "Retrora-Android-$version.apk"
    $manual = "Retrora-Android-ManualUpdate-$version.apk"
    Move-Item (Join-Path $check "Retrora-Android.apk") (Join-Path $dist $apk) -Force
    Move-Item (Join-Path $check "Retrora-Android-ManualUpdate.apk") (Join-Path $dist $manual) -Force
    $file = Join-Path $dist $apk
    $list = [ordered]@{
        versionCode = $code
        versionName = $version
        url         = "https://retrora.org/downloads/android/$apk"
        sha256      = (Get-FileHash $file -Algorithm SHA256).Hash.ToLowerInvariant()
        size        = (Get-Item $file).Length
        manualUrl   = "https://retrora.org/downloads/android/$manual"
    } | ConvertTo-Json
    [System.IO.File]::WriteAllText((Join-Path $dist "latest.json"), $list, (New-Object System.Text.UTF8Encoding $false))
    Get-Content (Join-Path $check "check.txt") -ErrorAction SilentlyContinue
    Write-Host "Wrote $dist ($apk, $manual, latest.json); screenshots in $check"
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
