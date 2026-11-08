//! The Editor page: the lightweight editor, the map maker, the mode maker and the asset viewer in one window around one project
//! (`*.rproj.json`: a map and the mode played on it). A mesh found in the assets can be placed in the map as a game prop.

use crate::{map, mode, modeler, viewer, ACCENT, SURFACE_HIGH, TEXT, TEXT_DIM};
use eframe::egui::{self, RichText};
use serde::{Deserialize, Serialize};

pub const FORMAT: u32 = 1;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Project {
    pub format: u32,
    pub name: String,
    pub map: map::Map,
    pub mode: mode::Mode,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Tab {
    Map,
    Mode,
    Assets,
}

pub struct Editor {
    pub tab: Tab,
    name: String,
    path: Option<std::path::PathBuf>,
}

impl Default for Editor {
    fn default() -> Self {
        Self { tab: Tab::Map, name: "My Project".into(), path: None }
    }
}

/// A project's problems: its map's and its mode's, and the mode naming another map than its own.
pub fn problems(p: &Project) -> Vec<String> {
    let mut out: Vec<String> = p.map.problems().into_iter().map(|x| format!("Map: {x}")).collect();
    out.extend(p.mode.problems().into_iter().map(|x| format!("Mode: {x}")));
    if !p.mode.map.trim().is_empty() && p.mode.map.trim() != p.map.name.trim() {
        out.push(format!("The mode is set to play on \"{}\", not this project's map \"{}\".", p.mode.map, p.map.name));
    }
    out
}

impl Editor {
    pub fn show(&mut self, ui: &mut egui::Ui, status: &mut String, maps: &mut map::MapMaker, modes: &mut mode::ModeMaker, assets: &mut viewer::AssetViewer) {
        // The project bar: its name, its file, and the three tools as tabs.
        egui::Frame::new().fill(SURFACE_HIGH).inner_margin(8.0).show(ui, |ui| {
            ui.horizontal(|ui| {
                ui.label(RichText::new("Project").color(TEXT_DIM));
                ui.add(egui::TextEdit::singleline(&mut self.name).desired_width(180.0));
                if ui.button("Open...").clicked() {
                    if let Some(path) = rfd::FileDialog::new().add_filter("Retrora project", &["json"]).pick_file() {
                        match std::fs::read_to_string(&path).map_err(|e| e.to_string()).and_then(|t| serde_json::from_str::<Project>(&t).map_err(|e| format!("That is not a Retrora project: {e}"))) {
                            Ok(p) if p.format == FORMAT => {
                                self.name = p.name;
                                maps.set_map(p.map);
                                modes.set_mode(p.mode);
                                *status = format!("Opened {}.", path.display());
                                self.path = Some(path);
                            }
                            Ok(p) => *status = format!("That project is format {}; this app reads {FORMAT}.", p.format),
                            Err(e) => *status = e,
                        }
                    }
                }
                let project = Project { format: FORMAT, name: self.name.clone(), map: maps.map().clone(), mode: modes.mode().clone() };
                let found = problems(&project);
                if ui.add(egui::Button::new(RichText::new("Save project...").strong()).fill(ACCENT)).on_hover_text(if found.is_empty() { "The map and the mode, in one file".to_string() } else { found.join("\n") }).clicked() {
                    let mut dialog = rfd::FileDialog::new().add_filter("Retrora project", &["json"]).set_file_name(format!("{}.rproj.json", modeler::file_stem(&self.name)));
                    if let Some(dir) = self.path.as_ref().and_then(|p| p.parent()) {
                        dialog = dialog.set_directory(dir);
                    }
                    if let Some(path) = dialog.save_file() {
                        *status = match serde_json::to_string_pretty(&project).map_err(|e| e.to_string()).and_then(|t| std::fs::write(&path, t).map_err(|e| e.to_string())) {
                            Ok(()) if found.is_empty() => format!("Saved {}.", path.display()),
                            Ok(()) => format!("Saved {}, with {} things to fix: {}", path.display(), found.len(), found.join(" ")),
                            Err(e) => format!("Could not save: {e}"),
                        };
                        self.path = Some(path);
                    }
                }
                if ui.button("Play the mode on this map").on_hover_text("Sets the mode's map to this project's map").clicked() {
                    let mut m = modes.mode().clone();
                    m.map = maps.map().name.clone();
                    modes.set_mode(m);
                    *status = format!("The mode now plays on {}.", maps.map().name);
                }
                ui.separator();
                for (tab, label) in [(Tab::Map, "Map"), (Tab::Mode, "Mode"), (Tab::Assets, "Assets")] {
                    let text = RichText::new(label).strong().color(if self.tab == tab { TEXT } else { TEXT_DIM });
                    if ui.add(egui::Button::selectable(self.tab == tab, text)).clicked() {
                        self.tab = tab;
                    }
                }
            });
        });
        ui.add_space(6.0);
        match self.tab {
            Tab::Map => maps.show(ui, status),
            Tab::Mode => modes.show(ui, status),
            Tab::Assets => {
                assets.show(ui, status);
                ui.label(RichText::new("Open a static mesh and press \"Place in the map\" to put it in this project's map.").color(TEXT_DIM).size(12.0));
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_project_holds_a_map_and_its_mode_and_names_a_mismatch() {
        let island = map::hills();
        let mut solo = mode::presets().remove(0);
        solo.map = island.name.clone();
        let p = Project { format: FORMAT, name: "Seven Hills Solo".into(), map: island, mode: solo };
        assert!(problems(&p).is_empty(), "{:?}", problems(&p));
        let back: Project = serde_json::from_str(&serde_json::to_string(&p).unwrap()).unwrap();
        assert_eq!(back, p);
        let mut other = p.clone();
        other.mode.map = "Somewhere Else".into();
        assert!(problems(&other).iter().any(|x| x.contains("not this project's map")));
        let mut broken = p;
        broken.mode.team_size = 3;
        assert!(problems(&broken).iter().any(|x| x.starts_with("Mode:")));
    }
}
