//! Retrora Creator Suite: a desktop app, separate from the launcher, for making Retrora content. Today: the Skin Studio (paint an
//! official 1.8.1 outfit from the player's own build, see it in 3D, save it as a pack), the Model Maker (build an outfit, pickaxe or
//! glider in 3D from shapes, export glTF or a pack), custom seasons (shop, battle pass rewards,
//! messages, maintenance) and cosmetic packs. Planned in `retrora creator suite/PLAN.md`: the asset
//! viewer, the map and lobby maker, the webport converter and the lightweight editor.

#![cfg_attr(not(test), windows_subsystem = "windows")]

mod converter;
mod editor;
mod emote;
mod import;
mod map;
mod mode;
mod modeler;
mod pack;
mod paks;
mod rig;
mod season;
mod skin;
mod song;
mod studio;
mod viewer;

use eframe::egui::{self, Color32, RichText};
use std::path::PathBuf;

const BACKDROP: Color32 = Color32::from_rgb(6, 6, 10);
const SURFACE: Color32 = Color32::from_rgb(14, 14, 22);
const SURFACE_HIGH: Color32 = Color32::from_rgb(22, 22, 34);
const OUTLINE: Color32 = Color32::from_rgb(44, 46, 70);
const ACCENT: Color32 = Color32::from_rgb(28, 60, 190);
const TEXT: Color32 = Color32::from_rgb(232, 234, 244);
const TEXT_DIM: Color32 = Color32::from_rgb(146, 150, 176);
const DANGER: Color32 = Color32::from_rgb(226, 74, 92);
const OK: Color32 = Color32::from_rgb(56, 200, 140);

#[derive(Clone, Copy, PartialEq, Eq)]
enum Page {
    Skins,
    Models,
    Emotes,
    Season,
    Pack,
    AssetViewer,
    Converter,
    Modes,
    Editor,
    MapMaker,
}

/// A file picked for the pack: where it came from, and its bytes.
struct Picked {
    path: PathBuf,
    data: Vec<u8>,
}

struct App {
    page: Page,
    studio: studio::Studio,
    modeler: modeler::Modeler,
    emotes: emote::EmoteMaker,
    maps: map::MapMaker,
    assets: viewer::AssetViewer,
    converter: converter::Converter,
    modes: mode::ModeMaker,
    editor: editor::Editor,
    placed_once: bool,
    status: String,
    season: season::Season,
    season_path: Option<PathBuf>,
    kind: String,
    name: String,
    description: String,
    rarity: String,
    base: String,
    everyone: bool,
    texture: Option<Picked>,
    icon: Option<Picked>,
    model: Option<Picked>,
    audio: Option<Picked>,
}

impl App {
    fn new() -> Self {
        Self {
            // Screenshot runs (`RETRORA_CREATOR_PAGE=models` or `emotes`) open on that page.
            page: match std::env::var("RETRORA_CREATOR_PAGE").as_deref() {
                Ok("models") => Page::Models,
                Ok("emotes") => Page::Emotes,
                Ok("maps") => Page::MapMaker,
                Ok("assets") => Page::AssetViewer,
                Ok("converter") => Page::Converter,
                Ok("modes") => Page::Modes,
                Ok("editor") => Page::Editor,
                _ => Page::Skins,
            },
            studio: studio::Studio::default(),
            modeler: modeler::Modeler::default(),
            emotes: emote::EmoteMaker::default(),
            maps: map::MapMaker::default(),
            assets: viewer::AssetViewer::default(),
            converter: converter::Converter::default(),
            modes: mode::ModeMaker::default(),
            editor: editor::Editor::default(),
            placed_once: false,
            status: String::new(),
            season: season::Season::default(),
            season_path: None,
            kind: "outfit".into(),
            name: "My Skin".into(),
            description: String::new(),
            rarity: "rare".into(),
            base: String::new(),
            everyone: false,
            texture: None,
            icon: None,
            model: None,
            audio: None,
        }
    }

