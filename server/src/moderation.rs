//! Bans, player reports, and the server's own cheat detection.
//!
//! Three things live here, and they feed each other:
//!
//! * **Bans.** An admin (the server's owner, `HitBoyXx23`, or anyone given the admin flag) bans an
//!   account for a reason, for a number of days or for good, and lifts it again. A banned account
//!   cannot sign in, and one that is signed in is refused on its next request.
//! * **Reports.** Any signed-in player can report another by account name or in-game name. Reports
//!   wait in a queue for an admin to action or dismiss.
//! * **Cheat detection.** This is server-side only, and says so plainly: the server cannot see a
//!   client's memory, so it cannot catch someone editing the game. What it can do is refuse what
//!   the rules do not allow, and notice who keeps trying: equipping what the account does not own,
//!   buying with a tampered price or an offer that does not exist, and flooding the server with
//!   commands. Each is recorded as a *flag* with the account and what happened, an admin can read
//!   them, and enough of them in an hour bans the account automatically (the limit is
//!   `RETRORA_AC_AUTOBAN`, 25 by default; 0 turns automatic bans off and leaves only the flags).

use crate::db::{self, Db};
use rusqlite::{Connection, OptionalExtension, params};
use serde::Serialize;
use std::collections::{HashMap, VecDeque};
use std::sync::Mutex;

/// Whether the anti-cheat is on. It is on on the public VPS by default, and turned off in offline
/// mode (`RETRORA_EMBEDDED_OFFLINE=1`), private/local self-hosted servers (`RETRORA_PRIVATE_SERVER=1`
/// or `RETRORA_SERVER_MODE=offline|private|local`), or when `RETRORA_ANTICHEAT=off`. Off means no
/// interference at all: nothing is put back, dropped, flagged, removed or banned.
pub fn enabled() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| {
        flagging_enabled_for_env(
            std::env::var("RETRORA_ANTICHEAT").ok().as_deref(),
            std::env::var("RETRORA_EMBEDDED_OFFLINE").ok().as_deref(),
            std::env::var("RETRORA_PRIVATE_SERVER").ok().as_deref(),
            std::env::var("RETRORA_SERVER_MODE").ok().as_deref(),
        )
    })
}

fn switch_value(value: Option<&str>) -> bool {
    !matches!(value.map(|v| v.trim().to_ascii_lowercase()).as_deref(), Some("0" | "off" | "false" | "no" | "disabled"))
}

fn flagging_enabled_for_env(
    anticheat: Option<&str>,
    embedded_offline: Option<&str>,
    private_server: Option<&str>,
    server_mode: Option<&str>,
) -> bool {
    if !switch_value(anticheat) {
        return false;
    }
    let truthy = |v: Option<&str>| {
        matches!(v.map(|s| s.trim().to_ascii_lowercase()).as_deref(), Some("1" | "true" | "yes" | "on" | "enabled"))
    };
    if truthy(embedded_offline) || truthy(private_server) {
        return false;
    }
    if matches!(
        server_mode.map(|s| s.trim().to_ascii_lowercase()).as_deref(),
        Some("offline" | "private" | "local" | "selfhost" | "self-hosted")
    ) {
        return false;
    }
    true
}

/// Creates the tables. Called from `db::open`, after the accounts schema.
pub fn migrate(conn: &Connection) -> Result<(), String> {
    conn.execute_batch(
        "CREATE TABLE IF NOT EXISTS bans (
            id         INTEGER PRIMARY KEY AUTOINCREMENT,
            account_id INTEGER NOT NULL REFERENCES accounts(id) ON DELETE CASCADE,
            reason     TEXT NOT NULL,
            banned_by  TEXT NOT NULL,
            created_at INTEGER NOT NULL,
            -- NULL means for good.
            expires_at INTEGER,
            -- Set when an admin lifts it; the row stays, so the history is kept.
            lifted_at  INTEGER,
            lifted_by  TEXT
        );
        CREATE INDEX IF NOT EXISTS bans_by_account ON bans (account_id);

        CREATE TABLE IF NOT EXISTS reports (
            id          INTEGER PRIMARY KEY AUTOINCREMENT,
            reporter_id INTEGER NOT NULL REFERENCES accounts(id) ON DELETE CASCADE,
            target_id   INTEGER NOT NULL REFERENCES accounts(id) ON DELETE CASCADE,
            reason      TEXT NOT NULL,
            detail      TEXT NOT NULL DEFAULT '',
            created_at  INTEGER NOT NULL,
            status      TEXT NOT NULL DEFAULT 'open',
            handled_by  TEXT,
            handled_at  INTEGER
        );
        CREATE INDEX IF NOT EXISTS reports_by_status ON reports (status);

        CREATE TABLE IF NOT EXISTS flags (
            id         INTEGER PRIMARY KEY AUTOINCREMENT,
            account_id INTEGER NOT NULL REFERENCES accounts(id) ON DELETE CASCADE,
            kind       TEXT NOT NULL,
            detail     TEXT NOT NULL DEFAULT '',
            created_at INTEGER NOT NULL
        );
        CREATE INDEX IF NOT EXISTS flags_by_account ON flags (account_id, created_at);

        -- A mute stops chat, not play. One row per account; `until` NULL means until lifted.
        CREATE TABLE IF NOT EXISTS mutes (
            account_id INTEGER PRIMARY KEY REFERENCES accounts(id) ON DELETE CASCADE,
            until      INTEGER,
            muted_by   TEXT NOT NULL,
            created_at INTEGER NOT NULL
        );
        CREATE TABLE IF NOT EXISTS voice_bans (
            account_id INTEGER PRIMARY KEY REFERENCES accounts(id) ON DELETE CASCADE,
            until      INTEGER,
            banned_by  TEXT NOT NULL,
            created_at INTEGER NOT NULL
        );
        CREATE TABLE IF NOT EXISTS rac_restricts (
            account_id INTEGER PRIMARY KEY REFERENCES accounts(id) ON DELETE CASCADE,
            until      INTEGER,
            reason     TEXT NOT NULL,
            created_at INTEGER NOT NULL
        );",
    )
    .map_err(|e| format!("Couldn't set up the moderation tables: {e}"))
}

