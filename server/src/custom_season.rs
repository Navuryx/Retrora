//! Custom season manifest loader & validator for Retrora `v1.0.15+`.
//!
//! Lets server operators describe a full custom season (mirrors, Battle Pass, shop rotation,
//! discovery playlists, bot/boss AI presets, and live events) in a single `custom-season.json`
//! file without recompiling. Invalid or missing manifests always fail closed back to stock.

use serde::{Deserialize, Serialize};
use std::path::Path;

pub const SUPPORTED_FORMAT: u32 = 1;
pub const FILE_NAME: &str = "custom-season.json";

/// Loads and validates `custom-season.json` from `data_dir`, returning `None` on missing or invalid files.
pub fn active(data_dir: &Path) -> Option<CustomSeason> {
    CustomSeason::load(&data_dir.join(FILE_NAME)).ok()
}

/// Validates and atomically writes `custom-season.json` inside `data_dir`.
pub fn save(data_dir: &Path, raw: &str) -> Result<CustomSeason, String> {
    let season = CustomSeason::from_json(raw)?;
    let pretty = serde_json::to_string_pretty(&season).map_err(|e| format!("Could not serialize season: {e}"))?;
    let dest = data_dir.join(FILE_NAME);
    let tmp = data_dir.join(format!(".custom-season-{}.tmp", std::process::id()));
    std::fs::write(&tmp, pretty).map_err(|e| format!("Could not write temp season file: {e}"))?;
    std::fs::rename(&tmp, &dest).map_err(|e| {
        let _ = std::fs::remove_file(&tmp);
        format!("Could not activate season file: {e}")
    })?;
    Ok(season)
}

