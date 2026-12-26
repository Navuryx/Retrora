use crate::auth::{AppState, Response};
use crate::db::{self, Db};
use axum::extract::{DefaultBodyLimit, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::IntoResponse;
use axum::routing::get;
use axum::{Json, Router};
use rusqlite::{Connection, OptionalExtension, params};
use serde::{Deserialize, Serialize};

const REFERENCE: &str = "https://www.fortnite.com/news/fortnite-battle-royale-v21-10-update-darth-vaders-lightsaber-super-level-styles-looking-for-party-and-more?lang=en-US";
const GAME_MODE_TAGS: [&str; 49] = [
    "Battle Royale", "Zero Build", "BR - Duos", "BR - Trios", "BR - Squads",
    "Zero Build - Duos", "Zero Build - Trios", "Zero Build - Squads", "Solo", "Creative",
    "Ranked", "Reload", "Ship It Express", "Winterfest", "LEGO Fortnite",
    "Rocket Racing", "Fortnite Festival", "Fill", "No Fill",
    "1v1", "2v2", "3v3v3v3", "Box Fights", "Build Battles", "City Games",
    "Deathrun", "Driving", "Free For All", "Gun Games", "Minigames", "Mystery",
    "Open World", "Parkour", "Practice", "Prop Hunt", "PvP", "Red vs Blue",
    "Role Play", "Save The World", "Snipers", "Survival", "Tactical Defense", "Team Deathmatch",
    "Tycoon", "Variety", "Vehicle Battles", "Winter Games", "Zombies", "Zone Wars",
];
const VIBE_TAGS: [&str; 9] = ["Chill", "Intense", "Make Friends", "Mic Off", "Mic On", "Casual", "Competitive", "Tryhard", "Funny"];
const COMPETITIVE_TAGS: [&str; 4] = ["Cosmetic Cup", "Hype Cup", "Lightning Cup", "Open"];
const DEFAULT_PARTY_TAG: &str = "Chill";
const MAX_TAGS: usize = 3;

struct TagCategory {
    display_name: &'static str,
    names: &'static [&'static str],
    types: &'static [&'static str],
    icon: &'static str,
}

const CATEGORIES: [TagCategory; 3] = [
    TagCategory { display_name: "Game Modes", names: &GAME_MODE_TAGS, types: &["game modes"], icon: "/Game/UI/Sidebar/Tags/Textures/TagCategoryIcon_GameMode.TagCategoryIcon_GameMode" },
    TagCategory { display_name: "Vibes", names: &VIBE_TAGS, types: &["mood", "vibes"], icon: "/Game/UI/Sidebar/Tags/Textures/TagCategoryIcon_Mood.TagCategoryIcon_Mood" },
    TagCategory { display_name: "Competitive", names: &COMPETITIVE_TAGS, types: &["competitive"], icon: "/Game/UI/Sidebar/Tags/Textures/TagCategoryIcon_Competitive.TagCategoryIcon_Competitive" },
];

fn tag_names() -> impl Iterator<Item = &'static str> {
    CATEGORIES.iter().flat_map(|category| category.names.iter().copied())
}

fn native_id(name: &str) -> String {
    name.to_ascii_lowercase().split([' ', '-']).filter(|part| !part.is_empty()).collect::<Vec<_>>().join("-")
}

#[derive(Debug, Default, Deserialize, Serialize, PartialEq)]
#[serde(deny_unknown_fields)]
struct Profile {
    tags: Vec<String>,
    looking_for_party: bool,
    region: Option<String>,
}

impl Profile {
    fn validate(&self) -> Result<(), &'static str> {
        if self.tags.len() > 3 || self.tags.iter().any(|tag| !tag_names().any(|name| name == tag))
            || self.tags.iter().enumerate().any(|(index, tag)| self.tags[..index].contains(tag)) {
            return Err("Choose up to three different supported Social Tags.");
        }
        if self.region.as_ref().is_some_and(|region| region.is_empty() || region.len() > 16 || !region.bytes().all(|value| value.is_ascii_uppercase() || value.is_ascii_digit() || value == b'-')) {
            return Err("Choose a valid matchmaking region.");
        }
        if self.looking_for_party && (self.tags.is_empty() || self.region.is_none()) {
            return Err("Choose a Social Tag and matchmaking region before Looking For Party.");
        }
        Ok(())
    }
}

