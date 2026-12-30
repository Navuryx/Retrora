use crate::api::{find_account, problem, require_admin};
use crate::auth::{AppState, Response};
use crate::db::{self, Account, Db};
use axum::extract::{DefaultBodyLimit, Path, Query, State};
use axum::http::{HeaderMap, StatusCode, header};
use axum::response::IntoResponse;
use axum::routing::{get, post};
use axum::{Json, Router};
use rusqlite::{Connection, OptionalExtension, params};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::io::Read;
use std::path::{Path as FsPath, PathBuf};

pub const MAX_PNG_BYTES: usize = 1024 * 1024;
pub const MAX_SIDE: u32 = 1024;
pub const MAX_ITEMS_PER_ACCOUNT: i64 = 20;
pub const UPLOADS_PER_HOUR: i64 = 10;
const PNG_MAGIC: [u8; 8] = [0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A];
/// Every rarity a Fortnite season has shown (the client reads it from the offer's `Rarity` meta and shows the series colours of the
/// builds that know it).
pub const RARITIES: &[&str] = &[
    "common", "uncommon", "rare", "epic", "legendary", "mythic", "exotic", "transcendent", "marvel", "dc", "icon", "dark", "frozen",
    "lava", "shadow", "slurp", "starwars", "gaminglegends",
];
/// Every kind of cosmetic: (kind, the template prefix the game uses, the Locker slot it is worn in, "" when it is not worn). The whole
/// list, not only what 1.8.1 has, so a pack for a later build is a pack like any other. Sprays, emoji and toys share `AthenaDance`
/// with emotes (the game tells them apart by the id's own prefix), so a template's kind comes from the item, not from its prefix.
pub const KINDS: &[(&str, &str, &str)] = &[
    ("outfit", "AthenaCharacter", "Character"),
    ("backpack", "AthenaBackpack", "Backpack"),
    ("pickaxe", "AthenaPickaxe", "Pickaxe"),
    ("glider", "AthenaGlider", "Glider"),
    ("contrail", "AthenaSkyDiveContrail", "SkyDiveContrail"),
    ("emote", "AthenaDance", "Dance"),
    ("wrap", "AthenaItemWrap", "ItemWrap"),
    ("banner", "HomebaseBannerIcon", ""),
    ("bannercolor", "HomebaseBannerColor", ""),
    ("loadingscreen", "AthenaLoadingScreen", "LoadingScreen"),
    ("music", "AthenaMusicPack", "MusicPack"),
    ("spray", "AthenaDance", "Dance"),
    ("emoji", "AthenaDance", "Dance"),
    ("toy", "AthenaToy", "Dance"),
    ("hat", "AthenaHat", ""),
    ("pet", "AthenaPetCarrier", "Backpack"),
    ("victorypose", "AthenaVictoryPose", ""),
    ("bus", "AthenaBattleBus", ""),
    ("consumableemote", "AthenaConsumableEmote", ""),
    ("charactercosmetic", "CharacterCosmetic", ""),
    ("spray", "AthenaSpray", ""),
    ("emoji", "AthenaEmoji", ""),
    ("bannertoken", "BannerToken", ""),
    ("pet", "AthenaPet", ""),
    ("aura", "SparksAura", ""),
];

/// Whether `template` is a template id of `kind` (its prefix, and an id of letters, digits, `_` and `-`).
pub fn template_fits(kind: &str, template: &str) -> bool {
    let Some((prefix, id)) = template.split_once(':') else { return false };
    !id.is_empty() && id.len() <= 96 && id.chars().all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-')
        && KINDS.iter().any(|(k, p, _)| *k == kind && *p == prefix)
}
const COSMETICS_JSON: &str = include_str!("../../data/cosmetics-1.8.1.json");
const BANNERS_JSON: &str = include_str!("../../data/banners-1.8.1.json");

pub fn migrate(conn: &Connection) -> Result<(), String> {
    conn.execute_batch(
        "CREATE TABLE IF NOT EXISTS custom_cosmetics (
            id            INTEGER PRIMARY KEY AUTOINCREMENT,
            owner_id      INTEGER REFERENCES accounts(id) ON DELETE CASCADE,
            kind          TEXT NOT NULL,
            base_template TEXT NOT NULL,
            name          TEXT NOT NULL,
            description   TEXT NOT NULL DEFAULT '',
            rarity        TEXT NOT NULL DEFAULT 'common',
            texture_sha   TEXT,
            width         INTEGER NOT NULL DEFAULT 0,
            height        INTEGER NOT NULL DEFAULT 0,
            source        TEXT NOT NULL,
            status        TEXT NOT NULL DEFAULT 'pending',
            reason        TEXT NOT NULL DEFAULT '',
            in_shop       INTEGER NOT NULL DEFAULT 0,
            price         INTEGER NOT NULL DEFAULT 0,
            created_at    INTEGER NOT NULL,
            reviewed_by   TEXT,
            reviewed_at   INTEGER
        );
        CREATE INDEX IF NOT EXISTS custom_cosmetics_by_owner ON custom_cosmetics (owner_id);
        CREATE INDEX IF NOT EXISTS custom_cosmetics_by_status ON custom_cosmetics (status);

        CREATE TABLE IF NOT EXISTS custom_cosmetic_grants (
            cosmetic_id INTEGER NOT NULL REFERENCES custom_cosmetics(id) ON DELETE CASCADE,
            account_id  INTEGER NOT NULL REFERENCES accounts(id) ON DELETE CASCADE,
            granted_by  TEXT NOT NULL,
            granted_at  INTEGER NOT NULL,
            PRIMARY KEY (cosmetic_id, account_id)
        );

        CREATE TABLE IF NOT EXISTS custom_cosmetic_equipped (
            account_id  INTEGER PRIMARY KEY REFERENCES accounts(id) ON DELETE CASCADE,
            cosmetic_id INTEGER NOT NULL REFERENCES custom_cosmetics(id) ON DELETE CASCADE
        );

        CREATE TABLE IF NOT EXISTS cosmetic_uploads (
            account_id INTEGER NOT NULL REFERENCES accounts(id) ON DELETE CASCADE,
            at         INTEGER NOT NULL
        );
        CREATE INDEX IF NOT EXISTS cosmetic_uploads_by_account ON cosmetic_uploads (account_id, at);

        -- A cosmetic pack's files (cosmetic_packs.rs): one row per payload, of any type, so an extension can add its own.
        CREATE TABLE IF NOT EXISTS custom_cosmetic_payloads (
            id          INTEGER PRIMARY KEY AUTOINCREMENT,
            cosmetic_id INTEGER NOT NULL REFERENCES custom_cosmetics(id) ON DELETE CASCADE,
            type        TEXT NOT NULL,
            file_sha    TEXT,
            file_name   TEXT NOT NULL DEFAULT '',
            size        INTEGER NOT NULL DEFAULT 0,
            build       TEXT NOT NULL DEFAULT '',
            cl          INTEGER,
            platform    TEXT NOT NULL DEFAULT '',
            meta        TEXT NOT NULL DEFAULT '{}'
        );
        CREATE INDEX IF NOT EXISTS custom_cosmetic_payloads_by_item ON custom_cosmetic_payloads (cosmetic_id);

        CREATE TABLE IF NOT EXISTS web_loadout (
            account_id INTEGER NOT NULL REFERENCES accounts(id) ON DELETE CASCADE,
            slot       TEXT NOT NULL,
            template   TEXT NOT NULL,
            PRIMARY KEY (account_id, slot)
        );
        CREATE TABLE IF NOT EXISTS build_loadout (
            account_id INTEGER NOT NULL REFERENCES accounts(id) ON DELETE CASCADE,
            build      TEXT NOT NULL,
            slot       TEXT NOT NULL,
            template   TEXT NOT NULL,
            PRIMARY KEY (account_id, build, slot)
        );
        CREATE TABLE IF NOT EXISTS build_favorites (
            account_id INTEGER NOT NULL REFERENCES accounts(id) ON DELETE CASCADE,
            build      TEXT NOT NULL,
            template   TEXT NOT NULL,
            favorite   INTEGER NOT NULL DEFAULT 0,
            PRIMARY KEY (account_id, build, template)
        );
        CREATE TABLE IF NOT EXISTS build_variants (
            account_id INTEGER NOT NULL REFERENCES accounts(id) ON DELETE CASCADE,
            build      TEXT NOT NULL,
            template   TEXT NOT NULL,
            channel    TEXT NOT NULL,
            active     TEXT NOT NULL,
            PRIMARY KEY (account_id, build, template, channel)
        );",
    )
    .map_err(|e| format!("Couldn't set up the cosmetics tables: {e}"))?;
    // Added with cosmetic packs: an item's own template id (what a pack's assets define) and whether every player has it.
    for (column, sql) in [("template", "ALTER TABLE custom_cosmetics ADD COLUMN template TEXT"), ("everyone", "ALTER TABLE custom_cosmetics ADD COLUMN everyone INTEGER NOT NULL DEFAULT 0")] {
        let has: bool = conn
            .prepare("SELECT 1 FROM pragma_table_info('custom_cosmetics') WHERE name = ?1")
            .and_then(|mut statement| statement.exists([column]))
            .map_err(|e| format!("Couldn't read the cosmetics table: {e}"))?;
        if !has {
            conn.execute(sql, []).map_err(|e| format!("Couldn't add {column} to the cosmetics table: {e}"))?;
        }
    }
    ensure_retrora_customs(conn)
}

pub const HOPPIN_DIH_TEMPLATE: &str = "AthenaDance:EID_Hoppin";
pub const GALAXY_TRAVIS_TEMPLATE: &str = "AthenaCharacter:CID_Retrora_TravisScott_Galaxy";
pub const GALAXY_TRAVIS_BASE: &str = "AthenaCharacter:CID_703_Athena_Commando_M_Cyclone";

fn ensure_retrora_customs(conn: &Connection) -> Result<(), String> {
    conn.execute(
        "INSERT INTO custom_cosmetics (kind, base_template, template, name, source, status, everyone, created_at)
         SELECT 'emote', 'AthenaDance:EID_DanceMoves', ?1, 'Hoppin Dih', 'retrora', 'approved', 0, 0
         WHERE NOT EXISTS (SELECT 1 FROM custom_cosmetics WHERE template = ?1 AND owner_id IS NULL)",
        [HOPPIN_DIH_TEMPLATE],
    )
    .map_err(|e| format!("Couldn't register Hoppin Dih: {e}"))?;
    conn.execute(
        "UPDATE custom_cosmetics SET everyone = 0 WHERE template = ?1 AND owner_id IS NULL",
        [HOPPIN_DIH_TEMPLATE],
    )
    .map_err(|e| format!("Couldn't restrict Hoppin Dih: {e}"))?;
    conn.execute(
        "INSERT INTO custom_cosmetics (kind, base_template, template, name, source, status, everyone, created_at)
         SELECT 'outfit', ?1, ?2, 'Galaxy Travis', 'retrora', 'approved', 0, 0
         WHERE NOT EXISTS (SELECT 1 FROM custom_cosmetics WHERE template = ?2 AND owner_id IS NULL)",
        params![GALAXY_TRAVIS_BASE, GALAXY_TRAVIS_TEMPLATE],
    )
    .map_err(|e| format!("Couldn't register Galaxy Travis: {e}"))?;
    conn.execute(
        "UPDATE custom_cosmetics SET everyone = 0 WHERE template = ?1 AND owner_id IS NULL",
        [GALAXY_TRAVIS_TEMPLATE],
    )
    .map_err(|e| format!("Couldn't restrict Galaxy Travis: {e}"))?;
    for template in [HOPPIN_DIH_TEMPLATE, GALAXY_TRAVIS_TEMPLATE] {
        conn.execute(
            "INSERT OR IGNORE INTO custom_cosmetic_grants (cosmetic_id, account_id, granted_by, granted_at)
             SELECT c.id, a.id, 'retrora', 0
             FROM custom_cosmetics c, accounts a
             WHERE c.template = ?1 AND c.owner_id IS NULL AND lower(a.username) = 'hitboyxx23'",
            [template],
        )
        .map_err(|e| format!("Couldn't grant {template}: {e}"))?;
    }
    Ok(())
}

pub fn grant_owner_customs(db: &Db, account_id: i64) {
    if !has_dev_locker(db, account_id) {
        return;
    }
    let Ok(conn) = lock(db) else { return };
    let _ = ensure_retrora_customs(&conn);
}

#[derive(Debug)]
pub struct CleanPng {
    pub bytes: Vec<u8>,
    pub width: u32,
    pub height: u32,
}

struct Chunk<'a> {
    kind: [u8; 4],
    data: &'a [u8],
}

fn crc(kind: &[u8], data: &[u8]) -> u32 {
    let mut c = flate2::Crc::new();
    c.update(kind);
    c.update(data);
    c.sum()
}

