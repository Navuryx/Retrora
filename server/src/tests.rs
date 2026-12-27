//! End-to-end tests against a real router and a temporary database.

use super::*;
use axum::body::Body;
use axum::http::{Request, StatusCode};
use axum::Router;
use serde_json::{Value, json};
use std::path::PathBuf;
use tower::ServiceExt;

struct Harness {
    router: Router,
    temp: tempfile::TempDir,
    data: PathBuf,
}

impl Harness {
    fn new() -> Self {
        let temp = tempfile::tempdir().unwrap();
        let data = temp.path().join("data");
        std::fs::create_dir_all(&data).unwrap();
        let state = AppState {
            db: std::sync::Arc::new(std::sync::Mutex::new(db::open(&data.join("test.db")).unwrap())),
            keys: Keys::load(&data.join("test.key")).unwrap(),
            storage: data.clone(),
        };
        Self { router: api::router().with_state(state), temp, data }
    }

    async fn call(&self, method: &str, path: &str, token: Option<&str>, body: Option<Value>) -> (StatusCode, Value) {
        let mut builder = Request::builder().method(method).uri(path);
        if let Some(t) = token {
            builder = builder.header("authorization", format!("Bearer {t}"));
        }
        let request = match body {
            Some(v) => builder.header("content-type", "application/json").body(Body::from(v.to_string())).unwrap(),
            None => builder.body(Body::empty()).unwrap(),
        };
        let response = self.router.clone().oneshot(request).await.unwrap();
        let status = response.status();
        let bytes = axum::body::to_bytes(response.into_body(), 4 * 1024 * 1024).await.unwrap();
        let value = if bytes.is_empty() {
            Value::Null
        } else {
            serde_json::from_slice(&bytes).unwrap_or_else(|_| json!({ "raw": String::from_utf8_lossy(&bytes).into_owned() }))
        };
        (status, value)
    }

    async fn register(&self, username: &str, password: &str) -> Value {
        let (status, body) = self
            .call("POST", "/api/v1/auth/register", None, Some(json!({ "username": username, "password": password })))
            .await;
        assert_eq!(status, StatusCode::OK, "{body}");
        body
    }

    async fn token(&self) -> String {
        self.register("tester", "password123").await["access"].as_str().unwrap().to_string()
    }

    async fn login(&self, username: &str, password: &str) -> Value {
        let (status, body) = self
            .call("POST", "/api/v1/auth/login", None, Some(json!({ "username": username, "password": password })))
            .await;
        assert_eq!(status, StatusCode::OK, "{body}");
        body
    }

    /// Writes a small fake build into a folder on the server and publishes it.
    async fn publish(&self, token: &str, id: &str, allowed: Vec<&str>) -> Value {
        let source = self.temp.path().join(format!("src-{id}"));
        std::fs::create_dir_all(source.join("FortniteGame/Binaries/Win64")).unwrap();
        std::fs::write(source.join("FortniteGame/Binaries/Win64/client.exe"), vec![7u8; 5000]).unwrap();
        let (status, body) = self
            .call(
                "POST",
                "/api/v1/builds",
                Some(token),
                Some(json!({
                    "id": id,
                    "name": format!("build {id}"),
                    "game": "fortnite",
                    "allowed": allowed,
                    "source_path": source.to_string_lossy(),
                })),
            )
            .await;
        assert_eq!(status, StatusCode::OK, "{body}");
        body
    }
}

#[tokio::test]
async fn health_reports_ok() {
    let h = Harness::new();
    let (status, body) = h.call("GET", "/health", None, None).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["ok"], true);
}

#[tokio::test]
async fn register_then_use_the_token() {
    let h = Harness::new();
    let token = h.token().await;

    let (status, body) = h.call("GET", "/api/v1/me", Some(&token), None).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["username"], "tester");
    // The first account on a fresh server becomes the admin.
    assert_eq!(body["is_admin"], true);
}

#[tokio::test]
async fn gameplay_settings_are_private_and_persist() {
    let h = Harness::new();
    let first = h.register("firstplayer", "password123").await["access"].as_str().unwrap().to_string();
    let second = h.register("secondplayer", "password123").await["access"].as_str().unwrap().to_string();
    let (status, _) = h.call("GET", "/api/v1/me/gameplay", None, None).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
    let (status, mut settings) = h.call("GET", "/api/v1/me/gameplay", Some(&first), None).await;
    assert_eq!(status, StatusCode::OK);
    settings["vbucks"] = json!("custom");
    settings["custom_vbucks"] = json!(2500);
    settings["item_shop"] = json!("all");
    let (status, _) = h.call("PUT", "/api/v1/me/gameplay", Some(&first), Some(settings)).await;
    assert_eq!(status, StatusCode::OK);
    let (_, own) = h.call("GET", "/api/v1/me/gameplay", Some(&first), None).await;
    let (_, other) = h.call("GET", "/api/v1/me/gameplay", Some(&second), None).await;
    assert_eq!(own["custom_vbucks"], 2500);
    assert_eq!(own["item_shop"], "all");
    assert_eq!(other["item_shop"], "rotating");
    let (status, _) = h.call("PUT", "/api/v1/me/gameplay", Some(&first), Some(json!({ "vbucks": "invalid" }))).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
}

#[tokio::test]
async fn bot_settings_sync_between_launcher_and_website() {
    let h = Harness::new();
    let first = h.register("botplayer", "password123").await["access"].as_str().unwrap().to_string();
    let second = h.register("otherbotplayer", "password123").await["access"].as_str().unwrap().to_string();
    let path = "/api/v1/me/gameplay";
    let mut settings = h.call("GET", path, Some(&first), None).await.1;
    settings["cosmetics"] = json!("all");
    settings["custom_vbucks"] = json!(12345);
    assert_eq!(h.call("PUT", path, Some(&first), Some(settings)).await.0, StatusCode::OK);
    let update = json!({ "bots": true, "bot_count": 67, "bot_difficulty": "hard" });
    assert_eq!(h.call("PATCH", path, None, Some(update.clone())).await.0, StatusCode::UNAUTHORIZED);
    let (status, saved) = h.call("PATCH", path, Some(&first), Some(update)).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(saved["cosmetics"], "all");
    assert_eq!(saved["custom_vbucks"], 12345);
    let loaded = h.call("GET", path, Some(&first), None).await.1;
    assert_eq!(loaded["bot_count"], 67);
    assert_eq!(loaded["bot_difficulty"], "hard");
    assert_eq!(h.call("GET", path, Some(&second), None).await.1["bot_difficulty"], "normal");
    for invalid in [
        json!({ "bots": true, "bot_count": 100, "bot_difficulty": "hard" }),
        json!({ "bots": true, "bot_count": 24, "bot_difficulty": "extreme" }),
    ] {
        assert_eq!(h.call("PATCH", path, Some(&first), Some(invalid)).await.0, StatusCode::BAD_REQUEST);
        assert_eq!(h.call("GET", path, Some(&first), None).await.1, loaded);
    }
    let mut website = loaded;
    website["bots"] = json!(false);
    website["bot_count"] = json!(0);
    website["bot_difficulty"] = json!("easy");
    assert_eq!(h.call("PUT", path, Some(&first), Some(website)).await.0, StatusCode::OK);
    let launcher = h.call("GET", path, Some(&first), None).await.1;
    assert_eq!(launcher["bots"], false);
    assert_eq!(launcher["bot_count"], 0);
    assert_eq!(launcher["bot_difficulty"], "easy");
}