pub(super) fn migrate(conn: &Connection) -> Result<(), String> {
    conn.execute_batch(
        "CREATE TABLE IF NOT EXISTS web_social_profiles (
            account_id INTEGER PRIMARY KEY REFERENCES accounts(id) ON DELETE CASCADE,
            tags TEXT NOT NULL DEFAULT '[]',
            looking_for_party INTEGER NOT NULL DEFAULT 0 CHECK(looking_for_party IN (0, 1)),
            region TEXT,
            updated_at INTEGER NOT NULL
         );
         CREATE INDEX IF NOT EXISTS web_social_profiles_matching ON web_social_profiles(region, looking_for_party);",
    ).map_err(|error| format!("Couldn't prepare Social profiles: {error}"))
}

fn read(db: &Db, account: i64) -> Result<Profile, String> {
    let conn = db.lock().map_err(|_| "Social profiles are temporarily unavailable.")?;
    let stored: Option<(String, bool, Option<String>)> = conn.query_row(
        "SELECT tags, looking_for_party, region FROM web_social_profiles WHERE account_id = ?1",
        [account], |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
    ).optional().map_err(|_| "Social profiles are temporarily unavailable.")?;
    let Some((tags, looking_for_party, region)) = stored else { return Ok(Profile::default()) };
    let profile = Profile { tags: serde_json::from_str(&tags).map_err(|_| "The saved Social Tags could not be read.")?, looking_for_party, region };
    profile.validate().map_err(str::to_owned)?;
    Ok(profile)
}

fn save(db: &Db, account: i64, profile: &Profile) -> Result<(), String> {
    profile.validate().map_err(str::to_owned)?;
    let tags = serde_json::to_string(&profile.tags).map_err(|_| "The Social Tags could not be saved.")?;
    db.lock().map_err(|_| "Social profiles are temporarily unavailable.")?.execute(
        "INSERT INTO web_social_profiles(account_id, tags, looking_for_party, region, updated_at)
         VALUES (?1, ?2, ?3, ?4, ?5) ON CONFLICT(account_id) DO UPDATE SET
         tags = excluded.tags, looking_for_party = excluded.looking_for_party,
         region = excluded.region, updated_at = excluded.updated_at",
        params![account, tags, profile.looking_for_party, profile.region, db::now()],
    ).map_err(|_| "The Social Tags could not be saved.")?;
    Ok(())
}

#[derive(Debug, Serialize)]
struct Match {
    account_id: String,
    display_name: String,
    matching_tags: Vec<String>,
}

fn matches(db: &Db, account: i64) -> Result<Vec<Match>, String> {
    let profile = read(db, account)?;
    if !profile.looking_for_party { return Ok(Vec::new()) }
    let tags = serde_json::to_string(&profile.tags).map_err(|_| "Party matching is temporarily unavailable.")?;
    let conn = db.lock().map_err(|_| "Party matching is temporarily unavailable.")?;
    let mut query = conn.prepare(
        "SELECT a.id, COALESCE(n.username, a.username), s.tags
         FROM web_social_profiles s JOIN accounts a ON a.id = s.account_id
         LEFT JOIN game_names n ON n.account_id = a.id AND n.game = 'fortnite'
         WHERE a.id != ?1 AND s.looking_for_party = 1 AND s.region = ?2
           AND EXISTS(SELECT 1 FROM json_each(s.tags) candidate
             JOIN json_each(?3) own ON candidate.value = own.value)
           AND EXISTS(SELECT 1 FROM presence p WHERE p.last_seen >= ?4
             AND (p.username = a.username COLLATE NOCASE OR p.username = n.username COLLATE NOCASE))
           AND NOT EXISTS(SELECT 1 FROM bans b WHERE b.account_id = a.id
             AND b.lifted_at IS NULL AND (b.expires_at IS NULL OR b.expires_at > ?5))
         ORDER BY s.updated_at DESC, a.id LIMIT 20",
    ).map_err(|_| "Party matching is temporarily unavailable.")?;
    let rows = query.query_map(params![account, profile.region, tags, db::now() - 60, db::now()], |row| {
        Ok((row.get::<_, i64>(0)?, row.get::<_, String>(1)?, row.get::<_, String>(2)?))
    }).map_err(|_| "Party matching is temporarily unavailable.")?;
    let mut result = Vec::new();
    for row in rows {
        let (id, display_name, tags) = row.map_err(|_| "Party matching is temporarily unavailable.")?;
        let tags: Vec<String> = serde_json::from_str(&tags).map_err(|_| "The saved Social Tags could not be read.")?;
        let matching_tags = profile.tags.iter().filter(|tag| tags.contains(tag)).cloned().collect();
        result.push(Match { account_id: crate::og::render_account_id(id), display_name, matching_tags });
    }
    Ok(result)
}

