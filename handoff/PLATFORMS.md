# Platforms

The owner wants every platform to be able to download or open Retrora and play: Windows, macOS, Linux, Android, iOS,
consoles and the browser. This is the honest state on 2026-10-09. A background agent was auditing downloads and
running a build sweep when this was written; check `git log` and `HANDOFF.md` for its results.

| platform | how you play | state |
|---|---|---|
| Browser (any device with WebGPU or WebGL2) | `https://retrora.org/portal/`, sign in, Play on Season 1 | Works: real 1.8.1 island streamed from the site. Gameplay loop is the next task ([TASK-BATTLE-ROYALE.md](TASK-BATTLE-ROYALE.md)). |
| Windows | Launcher `/downloads/Retrora.exe`, real game builds | Builds 1.7.2, 1.8.1, 1.11, 3.6, 4.5 reach the lobby with no crashes. Only 4.5 logs in with the test account (see [OPEN-ISSUES.md](OPEN-ISSUES.md)). The download returns 200 again (checked 2026-10-09 evening; the "Permission denied" problem is gone). |
| Linux | Launcher `/downloads/Retrora-linux-x86_64.tar.gz` (binary, icon, `.desktop`, `install.sh`, `uninstall.sh`); the bare binary stays at `/downloads/Retrora-linux-x86_64`; games through Wine or Proton | Launcher builds and starts (checked up to window creation on a headless box). The VPS build needs glibc 2.38+ (Ubuntu 24.04, Debian 13, Fedora 39, Arch); the CI build on Ubuntu 22.04 would lower that to 2.35. Wine/Proton for the games is planned in `MAC-LINUX.md`, not done. |
| macOS | Browser now ("Mac: play in browser" on the home page goes to `/portal/`) | No native app yet: building one needs Apple's SDK, which this Windows machine does not have. `.github/workflows/platform-builds.yml` builds a universal `Retrora.app` in `Retrora-macos.dmg` (ad hoc signed, not notarised). Once `/downloads/Retrora-macos.dmg` exists, the home page swaps "Mac app: coming soon" for "Download for Mac" by itself. |
| Android | Browser | Works through the browser (touch controls, WebGL2 or WebGPU). A native route exists only for Season 5+ (Epic's Android builds), see `MOBILE.md`; not started. |
| iOS / iPadOS | Browser (Safari with WebGPU or WebGL2) | Browser only. Native old Fortnite on iOS needs decrypted IPAs and sideloading; not offered. |
| Xbox | Edge browser on the console ("Xbox: play in Edge" on the home page goes to `/portal/`) | Untested on a console. `/play/` has no Gamepad API support, so the controller only moves Edge's cursor; a USB keyboard and mouse are needed until the web engine reads `navigator.getGamepads()`. No native route (closed platform). |
| PlayStation, Switch | None | Closed platforms with no usable browser. No route. |

## Building the Linux and macOS launchers

- Linux today: built on the VPS in `/root/linux-build` (a copy of the launcher source, never the production
  `/opt/retrora-server/source`) with `cargo build --release -p retrora`, then packaged from `packaging/linux/`.
  The launcher embeds `deploy/vps/og-chat.crt`, so that file must be copied along with `src/`, `assets/` and the
  workspace members.
- CI: `.github/workflows/platform-builds.yml` builds the Linux tarball and the macOS dmg on a `v*` tag or by hand, and
  attaches them to a GitHub release on tags. It is not pushed. It needs the owner's yes to push, and it cannot build
  until `Cargo.toml`, `Cargo.lock`, `build.rs`, `src/`, `assets/`, `helper/`, `server/` and `deploy/vps/og-chat.crt`
  are committed (most of them are untracked today).
- macOS users will see a Gatekeeper warning because the app is not notarised (needs an Apple Developer ID).

## Why consoles, iOS and macOS cannot run the real clients

The OG builds are Windows x86-64 programs using Direct3D 11. Consoles and iOS only run code signed by the platform
holder; installing modified builds needs jailbreaks, which Retrora does not ship. The browser engine is the route for
those devices, which is why it matters most.

## Older docs

`CONSOLES.md` and `WEBPORT.md` describe Remote Play as the route. The owner rejected Remote Play; ignore those parts.
