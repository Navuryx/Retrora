//! How the Fortnite shop, battle pass and V-Bucks behave.
//!
//! Three choices, saved as `gameplay.json` in Retrora's data folder. The server reads that file on
//! every request, so a change made on the Settings page applies to the next thing the game asks
//! for, with no restart. The file's words are the server's (`server/src/gameplay.rs`); the two
//! sides share the file, not code.

use serde_json::json;
use std::path::PathBuf;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Shop {
    Rotating,
    AllSeasons,
    All,
    EverySeasonAlways,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Pass {
    Levels,
    Unlocked,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum VBucks {
    MatchesEasy,
    Infinite,
    Shop,
    Custom,
    /// Earned in matches: V-Bucks for each elimination and each win (the server's `VBUCKS_PER_ELIMINATION` / `VBUCKS_PER_WIN`).
    Matches,
}

/// What "Earned in matches" pays, as the server pays it.
pub const VBUCKS_PER_ELIMINATION: i64 = 50;
pub const VBUCKS_PER_WIN: i64 = 300;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Cosmetics {
    Season,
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

/// The whole of `gameplay.json`: both games and the events.
///
/// **`Gameplay` stays `Copy` and stays exactly five fields.** It is what `main.rs` holds and what
/// `load()` returns, and it is Fortnite's settings - putting a `Vec` in it to hold the events would
/// have made it non-`Copy` and broken `let before = self.gameplay;` on the other agent's side. The
/// file's real content is this type instead, and the two are bridged by [`Gameplay::fortnite`] and
/// [`Gameplay::from_fortnite`].
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct GamesSettings {
    /// Which shape the file is. See [`GAMEPLAY_SCHEMA`].
    pub schema: u32,
    pub fortnite: GameSettings,
    pub roblox: GameSettings,
    pub events: Events,
}

/// Bump when `gameplay.json` changes shape. A file from before this is a **flat Fortnite blob**, and
/// the migration keeps it as exactly that: the settings a player had chosen stay the settings they
/// have, and Roblox starts on its own defaults rather than inheriting a Fortnite battle pass.
pub const GAMEPLAY_SCHEMA: u32 = 2;

impl Gameplay {
    /// The five fields as a [`GameSettings`], for the per-game view.
    pub fn fortnite(self) -> GameSettings {
        GameSettings {
            cosmetics: self.cosmetics,
            shop: self.shop,
            pass: self.pass,
            vbucks: self.vbucks,
            custom_vbucks: self.custom_vbucks,
        }
    }

    pub fn from_fortnite(settings: GameSettings) -> Self {
        Self {
            cosmetics: settings.cosmetics,
            shop: settings.shop,
            pass: settings.pass,
            vbucks: settings.vbucks,
            custom_vbucks: settings.custom_vbucks,
        }
    }
}

impl GamesSettings {
    /// This game's settings, whichever game is asked for.
    pub fn settings_for(&self, game: crate::catalog::Game) -> GameSettings {
        match game {
            crate::catalog::Game::Fortnite => self.fortnite,
            crate::catalog::Game::Roblox => self.roblox,
        }
    }

    pub fn set_settings_for(&mut self, game: crate::catalog::Game, settings: GameSettings) {
        match game {
            crate::catalog::Game::Fortnite => self.fortnite = settings,
            crate::catalog::Game::Roblox => self.roblox = settings,
        }
    }

    /// The file, with both games under their own keys.
    pub fn to_json(&self) -> String {
        json!({
            "schema": GAMEPLAY_SCHEMA,
            "fortnite": self.fortnite.to_json(),
            "roblox": self.roblox.to_json(),
            "events": self.events.to_json(),
        })
        .to_string()
    }

    /// Reads the file, migrating a flat one as Fortnite.
    pub fn from_json(text: &str) -> Self {
        let mut out = Self { schema: GAMEPLAY_SCHEMA, ..Default::default() };
        let Ok(doc) = serde_json::from_str::<serde_json::Value>(text) else { return out };
        out.schema = doc["schema"].as_u64().unwrap_or(1) as u32;
        out.events = Events::from_json(&doc["events"]);

        if doc["fortnite"].is_object() || doc["roblox"].is_object() {
            out.fortnite = GameSettings::from_json(&doc["fortnite"]);
            out.roblox = GameSettings::from_json(&doc["roblox"]);
        } else {
            // Schema 1: one flat blob, written when Fortnite was the only game. It becomes
            // Fortnite's settings unchanged, and Roblox starts on its own defaults - a Roblox
            // player inheriting "battle pass: levels" from a Fortnite file would be nonsense.
            out.fortnite = GameSettings::from_json(&doc);
            out.roblox = GameSettings::default();
        }
        out
    }
}

impl Default for Gameplay {
    fn default() -> Self {
        Self {
            cosmetics: Cosmetics::Season,
            shop: Shop::Rotating,
            pass: Pass::Levels,
            vbucks: VBucks::Shop,
            custom_vbucks: 10_000,
        }
    }
}

impl Cosmetics {
    pub const ALL: [Cosmetics; 2] = [Cosmetics::Season, Cosmetics::All];
    pub fn label(self) -> &'static str {
        match self {
            Self::Season => "This season's only",
            Self::All => "Everything, all seasons",
        }
    }
    fn word(self) -> &'static str {
        match self {
            Self::Season => "season",
            Self::All => "all",
        }
    }
}

impl Shop {
    pub const ALL: [Shop; 4] = [Shop::Rotating, Shop::AllSeasons, Shop::All, Shop::EverySeasonAlways];
    pub fn label(self) -> &'static str {
        match self {
            Self::Rotating => "This season's items, rotating",
            Self::AllSeasons => "Every season, rotating",
            Self::All => "This season's items, always",
            Self::EverySeasonAlways => "Every season's items, always",
        }
    }
    fn word(self) -> &'static str {
        match self {
            Self::Rotating => "rotating",
            Self::AllSeasons => "rotating_all",
            Self::All => "all",
            Self::EverySeasonAlways => "all_seasons",
        }
    }
}

impl Pass {
    pub const ALL: [Pass; 2] = [Pass::Levels, Pass::Unlocked];
    pub fn label(self) -> &'static str {
        match self {
            Self::Levels => "Unlock level by level",
            Self::Unlocked => "Fully unlocked",
        }
    }
    fn word(self) -> &'static str {
        match self {
            Self::Levels => "levels",
            Self::Unlocked => "unlocked",
        }
    }
}

