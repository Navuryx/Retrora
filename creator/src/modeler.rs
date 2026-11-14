//! The Model Maker page: build a cosmetic in 3D from shapes (boxes, spheres, cylinders, cones, wedges, rings), each moved, turned,
//! sized, tapered and coloured, around a see-through guide of the player's body. Save the project, export glTF (.glb), or save it as
//! a pack (`gltf` payload plus an icon). Units are the game's: centimetres, X forward, Y right, Z up, feet at Z 0.

use crate::{heading, pack, skin::Image, ACCENT, DANGER, OK, OUTLINE, SURFACE, SURFACE_HIGH, TEXT_DIM};
use eframe::egui::{self, Color32, RichText};
use serde::{Deserialize, Serialize};

pub const PROJECT_FORMAT: u32 = 1;
const UNDO_STEPS: usize = 64;
/// What a model pack can be: the kinds that have an official base to fall back on.
const MODEL_KINDS: [&str; 4] = ["outfit", "backpack", "pickaxe", "glider"];

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Kind {
    Box,
    Sphere,
    Cylinder,
    Cone,
    Wedge,
    Ring,
    /// A model read from a file (`import.rs`): its own triangles, in `Shape::model`.
    Imported,
}

impl Kind {
    const ALL: [Kind; 6] = [Kind::Box, Kind::Sphere, Kind::Cylinder, Kind::Cone, Kind::Wedge, Kind::Ring];

    fn label(self) -> &'static str {
        match self {
            Kind::Box => "Box",
            Kind::Sphere => "Sphere",
            Kind::Cylinder => "Cylinder",
            Kind::Cone => "Cone",
            Kind::Wedge => "Wedge",
            Kind::Ring => "Ring",
            Kind::Imported => "Imported model",
        }
    }

    /// Round shapes have a smoothness setting; flat ones do not.
    fn round(self) -> bool {
        !matches!(self, Kind::Box | Kind::Wedge | Kind::Imported)
    }
}

/// One shape of the model.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Shape {
    pub name: String,
    pub kind: Kind,
    pub position: [f32; 3],
    /// Degrees: roll about X, pitch about Y, yaw about Z (applied in that order).
    pub rotation: [f32; 3],
    /// The extent along each axis, in centimetres.
    pub size: [f32; 3],
    /// The top's width as a share of the bottom's (1 straight, 0 a point, 2 twice as wide).
    #[serde(default = "one")]
    pub taper: f32,
    pub color: [u8; 3],
    /// Unlit and full bright, and emissive in the glTF.
    #[serde(default)]
    pub glow: bool,
    /// Also drawn reflected to the other side (Y to -Y): one arm makes both.
    #[serde(default)]
    pub mirror: bool,
    #[serde(default = "segments")]
    pub segments: u32,
    /// The skeleton bone it follows when the model is rigged (`None`: the nearest). Its mirror image follows the other side's.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bone: Option<String>,
    /// Rigged, it bends at the joints with the next bone (a sleeve); off, it stays rigid on its own bone (a sword).
    #[serde(default = "yes")]
    pub bend: bool,
    /// An imported model's triangles (`Kind::Imported`), shared between copies.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<std::sync::Arc<Imported>>,
    /// A picture on the shape, tinted by `color` (white shows it as it is).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub texture: Option<std::sync::Arc<Texture>>,
    /// How rounded a box's or cylinder's edges and corners are: 0 sharp, 0.5 as round as it can be (a share of the unit box).
    #[serde(default, skip_serializing_if = "is_zero")]
    pub round: f32,
}

fn is_zero(v: &f32) -> bool {
    *v == 0.0
}

/// A picture painted on a shape, at most 1024 a side. Saved in the project as a base64 PNG; compared by a hash of its pixels.
#[derive(Clone, Debug)]
pub struct Texture {
    pub id: u64,
    pub image: Image,
}

impl PartialEq for Texture {
    fn eq(&self, other: &Self) -> bool {
        self.id == other.id
    }
}

impl Texture {
    pub fn new(image: Image) -> Texture {
        use std::hash::{Hash, Hasher};
        let image = if image.w > 1024 || image.h > 1024 { image.fit(1024) } else { image };
        let mut h = std::collections::hash_map::DefaultHasher::new();
        (image.w, image.h).hash(&mut h);
        image.rgba.hash(&mut h);
        Texture { id: h.finish(), image }
    }

    /// A PNG or JPEG file's pixels.
    pub fn decode(data: &[u8]) -> Result<Texture, String> {
        let img = image::load_from_memory(data).map_err(|e| format!("That picture does not read ({e}). Use a PNG or JPEG."))?.to_rgba8();
        Ok(Texture::new(Image { w: img.width() as usize, h: img.height() as usize, rgba: img.into_raw() }))
    }

    /// The colour at a texture coordinate, wrapped.
    fn sample(&self, u: f32, v: f32) -> [u8; 4] {
        self.image.sample(u, v)
    }
}

impl Serialize for Texture {
    fn serialize<S: serde::Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        let png = self.image.png().map_err(serde::ser::Error::custom)?;
        serde_json::json!({ "png": crate::import::base64_encode(&png) }).serialize(s)
    }
}

impl<'de> Deserialize<'de> for Texture {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Texture, D::Error> {
        let v = serde_json::Value::deserialize(d)?;
        let text = v["png"].as_str().ok_or_else(|| serde::de::Error::custom("a texture without its png"))?;
        let png = crate::import::base64(text).ok_or_else(|| serde::de::Error::custom("a texture's png is not base64"))?;
        Texture::decode(&png).map_err(serde::de::Error::custom)
    }
}


/// An imported part's triangles in the unit box (-0.5 to 0.5 each way, like every shape), wound outward.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Imported {
    /// A hash of the triangles: two shapes compare by it, not by every vertex, many times a frame.
    pub id: u64,
    pub positions: Vec<[f32; 3]>,
    pub indices: Vec<u32>,
    /// Texture coordinates per vertex (none: the part had no texture).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub uvs: Vec<[f32; 2]>,
    /// The game's own skinning when the part came from a real outfit: its bone names, and per vertex four bones (into
    /// `skin_bones`) and weights. Empty: the Model Maker works out what each vertex follows.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub skin_bones: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub skin: Vec<([u16; 4], [f32; 4])>,
}

impl PartialEq for Imported {
    fn eq(&self, other: &Self) -> bool {
        self.id == other.id
    }
}

impl Imported {
    pub fn new(positions: Vec<[f32; 3]>, indices: Vec<u32>, uvs: Vec<[f32; 2]>) -> Imported {
        use std::hash::{Hash, Hasher};
        let mut h = std::collections::hash_map::DefaultHasher::new();
        positions.iter().flatten().chain(uvs.iter().flatten()).for_each(|f| f.to_bits().hash(&mut h));
        indices.hash(&mut h);
        Imported { id: h.finish(), positions, indices, uvs, skin_bones: Vec::new(), skin: Vec::new() }
    }
}

/// A real 1.8.1 outfit (loaded by the Skin Studio from the player's own build) as shapes: one per part and material, with its real
/// mesh, its official texture and the game's own skin weights, named by what it is ("Head: MI_..."), so a part can be swapped for
/// another outfit's, tinted, or have shapes added on top. Positions go from the skeleton's space to the Model Maker's.
pub fn real_outfit(model: &crate::skin::Model) -> Vec<Shape> {
    let mut out = Vec::new();
    for part in &model.parts {
        let mut groups: Vec<(Option<usize>, Vec<[u32; 3]>)> = Vec::new();
        for (layer, tri) in &part.triangles {
            match groups.iter_mut().find(|g| g.0 == *layer) {
                Some(g) => g.1.push(*tri),
                None => groups.push((*layer, vec![*tri])),
            }
        }
        for (layer, tris) in groups {
            // Only the vertices these triangles use, in their first-use order.
            let mut remap: std::collections::HashMap<u32, u32> = Default::default();
            let mut used = Vec::new();
            let mut indices = Vec::with_capacity(tris.len() * 3);
            for t in &tris {
                for &i in t {
                    let k = *remap.entry(i).or_insert_with(|| {
                        used.push(i as usize);
                        used.len() as u32 - 1
                    });
                    indices.push(k);
                }
            }
            let placed: Vec<[f32; 3]> = used.iter().map(|&i| crate::rig::to_model(part.positions[i])).collect();
            let (mut a, mut b) = ([f32::MAX; 3], [f32::MIN; 3]);
            for p in &placed {
                for k in 0..3 {
                    a[k] = a[k].min(p[k]);
                    b[k] = b[k].max(p[k]);
                }
            }
            let centre = [0, 1, 2].map(|k| (a[k] + b[k]) / 2.0);
            let size = [0, 1, 2].map(|k| (b[k] - a[k]).max(0.01));
            let unit: Vec<[f32; 3]> = placed.iter().map(|p| [0, 1, 2].map(|k| (p[k] - centre[k]) / size[k])).collect();
            let uvs: Vec<[f32; 2]> = used.iter().map(|&i| part.uvs.get(i).copied().unwrap_or([0.0, 0.0])).collect();
            let mut imported = Imported::new(unit, indices, uvs);
            if part.skin.len() >= part.positions.len() {
                imported.skin_bones = part.bones.clone();
                imported.skin = used.iter().map(|&i| part.skin[i]).collect();
            }
            let label = layer.map(|l| model.layers[l].label().to_string()).unwrap_or_else(|| "untextured".into());
            // A hat hangs from the head's socket with weights on its own little skeleton: it rides the head, rigid.
            let hat = part.category() == "Hat";
            out.push(Shape {
                bone: hat.then(|| "head".to_string()),
                bend: !hat,
                model: Some(std::sync::Arc::new(imported)),
                texture: layer.map(|l| std::sync::Arc::new(Texture::new(model.layers[l].original.clone()))),
                ..Shape::new(Kind::Imported, &format!("{}: {label}", part.category()).chars().take(40).collect::<String>(), centre, size, [255, 255, 255])
            });
        }
    }
    out
}

/// The category a shape from `real_outfit` belongs to ("Head" of "Head: MI_..."), or none for a hand-made shape.
pub fn real_category(shape: &Shape) -> Option<&str> {
    if shape.kind != Kind::Imported {
        return None;
    }
    let (cat, _) = shape.name.split_once(": ")?;
    ["Body", "Head", "Hat", "Backpack", "Part"].contains(&cat).then_some(cat)
}

/// Fits an imported character to the 1.8.1 player: scaled so its top is the top of the player's head, its middle over the pelvis,
/// feet on the floor. Then each vertex follows the bone nearest it, so a model made anywhere bends with the game's animations.
pub fn fit_to_skeleton(shapes: &mut [Shape], skeleton: &crate::rig::Skeleton) {
    let (mut lo, mut hi) = ([f32::MAX; 3], [f32::MIN; 3]);
    for s in shapes.iter() {
        for p in mesh(s).positions {
            for k in 0..3 {
                lo[k] = lo[k].min(p[k]);
                hi[k] = hi[k].max(p[k]);
            }
        }
    }
    if hi[2] - lo[2] < 1e-3 {
        return;
    }
    let top = skeleton.at("head").map_or(180.0, |h| h[2] + 16.0);
    let pelvis = skeleton.at("pelvis").unwrap_or([0.0, 0.0, 95.0]);
    let scale = top / (hi[2] - lo[2]);
    let mid = [(lo[0] + hi[0]) / 2.0, (lo[1] + hi[1]) / 2.0];
    for s in shapes.iter_mut() {
        s.position = [(s.position[0] - mid[0]) * scale + pelvis[0], (s.position[1] - mid[1]) * scale + pelvis[1], (s.position[2] - lo[2]) * scale];
        s.size = s.size.map(|v| v * scale);
        s.bone = None;
        s.bend = true;
    }
}

/// Imported parts as shapes, kept where they were relative to each other. `fit` scales the whole model to player height (180 cm);
/// `floor` stands it on the floor.
pub fn shapes_from(parts: &[crate::import::Part], fit: bool, floor: bool) -> Vec<Shape> {
    let (mut lo, mut hi) = ([f32::MAX; 3], [f32::MIN; 3]);
    for p in parts.iter().flat_map(|p| &p.positions) {
        for k in 0..3 {
            lo[k] = lo[k].min(p[k]);
            hi[k] = hi[k].max(p[k]);
        }
    }
    let scale = if fit && hi[2] - lo[2] > 1e-3 { 180.0 / (hi[2] - lo[2]) } else { 1.0 };
    let lift = if floor { -lo[2] * scale } else { 0.0 };
    parts
        .iter()
        .map(|part| {
            let placed: Vec<[f32; 3]> = part.positions.iter().map(|p| [p[0] * scale, p[1] * scale, p[2] * scale + lift]).collect();
            let (mut a, mut b) = ([f32::MAX; 3], [f32::MIN; 3]);
            for p in &placed {
                for k in 0..3 {
                    a[k] = a[k].min(p[k]);
                    b[k] = b[k].max(p[k]);
                }
            }
            let centre = [0, 1, 2].map(|k| (a[k] + b[k]) / 2.0);
            // A flat part (a plane) keeps a sliver of thickness, so its unit box has no zero side.
            let size = [0, 1, 2].map(|k| (b[k] - a[k]).max(0.01));
            let unit: Vec<[f32; 3]> = placed.iter().map(|p| [0, 1, 2].map(|k| (p[k] - centre[k]) / size[k])).collect();
            Shape {
                model: Some(std::sync::Arc::new(Imported::new(unit, part.indices.clone(), part.uvs.clone()))),
                texture: part.texture.clone().map(|img| std::sync::Arc::new(Texture::new(img))),
                ..Shape::new(Kind::Imported, &part.name, centre, size, part.color)
            }
        })
        .collect()
}

fn yes() -> bool {
    true
}

fn one() -> f32 {
    1.0
}

fn segments() -> u32 {
    24
}

impl Shape {
    pub fn new(kind: Kind, name: &str, position: [f32; 3], size: [f32; 3], color: [u8; 3]) -> Shape {
        Shape { name: name.into(), kind, position, rotation: [0.0; 3], size, taper: 1.0, color, glow: false, mirror: false, segments: segments(), bone: None, bend: true, model: None, texture: None, round: 0.0 }
    }

    pub fn turned(mut self, rotation: [f32; 3]) -> Shape {
        self.rotation = rotation;
        self
    }

    pub fn tapered(mut self, taper: f32) -> Shape {
        self.taper = taper;
        self
    }

    fn mirrored(mut self) -> Shape {
        self.mirror = true;
        self
    }

    pub fn glowing(mut self) -> Shape {
        self.glow = true;
        self
    }
}

/// A saved project (`*.rmodel.json`).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Project {
    pub format: u32,
    pub name: String,
    #[serde(default = "outfit")]
    pub kind: String,
    /// Rigged to the game's player skeleton (each shape follows a bone).
    #[serde(default)]
    pub rig: bool,
    /// How far from each joint (cm) shapes blend into the next bone, so elbows and knees bend smoothly; 0 is rigid.
    #[serde(default = "smooth")]
    pub smooth: f32,
    pub shapes: Vec<Shape>,
}

pub fn smooth() -> f32 {
    8.0
}

fn outfit() -> String {
    "outfit".into()
}

// ---- Meshes ---------------------------------------------------------------------------------------------------------------------

/// Triangles with a normal per vertex.
#[derive(Clone, Debug, Default)]
pub struct Mesh {
    pub positions: Vec<[f32; 3]>,
    pub normals: Vec<[f32; 3]>,
    pub indices: Vec<u32>,
    /// Texture coordinates per vertex.
    pub uvs: Vec<[f32; 2]>,
    /// Vertices before this are the shape's own; after it, its mirror image's.
    pub split: usize,
}

fn sub(a: [f32; 3], b: [f32; 3]) -> [f32; 3] {
    [a[0] - b[0], a[1] - b[1], a[2] - b[2]]
}

fn cross(a: [f32; 3], b: [f32; 3]) -> [f32; 3] {
    [a[1] * b[2] - a[2] * b[1], a[2] * b[0] - a[0] * b[2], a[0] * b[1] - a[1] * b[0]]
}

fn dot(a: [f32; 3], b: [f32; 3]) -> f32 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}

fn normalize(a: [f32; 3]) -> [f32; 3] {
    let l = dot(a, a).sqrt();
    if l < 1e-12 { [0.0, 0.0, 1.0] } else { [a[0] / l, a[1] / l, a[2] / l] }
}

/// Taper: the width at each height goes from the bottom's to `taper` times it at the top.
fn apply_taper(p: &mut [[f32; 3]], taper: f32) {
    if (taper - 1.0).abs() > 1e-4 {
        for v in p {
            let f = 1.0 + (taper.max(0.0) - 1.0) * (v[2] + 0.5);
            v[0] *= f;
            v[1] *= f;
        }
    }
}

/// How many rows a cylinder's side and a box's faces are cut into along each way.
const LENGTH_ROWS: usize = 8;

/// The shape's outline in a unit box (-0.5 to 0.5 each way): positions, texture coordinates and triangles, wound outward. A
/// texture covers each flat face of a box or wedge once, wraps once round a sphere, cylinder, cone or ring, and lies flat on caps.
/// Rounds a box's or a cylinder's points in the unit box: each point moves to the shell `round` away from a smaller inner box
/// (or inner cylinder), so flat faces stay flat and edges and corners become curves; then points that now coincide (the faces'
/// shared edges) are joined, so the shading runs smoothly over them.
fn rounded(kind: Kind, round: f32, p: &mut Vec<[f32; 3]>, uv: &mut Vec<[f32; 2]>, t: &mut [u32]) {
    if !matches!(kind, Kind::Box | Kind::Cylinder | Kind::Wedge | Kind::Cone) {
        return;
    }
    // A wedge's and a cone's inner shape is thinner than a box's, so their rounding is held a little lower.
    let r = round.clamp(0.0, if matches!(kind, Kind::Wedge | Kind::Cone) { 0.3 } else { 0.5 });
    if r <= 1e-4 {
        return;
    }
    let inner = 0.5 - r;
    // The wedge's slope (from the bottom front edge to the top back edge) as a plane x + z <= 0, its normal (1, 0, 1)/sqrt 2; the
    // inner wedge is every face moved in by r.
    let slope = std::f32::consts::FRAC_1_SQRT_2;
    let inner_wedge = |v: [f32; 3]| {
        // The nearest point of the inner wedge, by projecting onto its faces in turn until it settles (Dykstra's method).
        let mut x = v;
        let mut fixes = [[0.0f32; 3]; 2];
        for _ in 0..24 {
            // The box part: back, sides, bottom (the front is cut by the slope).
            let y = [x[0] + fixes[0][0], x[1] + fixes[0][1], x[2] + fixes[0][2]];
            let b = [y[0].max(-inner), y[1].clamp(-inner, inner), y[2].clamp(-inner, inner)];
            fixes[0] = [y[0] - b[0], y[1] - b[1], y[2] - b[2]];
            // The slope moved in by r.
            let y = [b[0] + fixes[1][0], b[1] + fixes[1][1], b[2] + fixes[1][2]];
            let over = (y[0] + y[2]) * slope + r;
            let s = if over > 0.0 { [y[0] - over * slope, y[1], y[2] - over * slope] } else { y };
            fixes[1] = [y[0] - s[0], y[1] - s[1], y[2] - s[2]];
            x = s;
        }
        x
    };
    for v in p.iter_mut() {
        let core = match kind {
            Kind::Box => v.map(|c| c.clamp(-inner, inner)),
            Kind::Wedge => inner_wedge(*v),
            Kind::Cone => {
                // A thinner cone inside: its base raised by r and its sides moved in by r across the slope (the side falls 0.5 over
                // a height of 1, so straight across that is r times sqrt(1.25)), so the tip and the base's rim round off.
                let z = v[2].clamp(-inner, 0.5);
                let reach = (0.5 * (0.5 - z) - r * 1.25f32.sqrt()).max(0.0);
                let radial = (v[0] * v[0] + v[1] * v[1]).sqrt();
                let k = if radial > reach { reach / radial.max(1e-6) } else { 1.0 };
                [v[0] * k, v[1] * k, z]
            }
            _ => {
                let radial = (v[0] * v[0] + v[1] * v[1]).sqrt();
                let k = if radial > inner { inner / radial } else { 1.0 };
                [v[0] * k, v[1] * k, v[2].clamp(-inner, inner)]
            }
        };
        let d = [v[0] - core[0], v[1] - core[1], v[2] - core[2]];
        let len = (d[0] * d[0] + d[1] * d[1] + d[2] * d[2]).sqrt();
        if len > 1e-6 {
            *v = [core[0] + d[0] / len * r, core[1] + d[1] / len * r, core[2] + d[2] / len * r];
        }
    }
    // Join points that are now in the same place.
    let mut seen: std::collections::HashMap<[i64; 3], u32> = Default::default();
    let mut remap = Vec::with_capacity(p.len());
    let (mut np, mut nuv) = (Vec::new(), Vec::new());
    for (i, v) in p.iter().enumerate() {
        let key = v.map(|c| (c * 100_000.0).round() as i64);
        let k = *seen.entry(key).or_insert_with(|| {
            np.push(*v);
            nuv.push(uv[i]);
            np.len() as u32 - 1
        });
        remap.push(k);
    }
    for i in t.iter_mut() {
        *i = remap[*i as usize];
    }
    *p = np;
    *uv = nuv;
}

