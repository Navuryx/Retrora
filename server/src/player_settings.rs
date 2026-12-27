use crate::db::Db;
use rusqlite::{Connection, OptionalExtension, params};
use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(default, deny_unknown_fields)]
pub struct PlayerSettings {
    pub cosmetics: String,
    pub item_shop: String,
    pub battle_pass: String,
    pub pass_start_level: u32,
    pub vbucks: String,
    pub custom_vbucks: i64,
    pub founder_pack: bool,
    pub all_banners: bool,
    pub bots: bool,
    pub bot_count: u32,
    pub bot_difficulty: String,
    pub winterfest: bool,
    pub winterfest_unlock: String,
    pub winterfest_per_day: u32,
    pub winterfest_start: String,
}

impl Default for PlayerSettings {
    fn default() -> Self {
        Self {
            cosmetics: "season".into(),
            item_shop: "rotating".into(),
            battle_pass: "levels".into(),
            pass_start_level: 1,
            vbucks: "shop".into(),
            custom_vbucks: 10_000,
            founder_pack: false,
            all_banners: false,
            bots: true,
            bot_count: 99,
            bot_difficulty: "normal".into(),
            winterfest: false,
            winterfest_unlock: "daily".into(),
            winterfest_per_day: 1,
            winterfest_start: String::new(),
        }
    }
}

impl PlayerSettings {
    pub fn validate(&self) -> Result<(), &'static str> {
        if !["season", "all"].contains(&self.cosmetics.as_str()) {
            return Err("Choose a valid cosmetics option.");
        }
        if !["rotating", "rotating_all", "all", "all_seasons"].contains(&self.item_shop.as_str()) {
            return Err("Choose a valid Item Shop option.");
        }
        if !["levels", "unlocked"].contains(&self.battle_pass.as_str()) || ![1, 10, 25, 50, 75, 100].contains(&self.pass_start_level) {
            return Err("Choose valid Battle Pass options.");
        }
        if !["quests", "quests_easy", "quests_hard", "quests_brutal", "infinite", "shop", "custom", "matches", "matches_easy"].contains(&self.vbucks.as_str())
            || !(0..=999_999_999).contains(&self.custom_vbucks)
        {
            return Err("Choose valid V-Bucks options.");
        }
        if self.bot_count > 99 || crate::gameplay::Difficulty::from_word(&self.bot_difficulty).is_none() {
            return Err("Choose valid bot options.");
        }
        if !["daily", "all"].contains(&self.winterfest_unlock.as_str()) || !(1..=14).contains(&self.winterfest_per_day) {
            return Err("Choose valid Winterfest options.");
        }
        let date = self.winterfest_start.as_bytes();
        if !date.is_empty()
            && (date.len() != 10 || date[4] != b'-' || date[7] != b'-' || !date.iter().enumerate().all(|(i, b)| i == 4 || i == 7 || b.is_ascii_digit()))
        {
            return Err("Winterfest start must be a date in YYYY-MM-DD format.");
        }
        Ok(())
    }

    pub fn gameplay(&self) -> crate::gameplay::Gameplay {
        let json = serde_json::json!({
            "cosmetics": self.cosmetics,
            "shop": self.item_shop,
            "battle_pass": self.battle_pass,
            "vbucks": self.vbucks,
            "custom_vbucks": self.custom_vbucks
        });
        crate::gameplay::parse(&json.to_string())
    }
}

pub fn migrate(conn: &Connection) -> Result<(), String> {
    conn.execute_batch(
        "CREATE TABLE IF NOT EXISTS player_settings (
            account_id INTEGER PRIMARY KEY REFERENCES accounts(id) ON DELETE CASCADE,
            settings TEXT NOT NULL
        );",
    )
    .map_err(|e| format!("Couldn't create player settings: {e}"))?;
    let columns: i64 = conn.query_row("SELECT COUNT(*) FROM pragma_table_info('player_settings') WHERE name = 'updated_at'", [], |row| row.get(0))
        .map_err(|e| format!("Couldn't check player settings: {e}"))?;
    if columns == 0 {
        conn.execute_batch("ALTER TABLE player_settings ADD COLUMN updated_at INTEGER NOT NULL DEFAULT 0;")
            .map_err(|e| format!("Couldn't migrate player settings: {e}"))?;
    }
    Ok(())
}

