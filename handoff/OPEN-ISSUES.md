# Open issues and owner decisions

## Waiting on the owner

- **Test account password.** Real-client logins on 1.7.2, 1.8.1, 1.11 and 3.6 fail with
  `errorcode=18031 invalid_account_credentials` because the test account's password in the server DB does not match.
  Fix: the owner runs `retrora-server set-password` with their real password. Do not guess or reset it.
- **Throwaway account `webtest1009`** on the live site, made for automated tests. Delete if unwanted.
- **Push to GitHub.** Many local commits are not pushed. Ask before pushing.

## Known problems

- **Launcher downloads.** nginx logged `stat() ".../site/downloads/Retrora.exe" failed (13: Permission denied)` and the
  same for `Retrora-linux-x86_64`. A background agent was fixing permissions; verify with
  `curl.exe -s -o NUL -w "%{http_code} %{size_download}" https://retrora.org/downloads/Retrora.exe` and check the file
  starts with `MZ` (Windows) or `\x7fELF` (Linux).
- **Slow full load in the browser.** First mesh in about 12 s, but the whole area takes minutes because every Range read
  costs about 1.7 s through Cloudflare. Fix idea: one compact combined index per build, coalesced ranges, maybe a
  pre-baked bundle of the meshes near the bus path.
- **No multiplayer in the browser yet.** Needs the server bridge (`docs/web-match-bridge.md`): a shared match in
  `server/src/webmatch.rs`, `Bots::tick` over several players, `gameserver.rs` changes, a WebSocket on 127.0.0.1:7790
  checking tokens with `auth::Keys::verify`, and an nginx `location /match/` proxy. Claude lane.
- **Interactive-only checks still open** (need a person playing): building-piece placement screenshot, the a7 F2
  window-close test, the 1.7.2 RepLayout dump, the 0.6.5 Save the World run.
- **Cloudflare drops about 1 in 200 range requests.** Now retried up to 3 times; watch for errors in the F3 overlay.

## Recently done (2026-10-09)

- 1.8.1 game files hosted at `/gamefiles/1.8.1/`, verified.
- `/play/` live with sign-in gate, streaming fixes (builds `23d23e2533b7` and later), `/play/engine/` removed.
- Portal flow: login or signup, then the seasons list, Play opens `/play/`. Home page button "Play now".
- Em dashes removed from site titles and footers.