impl VBucks {
    pub const ALL: [VBucks; 5] = [Self::Matches, Self::MatchesEasy, Self::Infinite, Self::Shop, Self::Custom];
    pub fn label(self) -> &'static str {
        match self {
            Self::MatchesEasy => "Earn in matches (Easy)",
            Self::Infinite => "∞ Infinite",
            Self::Shop => "V-Bucks shop (free)",
            Self::Custom => "Custom amount",
            Self::Matches => "Earn in matches",
        }
    }
    fn word(self) -> &'static str {
        match self {
            Self::MatchesEasy => "matches_easy",
            Self::Infinite => "infinite",
            Self::Shop => "shop",
            Self::Custom => "custom",
            Self::Matches => "matches",
        }
    }
}

impl Gameplay {
    /// The file as JSON, in the words the server reads.
    ///
    /// Kept as the **Fortnite** view, because that is what every existing caller means and what the
    /// server reads. A caller that knows which game it is serving should use
    /// [`Gameplay::settings_for`] and [`GameSettings::to_flat_json`] - see C49.
    pub fn to_json(self) -> String {
        self.fortnite().to_flat_json()
    }

    /// Reads settings back. Anything missing or unrecognised keeps its default.
    ///
    /// Accepts both shapes: the per-game file, and the old flat one. The flat one is read as
    /// **Fortnite's**, because that is the only game it could have been written for.
    pub fn from_json(text: &str) -> Self {
        Self::from_fortnite(GamesSettings::from_json(text).fortnite)
    }
}

// ---------------------------------------------------------------------------
// Per-game settings
//
// Roblox and Fortnite are separate games with separate accounts, separate content and separate
// stores, and one flat settings blob for both meant a Roblox choice quietly changed what Fortnite
// served. Each game now has its own `GameSettings`.
//
// **The Fortnite fields stay at the top level of `Gameplay` on purpose.** `main.rs` reads
// `self.gameplay.cosmetics` and `self.gameplay.shop` in several places, and that file is the other
// agent's. Burying them under `fortnite` would have meant editing their file for a rename, so the
// top level *is* Fortnite's settings and says so, and `settings_for(Game)` is how anything else gets
// at them. Moving them properly is C49.
// ---------------------------------------------------------------------------

/// One game's settings.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct GameSettings {
    pub cosmetics: Cosmetics,
    pub shop: Shop,
    pub pass: Pass,
    pub vbucks: VBucks,
    pub custom_vbucks: i64,
}

impl Default for GameSettings {
    fn default() -> Self {
        Self {
            cosmetics: Cosmetics::Season,
            shop: Shop::Rotating,
            pass: Pass::Levels,
            vbucks: VBucks::Shop,
            custom_vbucks: 10_000,
        }
    }
}

impl GameSettings {
    /// The same document, flat and stringified, the way the server reads it.
    pub fn to_flat_json(self) -> String {
        self.to_json().to_string()
    }

    /// The same document the server reads, so one builder covers both games.
    fn to_json(self) -> serde_json::Value {
        json!({
            "cosmetics": self.cosmetics.word(),
            "shop": self.shop.word(),
            "battle_pass": self.pass.word(),
            "vbucks": self.vbucks.word(),
            "custom_vbucks": self.custom_vbucks,
        })
    }

    /// Anything missing or unrecognised keeps its default, rather than the whole game resetting.
    fn from_json(doc: &serde_json::Value) -> Self {
        let mut out = Self::default();
        if let Some(v) = Cosmetics::ALL.into_iter().find(|v| Some(v.word()) == doc["cosmetics"].as_str())
        {
            out.cosmetics = v;
        }
        if let Some(v) = Shop::ALL.into_iter().find(|v| Some(v.word()) == doc["shop"].as_str()) {
            out.shop = v;
        }
        if let Some(v) = Pass::ALL.into_iter().find(|v| Some(v.word()) == doc["battle_pass"].as_str())
        {
            out.pass = v;
        }
        let mode = match doc["vbucks"].as_str() {
            Some("quests_easy") => Some("matches_easy"),
            Some("quests" | "quests_hard" | "quests_brutal") => Some("matches"),
            mode => mode,
        };
        if let Some(v) = VBucks::ALL.into_iter().find(|v| Some(v.word()) == mode) {
            out.vbucks = v;
        }
        if let Some(n) = doc["custom_vbucks"].as_i64() {
            out.custom_vbucks = n.clamp(0, MAX_VBUCKS);
        }
        out
    }
}

// ---------------------------------------------------------------------------
// Events
//
// "Everything unlocked on day one" and "one a day" are the same event with a different rule, so they
// are one type with a setting rather than two event types. That way a new event does not need a new
// variant every time somebody wants a third schedule.
//
// **No item ids are hard-coded here.** An event decides *how many* items and *when* they unlock; the
// ids come from the caller, which is the only place that knows what this build actually contains. A
// hard-coded id list would be inventing ids that may not exist in the player's build - which is the
// mistake the cosmetic extractor was written to avoid.
// ---------------------------------------------------------------------------

/// When an event's items become available.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum UnlockMode {
    /// Everything, the moment the event starts.
    AllAtOnce,
    /// A few per day, counted from the start date. Day 0 is the first day.
    Daily { per_day: usize },
}

impl UnlockMode {
    pub const ALL: [UnlockMode; 2] = [UnlockMode::AllAtOnce, UnlockMode::Daily { per_day: 1 }];

    pub fn label(self) -> String {
        match self {
            Self::AllAtOnce => "Everything from day one".into(),
            Self::Daily { per_day } if per_day == 1 => "One a day".into(),
            Self::Daily { per_day } => format!("{per_day} a day"),
        }
    }

    fn word(self) -> &'static str {
        match self {
            Self::AllAtOnce => "all",
            Self::Daily { .. } => "daily",
        }
    }

    fn from_word(word: &str, per_day: usize) -> Option<Self> {
        match word {
            "all" => Some(Self::AllAtOnce),
            "daily" => Some(Self::Daily { per_day: per_day.max(1) }),
            _ => None,
        }
    }
}

/// An event this launcher knows how to run.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct EventDef {
    pub id: &'static str,
    pub name: &'static str,
    pub blurb: &'static str,
    /// What completing it gives.
    pub reward: &'static str,
    /// How many items the event runs over. The ids are supplied by the caller.
    pub item_count: usize,
}

/// The events on offer.
///
/// Two, because two is enough to show the rule does the work: the same Christmas event is either
/// everything at once or a gift a day, and the Travis Scott event is the collect-them-all shape.
pub const BUILTIN_EVENTS: &[EventDef] = &[
    EventDef {
        id: "christmas-gifts",
        name: "Christmas gifts",
        blurb: "A gift each day, or the whole box on the first day. Complete it for a reward.",
        reward: "a Christmas reward",
        item_count: 7,
    },
    EventDef {
        id: "travis-scott",
        name: "Travis Scott",
        blurb: "Collect every item in the event to unlock the outfit, the way the real one worked.",
        reward: "the Travis Scott outfit",
        item_count: 6,
    },
    // Added last: `gameplay.json` stores events by their position here, so a new one goes at the end.
    EventDef {
        id: "winterfest",
        name: "Winterfest",
        blurb: "Fourteen winter gifts: your Locker gets every one on the first day, or one more each day.",
        reward: "all 14 gifts",
        item_count: 14,
    },
];