fn read_chunks(bytes: &[u8]) -> Result<Vec<Chunk<'_>>, String> {
    let mut chunks = Vec::new();
    let mut at = PNG_MAGIC.len();
    loop {
        if at + 12 > bytes.len() {
            return Err("The PNG ends before its last chunk.".into());
        }
        let len = u32::from_be_bytes([bytes[at], bytes[at + 1], bytes[at + 2], bytes[at + 3]]) as usize;
        let kind = [bytes[at + 4], bytes[at + 5], bytes[at + 6], bytes[at + 7]];
        let end = at.checked_add(12).and_then(|v| v.checked_add(len)).filter(|end| *end <= bytes.len());
        let Some(end) = end else { return Err("A PNG chunk runs past the end of the file.".into()) };
        let data = &bytes[at + 8..at + 8 + len];
        let stored = u32::from_be_bytes([bytes[end - 4], bytes[end - 3], bytes[end - 2], bytes[end - 1]]);
        if stored != crc(&kind, data) {
            return Err("The PNG is damaged (a chunk checksum is wrong).".into());
        }
        chunks.push(Chunk { kind, data });
        at = end;
        if &kind == b"IEND" {
            if at != bytes.len() {
                return Err("The PNG has data after its end.".into());
            }
            return Ok(chunks);
        }
    }
}

fn channels(color_type: u8, depth: u8) -> Result<u32, String> {
    let ok = |depths: &[u8]| depths.contains(&depth);
    match color_type {
        0 if ok(&[1, 2, 4, 8, 16]) => Ok(1),
        2 if ok(&[8, 16]) => Ok(3),
        3 if ok(&[1, 2, 4, 8]) => Ok(1),
        4 if ok(&[8, 16]) => Ok(2),
        6 if ok(&[8, 16]) => Ok(4),
        _ => Err("The PNG uses a colour format that isn't valid.".into()),
    }
}

fn chunk_bytes(kind: &[u8; 4], data: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(data.len() + 12);
    out.extend_from_slice(&(data.len() as u32).to_be_bytes());
    out.extend_from_slice(kind);
    out.extend_from_slice(data);
    out.extend_from_slice(&crc(kind, data).to_be_bytes());
    out
}

pub fn validate_png(bytes: &[u8]) -> Result<CleanPng, String> {
    if bytes.len() > MAX_PNG_BYTES {
        return Err(format!("The picture is over {} KB.", MAX_PNG_BYTES / 1024));
    }
    if !bytes.starts_with(&PNG_MAGIC) {
        return Err("That file is not a PNG.".into());
    }
    let chunks = read_chunks(bytes)?;
    let header = chunks.first().filter(|c| &c.kind == b"IHDR" && c.data.len() == 13).ok_or("The PNG has no valid header.")?;
    let h = header.data;
    let width = u32::from_be_bytes([h[0], h[1], h[2], h[3]]);
    let height = u32::from_be_bytes([h[4], h[5], h[6], h[7]]);
    let (depth, color_type, compression, filter, interlace) = (h[8], h[9], h[10], h[11], h[12]);
    if !(width.is_power_of_two() && height.is_power_of_two() && width <= MAX_SIDE && height <= MAX_SIDE) {
        return Err(format!("Textures must be a power of two on each side, up to {MAX_SIDE} x {MAX_SIDE} (this one is {width} x {height})."));
    }
    if compression != 0 || filter != 0 || interlace > 1 {
        return Err("The PNG header is not valid.".into());
    }
    if interlace == 1 {
        return Err("Interlaced PNGs aren't supported. Save it again without interlacing.".into());
    }
    let per_pixel = channels(color_type, depth)?;
    let palette = chunks.iter().find(|c| &c.kind == b"PLTE");
    if color_type == 3 && palette.is_none() {
        return Err("The PNG uses a palette but has none.".into());
    }
    let compressed: Vec<u8> = chunks.iter().filter(|c| &c.kind == b"IDAT").flat_map(|c| c.data.iter().copied()).collect();
    if compressed.is_empty() {
        return Err("The PNG has no image data.".into());
    }
    let row = (width as u64 * per_pixel as u64 * depth as u64).div_ceil(8);
    let expected = (row + 1) * height as u64;
    let mut pixels = Vec::new();
    flate2::read::ZlibDecoder::new(compressed.as_slice())
        .take(expected + 1)
        .read_to_end(&mut pixels)
        .map_err(|_| "The PNG's image data can't be decoded.".to_string())?;
    if pixels.len() as u64 != expected {
        return Err("The PNG's image data is the wrong size for its dimensions.".into());
    }
    if pixels.chunks(row as usize + 1).any(|line| line[0] > 4) {
        return Err("The PNG's image data is not valid.".into());
    }
    let mut clean = PNG_MAGIC.to_vec();
    clean.extend(chunk_bytes(b"IHDR", header.data));
    for kind in [b"PLTE", b"tRNS"] {
        if let Some(c) = chunks.iter().find(|c| &c.kind == kind) {
            clean.extend(chunk_bytes(kind, c.data));
        }
    }
    clean.extend(chunk_bytes(b"IDAT", &compressed));
    clean.extend(chunk_bytes(b"IEND", &[]));
    Ok(CleanPng { bytes: clean, width, height })
}

pub fn decode_base64_png(text: &str) -> Result<Vec<u8>, String> {
    use base64::Engine;
    let raw = text.trim();
    let raw = raw.split_once("base64,").map(|(_, b)| b).unwrap_or(raw);
    if raw.len() > MAX_PNG_BYTES / 3 * 4 + 8 {
        return Err(format!("The picture is over {} KB.", MAX_PNG_BYTES / 1024));
    }
    base64::engine::general_purpose::STANDARD.decode(raw).map_err(|_| "The picture was not sent as base64.".to_string())
}

pub fn kind_of_template(template: &str) -> Option<&'static str> {
    let (prefix, id) = template.split_once(':')?;
    if id.is_empty() || id.len() > 96 || !id.chars().all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-') {
        return None;
    }
    KINDS.iter().find(|(_, p, _)| *p == prefix).map(|(k, _, _)| *k)
}

fn valid_kind(kind: &str) -> bool {
    KINDS.iter().any(|(k, _, _)| *k == kind)
}

fn pc_slot(kind: &str) -> Option<&'static str> {
    KINDS.iter().find(|(k, _, _)| *k == kind).map(|(_, _, s)| *s).filter(|s| !s.is_empty())
}

fn clean_text(text: &str, max: usize) -> Option<String> {
    let t = text.trim();
    (t.chars().count() <= max && !t.chars().any(char::is_control)).then(|| t.to_string())
}

fn valid_name(name: &str) -> Option<String> {
    clean_text(name, 40).filter(|n| !n.is_empty())
}

#[derive(Serialize, Clone)]
pub struct LockerItem {
    pub template: String,
    pub kind: &'static str,
    pub name: String,
}

fn data_name(id: &str) -> Option<String> {
    static DOCS: std::sync::OnceLock<(Value, Value)> = std::sync::OnceLock::new();
    let (cosmetics, banners) = DOCS.get_or_init(|| {
        (serde_json::from_str(COSMETICS_JSON).unwrap_or(Value::Null), serde_json::from_str(BANNERS_JSON).unwrap_or(Value::Null))
    });
    let tidy = |s: &str| s.chars().next().is_some_and(|c| c.is_ascii_uppercase()).then(|| s.to_string());
    if let Some(name) = cosmetics["cosmetics"][id]["display"].as_str().and_then(tidy) {
        return Some(name);
    }
    banners["icons"].as_array()?.iter().find(|b| b["row"] == id).and_then(|b| b["name"].as_str()).map(str::to_string)
}

pub fn free_locker() -> &'static Vec<LockerItem> {
    static ITEMS: std::sync::OnceLock<Vec<LockerItem>> = std::sync::OnceLock::new();
    ITEMS.get_or_init(|| {
        crate::og::free_locker_templates()
            .into_iter()
            .chain(std::iter::once(("AthenaMusicPack:Retrora_Default".to_string(), "Classic Lobby".to_string())))
            .filter_map(|(template, shop_name)| {
                let kind = kind_of_template(&template)?;
                let id = template.split_once(':').map(|(_, id)| id).unwrap_or("");
                let name = if shop_name.is_empty() { data_name(id).unwrap_or_else(|| id.replace('_', " ")) } else { shop_name };
                Some(LockerItem { template, kind, name })
            })
            .collect()
    })
}

fn in_free_locker(template: &str) -> bool {
    free_locker().iter().any(|i| i.template == template)
}

#[derive(Serialize, Clone, Debug)]
pub struct Custom {
    pub id: i64,
    pub owner: Option<String>,
    pub kind: String,
    pub base: String,
    pub name: String,
    pub description: String,
    pub rarity: String,
    pub source: String,
    pub status: String,
    pub reason: String,
    pub in_shop: bool,
    pub price: i64,
    pub width: i64,
    pub height: i64,
    pub created_at: i64,
    pub texture_url: Option<String>,
    /// The item's own template id, from a cosmetic pack whose assets define it; `None` wears `base`.
    pub template: Option<String>,
    /// Every player has it (a pack an admin gives to everyone).
    pub everyone: bool,
    #[serde(skip)]
    pub owner_id: Option<i64>,
    #[serde(skip)]
    pub texture_sha: Option<String>,
}

const SELECT: &str = "SELECT c.id, c.owner_id, a.username, c.kind, c.base_template, c.name, c.description, c.rarity, c.source, c.status,
    c.reason, c.in_shop, c.price, c.width, c.height, c.created_at, c.texture_sha, c.template, c.everyone
    FROM custom_cosmetics c LEFT JOIN accounts a ON a.id = c.owner_id";

fn row_to_custom(r: &rusqlite::Row) -> rusqlite::Result<Custom> {
    let id: i64 = r.get(0)?;
    let status: String = r.get(9)?;
    let texture_sha: Option<String> = r.get(16)?;
    let texture_url = (status == "approved" && texture_sha.is_some()).then(|| format!("/api/v1/cosmetics/texture/{id}"));
    Ok(Custom {
        id,
        owner_id: r.get(1)?,
        owner: r.get(2)?,
        kind: r.get(3)?,
        base: r.get(4)?,
        name: r.get(5)?,
        description: r.get(6)?,
        rarity: r.get(7)?,
        source: r.get(8)?,
        status,
        reason: r.get(10)?,
        in_shop: r.get::<_, i64>(11)? != 0,
        price: r.get(12)?,
        width: r.get(13)?,
        height: r.get(14)?,
        created_at: r.get(15)?,
        texture_url,
        texture_sha,
        template: r.get(17)?,
        everyone: r.get::<_, i64>(18)? != 0,
    })
}

fn lock(db: &Db) -> Result<std::sync::MutexGuard<'_, Connection>, String> {
    db.lock().map_err(|_| "Database is unavailable".to_string())
}

fn query(conn: &Connection, filter: &str, args: &[&dyn rusqlite::ToSql]) -> Result<Vec<Custom>, String> {
    let sql = format!("{SELECT} {filter}");
    let mut stmt = conn.prepare(&sql).map_err(|e| format!("Couldn't read cosmetics: {e}"))?;
    let rows = stmt.query_map(args, row_to_custom).map_err(|e| format!("Couldn't read cosmetics: {e}"))?;
    rows.collect::<rusqlite::Result<Vec<_>>>().map_err(|e| format!("Couldn't read cosmetics: {e}"))
}

pub fn by_id(db: &Db, id: i64) -> Result<Option<Custom>, String> {
    let conn = lock(db)?;
    Ok(query(&conn, "WHERE c.id = ?1", &[&id])?.into_iter().next())
}

pub fn owned_by(db: &Db, account_id: i64) -> Result<Vec<Custom>, String> {
    let conn = lock(db)?;
    query(&conn, "WHERE c.owner_id = ?1 ORDER BY c.id DESC", &[&account_id])
}

pub fn granted_to(db: &Db, account_id: i64) -> Result<Vec<Custom>, String> {
    let conn = lock(db)?;
    query(
        &conn,
        "JOIN custom_cosmetic_grants g ON g.cosmetic_id = c.id WHERE g.account_id = ?1 AND c.status = 'approved' ORDER BY c.id DESC",
        &[&account_id],
    )
}

pub fn list(db: &Db, status: Option<&str>) -> Result<Vec<Custom>, String> {
    let conn = lock(db)?;
    match status.filter(|s| *s != "all") {
        Some(s) => query(&conn, "WHERE c.status = ?1 ORDER BY c.id DESC LIMIT 500", &[&s]),
        None => query(&conn, "ORDER BY c.id DESC LIMIT 500", &[]),
    }
}

pub fn upload_allowed(conn: &Connection, account_id: i64, now: i64) -> Result<(), (StatusCode, &'static str, String)> {
    let count = |sql: &str, args: &[&dyn rusqlite::ToSql]| conn.query_row(sql, args, |r| r.get::<_, i64>(0)).unwrap_or(i64::MAX);
    if count("SELECT COUNT(*) FROM custom_cosmetics WHERE owner_id = ?1", &[&account_id]) >= MAX_ITEMS_PER_ACCOUNT {
        return Err((StatusCode::CONFLICT, "limit", format!("You can keep up to {MAX_ITEMS_PER_ACCOUNT} custom skins. Delete one first.")));
    }
    let since = now - 3600;
    if count("SELECT COUNT(*) FROM cosmetic_uploads WHERE account_id = ?1 AND at > ?2", &[&account_id, &since]) >= UPLOADS_PER_HOUR {
        return Err((StatusCode::TOO_MANY_REQUESTS, "rate", format!("You can upload {UPLOADS_PER_HOUR} skins an hour. Try again later.")));
    }
    Ok(())
}

