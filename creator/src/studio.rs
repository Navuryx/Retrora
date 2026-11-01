//! The Skin Studio page: pick an official 1.8.1 outfit from the player's own build, paint its textures, turn it in 3D, save a pack.
//! The data and the drawing are `skin.rs`; this is the window.

use crate::{card, heading, pack, paks, skin, ACCENT, DANGER, OK, OUTLINE, SURFACE_HIGH, TEXT_DIM};
use eframe::egui::{self, Color32, RichText};

#[derive(Clone, Copy, PartialEq, Eq)]
enum Tool {
    Brush,
    Eraser,
    Recolor,
    Picker,
}

const UNDO_STEPS: usize = 24;

pub struct Studio {
    paks: Option<paks::Paks>,
    looked: bool,
    outfits: Vec<skin::Outfit>,
    search: String,
    model: Option<skin::Model>,
    layer: usize,
    tool: Tool,
    color: Color32,
    size: f32,
    hardness: f32,
    tolerance: f32,
    textures: Vec<Option<egui::TextureHandle>>,
    stale: Vec<bool>,
    preview: Option<egui::TextureHandle>,
    preview_stale: bool,
    /// The texture point under each pixel of the preview, from its last drawing.
    hits: Vec<Option<skin::Hit>>,
    /// Where the last dab on the preview landed (layer and texel), to join a stroke while it stays on one texture.
    last_hit: Option<(usize, f32, f32)>,
    /// The screenshot stroke is painted once.
    painted_3d: bool,
    /// The preview's side in pixels this frame (it takes about a third of the room beside the list).
    preview_side: usize,
    yaw: f32,
    pitch: f32,
    undo: Vec<(usize, skin::Image)>,
    last: Option<(f32, f32)>,
    name: String,
    description: String,
    rarity: String,
}

impl Default for Studio {
    fn default() -> Self {
        Self {
            paks: None,
            looked: false,
            outfits: skin::outfits(),
            search: String::new(),
            model: None,
            layer: 0,
            tool: Tool::Brush,
            color: Color32::from_rgb(120, 60, 220),
            size: 12.0,
            hardness: 0.6,
            tolerance: 0.18,
            textures: Vec::new(),
            stale: Vec::new(),
            preview: None,
            preview_stale: true,
            hits: Vec::new(),
            last_hit: None,
            painted_3d: false,
            preview_side: 320,
            // The front (`skin::render`).
            yaw: 0.0,
            pitch: 0.0,
            undo: Vec::new(),
            last: None,
            name: "My Skin".into(),
            description: String::new(),
            rarity: "rare".into(),
        }
    }
}

fn color_image(img: &skin::Image) -> egui::ColorImage {
    egui::ColorImage::from_rgba_unmultiplied([img.w, img.h], &img.rgba)
}

