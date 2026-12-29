# Mobile: Android and iOS

Written 2026-10-09 (Claude). Siblings: `WEBPORT.md`, `CONSOLES.md`, `MAC-LINUX.md`.

**Status, 2026-12-20 (Platforms chat).** The text below is the October plan; its Remote Play and web-companion routes are dropped
(the owner, 2026-11-06: no webport for ports). December exception for Winterfest on phones (owner, 2026-11-20): open Retrora's
hosted Winterfest lobby, not an Epic mobile client. Today:
- **iOS:** `Retrora.ipa` 1.2.1 has the IPA patcher (full 13.40 IPA made in CI) and Season 1 as Retrora's island engine (`ios/engine`,
  Metal, touch, pak downloader). **Never run on a real iPhone yet** (needs sideload + ~pak storage). Browse always lists
  **1.8.1 (Rust)** and **Winterfest 2023 · 28.01**; Winterfest Download adds a My builds entry whose Play opens
  `https://retrora.org/play/28.01/` (native Chapter 5 remake not ready).
  *2026-12-29 fixes (`ios/Retrora/Store.swift`, `Season1Remake.swift`):* `winterfest-web` entries now persist across relaunch without a disk marker, Browse shows Winterfest 2023 as compatible, and `PakDownloader` sends `User-Agent: Mozilla/5.0`.
- **Android:** `1.0.4` Season 1 tab runs the island engine (`android/engine`, Vulkan/GLES, SurfaceView, touch, pak downloader).
  CI builds `libretrora_android_engine.so` into the APK. APK host patcher (`android/patcher/patch_apk.py`,
  `tools/patch-android-apk.ps1`) unit-tested for Epic Android builds (13.40); not proven on a real Fortnite APK / phone yet.
  **Winterfest** tab loads `/play/28.01/` in the app WebView (same December path). **No Epic 28.01 exists for either phone.**
  *2026-12-29 fixes (`Season1Downloader.java`, `Season1Activity.java`):* chunk inflation now streams straight to disk (removes 64–120 MB Java heap spike), `totalLength()` uses a single ranged GET with `User-Agent: Mozilla/5.0`, and each touch button tracks its own pointer ID so releasing one finger never cancels other buttons.
  Per-version detail: `porting-to-other-platforms.md`.

## What exists to work with
- **Fortnite shipped its own mobile builds**: iOS from March 2018 (Season 3), Android from August 2018 (Season 5). So for
  Season 3+ there are real ARM64 clients, made by Epic, that talk to the same online services ours already emulate. Season 1-2
  (1.7.2-2.x) never had a mobile build; for those the only mobile route is Remote Play (`WEBPORT.md`).
- Roblox shipped mobile apps from 2012 (iOS) / 2014 (Android); the legacy 2007-2010 clients are PC only.

## Android (feasible, recommended first)
1. A Retrora **Android app** (Rust core + a small Kotlin UI, or a WebView of the Phase 0 web companion): sign in, pick a build,
   download its APK + OBB from the user-supplied archive (same rule as PC: we never host game files).
2. **Point the build at our servers**: decompile the APK (apktool), rewrite the Epic hostnames in the native `libUE4.so` the same
   way `host_patch.rs` does for the PC .exe (same-length strings or our domain labels), re-sign with a Retrora-generated key
   (apksigner), install through Android's package installer (the user confirms). Our TLS certificate: Android 7+ ignores user CAs
   for apps, so the patched build also gets a `network_security_config` that trusts our CA, or the hosts point at
   `*.retrora.org`, which has a real public certificate (Caddy/Let's Encrypt) - preferred, no CA needed.
3. Matches need the match server to know each mobile build's net layout, exactly like PC builds (same per-build work).
4. Effort: 3-5 weeks for the first build (5.x), then per-build patch tables.
- Risks: Google Play will not list it (sideload APK from retrora.org); Play Protect warnings; some devices' new Android versions
  may refuse very old target SDKs (Android 14 blocks targetSdk < 23 installs - check per build).

## iOS (hard)
- Old Fortnite IPAs are FairPlay-encrypted; running them needs a decrypted copy (we cannot provide one) and sideloading with a
  developer certificate (AltStore/SideStore, re-signed every 7 days on a free Apple ID). Modern iOS may not run 2018 binaries.
- Realistic iOS route: **Remote Play in Safari** (`WEBPORT.md` Phase 2). Native iOS only if a user brings their own decrypted
  IPA, documented as "advanced, unsupported".

## Site wording
Android: "coming soon" is fair once the Phase 1 work starts. iOS: "via Remote Play" rather than a native app.
