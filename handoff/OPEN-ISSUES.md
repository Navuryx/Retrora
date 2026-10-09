# Open issues and owner decisions

## Waiting on the owner

- **Test account password.** Real-client logins on 1.7.2, 1.8.1, 1.11 and 3.6 fail with
  `errorcode=18031 invalid_account_credentials` because the test account's password in the server DB does not match.
  Fix: the owner runs `retrora-server set-password` with their real password. Do not guess or reset it.
- **Throwaway account `webtest1009`** on the live site, made for automated tests. Delete if unwanted.
- **Push to GitHub.** Many local commits are not pushed. Ask before pushing.
- **Old Retrora certificates in Windows.** `CurrentUser\Root` still holds two `O=Retrora, CN=127.0.0.1` certificates
  (thumbprints `7E59BC90...` and `C0ED28FA...`) from the old certutil setup. They are no longer needed; the Account page
  shows "Remove from Windows" while they are there (Windows asks to confirm). Left in place for the owner to decide.
- **Code signing for RetroraSetup.exe.** The installer is unsigned, so Windows SmartScreen shows "Windows protected
  your PC" on first run (More info, Run anyway). Only a code-signing certificate removes that.
- **Local services in the installer.** `RetroraSetup.exe` ships the launcher and the helper, not `retrora-server.exe`,
  because the launcher defaults to the hosted services. Running local services (`RETRORA_ENDPOINT=127.0.0.1`) or the
  admin tab from an installed copy needs the server beside it; `Retrora-windows.zip` still has it but is no longer
  linked from the home page. Add it to the payload in `tools/build-installer.ps1` if wanted.

## Known problems

- **Slow full load in the browser.** First mesh in about 12 s, but the whole area takes minutes because every Range read
  costs about 1.7 s through Cloudflare. Fix idea: one compact combined index per build, coalesced ranges, maybe a
  pre-baked bundle of the meshes near the bus path.
- **No multiplayer in the browser yet.** Needs the server bridge (`docs/web-match-bridge.md`): a shared match in
  `server/src/webmatch.rs`, `Bots::tick` over several players, `gameserver.rs` changes, a WebSocket on 127.0.0.1:7790
  checking tokens with `auth::Keys::verify`, and an nginx `location /match/` proxy. Claude lane.
- **Interactive-only checks still open** (need a person playing): building-piece placement screenshot, the a7 F2
  window-close test, the 1.7.2 RepLayout dump, the 0.6.5 Save the World run.
- **Cloudflare drops about 1 in 200 range requests.** Now retried up to 3 times; watch for errors in the F3 overlay.
- **Hosted endpoint truncated in 4.5.** With the default endpoint (`eu.retrora.org`) the 4.5 client calls
  `https://eu.retrora` (does not resolve) and Epic's real `account-public-service-prod.ak.epicgames.com`. Host patch
  lane (`host_patch.rs`). Local tests need `RETRORA_ENDPOINT=127.0.0.1:8443`.
- **4.5 / 5.21 after the certificate stage.** 4.5: `GetUserPrivilege ... Payload missing required field` on
  `versioncheck`, then `No Autologin`. 5.21: `401 token_verification_failed` on `versioncheck` and the hotfix list.
  Both are server answers (TLS works); server lane.
- **Server tests:** `og::tests::the_banner_data_loads_and_everyone_holds_the_standard_ones` and
  `the_founders_pack_is_the_founder_glider_umbrella_and_banners` fail ("season mode holds no extra outfits") with the
  uncommitted `og.rs` work in progress.

## Recently done (2026-10-09)

- Windows download is now `RetroraSetup.exe`, a branded per-user installer (`installer/`, built by
  `tools/build-installer.ps1`): https://retrora.org/downloads/RetroraSetup.exe answers 200, 38,220,288 bytes, starts
  with `MZ`. The old `stat() Permission denied` on `/opt/retrora-server/site/downloads` is fixed: the whole path is
  `drwxr-xr-x` and every file there is world-readable.

- 1.8.1 game files hosted at `/gamefiles/1.8.1/`, verified.
- `/play/` live with sign-in gate, streaming fixes (builds `23d23e2533b7` and later), `/play/engine/` removed.
- Portal flow: login or signup, then the seasons list, Play opens `/play/`. Home page button "Play now".
- Em dashes removed from site titles and footers.
- No certificate prompt: the launcher never runs certutil. Season 4+ builds get the in-game helper, which adds
  Retrora's certificate to the game's own root list (hook on `CertOpenSystemStoreW`). Verified on 4.5 and 5.21.
