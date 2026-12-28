use crate::{api::problem, auth::{AppState, Response}, db::{self, Account, Db}};
use axum::{extract::State, http::{HeaderMap, StatusCode}, response::IntoResponse, routing::get, Json, Router};
use rusqlite::{params, Connection, OptionalExtension};
use serde::Deserialize;
use serde_json::{json, Value};

type PartyResult<T> = Result<T, (StatusCode, String)>;

fn database(error: rusqlite::Error) -> (StatusCode, String) {
    (StatusCode::INTERNAL_SERVER_ERROR, format!("Party storage is unavailable: {error}"))
}

fn prepare(connection: &Connection) -> PartyResult<()> {
    connection.execute_batch("CREATE TABLE IF NOT EXISTS web_parties (
        id TEXT PRIMARY KEY, owner INTEGER NOT NULL REFERENCES accounts(id), updated_at INTEGER NOT NULL);
        CREATE TABLE IF NOT EXISTS web_party_members (
        account_id INTEGER PRIMARY KEY REFERENCES accounts(id) ON DELETE CASCADE,
        party_id TEXT NOT NULL REFERENCES web_parties(id) ON DELETE CASCADE,
        joined_at INTEGER NOT NULL, ready INTEGER NOT NULL DEFAULT 0,
        emote_pose INTEGER NOT NULL DEFAULT 0, emote_at INTEGER NOT NULL DEFAULT 0);
        CREATE INDEX IF NOT EXISTS web_party_members_party ON web_party_members(party_id);
        CREATE TABLE IF NOT EXISTS web_party_invites (
        party_id TEXT NOT NULL REFERENCES web_parties(id) ON DELETE CASCADE,
        target INTEGER NOT NULL REFERENCES accounts(id) ON DELETE CASCADE,
        expires_at INTEGER NOT NULL, PRIMARY KEY(party_id, target));
        CREATE TABLE IF NOT EXISTS web_party_settings (
        party_id TEXT PRIMARY KEY REFERENCES web_parties(id) ON DELETE CASCADE,
        mode TEXT NOT NULL DEFAULT 'duo', fill INTEGER NOT NULL DEFAULT 0);
        CREATE TABLE IF NOT EXISTS web_party_build (
        party_id TEXT PRIMARY KEY REFERENCES web_parties(id) ON DELETE CASCADE,
        build TEXT NOT NULL, zero_build INTEGER NOT NULL);
        INSERT OR IGNORE INTO web_party_settings(party_id) SELECT id FROM web_parties;").map_err(database)
}

fn refresh_members(connection: &Connection, account: Option<i64>) -> PartyResult<()> {
    let transaction = connection.unchecked_transaction().map_err(database)?;
    let connection = &transaction;
    connection.execute_batch("CREATE TABLE IF NOT EXISTS web_party_activity (
        account_id INTEGER PRIMARY KEY REFERENCES web_party_members(account_id) ON DELETE CASCADE,
        seen_at INTEGER NOT NULL);").map_err(database)?;
    let now = db::now();
    connection.execute("INSERT OR IGNORE INTO web_party_activity(account_id,seen_at) SELECT account_id,?1 FROM web_party_members", [now]).map_err(database)?;
    let mut query = connection.prepare("SELECT DISTINCT m.party_id FROM web_party_members m JOIN web_party_activity a ON a.account_id=m.account_id WHERE a.seen_at<?1").map_err(database)?;
    let expired = query.query_map([now - 90], |row| row.get::<_, String>(0)).map_err(database)?.collect::<Result<Vec<_>, _>>().map_err(database)?;
    drop(query);
    connection.execute("DELETE FROM web_party_members WHERE account_id IN (SELECT account_id FROM web_party_activity WHERE seen_at<?1)", [now - 90]).map_err(database)?;
    for party in expired {
        let next: Option<i64> = connection.query_row("SELECT account_id FROM web_party_members WHERE party_id=?1 ORDER BY joined_at,account_id LIMIT 1", [&party], |row| row.get(0)).optional().map_err(database)?;
        if let Some(next) = next {
            connection.execute("UPDATE web_parties SET owner=CASE WHEN owner IN (SELECT account_id FROM web_party_members WHERE party_id=?1) THEN owner ELSE ?2 END,updated_at=?3 WHERE id=?1", params![party, next, now]).map_err(database)?;
            connection.execute("UPDATE web_party_members SET ready=0 WHERE party_id=?1", [&party]).map_err(database)?;
        } else {
            connection.execute("DELETE FROM web_parties WHERE id=?1", [&party]).map_err(database)?;
        }
    }
    if let Some(account) = account {
        connection.execute("UPDATE web_party_activity SET seen_at=?1 WHERE account_id=?2", params![now, account]).map_err(database)?;
    }
    transaction.commit().map_err(database)
}

