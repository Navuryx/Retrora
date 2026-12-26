//! Client for a Retrora backend: sign-in, the online roster, and server-hosted builds.
//!
//! Only used when a backend address is configured; everything else in the launcher works
//! offline. Tokens are held in memory and the refresh token is kept on disk through
//! Windows DPAPI, so signing in survives a restart without storing a bearer token in the
//! clear.

use crate::auth::Secrets;
use reqwest::blocking::Client;
use serde::{Deserialize, Serialize};
use std::time::Duration;

#[derive(Clone, Serialize, Deserialize)]
pub struct Session {
    pub username: String,
    pub access: String,
    pub refresh: String,
}

#[derive(Clone, Debug, Deserialize)]
pub struct OnlinePlayer {
    pub username: String,
    pub status: String,
    #[serde(default)]
    pub seconds_ago: i64,
}

#[derive(Clone, Debug, Deserialize)]
pub struct ServerBuild {
    #[serde(default)]
    pub platform: crate::catalog::BuildPlatform,
    pub id: String,
    pub name: String,
    #[serde(default)]
    pub game: String,
    #[serde(default)]
    pub season: String,
    #[serde(default)]
    pub description: String,
    /// Path returned by the server; resolved against the configured address.
    pub manifest_url: String,
    #[serde(default)]
    pub bytes: u64,
}

#[derive(Deserialize)]
struct Problem {
    error: ProblemBody,
}

#[derive(Deserialize)]
struct ProblemBody {
    #[serde(default)]
    message: String,
}

/// Active TOTP QR enrollment data returned by `POST /api/v1/me/authenticator/begin`.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct AuthenticatorSetup {
    pub epoch: u64,
    pub secret: String,
    pub otpauth: String,
    pub qr_svg: String,
}

/// This account's Discord (`Backend::discord_status`).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct DiscordState {
    pub linked: bool,
    pub name: String,
    pub two_factor: bool,
}

/// What finishing on Discord's authorize page did.
#[derive(Debug, PartialEq)]
pub enum DiscordDone {
    SignedIn,
    Linked,
}

/// What a password sign-in needs next.
#[derive(Debug, PartialEq)]
pub enum SignIn {
    Done,
    /// The account has Discord two-factor: the bot DMed a code for this challenge.
    DiscordCode(String),
    /// The account has an authenticator app. The launcher asks for the current 6-digit code.
    Authenticator(String),
}

/// A signed-in (or not) connection to a backend.
#[derive(Clone)]
pub struct Backend {
    base: String,
    session: Option<Session>,
    client: Client,
}

impl Backend {
    /// Builds a client for `base`, restoring a saved session when there is one.
    pub fn connect(base: &str, secrets: &mut Secrets) -> Result<Self, String> {
        let base = base.trim().trim_end_matches('/').to_string();
        if base.is_empty() {
            return Err("No backend address configured.".into());
        }
        let client = Client::builder()
            .timeout(Duration::from_secs(30))
            .build()
            .map_err(|e| format!("Couldn't create the HTTP client: {e}"))?;

        let mut backend = Self { base, session: None, client };
        // Try to come back signed in without asking the user to type a password again.
        if !secrets.backend_refresh().is_empty() {
            match backend.refresh_with(secrets.backend_refresh()) {
                Ok(session) => {
                    secrets.set_backend_refresh(&session.refresh);
                    let _ = secrets.save();
                    backend.session = Some(session);
                }
                Err(_) => secrets.set_backend_refresh(""),
            }
        }
        Ok(backend)
    }

    pub fn base(&self) -> &str {
        &self.base
    }

    pub fn is_signed_in(&self) -> bool {
        self.session.is_some()
    }

    pub fn username(&self) -> Option<&str> {
        self.session.as_ref().map(|s| s.username.as_str())
    }

    /// The current session, if signed in. Callers store the refresh token.
    pub fn session(&self) -> Option<&Session> {
        self.session.as_ref()
    }

