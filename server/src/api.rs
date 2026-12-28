//! HTTP handlers.
//!
//! Errors are returned as a consistent JSON problem document so the client can show the
//! message directly instead of parsing prose.

use crate::auth::{self, AppState, Response};
use crate::chunker;
use crate::db::{self, Account, Build};
use axum::extract::{Path, Query, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::{Html, IntoResponse};
use axum::routing::{get, post};
use axum::{Json, Router};
use rusqlite::OptionalExtension;
use serde::{Deserialize, Serialize};
use std::net::SocketAddr;
use std::time::Duration;
use tokio::time::timeout;

#[path = "web_chapter5_progress.rs"]
pub(crate) mod chapter5_progress;

/// How long a presence row stays in the online list without a heartbeat.
const PRESENCE_WINDOW: i64 = 60;

#[path = "web_social.rs"]
pub(crate) mod social;

pub fn router() -> Router<AppState> {
    Router::new()
        .route("/health", get(health))
        .route("/public/status/servers", get(public_server_status))
        .route("/api/v1/auth/register", post(register))
        .route("/api/v1/auth/login", post(login))
        .route("/api/v1/auth/username/{name}", get(username_check))
        .route("/api/v1/auth/refresh", post(refresh))
        // Discord two-factor: linking, the sign-in code, the game pass (`two_factor.rs`).
        .merge(crate::two_factor::router())
        .merge(crate::authenticator_http::router())
        .route("/api/v1/me", get(me))
        .route("/api/v1/me/offline-snapshot", get(get_offline_snapshot).post(push_offline_snapshot))
        .route("/api/v1/me/username", post(rename_username))
        .route("/api/v1/game/profile", get(get_game_profile))
        .route("/api/v1/game/chapter5/progression", get(get_chapter5_progress))
        .route("/api/v1/game/chapter5/standings", get(get_chapter5_standings))
        .route("/api/v1/game/chapter5/battlepass", get(get_chapter5_battlepass))
        .route("/api/v1/game/chapter5/battlepass/claim/{tier}", post(claim_chapter5_battlepass))
        .route("/api/v1/game/news", get(|| async { crate::og::news() }))
        .route("/api/v1/game/news/images/{name}", get(crate::og::content_image))
        .route("/api/v1/game/vbucks/purchase", post(purchase_vbucks))
        .route("/api/v1/game/admin", get(crate::native_admin::status).post(crate::native_admin::action))
        // The key that opens the in-game admin panel (set at admin.retrora.org), read by the launcher and the browser game.
        .route("/api/v1/game/client-settings", get(|| async { Json(crate::client_settings::document(&crate::data_dir())) }))
        .route("/api/v1/game/item-shop", get(get_item_shop))
        .route("/api/v1/game/item-shop/purchase", post(purchase_item_shop))
        .route("/api/v1/game/winterfest/gifts", get(get_winterfest_gifts))
        .route("/api/v1/game/winterfest/gifts/{day}", post(claim_winterfest_gift))
        .route("/api/v1/me/gameplay", get(get_player_gameplay).put(put_player_gameplay).patch(patch_player_bots))
        .route("/api/v1/builds", get(list_builds).post(create_build))
        .route("/api/v1/builds/{id}/manifest", get(get_manifest))
        .route("/api/v1/builds/{id}/publish", post(publish_build))
        // Two spellings for the same bytes. `{id}/{hash}` is what a client derived from
        // this manifest URL reaches for; `/chunks/{hash}` is the tidier REST form.
        // A chunker host, whose manifest sits beside a `{buildId}/` folder instead, uses
        // neither — see `retracmp/chunker`'s own layout.
        .route("/api/v1/builds/{id}/chunks/{hash}", get(get_chunk))
        .route("/api/v1/builds/{id}/{hash}", get(get_chunk))
        .route("/api/v1/presence", get(get_presence).post(post_presence))
        // Reports from players, and the admin side of moderation.
        .route("/api/v1/reports", post(file_report))
        .route("/api/v1/admin/reports", get(admin_reports))
        .route("/api/v1/admin/reports/{id}/resolve", post(admin_resolve_report))
        .route("/api/v1/admin/bans", get(admin_bans).post(admin_ban))
        .route("/api/v1/admin/bans/{target}/lift", post(admin_unban))
        .route("/api/v1/admin/flags", get(admin_flags))
        .route("/api/v1/admin/flags/clear", post(admin_clear_flags))
        .route("/api/v1/admin/flags/{id}/clear", post(admin_delete_flag))
        .route("/api/v1/admin/mutes", get(admin_mutes).post(admin_mute))
        .route("/api/v1/admin/mutes/{target}/lift", post(admin_unmute))
        .route("/api/v1/admin/voice-bans", get(admin_voice_bans).post(admin_voice_ban))
        .route("/api/v1/admin/voice-bans/{target}/lift", post(admin_unvoice_ban))
        .route("/api/v1/admin/accounts", get(admin_accounts))
        .route("/api/v1/admin/accounts/{target}", get(admin_account))
        .route("/api/v1/admin/accounts/{target}/admin", post(admin_set_admin))
        .route("/api/v1/admin/accounts/{target}/password", post(admin_set_password))
        .route("/api/v1/admin/accounts/{target}/delete", post(admin_delete_account))
        .route("/api/v1/admin/accounts/{target}/message", post(admin_message_player))
        .route("/api/v1/admin/accounts/{target}/troll", post(admin_troll_player))
        .route("/api/v1/admin/restricts", get(admin_restricts).post(admin_restrict))
        .route("/api/v1/admin/restricts/{target}/lift", post(admin_unrestrict))
        .route("/admin", get(admin_site))
        .route("/admin/", get(admin_site))
        // Remote control (`remote_config`): the whole config, and one section replaced at a time.
        .route("/api/v1/admin/config", get(admin_config))
        .route("/api/v1/admin/config/{section}", axum::routing::put(admin_set_config))
        // What every launcher reads: its update instructions, and the service status with the admin's notice.
        .route("/api/v1/launcher/update", get(launcher_update))
        .route("/api/v1/status", get(service_status))
        .merge(crate::cosmetics::router())
        .merge(crate::cosmetic_packs::router())
        .merge(crate::friends::router())
        .merge(social::router())
}

// ---------------------------------------------------------------------------
// Remote control
// ---------------------------------------------------------------------------

async fn admin_config(State(state): State<AppState>, headers: HeaderMap) -> Response {
    if let Err(response) = require_admin(&state, &headers) {
        return response;
    }
    Json(serde_json::json!({ "sections": crate::remote_config::SECTIONS, "config": crate::remote_config::load(&crate::remote_config::data_folder()) })).into_response()
}

async fn admin_set_config(State(state): State<AppState>, Path(section): Path<String>, headers: HeaderMap, Json(value): Json<serde_json::Value>) -> Response {
    let admin = match require_admin(&state, &headers) {
        Ok(admin) => admin,
        Err(response) => return response,
    };
    match crate::remote_config::set_section(&crate::remote_config::data_folder(), &section, value) {
        Ok(config) => {
            println!("[admin] {} changed the remote config's {section}", admin.username);
            Json(serde_json::json!({ "config": config })).into_response()
        }
        Err(error) => problem(StatusCode::BAD_REQUEST, "config", error),
    }
}

/// `GET /api/v1/launcher/update`: `{"paused": true}` holds every launcher on its version; a `manifest_url` sends them to another
/// list of files (an earlier version's, to roll back); otherwise `{}` and they read the usual `latest.json`.
async fn launcher_update() -> Response {
    let launcher = crate::remote_config::current().launcher;
    let mut doc = serde_json::json!({});
    if launcher.updates_paused {
        doc["paused"] = serde_json::json!(true);
    }
    if !launcher.manifest_url.trim().is_empty() {
        doc["manifest_url"] = serde_json::json!(launcher.manifest_url.trim());
    }
    Json(doc).into_response()
}

/// `GET /api/v1/status`: maintenance and its message, and the notice launchers show.
async fn service_status() -> Response {
    let config = crate::remote_config::current();
    Json(serde_json::json!({
        "maintenance": config.status.maintenance,
        "message": if config.status.maintenance { config.maintenance_message() } else { String::new() },
        "notice": config.launcher.notice,
    }))
    .into_response()
}

/// A problem document: `{"error": {"code": "...", "message": "..."}}`.
pub fn problem(status: StatusCode, code: &str, message: impl AsRef<str>) -> Response {
    #[derive(Serialize)]
    struct Body {
        error: ErrorBody,
    }
    #[derive(Serialize)]
    struct ErrorBody {
        code: String,
        message: String,
    }
    let message = message.as_ref().to_string();
    (status, Json(Body { error: ErrorBody { code: code.into(), message } })).into_response()
}

// ---------------------------------------------------------------------------
// Health
// ---------------------------------------------------------------------------

async fn health(State(state): State<AppState>) -> Response {
    match db::count_accounts(&state.db) {
        Ok(accounts) => Json(serde_json::json!({ "ok": true, "accounts": accounts })).into_response(),
        Err(e) => problem(StatusCode::INTERNAL_SERVER_ERROR, "database", &e),
    }
}

async fn public_server_status() -> Response {
    let port = match std::env::var("RETRORA_GS_WEB_PORT") {
        Ok(value) => match value.parse::<u16>() {
            Ok(port) => port,
            Err(_) => return Json(public_status_document("unknown")).into_response(),
        },
        Err(_) => 7790,
    };
    let address = SocketAddr::from(([127, 0, 0, 1], port));
    let status = if tcp_service_available(address).await {
        "online"
    } else {
        "offline"
    };
    Json(public_status_document(status)).into_response()
}

fn public_status_document(status: &str) -> serde_json::Value {
    serde_json::json!({ "regions": [{ "id": "europe", "name": "Europe", "status": status }], "more_regions": "coming_soon" })
}

async fn tcp_service_available(address: SocketAddr) -> bool {
    timeout(Duration::from_secs(2), tokio::net::TcpStream::connect(address)).await.is_ok_and(|result| result.is_ok())
}

// ---------------------------------------------------------------------------
// Auth
// ---------------------------------------------------------------------------

#[derive(Deserialize)]
struct Credentials {
    username: String,
    password: String,
}

#[derive(Serialize)]
pub struct Session {
    pub(crate) username: String,
    pub(crate) access: String,
    pub(crate) refresh: String,
}

impl Session {
    fn new(state: &AppState, account: &db::Account) -> Result<Self, db::SessionStoreError> {
        let (access, refresh, refresh_exp) = state.keys.issue(account).map_err(|_| db::SessionStoreError::Unavailable)?;
        db::store_refresh_token(&state.db, &refresh, account.id, refresh_exp)?;
        Ok(Self { username: account.username.clone(), access, refresh })
    }
}

fn session_problem(error: db::SessionStoreError) -> Response {
    match error {
        db::SessionStoreError::AuthenticatorRequired => problem(
            StatusCode::FORBIDDEN, "authenticator_required",
            "Authenticator verification is required. This sign-in method cannot complete it.",
        ),
        db::SessionStoreError::Unavailable => problem(
            StatusCode::SERVICE_UNAVAILABLE, "session", "Sign-in is temporarily unavailable.",
        ),
    }
}

#[derive(Deserialize)]
struct RefreshBody {
    refresh: String,
}

async fn register(State(state): State<AppState>, headers: HeaderMap, Json(body): Json<Credentials>) -> Response {
    let username = body.username.trim();
    if !db::valid_username(username) {
        return problem(
            StatusCode::BAD_REQUEST,
            "username",
            "Usernames are 3-24 characters, letters, digits, dash or underscore.",
        );
    }
    if RESERVED_NAMES.contains(&username.to_ascii_lowercase().as_str()) {
        return problem(StatusCode::CONFLICT, "username", "That name is reserved.");
    }
    if body.password.len() < 8 {
        return problem(StatusCode::BAD_REQUEST, "password", "Passwords need at least 8 characters.");
    }

    // The very first account administers the server; without this rule nobody could ever
    // upload builds to a fresh install.
    let is_first = db::count_accounts(&state.db).unwrap_or(0) == 0;

    let hash = match auth::hash_password(&body.password) {
        Ok(h) => h,
        Err(e) => return problem(StatusCode::INTERNAL_SERVER_ERROR, "hash", &e),
    };
    let account = match db::create_account(&state.db, username, &hash, is_first) {
        Ok(a) => a,
        Err(e) => return problem(StatusCode::CONFLICT, "username", &e),
    };
    let plat_hdr = headers
        .get("x-retrora-platform")
        .or_else(|| headers.get(axum::http::header::USER_AGENT))
        .and_then(|v| v.to_str().ok());
    db::set_signup_platform(&state.db, account.id, &db::normalize_platform(plat_hdr));

    match Session::new(&state, &account) {
        Ok(session) => Json(session).into_response(),
        Err(e) => session_problem(e),
    }
}

/// Names nobody may register, so no one can pose as the project or its staff.
const RESERVED_NAMES: &[&str] = &["admin", "administrator", "retrora", "navuryx", "system", "root", "moderator", "support", "staff", "epic", "server"];

/// Answers are capped per minute for the whole server; the check reveals only what `register`
/// would reveal anyway, so this is only here to stop it being used to scrape names.
fn username_check_allowed() -> bool {
    static WINDOW: std::sync::Mutex<(i64, u32)> = std::sync::Mutex::new((0, 0));
    let minute = db::now() / 60;
    let Ok(mut w) = WINDOW.lock() else { return true };
    if w.0 != minute {
        *w = (minute, 0);
    }
    w.1 += 1;
    w.1 <= 300
}

/// The verdict for one candidate username. Pure so it can be tested without a database.
fn username_verdict(name: &str, taken: bool) -> (bool, bool, &'static str) {
    if !db::valid_username(name) {
        return (false, false, "Use 3-24 characters: letters, digits, dash or underscore.");
    }
    if RESERVED_NAMES.contains(&name.to_ascii_lowercase().as_str()) {
        return (false, true, "That name is reserved.");
    }
    if taken {
        return (false, true, "That username is taken.");
    }
    (true, true, "")
}

/// `GET /api/v1/auth/username/{name}`: is this username free, and what would the player sign in as.
async fn username_check(State(state): State<AppState>, Path(name): Path<String>) -> Response {
    if !username_check_allowed() {
        return problem(StatusCode::TOO_MANY_REQUESTS, "rate", "Slow down and try again in a minute.");
    }
    // Accept a pasted address, so `name@retrora.org` is checked as `name`.
    let name = db::username_from_login(&name).to_string();
    let taken = match db::username_taken(&state.db, &name) {
        Ok(taken) => taken,
        Err(_) => return problem(StatusCode::INTERNAL_SERVER_ERROR, "database", "Username lookup is temporarily unavailable."),
    };
    let (available, valid, reason) = username_verdict(&name, taken);
    Json(serde_json::json!({
        "available": available,
        "valid": valid,
        "reason": reason,
        "addresses": [format!("{name}@retrora.local"), format!("{name}@{}", db::PUBLIC_REALM)],
    }))
    .into_response()
}

async fn login(State(state): State<AppState>, Json(body): Json<Credentials>) -> Response {
    if !db::valid_login_identifier(&body.username) {
        return problem(StatusCode::UNAUTHORIZED, "credentials", "Wrong username or password.");
    }
    let who = db::username_from_login(&body.username);
    let account = match db::account_by_name(&state.db, who) {
        Ok(Some(a)) => a,
        Ok(None) => {
            return problem(StatusCode::UNAUTHORIZED, "credentials", "Wrong username or password.");
        }
        Err(e) => return problem(StatusCode::INTERNAL_SERVER_ERROR, "database", &e),
    };

    // Hash the password even when the account is missing, so a bad username and a bad
    // password take the same time and cannot be told apart.
    let ok = auth::verify_password(&body.password, &account.password_hash);
    if !ok {
        return problem(StatusCode::UNAUTHORIZED, "credentials", "Wrong username or password.");
    }

    if let Ok(Some(ban)) = crate::moderation::active_ban(&state.db, account.id) {
        return problem(StatusCode::FORBIDDEN, "banned", ban_message(&ban));
    }
    // A Discord-linked account gets a code from the bot before any tokens (`two_factor.rs`).
    if crate::two_factor::enabled(&state.db, account.id) {
        return match crate::two_factor::start_challenge(&state.db, account.id) {
            Ok(challenge) => crate::two_factor::challenge_response(&challenge),
            Err(e) => problem(StatusCode::SERVICE_UNAVAILABLE, "two_factor", &e),
        };
    }
    match crate::authenticator_http::enrolled(&state.db, account.id) {
        Ok(true) => return crate::authenticator_http::challenge_response(&account, &state.storage),
        Ok(false) => {}
        Err(_) => return problem(StatusCode::SERVICE_UNAVAILABLE, "session", "Sign-in is temporarily unavailable."),
    }
    signed_in(&state, &account)
}

/// Tokens for an account whose sign-in is complete (a password, and a Discord code when it has two-factor).
pub(crate) fn signed_in(state: &AppState, account: &db::Account) -> Response {
    db::touch_presence(&state.db, &account.username, "in menus").ok();
    match Session::new(state, account) {
        Ok(session) => Json(session).into_response(),
        Err(e) => session_problem(e),
    }
}

async fn refresh(State(state): State<AppState>, Json(body): Json<RefreshBody>) -> Response {
    let (account, epoch) = match db::take_refresh_session(&state.db, body.refresh.trim()) {
        Ok(Some(row)) => row,
        Ok(None) => return problem(StatusCode::UNAUTHORIZED, "session", "That session has expired."),
        Err(e) => return problem(StatusCode::INTERNAL_SERVER_ERROR, "database", &e),
    };
    if let Ok(Some(ban)) = crate::moderation::active_ban(&state.db, account.id) {
        return problem(StatusCode::FORBIDDEN, "banned", ban_message(&ban));
    }
    match crate::authenticator_http::enrolled(&state.db, account.id) {
        Err(_) => return problem(StatusCode::SERVICE_UNAVAILABLE, "session", "Sign-in is temporarily unavailable."),
        Ok(false) => {}
        Ok(true) => {
        let Some(epoch) = epoch.filter(|epoch| db::verified_session_epoch_current(&state.db, account.id, *epoch).unwrap_or(false)) else {
            return session_problem(db::SessionStoreError::AuthenticatorRequired);
        };
        return crate::authenticator_http::verified_session(&state, &account, epoch);
        }
    }
    match Session::new(&state, &account) {
        Ok(session) => Json(session).into_response(),
        Err(e) => session_problem(e),
    }
}

#[derive(Serialize)]
struct Me {
    username: String,
    is_admin: bool,
}

async fn me(State(state): State<AppState>, headers: HeaderMap) -> Response {
    let account = match state.authenticate(&headers) {
        Ok(a) => a,
        Err(response) => return response,
    };
    let is_admin = account.is_admin || db::is_owner(&account.username);
    Json(Me { username: account.username, is_admin }).into_response()
}

async fn rename_username(State(state): State<AppState>, headers: HeaderMap, Json(body): Json<Credentials>) -> Response {
    let account = match state.authenticate(&headers) {
        Ok(account) => account,
        Err(response) => return response,
    };
    let username = body.username.trim();
    let (available, _, message) = username_verdict(username, false);
    if !available || db::is_owner(username) {
        return problem(StatusCode::BAD_REQUEST, "username", if available { "That name is reserved." } else { message });
    }
    if db::is_owner(&account.username) {
        return problem(StatusCode::FORBIDDEN, "owner", "This username is configured as the server owner.");
    }
    if body.password.len() > 1024 || !auth::verify_password(&body.password, &account.password_hash) {
        return problem(StatusCode::FORBIDDEN, "password", "The current password is incorrect.");
    }
    match db::rename_account(&state.db, account.id, username) {
        Ok(true) => Json(Me { username: username.to_owned(), is_admin: account.is_admin }).into_response(),
        Ok(false) => problem(StatusCode::CONFLICT, "username", "That username is taken."),
        Err(error) => {
            tracing::error!(%error, "account rename failed");
            problem(StatusCode::INTERNAL_SERVER_ERROR, "database", "The username could not be changed.")
        }
    }
}

#[derive(Deserialize)]
struct VbucksPurchase {
    amount: i64,
    purchase_id: String,
}

async fn purchase_vbucks(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(body): Json<VbucksPurchase>,
) -> Response {
    if !crate::gameplay::is_vbucks_pack(body.amount) {
        return problem(StatusCode::BAD_REQUEST, "pack", "Choose a V-Bucks pack shown in the Store.");
    }
    if !vbucks_purchase_id_valid(&body.purchase_id) {
        return problem(StatusCode::BAD_REQUEST, "purchase", "The purchase confirmation is invalid.");
    }
    let account = match state.authenticate(&headers) {
        Ok(account) => account,
        Err(response) => return response,
    };
    match crate::player_settings::load_saved(&state.db, account.id) {
        Ok(Some(settings)) if settings.vbucks == "shop" => {}
        Ok(None) if crate::gameplay::current().vbucks == crate::gameplay::VBucks::Shop => {}
        Ok(_) => return problem(StatusCode::CONFLICT, "vbucks_mode", "Choose V-Bucks shop under Settings > V-Bucks before purchasing a pack."),
        Err(error) => return problem(StatusCode::INTERNAL_SERVER_ERROR, "database", error),
    }
    let result = credit_vbucks(&state.db, &account, body.amount, &body.purchase_id);
    match result {
        Ok(balance) => Json(serde_json::json!({ "balance": balance, "credited": true })).into_response(),
        Err(error) => problem(StatusCode::INTERNAL_SERVER_ERROR, "wallet", error),
    }
}


/// V-Bucks earned in a match (an elimination, a win) for a player who chose "Earned in matches". Each `reward_id` pays once.
/// Returns the new balance, or `None` when the player has another V-Bucks setting (nothing is added then).
pub fn reward_vbucks(database: &db::Db, account: &Account, reward: crate::gameplay::MatchReward, reward_id: &str) -> Result<Option<i64>, String> {
    if reward_id.is_empty() || reward_id.len() > 96 {
        return Err("That reward is not valid.".into());
    }
    let settings = crate::player_settings::load_saved(database, account.id)?;
    let mode = settings.map(|settings| settings.gameplay()).unwrap_or_else(crate::gameplay::current).vbucks;
    let Some(amount) = reward.amount(mode) else { return Ok(None) };
    let account_key = format!("{:032x}", account.id);
    let mut connection = database.lock().map_err(|_| "The account database is unavailable".to_string())?;
    connection.execute_batch(
        "CREATE TABLE IF NOT EXISTS vbucks_rewards (
            account_id INTEGER NOT NULL REFERENCES accounts(id) ON DELETE CASCADE,
            reward_id TEXT NOT NULL,
            amount INTEGER NOT NULL,
            created_at INTEGER NOT NULL,
            PRIMARY KEY (account_id, reward_id)
        );
        CREATE TABLE IF NOT EXISTS mcp_profiles (
            account TEXT NOT NULL,
            profile_id TEXT NOT NULL,
            body TEXT NOT NULL,
            PRIMARY KEY (account, profile_id)
        );",
    ).map_err(|error| format!("Could not prepare the wallet: {error}"))?;
    let transaction = connection.transaction().map_err(|error| format!("Could not begin the wallet update: {error}"))?;
    let inserted = transaction.execute(
        "INSERT OR IGNORE INTO vbucks_rewards (account_id, reward_id, amount, created_at) VALUES (?1, ?2, ?3, ?4)",
        rusqlite::params![account.id, reward_id, amount, db::now()],
    ).map_err(|error| format!("Could not record the reward: {error}"))?;
    let balance = credit_pack_profile(&transaction, &account_key, &account_key, amount, inserted == 1, None)?;
    if inserted == 1 {
        credit_pack_profile(&transaction, &format!("{account_key}@modern"), &account_key, amount, true, None)?;
    }
    transaction.commit().map_err(|error| format!("Could not finish the wallet update: {error}"))?;
    Ok(Some(balance))
}