    fn pack_meta(&self) -> (pack::Meta, Vec<(String, Vec<u8>)>) {
        let mut payloads = Vec::new();
        let mut files = Vec::new();
        for (kind, file, picked) in [("texture", "texture.png", &self.texture), ("icon", "icon.png", &self.icon), ("gltf", "model.glb", &self.model)] {
            if let Some(p) = picked {
                payloads.push(pack::Payload { kind: kind.into(), file: file.into(), material: None });
                files.push((file.to_string(), p.data.clone()));
            }
        }
        // The audio keeps its own extension: the format is in the name as well as the bytes.
        if let Some(p) = &self.audio {
            let ext = p.path.extension().map(|e| e.to_string_lossy().to_ascii_lowercase()).unwrap_or_default();
            let file = format!("audio.{ext}");
            payloads.push(pack::Payload { kind: "audio".into(), file: file.clone(), material: None });
            files.push((file, p.data.clone()));
        }
        let base = if self.base.trim().is_empty() { pack::default_base(&self.kind).to_string() } else { self.base.trim().to_string() };
        let meta = pack::Meta {
            format: pack::FORMAT,
            kind: self.kind.clone(),
            name: self.name.trim().to_string(),
            description: self.description.trim().to_string(),
            rarity: self.rarity.clone(),
            base,
            template: None,
            everyone: self.everyone,
            payloads,
        };
        (meta, files)
    }

    fn season_page(&mut self, ui: &mut egui::Ui) {
        heading(ui, "Season", "Your season's shop, battle pass rewards and messages. Load the saved file on your server: admin.retrora.org > Remote control.");
        ui.horizontal(|ui| {
            if ui.button("New").clicked() {
                self.season = season::Season::default();
                self.season_path = None;
                self.status = "A new season.".into();
            }
            if ui.button("Open...").clicked() {
                if let Some(path) = rfd::FileDialog::new().add_filter("Season", &["json"]).pick_file() {
                    match std::fs::read_to_string(&path).map_err(|e| e.to_string()).and_then(|t| season::from_json(&t)) {
                        Ok(s) => {
                            self.season = s;
                            self.status = format!("Opened {}.", path.display());
                            self.season_path = Some(path);
                        }
                        Err(e) => self.status = e,
                    }
                }
            }
        });
        ui.add_space(8.0);
        let s = &mut self.season;
        card(ui, "Sign-in message", |ui| {
            field(ui, "Title", |ui| ui.text_edit_singleline(&mut s.messages.login_title));
            field(ui, "Text", |ui| ui.add(egui::TextEdit::multiline(&mut s.messages.login_body).desired_rows(3)));
            field(ui, "Launcher notice", |ui| ui.text_edit_singleline(&mut s.launcher.notice));
        });
        card(ui, "Item shop", |ui| {
            ui.horizontal(|ui| {
                ui.radio_value(&mut s.shop.mode, season::ShopMode::Add, "Add these beside the day's rotation");
                ui.radio_value(&mut s.shop.mode, season::ShopMode::Replace, "Show only these");
            });
            for (title, list) in [("Featured (weekly)", &mut s.shop.weekly), ("Daily", &mut s.shop.daily)] {
                ui.add_space(6.0);
                ui.label(RichText::new(title).strong());
                let mut remove = None;
                for (i, entry) in list.iter_mut().enumerate() {
                    ui.horizontal(|ui| {
                        ui.add(egui::TextEdit::singleline(&mut entry.item).hint_text("CID_028_Athena_Commando_F").desired_width(240.0));
                        let mut priced = entry.price.is_some();
                        ui.checkbox(&mut priced, "Price");
                        if priced {
                            let mut price = entry.price.unwrap_or(800);
                            ui.add(egui::DragValue::new(&mut price).range(0..=100_000).suffix(" V-Bucks"));
                            entry.price = Some(price);
                        } else {
                            entry.price = None;
                        }
                        let mut name = entry.name.clone().unwrap_or_default();
                        ui.add(egui::TextEdit::singleline(&mut name).hint_text("Name on the card").desired_width(160.0));
                        entry.name = (!name.trim().is_empty()).then_some(name);
                        if ui.small_button("Remove").clicked() {
                            remove = Some(i);
                        }
                    });
                }
                if let Some(i) = remove {
                    list.remove(i);
                }
                if ui.button("Add item").clicked() {
                    list.push(season::ShopEntry::default());
                }
            }
        });
        card(ui, "Battle pass rewards", |ui| {
            ui.label(RichText::new("Given once the pass reaches the tier, on top of the season's own. A paid reward needs the pass bought.").color(TEXT_DIM));
            let mut remove = None;
            for (i, reward) in s.battle_pass.rewards.iter_mut().enumerate() {
                ui.horizontal(|ui| {
                    ui.label("Tier");
                    ui.add(egui::DragValue::new(&mut reward.tier).range(1..=100));
                    ui.add(egui::TextEdit::singleline(&mut reward.item).hint_text("AthenaCharacter:CID_...").desired_width(280.0));
                    ui.checkbox(&mut reward.paid, "Paid");
                    if ui.small_button("Remove").clicked() {
                        remove = Some(i);
                    }
                });
            }
            if let Some(i) = remove {
                s.battle_pass.rewards.remove(i);
            }
            if ui.button("Add reward").clicked() {
                s.battle_pass.rewards.push(season::PassReward { tier: 1, item: String::new(), paid: false });
            }
        });
        card(ui, "Maintenance", |ui| {
            ui.checkbox(&mut s.status.maintenance, "Servers are down for maintenance (admins still get in)");
            field(ui, "Message", |ui| ui.text_edit_singleline(&mut s.status.message));
        });
        let problems = season::check(&self.season);
        problems_and_save(ui, &problems, "Save season.json", |this: &mut Self| {
            let start = this.season_path.clone();
            let mut dialog = rfd::FileDialog::new().add_filter("Season", &["json"]).set_file_name("season.json");
            if let Some(dir) = start.as_ref().and_then(|p| p.parent()) {
                dialog = dialog.set_directory(dir);
            }
            if let Some(path) = dialog.save_file() {
                match std::fs::write(&path, season::to_json(&this.season)) {
                    Ok(()) => {
                        this.status = format!("Saved {}.", path.display());
                        this.season_path = Some(path);
                    }
                    Err(e) => this.status = format!("Could not save: {e}"),
                }
            }
        }, self);
    }

