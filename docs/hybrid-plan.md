# Retrora Hybrid Plan (EZFN-style Cosmetic Lobby)

Retrora Hybrid is a **separate product** from the main Retrora launcher and downloads.

- **Website**: `https://retrora.org/hybrid`
- **Downloads**: `https://retrora.org/hybrid-downloads`
- **Do not list Hybrid on Retrora's main `/downloads` page** — keep it decoupled.

## Current State
- `deploy/site/hybrid/` and `deploy/site/hybrid-downloads.html` already live separately on the VPS (`HTTP 200`).
- Earlier installer (`retrora-hybrid-setup.exe`) is available on `/hybrid-downloads`.
- Experimental `0.9.0` connector design notes live on `/hybrid-downloads#preview` (Epic sign-in via Legendary 0.21.1, local HTTPS cosmetic proxy, hosted Retrora profiles + on-device Local profiles, live TLS/cosmetic counters, and clean certificate trust teardown).

## Next Steps (Dedicated Hybrid Chat)
1. **Live current-season Fortnite auth & launch**
   - Validate Legendary sign-in flow and process launch with per-process HTTPS proxy settings without requiring Epic Games Launcher to be open.
2. **EZFN-style cosmetic lobby & locker proxy**
   - Full outfit, back bling, pickaxe, glider, wrap, emote, and banner sync with live cosmetic catalog updates.
   - Verify real Fortnite client acceptance of the proxy & user-trusted local CA (and automatic removal on close/uninstall).
   - Keep matchmaking strictly blocked/isolated for lobby-only Hybrid mode so players never accidentally queue with modified profiles.
3. **Multiplayer party visibility**
   - Confirm cosmetic visibility to other Hybrid players in the same party/lobby.
4. **Offline/local profile support**
   - Ensure Local mode works completely on-device without requiring an external Retrora server.
5. **Packaging & signing**
   - Ship dedicated `retrora-hybrid-setup.exe` (and future macOS/Linux/mobile builds) solely from `/hybrid-downloads`.
   - Separate version scheme and auto-update manifest from core Retrora `v1.0.0`.
