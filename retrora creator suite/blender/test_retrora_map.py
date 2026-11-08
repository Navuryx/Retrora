"""Tests for retrora_map.py (no Blender needed): python test_retrora_map.py"""
import json
import math
import os
import sys
import tempfile

sys.path.insert(0, os.path.join(os.path.dirname(os.path.abspath(__file__)), "retrora_creator"))
import retrora_map as rm  # noqa: E402


def small_map():
    return {
        "format": 1, "name": "Test Island", "kind": "island", "ground": 1000.0, "ground_color": [70, 120, 60], "sky": [140, 185, 235],
        "daylight": 1.0, "camera": {"yaw": 0.6, "pitch": -0.5, "reach": 900.0, "target": [0.0, 0.0, 0.0]},
        "items": [
            {"name": "Spawn 1", "position": [300.0, -200.0, 50.0], "yaw": 90.0, "scale": 1.0, "type": "spawn", "team": 0},
            {"name": "Pine", "position": [-100.0, 100.0, 20.0], "yaw": -30.0, "scale": 1.2, "type": "plant", "kind": "pine", "variant": 7},
            {"name": "Lamp", "position": [0.0, 0.0, 0.0], "yaw": 0.0, "scale": 1.0, "type": "lamp", "color": [255, 200, 130], "radius": 400.0, "strength": 0.9},
        ],
        "terrain": {"n": 3, "heights": [0.0, 10.0, 20.0, 30.0, 40.0, 50.0, 60.0, 70.0, 80.0], "paint": [0, 0, 0, 0, 4, 0, 0, 0, 0]},
        "water": 5.0,
    }


def test_places_turn_into_blenders_and_back():
    # Forward in the game is Blender's -Y, right is Blender's -X, up stays up; centimetres become metres.
    assert rm.to_blender((100.0, 0.0, 0.0)) == (-0.0, -1.0, 0.0)
    assert rm.to_blender((0.0, 100.0, 0.0)) == (-1.0, -0.0, 0.0)
    assert rm.to_blender((0.0, 0.0, 250.0))[2] == 2.5
    for p in [(12.5, -40.0, 3.0), (-500.0, 260.0, -12.0)]:
        back = rm.from_blender(rm.to_blender(p))
        assert all(abs(a - b) < 1e-6 for a, b in zip(back, p)), back
    # A turn in the game turns an object the same way in Blender: its front follows the game's forward direction.
    for yaw in (0.0, 30.0, 90.0, -135.0):
        r = rm.yaw_to_blender(yaw)
        game_dir = (math.cos(math.radians(yaw)) * 100.0, math.sin(math.radians(yaw)) * 100.0, 0.0)
        blender_front = (math.sin(r), -math.cos(r), 0.0)
        expect = rm.to_blender(game_dir)
        assert all(abs(a - b) < 1e-6 for a, b in zip(blender_front, expect)), (yaw, blender_front, expect)
        assert abs(rm.yaw_from_blender(r) - yaw) < 1e-6


def test_terrain_goes_out_as_a_grid_that_faces_up_and_comes_back_sculpted():
    m = small_map()
    verts, faces = rm.terrain_mesh(m)
    assert len(verts) == 9 and len(faces) == 4
    # Every face's normal points up in Blender (counter-clockwise seen from above).
    for f in faces:
        a, b, c = (verts[k] for k in f[:3])
        nz = (b[0] - a[0]) * (c[1] - a[1]) - (b[1] - a[1]) * (c[0] - a[0])
        assert nz > 0, f
    sculpted = [list(v) for v in verts]
    sculpted[4][2] += 1.0
    heights = rm.heights_from(m, sculpted)
    assert heights[4] == 140.0 and heights[0] == 0.0
    try:
        rm.heights_from(m, sculpted[:-1])
        raise AssertionError("a remeshed terrain is refused")
    except ValueError as e:
        assert "grid" in str(e)


def test_an_item_moves_and_keeps_everything_else():
    item = small_map()["items"][1]
    loc, rot, scale = rm.item_place(item)
    moved = rm.item_moved(item, (loc[0] + 1.0, loc[1], loc[2]), rot, scale * 2)
    # One metre along Blender's X is one metre to the left in the game (-Y); the rest is kept.
    assert moved["position"] == [-100.0, 0.0, 20.0]
    assert moved["yaw"] == -30.0 and moved["scale"] == 2.4
    assert moved["kind"] == "pine" and moved["variant"] == 7 and moved["type"] == "plant"
    assert item["position"] == [-100.0, 100.0, 20.0], "the original is untouched"
    assert rm.item_label(item) == "Pine (plant, pine)"


def test_a_map_saves_and_loads_and_bad_ones_are_named():
    m = small_map()
    with tempfile.TemporaryDirectory() as d:
        path = os.path.join(d, "test.rmap.json")
        rm.save(path, m)
        assert rm.load(path) == m
        with open(path, "w") as f:
            json.dump(dict(m, format=2), f)
        try:
            rm.load(path)
            raise AssertionError("format 2 is refused")
        except ValueError as e:
            assert "format" in str(e)
    assert rm.problems(dict(m, kind="arena"))
    assert rm.problems(dict(m, items=[{"type": "dragon", "position": [0, 0, 0]}]))
    assert rm.problems(dict(m, terrain={"n": 3, "heights": [0.0] * 8}))
    assert set(rm.without_items(m)) == {"format", "name", "kind", "ground", "ground_color", "sky", "daylight", "camera", "water"}


if __name__ == "__main__":
    for name, fn in list(globals().items()):
        if name.startswith("test_"):
            fn()
            print("ok", name)
