//! The Skin Studio's model (the owner, 2026-10-31: "work on creator app for making skins and stuff"): an official 1.8.1 outfit read
//! from the player's own paks (its body and head meshes and each material's colour texture), painted on, previewed in 3D and saved
//! as a cosmetic pack (`docs/cosmetic-packs.md`) whose base is that outfit.
//!
//! Everything here is plain data and pure functions, so it is tested without a window; `main.rs` draws it.

use crate::pack;
use crate::paks::Paks;
use retrora_web::materials::{self, Chain};

/// The textures are read, painted and saved at most this big: a 1024 square is the pack's largest texture, and it keeps a brush
/// stroke's upload to the screen small.
pub const MAX_SIDE: usize = 1024;

/// One outfit the player can start from.
#[derive(Clone, Debug, PartialEq)]
pub struct Outfit {
    pub template: String,
    pub name: String,
    pub meshes: Vec<String>,
    /// Its character parts (`CustomCharacterPart` assets): each names its mesh, the materials it puts on that mesh, and the socket a
    /// hat or a backpack strap hangs from. The same body mesh is several outfits, told apart only by these overrides.
    pub parts: Vec<String>,
}

impl Outfit {
    /// The id without its `AthenaCharacter:` prefix (`CID_028_Athena_Commando_F`).
    pub fn id(&self) -> &str {
        self.template.rsplit(':').next().unwrap_or(&self.template)
    }
}

/// Every 1.8.1 outfit with its meshes (`data/outfits-1.8.1.json` for names, `data/skin-parts-1.8.1.json` for meshes), by name.
pub fn outfits() -> Vec<Outfit> {
    let names: serde_json::Value = serde_json::from_str(include_str!("../../data/outfits-1.8.1.json")).unwrap_or_default();
    let parts: serde_json::Value = serde_json::from_str(include_str!("../../data/skin-parts-1.8.1.json")).unwrap_or_default();
    let mut out: Vec<Outfit> = names
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|o| {
            let template = o["template"].as_str()?.to_string();
            let id = template.rsplit(':').next()?.to_string();
            let list = |key: &str| -> Vec<String> { parts[&id][key].as_array().into_iter().flatten().filter_map(|m| m.as_str().map(str::to_string)).collect() };
            let (meshes, part_assets) = (list("meshes"), list("parts"));
            (!meshes.is_empty()).then(|| Outfit { name: o["name"].as_str().unwrap_or(&id).to_string(), template, meshes, parts: part_assets })
        })
        .collect();
    out.sort_by(|a, b| a.name.cmp(&b.name).then_with(|| a.template.cmp(&b.template)));
    out
}

/// An RGBA picture.
#[derive(Clone, Debug, PartialEq)]
pub struct Image {
    pub w: usize,
    pub h: usize,
    pub rgba: Vec<u8>,
}

impl Image {
    pub fn solid(w: usize, h: usize, c: [u8; 4]) -> Image {
        Image { w, h, rgba: c.iter().copied().cycle().take(w * h * 4).collect() }
    }

    pub fn at(&self, x: usize, y: usize) -> [u8; 4] {
        let i = (y.min(self.h - 1) * self.w + x.min(self.w - 1)) * 4;
        [self.rgba[i], self.rgba[i + 1], self.rgba[i + 2], self.rgba[i + 3]]
    }

    /// The colour at a texture coordinate (wrapped, as the game samples).
    pub fn sample(&self, u: f32, v: f32) -> [u8; 4] {
        let x = (u - u.floor()) * self.w as f32;
        let y = (v - v.floor()) * self.h as f32;
        self.at(x as usize, y as usize)
    }

    /// Halved until each side is at most `max` (box filter), then each side down to a power of two.
    pub fn fit(&self, max: usize) -> Image {
        let mut img = self.clone();
        while (img.w > max || img.h > max) && img.w >= 2 && img.h >= 2 {
            let (w, h) = (img.w / 2, img.h / 2);
            let mut rgba = Vec::with_capacity(w * h * 4);
            for y in 0..h {
                for x in 0..w {
                    for c in 0..4 {
                        let sum: u32 = [(0, 0), (1, 0), (0, 1), (1, 1)].iter().map(|(dx, dy)| img.rgba[((2 * y + dy) * img.w + 2 * x + dx) * 4 + c] as u32).sum();
                        rgba.push((sum / 4) as u8);
                    }
                }
            }
            img = Image { w, h, rgba };
        }
        let pow2 = |n: usize| if n.is_power_of_two() { n } else { (n.next_power_of_two() / 2).max(1) };
        let (w, h) = (pow2(img.w), pow2(img.h));
        if (w, h) == (img.w, img.h) {
            return img;
        }
        let mut rgba = Vec::with_capacity(w * h * 4);
        for y in 0..h {
            for x in 0..w {
                rgba.extend_from_slice(&img.at(x * img.w / w, y * img.h / h));
            }
        }
        Image { w, h, rgba }
    }

