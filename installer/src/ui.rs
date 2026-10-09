use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use eframe::egui::{self, Align2, Color32, CornerRadius, FontId, Margin, Rect, RichText, Sense, Stroke, StrokeKind, vec2};

use crate::generated::{LOGO_RGBA, LOGO_SIZE, PAYLOAD, PAYLOAD_VERSION};
use crate::install::{self, Outcome, RemoveData};
use crate::plan::{self, Folders, Options};
use crate::system;
use crate::theme;

const SIDEBAR_TOP: Color32 = Color32::from_rgb(16, 24, 74);
const SIDEBAR_BOTTOM: Color32 = Color32::from_rgb(44, 14, 80);
const WARN: Color32 = Color32::from_rgb(232, 176, 60);
const MIN_PROGRESS_SECONDS: f32 = 1.6;

#[derive(Clone, Copy, PartialEq)]
pub enum Mode {
    Install,
    Uninstall,
}

#[derive(Clone, PartialEq)]
enum Page {
    Welcome,
    Options,
    Running(Vec<u32>),
    Working,
    Finished,
    Failed(String),
    Confirm,
    Removed,
}

#[derive(Default)]
struct Shared {
    fraction: f32,
    message: String,
    outcome: Option<Result<Outcome, String>>,
}

pub struct SetupApp {
    mode: Mode,
    page: Page,
    folders: Folders,
    options: Options,
    dir_text: String,
    registered: Option<PathBuf>,
    remove: RemoveData,
    shared: Arc<Mutex<Shared>>,
    started: Instant,
    outcome: Outcome,
    logo: Option<egui::TextureHandle>,
}

impl SetupApp {
    pub fn new(mode: Mode, options: Options, folders: Folders, registered: Option<PathBuf>) -> Self {
        SetupApp {
            mode,
            page: if mode == Mode::Install { Page::Welcome } else { Page::Confirm },
            dir_text: options.dir.display().to_string(),
            folders,
            options,
            registered,
            remove: RemoveData::default(),
            shared: Arc::new(Mutex::new(Shared::default())),
            started: Instant::now(),
            outcome: Outcome::default(),
            logo: None,
        }
    }

    fn logo(&mut self, ctx: &egui::Context) -> egui::TextureId {
        self.logo
            .get_or_insert_with(|| {
                let image = egui::ColorImage::from_rgba_unmultiplied(LOGO_SIZE, LOGO_RGBA);
                ctx.load_texture("retrora-logo", image, egui::TextureOptions::LINEAR)
            })
            .id()
    }

    fn dir_problem(&self) -> Option<String> {
        if PAYLOAD.is_empty() {
            return Some("This copy of Retrora Setup was built without the Retrora files.".into());
        }
        plan::check_install_dir(&self.options.dir, &self.folders).err()
    }

    fn upgrading(&self) -> bool {
        self.registered.as_ref().is_some_and(|p| plan::same_path(p, &self.options.dir))
    }

    fn step(&self) -> usize {
        match (self.mode, &self.page) {
            (Mode::Install, Page::Welcome) => 0,
            (Mode::Install, Page::Options | Page::Running(_)) => 1,
            (Mode::Install, Page::Working | Page::Failed(_)) => 2,
            (Mode::Install, _) => 3,
            (Mode::Uninstall, Page::Confirm | Page::Running(_)) => 0,
            (Mode::Uninstall, Page::Working | Page::Failed(_)) => 1,
            (Mode::Uninstall, _) => 2,
        }
    }

