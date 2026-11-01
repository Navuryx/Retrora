//! A custom season: the parts of the server's remote config a season changes (`server/src/remote_config.rs`): the sign-in
//! message, the item shop, battle pass rewards, the launcher notice and maintenance. Saved as one `season.json`; each top-level
//! part is a section the server takes as it is (admin.retrora.org > Remote control, or `PUT /api/v1/admin/config/<section>`).

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Season {
    pub status: Status,
    pub messages: Messages,
    pub shop: Shop,
    pub battle_pass: BattlePass,
    pub launcher: Launcher,
}

impl Default for Season {
    fn default() -> Self {
        Self {
            status: Status::default(),
            messages: Messages::default(),
            shop: Shop { mode: ShopMode::Add, weekly: vec![ShopEntry { item: "CID_028_Athena_Commando_F".into(), price: Some(1200), name: None }], daily: Vec::new() },
            battle_pass: BattlePass { rewards: vec![PassReward { tier: 1, item: "AthenaDance:EID_DanceMoves".into(), paid: false }] },
            launcher: Launcher::default(),
        }
    }
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Status {
    pub maintenance: bool,
    pub message: String,
    pub lock_admins: bool,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Messages {
    pub login_title: String,
    pub login_body: String,
    pub emergency_title: String,
    pub emergency_body: String,
    pub matchmaking_closed: String,
    pub no_game_server: String,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Shop {
    pub mode: ShopMode,
    pub weekly: Vec<ShopEntry>,
    pub daily: Vec<ShopEntry>,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ShopMode {
    #[default]
    Add,
    Replace,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct ShopEntry {
    pub item: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub price: Option<i64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct BattlePass {
    pub rewards: Vec<PassReward>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct PassReward {
    pub tier: i64,
    pub item: String,
    pub paid: bool,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Launcher {
    pub updates_paused: bool,
    pub manifest_url: String,
    pub notice: String,
}

/// What the server would refuse (`remote_config::check`), as sentences.
pub fn check(season: &Season) -> Vec<String> {
    let mut problems = Vec::new();
    for entry in season.shop.weekly.iter().chain(&season.shop.daily) {
        if entry.item.trim().is_empty() {
            problems.push("Every shop entry needs an item.".to_string());
        }
        if entry.price.is_some_and(|p| !(0..=100_000).contains(&p)) {
            problems.push(format!("{}: the price must be 0 to 100000.", entry.item));
        }
    }
    for reward in &season.battle_pass.rewards {
        if !(1..=100).contains(&reward.tier) {
            problems.push(format!("{}: the tier must be 1 to 100.", reward.item));
        }
        if !reward.item.contains(':') {
            problems.push(format!("{}: use a full template id, like AthenaCharacter:CID_...", reward.item));
        }
    }
    let url = season.launcher.manifest_url.trim();
    if !url.is_empty() && !url.starts_with("https://") {
        problems.push("The launcher's list address must start with https://.".into());
    }
    problems.dedup();
    problems
}

pub fn to_json(season: &Season) -> String {
    serde_json::to_string_pretty(season).unwrap_or_default()
}

/// A saved season (a byte-order mark, which Windows editors add, is skipped).
pub fn from_json(text: &str) -> Result<Season, String> {
    serde_json::from_str(text.trim_start_matches('\u{feff}')).map_err(|e| format!("That is not a saved season ({e})."))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_season_saves_as_the_servers_sections() {
        let season = Season::default();
        let json: serde_json::Value = serde_json::from_str(&to_json(&season)).unwrap();
        for section in ["status", "messages", "shop", "battle_pass", "launcher"] {
            assert!(json[section].is_object(), "{section}");
        }
        assert_eq!(json["shop"]["mode"], "add");
        assert_eq!(json["shop"]["weekly"][0]["price"], 1200);
        assert!(json["shop"]["weekly"][0].get("name").is_none(), "an empty name is left for the server's default");
        assert_eq!(from_json(&to_json(&season)).unwrap(), season);
        assert!(check(&season).is_empty());
    }

    #[test]
    fn what_the_server_refuses_is_named() {
        let mut season = Season::default();
        season.shop.weekly[0].price = Some(-5);
        season.battle_pass.rewards[0].item = "EID_NoType".into();
        season.battle_pass.rewards[0].tier = 0;
        season.launcher.manifest_url = "http://example.com".into();
        assert_eq!(check(&season).len(), 4);
        assert!(from_json("{nope").is_err());
        assert_eq!(from_json("\u{feff}{}").unwrap().shop.weekly.len(), 1, "missing parts take their defaults");
    }
}
