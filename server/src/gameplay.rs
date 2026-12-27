//! The player's choices about how the shop, the battle pass and V-Bucks behave.
//!
//! Written by the launcher's settings page as `gameplay.json` in Retrora's data folder and read
//! here on every request, so a change takes effect without restarting the server. A missing or
//! unreadable file is the defaults, never an error: the game has to keep working.

use serde_json::Value;
use std::path::PathBuf;

#[path = "../../src/vbucks_packs.rs"]
mod vbucks_packs;
pub use vbucks_packs::{PACKS, WINTERFEST_PACKS, is_vbucks_pack};

/// How the item shop is stocked.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Shop {
    /// A few items, different each day.
    Rotating,
    /// A few items, different each day, drawn from every season up to this one.
    AllSeasons,
    /// Every item of this season, always.
    All,
    /// Every item of every season up to this one, always.
    EverySeasonAlways,
}

/// How the battle pass is unlocked.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Pass {
    /// Earned level by level.
    Levels,
    /// Everything open from the start.
    Unlocked,
}

/// Where V-Bucks come from.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum VBucks {
    MatchesEasy,
    /// Never runs out.
    Infinite,
    /// Packs in the V-Bucks shop, free to "buy".
    Shop,
    /// A fixed amount the player chose, set when it is chosen and spent like any other balance.
    Custom,
    /// Earned in matches: [`VBUCKS_PER_ELIMINATION`] for each elimination and [`VBUCKS_PER_WIN`] for a win, added to the balance.
    Matches,
}

/// What "Earned in matches" pays (the owner: "each kill and win, like other projects").
pub const VBUCKS_PER_ELIMINATION: i64 = 50;
pub const VBUCKS_PER_WIN: i64 = 300;

/// Which cosmetics the player has.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Cosmetics {
    /// What this season offers: the free defaults, and what the shop sells.
    Season,
    /// Everything Retrora knows of, from every season, already unlocked.
    All,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Gameplay {
    pub cosmetics: Cosmetics,
    pub shop: Shop,
    pub pass: Pass,
    pub vbucks: VBucks,
    /// The amount for [`VBucks::Custom`].
    pub custom_vbucks: i64,
}

impl Default for Gameplay {
    fn default() -> Self {
        Self { cosmetics: Cosmetics::Season, shop: Shop::Rotating, pass: Pass::Levels, vbucks: VBucks::Shop, custom_vbucks: DEFAULT_CUSTOM_VBUCKS }
    }
}

/// V-Bucks held in the infinite mode. Large enough to never matter, small enough to stay a
/// number the client formats and a signed 32-bit field holds.
pub const INFINITE_VBUCKS: i64 = 999_999_999;

/// The custom amount before the player picks one.
pub const DEFAULT_CUSTOM_VBUCKS: i64 = 10_000;

#[derive(Clone, Copy)]
pub enum MatchReward {
    Elimination,
    Victory,
    Placement(usize),
}

impl MatchReward {
    pub fn amount(self, mode: VBucks) -> Option<i64> {
        match (mode, self) {
            (VBucks::Matches | VBucks::MatchesEasy, Self::Elimination) => Some(VBUCKS_PER_ELIMINATION),
            (VBucks::Matches | VBucks::MatchesEasy, Self::Victory) => Some(VBUCKS_PER_WIN),
            (VBucks::MatchesEasy, Self::Placement(2..=5)) => Some(60),
            (VBucks::MatchesEasy, Self::Placement(6..=10)) => Some(35),
            (VBucks::MatchesEasy, Self::Placement(11..=25)) => Some(15),
            _ => None,
        }
    }
}