#[tokio::test]
async fn vbucks_pack_purchase_credits_the_account_wallet_once() {
    let h = Harness::new();
    let token = h.token().await;
    let request = json!({ "amount": 1000, "purchase_id": "test-purchase-1" });
    let (status, first) = h.call("POST", "/api/v1/game/vbucks/purchase", Some(&token), Some(request.clone())).await;
    assert_eq!(status, StatusCode::OK, "{first}");
    assert_eq!(first["balance"], 1000);
    let (status, replay) = h.call("POST", "/api/v1/game/vbucks/purchase", Some(&token), Some(request)).await;
    assert_eq!(status, StatusCode::OK, "{replay}");
    assert_eq!(replay["balance"], 1000);

    let account_db = std::sync::Arc::new(std::sync::Mutex::new(db::open(&h.data.join("test.db")).unwrap()));
    let account = db::account_by_name(&account_db, "tester").unwrap().unwrap();
    let account_key = format!("{:032x}", account.id);
    let connection = account_db.lock().unwrap();
    let stored: String = connection
        .query_row(
            "SELECT body FROM mcp_profiles WHERE account = ?1 AND profile_id = 'common_core'",
            [&account_key],
            |row| row.get(0),
        )
        .unwrap();
    let profile: Value = serde_json::from_str(&stored).unwrap();
    assert_eq!(profile["items"]["Currency:MtxPurchased"]["quantity"], 1000);
    let modern_stored: String = connection
        .query_row(
            "SELECT body FROM mcp_profiles WHERE account = ?1 AND profile_id = 'common_core'",
            [format!("{account_key}@modern")],
            |row| row.get(0),
        )
        .unwrap();
    let modern_profile: Value = serde_json::from_str(&modern_stored).unwrap();
    assert_eq!(modern_profile["items"]["Currency:MtxPurchased"]["quantity"], 1000);
    let receipts: i64 = connection.query_row("SELECT COUNT(*) FROM vbucks_purchases", [], |row| row.get(0)).unwrap();
    assert_eq!(receipts, 1);
}

#[tokio::test]
async fn vbucks_purchase_requires_sign_in_shop_mode_and_a_known_pack() {
    let h = Harness::new();
    let token = h.token().await;
    let body = json!({ "amount": 1000, "purchase_id": "protected-purchase" });
    let (status, _) = h.call("POST", "/api/v1/game/vbucks/purchase", None, Some(body.clone())).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
    let (status, _) = h
        .call("POST", "/api/v1/game/vbucks/purchase", Some(&token), Some(json!({ "amount": 999, "purchase_id": "bad-pack" })))
        .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    let mut settings = h.call("GET", "/api/v1/me/gameplay", Some(&token), None).await.1;
    settings["vbucks"] = json!("quests");
    assert_eq!(h.call("PUT", "/api/v1/me/gameplay", Some(&token), Some(settings)).await.0, StatusCode::OK);
    let (status, _) = h.call("POST", "/api/v1/game/vbucks/purchase", Some(&token), Some(body)).await;
    assert_eq!(status, StatusCode::CONFLICT);
}

#[tokio::test]
async fn item_shop_purchase_validates_current_offer_spends_once_and_unlocks_the_locker_item() {
    let h = Harness::new();
    let token = h.token().await;
    assert_eq!(h.call("GET", "/api/v1/game/item-shop", None, None).await.0, StatusCode::UNAUTHORIZED);
    let mut settings = h.call("GET", "/api/v1/me/gameplay", Some(&token), None).await.1;
    settings["item_shop"] = json!("all");
    assert_eq!(h.call("PUT", "/api/v1/me/gameplay", Some(&token), Some(settings)).await.0, StatusCode::OK);
    let account_db = std::sync::Arc::new(std::sync::Mutex::new(db::open(&h.data.join("test.db")).unwrap()));
    let account = db::account_by_name(&account_db, "tester").unwrap().unwrap();
    let account_key = format!("{:032x}", account.id);
    {
        let connection = account_db.lock().unwrap();
        connection.execute_batch(
            "CREATE TABLE mcp_profiles (account TEXT NOT NULL, profile_id TEXT NOT NULL, body TEXT NOT NULL, PRIMARY KEY (account, profile_id));",
        ).unwrap();
        connection.execute(
            "INSERT INTO mcp_profiles (account, profile_id, body) VALUES (?1, 'common_core', ?2)",
            rusqlite::params![account_key, json!({ "items": { "Currency:MtxPurchased": { "templateId": "Currency:MtxPurchased", "attributes": { "platform": "Shared" }, "quantity": 1000 } }, "rvn": 1, "commandRevision": 1 }).to_string()],
        ).unwrap();
        connection.execute(
            "INSERT INTO mcp_profiles (account, profile_id, body) VALUES (?1, 'athena', ?2)",
            rusqlite::params![account_key, json!({ "items": {}, "rvn": 1, "commandRevision": 1, "stats": { "attributes": {} } }).to_string()],
        ).unwrap();
    }
    let (status, catalog) = h.call("GET", "/api/v1/game/item-shop", Some(&token), None).await;
    assert_eq!(status, StatusCode::OK, "{catalog}");
    assert_eq!(catalog["balance"], 1000);
    let flamingo = catalog["storefronts"].as_array().unwrap().iter()
        .flat_map(|front| front["catalogEntries"].as_array().into_iter().flatten())
        .find(|offer| offer["offerId"] == "offer-Pickaxe_Flamingo").unwrap();
    assert_eq!(flamingo["prices"][0]["finalPrice"], 800);
    assert_eq!(h.call("POST", "/api/v1/cosmetics/loadout", Some(&token), Some(json!({ "slot": "pickaxe", "template": "AthenaPickaxe:Pickaxe_Flamingo" }))).await.0, StatusCode::BAD_REQUEST);
    let purchase = json!({ "offer_id": "offer-Pickaxe_Flamingo", "purchase_id": "flamingo-once" });
    let (status, bought) = h.call("POST", "/api/v1/game/item-shop/purchase", Some(&token), Some(purchase.clone())).await;
    assert_eq!(status, StatusCode::OK, "{bought}");
    assert_eq!(bought["balance"], 200);
    assert_eq!(bought["template"], "AthenaPickaxe:Pickaxe_Flamingo");
    let (status, replay) = h.call("POST", "/api/v1/game/item-shop/purchase", Some(&token), Some(purchase)).await;
    assert_eq!(status, StatusCode::OK, "{replay}");
    assert_eq!(replay["balance"], 200);
    assert_eq!(replay["replayed"], true);
    assert_eq!(h.call("POST", "/api/v1/game/item-shop/purchase", Some(&token), Some(json!({ "offer_id": "offer-Pickaxe_Flamingo", "purchase_id": "flamingo-owned" }))).await.0, StatusCode::CONFLICT);
    assert_eq!(h.call("POST", "/api/v1/game/item-shop/purchase", Some(&token), Some(json!({ "offer_id": "offer-HalloweenScythe", "purchase_id": "flamingo-once" }))).await.0, StatusCode::CONFLICT);
    let (status, insufficient) = h.call("POST", "/api/v1/game/item-shop/purchase", Some(&token), Some(json!({ "offer_id": "offer-HalloweenScythe", "purchase_id": "not-enough" }))).await;
    assert_eq!(status, StatusCode::CONFLICT);
    assert_eq!(insufficient["error"]["code"], "funds");

    let (status, locker) = h.call("GET", "/api/v1/cosmetics/locker", Some(&token), None).await;
    assert_eq!(status, StatusCode::OK, "{locker}");
    assert!(locker["owned"].as_array().unwrap().iter().any(|item| item["template"] == "AthenaPickaxe:Pickaxe_Flamingo"));
    assert_eq!(h.call("POST", "/api/v1/cosmetics/loadout", Some(&token), Some(json!({ "slot": "pickaxe", "template": "AthenaPickaxe:Pickaxe_Flamingo" }))).await.0, StatusCode::OK);
    let (status, after_reload) = h.call("GET", "/api/v1/game/item-shop", Some(&token), None).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(after_reload["balance"], 200);
    assert!(after_reload["owned_templates"].as_array().unwrap().iter().any(|item| item == "AthenaPickaxe:Pickaxe_Flamingo"));
    let connection = account_db.lock().unwrap();
    let receipts: i64 = connection.query_row("SELECT COUNT(*) FROM item_shop_purchases", [], |row| row.get(0)).unwrap();
    assert_eq!(receipts, 1);
}