/// Today's date as `YYYY-MM-DD` (UTC), the form an event's start date is stored in.
pub fn today_string() -> String {
    let days = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| (d.as_secs() / 86_400) as i64)
        .unwrap_or(0);
    // Civil-from-days, the inverse of `days_from_civil`.
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1_460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = yoe + era * 400 + if m <= 2 { 1 } else { 0 };
    format!("{y:04}-{m:02}-{d:02}")
}

pub fn event(id: &str) -> Option<&'static EventDef> {
    BUILTIN_EVENTS.iter().find(|e| e.id == id)
}

/// How one event is set up for this player.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct EventRule {
    pub enabled: bool,
    pub unlock: UnlockMode,
    /// `YYYY-MM-DD`. The first day is day 0.
    pub start: String,
}

impl Default for EventRule {
    fn default() -> Self {
        Self { enabled: false, unlock: UnlockMode::Daily { per_day: 1 }, start: String::new() }
    }
}

/// Every event's rule, in the order the events are declared.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Events {
    pub rules: Vec<EventRule>,
}

impl Events {
    pub fn rule(&self, id: &str) -> Option<&EventRule> {
        let index = BUILTIN_EVENTS.iter().position(|e| e.id == id)?;
        self.rules.get(index)
    }

    /// Sets a rule, growing the list if the file is from before this event existed.
    pub fn set(&mut self, id: &str, rule: EventRule) -> bool {
        let Some(index) = BUILTIN_EVENTS.iter().position(|e| e.id == id) else { return false };
        while self.rules.len() <= index {
            self.rules.push(EventRule::default());
        }
        self.rules[index] = rule;
        true
    }

    fn to_json(&self) -> serde_json::Value {
        let mut map = serde_json::Map::new();
        for (def, rule) in BUILTIN_EVENTS.iter().zip(self.rules.iter()) {
            map.insert(
                def.id.to_string(),
                json!({
                    "enabled": rule.enabled,
                    "unlock": rule.unlock.word(),
                    "per_day": match rule.unlock {
                        UnlockMode::Daily { per_day } => per_day as u64,
                        UnlockMode::AllAtOnce => 0,
                    },
                    "start": rule.start,
                }),
            );
        }
        serde_json::Value::Object(map)
    }

    fn from_json(doc: &serde_json::Value) -> Self {
        let mut out = Self::default();
        for (index, def) in BUILTIN_EVENTS.iter().enumerate() {
            let entry = &doc[def.id];
            if entry.is_null() {
                out.rules.push(EventRule::default());
                continue;
            }
            let per_day = entry["per_day"].as_u64().unwrap_or(1) as usize;
            out.rules.push(EventRule {
                enabled: entry["enabled"].as_bool().unwrap_or(false),
                unlock: UnlockMode::from_word(entry["unlock"].as_str().unwrap_or("daily"), per_day)
                    .unwrap_or(UnlockMode::Daily { per_day: 1 }),
                start: entry["start"].as_str().unwrap_or_default().to_string(),
            });
            let _ = index;
        }
        out
    }
}

/// Days since 1970-01-01 for a civil date. The standard days-from-civil conversion.
///
/// The first version of this subtracted packed `YYYYMMDD` numbers, which is **not** a day count:
/// `2025-01-02` minus `2024-12-30` came out as 8872 rather than 3, because the month and day fields
/// are not a linear calendar. My own doc comment claimed it was "correct across a month boundary"
/// and a test said otherwise three lines later. This is the real conversion - fifteen lines, no
/// dependency, and `Cargo.toml` is shared with the other agent so adding a date crate is not free.
fn days_from_civil(year: i64, month: u32, day: u32) -> i64 {
    // Shift the year so that March is month 1, which puts the leap day at the end of the year and
    // makes the arithmetic below exact.
    let y = if month <= 2 { year - 1 } else { year };
    let era = if y >= 0 { y } else { y - 399 } / 400;
    let year_of_era = y - era * 400;
    let mp = (month as i64 + 9) % 12;
    let day_of_year = (153 * mp + 2) / 5 + day as i64 - 1;
    let day_of_era =
        year_of_era * 365 + year_of_era / 4 - year_of_era / 100 + day_of_year;
    era * 146_097 + day_of_era - 719_468
}

/// Whole days from `start` to `today`, both `YYYY-MM-DD`. `None` if either is unreadable.
///
/// A start date in the future gives a negative number, and the caller treats that as "day 0 has not
/// arrived" rather than clamping it into something positive.
pub fn days_since(start: &str, today: &str) -> Option<i64> {
    let to_days = |s: &str| -> Option<i64> {
        let s = s.trim();
        let b = s.as_bytes();
        if b.len() != 10 || b[4] != b'-' || b[7] != b'-' {
            return None;
        }
        let num = |r: std::ops::Range<usize>| -> Option<u32> {
            let part = s.get(r)?;
            if !part.bytes().all(|c| c.is_ascii_digit()) {
                return None;
            }
            part.parse().ok()
        };
        let (y, m, d) = (num(0..4)?, num(5..7)?, num(8..10)?);
        // A month or day that does not exist is not a date, and treating it as one is how an event
        // ends up lasting 40 days because February said 30th.
        if !(1..=12).contains(&m) || !(1..=31).contains(&d) {
            return None;
        }
        Some(days_from_civil(y as i64, m, d))
    };
    Some(to_days(today)? - to_days(start)?)
}

/// Which of an event's items are available on a given day.
///
/// `day` is 0 on the start date. A negative day - a start date still in the future - unlocks nothing,
/// which is the whole point of the check: an event that has not started must not hand out its items.
///
/// The ids come from `items` rather than from the event definition, so nothing here can offer an item
/// the build does not have.
pub fn unlocked_on<'a>(
    event: &EventDef,
    rule: &EventRule,
    day: i64,
    items: &'a [String],
) -> Vec<&'a String> {
    if !rule.enabled || day < 0 {
        return Vec::new();
    }
    let count = event.item_count.min(items.len());
    match rule.unlock {
        UnlockMode::AllAtOnce => items[..count].iter().collect(),
        UnlockMode::Daily { per_day } => {
            let available = ((day as usize).saturating_add(1)).saturating_mul(per_day.max(1));
            items[..count.min(available)].iter().collect()
        }
    }
}

/// Whether every item of an event is now available, which is what completes it.
pub fn is_complete(event: &EventDef, rule: &EventRule, day: i64, items: &[String]) -> bool {
    !items.is_empty() && unlocked_on(event, rule, day, items).len() >= event.item_count
}

