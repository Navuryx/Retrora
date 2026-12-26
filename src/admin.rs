//! Moderation from the launcher: reports, bans and what the cheat detector has noticed.
//!
//! The launcher does not talk to a moderation service. The server executable that runs the game's
//! services has the commands, over the same database the services read, so the launcher runs
//! them: `list-reports --json`, `ban`, `unban` and the rest. That also makes it work with no
//! network, which is the normal case for a server on the player's own PC.
//!
//! Who may use it is decided by the server (`is-admin`): the owner (`HitBoyXx23` unless
//! `RETRORA_OWNER` says otherwise) and any account with the admin flag. The page is not even shown
//! to anyone else.

use serde::Deserialize;
use std::process::Command;

#[derive(Clone, Debug, Deserialize, PartialEq, Eq)]
pub struct Ban {
    pub username: String,
    pub reason: String,
    pub banned_by: String,
    pub created_at: i64,
    #[serde(default)]
    pub expires_at: Option<i64>,
    #[serde(default)]
    pub lifted_at: Option<i64>,
}

#[derive(Clone, Debug, Deserialize, PartialEq, Eq)]
pub struct Report {
    pub id: i64,
    pub reporter: String,
    pub target: String,
    pub reason: String,
    #[serde(default)]
    pub detail: String,
    pub created_at: i64,
    pub status: String,
}

#[derive(Clone, Debug, Deserialize, PartialEq, Eq)]
pub struct Flag {
    pub username: String,
    pub kind: String,
    #[serde(default)]
    pub detail: String,
    pub created_at: i64,
}

#[derive(Clone, Debug, Deserialize, PartialEq, Eq)]
pub struct AccountRow {
    pub username: String,
    #[serde(default)]
    pub is_admin: bool,
    #[serde(default)]
    pub banned: bool,
    #[serde(default)]
    pub muted: bool,
    #[serde(default)]
    pub voice_banned: bool,
    #[serde(default)]
    pub restricted: bool,
}

/// Retrora's account API and an admin's sign-in, when the launcher is on Retrora's servers: moderation then acts on the VPS
/// database, where the players are (the owner, 2026-10-22: "make it do the vps database not local"). `None` (a player hosting
/// their own server) keeps the local commands below, where the host is admin of their own server.
static REMOTE: std::sync::Mutex<Option<(String, String)>> = std::sync::Mutex::new(None);

/// Points moderation at Retrora's API with this sign-in (`None`: this PC's own server).
pub fn use_remote(api: Option<(String, String)>) {
    *REMOTE.lock().unwrap_or_else(|p| p.into_inner()) = api;
}

fn remote() -> Option<(String, String)> {
    REMOTE.lock().unwrap_or_else(|p| p.into_inner()).clone()
}

/// One call to the account API's admin routes; the API's own message on a refusal.
fn api(method: &str, path: &str, body: Option<serde_json::Value>) -> Result<serde_json::Value, String> {
    let (base, token) = remote().ok_or("Not signed in to Retrora.")?;
    let client = reqwest::blocking::Client::builder().timeout(std::time::Duration::from_secs(15)).build().map_err(|e| e.to_string())?;
    let url = format!("{}{path}", base.trim_end_matches('/'));
    let request = if method == "POST" { client.post(&url).json(&body.unwrap_or(serde_json::json!({}))) } else { client.get(&url) };
    let reply = request.bearer_auth(token).send().map_err(|e| format!("Couldn't reach Retrora's servers: {e}"))?;
    let ok = reply.status().is_success();
    let value: serde_json::Value = reply.json().unwrap_or(serde_json::Value::Null);
    if ok {
        Ok(value)
    } else {
        Err(value["error"]["message"].as_str().unwrap_or("Retrora's servers refused that.").to_string())
    }
}

fn from_api<T: for<'de> Deserialize<'de>>(value: serde_json::Value) -> Result<T, String> {
    serde_json::from_value(value).map_err(|e| format!("Unexpected reply from Retrora's servers: {e}"))
}

fn run(args: &[&str]) -> Result<String, String> {
    run_env(args, &[])
}

