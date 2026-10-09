# Rules

## From the owner

- No comments and no emojis in code. Match the surrounding style.
- No pointless txt files. Delete temp files and scripts when done.
- Never print, log or store credentials, tokens or keys. Do not put them in docs.
- Do not push to GitHub without asking.
- No Remote Play. No "Play on PC" button on `/portal/`. No `play.retrora.org`.
- No em dashes in site text (titles, footers, buttons).
- Flow: home page "Play now" goes to `/portal/`. `/portal/` is login and signup, then the seasons list. Pressing Play on
  a season opens `/play/`. Sign-in happens only on `/portal/`.
- The game runs at `/play/`. There is no `/play/engine/`.
- In the game UI, do not show a controls bar; Esc opens a menu.
- Ask when something is genuinely unclear; otherwise do the work.

## From AGENTS.md (summary, read the file itself)

- Two or more agents can edit at the same time. A file belongs to one lane; see the ownership tables.
  `server/src/og.rs`, `xmpp.rs`, `mcp.rs`, `moderation.rs`, `api.rs`, `auth.rs`, `db.rs`, `src/session.rs`,
  `src/main.rs` are the Claude lane. `src/host_patch.rs`, `detect.rs`, `catalog.rs`, `library.rs`, `download.rs`,
  `extract.rs`, `launch.rs` are the Space Bunny lane. `webport/` and `deploy/site/` are the web lane.
- Re-read a file right before editing it. Edit one function at a time. Never rewrite a file wholesale.
- `HANDOFF.md` is CP1252 and append-only.
- `og.rs` and `host_patch.rs` contain NUL bytes and mixed line endings: splice exact ranges only.
- Only one real game client at a time (it holds 13 ports). Use `tools\machine-lock.ps1` and check with `netstat`, not
  `Get-NetTCPConnection`.
- Never launch a Fortnite build by hand; use the launch tests in `AGENTS.md`.
- Keep both suites green: `cargo test --bin retrora` and `cargo test --manifest-path server\Cargo.toml`.

## Safety

- Kill only processes you started, by PID. Never by image name.
- Back up before any change on the VPS. Production deploys may trigger an approval prompt; that is expected.
- Large downloads from the internet need the owner's yes (filename, source, size).
- Do not look for the pak encryption key.
- Machine-wide changes (certificates, system files) need a yes.

## Shell notes on this machine

- Windows, PowerShell. The tool sandbox cannot spawn shells here; commands need full permissions.
- PowerShell mangles complex quoting inside `ssh "..."`. For multi-line remote scripts, pipe a single-quoted
  here-string into `ssh host "bash -s"`.