pub fn reward_web_dailies_later(rewards: Vec<(i64, String, Vec<(&'static str, i64)>)>) {
    if rewards.is_empty() { return; }
    let now = crate::og::iso8601(db::now());
    std::thread::spawn(move || {
        let Ok(database) = crate::open_db() else { eprintln!("[web-daily] The account database is unavailable."); return; };
        for (account, event, counts) in rewards {
            for attempt in 0..3 {
                match crate::mcp::credit_web_daily_progress(&database, account, &event, &counts, &now) {
                    Ok(_) => break,
                    Err(error) if attempt == 2 => eprintln!("[web-daily] Could not save account {account}: {error}"),
                    Err(_) => std::thread::sleep(Duration::from_millis(100 * (attempt + 1))),
                }
            }
        }
    });
}

pub fn reward_vbucks_later(account: String, reward: crate::gameplay::MatchReward, reward_id: String) {
    std::thread::spawn(move || {
        let Ok(database) = crate::open_db() else { return };
        let Ok(Some(found)) = db::account_by_name(&database, &account) else { return };
        match reward_vbucks(&database, &found, reward, &reward_id) {
            Ok(Some(balance)) => println!("[vbucks] {account} earned a reward ({reward_id}), now {balance}"),
            Ok(None) => {}
            Err(e) => println!("[vbucks] {account}: {e}"),
        }
    });
}

pub(crate) fn native_vbucks_receipt_id_valid(purchase_id: &str) -> bool {
    let Some(rest) = purchase_id.strip_prefix("vbucks-").or_else(|| purchase_id.strip_prefix("crew-")) else {
        return false;
    };
    !rest.is_empty()
        && purchase_id.len() <= 96
        && rest.bytes().all(|byte| byte.is_ascii_digit() || byte == b'-' || matches!(byte, b'a'..=b'f'))
}

pub(crate) fn vbucks_purchase_id_valid(purchase_id: &str) -> bool {
    if native_vbucks_receipt_id_valid(purchase_id) {
        return true;
    }
    !purchase_id.is_empty()
        && purchase_id.len() <= 96
        && purchase_id
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || byte == b'-' || byte == b'_')
}

/// Read a persisted V-Bucks claim without creating the receipt table on a quote.
pub(crate) fn vbucks_receipt_exists(database: &db::Db, account_id: i64, purchase_id: &str) -> Result<bool, String> {
    let connection = database.lock().map_err(|_| "The account database is unavailable".to_string())?;
    let ready: bool = connection.query_row(
        "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type = 'table' AND name = 'vbucks_purchases')", [], |row| row.get(0),
    ).map_err(|error| error.to_string())?;
    if !ready {
        return Ok(false);
    }
    connection.query_row(
        "SELECT EXISTS(SELECT 1 FROM vbucks_purchases WHERE account_id = ?1 AND purchase_id = ?2)",
        rusqlite::params![account_id, purchase_id], |row| row.get(0),
    ).map_err(|error| error.to_string())
}
pub fn credit_vbucks(database: &db::Db, account: &Account, amount: i64, purchase_id: &str) -> Result<i64, String> {
    if !crate::gameplay::is_vbucks_pack(amount) {
        return Err("Choose a V-Bucks pack shown in the Store.".into());
    }
    if purchase_id.starts_with("vbucks-") || purchase_id.starts_with("crew-") {
        if !native_vbucks_receipt_id_valid(purchase_id) {
            return Err("The purchase confirmation is invalid.".into());
        }
    } else if !vbucks_purchase_id_valid(purchase_id) {
        return Err("The purchase confirmation is invalid.".into());
    }
    let shop_on = match crate::player_settings::load_saved(database, account.id)? {
        Some(settings) => settings.vbucks == "shop",
        None => crate::gameplay::current().vbucks == crate::gameplay::VBucks::Shop,
    };
    if !shop_on {
        return Err("Choose V-Bucks shop under Settings > V-Bucks before purchasing a pack.".into());
    }
    let account_key = format!("{:032x}", account.id);
    let mut connection = database.lock().map_err(|_| "The account database is unavailable".to_string())?;
    connection.execute_batch(
        "CREATE TABLE IF NOT EXISTS vbucks_purchases (
            account_id INTEGER NOT NULL REFERENCES accounts(id) ON DELETE CASCADE,
            purchase_id TEXT NOT NULL,
            amount INTEGER NOT NULL,
            created_at INTEGER NOT NULL,
            PRIMARY KEY (account_id, purchase_id)
        );
        CREATE TABLE IF NOT EXISTS mcp_profiles (
            account TEXT NOT NULL,
            profile_id TEXT NOT NULL,
            body TEXT NOT NULL,
            PRIMARY KEY (account, profile_id)
        );",
    ).map_err(|error| format!("Could not prepare the wallet: {error}"))?;
    let transaction = connection.transaction().map_err(|error| format!("Could not begin the wallet update: {error}"))?;
    let previous_amount: Option<i64> = transaction.query_row(
        "SELECT amount FROM vbucks_purchases WHERE account_id = ?1 AND purchase_id = ?2",
        rusqlite::params![account.id, purchase_id], |row| row.get(0),
    ).optional().map_err(|error| format!("Could not verify the purchase: {error}"))?;
    if previous_amount.is_some_and(|previous| previous != amount) {
        return Err("This purchase id belongs to a different V-Bucks pack.".into());
    }
    let inserted = transaction.execute(
        "INSERT OR IGNORE INTO vbucks_purchases (account_id, purchase_id, amount, created_at) VALUES (?1, ?2, ?3, ?4)",
        rusqlite::params![account.id, purchase_id, amount, db::now()],
    ).map_err(|error| format!("Could not record the purchase: {error}"))?;
    let modern_key = format!("{account_key}@modern");
    let plain_balance = credit_pack_profile(&transaction, &account_key, &account_key, amount, inserted == 1, None)?;
    let _ = credit_pack_profile(&transaction, &modern_key, &account_key, amount, inserted == 1, None)?;
    transaction.commit().map_err(|error| format!("Could not finish the wallet update: {error}"))?;
    Ok(plain_balance)
}

pub(crate) fn shown_mtx_balance(database: &db::Db, account_id: i64) -> Result<i64, String> {
    let account_key = format!("{account_id:032x}");
    let modern_key = format!("{account_key}@modern");
    let connection = database.lock().map_err(|_| "The account database is unavailable".to_string())?;
    let ready: bool = connection.query_row(
        "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type = 'table' AND name = 'mcp_profiles')",
        [],
        |row| row.get(0),
    ).map_err(|error| format!("Could not read the wallet: {error}"))?;
    if !ready {
        return Ok(0);
    }
    let read = |scope: &str| -> Result<Option<i64>, String> {
        let raw: Option<String> = connection.query_row(
            "SELECT body FROM mcp_profiles WHERE account = ?1 AND profile_id = 'common_core'",
            [scope],
            |row| row.get(0),
        ).optional().map_err(|error| format!("Could not read the wallet: {error}"))?;
        Ok(raw.and_then(|body| serde_json::from_str::<serde_json::Value>(&body).ok())
            .and_then(|profile| profile["items"]["Currency:MtxPurchased"]["quantity"].as_i64()))
    };
    if let Some(balance) = read(&account_key)? {
        return Ok(balance.max(0));
    }
    Ok(read(&modern_key)?.unwrap_or(0).max(0))
}