#[derive(Clone, Debug, Serialize, PartialEq, Eq)]
pub struct Ban {
    pub id: i64,
    pub account_id: i64,
    pub username: String,
    pub reason: String,
    pub banned_by: String,
    pub created_at: i64,
    pub expires_at: Option<i64>,
    pub lifted_at: Option<i64>,
}

#[derive(Clone, Debug, Serialize, PartialEq, Eq)]
pub struct Report {
    pub id: i64,
    pub reporter: String,
    pub target: String,
    pub reason: String,
    pub detail: String,
    pub created_at: i64,
    pub status: String,
    pub handled_by: Option<String>,
}

#[derive(Clone, Debug, Serialize, PartialEq, Eq)]
pub struct Flag {
    pub id: i64,
    pub account_id: i64,
    pub username: String,
    pub kind: String,
    pub detail: String,
    pub created_at: i64,
}

fn lock(db: &Db) -> Result<std::sync::MutexGuard<'_, Connection>, String> {
    db.lock().map_err(|_| "Database is unavailable".to_string())
}

fn name_of(conn: &Connection, id: i64) -> String {
    conn.query_row("SELECT username FROM accounts WHERE id = ?1", [id], |r| r.get(0)).unwrap_or_else(|_| format!("#{id}"))
}

// ---------------------------------------------------------------------------
// Bans
// ---------------------------------------------------------------------------

/// Bans an account. `days` of `None` is for good. An account already banned has the old ban lifted
/// first, so there is at most one active ban and its reason is the latest one.
pub fn ban(db: &Db, account_id: i64, reason: &str, by: &str, days: Option<i64>) -> Result<i64, String> {
    let conn = lock(db)?;
    let now = db::now();
    conn.execute(
        "UPDATE bans SET lifted_at = ?1, lifted_by = ?2 WHERE account_id = ?3 AND lifted_at IS NULL",
        params![now, by, account_id],
    )
    .map_err(|e| format!("Couldn't replace the old ban: {e}"))?;
    let expires = days.filter(|d| *d > 0).map(|d| now + d * 86_400);
    conn.execute(
        "INSERT INTO bans (account_id, reason, banned_by, created_at, expires_at) VALUES (?1, ?2, ?3, ?4, ?5)",
        params![account_id, reason.trim(), by, now, expires],
    )
    .map_err(|e| format!("Couldn't ban the account: {e}"))?;
    Ok(conn.last_insert_rowid())
}

/// Lifts the active ban. True when there was one.
pub fn unban(db: &Db, account_id: i64, by: &str) -> Result<bool, String> {
    let conn = lock(db)?;
    let changed = conn
        .execute(
            "UPDATE bans SET lifted_at = ?1, lifted_by = ?2 WHERE account_id = ?3 AND lifted_at IS NULL",
            params![db::now(), by, account_id],
        )
        .map_err(|e| format!("Couldn't lift the ban: {e}"))?;
    Ok(changed > 0)
}

/// Mutes an account's chat for `minutes` (for good when `None`).
pub fn mute(db: &Db, account_id: i64, by: &str, minutes: Option<i64>) -> Result<(), String> {
    let conn = lock(db)?;
    let now = db::now();
    let until = minutes.filter(|m| *m > 0).map(|m| now + m * 60);
    conn.execute(
        "INSERT INTO mutes (account_id, until, muted_by, created_at) VALUES (?1, ?2, ?3, ?4)
         ON CONFLICT(account_id) DO UPDATE SET until = ?2, muted_by = ?3, created_at = ?4",
        params![account_id, until, by, now],
    )
    .map_err(|e| format!("Couldn't mute: {e}"))?;
    Ok(())
}

pub fn unmute(db: &Db, account_id: i64) -> Result<bool, String> {
    let conn = lock(db)?;
    let n = conn
        .execute("DELETE FROM mutes WHERE account_id = ?1", params![account_id])
        .map_err(|e| format!("Couldn't unmute: {e}"))?;
    Ok(n > 0)
}

pub fn voice_ban(db: &Db, account_id: i64, by: &str, minutes: Option<i64>) -> Result<(), String> {
    let conn = lock(db)?;
    let now = db::now();
    let until = minutes.filter(|m| *m > 0).map(|m| now + m * 60);
    conn.execute(
        "INSERT INTO voice_bans (account_id, until, banned_by, created_at) VALUES (?1, ?2, ?3, ?4)
         ON CONFLICT(account_id) DO UPDATE SET until = ?2, banned_by = ?3, created_at = ?4",
        params![account_id, until, by, now],
    )
    .map_err(|e| format!("Couldn't ban voice chat: {e}"))?;
    Ok(())
}

