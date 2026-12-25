//! SQLite storage: accounts, sessions, build catalogue, and presence.
//!
//! SQLite keeps the server a single file to deploy. The connection is shared behind a
//! mutex, which is fine at this scale; moving to Postgres means swapping this module.

use rusqlite::{Connection, OptionalExtension, params};
use std::path::Path;
use std::sync::{Arc, Mutex};

pub type Db = Arc<Mutex<Connection>>;

#[derive(Clone, Debug)]
pub struct Account {
    pub id: i64,
    pub username: String,
    pub password_hash: String,
    pub is_admin: bool,
}

#[derive(Clone, Debug)]
pub struct Build {
    pub id: String,
    pub name: String,
    pub game: String,
    pub season: String,
    pub description: String,
    /// Only these accounts may download the build; empty means everyone.
    pub allowed: Vec<String>,
    pub uploaded_at: i64,
}

#[derive(Clone, Debug)]
pub struct Player {
    pub username: String,
    pub status: String,
    pub last_seen: i64,
    pub build_version: String,
}

pub fn open(path: &Path) -> Result<Connection, String> {
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir).map_err(|e| format!("Couldn't create the data folder: {e}"))?;
    }
    let conn = Connection::open(path).map_err(|e| format!("Couldn't open the database: {e}"))?;
    // WAL lets readers work while a write is in flight.
    conn.pragma_update(None, "journal_mode", "WAL").ok();
    conn.pragma_update(None, "foreign_keys", "ON").ok();
    migrate(&conn)?;
    crate::player_settings::migrate(&conn)?;
    crate::moderation::migrate(&conn)?;
    crate::cosmetics::migrate(&conn)?;
    crate::friends::migrate(&conn)?;
    crate::api::social::migrate(&conn)?;
    crate::api::chapter5_progress::migrate(&conn).map_err(|error| format!("Could not prepare Chapter 5 progression: {error}"))?;
    crate::two_factor::migrate(&conn)?;
    let _ = conn.execute("ALTER TABLE refresh_tokens ADD COLUMN mfa_epoch INTEGER", []);
    let _ = conn.execute("ALTER TABLE presence ADD COLUMN build_version TEXT NOT NULL DEFAULT ''", []);
    let _ = conn.execute("ALTER TABLE accounts ADD COLUMN signup_platform TEXT NOT NULL DEFAULT ''", []);
    Ok(conn)
}

fn migrate(conn: &Connection) -> Result<(), String> {
    conn.execute_batch(
        "CREATE TABLE IF NOT EXISTS accounts (
            id            INTEGER PRIMARY KEY AUTOINCREMENT,
            username      TEXT NOT NULL UNIQUE COLLATE NOCASE,
            password_hash TEXT NOT NULL,
            is_admin      INTEGER NOT NULL DEFAULT 0,
            created_at    INTEGER NOT NULL
        );

        CREATE TABLE IF NOT EXISTS refresh_tokens (
            token      TEXT PRIMARY KEY,
            account_id INTEGER NOT NULL REFERENCES accounts(id) ON DELETE CASCADE,
            expires_at INTEGER NOT NULL
        );

        CREATE TABLE IF NOT EXISTS retired_usernames (
            username TEXT PRIMARY KEY COLLATE NOCASE,
            account_id INTEGER NOT NULL
        );

        CREATE TABLE IF NOT EXISTS builds (
            id          TEXT PRIMARY KEY,
            name        TEXT NOT NULL,
            game        TEXT NOT NULL,
            season      TEXT NOT NULL DEFAULT '',
            description TEXT NOT NULL DEFAULT '',
            allowed     TEXT NOT NULL DEFAULT '',
            uploaded_at INTEGER NOT NULL
        );

        CREATE TABLE IF NOT EXISTS presence (
            username  TEXT PRIMARY KEY,
            status    TEXT NOT NULL DEFAULT 'in menus',
            last_seen INTEGER NOT NULL,
            build_version TEXT NOT NULL DEFAULT ''
        );

        -- A player's name inside one game. Separate from the account name, because the
        -- games have separate namespaces: `UNIQUE (game, username)` rather than a unique
        -- username, so the same name can be held once in Fortnite and once in Roblox, by
        -- the same player or by different ones. `PRIMARY KEY (account_id, game)` keeps it
        -- to one name per player per game, and an upsert is how a rename happens.
        CREATE TABLE IF NOT EXISTS game_names (
            account_id INTEGER NOT NULL REFERENCES accounts(id) ON DELETE CASCADE,
            game       TEXT NOT NULL,
            username   TEXT NOT NULL COLLATE NOCASE,
            updated_at INTEGER NOT NULL,
            PRIMARY KEY (account_id, game),
            UNIQUE (game, username)
        );

        -- Codes a player can redeem, and who has already redeemed them.
        --
        -- `code` is the primary key, so one code cannot mean two different things. `game` is
        -- empty for a code that works in every game, which is how a shared code is written.
        -- `grants` is the JSON a redemption applies, so a single code can grant several
        -- things at once.
        CREATE TABLE IF NOT EXISTS codes (
            code       TEXT PRIMARY KEY COLLATE NOCASE,
            game       TEXT NOT NULL DEFAULT '',
            grants     TEXT NOT NULL DEFAULT '{}',
            -- How many players may redeem it. 0 means no limit, which is what a shared code
            -- wants: the point of a creator's code is that their followers can all use it.
            max_uses   INTEGER NOT NULL DEFAULT 0,
            created_at INTEGER NOT NULL
        );

        -- One row per player per code, which is what makes an already-redeemed code
        -- answerable without a race between two requests from the same account.
        CREATE TABLE IF NOT EXISTS code_redemptions (
            code        TEXT NOT NULL REFERENCES codes(code) ON DELETE CASCADE,
            account_id  INTEGER NOT NULL REFERENCES accounts(id) ON DELETE CASCADE,
            redeemed_at INTEGER NOT NULL,
            PRIMARY KEY (code, account_id)
        );",
    )
    .map_err(|e| format!("Couldn't set up the database: {e}"))
}

// ---------------------------------------------------------------------------
// Accounts
// ---------------------------------------------------------------------------

/// Usernames are used in URLs and chat, so keep them boring.
pub fn valid_username(name: &str) -> bool {
    let len = name.chars().count();
    (3..=24).contains(&len)
        && name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-')
}

/// A display name (the name a game shows, `game_names`): 3-24 characters of letters and digits in the scripts the games can draw (Latin
/// with its accents, Greek, Cyrillic: 1.8.1 ships Burbank, Noto Sans and Roboto, which have no other scripts), plus `_ - .`. Letters
/// may not mix Latin with Greek or Cyrillic, so a name cannot borrow lookalike letters to pass for someone else's ("НitBoy", with a
/// Cyrillic Н). The login username stays plain ASCII ([`valid_username`]): it is part of the sign-in address the game sends.
pub fn valid_display_name(name: &str) -> bool {
    #[derive(PartialEq, Clone, Copy)]
    enum Script {
        Latin,
        Greek,
        Cyrillic,
    }
    let script = |c: char| match c as u32 {
        0x41..=0x5A | 0x61..=0x7A | 0xC0..=0x24F | 0x1E00..=0x1EFF => Some(Script::Latin),
        0x370..=0x3FF | 0x1F00..=0x1FFF => Some(Script::Greek),
        0x400..=0x52F => Some(Script::Cyrillic),
        _ => None,
    };
    let len = name.chars().count();
    if !(3..=24).contains(&len) {
        return false;
    }
    let mut seen: Option<Script> = None;
    for c in name.chars() {
        if c.is_ascii_digit() || matches!(c, '_' | '-' | '.') {
            continue;
        }
        let Some(s) = script(c).filter(|_| c.is_alphabetic()) else { return false };
        match seen {
            Some(first) if first != s => return false,
            _ => seen = Some(s),
        }
    }
    seen.is_some()
}