pub(crate) fn credit_pack_profile(
    transaction: &rusqlite::Transaction<'_>,
    scope: &str,
    account_key: &str,
    amount: i64,
    credit: bool,
    fulfillment: Option<&str>,
) -> Result<i64, String> {
    let mut profile = transaction
        .query_row(
            "SELECT body FROM mcp_profiles WHERE account = ?1 AND profile_id = 'common_core'",
            [scope],
            |row| row.get::<_, String>(0),
        )
        .optional()
        .map_err(|error| format!("Could not read the wallet: {error}"))?
        .and_then(|raw| serde_json::from_str::<serde_json::Value>(&raw).ok())
        .unwrap_or_else(|| serde_json::json!({
            "_id": format!("{scope}-common_core"),
            "created": crate::og::iso8601(db::now()),
            "updated": crate::og::iso8601(db::now()),
            "rvn": 1,
            "wipeNumber": 1,
            "accountId": account_key,
            "profileId": "common_core",
            "version": "retrora_v1",
            "items": {},
            "stats": { "attributes": {} },
            "commandRevision": 1
        }));
    let current = profile["items"]["Currency:MtxPurchased"]["quantity"].as_i64().unwrap_or(0).max(0);
    let balance = if credit { current.saturating_add(amount).min(crate::gameplay::INFINITE_VBUCKS) } else { current };
    let mut coin = profile["items"]["Currency:MtxPurchased"].clone();
    if !coin.is_object() {
        coin = serde_json::json!({});
    }
    if !coin["attributes"].is_object() {
        coin["attributes"] = serde_json::json!({});
    }
    coin["templateId"] = serde_json::json!("Currency:MtxPurchased");
    coin["attributes"]["platform"] = serde_json::json!("Shared");
    coin["quantity"] = serde_json::json!(balance);
    profile["items"]["Currency:MtxPurchased"] = coin;
    if credit {
        if !profile["stats"].is_object() {
            profile["stats"] = serde_json::json!({});
        }
        if !profile["stats"]["attributes"].is_object() {
            profile["stats"]["attributes"] = serde_json::json!({});
        }
        if !profile["stats"]["attributes"]["in_app_purchases"].is_object() {
            profile["stats"]["attributes"]["in_app_purchases"] = serde_json::json!({});
        }
        if !profile["stats"]["attributes"]["in_app_purchases"]["fulfillmentCounts"].is_object() {
            profile["stats"]["attributes"]["in_app_purchases"]["fulfillmentCounts"] = serde_json::json!({});
        }
        let owned_key = format!("offer-vbucks-{amount}");
        let key = fulfillment.unwrap_or(owned_key.as_str());
        let prev = profile["stats"]["attributes"]["in_app_purchases"]["fulfillmentCounts"][&key].as_i64().unwrap_or(0);
        profile["stats"]["attributes"]["in_app_purchases"]["fulfillmentCounts"][&key] = serde_json::json!(prev + 1);
        profile["rvn"] = serde_json::json!(profile["rvn"].as_i64().unwrap_or(0) + 1);
        profile["commandRevision"] = serde_json::json!(profile["commandRevision"].as_i64().unwrap_or(0) + 1);
        profile["updated"] = serde_json::json!(crate::og::iso8601(db::now()));
        transaction.execute(
            "INSERT INTO mcp_profiles (account, profile_id, body) VALUES (?1, 'common_core', ?2)
             ON CONFLICT(account, profile_id) DO UPDATE SET body = excluded.body",
            rusqlite::params![scope, profile.to_string()],
        ).map_err(|error| format!("Could not save the wallet: {error}"))?;
    }
    Ok(balance)
}

#[derive(Default, Deserialize)]
struct ItemShopQuery {
    build: Option<String>,
}

#[derive(Deserialize)]
struct ItemShopPurchase {
    offer_id: String,
    purchase_id: String,
    #[serde(default)]
    build: Option<String>,
}

fn saved_game_profile(connection: &rusqlite::Connection, account: i64) -> Result<serde_json::Value, String> {
    let exists: bool = connection.query_row(
        "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type = 'table' AND name = 'mcp_profiles')",
        [], |row| row.get(0),
    ).map_err(|_| "Could not read the saved profile.".to_string())?;
    let raw = if exists {
        connection.query_row(
            "SELECT body FROM mcp_profiles WHERE account = ?1 AND profile_id = 'athena'",
            [format!("{account:032x}")], |row| row.get::<_, String>(0),
        ).optional().map_err(|_| "Could not read the saved profile.".to_string())?
    } else { None };
    let profile = raw.as_deref().map(serde_json::from_str::<serde_json::Value>).transpose()
        .map_err(|_| "The saved profile could not be decoded.".to_string())?;
    let number = |name: &str| profile.as_ref()
        .and_then(|profile| profile["stats"]["attributes"][name].as_u64())
        .filter(|value| *value <= 9_007_199_254_740_991);
    Ok(serde_json::json!({
        "available": profile.is_some(),
        "season": number("season_num"),
        "level": number("level"),
        "xp": number("xp"),
        "xp_to_next_level": null,
        "challenges": profile.as_ref().map(crate::mcp::web_daily_challenges),
        "rewards": null,
    }))
}

async fn get_offline_snapshot(State(state): State<AppState>, headers: HeaderMap) -> Response {
    let account = match state.authenticate(&headers) {
        Ok(account) => account,
        Err(response) => return response,
    };
    let connection = match state.db.lock() {
        Ok(connection) => connection,
        Err(_) => return problem(StatusCode::INTERNAL_SERVER_ERROR, "database", "The account database is unavailable."),
    };
    let table_exists: bool = connection.query_row(
        "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type = 'table' AND name = 'mcp_profiles')",
        [], |row| row.get(0),
    ).unwrap_or(false);
    let load_profile = |scope: &str, profile_id: &str| -> Option<serde_json::Value> {
        if !table_exists {
            return None;
        }
        let raw: String = connection.query_row(
            "SELECT body FROM mcp_profiles WHERE account = ?1 AND profile_id = ?2",
            [scope, profile_id],
            |row| row.get(0),
        ).ok()?;
        serde_json::from_str(&raw).ok()
    };
    let base = format!("{:032x}", account.id);
    let modern_key = format!("{base}@modern");
    let common_core = load_profile(&base, "common_core");
    let athena = load_profile(&base, "athena");
    let athena_modern = load_profile(&modern_key, "athena");
    let vbucks = common_core.as_ref()
        .and_then(|p| p["items"]["Currency:MtxPurchased"]["quantity"].as_i64())
        .unwrap_or(0);
    let mut skins = std::collections::BTreeSet::new();
    let mut gliders = std::collections::BTreeSet::new();
    let mut pickaxes = std::collections::BTreeSet::new();
    let mut emotes = std::collections::BTreeSet::new();
    let mut back_blings = std::collections::BTreeSet::new();
    let mut contrails = std::collections::BTreeSet::new();
    let mut wraps = std::collections::BTreeSet::new();
    let mut loading_screens = std::collections::BTreeSet::new();
    let mut music_packs = std::collections::BTreeSet::new();
    let mut sprays = std::collections::BTreeSet::new();
    let mut emoticons = std::collections::BTreeSet::new();
    let mut banners = std::collections::BTreeSet::new();
    let mut kicks = std::collections::BTreeSet::new();
    let mut companions = std::collections::BTreeSet::new();
    let mut toys = std::collections::BTreeSet::new();
    let mut auras = std::collections::BTreeSet::new();
    let mut pets = std::collections::BTreeSet::new();
    let mut battle_buses = std::collections::BTreeSet::new();
    for profile in [athena.as_ref(), athena_modern.as_ref()].into_iter().flatten() {
        if let Some(items) = profile["items"].as_object() {
            for (k, v) in items {
                let template = v["templateId"].as_str().unwrap_or(k.as_str());
                if let Some((kind, _)) = template.split_once(':') {
                    let norm = template.to_ascii_lowercase();
                    match kind {
                        "AthenaCharacter" => { skins.insert(template.to_string()); }
                        "AthenaGlider" => { gliders.insert(template.to_string()); }
                        "AthenaPickaxe" => { pickaxes.insert(template.to_string()); }
                        "AthenaDance" => { emotes.insert(template.to_string()); }
                        "AthenaBackpack" => { back_blings.insert(norm); }
                        "AthenaSkyDiveContrail" => { contrails.insert(norm); }
                        "AthenaItemWrap" => { wraps.insert(norm); }
                        "AthenaLoadingScreen" => { loading_screens.insert(norm); }
                        "AthenaMusicPack" => { music_packs.insert(norm); }
                        "AthenaSpray" => { sprays.insert(norm); }
                        "AthenaEmoji" => { emoticons.insert(norm); }
                        "BannerToken" => { banners.insert(norm); }
                        "CosmeticShoes" => { kicks.insert(norm); }
                        "CosmeticCompanion" => { companions.insert(norm); }
                        "AthenaToy" => { toys.insert(norm); }
                        "SparksAura" => { auras.insert(norm); }
                        "AthenaPet" | "AthenaPetCarrier" => { pets.insert(norm); }
                        "AthenaBattleBus" => { battle_buses.insert(norm); }
                        _ => {}
                    }
                }
            }
        }
    }
    let newest = match (athena.as_ref(), athena_modern.as_ref()) {
        (Some(a), Some(m)) => if m["updated"].as_str().unwrap_or("") >= a["updated"].as_str().unwrap_or("") { Some(m) } else { Some(a) },
        (a, m) => m.or(a),
    };
    let attrs = newest.map(|p| &p["stats"]["attributes"]);
    drop(connection);
    let gameplay = crate::player_settings::load_saved(&state.db, account.id).ok().flatten()
        .and_then(|s| serde_json::to_value(s).ok());
    let social_tags = crate::api::social::tags::native_account_tags(&state.db, account.id).unwrap_or_default();
    let looking_for_party = crate::api::social::tags::native_lfg_enabled(&state.db, account.id).unwrap_or(false);
    let counts = serde_json::json!({
        "skins": skins.len(),
        "back_blings": back_blings.len(),
        "pickaxes": pickaxes.len(),
        "gliders": gliders.len(),
        "contrails": contrails.len(),
        "wraps": wraps.len(),
        "emotes": emotes.len(),
        "loading_screens": loading_screens.len(),
        "music_packs": music_packs.len(),
        "sprays": sprays.len(),
        "emoticons": emoticons.len(),
        "banners": banners.len(),
        "kicks": kicks.len(),
        "companions": companions.len(),
        "toys": toys.len(),
        "auras": auras.len(),
        "pets": pets.len(),
        "battle_buses": battle_buses.len(),
    });
    let body = serde_json::json!({
        "username": account.username,
        "account_id": base,
        "is_admin": account.is_admin || db::is_owner(&account.username),
        "synced_at": crate::og::iso8601(db::now()),
        "vbucks": vbucks,
        "equipped": {
            "character": attrs.and_then(|a| a["favorite_character"].as_str()).unwrap_or(""),
            "glider": attrs.and_then(|a| a["favorite_glider"].as_str()).unwrap_or(""),
            "pickaxe": attrs.and_then(|a| a["favorite_pickaxe"].as_str()).unwrap_or(""),
            "backpack": attrs.and_then(|a| a["favorite_backpack"].as_str()).unwrap_or(""),
        },
        "counts": counts,
        "skins": skins.into_iter().collect::<Vec<_>>(),
        "gliders": gliders.into_iter().collect::<Vec<_>>(),
        "pickaxes": pickaxes.into_iter().collect::<Vec<_>>(),
        "emotes": emotes.into_iter().collect::<Vec<_>>(),
        "social_tags": social_tags,
        "looking_for_party": looking_for_party,
        "common_core": common_core,
        "athena": athena,
        "athena_modern": athena_modern,
        "gameplay": gameplay,
    });
    ([(axum::http::header::CACHE_CONTROL, "no-store")], Json(body)).into_response()
}

/// Accepts safe local/offline preferences (equipped loadout owned by this account, social tags,
/// LFG flag, and gameplay settings) and merges them onto the online account without allowing
/// client-forged V-Bucks or unowned cosmetics. Returns the fresh authoritative offline snapshot.
async fn push_offline_snapshot(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(payload): Json<serde_json::Value>,
) -> Response {
    let account = match state.authenticate(&headers) {
        Ok(account) => account,
        Err(response) => return response,
    };
    let base = format!("{:032x}", account.id);
    if let Some(equipped) = payload.get("equipped").and_then(|v| v.as_object()) {
        let mut updates: Vec<(&str, String)> = Vec::new();
        for (src_key, attr_key) in [
            ("character", "favorite_character"),
            ("glider", "favorite_glider"),
            ("pickaxe", "favorite_pickaxe"),
            ("backpack", "favorite_backpack"),
        ] {
            if let Some(val) = equipped.get(src_key).and_then(|v| v.as_str()) {
                let trimmed = val.trim();
                if !trimmed.is_empty() && trimmed.len() <= 160 {
                    updates.push((attr_key, trimmed.to_string()));
                }
            }
        }
        if !updates.is_empty() {
            if let Ok(conn) = state.db.lock() {
                for scope in [base.clone(), format!("{base}@modern")] {
                    let raw: Option<String> = conn
                        .query_row(
                            "SELECT body FROM mcp_profiles WHERE account = ?1 AND profile_id = 'athena'",
                            [&scope],
                            |row| row.get(0),
                        )
                        .ok();
                    let Some(raw) = raw else { continue };
                    let Ok(mut doc) = serde_json::from_str::<serde_json::Value>(&raw) else { continue };
                    let owned: std::collections::HashSet<String> = doc["items"]
                        .as_object()
                        .map(|items| {
                            items
                                .iter()
                                .map(|(k, v)| v["templateId"].as_str().unwrap_or(k.as_str()).to_ascii_lowercase())
                                .collect()
                        })
                        .unwrap_or_default();
                    let mut changed = false;
                    for (attr_key, template) in &updates {
                        let lower = template.to_ascii_lowercase();
                        if owned.contains(&lower) {
                            if doc["stats"]["attributes"].is_object() {
                                doc["stats"]["attributes"][*attr_key] = serde_json::Value::String(template.clone());
                                changed = true;
                            }
                        }
                    }
                    if changed {
                        if let Ok(body) = serde_json::to_string(&doc) {
                            let _ = conn.execute(
                                "UPDATE mcp_profiles SET body = ?1 WHERE account = ?2 AND profile_id = 'athena'",
                                rusqlite::params![body, scope],
                            );
                        }
                    }
                }
            }
        }
    }
    if let Some(gameplay) = payload.get("gameplay") {
        if let Ok(parsed) = serde_json::from_value::<crate::player_settings::PlayerSettings>(gameplay.clone()) {
            let _ = crate::player_settings::save(&state.db, account.id, &parsed);
        }
    }
    get_offline_snapshot(State(state), headers).await
}

async fn get_game_profile(State(state): State<AppState>, headers: HeaderMap) -> Response {
    let account = match state.authenticate(&headers) {
        Ok(account) => account,
        Err(response) => return response,
    };
    let connection = match state.db.lock() {
        Ok(connection) => connection,
        Err(_) => return problem(StatusCode::INTERNAL_SERVER_ERROR, "database", "The account database is unavailable."),
    };
    if let Err(error) = crate::mcp::ensure_web_dailies(&connection, account.id, &crate::og::iso8601(db::now())) {
        return problem(StatusCode::INTERNAL_SERVER_ERROR, "challenges", error);
    }
    match saved_game_profile(&connection, account.id) {
        Ok(profile) => ([(axum::http::header::CACHE_CONTROL, "no-store")], Json(profile)).into_response(),
        Err(error) => problem(StatusCode::INTERNAL_SERVER_ERROR, "profile", error),
    }
}

