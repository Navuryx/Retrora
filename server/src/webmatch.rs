//! The browser match (`wss://retrora.org/match/`): one shared Battle Royale for browser players and bots. The server
//! decides every shot, every chest and every elimination; a browser only says where it is and what it pressed.
//! The messages are `webport/src/protocol.rs` and the weapons `webport/src/weapons.rs`, the same files the browser builds.

use crate::bots::{self, BusPath, Event, Ground, Killer, Player, State, Storm, Zone};
#[path = "../../webport/src/falling.rs"]
mod falling;
use crate::protocol::*;
use crate::weapons::{along, ray_capsule, Ammo, Inventory, WeaponKind, SLOTS};
use futures_util::{SinkExt, StreamExt};
use std::collections::HashMap;
use std::sync::OnceLock;

#[path = "../../webport/src/build_geometry.rs"]
mod build_geometry;

#[path = "web_integrity.rs"]
mod integrity;

#[path = "web_aim_guard.rs"]
mod aim_guard;

#[cfg(test)]
#[path = "web_cheat_sim.rs"]
mod cheat_sim;

#[path = "web_bot_loot.rs"]
mod bot_loot;

#[path = "../../webport/src/collide.rs"]
mod original_collision;

#[path = "web_props.rs"]
mod world_props;

#[path = "webvoice.rs"]
mod voice;

#[path = "web_observer.rs"]
mod observer;

pub const MAX_WEB_PLAYERS: usize = 100;
const WEB_ID_BASE: u32 = 1000;
const MAX_STEP_PER_TICK: f32 = 2_500.0;
const PAWN_HALF_HEIGHT: f32 = 90.0;
const PAWN_HEIGHT: f32 = 180.0;
const PAWN_RADIUS: f32 = 40.0;
const EYE_ABOVE_CENTRE: f32 = 70.0;
const WARMUP: f32 = WARMUP_SECONDS;
const LANDED_ABOVE_GROUND: f32 = 300.0;
/// No one joins in the last seconds of the drop: they could not get off the bus in time.
const JOIN_CLOSES_BEFORE_DROP_ENDS: f32 = 8.0;
const REACH: f32 = 300.0;
const REACH_UP: f32 = 500.0;
/// How far from your eye a shot may start (the camera sits behind and above the pawn).
const ORIGIN_SLACK: f32 = 450.0;
/// How far away (units, 100 to a metre) an enemy may be and still be sent to a player, and how far an enemy already being sent may
/// drift before it is dropped (so one at the edge does not flicker). Sending a player where everyone is would hand a radar hack the
/// whole match; this is how far a player could plausibly see or hear. See `SharedMatch::snapshot_for`.
const RELEVANT_ENTER: f32 = 12_000.0;
const RELEVANT_LEAVE: f32 = 14_000.0;
/// Enemies this close (7 metres) are sent even behind a wall: footsteps carry that far, and it hides the pop-in where it would
/// show most. Beyond it an enemy is sent only while in line of sight, and for [`OCCLUSION_LINGER`] seconds after, looked for every
/// [`OCCLUSION_RECHECK`] seconds. The bubble is the dial between ESP through nearby walls and enemies appearing late.
const OCCLUSION_BUBBLE: f32 = 700.0;
const OCCLUSION_LINGER: f32 = 0.6;
const OCCLUSION_RECHECK: f32 = 0.2;
const MAX_HEALTH: f32 = 100.0;
const MAX_SHIELD: f32 = 100.0;
const BUILD_CELL: f32 = 512.0;
const BUILD_STOREY: f32 = 384.0;
const BUILD_COST: u32 = 10;
/// How far from the player's feet to the middle of a new piece. The client builds in the cell ahead, a roof or a raised floor one
/// storey up: that middle can be 810 units across and 576 up (about 1000), so 900 refused them most of the time.
const BUILD_REACH: f32 = 1_100.0;
/// Editing reaches what the player aims at (the client casts 1200 units from the eye, at the edge of a piece, up or down a storey).
const BUILD_EDIT_REACH: f32 = 1_800.0;
const MAX_BUILD_CELL: i32 = 1_000;
/// Anti cross-teaming (`check_integrity`): seconds a warned pair may stay together before both are removed, how long a warning
/// counts, and what the players are told.
const TEAMING_GRACE: f32 = 20.0;
const TEAMING_WARNING_LASTS: f32 = 180.0;
const TEAMING_WARNING: &str = "Teaming with enemy players is not allowed. Split up now or you will be removed from the match.";
pub const TEAMING_REMOVED: &str = "You were removed from the match for teaming with an enemy player.";
const MAX_BUILD_PIECES: usize = 5_000;
const MAX_MATERIALS: u32 = 999;
const ITEM_LIFT: f32 = 20.0;
const FRAMES_PER_SECOND: u32 = 60;
const FRAME_BURST: u32 = FRAMES_PER_SECOND * 4;
const RECEIVE_BURST: u32 = FRAME_BURST * 2;

struct FrameBudget {
    available: f64,
    capacity: f64,
    updated: std::time::Instant,
}

impl FrameBudget {
    fn new(now: std::time::Instant, capacity: u32) -> Self {
        Self { available: f64::from(capacity), capacity: f64::from(capacity), updated: now }
    }

    fn take(&mut self, now: std::time::Instant) -> bool {
        let elapsed = now.saturating_duration_since(self.updated).as_secs_f64();
        self.updated = self.updated.max(now);
        self.available = (self.available + elapsed * f64::from(FRAMES_PER_SECOND)).min(self.capacity);
        if self.available < 1.0 { return false }
        self.available -= 1.0;
        true
    }
}
pub const IN_PROGRESS: &str = "a match is in progress";

#[derive(Debug, Clone)]
pub struct WebPlayer {
    warmup_slot: usize,
    party: Option<String>,
    party_size: usize,
    pub name: String,
    pub team: u32,
    pub pos: [f32; 3],
    pub yaw: f32,
    pub health: f32,
    pub shield: f32,
    pub overshield: f32,
    medallions: u8,
    since_weapon_hurt: f32,
    pub alive: bool,
    pub inventory: Inventory,
    pub kills: u32,
    pub admin: bool,
    pub cheats: CheatsView,
    /// What the browser says the pawn is doing (its animation).
    pub pose: u8,
    emote_started_at: Option<f32>,
    emote_blocked: bool,
    pub materials: [u32; 3],
    cosmetics: ActorCosmetics,
    phase: WebPhase,
    last_move: f32,
    movement_credit: f32,
    hurt: f32,
    fall: falling::FallTracker,
    initial_descent: bool,
    /// Watches where the player aims for aim assistance and wallhacks (`aim_guard`).
    aim: aim_guard::AimGuard,
    /// The enemies this player was last sent (`snapshot_for`), so one near the edge of what they may know about does not flicker.
    relevant: std::collections::HashSet<u32>,
    /// When this player last looked for line of sight to each enemy, and until when they may still be sent (`snapshot_for`).
    sight: HashMap<u32, (f32, f32)>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
struct ActorCosmetics {
    outfit: Option<String>,
    pickaxe: Option<String>,
    glider: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum WebPhase {
    Warmup,
    Bus,
    Free,
}

impl WebPlayer {
    fn feet(&self) -> [f32; 3] {
        [self.pos[0], self.pos[1], self.pos[2] - PAWN_HALF_HEIGHT]
    }

    fn eye(&self) -> [f32; 3] {
        [self.pos[0], self.pos[1], self.pos[2] + EYE_ABOVE_CENTRE]
    }

    fn hurt_by(&mut self, amount: f32) -> bool {
        self.hurt_by_weapon(amount, false)
    }

    fn hurt_by_weapon(&mut self, mut amount: f32, use_overshield: bool) -> bool {
        if !self.alive || self.cheats.god || amount <= 0.0 {
            return false;
        }
        self.since_weapon_hurt = 0.0;
        if use_overshield && self.overshield > 0.0 {
            let absorbed = amount.min(self.overshield);
            self.overshield -= absorbed;
            amount -= absorbed;
        }
        let (h, s) = bots::apply_damage(self.health, self.shield, amount);
        self.emote_started_at = None;
        self.emote_blocked = true;
        if emote_seconds(self.pose).is_some() { self.pose = 0; }
        self.health = h;
        self.shield = s;
        h <= 0.0
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Hit {
    pub target: u32,
    pub damage: f32,
    pub eliminated: bool,
}

struct BotBuilder {
    next_build: f32,
    threat: Option<(u32, f32, f32)>,
    pending_edit: Option<(u32, f32)>,
}

pub struct SharedMatch {
    pub id: String,
    queue: String,
    pub build: String,
    pub zero_build: bool,
    ranked: bool,
    ranked_contested: bool,
    mode: MatchMode,
    fill: bool,
    bots: bots::Bots,
    bot_target: u32,
    contested: bool,
    storm: Storm,
    bus: BusPath,
    ground: Box<dyn Ground + Send>,
    props: Option<original_collision::World>,
    players: HashMap<u32, WebPlayer>,
    next_id: u32,
    items: Vec<Item>,
    dropped_magazines: HashMap<u32, u32>,
    next_item: u32,
    medallions_seeded: bool,
    medallion_carriers: std::collections::HashSet<u32>,
    builds: HashMap<(i32, i32, i32, u8, u8), BuildView>,
    next_build: u32,
    bot_builders: HashMap<u32, BotBuilder>,
    next_bot_loot: f32,
    bot_loot_routes: HashMap<u32, bot_loot::LootRoute>,
    rng: bots::Rng,
    log: Vec<ServerMessage>,
    /// How far into `log` the "Earned in matches" V-Bucks have been paid.
    rewarded: usize,
    daily_accounts: HashMap<u32, i64>,
    daily_rewards: Vec<(i64, String, Vec<(&'static str, i64)>)>,
    chapter5_credits: Vec<crate::api::chapter5_progress::Credit>,
    ended: Option<Option<u32>>,
    ended_at: Option<f32>,
    ever_joined: bool,
    now: f32,
    tick: u64,
    integrity: integrity::Integrity,
    /// What the aim guard found, newest last (also recorded as `soft_` flags on the account).
    aim_findings: Vec<(u32, aim_guard::Finding)>,
    /// Enemy pairs (lower id first) warned for teaming, and when (`check_integrity`).
    team_warnings: HashMap<(u32, u32), f32>,
    /// Warnings for one player, until that player's connection sends them.
    notices: Vec<(u32, String)>,
    /// Players to take out of the match, and what they are told.
    removed: HashMap<u32, String>,
}

fn distance(a: [f32; 3], b: [f32; 3]) -> f32 {
    ((a[0] - b[0]).powi(2) + (a[1] - b[1]).powi(2) + (a[2] - b[2]).powi(2)).sqrt()
}

struct BuiltGround<'a> {
    ground: &'a dyn Ground,
    pieces: &'a HashMap<(i32, i32, i32, u8, u8), BuildView>,
    world: Option<&'a original_collision::World>,
}

impl BuiltGround<'_> {
    fn hit(&self, origin: [f32; 3], direction: [f32; 3], reach: f32) -> Option<f32> {
        if !reach.is_finite() || reach <= 0.0 {
            return None;
        }
        let end: [f32; 3] = std::array::from_fn(|axis| origin[axis] + direction[axis] * reach);
        let low: [f32; 3] = std::array::from_fn(|axis| origin[axis].min(end[axis]) - 0.01);
        let high: [f32; 3] = std::array::from_fn(|axis| origin[axis].max(end[axis]) + 0.01);
        let built = self.pieces.values().filter_map(|piece| {
            let base = [piece.cell[0] as f32 * BUILD_CELL, piece.cell[1] as f32 * BUILD_CELL, piece.cell[2] as f32 * BUILD_STOREY + piece.elevation];
            let size = [BUILD_CELL, BUILD_CELL, BUILD_STOREY];
            if (0..3).any(|axis| base[axis] > high[axis] || base[axis] + size[axis] < low[axis]) {
                return None;
            }
            build_geometry::ray_hit(piece.cell, piece.piece, piece.edge, piece.turn, piece.edit_mask, [origin[0], origin[1], origin[2] - piece.elevation], direction, reach)
        }).min_by(f32::total_cmp);
        let original = self.world.and_then(|world| world.segment(origin, end)).map(|fraction| fraction * reach);
        built.into_iter().chain(original).min_by(f32::total_cmp)
    }
}

impl Ground for BuiltGround<'_> {
    fn ground_z(&self, x: f32, y: f32) -> Option<f32> {
        self.ground.ground_z(x, y)
    }

    fn random_land(&self, rng: &mut bots::Rng) -> (f32, f32) {
        self.ground.random_land(rng)
    }

    fn line_of_sight(&self, from: bots::Vec3, to: bots::Vec3) -> bool {
        let origin = array(from);
        let end = array(to);
        let reach = distance(origin, end);
        if !(if self.world.is_some() { world_props::terrain_line_clear(self.ground, self.world, from, to) } else { self.ground.line_of_sight(from, to) }) {
            return false;
        }
        if reach <= 0.001 {
            return true;
        }
        let direction = std::array::from_fn(|axis| (end[axis] - origin[axis]) / reach);
        self.hit(origin, direction, reach).is_none()
    }

    fn walkable_z(&self, x: f32, y: f32, from_z: f32) -> Option<f32> {
        let land = self.ground.ground_z(x, y);
        let top = from_z + 45.0;
        if land.is_some_and(|height| from_z < height + 45.0) {
            if let Some(floor) = self.world.and_then(|world| world.cave_floor([x, y, top], 135.0)) { return Some(floor) }
        }
        let reach = top - land.unwrap_or(from_z - BUILD_STOREY) + 1.0;
        let surface = self.hit([x, y, top], [0.0, 0.0, -1.0], reach).map(|hit| top - hit);
        match (land, surface) {
            (Some(land), Some(surface)) => Some(land.max(surface)),
            (land, surface) => land.or(surface),
        }
    }

    fn can_walk(&self, from: bots::Vec3, to: bots::Vec3) -> bool {
        let delta = [to.0 - from.0, to.1 - from.1, to.2 - from.2];
        let reach = delta.iter().map(|axis| axis * axis).sum::<f32>().sqrt();
        if reach <= 0.001 {
            return true;
        }
        let flat = (delta[0] * delta[0] + delta[1] * delta[1]).sqrt().max(0.001);
        let direction = delta.map(|axis| axis / reach);
        for height in [50.0, 150.0] {
            for side in [-PAWN_RADIUS, 0.0, PAWN_RADIUS] {
                let origin = [from.0 - delta[1] / flat * side, from.1 + delta[0] / flat * side, from.2 + height];
                if self.hit(origin, direction, reach + PAWN_RADIUS).is_some() {
                    return false;
                }
            }
        }
        true
    }
}

fn nearest_build_point(piece: &BuildView, from: [f32; 3]) -> [f32; 3] {
    let mut low = [piece.cell[0] as f32 * BUILD_CELL, piece.cell[1] as f32 * BUILD_CELL, piece.cell[2] as f32 * BUILD_STOREY + piece.elevation];
    let mut high = [low[0] + BUILD_CELL, low[1] + BUILD_CELL, low[2] + BUILD_STOREY];
    match piece.piece {
        0 => {
            let axis = usize::from(piece.edge != 0);
            low[axis] = high[axis];
        }
        1 => high[2] = low[2],
        3 => high[2] = low[2] + 180.0,
        _ => {}
    }
    std::array::from_fn(|axis| from[axis].clamp(low[axis], high[axis]))
}

fn tuple(p: [f32; 3]) -> bots::Vec3 {
    (p[0], p[1], p[2])
}

fn array(p: bots::Vec3) -> [f32; 3] {
    [p.0, p.1, p.2]
}

fn warmup_spawns() -> &'static [[f32; 3]] {
    warmup_spawns_for("1.8.1")
}

fn warmup_spawns_for(build: &str) -> &'static [[f32; 3]] {
    static SPAWNS_181: OnceLock<Vec<[f32; 3]>> = OnceLock::new();
    static SPAWNS_2801: OnceLock<Vec<[f32; 3]>> = OnceLock::new();
    if build == "28.01" {
        SPAWNS_2801.get_or_init(|| {
            let mut starts: Vec<_> = crate::gameserver::map_actors_for("28.01", "playerstart")
                .into_iter()
                .filter(|actor| actor.class == "FortPlayerStartWarmup" && (actor.world == "Athena_POI_Lobby_001" || actor.world == "Helios_Terrain"))
                .filter_map(|actor| actor.world_at.map(array))
                .collect();
            if let Some(ground) = crate::gameserver::island_map_for("28.01") {
                let anchors = starts.len();
                for (dx, dy) in [(180., 0.), (-180., 0.), (0., 180.), (0., -180.), (180., 180.), (-180., -180.)] {
                    for index in 0..anchors {
                        if starts.len() >= MAX_WEB_PLAYERS {
                            return starts;
                        }
                        let [x, y, z] = starts[index];
                        let (x, y) = (x + dx, y + dy);
                        let Some(floor) = ground.ground_z(x, y) else { continue };
                        let center = floor + PAWN_HALF_HEIGHT;
                        if (center - z).abs() <= 120.0 && starts.iter().all(|p| (p[0] - x).hypot(p[1] - y) >= 120.0) {
                            starts.push([x, y, center]);
                        }
                    }
                }
            }
            starts
        })
    } else {
        SPAWNS_181.get_or_init(|| {
            crate::gameserver::map_actors("playerstart")
                .into_iter()
                .filter(|actor| actor.class == "FortPlayerStartWarmup" && actor.world == "Athena_POI_Lobby_001")
                .filter_map(|actor| actor.world_at.map(array))
                .collect()
        })
    }
}

fn bus_player_at(bus: &BusPath, time: f32) -> [f32; 3] {
    let mut at = array(bus.at(time));
    at[2] += PAWN_HALF_HEIGHT;
    at
}

pub(crate) fn party_outfit(db: &crate::db::Db, account_id: i64, build: Option<&str>) -> Option<String> {
    actor_cosmetics(db, account_id, build)
        .outfit
        .or_else(|| if build.is_some() { actor_cosmetics(db, account_id, None).outfit } else { None })
}

fn actor_cosmetics(db: &crate::db::Db, account_id: i64, build: Option<&str>) -> ActorCosmetics {
    let granted = crate::cosmetics::granted_templates(db, account_id);
    let owned = crate::cosmetics::game_owned_items(db, account_id).unwrap_or_default();
    let Ok(rows) = crate::cosmetics::read_loadout(db, account_id, build) else { return ActorCosmetics::default() };
    let mut loadout = ActorCosmetics::default();
    for (slot, value) in rows {
        let serde_json::Value::String(template) = value else { continue };
        if crate::cosmetics::kind_of_template(&template) != Some(slot.as_str()) {
            continue;
        }
        let free = crate::cosmetics::free_locker().iter().any(|item| item.template == template);
        if !free && !granted.iter().any(|item| item == &template) && !owned.iter().any(|item| item.template == template) {
            continue;
        }
        match slot.as_str() {
            "outfit" => loadout.outfit = Some(template),
            "pickaxe" => loadout.pickaxe = Some(template),
            "glider" => loadout.glider = Some(template),
            _ => {}
        }
    }
    loadout
}

fn held_item(player: &WebPlayer) -> Option<String> {
    let kind = player.inventory.current();
    if kind == WeaponKind::Pickaxe {
        Some(player.cosmetics.pickaxe.clone().unwrap_or_else(|| "AthenaPickaxe:DefaultPickaxe".into()))
    } else {
        Some(player.inventory.stats().asset.to_string())
    }
}

fn inventory_view(player: &WebPlayer) -> InventoryView {
    let inv = &player.inventory;
    InventoryView {
        slots: inv.slots.iter().map(|slot| slot.map(|slot| SlotView {
            weapon: slot.stats().asset.to_string(),
            loaded: slot.loaded,
        })).collect(),
        ammo: inv.ammo,
        using_remaining: inv.using.map_or(0.0, |action| action.remaining),
        using_duration: inv.using.map_or(0.0, |action| action.duration),
        selected: Some(inv.selected as u32),
        medallions: player.medallions,
    }
}

impl SharedMatch {
    /// A match made at server time `created_at`: its bus leaves `WARMUP` seconds later.
    pub fn new(id: String, count: u32, difficulty: crate::gameplay::Difficulty, seed: u64, ground: Box<dyn Ground + Send>, mut bus: BusPath, items: Vec<Item>, created_at: f32) -> Self {
        let count = count.min(crate::gameplay::MAX_BOTS);
        bus.started_at = created_at + WARMUP;
        let bots = bots::Bots::new(count, difficulty, seed, &bus, 1, ground.as_ref());
        let mut rng = bots::Rng::new(seed ^ 0x5707);
        let island = crate::gameserver::island_zone(ground.as_ref(), &mut rng);
        let storm = Storm::new(bus.started_at + bus.duration, island, &mut rng, ground.as_ref());
        let next_item = items.iter().map(|i| i.id).max().unwrap_or(0) + 1;
        SharedMatch {
            id,
            queue: String::new(),
            build: "1.8.1".into(),
            zero_build: false,
            ranked: false,
            ranked_contested: false,
            mode: MatchMode::Solo,
            fill: false,
            bots,
            bot_target: count.min(crate::gameplay::MAX_BOTS),
            contested: false,
            storm,
            bus,
            ground,
            props: None,
            players: HashMap::new(),
            next_id: WEB_ID_BASE,
            items,
            dropped_magazines: HashMap::new(),
            next_item,
            medallions_seeded: false,
            medallion_carriers: Default::default(),
            builds: HashMap::new(),
            next_build: 1,
            bot_builders: HashMap::new(),
            next_bot_loot: created_at,
            bot_loot_routes: HashMap::new(),
            rng: bots::Rng::new(seed ^ 0x1007),
            log: Vec::new(),
            rewarded: 0,
            daily_accounts: HashMap::new(),
            daily_rewards: Vec::new(),
            chapter5_credits: Vec::new(),
            ended: None,
            ended_at: None,
            ever_joined: false,
            now: created_at,
            tick: 0,
            integrity: integrity::Integrity::default(),
            aim_findings: Vec::new(),
            team_warnings: HashMap::new(),
            notices: Vec::new(),
            removed: HashMap::new(),
        }
    }

    fn with_playlist(mut self, mode: MatchMode, fill: bool) -> Self {
        self.mode = mode;
        self.fill = fill && mode != MatchMode::Solo;
        self
    }

    pub fn with_rules(mut self, build: &str, zero_build: bool) -> Self {
        self.build = if build == "28.01" { "28.01".into() } else { "1.8.1".into() };
        self.zero_build = zero_build && self.build == "28.01";
        self.bots.configure_rules(self.build == "28.01", self.zero_build);
        self
    }

    pub fn apply_bot_settings(&mut self, settings: crate::gameplay::BotSettings, seed: u64) {
        let count = if settings.enabled { settings.count.min(crate::gameplay::MAX_BOTS) } else { 0 };
        self.bot_target = count;
        self.bots = bots::Bots::new(count, settings.difficulty, seed, &self.bus, 1, self.ground.as_ref());
        self.bots.configure_rules(self.build == "28.01", self.zero_build);
    }

    pub fn for_island(seed: u64, created_at: f32) -> Result<Self, String> {
        Self::for_release("1.8.1", false, seed, created_at)
    }

    pub fn for_release(build: &str, zero_build: bool, seed: u64, created_at: f32) -> Result<Self, String> {
        let release = if build == "28.01" { "28.01" } else { "1.8.1" };
        let ground = crate::gameserver::bot_ground_for(release)?;
        let mut bus = BusPath::random(&mut bots::Rng::new(seed), 0.0, crate::gameserver::BUS_HEIGHT, crate::gameserver::BUS_SPEED);
        if let Some(map) = crate::gameserver::island_map_for(release) {
            bus.fit_to_land(map);
        }
        let prefix = if release == "28.01" { "web28" } else { "web" };
        let mut game = Self::new(format!("{prefix}-{seed:x}"), crate::gameplay::ONLINE_BOTS.count, crate::gameplay::Difficulty::Mixed, seed, ground, bus, map_items_for(release, seed), created_at)
            .with_rules(release, zero_build);
        game.bots.use_online_difficulty();
        if release == "1.8.1" {
            game.props = world_props::load_original_world()?;
            if let Some(world) = &mut game.props { world.set_dynamic_containers(true); }
        }
        Ok(game)
    }

    pub fn players(&self) -> usize {
        self.players.len()
    }

    pub(crate) fn bot_slots(&self) -> usize {
        self.bots.bots.len()
    }

    pub fn player(&self, id: u32) -> Option<&WebPlayer> {
        self.players.get(&id)
    }

    pub fn is_over(&self) -> bool {
        self.ended.is_some()
    }

    pub fn finished_for(&self, now: f32) -> f32 {
        self.ended_at.map(|t| now - t).unwrap_or(0.0)
    }

    pub fn stale(&self, now: f32) -> bool {
        (self.players.is_empty() && (self.ended.is_some() || now > self.bus.started_at + self.bus.drop_until)) || self.finished_for(now) > 30.0
    }

    pub fn bus_view(&self) -> BusView {
        let b = &self.bus;
        let at = |t: f32| array(b.at(t));
        BusView {
            from: at(b.started_at),
            to: at(b.started_at + b.duration),
            depart_at: b.started_at as f64,
            duration: b.duration as f64,
            drop_from: (b.started_at + b.drop_from) as f64,
            drop_until: (b.started_at + b.drop_until) as f64,
        }
    }

    pub fn join(&mut self, name: &str, admin: bool) -> Result<(u32, [f32; 3]), String> {
        self.join_with_cosmetics(name, admin, ActorCosmetics::default())
    }

    fn join_party(&mut self, name: &str, admin: bool, cosmetics: ActorCosmetics, party: Option<&crate::webparties::Group>) -> Result<(u32, [f32; 3]), String> {
        let team = if let Some(party) = party {
            if party.mode != self.mode || party.fill != self.fill || party.size > self.mode.team_size() {
                return Err("The party match settings changed. Ready up again.".into());
            }
            let existing = self.players.values().find(|player| player.party.as_deref() == Some(&party.id)).map(|player| player.team);
            if existing.is_some_and(|team| self.players.values().filter(|player| player.team == team).count() >= self.mode.team_size()) {
                return Err("The party team is full.".into());
            }
            existing
        } else { None };
        let (id, spawn) = self.join_with_cosmetics(name, admin, cosmetics)?;
        if let Some(party) = party {
            let player = self.players.get_mut(&id).expect("the player just joined");
            player.team = team.unwrap_or(id);
            player.party = Some(party.id.clone());
            player.party_size = party.size;
            self.bots.set_player_team(id, Some(team.unwrap_or(id)));
            self.rebalance_bots();
        }
        Ok((id, spawn))
    }

    fn join_closed(&self, now: f32) -> bool {
        self.ended.is_some() || now > self.bus.started_at + self.bus.drop_until - JOIN_CLOSES_BEFORE_DROP_ENDS
    }

    fn join_with_cosmetics(&mut self, name: &str, admin: bool, cosmetics: ActorCosmetics) -> Result<(u32, [f32; 3]), String> {
        if self.join_closed(self.now) {
            return Err(IN_PROGRESS.into());
        }
        if self.players.len() >= MAX_WEB_PLAYERS {
            return Err("the match is full".into());
        }
        let id = self.next_id;
        self.next_id += 1;
        let team = if self.fill {
            let mut sizes = std::collections::BTreeMap::<u32, usize>::new();
            for player in self.players.values() {
                *sizes.entry(player.team).or_default() += 1;
            }
            sizes.into_iter().find(|(team, size)| {
                let grouped: Vec<_> = self.players.values().filter(|player| player.team == *team && player.party.is_some()).collect();
                let reserved = grouped.iter().map(|player| player.party_size).max().unwrap_or(0).saturating_sub(grouped.len());
                *size + reserved < self.mode.team_size()
            }).map(|(team, _)| team).unwrap_or(id)
        } else {
            id
        };
        let phase = if self.now < self.bus.started_at { WebPhase::Warmup } else { WebPhase::Bus };
        let starts = warmup_spawns_for(&self.build);
        let warmup_slot = if self.build == "28.01" && phase == WebPhase::Warmup {
            (0..starts.len()).find(|slot| self.players.values().all(|p| p.warmup_slot != *slot))
                .ok_or("No free Helios warmup spawn")?
        } else {
            (id - WEB_ID_BASE) as usize % starts.len().max(1)
        };
        let spawn = match phase {
            WebPhase::Warmup => starts.get(warmup_slot).copied().unwrap_or_else(|| bus_player_at(&self.bus, self.bus.started_at)),
            WebPhase::Bus => bus_player_at(&self.bus, self.now),
            WebPhase::Free => bus_player_at(&self.bus, self.now),
        };
        let name: String = name.chars().filter(|c| !c.is_control()).take(24).collect();
        let name = if name.trim().is_empty() { format!("Player {id}") } else { name };
        let player = WebPlayer {
            warmup_slot,
            party: None,
            party_size: 0,
            name,
            team,
            pos: spawn,
            yaw: if phase == WebPhase::Warmup { 0.0 } else { self.bus.yaw },
            health: MAX_HEALTH,
            shield: 0.0,
            overshield: if self.zero_build { 50.0 } else { 0.0 },
            medallions: 0,
            since_weapon_hurt: 10.0,
            alive: true,
            inventory: Inventory::default(),
            kills: 0,
            admin,
            cheats: CheatsView::default(),
            pose: if phase == WebPhase::Warmup { 5 } else { 0 },
            emote_started_at: None,
            emote_blocked: false,
            materials: [0; 3],
            cosmetics,
            phase,
            last_move: self.now,
            movement_credit: MAX_STEP_PER_TICK,
            hurt: 0.0,
            fall: falling::FallTracker::default(),
            initial_descent: false,
            aim: Default::default(),
            relevant: Default::default(),
            sight: Default::default(),
        };
        self.players.insert(id, player);
        self.bots.set_player_team(id, Some(team));
        self.rebalance_bots();
        self.ever_joined = true;
        Ok((id, spawn))
    }

    /// A browser's position. Too far from the last one and it is refused: the caller sends the player back to where the
    /// server has them, and the allowance starts again from now (waiting does not buy a longer step).
    pub fn moved(&mut self, id: u32, pos: [f32; 3], yaw: f32, pose: u8) -> Result<(), String> {
        if !pos.iter().all(|v| v.is_finite()) || !yaw.is_finite() {
            return Err("not a position".into());
        }
        let now = self.now;
        let feet_z = pos[2] - PAWN_HALF_HEIGHT;
        let grounded = BuiltGround { ground: self.ground.as_ref(), pieces: &self.builds, world: self.props.as_ref() }
            .walkable_z(pos[0], pos[1], feet_z).is_some_and(|floor| (feet_z - floor).abs() <= 5.0);
        let ch5 = self.build == "28.01";
        let p = self.players.get_mut(&id).ok_or("not in the match")?;
        if !p.alive {
            return Ok(());
        }
        if p.phase == WebPhase::Warmup && now >= self.bus.started_at {
            p.phase = WebPhase::Bus;
            p.pos = bus_player_at(&self.bus, now);
            p.yaw = self.bus.yaw;
            p.pose = 0;
            p.last_move = now;
            return Ok(());
        }
        let mut requested_bus_exit = false;
        if p.phase == WebPhase::Bus {
            let drop_start = self.bus.started_at + self.bus.drop_from;
            let drop_end = self.bus.started_at + self.bus.drop_until;
            if now >= drop_end {
                p.phase = WebPhase::Free;
                p.initial_descent = true;
                p.pos = bus_player_at(&self.bus, drop_end);
                p.pose = 2;
                p.last_move = now;
            } else if now < drop_start || !matches!(pose, 2 | 3) {
                p.pos = bus_player_at(&self.bus, now);
                p.yaw = self.bus.yaw;
                p.pose = 0;
                p.last_move = now;
                return Ok(());
            } else {
                requested_bus_exit = true;
            }
        }
        let elapsed = (now - p.last_move).clamp(0.0, 0.25);
        let ticks = (elapsed / (TICK_MS as f32 / 1000.0)).clamp(1.0, 10.0);
        let step = distance(pos, p.pos);
        let rate = if p.admin && p.cheats.fly { 8000.0 } else { 5000.0 };
        p.movement_credit = (p.movement_credit + elapsed * rate).min(MAX_STEP_PER_TICK);
        p.last_move = now;
        if step > p.movement_credit {
            let found = if crate::moderation::enabled() && !p.admin { p.aim.rejected_move(now) } else { Vec::new() };
            self.report_aim(id, found);
            return Err("moved too far".into());
        }
        if p.phase == WebPhase::Warmup && !(p.admin && p.cheats.fly) {
            let feet_z = pos[2] - PAWN_HALF_HEIGHT;
            let valid_ground = self.ground.ground_z(pos[0], pos[1]).map(|ground| feet_z >= ground - 100.0 && feet_z <= ground + 1_500.0).unwrap_or(false);
            if !valid_ground {
                return Err("moved too far".into());
            }
        }
        // Anti-noclip: non-admin players without admin-panel `noclip`/`fly` cannot travel far below the terrain surface.
        if crate::moderation::enabled() && p.phase == WebPhase::Free && !p.admin && !p.cheats.noclip && !p.cheats.fly {
            let feet_z = pos[2] - PAWN_HALF_HEIGHT;
            if let Some(ground) = self.ground.ground_z(pos[0], pos[1]) {
                if feet_z < ground - 350.0 {
                    let found = p.aim.rejected_move(now);
                    self.report_aim(id, found);
                    return Err("moved too far".into());
                }
            }
        }
        p.movement_credit -= step;
        if requested_bus_exit {
            p.phase = WebPhase::Free;
            p.initial_descent = true;
        }
        let speed_found = if crate::moderation::enabled() && !p.admin && !p.cheats.fly && p.phase == WebPhase::Free && !p.initial_descent {
            p.aim.ground_move(now, [pos[0], pos[1]], grounded, if ch5 { 1_650.0 } else { 1_250.0 })
        } else {
            Vec::new()
        };
        let heal_move_limit = if ch5 { 260.0 * elapsed.max(0.05) + 4.0 } else { 2.0 };
        if step > heal_move_limit || !matches!(p.phase, WebPhase::Free) { p.inventory.using = None; }
        p.pos = pos;
        p.yaw = yaw;
        let wants_dance = emote_seconds(pose).is_some() && step <= 2.0 * ticks && matches!(p.phase, WebPhase::Warmup | WebPhase::Free);
        if !wants_dance {
            p.emote_started_at = None;
            if emote_seconds(pose).is_none() { p.emote_blocked = false; }
        } else if !p.emote_blocked {
            p.emote_started_at.get_or_insert(self.now);
        }
        p.pose = if wants_dance && !p.emote_blocked && p.emote_started_at.is_some() {
            pose
        } else if emote_seconds(pose).is_some() {
            0
        } else if crate::protocol::leviathan_action(pose).is_some()
            && p.cosmetics.pickaxe.as_deref().is_some_and(|template| template.eq_ignore_ascii_case(crate::protocol::LEVIATHAN_PICKAXE))
            && matches!(p.phase, WebPhase::Warmup | WebPhase::Free) && p.inventory.current() == WeaponKind::Pickaxe {
            pose
        } else if crate::protocol::leviathan_action(pose).is_some() && harvest_frame(pose).is_none() {
            0
        } else if harvest_frame(pose).is_some()
            && matches!(p.phase, WebPhase::Warmup | WebPhase::Free) && p.inventory.current() == WeaponKind::Pickaxe {
            pose
        } else if jump_frame(pose).is_some() && matches!(p.phase, WebPhase::Warmup | WebPhase::Free) {
            pose
        } else if crate::protocol::aim_index(pose).is_some() {
            if matches!(p.phase, WebPhase::Warmup | WebPhase::Free) && p.inventory.stats().ammo.is_some() { pose } else { 0 }
        } else if p.phase == WebPhase::Warmup {
            if matches!(pose, 0 | 1 | 4 | 6) || crate::protocol::is_crouch_walk(pose) || crate::protocol::is_crouch_sprint(pose) || crate::protocol::direction_parts(pose).is_some() { pose } else { 0 }
        } else if crate::protocol::is_crouch_walk(pose) || crate::protocol::is_crouch_sprint(pose) || crate::protocol::direction_parts(pose).is_some() {
            pose
        } else {
            pose.min(6)
        };
        let protected = p.phase != WebPhase::Free || p.initial_descent || (p.admin && p.cheats.fly);
        let amount = p.fall.observe(feet_z, grounded, protected);
        if grounded { p.initial_descent = false; }
        let eliminated = amount > 0.0 && !p.cheats.god && {
            p.health = (p.health - amount).max(0.0);
            p.inventory.using = None;
            p.emote_started_at = None;
            p.hurt = now;
            p.health <= 0.0
        };
        if eliminated { self.eliminate_player(id, None, Cause::Fall); }
        if !speed_found.is_empty() { self.report_aim(id, speed_found); }
        Ok(())
    }

    pub fn emote(&mut self, id: u32, playing: bool) -> bool {
        if playing { return self.play_emote(id, DANCE_POSE) }
        let Some(player) = self.players.get_mut(&id).filter(|player| player.alive) else { return false };
        player.emote_started_at = None;
        player.emote_blocked = true;
        if emote_seconds(player.pose).is_some() { player.pose = 0; }
        true
    }

