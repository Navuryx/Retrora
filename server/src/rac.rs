use std::collections::HashMap;
use std::sync::Mutex;

use retrora_rac::{now_secs, sha256_hex, Ticket, TicketV2, TICKET_TTL_SECS};

use crate::db::{self, Db};

const DEFAULT_ADMIT_SECS: u64 = 10 * 60;

pub fn admit_secs() -> u64 {
    std::env::var("RETRORA_RAC_ADMIT_SECS")
        .ok()
        .and_then(|v| v.trim().parse::<u64>().ok())
        .map(|s| s.clamp(60, 3600))
        .unwrap_or(DEFAULT_ADMIT_SECS)
}

pub fn allow_legacy_rac1() -> bool {
    std::env::var("RETRORA_RAC_ALLOW_LEGACY_RAC1").as_deref() == Ok("1")
}

/// Challenges the server handed out, keyed by nonce, holding the account they were issued to and
/// when they stop being valid.
pub type Challenges = Mutex<HashMap<String, (String, u64)>>;

#[cfg(test)]
pub const TEST_TICKET_KEY: &[u8] = b"server-rac-test-key-0123456789abcdef";

pub fn ticket_key_from_env() -> Option<Vec<u8>> {
    let key = std::env::var("RETRORA_RAC_TICKET_KEY").ok()?;
    let key = key.trim();
    (key.len() >= retrora_rac::MIN_TICKET_KEY_LEN).then(|| key.as_bytes().to_vec())
}

pub fn issue_challenge(challenges: &Challenges, account_id: &str) -> String {
    let nonce = retrora_rac::nonce();
    let now = now_secs();
    let mut issued = challenges.lock().unwrap();
    issued.retain(|_, (_, expiry)| *expiry > now);
    issued.insert(nonce.clone(), (account_id.to_string(), now.saturating_add(TICKET_TTL_SECS)));
    nonce
}

pub fn hosted_public() -> bool {
    let listen = std::env::var("RETRORA_OG_LISTEN").unwrap_or_default();
    let host = std::env::var("RETRORA_OG_HOST").unwrap_or_default();
    let bind = std::env::var("RETRORA_OG_BIND").unwrap_or_default();
    public_listen(&listen) || public_host(&host) || public_bind(&bind)
}

pub fn public_required(has_accounts: bool, enforce: bool) -> bool {
    has_accounts
        && enforce
        && std::env::var("RETRORA_EMBEDDED_OFFLINE").as_deref() != Ok("1")
}

pub fn bind(
    sessions: &Mutex<HashMap<String, u64>>,
    challenges: &Challenges,
    key: Option<&[u8]>,
    account_id: &str,
    raw: &str,
) -> Result<u64, &'static str> {
    let key = key.ok_or("unconfigured")?;
    let ticket = Ticket::parse(raw).ok_or("invalid")?;
    retrora_rac::verify_ticket(key, &ticket, now_secs())?;
    consume_challenge(challenges, account_id, &ticket.nonce)?;
    let until = now_secs().saturating_add(admit_secs());
    sessions.lock().unwrap().insert(account_id.to_string(), until);
    Ok(until)
}

/// Verifies an integrity-bound `RAC2` ticket together with the exact serialized `IntegrityReport`
/// JSON covered by `ticket.report_sha256`. Rejects tampered tickets and hard tamper flags.
pub fn bind_v2(
    sessions: &Mutex<HashMap<String, u64>>,
    challenges: &Challenges,
    key: Option<&[u8]>,
    db: Option<&Db>,
    account_id: &str,
    raw_ticket: &str,
    report_json: &str,
) -> Result<u64, &'static str> {
    let key = key.ok_or("unconfigured")?;
    let ticket = TicketV2::parse(raw_ticket).ok_or("invalid")?;
    retrora_rac::verify_ticket_v2(key, &ticket, now_secs())?;
    if sha256_hex(report_json.trim().as_bytes()) != ticket.report_sha256 {
        return Err("integrity_mismatch");
    }
    consume_challenge(challenges, account_id, &ticket.nonce)?;
    let parsed: IntegritySubmission =
        serde_json::from_str(report_json.trim()).map_err(|_| "invalid")?;
    if let (Some(db), Some(row)) = (db, row_from_account_id(account_id)) {
        let (_, verdict) = record_integrity_report(db, row, &parsed);
        if matches!(verdict, crate::moderation::Verdict::Banned | crate::moderation::Verdict::Restricted) {
            return Err("restricted");
        }
    }
    if ticket.has_hard_tamper() {
        return Err("tamper");
    }
    let until = now_secs().saturating_add(admit_secs());
    sessions.lock().unwrap().insert(account_id.to_string(), until);
    Ok(until)
}

