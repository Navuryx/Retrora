//! Retrora's browser version. The page hands this module the bytes it reads from the player's own 1.8.1 paks (nothing is
//! downloaded from Retrora or uploaded anywhere); it finds the island's landscape and minimap in them and bakes what WebGL draws.
//!
//! The flow, as `deploy/site/web/main.js` drives it:
//! 1. `pak_footer(tail)` on each pak's last bytes gives where its index is; `Pak::new(index, version)` reads the index.
//! 2. `pak.find(prefix)` lists entries; `pak.span(i)` says which bytes to read; `pak.extract(i, bytes)` gives the file.
//! 3. `Island::add_level(umap, uexp, ubulk)` for each landscape level, then `island.bake(step)` the height grid.
//! 4. `texture_rgba(uasset, uexp, ubulk)` decodes the minimap.

pub mod anim;
pub mod bridge;
pub mod build;
pub mod characters;
pub mod collide;
pub mod cosmetics;
pub mod game;
pub mod island;
pub mod lobby;
pub mod materials;
pub mod mesh;
pub mod online;
pub mod pak;
pub mod package;
pub mod protocol;
pub mod pad;
pub mod player;
pub mod pose;
pub mod remote;
pub mod scene;
pub mod skeletal;
pub mod solo;
pub mod stream;
pub mod terrain;
#[cfg(test)]
mod tests_support;
pub mod weapons;

#[cfg(target_arch = "wasm32")]
mod gpu;
#[cfg(target_arch = "wasm32")]
mod link;
#[cfg(target_arch = "wasm32")]
mod world;

use wasm_bindgen::prelude::*;

/// [version, index offset, index size] from a pak's last 64 bytes, or nothing if it is not a pak.
#[wasm_bindgen]
pub fn pak_footer(tail: &[u8]) -> Option<Vec<f64>> {
    pak::footer(tail).map(|(v, off, size)| vec![v as f64, off as f64, size as f64])
}

#[wasm_bindgen]
pub struct Pak {
    version: u32,
    entries: Vec<pak::Entry>,
}

#[wasm_bindgen]
impl Pak {
    #[wasm_bindgen(constructor)]
    pub fn new(index: &[u8], version: u32) -> Result<Pak, JsError> {
        let (_, entries) = pak::parse_index(index, version).map_err(|e| JsError::new(&e))?;
        Ok(Pak { version, entries })
    }

    pub fn len(&self) -> usize {
        self.entries.len()
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    /// The indices of entries whose path starts with `prefix` (case-insensitive).
    pub fn find(&self, prefix: &str) -> Vec<u32> {
        let p = prefix.to_ascii_lowercase();
        self.entries.iter().enumerate().filter(|(_, e)| e.name.to_ascii_lowercase().starts_with(&p)).map(|(i, _)| i as u32).collect()
    }

    pub fn name(&self, i: u32) -> String {
        self.entries.get(i as usize).map(|e| e.name.clone()).unwrap_or_default()
    }

    /// [start, length]: the bytes of the pak to read for entry `i`.
    pub fn span(&self, i: u32) -> Vec<f64> {
        self.entries.get(i as usize).map(|e| pak::span(self.version, e)).map(|(s, l)| vec![s as f64, l as f64]).unwrap_or_default()
    }

    /// Entry `i`'s file, from the bytes [`Pak::span`] named.
    pub fn extract(&self, i: u32, raw: &[u8]) -> Result<Vec<u8>, JsError> {
        let e = self.entries.get(i as usize).ok_or_else(|| JsError::new("no such entry"))?;
        pak::extract(self.version, e, raw).ok_or_else(|| JsError::new(&format!("could not unpack {}", e.name)))
    }
}

#[wasm_bindgen]
#[derive(Default)]
pub struct Island {
    components: Vec<island::Component>,
}

#[wasm_bindgen]
impl Island {
    #[wasm_bindgen(constructor)]
    pub fn new() -> Island {
        Island::default()
    }

    /// Adds one landscape level's components; returns how many it had.
    pub fn add_level(&mut self, umap: Vec<u8>, uexp: Vec<u8>, ubulk: Vec<u8>) -> usize {
        let Some(pkg) = package::Package::parse(umap, uexp, ubulk) else { return 0 };
        let got = island::read_level(&pkg);
        let n = got.len();
        self.components.extend(got);
        n
    }