    pub fn png(&self) -> Result<Vec<u8>, String> {
        let mut out = Vec::new();
        {
            let mut encoder = png::Encoder::new(&mut out, self.w as u32, self.h as u32);
            encoder.set_color(png::ColorType::Rgba);
            encoder.set_depth(png::BitDepth::Eight);
            encoder.set_compression(png::Compression::High);
            let mut writer = encoder.write_header().map_err(|e| e.to_string())?;
            writer.write_image_data(&self.rgba).map_err(|e| e.to_string())?;
        }
        Ok(out)
    }
}

/// One material of the outfit: the official texture it draws with, and the player's painted copy.
#[derive(Clone, Debug)]
pub struct Layer {
    pub material: String,
    pub texture: String,
    pub original: Image,
    pub painted: Image,
}

impl Layer {
    pub fn changed(&self) -> bool {
        self.original != self.painted
    }

    /// The material's short name (`MI_Athena_Commando_F_Body`).
    pub fn label(&self) -> &str {
        self.material.rsplit(['/', '.']).next().unwrap_or(&self.material)
    }
}

/// One mesh of the outfit, ready to draw: vertices, and triangles with the layer each one is painted with (`None`: no texture).
#[derive(Clone, Debug, Default)]
pub struct Part {
    pub positions: Vec<[f32; 3]>,
    pub normals: Vec<[f32; 3]>,
    pub uvs: Vec<[f32; 2]>,
    pub triangles: Vec<(Option<usize>, [u32; 3])>,
    /// The mesh asset it came from (`.../Bodies/...`, `.../Heads/...`): what kind of part it is.
    pub mesh: String,
    /// The mesh's bone names, and per vertex the four bones (into `bones`) it follows most and how much (adding up to 1): the game's
    /// own skinning, so the part bends exactly as it does in the game.
    pub bones: Vec<String>,
    pub skin: Vec<([u16; 4], [f32; 4])>,
}

impl Part {
    /// What the part is, from its mesh's folder: Body, Head, Hat, Backpack or Part.
    pub fn category(&self) -> &'static str {
        let m = self.mesh.to_ascii_lowercase();
        if m.contains("/bodies/") || m.contains("_body") {
            "Body"
        } else if m.contains("/heads/") || m.contains("_head") {
            "Head"
        } else if m.contains("/hats/") || m.contains("hat") || m.contains("helmet") {
            "Hat"
        } else if m.contains("backpack") {
            "Backpack"
        } else {
            "Part"
        }
    }
}

/// A loaded outfit.
#[derive(Clone, Debug)]
pub struct Model {
    pub outfit: Outfit,
    pub parts: Vec<Part>,
    pub layers: Vec<Layer>,
    /// The centre of the meshes and their largest half-extent, for framing the preview.
    pub center: [f32; 3],
    pub radius: f32,
}

impl Model {
    /// The layer most of the outfit is drawn with: the one the pack's `texture` payload carries.
    pub fn main_layer(&self) -> Option<usize> {
        let mut count = vec![0usize; self.layers.len()];
        for t in self.parts.iter().flat_map(|p| &p.triangles) {
            if let Some(l) = t.0 {
                count[l] += 1;
            }
        }
        (0..self.layers.len()).max_by_key(|&i| count[i])
    }
}

/// The colour texture a material draws with: its own or its parents' diffuse parameter (`retrora_web::materials::resolve`).
pub(crate) fn diffuse_of(paks: &Paks, material: &str) -> Option<String> {
    match materials::resolve(material, |p| Some(paks.package(p).and_then(|pkg| materials::read(&pkg)))) {
        Chain::Ready(surface) => surface.diffuse,
        Chain::Need(_) => None,
    }
}

pub(crate) fn texture(paks: &Paks, path: &str) -> Option<Image> {
    let pkg = paks.package(path)?;
    let (w, h, rgba) = retrora_web::scene::decode_texture_max(&pkg, MAX_SIDE)?;
    let img = Image { w: w as usize, h: h as usize, rgba };
    Some(img.fit(MAX_SIDE))
}

/// A character part as the game reads it: (mesh, material per slot it overrides, attach socket).
fn character_part(paks: &Paks, path: &str) -> Option<(String, Vec<Option<String>>, Option<String>)> {
    use retrora_web::package::Value;
    let pkg = paks.package(path)?;
    let export = pkg.exports.iter().find(|e| pkg.class_name(e) == "CustomCharacterPart")?;
    let (props, _) = pkg.properties(pkg.export_bytes(export))?;
    let mesh = match props.get("SkeletalMesh")? {
        Value::Str(path) => path.clone(),
        _ => return None,
    };
    let mut materials = Vec::new();
    if let Some(Value::Structs(overrides)) = props.get("MaterialOverrides") {
        for entry in overrides {
            let Some(slot) = entry.get("MaterialOverrideIndex").and_then(Value::int).filter(|s| (0..64).contains(s)) else { continue };
            let slot = slot as usize;
            if materials.len() <= slot {
                materials.resize(slot + 1, None);
            }
            materials[slot] = match entry.get("OverrideMaterial") {
                Some(Value::Str(path)) => Some(path.clone()),
                _ => None,
            };
        }
    }
    let socket = props
        .get("AdditionalData")
        .and_then(Value::reference)
        .and_then(|i| usize::try_from(i - 1).ok())
        .and_then(|i| pkg.exports.get(i))
        .and_then(|e| pkg.properties(pkg.export_bytes(e)))
        .and_then(|(props, _)| match props.get("AttachSocketName") {
            Some(Value::Name(name)) => Some(name.to_ascii_lowercase()),
            _ => None,
        });
    Some((mesh, materials, socket))
}