fn unit(kind: Kind, segments: u32, taper: f32, round: f32) -> (Vec<[f32; 3]>, Vec<[f32; 2]>, Vec<u32>) {
    let n = segments.clamp(6, 64) as usize;
    let mut p: Vec<[f32; 3]> = Vec::new();
    let mut uv: Vec<[f32; 2]> = Vec::new();
    let mut t: Vec<u32> = Vec::new();
    let tau = std::f32::consts::TAU;
    // A grid of (rows + 1) x (columns + 1) vertices, as quads.
    let grid = |t: &mut Vec<u32>, base: usize, rows: usize, cols: usize| {
        for r in 0..rows {
            for c in 0..cols {
                let a = (base + r * (cols + 1) + c) as u32;
                let b = a + 1;
                let d = a + cols as u32 + 1;
                let e = d + 1;
                t.extend_from_slice(&[a, b, e, a, e, d]);
            }
        }
    };
    // A flat face from its three or four corners, in order around it, cut into a grid of LENGTH_ROWS a side: a rigged shape
    // bends only where it has vertices, and a box of six bare quads cannot bend at a joint. Neighbouring faces cut their shared edge
    // at the same points, so nothing cracks open when it bends.
    let face = |p: &mut Vec<[f32; 3]>, uv: &mut Vec<[f32; 2]>, t: &mut Vec<u32>, corners: &[[f32; 3]]| {
        let k = LENGTH_ROWS;
        let mix = |a: [f32; 3], b: [f32; 3], f: f32| [a[0] + (b[0] - a[0]) * f, a[1] + (b[1] - a[1]) * f, a[2] + (b[2] - a[2]) * f];
        let base = p.len();
        match corners {
            [a, b, c, d] => {
                for r in 0..=k {
                    let f = r as f32 / k as f32;
                    let (left, right) = (mix(*a, *d, f), mix(*b, *c, f));
                    for col in 0..=k {
                        let g = col as f32 / k as f32;
                        p.push(mix(left, right, g));
                        // The corners run right to left as seen from outside, top to bottom: the picture reads upright.
                        uv.push([1.0 - g, f]);
                    }
                }
                grid(t, base, k, k);
            }
            [a, b, c] => {
                // Row r runs from a-to-c to b-to-c with k - r + 1 points.
                let mut rows = Vec::new();
                for r in 0..=k {
                    let f = r as f32 / k as f32;
                    let (left, right) = (mix(*a, *c, f), mix(*b, *c, f));
                    let start = p.len() as u32;
                    let count = k - r;
                    for col in 0..=count {
                        let g = if count == 0 { 0.0 } else { col as f32 / count as f32 };
                        p.push(if count == 0 { left } else { mix(left, right, g) });
                        uv.push([1.0 - g * (1.0 - f), f]);
                    }
                    rows.push(start);
                }
                for r in 0..k {
                    let (low, high) = (rows[r], rows[r + 1]);
                    let count = (k - r) as u32;
                    for col in 0..count {
                        t.extend_from_slice(&[low + col, low + col + 1, high + col]);
                        if col + 1 < count {
                            t.extend_from_slice(&[low + col + 1, high + col + 1, high + col]);
                        }
                    }
                }
            }
            _ => {}
        }
    };
    // A disc cap at height z with radius 0.5 (its own vertices, so its edge is sharp), the texture laid flat on it.
    let cap = |p: &mut Vec<[f32; 3]>, uv: &mut Vec<[f32; 2]>, t: &mut Vec<u32>, z: f32| {
        let base = p.len() as u32;
        p.push([0.0, 0.0, z]);
        uv.push([0.5, 0.5]);
        for i in 0..n {
            let a = i as f32 / n as f32 * tau;
            p.push([0.5 * a.cos(), 0.5 * a.sin(), z]);
            uv.push([0.5 + 0.5 * a.cos(), 0.5 - 0.5 * a.sin()]);
        }
        for i in 0..n as u32 {
            t.extend_from_slice(&[base, base + 1 + i, base + 1 + (i + 1) % n as u32]);
        }
    };
    match kind {
        Kind::Box => {
            let c = |x: f32, y: f32, z: f32| [x * 0.5, y * 0.5, z * 0.5];
            face(&mut p, &mut uv, &mut t, &[c(-1., -1., -1.), c(1., -1., -1.), c(1., 1., -1.), c(-1., 1., -1.)]);
            face(&mut p, &mut uv, &mut t, &[c(-1., -1., 1.), c(1., -1., 1.), c(1., 1., 1.), c(-1., 1., 1.)]);
            // The four sides upright: the texture's top at the shape's top.
            face(&mut p, &mut uv, &mut t, &[c(-1., -1., 1.), c(1., -1., 1.), c(1., -1., -1.), c(-1., -1., -1.)]);
            face(&mut p, &mut uv, &mut t, &[c(1., 1., 1.), c(-1., 1., 1.), c(-1., 1., -1.), c(1., 1., -1.)]);
            face(&mut p, &mut uv, &mut t, &[c(-1., 1., 1.), c(-1., -1., 1.), c(-1., -1., -1.), c(-1., 1., -1.)]);
            face(&mut p, &mut uv, &mut t, &[c(1., -1., 1.), c(1., 1., 1.), c(1., 1., -1.), c(1., -1., -1.)]);
        }
        Kind::Wedge => {
            // Full at the bottom, sloping up to the back edge: a blade's edge, a coat tail, a roof.
            let (a, b, c, d) = ([-0.5, -0.5, -0.5], [0.5, -0.5, -0.5], [0.5, 0.5, -0.5], [-0.5, 0.5, -0.5]);
            let (e, f) = ([-0.5, -0.5, 0.5], [-0.5, 0.5, 0.5]);
            face(&mut p, &mut uv, &mut t, &[a, b, c, d]);
            face(&mut p, &mut uv, &mut t, &[f, e, a, d]);
            face(&mut p, &mut uv, &mut t, &[e, f, c, b]);
            face(&mut p, &mut uv, &mut t, &[a, b, e]);
            face(&mut p, &mut uv, &mut t, &[d, c, f]);
        }
        Kind::Sphere => {
            let rows = (n / 2).max(3);
            for r in 0..=rows {
                let lat = r as f32 / rows as f32 * std::f32::consts::PI;
                for c in 0..=n {
                    let lon = c as f32 / n as f32 * tau;
                    p.push([0.5 * lat.sin() * lon.cos(), 0.5 * lat.sin() * lon.sin(), 0.5 * lat.cos()]);
                    // Round the way the eye goes from the front, left to right.
                    uv.push([1.0 - c as f32 / n as f32, r as f32 / rows as f32]);
                }
            }
            grid(&mut t, 0, rows, n);
        }
        Kind::Cylinder | Kind::Cone => {
            let top = if kind == Kind::Cone { 0.0 } else { 0.5 };
            // Rings along its length, so a rigged limb has a middle on its own bone and ends that bend.
            for row in 0..=LENGTH_ROWS {
                let f = row as f32 / LENGTH_ROWS as f32;
                let (z, r) = (-0.5 + f, 0.5 + (top - 0.5) * f);
                for c in 0..=n {
                    let a = c as f32 / n as f32 * tau;
                    p.push([r * a.cos(), r * a.sin(), z]);
                    uv.push([1.0 - c as f32 / n as f32, 1.0 - f]);
                }
            }
            grid(&mut t, 0, LENGTH_ROWS, n);
            cap(&mut p, &mut uv, &mut t, -0.5);
            if kind == Kind::Cylinder {
                cap(&mut p, &mut uv, &mut t, 0.5);
            }
        }
        Kind::Ring => {
            let (major, minor) = (0.35f32, 0.15f32);
            let tube = (n / 2).max(6);
            for r in 0..=n {
                let a = r as f32 / n as f32 * tau;
                for c in 0..=tube {
                    let b = c as f32 / tube as f32 * tau;
                    let w = major + minor * b.cos();
                    p.push([w * a.cos(), w * a.sin(), minor * b.sin() / 0.3]);
                    uv.push([1.0 - r as f32 / n as f32, c as f32 / tube as f32]);
                }
            }
            grid(&mut t, 0, n, tube);
        }
        // Its own triangles come with it (`mesh`).
        Kind::Imported => {}
    }
    rounded(kind, round, &mut p, &mut uv, &mut t);
    apply_taper(&mut p, taper);
    // Wind every triangle outward: away from the middle (a ring: away from its tube's centre line).
    let inside = |v: [f32; 3]| match kind {
        Kind::Ring => {
            let l = (v[0] * v[0] + v[1] * v[1]).sqrt().max(1e-6);
            [v[0] / l * 0.35, v[1] / l * 0.35, 0.0]
        }
        // A wedge's slope runs through the box's middle; its own middle is the triangle's centroid.
        Kind::Wedge => [-1.0 / 6.0, 0.0, -1.0 / 6.0],
        _ => [0.0, 0.0, 0.0],
    };
    for tri in t.chunks_exact_mut(3) {
        let (a, b, c) = (p[tri[0] as usize], p[tri[1] as usize], p[tri[2] as usize]);
        let middle = [(a[0] + b[0] + c[0]) / 3.0, (a[1] + b[1] + c[1]) / 3.0, (a[2] + b[2] + c[2]) / 3.0];
        if dot(cross(sub(b, a), sub(c, a)), sub(middle, inside(middle))) < 0.0 {
            tri.swap(1, 2);
        }
    }
    (p, uv, t)
}

/// The rotation matrix for (roll, pitch, yaw) in degrees: rows, applied as `m * v`.
fn rotation(r: [f32; 3]) -> [[f32; 3]; 3] {
    let (sx, cx) = r[0].to_radians().sin_cos();
    let (sy, cy) = r[1].to_radians().sin_cos();
    let (sz, cz) = r[2].to_radians().sin_cos();
    // Rz * Ry * Rx.
    [
        [cz * cy, cz * sy * sx - sz * cx, cz * sy * cx + sz * sx],
        [sz * cy, sz * sy * sx + cz * cx, sz * sy * cx - cz * sx],
        [-sy, cy * sx, cy * cx],
    ]
}

/// Smooth normals: each vertex's triangles' normals, weighted by their area.
fn normals_of(positions: &[[f32; 3]], indices: &[u32]) -> Vec<[f32; 3]> {
    let mut out = vec![[0.0f32; 3]; positions.len()];
    for tri in indices.chunks_exact(3) {
        let (a, b, c) = (positions[tri[0] as usize], positions[tri[1] as usize], positions[tri[2] as usize]);
        let n = cross(sub(b, a), sub(c, a));
        for &i in tri {
            let o = &mut out[i as usize];
            o[0] += n[0];
            o[1] += n[1];
            o[2] += n[2];
        }
    }
    out.into_iter().map(normalize).collect()
}

/// The shape in the world, with its mirror image when it has one.
pub fn mesh(shape: &Shape) -> Mesh {
    let (unit_p, unit_uv, unit_t) = match (shape.kind, &shape.model) {
        (Kind::Imported, Some(model)) => {
            let mut p = model.positions.clone();
            apply_taper(&mut p, shape.taper);
            let mut uv = model.uvs.clone();
            uv.resize(p.len(), [0.0, 0.0]);
            (p, uv, model.indices.clone())
        }
        (Kind::Imported, None) => (Vec::new(), Vec::new(), Vec::new()),
        _ => unit(shape.kind, shape.segments, shape.taper, shape.round),
    };
    let m = rotation(shape.rotation);
    let s = shape.size;
    let place = |v: [f32; 3]| {
        let v = [v[0] * s[0], v[1] * s[1], v[2] * s[2]];
        [
            m[0][0] * v[0] + m[0][1] * v[1] + m[0][2] * v[2] + shape.position[0],
            m[1][0] * v[0] + m[1][1] * v[1] + m[1][2] * v[2] + shape.position[1],
            m[2][0] * v[0] + m[2][1] * v[1] + m[2][2] * v[2] + shape.position[2],
        ]
    };
    // A negative size turns the shape inside out; wind it back.
    let flip = s[0] * s[1] * s[2] < 0.0;
    let mut out = Mesh::default();
    for mirror in [false, true] {
        if mirror && !shape.mirror {
            continue;
        }
        let base = out.positions.len() as u32;
        out.split = if mirror { out.split } else { unit_p.len() };
        out.positions.extend(unit_p.iter().map(|&v| {
            let w = place(v);
            if mirror { [w[0], -w[1], w[2]] } else { w }
        }));
        out.uvs.extend_from_slice(&unit_uv);
        for tri in unit_t.chunks_exact(3) {
            let (a, mut b, mut c) = (tri[0] + base, tri[1] + base, tri[2] + base);
            if flip != mirror {
                std::mem::swap(&mut b, &mut c);
            }
            out.indices.extend_from_slice(&[a, b, c]);
        }
    }
    out.normals = normals_of(&out.positions, &out.indices);
    out
}

// ---- Presets --------------------------------------------------------------------------------------------------------------------

const SKIN: [u8; 3] = [214, 170, 140];

/// A plain player-sized body (about 180 cm), facing forward (+X). Also the see-through guide.
pub fn body() -> Vec<Shape> {
    vec![
        Shape::new(Kind::Sphere, "Head", [0.0, 0.0, 164.0], [23.0, 21.0, 27.0], SKIN),
        Shape::new(Kind::Cylinder, "Neck", [0.0, 0.0, 148.0], [11.0, 11.0, 10.0], SKIN),
        Shape { round: 0.3, ..Shape::new(Kind::Box, "Chest", [0.0, 0.0, 126.0], [24.0, 36.0, 36.0], [70, 110, 170]).tapered(1.15) },
        Shape { round: 0.3, ..Shape::new(Kind::Box, "Hips", [0.0, 0.0, 99.0], [22.0, 33.0, 20.0], [60, 60, 70]) },
        Shape::new(Kind::Cylinder, "Upper arm", [0.0, 25.0, 126.0], [10.0, 10.0, 30.0], [70, 110, 170]).turned([-12.0, 0.0, 0.0]).tapered(0.9).mirrored(),
        Shape::new(Kind::Cylinder, "Forearm", [0.0, 29.0, 99.0], [9.0, 9.0, 28.0], SKIN).turned([-8.0, 0.0, 0.0]).tapered(1.2).mirrored(),
        Shape::new(Kind::Sphere, "Hand", [0.0, 31.0, 80.0], [8.0, 6.0, 11.0], SKIN).mirrored(),
        Shape::new(Kind::Cylinder, "Thigh", [0.0, 9.5, 72.0], [15.0, 15.0, 36.0], [60, 60, 70]).tapered(1.2).mirrored(),
        Shape::new(Kind::Cylinder, "Shin", [0.0, 9.5, 34.0], [11.0, 11.0, 38.0], [60, 60, 70]).tapered(1.25).mirrored(),
        Shape { round: 0.3, ..Shape::new(Kind::Box, "Foot", [5.0, 9.5, 5.0], [26.0, 11.0, 10.0], [40, 34, 30]).mirrored() },
    ]
}

/// The plain body: on the game's skeleton once it is read (its A-pose), else the hand-made one.
pub(crate) fn base_body(skeleton: Option<&crate::rig::Skeleton>) -> Vec<Shape> {
    skeleton.map(crate::rig::fitted_body).unwrap_or_else(body)
}

/// An armoured knight: the body with a helmet, plume, pauldrons, breastplate, cape and a sword in the left hand.
pub(crate) fn knight(skeleton: Option<&crate::rig::Skeleton>) -> Vec<Shape> {
    let steel = [176, 182, 192];
    let red = [160, 28, 36];
    let mut shapes = base_body(skeleton);
    let at = |shapes: &[Shape], name: &str, fallback: [f32; 3]| shapes.iter().find(|s| s.name == name).map_or(fallback, |s| s.position);
    let head = at(&shapes, "Head", [0.0, 0.0, 164.0]);
    let chest = shapes.iter().find(|s| s.name == "Chest").cloned();
    let hips = at(&shapes, "Hips", [0.0, 0.0, 99.0]);
    let hand = at(&shapes, "Hand", [0.0, 31.0, 80.0]);
    let hand = [hand[0], -hand[1], hand[2]];
    let shoulder = skeleton.and_then(|s| s.at("upperarm_r")).map_or([0.0, 21.0, 141.0], |p| [p[0], p[1] + 4.0, p[2] + 7.0]);
    for s in &mut shapes {
        if s.name != "Head" && s.name != "Neck" && s.name != "Hand" {
            s.color = [70, 74, 84];
        }
    }
    let mut breastplate = Shape::new(Kind::Box, "Breastplate", [3.0, 0.0, 126.0], [22.0, 34.0, 34.0], steel).tapered(1.12);
    if let Some(c) = &chest {
        breastplate = Shape { name: "Breastplate".into(), color: steel, position: [c.position[0] + 1.5, c.position[1], c.position[2]], size: [c.size[0] + 2.0, c.size[1] + 2.0, c.size[2]], ..c.clone() };
    }
    let on_hand = |s: Shape| Shape { bone: skeleton.map(|_| "hand_l".to_string()), bend: false, ..s };
    shapes.extend([
        Shape::new(Kind::Cylinder, "Helmet", [head[0], head[1], head[2] + 2.0], [27.0, 25.0, 32.0], steel).tapered(0.85),
        Shape::new(Kind::Box, "Visor slit", [head[0] + 13.2, head[1], head[2] + 3.0], [1.5, 18.0, 2.5], [10, 10, 14]),
        Shape::new(Kind::Cone, "Plume", [head[0] - 4.0, head[1], head[2] + 24.0], [8.0, 6.0, 22.0], red).turned([0.0, -25.0, 0.0]),
        Shape::new(Kind::Sphere, "Pauldron", shoulder, [20.0, 18.0, 13.0], steel).mirrored(),
        breastplate,
        Shape::new(Kind::Wedge, "Cape", [-15.0, 0.0, hips[2] + 5.0], [4.0, 40.0, 80.0], red).turned([0.0, 6.0, 0.0]).tapered(0.8),
        Shape::new(Kind::Box, "Belt", [hips[0], hips[1], hips[2] + 9.0], [24.0, 35.0, 5.0], [60, 40, 24]),
        on_hand(Shape::new(Kind::Box, "Sword blade", [hand[0] + 2.0, hand[1], hand[2] + 43.0], [1.5, 5.0, 70.0], [214, 222, 232]).tapered(0.4)),
        on_hand(Shape::new(Kind::Box, "Sword guard", [hand[0] + 2.0, hand[1], hand[2] + 7.0], [3.0, 18.0, 3.0], [200, 160, 60])),
        on_hand(Shape::new(Kind::Cylinder, "Sword grip", [hand[0] + 2.0, hand[1], hand[2]], [3.0, 3.0, 12.0], [60, 40, 24])),
    ]);
    shapes
}

/// Nightglass Ronin, an original Retrora outfit: a charcoal coat with split tails and glowing teal trim, a wide travel hat, a teal
/// scarf, one armoured shoulder, and a katana sheathed at the left hip with a glowing teal edge.
/// Cold Block, an original Retrora streetwear outfit: a black puffer jacket over a grey hoodie, dark cargo pants with side
/// pockets, chunky white sneakers, a knit beanie and a chain.
/// A small pixel-art picture from rows of palette letters (a space or `.` is see-through).
fn pixels(rows: &[&str], palette: &[(char, [u8; 3])]) -> Texture {
    let (h, w) = (rows.len(), rows.iter().map(|r| r.chars().count()).max().unwrap_or(0));
    let mut rgba = Vec::with_capacity(w * h * 4);
    for (y, row) in rows.iter().enumerate() {
        let row: Vec<char> = row.chars().collect();
        for x in 0..w {
            let c = row.get(x).copied().unwrap_or('.');
            match palette.iter().find(|p| p.0 == c) {
                Some((_, rgb)) => {
                    // A little grain per pixel, as hand-painted pixel art has.
                    let grain = ((x * 7 + y * 13) % 5) as i32 - 2;
                    rgba.extend(rgb.iter().map(|&v| (v as i32 + grain * 4).clamp(0, 255) as u8));
                    rgba.push(255);
                }
                None => rgba.extend_from_slice(&[0, 0, 0, 0]),
            }
        }
    }
    Texture::new(Image { w, h, rgba })
}