/// The domain accounts are addressed under.
///
/// A player picks a username and the account is reachable as `<username>@<realm>`. It is
/// read from the environment rather than written as a constant so that moving off the
/// development realm onto a bought domain is a config change and not a rebuild.
pub fn realm() -> String {
    std::env::var("RETRORA_REALM").unwrap_or_else(|_| "retrora.local".into())
}

/// The domain the accounts are also reachable at, always.
///
/// This is not configurable, because it is not a setting: it is the second name for the same
/// account, and the point of printing it is that it works regardless of what `RETRORA_REALM`
/// is set to today. `username_from_login` discards whatever follows the `@`, so the local
/// part identifies the account and both addresses reach it - which means a player who has
/// only ever been told one of them can use either without being told anything changed.
pub const PUBLIC_REALM: &str = "retrora.org";

/// Every address an account can be signed in with, most specific first.
///
/// The two are the same account, not two accounts, and this returns them in one place so the
/// places that print a sign-in address cannot drift apart from the places that accept one.
pub fn sign_in_addresses(username: &str) -> Vec<String> {
    sign_in_addresses_under(username, &realm())
}

/// [`sign_in_addresses`] with the configured realm passed in.
///
/// Split out so the "never listed twice" rule can be tested against a realm that is not the
/// one this process happens to have. Reading the environment from the test would mean
/// `set_var` beside other tests, which is unsafe for the whole process, not just this one.
pub fn sign_in_addresses_under(username: &str, realm: &str) -> Vec<String> {
    let name = username.trim();
    let mut out = vec![format!("{name}@{realm}")];
    let public = format!("{name}@{PUBLIC_REALM}");
    if !out.contains(&public) {
        out.push(public);
    }
    out
}

/// The account that owns the server. Always an administrator, however it was created.
pub fn owner() -> String {
    std::env::var("RETRORA_OWNER").unwrap_or_else(|_| "hitboyxx23".into())
}

pub fn is_owner(username: &str) -> bool {
    username.trim().eq_ignore_ascii_case(owner().trim())
}

/// The address a player signs in with.
pub fn email_for(username: &str) -> String {
    format!("{}@{}", username.trim(), realm())
}

/// The account name inside a login, which may be bare or a full address.
///
/// Whatever follows `@` is discarded rather than checked against the current realm. A
/// player who signed up as `name@retrora.local` has to keep working after the realm moves
/// to a real domain, and the local part identifies the account in either case.
pub fn username_from_login(login: &str) -> &str {
    let login = login.trim();
    match login.split_once('@') {
        Some((local, _)) => local,
        None => login,
    }
}

pub fn valid_login_identifier(login: &str) -> bool {
    let login = login.trim();
    match login.split_once('@') {
        Some((name, realm)) => {
            valid_username(name)
                && !realm.contains('@')
                && (realm.eq_ignore_ascii_case("retrora.org") || realm.eq_ignore_ascii_case("retrora.local"))
        }
        None => valid_username(login),
    }
}

/// [`username_from_login`], lowercased, for a case-insensitive comparison.
///
/// The stored name is lowercased on creation and the lookup is already case-insensitive, so a
/// login that reached the database as `TESTER` would match an account called `tester`. Doing
/// that comparison here rather than there is what keeps the two paths agreeing.
pub fn username_key(login: &str) -> String {
    username_from_login(login).to_ascii_lowercase()
}

pub fn create_account(db: &Db, username: &str, password_hash: &str, is_admin: bool) -> Result<Account, String> {
    // The owner is an administrator however the account was made, so the flag cannot be
    // forgotten when seeding the server or left off by a signup route.
    let is_admin = is_admin || is_owner(username);
    let conn = db.lock().map_err(|_| "Database is unavailable".to_string())?;
    let now = now();
    let inserted = conn.execute(
        "INSERT INTO accounts (username, password_hash, is_admin, created_at)
         SELECT ?1, ?2, ?3, ?4 WHERE NOT EXISTS (SELECT 1 FROM retired_usernames WHERE username = ?1)",
        params![username, password_hash, is_admin as i64, now],
    )
    .map_err(|e| match e {
        rusqlite::Error::SqliteFailure(f, _) if f.code == rusqlite::ErrorCode::ConstraintViolation => {
            "That username is taken.".to_string()
        }
        other => format!("Couldn't create the account: {other}"),
    })?;
    if inserted == 0 { return Err("That username is taken.".into()); }

    let id = conn.last_insert_rowid();
    Ok(Account { id, username: username.to_string(), password_hash: password_hash.to_string(), is_admin })
}

pub fn username_taken(db: &Db, username: &str) -> Result<bool, rusqlite::Error> {
    let conn = db.lock().unwrap_or_else(|error| error.into_inner());
    conn.query_row(
        "SELECT EXISTS(SELECT 1 FROM accounts WHERE username = ?1
                       UNION ALL SELECT 1 FROM retired_usernames WHERE username = ?1)",
        [username], |row| row.get(0),
    )
}

pub fn rename_account(db: &Db, account_id: i64, username: &str) -> Result<bool, rusqlite::Error> {
    let mut conn = db.lock().unwrap_or_else(|error| error.into_inner());
    let tx = conn.transaction()?;
    let previous: String = tx.query_row("SELECT username FROM accounts WHERE id = ?1", [account_id], |row| row.get(0))?;
    if previous == username { return Ok(true); }
    let changed = tx.execute(
        "UPDATE accounts SET username = ?1 WHERE id = ?2
         AND NOT EXISTS (SELECT 1 FROM retired_usernames WHERE username = ?1 AND account_id <> ?2)
         AND NOT EXISTS (SELECT 1 FROM accounts WHERE username = ?1 AND id <> ?2)",
        params![username, account_id],
    )?;
    if changed == 0 { return Ok(false); }
    tx.execute("DELETE FROM retired_usernames WHERE username = ?1 AND account_id = ?2", params![username, account_id])?;
    if !previous.eq_ignore_ascii_case(username) {
        tx.execute("INSERT INTO retired_usernames (username, account_id) VALUES (?1, ?2)", params![previous, account_id])?;
    }
    tx.execute("DELETE FROM presence WHERE username = ?1 COLLATE NOCASE", [&previous])?;
    let restricted = {
        let mut query = tx.prepare("SELECT id, allowed FROM builds WHERE allowed <> ''")?;
        query.query_map([], |row| Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?)))?
            .collect::<Result<Vec<_>, _>>()?
    };
    for (id, allowed) in restricted {
        if !allowed.split(',').any(|name| name.eq_ignore_ascii_case(&previous)) { continue; }
        let updated = allowed.split(',').map(|name| {
            if name.eq_ignore_ascii_case(&previous) { username } else { name }
        }).collect::<Vec<_>>().join(",");
        tx.execute("UPDATE builds SET allowed = ?1 WHERE id = ?2", params![updated, id])?;
    }
    tx.commit()?;
    Ok(true)
}

pub fn account_by_name(db: &Db, username: &str) -> Result<Option<Account>, String> {
    let conn = db.lock().map_err(|_| "Database is unavailable".to_string())?;
    conn.query_row(
        "SELECT id, username, password_hash, is_admin FROM accounts WHERE username = ?1 COLLATE NOCASE",
        params![username],
        row_to_account,
    )
    .optional()
    .map_err(|e| format!("Couldn't look up the account: {e}"))
}