impl Studio {
    pub fn show(&mut self, ui: &mut egui::Ui, status: &mut String) {
        heading(ui, "Skin Studio", "Start from an official outfit in your own 1.8.1, paint it, and save it as a cosmetic pack. The pack's base is that outfit.");
        if self.paks.is_none() {
            if !self.looked {
                self.looked = true;
                if let Some(folder) = paks::find_181() {
                    match paks::Paks::open(&folder) {
                        Ok(p) => self.paks = Some(p),
                        Err(e) => *status = e,
                    }
                }
            }
            if self.paks.is_none() {
                card(ui, "Your 1.8.1 build", |ui| {
                    ui.label(RichText::new("The studio reads the outfits from the 1.8.1 build you installed with Retrora. Nothing is copied out of it except what you paint.").color(TEXT_DIM));
                    ui.add_space(6.0);
                    if ui.button("Choose the build's folder...").clicked() {
                        if let Some(folder) = rfd::FileDialog::new().set_title("The 1.8.1 build folder").pick_folder() {
                            match paks::paks_beside(&folder).ok_or_else(|| "That folder has no FortniteGame\\Content\\Paks.".to_string()).and_then(|f| paks::Paks::open(&f)) {
                                Ok(p) => {
                                    *status = format!("Reading outfits from {}.", p.folder.display());
                                    self.paks = Some(p);
                                }
                                Err(e) => *status = e,
                            }
                        }
                    }
                });
                return;
            }
        }
        // Screenshot runs (`RETRORA_CREATOR_OUTFIT=CID_028_Athena_Commando_F`) open on that outfit, painted a little.
        if self.model.is_none() {
            if let (Ok(id), Some(paks)) = (std::env::var("RETRORA_CREATOR_OUTFIT"), self.paks.as_ref()) {
                if let Some(outfit) = self.outfits.iter().find(|o| o.id().eq_ignore_ascii_case(&id)).cloned() {
                    if let Ok(mut model) = skin::load(paks, &outfit) {
                        let main = model.main_layer().unwrap_or(0);
                        let layer = &mut model.layers[main];
                        let (w, h) = (layer.painted.w as f32, layer.painted.h as f32);
                        skin::stroke((w * 0.2, h * 0.3), (w * 0.8, h * 0.35), 18.0, |x, y| skin::dab(&mut layer.painted, x, y, 18.0, [120, 60, 220, 255], 0.6));
                        self.layer = main;
                        self.textures = vec![None; model.layers.len()];
                        self.stale = vec![true; model.layers.len()];
                        self.name = format!("{} Remix", outfit.name);
                        self.model = Some(model);
                    }
                }
            }
        }
        let height = ui.available_height();
        ui.horizontal_top(|ui| {
            ui.vertical(|ui| {
                ui.set_width(200.0);
                self.outfit_list(ui, height, status);
            });
            ui.add_space(12.0);
            if self.model.is_none() {
                ui.label(RichText::new("Pick an outfit on the left to start.").color(TEXT_DIM));
                return;
            }
            let room = ui.available_width();
            let side = ((room * 0.4).clamp(220.0, 440.0) as usize).min((height * 0.55) as usize).max(200);
            if side != self.preview_side {
                self.preview_side = side;
                self.preview_stale = true;
            }
            let canvas_width = (room - side as f32 - 24.0).max(200.0);
            // Each column gets a box of its own width, so a wide row cannot push the next column off the window.
            let column = |_width: f32| egui::Layout::top_down(egui::Align::Min).with_cross_justify(false);
            ui.allocate_ui_with_layout(egui::vec2(canvas_width, height), column(canvas_width), |ui| {
                ui.set_max_width(canvas_width);
                self.tools(ui, status);
                self.canvas(ui, canvas_width, height - 120.0, status);
            });
            ui.add_space(12.0);
            ui.allocate_ui_with_layout(egui::vec2(side as f32, height), column(side as f32), |ui| {
                ui.set_max_width(side as f32);
                self.preview(ui, status);
                self.export(ui, status);
            });
        });
    }

    fn outfit_list(&mut self, ui: &mut egui::Ui, height: f32, status: &mut String) {
        ui.add(egui::TextEdit::singleline(&mut self.search).hint_text("Search outfits").desired_width(f32::INFINITY));
        ui.add_space(4.0);
        let needle = self.search.trim().to_ascii_lowercase();
        let mut pick = None;
        egui::ScrollArea::vertical().id_salt("outfits").max_height(height - 40.0).auto_shrink(false).show(ui, |ui| {
            for (i, o) in self.outfits.iter().enumerate() {
                if !needle.is_empty() && !o.name.to_ascii_lowercase().contains(&needle) && !o.id().to_ascii_lowercase().contains(&needle) {
                    continue;
                }
                let selected = self.model.as_ref().is_some_and(|m| m.outfit.template == o.template);
                let text = RichText::new(format!("{}\n{}", o.name, o.id())).size(12.5);
                if ui.add_sized([186.0, 34.0], egui::Button::selectable(selected, text)).clicked() {
                    pick = Some(i);
                }
            }
        });
        if let (Some(i), Some(paks)) = (pick, self.paks.as_ref()) {
            let outfit = self.outfits[i].clone();
            match skin::load(paks, &outfit) {
                Ok(model) => {
                    *status = format!("{}: {} parts, {} textures.", outfit.name, model.parts.len(), model.layers.len());
                    self.layer = model.main_layer().unwrap_or(0);
                    self.textures = vec![None; model.layers.len()];
                    self.stale = vec![true; model.layers.len()];
                    self.undo.clear();
                    self.preview_stale = true;
                    if self.name == "My Skin" || self.model.as_ref().is_some_and(|m| self.name == format!("{} Remix", m.outfit.name)) {
                        self.name = format!("{} Remix", outfit.name).chars().take(40).collect();
                    }
                    self.model = Some(model);
                }
                Err(e) => *status = e,
            }
        }
    }