/// The sockets of a mesh and of the skeleton it is built on (socket -> bone, place on the bone).
fn sockets_of(paks: &Paks, mesh: &retrora_web::package::Package) -> std::collections::HashMap<String, (String, retrora_web::pose::Joint)> {
    let mut out = retrora_web::pose::sockets(mesh);
    for k in 0..mesh.imports.len() {
        if mesh.imports[k].class_name == "Skeleton" {
            if let Some(skeleton) = paks.package(&mesh.import_path(-(k as i32) - 1)) {
                for (name, socket) in retrora_web::pose::sockets(&skeleton) {
                    out.entry(name).or_insert(socket);
                }
            }
        }
    }
    out
}

/// Reads an outfit's meshes and textures from the paks: each character part's mesh with the materials the part puts on it, a part
/// with a socket (a hat) hung from that socket on the body in its standing pose.
pub fn load(paks: &Paks, outfit: &Outfit) -> Result<Model, String> {
    let mut parts = Vec::new();
    let mut layers: Vec<Layer> = Vec::new();
    // Every part's mesh, its materials and its socket. The body is the part under Bodies (Skull Trooper lists its head first).
    let mut loaded = Vec::new();
    for index in 0..outfit.meshes.len().max(outfit.parts.len()) {
        let found = outfit.parts.get(index).and_then(|p| character_part(paks, p));
        let (mesh_path, overrides, socket) = match (found, outfit.meshes.get(index)) {
            (Some(part), _) => part,
            (None, Some(mesh)) => (mesh.clone(), Vec::new(), None),
            (None, None) => continue,
        };
        let Some(pkg) = paks.package(&mesh_path) else { continue };
        let Some(mut skel) = retrora_web::skeletal::read(&pkg) else { continue };
        for (slot, material) in overrides.iter().enumerate() {
            if let (Some(material), Some(path)) = (material, skel.material_paths.get_mut(slot)) {
                *path = material.clone();
            }
        }
        let is_body = outfit.parts.get(index).is_some_and(|p| p.to_ascii_lowercase().contains("/bodies/")) || mesh_path.to_ascii_lowercase().contains("/bodies/");
        loaded.push((skel, pkg, socket, is_body, mesh_path));
    }
    let body = loaded.iter().position(|l| l.3).unwrap_or(0);
    let (bones, mut sockets) = match loaded.get(body) {
        Some((skel, pkg, _, _, _)) => {
            let pose = retrora_web::pose::component(&skel.bones, &Default::default());
            (retrora_web::pose::named_pose(&skel.bones, &pose), sockets_of(paks, pkg))
        }
        None => Default::default(),
    };
    // Every unhung part lends its sockets (the body's win), and the rest come from the shared player skeleton, which is where 1.8.1
    // keeps them (`hat`, `backpack`, `glasses`); the browser game reads the same one (`retrora_web::characters::SKELETON`).
    for (_, pkg, socket, _, _) in &loaded {
        if socket.is_none() {
            for (name, place) in sockets_of(paks, pkg) {
                sockets.entry(name).or_insert(place);
            }
        }
    }
    if let Some(skeleton) = paks.package(retrora_web::characters::SKELETON) {
        for (name, place) in retrora_web::pose::sockets(&skeleton) {
            sockets.entry(name).or_insert(place);
        }
    }
    for (mut skel, _, socket, _, mesh_path) in loaded {
        if let Some(socket) = &socket {
            let Some((bone, local)) = sockets.get(socket) else { continue };
            let Some(parent) = bones.get(bone) else { continue };
            let placed = retrora_web::pose::attach(&skel, retrora_web::pose::compose(*parent, *local));
            skel.positions = placed.positions;
            skel.normals = placed.normals;
        }
        let mut layer_of = Vec::new();
        for material in &skel.material_paths {
            let found = layers.iter().position(|l| l.material.eq_ignore_ascii_case(material));
            let index = found.or_else(|| {
                let texture_path = diffuse_of(paks, material)?;
                let original = texture(paks, &texture_path)?;
                layers.push(Layer { material: material.clone(), texture: texture_path, painted: original.clone(), original });
                Some(layers.len() - 1)
            });
            layer_of.push(index);
        }
        let vertices = skel.positions.len() / 3;
        let mut part = Part {
            positions: skel.positions.chunks_exact(3).map(|c| [c[0], c[1], c[2]]).collect(),
            normals: skel.normals.chunks_exact(3).map(|c| [c[0], c[1], c[2]]).collect(),
            uvs: skel.uvs.chunks_exact(2).map(|c| [c[0], c[1]]).collect(),
            triangles: Vec::new(),
            bones: skel.bones.iter().map(|b| b.name.clone()).collect(),
            skin: (0..vertices)
                .map(|v| {
                    // The four strongest of the eight stored influences, renormalised.
                    let mut all: Vec<(u16, f32)> = (0..8).map(|k| (skel.skin_bones.get(v * 8 + k).copied().unwrap_or(0) as u16, skel.skin_weights.get(v * 8 + k).copied().unwrap_or(0) as f32)).collect();
                    all.sort_by(|a, b| b.1.total_cmp(&a.1));
                    let sum: f32 = all.iter().take(4).map(|x| x.1).sum::<f32>().max(1e-6);
                    let mut bones = [0u16; 4];
                    let mut weights = [0f32; 4];
                    for k in 0..4 {
                        bones[k] = all[k].0;
                        weights[k] = all[k].1 / sum;
                    }
                    if all[0].1 <= 0.0 {
                        weights = [1.0, 0.0, 0.0, 0.0];
                    }
                    (bones, weights)
                })
                .collect(),
            mesh: mesh_path,
        };
        part.normals.resize(vertices, [0.0, 0.0, 1.0]);
        part.uvs.resize(vertices, [0.0, 0.0]);
        for section in &skel.sections {
            let layer = layer_of.get(section.material as usize).copied().flatten();
            let first = section.base_index as usize;
            for t in 0..section.triangles as usize {
                let Some(tri) = skel.indices.get(first + 3 * t..first + 3 * t + 3) else { break };
                if tri.iter().all(|&i| (i as usize) < vertices) {
                    part.triangles.push((layer, [tri[0], tri[1], tri[2]]));
                }
            }
        }
        if !part.triangles.is_empty() {
            parts.push(part);
        }
    }
    if parts.is_empty() {
        return Err(format!("{} could not be read from this build's files.", outfit.name));
    }
    let (mut lo, mut hi) = ([f32::MAX; 3], [f32::MIN; 3]);
    for p in parts.iter().flat_map(|p| &p.positions) {
        for k in 0..3 {
            lo[k] = lo[k].min(p[k]);
            hi[k] = hi[k].max(p[k]);
        }
    }
    let center = [(lo[0] + hi[0]) / 2.0, (lo[1] + hi[1]) / 2.0, (lo[2] + hi[2]) / 2.0];
    let radius = (0..3).map(|k| (hi[k] - lo[k]) / 2.0).fold(1.0, f32::max);
    Ok(Model { outfit: outfit.clone(), parts, layers, center, radius })
}