/// Replaces an account's password.
///
/// The name is matched the way a login matches it — case-insensitively, and accepting either
/// `name` or `name@realm` — so whatever spelling signs in also works here. The realm is
/// discarded rather than checked, for the same reason: a player who signed up under the old
/// realm has to keep working after it moves.
///
/// The old password is not required. This is the operator's own tool, run from a console
/// against the server's own database file, and its purpose is to get someone back in when
/// they have lost the password they set.
pub fn set_password(db: &Db, login: &str, password_hash: &str) -> Result<Account, String> {
    let who = username_from_login(login);
    let conn = db.lock().map_err(|_| "Database is unavailable".to_string())?;
    let changed = conn
        .execute(
            "UPDATE accounts SET password_hash = ?1 WHERE username = ?2 COLLATE NOCASE",
            params![password_hash, who],
        )
        .map_err(|e| format!("Couldn't change the password: {e}"))?;
    if changed == 0 {
        return Err(format!("There is no account called {who}."));
    }
    // Read back through the same query a login uses, so the caller gets the record a login
    // would see rather than a partly-assembled one. Done on the held connection because
    // `account_by_name` takes the lock itself.
    conn.query_row(
        "SELECT id, username, password_hash, is_admin FROM accounts WHERE username = ?1 COLLATE NOCASE",
        params![who],
        row_to_account,
    )
    .optional()
    .map_err(|e| format!("Couldn't read the account back: {e}"))?
    .ok_or_else(|| format!("There is no account called {who}."))
}

/// One account as the admin panel's account list shows it.
///
/// **A separate struct from [`Account`] on purpose.** `Account` is the record a login reads and
/// carries the password hash, which nothing that draws a list should have in hand - the panel's
/// rows are rendered into an HTML page, and a hash in a template context is one forgotten `{{ }}`
/// away from being printed. This one has no hash field to leak.
#[derive(Clone, Debug)]
pub struct AccountSummary {
    pub id: i64,
    pub username: String,
    pub is_admin: bool,
    pub created_at: i64,
    /// How many profile documents belong to this account, so an operator can tell a real player
    /// from an account that was created and never used.
    pub profiles: i64,
    /// Where the account was created (`Windows`, `macOS`, `Web Browser`, `Linux`, `iOS`, `Android`, etc.).
    pub signup_platform: String,
}

/// Every account, oldest first, for the admin panel and the CLI.
///
/// The profile count joins on `printf('%032x', a.id)`, which is what
/// `og::render_account_id` produces. **Hex, not decimal** - the two agree only for ids 0-9, and a
/// decimal join here silently reports zero profiles for every account from ten upwards, which
/// reads as lost data rather than as a wrong join.
///
/// **The table is asked about first.** `mcp_profiles` belongs to the MCP service
/// (`mcp.rs` creates it), not to `db::open`, so a database the accounts API touched but the game
/// has not yet run has no such table - and a subquery against a missing table fails the whole
/// query. That would leave the admin panel showing *no accounts at all* on a brand-new server,
/// which is the one moment somebody goes to that page. So the count degrades to zero rather than
/// taking the list down with it.
pub fn delete_account(db: &Db, account_id: i64) -> Result<bool, String> {
    let mut conn = db.lock().map_err(|_| "Database is unavailable".to_string())?;
    let tx = conn.transaction().map_err(|e| format!("Couldn't start delete transaction: {e}"))?;
    let username: Option<String> = tx
        .query_row("SELECT username FROM accounts WHERE id = ?1", [account_id], |r| r.get(0))
        .optional()
        .map_err(|e| format!("Couldn't find account: {e}"))?;
    let Some(username) = username else { return Ok(false) };
    if is_owner(&username) {
        return Err("The owner account cannot be deleted.".into());
    }
    let hex_id = format!("{account_id:032x}");
    let _ = tx.execute("DELETE FROM mcp_profiles WHERE account = ?1", [&hex_id]);
    let _ = tx.execute("DELETE FROM presence WHERE username = ?1 COLLATE NOCASE", [&username]);
    let _ = tx.execute("DELETE FROM native_admin_commands WHERE account_id = ?1", [account_id]);
    let blob = account_id.to_be_bytes();
    let _ = tx.execute("DELETE FROM mfa_factor_v1 WHERE account = ?1", [blob]);
    let _ = tx.execute("DELETE FROM mfa_enrollment_v1 WHERE account = ?1", [blob]);
    let _ = tx.execute("DELETE FROM two_factor_secrets WHERE account_id = ?1", [account_id]);
    let _ = tx.execute("DELETE FROM discord_links WHERE account_id = ?1", [account_id]);
    let changed = tx
        .execute("DELETE FROM accounts WHERE id = ?1", [account_id])
        .map_err(|e| format!("Couldn't delete the account: {e}"))?;
    tx.commit().map_err(|e| format!("Couldn't commit account deletion: {e}"))?;
    Ok(changed > 0)
}

pub fn set_signup_platform(db: &Db, account_id: i64, platform: &str) {
    let Ok(conn) = db.lock() else { return };
    let _ = conn.execute(
        "UPDATE accounts SET signup_platform = ?1 WHERE id = ?2 AND (signup_platform IS NULL OR signup_platform = '')",
        params![platform, account_id],
    );
}

pub fn normalize_platform(raw: Option<&str>) -> String {
    let s = raw.unwrap_or("").trim().to_ascii_lowercase();
    if s.is_empty() {
        return "Unknown".to_string();
    }
    if s.contains("windows") || s.contains("win64") || s.contains("win32") || s.contains("winnt") {
        "Windows".to_string()
    } else if s.contains("mac") || s.contains("darwin") || s.contains("os x") {
        "macOS".to_string()
    } else if s.contains("iphone") || s.contains("ipad") || s.contains("ios") {
        "iOS".to_string()
    } else if s.contains("android") {
        "Android".to_string()
    } else if s.contains("steamdeck") || s.contains("steam deck") {
        "Steam Deck".to_string()
    } else if s.contains("linux") || s.contains("arch") {
        "Linux".to_string()
    } else if s.contains("xbox") {
        "Xbox".to_string()
    } else if s.contains("ps4") || s.contains("ps5") || s.contains("playstation") {
        "PlayStation".to_string()
    } else if s.contains("switch") || s.contains("nintendo") {
        "Switch".to_string()
    } else if s.contains("mozilla") || s.contains("chrome") || s.contains("safari") || s.contains("firefox") || s.contains("edge") || s.contains("web") || s.contains("browser") {
        "Web Browser".to_string()
    } else if s.contains("retrora") || s.contains("reqwest") || s.contains("launcher") {
        "Retrora Launcher".to_string()
    } else {
        "Other".to_string()
    }
}

pub fn all_accounts(db: &Db) -> Result<Vec<AccountSummary>, String> {
    let conn = db.lock().map_err(|_| "Database is unavailable".to_string())?;
    let has_profiles: bool = conn
        .query_row(
            "SELECT COUNT(*) FROM sqlite_master WHERE type = 'table' AND name = 'mcp_profiles'",
            [],
            |row| row.get::<_, i64>(0),
        )
        .map(|n| n > 0)
        .unwrap_or(false);
    let has_platform: bool = conn
        .prepare("PRAGMA table_info(accounts)")
        .and_then(|mut stmt| {
            let names: Vec<String> = stmt
                .query_map([], |r| r.get::<_, String>(1))?
                .filter_map(Result::ok)
                .collect();
            Ok(names.iter().any(|n| n == "signup_platform"))
        })
        .unwrap_or(false);
    let profiles_column = if has_profiles {
        "(SELECT COUNT(*) FROM mcp_profiles p WHERE p.account = printf('%032x', a.id))"
    } else {
        "0"
    };
    let platform_column = if has_platform {
        "COALESCE(a.signup_platform, 'Unknown')"
    } else {
        "'Unknown'"
    };
    let mut stmt = conn
        .prepare(&format!(
            "SELECT a.id, a.username, a.is_admin, a.created_at, {profiles_column}, {platform_column} \
             FROM accounts a ORDER BY a.id"
        ))
        .map_err(|e| format!("Couldn't read the accounts: {e}"))?;
    let rows = stmt
        .query_map([], |row| {
            Ok(AccountSummary {
                id: row.get(0)?,
                username: row.get(1)?,
                is_admin: row.get::<_, i64>(2)? != 0,
                created_at: row.get(3)?,
                profiles: row.get(4)?,
                signup_platform: row.get(5)?,
            })
        })
        .map_err(|e| format!("Couldn't read the accounts: {e}"))?;
    rows.collect::<Result<Vec<AccountSummary>, _>>()
        .map_err(|e| format!("Couldn't read the accounts: {e}"))
}

