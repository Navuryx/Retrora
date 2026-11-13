//! The Map and Lobby Maker page: lay out a lobby or a small island. Place props (any Model Maker shape, or a whole model or
//! imported file), player spawns, loot spots, lamps and the spots where the party stands in a lobby, set the sky and how dark
//! it is, and keep a lobby camera. Saves a Retrora map (`*.rmap.json`) and the props as a glTF. Loading a custom map into a
//! match is the match server's part and is not here.

use crate::modeler::{self, Camera, Kind, Light, Mesh, Shape};
use crate::{heading, ACCENT, DANGER, OUTLINE, TEXT_DIM};
use eframe::egui::{self, Color32, RichText};
use serde::{Deserialize, Serialize};

pub const FORMAT: u32 = 1;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "lowercase")]
pub enum What {
    /// Scenery: shapes in the item's own space.
    Prop { shapes: Vec<Shape> },
    /// Where a player can start a match (`team` 0 is anyone).
    Spawn { team: u32 },
    /// A chest or floor loot spot.
    Loot { tier: u32 },
    /// A lamp.
    Lamp { color: [u8; 3], radius: f32, strength: f32 },
    /// Where a party member stands in the lobby (`slot` 0 is you).
    Spot { slot: u32 },
    /// A tree, bush, boulder or flowers from the built-in set; `variant` picks its size, shape and colour.
    Plant { kind: Plant, variant: u32 },
    /// A static mesh from the player's own installed build, by its package path: drawn from their paks, never copied into the map
    /// or its exports (the official assets rule).
    Asset { path: String },
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Item {
    pub name: String,
    pub position: [f32; 3],
    /// Degrees about up.
    pub yaw: f32,
    pub scale: f32,
    #[serde(flatten)]
    pub what: What,
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct View {
    pub yaw: f32,
    pub pitch: f32,
    pub reach: f32,
    pub target: [f32; 3],
}

impl From<Camera> for View {
    fn from(c: Camera) -> View {
        View { yaw: c.yaw, pitch: c.pitch, reach: c.reach, target: c.target }
    }
}

impl From<View> for Camera {
    fn from(v: View) -> Camera {
        Camera { yaw: v.yaw, pitch: v.pitch, reach: v.reach, target: v.target }
    }
}

/// A saved map.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Map {
    pub format: u32,
    pub name: String,
    /// "lobby" or "island".
    pub kind: String,
    /// The ground's side (cm); 0 for none.
    pub ground: f32,
    pub ground_color: [u8; 3],
    pub sky: [u8; 3],
    /// How bright the daylight is: 1 is day, about 0.35 a night lobby lit by its lamps.
    pub daylight: f32,
    pub camera: View,
    pub items: Vec<Item>,
    /// Hills and valleys in place of the flat ground (an island's), and the sea level if there is water.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub terrain: Option<Terrain>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub water: Option<f32>,
}

impl Item {
    fn new(name: &str, position: [f32; 3], what: What) -> Item {
        Item { name: name.into(), position, yaw: 0.0, scale: 1.0, what }
    }

    /// The item's shapes in the world: a prop's own, a marker for the rest (a spawn's arrow, a chest, a lamp's glow, a pad).
    pub fn shapes(&self) -> Vec<Shape> {
        let local = match &self.what {
            What::Prop { shapes } => shapes.clone(),
            What::Spawn { .. } => vec![
                Shape::new(Kind::Cylinder, "Spawn", [0.0, 0.0, 2.0], [60.0, 60.0, 4.0], [60, 140, 255]),
                Shape::new(Kind::Cone, "Facing", [26.0, 0.0, 8.0], [14.0, 14.0, 12.0], [60, 140, 255]).turned([0.0, 90.0, 0.0]),
            ],
            What::Loot { tier } => {
                let c = match tier {
                    0 => [150, 150, 150],
                    1 => [80, 200, 90],
                    2 => [70, 140, 255],
                    3 => [180, 90, 240],
                    _ => [240, 170, 50],
                };
                vec![
                    Shape::new(Kind::Box, "Chest", [0.0, 0.0, 15.0], [40.0, 60.0, 30.0], [120, 80, 40]),
                    Shape::new(Kind::Box, "Chest trim", [0.0, 0.0, 22.0], [41.0, 61.0, 3.0], c).glowing(),
                ]
            }
            What::Lamp { color, .. } => vec![
                Shape::new(Kind::Cylinder, "Post", [0.0, 0.0, 70.0], [5.0, 5.0, 140.0], [50, 50, 56]),
                Shape::new(Kind::Sphere, "Glow", [0.0, 0.0, 150.0], [18.0, 18.0, 18.0], *color).glowing(),
            ],
            What::Spot { slot } => vec![Shape::new(Kind::Cylinder, &format!("Party spot {}", slot + 1), [0.0, 0.0, 2.5], [90.0, 90.0, 5.0], if *slot == 0 { [240, 200, 80] } else { [200, 200, 210] })],
            What::Plant { kind, variant } => plant_shapes(*kind, *variant),
            // Drawn by the map maker from the build (`MapMaker::asset_shape`); a map file only names it.
            What::Asset { .. } => Vec::new(),
        };
        let (s, c) = self.yaw.to_radians().sin_cos();
        local
            .into_iter()
            .map(|mut shape| {
                let p = shape.position.map(|v| v * self.scale);
                shape.position = [self.position[0] + p[0] * c - p[1] * s, self.position[1] + p[0] * s + p[1] * c, self.position[2] + p[2]];
                shape.size = shape.size.map(|v| v * self.scale);
                // The item's turn about up is outermost, so it adds to each shape's yaw.
                shape.rotation[2] += self.yaw;
                shape
            })
            .collect()
    }
}

impl Map {
    /// Every prop's shapes in the world, for the glTF (markers are the map file's, not scenery).
    pub fn scenery(&self) -> Vec<Shape> {
        let mut out = self.terrain_shapes();
        if self.ground > 0.0 && self.terrain.is_none() {
            out.push(Shape::new(Kind::Box, "Ground", [0.0, 0.0, -10.0], [self.ground, self.ground, 20.0], self.ground_color));
        }
        out.extend(self.items.iter().filter(|i| matches!(i.what, What::Prop { .. } | What::Plant { .. })).flat_map(Item::shapes));
        out
    }

    pub fn lights(&self) -> Vec<Light> {
        self.items
            .iter()
            .filter_map(|i| match i.what {
                What::Lamp { color, radius, strength } => Some(Light { position: [i.position[0], i.position[1], i.position[2] + 150.0 * i.scale], color, radius: radius * i.scale, strength }),
                _ => None,
            })
            .collect()
    }

    /// What a map lacks that its kind needs, as sentences.
    pub fn problems(&self) -> Vec<String> {
        let count = |f: &dyn Fn(&What) -> bool| self.items.iter().filter(|i| f(&i.what)).count();
        let mut out = Vec::new();
        if self.name.trim().is_empty() {
            out.push("Give it a name.".to_string());
        }
        match self.kind.as_str() {
            "lobby" if count(&|w| matches!(w, What::Spot { slot: 0 })) == 0 => out.push("A lobby needs your spot (party spot 1).".into()),
            "island" if count(&|w| matches!(w, What::Spawn { .. })) == 0 => out.push("An island needs at least one spawn.".into()),
            _ => {}
        }
        out
    }
}


// ---- Terrain ------------------------------------------------------------------------------------------------------------------

/// A heightmap over the ground square: `n` x `n` heights (cm), row by row from the back left (-X, -Y), spread evenly over the
/// map's `ground` size.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Terrain {
    pub n: usize,
    pub heights: Vec<f32>,
    /// What each point is painted with: 0 leaves it to the height and slope, otherwise `MATERIALS[k - 1]`. Empty: nothing painted.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub paint: Vec<u8>,
}

/// The ground materials a terrain can be painted with (name, colour). An index into this is stored plus one.
pub const MATERIALS: [(&str, [u8; 3]); 7] = [
    ("Grass", [78, 140, 60]),
    ("Meadow", [120, 160, 70]),
    ("Sand", [214, 196, 140]),
    ("Dirt", [120, 90, 60]),
    ("Stone path", [150, 146, 138]),
    ("Rock", [104, 100, 96]),
    ("Snow", [236, 240, 244]),
];

/// How the sculpt brush changes the ground.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Sculpt {
    Off,
    Raise,
    Lower,
    Smooth,
    Flatten,
    Paint,
    Scatter,
    Clear,
}

impl Terrain {
    pub fn flat(n: usize) -> Terrain {
        Terrain { n, heights: vec![0.0; n * n], paint: Vec::new() }
    }

    fn at(&self, i: usize, j: usize) -> f32 {
        self.heights[j.min(self.n - 1) * self.n + i.min(self.n - 1)]
    }

    /// An island from a seed: rolling noise in several sizes, lifted in the middle and sunk at the edges, so it rises from the
    /// water in one piece. An original generator (value noise and a round falloff).
    pub fn island(n: usize, seed: u32, peak: f32) -> Terrain {
        let hash = |x: i32, y: i32, o: u32| {
            let mut h = (x as u32).wrapping_mul(374_761_393) ^ (y as u32).wrapping_mul(668_265_263) ^ seed.wrapping_mul(2_246_822_519) ^ o.wrapping_mul(3_266_489_917);
            h = (h ^ (h >> 13)).wrapping_mul(1_274_126_177);
            ((h ^ (h >> 16)) & 0xffff) as f32 / 65535.0
        };
        let noise = |x: f32, y: f32, o: u32| {
            let (x0, y0) = (x.floor() as i32, y.floor() as i32);
            let (fx, fy) = (x - x0 as f32, y - y0 as f32);
            let (sx, sy) = (fx * fx * (3.0 - 2.0 * fx), fy * fy * (3.0 - 2.0 * fy));
            let top = hash(x0, y0, o) + (hash(x0 + 1, y0, o) - hash(x0, y0, o)) * sx;
            let bottom = hash(x0, y0 + 1, o) + (hash(x0 + 1, y0 + 1, o) - hash(x0, y0 + 1, o)) * sx;
            top + (bottom - top) * sy
        };
        let mut heights = Vec::with_capacity(n * n);
        for j in 0..n {
            for i in 0..n {
                let (u, v) = (i as f32 / (n - 1) as f32, j as f32 / (n - 1) as f32);
                let mut h = 0.0;
                let mut amp = 1.0;
                let mut freq = 3.0;
                for octave in 0..5 {
                    h += noise(u * freq, v * freq, octave) * amp;
                    amp *= 0.5;
                    freq *= 2.0;
                }
                let h = h / 1.9375;
                let d = ((u - 0.5).powi(2) + (v - 0.5).powi(2)).sqrt() * 2.0;
                let mask = (1.0 - d.powf(2.2)).clamp(0.0, 1.0);
                heights.push((h * mask * 1.6 - 0.25) * peak);
            }
        }
        Terrain { n, heights, paint: Vec::new() }
    }