// ---- Painting -------------------------------------------------------------------------------------------------------------------

/// Paints a soft round dab of `color` at pixel `(x, y)`. `hardness` 0..1: how much of the radius is solid before it fades.
pub fn dab(img: &mut Image, x: f32, y: f32, radius: f32, color: [u8; 4], hardness: f32) {
    let r = radius.max(0.5);
    let (x0, x1) = ((x - r).floor().max(0.0) as usize, ((x + r).ceil() as usize).min(img.w));
    let (y0, y1) = ((y - r).floor().max(0.0) as usize, ((y + r).ceil() as usize).min(img.h));
    let solid = r * hardness.clamp(0.0, 1.0);
    for py in y0..y1 {
        for px in x0..x1 {
            let d = ((px as f32 + 0.5 - x).powi(2) + (py as f32 + 0.5 - y).powi(2)).sqrt();
            if d > r {
                continue;
            }
            let a = if d <= solid { 1.0 } else { 1.0 - (d - solid) / (r - solid).max(1e-3) } * color[3] as f32 / 255.0;
            let i = (py * img.w + px) * 4;
            for c in 0..3 {
                img.rgba[i + c] = (img.rgba[i + c] as f32 * (1.0 - a) + color[c] as f32 * a).round() as u8;
            }
        }
    }
}

/// Puts the official texture back inside a round area: the eraser.
pub fn restore(img: &mut Image, original: &Image, x: f32, y: f32, radius: f32) {
    let r = radius.max(0.5);
    let (x0, x1) = ((x - r).floor().max(0.0) as usize, ((x + r).ceil() as usize).min(img.w));
    let (y0, y1) = ((y - r).floor().max(0.0) as usize, ((y + r).ceil() as usize).min(img.h));
    for py in y0..y1 {
        for px in x0..x1 {
            if ((px as f32 + 0.5 - x).powi(2) + (py as f32 + 0.5 - y).powi(2)).sqrt() <= r {
                let i = (py * img.w + px) * 4;
                img.rgba[i..i + 4].copy_from_slice(&original.rgba[i..i + 4]);
            }
        }
    }
}