/// Grants or takes away administrator rights.
///
/// Named the way a login is (`name` or `name@realm`, either case) rather than by row number, so an
/// operator types the same thing here as a player types into the sign-in box.
pub fn set_admin(db: &Db, login: &str, admin: bool) -> Result<Account, String> {
    let who = username_from_login(login);
    let conn = db.lock().map_err(|_| "Database is unavailable".to_string())?;
    let changed = conn
        .execute(
            "UPDATE accounts SET is_admin = ?1 WHERE username = ?2 COLLATE NOCASE",
            params![admin as i64, who],
        )
        .map_err(|e| format!("Couldn't change administrator rights: {e}"))?;
    if changed == 0 {
        return Err(format!("There is no account called {who}."));
    }
    conn.query_row(
        "SELECT id, username, password_hash, is_admin FROM accounts WHERE username = ?1 COLLATE NOCASE",
        params![who],
        row_to_account,
    )
    .optional()
    .map_err(|e| format!("Couldn't read the account back: {e}"))?
    .ok_or_else(|| format!("There is no account called {who}."))
}

pub fn account_by_id(db: &Db, id: i64) -> Result<Option<Account>, String> {
    let conn = db.lock().map_err(|_| "Database is unavailable".to_string())?;
    account_by_id_on(&conn, id)
}

/// Looks an account up on an already-held connection.
///
/// The database mutex is not reentrant, so any function that already holds the lock must
/// use this rather than the `Db`-taking wrappers.
fn account_by_id_on(conn: &Connection, id: i64) -> Result<Option<Account>, String> {
    conn.query_row(
        "SELECT id, username, password_hash, is_admin FROM accounts WHERE id = ?1",
        params![id],
        row_to_account,
    )
    .optional()
    .map_err(|e| format!("Couldn't look up the account: {e}"))
}

fn row_to_account(row: &rusqlite::Row) -> rusqlite::Result<Account> {
    Ok(Account {
        id: row.get(0)?,
        username: row.get(1)?,
        password_hash: row.get(2)?,
        is_admin: row.get::<_, i64>(3)? != 0,
    })
}

pub fn count_accounts(db: &Db) -> Result<i64, String> {
    let conn = db.lock().map_err(|_| "Database is unavailable".to_string())?;
    conn.query_row("SELECT COUNT(*) FROM accounts", [], |r| r.get(0))
        .map_err(|e| format!("Couldn't count accounts: {e}"))
}

// ---------------------------------------------------------------------------
// Refresh tokens
// ---------------------------------------------------------------------------

fn ordinary_session_allowed_on(conn: &Connection, account_id: i64) -> Result<bool, String> {
    let has_table: bool = conn.query_row(
        "SELECT EXISTS(SELECT 1 FROM sqlite_schema WHERE type='table' AND name='mfa_factor_v1')",
        [], |row| row.get(0),
    ).map_err(|_| "Account assurance unavailable".to_string())?;
    if !has_table { return Ok(true); }
    let enrolled: bool = conn.query_row(
        "SELECT EXISTS(SELECT 1 FROM mfa_factor_v1 WHERE account=?1)",
        params![account_id.to_be_bytes()], |row| row.get(0),
    ).map_err(|_| "Account assurance unavailable".to_string())?;
    Ok(!enrolled)
}

pub(crate) fn ordinary_session_allowed(db: &Db, account_id: i64) -> Result<bool, String> {
    let conn = db.lock().map_err(|_| "Account assurance unavailable".to_string())?;
    ordinary_session_allowed_on(&conn, account_id)
}

pub(crate) fn verified_session_epoch_current(db: &Db, account_id: i64, epoch: u64) -> Result<bool, String> {
    let conn = db.lock().map_err(|_| "Account assurance unavailable".to_string())?;
    conn.query_row(
        "SELECT EXISTS(SELECT 1 FROM mfa_factor_v1 WHERE account=?1 AND epoch=?2)",
        params![account_id.to_be_bytes(), epoch.to_be_bytes()], |row| row.get(0),
    ).map_err(|_| "Account assurance unavailable".to_string())
}

#[derive(Debug)]
pub(crate) enum SessionStoreError { AuthenticatorRequired, Unavailable }

pub(crate) fn store_refresh_token(db: &Db, token: &str, account_id: i64, expires_at: i64) -> Result<(), SessionStoreError> {
    let mut conn = db.lock().map_err(|_| SessionStoreError::Unavailable)?;
    let tx = conn.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)
        .map_err(|_| SessionStoreError::Unavailable)?;
    if !ordinary_session_allowed_on(&tx, account_id).map_err(|_| SessionStoreError::Unavailable)? {
        return Err(SessionStoreError::AuthenticatorRequired);
    }
    tx.execute(
        "INSERT OR REPLACE INTO refresh_tokens (token, account_id, expires_at) VALUES (?1, ?2, ?3)",
        params![token, account_id, expires_at],
    )
    .map_err(|_| SessionStoreError::Unavailable)?;
    tx.commit().map_err(|_| SessionStoreError::Unavailable)
}

pub(crate) fn store_mfa_refresh_token(
    db: &Db, token: &str, account_id: i64, expires_at: i64, epoch: u64,
) -> Result<(), SessionStoreError> {
    let mut conn = db.lock().map_err(|_| SessionStoreError::Unavailable)?;
    let tx = conn.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)
        .map_err(|_| SessionStoreError::Unavailable)?;
    if !verified_epoch_on(&tx, account_id, epoch).map_err(|_| SessionStoreError::Unavailable)? {
        return Err(SessionStoreError::AuthenticatorRequired);
    }
    tx.execute(
        "INSERT OR REPLACE INTO refresh_tokens (token, account_id, expires_at, mfa_epoch) VALUES (?1, ?2, ?3, ?4)",
        params![token, account_id, expires_at, epoch as i64],
    )
    .map_err(|_| SessionStoreError::Unavailable)?;
    tx.commit().map_err(|_| SessionStoreError::Unavailable)
}

fn verified_epoch_on(conn: &Connection, account_id: i64, epoch: u64) -> Result<bool, String> {
    conn.query_row(
        "SELECT EXISTS(SELECT 1 FROM mfa_factor_v1 WHERE account=?1 AND epoch=?2)",
        params![account_id.to_be_bytes(), epoch.to_be_bytes()],
        |row| row.get(0),
    )
    .map_err(|_| "Account assurance unavailable".to_string())
}