fn consume_challenge(challenges: &Challenges, account_id: &str, nonce: &str) -> Result<(), &'static str> {
    let (owner, expiry) = challenges.lock().unwrap().remove(nonce).ok_or("invalid")?;
    if owner == account_id && expiry > now_secs() {
        Ok(())
    } else {
        Err("invalid")
    }
}

fn public_listen(listen: &str) -> bool {
    let listen = listen.trim();
    !listen.is_empty() && !loopback_host(listen)
}

fn public_host(host: &str) -> bool {
    let host = host.trim();
    !host.is_empty() && !loopback_host(host)
}

fn public_bind(bind: &str) -> bool {
    let bind = bind.trim();
    bind.starts_with("0.0.0.0:") || bind.starts_with("[::]:") || bind.starts_with(":::")
}

fn loopback_host(value: &str) -> bool {
    matches!(
        value.to_ascii_lowercase().as_str(),
        "127.0.0.1" | "localhost" | "::1" | "[::1]"
    )
}

pub fn account_ready(sessions: &Mutex<HashMap<String, u64>>, account_id: &str) -> bool {
    let now = now_secs();
    sessions
        .lock()
        .unwrap()
        .get(account_id)
        .copied()
        .is_some_and(|expiry| expiry > now)
}

pub fn row_from_account_id(account_id: &str) -> Option<i64> {
    let row = u64::from_str_radix(account_id.trim(), 16).ok()?;
    i64::try_from(row).ok()
}

pub fn chat_blocked(db: &Db, account_id: i64) -> bool {
    if shielded(db, account_id) {
        return false;
    }
    matches!(crate::moderation::is_muted(db, account_id), Ok(true))
        || matches!(crate::moderation::active_ban(db, account_id), Ok(Some(_)))
}

pub fn voice_blocked(db: &Db, account_id: i64) -> bool {
    if shielded(db, account_id) {
        return false;
    }
    matches!(crate::moderation::is_voice_banned(db, account_id), Ok(true))
        || matches!(crate::moderation::active_ban(db, account_id), Ok(Some(_)))
}

/// Checks a text chat message for RAC moderation (abuse, slurs, flooding).
/// Returns `true` if allowed, `false` if blocked.
/// Admins and owners (`shielded()`) are ALWAYS allowed and never muted or banned.
pub fn inspect_chat(db: &Db, account_id: i64, text: &str, flooded: bool) -> bool {
    if shielded(db, account_id) {
        return true;
    }
    if chat_blocked(db, account_id) {
        return false;
    }
    if !crate::moderation::enabled() {
        return true;
    }
    if flooded {
        crate::moderation::flag(db, account_id, "rac_chat_flood", "repeated chat message flooding");
        if crate::moderation::flags_of_kind_since(db, account_id, "rac_chat_flood", hour_ago()) >= 3 {
            let _ = crate::moderation::mute(db, account_id, SANCTION_BY, Some(15));
        }
        return false;
    }
    let lower = text.trim().to_ascii_lowercase();
    if lower.is_empty() {
        return true;
    }
    const SEVERE_SLURS: &[&str] = &["nigger", "faggot", "kike", "chink", "spic"];
    if SEVERE_SLURS.iter().any(|word| lower.contains(word)) {
        crate::moderation::flag(db, account_id, "rac_chat_abuse", "severe hate speech blocked in chat");
        let _ = crate::moderation::mute(db, account_id, SANCTION_BY, Some(60));
        return false;
    }
    true
}

/// Monitors a voice chat event (room join / conference request / flooding).
/// Returns `true` if allowed, `false` if blocked.
/// Admins and owners (`shielded()`) are ALWAYS allowed and never voice-banned or banned.
pub fn inspect_voice(db: &Db, account_id: i64, event: &str) -> bool {
    if shielded(db, account_id) {
        return true;
    }
    if voice_blocked(db, account_id) {
        return false;
    }
    if !crate::moderation::enabled() {
        return true;
    }
    if event.eq_ignore_ascii_case("flood") || event.eq_ignore_ascii_case("abuse") {
        crate::moderation::flag(db, account_id, "rac_voice_abuse", &format!("voice event: {event}"));
        if crate::moderation::flags_of_kind_since(db, account_id, "rac_voice_abuse", hour_ago()) >= 3 {
            let _ = crate::moderation::voice_ban(db, account_id, SANCTION_BY, Some(30));
        }
        return false;
    }
    true
}

pub const SANCTION_BY: &str = "RAC";
pub const MOVEMENT_RESTRICT_AFTER: usize = 6;
pub const MOVEMENT_BAN_AFTER: usize = 12;
pub const SOFT_AIM_RESTRICT_AFTER: usize = 12;
pub const MOVEMENT_RESTRICT_MINUTES: i64 = 60;
pub const SOFT_AIM_RESTRICT_MINUTES: i64 = 30;
pub const MOVEMENT_BAN_DAYS: i64 = 3;