    fn pack_page(&mut self, ui: &mut egui::Ui) {
        heading(ui, "Cosmetic pack", "A skin, pickaxe, glider or other item as a pack: upload it at admin.retrora.org > Cosmetics. The texture is painted on the base item in the browser game and the locker.");
        ui.horizontal(|ui| {
            if ui.button("Open a pack...").clicked() {
                if let Some(path) = rfd::FileDialog::new().add_filter("Retrora pack", &["zip"]).pick_file() {
                    match pack::read(&path) {
                        Ok((meta, files)) => {
                            let take = |name: &str| files.iter().find(|(n, _)| meta.payloads.iter().any(|p| p.file == *n && p.kind == name)).map(|(n, d)| Picked { path: PathBuf::from(n), data: d.clone() });
                            self.texture = take("texture");
                            self.icon = take("icon");
                            self.model = take("gltf");
                            self.audio = take("audio");
                            self.kind = meta.kind.clone();
                            self.name = meta.name.clone();
                            self.description = meta.description.clone();
                            self.rarity = meta.rarity.clone();
                            self.base = meta.base.clone();
                            self.everyone = meta.everyone;
                            self.status = format!("Opened {}.", path.display());
                        }
                        Err(e) => self.status = e,
                    }
                }
            }
        });
        ui.add_space(8.0);
        card(ui, "The item", |ui| {
            field(ui, "Kind", |ui| {
                egui::ComboBox::from_id_salt("kind").selected_text(&self.kind).show_ui(ui, |ui| {
                    for k in pack::KINDS {
                        ui.selectable_value(&mut self.kind, k.to_string(), k);
                    }
                }).response
            });
            field(ui, "Name", |ui| ui.text_edit_singleline(&mut self.name));
            field(ui, "Description", |ui| ui.add(egui::TextEdit::multiline(&mut self.description).desired_rows(2)));
            field(ui, "Rarity", |ui| {
                egui::ComboBox::from_id_salt("rarity").selected_text(&self.rarity).show_ui(ui, |ui| {
                    for r in pack::RARITIES {
                        ui.selectable_value(&mut self.rarity, r.to_string(), r);
                    }
                }).response
            });
            let hint = pack::default_base(&self.kind);
            field(ui, "Base item", |ui| ui.add(egui::TextEdit::singleline(&mut self.base).hint_text(if hint.is_empty() { "AthenaBackpack:BID_..." } else { hint }).desired_width(360.0)));
            ui.checkbox(&mut self.everyone, "Give it to every player");
        });
        card(ui, "Files", |ui| {
            pick_row(ui, "Texture (PNG, 256, 512 or 1024 square)", &mut self.texture, "PNG", &["png"], &mut self.status);
            pick_row(ui, "Icon (PNG, optional)", &mut self.icon, "PNG", &["png"], &mut self.status);
            pick_row(ui, "Model (glTF .glb, optional)", &mut self.model, "glTF", &["glb"], &mut self.status);
            pick_row(ui, "Audio (MP3, Ogg, WAV, FLAC, M4A)", &mut self.audio, "Audio", &pack::AUDIO_EXTENSIONS, &mut self.status);
        });
        let (meta, files) = self.pack_meta();
        let problems = pack::check(&meta, &files);
        problems_and_save(ui, &problems, "Save pack...", |this: &mut Self| {
            let (meta, files) = this.pack_meta();
            let suggested = format!("{}.zip", meta.name.chars().filter(|c| c.is_alphanumeric()).collect::<String>());
            if let Some(path) = rfd::FileDialog::new().add_filter("Retrora pack", &["zip"]).set_file_name(suggested).save_file() {
                this.status = match pack::write(&path, &meta, &files) {
                    Ok(()) => format!("Saved {}. Upload it at admin.retrora.org > Cosmetics.", path.display()),
                    Err(e) => e,
                };
            }
        }, self);
    }
}