/// Pixel Pal, an original blocky pixel-art outfit (the look of block-building games, its own colours and face): a cube head
/// with a pixel face and copper hair, a mustard shirt with a stripe, plum trousers and brown boots. Every part is a box that
/// stays rigid on its bone, so it moves stiffly, block by block.
pub fn pixel_pal(skeleton: Option<&crate::rig::Skeleton>) -> Vec<Shape> {
    const SKIN: [u8; 3] = [232, 186, 150];
    const HAIR: [u8; 3] = [176, 84, 40];
    const SHIRT: [u8; 3] = [214, 170, 50];
    const PANTS: [u8; 3] = [96, 60, 120];
    const BOOTS: [u8; 3] = [92, 60, 38];
    let face = std::sync::Arc::new(pixels(
        &["HHHHHHHH", "HHHHHHHH", "HSSSSSSH", "SWGSSGWS", "SSSSSSSS", "SSSNNSSS", "SSMMMMSS", "SSSSSSSS"],
        &[('H', HAIR), ('S', SKIN), ('W', [250, 250, 250]), ('G', [60, 160, 80]), ('N', [206, 150, 116]), ('M', [150, 70, 60])],
    ));
    let hair = std::sync::Arc::new(pixels(&["HHHHHHHH", "HhHHHhHH", "HHHhHHHH", "HHHHHHhH", "HhHHHHHH", "HHHHhHHH", "HHhHHHHH", "HHHHHHHH"], &[('H', HAIR), ('h', [150, 66, 30])]));
    let shirt = std::sync::Arc::new(pixels(&["YYYYYYYY", "YYYYYYYY", "WWWWWWWW", "YYYYYYYY", "YyYYYYyY", "YYYYYYYY", "YYYyYYYY", "YYYYYYYY"], &[('Y', SHIRT), ('y', [190, 148, 40]), ('W', [244, 238, 220])]));
    let sleeve = std::sync::Arc::new(pixels(&["YYYY", "YyYY", "YYYY", "YYyY", "SSSS", "SSSS", "SSSS", "SSSS"], &[('Y', SHIRT), ('y', [190, 148, 40]), ('S', SKIN)]));
    let pants = std::sync::Arc::new(pixels(&["PPPP", "PpPP", "PPPP", "PPpP", "PPPP", "pPPP", "PPPP", "PPPP"], &[('P', PANTS), ('p', [80, 48, 102])]));
    let boots = std::sync::Arc::new(pixels(&["BBBB", "BbBB", "BBBB", "bBBb"], &[('B', BOOTS), ('b', [70, 44, 28])]));
    // Where the skeleton puts things (Model Maker space), else the plain body's places.
    let at = |name: &str, fallback: [f32; 3]| skeleton.and_then(|s| s.at(name)).unwrap_or(fallback);
    let head = at("head", [0.0, 0.0, 152.0]);
    let neck = at("neck_01", [0.0, 0.0, 140.0]);
    let pelvis = at("pelvis", [0.0, 0.0, 88.0]);
    let (shoulder, elbow, wrist) = (at("upperarm_r", [0.0, 14.0, 128.0]), at("lowerarm_r", [0.0, 27.0, 104.0]), at("hand_r", [6.0, 40.0, 83.0]));
    let (hip, knee, ankle) = (at("thigh_r", [0.0, 9.0, 85.0]), at("calf_r", [0.0, 7.0, 46.0]), at("foot_r", [-3.0, 7.0, 11.0]));
    let on = |s: Shape, bone: &str| Shape { bone: skeleton.map(|_| bone.to_string()), bend: false, ..s };
    let textured = |s: Shape, t: &std::sync::Arc<Texture>| Shape { texture: Some(t.clone()), color: [255, 255, 255], ..s };
    // A block from one joint to the next: square across, as long as the gap plus a little overlap.
    let limb = |name: &str, a: [f32; 3], b: [f32; 3], side: f32| {
        let d = [b[0] - a[0], b[1] - a[1], b[2] - a[2]];
        let len = (d[0] * d[0] + d[1] * d[1] + d[2] * d[2]).sqrt().max(1.0);
        let pitch = (d[2] / len).clamp(-1.0, 1.0).acos().to_degrees();
        let yaw = d[1].atan2(d[0]).to_degrees();
        Shape::new(Kind::Box, name, [(a[0] + b[0]) / 2.0, (a[1] + b[1]) / 2.0, (a[2] + b[2]) / 2.0], [side, side, len + 4.0], [255, 255, 255]).turned([0.0, pitch, yaw])
    };
    let torso_mid = [(neck[0] + pelvis[0]) / 2.0, 0.0, (neck[2] + pelvis[2]) / 2.0 + 2.0];
    let torso_h = neck[2] - pelvis[2] + 6.0;
    let cube = 28.0;
    let hc = [head[0] + 1.0, head[1], head[2] + 11.0];
    vec![
        on(textured(Shape::new(Kind::Box, "Head", hc, [cube, cube, cube], [255, 255, 255]), &hair), "head"),
        // The face is a thin plate on the head's front, so the pixel face shows only there.
        on(textured(Shape::new(Kind::Box, "Face", [hc[0] + cube / 2.0 + 0.4, hc[1], hc[2]], [0.8, cube, cube], [255, 255, 255]), &face), "head"),
        on(textured(Shape::new(Kind::Box, "Body", torso_mid, [16.0, 30.0, torso_h], [255, 255, 255]), &shirt), "spine_03"),
        on(textured(limb("Upper arm", shoulder, elbow, 11.0), &sleeve), "upperarm_r").mirrored(),
        on(Shape { color: SKIN, ..limb("Forearm", elbow, wrist, 10.0) }, "lowerarm_r").mirrored(),
        on(Shape { color: SKIN, ..Shape::new(Kind::Box, "Hand", wrist, [10.0, 10.0, 10.0], SKIN) }, "hand_r").mirrored(),
        on(textured(Shape::new(Kind::Box, "Hips", [pelvis[0], 0.0, pelvis[2] - 2.0], [16.0, 30.0, 12.0], [255, 255, 255]), &pants), "pelvis"),
        on(textured(limb("Thigh", hip, knee, 14.0), &pants), "thigh_r").mirrored(),
        on(textured(limb("Shin", knee, ankle, 13.0), &pants), "calf_r").mirrored(),
        on(textured(Shape::new(Kind::Box, "Boot", [ankle[0] + 4.0, ankle[1], ankle[2] - 4.0], [24.0, 14.0, 12.0], [255, 255, 255]), &boots), "foot_r").mirrored(),
    ]
}

/// Starfall Pilot, an original Retrora outfit: long silver-blue hair with bangs and side locks, a white flight suit with teal panels
/// and a collar, a headset with earpieces and a glowing visor bar, teal gloves and armoured slate boots. Built from rounded shapes.
pub fn star_pilot(skeleton: Option<&crate::rig::Skeleton>) -> Vec<Shape> {
    const SUIT: [u8; 3] = [236, 238, 244];
    const TEAL: [u8; 3] = [36, 168, 182];
    const DEEP: [u8; 3] = [24, 92, 112];
    const HAIR: [u8; 3] = [178, 200, 226];
    const SLATE: [u8; 3] = [64, 72, 88];
    const GLOW: [u8; 3] = [90, 240, 230];
    let mut shapes = base_body(skeleton);
    let at = |shapes: &[Shape], name: &str, fallback: [f32; 3]| shapes.iter().find(|s| s.name == name).map_or(fallback, |s| s.position);
    let head = at(&shapes, "Head", [0.0, 0.0, 164.0]);
    let hips = at(&shapes, "Hips", [0.0, 0.0, 99.0]);
    let chest = shapes.iter().find(|s| s.name == "Chest").cloned();
    for s in &mut shapes {
        s.color = match s.name.as_str() {
            "Head" | "Neck" => s.color,
            "Hand" => TEAL,
            "Foot" => SLATE,
            "Hips" | "Shin" => DEEP,
            _ => SUIT,
        };
    }
    let soft = |s: Shape, r: f32| Shape { round: r, ..s };
    let stiff = |s: Shape, bone: &str| Shape { bone: skeleton.map(|_| bone.to_string()), bend: false, ..s };
    // Teal panels down the suit's front, on the chest's own box so they bend with it.
    let mut panels = Vec::new();
    if let Some(c) = &chest {
        for (y, w) in [(0.0, 5.0), (11.0, 3.0), (-11.0, 3.0)] {
            panels.push(Shape { name: "Suit panel".into(), color: TEAL, position: [c.position[0] + c.size[0] / 2.0 + 0.3, c.position[1] + y, c.position[2]], size: [1.2, w, c.size[2] * 0.85], round: 0.4, ..c.clone() });
        }
    }
    shapes.extend(panels);
    shapes.extend([
        Shape::new(Kind::Ring, "Collar", [head[0] - 1.0, head[1], head[2] - 16.0], [22.0, 22.0, 8.0], TEAL),
        Shape { round: 0.35, ..Shape::new(Kind::Box, "Belt", [hips[0], hips[1], hips[2] + 9.0], [24.0, 35.0, 5.0], TEAL) },
        // Hair: a long fall down the back, a fringe of bangs, a lock either side of the face, all held to the head.
        stiff(soft(Shape::new(Kind::Box, "Hair back", [head[0] - 9.0, head[1], head[2] - 12.0], [12.0, 26.0, 52.0], HAIR).tapered(0.9), 0.45), "head"),
        stiff(Shape::new(Kind::Sphere, "Hair crown", [head[0] - 1.0, head[1], head[2] + 3.0], [26.0, 25.0, 25.0], HAIR), "head"),
        stiff(soft(Shape::new(Kind::Wedge, "Bangs", [head[0] + 9.0, head[1], head[2] + 8.0], [8.0, 22.0, 9.0], HAIR).turned([0.0, 0.0, 180.0]), 0.25), "head"),
        stiff(soft(Shape::new(Kind::Cylinder, "Side lock", [head[0] + 6.0, head[1] + 11.0, head[2] - 8.0], [5.0, 5.0, 26.0], HAIR).tapered(0.6), 0.3), "head").mirrored(),
        // The headset: an earpiece each side and a glowing bar across the brow.
        stiff(Shape::new(Kind::Cylinder, "Earpiece", [head[0], head[1] + 12.5, head[2] + 2.0], [8.0, 8.0, 3.0], SLATE).turned([90.0, 0.0, 0.0]), "head").mirrored(),
        stiff(Shape::new(Kind::Ring, "Earpiece light", [head[0], head[1] + 14.2, head[2] + 2.0], [6.0, 6.0, 1.0], GLOW).turned([90.0, 0.0, 0.0]).glowing(), "head").mirrored(),
        stiff(soft(Shape::new(Kind::Box, "Visor bar", [head[0] + 10.0, head[1], head[2] + 6.5], [2.0, 22.0, 2.4], GLOW).glowing(), 0.4), "head"),
    ]);
    // Armoured boots over the lower legs, rounded, and a cuff on each glove.
    if let Some(shin) = shapes.iter().find(|s| s.name == "Shin").cloned() {
        shapes.push(Shape { name: "Boot".into(), color: SLATE, position: [shin.position[0], shin.position[1], shin.position[2] - shin.size[2] * 0.2], size: [shin.size[0] + 3.0, shin.size[1] + 3.0, shin.size[2] * 0.6], round: 0.3, ..shin });
    }
    if let Some(arm) = shapes.iter().find(|s| s.name == "Forearm").cloned() {
        shapes.push(Shape { name: "Glove cuff".into(), color: TEAL, size: [arm.size[0] + 2.0, arm.size[1] + 2.0, arm.size[2] * 0.35], round: 0.3, ..arm });
    }
    shapes
}

pub fn cold_block(skeleton: Option<&crate::rig::Skeleton>) -> Vec<Shape> {
    const PUFFER: [u8; 3] = [28, 28, 32];
    const HOODIE: [u8; 3] = [120, 122, 128];
    const CARGO: [u8; 3] = [44, 46, 40];
    const SNEAKER: [u8; 3] = [236, 236, 232];
    const BEANIE: [u8; 3] = [30, 30, 34];
    const GOLD: [u8; 3] = [212, 172, 70];
    let mut shapes = base_body(skeleton);
    let at = |shapes: &[Shape], name: &str, fallback: [f32; 3]| shapes.iter().find(|s| s.name == name).map_or(fallback, |s| s.position);
    let head = at(&shapes, "Head", [0.0, 0.0, 164.0]);
    let chest = shapes.iter().find(|s| s.name == "Chest").cloned();
    let hips = at(&shapes, "Hips", [0.0, 0.0, 99.0]);
    let thigh = at(&shapes, "Thigh", [0.0, 9.5, 72.0]);
    for s in &mut shapes {
        s.color = match s.name.as_str() {
            "Head" | "Neck" | "Hand" => s.color,
            "Foot" => SNEAKER,
            "Thigh" | "Shin" | "Hips" => CARGO,
            "Upper arm" | "Forearm" => PUFFER,
            _ => HOODIE,
        };
    }
    // The puffer: the chest's box made big and soft-looking with stacked bands, sleeves puffed out.
    let mut puffer = Shape::new(Kind::Box, "Puffer", [1.0, 0.0, 124.0], [30.0, 42.0, 40.0], PUFFER).tapered(1.05);
    if let Some(c) = &chest {
        puffer = Shape { name: "Puffer".into(), color: PUFFER, size: [c.size[0] + 7.0, c.size[1] + 8.0, c.size[2] + 6.0], ..c.clone() };
    }
    let bands: Vec<Shape> = (0..3)
        .map(|k| {
            let mut b = puffer.clone();
            b.name = "Puffer band".into();
            b.position[2] += -12.0 + k as f32 * 12.0;
            b.size = [puffer.size[0] + 2.0, puffer.size[1] + 2.0, 3.0];
            b.color = [18, 18, 22];
            b.taper = 1.0;
            b
        })
        .collect();
    let stiff = |s: Shape, bone: &str| Shape { bone: skeleton.map(|_| bone.to_string()), bend: false, ..s };
    shapes.push(puffer);
    shapes.extend(bands);
    shapes.extend([
        // The hood hangs down the back over the collar.
        Shape::new(Kind::Sphere, "Hood", [head[0] - 12.0, head[1], head[2] - 20.0], [16.0, 26.0, 14.0], HOODIE),
        Shape::new(Kind::Ring, "Collar", [head[0] - 1.0, head[1], head[2] - 16.0], [24.0, 24.0, 7.0], PUFFER),
        Shape::new(Kind::Cylinder, "Drawstring", [head[0] + 9.0, head[1] + 4.0, head[2] - 26.0], [1.0, 1.0, 12.0], SNEAKER).mirrored(),
        // A gold chain over the jacket.
        stiff(Shape::new(Kind::Ring, "Chain", [head[0] + 6.0, head[1], head[2] - 24.0], [22.0, 24.0, 2.0], GOLD).turned([0.0, -55.0, 0.0]), "spine_05"),
        stiff(Shape::new(Kind::Sphere, "Pendant", [head[0] + 15.0, head[1], head[2] - 34.0], [3.0, 6.0, 6.0], GOLD), "spine_05"),
        // A knit beanie with a folded cuff.
        stiff(Shape::new(Kind::Sphere, "Beanie", [head[0], head[1], head[2] + 5.0], [25.0, 23.0, 22.0], BEANIE), "head"),
        stiff(Shape::new(Kind::Ring, "Beanie cuff", [head[0], head[1], head[2] + 1.0], [26.0, 24.0, 6.0], BEANIE), "head"),
        // Cargo pockets on each thigh.
        Shape::new(Kind::Box, "Cargo pocket", [thigh[0] + 1.0, thigh[1] + 8.0, thigh[2] - 4.0], [11.0, 3.0, 13.0], [38, 40, 34]).mirrored(),
        Shape::new(Kind::Box, "Belt", [hips[0], hips[1], hips[2] + 9.0], [24.0, 35.0, 4.0], [20, 20, 22]),
    ]);
    // Chunky sneakers: a thick white sole and a dark heel tab on each foot.
    if let Some(foot) = shapes.iter().find(|s| s.name == "Foot").cloned() {
        shapes.push(Shape { name: "Sole".into(), color: [250, 250, 248], position: [foot.position[0], foot.position[1], foot.position[2] - foot.size[2] * 0.45], size: [foot.size[0] + 3.0, foot.size[1] + 2.0, 4.0], ..foot.clone() });
        shapes.push(Shape { name: "Heel tab".into(), color: [30, 30, 34], position: [foot.position[0] - foot.size[0] * 0.48, foot.position[1], foot.position[2] + 2.0], size: [2.0, foot.size[1] * 0.6, 6.0], ..foot });
    }
    shapes
}

pub fn ronin(skeleton: Option<&crate::rig::Skeleton>) -> Vec<Shape> {
    const COAT: [u8; 3] = [50, 54, 68];
    const DARK: [u8; 3] = [24, 25, 30];
    const TEAL: [u8; 3] = [40, 220, 200];
    const DEEP_TEAL: [u8; 3] = [18, 104, 104];
    const HAT: [u8; 3] = [66, 58, 46];
    const STEEL: [u8; 3] = [120, 128, 140];
    let mut shapes = base_body(skeleton);
    let at = |shapes: &[Shape], name: &str, fallback: [f32; 3]| shapes.iter().find(|s| s.name == name).map_or(fallback, |s| s.position);
    let head = at(&shapes, "Head", [0.0, 0.0, 164.0]);
    let chest = shapes.iter().find(|s| s.name == "Chest").cloned();
    let hips = at(&shapes, "Hips", [0.0, 0.0, 99.0]);
    let shoulder = skeleton.and_then(|s| s.at("upperarm_r")).map_or([0.0, 21.0, 141.0], |p| [p[0], p[1] + 4.0, p[2] + 7.0]);
    let thigh = shapes.iter().find(|s| s.name == "Thigh").map_or([0.0, 9.5, 72.0], |s| s.position);
    // The sheath at the left hip, and points along it (its axis points forward and up at 50 degrees).
    let sheath = [hips[0] - 6.0, -hips[1] - 19.0, hips[2] - 4.0];
    let (sp, cp) = 50f32.to_radians().sin_cos();
    let along = |d: f32| [sheath[0] + sp * d, sheath[1], sheath[2] + cp * d];
    for s in &mut shapes {
        s.color = match s.name.as_str() {
            "Head" | "Neck" => s.color,
            "Hand" => DARK,
            "Foot" => [20, 20, 24],
            "Thigh" | "Shin" | "Hips" => [30, 31, 38],
            _ => COAT,
        };
    }
    // The coat over the chest: the chest's own box, a little bigger, so it bends as the chest does.
    let mut coat = Shape::new(Kind::Box, "Coat", [1.0, 0.0, 126.0], [26.0, 38.0, 36.0], COAT).tapered(1.1);
    if let Some(c) = &chest {
        coat = Shape { name: "Coat".into(), color: COAT, size: [c.size[0] + 3.0, c.size[1] + 3.0, c.size[2] + 2.0], ..c.clone() };
    }
    let trim_y = coat.size[1] / 2.0 * 0.45;
    let stiff = |s: Shape, bone: &str| Shape { bone: skeleton.map(|_| bone.to_string()), bend: false, ..s };
    shapes.extend([
        coat,
        // Split tails hang behind each leg from the hips to the knees, and swing with them.
        Shape { bone: skeleton.map(|_| "thigh_r".to_string()), ..Shape::new(Kind::Wedge, "Coat tail", [thigh[0] - 9.0, thigh[1] + 1.0, hips[2] - 24.0], [5.0, 18.0, 52.0], COAT).turned([0.0, 8.0, 180.0]).tapered(1.25).mirrored() },
        stiff(Shape::new(Kind::Box, "Coat trim", [head[0] + 13.0, trim_y, hips[2] + 26.0], [1.2, 2.0, 44.0], TEAL).glowing().mirrored(), "spine_03"),
        Shape::new(Kind::Box, "Belt", [hips[0], hips[1], hips[2] + 9.0], [25.0, 35.0, 6.0], DARK),
        Shape::new(Kind::Box, "Belt clasp", [hips[0] + 12.8, hips[1], hips[2] + 9.0], [1.0, 6.0, 4.0], TEAL).glowing(),
        Shape::new(Kind::Ring, "Scarf", [head[0] - 1.0, head[1], head[2] - 15.0], [22.0, 22.0, 9.0], DEEP_TEAL),
        Shape::new(Kind::Wedge, "Scarf tail", [head[0] - 12.0, head[1] - 6.0, head[2] - 30.0], [3.0, 9.0, 30.0], DEEP_TEAL).turned([4.0, 10.0, 180.0]),
        Shape::new(Kind::Sphere, "Shoulder guard", shoulder, [20.0, 19.0, 11.0], STEEL),
        Shape::new(Kind::Box, "Guard edge", [shoulder[0], shoulder[1] + 2.0, shoulder[2] - 3.0], [21.0, 15.0, 1.5], TEAL).glowing(),
        // The hat sits on the head and stays stiff.
        stiff(Shape::new(Kind::Cone, "Travel hat", [head[0], head[1], head[2] + 13.0], [64.0, 64.0, 16.0], HAT).tapered(0.9), "head"),
        stiff(Shape::new(Kind::Ring, "Hat band", [head[0], head[1], head[2] + 8.5], [28.0, 28.0, 4.0], TEAL).glowing(), "head"),
        // The katana, sheathed at the left hip with its hilt forward and up, a glowing teal edge along the scabbard. Worn, not held:
        // the game's poses turn the hand, and a blade held up out of it ends inside the coat.
        stiff(Shape::new(Kind::Box, "Sheath", sheath, [4.0, 3.0, 62.0], DARK).turned([0.0, 50.0, 0.0]), "pelvis"),
        stiff(Shape::new(Kind::Box, "Sheath glow", [sheath[0], sheath[1] - 1.8, sheath[2]], [1.0, 0.6, 58.0], TEAL).turned([0.0, 50.0, 0.0]).glowing(), "pelvis"),
        stiff(Shape::new(Kind::Ring, "Hilt guard", along(31.0), [9.0, 9.0, 2.5], STEEL).turned([0.0, 50.0, 0.0]), "pelvis"),
        stiff(Shape::new(Kind::Cylinder, "Hilt", along(39.0), [3.2, 3.2, 15.0], DARK).turned([0.0, 50.0, 0.0]), "pelvis"),
        stiff(Shape::new(Kind::Sphere, "Hilt cap", along(47.0), [3.8, 3.8, 3.0], TEAL).turned([0.0, 50.0, 0.0]).glowing(), "pelvis"),
    ]);
    shapes
}

