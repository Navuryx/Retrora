//! The Asset viewer page: browse the 1.8.1 build the player installed, read in place: find any package by name, and see what it
//! is. A texture shows as a picture, a static or skeletal mesh turns in 3D, a sound plays, and anything else shows its exports and
//! their properties. View only: nothing is copied out of the game (the official assets rule).

use crate::modeler::{self, Camera, Kind, Mesh, Shape};
use crate::{heading, paks, ACCENT, OUTLINE, SURFACE_HIGH, TEXT_DIM};
use eframe::egui::{self, Color32, RichText};
use retrora_web::package::{Package, Value};

/// What the list shows, by the build's own naming (a guess from the path; the package itself says what it is when opened).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Filter {
    All,
    Textures,
    Meshes,
    Sounds,
    Animations,
}

impl Filter {
    const ALL: [Filter; 5] = [Filter::All, Filter::Textures, Filter::Meshes, Filter::Sounds, Filter::Animations];

    fn label(self) -> &'static str {
        match self {
            Filter::All => "All",
            Filter::Textures => "Textures",
            Filter::Meshes => "Meshes",
            Filter::Sounds => "Sounds",
            Filter::Animations => "Animations",
        }
    }

    pub fn keeps(self, path: &str) -> bool {
        let name = path.rsplit('/').next().unwrap_or(path);
        let starts = |prefixes: &[&str]| prefixes.iter().any(|p| name.starts_with(p));
        // A folder anywhere in the path, the first one included.
        let folder = |f: &str| path.starts_with(&format!("{f}/")) || path.contains(&format!("/{f}/"));
        match self {
            Filter::All => true,
            Filter::Textures => starts(&["t_", "tx_"]) || folder("textures"),
            Filter::Meshes => starts(&["sm_", "sk_", "s_"]) || folder("meshes"),
            Filter::Sounds => folder("sounds") || folder("audio") || starts(&["sw_", "a_"]),
            Filter::Animations => folder("animation") || starts(&["anim_", "am_"]),
        }
    }
}

/// An opened package, as shown.
enum Shown {
    Texture { handle: egui::TextureHandle, w: u32, h: u32 },
    Mesh { shapes: Vec<(Shape, Mesh)>, triangles: usize },
    Sound { song: Option<crate::song::Song>, bytes: usize, error: Option<String> },
    Nothing,
}

pub struct AssetViewer {
    paks: Option<paks::Paks>,
    looked: bool,
    all: Vec<String>,
    search: String,
    filter: Filter,
    found: Vec<usize>,
    /// The search and filter `found` was made for.
    found_for: Option<(String, Filter)>,
    selected: Option<String>,
    shown: Shown,
    /// The package's exports and their properties, as text.
    details: Vec<String>,
    camera: Camera,
    view: Option<egui::TextureHandle>,
    side: usize,
    /// "Place in the map" was pressed for this package (the app hands it to the map maker).
    pub place_request: Option<String>,
    /// Whether the open mesh is a static mesh (only those can be placed).
    static_mesh: bool,
}

impl Default for AssetViewer {
    fn default() -> Self {
        Self {
            paks: None,
            looked: false,
            all: Vec::new(),
            search: String::new(),
            filter: Filter::All,
            found: Vec::new(),
            found_for: None,
            selected: None,
            shown: Shown::Nothing,
            details: Vec::new(),
            camera: Camera::default(),
            view: None,
            side: 420,
            place_request: None,
            static_mesh: false,
        }
    }
}

/// A mesh from the engine's readers (flat position, normal and index lists) as the renderer's, in the Model Maker's space.
pub fn to_mesh(positions: &[f32], normals: &[f32], indices: &[u32], skeletal: bool) -> Mesh {
    let place = |c: &[f32]| if skeletal { crate::rig::to_model([c[0], c[1], c[2]]) } else { [c[0], c[1], c[2]] };
    let p: Vec<[f32; 3]> = positions.chunks_exact(3).map(place).collect();
    let mut n: Vec<[f32; 3]> = normals.chunks_exact(3).map(place).collect();
    n.resize(p.len(), [0.0, 0.0, 1.0]);
    let indices: Vec<u32> = indices.chunks_exact(3).filter(|t| t.iter().all(|&i| (i as usize) < p.len())).flatten().copied().collect();
    Mesh { split: p.len(), uvs: vec![[0.0, 0.0]; p.len()], positions: p, normals: n, indices }
}