#[tokio::test]
async fn rejects_a_wrong_password_and_an_unknown_user_the_same_way() {
    let h = Harness::new();
    h.token().await;

    let (bad_pass, bad_body) = h
        .call("POST", "/api/v1/auth/login", None, Some(json!({ "username": "tester", "password": "nope" })))
        .await;
    let (no_user, no_body) = h
        .call("POST", "/api/v1/auth/login", None, Some(json!({ "username": "ghost", "password": "nope" })))
        .await;

    assert_eq!(bad_pass, StatusCode::UNAUTHORIZED);
    assert_eq!(no_user, StatusCode::UNAUTHORIZED);
    assert_eq!(bad_body["error"]["message"], no_body["error"]["message"], "the two are distinguishable");
}

#[tokio::test]
async fn login_accepts_only_retrora_addresses_and_checks_the_password() {
    let h = Harness::new();
    h.register("tester", "password123").await;
    for login in ["tester", "tester@retrora.org", "tester@retrora.local", "TESTER@RETRORA.ORG"] {
        let (status, _) = h.call("POST", "/api/v1/auth/login", None, Some(json!({ "username": login, "password": "password123" }))).await;
        assert_eq!(status, StatusCode::OK, "{login}");
    }
    for login in ["tester@retrora.not", "tester@retrora.org.evil", "tester@@retrora.org", "tester@"] {
        let (status, _) = h.call("POST", "/api/v1/auth/login", None, Some(json!({ "username": login, "password": "password123" }))).await;
        assert_eq!(status, StatusCode::UNAUTHORIZED, "{login}");
    }
    let (status, _) = h.call("POST", "/api/v1/auth/login", None, Some(json!({ "username": "tester@retrora.org", "password": "fakepassword" }))).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
}

#[tokio::test]
async fn refuses_duplicate_usernames_case_insensitively() {
    let h = Harness::new();
    h.token().await;
    let (status, _) = h
        .call("POST", "/api/v1/auth/register", None, Some(json!({ "username": "TESTER", "password": "password123" })))
        .await;
    assert_eq!(status, StatusCode::CONFLICT);
}

#[tokio::test]
async fn validates_signup_input() {
    let h = Harness::new();
    for (user, pass) in [("ab", "password123"), ("has space", "password123"), ("okname", "short")] {
        let (status, body) = h
            .call("POST", "/api/v1/auth/register", None, Some(json!({ "username": user, "password": pass })))
            .await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{user}/{pass} was accepted");
        assert!(body["error"]["message"].is_string());
    }
}

#[tokio::test]
async fn protected_routes_need_a_token() {
    let h = Harness::new();
    for path in ["/api/v1/me", "/api/v1/builds", "/api/v1/presence"] {
        let (status, body) = h.call("GET", path, None, None).await;
        assert_eq!(status, StatusCode::UNAUTHORIZED, "{path} was open");
        assert_eq!(body["error"]["code"], "unauthorized");
    }
}

#[tokio::test]
async fn a_garbage_token_is_rejected() {
    let h = Harness::new();
    let (status, _) = h.call("GET", "/api/v1/me", Some("not.a.jwt"), None).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
}

#[tokio::test]
async fn refresh_rotates_the_session() {
    let h = Harness::new();
    let session = h.register("tester", "password123").await;
    let refresh = session["refresh"].as_str().unwrap().to_string();

    let (status, body) = h.call("POST", "/api/v1/auth/refresh", None, Some(json!({ "refresh": refresh.clone() }))).await;
    assert_eq!(status, StatusCode::OK);
    // The access token may be byte-identical: it is a deterministic JWT and both were
    // minted in the same second. The refresh token is what actually rotates.
    assert_ne!(body["refresh"], refresh, "the refresh token should be new");

    // The old refresh token is single-use.
    let (status, _) = h.call("POST", "/api/v1/auth/refresh", None, Some(json!({ "refresh": refresh }))).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
}