async fn get_chapter5_progress(State(state): State<AppState>, headers: HeaderMap) -> Response {
    let account = match state.authenticate(&headers) {
        Ok(account) => account,
        Err(response) => return response,
    };
    let connection = match state.db.lock() {
        Ok(connection) => connection,
        Err(_) => return problem(StatusCode::INTERNAL_SERVER_ERROR, "database", "The account database is unavailable."),
    };
    match chapter5_progress::progress(&connection, account.id) {
        Ok(progress) => ([(axum::http::header::CACHE_CONTROL, "no-store")], Json(progress)).into_response(),
        Err(_) => problem(StatusCode::INTERNAL_SERVER_ERROR, "progression", "Could not load Chapter 5 progression."),
    }
}

#[derive(Deserialize)]
struct StandingsOptions {
    zero_build: bool,
}

async fn get_chapter5_standings(State(state): State<AppState>, headers: HeaderMap, axum::extract::Query(options): axum::extract::Query<StandingsOptions>) -> Response {
    if let Err(response) = state.authenticate(&headers) { return response; }
    let connection = match state.db.lock() {
        Ok(connection) => connection,
        Err(_) => return problem(StatusCode::INTERNAL_SERVER_ERROR, "database", "The account database is unavailable."),
    };
    match chapter5_progress::standings(&connection, options.zero_build) {
        Ok(standings) => ([(axum::http::header::CACHE_CONTROL, "no-store")], Json(standings)).into_response(),
        Err(_) => problem(StatusCode::INTERNAL_SERVER_ERROR, "standings", "Could not load the Chapter 5 standings."),
    }
}

async fn get_chapter5_battlepass(State(state): State<AppState>, headers: HeaderMap) -> Response {
    let account = match state.authenticate(&headers) {
        Ok(account) => account,
        Err(response) => return response,
    };
    let connection = match state.db.lock() {
        Ok(connection) => connection,
        Err(_) => return problem(StatusCode::INTERNAL_SERVER_ERROR, "database", "The account database is unavailable."),
    };
    match chapter5_progress::battlepass(&connection, account.id) {
        Ok(bp) => ([(axum::http::header::CACHE_CONTROL, "no-store")], Json(bp)).into_response(),
        Err(_) => problem(StatusCode::INTERNAL_SERVER_ERROR, "battlepass", "Could not load the Chapter 5 Battle Pass."),
    }
}

async fn claim_chapter5_battlepass(State(state): State<AppState>, Path(tier): Path<usize>, headers: HeaderMap) -> Response {
    let account = match state.authenticate(&headers) {
        Ok(account) => account,
        Err(response) => return response,
    };
    let connection = match state.db.lock() {
        Ok(connection) => connection,
        Err(_) => return problem(StatusCode::INTERNAL_SERVER_ERROR, "database", "The account database is unavailable."),
    };
    match chapter5_progress::claim_battlepass(&connection, account.id, tier, db::now()) {
        Ok(Some(bp)) => ([(axum::http::header::CACHE_CONTROL, "no-store")], Json(bp)).into_response(),
        Ok(None) => problem(StatusCode::CONFLICT, "battlepass_tier_locked", "That Battle Pass reward is locked or needs more Battle Stars."),
        Err(error) => problem(StatusCode::INTERNAL_SERVER_ERROR, "battlepass", error),
    }
}

async fn get_winterfest_gifts(State(state): State<AppState>, headers: HeaderMap) -> Response {
    winterfest_gifts(&state, &headers, None)
}

async fn claim_winterfest_gift(State(state): State<AppState>, Path(day): Path<usize>, headers: HeaderMap) -> Response {
    winterfest_gifts(&state, &headers, Some(day))
}

fn winterfest_gifts(state: &AppState, headers: &HeaderMap, claim: Option<usize>) -> Response {
    let account = match state.authenticate(headers) {
        Ok(account) => account,
        Err(response) => return response,
    };
    let personal = match crate::player_settings::load_saved(&state.db, account.id) {
        Ok(settings) => settings,
        Err(error) => return problem(StatusCode::INTERNAL_SERVER_ERROR, "settings", error),
    };
    let rule = crate::og::winterfest_rule(personal.as_ref());
    let connection = match state.db.lock() {
        Ok(connection) => connection,
        Err(_) => return problem(StatusCode::INTERNAL_SERVER_ERROR, "database", "The account database is unavailable."),
    };
    match crate::mcp::web_winterfest_gifts(&connection, account.id, &rule, &crate::og::iso8601(db::now()), claim) {
        Ok(Some(gifts)) => ([(axum::http::header::CACHE_CONTROL, "no-store")], Json(gifts)).into_response(),
        Ok(None) => problem(StatusCode::CONFLICT, "winterfest_gift_locked", "That gift is not available."),
        Err(error) => problem(StatusCode::INTERNAL_SERVER_ERROR, "winterfest_gifts", error),
    }
}

async fn get_item_shop(State(state): State<AppState>, headers: HeaderMap, Query(query): Query<ItemShopQuery>) -> Response {
    let account = match state.authenticate(&headers) {
        Ok(account) => account,
        Err(response) => return response,
    };
    let settings = match crate::player_settings::load(&state.db, account.id) {
        Ok(settings) => settings,
        Err(error) => return problem(StatusCode::INTERNAL_SERVER_ERROR, "settings", error),
    };
    let account_key = format!("{:032x}", account.id);
    let (core, athena) = {
        let connection = match state.db.lock() {
            Ok(connection) => connection,
            Err(_) => return problem(StatusCode::INTERNAL_SERVER_ERROR, "database", "The account database is unavailable."),
        };
        if let Err(error) = connection.execute_batch(
            "CREATE TABLE IF NOT EXISTS mcp_profiles (
                account TEXT NOT NULL,
                profile_id TEXT NOT NULL,
                body TEXT NOT NULL,
                PRIMARY KEY (account, profile_id)
            );",
        ) {
            return problem(StatusCode::INTERNAL_SERVER_ERROR, "database", format!("Could not prepare the Locker: {error}"));
        }
        let load = |profile_id: &str| -> Result<serde_json::Value, rusqlite::Error> {
            let raw = connection.query_row(
                "SELECT body FROM mcp_profiles WHERE account = ?1 AND profile_id = ?2",
                rusqlite::params![account_key, profile_id],
                |row| row.get::<_, String>(0),
            ).optional()?;
            Ok(raw.and_then(|raw| serde_json::from_str(&raw).ok()).unwrap_or_else(|| serde_json::json!({ "items": {} })))
        };
        match (load("common_core"), load("athena")) {
            (Ok(core), Ok(athena)) => (core, athena),
            (Err(error), _) | (_, Err(error)) => return problem(StatusCode::INTERNAL_SERVER_ERROR, "database", format!("Could not read the Locker: {error}")),
        }
    };
    let gameplay = settings.gameplay();
    let mut balance = core["items"]["Currency:MtxPurchased"]["quantity"].as_i64().unwrap_or(0).max(0);
    if gameplay.vbucks == crate::gameplay::VBucks::Infinite {
        balance = crate::gameplay::INFINITE_VBUCKS;
    } else if gameplay.vbucks == crate::gameplay::VBucks::Custom
        && core["items"]["Currency:MtxPurchased"]["attributes"]["retrora_custom"].as_i64() != Some(gameplay.custom_vbucks)
    {
        balance = gameplay.custom_vbucks;
    }
    let mut owned_templates = athena["items"].as_object().into_iter().flat_map(|items| items.values())
        .filter_map(|item| item["templateId"].as_str().map(str::to_string)).collect::<Vec<_>>();
    match crate::cosmetics::game_owned_items(&state.db, account.id) {
        Ok(items) => owned_templates.extend(items.into_iter().map(|item| item.template)),
        Err(error) => return problem(StatusCode::INTERNAL_SERVER_ERROR, "database", error),
    }
    match crate::cosmetics::granted_to(&state.db, account.id) {
        Ok(items) => owned_templates.extend(items.into_iter().map(|item| item.template.unwrap_or(item.base))),
        Err(error) => return problem(StatusCode::INTERNAL_SERVER_ERROR, "database", error),
    }
    owned_templates.extend(crate::cosmetics::free_locker().iter().map(|item| item.template.clone()));
    owned_templates.sort();
    owned_templates.dedup();
    Json(serde_json::json!({
        "storefronts": crate::og::browser_shop_catalog_for(&state.db, &gameplay, query.build.as_deref()),
        "balance": balance,
        "owned_templates": owned_templates,
    })).into_response()
}

async fn purchase_item_shop(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(body): Json<ItemShopPurchase>,
) -> Response {
    let account = match state.authenticate(&headers) {
        Ok(account) => account,
        Err(response) => return response,
    };
    if body.offer_id.is_empty() || body.offer_id.len() > 128 || !body.offer_id.bytes().all(|byte| byte.is_ascii_alphanumeric() || byte == b'-' || byte == b'_') {
        return problem(StatusCode::BAD_REQUEST, "offer", "Choose an item currently shown in the Item Shop.");
    }
    if body.purchase_id.is_empty() || body.purchase_id.len() > 96 || !body.purchase_id.bytes().all(|byte| byte.is_ascii_alphanumeric() || byte == b'-' || byte == b'_') {
        return problem(StatusCode::BAD_REQUEST, "purchase", "The purchase confirmation is invalid.");
    }
    let settings = match crate::player_settings::load(&state.db, account.id) {
        Ok(settings) => settings,
        Err(error) => return problem(StatusCode::INTERNAL_SERVER_ERROR, "settings", error),
    };
    let gameplay = settings.gameplay();
    let account_key = format!("{:032x}", account.id);
    let existing = {
        let connection = match state.db.lock() {
            Ok(connection) => connection,
            Err(_) => return problem(StatusCode::INTERNAL_SERVER_ERROR, "database", "The account database is unavailable."),
        };
        if let Err(error) = connection.execute_batch(
            "CREATE TABLE IF NOT EXISTS item_shop_purchases (
                account_id INTEGER NOT NULL REFERENCES accounts(id) ON DELETE CASCADE,
                purchase_id TEXT NOT NULL,
                offer_id TEXT NOT NULL,
                template_id TEXT NOT NULL,
                price INTEGER NOT NULL,
                created_at INTEGER NOT NULL,
                PRIMARY KEY (account_id, purchase_id)
            );
            CREATE TABLE IF NOT EXISTS mcp_profiles (
                account TEXT NOT NULL,
                profile_id TEXT NOT NULL,
                body TEXT NOT NULL,
                PRIMARY KEY (account, profile_id)
            );",
        ) {
            return problem(StatusCode::INTERNAL_SERVER_ERROR, "database", format!("Could not prepare the Item Shop: {error}"));
        }
        let receipt = connection.query_row(
            "SELECT offer_id FROM item_shop_purchases WHERE account_id = ?1 AND purchase_id = ?2",
            rusqlite::params![account.id, body.purchase_id],
            |row| row.get::<_, String>(0),
        ).optional();
        match receipt {
            Ok(Some(offer_id)) if offer_id == body.offer_id => {
                let core = connection.query_row(
                    "SELECT body FROM mcp_profiles WHERE account = ?1 AND profile_id = 'common_core'",
                    [&account_key], |row| row.get::<_, String>(0),
                ).optional();
                match core {
                    Ok(raw) => Some(raw.and_then(|raw| serde_json::from_str::<serde_json::Value>(&raw).ok())
                        .map(|profile| profile["items"]["Currency:MtxPurchased"]["quantity"].as_i64().unwrap_or(0).max(0))
                        .unwrap_or(0)),
                    Err(error) => return problem(StatusCode::INTERNAL_SERVER_ERROR, "database", format!("Could not read the wallet: {error}")),
                }
            }
            Ok(Some(_)) => return problem(StatusCode::CONFLICT, "purchase", "That retry ID was already used for a different item."),
            Ok(None) => None,
            Err(error) => return problem(StatusCode::INTERNAL_SERVER_ERROR, "database", format!("Could not check the purchase: {error}")),
        }
    };
    if let Some(balance) = existing {
        return Json(serde_json::json!({ "balance": balance, "offer_id": body.offer_id, "replayed": true })).into_response();
    }
    let Some(offer) = crate::og::browser_shop_offer_for(&state.db, &gameplay, &body.offer_id, body.build.as_deref()) else {
        return problem(StatusCode::CONFLICT, "offer_expired", "That Item Shop offer is no longer available. Refresh the shop and try again.");
    };
    let now = db::now();
    let result = (|| -> Result<i64, (StatusCode, &'static str, String)> {
        let mut connection = state.db.lock().map_err(|_| (StatusCode::INTERNAL_SERVER_ERROR, "database", "The account database is unavailable.".into()))?;
        let transaction = connection.transaction().map_err(|error| (StatusCode::INTERNAL_SERVER_ERROR, "database", format!("Could not begin the purchase: {error}")))?;
        let prior = transaction.query_row(
            "SELECT offer_id FROM item_shop_purchases WHERE account_id = ?1 AND purchase_id = ?2",
            rusqlite::params![account.id, body.purchase_id], |row| row.get::<_, String>(0),
        ).optional().map_err(|error| (StatusCode::INTERNAL_SERVER_ERROR, "database", format!("Could not check the purchase: {error}")))?;
        if let Some(prior) = prior {
            if prior != body.offer_id {
                return Err((StatusCode::CONFLICT, "purchase", "That retry ID was already used for a different item.".into()));
            }
            let raw = transaction.query_row(
                "SELECT body FROM mcp_profiles WHERE account = ?1 AND profile_id = 'common_core'",
                [&account_key], |row| row.get::<_, String>(0),
            ).optional().map_err(|error| (StatusCode::INTERNAL_SERVER_ERROR, "database", format!("Could not read the wallet: {error}")))?;
            let balance = raw.and_then(|raw| serde_json::from_str::<serde_json::Value>(&raw).ok())
                .map(|profile| profile["items"]["Currency:MtxPurchased"]["quantity"].as_i64().unwrap_or(0).max(0)).unwrap_or(0);
            transaction.commit().map_err(|error| (StatusCode::INTERNAL_SERVER_ERROR, "database", format!("Could not confirm the retry: {error}")))?;
            return Ok(balance);
        }
        let load_profile = |scope: &str, profile_id: &str| -> Result<serde_json::Value, (StatusCode, &'static str, String)> {
            let raw = transaction.query_row(
                "SELECT body FROM mcp_profiles WHERE account = ?1 AND profile_id = ?2",
                rusqlite::params![scope, profile_id], |row| row.get::<_, String>(0),
            ).optional().map_err(|error| (StatusCode::INTERNAL_SERVER_ERROR, "database", format!("Could not read {profile_id}: {error}")))?;
            Ok(raw.and_then(|raw| serde_json::from_str(&raw).ok()).unwrap_or_else(|| serde_json::json!({
                "_id": format!("{account_key}-{profile_id}"),
                "created": crate::og::iso8601(now),
                "updated": crate::og::iso8601(now),
                "rvn": 1,
                "wipeNumber": 1,
                "accountId": account_key,
                "profileId": profile_id,
                "version": "retrora_v1",
                "items": {},
                "stats": { "attributes": {} },
                "commandRevision": 1
            })))
        };
        let mut core = load_profile(&account_key, "common_core")?;
        let mut athena = load_profile(&account_key, "athena")?;
        let modern = load_profile(&format!("{account_key}@modern"), "athena")?;
        if !core["items"].is_object() { core["items"] = serde_json::json!({}); }
        if !athena["items"].is_object() { athena["items"] = serde_json::json!({}); }
        let already_owned = [&athena, &modern].into_iter().flat_map(|profile| profile["items"].as_object().into_iter().flat_map(|items| items.values()))
            .filter_map(crate::mcp::persistent_locker_template)
            .any(|template| template.eq_ignore_ascii_case(&offer.template_id));
        if already_owned
            || gameplay.cosmetics == crate::gameplay::Cosmetics::All && crate::og::all_cosmetics().iter().any(|template| template.eq_ignore_ascii_case(&offer.template_id))
        {
            return Err((StatusCode::CONFLICT, "owned", "You already own this cosmetic.".into()));
        }
        let mut coin = core["items"]["Currency:MtxPurchased"].clone();
        if !coin.is_object() { coin = serde_json::json!({}); }
        if !coin["attributes"].is_object() { coin["attributes"] = serde_json::json!({}); }
        let stored = coin["quantity"].as_i64().unwrap_or(0).max(0);
        let mut balance = stored;
        if gameplay.vbucks == crate::gameplay::VBucks::Infinite {
            balance = balance.max(crate::gameplay::INFINITE_VBUCKS);
        } else if gameplay.vbucks == crate::gameplay::VBucks::Custom
            && coin["attributes"]["retrora_custom"].as_i64() != Some(gameplay.custom_vbucks)
        {
            balance = gameplay.custom_vbucks;
            coin["attributes"]["retrora_custom"] = serde_json::json!(gameplay.custom_vbucks);
        }
        if balance < offer.price {
            return Err((StatusCode::CONFLICT, "funds", format!("You need {} V-Bucks and have {}.", offer.price, balance)));
        }
        balance -= offer.price;
        coin["templateId"] = serde_json::json!("Currency:MtxPurchased");
        coin["attributes"]["platform"] = serde_json::json!("Shared");
        coin["quantity"] = serde_json::json!(balance);
        core["items"]["Currency:MtxPurchased"] = coin;
        athena["items"][&offer.template_id] = serde_json::json!({
            "templateId": offer.template_id,
            "attributes": { "item_seen": false, "favorite": false, "variants": [] },
            "quantity": 1,
        });
        for profile in [&mut core, &mut athena] {
            profile["rvn"] = serde_json::json!(profile["rvn"].as_i64().unwrap_or(0) + 1);
            profile["commandRevision"] = serde_json::json!(profile["commandRevision"].as_i64().unwrap_or(0) + 1);
            profile["updated"] = serde_json::json!(crate::og::iso8601(now));
        }
        for (profile_id, profile) in [("common_core", core), ("athena", athena)] {
            transaction.execute(
                "INSERT INTO mcp_profiles (account, profile_id, body) VALUES (?1, ?2, ?3)
                 ON CONFLICT(account, profile_id) DO UPDATE SET body = excluded.body",
                rusqlite::params![account_key, profile_id, profile.to_string()],
            ).map_err(|error| (StatusCode::INTERNAL_SERVER_ERROR, "database", format!("Could not save {profile_id}: {error}")))?;
        }
        transaction.execute(
            "INSERT INTO item_shop_purchases (account_id, purchase_id, offer_id, template_id, price, created_at) VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
            rusqlite::params![account.id, body.purchase_id, body.offer_id, offer.template_id, offer.price, now],
        ).map_err(|error| (StatusCode::INTERNAL_SERVER_ERROR, "database", format!("Could not record the purchase: {error}")))?;
        transaction.commit().map_err(|error| (StatusCode::INTERNAL_SERVER_ERROR, "database", format!("Could not finish the purchase: {error}")))?;
        Ok(balance)
    })();
    match result {
        Ok(balance) => Json(serde_json::json!({ "balance": balance, "offer_id": body.offer_id, "template": offer.template_id, "replayed": false })).into_response(),
        Err((status, code, error)) => problem(status, code, error),
    }
}