/// Client-side user-mode integrity telemetry submitted to `POST /retrora/rac/integrity` or bound
/// directly inside `RAC2` `/retrora/rac/session`.
#[derive(Debug, Clone, Default, serde::Deserialize)]
pub struct IntegritySubmission {
    #[serde(default)]
    pub version: String,
    #[serde(default)]
    pub game_pid: Option<u32>,
    #[serde(default)]
    pub debugger: bool,
    #[serde(default)]
    pub hw_breakpoint: bool,
    #[serde(default)]
    pub api_hook: bool,
    #[serde(default)]
    pub text_tamper: bool,
    #[serde(default)]
    pub timing_anomaly: bool,
    #[serde(default)]
    pub rac_sha256: Option<String>,
    #[serde(default)]
    pub self_text_sha256: Option<String>,
    #[serde(default)]
    pub helper_sha256: Option<String>,
    #[serde(default)]
    pub cheat_processes: Vec<String>,
    #[serde(default)]
    pub suspicious_modules: Vec<String>,
    #[serde(default)]
    pub esp_overlays: Vec<String>,
    #[serde(default)]
    pub cheat_drivers: Vec<String>,
    #[serde(default)]
    pub macro_tools: Vec<String>,
    #[serde(default)]
    pub rwx_regions: u32,
}

fn env_hash_list(var: &str) -> Vec<String> {
    std::env::var(var)
        .unwrap_or_default()
        .split([',', ';', ' '])
        .map(|s| s.trim().to_ascii_lowercase())
        .filter(|s| !s.is_empty())
        .collect()
}

pub fn evaluate_integrity(
    report: &IntegritySubmission,
    allowed_rac_hashes: &[String],
    allowed_helper_hashes: &[String],
) -> Vec<(&'static str, String)> {
    let mut findings = Vec::new();
    let pid_note = report.game_pid.map(|p| format!(" (game pid {p})")).unwrap_or_default();
    if report.debugger {
        findings.push(("rac_debugger", format!("debugger attached{pid_note}")));
    }
    if report.hw_breakpoint {
        findings.push(("rac_hw_breakpoint", format!("hardware debug breakpoint detected{pid_note}")));
    }
    if report.api_hook {
        findings.push(("rac_api_hook", format!("hooked system API prologue detected{pid_note}")));
    }
    if report.text_tamper {
        findings.push(("rac_text_tamper", format!("in-memory .text self-integrity mismatch{pid_note}")));
    }
    if report.timing_anomaly {
        findings.push(("soft_rac_timing_anomaly", format!("abnormal timing check{pid_note}")));
    }
    if report.rwx_regions >= 8 {
        findings.push(("soft_rac_rwx_regions", format!("unbacked RWX memory regions: {}{pid_note}", report.rwx_regions)));
    }
    for proc_name in report.cheat_processes.iter().take(4) {
        let clean = proc_name.trim();
        if !clean.is_empty() {
            findings.push(("rac_cheat_process", format!("cheat tool running: {clean}{pid_note}")));
        }
    }
    for module in report.suspicious_modules.iter().take(4) {
        let clean = module.trim();
        if !clean.is_empty() {
            findings.push(("rac_injected_module", format!("suspicious module: {clean}{pid_note}")));
        }
    }
    for overlay in report.esp_overlays.iter().take(4) {
        let clean = overlay.trim();
        if !clean.is_empty() {
            findings.push(("soft_rac_esp_overlay", format!("external overlay window: {clean}{pid_note}")));
        }
    }
    for driver in report.cheat_drivers.iter().take(4) {
        let clean = driver.trim();
        if !clean.is_empty() {
            findings.push(("rac_cheat_driver", format!("flagged kernel driver loaded: {clean}{pid_note}")));
        }
    }
    for tool in report.macro_tools.iter().take(4) {
        let clean = tool.trim();
        if !clean.is_empty() {
            findings.push(("soft_rac_macro_tool", format!("macro/automation tool running: {clean}{pid_note}")));
        }
    }
    if !allowed_rac_hashes.is_empty() {
        if let Some(hash) = report.rac_sha256.as_deref().map(|h| h.trim().to_ascii_lowercase()) {
            if !hash.is_empty() && !allowed_rac_hashes.contains(&hash) {
                findings.push(("soft_rac_hash_mismatch", format!("unexpected RAC service sha256: {hash}")));
            }
        }
    }
    if !allowed_helper_hashes.is_empty() {
        if let Some(hash) = report.helper_sha256.as_deref().map(|h| h.trim().to_ascii_lowercase()) {
            if !hash.is_empty() && !allowed_helper_hashes.contains(&hash) {
                findings.push(("soft_rac_hash_mismatch", format!("unexpected xinput1_3.dll sha256: {hash}")));
            }
        }
    }
    findings
}

