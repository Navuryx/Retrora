//! Local offline copy of a player's `api.retrora.org` account, V-Bucks, skins, gliders,
//! pickaxes, emotes, and saved MCP profiles (`offline-account.json`).

use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::path::PathBuf;

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct EquippedSummary {
    #[serde(default)]
    pub character: String,
    #[serde(default)]
    pub glider: String,
    #[serde(default)]
    pub pickaxe: String,
    #[serde(default)]
    pub backpack: String,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct LockerCounts {
    #[serde(default)]
    pub skins: usize,
    #[serde(default)]
    pub back_blings: usize,
    #[serde(default)]
    pub pickaxes: usize,
    #[serde(default)]
    pub gliders: usize,
    #[serde(default)]
    pub contrails: usize,
    #[serde(default)]
    pub wraps: usize,
    #[serde(default)]
    pub emotes: usize,
    #[serde(default)]
    pub loading_screens: usize,
    #[serde(default)]
    pub music_packs: usize,
    #[serde(default)]
    pub sprays: usize,
    #[serde(default)]
    pub emoticons: usize,
    #[serde(default)]
    pub banners: usize,
    #[serde(default)]
    pub kicks: usize,
    #[serde(default)]
    pub companions: usize,
    #[serde(default)]
    pub toys: usize,
    #[serde(default)]
    pub auras: usize,
    #[serde(default)]
    pub pets: usize,
    #[serde(default)]
    pub battle_buses: usize,
}

impl LockerCounts {
    pub fn total(&self) -> usize {
        self.skins
            + self.back_blings
            + self.pickaxes
            + self.gliders
            + self.contrails
            + self.wraps
            + self.emotes
            + self.loading_screens
            + self.music_packs
            + self.sprays
            + self.emoticons
            + self.banners
            + self.kicks
            + self.companions
            + self.toys
            + self.auras
            + self.pets
            + self.battle_buses
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct OfflineSnapshot {
    #[serde(default)]
    pub username: String,
    #[serde(default)]
    pub account_id: String,
    #[serde(default)]
    pub synced_at: String,
    #[serde(default)]
    pub vbucks: i64,
    #[serde(default)]
    pub equipped: EquippedSummary,
    #[serde(default)]
    pub counts: Option<LockerCounts>,
    #[serde(default)]
    pub skins: Vec<String>,
    #[serde(default)]
    pub gliders: Vec<String>,
    #[serde(default)]
    pub pickaxes: Vec<String>,
    #[serde(default)]
    pub emotes: Vec<String>,
    #[serde(default)]
    pub social_tags: Vec<Value>,
    #[serde(default)]
    pub looking_for_party: bool,
    #[serde(default)]
    pub common_core: Option<Value>,
    #[serde(default)]
    pub athena: Option<Value>,
    #[serde(default)]
    pub athena_modern: Option<Value>,
    #[serde(default)]
    pub gameplay: Option<Value>,
}

impl OfflineSnapshot {
    /// Counts every cosmetic category across `athena_modern`, `athena`, and the legacy top-level
    /// lists, deduplicating by lowercase template ID so dev lockers and older cached snapshots
    /// never show zeros when items exist.
    pub fn locker_counts(&self) -> LockerCounts {
        use std::collections::HashSet;
        let mut skins = HashSet::new();
        let mut back_blings = HashSet::new();
        let mut pickaxes = HashSet::new();
        let mut gliders = HashSet::new();
        let mut contrails = HashSet::new();
        let mut wraps = HashSet::new();
        let mut emotes = HashSet::new();
        let mut loading_screens = HashSet::new();
        let mut music_packs = HashSet::new();
        let mut sprays = HashSet::new();
        let mut emoticons = HashSet::new();
        let mut banners = HashSet::new();
        let mut kicks = HashSet::new();
        let mut companions = HashSet::new();
        let mut toys = HashSet::new();
        let mut auras = HashSet::new();
        let mut pets = HashSet::new();
        let mut battle_buses = HashSet::new();

        for profile in [self.athena.as_ref(), self.athena_modern.as_ref()].into_iter().flatten() {
            if let Some(items) = profile.get("items").and_then(|v| v.as_object()) {
                for (k, v) in items {
                    let template = v.get("templateId").and_then(|t| t.as_str()).unwrap_or(k.as_str());
                    let Some((kind, _)) = template.split_once(':') else { continue };
                    let norm = template.to_ascii_lowercase();
                    match kind {
                        "AthenaCharacter" => { skins.insert(norm); }
                        "AthenaBackpack" => { back_blings.insert(norm); }
                        "AthenaPickaxe" => { pickaxes.insert(norm); }
                        "AthenaGlider" => { gliders.insert(norm); }
                        "AthenaSkyDiveContrail" => { contrails.insert(norm); }
                        "AthenaItemWrap" => { wraps.insert(norm); }
                        "AthenaDance" => { emotes.insert(norm); }
                        "AthenaLoadingScreen" => { loading_screens.insert(norm); }
                        "AthenaMusicPack" => { music_packs.insert(norm); }
                        "AthenaSpray" => { sprays.insert(norm); }
                        "AthenaEmoji" => { emoticons.insert(norm); }
                        "BannerToken" => { banners.insert(norm); }
                        "CosmeticShoes" => { kicks.insert(norm); }
                        "CosmeticCompanion" => { companions.insert(norm); }
                        "AthenaToy" => { toys.insert(norm); }
                        "SparksAura" => { auras.insert(norm); }
                        "AthenaPet" | "AthenaPetCarrier" => { pets.insert(norm); }
                        "AthenaBattleBus" => { battle_buses.insert(norm); }
                        _ => {}
                    }
                }
            }
        }
        for t in &self.skins { skins.insert(t.to_ascii_lowercase()); }
        for t in &self.gliders { gliders.insert(t.to_ascii_lowercase()); }
        for t in &self.pickaxes { pickaxes.insert(t.to_ascii_lowercase()); }
        for t in &self.emotes { emotes.insert(t.to_ascii_lowercase()); }

        let computed = LockerCounts {
            skins: skins.len(),
            back_blings: back_blings.len(),
            pickaxes: pickaxes.len(),
            gliders: gliders.len(),
            contrails: contrails.len(),
            wraps: wraps.len(),
            emotes: emotes.len(),
            loading_screens: loading_screens.len(),
            music_packs: music_packs.len(),
            sprays: sprays.len(),
            emoticons: emoticons.len(),
            banners: banners.len(),
            kicks: kicks.len(),
            companions: companions.len(),
            toys: toys.len(),
            auras: auras.len(),
            pets: pets.len(),
            battle_buses: battle_buses.len(),
        };
        if computed.total() == 0 {
            if let Some(c) = &self.counts {
                return c.clone();
            }
        }
        computed
    }
}

/// Builds a safe offline-to-online sync payload from local SQLite profiles & cached snapshot.
/// Never includes client-asserted V-Bucks or new cosmetic grants.
pub fn local_sync_payload(username: &str, cached: Option<&OfflineSnapshot>) -> Value {
    let db_path = crate::auth::data_dir().join("retrora.db");
    let account_id = cached.map(|s| s.account_id.as_str()).unwrap_or("");
    let local_modern = retrora_server::read_offline_mcp_profile_at(&db_path, username, account_id, "athena", true)
        .and_then(|s| serde_json::from_str::<Value>(&s).ok());
    let local_classic = retrora_server::read_offline_mcp_profile_at(&db_path, username, account_id, "athena", false)
        .and_then(|s| serde_json::from_str::<Value>(&s).ok());
    let picked = local_modern.as_ref().or(local_classic.as_ref());
    let attrs = picked.and_then(|p| p.get("stats")).and_then(|s| s.get("attributes"));
    let pick_attr = |key: &str, fallback: &str| -> String {
        attrs
            .and_then(|a| a.get(key))
            .and_then(|v| v.as_str())
            .filter(|s| !s.is_empty())
            .unwrap_or(fallback)
            .to_string()
    };
    let eq = cached.map(|c| &c.equipped);
    serde_json::json!({
        "equipped": {
            "character": pick_attr("favorite_character", eq.map(|e| e.character.as_str()).unwrap_or("")),
            "glider": pick_attr("favorite_glider", eq.map(|e| e.glider.as_str()).unwrap_or("")),
            "pickaxe": pick_attr("favorite_pickaxe", eq.map(|e| e.pickaxe.as_str()).unwrap_or("")),
            "backpack": pick_attr("favorite_backpack", eq.map(|e| e.backpack.as_str()).unwrap_or("")),
        },
        "gameplay": cached.and_then(|c| c.gameplay.clone()),
    })
}

pub fn path() -> PathBuf {
    crate::auth::data_dir().join("offline-account.json")
}

pub fn load() -> Option<OfflineSnapshot> {
    let raw = std::fs::read_to_string(path()).ok()?;
    serde_json::from_str(&raw).ok()
}

pub fn save(snapshot: &OfflineSnapshot) -> Result<(), String> {
    save_to(&path(), snapshot)
}

pub fn save_to(target: &std::path::Path, snapshot: &OfflineSnapshot) -> Result<(), String> {
    if let Some(parent) = target.parent() {
        std::fs::create_dir_all(parent).map_err(|e| format!("Couldn't create offline cache folder: {e}"))?;
    }
    let tmp = target.with_extension("json.tmp");
    let body = serde_json::to_vec_pretty(snapshot).map_err(|e| format!("Couldn't serialize offline snapshot: {e}"))?;
    std::fs::write(&tmp, body).map_err(|e| format!("Couldn't write offline snapshot: {e}"))?;
    if target.exists() {
        let _ = std::fs::remove_file(target);
    }
    std::fs::rename(&tmp, target).map_err(|e| format!("Couldn't finish saving offline snapshot: {e}"))
}

pub fn from_api_value(value: Value) -> Result<OfflineSnapshot, String> {
    serde_json::from_value(value).map_err(|e| format!("Invalid offline snapshot from api.retrora.org: {e}"))
}

/// Seeds the local SQLite database used by offline/local game services with the synced
/// `common_core`, `athena`, and `@modern` profiles so offline play has the real V-Bucks,
/// skins, gliders, pickaxes, and emotes.
pub fn seed_local_profiles(snapshot: &OfflineSnapshot) {
    let db_path = crate::auth::data_dir().join("retrora.db");
    if let Some(core) = &snapshot.common_core {
        let _ = retrora_server::seed_offline_mcp_profile_at(
            &db_path,
            &snapshot.username,
            &snapshot.account_id,
            "common_core",
            &core.to_string(),
            false,
        );
    }
    if let Some(athena) = &snapshot.athena {
        let _ = retrora_server::seed_offline_mcp_profile_at(
            &db_path,
            &snapshot.username,
            &snapshot.account_id,
            "athena",
            &athena.to_string(),
            false,
        );
    }
    if let Some(modern) = &snapshot.athena_modern {
        let _ = retrora_server::seed_offline_mcp_profile_at(
            &db_path,
            &snapshot.username,
            &snapshot.account_id,
            "athena",
            &modern.to_string(),
            true,
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn offline_snapshot_round_trips_vbucks_skins_gliders_and_pickaxes() {
        let dir = std::env::temp_dir().join(format!("retrora-offline-snap-{}", std::process::id()));
        let file = dir.join("offline-account.json");
        let snap = from_api_value(json!({
            "username": "HitBoyXx23",
            "account_id": "00000000000000000000000000000001",
            "synced_at": "2026-12-23T07:00:00.000Z",
            "vbucks": 13500,
            "equipped": {
                "character": "AthenaCharacter:CID_028_Athena_Commando_F",
                "glider": "AthenaGlider:Glider_ID_003_Red",
                "pickaxe": "AthenaPickaxe:Pickaxe_ID_011_Medieval"
            },
            "skins": ["AthenaCharacter:CID_028_Athena_Commando_F"],
            "gliders": ["AthenaGlider:Glider_ID_003_Red"],
            "pickaxes": ["AthenaPickaxe:Pickaxe_ID_011_Medieval"],
            "emotes": ["AthenaDance:EID_Hoppin"]
        })).unwrap();
        save_to(&file, &snap).unwrap();
        let loaded: OfflineSnapshot = serde_json::from_str(&std::fs::read_to_string(&file).unwrap()).unwrap();
        assert_eq!(loaded.username, "HitBoyXx23");
        assert_eq!(loaded.vbucks, 13500);
        assert_eq!(loaded.skins.len(), 1);
        assert_eq!(loaded.gliders.len(), 1);
        assert_eq!(loaded.pickaxes.len(), 1);
        assert_eq!(loaded.equipped.pickaxe, "AthenaPickaxe:Pickaxe_ID_011_Medieval");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn locker_counts_scans_athena_modern_items_when_top_level_lists_are_empty() {
        let snap = from_api_value(json!({
            "username": "HitBoyXx23",
            "vbucks": 81550,
            "skins": [],
            "gliders": [],
            "pickaxes": [],
            "emotes": [],
            "athena_modern": {
                "items": {
                    "AthenaCharacter:CID_001": { "templateId": "AthenaCharacter:CID_001" },
                    "AthenaBackpack:BID_001": { "templateId": "AthenaBackpack:BID_001" },
                    "AthenaPickaxe:Pickaxe_001": { "templateId": "AthenaPickaxe:Pickaxe_001" },
                    "AthenaGlider:Glider_001": { "templateId": "AthenaGlider:Glider_001" },
                    "AthenaDance:EID_001": { "templateId": "AthenaDance:EID_001" },
                    "AthenaItemWrap:Wrap_001": { "templateId": "AthenaItemWrap:Wrap_001" },
                    "AthenaLoadingScreen:LS_001": { "templateId": "AthenaLoadingScreen:LS_001" },
                    "CosmeticShoes:Shoes_001": { "templateId": "CosmeticShoes:Shoes_001" },
                    "BannerToken:Banner_001": { "templateId": "BannerToken:Banner_001" }
                }
            }
        })).unwrap();
        let c = snap.locker_counts();
        assert_eq!(c.skins, 1);
        assert_eq!(c.back_blings, 1);
        assert_eq!(c.pickaxes, 1);
        assert_eq!(c.gliders, 1);
        assert_eq!(c.emotes, 1);
        assert_eq!(c.wraps, 1);
        assert_eq!(c.loading_screens, 1);
        assert_eq!(c.kicks, 1);
        assert_eq!(c.banners, 1);
        assert_eq!(c.total(), 9);
    }
}