fn texture_dir(storage: &FsPath) -> PathBuf {
    storage.join("cosmetics")
}

fn texture_path(storage: &FsPath, sha: &str) -> Option<PathBuf> {
    (sha.len() == 64 && sha.chars().all(|c| c.is_ascii_hexdigit())).then(|| texture_dir(storage).join(format!("{sha}.png")))
}

fn store_texture(storage: &FsPath, png: &[u8]) -> Result<String, String> {
    use sha2::{Digest, Sha256};
    let sha: String = Sha256::digest(png).iter().map(|b| format!("{b:02x}")).collect();
    let path = texture_path(storage, &sha).ok_or("Couldn't name the texture.")?;
    if !path.exists() {
        std::fs::create_dir_all(texture_dir(storage)).map_err(|e| format!("Couldn't create the texture folder: {e}"))?;
        let temp = path.with_extension("part");
        std::fs::write(&temp, png).and_then(|_| std::fs::rename(&temp, &path)).map_err(|e| format!("Couldn't save the texture: {e}"))?;
    }
    Ok(sha)
}

fn drop_texture_if_unused(db: &Db, storage: &FsPath, sha: Option<&str>) {
    let Some(sha) = sha else { return };
    let used = lock(db)
        .ok()
        .and_then(|c| c.query_row("SELECT COUNT(*) FROM custom_cosmetics WHERE texture_sha = ?1", [sha], |r| r.get::<_, i64>(0)).ok())
        .unwrap_or(1);
    if used == 0 {
        if let Some(path) = texture_path(storage, sha) {
            let _ = std::fs::remove_file(path);
        }
    }
}

pub fn texture_bytes(storage: &FsPath, item: &Custom) -> Option<Vec<u8>> {
    std::fs::read(texture_path(storage, item.texture_sha.as_deref()?)?).ok()
}

pub struct NewItem {
    pub owner_id: Option<i64>,
    pub kind: String,
    pub base: String,
    pub name: String,
    pub description: String,
    pub rarity: String,
    pub source: &'static str,
    pub png: Option<CleanPng>,
    pub in_shop: bool,
    pub price: i64,
}

pub fn insert(db: &Db, storage: &FsPath, item: NewItem) -> Result<i64, String> {
    let sha = item.png.as_ref().map(|p| store_texture(storage, &p.bytes)).transpose()?;
    let (w, h) = item.png.as_ref().map(|p| (p.width as i64, p.height as i64)).unwrap_or((0, 0));
    let status = if item.owner_id.is_none() { "approved" } else { "pending" };
    let now = db::now();
    let conn = lock(db)?;
    conn.execute(
        "INSERT INTO custom_cosmetics (owner_id, kind, base_template, name, description, rarity, texture_sha, width, height, source, status, in_shop, price, created_at)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14)",
        params![item.owner_id, item.kind, item.base, item.name, item.description, item.rarity, sha, w, h, item.source, status, item.in_shop as i64, item.price, now],
    )
    .map_err(|e| format!("Couldn't save the cosmetic: {e}"))?;
    let id = conn.last_insert_rowid();
    if let Some(owner) = item.owner_id {
        conn.execute("INSERT INTO cosmetic_uploads (account_id, at) VALUES (?1, ?2)", params![owner, now]).ok();
    }
    Ok(id)
}

pub fn review(db: &Db, id: i64, approve: bool, by: &str, reason: &str) -> Result<bool, String> {
    let conn = lock(db)?;
    let status = if approve { "approved" } else { "rejected" };
    let changed = conn
        .execute(
            "UPDATE custom_cosmetics SET status = ?1, reason = ?2, reviewed_by = ?3, reviewed_at = ?4 WHERE id = ?5 AND owner_id IS NOT NULL AND status != ?1",
            params![status, reason.chars().take(200).collect::<String>(), by, db::now(), id],
        )
        .map_err(|e| format!("Couldn't review the cosmetic: {e}"))?;
    if !approve {
        conn.execute("DELETE FROM custom_cosmetic_equipped WHERE cosmetic_id = ?1", [id]).ok();
    }
    Ok(changed > 0)
}

pub fn grant(db: &Db, id: i64, account_id: i64, by: &str) -> Result<bool, String> {
    let conn = lock(db)?;
    let admin_item: bool = conn
        .query_row("SELECT owner_id IS NULL FROM custom_cosmetics WHERE id = ?1", [id], |r| r.get(0))
        .optional()
        .map_err(|e| format!("Couldn't read the cosmetic: {e}"))?
        .ok_or("There is no such cosmetic.")?;
    if !admin_item {
        return Err("Only items made by an admin can be granted.".into());
    }
    let n = conn
        .execute(
            "INSERT OR IGNORE INTO custom_cosmetic_grants (cosmetic_id, account_id, granted_by, granted_at) VALUES (?1, ?2, ?3, ?4)",
            params![id, account_id, by, db::now()],
        )
        .map_err(|e| format!("Couldn't grant the cosmetic: {e}"))?;
    Ok(n > 0)
}

pub fn revoke(db: &Db, id: i64, account_id: i64) -> Result<bool, String> {
    let conn = lock(db)?;
    conn.execute("DELETE FROM custom_cosmetic_equipped WHERE cosmetic_id = ?1 AND account_id = ?2", params![id, account_id]).ok();
    conn.execute("DELETE FROM custom_cosmetic_grants WHERE cosmetic_id = ?1 AND account_id = ?2", params![id, account_id])
        .map(|n| n > 0)
        .map_err(|e| format!("Couldn't take the cosmetic back: {e}"))
}

pub fn set_shop(db: &Db, id: i64, in_shop: bool, price: i64) -> Result<bool, String> {
    if !(0..=10_000).contains(&price) {
        return Err("Prices are 0 to 10000 V-Bucks.".into());
    }
    // A bought item is kept in the player's profile for every build they play, and a build without the pack's assets crashes on it.
    if in_shop && by_id(db, id)?.is_some_and(|c| c.template.is_some()) {
        return Err("An item with its own assets (from a cosmetic pack) is given to players, not sold: the shop would put it in builds that cannot load it.".into());
    }
    let conn = lock(db)?;
    conn.execute(
        "UPDATE custom_cosmetics SET in_shop = ?1, price = ?2 WHERE id = ?3 AND owner_id IS NULL",
        params![in_shop as i64, price, id],
    )
    .map(|n| n > 0)
    .map_err(|e| format!("Couldn't change the shop: {e}"))
}

pub fn remove(db: &Db, storage: &FsPath, id: i64) -> Result<bool, String> {
    let sha = by_id(db, id)?.and_then(|c| c.texture_sha);
    let gone = lock(db)?
        .execute("DELETE FROM custom_cosmetics WHERE id = ?1", [id])
        .map_err(|e| format!("Couldn't delete the cosmetic: {e}"))?
        > 0;
    drop_texture_if_unused(db, storage, sha.as_deref());
    Ok(gone)
}

/// What a player's game is given of the custom items, for a build: an item from a pack is its own template where `has_assets` says
/// that build has the pack's assets, else its base (a granted item) or nothing (an item for everyone). A template the build has no
/// asset for crashes 1.8.1 (its shop and locker cards load the item), so it never reaches a build without the pack.
pub fn granted_for_build(db: &Db, account_id: i64, has_assets: &dyn Fn(&Custom) -> bool) -> Vec<String> {
    let mut items = granted_to(db, account_id).unwrap_or_default();
    let everyone = lock(db).ok().and_then(|conn| query(&conn, "WHERE c.everyone = 1 AND c.status = 'approved' AND c.owner_id IS NULL", &[]).ok()).unwrap_or_default();
    let granted: Vec<i64> = items.iter().map(|c| c.id).collect();
    items.extend(everyone.into_iter().filter(|c| !granted.contains(&c.id)));
    let mut out = Vec::new();
    for item in items.into_iter().filter(|c| c.owner_id.is_none()) {
        let wear = match &item.template {
            Some(template) if has_assets(&item) => Some(template.clone()),
            Some(_) if !granted.contains(&item.id) => None,
            _ => Some(item.base.clone()),
        };
        if let Some(t) = wear.filter(|t| !out.contains(t)) {
            out.push(t);
        }
    }
    out
}

pub fn granted_templates(db: &Db, account_id: i64) -> Vec<String> {
    granted_to(db, account_id).unwrap_or_default().into_iter().filter(|c| c.owner_id.is_none()).map(|c| c.template.unwrap_or(c.base)).collect()
}

pub(crate) fn has_dev_locker(db: &Db, account_id: i64) -> bool {
    crate::db::account_by_id(db, account_id).ok().flatten()
        .is_some_and(|account| account.username.eq_ignore_ascii_case("hitboyxx23"))
}

pub(crate) fn game_owned_items(db: &Db, account_id: i64) -> Result<Vec<LockerItem>, String> {
    let settings = crate::player_settings::load(db, account_id)?;
    let dev_locker = has_dev_locker(db, account_id);
    let account = crate::og::render_account_id(account_id);
    let connection = lock(db)?;
    connection.execute_batch(
        "CREATE TABLE IF NOT EXISTS mcp_profiles (
            account TEXT NOT NULL,
            profile_id TEXT NOT NULL,
            body TEXT NOT NULL,
            PRIMARY KEY (account, profile_id)
        );",
    ).map_err(|error| format!("Couldn't prepare purchased Locker data: {error}"))?;
    let mut statement = connection.prepare(
        "SELECT body FROM mcp_profiles WHERE account IN (?1, ?2) AND profile_id = 'athena'",
    ).map_err(|error| format!("Couldn't prepare purchased Locker items: {error}"))?;
    let rows = statement.query_map(rusqlite::params![account, format!("{account}@modern")], |row| row.get::<_, String>(0))
        .map_err(|error| format!("Couldn't read purchased Locker items: {error}"))?;
    let mut templates = if dev_locker {
        crate::og::owner_locker_catalog()
    } else if settings.cosmetics == "all" {
        crate::og::all_cosmetics()
    } else {
        Vec::new()
    };
    for row in rows {
        let raw = row.map_err(|error| format!("Couldn't read purchased Locker items: {error}"))?;
        let profile: Value = serde_json::from_str(&raw).map_err(|error| format!("Purchased Locker data is invalid: {error}"))?;
        templates.extend(profile["items"].as_object().into_iter().flat_map(|items| items.values())
            .filter_map(crate::mcp::persistent_locker_template).map(str::to_owned));
    }
    drop(statement);
    templates.extend(
        query(
            &connection,
            "JOIN custom_cosmetic_grants g ON g.cosmetic_id = c.id WHERE g.account_id = ?1 AND c.status = 'approved' AND c.owner_id IS NULL",
            &[&account_id],
        )?
        .into_iter()
        .map(|item| item.template.unwrap_or(item.base)),
    );
    let custom_names = retrora_custom_names(&connection);
    drop(connection);
    let mut seen = std::collections::HashSet::new();
    templates.retain(|template| seen.insert(template.to_ascii_lowercase()));
    let mut owned = templates.into_iter().filter_map(|template| {
        let kind = kind_of_template(&template)?;
        let id = template.split_once(':').map(|(_, id)| id).unwrap_or(&template);
        let name = custom_names.get(&template.to_ascii_lowercase()).cloned()
            .or_else(|| data_name(id))
            .unwrap_or_else(|| id.replace('_', " "));
        Some(LockerItem { template, kind, name })
    }).collect::<Vec<_>>();
    owned.sort_by(|left, right| left.name.cmp(&right.name).then_with(|| left.template.cmp(&right.template)));
    Ok(owned)
}

fn retrora_custom_names(conn: &Connection) -> std::collections::HashMap<String, String> {
    let Ok(mut statement) = conn.prepare(
        "SELECT template, name FROM custom_cosmetics
         WHERE owner_id IS NULL AND status = 'approved' AND template IS NOT NULL AND name <> ''",
    ) else {
        return std::collections::HashMap::new();
    };
    statement
        .query_map([], |row| Ok((row.get::<_, String>(0)?.to_ascii_lowercase(), row.get::<_, String>(1)?)))
        .map(|rows| rows.filter_map(Result::ok).collect())
        .unwrap_or_default()
}

fn shop_items(db: &Db) -> Vec<Custom> {
    lock(db)
        .ok()
        .and_then(|conn| query(&conn, "WHERE c.owner_id IS NULL AND c.status = 'approved' AND c.in_shop = 1 ORDER BY c.id", &[]).ok())
        .unwrap_or_default()
}

pub fn shop_offer(db: &Db, offer_id: &str) -> Option<crate::mcp::Offer> {
    shop_offer_item(db, offer_id).map(|c| crate::mcp::Offer { price: c.price, template_id: c.base, vbucks: 0, extra_grants: Vec::new() })
}

pub(crate) fn shop_offer_item(db: &Db, offer_id: &str) -> Option<Custom> {
    let id: i64 = offer_id.strip_prefix("offer-custom-")?.parse().ok()?;
    by_id(db, id).ok().flatten().filter(|item| {
        item.owner_id.is_none() && item.status == "approved" && item.in_shop
    })
}

fn rarity_title(rarity: &str) -> String {
    let mut chars = rarity.chars();
    chars.next().map(|c| c.to_ascii_uppercase().to_string() + chars.as_str()).unwrap_or_default()
}

