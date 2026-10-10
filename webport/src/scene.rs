//! The island's placed meshes: buildings, props and everything else a level places with a static mesh, as the game streams them.
//!
//! Map levels (`/Game/Athena/Maps/**`) place actors in world space; a building foundation (`LF_*`, `BuildingFoundation*`) also
//! streams other levels (`AdditionalWorlds`) at its own transform, which is how every POI building gets onto the island. An
//! actor's mesh is set on the actor (`StaticMesh`), on its root component, or in its blueprint's defaults (the class default
//! object or its StaticMeshComponent template), possibly in a parent blueprint. Packages are read as the page supplies them:
//! [`Scene::wanted`] says which ones are needed next.

use crate::island;
use crate::mesh;
use crate::package::{Package, Props, Value};
use std::collections::{HashMap, HashSet};

/// A transform as its three (scaled) axes and its translation.
pub type Xform = [f32; 12];

pub const IDENTITY: Xform = [1.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0];

/// UE's `FRotationMatrix` (pitch about Y, yaw about Z, roll about X; degrees), with a scale per axis.
pub fn from_trs(loc: (f32, f32, f32), rot: (f32, f32, f32), scale: (f32, f32, f32)) -> Xform {
    let (p, y, r) = (rot.0.to_radians(), rot.1.to_radians(), rot.2.to_radians());
    let (sp, cp, sy, cy, sr, cr) = (p.sin(), p.cos(), y.sin(), y.cos(), r.sin(), r.cos());
    let x = [cp * cy, cp * sy, sp];
    let yv = [sr * sp * cy - cr * sy, sr * sp * sy + cr * cy, -sr * cp];
    let z = [-(cr * sp * cy + sr * sy), cy * sr - cr * sp * sy, cr * cp];
    [
        x[0] * scale.0, x[1] * scale.0, x[2] * scale.0,
        yv[0] * scale.1, yv[1] * scale.1, yv[2] * scale.1,
        z[0] * scale.2, z[1] * scale.2, z[2] * scale.2,
        loc.0, loc.1, loc.2,
    ]
}

/// An `FTransform`: rotation as a quaternion (x, y, z, w), translation, scale.
pub fn from_quat(q: (f32, f32, f32, f32), loc: (f32, f32, f32), scale: (f32, f32, f32)) -> Xform {
    let (x, y, z, w) = q;
    let len = (x * x + y * y + z * z + w * w).sqrt();
    let (x, y, z, w) = if len > 0.0 { (x / len, y / len, z / len, w / len) } else { (0.0, 0.0, 0.0, 1.0) };
    let ax = [1.0 - 2.0 * (y * y + z * z), 2.0 * (x * y + w * z), 2.0 * (x * z - w * y)];
    let ay = [2.0 * (x * y - w * z), 1.0 - 2.0 * (x * x + z * z), 2.0 * (y * z + w * x)];
    let az = [2.0 * (x * z + w * y), 2.0 * (y * z - w * x), 1.0 - 2.0 * (x * x + y * y)];
    [
        ax[0] * scale.0, ax[1] * scale.0, ax[2] * scale.0,
        ay[0] * scale.1, ay[1] * scale.1, ay[2] * scale.1,
        az[0] * scale.2, az[1] * scale.2, az[2] * scale.2,
        loc.0, loc.1, loc.2,
    ]
}

/// The levels a level streams (its `LevelStreaming*` objects) and where each one goes (`LevelTransform`).
pub fn streamed_levels(pkg: &Package) -> Vec<(String, Xform)> {
    let mut out = Vec::new();
    for e in pkg.exports.iter().filter(|e| pkg.class_name(e).starts_with("LevelStreaming")) {
        let Some((props, _)) = pkg.properties(pkg.export_bytes(e)) else { continue };
        let Some(Value::Str(world)) = props.get("WorldAsset") else { continue };
        let level = package_of(world);
        if level.is_empty() {
            continue;
        }
        let at = match props.get("LevelTransform") {
            Some(Value::Struct(t)) => {
                let rotation = match t.get("Rotation") {
                    Some(Value::Vec4(a, b, c, d)) => (*a, *b, *c, *d),
                    _ => (0.0, 0.0, 0.0, 1.0),
                };
                from_quat(rotation, vec3(t.get("Translation"), (0.0, 0.0, 0.0)), vec3(t.get("Scale3D"), (1.0, 1.0, 1.0)))
            }
            _ => IDENTITY,
        };
        out.push((level, at));
    }
    out
}