/// Looks a token up and drops it if it has expired, so it is single-use on refresh.
pub fn take_refresh_token(db: &Db, token: &str) -> Result<Option<Account>, String> {
    let conn = db.lock().map_err(|_| "Database is unavailable".to_string())?;
    let row: Option<(i64, i64)> = conn
        .query_row(
            "SELECT account_id, expires_at FROM refresh_tokens WHERE token = ?1",
            params![token],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .optional()
        .map_err(|e| format!("Couldn't read the session: {e}"))?;

    let Some((account_id, expires_at)) = row else { return Ok(None) };
    if expires_at < now() {
        let _ = conn.execute("DELETE FROM refresh_tokens WHERE token = ?1", params![token]);
        return Ok(None);
    }
    let _ = conn.execute("DELETE FROM refresh_tokens WHERE token = ?1", params![token]);
    account_by_id_on(&conn, account_id)
}

pub(crate) fn take_refresh_session(db: &Db, token: &str) -> Result<Option<(Account, Option<u64>)>, String> {
    let conn = db.lock().map_err(|_| "Database is unavailable".to_string())?;
    let row: Option<(i64, i64, Option<i64>)> = conn
        .query_row(
            "SELECT account_id, expires_at, mfa_epoch FROM refresh_tokens WHERE token = ?1",
            params![token],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )
        .optional()
        .map_err(|e| format!("Couldn't read the session: {e}"))?;
    let Some((account_id, expires_at, epoch)) = row else { return Ok(None) };
    if expires_at < now() {
        let _ = conn.execute("DELETE FROM refresh_tokens WHERE token = ?1", params![token]);
        return Ok(None);
    }
    let _ = conn.execute("DELETE FROM refresh_tokens WHERE token = ?1", params![token]);
    let account = account_by_id_on(&conn, account_id)?;
    Ok(account.map(|account| (account, epoch.and_then(|value| u64::try_from(value).ok()))))
}

pub fn drop_expired_tokens(db: &Db) -> Result<(), String> {
    let conn = db.lock().map_err(|_| "Database is unavailable".to_string())?;
    conn.execute("DELETE FROM refresh_tokens WHERE expires_at < ?1", params![now()])
        .map(|_| ())
        .map_err(|e| format!("Couldn't clear old sessions: {e}"))
}

// ---------------------------------------------------------------------------
// Builds
// ---------------------------------------------------------------------------

pub fn upsert_build(db: &Db, build: &Build) -> Result<(), String> {
    let conn = db.lock().map_err(|_| "Database is unavailable".to_string())?;
    conn.execute(
        "INSERT INTO builds (id, name, game, season, description, allowed, uploaded_at)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)
         ON CONFLICT(id) DO UPDATE SET
            name = excluded.name, game = excluded.game, season = excluded.season,
            description = excluded.description, allowed = excluded.allowed",
        params![
            build.id,
            build.name,
            build.game,
            build.season,
            build.description,
            build.allowed.join(","),
            build.uploaded_at,
        ],
    )
    .map(|_| ())
    .map_err(|e| format!("Couldn't save the build: {e}"))
}

pub fn list_builds(db: &Db) -> Result<Vec<Build>, String> {
    let conn = db.lock().map_err(|_| "Database is unavailable".to_string())?;
    let mut stmt = conn
        .prepare("SELECT id, name, game, season, description, allowed, uploaded_at FROM builds ORDER BY uploaded_at DESC, rowid ASC")
        .map_err(|e| format!("Couldn't list builds: {e}"))?;
    let rows = stmt
        .query_map([], |row| {
            let allowed: String = row.get(5)?;
            Ok(Build {
                id: row.get(0)?,
                name: row.get(1)?,
                game: row.get(2)?,
                season: row.get(3)?,
                description: row.get(4)?,
                allowed: allowed
                    .split(',')
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(str::to_string)
                    .collect(),
                uploaded_at: row.get(6)?,
            })
        })
        .map_err(|e| format!("Couldn't list builds: {e}"))?;

    let mut out = Vec::new();
    for r in rows {
        out.push(r.map_err(|e| format!("Couldn't list builds: {e}"))?);
    }
    Ok(out)
}

pub fn build_by_id(db: &Db, id: &str) -> Result<Option<Build>, String> {
    Ok(list_builds(db)?.into_iter().find(|b| b.id == id))
}

// ---------------------------------------------------------------------------
// Per-game names
// ---------------------------------------------------------------------------

/// The games a player can hold a separate name in.
pub const GAMES: &[&str] = &["fortnite", "roblox"];

pub fn valid_game(game: &str) -> bool {
    GAMES.contains(&game.trim().to_ascii_lowercase().as_str())
}

/// Sets a player's name in one game, leaving their name in every other game alone.
///
/// Doubles as the rename: the row is keyed by account and game, so writing again replaces
/// the old name and frees it for someone else in that game.
pub fn set_game_name(db: &Db, account_id: i64, game: &str, username: &str) -> Result<(), String> {
    let game = game.trim().to_ascii_lowercase();
    if !valid_game(&game) {
        return Err(format!("Unknown game: {game}. Pick one of {}.", GAMES.join(", ")));
    }
    let username = username.trim();
    if !valid_display_name(username) {
        return Err("Names are 3-24 characters: letters (Latin with accents, Greek or Cyrillic, not mixed), digits, dash, dot or underscore.".into());
    }

    let conn = db.lock().map_err(|_| "Database is unavailable".to_string())?;
    conn.execute(
        "INSERT INTO game_names (account_id, game, username, updated_at) VALUES (?1, ?2, ?3, ?4)
         ON CONFLICT(account_id, game) DO UPDATE SET
             username = excluded.username, updated_at = excluded.updated_at",
        params![account_id, game, username, now()],
    )
    .map_err(|e| match e {
        rusqlite::Error::SqliteFailure(f, _) if f.code == rusqlite::ErrorCode::ConstraintViolation => {
            format!("The name {username} is already taken in {game}.")
        }
        other => format!("Couldn't set the name: {other}"),
    })?;
    Ok(())
}

/// A player's name in one game, if they have picked one.
pub fn game_name(db: &Db, account_id: i64, game: &str) -> Result<Option<String>, String> {
    let conn = db.lock().map_err(|_| "Database is unavailable".to_string())?;
    conn.query_row(
        "SELECT username FROM game_names WHERE account_id = ?1 AND game = ?2",
        params![account_id, game.trim().to_ascii_lowercase()],
        |row| row.get(0),
    )
    .map(Some)
    .or_else(|e| match e {
        rusqlite::Error::QueryReturnedNoRows => Ok(None),
        other => Err(format!("Couldn't read the name: {other}")),
    })
}

/// Whether a name is free to take in one game.
pub fn game_name_available(db: &Db, game: &str, username: &str) -> Result<bool, String> {
    Ok(account_by_game_name(db, game, username)?.is_none())
}

/// The account holding a name in one game. The same name in another game is a different
/// player, so the game is part of the lookup and not a filter applied afterwards.
pub fn account_by_game_name(db: &Db, game: &str, username: &str) -> Result<Option<Account>, String> {
    let conn = db.lock().map_err(|_| "Database is unavailable".to_string())?;
    conn.query_row(
        "SELECT a.id, a.username, a.password_hash, a.is_admin
           FROM accounts a
           JOIN game_names g ON g.account_id = a.id
          WHERE g.game = ?1 AND g.username = ?2 COLLATE NOCASE",
        params![game.trim().to_ascii_lowercase(), username.trim()],
        row_to_account,
    )
    .map(Some)
    .or_else(|e| match e {
        rusqlite::Error::QueryReturnedNoRows => Ok(None),
        other => Err(format!("Couldn't look up the name: {other}")),
    })
}

/// Every name an account holds, as `(game, username)`.
pub fn game_names(db: &Db, account_id: i64) -> Result<Vec<(String, String)>, String> {
    let conn = db.lock().map_err(|_| "Database is unavailable".to_string())?;
    let mut stmt = conn
        .prepare("SELECT game, username FROM game_names WHERE account_id = ?1 ORDER BY game")
        .map_err(|e| format!("Couldn't list names: {e}"))?;
    let rows = stmt
        .query_map(params![account_id], |row| Ok((row.get(0)?, row.get(1)?)))
        .map_err(|e| format!("Couldn't list names: {e}"))?;

    let mut out = Vec::new();
    for r in rows {
        out.push(r.map_err(|e| format!("Couldn't list names: {e}"))?);
    }
    Ok(out)
}

// ---------------------------------------------------------------------------
// Presence
// ---------------------------------------------------------------------------

pub fn touch_presence(db: &Db, username: &str, status: &str) -> Result<(), String> {
    let conn = db.lock().map_err(|_| "Database is unavailable".to_string())?;
    conn.execute(
        "INSERT INTO presence (username, status, last_seen) VALUES (?1, ?2, ?3)
         ON CONFLICT(username) DO UPDATE SET status = excluded.status, last_seen = excluded.last_seen",
        params![username, status, now()],
    )
    .map(|_| ())
    .map_err(|e| format!("Couldn't update presence: {e}"))
}

pub fn note_presence_build(db: &Db, username: &str, build_version: &str) -> Result<(), String> {
    let build_version = build_version.trim();
    if username.trim().is_empty()
        || build_version.is_empty()
        || build_version.len() > 16
        || !build_version.chars().all(|c| c.is_ascii_digit() || c == '.')
    {
        return Ok(());
    }
    let conn = db.lock().map_err(|_| "Database is unavailable".to_string())?;
    conn.execute(
        "INSERT INTO presence (username, status, last_seen, build_version) VALUES (?1, 'in menus', ?2, ?3)
         ON CONFLICT(username) DO UPDATE SET build_version = excluded.build_version, last_seen = excluded.last_seen",
        params![username, now(), build_version],
    )
    .map(|_| ())
    .map_err(|e| format!("Couldn't update presence: {e}"))
}

pub fn mark_presence_offline(db: &Db, username: &str) -> Result<(), String> {
    if username.trim().is_empty() {
        return Ok(());
    }
    let conn = db.lock().map_err(|_| "Database is unavailable".to_string())?;
    conn.execute(
        "UPDATE presence SET last_seen = 0, build_version = '' WHERE username = ?1 COLLATE NOCASE",
        [username],
    )
        .map(|_| ())
        .map_err(|e| format!("Couldn't update presence: {e}"))
}

fn presence_row(row: &rusqlite::Row) -> rusqlite::Result<Player> {
    Ok(Player {
        username: row.get(0)?,
        status: row.get(1)?,
        last_seen: row.get(2)?,
        build_version: row.get(3)?,
    })
}

pub fn presence_for(db: &Db, username: &str) -> Result<Option<Player>, String> {
    let conn = db.lock().map_err(|_| "Database is unavailable".to_string())?;
    conn.query_row(
        "SELECT username, status, last_seen, COALESCE(build_version, '') FROM presence
         WHERE username = ?1 COLLATE NOCASE
            OR username IN (
                SELECT a.username FROM accounts a
                LEFT JOIN game_names n ON n.account_id = a.id
                WHERE a.username = ?1 COLLATE NOCASE OR n.username = ?1 COLLATE NOCASE
            )
         ORDER BY last_seen DESC LIMIT 1",
        [username],
        presence_row,
    )
    .optional()
    .map_err(|e| format!("Couldn't read presence: {e}"))
}

pub fn presence_for_account(db: &Db, account_id: i64) -> Result<Option<Player>, String> {
    let conn = db.lock().map_err(|_| "Database is unavailable".to_string())?;
    conn.query_row(
        "SELECT p.username, p.status, p.last_seen, COALESCE(p.build_version, '')
         FROM presence p
         WHERE p.username = (SELECT username FROM accounts WHERE id = ?1) COLLATE NOCASE
            OR p.username IN (SELECT username FROM game_names WHERE account_id = ?1)
         ORDER BY p.last_seen DESC LIMIT 1",
        [account_id],
        presence_row,
    )
    .optional()
    .map_err(|e| format!("Couldn't read presence: {e}"))
}

pub fn current_build_version(player: &Player) -> &str {
    if player.last_seen > 0 && now().saturating_sub(player.last_seen) <= 60 {
        player.build_version.as_str()
    } else {
        ""
    }
}

/// Players seen within `window` seconds, newest first.
pub fn online_players(db: &Db, window: i64) -> Result<Vec<Player>, String> {
    let conn = db.lock().map_err(|_| "Database is unavailable".to_string())?;
    let mut stmt = conn
        .prepare("SELECT username, status, last_seen, COALESCE(build_version, '') FROM presence WHERE last_seen >= ?1 ORDER BY last_seen DESC")
        .map_err(|e| format!("Couldn't list players: {e}"))?;
    let rows = stmt
        .query_map(params![now() - window], presence_row)
        .map_err(|e| format!("Couldn't list players: {e}"))?;

    let mut out = Vec::new();
    for r in rows {
        out.push(r.map_err(|e| format!("Couldn't list players: {e}"))?);
    }
    Ok(out)
}

/// Removes rows nobody has refreshed in a long time, so the table cannot grow forever.
pub fn prune_presence(db: &Db, older_than: i64) -> Result<(), String> {
    let conn = db.lock().map_err(|_| "Database is unavailable".to_string())?;
    conn.execute("DELETE FROM presence WHERE last_seen < ?1", params![now() - older_than])
        .map(|_| ())
        .map_err(|e| format!("Couldn't prune presence: {e}"))
}

pub fn now() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

// ---------------------------------------------------------------------------
// Codes
// ---------------------------------------------------------------------------

/// A code players can redeem.
#[derive(Clone, Debug)]
pub struct Code {
    /// The code as typed. Stored and compared case-insensitively, because codes are shown in
    /// the game's own capitals and a player will not match them.
    pub code: String,
    /// The game it applies to, or empty when it applies to every game.
    pub game: String,
    /// What redeeming it grants, as a JSON object.
    pub grants: serde_json::Value,
    /// How many players may redeem it; 0 is unlimited.
    pub max_uses: i64,
}

/// Creates or replaces a code.
///
/// `grants` is a JSON object of what a redemption applies. It is stored as given and never
/// interpreted here — the redemption handler decides what a given key means — so a code can
/// carry anything the profile endpoint is willing to apply.
pub fn put_code(db: &Db, code: &str, game: &str, grants: &str, max_uses: i64) -> Result<Code, String> {
    let code = code.trim();
    if !valid_code(code) {
        return Err("Codes are 3-40 characters: letters, digits, dash or underscore.".into());
    }
    let game = game.trim().to_ascii_lowercase();
    if !game.is_empty() && !valid_game(&game) {
        return Err(format!("Unknown game: {game}. Pick one of {}.", GAMES.join(", ")));
    }
    if max_uses < 0 {
        return Err("A use limit cannot be negative; 0 means unlimited.".into());
    }
    // Reject a grant that is not an object, so a typo is caught here rather than at
    // redemption, when the player is the one waiting.
    let parsed: serde_json::Value = serde_json::from_str(grants)
        .map_err(|_| "The grants have to be a JSON object, for example {\"currency\":\"mats\"}".to_string())?;
    if !parsed.is_object() {
        return Err("The grants have to be a JSON object.".into());
    }

    let conn = db.lock().map_err(|_| "Database is unavailable".to_string())?;
    conn.execute(
        "INSERT INTO codes (code, game, grants, max_uses, created_at) VALUES (?1, ?2, ?3, ?4, ?5)
         ON CONFLICT(code) DO UPDATE SET
           game = excluded.game, grants = excluded.grants, max_uses = excluded.max_uses",
        params![code, game, grants, max_uses, now()],
    )
    .map_err(|e| format!("Couldn't save the code: {e}"))?;

    Ok(Code {
        code: code.to_string(),
        game,
        grants: parsed,
        max_uses,
    })
}

/// A code by name, if it exists.
///
/// Case-insensitively, because codes are displayed in capitals and typed by hand.
pub fn code_by_name(db: &Db, code: &str) -> Result<Option<Code>, String> {
    let conn = db.lock().map_err(|_| "Database is unavailable".to_string())?;
    conn.query_row(
        "SELECT code, game, grants, max_uses FROM codes WHERE code = ?1 COLLATE NOCASE",
        params![code.trim()],
        row_to_code,
    )
    .optional()
    .map_err(|e| format!("Couldn't look up the code: {e}"))
}

/// Every code, for listing.
pub fn all_codes(db: &Db) -> Result<Vec<Code>, String> {
    let conn = db.lock().map_err(|_| "Database is unavailable".to_string())?;
    let mut stmt = conn
        .prepare("SELECT code, game, grants, max_uses FROM codes ORDER BY code")
        .map_err(|e| format!("Couldn't read the codes: {e}"))?;
    let rows = stmt
        .query_map([], row_to_code)
        .map_err(|e| format!("Couldn't read the codes: {e}"))?;
    rows.collect::<Result<Vec<_>, _>>()
        .map_err(|e| format!("Couldn't read the codes: {e}"))
}

/// How many players have redeemed a code.
pub fn code_uses(db: &Db, code: &str) -> Result<i64, String> {
    let conn = db.lock().map_err(|_| "Database is unavailable".to_string())?;
    conn.query_row(
        "SELECT COUNT(*) FROM code_redemptions WHERE code = ?1 COLLATE NOCASE",
        params![code.trim()],
        |r| r.get(0),
    )
    .map_err(|e| format!("Couldn't count the redemptions: {e}"))
}

/// Removes a code, and with it every redemption of it.
pub fn delete_code(db: &Db, code: &str) -> Result<bool, String> {
    let conn = db.lock().map_err(|_| "Database is unavailable".to_string())?;
    // `code_redemptions` cascades, so one delete takes both.
    let gone = conn
        .execute("DELETE FROM codes WHERE code = ?1 COLLATE NOCASE", params![code.trim()])
        .map_err(|e| format!("Couldn't delete the code: {e}"))?;
    Ok(gone > 0)
}

/// Whether an account may still redeem a code.
///
/// Separated from the redemption itself so the check can be asked without spending the
/// redemption, and so a caller can say *why* a code is refused.
pub fn code_redeemable(db: &Db, code: &Code, account_id: i64) -> Result<Option<&'static str>, String> {
    let conn = db.lock().map_err(|_| "Database is unavailable".to_string())?;
    let already: i64 = conn
        .query_row(
            "SELECT COUNT(*) FROM code_redemptions WHERE code = ?1 COLLATE NOCASE AND account_id = ?2",
            params![code.code, account_id],
            |r| r.get(0),
        )
        .map_err(|e| format!("Couldn't check the redemption: {e}"))?;
    if already > 0 {
        return Ok(Some("already_redeemed"));
    }
    if code.max_uses > 0 {
        let total: i64 = conn
            .query_row(
                "SELECT COUNT(*) FROM code_redemptions WHERE code = ?1 COLLATE NOCASE",
                params![code.code],
                |r| r.get(0),
            )
            .map_err(|e| format!("Couldn't count the redemptions: {e}"))?;
        if total >= code.max_uses {
            return Ok(Some("exhausted"));
        }
    }
    Ok(None)
}