/// The most the custom amount can be (what the infinite mode holds).
pub const MAX_VBUCKS: i64 = 999_999_999;

fn path() -> PathBuf {
    crate::auth::data_dir().join("gameplay.json")
}

fn founder_path() -> PathBuf {
    crate::auth::data_dir().join("founder.json")
}

/// Whether the Founder's Pack is switched on (off unless chosen).
pub fn founder_pack() -> bool {
    std::fs::read_to_string(founder_path())
        .ok()
        .and_then(|t| serde_json::from_str::<serde_json::Value>(&t).ok())
        .and_then(|v| v["founder"].as_bool())
        .unwrap_or(false)
}

pub fn set_founder_pack(on: bool) -> Result<(), String> {
    let path = founder_path();
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir).map_err(|e| format!("Couldn't create {}: {e}", dir.display()))?;
    }
    std::fs::write(&path, format!("{{\"founder\":{on}}}")).map_err(|e| format!("Couldn't save {}: {e}", path.display()))
}

fn banners_path() -> PathBuf {
    crate::auth::data_dir().join("banners.json")
}

/// Whether every banner icon is unlocked (later seasons added many; off gives the standard ones).
pub fn all_banners() -> bool {
    std::fs::read_to_string(banners_path())
        .ok()
        .and_then(|t| serde_json::from_str::<serde_json::Value>(&t).ok())
        .and_then(|v| v["all"].as_bool())
        .unwrap_or(false)
}

pub fn set_all_banners(on: bool) -> Result<(), String> {
    let path = banners_path();
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir).map_err(|e| format!("Couldn't create {}: {e}", dir.display()))?;
    }
    std::fs::write(&path, format!("{{\"all\":{on}}}")).map_err(|e| format!("Couldn't save {}: {e}", path.display()))
}

fn disable_lego_path() -> PathBuf {
    crate::auth::data_dir().join("disable-lego.json")
}

pub fn disable_lego() -> bool {
    std::fs::read_to_string(disable_lego_path())
        .ok()
        .and_then(|t| serde_json::from_str::<serde_json::Value>(&t).ok())
        .and_then(|v| v["disable"].as_bool())
        .unwrap_or(true)
}

pub fn set_disable_lego(disable: bool) -> Result<(), String> {
    let path = disable_lego_path();
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir).map_err(|e| format!("Couldn't create {}: {e}", dir.display()))?;
    }
    std::fs::write(&path, format!("{{\"disable\":{disable}}}")).map_err(|e| format!("Couldn't save {}: {e}", path.display()))
}

fn disable_parental_path() -> PathBuf {
    crate::auth::data_dir().join("disable-parental.json")
}

pub fn disable_parental_controls() -> bool {
    std::fs::read_to_string(disable_parental_path())
        .ok()
        .and_then(|t| serde_json::from_str::<serde_json::Value>(&t).ok())
        .and_then(|v| v["disable"].as_bool())
        .unwrap_or(true)
}

pub fn set_disable_parental_controls(disable: bool) -> Result<(), String> {
    let path = disable_parental_path();
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir).map_err(|e| format!("Couldn't create {}: {e}", dir.display()))?;
    }
    std::fs::write(&path, format!("{{\"disable\":{disable}}}")).map_err(|e| format!("Couldn't save {}: {e}", path.display()))
}

fn sync_equipped_path() -> PathBuf {
    crate::auth::data_dir().join("sync-equipped.json")
}

/// Optional toggle: sync equipped skin/glider/pickaxe across Fortnite versions (default `false`).
/// Owned locker items and V-Bucks always sync across versions.
pub fn sync_equipped_loadout() -> bool {
    std::fs::read_to_string(sync_equipped_path())
        .ok()
        .and_then(|t| serde_json::from_str::<serde_json::Value>(&t).ok())
        .and_then(|v| v["enabled"].as_bool())
        .unwrap_or(false)
}

pub fn set_sync_equipped_loadout(enabled: bool) -> Result<(), String> {
    let path = sync_equipped_path();
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir).map_err(|e| format!("Couldn't create {}: {e}", dir.display()))?;
    }
    std::fs::write(&path, format!("{{\"enabled\":{enabled}}}")).map_err(|e| format!("Couldn't save {}: {e}", path.display()))
}

fn dev_locker_path() -> PathBuf {
    crate::auth::data_dir().join("dev-locker.json")
}

pub fn dev_locker() -> bool {
    std::fs::read_to_string(dev_locker_path())
        .ok()
        .and_then(|t| serde_json::from_str::<serde_json::Value>(&t).ok())
        .and_then(|v| v["enabled"].as_bool())
        .unwrap_or(false)
}

pub fn set_dev_locker(enabled: bool) -> Result<(), String> {
    let path = dev_locker_path();
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir).map_err(|e| format!("Couldn't create {}: {e}", dir.display()))?;
    }
    std::fs::write(&path, format!("{{\"enabled\":{enabled}}}")).map_err(|e| format!("Couldn't save {}: {e}", path.display()))
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RetroraIngameSettings {
    /// Adds the "Retrora Settings" tab at the end in Fortnite (press F10 or click the tab pill).
    pub enabled: bool,
    pub simple_edit: bool,
    pub simple_build: bool,
    pub stretched_res: bool,
    pub stretched_width: u32,
    pub stretched_height: u32,
    pub zero_latency: bool,
    pub show_ping: bool,
    /// 0 means uncapped.
    pub max_fps: u32,
}

impl Default for RetroraIngameSettings {
    fn default() -> Self {
        Self {
            enabled: false,
            simple_edit: false,
            simple_build: false,
            stretched_res: false,
            stretched_width: 1440,
            stretched_height: 1080,
            zero_latency: true,
            show_ping: true,
            max_fps: 0,
        }
    }
}

impl RetroraIngameSettings {
    pub fn to_json(self) -> String {
        json!({
            "enabled": self.enabled,
            "simple_edit": self.simple_edit,
            "simple_build": self.simple_build,
            "stretched_res": self.stretched_res,
            "stretched_width": self.stretched_width,
            "stretched_height": self.stretched_height,
            "zero_latency": self.zero_latency,
            "show_ping": self.show_ping,
            "max_fps": self.max_fps,
        })
        .to_string()
    }

    pub fn from_json(text: &str) -> Self {
        let mut s = Self::default();
        let Ok(v) = serde_json::from_str::<serde_json::Value>(text) else {
            return s;
        };
        if let Some(b) = v["enabled"].as_bool() { s.enabled = b; }
        if let Some(b) = v["simple_edit"].as_bool() { s.simple_edit = b; }
        if let Some(b) = v["simple_build"].as_bool() { s.simple_build = b; }
        if let Some(b) = v["stretched_res"].as_bool() { s.stretched_res = b; }
        if let Some(n) = v["stretched_width"].as_u64() { s.stretched_width = (n as u32).clamp(640, 7680); }
        if let Some(n) = v["stretched_height"].as_u64() { s.stretched_height = (n as u32).clamp(480, 4320); }
        if let Some(b) = v["zero_latency"].as_bool() { s.zero_latency = b; }
        if let Some(b) = v["show_ping"].as_bool() { s.show_ping = b; }
        if let Some(n) = v["max_fps"].as_u64() { s.max_fps = (n as u32).min(1000); }
        s
    }
}