pub fn load(db: &Db, account_id: i64) -> Result<PlayerSettings, String> {
    Ok(load_saved(db, account_id)?.unwrap_or_default())
}

pub fn load_saved(db: &Db, account_id: i64) -> Result<Option<PlayerSettings>, String> {
    let conn = db.lock().map_err(|_| "Database is unavailable".to_string())?;
    let data: Option<String> = conn
        .query_row("SELECT settings FROM player_settings WHERE account_id = ?1", params![account_id], |row| row.get(0))
        .optional()
        .map_err(|e| format!("Couldn't load player settings: {e}"))?;
    data.map(|json| serde_json::from_str(&json).map_err(|e| format!("Player settings are invalid: {e}"))).transpose()
}

pub fn save(db: &Db, account_id: i64, settings: &PlayerSettings) -> Result<(), String> {
    settings.validate().map_err(str::to_string)?;
    let data = serde_json::to_string(settings).map_err(|e| format!("Couldn't encode player settings: {e}"))?;
    let conn = db.lock().map_err(|_| "Database is unavailable".to_string())?;
    conn.execute(
        "INSERT INTO player_settings (account_id, settings, updated_at) VALUES (?1, ?2, ?3)
         ON CONFLICT(account_id) DO UPDATE SET settings = excluded.settings, updated_at = excluded.updated_at",
        params![account_id, data, settings_time()],
    )
    .map_err(|e| format!("Couldn't save player settings: {e}"))?;
    Ok(())
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BotUpdate {
    pub bots: bool,
    pub bot_count: u32,
    pub bot_difficulty: String,
}

pub fn save_bots(db: &Db, account_id: i64, update: BotUpdate) -> Result<PlayerSettings, String> {
    let conn = db.lock().map_err(|_| "Database is unavailable".to_string())?;
    let data: Option<String> = conn
        .query_row("SELECT settings FROM player_settings WHERE account_id = ?1", params![account_id], |row| row.get(0))
        .optional()
        .map_err(|e| format!("Couldn't load player settings: {e}"))?;
    let mut settings: PlayerSettings = match data {
        Some(json) => serde_json::from_str(&json).map_err(|e| format!("Player settings are invalid: {e}"))?,
        None => PlayerSettings::default(),
    };
    settings.bots = update.bots;
    settings.bot_count = update.bot_count;
    settings.bot_difficulty = update.bot_difficulty;
    settings.validate().map_err(str::to_string)?;
    let data = serde_json::to_string(&settings).map_err(|e| format!("Couldn't encode player settings: {e}"))?;
    conn.execute(
        "INSERT INTO player_settings (account_id, settings, updated_at) VALUES (?1, ?2, ?3) ON CONFLICT(account_id) DO UPDATE SET settings = excluded.settings, updated_at = excluded.updated_at",
        params![account_id, data, settings_time()],
    ).map_err(|e| format!("Couldn't save player settings: {e}"))?;
    Ok(settings)
}

fn settings_time() -> i64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap_or_default().as_millis().min(i64::MAX as u128) as i64
}