fn material_overrides(pkg: &Package, props: Option<&Props>) -> Vec<Option<String>> {
    match props.and_then(|p| p.get("OverrideMaterials")) {
        Some(Value::Refs(list)) => list.iter().map(|&i| (i < 0).then(|| pkg.import_path(i))).collect(),
        _ => Vec::new(),
    }
}

/// Per-slot materials: `first` where it names one, else `second`.
pub fn merge_overrides(first: &[Option<String>], second: &[Option<String>]) -> Vec<Option<String>> {
    (0..first.len().max(second.len())).map(|k| first.get(k).cloned().flatten().or_else(|| second.get(k).cloned().flatten())).collect()
}

/// `child` placed in `parent`'s space.
pub fn compose(parent: &Xform, child: &Xform) -> Xform {
    let v = |a: f32, b: f32, c: f32| [a * parent[0] + b * parent[3] + c * parent[6], a * parent[1] + b * parent[4] + c * parent[7], a * parent[2] + b * parent[5] + c * parent[8]];
    let x = v(child[0], child[1], child[2]);
    let y = v(child[3], child[4], child[5]);
    let z = v(child[6], child[7], child[8]);
    let t = v(child[9], child[10], child[11]);
    [x[0], x[1], x[2], y[0], y[1], y[2], z[0], z[1], z[2], t[0] + parent[9], t[1] + parent[10], t[2] + parent[11]]
}

/// The package of an object path: `/Game/A/B.B_C` -> `/Game/A/B`.
pub fn package_of(path: &str) -> String {
    path.split(['.', ':']).next().unwrap_or(path).to_string()
}

fn vec3(v: Option<&Value>, d: (f32, f32, f32)) -> (f32, f32, f32) {
    match v {
        Some(Value::Vec3(a, b, c)) => (*a, *b, *c),
        _ => d,
    }
}

#[derive(Default, Clone)]
struct ClassInfo {
    mesh: Option<String>,
    materials: Vec<Option<String>>,
    parent: Option<String>,
    /// The blueprint's other mesh components (a candle's flames and glow cards): mesh, place relative to the actor,
    /// their own material overrides.
    parts: Vec<(String, Xform, Vec<Option<String>>)>,
}

/// One placed thing waiting for its mesh: the mesh's path if the level named it, else its class (whose defaults name it).
struct Placed {
    class: Option<String>,
    mesh: Option<String>,
    /// A building piece's own look (its `TextureData`: a BuildingTextureData whose Diffuse is the wall's texture).
    skin: Option<String>,
    materials: Vec<Option<String>>,
    at: Xform,
}

#[derive(Clone, Debug)]
pub struct Resolved {
    pub mesh: String,
    pub skin: Option<String>,
    pub materials: Vec<Option<String>>,
    pub at: Xform,
}

#[derive(Default)]
pub struct Scene {
    loaded: HashSet<String>,
    queued: HashSet<String>,
    levels: HashMap<String, Vec<Xform>>,
    places: HashMap<String, Xform>,
    classes: HashMap<String, ClassInfo>,
    placed: Vec<Placed>,
    mesh_ids: HashMap<String, Option<usize>>,
    pub meshes: Vec<(String, mesh::Mesh)>,
    pub instances: Vec<Vec<f32>>,
    /// Material package -> its diffuse texture's path; skin (BuildingTextureData) package -> its Diffuse; texture package -> id.
    materials: HashMap<String, Option<String>>,
    skins: HashMap<String, Option<String>>,
    texture_ids: HashMap<String, Option<usize>>,
    /// Decoded textures: width, height, RGBA8.
    pub textures: Vec<(u32, u32, Vec<u8>)>,
    /// What to draw: (mesh, its skin texture or -1, the placements' transforms).
    pub groups: Vec<(usize, i32, Vec<f32>)>,
}

