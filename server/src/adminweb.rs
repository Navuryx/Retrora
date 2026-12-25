//! The admin web panel (`retrora-server admin-web`), for the owner and other admins.
//!
//! Plain server-rendered pages over the same database the game services use: a dashboard, the News
//! editor (writes `news.json`, which the game services read), bans, reports and the cheat detector's
//! flags. Sign-in is the real account password; only the owner and admin accounts get in.
//!
//! It listens on 127.0.0.1 by default. To reach it from the internet put a TLS reverse proxy in front
//! (the deployment notes use nginx behind Cloudflare); the panel never serves plain HTTP on a public
//! address by itself unless `RETRORA_ADMIN_BIND` says so.
//!
//! Safety: sessions are random 256-bit tokens in an `HttpOnly; SameSite=Strict` cookie, every
//! state-changing form carries the session's own token (so another site cannot post for an admin),
//! failed sign-ins are slowed per address, and nothing here shows a password hash or token.

use axum::extract::{ConnectInfo, State};
use axum::http::{header, HeaderMap, StatusCode};
use axum::response::{Html, IntoResponse, Redirect, Response};
use axum::routing::{get, post};
use axum::{Form, Router};
use rand::RngCore;
use serde::Deserialize;
use std::collections::HashMap;
use std::net::SocketAddr;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use crate::{db, moderation};

const SESSION_HOURS: u64 = 8;
const COOKIE: &str = "retrora_admin";

struct Session {
    username: String,
    csrf: String,
    made: Instant,
}

#[derive(Clone)]
pub struct Panel {
    db: db::Db,
    data_dir: std::path::PathBuf,
    sessions: Arc<Mutex<HashMap<String, Session>>>,
    failures: Arc<Mutex<HashMap<String, (u32, Instant)>>>,
}

impl Panel {
    pub fn new(db: db::Db, data_dir: std::path::PathBuf) -> Self {
        Self { db, data_dir, sessions: Default::default(), failures: Default::default() }
    }
}

fn token() -> String {
    let mut bytes = [0u8; 32];
    rand::rng().fill_bytes(&mut bytes);
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

fn esc(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for ch in text.chars() {
        match ch {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&#39;"),
            _ => out.push(ch),
        }
    }
    out
}

const STYLE: &str = ":root{--bg:#090c14;--side:#0d121e;--panel:#131a2b;--panel-2:#182136;--row-alt:#151d30;--line:#242f48;--blue:#4f7cff;--blue-hi:#7496ff;--purple:#8b5cf6;--purple-hi:#a78bfa;--text:#eef2fc;--dim:#8a98b4;--faint:#62708d;--ok:#34d399;--ok-bg:rgba(52,211,153,.14);--warn:#fbbf24;--warn-bg:rgba(251,191,36,.14);--bad:#f87171;--bad-bg:rgba(248,113,113,.14);--info:#60a5fa;--info-bg:rgba(96,165,250,.14)}*{box-sizing:border-box}body{margin:0;background:radial-gradient(ellipse at top right,#161d36 0%,var(--bg) 48%);background-attachment:fixed;color:var(--text);font:14px/1.55 \"Segoe UI\",system-ui,-apple-system,sans-serif;-webkit-font-smoothing:antialiased;min-height:100vh}a{color:var(--blue-hi);text-decoration:none}a:hover{text-decoration:underline}.shell{display:flex;min-height:100vh}aside{width:236px;flex:0 0 236px;background:var(--side);border-right:1px solid var(--line);padding:18px 14px;display:flex;flex-direction:column;position:sticky;top:0;height:100vh;overflow-y:auto}.brand{display:flex;align-items:center;gap:10px;margin-bottom:20px;color:var(--text)!important;text-decoration:none!important}.brand b{display:block;font-size:15px;letter-spacing:.12em;line-height:1.1}.brand span{display:block;font-size:10px;font-weight:700;letter-spacing:.14em;color:var(--purple)}.nav-label{font-size:10px;font-weight:700;letter-spacing:.1em;color:var(--dim);margin:0 0 6px 8px}nav{display:flex;flex-direction:column;gap:3px}nav a{color:var(--dim);font-size:13.5px;font-weight:600;padding:8px 11px;border-radius:8px;border:1px solid transparent;transition:all .12s;display:flex;align-items:center;justify-content:space-between}nav a:hover{color:var(--text);background:rgba(255,255,255,.04);text-decoration:none}nav a.active{color:#fff;background:rgba(79,124,255,.18);border-color:rgba(79,124,255,.45)}.rac-chip{margin-top:16px;padding:11px;border-radius:10px;background:var(--panel);border:1px solid var(--line);display:flex;align-items:center;gap:10px}.rac-chip b{display:block;font-size:11px;letter-spacing:.06em}.rac-chip small{display:block;font-size:11px;color:var(--ok)}.side-foot{margin-top:auto;padding-top:14px;display:flex;flex-direction:column;gap:8px}.me-card{background:var(--panel);border:1px solid var(--line);border-radius:9px;padding:9px 11px}.me-card small{display:block;font-size:9.5px;letter-spacing:.08em;color:var(--dim)}.side-foot form{margin:0}.side-foot button{width:100%}main{flex:1;padding:24px 28px 48px;min-width:0;max-width:1280px}.login-wrap{min-height:100vh;display:flex;align-items:center;justify-content:center;padding:20px}.login-card{width:100%;max-width:410px;background:var(--panel);border:1px solid var(--line);border-radius:16px;padding:30px;box-shadow:0 18px 46px rgba(0,0,0,.4)}.login-brand{text-align:center;margin-bottom:18px}.login-brand h1{margin:10px 0 2px;font-size:21px;letter-spacing:.12em}.login-brand span{color:var(--blue)}.login-brand p{margin:0;color:var(--dim);font-size:12.5px}.rac-foot{margin-top:16px;padding-top:12px;border-top:1px solid var(--line);display:flex;align-items:center;justify-content:center;gap:8px;color:var(--dim);font-size:11.5px}table{width:100%;border-collapse:collapse}td,th{border-bottom:1px solid var(--line);padding:10px 9px;text-align:left;vertical-align:middle}th{color:var(--dim);font-weight:700;font-size:10.5px;text-transform:uppercase;letter-spacing:.07em}tbody tr:hover{background:var(--row-alt)}tr:last-child td{border-bottom:none}.mono{font-family:ui-monospace,SFMono-Regular,Consolas,monospace;font-size:12px}input,textarea,select{background:#0a0e18;color:var(--text);border:1px solid var(--line);border-radius:7px;padding:9px 11px;width:100%;font:inherit}input:focus,textarea:focus,select:focus{outline:none;border-color:var(--blue);box-shadow:0 0 0 2px rgba(79,124,255,.25)}button,.btn{display:inline-flex;align-items:center;justify-content:center;gap:6px;background:var(--blue);color:#fff;border:1px solid transparent;border-radius:7px;padding:8px 15px;font:inherit;font-size:13px;font-weight:600;cursor:pointer;text-decoration:none;white-space:nowrap;transition:filter .12s}button:hover,.btn:hover{filter:brightness(1.08);text-decoration:none}button.ghost,.btn.ghost{background:var(--panel-2);color:var(--text);border-color:var(--line)}button.ghost:hover,.btn.ghost:hover{border-color:var(--blue)}button.danger{background:var(--bad-bg);color:var(--bad);border-color:rgba(248,113,113,.38)}button.danger:hover{background:rgba(248,113,113,.24)}button.sm,.btn.sm{padding:5px 10px;font-size:12px}.card{background:var(--panel);border:1px solid var(--line);border-radius:12px;padding:20px;margin:14px 0;box-shadow:0 8px 24px rgba(0,0,0,.22)}.card-head{display:flex;align-items:center;justify-content:space-between;gap:12px;flex-wrap:wrap;margin-bottom:12px}.card-head h2{margin:0}.card h2{margin:0 0 10px;font-size:19px;letter-spacing:-.01em}.card h3{margin:0 0 8px;font-size:15px}.card.ok{border-color:rgba(52,211,153,.4);background:var(--ok-bg)}.card.bad{border-color:rgba(248,113,113,.4);background:var(--bad-bg)}.row{display:flex;gap:10px;flex-wrap:wrap;align-items:center}.row>*{flex:1;min-width:140px}.row>button,.row>.btn,.row>form{flex:0 0 auto;min-width:0}.ok{color:var(--ok)}.bad{color:var(--bad)}.dim{color:var(--dim)}.small{font-size:12.5px}.pill{display:inline-flex;align-items:center;padding:2px 8px;border-radius:999px;font-size:10.5px;font-weight:700;letter-spacing:.03em;white-space:nowrap}.pill.ok{background:var(--ok-bg);color:var(--ok);border:1px solid rgba(52,211,153,.3)}.pill.bad{background:var(--bad-bg);color:var(--bad);border:1px solid rgba(248,113,113,.3)}.pill.warn{background:var(--warn-bg);color:var(--warn);border:1px solid rgba(251,191,36,.3)}.pill.info{background:var(--info-bg);color:var(--info);border:1px solid rgba(96,165,250,.3)}.pill.muted{background:rgba(142,154,178,.12);color:var(--dim);border:1px solid rgba(142,154,178,.22)}.stats{display:grid;grid-template-columns:repeat(auto-fit,minmax(155px,1fr));gap:12px;margin:10px 0 14px}.stats div{background:var(--panel-2);border:1px solid var(--line);border-radius:10px;padding:14px 16px;border-top:3px solid var(--blue)}.stats b{font-size:24px;display:block;line-height:1.15;margin-bottom:2px}.stats span{font-size:11px;font-weight:700;letter-spacing:.04em;color:var(--dim);text-transform:uppercase}.quick-links{display:flex;gap:8px;flex-wrap:wrap;margin-top:12px}.news{display:grid;grid-template-columns:repeat(auto-fill,minmax(300px,1fr));gap:14px}.news fieldset{border:1px solid var(--line);border-radius:10px;background:var(--panel-2);padding:14px;margin:0;display:flex;flex-direction:column;gap:8px}.news legend{padding:0 6px;color:var(--dim);font-size:13px}.thumb{aspect-ratio:2/1;background:var(--bg) center/cover no-repeat;border:1px solid var(--line);border-radius:8px;display:flex;align-items:center;justify-content:center;color:var(--faint);font-size:12px}.count{font-size:12px;color:var(--faint);text-align:right}.gallery{display:grid;grid-template-columns:repeat(auto-fill,minmax(150px,1fr));gap:10px}.gallery figure{margin:0;border:1px solid var(--line);border-radius:8px;background:var(--panel-2);padding:8px;display:flex;flex-direction:column;gap:6px}.gallery figcaption{font-size:12px;color:var(--dim);word-break:break-all}.table-wrap{overflow-x:auto}.empty{padding:18px;text-align:center;color:var(--dim);font-size:13.5px}@media(max-width:860px){.shell{flex-direction:column}aside{width:100%;flex:none;height:auto;position:static;border-right:0;border-bottom:1px solid var(--line)}nav{flex-direction:row;flex-wrap:wrap}.rac-chip{display:none}main{padding:16px}}";

async fn asset_admin_logo() -> Response {
    (
        StatusCode::OK,
        [(header::CONTENT_TYPE, "image/png"), (header::CACHE_CONTROL, "public, max-age=86400")],
        include_bytes!("../../deploy/site/admin/admin-logo.png").as_slice(),
    )
        .into_response()
}

async fn asset_rac_logo() -> Response {
    (
        StatusCode::OK,
        [(header::CONTENT_TYPE, "image/svg+xml"), (header::CACHE_CONTROL, "public, max-age=86400")],
        include_str!("../../deploy/site/rac/logo.svg"),
    )
        .into_response()
}

fn page(title: &str, user: Option<&str>, body: &str) -> Html<String> {
    page_with_csrf(title, user, None, body)
}

fn page_with_csrf(title: &str, user: Option<&str>, csrf: Option<&str>, body: &str) -> Html<String> {
    let Some(u) = user else {
        return Html(format!(
            "<!doctype html><html><head><meta charset=\"utf-8\"><meta name=\"viewport\" content=\"width=device-width,initial-scale=1\"><title>{} - Retrora Admin</title><link rel=\"icon\" href=\"/assets/admin-logo.png\"><style>{STYLE}</style></head><body>{body}</body></html>",
            esc(title)
        ));
    };
    let links = [
        ("/", "Dashboard", "Dashboard"),
        ("/accounts", "Accounts", "Accounts"),
        ("/bans", "Bans", "Bans"),
        ("/reports", "Reports", "Reports"),
        ("/flags", "RAC Flags", "Cheat detector"),
        ("/bots", "Bots", "Bots"),
        ("/season", "Season Studio", "Season Studio"),
        ("/game", "In-game Panel", "In-game panel"),
        ("/news", "News", "News"),
        ("/cosmetics", "Cosmetics", "Cosmetics"),
        ("/remote", "Remote Control", "Remote control"),
        ("/settings", "Settings", "Settings"),
    ];
    let items: String = links
        .iter()
        .map(|(href, label, match_title)| {
            let cls = if title.eq_ignore_ascii_case(match_title) { " class=\"active\"" } else { "" };
            format!("<a href=\"{href}\"{cls}>{label}</a>")
        })
        .collect();
    let signout = match csrf {
        Some(tok) => format!(
            "<form method=\"post\" action=\"/logout\"><input type=\"hidden\" name=\"csrf\" value=\"{}\"><button class=\"ghost sm\">Sign out</button></form>",
            esc(tok)
        ),
        None => String::new(),
    };
    Html(format!(
        "<!doctype html><html><head><meta charset=\"utf-8\"><meta name=\"viewport\" content=\"width=device-width,initial-scale=1\"><title>{} - Retrora Admin</title><link rel=\"icon\" href=\"/assets/admin-logo.png\"><style>{STYLE}</style></head><body><div class=\"shell\"><aside><a class=\"brand\" href=\"/\"><img src=\"/assets/admin-logo.png\" width=\"38\" height=\"38\" alt=\"Retrora Admin\"><div><b>RETRORA</b><span>ADMIN CONSOLE</span></div></a><div class=\"nav-label\">NAVIGATION</div><nav>{items}</nav><div class=\"rac-chip\"><img src=\"/assets/rac-logo.svg\" width=\"28\" height=\"28\" alt=\"RAC Shield\"><div><b>RAC SHIELD</b><small>Active monitoring</small></div></div><div class=\"side-foot\"><div class=\"me-card\"><small>SIGNED IN AS</small><strong>{}</strong></div>{signout}</div></aside><main>{body}</main></div></body></html>",
        esc(title),
        esc(u)
    ))
}

fn cookie_token(headers: &HeaderMap) -> Option<String> {
    let raw = headers.get(header::COOKIE)?.to_str().ok()?;
    raw.split(';').filter_map(|p| p.trim().strip_prefix(&format!("{COOKIE}="))).next().map(str::to_string)
}

/// The signed-in admin and the session's form token, or `None`.
fn current(panel: &Panel, headers: &HeaderMap) -> Option<(String, String)> {
    let t = cookie_token(headers)?;
    let mut sessions = panel.sessions.lock().ok()?;
    let ok = sessions.get(&t).is_some_and(|s| s.made.elapsed() < Duration::from_secs(SESSION_HOURS * 3600));
    if !ok {
        sessions.remove(&t);
        return None;
    }
    sessions.get(&t).map(|s| (s.username.clone(), s.csrf.clone()))
}

fn login_form(note: &str) -> Response {
    let err = if note.is_empty() {
        String::new()
    } else {
        format!("<div class=\"card bad\" style=\"margin:10px 0;padding:10px 12px\">{}</div>", esc(note))
    };
    page(
        "Sign in",
        None,
        &format!(
            "<div class=\"login-wrap\"><div class=\"login-card\"><div class=\"login-brand\"><img src=\"/assets/admin-logo.png\" width=\"78\" height=\"78\" alt=\"Retrora Admin\"><h1>RETRORA <span>ADMIN</span></h1><p>Operations, Accounts &amp; RAC Moderation</p></div>{err}<form method=\"post\" action=\"/login\"><p style=\"margin:10px 0 6px\"><label class=\"dim small\">Username</label></p><input name=\"username\" placeholder=\"Admin username\" autocomplete=\"username\" required><p style=\"margin:12px 0 6px\"><label class=\"dim small\">Password</label></p><input name=\"password\" type=\"password\" placeholder=\"Password\" autocomplete=\"current-password\" required><p style=\"margin:18px 0 0\"><button style=\"width:100%;padding:10px\">Sign in</button></p></form><div class=\"rac-foot\"><img src=\"/assets/rac-logo.svg\" width=\"18\" height=\"18\" alt=\"RAC\"><span>Protected by Retrora Anti-Cheat (RAC)</span></div></div></div>"
        ),
    )
    .into_response()
}

async fn index(State(panel): State<Panel>, headers: HeaderMap) -> Response {
    let Some((user, csrf)) = current(&panel, &headers) else { return login_form("") };
    let all_accounts = db::all_accounts(&panel.db).unwrap_or_default();
    let total_accounts = all_accounts.len();
    let admin_accounts = all_accounts.iter().filter(|a| a.is_admin).count();
    let (bans, reports, flags) = (
        moderation::list_bans(&panel.db, true).map(|v| v.len()).unwrap_or(0),
        moderation::reports(&panel.db, Some("open")).map(|v| v.len()).unwrap_or(0),
        moderation::flags(&panel.db, None).map(|v| v.len()).unwrap_or(0),
    );
    let news = std::fs::read_to_string(panel.data_dir.join("news.json")).ok().and_then(|t| serde_json::from_str::<serde_json::Value>(&t).ok());
    let custom: Vec<String> = news.as_ref().and_then(|v| v.as_object()).map(|m| m.keys().cloned().collect()).unwrap_or_default();
    let flags_action = if flags > 0 {
        format!("<form method=\"post\" action=\"/flags/clear\" style=\"margin:0\"><input type=\"hidden\" name=\"csrf\" value=\"{}\"><button class=\"danger sm\" onclick=\"return confirm('Clear all {flags} cheat detector flags?')\">Clear all flags</button></form>", esc(&csrf))
    } else {
        String::new()
    };
    page_with_csrf(
        "Dashboard",
        Some(&user),
        Some(&csrf),
        &format!(
            "<div class=\"card\"><div class=\"card-head\"><h2>Overview</h2>{flags_action}</div><div class=\"stats\"><div><b>{total_accounts}</b><span>Registered accounts</span></div><div><b style=\"color:var(--info)\">{admin_accounts}</b><span>Administrators</span></div><div><b style=\"color:var(--bad)\">{bans}</b><span>Active bans</span></div><div><b style=\"color:var(--warn)\">{reports}</b><span>Open reports</span></div><div><b style=\"color:var(--bad)\">{flags}</b><span>Cheat flags</span></div></div><div class=\"quick-links\"><a class=\"btn sm\" href=\"/accounts\">Manage Accounts</a><a class=\"btn ghost sm\" href=\"/bans\">Bans</a><a class=\"btn ghost sm\" href=\"/reports\">Reports</a><a class=\"btn ghost sm\" href=\"/flags\">Cheat Flags</a><a class=\"btn ghost sm\" href=\"/bots\">Bots</a><a class=\"btn ghost sm\" href=\"/remote\">Remote Control</a></div></div><div class=\"card\"><h2>News</h2><p class=\"dim\">Custom news for: {}</p><a class=\"btn sm\" href=\"/news\">Edit the news</a></div>",
            if custom.is_empty() { "nothing (built-in news)".to_string() } else { esc(&custom.join(", ")) }
        ),
    )
    .into_response()
}

#[derive(Deserialize)]
struct LoginForm {
    username: String,
    password: String,
}

fn client_ip(headers: &HeaderMap, addr: SocketAddr) -> String {
    for name in ["cf-connecting-ip", "x-real-ip", "x-forwarded-for"] {
        if let Some(val) = headers.get(name).and_then(|v| v.to_str().ok()) {
            if let Some(first) = val.split(',').map(str::trim).find(|s| !s.is_empty()) {
                return first.chars().take(64).collect();
            }
        }
    }
    addr.ip().to_string()
}

fn is_https(headers: &HeaderMap) -> bool {
    headers
        .get("x-forwarded-proto")
        .and_then(|v| v.to_str().ok())
        .is_some_and(|p| p.trim().eq_ignore_ascii_case("https"))
}

async fn login(
    State(panel): State<Panel>,
    ConnectInfo(addr): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
    Form(f): Form<LoginForm>,
) -> Response {
    let who = client_ip(&headers, addr);
    // Slow down a guesser per real client IP (not nginx's shared 127.0.0.1 loopback!).
    if let Ok(mut fails) = panel.failures.lock() {
        if let Some((n, when)) = fails.get(&who) {
            if *n >= 5 && when.elapsed() < Duration::from_secs(600) {
                return login_form("Too many failed attempts from your IP. Try again in a few minutes.");
            }
        }
    }
    let login_name = db::username_from_login(f.username.trim());
    let account = db::account_by_name(&panel.db, login_name).ok().flatten();
    let allowed = account
        .as_ref()
        .is_some_and(|a| crate::auth::verify_password(&f.password, &a.password_hash) && (a.is_admin || db::is_owner(&a.username)));
    if !allowed {
        if let Ok(mut fails) = panel.failures.lock() {
            let e = fails.entry(who).or_insert((0, Instant::now()));
            e.0 += 1;
            e.1 = Instant::now();
        }
        tokio::time::sleep(Duration::from_millis(250)).await;
        return login_form("Wrong username, wrong password, or this account is not an admin.");
    }
    if let Ok(mut fails) = panel.failures.lock() {
        fails.remove(&who);
    }
    let t = token();
    let username = account.map(|a| a.username).unwrap_or_default();
    if let Ok(mut sessions) = panel.sessions.lock() {
        sessions.insert(t.clone(), Session { username, csrf: token(), made: Instant::now() });
    }
    let secure = if is_https(&headers) { "; Secure" } else { "" };
    (
        StatusCode::SEE_OTHER,
        [
            (header::LOCATION, "/".to_string()),
            (header::SET_COOKIE, format!("{COOKIE}={t}; HttpOnly; SameSite=Strict{secure}; Path=/; Max-Age={}", SESSION_HOURS * 3600)),
        ],
    )
        .into_response()
}

#[derive(Deserialize)]
struct CsrfOnly {
    csrf: String,
}

async fn logout(State(panel): State<Panel>, headers: HeaderMap, Form(f): Form<CsrfOnly>) -> Response {
    if let (Some(t), Some((_, csrf))) = (cookie_token(&headers), current(&panel, &headers)) {
        if csrf == f.csrf {
            if let Ok(mut s) = panel.sessions.lock() {
                s.remove(&t);
            }
        }
    }
    Redirect::to("/").into_response()
}

fn news_path(panel: &Panel) -> std::path::PathBuf {
    panel.data_dir.join("news.json")
}

/// The admin's uploaded card pictures (`<data>/news-images`), newest first.
fn news_images(panel: &Panel) -> Vec<String> {
    let dir = panel.data_dir.join("news-images");
    let mut files: Vec<(std::time::SystemTime, String)> = std::fs::read_dir(&dir)
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|e| {
            let name = e.file_name().to_string_lossy().to_string();
            crate::og::safe_news_image(&name).then(|| (e.metadata().and_then(|m| m.modified()).unwrap_or(std::time::UNIX_EPOCH), name))
        })
        .collect();
    files.sort_by(|x, y| y.0.cmp(&x.0));
    files.into_iter().map(|f| f.1).collect()
}

