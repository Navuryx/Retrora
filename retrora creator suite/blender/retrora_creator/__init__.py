"""Retrora Creator for Blender: make a Retrora cosmetic pack from a model and its texture, or open one; and open a Retrora map
(from the Creator Suite's Map and lobby maker), edit its layout and terrain, and save it back.

Install: Edit > Preferences > Add-ons > Install, and pick a zip of this `retrora_creator` folder. The panel is in the 3D
view's sidebar (N), tab "Retrora".

Export: the active object's colour texture (the image node feeding Base Color) becomes the pack's texture, scaled to a power
of two, with an icon from it; the object itself goes in as `model.glb` (an extension payload, for the creator suite's tools).
The fields in the panel become `cosmetic.json`. Import: reads a pack, fills the panel, paints the texture on the active
object and brings in `model.glb` when the pack has one. The checks are the server's (`retrora_pack.check`). A song (MP3, Ogg,
WAV, FLAC or M4A) can go in a pack as its `audio`.

Maps (`retrora_map`): import makes a collection with the terrain as a mesh (sculpt it with Blender's own brushes; keep its grid),
the water as a plane, each lamp as a point light, and every other item (props, plants, spawns, loot, party spots) as an empty you
can move, turn about Z and scale. Export writes the map back with the new places and heights; everything else about each item, and
the map's own settings, comes back as it was.
"""
import json
import os
import tempfile

import bpy
from bpy.props import BoolProperty, EnumProperty, PointerProperty, StringProperty
from bpy_extras.io_utils import ExportHelper, ImportHelper

from . import retrora_map as rm
from . import retrora_pack as rp

bl_info = {
    "name": "Retrora Creator",
    "author": "Navuryx",
    "version": (1, 1, 0),
    "blender": (3, 6, 0),
    "location": "View3D > Sidebar > Retrora",
    "description": "Make and open Retrora cosmetic packs, and edit Retrora maps",
    "category": "Import-Export",
}


class RetroraPackSettings(bpy.types.PropertyGroup):
    kind: EnumProperty(name="Kind", items=[(k, k.title(), "") for k in rp.KINDS], default="outfit")
    item_name: StringProperty(name="Name", default="My Skin", maxlen=40)
    description: StringProperty(name="Description", default="", maxlen=200)
    rarity: EnumProperty(name="Rarity", items=[(r, r.title(), "") for r in rp.RARITIES], default="rare")
    base: StringProperty(name="Base item", default="", description="The official item a build without this pack shows. Empty: the default for the kind")
    everyone: BoolProperty(name="Give to every player", default=False)
    include_model: BoolProperty(name="Include the model (glTF)", default=True)
    audio_path: StringProperty(name="Song", default="", subtype="FILE_PATH", description="An MP3, Ogg, WAV, FLAC or M4A to put in the pack (music packs, emotes)")


def colour_image(obj):
    """The image feeding the first material's Base Color, else the first image texture in it."""
    for slot in getattr(obj, "material_slots", []):
        mat = slot.material
        if not mat or not mat.use_nodes:
            continue
        nodes = mat.node_tree.nodes
        for node in nodes:
            if node.type == "BSDF_PRINCIPLED":
                link = next(iter(node.inputs["Base Color"].links), None)
                if link and link.from_node.type == "TEX_IMAGE" and link.from_node.image:
                    return link.from_node.image
        for node in nodes:
            if node.type == "TEX_IMAGE" and node.image:
                return node.image
    return None


def png_bytes(image, side_w, side_h):
    """The image scaled to side_w x side_h, as PNG bytes (the original is left as it was)."""
    copy = image.copy()
    try:
        copy.scale(side_w, side_h)
        with tempfile.TemporaryDirectory() as work:
            path = os.path.join(work, "out.png")
            copy.filepath_raw = path
            copy.file_format = "PNG"
            copy.save()
            with open(path, "rb") as f:
                return f.read()
    finally:
        bpy.data.images.remove(copy)