/// The largest side a texture is kept at (a mip that size or smaller is decoded).
pub const TEXTURE_MAX: usize = 128;

fn decode_texture(pkg: &Package) -> Option<(u32, u32, Vec<u8>)> {
    decode_texture_max(pkg, TEXTURE_MAX)
}

pub fn decode_texture_max(pkg: &Package, max_side: usize) -> Option<(u32, u32, Vec<u8>)> {
    let k = pkg.exports.iter().position(|e| pkg.class_name(e) == "Texture2D")?;
    let (format, w, h, data) = island::texture_mip(pkg, k, max_side)?;
    if w < 4 || h < 4 {
        return None;
    }
    let rgba = match format.as_str() {
        "PF_DXT1" => island::decode_bc1(&data, w, h),
        "PF_DXT5" => island::decode_bc3(&data, w, h),
        "PF_B8G8R8A8" => data.chunks(4).flat_map(|p| [p[2], p[1], p[0], p[3]]).collect(),
        _ => return None,
    };
    Some((w as u32, h as u32, rgba))
}

/// A material's diffuse texture: among the textures it names, the one whose name says so (`_D`, Diffuse, BaseColor,
/// Albedo, Color), else its texture parameter named so, else the first texture that is not a normal, mask or the like.
pub fn material_texture(pkg: &Package) -> Option<String> {
    let textures: Vec<i32> = (0..pkg.imports.len()).filter(|&k| pkg.imports[k].class_name == "Texture2D").map(|k| -(k as i32) - 1).collect();
    let name = |i: i32| pkg.ref_name(i).unwrap_or("").to_ascii_lowercase();
    let diffuse = |n: &str| n.ends_with("_d") || n.contains("diffuse") || n.contains("basecolor") || n.contains("albedo") || n.ends_with("_color") || n.ends_with("_bc") || n.ends_with("_col");
    if let Some(&t) = textures.iter().find(|&&t| diffuse(&name(t))) {
        return Some(pkg.import_path(t));
    }
    let other = |n: &str| ["_n", "normal", "_s", "_m", "mask", "_r", "rough", "_e", "emiss", "_ao", "spec", "_h", "height", "noise"].iter().any(|k| n.ends_with(k) || n.contains(k) && k.len() > 3);
    textures.iter().find(|&&t| !other(&name(t))).map(|&t| pkg.import_path(t))
}


fn is_foundation(class: &str) -> bool {
    let c = class.rsplit('.').next().unwrap_or(class).to_ascii_lowercase();
    c.starts_with("lf_") || c.contains("foundation")
}

impl Scene {
    fn queue(&mut self, package: String) {
        let key = package.to_ascii_lowercase();
        if !self.loaded.contains(&key) {
            self.queued.insert(package);
        }
    }

    /// A component's transform in its actor's level, following AttachParent.
    fn component_xform(pkg: &Package, index: i32, depth: u32) -> (Xform, Option<Props>) {
        let Some(e) = usize::try_from(index - 1).ok().and_then(|i| pkg.exports.get(i)) else { return (IDENTITY, None) };
        let Some((props, _)) = pkg.properties(pkg.export_bytes(e)) else { return (IDENTITY, None) };
        let own = from_trs(vec3(props.get("RelativeLocation"), (0.0, 0.0, 0.0)), vec3(props.get("RelativeRotation"), (0.0, 0.0, 0.0)), vec3(props.get("RelativeScale3D"), (1.0, 1.0, 1.0)));
        let parent = props.get("AttachParent").and_then(Value::reference).filter(|p| *p > 0 && depth < 8);
        let at = match parent {
            Some(p) => compose(&Self::component_xform(pkg, p, depth + 1).0, &own),
            None => own,
        };
        (at, Some(props))
    }