pub fn record_integrity_report(
    db: &Db,
    account_id: i64,
    report: &IntegritySubmission,
) -> (Vec<String>, crate::moderation::Verdict) {
    use crate::moderation::Verdict;
    if !crate::moderation::enabled() {
        return (Vec::new(), Verdict::Noted);
    }
    let allowed_rac = env_hash_list("RETRORA_RAC_ALLOWED_SERVICE_SHA256");
    let allowed_helper = env_hash_list("RETRORA_RAC_ALLOWED_HELPER_SHA256");
    let findings = evaluate_integrity(report, &allowed_rac, &allowed_helper);
    let mut recorded = Vec::with_capacity(findings.len());
    let mut highest = Verdict::Noted;
    let autoban = crate::moderation::default_autoban();
    for (kind, detail) in findings {
        crate::moderation::flag(db, account_id, kind, &detail);
        let verdict = after_detection(db, account_id, kind, autoban);
        if matches!(verdict, Verdict::Banned)
            || (matches!(verdict, Verdict::Restricted) && !matches!(highest, Verdict::Banned))
        {
            highest = verdict;
        }
        recorded.push(kind.to_string());
    }
    (recorded, highest)
}

pub fn public_play_blocked(db: &Db, account_id: &str) -> bool {
    row_from_account_id(account_id).is_some_and(|row| {
        matches!(crate::moderation::active_ban(db, row), Ok(Some(_)))
            || matches!(crate::moderation::is_public_restricted(db, row), Ok(true))
    })
}

pub fn after_detection(db: &Db, account_id: i64, kind: &str, autoban: usize) -> crate::moderation::Verdict {
    use crate::moderation::Verdict;
    if !crate::moderation::enabled() {
        return Verdict::Noted;
    }
    if autoban == 0 {
        return Verdict::Noted;
    }
    if shielded(db, account_id) {
        return Verdict::Noted;
    }
    if matches!(crate::moderation::active_ban(db, account_id), Ok(Some(_))) {
        return Verdict::Banned;
    }
    if kind == crate::moderation::CROSS_TEAMING {
        return cross_teaming_decision(db, account_id);
    }
    if is_movement(kind) {
        return movement_decision(db, account_id, kind);
    }
    if is_soft_aim(kind) {
        return soft_aim_decision(db, account_id);
    }
    hard_flag_decision(db, account_id, kind, autoban)
}

pub fn shielded(db: &Db, account_id: i64) -> bool {
    db::account_by_id(db, account_id)
        .ok()
        .flatten()
        .is_some_and(|account| account.is_admin || db::is_owner(&account.username))
}

fn is_movement(kind: &str) -> bool {
    matches!(kind, "native_speed" | "native_fly" | "native_noclip" | "soft_movement_speed")
}

fn is_soft_aim(kind: &str) -> bool {
    matches!(
        kind,
        "soft_aim_silent" | "soft_aim_perfect" | "soft_aim_snap" | "soft_aim_accuracy" | "soft_aim_through_walls" | "soft_shot_origin"
    )
}

fn hour_ago() -> i64 {
    db::now() - 3600
}

fn cross_teaming_decision(db: &Db, account_id: i64) -> crate::moderation::Verdict {
    use crate::moderation::Verdict;
    if crate::moderation::flags_of_kind_since(db, account_id, crate::moderation::CROSS_TEAMING, db::now() - 7 * 86400)
        < crate::moderation::CROSS_TEAMING_BAN_AFTER
    {
        return Verdict::Noted;
    }
    let reason = format!(
        "RAC: removed from {} matches in a week for teaming with enemy players.",
        crate::moderation::CROSS_TEAMING_BAN_AFTER
    );
    apply_ban(db, account_id, &reason, Some(crate::moderation::CROSS_TEAMING_BAN_DAYS))
}

fn movement_decision(db: &Db, account_id: i64, kind: &str) -> crate::moderation::Verdict {
    use crate::moderation::Verdict;
    let hard = crate::moderation::flags_of_kind_since(db, account_id, "native_speed", hour_ago())
        + crate::moderation::flags_of_kind_since(db, account_id, "native_fly", hour_ago())
        + crate::moderation::flags_of_kind_since(db, account_id, "native_noclip", hour_ago());
    // Pure soft_movement_speed flags (e.g. browser webport lag spikes) stay observational only;
    // they only contribute to restriction/ban escalation when corroborated by a hard movement/fly/noclip detection.
    if hard == 0 && kind == "soft_movement_speed" {
        return if matches!(crate::moderation::is_public_restricted(db, account_id), Ok(true)) {
            Verdict::Restricted
        } else {
            Verdict::Noted
        };
    }
    let n = hard + crate::moderation::flags_of_kind_since(db, account_id, "soft_movement_speed", hour_ago());
    if n >= MOVEMENT_BAN_AFTER {
        return apply_ban(
            db,
            account_id,
            "RAC: repeated impossible movement or teleporting in public play.",
            Some(MOVEMENT_BAN_DAYS),
        );
    }
    if n >= MOVEMENT_RESTRICT_AFTER {
        return apply_restrict(
            db,
            account_id,
            "RAC: repeated speed or teleport detections in public play.",
            MOVEMENT_RESTRICT_MINUTES,
        );
    }
    if matches!(crate::moderation::is_public_restricted(db, account_id), Ok(true)) {
        Verdict::Restricted
    } else {
        Verdict::Noted
    }
}

