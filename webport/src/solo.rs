use crate::bridge::{ActorKind, Cause, Item, ItemKind, MatchMode, ServerMessage, StormView, PROTOCOL};
use crate::player::{Input, Phase, Player, Terrain, HEIGHT, RADIUS};
use crate::terrain::HeightMap;
use crate::weapons::{along, ray_capsule, Ammo, Stats, WeaponKind};

pub const TICK_MS: u32 = 100;
/// The bus's speed, as the Windows match server and the shared online match fly it (`server::gameserver::BUS_SPEED`).
pub const BUS_SPEED: f32 = 4_000.0;
const BUS_REACH: f32 = 0.85;
pub const BUS_ABOVE_PEAK: f32 = 9_000.0;
pub const WARMUP_SECONDS: f32 = 5.0;
pub const REACH: f32 = 300.0;
pub const REACH_UP: f32 = 500.0;
const ITEM_LIFT: f32 = 20.0;
const BOT_SIGHT: f32 = 3_500.0;
const BOT_CLOSE: f32 = 1_200.0;
const BOT_ACCURACY: f32 = 0.22;
const BOT_SHOT_GAP: f32 = 0.8;
const BOT_REACTION: f32 = 1.2;
const BOT_WANDER: f32 = 5_000.0;
const DROP_SPREAD: f32 = 6_000.0;
const MATCH_FIGHTS_SECONDS: f32 = 420.0;
const LAND_TRIES: u32 = 40;
const LAND_EXTENT_PERCENTILE: f32 = 0.97;

const STORM_PHASES: [(f32, f32, f32, f32); 6] = [
    (60.0, 45.0, 0.42, 1.0),
    (45.0, 40.0, 0.5, 1.0),
    (40.0, 30.0, 0.5, 2.0),
    (30.0, 25.0, 0.4, 5.0),
    (25.0, 20.0, 0.35, 8.0),
    (20.0, 20.0, 0.0, 10.0),
];

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Settings {
    pub bots: u32,
    pub seed: u64,
    pub storm_speed: f32,
}

impl Default for Settings {
    fn default() -> Self {
        Settings { bots: 24, seed: 7, storm_speed: 1.0 }
    }
}

pub struct Rng(u64);

impl Rng {
    pub fn new(seed: u64) -> Rng {
        Rng(seed.max(1))
    }

    pub fn next(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0
    }

    pub fn unit(&mut self) -> f32 {
        (self.next() >> 40) as f32 / (1u64 << 24) as f32
    }

    pub fn range(&mut self, lo: f32, hi: f32) -> f32 {
        lo + (hi - lo) * self.unit()
    }