async fn get_player_gameplay(State(state): State<AppState>, headers: HeaderMap) -> Response {
    let account = match state.authenticate(&headers) {
        Ok(account) => account,
        Err(response) => return response,
    };
    match crate::player_settings::load(&state.db, account.id) {
        Ok(settings) => Json(settings).into_response(),
        Err(error) => problem(StatusCode::INTERNAL_SERVER_ERROR, "database", error),
    }
}

async fn patch_player_bots(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(update): Json<crate::player_settings::BotUpdate>,
) -> Response {
    let account = match state.authenticate(&headers) {
        Ok(account) => account,
        Err(response) => return response,
    };
    if update.bot_count > 99 || crate::gameplay::Difficulty::from_word(&update.bot_difficulty).is_none() {
        return problem(StatusCode::BAD_REQUEST, "settings", "Choose valid bot options.");
    }
    match crate::player_settings::save_bots(&state.db, account.id, update) {
        Ok(settings) => Json(settings).into_response(),
        Err(error) => problem(StatusCode::INTERNAL_SERVER_ERROR, "database", error),
    }
}

async fn put_player_gameplay(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(settings): Json<crate::player_settings::PlayerSettings>,
) -> Response {
    let account = match state.authenticate(&headers) {
        Ok(account) => account,
        Err(response) => return response,
    };
    if let Err(error) = settings.validate() {
        return problem(StatusCode::BAD_REQUEST, "settings", error);
    }
    match crate::player_settings::save(&state.db, account.id, &settings) {
        Ok(()) => Json(settings).into_response(),
        Err(error) => problem(StatusCode::INTERNAL_SERVER_ERROR, "database", error),
    }
}

// ---------------------------------------------------------------------------
// Builds
// ---------------------------------------------------------------------------

#[derive(Serialize)]
pub struct BuildSummary {
    id: String,
    name: String,
    game: String,
    season: String,
    description: String,
    /// Absolute URL of the manifest, which the client downloads from.
    manifest_url: String,
    bytes: u64,
}

fn summary(state: &AppState, build: &Build) -> BuildSummary {
    let bytes = chunker::load_manifest(&state.storage, &build.id)
        .map(|m| m.files.iter().map(|f| f.size).sum())
        .unwrap_or(0);
    BuildSummary {
        id: build.id.clone(),
        name: build.name.clone(),
        game: build.game.clone(),
        season: build.season.clone(),
        description: build.description.clone(),
        // Relative to wherever the client is pointed, so no public hostname is needed.
        manifest_url: format!("/api/v1/builds/{}/manifest", build.id),
        bytes,
    }
}

/// Whether this account may download the build.
fn allowed(account: &Account, build: &Build) -> bool {
    build.allowed.is_empty() || build.allowed.iter().any(|u| u.eq_ignore_ascii_case(&account.username))
}

async fn list_builds(State(state): State<AppState>, headers: HeaderMap) -> Response {
    let account = match state.authenticate(&headers) {
        Ok(a) => a,
        Err(response) => return response,
    };
    let builds = match db::list_builds(&state.db) {
        Ok(b) => b,
        Err(e) => return problem(StatusCode::INTERNAL_SERVER_ERROR, "database", &e),
    };
    let visible: Vec<BuildSummary> =
        builds.iter().filter(|b| allowed(&account, b)).map(|b| summary(&state, b)).collect();
    Json(visible).into_response()
}

async fn get_manifest(State(state): State<AppState>, headers: HeaderMap, Path(id): Path<String>) -> Response {
    let account = match state.authenticate(&headers) {
        Ok(a) => a,
        Err(response) => return response,
    };
    let Some(build) = db::build_by_id(&state.db, &id).ok().flatten() else {
        return problem(StatusCode::NOT_FOUND, "build", "No such build.");
    };
    if !allowed(&account, &build) {
        return problem(StatusCode::FORBIDDEN, "entitlement", "That build is not available on your account.");
    }
    match std::fs::read(chunker::manifest_path(&state.storage, &id)) {
        Ok(bytes) => ([(axum::http::header::CONTENT_TYPE, "application/json")], bytes).into_response(),
        Err(_) => problem(StatusCode::NOT_FOUND, "build", "That build has no manifest yet."),
    }
}

async fn get_chunk(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path((id, hash)): Path<(String, String)>,
) -> Response {
    let account = match state.authenticate(&headers) {
        Ok(a) => a,
        Err(response) => return response,
    };
    let Some(build) = db::build_by_id(&state.db, &id).ok().flatten() else {
        return problem(StatusCode::NOT_FOUND, "build", "No such build.");
    };
    if !allowed(&account, &build) {
        return problem(StatusCode::FORBIDDEN, "entitlement", "That build is not available on your account.");
    }
    match chunker::read_chunk(&state.storage, &id, &hash) {
        Ok(bytes) => ([(axum::http::header::CONTENT_TYPE, "application/octet-stream")], bytes).into_response(),
        Err(e) => problem(StatusCode::NOT_FOUND, "chunk", &e),
    }
}

#[derive(Deserialize)]
struct NewBuild {
    id: String,
    name: String,
    #[serde(default = "default_game")]
    game: String,
    #[serde(default)]
    season: String,
    #[serde(default)]
    description: String,
    /// Accounts allowed to download. Empty means everyone who can sign in.
    #[serde(default)]
    allowed: Vec<String>,
    /// Folder on the server holding the build. Only admins may set this.
    source_path: String,
}

fn default_game() -> String {
    "fortnite".into()
}

async fn create_build(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(body): Json<NewBuild>,
) -> Response {
    let account = match state.authenticate(&headers) {
        Ok(a) => a,
        Err(response) => return response,
    };
    if !account.is_admin {
        return problem(StatusCode::FORBIDDEN, "admin", "Only an admin can add builds.");
    }
    // Chunking is CPU-bound and can run for minutes; see `publish_build`.
    let outcome = tokio::task::spawn_blocking(move || publish_into(&state, &account, body)).await;
    match outcome {
        Ok(Ok(id)) => Json(serde_json::json!({ "ok": true, "id": id })).into_response(),
        Ok(Err((status, code, message))) => problem(status, &code, &message),
        Err(e) => problem(
            StatusCode::INTERNAL_SERVER_ERROR,
            "publish",
            &format!("The publish task failed: {e}"),
        ),
    }
}

/// Publishes a build on a blocking thread.
///
/// Chunking a 16 GB build takes minutes of pure CPU. Running that inside an async handler
/// starves the runtime, so every other request — including health checks and logins —
/// times out while one admin publishes. Moving it to a blocking worker keeps the server
/// responsive, and the client learns the id as soon as it starts rather than at the end.
async fn publish_build(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(id): Path<String>,
    Json(body): Json<serde_json::Value>,
) -> Response {
    let account = match state.authenticate(&headers) {
        Ok(a) => a,
        Err(response) => return response,
    };
    if !account.is_admin {
        return problem(StatusCode::FORBIDDEN, "admin", "Only an admin can publish builds.");
    }
    let source_path = body.get("source_path").and_then(|v| v.as_str()).unwrap_or("").to_string();
    let request = NewBuild {
        id,
        name: body.get("name").and_then(|v| v.as_str()).unwrap_or_default().to_string(),
        game: body.get("game").and_then(|v| v.as_str()).unwrap_or("fortnite").to_string(),
        season: body.get("season").and_then(|v| v.as_str()).unwrap_or_default().to_string(),
        description: body.get("description").and_then(|v| v.as_str()).unwrap_or_default().to_string(),
        allowed: body
            .get("allowed")
            .and_then(|v| v.as_array())
            .map(|a| a.iter().filter_map(|v| v.as_str().map(str::to_string)).collect())
            .unwrap_or_default(),
        source_path,
    };

    let outcome = tokio::task::spawn_blocking(move || publish_into(&state, &account, request)).await;
    match outcome {
        Ok(Ok(id)) => Json(serde_json::json!({ "ok": true, "id": id })).into_response(),
        Ok(Err((status, code, message))) => problem(status, &code, &message),
        Err(e) => problem(
            StatusCode::INTERNAL_SERVER_ERROR,
            "publish",
            &format!("The publish task failed: {e}"),
        ),
    }
}

type PublishError = (StatusCode, &'static str, String);

fn publish_into(state: &AppState, account: &Account, body: NewBuild) -> Result<String, PublishError> {
    if body.id.trim().is_empty() {
        return Err((StatusCode::BAD_REQUEST, "id", "A build needs an id.".to_string()));
    }
    if body.source_path.trim().is_empty() {
        return Err((
            StatusCode::BAD_REQUEST,
            "source",
            "Set source_path to the build folder on the server.".to_string(),
        ));
    }
    let source = std::path::PathBuf::from(&body.source_path);
    if !source.is_dir() {
        return Err((StatusCode::BAD_REQUEST, "source", "That folder does not exist on the server.".to_string()));
    }

    let id = body.id.trim().to_string();
    let manifest = chunker::publish(&source, &state.storage, &id)
        .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, "publish", e))?;
    let total: u64 = manifest.files.iter().map(|f| f.size).sum();

    let build = Build {
        id: id.clone(),
        name: if body.name.trim().is_empty() { id.clone() } else { body.name.trim().to_string() },
        game: body.game,
        season: body.season,
        description: body.description,
        allowed: body.allowed,
        uploaded_at: db::now(),
    };
    db::upsert_build(&state.db, &build).map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, "database", e))?;
    tracing::info!(admin = %account.username, build = %id, bytes = total, "published build");
    Ok(id)
}

// ---------------------------------------------------------------------------
// Presence
// ---------------------------------------------------------------------------

#[derive(Deserialize)]
struct PresenceBody {
    #[serde(default = "default_status")]
    status: String,
}

fn default_status() -> String {
    "in menus".into()
}

#[derive(Serialize)]
struct OnlinePlayer {
    username: String,
    status: String,
    /// Seconds since the last heartbeat, so the client can show "seen 2m ago".
    seconds_ago: i64,
    build_version: String,
}

async fn post_presence(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(body): Json<PresenceBody>,
) -> Response {
    let account = match state.authenticate(&headers) {
        Ok(a) => a,
        Err(response) => return response,
    };
    // The status is shown in the client, so bound its length.
    let version = crate::og::build_version_from_client(&body.status).or_else(|| {
        headers
            .get(axum::http::header::USER_AGENT)
            .and_then(|value| value.to_str().ok())
            .and_then(crate::og::build_version_from_client)
    });
    let status: String = body.status.chars().take(48).collect();
    if let Some(version) = version.as_deref() {
        if let Err(e) = db::note_presence_build(&state.db, &account.username, version) {
            return problem(StatusCode::INTERNAL_SERVER_ERROR, "database", &e);
        }
    }
    match db::touch_presence(&state.db, &account.username, &status) {
        Ok(()) => Json(serde_json::json!({ "ok": true })).into_response(),
        Err(e) => problem(StatusCode::INTERNAL_SERVER_ERROR, "database", &e),
    }
}

async fn get_presence(State(state): State<AppState>, headers: HeaderMap) -> Response {
    if let Err(response) = state.authenticate(&headers) {
        return response;
    }
    db::prune_presence(&state.db, 60 * 60 * 24).ok();
    match db::online_players(&state.db, PRESENCE_WINDOW) {
        Ok(players) => {
            let list: Vec<OnlinePlayer> = players
                .into_iter()
                .map(|p| {
                    let build_version = db::current_build_version(&p).to_string();
                    OnlinePlayer {
                        username: p.username,
                        status: p.status,
                        seconds_ago: (db::now() - p.last_seen).max(0),
                        build_version,
                    }
                })
                .collect();
            Json(list).into_response()
        }
        Err(e) => problem(StatusCode::INTERNAL_SERVER_ERROR, "database", &e),
    }
}

// ---------------------------------------------------------------------------
// Moderation: reports from players, bans and the review queue for admins
// ---------------------------------------------------------------------------

/// The signed-in account, if it may moderate: the owner, or an account with the admin flag.
pub(crate) fn require_admin(state: &AppState, headers: &HeaderMap) -> Result<Account, Response> {
    let account = state.authenticate(headers)?;
    if account.is_admin || db::is_owner(&account.username) {
        Ok(account)
    } else {
        Err(problem(StatusCode::FORBIDDEN, "admin", "Only an admin can do that."))
    }
}