fn current(connection: &Connection, account: i64) -> PartyResult<Option<String>> {
    connection.query_row("SELECT party_id FROM web_party_members WHERE account_id=?1", [account], |row| row.get(0)).optional().map_err(database)
}

fn now_ms() -> i64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|time| time.as_millis().min(i64::MAX as u128) as i64).unwrap_or(0)
}

fn require_party(connection: &Connection, account: i64) -> PartyResult<String> {
    current(connection, account)?.ok_or((StatusCode::CONFLICT, "Create or join a party first.".into()))
}

fn require_owner(connection: &Connection, party: &str, account: i64) -> PartyResult<()> {
    let owner: i64 = connection.query_row("SELECT owner FROM web_parties WHERE id=?1", [party], |row| row.get(0)).map_err(database)?;
    if owner != account { return Err((StatusCode::FORBIDDEN, "Only the party leader can do that.".into())) }
    Ok(())
}

fn create(connection: &Connection, account: i64) -> PartyResult<String> {
    if let Some(party) = current(connection, account)? { return Ok(party) }
    let id = rand::random::<[u8; 16]>().iter().map(|byte| format!("{byte:02x}")).collect::<String>();
    connection.execute("INSERT INTO web_parties(id,owner,updated_at) VALUES(?1,?2,?3)", params![id, account, db::now()]).map_err(database)?;
    connection.execute("INSERT INTO web_party_members(account_id,party_id,joined_at) VALUES(?1,?2,?3)", params![account, id, now_ms()]).map_err(database)?;
    connection.execute("INSERT INTO web_party_settings(party_id) VALUES(?1)", [&id]).map_err(database)?;
    Ok(id)
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Action {
    pub action: String,
    pub target: Option<String>,
    pub party_id: Option<String>,
    pub ready: Option<bool>,
    pub pose: Option<u8>,
    pub mode: Option<crate::protocol::MatchMode>,
    pub fill: Option<bool>,
    pub build: Option<String>,
    pub zero_build: Option<bool>,
}

fn settings(connection: &Connection, party: &str) -> PartyResult<(String, bool, String, bool)> {
    connection.query_row(
        "SELECT s.mode,s.fill,COALESCE(b.build,'1.8.1'),COALESCE(b.zero_build,0) FROM web_party_settings s
         LEFT JOIN web_party_build b ON b.party_id=s.party_id WHERE s.party_id=?1",
        [party], |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?)),
    ).map_err(database)
}