    /// Bearer token for authenticated downloads.
    pub fn access(&self) -> Option<&str> {
        self.session.as_ref().map(|s| s.access.as_str())
    }

    pub fn register(&mut self, username: &str, password: &str) -> Result<(), String> {
        let session: Session = self.post("/api/v1/auth/register", &[("username", username), ("password", password)])?;
        self.session = Some(session);
        Ok(())
    }

    /// Signs in with a password. A Discord-linked account with two-factor answers with a challenge instead of a session: the bot
    /// DMs an Approve request, and [`Backend::login_wait`] finishes the sign-in (`server/src/two_factor.rs`).
    pub fn login(&mut self, username: &str, password: &str) -> Result<SignIn, String> {
        let response = self
            .client
            .post(format!("{}/api/v1/auth/login", self.base))
            .json(&pairs_to_json(&[("username", username), ("password", password)]))
            .send()
            .map_err(friendly)?;
        if response.status() == reqwest::StatusCode::ACCEPTED {
            let body: serde_json::Value = decode(response)?;
            if body["mfa_required"] == true {
                if let Some(challenge) = body["challenge_id"].as_str() {
                    return Ok(SignIn::Authenticator(challenge.to_string()));
                }
            }
            return Err("Sign-in did not return a completed account session.".into());
        }
        if response.status() == reqwest::StatusCode::UNAUTHORIZED {
            let text = response.text().unwrap_or_default();
            let reply: serde_json::Value = serde_json::from_str(&text).unwrap_or_default();
            if reply["error"]["code"] == "two_factor" {
                if let Some(challenge) = reply["challenge"].as_str() {
                    return Ok(SignIn::DiscordCode(challenge.to_string()));
                }
            }
            let message = reply["error"]["message"].as_str().unwrap_or("Wrong username or password.");
            return Err(message.to_string());
        }
        let status = response.status().as_u16();
        let body: serde_json::Value = decode(response)?;
        if !is_complete_password_session(status, &body) {
            return Err("Sign-in did not return a completed account session.".into());
        }
        let session: Session = serde_json::from_value(body)
            .map_err(|_| "Sign-in did not return a completed account session.".to_string())?;
        self.session = Some(session);
        Ok(SignIn::Done)
    }

    /// Finishes authenticator sign-in with the current 6-digit code.
    pub fn login_authenticator(&mut self, challenge: &str, code: &str) -> Result<(), String> {
        let session: Session = self.post(
            "/api/v1/auth/mfa/verify",
            &[("challenge_id", challenge), ("code", code.trim())],
        )?;
        self.session = Some(session);
        Ok(())
    }

    /// Finishes a two-factor sign-in with the code Retrora's Discord bot sent.
    pub fn login_code(&mut self, challenge: &str, code: &str) -> Result<(), String> {
        let session: Session = self.post("/api/v1/auth/login/2fa", &[("challenge", challenge), ("code", code.trim())])?;
        self.session = Some(session);
        Ok(())
    }

    /// This account's Discord: linked or not, the Discord name, and whether two-factor is on.
    pub fn discord_status(&self) -> Result<DiscordState, String> {
        let reply: serde_json::Value = self.get("/api/v1/me/discord")?;
        Ok(DiscordState {
            linked: reply["linked"].as_bool().unwrap_or(false),
            name: reply["discord_name"].as_str().unwrap_or("").to_string(),
            two_factor: reply["two_factor"].as_bool().unwrap_or(false),
        })
    }

    /// Turns two-factor on or off (Discord must be linked).
    pub fn set_two_factor(&self, on: bool) -> Result<(), String> {
        let token = self.access().ok_or("Sign in first.")?;
        let response = self
            .client
            .put(format!("{}/api/v1/me/discord/two-factor", self.base))
            .bearer_auth(token)
            .json(&serde_json::json!({ "on": on }))
            .send()
            .map_err(friendly)?;
        let _: serde_json::Value = decode(response)?;
        Ok(())
    }