/// An account named by its account name or by an in-game name (Fortnite first, then Roblox).
pub(crate) fn find_account(state: &AppState, name: &str) -> Result<Account, Response> {
    let name = name.trim();
    if name.is_empty() {
        return Err(problem(StatusCode::BAD_REQUEST, "target", "Say who."));
    }
    let who = db::username_from_login(name);
    let found = db::account_by_name(&state.db, who)
        .ok()
        .flatten()
        .or_else(|| db::account_by_game_name(&state.db, "fortnite", name).ok().flatten())
        .or_else(|| db::account_by_game_name(&state.db, "roblox", name).ok().flatten());
    found.ok_or_else(|| problem(StatusCode::NOT_FOUND, "target", format!("There is no player called {name}.")))
}

/// Text for a banned player: the reason, and when it ends.
pub fn ban_message(ban: &crate::moderation::Ban) -> String {
    match ban.expires_at {
        Some(end) => format!("This account is banned: {} (for another {} day(s)).", ban.reason, ((end - db::now()).max(0) + 86_399) / 86_400),
        None => format!("This account is banned: {}", ban.reason),
    }
}

#[derive(Deserialize)]
struct ReportBody {
    target: String,
    reason: String,
    #[serde(default)]
    detail: String,
}

/// `POST /api/v1/reports` - any signed-in player reports another.
async fn file_report(State(state): State<AppState>, headers: HeaderMap, Json(body): Json<ReportBody>) -> Response {
    let reporter = match state.authenticate(&headers) {
        Ok(a) => a,
        Err(response) => return response,
    };
    let target = match find_account(&state, &body.target) {
        Ok(a) => a,
        Err(response) => return response,
    };
    match crate::moderation::report(&state.db, reporter.id, target.id, &body.reason, &body.detail) {
        Ok(id) => Json(serde_json::json!({ "ok": true, "id": id })).into_response(),
        Err(e) => problem(StatusCode::BAD_REQUEST, "report", &e),
    }
}

#[derive(Deserialize)]
struct StatusQuery {
    status: Option<String>,
}

/// `GET /api/v1/admin/reports?status=open`
async fn admin_reports(
    State(state): State<AppState>,
    headers: HeaderMap,
    axum::extract::Query(q): axum::extract::Query<StatusQuery>,
) -> Response {
    if let Err(response) = require_admin(&state, &headers) {
        return response;
    }
    match crate::moderation::reports(&state.db, q.status.as_deref()) {
        Ok(list) => Json(list).into_response(),
        Err(e) => problem(StatusCode::INTERNAL_SERVER_ERROR, "database", &e),
    }
}

#[derive(Deserialize)]
struct ResolveBody {
    status: String,
}

/// `POST /api/v1/admin/reports/{id}/resolve`
async fn admin_resolve_report(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(id): Path<i64>,
    Json(body): Json<ResolveBody>,
) -> Response {
    let admin = match require_admin(&state, &headers) {
        Ok(a) => a,
        Err(response) => return response,
    };
    match crate::moderation::resolve_report(&state.db, id, &body.status, &admin.username) {
        Ok(true) => Json(serde_json::json!({ "ok": true })).into_response(),
        Ok(false) => problem(StatusCode::NOT_FOUND, "report", "There is no open report with that number."),
        Err(e) => problem(StatusCode::BAD_REQUEST, "report", &e),
    }
}

#[derive(Deserialize)]
struct BanBody {
    target: String,
    reason: String,
    /// Days the ban lasts; absent or 0 is for good.
    #[serde(default)]
    days: Option<i64>,
}

/// `POST /api/v1/admin/bans`
async fn admin_ban(State(state): State<AppState>, headers: HeaderMap, Json(body): Json<BanBody>) -> Response {
    let admin = match require_admin(&state, &headers) {
        Ok(a) => a,
        Err(response) => return response,
    };
    let target = match find_account(&state, &body.target) {
        Ok(a) => a,
        Err(response) => return response,
    };
    if body.reason.trim().is_empty() {
        return problem(StatusCode::BAD_REQUEST, "reason", "A ban needs a reason, which the player is shown.");
    }
    if target.id == admin.id {
        return problem(StatusCode::BAD_REQUEST, "target", "You can't ban yourself.");
    }
    if db::is_owner(&target.username) {
        return problem(StatusCode::FORBIDDEN, "target", "The owner can't be banned.");
    }
    if target.is_admin && !db::is_owner(&admin.username) {
        return problem(StatusCode::FORBIDDEN, "target", "Only the owner can ban another admin.");
    }
    match crate::moderation::ban(&state.db, target.id, &body.reason, &admin.username, body.days) {
        Ok(id) => {
            // Enforced from the database on the next request from the game or the launcher, so
            // nothing has to be told: a signed-in session is refused as soon as it asks.
            Json(serde_json::json!({ "ok": true, "id": id, "player": target.username })).into_response()
        }
        Err(e) => problem(StatusCode::INTERNAL_SERVER_ERROR, "database", &e),
    }
}

#[derive(Deserialize)]
struct MuteBody {
    target: String,
    /// Minutes the mute lasts; absent is for good.
    #[serde(default)]
    minutes: Option<i64>,
}

/// `POST /api/v1/admin/mutes`: stops a player's chat (the launcher's Admin page, on Retrora's servers).
async fn admin_mute(State(state): State<AppState>, headers: HeaderMap, Json(body): Json<MuteBody>) -> Response {
    let admin = match require_admin(&state, &headers) {
        Ok(a) => a,
        Err(response) => return response,
    };
    let target = match find_account(&state, &body.target) {
        Ok(a) => a,
        Err(response) => return response,
    };
    if db::is_owner(&target.username) {
        return problem(StatusCode::FORBIDDEN, "target", "The owner can't be muted.");
    }
    if target.is_admin && !db::is_owner(&admin.username) {
        return problem(StatusCode::FORBIDDEN, "target", "Only the owner can mute another admin.");
    }
    match crate::moderation::mute(&state.db, target.id, &admin.username, body.minutes) {
        Ok(()) => Json(serde_json::json!({ "ok": true, "player": target.username })).into_response(),
        Err(e) => problem(StatusCode::INTERNAL_SERVER_ERROR, "database", &e),
    }
}

/// `POST /api/v1/admin/mutes/{target}/lift`
async fn admin_unmute(State(state): State<AppState>, headers: HeaderMap, Path(target): Path<String>) -> Response {
    if let Err(response) = require_admin(&state, &headers) {
        return response;
    }
    let target = match find_account(&state, &target) {
        Ok(a) => a,
        Err(response) => return response,
    };
    match crate::moderation::unmute(&state.db, target.id) {
        Ok(_) => Json(serde_json::json!({ "ok": true, "player": target.username })).into_response(),
        Err(e) => problem(StatusCode::INTERNAL_SERVER_ERROR, "database", &e),
    }
}

async fn admin_voice_ban(State(state): State<AppState>, headers: HeaderMap, Json(body): Json<MuteBody>) -> Response {
    let admin = match require_admin(&state, &headers) {
        Ok(a) => a,
        Err(response) => return response,
    };
    let target = match find_account(&state, &body.target) {
        Ok(a) => a,
        Err(response) => return response,
    };
    if db::is_owner(&target.username) {
        return problem(StatusCode::FORBIDDEN, "target", "The owner can't be voice banned.");
    }
    if target.is_admin && !db::is_owner(&admin.username) {
        return problem(StatusCode::FORBIDDEN, "target", "Only the owner can voice ban another admin.");
    }
    match crate::moderation::voice_ban(&state.db, target.id, &admin.username, body.minutes) {
        Ok(()) => Json(serde_json::json!({ "ok": true, "player": target.username })).into_response(),
        Err(e) => problem(StatusCode::INTERNAL_SERVER_ERROR, "database", &e),
    }
}

async fn admin_unvoice_ban(State(state): State<AppState>, headers: HeaderMap, Path(target): Path<String>) -> Response {
    if let Err(response) = require_admin(&state, &headers) {
        return response;
    }
    let target = match find_account(&state, &target) {
        Ok(a) => a,
        Err(response) => return response,
    };
    match crate::moderation::unvoice_ban(&state.db, target.id) {
        Ok(_) => Json(serde_json::json!({ "ok": true, "player": target.username })).into_response(),
        Err(e) => problem(StatusCode::INTERNAL_SERVER_ERROR, "database", &e),
    }
}

/// `POST /api/v1/admin/bans/{target}/lift`
async fn admin_unban(State(state): State<AppState>, headers: HeaderMap, Path(target): Path<String>) -> Response {
    let admin = match require_admin(&state, &headers) {
        Ok(a) => a,
        Err(response) => return response,
    };
    let account = match find_account(&state, &target) {
        Ok(a) => a,
        Err(response) => return response,
    };
    match crate::moderation::unban(&state.db, account.id, &admin.username) {
        Ok(true) => Json(serde_json::json!({ "ok": true })).into_response(),
        Ok(false) => problem(StatusCode::NOT_FOUND, "ban", "That player isn't banned."),
        Err(e) => problem(StatusCode::INTERNAL_SERVER_ERROR, "database", &e),
    }
}

#[derive(Deserialize)]
struct BansQuery {
    #[serde(default)]
    all: bool,
}

/// `GET /api/v1/admin/bans` (active only; `?all=true` includes lifted and expired).
async fn admin_bans(
    State(state): State<AppState>,
    headers: HeaderMap,
    axum::extract::Query(q): axum::extract::Query<BansQuery>,
) -> Response {
    if let Err(response) = require_admin(&state, &headers) {
        return response;
    }
    match crate::moderation::list_bans(&state.db, !q.all) {
        Ok(list) => Json(list).into_response(),
        Err(e) => problem(StatusCode::INTERNAL_SERVER_ERROR, "database", &e),
    }
}

#[derive(Deserialize)]
struct FlagsQuery {
    target: Option<String>,
}

/// `GET /api/v1/admin/flags?target=name` - what the cheat detector has noticed.
async fn admin_flags(
    State(state): State<AppState>,
    headers: HeaderMap,
    axum::extract::Query(q): axum::extract::Query<FlagsQuery>,
) -> Response {
    if let Err(response) = require_admin(&state, &headers) {
        return response;
    }
    let account = match q.target.as_deref().filter(|t| !t.trim().is_empty()) {
        Some(name) => match find_account(&state, name) {
            Ok(a) => Some(a.id),
            Err(response) => return response,
        },
        None => None,
    };
    match crate::moderation::flags(&state.db, account) {
        Ok(list) => Json(list).into_response(),
        Err(e) => problem(StatusCode::INTERNAL_SERVER_ERROR, "database", &e),
    }
}

#[derive(Deserialize, Default)]
struct ClearFlagsBody {
    target: Option<String>,
}

/// `POST /api/v1/admin/flags/clear` - clears all flags, or one player's when `target` is set.
async fn admin_clear_flags(
    State(state): State<AppState>,
    headers: HeaderMap,
    body: Option<Json<ClearFlagsBody>>,
) -> Response {
    if let Err(response) = require_admin(&state, &headers) {
        return response;
    }
    let target = body.and_then(|Json(b)| b.target).filter(|t| !t.trim().is_empty());
    let account = match target.as_deref() {
        Some(name) => match find_account(&state, name) {
            Ok(a) => Some(a.id),
            Err(response) => return response,
        },
        None => None,
    };
    match crate::moderation::clear_flags(&state.db, account) {
        Ok(cleared) => Json(serde_json::json!({ "ok": true, "cleared": cleared })).into_response(),
        Err(e) => problem(StatusCode::INTERNAL_SERVER_ERROR, "database", &e),
    }
}

/// `POST /api/v1/admin/flags/{id}/clear` - deletes one flag by id.
async fn admin_delete_flag(
    State(state): State<AppState>,
    headers: HeaderMap,
    axum::extract::Path(id): axum::extract::Path<i64>,
) -> Response {
    if let Err(response) = require_admin(&state, &headers) {
        return response;
    }
    match crate::moderation::delete_flag(&state.db, id) {
        Ok(true) => Json(serde_json::json!({ "ok": true, "deleted": id })).into_response(),
        Ok(false) => problem(StatusCode::NOT_FOUND, "not_found", "No flag with that id."),
        Err(e) => problem(StatusCode::INTERNAL_SERVER_ERROR, "database", &e),
    }
}

async fn admin_site() -> Html<&'static str> {
    Html(include_str!("../../deploy/site/admin/index.html"))
}

#[derive(Deserialize)]
struct AccountsQuery {
    q: Option<String>,
    page: Option<usize>,
    limit: Option<usize>,
}

fn mod_sets(db: &db::Db) -> (std::collections::HashSet<i64>, std::collections::HashSet<i64>, std::collections::HashSet<i64>, std::collections::HashSet<i64>) {
    let banned = crate::moderation::list_bans(db, true)
        .unwrap_or_default()
        .into_iter()
        .map(|b| b.account_id)
        .collect();
    let muted = crate::moderation::list_mutes(db)
        .unwrap_or_default()
        .into_iter()
        .map(|m| m.account_id)
        .collect();
    let voice = crate::moderation::list_voice_bans(db)
        .unwrap_or_default()
        .into_iter()
        .map(|v| v.account_id)
        .collect();
    let restricted = crate::moderation::list_restricts(db)
        .unwrap_or_default()
        .into_iter()
        .map(|r| r.account_id)
        .collect();
    (banned, muted, voice, restricted)
}

fn account_row_fast(
    account: &db::AccountSummary,
    banned: &std::collections::HashSet<i64>,
    muted: &std::collections::HashSet<i64>,
    voice: &std::collections::HashSet<i64>,
    restricted: &std::collections::HashSet<i64>,
) -> serde_json::Value {
    serde_json::json!({
        "id": account.id,
        "username": account.username,
        "is_admin": account.is_admin || db::is_owner(&account.username),
        "created_at": account.created_at,
        "profiles": account.profiles,
        "signup_platform": if account.signup_platform.is_empty() { "Unknown" } else { &account.signup_platform },
        "banned": banned.contains(&account.id),
        "muted": muted.contains(&account.id),
        "voice_banned": voice.contains(&account.id),
        "restricted": restricted.contains(&account.id),
    })
}

fn account_row(db: &db::Db, account: &db::AccountSummary) -> serde_json::Value {
    let (banned, muted, voice, restricted) = mod_sets(db);
    account_row_fast(account, &banned, &muted, &voice, &restricted)
}

async fn admin_accounts(
    State(state): State<AppState>,
    headers: HeaderMap,
    axum::extract::Query(q): axum::extract::Query<AccountsQuery>,
) -> Response {
    if let Err(response) = require_admin(&state, &headers) {
        return response;
    }
    let needle = q.q.as_deref().unwrap_or("").trim().to_lowercase();
    match db::all_accounts(&state.db) {
        Ok(list) => {
            let (banned, muted, voice, restricted) = mod_sets(&state.db);
            let filtered: Vec<_> = list
                .iter()
                .filter(|account| needle.is_empty() || account.username.to_lowercase().contains(&needle))
                .collect();
            let total = filtered.len();
            let slice: Vec<_> = if let Some(limit) = q.limit.filter(|&l| l > 0 && l <= 500) {
                let page = q.page.unwrap_or(1).max(1);
                let start = (page - 1) * limit;
                filtered.into_iter().skip(start).take(limit).collect()
            } else {
                filtered
            };
            let rows: Vec<_> = slice
                .into_iter()
                .map(|account| account_row_fast(account, &banned, &muted, &voice, &restricted))
                .collect();
            (
                StatusCode::OK,
                [(axum::http::HeaderName::from_static("x-total-count"), total.to_string())],
                Json(rows),
            )
                .into_response()
        }
        Err(e) => problem(StatusCode::INTERNAL_SERVER_ERROR, "database", &e),
    }
}