/// How many cards the editor offers (the game shows up to eight custom cards after the server notice).
const NEWS_CARDS: usize = 8;

async fn news_page(State(panel): State<Panel>, headers: HeaderMap, axum::extract::Query(q): axum::extract::Query<HashMap<String, String>>) -> Response {
    let Some((user, csrf)) = current(&panel, &headers) else { return login_form("") };
    let version = q.get("version").map(|s| s.trim().to_string()).unwrap_or_default();
    let key = if version.is_empty() { "all".to_string() } else { version.clone() };
    let doc: serde_json::Value = std::fs::read_to_string(news_path(&panel)).ok().and_then(|t| serde_json::from_str(&t).ok()).unwrap_or_else(|| serde_json::json!({}));
    let cards = doc[&key].as_array().cloned().unwrap_or_default();
    let images = news_images(&panel);
    let note = q.get("note").map(|n| format!("<div class=\"card ok\">{}</div>", esc(n))).unwrap_or_default();
    let mut fields = String::new();
    for i in 0..NEWS_CARDS {
        let card = cards.get(i);
        let t = card.and_then(|c| c["title"].as_str()).unwrap_or("");
        let b = card.and_then(|c| c["body"].as_str()).unwrap_or("");
        let im = card.and_then(|c| c["image"].as_str()).unwrap_or("");
        let mut options = format!("<option value=\"\"{}>No picture (built-in art)</option>", if im.is_empty() { " selected" } else { "" });
        for f in &images {
            options.push_str(&format!("<option value=\"{0}\"{1}>{0}</option>", esc(f), if f == im { " selected" } else { "" }));
        }
        fields.push_str(&format!(
            "<fieldset data-card><legend>Card {n}</legend><div class=\"thumb\" data-thumb>{label}</div><select name=\"image{i}\" data-pick>{options}</select><input name=\"title{i}\" value=\"{t}\" maxlength=\"80\" placeholder=\"Title (a card without one is left out)\"><textarea name=\"body{i}\" rows=\"3\" maxlength=\"600\" placeholder=\"Text\" data-body>{b}</textarea><div class=\"count\" data-count></div><button type=\"button\" class=\"ghost sm\" data-clear>Clear card</button></fieldset>",
            n = i + 1,
            label = if im.is_empty() { "built-in art" } else { "" },
            t = esc(t),
            b = esc(b),
        ));
    }
    let gallery: String = images
        .iter()
        .map(|f| {
            format!(
                "<figure><div class=\"thumb\" style=\"background-image:url('/news/img/{0}')\"></div><figcaption>{0}</figcaption><form method=\"post\" action=\"/news/delete-image\"><input type=\"hidden\" name=\"csrf\" value=\"{1}\"><input type=\"hidden\" name=\"file\" value=\"{0}\"><input type=\"hidden\" name=\"version\" value=\"{2}\"><button class=\"danger sm\">Delete</button></form></figure>",
                esc(f),
                esc(&csrf),
                esc(&version)
            )
        })
        .collect();
    let script = r#"<script>
for (const card of document.querySelectorAll('[data-card]')) {
  const pick = card.querySelector('[data-pick]'), thumb = card.querySelector('[data-thumb]');
  const body = card.querySelector('[data-body]'), count = card.querySelector('[data-count]');
  const show = () => { const f = pick.value; thumb.style.backgroundImage = f ? "url('/news/img/" + encodeURIComponent(f) + "')" : ''; thumb.textContent = f ? '' : 'built-in art'; };
  const tally = () => { count.textContent = body.value.length + ' / 600'; };
  pick.addEventListener('change', show); body.addEventListener('input', tally); show(); tally();
  card.querySelector('[data-clear]').addEventListener('click', () => { card.querySelector('input').value = ''; body.value = ''; pick.value = ''; show(); tally(); });
}
</script>"#;
    page(
        "News",
        Some(&user),
        &format!(
            "{note}<div class=\"card\"><h2>News</h2><p class=\"dim\">Which version? Leave blank for every version, or type one such as 1.8.1 (a version's own cards win over the ones for every version). The game always shows the server notice first, then these.</p><form method=\"get\" action=\"/news\"><div class=\"row\"><input name=\"version\" value=\"{}\" placeholder=\"all versions\"><button style=\"flex:0\">Load</button></div></form></div>\
             <div class=\"card\"><h2>Pictures</h2><p class=\"dim small\">PNG or JPEG, up to 4 MB. News tiles are wide: about 1024 &times; 512 looks right.</p><form method=\"post\" action=\"/news/upload\" enctype=\"multipart/form-data\"><input type=\"hidden\" name=\"csrf\" value=\"{}\"><input type=\"hidden\" name=\"version\" value=\"{}\"><div class=\"row\"><input type=\"file\" name=\"file\" accept=\"image/png,image/jpeg\" required><button style=\"flex:0\">Upload</button></div></form>{}</div>\
             <div class=\"card\"><h2>Cards for {}</h2><form method=\"post\" action=\"/news\"><input type=\"hidden\" name=\"csrf\" value=\"{}\"><input type=\"hidden\" name=\"version\" value=\"{}\"><div class=\"news\">{fields}</div><p><button>Save news for {}</button></p></form></div>{script}",
            esc(&version),
            esc(&csrf),
            esc(&version),
            if gallery.is_empty() { "<p class=\"dim small\">No pictures yet.</p>".to_string() } else { format!("<div class=\"gallery\" style=\"margin-top:12px\">{gallery}</div>") },
            esc(&key),
            esc(&csrf),
            esc(&version),
            esc(&key)
        ),
    )
    .into_response()
}

async fn news_save(State(panel): State<Panel>, headers: HeaderMap, Form(f): Form<HashMap<String, String>>) -> Response {
    let Some((user, csrf)) = current(&panel, &headers) else { return login_form("") };
    if f.get("csrf") != Some(&csrf) {
        return (StatusCode::FORBIDDEN, "Bad form token").into_response();
    }
    let version = f.get("version").map(|s| s.trim().to_string()).unwrap_or_default();
    let key = if version.is_empty() { "all".to_string() } else { version.clone() };
    if key.len() > 24 || !key.chars().all(|c| c.is_ascii_alphanumeric() || c == '.' || c == '-') {
        return page("News", Some(&user), "<div class=\"card bad\">That version is not valid.</div>").into_response();
    }
    let cards: Vec<serde_json::Value> = (0..NEWS_CARDS)
        .filter_map(|i| {
            let title = f.get(&format!("title{i}")).map(|s| s.trim().chars().take(80).collect::<String>()).unwrap_or_default();
            let body = f.get(&format!("body{i}")).map(|s| s.trim().chars().take(600).collect::<String>()).unwrap_or_default();
            let image = f.get(&format!("image{i}")).map(|s| s.trim().to_string()).filter(|s| crate::og::safe_news_image(s)).unwrap_or_default();
            (!title.is_empty()).then(|| {
                let mut card = serde_json::json!({ "title": title, "body": body });
                if !image.is_empty() {
                    card["image"] = serde_json::json!(image);
                }
                card
            })
        })
        .collect();
    let mut doc: serde_json::Value = std::fs::read_to_string(news_path(&panel)).ok().and_then(|t| serde_json::from_str(&t).ok()).unwrap_or_else(|| serde_json::json!({}));
    if let Some(map) = doc.as_object_mut() {
        if cards.is_empty() {
            map.remove(&key);
        } else {
            map.insert(key.clone(), serde_json::Value::Array(cards));
        }
    }
    if std::fs::write(news_path(&panel), serde_json::to_string_pretty(&doc).unwrap_or_default()).is_err() {
        return page("News", Some(&user), "<div class=\"card bad\">Could not write the news file.</div>").into_response();
    }
    back_to_news(&version, &format!("News saved for {key}."))
}

/// Back to the editor for `version`, with a note on top.
fn back_to_news(version: &str, note: &str) -> Response {
    let enc = |t: &str| t.bytes().map(|b| if b.is_ascii_alphanumeric() || b".-_".contains(&b) { (b as char).to_string() } else { format!("%{b:02X}") }).collect::<String>();
    Redirect::to(&format!("/news?version={}&note={}", enc(version), enc(note))).into_response()
}

/// A picture's file name from what was uploaded: its stem cut to letters, digits and dashes, a time so two uploads never clash,
/// and the extension of what it really is (by its first bytes, not its name).
fn upload_name(original: &str, png: bool) -> String {
    let stem: String = original.rsplit(['/', '\\']).next().unwrap_or("").rsplit_once('.').map(|(s, _)| s).unwrap_or(original).chars().map(|c| if c.is_ascii_alphanumeric() { c.to_ascii_lowercase() } else { '-' }).collect();
    let stem: String = stem.trim_matches('-').chars().take(32).collect();
    let when = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0);
    format!("{}-{when}.{}", if stem.is_empty() { "news" } else { &stem }, if png { "png" } else { "jpg" })
}