fn soft_aim_decision(db: &Db, account_id: i64) -> crate::moderation::Verdict {
    use crate::moderation::Verdict;
    let kinds = [
        "soft_aim_silent",
        "soft_aim_perfect",
        "soft_aim_snap",
        "soft_aim_accuracy",
        "soft_aim_through_walls",
        "soft_shot_origin",
    ];
    let n: usize = kinds
        .iter()
        .map(|kind| crate::moderation::flags_of_kind_since(db, account_id, kind, hour_ago()))
        .sum();
    if n >= SOFT_AIM_RESTRICT_AFTER {
        return apply_restrict(
            db,
            account_id,
            "RAC: repeated aim or shot-origin detections in public play.",
            SOFT_AIM_RESTRICT_MINUTES,
        );
    }
    if matches!(crate::moderation::is_public_restricted(db, account_id), Ok(true)) {
        Verdict::Restricted
    } else {
        Verdict::Noted
    }
}

fn hard_flag_decision(db: &Db, account_id: i64, kind: &str, autoban: usize) -> crate::moderation::Verdict {
    use crate::moderation::Verdict;
    if kind.starts_with("soft_") {
        return Verdict::Noted;
    }
    if crate::moderation::flags_since(db, account_id, hour_ago()) < autoban {
        return Verdict::Noted;
    }
    let reason = format!("RAC: {autoban} suspicious actions in an hour (last: {kind}).");
    apply_ban(db, account_id, &reason, Some(7))
}

fn apply_ban(db: &Db, account_id: i64, reason: &str, days: Option<i64>) -> crate::moderation::Verdict {
    use crate::moderation::Verdict;
    if shielded(db, account_id) {
        return Verdict::Noted;
    }
    match crate::moderation::ban(db, account_id, reason, SANCTION_BY, days) {
        Ok(_) => {
            tracing::warn!(account_id, "RAC banned an account: {reason}");
            Verdict::Banned
        }
        Err(_) => Verdict::Noted,
    }
}

fn apply_restrict(db: &Db, account_id: i64, reason: &str, minutes: i64) -> crate::moderation::Verdict {
    use crate::moderation::Verdict;
    if shielded(db, account_id) {
        return Verdict::Noted;
    }
    match crate::moderation::restrict_public(db, account_id, reason, Some(minutes)) {
        Ok(()) => {
            tracing::warn!(account_id, "RAC restricted public play: {reason}");
            Verdict::Restricted
        }
        Err(_) => Verdict::Noted,
    }
}

pub fn chat_blocked_account(db: &Db, account_id: &str) -> bool {
    row_from_account_id(account_id).is_some_and(|row| chat_blocked(db, row))
}

pub fn name_chat_blocked(db: &Db, name: &str) -> bool {
    account_for_name(db, name).is_some_and(|row| chat_blocked(db, row))
}

pub fn name_voice_blocked(db: &Db, name: &str) -> bool {
    account_for_voice(db, name).is_some_and(|row| voice_blocked(db, row))
}

pub fn account_for_name(db: &Db, name: &str) -> Option<i64> {
    let trimmed = name.trim();
    if trimmed.is_empty() {
        return None;
    }
    if let Ok(Some(account)) = db::account_by_name(db, trimmed) {
        return Some(account.id);
    }
    if let Ok(Some(account)) = db::account_by_game_name(db, "fortnite", trimmed) {
        return Some(account.id);
    }
    None
}

pub fn account_for_voice(db: &Db, who: &str) -> Option<i64> {
    for key in voice_keys(who) {
        if let Some(row) = account_for_name(db, &key) {
            return Some(row);
        }
    }
    None
}

fn voice_keys(who: &str) -> Vec<String> {
    let trimmed = who.trim().trim_matches('.').to_string();
    let mut keys = vec![who.trim().to_string(), trimmed.clone()];
    if let Some(rest) = trimmed.strip_prefix("fnwp-") {
        keys.push(rest.to_string());
    }
    keys.retain(|key| !key.is_empty());
    keys
}

#[cfg(test)]
mod tests {
    use super::*;
    use retrora_rac::issue_ticket;

    use super::{bind, consume_challenge, issue_challenge, Challenges, TEST_TICKET_KEY};

    fn fresh_challenges() -> Challenges {
        Mutex::new(HashMap::new())
    }