    fn tools(&mut self, ui: &mut egui::Ui, status: &mut String) {
        let Some(model) = self.model.as_mut() else { return };
        ui.spacing_mut().slider_width = 80.0;
        ui.horizontal(|ui| {
            for (tool, label) in [(Tool::Brush, "Brush"), (Tool::Eraser, "Eraser"), (Tool::Recolor, "Recolour"), (Tool::Picker, "Pick colour")] {
                if ui.add(egui::Button::selectable(self.tool == tool, label)).clicked() {
                    self.tool = tool;
                }
            }
            ui.separator();
            ui.color_edit_button_srgba(&mut self.color);
            ui.separator();
            if ui.add_enabled(!self.undo.is_empty(), egui::Button::new("Undo")).clicked() {
                if let Some((i, img)) = self.undo.pop() {
                    model.layers[i].painted = img;
                    self.stale[i] = true;
                    self.preview_stale = true;
                }
            }
            if ui.button("Reset texture").clicked() {
                let i = self.layer;
                push_undo(&mut self.undo, i, &model.layers[i].painted);
                model.layers[i].painted = model.layers[i].original.clone();
                self.stale[i] = true;
                self.preview_stale = true;
                *status = "This texture is back to the original.".into();
            }
        });
        ui.horizontal(|ui| match self.tool {
            Tool::Brush | Tool::Eraser => {
                ui.add(egui::Slider::new(&mut self.size, 1.0..=160.0).text("size"));
                if self.tool == Tool::Brush {
                    ui.add(egui::Slider::new(&mut self.hardness, 0.0..=1.0).text("hardness"));
                }
            }
            Tool::Recolor => {
                ui.add(egui::Slider::new(&mut self.tolerance, 0.02..=0.6).text("how alike"));
            }
            Tool::Picker => {}
        });
        ui.horizontal(|ui| {
            ui.label(RichText::new("Texture").color(TEXT_DIM));
            let current = model.layers.get(self.layer).map(|l| format!("{}{}", l.label(), if l.changed() { " (painted)" } else { "" })).unwrap_or_default();
            egui::ComboBox::from_id_salt("layer").selected_text(current).width(320.0).show_ui(ui, |ui| {
                for (i, l) in model.layers.iter().enumerate() {
                    ui.selectable_value(&mut self.layer, i, format!("{} ({}x{}){}", l.label(), l.original.w, l.original.h, if l.changed() { ", painted" } else { "" })).on_hover_text(&l.texture);
                }
            });
        });
        ui.label(RichText::new(match self.tool {
            Tool::Brush => "Paint on the texture. It shows on the outfit on the right as you go.",
            Tool::Eraser => "Paint the original texture back.",
            Tool::Recolor => "Click a colour on the texture: every part of that colour becomes your colour, keeping its shading.",
            Tool::Picker => "Click the texture to take its colour.",
        }).color(TEXT_DIM).size(12.0));
        ui.add_space(4.0);
    }