    /// Asks the bot to DM a link request (with an Approve button) to this Discord member.
    pub fn discord_link_request(&self, discord: &str) -> Result<(), String> {
        let _: serde_json::Value = self.post_auth("/api/v1/me/discord/link-request", &[("discord", discord)])?;
        Ok(())
    }

    /// The Discord authorize page for Sign in with Discord (`login`) or linking this account (`link`): (URL, state to poll).
    pub fn discord_oauth_begin(&self, mode: &str) -> Result<(String, String), String> {
        let reply: serde_json::Value = if mode == "link" {
            self.post_auth("/api/v1/discord/oauth/begin", &[("mode", mode)])?
        } else {
            self.post("/api/v1/discord/oauth/begin", &[("mode", mode)])?
        };
        match (reply["url"].as_str(), reply["state"].as_str()) {
            (Some(url), Some(state)) => Ok((url.to_string(), state.to_string())),
            _ => Err("The server sent no Discord link.".into()),
        }
    }

    /// Whether the player has finished on Discord's authorize page: signed in (this backend now holds the session), linked, or not
    /// yet (`Ok(None)`).
    pub fn discord_oauth_poll(&mut self, state: &str) -> Result<Option<DiscordDone>, String> {
        let response = self
            .client
            .post(format!("{}/api/v1/discord/oauth/poll", self.base))
            .json(&serde_json::json!({ "state": state }))
            .send()
            .map_err(friendly)?;
        if response.status() == reqwest::StatusCode::ACCEPTED {
            return Ok(None);
        }
        let reply: serde_json::Value = decode(response)?;
        if reply["linked"].as_bool() == Some(true) {
            return Ok(Some(DiscordDone::Linked));
        }
        let session: Session = serde_json::from_value(reply).map_err(|e| format!("Unexpected reply from the server: {e}"))?;
        self.session = Some(session);
        Ok(Some(DiscordDone::SignedIn))
    }

    /// Whether the player pressed Approve on the sign-in DM: `Ok(true)` once signed in, `Ok(false)` while waiting.
    pub fn login_wait(&mut self, challenge: &str) -> Result<bool, String> {
        let response = self
            .client
            .post(format!("{}/api/v1/auth/login/2fa/wait", self.base))
            .json(&serde_json::json!({ "challenge": challenge }))
            .send()
            .map_err(friendly)?;
        if response.status() == reqwest::StatusCode::ACCEPTED {
            return Ok(false);
        }
        let session: Session = decode(response)?;
        self.session = Some(session);
        Ok(true)
    }

    /// A code to type as `/link CODE` in Retrora's Discord, which links the account and turns two-factor on.
    pub fn discord_link_code(&self) -> Result<String, String> {
        let reply: serde_json::Value = self.post_auth("/api/v1/me/discord/link-code", &[])?;
        reply["code"].as_str().map(str::to_string).ok_or_else(|| "The server sent no code.".to_string())
    }

    /// Unlinks Discord, which turns two-factor off.
    pub fn discord_unlink(&self) -> Result<(), String> {
        let token = self.access().ok_or("Sign in first.")?;
        let response = self.client.delete(format!("{}/api/v1/me/discord", self.base)).bearer_auth(token).send().map_err(friendly)?;
        let _: serde_json::Value = decode(response)?;
        Ok(())
    }

    /// A game pass: what the game signs in with instead of the password (a Discord-linked account's game sign-in refuses the bare
    /// password). Good for 12 hours.
    pub fn game_pass(&self) -> Result<String, String> {
        let reply: serde_json::Value = self.post_auth("/api/v1/me/game-pass", &[])?;
        reply["pass"].as_str().map(str::to_string).ok_or_else(|| "The server sent no game pass.".to_string())
    }