    /// The colour picture laid over it: sand near the water, grass, rock on high or steep ground, snow at the top.
    fn picture(&self, water: Option<f32>, cell: f32) -> crate::skin::Image {
        let n = self.n;
        let (lo, hi) = self.heights.iter().fold((f32::MAX, f32::MIN), |(l, h), &v| (l.min(v), h.max(v)));
        let span = (hi - lo).max(1.0);
        let sea = water.unwrap_or(lo - 1.0);
        let mut rgba = Vec::with_capacity(n * n * 4);
        for j in 0..n {
            for i in 0..n {
                let h = self.at(i, j);
                let slope = ((self.at(i + 1, j) - self.at(i.saturating_sub(1), j)).abs() + (self.at(i, j + 1) - self.at(i, j.saturating_sub(1))).abs()) / (4.0 * cell);
                let up = (h - lo) / span;
                let painted = self.paint.get(j * n + i).copied().unwrap_or(0);
                let c = if let Some((_, colour)) = painted.checked_sub(1).and_then(|k| MATERIALS.get(k as usize)) {
                    // A little shade by height, so painted ground still reads as hills.
                    let k = 1.0 - up * 0.2;
                    colour.map(|v| (v as f32 * k) as u8)
                } else if h < sea + 40.0 {
                    [214, 196, 140]
                } else if up > 0.9 {
                    [236, 240, 244]
                } else if slope > 1.6 || up > 0.78 {
                    [128, 122, 114]
                } else {
                    // Grass, a little darker higher up.
                    let k = 1.0 - up * 0.35;
                    [(78.0 * k) as u8, (140.0 * k) as u8, (60.0 * k) as u8]
                };
                rgba.extend_from_slice(&[c[0], c[1], c[2], 255]);
            }
        }
        crate::skin::Image { w: n, h: n, rgba }
    }

    /// One brush stroke at (x, y) in map cm over `ground`: within `radius`, by up to `strength` cm, fading to the edge.
    pub fn sculpt(&mut self, ground: f32, x: f32, y: f32, radius: f32, strength: f32, mode: Sculpt, flat_to: f32) {
        let n = self.n;
        let cell = ground / (n - 1) as f32;
        let before = self.heights.clone();
        let at = |i: usize, j: usize| before[j.min(n - 1) * n + i.min(n - 1)];
        for j in 0..n {
            for i in 0..n {
                let (px, py) = (-ground / 2.0 + i as f32 * cell, -ground / 2.0 + j as f32 * cell);
                let d = ((px - x).powi(2) + (py - y).powi(2)).sqrt();
                if d >= radius {
                    continue;
                }
                let f = (1.0 - d / radius).powi(2);
                let h = &mut self.heights[j * n + i];
                match mode {
                    Sculpt::Raise => *h += strength * f,
                    Sculpt::Lower => *h -= strength * f,
                    Sculpt::Flatten => *h += (flat_to - *h) * (f * strength / 100.0).min(1.0),
                    Sculpt::Smooth => {
                        let avg = (at(i.saturating_sub(1), j) + at(i + 1, j) + at(i, j.saturating_sub(1)) + at(i, j + 1)) / 4.0;
                        *h += (avg - *h) * (f * strength / 50.0).min(1.0);
                    }
                    Sculpt::Off | Sculpt::Paint | Sculpt::Scatter | Sculpt::Clear => {}
                }
            }
        }
    }
}

impl Terrain {
    /// Paints the points within `radius` of (x, y) with `material` (0: back to the height and slope), as a solid patch.
    pub fn paint(&mut self, ground: f32, x: f32, y: f32, radius: f32, material: u8) {
        let n = self.n;
        if self.paint.len() != n * n {
            self.paint = vec![0; n * n];
        }
        let cell = ground / (n - 1) as f32;
        for j in 0..n {
            for i in 0..n {
                let (px, py) = (-ground / 2.0 + i as f32 * cell, -ground / 2.0 + j as f32 * cell);
                if (px - x).powi(2) + (py - y).powi(2) < radius * radius {
                    self.paint[j * n + i] = material;
                }
            }
        }
        if self.paint.iter().all(|&m| m == 0) {
            self.paint.clear();
        }
    }
}

impl Map {
    /// The ground's height at (x, y) cm: the terrain's (between its points), or 0.
    pub fn height_at(&self, x: f32, y: f32) -> f32 {
        let Some(t) = &self.terrain else { return 0.0 };
        let n = t.n;
        let fx = ((x / self.ground + 0.5) * (n - 1) as f32).clamp(0.0, (n - 1) as f32);
        let fy = ((y / self.ground + 0.5) * (n - 1) as f32).clamp(0.0, (n - 1) as f32);
        let (i, j) = (fx.floor() as usize, fy.floor() as usize);
        let (u, v) = (fx - i as f32, fy - j as f32);
        let top = t.at(i, j) + (t.at(i + 1, j) - t.at(i, j)) * u;
        let bottom = t.at(i, j + 1) + (t.at(i + 1, j + 1) - t.at(i, j + 1)) * u;
        top + (bottom - top) * v
    }

    /// The terrain as a shape (an imported-style mesh with its colour picture), and the water as a flat sheet over it.
    fn terrain_shapes(&self) -> Vec<Shape> {
        let Some(t) = &self.terrain else { return Vec::new() };
        let n = t.n;
        let (lo, hi) = t.heights.iter().fold((f32::MAX, f32::MIN), |(l, h), &v| (l.min(v), h.max(v)));
        let span = (hi - lo).max(1.0);
        let mut positions = Vec::with_capacity(n * n);
        let mut uvs = Vec::with_capacity(n * n);
        for j in 0..n {
            for i in 0..n {
                let (u, v) = (i as f32 / (n - 1) as f32, j as f32 / (n - 1) as f32);
                positions.push([u - 0.5, v - 0.5, (t.at(i, j) - lo) / span - 0.5]);
                uvs.push([(i as f32 + 0.5) / n as f32, (j as f32 + 0.5) / n as f32]);
            }
        }
        let mut indices = Vec::with_capacity((n - 1) * (n - 1) * 6);
        for j in 0..n - 1 {
            for i in 0..n - 1 {
                let a = (j * n + i) as u32;
                let (b, c, d) = (a + 1, a + n as u32, a + n as u32 + 1);
                // Wound to face up (+Z), as every shape faces out.
                indices.extend_from_slice(&[a, b, d, a, d, c]);
            }
        }
        let picture = t.picture(self.water, self.ground / (n - 1) as f32);
        let mut out = vec![Shape {
            model: Some(std::sync::Arc::new(modeler::Imported::new(positions, indices, uvs))),
            texture: Some(std::sync::Arc::new(modeler::Texture::new(picture))),
            ..Shape::new(Kind::Imported, "Terrain", [0.0, 0.0, lo + span / 2.0], [self.ground, self.ground, span], [255, 255, 255])
        }];
        if let Some(w) = self.water {
            out.push(Shape::new(Kind::Box, "Water", [0.0, 0.0, w - 1.0], [self.ground * 1.6, self.ground * 1.6, 2.0], [40, 110, 170]));
        }
        out
    }
}


// ---- Plants -------------------------------------------------------------------------------------------------------------------

/// The plants and stones a map can be dressed with (original low-poly designs).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Plant {
    Pine,
    Oak,
    Bush,
    Boulder,
    Flowers,
}

impl Plant {
    pub const ALL: [Plant; 5] = [Plant::Pine, Plant::Oak, Plant::Bush, Plant::Boulder, Plant::Flowers];

    pub fn label(self) -> &'static str {
        match self {
            Plant::Pine => "Pine",
            Plant::Oak => "Oak",
            Plant::Bush => "Bush",
            Plant::Boulder => "Boulder",
            Plant::Flowers => "Flowers",
        }
    }

    /// Whether it grows: plants keep off steep ground and the beach; a boulder sits anywhere above the water.
    fn grows(self) -> bool {
        self != Plant::Boulder
    }
}

/// A number from 0 to 1 for a plant's `variant` and a salt, the same every time.
fn vary(variant: u32, salt: u32) -> f32 {
    let mut h = variant.wrapping_mul(2_654_435_761) ^ salt.wrapping_mul(2_246_822_519);
    h = (h ^ (h >> 15)).wrapping_mul(2_246_822_507);
    ((h ^ (h >> 13)) & 0xffff) as f32 / 65535.0
}