async fn admin_delete_account(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(target): Path<String>,
) -> Response {
    let admin = match require_admin(&state, &headers) {
        Ok(account) => account,
        Err(response) => return response,
    };
    let found = match find_account(&state, &target) {
        Ok(account) => account,
        Err(response) => return response,
    };
    if db::is_owner(&found.username) {
        return problem(StatusCode::FORBIDDEN, "target", "The owner account cannot be deleted.");
    }
    if found.is_admin && !db::is_owner(&admin.username) {
        return problem(StatusCode::FORBIDDEN, "target", "Only the owner can delete an admin account.");
    }
    match db::delete_account(&state.db, found.id) {
        Ok(true) => Json(serde_json::json!({ "ok": true, "deleted": found.username })).into_response(),
        Ok(false) => problem(StatusCode::NOT_FOUND, "target", "Account not found."),
        Err(e) => problem(StatusCode::INTERNAL_SERVER_ERROR, "database", &e),
    }
}

#[derive(Deserialize)]
struct AdminMessageBody {
    message: String,
}

#[derive(Deserialize)]
struct AdminTrollBody {
    action: String,
}

fn ensure_admin_events(conn: &rusqlite::Connection) {
    let _ = conn.execute_batch(
        "CREATE TABLE IF NOT EXISTS admin_player_events (
            id         INTEGER PRIMARY KEY AUTOINCREMENT,
            account_id INTEGER NOT NULL,
            kind       TEXT NOT NULL,
            payload    TEXT NOT NULL,
            sent_by    TEXT NOT NULL,
            created_at INTEGER NOT NULL
        );
        CREATE INDEX IF NOT EXISTS admin_player_events_acc ON admin_player_events (account_id, created_at);",
    );
}

async fn admin_message_player(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(target): Path<String>,
    Json(body): Json<AdminMessageBody>,
) -> Response {
    let admin = match require_admin(&state, &headers) {
        Ok(account) => account,
        Err(response) => return response,
    };
    let msg = body.message.trim();
    if msg.is_empty() || msg.chars().count() > 280 {
        return problem(StatusCode::BAD_REQUEST, "message", "Enter a message between 1 and 280 characters.");
    }
    let found = match find_account(&state, &target) {
        Ok(account) => account,
        Err(response) => return response,
    };
    let Ok(conn) = state.db.lock() else {
        return problem(StatusCode::INTERNAL_SERVER_ERROR, "database", "Database unavailable.");
    };
    ensure_admin_events(&conn);
    match conn.execute(
        "INSERT INTO admin_player_events (account_id, kind, payload, sent_by, created_at) VALUES (?1, 'message', ?2, ?3, ?4)",
        rusqlite::params![found.id, msg, admin.username, db::now()],
    ) {
        Ok(_) => Json(serde_json::json!({ "ok": true, "player": found.username, "kind": "message", "message": msg })).into_response(),
        Err(e) => problem(StatusCode::INTERNAL_SERVER_ERROR, "database", &e.to_string()),
    }
}

async fn admin_troll_player(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(target): Path<String>,
    Json(body): Json<AdminTrollBody>,
) -> Response {
    let admin = match require_admin(&state, &headers) {
        Ok(account) => account,
        Err(response) => return response,
    };
    let action = body.action.trim().to_ascii_lowercase();
    let label = match action.as_str() {
        "confetti" => "Confetti burst",
        "dance" => "Force emote",
        "boing" => "Low-gravity bounce",
        "flip" => "Upside-down screen",
        "disco" => "Disco strobe",
        "fake_ban" => "Fake warning popup",
        _ => return problem(StatusCode::BAD_REQUEST, "troll", "Unknown troll action."),
    };
    let found = match find_account(&state, &target) {
        Ok(account) => account,
        Err(response) => return response,
    };
    if db::is_owner(&found.username) && !db::is_owner(&admin.username) {
        return problem(StatusCode::FORBIDDEN, "target", "Cannot troll the owner.");
    }
    let Ok(conn) = state.db.lock() else {
        return problem(StatusCode::INTERNAL_SERVER_ERROR, "database", "Database unavailable.");
    };
    ensure_admin_events(&conn);
    match conn.execute(
        "INSERT INTO admin_player_events (account_id, kind, payload, sent_by, created_at) VALUES (?1, 'troll', ?2, ?3, ?4)",
        rusqlite::params![found.id, action, admin.username, db::now()],
    ) {
        Ok(_) => Json(serde_json::json!({ "ok": true, "player": found.username, "kind": "troll", "action": action, "label": label })).into_response(),
        Err(e) => problem(StatusCode::INTERNAL_SERVER_ERROR, "database", &e.to_string()),
    }
}

async fn admin_account(State(state): State<AppState>, headers: HeaderMap, Path(target): Path<String>) -> Response {
    if let Err(response) = require_admin(&state, &headers) {
        return response;
    }
    let found = match find_account(&state, &target) {
        Ok(account) => account,
        Err(response) => return response,
    };
    match db::all_accounts(&state.db) {
        Ok(list) => match list.into_iter().find(|account| account.id == found.id) {
            Some(account) => Json(account_row(&state.db, &account)).into_response(),
            None => problem(StatusCode::NOT_FOUND, "target", "There is no player with that name."),
        },
        Err(e) => problem(StatusCode::INTERNAL_SERVER_ERROR, "database", &e),
    }
}

#[derive(Deserialize)]
struct AdminFlagBody {
    admin: bool,
}

async fn admin_set_admin(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(target): Path<String>,
    Json(body): Json<AdminFlagBody>,
) -> Response {
    let admin = match require_admin(&state, &headers) {
        Ok(account) => account,
        Err(response) => return response,
    };
    if !db::is_owner(&admin.username) {
        return problem(StatusCode::FORBIDDEN, "admin", "Only the owner can change administrator rights.");
    }
    let found = match find_account(&state, &target) {
        Ok(account) => account,
        Err(response) => return response,
    };
    if !body.admin && db::is_owner(&found.username) {
        return problem(StatusCode::FORBIDDEN, "target", "The owner always keeps admin.");
    }
    match db::set_admin(&state.db, &found.username, body.admin) {
        Ok(account) => Json(serde_json::json!({ "ok": true, "username": account.username, "is_admin": account.is_admin || db::is_owner(&account.username) })).into_response(),
        Err(e) => problem(StatusCode::BAD_REQUEST, "admin", &e),
    }
}

#[derive(Deserialize)]
struct PasswordBody {
    password: String,
}

async fn admin_set_password(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(target): Path<String>,
    Json(body): Json<PasswordBody>,
) -> Response {
    let admin = match require_admin(&state, &headers) {
        Ok(account) => account,
        Err(response) => return response,
    };
    if body.password.len() < 8 {
        return problem(StatusCode::BAD_REQUEST, "password", "Passwords need at least 8 characters.");
    }
    let found = match find_account(&state, &target) {
        Ok(account) => account,
        Err(response) => return response,
    };
    if db::is_owner(&found.username) && !db::is_owner(&admin.username) {
        return problem(StatusCode::FORBIDDEN, "target", "Only the owner can reset the owner password.");
    }
    if found.is_admin && !db::is_owner(&admin.username) && found.id != admin.id {
        return problem(StatusCode::FORBIDDEN, "target", "Only the owner can reset another admin's password.");
    }
    let hash = match crate::auth::hash_password(&body.password) {
        Ok(hash) => hash,
        Err(e) => return problem(StatusCode::INTERNAL_SERVER_ERROR, "password", &e),
    };
    match db::set_password(&state.db, &found.username, &hash) {
        Ok(account) => Json(serde_json::json!({ "ok": true, "username": account.username })).into_response(),
        Err(e) => problem(StatusCode::INTERNAL_SERVER_ERROR, "database", &e),
    }
}

async fn admin_mutes(State(state): State<AppState>, headers: HeaderMap) -> Response {
    if let Err(response) = require_admin(&state, &headers) {
        return response;
    }
    match crate::moderation::list_mutes(&state.db) {
        Ok(list) => Json(list).into_response(),
        Err(e) => problem(StatusCode::INTERNAL_SERVER_ERROR, "database", &e),
    }
}

async fn admin_voice_bans(State(state): State<AppState>, headers: HeaderMap) -> Response {
    if let Err(response) = require_admin(&state, &headers) {
        return response;
    }
    match crate::moderation::list_voice_bans(&state.db) {
        Ok(list) => Json(list).into_response(),
        Err(e) => problem(StatusCode::INTERNAL_SERVER_ERROR, "database", &e),
    }
}

async fn admin_restricts(State(state): State<AppState>, headers: HeaderMap) -> Response {
    if let Err(response) = require_admin(&state, &headers) {
        return response;
    }
    match crate::moderation::list_restricts(&state.db) {
        Ok(list) => Json(list).into_response(),
        Err(e) => problem(StatusCode::INTERNAL_SERVER_ERROR, "database", &e),
    }
}

async fn admin_restrict(State(state): State<AppState>, headers: HeaderMap, Json(body): Json<MuteBody>) -> Response {
    let admin = match require_admin(&state, &headers) {
        Ok(account) => account,
        Err(response) => return response,
    };
    let target = match find_account(&state, &body.target) {
        Ok(account) => account,
        Err(response) => return response,
    };
    if db::is_owner(&target.username) {
        return problem(StatusCode::FORBIDDEN, "target", "The owner can't be restricted.");
    }
    if target.is_admin && !db::is_owner(&admin.username) {
        return problem(StatusCode::FORBIDDEN, "target", "Only the owner can restrict another admin.");
    }
    match crate::moderation::restrict_public(&state.db, target.id, "RAC: public play restricted by an admin.", body.minutes) {
        Ok(()) => Json(serde_json::json!({ "ok": true, "player": target.username })).into_response(),
        Err(e) => problem(StatusCode::INTERNAL_SERVER_ERROR, "database", &e),
    }
}

async fn admin_unrestrict(State(state): State<AppState>, headers: HeaderMap, Path(target): Path<String>) -> Response {
    if let Err(response) = require_admin(&state, &headers) {
        return response;
    }
    let target = match find_account(&state, &target) {
        Ok(account) => account,
        Err(response) => return response,
    };
    match crate::moderation::unrestrict_public(&state.db, target.id) {
        Ok(_) => Json(serde_json::json!({ "ok": true, "player": target.username })).into_response(),
        Err(e) => problem(StatusCode::INTERNAL_SERVER_ERROR, "database", &e),
    }
}

#[cfg(test)]
mod username_tests {
    use super::username_verdict;

    #[tokio::test]
    async fn rename_username_requires_password_and_keeps_account_identity() {
        use axum::{body::Body, http::{Request, StatusCode, header}};
        use tower::ServiceExt;

        let dir = tempfile::tempdir().unwrap();
        let db = std::sync::Arc::new(std::sync::Mutex::new(crate::db::open(&dir.path().join("rename.db")).unwrap()));
        let password = "TestRenamePassword";
        let hash = crate::auth::hash_password(password).unwrap();
        let first = crate::db::create_account(&db, "RenameBefore", &hash, false).unwrap();
        let second = crate::db::create_account(&db, "AlreadyTaken", &hash, false).unwrap();
        let state = crate::auth::AppState {
            db: db.clone(),
            keys: crate::auth::Keys::load(&dir.path().join("signing.key")).unwrap(),
            storage: dir.path().to_path_buf(),
        };
        let access = state.keys.issue(&first).unwrap().0;
        let app = super::router().with_state(state);

        for (signed_in, name, supplied, expected) in [
            (false, "RenameAfter", password, StatusCode::UNAUTHORIZED),
            (true, "RenameAfter", "Incorrect", StatusCode::FORBIDDEN),
            (true, "alreadytaken", password, StatusCode::CONFLICT),
            (true, "Admin", password, StatusCode::BAD_REQUEST),
            (true, "RenameAfter", password, StatusCode::OK),
        ] {
            let mut request = Request::post("/api/v1/me/username").header(header::CONTENT_TYPE, "application/json");
            if signed_in {
                request = request.header(header::AUTHORIZATION, format!("Bearer {access}"));
            }
            let body = serde_json::json!({"username": name, "password": supplied});
            let response = app.clone().oneshot(request.body(Body::from(body.to_string())).unwrap()).await.unwrap();
            assert_eq!(response.status(), expected);
        }

        let response = app.oneshot(Request::get("/api/v1/me").header(header::AUTHORIZATION, format!("Bearer {access}"))
            .body(Body::empty()).unwrap()).await.unwrap();
        assert_eq!(response.status(), StatusCode::OK);
        let body = axum::body::to_bytes(response.into_body(), 4096).await.unwrap();
        let profile: serde_json::Value = serde_json::from_slice(&body).unwrap();
        assert_eq!(profile["username"], "RenameAfter");
        assert_eq!(crate::db::account_by_name(&db, "renameafter").unwrap().unwrap().id, first.id);
        assert!(crate::db::account_by_name(&db, "RenameBefore").unwrap().is_none());
        assert!(crate::db::username_taken(&db, "renamebefore").unwrap());
        assert!(crate::db::create_account(&db, "renamebefore", &hash, false).is_err());
        assert!(!crate::db::rename_account(&db, second.id, "renamebefore").unwrap());
        assert!(crate::db::rename_account(&db, first.id, "RenameBefore").unwrap());
    }

    #[tokio::test]
    async fn server_anticheat_ban_revokes_an_existing_account_session() {
        use axum::{body::Body, http::{Request, StatusCode, header}};
        use tower::ServiceExt;

        let dir = tempfile::tempdir().unwrap();
        let db = std::sync::Arc::new(std::sync::Mutex::new(crate::db::open(&dir.path().join("ban.db")).unwrap()));
        let player = crate::db::create_account(&db, "IntegrityFixture", "test-hash", false).unwrap();
        let state = crate::auth::AppState {
            db: db.clone(),
            keys: crate::auth::Keys::load(&dir.path().join("signing.key")).unwrap(),
            storage: dir.path().to_path_buf(),
        };
        let access = state.keys.issue(&player).unwrap().0;
        let app = super::router().with_state(state);
        let me = || Request::get("/api/v1/me").header(header::AUTHORIZATION, format!("Bearer {access}"))
            .body(Body::empty()).unwrap();
        let guard = crate::moderation::AntiCheat::with_limit(db.clone(), 2);
        guard.observe(player.id, "soft_aim_snap", "server fixture");
        guard.observe(player.id, "price_tamper", "server fixture");
        assert_eq!(app.clone().oneshot(me()).await.unwrap().status(), StatusCode::OK);

        guard.observe(player.id, "price_tamper", "server fixture");
        assert!(crate::moderation::active_ban(&db, player.id).unwrap().is_some());
        assert_eq!(app.clone().oneshot(me()).await.unwrap().status(), StatusCode::FORBIDDEN);
        assert!(crate::moderation::unban(&db, player.id, "fixture").unwrap());
        assert_eq!(app.oneshot(me()).await.unwrap().status(), StatusCode::OK);
    }