    /// Fetches the signed-in account's offline snapshot (username, V-Bucks, skins, gliders,
    /// pickaxes, emotes, equipped loadout, and saved `common_core`/`athena` profiles) so
    /// offline/local mode can keep working from a local copy.
    pub fn offline_snapshot(&self) -> Result<serde_json::Value, String> {
        let token = self.access().ok_or("Sign in to sync your account offline.")?;
        let response = self
            .client
            .get(format!("{}/api/v1/me/offline-snapshot", self.base))
            .bearer_auth(token)
            .send()
            .map_err(friendly)?;
        decode(response)
    }

    /// Pushes safe offline preferences (owned equipped loadout & gameplay settings) back online
    /// and returns the fresh authoritative account snapshot.
    pub fn push_offline_snapshot(&self, payload: &serde_json::Value) -> Result<serde_json::Value, String> {
        let token = self.access().ok_or("Sign in to sync your account online.")?;
        let response = self
            .client
            .post(format!("{}/api/v1/me/offline-snapshot", self.base))
            .bearer_auth(token)
            .json(payload)
            .send()
            .map_err(friendly)?;
        decode(response)
    }

    /// Checks whether QR authenticator (TOTP 2FA) is enabled for the signed-in account.
    pub fn authenticator_status(&self) -> Result<bool, String> {
        let token = self.access().ok_or("Sign in first.")?;
        let response = self
            .client
            .get(format!("{}/api/v1/me/authenticator", self.base))
            .bearer_auth(token)
            .send()
            .map_err(friendly)?;
        let body: serde_json::Value = decode(response)?;
        Ok(body["enabled"].as_bool().unwrap_or(false))
    }

    /// Starts QR authenticator enrollment and returns `(epoch, secret, otpauth, qr_svg)`.
    pub fn authenticator_begin(&self, password: &str) -> Result<AuthenticatorSetup, String> {
        let token = self.access().ok_or("Sign in first.")?;
        let response = self
            .client
            .post(format!("{}/api/v1/me/authenticator/begin", self.base))
            .bearer_auth(token)
            .json(&serde_json::json!({ "password": password }))
            .send()
            .map_err(friendly)?;
        let body: serde_json::Value = decode(response)?;
        Ok(AuthenticatorSetup {
            epoch: body["epoch"].as_u64().unwrap_or(1),
            secret: body["secret"].as_str().unwrap_or("").to_string(),
            otpauth: body["otpauth"].as_str().unwrap_or("").to_string(),
            qr_svg: body["qr_svg"].as_str().unwrap_or("").to_string(),
        })
    }

    /// Confirms the 6-digit TOTP code to finish turning on QR authenticator 2FA.
    pub fn authenticator_confirm(&self, code: &str, epoch: u64) -> Result<(), String> {
        let token = self.access().ok_or("Sign in first.")?;
        let response = self
            .client
            .post(format!("{}/api/v1/me/authenticator/confirm", self.base))
            .bearer_auth(token)
            .json(&serde_json::json!({ "code": code.trim(), "epoch": epoch }))
            .send()
            .map_err(friendly)?;
        let _: serde_json::Value = decode(response)?;
        Ok(())
    }

    /// Returns `(base_url, bearer_token)` for polling `/api/v1/me/events` off the UI thread.
    pub fn events_credentials(&self) -> Option<(String, String)> {
        let token = self.access()?.to_string();
        Some((self.base.clone(), token))
    }

    /// Fetches and drains queued admin messages and troll events for the signed-in player.
    pub fn fetch_my_events(base: &str, token: &str) -> Result<Vec<serde_json::Value>, String> {
        let client = Client::builder()
            .timeout(std::time::Duration::from_secs(6))
            .build()
            .map_err(|e| e.to_string())?;
        let response = client
            .get(format!("{base}/api/v1/me/events"))
            .bearer_auth(token)
            .send()
            .map_err(friendly)?;
        let body: serde_json::Value = decode(response)?;
        Ok(body["events"].as_array().cloned().unwrap_or_default())
    }