class RETRORA_OT_export_pack(bpy.types.Operator, ExportHelper):
    """Save the active object as a Retrora cosmetic pack"""
    bl_idname = "retrora.export_pack"
    bl_label = "Export Retrora pack"
    filename_ext = ".zip"
    filter_glob: StringProperty(default="*.zip", options={"HIDDEN"})

    def execute(self, context):
        settings = context.scene.retrora_pack
        obj = context.active_object
        if obj is None:
            self.report({"ERROR"}, "Select the object to export.")
            return {"CANCELLED"}
        image = colour_image(obj)
        if image is None:
            self.report({"ERROR"}, "The object needs a material with an image texture on Base Color.")
            return {"CANCELLED"}
        w, h = image.size
        files = {"texture.png": png_bytes(image, rp.nearest_texture_side(w), rp.nearest_texture_side(h)), "icon.png": png_bytes(image, 256, 256)}
        listed = [("texture", "texture.png"), ("icon", "icon.png")]
        if settings.include_model:
            with tempfile.TemporaryDirectory() as work:
                glb = os.path.join(work, "model.glb")
                bpy.ops.object.select_all(action="DESELECT")
                obj.select_set(True)
                bpy.ops.export_scene.gltf(filepath=glb, export_format="GLB", use_selection=True)
                with open(glb, "rb") as f:
                    files["model.glb"] = f.read()
            listed.append(("gltf", "model.glb"))
        song = bpy.path.abspath(settings.audio_path) if settings.audio_path.strip() else ""
        if song:
            ext = os.path.splitext(song)[1].lstrip(".").lower()
            try:
                with open(song, "rb") as f:
                    files[f"audio.{ext}"] = f.read()
            except OSError as problem:
                self.report({"ERROR"}, f"Could not read the song: {problem}")
                return {"CANCELLED"}
            listed.append(("audio", f"audio.{ext}"))
        meta = rp.build_meta(settings.kind, settings.item_name, settings.description, settings.rarity, settings.base.strip(), settings.everyone, listed)
        try:
            rp.write_pack(self.filepath, meta, files)
        except ValueError as problem:
            self.report({"ERROR"}, str(problem))
            return {"CANCELLED"}
        self.report({"INFO"}, f"Saved {os.path.basename(self.filepath)}. Upload it at admin.retrora.org > Cosmetics.")
        return {"FINISHED"}


class RETRORA_OT_import_pack(bpy.types.Operator, ImportHelper):
    """Open a Retrora cosmetic pack"""
    bl_idname = "retrora.import_pack"
    bl_label = "Import Retrora pack"
    filename_ext = ".zip"
    filter_glob: StringProperty(default="*.zip", options={"HIDDEN"})

    def execute(self, context):
        try:
            meta, files = rp.read_pack(self.filepath)
        except Exception as problem:  # not a zip, no cosmetic.json, bad JSON
            self.report({"ERROR"}, f"Not a Retrora pack: {problem}")
            return {"CANCELLED"}
        settings = context.scene.retrora_pack
        if meta.get("kind") in rp.KINDS:
            settings.kind = meta["kind"]
        if meta.get("rarity") in rp.RARITIES:
            settings.rarity = meta["rarity"]
        settings.item_name = meta.get("name", "")[:40]
        settings.description = meta.get("description", "")[:200]
        settings.base = meta.get("base", "")
        settings.everyone = bool(meta.get("everyone"))
        payload = {p.get("type"): p.get("file") for p in meta.get("payloads", [])}
        work = tempfile.mkdtemp(prefix="retrora-pack-")
        if payload.get("gltf") in files:
            glb = os.path.join(work, "model.glb")
            with open(glb, "wb") as f:
                f.write(files[payload["gltf"]])
            bpy.ops.import_scene.gltf(filepath=glb)
        texture = files.get(payload.get("texture"))
        obj = context.active_object
        if texture and obj is not None and obj.type == "MESH":
            path = os.path.join(work, "texture.png")
            with open(path, "wb") as f:
                f.write(texture)
            image = bpy.data.images.load(path)
            image.pack()
            mat = obj.active_material or bpy.data.materials.new(meta.get("name", "Retrora"))
            if obj.active_material is None:
                obj.data.materials.append(mat)
            mat.use_nodes = True
            nodes, links = mat.node_tree.nodes, mat.node_tree.links
            bsdf = next((n for n in nodes if n.type == "BSDF_PRINCIPLED"), None) or nodes.new("ShaderNodeBsdfPrincipled")
            tex = nodes.new("ShaderNodeTexImage")
            tex.image = image
            links.new(tex.outputs["Color"], bsdf.inputs["Base Color"])
        self.report({"INFO"}, f"Opened {meta.get('name', 'the pack')}.")
        return {"FINISHED"}