/// A plant's shapes, standing on (0, 0, 0): its size, lean and colour vary with `variant`. Kept low-poly, as a forest is many.
pub fn plant_shapes(kind: Plant, variant: u32) -> Vec<Shape> {
    let v = |salt| vary(variant, salt);
    let low = |s: Shape| Shape { segments: 8, ..s };
    let tint = |c: [u8; 3], amount: f32| c.map(|x| (x as f32 * (1.0 - amount / 2.0 + amount * v(9))).min(255.0) as u8);
    match kind {
        Plant::Pine => {
            let h = 520.0 + v(1) * 380.0;
            let green = tint([40, 96, 54], 0.4);
            vec![
                low(Shape::new(Kind::Cylinder, "Trunk", [0.0, 0.0, h * 0.15], [26.0, 26.0, h * 0.3], [92, 64, 42])),
                low(Shape::new(Kind::Cone, "Needles", [0.0, 0.0, h * 0.42], [h * 0.5, h * 0.5, h * 0.5], green)),
                low(Shape::new(Kind::Cone, "Needles top", [0.0, 0.0, h * 0.7], [h * 0.34, h * 0.34, h * 0.42], green)),
            ]
        }
        Plant::Oak => {
            let h = 420.0 + v(1) * 260.0;
            let green = tint([70, 120, 50], 0.4);
            let crown = h * (0.55 + v(2) * 0.2);
            vec![
                low(Shape::new(Kind::Cylinder, "Trunk", [0.0, 0.0, h * 0.25], [38.0, 38.0, h * 0.5], [100, 72, 46]).tapered(0.7)),
                low(Shape::new(Kind::Sphere, "Crown", [0.0, 0.0, h * 0.7], [crown, crown * 0.9, crown * 0.7], green)),
                low(Shape::new(Kind::Sphere, "Crown side", [crown * 0.25, crown * 0.2, h * 0.62], [crown * 0.6, crown * 0.6, crown * 0.45], green)),
            ]
        }
        Plant::Bush => {
            let s = 90.0 + v(1) * 80.0;
            vec![low(Shape::new(Kind::Sphere, "Bush", [0.0, 0.0, s * 0.35], [s, s * 0.9, s * 0.7], tint([60, 110, 48], 0.5)))]
        }
        Plant::Boulder => {
            let s = 80.0 + v(1) * 220.0;
            vec![low(Shape::new(Kind::Sphere, "Boulder", [0.0, 0.0, s * 0.25], [s, s * (0.7 + v(2) * 0.3), s * 0.6], tint([120, 116, 110], 0.3)).turned([v(3) * 20.0 - 10.0, v(4) * 20.0 - 10.0, 0.0]))]
        }
        Plant::Flowers => {
            let petals = [[230, 90, 110], [240, 200, 70], [150, 110, 230], [245, 245, 245]][(v(1) * 3.99) as usize];
            (0..5)
                .map(|k| {
                    let (a, r) = (v(10 + k) * std::f32::consts::TAU, 10.0 + v(20 + k) * 40.0);
                    low(Shape::new(Kind::Sphere, "Flower", [r * a.cos(), r * a.sin(), 18.0 + v(30 + k) * 10.0], [12.0, 12.0, 8.0], petals))
                })
                .chain(std::iter::once(low(Shape::new(Kind::Sphere, "Leaves", [0.0, 0.0, 6.0], [90.0, 90.0, 14.0], [70, 130, 55]))))
                .collect()
        }
    }
}

/// The item list's groups, in a fixed order (party spots, spawns, loot, lamps, props, then each kind of plant), each with its items'
/// indices in map order; empty groups are left out.
pub fn groups(items: &[Item]) -> Vec<(&'static str, Vec<usize>)> {
    let order: Vec<(&'static str, Box<dyn Fn(&What) -> bool>)> = vec![
        ("Party spots", Box::new(|w| matches!(w, What::Spot { .. }))),
        ("Spawns", Box::new(|w| matches!(w, What::Spawn { .. }))),
        ("Loot", Box::new(|w| matches!(w, What::Loot { .. }))),
        ("Lamps", Box::new(|w| matches!(w, What::Lamp { .. }))),
        ("Props", Box::new(|w| matches!(w, What::Prop { .. }))),
        ("Game props", Box::new(|w| matches!(w, What::Asset { .. }))),
        ("Pines", Box::new(|w| matches!(w, What::Plant { kind: Plant::Pine, .. }))),
        ("Oaks", Box::new(|w| matches!(w, What::Plant { kind: Plant::Oak, .. }))),
        ("Bushes", Box::new(|w| matches!(w, What::Plant { kind: Plant::Bush, .. }))),
        ("Boulders", Box::new(|w| matches!(w, What::Plant { kind: Plant::Boulder, .. }))),
        ("Flowers", Box::new(|w| matches!(w, What::Plant { kind: Plant::Flowers, .. }))),
    ];
    order
        .into_iter()
        .map(|(label, wanted)| (label, items.iter().enumerate().filter(|(_, i)| wanted(&i.what)).map(|(k, _)| k).collect::<Vec<usize>>()))
        .filter(|(_, members)| !members.is_empty())
        .collect()
}

impl Map {
    /// How steep the ground is at (x, y): rise over run across a metre.
    fn slope_at(&self, x: f32, y: f32) -> f32 {
        let d = 50.0;
        ((self.height_at(x + d, y) - self.height_at(x - d, y)).abs() + (self.height_at(x, y + d) - self.height_at(x, y - d)).abs()) / (2.0 * d)
    }

    /// Scatters up to `count` of `kind` at random within `radius` of (x, y), each on the ground, turned and sized at random,
    /// keeping out of the water (and, for growing things, off steep ground and the beach). Returns how many it placed.
    pub fn scatter(&mut self, kind: Plant, x: f32, y: f32, radius: f32, count: u32, rng: &mut u32) -> u32 {
        let mut next = || {
            *rng ^= *rng << 13;
            *rng ^= *rng >> 17;
            *rng ^= *rng << 5;
            *rng
        };
        let water = self.water.unwrap_or(f32::MIN);
        let mut placed = 0;
        for _ in 0..count * 4 {
            if placed == count {
                break;
            }
            let (a, r) = ((next() % 10_000) as f32 / 10_000.0 * std::f32::consts::TAU, ((next() % 10_000) as f32 / 10_000.0).sqrt() * radius);
            let (px, py) = (x + r * a.cos(), y + r * a.sin());
            let z = self.height_at(px, py);
            let shore = if kind.grows() { 60.0 } else { 5.0 };
            if z < water + shore || (kind.grows() && self.slope_at(px, py) > 0.9) || px.abs() > self.ground / 2.0 || py.abs() > self.ground / 2.0 {
                continue;
            }
            let variant = next();
            let scale = 0.8 + (next() % 1000) as f32 / 1000.0 * 0.45;
            self.items.push(Item { yaw: (next() % 360) as f32, scale, ..Item::new(kind.label(), [px, py, z], What::Plant { kind, variant }) });
            placed += 1;
        }
        placed
    }

    /// Removes the plants (and boulders) within `radius` of (x, y); returns how many.
    pub fn clear_plants(&mut self, x: f32, y: f32, radius: f32) -> usize {
        let before = self.items.len();
        self.items.retain(|i| !(matches!(i.what, What::Plant { .. }) && (i.position[0] - x).powi(2) + (i.position[1] - y).powi(2) < radius * radius));
        before - self.items.len()
    }
}

// ---- Presets (original) -----------------------------------------------------------------------------------------------------

/// A night lobby: a round stage under warm lamps, crates and banners, four party spots, the camera framing them.
pub fn lobby() -> Map {
    let stage = Item::new("Stage", [0.0, 0.0, 0.0], What::Prop { shapes: vec![
        Shape::new(Kind::Cylinder, "Stage", [0.0, 0.0, 10.0], [520.0, 520.0, 20.0], [70, 66, 80]),
        Shape::new(Kind::Ring, "Stage edge", [0.0, 0.0, 20.0], [530.0, 530.0, 10.0], [230, 170, 70]).glowing(),
    ] });
    let crate_prop = |name: &str, at: [f32; 3], yaw: f32| Item { yaw, ..Item::new(name, at, What::Prop { shapes: vec![
        Shape::new(Kind::Box, "Crate", [0.0, 0.0, 30.0], [60.0, 60.0, 60.0], [130, 90, 50]),
        Shape::new(Kind::Box, "Band", [0.0, 0.0, 30.0], [62.0, 62.0, 8.0], [70, 70, 76]),
    ] }) };
    let banner = |name: &str, at: [f32; 3]| Item::new(name, at, What::Prop { shapes: vec![
        Shape::new(Kind::Cylinder, "Pole", [0.0, 0.0, 160.0], [6.0, 6.0, 320.0], [60, 60, 66]),
        Shape::new(Kind::Box, "Banner", [0.0, 25.0, 230.0], [2.0, 50.0, 110.0], [40, 120, 200]).tapered(0.9),
    ] });
    let lamp = |name: &str, at: [f32; 3]| Item::new(name, at, What::Lamp { color: [255, 190, 110], radius: 420.0, strength: 0.9 });
    Map {
        format: FORMAT,
        name: "Moonlit Stage".into(),
        kind: "lobby".into(),
        ground: 3000.0,
        ground_color: [36, 44, 40],
        sky: [14, 18, 40],
        daylight: 0.35,
        camera: View { yaw: 0.0, pitch: -0.12, reach: 330.0, target: [0.0, 0.0, 110.0] },
        terrain: None,
        water: None,
        items: vec![
            stage,
            Item::new("You", [60.0, 0.0, 20.0], What::Spot { slot: 0 }),
            Item::new("Friend 1", [20.0, -150.0, 20.0], What::Spot { slot: 1 }),
            Item::new("Friend 2", [20.0, 150.0, 20.0], What::Spot { slot: 2 }),
            Item::new("Friend 3", [-40.0, -270.0, 20.0], What::Spot { slot: 3 }),
            crate_prop("Crate", [-160.0, 230.0, 20.0], 20.0),
            crate_prop("Crate", [-150.0, 300.0, 80.0], -10.0),
            banner("Banner", [-220.0, -200.0, 20.0]),
            banner("Banner", [-220.0, 200.0, 20.0]),
            lamp("Lamp", [140.0, -260.0, 20.0]),
            lamp("Lamp", [140.0, 260.0, 20.0]),
            lamp("Back lamp", [-260.0, 0.0, 20.0]),
        ],
    }
}

