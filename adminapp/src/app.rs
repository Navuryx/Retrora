use crate::client::AdminClient;
use crate::config::{DEFAULT_API_BASE, AdminConfig, load_config, save_config};
use crate::models::{
    AccountRow, BanRecord, FlagRecord, HealthResponse, MuteRecord, PublicServerStatusResponse,
    RacReasonPreset, ReportRecord, RestrictRecord, ServiceStatusResponse, TrollAction,
    VoiceBanRecord,
};
use eframe::egui::{self, Color32, CornerRadius, Margin, RichText, Stroke, Vec2};
use std::sync::mpsc::{self, Receiver, Sender};

const BG_BASE: Color32 = Color32::from_rgb(10, 13, 20);
const BG_SIDEBAR: Color32 = Color32::from_rgb(14, 19, 30);
const BG_SURFACE: Color32 = Color32::from_rgb(20, 26, 40);
const BG_SURFACE_HI: Color32 = Color32::from_rgb(27, 35, 53);
const BG_INPUT: Color32 = Color32::from_rgb(12, 16, 26);
const LINE: Color32 = Color32::from_rgb(33, 42, 62);
const LINE_SOFT: Color32 = Color32::from_rgb(26, 34, 51);

const ACCENT: Color32 = Color32::from_rgb(82, 125, 255);
const ACCENT_SOFT: Color32 = Color32::from_rgb(27, 41, 74);
const VIOLET: Color32 = Color32::from_rgb(145, 102, 248);

const TEXT: Color32 = Color32::from_rgb(236, 241, 250);
const TEXT_DIM: Color32 = Color32::from_rgb(136, 150, 178);
const TEXT_FAINT: Color32 = Color32::from_rgb(94, 108, 136);

const OK: Color32 = Color32::from_rgb(52, 211, 153);
const OK_BG: Color32 = Color32::from_rgb(16, 44, 38);
const WARN: Color32 = Color32::from_rgb(251, 191, 36);
const WARN_BG: Color32 = Color32::from_rgb(50, 39, 18);
const BAD: Color32 = Color32::from_rgb(248, 113, 113);
const BAD_BG: Color32 = Color32::from_rgb(54, 22, 30);
const INFO: Color32 = Color32::from_rgb(96, 165, 250);
const INFO_BG: Color32 = Color32::from_rgb(20, 38, 66);

const ACCOUNTS_PAGE_SIZE: usize = 50;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Tab {
    Dashboard,
    Accounts,
    Rac,
    Status,
    Settings,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum AccountFilter {
    All,
    Admins,
    Banned,
    Muted,
    VoiceBanned,
    Restricted,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum RacAction {
    AccountBan,
    TextMute,
    VoiceBan,
    PublicRestrict,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum RacListTab {
    Bans,
    Mutes,
    VoiceBans,
    Restricts,
    Reports,
    Flags,
}

enum BgMsg {
    LoginOk { username: String, access: String, refresh: String },
    LoginErr(String),
    SessionOk { username: String },
    SessionDenied(String),
    SessionErr(String),
    AccountsLoaded(Result<Vec<AccountRow>, String>),
    BansLoaded(Result<Vec<BanRecord>, String>),
    MutesLoaded(Result<Vec<MuteRecord>, String>),
    VoiceBansLoaded(Result<Vec<VoiceBanRecord>, String>),
    RestrictsLoaded(Result<Vec<RestrictRecord>, String>),
    ReportsLoaded(Result<Vec<ReportRecord>, String>),
    FlagsLoaded(Result<Vec<FlagRecord>, String>),
    HealthLoaded(Result<HealthResponse, String>),
    ServiceStatusLoaded(Result<ServiceStatusResponse, String>),
    ServerStatusLoaded(Result<PublicServerStatusResponse, String>),
    ActionDone {
        result: Result<String, String>,
        refresh_accounts: bool,
        refresh_rac: bool,
        clear_selected: bool,
    },
}

pub struct AdminApp {
    logo_texture: Option<egui::TextureHandle>,
    rac_texture: Option<egui::TextureHandle>,
    tx: Sender<BgMsg>,
    rx: Receiver<BgMsg>,
    pending_jobs: usize,
    verifying_startup: bool,

    tab: Tab,
    config: AdminConfig,
    password_input: String,
    verified_admin: Option<String>,
    notice: String,
    error: String,

    account_query: String,
    account_filter: AccountFilter,
    account_page: usize,
    accounts: Vec<AccountRow>,
    selected_account: String,
    new_password: String,
    player_message: String,
    troll_action: TrollAction,
    confirm_delete_account: bool,

    rac_target: String,
    rac_search: String,
    rac_action: RacAction,
    rac_preset: RacReasonPreset,
    rac_custom_reason: String,
    rac_duration_input: String,
    rac_list_tab: RacListTab,
    confirm_clear_all_flags: bool,

    bans: Vec<BanRecord>,
    mutes: Vec<MuteRecord>,
    voice_bans: Vec<VoiceBanRecord>,
    restricts: Vec<RestrictRecord>,
    reports: Vec<ReportRecord>,
    flags: Vec<FlagRecord>,

    health: Option<HealthResponse>,
    service_status: Option<ServiceStatusResponse>,
    server_status: Option<PublicServerStatusResponse>,
}

fn load_logo_texture(ctx: &egui::Context) -> egui::TextureHandle {
    let raw = include_bytes!("logo_128.rgba");
    let image = egui::ColorImage::from_rgba_unmultiplied([128, 128], raw);
    ctx.load_texture("retrora_admin_logo", image, egui::TextureOptions::LINEAR)
}

fn load_rac_texture(ctx: &egui::Context) -> egui::TextureHandle {
    let raw = include_bytes!("rac_64.rgba");
    let image = egui::ColorImage::from_rgba_unmultiplied([64, 64], raw);
    ctx.load_texture("retrora_rac_logo", image, egui::TextureOptions::LINEAR)
}

fn format_utc(unix: i64, use_24h: bool) -> String {
    if unix <= 0 {
        return "—".to_string();
    }
    let days = unix.div_euclid(86_400);
    let secs = unix.rem_euclid(86_400);
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = if m <= 2 { y + 1 } else { y };
    let hour = secs / 3600;
    let min = (secs % 3600) / 60;
    if use_24h {
        format!("{y:04}-{m:02}-{d:02} {hour:02}:{min:02}")
    } else {
        let (h12, ampm) = match hour {
            0 => (12, "AM"),
            1..=11 => (hour, "AM"),
            12 => (12, "PM"),
            _ => (hour - 12, "PM"),
        };
        format!("{y:04}-{m:02}-{d:02} {h12}:{min:02} {ampm}")
    }
}

fn matches_needle(needle: &str, fields: &[&str]) -> bool {
    if needle.is_empty() {
        return true;
    }
    fields.iter().any(|f| f.to_lowercase().contains(needle))
}

fn matches_account_filter(row: &AccountRow, filter: AccountFilter) -> bool {
    match filter {
        AccountFilter::All => true,
        AccountFilter::Admins => row.is_admin,
        AccountFilter::Banned => row.banned,
        AccountFilter::Muted => row.muted,
        AccountFilter::VoiceBanned => row.voice_banned,
        AccountFilter::Restricted => row.restricted,
    }
}

fn apply_theme(ctx: &egui::Context) {
    let mut visuals = egui::Visuals::dark();
    visuals.panel_fill = BG_BASE;
    visuals.window_fill = BG_SURFACE;
    visuals.extreme_bg_color = BG_INPUT;
    visuals.faint_bg_color = Color32::from_rgb(16, 21, 33);
    visuals.override_text_color = Some(TEXT);
    visuals.selection.bg_fill = ACCENT;
    visuals.selection.stroke = Stroke::new(1.0, Color32::WHITE);
    visuals.widgets.noninteractive.bg_fill = BG_SURFACE;
    visuals.widgets.noninteractive.bg_stroke = Stroke::new(1.0, LINE_SOFT);
    visuals.widgets.inactive.bg_fill = BG_SURFACE_HI;
    visuals.widgets.inactive.bg_stroke = Stroke::NONE;
    visuals.widgets.inactive.corner_radius = CornerRadius::same(7);
    visuals.widgets.hovered.bg_fill = Color32::from_rgb(36, 46, 70);
    visuals.widgets.hovered.bg_stroke = Stroke::new(1.0, ACCENT.linear_multiply(0.7));
    visuals.widgets.hovered.corner_radius = CornerRadius::same(7);
    visuals.widgets.active.bg_fill = ACCENT_SOFT;
    visuals.widgets.active.bg_stroke = Stroke::new(1.0, ACCENT);
    visuals.widgets.active.corner_radius = CornerRadius::same(7);
    ctx.set_theme(egui::Theme::Dark);
    ctx.set_visuals_of(egui::Theme::Dark, visuals);

    let mut style = (*ctx.style_of(egui::Theme::Dark)).clone();
    style.spacing.item_spacing = Vec2::new(8.0, 7.0);
    style.spacing.button_padding = Vec2::new(12.0, 6.0);
    style.spacing.window_margin = Margin::same(0);
    ctx.set_style_of(egui::Theme::Dark, style);
}

fn surface() -> egui::Frame {
    egui::Frame::new()
        .fill(BG_SURFACE)
        .corner_radius(CornerRadius::same(10))
        .inner_margin(Margin::same(16))
}

fn full_surface(ui: &mut egui::Ui, add_contents: impl FnOnce(&mut egui::Ui)) {
    surface().show(ui, |ui| {
        ui.set_min_width(ui.available_width());
        add_contents(ui);
    });
}

fn pill(ui: &mut egui::Ui, label: &str, fg: Color32, bg: Color32) {
    egui::Frame::new()
        .fill(bg)
        .corner_radius(CornerRadius::same(5))
        .inner_margin(Margin::symmetric(7, 2))
        .show(ui, |ui| {
            ui.label(RichText::new(label).size(10.5).strong().color(fg));
        });
}

fn dot_status(ui: &mut egui::Ui, label: &str, color: Color32) {
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 6.0;
        let (rect, _) = ui.allocate_exact_size(Vec2::new(8.0, 14.0), egui::Sense::hover());
        ui.painter().circle_filled(rect.center(), 3.5, color);
        ui.label(RichText::new(label).size(12.0).color(color));
    });
}

fn metric_tile(ui: &mut egui::Ui, label: &str, value: String, accent: Color32) {
    egui::Frame::new()
        .fill(BG_SURFACE)
        .corner_radius(CornerRadius::same(10))
        .inner_margin(Margin::symmetric(14, 12))
        .show(ui, |ui| {
            ui.set_min_width(ui.available_width());
            ui.horizontal(|ui| {
                let (bar, _) = ui.allocate_exact_size(Vec2::new(3.0, 30.0), egui::Sense::hover());
                ui.painter().rect_filled(bar, CornerRadius::same(2), accent);
                ui.add_space(6.0);
                ui.vertical(|ui| {
                    ui.spacing_mut().item_spacing.y = 1.0;
                    ui.label(RichText::new(label).size(10.5).color(TEXT_DIM));
                    ui.label(RichText::new(value).size(22.0).strong().color(TEXT));
                });
            });
        });
}

fn accent_btn(text: &str, fill: Color32) -> egui::Button<'_> {
    egui::Button::new(RichText::new(text).strong().color(Color32::WHITE))
        .fill(fill)
        .stroke(Stroke::NONE)
        .corner_radius(CornerRadius::same(7))
        .min_size(Vec2::new(0.0, 30.0))
}