    pub fn components(&self) -> usize {
        self.components.len()
    }

    /// The height grid every `step` units: [x0, y0, step, nx, ny, then nx * ny heights].
    pub fn bake(&mut self, step: f32) -> Result<Vec<f32>, JsError> {
        let terrain = island::Terrain::new(std::mem::take(&mut self.components)).ok_or_else(|| JsError::new("no landscape components"))?;
        let (x0, y0, nx, ny, heights) = terrain.bake(step);
        let mut out = Vec::with_capacity(5 + heights.len());
        out.extend_from_slice(&[x0, y0, step, nx as f32, ny as f32]);
        out.extend_from_slice(&heights);
        Ok(out)
    }
}

/// The first Texture2D in a package, mip 0 as RGBA8 (BC1 and BGRA8 are decoded): [width, height] then the pixels.
#[wasm_bindgen]
pub fn texture_rgba(uasset: Vec<u8>, uexp: Vec<u8>, ubulk: Vec<u8>) -> Result<Vec<u8>, JsError> {
    let pkg = package::Package::parse(uasset, uexp, ubulk).ok_or_else(|| JsError::new("not a package"))?;
    let k = pkg.exports.iter().position(|e| pkg.class_name(e) == "Texture2D").ok_or_else(|| JsError::new("no texture in the package"))?;
    let (format, w, h, pixels) = island::texture_mip0(&pkg, k).ok_or_else(|| JsError::new("the texture's first mip is not stored"))?;
    let rgba = match format.as_str() {
        "PF_DXT1" => island::decode_bc1(&pixels, w, h),
        "PF_B8G8R8A8" => pixels.chunks(4).flat_map(|p| [p[2], p[1], p[0], p[3]]).collect(),
        other => return Err(JsError::new(&format!("texture format {other} is not decoded yet"))),
    };
    let mut out = Vec::with_capacity(8 + rgba.len());
    out.extend_from_slice(&(w as u32).to_le_bytes());
    out.extend_from_slice(&(h as u32).to_le_bytes());
    out.extend_from_slice(&rgba);
    Ok(out)
}

/// Every pak's index at once: which pak holds a package's files and which bytes to read for them.
#[wasm_bindgen]
#[derive(Default)]
pub struct Library {
    paks: Vec<(u32, Vec<pak::Entry>)>,
    /// "/game/x/y" -> ext -> (pak, entry); later paks win.
    files: std::collections::HashMap<String, std::collections::HashMap<String, (usize, usize)>>,
}

#[wasm_bindgen]
impl Library {
    #[wasm_bindgen(constructor)]
    pub fn new() -> Library {
        Library::default()
    }

    /// Adds pak `id`'s index (ids must be added in order 0, 1, 2...). Returns how many files it has.
    pub fn add_pak(&mut self, index: &[u8], version: u32) -> Result<usize, JsError> {
        let (_, entries) = pak::parse_index(index, version).map_err(|e| JsError::new(&e))?;
        Ok(self.add_entries(version, entries))
    }

    /// The packages under `prefix` (lowercase "/game/..."), with a .umap.
    pub fn maps(&self, prefix: &str) -> Vec<String> {
        let p = prefix.to_ascii_lowercase();
        let mut out: Vec<String> = self.files.iter().filter(|(k, v)| k.starts_with(&p) && v.contains_key("umap")).map(|(k, _)| k.clone()).collect();
        out.sort();
        out
    }

    /// [pak id, start, length] to read for `package`'s file with extension `ext`, or empty.
    pub fn locate(&self, package: &str, ext: &str) -> Vec<f64> {
        let Some(&(id, k)) = self.files.get(&package.to_ascii_lowercase()).and_then(|m| m.get(ext)) else { return vec![] };
        let (v, entries) = &self.paks[id];
        let (s, l) = pak::span(*v, &entries[k]);
        vec![id as f64, s as f64, l as f64]
    }