pub fn shop_entry(item: &Custom) -> Value {
    json!({
        "offerId": format!("offer-custom-{}", item.id),
        "devName": format!("RETRORA CUSTOM {}", item.name),
        "offerType": "StaticPrice",
        "prices": [{
            "currencyType": "MtxCurrency",
            "currencySubType": "Currency",
            "dynamicRegularPrice": -1,
            "regularPrice": item.price,
            "finalPrice": item.price,
            "saleExpiration": "9999-12-31T23:59:59.999Z",
            "basePrice": item.price,
        }],
        "giftInfo": { "bIsEnabled": true, "forcedGiftBoxTemplateId": "", "purchaseRequirements": [], "giftRecordIds": [] },
        "fulfillmentIds": [],
        "bannerOverride": "",
        "filterWeight": 0,
        "categories": [],
        "dailyLimit": -1,
        "weeklyLimit": -1,
        "monthlyLimit": -1,
        "refundable": true,
        "appStoreId": [],
        "requirements": [{ "requirementType": "DenyOnItemOwnership", "requiredId": item.base, "minQuantity": 1 }],
        "metaInfo": [{ "key": "Rarity", "value": rarity_title(&item.rarity) }],
        "catalogGroup": "",
        "catalogGroupPriority": 0,
        "sortPriority": 0,
        "title": item.name,
        "shortDescription": "",
        "description": if item.description.is_empty() { item.name.clone() } else { item.description.clone() },
        "displayAssetPath": "",
        "itemGrants": [{ "templateId": item.base, "quantity": 1 }],
    })
}

pub fn add_shop_offers(db: &Db, fronts: &mut Value) {
    let items = shop_items(db);
    if items.is_empty() {
        return;
    }
    let Some(daily) = fronts.as_array_mut().and_then(|a| a.iter_mut().find(|f| f["name"] == "BRDailyStorefront")) else { return };
    if let Some(entries) = daily["catalogEntries"].as_array_mut() {
        entries.extend(items.iter().map(shop_entry));
    }
}

fn loadout(db: &Db, account_id: i64) -> Result<serde_json::Map<String, Value>, String> {
    let conn = lock(db)?;
    let mut stmt = conn.prepare("SELECT slot, template FROM web_loadout WHERE account_id = ?1").map_err(|e| format!("Couldn't read the loadout: {e}"))?;
    let rows = stmt
        .query_map([account_id], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)))
        .map_err(|e| format!("Couldn't read the loadout: {e}"))?;
    Ok(rows.flatten().map(|(s, t)| (s, Value::String(t))).collect())
}

#[derive(Default, Deserialize)]
struct LoadoutQuery {
    build: Option<String>,
}

impl LoadoutQuery {
    fn release(&self) -> Result<Option<&str>, Response> {
        match self.build.as_deref() {
            None => Ok(None),
            Some(build @ ("1.8.1" | "12.00" | "12.41" | "28.01")) => Ok(Some(build)),
            Some(_) => Err(problem(StatusCode::BAD_REQUEST, "build", "That build does not support locker sync.")),
        }
    }
}

pub(crate) fn read_loadout(db: &Db, account_id: i64, build: Option<&str>) -> Result<serde_json::Map<String, Value>, String> {
    let Some(build) = build else { return loadout(db, account_id) };
    let conn = lock(db)?;
    let read_error = |e| format!("Couldn't read the build loadout: {e}");
    let mut stmt = conn.prepare("SELECT slot, template FROM build_loadout WHERE account_id = ?1 AND build = ?2").map_err(read_error)?;
    let rows = stmt.query_map(params![account_id, build], |r| Ok((r.get::<_, String>(0)?, Value::String(r.get(1)?)))).map_err(read_error)?;
    rows.collect::<Result<_, _>>().map_err(read_error)
}

fn equipped_custom(db: &Db, account_id: i64) -> Option<Custom> {
    let id: i64 = lock(db).ok()?.query_row("SELECT cosmetic_id FROM custom_cosmetic_equipped WHERE account_id = ?1", [account_id], |r| r.get(0)).ok()?;
    by_id(db, id).ok().flatten().filter(|c| c.status == "approved" && c.texture_sha.is_some())
}

fn may_wear(db: &Db, account: &Account, item: &Custom) -> bool {
    if item.status != "approved" || item.texture_sha.is_none() {
        return false;
    }
    match item.owner_id {
        Some(owner) => owner == account.id,
        None => granted_to(db, account.id).unwrap_or_default().iter().any(|c| c.id == item.id),
    }
}

pub fn router() -> Router<AppState> {
    Router::new()
        .route("/api/v1/cosmetics/locker", get(locker))
        .route("/api/v1/cosmetics/loadout", post(set_loadout))
        .route("/api/v1/cosmetics/favorite", post(set_build_favorite))
        .route("/api/v1/cosmetics/equipped", get(equipped))
        .route("/api/v1/cosmetics/mine", get(mine))
        .route("/api/v1/cosmetics/custom", post(upload).layer(DefaultBodyLimit::max(2 * 1024 * 1024)))
        .route("/api/v1/cosmetics/custom/{id}", axum::routing::delete(delete_mine))
        .route("/api/v1/cosmetics/custom/{id}/texture", get(private_texture))
        .route("/api/v1/cosmetics/custom/{id}/equip", post(equip))
        .route("/api/v1/cosmetics/custom/{id}/report", post(report))
        .route("/api/v1/cosmetics/unequip", post(unequip))
        .route("/api/v1/cosmetics/texture/{id}", get(public_texture))
        .route("/api/v1/admin/cosmetics", get(admin_list).post(admin_create).layer(DefaultBodyLimit::max(2 * 1024 * 1024)))
        .route("/api/v1/admin/cosmetics/{id}", axum::routing::delete(admin_delete))
        .route("/api/v1/admin/cosmetics/{id}/approve", post(admin_approve))
        .route("/api/v1/admin/cosmetics/{id}/reject", post(admin_reject))
        .route("/api/v1/admin/cosmetics/{id}/grant", post(admin_grant))
        .route("/api/v1/admin/cosmetics/{id}/revoke", post(admin_revoke))
        .route("/api/v1/admin/cosmetics/{id}/shop", post(admin_shop))
        .route("/api/v1/admin/cosmetics/{id}/texture", get(admin_texture))
}

fn database(e: String) -> Response {
    problem(StatusCode::INTERNAL_SERVER_ERROR, "database", e)
}

fn not_found() -> Response {
    problem(StatusCode::NOT_FOUND, "cosmetic", "There is no such cosmetic.")
}

fn png_response(bytes: Vec<u8>, cache: &'static str) -> Response {
    (
        [
            (header::CONTENT_TYPE, "image/png"),
            (header::CACHE_CONTROL, cache),
            (header::X_CONTENT_TYPE_OPTIONS, "nosniff"),
            (header::HeaderName::from_static("cross-origin-resource-policy"), "cross-origin"),
        ],
        bytes,
    )
        .into_response()
}

async fn locker(State(state): State<AppState>, headers: HeaderMap, Query(query): Query<LoadoutQuery>) -> Response {
    let account = match state.authenticate(&headers) {
        Ok(a) => a,
        Err(r) => return r,
    };
    let granted = match granted_to(&state.db, account.id) {
        Ok(g) => g,
        Err(e) => return database(e),
    };
    let mut owned = match game_owned_items(&state.db, account.id) {
        Ok(items) => items,
        Err(error) => return database(error),
    };
    for grant in granted.iter().filter(|grant| grant.owner_id.is_none()) {
        let template = grant.template.as_deref().unwrap_or(&grant.base);
        let Some(kind) = kind_of_template(template) else { continue };
        if !owned.iter().any(|item| item.template.eq_ignore_ascii_case(template)) {
            owned.push(LockerItem { template: template.to_owned(), kind, name: grant.name.clone() });
        }
    }
    let build = match query.release() { Ok(build) => build, Err(response) => return response };
    let loadout = match read_loadout(&state.db, account.id, build) {
        Ok(loadout) => loadout,
        Err(error) => return database(error),
    };
    let favorites = build.map(|b| read_build_favorites(&state.db, account.id, b)).unwrap_or_else(|| Ok(std::collections::HashSet::new()));
    let favorites = match favorites { Ok(f) => f, Err(error) => return database(error) };
    let saved_variants = build.map(|b| read_build_variants(&state.db, account.id, b)).unwrap_or_else(|| Ok(std::collections::HashMap::new()));
    let saved_variants = match saved_variants { Ok(v) => v, Err(error) => return database(error) };
    let owned_variants = if build.is_some() {
        read_mcp_owned_variants(&state.db, account.id)
    } else {
        std::collections::HashMap::new()
    };
    let decorate = |item: &LockerItem| -> Value {
        let mut obj = serde_json::Map::new();
        obj.insert("template".into(), json!(item.template));
        obj.insert("kind".into(), json!(item.kind));
        obj.insert("name".into(), json!(item.name));
        if build.is_some() {
            obj.insert("favorite".into(), json!(favorites.contains(&item.template.to_ascii_lowercase())));
            if let Some(mcp_vars) = owned_variants.get(&item.template.to_ascii_lowercase()) {
                let mut merged = Vec::new();
                for v in mcp_vars {
                    let active = saved_variants
                        .get(&item.template.to_ascii_lowercase())
                        .and_then(|m| m.get(&v.channel))
                        .filter(|chosen| v.owned.iter().any(|o| o == *chosen))
                        .cloned()
                        .unwrap_or_else(|| v.active.clone());
                    merged.push(json!({ "channel": v.channel, "active": active, "owned": v.owned }));
                }
                if !merged.is_empty() {
                    obj.insert("variants".into(), Value::Array(merged));
                }
            }
        }
        Value::Object(obj)
    };
    let free_json: Vec<Value> = free_locker().iter().map(decorate).collect();
    let owned_json: Vec<Value> = owned.iter().map(decorate).collect();
    Json(json!({
        "free": free_json,
        "owned": owned_json,
        "granted": granted,
        "loadout": loadout,
        "equipped_custom": build.is_none().then(|| equipped_custom(&state.db, account.id).map(|c| c.id)).flatten(),
        "limits": { "max_items": MAX_ITEMS_PER_ACCOUNT, "uploads_per_hour": UPLOADS_PER_HOUR, "max_bytes": MAX_PNG_BYTES, "max_side": MAX_SIDE },
    }))
    .into_response()
}

#[derive(Clone)]
struct McpVariantDef {
    channel: String,
    active: String,
    owned: Vec<String>,
}

fn valid_variant_token(s: &str) -> bool {
    !s.is_empty() && s.len() <= 64 && s.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_')
}

fn read_build_favorites(db: &Db, account_id: i64, build: &str) -> Result<std::collections::HashSet<String>, String> {
    let conn = lock(db)?;
    let read_error = |e| format!("Couldn't read favorites: {e}");
    let mut stmt = conn.prepare("SELECT template FROM build_favorites WHERE account_id = ?1 AND build = ?2 AND favorite = 1").map_err(read_error)?;
    let rows = stmt.query_map(params![account_id, build], |r| Ok(r.get::<_, String>(0)?.to_ascii_lowercase())).map_err(read_error)?;
    rows.collect::<Result<_, _>>().map_err(read_error)
}

fn read_build_variants(db: &Db, account_id: i64, build: &str) -> Result<std::collections::HashMap<String, std::collections::HashMap<String, String>>, String> {
    let conn = lock(db)?;
    let read_error = |e| format!("Couldn't read saved variants: {e}");
    let mut stmt = conn.prepare("SELECT template, channel, active FROM build_variants WHERE account_id = ?1 AND build = ?2").map_err(read_error)?;
    let rows = stmt.query_map(params![account_id, build], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?, r.get::<_, String>(2)?))).map_err(read_error)?;
    let mut out: std::collections::HashMap<String, std::collections::HashMap<String, String>> = std::collections::HashMap::new();
    for row in rows {
        let (tpl, ch, act) = row.map_err(read_error)?;
        out.entry(tpl.to_ascii_lowercase()).or_default().insert(ch, act);
    }
    Ok(out)
}

fn read_mcp_owned_variants(db: &Db, account_id: i64) -> std::collections::HashMap<String, Vec<McpVariantDef>> {
    let mut out = std::collections::HashMap::new();
    let aid = crate::og::render_account_id(account_id);
    let raw: Option<String> = lock(db).ok().and_then(|conn| {
        conn.query_row("SELECT body FROM mcp_profiles WHERE account = ?1 AND profile_id = 'athena'", [aid], |r| r.get(0)).ok()
    });
    let Some(body) = raw.and_then(|s| serde_json::from_str::<Value>(&s).ok()) else { return out };
    let Some(items) = body["items"].as_object() else { return out };
    for (id, item) in items {
        let tpl = item["templateId"].as_str().unwrap_or(id);
        let Some(variants) = item["attributes"]["variants"].as_array() else { continue };
        let mut parsed = Vec::new();
        for v in variants {
            let Some(channel) = v["channel"].as_str().filter(|s| valid_variant_token(s)) else { continue };
            let Some(owned_arr) = v["owned"].as_array() else { continue };
            let owned: Vec<String> = owned_arr.iter().filter_map(|x| x.as_str()).filter(|s| valid_variant_token(s)).map(str::to_string).collect();
            if owned.is_empty() { continue }
            let active = v["active"].as_str().filter(|a| owned.iter().any(|o| o == a)).map(str::to_string).unwrap_or_else(|| owned[0].clone());
            parsed.push(McpVariantDef { channel: channel.to_string(), active, owned });
        }
        if !parsed.is_empty() {
            out.insert(tpl.to_ascii_lowercase(), parsed);
        }
    }
    out
}