async fn news_upload(State(panel): State<Panel>, headers: HeaderMap, mut form: axum::extract::Multipart) -> Response {
    let Some((user, csrf)) = current(&panel, &headers) else { return login_form("") };
    let (mut token, mut version, mut file): (String, String, Option<(String, Vec<u8>)>) = (String::new(), String::new(), None);
    while let Ok(Some(field)) = form.next_field().await {
        match field.name().unwrap_or("") {
            "csrf" => token = field.text().await.unwrap_or_default(),
            "version" => version = field.text().await.unwrap_or_default(),
            "file" => {
                let name = field.file_name().unwrap_or("").to_string();
                file = field.bytes().await.ok().map(|b| (name, b.to_vec()));
            }
            _ => {}
        }
    }
    if token != csrf {
        return (StatusCode::FORBIDDEN, "Bad form token").into_response();
    }
    let Some((name, bytes)) = file else { return back_to_news(&version, "No file was sent.") };
    let png = bytes.starts_with(&[0x89, b'P', b'N', b'G']);
    let jpeg = bytes.starts_with(&[0xFF, 0xD8, 0xFF]);
    if !(png || jpeg) {
        return page("News", Some(&user), "<div class=\"card bad\">That is not a PNG or JPEG picture.</div><p><a href=\"/news\">Back</a></p>").into_response();
    }
    if bytes.len() > 4 * 1024 * 1024 {
        return page("News", Some(&user), "<div class=\"card bad\">That picture is over 4 MB.</div><p><a href=\"/news\">Back</a></p>").into_response();
    }
    let dir = panel.data_dir.join("news-images");
    let file = upload_name(&name, png);
    if std::fs::create_dir_all(&dir).and_then(|_| std::fs::write(dir.join(&file), &bytes)).is_err() {
        return page("News", Some(&user), "<div class=\"card bad\">Could not save the picture.</div>").into_response();
    }
    back_to_news(&version, &format!("Uploaded {file}. Pick it on a card below, then save."))
}

async fn news_img(State(panel): State<Panel>, headers: HeaderMap, axum::extract::Path(file): axum::extract::Path<String>) -> Response {
    if current(&panel, &headers).is_none() || !crate::og::safe_news_image(&file) {
        return StatusCode::NOT_FOUND.into_response();
    }
    let kind = if file.to_ascii_lowercase().ends_with(".png") { "image/png" } else { "image/jpeg" };
    match std::fs::read(panel.data_dir.join("news-images").join(&file)) {
        Ok(bytes) => (StatusCode::OK, [(header::CONTENT_TYPE, kind), (header::CACHE_CONTROL, "private, max-age=300")], bytes).into_response(),
        Err(_) => StatusCode::NOT_FOUND.into_response(),
    }
}

async fn news_delete_image(State(panel): State<Panel>, headers: HeaderMap, Form(f): Form<HashMap<String, String>>) -> Response {
    let Some((_, csrf)) = current(&panel, &headers) else { return login_form("") };
    if f.get("csrf") != Some(&csrf) {
        return (StatusCode::FORBIDDEN, "Bad form token").into_response();
    }
    let file = f.get("file").map(|s| s.trim().to_string()).unwrap_or_default();
    let version = f.get("version").cloned().unwrap_or_default();
    if !crate::og::safe_news_image(&file) {
        return back_to_news(&version, "No such picture.");
    }
    let gone = std::fs::remove_file(panel.data_dir.join("news-images").join(&file)).is_ok();
    back_to_news(&version, if gone { "Picture deleted. Cards that used it show the built-in art." } else { "No such picture." })
}

async fn bans_page(State(panel): State<Panel>, headers: HeaderMap) -> Response {
    let Some((user, csrf)) = current(&panel, &headers) else { return login_form("") };
    let rows: String = moderation::list_bans(&panel.db, true)
        .unwrap_or_default()
        .iter()
        .map(|b| {
            format!(
                "<tr><td>{}</td><td>{}</td><td>{}</td><td><form method=\"post\" action=\"/unban\"><input type=\"hidden\" name=\"csrf\" value=\"{}\"><input type=\"hidden\" name=\"player\" value=\"{}\"><button>Unban</button></form></td></tr>",
                esc(&b.username),
                esc(&b.reason),
                esc(&b.banned_by),
                esc(&csrf),
                esc(&b.username)
            )
        })
        .collect();
    page(
        "Bans",
        Some(&user),
        &format!(
            "<div class=\"card\"><h2>Ban a player</h2><form method=\"post\" action=\"/ban\"><input type=\"hidden\" name=\"csrf\" value=\"{}\"><div class=\"row\"><input name=\"player\" placeholder=\"Player\" required><input name=\"reason\" placeholder=\"Reason (shown to the player)\" required><input name=\"days\" placeholder=\"Days (blank = permanent)\"></div><p><button>Ban</button></p></form></div><div class=\"card\"><h2>Active bans</h2><table><tr><th>Player</th><th>Reason</th><th>By</th><th></th></tr>{rows}</table></div>",
            esc(&csrf)
        ),
    )
    .into_response()
}

fn clock_is_24h(headers: &HeaderMap) -> bool {
    headers
        .get(header::COOKIE)
        .and_then(|v| v.to_str().ok())
        .and_then(|raw| raw.split(';').filter_map(|p| p.trim().strip_prefix("retrora_clock=")).next())
        .is_some_and(|v| v.trim() == "24")
}

/// A Unix timestamp formatted in either 12-hour AM/PM (default) or 24-hour UTC.
fn when_fmt(unix: i64, use_24h: bool) -> String {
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

fn when(unix: i64) -> String {
    when_fmt(unix, false)
}

async fn accounts_page(
    State(panel): State<Panel>,
    headers: HeaderMap,
    axum::extract::Query(q): axum::extract::Query<HashMap<String, String>>,
) -> Response {
    let Some((user, csrf)) = current(&panel, &headers) else { return login_form("") };
    let use_24h = clock_is_24h(&headers);
    let needle = q.get("q").map(|s| s.trim().to_lowercase()).unwrap_or_default();
    let page_num = q.get("page").and_then(|s| s.parse::<usize>().ok()).unwrap_or(1).max(1);
    let page_size: usize = 50;
    let note = q.get("note").map(|n| format!("<div class=\"card ok\">{}</div>", esc(n))).unwrap_or_default();

    let all = db::all_accounts(&panel.db).unwrap_or_default();
    let total = all.len();
    let admins = all.iter().filter(|a| a.is_admin || db::is_owner(&a.username)).count();

    let wanted = q.get("user").map(|s| db::username_from_login(s.trim())).unwrap_or_default();
    let chosen = if wanted.is_empty() {
        None
    } else {
        all.iter().find(|a| a.username.eq_ignore_ascii_case(&wanted))
    };

    let card = match chosen {
        None => String::new(),
        Some(a) => {
            let player_flags = moderation::flags(&panel.db, Some(a.id)).map(|v| v.len()).unwrap_or(0);
            let is_owner = db::is_owner(&a.username);
            let role_pill = if is_owner {
                "<span class=\"pill ok\">OWNER</span>"
            } else if a.is_admin {
                "<span class=\"pill info\">ADMIN</span>"
            } else {
                "<span class=\"pill muted\">PLAYER</span>"
            };
            let plat = if a.signup_platform.is_empty() { "Unknown" } else { &a.signup_platform };
            let delete_btn = if is_owner {
                String::new()
            } else {
                format!(
                    "<form method=\"post\" action=\"/account-delete\" style=\"margin:0\"><input type=\"hidden\" name=\"csrf\" value=\"{}\"><input type=\"hidden\" name=\"username\" value=\"{}\"><button class=\"danger\" onclick=\"return confirm('Permanently delete account {} and all saved profiles?')\">Delete account</button></form>",
                    esc(&csrf), esc(&a.username), esc(&a.username)
                )
            };
            format!(
                "<div class=\"card\"><div class=\"card-head\"><h2>{} {role_pill} <span class=\"pill muted\">{}</span></h2><a class=\"btn ghost sm\" href=\"/accounts?q={}&page={page_num}\">Close</a></div>\
                 <p class=\"dim small\">Account ID <b class=\"mono\">#{}</b> &middot; created {} UTC &middot; <span title=\"Saved MCP profile rows: athena (locker), common_core (V-Bucks), common_public, metadata, outpost0, profile0, theater0, collection_book_people0, collection_book_schematics0\"><b>{}</b> saved MCP profiles</span> &middot; <b>{player_flags}</b> cheat flags</p>\
                 <div class=\"row\" style=\"gap:8px;margin-bottom:10px\">\
                 <form method=\"post\" action=\"/account-admin\" style=\"margin:0\"><input type=\"hidden\" name=\"csrf\" value=\"{}\"><input type=\"hidden\" name=\"username\" value=\"{}\"><input type=\"hidden\" name=\"admin\" value=\"{}\"><button class=\"{}\">{}</button></form>\
                 <form method=\"post\" action=\"/flags/clear\" style=\"margin:0\"><input type=\"hidden\" name=\"csrf\" value=\"{}\"><input type=\"hidden\" name=\"player\" value=\"{}\"><button class=\"ghost\" onclick=\"return confirm('Clear all cheat flags for {}?')\">Clear flags ({player_flags})</button></form>\
                 <a class=\"btn ghost\" href=\"/flags?q={}\">View flags</a>{delete_btn}</div>\
                 <form method=\"post\" action=\"/account-password\" style=\"margin-bottom:10px\"><input type=\"hidden\" name=\"csrf\" value=\"{}\"><input type=\"hidden\" name=\"username\" value=\"{}\"><div class=\"row\"><input name=\"password\" type=\"password\" minlength=\"8\" placeholder=\"New password (min 8 chars)\" required><button class=\"ghost\">Reset password</button></div></form>\
                 <form method=\"post\" action=\"/account-message\" style=\"margin-bottom:10px\"><input type=\"hidden\" name=\"csrf\" value=\"{}\"><input type=\"hidden\" name=\"username\" value=\"{}\"><div class=\"row\"><input name=\"message\" maxlength=\"280\" placeholder=\"Send live message to {}...\" required><button>Message player</button></div></form>\
                 <form method=\"post\" action=\"/account-troll\"><input type=\"hidden\" name=\"csrf\" value=\"{}\"><input type=\"hidden\" name=\"username\" value=\"{}\"><div class=\"row\"><select name=\"action\"><option value=\"confetti\">Troll: Confetti burst</option><option value=\"dance\">Troll: Force emote</option><option value=\"boing\">Troll: Low-gravity bounce</option><option value=\"flip\">Troll: Upside-down screen</option><option value=\"disco\">Troll: Disco strobe</option><option value=\"fake_ban\">Troll: Fake warning popup</option></select><button class=\"danger\">Troll player</button></div></form></div>",
                esc(&a.username), esc(plat), esc(&needle), a.id, when_fmt(a.created_at, use_24h), a.profiles,
                esc(&csrf), esc(&a.username), if a.is_admin { "0" } else { "1" }, if a.is_admin { "ghost" } else { "" }, if a.is_admin { "Take away admin" } else { "Make administrator" },
                esc(&csrf), esc(&a.username), esc(&a.username), esc(&a.username),
                esc(&csrf), esc(&a.username),
                esc(&csrf), esc(&a.username), esc(&a.username),
                esc(&csrf), esc(&a.username),
            )
        }
    };

    let filtered: Vec<_> = all
        .iter()
        .filter(|a| needle.is_empty() || a.username.to_lowercase().contains(&needle))
        .collect();
    let shown = filtered.len();
    let total_pages = (shown.max(1) + page_size - 1) / page_size;
    let page_num = page_num.min(total_pages);
    let start = (page_num - 1) * page_size;
    let page_rows: Vec<_> = filtered.into_iter().skip(start).take(page_size).collect();
    let end = start + page_rows.len();

    let rows: String = page_rows
        .iter()
        .map(|a| {
            let role_pill = if db::is_owner(&a.username) {
                "<span class=\"pill ok\">OWNER</span>"
            } else if a.is_admin {
                "<span class=\"pill info\">ADMIN</span>"
            } else {
                "<span class=\"pill muted\">PLAYER</span>"
            };
            let plat = if a.signup_platform.is_empty() { "Unknown" } else { &a.signup_platform };
            format!(
                "<tr><td class=\"mono dim\" style=\"width:74px\">#{id}</td><td><a href=\"/accounts?q={q}&page={page_num}&user={u}\"><b>{name}</b></a></td><td>{role_pill}</td><td class=\"dim small\">{plat}</td><td title=\"Saved MCP rows: athena (locker), common_core (V-Bucks), STW/campaign, etc.\">{profiles} saved</td><td class=\"dim small mono\">{created}</td><td style=\"text-align:right\"><a class=\"btn ghost sm\" href=\"/accounts?q={q}&page={page_num}&user={u}\">Manage</a></td></tr>",
                id = a.id, q = esc(&needle), u = esc(&a.username), name = esc(&a.username), plat = esc(plat),
                profiles = a.profiles, created = when_fmt(a.created_at, use_24h),
            )
        })
        .collect();

    let table_body = if rows.is_empty() {
        "<tr><td colspan=\"7\" class=\"empty\">No accounts match that filter.</td></tr>".to_string()
    } else {
        rows
    };
    let clear_btn = if needle.is_empty() { "" } else { " <a class=\"btn ghost\" href=\"/accounts\">Clear</a>" };
    let prev = if page_num > 1 {
        format!("<a class=\"btn ghost sm\" href=\"/accounts?q={}&page={}\">&larr; Prev</a>", esc(&needle), page_num - 1)
    } else { String::new() };
    let next = if page_num < total_pages {
        format!("<a class=\"btn ghost sm\" href=\"/accounts?q={}&page={}\">Next &rarr;</a>", esc(&needle), page_num + 1)
    } else { String::new() };
    let range_label = if shown == 0 { "0 of 0".to_string() } else { format!("{}–{} of {shown}", start + 1, end) };
    let body = format!(
        "{note}{card}<div class=\"card\"><div class=\"card-head\"><h2>Accounts</h2><span class=\"dim small\">Showing {range_label} &middot; Clock: {} (<a href=\"/settings\">change</a>)</span></div>\
         <div class=\"stats\"><div><b>{total}</b><span>Total accounts</span></div><div><b style=\"color:var(--info)\">{admins}</b><span>Admins</span></div><div><b>{shown}</b><span>Matching</span></div></div>\
         <form method=\"get\" action=\"/accounts\" style=\"margin-bottom:12px\"><div class=\"row\"><input name=\"q\" value=\"{}\" placeholder=\"Filter by username\"><button>Filter</button>{clear_btn}</div></form>\
         <div class=\"table-wrap\"><table><thead><tr><th>ID</th><th>Username</th><th>Role</th><th>Platform</th><th title=\"Saved MCP profile rows: athena (locker), common_core (V-Bucks), STW/campaign, etc.\">Saved Profiles</th><th>Created (UTC)</th><th></th></tr></thead><tbody>{table_body}</tbody></table></div>\
         <div class=\"row\" style=\"justify-content:space-between;margin-top:14px\"><span class=\"dim small\">Page {page_num} of {total_pages}</span><div style=\"display:flex;gap:8px;flex:0 0 auto\">{prev}{next}</div></div></div>",
        if use_24h { "24-hour" } else { "12-hour" },
        esc(&needle)
    );
    page_with_csrf("Accounts", Some(&user), Some(&csrf), &body).into_response()
}

fn back_to_accounts(note: &str, user: &str) -> Response {
    let enc = |t: &str| {
        t.bytes()
            .map(|b| if b.is_ascii_alphanumeric() || b".-_".contains(&b) { (b as char).to_string() } else { format!("%{b:02X}") })
            .collect::<String>()
    };
    if user.is_empty() {
        Redirect::to(&format!("/accounts?note={}", enc(note))).into_response()
    } else {
        Redirect::to(&format!("/accounts?user={}&note={}", enc(user), enc(note))).into_response()
    }
}

async fn account_delete(State(panel): State<Panel>, headers: HeaderMap, Form(f): Form<HashMap<String, String>>) -> Response {
    let Some((_, csrf)) = current(&panel, &headers) else { return login_form("") };
    if f.get("csrf") != Some(&csrf) {
        return (StatusCode::FORBIDDEN, "Bad form token").into_response();
    }
    let who = f.get("username").map(|s| s.trim()).unwrap_or("");
    let Ok(Some(a)) = db::account_by_name(&panel.db, db::username_from_login(who)) else {
        return back_to_accounts("No such account.", "");
    };
    match db::delete_account(&panel.db, a.id) {
        Ok(true) => back_to_accounts(&format!("Deleted account {}.", a.username), ""),
        Ok(false) => back_to_accounts("Account not found.", ""),
        Err(e) => back_to_accounts(&e, &a.username),
    }
}

async fn account_password(State(panel): State<Panel>, headers: HeaderMap, Form(f): Form<HashMap<String, String>>) -> Response {
    let Some((_, csrf)) = current(&panel, &headers) else { return login_form("") };
    if f.get("csrf") != Some(&csrf) {
        return (StatusCode::FORBIDDEN, "Bad form token").into_response();
    }
    let who = f.get("username").map(|s| s.trim()).unwrap_or("");
    let pw = f.get("password").map(String::as_str).unwrap_or("");
    if pw.len() < 8 {
        return back_to_accounts("Password must be at least 8 characters.", who);
    }
    let hash = match crate::auth::hash_password(pw) {
        Ok(h) => h,
        Err(e) => return back_to_accounts(&e, who),
    };
    match db::set_password(&panel.db, who, &hash) {
        Ok(a) => back_to_accounts(&format!("Updated password for {}.", a.username), &a.username),
        Err(e) => back_to_accounts(&e, who),
    }
}

fn store_player_event(db: &db::Db, account_id: i64, kind: &str, payload: &str, sent_by: &str) -> Result<(), String> {
    let conn = db.lock().map_err(|_| "Database is unavailable.".to_string())?;
    conn.execute_batch(
        "CREATE TABLE IF NOT EXISTS admin_player_events (
            id         INTEGER PRIMARY KEY AUTOINCREMENT,
            account_id INTEGER NOT NULL,
            kind       TEXT NOT NULL,
            payload    TEXT NOT NULL,
            sent_by    TEXT NOT NULL,
            created_at INTEGER NOT NULL
        );
        CREATE INDEX IF NOT EXISTS admin_player_events_acc ON admin_player_events (account_id, created_at);",
    )
    .map_err(|e| e.to_string())?;
    conn.execute(
        "INSERT INTO admin_player_events (account_id, kind, payload, sent_by, created_at) VALUES (?1, ?2, ?3, ?4, ?5)",
        rusqlite::params![account_id, kind, payload, sent_by, db::now()],
    )
    .map_err(|e| e.to_string())?;
    Ok(())
}