fn danger_btn(text: &str) -> egui::Button<'_> {
    egui::Button::new(RichText::new(text).size(12.0).strong().color(BAD))
        .fill(BAD_BG)
        .stroke(Stroke::NONE)
        .corner_radius(CornerRadius::same(6))
}

impl AdminApp {
    pub fn new(ctx: &egui::Context) -> Self {
        apply_theme(ctx);
        let (tx, rx) = mpsc::channel();
        let mut config = load_config();
        config.api_base = DEFAULT_API_BASE.to_string();
        let has_token = !config.access_token.is_empty();
        let mut app = Self {
            logo_texture: Some(load_logo_texture(ctx)),
            rac_texture: Some(load_rac_texture(ctx)),
            tx,
            rx,
            pending_jobs: 0,
            verifying_startup: false,
            tab: Tab::Dashboard,
            config,
            password_input: String::new(),
            verified_admin: None,
            notice: String::new(),
            error: String::new(),
            account_query: String::new(),
            account_filter: AccountFilter::All,
            account_page: 1,
            accounts: Vec::new(),
            selected_account: String::new(),
            new_password: String::new(),
            player_message: String::new(),
            troll_action: TrollAction::Confetti,
            confirm_delete_account: false,
            rac_target: String::new(),
            rac_search: String::new(),
            rac_action: RacAction::AccountBan,
            rac_preset: RacReasonPreset::Hacking,
            rac_custom_reason: String::new(),
            rac_duration_input: String::new(),
            rac_list_tab: RacListTab::Bans,
            confirm_clear_all_flags: false,
            bans: Vec::new(),
            mutes: Vec::new(),
            voice_bans: Vec::new(),
            restricts: Vec::new(),
            reports: Vec::new(),
            flags: Vec::new(),
            health: None,
            service_status: None,
            server_status: None,
        };
        if has_token {
            app.verifying_startup = true;
            app.spawn_verify_session(ctx.clone());
        }
        app
    }

    fn fmt_time(&self, unix: i64) -> String {
        format_utc(unix, self.config.use_24h_time)
    }

    fn show_logo(&self, ui: &mut egui::Ui, size: f32) {
        if let Some(tex) = &self.logo_texture {
            ui.add(egui::Image::new((tex.id(), Vec2::splat(size))));
        }
    }

    fn show_rac_logo(&self, ui: &mut egui::Ui, size: f32) {
        if let Some(tex) = &self.rac_texture {
            ui.add(egui::Image::new((tex.id(), Vec2::splat(size))));
        }
    }

    fn set_ok(&mut self, msg: impl Into<String>) {
        self.error.clear();
        self.notice = msg.into();
    }

    fn set_err(&mut self, msg: impl Into<String>) {
        self.notice.clear();
        self.error = msg.into();
    }

    fn spawn_job<F>(&mut self, ctx: egui::Context, work: F)
    where
        F: FnOnce(Sender<BgMsg>) + Send + 'static,
    {
        self.pending_jobs += 1;
        let tx = self.tx.clone();
        std::thread::spawn(move || {
            work(tx);
            ctx.request_repaint();
        });
    }

    fn drain_bg(&mut self, ctx: &egui::Context) {
        while let Ok(msg) = self.rx.try_recv() {
            self.pending_jobs = self.pending_jobs.saturating_sub(1);
            match msg {
                BgMsg::LoginOk { username, access, refresh } => {
                    self.config.username = username;
                    self.config.access_token = access;
                    self.config.refresh_token = refresh;
                    self.password_input.clear();
                    self.spawn_verify_session(ctx.clone());
                }
                BgMsg::LoginErr(e) => {
                    self.verifying_startup = false;
                    self.set_err(e);
                }
                BgMsg::SessionOk { username } => {
                    self.verifying_startup = false;
                    self.config.username = username.clone();
                    self.verified_admin = Some(username.clone());
                    let _ = save_config(&self.config);
                    self.set_ok(format!("Signed in as {username}."));
                    self.refresh_all(ctx);
                }
                BgMsg::SessionDenied(e) => {
                    self.verifying_startup = false;
                    self.verified_admin = None;
                    self.config.access_token.clear();
                    self.config.refresh_token.clear();
                    let _ = save_config(&self.config);
                    self.set_err(e);
                }
                BgMsg::SessionErr(e) => {
                    self.verifying_startup = false;
                    self.verified_admin = None;
                    if e.to_lowercase().contains("expired") || e.to_lowercase().contains("unauthorized") {
                        self.config.access_token.clear();
                        self.config.refresh_token.clear();
                        let _ = save_config(&self.config);
                        self.set_err("Session expired. Please sign in again.");
                    } else {
                        self.set_err(format!("Online check failed: {e}"));
                    }
                }
                BgMsg::AccountsLoaded(Ok(rows)) => {
                    self.accounts = rows;
                    self.account_page = 1;
                }
                BgMsg::AccountsLoaded(Err(e)) => self.set_err(e),
                BgMsg::BansLoaded(Ok(v)) => self.bans = v,
                BgMsg::MutesLoaded(Ok(v)) => self.mutes = v,
                BgMsg::VoiceBansLoaded(Ok(v)) => self.voice_bans = v,
                BgMsg::RestrictsLoaded(Ok(v)) => self.restricts = v,
                BgMsg::ReportsLoaded(Ok(v)) => self.reports = v,
                BgMsg::FlagsLoaded(Ok(v)) => self.flags = v,
                BgMsg::HealthLoaded(Ok(v)) => self.health = Some(v),
                BgMsg::ServiceStatusLoaded(Ok(v)) => self.service_status = Some(v),
                BgMsg::ServerStatusLoaded(Ok(v)) => self.server_status = Some(v),
                BgMsg::BansLoaded(Err(e))
                | BgMsg::MutesLoaded(Err(e))
                | BgMsg::VoiceBansLoaded(Err(e))
                | BgMsg::RestrictsLoaded(Err(e))
                | BgMsg::ReportsLoaded(Err(e))
                | BgMsg::FlagsLoaded(Err(e))
                | BgMsg::HealthLoaded(Err(e))
                | BgMsg::ServiceStatusLoaded(Err(e))
                | BgMsg::ServerStatusLoaded(Err(e)) => self.set_err(e),
                BgMsg::ActionDone { result, refresh_accounts, refresh_rac, clear_selected } => match result {
                    Ok(ok) => {
                        self.set_ok(ok);
                        if clear_selected {
                            self.selected_account.clear();
                            self.confirm_delete_account = false;
                        }
                        if refresh_accounts {
                            self.spawn_accounts(ctx);
                        }
                        if refresh_rac {
                            self.spawn_rac(ctx);
                        }
                    }
                    Err(e) => self.set_err(e),
                },
            }
        }
    }