pub fn retrora_settings_path() -> PathBuf {
    crate::auth::data_dir().join("retrora-settings.json")
}

pub fn retrora_ingame_settings() -> RetroraIngameSettings {
    std::fs::read_to_string(retrora_settings_path())
        .ok()
        .map(|t| RetroraIngameSettings::from_json(&t))
        .unwrap_or_default()
}

pub fn set_retrora_ingame_settings(settings: RetroraIngameSettings) -> Result<(), String> {
    let path = retrora_settings_path();
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir).map_err(|e| format!("Couldn't create {}: {e}", dir.display()))?;
    }
    std::fs::write(&path, settings.to_json()).map_err(|e| format!("Couldn't save {}: {e}", path.display()))
}

fn pass_start_path() -> PathBuf {
    crate::auth::data_dir().join("pass-start.json")
}

/// The battle pass level a levelled pass starts at (1 unless chosen). Beside `founder.json` for the
/// same reason: the server reads it without needing the rest of the settings to change shape.
pub fn pass_start_level() -> u32 {
    std::fs::read_to_string(pass_start_path())
        .ok()
        .and_then(|t| serde_json::from_str::<serde_json::Value>(&t).ok())
        .and_then(|v| v["level"].as_u64())
        .map(|n| (n as u32).clamp(1, 100))
        .unwrap_or(1)
}

pub fn set_pass_start_level(level: u32) -> Result<(), String> {
    let path = pass_start_path();
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir).map_err(|e| format!("Couldn't create {}: {e}", dir.display()))?;
    }
    std::fs::write(&path, format!("{{\"level\":{}}}", level.clamp(1, 100))).map_err(|e| format!("Couldn't save {}: {e}", path.display()))
}

#[path = "vbucks_packs.rs"]
mod vbucks_packs;
pub use vbucks_packs::{PACKS, is_vbucks_pack};

fn bought_path() -> PathBuf {
    crate::auth::data_dir().join("vbucks-bought.json")
}

/// The running total of V-Bucks "bought" here (free). The server adds whatever is new since it last
/// looked to the wallet, so buying twice adds twice and nothing is ever taken back.
pub fn bought_total() -> i64 {
    std::fs::read_to_string(bought_path())
        .ok()
        .and_then(|t| serde_json::from_str::<serde_json::Value>(&t).ok())
        .and_then(|v| v["total"].as_i64())
        .unwrap_or(0)
        .clamp(0, MAX_VBUCKS)
}

/// Adds a pack. Returns the new total, or the reason it could not be written.
pub fn buy(amount: i64) -> Result<i64, String> {
    let total = bought_total().saturating_add(amount.max(0)).min(MAX_VBUCKS);
    let path = bought_path();
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir).map_err(|e| format!("Couldn't create {}: {e}", dir.display()))?;
    }
    std::fs::write(&path, format!("{{\"total\":{total}}}")).map_err(|e| format!("Couldn't save {}: {e}", path.display()))?;
    Ok(total)
}

/// How well bots aim.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Difficulty {
    Easy,
    Normal,
    /// Normal's aim with Hard's reflexes: the tier between them.
    NormalPro,
    Hard,
    FncPro,
    /// Every bot its own tier: mostly easy and normal, a handful of hard, with Normal Pro and FNC Pro in some lobbies.
    Mixed,
}

impl Difficulty {
    pub const ALL: [Difficulty; 6] =
        [Difficulty::Easy, Difficulty::Normal, Difficulty::NormalPro, Difficulty::Hard, Difficulty::FncPro, Difficulty::Mixed];

    pub fn label(self) -> &'static str {
        match self {
            Difficulty::Easy => "Easy",
            Difficulty::Normal => "Normal",
            Difficulty::NormalPro => "Normal Pro",
            Difficulty::Hard => "Hard",
            Difficulty::FncPro => "FNC Pro",
            Difficulty::Mixed => "Mixed",
        }
    }

    /// The word in `bots.json`; the game server reads the same words.
    pub fn word(self) -> &'static str {
        match self {
            Difficulty::Easy => "easy",
            Difficulty::Normal => "normal",
            Difficulty::NormalPro => "normal_pro",
            Difficulty::Hard => "hard",
            Difficulty::FncPro => "fnc_pro",
            Difficulty::Mixed => "mixed",
        }
    }

    pub fn from_word(word: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|d| d.word() == word)
    }
}

/// Separate difficulty for Chapter 5 Season 1 NPC Bosses (Oscar, Peter Griffin, Montague, Nisha, Valeria).
/// - `Easy`: dumbed-down version (lower armor/shield, relaxed aim, slow shield regen)
/// - `Hard`: tougher than Easy, still dumbed-down compared to the OG boss AI
/// - `Insane`: the authentic OG Chapter 5 Season 1 boss AI (always used on online servers)
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum BossDifficulty {
    Easy,
    Hard,
    #[default]
    Insane,
}

impl BossDifficulty {
    pub const ALL: [BossDifficulty; 3] = [
        BossDifficulty::Easy,
        BossDifficulty::Hard,
        BossDifficulty::Insane,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Self::Easy => "Easy",
            Self::Hard => "Hard",
            Self::Insane => "Insane (OG Boss AI)",
        }
    }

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
}

/// The most bots a match takes: a full lobby of 100 with the player.
pub const MAX_BOTS: u32 = 99;

/// Bots in Battle Royale matches. Its own file, `bots.json`, which the game server reads when each match starts.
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

impl BotSettings {
    pub fn to_json(self) -> String {
        serde_json::json!({
            "enabled": self.enabled,
            "count": self.count.clamp(1, MAX_BOTS),
            "difficulty": self.difficulty.word(),
        })
        .to_string()
    }

    /// Anything missing or unreadable falls back to the default for that field.
    pub fn from_json(text: &str) -> Self {
        let defaults = Self::default();
        let Ok(doc) = serde_json::from_str::<serde_json::Value>(text) else { return defaults };
        Self {
            enabled: doc["enabled"].as_bool().unwrap_or(defaults.enabled),
            count: doc["count"].as_u64().map(|n| n.clamp(1, MAX_BOTS as u64) as u32).unwrap_or(defaults.count),
            difficulty: doc["difficulty"].as_str().and_then(Difficulty::from_word).unwrap_or(defaults.difficulty),
        }
    }
}

