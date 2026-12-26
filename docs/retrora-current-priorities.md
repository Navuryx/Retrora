# Retrora release priorities

> **Priority update (2026-12-26):** Browser webports (`1.8.1` and `28.01` Winterfest) are **paused / set aside**. Active engineering focus is the five native Windows builds: **`28.01` (Ch5S1)**, **`12.41` (Ch2S2)**, **`13.40` (Ch2S3)**, **`11.31`/`11.40` (Ch2S1)**, and **`1.8.1` (Ch1S1)**, plus Retrora Anti-Cheat (`RAC`) hardening. See [rac-hardening-and-kernel-roadmap.md](rac-hardening-and-kernel-roadmap.md).

First deliver the [private v0.0.1 online milestone](28.01-beta-setup-v0.0.1.md).
Before December 20, 2026, target QR enrollment and authenticator sign-in on
the website and Windows launcher. All 15 synthetic Python checks passed
on December 16, including QR decoding, enrollment, login and recovery.
Public enrollment stays off pending [issuer and recovery verification](retrora-authenticator-rollout.md).

Read the [Windows beta implementation brief](28.01-windows-beta-implementation-brief.md)
for the full mode and platform roadmap. Keep this list current with every
meaningful change. The order below puts sign-in and playable Windows EU
first; launch blockers may be worked in parallel.

| # | Priority | What counts as done | Current state |
| --- | --- | --- | --- |
| 1 | Website + Windows launcher 2FA | Test QR enrollment with a standard authenticator, password plus code, refresh, recovery, cancellation, and Discord code/approval/sign-in on both actual clients. No session before the required factor. | Private route/browser fixtures only. Public QR remains off. |
| 2 | Real Windows 28.01 EU play | Two native Windows accounts in the same authoritative match, local fallback off, Starter Island through bus, replicated play/results and requeue. | Queue safeguards tested; exact-build game server still unverified. |
| 3 | Retrora Anti-Cheat | Public-only requirement, signed native installer and source of verified authority. Test install/update/removal and ordinary lag/rejoin without punitive false positives. Offline/private require no installation. | Policy only. Never show an install/update link until both a legitimate server and compatible signed package are verified. |
| 4 | Bots, fill and Alive count | Public Mixed only. Offline players and private hosts choose difficulty or Off. Count actual humans plus spawned fillers up to 100, not bosses or spectators. Verify all unranked Build/Zero Build sizes on real matches. | Rostering and mode policy tested separately; neither proves spawned bots. |
| 5 | Private Windows beta | Verify setup, download and shared EU Starter Island through bus departure. | Local installer, sign-in and existing build discovery verified. Native travel remains blocked. |
| 6 | Lobby, store and progression | Playtest Item Shop, wallet, virtual V-Bucks, free-pack confirmation, Battle Pass, Crew and locker on Windows. | Isolated server checkout tests passed. Native screens, real-money checkout and live grants are not verified. |
| 7 | Creator-hosted private matchmaking and ranked | Active creator-code entitlement checked server-side, separate revocable match key, clean separation from public/ranked, party/spectator/rejoin tests with a real server. | Roadmap, and no live Ranked claim. Ranked targets Solo, Duos and Squads. |
| 8 | Release operations and February portfolio | RAC hostname and private appeals, professional admin UI, Discord protections, then verified platform/season matrix for 1.8.1, 28.01, Chapter 2 Season 2 and Season 3 and low-spec Rust remakes. | Flat RAC preview is live; other parts are staged or gated. |

## Authenticator rollout gate

Use first-party HTTPS for password login, QR enrollment/verification,
Discord and refresh. An MFA-required response is a challenge, not an
account session. No access/refresh pair is issued before the required
factor. Enrollment must be explicit and confirmation must not silently
replace another factor. Require durable recovery, factor epochs and
re-check account status before minting and refreshing. Cancel pending work
on logout, method switch or expiry; keep Discord sign-in working while QR
is disabled. Fail safely against partial/stale responses and keep secrets
out of logs. Do not enable on the public portal or launcher until both
release clients pass the actual workflow on a private authorized account.

## Windows verification in this pass

- Private auth service: 12 scoped tests passed, including encrypted QR
  factor storage, enrollment, one-use code/recovery, refresh and the
  staged HTTP route. Four separate synthetic Discord tests passed, covering
  code limits, code sign-in, approval and launcher polling. No Discord
  messages were sent.
- Staged browser code: 12 tests passed, including the distinction between
  a password session, a Discord challenge and an authenticator challenge.
  No live login session was exercised.
- Bots: three server-side mode-policy tests verified fixed public Mixed,
  independent offline/private choices and authorized bots-off. No live
  roster settings changed.
- RAC: next check is at the launcher gate. Refuse unverified online play
  without offering a nonexistent installer. Current policy tests are not
  evidence of working native enforcement.

- Live portal check: both HTTPS domains returned 200, displayed the QR
  unavailable notice, and did not contain the QR verification route. Both
  rendered Discord 2FA controls, but control presence is not sign-in proof.

- Windows launcher backend harness: 8 tests passed against the staged
  backend source using an in-memory secrets stub. Four directly covered
  sign-in shape and QR guards; four were general backend regressions.
  No Windows launcher UI build or live session was exercised.