    pub fn pick<T: Copy>(&mut self, from: &[T]) -> T {
        from[(self.next() % from.len() as u64) as usize]
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Bus {
    pub from: [f32; 3],
    pub to: [f32; 3],
    pub progress: f32,
}

impl Bus {
    pub fn length(&self) -> f32 {
        ((self.to[0] - self.from[0]).powi(2) + (self.to[1] - self.from[1]).powi(2)).sqrt()
    }

    pub fn pos(&self) -> [f32; 3] {
        let t = self.progress.clamp(0.0, 1.0);
        [self.from[0] + (self.to[0] - self.from[0]) * t, self.from[1] + (self.to[1] - self.from[1]) * t, self.from[2]]
    }

    pub fn yaw(&self) -> f32 {
        (self.to[1] - self.from[1]).atan2(self.to[0] - self.from[0]).to_degrees()
    }

    pub fn done(&self) -> bool {
        self.progress >= 1.0
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Storm {
    pub circles: Vec<([f32; 2], f32)>,
    pub time: f32,
}

impl Storm {
    fn stage(&self) -> (usize, f32) {
        let mut t = self.time;
        for (i, (wait, shrink, _, _)) in STORM_PHASES.iter().enumerate() {
            if t < wait + shrink {
                return (i, t);
            }
            t -= wait + shrink;
        }
        (STORM_PHASES.len(), 0.0)
    }

    pub fn view(&self) -> StormView {
        let (phase, into) = self.stage();
        let last = STORM_PHASES.len();
        if phase >= last {
            let (c, r) = self.circles[last];
            return StormView { center: c, radius: r, next_center: c, next_radius: r, phase: last as u32, shrinking: false, ends_in: 0.0, damage: STORM_PHASES[last - 1].3 };
        }
        let (wait, shrink, _, damage) = STORM_PHASES[phase];
        let ((c0, r0), (c1, r1)) = (self.circles[phase], self.circles[phase + 1]);
        let shrinking = into >= wait;
        let f = if shrinking { ((into - wait) / shrink).clamp(0.0, 1.0) } else { 0.0 };
        let center = [c0[0] + (c1[0] - c0[0]) * f, c0[1] + (c1[1] - c0[1]) * f];
        let damage = if phase == 0 { damage } else { STORM_PHASES[phase - 1].3.max(damage * f.ceil()) };
        StormView {
            center,
            radius: r0 + (r1 - r0) * f,
            next_center: c1,
            next_radius: r1,
            phase: phase as u32,
            shrinking,
            ends_in: if shrinking { wait + shrink - into } else { wait - into },
            damage,
        }
    }

    pub fn outside(view: &StormView, p: [f32; 3]) -> bool {
        ((p[0] - view.center[0]).powi(2) + (p[1] - view.center[1]).powi(2)).sqrt() > view.radius
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Bot {
    pub body: Player,
    pub personality: crate::bot_identity::Personality,
    pub poi_home: Option<[f32; 2]>,
    pub boss: bool,
    pub goal: [f32; 2],
    pub drop_at: f32,
    pub next_shot: f32,
    pub seen_at: Option<f32>,
    seen_target: Option<u32>,
    pub strafe: f32,
    harvest_goal: Option<[f32; 3]>,
    resource_scan_at: f32,
    detour_heading: Option<[f32; 2]>,
    loot_progress: Option<(u32, f32, f32)>,
    blocked_loot: Vec<(u32, f32)>,
}

impl Bot {
    pub fn celebrate(&mut self, now: f32) -> bool {
        let Some(pose) = self.personality.emote_pose() else { return false };
        self.body.start_emote(now, pose)
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum Pickup {
    Opened(Vec<String>),
    Nothing,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Shot {
    pub hit: Option<u32>,
    pub damage: f32,
    pub eliminated: bool,
}

pub struct Solo {
    pub terrain: Terrain,
    pub settings: Settings,
    pub rng: Rng,
    pub time: f32,
    pub tick: u64,
    pub bus: Bus,
    pub bots: Vec<Bot>,
    pub bot_policy: crate::bot_policy::Control,
    pub items: Vec<Item>,
    pub storm: Storm,
    pub ended: Option<Option<u32>>,
    pub ch5: bool,
    pub zero_build: bool,
    pub creative_practice: bool,
    pub buildfight: bool,
    land: Vec<[f32; 2]>,
    center: [f32; 2],
    next_fight: f32,
    next_item: u32,
    dropped_magazines: std::collections::HashMap<u32, u32>,
    items_changed: bool,
    pending: Vec<ServerMessage>,
    warmup: Vec<[f32; 3]>,
    bot_combat: (f32, f32, f32),
    mixed_bots: bool,
}

fn distance2(a: [f32; 2], b: [f32; 2]) -> f32 {
    ((a[0] - b[0]).powi(2) + (a[1] - b[1]).powi(2)).sqrt()
}

fn distance3(a: [f32; 3], b: [f32; 3]) -> f32 {
    ((a[0] - b[0]).powi(2) + (a[1] - b[1]).powi(2) + (a[2] - b[2]).powi(2)).sqrt()
}

fn land_cells(map: &HeightMap) -> Vec<[f32; 2]> {
    let mut out = Vec::new();
    let sea = map.sea_level();
    for iy in 0..map.ny {
        for ix in 0..map.nx {
            let point = [map.min_x + ix as f32 * map.step, map.min_y + iy as f32 * map.step];
            if map.surface_at(point[0], point[1], sea).is_some() {
                out.push(point);
            }
        }
    }
    out
}

fn actor_positions(json: &serde_json::Value) -> Vec<(ItemKind, [f32; 3])> {
    let mut out = Vec::new();
    for a in json["actors"].as_array().into_iter().flatten() {
        let kind = match a["kind"].as_str() {
            Some("chest") => ItemKind::Chest,
            Some("ammobox") => ItemKind::AmmoBox,
            Some("floorloot") => ItemKind::Pickup,
            _ => continue,
        };
        let point = |v: &serde_json::Value| {
            let l = v.as_array().filter(|l| l.len() == 3)?;
            let point = [l[0].as_f64()? as f32, l[1].as_f64()? as f32, l[2].as_f64()? as f32];
            point.iter().all(|value| value.is_finite()).then_some(point)
        };
        if let Some(position) = point(&a["world_location"]) {
            out.push((kind, position));
        } else if let Some(instances) = a["instances"].as_array().filter(|i| !i.is_empty()) {
            out.extend(instances.iter().filter_map(point).map(|p| (kind, p)));
        } else if a["always_loaded"].as_bool() == Some(true) {
            out.extend(point(&a["location"]).map(|p| (kind, p)));
        }
    }
    out
}

fn warmup_positions(json: &serde_json::Value) -> Vec<[f32; 3]> {
    json["actors"].as_array().into_iter().flatten()
        .filter(|a| matches!(a["class"].as_str(), Some("FortPlayerStartWarmup" | "UScriptClass'FortPlayerStartWarmup'"))
            && matches!(a["world"].as_str(), Some("Athena_POI_Lobby_001" | "Helios_Terrain" | "Apollo_POI_LobbyIsland_b")))
        .filter_map(|a| {
            let values = a["world_location"].as_array().filter(|v| v.len() == 3)?;
            Some([values[0].as_f64()? as f32, values[1].as_f64()? as f32, values[2].as_f64()? as f32])
        })
        .collect()
}

impl Solo {
    pub fn new(map: HeightMap, actors_json: Option<&str>, settings: Settings) -> Solo {
        let terrain = Terrain::new(map);
        let land = land_cells(&terrain.map);
        let center = if land.is_empty() {
            let (x, y) = terrain.map.center();
            [x, y]
        } else {
            let n = land.len() as f32;
            [land.iter().map(|p| p[0]).sum::<f32>() / n, land.iter().map(|p| p[1]).sum::<f32>() / n]
        };
        let actors = actors_json.and_then(|t| serde_json::from_str::<serde_json::Value>(t).ok());
        let warmup = actors.as_ref().map(warmup_positions).unwrap_or_default();
        let mut solo = Solo {
            terrain,
            settings,
            rng: Rng::new(settings.seed),
            time: 0.0,
            tick: 0,
            bus: Bus { from: [0.0; 3], to: [0.0; 3], progress: 0.0 },
            bots: Vec::new(),
            bot_policy: crate::bot_policy::Control::default(),
            items: Vec::new(),
            storm: Storm { circles: Vec::new(), time: 0.0 },
            ended: None,
            ch5: false,
            zero_build: false,
            creative_practice: false,
            buildfight: false,
            land,
            center,
            next_fight: 0.0,
            next_item: 10_000,
            dropped_magazines: std::collections::HashMap::new(),
            items_changed: true,
            pending: Vec::new(),
            warmup,
            bot_combat: (BOT_SIGHT, BOT_ACCURACY, BOT_REACTION),
            mixed_bots: false,
        };
        solo.bus = solo.plan_bus();
        solo.storm = solo.plan_storm();
        if let Some(json) = actors {
            for (kind, pos) in actor_positions(&json) {
                solo.spawn_item(kind, pos);
            }
        }
        for id in 1..=settings.bots {
            let mut bot = solo.new_bot(id);
            let at = solo.warmup_spawn(id as usize);
            bot.body.pos = [at[0], at[1], at[2] - HEIGHT / 2.0];
            bot.body.phase = Phase::Warmup;
            bot.body.on_ground = true;
            solo.bots.push(bot);
        }
        solo.next_fight = solo.fight_gap();
        solo
    }

    pub fn policy_tick(&self) -> u64 {
        (self.time.max(0.0) * 10.0).floor() as u64
    }

    pub fn set_bot_difficulty(&mut self, difficulty: &str) -> Result<(), &'static str> {
        let combat = match difficulty {
            "easy" => (3_000.0, 0.15, 1.5),
            "normal" | "mixed" => (BOT_SIGHT, BOT_ACCURACY, BOT_REACTION),
            "hard" => (7_000.0, 0.50, 0.35),
            "normal_pro" => (8_000.0, 0.60, 0.27),
            "fnc_pro" => (10_000.0, 0.72, 0.18),
            _ => return Err("Choose Easy, Normal, Hard, Normal Pro, FNC Pro or Mixed bot difficulty."),
        };
        self.bot_combat = combat;
        self.mixed_bots = difficulty == "mixed";
        Ok(())
    }

    pub fn hard_bot_count(&self) -> usize {
        (self.bots.len() / 10).max(5).min(self.bots.len())
    }

    pub(crate) fn combat_for(&self, index: usize) -> (f32, f32, f32) {
        if self.bots[index].boss { return (10_000.0, 0.72, 0.18) }
        if self.bots[index].poi_home.is_some() { return (7_000.0, 0.50, 0.35) }
        if !self.mixed_bots { return self.bot_combat }
        let id = self.bots[index].body.id;
        let mut h = self.settings.seed ^ (id as u64).wrapping_mul(0x9E37_79B9_7F4A_7C15);
        h = (h ^ (h >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        h = (h ^ (h >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        h ^= h >> 31;
        if h % 1000 < 30 {
            return (10_000.0, 0.72, 0.18);
        }
        if (id as usize) <= self.hard_bot_count() {
            return (7_000.0, 0.50, 0.35);
        }
        if id % 3 == 0 {
            (3_000.0, 0.15, 1.5)
        } else {
            (BOT_SIGHT, BOT_ACCURACY, BOT_REACTION)
        }
    }

    pub fn warmup_spawn(&self, index: usize) -> [f32; 3] {
        if !self.warmup.is_empty() {
            return self.warmup[index % self.warmup.len()];
        }
        [self.center[0], self.center[1], self.terrain.floor(self.center[0], self.center[1]) + HEIGHT / 2.0]
    }

    pub fn begin_creative_practice(&mut self) -> [f32; 3] {
        self.creative_practice = true;
        self.bus.progress = 1.0;
        let [x, y] = self.random_land(self.center, 5000.0);
        [x, y, self.terrain.floor(x, y)]
    }

    pub fn welcome(&self, you: u32) -> ServerMessage {
        let spawn = self.bus.pos();
        ServerMessage::Welcome { protocol: PROTOCOL, you, match_id: format!("solo-{}", self.settings.seed), tick_ms: TICK_MS, spawn, time: self.time as f64, bus: None, admin: false, team: you, mode: MatchMode::Solo, zero_build: self.zero_build }
    }

    pub fn set_rules(&mut self, ch5: bool, zero_build: bool) {
        self.ch5 = ch5;
        self.zero_build = zero_build;
        self.items.retain(|item| item.asset != crate::protocol::MOD_BENCH_ASSET);
        for bot in &mut self.bots {
            bot.body.configure_rules(ch5, zero_build);
            bot.poi_home = None;
            bot.boss = false;
        }
        if ch5 {
            const SOCIETY_BOSSES: [(&str, [f32; 2], WeaponKind); 5] = [
                ("Oscar", [66_000.0, 10_000.0], WeaponKind::TacticalShotgun),
                ("Nisha", [-34_000.0, -12_000.0], WeaponKind::AssaultRifle),
                ("Montague", [5_000.0, 92_000.0], WeaponKind::Revolver),
                ("Valeria", [18_000.0, 34_000.0], WeaponKind::SubmachineGun),
                ("Peter Griffin", [-48_000.0, -76_000.0], WeaponKind::Shotgun),
            ];
            for (_, poi, _) in SOCIETY_BOSSES {
                let bench_xy = [poi[0] + 180.0, poi[1]];
                if !self.terrain.water(bench_xy[0], bench_xy[1]) {
                    let bz = self.terrain.floor(bench_xy[0], bench_xy[1]);
                    self.place_item(ItemKind::Pickup, [bench_xy[0], bench_xy[1], bz + ITEM_LIFT], crate::protocol::MOD_BENCH_ASSET.into(), 1);
                }
            }
            let count = SOCIETY_BOSSES.len().min(self.bots.len());
            for (i, (name, poi, weapon)) in SOCIETY_BOSSES.into_iter().take(count).enumerate() {
                if self.terrain.water(poi[0], poi[1]) {
                    continue;
                }
                let z = self.terrain.floor(poi[0], poi[1]);
                let bot = &mut self.bots[i];
                bot.body.name = name.to_string();
                bot.body.pos = [poi[0], poi[1], z];
                bot.body.phase = Phase::Ground;
                bot.body.on_ground = true;
                bot.body.health = 600.0;
                bot.body.shield = 400.0;
                bot.body.overshield = 0.0;
                bot.body.medallions = 1;
                bot.boss = true;
                bot.poi_home = Some(poi);
                bot.goal = poi;
                bot.body.inventory = crate::weapons::Inventory::default();
                let stats = weapon.stats_for(5);
                bot.body.inventory.add_item(weapon, stats.magazine, 5);
                if let Some(ammo) = stats.ammo {
                    bot.body.inventory.add_ammo(ammo, stats.ammo_pack() * 4);
                }
                for (slot, offset) in [[420.0, 0.0], [-420.0, 240.0]].into_iter().enumerate() {
                    let guard_index = SOCIETY_BOSSES.len() + i * 2 + slot;
                    let guard_xy = [poi[0] + offset[0], poi[1] + offset[1]];
                    if guard_index >= self.bots.len() || self.terrain.water(guard_xy[0], guard_xy[1]) {
                        continue;
                    }
                    let guard_weapon = if slot == 0 { WeaponKind::SubmachineGun } else { WeaponKind::AssaultRifle };
                    let guard = &mut self.bots[guard_index];
                    guard.body.name = format!("Society Guard {}", i * 2 + slot + 1);
                    guard.body.pos = [guard_xy[0], guard_xy[1], self.terrain.floor(guard_xy[0], guard_xy[1])];
                    guard.body.phase = Phase::Ground;
                    guard.body.on_ground = true;
                    guard.body.health = 100.0;
                    guard.body.shield = 75.0;
                    guard.body.overshield = 0.0;
                    guard.body.medallions = 0;
                    guard.poi_home = Some(poi);
                    guard.goal = guard_xy;
                    guard.body.inventory = crate::weapons::Inventory::default();
                    let guard_stats = guard_weapon.stats_for(2);
                    guard.body.inventory.add_item(guard_weapon, guard_stats.magazine, 2);
                    if let Some(ammo) = guard_stats.ammo {
                        guard.body.inventory.add_ammo(ammo, guard_stats.ammo_pack() * 4);
                    }
                }
            }
        }
    }

    fn extent(&self) -> f32 {
        let mut distances: Vec<f32> = self.land.iter().map(|p| distance2(*p, self.center)).collect();
        if distances.is_empty() {
            return 2_000.0;
        }
        let k = ((distances.len() - 1) as f32 * LAND_EXTENT_PERCENTILE) as usize;
        let (_, at, _) = distances.select_nth_unstable_by(k, f32::total_cmp);
        at.max(2_000.0)
    }

    fn random_land(&mut self, near: [f32; 2], within: f32) -> [f32; 2] {
        for _ in 0..LAND_TRIES {
            let angle = self.rng.range(0.0, std::f32::consts::TAU);
            let r = within * self.rng.unit().sqrt();
            let p = [near[0] + r * angle.cos(), near[1] + r * angle.sin()];
            if !self.terrain.water(p[0], p[1]) {
                return p;
            }
        }
        if self.land.is_empty() {
            return near;
        }
        self.land.iter().copied().min_by(|a, b| distance2(*a, near).total_cmp(&distance2(*b, near))).unwrap_or(near)
    }

    fn plan_bus(&mut self) -> Bus {
        let angle = self.rng.range(0.0, std::f32::consts::TAU);
        let half = self.extent() * BUS_REACH;
        let offset = self.rng.range(-0.25, 0.25) * half;
        let (dir, side) = ([angle.cos(), angle.sin()], [-angle.sin(), angle.cos()]);
        let mid = [self.center[0] + side[0] * offset, self.center[1] + side[1] * offset];
        let z = self.terrain.highest + BUS_ABOVE_PEAK;
        let from = [mid[0] - dir[0] * half, mid[1] - dir[1] * half, z];
        let to = self.bus_endpoint(from, [mid[0] + dir[0] * half, mid[1] + dir[1] * half, z]);
        Bus { from, to, progress: 0.0 }
    }

    fn bus_endpoint(&self, from: [f32; 3], to: [f32; 3]) -> [f32; 3] {
        let margin = self.terrain.map.step.max(1500.0);
        let mut coast = None;
        for sample in (0..=256).rev() {
            let progress = sample as f32 / 256.0;
            let point = [from[0] + (to[0] - from[0]) * progress, from[1] + (to[1] - from[1]) * progress, to[2]];
            if self.terrain.water(point[0], point[1]) {
                continue;
            }
            coast.get_or_insert(point);
            if [[margin, 0.0], [-margin, 0.0], [0.0, margin], [0.0, -margin]].iter().all(|offset| !self.terrain.water(point[0] + offset[0], point[1] + offset[1])) {
                return point;
            }
        }
        coast.or_else(|| self.land.iter().min_by(|a, b| distance2(**a, [to[0], to[1]]).total_cmp(&distance2(**b, [to[0], to[1]]))).map(|point| [point[0], point[1], to[2]])).unwrap_or(to)
    }

    fn plan_storm(&mut self) -> Storm {
        let mut circles = vec![(self.center, self.extent() * 1.1)];
        for (_, _, factor, _) in STORM_PHASES {
            let (c, r) = *circles.last().unwrap();
            let next_r = r * factor;
            let mut next_c = c;
            for _ in 0..LAND_TRIES {
                let angle = self.rng.range(0.0, std::f32::consts::TAU);
                let d = (r - next_r) * self.rng.unit().sqrt() * 0.8;
                let p = [c[0] + d * angle.cos(), c[1] + d * angle.sin()];
                if !self.terrain.water(p[0], p[1]) {
                    next_c = p;
                    break;
                }
            }
            circles.push((next_c, next_r));
        }
        Storm { circles, time: 0.0 }
    }

    fn new_bot(&mut self, id: u32) -> Bot {
        let mut body = Player::new(id, &crate::bot_identity::username(id));
        body.outfit = Some(crate::bot_identity::outfit(id).into());
        let personality = crate::bot_identity::Personality::for_id(id);
        Bot { body, personality, poi_home: None, boss: false, goal: [0.0; 2], drop_at: self.rng.range(0.1, 0.9), next_shot: 0.0, seen_at: None, seen_target: None, strafe: 1.0, harvest_goal: None, resource_scan_at: 0.0, detour_heading: None, loot_progress: None, blocked_loot: Vec::new() }
    }

    fn fight_gap(&mut self) -> f32 {
        MATCH_FIGHTS_SECONDS / self.settings.bots.max(1) as f32 * self.rng.range(0.6, 1.4) / self.settings.storm_speed.max(0.1)
    }

    fn spawn_item(&mut self, kind: ItemKind, pos: [f32; 3]) -> u32 {
        let z = pos[2];
        let z = if kind == ItemKind::Pickup { z + ITEM_LIFT } else { z };
        let (asset, count) = if kind == ItemKind::Pickup {
            let w = self.rng.pick(&WeaponKind::GUNS);
            let stats = self.rng.pick(&w.variants()).1;
            (stats.asset.to_string(), stats.ammo_pack())
        } else {
            (String::new(), 1)
        };
        self.place_item(kind, [pos[0], pos[1], z], asset, count)
    }

    pub(crate) fn place_item(&mut self, kind: ItemKind, pos: [f32; 3], asset: String, count: u32) -> u32 {
        let id = self.next_item;
        self.next_item += 1;
        self.items.push(Item { id, kind, pos, asset, count, opened: false });
        self.items_changed = true;
        id
    }

    pub fn storm_view(&self) -> StormView {
        self.storm.view()
    }

    pub fn medallion_zones(&self, players: &[Player]) -> Vec<[f32; 3]> {
        if !self.ch5 || self.time < WARMUP_SECONDS {
            return Vec::new();
        }
        let radius_for = |count: u8| -> f32 { [6_500.0, 6_500.0, 5_200.0, 4_000.0, 3_000.0, 2_000.0][usize::from(count.min(5))] };
        let quantize = |v: f32, step: f32| (v / step).round() * step;
        let mut zones = Vec::new();
        for b in self.bots.iter().filter(|b| b.body.alive && b.body.phase == Phase::Ground && b.body.medallions > 0) {
            let r = radius_for(b.body.medallions);
            let q = (r * 0.15).max(300.0);
            zones.push([quantize(b.body.pos[0], q), quantize(b.body.pos[1], q), r]);
        }
        for p in players.iter().filter(|p| p.alive && p.phase == Phase::Ground && p.medallions > 0) {
            let r = radius_for(p.medallions);
            let q = if p.medallions >= 5 { 50.0 } else { (r * 0.15).max(200.0) };
            zones.push([quantize(p.pos[0], q), quantize(p.pos[1], q), r]);
        }
        zones
    }

    pub fn drop_slot(&mut self, slot: crate::weapons::Slot, at: [f32; 3]) {
        let id = self.place_item(ItemKind::Pickup, [at[0] + 60.0, at[1], at[2] + ITEM_LIFT], slot.stats().asset.into(), slot.loaded);
        self.dropped_magazines.insert(id, slot.loaded);
    }

    pub fn alive(&self, players: &[Player]) -> usize {
        self.bots.iter().filter(|b| b.body.alive).count() + players.iter().filter(|p| p.alive).count()
    }

    pub fn nearest_item(&self, p: &Player) -> Option<usize> {
        if p.phase != Phase::Ground || !p.alive {
            return None;
        }
        self.items
            .iter()
            .enumerate()
            .filter(|(_, i)| !i.opened)
            .filter(|(_, i)| i.pos[2] - p.pos[2] < REACH_UP && p.pos[2] - i.pos[2] < REACH_UP)
            .map(|(k, i)| (k, distance2([i.pos[0], i.pos[1]], [p.pos[0], p.pos[1]])))
            .filter(|(_, d)| *d <= REACH)
            .filter(|(k, _)| self.terrain.can_reach_item(p.pos, &self.items[*k]))
            .min_by(|a, b| a.1.total_cmp(&b.1))
            .map(|(k, _)| k)
    }

    pub fn prompt(&self, p: &Player) -> Option<String> {
        let item = &self.items[self.nearest_item(p)?];
        Some(match item.kind {
            ItemKind::Chest => "Open chest".to_string(),
            ItemKind::AmmoBox => "Open ammo box".to_string(),
            ItemKind::Pickup if item.asset == "Athena_SocietyMedallion" => "Pick up Society Medallion".to_string(),
            ItemKind::Pickup if item.asset == crate::protocol::MOD_BENCH_ASSET => "Use Weapon Mod Bench".to_string(),
            ItemKind::Pickup => format!("Pick up {}", WeaponKind::from_asset(&item.asset).map(|w| w.display_name(self.ch5)).unwrap_or("item")),
        })
    }

    #[cfg(test)]
    fn give_weapon(&mut self, p: &mut Player, kind: WeaponKind, ammo_packs: u32) -> String {
        self.give_item(p, kind, ammo_packs, kind.stats().magazine, crate::weapons::rarity_from_asset(kind.stats().asset))
    }

    fn give_item(&mut self, p: &mut Player, kind: WeaponKind, ammo_packs: u32, loaded: u32, rarity: u8) -> String {
        let stats = kind.stats_for(rarity);
        if let Some(dropped) = p.inventory.add_item(kind, loaded, rarity) {
            let at = [p.pos[0] + 60.0, p.pos[1], p.pos[2] + ITEM_LIFT];
            let item = self.place_item(ItemKind::Pickup, at, dropped.stats().asset.to_string(), dropped.loaded);
            self.dropped_magazines.insert(item, dropped.loaded);
        }
        if let Some(ammo) = stats.ammo {
            p.inventory.add_ammo(ammo, stats.ammo_pack() * ammo_packs);
        }
        kind.display_name(self.ch5).to_string()
    }

    pub fn interact(&mut self, p: &mut Player) -> Pickup {
        let Some(k) = self.nearest_item(p) else { return Pickup::Nothing };
        self.interact_with(p, k)
    }

    fn interact_with(&mut self, p: &mut Player, k: usize) -> Pickup {
        let item = self.items[k].clone();
        let mut got = Vec::new();
        match item.kind {
            ItemKind::Chest => {
                self.items[k].opened = true;
                let weapon = self.rng.pick(&WeaponKind::GUNS);
                let (_, stats) = self.rng.pick(&weapon.variants());
                self.place_item(ItemKind::Pickup, [item.pos[0] - 80.0, item.pos[1], item.pos[2] + ITEM_LIFT], stats.asset.into(), stats.ammo_pack() * 2);
                got.push("Chest opened".to_string());
                let heal = self.rng.pick(&[WeaponKind::Bandage, WeaponKind::Medkit, WeaponKind::ShieldPotion]);
                self.place_item(ItemKind::Pickup, [item.pos[0] + 80.0, item.pos[1], item.pos[2] + ITEM_LIFT], heal.stats().asset.into(), if heal == WeaponKind::Bandage { 5 } else { 1 });
                if !self.zero_build {
                    let material = self.rng.pick(&crate::build::Material::ALL);
                    let have = &mut p.materials[material.index()];
                    let added = crate::protocol::CHEST_MATERIAL_REWARD.min(999u32.saturating_sub(*have));
                    *have += added;
                    if added > 0 {
                        got.push(format!("{} +{added}", material.name()));
                    }
                }
            }
            ItemKind::AmmoBox => {
                self.items[k].opened = true;
                for _ in 0..2 {
                    let ammo = self.rng.pick(&Ammo::ALL);
                    let n = if ammo == Ammo::Shells { 8 } else { 30 };
                    p.inventory.add_ammo(ammo, n);
                    got.push(format!("{} +{n}", ammo.name()));
                }
            }
            ItemKind::Pickup if item.asset == "Athena_SocietyMedallion" => {
                self.items.remove(k);
                p.medallions = (p.medallions + 1).min(5);
                got.push(format!("Society Medallion ({}/5)", p.medallions));
            }
            ItemKind::Pickup if item.asset == crate::protocol::MOD_BENCH_ASSET => {
                if !self.ch5 {
                    return Pickup::Nothing;
                }
                let selected = p.inventory.selected;
                let Some(slot) = selected.checked_sub(1).and_then(|idx| p.inventory.slots.get_mut(idx)).and_then(Option::as_mut).filter(|slot| slot.stats().ammo.is_some()) else {
                    return Pickup::Opened(vec!["Equip a weapon to use the Mod Bench".to_string()]);
                };
                if slot.rarity >= 5 || (slot.rarity == 4 && slot.loaded >= slot.stats().magazine) {
                    return Pickup::Opened(vec!["Weapon already fully modded".to_string()]);
                }
                slot.rarity = slot.rarity.max(4);
                slot.loaded = slot.kind.stats_for(slot.rarity).magazine;
                return Pickup::Opened(vec![format!("Modded {} (Legendary)", slot.kind.display_name(true))]);
            }
            ItemKind::Pickup => {
                if WeaponKind::from_asset(&item.asset).is_none() { return Pickup::Nothing }
                self.items.remove(k);
                if let Some(weapon) = WeaponKind::from_asset(&item.asset) {
                    let rarity = crate::weapons::rarity_from_asset(&item.asset);
                    if let Some(loaded) = self.dropped_magazines.remove(&item.id) {
                        got.push(self.give_item(p, weapon, 0, loaded, rarity));
                    } else {
                        got.push(self.give_item(p, weapon, 0, if weapon.healing().is_some() { item.count } else { weapon.stats_for(rarity).magazine }, rarity));
                        if let Some(ammo) = weapon.stats().ammo {
                            p.inventory.add_ammo(ammo, item.count);
                        }
                    }
                }
            }
        }
        self.items_changed = true;
        Pickup::Opened(got)
    }

    pub fn fire(&mut self, shooter: &mut Player, stats: &Stats, origin: [f32; 3], dir: [f32; 3]) -> Shot {
        let len = (dir[0] * dir[0] + dir[1] * dir[1] + dir[2] * dir[2]).sqrt().max(1e-6);
        let dir = [dir[0] / len, dir[1] / len, dir[2] / len];
        let eye = shooter.eye();
        let reach = stats.range + distance3(origin, eye);
        let mut best: Option<(usize, f32)> = None;
        for (i, b) in self.bots.iter().enumerate() {
            if !b.body.alive || b.body.phase == Phase::Bus {
                continue;
            }
            if let Some(t) = ray_capsule(origin, dir, reach, b.body.pos, HEIGHT, RADIUS) {
                if best.is_none_or(|(_, bt)| t < bt) {
                    best = Some((i, t));
                }
            }
        }
        let miss = Shot { hit: None, damage: 0.0, eliminated: false };
        let Some((i, t)) = best else { return miss };
        let point = along(origin, dir, t);
        let distance = distance3(eye, point);
        if distance > stats.range || !self.terrain.clear_line(origin, point) {
            return miss;
        }
        let damage = stats.damage_at(distance);
        let now = self.time;
        let bot = &mut self.bots[i];
        bot.seen_at.get_or_insert(now);
        let eliminated = bot.body.damage(damage, false, now);
        let id = bot.body.id;
        if eliminated {
            shooter.kills += 1;
            self.drop_loot(i);
            self.pending.push(ServerMessage::Eliminated { victim: id, by: Some(shooter.id), cause: Cause::Player });
        }
        Shot { hit: Some(id), damage, eliminated }
    }

    /// The admin's "eliminate every bot": all of them, credited to `by`.
    pub fn eliminate_bots(&mut self, by: &mut Player) -> u32 {
        let now = self.time;
        let mut count = 0;
        for b in self.bots.iter_mut().filter(|b| b.body.alive) {
            b.body.damage(f32::MAX, true, now);
            self.pending.push(ServerMessage::Eliminated { victim: b.body.id, by: Some(by.id), cause: Cause::Player });
            count += 1;
        }
        by.kills += count;
        count
    }

    fn drop_loot(&mut self, bot: usize) {
        let body = &self.bots[bot].body;
        let at = [body.pos[0], body.pos[1], body.pos[2] + ITEM_LIFT];
        let medallions = body.medallions;
        if let Some(slot) = body.inventory.slot().copied().or_else(|| body.inventory.slots.into_iter().flatten().next()) {
            let item = self.place_item(ItemKind::Pickup, at, slot.stats().asset.to_string(), slot.loaded);
            self.dropped_magazines.insert(item, slot.loaded);
        }
        for k in 0..medallions {
            self.place_item(ItemKind::Pickup, [at[0] - 55.0 - k as f32 * 35.0, at[1] + 35.0, at[2]], "Athena_SocietyMedallion".into(), 1);
        }
    }

    fn eliminate_player(&mut self, p: &mut Player, by: Option<u32>, cause: Cause, alive_before: usize) {
        p.alive = false;
        p.place = Some(alive_before as u32);
        p.eliminated_by = Some(match (cause, by) {
            (Cause::Storm, _) => "the storm".to_string(),
            (_, Some(id)) => self.bots.iter().find(|b| b.body.id == id).map(|b| b.body.name.clone()).unwrap_or_else(|| format!("#{id}")),
            _ => "a fall".to_string(),
        });
        self.pending.push(ServerMessage::Eliminated { victim: p.id, by, cause });
    }

    fn step_bus(&mut self, dt: f32, players: &mut [Player]) {
        if self.time < WARMUP_SECONDS {
            return;
        }
        let length = self.bus.length().max(1.0);
        self.bus.progress = (self.bus.progress + BUS_SPEED * dt / length).min(1.0);
        let at = self.bus.pos();
        for p in players.iter_mut() {
            if p.phase == Phase::Warmup {
                p.enter_bus(at);
            }
            p.ride(at);
            if self.bus.done() {
                p.jump_out();
            }
        }
        for i in 0..self.bots.len() {
            let b = &mut self.bots[i];
            if b.body.phase == Phase::Warmup {
                b.body.enter_bus(at);
            }
            b.body.ride(at);
            if b.body.phase == Phase::Bus && (self.bus.progress >= b.drop_at || self.bus.done()) {
                b.body.jump_out();
                b.body.yaw = self.bus.yaw() + 90.0 * if self.rng.unit() < 0.5 { 1.0 } else { -1.0 };
                let goal = self.random_land([at[0], at[1]], DROP_SPREAD);
                self.bots[i].goal = goal;
            }
        }
    }

    #[cfg(test)]
    fn bot_loot_goal(&self, body: &Player, storm: &StormView) -> Option<[f32; 2]> {
        self.bot_loot_item(body, storm).map(|item| [item.pos[0], item.pos[1]])
    }

    fn bot_loot_item(&self, body: &Player, storm: &StormView) -> Option<&Item> {
        let weapon = body.inventory.slots.iter().flatten().find(|slot| slot.stats().ammo.is_some());
        let stats = weapon.map(|slot| slot.stats()).unwrap_or_else(|| WeaponKind::Pickaxe.stats());
        let needs_ammo = stats.ammo.is_none_or(|ammo| body.inventory.reserve(ammo) < stats.ammo_pack());
        let needs_materials = !self.zero_build && body.materials.iter().sum::<u32>() < 30;
        let needs_healing = body.health < 100.0 || body.shield < 100.0;
        if !needs_ammo && !needs_materials && !needs_healing {
            return None;
        }
        let blocked = self.bots.iter().find(|bot| bot.body.id == body.id).map(|bot| bot.blocked_loot.as_slice()).unwrap_or(&[]);
        self.items.iter()
            .filter(|item| !item.opened)
            .filter(|item| !blocked.iter().any(|(id, expires)| *id == item.id && self.time < *expires))
            .filter(|item| distance3(body.pos, item.pos) <= if weapon.is_none() { 6_000.0 } else { 2_000.0 })
            .filter(|item| !Storm::outside(storm, item.pos))
            .filter(|item| match item.kind {
                ItemKind::Chest => needs_ammo || needs_materials,
                ItemKind::AmmoBox => weapon.is_some() && needs_ammo,
                ItemKind::Pickup => WeaponKind::from_asset(&item.asset).is_some_and(|kind| {
                    if item.count == 0 { return false }
                    if let Some((_, amount, cap, shields)) = kind.healing() {
                        return ((amount > 0.0 && body.health < cap) || (shields > 0.0 && body.shield < 100.0))
                            && (body.inventory.slots.iter().any(Option::is_none)
                                || body.inventory.slots.iter().flatten().any(|slot| slot.kind == kind && slot.loaded < kind.stats().magazine));
                    }
                    needs_ammo && kind.stats().ammo.is_some()
                }),
            })
            .filter(|item| self.terrain.clear_line(body.eye(), [item.pos[0], item.pos[1], item.pos[2] + HEIGHT * 0.5]))
            .min_by(|a, b| distance3(body.pos, a.pos).total_cmp(&distance3(body.pos, b.pos)))
    }

    fn bot_loot_target(&mut self, index: usize, storm: &StormView) -> Option<[f32; 2]> {
        self.bots[index].blocked_loot.retain(|(_, expires)| self.time < *expires);
        for _ in 0..2 {
            let Some((id, position)) = self.bot_loot_item(&self.bots[index].body, storm).map(|item| (item.id, item.pos)) else {
                self.bots[index].loot_progress = None;
                return None;
            };
            let distance = distance3(self.bots[index].body.pos, position);
            let bot = &mut self.bots[index];
            match bot.loot_progress {
                Some((previous, best, since)) if previous == id && distance > best - 50.0 => {
                    if self.time - since >= 4.0 {
                        if bot.blocked_loot.len() >= 8 { bot.blocked_loot.remove(0); }
                        bot.blocked_loot.push((id, self.time + 20.0));
                        bot.loot_progress = None;
                        continue;
                    }
                }
                _ => bot.loot_progress = Some((id, distance, self.time)),
            }
            return Some([position[0], position[1]]);
        }
        None
    }

    fn bot_resource_goal(&self, body: &Player, storm: &StormView) -> Option<[f32; 3]> {
        let solid = self.terrain.solid.as_ref()?.borrow();
        let origin = body.eye();
        (0..16).filter_map(|direction| {
            let angle = direction as f32 * std::f32::consts::TAU / 16.0;
            let end = [origin[0] + angle.cos() * 1500.0, origin[1] + angle.sin() * 1500.0, origin[2]];
            let hit = solid.segment_hit(origin, end)?;
            if hit.tag != 0 || hit.harvest.is_none() { return None }
            let target = [origin[0] + (end[0] - origin[0]) * hit.t, origin[1] + (end[1] - origin[1]) * hit.t, origin[2]];
            (!outside_storm_soon(storm, target)).then_some(target)
        }).min_by(|a, b| distance3(origin, *a).total_cmp(&distance3(origin, *b)))
    }

    fn bot_gather(&mut self, index: usize) {
        let body = &self.bots[index].body;
        let Some(goal) = self.bots[index].harvest_goal else { return };
        if !body.alive || body.phase != Phase::Ground || body.inventory.current() != WeaponKind::Pickaxe { return }
        let origin = body.eye();
        let distance = distance3(origin, goal);
        let range = WeaponKind::Pickaxe.stats().range;
        if distance < 1.0 || distance > range { return }
        let end = std::array::from_fn(|axis| origin[axis] + (goal[axis] - origin[axis]) * (range / distance));
        let hit = self.terrain.solid.as_ref().and_then(|solid| solid.borrow().segment_hit(origin, end));
        let Some(hit) = hit.filter(|hit| hit.tag == 0 && hit.harvest.is_some_and(|material| material < 3)) else {
            self.bots[index].harvest_goal = None;
            return;
        };
        let body = &mut self.bots[index].body;
        if body.inventory.try_fire().is_some() {
            if self.terrain.solid.as_ref().is_some_and(|world| world.borrow_mut().damage_prop(hit, crate::game::PICKAXE_STRUCTURE_DAMAGE)) {
                let material = hit.harvest.unwrap() as usize;
                let materials = &mut body.materials[material];
                *materials = materials.saturating_add(crate::game::HARVEST[material]).min(999);
            }
        }
    }

    fn bot_weapon_slot(body: &Player, distance: f32) -> Option<usize> {
        body.inventory.slots.iter().enumerate().filter_map(|(index, slot)| {
            let slot = slot.as_ref()?;
            let stats = slot.stats();
            let reserve = body.inventory.reserve(stats.ammo?);
            if slot.loaded == 0 && reserve == 0 { return None }
            let range_factor = if distance <= stats.range { 1.0 } else { 0.05 };
            let loaded_factor = if slot.loaded > 0 { 1.0 } else { 0.1 };
            Some((index + 1, stats.damage_at(distance) * stats.rate * range_factor * loaded_factor))
        }).max_by(|a, b| a.1.total_cmp(&b.1)).map(|(index, _)| index)
    }

    fn bot_heal(&mut self, index: usize, threatened: bool) -> bool {
        let body = &self.bots[index].body;
        if threatened || !body.alive || body.phase != Phase::Ground || self.time - body.hurt_at < 3.0 {
            self.bots[index].body.inventory.using = None;
            return false;
        }
        let slot = body.inventory.slots.iter().enumerate().filter_map(|(slot, item)| {
            let item = item.as_ref().filter(|item| item.loaded > 0)?;
            let (duration, amount, cap, shields) = item.kind.healing()?;
            let restored = amount.min((cap - body.health).max(0.0)) * 2.0 + shields.min((100.0 - body.shield).max(0.0));
            (restored > 0.0).then_some((slot + 1, restored / duration))
        }).max_by(|a, b| a.1.total_cmp(&b.1)).map(|(slot, _)| slot);
        let Some(slot) = slot else { return false };
        let home = self.bots[index].poi_home;
        let bot_threat = self.bots.iter().enumerate().any(|(other, bot)| other != index
            && bot.body.alive && bot.body.phase == Phase::Ground
            && (home.is_none() || bot.poi_home != home)
            && distance3(body.eye(), bot.body.eye()) < self.combat_for(other).0
            && self.terrain.clear_line(body.eye(), bot.body.eye()));
        if bot_threat {
            self.bots[index].body.inventory.using = None;
            return false;
        }
        if body.inventory.using.is_some() { return true }
        let body = &mut self.bots[index].body;
        body.inventory.select(slot);
        body.inventory.start_use(body.health, body.shield)
    }

    fn bot_input(&mut self, i: usize, storm: &StormView, players: &[Player]) -> (Input, Option<usize>) {
        let combat = self.combat_for(i);
        if self.bots[i].body.phase == Phase::Ground && outside_storm_soon(storm, self.bots[i].body.pos) {
            self.bots[i].loot_progress = None;
            self.bots[i].harvest_goal = None;
            self.bots[i].seen_at = None;
            self.bots[i].seen_target = None;
            self.bots[i].body.inventory.using = None;
            if outside_storm_soon(storm, [self.bots[i].goal[0], self.bots[i].goal[1], self.bots[i].body.pos[2]]) {
                self.bots[i].goal = self.random_land(storm.next_center, storm.next_radius * 0.5);
            }
            let goal = self.bots[i].goal;
            let body = &mut self.bots[i].body;
            body.yaw = (goal[1] - body.pos[1]).atan2(goal[0] - body.pos[0]).to_degrees();
            return (Input { forward: 1.0, sprint: true, ..Input::default() }, None);
        }
        let nearby_threat = players.iter().enumerate()
            .filter(|(_, player)| self.bots[i].body.phase == Phase::Ground && player.alive && player.phase == Phase::Ground)
            .map(|(index, player)| (index, distance3(player.eye(), self.bots[i].body.eye())))
            .filter(|(_, distance)| *distance < combat.0)
            .min_by(|a, b| a.1.total_cmp(&b.1));
        let visible_threat = players.iter().enumerate()
            .filter(|(_, player)| self.bots[i].body.phase == Phase::Ground && player.alive && player.phase == Phase::Ground)
            .map(|(index, player)| (index, distance3(player.eye(), self.bots[i].body.eye())))
            .filter(|(_, distance)| *distance < combat.0)
            .filter(|(index, _)| self.terrain.clear_line(self.bots[i].body.eye(), players[*index].eye()))
            .min_by(|a, b| a.1.total_cmp(&b.1));
        let visible_target = visible_threat.map(|(index, _)| players[index].id);
        if self.bots[i].seen_target != visible_target {
            self.bots[i].seen_at = None;
            self.bots[i].seen_target = visible_target;
        }
        let selected_threat = visible_threat.or(nearby_threat);
        if self.bot_heal(i, visible_threat.is_some()) {
            self.bots[i].loot_progress = None;
            self.bots[i].harvest_goal = None;
            self.bots[i].seen_at = None;
            self.bots[i].seen_target = None;
            if self.ch5 {
                if self.rng.unit() < 0.03 {
                    self.bots[i].strafe = -self.bots[i].strafe;
                }
                return (Input { right: self.bots[i].strafe * 0.75, ..Input::default() }, None);
            }
            return (Input::default(), None);
        }
        if nearby_threat.is_none() && self.bots[i].body.alive && self.bots[i].body.phase == Phase::Ground
            && self.bots[i].body.inventory.slots.iter().flatten().all(|slot| slot.stats().ammo.is_none())
            && !outside_storm_soon(storm, self.bots[i].body.pos) {
            if let Some(goal) = self.bot_loot_target(i, storm) {
                let body = &mut self.bots[i].body;
                body.yaw = (goal[1] - body.pos[1]).atan2(goal[0] - body.pos[0]).to_degrees();
                return (Input { forward: if distance2(goal, [body.pos[0], body.pos[1]]) > REACH * 0.8 { 1.0 } else { 0.0 }, ..Input::default() }, None);
            }
        }
        let gathering = !self.zero_build && self.bots[i].body.alive && self.bots[i].body.phase == Phase::Ground
            && nearby_threat.is_none()
            && self.bots[i].body.materials.iter().sum::<u32>() < 30
            && self.time - self.bots[i].body.hurt_at > 2.0 && !outside_storm_soon(storm, self.bots[i].body.pos);
        if gathering && self.time >= self.bots[i].resource_scan_at {
            self.bots[i].harvest_goal = self.bot_resource_goal(&self.bots[i].body, storm);
            self.bots[i].resource_scan_at = self.time + 1.0;
        }
        if gathering {
            if let Some(goal) = self.bots[i].harvest_goal {
                let body = &mut self.bots[i].body;
                let delta = [goal[0] - body.pos[0], goal[1] - body.pos[1]];
                body.yaw = delta[1].atan2(delta[0]).to_degrees();
                body.inventory.select(0);
                return (Input { forward: if delta[0].hypot(delta[1]) > WeaponKind::Pickaxe.stats().range * 0.8 { 1.0 } else { 0.0 }, ..Input::default() }, None);
            }
            if let Some(goal) = self.bot_loot_target(i, storm) {
                let body = &mut self.bots[i].body;
                let delta = [goal[0] - body.pos[0], goal[1] - body.pos[1]];
                body.yaw = delta[1].atan2(delta[0]).to_degrees();
                return (Input { forward: if delta[0].hypot(delta[1]) > REACH * 0.8 { 1.0 } else { 0.0 }, ..Input::default() }, None);
            }
        } else {
            self.bots[i].harvest_goal = None;
        }
        let distance = selected_threat.map(|(_, distance)| distance).unwrap_or(1000.0);
        if let Some(slot) = Self::bot_weapon_slot(&self.bots[i].body, distance) {
            self.bots[i].body.inventory.select(slot);
            if self.bots[i].body.inventory.slot().is_some_and(|weapon| weapon.loaded == 0) {
                self.bots[i].body.inventory.reload();
            }
        }
        let body = self.bots[i].body.clone();
        let can_fight = body.inventory.stats().ammo.is_some_and(|ammo|
            body.inventory.slot().is_some_and(|slot| slot.loaded > 0) || body.inventory.reserve(ammo) > 0);
        let mut input = Input::default();
        if let Some((k, d)) = selected_threat.filter(|_| can_fight) {
            self.bots[i].loot_progress = None;
            let p = &players[k];
            self.bots[i].body.yaw = (p.pos[1] - body.pos[1]).atan2(p.pos[0] - body.pos[0]).to_degrees();
            let visible = visible_threat.is_some_and(|(index, _)| index == k);
            let close = if self.bots[i].personality == crate::bot_identity::Personality::Sweaty { BOT_CLOSE * 0.75 } else { BOT_CLOSE };
            let flip_rate = if self.zero_build { 0.045 } else { 0.02 };
            if visible {
                if d > close {
                    input.forward = 1.0;
                    input.sprint = self.ch5 && d > close * 1.4;
                } else {
                    if self.rng.unit() < flip_rate {
                        self.bots[i].strafe = -self.bots[i].strafe;
                    }
                    input.right = self.bots[i].strafe;
                }
            } else {
                if self.rng.unit() < 0.04 {
                    self.bots[i].strafe = -self.bots[i].strafe;
                }
                input.right = self.bots[i].strafe;
                if d > close * 1.5 {
                    input.forward = 0.35;
                    input.sprint = self.ch5 && body.health + body.shield + body.overshield < 65.0;
                }
            }
            let stats = body.inventory.stats();
            let preferred = match body.inventory.current() {
                WeaponKind::Shotgun | WeaponKind::TacticalShotgun => 500.0,
                WeaponKind::SubmachineGun => 1000.0,
                _ => 2000.0,
            } * if self.bots[i].personality == crate::bot_identity::Personality::Sweaty { 0.75 } else { 1.0 };
            let ammunition = body.inventory.slot().map_or(0.0, |slot| slot.loaded as f32 / stats.magazine.max(1) as f32);
            let ready = self.bots[i].seen_at.map_or(0.0, |at| ((self.time - at) / combat.2.max(0.01)).clamp(0.0, 1.0));
            let features = crate::bot_policy::features(d, preferred, stats.range, body.health, body.shield + body.overshield, ammunition, ready, self.time - body.hurt_at);
            let policy_tick = self.policy_tick();
            if visible {
                let action = if self.bot_policy.enabled {
                    self.bot_policy.request(body.id, features, policy_tick)
                } else {
                    crate::bot_policy::infer(&features)
                };
                if let Some(movement) = action.and_then(|action| crate::bot_policy::movement(action, self.bots[i].strafe)) {
                    input.forward = movement[0];
                    input.right = movement[1];
                }
                return (input, Some(k));
            }
            return (input, None);
        }
        self.bots[i].seen_at = None;
        if self.bots[i].body.emote_started_at.is_some() {
            return (Input::default(), None);
        }
        if body.phase == Phase::Ground {
            let outside_next = distance2([body.pos[0], body.pos[1]], storm.next_center) > storm.next_radius * 0.8;
            let goal_outside = distance2(self.bots[i].goal, storm.next_center) > storm.next_radius * 0.8;
            let poi_guard = self.bots[i].poi_home.filter(|home| distance2(*home, storm.next_center) <= storm.next_radius * 0.85);
            if outside_next && goal_outside {
                self.bots[i].goal = self.random_land(storm.next_center, storm.next_radius * 0.5);
            } else if distance2([body.pos[0], body.pos[1]], self.bots[i].goal) < 150.0 {
                self.bots[i].goal = if let Some(home) = poi_guard {
                    self.random_land(home, 2_400.0)
                } else {
                    self.random_land([body.pos[0], body.pos[1]], BOT_WANDER)
                };
            }
            if !outside_next {
                if let Some(goal) = self.bot_loot_target(i, storm) {
                    if poi_guard.is_none_or(|home| distance2(goal, home) <= 2_800.0) {
                        self.bots[i].goal = goal;
                    }
                }
            }
        }
        let goal = self.bots[i].goal;
        let (dx, dy) = (goal[0] - body.pos[0], goal[1] - body.pos[1]);
        if (dx * dx + dy * dy).sqrt() > 100.0 {
            self.bots[i].body.yaw = dy.atan2(dx).to_degrees();
            input.forward = 1.0;
        }
        input.sprint = outside_storm_soon(storm, body.pos);
        (input, None)
    }

    fn bot_shoot(&mut self, i: usize, target: &mut Player, alive_before: usize) {
        let combat = self.combat_for(i);
        let now = self.time;
        let bot = &mut self.bots[i];
        let seen = *bot.seen_at.get_or_insert(now);
        if now - seen < combat.2 || now < bot.next_shot {
            return;
        }
        let stats = bot.body.inventory.stats();
        let d = distance3(bot.body.eye(), target.eye());
        if d > stats.range || !self.terrain.clear_line(bot.body.eye(), target.eye()) {
            return;
        }
        let Some(stats) = bot.body.inventory.try_fire() else { return };
        bot.next_shot = now + (1.0 / stats.rate).max(BOT_SHOT_GAP) * self.rng.range(0.8, 1.4);
        let across = crate::bot_policy::across_speed([bot.body.pos[0], bot.body.pos[1]], [target.pos[0], target.pos[1]], [target.vel[0], target.vel[1]]);
        let chance = combat.1 * (1.0 - 0.6 * d / combat.0) * crate::bot_policy::steadiness(bot.body.vel[0].hypot(bot.body.vel[1]), across);
        if self.rng.unit() >= chance {
            return;
        }
        let id = bot.body.id;
        if target.damage(stats.damage_at(d), false, now) {
            self.eliminate_player(target, Some(id), Cause::Bot, alive_before);
            self.bots[i].celebrate(now);
        }
    }

    fn steer_bot(&mut self, index: usize, input: &mut Input) {
        let body = &self.bots[index].body;
        if body.phase != Phase::Ground || !body.on_ground || input.forward.abs() + input.right.abs() < 0.01 {
            self.bots[index].detour_heading = None;
            return;
        }
        let position = body.pos;
        let id = body.id;
        let (sin, cos) = body.yaw.to_radians().sin_cos();
        let terrain = &self.terrain;
        let clear = |forward: f32, right: f32, raised: f32| {
            let length = forward.hypot(right).max(1.0);
            let x = position[0] + (cos * forward - sin * right) * 160.0 / length;
            let y = position[1] + (sin * forward + cos * right) * 160.0 / length;
            let from = [position[0], position[1], position[2] + raised];
            let floor = terrain.floor_under(x, y, from[2]);
            !terrain.water(x, y) && floor >= position[2] - crate::build::STOREY
                && floor <= from[2] + crate::player::STEP_UP && !terrain.wall_between(from, x, y)
        };
        if let Some(heading) = self.bots[index].detour_heading {
            let length = input.forward.hypot(input.right).max(1.0);
            let x = position[0] + (cos * input.forward - sin * input.right) * 512.0 / length;
            let y = position[1] + (sin * input.forward + cos * input.right) * 512.0 / length;
            if clear(input.forward, input.right, 0.0) && !terrain.wall_between(position, x, y) {
                self.bots[index].detour_heading = None;
            } else {
                let forward = heading[0] * cos + heading[1] * sin;
                let right = -heading[0] * sin + heading[1] * cos;
                if clear(forward, right, 0.0) {
                    input.forward = forward;
                    input.right = right;
                    return;
                }
                self.bots[index].detour_heading = None;
            }
        }
        if clear(input.forward, input.right, 0.0) { return }
        if clear(input.forward, input.right, 100.0) {
            input.jump = true;
            return;
        }
        let side = if id % 2 == 0 { 1.0 } else { -1.0 };
        let (forward, right) = (input.forward, input.right);
        for turn in [side, -side] {
            let alternative = (-right * turn, forward * turn);
            if clear(alternative.0, alternative.1, 0.0) {
                input.forward = alternative.0;
                input.right = alternative.1;
                let length = alternative.0.hypot(alternative.1).max(1.0);
                self.bots[index].detour_heading = Some([(cos * alternative.0 - sin * alternative.1) / length, (sin * alternative.0 + cos * alternative.1) / length]);
                return;
            }
        }
        let backwards = clear(-forward, -right, 0.0);
        input.forward = if backwards { -forward } else { 0.0 };
        input.right = if backwards { -right } else { 0.0 };
    }

    fn step_bots(&mut self, dt: f32, storm: &StormView, players: &mut [Player]) {
        let policy_tick = self.policy_tick();
        self.bot_policy.begin_tick(policy_tick);
        for i in 0..self.bots.len() {
            if !self.bots[i].body.alive {
                continue;
            }
            self.bots[i].body.advance_emote(self.time);
            if self.bots[i].body.phase == Phase::Warmup {
                if self.bots[i].body.emote_started_at.is_none() && self.rng.unit() < 0.015 {
                    self.bots[i].celebrate(self.time);
                }
                continue;
            }
            if self.bots[i].body.phase == Phase::Bus {
                continue;
            }
            let (mut input, target) = self.bot_input(i, storm, players);
            self.steer_bot(i, &mut input);
            let terrain = &self.terrain;
            let is_boss = self.bots[i].boss;
            let body = &mut self.bots[i].body;
            body.inventory.tick(dt);
            let carried_medallions = body.medallions;
            if is_boss { body.medallions = 0; }
            body.update(&input, dt, terrain);
            if is_boss { body.medallions = carried_medallions; }
            body.inventory.tick_use(&mut body.health, &mut body.shield, dt);
            if is_boss && body.since_hurt >= 3.5 {
                body.shield = (body.shield + 18.0 * dt).min(400.0);
            }
            self.bot_gather(i);
            if target.is_none() && self.bots[i].body.phase == Phase::Ground && self.bots[i].body.inventory.using.is_none() {
                let body = &self.bots[i].body;
                let loot = self.bot_loot_item(body, storm).filter(|item| {
                    (item.pos[2] - body.pos[2]).abs() < REACH_UP
                        && distance2([item.pos[0], item.pos[1]], [body.pos[0], body.pos[1]]) <= REACH
                        && self.terrain.can_reach_item(body.pos, item)
                }).map(|item| item.id);
                if let Some(index) = loot.and_then(|id| self.items.iter().position(|item| item.id == id)) {
                    let mut body = body.clone();
                    self.interact_with(&mut body, index);
                    self.bots[i].body = body;
                }
            }
            if let Some(k) = target {
                let alive = self.alive(players);
                self.bot_shoot(i, &mut players[k], alive);
            }
        }
    }

    fn step_storm(&mut self, dt: f32, storm: &StormView, players: &mut [Player]) {
        let now = self.time;
        for i in 0..self.bots.len() {
            let b = &mut self.bots[i].body;
            if b.alive && !matches!(b.phase, Phase::Bus | Phase::Warmup) && Storm::outside(storm, b.pos) && b.damage(storm.damage * dt, true, now) {
                let id = b.id;
                self.pending.push(ServerMessage::Eliminated { victim: id, by: None, cause: Cause::Storm });
            }
        }
        let alive = self.alive(players);
        for p in players.iter_mut() {
            if p.alive && !matches!(p.phase, Phase::Bus | Phase::Warmup) && Storm::outside(storm, p.pos) {
                if p.damage(storm.damage * dt, true, now) {
                    self.eliminate_player(p, None, Cause::Storm, alive);
                }
            }
        }
    }

    fn step_fights(&mut self) {
        if self.time < self.next_fight {
            return;
        }
        self.next_fight = self.time + 0.1;
        let landed: Vec<usize> = (0..self.bots.len()).filter(|&i| self.bots[i].body.alive && self.bots[i].body.phase == Phase::Ground && self.bots[i].seen_at.is_none()).collect();
        if landed.len() < 2 {
            return;
        }
        for &killer in &landed {
            let combat = self.combat_for(killer);
            let attacker = &self.bots[killer];
            if !attacker.body.alive || attacker.body.emote_started_at.is_some() || self.time < attacker.next_shot {
                continue;
            }
            let eye = attacker.body.eye();
            let stats = attacker.body.inventory.stats();
            let home = attacker.poi_home;
            let victim = landed.iter().copied().filter(|&v| v != killer && self.bots[v].body.alive)
                .filter(|&v| home.is_none() || self.bots[v].poi_home != home)
                .filter(|&v| distance3(eye, self.bots[v].body.eye()) < combat.0.min(stats.range))
                .filter(|&v| self.terrain.clear_line(eye, self.bots[v].body.eye()))
                .min_by(|&a, &b| distance3(self.bots[a].body.eye(), eye).total_cmp(&distance3(self.bots[b].body.eye(), eye)));
            let Some(v) = victim else { continue };
            let now = self.time;
            if attacker.next_shot == 0.0 {
                self.bots[killer].next_shot = now + combat.2;
                continue;
            }
            let distance = distance3(eye, self.bots[v].body.eye());
            let Some(stats) = self.bots[killer].body.inventory.try_fire() else { continue };
            self.bots[killer].next_shot = now + (1.0 / stats.rate).max(BOT_SHOT_GAP) * self.rng.range(0.8, 1.4);
            let target = self.bots[v].body.pos;
            self.bots[killer].body.yaw = (target[1] - eye[1]).atan2(target[0] - eye[0]).to_degrees();
            let chance = combat.1 * (1.0 - 0.6 * distance / combat.0);
            if self.rng.unit() < chance && self.bots[v].body.damage(stats.damage_at(distance), false, now) {
                self.bots[killer].body.kills += 1;
                self.bots[killer].celebrate(now);
                self.drop_loot(v);
                let (victim, by) = (self.bots[v].body.id, self.bots[killer].body.id);
                self.pending.push(ServerMessage::Eliminated { victim, by: Some(by), cause: Cause::Bot });
            }
        }
    }

    pub fn actors(&self, players: &[Player]) -> Vec<crate::bridge::Actor> {
        let bots = self.bots.iter().map(|b| &b.body).filter(|b| b.phase != Phase::Bus).map(|b| {
            let mut actor = b.actor(ActorKind::Bot);
            actor.outfit = Some(crate::bot_identity::outfit(b.id).into());
            if b.phase == Phase::Warmup && b.emote_started_at.is_none() { actor.pose = crate::characters::IDLE; }
            if b.emote_started_at.is_some() { actor.held = None; }
            actor
        });
        let humans = players.iter().filter(|p| p.phase != Phase::Bus).map(|p| p.actor(ActorKind::Player));
        bots.chain(humans).collect()
    }

    fn step_falls(&mut self, players: &mut [Player]) {
        for index in 0..players.len() {
            let alive = self.alive(players);
            let player = &mut players[index];
            let amount = player.take_fall_damage();
            if player.damage(amount, true, self.time) {
                self.eliminate_player(player, None, Cause::Fall, alive);
            }
        }
        for index in 0..self.bots.len() {
            let player = &mut self.bots[index].body;
            let amount = player.take_fall_damage();
            if player.damage(amount, true, self.time) {
                let victim = player.id;
                self.pending.push(ServerMessage::Eliminated { victim, by: None, cause: Cause::Fall });
                self.drop_loot(index);
            }
        }
    }

    pub fn step(&mut self, dt: f32, players: &mut [Player]) -> Vec<ServerMessage> {
        let dt = dt.clamp(0.0, 0.25);
        if self.ended.is_some() {
            return std::mem::take(&mut self.pending);
        }
        self.time += dt;
        self.tick += 1;
        let storm = if self.buildfight {
            let safe = StormView {
                center: [0.0, 0.0],
                radius: 1_000_000.0,
                next_center: [0.0, 0.0],
                next_radius: 1_000_000.0,
                phase: 0,
                shrinking: false,
                ends_in: 0.0,
                damage: 0.0,
            };
            self.step_bots(dt, &safe, players);
            self.step_falls(players);
            None
        } else if self.creative_practice {
            None
        } else {
            self.step_bus(dt, players);
            if self.time >= WARMUP_SECONDS && self.bus.done() {
                self.storm.time += dt * self.settings.storm_speed;
            }
            let storm = self.storm.view();
            self.step_bots(dt, &storm, players);
            self.step_falls(players);
            self.step_storm(dt, &storm, players);
            self.step_fights();
            Some(storm)
        };
        let mut out = std::mem::take(&mut self.pending);
        if self.items_changed {
            self.items_changed = false;
            out.push(ServerMessage::Items { items: self.items.clone() });
        }
        let left = self.alive(players) as u32;
        out.push(ServerMessage::State { tick: self.tick, time: self.time as f64, actors: self.actors(players), storm, players_left: left });
        if !self.buildfight && self.settings.bots > 0 && self.time >= WARMUP_SECONDS && left <= 1 {
            let winner = self.bots.iter().map(|b| &b.body).chain(players.iter()).find(|p| p.alive).map(|p| p.id);
            for p in players.iter_mut().filter(|p| p.alive) {
                p.place = Some(1);
            }
            self.ended = Some(winner);
            out.push(ServerMessage::End { winner, winner_team: winner });
        }
        out
    }
}

fn outside_storm_soon(storm: &StormView, p: [f32; 3]) -> bool {
    distance2([p[0], p[1]], storm.center) > storm.radius * 0.9
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::player::tests::flat;

    fn solo(bots: u32) -> Solo {
        let map = flat(100, Some(36)).map;
        Solo::new(map, None, Settings { bots, seed: 3, storm_speed: 1.0 })
    }

    #[test]
    fn buildfight_steps_one_bot_without_bus_storm_or_battle_royale_end() {
        let arena = crate::buildfight::BuildFight::new();
        let mut simulation = Solo::new(arena.map.clone(), None, Settings { bots: 1, seed: 3, storm_speed: 1.0 });
        let mut player = Player::new(100, "Player");
        let mut builds = crate::build::Builds::default();
        arena.start_round(&mut player, &mut simulation.bots[0].body, &mut builds);
        simulation.buildfight = true;
        simulation.time = WARMUP_SECONDS + 1.0;
        let bus_progress = simulation.bus.progress;
        let first = simulation.step(0.05, std::slice::from_mut(&mut player));
        assert!(first.iter().any(|message| matches!(message, ServerMessage::State { storm: None, .. })));
        assert_eq!(simulation.bus.progress, bus_progress);
        assert_eq!(simulation.storm.time, 0.0);
        simulation.bots[0].body.alive = false;
        let last = simulation.step(0.05, std::slice::from_mut(&mut player));
        assert!(!last.iter().any(|message| matches!(message, ServerMessage::End { .. })));
        assert!(simulation.ended.is_none());
    }

    #[test]
    fn land_candidates_and_failed_local_search_never_choose_the_seabed() {
        let mut map = flat(100, Some(36)).map;
        for (index, height) in map.ground.iter_mut().enumerate() {
            let x = index as u32 % map.nx;
            let y = index as u32 / map.nx;
            if x > 2 || y > 2 { *height = Some(-100.0); }
        }
        let mut simulation = Solo::new(map, None, Settings { bots: 0, seed: 5, storm_speed: 1.0 });
        assert!(!simulation.land.is_empty());
        assert!(simulation.land.iter().all(|point| !simulation.terrain.water(point[0], point[1])));
        let near = [50000.0, 50000.0];
        let chosen = simulation.random_land(near, 0.0);
        assert!(!simulation.terrain.water(chosen[0], chosen[1]));
        assert!(simulation.land.iter().all(|point| distance2(chosen, near) <= distance2(*point, near)));
    }

    #[test]
    fn safe_loot_outside_the_next_circle_remains_available_before_rotation() {
        let mut simulation = solo(1);
        landed(&mut simulation, 0, [5000.0, 5000.0]);
        simulation.items.clear();
        simulation.bots[0].body.inventory = crate::weapons::Inventory::default();
        simulation.place_item(ItemKind::Pickup, [5200.0, 5000.0, 100.0], WeaponKind::AssaultRifle.stats().asset.into(), 30);
        let mut storm = simulation.storm_view();
        storm.center = [5000.0, 5000.0];
        storm.radius = 10000.0;
        storm.next_center = [12000.0, 12000.0];
        storm.next_radius = 1000.0;
        assert_eq!(simulation.bot_loot_goal(&simulation.bots[0].body, &storm), Some([5200.0, 5000.0]));
        storm.center = [25000.0, 25000.0];
        assert_eq!(simulation.bot_loot_goal(&simulation.bots[0].body, &storm), None);
    }

    #[test]
    fn gpu_decisions_control_combat_but_cannot_override_storm_escape() {
        let mut simulation = solo(1);
        landed(&mut simulation, 0, [5000.0, 5000.0]);
        simulation.items.clear();
        simulation.bots[0].body.inventory.add_weapon(WeaponKind::AssaultRifle);
        simulation.bots[0].body.materials = [30; 3];
        simulation.bots[0].body.health = 100.0;
        simulation.bots[0].body.shield = 100.0;
        simulation.bot_policy.enabled = true;
        let mut storm = simulation.storm_view();
        storm.center = [5000.0, 5000.0];
        storm.next_center = storm.center;
        storm.radius = 10000.0;
        storm.next_radius = storm.radius;
        let enemy = Player::standing(100, "Enemy", [6000.0, 5000.0, 100.0]);
        simulation.bot_input(0, &storm, &[enemy.clone()]);
        let request = simulation.bot_policy.requests.first().unwrap().clone();
        let policy_tick = simulation.policy_tick();
        assert!(simulation.bot_policy.apply(policy_tick, policy_tick, &[[request.id, 1]]));
        let (movement, target) = simulation.bot_input(0, &storm, &[enemy.clone()]);
        assert_eq!(target, Some(0));
        assert!(movement.forward < 0.0);
        assert_eq!(movement.right.abs(), 1.0);
        storm.center = [25000.0, 25000.0];
        storm.next_center = storm.center;
        let (movement, target) = simulation.bot_input(0, &storm, &[enemy]);
        assert_eq!(target, None);
        assert!(movement.forward > 0.0 && movement.sprint);
    }

    #[test]
    fn stalled_loot_routes_try_another_chest_then_retry_without_granting_inventory() {
        let mut s = solo(1);
        landed(&mut s, 0, [5000.0, 5000.0]);
        s.items.clear();
        let unreachable = s.place_item(ItemKind::Chest, [5100.0, 5000.0, 400.0], String::new(), 1);
        s.place_item(ItemKind::Chest, [5600.0, 5000.0, 100.0], String::new(), 1);
        let mut storm = s.storm_view();
        storm.next_center = [5000.0, 5000.0];
        storm.next_radius = 10000.0;
        s.time = 10.0;
        let before = (s.bots[0].body.inventory.clone(), s.bots[0].body.materials);
        assert_eq!(s.bot_loot_target(0, &storm), Some([5100.0, 5000.0]));
        s.time = 14.1;
        assert_eq!(s.bot_loot_target(0, &storm), Some([5600.0, 5000.0]));
        assert_eq!(s.bots[0].blocked_loot[0].0, unreachable);
        s.bots[0].body.pos[0] += 100.0;
        s.time = 17.0;
        assert_eq!(s.bot_loot_target(0, &storm), Some([5600.0, 5000.0]));
        assert_eq!(s.bots[0].loot_progress.unwrap().2, 17.0);
        s.time = 35.0;
        assert_eq!(s.bot_loot_target(0, &storm), Some([5100.0, 5000.0]));
        assert_eq!((s.bots[0].body.inventory.clone(), s.bots[0].body.materials), before);
        assert!(s.items.iter().all(|item| !item.opened));
    }

    #[test]
    fn bots_use_collected_healing_with_real_timers_and_stack_counts() {
        let mut simulation = solo(1);
        landed(&mut simulation, 0, [5000.0, 5000.0]);
        simulation.items.clear();
        simulation.time = 10.0;
        let body = &mut simulation.bots[0].body;
        body.inventory = crate::weapons::Inventory::default();
        body.inventory.add_loaded_weapon(WeaponKind::Bandage, 2);
        body.health = 60.0;
        let mut storm = simulation.storm_view();
        storm.next_center = [5000.0, 5000.0];
        storm.next_radius = 10000.0;
        for _ in 0..34 { simulation.step_bots(0.1, &storm, &mut []); }
        assert_eq!(simulation.bots[0].body.health, 60.0);
        assert_eq!(simulation.bots[0].body.inventory.slots[0].unwrap().loaded, 2);
        for _ in 0..2 { simulation.step_bots(0.1, &storm, &mut []); }
        assert_eq!(simulation.bots[0].body.health, 75.0);
        assert_eq!(simulation.bots[0].body.inventory.slots[0].unwrap().loaded, 1);
        simulation.bots[0].body.inventory.add_loaded_weapon(WeaponKind::ShieldPotion, 1);
        for _ in 0..51 { simulation.step_bots(0.1, &storm, &mut []); }
        assert_eq!(simulation.bots[0].body.shield, 50.0);
        assert!(simulation.bots[0].body.inventory.slots[1].is_none());
    }

    #[test]
    fn bots_interrupt_healing_for_players_bots_damage_and_storm_escape() {
        let mut simulation = solo(2);
        landed(&mut simulation, 0, [5000.0, 5000.0]);
        landed(&mut simulation, 1, [20000.0, 20000.0]);
        simulation.items.clear();
        simulation.time = 10.0;
        simulation.bots[0].body.inventory.add_loaded_weapon(WeaponKind::Medkit, 1);
        simulation.bots[0].body.health = 20.0;
        let mut storm = simulation.storm_view();
        storm.next_center = [5000.0, 5000.0];
        storm.next_radius = 10000.0;
        assert!(simulation.bot_heal(0, false));
        let enemy = Player::standing(100, "Threat", [5500.0, 5000.0, 100.0]);
        simulation.bot_input(0, &storm, &[enemy]);
        assert!(simulation.bots[0].body.inventory.using.is_none());
        assert!(simulation.bot_heal(0, false));
        simulation.bots[1].body.pos = [5500.0, 5000.0, 100.0];
        assert!(!simulation.bot_heal(0, false));
        simulation.bots[1].body.alive = false;
        assert!(simulation.bot_heal(0, false));
        simulation.bots[0].body.damage(1.0, true, simulation.time);
        assert!(!simulation.bot_heal(0, false));
        simulation.time += 4.0;
        assert!(simulation.bot_heal(0, false));
        storm.next_center = [20000.0, 20000.0];
        storm.next_radius = 1000.0;
        storm.center = storm.next_center;
        storm.radius = storm.next_radius;
        let (input, _) = simulation.bot_input(0, &storm, &[]);
        assert!(input.sprint && input.forward > 0.0);
        assert!(simulation.bots[0].body.inventory.using.is_none());
        assert_eq!(simulation.bots[0].body.inventory.slots.iter().flatten().find(|slot| slot.kind == WeaponKind::Medkit).unwrap().loaded, 1);
    }

    #[test]
    fn healing_in_inventory_does_not_stop_unarmed_bots_seeking_guns() {
        let mut simulation = solo(1);
        landed(&mut simulation, 0, [5000.0, 5000.0]);
        simulation.items.clear();
        let body = &mut simulation.bots[0].body;
        body.inventory = crate::weapons::Inventory::default();
        body.inventory.add_loaded_weapon(WeaponKind::Bandage, 15);
        body.materials = [30, 0, 0];
        body.shield = 100.0;
        simulation.place_item(ItemKind::Pickup, [5050.0, 5000.0, 100.0], WeaponKind::Bandage.stats().asset.into(), 5);
        simulation.place_item(ItemKind::Pickup, [8000.0, 5000.0, 100.0], WeaponKind::AssaultRifle.stats().asset.into(), 30);
        let mut storm = simulation.storm_view();
        storm.next_center = [5000.0, 5000.0];
        storm.next_radius = 10000.0;
        assert_eq!(simulation.bot_loot_goal(&simulation.bots[0].body, &storm), Some([8000.0, 5000.0]));
        let (input, _) = simulation.bot_input(0, &storm, &[]);
        assert!(input.forward > 0.0);
        assert!(simulation.bots[0].body.inventory.using.is_none());
    }

    #[test]
    fn bots_switch_from_dry_weapons_and_reload_when_no_loaded_weapon_is_available() {
        let mut s = solo(1);
        landed(&mut s, 0, [5000.0, 5000.0]);
        s.items.clear();
        s.bots[0].body.materials = [30, 0, 0];
        let inventory = &mut s.bots[0].body.inventory;
        *inventory = crate::weapons::Inventory::default();
        inventory.slots[0] = Some(crate::weapons::Slot { kind: WeaponKind::AssaultRifle, loaded: 0, rarity: 0 });
        inventory.slots[1] = Some(crate::weapons::Slot { kind: WeaponKind::Pistol, loaded: 10, rarity: 0 });
        inventory.select(1);
        let mut storm = s.storm_view();
        storm.center = [5000.0, 5000.0];
        storm.next_center = storm.center;
        storm.radius = 10000.0;
        storm.next_radius = 10000.0;
        let enemy = Player::standing(100, "Enemy", [5500.0, 5000.0, 100.0]);
        assert_eq!(s.bot_input(0, &storm, &[enemy]).1, Some(0));
        assert_eq!(s.bots[0].body.inventory.current(), WeaponKind::Pistol);
        let inventory = &mut s.bots[0].body.inventory;
        inventory.slots[1] = None;
        inventory.add_ammo(Ammo::Medium, 30);
        s.bot_input(0, &storm, &[]);
        assert_eq!(s.bots[0].body.inventory.current(), WeaponKind::AssaultRifle);
        assert!(s.bots[0].body.inventory.reloading > 0.0);
        s.bots[0].body.inventory.tick(10.0);
        assert_eq!(s.bots[0].body.inventory.slot().unwrap().loaded, 30);
        assert_eq!(s.bots[0].body.inventory.reserve(Ammo::Medium), 0);
    }

    #[test]
    fn visible_enemies_interrupt_gathering_without_granting_ammo_or_materials() {
        let mut s = solo(1);
        landed(&mut s, 0, [5000.0, 5000.0]);
        s.bots[0].body.inventory.add_weapon(WeaponKind::AssaultRifle);
        s.bots[0].harvest_goal = Some([5100.0, 5000.0, 260.0]);
        s.bots[0].resource_scan_at = 1000.0;
        let before = (s.bots[0].body.materials, s.bots[0].body.inventory.ammo);
        let mut storm = s.storm_view();
        storm.center = [5000.0, 5000.0];
        storm.next_center = storm.center;
        storm.radius = 10000.0;
        storm.next_radius = 10000.0;
        let enemy = Player::standing(100, "Enemy", [5500.0, 5000.0, 100.0]);
        assert_eq!(s.bot_input(0, &storm, &[enemy]).1, Some(0));
        assert!(s.bots[0].harvest_goal.is_none());
        assert_eq!(s.bots[0].body.inventory.current(), WeaponKind::AssaultRifle);
        assert_eq!((s.bots[0].body.materials, s.bots[0].body.inventory.ammo), before);
    }

    #[test]
    fn bots_harvest_real_surfaces_with_pickaxe_cooldowns_then_reequip_their_gun() {
        let mut s = solo(1);
        s.bots[0].body.inventory.add_weapon(WeaponKind::AssaultRifle);
        landed(&mut s, 0, [5000.0, 5000.0]);
        s.time = 100.0;
        let vertices = [5150.0, 4500.0, 100.0, 5150.0, 5500.0, 100.0, 5150.0, 5500.0, 600.0, 5150.0, 4500.0, 600.0];
        let mut world = crate::collide::World::default();
        world.add_mesh(1, crate::collide::Shape::new(&vertices, &[0, 1, 2, 0, 2, 3]).unwrap(), &[[1.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0]]);
        world.set_harvest(1, Some(0));
        s.terrain.solid = Some(std::rc::Rc::new(std::cell::RefCell::new(world)));
        let mut storm = s.storm_view();
        storm.center = [5000.0, 5000.0];
        storm.next_center = storm.center;
        storm.radius = 10000.0;
        storm.next_radius = 10000.0;
        assert!(s.bot_resource_goal(&s.bots[0].body, &storm).is_some());
        s.bot_input(0, &storm, &[]);
        assert_eq!(s.bots[0].body.inventory.current(), WeaponKind::Pickaxe);
        s.bots[0].body.inventory.tick(0.3);
        s.bot_gather(0);
        assert_eq!(s.bots[0].body.materials, [10, 0, 0]);
        s.bot_gather(0);
        assert_eq!(s.bots[0].body.materials, [10, 0, 0]);
        for _ in 0..2 {
            s.bots[0].body.inventory.tick(1.0);
            s.bot_gather(0);
        }
        assert_eq!(s.bots[0].body.materials, [30, 0, 0]);
        s.bot_input(0, &storm, &[]);
        assert_ne!(s.bots[0].body.inventory.current(), WeaponKind::Pickaxe);
        assert_eq!(s.actors(&[])[0].held.as_deref(), Some(s.bots[0].body.inventory.stats().asset));
        s.bots[0].body.materials = [0; 3];
        s.time += 2.0;
        s.bot_input(0, &storm, &[]);
        s.bots[0].body.inventory.tick(1.0);
        s.bot_gather(0);
        assert_eq!(s.bots[0].body.materials, [0; 3]);
        assert!(s.bot_resource_goal(&s.bots[0].body, &storm).is_none());
        s.bots[0].body.inventory.tick(1.0);
        s.bot_gather(0);
        assert_eq!(s.bots[0].body.materials, [0; 3]);
        assert!(s.bots[0].harvest_goal.is_none());
        s.bots[0].body.materials = [0; 3];
        s.bots[0].body.hurt_at = s.time;
        s.bot_input(0, &storm, &[]);
        assert!(s.bots[0].harvest_goal.is_none());
        assert_ne!(s.bots[0].body.inventory.current(), WeaponKind::Pickaxe);
        s.terrain.solid.as_ref().unwrap().borrow_mut().set_harvest(1, None);
        assert!(s.bot_resource_goal(&s.bots[0].body, &storm).is_none());
    }

    #[test]
    fn bots_choose_a_visible_enemy_over_a_closer_enemy_behind_cover() {
        let mut s = solo(1);
        landed(&mut s, 0, [5000.0, 5000.0]);
        s.bots[0].body.inventory.add_weapon(WeaponKind::AssaultRifle);
        s.bots[0].body.inventory.select(1);
        s.bots[0].body.inventory.tick(1.0);
        let vertices = [5200.0, 4500.0, 100.0, 5200.0, 5500.0, 100.0, 5200.0, 5500.0, 1000.0, 5200.0, 4500.0, 1000.0];
        let mut world = crate::collide::World::default();
        world.add_mesh(1, crate::collide::Shape::new(&vertices, &[0, 1, 2, 0, 2, 3]).unwrap(), &[[1.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0]]);
        s.terrain.solid = Some(std::rc::Rc::new(std::cell::RefCell::new(world)));
        let covered = Player::standing(100, "covered", [5400.0, 5000.0, 100.0]);
        let visible = Player::standing(101, "visible", [5000.0, 5700.0, 100.0]);
        assert!(!s.terrain.clear_line(s.bots[0].body.eye(), covered.eye()));
        assert!(s.terrain.clear_line(s.bots[0].body.eye(), visible.eye()));
        let mut storm = s.storm_view();
        storm.center = [5000.0, 5000.0];
        storm.next_center = storm.center;
        storm.radius = 10000.0;
        storm.next_radius = storm.radius;
        assert_eq!(s.bot_input(0, &storm, &[covered, visible]).1, Some(1));
    }

    #[test]
    fn bots_heal_behind_solid_cover_when_no_enemy_can_see_them() {
        let mut s = solo(1);
        landed(&mut s, 0, [5000.0, 5000.0]);
        s.bots[0].body.health = 50.0;
        s.bots[0].body.hurt_at = -10.0;
        s.bots[0].body.inventory.add_item(WeaponKind::Medkit, 1, 1);
        let vertices = [5200.0, 4500.0, 100.0, 5200.0, 5500.0, 100.0, 5200.0, 5500.0, 1000.0, 5200.0, 4500.0, 1000.0];
        let mut world = crate::collide::World::default();
        world.add_mesh(1, crate::collide::Shape::new(&vertices, &[0, 1, 2, 0, 2, 3]).unwrap(), &[[1.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0]]);
        s.terrain.solid = Some(std::rc::Rc::new(std::cell::RefCell::new(world)));
        let covered = Player::standing(100, "covered", [5400.0, 5000.0, 100.0]);
        assert!(!s.terrain.clear_line(s.bots[0].body.eye(), covered.eye()));
        let mut storm = s.storm_view();
        storm.center = [5000.0, 5000.0];
        storm.next_center = storm.center;
        storm.radius = 10000.0;
        storm.next_radius = storm.radius;
        assert_eq!(s.bot_input(0, &storm, &[covered]).1, None);
        assert!(s.bots[0].body.inventory.using.is_some());
    }

    #[test]
    fn bots_can_go_around_a_wide_wall_without_reversing_their_detour_on_a_timer() {
        let mut s = solo(1);
        landed(&mut s, 0, [5000.0, 5000.0]);
        let vertices = [5200.0, 4000.0, 100.0, 5200.0, 6000.0, 100.0, 5200.0, 6000.0, 1000.0, 5200.0, 4000.0, 1000.0];
        let mut world = crate::collide::World::default();
        world.add_mesh(1, crate::collide::Shape::new(&vertices, &[0, 1, 2, 0, 2, 3]).unwrap(), &[[1.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0]]);
        s.terrain.solid = Some(std::rc::Rc::new(std::cell::RefCell::new(world)));
        let destination = [6500.0, 5000.0];
        let mut reached = false;
        for _ in 0..400 {
            s.time += 0.05;
            let previous = s.bots[0].body.pos;
            let body = &mut s.bots[0].body;
            body.yaw = (destination[1] - body.pos[1]).atan2(destination[0] - body.pos[0]).to_degrees();
            let mut input = Input { forward: 1.0, ..Input::default() };
            s.steer_bot(0, &mut input);
            s.bots[0].body.update(&input, 0.05, &s.terrain);
            let position = s.bots[0].body.pos;
            if previous[0] <= 5200.0 && position[0] > 5200.0 {
                let fraction = (5200.0 - previous[0]) / (position[0] - previous[0]);
                let crossing_y = previous[1] + (position[1] - previous[1]) * fraction;
                assert!(crossing_y < 4000.0 || crossing_y > 6000.0, "the bot crossed the solid wall: {position:?}");
            }
            if distance2([position[0], position[1]], destination) < 150.0 {
                reached = true;
                break;
            }
        }
        assert!(reached, "bot remained stuck at {:?}", s.bots[0].body.pos);
    }

    #[test]
    fn bots_step_around_tall_obstacles_jump_low_cover_and_leave_storm_combat() {
        for height in [120.0, 700.0] {
            let mut s = solo(1);
            landed(&mut s, 0, [5000.0, 5000.0]);
            s.bots[0].body.yaw = 0.0;
            let vertices = [5200.0, 4500.0, 100.0, 5200.0, 5500.0, 100.0, 5200.0, 5500.0, 100.0 + height, 5200.0, 4500.0, 100.0 + height];
            let mut world = crate::collide::World::default();
            let shape = crate::collide::Shape::new(&vertices, &[0, 1, 2, 0, 2, 3]).unwrap();
            world.add_mesh(1, shape, &[[1.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0]]);
            s.terrain.solid = Some(std::rc::Rc::new(std::cell::RefCell::new(world)));
            let mut input = Input { forward: 1.0, ..Default::default() };
            s.steer_bot(0, &mut input);
            assert_eq!(input.jump, height < 200.0);
            if height > 200.0 {
                assert_eq!(input.forward, 0.0);
                assert_eq!(input.right.abs(), 1.0);
                let before = s.bots[0].body.pos;
                s.bots[0].body.update(&input, 0.1, &s.terrain);
                assert!((s.bots[0].body.pos[1] - before[1]).abs() > 1.0);
            }
        }
        let mut s = solo(1);
        landed(&mut s, 0, [5000.0, 5000.0]);
        let human = Player::standing(100, "you", [6000.0, 5000.0, 100.0]);
        let mut storm = s.storm_view();
        storm.center = [10000.0, 5000.0];
        storm.next_center = storm.center;
        storm.radius = 1000.0;
        storm.next_radius = 800.0;
        let (input, target) = s.bot_input(0, &storm, &[human]);
        assert!(target.is_none());
        assert!(input.sprint);
        assert_eq!(input.forward, 1.0);
        assert!(s.bots[0].goal[0] > 8000.0);
    }

    #[test]
    fn bot_duels_require_range_and_deal_weapon_damage_with_a_cooldown() {
        let mut s = solo(2);
        s.bot_combat = (3_500.0, 1.0, 0.2);
        s.time = 100.0;
        s.next_fight = 0.0;
        for (i, bot) in s.bots.iter_mut().enumerate() {
            bot.body.phase = Phase::Ground;
            bot.body.pos = [i as f32 * 100.0, 0.0, 100.0];
            bot.body.inventory = crate::weapons::Inventory::default();
            bot.body.inventory.add_weapon(WeaponKind::AssaultRifle);
            bot.body.inventory.select(1);
            bot.body.inventory.tick(1.0);
            bot.next_shot = 0.0;
        }
        s.step_fights();
        assert!(s.bots.iter().all(|bot| bot.body.health == 100.0));
        s.time = 101.0;
        s.step_fights();
        assert!(s.bots.iter().all(|bot| bot.body.alive));
        assert!(s.bots.iter().any(|bot| bot.body.health < 100.0));
        let health: Vec<f32> = s.bots.iter().map(|bot| bot.body.health).collect();
        s.next_fight = 0.0;
        s.step_fights();
        assert_eq!(health, s.bots.iter().map(|bot| bot.body.health).collect::<Vec<_>>());
        s.bots[1].body.pos[0] = 20_000.0;
        s.time = 110.0;
        s.step_fights();
        assert_eq!(health, s.bots.iter().map(|bot| bot.body.health).collect::<Vec<_>>());
    }

    #[test]
    fn offline_exploration_without_bots_does_not_end_as_the_bus_departs() {
        let mut s = solo(0);
        let mut player = Player::standing(1000, "explorer", [5000.0, 5000.0, 100.0]);
        s.time = WARMUP_SECONDS + 1.0;
        for _ in 0..4 {
            let messages = s.step(0.05, std::slice::from_mut(&mut player));
            assert!(!messages.iter().any(|message| matches!(message, ServerMessage::End { .. })));
            assert!(s.ended.is_none());
        }
    }

    #[test]
    fn spawn_island_starts_are_selected_from_the_lobby_map() {
        let json = r#"{"actors":[{"class":"FortPlayerStartWarmup","world":"Athena_POI_Lobby_001","world_location":[-120000.0,-110000.0,3900.0]},{"class":"FortPlayerStartWarmup","world":"Athena_POI_Lobby_001","world_location":[-121000.0,-111000.0,3900.0]},{"class":"FortPlayerStartWarmup","world":"Athena_Terrain","world_location":[5000.0,5000.0,100.0]}]}"#;
        let map = flat(100, None).map;
        let s = Solo::new(map, Some(json), Settings { bots: 0, seed: 3, storm_speed: 1.0 });
        assert_eq!(s.warmup_spawn(0), [-120000.0, -110000.0, 3900.0]);
        assert_eq!(s.warmup_spawn(1), [-121000.0, -111000.0, 3900.0]);
        assert_eq!(s.warmup_spawn(2), [-120000.0, -110000.0, 3900.0]);
    }

    #[test]
    fn warmup_players_and_bots_board_the_bus_at_the_countdown_end() {
        let mut s = solo(1);
        let mut players = vec![Player { phase: Phase::Warmup, ..Player::standing(100, "you", [5000.0, 5000.0, 100.0]) }];
        assert_eq!(s.bots[0].body.phase, Phase::Warmup);
        s.time = WARMUP_SECONDS - 0.1;
        s.step(0.05, &mut players);
        assert_eq!(players[0].phase, Phase::Warmup);
        s.step(0.1, &mut players);
        assert_eq!(players[0].phase, Phase::Bus);
        assert_eq!(s.bots[0].body.phase, Phase::Bus);
        assert_eq!(players[0].pos, s.bus.pos());
    }

    fn landed(s: &mut Solo, i: usize, at: [f32; 2]) {
        let floor = s.terrain.floor(at[0], at[1]);
        s.bots[i].body = Player { inventory: s.bots[i].body.inventory.clone(), ..Player::standing(s.bots[i].body.id, &s.bots[i].body.name, [at[0], at[1], floor]) };
        s.bots[i].goal = at;
    }

    #[test]
    fn the_bus_crosses_the_island_and_drops_everyone() {
        let mut s = solo(4);
        let mut you = vec![Player::new(100, "you")];
        assert!(s.bus.from[2] > s.terrain.highest);
        let mut seconds = 0.0;
        while you[0].phase == Phase::Bus {
            s.step(0.1, &mut you);
            seconds += 0.1;
            assert!(seconds < 120.0);
        }
        assert!(s.bus.done());
        assert!(s.bots.iter().all(|b| b.body.phase != Phase::Bus));
        assert_eq!(you[0].pos[2], s.bus.from[2]);
    }

    #[test]
    fn the_storm_clock_waits_for_the_bus_route_to_finish() {
        let mut s = solo(2);
        let mut players = vec![Player { phase: Phase::Warmup, ..Player::standing(100, "you", [5000.0, 5000.0, 100.0]) }];
        while !s.bus.done() {
            assert_eq!(s.storm.time, 0.0);
            s.step(0.1, &mut players);
            assert!(s.time < 300.0);
        }
        assert!(s.storm.time > 0.0 && s.storm.time <= 0.1);
        let time = s.storm.time;
        s.step(0.1, &mut players);
        assert!((s.storm.time - time - 0.1).abs() < 1e-5);
    }

    #[test]
    fn the_storm_hurts_only_outside_the_circle() {
        let mut s = solo(0);
        s.storm.time = 1_000.0;
        let view = s.storm_view();
        let (c, r) = (view.center, view.radius);
        let inside = Player::standing(100, "in", [c[0], c[1], 100.0]);
        let outside = Player::standing(101, "out", [c[0] + r + 2_000.0, c[1], 100.0]);
        let mut players = vec![inside, outside];
        s.bus.progress = 1.0;
        for _ in 0..10 {
            s.step(0.1, &mut players);
        }
        assert_eq!(players[0].health, 100.0);
        assert!(players[1].health < 100.0 && players[1].health > 80.0, "{}", players[1].health);
        let early = Storm { circles: s.storm.circles.clone(), time: 0.0 }.view();
        assert_eq!((early.phase, early.shrinking, early.damage), (0, false, 1.0));
    }

    #[test]
    fn the_storm_eliminates_and_names_itself() {
        let mut s = solo(2);
        s.bus.progress = 1.0;
        s.storm.time = 10_000.0;
        let view = s.storm_view();
        let mut you = vec![Player::standing(100, "you", [view.center[0] + 9_000.0, view.center[1], 100.0])];
        landed(&mut s, 0, [view.center[0] - 6_000.0, view.center[1] + 4000.0]);
        landed(&mut s, 1, [view.center[0] - 6_000.0, view.center[1] - 4000.0]);
        let mut seconds = 0.0;
        while you[0].alive {
            s.step(0.1, &mut you);
            seconds += 0.1;
            assert!(seconds < 30.0);
        }
        assert_eq!(you[0].eliminated_by.as_deref(), Some("the storm"));
        assert!(you[0].place.unwrap() >= 1);
    }

    #[test]
    fn the_last_one_standing_wins() {
        let mut s = solo(3);
        s.time = WARMUP_SECONDS;
        s.bus.progress = 1.0;
        let mut you = vec![Player::standing(100, "you", [5000.0, 5000.0, 100.0])];
        for b in &mut s.bots {
            b.body.alive = false;
        }
        s.bots[2].body.alive = true;
        landed(&mut s, 2, [9000.0, 9000.0]);
        let out = s.step(0.1, &mut you);
        assert!(s.ended.is_none(), "two remain: {out:?}");
        s.bots[2].body.alive = false;
        let out = s.step(0.1, &mut you);
        assert_eq!(s.ended, Some(Some(100)));
        assert!(out.contains(&ServerMessage::End { winner: Some(100), winner_team: Some(100) }));
        assert_eq!(you[0].place, Some(1));
    }

    #[test]
    fn hitscan_hits_the_bot_in_the_crosshair_and_misses_beside_it() {
        let mut s = solo(1);
        s.bots[0].body.inventory.add_weapon(WeaponKind::AssaultRifle);
        s.bus.progress = 1.0;
        landed(&mut s, 0, [6000.0, 5000.0]);
        let mut you = Player::standing(100, "you", [5000.0, 5000.0, 100.0]);
        let rifle = WeaponKind::AssaultRifle.stats();
        let eye = you.eye();
        let before = s.bots[0].body.health + s.bots[0].body.shield;
        let miss = s.fire(&mut you, &rifle, eye, [1.0, 0.3, 0.0]);
        assert_eq!(miss.hit, None);
        assert_eq!(s.bots[0].body.health + s.bots[0].body.shield, before);
        let hit = s.fire(&mut you, &rifle, eye, [1.0, 0.0, -0.05]);
        assert_eq!((hit.hit, hit.damage), (Some(1), 32.0));
        assert_eq!(s.bots[0].body.health + s.bots[0].body.shield, before - 32.0);
        let pickaxe = WeaponKind::Pickaxe.stats();
        assert_eq!(s.fire(&mut you, &pickaxe, eye, [1.0, 0.0, -0.05]).hit, None, "the pickaxe does not reach 1000 units");
        for _ in 0..10 {
            s.fire(&mut you, &rifle, eye, [1.0, 0.0, -0.05]);
        }
        assert!(!s.bots[0].body.alive);
        assert_eq!(you.kills, 1);
        assert!(s.items.iter().any(|i| i.kind == ItemKind::Pickup && distance2([i.pos[0], i.pos[1]], [6000.0, 5000.0]) < 1.0));
        let out = s.step(0.1, &mut [you]);
        assert!(out.contains(&ServerMessage::Eliminated { victim: 1, by: Some(100), cause: Cause::Player }));
    }

    #[test]
    fn terrain_blocks_a_shot() {
        let mut map = flat(100, None).map;
        for iy in 0..map.ny {
            map.ground[(iy * map.nx + 11) as usize] = Some(3_000.0);
        }
        let mut s = Solo::new(map, None, Settings { bots: 1, seed: 3, storm_speed: 1.0 });
        landed(&mut s, 0, [7000.0, 5000.0]);
        let mut you = Player::standing(100, "you", [4000.0, 5000.0, 100.0]);
        let eye = you.eye();
        assert_eq!(s.fire(&mut you, &WeaponKind::AssaultRifle.stats(), eye, [1.0, 0.0, 0.0]).hit, None);
    }

    #[test]
    fn a_bot_weapon_drop_preserves_its_used_magazine() {
        let mut s = solo(1);
        let bot = &mut s.bots[0].body;
        bot.pos = [5000.0, 5000.0, 100.0];
        bot.inventory = crate::weapons::Inventory::default();
        bot.inventory.add_loaded_weapon(WeaponKind::AssaultRifle, 2);
        s.drop_loot(0);
        let mut you = Player::standing(100, "Collector", [5100.0, 5000.0, 100.0]);
        assert!(matches!(s.interact(&mut you), Pickup::Opened(_)));
        assert_eq!(you.inventory.current(), WeaponKind::AssaultRifle);
        assert_eq!(you.inventory.slot().unwrap().loaded, 2);
        assert_eq!(you.inventory.ammo, [0; 3]);
        assert!(s.items.is_empty());
        assert!(s.dropped_magazines.is_empty());
    }

    #[test]
    fn swapping_used_weapons_preserves_loaded_and_reserve_ammunition() {
        for loaded in [0, 3] {
            let mut s = solo(0);
            let mut you = Player::standing(100, "Collector", [5000.0, 5000.0, 100.0]);
            for _ in 0..crate::weapons::SLOTS {
                you.inventory.add_weapon(WeaponKind::Pistol);
            }
            you.inventory.slots[0].as_mut().unwrap().loaded = loaded;
            you.inventory.select(1);
            s.give_weapon(&mut you, WeaponKind::Shotgun, 0);
            for _ in 0..3 {
                assert!(matches!(s.interact(&mut you), Pickup::Opened(_)));
                assert_eq!(you.inventory.slot().unwrap().loaded, loaded);
                assert_eq!(you.inventory.ammo, [0; 3]);
                assert!(matches!(s.interact(&mut you), Pickup::Opened(_)));
                assert_eq!(you.inventory.slot().unwrap().loaded, WeaponKind::Shotgun.stats().magazine);
                assert_eq!(you.inventory.ammo, [0; 3]);
                assert_eq!(s.items.len(), 1);
                assert_eq!(s.dropped_magazines.len(), 1);
            }
        }
    }

    #[test]
    fn offline_looting_cannot_pass_through_original_or_built_walls() {
        let mut simulation = solo(0);
        simulation.items.clear();
        let id = simulation.place_item(ItemKind::Chest, [5000.0, 5000.0, 100.0], String::new(), 1);
        let mut player = Player::standing(100, "looter", [5100.0, 5000.0, 100.0]);
        let mut world = crate::collide::World::default();
        let at = [1.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 1.0, 5050.0, 5000.0, 100.0];
        let shape = crate::collide::Shape::new(&[0.0, -100.0, 0.0, 0.0, 100.0, 0.0, 0.0, 100.0, 300.0, 0.0, -100.0, 300.0], &[0, 1, 2, 0, 2, 3]).unwrap();
        world.add_mesh(41, shape, &[at]);
        world.name_mesh(41, "/game/test/stone_wall");
        let world = std::rc::Rc::new(std::cell::RefCell::new(world));
        simulation.terrain.solid = Some(world.clone());
        assert_eq!(simulation.prompt(&player), None);
        assert_eq!(simulation.interact(&mut player), Pickup::Nothing);
        assert!(!simulation.items.iter().find(|item| item.id == id).unwrap().opened);
        assert_eq!(player.materials, [0; 3]);
        world.borrow_mut().name_mesh(41, crate::bridge::CHEST);
        assert_eq!(simulation.prompt(&player).as_deref(), Some("Open chest"));
        simulation.items[0].kind = ItemKind::AmmoBox;
        assert_eq!(simulation.prompt(&player), None);
        world.borrow_mut().name_mesh(41, crate::bridge::AMMO);
        assert_eq!(simulation.prompt(&player).as_deref(), Some("Open ammo box"));
        let mut wall_at = at;
        wall_at[9] = 5075.0;
        let wall = world.borrow_mut().add_tagged(41, &wall_at, 42).unwrap();
        assert_eq!(simulation.interact(&mut player), Pickup::Nothing);
        world.borrow_mut().remove_placement(wall);
        assert!(matches!(simulation.interact(&mut player), Pickup::Opened(_)));
        assert_eq!(simulation.interact(&mut player), Pickup::Nothing);
    }

    #[test]
    fn a_chest_gives_a_weapon_and_opens_once() {
        let mut s = solo(0);
        let id = s.place_item(ItemKind::Chest, [5000.0, 5000.0, 100.0], String::new(), 1);
        let mut you = Player::standing(100, "you", [5100.0, 5000.0, 100.0]);
        assert_eq!(s.prompt(&you).as_deref(), Some("Open chest"));
        let Pickup::Opened(got) = s.interact(&mut you) else { panic!("nothing opened") };
        assert!(!got.is_empty());
        assert_eq!(you.inventory.current(), WeaponKind::Pickaxe);
        let gun = s.items.iter().find(|item| WeaponKind::from_asset(&item.asset).is_some_and(|kind| WeaponKind::GUNS.contains(&kind))).unwrap().clone();
        you.pos = gun.pos;
        assert!(matches!(s.interact(&mut you), Pickup::Opened(_)));
        let ammo = you.inventory.stats().ammo.unwrap();
        assert_eq!(you.inventory.reserve(ammo), gun.count);
        assert_eq!(you.inventory.slot().unwrap().rarity, crate::weapons::rarity_from_asset(&gun.asset));
        assert!(s.items.iter().find(|i| i.id == id).unwrap().opened);
        assert_eq!(you.materials.iter().sum::<u32>(), 30);
        let materials = you.materials;
        assert_eq!(you.shield, 0.0);
        assert!(s.items.iter().any(|item| WeaponKind::from_asset(&item.asset).is_some_and(|kind| kind.healing().is_some())));
        s.items.retain(|item| item.kind == ItemKind::Chest);
        assert_eq!(s.prompt(&you), None);
        assert_eq!(s.interact(&mut you), Pickup::Nothing);
        assert_eq!(you.materials, materials);
        let far = Player::standing(101, "far", [6000.0, 5000.0, 100.0]);
        s.place_item(ItemKind::AmmoBox, [5000.0, 6000.0, 100.0], String::new(), 1);
        assert_eq!(s.prompt(&far), None);
    }

    #[test]
    fn chest_loot_can_supply_every_supported_gun_and_cannot_be_claimed_twice() {
        let mut simulation = solo(0);
        let mut player = Player::standing(100, "looter", [5000.0, 5000.0, 100.0]);
        for _ in 0..crate::weapons::SLOTS {
            player.inventory.add_weapon(WeaponKind::Pistol);
        }
        let mut found = std::collections::HashSet::new();
        for _ in 0..96 {
            simulation.items.clear();
            simulation.place_item(ItemKind::Chest, player.pos, String::new(), 1);
            let before = player.inventory.clone();
            assert!(matches!(simulation.interact(&mut player), Pickup::Opened(_)));
            assert_eq!(player.inventory, before);
            let gun = simulation.items.iter().find(|item| WeaponKind::from_asset(&item.asset).is_some_and(|kind| WeaponKind::GUNS.contains(&kind))).unwrap().clone();
            player.pos = gun.pos;
            assert!(matches!(simulation.interact(&mut player), Pickup::Opened(_)));
            found.insert(player.inventory.current());
            let before = player.inventory.clone();
            let materials = player.materials;
            simulation.items.retain(|item| item.kind == ItemKind::Chest);
            assert_eq!(simulation.interact(&mut player), Pickup::Nothing);
            assert_eq!(player.inventory, before);
            assert_eq!(player.materials, materials);
        }
        assert!(WeaponKind::GUNS.iter().all(|kind| found.contains(kind)));
    }

    #[test]
    fn an_unsupported_pickup_stays_in_the_world_without_changing_inventory() {
        let mut simulation = solo(0);
        let mut player = Player::standing(100, "looter", [5000.0, 5000.0, 100.0]);
        let id = simulation.place_item(ItemKind::Pickup, player.pos, "UnknownItem".into(), 1);
        let before = player.inventory.clone();
        assert_eq!(simulation.interact(&mut player), Pickup::Nothing);
        assert_eq!(simulation.items.len(), 1);
        assert_eq!(simulation.items[0].id, id);
        assert!(!simulation.items[0].opened);
        assert_eq!(player.inventory, before);
    }

    #[test]
    fn a_pickup_is_taken_and_ammo_boxes_give_ammo() {
        let mut s = solo(0);
        s.place_item(ItemKind::Pickup, [5000.0, 5000.0, 120.0], "WID_Pistol_SemiAuto_Athena_C_Ore_T02".into(), 30);
        let mut you = Player::standing(100, "you", [5000.0, 5100.0, 100.0]);
        assert_eq!(s.prompt(&you).as_deref(), Some("Pick up Pistol"));
        s.interact(&mut you);
        assert_eq!((you.inventory.current(), you.inventory.reserve(Ammo::Light)), (WeaponKind::Pistol, 30));
        assert!(s.items.is_empty());
        s.place_item(ItemKind::AmmoBox, [5000.0, 5000.0, 100.0], String::new(), 1);
        s.interact(&mut you);
        let total: u32 = Ammo::ALL.iter().map(|a| you.inventory.reserve(*a)).sum();
        assert!(total > 30);
    }

    #[test]
    fn a_bot_that_sees_you_shoots_back() {
        let mut s = solo(1);
        s.bots[0].body.inventory.add_weapon(WeaponKind::AssaultRifle);
        s.bus.progress = 1.0;
        landed(&mut s, 0, [6000.0, 5000.0]);
        let mut you = vec![Player::standing(100, "you", [5000.0, 5000.0, 100.0])];
        for _ in 0..400 {
            s.step(0.05, &mut you);
        }
        assert!(you[0].health < 100.0, "a bot 1000 units away hits within twenty seconds");
        let mut far = vec![Player::standing(100, "you", [5000.0, 5000.0 + BOT_SIGHT + 3_000.0, 100.0])];
        landed(&mut s, 0, [5000.0, 5000.0]);
        s.bots[0].seen_at = None;
        for _ in 0..100 {
            s.step(0.05, &mut far);
        }
        assert_eq!(far[0].health, 100.0, "a bot does not shoot past its sight");
    }

    #[test]
    fn supplied_bots_seek_chest_materials_without_chasing_unneeded_ammunition() {
        let mut s = solo(1);
        s.bots[0].body.inventory.add_weapon(WeaponKind::AssaultRifle);
        landed(&mut s, 0, [5000.0, 5000.0]);
        let stats = s.bots[0].body.inventory.stats();
        s.bots[0].body.inventory.add_ammo(stats.ammo.unwrap(), stats.ammo_pack() * 4);
        s.items.clear();
        s.place_item(ItemKind::AmmoBox, [5050.0, 5000.0, 100.0], String::new(), 1);
        s.place_item(ItemKind::Chest, [5300.0, 5000.0, 100.0], String::new(), 1);
        let mut storm = s.storm_view();
        storm.next_center = [5000.0, 5000.0];
        storm.next_radius = 10000.0;
        assert_eq!(s.bot_loot_goal(&s.bots[0].body, &storm), Some([5300.0, 5000.0]));
        s.bots[0].body.materials = [30, 0, 0];
        assert_eq!(s.bot_loot_goal(&s.bots[0].body, &storm), None);
        s.bots[0].body.materials = [999; 3];
        s.items[0].opened = true;
        s.bots[0].body.pos[0] = 5200.0;
        let mut body = s.bots[0].body.clone();
        assert!(matches!(s.interact(&mut body), Pickup::Opened(_)));
        assert_eq!(body.materials, [999; 3]);
    }

    #[test]
    fn unarmed_bots_pick_their_gun_before_an_ammo_box_in_reach() {
        let mut simulation = solo(1);
        landed(&mut simulation, 0, [5000.0, 5000.0]);
        simulation.items.clear();
        simulation.bots[0].body.inventory = crate::weapons::Inventory::default();
        let ammo = simulation.place_item(ItemKind::AmmoBox, [5025.0, 5000.0, 100.0], String::new(), 1);
        let weapon = WeaponKind::AssaultRifle;
        let gun = simulation.place_item(ItemKind::Pickup, [5100.0, 5000.0, 100.0], weapon.stats().asset.into(), 1);
        let mut storm = simulation.storm_view();
        storm.center = [5000.0, 5000.0];
        storm.next_center = storm.center;
        storm.radius = 10000.0;
        storm.next_radius = storm.radius;
        simulation.step_bots(0.05, &storm, &mut []);
        assert!(simulation.items.iter().any(|item| item.id == ammo && !item.opened));
        assert!(simulation.items.iter().all(|item| item.id != gun));
        assert!(simulation.bots[0].body.inventory.slots.iter().flatten().any(|slot| slot.kind == weapon));
    }

    #[test]
    fn bots_seek_safe_loot_and_consume_world_chests_once() {
        let mut s = solo(1);
        landed(&mut s, 0, [5000.0, 5000.0]);
        s.items.clear();
        s.bots[0].body.inventory = crate::weapons::Inventory::default();
        s.place_item(ItemKind::Chest, [5100.0, 5000.0, 100.0], String::new(), 1);
        let mut storm = s.storm.view();
        storm.next_center = [5000.0, 5000.0];
        storm.next_radius = 10000.0;
        assert_eq!(s.bot_loot_goal(&s.bots[0].body, &storm), Some([5100.0, 5000.0]));
        let human = Player::standing(100, "you", [5200.0, 5000.0, 100.0]);
        assert_eq!(s.bot_input(0, &storm, &[human]).1, None);
        let mut unsafe_storm = storm.clone();
        unsafe_storm.center = [20000.0, 20000.0];
        unsafe_storm.radius = 100.0;
        unsafe_storm.next_center = [20000.0, 20000.0];
        unsafe_storm.next_radius = 100.0;
        assert_eq!(s.bot_loot_goal(&s.bots[0].body, &unsafe_storm), None);
        s.step_bots(0.05, &storm, &mut []);
        assert!(s.items[0].opened);
        let count = s.items.len();
        assert!(count > 1);
        let next_item = s.next_item;
        assert_eq!(s.bots[0].body.inventory.current(), WeaponKind::Pickaxe);
        s.step_bots(0.05, &storm, &mut []);
        assert_ne!(s.bots[0].body.inventory.current(), WeaponKind::Pickaxe);
        for _ in 0..count {
            s.step_bots(0.05, &storm, &mut []);
        }
        assert_eq!(s.next_item, next_item, "an open chest must not spawn more loot");
        let inventory = s.bots[0].body.inventory.clone();
        s.step_bots(0.05, &storm, &mut []);
        assert_eq!(s.bots[0].body.inventory.slots, inventory.slots);
        assert_eq!(s.bots[0].body.inventory.ammo, inventory.ammo);
    }

    #[test]
    fn bots_spend_ammunition_and_wait_for_reload() {
        let mut s = solo(1);
        landed(&mut s, 0, [5500.0, 5000.0]);
        let mut inventory = crate::weapons::Inventory::default();
        inventory.add_weapon(WeaponKind::AssaultRifle);
        inventory.slots[0].as_mut().unwrap().loaded = 0;
        inventory.add_ammo(Ammo::Medium, 30);
        inventory.tick(1.0);
        s.bots[0].body.inventory = inventory;
        s.bots[0].seen_at = Some(0.0);
        s.time = 2.0;
        let mut target = Player::standing(100, "you", [5000.0, 5000.0, 100.0]);
        s.bot_shoot(0, &mut target, 2);
        assert_eq!(target.health, 100.0);
        assert!(s.bots[0].body.inventory.reloading > 0.0);
        s.bots[0].body.inventory.tick(10.0);
        s.bot_shoot(0, &mut target, 2);
        assert_eq!(s.bots[0].body.inventory.slot().unwrap().loaded, 29);
        assert_eq!(s.bots[0].body.inventory.reserve(Ammo::Medium), 0);
        let health = target.health;
        s.bot_shoot(0, &mut target, 2);
        assert_eq!(s.bots[0].body.inventory.slot().unwrap().loaded, 29);
        assert_eq!(target.health, health);
    }

    #[test]
    fn mixed_bots_keep_their_distribution_and_difficulties_increase_monotonically() {
        let mut s = solo(99);
        s.set_bot_difficulty("mixed").unwrap();
        let tiers: Vec<_> = (0..99).map(|index| s.combat_for(index)).collect();
        let count = |tier: (f32, f32, f32)| tiers.iter().filter(|&&t| t == tier).count();
        let easy = count((3_000.0, 0.15, 1.5));
        let normal = count((BOT_SIGHT, BOT_ACCURACY, BOT_REACTION));
        let hard = count((7_000.0, 0.50, 0.35));
        let pro = count((10_000.0, 0.72, 0.18));
        assert!(hard >= 5 && hard <= 10, "hard={hard}");
        assert!(easy + normal > hard * 4, "easy={easy} normal={normal} hard={hard}");
        assert!(normal >= easy, "easy={easy} normal={normal}");
        assert!(pro <= 6, "pro={pro}");
        assert!(s.set_bot_difficulty("invalid").is_err());
        assert_eq!(s.combat_for(0), tiers[0]);
        let mut previous = (0.0, 0.0, f32::MAX);
        for difficulty in ["easy", "normal", "hard", "normal_pro", "fnc_pro"] {
            s.set_bot_difficulty(difficulty).unwrap();
            let current = s.combat_for(0);
            assert!(current.0 > previous.0, "{difficulty} sight range");
            assert!(current.1 > previous.1, "{difficulty} accuracy");
            assert!(current.2 < previous.2, "{difficulty} reaction time");
            assert!((0..99).all(|index| s.combat_for(index) == current));
            previous = current;
        }
    }

    #[test]
    fn toxic_offline_bots_emote_after_eliminating_a_player() {
        let mut s = solo(8);
        let toxic_idx = s.bots.iter().position(|b| b.personality == crate::bot_identity::Personality::Toxic).unwrap();
        landed(&mut s, toxic_idx, [5000.0, 5000.0]);
        s.set_bot_difficulty("fnc_pro").unwrap();
        s.bots[toxic_idx].body.inventory = crate::weapons::Inventory::default();
        s.bots[toxic_idx].body.inventory.add_weapon(WeaponKind::Shotgun);
        s.bots[toxic_idx].body.inventory.select(1);
        s.bots[toxic_idx].body.inventory.tick(1.0);
        s.bots[toxic_idx].seen_at = Some(0.0);
        s.time = 10.0;
        let mut victim = Player::standing(100, "you", [5200.0, 5000.0, 100.0]);
        victim.health = 10.0;
        for step in 0..20 {
            s.time = 10.0 + step as f32 * 0.9;
            s.bots[toxic_idx].body.inventory.tick(0.9);
            s.bot_shoot(toxic_idx, &mut victim, 2);
            if !victim.alive { break }
        }
        assert!(!victim.alive);
        assert_eq!(s.bots[toxic_idx].body.emote_started_at, Some(s.time));
        let actor = s.actors(&[])[toxic_idx].clone();
        assert_eq!(actor.pose, crate::protocol::PONY_POSE);
        assert_eq!(actor.held, None);
    }

    #[test]
    fn difficulty_changes_when_a_bot_can_attack() {
        let mut s = solo(1);
        s.bus.progress = 1.0;
        landed(&mut s, 0, [9500.0, 5000.0]);
        s.bots[0].body.inventory = crate::weapons::Inventory::default();
        s.bots[0].body.inventory.add_weapon(WeaponKind::AssaultRifle);
        s.bots[0].body.inventory.tick(1.0);
        let storm = s.storm.view();
        let mut player = Player::standing(100, "you", [5000.0, 5000.0, 100.0]);
        s.set_bot_difficulty("easy").unwrap();
        assert_eq!(s.bot_input(0, &storm, &[player.clone()]).1, None);
        s.set_bot_difficulty("hard").unwrap();
        assert_eq!(s.bot_input(0, &storm, &[player.clone()]).1, Some(0));
        s.bots[0].seen_at = Some(0.0);
        s.time = 0.4;
        s.bot_shoot(0, &mut player, 1);
        assert!(s.bots[0].next_shot > 0.4);
        s.set_bot_difficulty("fnc_pro").unwrap();
        s.bots[0].body.inventory.tick(1.0);
        s.bots[0].next_shot = 0.0;
        s.time = 0.2;
        s.bot_shoot(0, &mut player, 1);
        assert!(s.bots[0].next_shot > 0.2);
        s.set_bot_difficulty("easy").unwrap();
        s.bots[0].next_shot = 0.0;
        s.bot_shoot(0, &mut player, 1);
        assert_eq!(s.bots[0].next_shot, 0.0);
        assert!(s.set_bot_difficulty("invalid").is_err());
        assert_eq!(s.bot_combat, (3000.0, 0.15, 1.5));
    }

    #[test]
    fn the_real_island_gives_a_short_bus_ride_and_loot_everywhere() {
        let data = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../data");
        let (Ok(raw), Ok(actors)) = (std::fs::read(data.join("heights-1.8.1.bin")), std::fs::read_to_string(data.join("map-actors-1.8.1.json"))) else { return };
        let s = Solo::new(HeightMap::parse(&raw).unwrap(), Some(&actors), Settings::default());
        let ride = s.bus.length() / BUS_SPEED;
        assert!(ride > 25.0 && ride < 70.0, "bus ride {ride} s");
        assert!(s.storm.circles[0].1 > 100_000.0 && s.storm.circles[0].1 < 200_000.0, "first circle {}", s.storm.circles[0].1);
        let count = |k: ItemKind| s.items.iter().filter(|i| i.kind == k).count();
        assert!(count(ItemKind::Chest) > 100 && count(ItemKind::AmmoBox) > 100 && count(ItemKind::Pickup) > 500);
        assert_eq!(count(ItemKind::Chest), 259);
        assert_eq!(count(ItemKind::AmmoBox), 236);
        assert_eq!(count(ItemKind::Pickup), 1022);
        assert!(s.items.iter().any(|item| item.kind == ItemKind::Chest && item.pos == [69376.0, 11072.0, 101.0]));
        assert!(s.items.iter().any(|item| item.kind == ItemKind::Pickup && item.pos == [-7151.9, 31248.1, 1940.0]));
    }

    #[test]
    fn apollo_source_terrain_and_actors_load_together() {
        let data = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../data");
        let raw = std::fs::read(data.join("heights-12.41.bin")).unwrap();
        let actors = std::fs::read_to_string(data.join("map-actors-12.41.json")).unwrap();
        let map = HeightMap::parse(&raw).unwrap();
        assert_eq!((map.nx, map.ny, map.step), (2033, 2033, 128.0));
        assert!(map.ground_at(5632.0, 5120.0).is_some());
        let json: serde_json::Value = serde_json::from_str(&actors).unwrap();
        assert_eq!(warmup_positions(&json).len(), 100);
        let positions = actor_positions(&json);
        let count = |kind| positions.iter().filter(|(item, _)| *item == kind).count();
        assert_eq!(count(ItemKind::Chest), 135);
        assert_eq!(count(ItemKind::AmmoBox), 1);
        assert_eq!(count(ItemKind::Pickup), 617);
    }

    #[test]
    fn raised_farm_loot_stays_on_its_original_floor_and_can_be_collected() {
        let map = HeightMap::parse(include_bytes!("../../data/heights-1.8.1.bin")).unwrap();
        let mut simulation = Solo::new(map, None, Settings { bots: 0, seed: 1, storm_speed: 1.0 });
        assert!(simulation.terrain.floor(-32740.0, 2596.0) < 400.0);
        simulation.items.clear();
        simulation.spawn_item(ItemKind::Pickup, [-32740.0, 2596.0, 1160.0]);
        simulation.spawn_item(ItemKind::Chest, [-32096.0, 2724.0, 1160.0]);
        assert_eq!(simulation.items[0].pos[2], 1180.0);
        assert_eq!(simulation.items[1].pos[2], 1160.0);
        let mut player = Player::standing(100, "looter", [-32740.0, 2596.0, 1160.0]);
        assert!(matches!(simulation.interact(&mut player), Pickup::Opened(_)));
        assert_ne!(player.inventory.current(), WeaponKind::Pickaxe);
        player.pos = [-32096.0, 2724.0, 1160.0];
        assert_eq!(simulation.prompt(&player).as_deref(), Some("Open chest"));
        assert!(matches!(simulation.interact(&mut player), Pickup::Opened(_)));
        assert!(simulation.items.iter().any(|item| WeaponKind::from_asset(&item.asset).is_some_and(|kind| kind.healing().is_some())));
        simulation.items.retain(|item| item.kind == ItemKind::Chest);
        assert_eq!(simulation.interact(&mut player), Pickup::Nothing);
    }

    #[test]
    fn chests_come_from_world_positions_and_skip_building_local_ones() {
        let json = r#"{"actors":[
            {"kind":"chest","package":"/Game/Athena/Maps/Buildings/3x3/Barn","location":[1,2,3],"instances":[[5000,5000,100],[6000,6000,100]]},
            {"kind":"chest","package":"/Game/Athena/Maps/Buildings/3x3/Barn","location":[1,2,3]},
            {"kind":"ammobox","package":"/Game/Athena/Maps/Athena_Terrain_LS_01","location":[7000,7000,900],"always_loaded":true},
            {"kind":"chest","package":"/Game/Athena/Maps/POI/Tunnel","location":[-256,-1216,101],"world_location":[69376,11072,101]},
            {"kind":"chest","package":"/Game/Athena/Maps/POI/Unused","location":[100,100,100]},
            {"kind":"playerstart","package":"/Game/Athena/Maps/Athena_Faceoff","location":[0,0,0]}]}"#;
        let s = Solo::new(flat(100, None).map, Some(json), Settings { bots: 0, seed: 1, storm_speed: 1.0 });
        assert_eq!(s.items.len(), 4);
        assert_eq!(s.items[2].pos, [7000.0, 7000.0, 900.0], "original elevated placements stay above the terrain");
        assert_eq!(s.items[3].pos, [69376.0, 11072.0, 101.0]);
    }

    #[test]
    fn chapter_five_bots_move_while_healing_and_society_bosses_patrol_pois() {
        let map = HeightMap { min_x: -100_000.0, min_y: -100_000.0, step: 10_000.0, nx: 21, ny: 21, ground: vec![Some(100.0); 21 * 21] };
        let mut ch5 = Solo::new(map, None, Settings { bots: 6, seed: 3, storm_speed: 1.0 });
        ch5.set_bot_difficulty("mixed").unwrap();
        landed(&mut ch5, 2, [5_000.0, 5_000.0]);
        ch5.set_rules(true, true);
        ch5.time = WARMUP_SECONDS + 10.0;
        ch5.bots[2].boss = true;
        ch5.bots[2].poi_home = Some([5_000.0, 5_000.0]);
        ch5.bots[2].goal = [5_000.0, 5_000.0];
        assert_eq!(ch5.combat_for(2), (10_000.0, 0.72, 0.18));
        assert_eq!(ch5.bots[2].body.health, 600.0);
        assert_eq!(ch5.bots[2].body.shield, 400.0);
        assert_eq!(ch5.bots[2].body.overshield, 0.0);
        ch5.bots[2].body.shield = 200.0;
        ch5.bots[2].body.since_hurt = 3.4;
        let mut storm = ch5.storm_view();
        storm.center = [5_000.0, 5_000.0];
        storm.radius = 200_000.0;
        storm.next_center = storm.center;
        storm.next_radius = storm.radius;
        ch5.step_bots(0.05, &storm, &mut []);
        assert_eq!(ch5.bots[2].body.shield, 200.0);
        ch5.step_bots(0.1, &storm, &mut []);
        assert!((ch5.bots[2].body.shield - 201.8).abs() < 0.01);
        ch5.bots[2].body.shield = 80.0;
        ch5.bots[2].body.since_hurt = 0.0;
        ch5.step_bots(0.1, &storm, &mut []);
        assert_eq!(ch5.bots[2].body.shield, 80.0);
        assert_eq!(ch5.bots[2].body.medallions, 1);
        ch5.bots[2].body.since_hurt = 3.4;
        ch5.step_bots(0.05, &storm, &mut []);
        assert_eq!(ch5.bots[2].body.shield, 80.0);
        ch5.step_bots(0.1, &storm, &mut []);
        assert!((ch5.bots[2].body.shield - 81.8).abs() < 0.01);

        ch5.bots[2].body.health = 50.0;
        ch5.bots[2].body.hurt_at = 0.0;
        ch5.bots[2].body.inventory.add_item(WeaponKind::Medkit, 1, 1);
        let (heal_input, _) = ch5.bot_input(2, &storm, &[]);
        assert!(ch5.bots[2].body.inventory.using.is_some());
        assert!(heal_input.right.abs() > 0.0 && !heal_input.sprint, "Chapter 5 bots strafe while healing without cancelling");

        let mut s1 = solo(1);
        s1.time = WARMUP_SECONDS + 10.0;
        landed(&mut s1, 0, [5_000.0, 5_000.0]);
        s1.bots[0].body.health = 50.0;
        s1.bots[0].body.hurt_at = 0.0;
        s1.bots[0].body.inventory.add_item(WeaponKind::Medkit, 1, 1);
        let s1_storm = s1.storm_view();
        let (s1_heal_input, _) = s1.bot_input(0, &s1_storm, &[]);
        assert_eq!(s1_heal_input, Input::default(), "1.8.1 bots stand still while healing");

        let mut mod_round = solo(0);
        mod_round.set_rules(true, false);
        let bench_pos = [5_000.0, 5_000.0, mod_round.terrain.floor(5_000.0, 5_000.0) + ITEM_LIFT];
        mod_round.place_item(ItemKind::Pickup, bench_pos, crate::protocol::MOD_BENCH_ASSET.into(), 1);
        let mut player = Player::standing(100, "modder", [5_000.0, 5_000.0, mod_round.terrain.floor(5_000.0, 5_000.0)]);
        player.configure_rules(true, false);
        assert_eq!(mod_round.prompt(&player).as_deref(), Some("Use Weapon Mod Bench"));
        assert_eq!(mod_round.interact(&mut player), Pickup::Opened(vec!["Equip a weapon to use the Mod Bench".into()]));
        player.inventory.add_item(WeaponKind::AssaultRifle, 10, 1);
        player.inventory.select(1);
        assert_eq!(mod_round.interact(&mut player), Pickup::Opened(vec!["Modded Striker AR (Legendary)".into()]));
        assert_eq!(player.inventory.slot().unwrap().rarity, 4);
        assert_eq!(player.inventory.slot().unwrap().loaded, WeaponKind::AssaultRifle.stats_for(4).magazine);
        assert_eq!(mod_round.interact(&mut player), Pickup::Opened(vec!["Weapon already fully modded".into()]));
        assert!(mod_round.items.iter().any(|i| i.asset == crate::protocol::MOD_BENCH_ASSET && !i.opened), "Mod Bench remains reusable");
    }

    #[test]
    fn society_guards_hold_boss_pois_without_friendly_fire() {
        let map = HeightMap { min_x: -100_000.0, min_y: -100_000.0, step: 10_000.0, nx: 21, ny: 21, ground: vec![Some(100.0); 21 * 21] };
        let mut game = Solo::new(map, None, Settings { bots: 15, seed: 3, storm_speed: 1.0 });
        game.set_rules(true, true);
        game.set_bot_difficulty("easy").unwrap();
        for boss_index in 0..5 {
            let home = game.bots[boss_index].poi_home.unwrap();
            assert!(game.bots[boss_index].boss);
            for slot in 0..2 {
                let guard = &game.bots[5 + boss_index * 2 + slot];
                assert_eq!(guard.poi_home, Some(home));
                assert!(!guard.boss);
                assert_eq!((guard.body.health, guard.body.shield, guard.body.overshield), (100.0, 75.0, 0.0));
                assert_eq!(guard.body.medallions, 0);
                assert_eq!(game.combat_for(5 + boss_index * 2 + slot), (7_000.0, 0.50, 0.35));
            }
        }
        for index in 0..game.bots.len() {
            if index != 0 && index != 5 {
                game.bots[index].body.alive = false;
            }
        }
        game.time = WARMUP_SECONDS + 10.0;
        game.step_fights();
        assert_eq!(game.bots[0].next_shot, 0.0);
        assert_eq!(game.bots[5].next_shot, 0.0);
        let guard_pos = game.bots[5].body.pos;
        let mut player = Player::standing(100, "Target", [guard_pos[0] + 300.0, guard_pos[1], guard_pos[2]]);
        let mut storm = game.storm_view();
        storm.center = [guard_pos[0], guard_pos[1]];
        storm.radius = 200_000.0;
        assert_eq!(game.bot_input(5, &storm, &[player.clone()]).1, Some(0));
        game.bots[5].body.inventory.tick(1.0);
        game.bots[5].seen_at = Some(game.time - 0.5);
        game.bot_shoot(5, &mut player, 2);
        assert!(game.bots[5].next_shot > game.time);
    }

    #[test]
    fn society_guards_spawn_on_the_real_helios_heightmap() {
        let map = HeightMap::parse(include_bytes!("../../data/heights-28.01.bin")).unwrap();
        let mut game = Solo::new(map, None, Settings { bots: 15, seed: 3, storm_speed: 1.0 });
        game.set_rules(true, false);
        assert_eq!(game.bots.iter().filter(|bot| bot.boss).count(), 5);
        assert_eq!(game.bots.iter().filter(|bot| bot.poi_home.is_some() && !bot.boss).count(), 10);
        for guard in game.bots.iter().filter(|bot| bot.poi_home.is_some() && !bot.boss) {
            assert!(!game.terrain.water(guard.body.pos[0], guard.body.pos[1]));
        }
    }

    #[test]
    fn bots_reacquire_a_new_visible_target_before_firing() {
        let mut simulation = solo(1);
        landed(&mut simulation, 0, [5000.0, 5000.0]);
        simulation.bots[0].body.inventory.add_weapon(WeaponKind::AssaultRifle);
        simulation.bots[0].body.inventory.select(1);
        simulation.bots[0].body.inventory.tick(1.0);
        simulation.time = 10.0;
        let mut storm = simulation.storm_view();
        storm.center = [5000.0, 5000.0];
        storm.next_center = storm.center;
        storm.radius = 10000.0;
        storm.next_radius = storm.radius;
        let mut first = Player::standing(100, "first", [5500.0, 5000.0, 100.0]);
        let second = Player::standing(101, "second", [5000.0, 5700.0, 100.0]);
        assert_eq!(simulation.bot_input(0, &storm, &[first.clone(), second.clone()]).1, Some(0));
        simulation.bots[0].seen_at = Some(simulation.time);
        simulation.time += 1.0;
        first.alive = false;
        assert_eq!(simulation.bot_input(0, &storm, &[first, second]).1, Some(1));
        assert_eq!(simulation.bots[0].seen_at, None);
    }

    #[test]
    fn multiple_bots_reset_reaction_time_independently_when_targets_swap() {
        for ch5 in [false, true] {
            let mut simulation = solo(2);
            simulation.ch5 = ch5;
            landed(&mut simulation, 0, [5000.0, 5000.0]);
            landed(&mut simulation, 1, [10000.0, 5000.0]);
            for bot in &mut simulation.bots {
                bot.body.inventory.add_weapon(WeaponKind::AssaultRifle);
                bot.body.inventory.select(1);
                bot.body.inventory.tick(1.0);
            }
            simulation.time = 10.0;
            let mut storm = simulation.storm_view();
            storm.center = [7500.0, 5000.0];
            storm.next_center = storm.center;
            storm.radius = 20000.0;
            storm.next_radius = storm.radius;
            let mut players = [
                Player::standing(100, "first", [5500.0, 5000.0, 100.0]),
                Player::standing(101, "second", [10500.0, 5000.0, 100.0]),
            ];
            assert_eq!(simulation.bot_input(0, &storm, &players).1, Some(0));
            assert_eq!(simulation.bot_input(1, &storm, &players).1, Some(1));
            simulation.bots[0].seen_at = Some(simulation.time);
            simulation.bots[1].seen_at = Some(simulation.time);
            players[0].pos[0] = 10500.0;
            players[1].pos[0] = 5500.0;
            simulation.time += 1.0;
            assert_eq!(simulation.bot_input(0, &storm, &players).1, Some(1));
            assert_eq!(simulation.bot_input(1, &storm, &players).1, Some(0));
            assert_eq!(simulation.bots[0].seen_target, Some(101));
            assert_eq!(simulation.bots[1].seen_target, Some(100));
            assert!(simulation.bots.iter().all(|bot| bot.seen_at.is_none()));
        }
    }
}