/// Reads settings from JSON. Anything missing or unrecognised keeps its default.
pub fn parse(text: &str) -> Gameplay {
    let mut out = Gameplay::default();
    let Ok(whole) = serde_json::from_str::<Value>(text) else { return out };
    // The launcher's file keeps Fortnite's choices under "fortnite" (schema 2); an older file has them at
    // the top. Reading only the top left every setting at its default once the launcher had saved.
    let doc = if whole["fortnite"].is_object() { &whole["fortnite"] } else { &whole };
    match doc["cosmetics"].as_str() {
        Some("all") => out.cosmetics = Cosmetics::All,
        Some("season") => out.cosmetics = Cosmetics::Season,
        _ => {}
    }
    match doc["shop"].as_str() {
        Some("all") => out.shop = Shop::All,
        Some("all_seasons") => out.shop = Shop::EverySeasonAlways,
        Some("rotating") => out.shop = Shop::Rotating,
        Some("rotating_all") => out.shop = Shop::AllSeasons,
        _ => {}
    }
    match doc["battle_pass"].as_str() {
        Some("unlocked") => out.pass = Pass::Unlocked,
        Some("levels") => out.pass = Pass::Levels,
        _ => {}
    }
    match doc["vbucks"].as_str() {
        Some("matches_easy" | "quests_easy") => out.vbucks = VBucks::MatchesEasy,
        Some("matches" | "quests" | "quests_hard" | "quests_brutal") => out.vbucks = VBucks::Matches,
        Some("infinite") => out.vbucks = VBucks::Infinite,
        Some("shop") => out.vbucks = VBucks::Shop,
        Some("custom") => out.vbucks = VBucks::Custom,
        _ => {}
    }
    if let Some(n) = doc["custom_vbucks"].as_i64() {
        out.custom_vbucks = n.clamp(0, INFINITE_VBUCKS);
    }
    out
}

/// How one event (such as Winterfest) hands out its gifts.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct EventRule {
    pub enabled: bool,
    /// Every gift from the first day, instead of `per_day` a day.
    pub all_at_once: bool,
    pub per_day: usize,
    /// `YYYY-MM-DD`; the first gift is on this day. Empty means today.
    pub start: String,
}

/// The rule for one event id from `gameplay.json` (`"events": {"winterfest": {...}}`). Off when the
/// file, the event or the field is missing.
pub fn event_rule(id: &str) -> EventRule {
    let text = std::fs::read_to_string(path()).unwrap_or_default();
    parse_event_rule(&text, id)
}

pub fn parse_event_rule(text: &str, id: &str) -> EventRule {
    let doc = serde_json::from_str::<Value>(text).unwrap_or(Value::Null);
    let e = &doc["events"][id];
    EventRule {
        enabled: e["enabled"].as_bool().unwrap_or(false),
        all_at_once: e["unlock"].as_str() == Some("all"),
        per_day: (e["per_day"].as_u64().unwrap_or(1) as usize).clamp(1, 14),
        start: e["start"].as_str().unwrap_or("").trim().to_string(),
    }
}

/// Days since 1970-01-01 of a `YYYY-MM-DD` date, or `None` if it is not one.
fn civil_days(date: &str) -> Option<i64> {
    let b = date.as_bytes();
    if b.len() != 10 || b[4] != b'-' || b[7] != b'-' || !date.bytes().enumerate().all(|(i, c)| i == 4 || i == 7 || c.is_ascii_digit()) {
        return None;
    }
    let (y, m, d): (i64, i64, i64) = (date[0..4].parse().ok()?, date[5..7].parse().ok()?, date[8..10].parse().ok()?);
    if !(1..=12).contains(&m) || !(1..=31).contains(&d) {
        return None;
    }
    let y = if m <= 2 { y - 1 } else { y };
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let doy = (153 * ((m + 9) % 12) + 2) / 5 + d - 1;
    Some(era * 146_097 + yoe * 365 + yoe / 4 - yoe / 100 + doy - 719_468)
}

/// How many of an event's `total` gifts are open on `today` (days since 1970-01-01). None before the
/// start date, all of them from day one in all-at-once mode, otherwise `per_day` more each day.
pub fn event_gifts_open(rule: &EventRule, today: i64, total: usize) -> usize {
    if !rule.enabled {
        return 0;
    }
    if rule.all_at_once {
        return total;
    }
    let start = if rule.start.is_empty() { today } else { civil_days(&rule.start).unwrap_or(today) };
    let day = today - start;
    if day < 0 {
        return 0;
    }
    ((day as usize).saturating_add(1)).saturating_mul(rule.per_day).min(total)
}

