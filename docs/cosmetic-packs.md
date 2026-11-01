# Cosmetic packs

A cosmetic pack is how a custom cosmetic gets into Retrora: one zip holds the item and every file each client needs to show it.
Admins upload packs at **admin.retrora.org > Cosmetics > Upload a cosmetic pack**, or with `POST /api/v1/admin/cosmetics/packs`
(multipart field `pack`, admin token). A pack is approved as soon as it is uploaded.

The format is open: a pack can carry files of any type, and the server stores and lists types it doesn't know. That is how
extensions add their own kinds of content without the server changing.

## The zip

```
NeonRaider.zip
  cosmetic.json        the item (required, at the top of the zip)
  NeonRaider_P.pak     real assets for the Windows game, cooked for one build
  neon.png             a texture for the browser game and the locker page
  icon.png             an icon
  ext/whatever.bin     a file for an extension
```

## cosmetic.json

```json
{
  "format": 1,
  "kind": "outfit",
  "name": "Neon Raider",
  "description": "Glows in the storm.",
  "rarity": "legendary",
  "base": "AthenaCharacter:CID_028_Athena_Commando_F",
  "template": "AthenaCharacter:CID_Retrora_NeonRaider",
  "everyone": false,
  "payloads": [
    { "type": "pak", "file": "NeonRaider_P.pak", "build": "1.8.1", "cl": 3729133, "platform": "windows" },
    { "type": "texture", "file": "neon.png" },
    { "type": "icon", "file": "icon.png" },
    { "type": "my-extension", "file": "ext/whatever.bin", "any": "fields you like" }
  ]
}
```

| field | |
|---|---|
| `format` | `1`. A server refuses a format it doesn't read, and says which one it reads. |
| `kind` | One of the kinds at `GET /api/v1/cosmetics/kinds`: outfit, backpack, pickaxe, glider, contrail, emote, wrap, banner, loadingscreen, music, spray, emoji, toy, hat, pet, victorypose, bus, consumableemote, charactercosmetic. These cover every Fortnite season, not only 1.8.1. |
| `name`, `description` | Up to 40 and 200 characters. |
| `rarity` | common, uncommon, rare, epic, legendary, mythic, exotic, transcendent, marvel, dc, icon, dark, frozen, lava, shadow, slurp, starwars, gaminglegends. Defaults to common. |
| `base` | An official template id of that kind. It's what a build without this pack's assets shows instead. |
| `template` | The item id that your pak's assets define. Required when the pack has a pak, and it must not be an official item's id: a pack never changes an item every player already has. |
| `everyone` | `true` gives the item to every player. Otherwise an admin grants it to accounts on the Cosmetics page. |
| `payloads` | 1 to 64 entries. Each has a `type` (letters, digits, `-`, `_`, `.`), usually a `file` path inside the zip (no `..`, no drive letters), and any other fields you want. The whole entry is kept as `meta`. |

### Payload types Retrora reads

| type | what it is | who uses it |
|---|---|---|
| `pak` | Cooked UE4 content for one build: `build` (the version, e.g. `1.8.1`) and/or `cl` (its changelist), plus `platform` (default `windows`). The file must end in `.pak` and contain a UE4 pak footer. | Every Windows launcher downloads the paks cooked for the build it is about to start, checks each one's size, SHA-256 and pak footer, and puts it in `FortniteGame\Content\Paks\~retrora`. |
| `texture` | A PNG (up to 1 MB, a power of two on each side up to 1024) painted on `base`. At most one per pack. | The browser game and the locker page. |
| `icon` | A PNG icon. | Listed for clients and extensions. |
| `material-texture` | A PNG painted over one official material's colour texture, with `material` naming that material (e.g. `/Game/Characters/Player/Female/Medium/Bodies/F_MED_Commando_01/Materials/TV20/F_MED_Commando_Body_TV20.F_MED_Commando_Body_TV20`). Written by the Creator Suite's Skin Studio for every painted texture besides the main one, whose `texture` payload carries the same `material` field. | Stored for a future PC pak cooker and for extensions. |
| anything else | Stored by SHA-256 and listed with its `meta`. | Extensions. |

## How each client gets it

- **Windows (the real game).** Before a build starts, the launcher calls
  `GET /api/v1/cosmetics/packs?type=pak&platform=windows&version=<v>&cl=<cl>`. It brings `Paks\~retrora` in line with that list:
  it downloads what's missing, deletes what's no longer listed, and gives every pak a `.sig` file. The engine mounts every pak
  under `Paks`, so the pack's assets load like the game's own. Every player gets every pack, so players see each other's items.
- **The item itself.** The game services read the client's build from its `User-Agent`. They give the pack's `template` only to a
  build that has the pack's pak. Any other build gets `base` (for a granted item) or nothing (for an `everyone` item). This is
  required: 1.8.1 crashes on a shop or locker card whose asset it can't load.
- **The browser game** uses the `texture` payload, as custom skins already did.
- **Extensions** read `GET /api/v1/cosmetics/packs` (every approved payload, with `meta`) and fetch files from
  `GET /api/v1/cosmetics/files/<sha256>`.

## What was tested (2026-10-17, Windows 1.8.1)

- 1.8.1's own paks are **pak version 3** with the 44-byte footer, and the game mounts paks through its signing precacher.
- An added pak with **no `.sig`** beside it crashed the game before its log opened (`0xc0000005`).
- The same pak **with a `.sig`** (a copy of one of the game's own) mounted: the game read it at start-up, logged only `Pak chunk
  signature verification failed` (a warning), then signed in and loaded the lobby. The launcher therefore writes a `.sig` beside
  every pack pak.
- Not yet tested: a pak with real cooked cosmetic assets, which is the next step once one exists. Cook it with the engine version
  of its build (1.8.1 is UE 4.19-era content at pak version 3), with the item's definition at the usual cosmetics path, for example
  `/Game/Athena/Items/Cosmetics/Characters/CID_Retrora_NeonRaider`.

## Limits

- Pack items with their own `template` can't go in the item shop. A bought item stays in the player's profile for every build
  they play, and a build without the pak would crash on it. Grant them instead, or set `everyone`.
- Up to 1 GB per pack. The web admin panel's nginx allows uploads that large (`client_max_body_size` in the admin vhost).

### Audio (2026-11-01)

| type | what it is | who uses it |
|---|---|---|
| `audio` | A sound file: a music pack's track, an emote's song. MP3, Ogg (Vorbis or Opus), WAV, FLAC, M4A or AAC, by extension (`mp3`, `ogg`, `oga`, `opus`, `wav`, `flac`, `m4a`, `aac`) and checked by its first bytes, up to 64 MB, at most one per pack. | Stored and listed for clients and extensions. The Creator Suite's Cosmetic pack page adds it; a `music` pack's default base is `AthenaMusicPack:Retrora_Default`. |