fn run_env(args: &[&str], extra: &[(&str, &str)]) -> Result<String, String> {
    let exe = crate::session::server_exe().ok_or("The Retrora server isn't installed next to the launcher.")?;
    let mut cmd = Command::new(exe);
    cmd.args(args).env("RETRORA_DATA", crate::auth::data_dir());
    for (key, value) in extra {
        cmd.env(key, value);
    }
    // This PC's own server: whoever hosts it is its owner, so they can moderate it.
    let owner = crate::session::local_owner();
    if !owner.is_empty() {
        cmd.env("RETRORA_OWNER", owner);
    }
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        // No console window flashing up for a command that prints a table and exits.
        cmd.creation_flags(0x0800_0000);
    }
    let out = cmd.output().map_err(|e| format!("Couldn't run the server: {e}"))?;
    if out.status.success() {
        Ok(String::from_utf8_lossy(&out.stdout).trim().to_string())
    } else {
        // The server's own sentence, without the `Error: "..."` wrapper it prints.
        let text = String::from_utf8_lossy(&out.stderr);
        let text = text.trim().trim_start_matches("Error:").trim().trim_matches('"').to_string();
        Err(if text.is_empty() { "The server refused that.".into() } else { text })
    }
}

/// Whether `name` is the owner account (`HitBoyXx23`, or `RETRORA_OWNER` when set),
/// matched case-insensitively.
pub fn is_owner(name: &str) -> bool {
    let name = name.trim();
    if name.is_empty() {
        return false;
    }
    if name.eq_ignore_ascii_case("HitBoyXx23") {
        return true;
    }
    std::env::var("RETRORA_OWNER")
        .ok()
        .is_some_and(|owner| !owner.trim().is_empty() && name.eq_ignore_ascii_case(owner.trim()))
}

/// Whether this account may moderate.
pub fn is_admin(name: &str) -> bool {
    if is_owner(name) {
        return true;
    }
    if remote().is_some() {
        return api("GET", "/api/v1/me", None).is_ok_and(|me| me["is_admin"].as_bool() == Some(true));
    }
    !name.trim().is_empty() && run(&["is-admin", name]).is_ok_and(|s| s == "yes")
}

pub fn accounts(query: &str) -> Result<Vec<AccountRow>, String> {
    if remote().is_some() {
        let path = if query.trim().is_empty() {
            "/api/v1/admin/accounts".to_string()
        } else {
            format!("/api/v1/admin/accounts?q={}", urlencoding(query.trim()))
        };
        return from_api(api("GET", &path, None)?);
    }
    let mut args = vec!["list-accounts", "--json"];
    let q = query.trim().to_string();
    if !q.is_empty() {
        args.extend(["--q", q.as_str()]);
    }
    parse(&run(&args)?)
}

pub fn set_admin(player: &str, admin: bool) -> Result<String, String> {
    if remote().is_some() {
        api("POST", &format!("/api/v1/admin/accounts/{}/admin", urlencoding(player)), Some(serde_json::json!({ "admin": admin })))?;
        return Ok(if admin { format!("{player} is an administrator.") } else { format!("{player} is no longer an administrator.") });
    }
    if admin {
        run(&["set-admin", player])
    } else {
        run(&["set-admin", player, "--revoke"])
    }
}

pub fn set_password(player: &str, password: &str) -> Result<String, String> {
    if password.len() < 8 {
        return Err("Passwords need at least 8 characters.".into());
    }
    if remote().is_some() {
        api("POST", &format!("/api/v1/admin/accounts/{}/password", urlencoding(player)), Some(serde_json::json!({ "password": password })))?;
        return Ok(format!("Reset the password for {player}."));
    }
    run_env(&["set-password", player], &[("RETRORA_NEW_PASSWORD", password)])
}

pub fn restrict(player: &str, minutes: Option<i64>) -> Result<String, String> {
    if remote().is_some() {
        api("POST", "/api/v1/admin/restricts", Some(serde_json::json!({ "target": player, "minutes": minutes })))?;
        return Ok(format!("Restricted public play for {player}."));
    }
    let minutes_text = minutes.map(|m| m.to_string());
    let mut args = vec!["restrict", player];
    if let Some(m) = &minutes_text {
        args.extend(["--minutes", m.as_str()]);
    }
    run(&args)
}