/// Where the launcher writes the file.
fn path() -> PathBuf {
    if let Some(explicit) = std::env::var_os("RETRORA_GAMEPLAY_FILE") {
        return PathBuf::from(explicit);
    }
    let base = std::env::var_os("RETRORA_DATA")
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("APPDATA").map(|a| PathBuf::from(a).join("Retrora")))
        .unwrap_or_else(|| PathBuf::from("./data"));
    base.join("gameplay.json")
}

/// A file beside the settings in Retrora's data folder (the height maps, `bots.json`, `equipped.json`).
pub fn data_file(name: &str) -> PathBuf {
    path().with_file_name(name)
}

/// What the player has equipped in the lobby (`equipped.json` beside the settings file), written by the services when the
/// client changes a slot and read by the game server when a player joins a match, so the match shows the same outfit.
/// `slot` is "character", "pickaxe" or "glider"; `item` is the template id (`AthenaCharacter:CID_005...`) or empty.
pub fn note_equipped(slot: &str, item: &str) {
    if cfg!(test) {
        return;
    }
    let file = path().with_file_name("equipped.json");
    let mut doc: Value = std::fs::read_to_string(&file).ok().and_then(|t| serde_json::from_str(&t).ok()).unwrap_or_else(|| serde_json::json!({}));
    doc[slot] = Value::String(item.split(':').last().unwrap_or("").to_string());
    if let Some(dir) = file.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    let _ = std::fs::write(&file, doc.to_string());
}

/// The item (a bare id such as `CID_005_Athena_Commando_M_Default`) equipped in a slot, if the lobby has set one.
pub fn equipped(slot: &str) -> Option<String> {
    let text = std::fs::read_to_string(path().with_file_name("equipped.json")).ok()?;
    let doc: Value = serde_json::from_str(&text).ok()?;
    doc[slot].as_str().filter(|s| !s.is_empty()).map(String::from)
}

/// The running total of V-Bucks the launcher's "Buy V-Bucks" button has handed out (free), from
/// `vbucks-bought.json` beside the settings file.
pub fn bought_total() -> i64 {
    // Tests must not depend on the real machine's purchases.
    if cfg!(test) {
        return 0;
    }
    let file = path().with_file_name("vbucks-bought.json");
    std::fs::read_to_string(file)
        .ok()
        .and_then(|t| serde_json::from_str::<Value>(&t).ok())
        .and_then(|v| v["total"].as_i64())
        .unwrap_or(0)
        .clamp(0, INFINITE_VBUCKS)
}

/// Adds V-Bucks to the running purchase total (`vbucks-bought.json`) and returns the new total.
pub fn add_bought(amount: i64) -> i64 {
    if cfg!(test) {
        return amount;
    }
    let file = path().with_file_name("vbucks-bought.json");
    let total = (bought_total() + amount).clamp(0, INFINITE_VBUCKS);
    if let Some(dir) = file.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    let _ = std::fs::write(&file, format!("{{\"total\":{total}}}"));
    total
}

/// Whether the player chose the Founder's Pack in the launcher (`founder.json` beside the settings
/// file, `{"founder":true}`). Off unless chosen: the original game gave it only to founders.
pub fn founder_pack() -> bool {
    if cfg!(test) {
        return false;
    }
    std::fs::read_to_string(path().with_file_name("founder.json"))
        .ok()
        .and_then(|t| serde_json::from_str::<Value>(&t).ok())
        .and_then(|v| v["founder"].as_bool())
        .unwrap_or(false)
}

/// Whether the player chose "All banners" in the launcher (`banners.json` beside the settings file,
/// `{"all":true}`).
pub fn all_banners() -> bool {
    if cfg!(test) {
        return false;
    }
    std::fs::read_to_string(path().with_file_name("banners.json"))
        .ok()
        .and_then(|t| serde_json::from_str::<Value>(&t).ok())
        .and_then(|v| v["all"].as_bool())
        .unwrap_or(false)
}