fn change(db: &Db, account: &Account, action: &Action) -> PartyResult<()> {
    let target = action.target.as_deref().map(|name| crate::friends::target(db, name).map_err(|error| (error.status, error.message))).transpose()?;
    let mut connection = db.lock().map_err(|_| (StatusCode::INTERNAL_SERVER_ERROR, "Party storage is busy.".into()))?;
    prepare(&connection)?;
    refresh_members(&connection, Some(account.id))?;
    let transaction = connection.transaction().map_err(database)?;
    transaction.execute("DELETE FROM web_party_invites WHERE expires_at<=?1", [db::now()]).map_err(database)?;
    match action.action.as_str() {
        "create" => { create(&transaction, account.id)?; }
        "invite" => {
            let other = target.ok_or((StatusCode::BAD_REQUEST, "Choose a friend to invite.".into()))?;
            if other.id == account.id { return Err((StatusCode::BAD_REQUEST, "You cannot invite yourself.".into())) }
            let accepted: bool = transaction.query_row("SELECT EXISTS(SELECT 1 FROM friendships WHERE first_id=?1 AND second_id=?2 AND accepted=1)", params![account.id.min(other.id), account.id.max(other.id)], |row| row.get(0)).map_err(database)?;
            if !accepted { return Err((StatusCode::FORBIDDEN, "Accept the friend request before inviting this player.".into())) }
            let party = create(&transaction, account.id)?;
            require_owner(&transaction, &party, account.id)?;
            let count: i64 = transaction.query_row("SELECT COUNT(*) FROM web_party_members WHERE party_id=?1", [&party], |row| row.get(0)).map_err(database)?;
            if count >= 4 { return Err((StatusCode::CONFLICT, "The party is full.".into())) }
            if current(&transaction, other.id)?.as_deref() == Some(&party) { return Err((StatusCode::CONFLICT, "This player is already in your party.".into())) }
            transaction.execute("INSERT INTO web_party_invites(party_id,target,expires_at) VALUES(?1,?2,?3) ON CONFLICT(party_id,target) DO UPDATE SET expires_at=excluded.expires_at", params![party, other.id, db::now() + 300]).map_err(database)?;
        }
        "accept" | "decline" => {
            let party = action.party_id.as_deref().filter(|id| id.len() == 32 && id.bytes().all(|byte| byte.is_ascii_hexdigit())).ok_or((StatusCode::BAD_REQUEST, "Choose a valid party invitation.".into()))?;
            let invited: bool = transaction.query_row("SELECT EXISTS(SELECT 1 FROM web_party_invites WHERE party_id=?1 AND target=?2 AND expires_at>?3)", params![party, account.id, db::now()], |row| row.get(0)).map_err(database)?;
            if !invited { return Err((StatusCode::NOT_FOUND, "That party invitation has expired or is unavailable.".into())) }
            if action.action == "accept" {
                if current(&transaction, account.id)?.is_some() { return Err((StatusCode::CONFLICT, "Leave your current party before accepting another invitation.".into())) }
                let count: i64 = transaction.query_row("SELECT COUNT(*) FROM web_party_members WHERE party_id=?1", [party], |row| row.get(0)).map_err(database)?;
                if count >= 4 { return Err((StatusCode::CONFLICT, "The party is full.".into())) }
                transaction.execute("INSERT INTO web_party_members(account_id,party_id,joined_at) VALUES(?1,?2,?3)", params![account.id, party, now_ms()]).map_err(database)?;
                transaction.execute("UPDATE web_party_members SET ready=0 WHERE party_id=?1", [party]).map_err(database)?;
                let party_build: String = transaction.query_row("SELECT COALESCE(build,'1.8.1') FROM web_party_build WHERE party_id=?1", [party], |row| row.get(0)).optional().map_err(database)?.unwrap_or_else(|| "1.8.1".into());
                transaction.execute(
                    "UPDATE web_party_settings SET mode=CASE
                        WHEN ?1>3 THEN 'squad'
                        WHEN ?1=3 AND mode IN ('solo','duo') THEN CASE WHEN ?3='28.01' THEN 'trio' ELSE 'squad' END
                        WHEN ?1=2 AND mode='solo' THEN 'duo'
                        ELSE mode
                    END WHERE party_id=?2",
                    params![count + 1, party, party_build],
                ).map_err(database)?;
                transaction.execute("DELETE FROM web_party_invites WHERE target=?1", [account.id]).map_err(database)?;
            } else {
                transaction.execute("DELETE FROM web_party_invites WHERE party_id=?1 AND target=?2", params![party, account.id]).map_err(database)?;
            }
        }
        "leave" | "kick" => {
            let party = require_party(&transaction, account.id)?;
            let removed = if action.action == "kick" {
                require_owner(&transaction, &party, account.id)?;
                let target = target.ok_or((StatusCode::BAD_REQUEST, "Choose a party member.".into()))?;
                if target.id == account.id { return Err((StatusCode::BAD_REQUEST, "Use Leave party to leave.".into())) }
                if current(&transaction, target.id)?.as_deref() != Some(&party) { return Err((StatusCode::NOT_FOUND, "That player is not in your party.".into())) }
                target.id
            } else { account.id };
            transaction.execute("DELETE FROM web_party_members WHERE account_id=?1", [removed]).map_err(database)?;
            let next: Option<i64> = transaction.query_row("SELECT account_id FROM web_party_members WHERE party_id=?1 ORDER BY joined_at,account_id LIMIT 1", [&party], |row| row.get(0)).optional().map_err(database)?;
            if let Some(next) = next {
                transaction.execute("UPDATE web_parties SET owner=CASE WHEN owner=?1 THEN ?2 ELSE owner END,updated_at=?3 WHERE id=?4", params![removed, next, db::now(), party]).map_err(database)?;
                transaction.execute("UPDATE web_party_members SET ready=0 WHERE party_id=?1", [&party]).map_err(database)?;
            } else {
                transaction.execute("DELETE FROM web_parties WHERE id=?1", [&party]).map_err(database)?;
            }
        }
        "settings" => {
            let party = require_party(&transaction, account.id)?;
            require_owner(&transaction, &party, account.id)?;
            let mode = action.mode.ok_or((StatusCode::BAD_REQUEST, "Choose a match type.".into()))?;
            let build = action.build.as_deref().unwrap_or("1.8.1");
            let zero_build = action.zero_build.unwrap_or(false);
            if !matches!(build, "1.8.1" | "28.01") || (zero_build && build != "28.01") {
                return Err((StatusCode::BAD_REQUEST, "Choose a supported party playlist.".into()));
            }
            let count: i64 = transaction.query_row("SELECT COUNT(*) FROM web_party_members WHERE party_id=?1", [&party], |row| row.get(0)).map_err(database)?;
            if count as usize > mode.team_size() { return Err((StatusCode::CONFLICT, "Choose a match type with room for every party member.".into())) }
            let mode = match mode {
                crate::protocol::MatchMode::Solo => "solo",
                crate::protocol::MatchMode::Duo => "duo",
                crate::protocol::MatchMode::Trio => "trio",
                crate::protocol::MatchMode::Squad => "squad",
            };
            let fill = action.fill.unwrap_or(false) && mode != "solo";
            let previous = settings(&transaction, &party)?;
            if (previous.0.as_str(), previous.1, previous.2.as_str(), previous.3) != (mode, fill, build, zero_build) {
                transaction.execute("UPDATE web_party_settings SET mode=?1,fill=?2 WHERE party_id=?3", params![mode, fill, party]).map_err(database)?;
                transaction.execute(
                    "INSERT INTO web_party_build(party_id,build,zero_build) VALUES(?1,?2,?3)
                     ON CONFLICT(party_id) DO UPDATE SET build=excluded.build,zero_build=excluded.zero_build",
                    params![party, build, zero_build],
                ).map_err(database)?;
                transaction.execute("UPDATE web_party_members SET ready=0 WHERE party_id=?1", [&party]).map_err(database)?;
            }
        }
        "ready" => {
            let party = require_party(&transaction, account.id)?;
            if action.party_id.as_ref().is_some_and(|id| id != &party) {
                return Err((StatusCode::CONFLICT, "Your party changed. Ready up again.".into()));
            }
            let ready = action.ready.ok_or((StatusCode::BAD_REQUEST, "Choose a ready state.".into()))?;
            transaction.execute("UPDATE web_party_members SET ready=?1 WHERE account_id=?2", params![ready, account.id]).map_err(database)?;
        }
        "emote" => {
            require_party(&transaction, account.id)?;
            let pose = action.pose.ok_or((StatusCode::BAD_REQUEST, "Choose an emote.".into()))?;
            if pose != 0 && crate::protocol::emote_seconds(pose).is_none() { return Err((StatusCode::BAD_REQUEST, "That emote is unavailable in this build.".into())) }
            transaction.execute("UPDATE web_party_members SET emote_pose=?1,emote_at=?2 WHERE account_id=?3", params![pose, now_ms(), account.id]).map_err(database)?;
        }
        _ => return Err((StatusCode::BAD_REQUEST, "Choose a valid party action.".into())),
    }
    transaction.commit().map_err(database)
}