#[derive(Deserialize, Serialize, Clone)]
struct VariantChoice {
    channel: String,
    active: String,
}

#[derive(Deserialize)]
struct LoadoutBody {
    slot: String,
    #[serde(default)]
    template: String,
    #[serde(default)]
    variants: Option<Vec<VariantChoice>>,
}

#[derive(Deserialize)]
struct FavoriteBody {
    template: String,
    favorite: bool,
}

async fn set_build_favorite(State(state): State<AppState>, headers: HeaderMap, Query(query): Query<LoadoutQuery>, Json(body): Json<FavoriteBody>) -> Response {
    let account = match state.authenticate(&headers) {
        Ok(a) => a,
        Err(r) => return r,
    };
    let Some(build) = (match query.release() { Ok(build) => build, Err(response) => return response }) else {
        return problem(StatusCode::BAD_REQUEST, "build", "A build query parameter is required.");
    };
    let template = body.template.trim();
    if kind_of_template(template).is_none() {
        return problem(StatusCode::BAD_REQUEST, "template", "That is not a valid Locker item.");
    }
    let granted = granted_templates(&state.db, account.id).iter().any(|t| t == template);
    let owned = match game_owned_items(&state.db, account.id) {
        Ok(items) => items.iter().any(|item| item.template == template),
        Err(error) => return database(error),
    };
    if !(in_free_locker(template) || granted || owned) {
        return problem(StatusCode::BAD_REQUEST, "template", "That item isn't in your Locker.");
    }
    let saved = lock(&state.db).and_then(|conn| {
        conn.execute(
            "INSERT INTO build_favorites (account_id, build, template, favorite) VALUES (?1, ?2, ?3, ?4)
             ON CONFLICT(account_id, build, template) DO UPDATE SET favorite = excluded.favorite",
            params![account.id, build, template, i64::from(body.favorite)],
        )
        .map_err(|e| format!("Couldn't save favorite: {e}"))
    });
    if let Err(e) = saved {
        return database(e);
    }
    Json(json!({ "ok": true, "template": template, "favorite": body.favorite })).into_response()
}

async fn set_loadout(State(state): State<AppState>, headers: HeaderMap, Query(query): Query<LoadoutQuery>, Json(body): Json<LoadoutBody>) -> Response {
    let account = match state.authenticate(&headers) {
        Ok(a) => a,
        Err(r) => return r,
    };
    let build = match query.release() { Ok(build) => build, Err(response) => return response };
    let slot = body.slot.trim();
    let template = body.template.trim();
    if !valid_kind(slot) {
        return problem(StatusCode::BAD_REQUEST, "slot", "That is not a Locker slot.");
    }
    if !template.is_empty() {
        let granted = granted_templates(&state.db, account.id).iter().any(|t| t == template);
        let owned = match game_owned_items(&state.db, account.id) {
            Ok(items) => items.iter().any(|item| item.template == template),
            Err(error) => return database(error),
        };
        if kind_of_template(template) != Some(slot) || !(in_free_locker(template) || granted || owned) {
            return problem(StatusCode::BAD_REQUEST, "template", "That item isn't in your Locker.");
        }
    }
    let mut confirmed_variants: Vec<VariantChoice> = Vec::new();
    if let Some(requested) = body.variants.as_ref().filter(|v| !v.is_empty()) {
        if build.is_none() || template.is_empty() || requested.len() > 16 {
            return problem(StatusCode::BAD_REQUEST, "variants", "Those styles cannot be saved for this item.");
        }
        let owned_map = read_mcp_owned_variants(&state.db, account.id);
        let Some(defs) = owned_map.get(&template.to_ascii_lowercase()) else {
            return problem(StatusCode::BAD_REQUEST, "variants", "That item has no owned styles.");
        };
        for choice in requested {
            if !valid_variant_token(&choice.channel) || !valid_variant_token(&choice.active) {
                return problem(StatusCode::BAD_REQUEST, "variants", "Invalid style selection.");
            }
            let Some(def) = defs.iter().find(|d| d.channel == choice.channel) else {
                return problem(StatusCode::BAD_REQUEST, "variants", "That style channel is not owned.");
            };
            if !def.owned.iter().any(|o| o == &choice.active) {
                return problem(StatusCode::BAD_REQUEST, "variants", "That style is not owned.");
            }
            confirmed_variants.push(choice.clone());
        }
    }
    let saved = lock(&state.db).and_then(|conn| {
        let res: rusqlite::Result<usize> = if let Some(build) = build {
            if template.is_empty() {
                conn.execute("DELETE FROM build_loadout WHERE account_id = ?1 AND build = ?2 AND slot = ?3", params![account.id, build, slot])
            } else {
                conn.execute(
                    "INSERT INTO build_loadout (account_id, build, slot, template) VALUES (?1, ?2, ?3, ?4)
                     ON CONFLICT(account_id, build, slot) DO UPDATE SET template = excluded.template",
                    params![account.id, build, slot, template],
                ).and_then(|_| {
                    for v in &confirmed_variants {
                        conn.execute(
                            "INSERT INTO build_variants (account_id, build, template, channel, active) VALUES (?1, ?2, ?3, ?4, ?5)
                             ON CONFLICT(account_id, build, template, channel) DO UPDATE SET active = excluded.active",
                            params![account.id, build, template, v.channel, v.active],
                        )?;
                    }
                    Ok(1)
                })
            }
        } else if template.is_empty() {
            conn.execute("DELETE FROM web_loadout WHERE account_id = ?1 AND slot = ?2", params![account.id, slot])
        } else {
            conn.execute(
                "INSERT INTO web_loadout (account_id, slot, template) VALUES (?1, ?2, ?3) ON CONFLICT(account_id, slot) DO UPDATE SET template = ?3",
                params![account.id, slot, template],
            )
        };
        res.map_err(|e| format!("Couldn't save the loadout: {e}"))
    });
    if let Err(e) = saved {
        return database(e);
    }
    let pc = build.is_none() && pc_slot(slot).is_some_and(|pc_slot| {
        let store = crate::mcp::Store::with_db(state.db.clone());
        let now = crate::og::iso8601(crate::og::now());
        crate::mcp::set_favorite(&store, &crate::og::render_account_id(account.id), pc_slot, template, &now).unwrap_or(false)
    });
    let mut response = json!({ "ok": true, "slot": slot, "template": template, "pc_synced": pc });
    if !confirmed_variants.is_empty() {
        response["variants"] = json!(confirmed_variants);
    }
    Json(response).into_response()
}

async fn equipped(State(state): State<AppState>, headers: HeaderMap, Query(query): Query<LoadoutQuery>) -> Response {
    let account = match state.authenticate(&headers) {
        Ok(a) => a,
        Err(r) => return r,
    };
    let build = match query.release() { Ok(build) => build, Err(response) => return response };
    let custom = build.is_none().then(|| equipped_custom(&state.db, account.id)).flatten()
        .filter(|c| may_wear(&state.db, &account, c));
    match read_loadout(&state.db, account.id, build) {
        Ok(loadout) => Json(json!({ "loadout": loadout, "custom": custom })).into_response(),
        Err(error) => database(error),
    }
}

async fn mine(State(state): State<AppState>, headers: HeaderMap) -> Response {
    let account = match state.authenticate(&headers) {
        Ok(a) => a,
        Err(r) => return r,
    };
    match owned_by(&state.db, account.id) {
        Ok(list) => Json(list).into_response(),
        Err(e) => database(e),
    }
}

#[derive(Deserialize)]
struct UploadBody {
    base: String,
    name: String,
    png_base64: String,
    #[serde(default)]
    source: String,
    /// The rarity the maker chose in the skin creator (one of `RARITIES`; otherwise common). An admin can change it.
    #[serde(default)]
    rarity: String,
}

async fn upload(State(state): State<AppState>, headers: HeaderMap, Json(body): Json<UploadBody>) -> Response {
    let account = match state.authenticate(&headers) {
        Ok(a) => a,
        Err(r) => return r,
    };
    let base = body.base.trim();
    if kind_of_template(base) != Some("outfit") || !crate::og::is_known_template(base) {
        return problem(StatusCode::BAD_REQUEST, "base", "Pick one of the outfits as the base skin.");
    }
    let Some(name) = valid_name(&body.name) else {
        return problem(StatusCode::BAD_REQUEST, "name", "Give the skin a name of up to 40 characters.");
    };
    let checked = lock(&state.db).map(|conn| upload_allowed(&conn, account.id, db::now()));
    match checked {
        Err(e) => return database(e),
        Ok(Err((status, code, message))) => return problem(status, code, message),
        Ok(Ok(())) => {}
    }
    let png = match decode_base64_png(&body.png_base64).and_then(|bytes| validate_png(&bytes)) {
        Ok(p) => p,
        Err(e) => return problem(StatusCode::BAD_REQUEST, "texture", e),
    };
    let source = if body.source == "creator" { "creator" } else { "upload" };
    let item = NewItem {
        owner_id: Some(account.id),
        kind: "outfit".into(),
        base: base.to_string(),
        name,
        description: String::new(),
        rarity: if RARITIES.contains(&body.rarity.as_str()) { body.rarity.clone() } else { "common".into() },
        source,
        png: Some(png),
        in_shop: false,
        price: 0,
    };
    match insert(&state.db, &state.storage, item) {
        Ok(id) => match by_id(&state.db, id) {
            Ok(Some(c)) => (StatusCode::CREATED, Json(c)).into_response(),
            Ok(None) => not_found(),
            Err(e) => database(e),
        },
        Err(e) => database(e),
    }
}

async fn delete_mine(State(state): State<AppState>, headers: HeaderMap, Path(id): Path<i64>) -> Response {
    let account = match state.authenticate(&headers) {
        Ok(a) => a,
        Err(r) => return r,
    };
    match by_id(&state.db, id) {
        Ok(Some(c)) if c.owner_id == Some(account.id) => match remove(&state.db, &state.storage, id) {
            Ok(_) => Json(json!({ "ok": true })).into_response(),
            Err(e) => database(e),
        },
        Ok(_) => not_found(),
        Err(e) => database(e),
    }
}

async fn private_texture(State(state): State<AppState>, headers: HeaderMap, Path(id): Path<i64>) -> Response {
    let account = match state.authenticate(&headers) {
        Ok(a) => a,
        Err(r) => return r,
    };
    let is_admin = account.is_admin || db::is_owner(&account.username);
    match by_id(&state.db, id) {
        Ok(Some(c)) if c.owner_id == Some(account.id) || is_admin => match texture_bytes(&state.storage, &c) {
            Some(bytes) => png_response(bytes, "private, no-store"),
            None => not_found(),
        },
        Ok(_) => not_found(),
        Err(e) => database(e),
    }
}

async fn public_texture(State(state): State<AppState>, Path(id): Path<i64>) -> Response {
    match by_id(&state.db, id) {
        Ok(Some(c)) if c.status == "approved" => match texture_bytes(&state.storage, &c) {
            Some(bytes) => png_response(bytes, "public, max-age=3600"),
            None => not_found(),
        },
        Ok(_) => not_found(),
        Err(e) => database(e),
    }
}

async fn equip(State(state): State<AppState>, headers: HeaderMap, Path(id): Path<i64>) -> Response {
    let account = match state.authenticate(&headers) {
        Ok(a) => a,
        Err(r) => return r,
    };
    let item = match by_id(&state.db, id) {
        Ok(Some(c)) => c,
        Ok(None) => return not_found(),
        Err(e) => return database(e),
    };
    if !may_wear(&state.db, &account, &item) {
        return problem(StatusCode::FORBIDDEN, "cosmetic", "You can wear your own approved skins and skins an admin gave you.");
    }
    let saved = lock(&state.db).and_then(|conn| {
        conn.execute(
            "INSERT INTO custom_cosmetic_equipped (account_id, cosmetic_id) VALUES (?1, ?2) ON CONFLICT(account_id) DO UPDATE SET cosmetic_id = ?2",
            params![account.id, id],
        )
        .map_err(|e| format!("Couldn't equip: {e}"))
    });
    match saved {
        Ok(_) => Json(json!({ "ok": true, "custom": item })).into_response(),
        Err(e) => database(e),
    }
}

async fn unequip(State(state): State<AppState>, headers: HeaderMap) -> Response {
    let account = match state.authenticate(&headers) {
        Ok(a) => a,
        Err(r) => return r,
    };
    let done = lock(&state.db).and_then(|conn| {
        conn.execute("DELETE FROM custom_cosmetic_equipped WHERE account_id = ?1", [account.id]).map_err(|e| format!("Couldn't unequip: {e}"))
    });
    match done {
        Ok(_) => Json(json!({ "ok": true })).into_response(),
        Err(e) => database(e),
    }
}

#[derive(Deserialize)]
struct ReportBody {
    reason: String,
    #[serde(default)]
    detail: String,
}