    fn refresh_with(&mut self, refresh: &str) -> Result<Session, String> {
        self.post("/api/v1/auth/refresh", &[("refresh", refresh)])
    }

    pub fn sign_out(&mut self) {
        self.session = None;
    }

    /// Players seen recently, newest first.
    pub fn online_players(&self) -> Result<Vec<OnlinePlayer>, String> {
        self.get("/api/v1/presence")
    }

    /// Builds this account is entitled to download.
    pub fn builds(&self) -> Result<Vec<ServerBuild>, String> {
        let builds: Vec<ServerBuild> = self.get("/api/v1/builds")?;
        Ok(builds.into_iter().filter(|build| crate::sources::plays(build.platform)).collect())
    }

    /// Reports another player to the server's admins.
    pub fn report(&self, target: &str, reason: &str, detail: &str) -> Result<(), String> {
        let _: serde_json::Value =
            self.post_auth("/api/v1/reports", &[("target", target), ("reason", reason), ("detail", detail)])?;
        Ok(())
    }

    pub fn native_admin(&self, action: Option<&str>) -> Result<bool, String> {
        let reply: serde_json::Value = match action {
            Some(path) => self.post_auth("/api/v1/game/admin", &[("path", path)])?,
            None => self.get("/api/v1/game/admin")?,
        };
        Ok(reply["allowed"].as_bool().or_else(|| reply["queued"].as_bool()).unwrap_or(false))
    }

    pub fn is_admin(&self) -> Result<bool, String> {
        let reply: serde_json::Value = self.get("/api/v1/me")?;
        Ok(reply["is_admin"].as_bool().unwrap_or(false))
    }

    pub fn purchase_vbucks(&self, amount: i64, purchase_id: &str) -> Result<i64, String> {
        #[derive(Deserialize)]
        struct PurchaseReply {
            balance: i64,
        }
        let token = self.access().unwrap_or("");
        let response = self
            .client
            .post(format!("{}/api/v1/game/vbucks/purchase", self.base))
            .bearer_auth(token)
            .json(&serde_json::json!({ "amount": amount, "purchase_id": purchase_id }))
            .send()
            .map_err(friendly)?;
        let reply: PurchaseReply = decode(response)?;
        Ok(reply.balance)
    }

    /// Sends the launcher's Fortnite choices (cosmetics, Item Shop, Battle Pass, V-Bucks and its custom amount) to the account's
    /// settings on the server, keeping everything else there as it is: read, change, write back.
    ///
    /// **Why (2026-10-30, the owner: "vbucks from shop not working even tho i picked vbucks from shop").** Only the bot settings were
    /// ever sent. The V-Bucks choice stayed in this PC's `gameplay.json`, while the server's copy, which decides whether a Store
    /// purchase is credited (`api::credit_vbucks`), kept its default, so every purchase was refused.
    pub fn sync_gameplay(&self, gameplay: crate::gameplay::Gameplay, events: &crate::gameplay::Events) -> Result<(), String> {
        let token = self.access().ok_or("Sign in to sync your settings.")?.to_string();
        let url = format!("{}/api/v1/me/gameplay", self.base);
        let mut settings: serde_json::Value = decode(self.client.get(&url).bearer_auth(&token).send().map_err(friendly)?)?;
        let ours: serde_json::Value = serde_json::from_str(&gameplay.fortnite().to_flat_json()).map_err(|e| e.to_string())?;
        for (from, to) in [("cosmetics", "cosmetics"), ("shop", "item_shop"), ("battle_pass", "battle_pass"), ("vbucks", "vbucks"), ("custom_vbucks", "custom_vbucks")] {
            if let Some(value) = ours.get(from) {
                settings[to] = value.clone();
            }
        }
        let winterfest = events.rule("winterfest").cloned().unwrap_or_default();
        settings["winterfest"] = serde_json::json!(winterfest.enabled);
        settings["winterfest_unlock"] = serde_json::json!(match winterfest.unlock {
            crate::gameplay::UnlockMode::AllAtOnce => "all",
            crate::gameplay::UnlockMode::Daily { .. } => "daily",
        });
        settings["winterfest_per_day"] = serde_json::json!(match winterfest.unlock {
            crate::gameplay::UnlockMode::Daily { per_day } => per_day.clamp(1, 14) as u32,
            crate::gameplay::UnlockMode::AllAtOnce => 1,
        });
        settings["winterfest_start"] = serde_json::json!(winterfest.start);
        let _: serde_json::Value = decode(self.client.put(&url).bearer_auth(&token).json(&settings).send().map_err(friendly)?)?;
        Ok(())
    }