/// Removes `custom-season.json`, reverting the server to stock season content.
pub fn clear(data_dir: &Path) -> Result<(), String> {
    let dest = data_dir.join(FILE_NAME);
    if dest.exists() {
        std::fs::remove_file(&dest).map_err(|e| format!("Could not remove season file: {e}"))?;
    }
    Ok(())
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct CustomSeason {
    pub format: u32,
    pub season_id: String,
    pub version: String,
    pub display_name: String,
    #[serde(default)]
    pub tagline: String,
    pub base_build: String,
    pub start_date: String,
    pub end_date: String,
    #[serde(default)]
    pub creator_codes: Vec<String>,
    #[serde(default)]
    pub mirrors: Vec<MirrorPack>,
    #[serde(default)]
    pub battle_pass: BattlePassConfig,
    #[serde(default)]
    pub shop: ShopConfig,
    #[serde(default)]
    pub modes: Vec<ModeConfig>,
    #[serde(default)]
    pub ai: AiConfig,
    #[serde(default)]
    pub live_events: Vec<LiveEventConfig>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct MirrorPack {
    pub id: String,
    pub kind: String,
    pub url: String,
    pub sha256: String,
    pub build: String,
    #[serde(default = "default_platform")]
    pub platform: String,
    #[serde(default)]
    pub required: bool,
}

fn default_platform() -> String {
    "windows".into()
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Default)]
pub struct BattlePassConfig {
    #[serde(default = "default_max_tier")]
    pub max_tier: u32,
    #[serde(default = "default_xp_per_level")]
    pub xp_per_level: u32,
    #[serde(default = "default_crew_price")]
    pub crew_price_vbucks: i64,
    #[serde(default)]
    pub rewards: Vec<PassReward>,
}

fn default_max_tier() -> u32 {
    100
}
fn default_xp_per_level() -> u32 {
    80_000
}
fn default_crew_price() -> i64 {
    1_199
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PassReward {
    pub tier: u32,
    pub template: String,
    #[serde(default)]
    pub label: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Default)]
pub struct ShopConfig {
    #[serde(default = "default_rotation")]
    pub rotation_mode: String,
    #[serde(default)]
    pub featured: Vec<ShopOffer>,
    #[serde(default)]
    pub daily: Vec<ShopOffer>,
}

fn default_rotation() -> String {
    "rotating".into()
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ShopOffer {
    pub offer_id: String,
    pub template: String,
    pub price_vbucks: i64,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ModeConfig {
    pub playlist: String,
    pub title: String,
    pub max_players: u32,
    pub team_size: u32,
    #[serde(default = "default_true")]
    pub enabled: bool,
}

fn default_true() -> bool {
    true
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct AiConfig {
    #[serde(default = "default_boss")]
    pub boss_difficulty: String,
    #[serde(default = "default_bot_mode")]
    pub bot_mode: String,
    #[serde(default = "default_fnc_pro_pct")]
    pub fnc_pro_chance_percent: u32,
    #[serde(default = "default_fill_players")]
    pub fill_to_players: u32,
}

impl Default for AiConfig {
    fn default() -> Self {
        Self {
            boss_difficulty: default_boss(),
            bot_mode: default_bot_mode(),
            fnc_pro_chance_percent: default_fnc_pro_pct(),
            fill_to_players: default_fill_players(),
        }
    }
}

fn default_boss() -> String {
    "insane".into()
}
fn default_bot_mode() -> String {
    "mixed".into()
}
fn default_fnc_pro_pct() -> u32 {
    3
}
fn default_fill_players() -> u32 {
    100
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct LiveEventConfig {
    pub id: String,
    pub title: String,
    pub at_utc: String,
    #[serde(default)]
    pub skybox: String,
    #[serde(default)]
    pub map_phase: String,
}

fn is_valid_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 64
        && id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.'))
}

fn is_valid_date(date: &str) -> bool {
    let bytes = date.as_bytes();
    bytes.len() == 10
        && bytes[4] == b'-'
        && bytes[7] == b'-'
        && bytes
            .iter()
            .enumerate()
            .all(|(i, b)| i == 4 || i == 7 || b.is_ascii_digit())
}

fn is_valid_sha256(hash: &str) -> bool {
    hash.len() == 64 && hash.bytes().all(|b| b.is_ascii_hexdigit())
}

fn is_safe_https_mirror(url: &str) -> bool {
    let Some(rest) = url.strip_prefix("https://") else {
        return false;
    };
    if rest.is_empty() || rest.contains('@') || rest.contains("..") || rest.contains('\\') {
        return false;
    }
    let host = rest.split('/').next().unwrap_or("");
    !host.is_empty() && !host.contains(' ')
}

impl CustomSeason {
    pub fn from_json(raw: &str) -> Result<Self, String> {
        let season: Self = serde_json::from_str(raw).map_err(|e| format!("Invalid custom season JSON: {e}"))?;
        season.validate()?;
        Ok(season)
    }

    pub fn load(path: &Path) -> Result<Self, String> {
        let raw = std::fs::read_to_string(path).map_err(|e| format!("Could not read {}: {e}", path.display()))?;
        Self::from_json(&raw)
    }

    pub fn validate(&self) -> Result<(), String> {
        if self.format != SUPPORTED_FORMAT {
            return Err(format!("Unsupported custom season format {} (expected {SUPPORTED_FORMAT}).", self.format));
        }
        if !is_valid_id(&self.season_id) {
            return Err("season_id must be 1-64 characters of letters, digits, '-', '_', or '.'.".into());
        }
        if self.display_name.trim().is_empty() || self.display_name.chars().count() > 64 {
            return Err("display_name must be 1-64 characters.".into());
        }
        if !matches!(self.base_build.as_str(), "1.8.1" | "28.01") {
            return Err(format!("Unsupported base_build '{}' (expected '1.8.1' or '28.01').", self.base_build));
        }
        if !is_valid_date(&self.start_date) || !is_valid_date(&self.end_date) {
            return Err("start_date and end_date must use YYYY-MM-DD.".into());
        }
        if self.end_date < self.start_date {
            return Err("end_date cannot be earlier than start_date.".into());
        }
        for mirror in &self.mirrors {
            if !is_valid_id(&mirror.id) {
                return Err(format!("Mirror id '{}' is invalid.", mirror.id));
            }
            if !is_safe_https_mirror(&mirror.url) {
                return Err(format!("Mirror '{}' must use a safe https:// URL without userinfo or '..'.", mirror.id));
            }
            if !is_valid_sha256(&mirror.sha256) {
                return Err(format!("Mirror '{}' requires a 64-character hex sha256.", mirror.id));
            }
        }
        if self.battle_pass.max_tier == 0 || self.battle_pass.max_tier > 500 {
            return Err("battle_pass.max_tier must be between 1 and 500.".into());
        }
        for reward in &self.battle_pass.rewards {
            if reward.tier == 0 || reward.tier > self.battle_pass.max_tier {
                return Err(format!("Battle Pass reward '{}' tier {} is out of range.", reward.template, reward.tier));
            }
            if reward.template.trim().is_empty() {
                return Err(format!("Battle Pass tier {} has an empty template.", reward.tier));
            }
        }
        for offer in self.shop.featured.iter().chain(&self.shop.daily) {
            if offer.offer_id.trim().is_empty() || offer.template.trim().is_empty() {
                return Err("Shop offers require non-empty offer_id and template.".into());
            }
            if offer.price_vbucks < 0 {
                return Err(format!("Shop offer '{}' cannot have a negative price.", offer.offer_id));
            }
        }
        for mode in &self.modes {
            if mode.playlist.trim().is_empty() || mode.title.trim().is_empty() {
                return Err("Modes require non-empty playlist and title.".into());
            }
            if mode.max_players == 0 || mode.max_players > 100 {
                return Err(format!("Mode '{}' max_players must be 1..=100.", mode.playlist));
            }
        }
        let boss = self.ai.boss_difficulty.to_ascii_lowercase();
        if !matches!(boss.as_str(), "easy" | "hard" | "insane") {
            return Err(format!("Invalid boss_difficulty '{}' (expected easy, hard, or insane).", self.ai.boss_difficulty));
        }
        if self.ai.fnc_pro_chance_percent > 100 {
            return Err("ai.fnc_pro_chance_percent must be 0..=100.".into());
        }
        if self.ai.fill_to_players == 0 || self.ai.fill_to_players > 100 {
            return Err("ai.fill_to_players must be 1..=100.".into());
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn example_custom_season_manifest_validates() {
        let raw = include_str!("../../data/custom-season.example.json");
        let season = CustomSeason::from_json(raw).expect("valid example manifest");
        assert_eq!(season.season_id, "retrora-s1-custom");
        assert_eq!(season.base_build, "28.01");
        assert_eq!(season.ai.boss_difficulty, "insane");
        assert_eq!(season.ai.fill_to_players, 100);
        assert_eq!(season.mirrors.len(), 1);
    }

    #[test]
    fn rejects_insecure_mirrors_bad_hashes_and_invalid_tiers() {
        let raw = include_str!("../../data/custom-season.example.json");
        let mut s = CustomSeason::from_json(raw).unwrap();
        s.mirrors[0].url = "http://evil.example/pack.zip".into();
        assert!(s.validate().is_err());

        let mut s = CustomSeason::from_json(raw).unwrap();
        s.mirrors[0].url = "https://retrora.org/../secret.zip".into();
        assert!(s.validate().is_err());

        let mut s = CustomSeason::from_json(raw).unwrap();
        s.mirrors[0].sha256 = "not-a-hash".into();
        assert!(s.validate().is_err());

        let mut s = CustomSeason::from_json(raw).unwrap();
        s.battle_pass.rewards[0].tier = 999;
        assert!(s.validate().is_err());

        let mut s = CustomSeason::from_json(raw).unwrap();
        s.ai.boss_difficulty = "godmode".into();
        assert!(s.validate().is_err());
    }
}