async fn report(State(state): State<AppState>, headers: HeaderMap, Path(id): Path<i64>, Json(body): Json<ReportBody>) -> Response {
    let account = match state.authenticate(&headers) {
        Ok(a) => a,
        Err(r) => return r,
    };
    let item = match by_id(&state.db, id) {
        Ok(Some(c)) if c.status == "approved" => c,
        Ok(_) => return not_found(),
        Err(e) => return database(e),
    };
    let Some(owner) = item.owner_id else {
        return problem(StatusCode::BAD_REQUEST, "report", "Items made by the admins can't be reported.");
    };
    match crate::moderation::report_cosmetic(&state.db, account.id, owner, item.id, &item.name, &body.reason, &body.detail) {
        Ok(report) => Json(json!({ "ok": true, "id": report })).into_response(),
        Err(e) => problem(StatusCode::BAD_REQUEST, "report", e),
    }
}

#[derive(Deserialize)]
struct StatusQuery {
    status: Option<String>,
}

async fn admin_list(State(state): State<AppState>, headers: HeaderMap, Query(q): Query<StatusQuery>) -> Response {
    if let Err(r) = require_admin(&state, &headers) {
        return r;
    }
    match list(&state.db, q.status.as_deref()) {
        Ok(items) => Json(items).into_response(),
        Err(e) => database(e),
    }
}

#[derive(Deserialize)]
pub struct CreateBody {
    pub kind: String,
    pub base: String,
    pub name: String,
    #[serde(default)]
    pub description: String,
    #[serde(default)]
    pub rarity: String,
    #[serde(default)]
    pub png_base64: Option<String>,
    #[serde(default)]
    pub in_shop: bool,
    #[serde(default)]
    pub price: i64,
}

pub fn admin_item(body: &CreateBody) -> Result<NewItem, String> {
    let kind = body.kind.trim().to_ascii_lowercase();
    if !valid_kind(&kind) {
        return Err(format!("Pick a kind: {}.", KINDS.iter().map(|k| k.0).collect::<Vec<_>>().join(", ")));
    }
    let base = body.base.trim();
    if !template_fits(&kind, base) || !crate::og::is_known_template(base) {
        return Err(format!("{base} is not a known {kind} template id."));
    }
    let name = valid_name(&body.name).ok_or("Give the item a name of up to 40 characters.")?;
    let description = clean_text(&body.description, 200).ok_or("Descriptions are up to 200 characters.")?;
    let rarity = if body.rarity.trim().is_empty() { "common".to_string() } else { body.rarity.trim().to_ascii_lowercase() };
    if !RARITIES.contains(&rarity.as_str()) {
        return Err(format!("Rarity is one of {}.", RARITIES.join(", ")));
    }
    if !(0..=10_000).contains(&body.price) {
        return Err("Prices are 0 to 10000 V-Bucks.".into());
    }
    let png = match body.png_base64.as_deref().filter(|s| !s.trim().is_empty()) {
        Some(text) => Some(validate_png(&decode_base64_png(text)?)?),
        None => None,
    };
    Ok(NewItem { owner_id: None, kind, base: base.to_string(), name, description, rarity, source: "admin", png, in_shop: body.in_shop, price: body.price })
}

async fn admin_create(State(state): State<AppState>, headers: HeaderMap, Json(body): Json<CreateBody>) -> Response {
    let admin = match require_admin(&state, &headers) {
        Ok(a) => a,
        Err(r) => return r,
    };
    let item = match admin_item(&body) {
        Ok(i) => i,
        Err(e) => return problem(StatusCode::BAD_REQUEST, "cosmetic", e),
    };
    match insert(&state.db, &state.storage, item) {
        Ok(id) => {
            tracing::info!(admin = %admin.username, id, "created custom cosmetic");
            match by_id(&state.db, id) {
                Ok(Some(c)) => (StatusCode::CREATED, Json(c)).into_response(),
                Ok(None) => not_found(),
                Err(e) => database(e),
            }
        }
        Err(e) => database(e),
    }
}

async fn admin_delete(State(state): State<AppState>, headers: HeaderMap, Path(id): Path<i64>) -> Response {
    if let Err(r) = require_admin(&state, &headers) {
        return r;
    }
    match remove(&state.db, &state.storage, id) {
        Ok(true) => Json(json!({ "ok": true })).into_response(),
        Ok(false) => not_found(),
        Err(e) => database(e),
    }
}

async fn admin_approve(State(state): State<AppState>, headers: HeaderMap, Path(id): Path<i64>) -> Response {
    let admin = match require_admin(&state, &headers) {
        Ok(a) => a,
        Err(r) => return r,
    };
    match review(&state.db, id, true, &admin.username, "") {
        Ok(true) => Json(json!({ "ok": true })).into_response(),
        Ok(false) => problem(StatusCode::NOT_FOUND, "cosmetic", "There is no player upload with that number waiting for review."),
        Err(e) => database(e),
    }
}

#[derive(Deserialize)]
struct RejectBody {
    #[serde(default)]
    reason: String,
}

async fn admin_reject(State(state): State<AppState>, headers: HeaderMap, Path(id): Path<i64>, Json(body): Json<RejectBody>) -> Response {
    let admin = match require_admin(&state, &headers) {
        Ok(a) => a,
        Err(r) => return r,
    };
    match review(&state.db, id, false, &admin.username, &body.reason) {
        Ok(true) => Json(json!({ "ok": true })).into_response(),
        Ok(false) => problem(StatusCode::NOT_FOUND, "cosmetic", "There is no player upload with that number to reject."),
        Err(e) => database(e),
    }
}

#[derive(Deserialize)]
struct TargetBody {
    target: String,
}

async fn admin_grant(State(state): State<AppState>, headers: HeaderMap, Path(id): Path<i64>, Json(body): Json<TargetBody>) -> Response {
    let admin = match require_admin(&state, &headers) {
        Ok(a) => a,
        Err(r) => return r,
    };
    let target = match find_account(&state, &body.target) {
        Ok(a) => a,
        Err(r) => return r,
    };
    match grant(&state.db, id, target.id, &admin.username) {
        Ok(added) => Json(json!({ "ok": true, "added": added, "player": target.username })).into_response(),
        Err(e) => problem(StatusCode::BAD_REQUEST, "cosmetic", e),
    }
}

async fn admin_revoke(State(state): State<AppState>, headers: HeaderMap, Path(id): Path<i64>, Json(body): Json<TargetBody>) -> Response {
    if let Err(r) = require_admin(&state, &headers) {
        return r;
    }
    let target = match find_account(&state, &body.target) {
        Ok(a) => a,
        Err(r) => return r,
    };
    match revoke(&state.db, id, target.id) {
        Ok(removed) => Json(json!({ "ok": true, "removed": removed })).into_response(),
        Err(e) => database(e),
    }
}

#[derive(Deserialize)]
struct ShopBody {
    in_shop: bool,
    #[serde(default)]
    price: i64,
}

async fn admin_shop(State(state): State<AppState>, headers: HeaderMap, Path(id): Path<i64>, Json(body): Json<ShopBody>) -> Response {
    if let Err(r) = require_admin(&state, &headers) {
        return r;
    }
    match set_shop(&state.db, id, body.in_shop, body.price) {
        Ok(true) => Json(json!({ "ok": true })).into_response(),
        Ok(false) => problem(StatusCode::NOT_FOUND, "cosmetic", "Only items made by an admin can be put in the shop."),
        Err(e) => problem(StatusCode::BAD_REQUEST, "cosmetic", e),
    }
}

async fn admin_texture(State(state): State<AppState>, headers: HeaderMap, Path(id): Path<i64>) -> Response {
    if let Err(r) = require_admin(&state, &headers) {
        return r;
    }
    match by_id(&state.db, id) {
        Ok(Some(c)) => match texture_bytes(&state.storage, &c) {
            Some(bytes) => png_response(bytes, "private, no-store"),
            None => not_found(),
        },
        Ok(None) => not_found(),
        Err(e) => database(e),
    }
}

#[cfg(test)]
pub mod tests {
    use super::*;
    use crate::auth::Keys;
    use axum::body::Body;
    use axum::http::Request;
    use std::io::Write;
    use tower::ServiceExt;

    pub fn png(width: u32, height: u32) -> Vec<u8> {
        let mut raw = Vec::new();
        for y in 0..height {
            raw.push(0);
            for x in 0..width {
                raw.extend_from_slice(&[(x * 7) as u8, (y * 3) as u8, 128, 255]);
            }
        }
        let mut z = flate2::write::ZlibEncoder::new(Vec::new(), flate2::Compression::best());
        z.write_all(&raw).unwrap();
        let mut ihdr = Vec::new();
        ihdr.extend_from_slice(&width.to_be_bytes());
        ihdr.extend_from_slice(&height.to_be_bytes());
        ihdr.extend_from_slice(&[8, 6, 0, 0, 0]);
        let mut out = PNG_MAGIC.to_vec();
        out.extend(chunk_bytes(b"IHDR", &ihdr));
        out.extend(chunk_bytes(b"tEXt", b"Comment\0private"));
        out.extend(chunk_bytes(b"IDAT", &z.finish().unwrap()));
        out.extend(chunk_bytes(b"IEND", &[]));
        out
    }

    fn b64(bytes: &[u8]) -> String {
        use base64::Engine;
        base64::engine::general_purpose::STANDARD.encode(bytes)
    }

    #[test]
    fn a_good_png_passes_and_loses_its_text_chunks() {
        let clean = validate_png(&png(64, 32)).unwrap();
        assert_eq!((clean.width, clean.height), (64, 32));
        assert!(!clean.bytes.windows(4).any(|w| w == b"tEXt"));
        assert!(validate_png(&clean.bytes).is_ok());
    }

    #[test]
    fn bad_magic_is_refused() {
        let mut bytes = png(16, 16);
        bytes[1] = b'J';
        assert!(validate_png(&bytes).unwrap_err().contains("not a PNG"));
        assert!(validate_png(b"GIF89a....").is_err());
    }

    #[test]
    fn oversize_is_refused() {
        let mut bytes = png(16, 16);
        bytes.resize(MAX_PNG_BYTES + 1, 0);
        assert!(validate_png(&bytes).unwrap_err().contains("over"));
        assert!(decode_base64_png(&"A".repeat(MAX_PNG_BYTES * 2)).is_err());
    }

    #[test]
    fn bad_dimensions_are_refused() {
        assert!(validate_png(&png(100, 64)).unwrap_err().contains("power of two"));
        assert!(validate_png(&png(2048, 16)).unwrap_err().contains("power of two"));
        validate_png(&png(1024, 1024)).unwrap();
    }

    #[test]
    fn damaged_data_is_refused() {
        let mut bytes = png(16, 16);
        let at = bytes.windows(4).position(|w| w == b"IDAT").unwrap() + 6;
        bytes[at] ^= 0xFF;
        assert!(validate_png(&bytes).is_err());
        let truncated = &png(16, 16)[..60];
        assert!(validate_png(truncated).is_err());
    }

    #[test]
    fn the_free_locker_contains_only_baseline_items() {
        let items = free_locker();
        for t in ["AthenaCharacter:CID_005_Athena_Commando_M_Default", "AthenaGlider:DefaultGlider", "AthenaPickaxe:DefaultPickaxe"] {
            assert!(items.iter().any(|i| i.template == t), "{t}");
        }
        for t in ["AthenaCharacter:CID_028_Athena_Commando_F", "AthenaGlider:Glider_Voyager", "AthenaPickaxe:HalloweenScythe", "AthenaDance:EID_DanceMoves"] {
            assert!(!items.iter().any(|i| i.template == t), "paid cosmetic was listed as free: {t}");
        }
        assert!(items.iter().any(|i| i.kind == "banner"));
        assert!(items.iter().all(|i| !i.name.is_empty()));
    }

    struct Harness {
        _temp: tempfile::TempDir,
        state: AppState,
        router: Router,
    }

    #[tokio::test]
    async fn browser_locker_lists_the_same_accounts_modern_native_cosmetics() {
        let h = Harness::new();
        let (account, token) = h.account("modern_locker_player", false);
        let (_, other_token) = h.account("other_locker_player", false);
        let (status, shop) = h.call("GET", "/api/v1/game/item-shop", Some(&token), Value::Null).await;
        assert_eq!(status, StatusCode::OK);
        let offer = &shop["storefronts"].as_array().unwrap().iter()
            .find(|front| front["name"] == "BRDailyStorefront").unwrap()["catalogEntries"][0];
        let template = offer["itemGrants"][0]["templateId"].as_str().unwrap();
        let temporary = "AthenaCharacter:CID_ModernTemporary";
        let account_key = crate::og::render_account_id(account.id);
        let _store = crate::mcp::Store::with_db(h.state.db.clone());
        let profile = json!({ "items": {
            "native-purchase": { "templateId": template, "quantity": 1 },
            "temporary-unlock": { "templateId": temporary, "quantity": 1, "attributes": { "retrora_unlock": true } }
        } });
        h.state.db.lock().unwrap().execute(
            "INSERT INTO mcp_profiles (account, profile_id, body) VALUES (?1, 'athena', ?2)",
            rusqlite::params![format!("{account_key}@modern"), profile.to_string()],
        ).unwrap();

        let (status, locker) = h.call("GET", "/api/v1/cosmetics/locker", Some(&token), Value::Null).await;
        assert_eq!(status, StatusCode::OK);
        let owned = locker["owned"].as_array().unwrap();
        assert!(owned.iter().any(|item| item["template"] == template));
        assert!(!owned.iter().any(|item| item["template"] == temporary));
        let (_, other) = h.call("GET", "/api/v1/cosmetics/locker", Some(&other_token), Value::Null).await;
        assert!(!other["owned"].as_array().unwrap().iter().any(|item| item["template"] == template));
        let (status, duplicate) = h.call("POST", "/api/v1/game/item-shop/purchase", Some(&token), json!({
            "offer_id": offer["offerId"], "purchase_id": "duplicate-modern-ownership"
        })).await;
        assert_eq!(status, StatusCode::CONFLICT);
        assert!(duplicate.to_string().contains("already own"));
    }