    fn spawn_sign_in(&mut self, ctx: egui::Context) {
        let username = self.config.username.trim().to_string();
        let password = self.password_input.clone();
        if username.is_empty() || password.is_empty() {
            self.set_err("Enter your admin username and password.");
            return;
        }
        self.error.clear();
        self.notice.clear();
        self.spawn_job(ctx, move |tx| {
            let res = AdminClient::new(DEFAULT_API_BASE, "").and_then(|c| c.login(&username, &password));
            match res {
                Ok(s) => {
                    let _ = tx.send(BgMsg::LoginOk {
                        username: s.username,
                        access: s.access,
                        refresh: s.refresh,
                    });
                }
                Err(e) => {
                    let _ = tx.send(BgMsg::LoginErr(e));
                }
            }
        });
    }

    fn spawn_verify_session(&mut self, ctx: egui::Context) {
        let token = self.config.access_token.clone();
        self.spawn_job(ctx, move |tx| {
            let res = AdminClient::new(DEFAULT_API_BASE, &token).and_then(|c| c.me());
            match res {
                Ok(me) if me.is_admin => {
                    let _ = tx.send(BgMsg::SessionOk { username: me.username });
                }
                Ok(_) => {
                    let _ = tx.send(BgMsg::SessionDenied(
                        "Access denied: this account does not have admin privileges.".to_string(),
                    ));
                }
                Err(e) => {
                    let _ = tx.send(BgMsg::SessionErr(e));
                }
            }
        });
    }

    // Fully parallel refresh — every endpoint runs on its own thread concurrently!
    fn refresh_all(&mut self, ctx: &egui::Context) {
        self.spawn_accounts(ctx);
        self.spawn_rac(ctx);
        self.spawn_status(ctx);
    }

    fn spawn_accounts(&mut self, ctx: &egui::Context) {
        let token = self.config.access_token.clone();
        let query = self.account_query.clone();
        self.spawn_job(ctx.clone(), move |tx| {
            let res = AdminClient::new(DEFAULT_API_BASE, &token).and_then(|c| c.list_accounts(&query));
            let _ = tx.send(BgMsg::AccountsLoaded(res));
        });
    }

    fn spawn_rac(&mut self, ctx: &egui::Context) {
        let t1 = self.config.access_token.clone();
        let (t2, t3, t4, t5, t6) = (t1.clone(), t1.clone(), t1.clone(), t1.clone(), t1.clone());
        self.spawn_job(ctx.clone(), move |tx| {
            let _ = tx.send(BgMsg::BansLoaded(AdminClient::new(DEFAULT_API_BASE, &t1).and_then(|c| c.list_bans(false))));
        });
        self.spawn_job(ctx.clone(), move |tx| {
            let _ = tx.send(BgMsg::MutesLoaded(AdminClient::new(DEFAULT_API_BASE, &t2).and_then(|c| c.list_mutes())));
        });
        self.spawn_job(ctx.clone(), move |tx| {
            let _ = tx.send(BgMsg::VoiceBansLoaded(AdminClient::new(DEFAULT_API_BASE, &t3).and_then(|c| c.list_voice_bans())));
        });
        self.spawn_job(ctx.clone(), move |tx| {
            let _ = tx.send(BgMsg::RestrictsLoaded(AdminClient::new(DEFAULT_API_BASE, &t4).and_then(|c| c.list_restricts())));
        });
        self.spawn_job(ctx.clone(), move |tx| {
            let _ = tx.send(BgMsg::ReportsLoaded(AdminClient::new(DEFAULT_API_BASE, &t5).and_then(|c| c.list_reports(Some("open")))));
        });
        self.spawn_job(ctx.clone(), move |tx| {
            let _ = tx.send(BgMsg::FlagsLoaded(AdminClient::new(DEFAULT_API_BASE, &t6).and_then(|c| c.list_flags(None))));
        });
    }

    fn spawn_status(&mut self, ctx: &egui::Context) {
        let t1 = self.config.access_token.clone();
        let (t2, t3) = (t1.clone(), t1.clone());
        self.spawn_job(ctx.clone(), move |tx| {
            let _ = tx.send(BgMsg::HealthLoaded(AdminClient::new(DEFAULT_API_BASE, &t1).and_then(|c| c.health())));
        });
        self.spawn_job(ctx.clone(), move |tx| {
            let _ = tx.send(BgMsg::ServiceStatusLoaded(AdminClient::new(DEFAULT_API_BASE, &t2).and_then(|c| c.service_status())));
        });
        self.spawn_job(ctx.clone(), move |tx| {
            let _ = tx.send(BgMsg::ServerStatusLoaded(AdminClient::new(DEFAULT_API_BASE, &t3).and_then(|c| c.public_server_status())));
        });
    }

    fn spawn_action<F>(&mut self, ctx: &egui::Context, refresh_accounts: bool, refresh_rac: bool, clear_selected: bool, work: F)
    where
        F: FnOnce(AdminClient) -> Result<String, String> + Send + 'static,
    {
        let token = self.config.access_token.clone();
        self.spawn_job(ctx.clone(), move |tx| {
            let result = AdminClient::new(DEFAULT_API_BASE, &token).and_then(work);
            let _ = tx.send(BgMsg::ActionDone { result, refresh_accounts, refresh_rac, clear_selected });
        });
    }

    fn sign_out(&mut self) {
        self.config.access_token.clear();
        self.config.refresh_token.clear();
        self.verified_admin = None;
        self.verifying_startup = false;
        self.selected_account.clear();
        self.new_password.clear();
        self.player_message.clear();
        self.confirm_delete_account = false;
        self.rac_search.clear();
        self.confirm_clear_all_flags = false;
        self.accounts.clear();
        self.bans.clear();
        self.mutes.clear();
        self.voice_bans.clear();
        self.restricts.clear();
        self.reports.clear();
        self.flags.clear();
        self.health = None;
        self.service_status = None;
        self.server_status = None;
        let _ = save_config(&self.config);
        self.set_ok("Signed out.");
    }

    fn apply_rac_action(&mut self, ctx: &egui::Context) {
        let target = self.rac_target.trim().to_string();
        if target.is_empty() {
            self.set_err("Enter a target player username.");
            return;
        }
        let duration: Option<i64> = if self.rac_duration_input.trim().is_empty() {
            None
        } else {
            match self.rac_duration_input.trim().parse::<i64>() {
                Ok(n) if n > 0 => Some(n),
                _ => {
                    self.set_err("Duration must be a positive number or blank for permanent.");
                    return;
                }
            }
        };
        let action = self.rac_action;
        let reason = self.rac_preset.build_reason(&self.rac_custom_reason);
        if action == RacAction::AccountBan && reason.is_empty() {
            self.set_err("Enter a reason for the ban.");
            return;
        }
        self.rac_custom_reason.clear();
        self.rac_duration_input.clear();
        self.spawn_action(ctx, true, true, false, move |c| {
            match action {
                RacAction::AccountBan => c.ban(&target, &reason, duration)?,
                RacAction::TextMute => c.mute(&target, duration)?,
                RacAction::VoiceBan => c.voice_ban(&target, duration)?,
                RacAction::PublicRestrict => c.restrict(&target, duration)?,
            }
            Ok(format!("Applied enforcement to {target}."))
        });
    }