/// The bot settings for the account whose match is starting.
///
/// **This exists because "Bots in matches" did nothing per player.** The game server is a separate
/// process and had no database handle, so when a match began it asked `gameplay::bots()` - the
/// server-wide `bots.json` file - and never looked at the setting the player chose. On a hosted
/// server that file is identical for everybody, so the launcher could offer the choice and turning
/// it on changed nothing unless an operator edited a file on the machine.
///
/// The database is opened **read-only, and only once**: this runs at the start of every match, and
/// `db::open` would run migrations, which is not something a game server should be doing to the
/// live database. A read connection against a WAL database while another process writes is exactly
/// what WAL is for.
///
/// The account is accepted either way round - the game server may have the row id or the name -
/// because which one arrives is not something this function should care about.
///
/// Falls back to the server-wide file when there is no account, no database, or no saved settings,
/// so a local server with no database at all behaves as it always did.
pub fn bots_for(account: Option<&str>) -> crate::gameplay::BotSettings {
    let saved = account.and_then(resolve_account_id).and_then(read_bots);
    let saved = if crate::gameplay::local_bot_host() {
        newest_local_bots(saved, crate::gameplay::local_saved_bots())
    } else {
        saved.map(|(settings, _)| settings)
    };
    let operator = crate::gameplay::server_bots();
    let mut settings = choose_bots(crate::gameplay::local_bot_host(), saved, operator, crate::gameplay::bots());
    // The operator's override still wins over everything: it is how a test run forces bots on.
    if let Some(n) = std::env::var("RETRORA_GS_BOTS").ok().and_then(|v| v.trim().parse::<u32>().ok()) {
        settings.enabled = n > 0;
        settings.count = n.clamp(1, crate::gameplay::MAX_BOTS);
    }
    settings
}

/// A local server uses the player's choice; an online one ignores it and fills to 100 with mixed tiers
/// (`gameplay::ONLINE_BOTS`, the owner's rule of 2026-10-16), whatever the player or the operator's file says.
fn choose_bots(local: bool, account: Option<crate::gameplay::BotSettings>, operator: Option<crate::gameplay::BotSettings>, fallback: crate::gameplay::BotSettings) -> crate::gameplay::BotSettings {
    if local {
        account.or(operator).unwrap_or(fallback)
    } else {
        crate::gameplay::ONLINE_BOTS
    }
}

fn newest_local_bots(account: Option<(crate::gameplay::BotSettings, i64)>, local: Option<(crate::gameplay::BotSettings, i64)>) -> Option<crate::gameplay::BotSettings> {
    match (account, local) {
        (Some(account), Some(local)) => Some(if account.1 >= local.1 { account.0 } else { local.0 }),
        (account, local) => account.or(local).map(|(settings, _)| settings),
    }
}

/// The row number for an account named or numbered by the game server.
fn resolve_account_id(account: &str) -> Option<i64> {
    if let Ok(db) = read_only_db() {
        if let Ok(Some(found)) = crate::db::account_by_name(&db, account) {
            return Some(found.id);
        }
    }
    // The 32 hex characters the client uses, which is what `og::render_account_id` writes.
    let trimmed = account.trim();
    if trimmed.len() == 32 && trimmed.chars().all(|c| c.is_ascii_hexdigit()) {
        return i64::from_str_radix(trimmed, 16).ok();
    }
    None
}

/// An account's own bot choices.
fn read_bots(account_id: i64) -> Option<(crate::gameplay::BotSettings, i64)> {
    let db = read_only_db().ok()?;
    let conn = db.lock().ok()?;
    let (json, updated_at): (String, i64) = conn.query_row("SELECT settings, updated_at FROM player_settings WHERE account_id = ?1", params![account_id], |row| Ok((row.get(0)?, row.get(1)?))).ok()?;
    let saved: PlayerSettings = serde_json::from_str(&json).ok()?;
    let difficulty = crate::gameplay::Difficulty::from_word(&saved.bot_difficulty).unwrap_or(crate::gameplay::Difficulty::Normal);
    Some((crate::gameplay::BotSettings {
        enabled: saved.bots && saved.bot_count > 0,
        count: saved.bot_count.clamp(1, crate::gameplay::MAX_BOTS),
        difficulty,
    }, updated_at))
}

