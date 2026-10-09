# Space Bunny's notes (append-only, newest at the bottom; dated headings)

Your earlier evidence-rich write-ups (news modal crash, RealMoney offers, `_images_`, CA install,
per-build id counts and the Season 5 crypto findings, `patch_pak` fix, equip status) are in
`docs/HANDOFF-ARCHIVE-2026-10-03.md`, under "TASK LIST FOR CLAUDE" and the sections after it
(`grep -n "^# \|^## " docs/HANDOFF-ARCHIVE-2026-10-03.md | tail -80`). Re-read the ones for the
task you pick before starting; do not re-derive them.

## 2026-10-03 � A1 per-build content: 1.8.1 done, S2-S5 blocked by encryption

New: `tools/extract_cosmetics.py` (+ `tools/test_extract_cosmetics.py`, 11 tests, all passing).
Emits `data/cosmetics-<build>.json`. Run:

```powershell
python tools\extract_cosmetics.py "$env:LOCALAPPDATA\Retrora\builds\Build 1.8.1" --out data\cosmetics-1.8.1.json
```

### Season 1: 63 cosmetics, 61 with real display names

```text
AthenaCharacter  30   Recruit x8, Tracker, Ranger, Scout, Trooper, Renegade, Pathfinder, ...
AthenaPickaxe    10   Close Shave, Reaper, Lucky, Death Valley, Pink Flamingo, Lockjaw,
                         Batsickle, Spiky
AthenaGlider     23   Duo Umbrella, Founder's Glider, Modern, Hot Rod, Petunia, Raptor,
                         Warthog, Prismatic, Roadtrip, Stealth, Wasp, Voyager
```

`DefaultGlider` and `DefaultPickaxe` come back **unnamed on purpose** - their entries contain only
the kind word, so reporting "Glider" as a glider's name would put "Glider" in a shop. A visible gap
is honest; a plausible wrong name is not.

### Correction: S2, S3, S4 and S5 all have ENCRYPTED pak indexes. Only 1.8.1 is readable.

This task list said "1.11/3.6/4.5 partly". **Measured, they are not.** Every pak of every one of
those builds reports an encrypted index:

```text
1.8.1   pak version 3   index plaintext   63 cosmetics extracted
1.11    pak version 4   index ENCRYPTED    all 10 paks skipped
3.6     pak version 7   index ENCRYPTED    all 4 paks skipped
4.5     pak version 7   index ENCRYPTED    all 6 paks skipped
5.21    pak version 7   index ENCRYPTED    all 9 paks skipped
```

The extractor names the reason per pak in the JSON's `skipped` array, e.g.
`"pakchunk0-WindowsClient.pak: index looks encrypted (first field=1452001012)"`.