/// Dabs along a line, so a fast stroke has no gaps.
pub fn stroke(from: (f32, f32), to: (f32, f32), radius: f32, mut each: impl FnMut(f32, f32)) {
    let length = ((to.0 - from.0).powi(2) + (to.1 - from.1).powi(2)).sqrt();
    let steps = (length / (radius * 0.35).max(0.5)).ceil().max(1.0) as usize;
    for s in 1..=steps {
        let t = s as f32 / steps as f32;
        each(from.0 + (to.0 - from.0) * t, from.1 + (to.1 - from.1) * t);
    }
}

fn luma(c: [u8; 3]) -> f32 {
    0.299 * c[0] as f32 + 0.587 * c[1] as f32 + 0.114 * c[2] as f32
}

/// Recolours every part of the texture that is (in the official texture) close to `from`: those pixels become `to`, keeping their
/// shading (each one's brightness against `from`'s). `tolerance` 0..1. Painted strokes elsewhere are left alone. Returns how many
/// pixels changed.
pub fn recolor(img: &mut Image, original: &Image, from: [u8; 3], to: [u8; 3], tolerance: f32) -> usize {
    let limit = (tolerance.clamp(0.0, 1.0) * 441.7).max(1.0);
    let base = luma(from).max(8.0);
    let mut changed = 0;
    for i in (0..original.rgba.len()).step_by(4) {
        let o = [original.rgba[i], original.rgba[i + 1], original.rgba[i + 2]];
        let d = ((o[0] as f32 - from[0] as f32).powi(2) + (o[1] as f32 - from[1] as f32).powi(2) + (o[2] as f32 - from[2] as f32).powi(2)).sqrt();
        if d > limit {
            continue;
        }
        let shade = (luma(o) / base).clamp(0.0, 2.5);
        // Pixels near the edge of the tolerance blend, so the recoloured area has no hard rim.
        let blend = (1.0 - (d / limit).powi(4)).clamp(0.0, 1.0);
        for c in 0..3 {
            let target = (to[c] as f32 * shade).clamp(0.0, 255.0);
            img.rgba[i + c] = (img.rgba[i + c] as f32 * (1.0 - blend) + target * blend).round() as u8;
        }
        changed += 1;
    }
    changed
}

// ---- The preview ----------------------------------------------------------------------------------------------------------------

/// Draws the outfit into a `size` square, turned by `yaw` and tilted by `pitch` (radians), lit from the viewer, with a z-buffer.
/// Yaw 0 is the front. The background is transparent, so the same picture is the pack's icon.
pub fn render(model: &Model, yaw: f32, pitch: f32, size: usize) -> Image {
    render_hits(model, yaw, pitch, size).0
}

/// What a pixel of the preview shows: a texture (its layer) at a texture coordinate, wrapped into 0..1.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Hit {
    pub layer: usize,
    pub u: f32,
    pub v: f32,
}

impl Hit {
    /// The texel this is on its layer's texture.
    pub fn pixel(&self, img: &Image) -> (f32, f32) {
        (self.u * img.w as f32, self.v * img.h as f32)
    }
}