    pub fn bot_settings(&self, update: Option<crate::gameplay::BotSettings>) -> Result<crate::gameplay::BotSettings, String> {
        #[derive(Deserialize)]
        struct Reply {
            bots: bool,
            bot_count: u32,
            bot_difficulty: String,
        }
        let url = format!("{}/api/v1/me/gameplay", self.base);
        let request = if let Some(settings) = update {
            self.client.patch(url).json(&serde_json::json!({
                "bots": settings.enabled,
                "bot_count": settings.count,
                "bot_difficulty": settings.difficulty.word()
            }))
        } else {
            self.client.get(url)
        };
        let reply: Reply = decode(request.bearer_auth(self.access().ok_or("Sign in to sync website settings.")?).send().map_err(friendly)?)?;
        let difficulty = crate::gameplay::Difficulty::from_word(&reply.bot_difficulty)
            .ok_or("The account server returned an invalid bot difficulty.")?;
        if reply.bot_count > crate::gameplay::MAX_BOTS {
            return Err("The account server returned an invalid bot count.".into());
        }
        Ok(crate::gameplay::BotSettings { enabled: reply.bots && reply.bot_count > 0, count: reply.bot_count.max(1), difficulty })
    }

    /// Tells the server we are still here, and what we are doing.
    pub fn heartbeat(&self, status: &str) -> Result<(), String> {
        let _: serde_json::Value = self.post_auth("/api/v1/presence", &[("status", status)])?;
        Ok(())
    }

    /// Turns a server build into a manifest URL the downloader can fetch.
    pub fn manifest_url_for(&self, build: &ServerBuild) -> String {
        if build.manifest_url.starts_with("http") {
            build.manifest_url.clone()
        } else {
            format!("{}{}", self.base, build.manifest_url)
        }
    }

    fn get<T: serde::de::DeserializeOwned>(&self, path: &str) -> Result<T, String> {
        let token = self.access().unwrap_or("");
        let response = self
            .client
            .get(format!("{}{path}", self.base))
            .bearer_auth(token)
            .send()
            .map_err(|e| friendly(e))?;
        decode(response)
    }

    /// Posts a JSON body. The server's extractors are `Json<T>`, so the content type has
    /// to match or axum rejects the request outright.
    fn post<T: serde::de::DeserializeOwned>(&self, path: &str, form: &[(&str, &str)]) -> Result<T, String> {
        let body = pairs_to_json(form);
        let response = self
            .client
            .post(format!("{}{path}", self.base))
            .json(&body)
            .send()
            .map_err(|e| friendly(e))?;
        decode(response)
    }

    fn post_auth<T: serde::de::DeserializeOwned>(&self, path: &str, form: &[(&str, &str)]) -> Result<T, String> {
        let token = self.access().unwrap_or("");
        let body = pairs_to_json(form);
        let response = self
            .client
            .post(format!("{}{path}", self.base))
            .bearer_auth(token)
            .json(&body)
            .send()
            .map_err(|e| friendly(e))?;
        decode(response)
    }
}

/// Turns key/value pairs into a JSON object.
fn pairs_to_json(pairs: &[(&str, &str)]) -> serde_json::Value {
    let mut map = serde_json::Map::new();
    for (key, value) in pairs {
        map.insert((*key).to_string(), serde_json::Value::String((*value).to_string()));
    }
    serde_json::Value::Object(map)
}