    /// Every actor of a level, at `place`: foundations queue the levels they stream; everything else becomes a placed mesh.
    fn read_level(&mut self, pkg: &Package, place: &Xform) {
        let Some(level) = pkg.exports.iter().position(|e| pkg.class_name(e) == "Level") else { return };
        let level = level as i32 + 1;
        for e in pkg.exports.iter().filter(|e| e.outer == level) {
            let class = if e.class_index < 0 { pkg.import_path(e.class_index) } else { pkg.ref_name(e.class_index).unwrap_or("").to_string() };
            if class.is_empty() || class.starts_with("/Script/Engine.") && !class.ends_with("StaticMeshActor") {
                continue;
            }
            let Some((props, _)) = pkg.properties(pkg.export_bytes(e)) else { continue };
            let Some(root) = props.get("RootComponent").and_then(Value::reference) else { continue };
            let (local, root_props) = Self::component_xform(pkg, root, 0);
            let at = compose(place, &local);
            if is_foundation(&class) {
                if let Some(Value::Strs(worlds)) = props.get("AdditionalWorlds") {
                    for w in worlds {
                        let p = package_of(w);
                        if !p.is_empty() {
                            self.levels.entry(p.to_ascii_lowercase()).or_default().push(at);
                            self.queue(p);
                        }
                    }
                }
            }
            let named = |p: Option<&Props>| p.and_then(|p| p.get("StaticMesh")).and_then(Value::reference).filter(|i| *i < 0).map(|i| pkg.import_path(i));
            let mesh = named(Some(&props)).or_else(|| named(root_props.as_ref()));
            let materials = merge_overrides(&material_overrides(pkg, root_props.as_ref()), &material_overrides(pkg, Some(&props)));
            let foundation = is_foundation(&class);
            let class = class.starts_with("/Game/").then_some(class);
            let skin = props.get("TextureData").and_then(Value::reference).filter(|i| *i < 0).map(|i| pkg.import_path(i));
            // A foundation's own mesh is the editor's placement grid, not something the game shows.
            if (mesh.is_some() || class.is_some()) && !foundation {
                self.placed.push(Placed { class, mesh, skin, materials, at });
            }
        }
    }

    /// A map level, at the transform the level that streams it gives it (world space when none does).
    pub fn add_map_level(&mut self, path: &str, pkg: &Package) {
        let key = path.to_ascii_lowercase();
        self.loaded.insert(key.clone());
        for (level, at) in streamed_levels(pkg) {
            self.places.entry(level.to_ascii_lowercase()).or_insert(at);
        }
        let place = self.places.get(&key).copied().unwrap_or(IDENTITY);
        self.read_level(pkg, &place);
    }

    /// Puts a map level somewhere other than where the persistent level would (the lobby, out of the island's way).
    pub fn set_level_place(&mut self, path: &str, at: Xform) {
        self.places.insert(path.to_ascii_lowercase(), at);
    }

    pub fn level_place(&self, path: &str) -> Option<Xform> {
        self.places.get(&path.to_ascii_lowercase()).copied()
    }