/// `render`, and for every pixel the texture point it shows (`None`: background, or a part with no texture). Painting on the
/// preview paints there.
pub fn render_hits(model: &Model, yaw: f32, pitch: f32, size: usize) -> (Image, Vec<Option<Hit>>) {
    let mut hits: Vec<Option<Hit>> = vec![None; size * size];
    let mut img = Image::solid(size, size, [0, 0, 0, 0]);
    let mut depth = vec![f32::MIN; size * size];
    let (sy, cy, sp, cp) = (yaw.sin(), yaw.cos(), pitch.sin(), pitch.cos());
    let scale = size as f32 * 0.46 / model.radius;
    // Unreal: X forward, Y right, Z up. The view turns about Z, then tilts; the screen is (x, -z) and the depth is y.
    let view = |p: [f32; 3]| {
        let (x, y, z) = (p[0] - model.center[0], p[1] - model.center[1], p[2] - model.center[2]);
        let (x, y) = (x * cy - y * sy, x * sy + y * cy);
        let (y, z) = (y * cp - z * sp, y * sp + z * cp);
        [x, y, z]
    };
    // A normal's depth part after the same turn and tilt: how squarely it faces the viewer.
    let turn = |n: [f32; 3]| (n[0] * sy + n[1] * cy) * cp - n[2] * sp;
    for part in &model.parts {
        let projected: Vec<[f32; 3]> = part
            .positions
            .iter()
            .map(|&p| {
                let v = view(p);
                // Nearer is +y: a turn, not a mirror (with -y the outfit's left showed on the left, as in a mirror).
                [size as f32 / 2.0 + v[0] * scale, size as f32 / 2.0 - v[2] * scale, v[1]]
            })
            .collect();
        let light: Vec<f32> = part.normals.iter().map(|&n| 0.35 + 0.65 * (-turn(n)).abs().min(1.0)).collect();
        for (layer, tri) in &part.triangles {
            let [a, b, c] = tri.map(|i| i as usize);
            let (pa, pb, pc) = (projected[a], projected[b], projected[c]);
            let area = (pb[0] - pa[0]) * (pc[1] - pa[1]) - (pb[1] - pa[1]) * (pc[0] - pa[0]);
            if area.abs() < 1e-6 {
                continue;
            }
            let x0 = pa[0].min(pb[0]).min(pc[0]).floor().max(0.0) as usize;
            let x1 = (pa[0].max(pb[0]).max(pc[0]).ceil() as usize).min(size);
            let y0 = pa[1].min(pb[1]).min(pc[1]).floor().max(0.0) as usize;
            let y1 = (pa[1].max(pb[1]).max(pc[1]).ceil() as usize).min(size);
            for py in y0..y1 {
                for px in x0..x1 {
                    let (fx, fy) = (px as f32 + 0.5, py as f32 + 0.5);
                    let w0 = ((pb[0] - fx) * (pc[1] - fy) - (pb[1] - fy) * (pc[0] - fx)) / area;
                    let w1 = ((pc[0] - fx) * (pa[1] - fy) - (pc[1] - fy) * (pa[0] - fx)) / area;
                    let w2 = 1.0 - w0 - w1;
                    if w0 < 0.0 || w1 < 0.0 || w2 < 0.0 {
                        continue;
                    }
                    let z = w0 * pa[2] + w1 * pb[2] + w2 * pc[2];
                    let k = py * size + px;
                    if z <= depth[k] {
                        continue;
                    }
                    let mut hit = None;
                    let colour = match layer.and_then(|l| model.layers.get(l).map(|tex| (l, tex))) {
                        Some((index, l)) => {
                            let u = w0 * part.uvs[a][0] + w1 * part.uvs[b][0] + w2 * part.uvs[c][0];
                            let v = w0 * part.uvs[a][1] + w1 * part.uvs[b][1] + w2 * part.uvs[c][1];
                            let s = l.painted.sample(u, v);
                            // A cut-out (a strap, an edge) is see-through, as in the game.
                            if s[3] < 96 {
                                continue;
                            }
                            hit = Some(Hit { layer: index, u: u - u.floor(), v: v - v.floor() });
                            s
                        }
                        None => [150, 150, 160, 255],
                    };
                    depth[k] = z;
                    hits[k] = hit;
                    let lit = w0 * light[a] + w1 * light[b] + w2 * light[c];
                    let i = k * 4;
                    for ch in 0..3 {
                        img.rgba[i + ch] = (colour[ch] as f32 * lit).min(255.0) as u8;
                    }
                    img.rgba[i + 3] = 255;
                }
            }
        }
    }
    (img, hits)
}

// ---- The pack -------------------------------------------------------------------------------------------------------------------

/// The texture as the pack carries it: a PNG of at most 1 MB and 1024 a side (halved until it fits).
fn pack_texture(img: &Image) -> Result<Vec<u8>, String> {
    let mut side = pack::TEXTURE_MAX_SIDE as usize;
    loop {
        let png = img.fit(side).png()?;
        if png.len() <= pack::TEXTURE_MAX_BYTES || side <= 64 {
            return Ok(png);
        }
        side /= 2;
    }
}