async fn account_message(State(panel): State<Panel>, headers: HeaderMap, Form(f): Form<HashMap<String, String>>) -> Response {
    let Some((admin, csrf)) = current(&panel, &headers) else { return login_form("") };
    if f.get("csrf") != Some(&csrf) {
        return (StatusCode::FORBIDDEN, "Bad form token").into_response();
    }
    let who = f.get("username").map(|s| s.trim()).unwrap_or("");
    let msg = f.get("message").map(|s| s.trim()).unwrap_or("");
    if msg.is_empty() || msg.chars().count() > 280 {
        return back_to_accounts("Message must be 1–280 characters.", who);
    }
    let Ok(Some(a)) = db::account_by_name(&panel.db, db::username_from_login(who)) else {
        return back_to_accounts("No such account.", "");
    };
    match store_player_event(&panel.db, a.id, "message", msg, &admin) {
        Ok(()) => back_to_accounts(&format!("Sent message to {}.", a.username), &a.username),
        Err(e) => back_to_accounts(&e, &a.username),
    }
}

async fn account_troll(State(panel): State<Panel>, headers: HeaderMap, Form(f): Form<HashMap<String, String>>) -> Response {
    let Some((admin, csrf)) = current(&panel, &headers) else { return login_form("") };
    if f.get("csrf") != Some(&csrf) {
        return (StatusCode::FORBIDDEN, "Bad form token").into_response();
    }
    let who = f.get("username").map(|s| s.trim()).unwrap_or("");
    let action = f.get("action").map(|s| s.trim().to_ascii_lowercase()).unwrap_or_default();
    let label = match action.as_str() {
        "confetti" => "Confetti burst",
        "dance" => "Force emote",
        "boing" => "Low-gravity bounce",
        "flip" => "Upside-down screen",
        "disco" => "Disco strobe",
        "fake_ban" => "Fake warning popup",
        _ => return back_to_accounts("Unknown troll action.", who),
    };
    let Ok(Some(a)) = db::account_by_name(&panel.db, db::username_from_login(who)) else {
        return back_to_accounts("No such account.", "");
    };
    match store_player_event(&panel.db, a.id, "troll", &action, &admin) {
        Ok(()) => back_to_accounts(&format!("Queued troll ({label}) for {}.", a.username), &a.username),
        Err(e) => back_to_accounts(&e, &a.username),
    }
}

async fn settings_page(State(panel): State<Panel>, headers: HeaderMap, axum::extract::Query(q): axum::extract::Query<HashMap<String, String>>) -> Response {
    let Some((user, csrf)) = current(&panel, &headers) else { return login_form("") };
    let use_24h = clock_is_24h(&headers);
    let note = q.get("note").map(|n| format!("<div class=\"card ok\">{}</div>", esc(n))).unwrap_or_default();
    let sample = when_fmt(db::now(), use_24h);
    let body = format!(
        "{note}<div class=\"card\"><h2>Settings</h2><p class=\"dim small\">Customize how the Retrora Admin console displays dates, times, and moderation info.</p>\
         <form method=\"post\" action=\"/settings\"><input type=\"hidden\" name=\"csrf\" value=\"{}\">\
         <p style=\"margin:12px 0 6px\"><label class=\"dim small\">Time format</label></p>\
         <select name=\"clock\" style=\"max-width:260px\">\
         <option value=\"12\"{}>12-hour (AM / PM)</option>\
         <option value=\"24\"{}>24-hour (00:00 – 23:59)</option>\
         </select>\
         <p class=\"dim small\" style=\"margin-top:8px\">Preview: <b class=\"mono\">{sample} UTC</b></p>\
         <p style=\"margin-top:14px\"><button>Save settings</button></p></form></div>\
         <div class=\"card\"><h3>About Saved Profiles</h3><p class=\"dim small\">The <b>Saved Profiles</b> count (for example, <b>9 saved</b>) is the number of MCP profile documents stored in SQLite for that player: <code>athena</code> (BR locker/skins/emotes), <code>common_core</code> (V-Bucks &amp; receipts), <code>common_public</code>, <code>metadata</code>, <code>outpost0</code>, <code>profile0</code>, <code>theater0</code>, <code>collection_book_people0</code>, and <code>collection_book_schematics0</code>.</p></div>",
        esc(&csrf),
        if !use_24h { " selected" } else { "" },
        if use_24h { " selected" } else { "" },
    );
    page_with_csrf("Settings", Some(&user), Some(&csrf), &body).into_response()
}

async fn settings_save(State(panel): State<Panel>, headers: HeaderMap, Form(f): Form<HashMap<String, String>>) -> Response {
    let Some((_, csrf)) = current(&panel, &headers) else { return login_form("") };
    if f.get("csrf") != Some(&csrf) {
        return (StatusCode::FORBIDDEN, "Bad form token").into_response();
    }
    let clock = if f.get("clock").map(String::as_str) == Some("24") { "24" } else { "12" };
    let secure = if is_https(&headers) { "; Secure" } else { "" };
    (
        StatusCode::SEE_OTHER,
        [
            (header::LOCATION, "/settings?note=Settings%20saved.".to_string()),
            (header::SET_COOKIE, format!("retrora_clock={clock}; SameSite=Lax{secure}; Path=/; Max-Age=31536000")),
        ],
    )
        .into_response()
}

/// Grants or takes away admin rights from the accounts page.
async fn account_admin(State(panel): State<Panel>, headers: HeaderMap, Form(f): Form<HashMap<String, String>>) -> Response {
    let Some((user, csrf)) = current(&panel, &headers) else { return login_form("") };
    if f.get("csrf") != Some(&csrf) {
        return (StatusCode::FORBIDDEN, "Bad form token").into_response();
    }
    let who = f.get("username").map(|s| s.trim()).unwrap_or("");
    let make_admin = f.get("admin").map(|s| s.trim()) == Some("1");
    // The owner is the fallback administrator (`RETRORA_OWNER`) and is promoted by `db::create_account`
    // on sight. Removing the flag from that one account would leave a server whose owner cannot
    // get back in without SSH, so it is refused here rather than discovered later.
    if !make_admin && db::is_owner(&db::username_from_login(who)) {
        return done(&user, "That is the owner account, and the owner always keeps admin.", false);
    }
    match db::set_admin(&panel.db, who, make_admin) {
        Ok(a) => done(
            &user,
            &format!(
                "{} is {} an administrator now.",
                a.username,
                if make_admin { "an" } else { "no longer" }
            ),
            true,
        ),
        Err(e) => done(&user, &e, false),
    }
}

fn done(user: &str, text: &str, ok: bool) -> Response {
    page("Done", Some(user), &format!("<div class=\"card {}\">{}</div><p><a href=\"/bans\">Back to bans</a> · <a href=\"/\">Dashboard</a></p>", if ok { "ok" } else { "bad" }, esc(text))).into_response()
}

async fn ban(State(panel): State<Panel>, headers: HeaderMap, Form(f): Form<HashMap<String, String>>) -> Response {
    let Some((user, csrf)) = current(&panel, &headers) else { return login_form("") };
    if f.get("csrf") != Some(&csrf) {
        return (StatusCode::FORBIDDEN, "Bad form token").into_response();
    }
    let player = f.get("player").map(|s| s.trim()).unwrap_or("");
    let reason = f.get("reason").map(|s| s.trim()).unwrap_or("");
    let days = f.get("days").and_then(|d| d.trim().parse::<i64>().ok()).filter(|d| *d > 0);
    match db::account_by_name(&panel.db, player) {
        Ok(Some(a)) if !reason.is_empty() => match moderation::ban(&panel.db, a.id, reason, &user, days) {
            Ok(_) => done(&user, &format!("{} is banned.", a.username), true),
            Err(e) => done(&user, &e, false),
        },
        _ => done(&user, "No such player, or no reason given.", false),
    }
}

async fn unban(State(panel): State<Panel>, headers: HeaderMap, Form(f): Form<HashMap<String, String>>) -> Response {
    let Some((user, csrf)) = current(&panel, &headers) else { return login_form("") };
    if f.get("csrf") != Some(&csrf) {
        return (StatusCode::FORBIDDEN, "Bad form token").into_response();
    }
    match db::account_by_name(&panel.db, f.get("player").map(|s| s.trim()).unwrap_or("")) {
        Ok(Some(a)) => match moderation::unban(&panel.db, a.id, &user) {
            Ok(true) => done(&user, &format!("{} is unbanned.", a.username), true),
            Ok(false) => done(&user, "That player was not banned.", false),
            Err(e) => done(&user, &e, false),
        },
        _ => done(&user, "No such player.", false),
    }
}

async fn reports_page(State(panel): State<Panel>, headers: HeaderMap) -> Response {
    let Some((user, csrf)) = current(&panel, &headers) else { return login_form("") };
    let rows: String = moderation::reports(&panel.db, Some("open"))
        .unwrap_or_default()
        .iter()
        .map(|r| {
            format!(
                "<tr><td>{}</td><td>{}</td><td>{}<br><small>{}</small></td><td><form method=\"post\" action=\"/resolve\"><input type=\"hidden\" name=\"csrf\" value=\"{}\"><input type=\"hidden\" name=\"id\" value=\"{}\"><select name=\"status\"><option value=\"actioned\">Actioned</option><option value=\"dismissed\">Dismissed</option></select> <button>Close</button></form></td></tr>",
                esc(&r.reporter),
                esc(&r.target),
                esc(&r.reason),
                esc(&r.detail),
                esc(&csrf),
                r.id
            )
        })
        .collect();
    page("Reports", Some(&user), &format!("<div class=\"card\"><h2>Open reports</h2><table><tr><th>From</th><th>About</th><th>Reason</th><th></th></tr>{rows}</table></div>")).into_response()
}

async fn resolve(State(panel): State<Panel>, headers: HeaderMap, Form(f): Form<HashMap<String, String>>) -> Response {
    let Some((user, csrf)) = current(&panel, &headers) else { return login_form("") };
    if f.get("csrf") != Some(&csrf) {
        return (StatusCode::FORBIDDEN, "Bad form token").into_response();
    }
    let id = f.get("id").and_then(|s| s.parse::<i64>().ok()).unwrap_or(0);
    let status = match f.get("status").map(String::as_str) {
        Some("dismissed") => "dismissed",
        _ => "actioned",
    };
    match moderation::resolve_report(&panel.db, id, status, &user) {
        Ok(true) => done(&user, &format!("Report {id} closed as {status}."), true),
        _ => done(&user, "There is no such open report.", false),
    }
}

async fn flags_page(
    State(panel): State<Panel>,
    headers: HeaderMap,
    axum::extract::Query(q): axum::extract::Query<HashMap<String, String>>,
) -> Response {
    let Some((user, csrf)) = current(&panel, &headers) else { return login_form("") };
    let filter = q.get("q").map(|s| s.trim().to_string()).unwrap_or_default();
    let needle = filter.to_lowercase();
    let note = q
        .get("note")
        .map(|n| format!("<div class=\"card ok\">{}</div>", esc(n)))
        .unwrap_or_default();
    let all_flags = moderation::flags(&panel.db, None).unwrap_or_default();
    let filtered: Vec<_> = all_flags
        .iter()
        .filter(|f| {
            needle.is_empty()
                || f.username.to_lowercase().contains(&needle)
                || f.kind.to_lowercase().contains(&needle)
                || f.detail.to_lowercase().contains(&needle)
        })
        .collect();
    let total = all_flags.len();
    let shown = filtered.len();
    let rows: String = filtered
        .iter()
        .take(250)
        .map(|f| {
            format!(
                "<tr><td><b>{}</b></td><td><span class=\"pill warn\">{}</span></td><td class=\"dim small\">{}</td><td class=\"dim small mono\">{}</td><td style=\"white-space:nowrap\"><form method=\"post\" action=\"/flags/clear\" style=\"display:inline\"><input type=\"hidden\" name=\"csrf\" value=\"{}\"><input type=\"hidden\" name=\"player\" value=\"{}\"><button class=\"ghost sm\" title=\"Clear all flags for this player\">Clear player</button></form> <form method=\"post\" action=\"/flags/delete\" style=\"display:inline\"><input type=\"hidden\" name=\"csrf\" value=\"{}\"><input type=\"hidden\" name=\"id\" value=\"{}\"><button class=\"danger sm\">Delete</button></form></td></tr>",
                esc(&f.username),
                esc(&f.kind),
                esc(&f.detail),
                when(f.created_at),
                esc(&csrf),
                esc(&f.username),
                esc(&csrf),
                f.id
            )
        })
        .collect();
    let table_body = if rows.is_empty() {
        "<tr><td colspan=\"5\" class=\"empty\">No cheat detector flags.</td></tr>".to_string()
    } else {
        rows
    };
    let clear_filter = if filter.is_empty() { "" } else { " <a class=\"btn ghost\" href=\"/flags\">Reset</a>" };
    let clear_all = format!(
        "<form method=\"post\" action=\"/flags/clear\" style=\"margin:0\"><input type=\"hidden\" name=\"csrf\" value=\"{}\"><button class=\"danger sm\" onclick=\"return confirm('Clear ALL {total} cheat detector flags?')\"{}>Clear all flags ({total})</button></form>",
        esc(&csrf),
        if total == 0 { " disabled" } else { "" }
    );
    page_with_csrf(
        "Cheat detector",
        Some(&user),
        Some(&csrf),
        &format!(
            "{note}<div class=\"card\"><div class=\"card-head\"><h2>Cheat detector</h2>{clear_all}</div><p class=\"dim small\">Actions the server refused (unowned items, changed prices, command floods). Enough hard flags in an hour triggers an automatic temporary ban.</p><div class=\"stats\"><div><b style=\"color:var(--bad)\">{total}</b><span>Total flags</span></div><div><b>{shown}</b><span>Matching filter</span></div></div><form method=\"get\" action=\"/flags\" style=\"margin-bottom:12px\"><div class=\"row\"><input name=\"q\" value=\"{}\" placeholder=\"Filter by player, kind, or detail\"><button>Filter</button>{clear_filter}</div></form><div class=\"table-wrap\"><table><thead><tr><th>Player</th><th>Kind</th><th>Detail</th><th>When (UTC)</th><th>Actions</th></tr></thead><tbody>{table_body}</tbody></table></div></div>",
            esc(&filter)
        ),
    )
    .into_response()
}