/// A pickaxe, made as the game holds one: the hand's grip at the origin, the handle up along Z, the head pointing forward (+X)
/// (the game's own pickaxes run their handle along Z and point their head the same way). An original design: a crystal pick.
pub(crate) fn pickaxe() -> Vec<Shape> {
    vec![
        Shape::new(Kind::Cylinder, "Handle", [0.0, 0.0, -4.0], [4.0, 4.0, 92.0], [96, 64, 40]),
        Shape::new(Kind::Cylinder, "Grip", [0.0, 0.0, 0.0], [5.2, 5.2, 22.0], [30, 30, 36]),
        Shape::new(Kind::Sphere, "Pommel", [0.0, 0.0, -51.0], [7.0, 7.0, 7.0], [170, 176, 186]),
        Shape::new(Kind::Box, "Collar", [0.0, 0.0, 40.0], [12.0, 8.0, 10.0], [120, 126, 138]),
        Shape::new(Kind::Cone, "Head", [16.0, 0.0, 40.0], [9.0, 7.0, 30.0], [170, 176, 186]).turned([0.0, 90.0, 0.0]),
        Shape::new(Kind::Cone, "Back spike", [-13.0, 0.0, 40.0], [8.0, 6.0, 22.0], [170, 176, 186]).turned([0.0, -90.0, 0.0]),
        Shape::new(Kind::Sphere, "Gem", [0.0, 0.0, 46.0], [8.0, 8.0, 10.0], [80, 220, 255]).glowing(),
    ]
}

/// A glider, made as the game holds one: the bar's two hand grips at (0, ±`rig::GLIDER_GRIP`, 0), the wing above. An original
/// design: a kite wing with a keel, struts, a leading edge, two stripes and a tail fin.
pub(crate) fn glider() -> Vec<Shape> {
    const FABRIC: [u8; 3] = [30, 150, 150];
    const FRAME: [u8; 3] = [60, 64, 74];
    const STRIPE: [u8; 3] = [240, 150, 40];
    vec![
        Shape::new(Kind::Cylinder, "Bar", [0.0, 0.0, 0.0], [3.0, 3.0, 64.0], FRAME).turned([90.0, 0.0, 0.0]),
        Shape::new(Kind::Sphere, "Grip", [0.0, crate::rig::GLIDER_GRIP, 0.0], [4.5, 9.0, 4.5], [30, 30, 36]).mirrored(),
        Shape::new(Kind::Cylinder, "Strut", [0.0, 34.0, 38.0], [2.5, 2.5, 77.0], FRAME).turned([-9.0, 0.0, 0.0]).mirrored(),
        Shape::new(Kind::Cylinder, "Keel", [0.0, 0.0, 39.0], [2.5, 2.5, 78.0], FRAME),
        Shape::new(Kind::Box, "Wing", [0.0, 0.0, 79.0], [70.0, 190.0, 3.0], FABRIC).tapered(1.0),
        Shape::new(Kind::Cylinder, "Leading edge", [35.0, 0.0, 79.0], [5.0, 5.0, 192.0], FRAME).turned([90.0, 0.0, 0.0]),
        Shape::new(Kind::Box, "Stripe", [0.0, 42.0, 80.8], [68.0, 14.0, 0.8], STRIPE).mirrored(),
        Shape::new(Kind::Wedge, "Tail fin", [-30.0, 0.0, 91.0], [24.0, 2.0, 22.0], STRIPE),
    ]
}

/// What a project makes: an outfit is worn (and can be rigged); a pickaxe sits in the right hand's grip; a glider hangs from both
/// hands.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Space {
    Worn,
    Hand,
    Glider,
    Back,
}

pub fn space(kind: &str) -> Space {
    match kind {
        "pickaxe" => Space::Hand,
        "glider" => Space::Glider,
        "backpack" => Space::Back,
        _ => Space::Worn,
    }
}

/// A back bling, made as the game hangs one: the origin is the `backpack` socket in the middle of the chest, the back's surface
/// about 12 cm behind it (-X). An original design: a traveller's satchel with a rolled blanket on top and a glowing lantern.
pub(crate) fn back_bling() -> Vec<Shape> {
    const LEATHER: [u8; 3] = [112, 72, 44];
    const STRAP: [u8; 3] = [60, 40, 26];
    vec![
        Shape::new(Kind::Box, "Satchel", [-20.0, 0.0, -6.0], [14.0, 28.0, 32.0], LEATHER).tapered(0.92),
        Shape::new(Kind::Box, "Flap", [-27.4, 0.0, 2.0], [1.4, 26.0, 16.0], [96, 60, 36]),
        Shape::new(Kind::Box, "Buckle", [-28.3, 0.0, -4.0], [0.8, 5.0, 4.0], [200, 170, 80]),
        Shape::new(Kind::Box, "Strap", [-6.0, 10.0, 4.0], [26.0, 3.0, 2.0], STRAP).turned([0.0, -35.0, 0.0]).mirrored(),
        Shape::new(Kind::Cylinder, "Blanket roll", [-19.0, 0.0, 15.0], [10.0, 10.0, 34.0], [150, 40, 50]).turned([90.0, 0.0, 0.0]),
        Shape::new(Kind::Ring, "Roll tie", [-19.0, 9.0, 15.0], [11.5, 11.5, 2.0], STRAP).turned([90.0, 0.0, 0.0]).mirrored(),
        Shape::new(Kind::Cylinder, "Lantern", [-24.0, -17.0, -18.0], [6.0, 6.0, 8.0], [255, 200, 90]).glowing(),
        Shape::new(Kind::Cone, "Lantern cap", [-24.0, -17.0, -12.5], [7.5, 7.5, 4.0], [70, 70, 76]),
        Shape::new(Kind::Ring, "Lantern hook", [-24.0, -17.0, -9.5], [3.0, 3.0, 1.0], [70, 70, 76]).turned([90.0, 0.0, 0.0]),
    ]
}

// ---- Drawing --------------------------------------------------------------------------------------------------------------------

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Camera {
    pub yaw: f32,
    pub pitch: f32,
    /// How many centimetres fit across half the view.
    pub reach: f32,
    pub target: [f32; 3],
}

impl Default for Camera {
    fn default() -> Self {
        Camera { yaw: 0.6, pitch: -0.15, reach: 110.0, target: [0.0, 0.0, 95.0] }
    }
}

impl Camera {
    fn trig(&self) -> (f32, f32, f32, f32) {
        // Seen from the front (+X looking back) at yaw 0.
        let yaw = self.yaw + std::f32::consts::FRAC_PI_2;
        (yaw.sin(), yaw.cos(), self.pitch.sin(), self.pitch.cos())
    }

    /// World to view: (right, toward the viewer, up), a turn with no mirror (the game's axes are left-handed, and so is this).
    fn view(&self, p: [f32; 3]) -> [f32; 3] {
        let (sy, cy, sp, cp) = self.trig();
        let (x, y, z) = (p[0] - self.target[0], p[1] - self.target[1], p[2] - self.target[2]);
        let (x, y) = (x * cy - y * sy, x * sy + y * cy);
        let (y, z) = (y * cp - z * sp, y * sp + z * cp);
        [x, y, z]
    }

    fn turn(&self, n: [f32; 3]) -> [f32; 3] {
        let (sy, cy, sp, cp) = self.trig();
        let (x, y) = (n[0] * cy - n[1] * sy, n[0] * sy + n[1] * cy);
        [x, y * cp - n[2] * sp, y * sp + n[2] * cp]
    }

    /// A world point on a `size` square view.
    fn project(&self, p: [f32; 3], size: f32) -> egui::Pos2 {
        let v = self.view(p);
        let scale = size * 0.5 / self.reach.max(1.0);
        egui::pos2(size / 2.0 + v[0] * scale, size / 2.0 - v[2] * scale)
    }

    /// The world directions of the view's right and up.
    pub fn axes(&self) -> ([f32; 3], [f32; 3]) {
        let (sy, cy, sp, cp) = self.trig();
        ([cy, -sy, 0.0], [sy * sp, cy * sp, cp])
    }
}

/// A finished picture and which shape each pixel shows (`-1`: none), for clicking.
pub struct Frame {
    pub image: Image,
    pub ids: Vec<i32>,
}

/// Draws the shapes into a `size` square with a z-buffer, then the guide body see-through on top (hidden behind shapes). The
/// selected shape is tinted. The background is transparent, so the same picture is the pack's icon.
pub fn render(shapes: &[(Shape, Mesh)], guide: Option<&[Mesh]>, selected: Option<usize>, camera: &Camera, size: usize) -> Frame {
    render_with(shapes, guide, &[], selected, camera, size)
}

/// `render` with a body drawn solid and grey under the shapes (holding a pickaxe or a glider), never picked by a click.
pub fn render_with(shapes: &[(Shape, Mesh)], guide: Option<&[Mesh]>, body: &[Mesh], selected: Option<usize>, camera: &Camera, size: usize) -> Frame {
    render_lit(shapes, guide, body, &[], 1.0, selected, camera, size)
}

/// A point light in a scene (the map maker's lamps): it brightens and tints what is within `radius` cm, fading out.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Light {
    pub position: [f32; 3],
    pub color: [u8; 3],
    pub radius: f32,
    pub strength: f32,
}

/// `render_with` in a lit scene: the usual key light scaled by `ambient` (a night lobby is dim), plus the point lights.
#[allow(clippy::too_many_arguments)]
pub fn render_lit(shapes: &[(Shape, Mesh)], guide: Option<&[Mesh]>, body: &[Mesh], lights: &[Light], ambient: f32, selected: Option<usize>, camera: &Camera, size: usize) -> Frame {
    let mut image = Image::solid(size, size, [0, 0, 0, 0]);
    let mut depth = vec![f32::MIN; size * size];
    let mut ids = vec![-1i32; size * size];
    let scale = size as f32 * 0.5 / camera.reach.max(1.0);
    let light = normalize([-0.45, 0.6, 0.65]);
    let mut draw = |mesh: &Mesh, id: i32, colour: [u8; 3], texture: Option<&Texture>, glow: bool, ghost: bool, image: &mut Image| {
        let projected: Vec<[f32; 3]> = mesh
            .positions
            .iter()
            .map(|&p| {
                let v = camera.view(p);
                [size as f32 / 2.0 + v[0] * scale, size as f32 / 2.0 - v[2] * scale, v[1]]
            })
            .collect();
        let lit: Vec<f32> = mesh
            .normals
            .iter()
            .map(|&n| {
                if glow {
                    return 1.0;
                }
                let v = camera.turn(n);
                (0.3 + 0.62 * dot(v, light).max(0.0) + 0.18 * v[1].max(0.0)) * ambient
            })
            .collect();
        // The point lights at each vertex, as colour (falling off with the square of the distance to the radius).
        let boost: Vec<[f32; 3]> = mesh
            .positions
            .iter()
            .map(|&p| {
                let mut sum = [0.0f32; 3];
                if glow || lights.is_empty() {
                    return sum;
                }
                for l in lights {
                    let d = dot(sub(p, l.position), sub(p, l.position)).sqrt();
                    if d < l.radius {
                        let f = (1.0 - d / l.radius).powi(2) * l.strength;
                        for ch in 0..3 {
                            sum[ch] += l.color[ch] as f32 / 255.0 * f;
                        }
                    }
                }
                sum
            })
            .collect();
        for tri in mesh.indices.chunks_exact(3) {
            let [a, b, c] = [tri[0] as usize, tri[1] as usize, tri[2] as usize];
            let (pa, pb, pc) = (projected[a], projected[b], projected[c]);
            let area = (pb[0] - pa[0]) * (pc[1] - pa[1]) - (pb[1] - pa[1]) * (pc[0] - pa[0]);
            if area.abs() < 1e-6 {
                continue;
            }
            let x0 = pa[0].min(pb[0]).min(pc[0]).floor().max(0.0) as usize;
            let x1 = (pa[0].max(pb[0]).max(pc[0]).ceil().max(0.0) as usize).min(size);
            let y0 = pa[1].min(pb[1]).min(pc[1]).floor().max(0.0) as usize;
            let y1 = (pa[1].max(pb[1]).max(pc[1]).ceil().max(0.0) as usize).min(size);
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
                    let l = (w0 * lit[a] + w1 * lit[b] + w2 * lit[c]).min(1.25);
                    let lamp = [0, 1, 2].map(|ch| w0 * boost[a][ch] + w1 * boost[b][ch] + w2 * boost[c][ch]);
                    // A textured shape: the picture at this point, tinted by the colour; a see-through bit is not drawn.
                    let colour = match texture {
                        Some(tex) if !ghost && mesh.uvs.len() == mesh.positions.len() => {
                            let (ua, ub, uc) = (mesh.uvs[a], mesh.uvs[b], mesh.uvs[c]);
                            let s = tex.sample(w0 * ua[0] + w1 * ub[0] + w2 * uc[0], w0 * ua[1] + w1 * ub[1] + w2 * uc[1]);
                            if s[3] < 96 {
                                continue;
                            }
                            [0, 1, 2].map(|ch| (s[ch] as u32 * colour[ch] as u32 / 255) as u8)
                        }
                        _ => colour,
                    };
                    let i = k * 4;
                    if ghost {
                        // Over what is there, without hiding it from later ghost triangles or from clicks.
                        for ch in 0..3 {
                            let under = if image.rgba[i + 3] == 0 { 18.0 } else { image.rgba[i + ch] as f32 };
                            image.rgba[i + ch] = (under * 0.82 + colour[ch] as f32 * l * 0.18).min(255.0) as u8;
                        }
                        image.rgba[i + 3] = image.rgba[i + 3].max(70);
                        continue;
                    }
                    depth[k] = z;
                    ids[k] = id;
                    for ch in 0..3 {
                        image.rgba[i + ch] = (colour[ch] as f32 * (l + lamp[ch])).min(255.0) as u8;
                    }
                    image.rgba[i + 3] = 255;
                }
            }
        }
    };
    for (i, (shape, mesh)) in shapes.iter().enumerate() {
        let mut colour = shape.color;
        if selected == Some(i) {
            colour = colour.map(|c| (c as f32 * 0.7 + 255.0 * 0.3) as u8);
            colour[2] = colour[2].max(150);
        }
        draw(mesh, i as i32, colour, shape.texture.as_deref(), shape.glow, false, &mut image);
    }
    for mesh in body {
        draw(mesh, -1, [118, 122, 136], None, false, false, &mut image);
    }
    if let Some(guide) = guide {
        for mesh in guide {
            draw(mesh, -1, [150, 190, 255], None, false, true, &mut image);
        }
    }
    Frame { image, ids }
}

// ---- glTF -----------------------------------------------------------------------------------------------------------------------

/// The game's centimetres (X forward, Y right, Z up) as glTF's metres (+Y up, +Z forward, +X left).
fn to_gltf(v: [f32; 3], scale: f32) -> [f32; 3] {
    [-v[1] * scale, v[2] * scale, v[0] * scale]
}

/// The model as a binary glTF: a mesh, a material and a node per shape (its mirror image in the same mesh). Rigged, it also carries
/// the player skeleton as joint nodes (the game's bone names) and one skin, each vertex weighted wholly to its shape's bone.
pub fn glb(name: &str, shapes: &[Shape], rig: Option<(&crate::rig::Skeleton, f32)>) -> Result<Vec<u8>, String> {
    let (json, bin) = gltf_doc(name, shapes, rig)?;
    pack_glb(&json, bin)
}

