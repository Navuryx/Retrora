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
        let mut out = Vec::new();
        if self.ground > 0.0 {
            out.push(Shape::new(Kind::Box, "Ground", [0.0, 0.0, -10.0], [self.ground, self.ground, 20.0], self.ground_color));
        }
        out.extend(self.items.iter().filter(|i| matches!(i.what, What::Prop { .. })).flat_map(Item::shapes));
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
    }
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
        }
    }
}

impl MapMaker {
    pub fn show(&mut self, ui: &mut egui::Ui, status: &mut String) {
        heading(ui, "Map and lobby maker", "Lay out a lobby or a small island: props, spawns, loot, lamps and party spots. Drag to turn the view, right-drag to pan, scroll to zoom, click to pick, Ctrl-drag to move.");
        if std::env::var("RETRORA_CREATOR_MAP").is_ok_and(|m| m == "arena") && self.path.is_none() && self.map.name == "Moonlit Stage" {
            self.map = arena();
            self.camera = self.map.camera.into();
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
        [self.camera.target[0], self.camera.target[1], 0.0]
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
        egui::ScrollArea::vertical().id_salt("map-items").max_height(height - 150.0).auto_shrink(false).show(ui, |ui| {
            for (i, item) in self.map.items.iter().enumerate() {
                let tag = match item.what {
                    What::Prop { .. } => "",
                    What::Spawn { .. } => "  (spawn)",
                    What::Loot { .. } => "  (loot)",
                    What::Lamp { .. } => "  (lamp)",
                    What::Spot { .. } => "  (party)",
                };
                if ui.add_sized([206.0, 22.0], egui::Button::selectable(self.selected == Some(i), format!("{}{tag}", item.name))).clicked() {
                    self.selected = Some(i);
                }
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
        if response.clicked() {
            if let (Some(p), Some(frame)) = (response.interact_pointer_pos(), &self.frame) {
                let (x, y) = ((p.x - rect.min.x) as usize, (p.y - rect.min.y) as usize);
                if let Some(&id) = frame.ids.get(y * side + x) {
                    self.selected = usize::try_from(id).ok().and_then(|id| self.owners.get(id)).copied();
                }
            }
        }
        // Shapes are rebuilt when the map changes; the ground is never picked.
        if self.built.as_ref() != Some(&self.map) {
            let mut shapes = Vec::new();
            self.owners.clear();
            for (i, item) in self.map.items.iter().enumerate() {
                for s in item.shapes() {
                    self.owners.push(i);
                    shapes.push(s);
                }
            }
            self.meshes = shapes.into_iter().map(|s| {
                let m = modeler::mesh(&s);
                (s, m)
            }).collect();
            self.built = Some(self.map.clone());
        }
        let ground: Vec<Mesh> = (self.map.ground > 0.0).then(|| modeler::mesh(&self.map.scenery()[0])).into_iter().collect();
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
        let (mut duplicate, mut delete) = (false, false);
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
                What::Spot { slot } => {
                    ui.add(egui::Slider::new(slot, 0..=15).text("party slot (0 is you)"));
                }
            }
            ui.horizontal(|ui| {
                duplicate = ui.button("Duplicate").clicked();
                delete = ui.button(RichText::new("Delete").color(DANGER)).on_hover_text("Delete key").clicked();
            });
        });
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
            ui.horizontal(|ui| {
                ui.label(RichText::new("Start from").color(TEXT_DIM));
                if ui.button("Lobby").clicked() {
                    preset = Some(lobby());
                }
                if ui.button("Island").clicked() {
                    preset = Some(arena());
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