fn document(db: &Db, account: i64) -> PartyResult<Value> {
    let connection = db.lock().map_err(|_| (StatusCode::INTERNAL_SERVER_ERROR, "Party storage is busy.".into()))?;
    prepare(&connection)?;
    refresh_members(&connection, Some(account))?;
    let party = current(&connection, account)?;
    let mut members = Vec::new();
    let mut owner = None;
    let mut mode = "duo".to_string();
    let mut fill = false;
    let mut build = "1.8.1".to_string();
    let mut zero_build = false;
    if let Some(id) = &party {
        (mode, fill, build, zero_build) = settings(&connection, id)?;
        owner = Some(connection.query_row("SELECT owner FROM web_parties WHERE id=?1", [id], |row| row.get::<_, i64>(0)).map_err(database)?);
        let mut query = connection.prepare("SELECT a.id,a.username,m.ready,m.emote_pose,m.emote_at FROM web_party_members m JOIN accounts a ON a.id=m.account_id WHERE m.party_id=?1 ORDER BY m.joined_at,a.id").map_err(database)?;
        let rows = query.query_map([id], |row| Ok((row.get::<_, i64>(0)?, row.get::<_, String>(1)?, row.get::<_, bool>(2)?, row.get::<_, u8>(3)?, row.get::<_, i64>(4)?))).map_err(database)?;
        for row in rows {
            let (id, name, ready, pose, at) = row.map_err(database)?;
            let active = crate::protocol::emote_seconds(pose).is_some() && !crate::protocol::emote_expired(pose, now_ms().saturating_sub(at).max(0) as f32 / 1000.0);
            members.push(json!({ "account_id": format!("{id:032x}"), "name": name, "ready": ready, "emote_pose": if active { pose } else { 0 }, "emote_at": if active { at } else { 0 } }));
        }
    }
    let mut query = connection.prepare("SELECT i.party_id,a.username,i.expires_at FROM web_party_invites i JOIN web_parties p ON p.id=i.party_id JOIN accounts a ON a.id=p.owner WHERE i.target=?1 AND i.expires_at>?2 ORDER BY i.expires_at DESC LIMIT 20").map_err(database)?;
    let invites = query.query_map(params![account, db::now()], |row| Ok(json!({ "party_id": row.get::<_, String>(0)?, "from": row.get::<_, String>(1)?, "expires_at": row.get::<_, i64>(2)? }))).map_err(database)?.collect::<Result<Vec<_>, _>>().map_err(database)?;
    drop(query);
    drop(connection);
    for member in &mut members {
        let id = i64::from_str_radix(member["account_id"].as_str().unwrap_or("0"), 16).unwrap_or(0);
        member["outfit"] = json!(crate::webmatch::party_outfit(db, id, Some(build.as_str())));
    }
    Ok(json!({ "party": party.map(|id| json!({ "id": id, "owner_id": owner.map(|id| format!("{id:032x}")), "members": members, "mode": mode, "fill": fill, "build": build, "zero_build": zero_build })), "invites": invites, "server_time_ms": now_ms() }))
}

