//! The Webport converter page: turns an installed build's paks folder into the `manifest.json` the browser game streams the build
//! by (the job of `webport/examples/manifest.rs`, as a page). It writes the engine's own `retrora_web::remote::Manifest`, checked
//! with its `validate`, so the format is the engine's and cannot drift. The paks themselves are not copied or changed.

use crate::{heading, modeler, paks, ACCENT, DANGER, OK, TEXT_DIM};
use eframe::egui::{self, RichText};
use retrora_web::remote::{safe_name, Manifest, ManifestFile, TAIL_BYTES};
use sha2::{Digest, Sha256};
use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

/// A pak's version, from the footer in its last bytes.
pub fn pak_version(path: &Path, size: u64) -> Result<u32, String> {
    let mut f = std::fs::File::open(path).map_err(|e| format!("{}: {e}", path.display()))?;
    let len = TAIL_BYTES.min(size);
    f.seek(SeekFrom::Start(size - len)).map_err(|e| e.to_string())?;
    let mut tail = vec![0u8; len as usize];
    f.read_exact(&mut tail).map_err(|e| e.to_string())?;
    retrora_web::pak::footer(&tail).map(|(v, _, _)| v).ok_or_else(|| format!("{} has no pak footer", path.display()))
}

/// A file's SHA-256, adding each read's length to `done` (for the progress bar) and stopping early when `stop` is set.
pub fn sha256_of(path: &Path, done: &AtomicU64, stop: &AtomicBool) -> Result<String, String> {
    let mut f = std::fs::File::open(path).map_err(|e| e.to_string())?;
    let mut hasher = Sha256::new();
    let mut buf = vec![0u8; 8 << 20];
    loop {
        if stop.load(Ordering::Relaxed) {
            return Err("Stopped.".into());
        }
        let n = f.read(&mut buf).map_err(|e| e.to_string())?;
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n]);
        done.fetch_add(n as u64, Ordering::Relaxed);
    }
    Ok(hasher.finalize().iter().map(|b| format!("{b:02x}")).collect())
}

/// What a run found.
#[derive(Debug)]
pub struct Converted {
    pub manifest: Manifest,
    /// Paks left out because their names would need escaping in a URL.
    pub skipped: Vec<String>,
}

/// The paks in `folder`, in name order, as the browser game's manifest for `build`; hashed when `hash` is set.
pub fn convert(folder: &Path, build: &str, hash: bool, done: &AtomicU64, stop: &AtomicBool) -> Result<Converted, String> {
    if !safe_name(build) {
        return Err(format!("The build name {build:?} must be letters, digits, '.', '_' or '-'."));
    }
    let mut entries: Vec<_> = std::fs::read_dir(folder).map_err(|e| format!("{}: {e}", folder.display()))?.flatten().collect();
    entries.sort_by_key(|e| e.file_name());
    let (mut files, mut skipped) = (Vec::new(), Vec::new());
    for entry in entries {
        let name = entry.file_name().to_string_lossy().to_string();
        let meta = entry.metadata().map_err(|e| e.to_string())?;
        if !meta.is_file() || !name.to_ascii_lowercase().ends_with(".pak") {
            continue;
        }
        if !safe_name(&name) {
            skipped.push(name);
            continue;
        }
        let path = entry.path();
        let version = pak_version(&path, meta.len())?;
        let sha256 = if hash { Some(sha256_of(&path, done, stop)?) } else { None };
        files.push(ManifestFile { name, size: meta.len(), version: Some(version), sha256 });
    }
    if files.is_empty() {
        return Err(format!("No paks in {}.", folder.display()));
    }
    let manifest = Manifest { build: build.to_string(), files, cosmetics: None, portable_parts: Vec::new() };
    manifest.validate()?;
    Ok(Converted { manifest, skipped })
}

/// The bytes the paks in `folder` add up to (for the progress bar while hashing).
fn total_size(folder: &Path) -> u64 {
    std::fs::read_dir(folder)
        .map(|d| d.flatten().filter(|e| e.file_name().to_string_lossy().to_ascii_lowercase().ends_with(".pak")).filter_map(|e| e.metadata().ok()).map(|m| m.len()).sum())
        .unwrap_or(0)
}

fn human(bytes: u64) -> String {
    match bytes {
        b if b >= 1 << 30 => format!("{:.2} GB", b as f64 / (1u64 << 30) as f64),
        b if b >= 1 << 20 => format!("{:.1} MB", b as f64 / (1u64 << 20) as f64),
        b => format!("{} KB", b / 1024),
    }
}

/// A run in the background, its progress, and its result.
struct Job {
    done: Arc<AtomicU64>,
    stop: Arc<AtomicBool>,
    total: u64,
    result: Arc<Mutex<Option<Result<Converted, String>>>>,
}