    #[tokio::test]
    async fn named_dev_account_gets_all_catalogued_cosmetics_and_can_equip_from_the_web_locker() {
        let h = Harness::new();
        let (_, token) = h.account("HitBoyXx23", false);
        let (_, peer_token) = h.account("DevLockerOtherAdmin", true);
        let template = "AthenaCharacter:Character_BrightShimmer";
        let (status, locker) = h.call("GET", "/api/v1/cosmetics/locker", Some(&token), Value::Null).await;
        assert_eq!(status, StatusCode::OK);
        let owned = locker["owned"].as_array().unwrap();
        let inventory: std::collections::HashSet<_> = owned.iter().filter_map(|item| item["template"].as_str()).collect();
        assert!(crate::og::winterfest_dev_locker().iter().all(|item| inventory.contains(item.as_str())));
        assert!(inventory.contains("AthenaCharacter:CID_703_Athena_Commando_M_Cyclone"));
        assert!(inventory.contains(HOPPIN_DIH_TEMPLATE));
        assert!(inventory.contains(GALAXY_TRAVIS_TEMPLATE));
        let name_of = |template: &str| owned.iter().find(|item| item["template"] == template).and_then(|item| item["name"].as_str()).map(str::to_owned);
        assert_eq!(name_of(HOPPIN_DIH_TEMPLATE).as_deref(), Some("Hoppin Dih"));
        assert_eq!(name_of(GALAXY_TRAVIS_TEMPLATE).as_deref(), Some("Galaxy Travis"));
        let (_, peer_locker) = h.call("GET", "/api/v1/cosmetics/locker", Some(&peer_token), Value::Null).await;
        let peer_owned = peer_locker["owned"].as_array().unwrap();
        assert!(!peer_owned.iter().any(|item| item["template"] == GALAXY_TRAVIS_TEMPLATE));
        let equip = json!({"slot": "outfit", "template": template});
        let (status, _) = h.call("POST", "/api/v1/cosmetics/loadout", Some(&token), equip.clone()).await;
        assert_eq!(status, StatusCode::OK);
        let (_, saved) = h.call("GET", "/api/v1/cosmetics/locker", Some(&token), Value::Null).await;
        assert_eq!(saved["loadout"]["outfit"], template);
        let (status, _) = h.call("POST", "/api/v1/cosmetics/loadout", Some(&peer_token), equip).await;
        assert_eq!(status, StatusCode::BAD_REQUEST);
    }

    #[tokio::test]
    async fn all_cosmetics_setting_updates_locker_and_shop_without_a_native_profile_query() {
        let h = Harness::new();
        let (account, token) = h.account("all_cosmetics_player", false);
        let (_, other_token) = h.account("normal_cosmetics_player", false);
        let mut settings = crate::player_settings::PlayerSettings::default();
        settings.cosmetics = "all".into();
        crate::player_settings::save(&h.state.db, account.id, &settings).unwrap();
        let (status, locker) = h.call("GET", "/api/v1/cosmetics/locker", Some(&token), Value::Null).await;
        assert_eq!(status, StatusCode::OK);
        let skull = "AthenaCharacter:CID_030_Athena_Commando_M_Halloween";
        assert!(locker["owned"].as_array().unwrap().iter().any(|item| item["template"] == skull));
        let (status, shop) = h.call("GET", "/api/v1/game/item-shop", Some(&token), Value::Null).await;
        assert_eq!(status, StatusCode::OK);
        assert!(shop["owned_templates"].as_array().unwrap().iter().any(|item| item == skull));
        let offer = shop["storefronts"].as_array().unwrap().iter()
            .find(|front| front["name"] == "BRDailyStorefront").unwrap()["catalogEntries"][0]["offerId"].as_str().unwrap();
        let (status, result) = h.call("POST", "/api/v1/game/item-shop/purchase", Some(&token), json!({ "offer_id": offer, "purchase_id": "already-owned-setting-test" })).await;
        assert_eq!(status, StatusCode::CONFLICT, "{result}");
        assert!(result.to_string().contains("owned"));
        let (_, other) = h.call("GET", "/api/v1/cosmetics/locker", Some(&other_token), Value::Null).await;
        assert!(!other["owned"].as_array().unwrap().iter().any(|item| item["template"] == skull));
        settings.cosmetics = "season".into();
        crate::player_settings::save(&h.state.db, account.id, &settings).unwrap();
        let (_, normal) = h.call("GET", "/api/v1/cosmetics/locker", Some(&token), Value::Null).await;
        assert!(!normal["owned"].as_array().unwrap().iter().any(|item| item["template"] == skull));
        assert_eq!(h.state.db.lock().unwrap().query_row("SELECT COUNT(*) FROM mcp_profiles", [], |row| row.get::<_, i64>(0)).unwrap(), 0);
    }

    impl Harness {
        fn new() -> Self {
            let temp = tempfile::tempdir().unwrap();
            let data = temp.path().to_path_buf();
            let state = AppState {
                db: std::sync::Arc::new(std::sync::Mutex::new(db::open(&data.join("test.db")).unwrap())),
                keys: Keys::load(&data.join("test.key")).unwrap(),
                storage: data,
            };
            let router = crate::api::router().with_state(state.clone());
            Self { _temp: temp, state, router }
        }

        fn account(&self, name: &str, admin: bool) -> (Account, String) {
            let account = db::create_account(&self.state.db, name, "unused", admin).unwrap();
            let token = self.state.keys.issue(&account).unwrap().0;
            (account, token)
        }

        async fn call(&self, method: &str, path: &str, token: Option<&str>, body: Value) -> (StatusCode, Value) {
            let mut request = Request::builder().method(method).uri(path).header("content-type", "application/json");
            if let Some(t) = token {
                request = request.header("authorization", format!("Bearer {t}"));
            }
            let body = if body.is_null() { Body::empty() } else { Body::from(body.to_string()) };
            let response = self.router.clone().oneshot(request.body(body).unwrap()).await.unwrap();
            let status = response.status();
            let bytes = axum::body::to_bytes(response.into_body(), 4 << 20).await.unwrap();
            (status, serde_json::from_slice(&bytes).unwrap_or(Value::Null))
        }

        async fn upload(&self, token: &str, png: &[u8]) -> (StatusCode, Value) {
            let body = json!({ "base": "AthenaCharacter:CID_028_Athena_Commando_F", "name": "Mine", "png_base64": b64(png) });
            self.call("POST", "/api/v1/cosmetics/custom", Some(token), body).await
        }
    }

    #[tokio::test]
    async fn unauthenticated_calls_are_refused() {
        let h = Harness::new();
        for (method, path) in [("GET", "/api/v1/cosmetics/locker"), ("GET", "/api/v1/cosmetics/mine"), ("POST", "/api/v1/cosmetics/custom"), ("GET", "/api/v1/admin/cosmetics")] {
            let body = if method == "POST" { json!({ "base": "x", "name": "x", "png_base64": "" }) } else { Value::Null };
            let (status, _) = h.call(method, path, None, body).await;
            assert_eq!(status, StatusCode::UNAUTHORIZED, "{method} {path}");
        }
    }

    #[tokio::test]
    async fn a_player_cannot_use_admin_routes() {
        let h = Harness::new();
        let (_, token) = h.account("player_one", false);
        let (status, _) = h.call("GET", "/api/v1/admin/cosmetics", Some(&token), Value::Null).await;
        assert_eq!(status, StatusCode::FORBIDDEN);
        let create = json!({ "kind": "outfit", "base": "AthenaCharacter:CID_028_Athena_Commando_F", "name": "Gold" });
        assert_eq!(h.call("POST", "/api/v1/admin/cosmetics", Some(&token), create).await.0, StatusCode::FORBIDDEN);
        assert_eq!(h.call("POST", "/api/v1/admin/cosmetics/1/approve", Some(&token), Value::Null).await.0, StatusCode::FORBIDDEN);
        assert_eq!(h.call("POST", "/api/v1/admin/cosmetics/1/grant", Some(&token), json!({ "target": "player_one" })).await.0, StatusCode::FORBIDDEN);
    }

    #[tokio::test]
    async fn an_upload_waits_for_review_then_is_served() {
        let h = Harness::new();
        let (_, token) = h.account("player_one", false);
        let (_, admin) = h.account("boss_one", true);
        let (status, item) = h.upload(&token, &png(32, 32)).await;
        assert_eq!(status, StatusCode::CREATED, "{item}");
        let id = item["id"].as_i64().unwrap();
        assert_eq!(item["status"], "pending");
        assert_eq!(h.call("GET", &format!("/api/v1/cosmetics/texture/{id}"), None, Value::Null).await.0, StatusCode::NOT_FOUND);
        assert_eq!(h.call("POST", &format!("/api/v1/cosmetics/custom/{id}/equip"), Some(&token), Value::Null).await.0, StatusCode::FORBIDDEN);
        assert_eq!(h.call("POST", &format!("/api/v1/admin/cosmetics/{id}/approve"), Some(&admin), Value::Null).await.0, StatusCode::OK);
        let request = Request::builder().uri(format!("/api/v1/cosmetics/texture/{id}")).body(Body::empty()).unwrap();
        let response = h.router.clone().oneshot(request).await.unwrap();
        assert_eq!(response.status(), StatusCode::OK);
        assert_eq!(response.headers()[header::CONTENT_TYPE], "image/png");
        assert_eq!(h.call("POST", &format!("/api/v1/cosmetics/custom/{id}/equip"), Some(&token), Value::Null).await.0, StatusCode::OK);
        let (_, equipped) = h.call("GET", "/api/v1/cosmetics/equipped", Some(&token), Value::Null).await;
        assert_eq!(equipped["custom"]["id"], id);
        assert!(std::fs::read_dir(h.state.storage.join("cosmetics")).unwrap().all(|e| {
            let name = e.unwrap().file_name().to_string_lossy().to_string();
            name.len() == 68 && name.ends_with(".png")
        }));
    }

    #[tokio::test]
    async fn bad_textures_are_refused_by_the_endpoint() {
        let h = Harness::new();
        let (_, token) = h.account("player_one", false);
        assert_eq!(h.upload(&token, b"not a png at all").await.0, StatusCode::BAD_REQUEST);
        assert_eq!(h.upload(&token, &png(48, 48)).await.0, StatusCode::BAD_REQUEST);
        let body = json!({ "base": "AthenaGlider:Glider_Voyager", "name": "Mine", "png_base64": b64(&png(16, 16)) });
        assert_eq!(h.call("POST", "/api/v1/cosmetics/custom", Some(&token), body).await.0, StatusCode::BAD_REQUEST);
    }

    #[test]
    fn uploads_are_rate_limited_per_account() {
        let h = Harness::new();
        let (account, _) = h.account("player_one", false);
        let (other, _) = h.account("player_two", false);
        let now = db::now();
        {
            let conn = h.state.db.lock().unwrap();
            for _ in 0..UPLOADS_PER_HOUR {
                conn.execute("INSERT INTO cosmetic_uploads (account_id, at) VALUES (?1, ?2)", params![account.id, now - 60]).unwrap();
            }
        }
        let conn = h.state.db.lock().unwrap();
        assert_eq!(upload_allowed(&conn, account.id, now).unwrap_err().0, StatusCode::TOO_MANY_REQUESTS);
        assert!(upload_allowed(&conn, account.id, now + 3600).is_ok());
        assert!(upload_allowed(&conn, other.id, now).is_ok());
    }

    #[test]
    fn each_account_keeps_a_limited_number_of_items() {
        let h = Harness::new();
        let (account, _) = h.account("player_one", false);
        for i in 0..MAX_ITEMS_PER_ACCOUNT {
            let conn = h.state.db.lock().unwrap();
            assert!(upload_allowed(&conn, account.id, db::now() + i * 7200).is_ok());
            drop(conn);
            let item = NewItem {
                owner_id: Some(account.id),
                kind: "outfit".into(),
                base: "AthenaCharacter:CID_028_Athena_Commando_F".into(),
                name: format!("Skin {i}"),
                description: String::new(),
                rarity: "common".into(),
                source: "upload",
                png: None,
                in_shop: false,
                price: 0,
            };
            insert(&h.state.db, &h.state.storage, item).unwrap();
        }
        let conn = h.state.db.lock().unwrap();
        assert_eq!(upload_allowed(&conn, account.id, db::now() + 1_000_000).unwrap_err().0, StatusCode::CONFLICT);
    }