pub fn unrestrict(player: &str) -> Result<String, String> {
    if remote().is_some() {
        api("POST", &format!("/api/v1/admin/restricts/{}/lift", urlencoding(player)), None)?;
        return Ok(format!("Lifted the public-play restriction on {player}."));
    }
    run(&["unrestrict", player])
}

pub fn reports() -> Result<Vec<Report>, String> {
    if remote().is_some() {
        return from_api(api("GET", "/api/v1/admin/reports?status=open", None)?);
    }
    parse(&run(&["list-reports", "--json"])?)
}

pub fn bans() -> Result<Vec<Ban>, String> {
    if remote().is_some() {
        return from_api(api("GET", "/api/v1/admin/bans", None)?);
    }
    parse(&run(&["list-bans", "--json"])?)
}

pub fn flags() -> Result<Vec<Flag>, String> {
    if remote().is_some() {
        return from_api(api("GET", "/api/v1/admin/flags", None)?);
    }
    parse(&run(&["list-flags", "--json"])?)
}

pub fn ban(player: &str, reason: &str, days: Option<i64>) -> Result<String, String> {
    if remote().is_some() {
        api("POST", "/api/v1/admin/bans", Some(serde_json::json!({ "target": player, "reason": reason, "days": days })))?;
        return Ok(format!("Banned {player}."));
    }
    let days_text = days.map(|d| d.to_string());
    let mut args = vec!["ban", player, reason];
    if let Some(d) = &days_text {
        args.extend(["--days", d.as_str()]);
    }
    run(&args)
}

pub fn unban(player: &str) -> Result<String, String> {
    if remote().is_some() {
        api("POST", &format!("/api/v1/admin/bans/{}/lift", urlencoding(player)), None)?;
        return Ok(format!("Unbanned {player}."));
    }
    run(&["unban", player])
}

/// A name made safe for a URL path.
fn urlencoding(text: &str) -> String {
    text.bytes().map(|b| if b.is_ascii_alphanumeric() || b"-_.".contains(&b) { (b as char).to_string() } else { format!("%{b:02X}") }).collect()
}

/// Stops a player's chat messages without touching their sign-in.
///
/// `minutes` of `None` mutes them for good, matching the CLI. A mute is enforced in two places
/// server-side - `xmpp.rs` drops a muted account's frames as they arrive, and it is checked again
/// per message rather than only at connect - so a mute placed mid-session takes effect on the
/// player's next message without a reconnect.
pub fn mute(player: &str, minutes: Option<i64>) -> Result<String, String> {
    if remote().is_some() {
        api("POST", "/api/v1/admin/mutes", Some(serde_json::json!({ "target": player, "minutes": minutes })))?;
        return Ok(format!("Muted {player}."));
    }
    let args = mute_args(player, minutes);
    run(&args.iter().map(String::as_str).collect::<Vec<_>>())
}

/// Lifts a mute. Unmuting someone who is not muted succeeds: the player ends up unmuted either way,
/// and reporting an error for it would be noise.
pub fn unmute(player: &str) -> Result<String, String> {
    if remote().is_some() {
        api("POST", &format!("/api/v1/admin/mutes/{}/lift", urlencoding(player)), None)?;
        return Ok(format!("Unmuted {player}."));
    }
    let args = unmute_args(player);
    run(&args.iter().map(String::as_str).collect::<Vec<_>>())
}

/// The arguments for a mute, split out so they can be pinned without running the server.
///
/// The duration is omitted rather than sent as zero when there is none, because the server reads
/// its absence as "for good".
fn mute_args(player: &str, minutes: Option<i64>) -> Vec<String> {
    let mut args = vec!["mute".to_string(), player.to_string()];
    if let Some(m) = minutes {
        args.push("--minutes".into());
        args.push(m.to_string());
    }
    args
}

/// The arguments for lifting a mute. There is deliberately no duration: a mute is either on or off.
fn unmute_args(player: &str) -> Vec<String> {
    vec!["unmute".to_string(), player.to_string()]
}