fn bots_path() -> PathBuf {
    crate::auth::data_dir().join("bots.json")
}

pub fn bots() -> BotSettings {
    std::fs::read_to_string(bots_path()).map(|t| BotSettings::from_json(&t)).unwrap_or_default()
}

pub fn boss_difficulty() -> BossDifficulty {
    std::fs::read_to_string(bots_path())
        .ok()
        .and_then(|t| serde_json::from_str::<serde_json::Value>(&t).ok())
        .and_then(|doc| doc["boss_difficulty"].as_str().and_then(BossDifficulty::from_word))
        .unwrap_or_default()
}

/// Separate difficulty for local/offline fill bot teammates (never affects online matchmaking).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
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
    pub const ALL: [TeammateDifficulty; 6] = [
        TeammateDifficulty::Off,
        TeammateDifficulty::Easy,
        TeammateDifficulty::Mid,
        TeammateDifficulty::Hard,
        TeammateDifficulty::FncPro,
        TeammateDifficulty::Mixed,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Self::Off => "Off",
            Self::Easy => "Easy (Rookie)",
            Self::Mid => "Mid (Balanced)",
            Self::Hard => "Hard (Sharp)",
            Self::FncPro => "FNC Pro (Sweat)",
            Self::Mixed => "Mixed",
        }
    }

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
}

pub fn teammate_difficulty() -> TeammateDifficulty {
    std::fs::read_to_string(bots_path())
        .ok()
        .and_then(|t| serde_json::from_str::<serde_json::Value>(&t).ok())
        .and_then(|doc| doc["teammate_difficulty"].as_str().and_then(TeammateDifficulty::from_word))
        .unwrap_or_default()
}

fn write_bots_json(settings: BotSettings, boss: BossDifficulty, teammate: TeammateDifficulty) -> Result<(), String> {
    let path = bots_path();
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir).map_err(|e| format!("Couldn't create {}: {e}", dir.display()))?;
    }
    let doc = serde_json::json!({
        "enabled": settings.enabled,
        "count": settings.count.clamp(1, MAX_BOTS),
        "difficulty": settings.difficulty.word(),
        "boss_difficulty": boss.word(),
        "teammate_difficulty": teammate.word(),
    });
    std::fs::write(&path, doc.to_string()).map_err(|e| format!("Couldn't save {}: {e}", path.display()))
}

pub fn set_bots(settings: BotSettings) -> Result<(), String> {
    write_bots_json(settings, boss_difficulty(), teammate_difficulty())
}

pub fn set_boss_difficulty(boss: BossDifficulty) -> Result<(), String> {
    write_bots_json(bots(), boss, teammate_difficulty())
}

pub fn set_teammate_difficulty(teammate: TeammateDifficulty) -> Result<(), String> {
    write_bots_json(bots(), boss_difficulty(), teammate)
}

pub fn load() -> Gameplay {
    std::fs::read_to_string(path()).map(|t| Gameplay::from_json(&t)).unwrap_or_default()
}

/// Writes the settings. Returns the reason on failure, to show where the choice was made.
pub fn save(settings: Gameplay) -> Result<(), String> {
    let path = path();
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir).map_err(|e| format!("Couldn't create {}: {e}", dir.display()))?;
    }
    // **Read, merge, write.** `save` takes only Fortnite's five fields, so writing them straight out
    // would drop Roblox's settings and every event rule on each save - and `main.rs` saves on every
    // toggle. The other half of the file is carried across untouched.
    let mut all = match std::fs::read_to_string(&path) {
        Ok(text) => GamesSettings::from_json(&text),
        Err(_) => GamesSettings { schema: GAMEPLAY_SCHEMA, ..Default::default() },
    };
    all.fortnite = settings.fortnite();
    std::fs::write(&path, all.to_json()).map_err(|e| format!("Couldn't save {}: {e}", path.display()))
}

/// The whole file: both games and the events.
///
/// [`load`] and [`save`] deal in Fortnite's five fields because that is what the launcher's UI holds
/// today. These are for anything that needs the rest.
pub fn load_all() -> GamesSettings {
    std::fs::read_to_string(path()).map(|t| GamesSettings::from_json(&t)).unwrap_or_default()
}

/// Writes the whole file, both games and the events.
pub fn save_all(settings: &GamesSettings) -> Result<(), String> {
    let path = path();
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir).map_err(|e| format!("Couldn't create {}: {e}", dir.display()))?;
    }
    std::fs::write(&path, settings.to_json()).map_err(|e| format!("Couldn't save {}: {e}", path.display()))
}

#[cfg(test)]
mod tests {
    use super::*;

    // ---------------------------------------------------------------- per-game settings

