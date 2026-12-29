//! The profile service the Fortnite client calls "MCP".
//!
//! One document per player per profile id (`athena` for Battle Royale and the locker,
//! `common_core` for V-Bucks, `profile0` and the rest for Save the World). The client reads a
//! profile with `QueryProfile` and changes it with a command (`EquipBattleRoyaleCustomization`,
//! `MarkItemSeen`, ...). Every command answers with the same envelope: the profile's new
//! revision and a list of changes for the client to apply.
//!
//! Profiles are kept so that what a player equips, buys or marks as seen is still there on the
//! next sign-in. With a database they live in one table; without one (the standalone run and the
//! tests) they live in memory for the life of the server.
//!
//! The shapes are the client's. The envelope and the change kinds (`fullProfileUpdate`,
//! `statModified`, `itemAttrChanged`, `itemAdded`, `itemRemoved`) were taken from the client's own
//! strings and the way it logs a rejected reply, not copied from another server.

use crate::db::Db;
use serde_json::{Map, Value, json};
use std::collections::HashMap;
use std::sync::Mutex;

/// The profile ids the client asks for by name. An id outside this list still gets a valid, empty
/// profile: the client treats a missing one as a failed login, and an empty one as a new player.
pub const KNOWN: &[&str] = &[
    "common_core",
    "common_public",
    "athena",
    "campaign",
    "profile0",
    "metadata",
    "theater0",
    "outpost0",
    "collection_book_people0",
    "collection_book_schematics0",
    "creative",
];

/// Equipped Chapter 5 / Battle Royale cosmetic asset ids for an account's active locker loadout.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct EquippedLoadout {
    pub item_count: usize,
    pub character: String,
    pub backpack: String,
    pub pickaxe: String,
    pub glider: String,
    pub contrail: String,
    pub emotes: Vec<String>,
}

/// Where profiles are kept.
#[derive(Default)]
pub struct Store {
    db: Option<Db>,
    memory: Mutex<HashMap<(String, String), String>>,
    purchases: Mutex<()>,
}

fn profile_account<'a>(account: &'a str, profile_id: &str) -> &'a str {
    if profile_id == "common_core" {
        account.strip_suffix("@modern").or_else(|| account.strip_suffix("@ot")).unwrap_or(account)
    } else {
        account
    }
}

impl Store {
    pub fn in_memory() -> Self {
        Self::default()
    }

    pub fn with_db(db: Db) -> Self {
        if let Ok(conn) = db.lock() {
            // Created here rather than in `db::migrate` so this module can be added or removed
            // without touching the accounts schema.
            let _ = conn.execute_batch(
                "CREATE TABLE IF NOT EXISTS mcp_profiles (
                    account    TEXT NOT NULL,
                    profile_id TEXT NOT NULL,
                    body       TEXT NOT NULL,
                    PRIMARY KEY (account, profile_id)
                );",
            );
        }
        Self { db: Some(db), ..Self::default() }
    }

    fn load(&self, account: &str, profile_id: &str) -> Option<Value> {
        let account = profile_account(account, profile_id);
        let raw = match &self.db {
            Some(db) => db
                .lock()
                .ok()?
                .query_row(
                    "SELECT body FROM mcp_profiles WHERE account = ?1 AND profile_id = ?2",
                    [account, profile_id],
                    |row| row.get::<_, String>(0),
                )
                .ok(),
            None => self.memory.lock().ok()?.get(&(account.into(), profile_id.into())).cloned(),
        }?;
        serde_json::from_str(&raw).ok()
    }

    pub(crate) fn wallet_balance(&self, account: &str, custom_amount: Option<i64>) -> Option<i64> {
        let profile = self.load(account, "common_core")?;
        let currency = &profile["items"]["Currency:MtxPurchased"];
        if let Some(amount) = custom_amount {
            if currency["attributes"]["retrora_custom"].as_i64() != Some(amount) {
                return None;
            }
        }
        currency["quantity"].as_i64()
    }

    pub(crate) fn owns_season_28_pass(&self, account: &str) -> bool {
        self.load(&format!("{account}@modern"), "athena").is_some_and(|profile| {
            profile["items"][PASS_28_TEMPLATE]["quantity"].as_i64().is_some_and(|quantity| quantity > 0)
        })
    }

    pub(crate) fn has_winterfest_crew_pack(&self, account: &str) -> bool {
        self.load(&format!("{account}@modern"), "athena").is_some_and(|profile| {
            profile["stats"]["attributes"]["retrora_crew_december_2023"].as_bool() == Some(true)
        })
    }

    pub(crate) fn equipped_loadout(&self, account: &str) -> EquippedLoadout {
        let mut best: Option<(String, Value)> = None;
        for scope in [format!("{account}@modern"), account.to_string(), format!("{account}@ot")] {
            let Some(profile) = self.load(&scope, "athena") else { continue };
            let updated = profile["updated"].as_str().unwrap_or("").to_string();
            if best.as_ref().is_none_or(|(prev, _)| updated > *prev) {
                best = Some((updated, profile));
            }
        }
        let Some((_, profile)) = best else {
            return EquippedLoadout::default();
        };
        let items = profile["items"].as_object();
        let attrs = &profile["stats"]["attributes"];
        let canonical_asset = |raw: &str| -> String {
            let trimmed = raw.trim();
            if trimmed.is_empty() {
                return String::new();
            }
            let resolved = items
                .and_then(|map| {
                    map.iter().find_map(|(k, v)| {
                        if k.eq_ignore_ascii_case(trimmed)
                            || v["templateId"].as_str().is_some_and(|t| t.eq_ignore_ascii_case(trimmed))
                        {
                            v["templateId"].as_str().or(Some(k.as_str()))
                        } else {
                            None
                        }
                    })
                })
                .unwrap_or(trimmed);
            resolved
                .split_once(':')
                .map(|(_, id)| id)
                .unwrap_or(resolved)
                .to_string()
        };

        let mut out = EquippedLoadout {
            item_count: items.map_or(0, |m| m.len()),
            character: attrs["favorite_character"].as_str().map(canonical_asset).unwrap_or_default(),
            backpack: attrs["favorite_backpack"].as_str().map(canonical_asset).unwrap_or_default(),
            pickaxe: attrs["favorite_pickaxe"].as_str().map(canonical_asset).unwrap_or_default(),
            glider: attrs["favorite_glider"].as_str().map(canonical_asset).unwrap_or_default(),
            contrail: attrs["favorite_skydivecontrail"].as_str().map(canonical_asset).unwrap_or_default(),
            emotes: attrs["favorite_dance"]
                .as_array()
                .map(|arr| {
                    arr.iter()
                        .filter_map(Value::as_str)
                        .map(&canonical_asset)
                        .filter(|s| !s.is_empty())
                        .collect()
                })
                .unwrap_or_default(),
        };

        let preset_id = attrs["loadout_presets"]["CosmeticLoadout:LoadoutSchema_Character"]["0"]
            .as_str()
            .unwrap_or("retrora-loadout-character-0");
        if let Some(slots) = profile["items"][preset_id]["attributes"]["slots"].as_array() {
            for slot in slots {
                let Some(tmpl) = slot["slot_template"].as_str() else { continue };
                let equipped = slot["equipped_item"].as_str().map(&canonical_asset).unwrap_or_default();
                if tmpl.ends_with("LoadoutSlot_Character") && !equipped.is_empty() {
                    out.character = equipped;
                } else if tmpl.ends_with("LoadoutSlot_Backpack") {
                    out.backpack = equipped;
                } else if tmpl.ends_with("LoadoutSlot_Pickaxe") && !equipped.is_empty() {
                    out.pickaxe = equipped;
                } else if tmpl.ends_with("LoadoutSlot_Glider") && !equipped.is_empty() {
                    out.glider = equipped;
                } else if tmpl.ends_with("LoadoutSlot_Contrails") {
                    out.contrail = equipped;
                }
            }
        }
        let emote_preset_id = attrs["loadout_presets"]["CosmeticLoadout:LoadoutSchema_Emotes"]["0"]
            .as_str()
            .unwrap_or("retrora-loadout-emotes-0");
        if let Some(slots) = profile["items"][emote_preset_id]["attributes"]["slots"].as_array() {
            let mut wheel: [String; 6] = Default::default();
            let mut any_slot = false;
            for (fallback_idx, slot) in slots.iter().enumerate() {
                let tmpl = slot["slot_template"].as_str().unwrap_or("");
                let idx = tmpl
                    .rsplit_once("LoadoutSlot_Emote_")
                    .and_then(|(_, n)| n.parse::<usize>().ok())
                    .unwrap_or(fallback_idx);
                if idx < wheel.len() {
                    let equipped = slot["equipped_item"].as_str().map(&canonical_asset).unwrap_or_default();
                    if !equipped.is_empty() {
                        wheel[idx] = equipped;
                        any_slot = true;
                    }
                }
            }
            if any_slot {
                out.emotes = wheel.into_iter().filter(|s| !s.is_empty()).collect();
            }
        }
        out
    }

    pub(crate) fn save(&self, account: &str, profile_id: &str, profile: &Value) {
        if self.db.is_some() && profile_id == "athena" && account.ends_with("@modern") {
            let mut profile = profile.clone();
            self.save_modern_athena(account, &mut profile);
            return;
        }
        let account = profile_account(account, profile_id);
        let body = profile.to_string();
        match &self.db {
            Some(db) => {
                if let Ok(conn) = db.lock() {
                    let _ = conn.execute(
                        "INSERT INTO mcp_profiles (account, profile_id, body) VALUES (?1, ?2, ?3)
                         ON CONFLICT(account, profile_id) DO UPDATE SET body = excluded.body",
                        [account, profile_id, body.as_str()],
                    );
                }
            }
            None => {
                if let Ok(mut map) = self.memory.lock() {
                    map.insert((account.into(), profile_id.into()), body);
                }
            }
        }
    }

    fn save_purchase(
        &self, account: &str, core: &Value, athena: &Value, core_revision: Option<i64>, athena_revision: Option<i64>,
    ) -> Result<(), Refusal> {
        use rusqlite::OptionalExtension;

        let failed = || ("errors.com.epicgames.modules.profile.purchase_failed", "The purchase could not be saved.".into());
        let Some(db) = self.db.as_ref() else {
            let mut profiles = self.memory.lock().map_err(|_| failed())?;
            profiles.insert((profile_account(account, "common_core").into(), "common_core".into()), core.to_string());
            profiles.insert((account.into(), "athena".into()), athena.to_string());
            return Ok(());
        };
        let mut connection = db.lock().map_err(|_| failed())?;
        let transaction = connection.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate).map_err(|_| failed())?;
        for (id, profile, expected) in [("common_core", core, core_revision), ("athena", athena, athena_revision)] {
            let account = profile_account(account, id);
            let revision = transaction.query_row(
                "SELECT json_extract(body, '$.rvn') FROM mcp_profiles WHERE account = ?1 AND profile_id = ?2",
                [account, id], |row| row.get::<_, Option<i64>>(0),
            ).optional().map_err(|_| failed())?.flatten();
            if revision != expected {
                return Err(("errors.com.epicgames.modules.profile.purchase_failed", "Your profile changed during checkout. Try again.".into()));
            }
            transaction.execute(
                "INSERT INTO mcp_profiles (account, profile_id, body) VALUES (?1, ?2, ?3)
                 ON CONFLICT(account, profile_id) DO UPDATE SET body = excluded.body",
                [account, id, &profile.to_string()],
            ).map_err(|_| failed())?;
        }
        transaction.commit().map_err(|_| failed())?;
        Ok(())
    }

    fn save_modern_athena(&self, account: &str, profile: &mut Value) -> bool {
        use rusqlite::{OptionalExtension, Transaction, TransactionBehavior};

        let mut save = || -> Result<bool, Box<dyn std::error::Error>> {
            let connection = self.db.as_ref().ok_or("Missing profile database")?.lock().map_err(|_| "Profile database unavailable")?;
            let transaction = Transaction::new_unchecked(&connection, TransactionBehavior::Immediate)?;
            let previous: Option<String> = transaction.query_row(
                "SELECT body FROM mcp_profiles WHERE account = ?1 AND profile_id = 'athena'",
                [account],
                |row| row.get(0),
            ).optional()?;
            let mut snapshot = profile.clone();
            let merged = if let Some(raw) = previous {
                let saved = serde_json::from_str(&raw)?;
                preserve_winterfest_gifts(&mut snapshot, &saved) | preserve_winterfest_crew_pack(&mut snapshot, &saved)
            } else {
                false
            };
            transaction.execute(
                "INSERT INTO mcp_profiles (account, profile_id, body) VALUES (?1, 'athena', ?2) ON CONFLICT(account, profile_id) DO UPDATE SET body = excluded.body",
                [account, &snapshot.to_string()],
            )?;
            transaction.commit()?;
            *profile = snapshot;
            Ok(merged)
        };
        match save() {
            Ok(merged) => merged,
            Err(error) => {
                tracing::warn!(%error, "could not save modern Athena profile");
                false
            }
        }
    }
}

/// Who is asking and what the server knows about the moment.
pub struct Caller<'a> {
    pub account: &'a str,
    pub display: &'a str,
    pub vbucks: i64,
    /// An ISO-8601 time, because the client parses it as a date.
    pub now: &'a str,
    /// The player's choices about the pass and V-Bucks.
    pub gameplay: crate::gameplay::Gameplay,
    /// Whether the player chose the Founder's Pack on.
    ///
    /// **Carried here rather than read from `gameplay::founder_pack()` at the point of use.** The
    /// founder's glider and umbrella live in `common_core`, and that code used to ask the global
    /// `founder.json` file, so a player who turned the setting on for their own account got the
    /// banners and cosmetics but not the founder items - and on a hosted server nobody can turn
    /// that file on, because it would hand the pack to every account at once.
    ///
    /// The file is still the fallback, for a server with no per-player settings.
    pub founder_pack: bool,
    pub pass_start_level: i64,
    /// Item templates to hold on top of what the account earned or bought (the "all cosmetics"
    /// choice). Empty when that choice is off, which also takes back what it gave.
    pub unlock: &'a [String],
    /// Which family of builds this is (`""` or `"ot"`): profiles of different families are stored
    /// separately, so the earliest builds' profile cannot overwrite a later build's.
    pub family: &'a str,
    /// The active season number (1 for Season 1, 2 for Season 2, etc.) for `athena` profile attributes.
    pub season: u32,
    /// The season of the build asking (from its changelist), when it is known: `season` is the calendar's, for the shop.
    pub build_season: Option<u32>,
    /// Unclamped major from the client's `++Fortnite+Release-N...` User-Agent (19, 28, ...). `build_season` clamps to 1..10.
    pub build_major: Option<u32>,
    /// The player's Winterfest rule (launcher -> Settings -> Events), for 28.01's daily gifts.
    pub winterfest: crate::gameplay::EventRule,
}

impl Caller<'_> {
    /// The key profiles are stored under: the account, plus the family when there is one.
    fn scope(&self) -> String {
        self.scope_of(self.account)
    }

    /// Another account's key in this caller's family (a gift lands in the builds the giver plays).
    fn scope_of(&self, account: &str) -> String {
        if self.family.is_empty() { account.to_string() } else { format!("{account}@{}", self.family) }
    }
}

pub(crate) fn persistent_locker_template(item: &Value) -> Option<&str> {
    let template = item["templateId"].as_str()?;
    if item["attributes"]["retrora_unlock"].as_bool() == Some(true)
        || item["quantity"].as_i64().is_some_and(|quantity| quantity <= 0)
    {
        return None;
    }
    crate::cosmetics::kind_of_template(template)?;
    Some(template)
}

const SHARED_EQUIPPED_STATS: [(&str, &str); 3] = [
    ("favorite_character", "LoadoutSlot_Character"),
    ("favorite_glider", "LoadoutSlot_Glider"),
    ("favorite_pickaxe", "LoadoutSlot_Pickaxe"),
];

fn sibling_athena_scopes(account: &str, current_scope: &str) -> Vec<String> {
    let base = account.strip_suffix("@modern").or_else(|| account.strip_suffix("@ot")).unwrap_or(account);
    [base.to_string(), format!("{base}@modern"), format!("{base}@ot")]
        .into_iter()
        .filter(|scope| scope != current_scope)
        .collect()
}

fn is_syncable_banner_template(template: &str) -> bool {
    let lowered = template.to_ascii_lowercase();
    lowered.starts_with("homebasebannericon:")
        || lowered.starts_with("homebasebannercolor:")
        || lowered.starts_with("bannertoken:")
}

/// Copies earned banners (icons, colors, tokens) from sibling `common_core` profiles (e.g. `28.01` `@modern`
/// -> `1.8.1`, and `1.8.1` -> `28.01` `common_core`). Unlocked-by-settings banners (`retrora_unlock`) are skipped.
fn sync_shared_banners(store: &Store, caller: &Caller, profile_id: &str, profile: &mut Value) -> bool {
    let wants_banners = matches!(profile_id, "common_core" | "profile0" | "campaign")
        || (profile_id == "athena" && caller.family != "modern");
    if !wants_banners {
        return false;
    }
    let current = caller.scope();
    let mut changed = false;
    for sibling_scope in sibling_athena_scopes(caller.account, &current) {
        let Some(mut sibling) = store.load(&sibling_scope, "common_core") else { continue };
        normalise_items(&mut sibling["items"]);
        let earned: serde_json::Map<String, Value> = sibling["items"]
            .as_object()
            .map(|items| {
                items
                    .iter()
                    .filter(|(_, item)| {
                        item["attributes"]["retrora_unlock"].as_bool() != Some(true)
                            && item["quantity"].as_i64().unwrap_or(1) > 0
                            && item["templateId"].as_str().is_some_and(is_syncable_banner_template)
                    })
                    .map(|(k, v)| (k.clone(), v.clone()))
                    .collect()
            })
            .unwrap_or_default();
        if !earned.is_empty() {
            changed |= merge_missing_seed(profile, &json!({}), &Value::Object(earned));
        }
    }
    changed
}

/// Keeps equipped skin, glider, and pickaxe synced across classic, `@modern`, and `@ot` `athena`
/// profiles whenever a sibling owns the equipped item (or when clearing the slot).
fn propagate_shared_equipped(store: &Store, caller: &Caller, source: &Value) {
    let src_attrs = &source["stats"]["attributes"];
    let src_items = &source["items"];
    let canonical = |val: &str| -> String {
        let trimmed = val.trim();
        if trimmed.is_empty() {
            return String::new();
        }
        src_items[trimmed]["templateId"].as_str().unwrap_or(trimmed).to_string()
    };
    let updates: Vec<(&'static str, &'static str, String)> = SHARED_EQUIPPED_STATS
        .iter()
        .filter_map(|&(stat, slot_suffix)| {
            let raw = src_attrs.get(stat)?.as_str()?;
            Some((stat, slot_suffix, canonical(raw)))
        })
        .collect();
    if updates.is_empty() {
        return;
    }
    let current = caller.scope();
    for sibling_scope in sibling_athena_scopes(caller.account, &current) {
        let Some(mut sibling) = store.load(&sibling_scope, "athena") else { continue };
        normalise_items(&mut sibling["items"]);
        let mut changed = false;
        let is_modern = sibling_scope.ends_with("@modern");
        let preset_id = sibling["stats"]["attributes"]["loadout_presets"]["CosmeticLoadout:LoadoutSchema_Character"]["0"]
            .as_str()
            .map(String::from);
        for &(stat, slot_suffix, ref template) in &updates {
            let modern_only_for_classic = !is_modern
                && !sibling_scope.ends_with("@ot")
                && stat == "favorite_character"
                && !is_classic_compatible_character(template);
            let can_equip = !modern_only_for_classic && (template.is_empty() || owns(&sibling, template));
            if !can_equip {
                continue;
            }
            if sibling["stats"]["attributes"].get(stat).and_then(Value::as_str) != Some(template.as_str()) {
                attributes_mut(&mut sibling).insert(stat.into(), json!(template));
                changed = true;
            }
            if is_modern {
                if let Some(pid) = &preset_id {
                    if let Some(slots) = sibling["items"][pid]["attributes"]["slots"].as_array_mut() {
                        for slot in slots.iter_mut() {
                            if slot["slot_template"].as_str().is_some_and(|s| s.ends_with(slot_suffix)) {
                                let cur = slot.get("equipped_item").and_then(Value::as_str).unwrap_or("");
                                if cur != template {
                                    if template.is_empty() {
                                        if let Some(map) = slot.as_object_mut() {
                                            map.remove("equipped_item");
                                        }
                                    } else {
                                        slot["equipped_item"] = json!(template);
                                    }
                                    changed = true;
                                }
                            }
                        }
                    }
                }
            }
        }
        if changed {
            sibling["rvn"] = json!(sibling["rvn"].as_i64().unwrap_or(0) + 1);
            sibling["commandRevision"] = json!(sibling["commandRevision"].as_i64().unwrap_or(0) + 1);
            sibling["updated"] = json!(caller.now);
            store.save(&sibling_scope, "athena", &sibling);
        }
    }
}

/// Returns whether a character template is safe to sync onto classic (`1.8.1`–`10.x`) profiles
/// without leaving the lobby pedestal empty on older builds that lack custom or Chapter 2+ assets.
pub(crate) fn is_classic_compatible_character(template: &str) -> bool {
    if template.is_empty() {
        return true;
    }
    let lower = template.to_ascii_lowercase();
    !(lower.contains("cid_retrora_")
        || lower.contains(":character_")
        || lower.starts_with("character_")
        || lower.contains("cid_empty")
        || lower.contains("cid_defaultoutfit")
        || lower.contains("cid_stwhero")
        || lower.contains("cid_a_")
        || lower.contains("cid_npc_")
        || lower.contains("cid_703_"))
}

/// Returns whether a character template exists in Fortnite `1.8.1` (`CID_001`..`CID_030`).
pub(crate) fn is_181_compatible_character(template: &str) -> bool {
    if !is_classic_compatible_character(template) {
        return false;
    }
    let bare = template.rsplit(':').next().unwrap_or(template);
    if let Some(rest) = bare.strip_prefix("CID_").or_else(|| bare.strip_prefix("cid_")) {
        if let Some(digits) = rest.split('_').next() {
            if let Ok(num) = digits.parse::<u32>() {
                return (1..=30).contains(&num);
            }
        }
    }
    false
}

/// Something a command tried that the rules do not allow, for the cheat detector.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Violation {
    pub kind: &'static str,
    pub detail: String,
}

/// Runs one command against one profile and returns the reply body.
///
/// `seed` supplies the starting `stats.attributes` and `items` for a profile that has never been
/// stored, so the content that already exists elsewhere in the server is not duplicated here.
pub fn run(
    store: &Store,
    caller: &Caller,
    profile_id: &str,
    command: &str,
    body: &Value,
    client_rvn: i64,
    seed: &dyn Fn(&str) -> (Value, Value),
) -> Value {
    run_checked(store, caller, profile_id, command, body, client_rvn, seed).0
}

/// [`run`], and also what the command tried that is not allowed.
pub fn run_checked(
    store: &Store,
    caller: &Caller,
    profile_id: &str,
    command: &str,
    body: &Value,
    client_rvn: i64,
    seed: &dyn Fn(&str) -> (Value, Value),
) -> (Value, Vec<Violation>) {
    run_checked_with_dev_styles(store, caller, profile_id, command, body, client_rvn, seed, &[])
}

pub(crate) struct DevStyle {
    pub(crate) template: &'static str,
    pub(crate) channel: &'static str,
    pub(crate) options: &'static [&'static str],
}

pub(crate) fn run_checked_with_dev_styles(
    store: &Store,
    caller: &Caller,
    profile_id: &str,
    command: &str,
    body: &Value,
    client_rvn: i64,
    seed: &dyn Fn(&str) -> (Value, Value),
    dev_styles: &[DevStyle],
) -> (Value, Vec<Violation>) {
    let mut violations: Vec<Violation> = Vec::new();
    let mut profile = store.load(&caller.scope(), profile_id).unwrap_or_else(|| {
        let (attributes, items) = seed(profile_id);
        fresh(caller, profile_id, attributes, items)
    });
    normalise_items(&mut profile["items"]);
    let mut shared_inventory_changed = false;
    // A hero this build does not have (`HID_Soldier_*` was a guess; the soldier class is
    // `HID_Commando_*`) is dropped, so a profile stored with it is repaired.
    if let Some(items) = profile["items"].as_object_mut() {
        if items.remove("hero-hid_soldier_007_r_t01").is_some() {
            items.insert(
                "hero-hid_commando_007_r_t01".into(),
                json!({ "templateId": "Hero:hid_commando_007_r_t01", "attributes": { "level": 1, "xp": 0, "item_seen": true, "favorite": false, "squad_slot_idx": -1 }, "quantity": 1 }),
            );
            store.save(&caller.scope(), profile_id, &profile);
        }
    }
    // An athena profile stored by an earlier version of this server lacks what a newer seed added
    // (the harvesting tool, the back bling slot ...), and the Locker then shows empty slots. The
    // seed's missing stats and missing items are added; nothing the profile holds is touched.
    if profile_id == "athena" {
        let (seed_attributes, mut seed_items) = seed(profile_id);
        if caller.family == "modern" {
            drop_banners(&mut seed_items);
        }
        if merge_missing_seed(&mut profile, &seed_attributes, &seed_items) {
            store.save(&caller.scope(), profile_id, &profile);
        }
        let caller_scope = caller.scope();
        for sibling_scope in sibling_athena_scopes(caller.account, &caller_scope) {
            if let Some(mut shared) = store.load(&sibling_scope, "athena") {
                normalise_items(&mut shared["items"]);
                if let Some(items) = shared["items"].as_object_mut() {
                    items.retain(|_, item| persistent_locker_template(item).is_some_and(|template| !is_banner_template(template)));
                    let owned: std::collections::HashSet<String> = items.values().filter_map(persistent_locker_template)
                        .map(str::to_ascii_lowercase).collect();
                    if let Some(target_items) = profile["items"].as_object_mut() {
                        target_items.retain(|_, item| {
                            item["attributes"]["retrora_unlock"].as_bool() != Some(true)
                                || !item["templateId"].as_str().is_some_and(|template| owned.contains(&template.to_ascii_lowercase()))
                        });
                    }
                }
                shared_inventory_changed |= merge_missing_seed(&mut profile, &json!({}), &shared["items"]);
            }
        }
    }
    // Sync earned banners (icons, colors, tokens) across `28.01` `@modern` `common_core` and `1.8.1` profiles.
    shared_inventory_changed |= sync_shared_banners(store, caller, profile_id, &mut profile);
    // A story profile stored before heroes were seeded is given them, once.
    if matches!(profile_id, "campaign" | "profile0")
        && !profile["items"]
            .as_object()
            .is_some_and(|m| m.values().any(|i| i["templateId"].as_str().is_some_and(|t| t.starts_with("Hero:"))))
    {
        let mut items = profile["items"].take();
        let mut attributes = profile["stats"]["attributes"].take();
        add_story_defaults(&mut items, &mut attributes, caller.family);
        normalise_items(&mut items);
        profile["items"] = items;
        profile["stats"]["attributes"] = attributes;
        store.save(&caller.scope(), profile_id, &profile);
    }

    let mut changes: Vec<Value> = Vec::new();
    let mut notifications: Vec<Value> = Vec::new();
    let mut touched = shared_inventory_changed;
    let athena_config = (profile_id == "athena").then(crate::remote_config::current);
    // The 28.01 client builds banner item instances from `common_core` only: a banner record in `athena` is found by the
    // locker's validator but has no instance there, so the Platform loadout's banner is reset to the default on every load.
    let athena_unlock: Vec<String> = if caller.family == "modern" {
        caller.unlock.iter().filter(|template| !is_banner_template(template)).cloned().collect()
    } else {
        caller.unlock.to_vec()
    };
    // Items the settings add are in place BEFORE the command runs, so a command that names one of
    // them (equipping a banner or an outfit) is not refused as unowned on the first try.
    if let Some(config) = &athena_config {
        touched |= prune_default_outfits(&mut profile, caller.gameplay.cosmetics == crate::gameplay::Cosmetics::All, caller.unlock);
        touched |= apply_athena_unlocks(&mut profile, &athena_unlock, config);
        if caller.family == "modern" {
            touched |= ensure_christmas_2026_athena(&mut profile, caller.now, caller.account, caller.display);
            touched |= ensure_modern_loadouts(&mut profile);
        }
        if caller.build_major == Some(28) || caller.season == 28 {
            touched |= ensure_season_28_reward_graph(&mut profile, caller.now);
        }
        if caller.build_major == Some(12) || caller.season == 12 {
            touched |= ensure_season_12_athena(&mut profile);
        }
        // Season 1's quest assets are only in Season 1 builds (1.8.1): a later build's client would not know these templates.
        if caller.build_season == Some(1) && caller.family.is_empty() {
            touched |= ensure_athena_dailies(&mut profile, caller.now, &caller.scope());
            touched |= settle_season_one_level(&mut profile);
        }
    } else if matches!(profile_id, "common_core" | "profile0" | "campaign") {
        let banners: Vec<String> = caller.unlock.iter().filter(|t| is_banner_template(t)).cloned().collect();
        touched |= apply_unlocks(&mut profile, banners.iter());
        if profile_id == "common_core" {
            touched |= ensure_gifting_unlocked(&mut profile);
            touched |= ensure_christmas_2026_gift_box(&mut profile, caller.now, caller.account, caller.display);
            if caller.family == "modern" {
                touched |= ensure_modern_default_banners(&mut profile);
                touched |= ensure_modern_gift_box_unlocks(&mut profile);
            }
        }
    }
    let mut pass_vbucks_credit: i64 = 0;
    match command {
        "EquipBattleRoyaleCustomization" => touched |= equip(&mut profile, body, &mut changes, &mut violations),
        "FortRerollDailyQuest" if profile_id == "athena" => touched |= reroll_athena_daily(&mut profile, body, caller.now, &caller.scope()),
        "SetBattleRoyaleBanner" | "SetHomebaseBanner" => {
            let core_banners = modern_core_banners(store, caller, profile_id);
            touched |= set_banner(&mut profile, core_banners.as_ref(), body, &mut changes, &mut violations)
        }
        "SetItemFavoriteStatusBatch" => touched |= set_favorites(&mut profile, body, &mut changes),
        "SetItemFavoriteStatus" => touched |= set_single_favorite(&mut profile, body, &mut changes),
        "MarkItemSeen" => touched |= mark_seen(&mut profile, body, &mut changes),
        "RemoveGiftBox" => touched |= remove_gift_boxes(&mut profile, body, &mut changes),
        "SetReceiveGiftsEnabled" if profile_id == "common_core" => {
            let on = body["bReceiveGifts"].as_bool().unwrap_or(true);
            attributes_mut(&mut profile).insert("allowed_to_receive_gifts".into(), json!(on));
            changes.push(json!({ "changeType": "statModified", "name": "allowed_to_receive_gifts", "value": on }));
            touched = true;
        }
        "SetMtxPlatform" if matches!(profile_id, "common_core" | "campaign" | "profile0") => {
            let requested = body["newPlatform"].as_str().unwrap_or("").trim();
            let valid = matches!(
                requested,
                "Epic" | "EpicPC" | "EpicPCKorea" | "Live" | "PSN" | "Switch" | "IOSAppStore" | "GooglePlay" | "Shared"
            );
            if valid {
                attributes_mut(&mut profile).insert("current_mtx_platform".into(), json!(requested));
                changes.push(json!({ "changeType": "statModified", "name": "current_mtx_platform", "value": requested }));
                touched = true;
            }
        }
        "SetAffiliateName" if profile_id == "common_core" => {
            let requested = body["affiliateName"].as_str().unwrap_or("").trim();
            let (slug, aff_id) = if requested.is_empty() {
                (String::new(), String::new())
            } else if let Some(code) = creator_code(requested) {
                (code.slug, code.id)
            } else {
                (String::new(), String::new())
            };
            if requested.is_empty() || !slug.is_empty() {
                let attrs = attributes_mut(&mut profile);
                attrs.insert("mtx_affiliate".into(), json!(slug));
                attrs.insert("mtx_affiliate_id".into(), json!(aff_id));
                attrs.insert("mtx_affiliate_set_time".into(), json!(caller.now));
                changes.push(json!({ "changeType": "statModified", "name": "mtx_affiliate", "value": slug }));
                changes.push(json!({ "changeType": "statModified", "name": "mtx_affiliate_id", "value": aff_id }));
                changes.push(json!({ "changeType": "statModified", "name": "mtx_affiliate_set_time", "value": caller.now }));
                touched = true;
            }
        }
        "PutModularCosmeticLoadout" if profile_id == "athena" => {
            let core_banners = modern_core_banners(store, caller, profile_id);
            touched |= put_modular_loadout(&mut profile, core_banners.as_ref(), body, &mut violations)
        }
        "SetCosmeticLockerSlot" if profile_id == "athena" => {
            touched |= set_cosmetic_locker_slot(&mut profile, body, &mut changes)
        }
        "SetCosmeticLockerBanner" if profile_id == "athena" => {
            touched |= set_cosmetic_locker_banner(&mut profile, body, &mut changes)
        }
        "SetCosmeticLockerName" if profile_id == "athena" => {
            touched |= set_cosmetic_locker_name(&mut profile, body, &mut changes)
        }
        "CopyCosmeticLoadout" if profile_id == "athena" => {
            touched |= copy_cosmetic_loadout(&mut profile, body, &mut changes)
        }
        "DeleteCosmeticLoadout" if profile_id == "athena" => {
            touched |= delete_cosmetic_loadout(&mut profile, body, &mut changes)
        }
        "SetRandomCosmeticLoadoutFlag" if profile_id == "athena" => {
            touched |= set_random_cosmetic_loadout_flag(&mut profile, body, &mut changes)
        }
        "UpdateQuestClientObjectives" if profile_id == "athena" => touched |= advance_client_objectives(&mut profile, body, caller.now),
        "ClaimQuestReward" if profile_id == "athena" => touched |= claim_quest_reward(&mut profile, body, caller.now),
        "ExchangeGameCurrencyForBattlePassOffer" if profile_id == "athena" => {
            touched |= exchange_battle_pass_offer(&mut profile, body, caller.now, &mut changes, &mut pass_vbucks_credit)
        }
        "UnlockRewardNode" if profile_id == "athena" => {
            touched |= unlock_reward_node(&mut profile, body, caller.now, &mut changes, &mut pass_vbucks_credit)
        }
        "ClaimLoginReward" if matches!(profile_id, "profile0" | "campaign") => touched |= claim_login_reward(&mut profile, crate::og::now(), &mut changes, &mut notifications),
        "CreateNewIsland" if profile_id == "creative" => touched |= create_creative_island(&mut profile, body, caller.now, &mut changes),
        "SetCreativePlotMetadata" if profile_id == "creative" => touched |= set_creative_plot_metadata(&mut profile, body, caller.now, &mut changes),
        "DeleteIsland" if profile_id == "creative" => touched |= delete_creative_island(&mut profile, body, &mut changes),
        "DuplicateIsland" if profile_id == "creative" => touched |= duplicate_creative_island(&mut profile, body, caller.now, &mut changes),
        // Reading, refreshing, or a command this server has no behaviour for yet. All are answered
        // with the profile unchanged, which is a valid reply the client accepts; a refusal would
        // be read as the profile being broken.
        _ => {}
    }

    let mut multi_update = Vec::new();
    if pass_vbucks_credit > 0 && profile_id == "athena" {
        let mut core = store.load(&caller.scope(), "common_core").unwrap_or_else(|| {
            let (attributes, items) = seed("common_core");
            fresh(caller, "common_core", attributes, items)
        });
        normalise_items(&mut core["items"]);
        sync_wallet(&mut core, caller.vbucks, caller.gameplay.vbucks == crate::gameplay::VBucks::Infinite, custom_amount(caller));
        apply_bought(&mut core, crate::gameplay::bought_total());
        let core_rvn_before = core["rvn"].as_i64().unwrap_or(0);
        let existed = core["items"].get("Currency:MtxPurchased").is_some();
        let held = core["items"]["Currency:MtxPurchased"]["quantity"].as_i64().unwrap_or(0);
        let new_qty = held.saturating_add(pass_vbucks_credit).min(crate::gameplay::INFINITE_VBUCKS);
        if let Some(entry) = core["items"].get_mut("Currency:MtxPurchased").and_then(Value::as_object_mut) {
            entry.insert("quantity".into(), json!(new_qty));
        } else {
            core["items"]["Currency:MtxPurchased"] = json!({
                "templateId": "Currency:MtxPurchased",
                "attributes": { "platform": "Shared" },
                "quantity": new_qty,
            });
        }
        let core_rvn = core_rvn_before + 1;
        let core_cmd = core["commandRevision"].as_i64().unwrap_or(0) + 1;
        core["rvn"] = json!(core_rvn);
        core["commandRevision"] = json!(core_cmd);
        core["updated"] = json!(caller.now);
        store.save(&caller.scope(), "common_core", &core);
        let change = if existed {
            json!({
                "changeType": "itemQuantityChanged",
                "itemId": "Currency:MtxPurchased",
                "quantity": new_qty,
            })
        } else {
            json!({
                "changeType": "itemAdded",
                "itemId": "Currency:MtxPurchased",
                "item": core["items"]["Currency:MtxPurchased"],
            })
        };
        multi_update.push(json!({
            "profileRevision": core_rvn,
            "profileId": "common_core",
            "profileChangesBaseRevision": core_rvn_before,
            "profileChanges": [change],
            "profileCommandRevision": core_cmd,
        }));
    }

    if let Some(config) = &athena_config {
        // After the command too, so a gift opened just now counts in its bundle.
        // Season 28 only (Winterfest 2023 / 28.01): other modern builds share `@modern` profiles but not this event.
        if caller.build_major == Some(28) {
            touched |= ensure_winterfest_2023(&mut profile, &caller.winterfest, caller.now);
        }
        touched |= apply_pass(&mut profile, caller.gameplay.pass, caller.pass_start_level);
        if caller.build_major == Some(28) || caller.season == 28 {
            touched |= ensure_season_28_reward_graph(&mut profile, caller.now);
        }
        if caller.build_major == Some(12) || caller.season == 12 {
            touched |= ensure_season_12_athena(&mut profile);
        }
        touched |= apply_athena_unlocks(&mut profile, &athena_unlock, config);
        if caller.family == "modern" {
            let removed = drop_banners(&mut profile["items"]);
            touched |= !removed.is_empty();
            move_banners_to_common_core(store, caller, seed, removed);
        }
        if !dev_styles.is_empty() {
            touched |= apply_dev_styles(&mut profile, dev_styles);
        }
        let attrs = attributes_mut(&mut profile);
        if attrs.get("season_num") != Some(&json!(caller.season)) {
            attrs.insert("season_num".into(), json!(caller.season));
            touched = true;
        }
    }
    if profile_id == "common_core" {
        touched |= ensure_access_tokens(&mut profile);
        // The player's own choice, not the global file - see `Caller::founder_pack`.
        if caller.founder_pack {
            touched |= ensure_founder_tokens(&mut profile);
        }
    }
    // Not for the earliest build: with its onboarding quests claimed the client starts its tutorial
    // ("Starting Tutorial...") and waits for a tutorial session that does not exist.
    // Not for the earliest build: with its onboarding quests claimed the client starts its tutorial
    // ("Starting Tutorial...", then a blank cloud screen) and waits for a tutorial session that does not
    // exist; without them it stays on the home base with Heroes open and Play locked by the tutorial.
    if matches!(profile_id, "profile0" | "campaign") && (caller.family != "ot" || std::env::var("RETRORA_OT_QUESTS").is_ok()) {
        touched |= ensure_onboarding(&mut profile, caller.now, caller.family == "ot");
        if caller.family != "ot" {
            touched |= ensure_stw_starter(&mut profile);
        }
    }
    if profile_id == "profile0" && caller.family == "ot" {
        touched |= repair_ot_heroes(&mut profile);
        touched |= ensure_ot_hero_attributes(&mut profile);
    }
    // Banners are account items; which profile the banner editor reads them from is not known, so the
    // account-level ones all hold them.
    if matches!(profile_id, "common_core" | "profile0" | "campaign") {
        let banners: Vec<String> = caller.unlock.iter().filter(|t| is_banner_template(t)).cloned().collect();
        touched |= apply_unlocks(&mut profile, banners.iter());
        if profile_id == "common_core" && caller.family == "modern" {
            touched |= ensure_modern_default_banners(&mut profile);
        }
    }
    // A wallet stored with an earlier platform name is corrected.
    if let Some(coin) = profile["items"].get_mut("Currency:MtxPurchased") {
        if coin["attributes"]["platform"] != "Shared" {
            coin["attributes"]["platform"] = json!("Shared");
            touched = true;
        }
    }
    // The wallet counts the items whose platform is the account's current one or `Shared`
    // (`EFortMtxPlatform`: Epic, Live, PSN, Shared), so the account names its platform.
    if matches!(profile_id, "common_core" | "campaign" | "profile0") {
        let attributes = attributes_mut(&mut profile);
        let has_valid = matches!(
            attributes.get("current_mtx_platform").and_then(Value::as_str),
            Some("Epic" | "EpicPC" | "EpicPCKorea" | "Live" | "PSN" | "Switch" | "IOSAppStore" | "GooglePlay" | "Shared")
        );
        if !has_valid {
            attributes.insert("current_mtx_platform".into(), json!("Epic"));
            touched = true;
        }
    }
    // The wallet is also shown from the sub-game profiles (this client reads V-Bucks out of the
    // campaign profile, not `common_core`), so they carry a copy of the one balance.
    if matches!(profile_id, "campaign" | "profile0" | "athena") {
        touched |= mirror_wallet(store, caller, &mut profile);
    }
    // The sub-game's own profile holds its token too.
    match profile_id {
        // The earliest build has no such item definition (it logs `Failed to find ItemDefinition for AccountItem`).
        "campaign" | "profile0" if caller.family != "ot" => touched |= ensure_token(&mut profile, "Token:campaignaccess"),
        "athena" => touched |= ensure_token(&mut profile, "Token:athenaaccess"),
        _ => {}
    }

    // The wallet is read from the session on every call, so it can never disagree with the shop.
    if profile_id == "common_core" {
        touched |= sync_wallet(&mut profile, caller.vbucks, caller.gameplay.vbucks == crate::gameplay::VBucks::Infinite, custom_amount(caller));
        touched |= apply_bought(&mut profile, crate::gameplay::bought_total());
    }

    let rvn_before = profile["rvn"].as_i64().unwrap_or(0);
    let mut merged_gifts = false;
    if touched {
        profile["rvn"] = json!(rvn_before + 1);
        profile["commandRevision"] = json!(profile["commandRevision"].as_i64().unwrap_or(0) + 1);
        profile["updated"] = json!(caller.now);
        if store.db.is_some() && profile_id == "athena" && caller.family == "modern" {
            merged_gifts = store.save_modern_athena(&caller.scope(), &mut profile);
        } else {
            store.save(&caller.scope(), profile_id, &profile);
        }
        if profile_id == "athena"
            && matches!(command, "EquipBattleRoyaleCustomization" | "PutModularCosmeticLoadout")
            && crate::gameplay::sync_equipped_loadout()
        {
            propagate_shared_equipped(store, caller, &profile);
        }
    } else if store.load(&caller.scope(), profile_id).is_none() {
        store.save(&caller.scope(), profile_id, &profile);
    }

    let rvn = profile["rvn"].as_i64().unwrap_or(0);
    let command_revision = profile["commandRevision"].as_i64().unwrap_or(0);

    // A client that is already at this revision is told only what changed; one that is behind, or
    // has none (`-1`), is sent the whole document. Sending the whole document every time is also
    // correct, and is what a query does.
    let full = merged_gifts || shared_inventory_changed || command == "QueryProfile" || client_rvn != rvn_before || changes.is_empty();
    let profile_changes = if full || command == "QueryProfile" {
        let wire = if caller.family == "ot" { ot_wire_form(&profile) } else { profile.clone() };
        vec![json!({ "changeType": "fullProfileUpdate", "profile": wire })]
    } else {
        changes
    };

    let reply = json!({
        "profileRevision": rvn,
        "profileId": profile_id,
        "profileChangesBaseRevision": rvn_before,
        "profileChanges": profile_changes,
        "profileCommandRevision": command_revision,
        "serverTime": caller.now,
        "responseVersion": 1,
    });
    let mut reply = reply;
    if !multi_update.is_empty() {
        reply["multiUpdate"] = json!(multi_update);
    }
    if !notifications.is_empty() {
        reply["notifications"] = json!(notifications);
    }
    (reply, violations)
}

/// The profile as the earliest client reads it. Measured from its log (2026-10-04): it splits a template
/// id on `.` (`Hero.Class_Commando`, as in its `AssetMigrations.ini`), not on `:`, and a hero's
/// `Mode_Loadouts` is a list of objects, not strings (`JsonValueToUProperty - Attempted to import UStruct
/// from non-object JSON key for property Mode_Loadouts`). Stored profiles keep the `Type:name` form every
/// other build uses; only the copy sent to this client is converted.
fn ot_wire_form(profile: &Value) -> Value {
    let mut out = profile.clone();
    let loadouts: Value = std::env::var("RETRORA_OT_MODELOADOUT")
        .ok()
        .and_then(|t| serde_json::from_str(&t).ok())
        .unwrap_or_else(|| json!([{}]));
    if let Some(items) = out["items"].as_object_mut() {
        for item in items.values_mut() {
            let Some(template) = item["templateId"].as_str().map(str::to_string) else { continue };
            if let Some((kind, name)) = template.split_once(':') {
                item["templateId"] = json!(format!("{kind}.{name}"));
                if kind == "Hero" {
                    item["attributes"]["mode_loadouts"] = loadouts.clone();
                }
            }
        }
    }
    out
}

/// One thing the shop sells, as the purchase needs to see it.
pub struct Offer {
    pub price: i64,
    /// What the purchase grants into `athena`, as the client's own `Type:name` template id.
    pub template_id: String,
    /// V-Bucks this offer grants. Non-zero for a V-Bucks pack, which is free here: the price is
    /// real money upstream and there is no payment on a private server.
    pub vbucks: i64,
    pub extra_grants: Vec<String>,
}

/// Why a purchase was refused: an Epic-style error code and a message the client can show.
pub type Refusal = (&'static str, String);

/// A Support-A-Creator code accepted in the Item Shop (`GET .../affiliates/slug/{slug}` and `SetAffiliateName`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CreatorCode {
    pub slug: String,
    pub display_name: String,
    pub id: String,
}

/// Built-in Support-A-Creator codes (matched case-insensitively), plus optional comma-separated codes from `RETRORA_CREATOR_CODES`.
pub fn creator_code(raw: &str) -> Option<CreatorCode> {
    let key = raw.trim();
    if key.is_empty() {
        return None;
    }
    const BUILTIN: &[(&str, &str, &str)] = &[
        ("hitboyxx23", "HitBoyXx23", "00000000000000000000000000000001"),
    ];
    for &(slug, display, id) in BUILTIN {
        if key.eq_ignore_ascii_case(slug) {
            return Some(CreatorCode {
                slug: slug.to_string(),
                display_name: display.to_string(),
                id: id.to_string(),
            });
        }
    }
    if let Ok(extra) = std::env::var("RETRORA_CREATOR_CODES") {
        for entry in extra.split(',').map(str::trim).filter(|s| !s.is_empty()) {
            if key.eq_ignore_ascii_case(entry) {
                let slug = entry.to_ascii_lowercase();
                return Some(CreatorCode {
                    slug: slug.clone(),
                    display_name: entry.to_string(),
                    id: format!("creator-{slug}"),
                });
            }
        }
    }
    None
}
pub(crate) const PASS_28_TEMPLATE: &str = "AthenaSeason:athenaseason28";
pub(crate) const PASS_28_BUNDLE_OFFER: &str = "1BA21A8F4F9FD6DDDC5942B70C5462BA";
pub(crate) const WINTERFEST_CREW_COSMETICS: [(&str, &str); 3] = [
    ("AthenaCharacter:Character_SkeleProbe", "Skull Scout"),
    ("AthenaBackpack:Backpack_SkeleProbe", "Expert's Bonebag"),
    ("AthenaPickaxe:Pickaxe_SkeleProbe", "Reconner's Reckoning"),
];
pub(crate) const CREW_28_OFFER: &str = "AE1A98314BFD6F057A4D5785916058DD";
pub(crate) const CREW_28_PRICE: i64 = 1_199;
pub(crate) const WINTERFEST_CREW_VBUCKS: i64 = 1000;

pub(crate) fn crew_pack_templates() -> impl Iterator<Item = &'static str> {
    WINTERFEST_CREW_COSMETICS.iter().map(|(template, _)| *template).chain([PASS_28_TEMPLATE])
}

fn preserve_winterfest_crew_pack(profile: &mut Value, saved: &Value) -> bool {
    let marker = "retrora_crew_december_2023";
    if saved["stats"]["attributes"][marker] != true || profile["stats"]["attributes"][marker] == true {
        return false;
    }
    let Some(items) = profile["items"].as_object_mut() else { return false };
    let Some(saved_items) = saved["items"].as_object() else { return false };
    for template in crew_pack_templates() {
        if let Some((id, item)) = saved_items.iter().find(|(_, item)| {
            item["templateId"].as_str().is_some_and(|name| name.eq_ignore_ascii_case(template))
        }) {
            items.insert(id.clone(), item.clone());
        }
    }
    let attributes = attributes_mut(profile);
    attributes.insert(marker.into(), json!(true));
    attributes.insert("book_purchased".into(), json!(true));
    for field in ["rvn", "commandRevision"] {
        let previous = saved[field].as_i64().unwrap_or(0);
        let current = profile[field].as_i64().unwrap_or(0);
        profile[field] = json!(current.max(previous.saturating_add(1)));
    }
    true
}

fn apply_winterfest_crew_pack(profile: &mut Value) -> Result<bool, String> {
    if !profile["items"].is_object() || !profile["stats"]["attributes"].is_object() {
        return Err("The saved Athena profile is invalid.".into());
    }
    if profile["stats"]["attributes"]["retrora_crew_december_2023"] == true {
        return Ok(false);
    }
    normalise_items(&mut profile["items"]);
    let items = profile["items"].as_object_mut().ok_or("The saved Locker is invalid.")?;
    for template in crew_pack_templates() {
        let key = items.iter().find(|(_, item)| {
            item["templateId"].as_str().is_some_and(|owned| owned.eq_ignore_ascii_case(template))
        }).map(|(key, _)| key.clone()).unwrap_or_else(|| template.to_string());
        let item = items.entry(key).or_insert_with(|| json!({
            "templateId": template, "quantity": 1, "attributes": { "item_seen": false, "favorite": false, "variants": [] },
        }));
        item["quantity"] = json!(item["quantity"].as_i64().unwrap_or(0).max(1));
        if let Some(attributes) = item["attributes"].as_object_mut() {
            attributes.remove("retrora_unlock");
        }
    }
    let attributes = attributes_mut(profile);
    attributes.insert("book_purchased".into(), json!(true));
    attributes.insert("retrora_crew_december_2023".into(), json!(true));
    Ok(true)
}

pub(crate) fn grant_winterfest_crew_pack(db: &Db, account_id: i64) -> Result<bool, String> {
    use rusqlite::{OptionalExtension, TransactionBehavior};

    let account = crate::og::render_account_id(account_id);
    let scope = format!("{account}@modern");
    let now = crate::og::iso8601(crate::db::now());
    Store::with_db(db.clone());
    let mut connection = db.lock().map_err(|_| "The account database is unavailable".to_string())?;
    let transaction = connection.transaction_with_behavior(TransactionBehavior::Immediate).map_err(|err| err.to_string())?;
    let raw: Option<String> = transaction.query_row(
        "SELECT body FROM mcp_profiles WHERE account = ?1 AND profile_id = 'athena'",
        [&scope],
        |row| row.get(0),
    ).optional().map_err(|err| err.to_string())?;
    let mut profile = match raw {
        Some(body) => serde_json::from_str::<Value>(&body).map_err(|err| err.to_string())?,
        None => json!({
            "_id": format!("{account}-athena"), "accountId": account, "profileId": "athena",
            "created": now, "updated": now, "version": "retrora_v1", "wipeNumber": 1,
            "rvn": 0, "commandRevision": 0, "items": {}, "stats": { "attributes": {} },
        }),
    };
    if !apply_winterfest_crew_pack(&mut profile)? {
        return Ok(false);
    }
    ensure_season_28_reward_graph(&mut profile, &now);
    profile["rvn"] = json!(profile["rvn"].as_i64().unwrap_or(0).saturating_add(1));
    profile["commandRevision"] = json!(profile["commandRevision"].as_i64().unwrap_or(0).saturating_add(1));
    profile["updated"] = json!(now);
    save_athena_profile(&transaction, &scope, &profile)?;
    crate::api::credit_pack_profile(&transaction, &account, &account, WINTERFEST_CREW_VBUCKS, true, Some(CREW_28_OFFER))?;
    crate::api::credit_pack_profile(&transaction, &scope, &account, WINTERFEST_CREW_VBUCKS, true, Some(CREW_28_OFFER))?;
    transaction.commit().map_err(|err| err.to_string())?;
    Ok(true)
}

fn winterfest_shop_vbucks_amount(offer_id: &str) -> Option<i64> {
    let amount: i64 = offer_id.strip_prefix("offer-vbucks-")?.parse().ok()?;
    crate::gameplay::WINTERFEST_PACKS.contains(&amount).then_some(amount)
}

fn native_shop_vbucks_pack_hold(caller: &Caller, offer_id: &str) -> bool {
    caller.build_major == Some(28)
        && caller.family == "modern"
        && caller.gameplay.vbucks == crate::gameplay::VBucks::Shop
        && winterfest_shop_vbucks_amount(offer_id).is_some()
}

fn pending_vbucks_purchase_reply(store: &Store, caller: &Caller) -> Value {
    let core_rvn = store
        .load(&caller.scope(), "common_core")
        .map(|core| core["rvn"].as_i64().unwrap_or(0))
        .unwrap_or(0);
    json!({
        "profileRevision": core_rvn,
        "profileId": "common_core",
        "profileChangesBaseRevision": core_rvn,
        "profileChanges": [],
        "profileCommandRevision": core_rvn,
        "serverTime": caller.now,
        "responseVersion": 1,
    })
}

/// `PurchaseCatalogEntry`: pays for an offer out of `common_core` and grants it into `athena`.
///
/// Both profiles are changed and saved together. The reply is for `common_core`, the profile the
/// command was sent to, and carries the `athena` change in `multiUpdate` plus a `CatalogPurchase`
/// notification, which is what makes the client show the item as bought rather than re-query.
pub fn purchase(
    store: &Store,
    caller: &Caller,
    body: &Value,
    seed: &dyn Fn(&str) -> (Value, Value),
    catalog: &dyn Fn(&str) -> Option<Offer>,
) -> Result<Value, Refusal> {
    let offer_id = body["offerId"].as_str().unwrap_or("");
    let Some(offer) = catalog(offer_id) else {
        return Err((
            "errors.com.epicgames.modules.catalog.offer_not_found",
            format!("There is no offer {offer_id}."),
        ));
    };
    let crew = offer_id.eq_ignore_ascii_case(CREW_28_OFFER);
    if crew && (caller.family != "modern" || caller.build_major != Some(28)
        || body.get("purchaseQuantity").is_some_and(|count| count.as_i64() != Some(1))
        || body.get("currency").is_some_and(|currency| currency != "MtxCurrency" && currency != "RealMoney"))
    {
        return Err(("errors.com.epicgames.modules.profile.invalid_expected_price", "Refresh the Crew Pack offer and try again.".into()));
    }
    let pass = offer.template_id == PASS_28_TEMPLATE;
    let battle_stars = offer.template_id.eq_ignore_ascii_case("Token:AthenaBattleStar")
        && (caller.build_major == Some(28) || caller.season == 28 || caller.family == "modern");
    let max_qty = if battle_stars { 200 } else { 100 };
    let mut quantity = body["purchaseQuantity"].as_i64().unwrap_or(0);
    if quantity <= 0 {
        quantity = if battle_stars && offer.price > 0 {
            body["expectedTotalPrice"]
                .as_i64()
                .filter(|expected| *expected >= offer.price && expected % offer.price == 0)
                .map(|expected| expected / offer.price)
                .unwrap_or(1)
        } else {
            1
        };
    }
    if !(1..=max_qty).contains(&quantity) || (offer.vbucks == 0 && quantity != 1 && !battle_stars) {
        return Err(("errors.com.epicgames.modules.profile.invalid_quantity", "Enter a valid purchase quantity.".into()));
    }
    let _purchase = store.purchases.lock().map_err(|_| {
        ("errors.com.epicgames.modules.profile.purchase_failed", "The purchase could not be started.".into())
    })?;
    if offer.vbucks > 0 {
        if native_shop_vbucks_pack_hold(caller, offer_id) {
            return Ok(pending_vbucks_purchase_reply(store, caller));
        }
        return Ok(grant_vbucks(store, caller, seed, offer.vbucks * quantity, &offer.template_id));
    }
    let total = offer.price * quantity;
    if let Some(expected) = body["expectedTotalPrice"].as_i64().filter(|price| *price >= 0) {
        let stars_unit_price_match = battle_stars && expected == offer.price;
        if expected != total && !stars_unit_price_match {
            if caller.build_major == Some(28) {
                return Err((
                    "errors.com.epicgames.mcpcataloghelper.catalog_out_of_date",
                    "Prices and offers may have changed. Please try your purchase again.".into(),
                ));
            }
            return Err((
                "errors.com.epicgames.modules.profile.invalid_expected_price",
                format!("The price is {total}, not {expected}."),
            ));
        }
    }

    let load = |id: &str| {
        let stored = store.load(&caller.scope(), id);
        let revision = stored.as_ref().and_then(|profile| profile["rvn"].as_i64());
        let mut p = stored.unwrap_or_else(|| {
            let (attributes, items) = seed(id);
            fresh(caller, id, attributes, items)
        });
        normalise_items(&mut p["items"]);
        (p, revision)
    };
    let (mut core, core_revision) = load("common_core");
    sync_wallet(&mut core, caller.vbucks, caller.gameplay.vbucks == crate::gameplay::VBucks::Infinite, custom_amount(caller));
    apply_bought(&mut core, crate::gameplay::bought_total());
    let (mut athena, athena_revision) = load("athena");

    let grant_templates: Vec<&str> = std::iter::once(offer.template_id.as_str())
        .chain(offer.extra_grants.iter().map(String::as_str))
        .filter(|t| !t.is_empty())
        .collect();
    let shared_athena = (caller.family == "modern").then(|| store.load(caller.account, "athena")).flatten();
    let all_owned = !grant_templates.is_empty() && grant_templates.iter().all(|tmpl| {
        owns(&athena, tmpl)
            || shared_athena.as_ref().is_some_and(|profile| {
                profile["items"].as_object().is_some_and(|items| {
                    items.values().filter_map(persistent_locker_template).any(|owned| owned.eq_ignore_ascii_case(tmpl))
                })
            })
    });
    if !battle_stars && ((crew && athena["stats"]["attributes"]["retrora_crew_december_2023"] == true)
        || all_owned
        || (pass && caller.gameplay.pass == crate::gameplay::Pass::Unlocked))
    {
        return Err((
            "errors.com.epicgames.modules.profile.item_already_owned",
            "You already own that item.".into(),
        ));
    }
    let held = core["items"]["Currency:MtxPurchased"]["quantity"].as_i64().unwrap_or(0);
    // Crew is a RealMoney offer ($11.99 in cents); never debit that cent amount from V-Bucks.
    let mtx_cost = if crew { 0 } else { total };
    if mtx_cost > 0 && held < mtx_cost {
        return Err((
            "errors.com.epicgames.modules.profile.not_enough_mtx",
            format!("You need {mtx_cost} V-Bucks and have {held}."),
        ));
    }

    let left = held.saturating_sub(mtx_cost) + if crew { WINTERFEST_CREW_VBUCKS } else { 0 };
    core["items"]["Currency:MtxPurchased"]["quantity"] = json!(left);
    if crew {
        let attrs = attributes_mut(&mut core);
        let iap = attrs.entry("in_app_purchases".to_string()).or_insert_with(|| json!({}));
        let counts = iap.as_object_mut().unwrap().entry("fulfillmentCounts".to_string()).or_insert_with(|| json!({}));
        let prev = counts.get(CREW_28_OFFER).and_then(Value::as_i64).unwrap_or(0);
        counts[CREW_28_OFFER] = json!(prev + 1);
    }
    let mut athena_changes = Vec::new();
    let mut loot = Vec::new();
    if crew {
        let had_pass = athena["items"].get(PASS_28_TEMPLATE).is_some();
        apply_winterfest_crew_pack(&mut athena).map_err(|message| ("errors.com.epicgames.modules.profile.purchase_failed", message))?;
        ensure_season_28_reward_graph(&mut athena, caller.now);
        if !had_pass {
            let stars_now = athena["stats"]["attributes"]["battlestars"].as_i64().unwrap_or(0).saturating_add(5);
            let total_now = athena["stats"]["attributes"]["battlestars_season_total"].as_i64().unwrap_or(0).saturating_add(5).max(stars_now);
            for (name, value) in [("battlestars", stars_now), ("battlestars_season_total", total_now)] {
                attributes_mut(&mut athena).insert(name.into(), json!(value));
                athena_changes.push(json!({ "changeType": "statModified", "name": name, "value": value }));
            }
            grant_pass_style(&mut athena, "AthenaCharacter:Character_VoidRedemption_Rebel", "Progressive", "Stage1", &mut athena_changes);
            grant_pass_reward_item(&mut athena, "Token:Athena_S28_PremiumBPRewardsGate_Token", 1, &mut athena_changes);
            grant_pass_reward_item(&mut athena, "ChallengeBundleSchedule:Season28_BPCharacter_Schedule", 1, &mut athena_changes);
            let purchased_value = {
                let attrs = attributes_mut(&mut athena);
                let entry = attrs.entry("purchased_bp_offers".to_string()).or_insert_with(|| json!([]));
                if !entry.is_array() {
                    *entry = json!([]);
                }
                let list = entry.as_array_mut().unwrap();
                if !list.iter().any(|v| v.as_str() == Some("DACA132D4F43058A55C8F1BB95FC9DEA")) {
                    list.push(json!("DACA132D4F43058A55C8F1BB95FC9DEA"));
                }
                entry.clone()
            };
            athena_changes.push(json!({ "changeType": "statModified", "name": "purchased_bp_offers", "value": purchased_value }));
        }
        for template in crew_pack_templates() {
            if let Some((key, _)) = athena["items"].as_object().and_then(|items| items.iter().find(|(_, item)| {
                item["templateId"].as_str().is_some_and(|id| id.eq_ignore_ascii_case(template))
            })) {
                loot.push(json!({ "itemType": template, "itemGuid": key, "itemProfile": "athena", "quantity": 1 }));
            }
        }
        loot.push(json!({ "itemType": "Currency:MtxPurchased", "itemGuid": "Currency:MtxPurchased", "itemProfile": "common_core", "quantity": WINTERFEST_CREW_VBUCKS }));
    } else if battle_stars {
        ensure_season_28_reward_graph(&mut athena, caller.now);
        attributes_mut(&mut athena).insert("season_num".into(), json!(caller.season));
        let added = 5 * quantity;
        let prev_level = athena["stats"]["attributes"]["level"].as_i64().unwrap_or(1);
        let prev_book_level = athena["stats"]["attributes"]["book_level"].as_i64().unwrap_or(prev_level);
        let level_gain = (200 - prev_book_level).max(0).min(quantity);
        let level = prev_book_level.saturating_add(level_gain);
        let shown_level = prev_level.max(level);
        let account_level = athena["stats"]["attributes"]["accountLevel"].as_i64().unwrap_or(prev_level).saturating_add(level_gain).max(shown_level);
        let stars = athena["stats"]["attributes"]["battlestars"].as_i64().unwrap_or(0).saturating_add(added);
        let season_total = athena["stats"]["attributes"]["battlestars_season_total"].as_i64().unwrap_or(0).saturating_add(added).max(stars);
        for (name, value) in [
            ("battlestars", stars),
            ("battlestars_season_total", season_total),
            ("book_level", level),
            ("level", shown_level),
            ("accountLevel", account_level),
        ] {
            attributes_mut(&mut athena).insert(name.into(), json!(value));
            athena_changes.push(json!({ "changeType": "statModified", "name": name, "value": value }));
        }
        loot.push(json!({ "itemType": "Token:AthenaBattleStar", "itemGuid": "Token:AthenaBattleStar", "itemProfile": "athena", "quantity": added }));
    } else if pass {
        let item = json!({
            "templateId": PASS_28_TEMPLATE,
            "attributes": { "item_seen": false, "favorite": false, "variants": [] },
            "quantity": 1,
        });
        athena["items"][PASS_28_TEMPLATE] = item.clone();
        athena_changes.push(json!({ "changeType": "itemAdded", "itemId": PASS_28_TEMPLATE, "item": item }));
        loot.push(json!({ "itemType": PASS_28_TEMPLATE, "itemGuid": PASS_28_TEMPLATE, "itemProfile": "athena", "quantity": 1 }));
        attributes_mut(&mut athena).insert("book_purchased".into(), json!(true));
        athena_changes.push(json!({ "changeType": "statModified", "name": "book_purchased", "value": true }));
        ensure_season_28_reward_graph(&mut athena, caller.now);
        if let Some(graph) = athena["items"].get(SEASON_28_REWARD_GRAPH_ID).cloned() {
            athena_changes.push(json!({ "changeType": "itemAdded", "itemId": SEASON_28_REWARD_GRAPH_ID, "item": graph }));
        }
        if offer_id.eq_ignore_ascii_case(PASS_28_BUNDLE_OFFER) {
            let book_level = athena["stats"]["attributes"]["book_level"].as_i64().unwrap_or(1).saturating_add(25).min(200);
            let level = athena["stats"]["attributes"]["level"].as_i64().unwrap_or(1).max(book_level);
            for (name, value) in [("book_level", book_level), ("level", level)] {
                attributes_mut(&mut athena).insert(name.into(), json!(value));
                athena_changes.push(json!({ "changeType": "statModified", "name": name, "value": value }));
            }
        }
        {
            let grant_stars = if offer_id.eq_ignore_ascii_case(PASS_28_BUNDLE_OFFER) { 125 } else { 5 };
            let stars_now = athena["stats"]["attributes"]["battlestars"].as_i64().unwrap_or(0).saturating_add(grant_stars);
            let total_now = athena["stats"]["attributes"]["battlestars_season_total"].as_i64().unwrap_or(0).saturating_add(grant_stars).max(stars_now);
            for (name, value) in [("battlestars", stars_now), ("battlestars_season_total", total_now)] {
                attributes_mut(&mut athena).insert(name.into(), json!(value));
                athena_changes.push(json!({ "changeType": "statModified", "name": name, "value": value }));
            }
            grant_pass_style(&mut athena, "AthenaCharacter:Character_VoidRedemption_Rebel", "Progressive", "Stage1", &mut athena_changes);
            grant_pass_reward_item(&mut athena, "Token:Athena_S28_PremiumBPRewardsGate_Token", 1, &mut athena_changes);
            grant_pass_reward_item(&mut athena, "ChallengeBundleSchedule:Season28_BPCharacter_Schedule", 1, &mut athena_changes);
            let purchased_value = {
                let attrs = attributes_mut(&mut athena);
                let entry = attrs.entry("purchased_bp_offers".to_string()).or_insert_with(|| json!([]));
                if !entry.is_array() {
                    *entry = json!([]);
                }
                let list = entry.as_array_mut().unwrap();
                if !list.iter().any(|v| v.as_str() == Some("DACA132D4F43058A55C8F1BB95FC9DEA")) {
                    list.push(json!("DACA132D4F43058A55C8F1BB95FC9DEA"));
                }
                entry.clone()
            };
            athena_changes.push(json!({ "changeType": "statModified", "name": "purchased_bp_offers", "value": purchased_value }));
        }
    } else {
        if !offer.template_id.is_empty() && !owns(&athena, &offer.template_id) {
            let item = json!({
                "templateId": offer.template_id,
                "attributes": { "item_seen": false, "favorite": false, "variants": [] },
                "quantity": 1,
            });
            athena["items"][&offer.template_id] = item.clone();
            athena_changes.push(json!({ "changeType": "itemAdded", "itemId": offer.template_id, "item": item }));
            loot.push(json!({ "itemType": offer.template_id, "itemGuid": offer.template_id, "itemProfile": "athena", "quantity": 1 }));
        }
        for extra in &offer.extra_grants {
            if extra.is_empty() || owns(&athena, extra) {
                continue;
            }
            let extra_item = json!({
                "templateId": extra,
                "attributes": { "item_seen": false, "favorite": false, "variants": [] },
                "quantity": 1,
            });
            athena["items"][extra] = extra_item.clone();
            athena_changes.push(json!({ "changeType": "itemAdded", "itemId": extra, "item": extra_item }));
            loot.push(json!({ "itemType": extra, "itemGuid": extra, "itemProfile": "athena", "quantity": 1 }));
        }
    }

    if let Some(mirrored) = athena["items"].get_mut("Currency:MtxPurchased").and_then(Value::as_object_mut) {
        mirrored.insert("quantity".into(), json!(left));
    }
    for p in [&mut core, &mut athena] {
        p["rvn"] = json!(p["rvn"].as_i64().unwrap_or(0) + 1);
        p["commandRevision"] = json!(p["commandRevision"].as_i64().unwrap_or(0) + 1);
        p["updated"] = json!(caller.now);
    }
    store.save_purchase(&caller.scope(), &core, &athena, core_revision, athena_revision)?;
    if crew || battle_stars {
        athena_changes.insert(0, json!({ "changeType": "fullProfileUpdate", "profile": athena }));
    }

    let core_rvn = core["rvn"].as_i64().unwrap_or(0);
    let athena_rvn = athena["rvn"].as_i64().unwrap_or(0);
    let request_id = body
        .get("clientRequestId")
        .or_else(|| body.get("additionalData").and_then(|d| d.get("clientRequestId")))
        .and_then(Value::as_str)
        .unwrap_or("");
    Ok(json!({
        "profileRevision": core_rvn,
        "profileId": "common_core",
        "profileChangesBaseRevision": core_rvn - 1,
        "profileChanges": [{
            "changeType": "itemQuantityChanged",
            "itemId": "Currency:MtxPurchased",
            "quantity": left,
        }],
        "profileCommandRevision": core["commandRevision"],
        "serverTime": caller.now,
        "multiUpdate": [{
            "profileRevision": athena_rvn,
            "profileId": "athena",
            "profileChangesBaseRevision": athena_rvn - 1,
            "profileChanges": athena_changes,
            "profileCommandRevision": athena["commandRevision"],
        }],
        "notifications": [{
            "type": "CatalogPurchase",
            "primary": true,
            "client_request_id": request_id,
            "lootResult": {
                "items": loot,
            },
        }],
        "responseVersion": 1,
    }))
}

/// `PurchaseMultipleCatalogEntries`: buys one or more offers in a single MCP request (used by
/// Chapter 5 Battle Star / Level purchases and multi-offer checkout widgets).
pub fn purchase_multiple(
    store: &Store,
    caller: &Caller,
    body: &Value,
    seed: &dyn Fn(&str) -> (Value, Value),
    catalog: &dyn Fn(&str) -> Option<Offer>,
) -> Result<Value, Refusal> {
    let entries = body["purchaseInfoList"]
        .as_array()
        .or_else(|| body["offers"].as_array())
        .filter(|list| !list.is_empty())
        .ok_or((
            "errors.com.epicgames.modules.catalog.offer_not_found",
            "No catalog offers were supplied.".to_string(),
        ))?;

    let mut first_base_rvn: Option<i64> = None;
    let mut final_core_rvn: i64 = 0;
    let mut final_core_cmd: Value = json!(0);
    let mut latest_core_changes: Vec<Value> = Vec::new();
    let mut first_athena_base: Option<i64> = None;
    let mut final_athena_rvn: i64 = 0;
    let mut final_athena_cmd: Value = json!(0);
    let mut latest_athena_full: Option<Value> = None;
    let mut merged_athena_changes: Vec<Value> = Vec::new();
    let mut merged_loot: Vec<Value> = Vec::new();

    for entry in entries {
        let reply = purchase(store, caller, entry, seed, catalog)?;
        if first_base_rvn.is_none() {
            first_base_rvn = reply["profileChangesBaseRevision"].as_i64();
        }
        final_core_rvn = reply["profileRevision"].as_i64().unwrap_or(final_core_rvn);
        final_core_cmd = reply["profileCommandRevision"].clone();
        if let Some(changes) = reply["profileChanges"].as_array() {
            latest_core_changes = changes.clone();
        }
        if let Some(update) = reply["multiUpdate"].as_array().and_then(|u| u.first()) {
            if first_athena_base.is_none() {
                first_athena_base = update["profileChangesBaseRevision"].as_i64();
            }
            final_athena_rvn = update["profileRevision"].as_i64().unwrap_or(final_athena_rvn);
            final_athena_cmd = update["profileCommandRevision"].clone();
            if let Some(changes) = update["profileChanges"].as_array() {
                for change in changes {
                    if change["changeType"] == "fullProfileUpdate" {
                        latest_athena_full = Some(change.clone());
                    } else {
                        merged_athena_changes.push(change.clone());
                    }
                }
            }
        }
        if let Some(items) = reply["notifications"][0]["lootResult"]["items"].as_array() {
            merged_loot.extend(items.iter().cloned());
        }
    }
    if let Some(full) = latest_athena_full {
        merged_athena_changes.insert(0, full);
    }

    let request_id = body
        .get("clientRequestId")
        .and_then(Value::as_str)
        .unwrap_or("");
    let mut out = json!({
        "profileRevision": final_core_rvn,
        "profileId": "common_core",
        "profileChangesBaseRevision": first_base_rvn.unwrap_or((final_core_rvn - 1).max(0)),
        "profileChanges": latest_core_changes,
        "profileCommandRevision": final_core_cmd,
        "serverTime": caller.now,
        "notifications": [{
            "type": "CatalogPurchase",
            "primary": true,
            "client_request_id": request_id,
            "lootResult": { "items": merged_loot },
        }],
        "responseVersion": 1,
    });
    if !merged_athena_changes.is_empty() {
        out["multiUpdate"] = json!([{
            "profileRevision": final_athena_rvn,
            "profileId": "athena",
            "profileChangesBaseRevision": first_athena_base.unwrap_or((final_athena_rvn - 1).max(0)),
            "profileChanges": merged_athena_changes,
            "profileCommandRevision": final_athena_cmd,
        }]);
    }
    Ok(out)
}

/// Builds a revision-safe `RedeemRealMoneyPurchases` response for `common_core` so UE's
/// `UMcpProfile::ProcessProfileUpdate` never rejects a base-revision mismatch (`WE HIT A ROADBLOCK`).
pub(crate) fn redeem_real_money_reply(
    store: &Store,
    caller: &Caller,
    client_rvn: i64,
    balance: i64,
    pack_qty: i64,
    was_crew: bool,
    newly_credited: bool,
    seed: &dyn Fn(&str) -> (Value, Value),
) -> Value {
    let mut core = store.load(&caller.scope(), "common_core").unwrap_or_else(|| {
        let (attributes, items) = seed("common_core");
        fresh(caller, "common_core", attributes, items)
    });
    normalise_items(&mut core["items"]);
    let was_missing = if let Some(entry) = core["items"].get_mut("Currency:MtxPurchased").and_then(Value::as_object_mut) {
        entry.insert("quantity".into(), json!(balance));
        false
    } else {
        core["items"]["Currency:MtxPurchased"] = json!({
            "templateId": "Currency:MtxPurchased",
            "attributes": { "platform": "Shared" },
            "quantity": balance,
        });
        true
    };
    let stored_rvn = core["rvn"].as_i64().unwrap_or(1);
    let stored_cmd = core["commandRevision"].as_i64().unwrap_or(stored_rvn);

    // If this pack was already credited on an earlier call and the client already holds this revision,
    // return an empty no-op delta at the client's revision instead of fabricating `rvn - 1` (which
    // UE rejects with a revision mismatch / `WE HIT A ROADBLOCK`).
    if !newly_credited && client_rvn >= 0 && client_rvn >= stored_rvn {
        let mut reply = json!({
            "profileRevision": stored_rvn,
            "profileId": "common_core",
            "profileChangesBaseRevision": stored_rvn,
            "profileChanges": [],
            "profileCommandRevision": stored_cmd,
            "notifications": [],
            "serverTime": caller.now,
            "responseVersion": 1,
        });
        if was_crew {
            let athena_reply = run(store, caller, "athena", "QueryProfile", &json!({}), -1, seed);
            reply["multiUpdate"] = json!([athena_reply]);
        }
        return reply;
    }

    let (base_rvn, next_rvn, next_cmd) = if client_rvn >= 0 {
        let next = stored_rvn.max(client_rvn + 1);
        let cmd = stored_cmd.max(next);
        if next != stored_rvn || cmd != stored_cmd {
            core["rvn"] = json!(next);
            core["commandRevision"] = json!(cmd);
            core["updated"] = json!(caller.now);
            store.save(&caller.scope(), "common_core", &core);
        }
        (client_rvn, next, cmd)
    } else {
        ((stored_rvn - 1).max(0), stored_rvn, stored_cmd)
    };

    let pack_qty = if newly_credited && !was_crew {
        pack_qty.max(0)
    } else {
        0
    };

    // On 28.01/modern, add a pending `GiftBox:gb_rmtoffer` (`EFortGiftWrapType::System`, no
    // pre-message widget) so `FlowStep_TryShowNextGiftBoxes` opens `UFortItemPresentationScreen`
    // directly (`ITEMS ACQUIRED` / `1,000 V-BUCKS`) with no 3D gift box or "YOU RECEIVED A GIFT!".
    let added_giftbox = if newly_credited && !was_crew && pack_qty > 0 && (caller.build_major == Some(28) || caller.family == "modern") {
        let gift_id = format!("vbucks-gift-{next_rvn}-{pack_qty}");
        let gift_item = json!({
            "templateId": "GiftBox:gb_rmtoffer",
            "attributes": {
                "fromAccountId": "",
                "lootList": [{
                    "itemType": "Currency:MtxPurchased",
                    "itemGuid": "Currency:MtxPurchased",
                    "itemProfile": "common_core",
                    "quantity": pack_qty,
                }],
                "params": {},
                "level": 1,
                "giftedOn": caller.now,
            },
            "quantity": 1,
        });
        core["items"][&gift_id] = gift_item.clone();
        core["updated"] = json!(caller.now);
        store.save(&caller.scope(), "common_core", &core);
        Some((gift_id, gift_item))
    } else {
        None
    };

    // Use `fullProfileUpdate` if the client's base revision is missing/drifted or the currency item
    // was just created so `UMcpProfile::ProcessProfileUpdate` cannot reject the delta (`WE HIT A ROADBLOCK`).
    // Otherwise ALWAYS include `statModified: "in_app_purchases"` alongside `itemQuantityChanged` so
    // `28.01`'s `SumFulfillmentCounts` check (`Prev N -> New N+1`) succeeds instead of throwing
    // `errors.com.epicgames.purchase.no_new_entitlements_found` ("WE HIT A ROADBLOCK").
    let profile_changes = if was_missing || (client_rvn >= 0 && next_rvn != client_rvn + 1) {
        vec![json!({
            "changeType": "fullProfileUpdate",
            "profile": core,
        })]
    } else {
        let mut deltas = vec![json!({
            "changeType": "itemQuantityChanged",
            "itemId": "Currency:MtxPurchased",
            "quantity": balance,
        })];
        if let Some(iap) = core["stats"]["attributes"].get("in_app_purchases") {
            deltas.push(json!({
                "changeType": "statModified",
                "name": "in_app_purchases",
                "value": iap,
            }));
        }
        if let Some((gift_id, gift_item)) = added_giftbox {
            deltas.push(json!({
                "changeType": "itemAdded",
                "itemId": gift_id,
                "item": gift_item,
            }));
        }
        deltas
    };

    let notifications = if newly_credited && !was_crew {
        vec![json!({
            "type": "CatalogPurchase",
            "primary": true,
            "lootResult": {
                "items": [{
                    "itemType": "Currency:MtxPurchased",
                    "itemGuid": "Currency:MtxPurchased",
                    "itemProfile": "common_core",
                    "quantity": pack_qty,
                }],
            },
        })]
    } else {
        Vec::new()
    };

    let mut reply = json!({
        "profileRevision": next_rvn,
        "profileId": "common_core",
        "profileChangesBaseRevision": base_rvn,
        "profileChanges": profile_changes,
        "profileCommandRevision": next_cmd,
        "notifications": notifications,
        "serverTime": caller.now,
        "responseVersion": 1,
    });
    if was_crew {
        let athena_reply = run(store, caller, "athena", "QueryProfile", &json!({}), -1, seed);
        reply["multiUpdate"] = json!([athena_reply]);
    }
    reply
}

/// How many gifts one account may send in a day (Epic's own limit).
pub const GIFTS_PER_DAY: usize = 5;

/// `GiftCatalogEntry`: buys an offer for other players. The giver pays the price once per receiver out of `common_core`; each
/// receiver gets the item in their `athena` and a gift box in their `common_core` (`GiftBox:gb_default`, or the wrapping the giver
/// picked) naming the giver, what is inside and the message, which the game opens as a present at their next sign-in. A gift
/// lands in the builds the giver plays (the profiles of the giver's family).
///
/// Refused, with nothing changed: a gift to yourself, to an account that does not exist, to a player who turned gifts off or
/// already owns the item, more than `GIFTS_PER_DAY` in a day, a price that is not the offer's, too few V-Bucks.
pub fn gift(
    store: &Store,
    caller: &Caller,
    body: &Value,
    seed: &dyn Fn(&str) -> (Value, Value),
    catalog: &dyn Fn(&str) -> Option<Offer>,
    account_exists: &dyn Fn(&str) -> bool,
) -> Result<Value, Refusal> {
    let offer_id = body["offerId"].as_str().unwrap_or("");
    let Some(offer) = catalog(offer_id) else {
        return Err(("errors.com.epicgames.modules.catalog.offer_not_found", format!("There is no offer {offer_id}.")));
    };
    if offer.vbucks > 0 {
        return Err(("errors.com.epicgames.modules.gamesubcatalog.gift_not_allowed", "V-Bucks cannot be gifted.".into()));
    }
    let mut receivers: Vec<String> = body["receiverAccountIds"].as_array().map(|ids| ids.iter().filter_map(Value::as_str).map(String::from).collect()).unwrap_or_default();
    receivers.dedup();
    if receivers.is_empty() || receivers.len() > 4 {
        return Err(("errors.com.epicgames.validation.validation_failed", "Pick between one and four players to gift.".into()));
    }
    if receivers.iter().any(|r| r.eq_ignore_ascii_case(caller.account)) {
        return Err(("errors.com.epicgames.modules.gamesubcatalog.gift_recipient_is_self", "You cannot gift yourself.".into()));
    }
    if let Some(unknown) = receivers.iter().find(|r| !account_exists(r)) {
        return Err(("errors.com.epicgames.account.account_not_found", format!("There is no player {unknown}.")));
    }
    let total = offer.price * receivers.len() as i64;
    if let Some(expected) = body["expectedTotalPrice"].as_i64() {
        if expected != total {
            return Err(("errors.com.epicgames.modules.profile.invalid_expected_price", format!("The price is {total}, not {expected}.")));
        }
    }

    let load = |scope: &str, id: &str| {
        let mut p = store.load(scope, id).unwrap_or_else(|| {
            let (attributes, items) = seed(id);
            fresh(caller, id, attributes, items)
        });
        normalise_items(&mut p["items"]);
        p
    };
    let mut core = load(&caller.scope(), "common_core");
    sync_wallet(&mut core, caller.vbucks, caller.gameplay.vbucks == crate::gameplay::VBucks::Infinite, custom_amount(caller));
    apply_bought(&mut core, crate::gameplay::bought_total());

    // The day's gifts so far, from the giver's own history.
    let now = crate::og::now();
    let mut history = attributes_mut(&mut core).get("gift_history").cloned().filter(Value::is_object).unwrap_or_else(|| json!({}));
    let mut sent_times: Vec<i64> = history["retrora_sent_times"].as_array().map(|t| t.iter().filter_map(Value::as_i64).filter(|at| now - at < 86_400).collect()).unwrap_or_default();
    if sent_times.len() + receivers.len() > GIFTS_PER_DAY {
        return Err(("errors.com.epicgames.modules.gamesubcatalog.gift_limit_reached", format!("You can send {GIFTS_PER_DAY} gifts a day. Try again tomorrow.")));
    }

    let mut theirs = Vec::new();
    for receiver in &receivers {
        let scope = caller.scope_of(receiver);
        let their_core = load(&scope, "common_core");
        let their_athena = load(&scope, "athena");
        if let Some(refusal) = receiver_refusal(&their_core, &their_athena, &offer.template_id) {
            return Err(refusal);
        }
        theirs.push((scope, their_core, their_athena));
    }

    let held = core["items"]["Currency:MtxPurchased"]["quantity"].as_i64().unwrap_or(0);
    if held < total {
        return Err(("errors.com.epicgames.modules.profile.not_enough_mtx", format!("You need {total} V-Bucks and have {held}.")));
    }
    let left = held - total;
    core["items"]["Currency:MtxPurchased"]["quantity"] = json!(left);

    let message: String = body["personalMessage"].as_str().unwrap_or("").chars().filter(|c| !c.is_control()).take(100).collect();
    let wrap = body["giftWrapTemplateId"]
        .as_str()
        .filter(|t| t.len() < 80 && t.get(..8).is_some_and(|p| p.eq_ignore_ascii_case("GiftBox:")))
        .unwrap_or("GiftBox:gb_default")
        .to_string();
    for (k, (scope, mut their_core, mut their_athena)) in theirs.into_iter().enumerate() {
        their_athena["items"][&offer.template_id] = json!({ "templateId": offer.template_id, "attributes": { "item_seen": false, "favorite": false, "variants": [] }, "quantity": 1 });
        let mut loot_list = vec![json!({ "itemType": offer.template_id, "itemGuid": offer.template_id, "itemProfile": "athena", "quantity": 1 })];
        for extra in &offer.extra_grants {
            if extra.is_empty() || owns(&their_athena, extra) {
                continue;
            }
            their_athena["items"][extra] = json!({ "templateId": extra, "attributes": { "item_seen": false, "favorite": false, "variants": [] }, "quantity": 1 });
            loot_list.push(json!({ "itemType": extra, "itemGuid": extra, "itemProfile": "athena", "quantity": 1 }));
        }
        let box_id = format!("retrora-gift-{}-{now}-{k}", caller.account);
        their_core["items"][&box_id] = json!({
            "templateId": wrap,
            "attributes": {
                "fromAccountId": caller.account,
                "lootList": loot_list,
                "params": { "userMessage": message },
                "level": 1,
                "giftedOn": caller.now,
            },
            "quantity": 1,
        });
        let their_history = {
            let attrs = attributes_mut(&mut their_core);
            let mut h = attrs.get("gift_history").cloned().filter(Value::is_object).unwrap_or_else(|| json!({}));
            h["num_received"] = json!(h["num_received"].as_i64().unwrap_or(0) + 1);
            h["receivedFrom"][caller.account] = json!(caller.now);
            h
        };
        attributes_mut(&mut their_core).insert("gift_history".into(), their_history);
        for p in [&mut their_core, &mut their_athena] {
            p["rvn"] = json!(p["rvn"].as_i64().unwrap_or(0) + 1);
            p["commandRevision"] = json!(p["commandRevision"].as_i64().unwrap_or(0) + 1);
            p["updated"] = json!(caller.now);
        }
        store.save(&scope, "common_core", &their_core);
        store.save(&scope, "athena", &their_athena);
        history["sentTo"][receivers[k].as_str()] = json!(caller.now);
        sent_times.push(now);
    }
    history["num_sent"] = json!(history["num_sent"].as_i64().unwrap_or(0) + receivers.len() as i64);
    history["retrora_sent_times"] = json!(sent_times);
    attributes_mut(&mut core).insert("gift_history".into(), history.clone());
    core["rvn"] = json!(core["rvn"].as_i64().unwrap_or(0) + 1);
    core["commandRevision"] = json!(core["commandRevision"].as_i64().unwrap_or(0) + 1);
    core["updated"] = json!(caller.now);
    store.save(&caller.scope(), "common_core", &core);
    let rvn = core["rvn"].as_i64().unwrap_or(0);
    Ok(json!({
        "profileRevision": rvn,
        "profileId": "common_core",
        "profileChangesBaseRevision": rvn - 1,
        "profileChanges": [
            { "changeType": "itemQuantityChanged", "itemId": "Currency:MtxPurchased", "quantity": left },
            { "changeType": "statModified", "name": "gift_history", "value": history },
        ],
        "profileCommandRevision": core["commandRevision"],
        "serverTime": caller.now,
        "responseVersion": 1,
    }))
}

fn receiver_refusal(core: &Value, athena: &Value, template: &str) -> Option<Refusal> {
    if core["stats"]["attributes"]["allowed_to_receive_gifts"] == json!(false) {
        return Some(("errors.com.epicgames.modules.gamesubcatalog.receiver_will_not_accept_gifts", "That player does not accept gifts.".into()));
    }
    if owns(athena, template) {
        return Some(("errors.com.epicgames.modules.gamesubcatalog.gift_recipient_already_owns", "That player already owns this item.".into()));
    }
    None
}

pub(crate) fn gift_receiver_refusal(store: &Store, receiver: &str, family: &str, template: &str) -> Option<Refusal> {
    let scope = if family.is_empty() { receiver.to_string() } else { format!("{receiver}@{family}") };
    let core = store.load(&scope, "common_core").unwrap_or_default();
    let athena = store.load(&scope, "athena").unwrap_or_default();
    receiver_refusal(&core, &athena, template)
}

fn ensure_gifting_unlocked(profile: &mut Value) -> bool {
    let attributes = attributes_mut(profile);
    let mut changed = false;
    for name in ["mfa_enabled", "allowed_to_send_gifts"] {
        if attributes.get(name) != Some(&json!(true)) {
            attributes.insert(name.into(), json!(true));
            changed = true;
        }
    }
    if !attributes.get("allowed_to_receive_gifts").is_some_and(Value::is_boolean) {
        attributes.insert("allowed_to_receive_gifts".into(), json!(true));
        changed = true;
    }
    if !attributes.get("gift_history").is_some_and(Value::is_object) {
        attributes.insert("gift_history".into(), json!({ "num_sent": 0, "sentTo": {}, "num_received": 0, "receivedFrom": {}, "gifts": [] }));
        changed = true;
    }
    changed
}

const CHRISTMAS_2026_ISO: &str = "2026-12-25T00:00:00";
const CHRISTMAS_2026_STAT: &str = "retrora_christmas_2026_gifted";
const CHRISTMAS_2026_BOX_ID: &str = "retrora-christmas-2026-gift";

fn is_christmas_2026_or_later(now: &str) -> bool {
    now.len() >= CHRISTMAS_2026_ISO.len() && &now[..CHRISTMAS_2026_ISO.len()] >= CHRISTMAS_2026_ISO
}

fn christmas_2026_owner(account: &str, display: &str) -> bool {
    account.trim().eq_ignore_ascii_case("hitboyxx23") || display.trim().eq_ignore_ascii_case("hitboyxx23")
}

fn ensure_christmas_2026_athena(profile: &mut Value, now: &str, account: &str, display: &str) -> bool {
    if !is_christmas_2026_or_later(now) {
        return false;
    }
    if profile["stats"]["attributes"][CHRISTMAS_2026_STAT].as_bool() == Some(true) {
        return false;
    }
    let owner = christmas_2026_owner(account, display);
    let mut changed = false;
    if owner {
        for template in [crate::cosmetics::HOPPIN_DIH_TEMPLATE, crate::cosmetics::GALAXY_TRAVIS_TEMPLATE] {
            if !owns(profile, template) {
                profile["items"][template] = json!({
                    "templateId": template,
                    "attributes": { "item_seen": false, "favorite": false, "variants": [] },
                    "quantity": 1,
                });
                changed = true;
            }
        }
    }
    if !owner && !changed {
        return false;
    }
    attributes_mut(profile).insert(CHRISTMAS_2026_STAT.into(), json!(true));
    true
}

fn ensure_christmas_2026_gift_box(profile: &mut Value, now: &str, account: &str, display: &str) -> bool {
    if !is_christmas_2026_or_later(now) {
        return false;
    }
    if profile["stats"]["attributes"][CHRISTMAS_2026_STAT].as_bool() == Some(true) {
        return false;
    }
    let mut loot = Vec::new();
    if christmas_2026_owner(account, display) {
        loot.push(json!({ "itemType": crate::cosmetics::HOPPIN_DIH_TEMPLATE, "itemGuid": crate::cosmetics::HOPPIN_DIH_TEMPLATE, "itemProfile": "athena", "quantity": 1 }));
        loot.push(json!({ "itemType": crate::cosmetics::GALAXY_TRAVIS_TEMPLATE, "itemGuid": crate::cosmetics::GALAXY_TRAVIS_TEMPLATE, "itemProfile": "athena", "quantity": 1 }));
    }
    if loot.is_empty() {
        return false;
    }
    profile["items"][CHRISTMAS_2026_BOX_ID] = json!({
        "templateId": "GiftBox:gb_winterfest",
        "attributes": {
            "fromAccountId": "retrora",
            "lootList": loot,
            "params": { "userMessage": "Gift from Retrora! Merry Christmas!" },
            "level": 1,
            "giftedOn": now,
        },
        "quantity": 1,
    });
    attributes_mut(profile).insert(CHRISTMAS_2026_STAT.into(), json!(true));
    true
}

/// `RemoveGiftBox {giftBoxItemId}` or `{giftBoxItemIds: [...]}`: the game opened a present; its box goes. Only gift boxes are removed.
fn remove_gift_boxes(profile: &mut Value, body: &Value, changes: &mut Vec<Value>) -> bool {
    let mut ids: Vec<String> = body["giftBoxItemIds"].as_array().map(|a| a.iter().filter_map(Value::as_str).map(String::from).collect()).unwrap_or_default();
    if let Some(one) = body["giftBoxItemId"].as_str() {
        ids.push(one.to_string());
    }
    let Some(items) = profile["items"].as_object_mut() else { return false };
    let mut removed = false;
    for id in ids.iter().take(50) {
        if items.get(id).and_then(|i| i["templateId"].as_str()).is_some_and(|t| t.get(..8).is_some_and(|p| p.eq_ignore_ascii_case("GiftBox:"))) {
            items.remove(id);
            changes.push(json!({ "changeType": "itemRemoved", "itemId": id }));
            removed = true;
        }
    }
    removed
}

/// The cheat detector's name for a refused purchase, if the refusal means the request was tampered with.
pub fn purchase_violation(code: &str) -> Option<&'static str> {
    if code.ends_with("invalid_expected_price") {
        Some("price_tamper")
    } else if code.ends_with("offer_not_found") {
        Some("unknown_offer")
    } else if code.ends_with("item_already_owned") {
        Some("soft_already_owned")
    } else {
        None
    }
}

/// Adds V-Bucks to a player's wallet and answers like a purchase of them.
///
/// The one way V-Bucks are added, so there is one place the balance is kept.
pub fn grant_vbucks(
    store: &Store,
    caller: &Caller,
    seed: &dyn Fn(&str) -> (Value, Value),
    amount: i64,
    template_id: &str,
) -> Value {
    let mut core = store.load(&caller.scope(), "common_core").unwrap_or_else(|| {
        let (attributes, items) = seed("common_core");
        fresh(caller, "common_core", attributes, items)
    });
    normalise_items(&mut core["items"]);
    sync_wallet(&mut core, caller.vbucks, caller.gameplay.vbucks == crate::gameplay::VBucks::Infinite, custom_amount(caller));
    apply_bought(&mut core, crate::gameplay::bought_total());
    let held = core["items"]["Currency:MtxPurchased"]["quantity"].as_i64().unwrap_or(0);
    let now_held = held + amount;
    core["items"]["Currency:MtxPurchased"]["quantity"] = json!(now_held);
    core["rvn"] = json!(core["rvn"].as_i64().unwrap_or(0) + 1);
    core["commandRevision"] = json!(core["commandRevision"].as_i64().unwrap_or(0) + 1);
    core["updated"] = json!(caller.now);
    store.save(&caller.scope(), "common_core", &core);
    let rvn = core["rvn"].as_i64().unwrap_or(0);
    json!({
        "profileRevision": rvn,
        "profileId": "common_core",
        "profileChangesBaseRevision": rvn - 1,
        "profileChanges": [{ "changeType": "itemQuantityChanged", "itemId": "Currency:MtxPurchased", "quantity": now_held }],
        "profileCommandRevision": core["commandRevision"],
        "serverTime": caller.now,
        "notifications": [{
            "type": "CatalogPurchase",
            "primary": true,
            "lootResult": { "items": [{
                "itemType": template_id,
                "itemGuid": "Currency:MtxPurchased",
                "itemProfile": "common_core",
                "quantity": amount,
            }] },
        }],
        "responseVersion": 1,
    })
}

/// Adds items to a stored profile if they are not already there; returns how many were new.
///
/// For the chat commands, which run outside a profile request, so there is no seed: a profile that
/// has never been stored cannot be added to, and that is an error the player can act on (open the
/// game's own screens once).
pub fn grant_templates(store: &Store, account: &str, profile_id: &str, templates: &[String], now: &str) -> Result<usize, String> {
    let Some(mut profile) = store.load(account, profile_id) else {
        return Err("Your profile has not been created yet. Open the Locker once, then try again.".into());
    };
    normalise_items(&mut profile["items"]);
    let mut added = 0;
    for template in templates {
        if profile["items"].get(template).is_none() {
            profile["items"][template] = json!({
                "templateId": template,
                "attributes": { "item_seen": false, "favorite": false, "variants": [] },
                "quantity": 1,
            });
            added += 1;
        }
    }
    if added > 0 {
        profile["rvn"] = json!(profile["rvn"].as_i64().unwrap_or(0) + 1);
        profile["commandRevision"] = json!(profile["commandRevision"].as_i64().unwrap_or(0) + 1);
        profile["updated"] = json!(now);
        store.save(account, profile_id, &profile);
    }
    Ok(added)
}

pub fn set_favorite(store: &Store, account: &str, slot: &str, template: &str, now: &str) -> Result<bool, String> {
    let Some((stat, is_list)) = stat_for_slot(slot) else {
        return Err(format!("{slot} is not a Locker slot."));
    };
    let Some(mut profile) = store.load(account, "athena") else { return Ok(false) };
    normalise_items(&mut profile["items"]);
    if !template.is_empty() && !owns(&profile, template) {
        profile["items"][template] = json!({
            "templateId": template,
            "attributes": { "item_seen": true, "favorite": false, "variants": [], "retrora_unlock": true },
            "quantity": 1,
        });
    }
    let attributes = attributes_mut(&mut profile);
    if is_list {
        let mut list: Vec<Value> = attributes.get(stat).and_then(Value::as_array).cloned().unwrap_or_default();
        let len = if slot == "Dance" { 6 } else { 7 };
        while list.len() < len {
            list.push(json!(""));
        }
        list[0] = json!(template);
        attributes.insert(stat.into(), Value::Array(list));
    } else {
        attributes.insert(stat.into(), json!(template));
    }
    profile["rvn"] = json!(profile["rvn"].as_i64().unwrap_or(0) + 1);
    profile["commandRevision"] = json!(profile["commandRevision"].as_i64().unwrap_or(0) + 1);
    profile["updated"] = json!(now);
    store.save(account, "athena", &profile);
    Ok(true)
}

/// Gives the founder tokens (chat unlock, Save the World and Battle Royale access) to a stored
/// profile set. True when anything was new.
pub fn grant_founder(store: &Store, account: &str, now: &str) -> Result<bool, String> {
    let mut any = false;
    for (profile_id, tokens) in [
        ("common_core", &["Token:founderchatunlock", "Token:campaignaccess"][..]),
        ("campaign", &["Token:campaignaccess"][..]),
        ("athena", &["Token:athenaaccess"][..]),
    ] {
        let Some(mut profile) = store.load(account, profile_id) else { continue };
        normalise_items(&mut profile["items"]);
        let mut changed = false;
        for t in tokens {
            changed |= ensure_token(&mut profile, t);
        }
        if changed {
            profile["rvn"] = json!(profile["rvn"].as_i64().unwrap_or(0) + 1);
            profile["commandRevision"] = json!(profile["commandRevision"].as_i64().unwrap_or(0) + 1);
            profile["updated"] = json!(now);
            store.save(account, profile_id, &profile);
            any = true;
        }
    }
    Ok(any)
}

/// Starter Save the World inventory (1.8.1 and later): a few schematics, the account resources and some crafting ingredients, so the Armory,
/// Loot and Skills tabs have something to show. Template ids are asset names from the build's pak (`data/stw-items-1.8.1.json`, made by
/// `tools/stw_items.py`; a test checks every name against it), lower-cased like the heroes. Added once (`retrora_stw_starter`).
pub const STW_STARTER_SCHEMATICS: [&str; 6] = [
    "SID_Assault_Auto_C_Ore_T01",
    "SID_Shotgun_Standard_C_Ore_T01",
    "SID_Edged_Axe_Light_C_Ore_T01",
    "SID_Edged_Sword_Light_C_Ore_T01",
    "SID_Blunt_Light_C_Ore_T01",
    "SID_Piercing_Spear_C_Ore_T01",
];
pub const STW_STARTER_RESOURCES: [(&str, i64); 4] = [("HeroXP", 1000), ("PersonnelXP", 1000), ("SchematicXP", 1000), ("Reagent_C_T01", 50)];
pub const STW_STARTER_INGREDIENTS: [&str; 4] = ["Ingredient_Bacon", "Ingredient_Batteries", "Ingredient_Blastpowder", "Ingredient_Crystal_Quartz"];

fn ensure_stw_starter(profile: &mut Value) -> bool {
    if profile["stats"]["attributes"]["retrora_stw_starter"] == json!(1) {
        return false;
    }
    let Some(items) = profile["items"].as_object_mut() else { return false };
    for name in STW_STARTER_SCHEMATICS {
        let lower = name.to_ascii_lowercase();
        items.entry(format!("schematic-{lower}")).or_insert_with(|| {
            json!({ "templateId": format!("Schematic:{lower}"), "attributes": { "level": 1, "xp": 0, "item_seen": true, "favorite": false }, "quantity": 1 })
        });
    }
    for (name, amount) in STW_STARTER_RESOURCES {
        let lower = name.to_ascii_lowercase();
        items.entry(format!("accountresource-{lower}")).or_insert_with(|| {
            json!({ "templateId": format!("AccountResource:{lower}"), "attributes": {}, "quantity": amount })
        });
    }
    for name in STW_STARTER_INGREDIENTS {
        let lower = name.to_ascii_lowercase();
        items.entry(format!("ingredient-{lower}")).or_insert_with(|| {
            json!({ "templateId": format!("Ingredient:{lower}"), "attributes": {}, "quantity": 20 })
        });
    }
    attributes_mut(profile).insert("retrora_stw_starter".into(), json!(1));
    true
}

/// `ClaimLoginReward`: the daily reward the Save the World front end offers on its first screen. Without an answer the client shows the
/// same "Day 1" panel after every press of Collect. The `daily_rewards` stat (`totalDaysLoggedIn`, `nextDefaultReward`, `lastClaimDate`)
/// moves on once per UTC day, and the reply carries the reward as a `loginReward` notification so the client can play its reveal.
fn claim_login_reward(profile: &mut Value, now: i64, changes: &mut Vec<Value>, notifications: &mut Vec<Value>) -> bool {
    let day = now / 86_400;
    let attributes = attributes_mut(profile);
    let mut daily = attributes.get("daily_rewards").cloned().unwrap_or_else(|| json!({}));
    let last = daily["lastClaimDate"].as_str().and_then(crate::og::parse_iso_day).unwrap_or(-1);
    let mut days = daily["totalDaysLoggedIn"].as_i64().unwrap_or(0);
    let mut next = daily["nextDefaultReward"].as_i64().unwrap_or(0);
    let fresh = last < day;
    if fresh {
        days += 1;
        next += 1;
        daily["totalDaysLoggedIn"] = json!(days);
        daily["nextDefaultReward"] = json!(next);
        daily["lastClaimDate"] = json!(crate::og::iso8601(day * 86_400));
        daily["additionalSchedules"] = daily.get("additionalSchedules").cloned().unwrap_or_else(|| json!({}));
        attributes.insert("daily_rewards".into(), daily.clone());
        changes.push(json!({ "changeType": "statModified", "name": "daily_rewards", "value": daily }));
    }
    notifications.push(json!({
        "type": "daily_rewards",
        "primary": true,
        "daysLoggedIn": days.max(1),
        "items": [{ "itemType": "AccountResource:heroxp", "itemGuid": "daily-reward-xp", "itemProfile": "profile0", "quantity": 300 }],
    }));
    fresh
}

/// `GetMcpTimeForLogin` and `RefreshExpeditions` ask nothing of the profile; they get the same
/// envelope with no changes.
pub fn is_passive(command: &str) -> bool {
    matches!(command, "GetMcpTimeForLogin" | "RefreshExpeditions" | "ClientQuestLogin")
}

/// The client reads `templateId`, `attributes` and `quantity` from every item and logs
/// `Field quantity was not found` / `Json Value of type 'Null' used as a 'Number'` for one that
/// lacks them. A seed written as "what is owned" does not carry all three, so they are filled in
/// here rather than trusted from every seed, and again on load so a profile stored before this
/// existed is repaired.
fn normalise_items(items: &mut Value) {
    if let Some(map) = items.as_object_mut() {
        for (id, item) in map.iter_mut() {
            if !item.is_object() {
                *item = json!({});
            }
            if item.get("templateId").is_none() {
                item["templateId"] = json!(id);
            }
            if !item["attributes"].is_object() {
                item["attributes"] = json!({});
            }
            if !item["quantity"].is_number() {
                item["quantity"] = json!(1);
            }
        }
    }
}

/// Heroes for a new Save the World profile.
///
/// The lobby asks the profile for the player's selected hero and logs `GetOrInitializeHero called
/// with invalid player info!` when there is none. The ids are the client's own: `HID_*` names read
/// out of the 1.8.1 pak, one hero of each of the four classes at the starting tier.
/// The attributes of a story hero item. The earliest builds also name the hero type in
/// `hero_name` (a field the client reads, seen in its name table); which spelling it wants
/// (`Class_Commando` or `Commando`) is tried with `RETRORA_OT_HERO_NAME=full|short`.
fn hero_attributes(hero: &str, family: &str) -> Value {
    let mut a = json!({ "level": 1, "xp": 0, "item_seen": true, "favorite": false, "squad_slot_idx": -1 });
    if family == "ot" {
        let name = match std::env::var("RETRORA_OT_HERO_NAME").as_deref() {
            Ok("short") => hero.trim_start_matches("Class_").to_string(),
            Ok("none") => String::new(),
            _ => hero.to_string(),
        };
        if !name.is_empty() {
            a["hero_name"] = json!(name);
        }
        // The name table of the early client has `mode_loadouts` and `equipped_cosmetics` beside
        // `hero_name`: a hero is in a game mode's loadout when the mode is listed. Which mode names it
        // matches is not known, so several are listed (an unmatched name costs nothing).
        a["mode_loadouts"] = json!(["Default", "Adventure", "Survival", "PvE", "Campaign"]);
        a["equipped_cosmetics"] = json!([]);
    }
    a
}

fn add_story_defaults(items: &mut Value, attributes: &mut Value, family: &str) {
    // The earliest Online Test builds have hero TYPES, not `HID_*` items: `Content/Heroes/Class_<Name>`.
    // What the client wants as the item's template is found by trying; `RETRORA_OT_HEROES` (a
    // comma-separated list of the part after `Hero:`) lets a run try another form without a rebuild.
    let ot: Vec<String> = std::env::var("RETRORA_OT_HEROES")
        .unwrap_or_else(|_| "Class_Outlander,Class_Ninja,Class_Constructor,Class_Commando".into())
        .split(',')
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .collect();
    let later = [
        "hid_outlander_007_r_t01".to_string(),
        "hid_ninja_007_r_t01".to_string(),
        "hid_constructor_007_r_t01".to_string(),
        "hid_commando_007_r_t01".to_string(),
    ];
    let heroes: Vec<String> = if family == "ot" { ot } else { later.to_vec() };
    let Some(map) = items.as_object_mut() else { return };
    let mut first = String::new();
    for hero in heroes {
        let guid = format!("hero-{hero}");
        if first.is_empty() {
            first = guid.clone();
        }
        map.insert(
            guid,
            json!({
                // The early build stores persistent names as `Type.Name` (its Config/Fortnite/AssetMigrations.ini
                // uses `Schematic.Trap_...`, `HeroType` -> `Hero`), where later builds use `Type:Name`.
                // `RETRORA_OT_SEP=.` tries that form on the heroes.
                "templateId": format!("Hero{}{hero}", if family == "ot" { std::env::var("RETRORA_OT_SEP").unwrap_or_else(|_| ":".into()) } else { ":".into() }),
                "attributes": hero_attributes(&hero, family),
                "quantity": 1,
            }),
        );
    }
    // Debug hook for the early client: `RETRORA_OT_EXTRA_ITEMS=Worker:Bogus,Currency:Bogus` adds items with
    // those template ids, to see which kinds the client builds on login (it logs `Failed to find ...
    // with Template` for the ones it builds and cannot resolve).
    if family == "ot" {
        for (n, template) in std::env::var("RETRORA_OT_EXTRA_ITEMS").unwrap_or_default().split(',').filter(|t| t.contains(':')).enumerate() {
            map.insert(format!("extra-{n}"), json!({ "templateId": template.trim(), "attributes": { "level": 1, "item_seen": true }, "quantity": 1 }));
        }
    }
    // The early client's name table holds a `selected` attribute beside `mode_loadouts`; the first
    // hero is the one in use (the party code logs `Failed to serialize hero type from` without one).
    if family == "ot" {
        if let Some(hero) = map.get_mut(&first) {
            hero["attributes"]["selected"] = json!(true);
        }
    }
    map.insert(
        "loadout-1".into(),
        json!({
            "templateId": "CampaignHeroLoadout:defaultloadout",
            "attributes": {
                "loadout_index": 0,
                "crew_members": { "commanderslot": first },
                "team_perk": "",
                "gadgets": [],
            },
            "quantity": 1,
        }),
    );
    if let Some(stats) = attributes.as_object_mut() {
        stats.entry("selected_hero_loadout").or_insert(json!("loadout-1"));
        stats.entry("loadouts").or_insert(json!(["loadout-1"]));
        stats.entry("active_loadout_index").or_insert(json!(0));
        stats.entry("last_applied_loadout").or_insert(json!("loadout-1"));
    }
}

fn fresh(caller: &Caller, profile_id: &str, mut attributes: Value, mut items: Value) -> Value {
    if matches!(profile_id, "campaign" | "profile0") {
        add_story_defaults(&mut items, &mut attributes, caller.family);
        // In the earliest builds `profile0` is also where the wallet lives (there is no `common_core`).
        if caller.family == "ot" {
            if let Some(map) = items.as_object_mut() {
                map.entry("Currency:MtxPurchased").or_insert(json!({ "templateId": "Currency:MtxPurchased", "attributes": { "platform": "Shared" }, "quantity": caller.vbucks }));
            }
        }
    }
    normalise_items(&mut items);
    json!({
        "_id": format!("{}-{}", caller.account, profile_id),
        "created": caller.now,
        "updated": caller.now,
        "rvn": 1,
        "wipeNumber": 1,
        "accountId": caller.account,
        "profileId": profile_id,
        "version": "retrora_v1",
        "items": items,
        "stats": { "attributes": attributes },
        "commandRevision": 1,
    })
}

/// Gives `common_core` the access tokens that say which sub-games the account may open.
///
/// The paks define them as item definitions: `/Game/Items/Tokens/CampaignAccess` (Save the World),
/// `/Game/Items/Tokens/AthenaAccess_Token` (Battle Royale) and `FounderChatUnlock`. Without the
/// campaign token the client shows its "paid Early Access, buy a Founder's Pack" screen for Save
/// the World. Returns true when something had to be added.
fn ensure_access_tokens(profile: &mut Value) -> bool {
    let Some(items) = profile["items"].as_object_mut() else { return false };
    let mut changed = false;
    for template in ["Token:campaignaccess", "Token:athenaaccess", "Token:founderchatunlock"] {
        if !items.contains_key(template) {
            items.insert(
                template.into(),
                json!({ "templateId": template, "attributes": {}, "quantity": 1 }),
            );
            changed = true;
        }
    }
    changed
}

/// The four hero types the early build has (`Content/Heroes/Class_*`).
const OT_HEROES: [&str; 4] = ["Class_Outlander", "Class_Ninja", "Class_Constructor", "Class_Commando"];

/// Puts a stored early-build profile's heroes right: only the four real hero types may be held (a hero
/// whose type the build does not have crashes the client: `Failed to find HeroType for Hero with
/// Template ...`), each exactly once, and the loadout's commander slot must name one of them. The
/// stored profiles of earlier experiments held made-up hero ids. True when something changed.
fn repair_ot_heroes(profile: &mut Value) -> bool {
    let Some(items) = profile["items"].as_object_mut() else { return false };
    let mut changed = false;
    let bad: Vec<String> = items
        .iter()
        .filter(|(_, i)| i["templateId"].as_str().is_some_and(|t| t.starts_with("Hero:") && !OT_HEROES.iter().any(|h| t == format!("Hero:{h}"))))
        .map(|(k, _)| k.clone())
        .collect();
    for key in bad {
        items.remove(&key);
        changed = true;
    }
    // A stored token for an item the build has no definition for.
    if items.remove("Token:campaignaccess").is_some() {
        changed = true;
    }
    // Claimed onboarding quests make this client start its tutorial and wait for a session that does not
    // exist (blank cloud screen), so an earlier experiment's quests are taken out again.
    let quests: Vec<String> = items.keys().filter(|k| k.starts_with("quest-homebaseonboarding") && std::env::var("RETRORA_OT_QUESTS").is_err()).cloned().collect();
    for key in quests {
        items.remove(&key);
        changed = true;
    }
    for hero in OT_HEROES {
        let key = format!("hero-{hero}");
        let template = format!("Hero:{hero}");
        let present = items.values().any(|i| i["templateId"].as_str() == Some(template.as_str()));
        if !present {
            items.insert(key, json!({ "templateId": template, "attributes": hero_attributes(hero, "ot"), "quantity": 1 }));
            changed = true;
        }
    }
    let first = OT_HEROES
        .iter()
        .find_map(|h| items.iter().find(|(_, i)| i["templateId"].as_str() == Some(format!("Hero:{h}").as_str())).map(|(k, _)| k.clone()))
        .unwrap_or_default();
    for item in items.values_mut() {
        if item["templateId"].as_str().is_some_and(|t| t.starts_with("CampaignHeroLoadout:")) {
            let slot = item["attributes"]["crew_members"]["commanderslot"].as_str().unwrap_or("").to_string();
            if slot != first && !first.is_empty() {
                item["attributes"]["crew_members"]["commanderslot"] = json!(first);
                changed = true;
            }
        }
    }
    changed
}

/// Gives the heroes of a stored early-build profile the attributes the seed gives a new one
/// (`hero_name`, `mode_loadouts`, `equipped_cosmetics`, and `selected` on the first hero), because a
/// profile stored before an attribute was added never gets it from the seed. Nothing present is
/// replaced. True when something was added.
fn ensure_ot_hero_attributes(profile: &mut Value) -> bool {
    let Some(items) = profile["items"].as_object_mut() else { return false };
    let mut changed = false;
    let mut first = true;
    let mut ids: Vec<String> = items.iter().filter(|(_, i)| i["templateId"].as_str().is_some_and(|t| t.starts_with("Hero:"))).map(|(k, _)| k.clone()).collect();
    ids.sort();
    for id in ids {
        let template = items[&id]["templateId"].as_str().unwrap_or("").to_string();
        let hero = template.trim_start_matches("Hero:").to_string();
        let wanted = hero_attributes(&hero, "ot");
        let attrs = &mut items.get_mut(&id).unwrap()["attributes"];
        if !attrs.is_object() {
            *attrs = json!({});
        }
        for (k, v) in wanted.as_object().into_iter().flatten() {
            if attrs.get(k).is_none() {
                attrs[k] = v.clone();
                changed = true;
            }
        }
        if first && attrs.get("selected").is_none() {
            attrs["selected"] = json!(true);
            changed = true;
        }
        first = false;
    }
    changed
}

/// Marks the Save the World onboarding quests as claimed. The client logs
/// `bTutorialCompleted: 0` until they are, and keeps its HEROES / SQUADS / ARMORY / SKILLS / LOOT
/// tabs disabled (`DisabledByTutorial`); the names are the quest assets under
/// `Content/Quests/Onboarding`. True when something was added.
fn ensure_onboarding(profile: &mut Value, now: &str, early: bool) -> bool {
    let Some(items) = profile["items"].as_object_mut() else { return false };
    let mut changed = false;
    // The earliest build has only the first two quest assets (`Content/Quests/Onboarding`); it logs
    // `Failed to find QuestDefinition` for the third.
    let wanted = std::env::var("RETRORA_OT_QUESTS").unwrap_or_default();
    let picked: Vec<&str> = wanted.split(',').map(str::trim).filter(|q| !q.is_empty()).collect();
    let quests: &[&str] = if early && !picked.is_empty() {
        &picked
    } else if early {
        &["homebaseonboarding", "homebaseonboardingafteroutpost"]
    } else {
        &["homebaseonboarding", "homebaseonboardingafteroutpost", "homebaseonboardinggrantschematics"]
    };
    for quest in quests.iter().copied() {
        let id = format!("quest-{quest}");
        if !items.contains_key(&id) {
            // Test switch for the early build: `RETRORA_OT_ACTIVE=1` leaves the first quest Active with every
            // objective but the tutorial zone done, which is where a new player really is.
            let active = early && quest == "homebaseonboarding" && std::env::var("RETRORA_OT_ACTIVE").is_ok();
            let mut attributes = json!({
                "quest_state": if active { "Active" } else { "Claimed" },
                "creation_time": now,
                "last_state_change_time": now,
                "level": -1,
                "item_seen": true,
                "sent_new_notification": true,
                "xp_reward_scalar": 1,
                "playlists": [],
            });
            // Each objective's counter, named by its row in `Quests/ObjectiveStatTable`, read from the
            // quest assets of the early build.
            if early {
                let objectives: &[&str] = match quest {
                    "homebaseonboarding" => &[
                        "hbonboarding_buildherobuilding",
                        "hbonboarding_completezone",
                        "hbonboarding_namehomebase",
                        "hbonboarding_recruithero",
                        "hbonboarding_watchsatellitecine",
                    ],
                    _ => &["hbonboarding_watchoutpostunlock"],
                };
                for objective in objectives {
                    if active && *objective == "hbonboarding_completezone" {
                        continue;
                    }
                    attributes[format!("completion_{objective}")] = json!(1);
                }
            }
            items.insert(id, json!({ "templateId": format!("Quest:{quest}"), "attributes": attributes, "quantity": 1 }));
            changed = true;
        }
    }
    changed
}

/// The Founder's Pack tokens the 1.8.1 paks define under `Items/Tokens`: the five pack tiers and
/// the founders' daily reward.
pub const FOUNDER_TOKENS: [&str; 6] = [
    "Token:founderspack_1",
    "Token:founderspack_2",
    "Token:founderspack_3",
    "Token:founderspack_4",
    "Token:founderspack_5",
    "Token:foundersdailyrewardtoken",
];

fn ensure_founder_tokens(profile: &mut Value) -> bool {
    let mut changed = false;
    for t in FOUNDER_TOKENS {
        changed |= ensure_token(profile, t);
    }
    changed
}

/// The amount to hold in the custom mode, or `None` in the others.
fn custom_amount(caller: &Caller) -> Option<i64> {
    (caller.gameplay.vbucks == crate::gameplay::VBucks::Custom).then_some(caller.gameplay.custom_vbucks)
}

/// Copies the V-Bucks balance onto another profile. The balance is the one in the stored
/// `common_core` (what a purchase changes), the infinite amount in that mode, or the starting
/// balance before `common_core` has ever been stored. True when the copy changed.
fn mirror_wallet(store: &Store, caller: &Caller, profile: &mut Value) -> bool {
    mirror_wallet_with(store, caller, profile, crate::gameplay::bought_total())
}

fn mirror_wallet_with(store: &Store, caller: &Caller, profile: &mut Value, bought: i64) -> bool {
    let quantity = if caller.gameplay.vbucks == crate::gameplay::VBucks::Infinite {
        crate::gameplay::INFINITE_VBUCKS
    } else {
        // The balance lives in the stored `common_core`, which a 1.8-era client never asks for, so
        // the packs bought in the launcher are added to it here, once, before it is copied.
        let scope = caller.scope();
        let mut core = store.load(&scope, "common_core");
        if let Some(stored) = core.as_mut() {
            if apply_bought(stored, bought) {
                store.save(&scope, "common_core", stored);
            }
        }
        core.and_then(|core| core["items"]["Currency:MtxPurchased"]["quantity"].as_i64())
            .unwrap_or(custom_amount(caller).unwrap_or(caller.vbucks))
    };
    let Some(items) = profile["items"].as_object_mut() else { return false };
    if items.get("Currency:MtxPurchased").and_then(|c| c["quantity"].as_i64()) == Some(quantity) {
        return false;
    }
    items.insert(
        "Currency:MtxPurchased".into(),
        json!({ "templateId": "Currency:MtxPurchased", "attributes": { "platform": "Shared" }, "quantity": quantity }),
    );
    true
}

/// Adds to `profile` the stats and items of the seed that it does not have yet. A stat is "missing"
/// when its name is absent; an item when no item holds the same template id (any case). Returns
/// whether anything was added.
fn merge_missing_seed(profile: &mut Value, seed_attributes: &Value, seed_items: &Value) -> bool {
    let mut changed = false;
    if let Some(seed) = seed_attributes.as_object() {
        let attributes = attributes_mut(profile);
        for (name, value) in seed {
            if !attributes.contains_key(name) {
                attributes.insert(name.clone(), value.clone());
                changed = true;
            }
        }
    }
    if let (Some(items), Some(seed)) = (profile["items"].as_object_mut(), seed_items.as_object()) {
        let held: std::collections::HashSet<String> = items
            .values()
            .filter_map(|i| i["templateId"].as_str().map(|t| t.to_ascii_lowercase()))
            .collect();
        for (key, item) in seed {
            let template = item["templateId"].as_str().unwrap_or("").to_ascii_lowercase();
            if !template.is_empty() && !held.contains(&template) && !items.contains_key(key) {
                items.insert(key.clone(), item.clone());
                changed = true;
            }
        }
    }
    changed
}

/// Adds one token item to a profile if it is not there. True when it was added.
fn ensure_token(profile: &mut Value, template: &str) -> bool {
    let Some(items) = profile["items"].as_object_mut() else { return false };
    if items.contains_key(template) {
        return false;
    }
    items.insert(template.into(), json!({ "templateId": template, "attributes": {}, "quantity": 1 }));
    true
}

/// Winterfest 2023's Ship It Express gifts (28.01), day by day, as the build's own quests give them
/// (`BattlePassS28_Quests/Items/QuestItems/Winterfest/Winterfest_DailyGifts/Quest_S28_Winterfest_DailyGift_QNN`, read out of the
/// paks into `qa/winterfest-event-properties-ue54.json`). Day 9's pak lists two rewards: the music pack below, and
/// `SparksSong:SID_Placeholder_111`. That Sparks id is Epic's pre-hotfix stub (NeedsHotfix); the real Festival song id never
/// appears in the 28.01 paks or usmap dump, so it is intentionally omitted — do not grant the placeholder into the locker.
const WINTERFEST_2023_GIFTS: [&str; 14] = [
    "AthenaBackpack:Backpack_WinterGift",
    "AthenaDance:Emoji_S20_GG_Ice_Version1",
    "AthenaCharacter:Character_CardboardCrew_Holiday",
    "AthenaSkyDiveContrail:Contrail_WinterFire",
    "HomebaseBannerIcon:BRS25_FortniteStories_Slurp",
    "AthenaGlider:Glider_ModernMilitary_Crisp",
    "AthenaItemWrap:Wrap_WoodsFestive",
    "AthenaDance:SPID_395_Madcubes_Doggo",
    "AthenaMusicPack:MusicPack_197_Winterfest2023",
    "AthenaGlider:Glider_SkullBrite_Cotton",
    "AthenaItemWrap:Wrap_Winterfest23",
    "AthenaCharacter:Character_WeepingWoodsFestive",
    "HomebaseBannerIcon:BRS25_FortniteStories_Slap",
    "AthenaBackpack:BID_A_007_SleepyTimePeely",
];
/// Pak day-9 second reward; never granted (see `WINTERFEST_2023_GIFTS` comment).
#[cfg(test)]
const WINTERFEST_2023_DAY9_SPARKS_PLACEHOLDER: &str = "SparksSong:SID_Placeholder_111";
const WINTERFEST_2023_SCHEDULE: &str = "S28_Winterfest_DailyGift_Schedule";
const WINTERFEST_2023_BUNDLE: &str = "QuestBundle_Event_S28_Winterfest_DailyGifts";
const WINTERFEST_2023_EVENT_SCHEDULE: &str = "Season28_Winterfest_Schedule";

/// The rest of Winterfest 2023's quest tab: the three bundles `Season28_Winterfest_Schedule` grants `OnScheduleGranted`, and
/// for each the quests it gives straight away (`GrantWithBundle`) or on a day of the event (`DaysFromEventStart`), read out of
/// the 28.01 paks into `qa/winterfest-event-properties-ue54.json`. Quests the bundles mark `Manually` are left out: those are
/// the later links of a chain, given by the quest before them, not by the bundle.
const WINTERFEST_2023_EVENT_BUNDLES: [(&str, &[(&str, i64)]); 3] = [
    ("QuestBundle_S28_Winterfest_Bonus", &[("Quest_S28_Winterfest_CompleteQuests_Q03", 0), ("Quest_S28_Winterfest_CompleteQuests_Q04", 0)]),
    (
        "QuestBundle_S28_Winterfest_StandardQuests",
        &[
            ("Quest_S28_Winterfest_Crew_Q01", 0),
            ("Quest_S28_Winterfest_W1_P1_Q01", 0),
            ("Quest_S28_Winterfest_W1_P1_Q05", 0),
            ("Quest_S28_Winterfest_Suppressed_Q01", 0),
            ("Quest_S28_Winterfest_Suppressed_Q02", 0),
            ("Quest_S28_Winterfest_Suppressed_Q03", 0),
            ("Quest_S28_Winterfest_Suppressed_Q04", 0),
            ("Quest_S28_Winterfest_W2_P1_Q01", 5),
            ("Quest_S28_Winterfest_W2_P1_Q02", 5),
            ("Quest_S28_Winterfest_W2_P1_Q03", 5),
            ("Quest_S28_Winterfest_W2_P2_Q01", 8),
            ("Quest_S28_Winterfest_W2_P2_Q02", 8),
            ("Quest_S28_Winterfest_W2_P2_Q03", 8),
            ("Quest_S28_Winterfest_W3_P1_Q01", 12),
            ("Quest_S28_Winterfest_W3_P1_Q02", 12),
            ("Quest_S28_Winterfest_W3_P1_Q03", 12),
            ("Quest_S28_Winterfest_W3_P2_Q01", 15),
            ("Quest_S28_Winterfest_W3_P2_Q02", 15),
            ("Quest_S28_Winterfest_W1_Creative_Q01", 15),
        ],
    ),
    (
        "QuestBundle_S28_Winterfest_Snapshot",
        &[("Quest_S28_Winterfest_Snapshot_P1_Q01", 0), ("Quest_S28_Winterfest_Snapshot_Granter_P2", 1), ("Quest_S28_Winterfest_Snapshot_Granter_P3", 2)],
    ),
];

/// Winterfest Bonus Goals (`QuestBundle_S28_Winterfest_Bonus`): complete 19 Winterfest quests for the Snowglobe Smasher
/// pickaxe (`Pickaxe_Winterfest1`), and finish the Ship It Express Snapshot for one Battle Pass level. Counts and rewards
/// match the live 2023 event (not invented); objective names follow the paks' `<quest>_objN` convention.
const WINTERFEST_2023_BONUS_COMPLETE_QUESTS: &str = "Quest_S28_Winterfest_CompleteQuests_Q03";
const WINTERFEST_2023_BONUS_SNAPSHOT: &str = "Quest_S28_Winterfest_CompleteQuests_Q04";
const WINTERFEST_2023_BONUS_QUESTS_NEEDED: i64 = 19;
const WINTERFEST_2023_SNOWGLOBE_SMASHER: &str = "AthenaPickaxe:Pickaxe_Winterfest1";

/// Manually-unlocked links from `qa/winterfest-event-properties-ue54.json` (`QuestUnlockType::Manually`). Completing the
/// previous quest grants the next. Snapshot P2/P3 heads are started by their Granter quests (day 1 / day 2).
const WINTERFEST_2023_CHAINS: &[&[&str]] = &[
    &[
        "Quest_S28_Winterfest_Snapshot_P1_Q01",
        "Quest_S28_Winterfest_Snapshot_P1_Q02",
        "Quest_S28_Winterfest_Snapshot_P1_Q03",
        "Quest_S28_Winterfest_Snapshot_P1_Q04",
    ],
    &[
        "Quest_S28_Winterfest_Snapshot_P2_Q01",
        "Quest_S28_Winterfest_Snapshot_P2_Q02",
        "Quest_S28_Winterfest_Snapshot_P2_Q03",
        "Quest_S28_Winterfest_Snapshot_P2_Q04",
    ],
    &[
        "Quest_S28_Winterfest_Snapshot_P3_Q01",
        "Quest_S28_Winterfest_Snapshot_P3_Q02",
        "Quest_S28_Winterfest_Snapshot_P3_Q03",
        "Quest_S28_Winterfest_Snapshot_P3_Q04",
    ],
    &[
        "Quest_S28_Winterfest_W1_P1_Q01",
        "Quest_S28_Winterfest_W1_P1_Q02",
        "Quest_S28_Winterfest_W1_P1_Q03",
        "Quest_S28_Winterfest_W1_P1_Q04",
    ],
    &[
        "Quest_S28_Winterfest_W2_P1_Q03",
        "Quest_S28_Winterfest_W2_P1_Q04",
        "Quest_S28_Winterfest_W2_P1_Q05",
        "Quest_S28_Winterfest_W2_P1_Q06",
    ],
    &[
        "Quest_S28_Winterfest_W3_P1_Q03",
        "Quest_S28_Winterfest_W3_P1_Q04",
        "Quest_S28_Winterfest_W3_P1_Q05",
        "Quest_S28_Winterfest_W3_P1_Q06",
    ],
];

/// Snapshot granters unlock the first quest of the next Ship It Express week (`QuestChainLength` 5 = granter + four links).
const WINTERFEST_2023_GRANTERS: &[(&str, &str)] = &[
    ("Quest_S28_Winterfest_Snapshot_Granter_P2", "Quest_S28_Winterfest_Snapshot_P2_Q01"),
    ("Quest_S28_Winterfest_Snapshot_Granter_P3", "Quest_S28_Winterfest_Snapshot_P3_Q01"),
];

/// Objective `Count`s for Snapshot / Standard chain quests, from `qa/winterfest-quest-objectives-ue54.json`
/// (`ModernCosmetics --inspect-event` of the original 28.01 packages). A quest claims only when every listed objective
/// reaches its Count (multi-objective Snapshot links need every `_objN`).
const WINTERFEST_2023_OBJECTIVES: &[(&str, &[(&str, i64)])] = &[
    ("Quest_S28_Winterfest_Snapshot_P1_Q01", &[("Quest_S28_Winterfest_Snapshot_P1_Q01_obj0", 1)]),
    (
        "Quest_S28_Winterfest_Snapshot_P1_Q02",
        &[
            ("Quest_S28_Winterfest_Snapshot_P1_Q02_obj0", 1),
            ("Quest_S28_Winterfest_Snapshot_P1_Q02_obj1", 1),
            ("Quest_S28_Winterfest_Snapshot_P1_Q02_obj2", 1),
            ("Quest_S28_Winterfest_Snapshot_P1_Q02_obj3", 1),
            ("Quest_S28_Winterfest_Snapshot_P1_Q02_obj4", 1),
            ("Quest_S28_Winterfest_Snapshot_P1_Q02_obj5", 1),
        ],
    ),
    ("Quest_S28_Winterfest_Snapshot_P1_Q03", &[("Quest_S28_Winterfest_Snapshot_P1_Q03_obj0", 1)]),
    ("Quest_S28_Winterfest_Snapshot_P1_Q04", &[("Quest_S28_Winterfest_Snapshot_P1_Q04_obj0", 1)]),
    ("Quest_S28_Winterfest_Snapshot_P2_Q01", &[("Quest_S28_Winterfest_Snapshot_P2_Q01_obj0", 3)]),
    ("Quest_S28_Winterfest_Snapshot_P2_Q02", &[("Quest_S28_Winterfest_Snapshot_P2_Q02_obj0", 1)]),
    ("Quest_S28_Winterfest_Snapshot_P2_Q03", &[("Quest_S28_Winterfest_Snapshot_P2_Q03_obj0", 1)]),
    ("Quest_S28_Winterfest_Snapshot_P2_Q04", &[("Quest_S28_Winterfest_Snapshot_P2_Q04_obj0", 1)]),
    ("Quest_S28_Winterfest_Snapshot_P3_Q01", &[("Quest_S28_Winterfest_Snapshot_P3_Q01_obj0", 1)]),
    (
        "Quest_S28_Winterfest_Snapshot_P3_Q02",
        &[
            ("Quest_S28_Winterfest_Snapshot_P3_Q02_obj0", 1),
            ("Quest_S28_Winterfest_Snapshot_P3_Q02_obj1", 1),
            ("Quest_S28_Winterfest_Snapshot_P3_Q02_obj2", 1),
            ("Quest_S28_Winterfest_Snapshot_P3_Q02_obj3", 1),
            ("Quest_S28_Winterfest_Snapshot_P3_Q02_obj4", 1),
            ("Quest_S28_Winterfest_Snapshot_P3_Q02_obj5", 1),
        ],
    ),
    (
        "Quest_S28_Winterfest_Snapshot_P3_Q03",
        &[
            ("Quest_S28_Winterfest_Snapshot_P3_Q03_obj0", 1),
            ("Quest_S28_Winterfest_Snapshot_P3_Q03_obj1", 1),
            ("Quest_S28_Winterfest_Snapshot_P3_Q03_obj2", 1),
            ("Quest_S28_Winterfest_Snapshot_P3_Q03_obj3", 1),
            ("Quest_S28_Winterfest_Snapshot_P3_Q03_obj4", 1),
            ("Quest_S28_Winterfest_Snapshot_P3_Q03_obj5", 1),
        ],
    ),
    ("Quest_S28_Winterfest_Snapshot_P3_Q04", &[("Quest_S28_Winterfest_Snapshot_P3_Q04_obj0", 1)]),
    ("Quest_S28_Winterfest_W1_P1_Q01", &[("Quest_S28_Winterfest_W1_P1_Q01_obj0", 3)]),
    ("Quest_S28_Winterfest_W1_P1_Q02", &[("Quest_S28_Winterfest_W1_P1_Q02_obj0", 7)]),
    ("Quest_S28_Winterfest_W1_P1_Q03", &[("Quest_S28_Winterfest_W1_P1_Q03_obj0", 15)]),
    ("Quest_S28_Winterfest_W1_P1_Q04", &[("Quest_S28_Winterfest_W1_P1_Q04_obj0", 30)]),
    ("Quest_S28_Winterfest_W2_P1_Q03", &[("Quest_S28_Winterfest_W2_P1_Q03_obj0", 2)]),
    ("Quest_S28_Winterfest_W2_P1_Q04", &[("Quest_S28_Winterfest_W2_P1_Q04_obj0", 4)]),
    ("Quest_S28_Winterfest_W2_P1_Q05", &[("Quest_S28_Winterfest_W2_P1_Q05_obj0", 6)]),
    ("Quest_S28_Winterfest_W2_P1_Q06", &[("Quest_S28_Winterfest_W2_P1_Q06_obj0", 8)]),
    ("Quest_S28_Winterfest_W3_P1_Q03", &[("Quest_S28_Winterfest_W3_P1_Q03_obj0", 250)]),
    ("Quest_S28_Winterfest_W3_P1_Q04", &[("Quest_S28_Winterfest_W3_P1_Q04_obj0", 700)]),
    ("Quest_S28_Winterfest_W3_P1_Q05", &[("Quest_S28_Winterfest_W3_P1_Q05_obj0", 1500)]),
    ("Quest_S28_Winterfest_W3_P1_Q06", &[("Quest_S28_Winterfest_W3_P1_Q06_obj0", 2500)]),
];

/// Day `day`'s quest and its one objective (the client reports it done when the gift is opened in the lobby).
fn winterfest_2023_quest(day: usize) -> (String, String) {
    let quest = format!("Quest_S28_Winterfest_DailyGift_Q{day:02}");
    let objective = format!("{quest}_obj0").to_ascii_lowercase();
    (quest, objective)
}

/// Which event bundle owns a Winterfest quest template (without the `Quest:` prefix).
fn winterfest_2023_bundle_for_quest(quest: &str) -> &'static str {
    if quest.contains("CompleteQuests") {
        "QuestBundle_S28_Winterfest_Bonus"
    } else if quest.contains("Snapshot") {
        "QuestBundle_S28_Winterfest_Snapshot"
    } else {
        "QuestBundle_S28_Winterfest_StandardQuests"
    }
}

/// Pak objective Counts for a Snapshot / Standard chain quest, or `None` when that package was not dumped.
fn winterfest_2023_objectives_for(quest: &str) -> Option<&'static [(&'static str, i64)]> {
    WINTERFEST_2023_OBJECTIVES.iter().find(|(name, _)| name.eq_ignore_ascii_case(quest)).map(|(_, objs)| *objs)
}

/// True when every dumped objective on `item` has reached its pak Count.
fn winterfest_2023_objectives_met(item: &Value, quest: &str) -> bool {
    let Some(objs) = winterfest_2023_objectives_for(quest) else {
        return false;
    };
    objs.iter().all(|(objective, need)| {
        let key = format!("completion_{}", objective.to_ascii_lowercase());
        item["attributes"].get(&key).and_then(Value::as_i64).unwrap_or(0) >= *need
    })
}

/// Which gift an objective the client reports belongs to, or `None` when it is not a gift's.
fn winterfest_2023_gift_day(stat: &str) -> Option<usize> {
    let stat = stat.to_ascii_lowercase();
    (1..=WINTERFEST_2023_GIFTS.len()).find(|&day| winterfest_2023_quest(day).1 == stat)
}

/// The quest an objective belongs to, by the paks' own naming: every Winterfest 2023 objective is `<quest>_objN`. A quest the
/// profile holds no `completion_` key for yet is still found, so its first report of progress is not dropped.
fn quest_id_for_objective(stat: &str) -> Option<String> {
    let lowered = stat.to_ascii_lowercase();
    let (quest, index) = lowered.rsplit_once("_obj")?;
    (!index.is_empty() && index.chars().all(|c| c.is_ascii_digit()) && !quest.is_empty()).then(|| quest.to_string())
}

/// One quest item in the shape the client's challenge bundles read. `objective` is the objective the client counts, for the
/// quests whose paks name one; a quest with no known objective is given without a `completion_` key and the client reads it
/// as zero.
fn winterfest_2023_quest_item(quest: &str, objective: Option<&str>, bundle: &str, now: &str) -> Value {
    let mut attributes = json!({
        "creation_time": now, "last_state_change_time": now, "level": -1, "item_seen": false, "playlists": [],
        "sent_new_notification": false, "challenge_bundle_id": bundle, "xp_reward_scalar": 1,
        "challenge_linked_quest_given": "", "quest_pool": "", "quest_state": "Active", "bucket": "",
        "challenge_linked_quest_parent": "", "max_level_bonus": 0, "xp": 0, "quest_rarity": "uncommon", "favorite": false,
    });
    if let Some(objective) = objective {
        attributes[format!("completion_{objective}")] = json!(0);
    }
    json!({ "templateId": format!("Quest:{quest}"), "attributes": attributes, "quantity": 1 })
}

/// One challenge bundle item: the quests it has granted and how many of them are done.
fn winterfest_2023_bundle_item(bundle: &str, schedule: &str, granted: Vec<String>, completed: i64) -> Value {
    let count = granted.len() as i64;
    json!({
        "templateId": format!("ChallengeBundle:{bundle}"),
        "attributes": { "has_unlock_by_completion": false, "num_quests_completed": completed, "level": 0, "grantedquestinstanceids": granted,
            "item_seen": true, "max_allowed_bundle_level": 0, "num_granted_bundle_quests": count, "max_level_bonus": 0,
            "challenge_bundle_schedule_id": schedule, "num_progress_quests_completed": completed, "xp": 0, "favorite": false },
        "quantity": 1,
    })
}

/// One challenge bundle schedule item, holding the bundles it has granted. `first_day` is Retrora's own mark of the day this
/// profile first saw the event, kept on the gift schedule so the calendar and the profile agree.
fn winterfest_2023_schedule_item(schedule: &str, bundles: Vec<&str>, first_day: Option<i64>, now: &str) -> Value {
    let mut item = json!({
        "templateId": format!("ChallengeBundleSchedule:{schedule}"),
        "attributes": { "unlock_epoch": now, "max_level_bonus": 0, "level": 1, "item_seen": true, "xp": 0, "favorite": false,
            "granted_bundles": bundles },
        "quantity": 1,
    });
    if let Some(first_day) = first_day {
        item["attributes"]["retrora_first_day"] = json!(first_day);
    }
    item
}

/// How many of the 14 gifts are open: the player's Winterfest rule when they turned it on, otherwise one a day from the day
/// this profile first saw the event (28.01 is the Winterfest build, so the event is always on in it).
fn winterfest_2023_open(rule: &crate::gameplay::EventRule, first_day: i64, today: i64) -> usize {
    if rule.enabled {
        return crate::gameplay::event_gifts_open(rule, today, WINTERFEST_2023_GIFTS.len());
    }
    ((today - first_day).max(0) as usize + 1).min(WINTERFEST_2023_GIFTS.len())
}

/// The day (since 1970-01-01) the calendar starts `EventFlag.Event_S28_Winterfest` for this account. The gift bundle unlocks
/// quests 2..14 by `DaysFromEventStart`, so the start sits as many days back as the gifts this server has opened: the
/// client's count and the profile's quests then agree. An account with no 28.01 profile yet starts today.
pub fn winterfest_2023_start_day(store: &Store, account: &str, rule: &crate::gameplay::EventRule, today: i64) -> i64 {
    let first_day = store
        .load(&format!("{account}@modern"), "athena")
        .and_then(|profile| profile["items"][WINTERFEST_2023_SCHEDULE]["attributes"]["retrora_first_day"].as_i64())
        .unwrap_or(today);
    today - (winterfest_2023_open(rule, first_day, today).max(1) as i64 - 1)
}

/// Gives a 28.01 athena profile the daily gift schedule, its bundle, and one quest per open gift, in the shapes the
/// client's challenge bundles read. True when something changed.
fn preserve_winterfest_gifts(profile: &mut Value, saved: &Value) -> bool {
    let Some(saved_items) = saved["items"].as_object() else { return false };
    let now = profile["updated"].as_str().unwrap_or_default().to_owned();
    let Some(items) = profile["items"].as_object_mut() else { return false };
    let mut changed = false;
    let mut granted = Vec::new();
    let mut claimed = 0;
    if let Some(schedule) = saved_items.get(WINTERFEST_2023_SCHEDULE) {
        if !items.contains_key(WINTERFEST_2023_SCHEDULE) {
            items.insert(WINTERFEST_2023_SCHEDULE.into(), schedule.clone());
            changed = true;
        }
    }
    for (index, reward) in WINTERFEST_2023_GIFTS.iter().enumerate() {
        let day = index + 1;
        let id = winterfest_2023_quest(day).0.to_ascii_lowercase();
        if let Some(quest) = saved_items.get(&id) {
            let saved_claimed = quest["attributes"]["quest_state"] == "Claimed";
            if !items.contains_key(&id) || (saved_claimed && items[&id]["attributes"]["quest_state"] != "Claimed") {
                items.insert(id.clone(), quest.clone());
                changed = true;
            }
            if saved_claimed {
                let token = format!("Token:athena_s28_winterfest_dailygift_token_d{day}");
                for template in [*reward, token.as_str()] {
                    if let Some(item) = saved_items.get(template) {
                        if !items.contains_key(template) {
                            items.insert(template.into(), item.clone());
                            changed = true;
                        }
                    }
                }
            }
        }
        if let Some(quest) = items.get(&id) {
            if quest["attributes"]["quest_state"] == "Claimed" {
                claimed += 1;
            }
            granted.push(id);
        }
    }
    if changed {
        if items.contains_key(WINTERFEST_2023_SCHEDULE) {
            let bundle = winterfest_2023_bundle_item(WINTERFEST_2023_BUNDLE, WINTERFEST_2023_SCHEDULE, granted, claimed);
            items.insert(WINTERFEST_2023_BUNDLE.into(), bundle);
        }
        sync_winterfest_2023_bonus_goals(items, &now);
        for field in ["rvn", "commandRevision"] {
            let previous = saved[field].as_i64().unwrap_or(0);
            let current = profile[field].as_i64().unwrap_or(0);
            profile[field] = json!(current.max(previous.saturating_add(1)));
        }
    }
    changed
}

pub fn web_winterfest_gifts(connection: &rusqlite::Connection, account: i64, rule: &crate::gameplay::EventRule, now: &str, claim: Option<usize>) -> Result<Option<Value>, String> {
    use rusqlite::{OptionalExtension, Transaction, TransactionBehavior};
    if account <= 0 || crate::og::parse_iso_day(now).is_none() {
        return Err("Invalid Winterfest account or date.".into());
    }
    if claim.is_some_and(|day| !(1..=WINTERFEST_2023_GIFTS.len()).contains(&day)) {
        return Ok(None);
    }
    let key = format!("{account:032x}@modern");
    let transaction = Transaction::new_unchecked(connection, TransactionBehavior::Immediate)
        .map_err(|_| "Could not begin the gift update.")?;
    transaction.execute_batch("CREATE TABLE IF NOT EXISTS mcp_profiles (account TEXT NOT NULL, profile_id TEXT NOT NULL, body TEXT NOT NULL, PRIMARY KEY (account, profile_id));")
        .map_err(|_| "Could not prepare Winterfest profiles.")?;
    let previous: Option<String> = transaction.query_row("SELECT body FROM mcp_profiles WHERE account = ?1 AND profile_id = 'athena'", [&key], |row| row.get(0)).optional()
        .map_err(|_| "Could not load the Winterfest profile.")?;
    let mut profile = match &previous {
        Some(raw) => serde_json::from_str(raw).map_err(|_| "Could not read the Winterfest profile.")?,
        None => json!({"_id": format!("{account:032x}-athena"), "accountId": format!("{account:032x}"), "profileId": "athena", "created": now, "updated": now, "version": "retrora_v1", "rvn": 1, "commandRevision": 1, "wipeNumber": 1, "items": {}, "stats": {"attributes": {"season_num": 28, "level": 1, "xp": 0}}}),
    };
    if !profile["items"].is_object() || !profile["stats"]["attributes"].is_object() {
        return Err("The Winterfest profile is invalid.".into());
    }
    let mut changed = ensure_winterfest_2023(&mut profile, rule, now);
    let items = profile["items"].as_object_mut().ok_or("The Winterfest profile is invalid.")?;
    if let Some(day) = claim {
        if !items.contains_key(&winterfest_2023_quest(day).0.to_ascii_lowercase()) {
            return Ok(None);
        }
        if claim_winterfest_2023_gift(items, day, now) {
            ensure_winterfest_2023(&mut profile, rule, now);
            changed = true;
        }
    }
    let gifts: Vec<_> = (1..=WINTERFEST_2023_GIFTS.len()).map(|day| {
        let quest = &profile["items"][winterfest_2023_quest(day).0.to_ascii_lowercase()];
        let status = if quest.is_null() { "locked" } else if quest["attributes"]["quest_state"] == "Claimed" { "claimed" } else { "available" };
        json!({"day": day, "status": status})
    }).collect();
    if changed || previous.is_none() {
        for field in ["rvn", "commandRevision"] {
            profile[field] = json!(profile[field].as_i64().unwrap_or(0).saturating_add(1));
        }
        profile["updated"] = json!(now);
        transaction.execute("INSERT INTO mcp_profiles (account, profile_id, body) VALUES (?1, 'athena', ?2) ON CONFLICT(account, profile_id) DO UPDATE SET body = excluded.body", [&key, &profile.to_string()])
            .map_err(|_| "Could not save the Winterfest gift.")?;
    }
    transaction.commit().map_err(|_| "Could not finish the gift update.")?;
    Ok(Some(json!({"gifts": gifts})))
}

fn ensure_winterfest_2023(profile: &mut Value, rule: &crate::gameplay::EventRule, now: &str) -> bool {
    let Some(today) = crate::og::parse_iso_day(now) else { return false };
    let mut changed = false;
    let snapshot_level = {
        let Some(items) = profile["items"].as_object_mut() else { return false };
        if !items.contains_key(WINTERFEST_2023_SCHEDULE) {
            items.insert(WINTERFEST_2023_SCHEDULE.into(), winterfest_2023_schedule_item(WINTERFEST_2023_SCHEDULE, vec![WINTERFEST_2023_BUNDLE], Some(today), now));
            changed = true;
        }
        let first_day = items[WINTERFEST_2023_SCHEDULE]["attributes"]["retrora_first_day"].as_i64().unwrap_or(today);
        // A gift the profile already holds stays in the bundle even if the rule now opens fewer, so a present opened while the
        // client's day count ran ahead of this server's is not dropped from the tab.
        let held = (1..=WINTERFEST_2023_GIFTS.len()).filter(|&day| items.contains_key(&winterfest_2023_quest(day).0.to_ascii_lowercase())).max().unwrap_or(0);
        let open = winterfest_2023_open(rule, first_day, today).max(held);
        let mut granted = Vec::new();
        let mut completed = 0;
        for day in 1..=open {
            let (quest, objective) = winterfest_2023_quest(day);
            let id = quest.to_ascii_lowercase();
            if !items.contains_key(&id) {
                items.insert(id.clone(), winterfest_2023_quest_item(&quest, Some(&objective), WINTERFEST_2023_BUNDLE, now));
                changed = true;
            }
            if items[&id]["attributes"]["quest_state"] == "Claimed" {
                completed += 1;
            }
            granted.push(id);
        }
        let bundle = winterfest_2023_bundle_item(WINTERFEST_2023_BUNDLE, WINTERFEST_2023_SCHEDULE, granted, completed);
        if items.get(WINTERFEST_2023_BUNDLE) != Some(&bundle) {
            items.insert(WINTERFEST_2023_BUNDLE.into(), bundle);
            changed = true;
        }
        // The calendar starts the event as many days back as the gifts this server has opened
        // (`winterfest_2023_start_day`), so the day the client counts from is the same one.
        changed |= ensure_winterfest_2023_event_quests(items, open as i64 - 1, now);
        items
            .get(&WINTERFEST_2023_BONUS_SNAPSHOT.to_ascii_lowercase())
            .is_some_and(|quest| quest["attributes"]["quest_state"] == "Claimed")
    };
    // Bonus goal Q04's reward is one Battle Pass level. Marked so a later QueryProfile does not keep adding levels.
    if snapshot_level {
        let attributes = attributes_mut(profile);
        if attributes.get("retrora_winterfest_snapshot_level") != Some(&json!(true)) {
            let level = attributes.get("book_level").and_then(Value::as_i64).unwrap_or(1).saturating_add(1);
            attributes.insert("book_level".into(), json!(level));
            attributes.insert("level".into(), json!(level));
            attributes.insert("retrora_winterfest_snapshot_level".into(), json!(true));
            changed = true;
        }
    }
    changed
}

/// Gives a 28.01 athena profile `Season28_Winterfest_Schedule` and its three bundles, so the Winterfest quest tab holds the
/// event's own quests and not only the daily gifts. `elapsed` is how many days of the event have passed, the same count the
/// client makes from the calendar. True when something changed.
fn ensure_winterfest_2023_event_quests(items: &mut Map<String, Value>, elapsed: i64, now: &str) -> bool {
    let mut changed = false;
    let bundles: Vec<&str> = WINTERFEST_2023_EVENT_BUNDLES.iter().map(|(bundle, _)| *bundle).collect();
    if !items.contains_key(WINTERFEST_2023_EVENT_SCHEDULE) {
        items.insert(WINTERFEST_2023_EVENT_SCHEDULE.into(), winterfest_2023_schedule_item(WINTERFEST_2023_EVENT_SCHEDULE, bundles, None, now));
        changed = true;
    }
    for (bundle, quests) in WINTERFEST_2023_EVENT_BUNDLES {
        for (quest, unlock_day) in quests {
            if *unlock_day > elapsed {
                continue;
            }
            let id = quest.to_ascii_lowercase();
            if !items.contains_key(&id) {
                if winterfest_2023_objectives_for(quest).is_some() {
                    changed |= grant_winterfest_2023_quest(items, quest, now);
                } else {
                    // Bonus goals are Client-counted with `<quest>_obj0` (same convention as the daily gifts); seed the counter so
                    // the quest tab shows 0/N before the first gift is opened.
                    let objective = (*quest == WINTERFEST_2023_BONUS_COMPLETE_QUESTS || *quest == WINTERFEST_2023_BONUS_SNAPSHOT)
                        .then(|| format!("{id}_obj0"));
                    items.insert(id.clone(), winterfest_2023_quest_item(quest, objective.as_deref(), bundle, now));
                    changed = true;
                }
            }
        }
    }
    // Manually links: Claimed previous -> next; Snapshot granters auto-claim and start their week.
    changed |= advance_winterfest_2023_chains(items, now);
    // Bonus goals may claim here (e.g. Snapshot_P1_Q04 already done); rebuild bundle counts after that so the next
    // QueryProfile is not a second write of the same claim.
    changed |= sync_winterfest_2023_bonus_goals(items, now);
    for (bundle, _) in WINTERFEST_2023_EVENT_BUNDLES {
        let mut granted: Vec<String> = items
            .iter()
            .filter(|(_, item)| item["attributes"]["challenge_bundle_id"].as_str() == Some(bundle))
            .map(|(id, _)| id.clone())
            .collect();
        granted.sort();
        let completed = granted
            .iter()
            .filter(|id| items.get(*id).is_some_and(|item| item["attributes"]["quest_state"] == "Claimed"))
            .count() as i64;
        let item = winterfest_2023_bundle_item(bundle, WINTERFEST_2023_EVENT_SCHEDULE, granted, completed);
        if items.get(bundle) != Some(&item) {
            items.insert(bundle.into(), item);
            changed = true;
        }
    }
    changed
}

/// `UpdateQuestClientObjectives`: objectives the client itself counts. Opening a Winterfest 2023 gift is one: the quest is
/// done, so it is claimed and gives its cosmetic and its day's token. Other objectives are counted up to what the body says.
/// Snapshot / Standard chain quests claim when every dumped pak objective reaches its Count.
fn advance_client_objectives(profile: &mut Value, body: &Value, now: &str) -> bool {
    let Some(items) = profile["items"].as_object_mut() else { return false };
    let mut changed = false;
    for step in body["advance"].as_array().into_iter().flatten() {
        let Some(stat) = step["statName"].as_str() else { continue };
        if let Some(day) = winterfest_2023_gift_day(stat) {
            changed |= claim_winterfest_2023_gift(items, day, now);
            continue;
        }
        let count = step["count"].as_i64().unwrap_or(0).max(0);
        let key = format!("completion_{}", stat.to_ascii_lowercase());
        let active = |item: &Value| item["attributes"]["quest_state"] == "Active";
        let held = items.iter().find(|(_, i)| active(i) && i["attributes"].get(&key).is_some()).map(|(k, _)| k.clone());
        let Some(id) = held.or_else(|| quest_id_for_objective(stat).filter(|id| items.get(id).is_some_and(active))) else { continue };
        let template = items[&id]["templateId"].as_str().and_then(|t| t.strip_prefix("Quest:")).unwrap_or("").to_string();
        let capped = winterfest_2023_objectives_for(&template)
            .and_then(|objs| objs.iter().find(|(obj, _)| obj.eq_ignore_ascii_case(stat)).map(|(_, need)| count.min(*need)))
            .unwrap_or(count);
        let attributes = &mut items.get_mut(&id).unwrap()["attributes"];
        if attributes[&key].as_i64() != Some(capped) {
            attributes[&key] = json!(capped);
            changed = true;
        }
        let complete = winterfest_2023_objectives_met(items.get(&id).unwrap(), &template);
        let attributes = &mut items.get_mut(&id).unwrap()["attributes"];
        if complete && attributes["quest_state"] == "Active" {
            attributes["quest_state"] = json!("Claimed");
            attributes["last_state_change_time"] = json!(now);
            changed = true;
        }
    }
    if changed {
        changed |= advance_winterfest_2023_chains(items, now);
        changed |= sync_winterfest_2023_bonus_goals(items, now);
    }
    changed
}

fn claim_quest_reward(profile: &mut Value, body: &Value, now: &str) -> bool {
    let Some(quest_id) = body["questId"].as_str().or_else(|| body["quest"].as_str()).filter(|id| !id.is_empty()) else {
        return false;
    };
    let Some(items) = profile["items"].as_object_mut() else { return false };
    let needle = quest_id.rsplit(':').next().unwrap_or(quest_id);
    let lowered = needle.to_ascii_lowercase();
    if let Some(day) = winterfest_2023_gift_day(&lowered).or_else(|| {
        lowered.strip_prefix("quest_s28_winterfest_dailygift_q").and_then(|rest| rest.get(..2)).and_then(|n| n.parse().ok())
    }) {
        return claim_winterfest_2023_gift(items, day, now);
    }
    let key = items.iter().find(|(key, item)| {
        key.eq_ignore_ascii_case(quest_id)
            || key.eq_ignore_ascii_case(needle)
            || item["templateId"].as_str().is_some_and(|template| {
                template.eq_ignore_ascii_case(quest_id) || template.rsplit(':').next().is_some_and(|id| id.eq_ignore_ascii_case(needle))
            })
    }).map(|(key, _)| key.clone());
    let Some(key) = key else { return false };
    let attributes = &mut items.get_mut(&key).unwrap()["attributes"];
    if attributes["quest_state"] == "Claimed" {
        return false;
    }
    attributes["quest_state"] = json!("Claimed");
    attributes["last_state_change_time"] = json!(now);
    true
}

/// Opens Winterfest 2023's gift for `day`: the quest is claimed and the profile gets the gift and the day's token. The quest
/// is created if the profile does not hold it, so a present the client shows as open is never refused because this server's
/// day count is one behind the client's. True when something changed.
fn claim_winterfest_2023_gift(items: &mut Map<String, Value>, day: usize, now: &str) -> bool {
    let (quest, objective) = winterfest_2023_quest(day);
    let id = quest.to_ascii_lowercase();
    if !items.contains_key(&id) {
        items.insert(id.clone(), winterfest_2023_quest_item(&quest, Some(&objective), WINTERFEST_2023_BUNDLE, now));
    } else if items[&id]["attributes"]["quest_state"] == "Claimed" {
        return false;
    }
    let attributes = &mut items.get_mut(&id).unwrap()["attributes"];
    attributes[format!("completion_{objective}")] = json!(1);
    attributes["quest_state"] = json!("Claimed");
    attributes["last_state_change_time"] = json!(now);
    let token = format!("Token:athena_s28_winterfest_dailygift_token_d{day}");
    for template in [WINTERFEST_2023_GIFTS[day - 1], token.as_str()] {
        if !items.contains_key(template) {
            items.insert(template.into(), json!({ "templateId": template, "attributes": { "item_seen": false, "favorite": false, "variants": [] }, "quantity": 1 }));
        }
    }
    // Opening a present counts toward "Complete Winterfest Quests" (bonus goal Q03).
    sync_winterfest_2023_bonus_goals(items, now);
    true
}

/// How many Winterfest 2023 quests the profile has claimed (gifts and event quests). Bonus goals and Snapshot granters do
/// not count: Epic's "Complete Winterfest Quests" track is the playable quests, not the meta-goals themselves.
fn winterfest_2023_claimed_quest_count(items: &Map<String, Value>) -> i64 {
    items
        .values()
        .filter(|item| {
            item["attributes"]["quest_state"] == "Claimed"
                && item["templateId"].as_str().is_some_and(|template| {
                    let Some(name) = template.strip_prefix("Quest:") else { return false };
                    name.starts_with("Quest_S28_Winterfest_")
                        && !name.contains("CompleteQuests")
                        && !name.contains("Granter")
                })
        })
        .count() as i64
}

/// Keeps Winterfest Bonus Goals in step with claimed gifts and event quests. Q03 ("Complete Winterfest Quests", need 19)
/// grants `AthenaPickaxe:Pickaxe_Winterfest1`. Q04 ("Complete the Ship It Express Snapshot", need 1) flips when the first
/// Snapshot chain ends (`Snapshot_P1_Q04` claimed); the Battle Pass level itself is applied by `ensure_winterfest_2023`.
fn sync_winterfest_2023_bonus_goals(items: &mut Map<String, Value>, now: &str) -> bool {
    let mut changed = false;
    let claimed = winterfest_2023_claimed_quest_count(items);
    let q03 = WINTERFEST_2023_BONUS_COMPLETE_QUESTS.to_ascii_lowercase();
    let q03_obj = format!("completion_{}_obj0", q03);
    if let Some(quest) = items.get_mut(&q03) {
        if quest["attributes"]["quest_state"] == "Active" {
            let progress = claimed.min(WINTERFEST_2023_BONUS_QUESTS_NEEDED);
            if quest["attributes"].get(&q03_obj).and_then(Value::as_i64) != Some(progress) {
                quest["attributes"][&q03_obj] = json!(progress);
                changed = true;
            }
            if progress >= WINTERFEST_2023_BONUS_QUESTS_NEEDED {
                quest["attributes"]["quest_state"] = json!("Claimed");
                quest["attributes"]["last_state_change_time"] = json!(now);
                changed = true;
            }
        }
    }
    if items.get(&q03).is_some_and(|quest| quest["attributes"]["quest_state"] == "Claimed")
        && !items.contains_key(WINTERFEST_2023_SNOWGLOBE_SMASHER)
    {
        items.insert(
            WINTERFEST_2023_SNOWGLOBE_SMASHER.into(),
            json!({ "templateId": WINTERFEST_2023_SNOWGLOBE_SMASHER, "attributes": { "item_seen": false, "favorite": false, "variants": [] }, "quantity": 1 }),
        );
        changed = true;
    }
    let q04 = WINTERFEST_2023_BONUS_SNAPSHOT.to_ascii_lowercase();
    let q04_obj = format!("completion_{}_obj0", q04);
    let snapshot_done = items
        .get("quest_s28_winterfest_snapshot_p1_q04")
        .is_some_and(|quest| quest["attributes"]["quest_state"] == "Claimed");
    if let Some(quest) = items.get_mut(&q04) {
        if quest["attributes"]["quest_state"] == "Active" {
            let progress = if snapshot_done { 1 } else { 0 };
            if quest["attributes"].get(&q04_obj).and_then(Value::as_i64) != Some(progress) {
                quest["attributes"][&q04_obj] = json!(progress);
                changed = true;
            }
            if snapshot_done {
                quest["attributes"]["quest_state"] = json!("Claimed");
                quest["attributes"]["last_state_change_time"] = json!(now);
                changed = true;
            }
        }
    }
    changed
}

/// Inserts one Winterfest event quest if the profile does not already hold it. Seeds every dumped objective at 0.
fn grant_winterfest_2023_quest(items: &mut Map<String, Value>, quest: &str, now: &str) -> bool {
    let id = quest.to_ascii_lowercase();
    if items.contains_key(&id) {
        return false;
    }
    let first = winterfest_2023_objectives_for(quest).and_then(|objs| objs.first().map(|(obj, _)| obj.to_ascii_lowercase()));
    let objective = first.unwrap_or_else(|| format!("{id}_obj0"));
    let mut item = winterfest_2023_quest_item(quest, Some(&objective), winterfest_2023_bundle_for_quest(quest), now);
    if let Some(objs) = winterfest_2023_objectives_for(quest) {
        for (obj, _) in objs {
            item["attributes"][format!("completion_{}", obj.to_ascii_lowercase())] = json!(0);
        }
    }
    items.insert(id, item);
    true
}

/// After a quest in a Manually chain is Claimed, grants the next link. Snapshot granters auto-claim and start their week.
fn advance_winterfest_2023_chains(items: &mut Map<String, Value>, now: &str) -> bool {
    let mut changed = false;
    for &(granter, head) in WINTERFEST_2023_GRANTERS {
        let granter_id = granter.to_ascii_lowercase();
        if let Some(quest) = items.get_mut(&granter_id) {
            if quest["attributes"]["quest_state"] == "Active" {
                quest["attributes"]["quest_state"] = json!("Claimed");
                quest["attributes"]["last_state_change_time"] = json!(now);
                changed = true;
            }
        }
        if items.get(&granter_id).is_some_and(|quest| quest["attributes"]["quest_state"] == "Claimed") {
            changed |= grant_winterfest_2023_quest(items, head, now);
        }
    }
    for chain in WINTERFEST_2023_CHAINS {
        for window in chain.windows(2) {
            let (prev, next) = (window[0], window[1]);
            if items.get(&prev.to_ascii_lowercase()).is_some_and(|quest| quest["attributes"]["quest_state"] == "Claimed") {
                changed |= grant_winterfest_2023_quest(items, next, now);
            }
        }
    }
    changed
}

/// Holds exactly `unlock` on top of what the account owns for real. Items this adds carry
/// `retrora_unlock`, so turning the choice off takes back those and only those: anything earned or
/// bought has no mark and is never removed. True when something changed.
fn apply_athena_unlocks(profile: &mut Value, unlock: &[String], config: &crate::remote_config::RemoteConfig) -> bool {
    let attributes = &profile["stats"]["attributes"];
    let level = attributes["book_level"].as_i64().unwrap_or(1);
    let purchased = attributes["book_purchased"].as_bool().unwrap_or(false);
    let rewards = config.pass_rewards(level, purchased);
    apply_unlocks(profile, unlock.iter().chain(&rewards))
}

fn apply_dev_styles(profile: &mut Value, styles: &[DevStyle]) -> bool {
    let character_preset = profile["stats"]["attributes"]["loadout_presets"]["CosmeticLoadout:LoadoutSchema_Character"]["0"].as_str();
    let equipped_character = character_preset
        .and_then(|id| profile["items"][id]["attributes"]["slots"].as_array())
        .and_then(|slots| slots.iter().find(|slot| {
            slot["slot_template"].as_str().is_some_and(|template| {
                template.eq_ignore_ascii_case("CosmeticLoadoutSlotTemplate:LoadoutSlot_Character")
            })
        }))
        .cloned();
    let Some(items) = profile["items"].as_object_mut() else { return false };
    let mut changed = false;
    for style in styles {
        let Some(default) = style.options.first() else { continue };
        let selected = equipped_character.as_ref()
            .filter(|slot| slot["equipped_item"].as_str().is_some_and(|item| item.eq_ignore_ascii_case(style.template)))
            .and_then(|slot| slot["customization_info"].as_array())
            .and_then(|options| options.iter().find(|option| {
                option["channel_tag"].as_str().is_some_and(|channel| channel.eq_ignore_ascii_case(style.channel))
            }))
            .and_then(|option| option["variant_tag"].as_str())
            .and_then(|tag| style.options.iter().copied().find(|option| option.eq_ignore_ascii_case(tag)));
        for item in items.values_mut().filter(|item| {
            item["quantity"].as_i64().is_some_and(|quantity| quantity > 0)
                && item["templateId"].as_str().is_some_and(|template| template.eq_ignore_ascii_case(style.template))
        }) {
            let variants = &mut item["attributes"]["variants"];
            if !variants.is_array() {
                *variants = json!([]);
            }
            let channels = variants.as_array_mut().unwrap();
            let existing = channels.iter_mut().find(|channel| {
                channel["channel"].as_str().is_some_and(|name| name.eq_ignore_ascii_case(style.channel))
            });
            if let Some(channel) = existing {
                if !channel["owned"].is_array() {
                    channel["owned"] = json!([]);
                }
                let owned = channel["owned"].as_array_mut().unwrap();
                for option in style.options {
                    if !owned.iter().any(|value| value.as_str().is_some_and(|tag| tag.eq_ignore_ascii_case(option))) {
                        owned.push(json!(option));
                        changed = true;
                    }
                }
                let current = channel["active"].as_str().filter(|active| !active.is_empty());
                let active = selected.or(current).unwrap_or(default);
                if current != Some(active) {
                    channel["active"] = json!(active);
                    changed = true;
                }
            } else {
                channels.push(json!({ "channel": style.channel, "active": selected.unwrap_or(default), "owned": style.options }));
                changed = true;
            }
        }
    }
    changed
}

fn apply_unlocks<'a>(profile: &mut Value, unlock: impl Iterator<Item = &'a String> + Clone) -> bool {
    let Some(items) = profile["items"].as_object_mut() else { return false };
    let wanted: std::collections::HashSet<&str> = unlock.clone().map(String::as_str).collect();
    let mut changed = false;
    let stale: Vec<String> = items
        .iter()
        .filter(|(k, v)| v["attributes"]["retrora_unlock"] == json!(true) && !wanted.contains(k.as_str()))
        .map(|(k, _)| k.clone())
        .collect();
    for k in stale {
        items.remove(&k);
        changed = true;
    }
    let mut present: std::collections::HashSet<String> = items.values()
        .filter(|item| item["quantity"].as_i64().is_some_and(|quantity| quantity > 0))
        .filter_map(|item| item["templateId"].as_str().map(str::to_ascii_lowercase))
        .collect();
    for template in unlock.map(String::as_str) {
        if !items.contains_key(template) && present.insert(template.to_ascii_lowercase()) {
            items.insert(
                template.to_owned(),
                json!({ "templateId": template, "attributes": { "item_seen": true, "favorite": false, "variants": [], "retrora_unlock": true }, "quantity": 1 }),
            );
            changed = true;
        }
    }
    changed
}

/// Applies the battle pass choice to the `athena` stats. True when something changed.
///
/// Fully unlocked opens the pass at its top level. The levelled pass is left alone apart from
/// making sure there is a level to start from. The stat names are the ones the client's
/// profile reads for the pass; which of them a given build uses was not measured per build.
fn apply_pass(profile: &mut Value, pass: crate::gameplay::Pass, start_level: i64) -> bool {
    let purchased = profile["items"].get(PASS_28_TEMPLATE).is_some();
    let attributes = attributes_mut(profile);
    let mut changed = false;
    match pass {
        crate::gameplay::Pass::Unlocked => {
            let book_level = attributes.get("book_level").and_then(Value::as_i64).unwrap_or(100).max(100);
            let level = attributes.get("level").and_then(Value::as_i64).unwrap_or(100).max(book_level);
            let mut set = |name: &str, value: Value| {
                if attributes.get(name) != Some(&value) {
                    attributes.insert(name.into(), value);
                    changed = true;
                }
            };
            set("book_purchased", json!(true));
            set("book_level", json!(book_level));
            set("level", json!(level));
            set("book_xp", json!(0));
            set("retrora_pass_unlocked", json!(true));
        }
        crate::gameplay::Pass::Levels => {
            if attributes.get("book_level").is_none() {
                attributes.insert("book_level".into(), json!(1));
                changed = true;
            }
            // Only revert level 100 back to 1 when this server originally opened it via Pass::Unlocked.
            if attributes.get("retrora_pass_unlocked") == Some(&json!(true)) {
                attributes.insert("book_level".into(), json!(1));
                attributes.insert("level".into(), json!(1));
                attributes.insert("book_purchased".into(), json!(purchased));
                attributes.remove("retrora_pass_unlocked");
                changed = true;
            }
            // The player's chosen starting level lifts a pass that is below it, and never lowers one.
            if start_level > 1 && attributes.get("book_level").and_then(Value::as_i64).unwrap_or(1) < start_level {
                attributes.insert("book_level".into(), json!(start_level));
                attributes.insert("level".into(), json!(start_level));
                changed = true;
            }
        }
    }
    changed
}

const SEASON_28_REWARD_GRAPH_ID: &str = "AthenaRewardGraph:s28_rg_bp";

fn ensure_season_28_reward_graph(profile: &mut Value, now: &str) -> bool {
    let mut changed = false;
    let purchased = profile["stats"]["attributes"]["book_purchased"].as_bool() == Some(true)
        || profile["items"].get(PASS_28_TEMPLATE).is_some();

    {
        let attrs = attributes_mut(profile);
        if attrs.get("battlestars").is_none() {
            attrs.insert("battlestars".into(), json!(0));
            changed = true;
        }
        let current_stars = attrs.get("battlestars").and_then(Value::as_i64).unwrap_or(0);
        if attrs.get("battlestars_season_total").is_none() {
            attrs.insert("battlestars_season_total".into(), json!(current_stars));
            changed = true;
        }
        if attrs.get("purchased_bp_offers").is_none() {
            attrs.insert("purchased_bp_offers".into(), json!([]));
            changed = true;
        }
    }

    let existing_key = profile["items"].as_object().and_then(|items| {
        items.iter().find_map(|(k, v)| {
            v["templateId"]
                .as_str()
                .filter(|t| t.eq_ignore_ascii_case(SEASON_28_REWARD_GRAPH_ID))
                .map(|_| k.clone())
        })
    });

    let Some(items) = profile["items"].as_object_mut() else {
        return changed;
    };

    if let Some(key) = existing_key {
        if purchased {
            if let Some(attrs) = items.get_mut(&key).and_then(|i| i["attributes"].as_object_mut()) {
                if attrs.get("reward_graph_purchased") != Some(&json!(true)) {
                    attrs.insert("reward_graph_purchased".into(), json!(true));
                    changed = true;
                }
            }
        }
    } else {
        items.insert(
            SEASON_28_REWARD_GRAPH_ID.into(),
            json!({
                "templateId": SEASON_28_REWARD_GRAPH_ID,
                "quantity": 1,
                "attributes": {
                    "player_random_seed": 0,
                    "reward_graph_purchased": purchased,
                    "reward_graph_purchased_timestamp": 0,
                    "reward_keys": [],
                    "unlock_epoch": now,
                    "nodes_unlocked": [],
                    "reward_nodes_claimed": [],
                    "offers_claimed": [],
                    "item_seen": true,
                    "favorite": false,
                }
            }),
        );
        changed = true;
    }

    changed
}

fn push_unique_string(arr: &mut Vec<Value>, id: &str) -> bool {
    if arr.iter().any(|v| v.as_str() == Some(id)) {
        return false;
    }
    arr.push(json!(id));
    true
}

fn reward_graph_key(profile: &Value, requested: Option<&str>) -> String {
    if let Some(id) = requested.map(str::trim).filter(|s| !s.is_empty()) {
        if profile["items"].get(id).is_some() {
            return id.to_string();
        }
    }
    if let Some(items) = profile["items"].as_object() {
        if let Some(key) = items.iter().find_map(|(k, v)| {
            v["templateId"]
                .as_str()
                .filter(|t| t.eq_ignore_ascii_case(SEASON_28_REWARD_GRAPH_ID))
                .map(|_| k.clone())
        }) {
            return key;
        }
    }
    SEASON_28_REWARD_GRAPH_ID.to_string()
}

fn ensure_string_array<'a>(attrs: &'a mut serde_json::Map<String, Value>, key: &str) -> &'a mut Vec<Value> {
    let entry = attrs.entry(key.to_string()).or_insert_with(|| json!([]));
    if !entry.is_array() {
        *entry = json!([]);
    }
    entry.as_array_mut().unwrap()
}

fn grant_pass_reward_item(profile: &mut Value, template_id: &str, quantity: i64, changes: &mut Vec<Value>) -> bool {
    if template_id.is_empty() {
        return false;
    }
    let items = match profile["items"].as_object_mut() {
        Some(items) => items,
        None => return false,
    };
    if let Some(existing) = items.get_mut(template_id) {
        let held = existing["quantity"].as_i64().unwrap_or(0);
        if held >= quantity {
            return false;
        }
        existing["quantity"] = json!(quantity);
        changes.push(json!({ "changeType": "itemQuantityChanged", "itemId": template_id, "quantity": quantity }));
        return true;
    }
    let item = json!({
        "templateId": template_id,
        "attributes": { "item_seen": false, "favorite": false, "variants": [] },
        "quantity": quantity,
    });
    items.insert(template_id.to_string(), item.clone());
    changes.push(json!({ "changeType": "itemAdded", "itemId": template_id, "item": item }));
    true
}

fn grant_pass_style(profile: &mut Value, template_id: &str, channel: &str, variant: &str, changes: &mut Vec<Value>) -> bool {
    let mut changed = grant_pass_reward_item(profile, template_id, 1, changes);
    let Some(item) = profile["items"].get_mut(template_id) else {
        return changed;
    };
    let variants = &mut item["attributes"]["variants"];
    if !variants.is_array() {
        *variants = json!([]);
    }
    let channels = match variants.as_array_mut() {
        Some(channels) => channels,
        None => return changed,
    };
    let existing = channels.iter_mut().find(|entry| entry["channel"].as_str().is_some_and(|name| name.eq_ignore_ascii_case(channel)));
    match existing {
        Some(entry) => {
            if !entry["owned"].is_array() {
                entry["owned"] = json!([]);
            }
            let owned = entry["owned"].as_array_mut().unwrap();
            if !owned.iter().any(|value| value.as_str().is_some_and(|tag| tag.eq_ignore_ascii_case(variant))) {
                owned.push(json!(variant));
                changed = true;
            }
        }
        None => {
            channels.push(json!({ "channel": channel, "active": variant, "owned": [variant] }));
            changed = true;
        }
    }
    if changed {
        let value = item["attributes"]["variants"].clone();
        changes.push(json!({ "changeType": "itemAttrChanged", "itemId": template_id, "attributeName": "variants", "attributeValue": value }));
    }
    changed
}

fn claim_pass_offers(profile: &mut Value, offers: &[String], now: &str, changes: &mut Vec<Value>, vbucks_credit: &mut i64) -> bool {
    if offers.is_empty() {
        return false;
    }
    ensure_season_28_reward_graph(profile, now);
    let graph_key = reward_graph_key(profile, None);
    let purchased: Vec<String> = profile["stats"]["attributes"]["purchased_bp_offers"]
        .as_array()
        .map(|arr| arr.iter().filter_map(Value::as_str).map(str::to_string).collect())
        .unwrap_or_default();
    let balance = profile["stats"]["attributes"]["battlestars"].as_i64().unwrap_or(0);
    let book_level = profile["stats"]["attributes"]["book_level"].as_i64().unwrap_or_else(|| profile["stats"]["attributes"]["level"].as_i64().unwrap_or(1));
    let pass_owned = profile["stats"]["attributes"]["book_purchased"].as_bool() == Some(true)
        || profile["items"].get(PASS_28_TEMPLATE).is_some();
    let mut sorted_offers: Vec<String> = offers.to_vec();
    sorted_offers.sort_by_key(|id| {
        crate::pass28_rewards::pass_offer(id)
            .map(|o| (o.total_rewards_required, o.page_rewards_required))
            .unwrap_or((i64::MAX, i64::MAX))
    });
    let mut pending: Vec<(bool, i64)> = Vec::new();
    let mut total_cost: i64 = 0;
    for id in &sorted_offers {
        let Some(offer) = crate::pass28_rewards::pass_offer(id) else {
            return false;
        };
        if offer.placeholder || purchased.iter().any(|owned| owned.eq_ignore_ascii_case(id)) {
            return false;
        }
        if !offer.free && !pass_owned {
            return false;
        }
        if book_level < offer.level_required {
            return false;
        }
        let claimed_total = purchased.len() as i64 + pending.len() as i64;
        if claimed_total < offer.total_rewards_required {
            return false;
        }
        let claimed_page = purchased
            .iter()
            .filter_map(|owned| crate::pass28_rewards::pass_offer(owned))
            .filter(|known| known.bonus == offer.bonus && known.page == offer.page)
            .count() as i64
            + pending.iter().filter(|(bonus, page)| *bonus == offer.bonus && *page == offer.page).count() as i64;
        if claimed_page < offer.page_rewards_required {
            return false;
        }
        total_cost = total_cost.saturating_add(offer.star_cost.max(0));
        pending.push((offer.bonus, offer.page));
    }
    if balance < total_cost {
        return false;
    }
    let mut granted_credit: i64 = 0;
    for id in &sorted_offers {
        let offer = crate::pass28_rewards::pass_offer(id).unwrap();
        for reward in offer.rewards {
            if reward.template_id == "Currency:MtxGiveaway" {
                granted_credit = granted_credit.saturating_add(reward.quantity);
            } else if !reward.channel.is_empty() && !reward.variant.is_empty() {
                if reward.grant_base {
                    grant_pass_style(profile, reward.resolved_template, reward.channel, reward.variant, changes);
                } else if owns(profile, reward.resolved_template) {
                    grant_pass_style(profile, reward.resolved_template, reward.channel, reward.variant, changes);
                }
            } else if !reward.resolved_template.is_empty() {
                grant_pass_reward_item(profile, reward.resolved_template, reward.quantity, changes);
            } else {
                grant_pass_reward_item(profile, reward.template_id, reward.quantity, changes);
            }
        }
    }
    *vbucks_credit += granted_credit;
    let new_stars = balance - total_cost;
    let purchased_after: Vec<Value> = purchased
        .iter()
        .cloned()
        .chain(offers.iter().cloned())
        .map(|id| json!(id))
        .collect();
    {
        let attrs = attributes_mut(profile);
        attrs.insert("battlestars".into(), json!(new_stars));
        attrs.insert("purchased_bp_offers".into(), json!(purchased_after));
    }
    changes.push(json!({ "changeType": "statModified", "name": "battlestars", "value": new_stars }));
    let purchased_value = profile["stats"]["attributes"]["purchased_bp_offers"].clone();
    changes.push(json!({ "changeType": "statModified", "name": "purchased_bp_offers", "value": purchased_value }));
    let (offers_val, nodes_val, claimed_val) = {
        let Some(attrs) = profile["items"].get_mut(&graph_key).and_then(|item| item["attributes"].as_object_mut()) else {
            return true;
        };
        for id in offers {
            let _ = push_unique_string(ensure_string_array(attrs, "offers_claimed"), id);
            let _ = push_unique_string(ensure_string_array(attrs, "nodes_unlocked"), id);
            let _ = push_unique_string(ensure_string_array(attrs, "reward_nodes_claimed"), id);
        }
        (
            attrs.get("offers_claimed").cloned().unwrap_or_else(|| json!([])),
            attrs.get("nodes_unlocked").cloned().unwrap_or_else(|| json!([])),
            attrs.get("reward_nodes_claimed").cloned().unwrap_or_else(|| json!([])),
        )
    };
    changes.push(json!({ "changeType": "itemAttrChanged", "itemId": graph_key, "attributeName": "offers_claimed", "attributeValue": offers_val }));
    changes.push(json!({ "changeType": "itemAttrChanged", "itemId": graph_key, "attributeName": "nodes_unlocked", "attributeValue": nodes_val }));
    changes.push(json!({ "changeType": "itemAttrChanged", "itemId": graph_key, "attributeName": "reward_nodes_claimed", "attributeValue": claimed_val }));
    true
}

fn create_creative_island(profile: &mut Value, body: &Value, now: &str, changes: &mut Vec<Value>) -> bool {
    let max_plots = profile["stats"]["attributes"]["max_island_plots"].as_i64().unwrap_or(50) as usize;
    let items = match profile["items"].as_object_mut() {
        Some(items) => items,
        None => return false,
    };
    if items.len() >= max_plots {
        return false;
    }
    let mut next_num = 1usize;
    let mut next_idx = 0i64;
    for (key, item) in items.iter() {
        if let Some(n) = key.strip_prefix("creative-plot-").and_then(|s| s.parse::<usize>().ok()) {
            next_num = next_num.max(n + 1);
        }
        if let Some(idx) = item["attributes"]["islandIndex"].as_i64() {
            next_idx = next_idx.max(idx + 1);
        }
    }
    let plot_id = format!("creative-plot-{next_num}");
    let template = body["templateId"].as_str().filter(|s| !s.is_empty()).unwrap_or("CreativePlot:creativeplot_105x105_flatgrass");
    let title = body["title"].as_str().filter(|s| !s.trim().is_empty()).unwrap_or("New Island");
    let locale = body["locale"].as_str().filter(|s| !s.is_empty()).unwrap_or("en");
    let item = json!({
        "templateId": template,
        "attributes": {
            "islandIndex": next_idx,
            "locale": locale,
            "title": title,
            "tagline": body["tagline"].as_str().unwrap_or("Created on Retrora"),
            "max_memory": 100000,
            "last_used_date": now,
            "permissions": { "permission": "Private", "whitelist": [] },
        },
        "quantity": 1,
    });
    items.insert(plot_id.clone(), item.clone());
    attributes_mut(profile).insert("last_used_plot".into(), json!(plot_id));
    changes.push(json!({ "changeType": "itemAdded", "itemId": plot_id, "item": item }));
    changes.push(json!({ "changeType": "statModified", "name": "last_used_plot", "value": plot_id }));
    true
}

fn set_creative_plot_metadata(profile: &mut Value, body: &Value, now: &str, changes: &mut Vec<Value>) -> bool {
    let plot_id = body["plotItemId"].as_str().or_else(|| body["islandId"].as_str()).unwrap_or("");
    let Some(attrs) = profile["items"].get_mut(plot_id).and_then(|item| item["attributes"].as_object_mut()) else {
        return false;
    };
    let mut changed = false;
    for key in ["title", "tagline", "locale", "descriptionTags", "introduction", "creatorName", "youtubeVideoId"] {
        if let Some(val) = body.get(key) {
            attrs.insert(key.into(), val.clone());
            changes.push(json!({ "changeType": "itemAttrChanged", "itemId": plot_id, "attributeName": key, "attributeValue": val }));
            changed = true;
        }
    }
    if changed {
        attrs.insert("last_used_date".into(), json!(now));
        changes.push(json!({ "changeType": "itemAttrChanged", "itemId": plot_id, "attributeName": "last_used_date", "attributeValue": now }));
    }
    changed
}

fn delete_creative_island(profile: &mut Value, body: &Value, changes: &mut Vec<Value>) -> bool {
    let plot_id = body["islandId"].as_str().or_else(|| body["plotItemId"].as_str()).unwrap_or("");
    if plot_id.is_empty() {
        return false;
    }
    let removed = profile["items"].as_object_mut().and_then(|items| items.remove(plot_id)).is_some();
    if !removed {
        return false;
    }
    changes.push(json!({ "changeType": "itemRemoved", "itemId": plot_id }));
    if profile["stats"]["attributes"]["last_used_plot"].as_str() == Some(plot_id) {
        let fallback = profile["items"].as_object().and_then(|items| items.keys().next().cloned()).unwrap_or_default();
        attributes_mut(profile).insert("last_used_plot".into(), json!(fallback));
        changes.push(json!({ "changeType": "statModified", "name": "last_used_plot", "value": fallback }));
    }
    true
}

fn duplicate_creative_island(profile: &mut Value, body: &Value, now: &str, changes: &mut Vec<Value>) -> bool {
    let src_id = body["islandId"].as_str().or_else(|| body["plotItemId"].as_str()).unwrap_or("");
    let Some(mut copy) = profile["items"].get(src_id).cloned() else {
        return false;
    };
    let max_plots = profile["stats"]["attributes"]["max_island_plots"].as_i64().unwrap_or(50) as usize;
    let items = match profile["items"].as_object_mut() {
        Some(items) => items,
        None => return false,
    };
    if items.len() >= max_plots {
        return false;
    }
    let mut next_num = 1usize;
    let mut next_idx = 0i64;
    for (key, item) in items.iter() {
        if let Some(n) = key.strip_prefix("creative-plot-").and_then(|s| s.parse::<usize>().ok()) {
            next_num = next_num.max(n + 1);
        }
        if let Some(idx) = item["attributes"]["islandIndex"].as_i64() {
            next_idx = next_idx.max(idx + 1);
        }
    }
    let new_id = format!("creative-plot-{next_num}");
    if let Some(attrs) = copy["attributes"].as_object_mut() {
        attrs.insert("islandIndex".into(), json!(next_idx));
        let base_title = attrs.get("title").and_then(Value::as_str).unwrap_or("Island");
        let new_title = body["newTitle"].as_str().filter(|s| !s.trim().is_empty()).map(str::to_owned).unwrap_or_else(|| format!("{base_title} Copy"));
        attrs.insert("title".into(), json!(new_title));
        attrs.insert("last_used_date".into(), json!(now));
    }
    items.insert(new_id.clone(), copy.clone());
    attributes_mut(profile).insert("last_used_plot".into(), json!(new_id));
    changes.push(json!({ "changeType": "itemAdded", "itemId": new_id, "item": copy }));
    changes.push(json!({ "changeType": "statModified", "name": "last_used_plot", "value": new_id }));
    true
}

fn exchange_battle_pass_offer(profile: &mut Value, body: &Value, now: &str, changes: &mut Vec<Value>, vbucks_credit: &mut i64) -> bool {
    let mut offers: Vec<String> = Vec::new();
    if let Some(list) = body.get("offerItemIdList").and_then(Value::as_array) {
        for entry in list {
            if let Some(id) = entry.as_str().map(str::trim).filter(|s| !s.is_empty()) {
                if !offers.iter().any(|existing| existing == id) {
                    offers.push(id.to_string());
                }
            }
        }
    }
    for key in ["offerItemId", "offerId"] {
        if let Some(id) = body.get(key).and_then(Value::as_str).map(str::trim).filter(|s| !s.is_empty()) {
            if !offers.iter().any(|existing| existing == id) {
                offers.push(id.to_string());
            }
        }
    }
    claim_pass_offers(profile, &offers, now, changes, vbucks_credit)
}

fn unlock_reward_node(profile: &mut Value, body: &Value, now: &str, changes: &mut Vec<Value>, vbucks_credit: &mut i64) -> bool {
    let Some(node_id) = body.get("nodeId").and_then(Value::as_str).map(str::trim).filter(|s| !s.is_empty()) else {
        return false;
    };
    if crate::pass28_rewards::pass_offer(node_id).is_none() {
        return false;
    }
    claim_pass_offers(profile, &[node_id.to_string()], now, changes, vbucks_credit)
}

/// not its `Archive`): (template, the objective's backend name, how many, the match stat that counts it). Each pays 500
/// `AthenaSeasonalXP` (its `Rewards`).
pub const ATHENA_DAILIES: [(&str, &str, i64, &str); 14] = [
    ("AthenaDaily_Outlive", "daily_athena_outlive_players_v2", 200, "outlive_athena"),
    ("AthenaDaily_Outlive_Solo", "daily_athena_outlive_solo_players", 150, "outlive_athena_solo"),
    ("AthenaDaily_Outlive_Squad", "daily_athena_outlive_squad_players_v2", 150, "outlive_athena_squad"),
    ("AthenaDaily_PlayMatches", "daily_athena_play_matches_v2", 5, "complete_athena"),
    ("AthenaDaily_Solo_Top25", "daily_athena_solo_top25_v2", 1, "complete_athena_solo_top"),
    ("AthenaDaily_Squad_Top6", "daily_athena_squad_top6_v2", 1, "complete_athena_squad_top"),
    ("AthenaDailyQuest_InteractAmmoCrate", "athena_daily_loot_ammobox", 10, "interact_athena_ammobox"),
    ("AthenaDailyQuest_InteractTreasureChest", "daily_athena_loot_chest", 5, "interact_athena_treasurechest"),
    ("AthenaDailyQuest_PlayerElimination", "athena_daily_kill_players_v2", 10, "killingblow_athena_player"),
    ("AthenaDailyQuest_PlayerEliminationAssaultRifles", "athena_daily_kill_players_assault_rifles", 5, "killingblow_athena_player_assault"),
    ("AthenaDailyQuest_PlayerEliminationPistols", "athena_daily_kill_players_pistol_v2", 3, "killingblow_athena_player_pistol"),
    ("AthenaDailyQuest_PlayerEliminationShotguns", "athena_daily_kill_players_shotgun_v2", 4, "killingblow_athena_player_shotgun"),
    ("AthenaDailyQuest_PlayerEliminationSMGs", "athena_daily_kill_players_smg_v2", 2, "killingblow_athena_player_smg"),
    ("AthenaDailyQuest_PlayerEliminationSniperRifles", "athena_daily_kill_players_sniper_v2", 1, "killingblow_athena_player_sniper"),
];
/// What a completed Season 1 daily pays: `AthenaSeasonalXP`, added to the profile's `xp`.
const ATHENA_DAILY_XP: i64 = 500;
/// At most this many dailies at once (one more each day, as in Season 1).
const ATHENA_DAILIES_HELD: usize = 3;

/// Season 1's levels, from `Balance/DataTables/Athena/SeasonXpTable` in the 1.8.1 paks: the XP each of levels 1 to 99 needs for
/// the next (its `XpToNextLevel`; the table's own `XpTotal` column drifts by 100 from level 26 on, so it is not used). 100 is the
/// last level. The lobby shows the profile's `xp` (the XP into the current level) over this number for its `level`.
const SEASON_ONE_XP_TO_NEXT: [i64; 99] = [
    100, 250, 300, 350, 700, 700, 700, 700, 700, 700, 700, 700, 700, 700, 1700, 1700, 1700, 1700, 1700, 1700, 1700, 1700, 1700, 1700,
    1700, 1800, 1900, 2000, 2100, 2200, 2300, 2400, 2500, 2600, 2700, 2800, 2900, 3000, 3100, 3200, 3300, 3400, 3500, 3600, 3700, 3800,
    3900, 4000, 4100, 4200, 4300, 4400, 4500, 4600, 4700, 4800, 4900, 5000, 5100, 5200, 5300, 5400, 5500, 5600, 5700, 5800, 5900, 6000,
    6100, 6200, 6300, 6400, 6500, 6600, 6700, 6800, 6900, 7000, 7100, 7200, 7300, 7400, 7500, 7600, 7700, 7800, 7900, 8000, 8100, 8200,
    8300, 8400, 8500, 8600, 8700, 8800, 8900, 9000, 9100,
];
/// The table's level rewards that are `athena` items (its other one, level 10's `HomebaseBannerIcon:brseason01`, is a
/// `common_core` banner).
const SEASON_ONE_LEVEL_REWARDS: [(i64, &str); 1] = [(25, "AthenaGlider:glider_warthog")];

/// Season 1's account level from its XP: a profile at level 0 (as Retrora made new ones until 2026-10-30, which the lobby showed
/// as "Level 0, 500 / 0") starts at 1, and `xp` is carried into levels while it reaches the next one. The level rewards reached
/// are granted. A level a battle pass setting raised (`apply_pass`) is never lowered. True when something changed.
fn settle_season_one_level(profile: &mut Value) -> bool {
    let attributes = &mut profile["stats"]["attributes"];
    let (old_level, old_xp) = (attributes["level"].as_i64(), attributes["xp"].as_i64());
    let mut level = old_level.unwrap_or(0).clamp(1, 100);
    let mut xp = old_xp.unwrap_or(0).max(0);
    while level < 100 && xp >= SEASON_ONE_XP_TO_NEXT[level as usize - 1] {
        xp -= SEASON_ONE_XP_TO_NEXT[level as usize - 1];
        level += 1;
    }
    let mut changed = old_level != Some(level) || old_xp != Some(xp);
    attributes["level"] = json!(level);
    attributes["xp"] = json!(xp);
    if !profile["items"].is_object() {
        profile["items"] = json!({});
    }
    let items = profile["items"].as_object_mut().unwrap();
    for (at, template) in SEASON_ONE_LEVEL_REWARDS {
        if level < at {
            continue;
        }
        match items.get_mut(template) {
            // Shown by a settings unlock until now: earned, so a change of settings no longer takes it away.
            Some(item) if item["attributes"]["retrora_unlock"] == json!(true) => {
                item["attributes"]["retrora_unlock"] = json!(false);
                changed = true;
            }
            Some(_) => {}
            None => {
                items.insert(template.into(), json!({ "templateId": template, "attributes": { "item_seen": false, "favorite": false, "variants": [] }, "quantity": 1 }));
                changed = true;
            }
        }
    }
    changed
}

/// The dailies that can be handed out: not the squad ones, as Retrora's 1.8.1 matches are solo, so they could never be done.
fn athena_daily_pool() -> impl Iterator<Item = &'static (&'static str, &'static str, i64, &'static str)> {
    ATHENA_DAILIES.iter().filter(|d| !d.3.contains("squad"))
}

/// The templates of the Season 1 dailies the profile has active.
fn active_athena_dailies(profile: &Value) -> Vec<String> {
    profile["items"]
        .as_object()
        .map(|items| {
            items
                .values()
                .filter(|i| i["attributes"]["quest_state"] == "Active")
                .filter_map(|i| i["templateId"].as_str()?.strip_prefix("Quest:").map(str::to_string))
                .filter(|t| ATHENA_DAILIES.iter().any(|d| d.0.eq_ignore_ascii_case(t)))
                .collect()
        })
        .unwrap_or_default()
}

/// Adds the `n`th pick of a daily the profile does not already have active, as the real profile holds one.
fn add_athena_daily(profile: &mut Value, roll: u64, now: &str) -> bool {
    let active = active_athena_dailies(profile);
    let free: Vec<_> = athena_daily_pool().filter(|d| !active.iter().any(|a| a.eq_ignore_ascii_case(d.0))).collect();
    let Some(&&(template, backend, _, _)) = free.get((roll % free.len().max(1) as u64) as usize) else { return false };
    let id = format!("athena-daily-{}-{}", crate::og::parse_iso_day(now).unwrap_or(0), template.to_ascii_lowercase());
    let mut attributes = json!({
        "creation_time": now,
        "last_state_change_time": now,
        "quest_state": "Active",
        "level": -1,
        "item_seen": false,
        "sent_new_notification": false,
        "xp_reward_scalar": 1,
        "max_level_bonus": 0,
        "xp": 0,
        "favorite": false,
    });
    attributes[format!("completion_{backend}")] = json!(0);
    profile["items"][id] = json!({ "templateId": format!("Quest:{template}"), "attributes": attributes, "quantity": 1 });
    true
}

/// A stable number for this account and day, so the dailies handed out do not change between requests.
fn daily_roll(account: &str, day: i64, k: u64) -> u64 {
    account.bytes().fold(day as u64 ^ 0x9e37_79b9_7f4a_7c15, |h, b| (h ^ b as u64).wrapping_mul(0x100_0000_01b3)).wrapping_add(k.wrapping_mul(2_654_435_761))
}

/// Season 1's daily challenges: each new day one more, up to three held (a profile that has never had any gets three, so the
/// "My Daily Challenges" panel is not empty on a first visit), and one reroll a day. Kept in `quest_manager`
/// (`dailyLoginInterval`, `dailyQuestRerolls`), as the real profile does. True when something changed.
fn ensure_athena_dailies(profile: &mut Value, now: &str, account: &str) -> bool {
    let Some(day) = crate::og::parse_iso_day(now) else { return false };
    let last = profile["stats"]["attributes"]["quest_manager"]["dailyLoginInterval"].as_str().and_then(crate::og::parse_iso_day);
    if last == Some(day) {
        return false;
    }
    let mut give = if last.is_none() { ATHENA_DAILIES_HELD } else { 1 };
    let mut k = 0;
    while give > 0 && active_athena_dailies(profile).len() < ATHENA_DAILIES_HELD {
        if !add_athena_daily(profile, daily_roll(account, day, k), now) {
            break;
        }
        give -= 1;
        k += 1;
    }
    profile["stats"]["attributes"]["quest_manager"] = json!({ "dailyLoginInterval": crate::og::iso8601(day * 86_400), "dailyQuestRerolls": 1 });
    true
}

/// `FortRerollDailyQuest {questId}`: that daily is swapped for another, once a day.
fn reroll_athena_daily(profile: &mut Value, body: &Value, now: &str, account: &str) -> bool {
    let Some(id) = body["questId"].as_str() else { return false };
    let rerolls = profile["stats"]["attributes"]["quest_manager"]["dailyQuestRerolls"].as_i64().unwrap_or(0);
    let is_daily = profile["items"][id]["attributes"]["quest_state"] == "Active"
        && profile["items"][id]["templateId"].as_str().and_then(|t| t.strip_prefix("Quest:")).is_some_and(|t| ATHENA_DAILIES.iter().any(|d| d.0.eq_ignore_ascii_case(t)));
    if rerolls < 1 || !is_daily {
        return false;
    }
    let old = profile["items"][id]["templateId"].as_str().unwrap_or_default().to_string();
    let day = crate::og::parse_iso_day(now).unwrap_or(0);
    // The new one is picked before the old goes, so it is never the same daily again.
    let before = profile["items"].as_object().map(|m| m.len()).unwrap_or(0);
    let mut k = 100;
    while profile["items"].as_object().map(|m| m.len()).unwrap_or(0) == before && k < 120 {
        add_athena_daily(profile, daily_roll(account, day, k), now);
        k += 1;
    }
    if let Some(items) = profile["items"].as_object_mut() {
        items.remove(id);
    }
    profile["stats"]["attributes"]["quest_manager"]["dailyQuestRerolls"] = json!(rerolls - 1);
    println!("[quests] {account}: rerolled {old}");
    true
}

fn save_athena_profile(connection: &rusqlite::Connection, account: &str, profile: &Value) -> Result<(), String> {
    let body = profile.to_string();
    let updated = connection.execute("UPDATE mcp_profiles SET body = ?2 WHERE account = ?1 AND profile_id = 'athena'", [account, body.as_str()])
        .map_err(|_| "Could not save the Athena profile.".to_string())?;
    if updated == 0 {
        connection.execute("INSERT INTO mcp_profiles (account, profile_id, body) VALUES (?1, 'athena', ?2)", [account, body.as_str()])
            .map_err(|_| "Could not create the Athena profile.".to_string())?;
    }
    Ok(())
}

pub fn ensure_web_dailies(connection: &rusqlite::Connection, account: i64, now: &str) -> Result<(), String> {
    use rusqlite::OptionalExtension;
    if account <= 0 || crate::og::parse_iso_day(now).is_none() { return Err("The daily-challenge account or date is invalid.".into()); }
    let transaction = connection.unchecked_transaction().map_err(|_| "Could not begin the daily-challenge update.".to_string())?;
    transaction.execute_batch("CREATE TABLE IF NOT EXISTS mcp_profiles (account TEXT NOT NULL, profile_id TEXT NOT NULL, body TEXT NOT NULL, PRIMARY KEY (account, profile_id));")
        .map_err(|_| "Could not prepare daily challenges.".to_string())?;
    let key = format!("{account:032x}");
    let raw: Option<String> = transaction.query_row("SELECT body FROM mcp_profiles WHERE account = ?1 AND profile_id = 'athena'", [&key], |row| row.get(0)).optional()
        .map_err(|_| "Could not read daily challenges.".to_string())?;
    let mut profile: Value = match raw {
        Some(ref body) => serde_json::from_str(body).map_err(|_| "The saved profile could not be decoded.".to_string())?,
        None => json!({ "_id": format!("{key}-athena"), "accountId": key, "profileId": "athena", "created": now, "updated": now, "version": "retrora_v1", "rvn": 1, "commandRevision": 1, "wipeNumber": 1, "items": {}, "stats": { "attributes": { "season_num": 1, "level": 1, "xp": 0 } } }),
    };
    if !profile.is_object() || !profile["stats"]["attributes"].is_object() { return Err("The saved daily-challenge profile is invalid.".into()); }
    if profile["stats"]["attributes"]["season_num"] == 1 {
        if profile["items"].is_null() { profile["items"] = json!({}); }
        if !profile["items"].is_object() { return Err("The saved daily-challenge items are invalid.".into()); }
        let dailies = ensure_athena_dailies(&mut profile, now, &key);
        if dailies | settle_season_one_level(&mut profile) || raw.is_none() {
            profile["rvn"] = json!(profile["rvn"].as_i64().unwrap_or(0).saturating_add(1));
            profile["commandRevision"] = json!(profile["commandRevision"].as_i64().unwrap_or(0).saturating_add(1));
            profile["updated"] = json!(now);
            save_athena_profile(&transaction, &key, &profile)?;
        }
    }
    transaction.commit().map_err(|_| "Could not finish the daily-challenge update.".to_string())
}

pub fn credit_web_daily_progress(database: &Db, account: i64, event: &str, counts: &[(&str, i64)], now: &str) -> Result<bool, String> {
    use rusqlite::OptionalExtension;
    if event.is_empty() || event.len() > 160 || !event.bytes().all(|byte| byte.is_ascii_alphanumeric() || b"-_:".contains(&byte))
        || counts.is_empty() || counts.len() > 20 || counts.iter().any(|(stat, count)| !(1..=1_000_000).contains(count) || !ATHENA_DAILIES.iter().any(|daily| daily.3 == *stat)) {
        return Err("The daily-challenge event is invalid.".into());
    }
    let connection = database.lock().map_err(|_| "The account database is unavailable.".to_string())?;
    ensure_web_dailies(&connection, account, now)?;
    let transaction = connection.unchecked_transaction().map_err(|_| "Could not begin the daily-challenge reward.".to_string())?;
    transaction.execute_batch("CREATE TABLE IF NOT EXISTS web_daily_receipts (account INTEGER NOT NULL, event TEXT NOT NULL, created_at INTEGER NOT NULL, PRIMARY KEY (account, event));")
        .map_err(|_| "Could not prepare daily-challenge rewards.".to_string())?;
    let key = format!("{account:032x}");
    let raw: Option<String> = transaction.query_row("SELECT body FROM mcp_profiles WHERE account = ?1 AND profile_id = 'athena'", [&key], |row| row.get(0)).optional()
        .map_err(|_| "Could not read the daily-challenge profile.".to_string())?;
    let mut profile: Value = serde_json::from_str(raw.as_deref().ok_or("The daily-challenge profile is missing.")?)
        .map_err(|_| "The daily-challenge profile could not be decoded.".to_string())?;
    if profile["stats"]["attributes"]["season_num"] != 1 { return Ok(false); }
    let inserted = transaction.execute("INSERT OR IGNORE INTO web_daily_receipts (account, event, created_at) VALUES (?1, ?2, ?3)", rusqlite::params![account, event, crate::db::now()])
        .map_err(|_| "Could not record the daily-challenge reward.".to_string())?;
    if inserted == 0 { return Ok(false); }
    let (_, changed) = apply_athena_daily_progress(&mut profile, counts, now);
    if changed { save_athena_profile(&transaction, &key, &profile)?; }
    transaction.commit().map_err(|_| "Could not save the daily-challenge reward.".to_string())?;
    Ok(true)
}

pub fn athena_daily_weapon_stat(asset: &str) -> Option<&'static str> {
    let asset = asset.to_ascii_lowercase();
    if asset.contains("_assault_") { Some("killingblow_athena_player_assault") }
    else if asset.contains("_pistol_autoheavy") || asset.contains("_pistol_scavenger") { Some("killingblow_athena_player_smg") }
    else if asset.contains("_pistol_gatling") || asset.contains("_pistol_zapper") { None }
    else if asset.contains("_pistol_") { Some("killingblow_athena_player_pistol") }
    else if asset.contains("_shotgun_") { Some("killingblow_athena_player_shotgun") }
    else if asset.contains("_sniper_") { Some("killingblow_athena_player_sniper") }
    else { None }
}

pub fn web_daily_challenges(profile: &Value) -> Value {
    let titles = ["Outlive Opponents", "Outlive opponents in solo mode", "Outlive opponents in squad mode", "Play Matches", "Place Top 25 in Solo", "Place Top 6 in Squads", "Search Ammo Boxes", "Search Chests", "Eliminate Opponents", "Assault Rifle Eliminations", "Pistol Eliminations", "Shotgun Eliminations", "SMG Eliminations", "Sniper Rifle Eliminations"];
    if profile["stats"]["attributes"]["season_num"] != 1 { return Value::Null; }
    let mut rows = Vec::new();
    for (id, item) in profile["items"].as_object().into_iter().flatten() {
        if item["attributes"]["quest_state"] != "Active" || id.len() > 160 { continue; }
        let Some(template) = item["templateId"].as_str().and_then(|value| value.strip_prefix("Quest:")) else { continue };
        let Some((index, &(_, backend, target, _))) = ATHENA_DAILIES.iter().enumerate().find(|(_, daily)| daily.0.eq_ignore_ascii_case(template)) else { continue };
        let progress = item["attributes"][format!("completion_{backend}")].as_i64().unwrap_or(0).clamp(0, target);
        rows.push(json!({ "id": id, "title": titles[index], "progress": progress, "target": target, "reward_xp": ATHENA_DAILY_XP }));
        if rows.len() == ATHENA_DAILIES_HELD { break; }
    }
    json!(rows)
}

pub fn athena_daily_progress(store: &Store, account: &str, counts: &[(&str, i64)], now: &str) -> Vec<String> {
    let Some(mut profile) = store.load(account, "athena") else { return vec![] };
    let (done, changed) = apply_athena_daily_progress(&mut profile, counts, now);
    if changed { store.save(account, "athena", &profile); }
    done
}

fn apply_athena_daily_progress(profile: &mut Value, counts: &[(&str, i64)], now: &str) -> (Vec<String>, bool) {
    let mut done = Vec::new();
    let mut changed = false;
    if let Some(items) = profile["items"].as_object_mut() {
        for item in items.values_mut() {
            if item["attributes"]["quest_state"] != "Active" {
                continue;
            }
            let Some(template) = item["templateId"].as_str().and_then(|t| t.strip_prefix("Quest:")).map(str::to_string) else { continue };
            let Some(&(name, backend, needed, stat)) = ATHENA_DAILIES.iter().find(|d| d.0.eq_ignore_ascii_case(&template)) else { continue };
            let add = counts.iter().filter(|(s, _)| *s == stat).fold(0i64, |total, (_, count)| total.saturating_add((*count).max(0)));
            if add <= 0 {
                continue;
            }
            let key = format!("completion_{backend}");
            let progress = item["attributes"][&key].as_i64().unwrap_or(0).max(0).saturating_add(add).min(needed);
            item["attributes"][&key] = json!(progress);
            changed = true;
            if progress >= needed {
                item["attributes"]["quest_state"] = json!("Claimed");
                item["attributes"]["last_state_change_time"] = json!(now);
                done.push(name.to_string());
            }
        }
    }
    if !changed {
        return (done, false);
    }
    let attributes = &mut profile["stats"]["attributes"];
    attributes["xp"] = json!(attributes["xp"].as_i64().unwrap_or(0).max(0).saturating_add(ATHENA_DAILY_XP * done.len() as i64));
    settle_season_one_level(profile);
    profile["rvn"] = json!(profile["rvn"].as_i64().unwrap_or(0) + 1);
    profile["commandRevision"] = json!(profile["commandRevision"].as_i64().unwrap_or(0) + 1);
    profile["updated"] = json!(now);
    (done, true)
}

/// Keeps the V-Bucks item equal to the session's wallet. True when it had to change.
/// Adds the V-Bucks "bought" in the launcher since the wallet last looked. The wallet remembers the
/// total it has already counted (`retrora_bought`), so each purchase is added once.
fn apply_bought(profile: &mut Value, total: i64) -> bool {
    let Some(coin) = profile["items"].get_mut("Currency:MtxPurchased") else { return false };
    let seen = coin["attributes"]["retrora_bought"].as_i64().unwrap_or(0);
    if total <= seen {
        return false;
    }
    let held = coin["quantity"].as_i64().unwrap_or(0);
    coin["quantity"] = json!((held + (total - seen)).min(crate::gameplay::INFINITE_VBUCKS));
    coin["attributes"]["retrora_bought"] = json!(total);
    true
}

/// The free default outfits other than the one every account wears (`CID_005`) are only in the Locker when every cosmetic is
/// unlocked. Older versions put all eight into the stored profile, so they are taken out here when that choice is off, and an
/// outfit that was equipped from among them falls back to the one every account has.
fn prune_default_outfits(profile: &mut Value, everything: bool, unlock: &[String]) -> bool {
    if everything {
        return false;
    }
    let keep = "AthenaCharacter:CID_005_Athena_Commando_M_Default";
    let is_extra_default = |t: &str| {
        t.strip_prefix("AthenaCharacter:CID_00").is_some_and(|rest| rest.contains("_Athena_Commando_") && rest.ends_with("_Default"))
            && t != keep
            && !unlock.iter().any(|u| u == t)
    };
    let mut changed = false;
    if let Some(items) = profile["items"].as_object_mut() {
        let extras: Vec<String> = items.iter().filter(|(k, v)| is_extra_default(k) || v["templateId"].as_str().is_some_and(is_extra_default)).map(|(k, _)| k.clone()).collect();
        for key in extras {
            items.remove(&key);
            changed = true;
        }
    }
    let equipped_extra = profile["stats"]["attributes"]["favorite_character"].as_str().is_some_and(is_extra_default);
    if equipped_extra {
        profile["stats"]["attributes"]["favorite_character"] = json!(keep);
        changed = true;
    }
    changed
}

fn sync_wallet(profile: &mut Value, vbucks: i64, infinite: bool, custom: Option<i64>) -> bool {
    let items = profile["items"].as_object_mut();
    let Some(items) = items else { return false };
    // The never-runs-out mode keeps the balance topped up, whatever was spent or earned.
    if infinite {
        let held = items.get("Currency:MtxPurchased").and_then(|c| c["quantity"].as_i64()).unwrap_or(0);
        if held >= crate::gameplay::INFINITE_VBUCKS {
            return false;
        }
        items.insert(
            "Currency:MtxPurchased".into(),
            json!({ "templateId": "Currency:MtxPurchased", "attributes": { "platform": "Shared" }, "quantity": crate::gameplay::INFINITE_VBUCKS }),
        );
        return true;
    }
    // A chosen amount is set when it is chosen, and the wallet remembers which amount it set, so
    // spending lowers the balance and only picking a different amount sets it again.
    if let Some(amount) = custom {
        let marked = items.get("Currency:MtxPurchased").and_then(|c| c["attributes"]["retrora_custom"].as_i64());
        if marked == Some(amount) {
            return false;
        }
        items.insert(
            "Currency:MtxPurchased".into(),
            json!({ "templateId": "Currency:MtxPurchased", "attributes": { "platform": "Shared", "retrora_custom": amount }, "quantity": amount }),
        );
        return true;
    }
    // Seeded once. After that the stored quantity is the truth, because a purchase lowers it and
    // the session's starting balance must not refill the wallet on the next sign-in.
    if items.contains_key("Currency:MtxPurchased") {
        return false;
    }
    let wanted = json!({
        "templateId": "Currency:MtxPurchased",
        "attributes": { "platform": "Shared" },
        "quantity": vbucks,
    });
    items.insert("Currency:MtxPurchased".into(), wanted);
    true
}

/// The Chapter 5 locker (28.00 on): what a player wears is a set of `CosmeticLoadout:LoadoutSchema_*` items, each a list of
/// `{slot_template, equipped_item, customization_info}`, and `stats.attributes.loadout_presets` names the item for each schema and
/// preset index (`{"CosmeticLoadout:LoadoutSchema_Character": {"0": item id}}`). The names were read from the 28.01 client: the
/// field names from its executable, the schemas and slots from its loaded name table and its own `PutModularCosmeticLoadout`.
const MODERN_LOADOUTS: [(&str, &[(&str, &str)]); 3] = [
    (
        "Character",
        &[("Character", "favorite_character"), ("Backpack", "favorite_backpack"), ("Pickaxe", "favorite_pickaxe"), ("Glider", "favorite_glider"), ("Contrails", "favorite_skydivecontrail"), ("Aura", "")],
    ),
    ("Emotes", &[("Emote_0", ""), ("Emote_1", ""), ("Emote_2", ""), ("Emote_3", ""), ("Emote_4", ""), ("Emote_5", "")]),
    ("Platform", &[("Banner_Icon", ""), ("Banner_Color", ""), ("LobbyMusic", "favorite_musicpack"), ("LoadingScreen", "favorite_loadingscreen")]),
];

fn modern_loadout_id(schema: &str, preset: i64) -> String {
    format!("retrora-loadout-{}-{preset}", schema.to_ascii_lowercase())
}

/// Gives a modern build's athena profile its loadouts, once each, filled from the older `favorite_*` stats (what the player
/// last wore in a build of this family).
fn ensure_modern_loadouts(profile: &mut Value) -> bool {
    let attributes = attributes_mut(profile).clone();
    let mut presets = attributes.get("loadout_presets").cloned().filter(Value::is_object).unwrap_or_else(|| json!({}));
    let mut touched = false;
    for (schema, slots) in MODERN_LOADOUTS {
        let key = format!("CosmeticLoadout:LoadoutSchema_{schema}");
        if presets[&key]["0"].is_string() {
            continue;
        }
        let slots: Vec<Value> = slots
            .iter()
            .map(|(slot, stat)| {
                let mut entry = json!({ "slot_template": format!("CosmeticLoadoutSlotTemplate:LoadoutSlot_{slot}"), "customization_info": [] });
                let worn = if stat.is_empty() { None } else { attributes.get(*stat).and_then(Value::as_str).filter(|t| t.contains(':')) };
                if let Some(item) = worn {
                    entry["equipped_item"] = json!(item);
                }
                entry
            })
            .collect();
        let id = modern_loadout_id(schema, 0);
        profile["items"][&id] = json!({ "templateId": key, "attributes": { "slots": slots, "display_name": "", "item_seen": true, "favorite": false }, "quantity": 1 });
        presets[&key] = json!({ "0": id });
        touched = true;
    }
    if touched {
        attributes_mut(profile).insert("loadout_presets".into(), presets);
    }
    touched
}

/// Retrora's own equipable player banner (granted to every new account and dev locker).
pub(crate) const RETRORA_BANNER_ICON: &str = "HomebaseBannerIcon:brretrorabanner";
pub(crate) const RETRORA_BANNER_TOKEN: &str = "BannerToken:brretrorabanner";

/// The client's default Platform loadout names `StandardBanner20` and `DefaultColor2`; both must be held in `common_core`,
/// the only profile the 28.01 client builds banner instances from. Every account also gets Retrora's own player banner.
fn ensure_modern_default_banners(profile: &mut Value) -> bool {
    let mut touched = false;
    for (template, seen) in [
        ("HomebaseBannerIcon:StandardBanner20", true),
        ("HomebaseBannerColor:DefaultColor2", true),
        (RETRORA_BANNER_ICON, false),
        (RETRORA_BANNER_TOKEN, false),
    ] {
        let present = profile["items"].as_object().is_some_and(|items| {
            items.iter().any(|(key, item)| {
                key.eq_ignore_ascii_case(template)
                    || item["templateId"].as_str().is_some_and(|id| id.eq_ignore_ascii_case(template))
            })
        });
        if !present {
            profile["items"][template] = json!({
                "templateId": template,
                "attributes": { "item_seen": seen, "favorite": false },
                "quantity": 1,
            });
            touched = true;
        }
    }
    touched
}

/// Every seasonal `GiftBoxUnlock` asset shipped in 28.01 (`pakchunk10-WindowsClient.utoc`,
/// `Content/Items/GiftBoxes/Unlocks/`). `UAthenaGiftingWrapOptionsPanel` reads these from `common_core`
/// alongside the free default wraps on the Blueprint (`GB_Default`, `GB_GiftWrap1..4`).
const MODERN_GIFT_BOX_UNLOCKS: [&str; 19] = [
    "GiftBoxUnlock:S10BattlePassGB",
    "GiftBoxUnlock:S11BattlePassGB",
    "GiftBoxUnlock:S12BattlePassGB",
    "GiftBoxUnlock:S13BattlePassGB",
    "GiftBoxUnlock:S14BattlePassGB",
    "GiftBoxUnlock:S15BattlePassGB",
    "GiftBoxUnlock:S16BattlePassGB",
    "GiftBoxUnlock:S17BattlePassGB",
    "GiftBoxUnlock:S18BattlePassGB",
    "GiftBoxUnlock:S19BattlePassGB",
    "GiftBoxUnlock:S20BattlePassGB",
    "GiftBoxUnlock:S21BattlePassGB",
    "GiftBoxUnlock:S22BattlePassGB",
    "GiftBoxUnlock:S23BattlePassGB",
    "GiftBoxUnlock:S24BattlePassGB",
    "GiftBoxUnlock:S25BattlePassGB",
    "GiftBoxUnlock:S26BattlePassGB",
    "GiftBoxUnlock:S27BattlePassGB",
    "GiftBoxUnlock:S28BattlePassGB",
];

fn ensure_modern_gift_box_unlocks(profile: &mut Value) -> bool {
    let mut touched = false;
    for template in MODERN_GIFT_BOX_UNLOCKS {
        let present = profile["items"].as_object().is_some_and(|items| {
            items.iter().any(|(key, item)| {
                key.eq_ignore_ascii_case(template)
                    || item["templateId"].as_str().is_some_and(|id| id.eq_ignore_ascii_case(template))
            })
        });
        if !present {
            profile["items"][template] = json!({
                "templateId": template,
                "attributes": { "item_seen": true, "favorite": false },
                "quantity": 1,
            });
            touched = true;
        }
    }
    touched
}

fn is_banner_template(template: &str) -> bool {
    let lowered = template.to_ascii_lowercase();
    lowered.starts_with("homebasebannericon:")
        || lowered.starts_with("homebasebannercolor:")
        || lowered.starts_with("bannertoken:")
}

/// Takes every banner item out of an item map and returns them.
fn drop_banners(items: &mut Value) -> Vec<Value> {
    let Some(map) = items.as_object_mut() else { return Vec::new() };
    let keys: Vec<String> = map
        .iter()
        .filter(|(_, item)| item["templateId"].as_str().is_some_and(is_banner_template))
        .map(|(key, _)| key.clone())
        .collect();
    keys.iter().filter_map(|key| map.remove(key)).collect()
}

/// Earned banners found in a 28.01 `athena` profile (a Winterfest gift, an older server's grant) are kept by moving them to
/// `common_core`. Banners the settings unlock are already granted there and are not copied.
fn move_banners_to_common_core(store: &Store, caller: &Caller, seed: &dyn Fn(&str) -> (Value, Value), banners: Vec<Value>) {
    let earned: Vec<Value> = banners.into_iter().filter(|item| item["attributes"]["retrora_unlock"] != json!(true)).collect();
    if earned.is_empty() {
        return;
    }
    let mut core = store.load(&caller.scope(), "common_core").unwrap_or_else(|| {
        let (attributes, items) = seed("common_core");
        fresh(caller, "common_core", attributes, items)
    });
    normalise_items(&mut core["items"]);
    let mut changed = false;
    for item in earned {
        let Some(template) = item["templateId"].as_str().map(str::to_owned) else { continue };
        if owns(&core, &template) {
            continue;
        }
        core["items"][&template] = item;
        changed = true;
    }
    if changed {
        core["rvn"] = json!(core["rvn"].as_i64().unwrap_or(0) + 1);
        core["commandRevision"] = json!(core["commandRevision"].as_i64().unwrap_or(0) + 1);
        core["updated"] = json!(caller.now);
        store.save(&caller.scope(), "common_core", &core);
    }
}

/// The banners a 28.01 account holds in `common_core`, plus the ones its settings unlock and the client's defaults, as a
/// profile-shaped value for [`owns`]. `None` for any other build or profile, whose banners live in the profile itself.
fn modern_core_banners(store: &Store, caller: &Caller, profile_id: &str) -> Option<Value> {
    if caller.family != "modern" || profile_id != "athena" {
        return None;
    }
    let mut core = store.load(&caller.scope(), "common_core").unwrap_or_else(|| json!({ "items": {} }));
    normalise_items(&mut core["items"]);
    let banners: Vec<String> = caller.unlock.iter().filter(|template| is_banner_template(template)).cloned().collect();
    apply_unlocks(&mut core, banners.iter());
    ensure_modern_default_banners(&mut core);
    Some(core)
}

/// `PutModularCosmeticLoadout {loadoutType, presetId, loadoutData}`: the locker saves one schema's loadout. `loadoutData` is the
/// loadout as a JSON string (`{"slots": [...]}`). An item the account does not hold is left out of the saved slot and noted.
fn put_modular_loadout(profile: &mut Value, core_banners: Option<&Value>, body: &Value, violations: &mut Vec<Violation>) -> bool {
    let Some(schema) = body["loadoutType"].as_str().filter(|t| t.starts_with("CosmeticLoadout:")) else { return false };
    let preset = body["presetId"].as_i64().unwrap_or(0).clamp(0, 99);
    let data = match &body["loadoutData"] {
        Value::String(text) => serde_json::from_str::<Value>(text).unwrap_or(Value::Null),
        other => other.clone(),
    };
    let Some(slots) = data["slots"].as_array() else { return false };
    let mut kept = Vec::new();
    let mut synced_favorites: Vec<(&'static str, String)> = Vec::new();
    let is_emotes_schema = schema.eq_ignore_ascii_case("CosmeticLoadout:LoadoutSchema_Emotes");
    let mut synced_dances: [String; 6] = Default::default();
    for (slot_idx, slot) in slots.iter().enumerate() {
        let mut slot = slot.clone();
        let tmpl = slot["slot_template"].as_str().unwrap_or("").to_string();
        if let Some(item) = slot["equipped_item"].as_str().filter(|i| !i.is_empty()).map(String::from) {
            let row = item.rsplit(':').next().unwrap_or(&item);
            let banner_alt_icon = format!("HomebaseBannerIcon:{row}");
            let banner_alt_token = format!("BannerToken:{row}");
            let held_in_core = is_banner_template(&item)
                && core_banners.is_some_and(|core| {
                    owns(core, &item)
                        || (tmpl.ends_with("LoadoutSlot_Banner_Icon")
                            && (owns(core, &banner_alt_icon) || owns(core, &banner_alt_token)))
                });
            let held_in_profile = owns(profile, &item)
                || (tmpl.ends_with("LoadoutSlot_Banner_Icon")
                    && (owns(profile, &banner_alt_icon) || owns(profile, &banner_alt_token)));
            if !held_in_core && !held_in_profile {
                violations.push(Violation { kind: "soft_equip_unowned", detail: format!("{schema}: {item}") });
                if let Some(map) = slot.as_object_mut() {
                    map.remove("equipped_item");
                }
            } else {
                // Keep legacy `favorite_*` attributes and `equipped.json` synced with the Chapter 5 loadout.
                if tmpl.ends_with("LoadoutSlot_Character") {
                    crate::gameplay::note_equipped("character", &item);
                    synced_favorites.push(("favorite_character", item.clone()));
                } else if tmpl.ends_with("LoadoutSlot_Backpack") {
                    crate::gameplay::note_equipped("backpack", &item);
                    synced_favorites.push(("favorite_backpack", item.clone()));
                } else if tmpl.ends_with("LoadoutSlot_Pickaxe") {
                    crate::gameplay::note_equipped("pickaxe", &item);
                    synced_favorites.push(("favorite_pickaxe", item.clone()));
                } else if tmpl.ends_with("LoadoutSlot_Glider") {
                    crate::gameplay::note_equipped("glider", &item);
                    synced_favorites.push(("favorite_glider", item.clone()));
                } else if tmpl.ends_with("LoadoutSlot_Contrails") {
                    synced_favorites.push(("favorite_skydivecontrail", item.clone()));
                } else if tmpl.ends_with("LoadoutSlot_Banner_Icon") {
                    let row = item.rsplit(':').next().unwrap_or(&item).to_string();
                    synced_favorites.push(("banner_icon", row));
                } else if tmpl.ends_with("LoadoutSlot_Banner_Color") {
                    let row = item.rsplit(':').next().unwrap_or(&item).to_string();
                    synced_favorites.push(("banner_color", row));
                } else if is_emotes_schema {
                    let idx = tmpl
                        .rsplit_once("LoadoutSlot_Emote_")
                        .and_then(|(_, n)| n.parse::<usize>().ok())
                        .unwrap_or(slot_idx);
                    if idx < synced_dances.len() {
                        synced_dances[idx] = item.clone();
                    }
                }
            }
        } else if schema.eq_ignore_ascii_case("CosmeticLoadout:LoadoutSchema_Character") {
            if tmpl.ends_with("LoadoutSlot_Backpack") {
                synced_favorites.push(("favorite_backpack", String::new()));
            } else if tmpl.ends_with("LoadoutSlot_Contrails") {
                synced_favorites.push(("favorite_skydivecontrail", String::new()));
            }
        }
        kept.push(slot);
    }
    let attributes = attributes_mut(profile);
    for (stat, value) in synced_favorites {
        attributes.insert(stat.into(), json!(value));
    }
    if is_emotes_schema {
        attributes.insert("favorite_dance".into(), json!(synced_dances));
    }
    let mut presets = attributes.get("loadout_presets").cloned().filter(Value::is_object).unwrap_or_else(|| json!({}));
    let index = preset.to_string();
    let id = presets[schema][&index].as_str().map(String::from).unwrap_or_else(|| modern_loadout_id(schema.trim_start_matches("CosmeticLoadout:LoadoutSchema_"), preset));
    presets[schema][&index] = json!(id);
    attributes.insert("loadout_presets".into(), presets);
    let mut item_attributes = json!({ "slots": kept, "display_name": "", "item_seen": true, "favorite": false });
    if let Some(extra) = data.as_object() {
        for (k, v) in extra.iter().filter(|(k, _)| k.as_str() != "slots") {
            item_attributes[k] = v.clone();
        }
    }
    profile["items"][&id] = json!({ "templateId": schema, "attributes": item_attributes, "quantity": 1 });
    true
}

/// The `favorite_*` stat each Battle Royale slot is stored under.
fn stat_for_slot(slot: &str) -> Option<(&'static str, bool)> {
    // `true` when the slot holds a list of items rather than one.
    Some(match slot {
        "Character" => ("favorite_character", false),
        "Backpack" => ("favorite_backpack", false),
        "Pickaxe" => ("favorite_pickaxe", false),
        "Glider" => ("favorite_glider", false),
        "SkyDiveContrail" => ("favorite_skydivecontrail", false),
        "LoadingScreen" => ("favorite_loadingscreen", false),
        "MusicPack" => ("favorite_musicpack", false),
        "Dance" => ("favorite_dance", true),
        "ItemWrap" => ("favorite_itemwraps", true),
        _ => return None,
    })
}

fn attributes_mut(profile: &mut Value) -> &mut Map<String, Value> {
    if !profile["stats"]["attributes"].is_object() {
        profile["stats"] = json!({ "attributes": {} });
    }
    profile["stats"]["attributes"].as_object_mut().unwrap()
}

/// Whether the profile holds an item by this id: the item's key, or its template id, compared
/// without regard to case (the client is not consistent about it).
fn owns(profile: &Value, id: &str) -> bool {
    let Some(items) = profile["items"].as_object() else { return false };
    items.iter().any(|(key, item)| {
        key.eq_ignore_ascii_case(id)
            || item["templateId"].as_str().is_some_and(|t| t.eq_ignore_ascii_case(id))
    })
}

fn ensure_season_12_athena(profile: &mut Value) -> bool {
    let mut changed = false;
    if !profile["items"].is_object() {
        profile["items"] = json!({});
        changed = true;
    }
    if profile["items"].get("sandbox_loadout").is_none() {
        profile["items"]["sandbox_loadout"] = json!({
            "templateId": "CosmeticLocker:cosmeticlocker_athena",
            "attributes": {
                "locker_slots_data": { "slots": {} },
                "locker_name": "Loadout 1",
                "banner_icon_template": "StandardBanner1",
                "banner_color_template": "DefaultColor1",
                "item_seen": true,
                "favorite": false,
            },
            "quantity": 1,
        });
        changed = true;
    }
    let attrs = attributes_mut(profile);
    for (k, v) in [
        ("loadouts", json!(["sandbox_loadout"])),
        ("active_loadout_index", json!(0)),
        ("last_applied_loadout", json!("sandbox_loadout")),
        ("use_random_loadout", json!(false)),
        ("past_seasons", json!([])),
        ("vote_data", json!({})),
        ("season_match_boost", json!(0)),
        ("season_friend_match_boost", json!(0)),
    ] {
        if !attrs.contains_key(k) {
            attrs.insert(k.into(), v);
            changed = true;
        }
    }
    changed
}

fn set_cosmetic_locker_slot(profile: &mut Value, body: &Value, changes: &mut Vec<Value>) -> bool {
    let locker_id = body["lockerItem"].as_str().unwrap_or("sandbox_loadout").to_string();
    let category = body["category"].as_str().unwrap_or("").trim();
    if category.is_empty() {
        return false;
    }
    let item = body["itemToSlot"].as_str().unwrap_or("");
    let slot_index = body["slotIndex"].as_i64().unwrap_or(0);
    if !profile["items"].is_object() {
        profile["items"] = json!({});
    }
    let entry = profile["items"]
        .as_object_mut()
        .unwrap()
        .entry(locker_id.clone())
        .or_insert_with(|| json!({
            "templateId": "CosmeticLocker:cosmeticlocker_athena",
            "attributes": {
                "locker_slots_data": { "slots": {} },
                "locker_name": "Loadout",
                "banner_icon_template": "",
                "banner_color_template": "",
                "item_seen": true,
                "favorite": false,
            },
            "quantity": 1,
        }));
    if !entry["attributes"]["locker_slots_data"]["slots"].is_object() {
        entry["attributes"]["locker_slots_data"] = json!({ "slots": {} });
    }
    let slots_obj = entry["attributes"]["locker_slots_data"]["slots"].as_object_mut().unwrap();
    let slot = slots_obj.entry(category.to_string()).or_insert_with(|| json!({ "items": [], "activeVariants": [] }));
    let mut items: Vec<Value> = slot["items"].as_array().cloned().unwrap_or_default();
    if slot_index >= 0 {
        let idx = slot_index as usize;
        while items.len() <= idx {
            items.push(json!(""));
        }
        items[idx] = json!(item);
    } else {
        let fill_count = if category.eq_ignore_ascii_case("ItemWrap") { 7 } else { 1 };
        items = vec![json!(item); fill_count];
    }
    slot["items"] = Value::Array(items);
    let mirror_variants = body.get("variantUpdates").and_then(Value::as_array).cloned();
    if let Some(ref variants) = mirror_variants {
        let idx = slot_index.max(0) as usize;
        let mut active: Vec<Value> = slot["activeVariants"].as_array().cloned().unwrap_or_default();
        while active.len() <= idx {
            active.push(Value::Null);
        }
        active[idx] = json!({ "variants": variants });
        slot["activeVariants"] = Value::Array(active);
    }
    let locker_slots_snapshot = entry["attributes"]["locker_slots_data"].clone();
    changes.push(json!({
        "changeType": "itemAttrChanged",
        "itemId": locker_id,
        "attributeName": "locker_slots_data",
        "attributeValue": locker_slots_snapshot,
    }));
    if let (false, Some(variants)) = (item.is_empty(), mirror_variants) {
        if let Some(owned_item) = profile["items"].get_mut(item) {
            let mut item_variants = owned_item["attributes"]["variants"].as_array().cloned().unwrap_or_default();
            let mut mirrored = false;
            for upd in &variants {
                let Some(channel) = upd["channel"].as_str().filter(|s| !s.is_empty()) else { continue };
                let Some(active_val) = upd["active"].as_str().filter(|s| !s.is_empty()) else { continue };
                if let Some(existing) = item_variants.iter_mut().find(|v| v["channel"].as_str() == Some(channel)) {
                    existing["active"] = json!(active_val);
                    mirrored = true;
                } else {
                    let owned = upd["owned"].as_array().cloned().unwrap_or_else(|| vec![json!(active_val)]);
                    item_variants.push(json!({ "channel": channel, "active": active_val, "owned": owned }));
                    mirrored = true;
                }
            }
            if mirrored {
                owned_item["attributes"]["variants"] = Value::Array(item_variants.clone());
                changes.push(json!({
                    "changeType": "itemAttrChanged",
                    "itemId": item,
                    "attributeName": "variants",
                    "attributeValue": item_variants,
                }));
            }
        }
    }
    true
}

fn set_cosmetic_locker_banner(profile: &mut Value, body: &Value, changes: &mut Vec<Value>) -> bool {
    let locker_id = body["lockerItem"].as_str().unwrap_or("sandbox_loadout").to_string();
    let icon = body["bannerIconTemplateName"].as_str().unwrap_or("").to_string();
    let color = body["bannerColorTemplateName"].as_str().unwrap_or("").to_string();
    if !profile["items"].is_object() {
        profile["items"] = json!({});
    }
    let entry = profile["items"]
        .as_object_mut()
        .unwrap()
        .entry(locker_id.clone())
        .or_insert_with(|| json!({
            "templateId": "CosmeticLocker:cosmeticlocker_athena",
            "attributes": { "locker_slots_data": { "slots": {} }, "locker_name": "Loadout" },
            "quantity": 1,
        }));
    entry["attributes"]["banner_icon_template"] = json!(icon);
    entry["attributes"]["banner_color_template"] = json!(color);
    changes.push(json!({ "changeType": "itemAttrChanged", "itemId": locker_id, "attributeName": "banner_icon_template", "attributeValue": icon }));
    changes.push(json!({ "changeType": "itemAttrChanged", "itemId": locker_id, "attributeName": "banner_color_template", "attributeValue": color }));
    true
}

fn set_cosmetic_locker_name(profile: &mut Value, body: &Value, changes: &mut Vec<Value>) -> bool {
    let locker_id = body["lockerItem"].as_str().unwrap_or("sandbox_loadout").to_string();
    let name = body["name"].as_str().unwrap_or("").trim().chars().take(32).collect::<String>();
    if name.is_empty() {
        return false;
    }
    if let Some(entry) = profile["items"].get_mut(&locker_id) {
        entry["attributes"]["locker_name"] = json!(name);
        changes.push(json!({ "changeType": "itemAttrChanged", "itemId": locker_id, "attributeName": "locker_name", "attributeValue": name }));
        return true;
    }
    false
}

fn copy_cosmetic_loadout(profile: &mut Value, body: &Value, changes: &mut Vec<Value>) -> bool {
    let source_index = body["sourceIndex"].as_i64().unwrap_or(0);
    let target_index = body["targetIndex"].as_i64().unwrap_or(0);
    if target_index < 0 || target_index > 100 || source_index < 0 {
        return false;
    }
    if !profile["items"].is_object() {
        profile["items"] = json!({});
    }
    let mut loadouts: Vec<String> = profile["stats"]["attributes"]["loadouts"]
        .as_array()
        .map(|arr| arr.iter().filter_map(Value::as_str).map(String::from).collect())
        .unwrap_or_else(|| vec!["sandbox_loadout".to_string()]);
    if loadouts.is_empty() {
        loadouts.push("sandbox_loadout".to_string());
    }
    let source_id = if source_index == 0 {
        "sandbox_loadout".to_string()
    } else {
        match loadouts.get(source_index as usize) {
            Some(id) if !id.is_empty() => id.clone(),
            _ => return false,
        }
    };
    let Some(source_item) = profile["items"].get(&source_id).cloned() else {
        return false;
    };
    let target_idx = target_index as usize;
    while loadouts.len() <= target_idx {
        loadouts.push(String::new());
    }
    let target_id = if target_index == 0 {
        "sandbox_loadout".to_string()
    } else if !loadouts[target_idx].is_empty() {
        loadouts[target_idx].clone()
    } else {
        let id = format!("retrora_loadout_{target_idx}");
        loadouts[target_idx] = id.clone();
        id
    };
    let mut copied = source_item;
    if let Some(opt_name) = body["optNewNameForTarget"].as_str().map(str::trim).filter(|s| !s.is_empty()) {
        copied["attributes"]["locker_name"] = json!(opt_name.chars().take(32).collect::<String>());
    }
    let is_new = profile["items"].get(&target_id).is_none();
    profile["items"][&target_id] = copied.clone();
    if is_new {
        changes.push(json!({ "changeType": "itemAdded", "itemId": target_id, "item": copied }));
    } else {
        changes.push(json!({
            "changeType": "itemAttrChanged",
            "itemId": target_id,
            "attributeName": "locker_slots_data",
            "attributeValue": copied["attributes"]["locker_slots_data"].clone(),
        }));
    }
    let attrs = attributes_mut(profile);
    attrs.insert("loadouts".into(), json!(loadouts));
    attrs.insert("active_loadout_index".into(), json!(target_index));
    attrs.insert("last_applied_loadout".into(), json!(target_id));
    changes.push(json!({ "changeType": "statModified", "name": "loadouts", "value": json!(loadouts) }));
    changes.push(json!({ "changeType": "statModified", "name": "active_loadout_index", "value": target_index }));
    changes.push(json!({ "changeType": "statModified", "name": "last_applied_loadout", "value": target_id }));
    true
}

fn delete_cosmetic_loadout(profile: &mut Value, body: &Value, changes: &mut Vec<Value>) -> bool {
    let index = body["index"].as_i64().unwrap_or(-1);
    if index <= 0 {
        return false;
    }
    let mut loadouts: Vec<String> = profile["stats"]["attributes"]["loadouts"]
        .as_array()
        .map(|arr| arr.iter().filter_map(Value::as_str).map(String::from).collect())
        .unwrap_or_default();
    let idx = index as usize;
    if idx >= loadouts.len() || loadouts[idx].is_empty() {
        return false;
    }
    let removed_id = std::mem::take(&mut loadouts[idx]);
    if let Some(items) = profile["items"].as_object_mut() {
        if items.remove(&removed_id).is_some() {
            changes.push(json!({ "changeType": "itemRemoved", "itemId": removed_id }));
        }
    }
    let fallback_index = body["fallbackLoadoutIndex"].as_i64().unwrap_or(0).max(0);
    let attrs = attributes_mut(profile);
    attrs.insert("loadouts".into(), json!(loadouts));
    let active = attrs.get("active_loadout_index").and_then(Value::as_i64).unwrap_or(0);
    if active == index {
        let next_active = if fallback_index < loadouts.len() as i64 && !loadouts[fallback_index as usize].is_empty() {
            fallback_index
        } else {
            0
        };
        let next_id = loadouts.get(next_active as usize).filter(|s| !s.is_empty()).map(String::as_str).unwrap_or("sandbox_loadout").to_string();
        attrs.insert("active_loadout_index".into(), json!(next_active));
        attrs.insert("last_applied_loadout".into(), json!(next_id));
        changes.push(json!({ "changeType": "statModified", "name": "active_loadout_index", "value": next_active }));
        changes.push(json!({ "changeType": "statModified", "name": "last_applied_loadout", "value": next_id }));
    }
    changes.push(json!({ "changeType": "statModified", "name": "loadouts", "value": json!(loadouts) }));
    true
}

fn set_random_cosmetic_loadout_flag(profile: &mut Value, body: &Value, changes: &mut Vec<Value>) -> bool {
    let random = body["random"].as_bool().unwrap_or(false);
    attributes_mut(profile).insert("use_random_loadout".into(), json!(random));
    changes.push(json!({ "changeType": "statModified", "name": "use_random_loadout", "value": random }));
    true
}

fn equip(profile: &mut Value, body: &Value, changes: &mut Vec<Value>, violations: &mut Vec<Violation>) -> bool {
    let Some(slot) = body["slotName"].as_str() else { return false };
    let Some((stat, is_list)) = stat_for_slot(slot) else { return false };
    let item = body["itemToSlot"].as_str().unwrap_or("").to_string();
    // An empty id clears the slot. Anything else has to be something the account holds; a request
    // to wear an item it does not own is refused, and noted. (A soft flag: it never bans by itself,
    // because how the real client names items in this command has not been confirmed yet.)
    if !item.is_empty() && !owns(profile, &item) {
        violations.push(Violation { kind: "soft_equip_unowned", detail: format!("{slot}: {item}") });
        return false;
    }
    let index = body["indexWithinSlot"].as_i64().unwrap_or(0).max(0) as usize;

    let attributes = attributes_mut(profile);
    let value = if is_list {
        let mut list: Vec<Value> = attributes
            .get(stat)
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default();
        // `-1` is the client's "every slot".
        let all = body["indexWithinSlot"].as_i64() == Some(-1);
        let len = if slot == "Dance" { 6 } else { 7 };
        while list.len() < len {
            list.push(json!(""));
        }
        if all {
            list.iter_mut().for_each(|v| *v = json!(item));
        } else if index < list.len() {
            list[index] = json!(item);
        }
        Value::Array(list)
    } else {
        json!(item)
    };
    attributes.insert(stat.into(), value.clone());
    if !is_list {
        crate::gameplay::note_equipped(slot.to_ascii_lowercase().as_str(), &item);
    }
    changes.push(json!({ "changeType": "statModified", "name": stat, "value": value }));
    true
}

/// `SetBattleRoyaleBanner` / `SetHomebaseBanner`: pick the banner icon and colour. The stats hold the
/// row names (`StandardBanner1`, `DefaultColor1`); the command may name either the row or the full
/// template id (`HomebaseBannerIcon:StandardBanner1`), and either spelling of the key. A banner the
/// account does not hold is refused and noted, like any other unowned item.
fn set_banner(profile: &mut Value, core_banners: Option<&Value>, body: &Value, changes: &mut Vec<Value>, violations: &mut Vec<Violation>) -> bool {
    let pick = |keys: &[&str]| -> Option<String> {
        keys.iter().find_map(|k| body[*k].as_str()).map(String::from)
    };
    let icon = pick(&["homebaseBannerIconId", "HomebaseBannerIconId", "bannerIconId", "BannerIconId"]);
    let color = pick(&["homebaseBannerColorId", "HomebaseBannerColorId", "bannerColorId", "BannerColorId"]);
    let mut touched = false;
    for (value, kind, stat) in [(icon, "HomebaseBannerIcon", "banner_icon"), (color, "HomebaseBannerColor", "banner_color")] {
        let Some(value) = value else { continue };
        let row = value.rsplit(':').next().unwrap_or(&value).to_string();
        let template = format!("{kind}:{row}");
        let token_template = (kind == "HomebaseBannerIcon").then(|| format!("BannerToken:{row}"));
        let owned = owns(profile, &template)
            || core_banners.is_some_and(|core| owns(core, &template))
            || token_template.as_deref().is_some_and(|tok| {
                owns(profile, tok) || core_banners.is_some_and(|core| owns(core, tok))
            });
        if !row.is_empty() && !owned {
            violations.push(Violation { kind: "soft_equip_unowned", detail: format!("{kind}: {row}") });
            continue;
        }
        attributes_mut(profile).insert(stat.into(), json!(row));
        changes.push(json!({ "changeType": "statModified", "name": stat, "value": row }));
        touched = true;
    }
    touched
}

fn set_single_favorite(profile: &mut Value, body: &Value, changes: &mut Vec<Value>) -> bool {
    let Some(id) = body["targetItemId"].as_str().filter(|s| !s.is_empty()) else { return false };
    let Some(flag) = body["bFavorite"].as_bool() else { return false };
    let Some(item) = profile["items"].get_mut(id) else { return false };
    item["attributes"]["favorite"] = json!(flag);
    changes.push(json!({
        "changeType": "itemAttrChanged",
        "itemId": id,
        "attributeName": "favorite",
        "attributeValue": flag,
    }));
    true
}

fn set_favorites(profile: &mut Value, body: &Value, changes: &mut Vec<Value>) -> bool {
    let ids: Vec<String> = body["itemIds"]
        .as_array()
        .map(|a| a.iter().filter_map(|v| v.as_str().map(String::from)).collect())
        .unwrap_or_default();
    let flags: Vec<bool> = body["itemFavStatus"]
        .as_array()
        .map(|a| a.iter().map(|v| v.as_bool().unwrap_or(false)).collect())
        .unwrap_or_default();
    let mut any = false;
    for (id, flag) in ids.iter().zip(flags) {
        if let Some(item) = profile["items"].get_mut(id) {
            item["attributes"]["favorite"] = json!(flag);
            changes.push(json!({
                "changeType": "itemAttrChanged",
                "itemId": id,
                "attributeName": "favorite",
                "attributeValue": flag,
            }));
            any = true;
        }
    }
    any
}

fn mark_seen(profile: &mut Value, body: &Value, changes: &mut Vec<Value>) -> bool {
    let ids: Vec<String> = body["itemIds"]
        .as_array()
        .map(|a| a.iter().filter_map(|v| v.as_str().map(String::from)).collect())
        .unwrap_or_default();
    let mut any = false;
    for id in ids {
        if let Some(item) = profile["items"].get_mut(&id) {
            item["attributes"]["item_seen"] = json!(true);
            changes.push(json!({
                "changeType": "itemAttrChanged",
                "itemId": id,
                "attributeName": "item_seen",
                "attributeValue": true,
            }));
            any = true;
        }
    }
    any
}

#[cfg(test)]
mod athena_daily_tests {
    use super::*;

    #[test]
    fn season_one_xp_carries_into_levels_from_the_pak_table_and_level_25_gives_its_glider() {
        // A profile as Retrora made them before (level 0) with one daily's XP: the lobby showed "Level 0, 500 / 0".
        let mut profile = json!({ "items": {}, "stats": { "attributes": { "season_num": 1, "level": 0, "xp": 500 } } });
        assert!(settle_season_one_level(&mut profile));
        assert_eq!((profile["stats"]["attributes"]["level"].as_i64(), profile["stats"]["attributes"]["xp"].as_i64()), (Some(3), Some(150)));
        assert!(!settle_season_one_level(&mut profile), "settled once, nothing more changes");
        assert!(profile["items"].get("AthenaGlider:glider_warthog").is_none());
        // Exactly the XP to reach level 25 (the table's total up to 25 is 25,000).
        let to_25: i64 = SEASON_ONE_XP_TO_NEXT[..24].iter().sum();
        assert_eq!(to_25, 25_000);
        profile["stats"]["attributes"]["level"] = json!(1);
        profile["stats"]["attributes"]["xp"] = json!(to_25 + 10);
        assert!(settle_season_one_level(&mut profile));
        assert_eq!((profile["stats"]["attributes"]["level"].as_i64(), profile["stats"]["attributes"]["xp"].as_i64()), (Some(25), Some(10)));
        assert_eq!(profile["items"]["AthenaGlider:glider_warthog"]["templateId"], "AthenaGlider:glider_warthog");
        // Level 100 is the last; a pass setting's level is never lowered.
        profile["stats"]["attributes"]["xp"] = json!(10_000_000);
        settle_season_one_level(&mut profile);
        assert_eq!(profile["stats"]["attributes"]["level"].as_i64(), Some(100));
        let mut passed = json!({ "items": {}, "stats": { "attributes": { "level": 100, "xp": 0 } } });
        settle_season_one_level(&mut passed);
        assert_eq!(passed["stats"]["attributes"]["level"].as_i64(), Some(100));
    }

    #[test]
    fn season_one_dailies_are_handed_out_counted_and_paid() {
        let mut profile = json!({ "items": {}, "stats": { "attributes": { "xp": 0 } }, "rvn": 1 });
        // A first visit: three, none of them squad-only, all different.
        assert!(ensure_athena_dailies(&mut profile, "2026-10-30T12:00:00.000Z", "abc"));
        let first = active_athena_dailies(&profile);
        assert_eq!(first.len(), 3, "{first:?}");
        assert!(first.iter().all(|t| !t.contains("Squad")));
        assert!(!ensure_athena_dailies(&mut profile, "2026-10-30T18:00:00.000Z", "abc"), "the same day adds nothing");
        // Each daily carries its objective's counter, at zero.
        let item = profile["items"].as_object().unwrap().values().next().unwrap().clone();
        let template = item["templateId"].as_str().unwrap().strip_prefix("Quest:").unwrap();
        let (_, backend, needed, stat) = *ATHENA_DAILIES.iter().find(|d| d.0 == template).unwrap();
        assert_eq!(item["attributes"][format!("completion_{backend}")], 0);

        // A match finishes it: completed, capped at its count, and 500 XP paid.
        let store = Store::in_memory();
        store.save("abc", "athena", &profile);
        let done = athena_daily_progress(&store, "abc", &[(stat, needed + 7), ("unrelated", 3)], "2026-10-30T19:00:00.000Z");
        assert_eq!(done, vec![template.to_string()]);
        let after = store.load("abc", "athena").unwrap();
        // 500 XP from level 1: 100 to level 2, 250 to level 3, 150 into level 3 (of its 300).
        assert_eq!((after["stats"]["attributes"]["level"].as_i64(), after["stats"]["attributes"]["xp"].as_i64()), (Some(3), Some(150)));
        let finished = after["items"].as_object().unwrap().values().find(|i| i["templateId"] == item["templateId"]).unwrap();
        assert_eq!((finished["attributes"]["quest_state"].as_str(), finished["attributes"][format!("completion_{backend}")].as_i64()), (Some("Claimed"), Some(needed)));
        assert!(after["rvn"].as_i64() > profile["rvn"].as_i64());

        // The next day tops it back up to three; a reroll swaps one, once.
        let mut next = after.clone();
        assert!(ensure_athena_dailies(&mut next, "2026-10-31T09:00:00.000Z", "abc"));
        assert_eq!(active_athena_dailies(&next).len(), 3);
        let id = next["items"].as_object().unwrap().iter().find(|(_, i)| i["attributes"]["quest_state"] == "Active").map(|(k, _)| k.clone()).unwrap();
        let old = next["items"][&id]["templateId"].clone();
        assert!(reroll_athena_daily(&mut next, &json!({ "questId": id }), "2026-10-31T09:01:00.000Z", "abc"));
        assert!(next["items"].get(&id).is_none());
        assert_eq!(active_athena_dailies(&next).len(), 3);
        assert!(!active_athena_dailies(&next).iter().any(|t| format!("Quest:{t}") == old.as_str().unwrap()));
        let id = next["items"].as_object().unwrap().iter().find(|(_, i)| i["attributes"]["quest_state"] == "Active").map(|(k, _)| k.clone()).unwrap();
        assert!(!reroll_athena_daily(&mut next, &json!({ "questId": id }), "2026-10-31T09:02:00.000Z", "abc"), "one reroll a day");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn modern_and_season_one_share_a_persisted_wallet_but_not_equipped_profiles() {
        let directory = tempfile::tempdir().unwrap();
        let db = std::sync::Arc::new(Mutex::new(crate::db::open(&directory.path().join("wallet.db")).unwrap()));
        let store = Store::with_db(db.clone());
        let account = "00000000000000000000000000000042";
        let modern = format!("{account}@modern");
        let core = json!({
            "rvn": 1,
            "items": {"Currency:MtxPurchased": {"templateId": "Currency:MtxPurchased", "attributes": {"platform": "Shared"}, "quantity": 73_200}}
        });
        let modern_athena = json!({"rvn": 1, "items": {}, "stats": {"attributes": {"favorite_character": "ModernOutfit"}}});
        let classic_athena = json!({"rvn": 1, "items": {}, "stats": {"attributes": {"favorite_character": "ClassicOutfit"}}});
        store.save(account, "common_core", &core);
        db.lock().unwrap().execute(
            "INSERT INTO mcp_profiles (account, profile_id, body) VALUES (?1, 'common_core', ?2)",
            rusqlite::params![modern, json!({"rvn": 1, "items": {"Currency:MtxPurchased": {"quantity": 0}}}).to_string()],
        ).unwrap();
        store.save(account, "athena", &classic_athena);
        store.save(&modern, "athena", &modern_athena);
        assert_eq!(store.wallet_balance(account, None), Some(73_200));
        assert_eq!(store.wallet_balance(&modern, None), Some(73_200));
        let mut spent = core.clone();
        spent["rvn"] = json!(2);
        spent["items"]["Currency:MtxPurchased"]["quantity"] = json!(72_000);
        store.save_purchase(&modern, &spent, &modern_athena, Some(1), Some(1)).unwrap();
        assert_eq!(store.wallet_balance(account, None), Some(72_000));
        assert_eq!(store.wallet_balance(&modern, None), Some(72_000));
        assert_eq!(store.load(account, "athena").unwrap()["stats"]["attributes"]["favorite_character"], "ClassicOutfit");
        assert_eq!(store.load(&modern, "athena").unwrap()["stats"]["attributes"]["favorite_character"], "ModernOutfit");
        let connection = db.lock().unwrap();
        let legacy: i64 = connection.query_row(
            "SELECT json_extract(body, '$.items.\"Currency:MtxPurchased\".quantity') FROM mcp_profiles WHERE account = ?1 AND profile_id = 'common_core'",
            [&modern],
            |row| row.get(0),
        ).unwrap();
        assert_eq!(legacy, 0);
    }

    #[test]
    fn cross_version_sync_shares_vbucks_purchases_and_equipped_skin_glider_pickaxe() {
        let store = Store::in_memory();
        let classic = Caller { account: "sync-user", now: "2026-12-22T12:00:00.000Z", ..caller() };
        let modern = Caller { account: "sync-user", family: "modern", build_season: None, build_major: Some(28), now: "2026-12-22T12:01:00.000Z", ..caller() };
        let ot = Caller { account: "sync-user", family: "ot", build_season: Some(1), build_major: None, now: "2026-12-22T12:02:00.000Z", ..caller() };

        // Seed classic, modern, and ot profiles.
        run(&store, &classic, "common_core", "QueryProfile", &json!({}), -1, &seed);
        run(&store, &classic, "athena", "QueryProfile", &json!({}), -1, &seed);
        run(&store, &modern, "athena", "QueryProfile", &json!({}), -1, &seed);
        run(&store, &ot, "athena", "QueryProfile", &json!({}), -1, &seed);

        // V-Bucks balance matches across common_core, profile0, classic, modern, and ot.
        assert_eq!(store.wallet_balance("sync-user", None), Some(50_000));
        assert_eq!(store.wallet_balance("sync-user@modern", None), Some(50_000));
        assert_eq!(store.wallet_balance("sync-user@ot", None), Some(50_000));
        let p0 = run(&store, &classic, "profile0", "QueryProfile", &json!({}), -1, &seed);
        assert_eq!(p0["profileChanges"][0]["profile"]["items"]["Currency:MtxPurchased"]["quantity"], 50_000);

        // Add owned skin, glider, and pickaxe to @modern (persistent, not retrora_unlock).
        let skin = "AthenaCharacter:CID_028_Athena_Commando_F";
        let glider = "AthenaGlider:Glider_ID_003_Red";
        let pickaxe = "AthenaPickaxe:Pickaxe_ID_011_Medieval";
        let mut modern_athena = store.load("sync-user@modern", "athena").unwrap();
        for t in [skin, glider, pickaxe] {
            modern_athena["items"][t] = json!({ "templateId": t, "attributes": {}, "quantity": 1 });
        }
        store.save("sync-user@modern", "athena", &modern_athena);

        // Query classic and @ot -> all three persistent purchases sync over!
        let classic_reply = run(&store, &classic, "athena", "QueryProfile", &json!({}), -1, &seed);
        let classic_items = &classic_reply["profileChanges"][0]["profile"]["items"];
        assert_eq!(classic_items[skin]["templateId"], skin);
        assert_eq!(classic_items[glider]["templateId"], glider);
        assert_eq!(classic_items[pickaxe]["templateId"], pickaxe);
        let ot_reply = run(&store, &ot, "athena", "QueryProfile", &json!({}), -1, &seed);
        assert_eq!(ot_reply["profileChanges"][0]["profile"]["items"][skin]["templateId"], "AthenaCharacter.CID_028_Athena_Commando_F");
        assert_eq!(store.load("sync-user@ot", "athena").unwrap()["items"][skin]["templateId"], skin);

        // With optional sync_equipped_loadout off (default), equipping in classic does NOT overwrite @modern or @ot!
        let equip_classic = Caller { now: "2026-12-22T12:03:00.000Z", ..classic };
        for (slot, item) in [("Character", skin), ("Glider", glider), ("Pickaxe", pickaxe)] {
            run(&store, &equip_classic, "athena", "EquipBattleRoyaleCustomization", &json!({ "slotName": slot, "itemToSlot": item }), -1, &seed);
        }
        let isolated_modern = store.load("sync-user@modern", "athena").unwrap();
        assert_ne!(isolated_modern["stats"]["attributes"]["favorite_character"], skin);
        let isolated_ot = store.load("sync-user@ot", "athena").unwrap();
        assert_ne!(isolated_ot["stats"]["attributes"]["favorite_character"], skin);

        // When the optional sync-equipped toggle is enabled (`propagate_shared_equipped`), equipped slots sync across versions!
        let classic_after = store.load("sync-user", "athena").unwrap();
        propagate_shared_equipped(&store, &equip_classic, &classic_after);
        let synced_modern = store.load("sync-user@modern", "athena").unwrap();
        assert_eq!(synced_modern["stats"]["attributes"]["favorite_character"], skin);
        assert_eq!(synced_modern["stats"]["attributes"]["favorite_glider"], glider);
        assert_eq!(synced_modern["stats"]["attributes"]["favorite_pickaxe"], pickaxe);
        let preset_id = synced_modern["stats"]["attributes"]["loadout_presets"]["CosmeticLoadout:LoadoutSchema_Character"]["0"].as_str().unwrap();
        let slots = synced_modern["items"][preset_id]["attributes"]["slots"].as_array().unwrap();
        assert!(slots.iter().any(|s| s["slot_template"].as_str().unwrap().ends_with("LoadoutSlot_Character") && s["equipped_item"] == skin));
        assert!(slots.iter().any(|s| s["slot_template"].as_str().unwrap().ends_with("LoadoutSlot_Glider") && s["equipped_item"] == glider));
        assert!(slots.iter().any(|s| s["slot_template"].as_str().unwrap().ends_with("LoadoutSlot_Pickaxe") && s["equipped_item"] == pickaxe));

        let synced_ot = store.load("sync-user@ot", "athena").unwrap();
        assert_eq!(synced_ot["stats"]["attributes"]["favorite_character"], skin);
        assert_eq!(synced_ot["stats"]["attributes"]["favorite_glider"], glider);
        assert_eq!(synced_ot["stats"]["attributes"]["favorite_pickaxe"], pickaxe);

        let loadout = store.equipped_loadout("sync-user");
        assert_eq!(loadout.character, "CID_028_Athena_Commando_F");
        assert_eq!(loadout.glider, "Glider_ID_003_Red");
        assert_eq!(loadout.pickaxe, "Pickaxe_ID_011_Medieval");
    }

    #[test]
    fn classic_sync_blocks_non_181_and_custom_characters() {
        assert!(is_181_compatible_character("AthenaCharacter:CID_028_Athena_Commando_F"));
        assert!(is_181_compatible_character("AthenaCharacter:CID_001_Athena_Commando_F_Default"));
        assert!(is_181_compatible_character("AthenaCharacter:CID_030_Athena_Commando_M_Halloween"));
        assert!(!is_181_compatible_character("AthenaCharacter:CID_031_Athena_Commando_M_Retro"));
        assert!(!is_181_compatible_character("AthenaCharacter:CID_Retrora_TravisScott_Galaxy"));
        assert!(!is_181_compatible_character("AthenaCharacter:character_titanium_npc"));
        assert!(!is_classic_compatible_character("AthenaCharacter:CID_Retrora_TravisScott_Galaxy"));
        assert!(!is_classic_compatible_character("AthenaCharacter:character_titanium_npc"));
        assert!(!is_classic_compatible_character("AthenaCharacter:CID_703_Athena_Commando_M_Cyclone"));
        assert!(is_classic_compatible_character("AthenaCharacter:CID_028_Athena_Commando_F"));
    }

    #[test]
    fn stale_modern_locker_save_keeps_the_crew_entitlement() {
        let directory = tempfile::tempdir().unwrap();
        let db = std::sync::Arc::new(Mutex::new(crate::db::open(&directory.path().join("crew.db")).unwrap()));
        let account = crate::db::create_account(&db, "CrewFixture", "test-hash", false).unwrap();
        let account_key = crate::og::render_account_id(account.id);
        let scope = format!("{account_key}@modern");
        let store = Store::with_db(db.clone());
        let mut stale = json!({
            "items": {}, "stats": { "attributes": { "level": 5 } }, "rvn": 1, "commandRevision": 1,
        });
        store.save(&scope, "athena", &stale);
        assert!(grant_winterfest_crew_pack(&db, account.id).unwrap());
        assert!(store.save_modern_athena(&scope, &mut stale));
        assert!(store.has_winterfest_crew_pack(&account_key));
        assert!(store.owns_season_28_pass(&account_key));
        assert_eq!(stale["stats"]["attributes"]["level"], 5);
        assert_eq!(stale["items"][WINTERFEST_CREW_COSMETICS[0].0]["quantity"], 1);
        assert!(!grant_winterfest_crew_pack(&db, account.id).unwrap());
        assert_eq!(store.wallet_balance(&scope, None), Some(1000));
    }

    #[test]
    fn web_dailies_roll_over_without_overwriting_equipped_items_or_other_seasons() {
        let connection = rusqlite::Connection::open_in_memory().unwrap();
        let now = "2026-10-30T12:00:00.000Z";
        ensure_web_dailies(&connection, 1, now).unwrap();
        let read = |account: i64| -> Value {
            let raw: String = connection.query_row("SELECT body FROM mcp_profiles WHERE account = ?1 AND profile_id = 'athena'", [format!("{account:032x}")], |row| row.get(0)).unwrap();
            serde_json::from_str(&raw).unwrap()
        };
        let mut profile = read(1);
        assert_eq!(web_daily_challenges(&profile).as_array().unwrap().len(), 3);
        profile["items"]["equipped-outfit"] = json!({"templateId":"AthenaCharacter:CID_028_Athena_Commando_F","attributes":{"favorite":true}});
        let counts: Vec<_> = ATHENA_DAILIES.iter().map(|daily| (daily.3, daily.2)).collect();
        let (done, changed) = apply_athena_daily_progress(&mut profile, &counts, now);
        assert!(changed);
        assert_eq!(done.len(), 3);
        // 1500 XP from level 1: 100 + 250 + 300 + 350 take it to level 5, with 500 of that level's 700.
        assert_eq!((profile["stats"]["attributes"]["level"].as_i64(), profile["stats"]["attributes"]["xp"].as_i64()), (Some(5), Some(500)));
        save_athena_profile(&connection, &format!("{:032x}", 1), &profile).unwrap();
        ensure_web_dailies(&connection, 1, now).unwrap();
        assert_eq!(read(1), profile);
        ensure_web_dailies(&connection, 1, "2026-10-31T00:01:00.000Z").unwrap();
        let next = read(1);
        assert_eq!(web_daily_challenges(&next).as_array().unwrap().len(), 1);
        assert_eq!(next["items"]["equipped-outfit"], profile["items"]["equipped-outfit"]);
        ensure_web_dailies(&connection, 2, now).unwrap();
        assert_eq!(web_daily_challenges(&read(2)).as_array().unwrap().len(), 3);
        let foreign = json!({"stats":{"attributes":{"season_num":2,"xp":400}},"items":{"other":"preserved"}});
        save_athena_profile(&connection, &format!("{:032x}", 3), &foreign).unwrap();
        ensure_web_dailies(&connection, 3, now).unwrap();
        assert_eq!(read(3), foreign);
        assert!(web_daily_challenges(&foreign).is_null());
    }

    #[test]
    fn web_daily_rewards_are_atomic_duplicate_safe_and_retryable_after_save_failure() {
        let database = std::sync::Arc::new(std::sync::Mutex::new(rusqlite::Connection::open_in_memory().unwrap()));
        let now = "2026-10-30T12:00:00.000Z";
        let key = format!("{:032x}", 1);
        {
            let connection = database.lock().unwrap();
            ensure_web_dailies(&connection, 1, now).unwrap();
            let raw: String = connection.query_row("SELECT body FROM mcp_profiles WHERE account = ?1", [&key], |row| row.get(0)).unwrap();
            let mut profile: Value = serde_json::from_str(&raw).unwrap();
            profile["items"] = json!({"daily":{"templateId":"Quest:AthenaDaily_Outlive","attributes":{"quest_state":"Active","completion_daily_athena_outlive_players_v2":0}}});
            save_athena_profile(&connection, &key, &profile).unwrap();
            connection.execute_batch("CREATE TRIGGER reject_daily BEFORE UPDATE ON mcp_profiles BEGIN SELECT RAISE(FAIL, 'test save failure'); END;").unwrap();
        }
        assert!(credit_web_daily_progress(&database, 1, "match1:outlive:20", &[("outlive_athena", 200)], now).is_err());
        {
            let connection = database.lock().unwrap();
            let receipts: i64 = connection.query_row("SELECT COUNT(*) FROM web_daily_receipts", [], |row| row.get(0)).unwrap_or(0);
            assert_eq!(receipts, 0);
            connection.execute_batch("DROP TRIGGER reject_daily;").unwrap();
        }
        let handles: Vec<_> = (0..2).map(|_| {
            let database = database.clone();
            std::thread::spawn(move || credit_web_daily_progress(&database, 1, "match1:outlive:20", &[("outlive_athena", 200)], now).unwrap())
        }).collect();
        assert_eq!(handles.into_iter().map(|handle| handle.join().unwrap()).filter(|credited| *credited).count(), 1);
        assert!(credit_web_daily_progress(&database, 1, "match1:outlive:21", &[("outlive_athena", 200)], now).unwrap());
        assert!(credit_web_daily_progress(&database, 1, "match1:bad", &[("xp", 500)], now).is_err());
        assert!(credit_web_daily_progress(&database, 1, "match1:bad", &[("outlive_athena", -1)], now).is_err());
        let connection = database.lock().unwrap();
        let raw: String = connection.query_row("SELECT body FROM mcp_profiles WHERE account = ?1", [&key], |row| row.get(0)).unwrap();
        let profile: Value = serde_json::from_str(&raw).unwrap();
        assert_eq!((profile["stats"]["attributes"]["level"].as_i64(), profile["stats"]["attributes"]["xp"].as_i64()), (Some(3), Some(150)), "500 XP is level 3 and 150");
        assert!(web_daily_challenges(&profile).as_array().unwrap().is_empty());
    }

    fn caller() -> Caller<'static> {
        Caller { account: "abc", display: "Player", vbucks: 50_000, now: "2018-01-01T00:00:00.000Z", gameplay: crate::gameplay::Gameplay::default(), founder_pack: false, pass_start_level: 1, unlock: &[], family: "", season: 1, build_season: Some(1), build_major: None, winterfest: crate::gameplay::parse_event_rule("", "winterfest") }
    }

    fn seed(_: &str) -> (Value, Value) {
        (
            json!({ "favorite_character": "", "favorite_dance": ["", "", "", "", "", ""] }),
            json!({
                "CID_1": { "templateId": "AthenaCharacter:CID_1", "attributes": {}, "quantity": 1 },
                "EID_Wave": { "templateId": "AthenaDance:EID_Wave", "attributes": {}, "quantity": 1 },
                "Mine": { "templateId": "AthenaPickaxe:Mine", "attributes": {}, "quantity": 1 },
            }),
        )
    }

    fn query(store: &Store, id: &str) -> Value {
        run(store, &caller(), id, "QueryProfile", &json!({}), -1, &seed)
    }

    #[test]
    fn modern_locker_includes_shared_cosmetics_without_importing_temporary_unlocks() {
        let store = Store::in_memory();
        let owned = "AthenaCharacter:CID_Shared";
        let temporary = "AthenaCharacter:CID_Temporary";
        let legacy = caller();
        let mut source = query(&store, "athena")["profileChanges"][0]["profile"].clone();
        source["items"][owned] = json!({ "templateId": owned, "quantity": 1 });
        source["items"][temporary] = json!({ "templateId": temporary, "quantity": 1, "attributes": {"retrora_unlock": true} });
        store.save(legacy.account, "athena", &source);

        let modern = Caller { family: "modern", build_season: None, build_major: Some(28), ..legacy };
        let reply = run(&store, &modern, "athena", "QueryProfile", &json!({}), -1, &seed);
        let items = &reply["profileChanges"][0]["profile"]["items"];
        assert_eq!(items[owned]["templateId"], owned);
        assert!(items.get(temporary).is_none());
        let other = Caller { account: "other", ..modern };
        let reply = run(&store, &other, "athena", "QueryProfile", &json!({}), -1, &seed);
        assert!(reply["profileChanges"][0]["profile"]["items"].get(owned).is_none());
    }

    #[test]
    fn modern_locker_syncs_pickaxes_gliders_skins_and_banners_to_181_without_overwriting_equipped() {
        let store = Store::in_memory();
        let classic = caller();
        let modern = Caller { family: "modern", build_season: None, build_major: Some(28), ..caller() };
        // Seed modern athena with a skin, pickaxe, and glider + modern common_core with an earned banner icon & color.
        let mut modern_athena = run(&store, &modern, "athena", "QueryProfile", &json!({}), -1, &seed)["profileChanges"][0]["profile"].clone();
        modern_athena["stats"]["attributes"]["favorite_character"] = json!("AthenaCharacter:CID_ModernSkin");
        modern_athena["items"]["AthenaCharacter:CID_ModernSkin"] = json!({ "templateId": "AthenaCharacter:CID_ModernSkin", "attributes": {}, "quantity": 1 });
        modern_athena["items"]["AthenaPickaxe:Pickaxe_Modern"] = json!({ "templateId": "AthenaPickaxe:Pickaxe_Modern", "attributes": {}, "quantity": 1 });
        modern_athena["items"]["AthenaGlider:Glider_Modern"] = json!({ "templateId": "AthenaGlider:Glider_Modern", "attributes": {}, "quantity": 1 });
        store.save(&modern.scope(), "athena", &modern_athena);

        let mut modern_core = run(&store, &modern, "common_core", "QueryProfile", &json!({}), -1, &seed)["profileChanges"][0]["profile"].clone();
        modern_core["items"]["HomebaseBannerIcon:Banner_S28Earned"] = json!({ "templateId": "HomebaseBannerIcon:Banner_S28Earned", "attributes": {}, "quantity": 1 });
        modern_core["items"]["HomebaseBannerColor:Color_S28Earned"] = json!({ "templateId": "HomebaseBannerColor:Color_S28Earned", "attributes": {}, "quantity": 1 });
        modern_core["items"]["HomebaseBannerIcon:Banner_UnlockOnly"] = json!({ "templateId": "HomebaseBannerIcon:Banner_UnlockOnly", "attributes": { "retrora_unlock": true }, "quantity": 1 });
        store.save(&modern.scope(), "common_core", &modern_core);

        // Classic 1.8.1 receives skin, pickaxe, glider in `athena` and earned banners in both `athena` and `common_core`.
        let c_athena = run(&store, &classic, "athena", "QueryProfile", &json!({}), -1, &seed);
        let items = &c_athena["profileChanges"][0]["profile"]["items"];
        assert!(items.get("AthenaCharacter:CID_ModernSkin").is_some());
        assert!(items.get("AthenaPickaxe:Pickaxe_Modern").is_some());
        assert!(items.get("AthenaGlider:Glider_Modern").is_some());
        assert!(items.get("HomebaseBannerIcon:Banner_S28Earned").is_some());
        assert!(items.get("HomebaseBannerColor:Color_S28Earned").is_some());
        assert!(items.get("HomebaseBannerIcon:Banner_UnlockOnly").is_none());
        // Equipped skin stays per-version (not overwritten by @modern).
        assert_ne!(c_athena["profileChanges"][0]["profile"]["stats"]["attributes"]["favorite_character"], json!("AthenaCharacter:CID_ModernSkin"));

        let c_core = run(&store, &classic, "common_core", "QueryProfile", &json!({}), -1, &seed);
        let core_items = &c_core["profileChanges"][0]["profile"]["items"];
        assert!(core_items.get("HomebaseBannerIcon:Banner_S28Earned").is_some());
        assert!(core_items.get("HomebaseBannerColor:Color_S28Earned").is_some());
        assert!(core_items.get("HomebaseBannerIcon:Banner_UnlockOnly").is_none());
    }

    #[test]
    fn modern_locker_persists_browser_purchase_during_unchanged_client_command() {
        let store = Store::in_memory();
        let legacy = caller();
        let modern = Caller { family: "modern", build_season: None, build_major: Some(28), ..legacy };
        let initial = run(&store, &modern, "athena", "QueryProfile", &json!({}), -1, &seed);
        let revision = initial["profileRevision"].as_i64().unwrap();

        let owned = "AthenaCharacter:CID_SharedPurchase";
        let mut shared = query(&store, "athena")["profileChanges"][0]["profile"].clone();
        shared["items"][owned] = json!({ "templateId": owned, "quantity": 1 });
        store.save(legacy.account, "athena", &shared);

        let reply = run(&store, &modern, "athena", "MarkItemSeen", &json!({"itemIds": []}), revision, &seed);
        assert_eq!(reply["profileRevision"], revision + 1);
        assert_eq!(reply["profileChanges"][0]["profile"]["items"][owned]["templateId"], owned);
        assert_eq!(store.load(&modern.scope(), "athena").unwrap()["items"][owned]["templateId"], owned);
    }

    /// The envelope is the one shape the client parses; a missing field fails the whole login.
    #[test]
    fn a_query_answers_with_the_whole_profile_in_the_clients_envelope() {
        let reply = query(&Store::in_memory(), "athena");
        for key in [
            "profileRevision",
            "profileId",
            "profileChangesBaseRevision",
            "profileChanges",
            "profileCommandRevision",
            "serverTime",
            "responseVersion",
        ] {
            assert!(reply.get(key).is_some(), "{key} missing: {reply}");
        }
        let change = &reply["profileChanges"][0];
        assert_eq!(change["changeType"], "fullProfileUpdate");
        assert_eq!(change["profile"]["profileId"], "athena");
        assert_eq!(change["profile"]["accountId"], "abc");
        assert!(change["profile"]["items"]["CID_1"].is_object());
    }

    /// An equip has to outlive the request, or the locker forgets what was chosen on next launch.
    #[test]
    fn an_equip_is_still_there_on_the_next_query() {
        let store = Store::in_memory();
        let body = json!({ "slotName": "Character", "itemToSlot": "AthenaCharacter:CID_1", "indexWithinSlot": 0 });
        let reply = run(&store, &caller(), "athena", "EquipBattleRoyaleCustomization", &body, 1, &seed);
        assert_eq!(reply["profileChanges"][0]["changeType"], "statModified");
        assert_eq!(reply["profileRevision"], 2);

        let again = query(&store, "athena");
        let attrs = &again["profileChanges"][0]["profile"]["stats"]["attributes"];
        assert_eq!(attrs["favorite_character"], "AthenaCharacter:CID_1");
    }

    /// An emote goes into one slot and leaves the others alone.
    #[test]
    fn an_emote_fills_only_its_slot() {
        let store = Store::in_memory();
        let body = json!({ "slotName": "Dance", "itemToSlot": "AthenaDance:EID_Wave", "indexWithinSlot": 2 });
        run(&store, &caller(), "athena", "EquipBattleRoyaleCustomization", &body, 1, &seed);
        let again = query(&store, "athena");
        let dances = again["profileChanges"][0]["profile"]["stats"]["attributes"]["favorite_dance"].clone();
        assert_eq!(dances[2], "AthenaDance:EID_Wave");
        assert_eq!(dances[0], "");
    }

    /// V-Bucks come from the wallet, as an item the client reads as currency.
    #[test]
    fn the_wallet_is_a_currency_item_in_common_core() {
        let store = Store::in_memory();
        let reply = query(&store, "common_core");
        let coin = &reply["profileChanges"][0]["profile"]["items"]["Currency:MtxPurchased"];
        assert_eq!(coin["templateId"], "Currency:MtxPurchased");
        assert_eq!(coin["quantity"], 50_000);
    }

    /// Items are marked seen and favourited by id; an id that is not held changes nothing.
    #[test]
    fn marking_and_favouriting_touch_only_held_items() {
        let store = Store::in_memory();
        let seen = run(&store, &caller(), "athena", "MarkItemSeen", &json!({ "itemIds": ["CID_1", "NOPE"] }), 1, &seed);
        assert_eq!(seen["profileChanges"].as_array().unwrap().len(), 1);
        let fav = json!({ "itemIds": ["CID_1"], "itemFavStatus": [true] });
        run(&store, &caller(), "athena", "SetItemFavoriteStatusBatch", &fav, 2, &seed);
        let again = query(&store, "athena");
        let item = &again["profileChanges"][0]["profile"]["items"]["CID_1"];
        assert_eq!(item["attributes"]["item_seen"], true);
        assert_eq!(item["attributes"]["favorite"], true);
    }

    fn catalog(id: &str) -> Option<Offer> {
        (id == "offer-1").then(|| Offer { price: 800, template_id: "AthenaPickaxe:ShopPickaxe".into(), vbucks: 0, extra_grants: Vec::new() })
    }

    /// Buying takes V-Bucks, grants the item, and both are still true on the next query.
    #[test]
    fn a_purchase_pays_grants_and_persists() {
        let store = Store::in_memory();
        let body = json!({ "offerId": "offer-1", "purchaseQuantity": 1, "expectedTotalPrice": 800 });
        let reply = purchase(&store, &caller(), &body, &seed, &catalog).unwrap();
        assert_eq!(reply["profileChanges"][0]["quantity"], 49_200);
        assert_eq!(reply["multiUpdate"][0]["profileChanges"][0]["changeType"], "itemAdded");
        assert_eq!(reply["notifications"][0]["type"], "CatalogPurchase");

        let core = query(&store, "common_core");
        assert_eq!(core["profileChanges"][0]["profile"]["items"]["Currency:MtxPurchased"]["quantity"], 49_200);
        let athena = query(&store, "athena");
        assert!(athena["profileChanges"][0]["profile"]["items"]["AthenaPickaxe:ShopPickaxe"].is_object());
    }

    fn with(g: crate::gameplay::Gameplay) -> Caller<'static> {
        Caller { gameplay: g, ..caller() }
    }

    /// Fully unlocked opens the pass; going back to levels closes it again.
    #[test]
    fn the_pass_follows_the_choice() {
        use crate::gameplay::{Gameplay, Pass};
        let store = Store::in_memory();
        let open = with(Gameplay { pass: Pass::Unlocked, ..Gameplay::default() });
        let reply = run(&store, &open, "athena", "QueryProfile", &json!({}), -1, &seed);
        let attrs = &reply["profileChanges"][0]["profile"]["stats"]["attributes"];
        assert_eq!(attrs["book_purchased"], true);
        assert_eq!(attrs["book_level"], 100);

        let earned = with(Gameplay { pass: Pass::Levels, ..Gameplay::default() });
        let reply = run(&store, &earned, "athena", "QueryProfile", &json!({}), -1, &seed);
        let attrs = &reply["profileChanges"][0]["profile"]["stats"]["attributes"];
        assert_eq!(attrs["book_purchased"], false);
        assert_eq!(attrs["book_level"], 1);
    }

    /// Infinite V-Bucks stay infinite after spending.
    #[test]
    fn infinite_vbucks_do_not_run_out() {
        use crate::gameplay::{Gameplay, VBucks};
        let store = Store::in_memory();
        let rich = with(Gameplay { vbucks: VBucks::Infinite, ..Gameplay::default() });
        let reply = query_as(&store, &rich, "common_core");
        let coin = &reply["profileChanges"][0]["profile"]["items"]["Currency:MtxPurchased"];
        assert_eq!(coin["quantity"], crate::gameplay::INFINITE_VBUCKS);
        let body = json!({ "offerId": "offer-1" });
        purchase(&store, &rich, &body, &seed, &catalog).unwrap();
        let after = query_as(&store, &rich, "common_core");
        assert_eq!(after["profileChanges"][0]["profile"]["items"]["Currency:MtxPurchased"]["quantity"], crate::gameplay::INFINITE_VBUCKS);
    }

    fn query_as(store: &Store, who: &Caller, id: &str) -> Value {
        run(store, who, id, "QueryProfile", &json!({}), -1, &seed)
    }

    /// The account holds the tokens that open both sub-games.
    #[test]
    fn common_core_holds_the_access_tokens() {
        let reply = query(&Store::in_memory(), "common_core");
        let items = &reply["profileChanges"][0]["profile"]["items"];
        for token in ["Token:campaignaccess", "Token:athenaaccess"] {
            assert_eq!(items[token]["templateId"], token, "{items}");
            assert_eq!(items[token]["quantity"], 1);
        }
    }

    /// The Founder's Pack follows the player who asked for it.
    ///
    /// **This is a regression test, and the thing it guards is a setting that did nothing.** The
    /// founder's glider and umbrella live in `common_core`, and that code decided whether to add
    /// them by reading the server's global `founder.json` file rather than the caller's choice.
    /// On a hosted server that file is shared by every account, so turning the Founder's Pack on
    /// for yourself either did nothing (the usual case) or gave the pack to everybody. Both are
    /// worse than the setting not existing, because the launcher says it is on.
    #[test]
    fn the_founder_pack_follows_the_player_and_not_the_global_file() {
        let holds_pack = |reply: &Value| {
            reply["profileChanges"][0]["profile"]["items"]
                .as_object()
                .is_some_and(|items| items.keys().any(|k| k.contains("founderspack_")))
        };

        let without = query_as(&Store::in_memory(), &caller(), "common_core");
        assert!(!holds_pack(&without), "the pack appeared with the setting off");

        let with = query_as(
            &Store::in_memory(),
            &Caller { founder_pack: true, ..caller() },
            "common_core",
        );
        assert!(holds_pack(&with), "the setting is on and the founder items are not there");
    }

    /// Each sub-game's profile holds its own access token.
    #[test]
    fn the_subgame_profiles_hold_their_own_tokens() {
        let store = Store::in_memory();
        let story = query(&store, "profile0");
        assert!(story["profileChanges"][0]["profile"]["items"]["Token:campaignaccess"].is_object());
        let br = query(&store, "athena");
        assert!(br["profileChanges"][0]["profile"]["items"]["Token:athenaaccess"].is_object());
    }

    /// The sub-game profiles show the same V-Bucks as `common_core`, including after a purchase.
    #[test]
    fn the_subgame_profiles_mirror_the_wallet() {
        let store = Store::in_memory();
        let coin = |r: &Value| r["profileChanges"][0]["profile"]["items"]["Currency:MtxPurchased"]["quantity"].clone();
        assert_eq!(coin(&query(&store, "profile0")), 50_000);
        purchase(&store, &caller(), &json!({ "offerId": "offer-1" }), &seed, &catalog).unwrap();
        assert_eq!(coin(&query(&store, "common_core")), 49_200);
        assert_eq!(coin(&query(&store, "profile0")), 49_200);
        assert_eq!(coin(&query(&store, "athena")), 49_200);
    }

    /// The wallet is counted by platform: the items say `Shared` and the account says `Epic`.
    #[test]
    fn the_wallet_uses_the_platform_names_the_client_knows() {
        let store = Store::in_memory();
        for id in ["common_core", "profile0"] {
            let reply = query(&store, id);
            let profile = &reply["profileChanges"][0]["profile"];
            assert_eq!(profile["items"]["Currency:MtxPurchased"]["attributes"]["platform"], "Shared", "{id}");
            assert_eq!(profile["stats"]["attributes"]["current_mtx_platform"], "Epic", "{id}");
        }
    }

    /// A wallet stored with a platform name the client does not know is corrected on the next read.
    #[test]
    fn an_old_wallet_platform_is_repaired() {
        let store = Store::in_memory();
        let mut old = query(&store, "common_core")["profileChanges"][0]["profile"].clone();
        old["items"]["Currency:MtxPurchased"]["attributes"]["platform"] = json!("EpicPC");
        store.save("abc", "common_core", &old);
        let after = query(&store, "common_core");
        assert_eq!(after["profileChanges"][0]["profile"]["items"]["Currency:MtxPurchased"]["attributes"]["platform"], "Shared");
    }

    /// Wearing what the account does not own is refused and reported; what it owns is fine, in any case.
    #[test]
    fn equipping_something_unowned_is_refused_and_reported() {
        let store = Store::in_memory();
        let own = json!({ "slotName": "Character", "itemToSlot": "athenacharacter:cid_1", "indexWithinSlot": 0 });
        let (_, v) = run_checked(&store, &caller(), "athena", "EquipBattleRoyaleCustomization", &own, 1, &seed);
        // `CID_1` in the seed is a key; the template id is `AthenaCharacter:CID_1`: owned, any case.
        assert!(v.is_empty(), "{v:?}");
        let stolen = json!({ "slotName": "Character", "itemToSlot": "AthenaCharacter:CID_NOT_MINE", "indexWithinSlot": 0 });
        let (reply, v) = run_checked(&store, &caller(), "athena", "EquipBattleRoyaleCustomization", &stolen, 2, &seed);
        assert_eq!(v.len(), 1);
        assert_eq!(v[0].kind, "soft_equip_unowned");
        let attrs = &reply["profileChanges"][0]["profile"]["stats"]["attributes"];
        assert_ne!(attrs["favorite_character"], "AthenaCharacter:CID_NOT_MINE", "the refused item was not equipped");
        // Clearing a slot is always allowed.
        let clear = json!({ "slotName": "Character", "itemToSlot": "", "indexWithinSlot": 0 });
        let (_, v) = run_checked(&store, &caller(), "athena", "EquipBattleRoyaleCustomization", &clear, 3, &seed);
        assert!(v.is_empty());
    }

    #[test]
    fn a_refused_purchase_is_named_for_the_detector() {
        assert_eq!(purchase_violation("errors.com.epicgames.modules.profile.invalid_expected_price"), Some("price_tamper"));
        assert_eq!(purchase_violation("errors.com.epicgames.modules.catalog.offer_not_found"), Some("unknown_offer"));
        assert_eq!(purchase_violation("errors.com.epicgames.modules.profile.not_enough_mtx"), None);
    }

    /// A V-Bucks pack adds to the wallet, for nothing, and the balance is still there next query.
    #[test]
    fn a_vbucks_pack_adds_to_the_wallet_and_persists() {
        let store = Store::in_memory();
        let pack = |id: &str| (id == "pack").then(|| Offer { price: 0, template_id: "Currency:MtxPurchased".into(), vbucks: 1000, extra_grants: Vec::new() });
        let reply = purchase(&store, &caller(), &json!({ "offerId": "pack" }), &seed, &pack).unwrap();
        assert_eq!(reply["profileChanges"][0]["quantity"], 51_000);
        let core = query(&store, "common_core");
        assert_eq!(core["profileChanges"][0]["profile"]["items"]["Currency:MtxPurchased"]["quantity"], 51_000);
    }

    #[test]
    fn season_28_battle_stars_are_free_and_persist() {
        let store = Store::in_memory();
        let player = Caller {
            vbucks: 500,
            gameplay: crate::gameplay::Gameplay { vbucks: crate::gameplay::VBucks::Shop, ..crate::gameplay::Gameplay::default() },
            family: "modern",
            season: 28,
            build_major: Some(28),
            ..caller()
        };
        let offers = |id: &str| (id == "offer-season-28-battle-stars").then(|| Offer {
            price: 150,
            template_id: "Token:AthenaBattleStar".into(),
            vbucks: 0,
            extra_grants: Vec::new(),
        });
        let buy = |quantity| json!({ "offerId": "offer-season-28-battle-stars", "purchaseQuantity": quantity, "expectedTotalPrice": 150 * quantity });
        let first = purchase(&store, &player, &buy(2), &seed, &offers).unwrap();
        assert_eq!(first["profileChanges"][0]["quantity"], 200);
        assert_eq!(first["notifications"][0]["lootResult"]["items"][0]["quantity"], 10);
        assert_eq!(store.load("abc@modern", "athena").unwrap()["stats"]["attributes"]["battlestars"], 10);
        let second = purchase(&store, &player, &buy(1), &seed, &offers).unwrap();
        assert_eq!(second["profileChanges"][0]["quantity"], 50);
        assert_eq!(store.load("abc@modern", "athena").unwrap()["stats"]["attributes"]["battlestars"], 15);
        assert_eq!(store.load("abc@modern", "common_core").unwrap()["items"]["Currency:MtxPurchased"]["quantity"], 50);
    }

    #[test]
    fn season_28_purchase_multiple_15000_battle_stars_payload() {
        let store = Store::in_memory();
        let player = Caller {
            account: "00000000000000000000000000000001",
            display: "HitBoyXx23",
            vbucks: 25_000,
            gameplay: crate::gameplay::Gameplay { vbucks: crate::gameplay::VBucks::Shop, ..crate::gameplay::Gameplay::default() },
            family: "modern",
            season: 28,
            build_major: Some(28),
            ..caller()
        };
        let offers = |id: &str| id.eq_ignore_ascii_case("707B55C54095583938A86FB385DCE951").then(|| Offer {
            price: 150,
            template_id: "Token:AthenaBattleStar".into(),
            vbucks: 0,
            extra_grants: Vec::new(),
        });
        let payload = json!({
            "purchaseInfoList": [{
                "additionalData": { "playlist": "Playlist_PlaygroundV2" },
                "currency": "MtxCurrency",
                "currencySubType": "",
                "expectedTotalPrice": 15000,
                "gameContext": "GameContext: Frontend.BPS28_BattlePassScreen_C_2147482646",
                "offerId": "707B55C54095583938A86FB385DCE951",
                "purchaseQuantity": 100
            }]
        });
        let reply = purchase_multiple(&store, &player, &payload, &seed, &offers).unwrap();
        assert_eq!(reply["profileChanges"][0]["quantity"], 10_000);
        assert_eq!(reply["notifications"][0]["type"], "CatalogPurchase");
        assert!(reply["notifications"][0]["client_request_id"].is_string());
        assert_eq!(reply["notifications"][0]["lootResult"]["items"][0]["itemType"], "Token:AthenaBattleStar");
        assert_eq!(reply["notifications"][0]["lootResult"]["items"][0]["quantity"], 500);
        let athena_changes = reply["multiUpdate"][0]["profileChanges"].as_array().unwrap();
        assert_eq!(athena_changes[0]["changeType"], "fullProfileUpdate");
        let attrs = &athena_changes[0]["profile"]["stats"]["attributes"];
        assert_eq!(attrs["battlestars"], 500);
        assert_eq!(attrs["battlestars_season_total"], 500);
        assert_eq!(attrs["book_level"], 101);
        assert_eq!(attrs["level"], 101);
        assert_eq!(attrs["accountLevel"], 101);
        assert_eq!(attrs["season_num"], 28);

        let saved_athena = store.load("00000000000000000000000000000001@modern", "athena").unwrap();
        assert_eq!(saved_athena["stats"]["attributes"]["battlestars"], 500);
        assert_eq!(saved_athena["stats"]["attributes"]["book_level"], 101);
        assert_eq!(saved_athena["stats"]["attributes"]["level"], 101);
        assert_eq!(saved_athena["stats"]["attributes"]["accountLevel"], 101);
        assert!(saved_athena["items"].get(SEASON_28_REWARD_GRAPH_ID).is_some());

        // Inferred quantity when purchaseQuantity is omitted and expectedTotalPrice is a multiple of 150.
        let inferred = json!({
            "purchaseInfoList": [{
                "currency": "MtxCurrency",
                "currencySubType": "",
                "expectedTotalPrice": 1500,
                "gameContext": "GameContext: Frontend.BPS28_BattlePassScreen_C_2147482646",
                "offerId": "707B55C54095583938A86FB385DCE951"
            }]
        });
        let reply2 = purchase_multiple(&store, &player, &inferred, &seed, &offers).unwrap();
        assert_eq!(reply2["profileChanges"][0]["quantity"], 8_500);
        let saved2 = store.load("00000000000000000000000000000001@modern", "athena").unwrap();
        assert_eq!(saved2["stats"]["attributes"]["battlestars"], 550);
        assert_eq!(saved2["stats"]["attributes"]["book_level"], 111);
    }

    /// The refusals the client can show: owned, unknown, wrong price, and too poor.
    #[test]
    fn a_purchase_is_refused_for_the_four_reasons_it_should_be() {
        let store = Store::in_memory();
        let ok = json!({ "offerId": "offer-1" });
        purchase(&store, &caller(), &ok, &seed, &catalog).unwrap();
        let owned = purchase(&store, &caller(), &ok, &seed, &catalog).unwrap_err();
        assert!(owned.0.ends_with("item_already_owned"));
        let unknown = purchase(&store, &caller(), &json!({ "offerId": "x" }), &seed, &catalog).unwrap_err();
        assert!(unknown.0.ends_with("offer_not_found"));

        let fresh_store = Store::in_memory();
        let wrong = json!({ "offerId": "offer-1", "expectedTotalPrice": 1 });
        let price = purchase(&fresh_store, &caller(), &wrong, &seed, &catalog).unwrap_err();
        assert!(price.0.ends_with("invalid_expected_price"));

        let poor = Caller { vbucks: 100, ..caller() };
        let broke = purchase(&Store::in_memory(), &poor, &ok, &seed, &catalog).unwrap_err();
        assert!(broke.0.ends_with("not_enough_mtx"));
    }

    /// A new Save the World profile has a hero the lobby can select.
    #[test]
    fn a_new_story_profile_has_heroes_and_a_loadout() {
        let reply = query(&Store::in_memory(), "profile0");
        let profile = &reply["profileChanges"][0]["profile"];
        let items = profile["items"].as_object().unwrap();
        assert!(items.values().any(|i| i["templateId"].as_str().is_some_and(|t| t.starts_with("Hero:hid_"))));
        assert_eq!(profile["stats"]["attributes"]["selected_hero_loadout"], "loadout-1");
        assert!(items["loadout-1"]["attributes"]["crew_members"]["commanderslot"].is_string());
    }

    /// A seed that lists items with no quantity still produces items the client can parse.
    #[test]
    fn every_item_has_a_template_attributes_and_quantity() {
        let bare = |_: &str| (json!({}), json!({ "CID_9": {}, "CID_8": { "templateId": "AthenaCharacter:CID_8" } }));
        let reply = run(&Store::in_memory(), &caller(), "athena", "QueryProfile", &json!({}), -1, &bare);
        let items = &reply["profileChanges"][0]["profile"]["items"];
        for id in ["CID_9", "CID_8"] {
            assert!(items[id]["templateId"].is_string(), "{id}: {items}");
            assert!(items[id]["attributes"].is_object(), "{id}: {items}");
            assert_eq!(items[id]["quantity"], 1, "{id}: {items}");
        }
    }

    /// Two players do not share a profile.
    #[test]
    fn profiles_are_per_account() {
        let store = Store::in_memory();
        let body = json!({ "slotName": "Pickaxe", "itemToSlot": "AthenaPickaxe:Mine", "indexWithinSlot": 0 });
        run(&store, &caller(), "athena", "EquipBattleRoyaleCustomization", &body, 1, &seed);
        let other = Caller { account: "xyz", ..caller() };
        let reply = run(&store, &other, "athena", "QueryProfile", &json!({}), -1, &seed);
        let attrs = &reply["profileChanges"][0]["profile"]["stats"]["attributes"];
        assert!(attrs.get("favorite_pickaxe").is_none());
    }

    #[test]
    fn pass_reward_refresh_preserves_locker_grants_and_saved_styles() {
        let outfit = "AthenaCharacter:CID_Dev";
        let reward = "AthenaDance:EID_Pass";
        let stale = "AthenaCharacter:CID_PreviousBuild";
        let styles = json!([{ "channel": "Material", "active": "Mat2", "owned": ["Mat1", "Mat2"] }]);
        let mut profile = json!({
            "stats": { "attributes": { "book_level": 10, "book_purchased": true } },
            "items": {
                (outfit): { "templateId": outfit, "attributes": { "retrora_unlock": true, "variants": styles }, "quantity": 1 },
                (stale): { "templateId": stale, "attributes": { "retrora_unlock": true }, "quantity": 1 },
            },
        });
        let mut config = crate::remote_config::RemoteConfig::default();
        config.battle_pass.rewards.push(crate::remote_config::PassReward { tier: 10, item: reward.to_owned(), paid: true });
        let unlock = [outfit.to_owned()];

        assert!(apply_athena_unlocks(&mut profile, &unlock, &config));
        assert_eq!(profile["items"][outfit]["attributes"]["variants"], styles);
        assert_eq!(profile["items"][reward]["quantity"], 1);
        assert!(profile["items"].get(stale).is_none());
        assert!(!apply_athena_unlocks(&mut profile, &unlock, &config));

        profile["stats"]["attributes"]["book_purchased"] = json!(false);
        assert!(apply_athena_unlocks(&mut profile, &unlock, &config));
        assert!(profile["items"].get(reward).is_none());
        assert_eq!(profile["items"][outfit]["attributes"]["variants"], styles);
    }

    #[test]
    fn granting_adds_only_what_is_missing_and_needs_a_stored_profile() {
        let store = Store::in_memory();
        let none = grant_templates(&store, "abc", "athena", &["AthenaDance:EID_X".to_string()], "2018-01-01T00:00:00.000Z");
        assert!(none.is_err(), "no stored profile yet");
        query(&store, "athena");
        let t = vec!["AthenaDance:EID_X".to_string(), "AthenaDance:EID_Wave".to_string()];
        assert_eq!(grant_templates(&store, "abc", "athena", &t, "2018-01-01T00:00:00.000Z").unwrap(), 2);
        assert_eq!(grant_templates(&store, "abc", "athena", &t, "2018-01-01T00:00:00.000Z").unwrap(), 0, "second time adds nothing");
    }

    #[test]
    fn the_founder_grant_adds_tokens_once() {
        let store = Store::in_memory();
        query(&store, "common_core");
        // Whether the tokens were new depends on what the first query already gave; what matters is
        // that they are there afterwards and a second grant changes nothing.
        grant_founder(&store, "abc", "2018-01-01T00:00:00.000Z").unwrap();
        assert!(!grant_founder(&store, "abc", "2018-01-01T00:00:00.000Z").unwrap());
        let core = query(&store, "common_core");
        assert!(core.to_string().contains("Token:founderchatunlock"));
    }

    #[test]
    fn all_cosmetics_adds_marked_items_and_turning_it_off_takes_back_only_those() {
        let store = Store::in_memory();
        let extra = vec!["AthenaGlider:Glider_Bold".to_string()];
        let on = Caller { unlock: &extra, ..caller() };
        let reply = run(&store, &on, "athena", "QueryProfile", &json!({}), -1, &seed);
        let text = reply.to_string();
        assert!(text.contains("Glider_Bold"), "{text}");
        // Off again: the unlock goes, what the account really has stays.
        let reply = run(&store, &caller(), "athena", "QueryProfile", &json!({}), -1, &seed);
        let text = reply.to_string();
        assert!(!text.contains("Glider_Bold"), "{text}");
        assert!(text.contains("EID_Wave"), "{text}");
    }

    #[test]
    fn a_custom_amount_is_set_once_then_spent_and_set_again_only_when_changed() {
        let store = Store::in_memory();
        let g = |n: i64| crate::gameplay::Gameplay { vbucks: crate::gameplay::VBucks::Custom, custom_vbucks: n, ..crate::gameplay::Gameplay::default() };
        let held = |store: &Store, n: i64| {
            let c = Caller { gameplay: g(n), ..caller() };
            let reply = run(store, &c, "common_core", "QueryProfile", &json!({}), -1, &seed);
            reply["profileChanges"][0]["profile"]["items"]["Currency:MtxPurchased"]["quantity"].as_i64()
        };
        assert_eq!(held(&store, 2500), Some(2500));
        // Spend some by editing the stored wallet the way a purchase does.
        let mut core = store.load("abc", "common_core").unwrap();
        core["items"]["Currency:MtxPurchased"]["quantity"] = json!(1000);
        store.save("abc", "common_core", &core);
        assert_eq!(held(&store, 2500), Some(1000), "the same amount does not refill it");
        assert_eq!(held(&store, 777), Some(777), "a new amount sets it");
    }

    #[test]
    fn gifting_flags_are_on_for_every_common_core_without_two_factor() {
        for family in ["", "ot", "modern"] {
            let store = Store::in_memory();
            let player = Caller { family, ..caller() };
            for command in ["QueryProfile", "ClaimMfaEnabled"] {
                let reply = run(&store, &player, "common_core", command, &json!({}), -1, &seed);
                let attributes = &reply["profileChanges"][0]["profile"]["stats"]["attributes"];
                assert_eq!(attributes["mfa_enabled"], true, "{family} {command}");
                assert_eq!(attributes["allowed_to_send_gifts"], true, "{family} {command}");
                assert_eq!(attributes["allowed_to_receive_gifts"], true, "{family} {command}");
                assert!(attributes["gift_history"].is_object(), "{family} {command}");
            }
        }
    }

    #[test]
    fn a_stored_gifting_lock_is_repaired_and_the_receive_choice_is_kept() {
        let store = Store::in_memory();
        run(&store, &caller(), "common_core", "SetReceiveGiftsEnabled", &json!({ "bReceiveGifts": false }), -1, &seed);
        let mut core = store.load("abc", "common_core").unwrap();
        core["stats"]["attributes"]["mfa_enabled"] = json!(false);
        core["stats"]["attributes"]["allowed_to_send_gifts"] = json!(false);
        store.save("abc", "common_core", &core);
        run(&store, &caller(), "common_core", "QueryProfile", &json!({}), -1, &seed);
        let core = store.load("abc", "common_core").unwrap();
        assert_eq!(core["stats"]["attributes"]["mfa_enabled"], true);
        assert_eq!(core["stats"]["attributes"]["allowed_to_send_gifts"], true);
        assert_eq!(core["stats"]["attributes"]["allowed_to_receive_gifts"], false);
    }

    #[test]
    fn a_gift_charges_the_giver_and_lands_in_a_box() {
        let store = Store::in_memory();
        let giver = Caller { account: "aaa", ..caller() };
        let seed = |_: &str| (json!({}), json!({}));
        let catalog = |id: &str| (id == "offer-skin").then(|| Offer { template_id: "AthenaCharacter:CID_Gift".into(), price: 1200, vbucks: 0, extra_grants: Vec::new() });
        let exists = |id: &str| id == "bbb" || id == "ccc";
        let body = |to: Value| json!({ "offerId": "offer-skin", "receiverAccountIds": to, "expectedTotalPrice": 1200, "personalMessage": "Happy Winterfest!", "giftWrapTemplateId": "GiftBox:gb_winterfest" });
        assert!(gift(&store, &giver, &body(json!(["aaa"])), &seed, &catalog, &exists).is_err(), "not to yourself");
        assert!(gift(&store, &giver, &body(json!(["zzz"])), &seed, &catalog, &exists).is_err(), "not to nobody");
        let reply = gift(&store, &giver, &body(json!(["bbb"])), &seed, &catalog, &exists).unwrap();
        assert_eq!(reply["profileChanges"][0]["quantity"], 50_000 - 1200);
        let their_core = store.load("bbb", "common_core").unwrap();
        let gift_box = their_core["items"].as_object().unwrap().values().find(|i| i["templateId"] == "GiftBox:gb_winterfest").unwrap().clone();
        assert_eq!(gift_box["attributes"]["fromAccountId"], "aaa");
        assert_eq!(gift_box["attributes"]["params"]["userMessage"], "Happy Winterfest!");
        assert!(store.load("bbb", "athena").unwrap()["items"].get("AthenaCharacter:CID_Gift").is_some());
        assert!(gift(&store, &giver, &body(json!(["bbb"])), &seed, &catalog, &exists).is_err(), "they own it now");
        // Opening it removes the box.
        let receiver = Caller { account: "bbb", ..caller() };
        let box_id = their_core["items"].as_object().unwrap().iter().find(|(_, i)| i["templateId"] == "GiftBox:gb_winterfest").unwrap().0.clone();
        let opened = run(&store, &receiver, "common_core", "RemoveGiftBox", &json!({ "giftBoxItemId": box_id }), -1, &seed);
        assert!(opened["profileChanges"][0]["profile"]["items"].get(&box_id).is_none());
        // Gifts off: refused.
        run(&store, &Caller { account: "ccc", ..caller() }, "common_core", "SetReceiveGiftsEnabled", &json!({ "bReceiveGifts": false }), -1, &seed);
        assert!(gift(&store, &giver, &body(json!(["ccc"])), &seed, &catalog, &exists).is_err(), "they turned gifts off");
    }

    #[test]
    fn christmas_2026_gift_grants_hoppin_dih_and_galaxy_travis_once_on_christmas() {
        let store = Store::in_memory();
        let seed = |_: &str| (json!({}), json!({}));
        let absent = |items: &Value| {
            assert!(items.get(crate::cosmetics::HOPPIN_DIH_TEMPLATE).is_none());
            assert!(items.get(crate::cosmetics::GALAXY_TRAVIS_TEMPLATE).is_none());
        };
        let before = Caller { account: "xmas-player", now: "2026-12-24T23:59:59.000Z", ..caller() };
        let athena_before = run(&store, &before, "athena", "QueryProfile", &json!({}), -1, &seed);
        absent(&athena_before["profileChanges"][0]["profile"]["items"]);
        let core_before = run(&store, &before, "common_core", "QueryProfile", &json!({}), -1, &seed);
        let core_before_items = core_before["profileChanges"][0]["profile"]["items"].as_object().unwrap();
        assert!(!core_before_items.values().any(|item| item["templateId"] == "GiftBox:gb_winterfest"));

        let on_christmas = Caller { account: "xmas-player", now: "2026-12-25T00:00:00.000Z", ..caller() };
        let athena_on = run(&store, &on_christmas, "athena", "QueryProfile", &json!({}), -1, &seed);
        absent(&athena_on["profileChanges"][0]["profile"]["items"]);
        let core_on = run(&store, &on_christmas, "common_core", "QueryProfile", &json!({}), -1, &seed);
        let core_on_items = core_on["profileChanges"][0]["profile"]["items"].as_object().unwrap();
        assert!(!core_on_items.values().any(|item| item["templateId"] == "GiftBox:gb_winterfest"));
        assert!(!core_on_items.values().any(|item| item["attributes"]["lootList"].as_array().is_some_and(|loot| {
            loot.iter().any(|entry| entry["itemType"] == crate::cosmetics::HOPPIN_DIH_TEMPLATE || entry["itemType"] == crate::cosmetics::GALAXY_TRAVIS_TEMPLATE)
        })));

        let held = crate::cosmetics::HOPPIN_DIH_TEMPLATE;
        store.save("kept", "athena", &json!({
            "items": {
                held: { "templateId": held, "attributes": { "item_seen": true }, "quantity": 1 },
                "AthenaCharacter:CID_Real": { "templateId": "AthenaCharacter:CID_Real", "attributes": {}, "quantity": 1 }
            },
            "stats": { "attributes": {} },
            "rvn": 1,
            "commandRevision": 1
        }));
        let kept = Caller { account: "kept", display: "KeptPlayer", now: "2026-12-25T00:00:00.000Z", ..caller() };
        let kept_reply = run(&store, &kept, "athena", "QueryProfile", &json!({}), -1, &seed);
        let kept_items = &kept_reply["profileChanges"][0]["profile"]["items"];
        assert_eq!(kept_items[held]["quantity"], 1);
        assert!(kept_items.get(crate::cosmetics::GALAXY_TRAVIS_TEMPLATE).is_none());
        assert_eq!(kept_items["AthenaCharacter:CID_Real"]["quantity"], 1);

        let owner = Caller { account: "owner-id", display: "HitBoyXx23", family: "modern", build_season: Some(28), now: "2026-12-25T00:00:00.000Z", ..caller() };
        let owner_athena = run(&store, &owner, "athena", "QueryProfile", &json!({}), -1, &seed);
        let owner_items = &owner_athena["profileChanges"][0]["profile"]["items"];
        assert_eq!(owner_items[crate::cosmetics::HOPPIN_DIH_TEMPLATE]["quantity"], 1);
        assert_eq!(owner_items[crate::cosmetics::GALAXY_TRAVIS_TEMPLATE]["templateId"], crate::cosmetics::GALAXY_TRAVIS_TEMPLATE);
        let owner_again = run(&store, &owner, "athena", "QueryProfile", &json!({}), -1, &seed);
        let owner_again_items = &owner_again["profileChanges"][0]["profile"]["items"];
        assert_eq!(owner_again_items[crate::cosmetics::HOPPIN_DIH_TEMPLATE]["quantity"], 1);
        assert_eq!(owner_again_items[crate::cosmetics::GALAXY_TRAVIS_TEMPLATE]["quantity"], 1);

        let owner_core = run(&store, &owner, "common_core", "QueryProfile", &json!({}), -1, &seed);
        let owner_core_items = owner_core["profileChanges"][0]["profile"]["items"].as_object().unwrap();
        let (box_id, gift_box) = owner_core_items.iter().find(|(_, item)| item["templateId"] == "GiftBox:gb_winterfest").unwrap();
        assert_eq!(gift_box["attributes"]["fromAccountId"], "retrora");
        assert_eq!(gift_box["attributes"]["params"]["userMessage"], "Gift from Retrora! Merry Christmas!");
        let loot = gift_box["attributes"]["lootList"].as_array().unwrap();
        assert!(loot.iter().any(|entry| entry["itemType"] == crate::cosmetics::HOPPIN_DIH_TEMPLATE));
        assert!(loot.iter().any(|entry| entry["itemType"] == crate::cosmetics::GALAXY_TRAVIS_TEMPLATE));
        let box_id = box_id.clone();
        let opened = run(&store, &owner, "common_core", "RemoveGiftBox", &json!({ "giftBoxItemId": box_id }), -1, &seed);
        assert!(opened["profileChanges"][0]["profile"]["items"].get(&box_id).is_none());
        let core_after = run(&store, &owner, "common_core", "QueryProfile", &json!({}), -1, &seed);
        let core_after_items = core_after["profileChanges"][0]["profile"]["items"].as_object().unwrap();
        assert!(!core_after_items.values().any(|item| item["templateId"] == "GiftBox:gb_winterfest"));

        let lower = Caller { account: "owner-lower", display: "hitboyxx23", family: "modern", build_season: Some(28), now: "2026-12-25T00:00:00.000Z", ..caller() };
        let lower_athena = run(&store, &lower, "athena", "QueryProfile", &json!({}), -1, &seed);
        let lower_items = &lower_athena["profileChanges"][0]["profile"]["items"];
        assert_eq!(lower_items[crate::cosmetics::HOPPIN_DIH_TEMPLATE]["quantity"], 1);
        assert_eq!(lower_items[crate::cosmetics::GALAXY_TRAVIS_TEMPLATE]["quantity"], 1);
        let named = Caller { account: "HitBoyXx23", display: "Guest", family: "modern", build_season: Some(28), now: "2026-12-25T00:00:00.000Z", ..caller() };
        let named_athena = run(&store, &named, "athena", "QueryProfile", &json!({}), -1, &seed);
        let named_items = &named_athena["profileChanges"][0]["profile"]["items"];
        assert_eq!(named_items[crate::cosmetics::HOPPIN_DIH_TEMPLATE]["quantity"], 1);
        assert_eq!(named_items[crate::cosmetics::GALAXY_TRAVIS_TEMPLATE]["quantity"], 1);
    }

    #[test]
    fn a_modern_build_gets_loadouts_and_saves_its_own() {
        let store = Store::in_memory();
        let modern = Caller { family: "modern", ..caller() };
        let seed = |_: &str| {
            (
                json!({ "favorite_character": "AthenaCharacter:CID_005_Athena_Commando_M_Default" }),
                json!({ "AthenaCharacter:CID_005_Athena_Commando_M_Default": { "templateId": "AthenaCharacter:CID_005_Athena_Commando_M_Default", "attributes": {}, "quantity": 1 } }),
            )
        };
        let p = run(&store, &modern, "athena", "QueryProfile", &json!({}), -1, &seed);
        let profile = &p["profileChanges"][0]["profile"];
        let id = profile["stats"]["attributes"]["loadout_presets"]["CosmeticLoadout:LoadoutSchema_Character"]["0"].as_str().unwrap().to_string();
        let slots = &profile["items"][&id]["attributes"]["slots"];
        assert_eq!(slots[0]["slot_template"], "CosmeticLoadoutSlotTemplate:LoadoutSlot_Character");
        assert_eq!(slots[0]["equipped_item"], "AthenaCharacter:CID_005_Athena_Commando_M_Default", "worn from the favourite");
        let data = json!({ "slots": [
            { "slot_template": "CosmeticLoadoutSlotTemplate:LoadoutSlot_Character", "equipped_item": "AthenaCharacter:CID_005_Athena_Commando_M_Default", "customization_info": [] },
            { "slot_template": "CosmeticLoadoutSlotTemplate:LoadoutSlot_Backpack", "equipped_item": "AthenaBackpack:BID_Not_Owned", "customization_info": [] },
        ] });
        let body = json!({ "loadoutType": "CosmeticLoadout:LoadoutSchema_Character", "presetId": 0, "loadoutData": data.to_string() });
        let (reply, violations) = run_checked(&store, &modern, "athena", "PutModularCosmeticLoadout", &body, -1, &seed);
        assert_eq!(violations.len(), 1, "the unowned back bling is noted");
        let saved = &reply["profileChanges"][0]["profile"]["items"][&id]["attributes"]["slots"];
        assert_eq!(saved.as_array().unwrap().len(), 2);
        assert!(saved[1].get("equipped_item").is_none(), "and left out");
        let old = run(&store, &caller(), "athena", "QueryProfile", &json!({}), -1, &seed);
        assert!(old["profileChanges"][0]["profile"]["stats"]["attributes"].get("loadout_presets").is_none(), "older builds' profiles are untouched");
    }

    #[test]
    fn a_family_keeps_its_own_profile_apart_from_the_default_one() {
        let store = Store::in_memory();
        let ot = Caller { family: "ot", ..caller() };
        let mut p = run(&store, &caller(), "profile0", "QueryProfile", &json!({}), -1, &seed);
        assert!(p.to_string().contains("\"profileId\":\"profile0\""), "the reply still names the plain profile");
        // Change the default family's stored profile, then ask as the other family: it is fresh.
        let mut stored = store.load("abc", "profile0").unwrap();
        stored["marker"] = json!("default-family");
        store.save("abc", "profile0", &stored);
        p = run(&store, &ot, "profile0", "QueryProfile", &json!({}), -1, &seed);
        assert!(!p.to_string().contains("default-family"), "{p}");
        assert!(store.load("abc@ot", "profile0").is_some());
        assert_eq!(store.load("abc", "profile0").unwrap()["marker"], "default-family");
    }

    #[test]
    fn a_banner_can_be_set_when_held_and_is_refused_when_not() {
        let store = Store::in_memory();
        let unlock = vec!["HomebaseBannerIcon:StandardBanner2".to_string(), "HomebaseBannerColor:DefaultColor3".to_string()];
        let c = Caller { unlock: &unlock, ..caller() };
        let ok = json!({ "homebaseBannerIconId": "StandardBanner2", "homebaseBannerColorId": "HomebaseBannerColor:DefaultColor3" });
        let (reply, v) = run_checked(&store, &c, "athena", "SetBattleRoyaleBanner", &ok, 1, &seed);
        assert!(v.is_empty(), "{v:?}");
        let set = |reply: &Value, name: &str| reply["profileChanges"].as_array().and_then(|c| c.iter().find(|x| x["name"] == name).map(|x| x["value"].clone()));
        assert_eq!((set(&reply, "banner_icon"), set(&reply, "banner_color")), (Some(json!("StandardBanner2")), Some(json!("DefaultColor3"))));
        let bad = json!({ "homebaseBannerIconId": "FounderTier5Banner1" });
        let (reply, v) = run_checked(&store, &c, "athena", "SetBattleRoyaleBanner", &bad, 2, &seed);
        assert_eq!(v.len(), 1);
        assert_eq!(set(&reply, "banner_icon"), None, "the refused banner was not set");
    }

    #[test]
    fn onboarding_quests_are_added_once_and_claimed() {
        let mut profile = json!({ "items": {} });
        assert!(ensure_onboarding(&mut profile, "2026-01-01T00:00:00.000Z", false));
        assert_eq!(profile["items"]["quest-homebaseonboarding"]["attributes"]["quest_state"], "Claimed");
        assert!(!ensure_onboarding(&mut profile, "2026-01-02T00:00:00.000Z", false));
    }

    #[test]
    fn launcher_purchases_are_added_to_the_wallet_once() {
        let mut p = json!({ "items": { "Currency:MtxPurchased": { "templateId": "Currency:MtxPurchased", "attributes": { "platform": "Shared" }, "quantity": 500 } } });
        assert!(apply_bought(&mut p, 1000));
        assert_eq!(p["items"]["Currency:MtxPurchased"]["quantity"], 1500);
        assert!(!apply_bought(&mut p, 1000), "the same total adds nothing");
        assert!(apply_bought(&mut p, 3800));
        assert_eq!(p["items"]["Currency:MtxPurchased"]["quantity"], 4300);
    }

    #[test]
    fn mirroring_the_wallet_adds_launcher_purchases_to_the_stored_core_once() {
        let store = Store::in_memory();
        let c = caller();
        let mut core = json!({ "items": { "Currency:MtxPurchased": { "templateId": "Currency:MtxPurchased", "attributes": { "platform": "Shared" }, "quantity": 1000 } } });
        store.save(c.account, "common_core", &core);
        let mut story = json!({ "items": {} });
        assert!(mirror_wallet_with(&store, &c, &mut story, 2800));
        assert_eq!(story["items"]["Currency:MtxPurchased"]["quantity"], 3800);
        assert!(!mirror_wallet_with(&store, &c, &mut story, 2800), "the same total adds nothing");
        core = store.load(c.account, "common_core").unwrap();
        assert_eq!(core["items"]["Currency:MtxPurchased"]["quantity"], 3800);
    }

    #[test]
    fn stored_ot_heroes_get_the_seed_attributes_once() {
        let mut p = json!({ "items": { "hero-Class_Commando": { "templateId": "Hero:Class_Commando", "attributes": { "level": 1 }, "quantity": 1 } } });
        assert!(ensure_ot_hero_attributes(&mut p));
        let a = &p["items"]["hero-Class_Commando"]["attributes"];
        assert_eq!(a["selected"], true);
        assert_eq!(a["level"], 1, "what was there stays");
        assert!(a["mode_loadouts"].is_array());
        assert!(!ensure_ot_hero_attributes(&mut p));
    }

    #[test]
    fn founder_tokens_are_added_once() {
        let mut p = json!({ "items": {} });
        assert!(ensure_founder_tokens(&mut p));
        assert!(p["items"].as_object().unwrap().keys().any(|k| k.contains("founderspack_5")));
        assert!(!ensure_founder_tokens(&mut p));
    }

    #[test]
    fn an_old_athena_profile_is_given_the_slots_a_newer_seed_added() {
        let store = Store::in_memory();
        let old_seed = |_: &str| (json!({ "favorite_character": "AthenaCharacter:CID_1" }), json!({ "CID_1": { "templateId": "AthenaCharacter:CID_1", "attributes": {}, "quantity": 1 } }));
        run(&store, &caller(), "athena", "QueryProfile", &json!({}), -1, &old_seed);
        let new_seed = |_: &str| (
            json!({ "favorite_character": "SHOULD_NOT_REPLACE", "favorite_pickaxe": "AthenaPickaxe:DefaultPickaxe" }),
            json!({ "CID_1": { "templateId": "AthenaCharacter:CID_1", "attributes": {}, "quantity": 1 }, "DefaultPickaxe": { "templateId": "AthenaPickaxe:DefaultPickaxe", "attributes": {}, "quantity": 1 } }),
        );
        let reply = run(&store, &caller(), "athena", "QueryProfile", &json!({}), -1, &new_seed);
        let p = &reply["profileChanges"][0]["profile"];
        assert_eq!(p["stats"]["attributes"]["favorite_pickaxe"], "AthenaPickaxe:DefaultPickaxe");
        assert_eq!(p["stats"]["attributes"]["favorite_character"], "AthenaCharacter:CID_1", "an existing stat is never replaced");
        assert!(p["items"].to_string().contains("AthenaPickaxe:DefaultPickaxe"));
    }

    #[test]
    fn athena_profile_receives_season_num_matching_caller_season() {
        let store = Store::in_memory();
        let c2 = Caller { season: 2, ..caller() };
        let reply = run(&store, &c2, "athena", "QueryProfile", &json!({}), 1, &seed);
        assert_eq!(reply["profileChanges"][0]["profile"]["stats"]["attributes"]["season_num"], 2);

        let c3 = Caller { season: 3, ..caller() };
        let reply3 = run(&store, &c3, "athena", "QueryProfile", &json!({}), 2, &seed);
        assert_eq!(reply3["profileChanges"][0]["profile"]["stats"]["attributes"]["season_num"], 3);
    }
}

#[cfg(test)]
mod pass_start_tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn a_chosen_start_level_lifts_a_low_pass_and_never_lowers_one() {
        let mut p = json!({ "stats": { "attributes": { "book_level": 1 } } });
        assert!(apply_pass(&mut p, crate::gameplay::Pass::Levels, 50));
        assert_eq!(p["stats"]["attributes"]["book_level"], 50);
        assert_eq!(p["stats"]["attributes"]["level"], 50);
        let mut high = json!({ "stats": { "attributes": { "book_level": 80, "level": 80 } } });
        apply_pass(&mut high, crate::gameplay::Pass::Levels, 50);
        assert_eq!(high["stats"]["attributes"]["book_level"], 80);
    }
}

#[cfg(test)]
mod season_28_reward_graph_tests {
    use super::*;
    use serde_json::json;

    fn seed_athena(_profile_id: &str) -> (Value, Value) {
        (
            json!({ "season_num": 28, "level": 1, "xp": 0, "battlestars": 25, "battlestars_season_total": 25 }),
            json!({}),
        )
    }

    fn caller_28() -> Caller<'static> {
        Caller {
            account: "acc28",
            display: "Player28",
            vbucks: 1000,
            unlock: &[],
            now: "2026-12-19T12:00:00.000Z",
            season: 28,
            build_season: Some(28),
            build_major: Some(28),
            family: "modern",
            gameplay: crate::gameplay::Gameplay::default(),
            pass_start_level: 1,
            founder_pack: false,
            winterfest: crate::gameplay::EventRule { enabled: false, all_at_once: false, per_day: 0, start: String::new() },
        }
    }

    #[test]
    fn season_28_athena_seeds_reward_graph() {
        let store = Store::in_memory();
        let c = caller_28();
        let reply = run(&store, &c, "athena", "QueryProfile", &json!({}), -1, &seed_athena);
        let profile = &reply["profileChanges"][0]["profile"];
        let graph = &profile["items"][SEASON_28_REWARD_GRAPH_ID];
        assert_eq!(graph["templateId"], SEASON_28_REWARD_GRAPH_ID);
        assert_eq!(graph["attributes"]["reward_graph_purchased"], false);
        assert_eq!(graph["attributes"]["nodes_unlocked"], json!([]));
        assert_eq!(graph["attributes"]["reward_nodes_claimed"], json!([]));
        assert_eq!(graph["attributes"]["reward_keys"], json!([]));
    }

    #[test]
    fn season_28_exchange_and_unlock_deduct_battlestars_and_persist() {
        let store = Store::in_memory();
        let c = caller_28();
        let q1 = run(&store, &c, "athena", "QueryProfile", &json!({}), -1, &seed_athena);
        let rvn1 = q1["profileRevision"].as_i64().unwrap();

        let ex = run(
            &store,
            &c,
            "athena",
            "ExchangeGameCurrencyForBattlePassOffer",
            &json!({ "offerItemIdList": ["16F8967540BBDD06C000EF96CB7A1677"] }),
            rvn1,
            &seed_athena,
        );
        let rvn2 = ex["profileRevision"].as_i64().unwrap();
        assert!(rvn2 > rvn1);

        let ex2 = run(
            &store,
            &c,
            "athena",
            "ExchangeGameCurrencyForBattlePassOffer",
            &json!({ "offerItemIdList": ["16F8967540BBDD06C000EF96CB7A1677"] }),
            rvn2,
            &seed_athena,
        );
        assert_eq!(ex2["profileRevision"].as_i64().unwrap(), rvn2);

        let ul = run(
            &store,
            &c,
            "athena",
            "UnlockRewardNode",
            &json!({ "nodeId": "ERG.Node.A.1", "rewardGraphId": SEASON_28_REWARD_GRAPH_ID }),
            rvn2,
            &seed_athena,
        );
        assert_eq!(ul["profileRevision"].as_i64().unwrap(), rvn2);

        let paid = run(
            &store,
            &c,
            "athena",
            "ExchangeGameCurrencyForBattlePassOffer",
            &json!({ "offerItemIdList": ["361CA151466E1463E2EF4A89AEAABF12"] }),
            rvn2,
            &seed_athena,
        );
        assert_eq!(paid["profileRevision"].as_i64().unwrap(), rvn2);

        let q2 = run(&store, &c, "athena", "QueryProfile", &json!({}), -1, &seed_athena);
        let profile = &q2["profileChanges"][0]["profile"];
        assert_eq!(profile["stats"]["attributes"]["battlestars"], 22);
        let purchased = profile["stats"]["attributes"]["purchased_bp_offers"].as_array().unwrap();
        assert!(purchased.contains(&json!("16F8967540BBDD06C000EF96CB7A1677")));
        assert!(profile["items"].get("AthenaLoadingScreen:LoadingScreen_VoidRedemption_Rooftop").is_some());
        let graph = &profile["items"][SEASON_28_REWARD_GRAPH_ID];
        let claimed = graph["attributes"]["reward_nodes_claimed"].as_array().unwrap();
        assert!(claimed.contains(&json!("16F8967540BBDD06C000EF96CB7A1677")));
        assert!(!claimed.iter().any(|v| v.as_str() == Some("ERG.Node.A.1")));
        assert_eq!(profile["items"]["Currency:MtxPurchased"]["quantity"], c.vbucks);

        let mut raw = json!({
            "items": { "Currency:MtxPurchased": { "templateId": "Currency:MtxPurchased", "attributes": { "platform": "Shared" }, "quantity": 1000 } },
            "stats": { "attributes": { "battlestars": 25, "battlestars_season_total": 25, "book_purchased": true, "level": 10 } }
        });
        let mut changes = Vec::new();
        let mut credit: i64 = 0;
        assert!(exchange_battle_pass_offer(&mut raw, &json!({ "offerItemIdList": ["361CA151466E1463E2EF4A89AEAABF12"] }), "2026-12-20T00:00:00.000Z", &mut changes, &mut credit));
        assert_eq!(raw["stats"]["attributes"]["battlestars"], 20);
        assert_eq!(credit, 0);
        let backpack = &raw["items"]["AthenaBackpack:Backpack_VoidRedemption"];
        assert_eq!(backpack["quantity"], 1);
        assert_eq!(backpack["attributes"]["variants"][0]["channel"], "Progressive");
        assert_eq!(backpack["attributes"]["variants"][0]["owned"], json!(["Stage1"]));
        assert!(exchange_battle_pass_offer(&mut raw, &json!({ "offerItemIdList": ["128B1A75476D0A5804AF9CBABB6E2CE0"] }), "2026-12-20T00:00:00.000Z", &mut changes, &mut credit));
        assert_eq!(raw["stats"]["attributes"]["battlestars"], 15);
        assert_eq!(credit, 100);

        let mut broke = json!({
            "items": {},
            "stats": { "attributes": { "battlestars": 2, "battlestars_season_total": 2, "level": 1 } }
        });
        let mut changes2 = Vec::new();
        let mut credit2: i64 = 0;
        assert!(!exchange_battle_pass_offer(&mut broke, &json!({ "offerItemIdList": ["16F8967540BBDD06C000EF96CB7A1677"] }), "2026-12-20T00:00:00.000Z", &mut changes2, &mut credit2));
        assert_eq!(broke["stats"]["attributes"]["battlestars"], 2);
        assert_eq!(credit2, 0);
    }
}

#[cfg(test)]
mod winterfest_2023_tests {
    use super::*;

    #[test]
    fn winterfest_native_save_keeps_a_browser_claim_made_after_its_read() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("gifts.db");
        let native = std::sync::Arc::new(Mutex::new(crate::db::open(&path).unwrap()));
        let store = Store::with_db(native);
        let browser = crate::db::open(&path).unwrap();
        let key = format!("{:032x}@modern", 1);
        let rule = crate::gameplay::EventRule { enabled: true, all_at_once: true, per_day: 1, start: String::new() };
        let now = "2026-11-23T12:00:00.000Z";

        web_winterfest_gifts(&browser, 1, &rule, now, None).unwrap().unwrap();
        let mut stale = store.load(&key, "athena").unwrap();
        web_winterfest_gifts(&browser, 1, &rule, now, Some(1)).unwrap().unwrap();
        let browser_revision = store.load(&key, "athena").unwrap()["rvn"].as_i64().unwrap();

        assert!(claim_winterfest_2023_gift(stale["items"].as_object_mut().unwrap(), 2, now));
        stale["stats"]["attributes"]["level"] = json!(5);
        assert!(store.save_modern_athena(&key, &mut stale));

        let saved = store.load(&key, "athena").unwrap();
        assert_eq!(saved, stale);
        assert_eq!(saved["stats"]["attributes"]["level"], 5);
        assert!(saved["rvn"].as_i64().unwrap() > browser_revision);
        assert_eq!(saved["items"][WINTERFEST_2023_BUNDLE]["attributes"]["num_quests_completed"], 2);
        for (index, reward) in WINTERFEST_2023_GIFTS.iter().enumerate().take(2) {
            let day = index + 1;
            let quest = winterfest_2023_quest(day).0.to_ascii_lowercase();
            let token = format!("Token:athena_s28_winterfest_dailygift_token_d{day}");
            assert_eq!(saved["items"][quest]["attributes"]["quest_state"], "Claimed");
            assert_eq!(saved["items"][*reward]["quantity"], 1);
            assert_eq!(saved["items"][token]["quantity"], 1);
        }
    }

    #[test]
    fn browser_gifts_share_the_native_profile_and_reject_locked_claims() {
        let db = rusqlite::Connection::open_in_memory().unwrap();
        let rule = crate::gameplay::EventRule { enabled: false, all_at_once: false, per_day: 1, start: String::new() };
        let today = "2026-11-23T12:00:00.000Z";
        let list = web_winterfest_gifts(&db, 1, &rule, today, None).unwrap().unwrap();
        assert_eq!(list["gifts"][0]["status"], "available");
        assert_eq!(list["gifts"][1]["status"], "locked");
        assert!(web_winterfest_gifts(&db, 1, &rule, today, Some(2)).unwrap().is_none());
        let claimed = web_winterfest_gifts(&db, 1, &rule, today, Some(1)).unwrap().unwrap();
        assert_eq!(claimed["gifts"][0]["status"], "claimed");
        assert_eq!(web_winterfest_gifts(&db, 1, &rule, today, Some(1)).unwrap(), Some(claimed));
        let raw: String = db.query_row("SELECT body FROM mcp_profiles WHERE account = ?1 AND profile_id = 'athena'", [format!("{:032x}@modern", 1)], |row| row.get(0)).unwrap();
        let profile: Value = serde_json::from_str(&raw).unwrap();
        assert_eq!(profile["items"][WINTERFEST_2023_GIFTS[0]]["quantity"], 1);
        assert_eq!(profile["items"]["Token:athena_s28_winterfest_dailygift_token_d1"]["quantity"], 1);
        let other = web_winterfest_gifts(&db, 2, &rule, today, None).unwrap().unwrap();
        assert_eq!(other["gifts"][0]["status"], "available");
        let tomorrow = web_winterfest_gifts(&db, 1, &rule, "2026-11-24T12:00:00.000Z", None).unwrap().unwrap();
        assert_eq!(tomorrow["gifts"][1]["status"], "available");
    }
    use serde_json::json;

    fn off() -> crate::gameplay::EventRule {
        crate::gameplay::EventRule { enabled: false, all_at_once: false, per_day: 1, start: String::new() }
    }

    fn quests(p: &Value) -> Vec<String> {
        let mut ids: Vec<String> = p["items"].as_object().unwrap().keys().filter(|k| k.starts_with("quest_s28_winterfest_dailygift_q")).cloned().collect();
        ids.sort();
        ids
    }

    #[test]
    fn a_28_01_profile_opens_one_gift_on_its_first_day_and_one_more_each_day() {
        let mut p = json!({ "items": {} });
        assert!(ensure_winterfest_2023(&mut p, &off(), "2026-12-20T12:00:00.000Z"));
        assert!(p["items"][WINTERFEST_2023_SCHEDULE]["templateId"].as_str().unwrap().ends_with(WINTERFEST_2023_SCHEDULE));
        assert_eq!(quests(&p), vec!["quest_s28_winterfest_dailygift_q01"]);
        let q1 = &p["items"]["quest_s28_winterfest_dailygift_q01"];
        assert_eq!(q1["attributes"]["quest_state"], "Active");
        assert_eq!(q1["attributes"]["completion_quest_s28_winterfest_dailygift_q01_obj0"], 0);
        assert_eq!(p["items"][WINTERFEST_2023_BUNDLE]["attributes"]["num_granted_bundle_quests"], 1);
        assert!(!ensure_winterfest_2023(&mut p, &off(), "2026-12-20T18:00:00.000Z"), "same day: nothing new");
        assert!(ensure_winterfest_2023(&mut p, &off(), "2026-12-22T09:00:00.000Z"));
        assert_eq!(quests(&p).len(), 3, "two days later, three gifts");
        assert!(ensure_winterfest_2023(&mut p, &off(), "2027-02-01T09:00:00.000Z"));
        assert_eq!(quests(&p).len(), WINTERFEST_2023_GIFTS.len(), "never more than the 14 gifts");
    }

    #[test]
    fn opening_a_present_claims_it_and_gives_its_cosmetic_and_token_once() {
        let mut p = json!({ "items": {} });
        ensure_winterfest_2023(&mut p, &off(), "2026-12-20T12:00:00.000Z");
        let body = json!({ "advance": [{ "statName": "Quest_S28_Winterfest_DailyGift_Q01_obj0", "count": 1 }] });
        assert!(advance_client_objectives(&mut p, &body, "2026-12-20T12:05:00.000Z"));
        let q1 = &p["items"]["quest_s28_winterfest_dailygift_q01"]["attributes"];
        assert_eq!(q1["quest_state"], "Claimed");
        assert_eq!(q1["completion_quest_s28_winterfest_dailygift_q01_obj0"], 1);
        assert!(p["items"].get(WINTERFEST_2023_GIFTS[0]).is_some(), "day 1's gift is in the locker");
        assert!(p["items"].get("Token:athena_s28_winterfest_dailygift_token_d1").is_some(), "and its day token");
        assert!(!advance_client_objectives(&mut p, &body, "2026-12-20T12:06:00.000Z"), "a claimed gift is not given twice");
        ensure_winterfest_2023(&mut p, &off(), "2026-12-20T12:07:00.000Z");
        assert_eq!(p["items"][WINTERFEST_2023_BUNDLE]["attributes"]["num_quests_completed"], 1);
    }

    #[test]
    fn day_nine_grants_the_music_pack_and_skips_the_sparks_placeholder() {
        assert_eq!(WINTERFEST_2023_GIFTS[8], "AthenaMusicPack:MusicPack_197_Winterfest2023");
        assert!(
            !WINTERFEST_2023_GIFTS.contains(&WINTERFEST_2023_DAY9_SPARKS_PLACEHOLDER),
            "placeholder must stay out of the grant table until a real SparksSong id is known"
        );
        let mut p = json!({ "items": {} });
        ensure_winterfest_2023(&mut p, &off(), "2026-12-20T12:00:00.000Z");
        let body = json!({ "advance": [{ "statName": "Quest_S28_Winterfest_DailyGift_Q09_obj0", "count": 1 }] });
        assert!(advance_client_objectives(&mut p, &body, "2026-12-20T12:05:00.000Z"));
        let q9 = &p["items"]["quest_s28_winterfest_dailygift_q09"]["attributes"];
        assert_eq!(q9["quest_state"], "Claimed");
        assert_eq!(q9["completion_quest_s28_winterfest_dailygift_q09_obj0"], 1);
        assert!(p["items"].get(WINTERFEST_2023_GIFTS[8]).is_some(), "day 9 music pack in the locker");
        assert!(p["items"].get("Token:athena_s28_winterfest_dailygift_token_d9").is_some(), "and its day token");
        assert!(
            p["items"].get(WINTERFEST_2023_DAY9_SPARKS_PLACEHOLDER).is_none(),
            "SparksSong:SID_Placeholder_111 is never granted"
        );
    }

    #[test]
    fn update_quest_through_run_claims_a_winterfest_gift_for_modern() {
        let store = Store::in_memory();
        let caller = Caller {
            account: "wf",
            display: "Player",
            vbucks: 0,
            now: "2026-12-20T12:00:00.000Z",
            gameplay: crate::gameplay::Gameplay::default(),
            founder_pack: false,
            pass_start_level: 1,
            unlock: &[],
            family: "modern",
            season: 28,
            build_season: Some(28),
            build_major: Some(28),
            winterfest: off(),
        };
        let seed = |_: &str| (json!({}), json!({}));
        let _ = run(&store, &caller, "athena", "QueryProfile", &json!({}), -1, &seed);
        let body = json!({ "advance": [{ "statName": "Quest_S28_Winterfest_DailyGift_Q01_obj0", "count": 1 }] });
        let reply = run(&store, &caller, "athena", "UpdateQuestClientObjectives", &body, -1, &seed);
        let items = &reply["profileChanges"][0]["profile"]["items"];
        assert_eq!(items["quest_s28_winterfest_dailygift_q01"]["attributes"]["quest_state"], "Claimed");
        assert_eq!(items["quest_s28_winterfest_dailygift_q01"]["attributes"]["completion_quest_s28_winterfest_dailygift_q01_obj0"], 1);
        assert!(items.get(WINTERFEST_2023_GIFTS[0]).is_some(), "day 1 gift in locker via run()");
        assert!(items.get("Token:athena_s28_winterfest_dailygift_token_d1").is_some());
    }

    #[test]
    fn winterfest_quests_are_only_seeded_for_season_28_builds() {
        let store = Store::in_memory();
        let seed = |_: &str| (json!({}), json!({}));
        let other = Caller {
            account: "ch4",
            display: "Player",
            vbucks: 0,
            now: "2026-12-20T12:00:00.000Z",
            gameplay: crate::gameplay::Gameplay::default(),
            founder_pack: false,
            pass_start_level: 1,
            unlock: &[],
            family: "modern",
            season: 10,
            build_season: Some(10),
            build_major: Some(19),
            winterfest: off(),
        };
        let other_items = &run(&store, &other, "athena", "QueryProfile", &json!({}), -1, &seed)["profileChanges"][0]["profile"]["items"];
        assert!(other_items.get(WINTERFEST_2023_SCHEDULE).is_none(), "Chapter 4 must not get Ship It Express");
        let s28 = Caller {
            account: "wf28",
            display: "Player",
            vbucks: 0,
            now: "2026-12-20T12:00:00.000Z",
            gameplay: crate::gameplay::Gameplay::default(),
            founder_pack: false,
            pass_start_level: 1,
            unlock: &[],
            family: "modern",
            season: 28,
            build_season: Some(10),
            build_major: Some(28),
            winterfest: off(),
        };
        let s28_items = &run(&store, &s28, "athena", "QueryProfile", &json!({}), -1, &seed)["profileChanges"][0]["profile"]["items"];
        assert!(s28_items.get(WINTERFEST_2023_SCHEDULE).is_some(), "28.01 must still get the gift schedule");
    }

    #[test]
    fn the_players_all_at_once_rule_opens_every_gift() {
        let rule = crate::gameplay::EventRule { enabled: true, all_at_once: true, per_day: 1, start: String::new() };
        let mut p = json!({ "items": {} });
        ensure_winterfest_2023(&mut p, &rule, "2026-12-20T12:00:00.000Z");
        assert_eq!(quests(&p).len(), WINTERFEST_2023_GIFTS.len());
    }

    #[test]
    fn the_calendar_start_is_as_many_days_back_as_the_gifts_open() {
        let store = Store::in_memory();
        let day = |iso: &str| crate::og::parse_iso_day(iso).unwrap();
        let first = day("2026-12-20T12:00:00.000Z");
        assert_eq!(winterfest_2023_start_day(&store, "abc", &off(), first), first, "no 28.01 profile yet: the event starts today");
        let mut p = json!({ "items": {} });
        ensure_winterfest_2023(&mut p, &off(), "2026-12-20T12:00:00.000Z");
        store.save("abc@modern", "athena", &p);
        let later = day("2026-12-23T08:00:00.000Z");
        assert_eq!(winterfest_2023_start_day(&store, "abc", &off(), later), first, "one a day: the profile's first day");
        assert_eq!(winterfest_2023_start_day(&store, "abc", &off(), first + 40), first + 40 - 13, "never more than 14 days back");
        let all = crate::gameplay::EventRule { enabled: true, all_at_once: true, per_day: 1, start: String::new() };
        assert_eq!(winterfest_2023_start_day(&store, "abc", &all, later), later - 13, "all at once: every gift's day has passed");
        assert_eq!(winterfest_2023_start_day(&store, "other", &off(), later), later, "another account's profile is not read");
    }

    #[test]
    fn a_present_opened_ahead_of_the_servers_count_still_gives_its_gift() {
        let mut p = json!({ "items": {} });
        ensure_winterfest_2023(&mut p, &off(), "2026-12-20T12:00:00.000Z");
        assert_eq!(quests(&p).len(), 1, "the server has opened one day");
        let body = json!({ "advance": [{ "statName": "Quest_S28_Winterfest_DailyGift_Q03_obj0", "count": 1 }] });
        assert!(advance_client_objectives(&mut p, &body, "2026-12-20T12:05:00.000Z"));
        let q3 = &p["items"]["quest_s28_winterfest_dailygift_q03"]["attributes"];
        assert_eq!(q3["quest_state"], "Claimed");
        assert_eq!(q3["completion_quest_s28_winterfest_dailygift_q03_obj0"], 1);
        assert!(p["items"].get(WINTERFEST_2023_GIFTS[2]).is_some(), "day 3's gift is in the locker");
        ensure_winterfest_2023(&mut p, &off(), "2026-12-20T12:07:00.000Z");
        let bundle = &p["items"][WINTERFEST_2023_BUNDLE]["attributes"];
        assert_eq!(bundle["num_granted_bundle_quests"], 3, "the bundle keeps every quest the profile holds");
        assert_eq!(bundle["num_quests_completed"], 1);
    }

    #[test]
    fn the_event_schedule_grants_its_three_bundles_and_their_day_zero_quests() {
        let mut p = json!({ "items": {} });
        ensure_winterfest_2023(&mut p, &off(), "2026-12-20T12:00:00.000Z");
        let items = p["items"].as_object().unwrap();
        assert_eq!(items[WINTERFEST_2023_EVENT_SCHEDULE]["attributes"]["granted_bundles"].as_array().unwrap().len(), 3);
        assert!(items[WINTERFEST_2023_EVENT_SCHEDULE]["attributes"].get("retrora_first_day").is_none(), "only the gift schedule is dated");
        for (bundle, _) in WINTERFEST_2023_EVENT_BUNDLES {
            assert_eq!(items[bundle]["attributes"]["challenge_bundle_schedule_id"], WINTERFEST_2023_EVENT_SCHEDULE);
        }
        assert!(items.contains_key("quest_s28_winterfest_crew_q01"), "a GrantWithBundle quest is there on day one");
        assert!(items.contains_key("quest_s28_winterfest_completequests_q03"), "and so is a bonus goal");
        assert!(!items.contains_key("quest_s28_winterfest_w2_p1_q01"), "a day-five quest is not");
        assert_eq!(items["quest_s28_winterfest_crew_q01"]["templateId"], "Quest:Quest_S28_Winterfest_Crew_Q01");
        assert_eq!(items["quest_s28_winterfest_crew_q01"]["attributes"]["quest_state"], "Active");
    }

    #[test]
    fn the_event_quests_unlock_on_their_day_of_the_event() {
        let all = crate::gameplay::EventRule { enabled: true, all_at_once: true, per_day: 1, start: String::new() };
        let mut p = json!({ "items": {} });
        ensure_winterfest_2023(&mut p, &all, "2026-12-20T12:00:00.000Z");
        let items = p["items"].as_object().unwrap();
        assert!(items.contains_key("quest_s28_winterfest_w2_p1_q01"), "every gift open means day 13 of the event");
        assert!(items.contains_key("quest_s28_winterfest_w3_p1_q01"), "including the day-twelve quests");
        assert!(!items.contains_key("quest_s28_winterfest_w3_p2_q01"), "but not the day-fifteen ones");
        assert!(!items.contains_key("quest_s28_winterfest_snapshot_p1_q02"), "a Manually quest is left to its chain");
        assert!(items.contains_key("quest_s28_winterfest_snapshot_p2_q01"), "day-1 granter starts Snapshot week 2");
        assert_eq!(items["quest_s28_winterfest_snapshot_granter_p2"]["attributes"]["quest_state"], "Claimed");
    }

    #[test]
    fn claiming_a_snapshot_quest_grants_the_next_link_and_finishes_the_bonus() {
        let mut p = json!({ "items": {}, "stats": { "attributes": { "book_level": 10, "level": 10 } } });
        ensure_winterfest_2023(&mut p, &off(), "2026-12-20T12:00:00.000Z");
        assert!(p["items"].get("quest_s28_winterfest_snapshot_p1_q01").is_some());
        assert!(p["items"].get("quest_s28_winterfest_snapshot_p1_q02").is_none());
        for step in 1..=4 {
            let quest = format!("Quest_S28_Winterfest_Snapshot_P1_Q0{step}");
            let objs = winterfest_2023_objectives_for(&quest).expect("dumped");
            let advance: Vec<Value> = objs.iter().map(|(obj, need)| json!({ "statName": obj, "count": need })).collect();
            let body = json!({ "advance": advance });
            assert!(advance_client_objectives(&mut p, &body, "2026-12-20T12:05:00.000Z"), "step {step}");
            let id = format!("quest_s28_winterfest_snapshot_p1_q0{step}");
            assert_eq!(p["items"][&id]["attributes"]["quest_state"], "Claimed", "{id}");
            if step < 4 {
                let next = format!("quest_s28_winterfest_snapshot_p1_q0{}", step + 1);
                assert_eq!(p["items"][&next]["attributes"]["quest_state"], "Active", "{next} unlocked");
            }
        }
        assert!(ensure_winterfest_2023(&mut p, &off(), "2026-12-20T12:06:00.000Z"));
        assert_eq!(p["items"]["quest_s28_winterfest_completequests_q04"]["attributes"]["quest_state"], "Claimed");
        assert_eq!(p["stats"]["attributes"]["book_level"], 11);
        let granted = p["items"]["QuestBundle_S28_Winterfest_Snapshot"]["attributes"]["grantedquestinstanceids"]
            .as_array()
            .unwrap();
        assert!(granted.iter().any(|id| id == "quest_s28_winterfest_snapshot_p1_q04"), "bundle lists the Manually links");
    }

    #[test]
    fn chain_quests_claim_only_at_their_pak_objective_counts() {
        let mut p = json!({ "items": {} });
        ensure_winterfest_2023(&mut p, &off(), "2026-12-20T12:00:00.000Z");
        p["items"]["quest_s28_winterfest_w1_p1_q01"]["attributes"]["quest_state"] = json!("Claimed");
        assert!(advance_winterfest_2023_chains(p["items"].as_object_mut().unwrap(), "2026-12-20T12:01:00.000Z"));
        let body_short = json!({ "advance": [{ "statName": "Quest_S28_Winterfest_W1_P1_Q02_obj0", "count": 3 }] });
        assert!(advance_client_objectives(&mut p, &body_short, "2026-12-20T12:02:00.000Z"));
        assert_eq!(p["items"]["quest_s28_winterfest_w1_p1_q02"]["attributes"]["quest_state"], "Active", "need is 7");
        assert_eq!(p["items"]["quest_s28_winterfest_w1_p1_q02"]["attributes"]["completion_quest_s28_winterfest_w1_p1_q02_obj0"], 3);
        let body_done = json!({ "advance": [{ "statName": "Quest_S28_Winterfest_W1_P1_Q02_obj0", "count": 7 }] });
        assert!(advance_client_objectives(&mut p, &body_done, "2026-12-20T12:03:00.000Z"));
        assert_eq!(p["items"]["quest_s28_winterfest_w1_p1_q02"]["attributes"]["quest_state"], "Claimed");
        assert!(p["items"].get("quest_s28_winterfest_w1_p1_q03").is_some(), "next Manually link after the pak Count");
        assert_eq!(winterfest_2023_objectives_for("Quest_S28_Winterfest_Snapshot_P2_Q01").unwrap()[0].1, 3);
        assert_eq!(winterfest_2023_objectives_for("Quest_S28_Winterfest_W3_P1_Q06").unwrap()[0].1, 2500);
    }

    #[test]
    fn progress_on_an_event_quest_is_kept_even_without_a_completion_key() {
        let mut p = json!({ "items": {} });
        ensure_winterfest_2023(&mut p, &off(), "2026-12-20T12:00:00.000Z");
        let body = json!({ "advance": [{ "statName": "Quest_S28_Winterfest_Crew_Q01_obj0", "count": 2 }] });
        assert!(advance_client_objectives(&mut p, &body, "2026-12-20T12:05:00.000Z"));
        let quest = &p["items"]["quest_s28_winterfest_crew_q01"]["attributes"];
        assert_eq!(quest["completion_quest_s28_winterfest_crew_q01_obj0"], 2);
        assert_eq!(quest["quest_state"], "Active", "only a gift is claimed outright");
        assert!(!advance_client_objectives(&mut p, &body, "2026-12-20T12:06:00.000Z"), "the same count twice is no change");
    }

    #[test]
    fn an_objective_naming_no_quest_the_profile_holds_is_ignored() {
        let mut p = json!({ "items": {} });
        ensure_winterfest_2023(&mut p, &off(), "2026-12-20T12:00:00.000Z");
        let before = p.clone();
        for stat in ["Quest_That_Does_Not_Exist_obj0", "not_an_objective", "_obj0", "Quest_S28_Winterfest_W2_P1_Q01_objX"] {
            let body = json!({ "advance": [{ "statName": stat, "count": 1 }] });
            assert!(!advance_client_objectives(&mut p, &body, "2026-12-20T12:05:00.000Z"), "{stat} changed the profile");
        }
        assert_eq!(p, before);
    }

    #[test]
    fn opening_presents_advances_the_complete_winterfest_quests_bonus() {
        let mut p = json!({ "items": {}, "stats": { "attributes": { "book_level": 1, "level": 1 } } });
        ensure_winterfest_2023(&mut p, &off(), "2026-12-20T12:00:00.000Z");
        let bonus = &p["items"]["quest_s28_winterfest_completequests_q03"]["attributes"];
        assert_eq!(bonus["quest_state"], "Active");
        assert_eq!(bonus["completion_quest_s28_winterfest_completequests_q03_obj0"], 0);
        let body = json!({ "advance": [{ "statName": "Quest_S28_Winterfest_DailyGift_Q01_obj0", "count": 1 }] });
        assert!(advance_client_objectives(&mut p, &body, "2026-12-20T12:05:00.000Z"));
        assert_eq!(p["items"]["quest_s28_winterfest_completequests_q03"]["attributes"]["completion_quest_s28_winterfest_completequests_q03_obj0"], 1);
        assert_eq!(p["items"]["quest_s28_winterfest_completequests_q03"]["attributes"]["quest_state"], "Active");
        assert!(p["items"].get(WINTERFEST_2023_SNOWGLOBE_SMASHER).is_none(), "one gift is not nineteen");
    }

    #[test]
    fn nineteen_claimed_winterfest_quests_grant_the_snowglobe_smasher() {
        let mut p = json!({ "items": {}, "stats": { "attributes": { "book_level": 1, "level": 1 } } });
        let all = crate::gameplay::EventRule { enabled: true, all_at_once: true, per_day: 1, start: String::new() };
        ensure_winterfest_2023(&mut p, &all, "2026-12-20T12:00:00.000Z");
        for day in 1..=WINTERFEST_2023_GIFTS.len() {
            let (_, objective) = winterfest_2023_quest(day);
            let body = json!({ "advance": [{ "statName": objective, "count": 1 }] });
            assert!(advance_client_objectives(&mut p, &body, "2026-12-20T12:05:00.000Z"), "day {day}");
        }
        // Fourteen gifts leave the bonus short of 19; five more claimed event quests finish it.
        for quest in [
            "quest_s28_winterfest_crew_q01",
            "quest_s28_winterfest_w1_p1_q01",
            "quest_s28_winterfest_w1_p1_q05",
            "quest_s28_winterfest_suppressed_q01",
            "quest_s28_winterfest_suppressed_q02",
        ] {
            p["items"][quest]["attributes"]["quest_state"] = json!("Claimed");
        }
        assert!(sync_winterfest_2023_bonus_goals(p["items"].as_object_mut().unwrap(), "2026-12-20T12:10:00.000Z"));
        assert_eq!(p["items"]["quest_s28_winterfest_completequests_q03"]["attributes"]["quest_state"], "Claimed");
        assert_eq!(p["items"]["quest_s28_winterfest_completequests_q03"]["attributes"]["completion_quest_s28_winterfest_completequests_q03_obj0"], 19);
        assert!(p["items"].get(WINTERFEST_2023_SNOWGLOBE_SMASHER).is_some(), "Snowglobe Smasher is in the locker");
        assert!(!sync_winterfest_2023_bonus_goals(p["items"].as_object_mut().unwrap(), "2026-12-20T12:11:00.000Z"), "the pickaxe is not given twice");
    }

    #[test]
    fn finishing_the_first_snapshot_chain_claims_the_snapshot_bonus_and_grants_a_battle_pass_level() {
        let mut p = json!({ "items": {}, "stats": { "attributes": { "book_level": 10, "level": 10 } } });
        ensure_winterfest_2023(&mut p, &off(), "2026-12-20T12:00:00.000Z");
        p["items"]["quest_s28_winterfest_snapshot_p1_q04"] = winterfest_2023_quest_item(
            "Quest_S28_Winterfest_Snapshot_P1_Q04",
            Some("quest_s28_winterfest_snapshot_p1_q04_obj0"),
            "QuestBundle_S28_Winterfest_Snapshot",
            "2026-12-20T12:00:00.000Z",
        );
        p["items"]["quest_s28_winterfest_snapshot_p1_q04"]["attributes"]["quest_state"] = json!("Claimed");
        assert!(ensure_winterfest_2023(&mut p, &off(), "2026-12-20T12:05:00.000Z"));
        assert_eq!(p["items"]["quest_s28_winterfest_completequests_q04"]["attributes"]["quest_state"], "Claimed");
        assert_eq!(p["items"]["quest_s28_winterfest_completequests_q04"]["attributes"]["completion_quest_s28_winterfest_completequests_q04_obj0"], 1);
        assert_eq!(p["stats"]["attributes"]["book_level"], 11);
        assert_eq!(p["stats"]["attributes"]["retrora_winterfest_snapshot_level"], true);
        assert!(!ensure_winterfest_2023(&mut p, &off(), "2026-12-20T12:06:00.000Z"), "the level is not granted twice");
        assert_eq!(p["stats"]["attributes"]["book_level"], 11);
    }
}

#[cfg(test)]
mod early_build_tests {
    use super::*;

    #[test]
    fn made_up_heroes_are_replaced_by_the_four_real_ones() {
        let mut p = json!({ "items": {
            "hero-Class_Commando_Default": { "templateId": "Hero:Class_Commando_Default", "attributes": {}, "quantity": 1 },
            "Token:campaignaccess": { "templateId": "Token:campaignaccess", "attributes": {}, "quantity": 1 },
            "quest-homebaseonboarding": { "templateId": "Quest:homebaseonboarding", "attributes": {}, "quantity": 1 },
            "loadout-1": { "templateId": "CampaignHeroLoadout:defaultloadout", "attributes": { "crew_members": { "commanderslot": "hero-Class_Commando_Default" } }, "quantity": 1 },
        }});
        assert!(repair_ot_heroes(&mut p));
        let templates: Vec<String> = p["items"].as_object().unwrap().values().filter_map(|i| i["templateId"].as_str()).map(String::from).collect();
        assert!(!templates.iter().any(|t| t.contains("_Default")));
        for hero in OT_HEROES {
            assert!(templates.contains(&format!("Hero:{hero}")), "{hero}");
        }
        assert!(p["items"].get("Token:campaignaccess").is_none());
        assert!(p["items"].get("quest-homebaseonboarding").is_none());
        assert_eq!(p["items"]["loadout-1"]["attributes"]["crew_members"]["commanderslot"], "hero-Class_Outlander");
        // Idempotent.
        assert!(!repair_ot_heroes(&mut p));
    }

    #[test]
    fn the_early_client_gets_dotted_template_ids_and_object_loadouts() {
        let p = json!({ "items": {
            "Currency:MtxPurchased": { "templateId": "Currency:MtxPurchased", "attributes": {}, "quantity": 5 },
            "hero-Class_Ninja": { "templateId": "Hero:Class_Ninja", "attributes": { "mode_loadouts": ["Default"] }, "quantity": 1 },
        }});
        let wire = ot_wire_form(&p);
        assert_eq!(wire["items"]["Currency:MtxPurchased"]["templateId"], "Currency.MtxPurchased");
        assert_eq!(wire["items"]["hero-Class_Ninja"]["templateId"], "Hero.Class_Ninja");
        assert!(wire["items"]["hero-Class_Ninja"]["attributes"]["mode_loadouts"][0].is_object());
        // The stored profile is untouched.
        assert_eq!(p["items"]["hero-Class_Ninja"]["templateId"], "Hero:Class_Ninja");
    }

    #[test]
    fn the_extra_default_outfits_are_only_kept_when_everything_is_unlocked() {
        let mut profile = json!({
            "items": {
                "AthenaCharacter:CID_005_Athena_Commando_M_Default": { "templateId": "AthenaCharacter:CID_005_Athena_Commando_M_Default" },
                "AthenaCharacter:CID_006_Athena_Commando_M_Default": { "templateId": "AthenaCharacter:CID_006_Athena_Commando_M_Default" },
                "AthenaCharacter:CID_028_Athena_Commando_F": { "templateId": "AthenaCharacter:CID_028_Athena_Commando_F" }
            },
            "stats": { "attributes": { "favorite_character": "AthenaCharacter:CID_006_Athena_Commando_M_Default" } }
        });
        assert!(!prune_default_outfits(&mut profile.clone(), true, &[]), "everything unlocked: nothing is taken");
        assert!(!prune_default_outfits(&mut profile.clone(), false, &["AthenaCharacter:CID_006_Athena_Commando_M_Default".to_string()]), "a free locker outfit stays");
        assert!(prune_default_outfits(&mut profile, false, &[]));
        let items = profile["items"].as_object().unwrap();
        assert!(items.contains_key("AthenaCharacter:CID_005_Athena_Commando_M_Default"));
        assert!(items.contains_key("AthenaCharacter:CID_028_Athena_Commando_F"), "a bought outfit stays");
        assert!(!items.contains_key("AthenaCharacter:CID_006_Athena_Commando_M_Default"));
        assert_eq!(profile["stats"]["attributes"]["favorite_character"], "AthenaCharacter:CID_005_Athena_Commando_M_Default");
    }

    /// Every starter template is an asset the 1.8.1 pak holds (`tools/stw_items.py` listed them).
    #[test]
    fn the_stw_starter_names_exist_in_the_pak() {
        let data: serde_json::Value = serde_json::from_str(include_str!("../../data/stw-items-1.8.1.json")).unwrap();
        let has = |family: &str, name: &str| data[family].as_array().unwrap().iter().any(|i| i["name"] == name);
        for n in STW_STARTER_SCHEMATICS {
            assert!(has("schematics", n), "{n}");
        }
        for (n, _) in STW_STARTER_RESOURCES {
            assert!(has("persistent_resources", n), "{n}");
        }
        for n in STW_STARTER_INGREDIENTS {
            assert!(has("ingredients", n), "{n}");
        }
        let mut profile = json!({ "items": {}, "stats": { "attributes": {} } });
        assert!(ensure_stw_starter(&mut profile));
        assert!(!ensure_stw_starter(&mut profile));
        assert!(profile["items"]["schematic-sid_assault_auto_c_ore_t01"]["templateId"] == "Schematic:sid_assault_auto_c_ore_t01");
    }

    #[test]
    fn ch2s2_cosmetic_loadout_copy_delete_and_random_flag() {
        let mut profile = json!({ "items": {}, "stats": { "attributes": {} } });
        assert!(ensure_season_12_athena(&mut profile));
        let mut changes = Vec::new();
        assert!(copy_cosmetic_loadout(&mut profile, &json!({
            "sourceIndex": 0,
            "targetIndex": 1,
            "optNewNameForTarget": "Midas Main"
        }), &mut changes));
        assert_eq!(profile["stats"]["attributes"]["active_loadout_index"], 1);
        assert_eq!(profile["stats"]["attributes"]["last_applied_loadout"], "retrora_loadout_1");
        assert_eq!(profile["items"]["retrora_loadout_1"]["attributes"]["locker_name"], "Midas Main");

        assert!(set_random_cosmetic_loadout_flag(&mut profile, &json!({ "random": true }), &mut changes));
        assert_eq!(profile["stats"]["attributes"]["use_random_loadout"], true);

        assert!(delete_cosmetic_loadout(&mut profile, &json!({ "index": 1, "fallbackLoadoutIndex": 0 }), &mut changes));
        assert!(profile["items"].get("retrora_loadout_1").is_none());
        assert_eq!(profile["stats"]["attributes"]["active_loadout_index"], 0);
        assert_eq!(profile["stats"]["attributes"]["last_applied_loadout"], "sandbox_loadout");
        assert!(!delete_cosmetic_loadout(&mut profile, &json!({ "index": 0 }), &mut changes), "cannot delete default slot 0");
    }

    #[test]
    fn single_favorite_and_locker_variant_mirror_persist() {
        let mut profile = json!({
            "items": {
                "AthenaCharacter:CID_694_Athena_Commando_M_CatBurglar": {
                    "templateId": "AthenaCharacter:CID_694_Athena_Commando_M_CatBurglar",
                    "attributes": {
                        "favorite": false,
                        "variants": [{ "channel": "Progressive", "active": "Stage1", "owned": ["Stage1", "Stage2"] }]
                    },
                    "quantity": 1
                }
            },
            "stats": { "attributes": {} }
        });
        assert!(ensure_season_12_athena(&mut profile));
        let mut changes = Vec::new();
        assert!(set_single_favorite(&mut profile, &json!({
            "targetItemId": "AthenaCharacter:CID_694_Athena_Commando_M_CatBurglar",
            "bFavorite": true
        }), &mut changes));
        assert_eq!(profile["items"]["AthenaCharacter:CID_694_Athena_Commando_M_CatBurglar"]["attributes"]["favorite"], true);

        assert!(set_cosmetic_locker_slot(&mut profile, &json!({
            "lockerItem": "sandbox_loadout",
            "category": "Character",
            "itemToSlot": "AthenaCharacter:CID_694_Athena_Commando_M_CatBurglar",
            "slotIndex": 0,
            "variantUpdates": [{ "channel": "Progressive", "active": "Stage2" }]
        }), &mut changes));
        assert_eq!(
            profile["items"]["AthenaCharacter:CID_694_Athena_Commando_M_CatBurglar"]["attributes"]["variants"][0]["active"],
            "Stage2"
        );
        assert_eq!(
            profile["items"]["sandbox_loadout"]["attributes"]["locker_slots_data"]["slots"]["Character"]["activeVariants"][0]["variants"][0]["active"],
            "Stage2"
        );
    }
}