    /// A package the page was asked for ([`Scene::wanted`]): a streamed level, a blueprint, or a mesh.
    pub fn add_package(&mut self, path: &str, pkg: Option<&Package>) {
        let key = path.to_ascii_lowercase();
        self.loaded.insert(key.clone());
        self.queued.retain(|q| q.to_ascii_lowercase() != key);
        let Some(pkg) = pkg else {
            self.mesh_ids.entry(key.clone()).or_insert(None);
            self.materials.entry(key.clone()).or_insert(None);
            self.skins.entry(key.clone()).or_insert(None);
            self.texture_ids.entry(key.clone()).or_insert(None);
            return;
        };
        if let Some(places) = self.levels.get(&key).cloned() {
            for place in &places {
                self.read_level(pkg, place);
            }
            return;
        }
        if let Some(e) = pkg.exports.iter().find(|e| pkg.class_name(e) == "StaticMesh") {
            let _ = e;
            let id = mesh::read(pkg).map(|m| {
                self.meshes.push((path.to_string(), m));
                self.instances.push(Vec::new());
                self.meshes.len() - 1
            });
            self.mesh_ids.insert(key, id);
            return;
        }
        let blueprint = pkg.exports.iter().any(|e| pkg.class_name(e) == "BlueprintGeneratedClass");
        if !blueprint && pkg.exports.iter().any(|e| matches!(pkg.class_name(e), "MaterialInstanceConstant" | "Material")) {
            self.materials.insert(key, material_texture(pkg));
            return;
        }
        if let Some(e) = pkg.exports.iter().find(|e| pkg.class_name(e) == "BuildingTextureData") {
            let (props, _) = pkg.properties(pkg.export_bytes(e)).unwrap_or_default();
            let t = props.get("Diffuse").and_then(Value::reference).filter(|i| *i < 0).map(|i| pkg.import_path(i));
            self.skins.insert(key, t);
            return;
        }
        if !blueprint && pkg.exports.iter().any(|e| pkg.class_name(e) == "Texture2D") {
            let id = decode_texture(pkg).map(|t| {
                self.textures.push(t);
                self.textures.len() as usize - 1
            });
            self.texture_ids.insert(key, id);
            return;
        }
        // A blueprint package: each class in it, with the mesh its defaults set and its parent.
        for (k, e) in pkg.exports.iter().enumerate() {
            if pkg.class_name(e) != "BlueprintGeneratedClass" {
                continue;
            }
            let class_path = format!("{path}.{}", e.name).to_ascii_lowercase();
            let cdo_name = format!("Default__{}", e.name);
            let mut info = ClassInfo::default();
            let cdo = pkg.exports.iter().position(|x| x.name == cdo_name).map(|i| i as i32 + 1);
            let mesh_of = |idx: usize| -> Option<String> {
                let (props, _) = pkg.properties(pkg.export_bytes(&pkg.exports[idx]))?;
                props.get("StaticMesh").and_then(Value::reference).filter(|i| *i < 0).map(|i| pkg.import_path(i))
            };
            if let Some(c) = cdo {
                let props_of = |idx: usize| pkg.properties(pkg.export_bytes(&pkg.exports[idx])).map(|(p, _)| p);
                info.mesh = mesh_of(c as usize - 1);
                info.materials = material_overrides(pkg, props_of(c as usize - 1).as_ref());
                // the StaticMeshComponents the defaults hold (subobjects of the CDO, or SCS templates)
                let components: Vec<usize> = pkg
                    .exports
                    .iter()
                    .enumerate()
                    .filter(|(_, x)| pkg.class_name(x) == "StaticMeshComponent" && (x.outer == c || x.name.ends_with("_GEN_VARIABLE")))
                    .map(|(i, _)| i)
                    .collect();
                // With no mesh on the actor itself, its first mesh component is the body; every other one is a part.
                let mut body = None;
                if info.mesh.is_none() {
                    body = components.iter().copied().find(|&i| mesh_of(i).is_some());
                    if let Some(i) = body {
                        info.mesh = mesh_of(i);
                        info.materials = material_overrides(pkg, props_of(i).as_ref());
                    }
                }
                for &i in components.iter().filter(|&&i| Some(i) != body && pkg.exports[i].name.ends_with("_GEN_VARIABLE")) {
                    let (Some(mesh), Some(props)) = (mesh_of(i), props_of(i)) else { continue };
                    let at = from_trs(vec3(props.get("RelativeLocation"), (0.0, 0.0, 0.0)), vec3(props.get("RelativeRotation"), (0.0, 0.0, 0.0)), vec3(props.get("RelativeScale3D"), (1.0, 1.0, 1.0)));
                    info.parts.push((mesh, at, material_overrides(pkg, Some(&props))));
                }
            }
            if e.super_index < 0 {
                let parent = pkg.import_path(e.super_index);
                if parent.starts_with("/Game/") {
                    info.parent = Some(parent.to_ascii_lowercase());
                }
            } else if e.super_index > 0 && e.super_index as usize != k + 1 {
                info.parent = Some(format!("{path}.{}", pkg.ref_name(e.super_index).unwrap_or("")).to_ascii_lowercase());
            }
            self.classes.insert(class_path, info);
        }
        // A class asked for but not defined here resolves to nothing (so it is not asked for again).
    }