/// The pack for a painted outfit: `cosmetic.json` with the outfit as its base, the main layer as `texture` (what the browser game and
/// the locker page draw), every other painted layer as a `material-texture` (naming the official material it replaces; for a
/// future PC pak and for extensions), and an `icon` rendered from the preview.
pub fn pack_files(model: &Model, name: &str, description: &str, rarity: &str, icon: &Image) -> Result<(pack::Meta, Vec<(String, Vec<u8>)>), String> {
    let main = model.main_layer().ok_or("This outfit has no texture to paint.")?;
    let mut payloads = vec![pack::Payload { kind: "texture".into(), file: "texture.png".into(), material: Some(model.layers[main].material.clone()) }];
    let mut files = vec![("texture.png".to_string(), pack_texture(&model.layers[main].painted)?)];
    for (i, layer) in model.layers.iter().enumerate() {
        if i == main || !layer.changed() {
            continue;
        }
        let file = format!("materials/{}.png", layer.label());
        payloads.push(pack::Payload { kind: "material-texture".into(), file: file.clone(), material: Some(layer.material.clone()) });
        files.push((file, pack_texture(&layer.painted)?));
    }
    payloads.push(pack::Payload { kind: "icon".into(), file: "icon.png".into(), material: None });
    files.push(("icon.png".into(), icon.png()?));
    let meta = pack::Meta {
        format: pack::FORMAT,
        kind: "outfit".into(),
        name: name.trim().to_string(),
        description: description.trim().to_string(),
        rarity: rarity.to_string(),
        base: model.outfit.template.clone(),
        template: None,
        everyone: false,
        payloads,
    };
    Ok((meta, files))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_outfit_has_its_meshes() {
        let all = outfits();
        assert!(all.len() > 20, "{}", all.len());
        let raider = all.iter().find(|o| o.template.ends_with("CID_028_Athena_Commando_F")).expect("Renegade Raider");
        assert!(!raider.meshes.is_empty());
        assert_eq!(raider.id(), "CID_028_Athena_Commando_F");
    }

    #[test]
    fn a_dab_paints_round_and_the_eraser_puts_it_back() {
        let original = Image::solid(16, 16, [10, 20, 30, 255]);
        let mut img = original.clone();
        dab(&mut img, 8.0, 8.0, 3.0, [255, 0, 0, 255], 1.0);
        assert_eq!(img.at(8, 8), [255, 0, 0, 255]);
        assert_eq!(img.at(0, 0), [10, 20, 30, 255], "outside the dab");
        restore(&mut img, &original, 8.0, 8.0, 4.0);
        assert_eq!(img, original);
    }

    #[test]
    fn recolour_changes_only_the_matching_colour_and_keeps_its_shading() {
        let mut original = Image::solid(2, 1, [200, 40, 40, 255]);
        original.rgba[4..8].copy_from_slice(&[20, 200, 20, 255]);
        let mut img = original.clone();
        let changed = recolor(&mut img, &original, [200, 40, 40], [40, 40, 200], 0.1);
        assert_eq!(changed, 1);
        assert_eq!(img.at(0, 0), [40, 40, 200, 255], "the red became blue at the same brightness");
        assert_eq!(img.at(1, 0), [20, 200, 20, 255], "the green is untouched");
    }

    #[test]
    fn a_texture_fits_the_pack() {
        let big = Image::solid(2048, 1024, [1, 2, 3, 255]);
        let fitted = big.fit(1024);
        assert_eq!((fitted.w, fitted.h), (1024, 512));
        let odd = Image::solid(300, 300, [1, 2, 3, 255]).fit(1024);
        assert_eq!((odd.w, odd.h), (256, 256));
        let png = fitted.png().unwrap();
        assert_eq!(pack::png_size(&png), Some((1024, 512)));
    }

    /// The real thing, from this PC's installed 1.8.1 (`RETRORA_SKIN_OUT` names a folder for the pictures):
    /// `cargo test -p retrora-creator real_outfits -- --ignored --nocapture`.
    #[test]
    #[ignore]
    fn real_outfits_load_paint_and_render() {
        let folder = crate::paks::find_181().expect("an installed 1.8.1");
        let paks = Paks::open(&folder).unwrap();
        let out = std::path::PathBuf::from(std::env::var("RETRORA_SKIN_OUT").unwrap_or_else(|_| std::env::temp_dir().to_string_lossy().into_owned()));
        let all = outfits();
        for id in ["CID_028_Athena_Commando_F", "CID_001_Athena_Commando_F_Default", "CID_029_Athena_Commando_F_Halloween", "CID_030_Athena_Commando_M_Halloween"] {
            let Some(outfit) = all.iter().find(|o| o.id() == id) else { continue };
            let started = std::time::Instant::now();
            let mut model = load(&paks, outfit).unwrap_or_else(|e| panic!("{id}: {e}"));
            let triangles: usize = model.parts.iter().map(|p| p.triangles.len()).sum();
            let textured = model.parts.iter().flat_map(|p| &p.triangles).filter(|t| t.0.is_some()).count();
            println!("{id} ({}): {} parts, {triangles} triangles ({textured} textured), layers {:?}, loaded in {:?}", outfit.name, model.parts.len(),
                model.layers.iter().map(|l| format!("{} {}x{} <- {}", l.label(), l.original.w, l.original.h, l.texture)).collect::<Vec<_>>(), started.elapsed());
            assert!(textured * 2 > triangles, "most of {id} is textured");
            let main = model.main_layer().unwrap();
            let target = model.layers[main].original.at(model.layers[main].original.w / 2, model.layers[main].original.h / 2);
            let layer = &mut model.layers[main];
            let changed = recolor(&mut layer.painted, &layer.original.clone(), [target[0], target[1], target[2]], [120, 60, 220], 0.2);
            let started = std::time::Instant::now();
            let front = render(&model, 0.0, 0.0, 360);
            println!("  recoloured {changed} pixels; rendered 360 in {:?}", started.elapsed());
            std::fs::write(out.join(format!("{id}-front.png")), front.png().unwrap()).unwrap();
            std::fs::write(out.join(format!("{id}-side.png")), render(&model, std::f32::consts::FRAC_PI_2, 0.2, 360).png().unwrap()).unwrap();
            std::fs::write(out.join(format!("{id}-texture.png")), model.layers[main].painted.png().unwrap()).unwrap();
            let (meta, files) = pack_files(&model, &format!("{} Remix", outfit.name), "", "epic", &render(&model, 0.0, 0.0, 256)).unwrap();
            assert!(pack::check(&meta, &files).is_empty(), "{:?}", pack::check(&meta, &files));
        }
    }

    /// A one-triangle "outfit" facing the viewer draws its texture's colour in the middle of the picture and nothing in the corners.
    #[test]
    fn the_preview_draws_the_painted_texture() {
        let layer = Layer { material: "/game/m".into(), texture: "/game/t".into(), original: Image::solid(4, 4, [0, 200, 0, 255]), painted: Image::solid(4, 4, [0, 200, 0, 255]) };
        let part = Part {
            positions: vec![[-50.0, 0.0, -50.0], [50.0, 0.0, -50.0], [0.0, 0.0, 60.0]],
            normals: vec![[0.0, -1.0, 0.0]; 3],
            uvs: vec![[0.1, 0.1]; 3],
            triangles: vec![(Some(0), [0, 1, 2])],
            ..Default::default()
        };
        let model = Model {
            outfit: Outfit { template: "AthenaCharacter:CID_X".into(), name: "X".into(), meshes: vec![], parts: vec![] },
            parts: vec![part],
            layers: vec![layer],
            center: [0.0; 3],
            radius: 60.0,
        };
        let img = render(&model, 0.0, 0.0, 64);
        let middle = img.at(32, 34);
        assert!(middle[1] > 100 && middle[0] < 20 && middle[3] == 255, "{middle:?}");
        assert_eq!(img.at(1, 1)[3], 0, "transparent around it");
        let (meta, files) = pack_files(&model, "Green", "", "rare", &img).unwrap();
        assert!(pack::check(&meta, &files).is_empty(), "{:?}", pack::check(&meta, &files));
        assert_eq!(meta.base, "AthenaCharacter:CID_X");
    }

    #[test]
    fn the_preview_knows_which_texel_each_pixel_shows() {
        // A square facing the viewer, its texture across it: the picture's middle shows the texture's middle, the corner its corner.
        let part = Part {
            positions: vec![[-50.0, 0.0, -50.0], [50.0, 0.0, -50.0], [50.0, 0.0, 50.0], [-50.0, 0.0, 50.0]],
            normals: vec![[0.0, 1.0, 0.0]; 4],
            uvs: vec![[0.0, 1.0], [1.0, 1.0], [1.0, 0.0], [0.0, 0.0]],
            triangles: vec![(Some(0), [0, 1, 2]), (Some(0), [0, 2, 3])],
            ..Default::default()
        };
        let img = Image::solid(8, 8, [200, 200, 200, 255]);
        let layer = Layer { material: "M".into(), texture: "T".into(), original: img.clone(), painted: img };
        let model = Model {
            outfit: Outfit { template: "AthenaCharacter:CID_X".into(), name: "X".into(), meshes: vec![], parts: vec![] },
            parts: vec![part],
            layers: vec![layer],
            center: [0.0; 3],
            radius: 60.0,
        };
        let (_, hits) = render_hits(&model, 0.0, 0.0, 120);
        let mid = hits[60 * 120 + 60].expect("the middle is on the texture");
        assert_eq!(mid.layer, 0);
        assert!((mid.u - 0.5).abs() < 0.02 && (mid.v - 0.5).abs() < 0.02, "{mid:?}");
        // Upper left of the picture: the texture's top left (u 0, v 0).
        let corner = hits[18 * 120 + 18].unwrap();
        assert!(corner.u < 0.1 && corner.v < 0.1, "{corner:?}");
        assert!(hits[0].is_none(), "background");
    }

    #[test]
    fn the_front_view_is_not_a_mirror() {
        // A small square on the outfit's left (+X in the mesh, facing +Y) shows on the viewer's right, as when facing someone.
        let square = |x: f32| Part {
            positions: vec![[x - 5.0, 0.0, -5.0], [x + 5.0, 0.0, -5.0], [x + 5.0, 0.0, 5.0], [x - 5.0, 0.0, 5.0]],
            normals: vec![[0.0, 1.0, 0.0]; 4],
            uvs: vec![[0.0, 0.0]; 4],
            triangles: vec![(None, [0, 1, 2]), (None, [0, 2, 3])],
            ..Default::default()
        };
        let model = Model {
            outfit: Outfit { template: "AthenaCharacter:CID_X".into(), name: "X".into(), meshes: vec![], parts: vec![] },
            parts: vec![square(40.0)],
            layers: vec![],
            center: [0.0; 3],
            radius: 60.0,
        };
        let img = render(&model, 0.0, 0.0, 64);
        let lit = |x0: usize, x1: usize| (x0..x1).any(|x| img.at(x, 32)[3] == 255);
        assert!(lit(40, 64) && !lit(0, 24), "the left of the outfit is on the right of the picture");
    }
}