fn heading(ui: &mut egui::Ui, title: &str, lead: &str) {
    ui.label(RichText::new(title).size(26.0).strong().color(TEXT));
    ui.label(RichText::new(lead).color(TEXT_DIM));
    ui.add_space(10.0);
}

fn card(ui: &mut egui::Ui, title: &str, body: impl FnOnce(&mut egui::Ui)) {
    egui::Frame::new().fill(SURFACE).stroke(egui::Stroke::new(1.0, OUTLINE)).inner_margin(14.0).show(ui, |ui| {
        ui.set_width(ui.available_width());
        ui.label(RichText::new(title).size(17.0).strong().color(TEXT));
        ui.add_space(6.0);
        body(ui);
    });
    ui.add_space(10.0);
}

fn field(ui: &mut egui::Ui, label: &str, widget: impl FnOnce(&mut egui::Ui) -> egui::Response) {
    ui.horizontal(|ui| {
        ui.add_sized([120.0, 20.0], egui::Label::new(RichText::new(label).color(TEXT_DIM)));
        widget(ui);
    });
}

fn pick_row(ui: &mut egui::Ui, label: &str, slot: &mut Option<Picked>, filter: &str, ext: &[&str], status: &mut String) {
    ui.horizontal(|ui| {
        ui.add_sized([260.0, 20.0], egui::Label::new(RichText::new(label).color(TEXT_DIM)));
        if ui.button("Choose...").clicked() {
            if let Some(path) = rfd::FileDialog::new().add_filter(filter, ext).pick_file() {
                match std::fs::read(&path) {
                    Ok(data) => *slot = Some(Picked { path, data }),
                    Err(e) => *status = format!("Could not read {}: {e}", path.display()),
                }
            }
        }
        match slot.as_ref() {
            Some(p) => {
                let size = pack::png_size(&p.data).map(|(w, h)| format!(", {w}x{h}")).unwrap_or_default();
                ui.label(format!("{} ({} KB{size})", p.path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default(), p.data.len() / 1024));
                if ui.small_button("Clear").clicked() {
                    *slot = None;
                }
            }
            None => {
                ui.label(RichText::new("none").color(TEXT_DIM));
            }
        }
    });
}

/// The problems in red, or "ready" in green, and the save button (off while there are problems).
fn problems_and_save(ui: &mut egui::Ui, problems: &[String], label: &str, save: impl FnOnce(&mut App), app: &mut App) {
    if problems.is_empty() {
        ui.label(RichText::new("Ready.").color(OK));
    } else {
        for p in problems {
            ui.label(RichText::new(p).color(DANGER));
        }
    }
    ui.add_space(6.0);
    if ui.add_enabled(problems.is_empty(), egui::Button::new(RichText::new(label).strong()).fill(ACCENT)).clicked() {
        save(app);
    }
}