    /// The mesh a class's defaults name, following parents; Err(package) when a package still has to be read.
    fn class_mesh(&self, class: &str) -> Result<Option<String>, String> {
        let mut c = class.to_ascii_lowercase();
        for _ in 0..12 {
            match self.classes.get(&c) {
                Some(info) => match (&info.mesh, &info.parent) {
                    (Some(m), _) => return Ok(Some(m.clone())),
                    (None, Some(p)) => c = p.clone(),
                    (None, None) => return Ok(None),
                },
                None => {
                    let pkg = package_of(&c);
                    return if self.loaded.contains(&pkg) { Ok(None) } else { Err(pkg) };
                }
            }
        }
        Ok(None)
    }

    /// A class's extra mesh components, its own and its parents'.
    fn class_parts(&self, class: &str) -> Vec<(String, Xform, Vec<Option<String>>)> {
        let mut c = class.to_ascii_lowercase();
        let mut out = Vec::new();
        for _ in 0..12 {
            let Some(info) = self.classes.get(&c) else { break };
            out.extend(info.parts.iter().cloned());
            match &info.parent {
                Some(p) => c = p.clone(),
                None => break,
            }
        }
        out
    }

    /// The material overrides a class's defaults set, following parents (empty when none do).
    fn class_materials(&self, class: &str) -> Vec<Option<String>> {
        let mut c = class.to_ascii_lowercase();
        for _ in 0..12 {
            let Some(info) = self.classes.get(&c) else { break };
            if !info.materials.is_empty() {
                return info.materials.clone();
            }
            match &info.parent {
                Some(p) => c = p.clone(),
                None => break,
            }
        }
        Vec::new()
    }

    /// The packages to read next (levels, blueprints, meshes); empty when everything placed is resolved.
    pub fn wanted(&mut self) -> Vec<String> {
        let mut need = Vec::new();
        for p in &self.placed {
            let mesh = match (&p.mesh, &p.class) {
                (Some(m), _) => Some(m.clone()),
                (None, Some(c)) => match self.class_mesh(c) {
                    Ok(m) => m,
                    Err(pkg) => {
                        need.push(pkg);
                        None
                    }
                },
                _ => None,
            };
            if let Some(m) = mesh {
                let pkg = package_of(&m);
                if !self.mesh_ids.contains_key(&pkg.to_ascii_lowercase()) {
                    need.push(pkg);
                }
            }
        }
        for p in &self.placed {
            if let Some(skin) = &p.skin {
                let k = package_of(skin).to_ascii_lowercase();
                match self.skins.get(&k) {
                    None => need.push(k),
                    Some(Some(t)) if !self.texture_ids.contains_key(&package_of(t).to_ascii_lowercase()) => need.push(package_of(t)),
                    _ => {}
                }
            }
        }
        for (_, m) in &self.meshes {
            for mat in &m.material_paths {
                let k = package_of(mat).to_ascii_lowercase();
                match self.materials.get(&k) {
                    None => need.push(k),
                    Some(Some(t)) if !self.texture_ids.contains_key(&package_of(t).to_ascii_lowercase()) => need.push(package_of(t)),
                    _ => {}
                }
            }
        }
        for n in need {
            self.queue(n);
        }
        let mut out: Vec<String> = self.queued.iter().cloned().collect();
        out.sort();
        out
    }

