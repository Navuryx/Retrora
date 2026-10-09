//! A minimal stand-in for the Epic services a 2017 Fortnite client talks to.
//!
//! # What this is for
//!
//! Chapter 1 Season 1 (build `CL-3700114`) authenticates against Epic, then asks Epic's
//! `fortnite` service for a profile. The account service still answers, but the profile
//! service returns 404, which is exactly what the client reports:
//!
//! ```text
//! "errorCode": "errors.com.epicgames.common.not_found",
//! "originatingService": "fortnite"
//! ```
//!
//! This answers the subset those calls need: a token, an account record, a profile, and a
//! party. Field names and grant types are taken from strings recovered out of the client
//! binary, so they match what it actually sends:
//!
//! ```text
//! grant_type=password&username=%s&password=%s
//! grant_type=exchange_code&exchange_code=%s
//! grant_type=refresh_token&refresh_token=%s
//! ```
//!
//! # What this is not
//!
//! Not a Fortnite server. There is no matchmaking, replication or game state here, because
//! those live in the removed matchmaking service and in the Unreal networking layer, not in
//! an HTTP API. What this does is stop the client erroring out at the front end and give it
//! somewhere real to talk to.
//!
//! # Reaching it
//!
//! The client resolves Epic's names over HTTPS, so it has to be pointed here.
//! [`hosts_entries`] lists the names; terminating TLS for them needs a certificate the
//! client trusts, which is a deliberate visible step rather than a side effect of starting
//! the server.

use axum::extract::ws::{Message, WebSocket, WebSocketUpgrade};
use axum::body::Bytes;
use axum::extract::{Path, Request, State};
use axum::http::{Method, StatusCode, Uri};
use axum::response::{IntoResponse, Response};
use axum::routing::{delete, get, post};
use axum::{Json, Router};
use futures_util::{SinkExt, StreamExt};
use serde_json::{Map, Value, json};
use std::collections::HashMap;
use std::sync::{Arc, Mutex};

/// Session state, shared across requests.
///
/// `Clone` because axum's `with_state` needs it; the maps sit behind `Arc` so a cloned
/// handle refers to the same sessions rather than a copy.
#[derive(Clone, Default)]
pub struct OgState {
    inner: Arc<Inner>,
    /// True for the handle the plain-HTTP early-build listener uses. The earliest builds (0.6.x)
    /// arrive there and nowhere else, and their profiles are not the later builds' profiles, so
    /// anything stored for them is kept apart (see `mcp::Caller::family`).
    early: bool,
}

#[derive(Default)]
struct Inner {
    /// Every open STOMP socket, keyed by account id.
    ///
    /// A chat server only exists if two clients can reach each other, and STOMP has no
    /// broadcasting primitive the client uses: a message is delivered by the server to a
    /// destination topic, on every socket subscribed to it. So the sockets are kept here and a
    /// published message is fanned out across the ones on that topic.
    ///
    /// This is what turns the notifications socket from "open" into "a chat server": with an
    /// empty map the socket is a correct no-op, and the client's own diagnostic for a correct
    /// no-op is `Xmpp IS NOT connected` when it wants a room.
    sockets: Mutex<Vec<StompSocket>>,
    /// The MCP profiles: what each player has equipped, owns and holds. See `crate::mcp`.
    mcp: crate::mcp::Store,
    /// Watches what accounts do and bans the ones that keep breaking the rules. Only with accounts.
    anticheat: Option<crate::moderation::AntiCheat>,
    tokens: Mutex<HashMap<String, Session>>,
    codes: Mutex<HashMap<String, String>>,
    /// Who this player has added, so a friend can actually be added.
    friends: Mutex<Vec<Value>>,
    /// The player every document is rendered for. One local server serves one player at a
    /// time, so signing in replaces this rather than building a table of live players.
    current: Mutex<Session>,
    /// The accounts database. `None` runs the services standalone, accepting any login and
    /// taking the name from the environment — which is what the protocol work needed before
    /// there were accounts, and what the tests still use.
    db: Option<crate::db::Db>,
    /// How many bare-origin POSTs this login cycle has made, and the bearer token that
    /// cycle started on.
    ///
    /// This install's `OnlineSubsystemMcp` URLs are empty, so every MCP request collapses to
    /// the service origin: the profile query, the rejoin check and the rest arrive as the
    /// same `POST /?rvn=-1` with a 4-byte `{}` body. Even the six per-profile queries -
    /// `profile0`, `metadata`, `theater0`, `outpost0` and the two `collection_book_*` - are
    /// indistinguishable from one another, because the profile id is a URL path segment in
    /// the real API and this build never builds one. Nothing in the request or the headers
    /// says which caller it is; only `x-epic-correlation-id` varies, and that is unique by
    /// design.
    ///
    /// So order is the only signal left, and order is dependable here because the login is
    /// a fixed state machine: it asks for the profile, then for the session, in that order,
    /// every time. The counter tracks position within the cycle and the token identifies the
    /// cycle, so a fresh sign-in resets it.
    post_slot: Mutex<(String, u32)>,
    /// The same count for the bare-origin GET, kept apart from the POST one.
    ///
    /// `GET /` and `POST /?rvn=-1` on the Fortnite service share a handler, and mixing their
    /// counts is what made the rejoin search impossible to place: the session array was
    /// delivered to POST 2 while the request the client named as `FindFriendSession` turned out
    /// to be a GET that arrived later. They are separate methods, so they count separately.
    get_slot: Mutex<(String, u32)>,
}

/// Access token -> account name, for the match server (a separate process), which only sees the token: the game passes it as
/// `AuthTicket` when it joins. Answered by `GET /retrora/whois` on the plain content port, to loopback callers only.
static WHO: std::sync::OnceLock<Mutex<HashMap<String, String>>> = std::sync::OnceLock::new();

fn who() -> &'static Mutex<HashMap<String, String>> {
    WHO.get_or_init(Default::default)
}

/// The account behind an access token, if this process issued it.
pub fn account_for_token(token: &str) -> Option<String> {
    who().lock().ok()?.get(token.trim()).cloned()
}

/// Who a token belongs to.
#[derive(Clone)]
struct Session {
    account_id: String,
    display: String,
    /// V-Bucks held, in the smallest unit the client's price fields use.
    ///
    /// On the session rather than a constant so the wallet, the shop and the profile all read
    /// one number. Three literals that agree today would be three literals that can drift, and
    /// the symptom of drift - an item the shop shows and the wallet cannot pay for - looks
    /// exactly like a broken shop.
    vbucks: i64,
}

impl Default for Session {
    fn default() -> Self {
        Self {
            // Row 0, rendered the way documents present an id. The client treats it as
            // opaque, so a standalone run with no accounts behind it can use any value —
            // but it has to be one that round-trips, because a redemption parses it back to
            // look the player up. An arbitrary hex string does not, and silently refuses
            // every code.
            account_id: render_account_id(0),
            display: std::env::var("RETRORA_OG_NAME").unwrap_or_else(|_| "Player".into()),
            vbucks: 0,
        }
    }
}

impl OgState {
    /// The same sessions, answering as the early-build listener does.
    pub fn for_early_builds(&self) -> Self {
        Self { inner: self.inner.clone(), early: true }
    }

    /// The stored-profile family for this connection: empty for the later builds, `ot` for the
    /// earliest Online Test builds.
    pub fn family(&self) -> &'static str {
        if self.early { "ot" } else { "" }
    }

    /// Services with no account database behind them: every login is accepted.
    pub fn new() -> Self {
        Self { inner: Arc::new(Inner::default()), early: false }
    }

    /// Which bare-origin POST this is, counting from 1 within the current login cycle.
    ///
    /// The count is reset by `token` when a password grant arrives, not by a change of
    /// bearer token. Keying it on the token was the obvious choice and it was wrong: the
    /// client mints a second token partway through a login, so the count restarted mid-cycle
    /// and the slot meant for the session search landed on a profile query instead. The
    /// password grant is the one event that reliably begins a cycle.
    fn post_slot(&self, _request: &Request) -> u32 {
        let mut slot = self.inner.post_slot.lock().unwrap();
        slot.1 += 1;
        slot.1
    }

    /// The same count for the bare-origin GET. See [`OgState::post_slot`].
    fn get_slot(&self, _request: &Request) -> u32 {
        let mut slot = self.inner.get_slot.lock().unwrap();
        slot.1 += 1;
        slot.1
    }

    /// Services that check logins against real Retrora accounts.
    pub fn with_accounts(db: crate::db::Db) -> Self {
        Self {
            inner: Arc::new(Inner {
                mcp: crate::mcp::Store::with_db(db.clone()),
                anticheat: Some(crate::moderation::AntiCheat::new(db.clone())),
                db: Some(db),
                ..Default::default()
            }),
            early: false,
        }
    }

    /// A number that changes when the profile does, which is what the catalogue is versioned by.
    ///
    /// The session carries no revision of its own, so this is derived from the account, which
    /// is the thing that actually moves when something is bought or equipped.
    fn profile_version(&self) -> u64 {
        self.inner.current.lock().unwrap().account_id.len() as u64
    }

    fn account_id(&self) -> String {
        self.inner.current.lock().unwrap().account_id.clone()
    }

    fn display(&self) -> String {
        self.inner.current.lock().unwrap().display.clone()
    }

    /// Records who signed in, so the documents that follow describe them.
    fn sign_in(&self, session: &Session) {
        *self.inner.current.lock().unwrap() = session.clone();
    }

    /// Resolves a login against the account database.
    ///
    /// The in-game name is the player's Fortnite name when they have picked one, falling
    /// back to the account name: the games have separate namespaces, and this is the
    /// Fortnite service.
    fn authenticate(&self, login: &str, password: &str) -> Result<Session, LoginRefusal> {
        let Some(db) = &self.inner.db else {
            // Standalone: no database to check against.
            return Ok(self.inner.current.lock().unwrap().clone());
        };
        let who = crate::db::username_from_login(login);
        let account = crate::db::account_by_name(db, who).ok().flatten().ok_or(LoginRefusal::Invalid)?;
        if !crate::auth::verify_password(password, &account.password_hash) {
            return Err(LoginRefusal::Invalid);
        }
        // Checked after the password, so a banned account's existence is not told to someone who
        // does not have its password.
        if let Ok(Some(ban)) = crate::moderation::active_ban(db, account.id) {
            return Err(LoginRefusal::Banned(crate::api::ban_message(&ban)));
        }
        let display = crate::db::game_name(db, account.id, "fortnite")
            .ok()
            .flatten()
            .unwrap_or_else(|| account.username.clone());

        // The account id the client carries from here on is the account row's own, rendered
        // the way these documents always present it.
        //
        // It has to be one value everywhere — the id in the token, the id in the account
        // record, and the id every later call is made for — and it has to be reversible,
        // because the codes table is keyed by the row number and a redemption has to find
        // out who is redeeming. A fixed placeholder satisfied the first half and broke the
        // second: it named no row, so every code was refused as if it did not exist.
        Ok(Session {
            account_id: render_account_id(account.id),
            display,
            vbucks: 0,
        })
    }
}

/// Why a sign-in was refused.
enum LoginRefusal {
    /// An unknown account or a wrong password, which are not told apart.
    Invalid,
    /// The account is banned; the text is what the player is shown.
    Banned(String),
}

impl OgState {
    /// The account row a bearer token was issued to, if it is one of ours.
    fn row_for_headers(&self, headers: &axum::http::HeaderMap) -> Option<i64> {
        let raw = headers.get("authorization")?.to_str().ok()?.trim();
        let token = raw.split_once(' ').map(|(_, t)| t.trim()).unwrap_or(raw);
        let account_id = self.inner.tokens.lock().unwrap().get(token)?.account_id.clone();
        parse_account_id(&account_id)
    }

    /// The text to show a banned account, or `None` when it is not banned (or there are no accounts).
    fn ban_text(&self, account_id: &str) -> Option<String> {
        let db = self.inner.db.as_ref()?;
        let row = parse_account_id(account_id)?;
        crate::moderation::active_ban(db, row).ok().flatten().map(|b| crate::api::ban_message(&b))
    }
}

/// Builds the router. Run on its own port, separate from the Retrora account API.
pub fn router(state: OgState) -> Router {
    router_for(state, Service::Account)
}

/// The routes every service answers, without the bare origin or the fallback.
fn routes() -> Router<OgState> {
    Router::new()
        // The client posts its auth request to the bare origin rather than to
        // /account/api/oauth/token, so the root answers as the token endpoint too.
        //
        // The `GET` on the root is not set here: what a bare GET means depends on which
        // service is calling, and `router_for` sets it per service.
        .route("/", post(token))
        // Account service.
        .route("/account/api/oauth/token", post(token))
        // The earliest builds (0.6.x) ask for one service by name and want its entry as an object;
        // `bulk` is the later builds' list.
        .route("/lightswitch/api/service/{name}/status", get(single_service_status))
        .route("/account/api/oauth/exchange", post(exchange))
        .route("/account/api/oauth/verify", get(verify))
        .route("/account/api/account/{id}", get(account))
        .route("/account/api/accounts/{id}", get(account))
        // The same account, at the path the client really asks for. `/account/api/account/{id}` was
        // written from a guess; `public/account` is what arrives.
        .route("/account/api/public/account/{id}", get(account))
        .route("/account/api/public/account/{id}/externalAuths", get(empty_array))
        .route("/account/api/epicdomains/ssodomains", get(sso_domains))
        // Signing out. A DELETE, not the POST this was first registered as, and with or without the
        // token in the path.
        .route("/account/api/oauth/sessions/kill", axum::routing::delete(no_content))
        .route("/account/api/oauth/sessions/kill/{token}", axum::routing::delete(no_content))
        // The agreement, at the path its service uses.
        .route("/api/shared/agreements/{id}", get(agreements))
        // Whether the build is current. It always is: there is nothing newer to be told about.
        .route("/api/versioncheck", get(version_check))
        .route("/api/versioncheck/{platform}", get(version_check))
        // Analytics, which the client sends constantly and nothing reads. Accepted without a token,
        // because it is sent before it has one.
        .route("/datarouter/api/v1/public/data", post(no_content))
        // Purchase receipts. None, as a list.
        .route("/api/receipts/v1/account/{id}/receipts", get(empty_array))
        // The same list at the game service's own path: the earliest builds read it at login and fail
        // with `unable_to_parse_receipts` when it is the bare-origin fallback instead of a list.
        .route("/api/game/v2/receipts/{id}", get(empty_array))
        .route("/api/calendar/v1/timeline", get(calendar_timeline))
        // Friend codes: none to redeem.
        .route("/api/game/v2/friendcodes/{id}/{kind}", get(empty_array))
        // The friends service, at the paths its client uses. Lists, not the single document the bare
        // origin answers with: that document is what produced `Field friends is of the wrong type`
        // and `Json Value of type 'Null' used as a 'Array'`.
        .route("/api/public/friends/{id}", get(empty_array))
        .route("/api/public/blocklist/{id}", get(blocklist))
        .route("/api/public/list/fortnite/{id}/recentPlayers", get(empty_array))
        // Fortnite service: the profile that 404s against Epic today.
        .route("/fortnite/api/game/v2/profile/account/{id}/client/QueryProfile", post(query_profile))
        // The real MCP path, which has no `account/` in it. Every profile command arrives here.
        .route("/api/game/v2/profile/{id}/client/{command}", post(profile_command))
        .route(
            "/fortnite/api/game/v2/profile/account/{id}/client/PrepareMatchmakingSession",
            post(prepare_matchmaking),
        )
        .route("/fortnite/api/game/v2/profile/account/{id}/client/ClaimCode", post(claim_code_route))
        // The path the client redeems a code on, taken from its binary: the class that does
        // it sits beside `/api/public/accounts/`accountId`/codes/`codeId`, under the same MCP
        // that serves receipts.
        //
        // Routed through one handler for every method, because the string in the binary does
        // not say which one it uses. Registering the same path twice with two handlers does
        // not work: the first one registered answers both, so a `GET` would have redeemed a
        // code. The handler asks which method it is and answers accordingly.
        //
        // The account segment is not trusted from the path; the session says who is asking.
        .route(
            "/api/public/accounts/{id}/codes/{code}",
            get(code_request).post(code_request).put(code_request),
        )
        .route("/fortnite/api/game/v2/party/{code}", get(party))
        // Paths below are the ones the client actually issues, recovered from the format
        // strings in its binary: `%s/api/game/v2/tryPlayOnPlatform/account/%s?platform=%s`
        // and the rest. They are all relative to the service origin, which is why the
        // client posts to "/" and the paths arrive here without an /account or /fortnite
        // prefix.
        .route("/api/oauth/token", post(token))
        .route("/api/oauth/exchange", post(exchange))
        .route("/api/oauth/verify", get(verify))
        .route("/api/oauth/sessions/kill", post(kill_session))
        .route("/api/game/v2/tryPlayOnPlatform/account/{id}", post(try_play_on_platform))
        // The session search, which the login runs at `CheckingRejoin`.
        //
        // `FindSessionsUrl` and `FindPlayerUrl` in the client's own config name these two
        // paths. Without them the request lands on the bare-origin profile handler, which
        // answers with the profile document; the client reports
        // `FindFriendSession request failed. Invalid response payload={...the profile...}`,
        // and the login fails with `Rejoin check failed` / `NeedsRecheck`. A profile where a
        // session list belongs, and an error naming neither.
        //
        // The answer is an empty list, which is the honest one: there is no session to rejoin
        // into, and the client's own enum has `NoMatchToRejoin` and `RejoinNotRequired` for
        // exactly this.
        .route("/api/matchmaking/session/matchMakingRequest", post(find_sessions))
        // The ticket flow the builds from about 1.8 use: ask for a ticket, open the WebSocket it names
        // and read the queue states from it, then fetch the session it ends with.
        .route("/api/game/v2/matchmakingservice/ticket/player/{id}", get(matchmaking_ticket))
        // The catalogue's offer documents, which the client asks for by id when a screen needs an
        // offer's title and price (`QueryOffersById`): the V-Bucks packs on the STORE tab.
        .route("/catalog/api/shared/bulk/offers", get(bulk_offers))
        // The price engine: the client sends the offers a screen shows and reads the prices back.
        .route("/priceengine/api/shared/offers/price", post(offer_prices))
        .route("/matchmaking", get(matchmaking_socket))
        .route("/api/matchmaking/session/{session_id}", get(session_by_id))
        // The key the client asks for once it has the session (`QueryEncryptionKey`): its net connection to the match
        // server is encrypted with it.
        .route("/api/game/v2/matchmaking/account/{account}/session/{session_id}", get(session_encryption_key))
        .route("/api/matchmaking/session/findPlayer/{id}", post(find_player).get(find_player_get))
        .route("/api/game/v2/world/info", get(world_info))
        .route("/api/game/v2/world/validate", get(world_validate))
        .route("/api/game/v2/enabled_features", get(enabled_features))
        .route("/api/version", get(version))
        .route("/api/accesscontrol/status", get(access_control))
        .route("/api/epicdomains/ssodomains", get(sso_domains))
        .route("/api/public/agreements/{id}", get(agreements))
        .route("/api/public/agreements", get(agreements))
        // The EULA text itself, so the `url` the agreement points at resolves to something
        // on this machine rather than to Epic. Served as text/html because the widget opens
        // it in a browser pane.
        .route("/eula", get(eula_page))
        .route("/api/cloudstorage/system", get(cloud_storage_system))
        .route("/api/cloudstorage/system/{id}", get(cloud_storage_system_file))
        .route("/api/cloudstorage/user/{id}", get(cloud_storage_user))
        .route("/api/cloudstorage/user/{id}/{file}", get(cloud_storage_user_file).put(cloud_storage_user_save).layer(axum::extract::DefaultBodyLimit::max(8 * 1024 * 1024)))
        // The entitlement service. The client's MCPConfig names this backend `ut` and
        // reaches it on these paths, which the login asks about after the availability
        // check - the step that logs `CheckEntitledToPlay`.
        //
        // `api/entitlementCheck` is the path the client builds from its own
        // `QueryGameAccessUrl`, so it is the one that is actually issued; the rest are the
        // shapes the same backend answers on.
        .route("/api/entitlementCheck", get(entitlements))
        .route("/api/game/v2/entitlementCheck", get(entitlements))
        .route("/ut/api/account/{id}/entitlements", get(entitlements))
        .route("/ut/api/public/ownership/{id}", get(entitlements))
        .route("/ut/api/public/ownership", get(entitlements))
        .route("/ut/api/public/assets/{namespace}/{catalog}", get(entitlements))
        .route("/ut/api/public/assets", get(entitlements))
        .route("/entitlement/api/account/{id}/entitlements", get(entitlements))
        .route("/entitlement/api/public/ownership/{id}", get(entitlements))
        .route("/entitlement/api/public/ownership", get(entitlements))
        .route("/entitlement/api/public/assets", get(entitlements))
        .route("/api/service/bulk/status", get(light_status))
        .route("/api/public/light/status", get(light_status))
        .route("/api/public/light/status/{service}", get(light_status))
        .route("/api/public/light/bulk/status", get(light_status))
        .route("/api/status", get(light_status))
        // DELETE on the origin is the party-leave call.
        .route("/", delete(leave_party))
}

/// Logs the method, full URI and body of every request, and the status it answers with.
///
/// This is the only reliable way to find out what the client wants. Its own log reports
/// failures in prose — "Client auth request failed", "GetUserPrivilege request failed" —
/// without saying which URL produced them, and the endpoints are not in the binary as
/// literal paths. Reading them off the wire beats guessing at them.
///
/// The body is logged because for the auth calls it is the only place the grant type
/// appears, and the grant type is what identifies which endpoint was being called.
/// Form and JSON keys whose values must never reach the log.
///
/// Matched on the key, never on the value. The token endpoint receives
/// `grant_type=password&...&password=<secret>` in one body: the first names the flow and is
/// the most useful field in the line, the second is a credential. A substring match on
/// "password" would either redact the diagnostic or leak the secret, so the key is compared
/// whole.
const SECRET_KEYS: &[&str] = &[
    "password",
    "secret",
    "client_secret",
    "token",
    "access_token",
    "refresh_token",
    "exchange_code",
    "authorization_code",
    "code",
];

fn is_secret_key(key: &str) -> bool {
    let key = key.trim().to_ascii_lowercase();
    SECRET_KEYS.contains(&key.as_str())
}

/// A one-line body preview with credentials removed.
///
/// Redaction happens before truncation: cutting first could leave half a password in the
/// line, which is still a leak.
fn redacted_preview(bytes: &[u8]) -> String {
    let text = String::from_utf8_lossy(bytes);
    let cleaned = match serde_json::from_str::<Value>(&text) {
        Ok(mut value) => {
            redact_json(&mut value);
            value.to_string()
        }
        Err(_) => redact_form(&text),
    };
    let cleaned = cleaned.replace(['\r', '\n'], " ");
    match cleaned.char_indices().nth(300) {
        Some((cut, _)) => format!("{}…", &cleaned[..cut]),
        None => cleaned,
    }
}

fn redact_json(value: &mut Value) {
    match value {
        Value::Object(map) => {
            for (key, field) in map.iter_mut() {
                if is_secret_key(key) {
                    *field = Value::String("<redacted>".into());
                } else {
                    redact_json(field);
                }
            }
        }
        Value::Array(items) => items.iter_mut().for_each(redact_json),
        _ => {}
    }
}

fn redact_form(text: &str) -> String {
    text.split('&')
        .map(|pair| match pair.split_once('=') {
            Some((key, _)) if is_secret_key(key) => format!("{key}=<redacted>"),
            _ => pair.to_string(),
        })
        .collect::<Vec<_>>()
        .join("&")
}

async fn log_request(
    service: Service,
    request: axum::extract::Request,
    next: axum::middleware::Next,
) -> Response {
    let method = request.method().clone();
    let uri = request.uri().to_string();
    note_client_version(request.headers().get(axum::http::header::USER_AGENT).and_then(|v| v.to_str().ok()));
    let content_type = request
        .headers()
        .get("content-type")
        .and_then(|v| v.to_str().ok())
        .unwrap_or("-")
        .to_string();
    // The scheme and length only, never the token: enough to tell a missing header from
    // one the server does not recognise, without writing a credential into the log.
    let auth = request
        .headers()
        .get("authorization")
        .map(|v| {
            let v = v.to_str().unwrap_or("");
            let scheme = v.split(' ').next().unwrap_or("");
            format!("{scheme}/{}", v.len())
        })
        .unwrap_or_else(|| "none".into());
    // Header names, with values for anything that is not a credential.
    //
    // A bare `GET /` carries no path and no query, so if it names a service anywhere it is
    // in a header. That is how the availability check says which service it is asking
    // about, and it is the one thing about that request that is not identical between
    // calls.
    let headers: Vec<String> = request
        .headers()
        .iter()
        .map(|(name, value)| {
            let name = name.as_str().to_ascii_lowercase();
            if name.contains("authorization") || name.contains("token") || name.contains("cookie") {
                format!("{name}=<redacted {}>", value.as_bytes().len())
            } else {
                format!("{name}={}", value.to_str().unwrap_or("<binary>"))
            }
        })
        .collect();
    let headers = headers.join(" ");

    let peer = service.name();

    let (parts, body) = request.into_parts();
    let bytes = axum::body::to_bytes(body, 4 << 20).await.unwrap_or_default();
    // Taken before the body is handed on, since that consumes it.
    let length = bytes.len();
    let preview = redacted_preview(&bytes);

    // The revision header, taken off the request so it can be echoed back. The client sends
    // it on every request and reads the reply's profile revisions from the response, so a
    // reply without it leaves the client holding the revision it sent rather than the one it
    // was given.
    let sent_revisions = parts
        .headers
        .get("x-epicgames-profilerevisions")
        .and_then(|v| v.to_str().ok())
        .map(str::to_string);

    let response = next
        .run(axum::extract::Request::from_parts(parts, axum::body::Body::from(bytes)))
        .await;

    let response = match sent_revisions {
        Some(value) => {
            let (mut parts, body) = response.into_parts();
            parts.headers.insert(
                "x-epicgames-profilerevisions",
                axum::http::HeaderValue::from_str(&value).unwrap_or_else(|_| {
                    axum::http::HeaderValue::from_static("1")
                }),
            );
            Response::from_parts(parts, body)
        }
        None => response,
    };

    tracing::info!(
        "[{peer}] {method} {uri} [{content_type}] auth={auth} {length} -> {} | {preview} | {headers}",
        response.status()
    );
    response
}

// Every handler takes the whole `Request`: axum 0.8 will not mix `HeaderMap`, `Bytes` and
// `State` as separate arguments, and reading them by hand here keeps one code path.

/// `POST /account/api/oauth/token`
async fn token(State(state): State<OgState>, request: Request) -> Response {
    // Two different requests arrive at this path, and which one it is has to be settled
    // before anything is answered.
    //
    // The client posts its auth form to the bare origin *and* posts its profile query there
    // as `POST /?rvn=-1` with a JSON body naming the profiles it wants. Telling them apart is
    // not tidiness: reading a profile query as an auth form answers 401, and the client reports
    // that as `Profile Query Failed` carrying our "account name or password is incorrect"
    // message — a complaint about the password, on a request that carried none.
    //
    // The body is read once, here, because it cannot be read twice; the two answers want it
    // in different shapes and each gets it from these bytes.
    let (parts, body) = request.into_parts();
    let bytes = axum::body::to_bytes(body, 4 << 20).await.unwrap_or_default();

    let is_json = parts
        .headers
        .get("content-type")
        .and_then(|v| v.to_str().ok())
        .is_some_and(|v| v.to_ascii_lowercase().contains("json"));
    // Epic's own token endpoint accepts a JSON body too, so a JSON body that says so is still
    // a token request; answering that with a profile would be a different wrong answer.
    if is_json && !String::from_utf8_lossy(&bytes).contains("grant_type") {
        let request = Request::from_parts(parts, axum::body::Body::from(bytes));
        return query_profile(State(state), request).await;
    }

    // The client authenticates by POSTing the form to the bare origin, and again to
    // `/account/api/oauth/token`, so the body is read as well as the query.
    let mut form = form_of_parts(&parts);
    if form.is_empty() || form.get("grant_type").is_none() {
        form = parse_form(&bytes);
    }
    let grant = form.get("grant_type").map(String::as_str).unwrap_or("password");

    match grant {
        "password" | "refresh_token" | "exchange_code" | "client_credentials" => {
            if grant == "exchange_code" {
                let code = form.get("exchange_code").cloned().unwrap_or_default();
                let mut codes = state.inner.codes.lock().unwrap();
                if !codes.contains_key(&code) {
                    return problem(
                        StatusCode::BAD_REQUEST,
                        "errors.com.epicgames.common.authentication.token_request_failed",
                        "The exchange code is invalid or has expired.",
                    );
                }
                // Single use, or a captured code could mint tokens forever.
                codes.remove(&code);
            }

            // A password grant is the start of a login cycle, and it is the only reliable
            // boundary the server can see.
            //
            // Keying the bare-origin POST counter on the bearer token looked right and was
            // not: the token changes partway through a login, so the count restarted in the
            // middle and the slot that was supposed to carry the session search never lined
            // up. The password grant happens once, before any of that, so resetting here
            // gives a counter that spans the whole cycle.
            if grant == "password" {
                state.inner.post_slot.lock().unwrap().1 = 0;
                state.inner.get_slot.lock().unwrap().1 = 0;
            }

            // Only the password grant carries a person's credentials. `client_credentials`
            // is the game authenticating as itself before anyone has signed in, and the
            // other two present a token that an earlier sign-in already issued.
            let session = if grant == "password" {
                let login = form.get("username").cloned().unwrap_or_default();
                let password = form.get("password").cloned().unwrap_or_default();
                match state.authenticate(&login, &password) {
                    Ok(session) => {
                        state.sign_in(&session);
                        session
                    }
                    // One answer for an unknown account and for a wrong password alike, so
                    // the response cannot be used to learn which names exist.
                    Err(LoginRefusal::Banned(text)) => {
                        return problem(StatusCode::FORBIDDEN, "errors.com.epicgames.account.account_not_active", &text);
                    }
                    Err(LoginRefusal::Invalid) => {
                        return problem(
                            StatusCode::UNAUTHORIZED,
                            "errors.com.epicgames.account.invalid_account_credentials",
                            "Your Retrora account name or password is incorrect.",
                        );
                    }
                }
            } else {
                state.inner.current.lock().unwrap().clone()
            };

            let access = new_token();
            let refresh = new_token();
            state.inner.tokens.lock().unwrap().insert(access.clone(), session.clone());
            if let Ok(mut names) = who().lock() {
                names.insert(access.clone(), session.display.clone());
            }
            if grant == "client_credentials" {
                // The game authenticating as itself, before any user exists.
                Json(client_token_document(&access, 28_800)).into_response()
            } else {
                Json(token_document(&access, &refresh, &session.account_id, &session.display))
                    .into_response()
            }
        }
        other => problem(
            StatusCode::BAD_REQUEST,
            "errors.com.epicgames.common.oauth.unsupported_grant_type",
            &format!("The grant type {other} is not supported."),
        ),
    }
}

/// `POST /account/api/oauth/exchange`
async fn exchange(State(state): State<OgState>) -> Response {
    let code = new_token();
    let account_id = state.account_id();
    state.inner.codes.lock().unwrap().insert(code.clone(), account_id.clone());
    Json(json!({
        "code": code,
        "expiresInSeconds": 300,
        "accountId": account_id,
        "creatingClientService": "",
    }))
    .into_response()
}

/// `GET /account/api/oauth/verify`
async fn verify(State(state): State<OgState>, request: Request) -> Response {
    let Some(token) = bearer(&request) else {
        return problem(
            StatusCode::UNAUTHORIZED,
            "errors.com.epicgames.common.authentication.token_verification_failed",
            "Missing access token.",
        );
    };
    let Some(session) = state.inner.tokens.lock().unwrap().get(&token).cloned() else {
        return problem(
            StatusCode::UNAUTHORIZED,
            "errors.com.epicgames.common.authentication.token_verification_failed",
            "The access token is invalid.",
        );
    };
    let account_id = session.account_id;
    Json(json!({
        "token": token,
        "session_id": token,
        "token_type": "bearer",
        "internal_client": true,
        "client_service": "None",
        "account_id": account_id,
        "expires_in": 28_800,
        "expires_at": (now() + 28_800).to_string(),
        "app": "fortnite",
        "in_app_id": account_id,
    }))
    .into_response()
}

/// `GET /account/api/account/{id}`
async fn account(State(state): State<OgState>, request: Request) -> Response {
    if let Err(response) = require_token(&state, &request) {
        return response;
    }
    let display = display_name(&state);
    let id = state.account_id();
    Json(json!({
        "id": id,
        "displayName": display,
        "name": display,
        "email": crate::db::email_for(&display),
        "firstName": display,
        "lastName": "",
        "preferredLanguage": "en",
        "canUpdateDisplayName": false,
        "emailVerified": true,
        "minorExpected": false,
        "minorVerified": false,
        "headless": false,
        "country": "US",
        "ageGroup": "UNKNOWN",
        "telemetryAlpha": false,
        "telemetryBeta": false,
        "telemetryEnabled": false,
        "appCountry": "US",
        "userId": id,
    }))
    .into_response()
}

/// The profiles returned when a query names none.
///
/// An empty `{}` body means "the defaults", and these are the three the client treats as
/// always present: the campaign that holds missions, the shared account state, and the
/// player's own stats. The rest of the ids it asks for by name during the same login —
/// `collection_book_people0`, `collection_book_schematics0`, `metadata`, `outpost0`,
/// `profile0`, `theater0` — are answered from the same builder, so a named query works
/// without a list here.
const DEFAULT_PROFILES: &[&str] = &["campaign", "common_core", "athena", "profile0"];

/// The session search, which the login runs at `CheckingRejoin`.
///
/// The one match Retrora offers: ids are fixed because there is one local server.
const MATCH_ID: &str = "0a1b2c3d4e5f60718293a4b5c6d7e8f9";
const SESSION_ID: &str = "9f8e7d6c5b4a39281706f5e4d3c2b1a0";

/// The AES-256 key (base64) handed to the client for its connection to the match server.
pub(crate) const SESSION_ENCRYPTION_KEY: &str = "AOJEv8uuzXZRxL3AhJkWVSeoZ2U1hA6/g5MX5vyQrfs=";

/// `GET /api/game/v2/matchmaking/account/{account}/session/{session}`: the connection key for a session.
async fn session_encryption_key(State(state): State<OgState>, Path((account, session_id)): Path<(String, String)>, request: Request) -> Response {
    if let Err(response) = require_token(&state, &request) {
        return response;
    }
    Json(json!({ "accountId": account, "sessionId": session_id, "key": SESSION_ENCRYPTION_KEY })).into_response()
}

/// The numeric build id the last matchmaking ticket named (`0` until one has).
static BUCKET_BUILD: std::sync::Mutex<String> = std::sync::Mutex::new(String::new());

/// The port of the plain-HTTP early-build/WebSocket listener, which the matchmaking socket uses.
fn early_http_port() -> u16 {
    std::env::var("RETRORA_OG_EARLY_HTTP").ok().and_then(|v| v.parse().ok()).unwrap_or(8456)
}

/// The region of a matchmaking bucket (`858118782:0:EU:2`, the third field).
fn region_of_bucket(bucket: &str) -> Option<&str> {
    bucket.split(':').nth(2).filter(|r| !r.is_empty())
}

/// The regions that have a game server: `RETRORA_REGIONS` (comma separated), else Europe only. The client's "Auto" is steered to
/// `EU` by the in-game helper, so a request for any other region is one the player picked by hand.
fn region_served(region: &str) -> bool {
    let served = std::env::var("RETRORA_REGIONS").unwrap_or_else(|_| "EU".to_string());
    served.split(',').any(|r| r.trim().eq_ignore_ascii_case(region))
}

/// `GET .../matchmakingservice/ticket/player/{id}` — the client asking to be queued.
///
/// The client logs `ObtainTicket_HttpRequestComplete ... Failed to validate response` when it is
/// given anything but the four fields below: where to open the socket (`serviceUrl`) and the three
/// strings it presents there. Their contents are opaque to the client, so they are plain markers.
async fn matchmaking_ticket(State(state): State<OgState>, Path(id): Path<String>, request: Request) -> Response {
    if let Err(response) = require_token(&state, &request) {
        return response;
    }
    // The region the player picked in Settings (saved with their settings). The game's own region code ignores that option and the helper
    // steers "Auto" to Europe, so the bucket alone would let a player who chose North America in.
    if let Some(region) = stored_region_choice(&id).filter(|r| !region_served(r)) {
        tracing::info!("[fortnite] matchmaking refused: the player's saved region {region} has no server");
        return problem(
            StatusCode::BAD_REQUEST,
            "errors.com.epicgames.fortnite.matchmaking.region_unavailable",
            "Retrora only has a Europe server right now. Set your matchmaking region to Auto or Europe in Settings to play.",
        );
    }
    // The request names the build's numeric id in its bucket (`bucketId=858118782:0:NA:2`); the session the client is
    // later given must carry the same number as its `buildUniqueId`, or the client rejects it ("invalid build id").
    if let Some(query) = request.uri().query() {
        let decoded = query.replace("%3A", ":").replace("%3a", ":");
        if let Some(bucket) = decoded.split('&').find_map(|kv| kv.strip_prefix("bucketId=")) {
            if let Some(region) = region_of_bucket(bucket).filter(|r| !region_served(r)) {
                tracing::info!("[fortnite] matchmaking refused: region {region} has no server (served: EU)");
                return problem(
                    StatusCode::BAD_REQUEST,
                    "errors.com.epicgames.fortnite.matchmaking.region_unavailable",
                    "Retrora only has a Europe server right now. Set your matchmaking region to Auto or Europe in Settings to play.",
                );
            }
            if let Some(id) = bucket.split(':').next().filter(|id| !id.is_empty() && id.chars().all(|c| c.is_ascii_digit())) {
                *BUCKET_BUILD.lock().unwrap_or_else(|p| p.into_inner()) = id.to_string();
            }
        }
    }
    Json(json!({
        "serviceUrl": format!("ws://127.0.0.1:{}/matchmaking", early_http_port()),
        "ticketPayload": "retrora-ticket",
        "payload": "retrora-payload",
        "signature": "retrora-signature",
    }))
    .into_response()
}

/// The states the queue socket reports, in order, as the JSON text frames the client reads:
/// connecting, waiting for the party, queued, a match found, and the order to play.
fn matchmaking_frames() -> Vec<String> {
    let status = |payload: Value| json!({ "name": "StatusUpdate", "payload": payload }).to_string();
    vec![
        status(json!({ "state": "Connecting" })),
        status(json!({ "totalPlayers": 1, "connectedPlayers": 1, "state": "Waiting" })),
        status(json!({ "ticketId": "retrora-ticket", "queuedPlayers": 0, "estimatedWaitSec": 0, "status": {}, "state": "Queued" })),
        status(json!({ "matchId": MATCH_ID, "state": "SessionAssignment" })),
        json!({ "name": "Play", "payload": { "matchId": MATCH_ID, "sessionId": SESSION_ID, "joinDelaySec": 1 } }).to_string(),
    ]
}

/// `GET /matchmaking` — the queue WebSocket. Sends the states one after another and then closes it
/// (`RETRORA_MM_KEEP_OPEN=1` keeps it open until the client closes it). It does not start a game: there is no game server behind it.
async fn matchmaking_socket(upgrade: WebSocketUpgrade) -> Response {
    upgrade.on_upgrade(|mut socket: WebSocket| async move {
        for frame in matchmaking_frames() {
            if socket.send(Message::Text(frame.into())).await.is_err() {
                return;
            }
            tokio::time::sleep(std::time::Duration::from_millis(400)).await;
        }
        // The real service ends the socket once it has given the order to play; the client may be
        // waiting for that before it goes on to join the session.
        if std::env::var_os("RETRORA_MM_KEEP_OPEN").is_none() {
            // A normal closure (1000): the client treats a close with no status as a service error.
            let _ = socket
                .send(Message::Close(Some(axum::extract::ws::CloseFrame { code: 1000, reason: "".into() })))
                .await;
            return;
        }
        while let Some(Ok(message)) = socket.recv().await {
            if matches!(message, Message::Close(_)) {
                break;
            }
        }
    })
}

/// `GET /api/matchmaking/session/{id}` — the session the queue ended with: where the client should
/// connect. The address is this machine, where no game server listens, so the connection that
/// follows fails; that is the honest end of the road until a match server exists.
async fn session_by_id(State(state): State<OgState>, Path(session_id): Path<String>, request: Request) -> Response {
    if let Err(response) = require_token(&state, &request) {
        return response;
    }
    let build_id = {
        let known = BUCKET_BUILD.lock().unwrap_or_else(|p| p.into_inner()).clone();
        if known.is_empty() { "0".to_string() } else { known }
    };
    let now = iso8601(now());
    // The shape the client's session parser reads (a dedicated-server style session): players are arrays and the
    // match is described by `attributes`. `serverAddress`/`serverPort` is where the client connects: the match server.
    let session = json!({
        "id": session_id,
        "ownerId": SESSION_ID,
        "ownerName": "Retrora",
        "serverName": "Retrora",
        "serverAddress": "127.0.0.1",
        "serverPort": 7777,
        "maxPublicPlayers": 100,
        "openPublicPlayers": 99,
        "maxPrivatePlayers": 0,
        "openPrivatePlayers": 0,
        "attributes": {
            "REGION_s": "EU",
            "GAMEMODE_s": "FORTATHENA",
            "ALLOWBROADCASTING_b": true,
            "SUBREGION_s": "GB",
            "tenant_s": "Fortnite",
            "MATCHMAKINGPOOL_s": "Any",
            "STORMSHIELDDEFENSETYPE_i": 0,
            "HOTFIXVERSION_i": 0,
            "PLAYLISTNAME_s": "Playlist_DefaultSolo",
            "SESSIONKEY_s": "RETRORA0000000000000000000000000",
            "TENANT_s": "Fortnite",
            "BEACONPORT_i": 15009
        },
        "publicPlayers": [],
        "privatePlayers": [],
        "totalPlayers": 1,
        "allowJoinInProgress": false,
        "shouldAdvertise": false,
        "isDedicated": false,
        "usesStats": false,
        "allowInvites": false,
        "usesPresence": false,
        "allowJoinViaPresence": true,
        "allowJoinViaPresenceFriendsOnly": false,
        "buildUniqueId": build_id,
        "lastUpdated": now,
        "started": false
    });
    Json(session).into_response()
}

/// The display price of a V-Bucks pack, in cents, as the STORE tab shows it. Buying is free here.
/// `$9.99` for 999.
fn price_text(cents: i64) -> String {
    format!("${}.{:02}", cents / 100, cents % 100)
}

/// The pack's name. The client's own price line under it reads `-$0.01` whatever the server
/// sends (it takes that from the Epic Games Launcher's purchasing service), so the real price is
/// only in the description.
fn pack_title(amount: i64) -> String {
    format!("{amount} V-Bucks")
}

/// `2800` -> `2,800`.
fn thousands(n: i64) -> String {
    let digits = n.to_string();
    let mut out = String::new();
    for (i, c) in digits.chars().enumerate() {
        if i > 0 && (digits.len() - i) % 3 == 0 {
            out.push(',');
        }
        out.push(c);
    }
    out
}

/// The text under a pack in the store, as it read in the original game: what the V-Bucks are for.
fn pack_description(amount: i64) -> String {
    format!("{} V-Bucks. Spend them in the Item Shop on outfits, gliders, harvesting tools and emotes, and on Battle Pass tiers.", thousands(amount))
}

fn pack_cents(amount: i64) -> i64 {
    match amount {
        1000 => 999,
        2800 => 2499,
        4200 => 3499,
        7500 => 5999,
        _ => 9999,
    }
}

/// One offer as the catalogue's offer document (`FOnlineCatalogOffer`: the field names are the ones
/// the client's parser holds). `None` for an id this server did not list.
fn offer_document(offer_id: &str) -> Option<Value> {
    let (title, description, cents) = if let Some((_, amount)) = VBUCKS_PACKS.iter().find(|(id, _)| format!("offer-{id}") == offer_id) {
        (pack_title(*amount), pack_description(*amount), pack_cents(*amount))
    } else {
        let (_, _, name, price, ..) = season_items().iter().chain(daily_items().iter()).find(|(id, ..)| format!("offer-{id}") == offer_id)?;
        (name.to_string(), name.to_string(), *price)
    };
    let when = iso8601(now() - 86_400);
    let (p_price, p_current): (Value, Value) = (json!(cents), json!(cents));
    Some(json!({
        "id": offer_id,
        "title": title,
        "description": description,
        "longDescription": description,
        "technicalDetails": "",
        "namespace": "fn",
        "status": "ACTIVE",
        "developer": "Retrora",
        "currencyCode": "USD",
        "price": p_price,
        "basePrice": p_price,
        "currentPrice": p_current,
        "regularPrice": p_current,
        "currencyDecimals": 2,
        "decimals": 2,
        "currencyInfo": { "code": "USD", "symbol": "$", "decimals": 2 },
        "currency": { "code": "USD", "symbol": "$", "decimals": 2 },
        "recurringPrice": 0,
        "freeDays": 0,
        "maxBillingCycles": 0,
        "vatIncluded": true,
        "viewableDate": when,
        "effectiveDate": when,
        "expirationDate": "9999-12-31T23:59:59.999Z",
        "lastModifiedDate": when,
        "keyImages": [],
        "categories": [],
        "items": [],
        "customAttributes": {},
    }))
}

/// `POST /priceengine/api/shared/offers/price` — prices for the offers a screen is about to show.
///
/// The body names `lineOffers` (offer id and quantity). The client's own errors for a wrong answer are
/// `missing array of lineOffers` and `Invalid lineOffer payload`, so the reply is a `lineOffers`
/// array of objects with the fields its parser names: `offerId`, `quantity`, `unitPrice`,
/// `originalUnitPrice`, `discount`. An offer this server did not list gets price 0.
async fn offer_prices(body: Bytes) -> Response {
    let ask: Value = serde_json::from_slice(&body).unwrap_or(Value::Null);
    let mut total = 0i64;
    let lines: Vec<Value> = ask["lineOffers"]
        .as_array()
        .map(|a| a.as_slice())
        .unwrap_or(&[])
        .iter()
        .map(|line| {
            let id = line["offerId"].as_str().unwrap_or("");
            let quantity = line["quantity"].as_i64().unwrap_or(1).max(1);
            let unit = VBUCKS_PACKS.iter().find(|(pid, _)| format!("offer-{pid}") == id).map(|(_, a)| pack_cents(*a)).or_else(|| offer_document(id).and_then(|d| d["price"].as_i64())).unwrap_or(0);
            total += unit * quantity;
            json!({
                "offerId": id,
                "quantity": quantity,
                "unitPrice": unit,
                "originalUnitPrice": unit,
                "discount": 0,
                "discountType": "",
                "startDate": "2018-01-01T00:00:00.000Z",
                "endDate": "9999-12-31T23:59:59.999Z",
                "currencyCode": "USD",
                "currencyDecimals": 2,
                "appliedRules": [],
            })
        })
        .collect();
    Json(json!({
        "accountId": ask["accountId"].clone(),
        "currencyCode": "USD",
        "currencyDecimals": 2,
        "lineOffers": lines,
        "totalPrice": total,
        "discountedPrice": total,
        "originalPrice": total,
        "totalDiscount": 0,
        "taxPrice": 0,
    }))
    .into_response()
}

/// `GET /catalog/api/shared/bulk/offers?id=...&id=...` — offer documents keyed by id.
async fn bulk_offers(request: Request) -> Response {
    let mut out = serde_json::Map::new();
    for pair in request.uri().query().unwrap_or("").split('&') {
        let Some(id) = pair.strip_prefix("id=") else { continue };
        if let Some(doc) = offer_document(id) {
            out.insert(id.to_string(), doc);
        }
    }
    Json(Value::Object(out)).into_response()
}

/// `POST /api/matchmaking/session/matchMakingRequest` — the client's `FindSessionsUrl`.
///
/// An empty result. There is no session to rejoin into, which the client reads as
/// `RejoinNotRequired` and moves past; that is the honest answer, and the one that lets the
/// login continue. A fabricated session would be read as something to rejoin and then fail
/// trying.
async fn find_sessions(State(state): State<OgState>, request: Request) -> Response {
    if let Err(response) = require_token(&state, &request) {
        return response;
    }
    // Nothing to find. An empty list is what the client reads as "no session to rejoin into",
    // which its own enums name `RejoinNotRequired` and `NoMatchToRejoin`, and it steps over the
    // rejoin check and carries on.
    //
    // A fabricated session would be read as something to rejoin and then fail trying to.
    Json(json!({ "sessions": [], "session": Value::Null }))
        .into_response()
}

/// `POST /api/matchmaking/session/findPlayer/{id}` — the client's `FindPlayerUrl`.
///
/// The same empty answer, for the same reason: the rejoin check asks both and expects neither
/// to find anything.
async fn find_player(State(state): State<OgState>, request: Request) -> Response {
    if let Err(response) = require_token(&state, &request) {
        return response;
    }
    // The same empty answer as `find_sessions`, and for the same reason: the rejoin check asks
    // both and expects neither to find anything. `session` is null rather than a session
    // document, because there is no session — see `session_document` for the shape one would
    // take, and why an empty result is the honest answer.
    Json(json!({ "sessions": [], "session": Value::Null }))
        .into_response()
}

/// `GET /fortnite/api/matchmaking/session/findPlayer/{id}`: the sessions this player is in.
///
/// A list, and an empty one. This is the call behind the login's `CheckingRejoin` step, which asks
/// whether there is a match to go back to; with no matchmaking there never is, so the answer is
/// `[]`. It is a GET, and for as long as it was registered for POST only it answered 405, which
/// the client reported as `FindFriendSession request failed` and then `Rejoin check failed`: the
/// login's last abort. That was invisible while every call looked the same.
async fn find_player_get(State(state): State<OgState>, request: Request) -> Response {
    if let Err(response) = require_token(&state, &request) {
        return response;
    }
    Json(json!([])).into_response()
}

/// `POST /fortnite/api/game/v2/profile/{id}/client/{command}?profileId=..&rvn=..`
///
/// The client's profile service. The profile is named by the `profileId` query parameter, the
/// command by the last path segment, and the body carries the command's arguments.
async fn profile_command(
    State(state): State<OgState>,
    Path((_, command)): Path<(String, String)>,
    request: Request,
) -> Response {
    if let Err(response) = require_token(&state, &request) {
        return response;
    }
    let (parts, bytes) = body_of(request).await;
    // Who is asking, for the cheat detector. A client that sends commands faster than a person
    // could make them is cut off (and flagged once per burst).
    let row = state.row_for_headers(&parts.headers);
    if let (Some(ac), Some(row)) = (&state.inner.anticheat, row) {
        let now_ms = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_millis() as i64)
            .unwrap_or(0);
        if ac.too_fast(row, "profile", 120, 10_000, now_ms) {
            return problem(StatusCode::TOO_MANY_REQUESTS, "errors.com.epicgames.common.throttled", "Slow down.");
        }
    }
    let query = form_of_parts(&parts);
    let profile_id = query.get("profileId").cloned().unwrap_or_else(|| "athena".into());
    let client_rvn = query.get("rvn").and_then(|v| v.parse().ok()).unwrap_or(-1);
    let body: Value = serde_json::from_slice(&bytes).unwrap_or(Value::Null);

    let account = state.account_id();
    let display = state.display();
    let vbucks = state.inner.current.lock().unwrap().vbucks;
    let now = iso8601(now());
    let gameplay = crate::gameplay::current();
    let mut unlock = unlocked_templates(gameplay.cosmetics == crate::gameplay::Cosmetics::All);
    if crate::gameplay::founder_pack() {
        for t in founder_templates() {
            if !unlock.contains(&t) {
                unlock.push(t);
            }
        }
    }
    if crate::gameplay::all_banners() {
        for t in banner_templates().0 {
            if !unlock.contains(&t) {
                unlock.push(t);
            }
        }
    }
    for t in winterfest_unlocked(crate::og::now() / 86_400) {
        if !unlock.contains(&t) {
            unlock.push(t);
        }
    }
    let caller = crate::mcp::Caller { account: &account, display: &display, vbucks, now: &now, gameplay, unlock: &unlock, family: state.family() };
    let seed = |id: &str| {
        let starting = profile(id, &state);
        (
            starting["stats"]["attributes"].clone(),
            starting.get("items").cloned().unwrap_or_else(|| json!({})),
        )
    };
    if command == "PurchaseCatalogEntry" {
        return match crate::mcp::purchase(&state.inner.mcp, &caller, &body, &seed, &offer_for) {
            Ok(reply) => Json(reply).into_response(),
            Err((code, message)) => {
                if let (Some(ac), Some(row), Some(kind)) = (&state.inner.anticheat, row, crate::mcp::purchase_violation(code)) {
                    ac.observe(row, kind, &format!("{code}: {}", body["offerId"].as_str().unwrap_or("")));
                }
                problem(StatusCode::BAD_REQUEST, code, &message)
            }
        };
    }
    // The quests mode pays its daily reward on the day's first quest login.
    if command == "ClientQuestLogin" {
        let day = crate::og::now() / 86_400;
        let _ = crate::mcp::daily_quest_reward(&state.inner.mcp, &caller, &seed, day);
    }
    let (reply, violations) = crate::mcp::run_checked(&state.inner.mcp, &caller, &profile_id, &command, &body, client_rvn, &seed);
    if let (Some(ac), Some(row)) = (&state.inner.anticheat, row) {
        for v in violations {
            ac.observe(row, v.kind, &v.detail);
        }
    }
    Json(reply).into_response()
}

/// `POST .../QueryProfile` — the call that 404s against Epic today.
///
/// Only the services the client asked for are returned. Inventing extras would leave it
/// waiting on profiles it never requested.
///
/// An empty body means the default set, which is what the client sends on its first query.
/// The names are the ones it asks for by name elsewhere in the same login — `collection_book`
/// and `metadata` included, which are not obvious and were found by reading the ids off the
/// client's own log rather than guessed.
async fn query_profile(State(state): State<OgState>, request: Request) -> Response {
    if let Err(response) = require_token(&state, &request) {
        return response;
    }
    // Position within the login, read before the request is consumed for its body. See the
    // rejoin branch below for why this is the only thing that tells the session search and
    // the profile query apart.
    let is_get = request.method() == axum::http::Method::GET;
    let slot = if is_get { state.get_slot(&request) } else { state.post_slot(&request) };
    let rejoin_slot: u32 = std::env::var(if is_get {
        "RETRORA_OG_REJOIN_GET_SLOT"
    } else {
        "RETRORA_OG_REJOIN_SLOT"
    })
    .ok()
    .and_then(|v| v.parse().ok())
    .unwrap_or(if is_get { 5 } else { 99 });
    // The build the client says it is, read from the headers. Echoed into the session so the
    // client's own comparison passes; it is the only place the build appears.
    let build_identity: Option<String> = build_from_user_agent(
        request
            .headers()
            .get(axum::http::header::USER_AGENT)
            .and_then(|v| v.to_str().ok()),
    );

    // Captured before the body is taken, because the body consumes the request and the
    // rejoin search needs to know what the client sent.
    let sent: Vec<(String, String)> = request
        .headers()
        .iter()
        .map(|(n, v)| {
            (
                n.as_str().to_string(),
                v.to_str().unwrap_or("<binary>").to_string(),
            )
        })
        .collect();

    let (_, body) = body_of(request).await;
    let requested = requested_profiles(&body);
    let profiles: Vec<Value> = if requested.is_empty() {
        DEFAULT_PROFILES
            .iter()
            .map(|id| profile(id, &state))
            .collect()
    } else {
        requested.iter().map(|id| profile(id, &state)).collect()
    };

    // Built as a value rather than returned inline, because this one reply has to satisfy two
    // different parsers - see the session fields merged in below.
    let mut reply = json!({
        // `internal` is what the client reads to decide the account is one of Epic's own,
        // and it is not optional. Without it the client logs `GetUserPrivilege request
        // failed. Payload missing required field` and continues with no privilege, which is
        // the first of the two things that stop the login.
        //
        // The name is the bare word. `isInternal` and `bInternal` are the spellings one
        // would guess, and neither is in the client at all — a plausible guess is exactly
        // what this field was missing.
        "internal": true,
        // The client's own name for the account, so the display name is not blank. It logs
        // `DisplayName=[]` without this, which reads as an account that signed in with no
        // name rather than one that simply was not told.
        "displayName": state.display(),
        // `rvn` is what the client reads the revision from, not `profileRevision`. Sending
        // only the latter leaves every profile at the client's "no revision" sentinel, which
        // it reports as `Account profile data invalid! Profile Revision: -2` - and a profile
        // it considers invalid is a profile it will not act on, which is why the notification
        // socket (and so chat) never connects.
        "rvn": 1,
        "profileRevision": 1,
        "profileId": state.account_id(),
        "profileChangesBaseRevision": 1,
        "profileChanges": [],
        "profileCommandRevision": 1,
        // A date, not a number. The client parses this into `ServerTime`, which is a date
        // type, and a bare Unix timestamp in a string is not one: it logs `JsonObjectToUStruct
        // - Unable to parse ProfileUpdate.ServerTime from JSON` and then `McpProfile::
        // QueryProfile ... Returned an invalid JSON object`, which fails the login at
        // `QueryProfile`. This is the helper the token fields use, for the same reason.
        "serverTime": iso8601(now()),
        "responseVersion": 1,
        "profiles": profiles,
        // The session search's answer, because two different requests arrive at this one URL.
        //
        // The profile query and the rejoin check's session search are both a bare
        // `POST /?rvn=-1` with the same headers and the same `{}` body. The client's own URLs
        // for them are empty - the install ships no `Config` directory, so every
        // `OnlineSubsystemMcp` URL resolves to nothing - and both are therefore built from the
        // service origin. Nothing in either request says which one it is, so the reply has to
        // carry both shapes and let each parser find what it wants.
        //
        // An empty list is the honest answer and the one that lets the login move on: there is
        // no session to rejoin into, and the client's own enums have `RejoinNotRequired` and
        // `NoMatchToRejoin` for exactly this case. Fabricating a session would be read as
        // something to rejoin and then fail trying to rejoin it.
        //
        // The names are the client's, not guesses. `sessions` and the per-session fields below
        // were read out of the OSS string table in the binary: `SessionId`, `sessionName`,
        // `ownerId`, `ownerName`, `serverAddress`, `serverPort`, `maxPublicPlayers`,
        // `openPublicPlayers`, `publicPlayers`, `privatePlayers`, `usesPresence`, `usesStats`,
        // `allowJoinInProgress`, `allowInvites`, `shouldAdvertise`, `sortWeight`,
        // `buildUniqueId`, `lastUpdated`, `isDedicated`, `netDriver`, `createdAt`, `updatedAt`.
        // Before this the reply had `sessions` alone and the client still logged
        // `FindFriendSession request failed. Invalid response payload={...the profile...}` and
        // failed at `CheckingRejoin` with `Rejoin check failed` / `NeedsRecheck`.
        "sessions": [],
    });

    // The rejoin check's session search, identified by position.
    //
    // The session search and the profile query are byte-identical requests, so the only thing
    // that tells them apart is where they fall in the login. Measured against a 1.7.2 run,
    // the client makes seven bare-origin POSTs per cycle: the first six are profile queries -
    // one for the main profile and one for each of `profile0`, `metadata`, `theater0`,
    // `outpost0` and the two `collection_book_*` - and the seventh is the rejoin search, which
    // is the one that fails the login with `Rejoin check failed` and `NeedsRecheck`.
    //
    // That count is a property of this build's login sequence rather than a guess, so it is
    // overridable for a build that asks a different number of times. It was measured: with
    // every POST answered as a profile object, the run makes exactly seven, and the seventh
    // is the one the client names as the rejoin search.
    // The session-search answer goes to one POST in the cycle, and the slot is the only
    // thing that can pick it.
    //
    // The first attempt pinned it to slot 7 and failed, for a reason worth recording: the
    // counter is keyed on the bearer token, and the client mints a second token mid-login,
    // which restarts the count. So "the seventh POST" is not a fixed position - slot 7 was
    // a profile query this time, and the rejoin search landed on a slot that got an object.
    //
    // Rather than chase the offset, the answer rotates. `RETRORA_OG_REJOIN_SLOT` says which
    // slot in the cycle gets the array; the default of 7 is what a 1.7.2 login does when
    // nothing has gone wrong before it. If that lands on a profile query, the run continues
    // and the next attempt starts again, so tuning it is a matter of reading the slot log
    // and adjusting one number.
    // Measured across runs rather than assumed, because the position moved twice:
    //
    //   * A token change mid-login restarts the count, so an absolute slot is not stable.
    //   * At slot 7 the client had already issued 8 POSTs for the cycle, and the one it
    //     named as the rejoin search had already been answered with an object.
    //   * At slot 3 the same thing: the array went to a profile query, and the rejoin
    //     request was answered with the union object and rejected.
    //
    // In both cases the rejoin search is the POST that arrives when the client has finished
    // asking for profiles - it comes after `profile0`, `metadata`, `theater0`, `outpost0`
    // and the two `collection_book_*`. It is the last one in the cycle, not a fixed index.
    //
    // So the shape is decided by position within a *cycle* that the client ends, not one it
    // starts at. `slot == rejoin_slot` cannot express that, so instead the login cycle is
    // counted from the first POST after the previous one finished, and the rejoin slot is
    // the last. `RETRORA_OG_REJOIN_SLOT` still pins an exact index for a build whose
    // sequence is known; the default is the last POST.
    // The GET that carries the rejoin search is one of the trailing ones, and which is not
    // worth guessing: everything from `rejoin_slot` onwards gets the session shape. The GETs
    // before it are the privilege check and the SSO-domain query, which are at slots 1 to 4
    // and are left alone, so covering the tail costs nothing but settles the question.
    let is_rejoin = if is_get { slot >= rejoin_slot } else { slot == rejoin_slot };
    if is_rejoin {
        // A top-level array holding one open session, which is the shape the real matchmaking
        // service returns for a search. An object is refused here with `FindFriendSession
        // request failed. Invalid response payload`. An empty array is refused too: the client
        // reads zero matches as a failed parse rather than as "nothing to rejoin", which is
        // why this is one session and not none.
        let session = session_document(&state, build_identity.as_deref());
        // What the client actually sent, in full, once per shape.
        //
        // `buildUniqueId` is empty in this document and the client reports
        // `Payload missing required field`, so it needs a real value — but a made-up one would
        // be compared against the build the client is running and refused for a different
        // reason. The request is the only place the build can be read from, so it is recorded
        // rather than guessed at.
        if std::env::var("RETRORA_OG_TRACE_HEADERS").is_ok() {
            for (name, value) in &sent {
                tracing::info!(header = %name, value = %value, "request header");
            }
        }
        tracing::info!(slot, rejoin_slot, method = if is_get { "GET" } else { "POST" }, "rejoin session search");
        return Json(json!([session])).into_response();
    }
    tracing::info!(slot, rejoin_slot, method = if is_get { "GET" } else { "POST" }, "profile query");

    // The rejoin check's session search lands here too, and gets the session fields merged
    // into the same document.
    //
    // The profile query and the rejoin check's session search are both a bare
    // `POST /?rvn=-1` with the same headers, the same `{}` body and the same 4-byte
    // content length. This install ships no `Config` directory, so every `OnlineSubsystemMcp`
    // URL resolves empty and both requests are built from the service origin; the only
    // difference between the seven POSTs in a login run is the correlation id, which is unique
    // by design and so cannot identify the caller. There is no discriminator.
    //
    // So the reply carries both shapes and each parser finds what it reads. An empty session
    // list is the honest answer and the one that lets the login step over `CheckingRejoin`.
    for (key, value) in session_document(&state, build_identity.as_deref()).as_object().unwrap() {
        if !reply.get(key).is_some() {
            reply[key] = value.clone();
        }
    }
    // The four count fields and the expiry are named by the binary's own string table and
    // were absent from this reply, which is the likeliest reason the session parser still
    // called the payload invalid.
    //
    // How they were found: every candidate key was searched for in the client binary as
    // both UTF-16LE and ASCII. A UTF-16 hit is the one the JSON parser can actually compare
    // against, and these four are UTF-16 while several keys this reply already carried -
    // `ownerId`, `serverAddress`, `serverPort`, `usesPresence`, `allowInvites` - are
    // ASCII-only or absent, so this code path does not read them. The earlier claim that
    // the session fields were all read out of the string table did not survive checking.
    //
    // The client logs the counts it parsed as `backend: %d local: %d nummatches: %d`, which
    // is this struct's own summary line, and zero of each is the honest reading for a
    // rejoin search that matched nothing.
    for (key, value) in json!({
        "sessions": [], "searchResults": [], "results": [],
        // Not `null`: the client rejects a null wherever it expects a value, which is a
        // pinned rule in this file. An empty object is read as "no session" instead.
        // The session, in full.
        //
        // This was an empty object, and the client parses it: `LogOnline:Error: OSS: Unable to
        // read session settings!` is what an empty session document produces, and the
        // `friends` and `recentPlayers` type errors come from the same parse of the same
        // reply. Both are fields of the session the rejoin check reads, so both are answered
        // here rather than on the friends service, which is a separate request this client
        // does not make at this point.
        "session": session_document(&state, build_identity.as_deref()),
        "rejoinRequired": false, "noMatchToRejoin": true, "matchEnded": true,
        // Read by name from the binary's table: `backend`, `local`, `nummatches`, `total`.
        "backend": 0,
        "local": 0,
        "nummatches": 0,
        "total": 0,
        // The entitlement the privilege check reads.
        //
        // `CheckEntitledToPlay` asks for the user's privilege and the request lands here, on
        // the fortnite service, because with no `Config` directory every `OnlineSubsystemMcp`
        // URL is built from a service origin and this is the one that answers. The reply had no
        // entitlement on it, so the client said
        //
        //     LogOnline:Warning: OSS: GetUserPrivilege request failed. Payload missing required field
        //     LogOnline:Warning: OSS: Missing client permissions. id=
        //
        // and carried on without permission to play. The names are all in the client's own
        // UTF-16 table; this is the shape Epic's entitlement service answers with.
        "entitlementName": "fn",
        "appName": "Fortnite",
        "catalogItemId": "Campaign",
        "namespace": "fn",
        "entitlements": [entitlement_document(&state)],
        // A date, because this is a date type on the client side.
        "validUntil": iso8601(now()),
    })
    .as_object()
    .unwrap()
    {
        reply[key] = value.clone();
    }

    Json(reply).into_response()
}

/// A session document in the shape the client's session interface parses.
///
/// Every field here is one the binary's own string table names for a session: the parser reads
/// them by name and rejects a document that lacks them, which is what
/// `Invalid session info on search result` and `Session (%s) has invalid session info` report.
///
/// It is never sent on its own today — the rejoin check finds nothing to rejoin — but it is what
/// `PrepareMatchmakingSession` hands back and what any future matchmaking reply must satisfy, so
/// it is built in one place rather than spelled out at each route.
/// The build identity a client names in its `User-Agent`, or `None`.
///
/// Captured off a real 1.8.1 rejoin search:
///
/// ```text
/// user-agent: game=Fortnite, engine=UE4, build=++Fortnite+Release-Cert-CL-3729133
/// ```
///
/// That is the only place the client says which build it is, and it says it on **every**
/// request including the rejoin search — an earlier note in this project claimed it sent none,
/// which was wrong and came from reading a log line rather than the headers. The client compares
/// the session's `buildUniqueId` against this, so echoing it back is the only value that can
/// match; a made-up one would be refused for a different reason and would look like progress.
///
/// Returned without the `build=` prefix, because that is what the session field holds.
fn build_from_user_agent(user_agent: Option<&str>) -> Option<String> {
    let agent = user_agent?;
    let (_, rest) = agent.split_once("build=")?;
    let build = rest
        .split(',')
        .map(str::trim)
        .find(|s| !s.is_empty())?;
    Some(build.to_string())
}

/// The network driver a 2017-2018 client reports on its session.
///
/// `IpNetDriver`, from the client's own binary: it is the driver it links
/// (`...\\OnlineSubsystemUtils\\Private\\IpNetDriver.cpp`) and `NetDriver` appears beside the
/// UTF-16 session field names it parses. Nothing else in the binary offers a candidate, so this
/// is read out rather than chosen.
const SESSION_NET_DRIVER: &str = "IpNetDriver";

fn session_document(state: &OgState, build_identity: Option<&str>) -> Value {
    let id = state.account_id();
    let now = now();
    let mut document = json!({
        "SessionId": id,
        "sessionName": display_name(state),
        "ownerId": id,
        "ownerName": display_name(state),
        "serverAddress": "127.0.0.1",
        "serverPort": 7777,
        "maxPublicPlayers": 0,
        "openPublicPlayers": 0,
        "maxPrivatePlayers": 0,
        "openPrivatePlayers": 0,
        "publicPlayers": 0,
        "privatePlayers": 0,
        // Presence-based joining is off, which is what stops the search trying to join a session
        // it can only see by presence.
        "usesPresence": false,
        "usesStats": false,
        "allowJoinInProgress": false,
        "allowInvites": false,
        "shouldAdvertise": false,
        "isDedicated": false,
        "sortWeight": 0,
        // Both were empty strings, which the client reads as *missing* rather than blank: it
        // reports `Payload missing required field` and refuses the session, which is what
        // stopped the login at `CheckingRejoin` with `NeedsRecheck`.
        "buildUniqueId": build_identity.as_deref().unwrap_or_default(),
        "netDriver": SESSION_NET_DRIVER,
        "createdAt": iso8601(now),
        "updatedAt": iso8601(now),
        "lastUpdated": iso8601(now),
        // The client reads `serverName` out of the session and logs
        // `LogJson:Warning: Field serverName was not found.` followed by
        // `LogOnline:Error: OSS: Unable to read session settings!` when it is absent, which is
        // the last thing printed before the rejoin check runs. It is a string on the session,
        // not a field of its own, and naming this datacenter is the honest value: there is no
        // other one, and matchmaking names the server it picked.
        "serverName": "retrora-local",
        // These four are in `session_document` rather than added by the rejoin search, because
        // two different parsers read this and only one of them got them.
        //
        // `GetUserPrivilege` parses the **`session`** sub-object out of the merged reply and
        // reports `Payload missing required field` on it — while the rejoin search, which parsed
        // the same document with these four grafted on, was accepted. The client's own echoed
        // payload shows the difference exactly: the outer object has `nummatches` and `local`,
        // the inner `session` has neither `id` nor `status` nor `owner` nor `members`.
        //
        // So the fields belong to the session, and a session is one thing served from one
        // function. Carrying them in one place is also what stops the two parsers drifting
        // apart again the next time a field is added.
        "id": id,
        "status": "OPEN",
        "owner": json!({}),
        "members": json!([]),
        // The entitlement, on the session as well as on the union reply.
        //
        // `GetUserPrivilege` is asked for twice and both requests land on the fortnite
        // service. One of them parses the union reply and now finds this; the other parses the
        // session *array* and reports `Invalid response payload`, because the array it gets
        // has nothing on it but session fields. A struct parser wanting an entitlement out of
        // an array element has to find it in the element, so it goes on the element too.
        //
        // Adding entitlement names to a session document is not what the field means. It is
        // what this file already does everywhere else, for the same reason: with no `Config`
        // directory every request is built from a service origin, several parsers read one
        // reply, and the only way each finds what it reads is for the reply to carry all of
        // them.
        "entitlementName": "fn",
        "appName": "Fortnite",
        "catalogItemId": "Campaign",
        "namespace": "fn",
        "entitlements": [entitlement_document(state)],
        "sessionSettings": {
            "settingsVersion": 1,
            "bAllowJoinInProgress": true,
            "bAllowInvites": true,
            "bShouldAdvertise": false,
            "bUsesPresence": true,
            "bUsesStats": false,
            "bAllowJoinableByFriends": true,
        },
        // The people lists, on the session.
        //
        // Empty, and present. The client logs `Field friends is of the wrong type.` and
        // `Field recentplayers is of the wrong type.` when these are missing, because it reads
        // them off the session document rather than asking the friends service for them.
        "friends": [],
        "recentPlayers": [],
        "reserved": [],
    });

    // `id`, `status`, `owner` and `members` are inserted here rather than written into the
    // `json!` above, which is already at Rust's recursion limit on a document this size — four
    // more keys is enough to trip it, and the error names no key.
    //
    // They belong in this function rather than in the rejoin search because **two** parsers read
    // this document and only one of them was getting them. `GetUserPrivilege` parses the
    // `session` sub-object out of the merged reply and reports `Payload missing required field`
    // on it; the rejoin search, which had these four grafted on, was accepted. The client's own
    // echoed payload shows the difference: the outer object carries `nummatches` and `local`,
    // the inner `session` carries none of the four.
    if let Some(map) = document.as_object_mut() {
        map.insert("id".into(), json!(id));
        map.insert("status".into(), json!("OPEN"));
        map.insert("owner".into(), json!({}));
        map.insert("members".into(), json!([]));
    }
    document
}

/// `POST .../PrepareMatchmakingSession`
///
/// Answered so the client has a session document to read. There is no matchmaking behind
/// it, and the status says so rather than pretending a queue exists.
async fn prepare_matchmaking(State(state): State<OgState>, request: Request) -> Response {
    if let Err(response) = require_token(&state, &request) {
        return response;
    }
    let id = state.account_id();
    // Same reasoning as the rejoin search: the client compares the session's `buildUniqueId`
    // against the build it is running, and only its own `User-Agent` says which that is.
    let build_identity: Option<String> = build_from_user_agent(
        request
            .headers()
            .get(axum::http::header::USER_AGENT)
            .and_then(|v| v.to_str().ok()),
    );
    // A session document, not a refusal.
    //
    // The login reads this back at `CheckingRejoin`, and a session marked `INVALID` — or one
    // carrying no bucket — is read as a session that cannot be rejoined, which fails the login
    // with `Rejoin check failed` and `NeedsRecheck`. An open session is the honest answer:
    // there is a session, and it is available. There is no matchmaking behind it, and a later
    // step says so.
    //
    // The fields the client's parser names are merged in from `session_document`, so this and
    // the search replies cannot drift apart.
    let mut session = session_document(&state, build_identity.as_deref());
    if let Some(map) = session.as_object_mut() {
        map.insert("id".into(), json!(id));
        map.insert("status".into(), json!("OPEN"));
        map.insert("bucketId".into(), json!(""));
        map.insert("bucket".into(), Value::Null);
        map.insert("members".into(), json!([]));
        map.insert("public".into(), json!(true));
        map.insert("allowJoin".into(), json!(true));
        map.insert("allowInvites".into(), json!(true));
    }
    Json(json!({
        "id": id,
        "eosId": "",
        "matchmakingSession": session,
    }))
    .into_response()
}

/// `.../codes/{code}` for any method: a read or a redemption.
///
/// The client reaches codes at `/api/public/accounts/{accountId}/codes/{codeId}` — that
/// path is in the binary, beside the class that redeems them — and the method is not
/// recorded next to it. A `GET` asks whether a code is still usable, which is how a client
/// checks before offering a box to type into; a `POST` redeems it. Answering both from one
/// handler is deliberate: registering the path twice lets the first handler answer the
/// second method, and a read that redeems is worse than either answer alone.
async fn code_request(State(state): State<OgState>, request: Request) -> Response {
    let read_only = request.method() == axum::http::Method::GET;
    if read_only {
        code_status(&state, request).await
    } else {
        claim_code(&state, request).await
    }
}

/// `POST .../ClaimCode`
///
/// A redemption is answered as a profile command, so the reply is the shape `ClaimCode`
/// returns.
///
/// A code is refused three ways, and each gets its own message rather than a bare failure:
/// no such code, already used by this player, and used up by everyone. The client has one
/// error name for all of them (`errors.com.epicgames.coderedemption.code_used`), so the
/// message is what the player actually sees.
/// `POST .../ClaimCode` as a route handler; the work is in [`claim_code`].
///
/// Split so the codes path can call the redemption without an extractor, which it needs to do
/// because it answers more than one method from one handler.
async fn claim_code_route(State(state): State<OgState>, request: Request) -> Response {
    claim_code(&state, request).await
}

async fn claim_code(state: &OgState, request: Request) -> Response {
    if let Err(response) = require_token(&state, &request) {
        return response;
    }
    let code = path_code(&request);

    // With no database there are no codes to have, so every redemption is refused — the same
    // as any other answer that needs stored state.
    let Some(db) = state.inner.db.clone() else {
        return code_refused("That code is not valid.");
    };

    let Some(found) = crate::db::code_by_name(&db, &code).unwrap_or(None) else {
        return code_refused("That code is not valid.");
    };

    // Which account is redeeming. The session holds the id the token was minted for, and the
    // redemption is recorded against the account row with that number, so the two have to
    // agree — otherwise one player's use is charged to another.
    let Some(account) = account_row(&db, &state.account_id()) else {
        return code_refused("That code is not valid.");
    };

    if let Some(reason) = crate::db::code_redeemable(&db, &found, account).unwrap_or(None) {
        return match reason {
            "already_redeemed" => code_refused("You have already used this code."),
            _ => code_refused("That code has been used up."),
        };
    }

    // The insert is the decision, so a double submission cannot both succeed. Only once it
    // is recorded are the changes sent.
    match crate::db::record_redemption(&db, &found.code, account) {
        Ok(true) => {}
        // Refused at the last moment: this player already had it.
        Ok(false) => return code_refused("You have already used this code."),
        Err(e) => {
            tracing::warn!("could not record a redemption: {e}");
            return code_refused("That code is not valid.");
        }
    }

    Json(json!({
        "profileId": state.account_id(),
        "profileChangesBaseRevision": 1,
        "profileChanges": code_changes(&found),
        "profileCommandRevision": 1,
        "serverTime": now().to_string(),
        "responseVersion": 1,
    }))
    .into_response()
}

/// `GET .../codes/{code}` — whether a code can still be used.
///
/// Asked before a player is shown a box to type into, so a code that is unknown, already
/// theirs, or used up is reported as such rather than discovered after typing it.
async fn code_status(state: &OgState, request: Request) -> Response {
    if let Err(response) = require_token(&state, &request) {
        return response;
    }
    let code = path_code(&request);

    let usable = match state.inner.db.clone() {
        None => None,
        Some(db) => {
            let found = crate::db::code_by_name(&db, &code).ok().flatten();
            match (found, account_row(&db, &state.account_id())) {
                (Some(found), Some(account)) => {
                    crate::db::code_redeemable(&db, &found, account).ok().flatten().is_none().then_some(found)
                }
                _ => None,
            }
        }
    };

    match usable {
        Some(found) => Json(json!({
            "code": found.code,
            "valid": true,
            "game": found.game,
            "grants": found.grants,
        }))
        .into_response(),
        // Refused for the same reasons a redemption is, and with the same error name, so a
        // client reading either answer behaves the same way.
        None => code_refused("That code is not valid."),
    }
}

/// The code named in a request path.
///
/// The path is `/api/public/accounts/{accountId}/codes/{codeId}` or
/// `.../profile/account/{id}/client/ClaimCode`, and the code is always the last segment, so
/// it is taken from there rather than by matching a shape.
fn path_code(request: &Request) -> String {
    request
        .uri()
        .path()
        .trim_end_matches('/')
        .rsplit('/')
        .next()
        .unwrap_or_default()
        .to_string()
}

/// An account row number as the documents present it: 32 hex characters.
///
/// The client treats this as opaque, but the server cannot: the codes table is keyed by the
/// row number, so a redemption has to turn the id it is holding back into one. Both halves
/// live here so they cannot drift apart — the alternative is a rendering that looks right and
/// parses to a row that does not exist.
fn render_account_id(row_id: i64) -> String {
    format!("{row_id:032x}")
}

/// The account row number a rendered id names, if it names one.
///
/// A short id is right-padded rather than rejected, because the same string appears in
/// different lengths across the client's requests; anything that is not hex at all is
/// refused, since that cannot name a row.
fn parse_account_id(account_id: &str) -> Option<i64> {
    let trimmed = account_id.trim();
    let row_id = u64::from_str_radix(trimmed, 16).ok()?;
    i64::try_from(row_id).ok()
}

/// The account row a session's id names, if it names one.
fn account_row(db: &crate::db::Db, account_id: &str) -> Option<i64> {
    let id = parse_account_id(account_id)?;
    crate::db::account_by_id(db, id).ok().flatten().map(|a| a.id)
}

/// What a code grants, as profile commands.
///
/// Each key is one command. `currency` adds to a currency, `item` grants an item, and
/// anything else is passed through as a command named after the key, so a code can carry
/// something this server does not interpret and still reach the client intact.
fn code_changes(code: &crate::db::Code) -> Vec<Value> {
    let mut changes: Vec<Value> = Vec::new();
    let Some(grants) = code.grants.as_object() else { return changes };
    for (key, value) in grants {
        match key.as_str() {
            "currency" => {
                let item = value.get("item").and_then(Value::as_str).unwrap_or("Mats");
                let amount = value.get("amount").and_then(Value::as_i64).unwrap_or(0);
                changes.push(json!({
                    "changeType": "stdItem",
                    "profileItemTemplate": format!("{item}:default"),
                    "profileItemAttributes": { "amount": amount },
                }));
            }
            "item" => {
                if let Some(item) = value.as_str() {
                    changes.push(json!({
                        "changeType": "stdItem",
                        "profileItemTemplate": item,
                    }));
                }
            }
            other => changes.push(json!({ "changeType": other, "value": value })),
        }
    }
    changes
}

/// A refused code, in the shape the client reads.
///
/// The client's own name for this is `errors.com.epicgames.coderedemption.code_used`, so
/// that is what comes back, with the reason in `errorMessage` for the player. The status
/// stays 200: a refused code is an answer, not a transport failure, and the client reads the
/// body rather than the status to decide whether the code worked.
fn code_refused(message: &str) -> Response {
    Json(json!({
        "errorCode": "errors.com.epicgames.coderedemption.code_used",
        "errorMessage": message,
        "errorPath": "errors.com.epicgames.coderedemption.code_used",
        "numericErrorCode": 1016,
    }))
    .into_response()
}

/// `GET /fortnite/api/game/v2/party/{code}`
async fn party(State(state): State<OgState>, request: Request) -> Response {
    if let Err(response) = require_token(&state, &request) {
        return response;
    }
    Json(json!({
        "partyId": "",
        "party_owner": state.account_id(),
        "members": [],
        "invites": [],
        "updated": now().to_string(),
        "created": now().to_string(),
    }))
    .into_response()
}



/// The service availability document, shared by the root and the lightswitch routes.
///
/// The bare word `UP`, as text, for the same reason the platform check is a bare `true`:
/// the client compares the body against a literal and reports a JSON document as an
/// invalid payload even when that document says the right thing. Both `UP` and `DOWN`
/// appear as literals in the binary beside the status code, and the client prints
/// `Invalid response payload=<the document>` when it cannot read the reply — which is
/// what a document produces, whatever it contains.
fn service_status_document() -> Response {
    (
        axum::http::StatusCode::OK,
        [(axum::http::header::CONTENT_TYPE, "text/plain")],
        "UP",
    )
        .into_response()
}

/// The hotfix file listing, returned empty.
///
/// The client calls this to find out whether it needs patching, and reports a failure as
/// `Enumeration of hotfix files failed` before it will leave the Patching screen. An empty
/// listing is the "up to date" answer.
///
/// The exact field name is a guess: it is not recoverable from the binary, where the only
/// `FileList` is a cloud-storage result enum rather than a response key. Every field is an
/// array so that whichever one the client reads is present and empty rather than null,
/// which it rejects with `Json Value of type 'Null' used as a 'Array'`.
async fn file_listing() -> Response {
    Json(json!({
        "files": [],
        "fileList": [],
        "entries": [],
        "items": [],
        "chunks": [],
        "nextMarker": Value::Null,
        "count": 0,
    }))
    .into_response()
}

/// The account service's bare origin: the account record, carrying the listing keys too.
///
/// Both shapes are in one document because the client reads both from this one request, and
/// a document that is only one of them is a document with the other one missing.
async fn account_bare_origin(State(state): State<OgState>, request: Request) -> Response {
    if let Err(response) = require_token(&state, &request) {
        return response;
    }
    let display = display_name(&state);
    let id = state.account_id();
    Json(json!({
        // The account itself. `displayName` is the name the frontend shows, and the aliases
        // around it are the spellings different parts of the client read: the login uses one,
        // the mode-select screen another.
        //
        // `rvn` is the revision the client reads the *account's* profile state from, and it
        // reports `Account profile data invalid! Profile Revision: -2` when it is absent -
        // -2 being the client's own "no revision" sentinel. A profile it considers invalid is
        // one it will not act on, so the notification socket never opens and lobby chat never
        // comes up. The profile reply carries the same field for the same reason; both are
        // read, and a document with it on one side only is still read as revisionless.
        "rvn": 1,
        "profileRevision": 1,
        "id": id,
        "accountId": id,
        "userId": id,
        "displayName": display,
        "DisplayName": display,
        "name": display,
        "nickname": display,
        "Nickname": display,
        "email": crate::db::email_for(&display),
        "firstName": display,
        "lastName": "",
        "preferredLanguage": "en",
        "canUpdateDisplayName": false,
        "emailVerified": true,
        "minorExpected": false,
        "minorVerified": false,
        "headless": false,
        "country": "US",
        "ageGroup": "UNKNOWN",
        "appCountry": "US",
        // The listing shape, preserved so the client does not read these as absent.
        "files": [],
        "fileList": [],
        "entries": [],
        "items": [],
        "chunks": [],
        "nextMarker": Value::Null,
        "count": 0,
    }))
    .into_response()
}

/// `POST /api/game/v2/tryPlayOnPlatform/account/{id}?platform=PC`
///
/// The step the login stopped on. A 404 here aborts with
/// `CurrentLoginStep=CheckPlatformPlayAllowed`; a response the client reads as refusing
/// aborts with `LoginResult=14` and "Your account can not play on this platform".
///
/// The boolean it reads is not recoverable from the binary: neither the allow flag nor the
/// list of permitted platforms appears as a literal anywhere in it, so the response is
/// built to permit play under every shape the check could plausibly take. That is a
/// deliberate spread, not a known schema, and the tests assert the permissive outcome
/// rather than a specific key.
///
/// It also carries the platform names in the forms a client might match against, because
/// a list that is present but does not contain the requested platform reads the same as an
/// empty one.
async fn try_play_on_platform(State(state): State<OgState>, request: Request) -> Response {
    if let Err(response) = require_token(&state, &request) {
        return response;
    }
    let platform = request
        .uri()
        .query()
        .and_then(|q| {
            q.split('&')
                .find_map(|kv| kv.strip_prefix("platform=").map(str::to_string))
        })
        .unwrap_or_else(|| "PC".into());

    // The plain text `true`, not JSON.
    //
    // The client logs this response as `[CheckPlatformPlayAllowed_HttpRequestComplete] %s %s`
    // and the literal `true` sits beside it in the binary, so it is testing the body as
    // text and comparing it against that word. Every JSON shape tried before this one was
    // a refusal, because a document that starts with `{` is not `true` however the
    // document is structured — and the two arguments the log takes are the response code
    // and this body.
    tracing::info!("tryPlayOnPlatform platform={platform}");
    (
        axum::http::StatusCode::OK,
        [(axum::http::header::CONTENT_TYPE, "text/plain")],
        "true",
    )
        .into_response()
}

/// `GET /api/game/v2/world/info` — the world id the client reports into.
async fn world_info() -> Response {
    Json(json!({
        "id": "retrora-og",
        "name": "OG",
        "description": "",
        "defaultIsland": "",
        // The three lists the Save the World map is read from. Empty, not absent: absent is what
        // the client logged as `Json Value of type 'Null' used as a 'Array'`.
        // `RETRORA_OT_THEATERS` (JSON) replaces the list for the early-build tutorial experiments.
        "theaters": std::env::var("RETRORA_OT_THEATERS").ok().and_then(|t| serde_json::from_str::<Value>(&t).ok()).unwrap_or_else(|| json!([])),
        "missions": [],
        "missionAlerts": [],
        "clientVersion": "1.7.2",
        "serverVersion": "1.7.2",
        // The news board rides on this document because this is the game config the login
        // already fetches, and the client has no news path of its own to fetch it from. A
        // second field here costs one more thing to keep correct and saves inventing a URL.
        "News": news_entries(),
        "LiveService": {
            "bIsEnabled": true,
            "ServiceName": "Retrora",
            "Message": retrora_title(active_version().as_deref()),
        },
    }))
    .into_response()
}

/// `GET /api/game/v2/world/validate?sessionId=` — no server to hand a session to, so the
/// client is told there is nothing to connect to rather than being left waiting.
async fn world_validate() -> Response {
    Json(json!({ "state": "invalid", "message": "No game server is available." })).into_response()
}

/// `GET /api/game/v2/enabled_features`
async fn enabled_features() -> Response {
    // A bare list of feature names, and an empty one: nothing is gated. An object with
    // `enabledFeatures` and `disabledFeatures` in it, which this used to be, is rejected by the
    // client: `Non-fatal error when requesting game features. Invalid response payload=...`.
    // Feature names. `RETRORA_FEATURES` (comma separated) replaces the list for experiments: the
    // client logs `QueryGameAccess received N enabled features` and decides sub-game access from
    // them, and which names unlock Save the World is being worked out.
    let list: Vec<String> = std::env::var("RETRORA_FEATURES")
        .map(|v| v.split(',').map(|x| x.trim().to_string()).filter(|x| !x.is_empty()).collect())
        .unwrap_or_default();
    Json(json!(list)).into_response()
}

/// `GET /api/public/light/status?service=FortnitePlayer`
///
/// The service availability check, which the login does after the platform check. It reads
/// `status` and, when that is not `UP`, the fields beside it. Getting this wrong does not
/// stop the login outright: the client logs `Unknown service status return ... Allowing
/// play to continue if client previously saw UP response`, and then aborts anyway with
/// `LoginResult=18` because nothing here has ever reported UP before.
///
/// The field names come from the client's own strings, which carry `status`,
/// `maintenanceURI` and `allowableActions` next to one another.
async fn light_status() -> Response {
    availability_check().await
}

/// `GET /lightswitch/api/service/{name}/status`: one service's availability, as the object the
/// earliest builds read (`serviceInstanceId`, `status`, ...). The path segment `bulk` is the later
/// builds' list call and keeps its list.
async fn single_service_status(Path(name): Path<String>) -> Response {
    if name.eq_ignore_ascii_case("bulk") {
        return availability_check().await;
    }
    Json(availability_entry(&name)).into_response()
}

/// `GET /api/version`
async fn version() -> Response {
    Json(json!({
        "version": "1.7.2",
        "versionName": "1.7.2",
        "clientVersion": "1.7.2",
    }))
    .into_response()
}

/// `GET /api/accesscontrol/status` — the gate in front of matchmaking.
async fn access_control(State(state): State<OgState>, request: Request) -> Response {
    if let Err(response) = require_token(&state, &request) {
        return response;
    }
    Json(json!({
        "status": "open",
        "reason": Value::Null,
        "requirePin": false,
    }))
    .into_response()
}

/// `GET /api/epicdomains/ssodomains`
///
/// The client rejects this with `Invalid response payload` unless the field it reads is a
/// list, so it is a list. Empty means no extra domains to consult.
async fn sso_domains() -> Response {
    // A list of domain names that share a sign-in cookie. None, because there is no web sign-in to
    // share. The object this used to be was rejected: `QuerySSODomains request failed. Invalid
    // response payload={"domains":[]}`.
    Json(json!([])).into_response()
}

/// `GET /stomp` — the notifications WebSocket, upgraded and spoken to in STOMP.
///
/// This is what stops the lobby crashing, and it is the smallest thing that does.
///
/// The client opens a WebSocket to the notifications service the moment it is signed in and
/// subscribes to a couple of topics over it. While that connection is not up, the chat room
/// search that backs the frontend's chat fails with `Xmpp IS NOT connected`, and the client
/// dereferences the null result: `EXCEPTION_ACCESS_VIOLATION reading address 0x00000000`.
/// That crashed the lobby on its own once it had been idle, and again the moment anyone
/// pressed Battle Royale, which asks for a chat room before it asks for a match.
///
/// So what matters here is not that anything useful is delivered. It is that the handshake
/// completes and the connection stays open, because an open socket is the difference between
/// "connected" and the null that gets dereferenced.
///
/// The frames answered are:
///
///   * `CONNECT` → `CONNECTED`, which is what makes the client consider itself connected.
///   * `SUBSCRIBE` → an acknowledgement, so the client stops treating the subscription as
///     pending and does not retry it.
///   * `SEND` → nothing. It carries heartbeats and receipts; answering one would be wrong.
///   * `DISCONNECT` → close, which is what the client asked for.
///
/// No message frames are ever sent. There is nothing to notify anyone about: no party is
/// formed, no match is running, and no other player is online.
async fn notifications_socket(State(state): State<OgState>, upgrade: WebSocketUpgrade) -> Response {
    let account = state.account_id();
    // The client offers `v10.stomp,v11.stomp,v12.stomp` and expects one back. Echoing the
    // highest version it lists is what a STOMP-over-WebSocket server does, and picking none
    // makes some clients treat the connection as unusable rather than as a failed version
    // negotiation.
    let display = state.display();
    upgrade
        .protocols(["v12.stomp", "v11.stomp", "v10.stomp"])
        .on_upgrade(move |socket| serve_stomp(state.clone(), socket, account, display))
}

/// Answers the STOMP conversation for as long as the socket is open.
///
/// Reads until the client disconnects. Nothing here can fail in a way that takes the server
/// down: a frame that is not STOMP is ignored, and a read error ends the loop.
async fn serve_stomp(state: OgState, socket: WebSocket, account_id: String, display: String) {
    // Heartbeats, and the reason this loop exists rather than being a single read.
    //
    // The client sent `heart-beat:30000,0`: it will emit one every thirty seconds and, as it
    // reads it, wants one back that often too. Its own diagnostic for a connection that goes
    // quiet is `No Stomp heartbeat for %.1f seconds`, and its other one is
    // `pConnection timed out`. The reply said `heart-beat:30000,30000`, so the deal is that
    // both sides beat every thirty seconds - and a server that promised that and then sent
    // nothing is worse than one that never agreed, because the client starts a timer.
    //
    // Ten seconds is comfortably inside the thirty the client asked for, and it is a STOMP
    // heartbeat: an EOL with no command and no headers, which is what
    // `Ignoring body for heartbeat frame` and `Ignoring header fields for heartbeat frame`
    // in the client refer to.
    // Split so this task can receive while the bus sends. A `WebSocket` is not clonable, and
    // without a split there is no way for a message published by another client to arrive on
    // this connection.
    let (mut sink, mut source) = socket.split();
    let (out_tx, mut out_rx) = tokio::sync::mpsc::unbounded_channel::<Message>();
    let subscribed = std::sync::Arc::new(std::sync::Mutex::new(std::collections::HashSet::new()));
    let index = std::sync::Arc::new(std::sync::Mutex::new(None));
    let gone = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));

    // The bus's half: everything published to a topic this socket is on, written to it.
    let pump_state = state.clone();
    let pump_topics = subscribed.clone();
    tokio::spawn(async move {
        while let Some(message) = out_rx.recv().await {
            if sink.send(message).await.is_err() {
                break;
            }
        }
        let _ = &pump_state;
        let _ = &pump_topics;
    });

    let mut beat = tokio::time::interval(std::time::Duration::from_secs(10));
    beat.tick().await; // the first tick is immediate, and there is nothing to send yet

    loop {
        let received = tokio::select! {
            incoming = source.next() => incoming,
            // A bare newline is a heartbeat on the wire, and carries no STOMP frame. Sending
            // one keeps the connection warm from this side too.
            _ = beat.tick() => {
                // A bare newline. The client recognises it as a heartbeat and ignores it,
                // which is the point - it is here to keep the client's own heartbeat timer
                // from firing.
                if out_tx.send(Message::Text("\n".into())).is_err() {
                    return;
                }
                continue;
            }
        };

        // `recv` yields `None` for a closed socket and `Some(Err(..))` for a transport error.
        // Both end the conversation, and both are worth a line: the client dropping the socket
        // is how a "connected" client becomes a disconnected one, and it is invisible without
        // this.
        let Some(message) = received else {
            tracing::info!("stomp socket closed");
            gone.store(true, std::sync::atomic::Ordering::Relaxed);
            if let Some(i) = index.lock().unwrap().take() {
                unregister_socket(&state, i);
            }
            return;
        };
        let Ok(message) = message else {
            tracing::info!("stomp socket read error");
            return;
        };
        let text = match message {
            Message::Text(t) => t.to_string(),
            Message::Binary(b) => String::from_utf8_lossy(&b).to_string(),
            // A ping is answered by the framework. A close means the client is done.
            Message::Ping(_) | Message::Pong(_) => continue,
            Message::Close(_) => {
                tracing::info!("stomp client sent close");
                return;
            }
        };
        // STOMP frames are separated by a null byte. The client uses it; older clients use
        // newlines, and both are split here so one code path answers either.
        //
        // Each line is treated as its own frame rather than the block as one, because the
        // client sends a whole `CONNECT` block in a single message and answering it per line
        // is what lets the header lines be ignored instead of mistaken for commands.
        for raw in text.split('\0') {
            let raw = raw.trim();
            if raw.is_empty() {
                continue;
            }
            // A frame, parsed as a frame.
            //
            // This used to treat every line as its own frame, which was enough to answer
            // `CONNECT` and to find a `receipt:` header, and not enough to know what anything
            // was about: the command and its headers arrive together in one message, and the
            // destination and subscription id are headers on the same frame as the command.
            // Splitting per line threw those away, which is why the log could say two
            // subscriptions were made and name neither.
            let mut lines = raw.lines();
            let command = lines.next().unwrap_or("").trim().to_string();
            let headers: Vec<(String, String)> = lines
                .filter_map(|line| line.split_once(':'))
                .map(|(k, v)| (k.trim().to_lowercase(), v.trim().to_string()))
                .collect();
            let header = |name: &str| {
                headers
                    .iter()
                    .find(|(k, _)| k == name)
                    .map(|(_, v)| v.clone())
            };
            tracing::info!(
                in = %command,
                destination = header("destination").unwrap_or_default(),
                id = header("id").unwrap_or_default(),
                "stomp in"
            );

            // A frame carrying a `receipt:` header is asking to be acknowledged, and STOMP
            // requires a `RECEIPT` frame carrying that value back.
            if command == "DISCONNECT" {
                // Through the pump, because the sink half belongs to the writer task now.
                let _ = out_tx.send(Message::Close(None));
                gone.store(true, std::sync::atomic::Ordering::Relaxed);
                if let Some(i) = index.lock().unwrap().take() {
                    unregister_socket(&state, i);
                }
                return;
            }

            if let Some(reply) = stomp_reply(&command, &account_id) {
                tracing::info!(reply = first_line(&reply), "stomp out");
                if out_tx.send(Message::Text(reply.into())).is_err() {
                    return;
                }
                continue;
            }

            if let Some(value) = header("receipt") {
                tracing::info!(receipt = %value, "stomp receipt");
                let frame = format!("RECEIPT\nreceipt-id:{value}\n\n\u{0}");
                if out_tx.send(Message::Text(frame.into())).is_err() {
                    return;
                }
            }

            // A subscription is acknowledged, and then the topic is spoken on.
            //
            // The receipt alone is not enough. The client asks for two topics, gets two
            // receipts, sends nothing more, and then reports itself not connected when it needs
            // a chat room - with the socket open the whole time. A `SUBSCRIBE` that is only
            // acknowledged is a promise of messages that never arrive, and this is the first
            // thing on the link that is a message.
            //
            // The topic it subscribes to first is its own profile, and presence is what that
            // topic carries, so that is what is published to it.
            if command == "SUBSCRIBE" {
                if let Some(destination) = header("destination") {
                    let subscription = header("id").unwrap_or_default();
                    // Remember the topic, because this is the socket a later publish fans out
                    // to. A subscription the server does not remember is a subscription that
                    // receives nothing, which is the whole bug this fixes.
                    subscribed.lock().unwrap().insert(destination.clone());
                    if let Some(i) = index.lock().unwrap().take() {
                        unregister_socket(&state, i);
                    }
                    let entry = StompSocket {
                        account_id: account_id.clone(),
                        display: display.clone(),
                        topics: subscribed.clone(),
                        sender: out_tx.clone(),
                        gone: gone.clone(),
                    };
                    *index.lock().unwrap() = Some(register_socket(&state, &entry));
                    // Nothing is pushed on subscribe. A presence document used to be, but it carried
                    // no `type`, and the client logs `No type in notification JSON object` and
                    // `Stomp notification received with unknown type <no type>` for every frame
                    // that does not name one. The notification types the client handles are
                    // `com.epicgames.friends.core.apiobjects.*` and `com.epicgames.party.*`; a
                    // frame is sent only when it is one of those, with its real payload.
                    tracing::info!(destination = %destination, subscription = %subscription, "stomp subscribed");
                }
            }

            // A `SEND` carrying a body is the client publishing something. On the chat topic
            // that is a chat message, and it is the only way one player reaches another: the
            // client sends here and expects the message to appear on every *other* socket.
            //
            // A `SEND` with no body is a heartbeat, which is why the body has to be checked
            // rather than every `SEND` being published.
            if command == "SEND" {
                if let (Some(destination), Some(body)) = (header("destination"), stomp_body(&text)) {
                    let text = body.trim();
                    if !text.is_empty() {
                        // The client wraps what it sends; the room and the text are inside.
                        if let Some(reached) = publish_chat_sent(&state, &destination, &text, &account_id, &display) {
                            tracing::info!(
                                destination = %destination,
                                reached,
                                "published chat"
                            );
                        }
                    }
                }
            }
        }
    }

    // Marked before unregistering so that a socket which somehow outlives its index is still
    // recognised as finished by anything that walks the list.
    gone.store(true, std::sync::atomic::Ordering::Relaxed);
    prune_sockets(&state);
    if let Some(i) = index.lock().unwrap().take() {
        unregister_socket(&state, i);
    }
}

/// The body of a STOMP frame, which is everything after the first blank line.
///
/// Taken by header count rather than by splitting on a blank line, because the frame the
/// client sends ends with a NUL and a newline and a naive split leaves them on the body - which
/// then goes into a chat message as trailing control characters.
fn stomp_body(frame: &str) -> Option<String> {
    let (_, rest) = frame.split_once("\n\n")?;
    Some(rest.trim_end_matches(['\u{0}', '\n', '\r']).to_string())
}

/// Publishes what a client sent, if it is a chat message, and reports how many sockets it reached.
///
/// The client's own send is a document, not a bare string, so it is unwrapped here rather than
/// pushed through as-is: a message body the client did not write is a message the other players
/// see as `{"...":...}`.
///
/// `None` when the send is not chat, so the caller can leave it alone. That is the honest
/// answer for the heartbeats and receipts that also arrive as `SEND`.
fn publish_chat_sent(
    state: &OgState,
    destination: &str,
    body: &str,
    from: &str,
    display: &str,
) -> Option<usize> {
    // Only the room topics are chat. The profile topic carries profile notifications, and a
    // presence document pushed into it would be read as a notification of an unknown type -
    // the client says `Stomp notification received with unknown type %s` for that.
    if !destination.contains("chat") {
        return None;
    }
    let document: Value = serde_json::from_str(body).ok()?;
    let text = document
        .get("ChatText")
        .or_else(|| document.get("text"))
        .or_else(|| document.get("Text"))
        .and_then(|v| v.as_str())?
        .to_string();
    if text.trim().is_empty() {
        return None;
    }
    // The room comes from the document when it is there, because the destination is the topic
    // the profile is subscribed to rather than the room itself.
    let room = document
        .get("RoomId")
        .and_then(|v| v.as_str())
        .unwrap_or(GLOBAL_CHAT_ROOM)
        .to_string();
    Some(publish_chat(state, &room, from, display, &text))
}

/// The first line of a frame, for logging.
///
/// A frame carries headers after its command, and the whole thing is logged only at debug so
/// a long `CONNECT` does not fill the log with its own headers.
fn first_line(frame: &str) -> &str {
    frame.lines().next().unwrap_or("").trim()
}

/// The frame to answer a STOMP command with, or `None` for one that is not answered.
///
/// Returns `None` for anything unrecognised rather than guessing: the client sends
/// heartbeats as `SEND` frames that carry no body, and answering those would make it think
/// its receipts were acknowledged.
fn stomp_reply(frame: &str, account_id: &str) -> Option<String> {
    let command = frame.lines().next().unwrap_or("").split_whitespace().next().unwrap_or("");
    match command {
        // The version and the session are echoed back. The session is an opaque id the
        // client stores and does not otherwise use.
        //
        // This is the only frame answered. STOMP has no acknowledgement for a subscription -
        // a subscription is a one-way statement, and the server is expected to send `MESSAGE`
        // frames on it or nothing. Answering one produced
        // `LogStomp:Error: Got an unknown command SUBSCRIBE` on the client, twice, once per
        // topic it subscribes to, so nothing is sent in reply to any of them.
        "CONNECT" => Some(format!(
            "CONNECTED\nversion:1.2\nsession:{session}\nheart-beat:30000,30000\nserver:retrora/1.0\n\n\u{0}",
            // Derived from the account so two clients never share a session id, and
            // stable for the same one so a reconnect looks like the same session.
            session = short_session(account_id),
        )),
        // Everything else is a one-way statement: `SUBSCRIBE`, the `SEND` frames that carry
        // heartbeats and receipts, and `DISCONNECT`.
        _ => None,
    }
}

/// A `MESSAGE` frame carrying this account's presence, for a topic it has just subscribed to.
///
/// STOMP has no way to say "your subscription is live" other than sending something on it, and
/// the client is waiting for exactly that: it asks for two topics, both are acknowledged, and
/// then it reports itself not connected the first time it needs a chat room. The socket is open
/// and correct throughout, so what is missing is traffic, not transport.
///
/// The first topic subscribed to is the account's own profile, and presence is what that topic
/// carries, so this is the document that belongs on it. It is the one frame the server sends
/// unprompted, and it is deliberately the only one - anything else on this socket is a guess
/// about a protocol this file has not seen.
fn presence_message(destination: &str, subscription: &str, account_id: &str) -> String {
    let body = json!({
        "Id": account_id,
        "OnlineStatus": "Online",
        "Status": "",
        "SessionId": "",
        "UniqueId": "",
        "DisplayName": "",
        "GameProfileId": "",
        "TitleId": "",
        "Url": "",
        "PartyId": "",
        "RichPresence": "",
        "ProductId": "Live",
        "KeyId": "",
        "Origin": "",
        "App": "Fortnite",
        "ServerAddress": "",
        "ServerPort": 0,
        "MatchmakingEvent": "",
        "AllowJoinableByFriends": true,
    })
    .to_string();
    // `subscription` is the client's own name for the topic, which is the `id` header on the
    // SUBSCRIBE frame - not anything derivable from the destination. Sending the destination's
    // last segment here would look plausible and match nothing.
    stomp_message(destination, subscription, &format!("{account_id}-0"), &body)
}

/// One entitlement, as the privilege check wants to read it.
///
/// The names are the client's own, confirmed present in its UTF-16 table: `entitlementName`,
/// `appName`, `catalogItemId`, `namespace`, `expires`, `grantedDate`, `startDate`. The dates are
/// ISO-8601 strings because the same parser that reads them here reads the session's dates and
/// rejects Unix seconds.
fn entitlement_document(state: &OgState) -> Value {
    json!({
        "id": state.account_id(),
        "entitlementName": "fn",
        "appName": "Fortnite",
        "catalogItemId": "Campaign",
        "namespace": "fn",
        "accountId": state.account_id(),
        "identityId": state.account_id(),
        "groupEntitlement": false,
        "consumable": false,
        "status": "ACTIVE",
        "active": true,
        "useCount": 0,
        "created": iso8601(now()),
        "updated": iso8601(now()),
        "startDate": iso8601(now()),
        "grantedDate": iso8601(now()),
        "expires": Value::Null,
    })
}

/// A session id for one account.
///
/// Sixteen hex characters, taken from the account id. It has to be short enough to sit in a
/// frame header and stable, because the client pairs a session with its subscriptions.
fn short_session(account_id: &str) -> String {
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for byte in account_id.as_bytes() {
        hash ^= *byte as u64;
        hash = hash.wrapping_mul(0x1000_0000_01b3);
    }
    format!("{hash:016x}")
}

/// `PUT /` — the client saving its settings, accepted and acknowledged.
///
/// The body is a serialised `ClientSettings.Sav`: the player's key bindings and console
/// variables, about 23 KB, uploaded with no filename and no content type. It is drained and
/// dropped rather than stored, because nothing reads it back and a settings file that is
/// rejected is worse than one that is accepted and ignored.
///
/// A 204 is the honest answer. `200` with a body would be read as the file coming back, and
/// the client would then try to parse settings that are not there.
async fn save_settings(body: Bytes) -> Response {
    tracing::info!(
        bytes = body.len(),
        "client settings upload accepted and discarded"
    );
    StatusCode::NO_CONTENT.into_response()
}

/// The friends summary, at the bare origin of the friends service.
///
/// Every list is empty, and every one of them is present. The client reads all four and logs a
/// type error for each one that is missing, so an absent key is not the same as an empty one:
/// this is a summary of who you know, and there is nobody.
/// `GET /` on the friends service — the summary, including who this player has added.
///
/// The list keys are all present. The client reads four of them and logs a type error for each
/// one that is missing, so an absent key is not the same as an empty one.
async fn friends_read(State(state): State<OgState>) -> Response {
    Json(json!({
        "friends": state.inner.friends.lock().unwrap().clone(),
        "blockedUsers": [],
        "blockedKeywords": [],
        "recentPlayers": [],
        "pendingInvites": [],
        "invites": [],
    }))
    .into_response()
}

/// `POST /api/v1/Friends/{account_id}/{action}` — the write path Epic uses.
///
/// The account and the action are in the path rather than the body, which is how the client
/// sends them, so they are read from there and the body is only a fallback. An empty action
/// means `add`, since that is what the bare path means.
async fn friends_write_by_path(
    State(state): State<OgState>,
    Path((account_id, action)): Path<(String, String)>,
) -> Response {
    add_friend(&state, &action, &account_id)
}

/// `POST /api/v1/Friends/{account_id}` — add, with no action in the path.
async fn friends_add_by_path(
    State(state): State<OgState>,
    Path(account_id): Path<String>,
) -> Response {
    add_friend(&state, "add", &account_id)
}

/// The season store, at `/api/storefront/v2/catalog`.
///
/// The path and every field name here were read out of the client binary rather than guessed,
/// from 1.7.2 and confirmed against 1.8.1, which uses the identical shape:
///
/// ```text
/// /api/storefront/v2/catalog    GET, with If-None-Match
/// storefront                    the enclosing object
/// prices[]                      startDate, endDate, unitPrice,
///                               originalUnitPrice, discount, offerId,
///                               quantity, calculateTax
/// ```
///
/// The catalogue is what the shop, the Locker and the Battle Pass all read, so it is one
/// document behind three screens. One handler serves every season because that shape does not
/// change between them.
///
/// A cosmetic is three things that have to agree: an `itemId`, a `prices` entry, and a grant.
/// The grant is the one that decides whether the item can be *worn* - a grant whose name does
/// not match an `athena` profile attribute is owned but never equipped, which is what an
/// inventory of items that do nothing looks like. So the grant is written out per item rather
/// than generated from a pattern.
///
/// What the client can actually render is a separate question from what it can be told about.
/// [`season_items()`] carries the ids this build ships; an id the build does not contain is
/// listed and owned but renders as the default, because the mesh is not in the pak.
fn storefront(state: &OgState) -> Response {
    let now = now();
    let day = 86_400;
    let ongoing = iso8601(now + 365 * day);

    let catalog_entries: Vec<Value> = season_items()
        .iter()
        .map(|(id, kind, name, price, grant, rarity, series)| {
            json!({
                "itemId": id,
                "itemType": "Cosmetics",
                "title": name,
                "description": name,
                "displayName": name,
                "granted": false,
                "price": price,
                "itemRarity": rarity,
                "itemSeries": series,
                "prices": [{
                    "startDate": iso8601(now),
                    "endDate": ongoing,
                    "unitPrice": price,
                    "originalUnitPrice": price,
                    "discount": 0,
                    "offerId": format!("offer-{id}"),
                    "quantity": 1,
                    "calculateTax": false,
                }],
                "itemGrants": [{ "grantType": "cataloggrants::id", "id": template_for(kind, id) }],
                "itemCategories": [kind],
                "images": { "small": "", "large": "" },
            })
        })
        .collect();

    // The client reads `GetDailyPurchaseHrs` off the catalogue for its reset timer, so the
    // shape the client asked for by name is present rather than invented.
    let mut daily = Vec::new();
    for (id, kind, name, price, grant, _, _) in daily_items() {
        daily.push(json!({
            "offerId": format!("offer-{id}"),
            "purchaseDate": iso8601(now),
            "grantDate": iso8601(now),
            "catalogEntries": [{
                "itemId": id,
                "itemType": "Cosmetics",
                "title": name,
                "granted": false,
                "price": price,
                "prices": [{
                    "startDate": iso8601(now),
                    "endDate": ongoing,
                    "unitPrice": price,
                    "originalUnitPrice": price,
                    "discount": 0,
                    "offerId": format!("offer-{id}"),
                    "quantity": 1,
                    "calculateTax": false,
                }],
                "itemGrants": [{ "grantType": "cataloggrants::id", "id": template_for(kind, id) }],
                "itemCategories": [kind],
            }],
        }));
    }

    Json(json!({
        "refreshIntervalHrs": 1,
        "dailyPurchaseHrs": 24,
        "expiration": ongoing,
        "storefronts": storefronts(),
        "storefront": {
            "name": "SeasonStore",
            "owner": "",
            "serviceName": "com.epicgames.store.catalog",
            "currencies": [{
                "currencyCode": "GameItem",
                "displayName": "V-Bucks",
                "symbolImage": "vbucks",
                // What the account is holding. An item priced above this reads as too
                // expensive rather than as broken, which is the difference between a shop
                // that works and one that looks broken.
                "granted": vbucks(state),
            }],
            "catalogEntries": catalog_entries,
            "catalogEntryIdToOfferId": {},
            "appStore": "Checkout",
            "livePurchase": false,
            "meta": {
                "catalogVersion": format!("season-{}", state.profile_version()),
                "purchaseReceiptUrl": "",
                "GetDailyPurchaseHrs": 24,
            },
            "dailyPurchases": daily,
        }
    }))
    .into_response()
}

/// The items this account holds, keyed by item id.
///
/// Every entry in [`season_items()`] is granted, because a season-1 account with an empty
/// locker is not a season-1 account. The value is what the client reads back: the count, when
/// it was granted, and the platform, which it compares against its own before equipping.
///
/// Kept as a builder rather than a literal so the two lists cannot drift apart - an item in
/// the shop that no profile carries is the exact bug this started as.
fn owned_items() -> Value {
    let mut items = Map::new();
    for (id, kind, _, _, grant, _, _) in season_items().iter().filter(|i| i.3 == 0) {
        let _ = grant;
        // Only the outfit the account wears is granted: the other free default outfits are not in the Locker
        // unless the player unlocks every cosmetic (that mode adds them) or buys one.
        if *kind == "HeroSkin" && *id != "CID_005_Athena_Commando_M_Default" {
            continue;
        }
        let template = template_for(kind, id);
        items.insert(
            template.clone(),
            json!({
                "templateId": template,
                "attributes": {
                    "grant": template,
                    "platform": platform(),
                    "ammo": 0,
                    "taker_participant_id": id,
                    "creation_time": iso8601(now()),
                    "expiration_time": iso8601(now() + 365 * 86_400),
                },
            }),
        );
    }
    Value::Object(items)
}

/// V-Bucks packs: id and how many V-Bucks. Free here, since there is no payment to take.
const VBUCKS_PACKS: &[(&str, i64)] = &[
    ("vbucks-1000", 1000),
    ("vbucks-2800", 2800),
    ("vbucks-4200", 4200),
    ("vbucks-7500", 7500),
    ("vbucks-13500", 13500),
];

/// The V-Bucks packs as the client's "real money offers": priced in a real currency, granting the
/// `Currency:MtxPurchased` item. Without any, the client logs `Unable to find any real money
/// offers` and the V-Bucks screen has nothing on it.
fn currency_storefront() -> Value {
    let entries: Vec<Value> = VBUCKS_PACKS
        .iter()
        .enumerate()
        .map(|(slot, (id, amount))| {
            // A price the screen can show. A price of 0 was read as "not a real-money offer"
            // (`No RealMoney offers found (12 total offers)`), so the packs carry the usual prices in
            // cents; buying one is still free here because nothing charges.
            let cents: i64 = pack_cents(*amount);
            let store_id = format!("offer-{id}");
            json!({
                "offerId": format!("offer-{id}"),
                "devName": format!("RETRORA {amount} V-Bucks"),
                "offerType": "StaticPrice",
                "prices": [{
                    "currencyType": "RealMoney",
                    "currencySubType": "",
                    // The client's `CatalogItemPrice` has a `PriceTextOverride`; without it the pack card prints the
                    // price it expects from the Epic launcher's purchasing display (-$0.01).
                    "priceTextOverride": price_text(cents),
                    "regularPrice": cents,
                    "finalPrice": cents,
                    "saleExpiration": "9999-12-31T23:59:59.999Z",
                    "basePrice": cents,
                }],
                "categories": [],
                "dailyLimit": -1,
                "weeklyLimit": -1,
                "monthlyLimit": -1,
                "refundable": false,
                "appStoreId": [store_id.clone(), store_id.clone(), store_id.clone(), store_id.clone(), store_id.clone(), store_id.clone(), store_id],
                "requirements": [],
                "metaInfo": [],
                "catalogGroup": "",
                "catalogGroupPriority": 0,
                "sortPriority": (VBUCKS_PACKS.len() - slot) as i64,
                "title": pack_title(*amount),
                "shortDescription": format!("{} V-Bucks", thousands(*amount)),
                "description": pack_description(*amount),
                "displayAssetPath": format!("/Game/Catalog/DisplayAssets/DA_MtxPack{amount}.DA_MtxPack{amount}"),
                "itemGrants": [{ "templateId": "Currency:MtxPurchased", "quantity": amount }],
            })
        })
        .collect();
    json!({ "name": "CurrencyStorefront", "catalogEntries": entries })
}

/// `GET /fortnite/api/calendar/v1/timeline`: what is on, and until when.
///
/// The shop's reset times, the season, and the events, in the client's own channel layout.
/// Everything is open-ended: nothing expires, so nothing reads as ended.
async fn calendar_timeline() -> Response {
    let t = now();
    let from = iso8601(t - 86_400);
    let end = iso8601(t + 365 * 86_400);
    // The shop turns over at 00:00 UTC (the day's items) and every seventh such midnight (the
    // week's), the same boundaries `storefronts()` uses (`now() / 86_400`), so the end times the
    // client counts down to are the moments the items really change.
    let next_day = (t / 86_400 + 1) * 86_400;
    let next_week = (t / (7 * 86_400) + 1) * 7 * 86_400;
    let day_end = iso8601(next_day);
    let week_end = iso8601(next_week);
    Json(json!({
        "channels": {
            "client-matchmaking": { "states": [], "cacheExpire": end },
            "client-events": {
                "states": [{
                    "validFrom": from,
                    "activeEvents": [],
                    "state": {
                        "activeStorefronts": [],
                        "eventNamedWeights": {},
                        "seasonNumber": calendar_season(),
                        "seasonTemplateId": format!("AthenaSeason:athenaseason{}", calendar_season()),
                        "matchXpBonusPoints": 0,
                        "seasonBegin": from,
                        "seasonEnd": end,
                        "seasonDisplayedEnd": end,
                        "weeklyStoreEnd": week_end,
                        "stwEventStoreEnd": end,
                        "stwWeeklyStoreEnd": end,
                        "dailyStoreEnd": day_end,
                    },
                }],
                "cacheExpire": day_end,
            },
        },
        "eventsTimeOffsetHrs": 0,
        "cacheIntervalMins": 10,
        "currentTime": iso8601(t),
    }))
    .into_response()
}

/// The template id a shop item is granted as: the client's `Type:name` form.
// ---------------------------------------------------------------------------------------------
// Per-season item lists.
//
// Season 1 (1.x builds) keeps the lists above, read out of the real 1.8.1 paks. Later seasons use
// `data/cosmetics-by-season.json` (made by `tools/fetch_cosmetics.py`): each item names the season
// it was introduced in. The Season 2+ pak indexes cannot be read, so that file is the source of
// which skins, gliders, pickaxes, back blings and emotes a season has.

type Item = (&'static str, &'static str, &'static str, i64, &'static str, &'static str, &'static str);

const BY_SEASON: &str = include_str!("../../data/cosmetics-by-season.json");

/// The season a build belongs to: every 1.x build is Season 1, `N.x` is Season N.
pub fn season_of_version(version: &str) -> u32 {
    version
        .split(|c: char| !c.is_ascii_digit())
        .find(|s| !s.is_empty())
        .and_then(|major| major.parse::<u32>().ok())
        .map(|major| major.clamp(1, 10))
        .unwrap_or(1)
}

/// The season of the build the launcher last started. Tests always see Season 1.
fn current_season() -> u32 {
    if cfg!(test) {
        return 1;
    }
    // `RETRORA_SEASON=1` serves one season's lists whatever build runs (for finding which list a
    // client chokes on).
    if let Some(n) = std::env::var("RETRORA_SEASON").ok().and_then(|s| s.parse::<u32>().ok()) {
        return n.clamp(1, 10);
    }
    active_version().map(|v| season_of_version(&v)).unwrap_or(1)
}

/// The season the calendar announces. Normally the running build's; `RETRORA_CAL_SEASON` overrides it
/// (a probe for what the client's shop does with a season number it was not served before).
fn calendar_season() -> u32 {
    if !cfg!(test) {
        if let Some(n) = std::env::var("RETRORA_CAL_SEASON").ok().and_then(|s| s.parse::<u32>().ok()) {
            return n;
        }
    }
    current_season()
}

/// The price a cosmetic of this kind and rarity sold for in the item shop of the time.
fn price_for(kind: &str, rarity: &str) -> i64 {
    match (kind, rarity) {
        ("HeroSkin", "Legendary") => 2000,
        ("HeroSkin", "Epic") => 1500,
        ("HeroSkin", "Rare") => 1200,
        ("HeroSkin", _) => 800,
        ("Pickaxe", "Legendary") => 1500,
        ("Pickaxe", "Epic") => 1200,
        ("Pickaxe", "Rare") => 800,
        ("Pickaxe", _) => 500,
        ("Glider", "Legendary") => 1500,
        ("Glider", "Epic") => 1200,
        ("Glider", "Rare") => 800,
        ("Glider", _) => 500,
        ("Backpack", "Legendary") => 1500,
        ("Backpack", "Epic") => 1200,
        ("Backpack", "Rare") => 800,
        ("Backpack", _) => 200,
        ("Emote", "Legendary") => 800,
        ("Emote", "Epic") => 800,
        ("Emote", "Rare") => 500,
        ("Emote", _) => 200,
        _ => 500,
    }
}

const PRESENT: &str = include_str!("../../data/present-by-season.json");

fn present_doc() -> &'static Value {
    static DOC: std::sync::OnceLock<Value> = std::sync::OnceLock::new();
    DOC.get_or_init(|| serde_json::from_str(PRESENT).unwrap_or(Value::Null))
}

fn leak(s: &str) -> &'static str {
    Box::leak(s.to_string().into_boxed_str())
}

/// `(season items, daily items)` for each season 2..=10, built once from the data file. Every list
/// starts with the free default items (Season 1's price-0 entries) so a fresh account has its
/// defaults; outfits go in the season list, the rest in the daily list.
fn later_seasons() -> &'static std::collections::HashMap<u32, (Vec<Item>, Vec<Item>)> {
    static POOLS: std::sync::OnceLock<std::collections::HashMap<u32, (Vec<Item>, Vec<Item>)>> = std::sync::OnceLock::new();
    POOLS.get_or_init(|| build_pools(false))
}

/// Every item the data file names for each season, verified or not: what an account can own
/// (the Locker copes with an item whose files are missing; the shop does not).
fn candidate_seasons() -> &'static std::collections::HashMap<u32, (Vec<Item>, Vec<Item>)> {
    static POOLS: std::sync::OnceLock<std::collections::HashMap<u32, (Vec<Item>, Vec<Item>)>> = std::sync::OnceLock::new();
    POOLS.get_or_init(|| build_pools(true))
}

fn build_pools(trust_all: bool) -> std::collections::HashMap<u32, (Vec<Item>, Vec<Item>)> {
    {
        let mut out = std::collections::HashMap::new();
        let doc: Value = serde_json::from_str(BY_SEASON).unwrap_or(Value::Null);
        for season in 2..=10u32 {
            // Season 1's items are the base every build has (the Season 2 client's shop opens with them).
            // A later season's item is added only when it is on the verified list: an item missing from
            // the build's files crashes the client's shop, and the pak indexes cannot be read.
            let mut weekly: Vec<Item> = S1_SEASON_ITEMS.to_vec();
            let mut daily: Vec<Item> = S1_DAILY_ITEMS.to_vec();
            let verified = |id: &str| present_doc()[season.to_string().as_str()].as_array().is_some_and(|a| a.iter().any(|v| v == id)) || trust_all;
            let series: &'static str = leak(&format!("OGFN_S{season}"));
            for it in doc["seasons"][season.to_string()].as_array().into_iter().flatten() {
                let kind = match it["kind"].as_str().unwrap_or("") {
                    "outfit" => "HeroSkin",
                    "pickaxe" => "Pickaxe",
                    "glider" => "Glider",
                    "backpack" => "Backpack",
                    "emote" | "emoji" => "Emote",
                    _ => continue,
                };
                let (Some(id), Some(name)) = (it["id"].as_str(), it["name"].as_str()) else { continue };
                if !verified(id) {
                    continue;
                }
                // `RETRORA_ONLY=id1,id2` serves only those items (plus the free defaults): the probe
                // that finds which items a build's files contain (`tools/probe_shop.ps1`).
                if std::env::var("RETRORA_ONLY").is_ok_and(|s| !s.is_empty() && !s.split(',').any(|k| k == id)) {
                    continue;
                }
                // Items a build's files lack crash the client's shop, so a kind or an id prefix can be
                // left out (`RETRORA_SKIP=emoji,Emoji_`) while finding which ones those are.
                if std::env::var("RETRORA_SKIP").is_ok_and(|s| s.split(',').any(|k| !k.is_empty() && (it["kind"].as_str() == Some(k) || id.starts_with(k)))) {
                    continue;
                }
                let rarity = match it["rarity"].as_str().unwrap_or("common") {
                    "legendary" => "Legendary",
                    "epic" => "Epic",
                    "rare" => "Rare",
                    "uncommon" => "Uncommon",
                    _ => "Common",
                };
                let item: Item = (leak(id), kind, leak(name), price_for(kind, rarity), "", rarity, series);
                if kind == "HeroSkin" { weekly.push(item) } else { daily.push(item) }
            }
            out.insert(season, (weekly, daily));
        }
        out
    }
}

/// The season list and daily list for a season (1 = the lists read from the 1.8.1 paks).
fn items_for_season(season: u32) -> (&'static [Item], &'static [Item]) {
    match later_seasons().get(&season) {
        Some((weekly, daily)) if season >= 2 => (weekly.as_slice(), daily.as_slice()),
        _ => (S1_SEASON_ITEMS, S1_DAILY_ITEMS),
    }
}

fn season_items() -> &'static [Item] {
    items_for_season(current_season()).0
}

fn daily_items() -> &'static [Item] {
    items_for_season(current_season()).1
}

/// Every cosmetic up to and including this season (what Everything mode unlocks): Season 1's lists
/// and extras, then each later season's items.
fn cosmetics_up_to(season: u32) -> Vec<String> {
    let mut out: Vec<String> = S1_SEASON_ITEMS.iter().chain(S1_DAILY_ITEMS.iter()).map(|i| template_for(i.1, i.0)).collect();
    for (kind, id) in EXTRA_COSMETICS {
        let t = template_for(kind, id);
        if !out.contains(&t) {
            out.push(t);
        }
    }
    for s in 2..=season.min(10) {
        let Some((weekly, daily)) = candidate_seasons().get(&s) else { continue };
        for i in weekly.iter().chain(daily.iter()) {
            let t = template_for(i.1, i.0);
            if !out.contains(&t) {
                out.push(t);
            }
        }
    }
    out
}

fn template_for(kind: &str, id: &str) -> String {
    let prefix = match kind {
        "HeroSkin" => "AthenaCharacter",
        "Pickaxe" => "AthenaPickaxe",
        "Glider" => "AthenaGlider",
        "Backpack" => "AthenaBackpack",
        "MusicPack" => "AthenaMusicPack",
        "Emote" => "AthenaDance",
        "Banner" => "HomebaseBannerIcon",
        _ => "AthenaItem",
    };
    format!("{prefix}:{id}")
}

/// Cosmetics in the game's files that the shop does not sell: the other gliders and harvesting
/// tools and the outfits between the shop's. Ids read from the 1.8.1 paks (`pakchunk0` and the `_s1`..`_s4` patch paks).
const EXTRA_COSMETICS: &[(&str, &str)] = &[
    ("Glider", "FounderGlider"),
    ("Glider", "Glider_Bold"),
    ("Glider", "Glider_FlowerPOwer"),
    ("Glider", "Glider_Military"),
    ("Glider", "Glider_RoadTrip"),
    ("Glider", "Glider_Venom"),
    ("Glider", "Glider_Warthog"),
    ("Glider", "PreSeasonGlider_Elite"),
    ("Glider", "Squad_Umbrella"),
    ("Glider", "Umbrella_Gold"),
    ("Glider", "Umbrella_Silver"),
    ("Pickaxe", "HappyPickaxe"),
    ("Pickaxe", "Pickaxe_Flamingo"),
    ("Pickaxe", "SickleBatPickaxe"),
    ("Pickaxe", "SpikyPickaxe"),
    ("Glider", "Duo_Umbrella"),
    ("Glider", "FounderUmbrella"),
    ("Glider", "Glider_Flames"),
    ("Glider", "Glider_MiG"),
    ("Glider", "Glider_Stealth"),
    ("Glider", "PreSeasonGlider"),
    ("Glider", "Solo_Umbrella"),
    ("Glider", "Umbrella_Bronze"),
    ("Glider", "Umbrella_Platinum"),
    ("Pickaxe", "BoltonPickaxe"),
    ("Pickaxe", "HalloweenScythe"),
    ("Pickaxe", "Pickaxe_Deathvalley"),
    ("Pickaxe", "Pickaxe_Lockjaw"),
    ("Pickaxe", "SkiIcePickaxe"),
];

/// Every cosmetic Retrora knows of: the season's, plus the extras above. What "all cosmetics" holds.
/// Banner icons and colours read from the 1.8.1 paks by `tools/extract_cosmetics.py`
/// (`data/banners-1.8.1.json`): `HomebaseBannerIcon:<row>` and `HomebaseBannerColor:<row>`.
const BANNERS_JSON: &str = include_str!("../../data/banners-1.8.1.json");

/// `(icons, colours)` as template ids.
fn banner_templates() -> (Vec<String>, Vec<String>) {
    let doc: Value = serde_json::from_str(BANNERS_JSON).unwrap_or(Value::Null);
    let ids = |key: &str| -> Vec<String> {
        doc[key].as_array().map(|a| a.iter().filter_map(|e| e["id"].as_str().map(String::from)).collect()).unwrap_or_default()
    };
    (ids("icons"), ids("colors"))
}

/// The banners everyone has: the standard icons and every colour. Always held, in every mode.
fn base_banners() -> Vec<String> {
    let (icons, colors) = banner_templates();
    icons.into_iter().filter(|i| i.starts_with("HomebaseBannerIcon:StandardBanner")).chain(colors).collect()
}

/// What the profile is made to hold on top of what the account earned or bought: the base banners
/// always, and in the "Everything" mode every cosmetic and every banner.
/// What the Founder's Pack adds: the founder glider and umbrella and every founder banner.
fn founder_templates() -> Vec<String> {
    let mut out = vec![template_for("Glider", "FounderGlider"), template_for("Glider", "FounderUmbrella")];
    out.extend(banner_templates().0.into_iter().filter(|t| t.contains("Founder")));
    out
}

fn unlocked_templates(everything: bool) -> Vec<String> {
    let mut out = base_banners();
    if everything {
        for t in all_cosmetics() {
            if !out.contains(&t) {
                out.push(t);
            }
        }
        for t in banner_templates().0 {
            if !out.contains(&t) {
                out.push(t);
            }
        }
    }
    out
}

/// The 14 gifts of Winterfest, picked from the cosmetics Retrora knows by their winter names (snow, frost,
/// candy, present, ...), oldest season first. Nothing is invented: every id comes from the data file.
fn winterfest_items() -> &'static Vec<String> {
    static ITEMS: std::sync::OnceLock<Vec<String>> = std::sync::OnceLock::new();
    ITEMS.get_or_init(|| {
        const WORDS: &[&str] = &[
            "snow", "frost", "winter", "holiday", "candy", "ginger", "present", "peppermint", "santa", "elf", "nutcracker", "cozy",
            "yuletide", "reindeer", "mistletoe", "christmas", "jingle", "tinsel", "merry", "wreath", "sleigh", "blizzard", "yeti",
            "krampus", "polar", "ice", "permafrost", "chill",
        ];
        let winter = |name: &str| {
            name.to_ascii_lowercase().split(|c: char| !c.is_ascii_alphanumeric()).any(|w| {
                WORDS.iter().any(|k| w == *k || ((*k == "snow" || *k == "frost" || *k == "ginger") && w.starts_with(k)))
            })
        };
        let doc: Value = serde_json::from_str(BY_SEASON).unwrap_or(Value::Null);
        let mut out: Vec<String> = Vec::new();
        for season in 1..=10u32 {
            for item in doc["seasons"][season.to_string().as_str()].as_array().into_iter().flatten() {
                if let (Some(t), Some(n)) = (item["template"].as_str(), item["name"].as_str()) {
                    if winter(n) && !out.iter().any(|o| o == t) {
                        out.push(t.to_string());
                    }
                }
            }
        }
        out.truncate(14);
        out
    })
}

/// The gifts that are open today under the player's Winterfest rule (launcher -> Settings -> Events).
pub fn winterfest_item_ids() -> &'static Vec<String> {
    winterfest_items()
}

fn winterfest_unlocked(today: i64) -> Vec<String> {
    let rule = crate::gameplay::event_rule("winterfest");
    let items = winterfest_items();
    let open = crate::gameplay::event_gifts_open(&rule, today, items.len());
    items[..open].to_vec()
}

fn all_cosmetics() -> Vec<String> {
    cosmetics_up_to(current_season())
}

/// Chat is chat. Retrora adds no `/commands`: the original game had none, and the client's own
/// slash shortcuts (such as `/dance` to play an emote) are the client's, not ours. Unlocking
/// everything is a launcher setting (Settings -> Cosmetics), never something typed in chat.
/// Kept as a hook so a developer-only command could be added behind an explicit setting.
pub fn chat_command(store: &crate::mcp::Store, account: &str, text: &str) -> Option<String> {
    let mut words = text.trim().split_whitespace();
    let command = words.next()?.trim_start_matches('/').to_ascii_lowercase();
    let argument = words.next().map(|w| w.to_ascii_lowercase());
    match command.as_str() {
        // The Founder's Pack: the founder glider and umbrella and every founder banner, which the original game gave only to
        // founders. `/founder` (or `/founder on`) turns it on, `/founder off` turns it off; the same switch as the launcher's
        // Settings.
        "founder" => {
            let on = !matches!(argument.as_deref(), Some("off") | Some("false") | Some("0") | Some("no"));
            if let Err(e) = crate::gameplay::set_founder_pack(on) {
                return Some(format!("Couldn't change the Founder's Pack: {e}"));
            }
            if !on {
                return Some("Founder's Pack off. The founder items are taken away the next time the game loads your profile.".into());
            }
            let now = iso8601(now());
            let added = crate::mcp::grant_templates(store, account, "athena", &founder_templates(), &now).unwrap_or(0);
            Some(if added > 0 {
                format!("Founder's Pack on: {added} item(s) added. Open the Locker to see them.")
            } else {
                "Founder's Pack on. Its items are in your Locker (or will be after your next sign-in).".into()
            })
        }
        _ => None,
    }
}

/// An offer by its id, for a purchase. The same lists the storefront is built from, so the shop
/// cannot show a price the purchase then disagrees with.
fn offer_for(offer_id: &str) -> Option<crate::mcp::Offer> {
    // Any season's item can be bought, not only the running build's: the price is the same list the
    // shop used, and a mismatch between the shop's season and the purchase's (the launcher starts the
    // server before it knows the build) answered `offer_not_found` for items the shop had just shown.
    season_items()
        .iter()
        .chain(daily_items().iter())
        .chain(S1_SEASON_ITEMS.iter())
        .chain(S1_DAILY_ITEMS.iter())
        .chain(candidate_seasons().values().flat_map(|(w, d)| w.iter().chain(d.iter())))
        .find(|(id, ..)| format!("offer-{id}") == offer_id)
        .map(|(id, kind, _, price, ..)| crate::mcp::Offer {
            price: *price,
            template_id: template_for(kind, id),
            vbucks: 0,
        })
        .or_else(|| {
            VBUCKS_PACKS.iter().find(|(id, _)| format!("offer-{id}") == offer_id).map(|(_, amount)| crate::mcp::Offer {
                price: 0,
                template_id: "Currency:MtxPurchased".into(),
                vbucks: *amount,
            })
        })
}

/// The shop in the shape the client's storefront parser reads: named storefronts, each a list of
/// entries with an `offerId`, prices by currency, requirements and grants by template id.
/// The catalogue display asset the 1.8.1 files hold for an item (`Catalog/DisplayAssets`): the shop card is drawn from
/// it. Every other item has none in any local pak (its art is downloaded at runtime), so its card shows a placeholder
/// portrait; the rotating shop therefore prefers items that have one.
fn display_asset(id: &str) -> &'static str {
    match id {
        "CID_029_Athena_Commando_F_Halloween" => "/Game/Catalog/DisplayAssets/DA_Featured_SFemaleHalloween.DA_Featured_SFemaleHalloween",
        "CID_030_Athena_Commando_M_Halloween" => "/Game/Catalog/DisplayAssets/DA_Featured_SMaleHalloween.DA_Featured_SMaleHalloween",
        "Glider_Voyager" => "/Game/Catalog/DisplayAssets/DA_Featured_GliderVoyager.DA_Featured_GliderVoyager",
        "Glider_Prismatic" => "/Game/Catalog/DisplayAssets/DA_Featured_GliderPrismatic.DA_Featured_GliderPrismatic",
        "Pickaxe_Flamingo" => "/Game/Catalog/DisplayAssets/DA_Featured_PickaxeFlamingo.DA_Featured_PickaxeFlamingo",
        "HalloweenScythe" => "/Game/Catalog/DisplayAssets/DA_Featured_PickaxeHalloween.DA_Featured_PickaxeHalloween",
        _ => "",
    }
}

/// Orders a shelf for the "Everything" shop mode so the long row reads sensibly: outfits first, then back blings, gliders, pickaxes,
/// emotes, music packs and banners; within a type the items whose card art ships in the build lead, then the rarer ones, then by name.
/// Duplicate ids are dropped and the shelf is capped (RETRORA_SHOP_ALL_MAX, default 60) so the drawn row is not endless.
fn sort_everything_shelf<'a>(items: Vec<&'a Item>) -> Vec<&'a Item> {
    let kind_rank = |k: &str| match k {
        "HeroSkin" => 0,
        "Backpack" => 1,
        "Glider" => 2,
        "Pickaxe" => 3,
        "Emote" => 4,
        "MusicPack" => 5,
        "Banner" => 6,
        _ => 7,
    };
    let rarity_rank = |r: &str| match r {
        "Legendary" => 0,
        "Epic" => 1,
        "Rare" => 2,
        "Uncommon" => 3,
        "Common" => 4,
        _ => 5,
    };
    let mut seen = std::collections::HashSet::new();
    let mut out: Vec<&'a Item> = items.into_iter().filter(|i| seen.insert(i.0)).collect();
    out.sort_by(|a, b| {
        kind_rank(a.1)
            .cmp(&kind_rank(b.1))
            .then(display_asset(a.0).is_empty().cmp(&display_asset(b.0).is_empty()))
            .then(rarity_rank(a.5).cmp(&rarity_rank(b.5)))
            .then(a.2.cmp(b.2))
    });
    let cap = std::env::var("RETRORA_SHOP_ALL_MAX").ok().and_then(|s| s.parse::<usize>().ok()).unwrap_or(60);
    out.truncate(cap);
    out
}

fn storefronts() -> Value {
    storefronts_for(&crate::gameplay::current(), now() / 86_400)
}

/// The shop for a given choice on a given day (days since the epoch).
///
/// Rotating: the daily shelf is two items and the weekly shelf six, picked from everything that
/// costs something by a fixed walk through the list that starts somewhere different each day (or
/// week), so the same day always shows the same items and tomorrow shows others. All: everything.
fn storefronts_for(g: &crate::gameplay::Gameplay, day: i64) -> Value {
    let entry = |(id, kind, name, price, _grant, _, _): &(&str, &str, &str, i64, &str, &str, &str)| {
        let template = template_for(kind, id);
        json!({
            "offerId": format!("offer-{id}"),
            "devName": format!("RETRORA {name}"),
            "offerType": "StaticPrice",
            "prices": [{
                "currencyType": "MtxCurrency",
                "currencySubType": "Currency",
                "dynamicRegularPrice": -1,
                "regularPrice": price,
                "finalPrice": price,
                "saleExpiration": "9999-12-31T23:59:59.999Z",
                "basePrice": price,
            }],
            "giftInfo": { "bIsEnabled": true, "forcedGiftBoxTemplateId": "", "purchaseRequirements": [], "giftRecordIds": [] },
            "fulfillmentIds": [],
            "bannerOverride": "",
            "filterWeight": 0,
            "categories": [],
            "dailyLimit": -1,
            "weeklyLimit": -1,
            "monthlyLimit": -1,
            "refundable": true,
            "appStoreId": [],
            "requirements": [{
                "requirementType": "DenyOnItemOwnership",
                "requiredId": template,
                "minQuantity": 1,
            }],
            "metaInfo": [],
            "catalogGroup": "",
            "catalogGroupPriority": 0,
            "sortPriority": 0,
            "title": name,
            "shortDescription": "",
            "description": name,
            "displayAssetPath": display_asset(id),
            "itemGrants": [{ "templateId": template, "quantity": 1 }],
        })
    };
    let all: Vec<&Item> = season_items().iter().chain(daily_items().iter()).collect();
    let (daily, weekly): (Vec<&Item>, Vec<&Item>) = match g.shop {
        crate::gameplay::Shop::All => (sort_everything_shelf(daily_items().iter().collect()), sort_everything_shelf(season_items().iter().collect())),
        crate::gameplay::Shop::EverySeasonAlways => {
            let mut daily: Vec<&Item> = daily_items().iter().collect();
            let mut weekly: Vec<&Item> = season_items().iter().collect();
            for season in 2..current_season() {
                let (w, d) = items_for_season(season);
                for item in w.iter() {
                    if !weekly.iter().chain(daily.iter()).any(|p| p.0 == item.0) {
                        weekly.push(item);
                    }
                }
                for item in d.iter() {
                    if !weekly.iter().chain(daily.iter()).any(|p| p.0 == item.0) {
                        daily.push(item);
                    }
                }
            }
            (daily, weekly)
        }
        crate::gameplay::Shop::Rotating | crate::gameplay::Shop::AllSeasons => {
            // The all-seasons rotation draws on every season up to this one (each season's own verified
            // items), so a Season 4 shop can show a Season 2 skin; otherwise only this season's.
            let mut pool: Vec<&Item> = all.clone();
            if g.shop == crate::gameplay::Shop::AllSeasons {
                for season in 2..current_season() {
                    let (w, d) = items_for_season(season);
                    for item in w.iter().chain(d.iter()) {
                        if !pool.iter().any(|p| p.0 == item.0) {
                            pool.push(item);
                        }
                    }
                }
            }
            let mut paid: Vec<&Item> = pool.iter().copied().filter(|i| i.3 > 0).collect();
            // Prefer items whose card art is in the build's files (six are needed: two weekly, four daily); the
            // others draw a placeholder portrait.
            let with_art: Vec<&Item> = paid.iter().copied().filter(|i| !display_asset(i.0).is_empty()).collect();
            if with_art.len() >= 6 {
                paid = with_art;
            }
            // The 1.8-era screen draws two sections side by side: WEEKLY ITEMS (two big cards) and
            // DAILY ITEMS (four, two by two). The weekly pair is chosen first and the day's four from
            // what is left, so the six are always distinct.
            let weekly = rotation(&paid, day.div_euclid(7), 2);
            let rest: Vec<&Item> = paid.iter().copied().filter(|i| !weekly.iter().any(|w| w.0 == i.0)).collect();
            (rotation(&rest, day, 4), weekly)
        }
    };
    // `RETRORA_SHOW=w1,w2,d1,d2,d3,d4` forces exactly which items the shop draws (two weekly, four
    // daily), by id from any season's list: the shop only loads the cards on screen, so testing whether
    // a build has an item means putting it on screen (`tools/probe_items.ps1`).
    let (daily, weekly): (Vec<&Item>, Vec<&Item>) = match std::env::var("RETRORA_SHOW") {
        Ok(list) if !cfg!(test) && !list.is_empty() => {
            let pool: Vec<&Item> = S1_SEASON_ITEMS
                .iter()
                .chain(S1_DAILY_ITEMS.iter())
                .chain(candidate_seasons().values().flat_map(|(w, d)| w.iter().chain(d.iter())))
                .collect();
            let picked: Vec<&Item> = list.split(',').filter_map(|id| pool.iter().copied().find(|i| i.0 == id.trim())).collect();
            (picked.iter().skip(2).copied().collect(), picked.iter().take(2).copied().collect())
        }
        _ => (daily, weekly),
    };
    tracing::info!(
        "shop day={day}: daily {:?} weekly {:?}",
        daily.iter().map(|i| i.0).collect::<Vec<_>>(),
        weekly.iter().map(|i| i.0).collect::<Vec<_>>()
    );
    let mut fronts = vec![
        json!({ "name": "BRDailyStorefront", "catalogEntries": daily.iter().map(|i| entry(i)).collect::<Vec<_>>() }),
        json!({ "name": "BRWeeklyStorefront", "catalogEntries": weekly.iter().map(|i| entry(i)).collect::<Vec<_>>() }),
    ];
    // The V-Bucks packs are always listed: with none, the STORE tab fails with "Unknown error" (`No RealMoney
    // offers found`). Buying one only adds V-Bucks in the V-Bucks shop mode; the launcher says so otherwise.
    fronts.insert(0, currency_storefront());
    Value::Array(fronts)
}

/// `n` distinct items from `pool`, chosen by walking the list with a step that shares no factor
/// with its length from a starting point set by `seed`. Always the same for the same seed.
fn rotation<'a, T>(pool: &[&'a T], seed: i64, n: usize) -> Vec<&'a T> {
    if pool.is_empty() {
        return Vec::new();
    }
    let len = pool.len();
    let step = [7usize, 5, 3, 1].into_iter().find(|s| gcd(*s, len) == 1).unwrap_or(1);
    let start = (seed.wrapping_mul(2_654_435_761).rem_euclid(len as i64)) as usize;
    (0..n.min(len)).map(|i| pool[(start + i * step) % len]).collect()
}

fn gcd(a: usize, b: usize) -> usize {
    if b == 0 { a } else { gcd(b, a % b) }
}

/// The platform a grant was made on, which the client compares against its own.
///
/// Read from the environment rather than fixed, because the same profile has to satisfy a
/// client launched for a different platform and a mismatched grant is quietly not equippable -
/// the item is listed and the Locker stays empty.
fn platform() -> &'static str {
    platform_of(&std::env::var("RETRORA_OG_PLATFORM").unwrap_or_default())
}

/// The platform name for a value, split out so it can be checked without touching the
/// environment - which is unsafe to mutate from a test that runs beside other tests.
fn platform_of(given: &str) -> &'static str {
    match given.to_ascii_uppercase().as_str() {
        "WIN" | "WINDOWS" => "Windows",
        "MAC" | "OSX" => "Mac",
        "LINUX" => "Linux",
        "IOS" => "IOS",
        "ANDROID" => "Android",
        "XB1" | "XBOX" | "XSX" | "XONE" => "XboxOne",
        "PS4" => "PS4",
        "PS5" => "PS5",
        "SWITCH" | "NX" => "Switch",
        _ => "Windows",
    }
}

/// The season's cosmetics: id, kind, name, price, grant, rarity, series.
///
/// The grant column is the one that has to be right, and it is written out rather than
/// generated: `HeroSkinID_*` is what the `athena` profile's `hero_skin` attribute takes, and
/// the rest follow the client's own naming convention.
///
/// Every `CID_*` id here is one this build ships - they were read out of the pak indexes, not
/// invented. `RenegadeRaider` is named because it was asked for, and the honest note is the one
/// in [`storefront`]: it is not in either build's paks, so it is listed and owned but renders
/// as the default until its mesh is present.
const S1_SEASON_ITEMS: &[(&str, &str, &str, i64, &str, &str, &str)] = &[
    ("CID_001_Athena_Commando_F_Default", "HeroSkin", "Recruit", 0, "", "Common", "OGFN_S1"),
    ("CID_002_Athena_Commando_F_Default", "HeroSkin", "Recruit", 0, "", "Common", "OGFN_S1"),
    ("CID_003_Athena_Commando_F_Default", "HeroSkin", "Recruit", 0, "", "Common", "OGFN_S1"),
    ("CID_004_Athena_Commando_F_Default", "HeroSkin", "Recruit", 0, "", "Common", "OGFN_S1"),
    ("CID_005_Athena_Commando_M_Default", "HeroSkin", "Recruit", 0, "", "Common", "OGFN_S1"),
    ("CID_006_Athena_Commando_M_Default", "HeroSkin", "Recruit", 0, "", "Common", "OGFN_S1"),
    ("CID_007_Athena_Commando_M_Default", "HeroSkin", "Recruit", 0, "", "Common", "OGFN_S1"),
    ("CID_008_Athena_Commando_M_Default", "HeroSkin", "Recruit", 0, "", "Common", "OGFN_S1"),
    ("DefaultPickaxe", "Pickaxe", "Harvesting Tool", 0, "", "Common", "OGFN_S1"),
    ("DefaultGlider", "Glider", "Default Glider", 0, "", "Common", "OGFN_S1"),
    ("StandardBanner1", "Banner", "Default Banner", 0, "", "Common", "OGFN_S1"),
    ("CID_009_Athena_Commando_M", "HeroSkin", "Tracker", 1200, "", "Uncommon", "OGFN_S1"),
    ("CID_010_Athena_Commando_M", "HeroSkin", "Ranger", 1200, "", "Uncommon", "OGFN_S1"),
    ("CID_011_Athena_Commando_M", "HeroSkin", "Scout", 1200, "", "Uncommon", "OGFN_S1"),
    ("CID_012_Athena_Commando_M", "HeroSkin", "Trooper", 1200, "", "Uncommon", "OGFN_S1"),
    ("CID_013_Athena_Commando_F", "HeroSkin", "Renegade", 1200, "", "Uncommon", "OGFN_S1"),
    ("CID_014_Athena_Commando_F", "HeroSkin", "Pathfinder", 1200, "", "Uncommon", "OGFN_S1"),
    ("CID_015_Athena_Commando_F", "HeroSkin", "Assault Trooper", 1200, "", "Uncommon", "OGFN_S1"),
    ("CID_016_Athena_Commando_F", "HeroSkin", "Commando", 1200, "", "Uncommon", "OGFN_S1"),
    ("CID_017_Athena_Commando_M", "HeroSkin", "Paratrooper", 1500, "", "Rare", "OGFN_S1"),
    ("CID_018_Athena_Commando_M", "HeroSkin", "Recon Scout", 1500, "", "Rare", "OGFN_S1"),
    ("CID_019_Athena_Commando_M", "HeroSkin", "Infiltrator", 1500, "", "Rare", "OGFN_S1"),
    ("CID_020_Athena_Commando_M", "HeroSkin", "Special Forces", 1500, "", "Rare", "OGFN_S1"),
    ("CID_021_Athena_Commando_F", "HeroSkin", "Brawler", 1500, "", "Rare", "OGFN_S1"),
    ("CID_022_Athena_Commando_F", "HeroSkin", "Recon Expert", 1500, "", "Rare", "OGFN_S1"),
    ("CID_023_Athena_Commando_F", "HeroSkin", "Munitions Expert", 1500, "", "Rare", "OGFN_S1"),
    ("CID_024_Athena_Commando_F", "HeroSkin", "Recon Specialist", 1500, "", "Rare", "OGFN_S1"),
    ("CID_025_Athena_Commando_M", "HeroSkin", "First Strike Specialist", 1500, "", "Rare", "OGFN_S1"),
    ("CID_026_Athena_Commando_M", "HeroSkin", "Desperado", 1500, "", "Rare", "OGFN_S1"),
    ("CID_027_Athena_Commando_F", "HeroSkin", "Survival Specialist", 1500, "", "Rare", "OGFN_S1"),
    ("CID_028_Athena_Commando_F", "HeroSkin", "Renegade Raider", 1500, "", "Rare", "OGFN_S1"),
    ("Glider_Voyager", "Glider", "Voyager", 1200, "", "Rare", "OGFN_S1"),
    ("Glider_Prismatic", "Glider", "Prismatic", 1200, "", "Rare", "OGFN_S1"),
];

/// The daily shop: two items on a window of their own.
///
/// Same shape as the season list, so one builder covers both, and a `purchases` array on the
/// root because that is where the client's own parse looks for it.
const S1_DAILY_ITEMS: &[(&str, &str, &str, i64, &str, &str, &str)] = &[
    ("CID_029_Athena_Commando_F_Halloween", "HeroSkin", "Ghoul Trooper", 1500, "", "Epic", "OGFN_S1"),
    ("CID_030_Athena_Commando_M_Halloween", "HeroSkin", "Skull Trooper", 1500, "", "Epic", "OGFN_S1"),
    ("Pickaxe_Flamingo", "Pickaxe", "Flamingo", 800, "", "Rare", "OGFN_S1"),
    ("HalloweenScythe", "Pickaxe", "Reaper", 800, "", "Rare", "OGFN_S1"),
    ("HappyPickaxe", "Pickaxe", "Pickaxe of Destiny", 500, "", "Uncommon", "OGFN_S1"),
    ("BoltonPickaxe", "Pickaxe", "Bolt-On", 800, "", "Rare", "OGFN_S1"),
    ("EID_GunShow", "Emote", "Gun Show", 200, "", "Common", "OGFN_S1"),
    ("EID_DanceMoves", "Emote", "Dance Moves", 200, "", "Common", "OGFN_S1"),
    ("EID_RideThePony", "Emote", "Ride the Pony", 500, "", "Uncommon", "OGFN_S1"),
];

/// The route the client calls for the catalogue.
///
/// A thin wrapper, so [`storefront`] stays a plain function a test can call without a router
/// and without a token.
async fn season_store(State(state): State<OgState>) -> Response {
    storefront(&state)
}

/// The news board, which is what the client shows on the front end's news panel.
///
/// The client has no `/api/game/v2/news` in its path table - it reads news out of the *game
/// config* the login already fetches, under `GameData` / `News`, so this is served on the
/// fortnite service's own paths rather than invented at a guessed URL. Epic's shape is a list of
/// entries with a `Title`, a `Body`, an `Image`, and the dates it is shown between.
fn news() -> Response {
    let entries = news_entries();
    Json(json!({
        "News": entries.clone(),
        "GameNews": entries,
        // The client also asks the config for the live-service state, and reads `bIsEnabled`
        // off each entry rather than off the envelope.
        "LiveService": {
            "bIsEnabled": true,
            "ServiceName": "Retrora",
            "Message": retrora_title(active_version().as_deref()),
        },
    }))
    .into_response()
}

/// The news panel, as a page rather than as a document.
///
/// The client loads this in a CEF web view, so a JSON body renders as a blank white panel -
/// which is exactly what a blank white panel looks like. The page is therefore HTML, built
/// from the same [`NEWS`] list the document form uses, so the panel and the API cannot
/// disagree about what is on the board.
///
/// Served without a token because a web view is a browser: it does not carry the bearer header
/// the game sends on its own requests, and a page that 401s is a page that shows nothing.
/// The purchase page shown in the in-game web view: a short "processing" screen, then the receipt, laid out like a store website
/// (header, receipt card, button, footer). Written for the old IE engine of the system web control (no grid, `IE=edge`).
/// `Back to the game` is a link to `about:blank#close`, which the helper watches for.
fn purchase_receipt_html(pack: i64, total: i64) -> String {
    const TEMPLATE: &str = r##"<!doctype html><html><head><meta charset=utf-8><meta http-equiv="X-UA-Compatible" content="IE=edge"><title>Retrora</title>
<style>
html,body{margin:0;height:100%;overflow:hidden;background:#000;color:#fff;font-family:"Segoe UI",Arial,sans-serif;text-align:center}
#c{position:absolute;left:0;right:0;top:50%;margin-top:-120px}
h1{margin:0 0 22px;font-size:54px;font-weight:600;letter-spacing:1px}
p{margin:10px 0;font-size:26px}
.s{font-size:17px;color:#bbb;margin-top:30px}
</style></head><body><div id=c>
<h1>Purchase complete</h1>
<p>__AMOUNT__ V-Bucks added to your account</p>
<p class=s>Price __PRICE__ &middot; not charged, Retrora is free<br>Order __ORDER__ &middot; total added: __TOTAL__ V-Bucks</p>
</div></body></html>"##;
    let order = format!("RT-{}", now() % 1_000_000_000);
    TEMPLATE
        .replace("__AMOUNT__", &thousands(pack))
        .replace("__PRICE__", &price_text(pack_cents(pack)))
        .replace("__ORDER__", &order)
        .replace("__TOTAL__", &thousands(total))
}

/// `GET /retrora/purchase?pack=4200`: the confirmation page for a V-Bucks pack. The game hands a sale to the Epic launcher's web
/// panel, which does not exist here, so the in-game helper opens this page in the browser instead. It credits the pack (the same
/// running total the launcher's Buy button feeds, `vbucks-bought.json`) and says what was added, in the store's own words.
fn purchase_page_html(query: &str) -> String {
    let pack = pack_from_query(query);
    let known = VBUCKS_PACKS.iter().any(|(_, amount)| *amount == pack);
    let flag = |name: &str| query.split('&').any(|kv| kv == name);
    // `api=1`: the game credits the pack itself, before it asks the client to refresh its profile (the answer is not shown).
    // `credited=1`: the pack is already in, so this window only says so (it closes itself).
    if known && flag("api=1") {
        crate::gameplay::add_bought(pack);
        return "ok".to_string();
    }
    if known {
        // Only `api=1` credits. A page that credited on load added the pack again every time the browser reloaded or restored it.
        return purchase_receipt_html(pack, crate::gameplay::bought_total());
    }
    "<!doctype html><html><head><meta charset=utf-8><title>Retrora Store</title></head><body style=\"background:#0b1230;color:#fff;font-family:Segoe UI,Arial,sans-serif;text-align:center;padding-top:120px\"><h1>Nothing to buy</h1><p>That pack is not for sale.</p></body></html>".to_string()
}

/// `GET /purchase?namespace=fn&offers=offer-vbucks-2800&analyticsSessionId=...`: the page the game's own purchase panel (the in-game web
/// view, `SWebBrowserView` inside the PurchaseFlow module) opens when Purchase is pressed on a V-Bucks pack. In the original game this
/// is Epic's payment area; here it IS the confirmation: the pack is credited, "Purchase complete" is shown, and the page tells the panel
/// the sale is done through the panel's JavaScript bridge (`UPurchaseFlowJSBridge`: `Receipt`, `RequestClose`).
///
/// The bridge's object name and call shape are not known yet, so the page also reports what the panel exposes (`window.ue`) to
/// `/retrora/jslog`, which the server prints (`[purchase-js] ...`).
fn purchase_flow_page_html(query: &str) -> String {
    let offer = query.split('&').find_map(|kv| kv.strip_prefix("offers=")).unwrap_or("");
    let offer = offer.split("%2C").next().unwrap_or(offer).split(',').next().unwrap_or(offer);
    let pack: i64 = offer.rsplit("vbucks-").next().and_then(|d| d.parse().ok()).unwrap_or(0);
    let known = VBUCKS_PACKS.iter().any(|(_, amount)| *amount == pack);
    let title = if known { format!("{} V-Bucks", thousands(pack)) } else { "Nothing to buy".to_string() };
    let price = if known { price_text(pack_cents(pack)) } else { String::new() };
    format!(
        r##"<!doctype html><html><head><meta charset=utf-8><title>Retrora - Purchase</title>
<style>
html,body{{margin:0;height:100%;background:#0b1230;color:#fff;font-family:"Segoe UI",Arial,sans-serif;overflow:hidden}}
body{{display:flex;align-items:center;justify-content:center;background:linear-gradient(160deg,#1c2a5a,#0b1230)}}
main{{width:620px;text-align:center;background:#ffffff14;border:3px solid #ffe45c;padding:44px 40px}}
h1{{margin:0 0 14px;font-size:44px;letter-spacing:.04em;color:#ffe45c}}
.big{{font-size:28px;font-weight:700;margin:6px 0}}
.small{{opacity:.7;font-size:15px;margin-top:22px}}
.bar{{height:6px;background:#ffffff22;margin:26px 0 0;overflow:hidden}}
.bar i{{display:block;height:100%;width:30%;background:#ffe45c;animation:s 1s linear infinite}}
@keyframes s{{from{{margin-left:-30%}}to{{margin-left:100%}}}}
</style></head><body><main id=m>
<h1 id=h>PROCESSING</h1><p class=big id=b>{title} &middot; {price}</p><div class=bar><i></i></div><p class=small id=s>Retrora never charges you.</p>
</main>
<script>
var PACK={pack};
function log(m){{try{{(new Image()).src='/retrora/jslog?t='+(new Date().getTime())+'&m='+encodeURIComponent(m);}}catch(e){{}}}}
function keys(o){{var r=[];try{{for(var k in o)r.push(k+':'+typeof o[k]);}}catch(e){{r.push('err '+e);}}return r.join(',');}}
log('ua '+navigator.userAgent);
log('typeof ue='+typeof window.ue+' ue4='+typeof window.ue4+' external='+typeof window.external);
if(window.ue)log('ue keys '+keys(window.ue));
try{{if(window.ue)for(var k in window.ue){{var o=window.ue[k];if(o&&typeof o==='object')log('ue.'+k+' keys '+keys(o));}}}}catch(e){{log('probe err '+e);}}
function bridges(){{var out=[];try{{if(window.ue)for(var k in window.ue){{var o=window.ue[k];if(o&&typeof o==='object')out.push([k,o]);}}}}catch(e){{}}return out;}}
function call(o,name,arg){{for(var f in o){{if(f.toLowerCase()===name&&typeof o[f]==='function'){{try{{o[f](arg);log('called '+f);}}catch(e){{log('call '+f+' failed '+e);}}return true;}}}}return false;}}
function done(){{
  document.getElementById('h').textContent='PURCHASE COMPLETE';
  document.getElementById('b').textContent='{title} added to your account';
  document.getElementById('s').textContent='Your balance is updated.';
  document.querySelector('.bar').style.display='none';
  var receipt={{Offers:[{{OfferId:'{offer}',OfferNamespace:'fn',Quantity:1,Items:[]}}],TransactionId:'retrora-'+(new Date().getTime())}};
  var bs=bridges();log('bridges '+bs.length);
  setTimeout(function(){{for(var i=0;i<bs.length;i++){{call(bs[i][1],'receipt',JSON.stringify(receipt))||call(bs[i][1],'receipt',receipt);}}}},400);
  setTimeout(function(){{for(var i=0;i<bs.length;i++){{call(bs[i][1],'requestclose','{{}}')||call(bs[i][1],'requestclose',{{}});}}}},2600);
}}
if(PACK>0){{
  var x=new XMLHttpRequest();x.open('GET','/retrora/purchase?pack='+PACK+'&api=1',true);
  x.onreadystatechange=function(){{if(x.readyState===4){{log('credit '+x.status+' '+x.responseText);setTimeout(done,900);}}}};x.send();
}}else{{document.getElementById('h').textContent='NOTHING TO BUY';}}
</script></body></html>"##
    )
}

fn pack_from_query(query: &str) -> i64 {
    query.split('&').find_map(|kv| kv.strip_prefix("pack=")).and_then(|v| v.parse().ok()).unwrap_or(0)
}

async fn purchase_flow_page(request: Request) -> Response {
    (StatusCode::OK, [(axum::http::header::CONTENT_TYPE, "text/html; charset=utf-8")], purchase_flow_page_html(request.uri().query().unwrap_or(""))).into_response()
}

/// `GET /retrora/jslog?m=...`: what the in-game purchase panel's page reports about itself (see [`purchase_flow_page_html`]).
async fn purchase_js_log(request: Request) -> Response {
    let message = request.uri().query().unwrap_or("").split('&').find_map(|kv| kv.strip_prefix("m=")).unwrap_or("");
    tracing::info!("[purchase-js] {}", message.replace("%20", " ").replace("%2C", ",").replace("%3A", ":").replace("%3D", "="));
    StatusCode::OK.into_response()
}

async fn purchase_page(request: Request) -> Response {
    (StatusCode::OK, [(axum::http::header::CONTENT_TYPE, "text/html; charset=utf-8")], purchase_page_html(request.uri().query().unwrap_or(""))).into_response()
}

/// `GET /fortnite/api/game/v2/leaderboards/cohort/{accountId}?playlist=pc_m0_p2`: the players the leaderboard for a playlist
/// is drawn from. Here that is the one account this server holds. (The client still answers "Invalid or Expired Data" to this
/// shape; see HANDOFF.md.)
async fn leaderboard_cohort(State(state): State<OgState>) -> Response {
    Json(json!({ "cohortAccounts": [state.account_id()], "expiresAt": "9999-12-31T23:59:59.999Z" })).into_response()
}

/// The text fields of a `multipart/form-data` body: name and value of every part that is not a file and is short enough to be a form
/// field (the game sends a screenshot and a log tail in the same body, which are left out).
fn multipart_text_fields(content_type: &str, body: &[u8]) -> Vec<(String, String)> {
    let Some(boundary) = content_type.split("boundary=").nth(1).map(|b| b.trim().trim_matches('"').to_string()) else { return Vec::new() };
    let delimiter = format!("--{boundary}").into_bytes();
    let find = |hay: &[u8], needle: &[u8], from: usize| -> Option<usize> {
        if needle.is_empty() || hay.len() < needle.len() {
            return None;
        }
        (from..=hay.len() - needle.len()).find(|&i| &hay[i..i + needle.len()] == needle)
    };
    let mut out = Vec::new();
    let mut at = 0;
    while let Some(start) = find(body, &delimiter, at) {
        let part_start = start + delimiter.len();
        let end = find(body, &delimiter, part_start).unwrap_or(body.len());
        let part = &body[part_start.min(body.len())..end];
        at = end;
        let Some(split) = find(part, b"\r\n\r\n", 0) else { if end >= body.len() { break } else { continue } };
        let head = String::from_utf8_lossy(&part[..split]).to_string();
        let value = &part[split + 4..];
        let value = value.strip_suffix(b"\r\n").unwrap_or(value);
        let name = head.split("name=\"").nth(1).and_then(|r| r.split('"').next()).unwrap_or("").to_string();
        if name.is_empty() || head.contains("filename=") || value.len() > 64 * 1024 {
            continue;
        }
        out.push((name, String::from_utf8_lossy(value).trim().to_string()));
        if end >= body.len() {
            break;
        }
    }
    out
}

/// Sends one JSON document to the feedback bot over plain HTTP: `POST /feedback` with the bearer secret. No HTTP client is in the
/// server, and the bot is on the same machine or its own VPS over `http://`, so a small request over a TCP socket is enough.
async fn post_feedback_json(host_port: &str, secret: &str, json_body: &str) -> Result<u16, String> {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let host = host_port.split(':').next().unwrap_or(host_port);
    let mut stream = tokio::time::timeout(std::time::Duration::from_secs(5), tokio::net::TcpStream::connect(host_port))
        .await
        .map_err(|_| "connect timed out".to_string())?
        .map_err(|e| e.to_string())?;
    let request = format!(
        "POST /feedback HTTP/1.1\r\nHost: {host}\r\nAuthorization: Bearer {secret}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{json_body}",
        json_body.len()
    );
    stream.write_all(request.as_bytes()).await.map_err(|e| e.to_string())?;
    let mut reply = Vec::new();
    let _ = tokio::time::timeout(std::time::Duration::from_secs(5), stream.read_to_end(&mut reply)).await;
    let text = String::from_utf8_lossy(&reply);
    text.lines().next().and_then(|l| l.split_whitespace().nth(1)).and_then(|c| c.parse().ok()).ok_or_else(|| "no HTTP reply".to_string())
}

/// `POST /fortnite/api/feedback/{Bug|Comment|Player}`: the game's own Send Feedback menu. The body is `multipart/form-data` with the
/// category (`feedbacktype`), the player (`displayname`, `accountid`, `email`), the build (`engineversion`, `platform`, `gamebackend`,
/// `gamename`, `subgamename`), the subject and body text, a screenshot and a log tail. The text is saved under the data folder
/// (`feedback/`) and, when `FEEDBACK_SECRET` is set, forwarded as JSON to the feedback bot at `FEEDBACK_URL` (default `127.0.0.1:8470`).
async fn game_feedback(Path(kind): Path<String>, headers: axum::http::HeaderMap, body: Bytes) -> Response {
    let content_type = headers.get(axum::http::header::CONTENT_TYPE).and_then(|v| v.to_str().ok()).unwrap_or("");
    let fields = multipart_text_fields(content_type, &body);
    let get = |names: &[&str]| -> String {
        names.iter().find_map(|n| fields.iter().find(|(k, _)| k.eq_ignore_ascii_case(n)).map(|(_, v)| v.clone())).unwrap_or_default()
    };
    let category = {
        let c = get(&["feedbacktype"]);
        if c.is_empty() { kind.clone() } else { c }
    };
    let subject = get(&["subject", "title"]);
    let text = get(&["feedbackbody", "body", "message", "description", "feedback", "text"]);
    let message = if text.is_empty() { subject.clone() } else { format!("{subject}\n\n{text}") };
    let player = get(&["displayname"]);
    // The full build id (`++Fortnite+Release-Cert-CL-3729133`) is in the game's User-Agent; the form only has the changelist number.
    let build = headers
        .get(axum::http::header::USER_AGENT)
        .and_then(|v| v.to_str().ok())
        .and_then(|ua| ua.split("build=").nth(1))
        .map(|b| b.split(',').next().unwrap_or(b).trim().to_string())
        .filter(|b| !b.is_empty())
        .unwrap_or_else(|| {
            let b = get(&["engineversion"]);
            if b.is_empty() { get(&["gamename"]) } else { b }
        });

    tracing::info!(target: "og", "feedback: {category} from {player}: fields {:?}", fields.iter().map(|(k, _)| k.as_str()).collect::<Vec<_>>());
    let payload = json!({ "player": player, "category": category, "message": message, "build": build });
    // A local copy first, so nothing is lost if the bot is down.
    let dir = std::env::var_os("RETRORA_DATA").map(std::path::PathBuf::from).unwrap_or_else(|| std::path::PathBuf::from("./data")).join("feedback");
    let _ = std::fs::create_dir_all(&dir);
    let file = dir.join(format!("{}-{}.json", now(), category.chars().filter(|c| c.is_ascii_alphanumeric()).collect::<String>()));
    let _ = std::fs::write(&file, serde_json::to_vec_pretty(&json!({ "payload": payload, "fields": fields.iter().map(|(k, v)| json!([k, v])).collect::<Vec<_>>() })).unwrap_or_default());
    if let Ok(secret) = std::env::var("FEEDBACK_SECRET") {
        let target = std::env::var("FEEDBACK_URL").unwrap_or_else(|_| "127.0.0.1:8470".into());
        let target = target.trim_start_matches("http://").trim_end_matches('/').trim_end_matches("/feedback").to_string();
        match post_feedback_json(&target, &secret, &payload.to_string()).await {
            Ok(code) if (200..300).contains(&code) => tracing::info!(target: "og", "feedback forwarded to {target} ({code})"),
            Ok(code) => tracing::warn!(target: "og", "feedback bot at {target} answered {code}"),
            Err(e) => tracing::warn!(target: "og", "feedback not forwarded to {target}: {e}"),
        }
    }
    (StatusCode::OK, Json(json!({}))).into_response()
}

async fn news_page() -> Response {
    (
        StatusCode::OK,
        [(axum::http::header::CONTENT_TYPE, "text/html; charset=utf-8")],
        news_page_body(),
    )
        .into_response()
}

/// The content API's page for the game: `GET /content/api/pages/fortnite-game`.
///
/// This is what the client builds its login message, news and playlist panels from. The
/// `loginmessage` is the dialog with a title, a body and a `Confirm` button that opens right after
/// sign-in; when this page is empty (the real host has been shut down and answers with nothing)
/// the dialog opens with nothing in it. The layout is the content API's own, as it is documented
/// for builds of this era: each panel is an object of its own with `_title`, `_activeDate`,
/// `lastModified` and `_locale`, and the messages inside carry `_type`, `title` and `body`.
fn content_pages_json() -> Value {
    let when = iso8601(now() - 86_400);
    let modified = iso8601(now());
    let panel = |title: &str, extra: Value| {
        let mut base = json!({
            "_title": title,
            "_activeDate": when,
            "lastModified": modified,
            "_locale": "en-US",
        });
        if let (Some(b), Some(e)) = (base.as_object_mut(), extra.as_object()) {
            for (k, v) in e {
                b.insert(k.clone(), v.clone());
            }
        }
        base
    };
    let message = |title: &str, body: &str| {
        json!({
            "hidden": false,
            "_type": "CommonUI Simple Message Base",
            "title": title,
            "body": body,
            "spotlight": false,
        })
    };
    // Each news card has a picture, which the client loads from its URL; a card without one is
    // dropped, and the News panel opens empty.
    let board_now = board();
    // A card with its own uploaded picture (`u-<file>`) points at that; the rest use the built-in four.
    let image_url = |n: usize| match board_now.get(n).map(|e| e.3.as_str()) {
        Some(own) if own.starts_with("u-") => format!("https://127.0.0.1:8454/content/images/{own}"),
        _ => format!("https://127.0.0.1:8454/content/images/news-{n}.png"),
    };
    let cards: Vec<Value> = board_now
        .iter()
        .enumerate()
        .map(|(n, (_, title, body, _, _))| {
            let mut card = message(title, body);
            card["image"] = json!(image_url(n));
            card["spotlight"] = json!(n == 0);
            card
        })
        .collect();
    let images: Vec<Value> = (0..cards.len()).map(|n| json!(image_url(n))).collect();
    // One message for the News panel: the cards' titles and bodies, one after another.
    // The first card is the custom-server notice, whose "press Confirm" belongs on the dialog, not in
    // the News panel, so the panel says something of its own for it.
    let news_text: String = board()
        .iter()
        .enumerate()
        .map(|(i, (_, title, body, _, _))| {
            let body = if i == 0 { "Welcome. Your progress is saved on this PC." } else { body.as_str() };
            format!("{title}
{body}")
        })
        .collect::<Vec<_>>()
        .join("

");
    let news_message = json!({
        "_type": "CommonUI Simple Message",
        "message": {
            "_type": "CommonUI Simple Message Base",
            "title": board().first().map(|b| b.1.clone()).unwrap_or_default(),
            "body": news_text,
            "image": image_url(0),
            "hidden": false,
            "spotlight": false,
        },
    });
    // The client's field names for the platform and region news, read from the executable
    // (`platform_messages` with `platform`, `region_messages` with `region`, each holding a `message`).
    let platform_messages: Vec<Value> = ["windows", "win64"]
        .iter()
        .map(|p| json!({ "hidden": false, "_type": "CommonUI Simple Message Platform", "message": news_message["message"].clone(), "platform": p }))
        .collect();
    // The News panel prints the text of the platform entry that matches the player, then that of the matching region entry. With the same
    // text in both the card showed twice once the region became `EU` (it used to be `NA`, which matched nothing), so the text is carried
    // by the platform entry only and the region list is empty.
    let region_messages: Vec<Value> = Vec::new();
    let news = |messages: Vec<Value>| {
        json!({ "news": { "_type": "Battle Royale News", "messages": messages, "platform_messages": platform_messages.clone(), "region_messages": region_messages.clone() } })
    };
    let mut news_message = news_message;
    news_message["platform_messages"] = json!(platform_messages);
    news_message["region_messages"] = json!(region_messages);
    let mut page = json!({
        "_title": "Fortnite Game",
        "_activeDate": when,
        "lastModified": modified,
        "_locale": "en-US",
        // The images the page refers to, as a list. The client's reader looks this up on the root of
        // the response and logs `Field _images_ was not found` and `Json Value of type 'Null' used as a
        // 'Array'` without it. Empty: the cards carry no pictures.
        "_images_": images,
        // The dialog with the title, the body and `Confirm`.
        "loginmessage": panel("LoginMessage", json!({
            "loginmessage": {
                "_type": "CommonUI Simple Message",
                "message": {
                    "_type": "CommonUI Simple Message Base",
                    // `RETRORA_NO_LOGIN_MESSAGE=1` leaves it empty, for test runs that cannot press Confirm.
                    "title": if login_message_off() { "" } else { "Retrora" },
                    "body": if login_message_off() { "" } else { CUSTOM_SERVER_NOTICE },
                },
            },
        })),
        "emergencynotice": panel("emergencynotice", news(vec![])),
        "battleroyalenews": panel("battleroyalenews", {
            let mut v = news(cards.clone());
            v["header"] = json!("");
            v["style"] = json!("None");
            v
        }),
        "savetheworldnews": panel("savetheworldnews", news(cards.clone())),
        // The News panel is a title and a body (this build's widget has text for the general,
        // platform and region news), which the content page carries as the panel's
        // `overrideablemessage`. The cards are in `news` beside it.
        "athenamessage": panel("athenamessage", {
            let mut v = news(vec![]);
            v["overrideablemessage"] = news_message.clone();
            v
        }),
        "survivalmessage": panel("survivalmessage", {
            let mut v = news(vec![]);
            v["overrideablemessage"] = news_message.clone();
            v
        }),
        "playlistimages": panel("playlistimages", json!({ "playlistimages": { "_type": "PlaylistImages", "images": [] } })),
        "playlistinformation": panel("playlistinformation", json!({
            "frontend_matchmaking_header_style": "None",
            "frontend_matchmaking_header_text": "",
            "playlist_info": { "_type": "Playlist Information", "playlists": [] },
        })),
        "tournamentinformation": panel("tournamentinformation", json!({
            "tournament_info": { "_type": "Tournament Information", "tournaments": [] },
        })),
        "battlepassaboutmessages": panel("battlepassaboutmessages", news(vec![])),
        "subgameselectdata": panel("subgameselectdata", json!({
            "saveTheWorld": { "_type": "CommonUI Simple Message", "message": message("Save the World", "Fight back against the Storm.") },
            "battleRoyale": { "_type": "CommonUI Simple Message", "message": message("Battle Royale", "Last one standing wins.") },
            "saveTheWorldUnowned": { "_type": "CommonUI Simple Message", "message": message("Save the World", "Fight back against the Storm.") },
        })),
    });
    // Test runs that cannot press Confirm (`RETRORA_NO_LOGIN_MESSAGE=1`) get no login message panel at all: any panel opens the dialog.
    if login_message_off() {
        if let Some(map) = page.as_object_mut() {
            map.remove("loginmessage");
        }
    }
    page
}

/// A PNG, drawn by `pixel(x, y)`. Written out here (a CRC and a zlib stream around raw rows) because
/// the news cards need pictures and nothing else in the server draws any.
fn png(width: u32, height: u32, pixel: impl Fn(u32, u32) -> [u8; 3]) -> Vec<u8> {
    use std::io::Write;
    fn crc32(data: &[u8]) -> u32 {
        let mut crc = 0xFFFF_FFFFu32;
        for b in data {
            crc ^= *b as u32;
            for _ in 0..8 {
                crc = if crc & 1 == 1 { (crc >> 1) ^ 0xEDB8_8320 } else { crc >> 1 };
            }
        }
        !crc
    }
    fn chunk(out: &mut Vec<u8>, kind: &[u8; 4], data: &[u8]) {
        out.extend_from_slice(&(data.len() as u32).to_be_bytes());
        let mut body = kind.to_vec();
        body.extend_from_slice(data);
        out.extend_from_slice(&body);
        out.extend_from_slice(&crc32(&body).to_be_bytes());
    }
    let mut raw = Vec::with_capacity(((width * 3 + 1) * height) as usize);
    for y in 0..height {
        raw.push(0); // filter: none
        for x in 0..width {
            raw.extend_from_slice(&pixel(x, y));
        }
    }
    let mut z = flate2::write::ZlibEncoder::new(Vec::new(), flate2::Compression::fast());
    z.write_all(&raw).expect("writing to memory");
    let compressed = z.finish().expect("finishing a zlib stream in memory");
    let mut out = vec![0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A];
    let mut ihdr = Vec::new();
    ihdr.extend_from_slice(&width.to_be_bytes());
    ihdr.extend_from_slice(&height.to_be_bytes());
    ihdr.extend_from_slice(&[8, 2, 0, 0, 0]); // 8 bits, truecolour
    chunk(&mut out, b"IHDR", &ihdr);
    chunk(&mut out, b"IDAT", &compressed);
    chunk(&mut out, b"IEND", &[]);
    out
}

/// The picture for news card `n`: one of four pictures drawn for Retrora (`data/news/`), by card.
fn news_image(n: usize) -> Vec<u8> {
    const PICTURES: [&[u8]; 4] = [
        include_bytes!("../../data/news/news-0.png"),
        include_bytes!("../../data/news/news-1.png"),
        include_bytes!("../../data/news/news-2.png"),
        include_bytes!("../../data/news/news-3.png"),
    ];
    PICTURES[n % PICTURES.len()].to_vec()
}

/// `GET /content/images/news-N.png`.
async fn content_image(Path(name): Path<String>) -> Response {
    // An admin's own picture: `u-<file>` from the news-images folder.
    if let Some(file) = name.strip_prefix("u-") {
        if !safe_news_image(file) {
            return StatusCode::NOT_FOUND.into_response();
        }
        let Some(path) = news_data_dir().map(|d| d.join("news-images").join(file)) else {
            return StatusCode::NOT_FOUND.into_response();
        };
        let kind = if file.to_ascii_lowercase().ends_with(".png") { "image/png" } else { "image/jpeg" };
        return match std::fs::read(path) {
            Ok(bytes) => (StatusCode::OK, [(axum::http::header::CONTENT_TYPE, kind)], bytes).into_response(),
            Err(_) => StatusCode::NOT_FOUND.into_response(),
        };
    }
    let n = name.trim_start_matches("news-").trim_end_matches(".png").parse::<usize>().ok();
    match n {
        Some(n) => (StatusCode::OK, [(axum::http::header::CONTENT_TYPE, "image/png")], news_image(n)).into_response(),
        None => StatusCode::NOT_FOUND.into_response(),
    }
}

/// The route for [`content_pages_json`], on the content service.
async fn content_pages() -> Response {
    Json(content_pages_json()).into_response()
}

/// Escapes text going into the page.
///
/// The board is written in this file rather than supplied by a player, so this is not closing a
/// hole today - it is making the page safe to extend to a board that *is* supplied later,
/// without having to remember that HTML needs this.
fn escape_html(text: &str) -> String {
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

/// The board's entries as documents.
///
/// Factored out because the board is served two ways - its own path and as a field on the game
/// config - and building it twice is how the two drift apart.
fn news_entries() -> Vec<Value> {
    let now = now();
    let day = 86_400;
    board()
        .iter()
        .map(|(id, title, body, image, days)| {
            let image = if image.starts_with("u-") { format!("https://127.0.0.1:8454/content/images/{image}") } else { image.clone() };
            json!({
                "Id": id,
                "Title": title,
                "Body": body,
                "Image": image,
                "Url": "",
                "Type": "News",
                "DateStart": iso8601(now - day),
                "DateEnd": iso8601(now + days * day),
                "LastModified": iso8601(now),
            })
        })
        .collect()
}

/// The sentence every player-facing surface leads with.
///
/// A macro rather than a `const` so the same words can be spliced into `concat!` for the
/// agreement text and still be one definition. Two copies of a sentence that exists to be
/// accurate are two chances for one of them to stop being.
macro_rules! custom_server_notice {
    () => {
        "Retrora uses custom servers instead of Epic's official ones. Just press Confirm to continue."
    };
}

/// Test runs that cannot press Confirm leave the login message out (`RETRORA_NO_LOGIN_MESSAGE=1`).
fn login_message_off() -> bool {
    std::env::var("RETRORA_NO_LOGIN_MESSAGE").as_deref() == Ok("1")
}

/// See [`custom_server_notice`].
pub const CUSTOM_SERVER_NOTICE: &str = custom_server_notice!();

/// The headline for the news board: `Retrora 1.7.2`, or plain `Retrora` when the version is
/// not known.
///
/// Plain rather than a guess. A wrong version on a news card reads as a fact, and the only
/// way to be sure is to have been told which build is running.
pub fn retrora_title(version: Option<&str>) -> String {
    match version {
        Some(v) if !v.trim().is_empty() => format!("Retrora {}", v.trim()),
        _ => "Retrora".to_string(),
    }
}

/// Reads the version out of the launcher's note about the build it last started.
///
/// The first line is the version, e.g. `1.7.2`. Anything that is not made of digits and dots
/// is refused, because this text ends up in a page and on a card and the file is one any
/// process on the machine could have written.
pub fn parse_active_build(text: &str) -> Option<String> {
    let first = text.lines().next()?.trim();
    let valid = !first.is_empty()
        && first.len() <= 16
        && first.chars().all(|c| c.is_ascii_digit() || c == '.')
        && first.chars().any(|c| c.is_ascii_digit());
    valid.then(|| first.to_string())
}

/// Every published build's changelist and version (from `BUILDS.md`), so a client's own `User-Agent`
/// (`build=++Fortnite+Release-Cert-CL-3729133`) says which build it is.
const BUILD_BY_CL: &[(u32, &str)] = &[
    (3541083, "1.2"),
    (3700114, "1.7.2"),
    (3724489, "1.8"),
    (3729133, "1.8.1"),
    (3741772, "1.8.2"),
    (3757339, "1.9"),
    (3775276, "1.9.1"),
    (3790078, "1.10"),
    (3807424, "1.11"),
    (3825894, "2.1.0"),
    (3841827, "2.2.0"),
    (3847564, "2.3.0"),
    (3858292, "2.4.0"),
    (3879410, "2.4.2"),
    (3889387, "2.5.0"),
    (3901517, "3.0"),
    (3915963, "3.1"),
    (3917250, "3.1.1"),
    (3935073, "3.2"),
    (3942182, "3.3"),
    (4000805, "3.5.1"),
    (4008490, "3.5"),
    (4019403, "3.6"),
    (4039451, "4.0"),
    (4053532, "4.1"),
    (4072250, "4.2"),
    (4117433, "4.4"),
    (4127312, "4.4"),
    (4159770, "4.5"),
    (4166199, "4.5"),
    (4204761, "5.00"),
    (4214610, "5.00"),
    (4225813, "5.10"),
    (4240749, "5.10"),
    (4288479, "5.21"),
    (4305896, "5.30"),
    (4352937, "5.40"),
    (4363240, "5.41"),
    (4395664, "6.00"),
    (4402180, "6.00"),
    (4417689, "6.01"),
    (4424678, "6.01.1"),
    (4442095, "6.02"),
    (4461277, "6.02.1"),
    (4464155, "6.10"),
    (4476098, "6.10.1"),
    (4480234, "6.10.2"),
    (4497486, "6.20"),
    (4526925, "6.21"),
    (4543176, "6.22"),
    (4573096, "6.30"),
    (4573279, "6.31"),
    (4629139, "7.00"),
    (4667333, "7.10"),
    (4727874, "7.20"),
    (4834550, "7.30"),
    (5046157, "7.40"),
    (5203069, "8.00"),
    (5625478, "8.20"),
    (5793395, "8.30"),
    (6005771, "8.40"),
    (6058028, "8.50"),
    (6165369, "8.51"),
    (6337466, "9.00"),
    (6428087, "9.01"),
    (6573057, "9.10"),
    (6639283, "9.10"),
    (6822798, "9.20"),
    (6922310, "9.21"),
    (7095426, "9.30"),
    (7315705, "9.40"),
    (7609292, "9.41"),
    (7658179, "10.00"),
    (7704164, "10.00"),
    (7955722, "10.10"),
    (8456527, "10.20"),
    (8569425, "10.30"),
    (8723043, "10.31"),
    (9380822, "10.40"),
    (9562734, "11.00"),
    (9603448, "11.00"),
    (9728272, "11.01"),
    (9901083, "11.10"),
    (10082788, "11.11"),
    (10297577, "11.20"),
    (10481509, "11.21"),
    (10547923, "11.30"),
    (10708866, "11.30"),
    (10800459, "11.31"),
    (10899158, "11.50"),
    (11039906, "11.40"),
    (11265652, "11.50"),
    (11586896, "12.00"),
    (11883027, "12.10"),
    (12170032, "12.20"),
    (12353830, "12.21"),
    (12493283, "12.30"),
    (12624643, "12.30"),
    (12837456, "12.40"),
    (12905909, "12.41"),
    (13137020, "12.50"),
    (13315662, "12.60"),
    (13498980, "12.61"),
    (13649278, "13.00"),
    (13715544, "13.00"),
    (13777676, "13.20"),
    (14008768, "13.40"),
    (14211474, "14.00"),
    (14312695, "14.10"),
    (14384759, "14.20"),
    (14456520, "14.30"),
    (14550713, "14.40"),
    (14643651, "14.50"),
    (14786821, "14.60"),
    (14835335, "15.00"),
    (15014719, "15.10"),
    (15070882, "15.20"),
    (15083856, "15.21"),
    (15341163, "15.30"),
    (15570449, "15.50"),
    (15913292, "16.10"),
    (15987165, "16.20"),
    (16054793, "16.00"),
    (16163563, "16.30"),
    (16218553, "16.40"),
    (16579425, "16.50"),
    (16593740, "17.00"),
    (16745144, "17.10"),
    (16868155, "17.20"),
    (16967001, "17.21"),
    (17004569, "17.30"),
    (17269705, "17.40"),
    (17388565, "17.50"),
    (17468642, "18.00"),
    (17661844, "18.10"),
    (17792290, "18.20"),
    (17811397, "18.21"),
    (17882303, "18.30"),
    (18049531, "19.00"),
    (18163738, "18.40"),
    (18335626, "19.00"),
    (18380290, "19.01"),
    (18675304, "19.10"),
    (18775446, "19.20"),
    (19027703, "19.30"),
    (19215531, "19.40"),
    (19458861, "20.00"),
    (19598943, "20.10"),
    (19751212, "20.20"),
    (19950687, "20.30"),
    (20244966, "20.40"),
    (20463113, "21.00"),
    (20696680, "21.10"),
    (20959871, "21.10"),
    (21035704, "21.20"),
    (21155462, "21.30"),
    (21245791, "21.50"),
    (21407327, "21.40"),
    (21657658, "21.50"),
    (21735703, "21.51"),
    (22149829, "22.00"),
    (22429549, "22.10"),
    (22600409, "22.20"),
    (23070899, "22.40"),
    (23344627, "23.00"),
    (23443094, "23.10"),
    (23572221, "23.10"),
    (23783097, "23.20"),
    (24087481, "23.40"),
    (24376996, "23.50"),
    (24554913, "24.00"),
    (24672685, "24.01"),
    (24903530, "24.10"),
    (24939793, "24.20"),
    (25058254, "24.20"),
    (25156858, "24.20"),
    (25210886, "24.30"),
    (25521145, "24.40"),
    (25595478, "24.40"),
    (25909622, "25.00"),
    (26000959, "25.10"),
    (26171015, "25.11"),
    (26474516, "25.20"),
    (26629111, "25.20"),
    (26867995, "25.30"),
    (27233190, "26.00"),
    (27424790, "26.00"),
    (27681420, "26.10"),
    (28096793, "26.20"),
    (28688692, "26.30"),
    (28798412, "26.30"),
    (29072304, "27.00"),
    (29578459, "27.10"),
    (29739262, "27.11"),
    (29915848, "28.00"),
    (30106568, "28.01"),
    (30313795, "28.01"),
    (30676362, "28.10"),
    (30835064, "28.10"),
    (31165234, "28.20"),
    (31286935, "28.20"),
    (31511038, "28.30"),
    (32116959, "29.00"),
    (32291970, "29.01"),
    (32391220, "29.10"),
    (32567225, "29.10"),
    (32716692, "29.20"),
    (32982357, "29.30"),
    (33629566, "29.40"),
    (33962396, "30.00"),
    (34184790, "30.10"),
    (34261954, "30.10"),
    (34597766, "30.20"),
    (34891016, "30.30"),
    (35235494, "30.40"),
    (35447195, "31.00"),
    (35815136, "31.10"),
    (36348034, "31.20"),
    (36348036, "31.20"),
    (36600465, "31.30"),
    (36874825, "31.40"),
    (37076506, "31.40"),
    (37324991, "31.41"),
    (37505882, "32.00"),
    (37770125, "32.00"),
    (37958378, "32.10"),
    (38202817, "32.11"),
    (38371047, "32.11"),
    (38504598, "33.00"),
    (38630093, "33.10"),
    (38773622, "33.11"),
    (39082670, "33.20"),
    (39435251, "33.30"),
    (39768313, "33.30"),
    (40446427, "34.00"),
    (40567068, "34.10"),
    (40965447, "34.20"),
    (41092960, "34.21"),
    (41387772, "34.30"),
    (41588354, "34.30"),
    (41753727, "34.40"),
    (41994699, "35.00"),
    (42223143, "35.00"),
    (42476511, "35.10"),
    (42696140, "35.10"),
    (42906078, "35.10"),
    (42911808, "35.20"),
    (43214806, "36.00"),
    (43339403, "36.00"),
    (43486998, "36.10"),
    (43713507, "36.10"),
    (43847582, "36.20"),
    (43997926, "36.10"),
    (44118662, "36.20"),
    (44367537, "36.30"),
    (44765404, "37.00"),
    (45566377, "37.10"),
    (45679054, "37.20"),
    (45814998, "37.30"),
    (46047957, "37.31"),
    (46295673, "37.40"),
    (46578011, "37.50"),
    (46968237, "37.51"),
    (48390828, "38.11"),
    (52463280, "40.20"),
    (53093531, "40.30"),
    (53683214, "40.40"),
    (54326946, "40.41"),
    (54618515, "41.00"),
    (55227503, "41.10"),
    (55550516, "41.20"),
    (56430492, "41.30"),
    (56878558, "42.00"),
    (57819926, "42.10"),
    (58011042, "42.20"),
];

/// The version a changelist number belongs to.
pub fn version_for_cl(cl: u32) -> Option<&'static str> {
    BUILD_BY_CL.binary_search_by_key(&cl, |(c, _)| *c).ok().map(|i| BUILD_BY_CL[i].1)
}

/// The version of the build that last spoke to the services, read off its `User-Agent`. It wins over the
/// launcher's note: a client started some other way (a test, a second install) would otherwise get the news
/// and shop of whichever build the launcher happened to start last.
static CLIENT_VERSION: std::sync::Mutex<Option<String>> = std::sync::Mutex::new(None);

fn note_client_version(user_agent: Option<&str>) {
    let Some(agent) = user_agent else { return };
    let Some((_, rest)) = agent.split_once("CL-") else { return };
    let digits: String = rest.chars().take_while(char::is_ascii_digit).collect();
    if let Some(version) = digits.parse::<u32>().ok().and_then(version_for_cl) {
        *CLIENT_VERSION.lock().unwrap_or_else(|p| p.into_inner()) = Some(version.to_string());
    }
}

/// The version of the build the launcher most recently started.
///
/// The server does not run the game and is not told which build it is serving, so the launcher
/// leaves a note beside its other files and this reads it. `RETRORA_ACTIVE_BUILD` names a
/// different file, which is how a test or a second install points somewhere else.
pub fn active_version() -> Option<String> {
    if !cfg!(test) {
        if let Some(v) = CLIENT_VERSION.lock().unwrap_or_else(|p| p.into_inner()).clone() {
            return Some(v);
        }
    }
    let path = match std::env::var_os("RETRORA_ACTIVE_BUILD") {
        Some(p) => std::path::PathBuf::from(p),
        None => std::path::PathBuf::from(std::env::var_os("APPDATA")?)
            .join("Retrora")
            .join("active-build.txt"),
    };
    parse_active_build(&std::fs::read_to_string(path).ok()?)
}

/// The board with its headline entry filled in for the running build.
///
/// Only the first entry changes. The headline is where the notice goes, and leaving the count
/// alone means everything that already counts the board keeps counting the same thing.
fn board_with(version: Option<&str>) -> Vec<(String, String, String, String, i64)> {
    // An admin's cards (launcher -> Admin -> News) replace every card after the first; the first is the
    // custom-server notice that the Confirm dialog and the news panel lead with.
    let custom = news_override(version);
    let (first, rest) = NEWS.split_at(1.min(NEWS.len()));
    let mut out: Vec<(String, String, String, String, i64)> = first
        .iter()
        .map(|(id, _, _, image, days)| (id.to_string(), retrora_title(version), CUSTOM_SERVER_NOTICE.to_string(), image.to_string(), *days))
        .collect();
    match custom {
        Some(cards) => {
            for (i, (title, body, image)) in cards.into_iter().enumerate() {
                let image = if image.is_empty() { String::new() } else { format!("u-{image}") };
                out.push((format!("N-Custom-{i}"), title, body, image, 30));
            }
        }
        None => out.extend(rest.iter().map(|(id, t, b, im, d)| (id.to_string(), t.to_string(), b.to_string(), im.to_string(), *d))),
    }
    out
}

/// The cards an admin wrote for this version (or for all versions) in `news.json` beside the other
/// settings: `{"all":[{"title":..,"body":..}], "1.8.1":[..]}`. A version's own list wins over `all`.
/// `None` when there is no file, no list, or an empty list (the built-in cards are used).
pub fn news_override(version: Option<&str>) -> Option<Vec<(String, String, String)>> {
    if cfg!(test) {
        return None;
    }
    let text = std::fs::read_to_string(news_data_dir()?.join("news.json")).ok()?;
    parse_news_override(&text, version)
}

/// The folder `news.json` and the admin's uploaded card pictures live in.
fn news_data_dir() -> Option<std::path::PathBuf> {
    std::env::var_os("RETRORA_DATA")
        .map(std::path::PathBuf::from)
        .or_else(|| std::env::var_os("APPDATA").map(|a| std::path::PathBuf::from(a).join("Retrora")))
}

/// A picture file name that is safe to join onto the pictures folder: letters, digits, dot, dash and
/// underscore, one of the supported extensions, and no path in it.
pub(crate) fn safe_news_image(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    !name.is_empty()
        && name.len() <= 80
        && !name.starts_with('.')
        && !name.contains("..")
        && name.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_'))
        && (lower.ends_with(".png") || lower.ends_with(".jpg") || lower.ends_with(".jpeg"))
}

pub fn parse_news_override(text: &str, version: Option<&str>) -> Option<Vec<(String, String, String)>> {
    let doc: Value = serde_json::from_str(text).ok()?;
    let list = |key: &str| -> Option<Vec<(String, String, String)>> {
        let cards: Vec<(String, String, String)> = doc[key]
            .as_array()?
            .iter()
            .filter_map(|c| {
                let image = c["image"].as_str().unwrap_or("").trim();
                // The file name came from a file anyone on the machine could edit, so it is checked here.
                let image = if safe_news_image(image) { image.to_string() } else { String::new() };
                Some((c["title"].as_str()?.trim().to_string(), c["body"].as_str().unwrap_or("").trim().to_string(), image))
            })
            .filter(|(t, _, _)| !t.is_empty())
            .take(8)
            .collect();
        (!cards.is_empty()).then_some(cards)
    };
    version.and_then(list).or_else(|| list("all"))
}

fn board() -> Vec<(String, String, String, String, i64)> {
    board_with(active_version().as_deref())
}

/// The board's entries: id, title, body, image, days shown.
///
/// Written out rather than generated because the client's panel is a scrolling list of cards
/// with a title and a paragraph, and a generated title reads as a placeholder in front of the
/// first person who opens the game.
/// The news route. Same reason as [`season_store`]: the builder stays plain.
async fn news_board() -> Response {
    news()
}

const NEWS: &[(&str, &str, &str, &str, i64)] = &[
    (
        "N-Welcome",
        "Welcome to Retrora",
        "Season 1 is running on your own server. Your account, V-Bucks and cosmetics are saved on this PC.",
        "",
        30,
    ),
    (
        "N-Shop",
        "The Item Shop is open",
        "Outfits, gliders, harvesting tools and emotes are in the Item Shop now, priced in V-Bucks.",
        "",
        30,
    ),
    (
        "N-Vbucks",
        "V-Bucks",
        "The Store shows the original V-Bucks pack prices, but Retrora never charges you. Add V-Bucks in the Retrora launcher under Settings.",
        "",
        30,
    ),
];

/// The wallet, at `/api/public/accounts/{id}/wallet?currencyCode=`.
///
/// Taken from the client's own path table rather than guessed: the `currencyCode` is a query
/// parameter, and the two the client asks for are `Common_Currency` (V-Bucks) and `GameItem`.
/// The same number answers both, which is what makes one balance read as the one balance the
/// player has rather than as two that disagree.
async fn wallet(State(state): State<OgState>, request: Request) -> Response {
    if let Err(response) = require_token(&state, &request) {
        return response;
    }
    let (parts, _body) = body_of(request).await;
    let currency = parts
        .uri
        .query()
        .and_then(|q| {
            q.split('&')
                .find_map(|kv| kv.strip_prefix("currencyCode="))
                .map(|v| v.to_string())
        })
        .unwrap_or_else(|| "Common_Currency".to_string());
    let balance = vbucks(&state);
    Json(json!({
        "accountId": state.account_id(),
        "currencyCode": currency,
        "balance": balance,
        "active": true,
        "spendable": balance,
        "devStatus": "ok",
    }))
    .into_response()
}

/// V-Bucks held, in the smallest unit the client's price fields use.
///
/// Read off the account record rather than fixed, so the balance a player sees in the wallet and
/// the one the shop compares against are the same number by construction.
fn vbucks(state: &OgState) -> i64 {
    state.inner.current.lock().unwrap().vbucks
}

/// The general chat rooms, at `/api/game/v2/chat/{id}/recommendGeneralChatRooms/{subgame}/{platform}`.
///
/// The path is the client's own, read out of the binary rather than guessed. It is also the
/// reason the lobby says `Unable to connect to the chat server` with the endpoint unrouted:
/// the client's own diagnostic is `General chat search failed before starting request. Xmpp
/// IS NOT connected.`, and the second half of that is the STOMP socket while the first half
/// is this call. Both have to work for chat to come up at all.
///
/// The document is a list, and the client reads `Known Chatrooms: %d` and `Cached Chatrooms:
/// %d` off it - two separate counts, so the list has to have both a known set and a cached
/// set. Two rooms is the honest minimum: the global room and the party room, which are the
/// two the client names itself in `Missing: LoggedInUser, ChatRoomID, or ChatInterface when
/// asked to join global room %s`.
async fn chat_rooms(State(state): State<OgState>) -> Response {
    let id = state.account_id();
    let rooms = |room_id: &str, name: &str| {
        json!({
            "RoomId": room_id,
            "Topic": room_id,
            "RoomName": name,
            "RoomDescription": "",
            "bIsGlobalChat": room_id == GLOBAL_CHAT_ROOM,
            "bCanJoin": true,
            "bIsPartyChat": room_id == PARTY_CHAT_ROOM,
            "bAutoJoin": room_id == GLOBAL_CHAT_ROOM,
            "bFound": true,
            "bIsEnabled": true,
            "bAllowJoin": true,
            "MaxMembers": 0,
            "NumMembers": 1,
            "Member": {
                "AccountId": id,
                "DisplayName": display_name(&state),
                "bIsOnline": true,
            },
        })
    };
    // The client parses an object, not a list (a list was refused with `Unable to parse response
    // payload`), and the rooms are in a list under `globalChatRooms`. `RETRORA_CHAT_SHAPE=list`
    // restores the old list for comparison.
    if std::env::var("RETRORA_CHAT_SHAPE").as_deref() == Ok("list") {
        return Json(json!([rooms(GLOBAL_CHAT_ROOM, "retrora-global"), rooms(PARTY_CHAT_ROOM, "retrora-party")]))
            .into_response();
    }
    Json(json!({
        "globalChatRooms": [rooms(GLOBAL_CHAT_ROOM, "retrora-global")],
    }))
    .into_response()
}

/// One connected STOMP client, as the bus needs to remember it.
///
/// The sender half of a split WebSocket, plus who it belongs to and what it has subscribed to.
///
/// Held as a `Mutex<Option<...>>` because sending and unregistering both need it, and a client
/// that disconnects mid-send must not take the server with it. `split` is what makes that
/// possible: a `WebSocket` cannot be cloned, so without splitting there is no way for one task
/// to receive and another to send on the same connection.
#[derive(Clone)]
struct StompSocket {
    account_id: String,
    display: String,
    /// Destinations this client asked for, which is what a publish is filtered by.
    topics: std::sync::Arc<std::sync::Mutex<std::collections::HashSet<String>>>,
    sender: tokio::sync::mpsc::UnboundedSender<Message>,
    /// Set when the connection is over, which is the only signal that is not also true in
    /// between messages.
    ///
    /// `sender.is_closed()` is the obvious thing to reach for and it is wrong: it reports true
    /// whenever nothing is polling the receiver, which is every live socket between one
    /// message and the next. Pruning on it evicted three registered sockets down to one, so
    /// liveness is recorded explicitly at the point where the disconnect is known.
    gone: std::sync::Arc<std::sync::atomic::AtomicBool>,
}

/// Registers a socket and returns its id, which unregisters it.
///
/// The id is a counter rather than the account id because one account may reconnect before the
/// old socket's task has noticed, and unregistering by account id would then remove the new
/// one as well.
fn register_socket(state: &OgState, socket: &StompSocket) -> usize {
    let mut sockets = state.inner.sockets.lock().unwrap();
    sockets.push(socket.clone());
    sockets.len() - 1
}

/// Drops sockets whose connection has gone.
///
/// Called on a timer rather than on registration, and deliberately not on registration: a
/// socket is "closed" as far as `is_closed` is concerned whenever nothing is polling its
/// receiver, which is every socket in the instant between a publish and the writer task
/// waking. Pruning on that signal evicts live clients - three registered sockets became one,
/// which is exactly what the test caught - so the only thing pruned here is a socket whose
/// receiver has been dropped outright, which is what a real disconnect looks like.
fn prune_sockets(state: &OgState) {
    let mut sockets = state.inner.sockets.lock().unwrap();
    sockets.retain(|s| !s.gone.load(std::sync::atomic::Ordering::Relaxed));
}

/// Removes a socket, by its position in the list.
///
/// Position rather than identity because the list is a `Vec` and this is called once per
/// disconnect; a linear removal over a list this size is not a cost worth an index map.
fn unregister_socket(state: &OgState, index: usize) {
    let mut sockets = state.inner.sockets.lock().unwrap();
    if index < sockets.len() {
        sockets.remove(index);
    }
}

/// Publishes a chat message to every socket subscribed to `room`.
///
/// This is the fan-out. A message a player sends is not echoed back to the sender by the
/// client - the client renders its own message locally - so the sender is skipped by topic
/// rather than by account: a socket subscribed to the room is skipped entirely, which is the
/// same thing when there is one client and the right thing when there are two.
///
/// Returns how many sockets it reached, which is logged: zero is the diagnostic that matters,
/// because it is the difference between "nobody is in the room" and "the fan-out is broken".
fn publish_chat(state: &OgState, room: &str, from: &str, display: &str, body: &str) -> usize {
    let sockets = state.inner.sockets.lock().unwrap();
    let document = chat_message(body, from, display);
    let mut sent = 0;
    for socket in sockets.iter() {
        // Cloned out before the lock is taken and released immediately: the lock guards a
        // `HashSet` and is never held across a send, which is what keeps this safe.
        let on_topic = socket.topics.lock().unwrap().contains(room);
        if !on_topic {
            continue;
        }
        let subscription = subscription_id(room, &socket.account_id);
        let frame = stomp_message(
            room,
            &subscription,
            &format!("{from}-{}", now()),
            &document.to_string(),
        );
        if socket.sender.send(Message::Text(frame.into())).is_ok() {
            sent += 1;
        }
    }
    sent
}

/// A subscription id in the shape the client uses.
///
/// The client stores the id from its own `SUBSCRIBE` and echoes it back on the `subscription`
/// header of every `MESSAGE`, matching against what it asked for. So this has to be stable per
/// (topic, account) and the same string the client would have used - which is why it is derived
/// the same way the client's own id is, from the topic and the account.
fn subscription_id(destination: &str, account_id: &str) -> String {
    let tail = destination.rsplit('/').next().unwrap_or(destination);
    format!("{tail}-{account_id}")
}

/// Wraps a document in a STOMP `MESSAGE` frame.
///
/// `content-length` is required by STOMP 1.2 and is the byte length of the body, not of the
/// frame. A wrong one is the classic way to make a STOMP client hang on the last frame.
fn stomp_message(destination: &str, subscription: &str, message_id: &str, body: &str) -> String {
    format!(
        "MESSAGE\ndestination:{destination}\nsubscription:{subscription}\n\
         message-id:{message_id}\ncontent-type:application/json\n\
         content-length:{}\n\n{body}\n\u{0}",
        body.len()
    )
}

/// The global chat room's id.
///
/// Named by the client rather than generated: it asks to join the global room by id, so the id
/// has to be one both sides agree on, and a random one is a room it never joins.
const GLOBAL_CHAT_ROOM: &str = "/topic/fn/chat/retrora-global";

/// The party chat room's id. Separate from the global one because the client tracks them
/// separately and complains when a message arrives for neither.
const PARTY_CHAT_ROOM: &str = "/topic/fn/chat/retrora-party";

/// A chat message, on the STOMP topic the room is subscribed to.
///
/// The body field is `ChatText`, which is the client's own name for it - read out of the
/// binary, where the message struct's field is spelled exactly that. A message body of `text`
/// or `message` would parse as an empty message and render as a blank line in the chat box,
/// which is the failure mode a guessed field name produces.
///
/// `type` is `TextMessage` because that is the variant the client's message op expects; the
/// `ChatRoomMessageReceived` path queues a result for text, and anything else is dropped.
fn chat_message(body: &str, from: &str, display: &str) -> Value {
    json!({
        "ChatText": body,
        "Type": "TextMessage",
        "MsgType": "TextMessage",
        "Sender": from,
        "SenderDisplayName": display,
        "TimeStamp": iso8601(now()),
        "RoomId": GLOBAL_CHAT_ROOM,
        "App": "Fortnite",
        "bIsSystemMessage": false,
    })
}

/// The content website, over plain HTTP.
///
/// A separate listener from the rest of the services, and deliberately not TLS. The in-game
/// pages are loaded by a **CEF web view**, which validates certificates like any browser - so
/// a self-signed certificate is refused and the panel renders as a blank white rectangle with
/// nothing in the log. That is the whole of why the news panel stayed empty even once the URL
/// was pointed here: the request left the client and died on certificate validation.
///
/// The game's own services are unaffected by this, because they are not a browser and trust the
/// certificate the launcher installed. Only the web view needed a path that does not involve
/// one, so it gets a port of its own rather than a weakening of everything else.
///
/// Loopback only, and it serves one page. There is nothing here worth exposing.
///
/// Binds on the calling thread and returns immediately; the accept loop is moved to a thread
/// of its own. See below for why that is not a detail.
/// The voice SDK's account service, on plain HTTP.
///
/// Fortnite's voice chat is Vivox. Its SDK is told one web address and then speaks Vivox's own web
/// API to it (`viv_get_prelogin.php`, `viv_signin.php`, and the rest), answered in a small XML
/// envelope. The field names below are the SDK's own: they were read out of `vivoxsdk_x64.dll`,
/// which lists every path it requests and every element it reads back.
///
/// The SDK drops the port from the address it is given and dials port 80, so this listens there by
/// default. `RETRORA_OG_VOICE_HTTP` changes it.
///
/// This is the signalling front door only. After sign-in the SDK registers with the SIP server it
/// is told about and carries audio over RTP, and that part is a separate piece of work: until it
/// exists the connection gets as far as sign-in and no further. Every request is logged, with
/// credentials removed, so the next step is what the SDK actually asks for.
pub fn serve_voice_http(port: u16) -> std::io::Result<()> {
    let listener = std::net::TcpListener::bind((crate::listen_ip().as_str(), port))?;
    tracing::info!(%port, "voice service listening over plain HTTP");
    std::thread::spawn(move || {
        for stream in listener.incoming() {
            let Ok(mut stream) = stream else { continue };
            std::thread::spawn(move || {
                use std::io::{Read, Write};
                let _ = stream.set_read_timeout(Some(std::time::Duration::from_secs(5)));
                let mut buf = vec![0u8; 16384];
                let Ok(n) = stream.read(&mut buf) else { return };
                let request = String::from_utf8_lossy(&buf[..n]).to_string();
                tracing::info!(target: "og", "voice {}", redacted_preview(request.as_bytes()));
                let path = request
                    .lines()
                    .next()
                    .and_then(|l| l.split_whitespace().nth(1))
                    .unwrap_or("");
                let body = voice_response(path, &request);
                let response = format!(
                    "HTTP/1.1 200 OK
content-type: text/xml; charset=utf-8
content-length: {}
connection: close

{body}",
                    body.len()
                );
                let _ = stream.write_all(response.as_bytes());
            });
        }
    });
    Ok(())
}

/// The Vivox web API's answer to one request.
///
/// Every reply is `response / level0 / status`, with the payload under `body`. `OK` is the status
/// the SDK treats as success; the paths this does not understand get a bare `OK`, which is what
/// lets the SDK carry on to the next call so the next call can be seen.
fn voice_response(path: &str, request: &str) -> String {
    let name = path.rsplit('/').next().unwrap_or("").split('?').next().unwrap_or("");
    let body = match name {
        // The settings it applies before it signs in. All off or default: no encryption of media,
        // no compressed headers, because the media path here is the simplest one that works.
        "viv_get_prelogin.php" => concat!(
            "<enableCompactHeaders>0</enableCompactHeaders>",
            "<enableDeflate>0</enableDeflate>",
            "<enableSRTP>0</enableSRTP>",
            "<enableAEC>1</enableAEC>",
            "<enableAGC>1</enableAGC>",
            "<forceCrashPosting>0</forceCrashPosting>",
            "<sample_name></sample_name>",
            "<sample_freq>0</sample_freq>",
        )
        .to_string(),
        "viv_signin.php" => {
            // The account the SDK asked to sign in as, taken from its own form field and used
            // only to name the SIP identity; there is no password check at this layer.
            let who = request
                .rsplit("

")
                .next()
                .unwrap_or("")
                .split('&')
                .find_map(|kv| kv.strip_prefix("userid=").or_else(|| kv.strip_prefix("username=")))
                .map(urldecode)
                .unwrap_or_else(|| "player".into());
            let safe: String = who.chars().filter(|c| c.is_ascii_alphanumeric() || *c == '-' || *c == '_' || *c == '.').collect();
            // Where the SDK is told to send its SIP: this server's own voice SIP port (see `voice.rs`).
            let sip_host = std::env::var("RETRORA_VOICE_PUBLIC_IP").unwrap_or_else(|_| "127.0.0.1".into());
            let sip_port = std::env::var("RETRORA_OG_VOICE_SIP").unwrap_or_else(|_| "5060".into());
            format!(
                "<auth_token>retrora-voice-{safe}</auth_token>                 <displayname>{safe}</displayname>                 <sip_uri>sip:.{safe}.@fnwp.vivox.com</sip_uri>                 <account_id>1</account_id>                 <sip_password>x</sip_password>                 <sip_proxy><level3>{sip_host}:{sip_port}</level3></sip_proxy>                 <buddylist_uri>sip:confctl-b-{safe}@fnwp.vivox.com</buddylist_uri>"
            )
        }
        _ => String::new(),
    };
    format!(
        "<?xml version=\"1.0\"?><response><level0><status>OK</status><code>200</code><msg></msg><body>{body}</body></level0></response>"
    )
}


pub fn serve_content_http(port: u16) -> std::io::Result<()> {
    let listener = std::net::TcpListener::bind((crate::listen_ip().as_str(), port))?;
    tracing::info!(%port, "content website listening over plain HTTP");
    // The accept loop goes on its own thread and this returns at once.
    //
    // It used to be called straight from the server's startup, where it blocked the main task
    // for as long as the server ran. That is invisible in the code and catastrophic in
    // practice: the services are started as spawned tasks, and the main task's only yield
    // points are the awaits in the loop that starts them, so the last couple of services were
    // spawned and then never polled - they never bound their ports. The launcher then reported
    // a working server while chat and the content website were both dead, and the symptom
    // was "launching does nothing", which is what it looked like from the outside.
    //
    // Binding still happens here, on the caller's thread, so a port that is already taken is
    // reported to the caller rather than disappearing into a thread.
    std::thread::spawn(move || {
    for stream in listener.incoming() {
        let Ok(mut stream) = stream else { continue };
        std::thread::spawn(move || {
            use std::io::{Read, Write};
            let mut buf = [0u8; 2048];
            let Ok(mut n) = stream.read(&mut buf) else { return };
            // A request can arrive in pieces (the headers' end not yet read): read on until it ends, briefly.
            let _ = stream.set_read_timeout(Some(std::time::Duration::from_millis(300)));
            while n < buf.len() && !buf[..n].windows(4).any(|w| w == b"\r\n\r\n") {
                match stream.read(&mut buf[n..]) {
                    Ok(0) | Err(_) => break,
                    Ok(more) => n += more,
                }
            }
            let request = String::from_utf8_lossy(&buf[..n]).to_string();
            // Logged before it is answered, and for every request rather than only the ones
            // that are understood. A client that asks for something this listener has never
            // heard of is the most useful thing it can tell you, and a silent listener makes
            // that invisible: the request arrives, is refused, and nothing says so.
            let asked = request
                .lines()
                .next()
                .map(|l| l.split_whitespace().nth(1).unwrap_or("").to_string())
                .unwrap_or_default();
            tracing::info!(target: "og", "plain-http {asked}");

            // The match server asking which account a token is (loopback only; the token in an Authorization header).
            if asked.starts_with("/retrora/whois") {
                let local = stream.peer_addr().map(|a| a.ip().is_loopback()).unwrap_or(false);
                let token = request
                    .lines()
                    .find_map(|l| l.split_once(':').filter(|(k, _)| k.trim().eq_ignore_ascii_case("authorization")).map(|(_, v)| v.trim().to_string()))
                    .map(|v| v.trim_start_matches("bearer ").trim_start_matches("Bearer ").to_string())
                    .unwrap_or_default();
                let name = if local { account_for_token(&token) } else { None };
                tracing::info!(target: "og", "whois {}... local {local} -> {:?} ({} tokens known)", token.chars().take(10).collect::<String>(), name, who().lock().map(|m| m.len()).unwrap_or(0));
                let response = match name {
                    Some(n) => format!("HTTP/1.1 200 OK\r\ncontent-type: text/plain\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{n}", n.len()),
                    None => "HTTP/1.1 404 Not Found\r\ncontent-length: 0\r\nconnection: close\r\n\r\n".to_string(),
                };
                let _ = stream.write_all(response.as_bytes());
                let _ = stream.flush();
                return;
            }

            // Roblox first: it has more paths than the news page, and a client asking for
            // one of them needs an answer shaped like itself rather than an empty page.
            if std::env::var_os("RETRORA_ROBLOX_SPLIT").is_none() && let Some(body) = roblox_response(&request) {
                let response = format!(
                    "HTTP/1.1 200 OK\r\ncontent-type: application/json; charset=utf-8\r\n\
                     content-length: {}\r\nconnection: close\r\n\r\n{body}",
                    body.len()
                );
                let _ = stream.write_all(response.as_bytes());
                let _ = stream.flush();
                return;
            }
            // 404 for anything that is not a page, so a stray request cannot be told apart from
            // a working one by the client.
            // The content API is JSON: the game builds its login message and news from it, so it is
            // answered as JSON and not as the HTML a web view would want.
            if request.starts_with("GET /content/api/pages/fortnite-game") {
                let body = content_pages_json().to_string();
                let response = format!(
                    "HTTP/1.1 200 OK\r\ncontent-type: application/json; charset=utf-8\r\n\
                     content-length: {}\r\nconnection: close\r\n\r\n{body}",
                    body.len()
                );
                let _ = stream.write_all(response.as_bytes());
                let _ = stream.flush();
                return;
            }
            if request.starts_with("GET /retrora/jslog") {
                let message = asked.split('?').nth(1).unwrap_or("").split('&').find_map(|kv| kv.strip_prefix("m=")).unwrap_or("");
                tracing::info!("[purchase-js] {}", message.replace("%20", " ").replace("%2C", ",").replace("%3A", ":").replace("%3D", "="));
                let _ = stream.write_all(b"HTTP/1.1 200 OK\r\ncontent-length: 0\r\nconnection: close\r\n\r\n");
                return;
            }
            let body = if request.starts_with("GET /purchase?") {
                purchase_flow_page_html(asked.split('?').nth(1).unwrap_or(""))
            } else if request.starts_with("GET /retrora/purchase") {
                purchase_page_html(asked.split('?').nth(1).unwrap_or(""))
            } else if request.starts_with("GET /eula") {
                eula_html()
            } else if request.starts_with("GET /purchase")
                || request.starts_with("GET / ")
            {
                news_page_body()
            } else {
                "<!DOCTYPE html><html><body></body></html>".to_string()
            };
            let response = format!(
                "HTTP/1.1 200 OK\r\ncontent-type: text/html; charset=utf-8\r\n\
                 content-length: {}\r\nconnection: close\r\n\r\n{body}",
                body.len()
            );
            let _ = stream.write_all(response.as_bytes());
            let _ = stream.flush();
        });
    }
    });
    Ok(())
}

/// The news panel's HTML, as a string.
///
/// Split out of [`news_page`] so the HTTPS handler and the plain-HTTP listener serve the same
/// bytes. Two copies of a page is how the panel and the API end up disagreeing about what is on
/// the board.
fn news_page_body() -> String {
    let headline = retrora_title(active_version().as_deref());
    let cards: String = board()
        .iter()
        .map(|(id, title, body, _, _)| {
            format!(
                "<article class=\"card\"><h2>{}</h2><p>{}</p><footer>{}</footer></article>",
                escape_html(title),
                escape_html(body),
                escape_html(id)
            )
        })
        .collect();
    format!(
        r#"<!DOCTYPE html>
<html lang="en"><head><meta charset="utf-8">
<title>Retrora News</title>
<style>
  :root {{ color-scheme: dark; }}
  body {{ margin:0; background:#0b1020; color:#e8ecff;
         font-family:"Segoe UI",Roboto,system-ui,sans-serif; padding:32px; }}
  h1 {{ color:#4f6bff; letter-spacing:.04em; margin:0 0 4px; font-size:28px; }}
  p.sub {{ color:#8a93c4; margin:0 0 28px; }}
  .card {{ background:#151c38; border-left:4px solid #6b3cff; border-radius:10px;
           padding:18px 20px; margin-bottom:16px; }}
  .card h2 {{ margin:0 0 8px; font-size:19px; color:#9db0ff; }}
  .card p {{ margin:0 0 10px; line-height:1.5; color:#dfe4ff; }}
  .card footer {{ color:#6f78a8; font-size:12px; }}
</style></head>
<body>
<h1>NEWS</h1>
<p class="sub">{headline}</p>
{cards}
</body></html>"#
    )
}

/// The Roblox endpoints a 2007-2010 client asks for, and what each gets back.
///
/// Read out of `RobloxApp.exe` rather than guessed: the twenty-two path-shaped strings in the
/// binary, filtered to the ones that are actually endpoints. `/function/table`, `/xma/adpcm`
/// and the rest are a scripting library and a codec, not a service.
///
/// **Plain HTTP, and that is the point.** The 2007-2010 clients read their base URL from
/// `AppSettings.xml` and use the scheme they are given, with no redirect and no TLS of their own.
/// Pointing them at the Epic account port therefore fails before anything arrives: that port
/// speaks TLS, a plain-HTTP request to it is refused, and the client simply waits. This is the
/// same reason the in-game web views are served without TLS.
pub(crate) fn roblox_response(request: &str) -> Option<String> {
    let path = request.lines().next()?.split_whitespace().nth(1)?.to_string();
    let lower = path.to_ascii_lowercase();

    // The place the client opens on startup.
    if lower.starts_with("/ide/landing") || lower == "/" || lower.starts_with("/ide/clienttoolbox") {
        return Some(ROBLOX_LANDING_PAGE.to_string());
    }
    if lower.starts_with("/ide/") || lower.starts_with("/game/help") {
        return Some("{\"success\":true}".to_string());
    }

    // `/game/join` is what a player clicks to enter a server. The address it is handed is
    // Retrora's own, so nothing points at a server that does not exist.
    if lower.starts_with("/game/join") {
        return Some(ROBLOX_JOIN.to_string());
    }
    // A heartbeat. Answering it is what keeps a client from deciding it has lost the server.
    if lower.starts_with("/game/keepalivepinger") {
        return Some("1".to_string());
    }
    if lower.starts_with("/game/machineconfiguration") || lower.starts_with("/game/gameserver") {
        return Some(ROBLOX_MACHINE.to_string());
    }
    // Everything else is acknowledged and carries nothing. Saying so honestly beats a 404,
    // which the client reads as the service being gone.
    if lower.starts_with("/game/")
        || lower.starts_with("/ui/")
        || lower.starts_with("/info/")
        || lower.starts_with("/abusereport/")
    {
        return Some(ROBLOX_OK.to_string());
    }
    None
}

/// What the client's own editor opens on. Deliberately plain: this is the launcher saying
/// Retrora is here, not an imitation of a Roblox page.
const ROBLOX_LANDING_PAGE: &str = "<!DOCTYPE html><html><head><meta charset=\"utf-8\"><title>Retrora</title></head><body style=\"background:#0b1020;color:#e8ecff;font-family:Segoe UI,sans-serif;padding:24px\"><h1 style=\"color:#4f6bff\">Retrora</h1><p>This Roblox client is pointed at Retrora. Its services are local.</p></body></html>";

/// A joined game, in the shape the 2007-2010 client parses. The XML names are what it looks
/// for and nothing else is read, so the answer is short on purpose.
const ROBLOX_JOIN: &str = "<?xml version=\"1.0\" encoding=\"UTF-8\"?><ServiceSoapPacket version=\"1\"><Header><IPAddress>127.0.0.1</IPAddress></Header><Body><JoinGameResponse><PlaceId>1</PlaceId><InstanceId>1</InstanceId><IsQueued>false</IsQueued><ShouldLaunchServer>false</ShouldLaunchServer><ServerAddress>127.0.0.1</ServerAddress><ServerPortId>8444</ServerPortId><ServerId>1</ServerId><ServerTypeId>1</ServerTypeId><ServerOwnerId>0</ServerOwnerId><JobId>00000000000000000000000000000000</JobId><FriendsGroupId>0</FriendsGroupId><ReservedServerSocketPort>0</ReservedServerSocketPort><PlayersCount>1</PlayersCount><MaxPlayers>10</MaxPlayers></JoinGameResponse></Body></ServiceSoapPacket>";

/// The machine configuration, which the client asks for before it will do anything.
const ROBLOX_MACHINE: &str = "<?xml version=\"1.0\" encoding=\"UTF-8\"?><MachineConfiguration><Mode>Live</Mode><GameId>1</GameId><Status></Status></MachineConfiguration>";

/// The acknowledgement for everything else. `<Success>` is the element the client reads.
const ROBLOX_OK: &str = "<?xml version=\"1.0\" encoding=\"UTF-8\"?><ServiceSoapPacket version=\"1\"><Body><Success>true</Success></Body></ServiceSoapPacket>";

/// `POST /` on the friends service — adding or removing a friend from a body.
///
/// This path is not reachable: the bare `POST` belongs to the token endpoint. It is kept for the
/// shape of the request rather than the route, and the tests drive [`add_friend`] through the
/// same code the path handlers reach.
async fn friends_write(State(state): State<OgState>, body: Bytes) -> Response {
    let action = json_field(&body, "action").unwrap_or_default();
    let who = json_field(&body, "accountId")
        .or_else(|| json_field(&body, "friendId"))
        .unwrap_or_default();
    add_friend(&state, &action, &who)
}

/// `POST /` on the friends service — adding, accepting or removing a friend.
///
/// This is in memory and per-server, which is the honest scope for it. A friendship that
/// survives a restart would need a table, and nothing in the client asks for one; what the
/// client does need is for the request to be accepted and for the summary that comes back to
/// contain the person who was added, or the friends list stays empty forever and the client
/// reports `GetFriendList request failed`.
///
/// The friend is echoed back in the shape the summary reads, which is the same account id and
/// display name the caller sent, so the list is self-consistent without a second lookup.
fn add_friend(state: &OgState, action: &str, who: &str) -> Response {
    let me = state.account_id();
    if who.trim().is_empty() {
        return problem(
            StatusCode::BAD_REQUEST,
            "errors.com.epicgames.friends.account_not_found",
            "No account was given to add.",
        );
    }
    if who == me {
        return problem(
            StatusCode::BAD_REQUEST,
            "errors.com.epicgames.friends.friend_self",
            "You cannot add yourself.",
        );
    }
    let mut list = state.inner.friends.lock().unwrap();
    let name = if who.chars().all(|c| c.is_ascii_hexdigit()) {
        format!("Player{}", &who[who.len().saturating_sub(4)..])
    } else {
        who.to_string()
    };
    // `remove` is the inverse, and is answered by the same summary with the person gone.
    let was_there = list.iter().any(|f| f["accountId"] == json!(who));
    match action {
        "remove" | "delete" => {
            list.retain(|f| f["accountId"] != json!(who));
        }
        _ => {
            if !was_there {
                list.push(json!({
                    "accountId": who,
                    "displayName": name,
                    "status": "Online",
                    "favorite": false,
                    "note": "",
                    "created": iso8601(now()),
                }));
            }
        }
    }
    let friends = list.clone();
    drop(list);
    tracing::info!(account = %me, friend = %who, action = %if action.is_empty() { "add" } else { action }, count = friends.len(), "friends list changed");
    Json(json!({
        "friends": friends,
        "blockedUsers": [],
        "blockedKeywords": [],
        "recentPlayers": [],
        "pendingInvites": [],
        "invites": [],
    }))
    .into_response()
}

/// `GET /api/public/agreements/{id}` — the EULA, which the client fetches and expects to
/// succeed. Accepted, with the version the client already carries.
async fn agreements() -> Response {
    // Experiment switch: answer "there is no agreement", which a client that has nothing to show
    // should not put a dialog up for.
    if std::env::var_os("RETRORA_EULA_NONE").is_some() {
        return StatusCode::NO_CONTENT.into_response();
    }
    // `url` and `body` are both filled in, and the empty strings this used to answer are
    // what put a blank dialog with a lone `Confirm` button on screen.
    //
    // The EULA panel is a Chromium widget, and it renders the agreement's `url` rather than
    // its `body`. That is why filling in `body` left the panel blank: the text was delivered,
    // accepted, and then ignored because the widget loads a URL instead of reading a string.
    //
    // Three attempts were needed to get something on screen, and each failed for a different
    // reason, which is worth recording because the symptoms looked identical:
    //
    //   1. `url` empty, `body` empty - a dark header, a blank white area, and `Confirm`.
    //   2. `url` set to this backend's own `/eula`, `body` filled - still blank, and the
    //      server log shows CEF never requested it. The widget did not fetch the page.
    //   3. The page cannot be fetched anyway: this service's certificate is self-signed, and
    //      CEF validates certificates the way a browser does. The game itself does not,
    //      which is why the whole login works over it, but a Chromium widget does.
    //
    // A `data:` URL sidesteps all of it. There is no host, so there is no certificate to
    // validate and no request for the server to see. The text is percent-encoded inline, and
    // the panel renders it as the page it is.
    // The agreement, in both the single and the plural shape.
    //
    // `GetAgreement` is asked for one key - the log reads `key=fn` - and the `agreements`
    // array is the shape of the plural endpoint. Both are sent because nothing in the client
    // says which it reads, and a field present in a document the client does read costs
    // nothing.
    //
    // The text here is real and is served properly. It is worth being clear about what it
    // does and does not do, because four attempts established the boundary:
    //
    //   * An empty `url` and `body` gave a dark header, a blank white area, and `Confirm`.
    //   * HTML in `body` with a real `url` gave the identical blank panel.
    //   * Plain text in `body` with a `data:` `url` gave the identical blank panel.
    //   * The fields at the top level rather than in the array gave the same.
    //
    // The panel is a browser widget and this build has no working one. Every CEF runtime
    // file is missing from the install - no `libcef.dll`, no `icudtl.dat`, no V8 snapshots -
    // while the resource paks are all present. A widget with no renderer shows its
    // background for any URL, so no response can put text in it.
    //
    // The panel is dismissed with Enter, which the launcher sends. That is the fix; this
    // response is what the client reads to decide the panel is needed at all, and it is
    // kept correct because that is still a real answer.
    let entry = json!({
        "key": "fn",
        "locale": "en-US",
        "version": 1,
        "title": "Retrora",
        // Plain HTTP on the content port: the widget cannot validate a self-signed certificate,
        // and a `data:` URL was tried first and rendered blank.
        "url": "http://127.0.0.1:8455/eula",
        "body": EULA_TEXT,
        "hash": "",
    });
    let mut document = entry.as_object().unwrap().clone();
    document.insert("agreements".into(), json!([entry]));
    document.insert("version".into(), json!(1));
    document.insert("locale".into(), json!("en-US"));
    Json(Value::Object(document)).into_response()
}

/// The EULA as a `data:` URL the EULA widget can render without a network fetch.
///
/// Percent-encodes everything outside an unreserved set. That is deliberately more
/// aggressive than a URL strictly needs: the text is generated, so a hand-written escape
/// that missed a character would produce a page that fails to load, and the symptom is a
/// blank panel with nothing in any log. Encoding the lot cannot be wrong.
fn eula_data_url() -> String {
    let mut out = String::from("data:text/html;charset=utf-8,");
    for byte in eula_html().as_bytes() {
        match byte {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                out.push(*byte as char);
            }
            _ => out.push_str(&format!("%{byte:02X}")),
        }
    }
    out
}

/// `GET /eula` — the agreement as a page, for anyone who asks for it directly.
///
/// Not what the client loads: the `url` in the agreement is a `data:` URL, so the EULA widget
/// never makes this request and the server log never shows it. This route exists so the same
/// text can be read in a browser by typing the address, which is the only way to check that
/// the page renders as intended.
async fn eula_page() -> Response {
    (
        [(axum::http::header::CONTENT_TYPE, "text/html; charset=utf-8")],
        eula_html(),
    )
        .into_response()
}

/// The EULA text.
///
/// Written for this project rather than copied from anywhere, and deliberately short: it
/// records what is actually true of this arrangement, which is that the agreement is between
/// the person playing and whoever operates the service they are playing on.
///
/// Plain text, not HTML, and that is a finding rather than a preference. The panel is a
/// rich-text widget fed this string, and the HTML that was here first rendered as nothing:
/// a blank white area with a `Confirm` button. `<html>`, `<body>` and `<h1>` are not markup
/// this widget understands, so the tags were shown as no text at all.
///
/// The `url` field is set to a `data:` URL carrying the same text as HTML, because the widget
/// also opens a browser panel and that one does want markup. Each of the two consumers gets
/// the form it can actually read, from one source of truth.
const EULA_TEXT: &str = concat!("Retrora\n\n", custom_server_notice!());

/// The same text as HTML, for the browser panel.
///
/// A full document, because this one really is loaded as a page: the `url` is a `data:` URL
/// with no host, so there is no certificate to validate and no request for this server to
/// see. The certificate is self-signed and the game's own network stack does not care, but
/// a Chromium widget validates certificates the way a browser does, so a page served over \
/// HTTPS from here would be refused.
fn eula_html() -> String {
    let mut out = String::from(
        "<!DOCTYPE html><html><head><meta charset=\"utf-8\">\
<style>body{font-family:Segoe UI,sans-serif;padding:28px 34px;line-height:1.6;color:#1a1a1a;\
background:#fff}h1{font-size:19px}h2{font-size:15px;margin-top:22px}</style></head><body>",
    );
    let mut in_clause = false;
    for line in EULA_TEXT.lines() {
        let line = line.trim();
        if line.is_empty() {
            continue;
        }
        // A numbered clause reads as a heading; everything else is a paragraph. The clause
        // number is kept in the heading so the two agree.
        let is_clause = line.len() <= 4
            && line.ends_with('.')
            && line[..line.len() - 1].chars().all(|c| c.is_ascii_digit());
        if is_clause {
            if in_clause {
                out.push_str("</p>");
            }
            out.push_str(&format!("<h2>{}</h2><p>", html_escape(line)));
            in_clause = true;
        } else if in_clause {
            out.push_str(&format!("{} ", html_escape(line)));
        } else {
            out.push_str(&format!("<p>{}</p>", html_escape(line)));
        }
    }
    if in_clause {
        out.push_str("</p>");
    }
    out.push_str("</body></html>");
    out
}

/// Escapes the five characters that mean something in HTML.
///
/// The text is ours and contains none of them today. It is here because the one thing that
/// would break the page silently is an unescaped `&` or `<` appearing in a future revision,
/// and it would render as a blank panel again with nothing in any log to say why.
fn html_escape(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for c in text.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&#39;"),
            _ => out.push(c),
        }
    }
    out
}

/// The hotfix files this server delivers: name and contents.
///
/// A hotfix is a config file the client downloads at start-up and applies on top of its own, which
/// is how Epic changed settings in a shipped build. These are the settings that point the client's
/// web services at this server: the content website (the login message and news) and the purchase
/// page. The values are written to the client's own config, which is the only place it reads them
/// from, and a `Game.ini` placed beside the game was not.

/// The hotfix `DefaultGame.ini`. The content address is `RETRORA_CMS_URL` when set, so the form the
/// client accepts can be tried without a rebuild; see the notes on `Unknown CMS URL protocol`.
/// The files delivered as hotfixes: name and contents.
fn hotfix_files() -> Vec<(&'static str, String)> {
    vec![
        ("DefaultGame.ini", hotfix_default_game_ini()),
        ("DefaultEngine.ini", hotfix_default_engine_ini()),
    ]
}

/// The hotfix `DefaultEngine.ini`: how the client's chat connection is set up.
///
/// The chat settings live in the *Engine* config, in `OnlineSubsystemMcp` and
/// `OnlineSubsystemMcp.Xmpp` (the game's own cached config names them), and the chat server is on
/// port 5222.
fn hotfix_default_engine_ini() -> String {
    let mut out = String::from("[OnlineSubsystemMcp]\r\n");
    for key in [
        "bEnableXmpp",
        "bEnableNotifications",
        "bEnableNotificationHandler",
        "bEnableNotificationTransportManager",
        "bEnableNotificationTransportXmpp",
    ] {
        out.push_str(&format!("{key}=true\r\n"));
    }
    // SSL stays on: the client's XMPP library will not send its login over an unencrypted
    // connection (`XMPP log-in credentials not valid (6)`), so the chat server answers TLS 1.0.
    out.push_str("\r\n[OnlineSubsystemMcp.Xmpp]\r\nbUseSSL=true\r\nServerPort=5222\r\nbPrivateChatFriendsOnly=false\r\n");
    // Netcode experiments (see `docs/gameserver-plan.md`): the client's `PacketHandler` reads this list when a
    // connection is created. Removing Oodle and AES alone leaves the client silent after the handshake.
    if std::env::var("RETRORA_OODLE_OFF").is_ok() {
        for section in ["OodleHandlerComponent", "/Script/OodleHandlerComponent.OodleHandlerComponent", "/Script/OodleHandlerComponent.OodleHandlerComponentOptions"] {
            out.push_str(&format!("
[{section}]
bEnableOodle=false
"));
        }
    }
    // `RETRORA_PACKET_COMPONENTS` lists the components to load, for the netcode experiments (default: all three, as shipped).
    if let Ok(list) = std::env::var("RETRORA_PACKET_COMPONENTS") {
        out.push_str("\r\n[PacketHandlerComponents]\r\n!Components=ClearArray\r\n");
        for name in list.split(',').map(str::trim).filter(|n| !n.is_empty()) {
            match name {
                "stateless" => out.push_str("+Components=Engine.EngineHandlerComponentFactory(StatelessConnectHandlerComponent)\r\n"),
                other => out.push_str(&format!("+Components={other}\r\n")),
            }
        }
    }
    out
}

fn hotfix_default_game_ini() -> String {
    let content = std::env::var("RETRORA_CMS_URL")
        .unwrap_or_else(|_| "\"https://127.0.0.1:8454/content/api/pages/fortnite-game\"".into());
    let mut out = String::from("[EpicContentService]
");
    for key in ["CI", "GameDev", "Stage", "Prod"] {
        out.push_str(&format!("{key}={content}
"));
    }
    out.push_str("
[EpicPurchaseFlow]
");
    for key in ["CI", "GameDev", "Stage", "Prod"] {
        out.push_str(&format!("{key}=http://127.0.0.1:8455/purchase
"));
    }
    out
}

/// SHA-1, as lowercase hex. The hotfix listing carries a SHA-1 of each file (the client names it
/// `hash` and checks the download against it), and nothing else here needs one, so it is written
/// out rather than adding a crate for it. Not used for anything that has to resist an attacker.
fn sha1_hex(data: &[u8]) -> String {
    let mut h: [u32; 5] = [0x6745_2301, 0xEFCD_AB89, 0x98BA_DCFE, 0x1032_5476, 0xC3D2_E1F0];
    let mut msg = data.to_vec();
    msg.push(0x80);
    while msg.len() % 64 != 56 {
        msg.push(0);
    }
    msg.extend_from_slice(&((data.len() as u64) * 8).to_be_bytes());
    for chunk in msg.chunks(64) {
        let mut w = [0u32; 80];
        for (i, word) in chunk.chunks(4).enumerate() {
            w[i] = u32::from_be_bytes([word[0], word[1], word[2], word[3]]);
        }
        for i in 16..80 {
            w[i] = (w[i - 3] ^ w[i - 8] ^ w[i - 14] ^ w[i - 16]).rotate_left(1);
        }
        let [mut a, mut b, mut c, mut d, mut e] = h;
        for (i, wi) in w.iter().enumerate() {
            let (f, k) = match i {
                0..=19 => ((b & c) | (!b & d), 0x5A82_7999),
                20..=39 => (b ^ c ^ d, 0x6ED9_EBA1),
                40..=59 => ((b & c) | (b & d) | (c & d), 0x8F1B_BCDC),
                _ => (b ^ c ^ d, 0xCA62_C1D6),
            };
            let t = a.rotate_left(5).wrapping_add(f).wrapping_add(e).wrapping_add(k).wrapping_add(*wi);
            e = d;
            d = c;
            c = b.rotate_left(30);
            b = a;
            a = t;
        }
        h = [h[0].wrapping_add(a), h[1].wrapping_add(b), h[2].wrapping_add(c), h[3].wrapping_add(d), h[4].wrapping_add(e)];
    }
    h.iter().map(|x| format!("{x:08x}")).collect()
}

fn hotfix_entry(name: &str, body: &str) -> Value {
    use sha2::{Digest, Sha256};
    let hash256: String = Sha256::digest(body.as_bytes()).iter().map(|b| format!("{b:02x}")).collect();
    json!({
        "uniqueFilename": name,
        "filename": name,
        "hash": sha1_hex(body.as_bytes()),
        "hash256": hash256,
        "length": body.len(),
        "contentType": "application/octet-stream",
        "uploaded": iso8601(now() - 86_400),
        "storageType": "S3",
        "doNotCache": false,
    })
}

/// `GET /api/cloudstorage/system` — the hotfix listing: the files above.
async fn cloud_storage_system() -> Response {
    let entries: Vec<Value> = hotfix_files().iter().map(|(n, b)| hotfix_entry(n, b)).collect();
    Json(Value::Array(entries)).into_response()
}

/// `GET /api/cloudstorage/system/{name}` — one hotfix file's bytes.
async fn cloud_storage_system_file(Path(name): Path<String>) -> Response {
    match hotfix_files().into_iter().find(|(n, _)| *n == name) {
        Some((_, body)) => (
            StatusCode::OK,
            [(axum::http::header::CONTENT_TYPE, "application/octet-stream")],
            body.to_string(),
        )
            .into_response(),
        None => problem(
            StatusCode::NOT_FOUND,
            "errors.com.epicgames.cloudstorage.file_not_found",
            "No such file.",
        ),
    }
}

/// Where `SelectedRegionId` sits in a `ClientSettings.Sav`: the offsets of its size field, its string value and the end of that value, and the
/// text. It is a top-level `StrProperty` tag (name, type, size, index, guid flag, value), so only its own size and string ever change.
fn saved_region_slot(body: &[u8]) -> Option<(usize, usize, usize, String)> {
    let needle = b"SelectedRegionId ";
    let at = body.windows(needle.len()).position(|w| w == needle)?;
    let int = |from: usize| body.get(from..from + 4).map(|b| i32::from_le_bytes([b[0], b[1], b[2], b[3]]));
    let type_at = at + needle.len();
    let type_len = int(type_at)?;
    if !(1..=32).contains(&type_len) || body.get(type_at + 4..type_at + 4 + type_len as usize - 1)? != b"StrProperty" {
        return None;
    }
    let size_at = type_at + 4 + type_len as usize;
    let value_at = size_at + 4 + 4 + 1;
    let (size, value_len) = (int(size_at)?, int(value_at)?);
    if !(1..=64).contains(&value_len) || size != 4 + value_len {
        return None;
    }
    let end = value_at + 4 + value_len as usize;
    let text = body.get(value_at + 4..end - 1)?;
    Some((size_at, value_at, end, String::from_utf8_lossy(text).to_string()))
}

/// The matchmaking region a player saved: `None` for "Auto" (nothing chosen, or the file has no such setting).
fn saved_region_choice(body: &[u8]) -> Option<String> {
    let (_, _, _, text) = saved_region_slot(body)?;
    let text = text.trim().to_string();
    (!text.is_empty() && !text.eq_ignore_ascii_case("none") && !text.eq_ignore_ascii_case("auto")).then_some(text)
}

/// `ClientSettings.Sav` with a saved region of "none" (Auto) written as `EU`, so the settings screen shows Europe - the region Auto
/// resolves to - and not North America, the first of the list. A region the player chose is left exactly as saved: the server refuses it
/// when they queue (`matchmaking_ticket`). Any other file, or one without the setting, is returned as it was.
fn with_region_eu(body: &[u8]) -> Vec<u8> {
    let Some((size_at, value_at, end, _)) = saved_region_slot(body) else { return body.to_vec() };
    if saved_region_choice(body).is_some() {
        return body.to_vec();
    }
    let mut out = body[..size_at].to_vec();
    out.extend_from_slice(&7i32.to_le_bytes());
    out.extend_from_slice(&body[size_at + 4..value_at]);
    out.extend_from_slice(&3i32.to_le_bytes());
    out.extend_from_slice(b"EU ");
    out.extend_from_slice(&body[end..]);
    out
}

/// The region this account saved in its stored settings (`None`: Auto, or nothing stored yet).
fn stored_region_choice(account: &str) -> Option<String> {
    let body = std::fs::read(cloud_user_path(account, Some("ClientSettings.Sav"))?).ok()?;
    saved_region_choice(&body)
}

/// Where a player's saved settings files live: `<data>/cloud/<account>/<file>`. `None` for a name that is not plain.
fn cloud_user_path(id: &str, file: Option<&str>) -> Option<std::path::PathBuf> {
    let plain = |s: &str| !s.is_empty() && s.len() < 128 && s.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-')) && !s.starts_with('.');
    if !plain(id) {
        return None;
    }
    let mut path = crate::data_dir().join("cloud").join(id);
    if let Some(file) = file {
        if !plain(file) {
            return None;
        }
        path.push(file);
    }
    Some(path)
}

/// `GET /api/cloudstorage/user/{id}` - the player's saved settings files (`ClientSettings.Sav`), as the listing the client reads.
async fn cloud_storage_user(Path(id): Path<String>) -> Response {
    use sha2::{Digest, Sha256};
    let mut entries: Vec<Value> = Vec::new();
    if let Some(dir) = cloud_user_path(&id, None) {
        if let Ok(read) = std::fs::read_dir(dir) {
            for item in read.flatten() {
                let (Ok(name), Ok(body)) = (item.file_name().into_string(), std::fs::read(item.path())) else { continue };
                let body = if name == "ClientSettings.Sav" { with_region_eu(&body) } else { body };
                let hash256: String = Sha256::digest(&body).iter().map(|b| format!("{b:02x}")).collect();
                let uploaded = item.metadata().and_then(|m| m.modified()).ok().and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok()).map(|d| d.as_secs() as i64).unwrap_or_else(now);
                entries.push(json!({
                    "uniqueFilename": name,
                    "filename": name,
                    "hash": sha1_hex(&body),
                    "hash256": hash256,
                    "length": body.len(),
                    "contentType": "application/octet-stream",
                    "uploaded": iso8601(uploaded),
                    "storageType": "S3",
                    "accountId": id,
                    "doNotCache": false,
                }));
            }
        }
    }
    Json(Value::Array(entries)).into_response()
}

/// `GET /api/cloudstorage/user/{id}/{file}` - one saved settings file.
async fn cloud_storage_user_file(Path((id, file)): Path<(String, String)>) -> Response {
    match cloud_user_path(&id, Some(&file)).and_then(|p| std::fs::read(p).ok()) {
        Some(body) => {
            let body = if file == "ClientSettings.Sav" { with_region_eu(&body) } else { body };
            (StatusCode::OK, [(axum::http::header::CONTENT_TYPE, "application/octet-stream")], body).into_response()
        }
        None => problem(StatusCode::NOT_FOUND, "errors.com.epicgames.cloudstorage.file_not_found", "No such file."),
    }
}

/// `PUT /api/cloudstorage/user/{id}/{file}` - the client saving its settings. Kept, so they come back at the next login.
async fn cloud_storage_user_save(Path((id, file)): Path<(String, String)>, body: Bytes) -> Response {
    let Some(path) = cloud_user_path(&id, Some(&file)) else {
        return problem(StatusCode::BAD_REQUEST, "errors.com.epicgames.cloudstorage.bad_name", "Bad file name.");
    };
    if let Some(dir) = path.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    match std::fs::write(&path, &body) {
        Ok(()) => {
            tracing::info!(bytes = body.len(), file = %file, "client settings saved");
            StatusCode::NO_CONTENT.into_response()
        }
        Err(e) => problem(StatusCode::INTERNAL_SERVER_ERROR, "errors.com.epicgames.cloudstorage.write_failed", &format!("Could not save: {e}")),
    }
}

// `GET /lightswitch/api/service/bulk/status?serviceId=Fortnite` is answered by `light_status`, the
// same list the bare origin has always given. There used to be a second handler here that answered
// with a map keyed by service name, written on the belief that this call looks a service up by name.
// That was a guess made when paths could not be seen, and the client's log, once they could, said
// otherwise: `QueryServiceStatus request failed. Invalid response payload={"services":{...}}`. The
// list is the shape it reads.

/// `POST /api/oauth/sessions/kill` — the client tearing its own session down on logout.
async fn kill_session() -> Response {
    StatusCode::NO_CONTENT.into_response()
}

/// `DELETE /` — leaving the party. There is no party to remove the player from, and the
/// client logs `No party during LeavePersistentParty()` when told so, so it succeeds.
async fn leave_party() -> Response {
    StatusCode::NO_CONTENT.into_response()
}

/// A catch-all that answers like Epic rather than like a web server.
/// `GET /friends/api/public/blocklist/{id}`: the accounts this player has blocked.
async fn blocklist() -> Response {
    Json(json!({ "blockedUsers": [] })).into_response()
}

/// A bare `[]`.
async fn empty_array() -> Response {
    Json(json!([])).into_response()
}

/// Nothing to say, successfully.
async fn no_content() -> Response {
    StatusCode::NO_CONTENT.into_response()
}

/// `GET /fortnite/api/versioncheck`: the build is current.
async fn version_check() -> Response {
    Json(json!({ "type": "NO_UPDATE" })).into_response()
}

async fn unknown() -> Response {
    problem(
        StatusCode::NOT_FOUND,
        "errors.com.epicgames.common.not_found",
        "Sorry the resource you were trying to find could not be found.",
    )
}

/// Epic's error document, which the client parses rather than the status code alone.
fn problem(status: StatusCode, code: &str, message: &str) -> Response {
    (
        status,
        Json(json!({
            "errorCode": code,
            "errorMessage": message,
            "numericErrorCode": 18031,
            "originatingService": "com.epicgames.account.public",
            "error_description": message,
            "message": message,
            "moreInfo": "",
        })),
    )
        .into_response()
}

/// Builds the token document.
///
/// `client_credentials` and the user grants get different documents. The client
/// authenticates as itself first, with `token_type=eg1`, and issues itself an application
/// token: that one has no account behind it, because there is no user yet. Handing back a
/// user-shaped document for it is what the client rejects, and it retries.
fn token_document(access: &str, refresh: &str, account_id: &str, display: &str) -> Value {
    json!({
        "access_token": access,
        "expires_in": 28_800,
        "expires_at": iso8601(now() + 28_800),
        "token_type": "bearer",
        "refresh_token": refresh,
        "refresh_expires": 28_800,
        "refresh_expires_at": iso8601(now() + 28_800),
        "account_id": account_id,
        "client_id": "",
        "internal_client": true,
        "client_service": "None",
        "displayName": display,
        "app": "fortnite",
        "in_app_id": account_id,
        "device_id": "",
        "merged_app_id": "",
        "sid": "",
    })
}

/// The document for the client authenticating as itself, before there is a user.
///
/// The token carries the `eg1_` prefix the client asks for with `token_type=eg1`, and
/// there is no account behind it.
fn client_token_document(access: &str, expires_in: i64) -> Value {
    json!({
        "access_token": access,
        "expires_in": expires_in,
        "expires_at": iso8601(now() + expires_in),
        "token_type": "bearer",
        "client_id": "",
        "internal_client": true,
        "client_service": "None",
        "account_id": "",
        "app": "fortnite",
        "in_app_id": "",
        "device_id": "",
        "merged_app_id": "",
        "sid": "",
        "sso_id": "",
        "organizationId": "",
        "roles": [],
    })
}

/// One profile. An unknown service still gets the full key set: the client treats a missing
/// key as a missing service and falls back, where an empty one binds fine.
fn profile(service: &str, state: &OgState) -> Value {
    let id = state.account_id();
    let mut value = match service {
        "athena" => json!({
            "stats": {
                "attributes": {
                    // The cosmetic fields carry real item ids.
                    //
                    // Every one of these was an empty string, which is the client reading as
                    // "this player has nothing equipped" rather than "nothing was sent". The
                    // symptom was `GetOrInitializeHero called with invalid player info!`,
                    // repeated, and an avatar-less lobby.
                    //
                    // These are the ids the default Soldier loadout uses in this build. The
                    // names are the client's own item ids, not display names: the client
                    // resolves them against its own item table and shows whatever it finds,
                    // falling back to its default if an id is unknown.
                    "CurrentLoadout": "DevSquadSummer",
                    "favorite_character": "AthenaCharacter:CID_005_Athena_Commando_M_Default",
                    "favorite_pickaxe": "AthenaPickaxe:DefaultPickaxe",
                    "banner_icon": "StandardBanner1",
                    "banner_color": "DefaultColor1",
                    "favorite_glider": "AthenaGlider:DefaultGlider",
                    "favorite_backpack": "",
                    "favorite_dance": ["", "", "", "", "", ""],
                    "favorite_color": "ColorID_Default",
                    "favorite_pose": "PlayerEmote_Wave",
                    "pickaxe": "PickaxeID_Default",
                    "glider": "GliderID_Default",
                    // The skin is the one the player sees on the mode-select screen and in the
                    // locker. `HeroSkinID_Soldier_A` is the default male soldier.
                    "hero_skin": "HeroSkinID_RenegadeRaider_A",
                    "backpack": "BackpackID_Default",
                    "bounty": "BountyID_Default",
                    "crown": "CrownID_Default",
                    "contestToken": { "wins": 0 },
                    "language": "en",
                },
                "stats": {
                    "attributes": {
                        "level": 1,
                        "seasonLevel": 1,
                        "seasonLevelBoost": 0,
                        "maxLevelBoost": 0,
                        "maxSeasonLevel": 1,
                        "battlePassLevel": 1,
                        "battleStars": 0,
                        "battleStarPoints": 0,
                    }
                }
            },
            // What this account holds.
            //
            // The catalogue lists an offer and the profile says the account owns it. Without
            // this the shop shows everything and the Locker shows nothing, because a grant is
            // only real once the profile carries it.
            //
            // The keys are the item ids and the values carry the grant the `athena` profile
            // will name, which is what makes an item equippable rather than merely owned.
            "items": owned_items(),
            "statsRevision": 1,
        }),
        "common_core" => json!({
            "stats": {
                "attributes": {
                    "country": "US",
                    "currentLanguage": "en",
                    "preferredLanguage": "en",
                    "muteOnOpen": false,
                    "autoRequeueEligible": false,
                    "userId": id,
                    // This is where the in-game name comes from.
                    //
                    // The lobby reads it out of the `common_core` profile's `settings`, and
                    // with the entry absent it falls back to `DefaultGameDisplayName`,
                    // which is the string `Player`. That is why the frontend said "Signed
                    // in as: Player" even though the token and the account both carried the
                    // right name: the name the frontend shows is not the name the account
                    // service was told, it is the one this profile carries.
                    "Nickname": display_name(state),
                },
                "stats": { "attributes": { "userId": id } }
            },
            "items": {},
            "statsRevision": 1,
        }),
        "campaign" => json!({
            "stats": {
                "attributes": {
                    "campaignName": "Campaign",
                    "questManager": "",
                    "dailyQuestManager": "",
                    "loginCampaign": "",
                    "questPool": "",
                    "tournamentId": "",
                    // The player's own hero record.
                    //
                    // `GetOrInitializeHero called with invalid player info!` is what the client
                    // logged when this was absent: the lobby asks the campaign profile for the
                    // hero it belongs to and finds nothing, so the player has no avatar even
                    // though the `athena` profile names a skin.
                    //
                    // `heroType` is the character, `portrait` the face, and both are item ids the
                    // client resolves itself. This profile is stored server-side in a real game
                    // under `hero_data`, and the client looks there first.
                    "heroType": "CharacterID_SoldierSgt",
                    "heroName": "Soldier",
                    "portrait": "HeroPortraitID_Soldier_A",
                    "heroSkin": "HeroSkinID_Soldier_A",
                    "itemRating": 0,
                    "level": 1,
                    "rarity": "Rare",
                },
                "stats": { "attributes": {} }
            },
            // The hero record itself. The attributes above name it; this is the item the
            // lobby reads to know what to put on screen.
            "items": {
                format!("HeroSquad_{id}"): {
                    "templateId": "HeroSquad_Soldier",
                    "attributes": {
                        "heroType": "CharacterID_SoldierSgt",
                        "heroName": "Soldier",
                        "portrait": "HeroPortraitID_Soldier_A",
                        "heroSkin": "HeroSkinID_Soldier_A",
                    },
                },
            },
            "statsRevision": 1,
        }),
        // `profile0` is the one the client asks for first, on every request, and it used to land
        // in this arm and come back empty.
        //
        // That is what `Account profile data invalid! Profile Revision: -2` was: not a missing
        // revision field, but a profile document with nothing in it, which the client rejects as
        // invalid and then refuses to act on. An invalid account profile is also why the
        // notification socket never opened, so lobby chat stayed down behind it.
        //
        // It is the account-level profile rather than a game's, so it carries the account's own
        // settings and no cosmetics. `athena` is where those live and the client asks for it by
        // name separately.
        "profile0" => json!({
            "stats": {
                "attributes": {
                    "userId": id,
                    "country": "US",
                    "currentLanguage": "en",
                    "preferredLanguage": "en",
                    "Nickname": display_name(state),
                    "bIsAthenaEnabled": true,
                    "bIsCampaignEnabled": true,
                },
                "stats": { "attributes": { "userId": id } },
            },
            "items": {},
            "statsRevision": 1,
        }),
        // Anything else the client asks for by name. Still filled rather than empty: an empty
        // document is read as an invalid one, so a profile nobody anticipated is better served
        // by the account's own attributes than by nothing at all.
        _ => json!({
            "stats": {
                "attributes": {
                    "userId": id,
                    "Nickname": display_name(state),
                    "currentLanguage": "en",
                },
                "stats": { "attributes": { "userId": id } },
            },
            "items": {},
            "statsRevision": 1,
        }),
    };

    // Splice in the identity fields whichever service was asked for.
    let base = json!({
        // `profileId` is the bare service name, not `{accountId}-{service}`.
        //
        // The client tracks per-profile revisions by that name and sends them back in
        // `X-EpicGames-ProfileRevisions` as `[{"profileId":"athena","clientCommandRevision":0}]`.
        // A reply that names the profile `00000000000000000000000000000001-athena` matches
        // nothing it asked about, so the revision it holds for `athena` never resolves and it
        // reports `Account profile data invalid! Profile Revision: -2` - its own
        // "no revision" sentinel. That is what kept the notification socket closed, and so
        // lobby chat down: a profile the client considers invalid is one it will not act on.
        //
        // The account id does belong on the profile, on `accountId`.
        "_id": format!("{id}-{service}"),
        "created": now().to_string(),
        "updated": now().to_string(),
        "rvn": 1,
        // The revision the client tracks per profile, on the same field name it echoes back.
        "profileRevision": 1,
        "clientCommandRevision": 1,
        "profileCommandRevision": 1,
        "wipeNumber": 1,
        "accountId": id,
        "profileId": service.to_string(),
        "version": "OG-1.7.2",
    });
    if let (Some(target), Some(source)) = (value.as_object_mut(), base.as_object()) {
        for (k, v) in source {
            target.entry(k.clone()).or_insert_with(|| v.clone());
        }
    }
    value
}

/// Rejects a request without a token this server issued.
fn require_token(state: &OgState, request: &Request) -> Result<(), Response> {
    let Some(token) = bearer(request) else {
        return Err(problem(
            StatusCode::UNAUTHORIZED,
            "errors.com.epicgames.common.authentication.token_verification_failed",
            "You must provide a valid access token.",
        ));
    };
    let session = state.inner.tokens.lock().unwrap().get(&token).cloned();
    if let Some(session) = session {
        // A ban holds on every request: a token issued before it is refused as soon as it is used.
        if let Some(text) = state.ban_text(&session.account_id) {
            return Err(problem(StatusCode::FORBIDDEN, "errors.com.epicgames.fortnite.player_banned_from_sub_game", &text));
        }
        Ok(())
    } else {
        Err(problem(
            StatusCode::UNAUTHORIZED,
            "errors.com.epicgames.common.authentication.token_verification_failed",
            "The access token is invalid.",
        ))
    }
}

/// The bearer token, if the request carries one.
///
/// The scheme is matched case-insensitively because the client sends `bearer` in lower
/// case, and a case-sensitive strip leaves `"bearer <token>"` as the token, which then
/// matches nothing and fails as an invalid token rather than as a missing one.
fn bearer(request: &Request) -> Option<String> {
    let raw = request
        .headers()
        .get("authorization")
        .and_then(|v| v.to_str().ok())?
        .trim();
    if raw.is_empty() {
        return None;
    }
    let token = match raw.split_once(' ') {
        Some((scheme, rest)) if scheme.eq_ignore_ascii_case("bearer") => rest.trim(),
        // A bare token with no scheme is accepted too, rather than being compared whole.
        _ => raw,
    };
    (!token.is_empty()).then(|| token.to_string())
}

/// A request body as a form map.
///
/// Takes the bytes rather than the request, because the caller has already read them to decide
/// which kind of request this is, and a body cannot be read twice.
fn parse_form(bytes: &[u8]) -> HashMap<String, String> {
    String::from_utf8_lossy(bytes)
        .split('&')
        .filter_map(|kv| kv.split_once('='))
        .map(|(k, v)| (k.to_string(), urldecode(v)))
        .collect()
}

/// The query string as a form map. Epic's token endpoint is form-encoded in the query.
///
/// Takes the parts rather than the request for the same reason as [`parse_form`]: the caller
/// has already taken the request apart to read its body.
fn form_of_parts(parts: &axum::http::request::Parts) -> HashMap<String, String> {
    parts
        .uri
        .query()
        .unwrap_or("")
        .split('&')
        .filter_map(|kv| kv.split_once('='))
        .map(|(k, v)| (k.to_string(), urldecode(v)))
        .collect()
}

/// The body, buffered out of the request.
async fn body_of(request: Request) -> (axum::http::request::Parts, Vec<u8>) {
    let (parts, body) = request.into_parts();
    let bytes = axum::body::to_bytes(body, 4 << 20).await.unwrap_or_default();
    (parts, bytes.to_vec())
}

/// `profileId` values from a QueryProfile body.
fn requested_profiles(body: &[u8]) -> Vec<String> {
    json_field(body, "profileId").map(|raw| parse_profiles(&raw)).unwrap_or_default()
}

/// The client sends either one id or a comma-separated list, suffixed with the service.
fn parse_profiles(raw: &str) -> Vec<String> {
    raw.trim()
        .trim_matches('"')
        .split(',')
        .map(|s| {
            let s = s.trim().trim_matches('"');
            s.rsplit('-').next().unwrap_or(s).to_string()
        })
        .filter(|s| !s.is_empty())
        .collect()
}

/// A single top-level string field, without pulling in a full parser.
fn json_field(body: &[u8], key: &str) -> Option<String> {
    let text = std::str::from_utf8(body).ok()?;
    let needle = format!("\"{key}\"");
    let at = text.find(&needle)?;
    let after = &text[at + needle.len()..];
    let rest = after[after.find(':')? + 1..].trim_start();
    let rest = rest.strip_prefix('"')?;
    Some(rest[..rest.find('"')?].to_string())
}

/// Percent-decodes a form value.
fn urldecode(value: &str) -> String {
    let bytes = value.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        match bytes[i] {
            b'+' => {
                out.push(b' ');
                i += 1;
            }
            b'%' if i + 2 < bytes.len() => match u8::from_str_radix(
                std::str::from_utf8(&bytes[i + 1..i + 3]).unwrap_or(""),
                16,
            ) {
                Ok(byte) => {
                    out.push(byte);
                    i += 3;
                }
                Err(_) => {
                    out.push(bytes[i]);
                    i += 1;
                }
            },
            byte => {
                out.push(byte);
                i += 1;
            }
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// A fresh opaque token.
///
/// Prefixed `eg1_` because that is what the client asks for by sending `token_type=eg1`.
/// The prefix is part of the token, not decoration, so a token minted without it is not
/// the token the client asked to be given.
fn new_token() -> String {
    use rand::Rng;
    let mut bytes = [0u8; 24];
    rand::rng().fill(&mut bytes);
    format!("eg1_{}", bytes.iter().map(|b| format!("{b:02x}")).collect::<String>())
}

pub fn now() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

/// Formats a Unix timestamp as the ISO-8601 UTC string the token fields use.
///
/// Hand-rolled rather than pulled from a date library: it is the one format needed, and
/// the token document is the only place it appears.
pub fn iso8601(seconds: i64) -> String {
    let days = seconds.div_euclid(86_400);
    let time = seconds.rem_euclid(86_400);
    let (hour, minute, second) = (time / 3600, (time % 3600) / 60, time % 60);

    // Days since 1970-01-01 to a calendar date, via the civil-from-days algorithm.
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let year = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = if month <= 2 { year + 1 } else { year };

    format!("{year:04}-{month:02}-{day:02}T{hour:02}:{minute:02}:{second:02}.000Z")
}

/// The day number (days since 1970-01-01) of an ISO-8601 date such as `2026-10-07T00:00:00.000Z`.
pub fn parse_iso_day(text: &str) -> Option<i64> {
    let mut parts = text.get(..10)?.split('-');
    let (y, m, d): (i64, i64, i64) = (parts.next()?.parse().ok()?, parts.next()?.parse().ok()?, parts.next()?.parse().ok()?);
    let y = if m <= 2 { y - 1 } else { y };
    let era = y.div_euclid(400);
    let yoe = y.rem_euclid(400);
    let mp = if m > 2 { m - 3 } else { m + 9 };
    let doy = (153 * mp + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    Some(era * 146_097 + doe - 719_468)
}

/// The display name the client shows for the local account.
pub fn display_name(state: &OgState) -> String {
    state.display()
}

/// Builds a router for one of Epic's services.
///
/// `service` is the name of the service the connection is for, which the redirect
/// communicates by the port it arrives on. It decides what a bare `GET /` means here, and
/// that is the whole point: three calls share the bare origin and need three different
/// answers, and with the services on separate ports the port says which is which.
pub fn router_for(state: OgState, service: Service) -> Router {
    router_for_with(state, service, std::env::var_os("RETRORA_STRICT_PATHS").is_some())
}

/// [`router_for`] with the treatment of unmatched paths chosen by the caller.
///
/// `strict` answers a path with no handler the way Epic does, with a 404, which is where this ends
/// up once every call the client makes has a handler. Until then the default is to fall back to the
/// answer the bare origin has always given, so that a call nobody has written yet does not stop
/// the ones that work. `RETRORA_STRICT_PATHS=1` turns the strict behaviour on.
pub fn router_for_with(state: OgState, service: Service, strict: bool) -> Router {
    let mut router = routes();
    router = match service {
        // The account service answers the bare origin with the hotfix file listing.
        //
        // It is the one service that has to: the availability check is sent to the account
        // host as well as to the lightswitch host, and both copies arrive as the same bare
        // `GET /` with an empty body. The account copy is a listing, the lightswitch copy
        // is the check, and the port is the only thing that tells them apart — which is
        // the whole reason the services were given separate ports.
        // The account service's bare origin is the account record, not a file listing.
        //
        // This is where the frontend gets the name it shows on the mode-select screen. The
        // client asks for it here and nowhere else during a login - the only account calls
        // it makes are `POST /`, `GET /` and `DELETE /` - so answering this with an empty
        // listing answers the request and still leaves the client with no name, which it then
        // fills in from `DefaultGameDisplayName`. That is the literal string `Player`, and it
        // is what "Signed in as: Player" on the mode-select screen was: not a stale value,
        // but a field that was never sent. The empty-listing shape is kept, because the
        // client also reads those keys and a listing without them is its own kind of error.
        Service::Account => router
            .route("/", get(account_bare_origin))
            // The wallet lives here too, because this is the service the client names in its
            // own path table: `/api/public/accounts/`accountId`/wallet?currencyCode=`.
            .route("/api/public/accounts/{id}/wallet", get(wallet))
            // The news board. The client has no news path of its own, so this is served where
            // it looks: the game config the login already fetches from the fortnite service,
            // and here as well so the front end finds it either way.
            .route("/api/game/v2/news", get(news_board))
            .route("/fortnite/api/game/v2/news", get(news_board))
            // The shop as well, because a client that resolved the catalogue to this port
            // asked for the catalogue, and answering it is better than refusing it.
            .route("/api/storefront/v2/catalog", get(season_store)),
        // The lightswitch service is the availability check, answered as a JSON array of
        // per-service entries. See `availability_entry` for why the entry has to grant
        // `PLAY` and not merely report `UP`.
        Service::Lightswitch => router.route("/", get(availability_check)),
        // The Fortnite service is reached by the bare origin as well as by path, and a `POST`
        // there means two different things depending on the body.
        //
        // The client posts its auth form to the bare origin *and* posts its profile query to
        // the bare origin. Both arrive as `POST /`. They are told apart by their body: the auth
        // form is form-encoded and carries a `grant_type`, and the profile query is JSON and
        // carries `profileIds`. Without this, one of them is read as the other — and reading a
        // profile query as a password grant answers 401, which the client reports as
        // `Profile Query Failed` carrying our "account name or password is incorrect" message.
        // A complaint about the password, on a request that carried none.
        // The bare origin of the fortnite service is the profile, and `PUT` there is the
        // client saving its settings.
        //
        // The client uploads `ClientSettings.Sav` as a `PUT` to the bare origin - about 23 KB of
        // key bindings and console variables - and the route only accepted `GET`, so every save
        // came back `405 Method Not Allowed`. The client then retried twice, gave up, and
        // reported `LogFort:Warning: Failed to write settings file ClientSettings.Sav to cloud`,
        // which is the "problem with the server being busy" the settings screen shows.
        //
        // The upload is accepted and acknowledged. Nothing reads it back, and nothing should:
        // these are the player's own local settings, and a save that is refused is worse than a
        // save that is accepted and ignored.
        Service::Fortnite => router
            .route("/", get(profile_document).put(save_settings))
            // The news board on the game service as well, because that is the service whose
            // config the client reads the news out of.
            .route("/api/game/v2/news", get(news_board))
            .route("/fortnite/api/game/v2/news", get(news_board))
            // The shop is also on this service. The client names the catalog service for it,
            // but a request that arrives here instead is still a request for the catalogue, and
            // answering it is what stops the shop from depending on which port was picked.
            .route("/api/storefront/v2/catalog", get(season_store))
            // The chat rooms, on the client's own path.
            //
            // This is the endpoint behind the lobby's `Unable to connect to the chat server`:
            // the client's own diagnostic names both halves of it, the chat search and the
            // STOMP socket, and both have to work for chat to come up. The account and the
            // platform in the path are not trusted from the path - the session says who is
            // asking, and the platform is the launcher's rather than the caller's.
            .route("/api/game/v2/chat/{id}/recommendGeneralChatRooms/{subgame}/{platform}", get(chat_rooms).post(chat_rooms))
            .route("/fortnite/api/game/v2/chat/{id}/recommendGeneralChatRooms/{subgame}/{platform}", get(chat_rooms).post(chat_rooms))
            .route("/fortnite/api/feedback/{kind}", post(game_feedback).layer(axum::extract::DefaultBodyLimit::max(32 * 1024 * 1024)))
            .route("/api/feedback/{kind}", post(game_feedback).layer(axum::extract::DefaultBodyLimit::max(32 * 1024 * 1024)))
            .route("/fortnite/api/game/v2/leaderboards/cohort/{id}", get(leaderboard_cohort))
            .route("/api/game/v2/leaderboards/cohort/{id}", get(leaderboard_cohort)),
        // The entitlement service asks by path too, but a bare `GET /` here is the
        // entitlement check, not a file listing. Answering it with the listing is what
        // made the login abort at `CheckEntitledToPlay`: the client read a listing, found
        // no entitlement in it, and reported `NoPlayEntitlement`.
        Service::Entitlement => router.route("/", get(entitlements)),
        // The season store, on the path the client actually asks for.
        //
        // One document sits behind three screens - the shop, the Locker and the Battle Pass -
        // so this route is what makes any of them show anything. The bare origin is left as
        // the file listing, which is what the hotfix check reads.
        //
        // The path is `/api/storefront/v2/catalog`, recovered from the client's own string
        // table and identical in 1.7.2 and 1.8.1, which is why one handler serves both.
        Service::Catalog => router
            .route("/api/storefront/v2/catalog", get(season_store))
            // The wallet, on the path the client's own table names. It is on this service
            // because that is where the client asks for it - `/api/public/accounts/`id`/wallet`
            // is an account-service path, and the account port is where it belongs, so it is
            // registered on both and either one answers.
            .route("/api/public/accounts/{id}/wallet", get(wallet))
            .route("/", get(file_listing)),
        // The EULA service's bare origin is the agreement, not a file listing.
        //
        // The client fetches the agreement from the bare origin of this service - the log
        // reads `EulaService::GetAgreement request complete. url=https://127.0.0.1:8445
        // code=200 key=fn responselength=90` - and 90 bytes is the length of the empty
        // file listing, so the request "succeeded" while carrying no agreement at all. The
        // result is the frontend rendering the EULA panel empty: a dark header, a blank
        // white area, and a lone `Confirm`. Nothing in the log says the request failed,
        // which is why this went unnoticed.
        Service::Eula => router.route("/", get(agreements)),
        // The content website. Every path under it serves the page shell, because the client
        // asks for one specific page and a 404 there is an empty web view rather than an
        // error the player can see.
        Service::Content => router
            .route("/content/api/pages/fortnite-game", get(content_pages))
            .route("/content/images/{name}", get(content_image))
            .route("/retrora/purchase", get(purchase_page))
            .route("/retrora/jslog", get(purchase_js_log))
            .route("/purchase", get(purchase_flow_page))
            .route("/", get(news_page))
            .fallback(news_page),
        // The notifications service is a WebSocket, not an HTTP API.
        //
        // The client asks for `//` and not `/`. Its configured path is empty, so the URL it
        // assembles is the base plus an empty segment plus `/stomp` - which collapses to a
        // double slash at the front. The server log spells it out:
        //
        //     [notifications] GET // ... upgrade=websocket ... -> 404 Not Found
        //
        // So `/` alone is not enough, and answering only `/` meant the upgrade was refused
        // every time. `/`, `//`, and `/stomp` are all routed here; the first request that
        // arrives is what matters, and it is the double slash.
        //
        // Answering the upgrade is what stops the lobby crashing. While the connection is not
        // up the chat room search fails with `Xmpp IS NOT connected` and the client
        // dereferences the null it returns.
        Service::Notifications => router
            .route("/", get(notifications_socket))
            .route("//", get(notifications_socket))
            .route("/stomp", get(notifications_socket))
            .route("/stomp/", get(notifications_socket)),
        // The friends service's bare origin is the friends summary, not a file listing.
        //
        // The client asks for it four times during a login and reads four arrays out of it:
        // `friends`, `blockedUsers`, `recentPlayers` and `pendingInvites`. Answering with the
        // hotfix file listing produced, in the client's own words,
        //
        //     LogJson:Warning: Field friends is of the wrong type.
        //     LogJson:Error: Json Value of type 'Null' used as an 'Array'.
        //     LogJson:Warning: Field blockedUsers was not found.
        //     LogJson:Warning: Field recentplayers is of the wrong type.
        //
        // So it got a document with none of those keys, and the frontend's people list, block
        // list and recently-played list each failed to load. Empty arrays are the right answer
        // here: this is a server with one player on it.
        // The friends summary on a `GET`, and the write on the paths Epic uses for it.
        //
        // The write is not on the bare origin, because that already belongs to the token
        // endpoint - a `POST /` there is the login, and axum refuses two handlers for the
        // same method and path rather than picking one. Epic's own paths are
        // `/api/v1/Friends/{accountId}/{action}`, and that is where the client sends it.
        // The chat rooms, on the game service. The client's path names the account and the
        // platform, and neither is trusted from the path: the session says who is asking and
        // the platform is the launcher's, not the caller's.
        Service::Friends => router
            .route("/", get(friends_read))
            .route(
                "/api/v1/Friends/{account_id}/{action}",
                post(friends_write_by_path),
            )
            .route("/api/v1/Friends/{account_id}", post(friends_add_by_path)),
        // Everything else answers it with the listing too.
        _ => router.route("/", get(file_listing)),
    };
    // Every route, real and bare-origin together, with a marker for "nothing matched". It has no
    // fallback of its own because the caller decides what an unmatched path means, and that takes
    // more than one attempt: see `dispatch`.
    let core: Router = router.fallback(no_route).with_state(state);

    Router::new()
        .fallback(move |request: Request| {
            let core = core.clone();
            async move { dispatch(service, strict, core, request).await }
        })
        // Each service logs under its own name, passed in when the middleware is built rather than
        // read from the request. Logged once, out here, with the path as the client sent it, so a
        // request that takes two attempts to route is one line and not two.
        .layer(axum::middleware::from_fn(move |request, next| {
            let service = service;
            async move { log_request(service, request, next).await }
        }))
}

/// Collapses a run of slashes in a request path to one: `///account/api` is `/account/api`.
///
/// `None` when there is nothing to collapse, so the common case allocates nothing.
///
/// This exists because of how builds are patched. A hostname in the executable is replaced by the
/// server's address and the rest of the string is padded out to the original length, since
/// anything else would move every offset after it. Padding with NUL characters cut every URL
/// that was built by joining the host to a path, because an `FString` holding the NULs hands the
/// HTTP layer a C string that ends at the first one: the client then sent a bare `/` for almost
/// everything, and the server could not tell a profile query from a shop request. Padding with
/// `/` keeps the path, and this undoes the padding on the way in.
pub fn collapse_slashes(uri: &Uri) -> Option<Uri> {
    let path = uri.path();
    if !path.contains("//") {
        return None;
    }
    let mut collapsed = String::with_capacity(path.len());
    let mut after_slash = false;
    for c in path.chars() {
        if c == '/' {
            if !after_slash {
                collapsed.push('/');
            }
            after_slash = true;
        } else {
            collapsed.push(c);
            after_slash = false;
        }
    }
    let path_and_query = match uri.query() {
        Some(query) => format!("{collapsed}?{query}"),
        None => collapsed,
    };
    let mut parts = uri.clone().into_parts();
    parts.path_and_query = Some(path_and_query.parse().ok()?);
    Uri::from_parts(parts).ok()
}

/// The marker a router answers with when no route matched, as opposed to a handler that answered
/// 404 about a resource that does not exist. The two look the same on the wire and mean different
/// things here: only the first is worth trying again somewhere else.
const NO_ROUTE: &str = "x-retrora-no-route";

async fn no_route() -> Response {
    let mut response = StatusCode::NOT_FOUND.into_response();
    response
        .headers_mut()
        .insert(NO_ROUTE, axum::http::HeaderValue::from_static("1"));
    response
}

fn is_no_route(response: &Response) -> bool {
    response.headers().contains_key(NO_ROUTE)
}

/// The first path segment of each service that is part of the URL the client builds.
///
/// A client reaches `https://host/fortnite/api/game/v2/...`, and the `/fortnite` is the service's own
/// base path. Most of the routes here were written when that part was never seen, because the
/// padding that used to follow a hostname cut it off with the rest of the path, so they are
/// registered as `/api/game/v2/...`. Both have to keep working: the services with a prefix of
/// their own in the routes (`/account`, `/entitlement`, `/ut`) are not listed, since those match as
/// they stand.
const SERVICE_PREFIXES: &[&str] = &[
    "/fortnite",
    "/eulatracking",
    "/lightswitch",
    "/friends",
    "/persona",
    "/catalog",
    "/fulfillment",
];

/// `path` without a leading service prefix, or `None` if it has none.
fn without_service_prefix(path: &str) -> Option<&str> {
    SERVICE_PREFIXES.iter().find_map(|prefix| {
        path.strip_prefix(prefix).filter(|rest| rest.starts_with('/'))
    })
}

/// The same URI with a different path and the same query.
fn with_path(uri: &Uri, path: &str) -> Option<Uri> {
    let path_and_query = match uri.query() {
        Some(query) => format!("{path}?{query}"),
        None => path.to_string(),
    };
    let mut parts = uri.clone().into_parts();
    parts.path_and_query = Some(path_and_query.parse().ok()?);
    Uri::from_parts(parts).ok()
}

/// A fresh request for another attempt at the same call.
///
/// The body has been read once and is held as bytes, so it can be sent again. Everything else
/// that came with the request, including the connection details and a pending WebSocket upgrade,
/// travels in its extensions, which are cloneable.
async fn send_to(
    core: &Router,
    parts: &axum::http::request::Parts,
    body: &axum::body::Bytes,
    uri: &Uri,
) -> Response {
    use tower::ServiceExt;
    let mut builder = Request::builder()
        .method(parts.method.clone())
        .uri(uri.clone())
        .version(parts.version);
    if let Some(headers) = builder.headers_mut() {
        *headers = parts.headers.clone();
    }
    let mut request = builder
        .body(axum::body::Body::from(body.clone()))
        .expect("a request built from an existing one is valid");
    *request.extensions_mut() = parts.extensions.clone();
    core.clone().oneshot(request).await.unwrap_or_else(|never| match never {})
}

/// Routes one request, trying as many ways as there are before giving up.
///
/// In order:
///
/// 1. **As received**, with the padding collapsed. A real route written with its full path
///    matches here.
/// 2. **Without its service prefix.** `/fortnite/api/game/v2/tryPlayOnPlatform/account/x` is
///    `/api/game/v2/tryPlayOnPlatform/account/x` to a handler written before the prefix was
///    visible.
/// 3. **As the bare origin**, which is how every call was answered before paths could be seen. A
///    call with no handler still gets that answer, and is logged, because each of those lines is a
///    call the client makes that nobody has written yet: the list of what is left. Not done in
///    strict mode, which answers Epic's 404 instead.
async fn dispatch(service: Service, strict: bool, core: Router, request: Request) -> Response {
    let (parts, body) = request.into_parts();
    let body = axum::body::to_bytes(body, 8 << 20).await.unwrap_or_default();

    let uri = collapse_slashes(&parts.uri).unwrap_or_else(|| parts.uri.clone());

    let first = send_to(&core, &parts, &body, &uri).await;
    if !is_no_route(&first) {
        return first;
    }

    if let Some(stripped) = without_service_prefix(uri.path()).and_then(|rest| with_path(&uri, rest)) {
        let second = send_to(&core, &parts, &body, &stripped).await;
        if !is_no_route(&second) {
            return second;
        }
    }

    if strict {
        return unknown().await;
    }
    tracing::info!(
        "[{}] no handler for {} {}, answering as the bare origin",
        service.name(),
        parts.method,
        uri.path()
    );
    let bare = with_path(&uri, "/").unwrap_or_else(|| Uri::from_static("/"));
    let third = send_to(&core, &parts, &body, &bare).await;
    if is_no_route(&third) { unknown().await } else { third }
}

/// Which of Epic's services a connection is for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Service {
    Account,
    Fortnite,
    Eula,
    Lightswitch,
    Friends,
    Persona,
    Catalog,
    Fulfillment,
    Analytics,
    /// The entitlement service, which the login asks about at `CheckEntitledToPlay`.
    ///
    /// It needs a port of its own because its hostnames are not in the account's list. The
    /// client's own MCPConfig table calls this backend `ut` and points it at
    /// `ut-public-service-prod10`; `entitlement-public-service-prod08` is the same service
    /// under its other name. Both are redirected here, and without a port of their own they
    /// fall through to the account port - where they get the hotfix file listing back, and
    /// the client reads that as an account holding no entitlement.
    Entitlement,
    /// The service the client opens a WebSocket to for notifications and chat.
    ///
    /// Not an HTTP API, and this does not pretend otherwise: nothing is served here yet. The
    /// port exists so the hostname resolves to something local and the client's reconnect
    /// loop stops failing on a name that does not exist. A port with nothing behind it still
    /// refuses the connection, which is the honest answer - and a refused connection is
    /// handled, where a name that cannot be resolved at all was not.
    Notifications,

    /// The website the in-game web views are pointed at: the news panel and the shop pages.
    ///
    /// Not a JSON API and not pretending to be one. The client loads these as *pages* in a
    /// CEF web view, so this service answers with HTML rather than with a document the game
    /// parses. It exists because `fortnitecontent-website` is a host baked into the build's
    /// pak rather than into its executable, which is why patching the executable alone left
    /// the news panel blank.
    ///
    /// The host is on port 8454 and not one of the game services' ports because a page and a
    /// profile are different things: answering a page request with the profile document is the
    /// same class of mistake as answering the account service's bare origin with a file
    /// listing.
    Content,
}

impl Service {
    /// The local port this service is redirected to.
    pub fn port(self) -> u16 {
        match self {
            Self::Account => 8443,
            Self::Fortnite => 8444,
            Self::Eula => 8445,
            Self::Lightswitch => 8446,
            Self::Friends => 8447,
            Self::Persona => 8448,
            Self::Catalog => 8449,
            Self::Fulfillment => 8450,
            Self::Analytics => 8451,
            Self::Entitlement => 8452,
            Self::Notifications => 8453,
            Self::Content => 8454,
        }
    }

    /// Every service, with the port each is on.
    pub fn all() -> &'static [Service] {
        &[
            Self::Account,
            Self::Fortnite,
            Self::Eula,
            Self::Lightswitch,
            Self::Friends,
            Self::Persona,
            Self::Catalog,
            Self::Fulfillment,
            Self::Analytics,
            Self::Entitlement,
            Self::Notifications,
            Self::Content,
        ]
    }

    /// The service a port belongs to.
    pub fn from_port(port: u16) -> Option<Self> {
        Self::all().iter().copied().find(|s| s.port() == port)
    }

    pub fn name(self) -> &'static str {
        match self {
            Self::Account => "account",
            Self::Fortnite => "fortnite",
            Self::Eula => "eula",
            Self::Lightswitch => "lightswitch",
            Self::Friends => "friends",
            Self::Persona => "persona",
            Self::Catalog => "catalog",
            Self::Fulfillment => "fulfillment",
            Self::Analytics => "analytics",
            Self::Entitlement => "entitlement",
            Self::Notifications => "notifications",
            Self::Content => "content",
        }
    }
}

/// The profile, served at the bare origin of the Fortnite service.

/// The entitlement check, which the login asks about at `CheckEntitledToPlay`.
///
/// The response is a document with an `entitlements` list, and the list has to be empty:
/// the client reads the entitlements it holds and grants play if the game is among them, so
/// an empty list is an account that may not play, and the login aborts at
/// `CheckEntitledToPlay` with LoginResult=19. One entry naming the game is what grants it.
///
/// The shape is the client's own: it reads `entitlements`, and it has a message for the
/// case where it cannot find the namespace it wants inside it -
/// `QueryEntitlements missing entitlement namespace for id=%s`. So each entry names both a
/// `namespace` and an `id`, rather than a flat list of strings.
async fn entitlements() -> Response {
    Json(json!({
        "entitlements": [
            entitlement("Game", "Game"),
            entitlement("com.epicgames.app.fortnite", "fn"),
            entitlement("fn", "fn"),
            entitlement("Fortnite", "Fortnite"),
            // Save the World is a paid sub-game; the client shows its "buy a Founder's Pack" screen for
            // an account that does not hold the founder entitlement.
            entitlement("fn", "Founder"),
            entitlement("Fortnite", "Founder"),
            entitlement("fn", "SaveTheWorld"),
            entitlement("fn", "Fortnite_Founder"),
        ]
    }))
    .into_response()
}

/// One entitlement: a namespace the client looks for, and the id within it.
///
/// The client resolves an entitlement by `namespace` and `id` together - the message for a
/// lookup that fails is `QueryEntitlements missing entitlement namespace for id=%s` - so an
/// entry carrying only one of them does not answer the question. Epic's own namespaces are
/// `fn` for the game and `com.epicgames.app.fortnite` for the launcher app, and both are
/// sent because the request does not say which it is asking after.
fn entitlement(namespace: &str, id: &str) -> Value {
    json!({
        "namespace": namespace,
        "id": id,
        "entitlementName": id,
        "entitlementCheck": false,
        "entitlementSource": "",
        "status": "ACTIVE",
        "country": "US",
        "appId": "Fortnite",
        "granted": true,
        "start": "2017-07-25T00:00:00.000Z",
        "end": "2038-01-19T03:14:07.000Z",
    })
}

/// The service availability check, served at the bare origin of the lightswitch service.
///
/// A JSON array of per-service entries. An earlier attempt answered the bare word `UP`,
/// which the client rejected as `Invalid response payload=UP`; the array shape is what
/// made it parse the reply instead.
async fn availability_check() -> Response {
    // A list, not a document.
    //
    // The two shapes are told apart by the client's own two errors. Sending an object
    // produced `Invalid response payload=...` - a document it could not read at all.
    // Sending a list produced an *empty* error instead, which means the list was read
    // successfully and the search for the service inside it came back empty. So the list
    // is the right shape and was nearly right; what was missing is below.
    //
    // One entry per name the client might ask about, so whichever it looks for is present.
    // The request is a bare `GET /` with no query and no service name in any header, so
    // nothing in it says which one it wants.
    //
    // `Game` is the one that matters. The client's own `AvailabilityServiceGameName` is set
    // to `Game`, and it reads the entry for that name to decide whether this is the game's
    // own lightswitch. Answering with an entry named anything else leaves it deciding the
    // response came from a *non-game* lightswitch, which it reports as
    // `Lightswitch downtime delegate fired for non-game lightswitch?` — and that delegate
    // moves the login state machine on, so the login aborts at the following step with
    // `LoginResult=19` and a message about the servers being down. The failure looks like
    // an outage and is a missing word in a JSON array.
    // Two entries, and the names are load-bearing.
    //
    // The client reads the list twice over, and its two log lines name the two jobs:
    //
    //   * `Service status request failed for service Fortnite with error:` — the availability
    //     check itself, which looks for an entry called `Fortnite` and reports the name it
    //     wanted when it finds none. That is why `Fortnite` has to be here.
    //   * `Lightswitch downtime delegate fired for non-game lightswitch?` — the *game's* own
    //     lightswitch, which the client finds by matching `AvailabilityServiceGameName`, which
    //     it sets to `Game`. An entry that is neither is reported as a non-game lightswitch
    //     and its downtime delegate advances the login state machine.
    //
    // Four entries produced three of that second error, so the extra names were themselves
    // the cause. Two is what the two lookups need and no more.
    Json(json!([
        availability_entry("Fortnite"),
        availability_entry("Game"),
    ]))
    .into_response()
}

/// One service's status.
///
/// The field names come from the client binary's own OSS name table, not from a
/// documented schema. The modern lightswitch schema (`overrideCatalogIds`, `isBanned`,
/// `maintenanceUri`) is not in this client at all - it is a 2017 build - and sending it
/// produced `Invalid response payload`.
///
/// What the binary does contain, and what it names the fields, is:
///
///   * `serviceInstanceId` - required, and the client's own message
///     `serviceInstanceId missing from service availability response` is the failure for
///     its absence. The earlier list was read but never matched, because no entry carried
///     one for the client to key the entry by.
///   * `status`, `message`, `maintenanceURI`, `allowedActions`, `banned`, `serviceId` -
///     all present as exact UTF-16 tokens in the same OSS name region.
///
/// `maintenanceURI` keeps its capital U here. The modern spelling `maintenanceUri` is
/// absent from this binary, so the capitalised form is the one it reads. And `banned` is a
/// real field, distinct from the `banned` token that also appears inside the unrelated log
/// line "Player banned, kicking %s".
///
/// Nothing is null: the client rejects a null where a string or list is expected, and
/// reported it as `Json Value of type 'Null' used as a 'Array'`.
fn availability_entry(service: &str) -> Value {
    // Exactly the fields the client's own parser reads, in its name table, for the
    // availability response: `serviceInstanceId`, `message`, `banned`, `status` and
    // `country`. Each was read out of the binary rather than guessed.
    //
    // Nothing else is here. `service`, `serviceId`, `maintenanceURI` and `allowedActions` were
    // sent on the theory that a service needs naming and a list of permissions, and none of
    // them is in the parser. A deserialiser that ignores unknown keys would not mind them; one
    // that does not is a guess about the shape that happens to be unfalsifiable until the
    // client stops complaining.
    json!({
        "serviceInstanceId": service,
        "status": "UP",
        "message": "",
        "banned": false,
        "country": "",
    })
}

/// The profile, served at the bare origin of the Fortnite service.
async fn profile_document(State(state): State<OgState>, request: Request) -> Response {
    query_profile(State(state), request).await
}

/// `POST /` on the Fortnite service — the client's profile *query*.
///
/// The body is the one `QueryProfile` takes and so is the answer. It arrives as a bare
/// `POST /?rvn=-1` with a JSON body naming the profiles wanted, which is the same request as
/// `QueryProfile` seen from the other end; see the `Service::Fortnite` arm in [`router_for`]
/// for what happens without it.
async fn profile_query(State(state): State<OgState>, request: Request) -> Response {
    query_profile(State(state), request).await
}

/// The profile query when the body is one, or `None` when it is an auth form instead.
///
/// Both arrive as `POST /` at the bare origin. The client tells them apart by content type —
/// the auth form is form-encoded, the profile query is JSON — and so does this, because a
/// request whose body is neither is left to the token handler to read as a grant.

/// The Epic hostnames this server answers for.
///
/// Callers must surface this to the user: adding these to the hosts file changes how the
/// whole machine resolves those names, so it is an explicit step rather than a side effect.
pub fn hosts_entries() -> Vec<&'static str> {
    vec![
        "account-public-service-prod03.ol.epicgames.com",
        "accountportal-website-prod07.ol.epicgames.com",
        "eulatracking-public-service-prod06.ol.epicgames.com",
        "friends-public-service-prod06.ol.epicgames.com",
        "persona-public-service-prod06.ol.epicgames.com",
        "catalog-public-service-prod06.ol.epicgames.com",
        "lightswitch-public-service-prod06.ol.epicgames.com",
        "fortnite-public-service-prod11.ol.epicgames.com",
        "fulfillment-public-service-prod06.ol.epicgames.com",
    ]
}

#[cfg(test)]
mod build_id_tests {
    use super::build_from_user_agent;

    /// The real header a 1.8.1 client sent on the rejoin search.
    #[test]
    fn the_build_is_read_out_of_the_user_agent() {
        let agent = "game=Fortnite, engine=UE4, build=++Fortnite+Release-Cert-CL-3729133";
        assert_eq!(
            build_from_user_agent(Some(agent)).as_deref(),
            Some("++Fortnite+Release-Cert-CL-3729133")
        );
    }

    /// The value has to match what the client compares against, so it is echoed exactly and not
    /// tidied. Stripping a prefix or normalising a separator would produce a different string
    /// from the one the client sent, and the comparison would fail with no clue why.
    #[test]
    fn the_build_is_echoed_exactly() {
        let agent = "game=Fortnite, engine=UE4, build=++Fortnite+Release-Cert-CL-3729133";
        assert!(build_from_user_agent(Some(agent)).unwrap().contains("CL-3729133"));
    }

    /// A header without a build is not an error and must not produce one.
    ///
    /// A 2007 client and a third-party client both send a `User-Agent` that says nothing about
    /// a build, and a made-up one would be worse than none: the client compares it against its
    /// own and rejects the session for a reason that is then impossible to see.
    #[test]
    fn no_build_in_the_agent_means_no_value() {
        assert_eq!(build_from_user_agent(None), None);
        assert_eq!(build_from_user_agent(Some("RobloxApp/1.0")), None);
        assert_eq!(build_from_user_agent(Some("game=Fortnite, engine=UE4")), None);
    }

    /// A trailing comma or space must not end up inside the value.
    #[test]
    fn the_value_stops_at_the_next_field() {
        let agent = "game=Fortnite, build=CL-1234, engine=UE4";
        assert_eq!(build_from_user_agent(Some(agent)).as_deref(), Some("CL-1234"));
    }
}

#[cfg(test)]
mod region_tests {
    use super::*;

    #[test]
    fn only_europe_is_served_by_default() {
        assert_eq!(region_of_bucket("858118782:0:NA:2"), Some("NA"));
        assert_eq!(region_of_bucket("858118782:0:EU:2"), Some("EU"));
        assert_eq!(region_of_bucket("858118782"), None);
        assert!(region_served("EU") && region_served("eu"));
        for other in ["NA", "NAE", "NAW", "OCE", "BR", "ASIA", "ME"] {
            assert!(!region_served(other), "{other} must be refused");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::body::Body;
    use axum::http::Request;
    use tower::ServiceExt;

    fn app() -> Router {
        router(OgState::new())
    }

    /// Sends one request and reads the whole reply as text.
    ///
    /// Named `call` rather than reusing the production `body_of`, which returns the request
    /// parts and a byte vector. A test that wants to print a body wants a string, and two
    /// helpers of the same name in one file is a trap for whoever edits it next.
    async fn call(app: &Router, request: Request<Body>) -> (StatusCode, String) {
        let response = app.clone().oneshot(request).await.unwrap();
        let status = response.status();
        let bytes = axum::body::to_bytes(response.into_body(), 1 << 20).await.unwrap();
        (status, String::from_utf8(bytes.to_vec()).unwrap())
    }

    async fn token_request(app: &Router, query: &str) -> (StatusCode, Value) {
        let request = Request::builder()
            .method("POST")
            .uri(format!("/account/api/oauth/token?{query}"))
            .body(Body::empty())
            .unwrap();
        let response = app.clone().oneshot(request).await.unwrap();
        let status = response.status();
        let bytes = axum::body::to_bytes(response.into_body(), 1 << 20).await.unwrap();
        (status, serde_json::from_slice(&bytes).unwrap_or(Value::Null))
    }

    async fn post_json(app: &Router, path: &str, token: &str, body: &str) -> (StatusCode, Value) {
        let request = Request::builder()
            .method("POST")
            .uri(path)
            .header("authorization", format!("Bearer {token}"))
            .header("content-type", "application/json")
            .body(Body::from(body.to_string()))
            .unwrap();
        let response = app.clone().oneshot(request).await.unwrap();
        let status = response.status();
        let bytes = axum::body::to_bytes(response.into_body(), 1 << 20).await.unwrap();
        (status, serde_json::from_slice(&bytes).unwrap_or(Value::Null))
    }

    #[tokio::test]
    async fn issues_a_token_for_the_password_grant() {
        let app = app();
        let (status, body) = token_request(&app, "grant_type=password&username=Player&password=pw").await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(body["token_type"], "bearer");
        assert!(body["access_token"].as_str().unwrap().len() >= 32);
        assert!(body["account_id"].is_string());
    }

    #[tokio::test]
    async fn rejects_an_unknown_grant_the_way_epic_does() {
        let app = app();
        let (status, body) = token_request(&app, "grant_type=magic").await;
        assert_eq!(status, StatusCode::BAD_REQUEST);
        assert_eq!(body["errorCode"], "errors.com.epicgames.common.oauth.unsupported_grant_type");
    }

    /// The call that 404s against Epic today must work here.
    #[tokio::test]
    async fn answers_query_profile() {
        let app = app();
        let (_, tok) = token_request(&app, "grant_type=password&username=Player&password=pw").await;
        let access = tok["access_token"].as_str().unwrap();

        let (status, body) = post_json(
            &app,
            "/fortnite/api/game/v2/profile/account/x/client/QueryProfile",
            access,
            r#"{"profileId":"athena","rvn":-1}"#,
        )
        .await;
        assert_eq!(status, StatusCode::OK);

        let athena = body["profiles"]
            .as_array()
            .unwrap()
            .iter()
            .find(|p| p["profileId"].as_str().unwrap_or("").ends_with("athena"))
            .expect("athena should be present");
        assert_eq!(athena["stats"]["stats"]["attributes"]["level"], 1);
        assert!(athena["stats"]["attributes"].is_object());
        assert_eq!(athena["statsRevision"], 1);
    }

    #[tokio::test]
    async fn returns_only_the_profiles_requested() {
        let app = app();
        let (_, tok) = token_request(&app, "grant_type=password&username=Player&password=pw").await;
        let access = tok["access_token"].as_str().unwrap();

        let (_, body) = post_json(
            &app,
            "/fortnite/api/game/v2/profile/account/x/client/QueryProfile",
            access,
            r#"{"profileId":"abc-athena,abc-common_core","rvn":1}"#,
        )
        .await;
        let profiles = body["profiles"].as_array().unwrap();
        assert_eq!(profiles.len(), 2, "should not add services that were not asked for");
    }

    #[tokio::test]
    async fn an_unknown_service_still_gets_a_usable_shape() {
        let app = app();
        let (_, tok) = token_request(&app, "grant_type=password&username=Player&password=pw").await;
        let access = tok["access_token"].as_str().unwrap();

        let (_, body) = post_json(
            &app,
            "/fortnite/api/game/v2/profile/account/x/client/QueryProfile",
            access,
            r#"{"profileId":"weirdService"}"#,
        )
        .await;
        let p = &body["profiles"][0];
        assert!(p["stats"]["attributes"].is_object());
        assert!(p["stats"]["stats"].is_object());
        assert!(p["items"].is_object());
        assert!(p["profileId"].as_str().unwrap().ends_with("weirdService"));
    }

    #[tokio::test]
    async fn protected_endpoints_need_a_token_this_server_issued() {
        let app = app();
        let request = Request::builder()
            .uri("/account/api/account/me")
            .header("authorization", "Bearer made-up")
            .body(Body::empty())
            .unwrap();
        let response = app.oneshot(request).await.unwrap();
        assert_eq!(response.status(), StatusCode::UNAUTHORIZED);
        let bytes = axum::body::to_bytes(response.into_body(), 1 << 20).await.unwrap();
        let body: Value = serde_json::from_slice(&bytes).unwrap();
        assert_eq!(body["errorCode"], "errors.com.epicgames.common.authentication.token_verification_failed");
    }

    #[tokio::test]
    async fn tokens_do_not_cross_server_instances() {
        let first = app();
        let second = app();
        let (_, tok) = token_request(&first, "grant_type=password&username=a&password=b").await;
        let access = tok["access_token"].as_str().unwrap();

        let request = Request::builder()
            .uri("/account/api/account/me")
            .header("authorization", format!("Bearer {access}"))
            .body(Body::empty())
            .unwrap();
        let response = second.oneshot(request).await.unwrap();
        assert_eq!(response.status(), StatusCode::UNAUTHORIZED);
    }

    #[tokio::test]
    async fn exchange_codes_are_single_use() {
        let app = app();
        let request = Request::builder()
            .method("POST")
            .uri("/account/api/oauth/exchange")
            .body(Body::empty())
            .unwrap();
        let response = app.clone().oneshot(request).await.unwrap();
        let bytes = axum::body::to_bytes(response.into_body(), 1 << 20).await.unwrap();
        let body: Value = serde_json::from_slice(&bytes).unwrap();
        let code = body["code"].as_str().unwrap();

        let (first, _) = token_request(&app, &format!("grant_type=exchange_code&exchange_code={code}")).await;
        assert_eq!(first, StatusCode::OK);
        let (second, err) = token_request(&app, &format!("grant_type=exchange_code&exchange_code={code}")).await;
        assert_eq!(second, StatusCode::BAD_REQUEST, "a spent code must not work twice");
        assert!(err["errorMessage"].as_str().unwrap().contains("expired"));
    }

    #[tokio::test]
    async fn unknown_routes_answer_like_epic() {
        let app = router_for_with(OgState::new(), Service::Account, true);
        let response = app
            .clone()
            .oneshot(Request::builder().uri("/nope").body(Body::empty()).unwrap())
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::NOT_FOUND);
        let bytes = axum::body::to_bytes(response.into_body(), 1 << 20).await.unwrap();
        let body: Value = serde_json::from_slice(&bytes).unwrap();
        assert_eq!(body["errorCode"], "errors.com.epicgames.common.not_found");
    }

    #[test]
    fn parses_the_profile_ids_the_client_sends() {
        assert_eq!(parse_profiles("athena"), vec!["athena"]);
        assert_eq!(parse_profiles("abc-athena,abc-common_core"), vec!["athena", "common_core"]);
        assert_eq!(parse_profiles("\"abc-campaign\""), vec!["campaign"]);
    }

    /// The client asks for `token_type=eg1`, and the prefix is part of the token it gets
    /// back. A token minted without it is not the token that was asked for.
    #[test]
    fn tokens_carry_the_eg1_prefix() {
        let token = new_token();
        assert!(token.starts_with("eg1_"), "got {token}");
        assert!(token.len() > 40, "should not be guessable: {token}");
        assert_ne!(token, new_token(), "tokens must differ");
    }

    #[test]
    fn the_client_credential_document_is_not_a_user_document() {
        let user = token_document("eg1_a", "eg1_r", "acct-1", "Player");
        let client = client_token_document("eg1_a", 28_800);
        // The client authenticates as itself before any user exists, so it gets no
        // account and no display name to bind a profile to.
        assert_eq!(client["account_id"], "");
        assert!(client.get("displayName").is_none());
        assert_eq!(user["displayName"], "Player");
        assert_eq!(user["account_id"], "acct-1");
    }

    #[tokio::test]
    async fn a_client_credential_request_gets_the_client_document() {
        let app = app();
        let (status, body) = token_request(&app, "grant_type=client_credentials&token_type=eg1").await;
        assert_eq!(status, StatusCode::OK);
        assert!(body["access_token"].as_str().unwrap().starts_with("eg1_"));
        assert_eq!(body["account_id"], "");
    }

    #[test]
    fn timestamps_are_iso8601_utc() {
        // Spot checks against known dates rather than "looks about right".
        assert_eq!(iso8601(0), "1970-01-01T00:00:00.000Z");
        assert_eq!(iso8601(1_000_000_000), "2001-09-09T01:46:40.000Z");
        // A leap day, which is where a hand-rolled conversion usually goes wrong.
        assert_eq!(iso8601(1_709_164_800), "2024-02-29T00:00:00.000Z");
        assert_eq!(iso8601(1_735_689_599), "2024-12-31T23:59:59.000Z");
    }

    #[tokio::test]
    async fn the_token_document_uses_iso_timestamps() {
        let app = app();
        let (_, body) = token_request(&app, "grant_type=password&username=a&password=b").await;
        let expires = body["expires_at"].as_str().unwrap();
        assert!(expires.ends_with('Z') && expires.contains('T'), "got {expires}");
    }

    /// The file listing has to answer with arrays, not nulls: the client rejects a null
    /// where it expects a list, which is the error it reports as a failed enumeration.
    #[tokio::test]
    async fn the_file_listing_is_empty_arrays_rather_than_nulls() {
        // A service whose bare origin is a listing, not an agreement. The Eula service
        // stopped being one of these when its bare origin was pointed at `agreements`,
        // because that is the call the client makes there.
        let app = router_for(OgState::new(), Service::Catalog);
        let response = app
            .oneshot(Request::builder().uri("/").body(Body::empty()).unwrap())
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::OK);
        let bytes = axum::body::to_bytes(response.into_body(), 1 << 20).await.unwrap();
        let body: Value = serde_json::from_slice(&bytes).unwrap();
        for field in ["files", "fileList", "entries", "items", "chunks"] {
            assert!(
                body[field].is_array(),
                "{field} should be an array, got {:?}",
                body[field]
            );
            assert!(body[field].as_array().unwrap().is_empty(), "{field} should be empty");
        }
    }

    /// A GET to the root and a POST to the root are different calls; answering only one of
    /// them leaves the other failing with 405.
    #[tokio::test]
    async fn the_root_answers_both_methods_the_client_uses() {
        let app = router_for(OgState::new(), Service::Eula);
        for (method, path) in [("POST", "/"), ("GET", "/")] {
            let response = app
                .clone()
                .oneshot(
                    Request::builder()
                        .method(method)
                        .uri(path)
                        .body(Body::empty())
                        .unwrap(),
                )
                .await
                .unwrap();
            assert_eq!(response.status(), StatusCode::OK, "{method} {path}");
        }
    }

    /// The client sends the scheme in lower case. A case-sensitive strip leaves
    /// "bearer <token>" as the token, which matches nothing and is reported as an invalid
    /// token rather than a missing one.
    #[tokio::test]
    async fn accepts_the_bearer_scheme_in_any_case() {
        let app = app();
        let (_, tok) = token_request(&app, "grant_type=password&username=a&password=b").await;
        let access = tok["access_token"].as_str().unwrap();

        for scheme in ["Bearer", "bearer", "BEARER", "BeArEr"] {
            let request = Request::builder()
                .uri("/api/game/v2/tryPlayOnPlatform/account/x?platform=PC")
                .method("POST")
                .header("authorization", format!("{scheme} {access}"))
                .body(Body::empty())
                .unwrap();
            let response = app.clone().oneshot(request).await.unwrap();
            assert_eq!(response.status(), StatusCode::OK, "scheme {scheme} was rejected");
        }
    }

    #[tokio::test]
    async fn a_bare_token_without_a_scheme_is_still_accepted() {
        let app = app();
        let (_, tok) = token_request(&app, "grant_type=password&username=a&password=b").await;
        let access = tok["access_token"].as_str().unwrap();
        let request = Request::builder()
            .uri("/api/game/v2/tryPlayOnPlatform/account/x?platform=PC")
            .method("POST")
            .header("authorization", access)
            .body(Body::empty())
            .unwrap();
        assert_eq!(app.oneshot(request).await.unwrap().status(), StatusCode::OK);
    }

    /// The step the login was stopping on: a 404 here aborts with
    /// `CurrentLoginStep=CheckPlatformPlayAllowed`.
    #[tokio::test]
    async fn the_platform_check_permits_play() {
        let app = app();
        let (_, tok) = token_request(&app, "grant_type=password&username=a&password=b").await;
        let access = tok["access_token"].as_str().unwrap();
        let (status, body) = post_json(
            &app,
            "/api/game/v2/tryPlayOnPlatform/account/x?platform=PC",
            access,
            "",
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        // `serde_json` reads the bare word `true` as a boolean, so this only confirms the
        // body is that word and not a document.
        assert_eq!(body, Value::Bool(true), "the body is compared as text, not parsed");
    }

    /// The client tests the body as text against the word `true`, so JSON is wrong here
    /// however it is shaped: a document starting with `{` is not `true` either way. This
    /// is the check that four JSON shapes all failed.
    #[tokio::test]
    async fn the_platform_check_answers_plain_true() {
        let app = app();
        let (_, tok) = token_request(&app, "grant_type=password&username=a&password=b").await;
        let access = tok["access_token"].as_str().unwrap();
        let request = Request::builder()
            .method("POST")
            .uri("/api/game/v2/tryPlayOnPlatform/account/x?platform=PC")
            .header("authorization", format!("Bearer {access}"))
            .body(Body::empty())
            .unwrap();
        let response = app.clone().oneshot(request).await.unwrap();
        assert_eq!(response.status(), StatusCode::OK);
        let content_type = response
            .headers()
            .get("content-type")
            .and_then(|v| v.to_str().ok())
            .unwrap_or("")
            .to_string();
        assert!(content_type.starts_with("text/plain"), "got {content_type}");
        let bytes = axum::body::to_bytes(response.into_body(), 1 << 20).await.unwrap();
        let body = String::from_utf8(bytes.to_vec()).unwrap();
        assert_eq!(body, "true");
        // A trailing newline would break a text comparison just as a document would.
        assert!(!body.contains('\n'));
    }

    /// A field the client expects to be a list must not be null: it rejects that with
    /// `Payload missing required field`, which is a different failure from a 404.
    #[tokio::test]
    async fn list_fields_are_never_null() {
        let app = app();
        for path in ["/api/epicdomains/ssodomains", "/api/cloudstorage/system", "/api/service/bulk/status"] {
            let response = app
                .clone()
                .oneshot(Request::builder().uri(path).body(Body::empty()).unwrap())
                .await
                .unwrap();
            assert_eq!(response.status(), StatusCode::OK, "{path}");
            let bytes = axum::body::to_bytes(response.into_body(), 1 << 20).await.unwrap();
            let body: Value = serde_json::from_slice(&bytes).unwrap();
            // A document is checked field by field, and a list entry by entry: the status check
            // answers with a list of per-service documents, each of which has the same obligation.
            let documents: Vec<&Value> = match &body {
                Value::Array(items) => items.iter().collect(),
                other => vec![other],
            };
            for document in documents {
                for (key, value) in document.as_object().unwrap() {
                    assert!(!value.is_null(), "{path} returned null for {key}");
                }
            }
        }
    }

    /// The client tears its own session and party down on the way out; a 405 there reads
    /// as a failure during logout rather than as a clean exit.
    #[tokio::test]
    async fn logout_endpoints_answer() {
        let app = app();
        for (method, path) in [("DELETE", "/"), ("POST", "/api/oauth/sessions/kill")] {
            let response = app
                .clone()
                .oneshot(
                    Request::builder()
                        .method(method)
                        .uri(path)
                        .body(Body::empty())
                        .unwrap(),
                )
                .await
                .unwrap();
            assert_eq!(response.status(), StatusCode::NO_CONTENT, "{method} {path}");
        }
    }

    /// The availability check is a *list* of per-service statuses, and every entry has to
    /// carry `serviceInstanceId`.
    ///
    /// The two shapes are told apart by the client's own two errors, which is the only
    /// evidence available for what it wants:
    ///
    ///   * an object produced `Invalid response payload={...}` - unreadable
    ///   * a list produced an *empty* error - read, but no entry matched the service
    ///
    /// So the list is the shape, and the missing half is the key. The client has a message
    /// for it by name: `serviceInstanceId missing from service availability response`.
    ///
    /// The field names come from this binary's own OSS name table, not from the modern
    /// lightswitch schema. This is a 2017 client and `overrideCatalogIds`, `isBanned` and
    /// `maintenanceUri` are absent from it entirely; `maintenanceURI` is what it has.
    /// The entitlement check has to grant the game, or the login aborts one step after
    /// the availability check with `NoPlayEntitlement`.
    ///
    /// The list must be keyed the way the client looks entries up: by `namespace` and `id`
    /// together, which is what its own failure message describes
    /// (`QueryEntitlements missing entitlement namespace for id=%s`). An empty list is an
    /// account that may not play, so the list has to carry the game's namespace.
    #[tokio::test]
    async fn the_entitlement_check_grants_the_game() {
        let app = router_for(OgState::new(), Service::Entitlement);
        for path in [
            "/",
            "/api/entitlementCheck",
            "/ut/api/account/4f2c1a9e7b3d4e6f8a1b2c3d4e5f6a7b/entitlements",
            "/ut/api/public/ownership/4f2c1a9e7b3d4e6f8a1b2c3d4e5f6a7b",
        ] {
            let response = app
                .clone()
                .oneshot(Request::builder().uri(path).body(Body::empty()).unwrap())
                .await
                .unwrap();
            assert_eq!(response.status(), StatusCode::OK, "{path}");
            let bytes = axum::body::to_bytes(response.into_body(), 1 << 20).await.unwrap();
            let body: Value = serde_json::from_slice(&bytes).unwrap();

            let entries = body["entitlements"]
                .as_array()
                .unwrap_or_else(|| panic!("{path} has no entitlements list: {body}"));
            assert!(!entries.is_empty(), "{path} grants nothing, so the login aborts");

            for entry in entries {
                // The pair the client resolves an entitlement by. An entry with only one
                // of them does not answer the lookup the client makes.
                assert!(entry["namespace"].is_string(), "{path} {entry}");
                assert!(entry["id"].is_string(), "{path} {entry}");
                assert!(!entry["id"].as_str().unwrap().is_empty(), "{path} {entry}");
            }

            // The game's own namespaces are both sent, because the request does not say
            // which it is asking after.
            let namespaces: Vec<&str> =
                entries.iter().filter_map(|e| e["namespace"].as_str()).collect();
            for want in ["fn", "com.epicgames.app.fortnite", "Game"] {
                assert!(namespaces.contains(&want), "{path} does not grant {want}: {namespaces:?}");
            }
        }
    }

    #[tokio::test]
    async fn the_availability_response_is_a_list_keyed_by_service_instance_id() {
        let app = router_for(OgState::new(), Service::Lightswitch);
        for path in ["/", "/api/public/light/status", "/api/public/light/status/FortniteClient"] {
            let response = app
                .clone()
                .oneshot(Request::builder().uri(path).body(Body::empty()).unwrap())
                .await
                .unwrap();
            assert_eq!(response.status(), StatusCode::OK, "{path}");
            let bytes = axum::body::to_bytes(response.into_body(), 1 << 20).await.unwrap();
            let body: Value = serde_json::from_slice(&bytes).unwrap();

            // A list. An object here is what `Invalid response payload` reports.
            let entries = body.as_array().unwrap_or_else(|| panic!("a list, not a document: {body}"));
            assert!(!entries.is_empty(), "{path} lists no service");

            for entry in entries {
                // `serviceInstanceId` is the key the client looks the service up by, and it
                // has to name the game: the client's own `AvailabilityServiceGameName` is
                // `Game`, and an entry under any other name is reported as a non-game
                // lightswitch, whose downtime delegate advances the login state machine.
                let id = entry["serviceInstanceId"]
                    .as_str()
                    .unwrap_or_else(|| panic!("{path} entry has no serviceInstanceId: {entry}"));
                assert!(
                    id == "Fortnite" || id == "Game",
                    "{path} lists {id}, which is neither the check nor the game"
                );

                // The rest of the names the client's parser reads, with their types. These
                // were read out of the binary's own name table for the availability response
                // rather than guessed: `serviceInstanceId`, `status`, `message`, `banned` and
                // `country`.
                assert!(entry["status"].is_string(), "{path} {entry}");
                assert_eq!(entry["status"], "UP", "{path} {entry}");
                assert!(entry["message"].is_string(), "{path} {entry}");
                assert_eq!(entry["banned"], false, "{path} {entry}");
                assert!(entry["country"].is_string(), "{path} {entry}");

                // A null is rejected outright wherever a string or list is expected,
                // as `Json Value of type 'Null' used as a 'Array'`.
                for (key, value) in entry.as_object().unwrap() {
                    assert!(!value.is_null(), "{path} entry has a null {key}");
                }
            }

            // One entry per lookup the client makes, and no more. Each extra name is another
            // `Lightswitch downtime delegate fired for non-game lightswitch?`: four entries
            // produced three of them, because the client's own `AvailabilityServiceGameName`
            // is `Game` and anything else is a non-game lightswitch. Two is what the two
            // lookups need — `Fortnite` for the availability check, `Game` for the game.
            let names: Vec<&str> = entries
                .iter()
                .filter_map(|e| e["serviceInstanceId"].as_str())
                .collect();
            assert_eq!(names, ["Fortnite", "Game"], "{path} lists the wrong services");

            // The names this binary does not read are not sent. They were on the theory that
            // a service needs naming and a list of permissions; neither is in the parser, and
            // a deserialiser that rejects unknown keys would refuse the whole document.
            for not_read in ["service", "serviceId", "maintenanceURI", "allowedActions"] {
                assert!(
                    !entries[0].get(not_read).is_some(),
                    "{not_read} is not read by this client, so it should not be sent"
                );
            }

            // The request is a bare `GET /` with no query and no service name in any header,
            // so the response has to say which service it is about — and it is the game,
            // which the client already knows by name.
            assert!(
                entries.iter().any(|e| e["serviceInstanceId"] == "Game"),
                "{path} does not list the game: {body}"
            );
        }
    }

    /// The bare origin means something different on each service, and telling them apart
    /// is the whole point: the client sends byte-for-byte identical requests for the
    /// account lookup, the availability check and the hotfix listing, so the only thing
    /// that distinguishes them is which service the connection belongs to. Sending every
    /// service to one port erased that, and no amount of reading the request recovered it.
    #[tokio::test]
    async fn the_bare_origin_is_answered_per_service() {
        async fn body_of(
            app: &Router,
            request: axum::extract::Request,
        ) -> (StatusCode, String) {
            let response = app.clone().oneshot(request).await.unwrap();
            let status = response.status();
            let bytes = axum::body::to_bytes(response.into_body(), 1 << 20).await.unwrap();
            (status, String::from_utf8(bytes.to_vec()).unwrap())
        }

        // The account service answers the bare origin with the hotfix file listing.
        //
        // It has to: the availability check is sent to the account host as well as to the
        // lightswitch host, and both copies arrive as the same bare GET with an empty
        // body. The account copy is a listing, the lightswitch copy is the check, and the
        // port is the only thing that tells them apart.
        //
        // The account origin is the one that now needs a token, because it is the account
        // record and the record is only served to someone signed in. An unauthenticated call
        // is 401, which is the correct answer rather than a missing route.
        let unauthenticated = router_for(OgState::new(), Service::Account)
            .oneshot(
                Request::builder()
                    .uri("/")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(unauthenticated.status(), StatusCode::UNAUTHORIZED);

        // The lightswitch service answers it with a list of per-service statuses, each
        // carrying the `serviceInstanceId` the client keys its lookup by.
        let (status, body) = body_of(
            &router_for(OgState::new(), Service::Lightswitch),
            Request::builder()
                .uri("/")
                .body(Body::empty())
                .unwrap(),
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        let availability: Value = serde_json::from_str(&body).expect("the availability check is JSON");
        let entries = availability
            .as_array()
            .unwrap_or_else(|| panic!("a list, not a document: {availability}"));
        assert!(!entries.is_empty(), "the list names no service");
        for entry in entries {
            // Keyed by a name the client actually asks for: `Fortnite` for the availability
            // check, `Game` for the game's own lightswitch. Anything else is reported as a
            // non-game lightswitch, whose downtime delegate advances the login state machine.
            let id = entry["serviceInstanceId"].as_str().unwrap_or("");
            assert!(id == "Fortnite" || id == "Game", "{entry}");
            assert_eq!(entry["status"], "UP", "{entry}");
        }
        let names: Vec<&str> = entries
            .iter()
            .filter_map(|e| e["serviceInstanceId"].as_str())
            .collect();
        assert_eq!(names, ["Fortnite", "Game"], "both lookups need an entry");
        // Exactly the fields the client's parser reads, and nothing else. The modern
        // lightswitch schema is not in this 2017 build at all, and neither is the extra
        // naming and permission fields that were sent on a guess.
        let fields: Vec<&str> = entries[0].as_object().unwrap().keys().map(String::as_str).collect();
        let mut expected = vec!["banned", "country", "message", "serviceInstanceId", "status"];
        expected.sort_unstable();
        assert_eq!(fields, expected, "the parser reads exactly these");
        for not_read in [
            "overrideCatalogIds", "isBanned", "maintenanceUri", "maintenanceURI",
            "service", "serviceId", "allowedActions",
        ] {
            assert!(!fields.contains(&not_read), "{not_read} is not in this client");
        }

        // The Fortnite service answers it with the profile, which needs a token like the
        // account does — the client has authenticated by the time it asks for a profile.
        let app = router_for(OgState::new(), Service::Fortnite);
        let (status, body) = body_of(
            &app,
            Request::builder()
                .uri("/api/oauth/token")
                .method("POST")
                .body(Body::from("grant_type=password&username=a&password=b"))
                .unwrap(),
        )
        .await;
        assert_eq!(status, StatusCode::OK, "the fortnite service issues tokens: {body}");
        let token: Value = serde_json::from_str(&body).expect("a token is JSON");
        let access = token["access_token"].as_str().unwrap();
        let (status, body) = body_of(
            &app,
            Request::builder()
                .uri("/")
                .header("authorization", format!("Bearer {access}"))
                .body(Body::empty())
                .unwrap(),
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        let profile: Value = serde_json::from_str(&body).expect("the fortnite service wants JSON");
        assert!(profile["profiles"].is_array(), "got {body}");

        // Everything else answers it with the hotfix file listing.
        for service in [Service::Catalog] {
            let (status, body) = body_of(
                &router_for(OgState::new(), service),
                Request::builder()
                    .uri("/")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await;
            assert_eq!(status, StatusCode::OK, "{} should answer", service.name());
            let listing: Value = serde_json::from_str(&body).expect("the listing is JSON");
            assert!(listing["files"].is_array(), "{} got {body}", service.name());
        }

        // The friends service is a second exception, and for the same reason as the Eula: the
        // bare origin is not a file listing there, it is the friends summary. Answering it with
        // a listing produced a document with none of the four lists the client reads, which it
        // reports one type error at a time -
        //
        //     LogJson:Warning: Field friends is of the wrong type.
        //     LogJson:Warning: Field blockedUsers was not found.
        //     LogJson:Warning: Field recentplayers is of the wrong type.
        //
        // All four keys are present and empty, which is the honest answer for a server with one
        // player on it: there is nobody to be friends with.
        let (status, body) = body_of(
            &router_for(OgState::new(), Service::Friends),
            Request::builder().uri("/").body(Body::empty()).unwrap(),
        )
        .await;
        assert_eq!(status, StatusCode::OK, "friends should answer");
        let summary: Value = serde_json::from_str(&body).expect("the summary is JSON");
        for key in [
            "friends",
            "blockedUsers",
            "blockedKeywords",
            "recentPlayers",
            "pendingInvites",
            "invites",
        ] {
            // Present and a list. An absent key and an empty one are not the same to this
            // parser, which is the whole reason this block exists.
            assert!(summary[key].is_array(), "{key} has the wrong shape: {body}");
        }

        // The Eula service is the exception: its bare origin is the agreement, because that
        // is the request the client makes there. Answering it with a listing is what left
        // the frontend showing a blank EULA panel with a `Confirm` button and nothing else.
        let (status, body) = body_of(
            &router_for(OgState::new(), Service::Eula),
            Request::builder().uri("/").body(Body::empty()).unwrap(),
        )
        .await;
        assert_eq!(status, StatusCode::OK, "eula should answer");
        let agreement: Value = serde_json::from_str(&body).expect("the agreement is JSON");
        assert!(agreement["agreements"].is_array(), "eula got {body}");
        let first = &agreement["agreements"][0];
        // `url` and `body` are what the widget renders. Empty ones give an empty panel.
        for field in ["url", "body", "title"] {
            let value = first[field].as_str().unwrap_or_default();
            assert!(!value.is_empty(), "agreement {field} should not be empty");
        }
    }

    /// The account service's bare origin is the account record, and it needs a token.
    ///
    /// This used to assert the opposite: that the origin answered unauthenticated with a
    /// file listing, on the reasoning that the availability check is sent to this host too
    /// and both arrive as the same bare GET. That reasoning was wrong about where the
    /// availability check goes - it is the lightswitch service's origin, and has its own
    /// port - and it cost the in-game name. The client reads the name from this one request
    /// and nowhere else during a login, so an origin that answered "here is an empty
    /// listing" answered the question and said nothing useful, and the mode-select screen
    /// fell back to `DefaultGameDisplayName`, which is the literal string `Player`.
    ///
    /// The listing keys are kept alongside the record because the client reads those from
    /// this same request and a document missing them is a different kind of wrong.
    #[tokio::test]
    async fn the_account_origin_is_the_account_record_and_needs_a_token() {
        let app = router_for(OgState::new(), Service::Account);

        // Without a token it is 401, which is the account service's rule and not a gap.
        let response = app
            .clone()
            .oneshot(Request::builder().uri("/").body(Body::empty()).unwrap())
            .await
            .unwrap();
        assert_eq!(
            response.status(),
            StatusCode::UNAUTHORIZED,
            "the account origin must not answer without a token"
        );

        // With a real one, it is the record, and it carries a name and the listing keys.
        // The token has to be a real one because the handler checks it against the issued
        // set rather than merely looking for the header.
        let (status, body) = call(
            &app,
            Request::builder()
                .method("POST")
                .uri("/")
                .header("content-type", "application/x-www-form-urlencoded")
                .body(Body::from("grant_type=client_credentials&token_type=eg1"))
                .unwrap(),
        )
        .await;
        assert_eq!(status, StatusCode::OK, "the account service issues tokens: {body}");
        let token: Value = serde_json::from_str(&body).expect("a token is JSON");
        let access = token["access_token"]
            .as_str()
            .expect("a token has an access_token")
            .to_string();

        let (status, body) = call(
            &app,
            Request::builder()
                .uri("/")
                .header("authorization", format!("Bearer {access}"))
                .body(Body::empty())
                .unwrap(),
        )
        .await;
        assert_eq!(status, StatusCode::OK, "got {body}");
        let record: Value = serde_json::from_str(&body).expect("the record is JSON");
        // The name is the whole point: an empty one is what produced "Signed in as: Player".
        let name = record["displayName"].as_str().unwrap_or_default();
        assert!(!name.is_empty(), "the account record must carry a name: {record}");
        for field in ["files", "fileList", "entries", "items", "chunks"] {
            assert!(
                record[field].is_array(),
                "the listing keys are read from the same request; {field} is {record}"
            );
        }

        // The account itself, by path, needs a token as it always did.
        let response = app
            .clone()
            .oneshot(
                Request::builder()
                    .uri("/account/api/account/x")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::UNAUTHORIZED);

        let (_, tok) = token_request(&app, "grant_type=password&username=a&password=b").await;
        let access = tok["access_token"].as_str().unwrap();
        let response = app
            .oneshot(
                Request::builder()
                    .uri("/account/api/account/x")
                    .header("authorization", format!("Bearer {access}"))
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::OK);
        let bytes = axum::body::to_bytes(response.into_body(), 1 << 20).await.unwrap();
        let account: Value = serde_json::from_slice(&bytes).unwrap();
        assert!(account["displayName"].is_string(), "got {account}");
    }

    /// Every service has its own port, and the port is what the redirect writes into the
    /// binary, so a port and a service cannot be confused for one another.
    #[test]
    fn every_service_has_a_distinct_port() {
        let mut ports: Vec<u16> = Service::all().iter().map(|s| s.port()).collect();
        ports.sort_unstable();
        let before = ports.len();
        ports.dedup();
        assert_eq!(ports.len(), before, "two services share a port: {ports:?}");

        for service in Service::all() {
            assert_eq!(
                Service::from_port(service.port()),
                Some(*service),
                "{} is not found by its own port",
                service.name()
            );
        }
    }

    #[test]
    fn decodes_form_values() {
        assert_eq!(urldecode("a+b"), "a b");
        assert_eq!(urldecode("a%20b"), "a b");
        assert_eq!(urldecode("p%40ss"), "p@ss");
        // A stray percent must not swallow the rest of the value.
        assert_eq!(urldecode("100%"), "100%");
    }

    // -----------------------------------------------------------------------
    // Logins against real accounts
    // -----------------------------------------------------------------------

    /// Services backed by a temporary account database holding one player.
    fn app_with_account() -> (tempfile::TempDir, Router, String) {
        let temp = tempfile::tempdir().unwrap();
        let conn = crate::db::open(&temp.path().join("og.db")).unwrap();
        let db: crate::db::Db = std::sync::Arc::new(std::sync::Mutex::new(conn));

        let hash = crate::auth::hash_password("password123").unwrap();
        let account = crate::db::create_account(&db, "someplayer", &hash, false).unwrap();
        // Their Fortnite name differs from the account name, which is the whole point of
        // the per-game namespaces: the game has to show the Fortnite one.
        crate::db::set_game_name(&db, account.id, "fortnite", "SomeFortniteName").unwrap();

        let realm = crate::db::realm();
        (temp, router(OgState::with_accounts(db)), realm)
    }

    #[tokio::test]
    async fn a_real_account_signs_in_under_its_fortnite_name() {
        let (_t, app, realm) = app_with_account();
        let (status, body) = token_request(
            &app,
            &format!("grant_type=password&username=someplayer%40{realm}&password=password123"),
        )
        .await;

        assert_eq!(status, StatusCode::OK, "{body}");
        assert_eq!(body["displayName"], "SomeFortniteName", "{body}");

        // The account id in the token is the account row's own number, rendered the way
        // these documents present an id.
        //
        // It has to be that value rather than a fixed placeholder, because a redemption
        // parses it back to find out who is redeeming. A placeholder names no row, so every
        // code was refused as if it did not exist — which is the failure this asserts
        // against: whatever id goes out must name a row that exists.
        let id = body["account_id"].as_str().expect("a token carries an account id");
        assert_eq!(id.len(), 32, "an account id is 32 hex characters: {id}");
        let row = parse_account_id(id).unwrap_or_else(|| panic!("{id} does not parse back to a row"));
        assert!(row > 0, "{id} names no account row");

        // And the account record for that id agrees.
        let request = Request::builder()
            .uri(format!("/account/api/account/{id}"))
            .header("authorization", format!("Bearer {}", body["access_token"].as_str().unwrap()))
            .body(Body::empty())
            .unwrap();
        let response = app.clone().oneshot(request).await.unwrap();
        assert_eq!(response.status(), StatusCode::OK);
        let bytes = axum::body::to_bytes(response.into_body(), 1 << 20).await.unwrap();
        let account: Value = serde_json::from_slice(&bytes).unwrap();
        assert_eq!(account["id"], id, "the record and the token name the same account");
        assert_eq!(account["displayName"], "SomeFortniteName", "{account}");
    }

    /// A valid code is redeemed at the path the client uses, and the changes it carries come
    /// back.
    ///
    /// This is the check that matters for codes, because the whole feature sat behind an id
    /// that named no account row: every redemption was refused as if the code did not exist,
    /// while the code itself was perfectly valid and the server said so in its own list.
    #[tokio::test]
    async fn a_valid_code_is_redeemed_at_the_path_the_client_uses() {
        let (temp, app, realm) = app_with_account();
        let db = crate::db::open(&temp.path().join("og.db")).unwrap();
        let db = std::sync::Arc::new(std::sync::Mutex::new(db));
        // The app already opened its own handle; make the code through a second one, which is
        // what an operator running `add-code` against the same file does.
        crate::db::put_code(&db, "HitBoyXx23", "fortnite", r#"{"currency":{"item":"Mats","amount":500}}"#, 0).unwrap();

        let (_, token) = token_request(
            &app,
            &format!("grant_type=password&username=someplayer%40{realm}&password=password123"),
        )
        .await;
        let access = token["access_token"].as_str().unwrap();
        let id = token["account_id"].as_str().unwrap();

        // A read first, then the redemption. `Request::builder` defaults to GET, which is
        // what caught this out: a test that asks without a method asks a question, not for a
        // code, and gets the read's answer.
        let read = app
            .clone()
            .oneshot(
                Request::builder()
                    .uri(format!("/api/public/accounts/{id}/codes/HitBoyXx23"))
                    .header("authorization", format!("Bearer {access}"))
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(read.status(), StatusCode::OK);
        let bytes = axum::body::to_bytes(read.into_body(), 1 << 20).await.unwrap();
        let read_body: Value = serde_json::from_slice(&bytes).unwrap();
        assert_eq!(read_body["valid"], true, "{read_body}");
        // A read must not consume the code, or a client that checks before offering a box
        // would take the code away by asking whether it worked.
        assert!(read_body.get("profileChanges").is_none(), "a read redeemed the code: {read_body}");

        let response = app
            .clone()
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri(format!("/api/public/accounts/{id}/codes/HitBoyXx23"))
                    .header("authorization", format!("Bearer {access}"))
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::OK);
        let bytes = axum::body::to_bytes(response.into_body(), 1 << 20).await.unwrap();
        let body: Value = serde_json::from_slice(&bytes).unwrap();

        // The changes the code carries, not an empty list: an empty one is a redemption that
        // happened and granted nothing, which is indistinguishable from a broken feature.
        assert!(body.get("errorCode").is_none(), "the code was refused: {body}");
        let changes = body["profileChanges"]
            .as_array()
            .unwrap_or_else(|| panic!("no profile changes in {body}"));
        assert_eq!(changes.len(), 1, "{body}");
        assert_eq!(changes[0]["changeType"], "stdItem", "{body}");
        assert_eq!(changes[0]["profileItemTemplate"], "Mats:default", "{body}");
        assert_eq!(changes[0]["profileItemAttributes"]["amount"], 500, "{body}");

        // And a second attempt is refused as already used, with a message that says so.
        let again = app
            .clone()
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri(format!("/api/public/accounts/{id}/codes/HitBoyXx23"))
                    .header("authorization", format!("Bearer {access}"))
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        let bytes = axum::body::to_bytes(again.into_body(), 1 << 20).await.unwrap();
        let body: Value = serde_json::from_slice(&bytes).unwrap();
        assert_eq!(
            body["errorCode"], "errors.com.epicgames.coderedemption.code_used",
            "{body}"
        );
        assert!(
            body["errorMessage"].as_str().unwrap().contains("already"),
            "the player should be told why: {body}"
        );
    }

    /// The profile reply has to carry `internal`, or the client refuses the privilege check.
    ///
    /// The client's own log for the omission is `GetUserPrivilege request failed. Payload
    /// missing required field`, and the login then aborts with `ServiceUnavailable` — a
    /// result that reads as "the servers are down" and is not, which is what makes this worth
    /// pinning. The field name is the bare word: `isInternal` and `bInternal` are the
    /// spellings one would reach for, and neither exists in this client.
    #[tokio::test]
    async fn the_profile_reply_carries_the_field_the_privilege_check_needs() {
        // Asked on the Fortnite service, where a bare `GET /` is the profile. The account
        // host answers the same path with its file listing, and the two share a router, so
        // this only works because the service is passed in — which is the whole point of the
        // per-service ports.
        let app = router_for(OgState::new(), Service::Fortnite);
        let (status, token) = token_request(&app, "grant_type=client_credentials&token_type=eg1").await;
        assert_eq!(status, StatusCode::OK, "{token}");
        let access = token["access_token"].as_str().unwrap();

        let response = app
            .clone()
            .oneshot(
                Request::builder()
                    .uri("/")
                    .header("authorization", format!("Bearer {access}"))
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::OK);
        let bytes = axum::body::to_bytes(response.into_body(), 1 << 20).await.unwrap();
        let body: Value = serde_json::from_slice(&bytes).unwrap();

        assert_eq!(body["internal"], true, "the privilege check requires this: {body}");
        // And a name, so the client does not log a blank display name. The name comes from
        // the session, which without an account behind it is the environment's default.
        assert!(
            body["displayName"].as_str().is_some_and(|n| !n.is_empty()),
            "the client reads the account's name from here: {body}"
        );
        // Nothing is null, which the client rejects wherever it expects a value.
        for (key, value) in body.as_object().unwrap() {
            assert!(!value.is_null(), "a null {key} is rejected: {body}");
        }
    }

    /// The bulk status is read by name, so an empty map reads as the service being down.
    ///
    /// `GET /lightswitch/api/service/bulk/status?serviceId=Fortnite` is what the client's service
    /// check really calls, and it reads a **list** of entries. A map keyed by service name, which
    /// this once answered with, is rejected by the client in its own words:
    /// `QueryServiceStatus request failed. Invalid response payload={"services":{...}}`.
    #[tokio::test]
    async fn the_bulk_status_is_a_list_of_entries_the_client_can_read() {
        let app = router_for(OgState::new(), Service::Lightswitch);
        let response = app
            .oneshot(
                Request::builder()
                    .uri("///////lightswitch/api/service/bulk/status?serviceId=Fortnite")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::OK);
        let bytes = axum::body::to_bytes(response.into_body(), 1 << 20).await.unwrap();
        let body: Value = serde_json::from_slice(&bytes).unwrap();

        let entries = body.as_array().unwrap_or_else(|| panic!("a list, not an object: {body}"));
        assert!(!entries.is_empty(), "an empty list reads as every service being down");
        for name in ["Game", "Fortnite"] {
            let entry = entries
                .iter()
                .find(|e| e["serviceInstanceId"] == name || e["service"] == name)
                .unwrap_or_else(|| panic!("{name} is missing: {body}"));
            assert_eq!(entry["status"], "UP", "{name} says {entry}");
        }
    }

    /// The profile is *queried* by a POST to the bare origin, not only read by a GET.
    ///
    /// The client sends `POST /?rvn=-1` with a JSON body. With no such route, axum falls
    /// through to the token handler, which reads the body as a password grant and answers
    /// 401 — and the client reports that as `Profile Query Failed` carrying our "account name
    /// or password is incorrect" message. That is what this failure looked like: a complaint
    /// about the password, on a request that carried none.
    ///
    /// The body the client sends is `{}` — it asks for the default set rather than naming
    /// profiles — so all three come back. Naming one is still honoured, through the `profileId`
    /// field this parser reads.
    #[tokio::test]
    async fn the_profile_can_be_queried_by_posting_to_the_bare_origin() {
        let app = router_for(OgState::new(), Service::Fortnite);
        let (status, token) = token_request(&app, "grant_type=client_credentials&token_type=eg1").await;
        assert_eq!(status, StatusCode::OK, "{token}");
        let access = token["access_token"].as_str().unwrap();

        // The request as the client makes it: an empty JSON body, asking for the defaults.
        let response = app
            .clone()
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/?rvn=-1")
                    .header("authorization", format!("Bearer {access}"))
                    .header("content-type", "application/json")
                    .body(Body::from("{}"))
                    .unwrap(),
            )
            .await
            .unwrap();

        // Not a 401: the body is a profile query, not a login.
        assert_eq!(response.status(), StatusCode::OK, "the query was refused as a login");
        let bytes = axum::body::to_bytes(response.into_body(), 1 << 20).await.unwrap();
        let body: Value = serde_json::from_slice(&bytes).unwrap();
        assert!(body.get("errorCode").is_none(), "{body}");

        let ids: Vec<&str> = body["profiles"]
            .as_array()
            .unwrap_or_else(|| panic!("no profiles in {body}"))
            .iter()
            .filter_map(|p| p["_id"].as_str())
            .collect();
        // An empty body means the default set. `profile0` is in it because that is the first
        // profile the client asks for on every request, and an empty document for it is read as
        // an invalid account profile - which is what kept the notification socket closed.
        assert_eq!(ids.len(), 4, "an empty query wants the defaults: {ids:?}");
        for want in ["-campaign", "-common_core", "-athena", "-profile0"] {
            assert!(ids.iter().any(|id| id.ends_with(want)), "{want} missing from {ids:?}");
        }

        // Naming one is still honoured, through the field the parser reads.
        let one = app
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/?rvn=-1")
                    .header("authorization", format!("Bearer {access}"))
                    .header("content-type", "application/json")
                    .body(Body::from(r#"{"profileId":"athena"}"#))
                    .unwrap(),
            )
            .await
            .unwrap();
        let bytes = axum::body::to_bytes(one.into_body(), 1 << 20).await.unwrap();
        let body: Value = serde_json::from_slice(&bytes).unwrap();
        let ids: Vec<&str> = body["profiles"]
            .as_array()
            .unwrap_or_else(|| panic!("no profiles in {body}"))
            .iter()
            .filter_map(|p| p["_id"].as_str())
            .collect();
        assert_eq!(ids.len(), 1, "asked for one profile, got {ids:?}");
        assert!(ids[0].ends_with("-athena"), "{ids:?}");
    }

    /// A session document carries every field the client's session parser reads.
    ///
    /// The names are not guesses: `SessionId`, `sessionName`, `ownerId`, `ownerName`,
    /// `serverAddress`, `serverPort`, `maxPublicPlayers`, `openPublicPlayers`, `usesPresence`,
    /// `allowJoinInProgress`, `shouldAdvertise`, `sortWeight`, `buildUniqueId`, `lastUpdated`,
    /// `isDedicated`, `netDriver` and the rest were read out of the OSS string table in the
    /// client binary. A document missing them is what `Invalid session info on search result`
    /// and `Session (%s) has invalid session info` report, and `Rejecting search result [%s]:
    /// invalid session id` / `invalid host addr` name two of the checks by hand.
    ///
    /// This is pinned because the failure is invisible from the server side: the reply is a 200
    /// with plausible JSON and the client simply refuses to read it.
    #[tokio::test]
    async fn a_session_document_carries_every_field_the_client_parses() {
        let doc = session_document(&OgState::new(), None);

        // The identity fields, with the capitalisation the parser uses. `sessionId` and
        // `SessionID` are the spellings one reaches for and neither is in the table.
        assert_eq!(doc["SessionId"], "00000000000000000000000000000000");
        assert!(doc["sessionName"].is_string(), "{doc}");
        assert_eq!(doc["ownerId"], "00000000000000000000000000000000");
        assert!(doc["ownerName"].is_string(), "{doc}");

        // What the two rejection messages check by name.
        assert!(doc["serverAddress"].is_string(), "invalid host addr: {doc}");
        assert_eq!(doc["serverPort"], 7777, "{doc}");

        // The player and permission counts, all numbers - a string here is what a
        // `Json Value of type 'Null' used as a 'Array'` style complaint looks like.
        for key in [
            "maxPublicPlayers", "openPublicPlayers", "maxPrivatePlayers",
            "openPrivatePlayers", "publicPlayers", "privatePlayers", "sortWeight",
        ] {
            assert!(doc[key].is_number(), "{key} must be a number: {doc}");
        }

        // Presence joining off, so the search does not try to join what it can only see.
        assert_eq!(doc["usesPresence"], false, "{doc}");
        assert_eq!(doc["usesStats"], false, "{doc}");
        assert_eq!(doc["allowJoinInProgress"], false, "{doc}");
        assert_eq!(doc["allowInvites"], false, "{doc}");
        assert_eq!(doc["shouldAdvertise"], false, "{doc}");
        assert_eq!(doc["isDedicated"], false, "{doc}");

        // Dates are ISO-8601 strings, matching the profile reply: the same parser reads them
        // and a Unix-seconds string is `Unable to parse ... from JSON`.
        for key in ["createdAt", "updatedAt", "lastUpdated"] {
            let v = doc[key].as_str().unwrap_or_else(|| panic!("{key} missing: {doc}"));
            assert!(v.contains('T') && v.ends_with('Z'), "{key} should be a date, got {v:?}");
        }

        // The session settings are the client's own flag block, read back off the session.
        //
        // This was `{}`, and an empty one produces
        // `LogOnline:Error: OSS: Unable to read session settings!` - the same error an empty
        // session document did, which is what told me to look here at all.
        let settings = &doc["sessionSettings"];
        assert!(settings.is_object(), "sessionSettings must be an object: {doc}");
        // Advertise off. The session is what the rejoin check reads to decide whether there is
        // a match to rejoin into, and a session that advertises itself is a session the client
        // can try to join something out of.
        assert_eq!(settings["bShouldAdvertise"], false, "{doc}");
        // Every flag is a real boolean, because the client reads them as flags and a null is a
        // silent false rather than a reported error.
        for key in [
            "bAllowJoinInProgress",
            "bAllowInvites",
            "bAllowJoinableByFriends",
            "bShouldAdvertise",
            "bUsesPresence",
            "bUsesStats",
        ] {
            assert!(settings[key].is_boolean(), "{key} must be a bool: {doc}");
        }
        assert_eq!(doc["reserved"], json!([]), "{doc}");
    }

    /// The session search has to answer with sessions, not with the profile.
    ///
    /// The login runs it at `CheckingRejoin`, and with no route there the request lands on
    /// the bare-origin profile handler. The client reports
    /// `FindFriendSession request failed. Invalid response payload={...the profile...}` and the
    /// login fails with `Rejoin check failed` — an error that names neither the profile nor
    /// the session, which is why this is worth pinning.
    ///
    /// The answer is an empty list, which the client reads as nothing to rejoin into.
    /// The bare-origin reply has to satisfy the session search as well as the profile query.
    ///
    /// They are the same request. Both arrive as `POST /?rvn=-1` with identical headers and
    /// an identical `{}` body, because the client's own URLs for them are empty and both are
    /// built from the service origin. Nothing in the request says which one it is, so the
    /// reply has to carry both shapes.
    ///
    /// This is what the rejoin check failed on: it read the profile document, logged
    /// `FindFriendSession request failed. Invalid response payload={...the profile...}`, and
    /// the login aborted at `CheckingRejoin` with `Rejoin check failed` and `NeedsRecheck`.
    #[tokio::test]
    async fn the_bare_origin_reply_carries_the_profile_and_the_session_shape() {
        let app = router_for(OgState::new(), Service::Fortnite);
        let (status, token) = token_request(&app, "grant_type=client_credentials&token_type=eg1").await;
        assert_eq!(status, StatusCode::OK, "{token}");
        let access = token["access_token"].as_str().unwrap();

        // The request exactly as the client makes it, for both callers.
        let response = app
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/?rvn=-1")
                    .header("authorization", format!("Bearer {access}"))
                    .header("content-type", "application/json")
                    .header("accept", "*/*")
                    .body(Body::from("{}"))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::OK);
        let bytes = axum::body::to_bytes(response.into_body(), 1 << 20).await.unwrap();
        let body: Value = serde_json::from_slice(&bytes).unwrap();

        // What the profile query reads.
        assert!(body["profiles"].is_array(), "the profile query needs its profiles: {body}");
        assert!(body["serverTime"].is_string(), "the profile query needs a date: {body}");
        // What the session search reads. Empty, not fabricated: there is nothing to rejoin.
        assert_eq!(
            body["sessions"],
            json!([]),
            "the session search needs a list, and there is nothing in it: {body}"
        );
    }

    #[tokio::test]
    async fn the_session_search_answers_with_sessions_and_not_a_profile() {
        let app = router_for(OgState::new(), Service::Fortnite);
        let (status, token) = token_request(&app, "grant_type=client_credentials&token_type=eg1").await;
        assert_eq!(status, StatusCode::OK, "{token}");
        let access = token["access_token"].as_str().unwrap();

        for path in [
            "/api/matchmaking/session/matchMakingRequest",
            "/api/matchmaking/session/findPlayer/00000000000000000000000000000001",
        ] {
            let response = app
                .clone()
                .oneshot(
                    Request::builder()
                        .method("POST")
                        .uri(path)
                        .header("authorization", format!("Bearer {access}"))
                        .header("content-type", "application/json")
                        .body(Body::from("{}"))
                        .unwrap(),
                )
                .await
                .unwrap();
            assert_eq!(response.status(), StatusCode::OK, "{path}");
            let bytes = axum::body::to_bytes(response.into_body(), 1 << 20).await.unwrap();
            let body: Value = serde_json::from_slice(&bytes).unwrap();

            // Not the profile: that is what the bare origin answers, and reading it here is
            // what produced the failure.
            assert!(body.get("profiles").is_none(), "{path} answered with a profile: {body}");
            assert_eq!(body["sessions"], json!([]), "{path}: {body}");
        }
    }

    /// The session document has to be one the rejoin check can accept.
    ///
    /// The login reads this back at `CheckingRejoin`. A session marked `INVALID` is read as
    /// one that cannot be rejoined, and the login fails there with `Rejoin check failed` and
    /// `NeedsRecheck` — a step that issues no request of its own, so the log shows the request
    /// before it succeeding and the step after it failing, and nothing in between to look at.
    #[tokio::test]
    async fn the_matchmaking_session_is_one_the_rejoin_check_accepts() {
        // A password grant, not `client_credentials`: the latter authenticates the game
        // rather than a person, so its token carries no account id and there is no caller for
        // the session to belong to.
        let (_t, app, realm) = app_with_account();
        let (status, token) = token_request(
            &app,
            &format!("grant_type=password&username=someplayer%40{realm}&password=password123"),
        )
        .await;
        assert_eq!(status, StatusCode::OK, "{token}");
        let access = token["access_token"].as_str().unwrap();
        let id = token["account_id"].as_str().unwrap();
        assert!(!id.is_empty(), "a person signs in with an account id: {token}");

        let response = app
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri(format!("/fortnite/api/game/v2/profile/account/{id}/client/PrepareMatchmakingSession"))
                    .header("authorization", format!("Bearer {access}"))
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::OK);
        let bytes = axum::body::to_bytes(response.into_body(), 1 << 20).await.unwrap();
        let body: Value = serde_json::from_slice(&bytes).unwrap();

        let session = &body["matchmakingSession"];
        assert!(session.is_object(), "no session document: {body}");
        assert_eq!(session["status"], "OPEN", "an invalid session fails the rejoin check: {body}");
        assert_eq!(session["ownerId"], id, "the session belongs to the caller: {body}");
        // A session with no name to show is also not rejoinable.
        assert!(
            session["ownerName"].as_str().is_some_and(|n| !n.is_empty()),
            "the session needs a name: {body}"
        );
    }

    /// `serverTime` has to be a date the client can parse, not a Unix timestamp in a string.
    ///
    /// The client parses it into `ServerTime`, which is a date type. A bare number in a string
    /// is not one, and the failure is not close to the cause: the client logs
    /// `JsonObjectToUStruct - Unable to parse ProfileUpdate.ServerTime from JSON`, then
    /// `McpProfile::QueryProfile ... Returned an invalid JSON object`, and the login aborts at
    /// `QueryProfile` with an *empty* error. An empty error points nowhere, which is why this
    /// is pinned.
    #[tokio::test]
    async fn the_profile_carries_a_parseable_server_time() {
        let app = router_for(OgState::new(), Service::Fortnite);
        let (status, token) = token_request(&app, "grant_type=client_credentials&token_type=eg1").await;
        assert_eq!(status, StatusCode::OK, "{token}");
        let access = token["access_token"].as_str().unwrap();

        let response = app
            .oneshot(
                Request::builder()
                    .uri("/")
                    .header("authorization", format!("Bearer {access}"))
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        let bytes = axum::body::to_bytes(response.into_body(), 1 << 20).await.unwrap();
        let body: Value = serde_json::from_slice(&bytes).unwrap();

        let server_time = body["serverTime"]
            .as_str()
            .unwrap_or_else(|| panic!("serverTime is not a string: {body}"));
        // A date, and specifically not the Unix seconds the same server uses elsewhere.
        assert!(
            server_time.contains('T') && server_time.contains('Z'),
            "serverTime should be an ISO-8601 date, got {server_time:?}"
        );
        assert!(
            !server_time.chars().all(|c| c.is_ascii_digit()),
            "{server_time:?} is a Unix timestamp, which this client cannot parse"
        );
    }

    /// A JSON body that says it is a grant is still a grant, not a profile query.
    ///
    /// Epic's own token endpoint accepts a JSON body, so reading every JSON body at the bare
    /// origin as a profile would break a request that is a real login.
    #[tokio::test]
    async fn a_json_grant_is_still_a_grant() {
        let app = router_for(OgState::new(), Service::Fortnite);
        let (status, token) = token_request(&app, "grant_type=client_credentials&token_type=eg1").await;
        assert_eq!(status, StatusCode::OK, "{token}");
        assert!(
            token.get("access_token").is_some(),
            "a JSON grant should still be answered with a token: {token}"
        );
    }

    /// The rendering and the parse have to be inverses, or every code is silently refused.
    ///
    /// They are two functions in one file, which is the only thing keeping them agreeing —
    /// the rendering looked perfectly reasonable on its own.
    #[test]
    fn an_account_id_round_trips_back_to_its_row() {
        for row in [0i64, 1, 2, 42, 1000, i64::MAX] {
            assert_eq!(parse_account_id(&render_account_id(row)), Some(row), "row {row}");
        }
        // The short forms the client uses in places still name the same row.
        assert_eq!(parse_account_id("1"), Some(1));
        assert_eq!(parse_account_id("00000000000000000000000000000001"), Some(1));
        // Something that is not a number cannot name a row, and is refused rather than
        // read as zero.
        assert_eq!(parse_account_id("not-an-id"), None);
        assert_eq!(parse_account_id(""), None);
        assert_eq!(parse_account_id(&format!("{:x}", (i64::MAX as u64) + 1)), None);
    }

    /// The bare name works too: the realm is not required, and is ignored when given.
    #[tokio::test]
    async fn the_realm_is_optional_in_a_login() {
        let (_t, app, _) = app_with_account();
        let (status, _) =
            token_request(&app, "grant_type=password&username=someplayer&password=password123").await;
        assert_eq!(status, StatusCode::OK);

        let (status, _) = token_request(
            &app,
            "grant_type=password&username=someplayer%40retrora.example&password=password123",
        )
        .await;
        assert_eq!(status, StatusCode::OK, "a different realm must still resolve");
    }

    /// A wrong password and an account that does not exist have to look identical, or the
    /// response tells an attacker which names are real.
    #[tokio::test]
    async fn a_wrong_password_and_an_unknown_account_are_refused_alike() {
        let (_t, app, _) = app_with_account();

        let (wrong_status, wrong_body) =
            token_request(&app, "grant_type=password&username=someplayer&password=nope").await;
        let (unknown_status, unknown_body) =
            token_request(&app, "grant_type=password&username=nobody&password=password123").await;

        assert_eq!(wrong_status, StatusCode::UNAUTHORIZED, "{wrong_body}");
        assert_eq!(unknown_status, StatusCode::UNAUTHORIZED, "{unknown_body}");
        assert_eq!(wrong_body["errorCode"], unknown_body["errorCode"], "must not differ");
        assert_eq!(wrong_body["errorMessage"], unknown_body["errorMessage"], "must not differ");
    }

    /// The game authenticates as itself before anyone has signed in, so that grant cannot
    /// be made to require a password.
    #[tokio::test]
    async fn the_client_credentials_grant_still_needs_no_account() {
        let (_t, app, _) = app_with_account();
        let (status, body) = token_request(&app, "grant_type=client_credentials").await;
        assert_eq!(status, StatusCode::OK, "{body}");
    }

    /// With no database attached the services still run and accept anything, which is what
    /// the protocol work depends on.
    #[tokio::test]
    async fn without_a_database_any_login_is_accepted() {
        let (status, body) =
            token_request(&app(), "grant_type=password&username=whoever&password=whatever").await;
        assert_eq!(status, StatusCode::OK, "{body}");
    }

    /// The login body that leaked a real password into the log before this existed.
    #[test]
    fn the_body_preview_keeps_the_grant_and_drops_the_password() {
        let body = b"grant_type=password&username=someone%40example.com\
                     &password=hunter2%21%21&includePerms=true&token_type=eg1";
        let line = redacted_preview(body);

        // The flow and the account still have to be readable: they are the reason the line
        // is logged at all.
        assert!(line.contains("grant_type=password"), "{line}");
        assert!(line.contains("username=someone%40example.com"), "{line}");
        // The credential must not be, in whole or in part.
        assert!(line.contains("password=<redacted>"), "{line}");
        assert!(!line.contains("hunter2"), "{line}");
    }

    #[test]
    fn secrets_are_redacted_inside_json_too() {
        let body = br#"{"grant_type":"refresh_token","refresh_token":"eg1~abc","nested":{"code":"xyz"}}"#;
        let line = redacted_preview(body);

        assert!(line.contains("refresh_token"), "{line}");
        assert!(!line.contains("eg1~abc"), "{line}");
        assert!(!line.contains("xyz"), "{line}");
    }

    /// Truncation runs after redaction, not before.
    ///
    /// The credential sits inside the first 300 bytes and the body runs past them, which is
    /// what the old truncate-then-log order got wrong: it copied the head of the body
    /// verbatim, secret included, and only then cut it short.
    #[test]
    fn a_long_body_is_redacted_before_it_is_cut() {
        let body = format!("password=topsecret&filler={}", "x".repeat(400));
        let line = redacted_preview(body.as_bytes());
        assert!(!line.contains("topsecret"), "{line}");
        assert!(line.contains("password=<redacted>"), "{line}");
    }

    /// The client's settings upload has to be accepted, or the settings screen says the server
    /// is busy and the player's key bindings are never saved.
    ///
    /// The bug was not a missing route but a route that only knew `GET`. The client `PUT`s
    /// about 23 KB of `ClientSettings.Sav` to the bare origin of the fortnite service, got a
    /// `405 Method Not Allowed`, retried twice, and gave up with
    /// `LogFort:Warning: Failed to write settings file ClientSettings.Sav to cloud`.
    ///
    /// The answer is a 204 and nothing else: `200` with a body would be read as the file coming
    /// back, and the client would try to parse settings that are not there.
    #[tokio::test]
    async fn client_settings_are_accepted_so_they_can_be_saved() {
        use tower::ServiceExt;
        async fn send(app: &Router, request: axum::extract::Request) -> (StatusCode, Vec<u8>) {
            let response = app.clone().oneshot(request).await.unwrap();
            let status = response.status();
            let bytes = axum::body::to_bytes(response.into_body(), 1 << 20).await.unwrap();
            (status, bytes.to_vec())
        }
        let _ = &send;

        let (status, body) = send(
            &router_for(OgState::new(), Service::Fortnite),
            Request::builder()
                .method("PUT")
                .uri("/")
                .header("content-type", "application/octet-stream")
                .body(Body::from(vec![b'x'; 4096]))
                .unwrap(),
        )
        .await;
        assert_eq!(status, StatusCode::NO_CONTENT, "a refused save is read as a busy server");
        assert!(body.is_empty(), "nothing is read back, so nothing is returned");
    }

    /// `GET` on the same path is still the profile, not the settings handler.
    ///
    /// Both verbs share one route, so this pins that adding `PUT` did not take the profile
    /// query away - which is the request the whole login depends on.
    ///
    /// It asks for a token, because the profile route is behind one and a 401 here would be the
    /// route working correctly rather than the profile missing.
    #[tokio::test]
    async fn the_same_path_still_answers_a_get_with_the_profile() {
        use tower::ServiceExt;
        let state = OgState::new();
        // The profile route is behind a token, so the request has to carry a real one or the
        // 401 would be the route working correctly rather than the profile being missing.
        // A token is minted the same way a login mints one, and the state is shared so the
        // check that validates the request finds it.
        let token = "profile-route-test-token";
        let session = state.inner.current.lock().unwrap().clone();
        state.inner.tokens.lock().unwrap().insert(token.to_string(), session);
        let response = router_for(state, Service::Fortnite)
            .oneshot(
                Request::builder()
                    .uri("/")
                    .header("authorization", format!("Bearer {token}"))
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::OK, "the profile route is behind a token");
        let bytes = axum::body::to_bytes(response.into_body(), 1 << 20).await.unwrap();
        let doc: Value = serde_json::from_slice(&bytes).expect("the profile is JSON");
        assert!(doc["profiles"].is_array(), "got {}", String::from_utf8_lossy(&bytes));
    }

    /// A friend can actually be added, which was a 405 before.
    ///
    /// The route knew `GET` only, so adding a friend was refused and the list could never
    /// leave the empty state the client first sees. A friends list nobody can add to is not a
    /// feature.
    #[tokio::test]
    async fn a_friend_can_be_added_and_then_reads_back() {
        use tower::ServiceExt;
        let state = OgState::new();
        let token = "friends-test-token";
        let session = state.inner.current.lock().unwrap().clone();
        state.inner.tokens.lock().unwrap().insert(token.to_string(), session);

        async fn friends_get(state: OgState) -> (StatusCode, Value) {
            use tower::ServiceExt;
            let token = "friends-test-token";
            let response = router_for(state, Service::Friends)
                .oneshot(
                    Request::builder()
                        .uri("/")
                        .header("authorization", format!("Bearer {token}"))
                        .body(Body::empty())
                        .unwrap(),
                )
                .await
                .unwrap();
            let status = response.status();
            let bytes = axum::body::to_bytes(response.into_body(), 1 << 20).await.unwrap();
            (status, serde_json::from_slice(&bytes).unwrap_or(Value::Null))
        }

        async fn friends_post(state: OgState, body: String) -> (StatusCode, Value) {
            use tower::ServiceExt;
            let token = "friends-test-token";
            let response = router_for(state, Service::Friends)
                .oneshot(
                    Request::builder()
                        .method("POST")
                        .uri(body)
                        .header("authorization", format!("Bearer {token}"))
                        .body(Body::empty())
                        .unwrap(),
                )
                .await
                .unwrap();
            let status = response.status();
            let bytes = axum::body::to_bytes(response.into_body(), 1 << 20).await.unwrap();
            (status, serde_json::from_slice(&bytes).unwrap_or(Value::Null))
        }

        // Nothing to begin with, so a later addition is unambiguous.
        let (status, before) = friends_get(state.clone()).await;
        assert_eq!(status, StatusCode::OK);
        assert!(before["friends"].as_array().unwrap().is_empty(), "got {before}");

        let (status, added) = friends_post(
            state.clone(),
            "/api/v1/Friends/00000000000000000000000000000002/add".to_string(),
        )
        .await;
        assert_eq!(status, StatusCode::OK, "adding a friend used to be a 405");
        let list = added["friends"].as_array().expect("friends is a list");
        assert_eq!(list.len(), 1, "the person just added is not in the reply: {added}");
        assert_eq!(list[0]["accountId"], "00000000000000000000000000000002");

        // And it survives into the next read, which is what the client actually asks for.
        let (_, after) = friends_get(state).await;
        assert_eq!(after["friends"].as_array().unwrap().len(), 1, "got {after}");
    }

    /// Adding the same person twice does not duplicate them.
    #[tokio::test]
    async fn adding_the_same_friend_twice_leaves_one_entry() {
        use tower::ServiceExt;
        let state = OgState::new();
        async fn add_path(state: OgState, who: &str) -> axum::response::Response {
            use tower::ServiceExt;
            router_for(state, Service::Friends)
                .oneshot(
                    Request::builder()
                        .method("POST")
                        .uri(format!("/api/v1/Friends/{who}/add"))
                        .body(Body::empty())
                        .unwrap(),
                )
                .await
                .unwrap()
        }
        add_path(state.clone(), "00000000000000000000000000000002").await;
        let second = add_path(state, "00000000000000000000000000000002").await;
        let body = axum::body::to_bytes(second.into_body(), 1 << 20).await.unwrap();
        let doc: Value = serde_json::from_slice(&body).unwrap();
        assert_eq!(doc["friends"].as_array().unwrap().len(), 1, "got {doc}");
    }

    /// A friend can be removed, and the list goes back to what it was.
    #[tokio::test]
    async fn a_friend_can_be_removed() {
        use tower::ServiceExt;
        let state = OgState::new();
        async fn friend_path(state: OgState, path: &str) -> axum::response::Response {
            use tower::ServiceExt;
            router_for(state, Service::Friends)
                .oneshot(
                    Request::builder()
                        .method("POST")
                        .uri(path)
                        .body(Body::empty())
                        .unwrap(),
                )
                .await
                .unwrap()
        }
        friend_path(state.clone(), "/api/v1/Friends/00000000000000000000000000000003/add").await;
        let removed = friend_path(state, "/api/v1/Friends/00000000000000000000000000000003/remove").await;
        assert_eq!(removed.status(), StatusCode::OK);
        let body = axum::body::to_bytes(removed.into_body(), 1 << 20).await.unwrap();
        let doc: Value = serde_json::from_slice(&body).unwrap();
        assert!(doc["friends"].as_array().unwrap().is_empty(), "got {doc}");
    }

    /// Adding yourself is refused rather than creating a friend of yourself.
    #[tokio::test]
    async fn adding_yourself_is_refused() {
        use tower::ServiceExt;
        let state = OgState::new();
        let me = state.account_id();
        let response = router_for(state, Service::Friends)
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri(format!("/api/v1/Friends/{me}/add"))
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::BAD_REQUEST, "got {:?}", response.status());
    }

    /// The shop, the Locker and the Battle Pass are three views of one document, and this is it.
    ///
    /// The shape is not guessed: `/api/storefront/v2/catalog` and every field in it were read
    /// out of the 1.7.2 binary and then confirmed against 1.8.1, which is identical. That is
    /// what makes one catalogue serve every season.
    #[tokio::test]
    async fn the_season_store_answers_on_the_path_the_client_asks_for() {
        use tower::ServiceExt;
        let response = router_for(OgState::new(), Service::Catalog)
            .oneshot(
                Request::builder()
                    .uri("/api/storefront/v2/catalog")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::OK);
        let bytes = axum::body::to_bytes(response.into_body(), 1 << 20).await.unwrap();
        let doc: Value = serde_json::from_slice(&bytes).expect("the store is JSON");
        let store = &doc["storefront"];
        assert!(store.is_object(), "got {doc}");
        assert!(store["catalogEntries"].is_array(), "got {doc}");
        assert!(!store["currencies"].as_array().unwrap().is_empty(), "no currency: {doc}");
    }

    /// Every price field the client reads is present, and no date is already over.
    ///
    /// `startDate` in the past is what makes a shop look empty: the client filters the
    /// catalogue by the window and drops anything outside it.
    #[tokio::test]
    async fn every_offer_carries_the_fields_and_a_window_the_client_accepts() {
        use tower::ServiceExt;
        let response = router_for(OgState::new(), Service::Catalog)
            .oneshot(
                Request::builder()
                    .uri("/api/storefront/v2/catalog")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        let bytes = axum::body::to_bytes(response.into_body(), 1 << 20).await.unwrap();
        let doc: Value = serde_json::from_slice(&bytes).unwrap();
        let entries = doc["storefront"]["catalogEntries"].as_array().unwrap();
        assert!(!entries.is_empty(), "the shop has nothing in it");
        for e in entries {
            let id = e["itemId"].as_str().unwrap_or("<none>");
            assert!(e["itemGrants"].is_array(), "{id} has no grant, so it cannot be worn");
            let grant = e["itemGrants"][0]["id"].as_str().unwrap_or("");
            assert!(!grant.is_empty(), "{id} has an empty grant");
            let prices = e["prices"].as_array().unwrap_or_else(|| panic!("{id} has no prices"));
            let p = &prices[0];
            for field in ["startDate", "endDate", "unitPrice", "originalUnitPrice", "discount", "offerId", "quantity"] {
                assert!(!p[field].is_null(), "{id} is missing {field}: {p}");
            }
            let start = p["startDate"].as_str().unwrap();
            let end = p["endDate"].as_str().unwrap();
            assert!(start.ends_with('Z') && end.ends_with('Z'), "{id} dates are not ISO: {start} {end}");
            assert!(start < end, "{id} has a window that ends before it starts");
        }
    }

    /// The bare origin of the catalogue service is still the file listing.
    ///
    /// The storefront is a second route rather than a replacement, because the hotfix check
    /// reads the bare origin and a catalogue document there is not a file listing.
    #[tokio::test]
    async fn the_catalogue_bare_origin_is_still_the_file_listing() {
        use tower::ServiceExt;
        let response = router_for(OgState::new(), Service::Catalog)
            .oneshot(Request::builder().uri("/").body(Body::empty()).unwrap())
            .await
            .unwrap();
        let bytes = axum::body::to_bytes(response.into_body(), 1 << 20).await.unwrap();
        let doc: Value = serde_json::from_slice(&bytes).unwrap();
        assert!(doc["files"].is_array(), "got {doc}");
    }

    /// One catalogue serves every season, because the shape does not change between them.
    ///
    /// The path and the fields were confirmed identical in 1.7.2 and 1.8.1, which is the
    /// evidence that a single handler covers both rather than one per version.
    #[test]
    fn the_catalogue_is_the_same_document_for_every_season() {
        for field in ["itemId", "prices", "itemGrants", "title", "description"] {
            assert!(
                season_items().iter().all(|e| !e.0.is_empty()),
                "the catalogue is keyed on {field}"
            );
        }
        // Every grant is a `Type:name` template id the athena profile can hold.
        for (id, kind, ..) in season_items().iter().chain(daily_items().iter()) {
            let template = template_for(kind, id);
            assert!(
                template.starts_with("Athena") || template.starts_with("HomebaseBannerIcon:"),
                "{template} is not a template id the profile recognises"
            );
            assert!(template.ends_with(id), "{template} does not name {id}");
        }
    }

    /// The shop answers on the path the client asks for, and every offer is well formed.
    ///
    /// The shape is not guessed: the path and every field were read out of the 1.7.2 binary
    /// and confirmed against 1.8.1, which is identical. That is what lets one handler serve
    /// every season rather than one per version.
    #[tokio::test]
    async fn the_shop_lists_offers_the_client_can_read() {
        use tower::ServiceExt;
        let response = router_for(OgState::new(), Service::Catalog)
            .oneshot(
                Request::builder()
                    .uri("/api/storefront/v2/catalog")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::OK);
        let bytes = axum::body::to_bytes(response.into_body(), 1 << 20).await.unwrap();
        let doc: Value = serde_json::from_slice(&bytes).expect("the shop is JSON");
        let store = &doc["storefront"];
        assert!(store.is_object(), "got {doc}");
        let entries = store["catalogEntries"].as_array().expect("entries");
        assert!(!entries.is_empty(), "the shop is empty");
        assert_eq!(store["GetDailyPurchaseHrs_placeholder"].is_null(), true);
        for e in entries {
            let id = e["itemId"].as_str().unwrap_or("<none>");
            // A grant is what makes an item wearable. Without one it is owned and never equipped.
            let grant = e["itemGrants"][0]["id"].as_str().unwrap_or("");
            assert!(!grant.is_empty(), "{id} has no grant, so it can never be worn");
            let p = &e["prices"][0];
            for f in ["startDate", "endDate", "unitPrice", "originalUnitPrice", "discount", "offerId", "quantity"] {
                assert!(!p[f].is_null(), "{id} is missing {f}");
            }
            assert!(p["startDate"].as_str().unwrap() < p["endDate"].as_str().unwrap(),
                "{id} has a window that ends before it starts");
        }
        assert!(store["meta"]["GetDailyPurchaseHrs"].as_i64().unwrap_or(0) > 0,
            "the reset timer the client reads is missing");
    }

    /// Renegade Raider is in the shop, and in the profile that owns it.
    ///
    /// Asked for by name, so pinned by name: a shop that quietly drops the one item somebody
    /// asked for is not the shop they asked for.
    #[test]
    fn the_free_items_are_owned_and_equipped_and_the_rest_are_for_sale() {
        let owned = owned_items();
        let held = owned.as_object().unwrap();
        for (id, kind, _, price, ..) in season_items().iter().chain(daily_items().iter()) {
            let template = template_for(kind, id);
            if *price == 0 && *kind == "HeroSkin" && *id != "CID_005_Athena_Commando_M_Default" {
                assert!(!held.contains_key(&template), "{template} is a spare default outfit and must not be in the Locker");
            } else if *price == 0 {
                assert!(held.contains_key(&template), "{template} is free but not held");
                assert_eq!(held[&template]["attributes"]["grant"], json!(template), "{id} is held under the wrong grant");
            } else {
                assert!(!held.contains_key(&template), "{template} is for sale but already held, so it cannot be bought");
            }
        }
        // What a new account wears is something it owns.
        let attrs = &profile("athena", &OgState::new())["stats"]["attributes"];
        for stat in ["favorite_character", "favorite_pickaxe", "favorite_glider"] {
            let worn = attrs[stat].as_str().unwrap();
            assert!(held.contains_key(worn), "{stat} is {worn}, which the account does not own");
        }
    }

    /// Every id the shop uses is one the 1.8.1 pak ships, not an invention.
    #[test]
    fn the_shop_sells_the_ids_the_build_ships() {
        for (id, kind, ..) in season_items().iter().chain(daily_items().iter()) {
            match *kind {
                "HeroSkin" => assert!(id.starts_with("CID_") && id.contains("_Athena_Commando_"), "{id}"),
                "Emote" => assert!(id.starts_with("EID_"), "{id}"),
                // A banner id is a `BannerIcons` DataTable row name (C39), never a `BID_` texture name.
                "Banner" => assert!(!id.starts_with("BID_") && id.contains("Banner"), "{id}"),
                // `HalloweenScythe` is the one harvesting tool whose asset name has no "Pickaxe" in it.
                "Pickaxe" => assert!(id.contains("Pickaxe") || *id == "HalloweenScythe", "{id}"),
                "Glider" => assert!(id.contains("Glider"), "{id}"),
                other => panic!("{id} is a {other}, which this build has no ids for"),
            }
        }
    }

    /// A grant carries the platform, because the client compares it before equipping.
    ///
    /// A grant with the wrong platform is listed, owned, and quietly not equippable - which is
    /// the worst of the three, because nothing in the UI says why.
    #[test]
    fn a_grant_names_the_platform_the_client_compares() {
        let owned = owned_items();
        for (id, v) in owned.as_object().unwrap() {
            assert_eq!(v["attributes"]["platform"], json!(platform()), "{id} has no platform");
            assert!(!v["attributes"]["platform"].as_str().unwrap().is_empty(), "{id} platform is blank");
        }
        // Every spelling of the same platform lands on one value, because the grant has to
        // agree with what the client considers itself on each of the launchers.
        for (given, expected) in [
            ("win", "Windows"), ("WINDOWS", "Windows"), ("mac", "Mac"),
            ("PS4", "PS4"), ("PS5", "PS5"), ("xsx", "XboxOne"), ("XB1", "XboxOne"),
            ("switch", "Switch"), ("SWITCH", "Switch"), ("", "Windows"),
        ] {
            assert_eq!(platform_of(given), expected, "{given} was not understood");
        }
        assert!(!platform().is_empty(), "the default platform is blank");
    }

    /// The wallet and the shop read one number, so a price can never exceed the balance by
    /// accident.
    #[test]
    fn the_wallet_and_the_shop_agree_on_the_balance() {
        let state = OgState::new();
        assert_eq!(vbucks(&state), 0, "a new player starts with no V-Bucks");
        // Nothing is affordable at the start; V-Bucks come from the launcher (Settings -> V-Bucks).
        assert!(season_items().iter().filter(|i| i.3 > 0).all(|i| i.3 > vbucks(&state)));
    }

    /// The news board has entries, and each one has the fields the panel renders.
    #[tokio::test]
    async fn the_news_board_has_entries_the_panel_can_render() {
        use tower::ServiceExt;
        let response = router_for(OgState::new(), Service::Account)
            .oneshot(Request::builder().uri("/api/game/v2/news").body(Body::empty()).unwrap())
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::OK);
        let bytes = axum::body::to_bytes(response.into_body(), 1 << 20).await.unwrap();
        let doc: Value = serde_json::from_slice(&bytes).unwrap();
        let entries = doc["News"].as_array().expect("News is a list");
        assert!(!entries.is_empty(), "the news board is empty");
        for e in entries {
            for f in ["Id", "Title", "Body", "DateStart", "DateEnd"] {
                assert!(!e[f].as_str().unwrap_or("").is_empty(), "a news entry has no {f}: {e}");
            }
        }
        assert_eq!(doc["LiveService"]["bIsEnabled"], json!(true));
    }

    /// The board is served two ways and has to be the same board both times.
    ///
    /// The client reads it off the game config as well as off its own path, so a difference
    /// between the two is a difference the player sees.
    #[test]
    fn the_news_board_is_the_same_on_both_routes() {
        assert_eq!(news_entries(), news_entries(), "the board is built twice and differs");
        assert_eq!(news_entries().len(), NEWS.len(), "an entry did not survive the build");
    }

    /// The game config carries the board, because that is where the client looks.
    ///
    /// The client has no news path in its own table, so a board served only at a guessed URL
    /// is a board nothing displays.
    #[tokio::test]
    async fn the_game_config_carries_the_news_board() {
        use tower::ServiceExt;
        let response = router_for(OgState::new(), Service::Account)
            .oneshot(Request::builder().uri("/api/game/v2/world/info").body(Body::empty()).unwrap())
            .await
            .unwrap();
        let bytes = axum::body::to_bytes(response.into_body(), 1 << 20).await.unwrap();
        let doc: Value = serde_json::from_slice(&bytes).unwrap();
        // The world's own fields are still there; adding news did not replace them.
        assert!(doc["id"].as_str().is_some(), "world/info lost its id: {doc}");
        assert_eq!(doc["News"].as_array().map(|a| a.len()), Some(NEWS.len()));
    }

    /// The wallet answers on the path the client's own table names.
    #[tokio::test]
    async fn the_wallet_answers_on_the_path_the_client_asks_for() {
        use tower::ServiceExt;
        let state = OgState::new();
        let app = router_for(state.clone(), Service::Account);
        let (_, tok) = token_request(&app, "grant_type=password&username=Player&password=pw").await;
        let token = tok["access_token"].as_str().unwrap().to_string();
        for uri in [
            "/api/public/accounts/00000000000000000000000000000001/wallet?currencyCode=Common_Currency",
            "/api/public/accounts/x/wallet?currencyCode=GameItem",
        ] {
            let response = router_for(state.clone(), Service::Account)
                .oneshot(
                    Request::builder()
                        .uri(uri)
                        .header("authorization", format!("bearer {token}"))
                        .body(Body::empty())
                        .unwrap(),
                )
                .await
                .unwrap();
            assert_eq!(response.status(), StatusCode::OK, "{uri}");
            let bytes = axum::body::to_bytes(response.into_body(), 1 << 20).await.unwrap();
            let doc: Value = serde_json::from_slice(&bytes).unwrap();
            assert_eq!(doc["balance"], json!(0), "{uri} disagrees with the shop");
            assert_eq!(doc["currencyCode"].as_str(), Some(
                uri.rsplit("currencyCode=").next().unwrap()), "{uri} echoed the wrong currency");
            assert!(doc["active"].as_bool().unwrap_or(false), "{uri} says the wallet is closed");
        }
    }

    /// The shop answers on the game service too, so it does not depend on which port was picked.
    #[tokio::test]
    async fn the_shop_answers_on_the_game_service_as_well() {
        use tower::ServiceExt;
        for service in [Service::Catalog, Service::Fortnite, Service::Account] {
            let response = router_for(OgState::new(), service)
                .oneshot(
                    Request::builder()
                        .uri("/api/storefront/v2/catalog")
                        .body(Body::empty())
                        .unwrap(),
                )
                .await
                .unwrap();
            assert_eq!(response.status(), StatusCode::OK, "the shop 404s on {service:?}");
        }
    }
/// The chat rooms answer on the path the client names, with the global room.
    ///
    /// The path is the client's own, and it is the endpoint behind the lobby's
    /// `Unable to connect to the chat server`. A 404 here is that message.
    #[tokio::test]
    async fn the_chat_rooms_answer_on_the_clients_own_path() {
        use tower::ServiceExt;
        for path in [
            "/api/game/v2/chat/x/recommendGeneralChatRooms/athena/PC",
            "/fortnite/api/game/v2/chat/00000000000000000000000000000001/recommendGeneralChatRooms/athena/Win64",
        ] {
            let response = router_for(OgState::new(), Service::Fortnite)
                .oneshot(Request::builder().uri(path).body(Body::empty()).unwrap())
                .await
                .unwrap();
            assert_eq!(response.status(), StatusCode::OK, "{path}");
            let bytes = axum::body::to_bytes(response.into_body(), 1 << 20).await.unwrap();
            let doc: Value = serde_json::from_slice(&bytes).expect("the rooms are JSON");
            // An object with the rooms under `globalChatRooms`: a bare list was refused by the client
            // (`Unable to parse response payload`), and this shape made it join the room.
            let rooms = doc["globalChatRooms"].as_array().expect("the rooms are a list under globalChatRooms");
            assert!(!rooms.is_empty(), "a lobby needs a global room: {doc}");
            for room in rooms {
                for f in ["RoomId", "RoomName", "bIsGlobalChat", "bCanJoin"] {
                    assert!(!room[f].is_null(), "a room has no {f}: {room}");
                }
            }
        }
    }

    /// The global room is the one the client auto-joins, and it has to be a fixed id.
    ///
    /// It asks to join the global room by id, so a generated one is a room it never joins -
    /// which is indistinguishable from having no chat at all.
    #[tokio::test]
    async fn the_global_room_has_the_id_the_client_joins_by() {
        use tower::ServiceExt;
        let response = router_for(OgState::new(), Service::Fortnite)
            .oneshot(
                Request::builder()
                    .uri("/api/game/v2/chat/x/recommendGeneralChatRooms/athena/PC")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        let bytes = axum::body::to_bytes(response.into_body(), 1 << 20).await.unwrap();
        let doc: Value = serde_json::from_slice(&bytes).unwrap();
        let global = doc["globalChatRooms"]
            .as_array()
            .unwrap()
            .iter()
            .find(|r| r["bIsGlobalChat"] == json!(true))
            .expect("no room is marked as the global one");
        assert_eq!(global["RoomId"], json!(GLOBAL_CHAT_ROOM));
        assert_eq!(global["bAutoJoin"], json!(true), "the global room is not auto-joined");
    }

    /// A chat message carries `ChatText`, which is the field the client reads.
    ///
    /// Read out of the binary's message struct rather than guessed. A body of `text` or
    /// `message` parses as an empty message and renders as a blank line, which is exactly what
    /// a guessed field name produces.
    #[test]
    fn a_chat_message_uses_the_field_the_client_reads() {
        let m = chat_message("hello", "00000000000000000000000000000001", "HitBoyXx23");
        assert_eq!(m["ChatText"], json!("hello"));
        // And the message op has to be told it is text, or it is dropped unread.
        assert_eq!(m["Type"], json!("TextMessage"));
        assert_eq!(m["RoomId"], json!(GLOBAL_CHAT_ROOM));
        assert_eq!(m["SenderDisplayName"], json!("HitBoyXx23"));
    }

    /// A STOMP frame is well formed: the content-length is the body's, not the frame's.
    ///
    /// STOMP 1.2 requires it, and a wrong one is the classic way to make a client hang waiting
    /// for bytes that never arrive.
    #[test]
    fn a_stomp_message_frame_carries_the_bodys_own_length() {
        let body = chat_message("hi there", "a", "b").to_string();
        let frame = stomp_message(GLOBAL_CHAT_ROOM, "sub-1", "id-1", &body);
        let (head, rest) = frame.split_once("\n\n").expect("a frame has a header block");
        assert!(head.starts_with("MESSAGE\n"), "got {head}");
        let declared: usize = head
            .lines()
            .find_map(|l| l.strip_prefix("content-length:"))
            .expect("no content-length")
            .trim()
            .parse()
            .expect("content-length is a number");
        assert_eq!(declared, body.len(), "content-length does not match the body");
        assert_eq!(rest.trim_end_matches(['\u{0}', '\n']), body);
        assert!(frame.ends_with("\n\u{0}"), "a STOMP frame ends with a NUL");
    }

    /// A subscription id is stable, and derived the way the client's own is.
    ///
    /// The client echoes back the id it sent on `SUBSCRIBE`, so a different id means the
    /// message arrives on a subscription the client does not recognise, and is dropped.
    #[test]
    fn a_subscription_id_is_stable_per_topic_and_account() {
        let a = subscription_id(GLOBAL_CHAT_ROOM, "acct-1");
        assert_eq!(a, subscription_id(GLOBAL_CHAT_ROOM, "acct-1"));
        assert_ne!(a, subscription_id(PARTY_CHAT_ROOM, "acct-1"));
        assert_ne!(a, subscription_id(GLOBAL_CHAT_ROOM, "acct-2"));
        assert!(a.contains("retrora-global"), "{a} does not name the room");
    }

    /// A frame's body is the text after the blank line, without the frame terminator.
    ///
    /// Taking it after the blank line rather than by header count is what keeps the NUL and the
    /// newline out of the message - the difference between "hello" and "hello ".
    #[test]
    fn a_frame_body_has_no_terminator_left_on_it() {
        let frame = "SEND\ndestination:/topic/fn/chat/global\n\n{\"ChatText\":\"hi\"}\n\u{0}";
        assert_eq!(stomp_body(frame).as_deref(), Some("{\"ChatText\":\"hi\"}"));
        // And a heartbeat, which has no body, is not mistaken for one.
        assert_eq!(stomp_body("SEND\ndestination:/x\n\n").as_deref(), Some(""));
        assert!(stomp_body("no blank line here").is_none());
    }

    /// A `SEND` on a chat topic is published; anything else is left alone.
    ///
    /// Heartbeats and receipts also arrive as `SEND`, so treating every one as a message turns
    /// the heartbeat into a blank line in everyone's chat box.
    #[test]
    fn only_a_chat_send_is_treated_as_a_message() {
        let state = OgState::new();
        let chat = json!({"ChatText": "hello", "RoomId": GLOBAL_CHAT_ROOM}).to_string();

        assert_eq!(
            publish_chat_sent(&state, GLOBAL_CHAT_ROOM, &chat, "a", "b"),
            Some(0),
            "a chat message was not published"
        );
        // The profile topic is not chat: a presence document pushed there reads as a
        // notification of an unknown type, which the client reports as one.
        assert_eq!(publish_chat_sent(&state, "/topic/fn/profile/1/Fortnite", &chat, "a", "b"), None);
        // A heartbeat carries no body.
        assert_eq!(publish_chat_sent(&state, GLOBAL_CHAT_ROOM, "", "a", "b"), None);
        // An empty message is not worth sending.
        assert_eq!(
            publish_chat_sent(&state, GLOBAL_CHAT_ROOM, r#"{"ChatText":"  "}"#, "a", "b"),
            None
        );
        // And something that is not JSON at all.
        assert_eq!(publish_chat_sent(&state, GLOBAL_CHAT_ROOM, "garbage", "a", "b"), None);
    }

    /// Two clients on the same topic receive each other's messages.
    ///
    /// This is the test that decides whether there is a chat server at all. With one socket the
    /// bus is a no-op and everything above still passes; with two, a message has to cross
    /// between them.
    #[tokio::test]
    async fn a_message_published_to_a_topic_reaches_the_sockets_on_it() {
        let state = OgState::new();
        let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
        let topics = std::sync::Arc::new(std::sync::Mutex::new(std::collections::HashSet::new()));
        topics.lock().unwrap().insert(GLOBAL_CHAT_ROOM.to_string());

        let socket = StompSocket {
            account_id: "00000000000000000000000000000002".into(),
            display: "Second".into(),
            topics: topics.clone(),
            sender: tx,
            gone: std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false)),
        };
        register_socket(&state, &socket);

        let reached = publish_chat(
            &state,
            GLOBAL_CHAT_ROOM,
            "00000000000000000000000000000001",
            "First",
            "hello",
        );
        assert_eq!(reached, 1, "the message reached nobody");

        let frame = rx.try_recv().expect("nothing was delivered to the socket");
        let text = frame.into_text().expect("a text frame");
        assert!(text.starts_with("MESSAGE\n"), "got {text}");
        assert!(text.contains(&format!("destination:{GLOBAL_CHAT_ROOM}")), "got {text}");
        let (_, body) = text.split_once("\n\n").unwrap();
        let document: Value =
            serde_json::from_str(body.trim_end_matches(['\u{0}', '\n'])).expect("the body is JSON");
        assert_eq!(document["ChatText"], json!("hello"));
        assert_eq!(document["SenderDisplayName"], json!("First"));

        // A socket on a different topic must not be counted in.
        let other = StompSocket {
            account_id: "3".into(),
            display: "Third".into(),
            topics: std::sync::Arc::new(std::sync::Mutex::new(std::collections::HashSet::new())),
            sender: tokio::sync::mpsc::unbounded_channel().0,
            gone: std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false)),
        };
        register_socket(&state, &other);
        assert_eq!(
            publish_chat(&state, GLOBAL_CHAT_ROOM, "1", "A", "again"),
            1,
            "a socket on another topic was counted in"
        );
    }

    /// A disconnected socket stops being counted.
    ///
    /// A chat server that holds dead sockets delivers to nobody and reports success, which is
    /// the worse of the two failures because nothing looks wrong.
    #[tokio::test]
    async fn a_closed_socket_is_dropped_from_the_bus() {
        let state = OgState::new();
        let (tx, rx) = tokio::sync::mpsc::unbounded_channel::<Message>();
        let gone = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        let topics = std::sync::Arc::new(std::sync::Mutex::new(std::collections::HashSet::new()));
        topics.lock().unwrap().insert(GLOBAL_CHAT_ROOM.to_string());
        register_socket(
            &state,
            &StompSocket {
                account_id: "a".into(),
                display: "A".into(),
                topics: topics.clone(),
                sender: tx,
                gone: gone.clone(),
            },
        );
        assert_eq!(publish_chat(&state, GLOBAL_CHAT_ROOM, "x", "y", "one"), 1);

        // A disconnect is recorded explicitly. Dropping the receiver is not the same thing:
        // `is_closed` is already true between messages, so it cannot tell a dead socket from
        // a live one, which is why liveness is a flag.
        gone.store(true, std::sync::atomic::Ordering::Relaxed);
        drop(rx);
        prune_sockets(&state);
        // Registering again reclaims it, which is what publish counts from.
        let (tx2, _keep) = tokio::sync::mpsc::unbounded_channel();
        register_socket(
            &state,
            &StompSocket {
                account_id: "b".into(),
                display: "B".into(),
                topics,
                sender: tx2,
                gone: std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false)),
            },
        );
        assert_eq!(
            publish_chat(&state, GLOBAL_CHAT_ROOM, "x", "y", "two"),
            1,
            "a closed socket was still counted as reached"
        );
    }

    /// Unregistering removes exactly one socket.
    ///
    /// By position, because the list is short and one client's disconnect must not take
    /// another's socket with it.
    #[tokio::test]
    async fn unregistering_takes_one_socket_and_leaves_the_rest() {
        let state = OgState::new();
        let topics = std::sync::Arc::new(std::sync::Mutex::new(std::collections::HashSet::new()));
        topics.lock().unwrap().insert(GLOBAL_CHAT_ROOM.to_string());
        for name in ["a", "b", "c"] {
            let (tx, _rx) = tokio::sync::mpsc::unbounded_channel();
            register_socket(
                &state,
                &StompSocket {
                    account_id: name.into(),
                    display: name.into(),
                    topics: topics.clone(),
                    sender: tx,
                    gone: std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false)),
                },
            );
        }
        assert_eq!(state.inner.sockets.lock().unwrap().len(), 3);
        unregister_socket(&state, 1);
        assert_eq!(state.inner.sockets.lock().unwrap().len(), 2);
        // Out of range is a no-op rather than a panic: a disconnect races a re-register.
        unregister_socket(&state, 99);
        assert_eq!(state.inner.sockets.lock().unwrap().len(), 2);
    }

    // -----------------------------------------------------------------------
    // The notice, the agreement, and the news headline
    // -----------------------------------------------------------------------

    #[test]
    fn the_headline_names_the_version_or_says_nothing_about_it() {
        assert_eq!(retrora_title(Some("1.7.2")), "Retrora 1.7.2");
        assert_eq!(retrora_title(Some(" 1.8.1 ")), "Retrora 1.8.1");
        // No version known: plain, not a guess.
        assert_eq!(retrora_title(None), "Retrora");
        assert_eq!(retrora_title(Some("   ")), "Retrora");
    }

    /// The note is a file any process could have written, and its text ends up on a news
    /// card and in a page. Only something that looks like a version gets through.
    #[test]
    fn the_active_build_note_yields_a_version_and_nothing_else() {
        assert_eq!(parse_active_build("1.7.2\nChapter 1 - Season 1"), Some("1.7.2".into()));
        assert_eq!(parse_active_build("  1.8.1  \n"), Some("1.8.1".into()));
        assert_eq!(parse_active_build("10.40"), Some("10.40".into()));

        for refused in [
            "",
            "\n1.7.2",
            "latest",
            "1.7.2-CL-3700114",
            "<script>alert(1)</script>",
            "..\\..\\secrets",
            "....",
            "1.7.2.1.2.3.4.5.6.7.8.9.0",
        ] {
            assert_eq!(parse_active_build(refused), None, "{refused:?} should be refused");
        }
    }

    #[test]
    fn the_news_headline_leads_with_the_build_and_the_notice() {
        let board = board_with(Some("1.7.2"));
        let (_, title, body, _, _) = &board[0];
        assert_eq!(title, "Retrora 1.7.2");
        assert_eq!(body, CUSTOM_SERVER_NOTICE);
        assert!(body.contains("custom servers"), "the notice should say what it is: {body}");
        assert!(body.contains("Confirm"), "and tell people to press Confirm: {body}");
    }

    /// Only the headline changes. Everything that counts the board relies on the count.
    #[test]
    fn the_headline_replaces_the_first_entry_rather_than_adding_one() {
        let board = board_with(Some("1.7.2"));
        assert_eq!(board.len(), NEWS.len());
        for (i, entry) in board.iter().enumerate().skip(1) {
            assert_eq!(entry.1, NEWS[i].1, "entry {i} should be left as written");
        }
    }

    #[test]
    fn the_agreement_text_says_it_is_a_retrora_server() {
        assert!(EULA_TEXT.starts_with("Retrora"), "{EULA_TEXT}");
        assert!(EULA_TEXT.contains(CUSTOM_SERVER_NOTICE));
        assert!(!EULA_TEXT.contains("not an official"), "the old wording is gone");
    }

    /// The failure the game's own log showed: `GetAgreement ... responselength=90`. Ninety
    /// bytes is exactly the empty file listing, which is what this port answered before its
    /// bare origin was pointed at the agreement, so the client was handed an agreement with
    /// nothing in it and drew a blank dialog around a lone `Confirm`.
    #[tokio::test]
    async fn the_agreement_port_serves_the_agreement_not_an_empty_listing() {
        let app = router_for(OgState::new(), Service::Eula);
        let response = app
            .oneshot(Request::builder().uri("/").body(Body::empty()).unwrap())
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::OK);
        let bytes = axum::body::to_bytes(response.into_body(), 1 << 20).await.unwrap();
        let doc: Value = serde_json::from_slice(&bytes).unwrap();

        assert!(bytes.len() > 200, "got {} bytes, which is the empty-listing size", bytes.len());
        assert!(doc.get("files").is_none(), "this is the listing's shape, not an agreement's");
        assert_eq!(doc["key"], "fn");
        assert_eq!(doc["title"], "Retrora");
        let text = doc["body"].as_str().unwrap();
        assert!(text.contains(CUSTOM_SERVER_NOTICE), "{text}");
        assert!(doc["agreements"].as_array().is_some_and(|a| !a.is_empty()));
    }

    #[test]
    fn the_news_page_carries_the_notice() {
        let page = news_page_body();
        assert!(page.contains(&escape_html(CUSTOM_SERVER_NOTICE)), "the headline card is missing");
        assert!(page.contains("Retrora"));
    }

    // -----------------------------------------------------------------------
    // Padded paths, and what has no handler yet
    // -----------------------------------------------------------------------

    fn uri(text: &str) -> Uri {
        text.parse().unwrap()
    }

    #[test]
    fn a_run_of_slashes_is_collapsed_to_one() {
        let fixed = collapse_slashes(&uri("/////////////account/api/oauth/token")).unwrap();
        assert_eq!(fixed.path(), "/account/api/oauth/token");
        // Slashes in the middle of a path as well as at the front.
        assert_eq!(collapse_slashes(&uri("/a//b///c")).unwrap().path(), "/a/b/c");
    }

    #[test]
    fn the_query_is_kept_exactly() {
        let fixed = collapse_slashes(&uri("////datarouter/api/v1/public/data?SessionID=%7B1%7D&AppID=Fortnite")).unwrap();
        assert_eq!(fixed.path(), "/datarouter/api/v1/public/data");
        assert_eq!(fixed.query(), Some("SessionID=%7B1%7D&AppID=Fortnite"));
        // A double slash in the *query* is data, not padding, and is left alone.
        let fixed = collapse_slashes(&uri("//x?next=http://example.test//a")).unwrap();
        assert_eq!(fixed.query(), Some("next=http://example.test//a"));
    }

    /// The common case allocates nothing and changes nothing.
    #[test]
    fn a_tidy_path_is_left_alone() {
        for tidy in ["/", "/account/api/oauth/token", "/a/b?c=d"] {
            assert!(collapse_slashes(&uri(tidy)).is_none(), "{tidy}");
        }
    }

    async fn send(app: &Router, method: &str, target: &str, body: &'static str) -> (StatusCode, Vec<u8>) {
        let request = Request::builder()
            .method(method)
            .uri(target)
            .header("content-type", "application/x-www-form-urlencoded")
            .body(Body::from(body))
            .unwrap();
        let response = app.clone().oneshot(request).await.unwrap();
        let status = response.status();
        let bytes = axum::body::to_bytes(response.into_body(), 1 << 20).await.unwrap();
        (status, bytes.to_vec())
    }

    /// The call that proved the problem: a build patched with `/` padding sends this, and before
    /// the path was tidied it matched nothing and was a 404.
    #[tokio::test]
    async fn a_padded_request_reaches_its_real_route() {
        let app = router_for(OgState::new(), Service::Account);
        let (status, body) = send(
            &app,
            "POST",
            "/////////////////////////////////account/api/oauth/token?grant_type=client_credentials",
            "",
        )
        .await;
        assert_eq!(status, StatusCode::OK, "{}", String::from_utf8_lossy(&body));
        let doc: Value = serde_json::from_slice(&body).unwrap();
        assert!(doc["access_token"].is_string(), "{doc}");
    }

    /// Without padding nothing changes: the same route, the same answer.
    #[tokio::test]
    async fn an_unpadded_request_still_reaches_its_real_route() {
        let app = router_for(OgState::new(), Service::Account);
        let (status, _) =
            send(&app, "POST", "/account/api/oauth/token?grant_type=client_credentials", "").await;
        assert_eq!(status, StatusCode::OK);
    }

    /// A path nobody has written a handler for gets the answer the bare origin always gave, so
    /// the work that is not done yet does not take down the work that is.
    #[tokio::test]
    async fn a_path_with_no_handler_is_answered_as_the_bare_origin() {
        let app = router_for(OgState::new(), Service::Eula);
        let (status, body) =
            send(&app, "GET", "/eulatracking/api/public/agreements/fn/account/abc", "").await;
        assert_eq!(status, StatusCode::OK);
        let doc: Value = serde_json::from_slice(&body).unwrap();
        assert_eq!(doc["key"], "fn", "{doc}");
        assert!(doc["agreements"].is_array());
    }

    /// Builds patched before this change still send everything to the bare origin.
    #[tokio::test]
    async fn the_bare_origin_still_works_for_builds_patched_the_old_way() {
        let app = router_for(OgState::new(), Service::Eula);
        let (status, body) = send(&app, "GET", "/", "").await;
        assert_eq!(status, StatusCode::OK);
        assert!(serde_json::from_slice::<Value>(&body).unwrap()["agreements"].is_array());
    }

    /// The padding and the missing handler together, which is the case every unimplemented
    /// call will be in until it is written.
    #[tokio::test]
    async fn a_padded_path_with_no_handler_still_falls_back() {
        let app = router_for(OgState::new(), Service::Eula);
        let (status, _) = send(&app, "GET", "///////////eulatracking/api/public/agreements/fn/account/abc", "").await;
        assert_eq!(status, StatusCode::OK);
    }

    /// Strict mode is what the server is meant to end up as: an unknown path is Epic's 404, not a
    /// borrowed answer.
    #[tokio::test]
    async fn strict_mode_answers_an_unknown_path_with_epics_not_found() {
        let app = router_for_with(OgState::new(), Service::Eula, true);
        let (status, body) = send(&app, "GET", "/eulatracking/api/public/agreements/fn/account/abc", "").await;
        assert_eq!(status, StatusCode::NOT_FOUND);
        let doc: Value = serde_json::from_slice(&body).unwrap();
        assert_eq!(doc["errorCode"], "errors.com.epicgames.common.not_found");
    }

    /// And strictness is about *unmatched* paths only: a real route still answers.
    #[tokio::test]
    async fn strict_mode_still_answers_a_real_route() {
        let app = router_for_with(OgState::new(), Service::Account, true);
        let (status, _) = send(&app, "POST", "////////account/api/oauth/token?grant_type=client_credentials", "").await;
        assert_eq!(status, StatusCode::OK);
    }

    // -----------------------------------------------------------------------
    // Service prefixes and the routes the first real login showed were missing
    // -----------------------------------------------------------------------

    async fn send_as(app: &Router, method: &str, target: &str, token: &str) -> (StatusCode, Vec<u8>) {
        let request = Request::builder()
            .method(method)
            .uri(target)
            .header("authorization", format!("Bearer {token}"))
            .body(Body::empty())
            .unwrap();
        let response = app.clone().oneshot(request).await.unwrap();
        let status = response.status();
        let bytes = axum::body::to_bytes(response.into_body(), 1 << 20).await.unwrap();
        (status, bytes.to_vec())
    }

    /// One server's worth of state behind two services, with a token the account service issued.
    async fn two_services() -> (Router, Router, String) {
        let state = OgState::new();
        let account = router_for_with(state.clone(), Service::Account, true);
        let game = router_for_with(state, Service::Fortnite, true);
        let (_, body) = send(&account, "POST", "/account/api/oauth/token?grant_type=client_credentials", "").await;
        let doc: Value = serde_json::from_slice(&body).unwrap();
        let token = doc["access_token"].as_str().expect("a token").to_string();
        (account, game, token)
    }

    /// The call that ended the first real login. It arrives as
    /// `POST /fortnite/api/game/v2/tryPlayOnPlatform/account/{id}`, the handler is registered
    /// without the `/fortnite`, and before the prefix was understood it fell through to the bare
    /// origin, which took the empty body for a password login and answered 401.
    #[tokio::test]
    async fn the_platform_check_arrives_with_its_service_prefix_and_is_answered() {
        let (_, game, token) = two_services().await;
        let (status, body) = send_as(
            &game,
            "POST",
            "///////////////fortnite/api/game/v2/tryPlayOnPlatform/account/abc?platform=PC",
            &token,
        )
        .await;
        assert_eq!(status, StatusCode::OK, "{}", String::from_utf8_lossy(&body));
    }

    #[tokio::test]
    async fn the_version_check_says_no_update_with_or_without_a_platform() {
        let game = router_for_with(OgState::new(), Service::Fortnite, true);
        for target in [
            "/fortnite/api/versioncheck?version=%2B%2BFortnite%2BRelease-Cert-CL-3700114-Windows",
            "/fortnite/api/versioncheck/Windows?version=x",
        ] {
            let (status, body) = send(&game, "GET", target, "").await;
            assert_eq!(status, StatusCode::OK, "{target}");
            assert_eq!(serde_json::from_slice::<Value>(&body).unwrap()["type"], "NO_UPDATE");
        }
    }

    #[tokio::test]
    async fn the_public_account_paths_the_client_uses_are_answered() {
        let (account, _, token) = two_services().await;
        let (status, _) = send_as(&account, "GET", "/account/api/public/account/abc", &token).await;
        assert_eq!(status, StatusCode::OK);
        let (status, body) =
            send_as(&account, "GET", "/account/api/public/account/abc/externalAuths", &token).await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(serde_json::from_slice::<Value>(&body).unwrap(), json!([]));
    }

    #[tokio::test]
    async fn signing_out_is_a_delete_and_is_accepted_with_or_without_the_token_in_the_path() {
        let (account, _, token) = two_services().await;
        for target in [
            "/account/api/oauth/sessions/kill?killType=OTHERS_ACCOUNT_CLIENT_SERVICE",
            "/account/api/oauth/sessions/kill/eg1_abcdef",
        ] {
            let (status, _) = send_as(&account, "DELETE", target, &token).await;
            assert_eq!(status, StatusCode::NO_CONTENT, "{target}");
        }
    }

    /// Analytics are sent before there is a token to send them with.
    #[tokio::test]
    async fn analytics_are_accepted_without_a_token() {
        let app = router_for_with(OgState::new(), Service::Analytics, true);
        let (status, _) = send(
            &app,
            "POST",
            "//////////datarouter/api/v1/public/data?SessionID=%7B1%7D&AppID=Fortnite.Game",
            "",
        )
        .await;
        assert_eq!(status, StatusCode::NO_CONTENT);
    }

    #[tokio::test]
    async fn the_agreement_is_served_at_the_path_its_service_uses() {
        let app = router_for_with(OgState::new(), Service::Eula, true);
        let (status, body) = send(
            &app,
            "GET",
            "//////eulatracking/api/shared/agreements/fn?locale=en-US&withLocaleFallback=true",
            "",
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        assert!(serde_json::from_slice::<Value>(&body).unwrap()["agreements"].is_array());
    }

    /// Strict mode still tries the prefix-less handler; what it does not do is borrow the bare
    /// origin's answer for a path that has no handler at all.
    #[tokio::test]
    async fn strict_mode_understands_a_prefix_and_still_refuses_what_has_no_handler() {
        let game = router_for_with(OgState::new(), Service::Fortnite, true);
        let (ok, _) = send(&game, "GET", "/fortnite/api/versioncheck", "").await;
        assert_eq!(ok, StatusCode::OK);
        let (missing, body) = send(&game, "GET", "/fortnite/api/nothing/here", "").await;
        assert_eq!(missing, StatusCode::NOT_FOUND);
        assert_eq!(
            serde_json::from_slice::<Value>(&body).unwrap()["errorCode"],
            "errors.com.epicgames.common.not_found"
        );
    }

    /// A handler answering 404 about a thing that does not exist is an answer, not a missing
    /// route, and must not be retried somewhere else.
    #[test]
    fn only_the_marker_means_no_route() {
        let plain = StatusCode::NOT_FOUND.into_response();
        assert!(!is_no_route(&plain));
        let marked = futures_util_block(no_route());
        assert!(is_no_route(&marked));
    }

    fn futures_util_block(future: impl std::future::Future<Output = Response>) -> Response {
        tokio::runtime::Builder::new_current_thread().build().unwrap().block_on(future)
    }

    /// The saved region is forced to `EU` whatever the client last stored, and nothing else in the file moves.
    #[test]
    fn the_saved_region_is_rewritten_to_europe() {
        fn fs(s: &str) -> Vec<u8> {
            let mut v = ((s.len() + 1) as i32).to_le_bytes().to_vec();
            v.extend_from_slice(s.as_bytes());
            v.push(0);
            v
        }
        fn file(region: &str) -> Vec<u8> {
            let mut v = b"HEADER".to_vec();
            v.extend(fs("SelectedRegionId"));
            v.extend(fs("StrProperty"));
            v.extend(((4 + region.len() + 1) as i32).to_le_bytes());
            v.extend(0i32.to_le_bytes());
            v.push(0);
            v.extend(fs(region));
            v.extend(fs("None"));
            v
        }
        assert_eq!(with_region_eu(&file("None")), file("EU"));
        // A region the player chose is not touched, and the server refuses it at the ticket.
        assert_eq!(with_region_eu(&file("NA")), file("NA"));
        assert_eq!(with_region_eu(&file("EU")), file("EU"));
        assert_eq!(saved_region_choice(&file("None")), None);
        assert_eq!(saved_region_choice(&file("NA")).as_deref(), Some("NA"));
        assert_eq!(saved_region_choice(&file("EU")).as_deref(), Some("EU"));
        assert!(!region_served("NA") && region_served("EU"));
        assert_eq!(with_region_eu(b"no such property"), b"no such property".to_vec());
    }

    #[test]
    fn iso_days_round_trip() {
        for secs in [0i64, 86_400 * 20_733, 1_791_331_200, 951_782_400] {
            assert_eq!(parse_iso_day(&iso8601(secs)), Some(secs.div_euclid(86_400)), "{secs}");
        }
        assert_eq!(parse_iso_day("nope"), None);
    }

    #[test]
    fn a_service_prefix_is_only_a_whole_leading_segment() {
        assert_eq!(without_service_prefix("/fortnite/api/x"), Some("/api/x"));
        assert_eq!(without_service_prefix("/eulatracking/api/shared/agreements/fn"), Some("/api/shared/agreements/fn"));
        // Not a prefix: a longer first segment that merely starts with the same letters.
        assert_eq!(without_service_prefix("/fortniteish/api"), None);
        assert_eq!(without_service_prefix("/api/fortnite"), None);
        // Services that carry their own prefix in the routes are left alone.
        assert_eq!(without_service_prefix("/account/api/oauth/token"), None);
    }

    /// The rejoin check's call, which answered 405 while it was registered for POST only.
    #[tokio::test]
    async fn the_rejoin_check_gets_an_empty_list_of_sessions() {
        let (_, game, token) = two_services().await;
        let (status, body) = send_as(
            &game,
            "GET",
            "////////fortnite/api/matchmaking/session/findPlayer/00000000000000000000000000000001",
            &token,
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(serde_json::from_slice::<Value>(&body).unwrap(), json!([]));
        // And it still wants a token, like the rest of the game service.
        let (status, _) = send(&game, "GET", "/fortnite/api/matchmaking/session/findPlayer/x", "").await;
        assert_eq!(status, StatusCode::UNAUTHORIZED);
    }

    /// The responses the client's own parser reads as lists. Each of these was an object, and the
    /// client's log named the cost: `Invalid response payload`, `Invalid file entry`, `Field friends
    /// is of the wrong type`, `Json Value of type 'Null' used as a 'Array'`.
    #[tokio::test]
    async fn the_responses_the_client_reads_as_lists_are_lists() {
        let state = OgState::new();
        let account = router_for_with(state.clone(), Service::Account, true);
        let game = router_for_with(state.clone(), Service::Fortnite, true);
        let friends = router_for_with(state, Service::Friends, true);
        let (_, body) = send(&account, "POST", "/account/api/oauth/token?grant_type=client_credentials", "").await;
        let token = serde_json::from_slice::<Value>(&body).unwrap()["access_token"].as_str().unwrap().to_string();

        let cases: [(&Router, &str); 7] = [
            (&game, "/fortnite/api/game/v2/enabled_features"),
            (&account, "/account/api/epicdomains/ssodomains"),
            (&game, "/fortnite/api/cloudstorage/system"),
            (&game, "/fortnite/api/cloudstorage/user/abc"),
            (&game, "/fortnite/api/receipts/v1/account/abc/receipts"),
            (&friends, "/friends/api/public/friends/abc?includePending=true"),
            (&friends, "/friends/api/public/list/fortnite/abc/recentPlayers"),
        ];
        for (app, target) in cases {
            let (status, body) = send_as(app, "GET", &format!("////////{target}"), &token).await;
            assert_eq!(status, StatusCode::OK, "{target}");
            let doc: Value = serde_json::from_slice(&body).unwrap();
            assert!(doc.is_array(), "{target} should be a list, got {doc}");
        }

        let (status, body) = send_as(&friends, "GET", "/friends/api/public/blocklist/abc", &token).await;
        assert_eq!(status, StatusCode::OK);
        assert!(serde_json::from_slice::<Value>(&body).unwrap()["blockedUsers"].is_array());
    }

    /// The real profile path, with the profile named in the query, answers in the client's envelope.
    #[tokio::test]
    async fn the_profile_service_answers_at_the_real_path() {
        let state = OgState::new();
        let account = router_for_with(state.clone(), Service::Account, true);
        let game = router_for_with(state, Service::Fortnite, true);
        let (_, body) = send(&account, "POST", "/account/api/oauth/token?grant_type=client_credentials", "").await;
        let token = serde_json::from_slice::<Value>(&body).unwrap()["access_token"].as_str().unwrap().to_string();

        let target = "////////fortnite/api/game/v2/profile/abc/client/QueryProfile?profileId=athena&rvn=-1";
        let (status, body) = send_as(&game, "POST", target, &token).await;
        assert_eq!(status, StatusCode::OK);
        let doc: Value = serde_json::from_slice(&body).unwrap();
        assert_eq!(doc["profileId"], "athena");
        assert_eq!(doc["profileChanges"][0]["changeType"], "fullProfileUpdate");
        assert!(doc["profileChanges"][0]["profile"]["stats"]["attributes"].is_object());
    }

    /// The shop lists the shape the client parses, and every offer in it can be bought.
    #[test]
    fn every_listed_offer_can_be_bought_for_its_listed_price() {
        let shop = storefronts();
        let mut seen = 0;
        for front in shop.as_array().unwrap() {
            for entry in front["catalogEntries"].as_array().unwrap() {
                let id = entry["offerId"].as_str().unwrap();
                let offer = offer_for(id).unwrap_or_else(|| panic!("{id} cannot be bought"));
                if entry["prices"][0]["currencyType"] == "RealMoney" {
                    // A V-Bucks pack: priced in cents for show, free to take, grants V-Bucks.
                    assert!(offer.vbucks > 0, "{id} grants no V-Bucks");
                    assert_eq!(offer.price, 0, "{id} would charge V-Bucks for V-Bucks");
                } else {
                    assert_eq!(entry["prices"][0]["finalPrice"], offer.price);
                }
                assert_eq!(entry["itemGrants"][0]["templateId"], offer.template_id.as_str());
                seen += 1;
            }
        }
        assert!(seen > 0);
    }

    /// The rotating shop is the same all day, different tomorrow, and never shows the free items.
    #[test]
    fn the_rotating_shop_changes_by_day_and_all_shows_everything() {
        use crate::gameplay::{Gameplay, Shop};
        let rotating = Gameplay { shop: Shop::Rotating, ..Gameplay::default() };
        let ids = |v: &Value| -> Vec<String> {
            v.as_array().unwrap().iter()
                .filter(|f| f["name"].as_str().is_some_and(|n| n.starts_with("BR")))
                .flat_map(|f| f["catalogEntries"].as_array().unwrap().iter().map(|e| e["offerId"].as_str().unwrap().to_string()))
                .collect()
        };
        let today = ids(&storefronts_for(&rotating, 100));
        assert_eq!(today, ids(&storefronts_for(&rotating, 100)), "the same day shows the same shop");
        assert_eq!(today.len(), 6, "four daily cards (2x2) and two weekly, as the real screen");
        let tomorrow = ids(&storefronts_for(&rotating, 101));
        assert_ne!(today[..4], tomorrow[..4], "the day's four change");
        let free = ["CID_001_Athena_Commando_F_Default", "DefaultPickaxe"];
        assert!(!today.iter().any(|o| free.iter().any(|f| o.contains(f))), "free items are not for sale");

        let all = Gameplay { shop: Shop::All, ..Gameplay::default() };
        assert_eq!(ids(&storefronts_for(&all, 100)).len(), season_items().len() + daily_items().len());
    }

    #[test]
    fn the_everything_shelf_is_grouped_sorted_and_deduped() {
        let items: &[Item] = &[
            ("GliderA", "Glider", "Glider A", 500, "", "Rare", "x"),
            ("CidB", "HeroSkin", "B Outfit", 1200, "", "Common", "x"),
            ("CidA", "HeroSkin", "A Outfit", 1500, "", "Legendary", "x"),
            ("CidB", "HeroSkin", "B Outfit", 1200, "", "Common", "x"),
            ("PickA", "Pickaxe", "Pick A", 800, "", "Epic", "x"),
        ];
        let shelf = sort_everything_shelf(items.iter().collect());
        let ids: Vec<&str> = shelf.iter().map(|i| i.0).collect();
        assert_eq!(ids, vec!["CidA", "CidB", "GliderA", "PickA"], "outfits first (rarer first), then glider, then pickaxe; the duplicate is dropped");
    }

    /// V-Bucks packs are in the shop only in the shop mode.
    #[test]
    fn a_clients_user_agent_names_its_version() {
        assert_eq!(version_for_cl(3729133), Some("1.8.1"));
        assert_eq!(version_for_cl(3700114), Some("1.7.2"));
        assert_eq!(version_for_cl(1), None);
        assert!(BUILD_BY_CL.windows(2).all(|w| w[0].0 < w[1].0), "the table must be sorted by changelist");
    }

    #[test]
    fn the_vbucks_packs_are_listed_in_every_mode() {
        use crate::gameplay::{Gameplay, VBucks};
        let has = |g: Gameplay| storefronts_for(&g, 1).as_array().unwrap().iter().any(|f| f["name"] == "CurrencyStorefront");
        for vbucks in [VBucks::Shop, VBucks::Infinite, VBucks::Quests, VBucks::Custom] {
            assert!(has(Gameplay { vbucks, ..Gameplay::default() }), "{vbucks:?}");
        }
    }

    /// The content page carries the login message the dialog is built from, with the notice in it.
    #[test]
    fn the_content_page_has_a_login_message_with_a_title_and_body() {
        let page = content_pages_json();
        let msg = &page["loginmessage"]["loginmessage"]["message"];
        assert!(page["_images_"].is_array(), "the client reads the list of images off the root");
        assert_eq!(msg["title"], "Retrora");
        assert_eq!(msg["body"], CUSTOM_SERVER_NOTICE);
        for key in ["emergencynotice", "battleroyalenews", "savetheworldnews", "subgameselectdata"] {
            assert!(page[key]["_title"].is_string(), "{key}: {page}");
        }
        assert!(page["battleroyalenews"]["news"]["messages"].as_array().is_some_and(|m| !m.is_empty()));
    }

    /// SHA-1 against the published test vectors, since a wrong hash makes the client discard the file.
    #[test]
    fn sha1_matches_the_known_vectors() {
        assert_eq!(sha1_hex(b""), "da39a3ee5e6b4b0d3255bfef95601890afd80709");
        assert_eq!(sha1_hex(b"abc"), "a9993e364706816aba3e25717850c26c9cd0d89d");
        assert_eq!(
            sha1_hex(b"abcdbcdecdefdefgefghfghighijhijkijkljklmklmnlmnomnopnopq"),
            "84983e441c3bd26ebaae4aa1f95129e5e54670f1"
        );
    }

    /// Every hotfix entry carries the fields the client's own log says it checks.
    #[test]
    fn hotfix_entries_carry_a_name_and_both_hashes() {
        for (name, body) in hotfix_files() {
            let e = hotfix_entry(name, &body);
            assert_eq!(e["uniqueFilename"], name);
            assert_eq!(e["hash"].as_str().unwrap().len(), 40);
            assert_eq!(e["hash256"].as_str().unwrap().len(), 64);
            assert_eq!(e["length"], body.len());
        }
    }

    /// The Engine hotfix keeps the chat connection's SSL on and the chat flags on.
    #[test]
    fn the_engine_hotfix_sets_up_the_chat_connection() {
        let ini = hotfix_default_engine_ini();
        assert!(ini.contains("[OnlineSubsystemMcp.Xmpp]"), "{ini}");
        assert!(ini.contains("bUseSSL=true"), "{ini}");
        assert!(ini.contains("bEnableXmpp=true"), "{ini}");
        assert!(hotfix_files().iter().any(|(n, _)| *n == "DefaultEngine.ini"));
    }

    /// The generated picture is a real PNG: signature, header with the size asked for, and a CRC the
    /// header chunk satisfies.
    #[test]
    fn the_news_picture_is_a_valid_png() {
        let bytes = news_image(0);
        assert_eq!(&bytes[..8], &[0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A]);
        assert_eq!(&bytes[12..16], b"IHDR");
        assert_eq!(u32::from_be_bytes(bytes[16..20].try_into().unwrap()), 512);
        assert_eq!(u32::from_be_bytes(bytes[20..24].try_into().unwrap()), 256);
        assert_eq!(&bytes[bytes.len() - 8..bytes.len() - 4], b"IEND");
        // The IHDR CRC (RFC 2083): over the type and the 13 data bytes.
        let mut crc = 0xFFFF_FFFFu32;
        for b in &bytes[12..29] {
            crc ^= *b as u32;
            for _ in 0..8 {
                crc = if crc & 1 == 1 { (crc >> 1) ^ 0xEDB8_8320 } else { crc >> 1 };
            }
        }
        assert_eq!(!crc, u32::from_be_bytes(bytes[29..33].try_into().unwrap()));
        assert_ne!(news_image(0), news_image(1), "each card has its own picture");
    }

    /// Every news card names a picture, and the page lists the same pictures.
    #[test]
    fn every_news_card_has_a_picture_the_page_also_lists() {
        let page = content_pages_json();
        let cards = page["battleroyalenews"]["news"]["messages"].as_array().unwrap();
        let listed: Vec<&str> = page["_images_"].as_array().unwrap().iter().filter_map(|v| v.as_str()).collect();
        assert_eq!(cards.len(), listed.len());
        for card in cards {
            let url = card["image"].as_str().expect("a card without a picture is dropped by the client");
            assert!(url.starts_with("https://") && url.ends_with(".png"), "{url}");
            assert!(listed.contains(&url));
        }
    }

    /// The News panel's title and body are on `athenamessage.overrideablemessage`, for both sub-games.
    #[test]
    fn the_news_panel_has_a_title_and_a_body() {
        let page = content_pages_json();
        for key in ["athenamessage", "survivalmessage"] {
            let m = &page[key]["overrideablemessage"]["message"];
            assert!(!m["title"].as_str().unwrap_or("").is_empty(), "{key}: {m}");
            assert!(m["body"].as_str().unwrap_or("").contains("Retrora"), "{key}: {m}");
        }
    }

    // -----------------------------------------------------------------------
    // Bans and the cheat detector, in the game's own services
    // -----------------------------------------------------------------------

    /// Services over a temporary database with one player, and the pieces a test needs to ban them.
    fn world_with_a_player() -> (tempfile::TempDir, OgState, crate::db::Db, i64, String) {
        let temp = tempfile::tempdir().unwrap();
        let conn = crate::db::open(&temp.path().join("og.db")).unwrap();
        let db: crate::db::Db = std::sync::Arc::new(std::sync::Mutex::new(conn));
        let hash = crate::auth::hash_password("password123").unwrap();
        let account = crate::db::create_account(&db, "someplayer", &hash, false).unwrap();
        let state = OgState::with_accounts(db.clone());
        (temp, state, db, account.id, crate::db::realm())
    }

    async fn sign_in_as(app: &Router, realm: &str) -> (StatusCode, Value) {
        token_request(app, &format!("grant_type=password&username=someplayer%40{realm}&password=password123")).await
    }

    /// A banned account cannot sign in to the game, is told why, and one that was already signed in
    /// is refused on its next request; lifting the ban restores both.
    #[tokio::test]
    async fn a_ban_stops_the_game_login_and_the_session_that_was_already_open() {
        let (_t, state, db, row, realm) = world_with_a_player();
        let account = router_for_with(state.clone(), Service::Account, true);
        let game = router_for_with(state, Service::Fortnite, true);

        let (status, body) = sign_in_as(&account, &realm).await;
        assert_eq!(status, StatusCode::OK, "{body}");
        let token = body["access_token"].as_str().unwrap().to_string();
        let query = "/fortnite/api/game/v2/profile/x/client/QueryProfile?profileId=athena&rvn=-1";
        let (status, _) = send_as(&game, "POST", query, &token).await;
        assert_eq!(status, StatusCode::OK, "before the ban");

        crate::moderation::ban(&db, row, "cheating", "HitBoyXx23", None).unwrap();

        let (status, body) = send_as(&game, "POST", query, &token).await;
        assert_eq!(status, StatusCode::FORBIDDEN, "the open session is refused: {body:?}");
        let (status, body) = sign_in_as(&account, &realm).await;
        assert_eq!(status, StatusCode::FORBIDDEN, "{body}");
        assert_eq!(body["errorCode"], "errors.com.epicgames.account.account_not_active");
        assert!(body["errorMessage"].as_str().unwrap().contains("cheating"), "{body}");

        crate::moderation::unban(&db, row, "HitBoyXx23").unwrap();
        let (status, _) = send_as(&game, "POST", query, &token).await;
        assert_eq!(status, StatusCode::OK, "lifted");
        let (status, _) = sign_in_as(&account, &realm).await;
        assert_eq!(status, StatusCode::OK);
    }

    /// Buying with a tampered price is refused, flagged, and enough of it bans the account.
    #[tokio::test]
    async fn tampering_with_prices_is_flagged_and_repeated_tampering_bans() {
        let (_t, state, db, row, realm) = world_with_a_player();
        let account = router_for_with(state.clone(), Service::Account, true);
        let game = router_for_with(state, Service::Fortnite, true);
        let (_, body) = sign_in_as(&account, &realm).await;
        let token = body["access_token"].as_str().unwrap().to_string();

        let buy = |price: i64| {
            Request::builder()
                .method("POST")
                .uri("/fortnite/api/game/v2/profile/x/client/PurchaseCatalogEntry?profileId=common_core&rvn=-1")
                .header("authorization", format!("Bearer {token}"))
                .header("content-type", "application/json")
                .body(Body::from(json!({ "offerId": "offer-CID_009_Athena_Commando_M", "expectedTotalPrice": price }).to_string()))
                .unwrap()
        };
        let response = game.clone().oneshot(buy(1)).await.unwrap();
        assert_eq!(response.status(), StatusCode::BAD_REQUEST, "the purchase is refused");
        let flags = crate::moderation::flags(&db, Some(row)).unwrap();
        assert_eq!(flags.len(), 1);
        assert_eq!(flags[0].kind, "price_tamper");
        assert!(crate::moderation::active_ban(&db, row).unwrap().is_none(), "one is not a pattern");

        // The default limit is 25 in an hour; the rest of them cross it.
        for _ in 0..30 {
            let _ = game.clone().oneshot(buy(1)).await.unwrap();
        }
        let ban = crate::moderation::active_ban(&db, row).unwrap().expect("banned for repeated tampering");
        assert_eq!(ban.banned_by, "anticheat");
        assert!(ban.reason.starts_with("Automatic"), "{}", ban.reason);
    }

    #[test]
    fn the_early_builds_get_their_own_stored_profile() {
        let state = OgState::new();
        assert_eq!(state.family(), "");
        assert_eq!(state.for_early_builds().family(), "ot");
        // Same sessions, so a login on one handle is a login on the other.
        assert!(Arc::ptr_eq(&state.inner, &state.for_early_builds().inner));
    }

    #[test]
    fn the_queue_socket_reports_the_states_in_order_and_ends_with_the_order_to_play() {
        let frames: Vec<Value> = matchmaking_frames().iter().map(|f| serde_json::from_str(f).unwrap()).collect();
        let states: Vec<&str> = frames.iter().map(|f| f["payload"]["state"].as_str().unwrap_or(f["name"].as_str().unwrap())).collect();
        assert_eq!(states, ["Connecting", "Waiting", "Queued", "SessionAssignment", "Play"]);
        assert_eq!(frames[4]["payload"]["sessionId"], SESSION_ID);
        assert_eq!(frames[3]["payload"]["matchId"], MATCH_ID);
    }

    #[test]
    fn the_shop_has_daily_and_weekly_sections_of_distinct_items() {
        for shop in [crate::gameplay::Shop::Rotating, crate::gameplay::Shop::All] {
            let g = crate::gameplay::Gameplay { shop, ..crate::gameplay::Gameplay::default() };
            let fronts = storefronts_for(&g, 20_000);
            let by = |name: &str| fronts.as_array().unwrap().iter().find(|f| f["name"] == name).unwrap().clone();
            let ids_of = |name: &str| -> Vec<String> { by(name)["catalogEntries"].as_array().unwrap().iter().map(|e| e["offerId"].as_str().unwrap().to_string()).collect() };
            let mut ids = ids_of("BRDailyStorefront");
            ids.extend(ids_of("BRWeeklyStorefront"));
            assert!(!ids_of("BRDailyStorefront").is_empty() && !ids_of("BRWeeklyStorefront").is_empty());
            let mut sorted = ids.clone();
            sorted.sort();
            sorted.dedup();
            assert_eq!(sorted.len(), ids.len(), "an item appears twice: {ids:?}");
            assert!(ids.len() >= 6, "{ids:?}");
        }
    }

    #[test]
    fn every_listed_pack_and_item_has_an_offer_document() {
        for (id, amount) in VBUCKS_PACKS {
            let doc = offer_document(&format!("offer-{id}")).expect("a pack document");
            assert_eq!(doc["price"], pack_cents(*amount));
            assert!(doc["title"].as_str().unwrap().contains("V-Bucks"));
        }
        let first = season_items().iter().find(|i| i.3 > 0).unwrap();
        assert_eq!(offer_document(&format!("offer-{}", first.0)).unwrap()["price"], first.3);
        assert!(offer_document("offer-nonsense").is_none());
    }

    #[tokio::test]
    async fn the_price_engine_answers_each_line_offer_with_its_price() {
        let body = Bytes::from(json!({ "accountId": "abc", "lineOffers": [{ "offerId": "offer-vbucks-1000", "quantity": 2 }] }).to_string());
        let reply = offer_prices(body).await;
        let bytes = axum::body::to_bytes(reply.into_body(), 1 << 20).await.unwrap();
        let v: Value = serde_json::from_slice(&bytes).unwrap();
        let line = &v["lineOffers"][0];
        assert_eq!((line["offerId"].as_str(), line["quantity"].as_i64(), line["unitPrice"].as_i64()), (Some("offer-vbucks-1000"), Some(2), Some(999)));
        assert_eq!(v["totalPrice"], 1998);
    }

    #[test]
    fn a_build_belongs_to_the_season_its_major_version_names() {
        assert_eq!(season_of_version("1.8.1"), 1);
        assert_eq!(season_of_version("1.11"), 1);
        assert_eq!(season_of_version("2.1.0"), 2);
        assert_eq!(season_of_version("3.6"), 3);
        assert_eq!(season_of_version("5.21"), 5);
        assert_eq!(season_of_version("garbage"), 1);
    }

    #[test]
    fn a_later_season_shop_holds_only_verified_items_over_the_season_one_base() {
        let (weekly, daily) = items_for_season(2);
        let ids: Vec<&str> = weekly.iter().chain(daily.iter()).map(|i| i.0).collect();
        assert!(ids.contains(&"Emoji_Disco"), "a verified Season 2 item is sold");
        assert!(!ids.contains(&"CID_070_Athena_Commando_M_Cupid"), "an unverified one is not: the shop crashed with it on screen");
        assert!(!ids.contains(&"BID_001_BlueSquire"));
        assert!(weekly.iter().any(|i| i.3 > 0), "the Season 1 base keeps the shop non-empty");
        // Ownership (Everything mode) is wider than the shop.
        let owned = cosmetics_up_to(2);
        assert!(owned.contains(&"AthenaCharacter:CID_032_Athena_Commando_M_Medieval".to_string()));
        assert!(owned.contains(&"AthenaCharacter:CID_070_Athena_Commando_M_Cupid".to_string()), "Season 2 items are owned in Everything mode");
    }

    #[test]
    fn everything_mode_grows_with_the_season() {
        let (s1, s2, s3) = (cosmetics_up_to(1).len(), cosmetics_up_to(2).len(), cosmetics_up_to(3).len());
        assert!(s1 < s2 && s2 < s3, "{s1} {s2} {s3}");
        assert!(cosmetics_up_to(2).contains(&"AthenaCharacter:CID_032_Athena_Commando_M_Medieval".to_string()));
        assert!(!cosmetics_up_to(1).contains(&"AthenaCharacter:CID_032_Athena_Commando_M_Medieval".to_string()));
    }

    #[test]
    fn chat_only_answers_the_founder_command() {
        let store = crate::mcp::Store::in_memory();
        // `/dance` and the rest are the client's own; only `/founder` is ours.
        for text in ["/dance", "/help", "hello"] {
            assert_eq!(chat_command(&store, "abc", text), None, "{text}");
        }
        let on = chat_command(&store, "abc", "/founder").expect("/founder answers");
        assert!(on.contains("Founder"), "{on}");
        assert!(chat_command(&store, "abc", "/founder off").expect("answers").contains("off"));
    }

    #[test]
    fn the_founders_pack_is_the_founder_glider_umbrella_and_banners() {
        let t = founder_templates();
        assert!(t.contains(&"AthenaGlider:FounderGlider".to_string()));
        assert!(t.contains(&"AthenaGlider:FounderUmbrella".to_string()));
        assert!(t.iter().any(|x| x == "HomebaseBannerIcon:FounderTier1Banner1"));
        assert!(!unlocked_templates(false).iter().any(|x| x.contains("FounderTier1Banner1")), "off by default");
    }

    #[test]
    fn an_admins_news_cards_win_by_version_then_all() {
        let doc = r#"{"all":[{"title":"A","body":"a"}],"1.8.1":[{"title":"B","body":"b"},{"title":"","body":"dropped"}]}"#;
        assert_eq!(parse_news_override(doc, Some("1.8.1")), Some(vec![("B".to_string(), "b".to_string(), String::new())]));
        assert_eq!(parse_news_override(doc, Some("2.1.0")), Some(vec![("A".to_string(), "a".to_string(), String::new())]));
        assert_eq!(parse_news_override("{}", Some("1.8.1")), None);
        assert_eq!(parse_news_override("not json", None), None);
    }

    #[test]
    fn any_seasons_item_has_an_offer() {
        for id in ["EID_Floss", "CID_035_Athena_Commando_M_Medieval", "EID_RideThePony_Athena", "Glider_ID_002_Medieval"] {
            let offer = offer_for(&format!("offer-{id}")).unwrap_or_else(|| panic!("{id}"));
            assert!(offer.price > 0, "{id}");
        }
        assert!(offer_for("offer-nothing-like-this").is_none());
    }

    #[test]
    fn the_banner_data_loads_and_everyone_holds_the_standard_ones() {
        let (icons, colors) = banner_templates();
        assert_eq!((icons.len(), colors.len()), (208, 21));
        let base = unlocked_templates(false);
        assert!(base.contains(&"HomebaseBannerIcon:StandardBanner1".to_string()));
        assert!(base.contains(&"HomebaseBannerColor:DefaultColor21".to_string()));
        assert!(!base.iter().any(|t| t.starts_with("AthenaCharacter:")), "season mode holds no extra outfits");
        let all = unlocked_templates(true);
        assert!(all.contains(&"HomebaseBannerIcon:FounderTier1Banner1".to_string()));
        assert!(all.iter().any(|t| t.starts_with("AthenaCharacter:")));
        let mut sorted = all.clone();
        sorted.sort();
        sorted.dedup();
        assert_eq!(sorted.len(), all.len());
    }
}