    pub fn place_at(&mut self, id: u32, pos: [f32; 3], yaw: f32) -> Result<(), String> {
        if !pos.iter().all(|v| v.is_finite()) || !yaw.is_finite() {
            return Err("not a position".into());
        }
        let p = self.players.get_mut(&id).ok_or("not in the match")?;
        if !p.alive {
            return Ok(());
        }
        p.pos = pos;
        p.yaw = yaw;
        p.last_move = self.now;
        Ok(())
    }

    pub fn play_emote(&mut self, id: u32, pose: u8) -> bool {
        if emote_seconds(pose).is_none() { return false }
        let Some(player) = self.players.get_mut(&id).filter(|player| player.alive) else { return false };
        if player.emote_started_at.is_some() || self.ended.is_some()
            || !matches!(player.phase, WebPhase::Warmup | WebPhase::Free) || matches!(player.pose, 2 | 3) { return false }
        player.emote_started_at = Some(self.now);
        player.inventory.using = None;
        player.emote_blocked = false;
        player.pose = pose;
        true
    }

    pub fn leave(&mut self, id: u32) {
        self.pay_rewards();
        self.flush_daily_rewards();
        self.daily_accounts.remove(&id);
        if let Some(player) = self.players.remove(&id) {
            if self.ended.is_none() { self.drop_medallions(player.feet(), player.medallions); }
        }
        self.bots.set_player_team(id, None);
        self.rebalance_bots();
    }

    fn rebalance_bots(&mut self) {
        let target = (self.bot_target as usize).min(MAX_WEB_PLAYERS.saturating_sub(self.players.len()));
        let removed_carriers: Vec<_> = self.bots.bots.iter().skip(target)
            .filter_map(|bot| self.medallion_carriers.remove(&bot.id).then_some(array(bot.pos))).collect();
        self.bots.bots.truncate(target);
        for at in removed_carriers { self.drop_medallions(at, 1); }
        if self.now >= self.bus.started_at {
            return;
        }
        if self.bots.bots.len() < target {
            let count = target - self.bots.bots.len();
            let difficulty = if self.bots.mixed_difficulty { crate::gameplay::Difficulty::Mixed } else { self.bots.difficulty };
            let mut added = bots::Bots::new(count as u32, difficulty, self.rng.next_u64(), &self.bus, 1, self.ground.as_ref());
            added.configure_rules(self.build == "28.01", self.zero_build);
            for mut bot in added.bots.drain(..) {
                let Some(id) = (1..=crate::gameplay::MAX_BOTS).find(|id| !self.bots.bots.iter().any(|existing| existing.id == *id)) else { break };
                bot.id = id;
                bot.name = bots::bot_name(id);
                bot.personality = bots::Personality::for_id(id);
                self.bots.bots.push(bot);
            }
        }
        for bot in &mut self.bots.bots {
            bot.team = None;
        }
        if self.fill {
            let mut groups = std::collections::BTreeMap::<u32, (usize, usize)>::new();
            for player in self.players.values() {
                let entry = groups.entry(player.team).or_default();
                entry.0 += 1;
                entry.1 = entry.1.max(player.party_size);
            }
            for (team, (humans, party_size)) in groups {
                let reserved = party_size.saturating_sub(humans);
                let mut slots = self.mode.team_size().saturating_sub(humans + reserved);
                for bot in &mut self.bots.bots {
                    if slots == 0 {
                        break;
                    }
                    if bot.team.is_none() {
                        bot.team = Some(team);
                        slots -= 1;
                    }
                }
            }
        }
    }

    fn players_left(&self) -> u32 {
        let mut teams: std::collections::HashSet<u32> = self.players.values().filter(|p| p.alive).map(|p| p.team).collect();
        teams.extend(self.bots.bots.iter().filter(|b| b.alive()).map(|b| b.team.unwrap_or(u32::MAX - b.id)));
        teams.len() as u32
    }

    fn landed(&self, feet: [f32; 3]) -> bool {
        self.ground.ground_z(feet[0], feet[1]).is_some_and(|ground| (-PAWN_HALF_HEIGHT..LANDED_ABOVE_GROUND).contains(&(feet[2] - ground)))
            || self.first_build_hit([feet[0], feet[1], feet[2] + 1.0], [0.0, 0.0, -1.0], LANDED_ABOVE_GROUND + 1.0).is_some()
            || self.props.as_ref().and_then(|world| world.floor(feet[0], feet[1], feet[2] + 1.0, LANDED_ABOVE_GROUND + 1.0)).is_some()
    }

    fn as_bot_players(&self) -> Vec<Player> {
        self.players
            .iter()
            .map(|(&id, p)| {
                let feet = p.feet();
                Player { id, pos: tuple(feet), alive: p.alive, targetable: p.phase == WebPhase::Free && p.alive && !p.cheats.god && self.landed(feet) }
            })
            .collect()
    }

    fn eliminate_player(&mut self, id: u32, by: Option<u32>, cause: Cause) {
        let Some(p) = self.players.get_mut(&id).filter(|p| p.alive) else { return };
        p.alive = false;
        p.emote_started_at = None;
        p.emote_blocked = true;
        if emote_seconds(p.pose).is_some() { p.pose = 0; }
        p.health = 0.0;
        p.shield = 0.0;
        p.overshield = 0.0;
        let medallions = std::mem::take(&mut p.medallions);
        let at = p.feet();
        let drop = p.inventory.slot().copied().map(|s| (s, p.feet()));
        self.log.push(ServerMessage::Eliminated { victim: id, by, cause });
        if let Some((slot, at)) = drop {
            self.drop_item(slot, at);
        }
        self.drop_medallions(at, medallions);
        if let Some(killer) = by.and_then(|k| self.players.get_mut(&k)) {
            killer.kills += 1;
        }
        self.daily_elimination(id, by);
    }