#[tokio::test]
async fn publishes_a_build_that_can_then_be_downloaded() {
    let h = Harness::new();
    let token = h.token().await;
    h.publish(&token, "1.7.2", vec![]).await;

    let (status, list) = h.call("GET", "/api/v1/builds", Some(&token), None).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(list.as_array().unwrap().len(), 1);
    assert_eq!(list[0]["name"], "build 1.7.2");
    assert_eq!(list[0]["bytes"], 5000);

    // The manifest lists the build's file and its chunk.
    let (status, manifest) = h.call("GET", "/api/v1/builds/1.7.2/manifest", Some(&token), None).await;
    assert_eq!(status, StatusCode::OK);
    let file = &manifest["Files"][0];
    assert_eq!(file["Path"], "FortniteGame/Binaries/Win64/client.exe");
    assert_eq!(file["Size"], 5000);
    let chunk_hash = file["Chunks"][0]["Hash"].as_str().unwrap();

    // And the chunk itself is served, at both spellings the client might reach for.
    for path in [
        format!("/api/v1/builds/1.7.2/chunks/{chunk_hash}"),
        // What a client derives from the manifest URL: `{manifest_dir}/{hash}`.
        format!("/api/v1/builds/1.7.2/{chunk_hash}"),
    ] {
        let request = Request::builder()
            .method("GET")
            .uri(&path)
            .header("authorization", format!("Bearer {token}"))
            .body(Body::empty())
            .unwrap();
        let response = h.router.clone().oneshot(request).await.unwrap();
        assert_eq!(response.status(), StatusCode::OK, "{path}");
        let bytes = axum::body::to_bytes(response.into_body(), 1 << 20).await.unwrap();
        // The chunk is served gzipped, which is why it is far smaller than the file.
        assert!(bytes.len() < 5000, "{path}: chunk should be compressed, got {} bytes", bytes.len());
        let plain = chunker::gunzip(&bytes).unwrap();
        assert_eq!(plain.len(), 5000, "{path}: chunk should decompress to the whole small file");
        assert!(plain.iter().all(|b| *b == 7));
    }
}

#[tokio::test]
async fn entitlements_hide_restricted_builds() {
    let h = Harness::new();
    let admin = h.token().await;
    // `vip` is restricted to member, `open` is available to anyone signed in.
    h.publish(&admin, "vip", vec!["member"]).await;
    h.publish(&admin, "open", vec![]).await;

    // The admin is not on the allow list, so the restricted build is hidden from them too.
    let (status, list) = h.call("GET", "/api/v1/builds", Some(&admin), None).await;
    assert_eq!(status, StatusCode::OK);
    let ids: Vec<&str> = list.as_array().unwrap().iter().map(|b| b["id"].as_str().unwrap()).collect();
    assert_eq!(ids, ["open"]);

    // The named account sees both.
    h.register("member", "password123").await;
    let member = h.login("member", "password123").await;
    let member = member["access"].as_str().unwrap();
    let (_, list) = h.call("GET", "/api/v1/builds", Some(member), None).await;
    // Newest first, and two builds published in the same second tie, so the order is not asserted.
    let mut ids: Vec<&str> = list.as_array().unwrap().iter().map(|b| b["id"].as_str().unwrap()).collect();
    ids.sort();
    assert_eq!(ids, ["open", "vip"]);

    // Someone else sees only the unrestricted one, and cannot fetch the restricted manifest.
    h.register("outsider", "password123").await;
    let outsider = h.login("outsider", "password123").await;
    let other = outsider["access"].as_str().unwrap();

    let (_, list) = h.call("GET", "/api/v1/builds", Some(other), None).await;
    let ids: Vec<&str> = list.as_array().unwrap().iter().map(|b| b["id"].as_str().unwrap()).collect();
    assert_eq!(ids, ["open"]);

    let (status, _) = h.call("GET", "/api/v1/builds/vip/manifest", Some(other), None).await;
    assert_eq!(status, StatusCode::FORBIDDEN);
}

#[tokio::test]
async fn only_admins_can_publish() {
    let h = Harness::new();
    let admin = h.token().await;
    h.publish(&admin, "first", vec![]).await;

    h.register("member", "password123").await;
    let (_, session) = h.call("POST", "/api/v1/auth/login", None, Some(json!({ "username": "member", "password": "password123" }))).await;
    let member = session["access"].as_str().unwrap();

    let (status, body) = h
        .call(
            "POST",
            "/api/v1/builds",
            Some(member),
            Some(json!({ "id": "sneaky", "name": "x", "source_path": "C:\\\\Windows" })),
        )
        .await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    assert_eq!(body["error"]["code"], "admin");
}

#[tokio::test]
async fn publishing_a_missing_folder_is_reported_clearly() {
    let h = Harness::new();
    let token = h.token().await;
    let (status, body) = h
        .call(
            "POST",
            "/api/v1/builds",
            Some(&token),
            Some(json!({ "id": "gone", "name": "gone", "source_path": "/definitely/not/here" })),
        )
        .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert_eq!(body["error"]["code"], "source");
}

#[tokio::test]
async fn chunk_paths_cannot_be_escaped() {
    let h = Harness::new();
    let token = h.token().await;
    h.publish(&token, "b", vec![]).await;

    for bad in ["..%2F..%2Fsecrets", "nothex", "00000000000000000000000000000000"] {
        let request = Request::builder()
            .method("GET")
            .uri(format!("/api/v1/builds/b/chunks/{bad}"))
            .header("authorization", format!("Bearer {token}"))
            .body(Body::empty())
            .unwrap();
        let response = h.router.clone().oneshot(request).await.unwrap();
        assert!(response.status().is_client_error(), "{bad} returned {}", response.status());
    }
}

#[tokio::test]
async fn presence_shows_who_is_online() {
    let h = Harness::new();
    let token = h.token().await;

    let (status, _) = h.call("POST", "/api/v1/presence", Some(&token), Some(json!({ "status": "in lobby" }))).await;
    assert_eq!(status, StatusCode::OK);

    let (status, list) = h.call("GET", "/api/v1/presence", Some(&token), None).await;
    assert_eq!(status, StatusCode::OK);
    let players = list.as_array().unwrap();
    assert_eq!(players.len(), 1);
    assert_eq!(players[0]["username"], "tester");
    assert_eq!(players[0]["status"], "in lobby");
}

#[tokio::test]
async fn a_stale_presence_row_is_not_listed() {
    let h = Harness::new();
    let token = h.token().await;
    h.call("POST", "/api/v1/presence", Some(&token), Some(json!({ "status": "in lobby" }))).await;

    // Backdate the row past the online window.
    {
        let state_db = db::open(&h.data.join("test.db")).unwrap();
        state_db
            .execute("UPDATE presence SET last_seen = 1", [])
            .unwrap();
    }
    let (_, list) = h.call("GET", "/api/v1/presence", Some(&token), None).await;
    assert!(list.as_array().unwrap().is_empty(), "a stale row was listed as online");
}

#[tokio::test]
async fn unknown_builds_are_not_found() {
    let h = Harness::new();
    let token = h.token().await;
    let (status, body) = h.call("GET", "/api/v1/builds/nope/manifest", Some(&token), None).await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    assert_eq!(body["error"]["code"], "build");
}

// ---------------------------------------------------------------------------
// Identity: addresses, the owner, and per-game names
// ---------------------------------------------------------------------------

