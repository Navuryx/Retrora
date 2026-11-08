"""Retrora cosmetic packs (`docs/cosmetic-packs.md`), without Blender: the checks the server makes, and writing and reading
the zip. The Blender add-on (`retrora_creator.py`) uses this; so do the tests (`python test_retrora_pack.py`)."""
import json
import struct
import zipfile

FORMAT = 1
KINDS = ["outfit", "backpack", "pickaxe", "glider", "contrail", "emote", "wrap", "banner", "loadingscreen", "music", "spray",
         "emoji", "toy", "hat", "pet", "victorypose", "bus", "consumableemote", "charactercosmetic"]
RARITIES = ["common", "uncommon", "rare", "epic", "legendary", "mythic", "exotic", "transcendent", "marvel", "dc", "icon",
            "dark", "frozen", "lava", "shadow", "slurp", "starwars", "gaminglegends"]
TEXTURE_MAX_BYTES = 1 << 20
TEXTURE_MAX_SIDE = 1024

# The official item each kind is drawn on when a build has no assets of the pack's own (the default outfit and tools).
DEFAULT_BASE = {
    "outfit": "AthenaCharacter:CID_005_Athena_Commando_M_Default",
    "pickaxe": "AthenaPickaxe:DefaultPickaxe",
    "glider": "AthenaGlider:DefaultGlider",
    "emote": "AthenaDance:EID_DanceMoves",
    "backpack": "AthenaBackpack:BID_001_BlueSquire",
    "music": "AthenaMusicPack:Retrora_Default",
}

# A pack's song or sound (the Creator Suite's `pack.rs` and the server check the same): by extension, and by its first bytes.
AUDIO_EXTENSIONS = ("mp3", "ogg", "oga", "opus", "wav", "flac", "m4a", "aac")
AUDIO_MAX_BYTES = 64 * 1024 * 1024


def audio_format(data):
    """What audio the bytes are, from their start: mp3, ogg, wav, flac, m4a or aac; None when they are none of these."""
    if data[:3] == b"ID3" or (len(data) > 2 and data[0] == 0xFF and data[1] & 0xE6 == 0xE2):
        return "mp3"
    if data[:4] == b"OggS":
        return "ogg"
    if data[:4] == b"RIFF" and data[8:12] == b"WAVE":
        return "wav"
    if data[:4] == b"fLaC":
        return "flac"
    if data[4:8] == b"ftyp":
        return "m4a"
    if len(data) > 2 and data[0] == 0xFF and data[1] & 0xF6 == 0xF0:
        return "aac"
    return None


def png_size(data):
    """(width, height) of a PNG, or None when it is not one."""
    if len(data) < 24 or data[:8] != b"\x89PNG\r\n\x1a\n" or data[12:16] != b"IHDR":
        return None
    return struct.unpack(">II", data[16:24])


def power_of_two(n):
    return n > 0 and n & (n - 1) == 0


def nearest_texture_side(n):
    """The power of two to scale a texture side to: the nearest one, at most TEXTURE_MAX_SIDE."""
    side = 1
    while side * 2 <= min(max(n, 1), TEXTURE_MAX_SIDE):
        side *= 2
    if side < TEXTURE_MAX_SIDE and n - side > side * 2 - n:
        side *= 2
    return side


def check(meta, texture=None, audio=None):
    """What the server would refuse about a pack, as sentences (empty when it is fine). `audio`: the audio payload's bytes."""
    problems = []
    if meta.get("format") != FORMAT:
        problems.append(f"format must be {FORMAT}.")
    if meta.get("kind") not in KINDS:
        problems.append(f"kind must be one of: {', '.join(KINDS)}.")
    name = meta.get("name", "")
    if not name.strip() or len(name) > 40:
        problems.append("name needs 1 to 40 characters.")
    if len(meta.get("description", "")) > 200:
        problems.append("description is at most 200 characters.")
    if meta.get("rarity", "common") not in RARITIES:
        problems.append(f"rarity must be one of: {', '.join(RARITIES)}.")
    base = meta.get("base", "")
    if ":" not in base:
        problems.append("base must be an official template id, like AthenaCharacter:CID_005_Athena_Commando_M_Default.")
    payloads = meta.get("payloads", [])
    if not 1 <= len(payloads) <= 64:
        problems.append("a pack has 1 to 64 payloads.")
    for p in payloads:
        f = p.get("file", "")
        if ".." in f.replace("\\", "/").split("/") or ":" in f or f.startswith(("/", "\\")):
            problems.append(f"payload file {f!r} must be a plain path inside the zip.")
    if sum(1 for p in payloads if p.get("type") == "texture") > 1:
        problems.append("at most one texture per pack.")
    sounds = [p for p in payloads if p.get("type") == "audio"]
    if len(sounds) > 1:
        problems.append("at most one audio file per pack.")
    for p in sounds:
        if p.get("file", "").rsplit(".", 1)[-1].lower() not in AUDIO_EXTENSIONS:
            problems.append(f"the audio must end in one of: {', '.join(AUDIO_EXTENSIONS)}.")
    if audio is not None:
        if audio_format(audio) is None:
            problems.append("the audio file is not MP3, Ogg, WAV, FLAC or M4A/AAC inside.")
        if len(audio) > AUDIO_MAX_BYTES:
            problems.append("the audio is over 64 MB.")
    if any(p.get("type") == "pak" for p in payloads) and not meta.get("template"):
        problems.append("a pack with a pak needs its own template id.")
    if texture is not None:
        size = png_size(texture)
        if size is None:
            problems.append("the texture must be a PNG.")
        else:
            w, h = size
            if not (power_of_two(w) and power_of_two(h)) or max(w, h) > TEXTURE_MAX_SIDE:
                problems.append(f"the texture is {w}x{h}; each side must be a power of two up to {TEXTURE_MAX_SIDE}.")
        if len(texture) > TEXTURE_MAX_BYTES:
            problems.append("the texture is over 1 MB.")
    return problems


def build_meta(kind, name, description="", rarity="common", base="", everyone=False, files=()):
    """cosmetic.json for a pack made of `files`: (type, path inside the zip) pairs."""
    return {
        "format": FORMAT,
        "kind": kind,
        "name": name,
        "description": description,
        "rarity": rarity,
        "base": base or DEFAULT_BASE.get(kind, ""),
        "everyone": bool(everyone),
        "payloads": [{"type": t, "file": f} for t, f in files],
    }


def write_pack(path, meta, files):
    """Writes the zip: cosmetic.json at the top, then `files` ({path inside the zip: bytes}). Refuses a pack the server would."""
    texture = next((files.get(p["file"]) for p in meta["payloads"] if p.get("type") == "texture"), None)
    audio = next((files.get(p["file"]) for p in meta["payloads"] if p.get("type") == "audio"), None)
    problems = check(meta, texture, audio)
    missing = [p["file"] for p in meta["payloads"] if p.get("file") and p["file"] not in files]
    if missing:
        problems.append("missing from the pack: " + ", ".join(missing))
    if problems:
        raise ValueError(" ".join(problems))
    with zipfile.ZipFile(path, "w", zipfile.ZIP_DEFLATED) as z:
        z.writestr("cosmetic.json", json.dumps(meta, indent=2))
        for name, data in files.items():
            z.writestr(name, data)


def read_pack(path):
    """(cosmetic.json, {path: bytes}) from a pack."""
    with zipfile.ZipFile(path) as z:
        meta = json.loads(z.read("cosmetic.json"))
        files = {n: z.read(n) for n in z.namelist() if n != "cosmetic.json" and not n.endswith("/")}
    return meta, files