    #[test]
    fn bind_accepts_a_fresh_ticket_once_and_rejects_a_replay() {
        let sessions = Mutex::new(HashMap::new());
        let challenges = fresh_challenges();
        let nonce = issue_challenge(&challenges, "acct");
        let ticket = issue_ticket(TEST_TICKET_KEY, 3, now_secs(), &nonce);
        assert!(bind(&sessions, &challenges, Some(TEST_TICKET_KEY), "acct", &ticket.encode()).is_ok());
        assert!(account_ready(&sessions, "acct"));
        assert!(bind(&sessions, &challenges, Some(TEST_TICKET_KEY), "acct", &ticket.encode()).is_err());
        assert!(!account_ready(&sessions, "other"));
    }

    #[test]
    fn bind_rejects_tickets_without_a_live_challenge_for_that_account() {
        let sessions = Mutex::new(HashMap::new());
        let challenges = fresh_challenges();
        let nonce = issue_challenge(&challenges, "acct");
        let ticket = issue_ticket(TEST_TICKET_KEY, 3, now_secs(), &nonce);
        assert!(bind(&sessions, &challenges, Some(TEST_TICKET_KEY), "someone-else", &ticket.encode()).is_err());
        let invented = issue_ticket(TEST_TICKET_KEY, 3, now_secs(), "feedface");
        assert!(bind(&sessions, &challenges, Some(TEST_TICKET_KEY), "acct", &invented.encode()).is_err());
        assert!(!account_ready(&sessions, "acct"));
    }

    #[test]
    fn bind_rejects_tickets_signed_with_another_key() {
        let sessions = Mutex::new(HashMap::new());
        let challenges = fresh_challenges();
        let nonce = issue_challenge(&challenges, "acct");
        let forged = issue_ticket(b"a-key-someone-copied-from-the-launcher", 3, now_secs(), &nonce);
        assert!(bind(&sessions, &challenges, Some(TEST_TICKET_KEY), "acct", &forged.encode()).is_err());
        assert!(!account_ready(&sessions, "acct"));
    }

    #[test]
    fn bind_fails_closed_when_no_ticket_key_is_configured() {
        let sessions = Mutex::new(HashMap::new());
        let challenges = fresh_challenges();
        let nonce = issue_challenge(&challenges, "acct");
        let ticket = issue_ticket(TEST_TICKET_KEY, 3, now_secs(), &nonce);
        assert_eq!(bind(&sessions, &challenges, None, "acct", &ticket.encode()), Err("unconfigured"));
        assert!(!account_ready(&sessions, "acct"));
    }

    #[test]
    fn consumed_challenges_cannot_be_reused() {
        let challenges = fresh_challenges();
        let nonce = issue_challenge(&challenges, "acct");
        assert!(consume_challenge(&challenges, "acct", &nonce).is_ok());
        assert!(consume_challenge(&challenges, "acct", &nonce).is_err());
    }

    #[test]
    fn offline_and_accountless_servers_do_not_require_rac() {
        assert!(!public_required(false, true));
        assert!(!public_required(true, false));
        assert!(public_required(true, true) || std::env::var("RETRORA_EMBEDDED_OFFLINE").as_deref() == Ok("1"));
    }

    #[test]
    fn bind_keeps_the_account_ready_after_the_pipe_ticket_expires() {
        let sessions = Mutex::new(HashMap::new());
        let challenges = fresh_challenges();
        let nonce = issue_challenge(&challenges, "acct");
        let ticket = issue_ticket(TEST_TICKET_KEY, 3, now_secs(), &nonce);
        let until = bind(&sessions, &challenges, Some(TEST_TICKET_KEY), "acct", &ticket.encode()).expect("fresh ticket");
        assert!(until > ticket.expiry);
        assert!(account_ready(&sessions, "acct"));
    }

    #[test]
    fn loopback_hosts_are_not_public() {
        assert!(loopback_host("127.0.0.1"));
        assert!(loopback_host("localhost"));
        assert!(!loopback_host("eu.retrora.org"));
        assert!(public_listen("0.0.0.0"));
        assert!(!public_listen("127.0.0.1"));
        assert!(!public_listen(""));
        assert!(public_bind("0.0.0.0:8443"));
        assert!(!public_bind("127.0.0.1:8443"));
    }

    #[test]
    fn voice_keys_strip_vivox_wrappers() {
        let keys = super::voice_keys(".fnwp-HitBoyXx23.");
        assert!(keys.iter().any(|key| key.eq_ignore_ascii_case("HitBoyXx23")));
        assert!(keys.iter().any(|key| key.eq_ignore_ascii_case("fnwp-HitBoyXx23")));
    }