    fn queue_daily(&mut self, player: u32, event: &str, counts: Vec<(&'static str, i64)>) {
        if self.now < self.bus.started_at { return; }
        if let Some(&account) = self.daily_accounts.get(&player) {
            self.daily_rewards.push((account, format!("{}:{event}", self.id), counts));
        }
    }

    fn daily_finish(&mut self, player: u32, opponents: usize, victory: bool) {
        let mut counts = vec![("complete_athena", 1)];
        if self.mode == MatchMode::Solo && opponents < 25 { counts.push(("complete_athena_solo_top", 1)); }
        self.queue_daily(player, "finish", counts);
        if victory && !cfg!(test) && self.daily_accounts.contains_key(&player) {
            if let Some(participant) = self.players.get(&player) {
                crate::api::reward_vbucks_later(participant.name.clone(), crate::gameplay::MatchReward::Victory, format!("{}-win{player}", self.id));
            }
        }
        if self.build == "28.01" && self.now >= self.bus.started_at {
            if let (Some(&account), Some(participant)) = (self.daily_accounts.get(&player), self.players.get(&player)) {
                if participant.phase == WebPhase::Free && !participant.initial_descent {
                    self.chapter5_credits.push(crate::api::chapter5_progress::Credit {
                        account, match_id: self.id.clone(), eliminations: participant.kills, victory,
                        ranked_zero_build: (self.ranked && self.ranked_contested).then_some(self.zero_build),
                    });
                }
            }
        }
    }

    fn daily_elimination(&mut self, victim: u32, killer: Option<u32>) {
        let survivors: Vec<_> = self.players.iter().filter(|(_, player)| player.alive).map(|(&id, _)| id).collect();
        let opponents = survivors.len() + self.bots.bots.iter().filter(|bot| bot.alive()).count();
        let victim_team = self.players.get(&victim).map(|player| player.team);
        for survivor in survivors {
            if survivor == victim || self.players.get(&survivor).is_some_and(|player| Some(player.team) == victim_team) { continue; }
            let mut counts = vec![("outlive_athena", 1)];
            if self.mode == MatchMode::Solo { counts.push(("outlive_athena_solo", 1)); }
            self.queue_daily(survivor, &format!("outlive:{victim}"), counts);
        }
        if let Some(killer) = killer.filter(|&id| id != victim) {
            self.queue_daily(killer, &format!("kill:{victim}"), vec![("killingblow_athena_player", 1)]);
        }
        if let Some(team) = victim_team {
            self.daily_finish(victim, opponents, false);
            if !cfg!(test) {
                for (name, place) in self.paid_placements(team) {
                    crate::api::reward_vbucks_later(name, crate::gameplay::MatchReward::Placement(place), format!("{}-place", self.id));
                }
            }
        }
    }

    fn paid_placements(&self, team: u32) -> Vec<(String, usize)> {
        if self.now < self.bus.started_at {
            return Vec::new();
        }
        let surviving_teams: std::collections::HashSet<_> = self.players.values()
            .filter(|player| player.alive).map(|player| player.team).collect();
        let place = surviving_teams.len() + self.bots.alive() + 1;
        if surviving_teams.contains(&team) || !(2..=25).contains(&place) {
            return Vec::new();
        }
        self.players.iter()
            .filter(|(id, player)| player.team == team && player.phase == WebPhase::Free
                && !player.initial_descent && self.daily_accounts.contains_key(id))
            .map(|(_, player)| (player.name.clone(), place))
            .collect()
    }

    fn flush_daily_rewards(&mut self) {
        let rewards = std::mem::take(&mut self.daily_rewards);
        let chapter5 = std::mem::take(&mut self.chapter5_credits);
        if cfg!(test) { return; }
        crate::api::reward_web_dailies_later(rewards);
        crate::api::chapter5_progress::reward_later(chapter5);
    }

    fn pay_rewards(&mut self) {
        use crate::gameplay::MatchReward;
        let fresh: Vec<(String, MatchReward, String)> = self.log[self.rewarded.min(self.log.len())..]
            .iter()
            .filter_map(|event| match event {
                ServerMessage::Eliminated { victim, by: Some(by), .. } if by != victim && self.daily_accounts.contains_key(by) => self
                    .players
                    .get(by)
                    .map(|p| (p.name.clone(), MatchReward::Elimination, format!("{}-k{victim}", self.id))),
                _ => None,
            })
            .collect();
        self.rewarded = self.log.len();
        if cfg!(test) {
            return;
        }
        for (name, reward, id) in fresh {
            crate::api::reward_vbucks_later(name, reward, id);
        }
    }

    pub fn tick(&mut self, now: f32) {
        self.pay_rewards();
        self.flush_daily_rewards();
        let dt = (now - self.now).clamp(0.0, 1.0);
        self.now = now;
        self.tick += 1;
        if self.ended.is_some() {
            return;
        }
        if self.ranked && now >= self.bus.started_at && !self.ranked_contested {
            let accounts: std::collections::HashSet<_> = self.players.iter()
                .filter(|(_, player)| player.alive)
                .filter_map(|(id, _)| self.daily_accounts.get(id)).collect();
            if accounts.len() < 2 {
                for &id in self.players.keys() {
                    self.removed.insert(id, "Ranked Solo needs a second signed-in player. Return to the lobby and try again.".into());
                }
                return;
            }
            self.ranked_contested = true;
        }
        if self.build == "28.01" && now >= self.bus.started_at && !self.medallions_seeded {
            self.seed_medallions();
        }
        for p in self.players.values_mut() {
            if p.emote_started_at.is_some_and(|start| crate::protocol::emote_expired(p.pose, now - start))
                || !p.alive || !matches!(p.phase, WebPhase::Warmup | WebPhase::Free) {
                p.emote_started_at = None;
                p.emote_blocked = true;
                if emote_seconds(p.pose).is_some() { p.pose = 0; }
            }
            match p.phase {
                WebPhase::Warmup if now >= self.bus.started_at => {
                    p.phase = WebPhase::Bus;
                    p.pos = bus_player_at(&self.bus, now);
                    p.yaw = self.bus.yaw;
                    p.pose = 0;
                    p.last_move = now;
                }
                WebPhase::Bus if now >= self.bus.started_at + self.bus.drop_until => {
                    p.phase = WebPhase::Free;
                    p.initial_descent = true;
                    p.pos = bus_player_at(&self.bus, self.bus.started_at + self.bus.drop_until);
                    p.pose = 2;
                    p.last_move = now;
                }
                WebPhase::Bus => {
                    p.pos = bus_player_at(&self.bus, now);
                    p.yaw = self.bus.yaw;
                    p.pose = 0;
                }
                _ => {}
            }
            p.inventory.tick(dt);
            p.since_weapon_hurt += dt;
            if self.zero_build && p.alive && p.since_weapon_hurt >= 6.5 && p.overshield < 50.0 {
                p.overshield = (p.overshield + 10.0 * dt).min(50.0);
            }
            if p.alive && p.phase == WebPhase::Free && p.medallions > 0 {
                p.shield = medallion_shield(p.shield, p.medallions, p.since_weapon_hurt, dt);
            }
            if p.alive { p.inventory.tick_use(&mut p.health, &mut p.shield, dt); } else { p.inventory.using = None; }
        }
        let formed = now >= self.storm.start_at;
        let state = self.storm.at(now);
        let zone = formed.then_some(state.zone);
        self.tick_bot_supplies(zone);
        let players = self.as_bot_players();
        let ground = BuiltGround { ground: self.ground.as_ref(), pieces: &self.builds, world: self.props.as_ref() };
        let mut events = self.bots.tick(now, dt, &self.bus, &ground, &players, zone);
        if let Some(z) = zone {
            events.extend(self.bots.storm_damage(z, state.damage, dt));
            self.storm_hurts_players(z, state.damage, dt);
        }
        for e in events {
            match e {
                Event::ShotPlayer { bot, player, damage } if damage > 0.0 => {
                    self.bot_shot_player(bot, player, damage);
                }
                Event::Eliminated { victim, by } => {
                    self.drop_bot_loot(victim);
                    let (by, cause) = match by {
                        Killer::Bot(k) => (Some(k), Cause::Bot),
                        Killer::Player(p) => (Some(p), Cause::Player),
                        Killer::Storm => (None, Cause::Storm),
                    };
                    self.log.push(ServerMessage::Eliminated { victim, by, cause });
                    self.daily_elimination(victim, by);
                }
                _ => {}
            }
        }
        if !self.zero_build {
            self.tick_bot_cover();
        }
        self.check_integrity(now);
        self.check_end(now);
        self.flush_daily_rewards();
    }

    /// Retrora's anti cross-teaming. A pair of enemies caught cooperating (`integrity`: together 30 s, never fighting, both
    /// hurting the same two other teams) is warned. If they are still together and still not fighting [`TEAMING_GRACE`] seconds
    /// after the warning, both are taken out of the match, and the removal counts towards a ban
    /// (`moderation::cross_teaming_removed`). Admins are never checked.
    fn check_integrity(&mut self, now: f32) {
        if !crate::moderation::enabled() {
            return;
        }
        let participants: Vec<_> = self.players.iter().map(|(&id, player)| integrity::Participant {
            id, team: player.team, pos: player.pos,
            eligible: player.alive && !player.admin && player.phase == WebPhase::Free && self.landed(player.feet()),
        }).collect();
        for (first, second) in self.integrity.check(now, &participants) {
            self.team_warnings.insert((first, second), now);
            for id in [first, second] {
                self.notices.push((id, TEAMING_WARNING.into()));
            }
            let detail = format!("Match {}: {} and {} warned for teaming with an enemy", self.id, first, second);
            self.flag_players(&[first, second], |db, account| crate::moderation::flag(db, account, "soft_cross_teaming_warning", &detail));
        }
        self.team_warnings.retain(|_, warned| now - *warned <= TEAMING_WARNING_LASTS);
        let caught: Vec<_> = self.team_warnings.iter()
            .filter(|(pair, warned)| self.integrity.together_since(**pair).is_some_and(|since| now - since.max(**warned) >= TEAMING_GRACE))
            .map(|(pair, _)| *pair)
            .collect();
        for (first, second) in caught {
            self.team_warnings.remove(&(first, second));
            if self.removed.contains_key(&first) || self.removed.contains_key(&second) {
                continue;
            }
            for id in [first, second] {
                self.removed.insert(id, TEAMING_REMOVED.into());
            }
            let names: Vec<_> = [first, second].iter().filter_map(|id| self.players.get(id)).map(|player| player.name.clone()).collect();
            println!("[web] match {}: {} removed for teaming with an enemy after a warning", self.id, names.join(" and "));
            let detail = format!("Match {}: removed with {} for teaming after a warning", self.id, names.join(" and "));
            self.flag_players(&[first, second], |db, account| { crate::moderation::cross_teaming_removed(db, account, &detail); });
        }
    }

    /// Runs `record` for the account of each of these players that has one.
    fn flag_players(&self, ids: &[u32], record: impl Fn(&crate::db::Db, i64)) {
        let Ok(db) = crate::open_db() else { return };
        for id in ids {
            if let Some(player) = self.players.get(id) {
                if let Ok(Some(account)) = crate::db::account_by_name(&db, &player.name) {
                    record(&db, account.id);
                }
            }
        }
    }

    fn moved_with_view(&mut self, id: u32, pos: [f32; 3], yaw: f32, pitch: f32, pose: u8) -> Result<(), String> {
        if !pitch.is_finite() {
            return Err("invalid movement".into());
        }
        self.moved(id, pos, yaw, pose)?;
        self.looked(id, yaw, pitch);
        Ok(())
    }

    /// Where a player says they are looking (`Move`'s yaw and pitch). Feeds the aim guard, and a few times a second checks whether
    /// the view rests on an enemy that terrain hides (`aim_guard`: a wallhack looks at what it should not be able to see).
    pub fn looked(&mut self, id: u32, yaw: f32, pitch: f32) {
        if !crate::moderation::enabled() || !yaw.is_finite() || !pitch.is_finite() { return }
        let now = self.now;
        let Some(p) = self.players.get_mut(&id).filter(|p| p.alive && !p.admin && p.phase == WebPhase::Free) else { return };
        p.aim.look(now, yaw, pitch);
        if !p.aim.watch_due(now) { return }
        let (eye, team) = (p.eye(), p.team);
        let view = aim_guard::direction(yaw, pitch);
        let on_view = self.enemy_feet(id, team).into_iter().filter_map(|(who, foot)| {
            let centre = [foot[0], foot[1], foot[2] + PAWN_HEIGHT * 0.5];
            let to = [centre[0] - eye[0], centre[1] - eye[1], centre[2] - eye[2]];
            let range = (to[0] * to[0] + to[1] * to[1] + to[2] * to[2]).sqrt();
            (range > 300.0 && range < 6_000.0 && aim_guard::angle_between(view, to) <= aim_guard::HIDDEN_ANGLE
                && !self.sight_clear(eye, centre)).then_some(who)
        }).collect::<Vec<_>>();
        let found = self.players.get_mut(&id).map(|p| p.aim.watch(now, &on_view)).unwrap_or_default();
        self.report_aim(id, found);
    }

    /// Everyone alive who is not on `team` (bots and players), with where they stand.
    fn enemy_feet(&self, id: u32, team: u32) -> Vec<(u32, [f32; 3])> {
        let bots = self.bots.bots.iter().filter(|b| b.alive() && b.state != State::OnBus).map(|b| (b.id, array(b.pos)));
        let players = self.players.iter().filter(|(other, q)| **other != id && q.alive && q.team != team).map(|(other, q)| (*other, q.feet()));
        bots.chain(players).collect()
    }

    /// A gun shot, judged by the aim guard: which enemy it was most plausibly meant for, then whether the shooter's aim looks
    /// assisted (`aim_guard`). Pickaxe swings and admins are not judged.
    fn audit_shot(&mut self, id: u32, origin: [f32; 3], dir: [f32; 3], range: f32) {
        if !crate::moderation::enabled() { return }
        let Some(p) = self.players.get(&id).filter(|p| !p.admin) else { return };
        let team = p.team;
        let aimed = self.enemy_feet(id, team).into_iter().filter_map(|(_, foot)| {
            let centre = [foot[0], foot[1], foot[2] + PAWN_HEIGHT * 0.5];
            let to = [centre[0] - origin[0], centre[1] - origin[1], centre[2] - origin[2]];
            let distance = (to[0] * to[0] + to[1] * to[1] + to[2] * to[2]).sqrt();
            let error = aim_guard::angle_between(dir, to);
            (distance <= range && error <= 6.0 && self.sight_clear(origin, centre)).then_some(aim_guard::Aimed { error, distance })
        }).min_by(|a, b| a.error.total_cmp(&b.error));
        let now = self.now;
        let found = self.players.get_mut(&id).map(|p| p.aim.shot(now, dir, aimed)).unwrap_or_default();
        self.report_aim(id, found);
    }

    /// Notes what the aim guard found: kept in `aim_findings` and recorded as a `soft_` flag (read by an admin, never an automatic ban).
    fn report_aim(&mut self, id: u32, found: Vec<aim_guard::Finding>) {
        for finding in found {
            if self.aim_findings.len() >= 200 { self.aim_findings.remove(0); }
            self.aim_findings.push((id, finding));
            let detail = format!("Match {}: {finding:?}", self.id);
            if !cfg!(test) {
                self.flag_players(&[id], |db, account| {
                    crate::moderation::flag(db, account, finding.kind(), &detail);
                    let _ = crate::rac::after_detection(db, account, finding.kind(), crate::moderation::default_autoban());
                });
            }
        }
    }

    /// Takes this player's warnings, and says whether (and why) the player is to leave the match.
    fn notices_for(&mut self, id: u32) -> (Vec<String>, Option<String>) {
        let mut mine = Vec::new();
        self.notices.retain(|(to, text)| if *to == id { mine.push(text.clone()); false } else { true });
        (mine, self.removed.get(&id).cloned())
    }

    fn storm_hurts_players(&mut self, zone: Zone, per_second: f32, dt: f32) {
        let mut dead = Vec::new();
        for (&id, p) in self.players.iter_mut().filter(|(_, p)| p.alive) {
            if zone.contains(p.pos[0], p.pos[1]) {
                p.hurt = 0.0;
                continue;
            }
            p.hurt += dt;
            while p.hurt >= 1.0 {
                p.hurt -= 1.0;
                if p.hurt_by(per_second) {
                    dead.push(id);
                }
            }
        }
        for id in dead {
            self.eliminate_player(id, None, Cause::Storm);
        }
    }

    fn check_end(&mut self, now: f32) {
        if !self.ever_joined || now < self.bus.started_at {
            return;
        }
        let mut participants: std::collections::HashSet<u32> = self.players.values().map(|player| player.team).collect();
        participants.extend(self.bots.bots.iter().map(|bot| u32::MAX - bot.id));
        if participants.len() >= 2 { self.contested = true; }
        let mut survivors = std::collections::BTreeMap::<u32, u32>::new();
        for (&id, player) in self.players.iter().filter(|(_, player)| player.alive) {
            survivors.entry(player.team).or_insert(id);
        }
        for bot in self.bots.bots.iter().filter(|bot| bot.alive()) {
            survivors.insert(u32::MAX - bot.id, bot.id);
        }
        if survivors.is_empty() || (self.contested && survivors.len() == 1) {
            let (winner_team, winner) = survivors.into_iter().next().map(|(team, actor)| (Some(team), Some(actor))).unwrap_or((None, None));
            self.ended = Some(winner);
            self.ended_at = Some(now);
            self.log.push(ServerMessage::End { winner, winner_team });
            let winners: Vec<_> = self.players.iter().filter(|(_, player)| player.alive && Some(player.team) == winner_team).map(|(&id, _)| id).collect();
            for winner in winners { self.daily_finish(winner, 0, true); }
        }
    }

    /// A shot by player `id` from hotbar `slot`. Refused (no ammo spent) unless the player is alive on the ground, the
    /// weapon is ready, and the shot starts near their eye; then the nearest pawn on the line, if the land does not
    /// block it, takes the weapon's damage at that distance.
    pub fn fire(&mut self, id: u32, slot: u32, origin: [f32; 3], dir: [f32; 3]) -> Result<Option<Hit>, String> {
        if !origin.iter().chain(dir.iter()).all(|v| v.is_finite()) {
            return Err("not a shot".into());
        }
        let len = (dir[0] * dir[0] + dir[1] * dir[1] + dir[2] * dir[2]).sqrt();
        if len < 1e-3 {
            return Err("not a shot".into());
        }
        let dir = [dir[0] / len, dir[1] / len, dir[2] / len];
        let feet = self.players.get(&id).filter(|p| p.alive).map(|p| p.feet()).ok_or("not playing")?;
        if !self.landed(feet) {
            return Err("not on the ground".into());
        }
        let p = self.players.get_mut(&id).ok_or("not playing")?;
        let eye = p.eye();
        if distance(origin, eye) > ORIGIN_SLACK {
            let now = self.now;
            let found = if crate::moderation::enabled() && !p.admin { p.aim.spoofed_shot(now) } else { Vec::new() };
            self.report_aim(id, found);
            return Err("the shot does not start at you".into());
        }
        p.inventory.select((slot as usize).min(SLOTS));
        if p.inventory.current().healing().is_some() {
            if p.phase != WebPhase::Free || !p.inventory.start_use(p.health, p.shield) { return Err("cannot use this item now".into()) }
            p.emote_started_at = None;
            p.emote_blocked = true;
            return Ok(None);
        }
        let stats = p.inventory.try_fire().ok_or("not ready")?;
        p.emote_started_at = None;
        p.emote_blocked = true;
        if emote_seconds(p.pose).is_some() { p.pose = 0; }
        if stats.ammo.is_some() { self.audit_shot(id, origin, dir, stats.range); }
        let reach = stats.range + distance(origin, eye);
        let mut best: Option<(u32, bool, f32)> = None;
        let mut consider = |target: u32, is_bot: bool, foot: [f32; 3]| {
            if let Some(t) = ray_capsule(origin, dir, reach, foot, PAWN_HEIGHT, PAWN_RADIUS) {
                if best.is_none_or(|(_, _, bt)| t < bt) {
                    best = Some((target, is_bot, t));
                }
            }
        };
        for b in self.bots.bots.iter().filter(|b| b.alive() && b.state != State::OnBus) {
            consider(b.id, true, array(b.pos));
        }
        let shooter_team = self.players.get(&id).map(|p| p.team);
        for (&other, q) in self.players.iter().filter(|(o, q)| **o != id && q.alive && Some(q.team) != shooter_team) {
            consider(other, false, q.feet());
        }
        let building_hit = self.first_build_hit(origin, dir, reach);
        let original_hit = self.props.as_ref().and_then(|world| world.segment_hit(origin, along(origin, dir, reach)));
        if let Some(hit) = original_hit.filter(|hit| building_hit.is_none_or(|(_, t)| hit.t * reach <= t) && best.is_none_or(|(_, _, t)| hit.t * reach <= t)) {
            let point = along(origin, dir, hit.t * reach);
            let range = distance(eye, point);
            if range <= stats.range && self.terrain_clear(tuple(origin), tuple(point)) {
                let damage = if stats.ammo.is_none() { 50.0 } else { stats.damage_at(range) };
                self.damage_original_prop(id, hit, damage, stats.ammo.is_none());
            }
            return Ok(None);
        }
        if let Some((piece, t)) = building_hit {
            if best.is_none_or(|(_, _, pawn_t)| t <= pawn_t) {
                let point = along(origin, dir, t);
                let range = distance(eye, point);
                if range <= stats.range && self.terrain_clear(tuple(origin), tuple(point)) {
                    let damage = if stats.ammo.is_none() { 50.0 } else { stats.damage_at(range) };
                    self.apply_build_damage(id, piece, damage);
                }
                return Ok(None);
            }
        }
        let Some((target, is_bot, t)) = best else { return Ok(None) };
        let point = along(origin, dir, t);
        let range = distance(eye, point);
        if range > stats.range || !self.terrain_clear(tuple(origin), tuple(point)) {
            return Ok(None);
        }
        let damage = stats.damage_at(range);
        let eliminated = if is_bot {
            let gone = self.bots.damage(target, damage, Killer::Player(id)).is_some();
            if gone {
                self.log.push(ServerMessage::Eliminated { victim: target, by: Some(id), cause: Cause::Player });
                if let Some(p) = self.players.get_mut(&id) {
                    p.kills += 1;
                }
                self.drop_bot_loot(target);
                self.daily_elimination(target, Some(id));
            }
            if !gone && !self.zero_build {
                self.queue_bot_cover(target, id);
            }
            gone
        } else {
            let god = self.players.get(&target).map(|q| q.cheats.god).unwrap_or(true);
            if god {
                return Ok(Some(Hit { target, damage: 0.0, eliminated: false }));
            }
            if let (Some(shooter), Some(victim)) = (self.players.get(&id), self.players.get(&target)) {
                if !shooter.admin && !victim.admin && damage > 0.0 {
                    self.integrity.damage(self.now, id, target, victim.team);
                }
            }
            let zero_build = self.zero_build;
            let dead = self.players.get_mut(&target).map(|q| q.hurt_by_weapon(damage, zero_build)).unwrap_or(false);
            if dead {
                self.eliminate_player(target, Some(id), Cause::Player);
            }
            dead
        };
        if eliminated {
            if let Some(stat) = crate::mcp::athena_daily_weapon_stat(stats.asset) {
                self.queue_daily(id, &format!("weapon:{target}"), vec![(stat, 1)]);
            }
        }
        if damage > 0.0 {
            if let Some(p) = self.players.get_mut(&id) { p.aim.landed(); }
        }
        self.check_end(self.now);
        Ok(Some(Hit { target, damage, eliminated }))
    }

    pub fn reload(&mut self, id: u32, slot: u32) {
        if let Some(p) = self.players.get_mut(&id).filter(|p| p.alive) {
            p.inventory.select((slot as usize).min(SLOTS));
            p.inventory.reload();
        }
    }

    pub fn select(&mut self, id: u32, slot: u32) -> Result<(), String> {
        if slot as usize > SLOTS {
            return Err("invalid inventory slot".into());
        }
        let player = self.players.get_mut(&id).filter(|p| p.alive).ok_or("not playing")?;
        if slot > 0 && player.inventory.slots[slot as usize - 1].is_none() {
            return Err("that inventory slot is empty".into());
        }
        player.inventory.select(slot as usize);
        Ok(())
    }

    pub fn build_place(&mut self, id: u32, cell: [i32; 3], piece: u8, edge: u8, material: u8, turn: u8) -> Result<(), String> {
        if self.zero_build {
            return Err("Building is disabled in Zero Build.".into());
        }
        if piece > 3 || material > 2 || turn > 3 || edge > 1 || (piece != 0 && edge != 0) {
            return Err("invalid building piece".into());
        }
        if cell.iter().any(|v| !(-MAX_BUILD_CELL..=MAX_BUILD_CELL).contains(v)) {
            return Err("building cell is outside the island".into());
        }
        let player = self.players.get(&id).filter(|p| p.alive).ok_or("not playing")?;
        if self.now < self.bus.started_at || !self.landed(player.feet()) {
            return Err("you must be on the ground to build".into());
        }
        let slot = (cell[0], cell[1], cell[2], piece, edge);
        if self.builds.contains_key(&slot) {
            return Err("that building slot is occupied".into());
        }
        if self.builds.len() >= MAX_BUILD_PIECES {
            return Err("the match has reached its building limit".into());
        }
        let ground = BuiltGround { ground: self.ground.as_ref(), pieces: &self.builds, world: self.props.as_ref() }.walkable_z(player.pos[0], player.pos[1], player.feet()[2]).unwrap_or(player.feet()[2]);
        let elevation = build_geometry::foundation(player.feet(), ground, self.builds.values().map(|built| (built.cell, built.elevation, built.id)));
        let center = [
            cell[0] as f32 * BUILD_CELL + BUILD_CELL * 0.5,
            cell[1] as f32 * BUILD_CELL + BUILD_CELL * 0.5,
            cell[2] as f32 * BUILD_STOREY + elevation + BUILD_STOREY * 0.5,
        ];
        if distance(player.feet(), center) > BUILD_REACH {
            return Err("building piece is too far away".into());
        }
        let free_building = player.admin && player.cheats.ammo;
        if !free_building && player.materials[material as usize] < BUILD_COST {
            return Err("not enough building material".into());
        }
        let health = [150.0, 300.0, 400.0][material as usize];
        let view = BuildView { id: self.next_build, owner: id, cell, piece, edge, material, turn, edit_mask: 0, health, elevation };
        self.next_build += 1;
        if !free_building {
            self.players.get_mut(&id).expect("validated player").materials[material as usize] -= BUILD_COST;
        }
        self.builds.insert(slot, view);
        self.players.get_mut(&id).expect("validated player").inventory.using = None;
        self.log.push(self.builds_message(id));
        Ok(())
    }

    pub fn build_edit(&mut self, id: u32, build_id: u32, edit_mask: u16) -> Result<(), String> {
        if self.zero_build {
            return Err("Building is disabled in Zero Build.".into());
        }
        let player = self.players.get(&id).filter(|p| p.alive).ok_or("not playing")?;
        if self.now < self.bus.started_at || !self.landed(player.feet()) {
            return Err("you must be on the ground to edit a building".into());
        }
        let piece = self.builds.values().find(|b| b.id == build_id).ok_or("building piece no longer exists")?;
        if piece.owner != id {
            return Err("you can only edit your own building pieces".into());
        }
        if !build_geometry::valid_edit_mask(piece.piece, edit_mask) {
            return Err("invalid building edit mask".into());
        }
        let center = [
            piece.cell[0] as f32 * BUILD_CELL + BUILD_CELL * 0.5,
            piece.cell[1] as f32 * BUILD_CELL + BUILD_CELL * 0.5,
            piece.cell[2] as f32 * BUILD_STOREY + piece.elevation + BUILD_STOREY * 0.5,
        ];
        if distance(player.feet(), center) > BUILD_EDIT_REACH {
            return Err("building piece is too far away".into());
        }
        let slot = (piece.cell[0], piece.cell[1], piece.cell[2], piece.piece, piece.edge);
        let piece = self.builds.get_mut(&slot).ok_or("building piece no longer exists")?;
        self.players.get_mut(&id).expect("validated player").inventory.using = None;
        if piece.edit_mask == edit_mask {
            return Ok(());
        }
        piece.edit_mask = edit_mask;
        self.log.push(self.builds_message(id));
        Ok(())
    }

    pub fn build_damage(&mut self, id: u32, build_id: u32, amount: f32) -> Result<(), String> {
        let max_hint = WeaponKind::GUNS.iter().map(|weapon| weapon.stats_for(5).damage).fold(50.0, f32::max);
        if !amount.is_finite() || amount <= 0.0 || amount > max_hint {
            return Err("invalid building damage".into());
        }
        let player = self.players.get(&id).filter(|p| p.alive).ok_or("not playing")?;
        if self.now < self.bus.started_at || !self.landed(player.feet()) {
            return Err("you must be on the ground to damage a building".into());
        }
        let piece = self.builds.values().find(|b| b.id == build_id).ok_or("building piece no longer exists")?;
        let target = nearest_build_point(piece, player.eye());
        let range = distance(player.eye(), target);
        let weapon = player.inventory.current();
        if range > player.inventory.stats().range {
            return Err("building piece is too far away".into());
        }
        if !self.ground.line_of_sight(tuple(player.eye()), tuple(target)) {
            return Err("the building piece is blocked by terrain".into());
        }
        if range > 0.001 {
            let eye = player.eye();
            let direction = std::array::from_fn(|axis| (target[axis] - eye[axis]) / range);
            if self.first_build_hit(eye, direction, range + 0.01).is_some_and(|(first, _)| first != build_id) {
                return Err("the building piece is behind another building".into());
            }
        }
        let player = self.players.get_mut(&id).ok_or("not playing")?;
        let stats = player.inventory.try_fire().ok_or("not ready")?;
        let damage = if weapon == WeaponKind::Pickaxe { 50.0 } else { stats.damage_at(range) };
        self.apply_build_damage(id, build_id, damage);
        Ok(())
    }

    fn queue_bot_cover(&mut self, bot: u32, attacker: u32) {
        let reaction = bots::reaction(self.bots.difficulty_for(bot));
        let builder = self.bot_builders.entry(bot).or_insert(BotBuilder { next_build: 0.0, threat: None, pending_edit: None });
        if let Some(threat) = &mut builder.threat {
            threat.0 = attacker;
            threat.2 = self.now + 3.0;
        } else {
            builder.threat = Some((attacker, (self.now + reaction).max(builder.next_build), self.now + 3.0));
        }
    }

    fn tick_bot_cover(&mut self) {
        let threats: Vec<_> = self.bots.bots.iter_mut().filter_map(|bot| bot.cover_attacker.take().map(|attacker| (bot.id, attacker))).collect();
        for (bot, attacker) in threats { self.queue_bot_cover(bot, attacker); }
        let mut ready: Vec<_> = self.bot_builders.iter().filter_map(|(&bot, builder)| {
            builder.threat.filter(|(_, at, expires)| self.now >= *at || self.now > *expires).map(|threat| (bot, threat))
        }).collect();
        ready.sort_by_key(|(bot, _)| *bot);
        for (bot, (attacker, _, expires)) in ready {
            self.bot_builders.get_mut(&bot).expect("known builder").threat = None;
            if self.now <= expires && self.place_bot_cover(bot, attacker) {
                let delay = match self.bots.difficulty_for(bot) {
                    crate::gameplay::Difficulty::Easy => 1.8,
                    crate::gameplay::Difficulty::Normal | crate::gameplay::Difficulty::Mixed | crate::gameplay::Difficulty::Phantom => 0.9,
                    crate::gameplay::Difficulty::NormalPro => 0.65,
                    crate::gameplay::Difficulty::Hard => 0.4,
                    crate::gameplay::Difficulty::FncPro => 0.22,
                };
                let builder = self.bot_builders.get_mut(&bot).expect("known builder");
                builder.next_build = self.now + delay;
                let can_continue = self.bots.get(bot).is_some_and(|body| body.materials.iter().sum::<u32>() >= BUILD_COST);
                if can_continue {
                    builder.threat = Some((attacker, self.now + delay, self.now + 2.5));
                }
            }
        }
        self.tick_bot_edits();
    }

    fn tick_bot_edits(&mut self) {
        const PEEK: u16 = (1 << 3) | (1 << 4) | (1 << 5);
        let ready: Vec<(u32, u32)> = self.bot_builders.iter().filter_map(|(&bot, builder)| {
            let (piece, at) = builder.pending_edit?;
            (self.now >= at).then_some((bot, piece))
        }).collect();
        for (bot, piece) in ready {
            if let Some(builder) = self.bot_builders.get_mut(&bot) {
                builder.pending_edit = None;
            }
            let current = self.builds.values().find(|built| built.id == piece).map(|built| built.edit_mask);
            let next = match current {
                Some(0) => PEEK,
                Some(mask) if mask == PEEK => 0,
                _ => continue,
            };
            if !self.apply_bot_edit(bot, piece, next) {
                continue;
            }
            let delay = (bots::reaction(self.bots.difficulty_for(bot)) * 0.4).clamp(0.12, 0.7);
            if let Some(builder) = self.bot_builders.get_mut(&bot) {
                builder.pending_edit = Some((piece, self.now + delay));
            }
        }
    }

    fn apply_bot_edit(&mut self, bot: u32, build_id: u32, edit_mask: u16) -> bool {
        let Some(body) = self.bots.get(bot).filter(|body| body.alive() && !body.state.in_air()) else { return false };
        let Some(piece) = self.builds.values().find(|piece| piece.id == build_id) else { return false };
        if piece.owner != bot || piece.piece != 0 || !build_geometry::valid_edit_mask(piece.piece, edit_mask) {
            return false;
        }
        let center = [
            piece.cell[0] as f32 * BUILD_CELL + BUILD_CELL * 0.5,
            piece.cell[1] as f32 * BUILD_CELL + BUILD_CELL * 0.5,
            piece.cell[2] as f32 * BUILD_STOREY + piece.elevation + BUILD_STOREY * 0.5,
        ];
        let feet = array(body.pos);
        if distance(feet, center) > BUILD_EDIT_REACH {
            return false;
        }
        let slot = (piece.cell[0], piece.cell[1], piece.cell[2], piece.piece, piece.edge);
        let Some(piece) = self.builds.get_mut(&slot) else { return false };
        if piece.edit_mask == edit_mask {
            return true;
        }
        piece.edit_mask = edit_mask;
        self.log.push(self.builds_message(bot));
        true
    }

    fn place_bot_cover(&mut self, bot: u32, attacker: u32) -> bool {
        if self.builds.len() >= MAX_BUILD_PIECES {
            return false;
        }
        let Some(body) = self.bots.get(bot).filter(|body| matches!(body.state, State::Roaming | State::Fighting { .. })) else { return false };
        let Some(material) = body.materials.iter().position(|amount| *amount >= BUILD_COST) else { return false };
        let feet = array(body.pos);
        let target = self.players.get(&attacker).filter(|player| player.alive).map(|player| player.feet())
            .or_else(|| self.bots.get(attacker).filter(|bot| bot.alive() && !bot.state.in_air() && bot.state != State::OnBus).map(|bot| array(bot.pos)));
        let Some(target) = target else { return false };
        let apart = distance(feet, target);
        if apart < PAWN_RADIUS * 2.0 || apart > 6000.0 {
            return false;
        }
        if self.now >= self.storm.start_at && !self.storm.at(self.now).zone.contains(feet[0], feet[1]) {
            return false;
        }
        let ground = BuiltGround { ground: self.ground.as_ref(), pieces: &self.builds, world: self.props.as_ref() };
        let Some(land) = ground.walkable_z(feet[0], feet[1], feet[2]) else { return false };
        if (feet[2] - land).abs() > 10.0 {
            return false;
        }
        let elevation = build_geometry::foundation(feet, land, self.builds.values().map(|piece| (piece.cell, piece.elevation, piece.id)));
        let level = ((feet[2] - elevation + 10.0) / BUILD_STOREY).floor() as i32;
        let home = [(feet[0] / BUILD_CELL).floor() as i32, (feet[1] / BUILD_CELL).floor() as i32, level];
        let delta = [target[0] - feet[0], target[1] - feet[1]];
        let turn = if delta[0].abs() >= delta[1].abs() {
            if delta[0] >= 0.0 { 0u8 } else { 2 }
        } else if delta[1] >= 0.0 { 1 } else { 3 };
        let dir = [[1, 0], [0, 1], [-1, 0], [0, -1]][turn as usize];
        let into = [home[0] + dir[0], home[1] + dir[1], level];
        let mats = body.materials.iter().sum::<u32>();
        let origin = [feet[0], feet[1], feet[2] + 150.0 - elevation];
        let direction = [(target[0] - feet[0]) / apart, (target[1] - feet[1]) / apart, (target[2] - feet[2]) / apart];
        let candidates: [(u8, [i32; 3], u8, u8); 3] = [
            {
                let wall_edge = if delta[0].abs() >= delta[1].abs() { 0u8 } else { 1 };
                let mut cell = home;
                if delta[wall_edge as usize] < 0.0 {
                    cell[wall_edge as usize] -= 1;
                }
                (0, cell, wall_edge, 0)
            },
            (2, into, 0, turn),
            (1, [into[0], into[1], level + 1], 0, turn),
        ];
        for &(piece_kind, cell, edge, piece_turn) in &candidates {
            if piece_kind == 1 && mats < BUILD_COST * 2 { continue }
            let slot = (cell[0], cell[1], cell[2], piece_kind, edge);
            if let Some(existing) = self.builds.get(&slot) {
                if piece_kind == 0 && existing.owner != bot {
                    let ray_origin = [origin[0], origin[1], origin[2] + elevation - existing.elevation];
                    if build_geometry::ray_hit(cell, 0, edge, existing.turn, existing.edit_mask, ray_origin, direction, apart).is_some() {
                        return false;
                    }
                }
                continue;
            }
            if cell.iter().any(|value| !(-MAX_BUILD_CELL..=MAX_BUILD_CELL).contains(value)) {
                continue;
            }
            if piece_kind == 0 && build_geometry::ray_hit(cell, 0, edge, 0, 0, origin, direction, apart).is_none() {
                continue;
            }
            let piece = BuildView { id: self.next_build, owner: bot, cell, piece: piece_kind, edge, material: material as u8, turn: piece_turn % 4, health: [150.0, 300.0, 400.0][material], elevation, edit_mask: 0 };
            let bot_center = [feet[0], feet[1], feet[2] + PAWN_HALF_HEIGHT];
            if piece_kind == 0 && distance(bot_center, nearest_build_point(&piece, bot_center)) < PAWN_RADIUS + 8.0 {
                return false;
            }
            let occupied = self.players.values().filter(|player| player.alive).map(|player| player.pos)
                .chain(self.bots.bots.iter().filter(|body| body.alive()).map(|body| [body.pos.0, body.pos.1, body.pos.2 + PAWN_HALF_HEIGHT]))
                .any(|center| distance(center, nearest_build_point(&piece, center)) < PAWN_RADIUS + 8.0);
            if occupied { continue }
            let piece_id = piece.id;
            self.next_build += 1;
            self.builds.insert(slot, piece);
            self.bots.bots.iter_mut().find(|body| body.id == bot).expect("known builder").materials[material] -= BUILD_COST;
            self.log.push(self.builds_message(bot));
            if piece_kind == 0 {
                let delay = (bots::reaction(self.bots.difficulty_for(bot)) * 0.4).clamp(0.12, 0.7);
                let builder = self.bot_builders.entry(bot).or_insert(BotBuilder { next_build: 0.0, threat: None, pending_edit: None });
                builder.pending_edit = Some((piece_id, self.now + delay));
            }
            return true;
        }
        false
    }

    fn bot_shot_player(&mut self, bot: u32, player: u32, damage: f32) {
        if !damage.is_finite() || damage <= 0.0 {
            return;
        }
        let Some(shooter) = self.bots.get(bot).filter(|bot| bot.alive()) else { return };
        let origin = [shooter.pos.0, shooter.pos.1, shooter.pos.2 + PAWN_HALF_HEIGHT + EYE_ABOVE_CENTRE];
        let Some(target) = self.players.get(&player).filter(|player| player.alive) else { return };
        let eye = target.eye();
        let reach = distance(origin, eye);
        if reach > 0.001 {
            let direction = std::array::from_fn(|axis| (eye[axis] - origin[axis]) / reach);
            if let Some((piece, _)) = self.first_build_hit(origin, direction, reach) {
                self.apply_build_damage(bot, piece, damage);
                return;
            }
        }
        let zero_build = self.zero_build;
        let dead = self.players.get_mut(&player).map(|player| player.hurt_by_weapon(damage, zero_build)).unwrap_or(false);
        if dead {
            if let Some(b) = self.bots.bots.iter_mut().find(|b| b.id == bot) {
                b.celebrate(self.now);
            }
            self.eliminate_player(player, Some(bot), Cause::Bot);
        }
    }

    fn first_build_hit(&self, origin: [f32; 3], direction: [f32; 3], reach: f32) -> Option<(u32, f32)> {
        self.builds.values()
            .filter_map(|piece| build_geometry::ray_hit(piece.cell, piece.piece, piece.edge, piece.turn, piece.edit_mask, [origin[0], origin[1], origin[2] - piece.elevation], direction, reach).map(|distance| (piece.id, distance)))
            .min_by(|a, b| a.1.total_cmp(&b.1).then(a.0.cmp(&b.0)))
    }

    fn apply_build_damage(&mut self, player: u32, build_id: u32, damage: f32) {
        let Some(slot) = self.builds.iter().find(|(_, piece)| piece.id == build_id).map(|(slot, _)| *slot) else { return };
        if let Some(piece) = self.builds.get_mut(&slot) {
            piece.health -= damage;
            if piece.health <= 0.0 {
                self.builds.remove(&slot);
            }
        }
        self.log.push(self.builds_message(player));
    }

    fn builds_message(&self, materials_for: u32) -> ServerMessage {
        let mut pieces: Vec<BuildView> = self.builds.values().cloned().collect();
        pieces.sort_by_key(|piece| piece.id);
        let materials = self.players.get(&materials_for).map(|p| p.materials).unwrap_or([0; 3]);
        ServerMessage::Builds { pieces, materials_for, materials }
    }

    fn place_pickup(&mut self, kind: WeaponKind, count: u32, at: [f32; 3]) {
        self.drop_item(crate::weapons::Slot { kind, loaded: count, rarity: crate::weapons::rarity_from_asset(kind.stats().asset) }, at);
    }

    fn seed_medallions(&mut self) {
        const SOCIETY_BOSSES: [(&str, (f32, f32), WeaponKind); 5] = [
            ("Oscar", (66_000.0, 10_000.0), WeaponKind::TacticalShotgun),
            ("Nisha", (-34_000.0, -12_000.0), WeaponKind::AssaultRifle),
            ("Montague", (5_000.0, 92_000.0), WeaponKind::Revolver),
            ("Valeria", (18_000.0, 34_000.0), WeaponKind::SubmachineGun),
            ("Peter Griffin", (-48_000.0, -76_000.0), WeaponKind::Shotgun),
        ];
        self.medallions_seeded = true;
        for (bot, (boss_name, poi, weapon)) in self.bots.bots.iter_mut().filter(|bot| bot.alive()).take(usize::from(MAX_MEDALLIONS)).zip(SOCIETY_BOSSES) {
            self.medallion_carriers.insert(bot.id);
            bot.name = boss_name.to_string();
            bot.health = 100.0;
            bot.shield = 100.0;
            bot.boss = true;
            if let Some(z) = self.ground.ground_z(poi.0, poi.1) {
                bot.pos = (poi.0, poi.1, z);
                bot.dest = poi;
                bot.poi_home = Some(poi);
                bot.state = State::Roaming;
            }
            let stats = weapon.stats_for(5);
            let inv = bot.inventory.get_or_insert_with(Inventory::default);
            inv.slots = [None; SLOTS];
            inv.add_item(weapon, stats.magazine, 5);
            if let Some(ammo) = stats.ammo {
                inv.add_ammo(ammo, stats.ammo_pack() * 4);
            }
        }
        let remaining = usize::from(MAX_MEDALLIONS) - self.medallion_carriers.len();
        if remaining > 0 {
            let positions: Vec<_> = self.items.iter().filter(|item| item.kind == ItemKind::Pickup && !item.opened).map(|item| item.pos).collect();
            let count = remaining.min(positions.len());
            for index in 0..count {
                self.drop_medallions(positions[index * positions.len() / count], 1);
            }
        }
        let mut benches = Vec::new();
        for (_, poi, _) in SOCIETY_BOSSES {
            let bx = poi.0 + 180.0;
            let by = poi.1;
            if let Some(z) = self.ground.ground_z(bx, by) {
                let item = Item { id: self.next_item, kind: ItemKind::Pickup, pos: [bx, by, z + ITEM_LIFT], asset: MOD_BENCH_ASSET.into(), count: 1, opened: false };
                self.next_item += 1;
                self.items.push(item.clone());
                benches.push(item);
            }
        }
        if !benches.is_empty() {
            self.log.push(ServerMessage::ItemsChanged { items: benches });
        }
    }

    pub fn medallion_zones(&self) -> Vec<[f32; 3]> {
        if self.build != "28.01" || self.now < self.bus.started_at {
            return Vec::new();
        }
        let radius_for = |count: u8| -> f32 { [6_500.0, 6_500.0, 5_200.0, 4_000.0, 3_000.0, 2_000.0][usize::from(count.min(5))] };
        let quantize = |v: f32, step: f32| (v / step).round() * step;
        let mut zones = Vec::new();
        for bot in self.bots.bots.iter().filter(|bot| bot.alive() && bot.state != State::OnBus && self.medallion_carriers.contains(&bot.id)) {
            let r = radius_for(1);
            let q = (r * 0.15).max(300.0);
            zones.push([quantize(bot.pos.0, q), quantize(bot.pos.1, q), r]);
        }
        for p in self.players.values().filter(|p| p.alive && p.phase == WebPhase::Free && p.medallions > 0) {
            let r = radius_for(p.medallions);
            let q = if p.medallions >= 5 { 50.0 } else { (r * 0.15).max(200.0) };
            zones.push([quantize(p.pos[0], q), quantize(p.pos[1], q), r]);
        }
        zones
    }

    fn drop_medallions(&mut self, at: [f32; 3], count: u8) {
        for index in 0..count {
            let x = at[0] - 55.0 - f32::from(index) * 35.0;
            let y = at[1] + 35.0;
            let (x, y, ground) = self.ground.ground_z(x, y).map_or_else(
                || (at[0], at[1], self.ground.ground_z(at[0], at[1]).unwrap_or(at[2])),
                |z| (x, y, z),
            );
            let item = Item { id: self.next_item, kind: ItemKind::Pickup, pos: [x, y, ground + ITEM_LIFT], asset: MEDALLION_ASSET.into(), count: 1, opened: false };
            self.next_item += 1;
            self.items.push(item.clone());
            self.log.push(ServerMessage::ItemsChanged { items: vec![item] });
        }
    }

    fn drop_item(&mut self, slot: crate::weapons::Slot, at: [f32; 3]) {
        let item = Item { id: self.next_item, kind: ItemKind::Pickup, pos: [at[0], at[1], at[2] + ITEM_LIFT], asset: slot.stats().asset.to_string(), count: slot.loaded, opened: false };
        self.dropped_magazines.insert(item.id, slot.loaded.min(slot.stats().magazine));
        self.next_item += 1;
        self.items.push(item.clone());
        self.log.push(ServerMessage::ItemsChanged { items: vec![item] });
    }

    pub fn inventory_action(&mut self, id: u32, from: u32, to: Option<u32>) -> bool {
        let Some(player) = self.players.get_mut(&id).filter(|player| player.alive && player.phase == WebPhase::Free) else { return false };
        if !(1..=SLOTS as u32).contains(&from) { return false }
        if let Some(to) = to { return player.inventory.swap(from as usize, to as usize) }
        let Some(slot) = player.inventory.slots[from as usize - 1].take() else { return false };
        player.inventory.using = None;
        player.inventory.reloading = 0.0;
        if player.inventory.selected == from as usize { player.inventory.select(0); }
        let at = player.feet();
        self.drop_item(slot, [at[0] + 60.0, at[1], at[2]]);
        true
    }

    fn give_weapon(&mut self, id: u32, kind: WeaponKind, packs: u32) -> String {
        self.give_loaded_weapon(id, kind, packs, kind.stats().magazine)
    }

    fn give_loaded_weapon(&mut self, id: u32, kind: WeaponKind, packs: u32, loaded: u32) -> String {
        self.give_item(id, kind, packs, loaded, crate::weapons::rarity_from_asset(kind.stats().asset))
    }

    fn give_item(&mut self, id: u32, kind: WeaponKind, packs: u32, loaded: u32, rarity: u8) -> String {
        let stats = kind.stats_for(rarity);
        let ch5 = self.build == "28.01";
        let Some(p) = self.players.get_mut(&id) else { return String::new() };
        let dropped = p.inventory.add_item(kind, loaded, rarity);
        if let Some(ammo) = stats.ammo {
            p.inventory.add_ammo(ammo, stats.ammo_pack() * packs);
        }
        let at = p.feet();
        if let Some(old) = dropped {
            self.drop_item(old, [at[0] + 60.0, at[1], at[2]]);
        }
        kind.display_name(ch5).to_string()
    }

    /// Opens chest or ammo box `item`, or picks up the weapon `item`, for player `id` standing by it. What they got.
    pub fn interact(&mut self, id: u32, item: u32) -> Result<Vec<String>, String> {
        let feet = self.players.get(&id).filter(|p| p.alive).map(|p| p.feet()).ok_or("not playing")?;
        let k = self.items.iter().position(|i| i.id == item && !i.opened).ok_or("nothing there")?;
        let it = self.items[k].clone();
        let flat = ((it.pos[0] - feet[0]).powi(2) + (it.pos[1] - feet[1]).powi(2)).sqrt();
        if flat > REACH || (it.pos[2] - feet[2]).abs() > REACH_UP {
            return Err("too far away".into());
        }
        if !self.can_reach_item(feet, &it) { return Err("the item is behind an obstacle".into()) }
        let mut got = Vec::new();
        match it.kind {
            ItemKind::Chest => {
                self.items[k].opened = true;
                self.queue_daily(id, &format!("chest:{}", it.id), vec![("interact_athena_treasurechest", 1)]);
                let gun = WeaponKind::GUNS[self.rng.below(WeaponKind::GUNS.len())];
                let variants = gun.variants();
                let (_, stats) = variants[self.rng.below(variants.len())];
                let pickup = Item { id: self.next_item, kind: ItemKind::Pickup, pos: [it.pos[0] - 80.0, it.pos[1], it.pos[2] + ITEM_LIFT], asset: stats.asset.into(), count: stats.ammo_pack() * 2, opened: false };
                self.next_item += 1;
                self.items.push(pickup.clone());
                self.log.push(ServerMessage::ItemsChanged { items: vec![pickup] });
                got.push("Chest opened".to_string());
                let heal = [WeaponKind::Bandage, WeaponKind::Medkit, WeaponKind::ShieldPotion][self.rng.below(3)];
                self.drop_item(crate::weapons::Slot { kind: heal, loaded: if heal == WeaponKind::Bandage { 5 } else { 1 }, rarity: crate::weapons::rarity_from_asset(heal.stats().asset) }, [it.pos[0] + 80.0, it.pos[1], it.pos[2]]);
                if !self.zero_build {
                    let material = self.rng.below(3);
                    let player = self.players.get_mut(&id).ok_or("not playing")?;
                    let added = CHEST_MATERIAL_REWARD.min(MAX_MATERIALS.saturating_sub(player.materials[material]));
                    player.materials[material] += added;
                    if added > 0 {
                        got.push(format!("{} +{added}", ["Wood", "Stone", "Metal"][material]));
                        self.log.push(self.builds_message(id));
                    }
                }
            }
            ItemKind::AmmoBox => {
                self.items[k].opened = true;
                self.queue_daily(id, &format!("ammo:{}", it.id), vec![("interact_athena_ammobox", 1)]);
                for _ in 0..2 {
                    let ammo = Ammo::ALL[self.rng.below(Ammo::ALL.len())];
                    let n = if ammo == Ammo::Shells { 8 } else { 30 };
                    if let Some(p) = self.players.get_mut(&id) {
                        p.inventory.add_ammo(ammo, n);
                    }
                    got.push(format!("{} +{n}", ammo.name()));
                }
            }
            ItemKind::Pickup if it.asset == MEDALLION_ASSET => {
                let player = self.players.get_mut(&id).ok_or("not playing")?;
                if self.build != "28.01" || player.phase != WebPhase::Free { return Err("Medallions can only be collected after landing in Chapter 5.".into()) }
                if player.medallions >= MAX_MEDALLIONS { return Err("You are already carrying the maximum number of medallions.".into()) }
                player.medallions += 1;
                self.items.remove(k);
                got.push(format!("Society Medallion ({}/{MAX_MEDALLIONS})", player.medallions));
            }
            ItemKind::Pickup if it.asset == MOD_BENCH_ASSET => {
                let player = self.players.get_mut(&id).ok_or("not playing")?;
                if self.build != "28.01" || player.phase != WebPhase::Free {
                    return Err("Weapon Mod Benches are only available after landing in Chapter 5.".into());
                }
                let selected = player.inventory.selected;
                let Some(slot) = selected.checked_sub(1).and_then(|idx| player.inventory.slots.get_mut(idx)).and_then(Option::as_mut).filter(|slot| slot.stats().ammo.is_some()) else {
                    return Err("Equip a weapon to modify at the Mod Bench.".into());
                };
                if slot.rarity >= 5 || (slot.rarity == 4 && slot.loaded >= slot.stats().magazine) {
                    return Err("This weapon is already fully modified.".into());
                }
                slot.rarity = slot.rarity.max(4);
                slot.loaded = slot.kind.stats_for(slot.rarity).magazine;
                return Ok(vec![format!("Modded {} (Legendary)", slot.kind.display_name(true))]);
            }
            ItemKind::Pickup => {
                if WeaponKind::from_asset(&it.asset).is_none() { return Err("This item is not supported in this build yet.".into()) }
                self.items.remove(k);
                if let Some(kind) = WeaponKind::from_asset(&it.asset) {
                    let rarity = crate::weapons::rarity_from_asset(&it.asset);
                    if let Some(loaded) = self.dropped_magazines.remove(&it.id) {
                        got.push(self.give_item(id, kind, 0, loaded, rarity));
                    } else {
                        got.push(self.give_item(id, kind, 0, if kind.healing().is_some() { it.count } else { kind.stats_for(rarity).magazine }, rarity));
                        if let (Some(ammo), Some(p)) = (kind.stats().ammo, self.players.get_mut(&id)) {
                            p.inventory.add_ammo(ammo, it.count);
                        }
                    }
                }
            }
        }
        let changed = Item { opened: true, ..it };
        self.log.push(ServerMessage::ItemsChanged { items: vec![changed] });
        Ok(got)
    }

    /// An admin panel command from player `id`, who must be an admin account. What it did, and where to move the player
    /// to (a teleport).
    pub fn admin(&mut self, id: u32, command: &str) -> Result<(String, Option<[f32; 3]>), String> {
        let ground_at = |x: f32, y: f32| self.ground.ground_z(x, y);
        let p = self.players.get(&id).ok_or("not playing")?;
        if !p.admin {
            return Err("not an admin account".into());
        }
        if !p.alive {
            return Err("you are out of the match".into());
        }
        let (verb, arg) = command.split_once(':').unwrap_or((command, ""));
        let on = |v: bool| if v { "on" } else { "off" };
        let mut moved = None;
        if verb == "tp" {
            let mut xy = arg.split(',').map(|v| v.trim().parse::<f32>());
            let (Some(Ok(x)), Some(Ok(y))) = (xy.next(), xy.next()) else { return Err("tp needs x,y".into()) };
            let z = ground_at(x, y).ok_or("that is not on the island")?;
            moved = Some([x, y, z + PAWN_HALF_HEIGHT]);
        }
        if matches!(verb, "undermap" | "surface") {
            let z = ground_at(p.pos[0], p.pos[1]).ok_or("that is not on the island")?;
            moved = Some([p.pos[0], p.pos[1], z + PAWN_HALF_HEIGHT + if verb == "undermap" { -1000.0 } else { 0.0 }]);
        }
        let mut gift = None;
        let said = match verb {
            "players" => {
                let mut roster: Vec<_> = self.players.iter().map(|(id, player)| format!("{}: {} (team {}, {})", id, player.name, player.team, if player.alive { "alive" } else { "eliminated" })).collect();
                roster.sort();
                roster.join("; ")
            }
            "integrity" => format!(
                "{} pairs warned for teaming with an enemy this match, {} players removed. A warned pair still teaming {}s later is removed; {} removals in a week ban for {} days. Server validates damage, ammunition, fire rate, placement and materials.",
                self.integrity.reports.len(), self.removed.len(), TEAMING_GRACE as u32, crate::moderation::CROSS_TEAMING_BAN_AFTER, crate::moderation::CROSS_TEAMING_BAN_DAYS
            ),
            "give" => {
                let kind = WeaponKind::from_admin_name(arg).ok_or_else(|| format!("no item called {arg:?}"))?;
                gift = Some(kind);
                format!("Gave {}", kind.stats().name)
            }
            "win" => {
                let alive: Vec<u32> = self.bots.bots.iter().filter(|b| b.alive()).map(|b| b.id).collect();
                for bot in &alive {
                    if self.bots.damage(*bot, f32::MAX, Killer::Player(id)).is_some() {
                        self.log.push(ServerMessage::Eliminated { victim: *bot, by: Some(id), cause: Cause::Player });
                    }
                }
                if let Some(p) = self.players.get_mut(&id) {
                    p.kills += alive.len() as u32;
                }
                self.check_end(self.now);
                format!("Eliminated {} bots", alive.len())
            }
            _ => {
                let now = self.now;
                let p = self.players.get_mut(&id).ok_or("not playing")?;
                match verb {
                    "fly" => {
                        p.cheats.fly = !p.cheats.fly;
                        if !p.cheats.fly { p.cheats.noclip = false; }
                        format!("Fly {}", on(p.cheats.fly))
                    }
                    "noclip" => {
                        p.cheats.noclip = !p.cheats.noclip;
                        if p.cheats.noclip { p.cheats.fly = true; }
                        format!("Noclip {}", on(p.cheats.noclip))
                    }
                    "undermap" | "surface" => {
                        p.pos = moved.ok_or("no teleport position")?;
                        p.fall.reset();
                        p.initial_descent = false;
                        p.phase = WebPhase::Free;
                        p.last_move = now;
                        p.emote_started_at = None;
                        p.pose = 0;
                        p.cheats.noclip = verb == "undermap";
                        if p.cheats.noclip { p.cheats.fly = true; }
                        if p.cheats.noclip { "Moved under the map; noclip enabled" } else { "Returned to the surface" }.to_string()
                    }
                    "god" => {
                        p.cheats.god = !p.cheats.god;
                        format!("God mode {}", on(p.cheats.god))
                    }
                    "ammo" => {
                        p.cheats.ammo = !p.cheats.ammo;
                        p.inventory.infinite = p.cheats.ammo;
                        format!("Infinite ammo {}", on(p.cheats.ammo))
                    }
                    "aimbot" => {
                        p.cheats.aimbot = !p.cheats.aimbot;
                        format!("Admin aim assist {}", on(p.cheats.aimbot))
                    }
                    "esp" => {
                        p.cheats.esp = !p.cheats.esp;
                        format!("Anticheat QA ESP {}", on(p.cheats.esp))
                    }
                    "mats" => { p.materials = [MAX_MATERIALS; 3]; "Materials replenished".to_string() }
                    "heal" => {
                        p.health = MAX_HEALTH;
                        p.shield = MAX_SHIELD;
                        "Full health and shield".to_string()
                    }
                    "tp" => {
                        let to = moved.ok_or("tp needs x,y")?;
                        p.pos = to;
                        p.fall.reset();
                        p.initial_descent = false;
                        p.last_move = now;
                        format!("Teleported to {:.0}, {:.0}", to[0], to[1])
                    }
                    other => return Err(format!("unknown command {other:?}")),
                }
            }
        };
        if let Some(kind) = gift {
            let stats = kind.stats();
            self.give_weapon(id, kind, 0);
            if let (Some(ammo), Some(p)) = (stats.ammo, self.players.get_mut(&id)) {
                p.inventory.add_ammo(ammo, stats.ammo_pack() * 3);
            }
        }
        if verb == "mats" { self.log.push(self.builds_message(id)); }
        Ok((said, moved))
    }

    pub fn snapshot(&self) -> ServerMessage {
        let starts = warmup_spawns_for(&self.build);
        let occupied: std::collections::HashSet<usize> = self.players.values().map(|p| p.warmup_slot).collect();
        let mut bot_starts: Vec<_> = starts.iter().enumerate().filter(|(index, _)| !occupied.contains(index)).map(|(_, position)| *position).collect();
        if self.build == "28.01" {
            bot_starts.reverse();
        }
        let mut actors: Vec<Actor> = self
            .bots
            .bots
            .iter()
            .filter(|bot| self.now < self.bus.started_at || bot.state != State::OnBus)
            .map(|b| {
                let warmup_emote = (self.now < self.bus.started_at).then(|| warmup_bot_emote(b, self.now, self.bus.started_at)).flatten();
                Actor {
                    id: b.id,
                    team: b.team.unwrap_or(u32::MAX - b.id),
                    kind: ActorKind::Bot,
                    name: b.name.clone(),
                    pos: if self.now < self.bus.started_at {
                        let index = b.id.saturating_sub(1) as usize % bot_starts.len().max(1);
                        let mut pos = bot_starts.get(index).copied()
                            .unwrap_or([b.pos.0, b.pos.1, b.pos.2 + PAWN_HALF_HEIGHT]);
                        if self.build == "28.01" && b.personality.emote_pose().is_none() {
                            let angle = b.id as f32 * 2.4;
                            let offset = 42.0 * (self.now * 1.8).sin();
                            let x = pos[0] + offset * angle.cos();
                            let y = pos[1] + offset * angle.sin();
                            if let (Some(origin), Some(floor)) = (
                                self.ground.ground_z(pos[0], pos[1]), self.ground.ground_z(x, y)
                            ) {
                                let rise = floor - origin;
                                if rise.abs() <= 20.0 {
                                    pos = [x, y, pos[2] + rise];
                                }
                            }
                        }
                        pos
                    } else {
                        [b.pos.0, b.pos.1, b.pos.2 + PAWN_HALF_HEIGHT]
                    },
                    yaw: b.yaw,
                    pitch: 0.0,
                    health: b.health,
                    shield: b.shield,
                    overshield: b.overshield,
                    alive: b.alive(),
                    pose: if let Some((pose, _)) = warmup_emote {
                        pose
                    } else if self.now < self.bus.started_at {
                        0
                    } else {
                        bot_pose(b, self.now)
                    },
                    emote_started_at: if let Some((_, started_at)) = warmup_emote {
                        Some(started_at)
                    } else {
                        b.emote_started_at.filter(|_| b.emoting(self.now))
                    },
                    outfit: Some(bots::identity::outfit(b.id).into()),
                    pickaxe: None,
                    glider: None,
                    held: (self.now >= self.bus.started_at && !b.emoting(self.now)).then(|| bot_held(b)).flatten(),
                }
            })
            .collect();
        let mut ids: Vec<&u32> = self.players.keys().collect();
        ids.sort();
        for id in ids {
            let p = &self.players[id];
            actors.push(Actor { id: *id, team: p.team, kind: ActorKind::Player, name: p.name.clone(), pos: p.pos, yaw: p.yaw, pitch: 0.0, health: p.health, shield: p.shield, overshield: p.overshield, alive: p.alive, pose: p.pose, emote_started_at: p.emote_started_at, outfit: p.cosmetics.outfit.clone(), pickaxe: p.cosmetics.pickaxe.clone(), glider: p.cosmetics.glider.clone(), held: held_item(p) });
        }
        let storm = (self.now >= self.storm.start_at).then(|| {
            let s = self.storm.at(self.now);
            StormView {
                center: [s.zone.center.0, s.zone.center.1],
                radius: s.zone.radius,
                next_center: [s.next.center.0, s.next.center.1],
                next_radius: s.next.radius,
                phase: s.phase as u32,
                shrinking: s.shrinking,
                ends_in: (s.ends_at - self.now).max(0.0),
                damage: s.damage,
            }
        });
        ServerMessage::State { tick: self.tick, time: self.now as f64, actors, storm, players_left: self.players_left() }
    }

    /// The state as one player may know it. Every player and bot is in [`SharedMatch::snapshot`]; a browser that draws the whole
    /// list would show a modified one where all of them are (a radar), or where they are behind walls (a wallhack). So a living
    /// player in the match is sent only themselves, their team, and enemies that are
    ///
    /// * within [`RELEVANT_ENTER`] units (those already being sent, up to [`RELEVANT_LEAVE`], so one at the edge does not flicker), and
    /// * not hidden: within [`OCCLUSION_BUBBLE`] (close enough to hear) or in line of sight (`sees`) within the last
    ///   [`OCCLUSION_LINGER`] seconds. Sight is looked for a few times a second, at the enemy's middle, head, feet and a body's
    ///   width to each side, so one stepping out from cover is sent a moment before the player could see them, not after.
    ///
    /// Not culled: the warmup island (everyone is together), admins, and players who are out (they are watching someone else), and
    /// nothing is culled with the anti-cheat off (`moderation::enabled`). The browser keeps the names and teams it learned while
    /// everyone was together on the island and the bus, so the kill feed still names distant players.
    pub fn snapshot_for(&mut self, me: u32) -> ServerMessage {
        let mut state = self.snapshot();
        let now = self.now;
        let Some(p) = self.players.get_mut(&me) else { return state };
        if !crate::moderation::enabled() || !p.alive || p.admin || p.phase == WebPhase::Warmup {
            p.relevant.clear();
            p.sight.clear();
            return state;
        }
        let (here, eye, team) = (p.pos, p.eye(), p.team);
        let before = std::mem::take(&mut p.relevant);
        let mut sight = std::mem::take(&mut p.sight);
        let mut relevant = std::collections::HashSet::new();
        if let ServerMessage::State { actors, .. } = &mut state {
            actors.retain(|actor| {
                if actor.id == me || (team != 0 && actor.team == team) { return true }
                let range = distance(here, actor.pos);
                if range > if before.contains(&actor.id) { RELEVANT_LEAVE } else { RELEVANT_ENTER } { return false }
                relevant.insert(actor.id);
                if range <= OCCLUSION_BUBBLE { return true }
                let seen = sight.entry(actor.id).or_insert((f32::NEG_INFINITY, f32::NEG_INFINITY));
                if now - seen.0 >= OCCLUSION_RECHECK {
                    seen.0 = now;
                    if self.sees(eye, actor.pos) { seen.1 = now + OCCLUSION_LINGER; }
                }
                now <= seen.1
            });
        }
        sight.retain(|_, (checked, _)| now - *checked < 5.0);
        if let Some(p) = self.players.get_mut(&me) {
            p.relevant = relevant;
            p.sight = sight;
        }
        state
    }

    /// Whether `from` could see an enemy whose middle is at `centre`, or a body's width either side of it.
    fn sees(&self, from: [f32; 3], centre: [f32; 3]) -> bool {
        let (dx, dy) = (centre[0] - from[0], centre[1] - from[1]);
        let length = dx.hypot(dy);
        let side = if length > 1.0 { [-dy / length * 150.0, dx / length * 150.0] } else { [0.0, 150.0] };
        [
            centre,
            [centre[0], centre[1], centre[2] + 80.0],
            [centre[0], centre[1], centre[2] - 70.0],
            [centre[0] + side[0], centre[1] + side[1], centre[2]],
            [centre[0] - side[0], centre[1] - side[1], centre[2]],
        ].into_iter().any(|to| self.sight_clear(from, to))
    }

    /// Nothing, neither the land nor a built wall, between two points.
    fn sight_clear(&self, from: [f32; 3], to: [f32; 3]) -> bool {
        if !self.terrain_clear(tuple(from), tuple(to)) { return false }
        if self.builds.is_empty() { return true }
        let span = distance(from, to);
        if span < 1.0 { return true }
        let dir = [(to[0] - from[0]) / span, (to[1] - from[1]) / span, (to[2] - from[2]) / span];
        self.first_build_hit(from, dir, span).is_none_or(|(_, hit)| hit >= span - 1.0)
    }

    pub fn all_items(&self) -> ServerMessage {
        ServerMessage::Items { items: self.items.clone() }
    }

    pub fn all_builds(&self, player: u32) -> ServerMessage {
        self.builds_message(player)
    }

    pub fn events_since(&self, from: usize) -> (Vec<ServerMessage>, usize) {
        (self.log.get(from..).map(|e| e.to_vec()).unwrap_or_default(), self.log.len())
    }
}

/// Every `Builds` message carries the whole structure list, so of the ones a tick brings only the newest says anything the
/// others do not (and the player's own newest, for their materials). Sending all of them made the browser rebuild every
/// piece's collision once per message when a bot fight put dozens of pieces up and down in a tick.
fn coalesce_builds(events: Vec<ServerMessage>, me: u32) -> Vec<ServerMessage> {
    let last = events.iter().rposition(|event| matches!(event, ServerMessage::Builds { .. }));
    let mine = events.iter().rposition(|event| matches!(event, ServerMessage::Builds { materials_for, .. } if *materials_for == me));
    events.into_iter().enumerate().filter(|(index, event)| !matches!(event, ServerMessage::Builds { .. }) || Some(*index) == last || Some(*index) == mine).map(|(_, event)| event).collect()
}

fn bot_held(bot: &bots::Bot) -> Option<String> {
    if !matches!(bot.state, State::Roaming | State::Fighting { .. }) || !bot.alive() { return None }
    Some(bot.inventory.as_ref().and_then(Inventory::slot).map(|slot| slot.stats().asset.to_string()).unwrap_or_else(|| "AthenaPickaxe:DefaultPickaxe".into()))
}

fn warmup_bot_emote(b: &bots::Bot, now: f32, bus_start: f32) -> Option<(u8, f32)> {
    if now < 1.5 || now + 3.0 >= bus_start {
        return None;
    }
    let pose = b.personality.emote_pose()?;
    let offset = (b.id as f32 * 2.3) % 14.0;
    let cycle = (now + offset) % 14.0;
    let duration = crate::protocol::emote_seconds(pose).unwrap_or(3.0);
    (cycle < duration).then_some((pose, now - cycle))
}

fn bot_pose(b: &bots::Bot, now: f32) -> u8 {
    if b.emoting(now) {
        if let Some(pose) = b.personality.emote_pose() {
            return pose;
        }
    }
    match b.state {
        State::Skydiving => 2,
        State::Gliding => 3,
        State::OnBus | State::Dead => 0,
        _ if (b.vel.0 * b.vel.0 + b.vel.1 * b.vel.1).sqrt() > 60.0 => 1,
        _ => 0,
    }
}

/// The chests, ammo boxes, and floor loot for `release` (`"1.8.1"` Athena or `"28.01"` Helios).
fn map_items_for(release: &str, seed: u64) -> Vec<Item> {
    let mut out = Vec::new();
    let mut rng = bots::Rng::new(seed ^ 0x10_07);
    for (kind, item) in [("chest", ItemKind::Chest), ("ammobox", ItemKind::AmmoBox), ("floorloot", ItemKind::Pickup)] {
        for a in crate::gameserver::map_actors_for(release, kind) {
            let places: Vec<bots::Vec3> = match (a.world_at, a.instances.is_empty()) {
                (Some(at), _) => vec![at],
                (None, false) => a.instances.clone(),
                (None, true) if a.always_loaded => a.location.into_iter().collect(),
                (None, true) => Vec::new(),
            };
            for at in places {
                if ![at.0, at.1, at.2].into_iter().all(f32::is_finite) { continue }
                let weapon = (item == ItemKind::Pickup).then(|| {
                    let kind = WeaponKind::GUNS[rng.below(WeaponKind::GUNS.len())];
                    let variants = kind.variants();
                    variants[rng.below(variants.len())].1
                });
                out.push(Item { id: out.len() as u32 + 1, kind: item, pos: [at.0, at.1, at.2 + if weapon.is_some() { ITEM_LIFT } else { 0.0 }], asset: weapon.map_or_else(|| a.class.clone(), |weapon| weapon.asset.into()), count: weapon.map_or(1, |weapon| weapon.ammo_pack()), opened: false });
            }
        }
    }
    out
}

/// The chests and ammo boxes on the Season 1 island (`"1.8.1"`).
fn map_items(seed: u64) -> Vec<Item> {
    map_items_for("1.8.1", seed)
}

type Shared = std::sync::Arc<std::sync::Mutex<HashMap<String, SharedMatch>>>;

static GLOBAL_CHAT: OnceLock<tokio::sync::broadcast::Sender<ChatServerMessage>> = OnceLock::new();

fn global_chat() -> &'static tokio::sync::broadcast::Sender<ChatServerMessage> {
    GLOBAL_CHAT.get_or_init(|| tokio::sync::broadcast::channel(256).0)
}

fn clean_chat_text(text: &str) -> String {
    text.chars().filter(|c| !c.is_control()).take(240).collect::<String>().trim().to_string()
}

fn queue_key(build: &str, zero_build: bool, mode: MatchMode, fill: bool, _difficulty: crate::gameplay::Difficulty) -> String {
    format!("{}:{}:{:?}:{}", build, zero_build, mode, fill && mode != MatchMode::Solo)
}

fn seconds_since(start: std::time::Instant) -> f32 {
    start.elapsed().as_secs_f32()
}

#[derive(serde::Deserialize)]
struct MatchOptions {
    ranked: Option<u8>,
}

pub fn serve(port: u16) {
    let shared: Shared = Default::default();
    let started = std::time::Instant::now();
    std::thread::spawn(move || {
        let rt = match tokio::runtime::Builder::new_multi_thread().worker_threads(2).enable_all().build() {
            Ok(rt) => rt,
            Err(e) => {
                println!("[web] no runtime for the browser match socket: {e}");
                return;
            }
        };
        rt.block_on(async move {
            let ticker = shared.clone();
            tokio::spawn(async move {
                let mut every = tokio::time::interval(std::time::Duration::from_millis(TICK_MS as u64));
                every.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
                loop {
                    every.tick().await;
                    let now = seconds_since(started);
                    let mut guard = ticker.lock().unwrap_or_else(|p| p.into_inner());
                    guard.retain(|_, m| !m.stale(now));
                    for m in guard.values_mut() {
                        m.tick(now);
                    }
                }
            });
            let app = axum::Router::new().route(
                "/",
                axum::routing::get(move |ws: axum::extract::ws::WebSocketUpgrade, axum::extract::Query(options): axum::extract::Query<MatchOptions>| {
                    let shared = shared.clone();
                    async move { ws.max_frame_size(MAX_FRAME).max_message_size(MAX_FRAME).on_upgrade(move |socket| session(socket, shared, started, options.ranked == Some(1))) }
                }),
            );
            let addr = std::net::SocketAddr::from(([127, 0, 0, 1], port));
            match tokio::net::TcpListener::bind(addr).await {
                Ok(listener) => {
                    println!("[web] browser match socket on ws://{addr}/");
                    let _ = axum::serve(listener, app).await;
                }
                Err(e) => println!("[web] browser match socket port {port} is taken: {e}"),
            }
        });
    });
}

fn with_match<T>(shared: &Shared, queue: &str, f: impl FnOnce(&mut SharedMatch) -> T) -> Option<T> {
    shared.lock().unwrap_or_else(|p| p.into_inner()).get_mut(queue).map(f)
}

struct Joined {
    id: u32,
    match_id: String,
    welcome: ServerMessage,
    items: ServerMessage,
    inventory: InventoryView,
}

fn join_shared(shared: &Shared, queue: &str, mode: MatchMode, fill: bool, display: &str, admin: bool, cosmetics: ActorCosmetics, _difficulty: crate::gameplay::Difficulty, now: f32) -> Result<Joined, String> {
    join_shared_party(shared, queue, "1.8.1", false, mode, fill, display, admin, cosmetics, now, None)
}

fn join_shared_party(shared: &Shared, queue: &str, build: &str, zero_build: bool, mode: MatchMode, fill: bool, display: &str, admin: bool, cosmetics: ActorCosmetics, now: f32, party: Option<&crate::webparties::Group>) -> Result<Joined, String> {
    let ranked = queue.ends_with(":ranked");
    let mut guard = shared.lock().unwrap_or_else(|p| p.into_inner());
    let match_id = guard.values()
        .filter(|m| m.queue == queue && !m.join_closed(now) && (!ranked || now < m.bus.started_at) && m.players.len() < MAX_WEB_PLAYERS)
        .max_by(|first, second| {
            let has_party = |m: &SharedMatch| party.is_some_and(|party| m.players.values().any(|player| player.party.as_deref() == Some(party.id.as_str())));
            has_party(first).cmp(&has_party(second))
                .then_with(|| first.bus.started_at.total_cmp(&second.bus.started_at))
                .then_with(|| first.id.cmp(&second.id))
        })
        .map(|m| m.id.clone());
    let match_id = if let Some(id) = match_id {
        id
    } else {
        let seed = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_nanos() as u64).unwrap_or(1);
        let mut m = SharedMatch::for_release(build, zero_build, seed, now).map_err(|e| format!("no match: {e}"))?.with_playlist(mode, fill);
        m.queue = queue.to_owned();
        m.ranked = ranked;
        if ranked {
            m.id = format!("web28-ranked-{seed:x}");
            m.bot_target = 0;
            m.bots.bots.clear();
        } else if crate::gameplay::local_bot_host() {
            let settings = crate::player_settings::bots_for((!display.is_empty()).then_some(display));
            m.apply_bot_settings(settings, seed);
        } else {
            m.bots.use_online_difficulty();
        }
        m.tick(now);
        let id = m.id.clone();
        guard.insert(id.clone(), m);
        id
    };
    let m = guard.get_mut(&match_id).ok_or("no match")?;
    if ranked && m.players.values().any(|player| player.name.eq_ignore_ascii_case(display)) {
        return Err("You are already in this ranked match.".into());
    }
    let admin = admin && !ranked;
    let (id, spawn) = m.join_party(display, admin, cosmetics, party)?;
    let team = m.players[&id].team;
    let welcome = ServerMessage::Welcome { protocol: PROTOCOL, you: id, match_id: m.id.clone(), tick_ms: TICK_MS, spawn, time: m.now as f64, bus: Some(m.bus_view()), admin, team, mode: m.mode, zero_build: m.zero_build };
    let inventory = inventory_view(&m.players[&id]);
    Ok(Joined { id, match_id, welcome, items: m.all_items(), inventory })
}