    /// Every placed thing whose mesh was read becomes an instance of it.
    /// A section's texture id (its material's diffuse), or -1.
    pub fn section_texture(&self, mesh: usize, material_index: i32) -> i32 {
        let m = &self.meshes[mesh].1;
        let Some(mat) = m.material_paths.get(material_index.max(0) as usize).or(m.material_paths.first()) else { return -1 };
        self.texture_of(self.materials.get(&package_of(mat).to_ascii_lowercase()).cloned().flatten())
    }

    fn texture_of(&self, path: Option<String>) -> i32 {
        path.and_then(|t| self.texture_ids.get(&package_of(&t).to_ascii_lowercase()).copied().flatten()).map(|i| i as i32).unwrap_or(-1)
    }

    pub fn pending_levels(&self) -> Vec<(String, Vec<[f32; 3]>)> {
        self.levels
            .iter()
            .filter(|(k, _)| !self.loaded.contains(*k))
            .map(|(k, v)| (k.clone(), v.iter().map(|x| [x[9], x[10], x[11]]).collect()))
            .collect()
    }

    pub fn take_resolved(&mut self) -> (Vec<Resolved>, Vec<(String, [f32; 3])>) {
        let placed = std::mem::take(&mut self.placed);
        let (mut done, mut need, mut waiting) = (Vec::new(), Vec::new(), Vec::new());
        for p in placed {
            let mesh = match (&p.mesh, &p.class) {
                (Some(m), _) => Ok(Some(m.clone())),
                (None, Some(c)) => self.class_mesh(c),
                _ => Ok(None),
            };
            match mesh {
                Ok(Some(m)) => {
                    let inherited = p.class.as_ref().map(|c| self.class_materials(c)).unwrap_or_default();
                    let materials = merge_overrides(&p.materials, &inherited).into_iter().map(|m| m.map(|m| package_of(&m).to_ascii_lowercase())).collect();
                    done.push(Resolved { mesh: package_of(&m).to_ascii_lowercase(), skin: p.skin.as_ref().map(|s| package_of(s).to_ascii_lowercase()), materials, at: p.at });
                    for (mesh, at, materials) in p.class.as_ref().map(|c| self.class_parts(c)).unwrap_or_default() {
                        let materials = materials.into_iter().map(|m| m.map(|m| package_of(&m).to_ascii_lowercase())).collect();
                        done.push(Resolved { mesh: package_of(&mesh).to_ascii_lowercase(), skin: None, materials, at: compose(&p.at, &at) });
                    }
                }
                Ok(None) => {}
                Err(pkg) => {
                    need.push((pkg, [p.at[9], p.at[10], p.at[11]]));
                    waiting.push(p);
                }
            }
        }
        self.placed = waiting;
        (done, need)
    }

    pub fn finish(&mut self) -> usize {
        let placed = std::mem::take(&mut self.placed);
        let mut groups: HashMap<(usize, i32), Vec<f32>> = HashMap::new();
        let mut n = 0;
        for p in placed {
            let mesh = match (&p.mesh, &p.class) {
                (Some(m), _) => Some(m.clone()),
                (None, Some(c)) => self.class_mesh(c).ok().flatten(),
                _ => None,
            };
            let Some(m) = mesh else { continue };
            if let Some(Some(id)) = self.mesh_ids.get(&package_of(&m).to_ascii_lowercase()) {
                self.instances[*id].extend_from_slice(&p.at);
                let skin = self.texture_of(p.skin.as_ref().and_then(|s| self.skins.get(&package_of(s).to_ascii_lowercase()).cloned().flatten()));
                groups.entry((*id, skin)).or_default().extend_from_slice(&p.at);
                n += 1;
            }
        }
        let mut g: Vec<(usize, i32, Vec<f32>)> = groups.into_iter().map(|((m, s), x)| (m, s, x)).collect();
        g.sort_by_key(|x| (x.0, x.1));
        self.groups = g;
        n
    }
}
