//! A custom season: the parts of the server's remote config a season changes (`server/src/remote_config.rs`): messages, the item
//! shop, battle pass rewards, maintenance, the launcher and hotfix lines. Saved as one `season.json`; each top-level part is a
//! section the server takes as it is (admin.retrora.org > Remote control, or `PUT /api/v1/admin/config/<section>`). The page
//! (`SeasonMaker`) picks items from the season catalogue the server uses.

use eframe::egui::{self, Color32, RichText};
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Season {
    pub status: Status,
    pub messages: Messages,
    pub shop: Shop,
    pub battle_pass: BattlePass,
    pub launcher: Launcher,
    pub hotfix: Hotfix,
}

/// Lines added to the end of the hotfix files the game downloads at sign-in (the server's `remote_config::Hotfix`).
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Hotfix {
    pub game_ini: String,
    pub engine_ini: String,
}

impl Default for Season {
    fn default() -> Self {
        Self {
            status: Status::default(),
            messages: Messages::default(),
            shop: Shop { mode: ShopMode::Add, weekly: vec![ShopEntry { item: "CID_028_Athena_Commando_F".into(), price: Some(1200), name: None }], daily: Vec::new() },
            battle_pass: BattlePass { rewards: vec![PassReward { tier: 1, item: "AthenaDance:EID_DanceMoves".into(), paid: false }] },
            launcher: Launcher::default(),
            hotfix: Hotfix::default(),
        }
    }
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Status {
    pub maintenance: bool,
    pub message: String,
    pub lock_admins: bool,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Messages {
    pub login_title: String,
    pub login_body: String,
    pub emergency_title: String,
    pub emergency_body: String,
    pub matchmaking_closed: String,
    pub no_game_server: String,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Shop {
    pub mode: ShopMode,
    pub weekly: Vec<ShopEntry>,
    pub daily: Vec<ShopEntry>,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ShopMode {
    #[default]
    Add,
    Replace,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct ShopEntry {
    pub item: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub price: Option<i64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct BattlePass {
    pub rewards: Vec<PassReward>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct PassReward {
    pub tier: i64,
    pub item: String,
    pub paid: bool,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Launcher {
    pub updates_paused: bool,
    pub manifest_url: String,
    pub notice: String,
}

/// What the server would refuse (`remote_config::check`), as sentences.
pub fn check(season: &Season) -> Vec<String> {
    let mut problems = Vec::new();
    for entry in season.shop.weekly.iter().chain(&season.shop.daily) {
        if entry.item.trim().is_empty() {
            problems.push("Every shop entry needs an item.".to_string());
        }
        if entry.price.is_some_and(|p| !(0..=100_000).contains(&p)) {
            problems.push(format!("{}: the price must be 0 to 100000.", entry.item));
        }
    }
    for reward in &season.battle_pass.rewards {
        if !(1..=100).contains(&reward.tier) {
            problems.push(format!("{}: the tier must be 1 to 100.", reward.item));
        }
        if !reward.item.contains(':') {
            problems.push(format!("{}: use a full template id, like AthenaCharacter:CID_...", reward.item));
        }
    }
    for (name, text) in [("DefaultGame.ini", &season.hotfix.game_ini), ("DefaultEngine.ini", &season.hotfix.engine_ini)] {
        if text.len() > 64 * 1024 {
            problems.push(format!("The {name} hotfix lines are over 64 KB."));
        }
    }
    let url = season.launcher.manifest_url.trim();
    if !url.is_empty() && !url.starts_with("https://") {
        problems.push("The launcher's list address must start with https://.".into());
    }
    problems.dedup();
    problems
}

// ---- The catalogue ------------------------------------------------------------------------------------------------------------

/// An item a season can sell or give: from the season catalogue the server itself uses (`data/cosmetics-by-season.json`).
#[derive(Clone, Debug, PartialEq)]
pub struct CatalogItem {
    pub id: String,
    pub template: String,
    pub name: String,
    pub kind: String,
    pub rarity: String,
    pub season: u32,
}

pub fn catalog() -> Vec<CatalogItem> {
    let doc: serde_json::Value = serde_json::from_str(include_str!("../../data/cosmetics-by-season.json")).unwrap_or_default();
    let mut out = Vec::new();
    if let Some(seasons) = doc["seasons"].as_object() {
        for (season, items) in seasons {
            let season = season.parse().unwrap_or(0);
            for i in items.as_array().into_iter().flatten() {
                let text = |k: &str| i[k].as_str().unwrap_or("").to_string();
                if !text("template").contains(':') {
                    continue;
                }
                out.push(CatalogItem { id: text("id"), template: text("template"), name: text("name"), kind: text("kind"), rarity: text("rarity"), season });
            }
        }
    }
    out.sort_by(|a, b| (a.season, &a.kind, &a.name).cmp(&(b.season, &b.kind, &b.name)));
    out
}

/// The items whose name, id or kind holds every word of `query` (and, if given, only of `season`).
pub fn search<'a>(items: &'a [CatalogItem], query: &str, season: Option<u32>) -> Vec<&'a CatalogItem> {
    let words: Vec<String> = query.split_whitespace().map(str::to_ascii_lowercase).collect();
    items
        .iter()
        .filter(|i| season.is_none_or(|s| i.season == s))
        .filter(|i| {
            let hay = format!("{} {} {}", i.name, i.id, i.kind).to_ascii_lowercase();
            words.iter().all(|w| hay.contains(w))
        })
        .collect()
}

/// An item by what a season file names it (its id or its full template id).
pub fn find<'a>(items: &'a [CatalogItem], named: &str) -> Option<&'a CatalogItem> {
    let named = named.trim();
    items.iter().find(|i| i.id.eq_ignore_ascii_case(named) || i.template.eq_ignore_ascii_case(named))
}

fn rarity_colour(rarity: &str) -> Color32 {
    match rarity {
        "uncommon" => Color32::from_rgb(90, 180, 70),
        "rare" => Color32::from_rgb(60, 140, 230),
        "epic" => Color32::from_rgb(170, 80, 230),
        "legendary" => Color32::from_rgb(230, 140, 40),
        "" | "common" => Color32::from_rgb(130, 130, 140),
        _ => Color32::from_rgb(200, 60, 120),
    }
}

// ---- The page ----------------------------------------------------------------------------------------------------------------

/// Where the item picker will put what is chosen.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Target {
    Weekly(usize),
    Daily(usize),
    Reward(usize),
}

pub struct SeasonMaker {
    season: Season,
    path: Option<std::path::PathBuf>,
    items: Vec<CatalogItem>,
    picking: Option<Target>,
    query: String,
    only_season: Option<u32>,
}

impl Default for SeasonMaker {
    fn default() -> Self {
        Self { season: Season::default(), path: None, items: catalog(), picking: None, query: String::new(), only_season: None }
    }
}

impl SeasonMaker {
    pub fn show(&mut self, ui: &mut egui::Ui, status: &mut String) {
        crate::heading(ui, "Season", "Your season's shop, battle pass, messages, maintenance, launcher notice and hotfix lines. Load the saved file on your server: admin.retrora.org > Remote control.");
        self.picker(ui);
        let height = ui.available_height();
        ui.horizontal_top(|ui| {
            ui.allocate_ui_with_layout(egui::vec2(560.0, height), egui::Layout::top_down(egui::Align::Min), |ui| {
                ui.set_width(560.0);
                egui::ScrollArea::vertical().id_salt("season-left").max_height(height).auto_shrink(false).show(ui, |ui| {
                    self.file(ui, status);
                    self.shop(ui);
                    self.pass(ui);
                });
            });
            ui.add_space(12.0);
            ui.allocate_ui_with_layout(egui::vec2(ui.available_width(), height), egui::Layout::top_down(egui::Align::Min), |ui| {
                egui::ScrollArea::vertical().id_salt("season-right").max_height(height).auto_shrink(false).show(ui, |ui| {
                    self.messages(ui);
                    self.running(ui);
                    self.hotfix(ui);
                });
            });
        });
    }

    fn file(&mut self, ui: &mut egui::Ui, status: &mut String) {
        let problems = check(&self.season);
        crate::modeler::panel(ui, "Season file", |ui| {
            ui.horizontal(|ui| {
                if ui.button("New").clicked() {
                    self.season = Season::default();
                    self.path = None;
                    *status = "A new season.".into();
                }
                if ui.button("Open...").clicked() {
                    if let Some(path) = rfd::FileDialog::new().add_filter("Season", &["json"]).pick_file() {
                        match std::fs::read_to_string(&path).map_err(|e| e.to_string()).and_then(|t| from_json(&t)) {
                            Ok(s) => {
                                self.season = s;
                                *status = format!("Opened {}.", path.display());
                                self.path = Some(path);
                            }
                            Err(e) => *status = e,
                        }
                    }
                }
                if ui.add_enabled(problems.is_empty(), egui::Button::new(RichText::new("Save season.json").strong()).fill(crate::ACCENT)).clicked() {
                    let mut dialog = rfd::FileDialog::new().add_filter("Season", &["json"]).set_file_name("season.json");
                    if let Some(dir) = self.path.as_ref().and_then(|p| p.parent()) {
                        dialog = dialog.set_directory(dir);
                    }
                    if let Some(path) = dialog.save_file() {
                        match std::fs::write(&path, to_json(&self.season)) {
                            Ok(()) => {
                                *status = format!("Saved {}.", path.display());
                                self.path = Some(path);
                            }
                            Err(e) => *status = format!("Could not save: {e}"),
                        }
                    }
                }
            });
            for p in &problems {
                ui.label(RichText::new(p).color(crate::DANGER));
            }
            if problems.is_empty() {
                ui.label(RichText::new("Ready.").color(crate::OK));
            }
        });
    }

    /// One item's line: its field, a Pick button, and the catalogue's name for it.
    fn item_row(ui: &mut egui::Ui, items: &[CatalogItem], item: &mut String, target: Target, picking: &mut Option<Target>) {
        ui.add(egui::TextEdit::singleline(item).hint_text("CID_... or pick").desired_width(190.0));
        if ui.small_button("Pick...").clicked() {
            *picking = Some(target);
        }
        match find(items, item) {
            Some(i) => ui.label(RichText::new(&i.name).color(rarity_colour(&i.rarity))),
            None if item.trim().is_empty() => ui.label(""),
            None => ui.label(RichText::new("not in the catalogue (a custom item?)").color(crate::TEXT_DIM).size(12.0)),
        };
    }

    fn shop(&mut self, ui: &mut egui::Ui) {
        let items = &self.items;
        let picking = &mut self.picking;
        let s = &mut self.season;
        crate::modeler::panel(ui, "Item shop", |ui| {
            ui.horizontal(|ui| {
                ui.radio_value(&mut s.shop.mode, ShopMode::Add, "Beside the day's rotation");
                ui.radio_value(&mut s.shop.mode, ShopMode::Replace, "Only these");
            });
            for weekly in [true, false] {
                let list = if weekly { &mut s.shop.weekly } else { &mut s.shop.daily };
                ui.add_space(6.0);
                ui.label(RichText::new(if weekly { "Featured (weekly)" } else { "Daily" }).strong());
                let mut remove = None;
                for (i, entry) in list.iter_mut().enumerate() {
                    ui.horizontal(|ui| {
                        Self::item_row(ui, items, &mut entry.item, if weekly { Target::Weekly(i) } else { Target::Daily(i) }, picking);
                        let mut priced = entry.price.is_some();
                        ui.checkbox(&mut priced, "");
                        if priced {
                            let mut price = entry.price.unwrap_or(800);
                            ui.add(egui::DragValue::new(&mut price).range(0..=100_000).suffix(" V"));
                            entry.price = Some(price);
                        } else {
                            entry.price = None;
                        }
                        if ui.small_button("Remove").clicked() {
                            remove = Some(i);
                        }
                    });
                }
                if let Some(i) = remove {
                    list.remove(i);
                }
                if ui.small_button("Add an item").clicked() {
                    list.push(ShopEntry::default());
                }
                // The cards as the shop shows them: name, rarity, price.
                ui.horizontal_wrapped(|ui| {
                    for entry in list.iter() {
                        let found = find(items, &entry.item);
                        let (name, rarity) = found.map_or((entry.name.clone().unwrap_or_else(|| entry.item.clone()), String::new()), |i| (entry.name.clone().unwrap_or_else(|| i.name.clone()), i.rarity.clone()));
                        egui::Frame::new().fill(rarity_colour(&rarity).gamma_multiply(0.55)).stroke(egui::Stroke::new(1.0, rarity_colour(&rarity))).inner_margin(6.0).corner_radius(4.0).show(ui, |ui| {
                            ui.set_width(96.0);
                            ui.label(RichText::new(name).strong().size(12.0));
                            ui.label(RichText::new(entry.price.map_or("its own price".to_string(), |p| format!("{p} V-Bucks"))).size(11.0));
                        });
                    }
                });
            }
        });
    }

    fn pass(&mut self, ui: &mut egui::Ui) {
        let items = &self.items;
        let picking = &mut self.picking;
        let s = &mut self.season;
        crate::modeler::panel(ui, "Battle pass rewards", |ui| {
            ui.label(RichText::new("Given once the pass reaches the tier, on top of the season's own; a paid one needs the pass bought.").color(crate::TEXT_DIM).size(12.0));
            let mut remove = None;
            for (i, reward) in s.battle_pass.rewards.iter_mut().enumerate() {
                ui.horizontal(|ui| {
                    ui.add(egui::DragValue::new(&mut reward.tier).range(1..=100).prefix("tier "));
                    Self::item_row(ui, items, &mut reward.item, Target::Reward(i), picking);
                    ui.checkbox(&mut reward.paid, "paid");
                    if ui.small_button("Remove").clicked() {
                        remove = Some(i);
                    }
                });
            }
            if let Some(i) = remove {
                s.battle_pass.rewards.remove(i);
            }
            if ui.small_button("Add a reward").clicked() {
                let next = s.battle_pass.rewards.iter().map(|r| r.tier).max().unwrap_or(0) + 1;
                s.battle_pass.rewards.push(PassReward { tier: next.min(100), item: String::new(), paid: false });
            }
            // The hundred tiers: free rewards green, paid gold, both split.
            let cell = 24.0;
            let (rect, response) = ui.allocate_exact_size(egui::vec2(cell * 10.0, cell * 10.0), egui::Sense::hover());
            let painter = ui.painter_at(rect);
            for tier in 1..=100i64 {
                let k = (tier - 1) as f32;
                let r = egui::Rect::from_min_size(rect.min + egui::vec2((k % 10.0) * cell, (k / 10.0).floor() * cell), egui::vec2(cell - 2.0, cell - 2.0));
                let here: Vec<&PassReward> = s.battle_pass.rewards.iter().filter(|x| x.tier == tier).collect();
                let fill = match (here.iter().any(|x| !x.paid), here.iter().any(|x| x.paid)) {
                    (true, true) => Color32::from_rgb(170, 160, 60),
                    (true, false) => Color32::from_rgb(60, 150, 80),
                    (false, true) => Color32::from_rgb(200, 150, 40),
                    _ => crate::SURFACE_HIGH,
                };
                painter.rect_filled(r, 3.0, fill);
                painter.text(r.center(), egui::Align2::CENTER_CENTER, tier.to_string(), egui::FontId::proportional(9.0), crate::TEXT_DIM);
                if response.hover_pos().is_some_and(|p| r.contains(p)) && !here.is_empty() {
                    let text: Vec<String> = here.iter().map(|x| format!("{}{}", find(items, &x.item).map_or(x.item.clone(), |i| i.name.clone()), if x.paid { " (paid)" } else { "" })).collect();
                    response.clone().on_hover_text(format!("Tier {tier}: {}", text.join(", ")));
                }
            }
        });
    }

    fn messages(&mut self, ui: &mut egui::Ui) {
        let m = &mut self.season.messages;
        crate::modeler::panel(ui, "Messages", |ui| {
            ui.label(RichText::new("Empty means the game's own text.").color(crate::TEXT_DIM).size(12.0));
            ui.add(egui::TextEdit::singleline(&mut m.login_title).hint_text("After sign-in: title").desired_width(f32::INFINITY));
            ui.add(egui::TextEdit::multiline(&mut m.login_body).hint_text("After sign-in: text").desired_rows(2).desired_width(f32::INFINITY));
            ui.add(egui::TextEdit::singleline(&mut m.emergency_title).hint_text("Lobby notice: title").desired_width(f32::INFINITY));
            ui.add(egui::TextEdit::multiline(&mut m.emergency_body).hint_text("Lobby notice: text (shown when it has text)").desired_rows(2).desired_width(f32::INFINITY));
            ui.add(egui::TextEdit::singleline(&mut m.matchmaking_closed).hint_text("When Play is refused").desired_width(f32::INFINITY));
            ui.add(egui::TextEdit::singleline(&mut m.no_game_server).hint_text("Save the World: no game server").desired_width(f32::INFINITY));
        });
    }

    fn running(&mut self, ui: &mut egui::Ui) {
        let s = &mut self.season;
        crate::modeler::panel(ui, "Maintenance and the launcher", |ui| {
            ui.checkbox(&mut s.status.maintenance, "Servers are down for maintenance");
            ui.add_enabled(s.status.maintenance, egui::Checkbox::new(&mut s.status.lock_admins, "Keep admins out too"));
            ui.add(egui::TextEdit::singleline(&mut s.status.message).hint_text("Maintenance message").desired_width(f32::INFINITY));
            ui.separator();
            ui.add(egui::TextEdit::singleline(&mut s.launcher.notice).hint_text("A notice every launcher shows").desired_width(f32::INFINITY));
            ui.checkbox(&mut s.launcher.updates_paused, "Pause launcher updates");
            ui.add(egui::TextEdit::singleline(&mut s.launcher.manifest_url).hint_text("Another update list (https://...latest.json), to roll back").desired_width(f32::INFINITY));
        });
    }

    fn hotfix(&mut self, ui: &mut egui::Ui) {
        let h = &mut self.season.hotfix;
        crate::modeler::panel(ui, "Hotfix lines", |ui| {
            ui.label(RichText::new("Added to the end of the game's DefaultGame.ini and DefaultEngine.ini at sign-in. A wrong line can stop the game starting: change one thing at a time.").color(crate::TEXT_DIM).size(12.0));
            ui.label(RichText::new("DefaultGame.ini").strong());
            ui.add(egui::TextEdit::multiline(&mut h.game_ini).font(egui::TextStyle::Monospace).desired_rows(4).desired_width(f32::INFINITY));
            ui.label(RichText::new("DefaultEngine.ini").strong());
            ui.add(egui::TextEdit::multiline(&mut h.engine_ini).font(egui::TextStyle::Monospace).desired_rows(4).desired_width(f32::INFINITY));
        });
    }

    /// The item picker: a window over the page while a Pick button is open.
    fn picker(&mut self, ui: &mut egui::Ui) {
        let Some(target) = self.picking else { return };
        let mut open = true;
        let mut chosen: Option<CatalogItem> = None;
        egui::Window::new("Pick an item").open(&mut open).default_size([520.0, 480.0]).collapsible(false).show(ui.ctx(), |ui| {
            ui.horizontal(|ui| {
                ui.add(egui::TextEdit::singleline(&mut self.query).hint_text("Search: name, id or kind (outfit, pickaxe, emote...)").desired_width(320.0));
                egui::ComboBox::from_id_salt("pick-season").selected_text(self.only_season.map_or("Any season".to_string(), |s| format!("Season {s}"))).show_ui(ui, |ui| {
                    ui.selectable_value(&mut self.only_season, None, "Any season");
                    for s in 1..=10 {
                        ui.selectable_value(&mut self.only_season, Some(s), format!("Season {s}"));
                    }
                });
            });
            let found = search(&self.items, &self.query, self.only_season);
            ui.label(RichText::new(format!("{} items", found.len())).color(crate::TEXT_DIM).size(12.0));
            egui::ScrollArea::vertical().max_height(380.0).show_rows(ui, 22.0, found.len(), |ui, rows| {
                for row in rows {
                    let i = found[row];
                    ui.horizontal(|ui| {
                        if ui.add(egui::Button::new(RichText::new(&i.name).color(rarity_colour(&i.rarity))).min_size(egui::vec2(200.0, 0.0))).clicked() {
                            chosen = Some(i.clone());
                        }
                        ui.label(RichText::new(format!("{} · season {} · {}", i.kind, i.season, i.id)).color(crate::TEXT_DIM).size(12.0));
                    });
                }
            });
        });
        if let Some(item) = chosen {
            match target {
                // The shop takes an item's id; the pass needs the full template id.
                Target::Weekly(i) => self.season.shop.weekly[i].item = item.id,
                Target::Daily(i) => self.season.shop.daily[i].item = item.id,
                Target::Reward(i) => self.season.battle_pass.rewards[i].item = item.template,
            }
            self.picking = None;
        } else if !open {
            self.picking = None;
        }
    }
}

pub fn to_json(season: &Season) -> String {
    serde_json::to_string_pretty(season).unwrap_or_default()
}

/// A saved season (a byte-order mark, which Windows editors add, is skipped).
pub fn from_json(text: &str) -> Result<Season, String> {
    serde_json::from_str(text.trim_start_matches('\u{feff}')).map_err(|e| format!("That is not a saved season ({e})."))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_season_saves_as_the_servers_sections() {
        let season = Season::default();
        let json: serde_json::Value = serde_json::from_str(&to_json(&season)).unwrap();
        for section in ["status", "messages", "shop", "battle_pass", "launcher", "hotfix"] {
            assert!(json[section].is_object(), "{section}");
        }
        assert_eq!(json["shop"]["mode"], "add");
        assert_eq!(json["shop"]["weekly"][0]["price"], 1200);
        assert!(json["shop"]["weekly"][0].get("name").is_none(), "an empty name is left for the server's default");
        assert_eq!(from_json(&to_json(&season)).unwrap(), season);
        assert!(check(&season).is_empty());
    }

    #[test]
    fn what_the_server_refuses_is_named() {
        let mut season = Season::default();
        season.shop.weekly[0].price = Some(-5);
        season.battle_pass.rewards[0].item = "EID_NoType".into();
        season.battle_pass.rewards[0].tier = 0;
        season.launcher.manifest_url = "http://example.com".into();
        assert_eq!(check(&season).len(), 4);
        assert!(from_json("{nope").is_err());
        assert_eq!(from_json("\u{feff}{}").unwrap().shop.weekly.len(), 1, "missing parts take their defaults");
        let mut big = Season::default();
        big.hotfix.engine_ini = "x".repeat(70 * 1024);
        assert!(check(&big).iter().any(|p| p.contains("64 KB")));
    }

    #[test]
    fn the_catalogue_finds_items_by_name_id_kind_and_season() {
        let items = catalog();
        assert!(items.len() > 300, "{}", items.len());
        assert!(items.iter().all(|i| i.template.contains(':') && !i.name.is_empty()));
        // The first back bling of season 2, found by words of its name and kind, and by its id or template.
        let squire = search(&items, "squire backpack", None);
        assert!(squire.iter().any(|i| i.id == "BID_001_BlueSquire"), "{squire:?}");
        assert_eq!(find(&items, "bid_001_bluesquire").map(|i| i.season), Some(2));
        assert_eq!(find(&items, "AthenaBackpack:BID_001_BlueSquire").map(|i| i.name.as_str()), Some("Squire Shield"));
        assert!(search(&items, "", Some(3)).iter().all(|i| i.season == 3));
        assert!(search(&items, "no such thing at all", None).is_empty());
    }
}
