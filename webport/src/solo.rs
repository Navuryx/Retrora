use crate::bridge::{ActorKind, Cause, Item, ItemKind, ServerMessage, StormView, PROTOCOL};
use crate::player::{Input, Phase, Player, Terrain, HEIGHT, RADIUS};
use crate::terrain::HeightMap;
use crate::weapons::{along, ray_capsule, Ammo, Stats, WeaponKind};

pub const TICK_MS: u32 = 100;
pub const BUS_SPEED: f32 = 6_000.0;
const BUS_REACH: f32 = 0.85;
pub const BUS_ABOVE_PEAK: f32 = 9_000.0;
pub const REACH: f32 = 300.0;
pub const REACH_UP: f32 = 500.0;
const ITEM_LIFT: f32 = 20.0;
const ITEM_SNAP_ABOVE: f32 = 400.0;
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
    pub goal: [f32; 2],
    pub drop_at: f32,
    pub next_shot: f32,
    pub seen_at: Option<f32>,
    pub strafe: f32,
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
    pub items: Vec<Item>,
    pub storm: Storm,
    pub ended: Option<Option<u32>>,
    land: Vec<[f32; 2]>,
    center: [f32; 2],
    next_fight: f32,
    next_item: u32,
    items_changed: bool,
    pending: Vec<ServerMessage>,
}

fn distance2(a: [f32; 2], b: [f32; 2]) -> f32 {
    ((a[0] - b[0]).powi(2) + (a[1] - b[1]).powi(2)).sqrt()
}

fn distance3(a: [f32; 3], b: [f32; 3]) -> f32 {
    ((a[0] - b[0]).powi(2) + (a[1] - b[1]).powi(2) + (a[2] - b[2]).powi(2)).sqrt()
}