/// Records a redemption, or refuses it.
///
/// Returns whether the redemption happened. The insert is the decision for "has this player
/// already used it": `code_redemptions` is keyed on the code and the account, so a second
/// request from the same player is dropped by the key rather than by a check that could be
/// raced.
///
/// The use limit is enforced in the same transaction as the insert, and deliberately after
/// it. Counting first and then inserting would let two players take the last two places at
/// once; inserting first and counting in the same transaction means a code with one place
/// left hands it to exactly one of them. A limit that is reached rolls the insert back, so
/// the count and the rows cannot drift apart.
pub fn record_redemption(db: &Db, code: &str, account_id: i64) -> Result<bool, String> {
    let conn = db.lock().map_err(|_| "Database is unavailable".to_string())?;
    let tx = conn
        .unchecked_transaction()
        .map_err(|e| format!("Couldn't begin the redemption: {e}"))?;

    let inserted = match tx.execute(
        "INSERT OR IGNORE INTO code_redemptions (code, account_id, redeemed_at) VALUES (?1, ?2, ?3)",
        params![code.trim(), account_id, now()],
    ) {
        Ok(n) => n,
        Err(e) => {
            let _ = tx.rollback();
            return Err(format!("Couldn't record the redemption: {e}"));
        }
    };

    if inserted == 0 {
        // Already used by this account. Nothing to do, and nothing to roll back.
        let _ = tx.commit();
        return Ok(false);
    }

    // The limit lives on the code, so it is read here rather than taken as an argument that
    // the caller could get wrong.
    let max_uses: i64 = tx
        .query_row(
            "SELECT max_uses FROM codes WHERE code = ?1 COLLATE NOCASE",
            params![code.trim()],
            |r| r.get(0),
        )
        .unwrap_or(0);
    if max_uses > 0 {
        let used: i64 = match tx.query_row(
            "SELECT COUNT(*) FROM code_redemptions WHERE code = ?1 COLLATE NOCASE",
            params![code.trim()],
            |r| r.get(0),
        ) {
            Ok(n) => n,
            Err(e) => {
                let _ = tx.rollback();
                return Err(format!("Couldn't count the redemptions: {e}"));
            }
        };
        if used > max_uses {
            // Over the limit: undo the insert so the count and the rows still agree.
            let _ = tx.execute(
                "DELETE FROM code_redemptions WHERE code = ?1 COLLATE NOCASE AND account_id = ?2",
                params![code.trim(), account_id],
            );
            let _ = tx.commit();
            return Ok(false);
        }
    }

    tx.commit()
        .map_err(|e| format!("Couldn't finish the redemption: {e}"))?;
    Ok(true)
}