pub fn unvoice_ban(db: &Db, account_id: i64) -> Result<bool, String> {
    let conn = lock(db)?;
    let n = conn
        .execute("DELETE FROM voice_bans WHERE account_id = ?1", params![account_id])
        .map_err(|e| format!("Couldn't lift the voice ban: {e}"))?;
    Ok(n > 0)
}

pub fn restrict_public(db: &Db, account_id: i64, reason: &str, minutes: Option<i64>) -> Result<(), String> {
    let conn = lock(db)?;
    let now = db::now();
    let until = minutes.filter(|m| *m > 0).map(|m| now + m * 60);
    conn.execute(
        "INSERT INTO rac_restricts (account_id, until, reason, created_at) VALUES (?1, ?2, ?3, ?4)
         ON CONFLICT(account_id) DO UPDATE SET until = ?2, reason = ?3, created_at = ?4",
        params![account_id, until, reason.trim(), now],
    )
    .map_err(|e| format!("Couldn't restrict public play: {e}"))?;
    Ok(())
}

pub fn unrestrict_public(db: &Db, account_id: i64) -> Result<bool, String> {
    let conn = lock(db)?;
    let n = conn
        .execute("DELETE FROM rac_restricts WHERE account_id = ?1", params![account_id])
        .map_err(|e| format!("Couldn't lift the public-play restriction: {e}"))?;
    Ok(n > 0)
}

pub fn is_public_restricted(db: &Db, account_id: i64) -> Result<bool, String> {
    let conn = lock(db)?;
    let now = db::now();
    conn.query_row(
        "SELECT COUNT(*) FROM rac_restricts WHERE account_id = ?1 AND (until IS NULL OR until > ?2)",
        params![account_id, now],
        |r| r.get::<_, i64>(0),
    )
    .map(|n| n > 0)
    .map_err(|e| format!("Couldn't read public-play restrictions: {e}"))
}

#[derive(Clone, Debug, Serialize, PartialEq, Eq)]
pub struct Restrict {
    pub account_id: i64,
    pub username: String,
    pub reason: String,
    pub until: Option<i64>,
    pub created_at: i64,
}

pub fn list_restricts(db: &Db) -> Result<Vec<Restrict>, String> {
    let conn = lock(db)?;
    let now = db::now();
    let mut stmt = conn
        .prepare(
            "SELECT account_id, reason, until, created_at FROM rac_restricts
             WHERE until IS NULL OR until > ?1 ORDER BY created_at DESC LIMIT 500",
        )
        .map_err(|e| format!("Couldn't list public-play restrictions: {e}"))?;
    let rows = stmt
        .query_map(params![now], |r| {
            Ok(Restrict {
                account_id: r.get(0)?,
                username: String::new(),
                reason: r.get(1)?,
                until: r.get(2)?,
                created_at: r.get(3)?,
            })
        })
        .map_err(|e| format!("Couldn't list public-play restrictions: {e}"))?;
    let mut out = Vec::new();
    for row in rows {
        let mut row = row.map_err(|e| format!("Couldn't list public-play restrictions: {e}"))?;
        row.username = name_of(&conn, row.account_id);
        out.push(row);
    }
    Ok(out)
}

#[derive(Clone, Debug, Serialize, PartialEq, Eq)]
pub struct Mute {
    pub account_id: i64,
    pub username: String,
    pub until: Option<i64>,
    pub muted_by: String,
    pub created_at: i64,
}

pub fn list_mutes(db: &Db) -> Result<Vec<Mute>, String> {
    let conn = lock(db)?;
    let now = db::now();
    let mut stmt = conn
        .prepare(
            "SELECT account_id, until, muted_by, created_at FROM mutes
             WHERE until IS NULL OR until > ?1 ORDER BY created_at DESC LIMIT 500",
        )
        .map_err(|e| format!("Couldn't list mutes: {e}"))?;
    let rows = stmt
        .query_map(params![now], |r| {
            Ok(Mute {
                account_id: r.get(0)?,
                username: String::new(),
                until: r.get(1)?,
                muted_by: r.get(2)?,
                created_at: r.get(3)?,
            })
        })
        .map_err(|e| format!("Couldn't list mutes: {e}"))?;
    let mut out = Vec::new();
    for row in rows {
        let mut row = row.map_err(|e| format!("Couldn't list mutes: {e}"))?;
        row.username = name_of(&conn, row.account_id);
        out.push(row);
    }
    Ok(out)
}

#[derive(Clone, Debug, Serialize, PartialEq, Eq)]
pub struct VoiceBan {
    pub account_id: i64,
    pub username: String,
    pub until: Option<i64>,
    pub banned_by: String,
    pub created_at: i64,
}

pub fn list_voice_bans(db: &Db) -> Result<Vec<VoiceBan>, String> {
    let conn = lock(db)?;
    let now = db::now();
    let mut stmt = conn
        .prepare(
            "SELECT account_id, until, banned_by, created_at FROM voice_bans
             WHERE until IS NULL OR until > ?1 ORDER BY created_at DESC LIMIT 500",
        )
        .map_err(|e| format!("Couldn't list voice bans: {e}"))?;
    let rows = stmt
        .query_map(params![now], |r| {
            Ok(VoiceBan {
                account_id: r.get(0)?,
                username: String::new(),
                until: r.get(1)?,
                banned_by: r.get(2)?,
                created_at: r.get(3)?,
            })
        })
        .map_err(|e| format!("Couldn't list voice bans: {e}"))?;
    let mut out = Vec::new();
    for row in rows {
        let mut row = row.map_err(|e| format!("Couldn't list voice bans: {e}"))?;
        row.username = name_of(&conn, row.account_id);
        out.push(row);
    }
    Ok(out)
}