/// Reads the response, turning the server's problem document into a plain message.
fn decode<T: serde::de::DeserializeOwned>(response: reqwest::blocking::Response) -> Result<T, String> {
    let status = response.status();
    let text = response.text().map_err(|e| format!("Couldn't read the reply: {e}"))?;
    if status.is_success() {
        return serde_json::from_str(&text).map_err(|e| format!("Unexpected reply from the server: {e}"));
    }
    // Prefer the server's own wording when it sent one.
    if let Ok(problem) = serde_json::from_str::<Problem>(&text) {
        if !problem.error.message.is_empty() {
            return Err(problem.error.message);
        }
    }
    Err(format!("Server said {status}"))
}

/// Turns a transport failure into something worth showing a user.
fn friendly(e: reqwest::Error) -> String {
    if e.is_connect() {
        return "Couldn't reach the server. Check the address and that it is running.".into();
    }
    if e.is_timeout() {
        return "The server took too long to reply.".into();
    }
    format!("Network error: {e}")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn builds_a_full_manifest_url() {
        let b = Backend {
            base: "https://play.example".into(),
            session: None,
            client: Client::new(),
        };
        let build = ServerBuild {
            platform: crate::catalog::BuildPlatform::Windows,
            id: "1.7.2".into(),
            name: "OG".into(),
            game: String::new(),
            season: String::new(),
            description: String::new(),
            manifest_url: "/api/v1/builds/1.7.2/manifest".into(),
            bytes: 0,
        };
        assert_eq!(b.manifest_url_for(&build), "https://play.example/api/v1/builds/1.7.2/manifest");

        // An absolute URL from the server is used as-is.
        let build = ServerBuild { manifest_url: "https://cdn.example/x.acidmanifest".into(), ..build };
        assert_eq!(b.manifest_url_for(&build), "https://cdn.example/x.acidmanifest");
    }

    #[test]
    fn trims_a_trailing_slash_from_the_address() {
        // `connect` does no network I/O, so this is safe to call with a dead host.
        let mut secrets = Secrets::load();
        let b = Backend::connect("https://play.example/", &mut secrets).unwrap();
        assert_eq!(b.base(), "https://play.example");
        assert_eq!(b.base().ends_with('/'), false, "paths would end up doubled");
    }

    #[test]
    fn an_empty_address_is_refused() {
        let mut secrets = Secrets::load();
        assert!(Backend::connect("   ", &mut secrets).is_err());
    }

    #[test]
    fn pairs_become_a_json_object() {
        let body = pairs_to_json(&[("username", "admin"), ("password", "p a s s")]);
        assert_eq!(body["username"], "admin");
        // Values are carried verbatim, including spaces.
        assert_eq!(body["password"], "p a s s");
    }
}

fn is_complete_password_session(status: u16, body: &serde_json::Value) -> bool {
    status == 200 && body.get("mfa_required").is_none() && body.get("challenge_id").is_none()
        && body.get("challenge").is_none()
        && ["username", "access", "refresh"].into_iter().all(|key| {
            body.get(key).and_then(serde_json::Value::as_str).is_some_and(|value| !value.trim().is_empty())
        })
}

#[cfg(test)]
mod password_challenge_tests {
    use super::*;

#[test]
fn accepts_only_complete_ordinary_sign_in() {
    let ok = serde_json::json!({"username":"fixture","access":"fixture-only","refresh":"fixture-only"});
    assert!(is_complete_password_session(200, &ok));
    assert!(!is_complete_password_session(202, &ok));
    for key in ["mfa_required","challenge_id","challenge"] {
        let mut partial = ok.clone(); partial[key] = serde_json::json!(true);
        assert!(!is_complete_password_session(200, &partial));
    }
    let mut partial = ok; partial["refresh"] = serde_json::json!(" ");
    assert!(!is_complete_password_session(200, &partial));
}
}