fn animation_compatible(mut message: ServerMessage, animation_frames: bool) -> ServerMessage {
    if !animation_frames {
        if let ServerMessage::State { actors, .. } = &mut message {
            for actor in actors {
                if harvest_frame(actor.pose).is_some() || jump_frame(actor.pose).is_some() {
                    actor.pose = 0;
                }
            }
        }
    }
    message
}

/// One tick for one connection: the state, the events since `seen`, this player's inventory, medallion tracking zones, and
/// warnings (as `Error`, which the page shows as a notice). The last is `Some(reason)` when the player is to leave the match.
fn frame_shared(shared: &Shared, queue: &str, seen: usize, me: u32) -> Option<(ServerMessage, Vec<ServerMessage>, usize, Option<InventoryView>, Vec<[f32; 3]>, Option<String>)> {
    let mut guard = shared.lock().unwrap_or_else(|p| p.into_inner());
    let m = guard.get_mut(queue)?;
    let (mut events, next) = m.events_since(seen.min(m.log.len()));
    let (notices, removed) = m.notices_for(me);
    events.extend(notices.into_iter().map(|reason| ServerMessage::Error { reason }));
    let inventory = m.players.get(&me).map(inventory_view);
    let medallions = m.medallion_zones();
    Some((m.snapshot_for(me), events, next, inventory, medallions, removed))
}

/// The account behind a match token, and whether it may use the admin panel. A missing signing key refuses everyone
/// (it is never made here: a new one would sign nobody's portal token).
fn verify_token(token: &str) -> Result<(String, bool, ActorCosmetics), String> {
    verify_match_token(token, None)
}

fn verify_match_token(token: &str, build: Option<&str>) -> Result<(String, bool, ActorCosmetics), String> {
    if std::env::var("RETRORA_GS_WEB_NOAUTH").as_deref() == Ok("1") {
        return Ok((String::new(), false, ActorCosmetics::default()));
    }
    let key = crate::data_dir().join("signing.key");
    if !key.is_file() {
        return Err("the match server has no signing key".into());
    }
    let keys = crate::auth::Keys::load(&key)?;
    let db = crate::open_db()?;
    let account = match keys.verify(&db, token) {
        Ok(account) => account,
        // A player on Xbox or the web joining this PC's server through the friends' relay is signed in to Retrora's central
        // servers, not to this PC: their sign-in is checked there (through this PC's launcher), never admin here.
        Err(local) => return central_account(token).map(|name| (name, false, ActorCosmetics::default())).ok_or(local),
    };
    let admin = account.is_admin || crate::db::is_owner(&account.username);
    let cosmetics = actor_cosmetics(&db, account.id, build);
    Ok((account.username, admin, cosmetics))
}

/// The Retrora account a central sign-in belongs to, asked of this PC's launcher (`RETRORA_GS_CENTRAL_VERIFY`, its loopback
/// `POST /central-verify`, which asks Retrora's account API). None when the launcher is not there or the sign-in is not valid.
fn central_account(token: &str) -> Option<String> {
    use std::io::{Read, Write};
    let url = std::env::var("RETRORA_GS_CENTRAL_VERIFY").ok()?;
    let rest = url.strip_prefix("http://127.0.0.1:")?;
    let (port, path) = rest.split_once('/').map(|(p, path)| (p, format!("/{path}")))?;
    let port: u16 = port.parse().ok()?;
    if token.is_empty() || token.len() > 4096 {
        return None;
    }
    let mut stream = std::net::TcpStream::connect_timeout(&std::net::SocketAddr::from(([127, 0, 0, 1], port)), std::time::Duration::from_secs(2)).ok()?;
    let _ = stream.set_read_timeout(Some(std::time::Duration::from_secs(10)));
    let request = format!("POST {path} HTTP/1.1\r\nHost: 127.0.0.1\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{token}", token.len());
    stream.write_all(request.as_bytes()).ok()?;
    let mut reply = String::new();
    let _ = stream.read_to_string(&mut reply);
    if !reply.starts_with("HTTP/1.1 200") {
        return None;
    }
    let name = reply.split("\r\n\r\n").nth(1)?.trim().to_string();
    (!name.is_empty() && name.len() <= 64 && name.chars().all(|c| c.is_ascii_alphanumeric() || "_-. ".contains(c))).then_some(name)
}

async fn session(mut socket: axum::extract::ws::WebSocket, shared: Shared, started: std::time::Instant, ranked: bool) {
    use axum::extract::ws::Message;
    let first = tokio::time::timeout(std::time::Duration::from_secs(10), socket.recv()).await;
    let text = match first {
        Ok(Some(Ok(Message::Text(text)))) => text.to_string(),
        _ => {
            let _ = socket.send(Message::Close(None)).await;
            return;
        }
    };
    if let Ok(request) = serde_json::from_str::<observer::Request>(&text) {
        observer::session(&mut socket, shared, request, ranked).await;
    } else if voice::is_join(&text) {
        voice::session(&mut socket, shared, &text).await;
    } else {
        match decode_client(&text) {
            Ok(ClientMessage::ChatJoin { protocol, token }) => chat(&mut socket, protocol, &token, started).await,
            _ => {
                play(socket, shared, started, text, ranked).await;
                return;
            }
        }
    }
    let _ = socket.send(axum::extract::ws::Message::Close(None)).await;
}

async fn chat(socket: &mut axum::extract::ws::WebSocket, protocol: u32, token: &str, started: std::time::Instant) {
    use axum::extract::ws::Message;
    let send = |message: &ChatServerMessage| Message::Text(encode(message).into());
    if protocol != PROTOCOL {
        let _ = socket.send(send(&ChatServerMessage::Error { reason: format!("protocol {PROTOCOL} only: reload the page") })).await;
        return;
    }
    let token = token.to_string();
    let verified = tokio::task::spawn_blocking(move || verify_token(&token)).await;
    let user = match verified {
        Ok(Ok((user, _, _))) if !user.is_empty() => user,
        _ => {
            let _ = socket.send(send(&ChatServerMessage::Error { reason: "sign in again to use Global chat".into() })).await;
            return;
        }
    };
    let mut incoming = global_chat().subscribe();
    if socket.send(send(&ChatServerMessage::Welcome { user: user.clone(), room: "global".into() })).await.is_err() {
        return;
    }
    let mut recent = std::collections::VecDeque::<std::time::Instant>::new();
    loop {
        tokio::select! {
            message = socket.recv() => {
                let Some(Ok(message)) = message else { break };
                let text = match message {
                    Message::Text(text) => text,
                    Message::Close(_) => break,
                    _ => continue,
                };
                match decode_client(&text) {
                    Ok(ClientMessage::ChatSend { text }) => {
                        let now = std::time::Instant::now();
                        while recent.front().is_some_and(|at| now.duration_since(*at) > std::time::Duration::from_secs(8)) {
                            recent.pop_front();
                        }
                        if recent.len() >= 6 {
                            let _ = socket.send(send(&ChatServerMessage::Error { reason: "slow down before sending another message".into() })).await;
                            continue;
                        }
                        let text = clean_chat_text(&text);
                        if text.is_empty() {
                            continue;
                        }
                        if crate::open_db().ok().is_some_and(|db| crate::rac::name_chat_blocked(&db, &user)) {
                            let _ = socket.send(send(&ChatServerMessage::Error { reason: "Retrora Anti-Cheat blocked chat for this account.".into() })).await;
                            continue;
                        }
                        recent.push_back(now);
                        let _ = global_chat().send(ChatServerMessage::Line { user: user.clone(), text, time: started.elapsed().as_secs() });
                    }
                    Ok(ClientMessage::Leave) => break,
                    _ => {
                        let _ = socket.send(send(&ChatServerMessage::Error { reason: "invalid Global chat message".into() })).await;
                    }
                }
            }
            line = incoming.recv() => {
                match line {
                    Ok(line) => if socket.send(send(&line)).await.is_err() { break },
                    Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => {
                        let _ = socket.send(send(&ChatServerMessage::Error { reason: "chat is busy; some messages may be missing".into() })).await;
                    }
                    Err(tokio::sync::broadcast::error::RecvError::Closed) => break,
                }
            }
        }
    }
}

fn match_text(message: &ServerMessage) -> String {
    match message {
        ServerMessage::Eliminated { victim, cause: Cause::Fall, .. } => encode(&ServerMessage::Eliminated { victim: *victim, by: None, cause: Cause::Player }),
        _ => encode(message),
    }
}

async fn receive_match_commands(
    mut socket: futures_util::stream::SplitStream<axum::extract::ws::WebSocket>,
    pending: tokio::sync::mpsc::Sender<Result<ClientMessage, String>>,
    match_id: String,
) {
    use axum::extract::ws::Message;
    let started = std::time::Instant::now();
    let mut previous = started;
    let mut longest_gap = std::time::Duration::ZERO;
    let mut frames = 0_u64;
    let mut dropped = 0_u64;
    let mut budget = FrameBudget::new(started, RECEIVE_BURST);
    while let Some(Ok(frame)) = socket.next().await {
        let now = std::time::Instant::now();
        frames += 1;
        longest_gap = longest_gap.max(now.saturating_duration_since(previous));
        previous = now;
        if !budget.take(now) {
            eprintln!("[web] receive limit in {match_id}: {frames} frames, {dropped} discarded moves, age {:?}, max receive gap {:?}", started.elapsed(), longest_gap);
            let _ = pending.send(Err("too many messages".into())).await;
            return;
        }
        let text = match frame {
            Message::Text(text) => text,
            Message::Close(_) => return,
            _ => continue,
        };
        let command = decode_client(&text);
        let is_move = matches!(&command, Ok(ClientMessage::Move { .. }));
        if is_move {
            match pending.try_send(command) {
                Ok(()) => {}
                Err(tokio::sync::mpsc::error::TrySendError::Full(_)) => dropped += 1,
                Err(tokio::sync::mpsc::error::TrySendError::Closed(_)) => return,
            }
        } else if pending.send(command).await.is_err() {
            return;
        }
    }
}

