"""The add-on's map import and export, run against a small stand-in for Blender's `bpy` (no Blender needed):
python test_addon_maps.py. It imports a map, moves things as a user would in Blender, exports, and checks what was saved."""
import json
import os
import sys
import tempfile
import types

HERE = os.path.dirname(os.path.abspath(__file__))


class Props(dict):
    """Blender's ID custom properties: obj["key"]."""


class Vector(tuple):
    pass


class Matrix:
    def __init__(self, obj):
        self.obj = obj

    def __matmul__(self, co):
        # Location only (the test does not rotate or scale the terrain).
        return Vector(co[k] + self.obj.location[k] for k in range(3))


class Vertex:
    def __init__(self, co):
        self.co = list(co)


class Mesh:
    def __init__(self, name):
        self.name, self.vertices = name, []

    def from_pydata(self, verts, _edges, _faces):
        self.vertices = [Vertex(v) for v in verts]

    def update(self):
        pass


class Light:
    def __init__(self, name, kind):
        self.name, self.type, self.color, self.energy = name, kind, [1, 1, 1], 0.0
        self.use_custom_distance, self.cutoff_distance = False, 0.0


class Obj(Props):
    def __init__(self, name, data):
        super().__init__()
        self.name, self.data = name, data
        self.location, self.rotation_euler, self.scale = [0.0, 0.0, 0.0], [0.0, 0.0, 0.0], [1.0, 1.0, 1.0]
        self.users_collection = []
        self.empty_display_type, self.empty_display_size = "PLAIN_AXES", 1.0
        self.matrix_world = Matrix(self)

    def __setattr__(self, name, value):
        # Blender turns an assigned tuple into its own mutable vector.
        if name in ("location", "rotation_euler", "scale"):
            value = list(value)
        super().__setattr__(name, value)


class Objects(list):
    def __init__(self, owner):
        super().__init__()
        self.owner = owner

    def link(self, obj):
        self.append(obj)
        obj.users_collection.append(self.owner)


class Collection(Props):
    def __init__(self, name):
        super().__init__()
        self.name, self.objects, self.children = name, Objects(self), types.SimpleNamespace(link=lambda c: None)


class Store(list):
    def __init__(self, make):
        super().__init__()
        self.make = make

    def new(self, *args):
        made = self.make(*args)
        self.append(made)
        return made


def fake_bpy():
    bpy = types.ModuleType("bpy")
    bpy.data = types.SimpleNamespace(collections=Store(Collection), meshes=Store(Mesh), objects=Store(Obj), lights=Store(Light), images=Store(lambda *a: None))
    bpy.path = types.SimpleNamespace(abspath=lambda p: p)
    base = type("Base", (), {})
    bpy.types = types.SimpleNamespace(Operator=base, Panel=type("Panel", (), {}), PropertyGroup=type("PropertyGroup", (), {}), Scene=type("Scene", (), {}),
                                      TOPBAR_MT_file_export=None, TOPBAR_MT_file_import=None)
    bpy.utils = types.SimpleNamespace(register_class=lambda c: None, unregister_class=lambda c: None)
    bpy.ops = types.SimpleNamespace()
    props = types.ModuleType("bpy.props")
    for name in ("BoolProperty", "EnumProperty", "PointerProperty", "StringProperty"):
        setattr(props, name, lambda *a, **k: None)
    extras = types.ModuleType("bpy_extras")
    io = types.ModuleType("bpy_extras.io_utils")

    class Helper:
        filepath = ""

        def invoke(self, context, event):
            return {"RUNNING_MODAL"}

    io.ImportHelper = io.ExportHelper = Helper
    extras.io_utils = io
    sys.modules.update({"bpy": bpy, "bpy.props": props, "bpy_extras": extras, "bpy_extras.io_utils": io})
    return bpy


def test_a_map_comes_in_moves_and_goes_back_out():
    bpy = fake_bpy()
    sys.path.insert(0, HERE)
    import retrora_creator as addon  # noqa: E402

    from test_retrora_map import small_map
    m = small_map()
    with tempfile.TemporaryDirectory() as d:
        path = os.path.join(d, "test.rmap.json")
        with open(path, "w") as f:
            json.dump(m, f)
        reports = []
        context = types.SimpleNamespace(scene=types.SimpleNamespace(collection=types.SimpleNamespace(children=types.SimpleNamespace(link=lambda c: None))), active_object=None)
        op = addon.RETRORA_OT_import_map()
        op.filepath, op.report = path, lambda kind, text: reports.append(text)
        assert op.execute(context) == {"FINISHED"}, reports
        col = bpy.data.collections[0]
        names = [o.name for o in col.objects]
        assert names[:2] == ["Retrora terrain", "Retrora water"], names
        terrain, water = col.objects[0], col.objects[1]
        lamp = next(o for o in col.objects if isinstance(o.data, Light))
        assert abs(lamp.data.cutoff_distance - 4.0) < 1e-6 and abs(lamp.location[2] - 1.5) < 1e-6
        spawn = next(o for o in col.objects if o.name.startswith("Spawn 1"))
        assert spawn.empty_display_type == "SINGLE_ARROW"
        # In "Blender": move the spawn 2 m along X, raise the terrain's middle 1 m, lower the water 10 cm, lift the lamp 0.5 m.
        spawn.location[0] += 2.0
        terrain.data.vertices[4].co[2] += 1.0
        water.location[2] -= 0.1
        lamp.location[2] += 0.5
        context.active_object = spawn
        out = os.path.join(d, "back.rmap.json")
        op = addon.RETRORA_OT_export_map()
        op.filepath, op.report = out, lambda kind, text: reports.append(text)
        assert op.execute(context) == {"FINISHED"}, reports
        with open(out) as f:
            back = json.load(f)
    # Two metres along Blender's X is two metres to the game's left (-Y).
    spawn_back = next(i for i in back["items"] if i["name"] == "Spawn 1")
    assert spawn_back["position"] == [300.0, -400.0, 50.0], spawn_back
    assert back["terrain"]["heights"][4] == 140.0 and back["terrain"]["paint"] == m["terrain"]["paint"]
    assert abs(back["water"] - (-5.0)) < 1e-6
    lamp_back = next(i for i in back["items"] if i["type"] == "lamp")
    assert lamp_back["position"] == [0.0, 0.0, 50.0] and lamp_back["radius"] == 400.0
    # Everything not moved comes back as it was, the map's own settings too.
    pine = next(i for i in back["items"] if i["type"] == "plant")
    assert pine == next(i for i in m["items"] if i["type"] == "plant")
    for key in ("name", "kind", "ground", "sky", "camera", "daylight"):
        assert back[key] == m[key], key
    assert len(back["items"]) == len(m["items"])


if __name__ == "__main__":
    test_a_map_comes_in_moves_and_goes_back_out()
    print("ok test_a_map_comes_in_moves_and_goes_back_out")