fn native_tag(name: &str) -> Option<serde_json::Value> {
    let category = CATEGORIES.iter().find(|category| category.names.contains(&name))?;
    Some(serde_json::json!({
        "id": native_id(name),
        "name": name,
        "displayName": name,
        "defaultLocaleName": name,
        "locale": "en",
        "category": category.display_name,
        "types": category.types,
        "primary": false,
        "icon": category.icon,
    }))
}

fn native_equipped(profile: &Profile) -> Vec<serde_json::Value> {
    profile.tags.iter().filter_map(|tag| native_tag(tag)).collect()
}

pub(crate) fn native_catalog() -> Vec<serde_json::Value> {
    tag_names().filter_map(native_tag).collect()
}

pub(crate) fn native_categories() -> Vec<serde_json::Value> {
    CATEGORIES
        .iter()
        .map(|category| {
            serde_json::json!({
                "displayName": category.display_name,
                "types": category.types,
                "icon": category.icon,
                "tags": category.names.iter().filter_map(|name| native_tag(name)).collect::<Vec<_>>(),
            })
        })
        .collect()
}

pub(crate) fn native_account_tags(db: &Db, account: i64) -> Result<Vec<serde_json::Value>, String> {
    read(db, account).map(|profile| native_equipped(&profile))
}

pub(crate) fn native_tag_names(requested: &[String]) -> Result<Vec<String>, &'static str> {
    let mut names: Vec<String> = Vec::new();
    for value in requested {
        let tag = tag_names()
            .find(|name| value.eq_ignore_ascii_case(&native_id(name)) || value.eq_ignore_ascii_case(name))
            .ok_or("Choose supported Social Tags.")?;
        if !names.iter().any(|name| name == tag) { names.push(tag.to_owned()) }
    }
    if names.len() > MAX_TAGS { return Err("Choose up to three different supported Social Tags.") }
    Ok(names)
}

pub(crate) fn equip_native_tags(db: &Db, account: i64, names: Vec<String>) -> Result<Vec<serde_json::Value>, String> {
    let mut profile = read(db, account)?;
    profile.tags = names;
    profile.looking_for_party &= !profile.tags.is_empty();
    save(db, account, &profile)?;
    Ok(native_equipped(&profile))
}

pub(crate) fn native_lfg_enabled(db: &Db, account: i64) -> Result<bool, String> {
    read(db, account).map(|profile| profile.looking_for_party)
}

pub(crate) fn set_native_lfg(db: &Db, account: i64, enabled: bool) -> Result<bool, String> {
    let mut profile = read(db, account)?;
    profile.looking_for_party = enabled;
    if enabled {
        if profile.tags.is_empty() {
            profile.tags = vec![DEFAULT_PARTY_TAG.to_owned()];
        }
        if profile.region.is_none() {
            profile.region = Some("EU".to_owned());
        }
    }
    save(db, account, &profile)?;
    Ok(profile.looking_for_party)
}

pub(super) fn router() -> Router<AppState> {
    Router::new()
        .route("/api/v1/social/profile", get(get_profile).put(put_profile))
        .route("/api/v1/social/party-finder", get(party_finder))
        .layer(DefaultBodyLimit::max(2048))
}

async fn get_profile(State(state): State<AppState>, headers: HeaderMap) -> Response {
    let account = match state.authenticate(&headers) { Ok(account) => account, Err(response) => return response };
    match read(&state.db, account.id) {
        Ok(profile) => Json(serde_json::json!({ "profile": profile,
            "catalog": { "tags": tag_names().collect::<Vec<_>>(), "source": REFERENCE, "reference_version": "21.10", "native_28_01_complete": false }
        })).into_response(),
        Err(message) => crate::api::problem(StatusCode::INTERNAL_SERVER_ERROR, "social_profile", message),
    }
}