pub fn is_voice_banned(db: &Db, account_id: i64) -> Result<bool, String> {
    let conn = lock(db)?;
    let now = db::now();
    conn.query_row(
        "SELECT COUNT(*) FROM voice_bans WHERE account_id = ?1 AND (until IS NULL OR until > ?2)",
        params![account_id, now],
        |r| r.get::<_, i64>(0),
    )
    .map(|n| n > 0)
    .map_err(|e| format!("Couldn't read voice bans: {e}"))
}

/// Whether the account is muted right now.
pub fn is_muted(db: &Db, account_id: i64) -> Result<bool, String> {
    let conn = lock(db)?;
    let now = db::now();
    conn.query_row(
        "SELECT COUNT(*) FROM mutes WHERE account_id = ?1 AND (until IS NULL OR until > ?2)",
        params![account_id, now],
        |r| r.get::<_, i64>(0),
    )
    .map(|n| n > 0)
    .map_err(|e| format!("Couldn't read mutes: {e}"))
}

/// The ban in force right now, if any: not lifted, and not past its end.
pub fn active_ban(db: &Db, account_id: i64) -> Result<Option<Ban>, String> {
    let conn = lock(db)?;
    let now = db::now();
    conn.query_row(
        "SELECT id, account_id, reason, banned_by, created_at, expires_at, lifted_at FROM bans
         WHERE account_id = ?1 AND lifted_at IS NULL AND (expires_at IS NULL OR expires_at > ?2)
         ORDER BY id DESC LIMIT 1",
        params![account_id, now],
        |r| {
            Ok(Ban {
                id: r.get(0)?,
                account_id: r.get(1)?,
                username: String::new(),
                reason: r.get(2)?,
                banned_by: r.get(3)?,
                created_at: r.get(4)?,
                expires_at: r.get(5)?,
                lifted_at: r.get(6)?,
            })
        },
    )
    .optional()
    .map(|b| {
        b.map(|mut b| {
            b.username = name_of(&conn, b.account_id);
            b
        })
    })
    .map_err(|e| format!("Couldn't read bans: {e}"))
}

/// Bans, newest first. `active_only` leaves out lifted and expired ones.
pub fn list_bans(db: &Db, active_only: bool) -> Result<Vec<Ban>, String> {
    let conn = lock(db)?;
    let now = db::now();
    let mut stmt = conn
        .prepare(
            "SELECT id, account_id, reason, banned_by, created_at, expires_at, lifted_at FROM bans
             WHERE (?1 = 0) OR (lifted_at IS NULL AND (expires_at IS NULL OR expires_at > ?2))
             ORDER BY id DESC LIMIT 500",
        )
        .map_err(|e| format!("Couldn't list bans: {e}"))?;
    let rows = stmt
        .query_map(params![active_only as i64, now], |r| {
            Ok(Ban {
                id: r.get(0)?,
                account_id: r.get(1)?,
                username: String::new(),
                reason: r.get(2)?,
                banned_by: r.get(3)?,
                created_at: r.get(4)?,
                expires_at: r.get(5)?,
                lifted_at: r.get(6)?,
            })
        })
        .map_err(|e| format!("Couldn't list bans: {e}"))?;
    let mut out = Vec::new();
    for b in rows {
        let mut b = b.map_err(|e| format!("Couldn't list bans: {e}"))?;
        b.username = name_of(&conn, b.account_id);
        out.push(b);
    }
    Ok(out)
}

// ---------------------------------------------------------------------------
// Reports
// ---------------------------------------------------------------------------

/// Files a report. A player cannot report themselves, and the same player cannot file more than
/// five open reports against the same target (a queue should hold different complaints, not one
/// complaint repeated).
pub fn report(db: &Db, reporter_id: i64, target_id: i64, reason: &str, detail: &str) -> Result<i64, String> {
    if reporter_id == target_id {
        return Err("You can't report yourself.".into());
    }
    let reason = reason.trim();
    if reason.is_empty() {
        return Err("Say what the report is for.".into());
    }
    let conn = lock(db)?;
    let open: i64 = conn
        .query_row(
            "SELECT COUNT(*) FROM reports WHERE reporter_id = ?1 AND target_id = ?2 AND status = 'open'",
            params![reporter_id, target_id],
            |r| r.get(0),
        )
        .map_err(|e| format!("Couldn't file the report: {e}"))?;
    if open >= 5 {
        return Err("You already have several open reports against that player.".into());
    }
    conn.execute(
        "INSERT INTO reports (reporter_id, target_id, reason, detail, created_at) VALUES (?1, ?2, ?3, ?4, ?5)",
        params![reporter_id, target_id, reason.chars().take(120).collect::<String>(), detail.chars().take(1000).collect::<String>(), db::now()],
    )
    .map_err(|e| format!("Couldn't file the report: {e}"))?;
    Ok(conn.last_insert_rowid())
}

pub fn report_cosmetic(db: &Db, reporter_id: i64, owner_id: i64, cosmetic_id: i64, name: &str, reason: &str, detail: &str) -> Result<i64, String> {
    let reason = reason.trim();
    if reason.is_empty() {
        return Err("Say what the report is for.".into());
    }
    let detail = format!("Custom cosmetic #{cosmetic_id} \"{name}\". {}", detail.trim());
    report(db, reporter_id, owner_id, &format!("Custom skin: {reason}"), &detail)
}