fn land_cells(map: &HeightMap) -> Vec<[f32; 2]> {
    let mut out = Vec::new();
    for iy in 0..map.ny {
        for ix in 0..map.nx {
            if map.at(ix, iy).is_some() {
                out.push([map.min_x + ix as f32 * map.step, map.min_y + iy as f32 * map.step]);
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
            Some([l[0].as_f64()? as f32, l[1].as_f64()? as f32, l[2].as_f64()? as f32])
        };
        if let Some(instances) = a["instances"].as_array().filter(|i| !i.is_empty()) {
            out.extend(instances.iter().filter_map(point).map(|p| (kind, p)));
        } else if !a["package"].as_str().unwrap_or("").contains("/Buildings/") {
            out.extend(point(&a["location"]).map(|p| (kind, p)));
        }
    }
    out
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
        let mut solo = Solo {
            terrain,
            settings,
            rng: Rng::new(settings.seed),
            time: 0.0,
            tick: 0,
            bus: Bus { from: [0.0; 3], to: [0.0; 3], progress: 0.0 },
            bots: Vec::new(),
            items: Vec::new(),
            storm: Storm { circles: Vec::new(), time: 0.0 },
            ended: None,
            land,
            center,
            next_fight: 0.0,
            next_item: 10_000,
            items_changed: true,
            pending: Vec::new(),
        };
        solo.bus = solo.plan_bus();
        solo.storm = solo.plan_storm();
        if let Some(json) = actors_json.and_then(|t| serde_json::from_str::<serde_json::Value>(t).ok()) {
            for (kind, pos) in actor_positions(&json) {
                solo.spawn_item(kind, pos);
            }
        }
        for id in 1..=settings.bots {
            let bot = solo.new_bot(id);
            solo.bots.push(bot);
        }
        solo.next_fight = solo.fight_gap();
        solo
    }

    pub fn welcome(&self, you: u32) -> ServerMessage {
        let spawn = self.bus.pos();
        ServerMessage::Welcome { protocol: PROTOCOL, you, match_id: format!("solo-{}", self.settings.seed), tick_ms: TICK_MS, spawn, time: self.time as f64, bus: None, admin: false }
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
        let i = (self.rng.next() % self.land.len() as u64) as usize;
        self.land[i]
    }

    fn plan_bus(&mut self) -> Bus {
        let angle = self.rng.range(0.0, std::f32::consts::TAU);
        let half = self.extent() * BUS_REACH;
        let offset = self.rng.range(-0.25, 0.25) * half;
        let (dir, side) = ([angle.cos(), angle.sin()], [-angle.sin(), angle.cos()]);
        let mid = [self.center[0] + side[0] * offset, self.center[1] + side[1] * offset];
        let z = self.terrain.highest + BUS_ABOVE_PEAK;
        Bus { from: [mid[0] - dir[0] * half, mid[1] - dir[1] * half, z], to: [mid[0] + dir[0] * half, mid[1] + dir[1] * half, z], progress: 0.0 }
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
        let mut body = Player::new(id, &format!("Bot {id:02}"));
        body.inventory.add_weapon(self.rng.pick(&WeaponKind::GUNS));
        body.shield = self.rng.pick(&[0.0, 0.0, 25.0, 50.0]);
        Bot { body, goal: [0.0; 2], drop_at: self.rng.range(0.1, 0.9), next_shot: 0.0, seen_at: None, strafe: 1.0 }
    }

    fn fight_gap(&mut self) -> f32 {
        MATCH_FIGHTS_SECONDS / self.settings.bots.max(1) as f32 * self.rng.range(0.6, 1.4) / self.settings.storm_speed.max(0.1)
    }

    fn spawn_item(&mut self, kind: ItemKind, pos: [f32; 3]) -> u32 {
        let floor = self.terrain.floor(pos[0], pos[1]);
        let z = if pos[2] < floor || pos[2] > floor + ITEM_SNAP_ABOVE { floor } else { pos[2] };
        let z = if kind == ItemKind::Pickup { z + ITEM_LIFT } else { z };
        let (asset, count) = if kind == ItemKind::Pickup {
            let w = self.rng.pick(&WeaponKind::GUNS);
            (w.stats().asset.to_string(), w.stats().ammo_pack())
        } else {
            (String::new(), 1)
        };
        self.place_item(kind, [pos[0], pos[1], z], asset, count)
    }

    fn place_item(&mut self, kind: ItemKind, pos: [f32; 3], asset: String, count: u32) -> u32 {
        let id = self.next_item;
        self.next_item += 1;
        self.items.push(Item { id, kind, pos, asset, count, opened: false });
        self.items_changed = true;
        id
    }

    pub fn storm_view(&self) -> StormView {
        self.storm.view()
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
            .min_by(|a, b| a.1.total_cmp(&b.1))
            .map(|(k, _)| k)
    }

    pub fn prompt(&self, p: &Player) -> Option<String> {
        let item = &self.items[self.nearest_item(p)?];
        Some(match item.kind {
            ItemKind::Chest => "Open chest".to_string(),
            ItemKind::AmmoBox => "Open ammo box".to_string(),
            ItemKind::Pickup => format!("Pick up {}", WeaponKind::from_asset(&item.asset).map(|w| w.stats().name).unwrap_or("item")),
        })
    }

    fn give_weapon(&mut self, p: &mut Player, kind: WeaponKind, ammo_packs: u32) -> String {
        let stats = kind.stats();
        if let Some(dropped) = p.inventory.add_weapon(kind) {
            let at = [p.pos[0] + 60.0, p.pos[1], p.pos[2] + ITEM_LIFT];
            self.place_item(ItemKind::Pickup, at, dropped.kind.stats().asset.to_string(), 0);
        }
        if let Some(ammo) = stats.ammo {
            p.inventory.add_ammo(ammo, stats.ammo_pack() * ammo_packs);
        }
        stats.name.to_string()
    }

    pub fn interact(&mut self, p: &mut Player) -> Pickup {
        let Some(k) = self.nearest_item(p) else { return Pickup::Nothing };
        let item = self.items[k].clone();
        let mut got = Vec::new();
        match item.kind {
            ItemKind::Chest => {
                self.items[k].opened = true;
                let weapon = self.rng.pick(&WeaponKind::GUNS);
                got.push(self.give_weapon(p, weapon, 2));
                if self.rng.unit() < 0.5 {
                    p.add_shield(50.0);
                    got.push("Shield +50".into());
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
            ItemKind::Pickup => {
                self.items.remove(k);
                if let Some(weapon) = WeaponKind::from_asset(&item.asset) {
                    got.push(self.give_weapon(p, weapon, 0));
                    if let Some(ammo) = weapon.stats().ammo {
                        p.inventory.add_ammo(ammo, item.count);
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
        let weapon = body.inventory.current();
        if weapon != WeaponKind::Pickaxe {
            let stats = weapon.stats();
            self.place_item(ItemKind::Pickup, at, stats.asset.to_string(), stats.ammo_pack());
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
        let length = self.bus.length().max(1.0);
        self.bus.progress = (self.bus.progress + BUS_SPEED * dt / length).min(1.0);
        let at = self.bus.pos();
        for p in players.iter_mut() {
            p.ride(at);
            if self.bus.done() {
                p.jump_out();
            }
        }
        for i in 0..self.bots.len() {
            let b = &mut self.bots[i];
            b.body.ride(at);
            if b.body.phase == Phase::Bus && (self.bus.progress >= b.drop_at || self.bus.done()) {
                b.body.jump_out();
                b.body.yaw = self.bus.yaw() + 90.0 * if self.rng.unit() < 0.5 { 1.0 } else { -1.0 };
                let goal = self.random_land([at[0], at[1]], DROP_SPREAD);
                self.bots[i].goal = goal;
            }
        }
    }

    fn bot_input(&mut self, i: usize, storm: &StormView, players: &[Player]) -> (Input, Option<usize>) {
        let body = self.bots[i].body.clone();
        let target = players
            .iter()
            .enumerate()
            .filter(|(_, p)| p.alive && p.phase != Phase::Bus)
            .map(|(k, p)| (k, distance3(p.eye(), body.eye())))
            .filter(|(_, d)| *d < BOT_SIGHT)
            .filter(|(k, _)| body.phase == Phase::Ground && self.terrain.clear_line(body.eye(), players[*k].eye()))
            .min_by(|a, b| a.1.total_cmp(&b.1));
        let mut input = Input::default();
        if let Some((k, d)) = target {
            let p = &players[k];
            self.bots[i].body.yaw = (p.pos[1] - body.pos[1]).atan2(p.pos[0] - body.pos[0]).to_degrees();
            if d > BOT_CLOSE {
                input.forward = 1.0;
            } else {
                if self.rng.unit() < 0.02 {
                    self.bots[i].strafe = -self.bots[i].strafe;
                }
                input.right = self.bots[i].strafe;
            }
            return (input, Some(k));
        }
        self.bots[i].seen_at = None;
        if body.phase == Phase::Ground {
            let outside_next = distance2([body.pos[0], body.pos[1]], storm.next_center) > storm.next_radius * 0.8;
            let goal_outside = distance2(self.bots[i].goal, storm.next_center) > storm.next_radius * 0.8;
            if outside_next && goal_outside {
                self.bots[i].goal = self.random_land(storm.next_center, storm.next_radius * 0.5);
            } else if distance2([body.pos[0], body.pos[1]], self.bots[i].goal) < 150.0 {
                self.bots[i].goal = self.random_land([body.pos[0], body.pos[1]], BOT_WANDER);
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
        let now = self.time;
        let bot = &mut self.bots[i];
        let seen = *bot.seen_at.get_or_insert(now);
        if now - seen < BOT_REACTION || now < bot.next_shot {
            return;
        }
        let stats = bot.body.inventory.current().stats();
        let d = distance3(bot.body.eye(), target.eye());
        bot.next_shot = now + (1.0 / stats.rate).max(BOT_SHOT_GAP) * self.rng.range(0.8, 1.4);
        let chance = BOT_ACCURACY * (1.0 - 0.6 * d / BOT_SIGHT);
        if self.rng.unit() >= chance {
            return;
        }
        let id = bot.body.id;
        if target.damage(stats.damage_at(d), false, now) {
            self.eliminate_player(target, Some(id), Cause::Bot, alive_before);
        }
    }

    fn step_bots(&mut self, dt: f32, storm: &StormView, players: &mut [Player]) {
        for i in 0..self.bots.len() {
            if !self.bots[i].body.alive || self.bots[i].body.phase == Phase::Bus {
                continue;
            }
            let (input, target) = self.bot_input(i, storm, players);
            let terrain = &self.terrain;
            self.bots[i].body.update(&input, dt, terrain);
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
            if b.alive && b.phase != Phase::Bus && Storm::outside(storm, b.pos) && b.damage(storm.damage * dt, true, now) {
                let id = b.id;
                self.pending.push(ServerMessage::Eliminated { victim: id, by: None, cause: Cause::Storm });
            }
        }
        let alive = self.alive(players);
        for p in players.iter_mut() {
            if p.alive && p.phase != Phase::Bus && Storm::outside(storm, p.pos) {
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
        self.next_fight = self.time + self.fight_gap();
        let landed: Vec<usize> = (0..self.bots.len()).filter(|&i| self.bots[i].body.alive && self.bots[i].body.phase == Phase::Ground && self.bots[i].seen_at.is_none()).collect();
        if landed.len() < 2 {
            return;
        }
        let killer = self.rng.pick(&landed);
        let at = self.bots[killer].body.pos;
        let victim = landed.iter().copied().filter(|&v| v != killer).min_by(|&a, &b| distance3(self.bots[a].body.pos, at).total_cmp(&distance3(self.bots[b].body.pos, at)));
        if let Some(v) = victim {
            let now = self.time;
            self.bots[v].body.damage(f32::MAX, false, now);
            self.bots[killer].body.kills += 1;
            self.drop_loot(v);
            let (victim, by) = (self.bots[v].body.id, self.bots[killer].body.id);
            self.pending.push(ServerMessage::Eliminated { victim, by: Some(by), cause: Cause::Bot });
        }
    }

    pub fn actors(&self, players: &[Player]) -> Vec<crate::bridge::Actor> {
        let bots = self.bots.iter().map(|b| &b.body).filter(|b| b.phase != Phase::Bus).map(|b| b.actor(ActorKind::Bot));
        let humans = players.iter().filter(|p| p.phase != Phase::Bus).map(|p| p.actor(ActorKind::Player));
        bots.chain(humans).collect()
    }

    pub fn step(&mut self, dt: f32, players: &mut [Player]) -> Vec<ServerMessage> {
        let dt = dt.clamp(0.0, 0.25);
        if self.ended.is_some() {
            return std::mem::take(&mut self.pending);
        }
        self.time += dt;
        self.tick += 1;
        self.step_bus(dt, players);
        self.storm.time += dt * self.settings.storm_speed;
        let storm = self.storm.view();
        self.step_bots(dt, &storm, players);
        self.step_storm(dt, &storm, players);
        self.step_fights();
        let mut out = std::mem::take(&mut self.pending);
        if self.items_changed {
            self.items_changed = false;
            out.push(ServerMessage::Items { items: self.items.clone() });
        }
        let left = self.alive(players) as u32;
        out.push(ServerMessage::State { tick: self.tick, time: self.time as f64, actors: self.actors(players), storm: Some(storm), players_left: left });
        if left <= 1 {
            let winner = self.bots.iter().map(|b| &b.body).chain(players.iter()).find(|p| p.alive).map(|p| p.id);
            for p in players.iter_mut().filter(|p| p.alive) {
                p.place = Some(1);
            }
            self.ended = Some(winner);
            out.push(ServerMessage::End { winner });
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
        assert!(out.contains(&ServerMessage::End { winner: Some(100) }));
        assert_eq!(you[0].place, Some(1));
    }

    #[test]
    fn hitscan_hits_the_bot_in_the_crosshair_and_misses_beside_it() {
        let mut s = solo(1);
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
    fn a_chest_gives_a_weapon_and_opens_once() {
        let mut s = solo(0);
        let id = s.place_item(ItemKind::Chest, [5000.0, 5000.0, 100.0], String::new(), 1);
        let mut you = Player::standing(100, "you", [5100.0, 5000.0, 100.0]);
        assert_eq!(s.prompt(&you).as_deref(), Some("Open chest"));
        let Pickup::Opened(got) = s.interact(&mut you) else { panic!("nothing opened") };
        assert!(!got.is_empty());
        assert_ne!(you.inventory.current(), WeaponKind::Pickaxe);
        let ammo = you.inventory.current().stats().ammo.unwrap();
        assert!(you.inventory.reserve(ammo) > 0);
        assert!(s.items.iter().find(|i| i.id == id).unwrap().opened);
        assert_eq!(s.prompt(&you), None);
        assert_eq!(s.interact(&mut you), Pickup::Nothing);
        let far = Player::standing(101, "far", [6000.0, 5000.0, 100.0]);
        s.place_item(ItemKind::AmmoBox, [5000.0, 6000.0, 100.0], String::new(), 1);
        assert_eq!(s.prompt(&far), None);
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
    fn the_real_island_gives_a_short_bus_ride_and_loot_everywhere() {
        let data = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../data");
        let (Ok(raw), Ok(actors)) = (std::fs::read(data.join("heights-1.8.1.bin")), std::fs::read_to_string(data.join("map-actors-1.8.1.json"))) else { return };
        let s = Solo::new(HeightMap::parse(&raw).unwrap(), Some(&actors), Settings::default());
        let ride = s.bus.length() / BUS_SPEED;
        assert!(ride > 25.0 && ride < 70.0, "bus ride {ride} s");
        assert!(s.storm.circles[0].1 > 100_000.0 && s.storm.circles[0].1 < 200_000.0, "first circle {}", s.storm.circles[0].1);
        let count = |k: ItemKind| s.items.iter().filter(|i| i.kind == k).count();
        assert!(count(ItemKind::Chest) > 100 && count(ItemKind::AmmoBox) > 100 && count(ItemKind::Pickup) > 500);
        assert!(s.items.iter().all(|i| i.pos[2] >= s.terrain.floor(i.pos[0], i.pos[1]) - 1.0));
    }

    #[test]
    fn chests_come_from_world_positions_and_skip_building_local_ones() {
        let json = r#"{"actors":[
            {"kind":"chest","package":"/Game/Athena/Maps/Buildings/3x3/Barn","location":[1,2,3],"instances":[[5000,5000,100],[6000,6000,100]]},
            {"kind":"chest","package":"/Game/Athena/Maps/Buildings/3x3/Barn","location":[1,2,3]},
            {"kind":"ammobox","package":"/Game/Athena/Maps/Athena_Terrain_LS_01","location":[7000,7000,900]},
            {"kind":"playerstart","package":"/Game/Athena/Maps/Athena_Faceoff","location":[0,0,0]}]}"#;
        let s = Solo::new(flat(100, None).map, Some(json), Settings { bots: 0, seed: 1, storm_speed: 1.0 });
        assert_eq!(s.items.len(), 3);
        assert_eq!(s.items[2].pos, [7000.0, 7000.0, 100.0], "floating loot is put on the ground");
    }
}