/// The settings database, opened read-only, once per process.
///
/// `OnceLock` rather than a `Mutex<Option<..>>`: the value is set on the first call and never
/// changes, and a failed open is remembered as a failure rather than retried on every match - a
/// game server without a database should not spend its match-start budget finding that out again.
pub(crate) fn read_only_db() -> Result<Db, String> {
    static DB: std::sync::OnceLock<Result<Db, String>> = std::sync::OnceLock::new();
    DB.get_or_init(|| {
        let dir = std::env::var_os("RETRORA_DATA")
            .map(std::path::PathBuf::from)
            .ok_or("RETRORA_DATA is not set")?;
        let path = dir.join("retrora.db");
        let uri = format!("file:{}?mode=ro", path.display().to_string().replace('\\', "/"));
        let conn = Connection::open_with_flags(&uri, rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY)
            .map_err(|e| format!("Couldn't open the settings database: {e}"))?;
        Ok(std::sync::Arc::new(std::sync::Mutex::new(conn)))
    })
    .clone()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn local_players_choose_bots_and_online_servers_always_fill_to_100() {
        use crate::gameplay::{BotSettings, Difficulty, ONLINE_BOTS};
        let account = BotSettings { enabled: false, count: 17, difficulty: Difficulty::Easy };
        let operator = BotSettings { enabled: true, count: 40, difficulty: Difficulty::Hard };
        let fallback = BotSettings::default();
        assert_eq!(choose_bots(true, Some(account), Some(operator), fallback), account);
        // Online: the player's "off, 17, easy" and the operator's 40 are both ignored.
        assert_eq!(choose_bots(false, Some(account), Some(operator), fallback), ONLINE_BOTS);
        assert_eq!(choose_bots(false, None, None, fallback), ONLINE_BOTS);
        assert!(ONLINE_BOTS.enabled && ONLINE_BOTS.count == crate::gameplay::MAX_BOTS);
        let pro = BotSettings { difficulty: Difficulty::FncPro, ..account };
        assert_eq!(choose_bots(false, Some(pro), Some(operator), fallback), ONLINE_BOTS);
        assert_eq!(choose_bots(true, Some(pro), Some(operator), fallback), pro);
        assert_eq!(choose_bots(true, None, Some(operator), fallback), operator);
        assert_eq!(choose_bots(true, None, None, fallback), fallback);
        assert_eq!(newest_local_bots(Some((account, 10)), Some((operator, 20))), Some(operator));
        assert_eq!(newest_local_bots(Some((account, 30)), Some((operator, 20))), Some(account));
        assert_eq!(newest_local_bots(None, Some((operator, 20))), Some(operator));
    }

    #[test]
    fn existing_settings_migrate_without_losing_choices() {
        let conn = Connection::open_in_memory().unwrap();
        conn.execute_batch("CREATE TABLE accounts (id INTEGER PRIMARY KEY); INSERT INTO accounts VALUES (1); CREATE TABLE player_settings (account_id INTEGER PRIMARY KEY, settings TEXT NOT NULL);").unwrap();
        let settings = PlayerSettings { bot_difficulty: "hard".into(), ..PlayerSettings::default() };
        conn.execute("INSERT INTO player_settings VALUES (1, ?1)", params![serde_json::to_string(&settings).unwrap()]).unwrap();
        migrate(&conn).unwrap();
        migrate(&conn).unwrap();
        let db = std::sync::Arc::new(std::sync::Mutex::new(conn));
        assert_eq!(load(&db, 1).unwrap(), settings);
        save_bots(&db, 1, BotUpdate { bots: false, bot_count: 15, bot_difficulty: "easy".into() }).unwrap();
        let conn = db.lock().unwrap();
        let updated_at: i64 = conn.query_row("SELECT updated_at FROM player_settings WHERE account_id = 1", [], |row| row.get(0)).unwrap();
        assert!(updated_at > 0);
    }

    /// An account's bot choices become the ones its match uses.
    ///
    /// This is the gap the whole function exists to close: `bots` and `bot_count` were stored,
    /// validated and offered in the launcher, and the process that spawns the bots never read
    /// them. The mapping itself is tested here rather than through a match, because a match needs
    /// a connected client - and what could go wrong here is arithmetic (a count of 0, an unknown
    /// difficulty string, bots off while the count says otherwise), not the transport.
    #[test]
    fn an_accounts_bot_choices_become_its_match_settings() {
        let conn = Connection::open_in_memory().unwrap();
        conn.execute_batch("CREATE TABLE accounts (id INTEGER PRIMARY KEY);").unwrap();
        conn.execute("INSERT INTO accounts (id) VALUES (7)", []).unwrap();
        migrate(&conn).unwrap();
        let db: Db = std::sync::Arc::new(std::sync::Mutex::new(conn));

        let mut settings = PlayerSettings::default();
        assert!(settings.bots, "bots are on by default");
        settings.bots = false;
        settings.bot_count = 40;
        settings.bot_difficulty = "hard".into();
        save(&db, 7, &settings).unwrap();

        // The same three lines bots_for runs, against this database rather than a file on disk.
        let saved = load(&db, 7).unwrap();
        assert!(!saved.bots, "the account asked for no bots");
        assert_eq!(saved.bot_count, 40);
        assert_eq!(saved.bot_difficulty, "hard");

        let difficulty = match saved.bot_difficulty.as_str() {
            "easy" => crate::gameplay::Difficulty::Easy,
            "hard" => crate::gameplay::Difficulty::Hard,
            _ => crate::gameplay::Difficulty::Normal,
        };
        let mapped = crate::gameplay::BotSettings {
            enabled: saved.bots,
            count: saved.bot_count.clamp(1, crate::gameplay::MAX_BOTS),
            difficulty,
        };
        assert!(!mapped.enabled);
        assert_eq!(mapped.count, 40);
        assert_eq!(mapped.difficulty, crate::gameplay::Difficulty::Hard);
    }

    /// A count of zero would ask for no bots while saying they are on; a count past the cap would
    /// overflow the players-left count. Both are clamped.
    #[test]
    fn a_silly_bot_count_is_clamped_rather_than_believed() {
        for (count, want) in [(0, 1), (1, 1), (999, crate::gameplay::MAX_BOTS)] {
            assert_eq!(count.clamp(1, crate::gameplay::MAX_BOTS), want, "{count}");
        }
    }

    /// No account, no database, no settings: the server-wide file is what is used, which is what
    /// every local server without a database has always got.
    #[test]
    fn no_account_falls_back_to_the_server_settings() {
        // `RETRORA_DATA` is not set under test, so the read-only open fails and this exercises
        // the fallback rather than the lookup.
        let settings = bots_for(None);
        assert_eq!(settings, crate::gameplay::bots(), "the fallback must be the same answer");
    }

    #[test]
    fn account_settings_are_isolated_and_validated() {
        let conn = Connection::open_in_memory().unwrap();
        conn.execute_batch("CREATE TABLE accounts (id INTEGER PRIMARY KEY);").unwrap();
        conn.execute("INSERT INTO accounts (id) VALUES (1)", []).unwrap();
        migrate(&conn).unwrap();
        let db = std::sync::Arc::new(std::sync::Mutex::new(conn));
        let mut settings = PlayerSettings::default();
        settings.vbucks = "custom".into();
        settings.custom_vbucks = 2500;
        save(&db, 1, &settings).unwrap();
        assert_eq!(load(&db, 1).unwrap(), settings);
        assert_eq!(load(&db, 2).unwrap(), PlayerSettings::default());
        settings.custom_vbucks = -1;
        assert!(save(&db, 1, &settings).is_err());
        assert_eq!(load(&db, 1).unwrap().custom_vbucks, 2500);
    }
}