/// Optional launcher toggle: disable LEGO/Juno modes & content (`disable-lego.json`, default `true`).
pub fn disable_lego() -> bool {
    if cfg!(test) {
        return false;
    }
    std::fs::read_to_string(path().with_file_name("disable-lego.json"))
        .ok()
        .and_then(|t| serde_json::from_str::<Value>(&t).ok())
        .and_then(|v| v["disable"].as_bool())
        .unwrap_or(true)
}

/// Optional launcher toggle: disable parental controls completely (`disable-parental.json`, default `true`).
pub fn disable_parental_controls() -> bool {
    if cfg!(test) {
        return true;
    }
    std::fs::read_to_string(path().with_file_name("disable-parental.json"))
        .ok()
        .and_then(|t| serde_json::from_str::<Value>(&t).ok())
        .and_then(|v| v["disable"].as_bool())
        .unwrap_or(true)
}

/// Hidden launcher toggle: unlock Dev Locker cosmetics (`dev-locker.json`, default `false`).
pub fn dev_locker_enabled() -> bool {
    if cfg!(test) {
        return false;
    }
    std::fs::read_to_string(path().with_file_name("dev-locker.json"))
        .ok()
        .and_then(|t| serde_json::from_str::<Value>(&t).ok())
        .and_then(|v| v["enabled"].as_bool())
        .unwrap_or(false)
}

/// Optional launcher toggle: sync equipped cosmetics (skin/glider/pickaxe) across Fortnite versions
/// (`sync-equipped.json`, default `false`). Owned items and V-Bucks always sync regardless.
pub fn sync_equipped_loadout() -> bool {
    if cfg!(test) {
        return false;
    }
    std::fs::read_to_string(path().with_file_name("sync-equipped.json"))
        .ok()
        .and_then(|t| serde_json::from_str::<Value>(&t).ok())
        .and_then(|v| v["enabled"].as_bool())
        .unwrap_or(false)
}

/// Turns the Founder's Pack on or off (`founder.json` beside the settings file); what the `/founder` chat command does.
pub fn set_founder_pack(on: bool) -> Result<(), String> {
    if cfg!(test) {
        return Ok(());
    }
    let file = path().with_file_name("founder.json");
    if let Some(dir) = file.parent() {
        std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
    }
    std::fs::write(&file, format!("{{\"founder\":{on}}}")).map_err(|e| e.to_string())
}

/// The level a levelled battle pass starts at (`pass-start.json` beside the settings, `{"level":N}`);
/// 1 unless the player chose one.
pub fn pass_start_level() -> i64 {
    if cfg!(test) {
        return 1;
    }
    std::fs::read_to_string(path().with_file_name("pass-start.json"))
        .ok()
        .and_then(|t| serde_json::from_str::<Value>(&t).ok())
        .and_then(|v| v["level"].as_i64())
        .unwrap_or(1)
        .clamp(1, 100)
}

/// How well bots aim (the launcher's words: `easy`, `normal`, `hard`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Difficulty {
    Easy,
    Normal,
    /// Normal's aim with Hard's reflexes: the tier between them, for a match that should be a
    /// fight without being a wall (the owner, 2026-11-26: "maybe add a sixth like normal pro").
    NormalPro,
    Hard,
    FncPro,
    Phantom,
    /// Every bot its own tier, as online matches are (`Bots::difficulty_for`): mostly easy and
    /// normal, a handful of hard, and a small chance of one FNC Pro.
    Mixed,
}

impl Difficulty {
    pub fn word(self) -> &'static str {
        match self {
            Self::Easy => "easy",
            Self::Normal => "normal",
            Self::NormalPro => "normal_pro",
            Self::Hard => "hard",
            Self::FncPro => "fnc_pro",
            Self::Phantom => "normal",
            Self::Mixed => "mixed",
        }
    }

    /// The tier a word names (`bots.json`, account settings, the admin page).
    pub fn from_word(word: &str) -> Option<Self> {
        [Self::Easy, Self::Normal, Self::NormalPro, Self::Hard, Self::FncPro, Self::Mixed]
            .into_iter()
            .find(|d| d.word() == word)
    }
}