fn back_to_flags(note: &str) -> Response {
    let enc = |t: &str| {
        t.bytes()
            .map(|b| if b.is_ascii_alphanumeric() || b".-_".contains(&b) { (b as char).to_string() } else { format!("%{b:02X}") })
            .collect::<String>()
    };
    Redirect::to(&format!("/flags?note={}", enc(note))).into_response()
}

async fn flags_clear(State(panel): State<Panel>, headers: HeaderMap, Form(f): Form<HashMap<String, String>>) -> Response {
    let Some((_, csrf)) = current(&panel, &headers) else { return login_form("") };
    if f.get("csrf") != Some(&csrf) {
        return (StatusCode::FORBIDDEN, "Bad form token").into_response();
    }
    let player = f.get("player").map(|s| s.trim()).unwrap_or("");
    let account_id = if player.is_empty() {
        None
    } else {
        match db::account_by_name(&panel.db, player) {
            Ok(Some(a)) => Some(a.id),
            _ => return back_to_flags(&format!("No account named {player}.")),
        }
    };
    match moderation::clear_flags(&panel.db, account_id) {
        Ok(n) if !player.is_empty() => back_to_flags(&format!("Cleared {n} flag(s) for {player}.")),
        Ok(n) => back_to_flags(&format!("Cleared {n} flag(s).")),
        Err(e) => back_to_flags(&e),
    }
}

async fn flags_delete(State(panel): State<Panel>, headers: HeaderMap, Form(f): Form<HashMap<String, String>>) -> Response {
    let Some((_, csrf)) = current(&panel, &headers) else { return login_form("") };
    if f.get("csrf") != Some(&csrf) {
        return (StatusCode::FORBIDDEN, "Bad form token").into_response();
    }
    let id = f.get("id").and_then(|s| s.trim().parse::<i64>().ok()).unwrap_or(0);
    match moderation::delete_flag(&panel.db, id) {
        Ok(true) => back_to_flags(&format!("Deleted flag #{id}.")),
        Ok(false) => back_to_flags(&format!("Flag #{id} was already removed.")),
        Err(e) => back_to_flags(&e),
    }
}

fn back_to_cosmetics(note: &str) -> Response {
    let enc = |t: &str| t.bytes().map(|b| if b.is_ascii_alphanumeric() || b".-_".contains(&b) { (b as char).to_string() } else { format!("%{b:02X}") }).collect::<String>();
    Redirect::to(&format!("/cosmetics?note={}", enc(note))).into_response()
}

fn hidden(csrf: &str, id: i64) -> String {
    format!("<input type=\"hidden\" name=\"csrf\" value=\"{}\"><input type=\"hidden\" name=\"id\" value=\"{id}\">", esc(csrf))
}

fn cosmetic_actions(c: &crate::cosmetics::Custom, csrf: &str) -> String {
    let mut out = String::new();
    let h = hidden(csrf, c.id);
    if c.owner_id.is_some() && c.status != "approved" {
        out.push_str(&format!("<form method=\"post\" action=\"/cosmetics/review\">{h}<input type=\"hidden\" name=\"action\" value=\"approve\"><button class=\"sm\">Approve</button></form>"));
    }
    if c.owner_id.is_some() && c.status != "rejected" {
        out.push_str(&format!("<form method=\"post\" action=\"/cosmetics/review\">{h}<input type=\"hidden\" name=\"action\" value=\"reject\"><input name=\"reason\" placeholder=\"Reason shown to the player\" maxlength=\"200\"><button class=\"danger sm\">Reject</button></form>"));
    }
    if c.owner_id.is_none() {
        out.push_str(&format!("<form method=\"post\" action=\"/cosmetics/grant\">{h}<div class=\"row\"><input name=\"player\" placeholder=\"Player\" required><select name=\"action\"><option value=\"grant\">Grant</option><option value=\"revoke\">Take back</option></select><button class=\"sm\" style=\"flex:0\">Go</button></div></form>"));
        out.push_str(&format!(
            "<form method=\"post\" action=\"/cosmetics/shop\">{h}<div class=\"row\"><label class=\"small\"><input type=\"checkbox\" name=\"in_shop\" style=\"width:auto\"{}> In the shop</label><input name=\"price\" value=\"{}\" placeholder=\"Price\"><button class=\"sm ghost\" style=\"flex:0\">Save</button></div></form>",
            if c.in_shop { " checked" } else { "" },
            c.price
        ));
    }
    out.push_str(&format!("<form method=\"post\" action=\"/cosmetics/delete\">{h}<button class=\"danger sm\">Delete</button></form>"));
    out
}

async fn cosmetics_page(State(panel): State<Panel>, headers: HeaderMap, axum::extract::Query(q): axum::extract::Query<HashMap<String, String>>) -> Response {
    let Some((user, csrf)) = current(&panel, &headers) else { return login_form("") };
    let status = q.get("status").map(String::as_str).filter(|s| ["pending", "approved", "rejected", "all"].contains(s)).unwrap_or("pending");
    let note = q.get("note").map(|n| format!("<div class=\"card ok\">{}</div>", esc(n))).unwrap_or_default();
    let rows: String = crate::cosmetics::list(&panel.db, Some(status))
        .unwrap_or_default()
        .iter()
        .map(|c| {
            let preview = if c.texture_sha.is_some() {
                format!("<img src=\"/cosmetics/img/{}\" width=\"96\" height=\"96\" style=\"image-rendering:pixelated;background:#222\" alt=\"\">", c.id)
            } else {
                "<span class=\"dim small\">no texture</span>".to_string()
            };
            let reason = if c.reason.is_empty() { String::new() } else { format!("<br><span class=\"bad small\">{}</span>", esc(&c.reason)) };
            format!(
                "<tr><td>{preview}</td><td><b>{}</b><br><span class=\"dim small\">#{} {} on {}<br>{} &middot; {} &middot; {}{}</span>{reason}</td><td>{}</td><td>{}</td></tr>",
                esc(&c.name),
                c.id,
                esc(&c.kind),
                esc(&c.base),
                esc(&c.rarity),
                esc(&c.source),
                esc(c.owner.as_deref().unwrap_or("admin item")),
                if c.in_shop { format!(" &middot; in the shop for {}", c.price) } else { String::new() },
                esc(&c.status),
                cosmetic_actions(c, &csrf)
            )
        })
        .collect();
    let filters: String = ["pending", "approved", "rejected", "all"]
        .iter()
        .map(|s| format!("<a class=\"btn {}sm\" href=\"/cosmetics?status={s}\">{s}</a> ", if *s == status { "" } else { "ghost " }))
        .collect();
    let bases: String = crate::cosmetics::free_locker().iter().map(|i| format!("<option value=\"{}\">{}</option>", esc(&i.template), esc(&i.name))).collect();
    let kinds: String = crate::cosmetics::KINDS.iter().map(|k| format!("<option>{}</option>", k.0)).collect();
    let rarities: String = crate::cosmetics::RARITIES.iter().map(|r| format!("<option>{r}</option>")).collect();
    page(
        "Cosmetics",
        Some(&user),
        &format!(
            "{note}<div class=\"card\"><h2>Custom cosmetics</h2><p class=\"dim\">Player skins wait here until you approve them. Approved skins show in the browser version only: the PC builds cannot draw an uploaded texture. On PC an admin item is the base item it points at, granted or sold under the name you give it.</p><p>{filters}</p><table><tr><th></th><th>Item</th><th>Status</th><th></th></tr>{rows}</table></div>\
             <div class=\"card\"><h2>Upload a cosmetic pack</h2><p class=\"dim\">A zip with <code>cosmetic.json</code> and its files: any kind, real assets for the PC game (a <code>.pak</code> cooked for a build), a texture for the browser version, and files for extensions. It is approved when uploaded; give it to players below, or set <code>\"everyone\": true</code>. Every launcher puts the paks for its build in the game before it starts. The format is in <code>docs/cosmetic-packs.md</code>; the kinds this server takes are at <code>api.retrora.org/api/v1/cosmetics/kinds</code>.</p><form method=\"post\" action=\"/cosmetics/pack\" enctype=\"multipart/form-data\"><input type=\"hidden\" name=\"csrf\" value=\"{csrf_pack}\"><div class=\"row\"><input type=\"file\" name=\"pack\" accept=\".zip,application/zip\" required><button>Upload</button></div></form></div>
             <div class=\"card\"><h2>Make an item</h2><form method=\"post\" action=\"/cosmetics/create\" enctype=\"multipart/form-data\"><input type=\"hidden\" name=\"csrf\" value=\"{}\"><div class=\"row\"><select name=\"kind\">{kinds}</select><input name=\"base\" list=\"bases\" placeholder=\"Base template id, for example AthenaCharacter:CID_028_Athena_Commando_F\" required><datalist id=\"bases\">{bases}</datalist></div><div class=\"row\" style=\"margin-top:10px\"><input name=\"name\" maxlength=\"40\" placeholder=\"Name\" required><select name=\"rarity\">{rarities}</select></div><p><textarea name=\"description\" rows=\"2\" maxlength=\"200\" placeholder=\"Description\"></textarea></p><div class=\"row\"><label class=\"small\"><input type=\"checkbox\" name=\"in_shop\" style=\"width:auto\"> Put it in the shop</label><input name=\"price\" placeholder=\"Price in V-Bucks\" value=\"0\"><input type=\"file\" name=\"file\" accept=\"image/png\"></div><p class=\"dim small\">The texture is optional: a PNG, up to 1 MB, a power of two on each side up to 1024. It is only drawn in the browser version.</p><p><button>Create</button></p></form></div>",
            esc(&csrf),
            csrf_pack = esc(&csrf)
        ),
    )
    .into_response()
}

async fn cosmetics_img(State(panel): State<Panel>, headers: HeaderMap, axum::extract::Path(id): axum::extract::Path<i64>) -> Response {
    if current(&panel, &headers).is_none() {
        return StatusCode::NOT_FOUND.into_response();
    }
    match crate::cosmetics::by_id(&panel.db, id).ok().flatten().and_then(|c| crate::cosmetics::texture_bytes(&panel.data_dir, &c)) {
        Some(bytes) => (StatusCode::OK, [(header::CONTENT_TYPE, "image/png"), (header::CACHE_CONTROL, "private, no-store"), (header::X_CONTENT_TYPE_OPTIONS, "nosniff")], bytes).into_response(),
        None => StatusCode::NOT_FOUND.into_response(),
    }
}

fn checked_form(panel: &Panel, headers: &HeaderMap, f: &HashMap<String, String>) -> Result<(String, i64), Response> {
    let Some((user, csrf)) = current(panel, headers) else { return Err(login_form("")) };
    if f.get("csrf") != Some(&csrf) {
        return Err((StatusCode::FORBIDDEN, "Bad form token").into_response());
    }
    Ok((user, f.get("id").and_then(|s| s.trim().parse::<i64>().ok()).unwrap_or(0)))
}

async fn cosmetics_review(State(panel): State<Panel>, headers: HeaderMap, Form(f): Form<HashMap<String, String>>) -> Response {
    let (user, id) = match checked_form(&panel, &headers, &f) {
        Ok(v) => v,
        Err(r) => return r,
    };
    let approve = f.get("action").map(String::as_str) == Some("approve");
    let reason = f.get("reason").map(|s| s.trim()).unwrap_or("");
    match crate::cosmetics::review(&panel.db, id, approve, &user, reason) {
        Ok(true) => back_to_cosmetics(&format!("Item {id} {}.", if approve { "approved" } else { "rejected" })),
        Ok(false) => back_to_cosmetics("Nothing changed: that item is not a player upload in that state."),
        Err(e) => back_to_cosmetics(&e),
    }
}

async fn cosmetics_grant(State(panel): State<Panel>, headers: HeaderMap, Form(f): Form<HashMap<String, String>>) -> Response {
    let (user, id) = match checked_form(&panel, &headers, &f) {
        Ok(v) => v,
        Err(r) => return r,
    };
    let player = f.get("player").map(|s| s.trim()).unwrap_or("");
    let Ok(Some(account)) = db::account_by_name(&panel.db, db::username_from_login(player)) else {
        return back_to_cosmetics("No such player.");
    };
    let outcome = if f.get("action").map(String::as_str) == Some("revoke") {
        crate::cosmetics::revoke(&panel.db, id, account.id).map(|done| if done { format!("Took item {id} back from {}.", account.username) } else { format!("{} did not have item {id}.", account.username) })
    } else {
        crate::cosmetics::grant(&panel.db, id, account.id, &user).map(|added| if added { format!("Gave item {id} to {}.", account.username) } else { format!("{} already has item {id}.", account.username) })
    };
    back_to_cosmetics(&outcome.unwrap_or_else(|e| e))
}

async fn cosmetics_shop(State(panel): State<Panel>, headers: HeaderMap, Form(f): Form<HashMap<String, String>>) -> Response {
    let (_, id) = match checked_form(&panel, &headers, &f) {
        Ok(v) => v,
        Err(r) => return r,
    };
    let in_shop = f.contains_key("in_shop");
    let Some(price) = f.get("price").and_then(|p| p.trim().parse::<i64>().ok()) else {
        return back_to_cosmetics("The price must be a number.");
    };
    match crate::cosmetics::set_shop(&panel.db, id, in_shop, price) {
        Ok(true) => back_to_cosmetics(&format!("Item {id} is {} the shop.", if in_shop { "in" } else { "out of" })),
        Ok(false) => back_to_cosmetics("Only items made by an admin can be put in the shop."),
        Err(e) => back_to_cosmetics(&e),
    }
}

async fn cosmetics_delete(State(panel): State<Panel>, headers: HeaderMap, Form(f): Form<HashMap<String, String>>) -> Response {
    let (_, id) = match checked_form(&panel, &headers, &f) {
        Ok(v) => v,
        Err(r) => return r,
    };
    match crate::cosmetics::remove(&panel.db, &panel.data_dir, id) {
        Ok(true) => back_to_cosmetics(&format!("Item {id} deleted.")),
        Ok(false) => back_to_cosmetics("There is no such item."),
        Err(e) => back_to_cosmetics(&e),
    }
}

/// A cosmetic pack (`cosmetic_packs.rs`): the form's token first, then the zip, saved to disk as it arrives.
async fn cosmetics_pack(State(panel): State<Panel>, headers: HeaderMap, mut form: axum::extract::Multipart) -> Response {
    use std::io::Write;
    let Some((_user, csrf)) = current(&panel, &headers) else { return login_form("") };
    let mut token = String::new();
    let mut saved: Option<std::path::PathBuf> = None;
    let dir = panel.data_dir.join("cosmetics");
    while let Ok(Some(mut field)) = form.next_field().await {
        match field.name() {
            Some("csrf") => token = field.text().await.unwrap_or_default(),
            Some("pack") if token == csrf => {
                let _ = std::fs::create_dir_all(&dir);
                let path = dir.join(format!(".pack-upload-{}.zip", token_suffix()));
                let Ok(mut out) = std::fs::File::create(&path) else { return back_to_cosmetics("Could not save the upload.") };
                while let Ok(Some(chunk)) = field.chunk().await {
                    if out.write_all(&chunk).is_err() {
                        let _ = std::fs::remove_file(&path);
                        return back_to_cosmetics("Could not save the upload.");
                    }
                }
                saved = Some(path);
            }
            _ => {}
        }
    }
    if token != csrf {
        return (StatusCode::FORBIDDEN, "Bad form token").into_response();
    }
    let Some(path) = saved else { return back_to_cosmetics("Choose a pack (.zip) to upload.") };
    let (db, data, zip) = (panel.db.clone(), panel.data_dir.clone(), path.clone());
    let result = tokio::task::spawn_blocking(move || crate::cosmetic_packs::import(&db, &data, &zip)).await.unwrap_or_else(|e| Err(e.to_string()));
    let _ = std::fs::remove_file(&path);
    match result {
        Ok(id) => back_to_cosmetics(&format!("Pack imported as item {id}.")),
        Err(error) => back_to_cosmetics(&format!("The pack was not imported: {error}")),
    }
}

