//! The Mode maker page: a game mode as data (`*.rmode.json`): teams and players, bots, building, the storm's circles, respawning,
//! what players start with, and how much loot there is. The server serves its playlists from a fixed list today (`og.rs`
//! `MODE_SETS`); loading these files is the server's part, asked for in `HANDOFF.md`.

use crate::{heading, modeler, ACCENT, DANGER, OK, OUTLINE, SURFACE_HIGH, TEXT_DIM};
use eframe::egui::{self, Color32, RichText};
use serde::{Deserialize, Serialize};

pub const FORMAT: u32 = 1;

/// One storm circle: it waits, then shrinks to its radius over `shrink` seconds; standing outside costs `damage` a second.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Phase {
    pub wait: u32,
    pub shrink: u32,
    /// Metres from the circle's middle.
    pub radius: f32,
    pub damage: u32,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Start {
    pub health: u32,
    pub shield: u32,
    pub wood: u32,
    pub stone: u32,
    pub metal: u32,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Loot {
    /// How often each rarity drops, common to legendary (relative weights).
    pub rarity: [u32; 5],
    /// Floor loot and chests, as a share of the normal amount (1 is normal).
    pub floor: f32,
    pub chests: f32,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Mode {
    pub format: u32,
    pub name: String,
    #[serde(default)]
    pub description: String,
    /// The playlist id the game asks for (`playlist_...`, letters, digits and underscores).
    pub playlist: String,
    pub team_size: u32,
    pub max_players: u32,
    /// Empty places are filled with bots to `max_players`.
    pub fill_with_bots: bool,
    pub building: bool,
    /// Seconds a player waits to come back; `None`: one life.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub respawn: Option<u32>,
    /// Minutes; 0 is no limit. A respawn mode ends on time (or on `score_to_win` eliminations).
    pub time_limit: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub score_to_win: Option<u32>,
    pub storm: Vec<Phase>,
    pub start: Start,
    pub loot: Loot,
    /// A Retrora map (`*.rmap.json`) by name to play on instead of the island; empty is the island.
    #[serde(default)]
    pub map: String,
}

/// A playlist id from a name: `playlist_retrora_` and the name's letters and digits.
pub fn playlist_for(name: &str) -> String {
    let slug: String = name.to_ascii_lowercase().chars().map(|c| if c.is_ascii_alphanumeric() { c } else { '_' }).collect();
    let slug = slug.split('_').filter(|s| !s.is_empty()).collect::<Vec<_>>().join("_");
    format!("playlist_retrora_{}", if slug.is_empty() { "mode".into() } else { slug })
}

impl Mode {
    /// What is wrong with the mode, as sentences (empty when it is fine).
    pub fn problems(&self) -> Vec<String> {
        let mut out = Vec::new();
        if self.name.trim().is_empty() || self.name.chars().count() > 40 {
            out.push("The name needs 1 to 40 characters.".to_string());
        }
        if !self.playlist.starts_with("playlist_") || self.playlist.len() > 80 || !self.playlist.chars().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_') {
            out.push("The playlist id is playlist_ then lowercase letters, digits and underscores (80 at most).".into());
        }
        // Big teams are a mode of their own (two sides of twenty and more).
        if !(1..=50).contains(&self.team_size) {
            out.push("A team is 1 to 50 players.".into());
        }
        if !(2..=100).contains(&self.max_players) {
            out.push("A match has 2 to 100 players.".into());
        } else if self.team_size > 0 && self.max_players % self.team_size != 0 {
            out.push(format!("{} players do not split into teams of {}.", self.max_players, self.team_size));
        } else if self.team_size > 0 && self.max_players / self.team_size < 2 {
            out.push("A match needs at least two teams.".into());
        }
        if self.respawn.is_some() && self.time_limit == 0 && self.score_to_win.is_none() {
            out.push("With respawning, a match needs a time limit or a score to win, or it never ends.".into());
        }
        for (i, pair) in self.storm.windows(2).enumerate() {
            if pair[1].radius >= pair[0].radius {
                out.push(format!("Storm circle {} must be smaller than circle {}.", i + 2, i + 1));
            }
        }
        if self.storm.iter().any(|p| p.radius < 0.0) {
            out.push("A storm circle cannot be smaller than nothing.".into());
        }
        if self.start.health == 0 || self.start.health > 100 || self.start.shield > 100 {
            out.push("Players start with 1 to 100 health and 0 to 100 shield.".into());
        }
        if self.start.wood.max(self.start.stone).max(self.start.metal) > 999 {
            out.push("Materials are 0 to 999 each.".into());
        }
        if self.loot.rarity.iter().all(|&w| w == 0) {
            out.push("Some rarity of loot must be able to drop.".into());
        }
        if !(0.0..=5.0).contains(&self.loot.floor) || !(0.0..=5.0).contains(&self.loot.chests) {
            out.push("Floor loot and chests are 0 to 5 times the normal amount.".into());
        }
        out
    }

    /// How long the storm takes to close, in seconds.
    pub fn storm_seconds(&self) -> u32 {
        self.storm.iter().map(|p| p.wait + p.shrink).sum()
    }
}

// ---- Presets (original) ------------------------------------------------------------------------------------------------------

fn classic_storm() -> Vec<Phase> {
    vec![
        Phase { wait: 120, shrink: 180, radius: 1200.0, damage: 1 },
        Phase { wait: 120, shrink: 120, radius: 700.0, damage: 1 },
        Phase { wait: 90, shrink: 90, radius: 400.0, damage: 2 },
        Phase { wait: 60, shrink: 60, radius: 200.0, damage: 5 },
        Phase { wait: 45, shrink: 45, radius: 80.0, damage: 8 },
        Phase { wait: 30, shrink: 30, radius: 0.0, damage: 10 },
    ]
}

fn base(name: &str) -> Mode {
    Mode {
        format: FORMAT,
        name: name.into(),
        description: String::new(),
        playlist: playlist_for(name),
        team_size: 1,
        max_players: 100,
        fill_with_bots: true,
        building: true,
        respawn: None,
        time_limit: 0,
        score_to_win: None,
        storm: classic_storm(),
        start: Start { health: 100, shield: 0, wood: 0, stone: 0, metal: 0 },
        loot: Loot { rarity: [40, 30, 18, 9, 3], floor: 1.0, chests: 1.0 },
        map: String::new(),
    }
}

pub fn presets() -> Vec<Mode> {
    vec![
        Mode { description: "Everyone for themselves. Last one standing wins.".into(), ..base("Solo") },
        Mode { description: "Teams of four.".into(), team_size: 4, ..base("Squads") },
        Mode { description: "No building: more shield to start, more loot on the ground.".into(), building: false, start: Start { health: 100, shield: 50, wood: 0, stone: 0, metal: 0 }, loot: Loot { rarity: [40, 30, 18, 9, 3], floor: 1.5, chests: 1.2 }, ..base("Zero Build Solo") },
        Mode {
            description: "Two teams of twenty, back in five seconds, first to 100 eliminations.".into(),
            team_size: 20,
            max_players: 40,
            respawn: Some(5),
            time_limit: 20,
            score_to_win: Some(100),
            storm: vec![Phase { wait: 300, shrink: 240, radius: 600.0, damage: 1 }, Phase { wait: 240, shrink: 180, radius: 300.0, damage: 2 }],
            start: Start { health: 100, shield: 50, wood: 300, stone: 300, metal: 300 },
            loot: Loot { rarity: [10, 30, 35, 18, 7], floor: 2.0, chests: 1.5 },
            ..base("Respawn Rumble")
        },
    ]
}

// ---- The page ----------------------------------------------------------------------------------------------------------------

pub struct ModeMaker {
    mode: Mode,
    path: Option<std::path::PathBuf>,
    /// The playlist id follows the name until it is edited by hand.
    playlist_by_hand: bool,
}

impl Default for ModeMaker {
    fn default() -> Self {
        Self { mode: presets().remove(0), path: None, playlist_by_hand: false }
    }
}

impl ModeMaker {
    /// The mode being made, for the editor's project.
    pub fn mode(&self) -> &Mode {
        &self.mode
    }

    pub fn set_mode(&mut self, mode: Mode) {
        self.mode = mode;
        self.playlist_by_hand = true;
    }

    pub fn show(&mut self, ui: &mut egui::Ui, status: &mut String) {
        heading(ui, "Mode maker", "A game mode as data: teams, bots, building, the storm, respawning, starting kit and loot. Saved as a mode file for the server to load.");
        let height = ui.available_height();
        ui.horizontal_top(|ui| {
            ui.allocate_ui_with_layout(egui::vec2(470.0, height), egui::Layout::top_down(egui::Align::Min), |ui| {
                ui.set_width(470.0);
                egui::ScrollArea::vertical().id_salt("mode-left").max_height(height).auto_shrink(false).show(ui, |ui| self.rules(ui));
            });
            ui.add_space(12.0);
            ui.allocate_ui_with_layout(egui::vec2(ui.available_width(), height), egui::Layout::top_down(egui::Align::Min), |ui| {
                egui::ScrollArea::vertical().id_salt("mode-right").max_height(height).auto_shrink(false).show(ui, |ui| {
                    self.storm(ui);
                    self.file(ui, status);
                });
            });
        });
    }

    fn rules(&mut self, ui: &mut egui::Ui) {
        let m = &mut self.mode;
        modeler::panel(ui, "The mode", |ui| {
            ui.horizontal(|ui| {
                ui.label(RichText::new("Name").color(TEXT_DIM));
                if ui.add(egui::TextEdit::singleline(&mut m.name).desired_width(260.0)).changed() && !self.playlist_by_hand {
                    m.playlist = playlist_for(&m.name);
                }
            });
            ui.horizontal(|ui| {
                ui.label(RichText::new("Playlist id").color(TEXT_DIM));
                if ui.add(egui::TextEdit::singleline(&mut m.playlist).desired_width(260.0).font(egui::TextStyle::Monospace)).changed() {
                    self.playlist_by_hand = true;
                }
            });
            ui.add(egui::TextEdit::multiline(&mut m.description).hint_text("What the Play screen says about it").desired_rows(2).desired_width(f32::INFINITY));
        });
        modeler::panel(ui, "Players", |ui| {
            ui.add(egui::Slider::new(&mut m.team_size, 1..=50).text("per team"));
            ui.add(egui::Slider::new(&mut m.max_players, 2..=100).text("in a match"));
            ui.label(RichText::new(format!("{} teams", if m.team_size > 0 { m.max_players / m.team_size } else { 0 })).color(TEXT_DIM).size(12.0));
            ui.checkbox(&mut m.fill_with_bots, "Fill empty places with bots");
            ui.checkbox(&mut m.building, "Building");
        });
        modeler::panel(ui, "Lives and the end", |ui| {
            let mut respawns = m.respawn.is_some();
            if ui.checkbox(&mut respawns, "Respawn").changed() {
                m.respawn = respawns.then_some(5);
            }
            if let Some(r) = &mut m.respawn {
                ui.add(egui::Slider::new(r, 0..=60).text("seconds to come back"));
            }
            ui.add(egui::Slider::new(&mut m.time_limit, 0..=60).text("minutes (0: no limit)"));
            let mut scored = m.score_to_win.is_some();
            if ui.checkbox(&mut scored, "Win on eliminations").changed() {
                m.score_to_win = scored.then_some(50);
            }
            if let Some(s) = &mut m.score_to_win {
                ui.add(egui::Slider::new(s, 1..=500).text("eliminations to win"));
            }
        });
        modeler::panel(ui, "Players start with", |ui| {
            ui.add(egui::Slider::new(&mut m.start.health, 1..=100).text("health"));
            ui.add(egui::Slider::new(&mut m.start.shield, 0..=100).text("shield"));
            for (v, label) in [(&mut m.start.wood, "wood"), (&mut m.start.stone, "stone"), (&mut m.start.metal, "metal")] {
                ui.add(egui::Slider::new(v, 0..=999).text(label));
            }
        });
        modeler::panel(ui, "Loot", |ui| {
            for (w, (label, c)) in m.loot.rarity.iter_mut().zip([("Common", [190, 190, 190]), ("Uncommon", [90, 200, 90]), ("Rare", [80, 150, 255]), ("Epic", [190, 100, 240]), ("Legendary", [240, 170, 50])]) {
                ui.add(egui::Slider::new(w, 0..=100).text(RichText::new(label).color(Color32::from_rgb(c[0], c[1], c[2]))));
            }
            ui.add(egui::Slider::new(&mut m.loot.floor, 0.0..=5.0).text("x floor loot"));
            ui.add(egui::Slider::new(&mut m.loot.chests, 0.0..=5.0).text("x chests"));
            ui.horizontal(|ui| {
                ui.label(RichText::new("Map").color(TEXT_DIM));
                ui.add(egui::TextEdit::singleline(&mut m.map).hint_text("the island (or a Retrora map's name)").desired_width(260.0));
            });
        });
    }

    fn storm(&mut self, ui: &mut egui::Ui) {
        let m = &mut self.mode;
        let mut remove = None;
        modeler::panel(ui, "The storm", |ui| {
            // The circles, each a ring, the first the widest.
            let side = 220.0;
            let (rect, _) = ui.allocate_exact_size(egui::vec2(side, side), egui::Sense::hover());
            let painter = ui.painter_at(rect);
            painter.rect_filled(rect, 6.0, SURFACE_HIGH);
            let widest = m.storm.first().map_or(1.0, |p| p.radius.max(1.0));
            for (i, p) in m.storm.iter().enumerate() {
                let r = p.radius / widest * (side / 2.0 - 8.0);
                let shade = 230 - (i as u8).saturating_mul(25);
                painter.circle_stroke(rect.center(), r.max(1.5), egui::Stroke::new(2.0, Color32::from_rgb(140, 90, shade)));
            }
            painter.rect_stroke(rect, 6.0, egui::Stroke::new(1.0, OUTLINE), egui::StrokeKind::Inside);
            let secs = m.storm_seconds();
            ui.label(RichText::new(format!("{} circles, closed after {}:{:02}", m.storm.len(), secs / 60, secs % 60)).color(TEXT_DIM).size(12.0));
            egui::Grid::new("storm-grid").striped(true).show(ui, |ui| {
                for h in ["", "wait s", "shrink s", "radius m", "damage/s", ""] {
                    ui.label(RichText::new(h).color(TEXT_DIM).size(12.0));
                }
                ui.end_row();
                for (i, p) in m.storm.iter_mut().enumerate() {
                    ui.label(format!("{}", i + 1));
                    ui.add(egui::DragValue::new(&mut p.wait).range(0..=900));
                    ui.add(egui::DragValue::new(&mut p.shrink).range(0..=900));
                    ui.add(egui::DragValue::new(&mut p.radius).range(0.0..=5000.0).speed(5.0));
                    ui.add(egui::DragValue::new(&mut p.damage).range(0..=100));
                    if ui.small_button("Remove").clicked() {
                        remove = Some(i);
                    }
                    ui.end_row();
                }
            });
            if ui.button("Add a circle").clicked() {
                let last = m.storm.last().cloned().unwrap_or(Phase { wait: 60, shrink: 60, radius: 1000.0, damage: 1 });
                m.storm.push(Phase { radius: (last.radius * 0.5).floor(), damage: last.damage + 1, ..last });
            }
        });
        if let Some(i) = remove {
            m.storm.remove(i);
        }
    }

    fn file(&mut self, ui: &mut egui::Ui, status: &mut String) {
        let mut preset = None;
        modeler::panel(ui, "Save", |ui| {
            ui.horizontal_wrapped(|ui| {
                ui.label(RichText::new("Start from").color(TEXT_DIM));
                for p in presets() {
                    if ui.button(&p.name).clicked() {
                        preset = Some(p);
                    }
                }
            });
            let problems = self.mode.problems();
            for p in &problems {
                ui.label(RichText::new(p).color(DANGER));
            }
            if problems.is_empty() {
                ui.label(RichText::new("Ready.").color(OK));
            }
            ui.horizontal(|ui| {
                if ui.button("Open...").clicked() {
                    if let Some(path) = rfd::FileDialog::new().add_filter("Mode", &["json"]).pick_file() {
                        match std::fs::read_to_string(&path).map_err(|e| e.to_string()).and_then(|t| serde_json::from_str::<Mode>(&t).map_err(|e| format!("That is not a Retrora mode: {e}"))) {
                            Ok(m) if m.format == FORMAT => {
                                preset = Some(m);
                                self.playlist_by_hand = true;
                                *status = format!("Opened {}.", path.display());
                                self.path = Some(path);
                            }
                            Ok(m) => *status = format!("That mode is format {}; this app reads {FORMAT}.", m.format),
                            Err(e) => *status = e,
                        }
                    }
                }
                if ui.add_enabled(problems.is_empty(), egui::Button::new(RichText::new("Save mode...").strong()).fill(ACCENT)).clicked() {
                    if let Some(path) = rfd::FileDialog::new().add_filter("Mode", &["json"]).set_file_name(format!("{}.rmode.json", modeler::file_stem(&self.mode.name))).save_file() {
                        *status = match serde_json::to_string_pretty(&self.mode).map_err(|e| e.to_string()).and_then(|t| std::fs::write(&path, t).map_err(|e| e.to_string())) {
                            Ok(()) => format!("Saved {}.", path.display()),
                            Err(e) => format!("Could not save: {e}"),
                        };
                        self.path = Some(path);
                    }
                }
            });
            ui.label(RichText::new("The server does not load mode files yet: its playlists are a fixed list for now.").color(TEXT_DIM).size(12.0));
        });
        if let Some(p) = preset {
            self.mode = p;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn presets_are_sound_and_round_trip() {
        for m in presets() {
            assert!(m.problems().is_empty(), "{}: {:?}", m.name, m.problems());
            let back: Mode = serde_json::from_str(&serde_json::to_string(&m).unwrap()).unwrap();
            assert_eq!(back, m);
        }
        assert_eq!(presets()[0].storm_seconds(), 990, "six circles, 16:30 in all");
    }

    #[test]
    fn mistakes_are_named() {
        let solo = presets().remove(0);
        let says = |m: Mode, part: &str| {
            let p = m.problems();
            assert!(p.iter().any(|x| x.contains(part)), "{part}: {p:?}");
        };
        says(Mode { team_size: 3, max_players: 100, ..solo.clone() }, "do not split");
        says(Mode { team_size: 16, max_players: 16, ..solo.clone() }, "two teams");
        says(Mode { respawn: Some(5), ..solo.clone() }, "never ends");
        says(Mode { storm: vec![Phase { wait: 1, shrink: 1, radius: 100.0, damage: 1 }, Phase { wait: 1, shrink: 1, radius: 200.0, damage: 1 }], ..solo.clone() }, "smaller");
        says(Mode { playlist: "Playlist Fun!".into(), ..solo.clone() }, "playlist id");
        says(Mode { loot: Loot { rarity: [0; 5], floor: 1.0, chests: 1.0 }, ..solo.clone() }, "rarity");
        says(Mode { start: Start { health: 0, ..solo.start.clone() }, ..solo }, "health");
    }

    #[test]
    fn a_playlist_id_comes_from_the_name() {
        assert_eq!(playlist_for("Respawn Rumble"), "playlist_retrora_respawn_rumble");
        assert_eq!(playlist_for("  Zero-Build!! Duos 2 "), "playlist_retrora_zero_build_duos_2");
        assert_eq!(playlist_for("???"), "playlist_retrora_mode");
    }
}