    fn canvas(&mut self, ui: &mut egui::Ui, width: f32, height: f32, status: &mut String) {
        let Some(model) = self.model.as_mut() else { return };
        let ctx = ui.ctx().clone();
        for (i, layer) in model.layers.iter().enumerate() {
            match (&mut self.textures[i], self.stale[i]) {
                (slot @ None, _) => *slot = Some(ctx.load_texture(format!("skin-layer-{i}"), color_image(&layer.painted), egui::TextureOptions::LINEAR)),
                (Some(handle), true) => handle.set(color_image(&layer.painted), egui::TextureOptions::LINEAR),
                _ => {}
            }
            self.stale[i] = false;
        }
        let Some(layer) = model.layers.get_mut(self.layer) else { return };
        let (w, h) = (layer.painted.w as f32, layer.painted.h as f32);
        let side = width.min(height.max(240.0) * w / h);
        let (rect, response) = ui.allocate_exact_size(egui::vec2(side, side * h / w), egui::Sense::click_and_drag());
        let painter = ui.painter_at(rect);
        painter.rect_filled(rect, 0.0, SURFACE_HIGH);
        if let Some(handle) = &self.textures[self.layer] {
            painter.image(handle.id(), rect, egui::Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(1.0, 1.0)), Color32::WHITE);
        }
        painter.rect_stroke(rect, 0.0, egui::Stroke::new(1.0, OUTLINE), egui::StrokeKind::Outside);
        let to_pixel = |p: egui::Pos2| ((p.x - rect.min.x) / rect.width() * w, (p.y - rect.min.y) / rect.height() * h);
        let scale = rect.width() / w;
        if let Some(hover) = response.hover_pos() {
            if matches!(self.tool, Tool::Brush | Tool::Eraser) {
                painter.circle_stroke(hover, self.size * scale, egui::Stroke::new(1.0, Color32::WHITE));
            }
        }
        let pointer = response.interact_pointer_pos();
        let [r, g, b, a] = self.color.to_srgba_unmultiplied();
        match self.tool {
            Tool::Brush | Tool::Eraser => {
                if response.drag_started() || response.clicked() {
                    push_undo(&mut self.undo, self.layer, &layer.painted);
                    self.last = None;
                }
                if response.dragged() || response.clicked() {
                    if let Some(p) = pointer {
                        let at = to_pixel(p);
                        let from = self.last.unwrap_or(at);
                        let (img, original, size, hardness, tool) = (&mut layer.painted, &layer.original, self.size, self.hardness, self.tool);
                        skin::stroke(from, at, size, |x, y| match tool {
                            Tool::Brush => skin::dab(img, x, y, size, [r, g, b, a], hardness),
                            _ => skin::restore(img, original, x, y, size),
                        });
                        self.last = Some(at);
                        self.stale[self.layer] = true;
                        self.preview_stale = true;
                    }
                }
                if response.drag_stopped() {
                    self.last = None;
                }
            }
            Tool::Picker => {
                if let (true, Some(p)) = (response.clicked(), pointer) {
                    let (x, y) = to_pixel(p);
                    let c = layer.painted.at(x as usize, y as usize);
                    self.color = Color32::from_rgb(c[0], c[1], c[2]);
                    *status = format!("Picked #{:02x}{:02x}{:02x}.", c[0], c[1], c[2]);
                }
            }
            Tool::Recolor => {
                if let (true, Some(p)) = (response.clicked(), pointer) {
                    let (x, y) = to_pixel(p);
                    let from = layer.original.at(x as usize, y as usize);
                    push_undo(&mut self.undo, self.layer, &layer.painted);
                    let changed = skin::recolor(&mut layer.painted, &layer.original, [from[0], from[1], from[2]], [r, g, b], self.tolerance);
                    *status = format!("Recoloured {changed} pixels like #{:02x}{:02x}{:02x}. Undo if it took too much; lower \"how alike\" for less.", from[0], from[1], from[2]);
                    self.stale[self.layer] = true;
                    self.preview_stale = true;
                }
            }
        }
    }

    /// The current tool at a point on the model: the same dab, eraser, recolour or colour pick as on the flat texture, on the
    /// texture that point shows. A stroke joins its dabs while it stays on one texture and does not jump across a seam.
    fn paint_at(&mut self, h: skin::Hit, click: bool, status: &mut String) {
        let Some(model) = self.model.as_mut() else { return };
        let Some(layer) = model.layers.get_mut(h.layer) else { return };
        let (x, y) = h.pixel(&layer.painted);
        let [r, g, b, a] = self.color.to_srgba_unmultiplied();
        match self.tool {
            Tool::Brush | Tool::Eraser => {
                let near = |(l, lx, ly): (usize, f32, f32)| l == h.layer && ((lx - x).powi(2) + (ly - y).powi(2)).sqrt() < (layer.painted.w as f32 * 0.08).max(self.size * 4.0);
                let from = self.last_hit.filter(|&last| near(last)).map_or((x, y), |(_, lx, ly)| (lx, ly));
                let (img, original, size, hardness, tool) = (&mut layer.painted, &layer.original, self.size, self.hardness, self.tool);
                skin::stroke(from, (x, y), size, |px, py| match tool {
                    Tool::Brush => skin::dab(img, px, py, size, [r, g, b, a], hardness),
                    _ => skin::restore(img, original, px, py, size),
                });
                self.last_hit = Some((h.layer, x, y));
            }
            Tool::Picker if click => {
                let c = layer.painted.at(x as usize, y as usize);
                self.color = Color32::from_rgb(c[0], c[1], c[2]);
                *status = format!("Picked #{:02x}{:02x}{:02x}.", c[0], c[1], c[2]);
                return;
            }
            Tool::Recolor if click => {
                let from = layer.original.at(x as usize, y as usize);
                push_undo(&mut self.undo, h.layer, &layer.painted);
                let changed = skin::recolor(&mut layer.painted, &layer.original, [from[0], from[1], from[2]], [r, g, b], self.tolerance);
                *status = format!("Recoloured {changed} pixels like #{:02x}{:02x}{:02x}.", from[0], from[1], from[2]);
            }
            _ => return,
        }
        // Show the texture it landed on, so the flat view follows the brush.
        self.layer = h.layer;
        self.stale[h.layer] = true;
        self.preview_stale = true;
    }

    fn preview(&mut self, ui: &mut egui::Ui, status: &mut String) {
        if self.model.is_none() {
            return;
        }
        let side = self.preview_side;
        let (rect, response) = ui.allocate_exact_size(egui::vec2(side as f32, side as f32), egui::Sense::click_and_drag());
        // Right (or middle) drag turns it; the left button paints with the current tool, as on the flat texture.
        if response.dragged_by(egui::PointerButton::Secondary) || response.dragged_by(egui::PointerButton::Middle) {
            let d = response.drag_delta();
            self.yaw -= d.x * 0.012;
            self.pitch = (self.pitch + d.y * 0.008).clamp(-0.7, 0.7);
            self.preview_stale = true;
        }
        let hit = response.interact_pointer_pos().and_then(|p| {
            let (x, y) = ((p.x - rect.min.x) as isize, (p.y - rect.min.y) as isize);
            (x >= 0 && y >= 0 && (x as usize) < side && (y as usize) < side).then(|| self.hits.get(y as usize * side + x as usize).copied().flatten()).flatten()
        });
        let painting = response.dragged_by(egui::PointerButton::Primary) || response.clicked();
        if response.drag_started_by(egui::PointerButton::Primary) || response.clicked() {
            self.last_hit = None;
            if let (Some(h), Tool::Brush | Tool::Eraser) = (hit, self.tool) {
                push_undo(&mut self.undo, h.layer, &self.model.as_ref().unwrap().layers[h.layer].painted);
            }
        }
        if let (true, Some(h)) = (painting, hit) {
            self.paint_at(h, response.clicked(), status);
        }
        if response.drag_stopped() {
            self.last_hit = None;
        }
        let Some(model) = self.model.as_ref() else { return };
        if self.preview_stale || self.preview.is_none() {
            let (img, hits) = skin::render_hits(model, self.yaw, self.pitch, side);
            self.hits = hits;
            // Screenshot runs (`RETRORA_CREATOR_PAINT3D=1`): one stroke across the model's middle, as a left-drag there paints.
            if std::env::var_os("RETRORA_CREATOR_PAINT3D").is_some() && !self.painted_3d {
                self.painted_3d = true;
                let row = side * 45 / 100;
                let stroke: Vec<skin::Hit> = (side / 4..side * 3 / 4).filter_map(|x| self.hits[row * side + x]).collect();
                self.color = Color32::from_rgb(40, 220, 200);
                self.size = 10.0;
                for h in stroke {
                    self.paint_at(h, false, status);
                }
                self.preview_stale = true;
                ui.ctx().request_repaint();
            }
            match &mut self.preview {
                Some(handle) => handle.set(color_image(&img), egui::TextureOptions::LINEAR),
                None => self.preview = Some(ui.ctx().load_texture("skin-preview", color_image(&img), egui::TextureOptions::LINEAR)),
            }
            self.preview_stale = false;
        }
        let painter = ui.painter_at(rect);
        painter.rect_filled(rect, 6.0, SURFACE_HIGH);
        if let Some(handle) = &self.preview {
            painter.image(handle.id(), rect, egui::Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(1.0, 1.0)), Color32::WHITE);
        }
        ui.label(RichText::new("Paint on it with the left button; right-drag to turn it.").color(TEXT_DIM).size(12.0));
        ui.add_space(6.0);
    }

    fn export(&mut self, ui: &mut egui::Ui, status: &mut String) {
        let Some(model) = self.model.as_ref() else { return };
        let inner = self.preview_side as f32 - 28.0;
        egui::Frame::new().fill(crate::SURFACE).stroke(egui::Stroke::new(1.0, OUTLINE)).inner_margin(12.0).show(ui, |ui| {
            ui.set_width(inner);
            ui.label(RichText::new("Save as a pack").size(17.0).strong());
            ui.add_space(4.0);
            ui.horizontal(|ui| {
                ui.label(RichText::new("Name").color(TEXT_DIM));
                ui.add(egui::TextEdit::singleline(&mut self.name).desired_width(inner - 60.0));
            });
            ui.horizontal(|ui| {
                ui.label(RichText::new("Rarity").color(TEXT_DIM));
                egui::ComboBox::from_id_salt("skin-rarity").selected_text(&self.rarity).show_ui(ui, |ui| {
                    for r in pack::RARITIES {
                        ui.selectable_value(&mut self.rarity, r.to_string(), r);
                    }
                });
            });
            ui.add(egui::TextEdit::multiline(&mut self.description).hint_text("Description (optional)").desired_rows(2).desired_width(f32::INFINITY));
            let painted = model.layers.iter().filter(|l| l.changed()).count();
            ui.label(RichText::new(format!("Base: {} ({}). {painted} of {} textures painted.", model.outfit.name, model.outfit.id(), model.layers.len())).color(TEXT_DIM).size(12.0));
            ui.label(RichText::new("Custom textures show in the browser version and the locker page. On PC the item looks like its base outfit for now.").color(TEXT_DIM).size(12.0));
            ui.add_space(4.0);
            // The quick checks every frame; the whole pack (PNGs, the icon, the server's checks) only when saving.
            let mut problems = Vec::new();
            if painted == 0 {
                problems.push("Paint something first.".to_string());
            }
            if self.name.trim().is_empty() || self.name.chars().count() > 40 {
                problems.push("The name needs 1 to 40 characters.".to_string());
            }
            if self.description.chars().count() > 200 {
                problems.push("The description is at most 200 characters.".to_string());
            }
            for p in &problems {
                ui.label(RichText::new(p).color(if painted == 0 && problems.len() == 1 { TEXT_DIM } else { DANGER }));
            }
            if problems.is_empty() {
                ui.label(RichText::new("Ready.").color(OK));
            }
            if ui.add_enabled(problems.is_empty(), egui::Button::new(RichText::new("Save skin pack...").strong()).fill(ACCENT)).clicked() {
                let icon = skin::render(model, self.yaw, self.pitch, 256);
                match skin::pack_files(model, &self.name, &self.description, &self.rarity, &icon) {
                    Ok((meta, files)) => {
                        let suggested = format!("{}.zip", meta.name.chars().filter(|c| c.is_alphanumeric()).collect::<String>());
                        if let Some(path) = rfd::FileDialog::new().add_filter("Retrora pack", &["zip"]).set_file_name(suggested).save_file() {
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

fn push_undo(undo: &mut Vec<(usize, skin::Image)>, layer: usize, img: &skin::Image) {
    if undo.len() >= UNDO_STEPS {
        undo.remove(0);
    }
    undo.push((layer, img.clone()));
}