async fn put_profile(State(state): State<AppState>, headers: HeaderMap, Json(profile): Json<Profile>) -> Response {
    let account = match state.authenticate(&headers) { Ok(account) => account, Err(response) => return response };
    if let Err(message) = profile.validate() { return crate::api::problem(StatusCode::BAD_REQUEST, "social_profile", message) }
    match save(&state.db, account.id, &profile) {
        Ok(()) => get_profile(State(state), headers).await,
        Err(message) => crate::api::problem(StatusCode::INTERNAL_SERVER_ERROR, "social_profile", message),
    }
}

async fn party_finder(State(state): State<AppState>, headers: HeaderMap) -> Response {
    let account = match state.authenticate(&headers) { Ok(account) => account, Err(response) => return response };
    match matches(&state.db, account.id) {
        Ok(players) => Json(serde_json::json!({ "players": players })).into_response(),
        Err(message) => crate::api::problem(StatusCode::INTERNAL_SERVER_ERROR, "social_matching", message),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::auth::Keys;
    use crate::db::Account;
    use axum::body::Body;
    use axum::http::Request;
    use serde_json::{Value, json};
    use std::sync::{Arc, Mutex};
    use tower::ServiceExt;

    fn fixture() -> (tempfile::TempDir, AppState, Account, Account) {
        let dir = tempfile::tempdir().unwrap();
        let db = Arc::new(Mutex::new(db::open(&dir.path().join("social.db")).unwrap()));
        let alice = db::create_account(&db, "Alice", "test-hash", false).unwrap();
        let bob = db::create_account(&db, "Bob", "test-hash", false).unwrap();
        let state = AppState { db, keys: Keys::load(&dir.path().join("test.key")).unwrap(), storage: dir.path().to_path_buf() };
        (dir, state, alice, bob)
    }

    fn selected(tags: &[&str], looking: bool, region: Option<&str>) -> Profile {
        Profile { tags: tags.iter().map(|tag| (*tag).to_owned()).collect(), looking_for_party: looking, region: region.map(str::to_owned) }
    }

    async fn call(state: &AppState, account: Option<&Account>, method: &str, path: &str, body: Option<Value>) -> (StatusCode, Value) {
        let mut request = Request::builder().method(method).uri(path);
        if let Some(account) = account { request = request.header("authorization", format!("Bearer {}", state.keys.issue(account).unwrap().0)); }
        let request = request.header("content-type", "application/json").body(Body::from(body.map(|value| value.to_string()).unwrap_or_default())).unwrap();
        let response = crate::api::router().with_state(state.clone()).oneshot(request).await.unwrap();
        let status = response.status();
        let bytes = axum::body::to_bytes(response.into_body(), 32768).await.unwrap();
        (status, serde_json::from_slice(&bytes).unwrap_or(Value::Null))
    }

    #[test]
    fn profiles_start_private_persist_and_reject_invalid_replacements() {
        let (dir, state, alice, bob) = fixture();
        assert_eq!(read(&state.db, alice.id).unwrap(), Profile::default());
        let saved = selected(&["Chill", "Mic On"], true, Some("EU"));
        save(&state.db, alice.id, &saved).unwrap();
        for invalid in [selected(&["made up"], false, None), selected(&["Chill", "Chill"], false, None), selected(&["Chill", "Mic On", "2v2", "Deathrun"], true, Some("EU")), selected(&[], true, Some("EU")), selected(&["Chill"], true, None), selected(&[], false, Some("../EU"))] {
            assert!(save(&state.db, alice.id, &invalid).is_err());
            assert_eq!(read(&state.db, alice.id).unwrap(), saved);
        }
        assert_eq!(read(&state.db, bob.id).unwrap(), Profile::default());
        let reopened = Arc::new(Mutex::new(db::open(&dir.path().join("social.db")).unwrap()));
        assert_eq!(read(&reopened, alice.id).unwrap(), saved);
        let conn = reopened.lock().unwrap();
        migrate(&conn).unwrap();
        conn.execute("DELETE FROM accounts WHERE id = ?1", [alice.id]).unwrap();
        assert_eq!(conn.query_row("SELECT COUNT(*) FROM web_social_profiles", [], |row| row.get::<_, i64>(0)).unwrap(), 0);
    }

    #[test]
    fn native_ids_are_unique_and_keep_the_saved_ones() {
        let ids: std::collections::HashSet<String> = tag_names().map(native_id).collect();
        assert_eq!(ids.len(), tag_names().count());
        for id in ["2v2", "deathrun", "free-for-all", "chill", "mic-off", "mic-on", "cosmetic-cup", "hype-cup", "lightning-cup", "br-duos"] {
            assert!(ids.contains(id), "{id}");
        }
        assert_eq!(native_tag_names(&["br-duos".to_owned(), "Zone Wars".to_owned()]).unwrap(), ["BR - Duos", "Zone Wars"]);
    }

    #[test]
    fn matching_requires_both_opt_ins_shared_tags_region_presence_and_no_active_ban() {
        let (_dir, state, alice, bob) = fixture();
        save(&state.db, bob.id, &selected(&["Chill", "Mic On"], true, Some("EU"))).unwrap();
        db::touch_presence(&state.db, "Bob", "in menus").unwrap();
        assert!(matches(&state.db, alice.id).unwrap().is_empty());
        save(&state.db, alice.id, &selected(&["Chill"], true, Some("NAE"))).unwrap();
        assert!(matches(&state.db, alice.id).unwrap().is_empty());
        save(&state.db, alice.id, &selected(&["Deathrun"], true, Some("EU"))).unwrap();
        assert!(matches(&state.db, alice.id).unwrap().is_empty());
        save(&state.db, alice.id, &selected(&["Chill"], true, Some("EU"))).unwrap();
        let found = matches(&state.db, alice.id).unwrap();
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].matching_tags, ["Chill"]);
        assert_eq!(found[0].account_id, crate::og::render_account_id(bob.id));
        state.db.lock().unwrap().execute("UPDATE presence SET last_seen = ?1", [db::now() - 61]).unwrap();
        assert!(matches(&state.db, alice.id).unwrap().is_empty());
        db::touch_presence(&state.db, "Bob", "in menus").unwrap();
        state.db.lock().unwrap().execute("INSERT INTO bans(account_id, reason, banned_by, created_at) VALUES (?1, 'test', 'test', ?2)", params![bob.id, db::now()]).unwrap();
        assert!(matches(&state.db, alice.id).unwrap().is_empty());
        state.db.lock().unwrap().execute("UPDATE bans SET lifted_at = ?1", [db::now()]).unwrap();
        assert_eq!(matches(&state.db, alice.id).unwrap().len(), 1);
        save(&state.db, bob.id, &selected(&["Chill"], false, Some("EU"))).unwrap();
        assert!(matches(&state.db, alice.id).unwrap().is_empty());
    }

    #[tokio::test]
    async fn profile_http_is_account_scoped_and_catalog_is_explicitly_partial() {
        let (_dir, state, alice, bob) = fixture();
        for path in ["/api/v1/social/profile", "/api/v1/social/party-finder"] {
            assert_eq!(call(&state, None, "GET", path, None).await.0, StatusCode::UNAUTHORIZED);
        }
        let body = json!({ "tags": ["Chill"], "looking_for_party": true, "region": "EU" });
        let (status, value) = call(&state, Some(&alice), "PUT", "/api/v1/social/profile", Some(body)).await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(value["profile"]["tags"], json!(["Chill"]));
        assert_eq!(value["catalog"]["native_28_01_complete"], false);
        let (_, value) = call(&state, Some(&bob), "GET", "/api/v1/social/profile", None).await;
        assert_eq!(value["profile"]["looking_for_party"], false);
        assert_eq!(value["profile"]["tags"], json!([]));
        let invalid = json!({ "tags": ["Unknown"], "looking_for_party": true, "region": "EU" });
        assert_eq!(call(&state, Some(&alice), "PUT", "/api/v1/social/profile", Some(invalid)).await.0, StatusCode::BAD_REQUEST);
        let forged = json!({ "account_id": bob.id, "tags": [], "looking_for_party": false, "region": null });
        assert_eq!(call(&state, Some(&alice), "PUT", "/api/v1/social/profile", Some(forged)).await.0, StatusCode::UNPROCESSABLE_ENTITY);
        assert_eq!(read(&state.db, alice.id).unwrap().tags, ["Chill"]);
    }
}