/// A small island for a match: ramps and walls to build around, a ring of spawns, loot of every tier.
pub fn arena() -> Map {
    let wall = |at: [f32; 3], yaw: f32| Item { yaw, ..Item::new("Wall", at, What::Prop { shapes: vec![Shape::new(Kind::Box, "Wall", [0.0, 0.0, 150.0], [40.0, 500.0, 300.0], [150, 140, 120])] }) };
    let ramp = |at: [f32; 3], yaw: f32| Item { yaw, ..Item::new("Ramp", at, What::Prop { shapes: vec![Shape::new(Kind::Wedge, "Ramp", [0.0, 0.0, 150.0], [500.0, 500.0, 300.0], [120, 100, 80]).turned([0.0, 0.0, 180.0])] }) };
    let mut items = vec![
        Item::new("Tower", [0.0, 0.0, 0.0], What::Prop { shapes: vec![
            Shape::new(Kind::Cylinder, "Tower", [0.0, 0.0, 300.0], [300.0, 300.0, 600.0], [130, 130, 140]).tapered(0.8),
            Shape::new(Kind::Cone, "Roof", [0.0, 0.0, 680.0], [320.0, 320.0, 160.0], [160, 60, 50]),
        ] }),
        wall([1200.0, 0.0, 0.0], 0.0),
        wall([-1200.0, 0.0, 0.0], 0.0),
        ramp([0.0, 1200.0, 0.0], 90.0),
        ramp([0.0, -1200.0, 0.0], -90.0),
    ];
    for k in 0..8 {
        let a = k as f32 / 8.0 * std::f32::consts::TAU;
        let at = [2200.0 * a.cos(), 2200.0 * a.sin(), 0.0];
        // Each spawn faces the middle.
        items.push(Item { yaw: (a + std::f32::consts::PI).to_degrees(), ..Item::new(&format!("Spawn {}", k + 1), at, What::Spawn { team: 0 }) });
    }
    for (tier, at) in [[600.0, 600.0], [-600.0, 600.0], [600.0, -600.0], [-600.0, -600.0], [0.0, 0.0]].iter().enumerate() {
        items.push(Item::new(&format!("Loot {}", tier + 1), [at[0], at[1], if tier == 4 { 600.0 } else { 0.0 }], What::Loot { tier: tier as u32 }));
    }
    Map {
        format: FORMAT,
        name: "Little Ring".into(),
        kind: "island".into(),
        ground: 5400.0,
        ground_color: [70, 120, 60],
        sky: [120, 170, 230],
        daylight: 1.0,
        camera: View { yaw: 0.6, pitch: -0.6, reach: 3000.0, target: [0.0, 0.0, 0.0] },
        items,
        terrain: None,
        water: None,
    }
}

/// An island of hills in the sea from seed 7, its middle flattened for a landing, spawns and loot dropped onto the ground.
pub fn hills() -> Map {
    let ground = 12000.0;
    let mut terrain = Terrain::island(97, 7, 1400.0);
    terrain.sculpt(ground, 0.0, 0.0, 1800.0, 100.0, Sculpt::Flatten, 300.0);
    // A dirt path up to the cabin, and a stone landing in the middle over its start.
    for k in 0..=10 {
        let f = k as f32 / 10.0;
        terrain.paint(ground, -300.0 * f, 500.0 * f, 260.0, 4);
    }
    terrain.paint(ground, 0.0, 0.0, 350.0, 5);
    let mut map = Map {
        format: FORMAT,
        name: "Seven Hills".into(),
        kind: "island".into(),
        ground,
        ground_color: [70, 120, 60],
        sky: [140, 185, 235],
        daylight: 1.0,
        camera: View { yaw: 0.7, pitch: -0.55, reach: 6500.0, target: [0.0, 0.0, 0.0] },
        items: Vec::new(),
        terrain: Some(terrain),
        water: Some(0.0),
    };
    for k in 0..6 {
        let a = k as f32 / 6.0 * std::f32::consts::TAU;
        map.items.push(Item { yaw: (a + std::f32::consts::PI).to_degrees(), ..Item::new(&format!("Spawn {}", k + 1), [1200.0 * a.cos(), 1200.0 * a.sin(), 0.0], What::Spawn { team: 0 }) });
    }
    for (k, at) in [[600.0, 300.0], [-500.0, -400.0], [200.0, -700.0]].iter().enumerate() {
        map.items.push(Item::new(&format!("Loot {}", k + 1), [at[0], at[1], 0.0], What::Loot { tier: k as u32 + 1 }));
    }
    map.items.push(Item::new("Cabin", [-300.0, 500.0, 0.0], What::Prop { shapes: vec![
        Shape::new(Kind::Box, "Cabin", [0.0, 0.0, 150.0], [400.0, 300.0, 300.0], [140, 100, 70]),
        Shape::new(Kind::Wedge, "Roof left", [0.0, -80.0, 360.0], [400.0, 160.0, 120.0], [120, 50, 40]).turned([0.0, 0.0, 90.0]),
        Shape::new(Kind::Wedge, "Roof right", [0.0, 80.0, 360.0], [400.0, 160.0, 120.0], [120, 50, 40]).turned([0.0, 0.0, -90.0]),
    ] }));
    for i in 0..map.items.len() {
        let p = map.items[i].position;
        map.items[i].position[2] = map.height_at(p[0], p[1]);
    }
    // Woods on the hills, bushes and flowers lower down, boulders here and there, kept off the landing and the path.
    let mut rng = 0x5EED_0007u32;
    for (kind, count, x, y, r) in [
        (Plant::Pine, 40, 2600.0, -1800.0, 1800.0),
        (Plant::Pine, 30, -2400.0, 2200.0, 1600.0),
        (Plant::Oak, 25, 2000.0, 2200.0, 1500.0),
        (Plant::Oak, 20, -2600.0, -1600.0, 1500.0),
        (Plant::Bush, 30, 0.0, 0.0, 3800.0),
        (Plant::Flowers, 25, 1200.0, 800.0, 1400.0),
        (Plant::Boulder, 15, 0.0, 0.0, 4200.0),
    ] {
        map.scatter(kind, x, y, r, count, &mut rng);
    }
    map.items.retain(|i| !matches!(i.what, What::Plant { .. }) || (i.position[0].powi(2) + i.position[1].powi(2)).sqrt() > 500.0 && ((i.position[0] + 150.0).powi(2) + (i.position[1] - 250.0).powi(2)).sqrt() > 450.0);
    map
}

// ---- The page ----------------------------------------------------------------------------------------------------------------

pub struct MapMaker {
    map: Map,
    path: Option<std::path::PathBuf>,
    selected: Option<usize>,
    camera: Camera,
    view: Option<egui::TextureHandle>,
    frame: Option<modeler::Frame>,
    /// Each drawn shape's item, for clicks.
    owners: Vec<usize>,
    meshes: Vec<(Shape, Mesh)>,
    built: Option<Map>,
    side: usize,
    undo: Vec<Map>,
    committed: Map,
    sculpt: Sculpt,
    brush: f32,
    /// What the paint brush lays down (0: back to automatic).
    material: u8,
    /// What the scatter brush plants, how many per dab, and the random numbers it draws from.
    plant: Plant,
    density: u32,
    rng: u32,
    last_scatter: Option<[f32; 2]>,
    /// An item was picked in the view: open its group in the list and show its row.
    reveal: bool,
    /// The build's paks, opened when a game prop is first drawn; each game prop's shape once read (None: it does not read).
    paks: Option<crate::paks::Paks>,
    looked_for_paks: bool,
    asset_shapes: std::collections::HashMap<String, Option<Vec<Shape>>>,
    strength: f32,
    /// The height a flatten stroke started at.
    flat_to: f32,
    seed: u32,
}

impl Default for MapMaker {
    fn default() -> Self {
        let map = lobby();
        Self {
            camera: map.camera.into(),
            committed: map.clone(),
            map,
            path: None,
            selected: None,
            view: None,
            frame: None,
            owners: Vec::new(),
            meshes: Vec::new(),
            built: None,
            side: 480,
            undo: Vec::new(),
            sculpt: Sculpt::Off,
            brush: 800.0,
            strength: 30.0,
            flat_to: 0.0,
            seed: 7,
            material: 4,
            plant: Plant::Pine,
            density: 6,
            rng: 0x9E37_79B9,
            last_scatter: None,
            reveal: false,
            paks: None,
            looked_for_paks: false,
            asset_shapes: Default::default(),
        }
    }
}

/// A static mesh package from the build as shapes standing on its own origin, as a game prop is placed: one per section, each
/// painted with its material's colour texture from the build (grey where a material has none it can read).
pub fn asset_shape(paks: &crate::paks::Paks, path: &str) -> Option<Vec<Shape>> {
    let pkg = paks.package(path)?;
    let mesh = retrora_web::mesh::read(&pkg)?;
    let m = crate::viewer::to_mesh(&mesh.positions, &mesh.normals, &mesh.indices, false);
    if m.indices.is_empty() {
        return None;
    }
    let uvs: Vec<[f32; 2]> = mesh.uvs.chunks_exact(2).map(|c| [c[0], c[1]]).collect();
    let name = path.rsplit('/').next().unwrap_or(path).to_string();
    let mut parts = Vec::new();
    for section in &mesh.sections {
        let first = section.first_index as usize;
        let Some(indices) = mesh.indices.get(first..first + section.triangles as usize * 3) else { continue };
        if indices.iter().any(|&i| i as usize >= m.positions.len()) {
            continue;
        }
        let picture = mesh
            .material_paths
            .get(section.material.max(0) as usize)
            .and_then(|material| crate::skin::diffuse_of(paks, material))
            .and_then(|texture| crate::skin::texture(paks, &texture))
            .filter(|_| uvs.len() == m.positions.len());
        // Every section keeps all of the mesh's vertices, so they place and scale alike; each draws only its own triangles.
        parts.push(crate::import::Part {
            name: format!("{name} {}", parts.len() + 1),
            color: if picture.is_some() { [255, 255, 255] } else { [176, 176, 184] },
            positions: m.positions.clone(),
            indices: indices.to_vec(),
            uvs: if picture.is_some() { uvs.clone() } else { Vec::new() },
            texture: picture,
        });
    }
    if parts.is_empty() {
        parts.push(crate::import::Part { name, color: [176, 176, 184], positions: m.positions, indices: m.indices, uvs: Vec::new(), texture: None });
    }
    // Kept where the mesh puts itself (its own origin is the spot it stands on).
    Some(modeler::shapes_from(&parts, false, false))
}

impl MapMaker {
    /// The map being made, for the editor's project.
    pub fn map(&self) -> &Map {
        &self.map
    }

    pub fn set_map(&mut self, map: Map) {
        self.camera = map.camera.into();
        self.map = map;
        self.selected = None;
    }

    /// Places a game prop (a static mesh package of the build) on the ground in the middle of the view and picks it.
    pub fn place_asset(&mut self, path: &str) {
        let name = path.rsplit('/').next().unwrap_or(path).to_string();
        let here = self.here();
        self.add(Item::new(&name, here, What::Asset { path: path.to_string() }));
    }