pub struct Converter {
    folder: Option<PathBuf>,
    looked: bool,
    build: String,
    hash: bool,
    job: Option<Job>,
    last: Option<Result<Converted, String>>,
}

impl Default for Converter {
    fn default() -> Self {
        Self { folder: None, looked: false, build: "1.8.1".into(), hash: true, job: None, last: None }
    }
}

impl Converter {
    pub fn show(&mut self, ui: &mut egui::Ui, status: &mut String) {
        heading(ui, "Webport converter", "Make the manifest.json the browser game streams a build by: each pak's name, size and version, and its SHA-256 so players' downloads can be checked. The paks are not copied or changed.");
        if !self.looked {
            self.looked = true;
            self.folder = paks::find_181();
        }
        modeler::panel(ui, "The build", |ui| {
            ui.horizontal(|ui| {
                ui.label(RichText::new("Paks folder").color(TEXT_DIM));
                ui.label(self.folder.as_ref().map(|f| f.display().to_string()).unwrap_or_else(|| "none chosen".into()));
                if ui.button("Choose...").clicked() {
                    if let Some(f) = rfd::FileDialog::new().pick_folder() {
                        self.folder = Some(paks::paks_beside(&f).unwrap_or(f));
                        self.last = None;
                    }
                }
            });
            ui.horizontal(|ui| {
                ui.label(RichText::new("Build name").color(TEXT_DIM));
                ui.add(egui::TextEdit::singleline(&mut self.build).desired_width(120.0));
                ui.label(RichText::new("as the site names it (1.8.1, 3.6...)").color(TEXT_DIM).size(12.0));
            });
            ui.checkbox(&mut self.hash, "Take each pak's SHA-256 (reads every byte: minutes for a whole build)");
        });
        self.run_panel(ui, status);
        self.result_panel(ui, status);
    }

    fn run_panel(&mut self, ui: &mut egui::Ui, status: &mut String) {
        // A finished run hands its result over.
        if let Some(job) = &self.job {
            if let Some(result) = job.result.lock().ok().and_then(|mut r| r.take()) {
                *status = match &result {
                    Ok(c) => format!("{} paks, {} in all.", c.manifest.files.len(), human(c.manifest.total_bytes())),
                    Err(e) => e.clone(),
                };
                self.last = Some(result);
                self.job = None;
            }
        }
        modeler::panel(ui, "Convert", |ui| match &self.job {
            Some(job) => {
                let done = job.done.load(Ordering::Relaxed);
                let f = if job.total > 0 { done as f32 / job.total as f32 } else { 0.0 };
                ui.add(egui::ProgressBar::new(f).text(format!("{} of {}", human(done), human(job.total))));
                if ui.button("Stop").clicked() {
                    job.stop.store(true, Ordering::Relaxed);
                }
                ui.ctx().request_repaint_after(std::time::Duration::from_millis(200));
            }
            None => {
                let ready = self.folder.is_some() && safe_name(&self.build);
                if !safe_name(&self.build) {
                    ui.label(RichText::new("The build name must be letters, digits, '.', '_' or '-'.").color(DANGER));
                }
                if ui.add_enabled(ready, egui::Button::new(RichText::new("Make manifest").strong()).fill(ACCENT)).clicked() {
                    let folder = self.folder.clone().unwrap();
                    let (build, hash) = (self.build.clone(), self.hash);
                    let job = Job {
                        done: Arc::new(AtomicU64::new(0)),
                        stop: Arc::new(AtomicBool::new(false)),
                        total: if hash { total_size(&folder) } else { 0 },
                        result: Arc::new(Mutex::new(None)),
                    };
                    let (done, stop, result) = (job.done.clone(), job.stop.clone(), job.result.clone());
                    let ctx = ui.ctx().clone();
                    std::thread::spawn(move || {
                        let r = convert(&folder, &build, hash, &done, &stop);
                        if let Ok(mut slot) = result.lock() {
                            *slot = Some(r);
                        }
                        ctx.request_repaint();
                    });
                    self.job = Some(job);
                    self.last = None;
                    *status = "Converting...".into();
                }
            }
        });
    }