/// Reports, newest first, optionally only those with this status (`open`, `actioned`, `dismissed`).
pub fn reports(db: &Db, status: Option<&str>) -> Result<Vec<Report>, String> {
    let conn = lock(db)?;
    let mut stmt = conn
        .prepare(
            "SELECT id, reporter_id, target_id, reason, detail, created_at, status, handled_by FROM reports
             WHERE (?1 IS NULL OR status = ?1) ORDER BY id DESC LIMIT 500",
        )
        .map_err(|e| format!("Couldn't list reports: {e}"))?;
    let rows = stmt
        .query_map(params![status], |r| {
            Ok((r.get::<_, i64>(0)?, r.get::<_, i64>(1)?, r.get::<_, i64>(2)?, r.get::<_, String>(3)?, r.get::<_, String>(4)?, r.get::<_, i64>(5)?, r.get::<_, String>(6)?, r.get::<_, Option<String>>(7)?))
        })
        .map_err(|e| format!("Couldn't list reports: {e}"))?;
    let mut out = Vec::new();
    for row in rows {
        let (id, reporter, target, reason, detail, created_at, status, handled_by) = row.map_err(|e| format!("Couldn't list reports: {e}"))?;
        out.push(Report { id, reporter: name_of(&conn, reporter), target: name_of(&conn, target), reason, detail, created_at, status, handled_by });
    }
    Ok(out)
}

/// Closes a report as `actioned` or `dismissed`. False when there is no such open report.
pub fn resolve_report(db: &Db, id: i64, status: &str, by: &str) -> Result<bool, String> {
    if status != "actioned" && status != "dismissed" {
        return Err("A report is closed as actioned or dismissed.".into());
    }
    let conn = lock(db)?;
    let changed = conn
        .execute(
            "UPDATE reports SET status = ?1, handled_by = ?2, handled_at = ?3 WHERE id = ?4 AND status = 'open'",
            params![status, by, db::now(), id],
        )
        .map_err(|e| format!("Couldn't close the report: {e}"))?;
    Ok(changed > 0)
}

// ---------------------------------------------------------------------------
// Flags and the detector
// ---------------------------------------------------------------------------

/// Records something suspicious. Never fails the request that caused it: a flag that cannot be
/// written is logged and dropped.
pub fn flag(db: &Db, account_id: i64, kind: &str, detail: &str) {
    if !enabled() {
        return;
    }
    let Ok(conn) = lock(db) else { return };
    if let Err(e) = conn.execute(
        "INSERT INTO flags (account_id, kind, detail, created_at) VALUES (?1, ?2, ?3, ?4)",
        params![account_id, kind, detail.chars().take(300).collect::<String>(), db::now()],
    ) {
        tracing::warn!("couldn't record a flag: {e}");
    }
}

/// Flags, newest first, for one account or for everyone.
pub fn flags(db: &Db, account_id: Option<i64>) -> Result<Vec<Flag>, String> {
    let conn = lock(db)?;
    let mut stmt = conn
        .prepare("SELECT id, account_id, kind, detail, created_at FROM flags WHERE (?1 IS NULL OR account_id = ?1) ORDER BY id DESC LIMIT 500")
        .map_err(|e| format!("Couldn't list flags: {e}"))?;
    let rows = stmt
        .query_map(params![account_id], |r| Ok((r.get::<_, i64>(0)?, r.get::<_, i64>(1)?, r.get::<_, String>(2)?, r.get::<_, String>(3)?, r.get::<_, i64>(4)?)))
        .map_err(|e| format!("Couldn't list flags: {e}"))?;
    let mut out = Vec::new();
    for row in rows {
        let (id, account_id, kind, detail, created_at) = row.map_err(|e| format!("Couldn't list flags: {e}"))?;
        out.push(Flag { id, account_id, username: name_of(&conn, account_id), kind, detail, created_at });
    }
    Ok(out)
}

/// Clears all flags, or every flag belonging to one account. Returns the number of rows deleted.
pub fn clear_flags(db: &Db, account_id: Option<i64>) -> Result<usize, String> {
    let conn = lock(db)?;
    let deleted = match account_id {
        Some(id) => conn.execute("DELETE FROM flags WHERE account_id = ?1", params![id]),
        None => conn.execute("DELETE FROM flags", []),
    }
    .map_err(|e| format!("Couldn't clear flags: {e}"))?;
    Ok(deleted)
}

/// Deletes one flag row by id. Returns false when no flag with that id exists.
pub fn delete_flag(db: &Db, id: i64) -> Result<bool, String> {
    let conn = lock(db)?;
    let deleted = conn
        .execute("DELETE FROM flags WHERE id = ?1", params![id])
        .map_err(|e| format!("Couldn't delete flag: {e}"))?;
    Ok(deleted > 0)
}

/// Removals from a match for cross-teaming (`CROSS_TEAMING`) in a week that ban an account, and for how many days.
pub const CROSS_TEAMING_BAN_AFTER: usize = 3;
pub const CROSS_TEAMING_BAN_DAYS: i64 = 3;
pub const CROSS_TEAMING: &str = "cross_teaming";