/// Whether a string is shaped like a code.
///
/// The same rules as a username, only longer: codes are shown to players and typed by hand,
/// so spaces and punctuation would be a nuisance and a source of silent typos.
pub fn valid_code(code: &str) -> bool {
    let len = code.chars().count();
    (3..=40).contains(&len) && code.chars().all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-')
}

fn row_to_code(row: &rusqlite::Row<'_>) -> rusqlite::Result<Code> {
    let code: String = row.get(0)?;
    let game: String = row.get(1)?;
    let grants: String = row.get(2)?;
    let max_uses: i64 = row.get(3)?;
    // A grants column that is not valid JSON should not make the whole list unreadable, so it
    // reads as an empty object and the code is visible to be fixed.
    let grants = serde_json::from_str(&grants).unwrap_or_else(|_| serde_json::json!({}));
    Ok(Code { code, game, grants, max_uses })
}

/// Seeds synced MCP profiles (`common_core`, `athena`, `@modern`) from `api.retrora.org` into the
/// local offline SQLite database so offline play preserves the player's V-Bucks, skins, gliders,
/// pickaxes, and emotes.
pub fn seed_offline_mcp_profile_at(
    db_path: &Path,
    username: &str,
    account_id: &str,
    profile_id: &str,
    body: &str,
    modern: bool,
) -> Result<(), String> {
    let conn = open(db_path)?;
    conn.execute_batch(
        "CREATE TABLE IF NOT EXISTS mcp_profiles (
            account    TEXT NOT NULL,
            profile_id TEXT NOT NULL,
            body       TEXT NOT NULL,
            PRIMARY KEY (account, profile_id)
        );",
    )
    .map_err(|e| format!("Could not prepare mcp_profiles: {e}"))?;
    let mut keys = Vec::new();
    if !account_id.is_empty() {
        keys.push(account_id.to_string());
    }
    if !username.is_empty() {
        if let Ok(id) = conn.query_row(
            "SELECT id FROM accounts WHERE lower(username) = lower(?1)",
            [username],
            |row| row.get::<_, i64>(0),
        ) {
            let local_key = format!("{id:032x}");
            if !keys.contains(&local_key) {
                keys.push(local_key);
            }
        }
    }
    for base in keys {
        let key = if modern { format!("{base}@modern") } else { base };
        conn.execute(
            "INSERT INTO mcp_profiles (account, profile_id, body) VALUES (?1, ?2, ?3)
             ON CONFLICT(account, profile_id) DO UPDATE SET body = excluded.body",
            rusqlite::params![key, profile_id, body],
        )
        .map_err(|e| format!("Could not save offline profile: {e}"))?;
    }
    Ok(())
}