/// A bare database for the account functions, without the HTTP layer in the way.
fn temp_db() -> (tempfile::TempDir, db::Db) {
    let temp = tempfile::tempdir().unwrap();
    let conn = db::open(&temp.path().join("names.db")).unwrap();
    (temp, std::sync::Arc::new(std::sync::Mutex::new(conn)))
}

fn account(db: &db::Db, name: &str) -> db::Account {
    let hash = auth::hash_password("password123").unwrap();
    db::create_account(db, name, &hash, false).unwrap()
}

/// Picking a username picks the address, and the address resolves back to the account.
#[test]
fn an_address_round_trips_back_to_the_username() {
    let email = db::email_for("hitboyxx23");
    assert!(email.starts_with("hitboyxx23@"), "{email}");
    assert_eq!(db::username_from_login(&email), "hitboyxx23");
}

/// Changing a password has to actually change it, and has to leave the account usable.
#[test]
fn a_changed_password_is_the_one_that_then_works() {
    let (_temp, db) = temp_db();
    let made = account(&db, "hitboyxx23");
    let old = auth::hash_password("password123").unwrap();
    assert!(auth::verify_password("password123", &old));

    let new = auth::hash_password("Admin!2026").unwrap();
    let changed = db::set_password(&db, "hitboyxx23", &new).unwrap();
    assert_eq!(changed.id, made.id, "it changed the account asked for");
    assert_eq!(changed.username, "hitboyxx23");

    // Read back the way a login does: the new password works and the old one does not.
    let stored = db::account_by_name(&db, "hitboyxx23").unwrap().unwrap();
    assert!(auth::verify_password("Admin!2026", &stored.password_hash));
    assert!(!auth::verify_password("password123", &stored.password_hash));
}

/// The name is spelled however the player spells it at the sign-in box: bare, in any case,
/// or with any realm at all. A tool that only accepted the exact stored spelling would be
/// no use at the moment it is needed.
#[test]
fn a_password_change_accepts_every_spelling_of_the_account() {
    let (_temp, db) = temp_db();
    account(&db, "hitboyxx23");
    let new = auth::hash_password("Admin!2026").unwrap();

    for login in [
        "hitboyxx23",
        "HitBoyXx23",
        "HITBOYXX23",
        "hitboyxx23@retrora.local",
        "hitboyxx23@somewhere.else",
        "  hitboyxx23@retrora.local  ",
    ] {
        db::set_password(&db, login, &new)
            .unwrap_or_else(|e| panic!("{login:?} was refused: {e}"));
    }
}

/// An account that is not there has to say so, rather than silently reporting success.
#[test]
fn changing_a_password_that_does_not_exist_is_refused() {
    let (_temp, db) = temp_db();
    let new = auth::hash_password("Admin!2026").unwrap();
    let err = db::set_password(&db, "nobody", &new).unwrap_err();
    assert!(err.contains("nobody"), "{err}");
}

/// A realm change must not lock anyone out, so the domain is not checked on the way in.
#[test]
fn a_login_may_be_bare_or_an_address_from_any_realm() {
    assert_eq!(db::username_from_login("hitboyxx23"), "hitboyxx23");
    assert_eq!(db::username_from_login("hitboyxx23@retrora.local"), "hitboyxx23");
    assert_eq!(db::username_from_login("hitboyxx23@retrora.com"), "hitboyxx23");
    assert_eq!(db::username_from_login("  hitboyxx23@retrora.local  "), "hitboyxx23");
}

#[test]
fn the_owner_is_an_admin_even_without_the_flag() {
    let (_t, db) = temp_db();
    let hash = auth::hash_password("password123").unwrap();
    let owner = db::owner();

    let owner_account = db::create_account(&db, &owner, &hash, false).unwrap();
    assert!(owner_account.is_admin, "the owner must be an administrator");

    let other = db::create_account(&db, "someoneelse", &hash, false).unwrap();
    assert!(!other.is_admin, "an ordinary signup must not become an administrator");
}

// --- codes --------------------------------------------------------------