    /// A game prop's shape, read from the build the first time it is wanted.
    fn asset_local(&mut self, path: &str) -> Option<Vec<Shape>> {
        if !self.looked_for_paks {
            self.looked_for_paks = true;
            self.paks = crate::paks::find_181().and_then(|f| crate::paks::Paks::open(&f).ok());
        }
        let paks = self.paks.as_ref()?;
        self.asset_shapes.entry(path.to_string()).or_insert_with(|| asset_shape(paks, path)).clone()
    }

    pub fn show(&mut self, ui: &mut egui::Ui, status: &mut String) {
        heading(ui, "Map and lobby maker", "Lay out a lobby or a small island: props, spawns, loot, lamps and party spots. Drag to turn the view, right-drag to pan, scroll to zoom, click to pick, Ctrl-drag to move.");
        if let (Ok(m), true) = (std::env::var("RETRORA_CREATOR_MAP"), self.path.is_none() && self.map.name == "Moonlit Stage") {
            self.map = if m.starts_with("hills") { hills() } else { arena() };
            self.camera = self.map.camera.into();
            if m == "hills-top" {
                self.camera = Camera { yaw: 0.0, pitch: -1.5, reach: 1600.0, target: [-150.0, 250.0, 300.0] };
            }
            self.path = Some("arena".into());
        }
        let height = ui.available_height();
        ui.horizontal_top(|ui| {
            ui.allocate_ui_with_layout(egui::vec2(220.0, height), egui::Layout::top_down(egui::Align::Min), |ui| {
                ui.set_width(220.0);
                self.item_list(ui, height, status);
            });
            ui.add_space(10.0);
            let side = ((ui.available_width() - 320.0).min(height - 40.0).max(240.0)) as usize;
            self.side = side;
            ui.allocate_ui_with_layout(egui::vec2(side as f32, height), egui::Layout::top_down(egui::Align::Min), |ui| {
                self.viewport(ui);
            });
            ui.add_space(10.0);
            ui.allocate_ui_with_layout(egui::vec2(300.0, height), egui::Layout::top_down(egui::Align::Min), |ui| {
                ui.set_width(300.0);
                egui::ScrollArea::vertical().id_salt("map-side").max_height(height).auto_shrink(false).show(ui, |ui| {
                    self.properties(ui);
                    self.map_panel(ui, status);
                });
            });
        });
        if !ui.input(|i| i.pointer.any_down()) && self.map != self.committed {
            if self.undo.len() >= 64 {
                self.undo.remove(0);
            }
            self.undo.push(std::mem::replace(&mut self.committed, self.map.clone()));
        }
        let (undo, delete) = ui.input(|i| (i.modifiers.command && i.key_pressed(egui::Key::Z), i.key_pressed(egui::Key::Delete)));
        if ui.ctx().memory(|m| m.focused().is_none()) {
            if undo {
                if let Some(m) = self.undo.pop() {
                    self.committed = m.clone();
                    self.map = m;
                    self.selected = None;
                }
            }
            if let (true, Some(i)) = (delete, self.selected) {
                self.map.items.remove(i);
                self.selected = None;
            }
        }
    }

    /// Where a new item goes: on the ground in the middle of the view.
    fn here(&self) -> [f32; 3] {
        let (x, y) = (self.camera.target[0], self.camera.target[1]);
        [x, y, self.map.height_at(x, y)]
    }

    /// Where on the ground a pixel of the view looks (the view is orthographic: a straight ray along the view's depth).
    fn ground_under(&self, px: f32, py: f32) -> Option<[f32; 2]> {
        let scale = self.side as f32 * 0.5 / self.camera.reach;
        let (right, up) = self.camera.axes();
        // The view's depth axis toward the viewer, in the world.
        let toward = [up[1] * right[2] - up[2] * right[1], up[2] * right[0] - up[0] * right[2], up[0] * right[1] - up[1] * right[0]];
        let (sx, sy) = ((px - self.side as f32 / 2.0) / scale, -(py - self.side as f32 / 2.0) / scale);
        let base = [0, 1, 2].map(|k| self.camera.target[k] + right[k] * sx + up[k] * sy);
        let reach = self.map.ground.max(self.camera.reach * 4.0);
        let steps = 600;
        let mut last = None;
        for s in 0..=steps {
            let t = reach - 2.0 * reach * s as f32 / steps as f32;
            let p = [0, 1, 2].map(|k| base[k] + toward[k] * t);
            if p[2] <= self.map.height_at(p[0], p[1]) {
                return Some(last.unwrap_or([p[0], p[1]]));
            }
            last = Some([p[0], p[1]]);
        }
        None
    }

    fn add(&mut self, item: Item) {
        self.map.items.push(item);
        self.selected = Some(self.map.items.len() - 1);
    }

    fn item_list(&mut self, ui: &mut egui::Ui, height: f32, status: &mut String) {
        ui.label(RichText::new("Add").color(TEXT_DIM));
        let here = self.here();
        ui.horizontal_wrapped(|ui| {
            for (label, kind, size) in [("Box", Kind::Box, [100.0, 100.0, 100.0]), ("Wall", Kind::Box, [20.0, 400.0, 300.0]), ("Ramp", Kind::Wedge, [400.0, 400.0, 300.0]), ("Pillar", Kind::Cylinder, [60.0, 60.0, 300.0]), ("Rock", Kind::Sphere, [140.0, 120.0, 90.0])] {
                if ui.button(label).clicked() {
                    let shape = Shape::new(kind, label, [0.0, 0.0, size[2] / 2.0], size, [140, 135, 125]);
                    self.add(Item::new(label, here, What::Prop { shapes: vec![shape] }));
                }
            }
        });
        ui.horizontal_wrapped(|ui| {
            if ui.button("Spawn").clicked() {
                self.add(Item::new("Spawn", here, What::Spawn { team: 0 }));
            }
            if ui.button("Loot").clicked() {
                self.add(Item::new("Loot", here, What::Loot { tier: 2 }));
            }
            if ui.button("Lamp").clicked() {
                self.add(Item::new("Lamp", here, What::Lamp { color: [255, 200, 130], radius: 400.0, strength: 0.9 }));
            }
            for p in Plant::ALL {
                if ui.button(p.label()).clicked() {
                    let variant = self.map.items.len() as u32 * 7919;
                    self.add(Item::new(p.label(), here, What::Plant { kind: p, variant }));
                }
            }
            if ui.button("Party spot").clicked() {
                let slot = self.map.items.iter().filter(|i| matches!(i.what, What::Spot { .. })).count() as u32;
                self.add(Item::new(&format!("Party spot {}", slot + 1), here, What::Spot { slot }));
            }
        });
        if ui.button("Model...").on_hover_text("A Model Maker project (.rmodel.json) or a .glb, .gltf or .obj, as one prop").clicked() {
            if let Some(path) = rfd::FileDialog::new().add_filter("Model", &["json", "glb", "gltf", "obj"]).pick_file() {
                let name = path.file_stem().map(|s| s.to_string_lossy().replace(".rmodel", "")).unwrap_or_default();
                let shapes = if path.extension().is_some_and(|e| e.eq_ignore_ascii_case("json")) {
                    std::fs::read_to_string(&path).map_err(|e| e.to_string()).and_then(|t| serde_json::from_str::<modeler::Project>(&t).map_err(|e| format!("That is not a Model Maker project: {e}"))).map(|p| p.shapes)
                } else {
                    crate::import::read(&path).map(|parts| modeler::shapes_from(&parts, false, true))
                };
                match shapes {
                    Ok(shapes) if !shapes.is_empty() => {
                        *status = format!("Placed {name} ({} shapes).", shapes.len());
                        self.add(Item::new(&name, here, What::Prop { shapes }));
                    }
                    Ok(_) => *status = "That model has no shapes.".into(),
                    Err(e) => *status = e,
                }
            }
        }
        ui.add_space(6.0);
        ui.label(RichText::new(format!("In the map ({})", self.map.items.len())).color(TEXT_DIM));
        // The picked item's group opens, and its row comes into view, when it was picked in the view.
        let reveal = std::mem::take(&mut self.reveal).then_some(self.selected).flatten();
        let mut pick = None;
        let mut remove: Option<Vec<usize>> = None;
        egui::ScrollArea::vertical().id_salt("map-items").max_height(height - 150.0).auto_shrink(false).show(ui, |ui| {
            for (label, members) in groups(&self.map.items) {
                let holds = |i: Option<usize>| i.is_some_and(|i| members.contains(&i));
                let header = egui::CollapsingHeader::new(RichText::new(format!("{label} ({})", members.len())).strong())
                    .id_salt(("map-group", label))
                    // Plants (a forest) and other big groups start closed; the rest open.
                    .default_open(members.len() <= 30 && !members.iter().any(|&i| matches!(self.map.items[i].what, What::Plant { .. })))
                    .open(holds(reveal).then_some(true));
                header.show(ui, |ui| {
                    for &i in &members {
                        let row = ui.add_sized([196.0, 22.0], egui::Button::selectable(self.selected == Some(i), &self.map.items[i].name));
                        if row.clicked() {
                            pick = Some(i);
                        }
                        if reveal == Some(i) {
                            row.scroll_to_me(Some(egui::Align::Center));
                        }
                    }
                    if members.len() > 1 && ui.small_button(RichText::new(format!("Delete all {}", label.to_ascii_lowercase())).color(DANGER)).clicked() {
                        remove = Some(members.clone());
                    }
                });
            }
        });
        if let Some(i) = pick {
            self.selected = Some(i);
        }
        if let Some(mut gone) = remove {
            gone.sort_unstable();
            for i in gone.into_iter().rev() {
                self.map.items.remove(i);
            }
            self.selected = None;
        }
    }