#[derive(Clone)]
pub(crate) struct Group {
    pub id: String,
    pub size: usize,
    pub mode: crate::protocol::MatchMode,
    pub fill: bool,
    pub build: String,
    pub zero_build: bool,
}

pub(crate) fn group(db: &Db, account: i64) -> PartyResult<Option<Group>> {
    let connection = db.lock().map_err(|_| (StatusCode::INTERNAL_SERVER_ERROR, "Party storage is busy.".into()))?;
    prepare(&connection)?;
    refresh_members(&connection, Some(account))?;
    let Some(id) = current(&connection, account)? else { return Ok(None) };
    let (size, ready): (i64, i64) = connection.query_row("SELECT COUNT(*),SUM(ready) FROM web_party_members WHERE party_id=?1", [&id], |row| Ok((row.get(0)?, row.get(1)?))).map_err(database)?;
    if !(1..=4).contains(&size) { return Err((StatusCode::CONFLICT, "The party roster is invalid.".into())) }
    if size > 1 && ready != size { return Err((StatusCode::CONFLICT, "Waiting for every party member to ready up.".into())) }
    let (mode, fill, build, zero_build) = settings(&connection, &id)?;
    let mode = match mode.as_str() {
        "solo" => crate::protocol::MatchMode::Solo,
        "duo" => crate::protocol::MatchMode::Duo,
        "trio" => crate::protocol::MatchMode::Trio,
        "squad" => crate::protocol::MatchMode::Squad,
        _ => return Err((StatusCode::CONFLICT, "The party match type is invalid.".into())),
    };
    if size as usize > mode.team_size() { return Err((StatusCode::CONFLICT, "The party is too large for this match type.".into())) }
    Ok(Some(Group { id, size: size as usize, mode, fill, build, zero_build }))
}

pub fn router() -> Router<AppState> {
    Router::new().route("/api/v1/party", get(read).post(write))
}

async fn read(State(state): State<AppState>, headers: HeaderMap) -> Response {
    let account = match state.authenticate(&headers) { Ok(account) => account, Err(response) => return response };
    match document(&state.db, account.id) { Ok(value) => Json(value).into_response(), Err((status, message)) => problem(status, "party", message) }
}

