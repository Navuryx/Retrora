# Platforms

The owner wants every platform to be able to download or open Retrora and play: Windows, macOS, Linux, Android, iOS,
consoles and the browser. This is the honest state on 2026-10-09. A background agent was auditing downloads and
running a build sweep when this was written; check `git log` and `HANDOFF.md` for its results.

| platform | how you play | state |
|---|---|---|
| Browser (any device with WebGPU or WebGL2) | `https://retrora.org/portal/`, sign in, Play on Season 1 | Works: real 1.8.1 island streamed from the site. Gameplay loop is the next task ([TASK-BATTLE-ROYALE.md](TASK-BATTLE-ROYALE.md)). |
| Windows | Launcher `/downloads/Retrora.exe`, real game builds | Builds 1.7.2, 1.8.1, 1.11, 3.6, 4.5 reach the lobby with no crashes. Only 4.5 logs in with the test account (see [OPEN-ISSUES.md](OPEN-ISSUES.md)). The download link was failing with "Permission denied" on the VPS. |
| Linux | Launcher `/downloads/Retrora-linux-x86_64`; games through Wine or Proton | Launcher builds. Running the Windows game builds through Wine/Proton is planned in `MAC-LINUX.md`, not done. Browser works. |
| macOS | Browser | No macOS launcher build yet. The Windows clients do not run natively; Epic's own Mac builds exist from Season 3 but are not wired up. |
| Android | Browser | Works through the browser (touch controls, WebGL2 or WebGPU). A native route exists only for Season 5+ (Epic's Android builds), see `MOBILE.md`; not started. |
| iOS / iPadOS | Browser (Safari with WebGPU or WebGL2) | Browser only. Native old Fortnite on iOS needs decrypted IPAs and sideloading; not offered. |
| Xbox | Edge browser on the console | Browser may work if the console's Edge supports WebGL2; untested. No native route (closed platform). |
| PlayStation, Switch | None | Closed platforms with no usable browser. No route. |

## Why consoles, iOS and macOS cannot run the real clients

The OG builds are Windows x86-64 programs using Direct3D 11. Consoles and iOS only run code signed by the platform
holder; installing modified builds needs jailbreaks, which Retrora does not ship. The browser engine is the route for
those devices, which is why it matters most.

## Older docs

`CONSOLES.md` and `WEBPORT.md` describe Remote Play as the route. The owner rejected Remote Play; ignore those parts.