/// A short random suffix for a temporary file.
fn token_suffix() -> String {
    token().chars().take(16).collect()
}

async fn cosmetics_create(State(panel): State<Panel>, headers: HeaderMap, mut form: axum::extract::Multipart) -> Response {
    let Some((user, csrf)) = current(&panel, &headers) else { return login_form("") };
    let mut fields: HashMap<String, String> = HashMap::new();
    let mut file: Vec<u8> = Vec::new();
    while let Ok(Some(field)) = form.next_field().await {
        let name = field.name().unwrap_or("").to_string();
        if name == "file" {
            file = field.bytes().await.map(|b| b.to_vec()).unwrap_or_default();
        } else {
            fields.insert(name, field.text().await.unwrap_or_default());
        }
    }
    if fields.get("csrf") != Some(&csrf) {
        return (StatusCode::FORBIDDEN, "Bad form token").into_response();
    }
    let text = |k: &str| fields.get(k).cloned().unwrap_or_default();
    let body = crate::cosmetics::CreateBody {
        kind: text("kind"),
        base: text("base"),
        name: text("name"),
        description: text("description"),
        rarity: text("rarity"),
        png_base64: None,
        in_shop: fields.contains_key("in_shop"),
        price: text("price").trim().parse().unwrap_or(0),
    };
    let item = crate::cosmetics::admin_item(&body).and_then(|mut item| {
        if !file.is_empty() {
            item.png = Some(crate::cosmetics::validate_png(&file)?);
        }
        Ok(item)
    });
    match item.and_then(|item| crate::cosmetics::insert(&panel.db, &panel.data_dir, item)) {
        Ok(id) => {
            tracing::info!(admin = %user, id, "created custom cosmetic");
            back_to_cosmetics(&format!("Created item {id}. Grant it to players or put it in the shop below."))
        }
        Err(e) => back_to_cosmetics(&e),
    }
}

fn parse_bot_form(form: &HashMap<String, String>) -> Result<crate::gameplay::BotSettings, &'static str> {
    let enabled = match form.get("enabled").map(String::as_str) {
        Some("on") => true,
        Some("off") => false,
        _ => return Err("Choose whether bots are on or off."),
    };
    let count = form.get("count").and_then(|value| value.parse::<u32>().ok()).filter(|count| (1..=crate::gameplay::MAX_BOTS).contains(count)).ok_or("Choose between 1 and 99 bots.")?;
    let difficulty = match form.get("difficulty").map(String::as_str) {
        Some("0") => crate::gameplay::Difficulty::Easy,
        Some("1") => crate::gameplay::Difficulty::Normal,
        Some("2") => crate::gameplay::Difficulty::Hard,
        Some("3") => crate::gameplay::Difficulty::FncPro,
        Some("4") => crate::gameplay::Difficulty::Mixed,
        _ => return Err("Choose Easy, Normal, Hard, FNC Pro or Mixed difficulty."),
    };
    Ok(crate::gameplay::BotSettings { enabled, count, difficulty })
}