async fn write(State(state): State<AppState>, headers: HeaderMap, Json(action): Json<Action>) -> Response {
    let account = match state.authenticate(&headers) { Ok(account) => account, Err(response) => return response };
    match change(&state.db, &account, &action).and_then(|_| document(&state.db, account.id)) {
        Ok(value) => Json(value).into_response(), Err((status, message)) => problem(status, "party", message),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::{Arc, Mutex};

    fn fixture() -> (tempfile::TempDir, Db, Vec<Account>) {
        let directory = tempfile::tempdir().unwrap();
        let database = Arc::new(Mutex::new(db::open(&directory.path().join("party.db")).unwrap()));
        let accounts = ["Alice", "Bobby", "Cora", "Dana", "Elena"].map(|name| db::create_account(&database, name, "test-hash", false).unwrap()).to_vec();
        for friend in &accounts[1..] {
            database.lock().unwrap().execute("INSERT INTO friendships(first_id,second_id,requested_by,accepted,created_at) VALUES(?1,?2,?1,1,?3)", params![accounts[0].id, friend.id, db::now()]).unwrap();
        }
        (directory, database, accounts)
    }

    fn act(database: &Db, account: &Account, value: Value) -> PartyResult<()> {
        change(database, account, &serde_json::from_value(value).unwrap())
    }

    #[test]
    fn parties_require_an_invitation_and_do_not_leak_other_rosters() {
        let (_directory, db, accounts) = fixture();
        act(&db, &accounts[0], json!({"action":"invite", "target":"Bobby"})).unwrap();
        let alice = document(&db, accounts[0].id).unwrap();
        let party = alice["party"]["id"].as_str().unwrap();
        assert!(document(&db, accounts[2].id).unwrap()["party"].is_null());
        assert_eq!(document(&db, accounts[2].id).unwrap()["invites"].as_array().unwrap().len(), 0);
        assert_eq!(act(&db, &accounts[2], json!({"action":"accept", "party_id":party})).unwrap_err().0, StatusCode::NOT_FOUND);
        act(&db, &accounts[1], json!({"action":"accept", "party_id":party})).unwrap();
        assert_eq!(document(&db, accounts[1].id).unwrap()["party"]["members"].as_array().unwrap().len(), 2);
        assert_eq!(act(&db, &accounts[1], json!({"action":"kick", "target":"Alice"})).unwrap_err().0, StatusCode::FORBIDDEN);
        assert_eq!(act(&db, &accounts[1], json!({"action":"invite", "target":"Cora"})).unwrap_err().0, StatusCode::FORBIDDEN);
    }

    #[test]
    fn capacity_is_checked_on_accept_and_leaving_transfers_leadership() {
        let (_directory, db, accounts) = fixture();
        for account in &accounts[1..] { act(&db, &accounts[0], json!({"action":"invite", "target":account.username})).unwrap(); }
        let party = document(&db, accounts[0].id).unwrap()["party"]["id"].as_str().unwrap().to_string();
        for account in &accounts[1..4] { act(&db, account, json!({"action":"accept", "party_id":party})).unwrap(); }
        assert_eq!(act(&db, &accounts[4], json!({"action":"accept", "party_id":party})).unwrap_err().0, StatusCode::CONFLICT);
        act(&db, &accounts[0], json!({"action":"leave"})).unwrap();
        let after = document(&db, accounts[1].id).unwrap();
        assert_eq!(after["party"]["owner_id"], format!("{:032x}", accounts[1].id));
        assert!(document(&db, accounts[0].id).unwrap()["party"].is_null());
        act(&db, &accounts[1], json!({"action":"kick", "target":"Cora"})).unwrap();
        assert!(document(&db, accounts[2].id).unwrap()["party"].is_null());
        act(&db, &accounts[1], json!({"action":"leave"})).unwrap();
        act(&db, &accounts[3], json!({"action":"leave"})).unwrap();
        assert_eq!(db.lock().unwrap().query_row("SELECT COUNT(*) FROM web_parties", [], |row| row.get::<_, i64>(0)).unwrap(), 0);
    }

    #[test]
    fn expired_invites_and_invalid_emotes_are_rejected_and_ready_is_account_specific() {
        let (_directory, db, accounts) = fixture();
        act(&db, &accounts[0], json!({"action":"invite", "target":"Bobby"})).unwrap();
        let party = document(&db, accounts[0].id).unwrap()["party"]["id"].as_str().unwrap().to_string();
        db.lock().unwrap().execute("UPDATE web_party_invites SET expires_at=0", []).unwrap();
        assert!(act(&db, &accounts[1], json!({"action":"accept", "party_id":party})).is_err());
        act(&db, &accounts[0], json!({"action":"ready", "ready":true})).unwrap();
        assert_eq!(document(&db, accounts[0].id).unwrap()["party"]["members"][0]["ready"], true);
        assert_eq!(act(&db, &accounts[0], json!({"action":"emote", "pose":255})).unwrap_err().0, StatusCode::BAD_REQUEST);
        act(&db, &accounts[0], json!({"action":"emote", "pose":crate::protocol::PONY_POSE})).unwrap();
        assert_eq!(document(&db, accounts[0].id).unwrap()["party"]["members"][0]["emote_pose"], crate::protocol::PONY_POSE);
        db.lock().unwrap().execute("UPDATE web_party_members SET emote_at=0", []).unwrap();
        assert_eq!(document(&db, accounts[0].id).unwrap()["party"]["members"][0]["emote_pose"], 0);
        act(&db, &accounts[0], json!({"action":"emote", "pose":crate::protocol::HOPPINDIH_POSE})).unwrap();
        db.lock().unwrap().execute("UPDATE web_party_members SET emote_at=emote_at-4000", []).unwrap();
        assert_eq!(document(&db, accounts[0].id).unwrap()["party"]["members"][0]["emote_pose"], crate::protocol::HOPPINDIH_POSE);
        db.lock().unwrap().execute("UPDATE web_party_members SET emote_at=emote_at-10000", []).unwrap();
        assert_eq!(document(&db, accounts[0].id).unwrap()["party"]["members"][0]["emote_pose"], 0);
        act(&db, &accounts[0], json!({"action":"emote", "pose":0})).unwrap();
        assert_eq!(document(&db, accounts[0].id).unwrap()["party"]["members"][0]["emote_pose"], 0);
    }

    #[test]
    fn party_queue_requires_every_member_and_uses_leader_match_settings() {
        let (_directory, db, accounts) = fixture();
        act(&db, &accounts[0], json!({"action":"invite", "target":"Bobby"})).unwrap();
        let party = document(&db, accounts[0].id).unwrap()["party"]["id"].as_str().unwrap().to_string();
        act(&db, &accounts[1], json!({"action":"accept", "party_id":party})).unwrap();
        assert!(group(&db, accounts[0].id).is_err());
        act(&db, &accounts[0], json!({"action":"ready", "ready":true})).unwrap();
        assert!(group(&db, accounts[0].id).is_err());
        act(&db, &accounts[1], json!({"action":"ready", "ready":true})).unwrap();
        let queued = group(&db, accounts[1].id).unwrap().unwrap();
        assert_eq!(queued.id, party);
        assert_eq!(queued.size, 2);
        assert_eq!(queued.mode, crate::protocol::MatchMode::Duo);
        assert!(!queued.fill);
        assert_eq!(queued.build, "1.8.1");
        assert!(!queued.zero_build);
        assert_eq!(act(&db, &accounts[1], json!({"action":"settings", "mode":"squad", "fill":true})).unwrap_err().0, StatusCode::FORBIDDEN);
        assert!(act(&db, &accounts[0], json!({"action":"settings", "mode":"solo"})).is_err());
        act(&db, &accounts[0], json!({"action":"settings", "mode":"squad", "fill":true})).unwrap();
        assert!(group(&db, accounts[0].id).is_err());
        let state = document(&db, accounts[0].id).unwrap();
        assert_eq!(state["party"]["mode"], "squad");
        assert_eq!(state["party"]["fill"], true);
        assert!(state["party"]["members"].as_array().unwrap().iter().all(|member| member["ready"] == false));
    }

    #[test]
    fn winterfest_party_settings_keep_both_players_in_the_same_build_and_variant() {
        let (_directory, db, accounts) = fixture();
        act(&db, &accounts[0], json!({"action":"invite", "target":"Bobby"})).unwrap();
        let state = document(&db, accounts[0].id).unwrap();
        let party = state["party"]["id"].as_str().unwrap();
        act(&db, &accounts[1], json!({"action":"accept", "party_id":party})).unwrap();
        let playlist = json!({"action":"settings", "mode":"duo", "build":"28.01", "fill":false, "zero_build":true});
        act(&db, &accounts[0], playlist.clone()).unwrap();
        for account in &accounts[..2] {
            act(&db, account, json!({"action":"ready", "ready":true, "party_id":party})).unwrap();
        }
        act(&db, &accounts[0], playlist).unwrap();
        for account in &accounts[..2] {
            let queued = group(&db, account.id).unwrap().unwrap();
            assert_eq!(queued.build, "28.01");
            assert!(queued.zero_build);
            assert_eq!(queued.mode, crate::protocol::MatchMode::Duo);
        }
        assert!(act(&db, &accounts[1], json!({"action":"ready", "ready":false, "party_id":"another-party"})).is_err());
        assert!(group(&db, accounts[0].id).unwrap().is_some());
        act(&db, &accounts[0], json!({"action":"settings", "mode":"duo"})).unwrap();
        assert!(group(&db, accounts[0].id).is_err());
        let state = document(&db, accounts[1].id).unwrap();
        assert_eq!(state["party"]["build"], "1.8.1");
        assert_eq!(state["party"]["zero_build"], false);

        // A 3-player 28.01 party upgrades Duo to Trio on 3rd member join and preserves Trio ready-up.
        act(&db, &accounts[0], json!({"action":"settings", "mode":"duo", "build":"28.01", "fill":true, "zero_build":true})).unwrap();
        act(&db, &accounts[0], json!({"action":"invite", "target":"Cora"})).unwrap();
        act(&db, &accounts[2], json!({"action":"accept", "party_id":party})).unwrap();
        let state = document(&db, accounts[0].id).unwrap();
        assert_eq!(state["party"]["mode"], "trio");
        for account in &accounts[..3] {
            act(&db, account, json!({"action":"ready", "ready":true, "party_id":party})).unwrap();
        }
        let trio = group(&db, accounts[2].id).unwrap().unwrap();
        assert_eq!((trio.size, trio.mode, trio.build.as_str(), trio.zero_build, trio.fill), (3, crate::protocol::MatchMode::Trio, "28.01", true, true));
    }

    #[test]
    fn disconnected_leader_expires_and_remaining_member_keeps_the_party() {
        let (_directory, db, accounts) = fixture();
        act(&db, &accounts[0], json!({"action":"invite", "target":"Bobby"})).unwrap();
        let party = document(&db, accounts[0].id).unwrap()["party"]["id"].as_str().unwrap().to_owned();
        act(&db, &accounts[1], json!({"action":"accept", "party_id":party})).unwrap();
        document(&db, accounts[1].id).unwrap();
        act(&db, &accounts[1], json!({"action":"ready", "ready":true})).unwrap();
        db.lock().unwrap().execute("UPDATE web_party_activity SET seen_at=?1 WHERE account_id=?2", params![db::now() - 91, accounts[0].id]).unwrap();
        let state = document(&db, accounts[1].id).unwrap();
        assert_eq!(state["party"]["id"], party);
        assert_eq!(state["party"]["owner_id"], format!("{:032x}", accounts[1].id));
        assert_eq!(state["party"]["members"].as_array().unwrap().len(), 1);
        assert_eq!(state["party"]["members"][0]["name"], "Bobby");
        assert_eq!(state["party"]["members"][0]["ready"], false);
        assert!(document(&db, accounts[0].id).unwrap()["party"].is_null());
    }

    #[test]
    fn temporary_disconnect_keeps_members_and_fully_expired_party_is_removed() {
        let (_directory, db, accounts) = fixture();
        act(&db, &accounts[0], json!({"action":"invite", "target":"Bobby"})).unwrap();
        let party = document(&db, accounts[0].id).unwrap()["party"]["id"].as_str().unwrap().to_owned();
        db.lock().unwrap().execute("UPDATE web_party_activity SET seen_at=?1", [db::now() - 30]).unwrap();
        assert_eq!(document(&db, accounts[0].id).unwrap()["party"]["id"], party);
        db.lock().unwrap().execute("UPDATE web_party_activity SET seen_at=?1", [db::now() - 91]).unwrap();
        assert!(document(&db, accounts[0].id).unwrap()["party"].is_null());
        assert!(document(&db, accounts[1].id).unwrap()["invites"].as_array().unwrap().is_empty());
        let connection = db.lock().unwrap();
        assert_eq!(connection.query_row("SELECT COUNT(*) FROM web_parties", [], |row| row.get::<_, i64>(0)).unwrap(), 0);
        assert_eq!(connection.query_row("SELECT COUNT(*) FROM web_party_activity", [], |row| row.get::<_, i64>(0)).unwrap(), 0);
    }

}