/// Reads an offline MCP profile JSON body from `db_path` (used to sync safe loadout preferences back online).
pub fn read_offline_mcp_profile_at(
    db_path: &Path,
    username: &str,
    account_id: &str,
    profile_id: &str,
    modern: bool,
) -> Option<String> {
    let conn = open(db_path).ok()?;
    let mut keys = Vec::new();
    if !account_id.is_empty() {
        keys.push(account_id.to_string());
    }
    if !username.is_empty() {
        if let Ok(id) = conn.query_row(
            "SELECT id FROM accounts WHERE lower(username) = lower(?1)",
            [username],
            |row| row.get::<_, i64>(0),
        ) {
            let local_key = format!("{id:032x}");
            if !keys.contains(&local_key) {
                keys.push(local_key);
            }
        }
    }
    for base in keys {
        let key = if modern { format!("{base}@modern") } else { base };
        if let Ok(raw) = conn.query_row(
            "SELECT body FROM mcp_profiles WHERE account = ?1 AND profile_id = ?2",
            rusqlite::params![key, profile_id],
            |row| row.get::<_, String>(0),
        ) {
            return Some(raw);
        }
    }
    None
}
#[cfg(test)]
mod display_name_tests {
    use super::valid_display_name;

    #[test]
    fn display_names_take_accents_greek_and_cyrillic_but_not_mixed_scripts() {
        for good in ["HitBoyXx23", "José_Ñandú", "Müller.ß", "Βασίλης", "Дмитрий-7", "élan"] {
            assert!(valid_display_name(good), "{good}");
        }
        // Cyrillic Н with Latin letters (a lookalike of HitBoy), scripts the game cannot draw, symbols, too short, digits only.
        for bad in ["НitBoyXx23", "名前です", "ab", "x\u{200b}yz", "a b c", "123", "name!", "😀😀😀"] {
            assert!(!valid_display_name(bad), "{bad}");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Every address printed at account creation is one the server accepts.
    ///
    /// `create-account` tells a new user they can sign in as either `name@retrora.local` or
    /// `name@retrora.org`. That is a promise, and this is the test that keeps it: the printed
    /// addresses are checked against what the login actually accepts, so the two cannot drift
    /// apart.
    ///
    /// It caught a real one. The OG token endpoint went through `username_from_login` and
    /// always had; the REST login called `account_by_name` with the whole string and rejected
    /// every full address. So the same credentials worked in-game and were refused by the API,
    /// while the message said both worked.
    #[test]
    fn every_address_account_creation_prints_is_one_the_login_accepts() {
        let username = "tester";
        let printed = sign_in_addresses(username);
        assert!(printed.len() >= 2, "account creation prints only one address: {printed:?}");
        for address in &printed {
            let local = username_from_login(address);
            assert_eq!(local, username, "{address} does not identify {username} once the realm is stripped");
            // And it is a real address, not a bare name: the point is that the domain is optional.
            assert!(address.contains('@'), "{address} is not an address at all");
            assert!(
                address.ends_with("@retrora.local") || address.ends_with("@retrora.org"),
                "{address} is neither of the two domains a user is told about"
            );
        }
        // Two different strings for one account, never two accounts.
        assert_ne!(printed[0], printed[1]);
    }

    /// The realm is stripped from a login, so the domain is decoration on the account name.
    ///
    /// The local part is what identifies the account. That is what makes both spellings work
    /// and what stops a domain move from locking anyone out.
    #[test]
    fn the_domain_on_a_login_is_optional_and_ignored() {
        for spelling in [
            "tester",
            "tester@retrora.local",
            "tester@retrora.org",
            " tester@retrora.org ",
            // Any other domain resolves to the same account rather than to a different one,
            // which is what lets the realm move without a migration.
            "tester@anything.example",
        ] {
            assert_eq!(username_from_login(spelling), "tester", "{spelling} did not resolve to the account");
            // And the comparison key is lowercased, because the stored name is and the lookup
            // is `COLLATE NOCASE`: a user who typed the name in capitals has typed the same
            // name, and the key is what the two sides agree on.
            assert_eq!(username_key(spelling), "tester", "{spelling} did not reduce to the account key");
        }
        // Case is handled by the key rather than by the stripper, so the stripper keeps the
        // spelling the user typed and only the comparison lowercases it.
        assert_eq!(username_from_login("TESTER@RETRORA.ORG"), "TESTER");
        assert_eq!(username_key("TESTER@RETRORA.ORG"), "tester");
    }

    /// The public realm is fixed, whatever the configured one is.
    ///
    /// Not a setting: it is the second name for the same account, and it is printed to people
    /// who have no way to know whether it is currently configured. So it cannot move.
    #[test]
    fn the_public_realm_is_always_retrora_org() {
        assert_eq!(PUBLIC_REALM, "retrora.org");
        // Whatever the configured realm is, the second address is always this one.
        for configured in ["retrora.local", "something-else.test", ""] {
            let addresses = sign_in_addresses_under("tester", configured);
            assert!(
                addresses.contains(&"tester@retrora.org".to_string()),
                "the public address moved with a realm of {configured:?}: {addresses:?}"
            );
        }
    }

    /// An address is never listed twice.
    ///
    /// Printing the same address twice reads as two accounts, which is the opposite of what the
    /// message says about them.
    #[test]
    fn an_address_is_never_listed_twice() {
        // A realm that is already the public one must not produce the same line twice.
        assert_eq!(
            sign_in_addresses_under("tester", "retrora.org"),
            vec!["tester@retrora.org".to_string()]
        );
        assert_eq!(
            sign_in_addresses_under("tester", "retrora.local"),
            vec!["tester@retrora.local".to_string(), "tester@retrora.org".to_string()]
        );
    }

    /// The account creation message tells the user both addresses, and says they are one account.
    ///
    /// Asserted on the source rather than by running the command: this is a message, and what
    /// is worth pinning is that it keeps saying the part that matters - either address works,
    /// and neither is a separate login.
    #[test]
    fn account_creation_says_both_addresses_are_the_same_account() {
        let source = include_str!("../src/main.rs");
        let start = source.find("Sign in with EITHER").expect("create-account does not print the addresses");
        // The helper call sits just above the message, so the window has to reach backwards.
        let from = start.saturating_sub(400);
        let block = &source[from..(start + 700).min(source.len())];
        assert!(block.contains("Both are the same account"), "the message does not say the two are one account");
        assert!(
            block.contains("sign_in_addresses"),
            "the message formats an address by hand instead of the shared helper, so the two can drift"
        );
        // And the message lists the addresses rather than naming one of them, which is the
        // whole point: the user is told both rather than being left to infer the second.
        assert!(block.contains("for address in &addresses"), "the addresses are not listed from the helper");
    }
}