    #[tokio::test]
    async fn winterfest_gifts_route_authenticates_and_persists_claims() {
        use tower::ServiceExt;

        let dir = tempfile::tempdir().unwrap();
        let db = std::sync::Arc::new(std::sync::Mutex::new(crate::db::open(&dir.path().join("gifts.db")).unwrap()));
        let player = crate::db::create_account(&db, "GiftRouteTest", "test-hash", false).unwrap();
        crate::player_settings::save(&db, player.id, &crate::player_settings::PlayerSettings::default()).unwrap();
        let state = crate::auth::AppState {
            db,
            keys: crate::auth::Keys::load(&dir.path().join("signing.key")).unwrap(),
            storage: dir.path().to_path_buf(),
        };
        let access = state.keys.issue(&player).unwrap().0;
        let app = super::router().with_state(state);
        for (method, suffix, signed_in, expected, day_one) in [
            ("POST", "/1", false, axum::http::StatusCode::UNAUTHORIZED, None),
            ("GET", "", true, axum::http::StatusCode::OK, Some("available")),
            ("POST", "/15", true, axum::http::StatusCode::CONFLICT, None),
            ("POST", "/1", true, axum::http::StatusCode::OK, Some("claimed")),
            ("GET", "", true, axum::http::StatusCode::OK, Some("claimed")),
        ] {
            let mut request = axum::http::Request::builder()
                .method(method)
                .uri(format!("/api/v1/game/winterfest/gifts{suffix}"));
            if signed_in {
                request = request.header(axum::http::header::AUTHORIZATION, format!("Bearer {access}"));
            }
            let response = app.clone().oneshot(request.body(axum::body::Body::empty()).unwrap()).await.unwrap();
            assert_eq!(response.status(), expected);
            if let Some(status) = day_one {
                assert_eq!(response.headers()[axum::http::header::CACHE_CONTROL], "no-store");
                let raw = axum::body::to_bytes(response.into_body(), 4096).await.unwrap();
                let list: serde_json::Value = serde_json::from_slice(&raw).unwrap();
                assert_eq!(list["gifts"][0]["status"], status);
            }
        }
    }

    #[tokio::test]
    async fn admin_accounts_require_an_admin_and_never_return_a_password() {
        use axum::{body::Body, http::{Request, StatusCode, header}};
        use tower::ServiceExt;

        let dir = tempfile::tempdir().unwrap();
        let db = std::sync::Arc::new(std::sync::Mutex::new(crate::db::open(&dir.path().join("accounts.db")).unwrap()));
        let hash = crate::auth::hash_password("password123").unwrap();
        let owner = crate::db::create_account(&db, "HitBoyXx23", &hash, true).unwrap();
        let player = crate::db::create_account(&db, "alice", &hash, false).unwrap();
        let state = crate::auth::AppState {
            db: db.clone(),
            keys: crate::auth::Keys::load(&dir.path().join("signing.key")).unwrap(),
            storage: dir.path().to_path_buf(),
        };
        let owner_token = state.keys.issue(&owner).unwrap().0;
        let player_token = state.keys.issue(&player).unwrap().0;
        let app = super::router().with_state(state);

        let denied = app.clone().oneshot(Request::get("/api/v1/admin/accounts").header(header::AUTHORIZATION, format!("Bearer {player_token}")).body(Body::empty()).unwrap()).await.unwrap();
        assert_eq!(denied.status(), StatusCode::FORBIDDEN);

        let listed = app.clone().oneshot(Request::get("/api/v1/admin/accounts?q=ali").header(header::AUTHORIZATION, format!("Bearer {owner_token}")).body(Body::empty()).unwrap()).await.unwrap();
        assert_eq!(listed.status(), StatusCode::OK);
        let body = axum::body::to_bytes(listed.into_body(), 8192).await.unwrap();
        let rows: serde_json::Value = serde_json::from_slice(&body).unwrap();
        assert_eq!(rows.as_array().unwrap().len(), 1);
        assert_eq!(rows[0]["username"], "alice");
        assert!(rows[0].get("password_hash").is_none());

        let page = app.clone().oneshot(Request::get("/admin").body(Body::empty()).unwrap()).await.unwrap();
        assert_eq!(page.status(), StatusCode::OK);
        let html = axum::body::to_bytes(page.into_body(), 1 << 20).await.unwrap();
        let html = String::from_utf8_lossy(&html);
        assert!(html.contains("Retrora Admin"));
        assert!(html.contains("/api/v1/admin/accounts"));

        let ban = app.clone().oneshot(Request::post("/api/v1/admin/bans").header(header::AUTHORIZATION, format!("Bearer {owner_token}")).header(header::CONTENT_TYPE, "application/json").body(Body::from(r#"{"target":"alice","reason":"RAC test"}"#)).unwrap()).await.unwrap();
        assert_eq!(ban.status(), StatusCode::OK);
        let reset = app.oneshot(Request::post("/api/v1/admin/accounts/alice/password").header(header::AUTHORIZATION, format!("Bearer {owner_token}")).header(header::CONTENT_TYPE, "application/json").body(Body::from(r#"{"password":"newpass12"}"#)).unwrap()).await.unwrap();
        assert_eq!(reset.status(), StatusCode::OK);
    }

    #[tokio::test]
    async fn saved_game_profile_requires_authentication_and_uses_the_token_account() {
        let dir = tempfile::tempdir().unwrap();
        let db = std::sync::Arc::new(std::sync::Mutex::new(crate::db::open(&dir.path().join("profile.db")).unwrap()));
        let first = crate::db::create_account(&db, "ProfileFirst", "test-hash", false).unwrap();
        let second = crate::db::create_account(&db, "ProfileSecond", "test-hash", false).unwrap();
        let state = crate::auth::AppState {
            db,
            keys: crate::auth::Keys::load(&dir.path().join("signing.key")).unwrap(),
            storage: dir.path().to_path_buf(),
        };
        {
            let connection = state.db.lock().unwrap();
            connection.execute_batch("CREATE TABLE mcp_profiles (account TEXT, profile_id TEXT, body TEXT);").unwrap();
            connection.execute("INSERT INTO mcp_profiles VALUES (?1, 'athena', ?2)", rusqlite::params![format!("{:032x}", first.id), r#"{"stats":{"attributes":{"level":7,"season_num":1}}}"#]).unwrap();
        }
        let denied = super::get_game_profile(axum::extract::State(state.clone()), axum::http::HeaderMap::new()).await;
        assert_eq!(denied.status(), axum::http::StatusCode::UNAUTHORIZED);
        // A new account starts at Season 1's first level (`mcp::settle_season_one_level`).
        for (account, level) in [(&first, 7), (&second, 1)] {
            let access = state.keys.issue(account).unwrap().0;
            let mut headers = axum::http::HeaderMap::new();
            headers.insert(axum::http::header::AUTHORIZATION, format!("Bearer {access}").parse().unwrap());
            let response = super::get_game_profile(axum::extract::State(state.clone()), headers).await;
            assert_eq!(response.status(), axum::http::StatusCode::OK);
            assert_eq!(response.headers()[axum::http::header::CACHE_CONTROL], "no-store");
            let bytes = axum::body::to_bytes(response.into_body(), 4096).await.unwrap();
            let body: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
            assert_eq!(body["available"], true);
            assert_eq!(body["level"], level);
            assert_eq!(body["challenges"].as_array().unwrap().len(), 3);
        }
    }

    #[test]
    fn saved_game_profile_is_read_only_isolated_and_sanitized() {
        let connection = rusqlite::Connection::open_in_memory().unwrap();
        let missing = super::saved_game_profile(&connection, 1).unwrap();
        assert_eq!(missing["available"], false);
        let tables: i64 = connection.query_row("SELECT COUNT(*) FROM sqlite_master WHERE type = 'table'", [], |row| row.get(0)).unwrap();
        assert_eq!(tables, 0);
        connection.execute_batch("CREATE TABLE mcp_profiles (account TEXT, profile_id TEXT, body TEXT);").unwrap();
        let body = serde_json::json!({"stats":{"attributes":{"level":7,"xp":123,"season_num":1,"secret":"hidden"}},"accountId":"private","items":{"hero":{"attributes":{"level":99}}}}).to_string();
        connection.execute("INSERT INTO mcp_profiles VALUES (?1, 'athena', ?2)", rusqlite::params![format!("{:032x}", 1), body]).unwrap();
        let saved = super::saved_game_profile(&connection, 1).unwrap();
        assert_eq!(saved["level"], 7);
        assert_eq!(saved["xp"], 123);
        assert_eq!(saved["season"], 1);
        assert!(saved["rewards"].is_null());
        assert!(saved.get("items").is_none());
        assert!(saved.get("accountId").is_none());
        assert_eq!(super::saved_game_profile(&connection, 2).unwrap()["available"], false);
        connection.execute("UPDATE mcp_profiles SET body = ?1", [r#"{"stats":{"attributes":{"level":-1,"xp":9007199254740992,"season_num":"1"}}}"#]).unwrap();
        let invalid = super::saved_game_profile(&connection, 1).unwrap();
        assert!(invalid["level"].is_null());
        assert!(invalid["xp"].is_null());
        assert!(invalid["season"].is_null());
        connection.execute("UPDATE mcp_profiles SET body = 'invalid'", []).unwrap();
        assert!(super::saved_game_profile(&connection, 1).is_err());
    }

    #[test]
    fn verdicts_cover_invalid_reserved_taken_and_free() {
        assert_eq!(username_verdict("ab", false).0, false);
        assert_eq!(username_verdict("bad name", false).1, false);
        assert_eq!(username_verdict("Admin", false), (false, true, "That name is reserved."));
        assert_eq!(username_verdict("player_1", true), (false, true, "That username is taken."));
        assert_eq!(username_verdict("player_1", false), (true, true, ""));
    }

    #[test]
    fn public_server_status_is_sanitized_and_has_a_defined_unknown_state() {
        for status in ["online", "offline", "unknown"] {
            let payload = super::public_status_document(status);
            assert_eq!(payload["regions"][0]["id"], "europe");
            assert_eq!(payload["regions"][0]["status"], status);
            assert_eq!(payload["more_regions"], "coming_soon");
            assert!(payload.get("accounts").is_none());
        }
    }
}

#[cfg(test)]
mod match_reward_tests {
    /// "Earned in matches": each elimination or win pays once, into the stored wallet; other V-Bucks settings get nothing.
    #[test]
    fn match_rewards_pay_once_and_only_for_players_who_chose_them() {
        use crate::gameplay::MatchReward::{Elimination, Placement, Victory};
        let database = std::sync::Arc::new(std::sync::Mutex::new(crate::db::open(std::path::Path::new(":memory:")).unwrap()));
        let player = crate::db::create_account(&database, "Earner", "hash", false).unwrap();
        let key = format!("{:032x}", player.id);
        {
            let conn = database.lock().unwrap();
            conn.execute_batch("CREATE TABLE IF NOT EXISTS mcp_profiles (account TEXT NOT NULL, profile_id TEXT NOT NULL, body TEXT NOT NULL, PRIMARY KEY (account, profile_id));").unwrap();
            conn.execute(
                "INSERT INTO mcp_profiles (account, profile_id, body) VALUES (?1, 'common_core', ?2)",
                rusqlite::params![key, serde_json::json!({ "rvn": 3, "items": { "Currency:MtxPurchased": { "templateId": "Currency:MtxPurchased", "quantity": 100 } } }).to_string()],
            ).unwrap();
        }
        let mut settings = crate::player_settings::PlayerSettings::default();
        crate::player_settings::save(&database, player.id, &settings).unwrap();
        assert_eq!(super::reward_vbucks(&database, &player, Elimination, "m1-k7").unwrap(), None);
        settings.vbucks = "matches".into();
        crate::player_settings::save(&database, player.id, &settings).unwrap();
        assert_eq!(super::reward_vbucks(&database, &player, Elimination, "m1-k8").unwrap(), Some(150));
        assert_eq!(super::reward_vbucks(&database, &player, Elimination, "m1-k8").unwrap(), Some(150));
        assert_eq!(super::reward_vbucks(&database, &player, Victory, "m1-win").unwrap(), Some(450));
        assert_eq!(super::reward_vbucks(&database, &player, Placement(5), "m2-place").unwrap(), None);
        settings.vbucks = "quests_easy".into();
        crate::player_settings::save(&database, player.id, &settings).unwrap();
        assert_eq!(super::reward_vbucks(&database, &player, Placement(5), "m2-place").unwrap(), Some(510));
        assert_eq!(super::reward_vbucks(&database, &player, Placement(5), "m2-place").unwrap(), Some(510));
        assert_eq!(super::reward_vbucks(&database, &player, Placement(1), "m3-place").unwrap(), None);
        assert_eq!(super::reward_vbucks(&database, &player, Placement(26), "m4-place").unwrap(), None);
        assert!(super::reward_vbucks(&database, &player, Elimination, "").is_err());
        let conn = database.lock().unwrap();
        let modern: String = conn.query_row(
            "SELECT body FROM mcp_profiles WHERE account = ?1 AND profile_id = 'common_core'",
            [format!("{key}@modern")],
            |row| row.get(0),
        ).unwrap();
        assert_eq!(serde_json::from_str::<serde_json::Value>(&modern).unwrap()["items"]["Currency:MtxPurchased"]["quantity"], 410);
    }
}

#[cfg(test)]
mod ordinary_mfa_guard_tests {
    use super::*;
    use tower::ServiceExt;

    #[tokio::test]
    async fn live_rest_password_and_refresh_refuse_enrolled_account_only() {
        let dir = tempfile::tempdir().unwrap();
        let db = std::sync::Arc::new(std::sync::Mutex::new(db::open(&dir.path().join("fixture.sqlite")).unwrap()));
        let hash = auth::hash_password("fixture-only-pass").unwrap();
        let enrolled = db::create_account(&db, "fixture_enrolled", &hash, false).unwrap();
        let ordinary = db::create_account(&db, "fixture_ordinary", &hash, false).unwrap();
        let keys = auth::Keys::load(&dir.path().join("fixture-key")).unwrap();
        let state = AppState { db: db.clone(), keys: keys.clone(), storage: dir.path().to_owned() };
        let app = axum::Router::new().route("/login", axum::routing::post(login))
            .route("/refresh", axum::routing::post(refresh)).with_state(state.clone());
        let prior = Session::new(&state, &enrolled).unwrap();
        let after_failure = Session::new(&state, &enrolled).unwrap();
        {
            let connection = db.lock().unwrap();
            connection.execute("CREATE TABLE mfa_factor_v1(account BLOB PRIMARY KEY)", []).unwrap();
            connection.execute("INSERT INTO mfa_factor_v1 VALUES(?1)", rusqlite::params![enrolled.id.to_be_bytes()]).unwrap();
        }
        assert!(keys.verify(&db, &prior.access).is_err());
        async fn post(app: axum::Router, path: &str, body: serde_json::Value) -> (StatusCode, serde_json::Value) {
            let response = app.oneshot(axum::http::Request::post(path)
                .header("content-type", "application/json")
                .body(axum::body::Body::from(body.to_string())).unwrap()).await.unwrap();
            let status = response.status();
            let bytes = axum::body::to_bytes(response.into_body(), 4096).await.unwrap();
            (status, serde_json::from_slice(&bytes).unwrap())
        }
        for (path, body) in [
            ("/login", serde_json::json!({"username":enrolled.username,"password":"fixture-only-pass"})),
            ("/refresh", serde_json::json!({"refresh":prior.refresh})),
        ] {
            let (status, response) = post(app.clone(), path, body).await;
            assert_eq!(status, StatusCode::FORBIDDEN);
            assert!(response.get("access").is_none() && response.get("refresh").is_none());
        }
        let (status, response) = post(app.clone(), "/login", serde_json::json!({"username":ordinary.username,"password":"fixture-only-pass"})).await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(keys.verify(&db, response["access"].as_str().unwrap()).unwrap().id, ordinary.id);
        db.lock().unwrap().execute("ALTER TABLE mfa_factor_v1 RENAME COLUMN account TO unavailable", []).unwrap();
        let (status, failure) = post(app, "/refresh", serde_json::json!({"refresh":after_failure.refresh})).await;
        assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE);
        assert!(failure.get("access").is_none() && failure.get("refresh").is_none());
    }
}