/// Separate difficulty for Chapter 5 Season 1 Society Boss NPCs (Oscar, Peter Griffin, Montague, Nisha, Valeria).
/// - `Easy`: dumbed-down version
/// - `Hard`: tougher than Easy, still dumbed-down compared to OG boss AI
/// - `Insane`: the authentic OG boss AI (always used on online servers)
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum BossDifficulty {
    Easy,
    Hard,
    #[default]
    Insane,
}

impl BossDifficulty {
    pub fn word(self) -> &'static str {
        match self {
            Self::Easy => "easy",
            Self::Hard => "hard",
            Self::Insane => "insane",
        }
    }

    pub fn from_word(word: &str) -> Option<Self> {
        match word.trim().to_ascii_lowercase().as_str() {
            "easy" => Some(Self::Easy),
            "hard" | "normal" | "mid" | "normal_pro" | "pro" => Some(Self::Hard),
            "insane" | "season" | "authentic" | "og" | "fnc_pro" => Some(Self::Insane),
            _ => None,
        }
    }

    pub fn combat_tier(self) -> Difficulty {
        match self {
            Self::Easy => Difficulty::Easy,
            Self::Hard => Difficulty::NormalPro,
            Self::Insane => Difficulty::Hard,
        }
    }
}

pub fn parse_boss_difficulty(text: &str) -> BossDifficulty {
    serde_json::from_str::<Value>(text)
        .ok()
        .and_then(|doc| doc["boss_difficulty"].as_str().and_then(BossDifficulty::from_word))
        .unwrap_or_default()
}

pub fn boss_difficulty() -> BossDifficulty {
    if cfg!(test) || !local_bot_host() {
        return BossDifficulty::Insane;
    }
    local_bot_file()
        .and_then(|file| std::fs::read_to_string(file).ok())
        .map(|text| parse_boss_difficulty(&text))
        .unwrap_or_default()
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum TeammateDifficulty {
    Off,
    Easy,
    #[default]
    Mid,
    Hard,
    FncPro,
    Mixed,
}

impl TeammateDifficulty {
    pub fn word(self) -> &'static str {
        match self {
            Self::Off => "off",
            Self::Easy => "easy",
            Self::Mid => "mid",
            Self::Hard => "hard",
            Self::FncPro => "fnc_pro",
            Self::Mixed => "mixed",
        }
    }

    pub fn from_word(word: &str) -> Option<Self> {
        match word.trim().to_ascii_lowercase().as_str() {
            "off" | "none" | "disabled" => Some(Self::Off),
            "easy" | "rookie" => Some(Self::Easy),
            "mid" | "normal" | "medium" | "balanced" => Some(Self::Mid),
            "hard" | "sharp" => Some(Self::Hard),
            "fnc_pro" | "pro" | "sweat" => Some(Self::FncPro),
            "mixed" | "random" => Some(Self::Mixed),
            _ => None,
        }
    }

    pub fn combat_tier(self) -> Option<Difficulty> {
        match self {
            Self::Off => None,
            Self::Easy => Some(Difficulty::Easy),
            Self::Mid => Some(Difficulty::Normal),
            Self::Hard => Some(Difficulty::Hard),
            Self::FncPro => Some(Difficulty::NormalPro),
            Self::Mixed => Some(Difficulty::Normal),
        }
    }
}

pub fn parse_teammate_difficulty(text: &str) -> TeammateDifficulty {
    serde_json::from_str::<Value>(text)
        .ok()
        .and_then(|doc| doc["teammate_difficulty"].as_str().and_then(TeammateDifficulty::from_word))
        .unwrap_or_default()
}

pub fn teammate_difficulty() -> TeammateDifficulty {
    if cfg!(test) {
        return TeammateDifficulty::default();
    }
    if !local_bot_host() {
        return TeammateDifficulty::Mixed;
    }
    local_bot_file()
        .and_then(|file| std::fs::read_to_string(file).ok())
        .map(|text| parse_teammate_difficulty(&text))
        .unwrap_or_default()
}

/// Bots in Battle Royale matches (`bots.json` beside the settings, written by the launcher's Fortnite settings).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct BotSettings {
    pub enabled: bool,
    pub count: u32,
    pub difficulty: Difficulty,
}

