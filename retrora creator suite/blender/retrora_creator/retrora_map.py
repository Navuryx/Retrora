"""Retrora maps (`*.rmap.json`, written by the Creator Suite's Map and lobby maker), without Blender: reading and writing them, and
turning their places into Blender's. The Blender add-on uses this; so do the tests (`python test_retrora_map.py`).

A map is in the game's centimetres with X forward, Y right and Z up (left-handed). Blender is in metres with Z up and -Y forward,
right-handed, as Blender's own glTF importer places a Retrora .glb: game (x, y, z) cm is Blender (-y, -x, z) / 100 m, and a turn
about up of `yaw` degrees in the game is -yaw in Blender.
"""
import copy
import json
import math

FORMAT = 1
KINDS = ("lobby", "island")
ITEM_TYPES = ("prop", "spawn", "loot", "lamp", "spot", "plant")


def to_blender(p):
    """A game place (cm) as Blender's (m)."""
    x, y, z = p
    return (-y / 100.0, -x / 100.0, z / 100.0)


def from_blender(p):
    """A Blender place (m) as the game's (cm), the inverse of `to_blender`."""
    bx, by, bz = p
    return [-by * 100.0, -bx * 100.0, bz * 100.0]


def yaw_to_blender(degrees):
    """A game turn about up (degrees) as Blender's rotation about Z (radians)."""
    return math.radians(-degrees)


def yaw_from_blender(radians):
    deg = -math.degrees(radians)
    # Kept in -180..180, as the map maker shows it.
    return (deg + 180.0) % 360.0 - 180.0


def problems(m):
    """What the map maker would not open about a map, as sentences (empty when it is fine)."""
    out = []
    if m.get("format") != FORMAT:
        out.append(f"format must be {FORMAT}.")
    if m.get("kind") not in KINDS:
        out.append("kind must be lobby or island.")
    if not str(m.get("name", "")).strip():
        out.append("the map needs a name.")
    for i, item in enumerate(m.get("items", [])):
        if item.get("type") not in ITEM_TYPES:
            out.append(f"item {i + 1} has an unknown type {item.get('type')!r}.")
        if len(item.get("position", [])) != 3:
            out.append(f"item {i + 1} needs a position of three numbers.")
    t = m.get("terrain")
    if t is not None:
        n = t.get("n", 0)
        if n < 2 or len(t.get("heights", [])) != n * n:
            out.append("the terrain needs n x n heights.")
        if t.get("paint") and len(t["paint"]) != n * n:
            out.append("the terrain's paint needs n x n entries.")
    return out


def load(path):
    with open(path, encoding="utf-8") as f:
        m = json.load(f)
    found = problems(m)
    if found:
        raise ValueError("Not a Retrora map: " + " ".join(found))
    return m


def save(path, m):
    found = problems(m)
    if found:
        raise ValueError(" ".join(found))
    with open(path, "w", encoding="utf-8") as f:
        json.dump(m, f, indent=2)


def terrain_mesh(m):
    """The terrain as Blender vertices (m) and quads, row by row from the back left as the map stores it; None without terrain."""
    t = m.get("terrain")
    if not t:
        return None
    n, ground, heights = t["n"], m["ground"], t["heights"]
    cell = ground / (n - 1)
    verts = []
    for j in range(n):
        for i in range(n):
            verts.append(to_blender((-ground / 2 + i * cell, -ground / 2 + j * cell, heights[j * n + i])))
    faces = []
    for j in range(n - 1):
        for i in range(n - 1):
            a = j * n + i
            # Wound to face up in Blender (counter-clockwise seen from above, after the axis turn).
            faces.append((a, a + n, a + n + 1, a + 1))
    return verts, faces


def heights_from(m, verts):
    """New terrain heights (cm) from the Blender vertices of `terrain_mesh` (same count and order), sculpted or not."""
    t = m["terrain"]
    if len(verts) != t["n"] * t["n"]:
        raise ValueError("The terrain mesh no longer has its grid of points (vertices were added or removed); sculpt it, do not remesh it.")
    return [round(v[2] * 100.0, 3) for v in verts]


def item_place(item):
    """(Blender location, rotation about Z, uniform scale) for an item."""
    return to_blender(item["position"]), yaw_to_blender(item.get("yaw", 0.0)), item.get("scale", 1.0)


def item_moved(item, location, rotation_z, scale):
    """The item, moved to a Blender object's place; everything else about it is kept as it was."""
    out = copy.deepcopy(item)
    out["position"] = [round(v, 3) for v in from_blender(location)]
    out["yaw"] = round(yaw_from_blender(rotation_z), 3)
    out["scale"] = round(max(scale, 0.01), 4)
    return out


def item_label(item):
    kind = item.get("type", "item")
    detail = {"plant": item.get("kind", ""), "loot": f"rarity {item.get('tier', 0)}", "spawn": f"team {item.get('team', 0)}", "spot": f"slot {item.get('slot', 0) + 1}"}.get(kind, "")
    return f"{item.get('name', kind)} ({kind}{', ' + detail if detail else ''})"


def without_items(m):
    """The map's own settings (name, sky, camera...), kept on the Blender collection so an export puts them back."""
    return {k: v for k, v in m.items() if k not in ("items", "terrain")}