# ---- Maps ------------------------------------------------------------------------------------------------------------------

EMPTY_LOOK = {"prop": "CUBE", "plant": "CONE", "spawn": "SINGLE_ARROW", "loot": "CUBE", "spot": "CIRCLE"}


def map_collection(context):
    """The Retrora map collection the active object is in, else the first one in the file."""
    obj = context.active_object
    if obj is not None:
        for c in obj.users_collection:
            if "retrora_map" in c:
                return c
    return next((c for c in bpy.data.collections if "retrora_map" in c), None)


class RETRORA_OT_import_map(bpy.types.Operator, ImportHelper):
    """Open a Retrora map: terrain, water, lamps and an empty for every other item"""
    bl_idname = "retrora.import_map"
    bl_label = "Import Retrora map"
    filename_ext = ".json"
    filter_glob: StringProperty(default="*.rmap.json;*.json", options={"HIDDEN"})

    def execute(self, context):
        try:
            m = rm.load(self.filepath)
        except (OSError, ValueError) as problem:
            self.report({"ERROR"}, str(problem))
            return {"CANCELLED"}
        col = bpy.data.collections.new(f"Retrora map: {m['name']}")
        context.scene.collection.children.link(col)
        col["retrora_map"] = json.dumps(rm.without_items(m))
        col["retrora_path"] = self.filepath
        mesh = rm.terrain_mesh(m)
        if mesh is not None:
            verts, faces = mesh
            data = bpy.data.meshes.new("Retrora terrain")
            data.from_pydata(verts, [], faces)
            data.update()
            terrain = bpy.data.objects.new("Retrora terrain", data)
            # Its grid size and paint come back with the heights.
            terrain["retrora_terrain"] = json.dumps({k: v for k, v in m["terrain"].items() if k != "heights"})
            col.objects.link(terrain)
        if m.get("water") is not None:
            data = bpy.data.meshes.new("Retrora water")
            half = m["ground"] * 0.8 / 100.0
            data.from_pydata([(-half, -half, 0.0), (half, -half, 0.0), (half, half, 0.0), (-half, half, 0.0)], [], [(0, 1, 2, 3)])
            water = bpy.data.objects.new("Retrora water", data)
            water.location = (0.0, 0.0, m["water"] / 100.0)
            water["retrora_water"] = True
            col.objects.link(water)
        for item in m.get("items", []):
            location, rotation, scale = rm.item_place(item)
            if item["type"] == "lamp":
                light = bpy.data.lights.new(item.get("name", "Lamp"), "POINT")
                light.color = [c / 255.0 for c in item.get("color", [255, 255, 255])]
                light.energy = 1500.0 * item.get("strength", 1.0)
                light.use_custom_distance = True
                light.cutoff_distance = item.get("radius", 400.0) / 100.0
                obj = bpy.data.objects.new(rm.item_label(item), light)
                # The lamp's glow is 1.5 m up its post.
                obj.location = (location[0], location[1], location[2] + 1.5 * scale)
            else:
                obj = bpy.data.objects.new(rm.item_label(item), None)
                obj.empty_display_type = EMPTY_LOOK.get(item["type"], "PLAIN_AXES")
                obj.empty_display_size = {"prop": 0.5, "plant": 1.5, "spawn": 0.6, "loot": 0.3, "spot": 0.45}.get(item["type"], 0.5)
                obj.location = location
            obj.rotation_euler = (0.0, 0.0, rotation)
            obj.scale = (scale, scale, scale)
            obj["retrora_item"] = json.dumps(item)
            col.objects.link(obj)
        self.report({"INFO"}, f"Opened {m['name']}: {len(m.get('items', []))} items. Export it back when done.")
        return {"FINISHED"}