/// A player the match server caught cooperating with an enemy, warned, and removed from the match. Recorded as a
/// `cross_teaming` flag; the [`CROSS_TEAMING_BAN_AFTER`]th removal in 7 days bans the account for [`CROSS_TEAMING_BAN_DAYS`]
/// days. The owner and admins are flagged but never banned by this, as with [`AntiCheat::observe`].
pub fn cross_teaming_removed(db: &Db, account_id: i64, detail: &str) -> Verdict {
    if !enabled() {
        return Verdict::Noted;
    }
    flag(db, account_id, CROSS_TEAMING, detail);
    crate::rac::after_detection(db, account_id, CROSS_TEAMING, default_autoban())
}

pub fn default_autoban() -> usize {
    std::env::var("RETRORA_AC_AUTOBAN").ok().and_then(|v| v.parse().ok()).unwrap_or(25)
}

pub fn flags_of_kind_since(db: &Db, account_id: i64, kind: &str, since: i64) -> usize {
    let Ok(conn) = lock(db) else { return 0 };
    conn.query_row(
        "SELECT COUNT(*) FROM flags WHERE account_id = ?1 AND kind = ?2 AND created_at >= ?3",
        params![account_id, kind, since],
        |r| r.get::<_, i64>(0),
    )
        .map(|n| n as usize)
        .unwrap_or(0)
}

pub fn flags_since(db: &Db, account_id: i64, since: i64) -> usize {
    let Ok(conn) = lock(db) else { return 0 };
    // `soft_` flags are recorded for an admin to read but never count towards an automatic ban:
    // they are for rules whose false-positive rate is not yet known.
    conn.query_row(
        "SELECT COUNT(*) FROM flags WHERE account_id = ?1 AND created_at >= ?2 AND substr(kind, 1, 5) != 'soft_'",
        params![account_id, since],
        |r| r.get::<_, i64>(0),
    )
        .map(|n| n as usize)
        .unwrap_or(0)
}

/// What the detector decided about a flagged action.
#[derive(Debug, PartialEq, Eq)]
pub enum Verdict {
    Noted,
    Restricted,
    Banned,
}

/// Watches what accounts do and bans the ones that keep breaking the rules.
pub struct AntiCheat {
    db: Db,
    /// Flags in an hour that bans an account. 0 turns automatic bans off.
    autoban: usize,
    /// Recent actions per (account, bucket), in milliseconds, for the rate limits.
    recent: Mutex<HashMap<(i64, &'static str), VecDeque<i64>>>,
}

impl AntiCheat {
    pub fn new(db: Db) -> Self {
        Self::with_limit(db, default_autoban())
    }

    pub fn with_limit(db: Db, autoban: usize) -> Self {
        Self { db, autoban, recent: Mutex::default() }
    }

    /// Records a flag and, if the account has now collected too many in the last hour, bans it.
    /// The server's owner and admins are flagged but never auto-banned, so a misfiring rule cannot
    /// lock the people who would fix it out of their own server.
    pub fn observe(&self, account_id: i64, kind: &str, detail: &str) -> Verdict {
        if !enabled() {
            return Verdict::Noted;
        }
        flag(&self.db, account_id, kind, detail);
        crate::rac::after_detection(&self.db, account_id, kind, self.autoban)
    }