    fn steps(&self) -> &'static [&'static str] {
        match self.mode {
            Mode::Install => &["Welcome", "Options", "Installing", "Finished"],
            Mode::Uninstall => &["Confirm", "Removing", "Done"],
        }
    }

    fn proceed(&mut self, ctx: &egui::Context) {
        let running = system::processes_in(&self.options.dir);
        if running.is_empty() {
            self.start(ctx, Vec::new());
        } else {
            self.page = Page::Running(running);
        }
    }

    fn start(&mut self, ctx: &egui::Context, close_first: Vec<u32>) {
        if let Ok(mut shared) = self.shared.lock() {
            *shared = Shared { fraction: 0.0, message: "Starting".into(), outcome: None };
        }
        let shared = Arc::clone(&self.shared);
        let ctx = ctx.clone();
        let mode = self.mode;
        let options = self.options.clone();
        let folders = self.folders.clone();
        let remove = self.remove;
        std::thread::spawn(move || {
            let mut report = |fraction: f32, message: String| {
                if let Ok(mut s) = shared.lock() {
                    s.fraction = fraction;
                    s.message = message;
                }
                ctx.request_repaint();
            };
            let result = (|| {
                if !close_first.is_empty() {
                    report(0.0, "Closing Retrora".into());
                    if !system::close_processes(&close_first, Duration::from_secs(5)).is_empty() {
                        return Err("Retrora is still running. Close it from the notification area and try again.".to_string());
                    }
                }
                match mode {
                    Mode::Install => install::install(&options, &folders, PAYLOAD, PAYLOAD_VERSION, &mut report),
                    Mode::Uninstall => install::uninstall(&options.dir, &folders, remove, &mut report),
                }
            })();
            if let Ok(mut s) = shared.lock() {
                s.outcome = Some(result);
            }
            ctx.request_repaint();
        });
        self.started = Instant::now();
        self.page = Page::Working;
    }

    fn elapsed_share(&self) -> f32 {
        (self.started.elapsed().as_secs_f32() / MIN_PROGRESS_SECONDS).min(1.0)
    }

    fn poll(&mut self) {
        if self.page != Page::Working || self.elapsed_share() < 1.0 {
            return;
        }
        let outcome = self.shared.lock().ok().and_then(|mut s| s.outcome.take());
        match outcome {
            Some(Ok(outcome)) => {
                self.outcome = outcome;
                self.page = if self.mode == Mode::Install { Page::Finished } else { Page::Removed };
            }
            Some(Err(problem)) => self.page = Page::Failed(problem),
            None => {}
        }
    }

    fn title_bar(&mut self, root: &mut egui::Ui, busy: bool) {
        let logo = self.logo(root.ctx());
        egui::Panel::top("title")
            .exact_size(40.0)
            .frame(egui::Frame::new().fill(theme::SURFACE))
            .show(root, |ui| {
                let rect = ui.max_rect();
                let drag = ui.interact(rect, ui.id().with("drag"), Sense::click_and_drag());
                if drag.drag_started_by(egui::PointerButton::Primary) {
                    ui.ctx().send_viewport_cmd(egui::ViewportCommand::StartDrag);
                }
                let painter = ui.painter();
                let mark = Rect::from_center_size(egui::pos2(rect.left() + 24.0, rect.center().y), vec2(22.0, 22.0));
                painter.image(logo, mark, Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(1.0, 1.0)), Color32::WHITE);
                let title = if self.mode == Mode::Install { "Retrora Setup" } else { "Uninstall Retrora" };
                painter.text(egui::pos2(rect.left() + 44.0, rect.center().y), Align2::LEFT_CENTER, title, FontId::proportional(13.5), theme::TEXT);

                let close_rect = Rect::from_min_max(egui::pos2(rect.right() - 46.0, rect.top()), rect.right_bottom());
                let close = ui.interact(close_rect, ui.id().with("close"), Sense::click());
                close.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, !busy, "Close"));
                if close.hovered() && !busy {
                    ui.painter().rect_filled(close_rect, 0.0, theme::DANGER);
                }
                let colour = if busy { theme::TEXT_FAINT } else { theme::TEXT };
                let c = close_rect.center();
                let s = 5.0;
                ui.painter().line_segment([c + vec2(-s, -s), c + vec2(s, s)], Stroke::new(1.4, colour));
                ui.painter().line_segment([c + vec2(-s, s), c + vec2(s, -s)], Stroke::new(1.4, colour));
                ui.painter().hline(rect.x_range(), rect.bottom() - 0.5, Stroke::new(1.0, theme::OUTLINE));
                if close.clicked() && !busy {
                    ui.ctx().send_viewport_cmd(egui::ViewportCommand::Close);
                }
            });
    }

    fn sidebar(&mut self, root: &mut egui::Ui) {
        let logo = self.logo(root.ctx());
        let steps = self.steps();
        let current = self.step();
        let finished = matches!(self.page, Page::Finished | Page::Removed);
        egui::Panel::left("brand")
            .exact_size(236.0)
            .resizable(false)
            .frame(egui::Frame::new().fill(theme::BACKDROP))
            .show(root, |ui| {
                let rect = ui.max_rect();
                ui.painter().add(gradient(rect, SIDEBAR_TOP, SIDEBAR_TOP, SIDEBAR_BOTTOM, SIDEBAR_BOTTOM));
                ui.painter().vline(rect.right() - 0.5, rect.y_range(), Stroke::new(1.0, theme::OUTLINE));

                ui.add_space(36.0);
                ui.vertical_centered(|ui| {
                    let (mark, _) = ui.allocate_exact_size(vec2(112.0, 112.0), Sense::hover());
                    ui.painter().circle_filled(mark.center(), 74.0, theme::ROYAL_PURPLE.gamma_multiply(0.18));
                    ui.painter().image(logo, mark, Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(1.0, 1.0)), Color32::WHITE);
                    ui.add_space(12.0);
                    ui.label(theme::wordmark("RETRORA").size(26.0));
                    ui.label(theme::label("BY NAVURYX"));
                });

                ui.add_space(34.0);
                for (index, name) in steps.iter().enumerate() {
                    let done = index < current || finished;
                    let active = index == current && !finished;
                    ui.horizontal(|ui| {
                        ui.add_space(40.0);
                        let (dot, _) = ui.allocate_exact_size(vec2(18.0, 22.0), Sense::hover());
                        let centre = dot.center();
                        if done {
                            ui.painter().circle_filled(centre, 7.0, theme::ROYAL_PURPLE_BRIGHT);
                        } else if active {
                            ui.painter().circle_filled(centre, 8.0, theme::ROYAL_BLUE_BRIGHT.gamma_multiply(0.25));
                            ui.painter().circle_filled(centre, 5.0, theme::ROYAL_BLUE_BRIGHT);
                        } else {
                            ui.painter().circle_stroke(centre, 6.0, Stroke::new(1.5, theme::TEXT_FAINT));
                        }
                        let text = RichText::new(*name).size(14.0);
                        ui.label(if active { text.strong().color(theme::TEXT) } else if done { text.color(theme::TEXT_DIM) } else { text.color(theme::TEXT_FAINT) });
                    });
                    ui.add_space(4.0);
                }

                ui.with_layout(egui::Layout::bottom_up(egui::Align::Center), |ui| {
                    ui.add_space(16.0);
                    ui.label(theme::label(format!("VERSION {PAYLOAD_VERSION}")));
                });
            });
    }

    fn footer(&mut self, root: &mut egui::Ui) {
        let ctx = root.ctx().clone();
        egui::Panel::bottom("actions")
            .exact_size(64.0)
            .frame(egui::Frame::new().fill(theme::BACKDROP).inner_margin(Margin::symmetric(32, 14)))
            .show(root, |ui| {
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| match self.page.clone() {
                    Page::Welcome => {
                        if ui.add(theme::primary("Next")).clicked() {
                            self.page = Page::Options;
                        }
                        if ui.add(theme::secondary("Cancel")).clicked() {
                            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
                        }
                    }
                    Page::Options => {
                        let label = if self.upgrading() { "Update" } else { "Install" };
                        if theme::add_enabled_primary(label, self.dir_problem().is_none(), ui).clicked() && self.dir_problem().is_none() {
                            self.proceed(&ctx);
                        }
                        if ui.add(theme::secondary("Back")).clicked() {
                            self.page = Page::Welcome;
                        }
                    }
                    Page::Running(pids) => {
                        if ui.add(theme::primary("Close Retrora")).clicked() {
                            self.start(&ctx, pids);
                        }
                        if ui.add(theme::secondary("Try again")).clicked() {
                            self.proceed(&ctx);
                        }
                        if ui.add(theme::secondary("Back")).clicked() {
                            self.page = if self.mode == Mode::Install { Page::Options } else { Page::Confirm };
                        }
                    }
                    Page::Working => {}
                    Page::Finished => {
                        if !self.outcome.launched && ui.add(theme::primary("Launch Retrora")).clicked() {
                            match system::launch(&self.options.dir.join(plan::LAUNCHER_EXE), &self.options.dir) {
                                Ok(()) => ctx.send_viewport_cmd(egui::ViewportCommand::Close),
                                Err(problem) => self.outcome.notes.push(problem),
                            }
                        }
                        let close = if self.outcome.launched { theme::primary("Close") } else { theme::secondary("Close") };
                        if ui.add(close).clicked() {
                            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
                        }
                    }
                    Page::Failed(_) => {
                        if ui.add(theme::primary("Close")).clicked() {
                            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
                        }
                        if ui.add(theme::secondary("Back")).clicked() {
                            self.page = if self.mode == Mode::Install { Page::Options } else { Page::Confirm };
                        }
                    }
                    Page::Confirm => {
                        if ui.add(theme::danger("Uninstall")).clicked() {
                            self.proceed(&ctx);
                        }
                        if ui.add(theme::secondary("Cancel")).clicked() {
                            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
                        }
                    }
                    Page::Removed => {
                        if ui.add(theme::primary("Close")).clicked() {
                            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
                        }
                    }
                });
            });
    }

    fn content(&mut self, ui: &mut egui::Ui) {
        match self.page.clone() {
            Page::Welcome => self.welcome(ui),
            Page::Options => self.options_page(ui),
            Page::Running(pids) => self.running(ui, pids.len()),
            Page::Working => self.working(ui),
            Page::Finished => self.finished(ui),
            Page::Failed(problem) => {
                heading(ui, "SOMETHING WENT WRONG", "Setup could not finish");
                theme::callout(ui, theme::DANGER, &problem);
            }
            Page::Confirm => self.confirm(ui),
            Page::Removed => {
                heading(ui, "UNINSTALL", "Retrora has been removed");
                ui.label(theme::muted("The launcher, its shortcuts and its Installed apps entry are gone. Thanks for playing."));
                notes(ui, &self.outcome.notes);
            }
        }
    }

    fn welcome(&mut self, ui: &mut egui::Ui) {
        heading(ui, "SETUP", "Install Retrora");
        ui.label(theme::muted(
            "Retrora is the launcher for classic game builds. It keeps your builds in one place, signs you in and connects them to Retrora's online servers.",
        ));
        ui.add_space(12.0);
        theme::callout(
            ui,
            theme::ROYAL_PURPLE_BRIGHT,
            "Setup installs Retrora for your Windows account only, so it does not need administrator rights. It takes less than a minute.",
        );
        if let Some(existing) = &self.registered {
            ui.add_space(6.0);
            theme::callout(
                ui,
                theme::OK,
                &format!("Retrora is already installed in {}. Continuing updates it and keeps your settings and game builds.", existing.display()),
            );
        }
        ui.add_space(14.0);
        ui.horizontal(|ui| {
            fact(ui, "VERSION", PAYLOAD_VERSION);
            ui.add_space(28.0);
            fact(ui, "SIZE", &megabytes(install::payload_size(PAYLOAD)));
            ui.add_space(28.0);
            fact(ui, "PUBLISHER", plan::PUBLISHER);
        });
    }

    fn options_page(&mut self, ui: &mut egui::Ui) {
        heading(ui, "OPTIONS", "Choose where to install");
        ui.label(theme::muted("Pick a folder and the shortcuts you want. The default needs no administrator rights."));
        ui.add_space(14.0);
        ui.label(theme::label("INSTALL FOLDER"));
        ui.horizontal(|ui| {
            let width = ui.available_width() - 110.0;
            ui.add(egui::TextEdit::singleline(&mut self.dir_text).desired_width(width).margin(vec2(8.0, 6.0)));
            if ui.add(theme::secondary("Browse")).clicked() {
                let mut dialog = rfd::FileDialog::new().set_title("Choose where to install Retrora");
                if let Some(start) = self.options.dir.ancestors().find(|p| p.is_dir()) {
                    dialog = dialog.set_directory(start);
                }
                if let Some(picked) = dialog.pick_folder() {
                    self.dir_text = plan::folder_from_pick(&picked).display().to_string();
                }
            }
        });
        self.options.dir = PathBuf::from(self.dir_text.as_str());
        match self.dir_problem() {
            Some(problem) => {
                ui.label(RichText::new(problem).color(theme::DANGER).size(12.0));
            }
            None if self.upgrading() => {
                ui.label(RichText::new("Retrora is installed here. Installing again updates it.").color(theme::OK).size(12.0));
            }
            None => {
                ui.label(theme::label(format!("Needs about {} of free space.", megabytes(install::payload_size(PAYLOAD) * 2))));
            }
        }
        ui.add_space(14.0);
        ui.label(theme::label("SHORTCUTS"));
        ui.checkbox(&mut self.options.desktop_shortcut, "Create a desktop shortcut");
        ui.checkbox(&mut self.options.start_menu_shortcut, "Add Retrora to the Start menu");
        ui.add_space(4.0);
        ui.label(theme::label("WHEN SETUP IS DONE"));
        ui.checkbox(&mut self.options.launch_when_done, "Launch Retrora when finished");
    }

    fn running(&mut self, ui: &mut egui::Ui, count: usize) {
        heading(ui, "ONE MORE THING", "Retrora is open");
        let what = if self.mode == Mode::Install { "replaced" } else { "removed" };
        ui.label(theme::muted(format!(
            "Retrora is running from this folder ({count} process{}), so its files cannot be {what} yet.",
            if count == 1 { "" } else { "es" }
        )));
        ui.add_space(12.0);
        theme::callout(
            ui,
            WARN,
            "Close Retrora yourself and press Try again, or press Close Retrora and setup will close it for you. Any game it started keeps running.",
        );
    }

    fn working(&mut self, ui: &mut egui::Ui) {
        let (fraction, message) = self.shared.lock().map(|s| (s.fraction, s.message.clone())).unwrap_or_default();
        let fraction = fraction.min(self.elapsed_share());
        let (eyebrow, title) = if self.mode == Mode::Install { ("INSTALLING", "Installing Retrora") } else { ("UNINSTALL", "Removing Retrora") };
        heading(ui, eyebrow, title);
        ui.label(theme::muted(message));
        ui.add_space(26.0);
        progress_bar(ui, fraction);
        ui.add_space(6.0);
        ui.label(theme::label(format!("{:.0}%", (fraction * 100.0).clamp(0.0, 100.0))));
        ui.ctx().request_repaint_after(Duration::from_millis(60));
    }

    fn finished(&mut self, ui: &mut egui::Ui) {
        heading(ui, "ALL DONE", "Retrora is ready");
        ui.label(theme::muted(format!("Retrora was installed to {}.", self.options.dir.display())));
        ui.add_space(12.0);
        let mut found = Vec::new();
        if self.options.desktop_shortcut {
            found.push("on your desktop");
        }
        if self.options.start_menu_shortcut {
            found.push("in the Start menu");
        }
        let where_to = if found.is_empty() {
            "No shortcuts were made. You can start Retrora from its folder or from here.".to_string()
        } else {
            format!("You can find Retrora {}.", found.join(" and "))
        };
        theme::callout(ui, theme::OK, &where_to);
        if self.outcome.launched {
            ui.add_space(6.0);
            ui.label(theme::muted("Retrora is starting now."));
        }
        notes(ui, &self.outcome.notes);
    }

    fn confirm(&mut self, ui: &mut egui::Ui) {
        heading(ui, "UNINSTALL", "Uninstall Retrora");
        ui.label(theme::muted(format!(
            "This removes the Retrora launcher from {}, its shortcuts and its entry in Installed apps.",
            self.options.dir.display()
        )));
        ui.add_space(12.0);
        theme::callout(
            ui,
            theme::ROYAL_PURPLE_BRIGHT,
            "Your game builds and your Retrora settings stay on this PC unless you tick a box below.",
        );
        ui.add_space(14.0);
        ui.label(theme::label("ALSO DELETE"));
        let settings = self.folders.settings_dir().map(|p| p.display().to_string()).unwrap_or_default();
        let builds = self.folders.builds_dir().map(|p| p.display().to_string()).unwrap_or_default();
        ui.checkbox(&mut self.remove.settings, "My Retrora settings and sign-in");
        ui.label(theme::label(format!("        {settings}")));
        ui.checkbox(&mut self.remove.builds, "Game builds Retrora downloaded");
        ui.label(theme::label(format!("        {builds}")));
    }
}

