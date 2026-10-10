# The real 1.8.1 client, screen by screen

Captured 2026-10-10 from the Windows 1.8.1 client (`++Fortnite+Release-Cert-CL-3729133`) running on this machine at
1600x900 against the local services, with a fresh account (level 0, no V-Bucks). The owner's rule for `/play/`: copy
these 1:1. Every string below is the client's own; take sizes as fractions of a 1600x900 screen.

The fonts are Burbank Big Condensed Black (headings, prices, LOADING), Burbank Big Regular (button labels on the
mode screen) and Noto Sans (everything else: tabs, body text, settings, chat). All of them are loaded by
`frontend.js` (`FONTS`).

| file | screen | what is on it |
|---|---|---|
| `01-loading.jpg` | first loading screen | `FORT_Load_Atlas` full-bleed (the Founder's art), the yellow `T-Loading-EarlyAccessPlate` top right with "EARLY ACCESS" (this capture is cropped on the right; `21` shows the whole plate) |
| `02-patching.jpg` | patching | the faceted blue background (`M_SGS-Back`: light teal top left to deep blue bottom right, faint white triangle lines), the FORTNITE wordmark centred, "Patching..." in Burbank under it |
| `03-login.jpg` | Login | same background and wordmark (smaller, higher); a 666-wide panel: dark navy title bar with "Login" (Burbank), a light translucent blue body with "Log into your profile to continue!" (blue Noto Sans), EMAIL and PASSWORD fields (grey fills, placeholder text in caps), "Get One-Time Password" (white bold), and below the panel a small "Log In" button (light blue gradient, dark text) |
| `04-message-modal.jpg` | a message dialog | dark navy title bar (title in Burbank), a light grey-blue gradient body with Noto Sans text, "Confirm" button bottom right (light blue gradient, navy text); the whole screen dims to the blue background |
| `05-select-game-mode.jpg` | Select Game Mode | left 55%: the faceted blue; "Signed in as:" (dark, bold) over the name (white); the wordmark; two rows, each a dark translucent label ("SAVE THE WORLD", "BATTLE ROYALE" in Burbank Big Condensed) and a lighter bar with the name ("Save the World", "Battle Royale" in Burbank Big Regular); the hovered mode's description low left ("Fight back against the Storm."). Right: the key art behind a white lightning-bolt edge |
| `06-news-modal.jpg` | NEWS (opens over the lobby, which blurs) | "NEWS" title bar, the body lists each news title then its text, "ESC Close" button bottom right with a key glyph |
| `07-lobby.jpg` | LOBBY | see "The lobby" below |
| `08-locker.jpg` | LOCKER | blue faceted background (no 3D scene); left panel: "LOCKER" header, the banner shield, "Customize Your Look" underlined; then four columns BANNER, OUTFIT, GLIDER, HARVEST TOOL, each a tall card (grey frame, dark gradient fill) with the item's icon |
| `09-item-shop.jpg` | ITEM SHOP | the dark store room background; "WEEKLY ITEMS" with "5 Days" and two large cards; "DAILY ITEMS" with "13:10" and four small cards; each card: rarity colour (purple epic, blue rare), the icon, the name (Burbank), a dark price bar with the V-Bucks icon and the price; a bar at the bottom: "Note: These items are cosmetic only and grant no competitive advantage." |
| `10-season-shop.jpg` | SEASON SHOP | "SEASON PROGRESS" bar with four padlocks, five greyed cards with lock and level ("NEW ITEM!", "Unlocks at level 25", "XXX" price), "SEASON STORE COMING SOON" across in yellow Burbank, the same Note bar |
| `11-stats.jpg` | STATS | "STATISTICS" panel: banner, "Stats Last Recorded" / "Never"; right: SOLO / DUO / SQUAD tabs, three big numbers (WINS, PLACES IN TOP 10, PLACES IN TOP 25), then rows Kills, Matches Played, Time Played ("0 Minutes") |
| `12-leaderboards.jpg` | LEADERBOARDS | "LEADERBOARDS" panel: "Leaderboards reset in", "Next update in", MATCH TYPE "Solo" and FRIENDS ONLY "Off" selectors; right: WINS / PLACED TOP 10 / PLACED TOP 25 tabs, columns RANK, USER, # of Wins, a red "Unable to retrieve leaderboard" row, "No Users to Display" |
| `13-store.jpg` | STORE | five V-Bucks cards across (1000 $9.99, 2800 $24.99, 4200 $34.99, 7500 $59.99, 13500 $99.99), light blue art, name in Burbank, price in yellow; a scroll bar under them |
| `14-main-menu.jpg` | the menu (hamburger) | the top of the screen darkens; four party slots (shields with "+"); a column of buttons "Feedback", "Privacy: Public", "Code of Conduct", "Select Game Mode" and icon buttons (settings gear, info, Epic, power in red); "MAIN MENU" tooltip; "ESC Close" bottom right |
| `15-settings.jpg` .. `19-settings-controller.jpg` | Settings | dark top bar: gear + "Settings", tabs Video, Game, Brightness, Audio, Input, Controller, Live Streaming (the active one on a lighter tab); light blue faceted body; rows of label + control (arrow selectors, button groups with the chosen one pale yellow, blue sliders with the value); "R Restore" and "ESC Back" bottom right |
| `20-matchmaking.jpg` | after Play | the name tag turns green "Ready"; a yellow "Matchmaking" box above Match Type with "Waiting for server..." under it; the Play button becomes "Cancel" |
| `21-match-loading.jpg` | match loading | black left panel cut diagonally: "Solo" small, "Battle Royale" large; three items with hand-drawn circles: "Drop In & Load Up" / "Pick a landing spot and search for gear.", "Stay Inside the Eye of the Storm" / "Deadly clouds are closing in. The Eye will shrink as the storm intensifies.", "Last One Standing Wins" / "There can be only one winner."; "LOADING.." and a thin bar bottom left; right: the BR key art with the EARLY ACCESS plate; a purple band bottom right with a tip ("Explore quickly by building your own stairs and bridges.") |

## The lobby (`07-lobby.jpg`)

- Top bar (dark navy, 67 high): FORTNITE wordmark left on a slanted dark tab; right: a V-Bucks box (V icon, "0", a "+"
  button), a friends box (icon, "0"), the hamburger.
- Tabs centred under it (y 72-102): LOBBY, LOCKER, ITEM SHOP, SEASON SHOP, STATS, LEADERBOARDS, STORE; Noto Sans bold
  caps on grey-blue boxes; the current one yellow with dark text.
- Left panel (x 27-413, y 129-465): "SEASON 1" header (Burbank on a lighter strip, slanted end), the banner shield (grey
  for a new account) with "LEVEL" and a big "0", an XP bar with "0 / 0"; a divider; "REWARDS" with two green-framed
  icons "LVL 10" and "LVL 25"; then "MY DAILY CHALLENGES" header.
- Centre: the 3D lobby. Over the character: a crown, the name (Noto Sans bold, dotted underline), and "Not Ready"
  (red) or "Ready" (green). Three dashed "+" boxes for party slots at the other spots.
- Bottom right: "Match Type" with a selector "Solo" (blue box with arrows), "Squad Fill" with "No Fill", and the big
  "Play" button (pale blue gradient, Noto Sans bold, 330 wide).
- Bottom: a chat line ("[2:45 PM] Global: Joined Battle Royale room"), the chat bar: "Global" and
  `Enter to chat or "/" for options`, a "News" button at the right.
- The scene: `Frontend_Lobby_Halloween` (the client's own log says `ActivateLevel /Game/Maps/UI/Frontend_Lobby_Halloween`),
  seen by the `Frontend_Lobby` camera with its 55 degree field of view; the character on a glowing cyan pad, candles,
  pumpkins, graves, fog, the moon top right, the castle on the hill behind.

## Not captured

The match itself: on this run the client stopped responding right after loading `Athena_Terrain` (the last log lines
are `Divide by zero: ProjectVectorOnToVector` script warnings). That is a Windows 1.8.1 bug to look at, not a web
reference.