    fn viewport(&mut self, ui: &mut egui::Ui) {
        let side = self.side;
        let (rect, response) = ui.allocate_exact_size(egui::vec2(side as f32, side as f32), egui::Sense::click_and_drag());
        let scale = side as f32 * 0.5 / self.camera.reach;
        let ctrl = ui.input(|i| i.modifiers.command);
        let sculpting = self.sculpt != Sculpt::Off && self.map.terrain.is_some();
        if !response.dragged() {
            self.last_scatter = None;
        }
        if sculpting && (response.dragged_by(egui::PointerButton::Primary) || response.clicked()) {
            if let Some(p) = response.interact_pointer_pos() {
                if let Some([x, y]) = self.ground_under(p.x - rect.min.x, p.y - rect.min.y) {
                    if response.drag_started() || response.clicked() {
                        self.flat_to = self.map.height_at(x, y);
                    }
                    let (ground, brush, strength, mode, flat_to) = (self.map.ground, self.brush, self.strength, self.sculpt, self.flat_to);
                    let material = self.material;
                    match mode {
                        // Scatter once per half a brush of travel, so a drag lays an even band and holding still adds no more.
                        Sculpt::Scatter => {
                            let moved = self.last_scatter.is_none_or(|[lx, ly]: [f32; 2]| ((lx - x).powi(2) + (ly - y).powi(2)).sqrt() > brush * 0.5);
                            if moved {
                                self.map.scatter(self.plant, x, y, brush, self.density, &mut self.rng);
                                self.last_scatter = Some([x, y]);
                            }
                        }
                        Sculpt::Clear => {
                            self.map.clear_plants(x, y, brush);
                            self.selected = None;
                        }
                        _ => {
                            if let Some(t) = &mut self.map.terrain {
                                match mode {
                                    Sculpt::Paint => t.paint(ground, x, y, brush, material),
                                    _ => t.sculpt(ground, x, y, brush, strength, mode, flat_to),
                                }
                            }
                        }
                    }
                }
            }
        } else if response.dragged_by(egui::PointerButton::Primary) {
            let d = response.drag_delta();
            match (ctrl, self.selected) {
                // Moves the picked item along the ground (and up and down when seen from the side).
                (true, Some(i)) => {
                    let (right, up) = self.camera.axes();
                    let item = &mut self.map.items[i];
                    for k in 0..3 {
                        item.position[k] += right[k] * d.x / scale - up[k] * d.y / scale;
                    }
                }
                _ => {
                    self.camera.yaw -= d.x * 0.012;
                    self.camera.pitch = (self.camera.pitch - d.y * 0.008).clamp(-1.5, 1.4);
                }
            }
        }
        if response.dragged_by(egui::PointerButton::Secondary) || response.dragged_by(egui::PointerButton::Middle) {
            let d = response.drag_delta();
            let (right, up) = self.camera.axes();
            for k in 0..3 {
                self.camera.target[k] -= right[k] * d.x / scale - up[k] * d.y / scale;
            }
        }
        if response.hovered() {
            let scroll = ui.input(|i| i.smooth_scroll_delta.y);
            if scroll != 0.0 {
                self.camera.reach = (self.camera.reach * (-scroll * 0.002).exp()).clamp(50.0, 20000.0);
            }
        }
        if response.clicked() && !sculpting {
            if let (Some(p), Some(frame)) = (response.interact_pointer_pos(), &self.frame) {
                let (x, y) = ((p.x - rect.min.x) as usize, (p.y - rect.min.y) as usize);
                if let Some(&id) = frame.ids.get(y * side + x) {
                    self.selected = usize::try_from(id).ok().and_then(|id| self.owners.get(id)).copied().filter(|&o| o != usize::MAX);
                    self.reveal = self.selected.is_some();
                }
            }
        }
        // Shapes are rebuilt when the map changes; the ground is never picked.
        if self.built.as_ref() != Some(&self.map) {
            let mut shapes = Vec::new();
            self.owners.clear();
            let items = self.map.items.clone();
            for (i, item) in items.iter().enumerate() {
                let drawn = match &item.what {
                    // A game prop is drawn as a prop of its one shape, read from the build.
                    What::Asset { path } => match self.asset_local(path) {
                        Some(shapes) => Item { what: What::Prop { shapes }, ..item.clone() }.shapes(),
                        None => Vec::new(),
                    },
                    _ => item.shapes(),
                };
                for s in drawn {
                    self.owners.push(i);
                    shapes.push(s);
                }
            }
            // The terrain and water are drawn with the rest (so hills hide what is behind them) but are no item.
            for s in self.map.terrain_shapes() {
                self.owners.push(usize::MAX);
                shapes.push(s);
            }
            self.meshes = shapes.into_iter().map(|s| {
                let m = modeler::mesh(&s);
                (s, m)
            }).collect();
            self.built = Some(self.map.clone());
        }
        let ground: Vec<Mesh> = (self.map.ground > 0.0 && self.map.terrain.is_none()).then(|| modeler::mesh(&self.map.scenery()[0])).into_iter().collect();
        // The picked item's shapes are the selection: tint the first one, and draw the ground under everything.
        let selected_shape = self.selected.and_then(|i| self.owners.iter().position(|&o| o == i));
        let lights = self.map.lights();
        let frame = modeler::render_lit(&self.meshes, None, &[], &lights, self.map.daylight, selected_shape, &self.camera, side);
        let frame = if ground.is_empty() { frame } else { self.with_ground(frame, &ground, &lights) };
        let image = egui::ColorImage::from_rgba_unmultiplied([side, side], &frame.image.rgba);
        match &mut self.view {
            Some(h) => h.set(image, egui::TextureOptions::LINEAR),
            None => self.view = Some(ui.ctx().load_texture("map-view", image, egui::TextureOptions::LINEAR)),
        }
        self.frame = Some(frame);
        let painter = ui.painter_at(rect);
        let sky = self.map.sky;
        painter.rect_filled(rect, 6.0, Color32::from_rgb(sky[0], sky[1], sky[2]));
        if let Some(h) = &self.view {
            painter.image(h.id(), rect, egui::Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(1.0, 1.0)), Color32::WHITE);
        }
        painter.rect_stroke(rect, 6.0, egui::Stroke::new(1.0, OUTLINE), egui::StrokeKind::Inside);
        ui.horizontal(|ui| {
            for (label, yaw, pitch) in [("Front", 0.0, -0.15), ("Side", -std::f32::consts::FRAC_PI_2, -0.15), ("Top", 0.0, -1.5)] {
                if ui.small_button(label).clicked() {
                    self.camera.yaw = yaw;
                    self.camera.pitch = pitch;
                }
            }
            if ui.small_button("Lobby camera").on_hover_text("Look through the map's camera").clicked() {
                self.camera = self.map.camera.into();
            }
            if ui.small_button("Set lobby camera here").on_hover_text("The lobby is seen from this view").clicked() {
                self.map.camera = self.camera.into();
            }
        });
    }

    /// The ground drawn under the scene: rendered alone, then laid behind every pixel the scene left empty.
    fn with_ground(&self, mut frame: modeler::Frame, ground: &[Mesh], lights: &[Light]) -> modeler::Frame {
        let shape = self.map.scenery().remove(0);
        let g = modeler::render_lit(&[(shape, ground[0].clone())], None, &[], lights, self.map.daylight, None, &self.camera, self.side);
        for (k, px) in frame.image.rgba.chunks_exact_mut(4).enumerate() {
            if px[3] == 0 && g.image.rgba[k * 4 + 3] != 0 {
                px.copy_from_slice(&g.image.rgba[k * 4..k * 4 + 4]);
            }
        }
        // A shape below the ground's top shows over it anyway: the ground is a backdrop, not part of the depth test.
        frame
    }

    fn properties(&mut self, ui: &mut egui::Ui) {
        let Some(i) = self.selected.filter(|&i| i < self.map.items.len()) else {
            modeler::panel(ui, "Item", |ui| {
                ui.label(RichText::new("Click something in the view or the list to edit it.").color(TEXT_DIM));
            });
            return;
        };
        let (mut duplicate, mut delete, mut drop) = (false, false, false);
        modeler::panel(ui, "Item", |ui| {
            let item = &mut self.map.items[i];
            ui.add(egui::TextEdit::singleline(&mut item.name).desired_width(f32::INFINITY));
            ui.label(RichText::new("Place (cm)").color(TEXT_DIM).size(12.0));
            ui.horizontal(|ui| {
                for (v, n) in item.position.iter_mut().zip(["fwd", "right", "up"]) {
                    ui.add(egui::DragValue::new(v).speed(5.0).prefix(format!("{n} ")).max_decimals(0));
                }
            });
            ui.add(egui::Slider::new(&mut item.yaw, -180.0..=180.0).text("turn").suffix("°"));
            ui.add(egui::Slider::new(&mut item.scale, 0.1..=10.0).logarithmic(true).text("scale"));
            match &mut item.what {
                What::Prop { shapes } => {
                    ui.label(RichText::new(format!("{} shapes", shapes.len())).color(TEXT_DIM).size(12.0));
                    if let [one] = shapes.as_mut_slice() {
                        ui.horizontal(|ui| {
                            ui.label(RichText::new("Colour").color(TEXT_DIM));
                            ui.color_edit_button_srgb(&mut one.color);
                        });
                    }
                }
                What::Spawn { team } => {
                    ui.add(egui::Slider::new(team, 0..=16).text("team (0: anyone)"));
                }
                What::Loot { tier } => {
                    ui.add(egui::Slider::new(tier, 0..=4).text("rarity (common to legendary)"));
                }
                What::Lamp { color, radius, strength } => {
                    ui.horizontal(|ui| {
                        ui.label(RichText::new("Colour").color(TEXT_DIM));
                        ui.color_edit_button_srgb(color);
                    });
                    ui.add(egui::Slider::new(radius, 50.0..=3000.0).text("reach (cm)"));
                    ui.add(egui::Slider::new(strength, 0.1..=3.0).text("brightness"));
                }
                What::Asset { path } => {
                    ui.label(RichText::new("From your 1.8.1 (drawn from the game, never copied):").color(TEXT_DIM).size(12.0));
                    ui.label(RichText::new(path.as_str()).monospace().size(12.0));
                }
                What::Plant { kind, variant } => {
                    ui.label(RichText::new(kind.label()).color(TEXT_DIM));
                    ui.add(egui::DragValue::new(variant).prefix("variant "));
                }
                What::Spot { slot } => {
                    ui.add(egui::Slider::new(slot, 0..=15).text("party slot (0 is you)"));
                }
            }
            ui.horizontal(|ui| {
                duplicate = ui.button("Duplicate").clicked();
                if ui.button("Drop to ground").clicked() {
                    drop = true;
                }
                delete = ui.button(RichText::new("Delete").color(DANGER)).on_hover_text("Delete key").clicked();
            });
        });
        if drop {
            let p = self.map.items[i].position;
            self.map.items[i].position[2] = self.map.height_at(p[0], p[1]);
        }
        if duplicate {
            let mut copy = self.map.items[i].clone();
            copy.position[0] += 100.0;
            self.add(copy);
        }
        if delete {
            self.map.items.remove(i);
            self.selected = None;
        }
    }

    fn map_panel(&mut self, ui: &mut egui::Ui, status: &mut String) {
        let mut preset = None;
        modeler::panel(ui, "Map", |ui| {
            ui.horizontal(|ui| {
                ui.label(RichText::new("Name").color(TEXT_DIM));
                ui.add(egui::TextEdit::singleline(&mut self.map.name).desired_width(200.0));
            });
            ui.horizontal(|ui| {
                ui.radio_value(&mut self.map.kind, "lobby".to_string(), "Lobby");
                ui.radio_value(&mut self.map.kind, "island".to_string(), "Island");
            });
            ui.horizontal(|ui| {
                ui.label(RichText::new("Sky").color(TEXT_DIM));
                ui.color_edit_button_srgb(&mut self.map.sky);
                ui.label(RichText::new("Ground").color(TEXT_DIM));
                ui.color_edit_button_srgb(&mut self.map.ground_color);
            });
            ui.add(egui::Slider::new(&mut self.map.ground, 0.0..=20000.0).text("ground size (cm)"));
            ui.add(egui::Slider::new(&mut self.map.daylight, 0.05..=1.2).text("daylight"));
            ui.separator();
            let mut hilly = self.map.terrain.is_some();
            if ui.checkbox(&mut hilly, "Terrain (hills in place of flat ground)").changed() {
                self.map.terrain = hilly.then(|| Terrain::flat(97));
                if !hilly {
                    self.sculpt = Sculpt::Off;
                }
            }
            if self.map.terrain.is_some() {
                ui.horizontal(|ui| {
                    if ui.button("Make an island").on_hover_text("Hills from this seed, rising from the water").clicked() {
                        self.map.terrain = Some(Terrain::island(97, self.seed, 1400.0));
                        self.map.water.get_or_insert(0.0);
                    }
                    ui.add(egui::DragValue::new(&mut self.seed).prefix("seed "));
                    if ui.button("Flatten").clicked() {
                        self.map.terrain = Some(Terrain::flat(97));
                    }
                });
                let mut wet = self.map.water.is_some();
                ui.horizontal(|ui| {
                    if ui.checkbox(&mut wet, "Water").changed() {
                        self.map.water = wet.then_some(0.0);
                    }
                    if let Some(w) = &mut self.map.water {
                        ui.add(egui::DragValue::new(w).speed(10.0).prefix("level ").suffix(" cm"));
                    }
                });
                ui.horizontal_wrapped(|ui| {
                    ui.label(RichText::new("Sculpt").color(TEXT_DIM));
                    for (mode, label) in [(Sculpt::Off, "Off"), (Sculpt::Raise, "Raise"), (Sculpt::Lower, "Lower"), (Sculpt::Smooth, "Smooth"), (Sculpt::Flatten, "Flatten"), (Sculpt::Paint, "Paint"), (Sculpt::Scatter, "Scatter"), (Sculpt::Clear, "Clear")] {
                        if ui.add(egui::Button::selectable(self.sculpt == mode, label)).clicked() {
                            self.sculpt = mode;
                        }
                    }
                });
                if self.sculpt == Sculpt::Scatter {
                    ui.horizontal_wrapped(|ui| {
                        for p in Plant::ALL {
                            if ui.add(egui::Button::selectable(self.plant == p, p.label())).clicked() {
                                self.plant = p;
                            }
                        }
                    });
                    ui.add(egui::Slider::new(&mut self.density, 1..=30).text("per dab"));
                }
                if self.sculpt == Sculpt::Clear {
                    ui.label(RichText::new("Removes plants and boulders under the brush; nothing else.").color(TEXT_DIM).size(12.0));
                }
                if self.sculpt == Sculpt::Paint {
                    ui.horizontal_wrapped(|ui| {
                        if ui.add(egui::Button::selectable(self.material == 0, "Auto")).on_hover_text("Back to colours by height and slope").clicked() {
                            self.material = 0;
                        }
                        for (k, (name, c)) in MATERIALS.iter().enumerate() {
                            let label = RichText::new(format!("■ {name}")).color(Color32::from_rgb(c[0], c[1], c[2]));
                            if ui.add(egui::Button::selectable(self.material == k as u8 + 1, label)).clicked() {
                                self.material = k as u8 + 1;
                            }
                        }
                    });
                }
                if self.sculpt != Sculpt::Off {
                    ui.add(egui::Slider::new(&mut self.brush, 100.0..=4000.0).text("brush (cm)"));
                    ui.add(egui::Slider::new(&mut self.strength, 1.0..=100.0).text("strength"));
                    ui.label(RichText::new("Left-drag on the ground to sculpt or paint; right-drag pans. Flatten levels to where the stroke began.").color(TEXT_DIM).size(12.0));
                }
                if ui.button("Drop everything to the ground").clicked() {
                    for i in 0..self.map.items.len() {
                        let p = self.map.items[i].position;
                        self.map.items[i].position[2] = self.map.height_at(p[0], p[1]);
                    }
                }
            }
            ui.separator();
            ui.horizontal(|ui| {
                ui.label(RichText::new("Start from").color(TEXT_DIM));
                if ui.button("Lobby").clicked() {
                    preset = Some(lobby());
                }
                if ui.button("Island").clicked() {
                    preset = Some(arena());
                }
                if ui.button("Hills").clicked() {
                    preset = Some(hills());
                }
            });
            for p in self.map.problems() {
                ui.label(RichText::new(p).color(DANGER));
            }
            ui.horizontal(|ui| {
                if ui.button("Open...").clicked() {
                    if let Some(path) = rfd::FileDialog::new().add_filter("Map", &["json"]).pick_file() {
                        match std::fs::read_to_string(&path).map_err(|e| e.to_string()).and_then(|t| serde_json::from_str::<Map>(&t).map_err(|e| format!("That is not a Retrora map: {e}"))) {
                            Ok(m) => {
                                preset = Some(m);
                                *status = format!("Opened {}.", path.display());
                                self.path = Some(path);
                            }
                            Err(e) => *status = e,
                        }
                    }
                }
                if ui.add(egui::Button::new(RichText::new("Save map...").strong()).fill(ACCENT)).clicked() {
                    if let Some(path) = rfd::FileDialog::new().add_filter("Map", &["json"]).set_file_name(format!("{}.rmap.json", modeler::file_stem(&self.map.name))).save_file() {
                        *status = match serde_json::to_string_pretty(&self.map).map_err(|e| e.to_string()).and_then(|t| std::fs::write(&path, t).map_err(|e| e.to_string())) {
                            Ok(()) => format!("Saved {}.", path.display()),
                            Err(e) => format!("Could not save: {e}"),
                        };
                        self.path = Some(path);
                    }
                }
                if ui.button("Export .glb...").on_hover_text("The scenery (ground and props), for Blender and other tools").clicked() {
                    match modeler::glb(&self.map.name, &self.map.scenery(), None) {
                        Ok(data) => {
                            if let Some(path) = rfd::FileDialog::new().add_filter("glTF", &["glb"]).set_file_name(format!("{}.glb", modeler::file_stem(&self.map.name))).save_file() {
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
            ui.label(RichText::new("A map file holds everything: props, spawns, loot, lamps, party spots and the lobby camera. Matches cannot load a custom map yet.").color(TEXT_DIM).size(12.0));
        });
        if let Some(m) = preset {
            self.camera = m.camera.into();
            self.map = m;
            self.selected = None;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_item_turns_scales_and_moves_its_shapes() {
        let item = Item { yaw: 90.0, scale: 2.0, ..Item::new("Box", [100.0, 0.0, 0.0], What::Prop { shapes: vec![Shape::new(Kind::Box, "b", [10.0, 0.0, 5.0], [4.0, 4.0, 4.0], [0, 0, 0])] }) };
        let s = &item.shapes()[0];
        // (10, 0) doubled and turned a quarter round about up is (0, 20); then moved to (100, 0).
        assert!((s.position[0] - 100.0).abs() < 1e-3 && (s.position[1] - 20.0).abs() < 1e-3 && (s.position[2] - 10.0).abs() < 1e-3, "{:?}", s.position);
        assert_eq!(s.size, [8.0, 8.0, 8.0]);
        assert_eq!(s.rotation[2], 90.0);
        // The shape's own mesh lands there too.
        let m = modeler::mesh(s);
        let cx = m.positions.iter().map(|p| p[0]).sum::<f32>() / m.positions.len() as f32;
        assert!((cx - 100.0).abs() < 0.5, "{cx}");
    }

    #[test]
    fn presets_are_complete_save_and_export() {
        for map in [lobby(), arena()] {
            assert!(map.problems().is_empty(), "{}: {:?}", map.name, map.problems());
            let text = serde_json::to_string(&map).unwrap();
            assert_eq!(serde_json::from_str::<Map>(&text).unwrap(), map);
            assert!(text.contains("\"type\":\"spawn\"") || text.contains("\"type\":\"spot\""));
            let data = modeler::glb(&map.name, &map.scenery(), None).unwrap();
            assert_eq!(&data[..4], b"glTF");
        }
        assert_eq!(lobby().lights().len(), 3);
        let mut empty = lobby();
        empty.items.retain(|i| !matches!(i.what, What::Spot { .. }));
        assert!(!empty.problems().is_empty(), "a lobby with no spot for you says so");
    }

    #[test]
    fn an_island_rises_from_the_water_and_the_brush_shapes_it() {
        let a = Terrain::island(65, 7, 1400.0);
        assert_eq!(a, Terrain::island(65, 7, 1400.0), "the same seed is the same island");
        assert_ne!(a, Terrain::island(65, 8, 1400.0));
        let mut map = hills();
        map.terrain = Some(a);
        let middle = map.height_at(0.0, 0.0);
        let edge = map.height_at(map.ground / 2.0, map.ground / 2.0);
        assert!(middle > 0.0 && edge < 0.0, "land in the middle {middle}, sea at the edge {edge}");
        // Between grid points the height is between its neighbours.
        let t = map.terrain.as_ref().unwrap();
        let cell = map.ground / (t.n - 1) as f32;
        let (x0, y0) = (-map.ground / 2.0 + 30.0 * cell, -map.ground / 2.0 + 30.0 * cell);
        let (h0, h1) = (t.at(30, 30), t.at(31, 30));
        let mid = map.height_at(x0 + cell / 2.0, y0);
        assert!(mid >= h0.min(h1) - 1e-3 && mid <= h0.max(h1) + 1e-3);
        // Raising at a grid point lifts it the full strength and leaves far ground alone.
        let spot = -map.ground / 2.0 + 43.0 * cell;
        let before = (map.height_at(spot, spot), map.height_at(-2000.0, 0.0));
        let ground = map.ground;
        map.terrain.as_mut().unwrap().sculpt(ground, spot, spot, 600.0, 50.0, Sculpt::Raise, 0.0);
        assert!((map.height_at(spot, spot) - before.0 - 50.0).abs() < 1e-3);
        assert_eq!(map.height_at(-2000.0, 0.0), before.1);
        // The preset's items stand on the ground, and it saves and exports with its terrain picture.
        let hills = hills();
        assert!(hills.problems().is_empty());
        for item in &hills.items {
            assert!((item.position[2] - hills.height_at(item.position[0], item.position[1])).abs() < 1e-3, "{}", item.name);
        }
        let text = serde_json::to_string(&hills).unwrap();
        assert_eq!(serde_json::from_str::<Map>(&text).unwrap(), hills);
        let shapes = hills.scenery();
        assert!(shapes.iter().any(|s| s.name == "Terrain" && s.texture.is_some()) && shapes.iter().any(|s| s.name == "Water"));
        let data = modeler::glb(&hills.name, &shapes, None).unwrap();
        assert_eq!(&data[..4], b"glTF");
        // The terrain mesh faces up.
        let m = modeler::mesh(&shapes[0]);
        let up = m.normals.iter().filter(|n| n[2] > 0.0).count();
        assert!(up > m.normals.len() * 9 / 10, "{up} of {}", m.normals.len());
    }

    #[test]
    fn painted_ground_shows_its_material_and_auto_takes_it_back() {
        let ground = 9600.0;
        let mut t = Terrain::flat(65);
        let cell = ground / 64.0;
        // The middle point, painted dirt; a point two brush widths away, untouched.
        t.paint(ground, 0.0, 0.0, cell * 3.0, 4);
        assert_eq!(t.paint.len(), 65 * 65);
        assert_eq!(t.paint[32 * 65 + 32], 4);
        assert_eq!(t.paint[32 * 65 + 40], 0);
        let pic = t.picture(None, cell);
        let dirt = MATERIALS[3].1;
        let px = pic.at(32, 32);
        assert!((0..3).all(|k| (px[k] as i32 - dirt[k] as i32).abs() < 30), "{px:?} vs {dirt:?}");
        assert_ne!(pic.at(40, 32), px, "unpainted ground keeps its own colour");
        // It saves with the map; painting Auto over it clears the layer.
        let map = Map { terrain: Some(t.clone()), ..hills() };
        assert_eq!(serde_json::from_str::<Map>(&serde_json::to_string(&map).unwrap()).unwrap(), map);
        t.paint(ground, 0.0, 0.0, cell * 3.0, 0);
        assert!(t.paint.is_empty(), "nothing painted is stored as nothing");
        // The preset is painted: a stone landing in the middle.
        let h = hills();
        let ht = h.terrain.as_ref().unwrap();
        assert_eq!(ht.paint[(ht.n / 2) * ht.n + ht.n / 2], 5);
        // And the dirt path shows between the landing and the cabin (the landing does not cover it).
        let cell = h.ground / (ht.n - 1) as f32;
        let on = |x: f32, y: f32| ht.paint[(((y + h.ground / 2.0) / cell).round() as usize) * ht.n + ((x + h.ground / 2.0) / cell).round() as usize];
        assert_eq!(on(-240.0, 400.0), 4);
    }

    #[test]
    fn plants_vary_by_variant_and_scatter_onto_dry_ground() {
        assert_eq!(plant_shapes(Plant::Pine, 3), plant_shapes(Plant::Pine, 3), "a variant is always the same tree");
        assert_ne!(plant_shapes(Plant::Pine, 3), plant_shapes(Plant::Pine, 4));
        for p in Plant::ALL {
            assert!(plant_shapes(p, 1).iter().all(|s| s.segments == 8), "{p:?} is low-poly");
        }
        let mut map = hills();
        map.items.clear();
        let mut rng = 12345;
        let placed = map.scatter(Plant::Oak, 2000.0, 2000.0, 1200.0, 20, &mut rng);
        assert!(placed > 0);
        assert_eq!(map.items.len(), placed as usize);
        for i in &map.items {
            let d = ((i.position[0] - 2000.0).powi(2) + (i.position[1] - 2000.0).powi(2)).sqrt();
            assert!(d <= 1200.0 + 1e-3, "inside the brush");
            assert!((i.position[2] - map.height_at(i.position[0], i.position[1])).abs() < 1e-3, "on the ground");
            assert!(i.position[2] > map.water.unwrap() + 60.0, "out of the water and off the beach");
        }
        // In the open sea nothing grows.
        let edge = map.ground / 2.0 - 100.0;
        assert_eq!(map.scatter(Plant::Pine, edge, edge, 80.0, 10, &mut rng), 0);
        // Clearing takes the plants under the brush and leaves others and other items.
        map.items.push(Item::new("Spawn", [2000.0, 2000.0, 0.0], What::Spawn { team: 0 }));
        let removed = map.clear_plants(2000.0, 2000.0, 1300.0);
        assert_eq!(removed, placed as usize);
        assert_eq!(map.items.len(), 1);
        // The preset is wooded, its trees on land, its landing and path kept clear; the plants export as scenery.
        let h = hills();
        let plants: Vec<&Item> = h.items.iter().filter(|i| matches!(i.what, What::Plant { .. })).collect();
        assert!(plants.len() > 100, "{}", plants.len());
        assert!(plants.iter().all(|i| (i.position[0].powi(2) + i.position[1].powi(2)).sqrt() > 500.0));
        assert!(h.scenery().len() > plants.len());
        assert_eq!(serde_json::from_str::<Map>(&serde_json::to_string(&h).unwrap()).unwrap(), h);
    }

    #[test]
    fn the_list_groups_every_item_once_in_a_fixed_order() {
        let h = hills();
        let g = groups(&h.items);
        let labels: Vec<&str> = g.iter().map(|x| x.0).collect();
        assert_eq!(labels, ["Spawns", "Loot", "Props", "Pines", "Oaks", "Bushes", "Boulders", "Flowers"], "no party spots or lamps on this island");
        let mut all: Vec<usize> = g.iter().flat_map(|x| x.1.clone()).collect();
        all.sort_unstable();
        assert_eq!(all, (0..h.items.len()).collect::<Vec<_>>(), "every item exactly once");
        assert_eq!(g[0].1.len(), 6);
        assert!(g.iter().find(|x| x.0 == "Pines").unwrap().1.iter().all(|&i| matches!(h.items[i].what, What::Plant { kind: Plant::Pine, .. })));
        assert_eq!(groups(&lobby().items)[0].0, "Party spots");
        assert!(groups(&[]).is_empty());
    }

    #[test]
    fn a_game_prop_is_named_in_the_map_and_never_exported() {
        let mut maker = MapMaker::default();
        maker.place_asset("athena/props/meshes/sm_crate");
        let item = maker.map().items.last().unwrap();
        assert_eq!(item.what, What::Asset { path: "athena/props/meshes/sm_crate".into() });
        assert_eq!(item.name, "sm_crate");
        assert!(item.shapes().is_empty(), "a map item alone draws nothing: the maker reads it from the build");
        // The map file only names it; the scenery export has nothing of it.
        let text = serde_json::to_string(maker.map()).unwrap();
        assert!(text.contains("\"type\":\"asset\"") && text.contains("sm_crate"));
        assert_eq!(serde_json::from_str::<Map>(&text).unwrap(), *maker.map());
        let before = lobby().scenery().len();
        assert_eq!(maker.map().scenery().len(), before);
        assert!(groups(&maker.map().items).iter().any(|g| g.0 == "Game props"));
    }

    #[test]
    #[ignore]
    fn a_real_game_prop_reads_as_one_standing_shape() {
        let Some(folder) = crate::paks::find_181() else { return };
        let paks = crate::paks::Paks::open(&folder).unwrap();
        let shapes = asset_shape(&paks, "abilities/player/constructor/actives/decoy/meshes/constr_decoy").expect("the decoy mesh reads");
        let triangles: usize = shapes.iter().map(|s| modeler::mesh(s).indices.len() / 3).sum();
        assert!(triangles > 1000, "{triangles}");
        let m = modeler::mesh(&shapes[0]);
        assert!(m.positions.iter().map(|p| p[2]).fold(f32::MAX, f32::min).abs() < 50.0, "it stands near its origin");
        // Its sections are painted from the build.
        assert!(shapes.iter().any(|s| s.texture.is_some()), "no section found its texture");
        println!("{} sections, {} textured, {triangles} triangles", shapes.len(), shapes.iter().filter(|s| s.texture.is_some()).count());
    }

    #[test]
    fn a_lamp_lights_what_is_near_it() {
        let wall = Shape::new(Kind::Box, "Wall", [0.0, 0.0, 0.0], [10.0, 200.0, 200.0], [200, 200, 200]);
        let shapes = vec![(wall.clone(), modeler::mesh(&wall))];
        let camera = Camera { yaw: 0.0, pitch: 0.0, reach: 120.0, target: [0.0; 3] };
        let dark = modeler::render_lit(&shapes, None, &[], &[], 0.3, None, &camera, 64);
        let lamp = Light { position: [60.0, 0.0, 0.0], color: [255, 120, 40], radius: 200.0, strength: 1.0 };
        let lit = modeler::render_lit(&shapes, None, &[], &[lamp], 0.3, None, &camera, 64);
        let (d, l) = (dark.image.at(32, 32), lit.image.at(32, 32));
        assert!(l[0] > d[0] + 60 && l[0] > l[2], "warm and brighter: {d:?} -> {l:?}");
    }
}