pub fn voice_ban(player: &str, minutes: Option<i64>) -> Result<String, String> {
    if remote().is_some() {
        api("POST", "/api/v1/admin/voice-bans", Some(serde_json::json!({ "target": player, "minutes": minutes })))?;
        return Ok(format!("Voice banned {player}."));
    }
    let args = voice_ban_args(player, minutes);
    run(&args.iter().map(String::as_str).collect::<Vec<_>>())
}

pub fn unvoice_ban(player: &str) -> Result<String, String> {
    if remote().is_some() {
        api("POST", &format!("/api/v1/admin/voice-bans/{}/lift", urlencoding(player)), None)?;
        return Ok(format!("Lifted the voice ban on {player}."));
    }
    run(&["unvoiceban", player])
}

fn voice_ban_args(player: &str, minutes: Option<i64>) -> Vec<String> {
    let mut args = vec!["voiceban".to_string(), player.to_string()];
    if let Some(m) = minutes {
        args.push("--minutes".into());
        args.push(m.to_string());
    }
    args
}

pub fn resolve(id: i64, status: &str) -> Result<String, String> {
    if remote().is_some() {
        api("POST", &format!("/api/v1/admin/reports/{id}/resolve"), Some(serde_json::json!({ "status": status })))?;
        return Ok(format!("Report {id} marked {status}."));
    }
    run(&["resolve-report", &id.to_string(), status])
}

fn parse<T: for<'de> Deserialize<'de>>(text: &str) -> Result<T, String> {
    serde_json::from_str(text).map_err(|e| format!("Unexpected reply from the server: {e}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The shapes `retrora-server list-* --json` prints (its `Serialize` output), pinned here so the
    /// two sides cannot drift: the server serialises more fields than the launcher reads.
    #[test]
    fn the_servers_json_is_what_the_launcher_reads() {
        let bans: Vec<Ban> = parse(
            r#"[{"id":1,"account_id":4,"username":"someplayer","reason":"aimbot","banned_by":"hitboyxx23","created_at":1790000000,"expires_at":1790259200,"lifted_at":null}]"#,
        )
        .unwrap();
        assert_eq!((bans[0].username.as_str(), bans[0].expires_at), ("someplayer", Some(1790259200)));
        assert!(bans[0].lifted_at.is_none());

        let reports: Vec<Report> = parse(
            r#"[{"id":7,"reporter":"alice","target":"bobby","reason":"aimbot","detail":"","created_at":1,"status":"open","handled_by":null}]"#,
        )
        .unwrap();
        assert_eq!((reports[0].id, reports[0].target.as_str(), reports[0].status.as_str()), (7, "bobby", "open"));

        let flags: Vec<Flag> = parse(r#"[{"id":1,"account_id":4,"username":"someplayer","kind":"price_tamper","detail":"offer-x","created_at":9}]"#).unwrap();
        assert_eq!(flags[0].kind, "price_tamper");
        assert!(parse::<Vec<Ban>>("[]").unwrap().is_empty());
        assert!(parse::<Vec<Ban>>("not json").is_err());
    }

    #[test]
    fn a_blank_name_is_never_an_admin() {
        assert!(!is_admin(""));
        assert!(!is_admin("   "));
    }

    /// The argument shapes `mute` and `unmute` hand to the server.
    ///
    /// The two cases differ in one way that matters: with no duration the server mutes for good, so
    /// `--minutes` must be *absent* rather than sent as a zero or an empty value. Sending
    /// `--minutes 0` would mean something else entirely, and a mute with no end is a moderation
    /// decision the owner has to make deliberately.
    ///
    /// This cannot call the real server, so it pins the argument construction rather than the
    /// round trip: the launcher's job here is to shape the call, and `run` is already exercised
    /// through the ban path.
    #[test]
    fn a_mute_without_a_duration_carries_no_duration_flag() {
        assert_eq!(mute_args("bobby", None), vec!["mute", "bobby"]);
        assert_eq!(
            mute_args("bobby", Some(30)),
            vec!["mute", "bobby", "--minutes", "30"]
        );
        // And unmuting never takes a duration at all.
        assert_eq!(unmute_args("bobby"), vec!["unmute", "bobby"]);
    }
}