/// Until the player chooses otherwise, a match is full: bots on, 99 of them with the player (the owner, 2026-10-17: "make the bots
/// work"; an empty island read as a broken match).
impl Default for BotSettings {
    fn default() -> Self {
        Self { enabled: true, count: MAX_BOTS, difficulty: Difficulty::Normal }
    }
}

/// The most bots a match takes: a full lobby of 100 with the player.
pub const MAX_BOTS: u32 = 99;

pub fn parse_bots(text: &str) -> BotSettings {
    let defaults = BotSettings::default();
    let Ok(doc) = serde_json::from_str::<Value>(text) else { return defaults };
    BotSettings {
        enabled: doc["enabled"].as_bool().unwrap_or(defaults.enabled),
        count: doc["count"].as_u64().map(|n| n.clamp(1, MAX_BOTS as u64) as u32).unwrap_or(defaults.count),
        difficulty: doc["difficulty"].as_str().and_then(Difficulty::from_word).unwrap_or(defaults.difficulty),
    }
}

/// Bots on an online (hosted) server: always on, as many as fill the match to 100, each bot's tier mixed
/// (`Bots::mixed_difficulty`; `difficulty` here is only the base it mixes around). The owner's rule
/// (2026-10-16): a player's own bot choice is for their local server; online, a match with few or no
/// players still has 100 in it.
pub const ONLINE_BOTS: BotSettings = BotSettings { enabled: true, count: MAX_BOTS, difficulty: Difficulty::Normal };

/// Whether bots in this server's matches mix their tiers: online servers do, a local server uses the player's tier.
pub fn mixed_bot_tiers() -> bool {
    !cfg!(test) && !local_bot_host()
}

/// The bot settings now; read by the game server when each match starts, so a change needs no restart.
/// Online servers use [`ONLINE_BOTS`]; a local server reads the launcher's file.
/// Local test runs may set `RETRORA_GS_BOTS=N` to override the saved count.
pub fn bots() -> BotSettings {
    if cfg!(test) {
        return BotSettings::default();
    }
    if !local_bot_host() {
        return ONLINE_BOTS;
    }
    let mut settings = server_bots().unwrap_or_else(|| {
        std::fs::read_to_string(path().with_file_name("bots.json"))
            .map(|text| parse_bots(&text))
            .unwrap_or_default()
    });
    if let Some(n) = std::env::var("RETRORA_GS_BOTS").ok().and_then(|v| v.trim().parse::<u32>().ok()) {
        settings.enabled = n > 0;
        settings.count = n.clamp(1, MAX_BOTS);
    }
    local_bot_settings(settings)
}

fn with_local_difficulty(mut settings: BotSettings, text: Option<&str>) -> BotSettings {
    let difficulty = text.and_then(|text| serde_json::from_str::<Value>(text).ok()).and_then(|document| document["difficulty"].as_str().and_then(Difficulty::from_word));
    if let Some(difficulty) = difficulty {
        settings.difficulty = difficulty;
    }
    settings
}

pub fn local_bot_settings(settings: BotSettings) -> BotSettings {
    if !local_bot_host() || cfg!(test) {
        return settings;
    }
    let text = local_bot_file().and_then(|file| std::fs::read_to_string(file).ok());
    with_local_difficulty(settings, text.as_deref())
}

fn local_bot_file() -> Option<PathBuf> {
    let configured = crate::data_dir().join("bots.json");
    if configured.is_file() {
        return Some(configured);
    }
    std::env::var_os("APPDATA")
        .map(|base| PathBuf::from(base).join("Retrora").join("bots.json"))
        .filter(|file| file.is_file())
}

pub fn bot_match_host_is_local(host: &str) -> bool {
    let host = host.trim();
    if host.eq_ignore_ascii_case("localhost") {
        return true;
    }
    let trimmed = host.trim_start_matches('[').trim_end_matches(']');
    trimmed.parse::<std::net::IpAddr>().is_ok_and(|address| match address {
        std::net::IpAddr::V4(v4) => v4.is_loopback() || v4.is_private() || v4.is_link_local(),
        std::net::IpAddr::V6(v6) => v6.is_loopback() || v6.is_unique_local() || v6.is_unicast_link_local(),
    })
}