async fn play(mut socket: axum::extract::ws::WebSocket, shared: Shared, started: std::time::Instant, first_text: String, ranked: bool) {
    use axum::extract::ws::Message;
    let send = |m: &ServerMessage| Message::Text(match_text(m).into());
    let (token, name, build, zero_build, mode, fill, animation_frames, world_props) = match decode_client(&first_text) {
        Ok(ClientMessage::Join { protocol, token, name, build, zero_build, mode, fill, animation_frames, world_props }) if protocol == PROTOCOL => (token, name, build, zero_build, mode, fill, animation_frames, world_props),
        Ok(ClientMessage::Join { .. }) => {
            let _ = socket.send(send(&ServerMessage::Error { reason: format!("protocol {PROTOCOL} only: reload the page") })).await;
            return;
        }
        _ => {
            let _ = socket.send(send(&ServerMessage::Error { reason: "join first".into() })).await;
            return;
        }
    };
    let build = match build.as_str() {
        "1.8.1" => "1.8.1",
        "28.01" => "28.01",
        _ => {
            let _ = socket.send(send(&ServerMessage::Error { reason: "This game version does not have a browser match queue.".into() })).await;
            return;
        }
    };
    let zero_build = zero_build && build == "28.01";
    let (account, admin, cosmetics) = match tokio::task::spawn_blocking(move || verify_match_token(&token, Some(build))).await {
        Ok(Ok(a)) => a,
        _ => {
            let _ = socket.send(send(&ServerMessage::Error { reason: "sign in again".into() })).await;
            return;
        }
    };
    let party = if account.is_empty() { Ok((None, None)) } else {
        crate::open_db().and_then(|db| {
            let account = crate::db::account_by_name(&db, &account)?.ok_or("The signed-in account is unavailable.")?;
            crate::webparties::group(&db, account.id).map(|party| (party, Some(account.id))).map_err(|(_, reason)| reason)
        })
    };
    let (party, daily_account) = match party {
        Ok(party) => party,
        Err(reason) => { let _ = socket.send(send(&ServerMessage::Error { reason })).await; return; }
    };
    let party = party.filter(|group| group.size > 1);
    if ranked && (build != "28.01" || daily_account.is_none() || party.is_some() || mode != MatchMode::Solo || fill) {
        let _ = socket.send(send(&ServerMessage::Error { reason: "Ranked requires a signed-in Chapter 5 Solo player with no party.".into() })).await;
        return;
    }
    if party.as_ref().is_some_and(|group| group.build != build || group.zero_build != zero_build) {
        let _ = socket.send(send(&ServerMessage::Error { reason: "The party playlist changed. Return to the lobby and ready up again.".into() })).await;
        return;
    }
    let (mode, fill) = party.as_ref().map_or((mode, fill), |party| (party.mode, party.fill));
    let display = if account.is_empty() { name } else { account };
    let difficulty = crate::player_settings::bots_for(Some(&display)).difficulty;
    let mut playlist = queue_key(build, zero_build, mode, fill, difficulty);
    if ranked { playlist.push_str(":ranked"); }
    let joined = match join_shared_party(&shared, &playlist, build, zero_build, mode, fill, &display, admin, cosmetics, seconds_since(started), party.as_ref()) {
        Ok(j) => j,
        Err(reason) => {
            let _ = socket.send(send(&ServerMessage::Error { reason })).await;
            return;
        }
    };
    let me = joined.id;
    let match_id = joined.match_id;
    if let Some(account) = daily_account { with_match(&shared, &match_id, |m| { m.daily_accounts.insert(me, account); }); }
    println!("[web] {display} joined the browser match as {me}{}", if admin { " (admin)" } else { "" });
    let mut sent_inventory = joined.inventory.clone();
    let mut sent_medallions = Vec::<[f32; 3]>::new();
    let (items, builds, props, mut seen) = with_match(&shared, &match_id, |m| (ServerMessage::Items { items: m.items.clone() }, m.all_builds(me), if world_props { m.prop_messages() } else { Vec::new() }, m.log.len())).unwrap_or((joined.items, ServerMessage::Builds { pieces: Vec::new(), materials_for: me, materials: [0; 3] }, Vec::new(), 0));
    let mut opening = vec![joined.welcome, items, builds, ServerMessage::Inventory { inventory: joined.inventory, got: Vec::new() }];
    opening.extend(props);
    for m in &opening {
        if socket.send(send(m)).await.is_err() {
            with_match(&shared, &match_id, |m| m.leave(me));
            return;
        }
    }
    let mut every = tokio::time::interval(std::time::Duration::from_millis(TICK_MS as u64));
    every.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    let mut frame_budget = FrameBudget::new(std::time::Instant::now(), FRAME_BURST);
    let (mut socket, incoming) = socket.split();
    let (pending, mut commands) = tokio::sync::mpsc::channel(64);
    let reader = tokio::spawn(receive_match_commands(incoming, pending, match_id.clone()));
    'session: loop {
        let mut replies: Vec<ServerMessage> = Vec::new();
        tokio::select! {
            _ = every.tick() => {
                let Some((state, events, next, inventory, medallions, removed)) = frame_shared(&shared, &match_id, seen, me) else { break };
                if let Some(reason) = removed {
                    let _ = socket.send(send(&ServerMessage::Error { reason })).await;
                    break;
                }
                seen = next;
                replies.push(animation_compatible(state, animation_frames));
                replies.extend(coalesce_builds(events, me).into_iter().filter(|event| world_props || !matches!(event, ServerMessage::Props { .. })));
                if let Some(inv) = inventory.filter(|i| *i != sent_inventory) {
                    sent_inventory = inv.clone();
                    replies.push(ServerMessage::Inventory { inventory: inv, got: Vec::new() });
                }
                if medallions != sent_medallions {
                    sent_medallions = medallions.clone();
                    replies.push(ServerMessage::Medallions { zones: medallions });
                }
            }
            command = commands.recv() => {
                let Some(command) = command else { break };
                let within_budget = frame_budget.take(std::time::Instant::now());
                match command {
                    Ok(ClientMessage::Move { .. }) if !within_budget => continue,
                    _ if !within_budget => {
                        eprintln!("[web] command limit in {match_id}");
                        let _ = socket.send(send(&ServerMessage::Error { reason: "too many messages".into() })).await;
                        break;
                    }
                    Ok(ClientMessage::Move { pos, yaw, pitch, pose, .. }) => match with_match(&shared, &match_id, |m| m.moved_with_view(me, pos, yaw, pitch, pose).map_err(|e| (e, m.player(me).map(|p| p.pos)))) {
                        Some(Err((reason, back))) if reason == "moved too far" => {
                            if let Some(pos) = back {
                                replies.push(ServerMessage::Teleport { pos });
                            }
                        }
                        Some(Err((reason, _))) => {
                            let _ = socket.send(send(&ServerMessage::Error { reason })).await;
                            break;
                        }
                        _ => {}
                    },
                    Ok(ClientMessage::Emote { playing }) => {
                        with_match(&shared, &match_id, |m| m.emote(me, playing));
                    }
                    Ok(ClientMessage::PlayEmote { pose }) => {
                        with_match(&shared, &match_id, |m| m.play_emote(me, pose));
                    }
                    Ok(ClientMessage::InventorySwap { from, to }) => {
                        with_match(&shared, &match_id, |m| m.inventory_action(me, from, Some(to)));
                    }
                    Ok(ClientMessage::InventoryDrop { slot }) => {
                        with_match(&shared, &match_id, |m| m.inventory_action(me, slot, None));
                    }
                    Ok(ClientMessage::Fire { slot, origin, dir, .. }) => {
                        if let Some(Ok(Some(hit))) = with_match(&shared, &match_id, |m| m.fire(me, slot, origin, dir)) {
                            replies.push(ServerMessage::Hit { target: hit.target, damage: hit.damage, eliminated: hit.eliminated });
                        }
                    }
                    Ok(ClientMessage::Interact { item }) => {
                        match with_match(&shared, &match_id, |m| m.interact(me, item).map(|got| (got, inventory_view(&m.players[&me])))) {
                            Some(Ok((got, inv))) => {
                                sent_inventory = inv.clone();
                                replies.push(ServerMessage::Inventory { inventory: inv, got });
                            }
                            Some(Err(reason)) => replies.push(ServerMessage::Error { reason }),
                            None => {}
                        }
                    }
                    Ok(ClientMessage::BuildPlace { cell, piece, edge, material, turn }) => {
                        if let Some(Err(reason)) = with_match(&shared, &match_id, |m| m.build_place(me, cell, piece, edge, material, turn)) {
                            replies.push(ServerMessage::Error { reason });
                        }
                    }
                    Ok(ClientMessage::BuildDamage { id, amount }) => {
                        if let Some(Err(reason)) = with_match(&shared, &match_id, |m| m.build_damage(me, id, amount)) {
                            replies.push(ServerMessage::Error { reason });
                        }
                    }
                    Ok(ClientMessage::BuildEdit { id, mask }) => {
                        if let Some(Err(reason)) = with_match(&shared, &match_id, |m| m.build_edit(me, id, mask)) {
                            replies.push(ServerMessage::Error { reason });
                        }
                    }
                    Ok(ClientMessage::Select { slot }) => {
                        if let Some(Err(reason)) = with_match(&shared, &match_id, |m| m.select(me, slot)) {
                            replies.push(ServerMessage::Error { reason });
                        }
                    }
                    Ok(ClientMessage::Reload { slot }) => {
                        with_match(&shared, &match_id, |m| m.reload(me, slot));
                    }
                    Ok(ClientMessage::Admin { command }) => {
                        let done = with_match(&shared, &match_id, |m| {
                            let result = m.admin(me, &command);
                            if result.is_ok() { m.daily_accounts.remove(&me); }
                            (result, m.player(me).map(|p| p.cheats).unwrap_or_default())
                        });
                        if let Some((result, cheats)) = done {
                            match result {
                                Ok((said, moved)) => {
                                    println!("[web] {display} used the admin panel: {command}");
                                    replies.push(ServerMessage::Cheats { cheats, said });
                                    if let Some(pos) = moved {
                                        replies.push(ServerMessage::Teleport { pos });
                                    }
                                }
                                Err(said) => replies.push(ServerMessage::Cheats { cheats, said }),
                            }
                        }
                    }
                    Ok(ClientMessage::Leave) => break,
                    Ok(ClientMessage::ChatJoin { .. } | ClientMessage::ChatSend { .. }) => {
                        replies.push(ServerMessage::Error { reason: "Global chat uses a separate connection".into() });
                    }
                    Ok(ClientMessage::Join { .. }) => {}
                    Err(reason) => {
                        let _ = socket.send(send(&ServerMessage::Error { reason })).await;
                        break;
                    }
                }
            }
        }
        for r in &replies {
            if socket.send(send(r)).await.is_err() {
                break 'session;
            }
        }
    }
    reader.abort();
    with_match(&shared, &match_id, |m| m.leave(me));
    let _ = tokio::time::timeout(std::time::Duration::from_secs(1), socket.send(Message::Close(None))).await;
    println!("[web] {display} left the browser match");
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn frame_budget_accepts_bounded_delivery_backlogs_and_limits_sustained_floods() {
        let start = std::time::Instant::now();
        let mut budget = FrameBudget::new(start, FRAME_BURST);
        for _ in 0..FRAMES_PER_SECOND * 4 { assert!(budget.take(start)); }
        assert!(!budget.take(start));
        let mut accepted = 0;
        for millisecond in 1..=1000 {
            accepted += budget.take(start + std::time::Duration::from_millis(millisecond)) as u32;
        }
        assert!((FRAMES_PER_SECOND - 1..=FRAMES_PER_SECOND).contains(&accepted));
        let recovered = start + std::time::Duration::from_secs(20);
        for _ in 0..FRAMES_PER_SECOND * 4 { assert!(budget.take(recovered)); }
        assert!(!budget.take(recovered));
        assert!(!budget.take(start));
    }

    #[test]
    fn normal_movement_delayed_by_a_server_stall_does_not_disconnect() {
        let start = std::time::Instant::now();
        let mut budget = FrameBudget::new(start, FRAME_BURST);
        for _ in 0..20 { assert!(budget.take(start)); }
        let resumed = start + std::time::Duration::from_secs(4);
        for _ in 0..80 { assert!(budget.take(resumed)); }
    }

    #[test]
    fn receive_budget_can_drain_delayed_movement_without_applying_the_overflow() {
        let start = std::time::Instant::now();
        let mut apply = FrameBudget::new(start, FRAME_BURST);
        let mut receive = FrameBudget::new(start, RECEIVE_BURST);
        let resume = start + std::time::Duration::from_secs(16);
        let mut applied = 0;
        for _ in 0..320 {
            assert!(receive.take(resume));
            applied += u32::from(apply.take(resume));
        }
        assert_eq!(applied, FRAME_BURST);
        let after = resume + std::time::Duration::from_secs(1);
        for _ in 0..FRAMES_PER_SECOND {
            assert!(receive.take(after));
            assert!(apply.take(after));
        }
        assert!(!apply.take(after));
        for _ in 320..RECEIVE_BURST { assert!(receive.take(after)); }
        assert!(!receive.take(after));
    }

    #[test]
    fn bot_equipment_snapshots_show_current_guns_only_after_landing() {
        let mut game = game(1);
        let (_, _) = game.join("Observer", false).unwrap();
        let bot = &mut game.bots.bots[0];
        for state in [State::OnBus, State::Skydiving, State::Gliding, State::Dead] {
            bot.state = state;
            assert!(bot_held(bot).is_none());
        }
        bot.state = State::Roaming;
        bot.inventory = Some(Inventory::default());
        assert_eq!(bot_held(bot).as_deref(), Some("AthenaPickaxe:DefaultPickaxe"));
        for (weapon, kind) in [(bots::ASSAULT_RIFLE, WeaponKind::AssaultRifle), (bots::PUMP_SHOTGUN, WeaponKind::Shotgun), (bots::SMG, WeaponKind::SubmachineGun)] {
            bot.weapon = weapon;
            for rarity in 0..=4 {
                bot.tier = rarity;
                let mut inventory = Inventory::default();
                inventory.add_item(kind, kind.stats_for(rarity).magazine, rarity);
                bot.inventory = Some(inventory);
                assert_eq!(bot_held(bot).as_deref(), Some(kind.stats_for(rarity).asset));
            }
        }
        let ServerMessage::State { actors, .. } = game.snapshot() else { panic!("expected state") };
        assert!(actors.iter().filter(|actor| actor.kind == ActorKind::Bot).all(|actor| actor.held.is_none()));
        game.now = game.bus.started_at + 1.0;
        let ServerMessage::State { actors, .. } = game.snapshot() else { panic!("expected state") };
        assert!(actors.iter().filter(|actor| actor.kind == ActorKind::Bot).all(|actor| actor.held.as_deref().is_some_and(|asset| WeaponKind::from_asset(asset).is_some())));
    }

    #[test]
    fn swapped_weapons_keep_their_remaining_rounds_without_creating_reserve_ammo() {
        let mut m = game(0);
        let (player, _) = m.join("Collector", false).unwrap();
        m.tick(WARMUP + 1.0);
        m.players.get_mut(&player).unwrap().pos = [0.0, 0.0, PAWN_HALF_HEIGHT];
        m.players.get_mut(&player).unwrap().phase = WebPhase::Free;
        for _ in 0..SLOTS {
            m.give_weapon(player, WeaponKind::Pistol, 0);
        }
        m.players.get_mut(&player).unwrap().inventory.slots[0].as_mut().unwrap().loaded = 3;
        m.players.get_mut(&player).unwrap().inventory.select(1);
        m.give_weapon(player, WeaponKind::Shotgun, 0);
        for _ in 0..3 {
            let item = m.items.iter().find(|item| item.kind == ItemKind::Pickup && item.asset == WeaponKind::Pistol.stats().asset).unwrap().id;
            m.interact(player, item).unwrap();
            assert_eq!(m.player(player).unwrap().inventory.slot().unwrap().loaded, 3);
            assert_eq!(m.player(player).unwrap().inventory.ammo, [0; 3]);
            let item = m.items.iter().find(|item| item.kind == ItemKind::Pickup && item.asset == WeaponKind::Shotgun.stats().asset).unwrap().id;
            m.interact(player, item).unwrap();
            assert_eq!(m.player(player).unwrap().inventory.slot().unwrap().loaded, WeaponKind::Shotgun.stats().magazine);
            assert_eq!(m.player(player).unwrap().inventory.ammo, [0; 3]);
        }
    }

    #[test]
    fn an_uncontested_match_ends_without_a_winner_when_its_only_player_is_eliminated() {
        let mut m = game(0);
        let (player, _) = m.join("Explorer", false).unwrap();
        m.tick(m.bus.started_at + 1.0);
        assert!(!m.is_over());
        m.eliminate_player(player, None, Cause::Storm);
        m.tick(m.now + 0.1);
        assert_eq!(m.ended, Some(None));
        let (events, cursor) = m.events_since(0);
        assert_eq!(events.iter().filter(|event| matches!(event, ServerMessage::End { winner: None, winner_team: None })).count(), 1);
        assert_eq!(m.join("Late player", false), Err(IN_PROGRESS.into()));
        m.tick(m.now + 1.0);
        assert!(m.events_since(cursor).0.is_empty());
        assert!(m.stale(m.now + 31.0));
    }

    #[test]
    fn the_remaining_real_player_wins_when_the_opponent_disconnects_after_departure() {
        let mut m = game(0);
        let (alice, _) = m.join("Alice", false).unwrap();
        let (bob, _) = m.join("Bob", false).unwrap();
        m.tick(m.bus.started_at + 1.0);
        assert!(m.ended.is_none());
        m.leave(bob);
        m.tick(m.now + 0.1);
        assert_eq!(m.ended, Some(Some(alice)));
        assert!(m.bots.bots.is_empty());
        let mut alone = game(0);
        alone.join("Explorer", false).unwrap();
        alone.tick(alone.bus.started_at + 1.0);
        assert!(alone.ended.is_none());
    }

    #[test]
    fn public_web_matches_fill_warmup_slots_but_never_refill_after_departure() {
        let mut m = SharedMatch::for_island(7, 0.0).unwrap();
        assert_eq!(m.bot_target, 99);
        assert_eq!(m.bots.bots.len(), 99);
        assert!(m.bots.mixed_difficulty);
        let (id, _) = m.join("player", false).unwrap();
        let (other, _) = m.join("other", false).unwrap();
        m.tick(1.0);
        assert_eq!(m.bots.bots.len(), 98);
        m.leave(id);
        m.tick(2.0);
        assert_eq!(m.bots.bots.len(), 99);
        m.now = m.bus.started_at + 1.0;
        m.bots.bots.pop();
        m.leave(other);
        assert_eq!(m.bots.bots.len(), 98);
    }

    #[test]
    fn global_chat_filters_controls_and_caps_user_text() {
        assert_eq!(clean_chat_text("  hello\u{0007}\nworld  "), "helloworld");
        assert_eq!(clean_chat_text(&"a".repeat(300)).len(), 240);
        assert!(clean_chat_text("\u{0000}\n\t").is_empty());
    }

    struct Flat;
    impl Ground for Flat {
        fn ground_z(&self, x: f32, y: f32) -> Option<f32> {
            (x.abs() < 40_000.0 && y.abs() < 40_000.0).then_some(0.0)
        }
        fn line_of_sight(&self, _from: bots::Vec3, _to: bots::Vec3) -> bool {
            true
        }
        fn random_land(&self, rng: &mut bots::Rng) -> (f32, f32) {
            (rng.range(-30_000.0, 30_000.0), rng.range(-30_000.0, 30_000.0))
        }
    }

    fn bus() -> BusPath {
        BusPath { start: (-50_000.0, 0.0, 20_000.0), yaw: 0.0, speed: 3_000.0, started_at: 0.0, drop_from: 4.0, drop_until: 30.0, duration: 40.0 }
    }

    #[test]
    fn leviathan_actions_replicate_only_for_the_equipped_original_axe() {
        let mut game = game(0);
        let (id, _) = game.join("axe", false).unwrap();
        let pos = [0.0, 0.0, 90.0];
        game.players.get_mut(&id).unwrap().pos = pos;
        game.players.get_mut(&id).unwrap().cosmetics.pickaxe = Some(crate::protocol::LEVIATHAN_PICKAXE.into());
        game.bus.started_at = game.now + 60.0;
        for phase in [WebPhase::Warmup, WebPhase::Free] {
            game.players.get_mut(&id).unwrap().phase = phase;
            for kind in 0..9 {
                let pose = crate::protocol::leviathan_pose(kind, 5);
                game.moved(id, pos, 0.0, pose).unwrap();
                assert_eq!(game.players[&id].pose, pose);
                let ServerMessage::State { actors, .. } = game.snapshot() else { panic!("Expected match state") };
                assert!(actors.iter().any(|actor| actor.id == id && actor.pose == pose));
            }
        }
        game.players.get_mut(&id).unwrap().cosmetics.pickaxe = None;
        for kind in 2..9 {
            game.moved(id, pos, 0.0, crate::protocol::leviathan_pose(kind, 5)).unwrap();
            assert_eq!(game.players[&id].pose, 0);
        }
        game.players.get_mut(&id).unwrap().cosmetics.pickaxe = Some(crate::protocol::LEVIATHAN_PICKAXE.into());
        game.players.get_mut(&id).unwrap().inventory.add_weapon(WeaponKind::AssaultRifle);
        game.moved(id, pos, 0.0, crate::protocol::leviathan_pose(4, 0)).unwrap();
        assert_eq!(game.players[&id].pose, 0);
    }

    #[test]
    fn crouch_sprint_poses_replicate_in_warmup_and_free() {
        let mut game = game(0);
        let (id, _) = game.join("sprinter", false).unwrap();
        let pos = [0.0, 0.0, 90.0];
        game.players.get_mut(&id).unwrap().pos = pos;
        game.bus.started_at = game.now + 60.0;
        for phase in [WebPhase::Warmup, WebPhase::Free] {
            game.players.get_mut(&id).unwrap().phase = phase;
            for index in 0..crate::protocol::CROUCH_SPRINT_POSES {
                let pose = crate::protocol::CROUCH_SPRINT_POSE_FIRST + index;
                game.moved(id, pos, 0.0, pose).unwrap();
                assert_eq!(game.players[&id].pose, pose, "phase {phase:?} pose {pose}");
                let ServerMessage::State { actors, .. } = game.snapshot() else { panic!("Expected match state") };
                assert!(actors.iter().any(|actor| actor.id == id && actor.pose == pose));
            }
        }
    }

    #[test]
    fn aimed_gun_poses_replicate_and_reject_pickaxes() {
        let mut game = game(0);
        let (id, _) = game.join("player", false).unwrap();
        game.players.get_mut(&id).unwrap().inventory.add_weapon(WeaponKind::AssaultRifle);
        let pos = [0.0, 0.0, 90.0];
        game.players.get_mut(&id).unwrap().pos = pos;
        game.bus.started_at = game.now + 60.0;
        for phase in [WebPhase::Warmup, WebPhase::Free] {
            game.players.get_mut(&id).unwrap().phase = phase;
            for index in 0..crate::protocol::AIM_POSES {
                let pose = crate::protocol::AIM_POSE_FIRST + index;
                game.moved(id, pos, 0.0, pose).unwrap();
                assert_eq!(game.players[&id].pose, pose);
                let ServerMessage::State { actors, .. } = game.snapshot() else { panic!("Expected match state") };
                assert!(actors.iter().any(|actor| actor.id == id && actor.pose == pose));
            }
        }
        game.players.get_mut(&id).unwrap().inventory.select(0);
        game.moved(id, pos, 0.0, crate::protocol::AIM_POSE_FIRST).unwrap();
        assert_eq!(game.players[&id].pose, 0);
    }

    #[test]
    fn verified_landings_damage_health_once_and_do_not_trust_glider_poses() {
        let mut game = game(0);
        let (id, _) = game.join("faller", false).unwrap();
        let player = game.players.get_mut(&id).unwrap();
        player.phase = WebPhase::Free;
        player.pos = [0.0, 0.0, 2010.0];
        player.shield = 100.0;
        game.moved(id, [0.0, 0.0, 2010.0], 0.0, 0).unwrap();
        game.moved(id, [0.0, 0.0, 90.0], 0.0, 3).unwrap();
        assert_eq!(game.players[&id].health, 50.0);
        assert_eq!(game.players[&id].shield, 100.0);
        game.moved(id, [0.0, 0.0, 90.0], 0.0, 0).unwrap();
        assert_eq!(game.players[&id].health, 50.0);
    }

    #[test]
    fn lethal_falls_eliminate_once_and_keep_existing_clients_reading_the_match() {
        let mut round = game(0);
        let (id, _) = round.join("faller", false).unwrap();
        let player = round.players.get_mut(&id).unwrap();
        player.phase = WebPhase::Free;
        player.pos = [0.0, 0.0, 2394.0];
        player.shield = 100.0;
        round.moved(id, [0.0, 0.0, 2394.0], 0.0, 0).unwrap();
        round.moved(id, [0.0, 0.0, 90.0], 0.0, 0).unwrap();
        assert!(!round.players[&id].alive);
        let eliminations: Vec<_> = round.log.iter().filter(|message| matches!(message, ServerMessage::Eliminated { victim, cause: Cause::Fall, .. } if *victim == id)).collect();
        assert_eq!(eliminations.len(), 1);
        assert_eq!(decode_server(&match_text(eliminations[0])).unwrap(), ServerMessage::Eliminated { victim: id, by: None, cause: Cause::Player });
        round.moved(id, [0.0, 0.0, 90.0], 0.0, 0).unwrap();
        assert_eq!(round.log.iter().filter(|message| matches!(message, ServerMessage::Eliminated { victim, .. } if *victim == id)).count(), 1);
    }

    fn chest(id: u32, at: [f32; 3]) -> Item {
        Item { id, kind: ItemKind::Chest, pos: at, asset: "Tiered_Chest_6_Parent_C".into(), count: 1, opened: false }
    }

    fn game(bots: u32) -> SharedMatch {
        SharedMatch::new("test".into(), bots, crate::gameplay::Difficulty::Normal, 5, Box::new(Flat), bus(), vec![chest(1, [0.0, 0.0, 0.0])], 0.0)
    }

    #[test]
    fn daily_chest_events_pay_the_saved_profile_once() {
        let database = std::sync::Arc::new(std::sync::Mutex::new(rusqlite::Connection::open_in_memory().unwrap()));
        let now = "2026-10-30T12:00:00.000Z";
        let key = format!("{:032x}", 11);
        {
            let connection = database.lock().unwrap();
            crate::mcp::ensure_web_dailies(&connection, 11, now).unwrap();
            let raw: String = connection.query_row("SELECT body FROM mcp_profiles WHERE account = ?1", [&key], |row| row.get(0)).unwrap();
            let mut profile: serde_json::Value = serde_json::from_str(&raw).unwrap();
            profile["items"] = serde_json::json!({"chest-daily":{"templateId":"Quest:AthenaDailyQuest_InteractTreasureChest","attributes":{"quest_state":"Active","completion_daily_athena_loot_chest":4}}});
            connection.execute("UPDATE mcp_profiles SET body = ?2 WHERE account = ?1", rusqlite::params![key, profile.to_string()]).unwrap();
        }
        let mut round = game(0);
        let (player, _) = round.join("Verified", false).unwrap();
        round.daily_accounts.insert(player, 11);
        round.now = round.bus.started_at + 1.0;
        round.players.get_mut(&player).unwrap().phase = WebPhase::Free;
        round.players.get_mut(&player).unwrap().pos = [0.0, 0.0, PAWN_HALF_HEIGHT];
        round.interact(player, 1).unwrap();
        assert!(round.interact(player, 1).is_err());
        let (account, event, counts) = &round.daily_rewards[0];
        assert!(crate::mcp::credit_web_daily_progress(&database, *account, event, counts, now).unwrap());
        assert!(!crate::mcp::credit_web_daily_progress(&database, *account, event, counts, now).unwrap());
        let connection = database.lock().unwrap();
        let raw: String = connection.query_row("SELECT body FROM mcp_profiles WHERE account = ?1", [&key], |row| row.get(0)).unwrap();
        let profile: serde_json::Value = serde_json::from_str(&raw).unwrap();
        assert_eq!(profile["stats"]["attributes"]["level"], 3);
        assert_eq!(profile["stats"]["attributes"]["xp"], 150);
        assert_eq!(profile["items"]["chest-daily"]["attributes"]["quest_state"], "Claimed");
    }

    #[test]
    fn placement_pays_verified_landed_players_when_their_team_is_out() {
        let mut round = game(0);
        let (alice, _) = round.join("Alice", false).unwrap();
        let (bob, _) = round.join("Bob", false).unwrap();
        let (opponent, _) = round.join("Opponent", false).unwrap();
        assert_ne!(alice, opponent);
        let team = round.players[&alice].team;
        round.daily_accounts.insert(alice, 11);
        for id in [alice, bob] {
            let player = round.players.get_mut(&id).unwrap();
            player.team = team;
            player.phase = WebPhase::Free;
            player.alive = false;
        }
        assert!(round.paid_placements(team).is_empty());
        round.now = round.bus.started_at + 1.0;
        round.players.get_mut(&bob).unwrap().alive = true;
        assert!(round.paid_placements(team).is_empty());
        round.players.get_mut(&bob).unwrap().alive = false;
        assert_eq!(round.paid_placements(team), vec![("Alice".into(), 2)]);
        round.players.get_mut(&alice).unwrap().initial_descent = true;
        assert!(round.paid_placements(team).is_empty());
    }

    #[test]
    fn daily_rewards_require_account_binding_and_real_match_events() {
        let mut round = game(0);
        let (alice, _) = round.join("Alice", false).unwrap();
        let (bob, _) = round.join("Bob", false).unwrap();
        round.daily_accounts.insert(alice, 11);
        round.daily_accounts.insert(bob, 22);
        round.queue_daily(alice, "warmup", vec![("complete_athena", 1)]);
        assert!(round.daily_rewards.is_empty());
        round.now = round.bus.started_at + 1.0;
        for player in round.players.values_mut() {
            player.phase = WebPhase::Free;
            player.pos = [0.0, 0.0, PAWN_HALF_HEIGHT];
        }
        round.interact(alice, 1).unwrap();
        assert!(round.interact(alice, 1).is_err());
        assert_eq!(round.daily_rewards.iter().filter(|(_, event, _)| event == "test:chest:1").count(), 1);
        round.eliminate_player(bob, Some(alice), Cause::Player);
        assert!(round.daily_rewards.iter().any(|(account, event, counts)| *account == 11 && event == "test:kill:1001" && counts.contains(&("killingblow_athena_player", 1))));
        assert!(round.daily_rewards.iter().any(|(account, _, counts)| *account == 11 && counts.contains(&("outlive_athena_solo", 1))));
        assert!(round.daily_rewards.iter().any(|(account, event, counts)| *account == 22 && event == "test:finish" && counts.contains(&("complete_athena_solo_top", 1))));
        round.daily_accounts.clear();
        let recorded = round.daily_rewards.len();
        round.queue_daily(alice, "anonymous", vec![("complete_athena", 1)]);
        assert_eq!(round.daily_rewards.len(), recorded);
        assert_eq!(crate::mcp::athena_daily_weapon_stat("WID_Pistol_AutoHeavy_Athena_C_Ore_T02"), Some("killingblow_athena_player_smg"));
        assert_eq!(crate::mcp::athena_daily_weapon_stat("WID_Launcher_Rocket_Athena_R_Ore_T03"), None);
    }

    #[test]
    fn voice_membership_requires_the_signed_in_player_and_current_team_match() {
        let mut round = game(0);
        let (id, _) = round.join("Alice", false).unwrap();
        let shared: Shared = Default::default();
        shared.lock().unwrap().insert("solo".into(), round);
        assert!(voice::member(&shared, "test", id, "Alice").is_err());
        shared.lock().unwrap().get_mut("solo").unwrap().mode = MatchMode::Duo;
        assert!(voice::member(&shared, "test", id, "alice").is_ok());
        assert!(voice::member(&shared, "test", id, "Mallory").is_err());
        assert!(voice::member(&shared, "another-match", id, "Alice").is_err());
        assert!(voice::member(&shared, "test", id + 1, "Alice").is_err());
        shared.lock().unwrap().get_mut("solo").unwrap().leave(id);
        assert!(voice::member(&shared, "test", id, "Alice").is_err());
    }

    fn bot_supplies_fixture() -> (SharedMatch, u32, u32) {
        let mut m = game(1);
        let (player, _) = m.join("supply-observer", false).unwrap();
        m.now = WARMUP + 1.0;
        m.items.clear();
        m.bots.still = true;
        m.players.get_mut(&player).unwrap().phase = WebPhase::Free;
        m.players.get_mut(&player).unwrap().pos = [10000.0, 0.0, PAWN_HALF_HEIGHT];
        let bot = &mut m.bots.bots[0];
        bot.state = State::Roaming;
        bot.pos = (0.0, 0.0, 0.0);
        bot.inventory = Some(Inventory::default());
        let id = bot.id;
        (m, player, id)
    }

    #[test]
    #[ignore]
    fn original_world_online_bot_tick_budget() {
        assert!(std::env::var_os("RETRORA_WORLD_COLLISION").is_some(), "provide the original collision export");
        let mut game = SharedMatch::for_island(0x181, 0.0).unwrap();
        assert!(game.props.as_ref().unwrap().placements() > 30_000);
        let (player, _) = game.join("world-performance-check", true).unwrap();
        game.players.get_mut(&player).unwrap().cheats.god = true;
        let mut times = Vec::new();
        for frame in 1..=6000 {
            let started = std::time::Instant::now();
            game.tick(frame as f32 * 0.1);
            times.push(started.elapsed().as_secs_f64() * 1000.0);
            if game.ended.is_some() { break }
        }
        let opened = game.items.iter().filter(|item| item.opened && item.kind == ItemKind::Chest).count();
        assert!(opened > 0, "bots never reached original-map chests");
        assert!(game.bots.bots.iter().all(|bot| bot.materials.iter().all(|amount| *amount <= MAX_MATERIALS)));
        times.sort_by(f64::total_cmp);
        println!("original world: {} ticks, {:.2}ms mean, {:.2}ms p95, {:.2}ms maximum, {} opened chests, {} building pieces", times.len(), times.iter().sum::<f64>() / times.len() as f64, times[times.len() * 95 / 100], times[times.len() - 1], opened, game.builds.len());
    }

    #[test]
    #[ignore]
    fn trained_bot_policy_runs_against_original_world_targets() {
        assert!(std::env::var_os("RETRORA_WORLD_COLLISION").is_some());
        let mut game = SharedMatch::for_island(0x181, 0.0).unwrap();
        let (player, _) = game.join("policy-world-check", true).unwrap();
        let mut times = Vec::new();
        for frame in 1..=1800 {
            let target = game.bots.bots.iter().find(|bot| bot.alive() && bot.armed() && matches!(bot.state, bots::State::Roaming | bots::State::Fighting { .. })).map(|bot| bot.pos);
            if let Some(position) = target {
                let actor = game.players.get_mut(&player).unwrap();
                actor.phase = WebPhase::Free;
                actor.pos = [position.0 + 100.0, position.1, position.2 + PAWN_HALF_HEIGHT];
                actor.health = 100.0;
                actor.shield = 100.0;
                actor.alive = true;
            }
            let started = std::time::Instant::now();
            game.tick(frame as f32 * 0.1);
            times.push(started.elapsed().as_secs_f64() * 1000.0);
        }
        assert!(game.bots.policy_decisions > 100, "The trained policy never controlled combat movement.");
        assert!(game.bots.bots.iter().all(|bot| [bot.pos.0, bot.pos.1, bot.pos.2].iter().all(|value| value.is_finite())));
        times.sort_by(f64::total_cmp);
        println!("trained policy: {} decisions, {} original placements, {} ticks, {:.2}ms mean, {:.2}ms p95", game.bots.policy_decisions, game.props.as_ref().unwrap().placements(), times.len(), times.iter().sum::<f64>() / times.len() as f64, times[times.len() * 95 / 100]);
    }

    fn original_prop_fixture() -> (SharedMatch, u32, u32) {
        let mut m = game(0);
        let (first, _) = m.join("harvester", false).unwrap();
        let (second, _) = m.join("observer", false).unwrap();
        m.now = WARMUP + 1.0;
        for (id, x) in [(first, 0.0), (second, 200.0)] {
            let player = m.players.get_mut(&id).unwrap();
            player.phase = WebPhase::Free;
            player.pos = [x, 0.0, PAWN_HALF_HEIGHT];
        }
        let at = [1.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 1.0, 100.0, 0.0, 0.0];
        let shape = original_collision::Shape::new(&[0.0, -100.0, 0.0, 0.0, 100.0, 0.0, 0.0, -100.0, 250.0, 0.0, 100.0, 250.0], &[0, 1, 2, 2, 1, 3]).unwrap();
        let mut world = original_collision::World::default();
        world.add_mesh(83, shape, &[at]);
        world.name_mesh(83, "/game/test/wooden_wall");
        world.set_prop_rules(83, &at, original_collision::PropRules { health: Some(100.0), material: Some(Some(0)), damageable: Some(true) });
        m.props = Some(world);
        (m, first, second)
    }

    #[test]
    fn online_original_props_block_shots_and_award_resources_only_for_valid_pickaxe_hits() {
        let (mut m, first, second) = original_prop_fixture();
        let before = m.props.clone().unwrap();
        let origin = m.players[&first].eye();
        let direction = [1.0, 0.0, 0.0];
        assert!(m.fire(first, 0, origin, direction).unwrap().is_none());
        assert_eq!(m.players[&first].materials, [10, 0, 0]);
        assert_eq!(m.players[&second].health, 100.0);
        assert!(m.fire(first, 0, origin, direction).is_err());
        assert_eq!(m.players[&first].materials, [10, 0, 0]);
        m.tick(m.now + 1.0);
        assert!(m.fire(first, 0, origin, direction).unwrap().is_none());
        assert_eq!(m.players[&first].materials, [20, 0, 0]);
        assert_eq!(m.props.as_ref().unwrap().named_damage()[0].2, 100.0);
        assert!(m.props.as_ref().unwrap().segment(origin, [200.0, 0.0, origin[2]]).is_none());
        assert!(before.segment(origin, [200.0, 0.0, origin[2]]).is_some());
        assert_eq!(m.prop_messages().len(), 1);
        m.tick(m.now + 1.0);
        assert_eq!(m.fire(first, 0, origin, direction).unwrap().unwrap().target, second);
        assert_eq!(m.players[&second].health, 80.0);
        assert_eq!(m.players[&first].materials, [20, 0, 0]);
        assert_eq!(m.log.iter().filter(|message| matches!(message, ServerMessage::Props { .. })).count(), 2);
    }

    #[test]
    fn online_original_prop_bullets_and_remote_pickaxe_hits_cannot_mint_resources() {
        let (mut m, first, second) = original_prop_fixture();
        m.players.get_mut(&first).unwrap().inventory.add_item(WeaponKind::Pistol, 8, 0);
        m.tick(m.now + 0.3);
        let origin = m.players[&first].eye();
        assert!(m.fire(first, 1, origin, [1.0, 0.0, 0.0]).unwrap().is_none());
        assert!(m.props.as_ref().unwrap().named_damage()[0].2 > 0.0);
        assert_eq!(m.players[&first].materials, [0; 3]);
        assert_eq!(m.players[&second].health, 100.0);
        m.players.get_mut(&first).unwrap().pos[0] = -400.0;
        m.players.get_mut(&first).unwrap().inventory.select(0);
        m.tick(m.now + 1.0);
        let damage = m.props.as_ref().unwrap().named_damage()[0].2;
        assert!(m.fire(first, 0, origin, [1.0, 0.0, 0.0]).unwrap().is_none());
        assert_eq!(m.props.as_ref().unwrap().named_damage()[0].2, damage);
        assert_eq!(m.players[&first].materials, [0; 3]);
    }

    #[test]
    fn original_container_geometry_allows_looting_but_other_walls_block_it() {
        let (mut m, first, _) = original_prop_fixture();
        m.items = vec![chest(90, [200.0, 0.0, ITEM_LIFT])];
        assert_eq!(m.interact(first, 90), Err("the item is behind an obstacle".into()));
        assert!(!m.items[0].opened);
        m.props.as_mut().unwrap().name_mesh(83, "/game/environments/props/boxes/meshes/treasurechestloottier1");
        assert!(m.interact(first, 90).is_ok());
        assert!(m.items[0].opened);
        assert!(m.interact(first, 90).is_err());
    }

    #[test]
    fn original_roofs_count_as_ground_and_bot_cover_checks_use_actual_world_geometry() {
        let (mut m, first, _) = original_prop_fixture();
        let world = m.props.as_mut().unwrap();
        let shape = original_collision::Shape::new(&[-200.0, -200.0, 500.0, 200.0, -200.0, 500.0, 0.0, 200.0, 500.0], &[0, 1, 2]).unwrap();
        let at = [1.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0];
        world.add_mesh(84, shape, &[at]);
        world.name_mesh(84, "/game/test/roof");
        assert!(m.landed([0.0, 0.0, 500.0]));
        assert!(!m.landed([0.0, 0.0, 1000.0]));
        let from = [0.0, 0.0, 160.0];
        let to = [200.0, 0.0, 160.0];
        let ground = BuiltGround { ground: m.ground.as_ref(), pieces: &m.builds, world: m.props.as_ref() };
        assert!(!ground.line_of_sight(tuple(from), tuple(to)));
        assert!(!ground.can_walk((0.0, 0.0, 0.0), (200.0, 0.0, 0.0)));
        let hit = m.props.as_ref().unwrap().segment_hit(from, to).unwrap();
        m.props.as_mut().unwrap().damage_prop(hit, 100.0);
        let ground = BuiltGround { ground: m.ground.as_ref(), pieces: &m.builds, world: m.props.as_ref() };
        assert!(ground.line_of_sight(tuple(from), tuple(to)));
        assert!(ground.can_walk((0.0, 0.0, 0.0), (200.0, 0.0, 0.0)));
        m.players.get_mut(&first).unwrap().pos = [0.0, 0.0, 500.0 + PAWN_HALF_HEIGHT];
        m.players.get_mut(&first).unwrap().materials = [10, 0, 0];
        m.build_place(first, [0, 0, 1], 0, 0, 0, 0).unwrap();
        assert_eq!(m.builds.values().next().unwrap().elevation, 116.0);
        assert_eq!(m.players[&first].materials, [0; 3]);
    }

    #[test]
    fn online_caves_allow_loot_and_bot_walking_but_do_not_open_ordinary_hills() {
        struct Hill;
        impl Ground for Hill {
            fn ground_z(&self, _: f32, _: f32) -> Option<f32> { Some(1900.0) }
            fn line_of_sight(&self, _: bots::Vec3, _: bots::Vec3) -> bool { false }
            fn random_land(&self, _: &mut bots::Rng) -> (f32, f32) { (0.0, 0.0) }
        }
        let mut m = game(0);
        m.ground = Box::new(Hill);
        let (id, _) = m.join("cave", false).unwrap();
        let player = m.players.get_mut(&id).unwrap();
        player.phase = WebPhase::Free;
        player.pos = [0.0, 0.0, 8.0 + PAWN_HALF_HEIGHT];
        let at = [1.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0];
        let quad = |z: f32| original_collision::Shape::new(&[-1000.0, -1000.0, z, 1000.0, -1000.0, z, 1000.0, 1000.0, z, -1000.0, 1000.0, z], &[0, 1, 2, 0, 2, 3]).unwrap();
        let mut world = original_collision::World::default();
        world.add_mesh(1, quad(8.0), &[at]);
        world.add_mesh(2, quad(448.0), &[at]);
        world.name_mesh(2, "/game/packages/test/urban_cave_set/s_urban_cave_ceiling");
        m.props = Some(world);
        m.items = vec![chest(90, [100.0, 0.0, 8.0])];
        let ground = BuiltGround { ground: m.ground.as_ref(), pieces: &m.builds, world: m.props.as_ref() };
        assert!((ground.walkable_z(100.0, 0.0, 8.0).unwrap() - 8.0).abs() < 0.01);
        assert!(ground.line_of_sight((0.0, 0.0, 168.0), (500.0, 0.0, 168.0)));
        assert!(!ground.line_of_sight((0.0, 0.0, 168.0), (1500.0, 0.0, 168.0)));
        assert_eq!(ground.walkable_z(1500.0, 0.0, 8.0), Some(1900.0));
        assert!(m.interact(id, 90).is_ok());
        m.props.as_mut().unwrap().name_mesh(2, "/game/test/house_roof");
        m.items = vec![chest(91, [100.0, 0.0, 8.0])];
        assert!(m.interact(id, 91).is_err());
    }

    #[test]
    fn bots_abandon_stalled_loot_routes_and_retry_after_the_obstacle_cooldown() {
        let (mut m, _, id) = bot_supplies_fixture();
        m.items = vec![chest(50, [1000.0, 0.0, ITEM_LIFT]), chest(51, [1800.0, 0.0, ITEM_LIFT])];
        m.tick_bot_supplies(None);
        assert_eq!(m.bots.get(id).unwrap().dest, (1000.0, 0.0));
        m.now += 9.0;
        m.tick_bot_supplies(None);
        assert_eq!(m.bots.get(id).unwrap().dest, (1800.0, 0.0));
        m.bots.bots[0].pos = (600.0, 0.0, 0.0);
        m.now += 5.0;
        m.tick_bot_supplies(None);
        assert_eq!(m.bots.get(id).unwrap().dest, (1800.0, 0.0));
        m.bots.bots[0].pos = (0.0, 0.0, 0.0);
        m.now += 31.0;
        m.tick_bot_supplies(None);
        assert_eq!(m.bots.get(id).unwrap().dest, (1000.0, 0.0));
        m.bots.bots[0].state = State::Dead;
        m.now += 1.0;
        m.tick_bot_supplies(None);
        assert!(m.bot_loot_routes.is_empty());
    }

    #[test]
    fn online_bots_without_loot_never_receive_free_guns_shields_heals_or_building_materials() {
        let (mut m, player, id) = bot_supplies_fixture();
        m.players.get_mut(&player).unwrap().pos = [1000.0, 0.0, PAWN_HALF_HEIGHT];
        m.bots.bots[0].health = 40.0;
        for second in 1..=20 { m.tick(WARMUP + 1.0 + second as f32); }
        let bot = m.bots.get(id).unwrap();
        assert_eq!((bot.health, bot.shield, bot.materials), (40.0, 0.0, [0; 3]));
        assert!(!bot.armed());
        assert_eq!(bot.inventory.as_ref().unwrap().slots, [None; SLOTS]);
        assert_eq!(m.players[&player].health, MAX_HEALTH);
        assert_eq!(bot_held(bot).as_deref(), Some("AthenaPickaxe:DefaultPickaxe"));
        m.queue_bot_cover(id, player);
        m.now += 2.0;
        m.tick_bot_cover();
        assert!(m.builds.is_empty());
    }

    #[test]
    fn online_bots_claim_world_chests_once_and_spend_real_materials_on_cover() {
        let (mut m, player, id) = bot_supplies_fixture();
        m.items.push(chest(50, [0.0, 0.0, ITEM_LIFT]));
        m.tick_bot_supplies(None);
        assert!(m.items.iter().find(|item| item.id == 50).unwrap().opened);
        assert!(m.bots.get(id).unwrap().armed());
        assert_eq!(m.bots.get(id).unwrap().materials.iter().sum::<u32>(), CHEST_MATERIAL_REWARD);
        m.players.get_mut(&player).unwrap().pos = [0.0, 0.0, PAWN_HALF_HEIGHT];
        assert_eq!(m.interact(player, 50), Err("nothing there".into()));
        m.now += 1.0;
        m.tick_bot_supplies(None);
        assert_eq!(m.bots.get(id).unwrap().materials.iter().sum::<u32>(), CHEST_MATERIAL_REWARD);
        m.bots.bots[0].pos = (800.0, 256.0, 0.0);
        m.players.get_mut(&player).unwrap().pos = [100.0, 256.0, PAWN_HALF_HEIGHT];
        m.queue_bot_cover(id, player);
        m.now += 1.0;
        m.tick_bot_cover();
        assert_eq!(m.builds.len(), 1);
        assert_eq!(m.bots.get(id).unwrap().materials.iter().sum::<u32>(), CHEST_MATERIAL_REWARD - BUILD_COST);
        let wall = m.builds.values().next().unwrap();
        assert_eq!(wall.health, [150.0, 300.0, 400.0][wall.material as usize]);
    }

    #[test]
    fn online_bots_build_cover_against_other_bots_after_reacting_and_spend_materials() {
        let mut m = game(2);
        m.now = WARMUP + 1.0;
        let (defender, attacker) = (m.bots.bots[0].id, m.bots.bots[1].id);
        for (index, bot) in m.bots.bots.iter_mut().enumerate() {
            bot.state = State::Roaming;
            bot.pos = (if index == 0 { 800.0 } else { 100.0 }, 256.0, 0.0);
            bot.inventory = Some(Inventory::default());
        }
        m.bots.bots[0].materials = [20, 0, 0];
        assert!(m.bots.damage(defender, 10.0, Killer::Bot(attacker)).is_none());
        m.tick_bot_cover();
        assert!(m.builds.is_empty());
        m.now += 1.0;
        m.tick_bot_cover();
        assert_eq!(m.builds.len(), 1);
        assert_eq!(m.bots.get(defender).unwrap().materials, [10, 0, 0]);
        assert_eq!(m.builds.values().next().unwrap().owner, defender);
        m.tick_bot_cover();
        assert_eq!(m.builds.len(), 1);
    }

    #[test]
    fn online_bot_pickups_exhaust_ammunition_and_drop_only_their_remaining_inventory_once() {
        let (mut m, player, id) = bot_supplies_fixture();
        m.items.push(Item { id: 51, kind: ItemKind::Pickup, pos: [0.0, 0.0, ITEM_LIFT], asset: WeaponKind::Pistol.stats().asset.into(), count: 2, opened: false });
        m.dropped_magazines.insert(51, 2);
        m.tick_bot_supplies(None);
        m.players.get_mut(&player).unwrap().pos = [1000.0, 0.0, PAWN_HALF_HEIGHT];
        assert_eq!(m.bots.get(id).unwrap().inventory.as_ref().unwrap().slot().unwrap().loaded, 2);
        for tick in 1..=150 { m.tick(WARMUP + 1.0 + tick as f32 * 0.1); }
        let inventory = m.bots.get(id).unwrap().inventory.as_ref().unwrap();
        assert_eq!(inventory.slot().unwrap().loaded, 0);
        assert_eq!(inventory.ammo, [0; 3]);
        assert!(!m.bots.get(id).unwrap().armed());
        let health = m.players[&player].health;
        for tick in 151..=200 { m.tick(WARMUP + 1.0 + tick as f32 * 0.1); }
        assert_eq!(m.players[&player].health, health);
        m.drop_bot_loot(id);
        m.drop_bot_loot(id);
        let drops: Vec<_> = m.items.iter().filter(|item| item.kind == ItemKind::Pickup).collect();
        assert_eq!(drops.len(), 1);
        assert_eq!(drops[0].asset, WeaponKind::Pistol.stats().asset);
        assert_eq!(m.dropped_magazines.get(&drops[0].id), Some(&0));
    }

    #[test]
    fn online_bot_healing_consumes_collected_items_and_damage_interrupts_it() {
        let (mut m, player, id) = bot_supplies_fixture();
        let bot = &mut m.bots.bots[0];
        bot.health = 40.0;
        bot.inventory.as_mut().unwrap().add_item(WeaponKind::Bandage, 2, 0);
        m.tick_bot_supplies(None);
        assert!(m.bots.get(id).unwrap().inventory.as_ref().unwrap().using.is_some());
        for tick in 1..=36 { m.tick(WARMUP + 1.0 + tick as f32 * 0.1); }
        assert_eq!(m.bots.get(id).unwrap().health, 55.0);
        assert_eq!(m.bots.get(id).unwrap().inventory.as_ref().unwrap().slots[0].unwrap().loaded, 1);
        m.now += 0.5;
        m.tick_bot_supplies(None);
        m.bots.damage(id, 5.0, Killer::Player(player));
        m.tick(m.now + 0.1);
        assert_eq!(m.bots.get(id).unwrap().health, 50.0);
        assert!(m.bots.get(id).unwrap().inventory.as_ref().unwrap().using.is_none());
        assert_eq!(m.bots.get(id).unwrap().inventory.as_ref().unwrap().slots[0].unwrap().loaded, 1);
    }

    #[test]
    fn online_heals_are_timed_and_inventory_actions_preserve_items() {
        let mut m = game(2);
        let (id, _) = m.join("tester", false).unwrap();
        let player = m.players.get_mut(&id).unwrap();
        player.phase = WebPhase::Free;
        player.pos = [0.0, 0.0, PAWN_HALF_HEIGHT];
        player.health = 40.0;
        player.inventory.add_item(WeaponKind::Bandage, 5, 0);
        assert!(m.fire(id, 1, [0.0, 0.0, 160.0], [1.0, 0.0, 0.0]).is_ok());
        assert_eq!(m.players[&id].health, 40.0);
        assert!(m.fire(id, 1, [0.0, 0.0, 160.0], [1.0, 0.0, 0.0]).is_err());
        for tick in 1..=36 { m.tick(tick as f32 * 0.1); }
        assert_eq!(m.players[&id].health, 55.0);
        assert_eq!(m.players[&id].inventory.slots[0].unwrap().loaded, 4);
        assert!(m.inventory_action(id, 1, Some(4)));
        assert_eq!(inventory_view(&m.players[&id]).selected, Some(4));
        assert!(m.inventory_action(id, 4, None));
        assert!(!m.inventory_action(id, 4, None));
        let dropped = m.items.iter().find(|item| item.asset == "Athena_Bandage").unwrap().id;
        m.interact(id, dropped).unwrap();
        assert_eq!(m.players[&id].inventory.slot().unwrap().loaded, 4);
        assert!(m.interact(id, dropped).is_err());
        assert!(!m.inventory_action(id, u32::MAX, Some(1)));
        assert!(!m.inventory_action(id, 1, Some(0)));
    }

    #[test]
    fn each_playlist_and_fill_setting_gets_its_own_queue() {
        use crate::gameplay::Difficulty;
        let key = |mode, fill, difficulty| queue_key("1.8.1", false, mode, fill, difficulty);
        assert_ne!(key(MatchMode::Solo, false, Difficulty::Normal), key(MatchMode::Duo, false, Difficulty::Normal));
        assert_ne!(key(MatchMode::Duo, false, Difficulty::Normal), key(MatchMode::Duo, true, Difficulty::Normal));
        assert_ne!(key(MatchMode::Duo, true, Difficulty::Normal), key(MatchMode::Squad, true, Difficulty::Normal));
        assert_eq!(key(MatchMode::Solo, false, Difficulty::Normal), key(MatchMode::Solo, true, Difficulty::Normal));
        assert_eq!(key(MatchMode::Solo, false, Difficulty::Easy), key(MatchMode::Solo, false, Difficulty::FncPro));
        let battle_royale = queue_key("28.01", false, MatchMode::Solo, false, Difficulty::Normal);
        let zero_build = queue_key("28.01", true, MatchMode::Solo, false, Difficulty::Normal);
        assert_ne!(key(MatchMode::Solo, false, Difficulty::Normal), battle_royale);
        assert_ne!(battle_royale, zero_build);
    }

    #[test]
    fn a_closed_round_keeps_its_players_when_the_queue_opens_a_fresh_round() {
        for build in ["1.8.1", "28.01"] {
            let shared: Shared = Default::default();
            let queue = queue_key(build, false, MatchMode::Solo, false, crate::gameplay::Difficulty::Normal);
            let mut old = game(0).with_rules(build, false);
            old.queue = queue.clone();
            let (original, _) = old.join("Original", false).unwrap();
            let now = old.bus.started_at + old.bus.drop_until + 1.0;
            let old_id = old.id.clone();
            shared.lock().unwrap().insert(old_id.clone(), old);

            let join = |name| join_shared_party(&shared, &queue, build, false, MatchMode::Solo, false, name, false, ActorCosmetics::default(), now, None).unwrap();
            let next = join("Next");
            let peer = join("Peer");
            assert_ne!(next.match_id, old_id);
            assert_eq!(peer.match_id, next.match_id);
            assert_eq!(with_match(&shared, &old_id, |m| m.player(original).unwrap().name.clone()).as_deref(), Some("Original"));
            assert_eq!(with_match(&shared, &next.match_id, |m| m.player(next.id).unwrap().name.clone()).as_deref(), Some("Next"));
        }
    }

    #[test]
    fn a_match_made_late_in_the_server_s_life_still_has_its_warmup() {
        let mut m = SharedMatch::new("late".into(), 0, crate::gameplay::Difficulty::Normal, 5, Box::new(Flat), bus(), Vec::new(), 600.0);
        m.tick(600.1);
        let (_, spawn) = m.join("alice", false).unwrap();
        assert_eq!(spawn, warmup_spawns()[0]);
        assert_eq!(m.players.values().next().unwrap().pose, 5);
        assert_eq!(m.bus_view().depart_at, (600.0 + WARMUP) as f64);
        assert!(!m.stale(600.5));
    }

    #[test]
    fn helios_warmup_keeps_distinct_actor_positions_as_humans_replace_bots() {
        let mut game = SharedMatch::for_release("28.01", false, 28, 0.0).unwrap();
        let (alice, spawn) = game.join("alice", false).unwrap();
        let ServerMessage::State { actors, .. } = game.snapshot_for(alice) else { panic!("state") };
        assert_eq!(actors.len(), 100);
        let unique: std::collections::HashSet<_> = actors.iter().map(|actor| actor.pos.map(f32::to_bits)).collect();
        assert_eq!(unique.len(), 100);
        let (bob, _) = game.join("bob", false).unwrap();
        let ServerMessage::State { actors: next, .. } = game.snapshot_for(bob) else { panic!("state") };
        assert_eq!(next.iter().filter(|a| a.kind == ActorKind::Bot).count(), 98);
        for actor in next.iter().filter(|actor| actor.id != bob) {
            assert_eq!(actors.iter().find(|old| old.id == actor.id).unwrap().pos, actor.pos);
        }
        game.leave(alice);
        assert_eq!(game.bot_slots(), 99);
        assert_eq!(game.join("charlie", false).unwrap().1, spawn);
        game.tick(game.bus.started_at);
        assert!(game.players.values().all(|p| p.phase == WebPhase::Bus));
        game.tick(game.bus.started_at + game.bus.drop_until + 1.0);
        let ServerMessage::State { actors, .. } = game.snapshot() else { panic!("state") };
        assert_eq!(actors.iter().filter(|a| a.kind == ActorKind::Bot).count(), 98);
    }

    #[test]
    fn bots_are_visible_on_spawn_island_then_board_the_bus() {
        let mut m = game(4);
        let (_, player_spawn) = m.join("alice", false).unwrap();
        let ServerMessage::State { actors, .. } = m.snapshot() else { panic!("state") };
        let bots: Vec<_> = actors.iter().filter(|actor| actor.kind == ActorKind::Bot).collect();
        assert_eq!(bots.len(), 4);
        assert!(bots.iter().all(|actor| warmup_spawns().contains(&actor.pos) && actor.pose == 0 && actor.health == 100.0));
        assert!(bots.iter().any(|actor| distance(actor.pos, player_spawn) < 1000.0));
        assert!(m.bots.bots.iter().all(|bot| bot.state == State::OnBus));
        m.join("bob", false).unwrap();
        let ServerMessage::State { actors, .. } = m.snapshot() else { panic!("state") };
        let occupied: std::collections::HashSet<_> = actors.iter().map(|actor| actor.pos.map(f32::to_bits)).collect();
        assert_eq!(occupied.len(), actors.len());
        m.tick(m.bus.started_at);
        let ServerMessage::State { actors, .. } = m.snapshot() else { panic!("state") };
        assert!(!actors.iter().any(|actor| actor.kind == ActorKind::Bot));
        m.tick(m.bus.started_at + m.bus.drop_until + 1.0);
        let ServerMessage::State { actors, .. } = m.snapshot() else { panic!("state") };
        assert!(actors.iter().any(|actor| actor.kind == ActorKind::Bot));
    }

    #[test]
    fn real_players_replace_bots_and_a_full_match_has_no_bots() {
        let mut m = game(99);
        let mut players = Vec::new();
        for index in 0..MAX_WEB_PLAYERS {
            players.push(m.join(&format!("player-{index}"), false).unwrap().0);
            assert!(m.players.len() + m.bots.bots.len() <= MAX_WEB_PLAYERS);
        }
        assert_eq!(m.players.len(), MAX_WEB_PLAYERS);
        assert!(m.bots.bots.is_empty());
        assert_eq!(m.join("overflow", false).unwrap_err(), "the match is full");
        m.leave(players[0]);
        assert_eq!(m.bots.bots.len(), 1);
        let ids: std::collections::HashSet<_> = m.bots.bots.iter().map(|bot| bot.id).collect();
        assert_eq!(ids.len(), m.bots.bots.len());
        m.join("replacement", false).unwrap();
        assert!(m.bots.bots.is_empty());
    }

    #[test]
    fn disconnects_after_departure_do_not_respawn_bots() {
        let mut m = game(99);
        let mut players = Vec::new();
        for _ in 0..MAX_WEB_PLAYERS {
            players.push(m.join("player", false).unwrap().0);
        }
        m.now = m.bus.started_at + 1.0;
        m.leave(players[0]);
        assert!(m.bots.bots.is_empty());
    }

    #[test]
    fn warmup_refills_bots_without_resetting_existing_bots() {
        let mut m = game(99);
        m.bots.mixed_difficulty = true;
        let tiers: Vec<_> = m.bots.bots.iter().map(|bot| (bot.id, m.bots.difficulty_for(bot.id))).collect();
        let ids: Vec<_> = (0..10).map(|_| m.join("player", false).unwrap().0).collect();
        m.bots.bots[0].health = 42.0;
        for id in ids {
            m.leave(id);
        }
        assert_eq!(m.bots.bots.len(), 99);
        assert_eq!(m.bots.bots[0].health, 42.0);
        let unique: std::collections::HashSet<_> = m.bots.bots.iter().map(|bot| bot.id).collect();
        assert_eq!(unique.len(), 99);
        assert!(m.bots.bots.iter().all(|bot| bot.id < WEB_ID_BASE));
        assert!(m.bots.mixed_difficulty);
        assert!(tiers.iter().all(|&(id, tier)| m.bots.difficulty_for(id) == tier));
        assert!(m.bots.bots.iter().all(|bot| bot.personality == bots::Personality::for_id(bot.id)));
    }

    #[test]
    fn warmup_players_join_at_lobby_then_transition_to_the_bus() {
        let mut m = game(2);
        let (first, first_spawn) = m.join("alice", false).unwrap();
        m.tick(8.0);
        let (second, second_spawn) = m.join("bob", false).unwrap();
        assert_eq!(first_spawn, warmup_spawns()[0]);
        assert_eq!(second_spawn, warmup_spawns()[1]);
        assert_eq!(m.player(first).unwrap().phase, WebPhase::Warmup);
        assert_eq!(m.player(second).unwrap().phase, WebPhase::Warmup);
        m.tick(WARMUP);
        assert_eq!(m.player(first).unwrap().phase, WebPhase::Bus);
        assert_eq!(m.player(second).unwrap().phase, WebPhase::Bus);
        assert_eq!(m.player(first).unwrap().pos, bus_player_at(&m.bus, WARMUP));
        assert_eq!(m.player(first).unwrap().pose, 0);
    }

    #[test]
    fn winterfest_two_players_board_the_same_bus_after_both_load() {
        use crate::native_2801_readiness::{Phase, SharedReady};
        use std::num::NonZeroU64;

        let ids = [1, 2].map(|n| NonZeroU64::new(n).unwrap());
        let generation = NonZeroU64::MIN;
        let mut room = SharedReady::new(&ids).unwrap();
        let mut game = SharedMatch::for_release("28.01", false, 2801, 0.0).unwrap();
        let players = ["Alpha", "Bravo"].map(|name| game.join(name, false).unwrap().0);
        assert_eq!((game.players(), game.bot_slots()), (2, 98));
        for id in ids {
            assert!(room.attach(id, generation));
            assert!(room.mark_ready(id, generation));
        }
        assert!(room.enter_starter_island());
        let departure = game.bus.started_at;
        let bot_positions = |game: &mut SharedMatch, player| {
            let ServerMessage::State { actors, .. } = game.snapshot_for(player) else { panic!("missing state") };
            let positions: std::collections::BTreeMap<_, _> = actors.into_iter()
                .filter(|actor| actor.kind == ActorKind::Bot && actor.alive)
                .map(|actor| (actor.id, actor.pos))
                .collect();
            assert_eq!(positions.len(), 98);
            positions
        };
        let initial = bot_positions(&mut game, players[0]);
        game.tick(1.0);
        let moved = bot_positions(&mut game, players[0]);
        assert_eq!(moved, bot_positions(&mut game, players[1]));
        assert!(moved.iter().any(|(id, pos)| distance(*pos, initial[id]) > 10.0));
        game.tick(departure - 0.1);
        for (account, player) in ids.into_iter().zip(players) {
            assert_eq!(game.player(player).unwrap().phase, WebPhase::Warmup);
            assert!(!room.start_bus());
            assert!(room.island_loaded(account, generation));
        }
        assert!(room.start_bus());
        assert_eq!(room.phase(), Phase::Bus);
        for now in [departure, departure + 1.0] {
            game.tick(now);
            for id in players {
                let player = game.player(id).unwrap();
                assert_eq!(player.phase, WebPhase::Bus);
                assert_eq!(player.pos, bus_player_at(&game.bus, now));
            }
        }
    }

    #[test]
    fn late_join_during_bus_receives_current_bus_position() {
        let mut m = game(0);
        m.tick(WARMUP + 5.0);
        let (id, spawn) = m.join("late", false).unwrap();
        assert_eq!(spawn, bus_player_at(&m.bus, WARMUP + 5.0));
        assert_eq!(m.player(id).unwrap().phase, WebPhase::Bus);
        assert_eq!(m.player(id).unwrap().pose, 0);
    }

    #[test]
    fn authenticated_cosmetics_follow_the_saved_account_loadout_and_grants() {
        let connection = rusqlite::Connection::open_in_memory().unwrap();
        connection.execute_batch("CREATE TABLE accounts (id INTEGER PRIMARY KEY, username TEXT NOT NULL);").unwrap();
        crate::cosmetics::migrate(&connection).unwrap();
        connection.execute("INSERT INTO accounts (id, username) VALUES (1, 'alice'), (2, 'bob')", []).unwrap();
        connection.execute(
            "INSERT INTO custom_cosmetics (id, owner_id, kind, base_template, name, source, status, created_at) VALUES (7, NULL, 'glider', 'AthenaGlider:Glider_Granted_Test', 'Granted Glider', 'admin', 'approved', 1)",
            [],
        ).unwrap();
        connection.execute("INSERT INTO custom_cosmetic_grants (cosmetic_id, account_id, granted_by, granted_at) VALUES (7, 1, 'admin', 1)", []).unwrap();
        connection.execute_batch(
            "INSERT INTO web_loadout (account_id, slot, template) VALUES
                (1, 'outfit', 'AthenaCharacter:CID_005_Athena_Commando_M_Default'),
                (1, 'pickaxe', 'AthenaPickaxe:DefaultPickaxe'),
                (1, 'glider', 'AthenaGlider:Glider_Granted_Test'),
                (2, 'glider', 'AthenaGlider:Glider_Granted_Test');
             INSERT INTO build_loadout (account_id, build, slot, template) VALUES
                (1, '28.01', 'glider', 'AthenaGlider:Glider_Granted_Test'),
                (2, '28.01', 'glider', 'AthenaGlider:Glider_Granted_Test');",
        ).unwrap();
        let db = std::sync::Arc::new(std::sync::Mutex::new(connection));
        let saved = actor_cosmetics(&db, 1, None);
        assert_eq!(saved.outfit.as_deref(), Some("AthenaCharacter:CID_005_Athena_Commando_M_Default"));
        assert_eq!(saved.pickaxe.as_deref(), Some("AthenaPickaxe:DefaultPickaxe"));
        assert_eq!(saved.glider.as_deref(), Some("AthenaGlider:Glider_Granted_Test"));
        assert_eq!(actor_cosmetics(&db, 2, None), ActorCosmetics::default(), "an ungranted saved cosmetic is ignored");
        assert_eq!(actor_cosmetics(&db, 1, Some("1.8.1")), ActorCosmetics::default());
        let scoped = actor_cosmetics(&db, 1, Some("28.01"));
        assert_eq!(scoped.glider, saved.glider);
        assert_eq!(scoped.outfit, None);
        assert_eq!(actor_cosmetics(&db, 2, Some("28.01")), ActorCosmetics::default());

        let mut m = game(0);
        let (id, _) = m.join_with_cosmetics("alice", false, saved).unwrap();
        let ServerMessage::State { actors, .. } = m.snapshot() else { panic!() };
        let actor = actors.iter().find(|actor| actor.id == id).unwrap();
        assert_eq!(actor.outfit.as_deref(), Some("AthenaCharacter:CID_005_Athena_Commando_M_Default"));
        assert_eq!(actor.pickaxe.as_deref(), Some("AthenaPickaxe:DefaultPickaxe"));
        assert_eq!(actor.glider.as_deref(), Some("AthenaGlider:Glider_Granted_Test"));
    }

    #[test]
    fn profile_owned_outfits_reach_online_snapshots_without_leaking_to_other_accounts() {
        let connection = rusqlite::Connection::open_in_memory().unwrap();
        connection.execute_batch("CREATE TABLE accounts (id INTEGER PRIMARY KEY, username TEXT NOT NULL);").unwrap();
        crate::cosmetics::migrate(&connection).unwrap();
        crate::player_settings::migrate(&connection).unwrap();
        connection.execute_batch(
            "CREATE TABLE mcp_profiles (account TEXT NOT NULL, profile_id TEXT NOT NULL, body TEXT NOT NULL, PRIMARY KEY (account, profile_id));
             INSERT INTO accounts (id, username) VALUES (10, 'alice'), (11, 'bob');
             INSERT INTO web_loadout (account_id, slot, template) VALUES
                (10, 'outfit', 'AthenaCharacter:CID_029_Athena_Commando_F_Halloween'),
                (11, 'outfit', 'AthenaCharacter:CID_029_Athena_Commando_F_Halloween');",
        ).unwrap();
        let template = "AthenaCharacter:CID_029_Athena_Commando_F_Halloween";
        let profile = serde_json::json!({ "items": { "owned-item": { "templateId": template, "quantity": 1, "attributes": {} } } });
        connection.execute(
            "INSERT INTO mcp_profiles (account, profile_id, body) VALUES (?1, 'athena', ?2)",
            rusqlite::params![crate::og::render_account_id(10), profile.to_string()],
        ).unwrap();
        let db = std::sync::Arc::new(std::sync::Mutex::new(connection));
        let saved = actor_cosmetics(&db, 10, None);
        assert_eq!(saved.outfit.as_deref(), Some(template));
        assert_eq!(actor_cosmetics(&db, 11, None), ActorCosmetics::default());
        let mut m = game(0);
        let (id, _) = m.join_with_cosmetics("alice", false, saved).unwrap();
        let ServerMessage::State { actors, .. } = m.snapshot() else { panic!() };
        assert_eq!(actors.iter().find(|actor| actor.id == id).unwrap().outfit.as_deref(), Some(template));
        db.lock().unwrap().execute("DELETE FROM mcp_profiles", []).unwrap();
        assert_eq!(actor_cosmetics(&db, 10, None), ActorCosmetics::default());
    }

    #[test]
    fn bot_usernames_and_skins_survive_warmup_player_replacements() {
        let mut m = game(99);
        m.join("alice", false).unwrap();
        let identities = |m: &SharedMatch| {
            let ServerMessage::State { actors, .. } = m.snapshot() else { panic!() };
            actors.into_iter().filter(|actor| actor.kind == ActorKind::Bot)
                .map(|actor| (actor.id, (actor.name, actor.outfit.unwrap()))).collect::<std::collections::BTreeMap<_, _>>()
        };
        let before = identities(&m);
        assert_eq!(before.len(), 99);
        assert_eq!(before.values().map(|(name, _)| name).collect::<std::collections::HashSet<_>>().len(), 99);
        assert_eq!(before.values().map(|(_, outfit)| outfit).collect::<std::collections::HashSet<_>>().len(), bots::identity::OUTFITS.len());
        let (bob, _) = m.join("bob", false).unwrap();
        assert_eq!(identities(&m).len(), 98);
        m.leave(bob);
        assert_eq!(identities(&m), before);
    }

    #[test]
    fn unequipped_players_keep_defaults_while_bots_have_stable_outfits() {
        let mut m = game(1);
        let (id, _) = m.join("alice", false).unwrap();
        for now in [0.0, WARMUP + m.bus.drop_until + 1.0] {
            m.tick(now);
            let ServerMessage::State { actors, .. } = m.snapshot() else { panic!() };
            assert!(actors.iter().any(|actor| actor.kind == ActorKind::Bot));
            for actor in actors.iter().filter(|actor| actor.id == id || actor.kind == ActorKind::Bot) {
                if actor.kind == ActorKind::Bot {
                    assert_eq!(actor.outfit.as_deref(), Some(bots::identity::outfit(actor.id)));
                    assert_eq!(actor.name, bots::bot_name(actor.id));
                } else {
                    assert!(actor.outfit.is_none());
                }
                assert_eq!((actor.pickaxe.as_ref(), actor.glider.as_ref()), (None, None));
            }
        }
    }

    #[test]
    fn held_actor_item_tracks_only_valid_server_inventory_selection() {
        let mut m = game(0);
        let cosmetics = ActorCosmetics { pickaxe: Some("AthenaPickaxe:HalloweenScythe".into()), ..ActorCosmetics::default() };
        let (id, _) = m.join_with_cosmetics("alice", false, cosmetics).unwrap();
        assert_eq!(m.select(id, 6), Err("invalid inventory slot".into()));
        assert_eq!(m.select(id, 2), Err("that inventory slot is empty".into()));
        assert_eq!(held_item(m.player(id).unwrap()).as_deref(), Some("AthenaPickaxe:HalloweenScythe"));
        assert_eq!(actor_held(&m, id).as_deref(), Some("AthenaPickaxe:HalloweenScythe"));

        m.players.get_mut(&id).unwrap().inventory.add_weapon(WeaponKind::AssaultRifle);
        assert_eq!(held_item(m.player(id).unwrap()).as_deref(), Some(WeaponKind::AssaultRifle.stats().asset));
        assert_eq!(actor_held(&m, id).as_deref(), Some(WeaponKind::AssaultRifle.stats().asset));
        m.select(id, 0).unwrap();
        assert_eq!(held_item(m.player(id).unwrap()).as_deref(), Some("AthenaPickaxe:HalloweenScythe"));
        assert_eq!(actor_held(&m, id).as_deref(), Some("AthenaPickaxe:HalloweenScythe"));
    }

    fn actor_held(m: &SharedMatch, id: u32) -> Option<String> {
        let ServerMessage::State { actors, .. } = m.snapshot() else { return None };
        actors.into_iter().find(|actor| actor.id == id).and_then(|actor| actor.held)
    }

    /// Player `id` standing at `x, y` on the flat ground, with a rifle.
    fn stand(m: &mut SharedMatch, id: u32, x: f32, y: f32) {
        let p = m.players.get_mut(&id).unwrap();
        p.pos = [x, y, PAWN_HALF_HEIGHT];
        p.phase = WebPhase::Free;
        p.inventory.add_weapon(WeaponKind::AssaultRifle);
        p.inventory.add_ammo(Ammo::Medium, 90);
    }

    fn eye(m: &SharedMatch, id: u32) -> [f32; 3] {
        m.players[&id].eye()
    }

    #[test]
    fn players_join_move_and_leave() {
        let mut m = game(3);
        let (a, spawn) = m.join("alice", false).unwrap();
        let (b, _) = m.join("bob", false).unwrap();
        assert!(a >= WEB_ID_BASE && b == a + 1);
        assert_eq!(spawn, warmup_spawns()[0]);
        m.players.get_mut(&a).unwrap().phase = WebPhase::Free;
        m.tick(0.1);
        assert!(m.moved(a, [spawn[0] + 1_000.0, spawn[1], spawn[2]], 10.0, 1).is_ok());
        assert!(m.moved(a, [f32::NAN, 0.0, 0.0], 0.0, 0).is_err());
        let ServerMessage::State { actors, players_left, .. } = m.snapshot() else { panic!() };
        assert_eq!(actors.iter().filter(|x| x.kind == ActorKind::Player).count(), 2);
        assert_eq!(players_left, 5);
        m.leave(b);
        assert_eq!(m.players(), 1);
    }

    #[test]
    fn stationary_dance_is_shared_and_moving_players_cannot_keep_dancing() {
        let mut m = game(0);
        let (id, _) = m.join("dancer", false).unwrap();
        stand(&mut m, id, 0.0, 0.0);
        m.players.get_mut(&id).unwrap().phase = WebPhase::Warmup;
        let spawn = m.players[&id].pos;
        assert!(m.moved(id, spawn, 0.0, DANCE_POSE).is_ok());
        let ServerMessage::State { actors, .. } = m.snapshot() else { panic!() };
        assert_eq!(actors.iter().find(|actor| actor.id == id).unwrap().pose, DANCE_POSE);
        let walking = [spawn[0] + 100.0, spawn[1], spawn[2]];
        assert!(m.moved(id, walking, 0.0, DANCE_POSE).is_ok());
        assert_ne!(m.players[&id].pose, DANCE_POSE);
        assert!(m.moved(id, walking, 0.0, 1).is_ok());
        assert_eq!(m.players[&id].pose, 1);
    }

    #[test]
    fn dance_expiry_is_authoritative_and_stale_moves_cannot_restart_it() {
        let mut m = game(0);
        let (id, _) = m.join("dancer", false).unwrap();
        stand(&mut m, id, 0.0, 0.0);
        m.players.get_mut(&id).unwrap().phase = WebPhase::Warmup;
        let spawn = m.players[&id].pos;
        assert!(m.emote(id, true));
        let start = m.players[&id].emote_started_at.unwrap();
        assert!(!m.emote(id, true));
        m.tick(start + DANCE_SECONDS + 0.01);
        assert_eq!(m.players[&id].pose, 0);
        assert!(m.players[&id].emote_started_at.is_none());
        assert!(m.moved(id, spawn, 0.0, DANCE_POSE).is_ok());
        assert_ne!(m.players[&id].pose, DANCE_POSE);
        assert!(m.emote(id, true));
        assert!(!m.players.get_mut(&id).unwrap().hurt_by(1.0));
        assert!(m.players[&id].emote_started_at.is_none());
        assert!(m.moved(id, spawn, 0.0, DANCE_POSE).is_ok());
        assert_ne!(m.players[&id].pose, DANCE_POSE);
        assert!(m.emote(id, true));
        assert!(m.emote(id, false));
        assert!(m.players[&id].emote_started_at.is_none());
        m.players.get_mut(&id).unwrap().phase = WebPhase::Bus;
        assert!(!m.emote(id, true));
    }

    #[test]
    fn action_frames_are_preserved_for_capable_clients_and_hidden_from_legacy_clients() {
        let mut m = game(0);
        let (id, _) = m.join("harvester", false).unwrap();
        stand(&mut m, id, 0.0, 0.0);
        m.players.get_mut(&id).unwrap().inventory.select(0);
        m.players.get_mut(&id).unwrap().phase = WebPhase::Warmup;
        let at = m.players[&id].pos;
        let harvest = HARVEST_POSE_FIRST..HARVEST_POSE_FIRST + HARVEST_POSE_FRAMES;
        let jump = JUMP_POSE_FIRST..JUMP_POSE_FIRST + 3 * JUMP_POSE_FRAMES;
        let moving_land = MOVING_LAND_POSE_FIRST..MOVING_LAND_POSE_FIRST + JUMP_POSE_FRAMES;
        let apex = JUMP_APEX_POSE_FIRST..JUMP_APEX_POSE_FIRST + JUMP_POSE_FRAMES;
        for frame in harvest.chain(jump).chain(moving_land).chain(apex) {
            m.moved(id, at, 0.0, frame).unwrap();
            let state = m.snapshot();
            let ServerMessage::State { actors: modern, .. } = animation_compatible(state.clone(), true) else { panic!() };
            let ServerMessage::State { actors: legacy, .. } = animation_compatible(state, false) else { panic!() };
            assert_eq!(modern.iter().find(|actor| actor.id == id).unwrap().pose, frame);
            assert_eq!(legacy.iter().find(|actor| actor.id == id).unwrap().pose, 0);
        }
        m.players.get_mut(&id).unwrap().inventory.add_weapon(WeaponKind::AssaultRifle);
        m.players.get_mut(&id).unwrap().inventory.select(1);
        m.moved(id, at, 0.0, HARVEST_POSE_FIRST).unwrap();
        assert_eq!(m.players[&id].pose, 0);
    }

    #[test]
    fn repeated_packets_cannot_multiply_the_movement_allowance() {
        let mut m = game(0);
        let (id, _) = m.join("walker", false).unwrap();
        stand(&mut m, id, 0.0, 0.0);
        let spawn = m.player(id).unwrap().pos;
        let first = [spawn[0] + 2000.0, spawn[1], spawn[2]];
        m.moved(id, first, 0.0, 1).unwrap();
        let second = [spawn[0] + 4000.0, spawn[1], spawn[2]];
        assert!(m.moved(id, second, 0.0, 1).is_err());
        assert_eq!(m.player(id).unwrap().pos, first);
        m.now += 0.25;
        m.moved(id, [first[0] + 1000.0, first[1], first[2]], 0.0, 1).unwrap();
    }

    #[test]
    fn rejected_bus_movement_cannot_commit_a_drop() {
        let mut game = game(0);
        let (player, _) = game.join("alice", false).unwrap();
        game.tick(game.bus.started_at + game.bus.drop_from + 0.1);
        let original = game.player(player).unwrap().pos;
        assert_eq!(game.player(player).unwrap().phase, WebPhase::Bus);
        let invalid = [original[0] + 100_000.0, original[1], original[2]];
        assert!(game.moved(player, invalid, 0.0, 2).is_err());
        assert_eq!(game.player(player).unwrap().phase, WebPhase::Bus);
        assert_eq!(game.player(player).unwrap().pos, original);
        assert!(!game.player(player).unwrap().initial_descent);
        assert!(game.moved(player, original, 0.0, 2).is_ok());
        assert_eq!(game.player(player).unwrap().phase, WebPhase::Free);
    }

    #[test]
    fn rejected_movement_cannot_change_the_view_used_for_aim_review() {
        let mut game = game(0);
        let (id, _) = game.join("walker", false).unwrap();
        stand(&mut game, id, 0.0, 0.0);
        game.now = 1.0;
        let pos = game.player(id).unwrap().pos;
        assert!(game.player(id).unwrap().aim.watch_due(game.now));
        let invalid = [f32::NAN, pos[1], pos[2]];
        assert!(game.moved_with_view(id, invalid, 90.0, 0.0, 1).is_err());
        let too_far = [pos[0] + MAX_STEP_PER_TICK + 1.0, pos[1], pos[2]];
        assert!(game.moved_with_view(id, too_far, 90.0, 0.0, 1).is_err());
        let nearby = [pos[0] + 1.0, pos[1], pos[2]];
        assert!(game.moved_with_view(id, nearby, 90.0, f32::NAN, 1).is_err());
        assert_eq!(game.player(id).unwrap().pos, pos);
        assert!(game.player(id).unwrap().aim.watch_due(game.now));
        game.moved_with_view(id, pos, 0.0, 0.0, 0).unwrap();
        if crate::moderation::enabled() {
            assert!(!game.player(id).unwrap().aim.watch_due(game.now));
        }
    }

    #[test]
    fn under_map_controls_require_admin_and_return_to_the_surface() {
        let mut m = game(0);
        let (admin, _) = m.join("admin", true).unwrap();
        let (user, _) = m.join("user", false).unwrap();
        stand(&mut m, admin, 0.0, 0.0);
        for command in ["undermap", "noclip", "surface", "players", "integrity", "mats"] {
            assert!(m.admin(user, command).is_err());
        }
        let (_, below) = m.admin(admin, "undermap").unwrap();
        let below = below.unwrap();
        assert!(m.player(admin).unwrap().cheats.noclip);
        assert!(below[2] < 0.0);
        m.now += 0.1;
        m.moved(admin, [below[0], below[1], below[2] - 100.0], 0.0, 0).unwrap();
        m.admin(admin, "surface").unwrap();
        assert!(!m.player(admin).unwrap().cheats.noclip);
        assert_eq!(m.player(admin).unwrap().pos[2], PAWN_HALF_HEIGHT);
        m.admin(admin, "mats").unwrap();
        assert_eq!(m.player(admin).unwrap().materials, [999; 3]);
        assert!(m.events_since(0).0.iter().any(|message| matches!(message, ServerMessage::Builds { materials_for, materials, .. } if *materials_for == admin && *materials == [999; 3])));
    }

    #[test]
    fn waiting_does_not_buy_a_teleport() {
        let mut m = game(0);
        let (a, spawn) = m.join("alice", false).unwrap();
        m.tick(5.0);
        assert_eq!(m.moved(a, [spawn[0] + 50_000.0, spawn[1], spawn[2]], 0.0, 0), Err("moved too far".into()));
        m.tick(5.1);
        assert_eq!(m.moved(a, [spawn[0] + 50_000.0, spawn[1], spawn[2]], 0.0, 0), Err("moved too far".into()), "a refused step does not save up allowance");
        assert_eq!(m.player(a).unwrap().pos, spawn);
    }

    #[test]
    fn a_full_match_turns_players_away_and_a_started_one_too() {
        let mut m = game(1);
        for i in 0..MAX_WEB_PLAYERS {
            m.join(&format!("p{i}"), false).unwrap();
        }
        assert_eq!(m.join("late", false), Err("the match is full".into()));
        let mut m = game(1);
        m.tick(WARMUP + bus().drop_until - 2.0);
        assert_eq!(m.join("late", false), Err(IN_PROGRESS.into()));
    }

    #[test]
    fn the_welcome_bus_follows_the_server_route() {
        let m = game(0);
        let bus = m.bus_view();
        assert_eq!(bus.depart_at, WARMUP as f64);
        assert_eq!(bus.at(bus.depart_at), [-50_000.0, 0.0, 20_000.0]);
        let mid = bus.at(bus.depart_at + 10.0);
        assert!((mid[0] - (-50_000.0 + 30_000.0)).abs() < 1.0, "{mid:?}");
        assert_eq!(bus.drop_until, (WARMUP + 30.0) as f64);
    }

    #[test]
    fn a_shot_hits_the_player_in_front_and_eliminates_them() {
        let mut m = game(0);
        let (a, _) = m.join("alice", false).unwrap();
        let (b, _) = m.join("bob", false).unwrap();
        let (c, _) = m.join("carol", false).unwrap();
        m.tick(WARMUP + 60.0);
        stand(&mut m, a, 0.0, 0.0);
        stand(&mut m, b, 1_000.0, 0.0);
        stand(&mut m, c, 0.0, 9_000.0);
        let mut kills = 0;
        let mut t = WARMUP + 60.0;
        for _ in 0..40 {
            t += 0.2;
            m.tick(t);
            let origin = eye(&m, a);
            if let Ok(Some(hit)) = m.fire(a, 1, origin, [1.0, 0.0, -0.02]) {
                assert_eq!(hit.target, b);
                assert!(hit.damage > 0.0);
                kills += hit.eliminated as u32;
            }
        }
        assert_eq!(kills, 1);
        assert!(!m.player(b).unwrap().alive);
        assert_eq!(m.player(a).unwrap().kills, 1);
        let (events, _) = m.events_since(0);
        assert!(events.contains(&ServerMessage::Eliminated { victim: b, by: Some(a), cause: Cause::Player }));
        assert!(events.iter().any(|e| matches!(e, ServerMessage::ItemsChanged { items } if items[0].kind == ItemKind::Pickup)), "the victim drops their gun");
    }

    #[test]
    fn shots_too_fast_from_elsewhere_or_without_ammo_are_refused() {
        let mut m = game(0);
        let (a, _) = m.join("alice", false).unwrap();
        let (far, _) = m.join("bob", false).unwrap();
        m.tick(WARMUP + 60.0);
        stand(&mut m, far, 0.0, 30_000.0);
        stand(&mut m, a, 0.0, 0.0);
        let origin = eye(&m, a);
        m.tick(WARMUP + 61.0);
        assert!(m.fire(a, 1, origin, [1.0, 0.0, 0.0]).is_ok());
        assert_eq!(m.fire(a, 1, origin, [1.0, 0.0, 0.0]), Err("not ready".into()), "the rifle fires 5.5 times a second");
        m.tick(WARMUP + 62.0);
        assert_eq!(m.fire(a, 1, [5_000.0, 0.0, 100.0], [1.0, 0.0, 0.0]), Err("the shot does not start at you".into()));
        assert!(m.fire(a, 1, origin, [0.0, 0.0, 0.0]).is_err());
        m.players.get_mut(&a).unwrap().inventory = Inventory::default();
        m.players.get_mut(&a).unwrap().inventory.add_weapon(WeaponKind::AssaultRifle);
        m.players.get_mut(&a).unwrap().inventory.slots[0].as_mut().unwrap().loaded = 0;
        assert_eq!(m.fire(a, 1, origin, [1.0, 0.0, 0.0]), Err("not ready".into()));
        let p = m.players.get_mut(&a).unwrap();
        p.pos[2] = 5_000.0;
        assert_eq!(m.fire(a, 0, [0.0, 0.0, 5_070.0], [1.0, 0.0, 0.0]), Err("not on the ground".into()));
    }

    #[test]
    fn chest_resources_fund_three_pieces_once_and_stay_isolated_per_player() {
        let mut m = game(0);
        let (alice, _) = m.join("alice", false).unwrap();
        let (bob, _) = m.join("bob", false).unwrap();
        assert_eq!(m.player(alice).unwrap().materials, [0; 3]);
        assert!(matches!(m.all_builds(alice), ServerMessage::Builds { materials, .. } if materials == [0; 3]));
        m.tick(WARMUP + 1.0);
        stand(&mut m, alice, 256.0, 0.0);
        stand(&mut m, bob, 1000.0, 0.0);
        assert_eq!(m.build_place(alice, [1, 0, 0], 1, 0, 0, 0), Err("not enough building material".into()));
        assert_eq!(m.interact(bob, 1), Err("too far away".into()));
        assert_eq!(m.player(bob).unwrap().materials, [0; 3]);
        m.interact(alice, 1).unwrap();
        let resources = m.player(alice).unwrap().materials;
        assert_eq!(resources.iter().sum::<u32>(), CHEST_MATERIAL_REWARD);
        assert_eq!(m.player(bob).unwrap().materials, [0; 3]);
        assert_eq!(m.interact(alice, 1), Err("nothing there".into()));
        stand(&mut m, bob, 100.0, 0.0);
        assert_eq!(m.interact(bob, 1), Err("nothing there".into()));
        assert_eq!(m.player(alice).unwrap().materials, resources);
        assert!(m.events_since(0).0.iter().any(|message| matches!(message, ServerMessage::Builds {materials_for, materials, ..} if *materials_for == alice && *materials == resources)));
        let material = resources.iter().position(|amount| *amount > 0).unwrap() as u8;
        for cell in [[1, 0, 0], [1, -1, 0], [0, 1, 0]] {
            m.build_place(alice, cell, 1, 0, material, 0).unwrap();
        }
        assert_eq!(m.player(alice).unwrap().materials, [0; 3]);
        assert_eq!(m.build_place(alice, [0, -1, 0], 1, 0, material, 0), Err("not enough building material".into()));
    }

    #[test]
    fn supported_gun_pickups_keep_their_identity_and_unsupported_items_are_preserved() {
        let mut simulation = game(0);
        let (id, _) = simulation.join("Collector", false).unwrap();
        stand(&mut simulation, id, 0.0, 0.0);
        for (index, weapon) in WeaponKind::GUNS.into_iter().enumerate() {
            let item_id = index as u32 + 1000;
            simulation.items.push(Item { id: item_id, kind: ItemKind::Pickup, pos: [0.0; 3], asset: weapon.stats().asset.into(), count: 12, opened: false });
            simulation.interact(id, item_id).unwrap();
            assert!(simulation.player(id).unwrap().inventory.slots.iter().flatten().any(|slot| slot.kind == weapon));
            assert!(!simulation.items.iter().any(|item| item.id == item_id));
        }
        let item = Item { id: 2000, kind: ItemKind::Pickup, pos: [0.0; 3], asset: "UnknownItem".into(), count: 1, opened: false };
        simulation.items.push(item.clone());
        let before = simulation.player(id).unwrap().inventory.clone();
        assert!(simulation.interact(id, item.id).is_err());
        assert!(simulation.items.contains(&item));
        assert_eq!(simulation.player(id).unwrap().inventory, before);
    }

    #[test]
    fn chest_resources_respect_the_cap_and_ammo_boxes_grant_no_materials() {
        let mut m = game(0);
        let (id, _) = m.join("player", false).unwrap();
        stand(&mut m, id, 0.0, 0.0);
        m.players.get_mut(&id).unwrap().materials = [MAX_MATERIALS - 4; 3];
        m.interact(id, 1).unwrap();
        let resources = m.player(id).unwrap().materials;
        assert_eq!(resources.iter().sum::<u32>(), (MAX_MATERIALS - 4) * 3 + 4);
        assert!(resources.iter().all(|amount| *amount <= MAX_MATERIALS));
        m.items.push(Item {id: 2, kind: ItemKind::AmmoBox, pos: [0.0; 3], asset: String::new(), count: 1, opened: false});
        m.interact(id, 2).unwrap();
        assert_eq!(m.player(id).unwrap().materials, resources);
    }

    #[test]
    fn free_building_requires_an_admin_switch_and_does_not_underflow_materials() {
        let mut m = game(0);
        let (admin, _) = m.join("admin", true).unwrap();
        let (user, _) = m.join("user", false).unwrap();
        m.tick(WARMUP + 1.0);
        stand(&mut m, admin, 256.0, 0.0);
        stand(&mut m, user, 256.0, 0.0);
        m.players.get_mut(&user).unwrap().cheats.ammo = true;
        assert_eq!(m.build_place(user, [1, 0, 0], 1, 0, 0, 0), Err("not enough building material".into()));
        m.admin(admin, "ammo").unwrap();
        m.build_place(admin, [1, 0, 0], 1, 0, 0, 0).unwrap();
        assert_eq!(m.player(admin).unwrap().materials, [0; 3]);
        m.admin(admin, "ammo").unwrap();
        assert_eq!(m.build_place(admin, [1, -1, 0], 1, 0, 0, 0), Err("not enough building material".into()));
    }

    #[test]
    fn a_chest_opens_once_for_someone_standing_by_it() {
        let mut m = game(0);
        let (a, _) = m.join("alice", false).unwrap();
        m.tick(WARMUP + 60.0);
        m.players.get_mut(&a).unwrap().pos = [3_000.0, 0.0, PAWN_HALF_HEIGHT];
        assert_eq!(m.interact(a, 1), Err("too far away".into()));
        m.players.get_mut(&a).unwrap().pos = [100.0, 0.0, PAWN_HALF_HEIGHT];
        let got = m.interact(a, 1).unwrap();
        assert!(!got.is_empty());
        assert!(m.player(a).unwrap().inventory.slots.iter().all(Option::is_none));
        assert_eq!(m.interact(a, 1), Err("nothing there".into()));
        let (events, _) = m.events_since(0);
        assert!(events.contains(&ServerMessage::ItemsChanged { items: vec![Item { opened: true, ..chest(1, [0.0, 0.0, 0.0]) }] }));
        let pickup = m.items.iter().find(|item| WeaponKind::from_asset(&item.asset).is_some_and(|kind| WeaponKind::GUNS.contains(&kind))).unwrap().clone();
        assert!(events.iter().any(|event| matches!(event, ServerMessage::ItemsChanged { items } if items.contains(&pickup))));
        m.interact(a, pickup.id).unwrap();
        let slot = m.player(a).unwrap().inventory.slot().unwrap();
        assert_eq!(slot.rarity, crate::weapons::rarity_from_asset(&pickup.asset));
        assert_eq!(m.player(a).unwrap().inventory.reserve(slot.stats().ammo.unwrap()), pickup.count);
        assert!(m.interact(a, pickup.id).is_err());
    }

    #[test]
    fn chest_opening_preserves_full_inventory_and_ground_loot_has_one_owner() {
        let mut simulation = game(0);
        let (alice, _) = simulation.join("Alice", false).unwrap();
        let (bob, _) = simulation.join("Bob", false).unwrap();
        stand(&mut simulation, alice, 0.0, 0.0);
        stand(&mut simulation, bob, 0.0, 0.0);
        for _ in 0..SLOTS {
            simulation.give_weapon(alice, WeaponKind::Pistol, 0);
        }
        let inventory = simulation.player(alice).unwrap().inventory.clone();
        simulation.interact(alice, 1).unwrap();
        assert_eq!(simulation.player(alice).unwrap().inventory, inventory);
        let pickup = simulation.items.iter().find(|item| WeaponKind::from_asset(&item.asset).is_some_and(|kind| WeaponKind::GUNS.contains(&kind))).unwrap().clone();
        simulation.interact(bob, pickup.id).unwrap();
        assert_eq!(simulation.player(alice).unwrap().inventory, inventory);
        assert_eq!(simulation.player(bob).unwrap().inventory.slot().unwrap().stats().asset, pickup.asset);
        assert!(simulation.interact(alice, pickup.id).is_err());
        assert_eq!(simulation.player(alice).unwrap().inventory, inventory);
    }

    #[test]
    fn only_an_admin_account_can_use_the_panel() {
        let mut m = game(4);
        let (a, _) = m.join("admin", true).unwrap();
        let (b, _) = m.join("player", false).unwrap();
        m.tick(WARMUP + 60.0);
        assert_eq!(m.admin(b, "god"), Err("not an admin account".into()));
        assert!(!m.player(b).unwrap().cheats.god);
        assert_eq!(m.admin(b, "aimbot"), Err("not an admin account".into()));
        assert!(!m.player(b).unwrap().cheats.aimbot);
        let (said, moved) = m.admin(a, "tp:1000,2000").unwrap();
        assert!(said.starts_with("Teleported"));
        assert_eq!(moved, Some([1_000.0, 2_000.0, PAWN_HALF_HEIGHT]));
        assert_eq!(m.player(a).unwrap().pos, [1_000.0, 2_000.0, PAWN_HALF_HEIGHT]);
        m.admin(a, "god").unwrap();
        assert!(!m.players.get_mut(&a).unwrap().hurt_by(500.0));
        m.admin(a, "aimbot").unwrap();
        assert!(m.player(a).unwrap().cheats.aimbot);
        m.admin(a, "give:shotgun").unwrap();
        assert!(m.player(a).unwrap().inventory.slots.iter().flatten().any(|s| s.kind == WeaponKind::Shotgun));
        m.admin(a, "give:medkit").unwrap();
        assert!(m.player(a).unwrap().inventory.slots.iter().flatten().any(|s| s.kind == WeaponKind::Medkit));
        assert!(m.admin(a, "tp:900000,0").is_err());
        m.admin(a, "win").unwrap();
        assert_eq!(m.bots.alive(), 0);
        m.leave(b);
        m.tick(WARMUP + 61.0);
        assert!(m.is_over());
    }

    #[test]
    fn the_storm_hurts_a_player_outside_it() {
        let mut m = game(3);
        let (a, _) = m.join("alice", false).unwrap();
        let start = m.storm.start_at;
        let z = m.storm.at(start).zone;
        let outside = [z.center.0 + z.radius + 5_000.0, z.center.1, 90.0];
        m.tick(start - 0.2);
        let player = m.players.get_mut(&a).unwrap();
        player.pos = outside;
        player.phase = WebPhase::Free;
        let mut t = start;
        while t < start + 3.05 {
            m.tick(t);
            t += 0.1;
        }
        let p = &m.players[&a];
        assert!(p.health < 100.0, "health {}", p.health);
    }

    #[test]
    fn an_empty_match_goes_stale_once_its_bus_has_gone() {
        let mut m = game(2);
        assert!(!m.stale(1.0));
        assert!(m.stale(WARMUP + 31.0));
        let (a, _) = m.join("alice", false).unwrap();
        assert!(!m.stale(WARMUP + 31.0));
        m.leave(a);
        assert!(m.stale(WARMUP + 31.0));
    }

    #[test]
    fn the_last_one_standing_wins() {
        let mut m = game(0);
        let (a, _) = m.join("alice", false).unwrap();
        let (b, _) = m.join("bob", false).unwrap();
        m.tick(WARMUP + 1.0);
        assert!(!m.is_over());
        m.eliminate_player(b, None, Cause::Storm);
        m.tick(WARMUP + 1.1);
        assert!(m.is_over());
        let (events, _) = m.events_since(0);
        assert!(events.contains(&ServerMessage::Eliminated { victim: b, by: None, cause: Cause::Storm }));
        assert!(events.contains(&ServerMessage::End { winner: Some(a), winner_team: Some(a) }));
        assert_eq!(m.join("late", false), Err(IN_PROGRESS.into()));
    }

    #[test]
    fn fill_assigns_duo_and_squad_players_into_capacity_limited_teams() {
        let mut duos = game(0).with_playlist(MatchMode::Duo, true);
        let (a, _) = duos.join("a", false).unwrap();
        let (b, _) = duos.join("b", false).unwrap();
        let (c, _) = duos.join("c", false).unwrap();
        assert_eq!(duos.player(a).unwrap().team, duos.player(b).unwrap().team);
        assert_ne!(duos.player(a).unwrap().team, duos.player(c).unwrap().team);
        assert_eq!(duos.players_left(), 2);

        let mut squads = game(0).with_playlist(MatchMode::Squad, true);
        let ids: Vec<u32> = (0..5).map(|n| squads.join(&format!("p{n}"), false).unwrap().0).collect();
        let first = squads.player(ids[0]).unwrap().team;
        assert!(ids[..4].iter().all(|id| squads.player(*id).unwrap().team == first));
        assert_ne!(squads.player(ids[4]).unwrap().team, first);
        assert_eq!(squads.players_left(), 2);
    }

    #[test]
    fn squad_fill_assigns_existing_bots_without_exceeding_one_hundred_actors() {
        let mut match_state = game(99).with_playlist(MatchMode::Squad, true);
        let (first, _) = match_state.join("first", false).unwrap();
        let team = match_state.player(first).unwrap().team;
        assert_eq!(match_state.bots.bots.len() + match_state.players.len(), 100);
        assert_eq!(match_state.bots.bots.iter().filter(|bot| bot.team == Some(team)).count(), 3);
        assert!(match_state.bots.bots.iter().filter(|bot| bot.team == Some(team))
            .all(|bot| match_state.bots.is_teammate_of_player(bot, first)));

        let (second, _) = match_state.join("second", false).unwrap();
        assert_eq!(match_state.player(second).unwrap().team, team);
        assert_eq!(match_state.bots.bots.len() + match_state.players.len(), 100);
        assert_eq!(match_state.bots.bots.iter().filter(|bot| bot.team == Some(team)).count(), 2);

        match_state.leave(second);
        assert_eq!(match_state.bots.bots.len() + match_state.players.len(), 100);
        assert_eq!(match_state.bots.bots.iter().filter(|bot| bot.team == Some(team)).count(), 3);
    }

    #[test]
    fn no_fill_keeps_each_duo_or_squad_player_on_a_separate_team() {
        let mut m = game(0).with_playlist(MatchMode::Squad, false);
        let (a, _) = m.join("a", false).unwrap();
        let (b, _) = m.join("b", false).unwrap();
        assert_ne!(m.player(a).unwrap().team, m.player(b).unwrap().team);
    }

    #[test]
    fn verified_parties_share_teams_and_reserve_their_remaining_places() {
        for fill in [false, true] {
            let mut m = game(0).with_playlist(MatchMode::Duo, fill);
            let group = crate::webparties::Group { id: "party-a".into(), size: 2, mode: MatchMode::Duo, fill, build: "1.8.1".into(), zero_build: false };
            let a = m.join_party("leader", false, ActorCosmetics::default(), Some(&group)).unwrap().0;
            let stranger = m.join("stranger", false).unwrap().0;
            assert_ne!(m.players[&a].team, m.players[&stranger].team);
            let b = m.join_party("guest", false, ActorCosmetics::default(), Some(&group)).unwrap().0;
            assert_eq!(m.players[&a].team, m.players[&b].team);
            assert!(m.join_party("extra", false, ActorCosmetics::default(), Some(&group)).is_err());
            let wrong = crate::webparties::Group { mode: MatchMode::Squad, ..group };
            assert!(m.join_party("wrong", false, ActorCosmetics::default(), Some(&wrong)).is_err());
        }
    }

    #[test]
    fn creator_emote_expires_on_the_server_and_can_be_replayed_or_stopped() {
        let mut m = game(0);
        let id = m.join("hopper", false).unwrap().0;
        stand(&mut m, id, 0.0, 0.0);
        m.players.get_mut(&id).unwrap().phase = WebPhase::Warmup;
        assert!(m.play_emote(id, crate::protocol::HOPPINDIH_POSE));
        let start = m.players[&id].emote_started_at.unwrap();
        m.tick(start + crate::protocol::HOPPINDIH_SECONDS - 0.01);
        assert_eq!(m.players[&id].pose, crate::protocol::HOPPINDIH_POSE);
        m.tick(start + crate::protocol::HOPPINDIH_SECONDS + 0.01);
        assert!(m.players[&id].emote_started_at.is_none());
        assert!(m.play_emote(id, crate::protocol::HOPPINDIH_POSE));
        assert!(m.emote(id, false));
        assert!(m.players[&id].emote_started_at.is_none());
    }

    #[test]
    fn pony_expiry_and_interruption_are_server_authoritative() {
        let mut m = game(0);
        let id = m.join("rider", false).unwrap().0;
        stand(&mut m, id, 0.0, 0.0);
        m.players.get_mut(&id).unwrap().phase = WebPhase::Warmup;
        assert!(!m.play_emote(id, 255));
        assert!(m.play_emote(id, crate::protocol::PONY_POSE));
        let start = m.players[&id].emote_started_at.unwrap();
        assert!(!m.emote(id, true));
        m.tick(start + crate::protocol::PONY_SECONDS - 0.01);
        assert_eq!(m.players[&id].pose, crate::protocol::PONY_POSE);
        m.tick(start + crate::protocol::PONY_SECONDS + 0.01);
        assert!(m.players[&id].emote_started_at.is_none());
        assert!(m.play_emote(id, crate::protocol::PONY_POSE));
        m.players.get_mut(&id).unwrap().hurt_by(1.0);
        assert!(m.players[&id].emote_started_at.is_none());
        assert!(m.play_emote(id, crate::protocol::PONY_POSE));
        assert!(m.emote(id, false));
        assert!(m.players[&id].emote_started_at.is_none());
    }

    #[test]
    fn filled_duo_wins_as_a_team_and_cannot_damage_its_teammate() {
        let mut m = game(0).with_playlist(MatchMode::Duo, true);
        let (a, _) = m.join("alice", false).unwrap();
        let (b, _) = m.join("bob", false).unwrap();
        let (c, _) = m.join("casey", false).unwrap();
        m.tick(WARMUP + 1.0);
        stand(&mut m, a, 0.0, 0.0);
        stand(&mut m, b, 1_000.0, 0.0);
        stand(&mut m, c, 1_000.0, 8_000.0);
        m.players.get_mut(&a).unwrap().inventory.cooldown = 0.0;
        assert!(m.fire(a, 1, eye(&m, a), [1.0, 0.0, -0.02]).unwrap().is_none());
        assert_eq!(m.player(b).unwrap().health, 100.0);

        m.eliminate_player(b, None, Cause::Storm);
        m.eliminate_player(c, None, Cause::Storm);
        m.check_end(WARMUP + 1.1);
        assert!(m.is_over());
        let (events, _) = m.events_since(0);
        assert!(events.contains(&ServerMessage::End { winner: Some(a), winner_team: Some(m.player(a).unwrap().team) }));
    }

    #[test]
    fn enemies_who_keep_teaming_after_a_warning_are_removed_and_those_who_split_up_are_not() {
        for split in [false, true] {
            let mut m = game(0);
            let (a, _) = m.join("alice", false).unwrap();
            let (b, _) = m.join("bob", false).unwrap();
            let (c, _) = m.join("casey", false).unwrap();
            let (d, _) = m.join("dana", false).unwrap();
            m.tick(WARMUP + 1.0);
            stand(&mut m, a, 0.0, 0.0);
            stand(&mut m, b, 500.0, 0.0);
            stand(&mut m, c, 1_000.0, 20_000.0);
            stand(&mut m, d, -1_000.0, -20_000.0);
            // The tick has just run the once-a-second check.
            let start = m.now + 1.0;
            for victim in [c, d] {
                let team = m.players[&victim].team;
                for attacker in [a, b] {
                    m.integrity.damage(start, attacker, victim, team);
                }
            }
            for second in 0..=30 {
                m.check_integrity(start + second as f32);
            }
            assert_eq!(m.notices_for(a), (vec![TEAMING_WARNING.to_string()], None), "warned once, not yet removed");
            assert_eq!(m.notices_for(b).0.len(), 1);
            assert!(m.notices_for(c).0.is_empty(), "the players they hunted are not warned");
            if split {
                stand(&mut m, b, 5_000.0, 0.0);
            }
            for second in 31..=55 {
                m.check_integrity(start + second as f32);
            }
            for id in [a, b] {
                assert_eq!(m.notices_for(id).1.as_deref(), (!split).then_some(TEAMING_REMOVED), "split up: {split}");
            }
            assert!(m.notices_for(c).1.is_none() && m.notices_for(d).1.is_none());
        }
    }

    #[test]
    fn the_island_lists_chests_and_ammo_boxes_on_the_land() {
        let items = map_items(7);
        assert!(items.iter().filter(|i| i.kind == ItemKind::Chest).count() > 199, "building chests appear at every place the building is used");
        assert!(items.iter().any(|i| i.kind == ItemKind::AmmoBox));
        assert!(items.iter().filter(|item| item.kind == ItemKind::Pickup).count() > 500);
        assert!(items.iter().filter(|item| item.kind == ItemKind::Pickup).all(|item| WeaponKind::from_asset(&item.asset).is_some()));
        assert!(items.iter().any(|item| item.kind == ItemKind::Pickup && item.pos == [-32740.0, 2596.0, 1180.0]));
        assert_eq!(items, map_items(7));
        assert_ne!(items, map_items(8));
        let mut ids: Vec<u32> = items.iter().map(|i| i.id).collect();
        ids.sort();
        ids.dedup();
        assert_eq!(ids.len(), items.len());
        let Some(map) = crate::gameserver::island_map() else { return };
        let on_land = items.iter().filter(|i| map.ground_z(i.pos[0], i.pos[1]).is_some_and(|g| (i.pos[2] - g).abs() < 3_000.0)).count();
        assert!(on_land * 10 >= items.len() * 9, "{on_land} of {} items lie on the island", items.len());
    }

    #[test]
    fn building_shots_use_the_owned_weapon_damage_instead_of_the_client_hint() {
        for weapon in [WeaponKind::Pickaxe, WeaponKind::AssaultRifle, WeaponKind::Shotgun, WeaponKind::Pistol] {
            let mut m = game(0);
            let (alice, _) = m.join("alice", false).unwrap();
            let (bob, _) = m.join("bob", false).unwrap();
            m.tick(WARMUP + 1.0);
            for id in [alice, bob] {
                m.players.get_mut(&id).unwrap().pos = [500.0, 100.0, PAWN_HALF_HEIGHT];
            }
            m.players.get_mut(&alice).unwrap().materials = [MAX_MATERIALS; 3];
            m.build_place(alice, [1, 0, 0], 1, 0, 0, 0).unwrap();
            if weapon != WeaponKind::Pickaxe {
                m.give_weapon(bob, weapon, 0);
            }
            m.players.get_mut(&bob).unwrap().inventory.tick(1.0);
            m.build_damage(bob, 1, 90.0).unwrap();
            let expected = if weapon == WeaponKind::Pickaxe { 50.0 } else { weapon.stats().damage };
            assert_eq!(m.builds.values().next().unwrap().health, 150.0 - expected, "{weapon:?}");
            if weapon != WeaponKind::Pickaxe {
                assert_eq!(m.players[&bob].inventory.slot().unwrap().loaded, weapon.stats().magazine - 1);
            }
        }
    }

    #[test]
    fn building_shots_obey_weapon_range_and_rifle_falloff() {
        let mut m = game(0);
        let (alice, _) = m.join("alice", false).unwrap();
        let (bob, _) = m.join("bob", false).unwrap();
        m.tick(WARMUP + 1.0);
        m.players.get_mut(&alice).unwrap().pos = [256.0, 256.0, PAWN_HALF_HEIGHT];
        m.players.get_mut(&bob).unwrap().pos = [251.0, 256.0, PAWN_HALF_HEIGHT];
        m.players.get_mut(&alice).unwrap().materials = [MAX_MATERIALS; 3];
        m.build_place(alice, [0, 0, 0], 0, 0, 0, 0).unwrap();
        assert_eq!(m.build_damage(bob, 1, 20.0), Err("building piece is too far away".into()));
        assert_eq!(m.builds.values().next().unwrap().health, 150.0);
        m.players.get_mut(&bob).unwrap().pos = [-5500.0, 256.0, PAWN_HALF_HEIGHT];
        m.give_weapon(bob, WeaponKind::AssaultRifle, 0);
        m.players.get_mut(&bob).unwrap().inventory.tick(1.0);
        m.build_damage(bob, 1, 1.0).unwrap();
        let expected = WeaponKind::AssaultRifle.stats().damage_at(6012.0);
        assert!((m.builds.values().next().unwrap().health - (150.0 - expected)).abs() < 0.001);
        m.players.get_mut(&bob).unwrap().pos[0] = -30_000.0;
        m.players.get_mut(&bob).unwrap().inventory.tick(1.0);
        assert_eq!(m.build_damage(bob, 1, 32.0), Err("building piece is too far away".into()));
        assert_eq!(m.players[&bob].inventory.slot().unwrap().loaded, 29);
    }

    #[test]
    fn building_shots_spend_ammo_and_share_the_weapon_cooldown() {
        let mut m = game(0);
        let (alice, _) = m.join("alice", false).unwrap();
        let (bob, _) = m.join("bob", false).unwrap();
        m.tick(WARMUP + 1.0);
        for id in [alice, bob] {
            m.players.get_mut(&id).unwrap().pos = [500.0, 100.0, PAWN_HALF_HEIGHT];
        }
        m.players.get_mut(&alice).unwrap().materials = [MAX_MATERIALS; 3];
        m.build_place(alice, [1, 0, 0], 1, 0, 0, 0).unwrap();
        m.give_weapon(bob, WeaponKind::AssaultRifle, 0);
        m.players.get_mut(&bob).unwrap().inventory.tick(1.0);
        m.build_damage(bob, 1, 1.0).unwrap();
        assert_eq!(m.players[&bob].inventory.slot().unwrap().loaded, 29);
        assert_eq!(m.builds.values().next().unwrap().health, 118.0);
        assert_eq!(m.build_damage(bob, 1, 50.0), Err("not ready".into()));
        assert_eq!(m.builds.values().next().unwrap().health, 118.0);
        assert_eq!(m.fire(bob, 1, m.players[&bob].eye(), [1.0, 0.0, 0.0]), Err("not ready".into()));
        let inventory = &mut m.players.get_mut(&bob).unwrap().inventory;
        inventory.tick(1.0);
        inventory.slots[0].as_mut().unwrap().loaded = 0;
        assert_eq!(m.build_damage(bob, 1, 32.0), Err("not ready".into()));
        assert_eq!(m.builds.values().next().unwrap().health, 118.0);
    }

    #[test]
    fn shots_respect_built_cover_and_pass_through_an_edited_window() {
        let mut m = game(0);
        let (alice, _) = m.join("alice", false).unwrap();
        let (bob, _) = m.join("bob", false).unwrap();
        m.tick(WARMUP + 1.0);
        m.players.get_mut(&alice).unwrap().pos = [100.0, 256.0, PAWN_HALF_HEIGHT];
        m.players.get_mut(&bob).unwrap().pos = [800.0, 256.0, PAWN_HALF_HEIGHT];
        m.players.get_mut(&alice).unwrap().materials = [MAX_MATERIALS; 3];
        m.build_place(alice, [0, 0, 0], 0, 0, 0, 0).unwrap();
        m.give_weapon(alice, WeaponKind::AssaultRifle, 0);
        m.players.get_mut(&alice).unwrap().inventory.tick(1.0);
        let eye = m.players[&alice].eye();
        assert_eq!(m.fire(alice, 1, eye, [1.0, 0.0, 0.0]), Ok(None));
        assert_eq!(m.players[&bob].health, MAX_HEALTH);
        assert_eq!(m.builds.values().next().unwrap().health, 118.0);
        assert_eq!(m.players[&alice].inventory.slot().unwrap().loaded, 29);
        m.build_edit(alice, 1, 1 << 4).unwrap();
        m.players.get_mut(&alice).unwrap().inventory.tick(1.0);
        let hit = m.fire(alice, 1, eye, [1.0, 0.0, 0.0]).unwrap().unwrap();
        assert_eq!((hit.target, hit.damage), (bob, 32.0));
        assert_eq!(m.players[&bob].health, MAX_HEALTH - 32.0);
        assert_eq!(m.builds.values().next().unwrap().health, 118.0);
    }

    fn cover_fixture(difficulty: crate::gameplay::Difficulty) -> (SharedMatch, u32, u32) {
        let mut m = game(1);
        m.bots.difficulty = difficulty;
        m.bots.mixed_difficulty = false;
        m.bots.still = true;
        let (alice, _) = m.join("alice", false).unwrap();
        m.tick(WARMUP + 1.0);
        m.players.get_mut(&alice).unwrap().pos = [100.0, 256.0, PAWN_HALF_HEIGHT];
        m.players.get_mut(&alice).unwrap().phase = WebPhase::Free;
        let bot = &mut m.bots.bots[0];
        bot.pos = (800.0, 256.0, 0.0);
        bot.health = 100.0;
        bot.shield = 0.0;
        bot.state = State::Roaming;
        bot.materials = [100, 0, 0];
        let id = bot.id;
        (m, alice, id)
    }

    #[test]
    fn hurt_bots_build_cover_after_their_difficulty_reaction_and_spend_wood_once() {
        use crate::gameplay::Difficulty;
        for difficulty in [Difficulty::Easy, Difficulty::Normal, Difficulty::NormalPro, Difficulty::Hard, Difficulty::FncPro] {
            let (mut m, alice, bot) = cover_fixture(difficulty);
            m.give_weapon(alice, WeaponKind::AssaultRifle, 0);
            m.players.get_mut(&alice).unwrap().inventory.tick(1.0);
            let shot = m.fire(alice, 1, m.players[&alice].eye(), [1.0, 0.0, 0.0]).unwrap().unwrap();
            assert_eq!(shot.target, bot);
            assert!(m.builds.is_empty());
            let ready = m.now + bots::reaction(difficulty);
            m.tick(ready - 0.01);
            assert!(m.builds.is_empty(), "{difficulty:?} built before reacting");
            m.tick(ready + 0.01);
            let wall = m.builds.values().next().unwrap();
            assert_eq!((wall.owner, wall.piece, wall.health), (bot, 0, 150.0));
            assert_eq!(m.bots.get(bot).unwrap().materials[0], 90);
            let health = m.bots.get(bot).unwrap().health;
            m.players.get_mut(&alice).unwrap().inventory.tick(1.0);
            assert!(m.fire(alice, 1, m.players[&alice].eye(), [1.0, 0.0, 0.0]).unwrap().is_none());
            assert_eq!(m.bots.get(bot).unwrap().health, health);
            assert_eq!(m.builds.values().find(|piece| piece.piece == 0).unwrap().health, 118.0);
            assert_eq!(m.builds.values().find(|piece| piece.piece == 0).unwrap().edit_mask, 0);
            let peek_delay = (bots::reaction(difficulty) * 0.4).clamp(0.12, 0.7);
            m.tick(ready + 0.01 + peek_delay + 0.01);
            let mask = (1 << 3) | (1 << 4) | (1 << 5);
            assert_eq!(m.builds.values().find(|piece| piece.piece == 0).unwrap().edit_mask, mask, "{difficulty:?}");
            m.tick(ready + 2.0);
            assert!(!m.builds.is_empty());
            assert!(m.bots.get(bot).unwrap().materials[0] <= 90);
        }
    }

    #[test]
    fn online_bots_edit_a_window_to_fight_through_cover() {
        use crate::gameplay::Difficulty;
        let (mut m, alice, bot) = cover_fixture(Difficulty::Hard);
        m.give_weapon(alice, WeaponKind::AssaultRifle, 0);
        m.players.get_mut(&alice).unwrap().inventory.tick(1.0);
        m.fire(alice, 1, m.players[&alice].eye(), [1.0, 0.0, 0.0]).unwrap().unwrap();
        let ready = m.now + bots::reaction(Difficulty::Hard);
        m.tick(ready + 0.01);
        let wall = m.builds.values().find(|piece| piece.piece == 0).unwrap().clone();
        assert_eq!((wall.owner, wall.piece, wall.edit_mask), (bot, 0, 0));
        let health = m.bots.get(bot).unwrap().health;
        m.players.get_mut(&alice).unwrap().inventory.tick(1.0);
        assert!(m.fire(alice, 1, m.players[&alice].eye(), [1.0, 0.0, 0.0]).unwrap().is_none());
        assert_eq!(m.bots.get(bot).unwrap().health, health);
        let peek_delay = (bots::reaction(Difficulty::Hard) * 0.4).clamp(0.12, 0.7);
        let edit_at = ready + 0.01 + peek_delay + 0.01;
        m.tick(edit_at);
        let mask = (1 << 3) | (1 << 4) | (1 << 5);
        assert_eq!(m.builds.values().find(|piece| piece.id == wall.id).unwrap().edit_mask, mask);
        assert!(m.bot_builders.get(&bot).and_then(|builder| builder.pending_edit).is_some());
        m.players.get_mut(&alice).unwrap().inventory.tick(1.0);
        let hit = m.fire(alice, 1, m.players[&alice].eye(), [1.0, 0.0, 0.0]).unwrap().unwrap();
        assert_eq!(hit.target, bot);
        assert!(m.bots.get(bot).unwrap().health < health);
        m.bots.bots.iter_mut().find(|body| body.id == bot).unwrap().materials = [0, 0, 0];
        if let Some(builder) = m.bot_builders.get_mut(&bot) {
            builder.threat = None;
        }
        m.tick(edit_at + peek_delay + 0.01);
        assert_eq!(m.builds.values().find(|piece| piece.id == wall.id).unwrap().edit_mask, 0);
        m.tick(edit_at + peek_delay * 2.0 + 0.02);
        assert_eq!(m.builds.values().find(|piece| piece.id == wall.id).unwrap().edit_mask, mask);
    }

    #[test]
    fn bot_cover_rejects_airborne_bodies_occupied_walls_and_empty_materials() {
        use crate::gameplay::Difficulty;
        for invalid in ["airborne", "occupied", "empty", "nearby", "departed"] {
            let (mut m, alice, bot) = cover_fixture(Difficulty::Normal);
            m.queue_bot_cover(bot, alice);
            match invalid {
                "airborne" => m.bots.bots[0].state = State::Gliding,
                "occupied" => {
                    m.players.get_mut(&alice).unwrap().materials = [MAX_MATERIALS; 3];
                    m.build_place(alice, [0, 0, 0], 0, 0, 0, 0).unwrap();
                },
                "empty" => m.bots.bots[0].materials[0] = 9,
                "nearby" => m.bots.bots[0].pos.0 = 530.0,
                "departed" => m.players.get_mut(&alice).unwrap().alive = false,
                _ => unreachable!(),
            }
            let wood = m.bots.get(bot).unwrap().materials[0];
            let count = m.builds.len();
            m.now += 1.0;
            m.tick_bot_cover();
            assert_eq!(m.builds.len(), count, "placed invalid cover: {invalid}");
            assert_eq!(m.bots.get(bot).unwrap().materials[0], wood);
        }
    }

    #[test]
    fn bot_cover_keeps_its_reaction_deadline_and_obeys_cooldown_and_expiry() {
        let (mut m, alice, bot) = cover_fixture(crate::gameplay::Difficulty::Normal);
        m.queue_bot_cover(bot, alice);
        let ready = m.bot_builders[&bot].threat.unwrap().1;
        m.now += 0.3;
        m.queue_bot_cover(bot, alice);
        assert_eq!(m.bot_builders[&bot].threat.unwrap().1, ready);
        m.now = ready;
        m.tick_bot_cover();
        assert_eq!(m.builds.len(), 1);
        m.builds.clear();
        m.queue_bot_cover(bot, alice);
        let next = m.bot_builders[&bot].next_build;
        m.now = next - 0.01;
        m.tick_bot_cover();
        assert!(m.builds.is_empty());
        m.now = next;
        m.tick_bot_cover();
        assert_eq!(m.builds.len(), 1);
        assert_eq!(m.bots.get(bot).unwrap().materials[0], 80);
        m.builds.clear();
        m.queue_bot_cover(bot, alice);
        m.now += 10.0;
        m.tick_bot_cover();
        assert!(m.builds.is_empty());
        assert_eq!(m.bots.get(bot).unwrap().materials[0], 80);
    }

    #[test]
    fn bots_respect_walls_and_detour_around_them() {
        let mut m = game(1);
        let (alice, _) = m.join("alice", false).unwrap();
        m.tick(WARMUP + 1.0);
        m.players.get_mut(&alice).unwrap().pos = [100.0, 256.0, PAWN_HALF_HEIGHT];
        m.players.get_mut(&alice).unwrap().materials = [MAX_MATERIALS; 3];
        m.build_place(alice, [0, 0, 0], 0, 0, 0, 0).unwrap();
        let ground = BuiltGround { ground: m.ground.as_ref(), pieces: &m.builds, world: m.props.as_ref() };
        assert!(!ground.can_walk((400.0, 256.0, 0.0), (625.0, 256.0, 0.0)));
        assert!(!ground.line_of_sight((100.0, 256.0, 70.0), (800.0, 256.0, 70.0)));
        let bot = &mut m.bots.bots[0];
        bot.pos = (400.0, 256.0, 0.0);
        bot.dest = (1200.0, 256.0);
        bot.state = State::Roaming;
        for step in 0..30 {
            let before = m.bots.bots[0].pos;
            m.bots.tick(WARMUP + 2.0 + step as f32 * 0.1, 0.1, &m.bus, &ground, &[], None);
            let after = m.bots.bots[0].pos;
            assert!(ground.can_walk(before, after), "bot crossed a solid wall: {before:?} -> {after:?}");
        }
        assert!(m.bots.bots[0].pos.0 > 600.0, "bot did not get around the wall: {:?}", m.bots.bots[0].pos);
        m.build_edit(alice, 1, 1 << 4).unwrap();
        let ground = BuiltGround { ground: m.ground.as_ref(), pieces: &m.builds, world: m.props.as_ref() };
        assert!(ground.line_of_sight((100.0, 256.0, 160.0), (800.0, 256.0, 160.0)));
        assert!(!ground.can_walk((400.0, 256.0, 0.0), (625.0, 256.0, 0.0)), "bots cannot walk through a window");
        m.build_edit(alice, 1, (1 << 1) | (1 << 4)).unwrap();
        let ground = BuiltGround { ground: m.ground.as_ref(), pieces: &m.builds, world: m.props.as_ref() };
        assert!(ground.can_walk((400.0, 256.0, 0.0), (625.0, 256.0, 0.0)));
        assert!(ground.line_of_sight((100.0, 256.0, 70.0), (800.0, 256.0, 70.0)));
    }

    #[test]
    fn bots_climb_ramps_and_stay_on_connected_upper_floors() {
        let mut m = game(1);
        let (alice, _) = m.join("alice", false).unwrap();
        m.tick(WARMUP + 1.0);
        m.players.get_mut(&alice).unwrap().pos = [100.0, 256.0, PAWN_HALF_HEIGHT];
        m.players.get_mut(&alice).unwrap().materials = [MAX_MATERIALS; 3];
        m.build_place(alice, [0, 0, 0], 2, 0, 0, 0).unwrap();
        m.build_place(alice, [1, 0, 1], 1, 0, 0, 0).unwrap();
        let ground = BuiltGround { ground: m.ground.as_ref(), pieces: &m.builds, world: m.props.as_ref() };
        let bot = &mut m.bots.bots[0];
        bot.pos = (100.0, 256.0, 75.0);
        bot.dest = (900.0, 256.0);
        bot.state = State::Roaming;
        for step in 0..14 {
            m.bots.tick(WARMUP + 2.0 + step as f32 * 0.1, 0.1, &m.bus, &ground, &[], None);
        }
        assert!(m.bots.bots[0].pos.0 > 700.0, "bot could not climb: {:?}", m.bots.bots[0].pos);
        assert!((m.bots.bots[0].pos.2 - BUILD_STOREY).abs() < 0.01);
        assert_eq!(ground.walkable_z(200.0, 256.0, 0.0), Some(0.0), "a ramp overhead must not teleport a bot upwards");
    }

    #[test]
    fn bot_shots_damage_cover_instead_of_the_protected_player() {
        let mut m = game(1);
        let (alice, _) = m.join("alice", false).unwrap();
        m.tick(WARMUP + 1.0);
        m.players.get_mut(&alice).unwrap().pos = [800.0, 256.0, PAWN_HALF_HEIGHT];
        m.bots.bots[0].pos = (100.0, 256.0, 0.0);
        m.bots.bots[0].state = State::Roaming;
        let bot = m.bots.bots[0].id;
        m.players.get_mut(&alice).unwrap().materials = [MAX_MATERIALS; 3];
        m.build_place(alice, [0, 0, 0], 0, 0, 0, 0).unwrap();
        m.bot_shot_player(bot, alice, 24.0);
        assert_eq!(m.players[&alice].health, MAX_HEALTH);
        assert_eq!(m.builds.values().next().unwrap().health, 126.0);
        m.build_edit(alice, 1, 1 << 4).unwrap();
        m.bot_shot_player(bot, alice, 24.0);
        assert_eq!(m.players[&alice].health, MAX_HEALTH - 24.0);
        assert_eq!(m.builds.values().next().unwrap().health, 126.0);
    }

    #[test]
    fn nearer_players_take_the_shot_before_cover_and_legacy_damage_cannot_skip_cover() {
        let mut m = game(0);
        let (alice, _) = m.join("alice", false).unwrap();
        let (bob, _) = m.join("bob", false).unwrap();
        m.tick(WARMUP + 1.0);
        m.players.get_mut(&alice).unwrap().pos = [100.0, 256.0, PAWN_HALF_HEIGHT];
        m.players.get_mut(&bob).unwrap().pos = [350.0, 256.0, PAWN_HALF_HEIGHT];
        m.players.get_mut(&alice).unwrap().materials = [MAX_MATERIALS; 3];
        m.build_place(alice, [0, 0, 0], 0, 0, 0, 0).unwrap();
        m.players.get_mut(&bob).unwrap().pos = [800.0, 256.0, PAWN_HALF_HEIGHT];
        m.players.get_mut(&bob).unwrap().materials = [MAX_MATERIALS; 3];
        m.build_place(bob, [1, 0, 0], 0, 0, 0, 0).unwrap();
        m.players.get_mut(&bob).unwrap().pos = [350.0, 256.0, PAWN_HALF_HEIGHT];
        m.give_weapon(alice, WeaponKind::AssaultRifle, 0);
        m.players.get_mut(&alice).unwrap().inventory.tick(1.0);
        let eye = m.players[&alice].eye();
        assert_eq!(m.fire(alice, 1, eye, [1.0, 0.0, 0.0]).unwrap().unwrap().target, bob);
        assert!(m.builds.values().all(|piece| piece.health == 150.0));
        m.players.get_mut(&alice).unwrap().inventory.tick(1.0);
        assert_eq!(m.build_damage(alice, 2, 32.0), Err("the building piece is behind another building".into()));
        assert_eq!(m.players[&alice].inventory.slot().unwrap().loaded, 29);
    }

    #[test]
    fn players_build_damage_and_share_authoritative_pieces() {
        let mut m = game(0);
        let (alice, _) = m.join("alice", false).unwrap();
        let (bob, _) = m.join("bob", false).unwrap();
        m.tick(WARMUP + 1.0);
        m.players.get_mut(&alice).unwrap().pos = [256.0, 0.0, PAWN_HALF_HEIGHT];
        m.players.get_mut(&bob).unwrap().pos = [256.0, 0.0, PAWN_HALF_HEIGHT];

        m.players.get_mut(&alice).unwrap().materials = [MAX_MATERIALS; 3];
        m.build_place(alice, [1, 0, 0], 1, 0, 0, 0).unwrap();
        assert_eq!(m.player(alice).unwrap().materials, [MAX_MATERIALS - BUILD_COST, MAX_MATERIALS, MAX_MATERIALS]);
        assert_eq!(m.player(bob).unwrap().materials, [0; 3]);
        assert_eq!(m.build_place(alice, [1, 0, 0], 1, 0, 0, 0), Err("that building slot is occupied".into()));

        let (events, _) = m.events_since(0);
        assert!(events.iter().any(|event| matches!(event, ServerMessage::Builds { pieces, materials_for, materials }
            if *materials_for == alice && *materials == [MAX_MATERIALS - BUILD_COST, MAX_MATERIALS, MAX_MATERIALS]
                && pieces.len() == 1 && pieces[0].owner == alice && pieces[0].health == 150.0)));
        assert!(matches!(m.all_builds(bob), ServerMessage::Builds { pieces, materials_for, materials }
            if materials_for == bob && materials == [0; 3] && pieces.len() == 1));

        assert_eq!(m.build_damage(bob, 1, 999.0), Err("invalid building damage".into()));
        m.players.get_mut(&bob).unwrap().pos = [500.0, 100.0, PAWN_HALF_HEIGHT];
        m.build_damage(bob, 1, 50.0).unwrap();
        let piece = m.builds.values().next().unwrap();
        assert_eq!(piece.health, 100.0, "pickaxes use the same structure damage as offline play");
        assert_eq!(m.build_damage(bob, 1, 50.0), Err("not ready".into()));
        for _ in 0..2 {
            m.players.get_mut(&bob).unwrap().inventory.tick(1.0);
            m.build_damage(bob, 1, 50.0).unwrap();
        }
        assert!(m.builds.is_empty(), "destroyed pieces are removed for every player");
        assert!(matches!(m.events_since(0).0.last(), Some(ServerMessage::Builds { pieces, .. }) if pieces.is_empty()));
    }

    #[test]
    fn below_zero_terrain_supports_paid_building_without_allowing_under_map_placements() {
        struct LowGround;
        impl Ground for LowGround {
            fn ground_z(&self, _: f32, _: f32) -> Option<f32> { Some(-1492.0) }
            fn line_of_sight(&self, _: bots::Vec3, _: bots::Vec3) -> bool { true }
            fn random_land(&self, _: &mut bots::Rng) -> (f32, f32) { (100.0, 100.0) }
        }
        let mut game = SharedMatch::new("below-zero".into(), 0, crate::gameplay::Difficulty::Normal, 5, Box::new(LowGround), bus(), vec![], 0.0);
        let (player, _) = game.join("builder", false).unwrap();
        game.tick(WARMUP + 1.0);
        game.players.get_mut(&player).unwrap().pos = [100.0, 100.0, -1492.0 + PAWN_HALF_HEIGHT];
        game.players.get_mut(&player).unwrap().materials = [30, 0, 0];
        game.build_place(player, [0, 0, -4], 0, 0, 0, 0).unwrap();
        let wall = game.builds.values().next().unwrap();
        assert_eq!(wall.cell[2] as f32 * BUILD_STOREY + wall.elevation, -1492.0);
        assert_eq!(game.players[&player].materials, [20, 0, 0]);
        assert!(game.first_build_hit([100.0, 100.0, -1300.0], [1.0, 0.0, 0.0], 1000.0).is_some());
        game.players.get_mut(&player).unwrap().pos[2] -= 2000.0;
        assert_eq!(game.build_place(player, [1, 0, -9], 1, 0, 0, 0), Err("you must be on the ground to build".into()));
        assert_eq!(game.players[&player].materials, [20, 0, 0]);
    }

    #[test]
    fn raised_ground_foundations_preserve_cover_and_connected_floors() {
        struct Raised;
        impl Ground for Raised {
            fn ground_z(&self, _: f32, _: f32) -> Option<f32> { Some(1492.0) }
            fn line_of_sight(&self, _: bots::Vec3, _: bots::Vec3) -> bool { true }
            fn random_land(&self, _: &mut bots::Rng) -> (f32, f32) { (100.0, 100.0) }
        }
        let mut m = SharedMatch::new("raised".into(), 0, crate::gameplay::Difficulty::Normal, 5, Box::new(Raised), bus(), vec![], 0.0);
        let (alice, _) = m.join("alice", false).unwrap();
        m.tick(WARMUP + 1.0);
        m.players.get_mut(&alice).unwrap().pos = [100.0, 100.0, 1492.0 + PAWN_HALF_HEIGHT];
        m.players.get_mut(&alice).unwrap().materials = [MAX_MATERIALS; 3];
        m.build_place(alice, [0, 0, 3], 0, 0, 0, 0).unwrap();
        let wall = m.builds.values().next().unwrap();
        assert_eq!(wall.elevation, 340.0);
        assert_eq!(nearest_build_point(wall, [512.0, 100.0, 1600.0])[2], 1600.0);
        let id = wall.id;
        assert_eq!(m.first_build_hit([100.0, 100.0, 1800.0], [1.0, 0.0, 0.0], 1000.0), Some((id, 412.0)));
        assert!(m.first_build_hit([100.0, 100.0, 1400.0], [1.0, 0.0, 0.0], 1000.0).is_none());
        m.build_place(alice, [0, 0, 4], 1, 0, 0, 0).unwrap();
        m.players.get_mut(&alice).unwrap().pos[2] += BUILD_STOREY;
        assert!(m.landed(m.players[&alice].feet()));
        m.build_place(alice, [1, 0, 4], 1, 0, 0, 0).unwrap();
        assert!(m.builds.values().all(|piece| piece.elevation == 340.0));
        m.build_edit(alice, id, 1 << 4).unwrap();
        assert!(m.first_build_hit([100.0, 256.0, 1684.0], [1.0, 0.0, 0.0], 1000.0).is_none());
        assert_eq!(m.players[&alice].materials[0], 999 - BUILD_COST * 3);
    }

    #[test]
    fn players_on_built_upper_floors_can_shoot_and_continue_building() {
        let mut m = game(0);
        let (alice, _) = m.join("alice", false).unwrap();
        let (bob, _) = m.join("bob", false).unwrap();
        m.tick(WARMUP + 1.0);
        m.players.get_mut(&alice).unwrap().pos = [100.0, 100.0, PAWN_HALF_HEIGHT];
        m.players.get_mut(&alice).unwrap().materials = [MAX_MATERIALS; 3];
        m.build_place(alice, [0, 0, 1], 1, 0, 0, 0).unwrap();
        m.players.get_mut(&alice).unwrap().pos[2] += BUILD_STOREY;
        m.players.get_mut(&bob).unwrap().pos = [800.0, 100.0, BUILD_STOREY + PAWN_HALF_HEIGHT];
        m.give_weapon(alice, WeaponKind::AssaultRifle, 0);
        m.players.get_mut(&alice).unwrap().inventory.tick(1.0);
        let eye = m.players[&alice].eye();
        assert_eq!(m.fire(alice, 1, eye, [1.0, 0.0, 0.0]).unwrap().unwrap().target, bob);
        m.build_place(alice, [1, 0, 1], 1, 0, 0, 0).unwrap();
        m.players.get_mut(&alice).unwrap().pos = [3000.0, 100.0, BUILD_STOREY + PAWN_HALF_HEIGHT];
        m.players.get_mut(&alice).unwrap().inventory.tick(1.0);
        assert_eq!(m.fire(alice, 1, m.players[&alice].eye(), [1.0, 0.0, 0.0]), Err("not on the ground".into()));
    }

    #[test]
    fn a_tick_of_building_events_sends_only_the_newest_structure_lists() {
        let builds = |materials_for: u32, count: u32| ServerMessage::Builds {
            pieces: (0..count).map(|id| BuildView { id, owner: 1, cell: [id as i32, 0, 0], piece: 1, edge: 0, material: 0, turn: 0, edit_mask: 0, health: 150.0, elevation: 0.0 }).collect(),
            materials_for,
            materials: [0; 3],
        };
        let events = vec![builds(7, 1), ServerMessage::Error { reason: "x".into() }, builds(8, 2), builds(7, 3), builds(8, 4), builds(9, 5)];
        let kept = coalesce_builds(events, 7);
        let counts: Vec<usize> = kept.iter().map(|event| match event { ServerMessage::Builds { pieces, .. } => pieces.len(), _ => 0 }).collect();
        assert_eq!(counts, vec![0, 3, 5], "the other events stay, then my newest, then the newest of all");
        assert_eq!(coalesce_builds(vec![ServerMessage::Error { reason: "y".into() }], 7).len(), 1);
    }

    #[test]
    fn the_cell_the_client_aims_at_is_always_within_reach_and_edits_reach_what_is_aimed_at() {
        let mut m = game(0);
        let (alice, _) = m.join("alice", false).unwrap();
        m.tick(WARMUP + 1.0);
        m.players.get_mut(&alice).unwrap().materials = [MAX_MATERIALS; 3];
        // The worst case the client can ask for: feet at the near corner of their cell, a roof (one storey up) in the cell ahead.
        m.players.get_mut(&alice).unwrap().pos = [0.5, 0.5, PAWN_HALF_HEIGHT];
        m.build_place(alice, [1, 0, 1], 3, 0, 0, 0).expect("a roof in the cell ahead");
        m.build_place(alice, [1, 0, 1], 1, 0, 0, 0).expect("a floor above in the cell ahead");
        let id = m.builds.values().next().unwrap().id;
        // Editing a wall two cells away (the client's own limit is 1200 units).
        m.build_place(alice, [0, 0, 0], 0, 0, 0, 0).unwrap();
        let wall = m.builds.values().find(|b| b.piece == 0).unwrap().id;
        m.players.get_mut(&alice).unwrap().pos = [1_150.0, 0.5, PAWN_HALF_HEIGHT];
        m.build_edit(alice, wall, 1 << 4).expect("an edit at 1150 units");
        assert_eq!(m.builds.values().find(|b| b.id == wall).unwrap().edit_mask, 1 << 4);
        m.players.get_mut(&alice).unwrap().pos = [30_000.0, 30_000.0, PAWN_HALF_HEIGHT];
        assert_eq!(m.build_edit(alice, id, 0), Err("building piece is too far away".into()));
    }

    #[test]
    fn building_requests_are_bounded_and_need_a_nearby_live_player() {
        let mut m = game(0);
        let (alice, _) = m.join("alice", false).unwrap();
        let (bob, _) = m.join("bob", false).unwrap();
        m.tick(WARMUP + 1.0);
        m.players.get_mut(&alice).unwrap().pos = [256.0, 0.0, PAWN_HALF_HEIGHT];
        assert_eq!(m.build_place(alice, [i32::MAX, 0, 0], 1, 0, 0, 0), Err("building cell is outside the island".into()));
        assert_eq!(m.build_place(alice, [1, 0, 0], 4, 0, 0, 0), Err("invalid building piece".into()));
        m.players.get_mut(&bob).unwrap().pos = [30_000.0, 30_000.0, PAWN_HALF_HEIGHT];
        assert_eq!(m.build_place(bob, [1, 0, 0], 1, 0, 0, 0), Err("building piece is too far away".into()));
        assert_eq!(m.build_damage(alice, 1, 20.0), Err("building piece no longer exists".into()));

        m.players.get_mut(&alice).unwrap().materials = [MAX_MATERIALS; 3];
        m.build_place(alice, [1, 0, 0], 1, 0, 0, 0).unwrap();
        m.players.get_mut(&bob).unwrap().pos = [30_000.0, 30_000.0, PAWN_HALF_HEIGHT];
        assert_eq!(m.build_damage(bob, 1, 20.0), Err("building piece is too far away".into()));
        m.players.get_mut(&alice).unwrap().materials[0] = 0;
        assert_eq!(m.build_place(alice, [1, 0, 1], 1, 0, 0, 0), Err("not enough building material".into()));
    }

    #[test]
    fn editing_changes_the_owned_piece_mask_and_broadcasts_the_full_state() {
        let mut m = game(0);
        let (alice, _) = m.join("alice", false).unwrap();
        let (bob, _) = m.join("bob", false).unwrap();
        m.tick(WARMUP + 1.0);
        m.players.get_mut(&alice).unwrap().pos = [256.0, 0.0, PAWN_HALF_HEIGHT];
        m.players.get_mut(&bob).unwrap().pos = [256.0, 0.0, PAWN_HALF_HEIGHT];
        m.players.get_mut(&alice).unwrap().materials = [MAX_MATERIALS; 3];
        m.build_place(alice, [1, 0, 0], 0, 0, 1, 2).unwrap();
        let before = m.builds.values().next().unwrap().clone();

        assert_eq!(m.build_edit(bob, before.id, 0b000010010), Err("you can only edit your own building pieces".into()));
        assert_eq!(m.build_edit(alice, before.id, 0x0200), Err("invalid building edit mask".into()));
        m.build_edit(alice, before.id, 0b000010010).unwrap();

        let edited = m.builds.values().next().unwrap();
        assert_eq!(edited.edit_mask, 0b000010010);
        assert_eq!((edited.owner, edited.cell, edited.piece, edited.edge, edited.material, edited.turn, edited.health),
            (before.owner, before.cell, before.piece, before.edge, before.material, before.turn, before.health));
        assert!(matches!(m.events_since(0).0.last(), Some(ServerMessage::Builds { pieces, materials_for, .. })
            if *materials_for == alice && pieces.len() == 1 && pieces[0].id == before.id && pieces[0].edit_mask == 0b000010010));

        let (floor, _) = m.join("floor", false).unwrap();
        m.players.get_mut(&floor).unwrap().pos = [256.0, 0.0, PAWN_HALF_HEIGHT];
        m.players.get_mut(&floor).unwrap().materials = [MAX_MATERIALS; 3];
        m.build_place(floor, [1, 0, 0], 1, 0, 0, 0).unwrap();
        let floor_id = m.builds.values().find(|b| b.piece == 1).unwrap().id;
        assert_eq!(m.build_edit(floor, floor_id, 0x000f), Err("invalid building edit mask".into()));
        assert_eq!(m.builds.values().find(|b| b.id == floor_id).unwrap().edit_mask, 0);

        m.build_place(floor, [1, 0, 1], 2, 0, 0, 0).unwrap();
        let stair_id = m.builds.values().find(|b| b.piece == 2).unwrap().id;
        assert_eq!(m.build_edit(floor, stair_id, 0x0200), Err("invalid building edit mask".into()));
        assert_eq!(m.build_edit(bob, stair_id, 0x01fe), Err("you can only edit your own building pieces".into()));
        m.players.get_mut(&floor).unwrap().pos = [30_000.0, 30_000.0, PAWN_HALF_HEIGHT];
        assert_eq!(m.build_edit(floor, stair_id, 0x01fe), Err("building piece is too far away".into()));
        m.players.get_mut(&floor).unwrap().pos = [256.0, 0.0, PAWN_HALF_HEIGHT];
        m.now = 0.0;
        assert_eq!(m.build_edit(floor, stair_id, 0x01fe), Err("you must be on the ground to edit a building".into()));
        m.now = WARMUP + 1.0;
        assert_eq!(m.build_edit(floor, stair_id, 0x01ff), Err("invalid building edit mask".into()));
        m.build_edit(floor, stair_id, 0x01fe).unwrap();
        assert_eq!(m.builds.values().find(|b| b.id == stair_id).unwrap().edit_mask, 0x01fe);
    }

    #[test]
    fn toxic_bots_celebrate_player_eliminations_with_replicated_emote_poses() {
        let mut m = game(1);
        let (alice, _) = m.join("alice", false).unwrap();
        m.tick(WARMUP + 1.0);
        m.players.get_mut(&alice).unwrap().pos = [100.0, 0.0, PAWN_HALF_HEIGHT];
        m.players.get_mut(&alice).unwrap().phase = WebPhase::Free;
        m.players.get_mut(&alice).unwrap().health = 10.0;
        let bot = &mut m.bots.bots[0];
        bot.personality = bots::Personality::Toxic;
        bot.pos = (400.0, 0.0, 0.0);
        bot.state = State::Fighting { since: m.now };
        let id = bot.id;
        m.bot_shot_player(id, alice, 25.0);
        assert!(!m.players[&alice].alive);
        let ServerMessage::State { actors, .. } = m.snapshot() else { panic!("expected state") };
        let actor = actors.iter().find(|actor| actor.id == id).unwrap();
        assert_eq!(actor.pose, crate::protocol::PONY_POSE);
        assert!(actor.emote_started_at.is_some());
        assert!(actor.held.is_none());
        m.tick(m.now + 4.0);
        let ServerMessage::State { actors, .. } = m.snapshot() else { panic!("expected state") };
        let after = actors.iter().find(|actor| actor.id == id).unwrap();
        assert_ne!(after.pose, crate::protocol::PONY_POSE);
        assert!(after.emote_started_at.is_none());

        m.apply_bot_settings(crate::gameplay::BotSettings { enabled: true, count: 12, difficulty: crate::gameplay::Difficulty::NormalPro }, 9);
        assert_eq!(m.bots.bots.len(), 12);
        assert_eq!(m.bots.difficulty, crate::gameplay::Difficulty::NormalPro);
    }

    #[test]
    fn ranked_solo_needs_two_distinct_signed_in_players_at_departure() {
        let mut round = game(0).with_rules("28.01", true);
        round.ranked = true;
        let (one, _) = round.join("One", false).unwrap();
        let (two, _) = round.join("Two", false).unwrap();
        round.daily_accounts.insert(one, 27);
        round.daily_accounts.insert(two, 27);
        round.tick(round.bus.started_at);
        assert!(!round.ranked_contested);
        assert!(round.removed.contains_key(&one));
        round.removed.clear();
        round.daily_accounts.insert(two, 28);
        round.tick(round.bus.started_at + 0.1);
        assert!(round.ranked_contested);
        let player = round.players.get_mut(&one).unwrap();
        player.phase = WebPhase::Free;
        player.initial_descent = false;
        round.daily_finish(one, 0, true);
        assert_eq!(round.chapter5_credits[0].ranked_zero_build, Some(true));
    }

    #[test]
    fn chapter_five_progression_credits_signed_in_finishers_after_landing() {
        let mut round = game(0).with_rules("28.01", false);
        let (id, _) = round.join("ProgressPlayer", false).unwrap();
        round.daily_accounts.insert(id, 27);
        round.daily_finish(id, 10, false);
        assert!(round.chapter5_credits.is_empty());

        round.now = round.bus.started_at + 1.0;
        let player = round.players.get_mut(&id).unwrap();
        player.phase = WebPhase::Free;
        player.initial_descent = true;
        round.daily_finish(id, 10, false);
        assert!(round.chapter5_credits.is_empty());

        let player = round.players.get_mut(&id).unwrap();
        player.initial_descent = false;
        player.kills = 2;
        round.eliminate_player(id, None, Cause::Storm);
        assert_eq!(round.chapter5_credits.len(), 1);
        let credit = &round.chapter5_credits[0];
        assert_eq!((credit.account, credit.eliminations, credit.victory), (27, 2, false));
    }

    #[test]
    fn chapter_five_online_medallions_are_owned_and_replicated_by_the_server() {
        let mut game = game(1).with_rules("28.01", true);
        let (id, _) = game.join("Collector", false).unwrap();
        game.seed_medallions();
        let carrier = *game.medallion_carriers.iter().next().unwrap();
        game.bots.bots[0].pos = (0.0, 0.0, 0.0);
        game.drop_bot_loot(carrier);
        game.drop_bot_loot(carrier);
        let drops: Vec<_> = game.items.iter().filter(|item| item.asset == MEDALLION_ASSET).collect();
        assert_eq!(drops.len(), 1);
        let pickup = drops[0].id;
        let player = game.players.get_mut(&id).unwrap();
        player.pos = [0.0, 0.0, PAWN_HALF_HEIGHT];
        assert!(game.interact(id, pickup).is_err());
        game.players.get_mut(&id).unwrap().phase = WebPhase::Free;
        assert_eq!(game.interact(id, pickup).unwrap().len(), 1);
        assert!(game.interact(id, pickup).is_err());
        assert_eq!(inventory_view(&game.players[&id]).medallions, 1);
        let player = game.players.get_mut(&id).unwrap();
        player.shield = 49.0;
        player.since_weapon_hurt = 0.0;
        let time = game.now;
        game.tick(time + 0.5);
        assert_eq!(game.players[&id].shield, 50.5);
        game.tick(time + 1.0);
        assert_eq!(game.players[&id].shield, 52.0);
        let player = game.players.get_mut(&id).unwrap();
        player.shield = 99.0;
        player.since_weapon_hurt = 0.0;
        game.tick(time + 2.0);
        assert_eq!(game.players[&id].shield, 100.0);
        game.eliminate_player(id, None, Cause::Storm);
        assert_eq!(inventory_view(&game.players[&id]).medallions, 0);
        game.leave(id);
        assert_eq!(game.items.iter().filter(|item| item.asset == MEDALLION_ASSET).count(), 1);
    }

    #[test]
    fn chapter_five_without_bots_seeds_medallions_once_at_floor_loot() {
        let mut game = game(0).with_rules("28.01", false);
        for index in 0..u32::from(MAX_MEDALLIONS) {
            game.place_pickup(WeaponKind::Pistol, 12, [500.0 * index as f32, 0.0, 0.0]);
        }
        let started = game.bus.started_at;
        game.tick(started - 1.0);
        assert!(game.items.iter().all(|item| item.asset != MEDALLION_ASSET));
        game.tick(started);
        game.tick(started + 1.0);
        assert!(game.medallion_carriers.is_empty());
        assert_eq!(game.items.iter().filter(|item| item.asset == MEDALLION_ASSET).count(), usize::from(MAX_MEDALLIONS));
    }

    #[test]
    fn chapter_five_helios_spawns_helios_loot_isolates_queues_and_enforces_zero_build_and_trio_rules() {
        use crate::gameplay::Difficulty;
        assert_ne!(queue_key("1.8.1", false, MatchMode::Solo, false, Difficulty::Normal), queue_key("28.01", false, MatchMode::Solo, false, Difficulty::Normal));
        assert_ne!(queue_key("28.01", false, MatchMode::Trio, true, Difficulty::Normal), queue_key("28.01", true, MatchMode::Trio, true, Difficulty::Normal));
        assert_ne!(queue_key("28.01", true, MatchMode::Duo, true, Difficulty::Normal), queue_key("28.01", true, MatchMode::Trio, true, Difficulty::Normal));

        let helios_items = map_items_for("28.01", 7);
        let athena_items = map_items_for("1.8.1", 7);
        assert!(!helios_items.is_empty());
        assert_ne!(helios_items[0].pos, athena_items[0].pos, "Helios 28.01 must spawn Helios loot, not Season 1 Athena loot");
        if let Some(helios_map) = crate::gameserver::island_map_for("28.01") {
            let on_helios = helios_items.iter().filter(|item| helios_map.ground_z(item.pos[0], item.pos[1]).is_some()).count();
            assert!(on_helios * 10 >= helios_items.len() * 8, "{on_helios} of {} Helios items lie on Helios", helios_items.len());
        }

        // Trio fill groups 3 players per team and puts the 4th on a second team.
        let mut trios = game(0).with_rules("28.01", true).with_playlist(MatchMode::Trio, true);
        let ids: Vec<u32> = (0..4).map(|i| trios.join(&format!("trio-{i}"), false).unwrap().0).collect();
        let team_a = trios.player(ids[0]).unwrap().team;
        assert!(ids[..3].iter().all(|id| trios.player(*id).unwrap().team == team_a));
        assert_ne!(trios.player(ids[3]).unwrap().team, team_a);
        assert_eq!(trios.players_left(), 2);

        // Zero Build starts with 50 Overshield, rejects building/editing, grants no chest materials, absorbs gunfire before shield/health, regenerates after 6.5s, and is bypassed by storm damage.
        let mut zb = game(0).with_rules("28.01", true);
        let (alice, _) = zb.join("alice", false).unwrap();
        let (bob, _) = zb.join("bob", false).unwrap();
        zb.tick(WARMUP + 1.0);
        stand(&mut zb, alice, 0.0, 0.0);
        stand(&mut zb, bob, 400.0, 0.0);
        zb.players.get_mut(&bob).unwrap().shield = 50.0;
        assert_eq!(zb.player(bob).unwrap().overshield, 50.0);
        assert_eq!(zb.build_place(alice, [0, 0, 0], 0, 0, 0, 0), Err("Building is disabled in Zero Build.".into()));
        assert_eq!(zb.build_edit(alice, 1, 0), Err("Building is disabled in Zero Build.".into()));

        zb.interact(alice, 1).unwrap();
        assert_eq!(zb.player(alice).unwrap().materials, [0; 3], "Zero Build chests do not award building materials");

        zb.players.get_mut(&alice).unwrap().inventory.tick(1.0);
        let hit = zb.fire(alice, 1, eye(&zb, alice), [1.0, 0.0, 0.0]).unwrap().unwrap();
        assert_eq!(hit.target, bob);
        let after_shot = zb.player(bob).unwrap().overshield;
        assert!(after_shot < 50.0 && after_shot > 0.0);
        assert_eq!(zb.player(bob).unwrap().shield, 50.0);
        assert_eq!(zb.player(bob).unwrap().health, 100.0);
        let ServerMessage::State { actors, .. } = zb.snapshot() else { panic!("expected state") };
        assert_eq!(actors.iter().find(|actor| actor.id == bob).unwrap().overshield, after_shot);

        let mut now = zb.now;
        for _ in 0..60 { now += 0.1; zb.tick(now); }
        assert_eq!(zb.player(bob).unwrap().overshield, after_shot, "Overshield waits 6.5s before regenerating");
        for _ in 0..45 { now += 0.1; zb.tick(now); }
        assert_eq!(zb.player(bob).unwrap().overshield, 50.0, "Overshield regenerates back to 50");

        let zone = zb.storm.at(zb.storm.start_at).zone;
        zb.players.get_mut(&bob).unwrap().pos = [zone.center.0 + zone.radius + 5_000.0, zone.center.1, PAWN_HALF_HEIGHT];
        zb.storm_hurts_players(zone, 5.0, 1.0);
        assert_eq!(zb.player(bob).unwrap().overshield, 50.0, "Storm bypasses Overshield");
        assert_eq!(zb.player(bob).unwrap().shield, 45.0);

        // Ch5 Moving While Healing keeps healing active on walking steps, whereas 1.8.1 cancels it.
        zb.players.get_mut(&bob).unwrap().pos = [400.0, 0.0, PAWN_HALF_HEIGHT];
        zb.players.get_mut(&bob).unwrap().health = 60.0;
        zb.players.get_mut(&bob).unwrap().inventory.add_item(WeaponKind::Medkit, 1, 0);
        zb.players.get_mut(&bob).unwrap().inventory.select(2);
        assert!(zb.fire(bob, 2, eye(&zb, bob), [1.0, 0.0, 0.0]).is_ok());
        assert!(zb.player(bob).unwrap().inventory.using.is_some());
        zb.now += 0.1;
        zb.moved(bob, [420.0, 0.0, PAWN_HALF_HEIGHT], 0.0, 1).unwrap();
        assert!(zb.player(bob).unwrap().inventory.using.is_some(), "28.01 preserves healing while walking");

        let mut s1 = game(0);
        let (s1_id, _) = s1.join("s1", false).unwrap();
        s1.tick(WARMUP + 1.0);
        stand(&mut s1, s1_id, 0.0, 0.0);
        s1.players.get_mut(&s1_id).unwrap().health = 60.0;
        s1.players.get_mut(&s1_id).unwrap().inventory.add_item(WeaponKind::Medkit, 1, 0);
        s1.players.get_mut(&s1_id).unwrap().inventory.select(2);
        assert!(s1.fire(s1_id, 2, eye(&s1, s1_id), [1.0, 0.0, 0.0]).is_ok());
        s1.now += 0.1;
        s1.moved(s1_id, [20.0, 0.0, PAWN_HALF_HEIGHT], 0.0, 1).unwrap();
        assert!(s1.player(s1_id).unwrap().inventory.using.is_none(), "1.8.1 still cancels healing when moving");
    }

    #[test]
    fn chapter_five_society_bosses_carry_mythics_and_broadcast_medallion_zones() {
        struct FullSizeTestIsland;
        impl Ground for FullSizeTestIsland {
            fn ground_z(&self, x: f32, y: f32) -> Option<f32> {
                (x.abs() < 100_000.0 && y.abs() < 100_000.0).then_some(0.0)
            }
            fn line_of_sight(&self, from: bots::Vec3, to: bots::Vec3) -> bool {
                Flat.line_of_sight(from, to)
            }
            fn random_land(&self, rng: &mut bots::Rng) -> (f32, f32) {
                Flat.random_land(rng)
            }
        }
        let mut game = game(5).with_rules("28.01", true);
        game.ground = Box::new(FullSizeTestIsland);
        let (player, _) = game.join("Hunter", false).unwrap();
        let depart = game.bus.started_at;
        game.tick(depart);
        assert_eq!(game.medallion_carriers.len(), 5);
        let names: Vec<_> = game.bots.bots.iter().map(|b| b.name.as_str()).collect();
        assert_eq!(names, vec!["Oscar", "Nisha", "Montague", "Valeria", "Peter Griffin"]);
        for b in &game.bots.bots {
            assert_eq!(b.shield, 100.0);
            let slot = b.inventory.as_ref().unwrap().slot().unwrap();
            assert_eq!(slot.rarity, 5, "Society Boss {} must carry a Mythic weapon", b.name);
        }
        let boss_zones = game.medallion_zones();
        assert_eq!(boss_zones.len(), 5);
        assert!(boss_zones.iter().all(|z| z[2] == 6_500.0));

        // Defeating Oscar drops both his Mythic Frenzy Auto Shotgun and a Society Medallion.
        game.bots.bots[0].pos = (100.0, 200.0, 0.0);
        game.drop_bot_loot(game.bots.bots[0].id);
        assert!(game.items.iter().any(|i| i.asset == MEDALLION_ASSET));
        let mythic_drop = game.items.iter().find(|i| i.asset.contains("_UR_")).expect("Mythic weapon drop");
        let mythic_id = mythic_drop.id;
        stand(&mut game, player, 100.0, 200.0);
        let got = game.interact(player, mythic_id).unwrap();
        assert_eq!(got, vec!["Frenzy Auto Shotgun"]);
        let inventory = &game.player(player).unwrap().inventory;
        let picked_up = inventory.slots.iter().flatten().find(|slot| slot.kind == WeaponKind::TacticalShotgun).unwrap();
        assert_eq!(picked_up.rarity, 5);

        // Carrying more medallions tightens the player's tracking circle on the map.
        game.players.get_mut(&player).unwrap().medallions = 1;
        let r1 = game.medallion_zones().last().unwrap()[2];
        game.players.get_mut(&player).unwrap().medallions = 4;
        let r4 = game.medallion_zones().last().unwrap()[2];
        assert!(r4 < r1, "more Society Medallions tighten the carrier circle ({r4} < {r1})");

        // Underground Mod Benches spawn at all 5 Society POIs, upgrade weapons to Legendary without consuming the bench, and never downgrade Mythics.
        let benches: Vec<_> = game.items.iter().filter(|i| i.asset == MOD_BENCH_ASSET && !i.opened).cloned().collect();
        assert_eq!(benches.len(), 5);
        stand(&mut game, player, benches[0].pos[0], benches[0].pos[1]);
        game.players.get_mut(&player).unwrap().inventory.select(0);
        assert_eq!(game.interact(player, benches[0].id), Err("Equip a weapon to modify at the Mod Bench.".into()));
        game.players.get_mut(&player).unwrap().inventory.add_item(WeaponKind::AssaultRifle, 12, 1);
        let ar_slot = game.player(player).unwrap().inventory.slots.iter().position(|s| s.is_some_and(|s| s.kind == WeaponKind::AssaultRifle)).unwrap() + 1;
        game.select(player, ar_slot as u32).unwrap();
        let modded = game.interact(player, benches[0].id).unwrap();
        assert_eq!(modded, vec!["Modded Striker AR (Legendary)"]);
        assert_eq!(game.player(player).unwrap().inventory.slot().unwrap().rarity, 4);
        assert_eq!(game.player(player).unwrap().inventory.slot().unwrap().loaded, WeaponKind::AssaultRifle.stats_for(4).magazine);
        assert_eq!(game.interact(player, benches[0].id), Err("This weapon is already fully modified.".into()));
        let mythic_slot = game.player(player).unwrap().inventory.slots.iter().position(|s| s.is_some_and(|s| s.rarity == 5)).unwrap() + 1;
        game.select(player, mythic_slot as u32).unwrap();
        assert_eq!(game.interact(player, benches[0].id), Err("This weapon is already fully modified.".into()));
        assert_eq!(game.items.iter().filter(|i| i.asset == MOD_BENCH_ASSET && !i.opened).count(), 5);
    }
}