    #[tokio::test]
    async fn a_granted_pack_uses_its_web_template_without_changing_the_native_fallback() {
        let h = Harness::new();
        let (player, token) = h.account("asta_owner", false);
        let (_, stranger) = h.account("asta_other", false);
        let template = "AthenaCharacter:Character_MimicGlean";
        let base = "AthenaCharacter:CID_005_Athena_Commando_M_Default";
        let id = {
            let connection = h.state.db.lock().unwrap();
            connection.execute("INSERT INTO custom_cosmetics (kind,base_template,template,name,source,status,created_at) VALUES ('outfit',?1,?2,'Asta','pack','approved',0)", params![base, template]).unwrap();
            connection.last_insert_rowid()
        };
        grant(&h.state.db, id, player.id, "test").unwrap();
        assert_eq!(granted_templates(&h.state.db, player.id), vec![template.to_string()]);
        assert_eq!(granted_for_build(&h.state.db, player.id, &|_| false), vec![base.to_string()]);
        assert_eq!(granted_for_build(&h.state.db, player.id, &|_| true), vec![template.to_string()]);
        let request = json!({ "slot": "outfit", "template": template });
        assert_eq!(h.call("POST", "/api/v1/cosmetics/loadout", Some(&stranger), request.clone()).await.0, StatusCode::BAD_REQUEST);
        let (status, result) = h.call("POST", "/api/v1/cosmetics/loadout", Some(&token), request).await;
        assert_eq!(status, StatusCode::OK, "{result}");
        assert_eq!(loadout(&h.state.db, player.id).unwrap()["outfit"], template);
        revoke(&h.state.db, id, player.id).unwrap();
        assert!(granted_templates(&h.state.db, player.id).is_empty());
    }

    #[tokio::test]
    async fn admin_items_are_granted_and_reach_the_shop() {
        let h = Harness::new();
        let (player, token) = h.account("player_one", false);
        let (_, admin) = h.account("boss_one", true);
        let create = json!({ "kind": "glider", "base": "AthenaGlider:Glider_Voyager", "name": "Sky Gold", "rarity": "legendary", "in_shop": true, "price": 1200 });
        let (status, item) = h.call("POST", "/api/v1/admin/cosmetics", Some(&admin), create).await;
        assert_eq!(status, StatusCode::CREATED, "{item}");
        let id = item["id"].as_i64().unwrap();
        assert_eq!(item["status"], "approved");
        let bad = json!({ "kind": "glider", "base": "AthenaGlider:Not_A_Real_Glider", "name": "Nope" });
        assert_eq!(h.call("POST", "/api/v1/admin/cosmetics", Some(&admin), bad).await.0, StatusCode::BAD_REQUEST);
        assert_eq!(h.call("POST", &format!("/api/v1/admin/cosmetics/{id}/grant"), Some(&admin), json!({ "target": "player_one" })).await.0, StatusCode::OK);
        assert_eq!(granted_templates(&h.state.db, player.id), vec!["AthenaGlider:Glider_Voyager".to_string()]);
        let offer = shop_offer(&h.state.db, &format!("offer-custom-{id}")).unwrap();
        assert_eq!((offer.price, offer.template_id.as_str()), (1200, "AthenaGlider:Glider_Voyager"));
        let mut fronts = json!([{ "name": "BRDailyStorefront", "catalogEntries": [] }]);
        add_shop_offers(&h.state.db, &mut fronts);
        assert_eq!(fronts[0]["catalogEntries"][0]["title"], "Sky Gold");
        let (_, locker) = h.call("GET", "/api/v1/cosmetics/locker", Some(&token), Value::Null).await;
        assert_eq!(locker["granted"][0]["id"], id);
        assert!(locker["owned"].as_array().unwrap().iter().any(|item| item["template"] == "AthenaGlider:Glider_Voyager"));
        assert_eq!(h.call("POST", &format!("/api/v1/admin/cosmetics/{id}/revoke"), Some(&admin), json!({ "target": "player_one" })).await.0, StatusCode::OK);
        assert!(granted_templates(&h.state.db, player.id).is_empty());
        let (_, locker) = h.call("GET", "/api/v1/cosmetics/locker", Some(&token), Value::Null).await;
        assert!(!locker["owned"].as_array().unwrap().iter().any(|item| item["template"] == "AthenaGlider:Glider_Voyager"));
    }

    #[tokio::test]
    async fn the_loadout_takes_only_locker_items() {
        let h = Harness::new();
        let (_, token) = h.account("player_one", false);
        let paid_without_purchase = json!({ "slot": "outfit", "template": "AthenaCharacter:CID_028_Athena_Commando_F" });
        assert_eq!(h.call("POST", "/api/v1/cosmetics/loadout", Some(&token), paid_without_purchase).await.0, StatusCode::BAD_REQUEST);
        let ok = json!({ "slot": "outfit", "template": "AthenaCharacter:CID_005_Athena_Commando_M_Default" });
        assert_eq!(h.call("POST", "/api/v1/cosmetics/loadout", Some(&token), ok).await.0, StatusCode::OK);
        let wrong_slot = json!({ "slot": "glider", "template": "AthenaCharacter:CID_005_Athena_Commando_M_Default" });
        assert_eq!(h.call("POST", "/api/v1/cosmetics/loadout", Some(&token), wrong_slot).await.0, StatusCode::BAD_REQUEST);
        let unknown = json!({ "slot": "outfit", "template": "AthenaCharacter:CID_999_Not_Real" });
        assert_eq!(h.call("POST", "/api/v1/cosmetics/loadout", Some(&token), unknown).await.0, StatusCode::BAD_REQUEST);
        let (_, equipped) = h.call("GET", "/api/v1/cosmetics/equipped", Some(&token), Value::Null).await;
        assert_eq!(equipped["loadout"]["outfit"], "AthenaCharacter:CID_005_Athena_Commando_M_Default");
    }

    #[tokio::test]
    async fn banner_and_lobby_music_loadouts_remain_account_specific() {
        let h = Harness::new();
        let (_, alice) = h.account("media_alice", false);
        let (_, bob) = h.account("media_bob", false);
        for (slot, template) in [("banner", "HomebaseBannerIcon:StandardBanner2"), ("bannercolor", "HomebaseBannerColor:DefaultColor2"), ("music", "AthenaMusicPack:Retrora_Default")] {
            assert_eq!(h.call("POST", "/api/v1/cosmetics/loadout", Some(&alice), json!({"slot":slot,"template":template})).await.0, StatusCode::OK);
        }
        let (_, saved) = h.call("GET", "/api/v1/cosmetics/equipped", Some(&alice), Value::Null).await;
        assert_eq!(saved["loadout"]["banner"], "HomebaseBannerIcon:StandardBanner2");
        assert_eq!(saved["loadout"]["bannercolor"], "HomebaseBannerColor:DefaultColor2");
        assert_eq!(saved["loadout"]["music"], "AthenaMusicPack:Retrora_Default");
        let (_, other) = h.call("GET", "/api/v1/cosmetics/equipped", Some(&bob), Value::Null).await;
        assert!(other["loadout"].as_object().unwrap().is_empty());
        assert_eq!(h.call("POST", "/api/v1/cosmetics/loadout", Some(&bob), json!({"slot":"music","template":"AthenaMusicPack:Unowned"})).await.0, StatusCode::BAD_REQUEST);
    }

    #[tokio::test]
    async fn build_loadouts_start_empty_and_keep_ownership_and_accounts_separate() {
        let h = Harness::new();
        let (_, alice) = h.account("build_alice", false);
        let (_, bob) = h.account("build_bob", false);
        let equip = json!({"slot":"outfit","template":"AthenaCharacter:CID_005_Athena_Commando_M_Default"});
        let (status, _) = h.call("POST", "/api/v1/cosmetics/loadout", Some(&alice), equip.clone()).await;
        assert_eq!(status, StatusCode::OK);
        let (_, initial) = h.call("GET", "/api/v1/cosmetics/locker?build=28.01", Some(&alice), Value::Null).await;
        assert!(initial["loadout"].as_object().unwrap().is_empty());
        let (status, result) = h.call("POST", "/api/v1/cosmetics/loadout?build=28.01", Some(&alice), equip.clone()).await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(result["pc_synced"], false);
        let (_, saved) = h.call("GET", "/api/v1/cosmetics/locker?build=28.01", Some(&alice), Value::Null).await;
        assert_eq!(saved["loadout"]["outfit"], equip["template"]);
        assert_eq!(initial["owned"], saved["owned"]);
        for (build, token) in [("1.8.1", &alice), ("28.01", &bob)] {
            let (_, profile) = h.call("GET", &format!("/api/v1/cosmetics/equipped?build={build}"), Some(token), Value::Null).await;
            assert!(profile["loadout"].as_object().unwrap().is_empty());
        }
        let (status, _) = h.call("POST", "/api/v1/cosmetics/loadout?build=unknown", Some(&alice), equip).await;
        assert_eq!(status, StatusCode::BAD_REQUEST);
    }

    #[tokio::test]
    async fn build_1241_variants_and_favorites_persist_and_validate_ownership() {
        let h = Harness::new();
        let (alice_acct, alice) = h.account("c2_alice", false);
        let (_, bob) = h.account("c2_bob", false);
        let midas = "AthenaCharacter:CID_694_Athena_Commando_M_CatBurglar";
        {
            let conn = lock(&h.state.db).unwrap();
            conn.execute_batch(
                "CREATE TABLE IF NOT EXISTS mcp_profiles (account TEXT NOT NULL, profile_id TEXT NOT NULL, body TEXT NOT NULL, PRIMARY KEY (account, profile_id));",
            ).unwrap();
            let profile = json!({
                "items": {
                    midas: {
                        "templateId": midas,
                        "attributes": {
                            "item_seen": true,
                            "favorite": false,
                            "variants": [{ "channel": "Material", "active": "Mat1", "owned": ["Mat1", "Mat2"] }]
                        },
                        "quantity": 1
                    }
                }
            });
            conn.execute(
                "INSERT INTO mcp_profiles (account, profile_id, body) VALUES (?1, 'athena', ?2)",
                params![crate::og::render_account_id(alice_acct.id), profile.to_string()],
            ).unwrap();
        }
        // Reject unowned style
        let (st, _) = h.call(
            "POST",
            "/api/v1/cosmetics/loadout?build=12.41",
            Some(&alice),
            json!({"slot":"outfit","template":midas,"variants":[{"channel":"Material","active":"Mat99"}]}),
        ).await;
        assert_eq!(st, StatusCode::BAD_REQUEST);
        // Save owned style and verify echo
        let (st, res) = h.call(
            "POST",
            "/api/v1/cosmetics/loadout?build=12.41",
            Some(&alice),
            json!({"slot":"outfit","template":midas,"variants":[{"channel":"Material","active":"Mat2"}]}),
        ).await;
        assert_eq!(st, StatusCode::OK);
        assert_eq!(res["variants"], json!([{"channel":"Material","active":"Mat2"}]));
        // Save favorite and verify bob cannot favorite alice's skin
        let (st, fav) = h.call(
            "POST",
            "/api/v1/cosmetics/favorite?build=12.41",
            Some(&alice),
            json!({"template":midas,"favorite":true}),
        ).await;
        assert_eq!(st, StatusCode::OK);
        assert_eq!(fav["favorite"], true);
        let (st, _) = h.call(
            "POST",
            "/api/v1/cosmetics/favorite?build=12.41",
            Some(&bob),
            json!({"template":midas,"favorite":true}),
        ).await;
        assert_eq!(st, StatusCode::BAD_REQUEST);
        // Reload locker and confirm persistence
        let (st, locker) = h.call("GET", "/api/v1/cosmetics/locker?build=12.41", Some(&alice), Value::Null).await;
        assert_eq!(st, StatusCode::OK);
        let item = locker["owned"].as_array().unwrap().iter().find(|i| i["template"] == midas).unwrap();
        assert_eq!(item["favorite"], true);
        assert_eq!(item["variants"], json!([{"channel":"Material","active":"Mat2","owned":["Mat1","Mat2"]}]));
    }

    #[tokio::test]
    async fn another_players_upload_cannot_be_deleted_or_worn() {
        let h = Harness::new();
        let (_, owner) = h.account("player_one", false);
        let (_, other) = h.account("player_two", false);
        let (_, item) = h.upload(&owner, &png(16, 16)).await;
        let id = item["id"].as_i64().unwrap();
        assert_eq!(h.call("DELETE", &format!("/api/v1/cosmetics/custom/{id}"), Some(&other), Value::Null).await.0, StatusCode::NOT_FOUND);
        assert_eq!(h.call("GET", &format!("/api/v1/cosmetics/custom/{id}/texture"), Some(&other), Value::Null).await.0, StatusCode::NOT_FOUND);
        assert_eq!(h.call("POST", &format!("/api/v1/cosmetics/custom/{id}/equip"), Some(&other), Value::Null).await.0, StatusCode::FORBIDDEN);
        assert_eq!(h.call("DELETE", &format!("/api/v1/cosmetics/custom/{id}"), Some(&owner), Value::Null).await.0, StatusCode::OK);
        assert_eq!(std::fs::read_dir(h.state.storage.join("cosmetics")).unwrap().count(), 0);
    }
}