impl eframe::App for SetupApp {
    fn ui(&mut self, root: &mut egui::Ui, _frame: &mut eframe::Frame) {
        self.poll();
        let busy = self.page == Page::Working;
        if busy && root.ctx().input(|i| i.viewport().close_requested()) {
            root.ctx().send_viewport_cmd(egui::ViewportCommand::CancelClose);
        }
        let whole = root.max_rect();
        self.title_bar(root, busy);
        self.sidebar(root);
        self.footer(root);
        egui::CentralPanel::default()
            .frame(egui::Frame::new().fill(theme::BACKDROP).inner_margin(Margin { left: 34, right: 34, top: 30, bottom: 8 }))
            .show(root, |ui| self.content(ui));
        root.ctx()
            .layer_painter(egui::LayerId::new(egui::Order::Foreground, egui::Id::new("window-border")))
            .rect_stroke(whole, 0.0, Stroke::new(1.0, theme::OUTLINE), StrokeKind::Inside);
    }
}

fn heading(ui: &mut egui::Ui, eyebrow: &str, title: &str) {
    ui.label(RichText::new(eyebrow).size(11.0).strong().color(theme::ROYAL_PURPLE_BRIGHT));
    ui.label(RichText::new(title).size(28.0).strong().color(theme::TEXT));
    ui.add_space(4.0);
}