/// The glTF document and its binary buffer, before packing: an emote adds its animation to it.
pub fn gltf_doc(name: &str, shapes: &[Shape], rig: Option<(&crate::rig::Skeleton, f32)>) -> Result<(serde_json::Value, Vec<u8>), String> {
    let (rig, smooth) = (rig.map(|r| r.0), rig.map_or(0.0, |r| r.1));
    if shapes.is_empty() {
        return Err("Add a shape first.".into());
    }
    let mut bin: Vec<u8> = Vec::new();
    let (mut views, mut accessors, mut meshes, mut materials, mut nodes) = (Vec::new(), Vec::new(), Vec::new(), Vec::new(), Vec::new());
    let mut view = |bin: &mut Vec<u8>, bytes: &[u8], target: u32| -> usize {
        while bin.len() % 4 != 0 {
            bin.push(0);
        }
        let mut v = serde_json::json!({ "buffer": 0, "byteOffset": bin.len(), "byteLength": bytes.len() });
        // 0: no target (an image).
        if target != 0 {
            v["target"] = serde_json::json!(target);
        }
        views.push(v);
        bin.extend_from_slice(bytes);
        views.len() - 1
    };
    if let Some(skeleton) = rig {
        for (b, name) in skeleton.names.iter().enumerate() {
            let local = skeleton.local[b];
            let children: Vec<usize> = (0..skeleton.names.len()).filter(|&c| skeleton.parents[c] == b as i32).collect();
            let mut node = serde_json::json!({
                "name": name,
                "translation": crate::rig::gltf_translation(local.translation),
                "rotation": crate::rig::gltf_rotation(local.rotation),
            });
            if !children.is_empty() {
                node["children"] = serde_json::json!(children);
            }
            nodes.push(node);
        }
    }
    let joints = nodes.len();
    // Each texture once, as an embedded PNG, by its id.
    let (mut images, mut textures): (Vec<serde_json::Value>, Vec<u64>) = (Vec::new(), Vec::new());
    for (i, shape) in shapes.iter().enumerate() {
        let m = mesh(shape);
        let positions: Vec<[f32; 3]> = m.positions.iter().map(|&p| to_gltf(p, 0.01)).collect();
        let normals: Vec<[f32; 3]> = m.normals.iter().map(|&n| to_gltf(n, 1.0)).collect();
        // The axis swap mirrors handedness; glTF wants counter-clockwise fronts, so wind each triangle to face its normals.
        let mut indices = Vec::with_capacity(m.indices.len());
        for tri in m.indices.chunks_exact(3) {
            let [a, b, c] = [tri[0] as usize, tri[1] as usize, tri[2] as usize];
            let face = cross(sub(positions[b], positions[a]), sub(positions[c], positions[a]));
            let along = [normals[a][0] + normals[b][0] + normals[c][0], normals[a][1] + normals[b][1] + normals[c][1], normals[a][2] + normals[b][2] + normals[c][2]];
            if dot(face, along) < 0.0 { indices.extend_from_slice(&[tri[0], tri[2], tri[1]]) } else { indices.extend_from_slice(tri) }
        }
        let floats = |v: &[[f32; 3]]| v.iter().flat_map(|p| p.iter().flat_map(|f| f.to_le_bytes())).collect::<Vec<u8>>();
        let mut min = [f32::MAX; 3];
        let mut max = [f32::MIN; 3];
        for p in &positions {
            for k in 0..3 {
                min[k] = min[k].min(p[k]);
                max[k] = max[k].max(p[k]);
            }
        }
        let pv = view(&mut bin, &floats(&positions), 34962);
        let nv = view(&mut bin, &floats(&normals), 34962);
        let iv = view(&mut bin, &indices.iter().flat_map(|i| i.to_le_bytes()).collect::<Vec<u8>>(), 34963);
        let base = accessors.len();
        accessors.push(serde_json::json!({ "bufferView": pv, "componentType": 5126, "count": positions.len(), "type": "VEC3", "min": min, "max": max }));
        accessors.push(serde_json::json!({ "bufferView": nv, "componentType": 5126, "count": normals.len(), "type": "VEC3" }));
        accessors.push(serde_json::json!({ "bufferView": iv, "componentType": 5125, "count": indices.len(), "type": "SCALAR" }));
        let mut attributes = serde_json::json!({ "POSITION": base, "NORMAL": base + 1 });
        let texture_index = match &shape.texture {
            Some(tex) => Some(match textures.iter().position(|&id| id == tex.id) {
                Some(k) => k,
                None => {
                    let png = tex.image.png()?;
                    let iv = view(&mut bin, &png, 0);
                    images.push(serde_json::json!({ "bufferView": iv, "mimeType": "image/png" }));
                    textures.push(tex.id);
                    textures.len() - 1
                }
            }),
            None => None,
        };
        if let Some(skeleton) = rig {
            let binds = crate::rig::bindings(skeleton, shape, &m, smooth);
            let jv = view(&mut bin, &binds.iter().flat_map(|b| b.bones).flat_map(u16::to_le_bytes).collect::<Vec<u8>>(), 34962);
            let wv = view(&mut bin, &binds.iter().flat_map(|b| b.weights).flat_map(f32::to_le_bytes).collect::<Vec<u8>>(), 34962);
            accessors.push(serde_json::json!({ "bufferView": jv, "componentType": 5123, "count": binds.len(), "type": "VEC4" }));
            accessors.push(serde_json::json!({ "bufferView": wv, "componentType": 5126, "count": binds.len(), "type": "VEC4" }));
            attributes["JOINTS_0"] = serde_json::json!(base + 3);
            attributes["WEIGHTS_0"] = serde_json::json!(base + 4);
        }
        if texture_index.is_some() {
            let tv = view(&mut bin, &m.uvs.iter().flatten().flat_map(|f| f.to_le_bytes()).collect::<Vec<u8>>(), 34962);
            accessors.push(serde_json::json!({ "bufferView": tv, "componentType": 5126, "count": m.uvs.len(), "type": "VEC2" }));
            attributes["TEXCOORD_0"] = serde_json::json!(accessors.len() - 1);
        }
        // glTF colours are linear.
        let linear = shape.color.map(|c| (c as f32 / 255.0).powf(2.2));
        let mut material = serde_json::json!({
            "name": shape.name,
            "pbrMetallicRoughness": { "baseColorFactor": [linear[0], linear[1], linear[2], 1.0], "metallicFactor": 0.0, "roughnessFactor": 0.7 },
        });
        if shape.glow {
            material["emissiveFactor"] = serde_json::json!(linear);
        }
        if let Some(k) = texture_index {
            material["pbrMetallicRoughness"]["baseColorTexture"] = serde_json::json!({ "index": k });
            material["alphaMode"] = serde_json::json!("MASK");
        }
        materials.push(material);
        meshes.push(serde_json::json!({ "name": shape.name, "primitives": [{ "attributes": attributes, "indices": base + 2, "material": i }] }));
        let mut node = serde_json::json!({ "name": shape.name, "mesh": i });
        if rig.is_some() {
            node["skin"] = serde_json::json!(0);
        }
        nodes.push(node);
    }
    let mut roots: Vec<usize> = (joints..nodes.len()).collect();
    let mut skins = Vec::new();
    if let Some(skeleton) = rig {
        roots.splice(0..0, (0..joints).filter(|&b| skeleton.parents[b] < 0));
        let matrices: Vec<u8> = skeleton.rest.iter().flat_map(|&r| crate::rig::inverse_bind(r)).flat_map(f32::to_le_bytes).collect();
        while bin.len() % 4 != 0 {
            bin.push(0);
        }
        views.push(serde_json::json!({ "buffer": 0, "byteOffset": bin.len(), "byteLength": matrices.len() }));
        bin.extend_from_slice(&matrices);
        accessors.push(serde_json::json!({ "bufferView": views.len() - 1, "componentType": 5126, "count": joints, "type": "MAT4" }));
        skins.push(serde_json::json!({ "name": "player skeleton", "joints": (0..joints).collect::<Vec<_>>(), "inverseBindMatrices": accessors.len() - 1, "skeleton": roots[0] }));
    }
    let mut json = serde_json::json!({
        "asset": { "version": "2.0", "generator": "Retrora Creator Suite Model Maker" },
        "scene": 0,
        "scenes": [{ "name": name, "nodes": roots }],
        "nodes": nodes,
        "meshes": meshes,
        "materials": materials,
        "accessors": accessors,
        "bufferViews": views,
        "buffers": [{ "byteLength": bin.len() }],
    });
    if !skins.is_empty() {
        json["skins"] = serde_json::json!(skins);
    }
    if !images.is_empty() {
        json["images"] = serde_json::json!(images);
        json["samplers"] = serde_json::json!([{ "magFilter": 9729, "minFilter": 9729 }]);
        json["textures"] = serde_json::json!((0..textures.len()).map(|k| serde_json::json!({ "source": k, "sampler": 0 })).collect::<Vec<_>>());
    }
    Ok((json, bin))
}

/// A glTF document and its buffer as one .glb (the buffer's length is set here).
pub fn pack_glb(json: &serde_json::Value, mut bin: Vec<u8>) -> Result<Vec<u8>, String> {
    while bin.len() % 4 != 0 {
        bin.push(0);
    }
    let mut json = json.clone();
    json["buffers"] = serde_json::json!([{ "byteLength": bin.len() }]);
    let mut json = serde_json::to_vec(&json).map_err(|e| e.to_string())?;
    while json.len() % 4 != 0 {
        json.push(b' ');
    }
    while bin.len() % 4 != 0 {
        bin.push(0);
    }
    let total = 12 + 8 + json.len() + 8 + bin.len();
    let mut out = Vec::with_capacity(total);
    out.extend_from_slice(b"glTF");
    out.extend_from_slice(&2u32.to_le_bytes());
    out.extend_from_slice(&(total as u32).to_le_bytes());
    out.extend_from_slice(&(json.len() as u32).to_le_bytes());
    out.extend_from_slice(b"JSON");
    out.extend_from_slice(&json);
    out.extend_from_slice(&(bin.len() as u32).to_le_bytes());
    out.extend_from_slice(b"BIN\0");
    out.extend_from_slice(&bin);
    Ok(out)
}

/// The pack for a model: `cosmetic.json` with the kind's official item as its base, the model as a `gltf` payload, and an icon.
pub fn pack_files(project: &Project, rig: Option<(&crate::rig::Skeleton, f32)>, description: &str, rarity: &str, icon: &Image) -> Result<(pack::Meta, Vec<(String, Vec<u8>)>), String> {
    let files = vec![("model.glb".to_string(), glb(&project.name, &project.shapes, rig)?), ("icon.png".to_string(), icon.png()?)];
    let meta = pack::Meta {
        format: pack::FORMAT,
        kind: project.kind.clone(),
        name: project.name.trim().to_string(),
        description: description.trim().to_string(),
        rarity: rarity.to_string(),
        base: pack::default_base(&project.kind).to_string(),
        template: None,
        everyone: false,
        payloads: vec![
            pack::Payload { kind: "gltf".into(), file: "model.glb".into(), material: None },
            pack::Payload { kind: "icon".into(), file: "icon.png".into(), material: None },
        ],
    };
    Ok((meta, files))
}

// ---- The page -------------------------------------------------------------------------------------------------------------------

pub struct Modeler {
    project: Project,
    path: Option<std::path::PathBuf>,
    selected: Option<usize>,
    camera: Camera,
    guide: bool,
    guide_meshes: Vec<Mesh>,
    meshes: Vec<(Shape, Mesh)>,
    frame: Option<Frame>,
    view: Option<egui::TextureHandle>,
    stale: bool,
    side: usize,
    undo: Vec<Vec<Shape>>,
    /// The shapes as of the last finished edit (a drag counts once, when the mouse is let go).
    committed: Vec<Shape>,
    description: String,
    rarity: String,
    paks: Option<crate::paks::Paks>,
    /// The real 1.8.1 outfits to start from or swap parts in from, the one picked, a filter, and which parts a swap brings.
    real: Vec<crate::skin::Outfit>,
    real_pick: usize,
    real_filter: String,
    swap: [bool; 4],
    looked: bool,
    skeleton: Option<crate::rig::Skeleton>,
    anims: std::collections::HashMap<&'static str, Option<retrora_web::anim::Anim>>,
    /// 0 is the rest pose; otherwise `rig::POSES[pose - 1]`.
    pose: usize,
    playing: bool,
    time: f32,
    show_bones: bool,
    /// Each shape's (and the guide's) bone per vertex, while a skeleton is read.
    binds: Vec<Vec<crate::rig::Influence>>,
    guide_shapes: Vec<Shape>,
    guide_binds: Vec<Vec<crate::rig::Influence>>,
    import_fit: bool,
    import_floor: bool,
    /// A texture that did not read, for the status line.
    texture_status: Option<String>,
    /// A pickaxe or glider drawn where the player holds it.
    on_player: bool,
    /// The kind the last frame had: a new pickaxe or glider starts in its own pose.
    last_kind: String,
}

impl Default for Modeler {
    fn default() -> Self {
        let shapes = body();
        Self {
            project: Project { format: PROJECT_FORMAT, name: "My Model".into(), kind: "outfit".into(), rig: false, smooth: smooth(), shapes: shapes.clone() },
            path: None,
            selected: None,
            camera: Camera::default(),
            guide: false,
            guide_meshes: body().iter().map(mesh).collect(),
            meshes: Vec::new(),
            frame: None,
            view: None,
            stale: true,
            side: 480,
            undo: Vec::new(),
            committed: shapes,
            description: String::new(),
            rarity: "rare".into(),
            paks: None,
            real: crate::skin::outfits(),
            real_pick: 0,
            real_filter: String::new(),
            swap: [false, true, true, false],
            looked: false,
            skeleton: None,
            anims: Default::default(),
            pose: 0,
            playing: true,
            time: 0.0,
            show_bones: false,
            binds: Vec::new(),
            guide_shapes: body(),
            guide_binds: Vec::new(),
            import_fit: false,
            import_floor: true,
            texture_status: None,
            on_player: true,
            last_kind: "outfit".into(),
        }
    }
}

impl Modeler {
    /// The project being made, for the Emote Maker to dance on.
    pub fn project(&self) -> &Project {
        &self.project
    }

    pub fn show(&mut self, ui: &mut egui::Ui, status: &mut String) {
        heading(ui, "Model Maker", "Build an outfit, pickaxe or glider from shapes. Drag to turn the view, right-drag to pan, scroll to zoom, click a shape to pick it, Ctrl-drag to move it.");
        self.keys(ui, status);
        if let Some(e) = self.texture_status.take() {
            *status = e;
        }
        // Turning the project into a pickaxe or glider: it is not worn, so not rigged, and it is shown in its own pose.
        if self.project.kind != self.last_kind {
            self.last_kind = self.project.kind.clone();
            let pose = match space(&self.project.kind) {
                Space::Hand => crate::rig::POSES.iter().position(|p| p.0 == "Pickaxe swing"),
                Space::Glider => crate::rig::POSES.iter().position(|p| p.0 == "Glide"),
                Space::Back => crate::rig::POSES.iter().position(|p| p.0 == "Jog"),
                Space::Worn => None,
            };
            if let Some(i) = pose {
                self.project.rig = false;
                self.set_pose(i + 1, status);
            }
            self.stale = true;
        }
        if !self.looked {
            self.looked = true;
            if let Some(folder) = crate::paks::find_181() {
                self.open_paks(&folder, status);
            }
        }
        if self.playing && self.current_pose().is_some() {
            self.time += ui.input(|i| i.stable_dt).min(0.1);
            self.stale = true;
            ui.ctx().request_repaint();
        }
        let height = ui.available_height();
        ui.horizontal_top(|ui| {
            ui.allocate_ui_with_layout(egui::vec2(230.0, height), egui::Layout::top_down(egui::Align::Min), |ui| {
                ui.set_width(230.0);
                self.shape_list(ui, height, status);
            });
            ui.add_space(10.0);
            let room = ui.available_width() - 320.0;
            let side = (room.min(height - 30.0).max(240.0)) as usize;
            if side != self.side {
                self.side = side;
                self.stale = true;
            }
            ui.allocate_ui_with_layout(egui::vec2(side as f32, height), egui::Layout::top_down(egui::Align::Min), |ui| {
                self.viewport(ui);
            });
            ui.add_space(10.0);
            ui.allocate_ui_with_layout(egui::vec2(300.0, height), egui::Layout::top_down(egui::Align::Min), |ui| {
                ui.set_width(300.0);
                egui::ScrollArea::vertical().id_salt("model-props").max_height(height).auto_shrink(false).show(ui, |ui| {
                    self.properties(ui);
                    ui.add_space(8.0);
                    self.rig_panel(ui, status);
                    self.save(ui, status);
                });
            });
        });
        // One undo step per finished edit.
        let down = ui.input(|i| i.pointer.any_down());
        if !down && self.project.shapes != self.committed {
            if self.undo.len() >= UNDO_STEPS {
                self.undo.remove(0);
            }
            self.undo.push(std::mem::replace(&mut self.committed, self.project.shapes.clone()));
        }
    }

    fn keys(&mut self, ui: &mut egui::Ui, status: &mut String) {
        if ui.ctx().memory(|m| m.focused().is_some()) {
            return;
        }
        let (undo, duplicate, delete) = ui.input(|i| {
            (i.modifiers.command && i.key_pressed(egui::Key::Z), i.modifiers.command && i.key_pressed(egui::Key::D), i.key_pressed(egui::Key::Delete))
        });
        if undo {
            self.undo_step(status);
        }
        if duplicate {
            self.duplicate();
        }
        if delete {
            self.delete();
        }
    }

    fn undo_step(&mut self, status: &mut String) {
        if let Some(shapes) = self.undo.pop() {
            self.project.shapes = shapes.clone();
            self.committed = shapes;
            self.selected = self.selected.filter(|&i| i < self.project.shapes.len());
            self.stale = true;
            *status = "Undone.".into();
        }
    }

    fn duplicate(&mut self) {
        if let Some(i) = self.selected {
            let mut copy = self.project.shapes[i].clone();
            copy.name = format!("{} copy", copy.name).chars().take(40).collect();
            copy.position[0] += 4.0;
            self.project.shapes.insert(i + 1, copy);
            self.selected = Some(i + 1);
            self.stale = true;
        }
    }

    fn delete(&mut self) {
        if let Some(i) = self.selected.take() {
            self.project.shapes.remove(i);
            self.stale = true;
        }
    }

    fn replace(&mut self, shapes: Vec<Shape>) {
        self.project.shapes = shapes;
        self.selected = None;
        self.stale = true;
    }

    /// Start from a real 1.8.1 outfit, or swap some of its parts in: real meshes, official textures and the game's own skinning.
    fn real_outfits(&mut self, ui: &mut egui::Ui, status: &mut String) {
        ui.label(RichText::new("Real 1.8.1 outfit").color(TEXT_DIM)).on_hover_text("From your own 1.8.1 build: its real meshes and textures, bending exactly as in the game. Tint a part with its colour, swap parts between outfits, add your own shapes on top.");
        ui.add(egui::TextEdit::singleline(&mut self.real_filter).hint_text("Find an outfit").desired_width(180.0));
        let filter = self.real_filter.to_ascii_lowercase();
        let current = self.real.get(self.real_pick).map(|o| o.name.clone()).unwrap_or_default();
        egui::ComboBox::from_id_salt("real-outfit").selected_text(current).width(180.0).show_ui(ui, |ui| {
            for (i, o) in self.real.iter().enumerate() {
                if filter.is_empty() || o.name.to_ascii_lowercase().contains(&filter) {
                    ui.selectable_value(&mut self.real_pick, i, &o.name);
                }
            }
        });
        ui.horizontal(|ui| {
            for (k, name) in ["Body", "Head", "Hat", "Backpack"].iter().enumerate() {
                ui.checkbox(&mut self.swap[k], *name);
            }
        });
        let (start, swap) = ui.horizontal(|ui| (ui.button("Start from it").clicked(), ui.button("Swap in ticked parts").clicked())).inner;
        if !(start || swap) {
            return;
        }
        let (Some(paks), Some(outfit)) = (&self.paks, self.real.get(self.real_pick)) else {
            *status = "Open your 1.8.1 build first (the skeleton button above): the real outfits come from its files.".into();
            return;
        };
        match crate::skin::load(paks, outfit) {
            Ok(model) => {
                let shapes = real_outfit(&model);
                let name = outfit.name.clone();
                if start {
                    self.replace(shapes);
                    self.project.rig = true;
                    *status = format!("{name}: its real parts are in. Tint a part with its colour, swap in parts from another outfit, or add shapes.");
                } else {
                    let ticked: Vec<&str> = ["Body", "Head", "Hat", "Backpack"].iter().zip(self.swap).filter(|x| x.1).map(|x| *x.0).collect();
                    self.project.shapes.retain(|s| real_category(s).is_none_or(|c| !ticked.contains(&c)));
                    let new: Vec<Shape> = shapes.into_iter().filter(|s| real_category(s).is_some_and(|c| ticked.contains(&c))).collect();
                    let n = new.len();
                    self.project.shapes.extend(new);
                    self.selected = None;
                    self.stale = true;
                    *status = if n == 0 { format!("{name} has none of those parts.") } else { format!("Swapped in {} from {name}.", ticked.join(", ")) };
                }
            }
            Err(e) => *status = e,
        }
    }