    fn ui_banner(&mut self, ui: &mut egui::Ui) {
        if !self.error.is_empty() {
            let msg = self.error.clone();
            egui::Frame::new().fill(BAD_BG).corner_radius(CornerRadius::same(8)).inner_margin(Margin::symmetric(12, 8)).show(ui, |ui| {
                ui.set_min_width(ui.available_width());
                ui.horizontal(|ui| {
                    let msg_w = (ui.available_width() - 74.0).max(80.0);
                    ui.allocate_ui_with_layout(Vec2::new(msg_w, 0.0), egui::Layout::top_down(egui::Align::LEFT), |ui| {
                        ui.add(egui::Label::new(RichText::new(&msg).size(12.0).color(BAD).strong()).wrap());
                    });
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if ui.small_button("Dismiss").clicked() {
                            self.error.clear();
                        }
                    });
                });
            });
            ui.add_space(6.0);
        } else if !self.notice.is_empty() {
            let msg = self.notice.clone();
            egui::Frame::new().fill(OK_BG).corner_radius(CornerRadius::same(8)).inner_margin(Margin::symmetric(12, 8)).show(ui, |ui| {
                ui.set_min_width(ui.available_width());
                ui.horizontal(|ui| {
                    let msg_w = (ui.available_width() - 74.0).max(80.0);
                    ui.allocate_ui_with_layout(Vec2::new(msg_w, 0.0), egui::Layout::top_down(egui::Align::LEFT), |ui| {
                        ui.add(egui::Label::new(RichText::new(&msg).size(12.0).color(OK)).wrap());
                    });
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if ui.small_button("Dismiss").clicked() {
                            self.notice.clear();
                        }
                    });
                });
            });
            ui.add_space(6.0);
        }
    }

    fn ui_sign_in(&mut self, ui: &mut egui::Ui, ctx: &egui::Context) {
        let avail_h = ui.available_height();
        ui.add_space(((avail_h - 420.0) * 0.42).max(24.0));
        ui.vertical_centered(|ui| {
            egui::Frame::new()
                .fill(BG_SURFACE)
                .stroke(Stroke::new(1.0, LINE))
                .corner_radius(CornerRadius::same(14))
                .inner_margin(Margin::same(28))
                .show(ui, |ui| {
                    ui.set_width(340.0);
                    ui.with_layout(egui::Layout::top_down(egui::Align::Center), |ui| {
                        self.show_logo(ui, 72.0);
                        ui.add_space(8.0);
                        ui.label(RichText::new("Retrora Admin").size(22.0).strong().color(TEXT));
                        ui.label(RichText::new("Native operations & RAC console").size(12.0).color(TEXT_DIM));
                    });
                    ui.add_space(16.0);
                    ui.with_layout(egui::Layout::top_down(egui::Align::LEFT), |ui| {
                        self.ui_banner(ui);
                        if self.verifying_startup {
                            ui.vertical_centered(|ui| {
                                ui.spinner();
                                ui.add_space(6.0);
                                ui.label(RichText::new("Verifying saved admin session online…").size(12.0).color(TEXT_DIM));
                            });
                            ui.add_space(12.0);
                            if ui.add_sized([ui.available_width(), 32.0], egui::Button::new("Cancel")).clicked() {
                                self.sign_out();
                            }
                            return;
                        }
                        ui.label(RichText::new("Username").size(11.5).color(TEXT_DIM));
                        let user_resp = ui.add_sized([ui.available_width(), 34.0], egui::TextEdit::singleline(&mut self.config.username).hint_text("Admin username"));
                        ui.add_space(8.0);
                        ui.label(RichText::new("Password").size(11.5).color(TEXT_DIM));
                        let pass_resp = ui.add_sized([ui.available_width(), 34.0], egui::TextEdit::singleline(&mut self.password_input).password(true).hint_text("Password"));
                        ui.add_space(16.0);
                        let busy = self.pending_jobs > 0;
                        let enter = (user_resp.lost_focus() || pass_resp.lost_focus()) && ui.input(|i| i.key_pressed(egui::Key::Enter));
                        let btn_w = ui.available_width();
                        let clicked = ui
                            .allocate_ui_with_layout(Vec2::new(btn_w, 36.0), egui::Layout::centered_and_justified(egui::Direction::LeftToRight), |ui| {
                                ui.add_enabled(
                                    !busy,
                                    egui::Button::new(RichText::new(if busy { "Signing in…" } else { "Sign In" }).strong().color(Color32::WHITE))
                                        .fill(ACCENT)
                                        .stroke(Stroke::NONE)
                                        .corner_radius(CornerRadius::same(7)),
                                )
                                .clicked()
                            })
                            .inner;
                        if (clicked || enter) && !busy {
                            self.spawn_sign_in(ctx.clone());
                        }
                        ui.add_space(14.0);
                        ui.horizontal(|ui| {
                            self.show_rac_logo(ui, 18.0);
                            ui.label(RichText::new("Verified online via api.retrora.org").size(11.0).color(TEXT_FAINT));
                        });
                    });
                });
        });
    }

    fn nav_btn(ui: &mut egui::Ui, label: &str, count: Option<usize>, active: bool) -> bool {
        let fill = if active { ACCENT_SOFT } else { Color32::TRANSPARENT };
        let fg = if active { TEXT } else { TEXT_DIM };
        egui::Frame::new()
            .fill(fill)
            .corner_radius(CornerRadius::same(7))
            .inner_margin(Margin::symmetric(10, 8))
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.horizontal(|ui| {
                    ui.label(RichText::new(label).size(13.0).strong().color(fg));
                    if let Some(n) = count {
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            ui.label(RichText::new(n.to_string()).size(11.0).strong().color(if active { ACCENT } else { TEXT_FAINT }));
                        });
                    }
                });
            })
            .response
            .interact(egui::Sense::click())
            .clicked()
    }

    fn ui_sidebar(&mut self, ui: &mut egui::Ui, _ctx: &egui::Context, admin_name: &str) {
        ui.horizontal(|ui| {
            self.show_logo(ui, 34.0);
            ui.add_space(2.0);
            ui.vertical(|ui| {
                ui.spacing_mut().item_spacing.y = 0.0;
                ui.label(RichText::new("Retrora").size(15.0).strong().color(TEXT));
                ui.label(RichText::new("ADMIN").size(10.0).strong().color(VIOLET));
            });
        });

        ui.add_space(16.0);
        if Self::nav_btn(ui, "Dashboard", None, self.tab == Tab::Dashboard) {
            self.tab = Tab::Dashboard;
            self.confirm_clear_all_flags = false;
        }
        if Self::nav_btn(ui, "Accounts", Some(self.accounts.len()), self.tab == Tab::Accounts) {
            self.tab = Tab::Accounts;
            self.confirm_clear_all_flags = false;
        }
        let rac_total = self.bans.len() + self.reports.len() + self.flags.len();
        if Self::nav_btn(ui, "RAC Moderation", Some(rac_total), self.tab == Tab::Rac) {
            self.tab = Tab::Rac;
            self.confirm_clear_all_flags = false;
        }
        if Self::nav_btn(ui, "Server Status", None, self.tab == Tab::Status) {
            self.tab = Tab::Status;
            self.confirm_clear_all_flags = false;
        }
        if Self::nav_btn(ui, "Settings", None, self.tab == Tab::Settings) {
            self.tab = Tab::Settings;
            self.confirm_clear_all_flags = false;
        }

        ui.add_space(16.0);
        egui::Frame::new().fill(BG_SURFACE).corner_radius(CornerRadius::same(9)).inner_margin(Margin::same(10)).show(ui, |ui| {
            ui.horizontal(|ui| {
                self.show_rac_logo(ui, 26.0);
                ui.vertical(|ui| {
                    ui.spacing_mut().item_spacing.y = 1.0;
                    ui.label(RichText::new("RAC Shield").size(11.5).strong().color(TEXT));
                    if self.flags.is_empty() {
                        dot_status(ui, "Clear", OK);
                    } else {
                        dot_status(ui, &format!("{} flagged", self.flags.len()), WARN);
                    }
                });
            });
        });

        ui.with_layout(egui::Layout::bottom_up(egui::Align::LEFT), |ui| {
            ui.add_space(2.0);
            if ui.add_sized([ui.available_width(), 30.0], egui::Button::new("Sign Out")).clicked() {
                self.sign_out();
            }
            if self.pending_jobs > 0 {
                ui.horizontal(|ui| {
                    ui.spinner();
                    ui.label(RichText::new("Syncing…").size(11.5).color(TEXT_DIM));
                });
            }
            ui.add_space(6.0);
            egui::Frame::new().fill(BG_SURFACE).corner_radius(CornerRadius::same(8)).inner_margin(Margin::symmetric(10, 8)).show(ui, |ui| {
                let w = ui.available_width();
                ui.allocate_ui_with_layout(Vec2::new(w, 36.0), egui::Layout::top_down(egui::Align::LEFT), |ui| {
                    ui.spacing_mut().item_spacing.y = 2.0;
                    ui.label(RichText::new("SIGNED IN").size(9.5).color(TEXT_FAINT));
                    ui.horizontal(|ui| {
                        ui.strong(admin_name);
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            pill(ui, "ADMIN", OK, OK_BG);
                        });
                    });
                });
            });
            ui.add_space(4.0);
        });
    }

    fn ui_topbar(&mut self, ui: &mut egui::Ui, ctx: &egui::Context, title: &str, subtitle: &str) {
        ui.horizontal(|ui| {
            ui.vertical(|ui| {
                ui.spacing_mut().item_spacing.y = 1.0;
                ui.label(RichText::new(title).size(22.0).strong().color(TEXT));
                ui.label(RichText::new(subtitle).size(12.0).color(TEXT_DIM));
            });
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if ui.add(accent_btn("Refresh", ACCENT)).clicked() {
                    self.refresh_all(ctx);
                }
            });
        });
        ui.add_space(10.0);
    }

    fn ui_dashboard(&mut self, ui: &mut egui::Ui, ctx: &egui::Context) {
        self.ui_topbar(ui, ctx, "Dashboard", "Overview of accounts, RAC moderation, and live service health.");
        let admins = self.accounts.iter().filter(|a| a.is_admin).count();
        ui.columns(5, |cols| {
            metric_tile(&mut cols[0], "ACCOUNTS", self.accounts.len().to_string(), ACCENT);
            metric_tile(&mut cols[1], "ADMINS", admins.to_string(), INFO);
            metric_tile(&mut cols[2], "ACTIVE BANS", self.bans.len().to_string(), BAD);
            metric_tile(&mut cols[3], "OPEN REPORTS", self.reports.len().to_string(), WARN);
            metric_tile(&mut cols[4], "RAC FLAGS", self.flags.len().to_string(), VIOLET);
        });
        ui.add_space(10.0);
        full_surface(ui, |ui| {
            ui.strong("Quick Actions");
            ui.add_space(6.0);
            ui.horizontal_wrapped(|ui| {
                if ui.add(accent_btn("Manage Accounts", ACCENT)).clicked() {
                    self.tab = Tab::Accounts;
                }
                if ui.button("RAC Moderation").clicked() {
                    self.tab = Tab::Rac;
                }
                if ui.button("Server Status").clicked() {
                    self.tab = Tab::Status;
                }
                if ui.button("Settings (12h/24h)").clicked() {
                    self.tab = Tab::Settings;
                }
                if !self.flags.is_empty() && ui.add(danger_btn(&format!("Clear All Flags ({})", self.flags.len()))).clicked() {
                    self.tab = Tab::Rac;
                    self.rac_list_tab = RacListTab::Flags;
                    self.confirm_clear_all_flags = true;
                }
            });
        });
        ui.add_space(10.0);
        full_surface(ui, |ui| {
            ui.strong("About Saved Profiles");
            ui.add_space(4.0);
            ui.label(
                RichText::new("The \"saved\" / \"9 profiles\" count on each account is the number of Fortnite MCP profile rows stored in SQLite: athena (BR locker, skins, emotes), common_core (V-Bucks & receipts), common_public, metadata, outpost0, profile0, theater0, collection_book_people0, and collection_book_schematics0.")
                    .size(12.0)
                    .color(TEXT_DIM),
            );
        });
    }

    fn ui_accounts(&mut self, ui: &mut egui::Ui, ctx: &egui::Context) {
        self.ui_topbar(ui, ctx, "Accounts", "Player accounts, signup platform, saved MCP profiles, messaging, trolls, and deletion.");
        let admins = self.accounts.iter().filter(|a| a.is_admin).count();
        let banned = self.accounts.iter().filter(|a| a.banned).count();
        let muted = self.accounts.iter().filter(|a| a.muted || a.voice_banned).count();

        ui.columns(4, |cols| {
            metric_tile(&mut cols[0], "ACCOUNTS", self.accounts.len().to_string(), ACCENT);
            metric_tile(&mut cols[1], "ADMINS", admins.to_string(), INFO);
            metric_tile(&mut cols[2], "BANNED", banned.to_string(), BAD);
            metric_tile(&mut cols[3], "MUTED / VOICE", muted.to_string(), WARN);
        });
        ui.add_space(10.0);

        surface().show(ui, |ui| {
            ui.horizontal(|ui| {
                let resp = ui.add_sized([240.0, 30.0], egui::TextEdit::singleline(&mut self.account_query).hint_text("Search username…"));
                let enter = resp.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
                if ui.button("Search").clicked() || enter {
                    self.account_page = 1;
                    self.spawn_accounts(ctx);
                }
                if !self.account_query.is_empty() && ui.button("Clear").clicked() {
                    self.account_query.clear();
                    self.account_page = 1;
                    self.spawn_accounts(ctx);
                }
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    for (f, label) in [
                        (AccountFilter::Restricted, "Restricted"),
                        (AccountFilter::VoiceBanned, "Voice"),
                        (AccountFilter::Muted, "Muted"),
                        (AccountFilter::Banned, "Banned"),
                        (AccountFilter::Admins, "Admins"),
                        (AccountFilter::All, "All"),
                    ] {
                        if ui.selectable_value(&mut self.account_filter, f, label).changed() {
                            self.account_page = 1;
                        }
                    }
                });
            });
        });

        if !self.selected_account.is_empty() {
            let selected = self.selected_account.clone();
            let row_opt = self.accounts.iter().find(|r| r.username == selected).cloned();
            ui.add_space(8.0);
            surface().show(ui, |ui| {
                ui.horizontal(|ui| {
                    ui.label(RichText::new(&selected).size(16.0).strong().color(TEXT));
                    if let Some(row) = &row_opt {
                        pill(ui, &format!("ID {}", row.id), TEXT_DIM, BG_SURFACE_HI);
                        pill(ui, &row.signup_platform, INFO, INFO_BG);
                        if row.is_admin {
                            pill(ui, "ADMIN", INFO, INFO_BG);
                        }
                        if row.banned {
                            pill(ui, "BANNED", BAD, BAD_BG);
                        }
                        if row.muted {
                            pill(ui, "MUTED", WARN, WARN_BG);
                        }
                        if row.voice_banned {
                            pill(ui, "VOICE", WARN, WARN_BG);
                        }
                        if row.restricted {
                            pill(ui, "RESTRICTED", BAD, BAD_BG);
                        }
                    }
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if ui.button("Close").clicked() {
                            self.selected_account.clear();
                            self.new_password.clear();
                            self.player_message.clear();
                            self.confirm_delete_account = false;
                        }
                    });
                });
                if let Some(row) = &row_opt {
                    ui.label(
                        RichText::new(format!("Created {} UTC · {} saved MCP profiles", self.fmt_time(row.created_at), row.profiles))
                            .size(11.5)
                            .color(TEXT_DIM),
                    )
                    .on_hover_text("MCP profile rows: athena (locker), common_core (V-Bucks), common_public, metadata, outpost0, profile0, theater0, collection_book_people0, collection_book_schematics0.");
                }
                ui.add_space(6.0);
                ui.horizontal_wrapped(|ui| {
                    if ui.button("Grant Admin").clicked() {
                        let target = selected.clone();
                        self.spawn_action(ctx, true, false, false, move |c| {
                            c.set_admin(&target, true)?;
                            Ok(format!("Granted admin rights to {target}."))
                        });
                    }
                    if ui.button("Revoke Admin").clicked() {
                        let target = selected.clone();
                        self.spawn_action(ctx, true, false, false, move |c| {
                            c.set_admin(&target, false)?;
                            Ok(format!("Revoked admin rights from {target}."))
                        });
                    }
                    if ui.add(danger_btn("Clear Player Flags")).clicked() {
                        let target = selected.clone();
                        self.spawn_action(ctx, false, true, false, move |c| {
                            let n = c.clear_flags(Some(&target))?;
                            Ok(format!("Cleared {n} flag(s) for {target}."))
                        });
                    }
                    if ui.add(accent_btn("Moderate in RAC", BAD)).clicked() {
                        self.rac_target = selected.clone();
                        self.tab = Tab::Rac;
                    }
                    if self.confirm_delete_account {
                        if ui.button("Cancel Delete").clicked() {
                            self.confirm_delete_account = false;
                        }
                        if ui.add(accent_btn("Confirm Delete Account", BAD)).clicked() {
                            let target = selected.clone();
                            self.confirm_delete_account = false;
                            self.spawn_action(ctx, true, true, true, move |c| {
                                c.delete_account(&target)?;
                                Ok(format!("Deleted account {target}."))
                            });
                        }
                    } else if ui.add(danger_btn("Delete Account")).clicked() {
                        self.confirm_delete_account = true;
                    }
                });
                ui.add_space(6.0);
                ui.horizontal(|ui| {
                    ui.label(RichText::new("Reset password:").size(12.0).color(TEXT_DIM));
                    ui.add_sized([200.0, 28.0], egui::TextEdit::singleline(&mut self.new_password).password(true).hint_text("Min 8 chars"));
                    if ui.button("Save").clicked() {
                        if self.new_password.len() < 8 {
                            self.set_err("Password must be at least 8 characters.");
                        } else {
                            let target = selected.clone();
                            let pw = std::mem::take(&mut self.new_password);
                            self.spawn_action(ctx, false, false, false, move |c| {
                                c.set_password(&target, &pw)?;
                                Ok(format!("Updated password for {target}."))
                            });
                        }
                    }
                });
                ui.add_space(4.0);
                ui.horizontal(|ui| {
                    ui.label(RichText::new("Message player:").size(12.0).color(TEXT_DIM));
                    ui.add_sized([260.0, 28.0], egui::TextEdit::singleline(&mut self.player_message).hint_text("Live toast / message…"));
                    if ui.add(accent_btn("Send Message", ACCENT)).clicked() {
                        let msg = self.player_message.trim().to_string();
                        if msg.is_empty() {
                            self.set_err("Enter a message first.");
                        } else {
                            let target = selected.clone();
                            self.player_message.clear();
                            self.spawn_action(ctx, false, false, false, move |c| {
                                c.message_player(&target, &msg)?;
                                Ok(format!("Sent message to {target}."))
                            });
                        }
                    }
                });
                ui.add_space(4.0);
                ui.horizontal_wrapped(|ui| {
                    ui.label(RichText::new("Troll action:").size(12.0).color(TEXT_DIM));
                    for action in [
                        TrollAction::Confetti,
                        TrollAction::Dance,
                        TrollAction::Boing,
                        TrollAction::Flip,
                        TrollAction::Disco,
                        TrollAction::FakeBan,
                    ] {
                        ui.selectable_value(&mut self.troll_action, action, action.label());
                    }
                    if ui.add(danger_btn("Send Troll")).clicked() {
                        let target = selected.clone();
                        let act = self.troll_action;
                        self.spawn_action(ctx, false, false, false, move |c| {
                            c.troll_player(&target, act.key())?;
                            Ok(format!("Queued troll ({}) for {target}.", act.label()))
                        });
                    }
                });
            });
        }

        ui.add_space(8.0);
        let filtered: Vec<AccountRow> = self.accounts.iter().filter(|r| matches_account_filter(r, self.account_filter)).cloned().collect();
        let total = filtered.len();
        let total_pages = (total.max(1) + ACCOUNTS_PAGE_SIZE - 1) / ACCOUNTS_PAGE_SIZE;
        self.account_page = self.account_page.clamp(1, total_pages);
        let start = (self.account_page - 1) * ACCOUNTS_PAGE_SIZE;
        let page_rows: Vec<AccountRow> = filtered.into_iter().skip(start).take(ACCOUNTS_PAGE_SIZE).collect();
        let end = start + page_rows.len();

        full_surface(ui, |ui| {
            if page_rows.is_empty() {
                let msg = if self.pending_jobs > 0 { "Loading accounts…" } else { "No accounts match this view." };
                ui.label(RichText::new(msg).color(TEXT_DIM));
                return;
            }
            ui.horizontal(|ui| {
                ui.label(RichText::new(format!("Showing {}–{} of {total} accounts", start + 1, end)).size(11.5).color(TEXT_DIM));
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if ui.add_enabled(self.account_page < total_pages, egui::Button::new("Next →")).clicked() {
                        self.account_page += 1;
                    }
                    ui.label(RichText::new(format!("Page {} / {total_pages}", self.account_page)).size(11.5).color(TEXT_DIM));
                    if ui.add_enabled(self.account_page > 1, egui::Button::new("← Prev")).clicked() {
                        self.account_page -= 1;
                    }
                });
            });
            ui.add_space(6.0);
            egui::Grid::new("accounts_grid").num_columns(8).spacing([14.0, 8.0]).striped(true).min_col_width(40.0).show(ui, |ui| {
                for hdr in ["ID", "USERNAME", "ROLE", "PLATFORM", "SAVED", "STATUS", "CREATED (UTC)", ""] {
                    ui.label(RichText::new(hdr).size(10.0).strong().color(TEXT_FAINT));
                }
                ui.end_row();
                for row in page_rows {
                    ui.label(RichText::new(format!("#{}", row.id)).monospace().color(TEXT_DIM)).on_hover_text("SQLite accounts.id");
                    ui.strong(&row.username);
                    if row.is_admin {
                        pill(ui, "ADMIN", INFO, INFO_BG);
                    } else {
                        ui.label(RichText::new("Member").size(12.0).color(TEXT_DIM));
                    }
                    ui.label(RichText::new(&row.signup_platform).size(11.5).color(TEXT_DIM));
                    ui.label(RichText::new(format!("{} profiles", row.profiles)).size(11.5).color(TEXT_DIM))
                        .on_hover_text("Saved MCP rows: athena, common_core, common_public, metadata, outpost0, profile0, theater0, collection_book_people0, collection_book_schematics0.");
                    ui.horizontal(|ui| {
                        if row.banned {
                            dot_status(ui, "Banned", BAD);
                        } else if row.restricted {
                            dot_status(ui, "Restricted", BAD);
                        } else if row.muted || row.voice_banned {
                            dot_status(ui, "Muted", WARN);
                        } else {
                            dot_status(ui, "Clear", OK);
                        }
                    });
                    ui.label(RichText::new(self.fmt_time(row.created_at)).monospace().size(11.0).color(TEXT_DIM));
                    ui.horizontal(|ui| {
                        if ui.small_button("Manage").clicked() {
                            self.selected_account = row.username.clone();
                            self.new_password.clear();
                            self.player_message.clear();
                            self.confirm_delete_account = false;
                        }
                        if ui.small_button("RAC").clicked() {
                            self.rac_target = row.username.clone();
                            self.tab = Tab::Rac;
                        }
                    });
                    ui.end_row();
                }
            });
        });
    }

    fn ui_rac(&mut self, ui: &mut egui::Ui, ctx: &egui::Context) {
        self.ui_topbar(ui, ctx, "RAC Moderation", "Bans, chat mutes, voice bans, reports, and anti-cheat detector flags.");
        ui.columns(5, |cols| {
            metric_tile(&mut cols[0], "BANS", self.bans.len().to_string(), BAD);
            metric_tile(&mut cols[1], "TEXT MUTES", self.mutes.len().to_string(), WARN);
            metric_tile(&mut cols[2], "VOICE BANS", self.voice_bans.len().to_string(), WARN);
            metric_tile(&mut cols[3], "REPORTS", self.reports.len().to_string(), INFO);
            metric_tile(&mut cols[4], "FLAGS", self.flags.len().to_string(), VIOLET);
        });
        ui.add_space(10.0);
        surface().show(ui, |ui| {
            ui.label(RichText::new("Apply Enforcement").size(14.0).strong());
            ui.add_space(4.0);
            egui::Grid::new("rac_form").num_columns(2).spacing([14.0, 8.0]).show(ui, |ui| {
                ui.label(RichText::new("Player").color(TEXT_DIM));
                ui.add_sized([240.0, 28.0], egui::TextEdit::singleline(&mut self.rac_target).hint_text("Username"));
                ui.end_row();
                ui.label(RichText::new("Action").color(TEXT_DIM));
                ui.horizontal_wrapped(|ui| {
                    ui.selectable_value(&mut self.rac_action, RacAction::AccountBan, "Ban");
                    ui.selectable_value(&mut self.rac_action, RacAction::TextMute, "Text Mute");
                    ui.selectable_value(&mut self.rac_action, RacAction::VoiceBan, "Voice Ban");
                    ui.selectable_value(&mut self.rac_action, RacAction::PublicRestrict, "Restrict");
                });
                ui.end_row();
                if self.rac_action == RacAction::AccountBan {
                    ui.label(RichText::new("Preset").color(TEXT_DIM));
                    ui.horizontal_wrapped(|ui| {
                        ui.selectable_value(&mut self.rac_preset, RacReasonPreset::Hacking, "Hacking");
                        ui.selectable_value(&mut self.rac_preset, RacReasonPreset::CrossTeaming, "Cross-Teaming");
                        ui.selectable_value(&mut self.rac_preset, RacReasonPreset::TextChatAbuse, "Text Chat");
                        ui.selectable_value(&mut self.rac_preset, RacReasonPreset::VoiceChatAbuse, "Voice Chat");
                        ui.selectable_value(&mut self.rac_preset, RacReasonPreset::Custom, "Custom");
                    });
                    ui.end_row();
                    ui.label(RichText::new("Reason").color(TEXT_DIM));
                    ui.add_sized([320.0, 28.0], egui::TextEdit::singleline(&mut self.rac_custom_reason).hint_text("Detail (required for Custom)"));
                    ui.end_row();
                }
                let unit = if self.rac_action == RacAction::AccountBan { "Days" } else { "Minutes" };
                ui.label(RichText::new(unit).color(TEXT_DIM));
                ui.horizontal(|ui| {
                    ui.add_sized([150.0, 28.0], egui::TextEdit::singleline(&mut self.rac_duration_input).hint_text("Blank = permanent"));
                    if ui.add(accent_btn("Apply", BAD)).clicked() {
                        self.apply_rac_action(ctx);
                    }
                });
                ui.end_row();
            });
        });

        ui.add_space(8.0);
        surface().show(ui, |ui| {
            ui.horizontal_wrapped(|ui| {
                ui.selectable_value(&mut self.rac_list_tab, RacListTab::Bans, format!("Bans ({})", self.bans.len()));
                ui.selectable_value(&mut self.rac_list_tab, RacListTab::Mutes, format!("Mutes ({})", self.mutes.len()));
                ui.selectable_value(&mut self.rac_list_tab, RacListTab::VoiceBans, format!("Voice ({})", self.voice_bans.len()));
                ui.selectable_value(&mut self.rac_list_tab, RacListTab::Restricts, format!("Restrict ({})", self.restricts.len()));
                ui.selectable_value(&mut self.rac_list_tab, RacListTab::Reports, format!("Reports ({})", self.reports.len()));
                ui.selectable_value(&mut self.rac_list_tab, RacListTab::Flags, format!("Flags ({})", self.flags.len()));
            });
            ui.add_space(4.0);
            ui.horizontal(|ui| {
                ui.add_sized([260.0, 28.0], egui::TextEdit::singleline(&mut self.rac_search).hint_text("Filter player, reason, or kind…"));
                if !self.rac_search.is_empty() && ui.button("Clear").clicked() {
                    self.rac_search.clear();
                }
                if self.rac_list_tab == RacListTab::Flags {
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        let has = !self.flags.is_empty();
                        if self.confirm_clear_all_flags {
                            if ui.button("Cancel").clicked() {
                                self.confirm_clear_all_flags = false;
                            }
                            if ui.add(accent_btn("Confirm Clear All", BAD)).clicked() {
                                self.confirm_clear_all_flags = false;
                                self.spawn_action(ctx, false, true, false, |c| {
                                    let n = c.clear_flags(None)?;
                                    Ok(format!("Cleared {n} flag(s)."))
                                });
                            }
                        } else if ui.add_enabled(has, danger_btn("Clear All Flags")).clicked() {
                            self.confirm_clear_all_flags = true;
                        }
                    });
                }
            });
            ui.add_space(4.0);
            let needle = self.rac_search.trim().to_lowercase();
            match self.rac_list_tab {
                RacListTab::Bans => {
                    let rows: Vec<_> = self.bans.iter().filter(|b| matches_needle(&needle, &[&b.username, &b.reason, &b.banned_by])).cloned().collect();
                    if rows.is_empty() {
                        ui.label(RichText::new("No matching active bans.").color(TEXT_DIM));
                    } else {
                        egui::Grid::new("bans_grid").num_columns(5).spacing([16.0, 8.0]).striped(true).show(ui, |ui| {
                            for h in ["PLAYER", "REASON", "BY", "EXPIRES", ""] {
                                ui.label(RichText::new(h).size(10.0).strong().color(TEXT_FAINT));
                            }
                            ui.end_row();
                            for b in rows {
                                ui.strong(&b.username);
                                ui.label(RichText::new(&b.reason).color(TEXT_DIM));
                                ui.label(RichText::new(&b.banned_by).size(11.5).color(TEXT_DIM));
                                ui.label(RichText::new(b.expires_at.map(|t| self.fmt_time(t)).unwrap_or_else(|| "permanent".into())).monospace().size(11.0).color(TEXT_DIM));
                                if ui.small_button("Lift").clicked() {
                                    let u = b.username.clone();
                                    self.spawn_action(ctx, true, true, false, move |c| {
                                        c.lift_ban(&u)?;
                                        Ok(format!("Lifted ban for {u}."))
                                    });
                                }
                                ui.end_row();
                            }
                        });
                    }
                }
                RacListTab::Mutes => {
                    let rows: Vec<_> = self.mutes.iter().filter(|m| matches_needle(&needle, &[&m.username, &m.muted_by])).cloned().collect();
                    if rows.is_empty() {
                        ui.label(RichText::new("No matching text mutes.").color(TEXT_DIM));
                    } else {
                        egui::Grid::new("mutes_grid").num_columns(4).spacing([16.0, 8.0]).striped(true).show(ui, |ui| {
                            for h in ["PLAYER", "BY", "UNTIL", ""] {
                                ui.label(RichText::new(h).size(10.0).strong().color(TEXT_FAINT));
                            }
                            ui.end_row();
                            for m in rows {
                                ui.strong(&m.username);
                                ui.label(RichText::new(&m.muted_by).color(TEXT_DIM));
                                ui.label(RichText::new(m.until.map(|t| self.fmt_time(t)).unwrap_or_else(|| "permanent".into())).monospace().size(11.0).color(TEXT_DIM));
                                if ui.small_button("Lift").clicked() {
                                    let u = m.username.clone();
                                    self.spawn_action(ctx, true, true, false, move |c| {
                                        c.lift_mute(&u)?;
                                        Ok(format!("Lifted mute for {u}."))
                                    });
                                }
                                ui.end_row();
                            }
                        });
                    }
                }
                RacListTab::VoiceBans => {
                    let rows: Vec<_> = self.voice_bans.iter().filter(|v| matches_needle(&needle, &[&v.username, &v.banned_by])).cloned().collect();
                    if rows.is_empty() {
                        ui.label(RichText::new("No matching voice bans.").color(TEXT_DIM));
                    } else {
                        egui::Grid::new("voice_grid").num_columns(4).spacing([16.0, 8.0]).striped(true).show(ui, |ui| {
                            for h in ["PLAYER", "BY", "UNTIL", ""] {
                                ui.label(RichText::new(h).size(10.0).strong().color(TEXT_FAINT));
                            }
                            ui.end_row();
                            for v in rows {
                                ui.strong(&v.username);
                                ui.label(RichText::new(&v.banned_by).color(TEXT_DIM));
                                ui.label(RichText::new(v.until.map(|t| self.fmt_time(t)).unwrap_or_else(|| "permanent".into())).monospace().size(11.0).color(TEXT_DIM));
                                if ui.small_button("Lift").clicked() {
                                    let u = v.username.clone();
                                    self.spawn_action(ctx, true, true, false, move |c| {
                                        c.lift_voice_ban(&u)?;
                                        Ok(format!("Lifted voice ban for {u}."))
                                    });
                                }
                                ui.end_row();
                            }
                        });
                    }
                }
                RacListTab::Restricts => {
                    let rows: Vec<_> = self.restricts.iter().filter(|r| matches_needle(&needle, &[&r.username, &r.reason])).cloned().collect();
                    if rows.is_empty() {
                        ui.label(RichText::new("No matching restrictions.").color(TEXT_DIM));
                    } else {
                        egui::Grid::new("restrict_grid").num_columns(4).spacing([16.0, 8.0]).striped(true).show(ui, |ui| {
                            for h in ["PLAYER", "REASON", "UNTIL", ""] {
                                ui.label(RichText::new(h).size(10.0).strong().color(TEXT_FAINT));
                            }
                            ui.end_row();
                            for r in rows {
                                ui.strong(&r.username);
                                ui.label(RichText::new(&r.reason).color(TEXT_DIM));
                                ui.label(RichText::new(r.until.map(|t| self.fmt_time(t)).unwrap_or_else(|| "permanent".into())).monospace().size(11.0).color(TEXT_DIM));
                                if ui.small_button("Lift").clicked() {
                                    let u = r.username.clone();
                                    self.spawn_action(ctx, true, true, false, move |c| {
                                        c.lift_restrict(&u)?;
                                        Ok(format!("Lifted restriction for {u}."))
                                    });
                                }
                                ui.end_row();
                            }
                        });
                    }
                }
                RacListTab::Reports => {
                    let rows: Vec<_> = self.reports.iter().filter(|r| matches_needle(&needle, &[&r.target, &r.reporter, &r.reason, &r.detail])).cloned().collect();
                    if rows.is_empty() {
                        ui.label(RichText::new("No matching open reports.").color(TEXT_DIM));
                    } else {
                        egui::Grid::new("reports_grid").num_columns(5).spacing([16.0, 8.0]).striped(true).show(ui, |ui| {
                            for h in ["ID", "TARGET", "DETAILS", "WHEN (UTC)", ""] {
                                ui.label(RichText::new(h).size(10.0).strong().color(TEXT_FAINT));
                            }
                            ui.end_row();
                            for r in rows {
                                ui.label(RichText::new(format!("#{}", r.id)).monospace().color(TEXT_DIM));
                                ui.strong(&r.target);
                                ui.label(RichText::new(format!("by {} · {} ({})", r.reporter, r.reason, r.detail)).color(TEXT_DIM));
                                ui.label(RichText::new(self.fmt_time(r.created_at)).monospace().size(11.0).color(TEXT_DIM));
                                ui.horizontal(|ui| {
                                    if ui.small_button("Actioned").clicked() {
                                        let id = r.id;
                                        self.spawn_action(ctx, false, true, false, move |c| {
                                            c.resolve_report(id, "actioned")?;
                                            Ok(format!("Closed report #{id} as actioned."))
                                        });
                                    }
                                    if ui.small_button("Dismiss").clicked() {
                                        let id = r.id;
                                        self.spawn_action(ctx, false, true, false, move |c| {
                                            c.resolve_report(id, "dismissed")?;
                                            Ok(format!("Dismissed report #{id}."))
                                        });
                                    }
                                });
                                ui.end_row();
                            }
                        });
                    }
                }
                RacListTab::Flags => {
                    let rows: Vec<_> = self.flags.iter().filter(|f| matches_needle(&needle, &[&f.username, &f.kind, &f.detail])).cloned().collect();
                    if rows.is_empty() {
                        ui.label(RichText::new("No matching cheat detector flags.").color(TEXT_DIM));
                    } else {
                        egui::Grid::new("flags_grid").num_columns(5).spacing([16.0, 8.0]).striped(true).show(ui, |ui| {
                            for h in ["PLAYER", "KIND", "DETAIL", "WHEN (UTC)", ""] {
                                ui.label(RichText::new(h).size(10.0).strong().color(TEXT_FAINT));
                            }
                            ui.end_row();
                            for f in rows {
                                ui.strong(&f.username);
                                pill(ui, &f.kind, WARN, WARN_BG);
                                ui.label(RichText::new(&f.detail).color(TEXT_DIM));
                                ui.label(RichText::new(self.fmt_time(f.created_at)).monospace().size(11.0).color(TEXT_DIM));
                                ui.horizontal(|ui| {
                                    if ui.small_button("Clear Player").clicked() {
                                        let u = f.username.clone();
                                        self.spawn_action(ctx, false, true, false, move |c| {
                                            let n = c.clear_flags(Some(&u))?;
                                            Ok(format!("Cleared {n} flag(s) for {u}."))
                                        });
                                    }
                                    if ui.add(danger_btn("Delete")).clicked() {
                                        let id = f.id;
                                        self.spawn_action(ctx, false, true, false, move |c| {
                                            c.clear_flag(id)?;
                                            Ok(format!("Deleted flag #{id}."))
                                        });
                                    }
                                });
                                ui.end_row();
                            }
                        });
                    }
                }
            }
        });
    }

    fn ui_status(&mut self, ui: &mut egui::Ui, ctx: &egui::Context) {
        self.ui_topbar(ui, ctx, "Server Status", "Live API health, maintenance mode, and regional servers.");
        let (health_label, health_color, acct_count) = match &self.health {
            Some(h) if h.ok => ("HEALTHY", OK, h.accounts.to_string()),
            Some(h) => ("DEGRADED", WARN, h.accounts.to_string()),
            None => ("—", TEXT_DIM, "—".to_string()),
        };
        let (maint_label, maint_color) = match &self.service_status {
            Some(s) if s.maintenance => ("ON", WARN),
            Some(_) => ("OFF", OK),
            None => ("—", TEXT_DIM),
        };
        ui.columns(3, |cols| {
            metric_tile(&mut cols[0], "API HEALTH", health_label.to_string(), health_color);
            metric_tile(&mut cols[1], "TOTAL ACCOUNTS", acct_count, ACCENT);
            metric_tile(&mut cols[2], "MAINTENANCE", maint_label.to_string(), maint_color);
        });
        ui.add_space(10.0);
        if let Some(s) = &self.service_status {
            if !s.message.is_empty() || !s.notice.is_empty() {
                surface().show(ui, |ui| {
                    ui.strong("Service Notices");
                    if !s.message.is_empty() {
                        ui.label(format!("Maintenance: {}", s.message));
                    }
                    if !s.notice.is_empty() {
                        ui.label(format!("Notice: {}", s.notice));
                    }
                });
                ui.add_space(8.0);
            }
        }
        surface().show(ui, |ui| {
            ui.strong("Matchmaking Regions");
            ui.add_space(6.0);
            if let Some(p) = &self.server_status {
                if p.regions.is_empty() {
                    ui.label(RichText::new("No regions reported.").color(TEXT_DIM));
                } else {
                    egui::Grid::new("regions_grid").num_columns(3).spacing([24.0, 8.0]).striped(true).show(ui, |ui| {
                        for h in ["REGION", "ID", "STATUS"] {
                            ui.label(RichText::new(h).size(10.0).strong().color(TEXT_FAINT));
                        }
                        ui.end_row();
                        for r in &p.regions {
                            let up = matches!(r.status.to_ascii_lowercase().as_str(), "online" | "ok" | "up");
                            ui.strong(&r.name);
                            ui.label(RichText::new(&r.id).monospace().color(TEXT_DIM));
                            dot_status(ui, &r.status, if up { OK } else { WARN });
                            ui.end_row();
                        }
                    });
                }
            } else {
                ui.label(RichText::new("Waiting for server status…").color(TEXT_DIM));
            }
        });
    }

    fn ui_settings(&mut self, ui: &mut egui::Ui, ctx: &egui::Context) {
        self.ui_topbar(ui, ctx, "Settings", "Display preferences matching the Retrora Admin website.");
        full_surface(ui, |ui| {
            ui.strong("Time Format");
            ui.add_space(4.0);
            ui.label(RichText::new("Choose whether timestamps use 12-hour (AM/PM) or 24-hour clock.").size(12.0).color(TEXT_DIM));
            ui.add_space(8.0);
            let before = self.config.use_24h_time;
            ui.horizontal(|ui| {
                ui.selectable_value(&mut self.config.use_24h_time, false, "12-hour (AM / PM)");
                ui.selectable_value(&mut self.config.use_24h_time, true, "24-hour (00:00 – 23:59)");
            });
            if self.config.use_24h_time != before {
                let _ = save_config(&self.config);
                self.set_ok(format!(
                    "Saved time format: {}.",
                    if self.config.use_24h_time { "24-hour" } else { "12-hour (AM/PM)" }
                ));
            }
            ui.add_space(8.0);
            ui.label(RichText::new(format!("Preview: {} UTC", self.fmt_time(1_700_000_000))).monospace().color(TEXT_DIM));
        });
        ui.add_space(10.0);
        full_surface(ui, |ui| {
            ui.strong("About Saved Profiles");
            ui.add_space(4.0);
            ui.label(
                RichText::new("Each player's \"saved\" count (e.g. \"9 profiles\") is the number of MCP profile documents stored in SQLite: athena (BR locker/skins/emotes), common_core (V-Bucks & receipts), common_public, metadata, outpost0, profile0, theater0, collection_book_people0, and collection_book_schematics0.")
                    .size(12.0)
                    .color(TEXT_DIM),
            );
        });
    }
}