pub fn local_bot_host() -> bool {
    if std::env::var("RETRORA_PRIVATE_HOST").as_deref() == Ok("1") {
        return true;
    }
    let host = std::env::var("RETRORA_OG_MATCH_HOST").unwrap_or_else(|_| "127.0.0.1".into());
    bot_match_host_is_local(&host)
}

pub fn local_saved_bots() -> Option<(BotSettings, i64)> {
    if cfg!(test) || !local_bot_host() {
        return None;
    }
    let file = local_bot_file()?;
    let text = std::fs::read_to_string(&file).ok()?;
    let document: Value = serde_json::from_str(&text).ok()?;
    let enabled = document["enabled"].as_bool()?;
    let count = u32::try_from(document["count"].as_u64()?).ok()?;
    let difficulty = Difficulty::from_word(document["difficulty"].as_str()?)?;
    if !(1..=MAX_BOTS).contains(&count) {
        return None;
    }
    let updated_at = std::fs::metadata(file).ok()?.modified().ok()?.duration_since(std::time::UNIX_EPOCH).ok()?.as_millis().min(i64::MAX as u128) as i64;
    Some((BotSettings { enabled, count, difficulty }, updated_at))
}

pub fn server_bots() -> Option<BotSettings> {
    if cfg!(test) {
        return None;
    }
    std::fs::read_to_string(crate::data_dir().join("server-bots.json")).ok().map(|text| parse_bots(&text))
}