    pub fn extract(&self, package: &str, ext: &str, raw: &[u8]) -> Result<Vec<u8>, JsError> {
        let &(id, k) = self.files.get(&package.to_ascii_lowercase()).and_then(|m| m.get(ext)).ok_or_else(|| JsError::new("no such file"))?;
        let (v, entries) = &self.paks[id];
        pak::extract(*v, &entries[k], raw).ok_or_else(|| JsError::new(&format!("could not unpack {package}.{ext}")))
    }
}

#[cfg_attr(not(target_arch = "wasm32"), allow(dead_code))]
impl Library {
    pub fn add_entries(&mut self, version: u32, entries: Vec<pak::Entry>) -> usize {
        let id = self.paks.len();
        for (k, e) in entries.iter().enumerate() {
            let low = e.name.to_ascii_lowercase();
            let Some(rest) = low.strip_prefix("fortnitegame/content/") else { continue };
            let Some((stem, ext)) = rest.rsplit_once('.') else { continue };
            self.files.entry(format!("/game/{stem}")).or_default().insert(ext.to_string(), (id, k));
        }
        let n = entries.len();
        self.paks.push((version, entries));
        n
    }

    pub fn package_parts(&self, package: &str, with_body: bool, with_bulk: bool) -> Vec<(usize, usize, u32, pak::Entry)> {
        let exts = [("umap", 0, true), ("uasset", 0, true), ("uexp", 1, with_body), ("ubulk", 2, with_body && with_bulk)];
        exts.iter()
            .filter(|e| e.2)
            .filter_map(|&(ext, slot, _)| self.entry(package, ext).map(|(id, version, entry)| (slot, id, version, entry.clone())))
            .collect()
    }

    pub fn sparse_parts(&self, package: &str, ext: &str, wanted: &[(u64, u64)]) -> Option<(usize, usize, Vec<pak::Run>)> {
        let (id, version, entry) = self.entry(package, ext)?;
        Some((id, entry.usize as usize, pak::sparse_runs(version, entry, wanted)?))
    }

    pub fn entry(&self, package: &str, ext: &str) -> Option<(usize, u32, &pak::Entry)> {
        let &(id, k) = self.files.get(&package.to_ascii_lowercase()).and_then(|m| m.get(ext))?;
        let (v, entries) = &self.paks[id];
        Some((id, *v, &entries[k]))
    }

    pub fn package_count(&self) -> usize {
        self.files.len()
    }

    pub(crate) fn packages(&self, prefix: &str, limit: usize) -> Vec<String> {
        let p = prefix.to_ascii_lowercase();
        let mut out: Vec<String> = self.files.keys().filter(|k| k.starts_with(&p)).cloned().collect();
        out.sort();
        out.truncate(limit);
        out
    }
}

/// The island's placed meshes (see [`scene::Scene`]), for the page to draw.
#[wasm_bindgen]
#[derive(Default)]
pub struct World {
    scene: scene::Scene,
}

fn parse(header: Vec<u8>, uexp: Vec<u8>, ubulk: Vec<u8>) -> Option<package::Package> {
    if header.is_empty() {
        return None;
    }
    package::Package::parse(header, uexp, ubulk)
}

#[wasm_bindgen]
impl World {
    #[wasm_bindgen(constructor)]
    pub fn new() -> World {
        World::default()
    }

    pub fn add_map_level(&mut self, path: &str, umap: Vec<u8>, uexp: Vec<u8>, ubulk: Vec<u8>) {
        if let Some(pkg) = parse(umap, uexp, ubulk) {
            self.scene.add_map_level(path, &pkg);
        }
    }

    /// A package [`World::wanted`] asked for; an empty header if it does not exist.
    pub fn add_package(&mut self, path: &str, header: Vec<u8>, uexp: Vec<u8>, ubulk: Vec<u8>) {
        let pkg = parse(header, uexp, ubulk);
        self.scene.add_package(path, pkg.as_ref());
    }

    pub fn wanted(&mut self) -> Vec<String> {
        self.scene.wanted()
    }

    pub fn finish(&mut self) -> usize {
        self.scene.finish()
    }

    pub fn mesh_count(&self) -> usize {
        self.scene.meshes.len()
    }

    pub fn mesh_path(&self, i: usize) -> String {
        self.scene.meshes[i].0.clone()
    }

    pub fn positions(&self, i: usize) -> Vec<f32> {
        self.scene.meshes[i].1.positions.clone()
    }