/// A camera that frames these meshes: aimed at their middle, far enough to see them whole.
pub fn framing(meshes: &[(Shape, Mesh)]) -> Camera {
    let (mut lo, mut hi) = ([f32::MAX; 3], [f32::MIN; 3]);
    for p in meshes.iter().flat_map(|m| &m.1.positions) {
        for k in 0..3 {
            lo[k] = lo[k].min(p[k]);
            hi[k] = hi[k].max(p[k]);
        }
    }
    if lo[0] > hi[0] {
        return Camera::default();
    }
    let reach = (0..3).map(|k| hi[k] - lo[k]).fold(1.0f32, f32::max) * 0.65;
    Camera { yaw: 0.6, pitch: -0.25, reach, target: [0, 1, 2].map(|k| (lo[k] + hi[k]) / 2.0) }
}

/// A property value as a short line of text.
pub fn value_text(v: &Value) -> String {
    let text = match v {
        Value::Bool(b) => b.to_string(),
        Value::Int(i) => i.to_string(),
        Value::Float(f) => format!("{f}"),
        Value::Name(s) | Value::Str(s) => s.clone(),
        Value::Vec3(x, y, z) => format!("({x}, {y}, {z})"),
        Value::Vec4(x, y, z, w) => format!("({x}, {y}, {z}, {w})"),
        Value::Color(c) => format!("#{:02x}{:02x}{:02x}{:02x}", c[0], c[1], c[2], c[3]),
        Value::IntPoint(x, y) => format!("({x}, {y})"),
        Value::Strs(s) => format!("[{}]", s.join(", ")),
        Value::Refs(r) => format!("{} references", r.len()),
        Value::Structs(s) => format!("{} entries", s.len()),
        other => format!("{other:?}"),
    };
    text.chars().take(160).collect()
}

/// Each export's name and class, and its properties under it.
pub fn describe(pkg: &Package) -> Vec<String> {
    let mut out = Vec::new();
    for e in &pkg.exports {
        out.push(format!("{} ({})", e.name, pkg.class_name(e)));
        if let Some((props, _)) = pkg.properties(pkg.export_bytes(e)) {
            let mut keys: Vec<&String> = props.keys().collect();
            keys.sort();
            for k in keys {
                out.push(format!("    {k} = {}", value_text(&props[k])));
            }
        }
    }
    out
}

impl AssetViewer {
    fn open_paks(&mut self, folder: &std::path::Path, status: &mut String) {
        match paks::Paks::open(folder) {
            Ok(p) => {
                self.all = p.paths();
                *status = format!("{} packages in {}.", self.all.len(), p.folder.display());
                self.paks = Some(p);
                self.found_for = None;
            }
            Err(e) => *status = e,
        }
    }

    pub fn show(&mut self, ui: &mut egui::Ui, status: &mut String) {
        heading(ui, "Asset viewer", "Browse the 1.8.1 you installed: textures, meshes, sounds and every package's properties. View only; nothing is copied out.");
        if !self.looked {
            self.looked = true;
            if let Some(folder) = paks::find_181() {
                self.open_paks(&folder, status);
            }
            // Screenshot runs (`RETRORA_CREATOR_ASSET=<package path>`).
            if let Ok(path) = std::env::var("RETRORA_CREATOR_ASSET") {
                let ctx = ui.ctx().clone();
                self.open(&path, &ctx, status);
            }
        }
        if self.paks.is_none() {
            modeler::panel(ui, "Your 1.8.1 build", |ui| {
                ui.label(RichText::new("The viewer reads the build you installed with Retrora, where it is.").color(TEXT_DIM));
                if ui.button("Choose the build's folder...").clicked() {
                    if let Some(folder) = rfd::FileDialog::new().pick_folder().and_then(|f| paks::paks_beside(&f)) {
                        self.open_paks(&folder, status);
                    }
                }
            });
            return;
        }
        let height = ui.available_height();
        ui.horizontal_top(|ui| {
            ui.allocate_ui_with_layout(egui::vec2(380.0, height), egui::Layout::top_down(egui::Align::Min), |ui| {
                ui.set_width(380.0);
                self.list(ui, height, status);
            });
            ui.add_space(10.0);
            ui.allocate_ui_with_layout(egui::vec2(ui.available_width(), height), egui::Layout::top_down(egui::Align::Min), |ui| {
                self.preview(ui, height, status);
            });
        });
    }