    fn shape_list(&mut self, ui: &mut egui::Ui, height: f32, status: &mut String) {
        self.real_outfits(ui, status);
        ui.separator();
        ui.label(RichText::new("Add").color(TEXT_DIM));
        ui.horizontal_wrapped(|ui| {
            for kind in Kind::ALL {
                if ui.button(kind.label()).clicked() {
                    let size = match kind {
                        Kind::Ring => [24.0, 24.0, 6.0],
                        Kind::Wedge => [10.0, 20.0, 20.0],
                        _ => [20.0, 20.0, 20.0],
                    };
                    let at = self.camera.target;
                    self.project.shapes.push(Shape::new(kind, kind.label(), at, size, [140, 120, 220]));
                    self.selected = Some(self.project.shapes.len() - 1);
                    self.stale = true;
                }
            }
        });
        ui.horizontal(|ui| {
            if ui.button("Import model...").on_hover_text("A .glb, .gltf or .obj, as Blender exports them (File > Export).").clicked() {
                if let Some(path) = rfd::FileDialog::new().add_filter("3D model", &["glb", "gltf", "obj"]).pick_file() {
                    match crate::import::read(&path) {
                        Ok(parts) => {
                            let triangles: usize = parts.iter().map(|p| p.indices.len() / 3).sum();
                            let mut shapes = shapes_from(&parts, self.import_fit, self.import_floor);
                            // A character made anywhere stands where the player does and bends with the game's skeleton.
                            if let (true, Some(skeleton)) = (self.import_fit, &self.skeleton) {
                                fit_to_skeleton(&mut shapes, skeleton);
                            }
                            let first = self.project.shapes.len();
                            let height = shapes.iter().map(|s| s.position[2] + s.size[2] / 2.0).fold(0.0, f32::max);
                            self.project.shapes.extend(shapes);
                            self.selected = Some(first);
                            self.stale = true;
                            let name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
                            *status = format!("Imported {name}: {} parts, {triangles} triangles, {height:.0} cm tall. Textures are not imported; each part takes its material's colour.", parts.len());
                        }
                        Err(e) => *status = e,
                    }
                }
            }
        });
        ui.horizontal(|ui| {
            ui.checkbox(&mut self.import_fit, "Fit to player height").on_hover_text("Scale the model to 180 cm tall. Off: Blender's metres become centimetres as they are.");
            ui.checkbox(&mut self.import_floor, "On the floor");
        });
        ui.add_space(4.0);
        ui.horizontal(|ui| {
            ui.label(RichText::new("Start from").color(TEXT_DIM));
            egui::ComboBox::from_id_salt("model-preset").selected_text("a preset").show_ui(ui, |ui| {
                let mut pick = None;
                for label in ["Plain body", "Knight", "Nightglass Ronin", "Cold Block", "Pixel Pal", "Starfall Pilot", "Pickaxe", "Glider", "Back bling", "Empty"] {
                    if ui.selectable_label(false, label).clicked() {
                        pick = Some(label);
                    }
                }
                if let Some(label) = pick {
                    let skeleton = self.skeleton.as_ref();
                    let shapes = match label {
                        "Plain body" => base_body(skeleton),
                        "Knight" => knight(skeleton),
                        "Nightglass Ronin" => ronin(skeleton),
                        "Cold Block" => cold_block(skeleton),
                        "Pixel Pal" => pixel_pal(skeleton),
                        "Starfall Pilot" => star_pilot(skeleton),
                        "Pickaxe" => pickaxe(),
                        "Glider" => glider(),
                        "Back bling" => back_bling(),
                        _ => Vec::new(),
                    };
                    let rigged = skeleton.is_some() && !matches!(label, "Pickaxe" | "Glider" | "Back bling" | "Empty");
                    self.replace(shapes);
                    self.project.kind = match label {
                        "Pickaxe" => "pickaxe".into(),
                        "Glider" => "glider".into(),
                        "Back bling" => "backpack".into(),
                        _ => "outfit".into(),
                    };
                    self.project.rig = rigged;
                    *status = format!("Started from {label}. Undo brings the last model back.");
                }
            });
        });
        if ui.checkbox(&mut self.guide, "Show the body guide").changed() {
            self.stale = true;
        }
        ui.add_space(6.0);
        ui.label(RichText::new(format!("Shapes ({})", self.project.shapes.len())).color(TEXT_DIM));
        egui::ScrollArea::vertical().id_salt("model-shapes").max_height(height - 150.0).auto_shrink(false).show(ui, |ui| {
            for (i, s) in self.project.shapes.iter().enumerate() {
                let swatch = Color32::from_rgb(s.color[0], s.color[1], s.color[2]);
                ui.horizontal(|ui| {
                    let (r, _) = ui.allocate_exact_size(egui::vec2(10.0, 10.0), egui::Sense::hover());
                    ui.painter().rect_filled(r, 2.0, swatch);
                    let text = format!("{}{}", s.name, if s.mirror { "  (both sides)" } else { "" });
                    if ui.add_sized([200.0, 22.0], egui::Button::selectable(self.selected == Some(i), text)).clicked() {
                        self.selected = Some(i);
                        self.stale = true;
                    }
                });
            }
        });
    }

    fn viewport(&mut self, ui: &mut egui::Ui) {
        let side = self.side;
        let (rect, response) = ui.allocate_exact_size(egui::vec2(side as f32, side as f32), egui::Sense::click_and_drag());
        let scale = side as f32 * 0.5 / self.camera.reach;
        let ctrl = ui.input(|i| i.modifiers.command);
        if response.dragged_by(egui::PointerButton::Primary) {
            let d = response.drag_delta();
            match (ctrl, self.selected) {
                (true, Some(i)) => {
                    let (right, up) = self.camera.axes();
                    let shape = &mut self.project.shapes[i];
                    for k in 0..3 {
                        shape.position[k] += right[k] * d.x / scale - up[k] * d.y / scale;
                    }
                }
                _ => {
                    self.camera.yaw -= d.x * 0.012;
                    self.camera.pitch = (self.camera.pitch - d.y * 0.008).clamp(-1.4, 1.4);
                }
            }
            self.stale = true;
        }
        if response.dragged_by(egui::PointerButton::Secondary) || response.dragged_by(egui::PointerButton::Middle) {
            let d = response.drag_delta();
            let (right, up) = self.camera.axes();
            for k in 0..3 {
                self.camera.target[k] -= right[k] * d.x / scale - up[k] * d.y / scale;
            }
            self.stale = true;
        }
        if response.hovered() {
            let scroll = ui.input(|i| i.smooth_scroll_delta.y);
            if scroll != 0.0 {
                self.camera.reach = (self.camera.reach * (-scroll * 0.002).exp()).clamp(10.0, 600.0);
                self.stale = true;
            }
        }
        if response.clicked() {
            if let (Some(p), Some(frame)) = (response.interact_pointer_pos(), self.frame.as_ref()) {
                let (x, y) = ((p.x - rect.min.x) as usize, (p.y - rect.min.y) as usize);
                if x < side && y < side {
                    let id = frame.ids[y * side + x];
                    self.selected = (id >= 0).then_some(id as usize);
                    self.stale = true;
                }
            }
        }
        // Shapes are rebuilt only when they changed; the picture whenever anything did.
        if self.meshes.len() != self.project.shapes.len() || self.meshes.iter().zip(&self.project.shapes).any(|(m, s)| &m.0 != s) {
            self.meshes = self.project.shapes.iter().map(|s| (s.clone(), mesh(s))).collect();
            self.guide_binds = match &self.skeleton {
                Some(skeleton) => self.guide_shapes.iter().zip(&self.guide_meshes).map(|(s, m)| crate::rig::bindings(skeleton, s, m, self.project.smooth)).collect(),
                None => Vec::new(),
            };
            self.binds = match &self.skeleton {
                Some(skeleton) => self.meshes.iter().map(|(s, m)| crate::rig::bindings(skeleton, s, m, self.project.smooth)).collect(),
                None => Vec::new(),
            };
            self.stale = true;
        }
        let pose = self.current_pose();
        if self.stale || self.view.is_none() {
            let item = space(&self.project.kind);
            let frame = match (&self.skeleton, item) {
                // A pickaxe or glider on the player: the body solid and posed, the item where the game would hold it.
                (Some(skeleton), Space::Hand | Space::Glider | Space::Back) if self.on_player => {
                    let joints = pose.clone().unwrap_or_else(|| skeleton.rest.clone());
                    let at = match item {
                        Space::Hand => crate::rig::grip(skeleton, &joints),
                        Space::Glider => crate::rig::glider_place(skeleton, &joints),
                        _ => crate::rig::back(skeleton, &joints),
                    };
                    let shapes: Vec<(Shape, Mesh)> = match at {
                        Some(at) => self.meshes.iter().map(|(s, m)| (s.clone(), crate::rig::placed(m, at))).collect(),
                        None => self.meshes.clone(),
                    };
                    let body: Vec<Mesh> = self.guide_meshes.iter().zip(&self.guide_binds).map(|(m, b)| crate::rig::posed(m, b, skeleton, &joints)).collect();
                    render_with(&shapes, None, &body, self.selected, &self.camera, side)
                }
                _ => {
                    let (shapes, guide) = match (&pose, &self.skeleton) {
                        (Some(pose), Some(skeleton)) => (
                            self.meshes.iter().zip(&self.binds).map(|((s, m), b)| (s.clone(), crate::rig::posed(m, b, skeleton, pose))).collect(),
                            self.guide_meshes.iter().zip(&self.guide_binds).map(|(m, b)| crate::rig::posed(m, b, skeleton, pose)).collect(),
                        ),
                        _ => (self.meshes.clone(), self.guide_meshes.clone()),
                    };
                    render(&shapes, self.guide.then_some(guide.as_slice()), self.selected, &self.camera, side)
                }
            };
            let image = egui::ColorImage::from_rgba_unmultiplied([side, side], &frame.image.rgba);
            match &mut self.view {
                Some(handle) => handle.set(image, egui::TextureOptions::LINEAR),
                None => self.view = Some(ui.ctx().load_texture("model-view", image, egui::TextureOptions::LINEAR)),
            }
            self.frame = Some(frame);
            self.stale = false;
        }
        let painter = ui.painter_at(rect);
        painter.rect_filled(rect, 6.0, SURFACE_HIGH);
        if let Some(handle) = &self.view {
            painter.image(handle.id(), rect, egui::Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(1.0, 1.0)), Color32::WHITE);
        }
        painter.rect_stroke(rect, 6.0, egui::Stroke::new(1.0, OUTLINE), egui::StrokeKind::Inside);
        if let (true, Some(skeleton)) = (self.show_bones, &self.skeleton) {
            // The main bones, each joined to its parent, in the pose shown.
            let joints = pose.clone().unwrap_or_else(|| skeleton.rest.clone());
            let at = |b: usize| rect.min + self.camera.project(crate::rig::to_model(joints[b].translation), side as f32).to_vec2();
            let selected_bones = self.selected.and_then(|i| self.project.shapes.get(i)).map(|s| crate::rig::bones_of(skeleton, s));
            for &b in skeleton.main() {
                let parent = skeleton.parents[b];
                if parent >= 0 && skeleton.main().contains(&(parent as usize)) {
                    painter.line_segment([at(parent as usize), at(b)], egui::Stroke::new(2.0, Color32::from_rgb(255, 210, 90)));
                }
                let lit = selected_bones.is_some_and(|(own, other)| own == b || other == b);
                painter.circle_filled(at(b), if lit { 5.0 } else { 3.0 }, if lit { Color32::from_rgb(90, 230, 255) } else { Color32::from_rgb(255, 210, 90) });
            }
        }
        ui.horizontal(|ui| {
            for (label, yaw, pitch) in [("Front", 0.0, 0.0), ("Side", -std::f32::consts::FRAC_PI_2, 0.0), ("Back", std::f32::consts::PI, 0.0), ("Top", 0.0, -1.4)] {
                if ui.small_button(label).clicked() {
                    self.camera.yaw = yaw;
                    self.camera.pitch = pitch;
                    self.stale = true;
                }
            }
            if ui.small_button("Reset view").clicked() {
                self.camera = Camera::default();
                self.stale = true;
            }
        });
    }

    fn properties(&mut self, ui: &mut egui::Ui) {
        let mut changed = false;
        let Some(i) = self.selected.filter(|&i| i < self.project.shapes.len()) else {
            panel(ui, "Shape", |ui| {
                ui.label(RichText::new("Click a shape in the view or the list to edit it.").color(TEXT_DIM));
            });
            return;
        };
        let (mut duplicate, mut delete) = (false, false);
        let mut texture_error = None;
        panel(ui, "Shape", |ui| {
            let s = &mut self.project.shapes[i];
            ui.add(egui::TextEdit::singleline(&mut s.name).desired_width(f32::INFINITY));
            ui.horizontal(|ui| {
                ui.label(RichText::new("Kind").color(TEXT_DIM));
                match &s.model {
                    Some(model) if s.kind == Kind::Imported => {
                        ui.label(format!("Imported model, {} triangles", model.indices.len() / 3));
                    }
                    _ => {
                        egui::ComboBox::from_id_salt("shape-kind").selected_text(s.kind.label()).show_ui(ui, |ui| {
                            for k in Kind::ALL {
                                changed |= ui.selectable_value(&mut s.kind, k, k.label()).changed();
                            }
                        });
                    }
                }
            });
            for (label, values, speed, names) in [
                ("Position (cm)", &mut s.position, 0.5, ["fwd", "right", "up"]),
                ("Turn (degrees)", &mut s.rotation, 1.0, ["roll", "pitch", "yaw"]),
                ("Size (cm)", &mut s.size, 0.5, ["depth", "width", "height"]),
            ] {
                ui.label(RichText::new(label).color(TEXT_DIM).size(12.0));
                ui.horizontal(|ui| {
                    for (v, n) in values.iter_mut().zip(names) {
                        changed |= ui.add(egui::DragValue::new(v).speed(speed).prefix(format!("{n} ")).max_decimals(1)).changed();
                    }
                });
            }
            if let (true, Some(skeleton)) = (self.project.rig, self.skeleton.as_ref()) {
                let nearest = format!("Nearest ({})", skeleton.names[skeleton.nearest(s.position)]);
                ui.horizontal(|ui| {
                    ui.label(RichText::new("Follows").color(TEXT_DIM));
                    egui::ComboBox::from_id_salt("shape-bone").selected_text(s.bone.clone().unwrap_or_else(|| nearest.clone())).show_ui(ui, |ui| {
                        changed |= ui.selectable_value(&mut s.bone, None, nearest.as_str()).changed();
                        for &b in skeleton.main() {
                            let name = skeleton.names[b].clone();
                            changed |= ui.selectable_value(&mut s.bone, Some(name.clone()), name).changed();
                        }
                    });
                });
            }
            changed |= ui.add(egui::Slider::new(&mut s.taper, 0.0..=2.0).text("taper (top width)")).changed();
            if matches!(s.kind, Kind::Box | Kind::Cylinder | Kind::Wedge | Kind::Cone) {
                changed |= ui.add(egui::Slider::new(&mut s.round, 0.0..=0.5).text("roundness")).on_hover_text("Rounds the edges and corners, and shades smoothly over them. 0 is sharp.").changed();
            }
            if s.kind.round() {
                changed |= ui.add(egui::Slider::new(&mut s.segments, 6..=48).text("smoothness")).changed();
            }
            ui.horizontal(|ui| {
                changed |= ui.color_edit_button_srgb(&mut s.color).changed();
                changed |= ui.checkbox(&mut s.glow, "Glow").changed();
                if self.project.rig {
                    changed |= ui.checkbox(&mut s.bend, "Bends").on_hover_text("Bends at the joints with the next bone. Off for stiff things: a sword, a helmet.").changed();
                }
                changed |= ui.checkbox(&mut s.mirror, "Both sides").on_hover_text("Also draws it reflected left to right, as for arms and legs.").changed();
            });
            ui.horizontal(|ui| {
                ui.label(RichText::new("Texture").color(TEXT_DIM));
                if ui.button("Choose...").on_hover_text("A PNG or JPEG, up to 1024 a side (bigger is scaled down). The colour above tints it; white shows it as it is.").clicked() {
                    if let Some(path) = rfd::FileDialog::new().add_filter("Picture", &["png", "jpg", "jpeg"]).pick_file() {
                        match std::fs::read(&path).map_err(|e| e.to_string()).and_then(|d| Texture::decode(&d)) {
                            Ok(tex) => {
                                // Shown as it is: a coloured shape would tint the picture.
                                s.color = [255, 255, 255];
                                s.texture = Some(std::sync::Arc::new(tex));
                                changed = true;
                            }
                            Err(e) => texture_error = Some(e),
                        }
                    }
                }
                if let Some(tex) = &s.texture {
                    ui.label(RichText::new(format!("{}x{}", tex.image.w, tex.image.h)).color(TEXT_DIM).size(12.0));
                    if ui.small_button("Clear").clicked() {
                        s.texture = None;
                        changed = true;
                    }
                }
            });
            ui.horizontal(|ui| {
                duplicate = ui.button("Duplicate").on_hover_text("Ctrl+D").clicked();
                delete = ui.button(RichText::new("Delete").color(DANGER)).on_hover_text("Delete key").clicked();
            });
        });
        if duplicate {
            self.duplicate();
        }
        if delete {
            self.delete();
        }
        if let Some(e) = texture_error {
            self.texture_status = Some(e);
        }
        if changed {
            self.stale = true;
        }
    }

    /// Reads the player skeleton from a build's paks; a model nobody has touched yet becomes the body on that skeleton.
    fn open_paks(&mut self, folder: &std::path::Path, status: &mut String) {
        let paks = match crate::paks::Paks::open(folder) {
            Ok(p) => p,
            Err(e) => {
                *status = e;
                return;
            }
        };
        let Some(skeleton) = crate::rig::Skeleton::read(&paks) else {
            *status = "That build has no player skeleton the Model Maker can read.".into();
            return;
        };
        if self.project.shapes == body() {
            self.project.shapes = crate::rig::fitted_body(&skeleton);
            self.committed = self.project.shapes.clone();
            self.project.rig = true;
        }
        self.guide_shapes = crate::rig::fitted_body(&skeleton);
        self.guide_meshes = self.guide_shapes.iter().map(mesh).collect();
        self.skeleton = Some(skeleton);
        self.paks = Some(paks);
        // Rebuild the bindings with the new skeleton.
        self.meshes.clear();
        self.stale = true;
        // Screenshot runs (`RETRORA_CREATOR_POSE=Jog`) start rigged as the knight, in that pose.
        if let Ok(label) = std::env::var("RETRORA_CREATOR_POSE") {
            if let Some(i) = crate::rig::POSES.iter().position(|(l, _)| l.eq_ignore_ascii_case(&label)) {
                // `RETRORA_CREATOR_PRESET=ronin` for the Nightglass Ronin; the knight otherwise.
                let preset = std::env::var("RETRORA_CREATOR_PRESET").unwrap_or_default().to_ascii_lowercase();
                let ronin_wanted = !preset.is_empty();
                self.project.shapes = match preset.as_str() {
                    "ronin" => ronin(self.skeleton.as_ref()),
                    "coldblock" => cold_block(self.skeleton.as_ref()),
                    "pixelpal" => pixel_pal(self.skeleton.as_ref()),
                    "pilot" => star_pilot(self.skeleton.as_ref()),
                    "pickaxe" => pickaxe(),
                    "glider" => glider(),
                    "backpack" => back_bling(),
                    _ => knight(self.skeleton.as_ref()),
                };
                if matches!(preset.as_str(), "pickaxe" | "glider" | "backpack") {
                    self.project.kind = preset.clone();
                    self.last_kind = preset.clone();
                    self.camera.target = [0.0, 0.0, if preset == "glider" { 150.0 } else { 100.0 }];
                    self.camera.reach = if preset == "glider" { 150.0 } else { 110.0 };
                    // A back bling is seen from behind, over the shoulder.
                    if preset == "backpack" {
                        self.camera.yaw = std::f32::consts::PI - 0.6;
                    }
                }
                // `RETRORA_CREATOR_IMPORT=<file>`: that model instead, fitted to the player and stood on the floor.
                if let Some(parts) = std::env::var_os("RETRORA_CREATOR_IMPORT").and_then(|f| crate::import::read(std::path::Path::new(&f)).ok()) {
                    self.project.shapes = shapes_from(&parts, true, true);
                }
                self.committed = self.project.shapes.clone();
                self.project.rig = space(&self.project.kind) == Space::Worn;
                self.set_pose(i + 1, status);
                self.time = 0.4;
                self.playing = false;
                // A preset is shown as it looks; the knight with its bones.
                self.show_bones = !ronin_wanted;
                if let Some(smooth) = std::env::var("RETRORA_CREATOR_SMOOTH").ok().and_then(|v| v.parse().ok()) {
                    // Comparing smoothing: the legs from the side, no bones.
                    self.project.smooth = smooth;
                    self.show_bones = false;
                    self.camera = Camera { yaw: -std::f32::consts::FRAC_PI_2, pitch: 0.0, reach: 62.0, target: [0.0, 0.0, 55.0] };
                }
            }
        }
    }

    /// The skeleton, when the model is rigged to it.
    fn rig(&self) -> Option<&crate::rig::Skeleton> {
        self.skeleton.as_ref().filter(|_| self.project.rig)
    }

    /// The skeleton and the joint smoothing, for the glTF.
    fn rigging(&self) -> Option<(&crate::rig::Skeleton, f32)> {
        self.rig().map(|s| (s, self.project.smooth))
    }

    fn set_pose(&mut self, pose: usize, status: &mut String) {
        self.pose = pose;
        self.time = 0.0;
        self.stale = true;
        let Some(&(label, path)) = pose.checked_sub(1).and_then(|i| crate::rig::POSES.get(i)) else { return };
        if !self.anims.contains_key(path) {
            let anim = self.paks.as_ref().and_then(|p| p.package(path)).and_then(|pkg| retrora_web::anim::read(&pkg));
            if anim.is_none() {
                *status = format!("{label} could not be read from this build.");
            }
            self.anims.insert(path, anim);
        }
    }

    /// The bones in the chosen pose at the current time, when the model is rigged and posed, or is a pickaxe or glider shown on the
    /// player.
    fn current_pose(&self) -> Option<Vec<retrora_web::pose::Joint>> {
        let held = space(&self.project.kind) != Space::Worn && self.on_player;
        let skeleton = if held { self.skeleton.as_ref()? } else { self.rig()? };
        let (_, path) = crate::rig::POSES.get(self.pose.checked_sub(1)?)?;
        let anim = self.anims.get(path)?.as_ref()?;
        Some(skeleton.pose(anim, self.time % anim.length.max(0.01)))
    }

    fn rig_panel(&mut self, ui: &mut egui::Ui, status: &mut String) {
        let mut pick_folder = false;
        let mut new_pose = None;
        panel(ui, "Rig", |ui| {
            let Some(skeleton) = self.skeleton.as_ref() else {
                ui.label(RichText::new("Rigging reads the player skeleton from the 1.8.1 build you installed with Retrora. Nothing is copied out of it.").color(TEXT_DIM));
                pick_folder = ui.button("Choose the build's folder...").clicked();
                return;
            };
            let item = space(&self.project.kind);
            if item == Space::Worn {
                if ui.checkbox(&mut self.project.rig, "Follow the game's player skeleton").changed() {
                    self.stale = true;
                }
                if !self.project.rig {
                    ui.label(RichText::new("Off: the model is one still piece. On: each shape follows a bone, so it moves with the game's animations.").color(TEXT_DIM).size(12.0));
                    return;
                }
            } else {
                let label = match item {
                    Space::Hand => "Show it in the player's hand",
                    Space::Glider => "Show it over the player, gliding",
                    _ => "Show it on the player's back",
                };
                if ui.checkbox(&mut self.on_player, label).changed() {
                    self.stale = true;
                }
                ui.label(RichText::new(match item {
                    Space::Hand => "Make it upright: the hand holds it at the middle of the view (0, 0, 0), the handle runs up, the head points forward.",
                    Space::Glider => "Make it upright: the hands hold the bar at 25 cm either side of the middle (0, 0, 0), the wing above.",
                    _ => "The middle of the view (0, 0, 0) is inside the chest; the back is about 12 cm behind it. Build behind that, facing back.",
                }).color(TEXT_DIM).size(12.0));
                if !self.on_player {
                    return;
                }
            }
            ui.horizontal(|ui| {
                ui.label(RichText::new("Pose").color(TEXT_DIM));
                let current = self.pose.checked_sub(1).and_then(|i| crate::rig::POSES.get(i)).map_or("Rest", |p| p.0);
                egui::ComboBox::from_id_salt("model-pose").selected_text(current).show_ui(ui, |ui| {
                    if ui.selectable_label(self.pose == 0, "Rest").clicked() {
                        new_pose = Some(0);
                    }
                    for (i, (label, _)) in crate::rig::POSES.iter().enumerate() {
                        if ui.selectable_label(self.pose == i + 1, *label).clicked() {
                            new_pose = Some(i + 1);
                        }
                    }
                });
                if self.pose > 0 && ui.small_button(if self.playing { "Pause" } else { "Play" }).clicked() {
                    self.playing = !self.playing;
                    self.stale = true;
                }
            });
            if item == Space::Worn && ui.add(egui::Slider::new(&mut self.project.smooth, 0.0..=20.0).text("cm joint smoothing")).on_hover_text("How far from each elbow, knee, shoulder and hip a shape blends into the next bone. 0: rigid.").changed() {
                // The bindings rebuild with the meshes.
                self.meshes.clear();
                self.stale = true;
            }
            if ui.checkbox(&mut self.show_bones, "Show the bones").changed() {
                self.stale = true;
            }
            ui.label(RichText::new(format!("{} bones. Each shape follows the nearest one; choose another under Shape. \"Both sides\" shapes follow the other side's bone for their copy.", skeleton.main().len())).color(TEXT_DIM).size(12.0));
        });
        if let Some(pose) = new_pose {
            self.set_pose(pose, status);
        }
        if pick_folder {
            if let Some(folder) = rfd::FileDialog::new().set_title("The 1.8.1 build folder").pick_folder() {
                match crate::paks::paks_beside(&folder) {
                    Some(paks) => {
                        self.open_paks(&paks, status);
                        if self.skeleton.is_some() {
                            *status = "Read the player skeleton.".into();
                        }
                    }
                    None => *status = "That folder has no FortniteGame\\Content\\Paks.".into(),
                }
            }
        }
    }

    fn save(&mut self, ui: &mut egui::Ui, status: &mut String) {
        let mut undo = false;
        panel(ui, "Project", |ui| {
            ui.horizontal(|ui| {
                if ui.button("Open...").clicked() {
                    if let Some(path) = rfd::FileDialog::new().add_filter("Model", &["json"]).pick_file() {
                        match std::fs::read_to_string(&path).map_err(|e| e.to_string()).and_then(|t| serde_json::from_str::<Project>(&t).map_err(|e| format!("That is not a model: {e}"))) {
                            Ok(p) if p.format == PROJECT_FORMAT => {
                                self.project = p;
                                self.selected = None;
                                self.stale = true;
                                *status = format!("Opened {}.", path.display());
                                self.path = Some(path);
                            }
                            Ok(p) => *status = format!("That model is format {}; this app reads {PROJECT_FORMAT}.", p.format),
                            Err(e) => *status = e,
                        }
                    }
                }
                if ui.button("Save...").clicked() {
                    let suggested = format!("{}.rmodel.json", file_stem(&self.project.name));
                    let mut dialog = rfd::FileDialog::new().add_filter("Model", &["json"]).set_file_name(suggested);
                    if let Some(dir) = self.path.as_ref().and_then(|p| p.parent()) {
                        dialog = dialog.set_directory(dir);
                    }
                    if let Some(path) = dialog.save_file() {
                        match serde_json::to_string_pretty(&self.project).map_err(|e| e.to_string()).and_then(|t| std::fs::write(&path, t).map_err(|e| e.to_string())) {
                            Ok(()) => {
                                *status = format!("Saved {}.", path.display());
                                self.path = Some(path);
                            }
                            Err(e) => *status = format!("Could not save: {e}"),
                        }
                    }
                }
                if ui.button("Export .glb...").on_hover_text("For Blender and other 3D tools").clicked() {
                    match glb(&self.project.name, &self.project.shapes, self.rigging()) {
                        Ok(data) => {
                            if let Some(path) = rfd::FileDialog::new().add_filter("glTF", &["glb"]).set_file_name(format!("{}.glb", file_stem(&self.project.name))).save_file() {
                                *status = match std::fs::write(&path, data) {
                                    Ok(()) => format!("Exported {}.", path.display()),
                                    Err(e) => format!("Could not save: {e}"),
                                };
                            }
                        }
                        Err(e) => *status = e,
                    }
                }
            });
            undo = ui.add_enabled(!self.undo.is_empty(), egui::Button::new("Undo")).on_hover_text("Ctrl+Z").clicked();
        });
        if undo {
            self.undo_step(status);
        }
        panel(ui, "Save as a pack", |ui| {
            ui.horizontal(|ui| {
                ui.label(RichText::new("Name").color(TEXT_DIM));
                ui.add(egui::TextEdit::singleline(&mut self.project.name).desired_width(200.0));
            });
            ui.horizontal(|ui| {
                ui.label(RichText::new("Kind").color(TEXT_DIM));
                egui::ComboBox::from_id_salt("model-kind").selected_text(&self.project.kind).show_ui(ui, |ui| {
                    for k in MODEL_KINDS {
                        ui.selectable_value(&mut self.project.kind, k.to_string(), k);
                    }
                });
                ui.label(RichText::new("Rarity").color(TEXT_DIM));
                egui::ComboBox::from_id_salt("model-rarity").selected_text(&self.rarity).show_ui(ui, |ui| {
                    for r in pack::RARITIES {
                        ui.selectable_value(&mut self.rarity, r.to_string(), r);
                    }
                });
            });
            ui.add(egui::TextEdit::multiline(&mut self.description).hint_text("Description (optional)").desired_rows(2).desired_width(f32::INFINITY));
            ui.label(RichText::new("The pack carries the model as glTF. Games that cannot draw it yet show the base item instead.").color(TEXT_DIM).size(12.0));
            let mut problems = Vec::new();
            if self.project.shapes.is_empty() {
                problems.push("Add a shape first.");
            }
            if self.project.name.trim().is_empty() || self.project.name.chars().count() > 40 {
                problems.push("The name needs 1 to 40 characters.");
            }
            if self.description.chars().count() > 200 {
                problems.push("The description is at most 200 characters.");
            }
            for p in &problems {
                ui.label(RichText::new(*p).color(DANGER));
            }
            if problems.is_empty() {
                ui.label(RichText::new("Ready.").color(OK));
            }
            if ui.add_enabled(problems.is_empty(), egui::Button::new(RichText::new("Save model pack...").strong()).fill(ACCENT)).clicked() {
                let icon = render(&self.meshes, None, None, &self.camera, 256).image;
                match pack_files(&self.project, self.rigging(), &self.description, &self.rarity, &icon) {
                    Ok((meta, files)) => {
                        if let Some(path) = rfd::FileDialog::new().add_filter("Retrora pack", &["zip"]).set_file_name(format!("{}.zip", file_stem(&meta.name))).save_file() {
                            *status = match pack::write(&path, &meta, &files) {
                                Ok(()) => format!("Saved {}. Upload it at admin.retrora.org > Cosmetics.", path.display()),
                                Err(e) => e,
                            };
                        }
                    }
                    Err(e) => *status = e,
                }
            }
        });
    }
}