impl eframe::App for App {
    fn ui(&mut self, root: &mut egui::Ui, _frame: &mut eframe::Frame) {
        egui::Panel::left("nav")
            .exact_size(200.0)
            .resizable(false)
            .frame(egui::Frame::new().fill(SURFACE).stroke(egui::Stroke::new(1.0, OUTLINE)).inner_margin(12.0))
            .show(root, |ui| {
                ui.label(RichText::new("RETRORA").size(20.0).strong().color(TEXT));
                ui.label(RichText::new("Creator Suite").color(TEXT_DIM));
                ui.add_space(16.0);
                for (page, label) in [(Page::Editor, "Editor"), (Page::Skins, "Skin Studio"), (Page::Models, "Model Maker"), (Page::Emotes, "Emote Maker"), (Page::Season, "Season"), (Page::Modes, "Mode maker"), (Page::Pack, "Cosmetic pack"), (Page::AssetViewer, "Asset viewer"), (Page::MapMaker, "Map and lobby maker"), (Page::Converter, "Webport converter")] {
                    let selected = self.page == page;
                    let text = RichText::new(label).size(15.0).color(if selected { TEXT } else { TEXT_DIM });
                    if ui.add_sized([176.0, 32.0], egui::Button::new(text).fill(if selected { SURFACE_HIGH } else { SURFACE })).clicked() {
                        self.page = page;
                    }
                }
            });
        egui::Panel::bottom("status").frame(egui::Frame::new().fill(SURFACE).inner_margin(8.0)).show(root, |ui| {
            ui.label(RichText::new(if self.status.is_empty() { "Retrora Creator Suite by Navuryx" } else { &self.status }).color(TEXT_DIM));
        });
        egui::CentralPanel::default().frame(egui::Frame::new().fill(BACKDROP).inner_margin(18.0)).show(root, |ui| {
            // The studio fills the window itself (its canvas takes drags, which a scroll area would steal).
            if self.page == Page::Skins {
                self.studio.show(ui, &mut self.status);
                return;
            }
            if self.page == Page::Models {
                self.modeler.show(ui, &mut self.status);
                return;
            }
            // "Place in the map" in the assets: the map maker takes it, in the editor or on its own page.
            // Screenshot runs (`RETRORA_CREATOR_PLACE=<static mesh package>`): that game prop, placed once.
            if let Some(path) = std::env::var("RETRORA_CREATOR_PLACE").ok().filter(|_| !self.placed_once) {
                self.placed_once = true;
                self.assets.place_request = Some(path);
            }
            if let Some(path) = self.assets.place_request.take() {
                self.maps.place_asset(&path);
                if self.page == Page::Editor {
                    self.editor.tab = editor::Tab::Map;
                } else {
                    self.page = Page::MapMaker;
                }
                self.status = format!("Placed {path} in the map.");
            }
            if self.page == Page::Editor {
                self.editor.show(ui, &mut self.status, &mut self.maps, &mut self.modes, &mut self.assets);
                return;
            }
            if self.page == Page::AssetViewer {
                self.assets.show(ui, &mut self.status);
                return;
            }
            if self.page == Page::MapMaker {
                self.maps.show(ui, &mut self.status);
                return;
            }
            if self.page == Page::Emotes {
                // "Model Maker's model": the outfit open there now.
                if self.emotes.take_model_request() {
                    self.emotes.use_model(self.modeler.project(), &mut self.status);
                }
                self.emotes.show(ui, &mut self.status);
                return;
            }
            egui::ScrollArea::vertical().auto_shrink(false).show(ui, |ui| match self.page {
                Page::Skins | Page::Models | Page::Emotes | Page::MapMaker | Page::AssetViewer | Page::Editor => {}
                Page::Converter => self.converter.show(ui, &mut self.status),
                Page::Modes => self.modes.show(ui, &mut self.status),
                Page::Season => self.season_page(ui),
                Page::Pack => self.pack_page(ui),
            });
        });
    }
}

fn main() -> eframe::Result {
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default().with_title("Retrora Creator Suite")
            .with_inner_size([1320.0, 840.0])
            .with_min_inner_size([760.0, 520.0])
            // The launcher's own icon.
            .with_icon(std::sync::Arc::new(egui::IconData { rgba: include_bytes!("../../assets/icon-64.rgba").to_vec(), width: 64, height: 64 })),
        ..Default::default()
    };
    eframe::run_native(
        "Retrora Creator Suite",
        options,
        Box::new(|cc| {
            let mut visuals = egui::Visuals::dark();
            visuals.panel_fill = BACKDROP;
            visuals.window_fill = SURFACE;
            // Inputs stand out from the cards they sit on.
            visuals.extreme_bg_color = Color32::from_rgb(26, 30, 54);
            visuals.widgets.inactive.bg_stroke = egui::Stroke::new(1.0, OUTLINE);
            visuals.widgets.noninteractive.bg_stroke = egui::Stroke::new(1.0, OUTLINE);
            visuals.selection.bg_fill = ACCENT;
            cc.egui_ctx.set_visuals(visuals);
            Ok(Box::new(App::new()))
        }),
    )
}