    fn list(&mut self, ui: &mut egui::Ui, height: f32, status: &mut String) {
        ui.add(egui::TextEdit::singleline(&mut self.search).hint_text("Search, e.g. pickaxe or t_ or /athena/").desired_width(f32::INFINITY));
        ui.horizontal(|ui| {
            for f in Filter::ALL {
                if ui.add(egui::Button::selectable(self.filter == f, f.label())).clicked() {
                    self.filter = f;
                }
            }
        });
        let key = (self.search.trim().to_ascii_lowercase(), self.filter);
        if self.found_for.as_ref() != Some(&key) {
            let words: Vec<&str> = key.0.split_whitespace().collect();
            self.found = (0..self.all.len()).filter(|&i| self.filter.keeps(&self.all[i]) && words.iter().all(|w| self.all[i].contains(w))).collect();
            self.found_for = Some(key);
        }
        ui.label(RichText::new(format!("{} of {}", self.found.len(), self.all.len())).color(TEXT_DIM).size(12.0));
        let mut pick = None;
        egui::ScrollArea::vertical().id_salt("asset-list").max_height(height - 70.0).auto_shrink(false).show_rows(ui, 18.0, self.found.len(), |ui, rows| {
            for row in rows {
                let path = &self.all[self.found[row]];
                let selected = self.selected.as_deref() == Some(path.as_str());
                let name = path.rsplit('/').next().unwrap_or(path);
                if ui.add(egui::Button::selectable(selected, RichText::new(name).size(12.5))).on_hover_text(path).clicked() {
                    pick = Some(path.clone());
                }
            }
        });
        if let Some(path) = pick {
            let ctx = ui.ctx().clone();
            self.open(&path, &ctx, status);
        }
    }

    fn open(&mut self, path: &str, ctx: &egui::Context, status: &mut String) {
        self.selected = Some(path.to_string());
        self.shown = Shown::Nothing;
        self.details.clear();
        let Some(pkg) = self.paks.as_ref().and_then(|p| p.package(path)) else {
            *status = format!("{path} does not read.");
            return;
        };
        self.details = describe(&pkg);
        let class = pkg.exports.iter().map(|e| pkg.class_name(e).to_string()).find(|c| matches!(c.as_str(), "Texture2D" | "StaticMesh" | "SkeletalMesh" | "SoundWave")).unwrap_or_default();
        self.shown = match class.as_str() {
            "Texture2D" => match retrora_web::scene::decode_texture_max(&pkg, 1024) {
                Some((w, h, rgba)) => {
                    let image = egui::ColorImage::from_rgba_unmultiplied([w as usize, h as usize], &rgba);
                    Shown::Texture { handle: ctx.load_texture("asset-texture", image, egui::TextureOptions::LINEAR), w, h }
                }
                None => Shown::Nothing,
            },
            "StaticMesh" | "SkeletalMesh" => {
                self.static_mesh = class == "StaticMesh";
                let mesh = if class == "StaticMesh" {
                    retrora_web::mesh::read(&pkg).map(|m| to_mesh(&m.positions, &m.normals, &m.indices, false))
                } else {
                    retrora_web::skeletal::read(&pkg).map(|m| to_mesh(&m.positions, &m.normals, &m.indices, true))
                };
                match mesh {
                    Some(m) if !m.indices.is_empty() => {
                        let triangles = m.indices.len() / 3;
                        let shapes = vec![(Shape::new(Kind::Imported, "Mesh", [0.0; 3], [1.0; 3], [176, 180, 190]), m)];
                        self.camera = framing(&shapes);
                        Shown::Mesh { shapes, triangles }
                    }
                    _ => Shown::Nothing,
                }
            }
            "SoundWave" => match retrora_web::sound::ogg_stream(&pkg.uexp, &pkg.ubulk) {
                Some(ogg) => match crate::song::Song::open("ogg", &ogg) {
                    Ok(song) => Shown::Sound { song: Some(song), bytes: ogg.len(), error: None },
                    Err(e) => Shown::Sound { song: None, bytes: ogg.len(), error: Some(e) },
                },
                None => Shown::Nothing,
            },
            _ => Shown::Nothing,
        };
        *status = format!("{path}: {}", if class.is_empty() { pkg.exports.first().map(|e| pkg.class_name(e).to_string()).unwrap_or_default() } else { class });
    }