fn fact(ui: &mut egui::Ui, caption: &str, value: &str) {
    ui.vertical(|ui| {
        ui.spacing_mut().item_spacing.y = 2.0;
        ui.label(theme::label(caption));
        ui.label(theme::stat_value(value));
    });
}

fn notes(ui: &mut egui::Ui, notes: &[String]) {
    for note in notes {
        ui.add_space(6.0);
        theme::callout(ui, WARN, note);
    }
}

fn megabytes(bytes: u64) -> String {
    format!("{:.1} MB", bytes as f64 / (1024.0 * 1024.0))
}

fn gradient(rect: Rect, left_top: Color32, right_top: Color32, left_bottom: Color32, right_bottom: Color32) -> egui::Shape {
    let mut mesh = egui::Mesh::default();
    mesh.colored_vertex(rect.left_top(), left_top);
    mesh.colored_vertex(rect.right_top(), right_top);
    mesh.colored_vertex(rect.right_bottom(), right_bottom);
    mesh.colored_vertex(rect.left_bottom(), left_bottom);
    mesh.add_triangle(0, 1, 2);
    mesh.add_triangle(0, 2, 3);
    egui::Shape::mesh(mesh)
}

fn blend(a: Color32, b: Color32, t: f32) -> Color32 {
    let mix = |x: u8, y: u8| (x as f32 + (y as f32 - x as f32) * t.clamp(0.0, 1.0)) as u8;
    Color32::from_rgb(mix(a.r(), b.r()), mix(a.g(), b.g()), mix(a.b(), b.b()))
}