pub fn file_stem(name: &str) -> String {
    let s: String = name.chars().filter(|c| c.is_alphanumeric()).collect();
    if s.is_empty() { "Model".into() } else { s }
}

pub fn panel(ui: &mut egui::Ui, title: &str, body: impl FnOnce(&mut egui::Ui)) {
    egui::Frame::new().fill(SURFACE).stroke(egui::Stroke::new(1.0, OUTLINE)).inner_margin(12.0).show(ui, |ui| {
        ui.set_width(ui.available_width());
        ui.label(RichText::new(title).size(16.0).strong());
        ui.add_space(4.0);
        body(ui);
    });
    ui.add_space(8.0);
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The signed volume of a closed mesh: positive when every triangle faces out.
    fn volume(m: &Mesh) -> f32 {
        m.indices.chunks_exact(3).map(|t| dot(m.positions[t[0] as usize], cross(m.positions[t[1] as usize], m.positions[t[2] as usize])) / 6.0).sum()
    }

    #[test]
    fn every_shape_faces_out_even_mirrored_turned_or_flipped() {
        for kind in Kind::ALL {
            for shape in [
                Shape::new(kind, "a", [0.0, 0.0, 0.0], [10.0, 10.0, 10.0], [0, 0, 0]),
                Shape::new(kind, "b", [3.0, 20.0, 5.0], [8.0, 12.0, 20.0], [0, 0, 0]).turned([30.0, -40.0, 70.0]).tapered(0.5).mirrored(),
                Shape::new(kind, "c", [0.0, 0.0, 0.0], [-10.0, 10.0, 10.0], [0, 0, 0]),
            ] {
                let m = mesh(&shape);
                assert!(volume(&m) > 0.0, "{kind:?} {} is inside out: {}", shape.name, volume(&m));
                assert_eq!(m.positions.len(), m.normals.len());
            }
        }
        // A 10 cm cube is 1000 cm³, twice that mirrored.
        let cube = mesh(&Shape::new(Kind::Box, "c", [0.0, 30.0, 0.0], [10.0, 10.0, 10.0], [0, 0, 0]).mirrored());
        assert!((volume(&cube) - 2000.0).abs() < 1.0, "{}", volume(&cube));
    }

    #[test]
    fn the_body_stands_on_the_floor_at_player_height() {
        let meshes: Vec<Mesh> = body().iter().map(mesh).collect();
        let z = meshes.iter().flat_map(|m| m.positions.iter().map(|p| p[2]));
        let (low, high) = z.fold((f32::MAX, f32::MIN), |(l, h), z| (l.min(z), h.max(z)));
        assert!(low.abs() < 1.0 && (170.0..190.0).contains(&high), "{low} to {high}");
    }

    #[test]
    fn the_view_draws_and_picks_the_shape_in_the_middle() {
        let shapes: Vec<(Shape, Mesh)> = knight(None).into_iter().map(|s| { let m = mesh(&s); (s, m) }).collect();
        let camera = Camera { yaw: 0.0, pitch: 0.0, reach: 110.0, target: [0.0, 0.0, 126.0] };
        let frame = render(&shapes, Some(&[]), None, &camera, 128);
        let id = frame.ids[64 * 128 + 64];
        assert!(id >= 0 && shapes[id as usize].0.name.contains("Breastplate"), "{id}");
        assert!(frame.image.rgba.chunks_exact(4).filter(|p| p[3] == 255).count() > 128 * 128 / 10);
    }

    #[test]
    fn the_glb_is_valid_and_the_pack_passes_the_servers_checks() {
        let project = Project { format: PROJECT_FORMAT, name: "Knight".into(), kind: "outfit".into(), rig: false, smooth: smooth(), shapes: knight(None) };
        let data = glb(&project.name, &project.shapes, None).unwrap();
        assert_eq!(&data[..4], b"glTF");
        assert_eq!(u32::from_le_bytes(data[8..12].try_into().unwrap()) as usize, data.len());
        let json_len = u32::from_le_bytes(data[12..16].try_into().unwrap()) as usize;
        let json: serde_json::Value = serde_json::from_slice(&data[20..20 + json_len]).unwrap();
        assert_eq!(json["meshes"].as_array().unwrap().len(), project.shapes.len());
        let bin_len = u32::from_le_bytes(data[20 + json_len..24 + json_len].try_into().unwrap()) as usize;
        assert_eq!(json["buffers"][0]["byteLength"].as_u64().unwrap() as usize, bin_len);
        for view in json["bufferViews"].as_array().unwrap() {
            assert!(view["byteOffset"].as_u64().unwrap() + view["byteLength"].as_u64().unwrap() <= bin_len as u64);
        }
        let icon = Image::solid(64, 64, [0, 0, 0, 0]);
        let (meta, files) = pack_files(&project, None, "", "epic", &icon).unwrap();
        assert!(pack::check(&meta, &files).is_empty(), "{:?}", pack::check(&meta, &files));
        let back: Project = serde_json::from_str(&serde_json::to_string(&project).unwrap()).unwrap();
        assert_eq!(back, project);
    }

    #[test]
    fn an_imported_model_keeps_its_shape_through_a_project_save() {
        let parts = crate::import::gltf(&glb("Knight", &knight(None), None).unwrap(), None).unwrap();
        let shapes = shapes_from(&parts, true, true);
        assert_eq!(shapes.len(), knight(None).len());
        let meshes: Vec<Mesh> = shapes.iter().map(mesh).collect();
        let (low, high) = meshes.iter().flat_map(|m| m.positions.iter().map(|p| p[2])).fold((f32::MAX, f32::MIN), |(l, h), z| (l.min(z), h.max(z)));
        assert!(low.abs() < 0.01 && (high - 180.0).abs() < 0.01, "fitted to the floor and 180 cm: {low}..{high}");
        let project = Project { format: PROJECT_FORMAT, name: "Imported".into(), kind: "outfit".into(), rig: false, smooth: smooth(), shapes };
        let back: Project = serde_json::from_str(&serde_json::to_string(&project).unwrap()).unwrap();
        assert_eq!(back, project);
        let again: Vec<Mesh> = back.shapes.iter().map(mesh).collect();
        assert_eq!(again[3].positions, meshes[3].positions);
    }

    #[test]
    fn the_ronin_is_rigged_whole_and_makes_a_valid_pack() {
        let skeleton = crate::rig::tests::skeleton();
        let shapes = ronin(Some(&skeleton));
        for s in &shapes {
            assert!(s.size.iter().all(|&v| v > 0.0) && s.position.iter().all(|v| v.is_finite()), "{}", s.name);
            assert!(!mesh(s).indices.is_empty(), "{} has no triangles", s.name);
        }
        let hilt = shapes.iter().find(|s| s.name == "Hilt").unwrap();
        assert!(!hilt.bend);
        assert_eq!(skeleton.names[crate::rig::bones_of(&skeleton, hilt).0], "pelvis");
        assert!(hilt.position[1] < 0.0 && hilt.position[0] > 0.0, "worn on the left, hilt forward: {:?}", hilt.position);
        let tail = shapes.iter().find(|s| s.name == "Coat tail").unwrap();
        let (own, other) = crate::rig::bones_of(&skeleton, tail);
        assert_eq!((skeleton.names[own].as_str(), skeleton.names[other].as_str()), ("thigh_r", "thigh_l"));
        let project = Project { format: PROJECT_FORMAT, name: "Nightglass Ronin".into(), kind: "outfit".into(), rig: true, smooth: smooth(), shapes };
        let (meta, files) = pack_files(&project, Some((&skeleton, 8.0)), "", "epic", &Image::solid(64, 64, [0, 0, 0, 0])).unwrap();
        assert!(pack::check(&meta, &files).is_empty(), "{:?}", pack::check(&meta, &files));
    }

    /// Writes the Nightglass Ronin as a project and an upload-ready pack, rigged to this PC's 1.8.1 skeleton, into
    /// `RETRORA_CREATOR_OUT` (a folder).
    #[test]
    #[ignore]
    fn write_the_ronin() {
        let Some(out) = std::env::var_os("RETRORA_CREATOR_OUT") else { return };
        let out = std::path::PathBuf::from(out);
        let paks = crate::paks::Paks::open(&crate::paks::find_181().expect("an installed 1.8.1")).unwrap();
        let skeleton = crate::rig::Skeleton::read(&paks).unwrap();
        let project = Project { format: PROJECT_FORMAT, name: "Nightglass Ronin".into(), kind: "outfit".into(), rig: true, smooth: smooth(), shapes: ronin(Some(&skeleton)) };
        let meshes: Vec<(Shape, Mesh)> = project.shapes.iter().map(|s| (s.clone(), mesh(s))).collect();
        let icon = render(&meshes, None, None, &Camera { yaw: 0.45, pitch: -0.1, reach: 105.0, target: [0.0, 0.0, 100.0] }, 256).image;
        let description = "A wandering blade of the night. Charcoal coat, teal glass edge.";
        let (meta, files) = pack_files(&project, Some((&skeleton, project.smooth)), description, "epic", &icon).unwrap();
        std::fs::create_dir_all(&out).unwrap();
        pack::write(&out.join("NightglassRonin.zip"), &meta, &files).unwrap();
        std::fs::write(out.join("NightglassRonin.rmodel.json"), serde_json::to_string_pretty(&project).unwrap()).unwrap();
        std::fs::write(out.join("NightglassRonin-icon.png"), icon.png().unwrap()).unwrap();
        std::fs::write(out.join("NightglassRonin.glb"), &files.iter().find(|f| f.0 == "model.glb").unwrap().1).unwrap();
    }

    /// A 2x2 picture: red, green / blue, white.
    fn checker() -> Texture {
        Texture::new(Image { w: 2, h: 2, rgba: vec![255, 0, 0, 255, 0, 255, 0, 255, 0, 0, 255, 255, 255, 255, 255, 255] })
    }

    #[test]
    fn a_textured_box_shows_its_picture_on_its_front() {
        // Seen from the front, a box's front face shows the picture upright: red top left, white bottom right.
        let shape = Shape { texture: Some(std::sync::Arc::new(checker())), glow: true, ..Shape::new(Kind::Box, "Crate", [0.0, 0.0, 0.0], [20.0, 40.0, 40.0], [255, 255, 255]) };
        let shapes = vec![(shape.clone(), mesh(&shape))];
        let frame = render(&shapes, None, None, &Camera { yaw: 0.0, pitch: 0.0, reach: 30.0, target: [0.0; 3] }, 64);
        let at = |x, y| frame.image.at(x, y);
        let (top_left, bottom_right) = (at(18, 18), at(45, 45));
        assert!(top_left[0] > 200 && top_left[1] < 60 && top_left[2] < 60, "red: {top_left:?}");
        assert!(bottom_right.iter().take(3).all(|&c| c > 200), "white: {bottom_right:?}");
        // Every shape has a coordinate for every vertex.
        for kind in Kind::ALL {
            let m = mesh(&Shape::new(kind, "x", [0.0; 3], [10.0; 3], [0, 0, 0]).mirrored());
            assert_eq!(m.uvs.len(), m.positions.len(), "{kind:?}");
        }
    }

    #[test]
    fn a_texture_goes_out_in_the_glb_and_comes_back() {
        let shape = Shape { texture: Some(std::sync::Arc::new(checker())), ..Shape::new(Kind::Box, "Crate", [10.0, 0.0, 20.0], [20.0, 20.0, 20.0], [255, 255, 255]) };
        let data = glb("Crate", &[shape.clone()], None).unwrap();
        let json_len = u32::from_le_bytes(data[12..16].try_into().unwrap()) as usize;
        let json: serde_json::Value = serde_json::from_slice(&data[20..20 + json_len]).unwrap();
        assert_eq!(json["images"][0]["mimeType"], "image/png");
        assert!(json["meshes"][0]["primitives"][0]["attributes"]["TEXCOORD_0"].is_u64());
        let parts = crate::import::gltf(&data, None).unwrap();
        let back = parts[0].texture.as_ref().expect("the picture came back");
        assert_eq!(back, &checker().image);
        assert_eq!(parts[0].uvs.len(), parts[0].positions.len());
        assert_eq!(parts[0].color, [255, 255, 255]);
        // And it survives a project save, as a PNG inside the JSON.
        let project = Project { format: PROJECT_FORMAT, name: "Crate".into(), kind: "outfit".into(), rig: false, smooth: smooth(), shapes: shapes_from(&parts, false, false) };
        let text = serde_json::to_string(&project).unwrap();
        let again: Project = serde_json::from_str(&text).unwrap();
        assert_eq!(again.shapes[0].texture.as_ref().unwrap().image, checker().image);
    }

    #[test]
    fn a_back_bling_hangs_behind_the_chest_and_makes_a_valid_pack() {
        let s = crate::rig::tests::skeleton();
        // No socket in the small skeleton: it hangs from the top spine bone it has.
        let at = crate::rig::back(&s, &s.rest).unwrap();
        let shapes = back_bling();
        let satchel = shapes.iter().find(|x| x.name == "Satchel").unwrap();
        let placed = crate::rig::placed(&mesh(satchel), at);
        let spine = s.at("spine_04").unwrap();
        assert!(placed.positions.iter().all(|p| p[0] < spine[0] - 10.0), "the satchel is behind the back");
        let project = Project { format: PROJECT_FORMAT, name: "Lantern Pack".into(), kind: "backpack".into(), rig: false, smooth: smooth(), shapes };
        let (meta, files) = pack_files(&project, None, "", "rare", &Image::solid(64, 64, [0, 0, 0, 0])).unwrap();
        assert_eq!(meta.base, "AthenaBackpack:BID_001_BlueSquire");
        assert!(pack::check(&meta, &files).is_empty(), "{:?}", pack::check(&meta, &files));
    }

    /// Needs an installed 1.8.1: a real outfit comes in as textured parts with the game's weights, a head swap replaces only the
    /// head, it bends with the skeleton, and it packs.
    #[test]
    #[ignore]
    fn a_real_outfit_loads_swaps_and_packs() {
        let paks = crate::paks::Paks::open(&crate::paks::find_181().expect("an installed 1.8.1")).unwrap();
        let skeleton = crate::rig::Skeleton::read(&paks).unwrap();
        let all = crate::skin::outfits();
        let first = all.iter().find(|o| o.template.ends_with("CID_005_Athena_Commando_M_Default")).or(all.first()).unwrap();
        let mut shapes = real_outfit(&crate::skin::load(&paks, first).unwrap());
        assert!(shapes.iter().any(|s| real_category(s) == Some("Body")));
        assert!(shapes.iter().filter(|s| real_category(s) == Some("Hat")).all(|s| s.bone.as_deref() == Some("head") && !s.bend), "hats ride the head");
        assert!(shapes.iter().all(|s| s.model.as_ref().unwrap().skin.len() == s.model.as_ref().unwrap().positions.len()), "the game's weights came along");
        let height = shapes.iter().map(|s| s.position[2] + s.size[2] / 2.0).fold(0.0, f32::max);
        assert!((150.0..210.0).contains(&height), "stands at player height: {height}");
        // Each bound vertex follows a real bone with weights that add to 1.
        for s in &shapes {
            let m = mesh(s);
            for b in crate::rig::bindings(&skeleton, s, &m, 8.0) {
                assert!((b.weights.iter().sum::<f32>() - 1.0).abs() < 1e-3);
            }
        }
        let other = all.iter().find(|o| o.name != first.name && o.meshes.iter().any(|m| m.to_ascii_lowercase().contains("head"))).unwrap();
        let theirs = real_outfit(&crate::skin::load(&paks, other).unwrap());
        shapes.retain(|s| real_category(s) != Some("Head"));
        shapes.extend(theirs.into_iter().filter(|s| real_category(s) == Some("Head")));
        if let Some(out) = std::env::var_os("RETRORA_CREATOR_OUT") {
            let out = std::path::PathBuf::from(out);
            let still = render(&shapes.iter().map(|s| (s.clone(), mesh(s))).collect::<Vec<_>>(), None, None, &Camera { yaw: 0.45, pitch: -0.1, reach: 105.0, target: [0.0, 0.0, 95.0] }, 384).image;
            std::fs::write(out.join("RealMix-still.png"), still.png().unwrap()).unwrap();
            let posed = crate::emote::shop_icon(&crate::emote::hop(), &skeleton, shapes.clone(), 8.0, 0.25, "rare");
            std::fs::write(out.join("RealMix-hoppin.png"), posed.png().unwrap()).unwrap();
        }
        let project = Project { format: PROJECT_FORMAT, name: "Mix".into(), kind: "outfit".into(), rig: true, smooth: smooth(), shapes };
        let (meta, files) = pack_files(&project, Some((&skeleton, 8.0)), "", "rare", &Image::solid(8, 8, [0, 0, 0, 0])).unwrap();
        assert!(pack::check(&meta, &files).is_empty());
    }

    #[test]
    fn fitting_an_import_stands_it_where_the_player_stands() {
        let skeleton = crate::rig::tests::skeleton();
        let mut shapes = vec![Shape::new(Kind::Box, "Giant", [500.0, 300.0, 900.0], [80.0, 80.0, 800.0], [0, 0, 0])];
        fit_to_skeleton(&mut shapes, &skeleton);
        let m = mesh(&shapes[0]);
        let lo = m.positions.iter().map(|p| p[2]).fold(f32::MAX, f32::min);
        let hi = m.positions.iter().map(|p| p[2]).fold(f32::MIN, f32::max);
        assert!(lo.abs() < 0.01, "feet on the floor: {lo}");
        assert!((hi - (skeleton.at("head").unwrap()[2] + 16.0)).abs() < 0.1, "top of the head: {hi}");
        let pelvis = skeleton.at("pelvis").unwrap();
        assert!((shapes[0].position[0] - pelvis[0]).abs() < 0.01 && (shapes[0].position[1] - pelvis[1]).abs() < 0.01);
    }

    #[test]
    fn starfall_pilot_is_rigged_whole_and_makes_a_valid_pack() {
        let skeleton = crate::rig::tests::skeleton();
        let shapes = star_pilot(Some(&skeleton));
        for s in &shapes {
            assert!(s.size.iter().all(|&v| v > 0.0), "{}", s.name);
            assert!(!mesh(s).indices.is_empty(), "{} has no triangles", s.name);
        }
        for name in ["Hair back", "Bangs", "Visor bar", "Earpiece", "Boot", "Suit panel"] {
            assert!(shapes.iter().any(|s| s.name == name), "{name}");
        }
        let hair = shapes.iter().find(|s| s.name == "Hair back").unwrap();
        assert_eq!(skeleton.names[crate::rig::bones_of(&skeleton, hair).0], "head", "the hair stays with the head");
        assert!(shapes.iter().find(|s| s.name == "Visor bar").unwrap().glow);
        let project = Project { format: PROJECT_FORMAT, name: "Starfall Pilot".into(), kind: "outfit".into(), rig: true, smooth: smooth(), shapes };
        let (meta, files) = pack_files(&project, Some((&skeleton, 8.0)), "", "epic", &Image::solid(64, 64, [0, 0, 0, 0])).unwrap();
        assert!(pack::check(&meta, &files).is_empty(), "{:?}", pack::check(&meta, &files));
    }

    #[test]
    fn pixel_pal_is_blocky_textured_rigid_and_packs() {
        let skeleton = crate::rig::tests::skeleton();
        let shapes = pixel_pal(Some(&skeleton));
        assert!(shapes.iter().all(|s| s.kind == Kind::Box && !s.bend), "all blocks, all rigid");
        let face = shapes.iter().find(|s| s.name == "Face").unwrap();
        let tex = face.texture.as_ref().unwrap();
        assert_eq!((tex.image.w, tex.image.h), (8, 8));
        // Row 4 holds the eyes: white then green on each side.
        assert!(tex.image.at(1, 3)[0] > 230 && tex.image.at(2, 3)[1] > 140 && tex.image.at(2, 3)[0] < 90);
        assert_eq!(skeleton.names[crate::rig::bones_of(&skeleton, face).0], "head");
        let thigh = shapes.iter().find(|s| s.name == "Thigh").unwrap();
        assert_eq!(skeleton.names[crate::rig::bones_of(&skeleton, thigh).1], "thigh_l", "the other leg follows the other thigh");
        let project = Project { format: PROJECT_FORMAT, name: "Pixel Pal".into(), kind: "outfit".into(), rig: true, smooth: smooth(), shapes };
        let (meta, files) = pack_files(&project, Some((&skeleton, 8.0)), "", "rare", &Image::solid(64, 64, [0, 0, 0, 0])).unwrap();
        assert!(pack::check(&meta, &files).is_empty(), "{:?}", pack::check(&meta, &files));
    }

    /// Writes Cold Block (project, pack, icon) and the Hop Off emote (pack, project) rigged to this PC's 1.8.1 skeleton into
    /// `RETRORA_CREATOR_OUT` (an absolute folder).
    #[test]
    #[ignore]
    fn write_cold_block_and_hop_off() {
        let Some(out) = std::env::var_os("RETRORA_CREATOR_OUT") else { return };
        let out = std::path::PathBuf::from(out);
        let paks = crate::paks::Paks::open(&crate::paks::find_181().expect("an installed 1.8.1")).unwrap();
        let skeleton = crate::rig::Skeleton::read(&paks).unwrap();
        std::fs::create_dir_all(&out).unwrap();
        let project = Project { format: PROJECT_FORMAT, name: "Cold Block".into(), kind: "outfit".into(), rig: true, smooth: smooth(), shapes: cold_block(Some(&skeleton)) };
        let meshes: Vec<(Shape, Mesh)> = project.shapes.iter().map(|s| (s.clone(), mesh(s))).collect();
        let icon = render(&meshes, None, None, &Camera { yaw: 0.45, pitch: -0.1, reach: 105.0, target: [0.0, 0.0, 100.0] }, 256).image;
        let (meta, files) = pack_files(&project, Some((&skeleton, project.smooth)), "Puffer, hoodie, cargos and a chain. Built for the cold.", "rare", &icon).unwrap();
        pack::write(&out.join("ColdBlock.zip"), &meta, &files).unwrap();
        std::fs::write(out.join("ColdBlock.rmodel.json"), serde_json::to_string_pretty(&project).unwrap()).unwrap();
        std::fs::write(out.join("ColdBlock-icon.png"), icon.png().unwrap()).unwrap();
        let emote = crate::emote::hop();
        let body: Vec<(Shape, Mesh)> = crate::rig::fitted_body(&skeleton).into_iter().map(|s| { let m = mesh(&s); (s, m) }).collect();
        let emote_icon = render(&body, None, None, &Camera { yaw: 0.3, pitch: -0.1, reach: 110.0, target: [0.0, 0.0, 100.0] }, 256).image;
        let hop_icon = crate::emote::shop_icon(&emote, &skeleton, project.shapes.clone(), project.smooth, 0.25, "epic");
        let (meta, files) = crate::emote::pack_files(&emote, &skeleton, "Legs out, arms out, bounce.", "epic", &hop_icon, None).unwrap();
        pack::write(&out.join("HoppinDih.zip"), &meta, &files).unwrap();
        std::fs::write(out.join("HoppinDih-icon.png"), hop_icon.png().unwrap()).unwrap();
        if let Ok(song) = std::env::var("RETRORA_CREATOR_HOP_SONG") {
            let audio = std::fs::read(song).unwrap();
            let (meta, files) = crate::emote::pack_files(&emote, &skeleton, "Legs out, arms out, bounce.", "epic", &hop_icon, Some(("mp3", &audio))).unwrap();
            pack::write(&out.join("HoppinDihWithSong.zip"), &meta, &files).unwrap();
        }
        let bop = crate::emote::block_bop();
        let (meta, files) = crate::emote::pack_files(&bop, &skeleton, "Stiff arms, big swing.", "rare", &emote_icon, None).unwrap();
        pack::write(&out.join("BlockBop.zip"), &meta, &files).unwrap();
        std::fs::write(out.join("BlockBop.remote.json"), serde_json::to_string_pretty(&bop).unwrap()).unwrap();
        let pal = Project { format: PROJECT_FORMAT, name: "Pixel Pal".into(), kind: "outfit".into(), rig: true, smooth: smooth(), shapes: pixel_pal(Some(&skeleton)) };
        let pal_meshes: Vec<(Shape, Mesh)> = pal.shapes.iter().map(|s| (s.clone(), mesh(s))).collect();
        let pal_icon = render(&pal_meshes, None, None, &Camera { yaw: 0.45, pitch: -0.1, reach: 105.0, target: [0.0, 0.0, 100.0] }, 256).image;
        let (meta, files) = pack_files(&pal, Some((&skeleton, pal.smooth)), "Built block by block.", "rare", &pal_icon).unwrap();
        pack::write(&out.join("PixelPal.zip"), &meta, &files).unwrap();
        std::fs::write(out.join("PixelPal.rmodel.json"), serde_json::to_string_pretty(&pal).unwrap()).unwrap();
        std::fs::write(out.join("PixelPal-icon.png"), pal_icon.png().unwrap()).unwrap();
        let pilot = Project { format: PROJECT_FORMAT, name: "Starfall Pilot".into(), kind: "outfit".into(), rig: true, smooth: smooth(), shapes: star_pilot(Some(&skeleton)) };
        let pilot_meshes: Vec<(Shape, Mesh)> = pilot.shapes.iter().map(|s| (s.clone(), mesh(s))).collect();
        let pilot_icon = render(&pilot_meshes, None, None, &Camera { yaw: 0.45, pitch: -0.1, reach: 105.0, target: [0.0, 0.0, 100.0] }, 256).image;
        let (meta, files) = pack_files(&pilot, Some((&skeleton, pilot.smooth)), "Cleared for launch.", "epic", &pilot_icon).unwrap();
        pack::write(&out.join("StarfallPilot.zip"), &meta, &files).unwrap();
        std::fs::write(out.join("StarfallPilot.rmodel.json"), serde_json::to_string_pretty(&pilot).unwrap()).unwrap();
        std::fs::write(out.join("StarfallPilot-icon.png"), pilot_icon.png().unwrap()).unwrap();
        std::fs::write(out.join("HoppinDih.remote.json"), serde_json::to_string_pretty(&emote).unwrap()).unwrap();
    }

    #[test]
    fn cold_block_is_rigged_whole_and_makes_a_valid_pack() {
        let skeleton = crate::rig::tests::skeleton();
        let shapes = cold_block(Some(&skeleton));
        for s in &shapes {
            assert!(s.size.iter().all(|&v| v > 0.0), "{}", s.name);
            assert!(!mesh(s).indices.is_empty(), "{} has no triangles", s.name);
        }
        for name in ["Puffer", "Hood", "Chain", "Beanie", "Sole"] {
            assert!(shapes.iter().any(|s| s.name == name), "{name}");
        }
        let beanie = shapes.iter().find(|s| s.name == "Beanie").unwrap();
        assert_eq!(skeleton.names[crate::rig::bones_of(&skeleton, beanie).0], "head");
        let project = Project { format: PROJECT_FORMAT, name: "Cold Block".into(), kind: "outfit".into(), rig: true, smooth: smooth(), shapes };
        let (meta, files) = pack_files(&project, Some((&skeleton, 8.0)), "", "rare", &Image::solid(64, 64, [0, 0, 0, 0])).unwrap();
        assert!(pack::check(&meta, &files).is_empty(), "{:?}", pack::check(&meta, &files));
    }

    #[test]
    fn a_rounded_box_loses_its_corners_but_keeps_its_faces() {
        let sharp = Shape::new(Kind::Box, "b", [0.0; 3], [10.0, 10.0, 10.0], [0, 0, 0]);
        let soft = Shape { round: 0.3, ..sharp.clone() };
        let (ms, mr) = (mesh(&sharp), mesh(&soft));
        let volume = |m: &Mesh| -> f32 { m.indices.chunks_exact(3).map(|t| dot(m.positions[t[0] as usize], cross(m.positions[t[1] as usize], m.positions[t[2] as usize])) / 6.0).sum() };
        // Smaller than the cube (the corners are gone) but most of it, and still facing out.
        assert!((volume(&ms) - 1000.0).abs() < 1.0);
        // A 10 cm cube rounded by 3 cm: a 4 cm core, slabs on the faces, quarter cylinders on the edges and a sphere's worth at the
        // corners, about 804 cm3 (a little less, as the curves are facets).
        assert!(volume(&mr) > 770.0 && volume(&mr) < 805.0, "{}", volume(&mr));
        // No point reaches the cube's corner any more; the middle of each face is still flat on it.
        let far = mr.positions.iter().map(|p| dot(*p, *p).sqrt()).fold(0.0, f32::max);
        assert!(far < 3f32.sqrt() * 5.0 - 0.5, "{far}");
        assert!(mr.positions.iter().any(|p| (p[0] - 5.0).abs() < 1e-3 && p[1].abs() < 1e-3 && p[2].abs() < 1e-3));
        // Joined along its edges: fewer points, and the shading turns smoothly (no normal points straight out of a corner face).
        assert!(mr.positions.len() < ms.positions.len());
        assert_eq!(mr.uvs.len(), mr.positions.len());
        // A rounded cylinder is rounded too; a sphere or a pixel block is untouched.
        let cyl = Shape { round: 0.2, ..Shape::new(Kind::Cylinder, "c", [0.0; 3], [10.0, 10.0, 10.0], [0, 0, 0]) };
        assert!(volume(&mesh(&cyl)) > 0.0);
        // Wedges and cones round too, smaller than their sharp selves and still facing out.
        for kind in [Kind::Wedge, Kind::Cone] {
            let sharp = Shape::new(kind, "k", [0.0; 3], [10.0; 3], [0, 0, 0]);
            let (a, b) = (volume(&mesh(&sharp)), volume(&mesh(&Shape { round: 0.2, ..sharp.clone() })));
            assert!(b > 0.0 && b < a, "{kind:?}: {b} of {a}");
            assert!(b > a * 0.5, "{kind:?} keeps most of itself: {b} of {a}");
        }
        let ball = Shape::new(Kind::Sphere, "s", [0.0; 3], [10.0; 3], [0, 0, 0]);
        assert_eq!(mesh(&Shape { round: 0.3, ..ball.clone() }).positions, mesh(&ball).positions);
        assert!(pixel_pal(None).iter().all(|s| s.round == 0.0), "Pixel Pal stays blocky");
    }

    #[test]
    fn a_rigged_glb_has_a_joint_per_bone_and_a_skin() {
        let skeleton = crate::rig::tests::skeleton();
        let shapes = knight(Some(&skeleton));
        let data = glb("Knight", &shapes, Some((&skeleton, 8.0))).unwrap();
        let json_len = u32::from_le_bytes(data[12..16].try_into().unwrap()) as usize;
        let json: serde_json::Value = serde_json::from_slice(&data[20..20 + json_len]).unwrap();
        let joints = skeleton.names.len();
        assert_eq!(json["skins"][0]["joints"].as_array().unwrap().len(), joints);
        assert_eq!(json["nodes"].as_array().unwrap().len(), joints + shapes.len());
        assert_eq!(json["nodes"][0]["name"], "Root");
        let ibm = json["skins"][0]["inverseBindMatrices"].as_u64().unwrap() as usize;
        assert_eq!(json["accessors"][ibm]["count"].as_u64().unwrap() as usize, joints);
        // Every shape's mesh is skinned; the scene lists the skeleton's root and the shapes.
        for m in json["meshes"].as_array().unwrap() {
            assert!(m["primitives"][0]["attributes"]["JOINTS_0"].is_u64());
        }
        assert_eq!(json["scenes"][0]["nodes"].as_array().unwrap().len(), 1 + shapes.len());
        // The sword follows the left hand.
        let blade = shapes.iter().find(|s| s.name == "Sword blade").unwrap();
        assert_eq!(skeleton.names[crate::rig::bones_of(&skeleton, blade).0], "hand_l");
    }
}