    fn preview(&mut self, ui: &mut egui::Ui, height: f32, _status: &mut String) {
        let Some(path) = self.selected.clone() else {
            ui.label(RichText::new("Pick a package on the left.").color(TEXT_DIM));
            return;
        };
        ui.label(RichText::new(&path).strong());
        let side = (ui.available_width().min(height * 0.62)).max(200.0) as usize;
        self.side = side;
        match &mut self.shown {
            Shown::Texture { handle, w, h } => {
                ui.label(RichText::new(format!("Texture, {w}x{h}")).color(TEXT_DIM));
                let scale = (side as f32 / *w.max(h) as f32).min(4.0);
                let size = egui::vec2(*w as f32 * scale, *h as f32 * scale);
                let (rect, _) = ui.allocate_exact_size(size, egui::Sense::hover());
                // A checkerboard shows where the picture is see-through.
                let painter = ui.painter_at(rect);
                let cell = 12.0;
                for y in 0..(size.y / cell).ceil() as i32 {
                    for x in 0..(size.x / cell).ceil() as i32 {
                        let c = if (x + y) % 2 == 0 { Color32::from_gray(60) } else { Color32::from_gray(80) };
                        painter.rect_filled(egui::Rect::from_min_size(rect.min + egui::vec2(x as f32 * cell, y as f32 * cell), egui::vec2(cell, cell)).intersect(rect), 0.0, c);
                    }
                }
                painter.image(handle.id(), rect, egui::Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(1.0, 1.0)), Color32::WHITE);
            }
            Shown::Mesh { shapes, triangles } => {
                ui.horizontal(|ui| {
                    ui.label(RichText::new(format!("Mesh, {triangles} triangles. Drag to turn, scroll to zoom.")).color(TEXT_DIM));
                    if self.static_mesh && ui.add(egui::Button::new("Place in the map").fill(ACCENT)).on_hover_text("Adds it to the map maker's map as a game prop: drawn from your build, never copied").clicked() {
                        self.place_request = Some(path.clone());
                    }
                });
                let (rect, response) = ui.allocate_exact_size(egui::vec2(side as f32, side as f32), egui::Sense::drag());
                if response.dragged() {
                    let d = response.drag_delta();
                    self.camera.yaw -= d.x * 0.012;
                    self.camera.pitch = (self.camera.pitch - d.y * 0.008).clamp(-1.4, 1.4);
                }
                if response.hovered() {
                    let scroll = ui.input(|i| i.smooth_scroll_delta.y);
                    if scroll != 0.0 {
                        self.camera.reach = (self.camera.reach * (-scroll * 0.002).exp()).clamp(1.0, 100_000.0);
                    }
                }
                let frame = modeler::render(shapes, None, None, &self.camera, side);
                let image = egui::ColorImage::from_rgba_unmultiplied([side, side], &frame.image.rgba);
                match &mut self.view {
                    Some(h) => h.set(image, egui::TextureOptions::LINEAR),
                    None => self.view = Some(ui.ctx().load_texture("asset-view", image, egui::TextureOptions::LINEAR)),
                }
                let painter = ui.painter_at(rect);
                painter.rect_filled(rect, 6.0, SURFACE_HIGH);
                if let Some(h) = &self.view {
                    painter.image(h.id(), rect, egui::Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(1.0, 1.0)), Color32::WHITE);
                }
                painter.rect_stroke(rect, 6.0, egui::Stroke::new(1.0, OUTLINE), egui::StrokeKind::Inside);
            }
            Shown::Sound { song, bytes, error } => {
                ui.label(RichText::new(format!("Sound, Ogg Vorbis, {} KB", *bytes / 1024)).color(TEXT_DIM));
                match song {
                    Some(s) => {
                        ui.horizontal(|ui| {
                            if ui.add(egui::Button::new("Play").fill(ACCENT)).clicked() {
                                let _ = s.play_from(0.0);
                            }
                            if ui.button("Stop").clicked() {
                                s.pause();
                            }
                            ui.label(RichText::new(format!("{:.1} s", s.seconds())).color(TEXT_DIM));
                        });
                    }
                    None => {
                        ui.label(RichText::new(format!("{} Windows needs an Ogg Vorbis codec to play the game's sounds.", error.as_deref().unwrap_or(""))).color(TEXT_DIM));
                    }
                }
            }
            Shown::Nothing => {}
        }
        ui.add_space(6.0);
        ui.label(RichText::new("Exports and properties").color(TEXT_DIM));
        egui::ScrollArea::vertical().id_salt("asset-details").auto_shrink(false).show_rows(ui, 16.0, self.details.len(), |ui, rows| {
            for row in rows {
                ui.label(RichText::new(&self.details[row]).monospace().size(12.0));
            }
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn filters_guess_from_the_builds_own_names() {
        assert!(Filter::Textures.keeps("athena/heroes/textures/t_soldier_d"));
        assert!(Filter::Meshes.keeps("athena/heroes/meshes/bodies/sk_m_med_soldier"));
        assert!(Filter::Sounds.keeps("sounds/ui/sw_click"));
        assert!(Filter::Animations.keeps("animation/game/mainplayer/emotes/dancemoves"));
        assert!(!Filter::Textures.keeps("athena/heroes/meshes/sk_body"));
        assert!(Filter::All.keeps("anything"));
    }

    #[test]
    fn a_mesh_is_framed_whole_and_values_read_as_text() {
        // A triangle from the engine's flat lists; a skeletal one turns into the Model Maker's space.
        let m = to_mesh(&[0.0, 0.0, 0.0, 100.0, 0.0, 0.0, 0.0, 0.0, 50.0], &[], &[0, 1, 2, 7, 8, 9], false);
        assert_eq!((m.positions.len(), m.indices.len(), m.normals.len()), (3, 3, 3), "a triangle past the vertices is dropped");
        let k = to_mesh(&[10.0, 20.0, 30.0], &[], &[], true);
        assert_eq!(k.positions[0], crate::rig::to_model([10.0, 20.0, 30.0]));
        let c = framing(&[(Shape::new(Kind::Imported, "m", [0.0; 3], [1.0; 3], [0, 0, 0]), m)]);
        assert_eq!(c.target, [50.0, 0.0, 25.0]);
        assert!((c.reach - 65.0).abs() < 1e-3);
        assert_eq!(value_text(&Value::Vec3(1.0, 2.0, 3.0)), "(1, 2, 3)");
        assert_eq!(value_text(&Value::Color([255, 0, 16, 255])), "#ff0010ff");
        assert_eq!(value_text(&Value::Str("x".repeat(500))).len(), 160, "long values are cut short");
    }

    #[test]
    #[ignore]
    fn the_real_build_lists_and_opens_each_kind() {
        let Some(folder) = paks::find_181() else { return };
        let p = paks::Paks::open(&folder).unwrap();
        let all = p.paths();
        assert!(all.len() > 1000, "{}", all.len());
        for (filter, class) in [(Filter::Textures, "Texture2D"), (Filter::Meshes, "StaticMesh"), (Filter::Sounds, "SoundWave")] {
            let found = all.iter().filter(|x| filter.keeps(x)).find_map(|x| p.package(x).filter(|pkg| pkg.exports.iter().any(|e| pkg.class_name(e) == class)).map(|pkg| (x.clone(), pkg)));
            let (path, pkg) = found.unwrap_or_else(|| panic!("no {class}"));
            assert!(!describe(&pkg).is_empty(), "{path}");
            match class {
                "Texture2D" => assert!(retrora_web::scene::decode_texture_max(&pkg, 256).is_some(), "{path}"),
                "StaticMesh" => assert!(retrora_web::mesh::read(&pkg).is_some_and(|m| !m.indices.is_empty()), "{path}"),
                _ => assert!(retrora_web::sound::ogg_stream(&pkg.uexp, &pkg.ubulk).is_some_and(|o| o.starts_with(b"OggS")), "{path}"),
            }
            println!("{class}: {path}");
        }
    }
}