    /// Normals as signed bytes (x, y, z, 0).
    pub fn normals(&self, i: usize) -> Vec<i8> {
        self.scene.meshes[i].1.normals.chunks(3).flat_map(|n| [(n[0] * 127.0) as i8, (n[1] * 127.0) as i8, (n[2] * 127.0) as i8, 0]).collect()
    }

    pub fn uvs(&self, i: usize) -> Vec<f32> {
        self.scene.meshes[i].1.uvs.clone()
    }

    pub fn indices(&self, i: usize) -> Vec<u32> {
        self.scene.meshes[i].1.indices.clone()
    }

    /// Each placement: x axis, y axis, z axis (scaled), translation; 12 floats.
    pub fn instances(&self, i: usize) -> Vec<f32> {
        self.scene.instances[i].clone()
    }

    /// Each section: first index, index count, texture id (-1: none).
    pub fn sections(&self, i: usize) -> Vec<i32> {
        let m = &self.scene.meshes[i].1;
        m.sections.iter().flat_map(|s| [s.first_index as i32, (s.triangles * 3) as i32, self.scene.section_texture(i, s.material)]).collect()
    }

    pub fn group_count(&self) -> usize {
        self.scene.groups.len()
    }

    /// Group `g`: [mesh, skin texture id or -1].
    pub fn group(&self, g: usize) -> Vec<i32> {
        let x = &self.scene.groups[g];
        vec![x.0 as i32, x.1]
    }

    pub fn group_instances(&self, g: usize) -> Vec<f32> {
        self.scene.groups[g].2.clone()
    }

    pub fn texture_count(&self) -> usize {
        self.scene.textures.len()
    }

    /// Texture `t`: [width, height as u32 little-endian] then RGBA8.
    pub fn texture(&self, t: usize) -> Vec<u8> {
        let (w, h, px) = &self.scene.textures[t];
        let mut out = Vec::with_capacity(8 + px.len());
        out.extend_from_slice(&w.to_le_bytes());
        out.extend_from_slice(&h.to_le_bytes());
        out.extend_from_slice(px);
        out
    }

