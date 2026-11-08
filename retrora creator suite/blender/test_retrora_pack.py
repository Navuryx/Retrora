"""Tests for retrora_pack.py (no Blender needed): python test_retrora_pack.py"""
import os
import struct
import sys
import tempfile
import zlib

sys.path.insert(0, os.path.join(os.path.dirname(os.path.abspath(__file__)), "retrora_creator"))
import retrora_pack as rp  # noqa: E402


def png(w, h):
    def chunk(kind, data):
        return struct.pack(">I", len(data)) + kind + data + struct.pack(">I", zlib.crc32(kind + data) & 0xFFFFFFFF)
    raw = b"".join(b"\x00" + b"\x80\x40\xc0\xff" * w for _ in range(h))
    return b"\x89PNG\r\n\x1a\n" + chunk(b"IHDR", struct.pack(">IIBBBBB", w, h, 8, 6, 0, 0, 0)) + chunk(b"IDAT", zlib.compress(raw)) + chunk(b"IEND", b"")


def test_a_pack_round_trips():
    meta = rp.build_meta("outfit", "Umbral", "A dark coat and a glowing blade.", "dark", files=[("texture", "umbral.png"), ("icon", "icon.png")])
    assert meta["base"] == "AthenaCharacter:CID_005_Athena_Commando_M_Default"
    files = {"umbral.png": png(256, 256), "icon.png": png(64, 64)}
    with tempfile.TemporaryDirectory() as d:
        path = os.path.join(d, "Umbral.zip")
        rp.write_pack(path, meta, files)
        back, got = rp.read_pack(path)
    assert back == meta and got == files


def test_what_the_server_would_refuse_is_refused():
    good = rp.build_meta("outfit", "Ok", files=[("texture", "t.png")])
    assert rp.check(good, png(512, 512)) == []
    assert rp.check(good, png(500, 512)), "not a power of two"
    assert rp.check(good, png(2048, 2048)), "too big"
    assert rp.check(dict(good, kind="sword"))
    assert rp.check(dict(good, name="x" * 41))
    assert rp.check(dict(good, rarity="ultra"))
    assert rp.check(dict(good, payloads=[{"type": "texture", "file": "../escape.png"}]))
    assert rp.check(dict(good, payloads=[{"type": "pak", "file": "a.pak"}])), "a pak needs a template"
    try:
        with tempfile.TemporaryDirectory() as d:
            rp.write_pack(os.path.join(d, "x.zip"), good, {})
        raise AssertionError("a missing file is refused")
    except ValueError as e:
        assert "missing" in str(e)


def test_texture_sides_round_to_a_power_of_two():
    assert [rp.nearest_texture_side(n) for n in (1, 300, 700, 1024, 4096)] == [1, 256, 512, 1024, 1024]
    assert rp.png_size(png(8, 4)) == (8, 4)


def test_audio_and_the_newer_kinds_match_the_creator_suite():
    meta = rp.build_meta("music", "Night Drive", files=[("audio", "song.mp3")])
    assert meta["base"] == "AthenaMusicPack:Retrora_Default"
    assert rp.build_meta("emote", "Wave")["base"] == "AthenaDance:EID_DanceMoves"
    assert rp.build_meta("backpack", "Satchel")["base"] == "AthenaBackpack:BID_001_BlueSquire"
    assert rp.check(meta, audio=b"ID3\x04\x00") == []
    assert rp.check(meta, audio=b"MZ\x90\x00"), "a program renamed .mp3 is refused"
    assert rp.check(dict(meta, payloads=[{"type": "audio", "file": "song.mid"}]))
    assert rp.check(dict(meta, payloads=[{"type": "audio", "file": "a.mp3"}, {"type": "audio", "file": "b.ogg"}]))
    for data, kind in [(b"OggS\x00", "ogg"), (b"RIFF\x00\x00\x00\x00WAVE", "wav"), (b"fLaC", "flac"), (b"\x00\x00\x00\x20ftypM4A ", "m4a")]:
        assert rp.audio_format(data) == kind
    with tempfile.TemporaryDirectory() as d:
        path = os.path.join(d, "Night.zip")
        rp.write_pack(path, meta, {"song.mp3": b"ID3\x04\x00rest"})
        back, files = rp.read_pack(path)
    assert back == meta and files["song.mp3"].startswith(b"ID3")


if __name__ == "__main__":
    for name, fn in list(globals().items()):
        if name.startswith("test_"):
            fn()
            print("ok", name)