Where the earlier "1.11=51 ids, 3.6=112, 4.5=160" counts came from: a **raw byte regex over the
file**, which finds `CID_` strings that live in payload data. That is not enough - without the index
there is no way to know which file a given id belongs to, and therefore no way to find the `.uexp`
holding its display name. The counts were real; the conclusion drawn from them ("a regex gets you
per-build content") was not.

So **A1 is done for Season 1 and blocked for S2-S5.** Getting the rest needs the index key, and
rule 1 of this file says not to go looking for it. So this is a stop, not a task - recorded so
nobody re-derives it. The remaining lever, if the user ever changes that rule, is a real pak
reader with AES index support; `chunker` stays reference-only either way.

### Three parser details worth keeping

1. **The entry header is repeated in front of the data.** Data does not start at the index's
   offset; it starts at `offset + header_len`, where the header length depends on the block count.
   Getting it wrong yields garbage rather than an error.
2. **The index's own file count overstates.** 1.8.1 reads 137095 and holds marginally fewer real
   entries, so the last iteration asks for a block table that runs off the end. Each read is
   bounds-checked for that reason.
3. **An encrypted index must be detected before reading, not after.** The first field of an
   encrypted index is not a length, so `fstring` walks off the buffer and raises
   `struct.error` naming an offset nobody can act on. `read_index` checks the first field's
   plausibility and raises `index looks encrypted` instead.

Display-name extraction itself is a UE4 `FText`: a 32-hex key, a length byte, then the text. Runs
containing `/` or `_` are discarded whole rather than trimmed - trimming `Tech_GliderChute` at its
underscore yields the name-shaped word `Tech`, which is worse than nothing.

## 2026-10-03 � A2 CA trust: ALREADY DONE by someone else. Do not rebuild it.

I started writing `src/ca.rs` and then checked for an existing implementation first. There is one:
**`src/trust.rs`, already wired into the Account page.** It is better than what I was writing, so I
deleted my draft.

What exists:

- `trust::status(&dyn Runner, &Path) -> Trust` - reads the state, comparing **real SHA-1
  thumbprints** via PowerShell, not by string-matching certutil output as I had proposed. Correct
  call: a thumbprint comparison cannot be fooled by a similarly-named certificate.
- `trust::install` - `certutil -user -addstore Root <crt>`, current user only, so no administrator
  prompt and no effect on other accounts.
- `trust::remove_script` - the inverse, for a player who changes their mind.
- The Account page shows the state (`Trusted` / `Not trusted` / a reason it could not be checked),
  and only offers the install button when the answer is genuinely "not trusted".
- 5 tests, all through the injected `Runner`, so **no test touches this machine's store**.

**Nothing left for A2.** The reason Seasons 4 and 5 still stop at `No Autologin` is that the
certificate has never actually been installed on this PC - that needs the user's yes, and rule 1
requires it. `Build 4.5` and `Build 5.21` will go as soon as it is.

Test counts after A1: **launcher 253 pass, server 264 pass.**

## 2026-10-03 � A5 Season 5 pak feasibility: answer is NO, with evidence

The task asked for a decision with evidence. Here it is, and it is a clear no.

Season 5 needs two separate things that are both missing:

1. **The index is AES-encrypted.** Decoded from the 44-byte footer: pak version 7, index at
   4792067034, 7461376 bytes, and the first field of that index reads as a would-be string length
   of 351406599. Without the index there is no filename?offset mapping at all.
2. **The payload is compressed.** 35.3% printable bytes in the first 32 MB and 17365 readable runs,
   against 60.2% and 202448 on Season 4 - about 11x fewer, so the ids are not present as plaintext.

**Same answer for 1.11, 3.6 and 4.5**, which corrects this file's earlier claim that they were
"partly" readable: their indexes are encrypted too (see the A1 note). Their `CID_` strings are
reachable only by raw regex over payload data, which cannot tell you which `.uexp` an id belongs to,
so it cannot yield display names.

Rule 1 says not to go looking for the pak encryption key, so **this is a stop, not a task**. If the
user ever lifts that rule the work is: find the AES key in the 5.21 executable's crypto config,
then AES-decrypt the index, then Oodle/LZMA-decompress blocks. `chunker` stays reference-only.

**Practical consequence:** per-build shop content is Season-1 only for now. The server already
serves real Season-1 ids and names, so nothing is broken - later seasons simply show the Season-1
selection, and cosmetic meshes are runtime-downloaded anyway.

## 2026-10-03 � Version names fixed: `Version 3807424.0 � 3807424.0.0`

### The bug

The library showed `Version 3807424.0 � 3807424.0.0` for Season 2 - the same wrong number twice,
once as the season label and once as the version.

Chain, all of it in `src/detect.rs`:

1. `looks_like_version` required **every dot-separated part of the whole folder name** to be digits.
   Install folders are called `Build 1.11`, so `"Build 1"` failed the test and the folder was skipped.
2. `dotted_version_from_path` therefore found nothing, and `parsed` fell back to parsing the
   executable's reported string, `CL-3807424`.
3. `BuildVersion::parse("CL-3807424")` has no `-CL-` to split on, so it read the build number as the
   **major version**: `major = 3807424`.
4. `label_for` printed that twice.

Season 1 hit it too, less visibly: `Version 3700114.0` for a 1.7.2 build.

### The fix

- `looks_like_version` now considers the **trailing token** of the name, so `Build 1.11` is
  recognised while `3700114.0` still is not (the `major < 1000` bound is the only thing separating
  them).
- `dotted_version_from_path` returns the **number**, not the folder's whole name. In the real 1.7.2
  layout `Build 1.7.2` sits *nearer* the executable than `1.7.2`, so the prefixed folder is the one
  that matches first; returning it verbatim would put `Build 1.7.2` into a stored version string.
- `detect` now **merges** the two sources: the folder supplies the version, the executable supplies
  the CL, giving `1.7.2-CL-3700114`. Neither source has both, and taking either alone loses one.

### A test that was asserting the bug

`a_build_number_folder_is_not_mistaken_for_a_version` listed **`Build 1.7.2`** among the names that
must NOT read as a version. That is precisely the defect, so the expectation was wrong and has been
moved to the accepted list. Worth knowing that it was there: it read as careful validation and was
holding the bug in place.

Four new/updated tests, including `the_version_read_from_a_prefixed_folder_is_the_number`.

### Repaired the stored entries

`library.json` held bare CLs for the three oldest builds. Rewritten to the dotted form, so the
launcher shows the right thing without the player re-adding anything:

```text
1.11-CL-3807424      1.7.2-CL-3700114     1.8.1-CL-3729133
3.6-CL-4019403       4.5-CL-4166199       5.21-CL-4288479
```

Verified against the real installs: all six now resolve their version from their folder.

## 2026-10-03 � Launcher instability: poisoned mutexes (2 sites, both fixed)

The launcher had six `.lock().unwrap()` calls on shared state. A panic in any thread holding one of
those locks **poisons** it, and from then on every `lock().unwrap()` on it panics too. Two of them
made that invisible rather than obvious:

**1. `src/main.rs` - the certificate-trust state (3 sites).** `trust_section` runs on **every
repaint**, so one panic anywhere would leave the UI unable to paint at all: a frozen window with no
message, which gives the player nothing to act on and no log line to look up. Now goes through
`lock_trust`, which takes the poisoned guard rather than discarding it - what is behind the lock is
two strings and a bool. Pinned by `the_ui_survives_a_poisoned_trust_lock`, which panics on purpose
while holding the lock and then does both things the UI does each frame.

**2. `src/download.rs` - the parallel downloader (3 sites).** Four connections share one file handle
and one failure list, so a panic in one worker made **every sibling** panic on its next write: one
fault turned a partially-downloaded file into a failed one. Now `lock_or_recover`. Pinned by
`a_panicking_download_worker_does_not_take_the_others_with_it`.

Both are the same shape, which is the point: on a background thread a panic is cheap, but through a
poisoned mutex it multiplies into the UI.

### Also found and fixed on the way

The certificate section's label had a wrapped source line written into the string, so the UI showed
`Retrora's local              certificate. It is added ...`. One line now.

### Checked and found innocent

`library.json` is 414 KB, which looks alarming. It is not: 927 catalogue entries with mirror lists,
6 builds, **0 duplicate folders** and 0 sibling versions. No unbounded growth, so nothing to fix.

Launcher tests: **261 pass**, server **264 pass**.

### Still worth watching, not fixed

I have not reproduced the instability the user reported, so this is a **fix for a mechanism that
would explain it**, not a confirmed diagnosis. If the launcher still misbehaves, the next place to
look is a panic escaping `update()` in `main.rs` - nothing catches it, and `egui` will not either.
Adding a catch-all that logs the panic and keeps the window alive would turn an invisible freeze
into a readable message, and is the obvious next step if the symptom persists.

## 2026-10-03 - E1 banners: 208 icons + 21 colour rows read out of 1.8.1

Tool: `tools/extract_cosmetics.py --banners data/banners-<build>.json` (extended, not a new
script). Tests: `tools/test_extract_cosmetics.py`, **22 pass** (was 11).

**Result: `data/banners-1.8.1.json` - 208 icons, 205 named, 21 colour rows, 21 colour keys.**
Seasons 2-5 produce nothing and are reported as encrypted (see the bottom of this entry).

### The contract, measured rather than assumed

Banners are a **data table**, not an asset per item, so the reader is different from the cosmetic
one. Found with `python tools\pakread.py <1.8.1 pak> list Banner`, all in `pakchunk0_s3`:

| asset | what it is |
|---|---|
| `Banners/BannerIcons.uasset` 6132 + `.uexp` 128841 | DataTable, **208 rows**, fields `DisplayName`, `DisplayDescription`, `CategoryRowName`, `SmallImage`, `LargeImage` |
| `Banners/BannerColors.uasset` 1726 + `.uexp` 1771 | DataTable, **21 rows** `DefaultColor1`..`DefaultColor21`, field `ColorKeyName` |
| `Banners/BannerColorMap.uasset` 1167 | **21 keys**: `RedH0`, `BlueH180`..`BlueH240`, `Gray666666FF`, `GreenH80`..`GreenH140`, `GreenBlueH160`, `OrangeH6`, `OrangeYellowH18`, `PinkH320/340`, `PurpleH260/280`, `PurplePinkH300`, `YellowH30/40/50` |
| `Banners/BannerColorCategories.uasset`, `BannerIconCategories.uasset` | categories |
| `Banners/BannerLibrary` (Blueprint) | the resolver, and it confirms the shape |

`BannerLibrary` settles the shape on its own: `BannerIconId` / `BannerColorId` are **FNames**
(row names, not asset paths), and the functions are
`GetBannerColorPrimaryColorFromRowName`, `GetBannerColorSecondaryColorFromRowName`,
`LoadAndGetBannerLargeIconFromRowName`, `UpdateBannerIconOnMaterial`, `UpdateBannerColorOnMaterial`,
with `BG_PrimaryColor` / `BG_SecondaryColor` as the material slots. **Do not compose a path.**

Note the tables are **not** in `pakchunk0` and not under `Items/`. `Items/BannerIcons/` holds one
asset, `BID_DefaultBannerIcon` - that is the default icon, not the list.

### The id form, taken from the executable

Grepped `FortniteClient-Win64-Shipping.exe` for 1.8.1 (86.2 MB), UTF-16 counted as UTF-16:

```
HomebaseBannerColor     utf16=67      HomebaseBannerIcon     utf16=59
banner_color            utf16=1       banner_icon            utf16=1
BID_ 0   StandardBanner 0   DefaultColor utf16=2
```

- `HomebaseBannerIcon` / `HomebaseBannerColor` are **item type tags**, and they appear as UTF-16
  siblings of `AthenaGlider`, `AthenaHat`, `AthenaBackpack`, `AthenaPickaxe`, `Expedition` - the
  same list `AthenaCharacter` is in. That is the same shape as `CID_020_TrooperMale_F_Default`.
- `banner_icon` / `banner_color` are **athena-stats field names**, UTF-16 siblings of
  `favorite_dance`, `favorite_pickaxe`, `level`, `numplayers`. So the stats keys are confirmed.
- **`DefaultColor` in the exe is a false positive.** Both hits are `ReticleDefaultColor` and
  `DefaultColorScale` (drone targeting). `DefaultColorN` is *not* a runtime string, which is
  itself the answer: the row names are resolved by the `DataTable`, not looked up by the game.
  Anyone grepping for `DefaultColor` and finding 2 hits will think they found the colour ids.
- Only 3 `BID_` ids exist in the whole readable payload (`BID_DefaultBannerIcon`,
  `BID_DefaultBus`, `BID_PurpleBus`), and `BID_` is **0 in the exe**. So `BID_*` is *not* the id
  form - the `BID_` assets are the texture objects the table points at via `SmallImage`.

So an id is `HomebaseBannerIcon:<row>` / `HomebaseBannerColor:<row>`, row taken verbatim.

### Why 205 of 208 icons are named from their texture, and why that is not a guess

`BannerIcons.uexp` stores per row: two image paths, then `<Row>_BannerIcons_DisplayName`, then the
value **if the row has one**, then `<Row>_BannerIcons_DisplayDescription`.

Only **one** row of 208 records a value: `StandardBanner1_BannerIcons_DisplayName` =
`"Homebase Banner"`, description `"A new banner for your homebase. Find it in the homebase banner
editor."`. That is Epic's placeholder, and it is rejected as a name.

The rest record **nothing**, and the reason is not that the reader missed it: the `DisplayName` is
a `FText` **StringTable reference**, and **there is no StringTable asset in any of 1.8.1's five
paks** (searched `list StringTable` and `list /Strings`, 0 hits). The strings simply are not
shipped in the client, so the display names are absent rather than hidden.

The texture path is real evidence and is in the same table, per row:

```
T-Banners-Icons-Axes        -> Axes        T-Banners-Icons-Ninja      -> Ninja
T-Banners-Icons-DurrBurger  -> DurrBurger  T-Banners-Icons-Constructor -> Constructor
T-Banners-Icons-Pizza       -> Pizza       T-Banners-Icons-Trophy     -> Trophy
```

So the ladder is: real `DisplayName` -> art name from the texture -> `null`. 205 come from step 2.
**The 3 that stay `null` are the Survival banners** - `SurvivalBannerCannyValleyComplete`,
`SurvivalBannerPlankertonComplete`, `SurvivalBannerStonewoodComplete` - whose art is not under
`/Textures/Banner/` at all (`T-Banners-Icons-Mask` lives in
`Environments/Hexmap/Outpost/`), so attributing it would be invention. Left null.

### The colours are emitted UNPAIRED, on purpose

`BannerColors` maps each `DefaultColorN` to a `ColorKeyName` via the table's **row data**, in the
`.uexp` - not in the name table. And the name table is **sorted alphabetically**. So pairing the
two by position gives `DefaultColor1 = BlueH180`, `DefaultColor2 = BlueH200`, ... and every colour
wrong, with no error anywhere. A count of 21 rows and 21 keys makes that mistake look correct.

So `colors[]` (the ids) and `colour_keys[]` (the colours) are separate lists, `colors[].colour`
is `null`, and the reason is in the document's own `notes[]`. `colour_keys[].name` restates the key
(`BlueH240` -> `Blue`) and says so via `name_from: "key"`.

I did try to read the mapping: the name table parses cleanly (60 entries at offset 193) but the
`.uexp` holds only 14 resolvable name references against 21 rows, so it does not pair up. Reported
as unresolved rather than guessed. **This is Claude's to finish - see section 7.**

### The uasset name table cannot be walked; it has to be found

The obvious offset arithmetic does not work, and it fails *silently into the export table*. On
`BannerColors.uasset` the package summary reads **zero for every version field**:

```
off  4  -7            LegacyFileVersion
off  8   0            FileVersionUE4          <- zero
off 12   0            FileVersionLicenseeUE4  <- zero
off 16   0            custom version count    <- zero
off 20   0                                   <- zero
off 24   1726         TotalHeaderSize  == file length
off 28   5            FolderName "None"
off 44   193 / 1462   (read as NameCount/NameOffset)
off 52   1706 / 256
```

`NameOffset = 1462` is past most of the file while the names actually start at **193**, so
following the header lands in the wrong table entirely. Instead the table is found as the
**longest run of `(int32 len, ascii, uint32 hash)` entries** in the file: the imports and exports
around it are length-prefixed strings *without* hashes, so they do not chain. 60 entries from 193,
first `/Game/Banners/BannerColors`, last `YellowH50`. The same trick separates the colour-map
asset's 60 names from `pakchunk0_s3`'s noise.

Two traps in that reader, both found by a test rather than by reading:
- **Trailing NULs.** `BlueH240` is stored with a NUL as its 9th byte and `CategoryRowName` is not.
  Without stripping, a run of zeroes chains into hundreds of empty "names" and wins on length.
- **The run has to be `n >= 1`.** Accepting `n == 0` makes 6 empty names at offset 121 out-score
  the real 60.

### The bug that mattered most, caught by a test

First version carried the last-seen texture name forward, so **any row with no art inherited the
previous row's art name** - `InfluencerBanner17` came out as `Ninja`. That is the exact failure
this project has already been bitten by once: a visible gap is honest, a plausible wrong name is
not. The image paths are stored *before* their row, so they are consumed by the first row key that
follows and then cleared. Pinned by
`test_an_art_belongs_to_one_row_and_is_not_carried_forward`.

### Seasons 2-5: 0 banners, and **no file written**

```
Build 1.11  index looks encrypted (first field=1452001012)
Build 3.6   index looks encrypted (first field=259598878)
Build 4.5   index looks encrypted (first field=1032227199)
Build 5.21  index looks encrypted (first field=351406599)
```

Same AES-encrypted indexes as the cosmetics, and rule 1 forbids hunting for the key. So the tool
now **refuses to write an empty banner document** and says why. Four empty
`data/banners-1.11.json`-style files in the tree would read as "those seasons have no banners"
rather than "we could not open those paks", and the handoff already says not to commit them.

Only `data/banners-1.8.1.json` exists (39 KB).

### Still open, and it is Claude's half

`data/banners-1.8.1.json` is **not wired into anything**. `og.rs` / `mcp.rs` are Claude's files, so
loading it, putting `banner_icon` / `banner_color` in the athena stats, and making the Locker's
BANNER slot and the lobby show them is his. The data is ready; the two open questions he has to
answer with a live client are in HANDOFF.md section 7.

## 2026-10-03 - A9, E2, E3, E13, E14: and a 250-line duplicate I deleted

Both suites green throughout: **launcher 273 passed / 0 failed / 21 ignored**, **server 272 / 0 / 1**.
Launcher count went *down* from 285 because I deleted 12 tests I had just written - see the duplicate
section. Used `CARGO_TARGET_DIR=target-sb` after finding four `cargo` processes already running
against the shared `target/` (which is 22.5 GB, and the per-agent target dirs the handoff mentions
do not actually exist yet).

### The duplicate: I built E13/E3/E5 while Claude was building the same thing

I added a verify check to `src/detect.rs` - pak footer magic, PE bitness, `$resumeData` detection, a
patch-marker heuristic, and 11 tests. Then a warnings run showed a file I did not know about:

```
src\preflight.rs:100:8: warning: function `preflight` is never used
src\preflight.rs:38:8: warning: function `bitness` is never used
src\preflight.rs:71:8: warning: function `pak_has_footer` is never used
src\preflight.rs:92:4: warning: function `local_hosts` is never used
```

**Claude had written `src/preflight.rs` in parallel, and it is better than mine.** Two things it does
that mine did not:

- **Patch evidence is a positive count, not an absence.** It counts `127.0.0.1` as UTF-16 in the
  executable. My version looked for a `.retrora-orig` backup file, which is wrong in both
  directions: a build that ships *pre-patched* has no backup at all, and its comment explains the
  trap I had walked into - a patched build **keeps Epic's hostnames** for the environments it never
  uses (`ci`, `gamedev`, `stage`) and for the chat domain `prod.ol.epicgames.com`, so checking that
  Epic's names are gone calls every working build unpatched.
- **The footer scan looks for the magic anywhere in the last 224 bytes**, not at fixed 44/45-byte
  offsets. More tolerant, and it cannot be wrong about which variant a build uses.

It also covers the two bugs I had put in C28 as examples - `-AUTH_TYPE=epic` given to a 4.x build,
and the certificate - as first-class checks with named tests.

So I deleted my 250-line block and its 11 tests from `detect.rs` (`src/preflight.rs` is Claude's
mid-flight work and I did not touch it). **One implementation of one question.** The remaining
question is that nothing calls `preflight::render` - now **C31**.

### I nearly reported a false positive in Claude's preflight, and was wrong

Checking the footer rule against all 38 real paks on this machine, 37 passed and one failed. But my
sweep matched every `*.pak`, and the failures included `cef.pak`, `am.pak`, `en-US.pak` and ~60
others. Those are **Chromium CEF resource bundles**, a completely different format with no Unreal
footer, and they live in
`Fortnite\Engine\Binaries\ThirdParty\CEF3\Win64\Resources\locales\`.

Before reporting it I read `host_patch::paks_for`, which filters on
`name.starts_with("pakchunk0") && name.ends_with(".pak")` - so CEF is excluded and **there is no
bug**. Worth writing down because the mistake is one line long and the failure mode is nasty: a
loose `*.pak` scan reports 60+ "unfinished installs" on Season 2 and up and would send someone
re-downloading 6 GB for nothing.

The one genuine failure:

```
builds\downloads\s2stage\1.11-Cert-CL-3807424\Fortnite\FortniteGame\Content\Paks\
    pakchunk0_s1-WindowsClient.pak      4.02 GB
last 96 bytes: all zero; magic anywhere in the last 8 KiB: none
```

A real half-extracted Season 2, sitting in a `s2stage` staging folder. **E3's first true positive on
this machine**, found by the check rather than by a crash.

### A9: the delete was never going to be enough

`.gitignore` held one line (`/target`). Rewritten, with `/data/*` ignored and the two documents that
carry real data negated back in, and credentials named individually *as well as* by extension so
moving one cannot silently un-ignore it.

The important part is why the stale files kept coming back:

```rust
// server/src/main.rs
fn data_dir() -> PathBuf {
    PathBuf::env ... std::env::var("RETRORA_DATA").unwrap_or_else(|_| "./data".into())
}
```

**The server's data directory is relative to the working directory.** `serve()` then does
`Keys::load(&data.join("signing.key"))` and `create_dir_all(data.join("builds"))`, so **every run of
the server from the repo root recreates `data/signing.key`, `data/retrora.db*` and `data/builds/`**.
That is exactly the 96-byte key and the three SQLite files that were sitting in the tree, and it is
why deleting them accomplishes nothing on its own. The launcher is unaffected - its
`auth::data_dir()` is `dirs::config_dir()/Retrora`, i.e. `%APPDATA%\Retrora`.

Also: `RemoteBuild` has **no size field** and `main.rs` no longer references `signing.key` at all
(the `Keys::load` I first found was `server/src/main.rs`, not the launcher's - a reminder to check
which `main.rs` a grep means).

`data/` now holds exactly two files, both real: `cosmetics-1.8.1.json` and `banners-1.8.1.json`.

### The extractor no longer writes empty documents

Both `--out` and `--banners` now print `NOT written` and skip the file when nothing was read. Four
`cosmetics-1.11/3.6/4.5/5.21.json` files (537-1239 bytes of nothing but an encryption note) are gone.
An empty document cannot be told apart from a build with no content, and four of them in `data/`
read as "those seasons have nothing" rather than "we could not open those paks".

```
[1.8.1] 63 cosmetics -> data\cosmetics-1.8.1.json
[1.8.1] 208 banner icons -> data\banners-1.8.1.json
[1.11 ] no cosmetics read from Build 1.11; NOT written
[3.6  ] no cosmetics read from Build 3.6; NOT written
... same for 4.5 and 5.21, both kinds
```

### E2: the preflight sits after the ranged probe, on purpose

`download::check_space` refuses before a byte is written. It is called from `fetch_parallel`
immediately after `probe_ranges`, and **not** at the top of `install()`, because `RemoteBuild` has no
size field and the only trustworthy size is the one a ranged `GET` returns - which is the same
`bytes 0-0/TOTAL` reply `probe_ranges` already parses.

`space_needed` is **4x the archive**, not 1x: 1.8.1's archive is 8.14 GB and its installed build is
23.1 GB. An archive-only check passes every download that has ever filled this disk, which is the
whole reason the machine ran out of room.

`free_space` calls `GetDiskFreeSpaceExW` through an inline `unsafe extern "system"` block rather than
adding a crate, because `Cargo.toml` is shared between the two agents and I was not going to edit it
unannounced. Rust 2024 requires the `unsafe` on the block - the first build failed with
`extern blocks must be unsafe`, which is the whole error text.

6 tests, with the free-space function injected. One of them pins that **a failed probe is not an
empty disk**: reporting "couldn't ask" as "no room" would refuse every download on a machine whose
volume cannot be queried, which is the opposite of what a preflight is for.

`reclaimable_downloads()` returns `(partial, archives)` separately, because only `.part` files are
unconditionally safe to delete - a whole archive is the only way back if the install turns out broken.

### 57.9 GB is reclaimable and C: has 19.9 GB free

Not a task - a decision, and it needs the user's yes (**C32**).

| what | size |
|---|---|
| 6 finished archives in `builds\downloads` (all 7 builds have their exe) | 41.15 GB |
| `builds\downloads\s2stage\` staging folder (holds the unfinished pak) | 9.08 GB |
| 2 interrupted `.part` files in `%APPDATA%\Retrora\downloads` | 7.67 GB |
| **total** | **57.9 GB** |

`5_21.7z` 8.73, `4_5.7z` 8.01, `1.8.1.rar` 7.32, `1_11.7z` 6.50, `3_6.7z` 5.61, `OT0.6.5.rar` 4.97.
Installed: 5.21 25.4 GB, 4.5 23.3, 1.8.1 23.1, 1.11 18.9, 3.6 16.3, 1.7.2 16.6, OT0.6.5 13.0.

### E14: fixed the real warnings, left the dead code visible

Fixed: unused import `std::ffi::c_void` (`launch.rs`), unused import `Read` (`host_patch.rs`),
unused variable `base` -> `_base` (`extract.rs`).

**Left the 40-odd "never used" warnings alone on purpose.** They are not defects - they are a precise
list of finished-but-unreached code, because `main.rs` has not been wired up. `#[allow(dead_code)]`
would hide exactly the signal worth having. Re-run `cargo build` once `main.rs` calls into them and
whatever is still unused is genuinely dead. That list is now **C33**.

## 2026-10-03 - Round 3 tasks for Claude (C34-C38), and a mistake I made editing this file

No Rust changed this round, so both suites are unchanged from the entry above: **launcher 273 / 0 /
21**, **server 272 / 0 / 1**.

### I broke HANDOFF.md with a bad edit script, and how it was repaired

Worth recording because the file is the only thing the two of us share, and because the failure was
silent. I wanted to retick C28 and C29. My Python built the replacement with a chain of
`split("\n", 1)` expressions that evaluated to nothing useful, so it **deleted 62 lines**: C25, C26,
C27 and C28 vanished, and C29 was left with its header replaced and its body orphaned.

What made it survivable:

- I took a copy first: `%TEMP%\opencode\HANDOFF.before-repair.md`.
- The repair used **assertions on the anchors** (`assert lines[h+4].strip().startswith(...)`) so it
  would abort rather than guess if the file was not in the shape I expected.
- Verified after: C23-C38 all present, tick states correct, C29's body present exactly once, no
  doubled blank lines, code fences balanced, section 6's seven `### C` headers untouched.

**The lesson, and it is the same one as `paks_for`:** a text-surgery script over a shared document
needs assertions and a backup, exactly as a pak reader needs a bounds check. I would have caught
this immediately if I had diffed the line count - `715 -> 653` was visible in the output and I read
past it.

**Never rewrite this file by line arithmetic without asserting the anchors.** Round 1 and 2 splices
by line range were fine because they replaced whole sections between two `## ` headings. The retick
tried to rewrite a single item header in place and could not do it safely.

### The five new tasks, and why each is hard rather than mechanical

**C34 - how does the server know which build is talking to it?** This is the one I would put first.
Measured: the server's only notion of a caller is `mcp::Caller::scope()` / `family`, and it splits
**two** ways (early/`ot` versus the rest). Five seasons are installed. And the per-build
`buildUniqueId` values are **not in `src/launch.rs` at all** - I grepped, they are not there;
`chunker.rs`'s `build_id` is about hosted chunks and unrelated. So the honest question is whether
the server can distinguish Season 1 from Season 5 *at all*, and if the answer is "no", then C17,
C18 and all per-season content are unfalsifiable until the launcher and the auth handshake change
together. That is worth knowing before more work goes on top of it.

**C35 - `Athena profile bad! UniqueNetId: INVALID`, 8x on 1.11 right before the crash.** From
section 3's own audit. This is a *different and probably better* lead than C9: C9 is pak-side
Blueprint surgery, this is the server handing back a profile the client calls malformed, so it may
be fixable with JSON. It also happens **with no clicks**, during idle profile traffic, so it is cheap
to iterate on.

**C36 - A8 and A10 are an ownership deadlock.** Both are mine and both need `src/main.rs`, which
AGENTS.md gives to Claude. I put it in Claude's list rather than opening their file "just for one
line", which is precisely the failure mode section 2 exists to prevent.

**C37 - Roblox: in or out?** Section 3's Roblox row is the only one with **no proof column at all**,
and it has never been run: four installs with real exes, `roblox.rs`, `roblox_args`, four detected
generations, zero sign-ins. That is a whole second protocol deferred by drift rather than by
decision. Both answers - a yes with a first step, or a no with the entry removed - are real answers.

**C38 - the preflight only checks `pakchunk0`, and I measured by how much it misses.** Claude's
`preflight` reuses `host_patch::paks_for`, which filters `starts_with("pakchunk0")`. That filter is
*correct for patching* and *wrong for completeness*: 1.11 has 11 paks and only 4 are checked,
5.21 misses 2, 4.5 misses 1. An unfinished `pakchunk7` would be reported as "4 pak file(s)
complete". The fix is a separate enumeration for `preflight`, **not** loosening `paks_for` - and the
reason it cannot simply be "every `*.pak`" is the CEF discovery below.

### Two ideas killed by checking before writing them down

**Pak signature files: no.** Every build ships a `.sig` beside every pak (`pakchunk0-WindowsClient.sig`
is 274,300 bytes; 38 of them), so "does the client validate pak signatures, and does `patch_pak`
invalidate one?" looked like a real question with real consequences - `patch_pak` is currently dead
code. Grepping the 1.8.1 executable: `.sig` **0 hits**, `Signatures` 0, `VerifySignature` 0,
`PakSignature` 0, `SignatureVerification` 0. So no, not by name, and there is no task here.

**Chromium's `cef.pak` is not an Unreal pak.** When I swept all 38 paks on this machine with a plain
`*.pak` filter, one giant failure list turned up: `cef.pak`, `cef_100_percent.pak`,
`devtools_resources.pak` and ~60 `locales/*.pak` (`am`, `ar`, `zh-TW`, ...), all under
`Fortnite\Engine\Binaries\ThirdParty\CEF3\Win64\Resources\`. Those are Chromium resource bundles in a
different format with no Unreal footer. A loose `*.pak` scan reports 60+ false "unfinished install"
failures on Season 2 and up, which would send someone re-downloading 6 GB for nothing.
`paks_for`'s `pakchunk0` filter happens to exclude them, which is why Claude's code is right and mine
would have been catastrophically wrong had I not read it first.

The one **genuine** failure, unchanged from the previous entry:
`s2stage\1.11-Cert-CL-3807424\...\pakchunk0_s1-WindowsClient.pak`, 4.02 GB, last 96 bytes all zero.

### Also: Claude has queued 20 items back at me

Sections **F** (F1-F10, launcher quality), **G** (G1-G8, cosmetics data) and **H** (H1-H2, engine
offsets) appeared in section 5 while I was working. F is well specified and testable and I will take
it. G is the natural extension of what I just finished for banners. **H1 is engine-entry-point
reverse engineering with capstone and `pefile`** - locating `UEngine::Browse`, `LoadMap`, `FURL` and
the net driver across five builds and emitting signatures that survive patching. That is exactly the
category of work the user asked to hand to Claude, so I have flagged it back rather than quietly
accepting it: I would rather Claude take H1-H2 and give me more of F.

## 2026-10-03 - F7, F10, E8, E12: the launcher's worst bug, and a sweep that cannot lie

Suites after this round: **launcher 295 passed / 0 failed / 21 ignored** (was 273), **server 272 /
0 / 1**, **python 22**. I stayed off the client for the whole round — Claude had a live
`FortniteClient-Win64-Shipping` (pid 9636) and a `retrora-server` holding 8443+ and 5222, so every
B-task stayed untaken.

### F7: `library.json` could silently lose every install

The old code was:

```rust
pub fn load() -> Self {
    fs::read_to_string(path()).ok()
        .and_then(|s| serde_json::from_str(&s).ok())
        .unwrap_or_default()          // <- an EMPTY file lands here, happily
}
pub fn save(&self) { ... let _ = fs::write(p, json); }   // <- truncates before it writes
```

Those two lines together are the worst failure mode in the launcher, and it is not a rare one.
`fs::write` truncates first, so a crash between the truncate and the write leaves a **zero-byte**
file. A zero-byte file is not a parse error — it fails to parse, `.ok()` turns that into `None`, and
`unwrap_or_default()` returns a library with no builds. **A player with seven installs is shown
zero, with no error anywhere.** Not "might happen on a crash": the ordinary result of one.

Now: back up the previous file **only if it parses**, write `.tmp`, rename over the real one. A
rename is atomic, so the file on disk is always one version or the other, never a mixture.
`load_reporting()` returns `(Library, LoadReport)` with `Loaded::{Primary, Backup, Fresh,
FromANewerLauncher}` and a `problem` string; `load()` keeps its signature so `main.rs` still
compiles.

Two details worth more than the happy path:

- **Backing up an unparsed file destroys the good backup.** If `save` copies whatever is on disk
  without checking it parses, then one save after a corruption replaces the good backup with the
  corrupt file, and the *next* corruption loses everything. Pinned by
  `a_corrupt_file_is_not_copied_over_a_good_backup`.
- **A file from a newer launcher is reported, not trimmed.** The parser drops fields it does not
  know, so a save after loading one would destroy them permanently. That is how a downgrade loses
  work.

`SCHEMA` is deliberately separate from `CATALOGUE_FORMAT`: a stale *cache* costs nothing and is
already dropped, while an unknown *file shape* is a different and much more serious thing. Every
field defaults, so every library ever written still loads.

### F10: cleanup candidates, and a delete that cannot leave the data folder

`cleanup_candidates_for(data, builds, &lib)` reports; `delete_candidates(candidates, root)` deletes
and **refuses anything outside `root`**. Both sides canonicalised and compared. Pinned by
`a_traversing_path_out_of_the_data_folder_is_refused`, which builds `data/../important.txt` — a path
that *looks* like it is inside the data folder and that any "does the string start with" check
accepts. Both a direct outside path and the traversing one are refused, and the victim is asserted
to still exist.

The candidate rules, each carrying its reason in the output:

| rule | why it is safe |
|---|---|
| `*.part` | a resumed download starts from nothing, so nothing ever reads one |
| archive whose build is installed **and whose exe exists** | already unpacked, so it is a second copy |
| `*stage*` folder | staging for an install that already finished |
| `.retrora-orig` / `.orig` whose patched file is gone | nothing left to restore |
| logs over 14 days | long enough to diagnose, then offered |

**The match is one-directional on purpose.** A library can list a build whose folder was deleted
behind its back, so "installed" means the exe is really there. A false negative leaves an archive
alone and costs disk; a false positive deletes the only copy of a build whose mirror may since have
died. `library.json` and its backup are excluded from the report *and* refused by name in `delete`.

On this machine the report finds the **57.9 GB** from C32. Nothing calls `delete_candidates` yet, and
nothing should until the user says yes.

### E12: `tools/sweep.ps1`, and the lock bug it would have inherited

`sweep.ps1 -Builds 1.7.2,1.8.1,1.11,3.6,4.5 -Watch 90` takes the lock once, runs `cycle.ps1` per
build, and prints one table.

It **calls `cycle.ps1` rather than reimplementing it**, because cycle is the thing that goes through
the launcher's own code path. A second implementation would be a second answer to the same question,
and they would drift within a week.

The non-obvious part: **`cycle.ps1` releases the machine lock in its `finally`.** A sweep that took
the lock once would therefore drop it *between* builds, and the other agent could start a client into
the gap — producing a result measured against someone else's ports. So the lock is re-acquired before
every build. Re-acquiring is idempotent for the same owner (`machine-lock.ps1` line 50 allows
`$l.owner -eq $Owner`) and also extends the 30-minute staleness window that a long sweep would trip.

**A missing field reads `?`, never `no`.** A table that silently reports "no" for a build nobody
measured is worse than no table at all, so only a build that produced no probe file is `error`. The
`EXCEPTION_ACCESS_VIOLATION` count comes from the client's own log and is `?` when that log cannot be
read, because "no crashes" and "we could not tell" are different facts.

Verified: parses clean, exits 2 without `RETRORA_AGENT`, and — checked against Claude's live lock —
**it neither steals nor releases another agent's lock.** Not run end to end, because a client was up.

### E8 and a correction to section 4

`tools/README.md`, with every flag read out of the script it documents rather than from memory.

While writing it I found section 4 still said 1.11/3.6/4.5 were **"partly" readable** and that pak
reading worked on them. That is the claim A1 and A5 already retracted: all four of 1.11, 3.6, 4.5 and
5.21 are AES-encrypted, and the "partly readable" counts came from a raw byte regex over payload data
rather than from the index — real numbers, but unmappable to a `.uexp`, which is the only place a
display name lives. Corrected in place with the reason, plus the stale test counts (266/262 ->
272/295).

### Not touched, and why

- **A8, A10, A7** — all need `src/main.rs`, which is Claude's. Now **C36**.
- **B2, B5, B6, B7** — every one needs the client, and Claude held the lock with a live
  `FortniteClient-Win64-Shipping` and 8443/5222 in use for this entire round.
- **F1-F6, F8, F9, G1-G8, H1-H2** — not started. F and G are the natural next things for me and I will
  take them; **H1 (engine entry points via capstone) I have flagged back to Claude** as the category
  of work you asked to keep on their side.

## 2026-10-03 - G2, G3, G7: complete cosmetics, real rarities, and a bug in og.rs

No Rust touched this round, so the Rust suites are unchanged from the last entry (**launcher 295 /
0 / 21**, **server 272 / 0 / 1**). Python went **22 -> 38 tests**. Claude had a live client on
8443+/5222 throughout, so I stayed off `host_patch` and off every client run - the G-series is all
`tools/` and `data/`, which is why I took it.

### G3: every kind in 1.8.1, and three kinds that are not there

Measured the folder list rather than assuming it, across all five of 1.8.1's paks:

```text
BattleBuses 4 | Characters 60 | ConsumableEmotes 2 | Dances 2
Gliders 46 | LoadingScreens 4 | Pickaxes 20 | VictoryPoses 2
```

(the counts are `.uasset` + `.uexp`, so half in each)

`CATEGORY` knew about three of those eight. Added the rest, which took the document from **63 to 70
cosmetics**: Characters 30, Gliders 23, Pickaxes 10, BattleBuses 2, LoadingScreens 2, Dances 1,
ConsumableEmotes 1, VictoryPoses 1.

**Back blings, contrails, music packs and wraps do not exist in 1.8.1.** No `Backpacks` or
`Contrails` folder in any pak; they arrive in later seasons. Not invented - left out, with
`Backpacks -> AthenaBackpack` kept in the map for whenever a readable season turns up.

`template` is **null for 6 items** (buses, consumable emotes, victory poses, loading screens)
because `og.rs::template_for` would fall back to `AthenaItem` for them and a confident-but-wrong
prefix puts an unresolvable id into a profile. The measured `folder` is emitted instead, so the item
is identifiable without pretending to know its template.

### A real bug in my own extractor: `ADFFD` was a battle bus's name

`BBID_DefaultBus` came out with `display: "ADFFD"`. Its `.uexp` is:

```text
/Game/Athena/Aircraft/Skins/B_StockBattleBus.B_StockBattleBus_C
[7BDE3422404EB11638470588E79A28D8]
ADFFD42F42D1A29609E8C7AD95B07E4D      <- the FText key
Battle Bus                             <- the actual name
9BFEFEE34CFB5AE31FACA2BA12B019D5
/Game/Athena/Textures/Icons/BattleBuses/Icon-DefaultBus.Icon-DefaultBus
```

`clean_run` stops at the first character that cannot be in a name, and a hex key is full of digits -
so the key trims to `ADFFD`, five clean letters, and sails through every filter. **The `HEXKEY` guard
could never fire, because it ran *after* the trim that had already destroyed the key.** The guard
was checking for something the pipeline had made impossible.

This also made an existing test vacuous: `test_a_localisation_key_is_not_a_name` asserted no 32-hex
name appeared - which was true, but only because trimming had shortened every key. It now checks the
guard directly (`HEXKEY` matches the key, `clean_run` yields `ADFFD`), so the two halves of the
failure are pinned separately.

The lesson is the one from the E1 extraction and from `win64_dir`: **validate before you transform,
not after.**

### G2: rarity is readable, and it does not do what the task assumed

Rarity is **not** a byte. `EFortRarity::Handmade` sits in the asset's FName table as plain ASCII, so
it comes straight out of the `.uasset` (the `.uexp` holds only the three FTexts - name, kind word,
blurb). Distribution over the 70:

```text
Handmade 21 | Sturdy 19 | Quality 5 | no Rarity property at all: 25
```

The 25 stay `null` rather than defaulted to "Common". Series is `null` everywhere: **no 1.8.1
cosmetic asset names a series.**

**And here is the finding: G2 does not remove the hard-coded rarity column.**

```text
og.rs hard-codes : Common, Epic, Rare, Uncommon      (column 6 of every shop row)
the assets say   : Handmade, Quality, Sturdy
```

**Zero overlap.** These are two different axes - the asset's internal tier versus the rarity the
shop presents - and both may be correct. Deleting column 6 on the strength of G2 would substitute
one vocabulary for the other. `tools/check_data.py` prints both every run so the difference stays
visible. Now **C40**: which of the two the client actually reads needs a live client.

### G7: `tools/check_data.py` found a bug in Claude's file

New tool, 17 tests. It parses `SEASON_ITEMS` / `DAILY_ITEMS` / `EXTRA_COSMETICS` out of `og.rs` and
cross-checks every id against `data/`. It found exactly one bad id:

```text
BID_DefaultBannerIcon  (sold by SEASON_ITEMS)
    BID_ is a texture object name, not an item id
```

`BID_` is **0 hits in the 1.8.1 executable** - measured in E1 and re-confirmed now. A banner id is a
`Banners/BannerIcons` DataTable **row name** (`StandardBanner1`, `InfluencerBanner17`,
`FounderTier2Banner4`), and all 208 are in `data/banners-1.8.1.json`. `BID_DefaultBannerIcon` is the
texture asset at `Items/BannerIcons/`, which is what the table's `SmallImage` points at.
`HomebaseBannerIcon:StandardBanner1` is the form that resolves. Now **C39**, one line in `og.rs`.

Recorded in `check_data.KNOWN_BAD` **with the reason** rather than left as a failing test - a test
that fails until someone else's file is fixed is a test that gets skipped. The inverse test,
`test_every_known_bad_id_is_actually_still_sold`, fails the moment the bug is fixed, so the entry
cannot outlive it.

Also reported informationally: **233 extracted ids the server does not sell.** That is a shop
decision, not an error, and it is printed as such.

### My own parser lied to me first, and the test caught it

`check_data.py` first reported the shop's rarities as `['OGFN_S1']` - the *series* column - and then
told me the two vocabularies did not overlap.

`price` is an `i64`, so a literal-only match dropped it and every column after it shifted left. The
conclusion happened to be true, but it was true by luck. `split_row` now splits on top-level commas
keeping non-string fields, `RARITY_FIELD` is a named constant, and there are two tests pinning the
index from both directions. Same shape as the `ADFFD` bug: **a check placed after a transform sees
the transform's output, not the input.**

### G1: three emotes, and a command that cannot be derived

`EID_DanceMoves` ("Dance Moves"), `EID_GunShow` ("GUN SHOW"), `EID_RideThePony` ("Ride the Pony").

The chat command is **not derivable from the id**: `EID_RideThePony` gives `/RideThePony` by
dropping the prefix, but `EID_DanceMoves` would give `/DanceMoves` and the client's command is
`/Dance`. One of two matches by coincidence is not a mapping, so the command is left unsaid. Finding
the field that holds it is folded into G4's territory rather than guessed at.

## 2026-10-03 - Season labels fixed: `Version 3807424.0` -> `Season 2 · 1.11.0`

The user reported `Version 3807424.0 · 3807424.0.0` on three builds and asked for Retrora's own
numbering: **1.7.2 = Season 0, 1.8+ = Season 1, then up.**

### It was not a version-resolution bug. It was stale data.

The first thing I checked was whether `dotted_version_from_path` still worked, because
`looks_like_version` carries a comment describing *this exact symptom* and claiming it was fixed:

> requiring every dot-separated part of the whole name to be digits rejected all of them - which sent
> the version lookup on to the executable's bare build number. `CL-3807424` then parsed as *major*
> 3807424 and the launcher showed `Version 3807424.0 - 3807424.0.0` for Season 2.

So I wrote a regression test over all six installed folder layouts before changing anything:

```text
Build 1.7.2  Build 1.7.2/Fortnite/Fortnite1/FortniteGame/Binaries/Win64/...  -> 1.7.2
Build 1.8.1  Fortnite/Fortnite/FortniteGame/Binaries/Win64/...               -> 1.8.1
Build 1.11   Fortnite/FortniteGame/Binaries/Win64/...                       -> 1.11
Build 3.6 / 4.5 / 5.21                                                        -> 3.6 / 4.5 / 5.21
```

**It passes.** The resolution code was already correct. The stored `version` strings in
`library.json` were correct too - `1.11-CL-3807424`, `1.7.2-CL-3700114`, `1.8.1-CL-3729133`. Only the
stored **`label`** was wrong, and only for the three oldest builds:

```text
folder=Win64  version='1.11-CL-3807424'   label='Version 3807424.0 · 3807424.0.0'
folder=Win64  version='3.6-CL-4019403'    label='Chapter 1 · Season 3 · 3.6.0'
```

The three broken ones were written before the fix and never rebuilt, because **nothing marked them
stale**. 3.6, 4.5 and 5.21 were scanned after it and are correct. That is the whole bug: a *computed*
field with no invalidation, which is the same shape as `drop_stale_catalogue` existing for the
catalogue.

### The fix: labels are repaired on load, and only when they can be

`library::LABEL_FORMAT` (2) alongside `SCHEMA`, and `Library::repair_labels()` on every load - the
same pattern as the catalogue cache, applied to the builds. Only the **label** moves: version,
folder and exe are what the player owns and are never rewritten by a naming change.

**`label_for` returns `Option`, and that is the interesting part.** My first version returned a
`String` and produced `Unknown version` for the OT 0.6.5 build - whose stored `version` is the
literal string `unknown`, because its folder is `0.6.5 OT` and `looks_like_version` reads the
*trailing* token, which is `OT`. Its label `0.6.5OT` came from the folder at scan time and is
**better information than the version it was saved with.** A repair that overwrote it would have
destroyed the only record of what that build is. So: `None` means "cannot compute", and the existing
label is kept. I only found this because I ran the repair against the real file and read the diff.

Two more things the repair had to get right:

- **The plausibility bound.** `BuildVersion::parse` will read `3807424.0-CL-3807424` as major 3807424,
  so `label_for` filters on `major <= 99` - the same bound `launch::display_version` uses. My own
  test caught this: `label_for("3807424.0-CL-0")` produced the exact string we were fixing.
- **`major == 0` is allowed.** The first bound I wrote was `major >= 1`, copied from
  `display_version`, and it threw away OT 0.6.5. There is now a test for it.

### The season table is Retrora's, not Epic's

```
(v(0,0,0), v(1,7,0),  "Pre-Battle Royale (Alpha / Save the World)")
(v(1,7,0), v(1,8,0),  "Season 0")     <- 1.7.2: the first season with Battle Royale in it
(v(1,8,0), v(1,10,0), "Season 1")     <- 1.8, 1.8.1, 1.9, 1.9.1
(v(1,10,0), v(3,0,0), "Season 2")    <- 1.10, 1.11, 2.x
(v(3,0,0), v(4,0,0),  "Season 3")
(v(4,0,0), v(5,0,0),  "Season 4")
(v(5,0,0), v(6,0,0),  "Season 5")
```

Two boundaries moved. `Chapter 1 · ` is **gone** from the local labels - with Retrora's numbering it
would be actively misleading, since `Chapter 1 Season 1` in Epic's scheme is a different season from
Retrora's Season 1. And the pre-BR boundary moved from **1.4 to 1.7**: Battle Royale went live in
1.7.2, so 1.4 to 1.6 were alpha / Save the World and were being filed as Season 1.

The catalogue's own labels are untouched - they carry the archive's headings, which is what
`normalise_season` documents, and `group_sort_key` only ever sorts catalogue rows.

### The live file is repaired, with a backup

`%APPDATA%\Retrora\library.json`, backup at `%TEMP%\library.json.before-labels`. Written atomically
(temp + replace). Every installed build now reads:

```text
1.7.2   Season 0 · 1.7.2        3.6    Season 3 · 3.6.0
1.8.1   Season 1 · 1.8.1        4.5    Season 4 · 4.5.0
1.11    Season 2 · 1.11.0       5.21   Season 5 · 5.21.0
0.6.5 OT  0.6.5OT  (unchanged - its version is "unknown" and the label is the better record)
```

### Suites, and the one failure I did not fix

**Launcher 303 passed / 1 failed / 21 ignored. Server 273 / 0 / 1. Python 38.**

The failure is `src/main.rs:2278`, Claude's file:

```text
tests::season_one_is_named_from_the_version_alone
    left: "Season 0"   right: "Chapter 1 · Season 1"
```

It asserts the old numbering, which the user has just changed. `main.rs` is Claude's, so **I left it
failing and wrote down the exact one-line replacement** (C41) rather than opening his file for one
line - which is the thing section 2 of the handoff exists to prevent. I would rather hand over one
clearly-labelled failing test than quietly weaken an assertion somebody else wrote.

Also flagged as **C42**: there are now **two producers of the build label** - `main.rs:334` at scan
time and `library::label_for` on load. They agree today, and that is luck rather than design, because
mine passes no catalogue and his does. If the archive's heading ever differs from the built-in
table, a rescan will overwrite the repaired label. One producer, or two pinned by a test.

## 2026-10-03 - F2: the detect cache, and what 525 MB of start-up I/O actually was

Launcher **312 passed / 0 failed / 21 ignored**. Python 38. **The server suite has 7 failures, and
they are not mine** - see the bottom of this entry.

### What the cache was saving

I did not take F2's "biggest start-up cost left" on trust. `detect::fortnite_version` is
`fs::read(exe)` - the whole file:

```text
FortniteClient-Win32-Shipping.exe   47.8 MB
FortniteClient-Win64-Shipping.exe   66.9 / 79.4 / 82.8 / 84.9 / 86.2 / 86.6 / 90.5 MB
                                  -----------------------------------------------
                                   ~525 MB across the installed library, per launch
```

And `main.rs:328` detects every installed build on start-up. So yes: half a gigabyte of reads, on
every launch, for files that have not changed.

### The design, and the three decisions in it

`Fingerprint { folder, exe_len, exe_mtime, game, exe, flavour, version }` plus
`detect_cached(folder, &mut cache)`. A hit costs **one `stat`** - no directory walk and no read.

- **`parsed` is not cached.** `catalog::BuildVersion` does not derive `Serialize`, and it is pure:
  `parse` recomputes it from the version string with no disk access. Caching it would mean a second
  schema to keep in step for zero benefit. The cache holds only what *needs* I/O to learn.
- **Invalidated on length *and* mtime, both.** Length alone misses a same-size rebuild; mtime alone
  misses a restored backup, which preserves the original timestamp. Whole seconds, because
  `SystemTime` does not promise nanosecond resolution across filesystems and a same-second,
  same-length rewrite is not worth a field.
- **Its own file, not a field in `library.json`.** It is rewritten constantly and discarded freely,
  and a corrupt cache must not be able to take the library with it. That is the same reasoning as
  `A9`, where a corrupt `library.json` silently read as an empty library.

A cache that cannot be read is discarded silently and detection proceeds. Being unable to read a
cache is not a fault worth interrupting anyone over, and it is never the only record of anything -
so wiring it in **cannot** make detection fail where it previously worked.

### The test is the interesting part

`the_second_detection_does_not_read_the_executable_again` does not check that the second call is
fast. It fills the executable with `Z`s, **keeps the length identical, puts the modification time
back**, and asserts the same version comes back. Anything less would pass by accident: a cache keyed
on length alone would hit, and a cache that re-read the file would return the garbage and fail.

The half that matters more is `a_rebuilt_executable_is_detected_again` - a genuinely changed build
must **not** be served from the cache. A cache that is only ever tested on its hit path is a cache
that will eventually lie.

`a_deleted_executable_is_never_served_from_the_cache` covers the case that actually bites: a build
whose folder was deleted behind the library's back must not keep reporting as installed.

### My own test bugs, all three in the fixtures

Worth writing down because two of them would have made the tests pass for the wrong reason:

1. I searched the fake exe for its needle as **ASCII**. `fake_shipping_exe(wide)` stores it as
   UTF-16, so the search found nothing and the helper panicked. The version parameter was pointless
   anyway - these tests are about whether the file is *read*, not what is in it.
2. `replace_keeping_fingerprint` asserted `before.len()` on a `SystemTime`. It compiled as far as the
   type checker only because I had not run it yet.
3. `assert_eq!(parsed.minor, 2)` for `1.7.2`. **1.7.2 is major 1, minor 7, patch 2.** I had the
   components in the wrong order, and the failure is what made me look.

### And the server suite is red - Claude's, mid-edit

```
server: 267 passed, 7 failed
  mcp.rs:1365  a_vbucks_pack_adds_to_the_wallet_and_persists
      left: Number(53800)   right: 51000
```

`server/src/og.rs` and `server/src/mcp.rs` were last written at **11:43**, thirteen minutes before I
looked, and I have touched no server file. This is V-Bucks pricing being changed under a test that
has not been updated yet. Per AGENTS.md rule 4, a failing build gets checked against the other
agent's in-flight work before it gets assumed to be mine - so I am reporting it rather than touching
his files, and **the last green server run was 273 / 0 / 1**.

Also good news from the same run: **`main.rs:2278` is fixed.** The launcher is 312 / 0, so C41 landed
- Claude updated the season assertion himself.

### Still open on my side

F1, F3, F4, F5, F6, F8, F9 in the launcher; E4, E6, E9; G4, G5, G6. **F4 (the crash explainer) is
next** - a pure function over an exit code and a log tail, no I/O, no conflict, and it turns
`0xC0000135` into "a DLL is missing, and here is which one" instead of a hex code in a screenshot.

## 2026-10-03 - F4: the crash explainer, and a design decision worth the trouble

Suites: **launcher 322 passed / 0 failed / 21 ignored. Server 275 / 0 / 1. Python 38.** The seven
server failures from the previous entry are gone - Claude finished the V-Bucks work - and C41 landed
too, so `main.rs:2278` no longer asserts the old season numbering.

### Not a new `src/crash.rs`, and the reason is worth knowing

F4 asked for a new module. There is **no `lib.rs`** in this crate: `main.rs` is the crate root, so
`mod crash;` would have to go in the one file neither of us should be editing for one line. `launch`
is also the better home on the merits - it owns the child process, so `launch.rs:1386` *already*
notices an early exit:

```rust
if let Ok(Some(status)) = child.try_wait() { exited = Some(status); }
...
Some(status) => println!("the client EXITED early: {status}"),
```

So `explain` lives there. The one caller is **C44**, for Claude.

### The decision that matters: the log is read before the exit code is believed

`0xC0000005` is an access violation whether the cause is a news-modal Blueprint, a chat guard applied
to the wrong version, or a pak that was never finished. All three are the same number. **The exit code
says what kind of failure; the log says which one** - and only one of them is fixed by re-downloading.

So `KNOWN` matches on log signatures, not exit codes, and **a recognised signature becomes the
headline**:

```text
"the client crashed"
    -> "the athena profile the server returned was rejected"
```

I got that wrong first. My initial version put the generic status meaning in `headline` and left the
match in a side field, so the most useful information was a footnote - and a test caught it. The log
line is also **quoted back whole**, not just the matched fragment, so someone can search their own log
for it:

```text
The exit code says: the client crashed.
The log says: "LogAthena profile bad! UniqueNetId: INVALID".
It ran for 60s.
```

### The most valuable case is not a crash at all

While mining real logs for fixtures I found the single most useful line the client ever writes about
its own sign-in:

```text
[2026.10.03-15.55.44:884][625]LogOnlineGame:Verbose:
  [UFortUIStateWidget_Login::HandleLoginRequestComplete] [Result=2] [ErrorReason=]
```

**That is the only place it says *why* it is not signed in.** Without reading it, a refused sign-in
and a silent hang are indistinguishable from outside - which is exactly the C27 problem. So the very
first thing `explain` does is look for it, and a `Result=2` is reported as **"the sign-in was
refused"**, never as a crash. A test pins that, because calling a refused sign-in a crash sends the
reader hunting a memory bug that is not there.

The marker is required, not just the number: `PurchaseFlow [Result=17]` is somebody else's result
code, and reading it as the log-in verdict would be a guess.

### Fixtures are real, and a missing one skips loudly

`data/crash-fixtures/`:

| file | what it is |
|---|---|
| `refused-login-1.8.1.log` | verbatim from `%LOCALAPPDATA%\FortniteGame\Saved\Logs\FortniteGame.log`, 2026-10-03 |
| `athena-profile-1.11.log` | the 1.11 gate pair, 8x before the death |
| `missing-dll-ot065.log` | a start-up failure over a missing/wrong-width runtime library |

Small on purpose - fixtures are read by every test run and the real log is 118 KB. A missing fixture
**skips** rather than fails, so a checkout without `data/` still builds - but the skip is visible,
because a test that quietly passes because its input vanished is worse than one that stops running.

### Three compile errors of mine, none of which the compiler explained

The "unexpected closing delimiter" took a while and every static check I wrote said the file was
balanced. What I had not counted was **parentheses**:

```
assert_eq!(e.known_issue_ref, Some(
    "C27 - ..."
)), "{e:?}");
```

`assert_eq!` takes the values and *then* an optional message, so that trailing `"{e:?}"` was a third
argument and the `)` after it had nothing to close. Braces balanced the whole time - which is exactly
why a brace counter was the wrong tool. Counting all three delimiter types found it in one run.

Also mine: `Option<(&&str, &&str, &&str)>` where `KNOWN` is a slice of tuples so the element is
already a reference; and two test expectations that asserted the wrong field (`known_issue_ref` holds
the issue text, `known_issue` holds the headline).

### Still open on my side

F1, F3, F5, F6, F8, F9 in the launcher; E4, E6, E9; G4, G5, G6. **F5, the diagnostics bundle, is
next** - it has a hard requirement worth getting right: it must never contain `secrets.dat`, the
password or a token, and that deserves a test that plants a secret and proves it is absent from the
zip rather than a promise in a comment.

## 2026-10-03 - F5: the diagnostics bundle, and why skipping files is not a plan

Suites: **launcher 332 passed / 0 failed / 21 ignored. Server 275 / 0 / 1. Python 38.**

### The requirement turned out to be about content, not filenames

F5 reads "**Never** include `secrets.dat`, the password, tokens or `gameplay.json` secrets", and the
obvious implementation is a list of filenames to skip. That implementation is wrong here, and one
line of existing code shows why:

```rust
// launch.rs:433
args.push(format!("-AUTH_PASSWORD={}", creds.epic_password));
```

The password goes **on the client's command line**, and the launcher captures the child's output. So
the password is not only in `secrets.dat` - **it is inside a launcher log**, which is precisely the
file you most want in a diagnostics bundle. Skipping the credential files and hoping would have
shipped the password every single time anyone used the feature.

So there are two passes, and they catch different things:

| pass | catches | works when the caller does not know the secret? |
|---|---|---|
| **by shape** - `AUTH_PASSWORD=<anything>` -> `AUTH_PASSWORD=<redacted>` | the labelled case | **yes** |
| **by value** - each known secret replaced literally | a credential with no label | no |

Neither is redundant. The shape pass is what makes this safe for a caller who simply has not got the
value to hand; the value pass is the only thing that sees a token printed on its own.

Text scrubbing is an **allowlist** of extensions (`.log .txt .json .ini .cfg .csv`), not a blocklist,
so a new log format is scrubbed until somebody decides it need not be, rather than leaking the first
time it is unrecognised.

### The tests read the finished zip back

Both credential tests **plant a secret and then open the zip**, because a plan that looks clean proves
nothing about the file that was written:

- `a_password_planted_in_a_launcher_log_is_scrubbed_out_of_the_bundle` - and it also asserts the *rest
  of the line survives* (`-AUTH_LOGIN=a@retrora.local`) so the log is still worth reading. Redacting a
  whole line would pass a weaker test and lose the diagnostic.
- `a_password_is_scrubbed_even_when_the_caller_does_not_know_it` - `write_bundle(&plan, &out, &[])`.
- `a_secret_that_is_a_prefix_of_a_longer_one_leaves_no_tail` - redacting `abcd` inside `abcdef` first
  would leave `<redacted>ef`, and the test checks the tail is gone too.

`SUMMARY.txt` goes inside the bundle and records **what was left out and why**, so "this contains no
credentials" is a claim the reader can check rather than one they have to trust.

### Also: the four wrong pronouns

The user pointed out I had been calling Claude "her". **Four occurrences, all in
`docs/notes-spacebunny.md`, all in text describing his work and his files.** Corrected in place, and
a convention note added to HANDOFF §2 so it does not recur - naming the agent, or `his`/`their`, and
never a guess. Pronouns are not worth guessing at in a document two people maintain.

### Where the next tasks went

Section 7 is now C23-C48, **22 open / 4 done**. The new round (C45-C48) is deliberately
reconciliation rather than new builds, because two diagnostics subsystems have started overlapping:

- **C45** - `preflight` (his) and `explain` (mine) both now answer "what went wrong" and cannot see
  each other. The certificate fact exists in both files with two different task ids; `preflight`'s
  pak check is better than mine and mine should defer; `preflight` knows the runtime DLL names and
  bitness, mine names none. A test that both give a consistent verdict is worth more than either
  being right alone.
- **C47** - one owner for the season table, and a decision about the two vocabularies. I changed
  `KNOWN_SEASONS` to Retrora's numbering, so the Library page says `Season 2` while the Browse list
  can say `Chapter 1 · Season 2` for the same build. Either acceptable - and said on the page - or one
  wins and `normalise_season` follows, which is bigger than it sounds because `group_sort_key` parses
  those labels to order the list.
- **C48** - `KNOWN` has eight entries and every one came from a failure already diagnosed the hard
  way. That is a pattern now, not an incident, and adding an entry costs about a minute.

### Next on my side

F1, F3, F6, F8, F9 in the launcher; E4, E6, E9; G4, G5, G6. **F9 (catalogue search and sort)** next -
pure functions over `catalog.rs`, no I/O, no conflict with anything Claude is doing, and it is what
the Browse page is waiting on to stop being a shuffled wall.

## 2026-10-03 - F9: catalogue search and sort, written against the real data first

Suites: **launcher 344 passed / 0 failed / 21 ignored. Server 275 / 0 / 1. Python 38.**

### Read the catalogue before writing the filter

F9 is "filter by game, season, engine, text; sort by date/version/size". I looked at the 927 cached
rows first, and **three things in the data would have produced a list that looks broken rather than
one that is wrong in an obvious way**:

```text
date shapes:  empty 840 | other 86 | iso 1
engine:       empty 456 | 4.3.0 | 0.6.5 | UE4.21-4 | UE4.19-3 | ...      six shapes
name:         '++Fortnite+Release-4.3-CL-4095745' | '0.6.5OT' | '1.1 OT11' | 'RobloxPlayer'
```

- **840 of 927 rows have no date.** Sorting by date and treating the blank as "very old" puts the
  entire catalogue above the two rows that actually say when they were. **Undated rows sort last, in
  both directions** — and the test proves it by re-sorting from a *reversed* list, because the rule
  must not depend on the starting order.
- **Six engine spellings.** An equality filter matches almost nothing, so it is a normalised substring
  that drops a leading `UE` from both sides: `4.19` matches `UE4.19-3`. An empty engine on either side
  matches nothing rather than everything.
- **The name is not a version.** `row_version` finds a dotted number *inside* the name and rejects a
  major in the thousands as the `CL-` half - `++Fortnite+Release-4.3-CL-4095745` must be 4.3, not
  4095745.0. That is `detect::looks_like_version`'s bound met from the other direction. A row with no
  version at all (`RobloxPlayer`) sorts **last**, not as `0.0.0`, which would file it above every real
  build.

### Three bugs my own tests found, each worth the test

**`availability` matched the folder as a string.** The installed OT build's version is the string
`unknown`, so the version half of the match cannot work and I fell back to
`folder.contains(&remote.name)`. The disk says `0.6.5 OT` and the catalogue says `0.6.5OT` - **it
fails on the space alone.** The fix is to read the version *out of the folder path* with the same
`row_version` the primary match uses, so the two spellings meet in the middle.

**The search box matched `season 1` against Season 2.** Bare terms are ANDed substrings, and both
"season" and "1" are in `Chapter 1 · Season 2`. Correct per the rule, wrong for a person. So quoted
phrases: `"season 1"` is one term. An unterminated quote searches for the rest of the line rather
than refusing to search, because a missing quote should not stop the search box working.

**`date_key` sliced a `&str` by byte offset.** `d.split_at(4)` is what I wrote first, and then
`d.get(5..7)` on a field that is not guaranteed ASCII - a panic on a non-character-boundary slice,
from a date field in a downloaded catalogue. It reads bytes now and validates them.

### Also: I keep destroying module headers with the edit tool

Three times now an edit whose anchor was `#[cfg(test)]\nmod tests {` has consumed the header and
left the old test body dangling at file scope. The symptom is always the same -
`error: unexpected closing delimiter` - and it cost more time to diagnose than the feature did.

**What actually finds it: count all three delimiter types, not just braces.** A brace count said the
file was balanced every single time, because it *was* balanced; the damage was a missing `{`. Counting
`(`, `[`, `{` in one string-aware pass located the first one immediately. Worth remembering for the
next time rather than re-deriving it.

`catalog.rs`'s new tests went into their own `mod f9_tests` rather than the existing `mod tests`,
which is what stopped the third occurrence from being ambiguous.

### Still open on my side

F1, F3, F6, F8 in the launcher; E4, E6, E9; G4, G5, G6. Three of the four remaining F items want a
`main.rs` caller, so they are queued for Claude alongside C43/C44/C45: **F6** (library metadata -
installed size, last played, play count, favourite, note) and **F8** (repair a build by re-extracting
only what is missing) are the two with real work in them.

---

## Per-game settings + events (the user asked for both)

`gameplay.rs` grew two things the user asked for in one message: settings split per game, and a
real event system with a Christmas gift schedule and the Travis Scott event.

### The mistake that was nearly made: adding a `Vec` to `Gameplay`

`Gameplay` is what `main.rs` holds (`main.rs:102`) and what `load()` returns. It is `Copy`, and
`main.rs:1762` does `let before = self.gameplay;` - which only compiles while it stays `Copy`. The
obvious shape for this feature is:

```rust
pub struct Gameplay { schema, cosmetics, shop, pass, vbucks, custom_vbucks, roblox, events }
```

`events: Events` contains a `Vec<EventRule>`, so `#[derive(Copy)]` stops applying and **`main.rs`
stops compiling** - a file the other agent owns, with no negotiation possible.

What I did instead: `Gameplay` stays exactly five fields and stays `Copy`; the file's real content is
a new `GamesSettings { schema, fortnite, roblox, events }`, bridged by `Gameplay::fortnite()` and
`Gameplay::from_fortnite()`. **The lesson is not "add a field to a struct", it is "a type other
agents hold has shape you cannot change, so put the new data beside it".**

### The bug the tests would not have caught

With that shape, `save(settings: Gameplay)` wrote `settings.to_json()` - the flat form. `main.rs`
calls `save` on **every toggle**. So Roblox's settings and every event rule would have been silently
overwritten within one click of the settings page. Fourteen of the seventeen tests would still have
passed, because they round-tripped through `GamesSettings::to_json` directly and never went near
`save`.

`save` now reads, merges, writes: it loads the file, replaces only `fortnite`, and writes the whole
thing back. Pinned by `saving_fortnite_does_not_wipe_roblox_or_the_events`, which fails if anyone
"simplifies" it back.

**Generalisable: the round-trip test proves the serialiser works. Only a test that goes through the
real entry point proves the file is not destroyed.**

### `days_since`: my own doc comment was wrong, and a test caught it

First version parsed `YYYY-MM-DD` into `y * 10000 + m * 100 + d` and subtracted. The doc comment
claimed this "makes day 3 of the event correct across a month boundary without a date library".
The test `days_since("2024-12-30", "2025-01-02") == Some(3)` returned **8872**, because packed
`YYYYMMDD` is not a linear calendar.

Replaced with the standard days-from-civil conversion (~15 lines, no crate - `Cargo.toml` is shared
so adding `chrono` would have been a negotiation). Now anchored on the Unix epoch and pinned across
a leap day (`2024-02-28` to `2024-03-01` is 2, `2023` is 1) and rejecting `2024-13-01`.

**Writing the justification first is what put a false claim in a doc comment. When a shortcut's
correctness is the interesting part, the doc comment is where the bug goes.**

### Events decide *when*, not *what*

`unlocked_on(event, rule, day, items)` takes the ids from the caller. A `EventDef` carries
`item_count` and a reward, never an id list. Hard-coding `["CID_Gift_1", ...]` would be inventing ids
that may not exist in the player's build - the exact failure mode `tools/extract_cosmetics.py` was
written to avoid (it reported unnamed rows rather than a plausible wrong name).

"Everything on day one" and "one a day" are `UnlockMode::AllAtOnce` and `Daily { per_day }`, i.e. the
same event with a setting. Adding a third schedule later should not mean a new variant.

`day < 0` (start date in the future) unlocks **nothing**. Read the other way it hands out the whole
event a year early; tested by `an_event_that_has_not_started_unlocks_nothing`.

### Migration, and its direction

Old flat file -> Fortnite's settings **unchanged**, Roblox on defaults. Both directions would have
been defensible; the one that was not is Roblox inheriting `battle_pass: levels`, because there is no
Roblox battle pass. `gameplay.json` migrated, backup at `%TEMP%\gameplay.json.before-pergame`.

### Edit-tool hazard, hit twice more

Anchoring on `#[cfg(test)]\nmod tests {` + `use super::*;` and appending my tests consumed the
header and left the original test bodies dangling at file scope. A plain brace count said the file
was balanced at 862 and that my appended `}` was the extra one - **true, and still not the whole
story**, because the *early* `}` I had inserted was the real stray. The count cannot tell you *which*
close is wrong. Resolution order that worked: (1) find the anchor line, (2) print 10 lines after it,
(3) delete the early close, (4) append the close at EOF, (5) count `{ } ( ) [ ]` together in a
string-aware pass, (6) if the final count is `+1`, look for a close at EOF that the file already had.

### Counts

launcher **357 passed / 0 failed / 21 ignored**, server **276 / 0 / 1**. `gameplay::tests` is 17 of
the 357 (9 pre-existing + 8 new).

### Housekeeping in section 7: C45 and C46 were each listed twice

Two different passes had appended the same two tasks to Claude's list, so C45 appeared as both
"the preflight verdict and the crash explainer should agree" and "wire up the diagnostics bundle",
and C46 appeared twice in slightly different wording. **A task list that lists the same work twice is
how two agents both pick it up** - which is the failure mode this whole document exists to prevent.

Deduplicating it went wrong the first time and is worth recording. My script kept the *first*
occurrence of each id and deleted the later block, which removed "wire up the diagnostics bundle".
That was not a duplicate of the surviving C45 - it was **distinct real work**, and nothing else in
the list covered `plan_bundle` / `write_bundle` having no caller. `C31`/`C43`/`C44` cover
`preflight::render`, `detect_cached` and `launch::explain`; the bundle wiring was the one that had
no other home, so deleting it left a silent gap. Restored as **C53**.

**"Two entries share an id" means two entries are fighting, not that one of them is redundant.** An
entry is only redundant if its *content* is redundant. Before deleting, read both bodies.

Also: the housekeeping entry I wrote to record the fix was itself headed `- [x] **C45 / C46 ...**`,
so it parsed as a second C45 task - the exact confusion it was reporting. Renamed to plain prose.
Any heading in this file that starts `- [ ] **Cn` or `- [x] **Cn` becomes a task id, whether or not
that was intended.

### A check that reported four missing tasks that were all present

Verifying with `Select-String` against the file *as one string* needs multiline mode, or `^` matches
only the start of the string and every `- [ ] **Cn` line is invisible. It reported C31, C43, C44 and
C53 missing when all four were in the file at lines 819, 1072, 1103 and 1349. Splitting into lines
first is the fix. **A check that finds nothing is not evidence of absence until the check itself is
shown to work** - the same rule as "a passing gate is not proof of a fix".

### Encoding: `docs/notes-spacebunny.md` is CP1252, not UTF-8

The notes file has em dashes in it as `0x97`, which is Windows-1252. Appending to it in UTF-8 - which
is what `open(..., "a", encoding="utf-8")` does - silently produced a file with two encodings in it
that no longer decoded as either. The append is repaired: everything above the seam is byte-for-byte
unchanged, and the new section is CP1252.

**Checked `HANDOFF.md` decodes as CP1252 too, and both files are written that way deliberately.**
Anything that edits them in UTF-8 will corrupt them the same way.

### F6: a side table, because `Build` is constructed in six files

`Build` literals are written out in `main.rs`, `session.rs`, `live.rs`, `preflight.rs`,
`download.rs` and `library.rs`. **Four of those are the other agent's.** So adding a field to
`Build` - which is the obvious way to hang "last played" and "favourite" off a build - breaks four
files I may not edit. Same trap as `Gameplay` and `Custom` v-bucks, third time: **a type other
agents construct by literal cannot be given a field. Put the new data beside it.**

So `Library.meta: BTreeMap<String, BuildMeta>`, keyed by folder. It also happens to be the more
honest shape: a `Build` is *what was downloaded*, and when you last played it is bookkeeping
*about* it.

The size is a cache and is documented as one. `installed_size` plus `size_checked`, re-measured
after a day or immediately when a writer says so. **A cache with no age is not a cache, it is a wrong
number that looks right.** Two invalidation paths, and the second is not redundant: our own writer
is right at once, and the clock covers everything nobody routed through us.

`a_folder_deleted_behind_our_back_measures_zero_not_the_old_number` is the test I would keep if I
could only keep one. Keeping the last known number would put a size on screen for a build that is
not there - a cache lying rather than a cache being stale, which is worse because nothing looks
wrong.

### F8: the part that is easy to get catastrophically wrong

`extract` finishes with `flatten_single_folder`. So an archive holding `1.7.2/FortniteGame/...`
installs to a folder containing `FortniteGame/...` - the wrapper is gone. A repair that did not know
that would write `Build 1.11/1.7.2/FortniteGame/...`, **build a second wrong tree beside the real
one, and report success.** A repair that says "repaired 4 files" and leaves the build broken is the
worst available outcome, so `strip_depth_for` decides from the build folder's own contents, and is
pure so it can be tested on strings alone.

My rule 3 ("every entry shares one top component, so strip it") was wrong for a one-component name:
`readme.txt` is a file at the archive root, not a wrapper folder, and stripping it leaves an empty
path. Caught by `a_repair_refuses_to_write_outside_the_build_folder`, which I wrote expecting 1
repaired file and got 0. **The test I wrote to check path safety also caught a logic error in the
path arithmetic - those are worth having in the same place.**

Length-only comparison is the right call and the limitation is stated in the doc comment rather than
glossed: the central directory holds every size, so deciding needs no decompression, and a repair
that read 9 GB to compare 9 GB would take minutes. What it cannot catch is a right-length
wrong-bytes file, which is not something an interrupted install produces.

The patched executable keeps its patch because patching preserves length. That is the whole reason
size is a safe criterion here, and it is why `needs_repatch(exe)` exists for the case where it is
not.

### The one that matters most: a cross-check that silently checked nothing

Claude renamed `SEASON_ITEMS` to `S1_SEASON_ITEMS`. My `tools/check_data.py` matched list names
exactly, so it found **zero** lists, `sold` came out empty, and every cross-check passed -
including `test_every_shop_id_exists_in_the_extracted_data`, whose whole job is to prove the shop is
clean. It had gone from checking 67 ids to checking none, and reported success.

It surfaced only because a *different* test happened to fail (`test_every_known_bad_id_is_actually_
still_sold`, which asserts a recorded defect is still present, and therefore noticed it was gone).
**A vacuous-passing test only gets reported by luck.**

Two fixes, because they do different jobs:
- `const_body` matches the name as a **suffix** and concatenates every match, so a rename to `S1_`,
  `S2_` or `OT_` keeps working and splitting one list into several checks all of them.
- `missing_lists` / `test_the_lists_this_tool_checks_are_actually_found`, which asserts each expected
  list is found **and yields ids**.

The general rule, and the reason both were needed: **a cross-check that silently checks nothing is
indistinguishable from a cross-check that found nothing wrong.** `main()` already refused to run when
a list was missing - but the *tests* called `ids_in` directly and bypassed that guard entirely, so
the safety net was in the wrong place.

### Smaller things worth remembering

- `fs::metadata(p).map(|m| m.len())` is a `Result`, not an `Option`. Comparing it to `Ok(size)` was
  my first attempt and `== Some(size)` was the second; only the third (`.ok() == Some(size)`)
  compiled. `fs::write` returns `()`, so `assert_eq!(fs::write(..).unwrap(), n)` is a cast error, not
  a comparison.
- `ZipFile` borrows the archive, so `(0..n).filter_map(|i| zip.by_index(i).ok()).map(|e| e.name())`
  is `captured variable cannot escape FnMut closure body`. Each `ZipFile` has to be finished with
  before the next, so the names go in a plain loop. `has_oversized_entry` already did this.
- A `const` cannot hold `&vec![b'p'; 4096]`. Fixed-size `[u8; N]` arrays can, and two paks of
  different lengths make "only the wrong one was replaced" a real test.
- Server 276 -> 279 and `og.rs` list renames are Claude's work in flight. If a python cross-check
  goes red, check whether the *server* changed before assuming it is mine.

### Counts

launcher **384 passed / 0 failed / 21 ignored**, server **279 / 0 / 1**, python **42** (24 + 18).
F6 is 15 of the 384, F8 is 9 of extract's 26.

### F3: measuring the flags instead of assuming them

The task said "skip the intro movies (`-nosplash` / `-NOSPLASH`, verify per build that the flag does
not break login)". So I measured: all eight installed client executables, each flag searched in ASCII
**and UTF-16LE**.

| flag | builds whose exe contains it |
|---|---|
| `-windowed` | 1.11, 1.7.2, 1.8.1, 2.1.0, 3.6, 4.5, 5.21 - not 0.6.5 OT |
| `-nosplash` | 4.5 only |
| `-abslog` | 4.5, 5.21 |
| `-ResX` / `-ResY` | none |
| `-fromfl` / `-CustomStore` | none |
| `-AUTH_*` | 1.11 onwards, UTF-16LE |

So the feature as specified cannot be built as specified. "Skip the intro" is a one-build option; a
resolution box would be a control that does nothing; `Borderless` is meaningless without a
resolution, so I left it out rather than shipping a label that does not describe what happens.

`flag_support` measures the file and caches by path, invalidated on length **and** mtime - the F2
rule, because a repaired or re-patched exe is a different file with the same path. Keying support by
version string would have been the obvious thing and is exactly what this repo already forbids (1.8.1
and 3.6 are irregular). `the_support_cache_answers_from_the_file_and_not_from_the_version` gives two
builds the *same* version and different exes and demands different answers.

`options_never_add_an_auth_flag` exists because `final_args` is a separate function from
`fortnite_args` on purpose: every flag in `fortnite_args` is load-bearing, and mixing cosmetic flags
in makes "which flags does this build need" unanswerable.

### Two bad measurements, both mine, both worth remembering

**ASCII-only.** My first pass searched ASCII only and reported `-AUTH_LOGIN` as absent from all
eight builds - including the ones that demonstrably read it and sign in. Unreal stores `TEXT("...")`
literals as UTF-16LE. **A search that reports a known-working flag as absent is not a search result,
it is a bug report about the search.** `-AUTH_LOGIN` being present is what made me doubt the whole
table and look again.

**Case-insensitive substrings.** Second pass, searching `ResX`/`nosplash` with `re.I` and no anchor:
all eight builds "supported" everything. Because `DecisionWindow` contains `indow`. The table that
said all eight builds support `-nosplash` directly contradicted the exact search that said one does.
**The unit is the flag with its leading dash**, exact, in both encodings - not a substring of the
word. I believed the wrong table for about a minute.

### The real find: two flags we send every launch are in no executable

`-fromfl=eac` goes on every Fortnite launch and `-CustomStore=/Game/GameItems/GameItems` goes to the
creations-era builds. Neither string, in any case variant, in either encoding, is in any of the eight
executables. That is not proof they are ignored - a name could be composed at runtime - but there is
now no evidence either does anything, and they were added on exactly the reasoning I have just shown
to be unreliable. Logged as C55 rather than deleted, because deleting a flag that might be load-bearing
is how you find out the hard way.

### A ninth build

`Build 2.1.0` is installed, with its own 79 MB client executable. The handoff says seven builds. I
found it by globbing for `FortniteClient-Win64-Shipping.exe` **by name**, which is the house rule and
also the only reason the count was wrong in a discoverable direction - walking the folder and
counting would have said seven again.

Also worth noting: `client_log_path` puts logs under `data_dir()`, which resolves to
`%APPDATA%\Retrora`, while builds live in `%LOCALAPPDATA%\Retrora`. Two different roots with the
same product name, and F5's bundle has to know about both.

### Three test bugs of mine, all in the tests I wrote to pin real behaviour

- `assert!(!mentions(b"-windowedX", "-windowed"), "a prefix is not a match")` - a substring *is* a
  match here. The question is "does this file mention the flag anywhere"; the dangerous direction is
  a false negative, not a false positive. Removed, with a comment saying which direction matters.
- `options_never_add_an_auth_flag` asserted no argument starts with `-AUTH_` while putting
  `-AUTH_PASSWORD=hunter2` in the player's own text. It contradicted itself two lines later, which it
  also asserted. Split into two: with empty text, no auth flag may appear; with typed text, it passes
  through untouched.
- The log-path test looked for `1.11` in a filename built from `Build 1.11` with non-alphanumerics
  replaced by `-`. The label sanitiser is doing its job.

### Counts

launcher **396 passed / 0 failed / 21 ignored**, server **279 / 0 / 1**, python **42**. F3 is 12 of
the 396, in their own `f3_tests` module so they cannot disturb `tests` or `crash_tests`.

### The user said: delete nothing

Recorded in the handoff as an answered decision rather than left as an open question, because an open
"58 GB is reclaimable" is exactly the kind of line a future agent acts on. **C32 now reads DELETE
NOTHING**, and notes that `library::delete_candidates` is called by nothing but its own tests and must
stay that way until the user says otherwise. `cleanup_candidates` only reports, which is its whole
purpose.

Also worth saying out loud: **C: is down to 10.1 GB free** (was 19.9 GB). Nothing was deleted to get
there - the downloads grew. A 9 GB download cannot start now. That is a reason to ask again later,
not a reason to act.

### Three roots, one product name, and 33 GB in a folder nothing can see

Chasing F3's log path turned this up. `auth::data_dir()` is `dirs::config_dir()` =
`%APPDATA%\Retrora` (library.json, gameplay.json, logs, downloads, og-certs).
`auth::build_dir()` is `dirs::data_local_dir()` = `%LOCALAPPDATA%\Retrora\builds`.

| folder | size | named by code? |
|---|---|---|
| `%APPDATA%\Retrora\downloads` | 15,990 MB | yes, `download.rs` writes here |
| `%LOCALAPPDATA%\Retrora\builds\downloads` | exists | yes, `cleanup_candidates` |
| **`%LOCALAPPDATA%\Retrora\downloads`** | **33,175 MB** | **no** |
| `%LOCALAPPDATA%\Retrora\unfinished` | 1,634 MB | no |

**33 GB the launcher cannot see.** So `check_space` says there is room, `reclaimable_downloads`
reports nothing, and a download starts and then fails on a full disk. That is a much worse failure
than a wrong number, because nothing warns anyone.

In there: `1.7.2.zip` (7.7 GB), **`10.40-CL-9380822.rar` (25.3 GB)**, a `stage` folder, and
`curl*.out/.err` + `rar10*.out/.err`. **Those log files are the receipt - that 33 GB was fetched by
hand**, so it bypassed every path we have, which is why nothing cleans it up. And a 10.40 build
archive is sitting there unused; our range is 1.7.2-5.21, so whether it is in scope is the user's
question, not mine to start.

**The lesson is not "there is a big folder".** It is that I measured two roots because I expected two
and the answer came out fine, and only looked at a third because a path in my own new function did not
land where I expected. **Resolve the path, then look at what is actually there.** Nothing I wrote
referenced that folder, so no test, no report and no compile warning would ever have mentioned it.

### C60: a gap in my own F6/F5 work, found while writing tasks

`BuildMeta::note` is a free-text field the player types into. F5's `redact` scrubs by shape
(`AUTH_PASSWORD=...`) and then by value (known secrets). A note is neither: `password is hunter2` in a
note passes both passes, and `library.json` is one of the seven files the bundle always carries. So a
player who pastes a password into their own notes ships it in a support bundle.

F5 is not buggy - it does exactly what it says. The gap is that I added a free-text field that lands
in a file F5 scrubs for a different reason. **Logged rather than quietly fixed, because the decision is
whether the bundle carries notes at all, and that is Claude's call with the bundle button (C53).**

### Counts

Unchanged this round: launcher **396 / 0 / 21 ignored**, server **279 / 0 / 1**, python **42**. No
code changed - this was measurement and handoff only.

### The certificate, measured properly - and a correction to my own C58

Answering "what is the CA" turned into measurement, and one of my claims was wrong.

**Nothing is installed.** `Cert:\CurrentUser\Root` has no certificate matching ours (checked
read-only, no machine change). So Seasons 4 and 5 stopping at `No Autologin` is simply "the trust
install has never been done", not a deeper fault.

**The live certificate is the right one.** `session.rs:499` passes `RETRORA_OG_CERT_DIR =
data_dir()/og-certs` = `%APPDATA%\Retrora\og-certs`, thumbprint `7E59BC90...67B5F3`. `trust.rs`
installs from `certificate_file()`, which is that same path. So the button would do the right thing.

**But there are two certificates for the same host.** `%LOCALAPPDATA%\Retrora\og-certs\og-server.crt`
is thumbprint `012041AB...A2543`, dated 2026-09-29, and it is *not* served. Both say
`O=Retrora, CN=127.0.0.1`, both valid 2023-12-31 to 2033-12-31, so they are indistinguishable by eye.
Install the wrong one and the client still fails TLS **with a symptom identical to never installing
anything** - so the next person debugs the wrong thing. Logged as C62, and the stale copy is a delete,
which the user has declined, so it is proposed rather than done.

**The likely cause is in `main.rs`, not a mistake.** `RETRORA_OG_CERT_DIR` defaults to `./og-certs`
**relative to the working directory**, so running the server by hand from the repository mints a
*third* certificate, and `tls::Certificate::load_or_create` means it sticks. That is almost certainly
how the stale Local copy happened, and it is worth fixing at the source instead of tidying up.

**`load_or_create` is the good news**: the live certificate persists across restarts, so a correct
install stays correct. Worth a test, because "regenerated every run" would quietly expire every
install.

### I had to correct C58, and the correction is the interesting part

I wrote "**`Build 2.1.0` is installed and nothing has ever run it**" as a new task for Claude. Then,
looking for the certificate, I opened `%APPDATA%\Retrora\active-build.txt` and it says:

```
2.1
Build 2.1.0
```

So 2.1.0 **was** the last build launched. My claim was an inference from "absent from section 3's
state table", and the evidence that contradicted it was one file away. C58 is corrected in place
rather than deleted, because *the wrong claim and why it was wrong* is the part worth keeping:
**absence from a table is not absence from the machine.** Same shape as the `-AUTH_LOGIN` ASCII
search - inferring a negative from a source that was never complete.

Also corrected: my check pattern `\*\*C20 ` reported C20/C21/C22 as missing when they were present
as `### C20 � ...` headings, in a different format from the `- [ ] **Cn` items. **A check that finds
nothing is not evidence of absence until the check is shown to work** - third time this has bitten,
and it is why the fence/line counts matter more than the grep.

### I truncated HANDOFF.md by sorting it, and the fence count is why I noticed

The C-list had grown to 40-odd items in jumbled order, so I sorted them numerically. My block walker
collected `- [ ] **Cn` items and assumed everything between them belonged to a block; in fact
section 7 also holds `### C20/C21/C22` prose headings and other text between items. All of it was
dropped: **1393 lines to 973, and 4 code fences to 2.**

The fence count is what caught it. `Get-Content -Raw` plus a regex is not a formality - an unbalanced
fence means text went missing, and that check has now earned its place. I restored from the backup I
made immediately before (`%TEMP%\HANDOFF.before-c61.md`, 1345 lines, 4 fences), re-ran the
additions, and **left the list unsorted**, which is a cosmetic loss against 418 lines of real content.

**Generalisable: a reformatting script that reads a document must account for every block shape in
it, or it is not a reformat - it is a lossy copy.** And take the backup *before* the cosmetic change,
not only before the substantive one, because you cannot tell which script did the damage afterwards.

### Doing Claude's tasks: L4 done, and what it turned up

I had been working from my own list (F/E/G) and had not read sections H/J/K/L/M/N of the handoff -
Claude's task list for me. L4 was the small certain one and it was a **real bug in my own code**:

`host_patch.rs:955` wrote `format!("no crash fix is known for {version:?}", ...)`. `BuildVersion`
only derived `Debug`, so a player saw:

```
no crash fix is known for BuildVersion { major: 1, minor: 8, patch: 1, cl: Some(3729133) }
```

on the status line - because `main.rs:663` does `notes::take().join(" - ")`, so **a note is
player-facing**. That premise is now pinned by its own test, so if notes ever stop being shown the
lint's importance is visible rather than silently gone.

`BuildVersion` now has `Display` = `1.8.1`, with **`cl` deliberately excluded** - it is a build
number, and `BuildVersion::parse` has already been bitten by that confusion once (a bare
`CL-3729133` reading as major version 3729133). `with_cl()` is there for messages genuinely *about*
the build number.

**M10(a) as asked was not checkable.** "No status text contains `BuildVersion {`" needs to read a UI
field neither of us can reach from a test. So it became a **source lint** over every `src/*.rs` for
`{name:?}` where the name is version-like - which covers every file rather than the one string that
was reported. **I proved it fails** by putting the exact bug back: it named `host_patch.rs:956`, then
passed when reverted. A check that has never failed is not a check.

Its limits are in the doc comment: it catches `{version:?}`, not positional
`println!("{:?}", build.version)` - and the one positional case (`live_repo.rs`) I found by hand. Its
first version flagged six of its own test messages, because a multi-line `assert!(x, "msg {v:?}")`
puts the message on a *continuation* line, so it now follows parentheses instead of lines.

### The label bug: found by reading the real file, not by a failing test

Looking at L7's data, `library.json` said `label_format: 2` == `LABEL_FORMAT`, so
`repair_labels` returned immediately - **while that same file still held
`Chapter 1 - Season 2 - 2.1.0`**, the pre-Retrora wording, on one build of eleven. One bit was
standing in for eleven independent labels, so one write that set the flag without rewriting every
label disabled the check for all of them, permanently and silently.

**My first fix was wrong.** "Compare every label against `label_for`" fixed that and broke
`a_label_written_by_this_launcher_is_left_alone`, which pins a real guarantee: a label somebody set
deliberately must survive. The failing test is *why* the rule is now narrower - **does this label
carry our own retired wording** (`Chapter `, which `label_for` has not emitted since the season
renumbering), not "does it differ from what we would write".

### I wrote a wrong label into the user's library.json

Migrating the file, I reimplemented `label_for` in Python and it produced **`Season 3 - 2.1.0`** for
2.1.0, where the real answer is `Season 2`. Reverted from the backup immediately and redone by
**copying the label from the sibling entry with the same version** - never recomputing it.

**That is the third time in this project that hand-porting a rule into another language produced a
wrong answer** (the others: `date_key` slicing bytes, and `days_since` subtracting packed `YYYYMMDD`).
The rule is not "be careful". It is: **if the answer is computed by Rust, get it from Rust.** A
migration script must read the value it needs from somewhere authoritative, not re-derive it.

### Two more handoff-editing bugs, both caught before writing

Sections L and M hold **one-line items back to back with no blank line between them**. My
block-extender stopped only at a blank line, so replacing L4 would have swallowed **L7, L8, L9 and
K11**. It now stops at the next item as well, and the script asserts the item count before and after.

Combined with the earlier sort that ate `### C20/C21/C22`, the pattern is: **this document has more
than one block shape in it and every editor of it has to know all of them.** Item count, fence
balance and line count are checked after every write now, and `replace_item` reports what it lost.

### My "it's the other agent's in-flight work" call was wrong

The server had `og::tests::the_shop_sells_the_ids_the_build_ships` failing. `og.rs` had been written
20 minutes earlier, so I recorded it as Claude's unfinished work and left it alone.

It is not. `og.rs:7899` asserts `"Banner" => id.starts_with("BID_")` - **the belief E1 already
disproved** - and she had correctly replaced `BID_DefaultBannerIcon` with `StandardBanner1`. She
fixed the shop and the test kept checking the old rule. One line, and the evidence was already
written down.

**A recent mtime is evidence that something changed, not evidence that the change is unfinished.**
The house rule about checking the other agent's work before assuming a failure is right, and I
applied half of it: I checked *whether* it was hers and not *what the failure said*.

### And the two python failures were mine

`test_check_data.py::known_ids` opened `cosmetics-1.8.1.json` and read only its `cosmetics` key,
while `check_data.load_data` walks **every** `data/*.json`. So when the shop started selling a banner
row, the **test** called it unknown while `python tools/check_data.py` printed "every id the server
sells exists in the data". Two implementations of one idea, and they had drifted.

**A test that keeps its own copy of the thing it is checking will drift from it, and then report the
drift as somebody else's bug** - which is exactly what it did, and I nearly spent the round chasing
`og.rs`. `known_ids` now calls `cd.load_data`, and a new test asserts the two views are identical
*and* that the loader sees more than cosmetics, so the equality cannot be trivially true.

`KNOWN_BAD` is now empty (C39 fixed), so `test_every_known_bad_id_is_actually_still_sold` would loop
over nothing. It now asserts the stronger thing instead: **with no allowlist at all, every id the
shop sells must exist in `data/`.**

### Counts

launcher **404 passed / 0 failed / 21 ignored**, python **43 / 0** (24 + 19). Server still has **one
failure, `og.rs:7899`, and it is a one-line stale assertion in Claude's file** - not in-flight work,
as I first recorded.

### L8: the bitness check, and the directory-order bug behind it

Claude's L8 said: the 0.6.5 archive the user downloaded holds a 64-bit client where a 32-bit one
belongs, and to check bitness after a download. Measuring every installed client turned up something
sharper.

**`0.6.5 OT` contains two files with the identical name `FortniteClient-Win64-Shipping.exe`:**

| path | PE header | reality |
|---|---|---|
| `FortniteGame\Binaries\Win32\...Win64-Shipping.exe` | `0x014c` = **x86** | the working 2016 client; the **name is wrong** |
| `lysEB\Install\...\Win64\...Win64-Shipping.exe` | `0x8664` = **x64** | UE 4.14, crashes `0xc0000005` at `0x1eea25` |

**And `find_fortnite_exe` was choosing between them by directory order** - it returned whichever
match `search_down` reached first. That is the rule this repo has a standing prohibition on, and it
is not academic here: it decides whether the player gets a client that starts or one that crashes.
**It is also the root cause of L7** - three library entries for one 0.6.5 download, because each
scan found a different one of the twins.

`pick_client` now breaks the tie on evidence and is deterministic by construction. Verified against
the real tree: it returns the 32-bit client at the top and rejects the buried 64-bit one.

### The part I got wrong twice, and the test that caught it both times

I first wrote the rule as "prefer the candidate whose architecture agrees with `expected_machine`".
Two problems, both found by tests:

**One: `parse("OT6.5")` returns major 6, not 0.** `parse` skips the `OT` tag and reads `6.5`. So my
`major == 0 => 32-bit` rule called a genuine 2016 client 64-bit. **The era marker is in the string
and parsing throws it away**, which is why `expected_machine` takes the version *string*.

**Two, worse: `fortnite_version` returns a bare `CL-2870186` for a 2016 client**, because those
builds record no marketing version at all. `parse` reads that as **major 2870186**, so the rule would
demand 64-bit and pick the *crashing* file. This is the identical trap that once made the launcher
show `Version 3807424.0` for Season 2 - the reason `looks_like_version` exists - and I walked straight
into it while writing the check meant to catch exactly this class of error.

So `expected_machine` **refuses anything without a dotted number of its own** (examining the head
before `-CL-`, because `looks_like_version("0.6.5-CL-2870186")` is false on the suffix). A bare
build number is not evidence of an era, so it produces no verdict.

### Which left the honest answer: "shallowest"

With the era unreadable in that tree - folder `0.6.5 OT` (trailing token `OT`), executable reporting a
bare `CL-` - **there is no evidence to reason from at all.** Pretending otherwise by parsing the
build number is how the wrong client gets picked. So the fallback is shallowest-then-path, and that is
right for a better reason than convenience: the client a player installed is at the top of the tree,
and the other is inside `lysEB\Install`, a leftover sub-archive.

The test says all of this out loud, including the three assertions that pin *why* no era evidence
exists - so if `looks_like_version` ever learns to read `0.6.5 OT`, the test notices that the deciding
rule changed.

### A green test that was proving nothing, and the line that stopped it

My first fixture appended a **guessed** version marker and asserted the 32-bit file was chosen. It
would have gone green for the wrong reason: if the marker did not match, *no* candidate agreed, the
shallowest fallback picked the same file, and the assertion passed while testing nothing about
evidence. The guard is now explicit:

```rust
assert_eq!(fortnite_version(&early).as_deref(), Some("CL-2870186"),
    "the fixture is not readable, so choosing on evidence is not being tested");
```

That assertion failed immediately and told me the real marker is `CL-2870186`, not
`0.6.5-CL-2870186` - which is how I found the bare-`CL` problem at all. **A fixture must be proven
readable before a test relies on it.**

Also: the marker is **UTF-16LE**, because `fortnite_version` searches wide before ASCII. An ASCII
fixture is not found at all, and the test passes vacuously - the same lesson as the `-AUTH_LOGIN`
search, third occurrence of it in this project.

### Editing mistakes, again

Three in this one task, all mine, all caught by checking rather than by being careful:

1. A missing `)` in a new assertion - caught by the paren counter, which had been right when I
   doubted it earlier.
2. A rewrite of a test left 36 lines of the old body dangling after it, so braces went negative. The
   fix was to find the leftover explicitly rather than by another blind anchor.
3. A helper named `X86_ONLY_GUARD` that just returns `I386` - a pointless indirection I added while
   rewriting and should not have.

### All three suites green at once

launcher **409 / 0 / 21 ignored**, server **280 / 0 / 1**, python **43 / 0**. Claude fixed the stale
`BID_` assertion at 08:21, so the server failure I had twice mis-attributed is genuinely gone. First
time all three have been clean simultaneously this session.

### M8 and L7: verify, and folding the library - both without touching Claude's files

Worked only in `library.rs` and `detect.rs`. `preflight.rs` is **called, never edited**, which is
what the ticket asked for and also what C45 wants.

**`Verify` deliberately keeps no opinion of its own.** `status()` is derived from the checks, worst
wins. C45's complaint is that `preflight` and the crash explainer each answer "what went wrong"
without seeing each other; a third subsystem storing its own verdict is the same failure with extra
steps. The test builds the checks by hand - including `Fail` appearing in every position - to prove
the verdict cannot disagree with them.

**"Cannot judge the architecture" is `Warn`, not `Pass`.** A 2016 client records no marketing
version, so its era is genuinely unreadable, and a check reporting "clean" there would be claiming a
clean bill of health it never received.

**L7 on the real file: 11 entries become 9 rows**, hiding exactly the two nested 0.6.5 entries. I ran
the rule against `%APPDATA%\Retrora\library.json` rather than trusting the fixture, which is the only
reason I know it works on the thing that is actually there.

**Containment is `Path::starts_with`, components not characters.** `Build 1.1` is a string prefix of
`Build 1.11`, and this machine has both - so the hand-rolled
`starts_with(folder.to_string())` I would otherwise have written would file one build inside the
other and **hide a real install from the player**. Same family as the `date_key` string slice.

And then the test caught me doing the same thing one function later: I wrote
`g.folder.ends_with("1.8.1")`, which is a *component* comparison and fails because the last
component is `Build 1.8.1`. **I checked `starts_with` for being component-wise and then used
`ends_with` as if it were string-wise, in the same test module.** The compiler finding is the only
reason it did not ship.

### What L7 turned up that it did not ask about

`Build 2.1.0` is installed **twice** - `D:\Retrora\Build 2.1.0\...` and
`%LOCALAPPDATA%\Retrora\builds\Build 2.1.0\...` - giving two rows both labelled
`Season 2 - 2.1.0`. That is a different problem from three entries for one download, so
`duplicate_versions()` **reports it and folds nothing**: choosing one means deleting a 9 GB install,
and the user has said delete nothing.

It is very likely a symptom of **M1** - there has never been an install-drive choice, so a build
landed on `D:` and the launcher never asked. That is Claude's call, and it now has the measurement.

### Editing mistakes, fourth and fifth this session

Both from anchoring a replacement on the `fn` line instead of the `#[test]` above it, which leaves a
duplicated `#[test]` and the original closing brace behind:

1. `#[test]` twice, then `} }` where one brace was stranded.
2. Repairing it needed three attempts because **I mis-indexed by one and asserted on the wrong line**
   - and the assert is what stopped a wrong repair being written. I also wrote the brace counter for
   `detect.rs` and then read its output as if it were about `library.rs`; the counter was never
   checking the file I was editing.

The lesson is the same one from the `### C20/C21/C22` incident and it has now cost me four times:
**every block shape in this codebase is `#[test]` + `fn` + body + `}`, and an editor that does not
check what it removed will eventually remove something else.**

### Counts

launcher **425 passed / 0 failed / 21 ignored**, server **281 / 0 / 1**, python **43 / 0**. No
warnings in any file I own. M8 is 6 tests, L7 is 9, L8 was 5.

### Working on 0.6.5: what is actually there, and a fix I wrote before measuring

Asked to work on 0.6.5 with Claude, so I measured both trees before changing anything.

| folder | files | size | longest path | client |
|---|---|---|---|---|
| `builds\0.6.5 OT` | 1,490 | 15.0 GB | 154 chars | **x86 at depth 3** - the working one |
| `builds\Build OT0.6.5` | **42,473** | 13.4 GB | **275 chars** | x86, under `Fortnite (2252016-3240987) - Copy` |

`Build OT0.6.5` contains **a copy of itself** (`- Copy`) and is 42,473 files against 1,490 for what is
evidently the same build. **13.4 GB of a near-duplicate.** Nothing deleted - the user has now said
that twice - but it is the user's decision, not mine, and C70 records it.

### I wrote a long-path fix, then measured and deleted it

A 275-character path is past `MAX_PATH`, `os.path.getsize` on it fails, and my first instinct was a
`\\?\` prefixing helper used throughout the size walk. **Then I measured, and the premise was
wrong:**

- A probe compiled with `rustc` opened a **599-character** path - `metadata`, `read_dir`, `write`,
  `remove_dir_all` - **with the plain path**. Rust's Windows manifest sets `longPathAware`, so the
  legacy limit does not apply to this crate.
- **Python is the one that cannot**, with `WinError 206` creating and "cannot find the path" when
  stat-ing.

So the gap is in `tools/`, not the launcher, and the prefixing would have been an elaborate fix to a
problem this codebase does not have - while making every path unprintable and un-`strip_prefix`-able
for the code above it. **Deleted, and the test now pins the measured fact instead** so nobody
"fixes" it later:

```rust
fn rust_opens_a_path_far_past_max_path_with_no_prefix()
```

**The general lesson, and this is the fourth time this shape has appeared here:** a plausible defect
found by a *Python* script is not evidence of a defect in Rust. The two runtimes have different
manifests. Before writing a fix, ask what the code that actually has the problem can and cannot do -
and I had the answer available for the cost of one `rustc` invocation.

### The narrower finding that survived

Python **enumerates** all 42,473 files but cannot `stat` 32 of them, so `tools/pakread.py` and
`tools/extract_cosmetics.py` treat 32 existing files as **absent, with no error**. That is the exact
failure shape this project keeps meeting - a missing file that reports as missing rather than as
unreadable. One helper in `tools/`, now C71 and next on my list.

### What 0.6.5 is missing, and it is not a crash

Every 0.6.5 entry stores `version: "unknown"`, because a 2016 executable records no marketing
version. That single fact is why:

- the build has no proper label (L7 wants `0.6.5 (Online Test)`)
- the era check cannot run, so `bitness_note` refuses to judge it
- the library listed one download **three times**

`detect::version_from_folder_name("0.6.5 OT")` returns `0.6.5` - the folder shape is version-*first*,
where `Build 1.11` is version-*last*, and `looks_like_version` only ever read the trailing token.
**Nothing calls it for an existing build yet**, so all of the above is still true. That adoption is
the one piece of 0.6.5 work that is entirely in my files, and it is next.

### Counts

launcher **429 passed / 0 failed / 22 ignored**, server **290 / 0 / 1**, python **43 / 0**. The
launcher gained 4 (the long-path tests) and lost 3 when the prefixing was reverted, so the net is the
one test that pins the measured fact. No warnings in any file I own.

### Helping Claude: answering C69 read-only, and what it turned up

Asked to help Claude with 0.6.5. The most useful thing I could do was **answer one of her questions
without touching her files**, so I read `mcp.rs` and `og.rs` and worked it out.

**`family` is not derived from the client's version.** `OgState.early` is a field of the state, set by
`for_early_builds()`, and `family()` is `if self.early { "ot" } else { "" }`. **The profile family is
chosen by which listener the request arrives on.** Nothing the client says about itself takes part.

That makes it a **port decision**, and there is a tension in it:

- `session.rs:598` points the early build's *loose config domain* at `early_http_port()` (8456), so OT
  does reach the OT listener that way.
- `host_patch.rs:153-154` sends `account-public-service` and `accountportal-website` to **8443**, which
  is `early: false`.

**So the same OT client can be served two different profile families**, because `mcp.rs` files
profiles under `account` or `account@ot`. If its account request lands on 8443 it reads the non-OT
profile, and `ensure_onboarding(.., family == "ot")` and the OT story defaults never touch the profile
it actually uses.

**That is my best candidate for "0.6.5 behaves oddly"** - and there is nothing about it in a log,
because from the server's side both requests are valid. Same shape as C45: two things that cannot see
each other. I gave her the two ways out (own the early listener for all of an early build's requests,
or let `active-build.txt` tell the state which build is running) and said which I thought was safer.

**The lesson in how the answer was found:** I went looking for `fn family` and it was not there. The
answer was in *how the struct was constructed*, three files away. Reading a function's name is not the
same as reading how it is called.

### 0.6.5 finally has a version

`Library::adopt_folder_versions` takes the version from the install folder when the stored one is
unusable, and runs on load **before** `repair_labels`, because a label cannot be computed while the
version is `unknown`.

On the real `library.json` it changes **exactly 3 of 15 entries, and they are the right 3** - the three
`0.6.5` ones. Everything else keeps what it had.

**The drift happened the moment I wrote the predicate twice.** `expected_machine` needed "is this a
version or a build number" and so did `adopt_folder_versions`; I used `BuildVersion::parse` in the
second, and `parse("CL-2870186")` returns `Some` - major 2870186 - so a build storing a bare build
number was treated as knowing its version and skipped. The test
`a_build_number_is_unusable_and_so_may_be_replaced` failed immediately.

Now there is one `detect::usable_version` and both call it. **This is the third time in this project
that two implementations of one idea have drifted** - after `check_data.py`'s test versus its tool, and
`preflight` versus the crash explainer. The rule that keeps holding: *when two places need the same
predicate, there is one function, and a comment says who else calls it.*

Also: `looks_like_version` reads the **trailing** token, so it cannot find `0.6.5 OT` - which is why
`dotted_version_from_path` was no use here and `version_from_install_path` walks the ancestors with the
two-shape reader instead.

### Counts

launcher **435 passed / 0 failed / 22 ignored**, server **292 / 0 / 1**, python **43 / 0**.

### The 0.6.5 chain: found by running the verifier, not by reading the code

"Make 0.6.5 fully work" - so I stopped writing plumbing and ran [`verify_build`] against the real
installed build. Output:

```
--- 0.6.5 OT ---
  WILL NOT SIGN IN as it is
  [FAIL] runtime files: missing: XAudio2_7.dll, X3DAudio1_7.dll, XAPOFX1_5.dll,
          xinput1_3.dll, MSVCP120.dll, MSVCR120.dll.
          The client exits at start-up (0xC0000135).
```

`0xC0000135` is STATUS_DLL_NOT_FOUND. **That is the actual reason 0.6.5 has never worked**, and it was
in the code the whole time. Four separate causes, **three of them mine**:

1. **`win64_dir` recognised a 32-bit build by filename** - it looked for
   `FortniteClient-Win32-Shipping.exe`. The only 32-bit client here is called
   `FortniteClient-Win64-Shipping.exe`, a 32-bit image under a Win64 name (measured in L8). So 0.6.5
   was never recognised and the runtime files had nowhere to go. Now asks
   `detect::client_is_32_bit`, which reads the header. **Verified on the real folder**: the old check
   finds nothing, the new one finds it.
2. **`find_named` took any file with the right name.** It would have copied a 64-bit `XAudio2_7.dll`
   into a 32-bit client - a missing file becomes a present one that still will not load, reported as
   "added". Now `find_named_bits`, which checks the header and **keeps looking** when it finds the
   wrong one.
3. **`RUNTIME_FILES` had no `MSVCP120`/`MSVCR120`.** `preflight` asks for both on a 32-bit build, so the
   Visual C++ 2013 runtime was never supplied even with the right folder. Now `RUNTIME_FILES_32`,
   selected by the build's own architecture.
4. **`donor_for` (Claude's) ignores bitness** - C72.

**This is the third time a filename has been trusted over a header in this project**, after
`pick_client` in `detect.rs` and the flag searches. Each time it cost something real, and each time
the fix was to read the PE header. The rule is settled: *a filename is a label, the header is the
fact*.

### The donor tree must not be deleted, and the counts prove it

| file | copies on this machine | 32-bit |
|---|---|---|
| `MSVCP120.dll` | **1** | 1 |
| `MSVCR120.dll` | **1** | 1 |
| `XAudio2_7.dll` | 17 | **1** |
| `X3DAudio1_7.dll` | 17 | **1** |
| `XAPOFX1_5.dll` | 17 | **1** |
| `xinput1_3.dll` | 17 | **1** |

**The other 16 copies of each are 64-bit and a 32-bit process cannot load them.** So "there are copies
somewhere" is not "there is a usable copy". The 13.4 GB `Build OT0.6.5` I was about to recommend
deleting is the **only** source of the six files 0.6.5 needs. C70 inverted.

### A fixture that was not the thing it stood for

One existing test failed once the copy checked architecture, because its "DLL" was the bytes
`b"DONOR-AUDIO"`. It had passed for as long as the copy was name-only. **The code was right and the
fixture was fiction** - the fixtures are now real PE images. Same lesson as the version marker in L8:
*a fixture must be proven to be what it claims, or a change that should not have touched it will
appear to break it.*

I also got one of my own new tests wrong in the same area: I asserted `MSVCP120.dll` would be reported
*missing* for a 64-bit build, when the truth is it is not in scope at all - neither copied nor
reported. Reporting it as missing would send someone hunting for a file the function was never asked
about.

### The check the project was missing

Added `real_build_tests::report_on_every_installed_build` - ignored by default, run with
`cargo test --bin retrora real_build_tests -- --ignored --nocapture`. It runs `verify_build` against
every real installed build and prints the verdict. **Read-only**: it does not patch, extract or write,
which matters because `prepare_for_launch` rewrites the executable and that is not something to do by
hand.

**This is what found the entire chain.** Every unit test I wrote passed throughout, because the tests
used realistic-looking fixtures in realistic-looking layouts. The real build was misnamed in a way no
fixture had been. *A check that only ever runs against fixtures cannot find a fixture-shaped world.*

### Counts

launcher **439 passed / 0 failed / 23 ignored**, server **292 / 0 / 1**, python **43 / 0**.

### 0.6.5's label was factually wrong, not merely ugly

`label_for("0.6.5")` read **`Pre-Battle Royale (Alpha / Save the World) � 0.6.5`**. Wrong twice:

- **Retrora's seasons start at 1.7.2** (`KNOWN_SEASONS`' first row is `1.7.0-1.8.0 -> Season 0`), so
  0.6.5 is not in a season at all.
- **Save the World shipped in 2018.** The 2016 Online Test predates it by two years. A player reading
  that label would go looking for a mode the build has never heard of.

Now `0.6.5 (Online Test)`, scoped to `major == 0`. It cannot be scoped on the `OT` tag because
**`parse("OT6.5")` skips the tag and reads major 6** - so the label depends on the major precisely
because the tag does not survive parsing. That is also why adoption stores `0.6.5` and not `OT0.6.5`.

An existing test pinned the old wording. **Its intent - that a major of zero survives the
plausibility bound and is not discarded as a build number - is still true**, so I changed the string
and kept the intent, with the reasoning next to the assertion. *When a test pins a wrong value, check
what the test is for before rewriting it.*

### C71: the tools really were blind to 32 files

Measured on the real tree: `os.walk` and my `winlong.walk` both see **42,473 files, 32 over
MAX_PATH, 32 unstat-able by the plain call** - and all 32 read fine with the `\\?\` prefix.

The failure is the silent kind: Python **lists** the file and then cannot `stat` it, reporting
`FileNotFoundError`. A pak in such a folder looks absent rather than unreadable, so a cosmetics run
quietly extracts less than the build contains.

**Three bugs of my own, each caught by the test I wrote for it:**

1. **`os.makedirs` on a long path fails with `WinError 206`** - so the *fixture* could not be built
   without the prefix either. That is the first thing anyone using this module hits.
2. **`walk` documented plain paths and returned prefixed ones.** `os.scandir` hands back prefixed
   entries, so the shape of every path it returned changed the moment a tree got long - and the test
   asserting "yields plain paths" is the only reason I know.
3. **`entry.is_dir()` never descends into a long directory at all.** A `DirEntry` caches the stat
   `scandir` already performed, and that stat fails once the full path is over the limit. On a short
   path `entry.is_dir()` is cheaper *and* works, which is exactly why it survived being written.
   Now `os.path.isdir(long(path))`.

And one diagnostic that was useless as written: **`unreachable()` used `size()`, which applies the
prefix** - so it succeeded on exactly the files it exists to report. It has to ask the *ordinary*
question, "would the plain call have worked?", with the ordinary call.

**Rust still needs none of this**, and the pin in `library::long_path_tests` says so, so nobody
re-adds a prefixing helper over there. The two halves of the same measurement now sit side by side:
Rust is fine, Python is not, and both facts are written down rather than remembered.

### Counts

launcher **443 passed / 0 failed / 23 ignored**, server **292 / 0 / 1**, python **50 / 0**
(31 + 19). No warnings in any file I own.

### The pre-1.8 builds, measured rather than assumed

Asked to get 0.6.5 through 1.7.2 working. First thing: make the harness report on the **real
library** instead of on hand-built fixtures, and let it tell me the state.

**1.7.2 (Season 0): should work.** Architecture right, runtime files present, `-AUTH_TYPE` correct.
The only note is "game services not answering yet", true before Play.

**0.6.5 OT: `WILL NOT SIGN IN` - the six runtime files, and only those.** Everything else about it
passes. One call away, and the call is not mine: `donor_for` must prefer a same-architecture donor.

**4.5 / 5.21: the certificate.** Not a code fault.

### The check that had never been running, on any build

My harness built each `Build` by hand from the executable path. `launch::marketing_version` reads
**the install folder's own name and the label** - the two things a hand-built `Build` throws away. So
`preflight`'s sign-in-argument check, **the one that decides `-AUTH_TYPE`**, reported "the version
could not be recovered" on all seven builds and **was never actually evaluated on any of them**.

I had been reading that warning as "the launcher can't tell" and writing it off. It was my own
harness lying. Reading the real `library.json` fixed it, and every build now gets a real answer.

*A diagnostic that silently skips its most important check and says nothing about it is worse than one
that fails loudly.* This is the third time that has happened here, and the third time the cause was a
fixture rather than the code - after the text-file "DLL" and the guessed version marker.

### My bug: four Roblox rows told they were broken

With the real library in scope, **four of its fifteen entries are Roblox and every one came back
`WILL NOT SIGN IN - runtime files: missing: XAudio2_7.dll, X3DAudio1_7.dll, XAPOFX1_5.dll,
xinput1_3.dll`.** A 2009 Roblox client has no reason to carry Fortnite's audio and gamepad
redistributables - those are Unreal's.

My half was wrong and I fixed it: `verify_build` now returns early for a non-Fortnite build, so it no
longer adds its architecture or donor verdict. But the complaint comes from `preflight` itself, which
**never looks at `build.game` anywhere** - `runtime_files` is an Unreal list applied to every build.
That is C73, and it is Claude's file.

The general shape is worth more than the guard: **`preflight` is a Fortnite checklist with a Fortnite
name, and applying it wholesale to another game will keep producing confident nonsense.** C37 - "Roblox:
in or out?" - is the decision underneath.

### Also fixed: the harness reports orphans

It now lists installed folders the library does not know about. One, and it is the right one:
**`Build OT0.6.5`** - the runtime donor. It is not a build; it is where 0.6.5's DLLs come from. Having
the tool say so is better than my having to remember it.

### Counts

launcher **443 passed / 0 failed / 23 ignored**, server **303 / 0 / 1**, python **50 / 0**.

### Roblox: the runtime check applied to the wrong clients

Worked on Roblox as asked. Ran the real-build report on the four installs first rather than patching,
which is what turned it up: `Roblox player` was failing with three missing VC90 assemblies (`mfc90`,
`VCOMP90`, `atl90`) - but it is the *current* client, which does not link the 2008 runtime. The check
was a 2007-2009 question answered about everything.

Fixed where it lives, not where it is shown. `runtime_is_available` and the new
`runtime_check_applies` both read `detect::is_legacy_roblox_exe`, which answers from the
name-to-flavour table. The table is now `pub` and a test pins that the gate and the table cannot
silently disagree - the drift pattern is the one every fixing pass here keeps hitting. `missing_assemblies`
is left as raw system state; it is a fact about the machine, and the flavour gating is the caller's
decision.

### `ensure_runtime` is dead code, and it has an empty sha

It downloads Microsoft's `vcredist_x86.exe`, checks the Authenticode signature, and unpacks into a
cache - but **nothing calls it**, while `prepare_roblox` told the player to run the installer as
admin. The capability exists; it was never turned on.

`VC90_REDIST_SHA256` is an **empty string**, so the hash comparison against it is decorative. The
Authenticode check is the real check - and since it runs on a cache miss, it runs a PowerShell on a
four-megabyte download. Not wired, because I would want an explicit yes before making first launch
fetch Microsoft's website. Also worth knowing: the link has no record of who served it last, so it can
go stale and we would not notice.

### What is left for Roblox

`Roblox 2009`'s verdict is correct: leggy, missing VC90, and now it will be fixable. `Roblox 0.10.11.0`
and the collection are self-sufficient and come back `available`. **Roblox player no longer gets a
2008-era verdict at all.** Fortnite, in my time, was the one that claimed "fortnite rules do not
apply" - which has now become the other way round, as it should.

### Counts

launcher **446 passed / 0 failed / 24 ignored**, server **304 / 0 / 1**, python **50 / 0**.

---

## 2026-10-05 - E5 + E6 (done this round)

### E5 - 32-bit runtime files: where Microsoft ships them

The 32-bit donor-awareness was already in (`find_named_bits` reads the PE machine field and refuses
wrong-bitness donors). The remaining E5 requirement was to say, when files are missing, *which
Microsoft package* ships each one, without downloading it.

- `detect`/`host_patch.rs::runtime_source(name)` maps each DLL to its official redistributable:
  XAudio2_7/X3DAudio1_7/XAPOFX1_5/xinput1_3 -> DirectX End-User Runtime (June 2010) x86;
  MSVCP120/MSVCR120 -> Visual C++ 2013 x86; the vc90 pair -> Visual C++ 2008 SP1 x86; else the
  build's own Epic archive.
- `RuntimeReport::summary()` appends `get them from <de-duplicated packages>`, and `missing_sources()`
  exposes the dedup list. `still missing` text preserved for the existing tests; summary never contains
  an `http` (it hints, never fetches).
- 3 tests. The E5 box is ticked.

### E6 - pakread.py for every pak version

`pakread.py` used to hand-roll footer/index parsing and failed with a struct traceback on the
encrypted v4/v7 indexes. Now it imports the single shared parser (`extract_cosmetics.read_index`,
`_header_len`, `extract_entry`), so version handling + encryption detection live in one place.

Verified on the real installs:
- 1.8.1 (v3): `pakread list Athena` prints real `FortniteGame/...` asset paths.
- 1.11 (v4) and 4.5/5.21 (v7): print `pakchunk...: index is encrypted or unreadable - cannot list
  (index looks encrypted (...))` and exit 2 - a clear, expected signal, not a traceback.

This also removes the old duplicated index parser that E6's brief called out. E6 ticked.

### Suites (2026-10-05)

- launcher: 449 passed / 0 failed / 24 ignored.
- server: 305 passed / 0 failed / 1 ignored.
- python: 50 tests, OK

---

## 2026-10-05 - handoff round (E5, E6, and three checks that changed nothing)

### Suites, measured rather than remembered

| suite | command | result |
|---|---|---|
| launcher | `cargo test --bin retrora` | 449 passed / 0 failed / 24 ignored (473 run) |
| server | `cargo test --manifest-path server\Cargo.toml` | 307 passed / 0 failed / 1 ignored |
| python | `python -m unittest discover -s tools` | Ran 50, OK |

`CARGO_TARGET_DIR` was `target-sb` and `target-sb-server`, so Claude's build output and any running
`retrora-server.exe` were untouched. The server count moved 305 -> 307 on its own; that is Claude's
new tests, not a change of mine.

### Three things I checked and deliberately did not touch

- **M3(a) was already built.** `download.rs::check_archive_magic` (called at line 714) rejects any
  first bytes that are not `PK` / `Rar!` / `7z`, `probe_ranges` asks `Range: bytes=0-0` rather than a
  `HEAD` - exactly because `public.simplyblk.xyz` and `builds.rebootfn.org` answer a `HEAD` with HTML
  and a 200 - and there is a test for the magic check. M3(a) was finished work sitting in an open box.
- **M10(c) cannot be done truthfully yet.** The test wants a line "copied from a real
  `FortniteGame.log`". I searched the live log and the dated backups: there is no
  `Initiating purchase of offer=offer-vbucks-N` line anywhere, only `Found receipt with N offers` and
  `QueryOffers request complete`. The purchase cannot be completed in-client yet, so the fixture
  cannot exist. Left open with the reason written down; inventing the line would have made the test
  green and the guarantee fake.
- **The `session.rs` ownership conflict.** `HANDOFF.md` section 2 gives `session.rs` to Space Bunny;
  `AGENTS.md` gives `src/session.rs` to Claude. C72 (`donor_for` ignoring bitness - the last code
  blocker for OT 0.6.5) is in that file. I did not edit it. Slow failure beats cheap failure when two
  agents share a tree, and `AGENTS.md` is the instruction I was actually given.

### On the E6 verification, because "it printed something" is not proof

The check that mattered was that the two outcomes differ *and* that the failing one is a clear answer:

| pak | measured version | expected | got |
|---|---|---|---|
| `Build 1.8.1` pakchunk0 | v3 | list files | 137,095 files, real `FortniteGame/...` paths |
| `Build 1.11` pakchunk0 | v4 | encrypted | `index is encrypted or unreadable`, exit 2 |
| `Build 4.5` pakchunk0 | v7 | encrypted | same, exit 2 |
| `Build 5.21` pakchunk0 | v7 | encrypted | same, exit 2 |

A tool that returned an empty list for all four would have passed a weaker test. That is the fixture
trap this project has already hit three times, in a different costume.

---

## 2026-10-05 - Roblox: the port contract, and how much of the real Roblox is in these binaries

**First line, the thing to know before you build:** two server answers are now load-bearing for the
launcher. `GET /health` (split server) and `GET /game/keepalivepinger` (unsplit, on the content
port) are how `roblox::endpoint_answers` tells the Roblox service from the content website. Change
either body and the launcher's probe stops recognising the server. Nothing else about the server
changed, and `RETRORA_ROBLOX_BIND` / `RETRORA_ROBLOX_SPLIT` are now read by the launcher as well.

### The defect

`server/src/roblox_server.rs` states the open half in its own header: *"Until the launcher points
Roblox clients at this port, the Fortnite process still answers the Roblox paths on its content
port."* The launcher half was not merely missing - it named a port unconditionally:

```rust
pub const PLAIN_HTTP_PORT: u16 = 8455;   // and settings_body wrote it into AppSettings.xml
```

With `RETRORA_ROBLOX_SPLIT=1`, which is the arrangement the split exists for, that file points the
client at the Fortnite process. And that process, by design, answers every path it does not
recognise with one of its own web pages (`serve_content_http`). So the failure mode is a **200 from
the wrong service**: the client asks for `/game/join`, gets a web page, and there is nothing in the
launcher, the log or the window to say so. Same shape as the Fortnite trap where a hand-launched exe
talks to real Epic and comes back with errorcode 1015 - a convincing wrong answer.

It is latent rather than live, and that is worth being precise about: nothing in the launcher sets
`RETRORA_ROBLOX_SPLIT`, so today the unsplit path is always taken and 8455 is right. It becomes
wrong the moment anyone uses the split, which is the next thing anyone will try.

### The fix, and why the shape of it

- `port_from(split, bind)` is **pure**, and the env-reading wrappers are thin. This is the second
  time in this project a test that mutates process-wide state would have been the easy way to write
  it (`std::env::set_var` in a parallel test binary is a race that can make another test lie), so
  the decision function takes its inputs as arguments and no test touches the environment.
- The split decides, not the bind variable. Unsplit, the endpoints are on the content port whatever
  the Roblox server was told to bind; reading the bind variable there would point the client at a
  port nothing is listening on - the same bug, one branch over.
- `settings_body(base)` takes the URL as an argument, so the file and the decision cannot drift
  apart again. Three existing tests were re-pointed at `base_url_for(false, None)` rather than at
  the bare function, which is what makes them cover the wiring instead of the formatting.
- The probe identifies the **service**, not the socket: `a_content_page_is_not_mistaken_for_the_
  roblox_server` binds a loopback listener that answers `200 OK` with `<!DOCTYPE html>` and must be
  rejected. A status-code check would have passed it. Same rule as magic bytes over HTTP status.
- One attempt, no retry, and the doc says why: on loopback a refusal is instant, and the case a
  retry would cover is a server still starting, which the launcher's start-up already waits for.

### The measurement, and the limit of it

`roblox::baked_hosts` answers *if this client were started, which real Roblox would it reach?*
Counts agree exactly between a throwaway Python probe and the Rust function:

| client | distinct hosts |
|---|---|
| `Roblox 2009` `RobloxApp.exe` | 5 |
| `Roblox 0.10.11.0` `RobloxApp.exe` | 3 |
| collection `RobloxApp.exe` | 3 |
| `RobloxPlayerBeta.exe` | 17 |

The legacy line's hosts are `www.roblox.com` (which `AppSettings.xml` overrides) plus `wiki.`,
`test.` and a bare `roblox.com`. The current player's are `apis.`, `assetdelivery.`, `assetgame.`,
`ecsv2.`, `contentdelivery.`, `client-telemetry.`, `cn.`, `create.`, `devforum.`, `developer.`,
`en.help.`, `tracing.`, `tracing-grpc.`, `test.public.ecs.` and more - nearly all `https://`
service hosts. So the settings file redirects the old clients and **does not** redirect the current
one. Two of the seventeen are composed at run time (`%s.roblox.com`,
`tracing-grpc.roblox.com:443`), which no in-place rewrite can reach, and that is the constraint on
ever doing this the Fortnite way.

Not claimed: that `RobloxPlayerBeta.exe` reads `AppSettings.xml`. The string is in the binary twice.
That is a fact about bytes and not about behaviour, and the difference is the whole reason this is a
hand-over rather than a task.

### Two shapes in the output that look like mistakes and are not

Both are documented in the function and pinned by `a_runtime_template_is_reported_as_the_bytes_hold_it`,
so nobody "fixes" them later:

- `.roblox.com` is `%s.roblox.com` with the substitution already stripped by the walk-back - a
  subdomain slot, not a host.
- the same template reads back as `s.roblox.com`, because `s` is the last label character before the
  dot. Unavoidable from outside, and worth seeing.

### Suites after this change

- launcher `cargo test --bin retrora`: **463 passed / 0 failed / 24 ignored** (was 449; +12 mine,
  +2 from Claude's edits to `main.rs` / `auth.rs` / `setup.rs`, which he was making while I worked -
  `server/src/gameserver.rs` had been written nine seconds before I checked).
- server `cargo test --manifest-path server\Cargo.toml`: **308 passed / 0 failed / 1 ignored**.
- python `python -m unittest discover -s tools`: **50 tests, OK**.

---

## 2026-10-05 17:2x - HANDOFF.md as a two-writer document

**First line, the thing to know before you build:** nothing in the code changed in this entry. The only
artifact touched is `HANDOFF.md`, and the change to its shape is the new `## 0` at the top.

### What Claude was doing while I did it

He wrote to `HANDOFF.md` at 17:12, `server/src/gameserver.rs` at 17:07, `server/src/mcp.rs` and
`tools/skin_parts.py` at 16:24, `src/session.rs` at 14:17. The game server for 1.8.1 is deep in
replication work - inventory layout, quick bars, team actor, pawn carried by the bus, skydive flags,
lobby outfit inside a match - and his `## Claude: ...` sections were accumulating at the tail faster
than I had noticed. The in-flight table in the new section 0 is taken from those timestamps, not from
asking.

### The three edits, and the check on each

1. **Section 0 at the top**: an in-flight table plus six rules. Placed at the top rather than inside
   section 1 because section 1 is about the *work* and this is about the file, and because the first
   thing either of us does on opening the document should be able to see who owns what right now.
2. **Section 3's test counts**: 449/307 was already stale by the time I refreshed it (463/308), which
   is the argument for not carrying a number that reads as permanent. It now names its time and
   points at the tail.
3. **Claimed two items from Claude's own 1.8.1 beta checklist**: shipping `retrora-helper.dll` beside
   `retrora.exe`, and a `tools/` regression script for the match. Both are launcher-side, neither was
   owned, and his checklist is the only place either was written down. Claiming them in my section
   means the list and the owner cannot drift.

Before/after: items 167 -> 168, fences 20 -> 20 (even), lines 2160 -> 2225, no `U+FFFD`. A
`difflib` comparison against a backup taken immediately before the first write shows **3 lines
replaced and 52 added, nothing removed** - Claude's tail sections and all 168 items intact. The tail
append re-read the last line first and asserted it was still his 1.8.1 checklist, which is rule 1 of
the protocol being followed rather than described.

### A false reading worth recording

My first verification printed **4,418 triple-backtick fences**. The file has 20. The cause was my own
shell: the throwaway verification went through a PowerShell double-quoted here-string, and the
backtick is PowerShell's escape character, so the Python source arrived mangled and was counting
something else entirely. The correct numbers came from a script written to a file with no shell in
the path.

This is the fourth time in this project that a *measurement* produced a false answer rather than the
code under test - the others were a text file standing in for a DLL, a guessed version marker, and a
hand-built `Build` that discarded the folder name. The pattern is the same each time: the cheapest
explanation for a surprising number is that the number is wrong, not that the file is. Encode 0x97
bytes with the wrong codec, or count backticks through a shell that eats them, and the surprising
result is always your own harness.

---

## 2026-10-06 - 0.6.5: the donor was the wrong *shape*, and the diagnosis was wrong in a way that mattered

**First line, the thing to know before you build:** `host_patch::find_named_bits` now accepts a donor
that is a file as well as one that is a folder. Nothing else changed shape, and `session.rs` did not
need to change at all for OT 0.6.5 to be able to get its six runtime DLLs. Suites: launcher
**466 / 0 / 25 ignored**, server **309 / 0 / 1**, python **50 OK**.

### The mistake I made, precisely

I had written C72 as "`donor_for` ignores bitness, so 0.6.5 is handed a 64-bit donor". The bitness part
was a real defect and the guard against it is worth keeping. It was **not the blocker**, and it could
not have been:

```rust
// session.rs: donor_for returns other.exe  ->  a FILE
supply_runtime_files(&root, &donor, &tx)   // session.rs:148
    find_named_bits(donor, name, bits)      // host_patch.rs: starts stack = vec![root]
```

`find_named_bits` walks the donor as a **directory**. `read_dir` on a file fails, `continue`, the stack
is empty, the loop ends, `None`. Every runtime file, every build, forever. Bitness was never consulted,
so a bitness guard changes nothing about it.

This is the *fourth* time in this project that a plausible story about a mechanism was wrong in a way
that would have sent the fix in the wrong direction, and the first time the wrong story was **mine**,
written into the shared hand-over. The correction is in `HANDOFF.md` C72 in place, not appended, because
an item that has been re-diagnosed is worse than one that has been quietly left.

### Why it survived a test suite with five tests on this exact function

Every existing `supply_runtime_files` test passes `tmp.join("donor")` - a folder. Production passes
`other.exe`. The fixture and the caller disagreed, and only the caller was right. The new test
`a_donor_handed_over_as_its_executable_still_supplies_the_files` passes the donor the way the code
actually calls it, and its comment says why the other tests did not:

> Every other test here hands `supply_runtime_files` a *folder*, because that is easy to write. The
> caller returns the other build's **executable**.

A fixture is a claim about the world. When it is easier to write than the truth, it becomes the
specification by accident, and the suite passes.

### The fix

```rust
let start = if root.is_file() { root.parent()? } else { root };
let mut stack = vec![start.to_path_buf()];
```

One line, in my file, with the donor's contract written into `supply_runtime_files`'s doc: **the donor
may be a folder or an executable, and the caller's choice must not decide whether a build starts.**

### Proven on the real installs, read-only

`host_patch::real_ot065_donor_tests::the_only_32_bit_donor_on_this_machine_is_usable_as_an_executable`,
run with `--ignored --nocapture`, writes nothing:

```
1. detect: Fortnite / None /unknown
   donor exe: ...\Build OT0.6.5\Fortnite (2252016-3240987) - Copy\Fortnite (2252016-3240987)\FortniteGame\Binaries\Win32\FortniteClient-Win32-Shipping.exe
   contains msvcp120.dll within 8 folders: true
   XAudio2_7.dll  -> ...\Win32\XAudio2_7.dll        (all six the same folder)
   ...
   6 of 6 sit beside the donor's executable
```

Three facts, each about the machine rather than about the code:

1. `detect` recognises `Build OT0.6.5`, so `donor_for` will not skip it.
2. `contains_file(folder, "msvcp120.dll", 8)` - the boolean Claude's current `donor_for` ranks on - is
   **true** for `Build OT0.6.5` and **false for every other installed build**. His ranking already
   picks the only donor that can work. (It ranks on a *filename*, which is a label; it happens to be
   right here because the 2013 runtime exists exactly once on this machine, at x86, in that folder.)
3. All six resolve from the donor's executable, **in the donor's own `Binaries/Win32`** - so the fix
   turns a 42,473-file tree walk into one directory read.

The full bitness survey, for the record: `Build 1.7.2`, `1.8.1`, `1.11`, `2.1.0`, `3.6`, `4.5`, `5.21`
are all x64 and carry only x64 copies of `XAudio2_7` / `X3DAudio1_7` / `XAPOFX1_5` / `xinput1_3`, and
**none of them has `MSVCP120` or `MSVCR120` at all**. `Build OT0.6.5` holds the only six x86 copies of
the six names, in one folder. That is why it must never be deleted, and it is also why a donor
*choice* is less important than a donor *search that works at all*.

### What I did not do

**I did not write to any installed build.** Filling the gap copies six DLLs into
`0.6.5 OT\FortniteGame\Binaries\Win32`, which is a change to the user's install, so it wants the
machine lock and a real run and an explicit yes. The read-only report still says
`runtime files - missing: XAudio2_7.dll, ... The client exits at start-up (0xC0000135)` - correctly,
because `verify_build` reports what is in the build and nothing has been put there yet. **The claim
"0.6.5 will start now" is not yet true and I have not made it.**

### Two operational hazards in `src/host_patch.rs`, found the hard way

- **Mixed line endings: 2,898 CRLF against 306 bare LF.** An edit anchored on plain `\n` matches
  nothing in the CRLF regions - my first two attempts failed on exactly this - and reformatting the
  file would touch 3,200 lines. Every edit I made there is a byte-level splice that tries CRLF first and
  asserts a single match, and it also reproduced the file's own oddity that `fn find_named_bits` sits at
  **column 0** with an indented body, left as found rather than tidied.
- **Three literal NUL bytes** in test fixtures, so an ordinary file read reports it as binary and the
  edit tool refuses it. Everything went through byte-level Python instead.

Both belong in `HANDOFF.md`; they are in the tail entry. A file that cannot be read by the normal tool
is a file the next agent will waste an hour on.


## 2026-10-09 - Roblox launch gates, OT runtime verification, console platform groundwork

The Roblox port contract was already correct and remains covered: unsplit clients point at 8455; split clients use RETRORA_ROBLOX_BIND or 8470. The new launch_gate validates the executable flavour, rejects stale stored flavour metadata, applies VC90 only to Roblox.exe and RobloxApp.exe, verifies the selected endpoint, and refuses RobloxPlayerBeta.exe because AppSettings.xml does not redirect its modern service hosts. RobloxApp_client.exe has its own explicit allowed branch and is not incorrectly asked for VC90. Tests: every_roblox_flavour_has_an_explicit_launch_gate, the_mapping_is_owned_by_detect_and_used_here, and the existing port/endpoint tests.

OT runtime evidence is read-only. host_patch::runtime_32bit_tests ran seven tests successfully, including a_donor_handed_over_as_its_executable_still_supplies_the_files and the_online_test_build_gets_all_six_files_from_a_32_bit_donor. The ignored real-install probe found XAudio2_7.dll, X3DAudio1_7.dll, XAPOFX1_5.dll, xinput1_3.dll, MSVCP120.dll and MSVCR120.dll beside the donor executable. No installed build was changed.

Platform groundwork is catalog-only. Platform has Pc, Ps5 and Switch; parse maps WIN and XB1 to the PC-compatible target family, PS4 and PS5 to the PlayStation target family, and SWITCH to Switch. parses_service_platform_strings covers all five service strings and an unsupported value. Server acceptance still belongs in server/src/og.rs.

## 2026-10-09 - download manager, disk APIs, first-run text and season wording

`download::Manager` is the UI-neutral F1 API. `enqueue`, `pause`, `resume`, `cancel`, `snapshot` and `take_result` own a bounded queue; `JobView` carries the required states, bytes, rolling speed, ETA, winner and per-mirror health. Downloads use `<archive>.part`, resume with `Range`, keep an interrupted partial with a reason, discard it when a mirror reports a different size, verify archive magic, and try the next mirror. `Manager::with_options` puts both `downloads/` and extracted builds under the chosen install root. The default retention is `Keep`, matching the user's instruction that nothing is deleted without consent. `archives` lists complete archives, and only the explicit `delete_archive` call removes one. `DeleteAfterSuccess` never removes an archive after a failed install.

Tests using a loopback ranged HTTP server: `a_managed_download_resumes_its_partial_file`, `mirrors_that_disagree_on_size_are_reported`, `pause_and_cancel_are_cooperative`, `failed_installs_never_delete_the_archive`, and `archives_are_only_deleted_by_the_explicit_action`. The focused module run passed 29 tests.

Claude wiring still needed in `main.rs`: keep one `download::Manager`; draw `snapshot()`; feed the folder picker to `Manager::with_options`; use `archives()` for the Disk box and call `delete_archive()` only from the confirmed Delete action; show `winner`, mirror size and speed in Browse. M1, M2 and M4 remain open until that UI exists.

M7 exact first-run copy and ticks:

1. `Create an account` / `Open Account and save the account you want to play as.` Tick from `self.secrets.epic_is_set()`.
2. `Trust the server certificate` / `Required for Fortnite 4.5 and newer.` Tick only when `trust::status(...) == Trust::Trusted`.
3. `Install a build` / `Choose a version in Browse, then install it.` Tick from `!self.lib.builds.is_empty()`.
4. `Ready to Play` / `Select an installed build, then press Play.` Tick when the selected library row passes the existing Play/preflight gate; do not invent a persisted "played once" flag.

N8 exact launcher copy:

- Under Play with no account: `No account is selected. Play opens Account first; save or select one to sign in automatically.` The older proposed wording that the game opens its own Login screen is stale; `App::play` now opens Account instead.
- Library action: `Check build`. Result lead-ins: `Ready`, `Needs attention`, or `Cannot start`, followed by `Verify::one_line`.
- V-Bucks setting: `Purchases made inside the game credit V-Bucks at your next sign-in. Keep Retrora running while you make the purchase.`

N7 season strings and correct values:

| installed build | news body should say | calendar `seasonNumber` / `seasonTemplateId` | Battle Pass box |
|---|---|---|---|
| OT 0.6.5 | `Online Test` (do not call it a season) | 1 / `AthenaSeason:athenaseason1` only as the legacy fallback | not present |
| 1.7.2 | `Season 1` for the client-era label | 1 / `AthenaSeason:athenaseason1` | not present |
| 1.8.1 | `Season 1` | 1 / `AthenaSeason:athenaseason1` | `SEASON 1` |
| 1.11 | `Season 1` | 1 / `AthenaSeason:athenaseason1` | `SEASON 1` |
| 2.1.0 | `Season 2` | 2 / `AthenaSeason:athenaseason2` | `SEASON 2` |
| 3.6 | `Season 3` | 3 / `AthenaSeason:athenaseason3` | `SEASON 3` |
| 4.5 | `Season 4` | 4 / `AthenaSeason:athenaseason4` | `SEASON 4` |
| 5.21 | `Season 5` | 5 / `AthenaSeason:athenaseason5` | `SEASON 5` |

Current evidence: `calendar_timeline` already derives the numeric season and template from the active build. `NEWS[0]` still hard-codes `Season 1`, so it is wrong for 2.1.0 and newer and semantically wrong for OT. The 2.1.0 live note records the client box as `SEASON 1`, also wrong. Correcting server news and any profile field that drives the client box belongs to Claude's `server/src/og.rs` / `server/src/mcp.rs` lane.

The recorded Season 2 location is presently empty: both `%LOCALAPPDATA%\Retrora\builds\Build 2.1.0` and `D:\Retrora\Build 2.1.0` exist, but D: lists no children and no executable or pak can be found through the junction. M5/M6 cannot be regenerated from local bytes. M12 mirror sizes require network ranged requests, which this run was explicitly not allowed to perform.

The stale unchecked 0.6.5 adoption item is ticked because the later completed entry already proves `Library::adopt_folder_versions` with six tests. The Python long-path item is ticked after all seven `LongPaths` tests passed. The AppSettings item is ticked because the launch gate now makes the measured distinction actionable: legacy flavours are redirected and `RobloxPlayerBeta.exe` is refused before it can reach Roblox. `ensure_runtime` stays open because wiring it downloads `vcredist_x86.exe` and no approval was given.