class RETRORA_OT_export_map(bpy.types.Operator, ExportHelper):
    """Save the Retrora map back: items' new places, the sculpted terrain and the water level"""
    bl_idname = "retrora.export_map"
    bl_label = "Export Retrora map"
    filename_ext = ".json"
    filter_glob: StringProperty(default="*.rmap.json;*.json", options={"HIDDEN"})

    def invoke(self, context, event):
        col = map_collection(context)
        if col is not None and col.get("retrora_path"):
            self.filepath = col["retrora_path"]
        return super().invoke(context, event)

    def execute(self, context):
        col = map_collection(context)
        if col is None:
            self.report({"ERROR"}, "Import a Retrora map first: no Retrora map collection here.")
            return {"CANCELLED"}
        m = json.loads(col["retrora_map"])
        m["items"] = []
        for obj in col.objects:
            if "retrora_item" in obj:
                item = json.loads(obj["retrora_item"])
                location = tuple(obj.location)
                if item["type"] == "lamp":
                    location = (location[0], location[1], location[2] - 1.5 * obj.scale[0])
                m["items"].append(rm.item_moved(item, location, obj.rotation_euler[2], obj.scale[0]))
            elif "retrora_terrain" in obj:
                terrain = json.loads(obj["retrora_terrain"])
                m["terrain"] = dict(terrain, heights=[0.0] * (terrain["n"] ** 2))
                world = obj.matrix_world
                try:
                    m["terrain"]["heights"] = rm.heights_from(m, [tuple(world @ v.co) for v in obj.data.vertices])
                except ValueError as problem:
                    self.report({"ERROR"}, str(problem))
                    return {"CANCELLED"}
            elif obj.get("retrora_water"):
                m["water"] = round(obj.location[2] * 100.0, 3)
        try:
            rm.save(self.filepath, m)
        except (OSError, ValueError) as problem:
            self.report({"ERROR"}, str(problem))
            return {"CANCELLED"}
        col["retrora_path"] = self.filepath
        self.report({"INFO"}, f"Saved {os.path.basename(self.filepath)}: {len(m['items'])} items. Open it in the Creator Suite's map maker.")
        return {"FINISHED"}


class RETRORA_PT_panel(bpy.types.Panel):
    bl_label = "Retrora Creator"
    bl_space_type = "VIEW_3D"
    bl_region_type = "UI"
    bl_category = "Retrora"

    def draw(self, context):
        settings = context.scene.retrora_pack
        col = self.layout.column()
        for prop in ("kind", "item_name", "description", "rarity", "base", "everyone", "include_model", "audio_path"):
            col.prop(settings, prop)
        col.separator()
        col.operator(RETRORA_OT_export_pack.bl_idname, icon="EXPORT")
        col.operator(RETRORA_OT_import_pack.bl_idname, icon="IMPORT")
        col.separator()
        col.label(text="Maps")
        col.operator(RETRORA_OT_import_map.bl_idname, icon="IMPORT")
        col.operator(RETRORA_OT_export_map.bl_idname, icon="EXPORT")


CLASSES = (RetroraPackSettings, RETRORA_OT_export_pack, RETRORA_OT_import_pack, RETRORA_OT_import_map, RETRORA_OT_export_map, RETRORA_PT_panel)


def menu_export(self, _context):
    self.layout.operator(RETRORA_OT_export_pack.bl_idname, text="Retrora cosmetic pack (.zip)")
    self.layout.operator(RETRORA_OT_export_map.bl_idname, text="Retrora map (.rmap.json)")


def menu_import(self, _context):
    self.layout.operator(RETRORA_OT_import_pack.bl_idname, text="Retrora cosmetic pack (.zip)")
    self.layout.operator(RETRORA_OT_import_map.bl_idname, text="Retrora map (.rmap.json)")


def register():
    for cls in CLASSES:
        bpy.utils.register_class(cls)
    bpy.types.Scene.retrora_pack = PointerProperty(type=RetroraPackSettings)
    bpy.types.TOPBAR_MT_file_export.append(menu_export)
    bpy.types.TOPBAR_MT_file_import.append(menu_import)


def unregister():
    bpy.types.TOPBAR_MT_file_import.remove(menu_import)
    bpy.types.TOPBAR_MT_file_export.remove(menu_export)
    del bpy.types.Scene.retrora_pack
    for cls in reversed(CLASSES):
        bpy.utils.unregister_class(cls)