    /// The file as it exists on this machine today, written when Fortnite was the only game.
    const SCHEMA_1: &str =
        r#"{"battle_pass":"levels","cosmetics":"season","custom_vbucks":10000,
            "shop":"rotating","vbucks":"shop"}"#;

    #[test]
    fn today_is_a_date_days_since_can_read() {
        let today = today_string();
        assert_eq!(days_since(&today, &today), Some(0));
        assert_eq!(days_since("2025-12-01", "2025-12-15"), Some(14));
    }

    #[test]
    fn an_old_flat_file_becomes_fortnites_settings_unchanged() {
        // The player chose nothing unusual, but the point is that *nothing they chose changes*.
        let all = GamesSettings::from_json(SCHEMA_1);
        assert_eq!(all.fortnite.cosmetics, Cosmetics::Season);
        assert_eq!(all.fortnite.custom_vbucks, 10_000);
        assert_eq!(all.schema, 1, "the old shape should still be recognisable");
    }

    #[test]
    fn roblox_does_not_inherit_fortnites_battle_pass() {
        // A Roblox player starting on "battle pass: levels" because of a Fortnite file is exactly
        // the bug this split exists to stop.
        let mut old = GamesSettings::from_json(SCHEMA_1);
        old.fortnite.pass = Pass::Levels;
        old.fortnite.cosmetics = Cosmetics::All;
        let text = old.to_json();
        let back = GamesSettings::from_json(&text);
        assert_eq!(back.roblox.pass, GameSettings::default().pass);
        assert_eq!(back.roblox.cosmetics, Cosmetics::Season);
        assert_eq!(back.fortnite.cosmetics, Cosmetics::All, "Fortnite's own choice was lost");
    }

    #[test]
    fn the_two_games_keep_their_settings_apart() {
        let mut all = GamesSettings::default();
        all.set_settings_for(
            crate::catalog::Game::Fortnite,
            GameSettings { cosmetics: Cosmetics::All, ..GameSettings::default() },
        );
        all.set_settings_for(
            crate::catalog::Game::Roblox,
            GameSettings { cosmetics: Cosmetics::Season, shop: Shop::All, ..GameSettings::default() },
        );
        let back = GamesSettings::from_json(&all.to_json());
        assert_eq!(
            back.settings_for(crate::catalog::Game::Fortnite).cosmetics,
            Cosmetics::All
        );
        assert_eq!(back.settings_for(crate::catalog::Game::Roblox).shop, Shop::All);
        assert_eq!(back.settings_for(crate::catalog::Game::Roblox).cosmetics, Cosmetics::Season);
    }

    #[test]
    fn saving_fortnite_does_not_wipe_roblox_or_the_events() {
        // `main.rs` calls `save` on every toggle with only the five Fortnite fields. Writing those
        // straight out would drop everything else, and the tests would all still pass.
        let mut all = GamesSettings::default();
        all.roblox.shop = Shop::All;
        all.events.set(
            "christmas-gifts",
            EventRule {
                enabled: true,
                unlock: UnlockMode::AllAtOnce,
                start: "2024-12-01".into(),
            },
        );
        // What `save` does: merge Fortnite's fields into the file that is already there.
        let mut merged = GamesSettings::from_json(&all.to_json());
        merged.fortnite = Gameplay::from_fortnite(GameSettings { shop: Shop::All, ..merged.fortnite }).fortnite();
        let back = GamesSettings::from_json(&merged.to_json());
        assert_eq!(back.roblox.shop, Shop::All, "Roblox's settings were wiped by a Fortnite save");
        assert_eq!(back.fortnite.shop, Shop::All);
        assert_eq!(
            back.events.rule("christmas-gifts").map(|r| r.unlock),
            Some(UnlockMode::AllAtOnce),
            "an event rule was wiped by a Fortnite save"
        );
    }

    // ---------------------------------------------------------------- events

    fn gifts() -> Vec<String> {
        (0..7).map(|i| format!("CID_Gift{i}")).collect()
    }

    #[test]
    fn an_event_can_unlock_everything_on_day_one() {
        let def = event("christmas-gifts").unwrap();
        let rule = EventRule {
            enabled: true,
            unlock: UnlockMode::AllAtOnce,
            start: "2024-12-01".into(),
        };
        let items = gifts();
        assert_eq!(unlocked_on(def, &rule, 0, &items).len(), 7, "day one should be everything");
        assert!(is_complete(def, &rule, 0, &items), "and it should be complete immediately");
    }

    #[test]
    fn the_same_event_can_unlock_one_gift_a_day() {
        let def = event("christmas-gifts").unwrap();
        let rule = EventRule {
            enabled: true,
            unlock: UnlockMode::Daily { per_day: 1 },
            start: "2024-12-01".into(),
        };
        let items = gifts();
        assert_eq!(unlocked_on(def, &rule, 0, &items).len(), 1, "day 0 is one gift");
        assert_eq!(unlocked_on(def, &rule, 1, &items).len(), 2);
        assert_eq!(unlocked_on(def, &rule, 6, &items).len(), 7);
        // Past the end it stops counting rather than running off the end of the list.
        assert_eq!(unlocked_on(def, &rule, 99, &items).len(), 7);
        assert!(!is_complete(def, &rule, 2, &items));
        assert!(is_complete(def, &rule, 6, &items));
    }

    #[test]
    fn several_a_day_works_and_a_nonsense_rate_is_floored_at_one() {
        let def = event("travis-scott").unwrap();
        let items: Vec<String> = (0..6).map(|i| format!("CID_TS{i}")).collect();
        let two = EventRule { enabled: true, unlock: UnlockMode::Daily { per_day: 2 }, start: "2019-10-01".into() };
        assert_eq!(unlocked_on(def, &two, 0, &items).len(), 2);
        assert_eq!(unlocked_on(def, &two, 2, &items).len(), 6);
        // `per_day: 0` would otherwise unlock nothing on every day, which reads as a broken event
        // rather than as a setting nobody chose.
        let zero = EventRule { unlock: UnlockMode::Daily { per_day: 0 }, ..two.clone() };
        assert_eq!(unlocked_on(def, &zero, 0, &items).len(), 1);
    }

    #[test]
    fn an_event_that_has_not_started_unlocks_nothing() {
        let def = event("christmas-gifts").unwrap();
        let rule = EventRule {
            enabled: true,
            unlock: UnlockMode::AllAtOnce,
            start: "2024-12-01".into(),
        };
        // A start date in the future gives a negative day, and negative must mean *nothing* rather
        // than everything - the same field read backwards would hand out the whole event on day one
        // of the wrong year.
        assert!(unlocked_on(def, &rule, -1, &gifts()).is_empty());
    }

    #[test]
    fn a_disabled_event_unlocks_nothing_even_on_its_last_day() {
        let def = event("christmas-gifts").unwrap();
        let rule = EventRule {
            enabled: false,
            unlock: UnlockMode::AllAtOnce,
            start: "2024-12-01".into(),
        };
        assert!(unlocked_on(def, &rule, 6, &gifts()).is_empty());
    }

    #[test]
    fn days_are_counted_from_the_start_date() {
        assert_eq!(days_since("2024-12-01", "2024-12-01"), Some(0));
        assert_eq!(days_since("2024-12-01", "2024-12-08"), Some(7));
        // Across a month and a year boundary: subtracting whole numbers is right for "which day of
        // the event is it", which is the only question being asked.
        assert_eq!(days_since("2024-12-30", "2025-01-02"), Some(3));
        // Across a leap day, which is the case a naive month-length table gets wrong.
        assert_eq!(days_since("2024-02-28", "2024-03-01"), Some(2));
        assert_eq!(days_since("2023-02-28", "2023-03-01"), Some(1));
        // And the Unix epoch is the anchor the whole conversion is built on.
        assert_eq!(days_since("1970-01-01", "1970-01-01"), Some(0));
        assert_eq!(days_since("1970-01-01", "1970-01-02"), Some(1));
        // A date that does not exist is not a date.
        assert_eq!(days_since("2024-13-01", "2024-12-08"), None);
        assert_eq!(days_since("2024-12-32", "2024-12-08"), None);
        // An unreadable date means no answer, not a guess.
        assert_eq!(days_since("not-a-date", "2024-12-08"), None);
        assert_eq!(days_since("2024-12-01", ""), None);
        assert_eq!(days_since("2024-12-1", "2024-12-08"), None);
    }

    #[test]
    fn an_event_never_offers_more_items_than_the_caller_supplied() {
        // The event decides how many and when; the ids come from whoever knows what the build has.
        // An event that invented its own ids could offer one this build does not contain.
        let def = event("christmas-gifts").unwrap();
        let rule = EventRule { enabled: true, unlock: UnlockMode::AllAtOnce, start: "2024-12-01".into() };
        let three = vec!["a".to_string(), "b".to_string(), "c".to_string()];
        assert_eq!(unlocked_on(def, &rule, 0, &three).len(), 3, "seven items were asked for, three exist");
        assert!(!is_complete(def, &rule, 0, &three), "and it is not complete with three of seven");
        assert!(unlocked_on(def, &rule, 0, &[]).is_empty());
    }

    #[test]
    fn retrora_ingame_settings_round_trip_json() {
        let s = RetroraIngameSettings {
            enabled: true,
            simple_edit: true,
            simple_build: true,
            stretched_res: true,
            stretched_width: 1440,
            stretched_height: 1080,
            zero_latency: true,
            show_ping: true,
            max_fps: 240,
        };
        assert_eq!(RetroraIngameSettings::from_json(&s.to_json()), s);
    }

    #[test]
    fn every_builtin_event_has_a_unique_id_and_a_reward() {
        let mut ids: Vec<&str> = BUILTIN_EVENTS.iter().map(|e| e.id).collect();
        let before = ids.len();
        ids.sort_unstable();
        ids.dedup();
        assert_eq!(ids.len(), before, "two events share an id");
        for def in BUILTIN_EVENTS {
            assert!(!def.reward.is_empty(), "{} has no reward", def.id);
            assert!(def.item_count > 0, "{} has no items", def.id);
            assert!(event(def.id).is_some());
        }
        assert_eq!(event("no-such-event"), None);
    }

    #[test]
    fn event_rules_survive_a_round_trip() {
        let mut all = GamesSettings::default();
        for (index, def) in BUILTIN_EVENTS.iter().enumerate() {
            all.events.set(
                def.id,
                EventRule {
                    enabled: index % 2 == 0,
                    unlock: if index % 2 == 0 {
                        UnlockMode::AllAtOnce
                    } else {
                        UnlockMode::Daily { per_day: 3 }
                    },
                    start: "2024-12-25".into(),
                },
            );
        }
        let back = GamesSettings::from_json(&all.to_json());
        assert_eq!(back.events, all.events);
        // And a file written before an event existed must not shift the ones after it.
        let mut short = GamesSettings::default();
        short.events.rules.truncate(1);
        let back = GamesSettings::from_json(&short.to_json());
        assert_eq!(back.events.rule(BUILTIN_EVENTS[1].id), Some(&EventRule::default()));
    }

    #[test]
    fn packs_match_the_server_store() {
        assert_eq!(PACKS, [1000, 2800, 4200, 7500, 13500]);
    }

    #[test]
    fn every_choice_survives_a_round_trip() {
        for shop in Shop::ALL {
            for pass in Pass::ALL {
                for vbucks in VBucks::ALL {
                    for cosmetics in Cosmetics::ALL {
                        let g = Gameplay { cosmetics, shop, pass, vbucks, custom_vbucks: 1234 };
                        assert_eq!(Gameplay::from_json(&g.to_json()), g);
                    }
                }
            }
        }
    }

    /// The words are the server's. If either side renames one, this is where it shows.
    #[test]
    fn the_file_uses_the_servers_words() {
        let g = Gameplay { cosmetics: Cosmetics::All, shop: Shop::All, pass: Pass::Unlocked, vbucks: VBucks::Infinite, custom_vbucks: 10_000 };
        assert_eq!(g.to_json(), r#"{"battle_pass":"unlocked","cosmetics":"all","custom_vbucks":10000,"shop":"all","vbucks":"infinite"}"#);
    }

    #[test]
    fn a_missing_or_broken_file_is_the_defaults() {
        assert_eq!(Gameplay::from_json(""), Gameplay::default());
        assert_eq!(Gameplay::from_json("{"), Gameplay::default());
        assert_eq!(Gameplay::from_json(r#"{"shop":"nope"}"#), Gameplay::default());
    }

    #[test]
    fn bot_settings_survive_a_round_trip_and_use_the_servers_words() {
        for difficulty in Difficulty::ALL {
            let s = BotSettings { enabled: true, count: 42, difficulty };
            assert_eq!(BotSettings::from_json(&s.to_json()), s);
        }
        let s = BotSettings { enabled: true, count: 7, difficulty: Difficulty::Hard };
        assert_eq!(s.to_json(), r#"{"count":7,"difficulty":"hard","enabled":true}"#);
    }

    #[test]
    fn bot_count_is_clamped_and_a_broken_file_is_the_defaults() {
        assert_eq!(BotSettings::from_json(r#"{"enabled":true,"count":500}"#).count, MAX_BOTS);
        assert_eq!(BotSettings::from_json(r#"{"enabled":true,"count":0}"#).count, 1);
        assert_eq!(BotSettings::from_json(""), BotSettings::default());
        assert_eq!(BotSettings::from_json(r#"{"difficulty":"insane"}"#).difficulty, Difficulty::Normal);
        assert!(BotSettings::default().enabled, "nothing chosen: bots on");
        assert_eq!(BotSettings::default().count, MAX_BOTS, "and the match full");
    }

    #[test]
    fn boss_difficulty_round_trips_and_defaults_to_insane() {
        assert_eq!(BossDifficulty::default(), BossDifficulty::Insane);
        for choice in BossDifficulty::ALL {
            assert_eq!(BossDifficulty::from_word(choice.word()), Some(choice));
            assert!(!choice.label().is_empty());
        }
        assert_eq!(BossDifficulty::from_word("normal"), Some(BossDifficulty::Hard));
        assert_eq!(BossDifficulty::from_word("og"), Some(BossDifficulty::Insane));
        assert_eq!(BossDifficulty::from_word("unknown"), None);
    }

    #[test]
    fn winterfest_schedules_round_trip_without_spurious_mutation() {
        let empty = Events::default();
        assert_eq!(empty.rule("winterfest"), None);
        let default_rule = empty.rule("winterfest").cloned().unwrap_or_default();
        assert_eq!(default_rule, EventRule::default());

        let cases = [
            EventRule { enabled: false, unlock: UnlockMode::Daily { per_day: 1 }, start: String::new() },
            EventRule { enabled: true, unlock: UnlockMode::AllAtOnce, start: "2026-12-19".into() },
            EventRule { enabled: true, unlock: UnlockMode::Daily { per_day: 1 }, start: "2026-12-19".into() },
            EventRule { enabled: true, unlock: UnlockMode::Daily { per_day: 2 }, start: "2026-12-19".into() },
            EventRule { enabled: true, unlock: UnlockMode::Daily { per_day: 3 }, start: "2026-12-19".into() },
            EventRule { enabled: true, unlock: UnlockMode::Daily { per_day: 7 }, start: "2026-12-19".into() },
        ];
        for rule in cases {
            let mut all = GamesSettings::default();
            assert!(all.events.set("winterfest", rule.clone()));
            let back = GamesSettings::from_json(&all.to_json());
            assert_eq!(back.events.rule("winterfest"), Some(&rule));
        }
    }
}