async fn bots_page(State(panel): State<Panel>, headers: HeaderMap) -> Response {
    let Some((user, csrf)) = current(&panel, &headers) else { return login_form("") };
    let settings = std::fs::read_to_string(panel.data_dir.join("server-bots.json")).ok().map(|text| crate::gameplay::parse_bots(&text)).unwrap_or(crate::gameplay::BotSettings { enabled: true, count: 24, difficulty: crate::gameplay::Difficulty::Normal });
    let level = match settings.difficulty { crate::gameplay::Difficulty::Easy => 0, crate::gameplay::Difficulty::Normal | crate::gameplay::Difficulty::Phantom => 1, crate::gameplay::Difficulty::NormalPro => 2, crate::gameplay::Difficulty::Hard => 3, crate::gameplay::Difficulty::FncPro => 4, crate::gameplay::Difficulty::Mixed => 5 };
    let label = ["Easy", "Normal", "Normal Pro", "Hard", "FNC Pro", "Mixed"][level];
    let body = format!(r#"<h1>Bots</h1><p>Bot limits and default difficulty for new matches. Players can choose their difficulty in Fortnite settings. Real players take priority over bots in shared online matches. Slots refill during warmup; eliminated bots stay eliminated once the match starts.</p><form method="post" action="/bots" class="card"><input type="hidden" name="csrf" value="{}"><label>Bots<select name="enabled"><option value="on"{}>On</option><option value="off"{}>Off</option></select></label><label>Maximum bots<input name="count" type="number" min="1" max="99" value="{}" required></label><label>Difficulty: <output id="bot-difficulty">{label}</output><input name="difficulty" type="range" min="0" max="5" step="1" value="{level}" oninput="document.getElementById('bot-difficulty').textContent=['Easy','Normal','Normal Pro','Hard','FNC Pro','Mixed'][this.value]"></label><p>Higher difficulty improves bot aim, reaction speed and awareness.</p><button>Save for new matches</button></form>"#, esc(&csrf), if settings.enabled { " selected" } else { "" }, if settings.enabled { "" } else { " selected" }, settings.count);
    page("Bots", Some(&user), &body).into_response()
}

async fn bots_save(State(panel): State<Panel>, headers: HeaderMap, Form(form): Form<HashMap<String, String>>) -> Response {
    let Some((user, csrf)) = current(&panel, &headers) else { return login_form("") };
    if form.get("csrf") != Some(&csrf) {
        return (StatusCode::FORBIDDEN, "Bad form token").into_response();
    }
    let settings = match parse_bot_form(&form) {
        Ok(settings) => settings,
        Err(error) => return (StatusCode::BAD_REQUEST, page("Bots", Some(&user), &format!("<p>{}</p><a href='/bots'>Back to bots</a>", esc(error)))).into_response(),
    };
    let difficulty = settings.difficulty.word();
    let document = serde_json::json!({ "enabled": settings.enabled, "count": settings.count, "difficulty": difficulty });
    let destination = panel.data_dir.join("server-bots.json");
    let pending = panel.data_dir.join(format!(".server-bots-{}.json", token()));
    let saved = std::fs::write(&pending, document.to_string()).and_then(|_| std::fs::rename(&pending, &destination));
    if let Err(error) = saved {
        let _ = std::fs::remove_file(&pending);
        return (StatusCode::INTERNAL_SERVER_ERROR, page("Bots", Some(&user), &format!("<p>Could not save bot settings: {}</p>", esc(&error.to_string())))).into_response();
    }
    Redirect::to("/bots").into_response()
}

fn season_studio_html(csrf: &str, current: Option<&crate::custom_season::CustomSeason>, editor_text: &str, notice: Option<(&str, bool)>) -> String {
    let status = match current {
        Some(s) => format!(
            "<div class=\"card\" style=\"border-color:rgba(52,211,153,.35)\"><h2>Active Custom Season: {}</h2><p class=\"dim\">{} &middot; ID <code>{}</code> &middot; v{} &middot; Base build <b>{}</b> &middot; {} &rarr; {} &middot; {} mirror(s), {} Battle Pass reward(s), {} mode(s), {} creator code(s).</p><form method=\"post\" action=\"/season/clear\" style=\"margin-top:10px\"><input type=\"hidden\" name=\"csrf\" value=\"{}\"><button class=\"danger sm\" type=\"submit\">Revert to stock season</button></form></div>",
            esc(&s.display_name),
            esc(&s.tagline),
            esc(&s.season_id),
            esc(&s.version),
            esc(&s.base_build),
            esc(&s.start_date),
            esc(&s.end_date),
            s.mirrors.len(),
            s.battle_pass.rewards.len(),
            s.modes.len(),
            s.creator_codes.len(),
            esc(csrf),
        ),
        None => "<div class=\"card\"><h2>Stock Season Active</h2><p class=\"dim\">No custom <code>custom-season.json</code> is active. Edit the starter template below and click <b>Validate &amp; Activate</b>.</p></div>".to_string(),
    };
    let banner = match notice {
        Some((msg, true)) => format!("<div class=\"card\" style=\"border-color:rgba(52,211,153,.45);color:#86efac\">{}</div>", esc(msg)),
        Some((msg, false)) => format!("<div class=\"card\" style=\"border-color:rgba(248,113,113,.5);color:#fca5a5\">{}</div>", esc(msg)),
        None => String::new(),
    };
    format!(
        "<h1>Season Studio</h1><p class=\"dim\">Design and activate a custom Retrora season (<code>v1.0.15</code> schema). Changes are validated strictly (safe <code>https://</code> mirrors, 64-hex SHA-256, tier bounds, boss/bot presets) and served live at <code>/api/v1/season/active</code>.</p>{banner}{status}<form method=\"post\" action=\"/season\" class=\"card\"><input type=\"hidden\" name=\"csrf\" value=\"{}\"><label>custom-season.json<textarea name=\"manifest\" rows=\"24\" style=\"font-family:ui-monospace,Consolas,monospace;font-size:12px;width:100%\">{}</textarea></label><div class=\"row\" style=\"margin-top:10px\"><button type=\"submit\">Validate &amp; Activate Season</button></div></form>",
        esc(csrf),
        esc(editor_text),
    )
}

async fn season_page(State(panel): State<Panel>, headers: HeaderMap) -> Response {
    let Some((user, csrf)) = current(&panel, &headers) else { return login_form("") };
    let active = crate::custom_season::active(&panel.data_dir);
    let text = std::fs::read_to_string(panel.data_dir.join(crate::custom_season::FILE_NAME))
        .unwrap_or_else(|_| include_str!("../../data/custom-season.example.json").to_string());
    page("Season Studio", Some(&user), &season_studio_html(&csrf, active.as_ref(), &text, None)).into_response()
}

async fn season_save(State(panel): State<Panel>, headers: HeaderMap, Form(form): Form<HashMap<String, String>>) -> Response {
    let Some((user, csrf)) = current(&panel, &headers) else { return login_form("") };
    if form.get("csrf") != Some(&csrf) {
        return (StatusCode::FORBIDDEN, "Bad form token").into_response();
    }
    let raw = form.get("manifest").map(String::as_str).unwrap_or("");
    match crate::custom_season::save(&panel.data_dir, raw) {
        Ok(season) => {
            let pretty = serde_json::to_string_pretty(&season).unwrap_or_else(|_| raw.to_string());
            page(
                "Season Studio",
                Some(&user),
                &season_studio_html(&csrf, Some(&season), &pretty, Some((&format!("Activated custom season '{}'.", season.display_name), true))),
            )
            .into_response()
        }
        Err(err) => {
            let active = crate::custom_season::active(&panel.data_dir);
            (
                StatusCode::BAD_REQUEST,
                page("Season Studio", Some(&user), &season_studio_html(&csrf, active.as_ref(), raw, Some((&err, false)))),
            )
                .into_response()
        }
    }
}

async fn season_clear(State(panel): State<Panel>, headers: HeaderMap, Form(form): Form<HashMap<String, String>>) -> Response {
    let Some((user, csrf)) = current(&panel, &headers) else { return login_form("") };
    if form.get("csrf") != Some(&csrf) {
        return (StatusCode::FORBIDDEN, "Bad form token").into_response();
    }
    let (notice_msg, notice_ok) = match crate::custom_season::clear(&panel.data_dir) {
        Ok(()) => ("Reverted to stock season.".to_string(), true),
        Err(e) => (e, false),
    };
    let text = include_str!("../../data/custom-season.example.json");
    let active = crate::custom_season::active(&panel.data_dir);
    page("Season Studio", Some(&user), &season_studio_html(&csrf, active.as_ref(), text, Some((&notice_msg, notice_ok)))).into_response()
}

async fn api_season_active(State(panel): State<Panel>) -> Response {
    match crate::custom_season::active(&panel.data_dir) {
        Some(season) => axum::Json(serde_json::json!({ "active": true, "season": season })).into_response(),
        None => axum::Json(serde_json::json!({ "active": false })).into_response(),
    }
}

async fn api_season_save(State(panel): State<Panel>, headers: HeaderMap, body: String) -> Response {
    if let Err(resp) = bearer_admin(&panel, &headers) {
        return resp;
    }
    match crate::custom_season::save(&panel.data_dir, &body) {
        Ok(season) => axum::Json(serde_json::json!({ "ok": true, "season": season })).into_response(),
        Err(err) => crate::api::problem(StatusCode::BAD_REQUEST, "invalid_season", &err),
    }
}

async fn api_season_clear(State(panel): State<Panel>, headers: HeaderMap) -> Response {
    if let Err(resp) = bearer_admin(&panel, &headers) {
        return resp;
    }
    match crate::custom_season::clear(&panel.data_dir) {
        Ok(()) => axum::Json(serde_json::json!({ "ok": true, "active": false })).into_response(),
        Err(err) => crate::api::problem(StatusCode::INTERNAL_SERVER_ERROR, "season_clear", &err),
    }
}

/// The in-game admin panel's key, for every client with a keyboard (the Windows game and the browser game).
async fn game_page(State(panel): State<Panel>, headers: HeaderMap) -> Response {
    let Some((user, csrf)) = current(&panel, &headers) else { return login_form("") };
    let chosen = crate::client_settings::admin_key(&panel.data_dir);
    let options: String = crate::client_settings::ADMIN_KEYS
        .iter()
        .map(|(name, _, _)| format!("<option value=\"{0}\"{1}>{0}</option>", esc(name), if *name == chosen { " selected" } else { "" }))
        .collect();
    let body = format!(
        r#"<h1>In-game admin panel</h1><p>Admins open the admin panel in a match with this key, in the Windows game and in the browser game (anywhere with a keyboard). Players who are not admins keep the key for the game. Avoid F1 to F5: they are the building pieces. Launchers and the browser game pick a change up on their next start.</p><form method="post" action="/game" class="card"><input type="hidden" name="csrf" value="{}"><label>Open the admin panel with<select name="admin_panel_key">{options}</select></label><button>Save</button></form>"#,
        esc(&csrf)
    );
    page("In-game admin panel", Some(&user), &body).into_response()
}

async fn game_save(State(panel): State<Panel>, headers: HeaderMap, Form(form): Form<HashMap<String, String>>) -> Response {
    let Some((user, csrf)) = current(&panel, &headers) else { return login_form("") };
    if form.get("csrf") != Some(&csrf) {
        return (StatusCode::FORBIDDEN, "Bad form token").into_response();
    }
    match crate::client_settings::set_admin_key(&panel.data_dir, form.get("admin_panel_key").map(String::as_str).unwrap_or("")) {
        Ok(()) => Redirect::to("/game").into_response(),
        Err(error) => (StatusCode::BAD_REQUEST, page("In-game admin panel", Some(&user), &format!("<p>{}</p><a href='/game'>Back</a>", esc(&error)))).into_response(),
    }
}

// ---- Remote control (`remote_config`): status, messages, shop, battle pass, hotfixes, launcher ----------------------------------

/// A shop list as the page edits it: one entry per line, the item, its price and its name separated by commas.
fn shop_lines(entries: &[crate::remote_config::ShopEntry]) -> String {
    entries
        .iter()
        .map(|e| match (&e.price, &e.name) {
            (Some(p), Some(n)) => format!("{}, {p}, {n}", e.item),
            (Some(p), None) => format!("{}, {p}", e.item),
            (None, Some(n)) => format!("{}, , {n}", e.item),
            (None, None) => e.item.clone(),
        })
        .collect::<Vec<_>>()
        .join("\n")
}

fn parse_shop_lines(text: &str) -> Result<Vec<serde_json::Value>, String> {
    text.lines()
        .map(str::trim)
        .filter(|l| !l.is_empty())
        .map(|line| {
            let mut parts = line.splitn(3, ',').map(str::trim);
            let item = parts.next().unwrap_or("").to_string();
            let price = match parts.next().filter(|p| !p.is_empty()) {
                Some(p) => Some(p.parse::<i64>().map_err(|_| format!("\"{line}\": the price is not a number."))?),
                None => None,
            };
            let name = parts.next().filter(|n| !n.is_empty()).map(str::to_string);
            Ok(serde_json::json!({ "item": item, "price": price, "name": name }))
        })
        .collect()
}

/// The battle pass rewards as the page edits them: the tier, the item's template id, and "paid".
fn pass_lines(rewards: &[crate::remote_config::PassReward]) -> String {
    rewards.iter().map(|r| format!("{}, {}{}", r.tier, r.item, if r.paid { ", paid" } else { "" })).collect::<Vec<_>>().join("\n")
}

fn parse_pass_lines(text: &str) -> Result<Vec<serde_json::Value>, String> {
    text.lines()
        .map(str::trim)
        .filter(|l| !l.is_empty())
        .map(|line| {
            let parts: Vec<&str> = line.split(',').map(str::trim).collect();
            let tier = parts.first().and_then(|t| t.parse::<i64>().ok()).ok_or_else(|| format!("\"{line}\": start with the tier, a number."))?;
            let item = parts.get(1).copied().unwrap_or("").to_string();
            let paid = parts.get(2).is_some_and(|p| p.eq_ignore_ascii_case("paid"));
            Ok(serde_json::json!({ "tier": tier, "item": item, "paid": paid }))
        })
        .collect()
}

async fn remote_page(State(panel): State<Panel>, headers: HeaderMap) -> Response {
    let Some((user, csrf)) = current(&panel, &headers) else { return login_form("") };
    remote_view(&user, &csrf, &crate::remote_config::load(&panel.data_dir), "").into_response()
}

fn remote_view(user: &str, csrf: &str, c: &crate::remote_config::RemoteConfig, note: &str) -> Html<String> {
    let checked = |on: bool| if on { " checked" } else { "" };
    let form = |section: &str, title: &str, help: &str, fields: String| {
        format!(
            "<form method=\"post\" action=\"/remote\" class=\"card\"><h2>{title}</h2><p>{help}</p><input type=\"hidden\" name=\"csrf\" value=\"{}\"><input type=\"hidden\" name=\"section\" value=\"{section}\">{fields}<button>Save</button></form>",
            esc(csrf)
        )
    };
    let text = |name: &str, label: &str, value: &str| format!("<label>{label}<input name=\"{name}\" value=\"{}\"></label>", esc(value));
    let area = |name: &str, label: &str, value: &str, rows: u32| format!("<label>{label}<textarea name=\"{name}\" rows=\"{rows}\" style=\"width:100%\">{}</textarea></label>", esc(value));
    let mut body = String::from("<h1>Remote control</h1><p>Everything here is live on every Retrora server as soon as it is saved: no new build, no restart. Players see a change on their next sign-in (the shop on its next refresh). News has its own page (<a href=\"/news\">News</a>), and custom skins and other cosmetics are uploaded and put in the shop on <a href=\"/cosmetics\">Cosmetics</a>.</p>");
    if !note.is_empty() {
        body.push_str(&format!("<p class=\"bad\">{}</p>", esc(note)));
    }
    body.push_str(&form(
        "status",
        "Service status",
        "Maintenance: the game says the servers are down (with your message) and Play is closed. Admins still get in unless that is ticked too.",
        format!(
            "<label><input type=\"checkbox\" name=\"maintenance\"{}> Down for maintenance</label>{}<label><input type=\"checkbox\" name=\"lock_admins\"{}> Keep admins out too</label>",
            checked(c.status.maintenance),
            area("message", "Message", &c.status.message, 2),
            checked(c.status.lock_admins)
        ),
    ));
    body.push_str(&form(
        "messages",
        "Messages",
        "What the game says. Leave a field empty for the built-in text.",
        [
            text("login_title", "Sign-in message title", &c.messages.login_title),
            area("login_body", "Sign-in message", &c.messages.login_body, 3),
            text("emergency_title", "Emergency notice title", &c.messages.emergency_title),
            area("emergency_body", "Emergency notice (newer builds show it in the lobby; 1.8.1 does not)", &c.messages.emergency_body, 2),
            text("matchmaking_closed", "When Play is closed", &c.messages.matchmaking_closed),
            text("no_game_server", "Save the World: no game server", &c.messages.no_game_server),
        ]
        .concat(),
    ));
    body.push_str(&form(
        "shop",
        "Item shop",
        "One item per line: the item, then optionally its price in V-Bucks and the name on the card, separated by commas. The item is an id from any season (CID_028_Athena_Commando_F) or a full template id (AthenaCharacter:CID_..., also for a custom skin). Weekly items are the big cards.",
        format!(
            "<label>These items<select name=\"mode\"><option value=\"add\"{}>go beside the day's rotation</option><option value=\"replace\"{}>replace the rotation</option></select></label>{}{}",
            if c.shop.mode == crate::remote_config::ShopMode::Add { " selected" } else { "" },
            if c.shop.mode == crate::remote_config::ShopMode::Replace { " selected" } else { "" },
            area("weekly", "Weekly items", &shop_lines(&c.shop.weekly), 3),
            area("daily", "Daily items", &shop_lines(&c.shop.daily), 5)
        ),
    ));
    body.push_str(&form(
        "battle_pass",
        "Battle pass rewards",
        "One reward per line: the tier (1-100), the item's template id, and \"paid\" for a reward only pass owners get. A reward lands in the Locker once the player's pass reaches its tier. The 1.8.1 pass screen still shows the season's own rewards.",
        area("rewards", "Rewards", &pass_lines(&c.battle_pass.rewards), 6),
    ));
    body.push_str(&form(
        "hotfix",
        "Hotfixes",
        "Lines added to the end of the config files the game downloads at sign-in (with their [Section] headers).",
        [area("game_ini", "DefaultGame.ini", &c.hotfix.game_ini, 5), area("engine_ini", "DefaultEngine.ini", &c.hotfix.engine_ini, 5)].concat(),
    ));
    body.push_str(&form(
        "launcher",
        "Launcher",
        "Every installed launcher checks this when it starts. Pausing holds them all on the version they have; another file list (an https:// address of an earlier version's latest.json) rolls them back. New versions are still published with tools/publish-update.ps1.",
        format!(
            "<label><input type=\"checkbox\" name=\"updates_paused\"{}> Pause updates</label>{}{}",
            checked(c.launcher.updates_paused),
            text("manifest_url", "Use this file list instead", &c.launcher.manifest_url),
            area("notice", "Notice every launcher shows", &c.launcher.notice, 2)
        ),
    ));
    page("Remote control", Some(user), &body)
}

/// One section of the remote config, from its form.
fn remote_section_value(section: &str, form: &HashMap<String, String>) -> Result<serde_json::Value, String> {
    let get = |name: &str| form.get(name).cloned().unwrap_or_default();
    let on = |name: &str| form.get(name).is_some_and(|v| v == "on");
    Ok(match section {
        "status" => serde_json::json!({ "maintenance": on("maintenance"), "message": get("message").trim(), "lock_admins": on("lock_admins") }),
        "messages" => serde_json::json!({
            "login_title": get("login_title").trim(), "login_body": get("login_body").trim(),
            "emergency_title": get("emergency_title").trim(), "emergency_body": get("emergency_body").trim(),
            "matchmaking_closed": get("matchmaking_closed").trim(), "no_game_server": get("no_game_server").trim(),
        }),
        "shop" => serde_json::json!({ "mode": get("mode"), "weekly": parse_shop_lines(&get("weekly"))?, "daily": parse_shop_lines(&get("daily"))? }),
        "battle_pass" => serde_json::json!({ "rewards": parse_pass_lines(&get("rewards"))? }),
        "hotfix" => serde_json::json!({ "game_ini": get("game_ini"), "engine_ini": get("engine_ini") }),
        "launcher" => serde_json::json!({ "updates_paused": on("updates_paused"), "manifest_url": get("manifest_url").trim(), "notice": get("notice").trim() }),
        _ => return Err(format!("There is no section called {section}.")),
    })
}

async fn remote_save(State(panel): State<Panel>, headers: HeaderMap, Form(form): Form<HashMap<String, String>>) -> Response {
    let Some((user, csrf)) = current(&panel, &headers) else { return login_form("") };
    if form.get("csrf") != Some(&csrf) {
        return (StatusCode::FORBIDDEN, "Bad form token").into_response();
    }
    let section = form.get("section").cloned().unwrap_or_default();
    match remote_section_value(&section, &form).and_then(|value| crate::remote_config::set_section(&panel.data_dir, &section, value)) {
        Ok(_) => {
            println!("[admin-web] {user} changed the remote config's {section}");
            Redirect::to("/remote").into_response()
        }
        Err(error) => (StatusCode::BAD_REQUEST, remote_view(&user, &csrf, &crate::remote_config::load(&panel.data_dir), &error)).into_response(),
    }
}

fn bearer_admin(panel: &Panel, headers: &HeaderMap) -> Result<String, Response> {
    let token = headers
        .get(header::AUTHORIZATION)
        .and_then(|v| v.to_str().ok())
        .and_then(|s| s.strip_prefix("Bearer ").or_else(|| s.strip_prefix("bearer ")))
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .ok_or_else(|| crate::api::problem(StatusCode::UNAUTHORIZED, "unauthorized", "Missing bearer token."))?;
    let keys = crate::auth::Keys::load(&panel.data_dir.join("signing.key"))
        .map_err(|e| crate::api::problem(StatusCode::INTERNAL_SERVER_ERROR, "keys", &e))?;
    let account = keys
        .verify(&panel.db, token)
        .map_err(|e| crate::api::problem(StatusCode::UNAUTHORIZED, "unauthorized", &e))?;
    if account.is_admin || db::is_owner(&account.username) {
        Ok(account.username)
    } else {
        Err(crate::api::problem(StatusCode::FORBIDDEN, "admin", "Only an admin can do that."))
    }
}

#[derive(Deserialize, Default)]
struct ApiClearFlagsBody {
    target: Option<String>,
}

async fn api_flags_clear(
    State(panel): State<Panel>,
    headers: HeaderMap,
    body: Option<axum::Json<ApiClearFlagsBody>>,
) -> Response {
    if let Err(resp) = bearer_admin(&panel, &headers) {
        return resp;
    }
    let target = body.and_then(|axum::Json(b)| b.target).filter(|t| !t.trim().is_empty());
    let account_id = match target.as_deref() {
        Some(name) => match db::account_by_name(&panel.db, db::username_from_login(name.trim())) {
            Ok(Some(a)) => Some(a.id),
            Ok(None) => return crate::api::problem(StatusCode::NOT_FOUND, "not_found", "No account with that name."),
            Err(e) => return crate::api::problem(StatusCode::INTERNAL_SERVER_ERROR, "database", &e),
        },
        None => None,
    };
    match moderation::clear_flags(&panel.db, account_id) {
        Ok(cleared) => axum::Json(serde_json::json!({ "ok": true, "cleared": cleared })).into_response(),
        Err(e) => crate::api::problem(StatusCode::INTERNAL_SERVER_ERROR, "database", &e),
    }
}

async fn api_flag_delete(
    State(panel): State<Panel>,
    headers: HeaderMap,
    axum::extract::Path(id): axum::extract::Path<i64>,
) -> Response {
    if let Err(resp) = bearer_admin(&panel, &headers) {
        return resp;
    }
    match moderation::delete_flag(&panel.db, id) {
        Ok(true) => axum::Json(serde_json::json!({ "ok": true, "deleted": id })).into_response(),
        Ok(false) => crate::api::problem(StatusCode::NOT_FOUND, "not_found", "No flag with that id."),
        Err(e) => crate::api::problem(StatusCode::INTERNAL_SERVER_ERROR, "database", &e),
    }
}

fn mod_id_sets(db: &db::Db) -> (std::collections::HashSet<i64>, std::collections::HashSet<i64>, std::collections::HashSet<i64>, std::collections::HashSet<i64>) {
    (
        moderation::list_bans(db, true).unwrap_or_default().into_iter().map(|b| b.account_id).collect(),
        moderation::list_mutes(db).unwrap_or_default().into_iter().map(|m| m.account_id).collect(),
        moderation::list_voice_bans(db).unwrap_or_default().into_iter().map(|v| v.account_id).collect(),
        moderation::list_restricts(db).unwrap_or_default().into_iter().map(|r| r.account_id).collect(),
    )
}

async fn api_accounts_list(
    State(panel): State<Panel>,
    headers: HeaderMap,
    axum::extract::Query(q): axum::extract::Query<HashMap<String, String>>,
) -> Response {
    if let Err(resp) = bearer_admin(&panel, &headers) {
        return resp;
    }
    let needle = q.get("q").map(|s| s.trim().to_lowercase()).unwrap_or_default();
    let list = match db::all_accounts(&panel.db) {
        Ok(l) => l,
        Err(e) => return crate::api::problem(StatusCode::INTERNAL_SERVER_ERROR, "database", &e),
    };
    let (banned, muted, voice, restricted) = mod_id_sets(&panel.db);
    let rows: Vec<_> = list
        .iter()
        .filter(|a| needle.is_empty() || a.username.to_lowercase().contains(&needle))
        .map(|a| {
            serde_json::json!({
                "id": a.id,
                "username": a.username,
                "is_admin": a.is_admin || db::is_owner(&a.username),
                "created_at": a.created_at,
                "profiles": a.profiles,
                "signup_platform": if a.signup_platform.is_empty() { "Unknown" } else { &a.signup_platform },
                "banned": banned.contains(&a.id),
                "muted": muted.contains(&a.id),
                "voice_banned": voice.contains(&a.id),
                "restricted": restricted.contains(&a.id),
            })
        })
        .collect();
    axum::Json(rows).into_response()
}

async fn api_account_delete(
    State(panel): State<Panel>,
    headers: HeaderMap,
    axum::extract::Path(target): axum::extract::Path<String>,
) -> Response {
    let admin = match bearer_admin(&panel, &headers) {
        Ok(u) => u,
        Err(resp) => return resp,
    };
    let Ok(Some(a)) = db::account_by_name(&panel.db, db::username_from_login(target.trim())) else {
        return crate::api::problem(StatusCode::NOT_FOUND, "not_found", "Account not found.");
    };
    if db::is_owner(&a.username) {
        return crate::api::problem(StatusCode::FORBIDDEN, "target", "The owner account cannot be deleted.");
    }
    if a.is_admin && !db::is_owner(&admin) {
        return crate::api::problem(StatusCode::FORBIDDEN, "target", "Only the owner can delete an admin account.");
    }
    match db::delete_account(&panel.db, a.id) {
        Ok(true) => axum::Json(serde_json::json!({ "ok": true, "deleted": a.username })).into_response(),
        Ok(false) => crate::api::problem(StatusCode::NOT_FOUND, "not_found", "Account not found."),
        Err(e) => crate::api::problem(StatusCode::INTERNAL_SERVER_ERROR, "database", &e),
    }
}

#[derive(Deserialize)]
struct ApiMsgBody {
    message: String,
}

async fn api_account_message(
    State(panel): State<Panel>,
    headers: HeaderMap,
    axum::extract::Path(target): axum::extract::Path<String>,
    axum::Json(body): axum::Json<ApiMsgBody>,
) -> Response {
    let admin = match bearer_admin(&panel, &headers) {
        Ok(u) => u,
        Err(resp) => return resp,
    };
    let msg = body.message.trim();
    if msg.is_empty() || msg.chars().count() > 280 {
        return crate::api::problem(StatusCode::BAD_REQUEST, "message", "Enter a message between 1 and 280 characters.");
    }
    let Ok(Some(a)) = db::account_by_name(&panel.db, db::username_from_login(target.trim())) else {
        return crate::api::problem(StatusCode::NOT_FOUND, "not_found", "Account not found.");
    };
    match store_player_event(&panel.db, a.id, "message", msg, &admin) {
        Ok(()) => axum::Json(serde_json::json!({ "ok": true, "player": a.username })).into_response(),
        Err(e) => crate::api::problem(StatusCode::INTERNAL_SERVER_ERROR, "database", &e),
    }
}

#[derive(Deserialize)]
struct ApiTrollBody {
    action: String,
}

async fn api_account_troll(
    State(panel): State<Panel>,
    headers: HeaderMap,
    axum::extract::Path(target): axum::extract::Path<String>,
    axum::Json(body): axum::Json<ApiTrollBody>,
) -> Response {
    let admin = match bearer_admin(&panel, &headers) {
        Ok(u) => u,
        Err(resp) => return resp,
    };
    let action = body.action.trim().to_ascii_lowercase();
    let label = match action.as_str() {
        "confetti" => "Confetti burst",
        "dance" => "Force emote",
        "boing" => "Low-gravity bounce",
        "flip" => "Upside-down screen",
        "disco" => "Disco strobe",
        "fake_ban" => "Fake warning popup",
        _ => return crate::api::problem(StatusCode::BAD_REQUEST, "troll", "Unknown troll action."),
    };
    let Ok(Some(a)) = db::account_by_name(&panel.db, db::username_from_login(target.trim())) else {
        return crate::api::problem(StatusCode::NOT_FOUND, "not_found", "Account not found.");
    };
    match store_player_event(&panel.db, a.id, "troll", &action, &admin) {
        Ok(()) => axum::Json(serde_json::json!({ "ok": true, "player": a.username, "label": label })).into_response(),
        Err(e) => crate::api::problem(StatusCode::INTERNAL_SERVER_ERROR, "database", &e),
    }
}

async fn api_my_events(State(panel): State<Panel>, headers: HeaderMap) -> Response {
    let token = match headers
        .get(header::AUTHORIZATION)
        .and_then(|v| v.to_str().ok())
        .and_then(|s| s.strip_prefix("Bearer ").or_else(|| s.strip_prefix("bearer ")))
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        Some(t) => t,
        None => return crate::api::problem(StatusCode::UNAUTHORIZED, "unauthorized", "Missing bearer token."),
    };
    let keys = match crate::auth::Keys::load(&panel.data_dir.join("signing.key")) {
        Ok(k) => k,
        Err(e) => return crate::api::problem(StatusCode::INTERNAL_SERVER_ERROR, "keys", &e),
    };
    let account = match keys.verify(&panel.db, token) {
        Ok(a) => a,
        Err(e) => return crate::api::problem(StatusCode::UNAUTHORIZED, "unauthorized", &e),
    };
    let Ok(mut conn) = panel.db.lock() else {
        return crate::api::problem(StatusCode::INTERNAL_SERVER_ERROR, "database", "Database unavailable.");
    };
    let _ = conn.execute_batch(
        "CREATE TABLE IF NOT EXISTS admin_player_events (
            id         INTEGER PRIMARY KEY AUTOINCREMENT,
            account_id INTEGER NOT NULL,
            kind       TEXT NOT NULL,
            payload    TEXT NOT NULL,
            sent_by    TEXT NOT NULL,
            created_at INTEGER NOT NULL
        );",
    );
    let tx = match conn.transaction() {
        Ok(t) => t,
        Err(e) => return crate::api::problem(StatusCode::INTERNAL_SERVER_ERROR, "database", &e.to_string()),
    };
    let events: Vec<serde_json::Value> = {
        let Ok(mut stmt) = tx.prepare(
            "SELECT id, kind, payload, sent_by, created_at FROM admin_player_events
             WHERE account_id = ?1 ORDER BY id ASC LIMIT 25",
        ) else {
            return axum::Json(serde_json::json!({ "events": [] })).into_response();
        };
        stmt.query_map([account.id], |r| {
            Ok(serde_json::json!({
                "id": r.get::<_, i64>(0)?,
                "kind": r.get::<_, String>(1)?,
                "payload": r.get::<_, String>(2)?,
                "sent_by": r.get::<_, String>(3)?,
                "created_at": r.get::<_, i64>(4)?,
            }))
        })
        .map(|it| it.filter_map(Result::ok).collect())
        .unwrap_or_default()
    };
    let _ = tx.execute("DELETE FROM admin_player_events WHERE account_id = ?1", [account.id]);
    let _ = tx.commit();
    axum::Json(serde_json::json!({ "events": events })).into_response()
}