/// The settings as they are now.
pub fn current() -> Gameplay {
    std::fs::read_to_string(path()).map(|t| parse(&t)).unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_launchers_nested_file_is_read() {
        let g = parse(r#"{"schema":2,"fortnite":{"shop":"all","vbucks":"infinite"},"roblox":{"shop":"rotating"}}"#);
        assert_eq!((g.shop, g.vbucks), (Shop::All, VBucks::Infinite));
    }

    #[test]
    fn gifts_open_by_the_rule() {
        let rule = |all, per| EventRule { enabled: true, all_at_once: all, per_day: per, start: "2025-12-01".into() };
        let day = civil_days("2025-12-01").unwrap();
        assert_eq!(event_gifts_open(&rule(false, 1), day - 1, 14), 0);
        assert_eq!(event_gifts_open(&rule(false, 1), day, 14), 1);
        assert_eq!(event_gifts_open(&rule(false, 2), day + 2, 14), 6);
        assert_eq!(event_gifts_open(&rule(false, 1), day + 40, 14), 14);
        assert_eq!(event_gifts_open(&rule(true, 1), day - 5, 14), 14);
        assert_eq!(event_gifts_open(&EventRule { enabled: false, ..rule(true, 1) }, day, 14), 0);
        assert_eq!(civil_days("2025-01-02").unwrap() - civil_days("2024-12-30").unwrap(), 3);
        let parsed = parse_event_rule(r#"{"events":{"winterfest":{"enabled":true,"unlock":"daily","per_day":3,"start":"2025-12-01"}}}"#, "winterfest");
        assert_eq!((parsed.enabled, parsed.all_at_once, parsed.per_day), (true, false, 3));
    }

    #[test]
    fn nothing_is_the_defaults() {
        assert_eq!(parse(""), Gameplay::default());
        assert_eq!(parse("not json"), Gameplay::default());
        assert_eq!(parse("{}"), Gameplay::default());
    }

    #[test]
    fn each_choice_is_read() {
        let g = parse(r#"{"shop":"all","battle_pass":"unlocked","vbucks":"infinite"}"#);
        assert_eq!((g.shop, g.pass, g.vbucks), (Shop::All, Pass::Unlocked, VBucks::Infinite));
        let g = parse(r#"{"shop":"rotating","battle_pass":"levels","vbucks":"quests"}"#);
        assert_eq!((g.shop, g.pass, g.vbucks), (Shop::Rotating, Pass::Levels, VBucks::Matches));
    }

    /// A value this version does not know leaves that one setting alone and the rest still apply.
    #[test]
    fn the_cosmetics_choice_is_read() {
        assert_eq!(parse(r#"{"cosmetics":"all"}"#).cosmetics, Cosmetics::All);
        assert_eq!(parse(r#"{"cosmetics":"season"}"#).cosmetics, Cosmetics::Season);
        assert_eq!(parse(r#"{"cosmetics":"x"}"#).cosmetics, Cosmetics::Season);
    }

    #[test]
    fn a_custom_amount_is_read_and_kept_in_range() {
        let g = parse(r#"{"vbucks":"custom","custom_vbucks":2500}"#);
        assert_eq!((g.vbucks, g.custom_vbucks), (VBucks::Custom, 2500));
        assert_eq!(parse(r#"{"custom_vbucks":-5}"#).custom_vbucks, 0);
        assert_eq!(parse(r#"{"custom_vbucks":99999999999}"#).custom_vbucks, INFINITE_VBUCKS);
        assert_eq!(parse("{}").custom_vbucks, DEFAULT_CUSTOM_VBUCKS);
    }

    #[test]
    fn an_unknown_value_keeps_its_default() {
        let g = parse(r#"{"shop":"sometimes","vbucks":"infinite"}"#);
        assert_eq!(g.shop, Shop::Rotating);
        assert_eq!(g.vbucks, VBucks::Infinite);
    }
}

#[cfg(test)]
mod difficulty_tests {
    use super::*;

    #[test]
    fn local_players_choose_difficulty_without_changing_server_population() {
        let operator = BotSettings { enabled: true, count: 99, difficulty: Difficulty::Hard };
        let local = with_local_difficulty(operator, Some(r#"{"enabled":false,"count":1,"difficulty":"easy"}"#));
        assert_eq!(local, BotSettings { enabled: true, count: 99, difficulty: Difficulty::Easy });
        for text in ["not json", "{}", r#"{"difficulty":"unknown"}"#] {
            assert_eq!(with_local_difficulty(operator, Some(text)), operator);
        }
        assert_eq!(with_local_difficulty(operator, None), operator);
    }

    #[test]
    fn private_and_loopback_hosts_keep_local_bot_choice() {
        assert!(bot_match_host_is_local("127.0.0.1"));
        assert!(bot_match_host_is_local("localhost"));
        assert!(bot_match_host_is_local("192.168.1.15"));
        assert!(bot_match_host_is_local("10.0.0.8"));
        assert!(!bot_match_host_is_local("169.58.174.96"));
        assert!(!bot_match_host_is_local("eu.retrora.org"));
    }

    #[test]
    fn old_quest_choices_map_to_match_earnings() {
        let mode = |word| parse(&format!(r#"{{"vbucks":"{word}"}}"#)).vbucks;
        assert_eq!(mode("quests_easy"), VBucks::MatchesEasy);
        for old in ["quests", "quests_hard", "quests_brutal"] {
            assert_eq!(mode(old), VBucks::Matches);
        }
        let pay = |place| MatchReward::Placement(place).amount(VBucks::MatchesEasy);
        assert_eq!([1, 2, 5, 6, 10, 11, 25, 26].map(pay), [None, Some(60), Some(60), Some(35), Some(35), Some(15), Some(15), None]);
    }

    /// The exact text the launcher writes (`src/gameplay.rs`, `BotSettings::to_json`).
    #[test]
    fn the_launchers_bot_file_is_read() {
        let s = parse_bots(r#"{"count":7,"difficulty":"hard","enabled":true}"#);
        assert_eq!(s, BotSettings { enabled: true, count: 7, difficulty: Difficulty::Hard });
        assert_eq!(parse_bots(r#"{"count":7,"difficulty":"fnc_pro","enabled":true}"#), BotSettings { enabled: true, count: 7, difficulty: Difficulty::FncPro });
        assert_eq!(parse_bots(r#"{"enabled":true,"count":1000}"#).count, MAX_BOTS);
        assert_eq!(parse_bots("not json"), BotSettings::default());
        assert!(parse_bots("{}").enabled, "nothing chosen: bots on");
        assert_eq!(parse_bots("{}").count, MAX_BOTS, "and the match full");
    }
}