    fn test_db(name: &str) -> (crate::db::Db, i64, i64) {
        let dir = std::env::temp_dir().join(format!("retrora-rac-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let conn = crate::db::open(&dir.join("t.db")).unwrap();
        let db: crate::db::Db = std::sync::Arc::new(std::sync::Mutex::new(conn));
        let player = crate::db::create_account(&db, "alice", "x", false).unwrap().id;
        let admin = crate::db::create_account(&db, "hitboyxx23", "x", true).unwrap().id;
        (db, player, admin)
    }

    #[test]
    fn rac_bans_repeated_hard_tamper_and_never_an_admin() {
        let (db, player, admin) = test_db("tamper");
        crate::moderation::flag(&db, player, "price_tamper", "x");
        crate::moderation::flag(&db, player, "unknown_offer", "x");
        assert_eq!(after_detection(&db, player, "price_tamper", 3), crate::moderation::Verdict::Noted);
        crate::moderation::flag(&db, player, "price_tamper", "x");
        assert_eq!(after_detection(&db, player, "price_tamper", 3), crate::moderation::Verdict::Banned);
        let ban = crate::moderation::active_ban(&db, player).unwrap().expect("banned");
        assert_eq!(ban.banned_by, SANCTION_BY);
        for _ in 0..8 {
            crate::moderation::flag(&db, admin, "price_tamper", "x");
            assert_eq!(after_detection(&db, admin, "price_tamper", 3), crate::moderation::Verdict::Noted);
        }
        assert!(crate::moderation::active_ban(&db, admin).unwrap().is_none());
    }

    #[test]
    fn rac_soft_movement_alone_never_restricts_or_bans() {
        let (db, player, _) = test_db("softmove");
        for _ in 0..(MOVEMENT_BAN_AFTER + 5) {
            crate::moderation::flag(&db, player, "soft_movement_speed", "web lag");
            assert_eq!(
                after_detection(&db, player, "soft_movement_speed", 25),
                crate::moderation::Verdict::Noted
            );
        }
        assert!(crate::moderation::active_ban(&db, player).unwrap().is_none());
        assert!(!crate::moderation::is_public_restricted(&db, player).unwrap());
    }

    #[test]
    fn rac_restricts_then_bans_repeated_movement() {
        let (db, player, _) = test_db("move");
        for _ in 0..MOVEMENT_RESTRICT_AFTER {
            crate::moderation::flag(&db, player, "native_speed", "put back");
        }
        assert_eq!(after_detection(&db, player, "native_speed", 25), crate::moderation::Verdict::Restricted);
        assert!(crate::moderation::is_public_restricted(&db, player).unwrap());
        assert!(public_play_blocked(&db, &format!("{player:x}")));
        for _ in MOVEMENT_RESTRICT_AFTER..MOVEMENT_BAN_AFTER {
            crate::moderation::flag(&db, player, "soft_movement_speed", "teleport");
        }
        assert_eq!(after_detection(&db, player, "soft_movement_speed", 25), crate::moderation::Verdict::Banned);
        assert!(crate::moderation::active_ban(&db, player).unwrap().is_some());
    }

    #[test]
    fn rac_restricts_repeated_soft_aim_without_banning() {
        let (db, player, _) = test_db("aim");
        for _ in 0..SOFT_AIM_RESTRICT_AFTER {
            crate::moderation::flag(&db, player, "soft_aim_snap", "snap");
        }
        assert_eq!(after_detection(&db, player, "soft_aim_snap", 2), crate::moderation::Verdict::Restricted);
        assert!(crate::moderation::active_ban(&db, player).unwrap().is_none());
        assert!(crate::moderation::is_public_restricted(&db, player).unwrap());
    }

    #[test]
    fn rac_zero_limit_never_sanctions() {
        let (db, player, _) = test_db("zero");
        for _ in 0..20 {
            crate::moderation::flag(&db, player, "price_tamper", "x");
            assert_eq!(after_detection(&db, player, "price_tamper", 0), crate::moderation::Verdict::Noted);
        }
        assert!(crate::moderation::active_ban(&db, player).unwrap().is_none());
        assert!(!crate::moderation::is_public_restricted(&db, player).unwrap());
    }

    #[test]
    fn rac_cross_teaming_ban_is_branded() {
        let (db, player, _) = test_db("team");
        for n in 1..=2 {
            crate::moderation::flag(&db, player, crate::moderation::CROSS_TEAMING, &format!("match {n}"));
            assert_eq!(after_detection(&db, player, crate::moderation::CROSS_TEAMING, 25), crate::moderation::Verdict::Noted);
        }
        crate::moderation::flag(&db, player, crate::moderation::CROSS_TEAMING, "match 3");
        assert_eq!(after_detection(&db, player, crate::moderation::CROSS_TEAMING, 25), crate::moderation::Verdict::Banned);
        assert_eq!(crate::moderation::active_ban(&db, player).unwrap().unwrap().banned_by, SANCTION_BY);
    }

    #[test]
    fn integrity_reports_separate_hard_tamper_from_soft_overlays() {
        let report = IntegritySubmission {
            version: "1.0.0".into(),
            game_pid: Some(4321),
            debugger: true,
            hw_breakpoint: true,
            api_hook: true,
            text_tamper: false,
            timing_anomaly: false,
            rac_sha256: Some("deadbeef".into()),
            self_text_sha256: None,
            helper_sha256: Some("cafebabe".into()),
            cheat_processes: vec!["x64dbg.exe".into()],
            suspicious_modules: vec!["internal_esp.dll".into()],
            esp_overlays: vec!["mystery_overlay.exe".into()],
            cheat_drivers: vec!["iqvw64e.sys".into()],
            macro_tools: vec!["tinytask.exe".into()],
            rwx_regions: 0,
        };
        let findings = evaluate_integrity(&report, &["expected_rac".into()], &["expected_helper".into()]);
        let kinds: Vec<&str> = findings.iter().map(|(k, _)| *k).collect();
        assert_eq!(
            kinds,
            vec![
                "rac_debugger",
                "rac_hw_breakpoint",
                "rac_api_hook",
                "rac_cheat_process",
                "rac_injected_module",
                "soft_rac_esp_overlay",
                "rac_cheat_driver",
                "soft_rac_macro_tool",
                "soft_rac_hash_mismatch",
                "soft_rac_hash_mismatch",
            ]
        );

        let (db, player, admin) = test_db("integrity");
        let overlay_only = IntegritySubmission {
            version: "1.0.0".into(),
            game_pid: Some(123),
            debugger: false,
            hw_breakpoint: false,
            api_hook: false,
            text_tamper: false,
            timing_anomaly: false,
            rac_sha256: None,
            self_text_sha256: None,
            helper_sha256: None,
            cheat_processes: Vec::new(),
            suspicious_modules: Vec::new(),
            esp_overlays: vec!["unknown_overlay.exe".into()],
            cheat_drivers: Vec::new(),
            macro_tools: vec!["autohotkey.exe".into()],
            rwx_regions: 0,
        };
        for _ in 0..30 {
            let (_, verdict) = record_integrity_report(&db, player, &overlay_only);
            assert_eq!(verdict, crate::moderation::Verdict::Noted);
        }
        assert!(crate::moderation::active_ban(&db, player).unwrap().is_none());

        let (_, admin_verdict) = record_integrity_report(&db, admin, &report);
        assert_eq!(admin_verdict, crate::moderation::Verdict::Noted);
        assert!(crate::moderation::active_ban(&db, admin).unwrap().is_none());
    }

    #[test]
    fn rac_blocks_non_admin_fly_noclip_godmode_and_shields_admins() {
        let (db, player, admin) = test_db("flygod");
        for i in 0..MOVEMENT_RESTRICT_AFTER {
            let kind = if i % 2 == 0 { "native_fly" } else { "native_noclip" };
            crate::moderation::flag(&db, player, kind, "hack");
        }
        assert_eq!(after_detection(&db, player, "native_fly", 25), crate::moderation::Verdict::Restricted);
        assert!(crate::moderation::is_public_restricted(&db, player).unwrap());

        for _ in 0..3 {
            crate::moderation::flag(&db, admin, "native_fly", "admin panel fly");
            crate::moderation::flag(&db, admin, "native_godmode", "admin panel god");
            assert_eq!(after_detection(&db, admin, "native_fly", 3), crate::moderation::Verdict::Noted);
            assert_eq!(after_detection(&db, admin, "native_godmode", 3), crate::moderation::Verdict::Noted);
        }
        assert!(crate::moderation::active_ban(&db, admin).unwrap().is_none());
        assert!(!crate::moderation::is_public_restricted(&db, admin).unwrap());
    }

    #[test]
    fn rac_monitors_chat_and_voice_and_never_sanctions_admins() {
        let (db, player, admin) = test_db("chatvoice");
        // Admins are ALWAYS allowed even if someone manually tried muting/voice-banning/banning them.
        assert!(inspect_chat(&db, admin, "test", true));
        assert!(inspect_voice(&db, admin, "abuse"));
        let _ = crate::moderation::mute(&db, admin, SANCTION_BY, Some(60));
        let _ = crate::moderation::voice_ban(&db, admin, SANCTION_BY, Some(60));
        assert!(!chat_blocked(&db, admin));
        assert!(!voice_blocked(&db, admin));
        assert!(inspect_chat(&db, admin, "hello", false));
        assert!(inspect_voice(&db, admin, "join"));

        // Non-admins get blocked on severe abuse and muted/voice-banned on repeat violations.
        assert!(!inspect_chat(&db, player, "nigger", false));
        assert!(chat_blocked(&db, player));
        assert!(!inspect_voice(&db, player, "abuse"));
        assert!(!inspect_voice(&db, player, "abuse"));
        assert!(!inspect_voice(&db, player, "abuse"));
        assert!(voice_blocked(&db, player));
    }
}