pub fn router(panel: Panel) -> Router {
    Router::new()
        .route("/", get(index))
        .route("/login", post(login))
        .route("/logout", post(logout))
        .route("/assets/admin-logo.png", get(asset_admin_logo))
        .route("/assets/rac-logo.svg", get(asset_rac_logo))
        .route("/api/v1/admin/flags/clear", post(api_flags_clear))
        .route("/api/v1/admin/flags/{id}/clear", post(api_flag_delete))
        .route("/api/v1/admin/accounts", get(api_accounts_list))
        .route("/api/v1/admin/accounts/{target}/delete", post(api_account_delete))
        .route("/api/v1/admin/accounts/{target}/message", post(api_account_message))
        .route("/api/v1/admin/accounts/{target}/troll", post(api_account_troll))
        .route("/api/v1/me/events", get(api_my_events))
        .route("/api/v1/season/active", get(api_season_active))
        .route("/api/v1/admin/season", post(api_season_save).delete(api_season_clear))
        .route("/settings", get(settings_page).post(settings_save))
        .route("/bots", get(bots_page).post(bots_save))
        .route("/season", get(season_page).post(season_save))
        .route("/season/clear", post(season_clear))
        .route("/game", get(game_page).post(game_save))
        .route("/remote", get(remote_page).post(remote_save))
        .route("/news", get(news_page).post(news_save))
        .route("/news/upload", post(news_upload).layer(axum::extract::DefaultBodyLimit::max(5 * 1024 * 1024)))
        .route("/news/img/{file}", get(news_img))
        .route("/news/delete-image", post(news_delete_image))
        .route("/bans", get(bans_page))
        .route("/accounts", get(accounts_page))
        .route("/account-admin", post(account_admin))
        .route("/account-delete", post(account_delete))
        .route("/account-password", post(account_password))
        .route("/account-message", post(account_message))
        .route("/account-troll", post(account_troll))
        .route("/ban", post(ban))
        .route("/unban", post(unban))
        .route("/reports", get(reports_page))
        .route("/resolve", post(resolve))
        .route("/flags", get(flags_page))
        .route("/flags/clear", post(flags_clear))
        .route("/flags/delete", post(flags_delete))
        .route("/cosmetics", get(cosmetics_page))
        .route("/cosmetics/img/{id}", get(cosmetics_img))
        .route("/cosmetics/review", post(cosmetics_review))
        .route("/cosmetics/grant", post(cosmetics_grant))
        .route("/cosmetics/shop", post(cosmetics_shop))
        .route("/cosmetics/delete", post(cosmetics_delete))
        .route("/cosmetics/pack", post(cosmetics_pack).layer(axum::extract::DefaultBodyLimit::max(crate::cosmetic_packs::MAX_PACK_BYTES)))
        .route("/cosmetics/create", post(cosmetics_create).layer(axum::extract::DefaultBodyLimit::max(2 * 1024 * 1024)))
        .with_state(panel)
}

/// Serves the panel until the process is stopped.
pub async fn serve(db: db::Db, data_dir: std::path::PathBuf) -> Result<(), Box<dyn std::error::Error>> {
    let bind: SocketAddr = std::env::var("RETRORA_ADMIN_BIND").unwrap_or_else(|_| "127.0.0.1:8090".into()).parse()?;
    let app = router(Panel::new(db, data_dir)).into_make_service_with_connect_info::<SocketAddr>();
    let listener = tokio::net::TcpListener::bind(bind).await?;
    println!("Retrora admin panel on http://{bind}/ (sign in with the owner or an admin account)");
    axum::serve(listener, app).await?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_remote_control_forms_read_back_what_they_show() {
        let shop = parse_shop_lines("CID_028_Athena_Commando_F, 2000

AthenaCharacter:CID_Custom_Shadow, , Shadow").unwrap();
        assert_eq!(shop.len(), 2);
        assert_eq!((shop[0]["price"].as_i64(), shop[1]["price"].is_null(), shop[1]["name"].as_str()), (Some(2000), true, Some("Shadow")));
        assert!(parse_shop_lines("CID_x, lots").is_err());
        let entries: Vec<crate::remote_config::ShopEntry> = serde_json::from_value(serde_json::json!(shop)).unwrap();
        assert_eq!(parse_shop_lines(&shop_lines(&entries)).unwrap(), shop);
        let pass = parse_pass_lines("1, AthenaDance:EID_DanceMoves
10, AthenaCharacter:CID_Custom_Shadow, paid").unwrap();
        assert_eq!((pass[1]["tier"].as_i64(), pass[1]["paid"].as_bool()), (Some(10), Some(true)));
        assert!(parse_pass_lines("ten, x").is_err());
        let mut form = HashMap::new();
        form.insert("maintenance".to_string(), "on".to_string());
        form.insert("message".to_string(), " Back soon ".to_string());
        assert_eq!(remote_section_value("status", &form).unwrap(), serde_json::json!({ "maintenance": true, "message": "Back soon", "lock_admins": false }));
        assert!(remote_section_value("everything", &form).is_err());
    }

    #[tokio::test]
    async fn bot_settings_require_an_admin_session_and_form_token() {
        use tower::ServiceExt;
        let directory = tempfile::tempdir().unwrap();
        let panel = Panel::new(Arc::new(Mutex::new(rusqlite::Connection::open_in_memory().unwrap())), directory.path().to_path_buf());
        let app = router(panel.clone());
        let request = |cookie: Option<&str>, csrf: &str| {
            let mut builder = axum::http::Request::builder().method("POST").uri("/bots").header(header::CONTENT_TYPE, "application/x-www-form-urlencoded");
            if let Some(cookie) = cookie { builder = builder.header(header::COOKIE, cookie); }
            builder.body(axum::body::Body::from(format!("csrf={csrf}&enabled=on&count=35&difficulty=2"))).unwrap()
        };
        let unauthenticated = app.clone().oneshot(request(None, "valid")).await.unwrap();
        let body = axum::body::to_bytes(unauthenticated.into_body(), 1 << 20).await.unwrap();
        assert!(String::from_utf8_lossy(&body).contains("Sign in"));
        assert!(!directory.path().join("server-bots.json").exists());
        panel.sessions.lock().unwrap().insert("session".into(), Session { username: "owner".into(), csrf: "valid".into(), made: Instant::now() });
        let rejected = app.clone().oneshot(request(Some("retrora_admin=session"), "wrong")).await.unwrap();
        assert_eq!(rejected.status(), StatusCode::FORBIDDEN);
        assert!(!directory.path().join("server-bots.json").exists());
        let accepted = app.clone().oneshot(request(Some("retrora_admin=session"), "valid")).await.unwrap();
        assert_eq!(accepted.status(), StatusCode::SEE_OTHER);
        let updated = app.oneshot(request(Some("retrora_admin=session"), "valid")).await.unwrap();
        assert_eq!(updated.status(), StatusCode::SEE_OTHER);
        let saved = crate::gameplay::parse_bots(&std::fs::read_to_string(directory.path().join("server-bots.json")).unwrap());
        assert_eq!(saved, crate::gameplay::BotSettings { enabled: true, count: 35, difficulty: crate::gameplay::Difficulty::Hard });
    }

    #[test]
    fn bot_controls_validate_count_and_difficulty() {
        let mut form = HashMap::from([("enabled".into(), "on".into()), ("count".into(), "99".into()), ("difficulty".into(), "2".into())]);
        let settings = parse_bot_form(&form).unwrap();
        assert!(settings.enabled);
        assert_eq!(settings.count, 99);
        assert_eq!(settings.difficulty, crate::gameplay::Difficulty::Hard);
        for count in ["0", "100", "-1", "invalid"] {
            form.insert("count".into(), count.into());
            assert!(parse_bot_form(&form).is_err());
        }
        form.insert("count".into(), "24".into());
        form.insert("difficulty".into(), "3".into());
        assert_eq!(parse_bot_form(&form).unwrap().difficulty, crate::gameplay::Difficulty::FncPro);
        form.insert("difficulty".into(), "4".into());
        assert_eq!(parse_bot_form(&form).unwrap().difficulty, crate::gameplay::Difficulty::Mixed);
        form.insert("difficulty".into(), "5".into());
        assert!(parse_bot_form(&form).is_err());
        form.insert("difficulty".into(), "0".into());
        form.insert("enabled".into(), "off".into());
        assert!(!parse_bot_form(&form).unwrap().enabled);
    }

    #[test]
    fn text_is_escaped_in_pages() {
        assert_eq!(esc("<b>\"x\"&'y'"), "&lt;b&gt;&quot;x&quot;&amp;&#39;y&#39;");
    }

    #[test]
    fn an_uploaded_picture_gets_a_safe_name_by_what_it_is() {
        let n = upload_name("C:\\Users\\me\\My Season 1 Art!.JPG", true);
        assert!(n.starts_with("my-season-1-art-") && n.ends_with(".png"), "{n}");
        assert!(crate::og::safe_news_image(&n));
        let n = upload_name("../../etc/passwd", false);
        assert!(crate::og::safe_news_image(&n) && !n.contains('/'), "{n}");
    }

    #[test]
    fn a_session_token_is_long_and_random() {
        let (a, b) = (token(), token());
        assert_eq!(a.len(), 64);
        assert_ne!(a, b);
    }

    #[tokio::test]
    async fn api_flag_clear_routes_require_bearer_admin_and_clear_rows() {
        use tower::ServiceExt;
        let dir = tempfile::tempdir().unwrap();
        let db: db::Db = Arc::new(Mutex::new(db::open(&dir.path().join("test.db")).unwrap()));
        let keys = crate::auth::Keys::load(&dir.path().join("signing.key")).unwrap();
        let player = db::create_account(&db, "playerone", "pw", false).unwrap();
        let admin = db::create_account(&db, "adminone", "pw", true).unwrap();
        moderation::flag(&db, player.id, "price_tamper", "one");
        moderation::flag(&db, player.id, "unknown_offer", "two");
        let app = router(Panel::new(db.clone(), dir.path().to_path_buf()));

        let unauth = app
            .clone()
            .oneshot(axum::http::Request::builder().method("POST").uri("/api/v1/admin/flags/clear").body(axum::body::Body::empty()).unwrap())
            .await
            .unwrap();
        assert_eq!(unauth.status(), StatusCode::UNAUTHORIZED);

        let player_tok = keys.issue(&player).unwrap().0;
        let forbidden = app
            .clone()
            .oneshot(
                axum::http::Request::builder()
                    .method("POST")
                    .uri("/api/v1/admin/flags/clear")
                    .header(header::AUTHORIZATION, format!("Bearer {player_tok}"))
                    .body(axum::body::Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(forbidden.status(), StatusCode::FORBIDDEN);

        let admin_tok = keys.issue(&admin).unwrap().0;
        let first_id = moderation::flags(&db, Some(player.id)).unwrap()[0].id;
        let del_one = app
            .clone()
            .oneshot(
                axum::http::Request::builder()
                    .method("POST")
                    .uri(format!("/api/v1/admin/flags/{first_id}/clear"))
                    .header(header::AUTHORIZATION, format!("Bearer {admin_tok}"))
                    .body(axum::body::Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(del_one.status(), StatusCode::OK);
        assert_eq!(moderation::flags(&db, Some(player.id)).unwrap().len(), 1);

        let clear_player = app
            .oneshot(
                axum::http::Request::builder()
                    .method("POST")
                    .uri("/api/v1/admin/flags/clear")
                    .header(header::AUTHORIZATION, format!("Bearer {admin_tok}"))
                    .header(header::CONTENT_TYPE, "application/json")
                    .body(axum::body::Body::from(r#"{"target":"playerone"}"#))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(clear_player.status(), StatusCode::OK);
        assert!(moderation::flags(&db, None).unwrap().is_empty());
    }
}