fn progress_bar(ui: &mut egui::Ui, fraction: f32) {
    let fraction = fraction.clamp(0.0, 1.0);
    let height = 14.0;
    let radius = height / 2.0;
    let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), height), Sense::hover());
    let painter = ui.painter();
    painter.rect_filled(rect, CornerRadius::same(7), theme::SURFACE_HIGH);
    let width = rect.width() * fraction;
    if width >= height {
        let fill = Rect::from_min_size(rect.min, vec2(width, height));
        let end = blend(theme::ROYAL_BLUE_BRIGHT, theme::ROYAL_PURPLE_BRIGHT, fraction);
        painter.circle_filled(egui::pos2(fill.left() + radius, fill.center().y), radius, theme::ROYAL_BLUE_BRIGHT);
        painter.circle_filled(egui::pos2(fill.right() - radius, fill.center().y), radius, end);
        let middle = Rect::from_min_max(egui::pos2(fill.left() + radius, fill.top()), egui::pos2(fill.right() - radius, fill.bottom()));
        if middle.width() > 0.0 {
            painter.add(gradient(middle, theme::ROYAL_BLUE_BRIGHT, end, theme::ROYAL_BLUE_BRIGHT, end));
        }
    }
    painter.rect_stroke(rect, CornerRadius::same(7), Stroke::new(1.0, theme::OUTLINE), StrokeKind::Inside);
}

pub fn run(app: SetupApp) -> eframe::Result {
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_title(if app.mode == Mode::Install { "Retrora Setup" } else { "Uninstall Retrora" })
            .with_inner_size([820.0, 520.0])
            .with_resizable(false)
            .with_maximize_button(false)
            .with_decorations(false)
            .with_icon(Arc::new(egui::IconData {
                rgba: include_bytes!("../../assets/icon-64.rgba").to_vec(),
                width: 64,
                height: 64,
            })),
        centered: true,
        ..Default::default()
    };
    eframe::run_native(
        "Retrora Setup",
        options,
        Box::new(|cc| {
            theme::apply(&cc.egui_ctx);
            Ok(Box::new(app))
        }),
    )
}