    fn result_panel(&mut self, ui: &mut egui::Ui, status: &mut String) {
        let Some(last) = &self.last else { return };
        modeler::panel(ui, "Manifest", |ui| match last {
            Err(e) => {
                ui.label(RichText::new(e).color(DANGER));
            }
            Ok(c) => {
                let m = &c.manifest;
                ui.label(RichText::new(format!("Build {}: {} paks, {}. Checked with the engine's own rules.", m.build, m.files.len(), human(m.total_bytes()))).color(OK));
                for name in &c.skipped {
                    ui.label(RichText::new(format!("Left out {name}: its name would need escaping in a URL.")).color(DANGER));
                }
                egui::ScrollArea::vertical().id_salt("manifest-files").max_height(260.0).show(ui, |ui| {
                    egui::Grid::new("manifest-grid").striped(true).show(ui, |ui| {
                        for f in &m.files {
                            ui.label(&f.name);
                            ui.label(human(f.size));
                            ui.label(f.version.map(|v| format!("v{v}")).unwrap_or_default());
                            ui.label(RichText::new(f.sha256.as_deref().map(|h| &h[..16]).unwrap_or("not hashed")).monospace().size(12.0));
                            ui.end_row();
                        }
                    });
                });
                if ui.add(egui::Button::new(RichText::new("Save manifest.json...").strong()).fill(ACCENT)).clicked() {
                    let mut dialog = rfd::FileDialog::new().add_filter("Manifest", &["json"]).set_file_name("manifest.json");
                    if let Some(dir) = &self.folder {
                        dialog = dialog.set_directory(dir);
                    }
                    if let Some(path) = dialog.save_file() {
                        *status = match std::fs::write(&path, m.to_json() + "\n") {
                            Ok(()) => format!("Saved {}. Serve it beside the paks; see docs/site-and-deploy.md.", path.display()),
                            Err(e) => format!("Could not save: {e}"),
                        };
                    }
                }
            }
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A file that ends in a pak footer of `version` (the body is filler: the converter reads only the footer).
    fn fake_pak(dir: &Path, name: &str, body: usize, version: u32) {
        let mut data = vec![7u8; body];
        let mut foot = vec![0u8; 44];
        foot[..4].copy_from_slice(&0x5A6F12E1u32.to_le_bytes());
        foot[4..8].copy_from_slice(&version.to_le_bytes());
        data.extend_from_slice(&foot);
        std::fs::write(dir.join(name), data).unwrap();
    }

    #[test]
    fn a_folder_of_paks_becomes_a_valid_manifest() {
        let dir = std::env::temp_dir().join(format!("retrora-convert-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        fake_pak(&dir, "pakchunk1-WindowsClient.pak", 1000, 4);
        fake_pak(&dir, "pakchunk0-WindowsClient.pak", 500, 4);
        fake_pak(&dir, "bad name.pak", 10, 4);
        std::fs::write(dir.join("notes.txt"), b"not a pak").unwrap();
        let (done, stop) = (AtomicU64::new(0), AtomicBool::new(false));
        let c = convert(&dir, "1.8.1", true, &done, &stop).unwrap();
        let names: Vec<&str> = c.manifest.files.iter().map(|f| f.name.as_str()).collect();
        assert_eq!(names, ["pakchunk0-WindowsClient.pak", "pakchunk1-WindowsClient.pak"], "in name order, paks only");
        assert_eq!(c.skipped, ["bad name.pak"]);
        assert_eq!(c.manifest.files[0].size, 544);
        assert_eq!(c.manifest.files[0].version, Some(4));
        assert_eq!(done.load(Ordering::Relaxed), 544 + 1044, "every byte hashed");
        // The hash is the file's own.
        let data = std::fs::read(dir.join("pakchunk0-WindowsClient.pak")).unwrap();
        let expect: String = Sha256::digest(&data).iter().map(|b| format!("{b:02x}")).collect();
        assert_eq!(c.manifest.files[0].sha256.as_deref(), Some(expect.as_str()));
        // It reads back as the engine reads it.
        let back = Manifest::parse(&c.manifest.to_json()).unwrap();
        assert_eq!(back, c.manifest);
        // Without hashing, no hashes; a bad build name and a non-pak are refused.
        assert!(convert(&dir, "1.8.1", false, &done, &stop).unwrap().manifest.files.iter().all(|f| f.sha256.is_none()));
        assert!(convert(&dir, "1.8 beta", false, &done, &stop).is_err());
        std::fs::write(dir.join("broken.pak"), b"no footer here").unwrap();
        assert!(convert(&dir, "1.8.1", false, &done, &stop).unwrap_err().contains("no pak footer"));
        // A stop asked for while hashing ends the run.
        std::fs::remove_file(dir.join("broken.pak")).unwrap();
        stop.store(true, Ordering::Relaxed);
        assert_eq!(convert(&dir, "1.8.1", true, &done, &stop).unwrap_err(), "Stopped.");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    #[ignore]
    fn the_real_build_converts_without_hashing() {
        let Some(folder) = paks::find_181() else { return };
        let (done, stop) = (AtomicU64::new(0), AtomicBool::new(false));
        let c = convert(&folder, "1.8.1", false, &done, &stop).unwrap();
        println!("{} paks, {}", c.manifest.files.len(), human(c.manifest.total_bytes()));
        // This PC's 1.8.1 is 5 paks and 17.1 GB; any real build is at least one pak and gigabytes.
        assert!(!c.manifest.files.is_empty() && c.manifest.total_bytes() > 1 << 30);
        assert!(c.manifest.files.iter().all(|f| f.version.is_some()));
    }
}