impl eframe::App for AdminApp {
    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        let ctx = ui.ctx().clone();
        self.drain_bg(&ctx);

        let Some(admin_name) = self.verified_admin.clone() else {
            egui::CentralPanel::default()
                .frame(egui::Frame::new().fill(BG_BASE).inner_margin(Margin::same(16)))
                .show(ui, |ui| {
                    self.ui_sign_in(ui, &ctx);
                });
            return;
        };

        egui::Panel::left("admin_sidebar")
            .resizable(false)
            .exact_size(220.0)
            .frame(egui::Frame::new().fill(BG_SIDEBAR).stroke(Stroke::new(1.0, LINE_SOFT)).inner_margin(Margin::same(14)))
            .show(ui, |ui| {
                self.ui_sidebar(ui, &ctx, &admin_name);
            });

        egui::CentralPanel::default()
            .frame(egui::Frame::new().fill(BG_BASE).inner_margin(Margin::same(22)))
            .show(ui, |ui| {
                self.ui_banner(ui);
                egui::ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| match self.tab {
                    Tab::Dashboard => self.ui_dashboard(ui, &ctx),
                    Tab::Accounts => self.ui_accounts(ui, &ctx),
                    Tab::Rac => self.ui_rac(ui, &ctx),
                    Tab::Status => self.ui_status(ui, &ctx),
                    Tab::Settings => self.ui_settings(ui, &ctx),
                });
            });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn account_filter_matches_expected_flags() {
        let row = AccountRow {
            id: 1,
            username: "Tester".to_string(),
            is_admin: true,
            created_at: 0,
            profiles: 2,
            signup_platform: "Windows".to_string(),
            banned: false,
            muted: true,
            voice_banned: false,
            restricted: false,
        };
        assert!(matches_account_filter(&row, AccountFilter::All));
        assert!(matches_account_filter(&row, AccountFilter::Admins));
        assert!(matches_account_filter(&row, AccountFilter::Muted));
        assert!(!matches_account_filter(&row, AccountFilter::Banned));
        assert!(!matches_account_filter(&row, AccountFilter::VoiceBanned));
        assert!(!matches_account_filter(&row, AccountFilter::Restricted));
    }

    #[test]
    fn formats_utc_timestamps_12h_and_24h() {
        assert_eq!(format_utc(0, false), "—");
        assert_eq!(format_utc(1_700_000_000, true), "2023-11-14 22:13");
        assert_eq!(format_utc(1_700_000_000, false), "2023-11-14 10:13 PM");
        assert!(matches_needle("hack", &["Player", "price_tamper", "Hacking test"]));
        assert!(!matches_needle("aimbot", &["Player", "price_tamper"]));
    }
}