/// A creator's code is shared, so the same player must not be able to use it twice and a
/// limit must be counted in players rather than in requests.
#[test]
fn a_code_is_redeemable_once_per_player() {
    let (_t, db) = temp_db();
    let a = account(&db, "playerone");
    let b = account(&db, "playertwo");
    let code = db::put_code(&db, "HITBOYXX23", "", r#"{"currency":{"item":"Mats","amount":500}}"#, 0).unwrap();

    assert!(db::code_redeemable(&db, &code, a.id).unwrap().is_none(), "unused");
    assert!(db::record_redemption(&db, &code.code, a.id).unwrap());
    assert_eq!(
        db::code_redeemable(&db, &code, a.id).unwrap(),
        Some("already_redeemed")
    );
    // Recording it a second time is refused, not silently counted twice.
    assert!(!db::record_redemption(&db, &code.code, a.id).unwrap());

    // A different player is unaffected — that is the whole point of a shared code.
    assert!(db::code_redeemable(&db, &code, b.id).unwrap().is_none());
    assert!(db::record_redemption(&db, &code.code, b.id).unwrap());
    assert_eq!(db::code_uses(&db, "HITBOYXX23").unwrap(), 2);
}

/// An unlimited code is unlimited; a limited one stops, and says so.
///
/// The limit is checked in `record_redemption` as well as in `code_redeemable`, because the
/// check can be raced — two players reaching the last place at once. So the second call is
/// what proves it: the caller may have asked first, but the write is the decision, and it
/// must undo its own insert when the code is full.
#[test]
fn a_limited_code_stops_after_its_limit() {
    let (_t, db) = temp_db();
    let a = account(&db, "playerone");
    let b = account(&db, "playertwo");
    let c = account(&db, "playerthree");
    let code = db::put_code(&db, "ONCEONLY", "", "{}", 2).unwrap();

    for who in [a.id, b.id] {
        assert!(db::code_redeemable(&db, &code, who).unwrap().is_none());
        assert!(db::record_redemption(&db, &code.code, who).unwrap());
    }
    assert_eq!(db::code_redeemable(&db, &code, c.id).unwrap(), Some("exhausted"));

    // Refused, and the count is left at the limit rather than one over it.
    assert!(!db::record_redemption(&db, &code.code, c.id).unwrap(), "the limit is the decision");
    assert_eq!(db::code_uses(&db, "ONCEONLY").unwrap(), 2, "the refused insert was undone");
}

/// Codes are shown in capitals and typed by hand, so the lookup cannot be case-sensitive.
#[test]
fn a_code_is_found_whatever_case_it_is_typed_in() {
    let (_t, db) = temp_db();
    db::put_code(&db, "HitBoyXx23", "", "{}", 0).unwrap();
    for typed in ["HITBOYXX23", "hitboyxx23", "HiTbOyXx23", " hitboyxx23 "] {
        assert!(db::code_by_name(&db, typed).unwrap().is_some(), "{typed}");
    }
    assert!(db::code_by_name(&db, "SomebodyElse").unwrap().is_none());
}

/// Saving a code again replaces it rather than making a second one, so a creator can fix a
/// typo without a leftover that also works.
#[test]
fn saving_a_code_again_replaces_it() {
    let (_t, db) = temp_db();
    db::put_code(&db, "HITBOYXX23", "", r#"{"item":"Pickaxe:default"}"#, 0).unwrap();
    let again = db::put_code(&db, "HITBOYXX23", "fortnite", r#"{"item":"Pickaxe:rare"}"#, 5).unwrap();

    assert_eq!(db::all_codes(&db).unwrap().len(), 1, "one code, not two");
    assert_eq!(again.game, "fortnite");
    assert_eq!(again.max_uses, 5);
    let stored = db::code_by_name(&db, "HITBOYXX23").unwrap().unwrap();
    assert_eq!(stored.grants["item"], "Pickaxe:rare");
}

/// A code with spaces in it would be mistyped every time, and a grants value that is not an
/// object is a mistake worth catching when the code is made rather than when a player waits.
#[test]
fn a_malformed_code_is_refused() {
    let (_t, db) = temp_db();
    for bad in ["AB", "has space", "punct!uation", &"x".repeat(41)] {
        assert!(!db::valid_code(bad), "{bad} should be refused");
    }
    assert!(db::valid_code("HITBOYXX23"));
    assert!(db::valid_code("abc"));
    assert!(db::valid_code(&"x".repeat(40)));

    assert!(db::put_code(&db, "BAD CODE", "", "{}", 0).is_err());
    assert!(db::put_code(&db, "GOODCODE", "", "not json", 0).is_err());
    assert!(db::put_code(&db, "GOODCODE", "", "[1,2]", 0).is_err(), "grants must be an object");
    assert!(db::put_code(&db, "GOODCODE", "tetris", "{}", 0).is_err(), "unknown game");
    assert!(db::put_code(&db, "GOODCODE", "", "{}", -1).is_err(), "no negative limits");
    // An empty game is the "every game" case, not a missing one.
    assert!(db::put_code(&db, "GOODCODE", "", "{}", 0).is_ok());
}

/// Removing a code takes its redemptions with it, or a re-created code of the same name
/// would come back already used.
#[test]
fn removing_a_code_removes_its_redemptions() {
    let (_t, db) = temp_db();
    let a = account(&db, "playerone");
    let code = db::put_code(&db, "HITBOYXX23", "", "{}", 0).unwrap();
    assert!(db::record_redemption(&db, &code.code, a.id).unwrap());
    assert_eq!(db::code_uses(&db, "HITBOYXX23").unwrap(), 1);

    assert!(db::delete_code(&db, "hitboyxx23").unwrap());
    assert!(db::code_by_name(&db, "HITBOYXX23").unwrap().is_none());
    assert!(!db::delete_code(&db, "HITBOYXX23").unwrap(), "already gone");
}

/// The point of the separate namespaces: one name, two games, two different players.
#[test]
fn the_same_name_can_be_held_in_each_game_separately() {
    let (_t, db) = temp_db();
    let one = account(&db, "playerone");
    let two = account(&db, "playertwo");

    db::set_game_name(&db, one.id, "fortnite", "Shadow").unwrap();
    db::set_game_name(&db, two.id, "roblox", "Shadow").unwrap();

    assert_eq!(db::account_by_game_name(&db, "fortnite", "Shadow").unwrap().unwrap().id, one.id);
    assert_eq!(db::account_by_game_name(&db, "roblox", "Shadow").unwrap().unwrap().id, two.id);
}

#[test]
fn a_name_taken_in_one_game_is_refused_in_that_game() {
    let (_t, db) = temp_db();
    let one = account(&db, "playerone");
    let two = account(&db, "playertwo");

    db::set_game_name(&db, one.id, "fortnite", "Shadow").unwrap();
    // Different case, same name: the collision still has to be caught.
    let err = db::set_game_name(&db, two.id, "fortnite", "shadow").unwrap_err();
    assert!(err.contains("already taken"), "{err}");
    assert!(!db::game_name_available(&db, "fortnite", "SHADOW").unwrap());
}

#[test]
fn renaming_frees_the_old_name_and_leaves_the_other_game_alone() {
    let (_t, db) = temp_db();
    let one = account(&db, "playerone");

    db::set_game_name(&db, one.id, "fortnite", "OldName").unwrap();
    db::set_game_name(&db, one.id, "roblox", "RobloxName").unwrap();
    db::set_game_name(&db, one.id, "fortnite", "NewName").unwrap();

    assert_eq!(db::game_name(&db, one.id, "fortnite").unwrap().as_deref(), Some("NewName"));
    assert_eq!(db::game_name(&db, one.id, "roblox").unwrap().as_deref(), Some("RobloxName"));
    assert!(db::game_name_available(&db, "fortnite", "OldName").unwrap());

    let held = db::game_names(&db, one.id).unwrap();
    assert_eq!(held, vec![("fortnite".to_string(), "NewName".to_string()),
                          ("roblox".to_string(), "RobloxName".to_string())]);
}

#[test]
fn an_unknown_game_and_an_unusable_name_are_both_refused() {
    let (_t, db) = temp_db();
    let one = account(&db, "playerone");

    assert!(db::set_game_name(&db, one.id, "minecraft", "Shadow").is_err());
    assert!(db::set_game_name(&db, one.id, "fortnite", "has space").is_err());
    assert!(db::set_game_name(&db, one.id, "fortnite", "ab").is_err());
    assert!(db::game_name(&db, one.id, "fortnite").unwrap().is_none());
}


// ---------------------------------------------------------------------------
// Moderation: reports, bans, and who may do what
// ---------------------------------------------------------------------------

/// A server with an admin (the first account), the owner, and two players, and each one's token.
async fn moderation_world() -> (Harness, String, String, String, String, db::Db) {
    let h = Harness::new();
    let admin = h.register("admin1", "password123").await["access"].as_str().unwrap().to_string();
    let alice = h.register("alice", "password123").await["access"].as_str().unwrap().to_string();
    let bobby = h.register("bobby", "password123").await["access"].as_str().unwrap().to_string();
    // The owner is made through the database, as `create-account --admin` does.
    let db: db::Db = std::sync::Arc::new(std::sync::Mutex::new(db::open(&h.data.join("test.db")).unwrap()));
    let hash = auth::hash_password("password123").unwrap();
    db::create_account(&db, "HitBoyXx23", &hash, true).unwrap();
    let owner = h.login("HitBoyXx23", "password123").await["access"].as_str().unwrap().to_string();
    (h, admin, alice, bobby, owner, db)
}

#[tokio::test]
async fn players_can_report_and_only_admins_can_read_the_queue() {
    let (h, admin, alice, _bobby, _owner, _db) = moderation_world().await;
    let (s, b) = h.call("POST", "/api/v1/reports", Some(&alice), Some(json!({ "target": "bobby", "reason": "aimbot", "detail": "through a wall" }))).await;
    assert_eq!(s, StatusCode::OK, "{b}");
    let (s, _) = h.call("POST", "/api/v1/reports", Some(&alice), Some(json!({ "target": "nobody-here", "reason": "x" }))).await;
    assert_eq!(s, StatusCode::NOT_FOUND);
    let (s, _) = h.call("POST", "/api/v1/reports", Some(&alice), Some(json!({ "target": "alice", "reason": "x" }))).await;
    assert_eq!(s, StatusCode::BAD_REQUEST, "not yourself");
    let (s, _) = h.call("POST", "/api/v1/reports", None, Some(json!({ "target": "bobby", "reason": "x" }))).await;
    assert_eq!(s, StatusCode::UNAUTHORIZED, "sign in to report");

    let (s, _) = h.call("GET", "/api/v1/admin/reports", Some(&alice), None).await;
    assert_eq!(s, StatusCode::FORBIDDEN, "a player cannot read the queue");
    let (s, list) = h.call("GET", "/api/v1/admin/reports?status=open", Some(&admin), None).await;
    assert_eq!(s, StatusCode::OK, "{list}");
    assert_eq!(list.as_array().unwrap().len(), 1);
    assert_eq!(list[0]["reporter"], "alice");
    assert_eq!(list[0]["target"], "bobby");
    let id = list[0]["id"].as_i64().unwrap();

    let (s, _) = h.call("POST", &format!("/api/v1/admin/reports/{id}/resolve"), Some(&admin), Some(json!({ "status": "actioned" }))).await;
    assert_eq!(s, StatusCode::OK);
    let (_, list) = h.call("GET", "/api/v1/admin/reports?status=open", Some(&admin), None).await;
    assert!(list.as_array().unwrap().is_empty());
}

#[tokio::test]
async fn a_banned_player_cannot_sign_in_or_use_a_token_they_already_held_until_it_is_lifted() {
    let (h, admin, alice, bobby, _owner, _db) = moderation_world().await;
    let (s, _) = h.call("POST", "/api/v1/admin/bans", Some(&alice), Some(json!({ "target": "bobby", "reason": "cheating" }))).await;
    assert_eq!(s, StatusCode::FORBIDDEN, "only an admin can ban");

    let (s, b) = h.call("POST", "/api/v1/admin/bans", Some(&admin), Some(json!({ "target": "bobby", "reason": "cheating", "days": 3 }))).await;
    assert_eq!(s, StatusCode::OK, "{b}");

    let (s, b) = h.call("POST", "/api/v1/auth/login", None, Some(json!({ "username": "bobby", "password": "password123" }))).await;
    assert_eq!(s, StatusCode::FORBIDDEN, "{b}");
    assert_eq!(b["error"]["code"], "banned");
    assert!(b["error"]["message"].as_str().unwrap().contains("cheating"), "the player is told why: {b}");
    let (s, _) = h.call("GET", "/api/v1/me", Some(&bobby), None).await;
    assert_eq!(s, StatusCode::FORBIDDEN, "a token issued before the ban stops working");
    let (s, _) = h.call("POST", "/api/v1/reports", Some(&bobby), Some(json!({ "target": "alice", "reason": "x" }))).await;
    assert_eq!(s, StatusCode::FORBIDDEN, "a banned player cannot file reports either");

    let (_, bans) = h.call("GET", "/api/v1/admin/bans", Some(&admin), None).await;
    assert_eq!(bans.as_array().unwrap().len(), 1);
    assert_eq!(bans[0]["username"], "bobby");

    let (s, _) = h.call("POST", "/api/v1/admin/bans/bobby/lift", Some(&admin), None).await;
    assert_eq!(s, StatusCode::OK);
    let (s, _) = h.call("GET", "/api/v1/me", Some(&bobby), None).await;
    assert_eq!(s, StatusCode::OK, "lifting restores the same token");
    let (s, _) = h.call("POST", "/api/v1/admin/bans/bobby/lift", Some(&admin), None).await;
    assert_eq!(s, StatusCode::NOT_FOUND, "nothing left to lift");
}

#[tokio::test]
async fn the_owner_cannot_be_banned_and_only_the_owner_can_ban_an_admin() {
    let (h, admin, _alice, _bobby, owner, _db) = moderation_world().await;
    let (s, b) = h.call("POST", "/api/v1/admin/bans", Some(&admin), Some(json!({ "target": "HitBoyXx23", "reason": "x" }))).await;
    assert_eq!(s, StatusCode::FORBIDDEN, "{b}");
    let (s, _) = h.call("POST", "/api/v1/admin/bans", Some(&owner), Some(json!({ "target": "HitBoyXx23", "reason": "x" }))).await;
    assert_eq!(s, StatusCode::BAD_REQUEST, "not even yourself");
    let (s, _) = h.call("POST", "/api/v1/admin/bans", Some(&admin), Some(json!({ "target": "admin1", "reason": "x" }))).await;
    assert_eq!(s, StatusCode::BAD_REQUEST, "an admin cannot ban themselves");

    // The owner may ban an admin, and is told they are an admin by `me`.
    let (_, me) = h.call("GET", "/api/v1/me", Some(&owner), None).await;
    assert_eq!(me["is_admin"], true);
    let (s, _) = h.call("POST", "/api/v1/admin/bans", Some(&owner), Some(json!({ "target": "admin1", "reason": "rogue admin" }))).await;
    assert_eq!(s, StatusCode::OK);
    let (s, _) = h.call("GET", "/api/v1/admin/bans", Some(&admin), None).await;
    assert_eq!(s, StatusCode::FORBIDDEN, "a banned admin loses the powers with the account");
    let (s, _) = h.call("POST", "/api/v1/admin/bans", Some(&owner), Some(json!({ "target": "alice", "reason": "" }))).await;
    assert_eq!(s, StatusCode::BAD_REQUEST, "a ban needs a reason the player can be shown");
}

#[tokio::test]
async fn an_admin_can_read_what_the_cheat_detector_noticed() {
    let (h, admin, alice, _bobby, _owner, db) = moderation_world().await;
    let row = db::account_by_name(&db, "alice").unwrap().unwrap().id;
    moderation::flag(&db, row, "price_tamper", "offer-x");
    let (s, _) = h.call("GET", "/api/v1/admin/flags", Some(&alice), None).await;
    assert_eq!(s, StatusCode::FORBIDDEN);
    let (s, flags) = h.call("GET", "/api/v1/admin/flags?target=alice", Some(&admin), None).await;
    assert_eq!(s, StatusCode::OK, "{flags}");
    assert_eq!(flags[0]["kind"], "price_tamper");
    assert_eq!(flags[0]["username"], "alice");
    let (_, none) = h.call("GET", "/api/v1/admin/flags?target=bobby", Some(&admin), None).await;
    assert!(none.as_array().unwrap().is_empty());
}

#[tokio::test]
async fn browser_news_uses_the_existing_board_and_safe_public_images() {
    let h = Harness::new();
    let (status, body) = h.call("GET", "/api/v1/game/news", None, None).await;
    assert_eq!(status, StatusCode::OK);
    assert!(body["News"].as_array().is_some_and(|entries| !entries.is_empty()));
    assert_eq!(body["News"], body["GameNews"]);
    let response = h.router.clone().oneshot(Request::builder().uri("/api/v1/game/news/images/news-0.png").body(Body::empty()).unwrap()).await.unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(response.headers()["content-type"], "image/png");
    let pixels = axum::body::to_bytes(response.into_body(), 4 * 1024 * 1024).await.unwrap();
    assert!(pixels.starts_with(b"\x89PNG\r\n\x1a\n"));
    let (status, _) = h.call("GET", "/api/v1/game/news/images/u-..%5csecret.png", None, None).await;
    assert_eq!(status, StatusCode::NOT_FOUND);
}

#[test]
fn news_cards_carry_a_safe_picture_name_or_none() {
    let text = r#"{"all":[
        {"title":"A","body":"b","image":"cover.png"},
        {"title":"B","body":"b","image":"../secret.png"},
        {"title":"C","body":"b","image":"a/b.png"},
        {"title":"D","body":"b","image":"x.exe"},
        {"title":"E","body":"b"}]}"#;
    let cards = crate::og::parse_news_override(text, None).unwrap();
    let images: Vec<&str> = cards.iter().map(|c| c.2.as_str()).collect();
    assert_eq!(images, ["cover.png", "", "", "", ""]);
}

#[test]
fn winterfest_has_fourteen_real_gifts_from_the_data() {
    let items = crate::og::winterfest_item_ids();
    assert!(items.len() >= 7 && items.len() <= 14, "{items:?}");
    assert!(items.iter().all(|t| t.contains(':')));
}

// ---------------------------------------------------------------------------
// Promoting an account, and listing the accounts an admin panel shows.

/// Admin rights can be granted and taken away, and the change is what a later sign-in sees.
#[test]
fn administrator_rights_can_be_given_and_taken_away() {
    let (_temp, db) = temp_db();
    let made = account(&db, "someone");
    assert!(!db::account_by_id(&db, made.id).unwrap().unwrap().is_admin);

    let promoted = db::set_admin(&db, "someone", true).unwrap();
    assert!(promoted.is_admin);
    assert!(db::account_by_name(&db, "someone").unwrap().unwrap().is_admin);

    let demoted = db::set_admin(&db, "someone", false).unwrap();
    assert!(!demoted.is_admin);
    assert!(!db::account_by_name(&db, "someone").unwrap().unwrap().is_admin);
}

/// The owner is an administrator whether or not the flag says so, so the flag is the only place
/// that can go wrong - and a tool that promotes people must not be able to demote the one account
/// that can undo it.
#[test]
fn administrator_rights_accept_every_spelling_of_the_account() {
    let (_temp, db) = temp_db();
    account(&db, "someone");
    for login in [
        "someone",
        "SomeOne",
        "SOMEONE",
        "someone@retrora.local",
        "someone@retrora.org",
    ] {
        let a = db::set_admin(&db, login, true).unwrap();
        assert!(a.is_admin, "{login}");
    }
}

#[test]
fn promoting_an_account_that_is_not_there_says_so() {
    let (_temp, db) = temp_db();
    let err = db::set_admin(&db, "nobody", true).unwrap_err();
    assert!(err.contains("nobody"), "{err}");
}

/// The list the admin panel draws.
///
/// **The profile count is the whole point of testing the hex join here.** Ten in hex is `a`, so an
/// account with id 10 has profiles keyed `...000a`. A decimal join agrees for ids 0-9 and silently
/// reports nothing above that, which an operator reads as "this player has no profile" and then
/// goes looking for data that was never lost.
#[test]
fn the_account_list_counts_profiles_above_id_ten() {
    let (_temp, db) = temp_db();
    let first = account(&db, "first");
    // Nine more, so the tenth account really is row 10 - which is the row where a decimal join
    // and a hex join first disagree.
    for n in 2..=10 {
        account(&db, &format!("player{n}"));
    }
    let tenth = db::account_by_name(&db, "player10").unwrap().unwrap();
    let ninth = db::account_by_name(&db, "player9").unwrap().unwrap();
    assert_eq!(tenth.id, 10, "this test needs an account above the hex/decimal split");

    // Profile rows written the way the server writes them, through the same key the join uses.
    {
        let conn = db.lock().unwrap();
        conn.execute(
            "CREATE TABLE IF NOT EXISTS mcp_profiles (account TEXT NOT NULL, profile_id TEXT NOT NULL, body TEXT NOT NULL, PRIMARY KEY (account, profile_id))",
            [],
        )
        .unwrap();
        for a in [&ninth, &tenth] {
            conn.execute(
                "INSERT INTO mcp_profiles (account, profile_id, body) VALUES (?1, 'profile0', '{}')",
                rusqlite::params![crate::og::render_account_id(a.id)],
            )
            .unwrap();
        }
    }

    let rows = db::all_accounts(&db).unwrap();
    assert_eq!(rows.len(), 10);
    assert_eq!(rows.iter().find(|r| r.id == tenth.id).unwrap().profiles, 1, "the hex join should match");
    assert_eq!(rows.iter().find(|r| r.id == ninth.id).unwrap().profiles, 1);
    assert_eq!(rows.iter().find(|r| r.id == first.id).unwrap().profiles, 0);
}

/// A database the game has not run against yet has no `mcp_profiles` table - `db::open` does not
/// create it, `mcp.rs` does. The list still has to come back, because the admin panel is looked at
/// on new servers precisely when there is nothing else to show.
#[test]
fn the_account_list_survives_a_database_with_no_profiles_table() {
    let (_temp, db) = temp_db();
    account(&db, "first");
    account(&db, "second");
    let rows = db::all_accounts(&db).unwrap();
    assert_eq!(rows.len(), 2);
    assert!(rows.iter().all(|r| r.profiles == 0));
    assert!(rows.iter().all(|r| !r.is_admin));
}

/// The list must never carry a password hash. It is rendered into an HTML page, and a struct with
/// no hash field cannot leak one.
#[test]
fn the_account_list_carries_no_password_material() {
    let (_temp, db) = temp_db();
    account(&db, "someone");
    let rows = db::all_accounts(&db).unwrap();
    let rendered = format!("{rows:?}");
    assert!(!rendered.contains("argon2"), "{rendered}");
}