    /// The mesh's bounding radius around its origin (for drawing distance).
    pub fn radius(&self, i: usize) -> f32 {
        self.scene.meshes[i].1.positions.chunks(3).map(|p| (p[0] * p[0] + p[1] * p[1] + p[2] * p[2]).sqrt()).fold(0.0, f32::max)
    }
}

/// The first Texture2D in a package at no more than `max_dim` a side (DXT1, DXT5 and BGRA8 decoded): [width, height] then RGBA8.
#[wasm_bindgen]
pub fn texture_rgba_max(uasset: Vec<u8>, uexp: Vec<u8>, ubulk: Vec<u8>, max_dim: usize) -> Result<Vec<u8>, JsError> {
    let pkg = package::Package::parse(uasset, uexp, ubulk).ok_or_else(|| JsError::new("not a package"))?;
    let k = pkg.exports.iter().position(|e| pkg.class_name(e) == "Texture2D").ok_or_else(|| JsError::new("no texture in the package"))?;
    let (format, w, h, pixels) = island::texture_mip(&pkg, k, max_dim).ok_or_else(|| JsError::new("no stored mip"))?;
    let rgba = match format.as_str() {
        "PF_DXT1" => island::decode_bc1(&pixels, w, h),
        "PF_DXT5" => island::decode_bc3(&pixels, w, h),
        "PF_B8G8R8A8" => pixels.chunks(4).flat_map(|p| [p[2], p[1], p[0], p[3]]).collect(),
        "PF_G8" => pixels.iter().flat_map(|&g| [g, g, g, 255]).collect(),
        other => return Err(JsError::new(&format!("texture format {other} is not decoded yet"))),
    };
    let mut out = Vec::with_capacity(8 + rgba.len());
    out.extend_from_slice(&(w as u32).to_le_bytes());
    out.extend_from_slice(&(h as u32).to_le_bytes());
    out.extend_from_slice(&rgba);
    Ok(out)
}

/// A character part's skeletal mesh (LOD 0, reference pose) for the page to draw and pose.
#[wasm_bindgen]
pub struct Skel {
    m: skeletal::SkelMesh,
}

#[wasm_bindgen]
impl Skel {
    pub fn positions(&self) -> Vec<f32> {
        self.m.positions.clone()
    }
    pub fn normals(&self) -> Vec<f32> {
        self.m.normals.clone()
    }
    pub fn uvs(&self) -> Vec<f32> {
        self.m.uvs.clone()
    }
    pub fn indices(&self) -> Vec<u32> {
        self.m.indices.clone()
    }
    /// Each section: first index, index count, material slot.
    pub fn sections(&self) -> Vec<u32> {
        self.m.sections.iter().flat_map(|s| [s.base_index, s.triangles * 3, s.material as u32]).collect()
    }
    pub fn materials(&self) -> Vec<String> {
        self.m.material_paths.clone()
    }
    pub fn bone_names(&self) -> Vec<String> {
        self.m.bones.iter().map(|b| b.name.clone()).collect()
    }
    pub fn bone_parents(&self) -> Vec<i32> {
        self.m.bones.iter().map(|b| b.parent).collect()
    }
    /// Each bone's reference pose relative to its parent: rotation (x, y, z, w), translation, scale; ten floats.
    pub fn bone_pose(&self) -> Vec<f32> {
        self.m.bones.iter().flat_map(|b| [b.rotation[0], b.rotation[1], b.rotation[2], b.rotation[3], b.translation[0], b.translation[1], b.translation[2], b.scale[0], b.scale[1], b.scale[2]]).collect()
    }
    /// Eight bones (skeleton indices) per vertex.
    pub fn skin_bones(&self) -> Vec<u8> {
        self.m.skin_bones.clone()
    }
    /// Eight weights (of 255) per vertex.
    pub fn skin_weights(&self) -> Vec<u8> {
        self.m.skin_weights.clone()
    }
}

#[wasm_bindgen]
pub fn skeletal_mesh(header: Vec<u8>, uexp: Vec<u8>, ubulk: Vec<u8>) -> Result<Skel, JsError> {
    let pkg = package::Package::parse(header, uexp, ubulk).ok_or_else(|| JsError::new("not a package"))?;
    skeletal::read(&pkg).map(|m| Skel { m }).ok_or_else(|| JsError::new("could not read the skeletal mesh"))
}

/// A material's [diffuse texture path, parent material path] ("" when it has none).
#[wasm_bindgen]
pub fn material_info(header: Vec<u8>, uexp: Vec<u8>, ubulk: Vec<u8>) -> Vec<String> {
    let Some(pkg) = package::Package::parse(header, uexp, ubulk) else { return vec![String::new(), String::new()] };
    let tex = scene::material_texture(&pkg).unwrap_or_default();
    let parent = pkg
        .exports
        .iter()
        .find(|e| matches!(pkg.class_name(e), "MaterialInstanceConstant"))
        .and_then(|e| pkg.properties(pkg.export_bytes(e)))
        .and_then(|(p, _)| p.get("Parent").and_then(package::Value::reference))
        .filter(|i| *i < 0)
        .map(|i| pkg.import_path(i))
        .unwrap_or_default();
    vec![tex, parent]
}

/// A character part (CustomCharacterPart): [its skeletal mesh path, then its material overrides as "index=path"].
#[wasm_bindgen]
pub fn character_part(header: Vec<u8>, uexp: Vec<u8>, ubulk: Vec<u8>) -> Vec<String> {
    let Some(pkg) = package::Package::parse(header, uexp, ubulk) else { return vec![] };
    let Some(e) = pkg.exports.iter().find(|e| pkg.class_name(e) == "CustomCharacterPart") else { return vec![] };
    let Some((props, _)) = pkg.properties(pkg.export_bytes(e)) else { return vec![] };
    let mut out = vec![match props.get("SkeletalMesh") {
        Some(package::Value::Str(s)) => s.clone(),
        _ => String::new(),
    }];
    if let Some(package::Value::Structs(list)) = props.get("MaterialOverrides") {
        for o in list {
            let i = o.get("MaterialOverrideIndex").and_then(package::Value::int).unwrap_or(0);
            if let Some(package::Value::Str(p)) = o.get("OverrideMaterial") {
                out.push(format!("{i}={p}"));
            }
        }
    }
    out
}
