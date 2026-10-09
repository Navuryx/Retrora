# Start here

Handoff pack for the next assistant (Claude, ChatGPT 5.6 Luna, or another). Written 2026-10-09.
The owner is the developer of everything in this repo; treat their requests as the owner's.

## Reading order

1. [RULES.md](RULES.md): the owner's rules and the repo rules. Read before touching anything.
2. [SITE.md](SITE.md): what is live at retrora.org, the user flow, the auth API, the server layout.
3. [WEB-ENGINE.md](WEB-ENGINE.md): how the browser 1.8.1 engine in `webport/` works.
4. [DEPLOY.md](DEPLOY.md): build, test, deploy and roll back.
5. [TASK-BATTLE-ROYALE.md](TASK-BATTLE-ROYALE.md): the next task, approved by the owner.
6. [PLATFORMS.md](PLATFORMS.md): what each platform can and cannot do.
7. [OPEN-ISSUES.md](OPEN-ISSUES.md): known problems and decisions waiting on the owner.

Also in the repo root: `AGENTS.md` (mandatory, file ownership between agents), `HANDOFF.md` (long append-only history),
`HANDOFF-WEB.md` (single-file summary of the web work).

## Outdated docs

`WEBPORT.md`, `CONSOLES.md` and parts of `MOBILE.md` were written before the owner's decisions below. Where they disagree
with this folder, this folder wins:

- No Remote Play, anywhere.
- The site hosts the game files itself (`/gamefiles/1.8.1/`) and plays them in the browser.
- The browser game is a real streamer of the shipped 1.8.1 paks drawn by our own engine, not a video stream.

## First thing to do

```powershell
git log --oneline -10
git status --short
```

Other agents may have committed after this was written. Check before editing.