    /// Counts one action in `bucket` and says whether this account has done more than `max` of them
    /// in the last `per_ms` milliseconds. Going over is itself flagged (once per window, so a flood
    /// is one flag and not a thousand).
    pub fn too_fast(&self, account_id: i64, bucket: &'static str, max: usize, per_ms: i64, now_ms: i64) -> bool {
        let over = {
            let mut recent = self.recent.lock().unwrap();
            let q = recent.entry((account_id, bucket)).or_default();
            while q.front().is_some_and(|t| now_ms - *t > per_ms) {
                q.pop_front();
            }
            q.push_back(now_ms);
            q.len() == max + 1
        };
        if over {
            self.observe(account_id, &format!("rate_{bucket}"), &format!("more than {max} in {} ms", per_ms));
        }
        self.recent.lock().unwrap().get(&(account_id, bucket)).is_some_and(|q| q.len() > max)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn test_db(name: &str) -> (Db, i64, i64, i64) {
        let dir = std::env::temp_dir().join(format!("retrora-mod-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let conn = db::open(&dir.join("t.db")).unwrap();
        let db: Db = std::sync::Arc::new(Mutex::new(conn));
        let a = db::create_account(&db, "alice", "x", false).unwrap().id;
        let b = db::create_account(&db, "bobby", "x", false).unwrap().id;
        let admin = db::create_account(&db, "hitboyxx23", "x", true).unwrap().id;
        (db, a, b, admin)
    }

    #[test]
    fn a_ban_blocks_until_it_is_lifted_and_keeps_its_history() {
        let (db, a, b, _) = test_db("ban");
        assert!(active_ban(&db, a).unwrap().is_none());
        ban(&db, a, "cheating", "hitboyxx23", None).unwrap();
        let got = active_ban(&db, a).unwrap().expect("banned");
        assert_eq!((got.reason.as_str(), got.username.as_str(), got.banned_by.as_str()), ("cheating", "alice", "hitboyxx23"));
        assert!(active_ban(&db, b).unwrap().is_none(), "another account is unaffected");
        assert!(unban(&db, a, "hitboyxx23").unwrap());
        assert!(active_ban(&db, a).unwrap().is_none());
        assert!(!unban(&db, a, "hitboyxx23").unwrap(), "nothing left to lift");
        assert_eq!(list_bans(&db, false).unwrap().len(), 1, "the lifted ban is still in the history");
        assert!(list_bans(&db, true).unwrap().is_empty());
    }

    #[test]
    fn a_timed_ban_ends_and_a_new_ban_replaces_the_old_one() {
        let (db, a, _, _) = test_db("timed");
        ban(&db, a, "first", "admin", Some(1)).unwrap();
        // Make it already over.
        db.lock().unwrap().execute("UPDATE bans SET expires_at = ?1", [db::now() - 5]).unwrap();
        assert!(active_ban(&db, a).unwrap().is_none(), "an expired ban does not hold");
        ban(&db, a, "second", "admin", None).unwrap();
        ban(&db, a, "third", "admin", None).unwrap();
        assert_eq!(active_ban(&db, a).unwrap().unwrap().reason, "third");
        assert_eq!(list_bans(&db, true).unwrap().len(), 1, "only one ban is ever active");
    }

    #[test]
    fn reports_queue_and_are_closed_once() {
        let (db, a, b, _) = test_db("report");
        assert!(report(&db, a, a, "x", "").is_err(), "not yourself");
        assert!(report(&db, a, b, "  ", "").is_err(), "a reason is needed");
        let id = report(&db, a, b, "aimbot", "killed me through a wall").unwrap();
        let open = reports(&db, Some("open")).unwrap();
        assert_eq!((open.len(), open[0].reporter.as_str(), open[0].target.as_str()), (1, "alice", "bobby"));
        assert!(resolve_report(&db, id, "bogus", "admin").is_err());
        assert!(resolve_report(&db, id, "actioned", "hitboyxx23").unwrap());
        assert!(!resolve_report(&db, id, "dismissed", "hitboyxx23").unwrap(), "already closed");
        assert!(reports(&db, Some("open")).unwrap().is_empty());
        assert_eq!(reports(&db, None).unwrap()[0].handled_by.as_deref(), Some("hitboyxx23"));
        for _ in 0..5 {
            let _ = report(&db, a, b, "again", "");
        }
        assert!(report(&db, a, b, "once more", "").is_err(), "the same complaint is not queued without end");
    }

    #[test]
    fn the_third_cross_teaming_removal_in_a_week_bans_for_three_days_but_never_an_admin() {
        let (db, a, b, admin) = test_db("crossteam");
        assert!(matches!(cross_teaming_removed(&db, a, "match 1"), Verdict::Noted));
        assert!(matches!(cross_teaming_removed(&db, a, "match 2"), Verdict::Noted));
        // Older removals do not count.
        flag(&db, b, CROSS_TEAMING, "long ago");
        db.lock().unwrap().execute("UPDATE flags SET created_at = ?1 WHERE account_id = ?2", [db::now() - 8 * 86400, b]).unwrap();
        assert!(matches!(cross_teaming_removed(&db, b, "match 1"), Verdict::Noted));
        assert!(matches!(cross_teaming_removed(&db, a, "match 3"), Verdict::Banned));
        let ban = active_ban(&db, a).unwrap().expect("banned");
        assert_eq!(ban.banned_by, "RAC");
        assert!(active_ban(&db, b).unwrap().is_none());
        for n in 0..4 {
            assert!(matches!(cross_teaming_removed(&db, admin, &format!("match {n}")), Verdict::Noted));
        }
        assert!(active_ban(&db, admin).unwrap().is_none());
    }

    #[test]
    fn enough_flags_in_an_hour_ban_an_account_but_never_an_admin() {
        let (db, a, _, admin) = test_db("autoban");
        let ac = AntiCheat::with_limit(db.clone(), 3);
        assert_eq!(ac.observe(a, "price_tamper", "x"), Verdict::Noted);
        assert_eq!(ac.observe(a, "unknown_offer", "x"), Verdict::Noted);
        // Soft flags are kept but do not tip the account over.
        for _ in 0..20 {
            assert_eq!(ac.observe(a, "soft_equip_unowned", "x"), Verdict::Noted);
        }
        assert!(active_ban(&db, a).unwrap().is_none());
        assert_eq!(ac.observe(a, "price_tamper", "x"), Verdict::Banned);
        let ban = active_ban(&db, a).unwrap().expect("banned");
        assert_eq!(ban.banned_by, "RAC");
        assert!(ban.expires_at.is_some(), "an automatic ban is for a week, not for good, so a false positive heals");
        for _ in 0..10 {
            assert_eq!(ac.observe(admin, "price_tamper", "x"), Verdict::Noted);
        }
        assert!(active_ban(&db, admin).unwrap().is_none(), "admins are flagged, not banned");
        assert_eq!(flags(&db, Some(admin)).unwrap().len(), 10, "but the flags are kept");
    }

    #[test]
    fn the_anticheat_switch_is_on_unless_clearly_turned_off() {
        assert!(switch_value(None));
        assert!(switch_value(Some("")));
        assert!(switch_value(Some("on")));
        assert!(switch_value(Some("1")));
        for off in ["0", "off", "OFF", " false ", "no", "disabled"] {
            assert!(!switch_value(Some(off)), "{off}");
        }
        assert!(flagging_enabled_for_env(None, None, None, None));
        assert!(flagging_enabled_for_env(Some("on"), Some("0"), Some("0"), Some("public")));
        assert!(!flagging_enabled_for_env(Some("off"), None, None, None));
        assert!(!flagging_enabled_for_env(None, Some("1"), None, None));
        assert!(!flagging_enabled_for_env(None, None, Some("true"), None));
        assert!(!flagging_enabled_for_env(None, None, None, Some("private")));
        assert!(!flagging_enabled_for_env(None, None, None, Some("offline")));
        assert!(!flagging_enabled_for_env(None, None, None, Some("local")));
    }

    #[test]
    fn a_limit_of_zero_flags_and_never_bans() {
        let (db, a, _, _) = test_db("noban");
        let ac = AntiCheat::with_limit(db.clone(), 0);
        for _ in 0..50 {
            ac.observe(a, "price_tamper", "x");
        }
        assert!(active_ban(&db, a).unwrap().is_none());
        assert_eq!(flags(&db, Some(a)).unwrap().len(), 50);
    }

    #[test]
    fn a_flood_is_cut_off_and_flagged_once_per_window() {
        let (db, a, _, _) = test_db("rate");
        let ac = AntiCheat::with_limit(db.clone(), 0);
        // Ten in a window of one second are fine; the eleventh is too fast.
        for i in 0..10 {
            assert!(!ac.too_fast(a, "profile", 10, 1000, i), "{i}");
        }
        assert!(ac.too_fast(a, "profile", 10, 1000, 10));
        for i in 11..40 {
            assert!(ac.too_fast(a, "profile", 10, 1000, i));
        }
        assert_eq!(flags(&db, Some(a)).unwrap().len(), 1, "a flood is one flag, not forty");
        // A second later the window has emptied.
        assert!(!ac.too_fast(a, "profile", 10, 1000, 5000));
    }

    #[test]
    fn a_mute_holds_until_lifted_or_over_and_only_for_that_account() {
        let (db, a, b, _) = test_db("mute");
        assert!(!is_muted(&db, a).unwrap());
        mute(&db, a, "hitboyxx23", None).unwrap();
        assert!(is_muted(&db, a).unwrap());
        assert!(!is_muted(&db, b).unwrap());
        assert!(unmute(&db, a).unwrap());
        assert!(!is_muted(&db, a).unwrap());
        assert!(!unmute(&db, a).unwrap(), "nothing left to lift");
        mute(&db, a, "hitboyxx23", Some(5)).unwrap();
        db.lock().unwrap().execute("UPDATE mutes SET until = ?1", [db::now() - 5]).unwrap();
        assert!(!is_muted(&db, a).unwrap(), "a timed mute ends");
    }

    #[test]
    fn a_voice_ban_holds_until_lifted_or_over_and_only_for_that_account() {
        let (db, a, b, _) = test_db("voiceban");
        assert!(!is_voice_banned(&db, a).unwrap());
        voice_ban(&db, a, "hitboyxx23", None).unwrap();
        assert!(is_voice_banned(&db, a).unwrap());
        assert!(!is_voice_banned(&db, b).unwrap());
        assert!(!is_muted(&db, a).unwrap());
        assert!(unvoice_ban(&db, a).unwrap());
        assert!(!is_voice_banned(&db, a).unwrap());
        voice_ban(&db, a, "hitboyxx23", Some(5)).unwrap();
        db.lock().unwrap().execute("UPDATE voice_bans SET until = ?1", [db::now() - 5]).unwrap();
        assert!(!is_voice_banned(&db, a).unwrap(), "a timed voice ban ends");
    }

    #[test]
    fn anticheat_test_soft_aim_kinds_are_recorded_and_never_autoban() {
        let (db, a, _, _) = test_db("softaim");
        let kinds = [
            "soft_aim_silent",
            "soft_aim_perfect",
            "soft_aim_snap",
            "soft_aim_accuracy",
            "soft_aim_through_walls",
        ];
        let ac = AntiCheat::with_limit(db.clone(), 2);
        for kind in kinds {
            assert_eq!(ac.observe(a, kind, "anticheat_test"), Verdict::Noted);
        }
        let got: Vec<_> = flags(&db, Some(a)).unwrap().into_iter().map(|f| f.kind).collect();
        for kind in kinds {
            assert!(got.iter().any(|k| k == kind), "missing {kind} in {got:?}");
        }
        assert!(active_ban(&db, a).unwrap().is_none());
        assert_eq!(ac.observe(a, "price_tamper", "hard"), Verdict::Noted);
        assert_eq!(ac.observe(a, "price_tamper", "hard"), Verdict::Banned);
    }

    #[test]
    fn clear_and_delete_flags_remove_expected_rows() {
        let (db, a, b, _) = test_db("clear_flags");
        flag(&db, a, "price_tamper", "one");
        flag(&db, a, "unknown_offer", "two");
        flag(&db, b, "cross_teaming", "three");

        let a_flags = flags(&db, Some(a)).unwrap();
        assert_eq!(a_flags.len(), 2);
        assert!(delete_flag(&db, a_flags[0].id).unwrap());
        assert!(!delete_flag(&db, a_flags[0].id).unwrap());
        assert_eq!(flags(&db, Some(a)).unwrap().len(), 1);
        assert_eq!(flags(&db, Some(b)).unwrap().len(), 1);

        assert_eq!(clear_flags(&db, Some(a)).unwrap(), 1);
        assert!(flags(&db, Some(a)).unwrap().is_empty());
        assert_eq!(flags(&db, Some(b)).unwrap().len(), 1);

        flag(&db, a, "rate_limit", "four");
        assert_eq!(clear_flags(&db, None).unwrap(), 2);
        assert!(flags(&db, None).unwrap().is_empty());
    }
}
