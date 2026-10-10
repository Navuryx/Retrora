//! The browser match (`wss://retrora.org/match/`): one shared Battle Royale for browser players and bots. The server
//! decides every shot, every chest and every elimination; a browser only says where it is and what it pressed.
//! The messages are `webport/src/protocol.rs` and the weapons `webport/src/weapons.rs`, the same files the browser builds.

use crate::bots::{self, BusPath, Event, Ground, Killer, Player, State, Storm, Zone};
use crate::protocol::*;
use crate::weapons::{along, ray_capsule, Ammo, Inventory, WeaponKind, SLOTS};
use std::collections::HashMap;

pub const MAX_WEB_PLAYERS: usize = 16;
const WEB_ID_BASE: u32 = 1000;
const MAX_STEP_PER_TICK: f32 = 2_500.0;
const PAWN_HALF_HEIGHT: f32 = 90.0;
const PAWN_HEIGHT: f32 = 180.0;
const PAWN_RADIUS: f32 = 40.0;
const EYE_ABOVE_CENTRE: f32 = 70.0;
const WARMUP: f32 = 20.0;
const LANDED_ABOVE_GROUND: f32 = 300.0;
/// No one joins in the last seconds of the drop: they could not get off the bus in time.
const JOIN_CLOSES_BEFORE_DROP_ENDS: f32 = 8.0;
const REACH: f32 = 300.0;
const REACH_UP: f32 = 500.0;
/// How far from your eye a shot may start (the camera sits behind and above the pawn).
const ORIGIN_SLACK: f32 = 450.0;
const MAX_HEALTH: f32 = 100.0;
const MAX_SHIELD: f32 = 100.0;
const ITEM_LIFT: f32 = 20.0;
const FRAMES_PER_SECOND: u32 = 40;
pub const IN_PROGRESS: &str = "a match is in progress";

#[derive(Debug, Clone)]
pub struct WebPlayer {
    pub name: String,
    pub pos: [f32; 3],
    pub yaw: f32,
    pub health: f32,
    pub shield: f32,
    pub alive: bool,
    pub inventory: Inventory,
    pub kills: u32,
    pub admin: bool,
    pub cheats: CheatsView,
    /// What the browser says the pawn is doing (its animation).
    pub pose: u8,
    last_move: f32,
    hurt: f32,
}

impl WebPlayer {
    fn feet(&self) -> [f32; 3] {
        [self.pos[0], self.pos[1], self.pos[2] - PAWN_HALF_HEIGHT]
    }

    fn eye(&self) -> [f32; 3] {
        [self.pos[0], self.pos[1], self.pos[2] + EYE_ABOVE_CENTRE]
    }

    fn hurt_by(&mut self, amount: f32) -> bool {
        if !self.alive || self.cheats.god || amount <= 0.0 {
            return false;
        }
        let (h, s) = bots::apply_damage(self.health, self.shield, amount);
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

pub struct SharedMatch {
    pub id: String,
    bots: bots::Bots,
    storm: Storm,
    bus: BusPath,
    ground: Box<dyn Ground + Send>,
    players: HashMap<u32, WebPlayer>,
    next_id: u32,
    items: Vec<Item>,
    next_item: u32,
    rng: bots::Rng,
    log: Vec<ServerMessage>,
    ended: Option<Option<u32>>,
    ended_at: Option<f32>,
    ever_joined: bool,
    now: f32,
    tick: u64,
}

fn distance(a: [f32; 3], b: [f32; 3]) -> f32 {
    ((a[0] - b[0]).powi(2) + (a[1] - b[1]).powi(2) + (a[2] - b[2]).powi(2)).sqrt()
}

fn tuple(p: [f32; 3]) -> bots::Vec3 {
    (p[0], p[1], p[2])
}

fn array(p: bots::Vec3) -> [f32; 3] {
    [p.0, p.1, p.2]
}

pub fn inventory_view(inv: &Inventory) -> InventoryView {
    InventoryView { slots: inv.slots.iter().map(|s| s.map(|s| SlotView { weapon: s.kind.stats().asset.to_string(), loaded: s.loaded })).collect(), ammo: inv.ammo }
}

impl SharedMatch {
    /// A match made at server time `created_at`: its bus leaves `WARMUP` seconds later.
    pub fn new(id: String, count: u32, difficulty: crate::gameplay::Difficulty, seed: u64, ground: Box<dyn Ground + Send>, mut bus: BusPath, items: Vec<Item>, created_at: f32) -> Self {
        bus.started_at = created_at + WARMUP;
        let bots = bots::Bots::new(count, difficulty, seed, &bus, 1, ground.as_ref());
        let mut rng = bots::Rng::new(seed ^ 0x5707);
        let island = crate::gameserver::island_zone(ground.as_ref(), &mut rng);
        let storm = Storm::new(bus.started_at + bus.duration, island, &mut rng, ground.as_ref());
        let next_item = items.iter().map(|i| i.id).max().unwrap_or(0) + 1;
        SharedMatch {
            id,
            bots,
            storm,
            bus,
            ground,
            players: HashMap::new(),
            next_id: WEB_ID_BASE,
            items,
            next_item,
            rng: bots::Rng::new(seed ^ 0x1007),
            log: Vec::new(),
            ended: None,
            ended_at: None,
            ever_joined: false,
            now: created_at,
            tick: 0,
        }
    }

    pub fn for_island(seed: u64, created_at: f32) -> Result<Self, String> {
        let ground = crate::gameserver::bot_ground()?;
        let mut bus = BusPath::random(&mut bots::Rng::new(seed), 0.0, crate::gameserver::BUS_HEIGHT, crate::gameserver::BUS_SPEED);
        if let Some(map) = crate::gameserver::island_map() {
            bus.fit_to_land(map);
        }
        let settings = crate::gameplay::bots();
        let count = if settings.enabled { settings.count } else { std::env::var("RETRORA_GS_WEB_BOTS").ok().and_then(|v| v.parse().ok()).unwrap_or(24) };
        Ok(Self::new(format!("web-{seed:x}"), count, settings.difficulty, seed, ground, bus, map_items(), created_at))
    }

    pub fn players(&self) -> usize {
        self.players.len()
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
        if self.ended.is_some() || self.now > self.bus.started_at + self.bus.drop_until - JOIN_CLOSES_BEFORE_DROP_ENDS {
            return Err(IN_PROGRESS.into());
        }
        if self.players.len() >= MAX_WEB_PLAYERS {
            return Err("the match is full".into());
        }
        let id = self.next_id;
        self.next_id += 1;
        let spawn = array(self.bus.at(self.now));
        let name: String = name.chars().filter(|c| !c.is_control()).take(24).collect();
        let name = if name.trim().is_empty() { format!("Player {id}") } else { name };
        let player = WebPlayer {
            name,
            pos: spawn,
            yaw: self.bus.yaw,
            health: MAX_HEALTH,
            shield: 0.0,
            alive: true,
            inventory: Inventory::default(),
            kills: 0,
            admin,
            cheats: CheatsView::default(),
            pose: 0,
            last_move: self.now,
            hurt: 0.0,
        };
        self.players.insert(id, player);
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
        let p = self.players.get_mut(&id).ok_or("not in the match")?;
        if !p.alive {
            return Ok(());
        }
        let ticks = ((now - p.last_move) / (TICK_MS as f32 / 1000.0)).clamp(1.0, 10.0);
        let step = distance(pos, p.pos);
        p.last_move = now;
        if step > MAX_STEP_PER_TICK * ticks {
            return Err("moved too far".into());
        }
        p.pos = pos;
        p.yaw = yaw;
        p.pose = pose.min(6);
        Ok(())
    }

    pub fn leave(&mut self, id: u32) {
        self.players.remove(&id);
    }

    fn players_left(&self) -> u32 {
        (self.bots.alive() + self.players.values().filter(|p| p.alive).count()) as u32
    }

    fn landed(&self, feet: [f32; 3]) -> bool {
        self.ground.ground_z(feet[0], feet[1]).map(|g| feet[2] - g < LANDED_ABOVE_GROUND).unwrap_or(false)
    }

    fn as_bot_players(&self) -> Vec<Player> {
        self.players
            .iter()
            .map(|(&id, p)| {
                let feet = p.feet();
                Player { id, pos: tuple(feet), alive: p.alive, targetable: p.alive && !p.cheats.god && self.landed(feet) }
            })
            .collect()
    }

    fn eliminate_player(&mut self, id: u32, by: Option<u32>, cause: Cause) {
        let Some(p) = self.players.get_mut(&id).filter(|p| p.alive) else { return };
        p.alive = false;
        p.health = 0.0;
        p.shield = 0.0;
        let drop = p.inventory.slot().copied().map(|s| (s, p.feet()));
        self.log.push(ServerMessage::Eliminated { victim: id, by, cause });
        if let Some((slot, at)) = drop {
            self.place_pickup(slot.kind, slot.loaded, at);
        }
        if let Some(killer) = by.and_then(|k| self.players.get_mut(&k)) {
            killer.kills += 1;
        }
    }

    pub fn tick(&mut self, now: f32) {
        let dt = (now - self.now).clamp(0.0, 1.0);
        self.now = now;
        self.tick += 1;
        if self.ended.is_some() {
            return;
        }
        for p in self.players.values_mut() {
            p.inventory.tick(dt);
        }
        let formed = now >= self.storm.start_at;
        let state = self.storm.at(now);
        let zone = formed.then_some(state.zone);
        let players = self.as_bot_players();
        let mut events = self.bots.tick(now, dt, &self.bus, self.ground.as_ref(), &players, zone);
        if let Some(z) = zone {
            events.extend(self.bots.storm_damage(z, state.damage, dt));
            self.storm_hurts_players(z, state.damage, dt);
        }
        for e in events {
            match e {
                Event::ShotPlayer { bot, player, damage } if damage > 0.0 => {
                    let dead = self.players.get_mut(&player).map(|p| p.hurt_by(damage)).unwrap_or(false);
                    if dead {
                        self.eliminate_player(player, Some(bot), Cause::Bot);
                    }
                }
                Event::Eliminated { victim, by } => {
                    let (by, cause) = match by {
                        Killer::Bot(k) => (Some(k), Cause::Bot),
                        Killer::Player(p) => (Some(p), Cause::Player),
                        Killer::Storm => (None, Cause::Storm),
                    };
                    self.log.push(ServerMessage::Eliminated { victim, by, cause });
                }
                _ => {}
            }
        }
        self.check_end(now);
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
        let alive_players: Vec<u32> = self.players.iter().filter(|(_, p)| p.alive).map(|(&id, _)| id).collect();
        let alive_bots: Vec<u32> = self.bots.bots.iter().filter(|b| b.alive()).map(|b| b.id).collect();
        let winner = match (alive_players.len() + alive_bots.len(), alive_players.first(), alive_bots.first()) {
            (0, _, _) => Some(None),
            (1, Some(&p), _) => Some(Some(p)),
            (1, None, Some(&b)) => Some(Some(b)),
            _ if alive_players.is_empty() && self.players.values().all(|p| !p.alive) && !self.players.is_empty() => Some(alive_bots.first().copied()),
            _ => None,
        };
        if let Some(w) = winner {
            self.ended = Some(w);
            self.ended_at = Some(now);
            self.log.push(ServerMessage::End { winner: w });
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
            return Err("the shot does not start at you".into());
        }
        p.inventory.select((slot as usize).min(SLOTS));
        let stats = p.inventory.try_fire().ok_or("not ready")?;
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
        for (&other, q) in self.players.iter().filter(|(o, q)| **o != id && q.alive) {
            consider(other, false, q.feet());
        }
        let Some((target, is_bot, t)) = best else { return Ok(None) };
        let point = along(origin, dir, t);
        let range = distance(eye, point);
        if range > stats.range || !self.ground.line_of_sight(tuple(origin), tuple(point)) {
            return Ok(None);
        }
        let damage = stats.damage_at(range);
        let eliminated = if is_bot {
            let weapon_drop = self.bots.get(target).map(|b| b.pos);
            let gone = self.bots.damage(target, damage, Killer::Player(id)).is_some();
            if gone {
                self.log.push(ServerMessage::Eliminated { victim: target, by: Some(id), cause: Cause::Player });
                if let Some(p) = self.players.get_mut(&id) {
                    p.kills += 1;
                }
                if let Some(at) = weapon_drop {
                    let gun = WeaponKind::GUNS[self.rng.below(WeaponKind::GUNS.len())];
                    self.place_pickup(gun, gun.stats().magazine, array(at));
                }
            }
            gone
        } else {
            let god = self.players.get(&target).map(|q| q.cheats.god).unwrap_or(true);
            if god {
                return Ok(Some(Hit { target, damage: 0.0, eliminated: false }));
            }
            let dead = self.players.get_mut(&target).map(|q| q.hurt_by(damage)).unwrap_or(false);
            if dead {
                self.eliminate_player(target, Some(id), Cause::Player);
            }
            dead
        };
        self.check_end(self.now);
        Ok(Some(Hit { target, damage, eliminated }))
    }

    pub fn reload(&mut self, id: u32, slot: u32) {
        if let Some(p) = self.players.get_mut(&id).filter(|p| p.alive) {
            p.inventory.select((slot as usize).min(SLOTS));
            p.inventory.reload();
        }
    }

    fn place_pickup(&mut self, kind: WeaponKind, count: u32, at: [f32; 3]) {
        let item = Item { id: self.next_item, kind: ItemKind::Pickup, pos: [at[0], at[1], at[2] + ITEM_LIFT], asset: kind.stats().asset.to_string(), count, opened: false };
        self.next_item += 1;
        self.items.push(item.clone());
        self.log.push(ServerMessage::ItemsChanged { items: vec![item] });
    }

    fn give_weapon(&mut self, id: u32, kind: WeaponKind, packs: u32) -> String {
        let stats = kind.stats();
        let Some(p) = self.players.get_mut(&id) else { return String::new() };
        let dropped = p.inventory.add_weapon(kind);
        if let Some(ammo) = stats.ammo {
            p.inventory.add_ammo(ammo, stats.ammo_pack() * packs);
        }
        let at = p.feet();
        if let Some(old) = dropped {
            self.place_pickup(old.kind, old.loaded, [at[0] + 60.0, at[1], at[2]]);
        }
        stats.name.to_string()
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
        let mut got = Vec::new();
        match it.kind {
            ItemKind::Chest => {
                self.items[k].opened = true;
                let gun = WeaponKind::GUNS[self.rng.below(WeaponKind::GUNS.len())];
                got.push(self.give_weapon(id, gun, 2));
                if self.rng.unit() < 0.5 {
                    if let Some(p) = self.players.get_mut(&id) {
                        p.shield = (p.shield + 50.0).min(MAX_SHIELD);
                    }
                    got.push("Shield +50".into());
                }
            }
            ItemKind::AmmoBox => {
                self.items[k].opened = true;
                for _ in 0..2 {
                    let ammo = Ammo::ALL[self.rng.below(Ammo::ALL.len())];
                    let n = if ammo == Ammo::Shells { 8 } else { 30 };
                    if let Some(p) = self.players.get_mut(&id) {
                        p.inventory.add_ammo(ammo, n);
                    }
                    got.push(format!("{} +{n}", ammo.name()));
                }
            }
            ItemKind::Pickup => {
                self.items.remove(k);
                if let Some(kind) = WeaponKind::from_asset(&it.asset) {
                    got.push(self.give_weapon(id, kind, 0));
                    if let (Some(ammo), Some(p)) = (kind.stats().ammo, self.players.get_mut(&id)) {
                        p.inventory.add_ammo(ammo, it.count);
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
        let mut gift = None;
        let said = match verb {
            "give" => {
                let kind = match arg {
                    "rifle" => WeaponKind::AssaultRifle,
                    "shotgun" => WeaponKind::Shotgun,
                    "pistol" => WeaponKind::Pistol,
                    other => return Err(format!("no weapon called {other:?}")),
                };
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
                        format!("Fly {}", on(p.cheats.fly))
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
                    "heal" => {
                        p.health = MAX_HEALTH;
                        p.shield = MAX_SHIELD;
                        "Full health and shield".to_string()
                    }
                    "tp" => {
                        let to = moved.ok_or("tp needs x,y")?;
                        p.pos = to;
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
        Ok((said, moved))
    }

    pub fn snapshot(&self) -> ServerMessage {
        let mut actors: Vec<Actor> = self
            .bots
            .bots
            .iter()
            .map(|b| Actor {
                id: b.id,
                kind: ActorKind::Bot,
                name: b.name.clone(),
                pos: [b.pos.0, b.pos.1, b.pos.2 + PAWN_HALF_HEIGHT],
                yaw: b.yaw,
                health: b.health,
                shield: b.shield,
                alive: b.alive(),
                pose: bot_pose(b),
            })
            .collect();
        let mut ids: Vec<&u32> = self.players.keys().collect();
        ids.sort();
        for id in ids {
            let p = &self.players[id];
            actors.push(Actor { id: *id, kind: ActorKind::Player, name: p.name.clone(), pos: p.pos, yaw: p.yaw, health: p.health, shield: p.shield, alive: p.alive, pose: p.pose });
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

    pub fn all_items(&self) -> ServerMessage {
        ServerMessage::Items { items: self.items.clone() }
    }

    pub fn events_since(&self, from: usize) -> (Vec<ServerMessage>, usize) {
        (self.log.get(from..).map(|e| e.to_vec()).unwrap_or_default(), self.log.len())
    }
}

/// A bot's animation, as the browser names them: 0 idle, 1 jog, 2 skydive, 3 glide.
fn bot_pose(b: &bots::Bot) -> u8 {
    match b.state {
        State::Skydiving => 2,
        State::Gliding => 3,
        State::OnBus | State::Dead => 0,
        _ if (b.vel.0 * b.vel.0 + b.vel.1 * b.vel.1).sqrt() > 60.0 => 1,
        _ => 0,
    }
}

/// The chests and ammo boxes, where the map puts them: an always-loaded actor at its world place, and a building
/// level's actor at each place that level is used (`instances`); a building's own `location` is level-local.
fn map_items() -> Vec<Item> {
    let mut out = Vec::new();
    for (kind, item) in [("chest", ItemKind::Chest), ("ammobox", ItemKind::AmmoBox)] {
        for a in crate::gameserver::map_actors(kind) {
            let places: Vec<bots::Vec3> = match (a.world_at, a.instances.is_empty()) {
                (Some(at), _) => vec![at],
                (None, false) => a.instances.clone(),
                (None, true) if a.always_loaded => a.location.into_iter().collect(),
                (None, true) => Vec::new(),
            };
            for at in places {
                out.push(Item { id: out.len() as u32 + 1, kind: item, pos: [at.0, at.1, at.2], asset: a.class.clone(), count: 1, opened: false });
            }
        }
    }
    out
}

type Shared = std::sync::Arc<std::sync::Mutex<Option<SharedMatch>>>;

fn seconds_since(start: std::time::Instant) -> f32 {
    start.elapsed().as_secs_f32()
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
                loop {
                    every.tick().await;
                    let now = seconds_since(started);
                    let mut guard = ticker.lock().unwrap_or_else(|p| p.into_inner());
                    if guard.as_ref().map(|m| m.stale(now)).unwrap_or(false) {
                        *guard = None;
                    }
                    if let Some(m) = guard.as_mut() {
                        m.tick(now);
                    }
                }
            });
            let app = axum::Router::new().route(
                "/",
                axum::routing::get(move |ws: axum::extract::ws::WebSocketUpgrade| {
                    let shared = shared.clone();
                    async move { ws.max_frame_size(MAX_FRAME).max_message_size(MAX_FRAME).on_upgrade(move |socket| session(socket, shared, started)) }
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

fn with_match<T>(shared: &Shared, f: impl FnOnce(&mut SharedMatch) -> T) -> Option<T> {
    shared.lock().unwrap_or_else(|p| p.into_inner()).as_mut().map(f)
}

struct Joined {
    id: u32,
    welcome: ServerMessage,
    items: ServerMessage,
    inventory: InventoryView,
}

fn join_shared(shared: &Shared, display: &str, admin: bool, now: f32) -> Result<Joined, String> {
    let mut guard = shared.lock().unwrap_or_else(|p| p.into_inner());
    if guard.is_none() {
        let seed = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_nanos() as u64).unwrap_or(1);
        let mut m = SharedMatch::for_island(seed, now).map_err(|e| format!("no match: {e}"))?;
        m.tick(now);
        *guard = Some(m);
    }
    let m = guard.as_mut().ok_or("no match")?;
    let (id, spawn) = m.join(display, admin)?;
    let welcome = ServerMessage::Welcome { protocol: PROTOCOL, you: id, match_id: m.id.clone(), tick_ms: TICK_MS, spawn, time: m.now as f64, bus: Some(m.bus_view()), admin };
    let inventory = inventory_view(&m.players[&id].inventory);
    Ok(Joined { id, welcome, items: m.all_items(), inventory })
}

fn frame_shared(shared: &Shared, seen: usize, me: u32) -> Option<(ServerMessage, Vec<ServerMessage>, usize, Option<InventoryView>)> {
    let guard = shared.lock().unwrap_or_else(|p| p.into_inner());
    let m = guard.as_ref()?;
    let (events, next) = m.events_since(seen.min(m.log.len()));
    let inventory = m.players.get(&me).map(|p| inventory_view(&p.inventory));
    Some((m.snapshot(), events, next, inventory))
}

/// The account behind a match token, and whether it may use the admin panel. A missing signing key refuses everyone
/// (it is never made here: a new one would sign nobody's portal token).
fn verify_token(token: &str) -> Result<(String, bool), String> {
    if std::env::var("RETRORA_GS_WEB_NOAUTH").as_deref() == Ok("1") {
        return Ok((String::new(), std::env::var("RETRORA_GS_WEB_NOAUTH_ADMIN").as_deref() == Ok("1")));
    }
    let key = crate::data_dir().join("signing.key");
    if !key.is_file() {
        return Err("the match server has no signing key".into());
    }
    let keys = crate::auth::Keys::load(&key)?;
    let db = crate::open_db()?;
    let account = keys.verify(&db, token)?;
    let admin = account.is_admin || crate::db::is_owner(&account.username);
    Ok((account.username, admin))
}

async fn session(mut socket: axum::extract::ws::WebSocket, shared: Shared, started: std::time::Instant) {
    play(&mut socket, shared, started).await;
    let _ = socket.send(axum::extract::ws::Message::Close(None)).await;
}

async fn play(socket: &mut axum::extract::ws::WebSocket, shared: Shared, started: std::time::Instant) {
    use axum::extract::ws::Message;
    let send = |m: &ServerMessage| Message::Text(encode(m).into());
    let first = tokio::time::timeout(std::time::Duration::from_secs(10), socket.recv()).await;
    let Ok(Some(Ok(Message::Text(text)))) = first else { return };
    let (token, name) = match decode_client(&text) {
        Ok(ClientMessage::Join { protocol, token, name, .. }) if protocol == PROTOCOL => (token, name),
        Ok(ClientMessage::Join { .. }) => {
            let _ = socket.send(send(&ServerMessage::Error { reason: format!("protocol {PROTOCOL} only: reload the page") })).await;
            return;
        }
        _ => {
            let _ = socket.send(send(&ServerMessage::Error { reason: "join first".into() })).await;
            return;
        }
    };
    let (account, admin) = match tokio::task::spawn_blocking(move || verify_token(&token)).await {
        Ok(Ok(a)) => a,
        _ => {
            let _ = socket.send(send(&ServerMessage::Error { reason: "sign in again".into() })).await;
            return;
        }
    };
    let display = if account.is_empty() { name } else { account };
    let joined = match join_shared(&shared, &display, admin, seconds_since(started)) {
        Ok(j) => j,
        Err(reason) => {
            let _ = socket.send(send(&ServerMessage::Error { reason })).await;
            return;
        }
    };
    let me = joined.id;
    println!("[web] {display} joined the browser match as {me}{}", if admin { " (admin)" } else { "" });
    let mut sent_inventory = joined.inventory.clone();
    let opening = [joined.welcome, joined.items, ServerMessage::Inventory { inventory: joined.inventory, got: Vec::new() }];
    for m in &opening {
        if socket.send(send(m)).await.is_err() {
            with_match(&shared, |m| m.leave(me));
            return;
        }
    }
    let mut every = tokio::time::interval(std::time::Duration::from_millis(TICK_MS as u64));
    let mut window = std::time::Instant::now();
    let mut frames = 0u32;
    let mut seen = frame_shared(&shared, usize::MAX, me).map(|f| f.2).unwrap_or(0);
    'session: loop {
        let mut replies: Vec<ServerMessage> = Vec::new();
        tokio::select! {
            _ = every.tick() => {
                let Some((state, events, next, inventory)) = frame_shared(&shared, seen, me) else { break };
                seen = next;
                replies.push(state);
                replies.extend(events);
                if let Some(inv) = inventory.filter(|i| *i != sent_inventory) {
                    sent_inventory = inv.clone();
                    replies.push(ServerMessage::Inventory { inventory: inv, got: Vec::new() });
                }
            }
            msg = socket.recv() => {
                let Some(Ok(msg)) = msg else { break };
                frames += 1;
                if window.elapsed() >= std::time::Duration::from_secs(1) {
                    window = std::time::Instant::now();
                    frames = 0;
                }
                if frames > FRAMES_PER_SECOND {
                    let _ = socket.send(send(&ServerMessage::Error { reason: "too many messages".into() })).await;
                    break;
                }
                let text = match msg {
                    Message::Text(text) => text,
                    Message::Close(_) => break,
                    _ => continue,
                };
                match decode_client(&text) {
                    Ok(ClientMessage::Move { pos, yaw, pose, .. }) => match with_match(&shared, |m| m.moved(me, pos, yaw, pose).map_err(|e| (e, m.player(me).map(|p| p.pos)))) {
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
                    Ok(ClientMessage::Fire { slot, origin, dir, .. }) => {
                        if let Some(Ok(Some(hit))) = with_match(&shared, |m| m.fire(me, slot, origin, dir)) {
                            replies.push(ServerMessage::Hit { target: hit.target, damage: hit.damage, eliminated: hit.eliminated });
                        }
                    }
                    Ok(ClientMessage::Interact { item }) => {
                        if let Some(Ok((got, inv))) = with_match(&shared, |m| m.interact(me, item).map(|got| (got, inventory_view(&m.players[&me].inventory)))) {
                            sent_inventory = inv.clone();
                            replies.push(ServerMessage::Inventory { inventory: inv, got });
                        }
                    }
                    Ok(ClientMessage::Reload { slot }) => {
                        with_match(&shared, |m| m.reload(me, slot));
                    }
                    Ok(ClientMessage::Admin { command }) => {
                        let done = with_match(&shared, |m| {
                            let result = m.admin(me, &command);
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
    with_match(&shared, |m| m.leave(me));
    println!("[web] {display} left the browser match");
}

#[cfg(test)]
mod tests {
    use super::*;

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

    fn chest(id: u32, at: [f32; 3]) -> Item {
        Item { id, kind: ItemKind::Chest, pos: at, asset: "Tiered_Chest_6_Parent_C".into(), count: 1, opened: false }
    }

    fn game(bots: u32) -> SharedMatch {
        SharedMatch::new("test".into(), bots, crate::gameplay::Difficulty::Normal, 5, Box::new(Flat), bus(), vec![chest(1, [0.0, 0.0, 0.0])], 0.0)
    }

    #[test]
    fn a_match_made_late_in_the_server_s_life_still_has_its_warmup() {
        let mut m = SharedMatch::new("late".into(), 0, crate::gameplay::Difficulty::Normal, 5, Box::new(Flat), bus(), Vec::new(), 600.0);
        m.tick(600.1);
        let (_, spawn) = m.join("alice", false).unwrap();
        assert_eq!(spawn, [-50_000.0, 0.0, 20_000.0], "waiting at the start of the route");
        assert_eq!(m.bus_view().depart_at, (600.0 + WARMUP) as f64);
        assert!(!m.stale(600.5));
    }

    /// Player `id` standing at `x, y` on the flat ground, with a rifle.
    fn stand(m: &mut SharedMatch, id: u32, x: f32, y: f32) {
        let p = m.players.get_mut(&id).unwrap();
        p.pos = [x, y, PAWN_HALF_HEIGHT];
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
        assert!(spawn[2] > 10_000.0);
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
    fn a_chest_opens_once_for_someone_standing_by_it() {
        let mut m = game(0);
        let (a, _) = m.join("alice", false).unwrap();
        m.tick(WARMUP + 60.0);
        m.players.get_mut(&a).unwrap().pos = [3_000.0, 0.0, PAWN_HALF_HEIGHT];
        assert_eq!(m.interact(a, 1), Err("too far away".into()));
        m.players.get_mut(&a).unwrap().pos = [100.0, 0.0, PAWN_HALF_HEIGHT];
        let got = m.interact(a, 1).unwrap();
        assert!(!got.is_empty());
        assert!(m.player(a).unwrap().inventory.slots[0].is_some());
        assert_eq!(m.interact(a, 1), Err("nothing there".into()));
        let (events, _) = m.events_since(0);
        assert!(events.contains(&ServerMessage::ItemsChanged { items: vec![Item { opened: true, ..chest(1, [0.0, 0.0, 0.0]) }] }));
    }

    #[test]
    fn only_an_admin_account_can_use_the_panel() {
        let mut m = game(4);
        let (a, _) = m.join("admin", true).unwrap();
        let (b, _) = m.join("player", false).unwrap();
        m.tick(WARMUP + 60.0);
        assert_eq!(m.admin(b, "god"), Err("not an admin account".into()));
        assert!(!m.player(b).unwrap().cheats.god);
        let (said, moved) = m.admin(a, "tp:1000,2000").unwrap();
        assert!(said.starts_with("Teleported"));
        assert_eq!(moved, Some([1_000.0, 2_000.0, PAWN_HALF_HEIGHT]));
        assert_eq!(m.player(a).unwrap().pos, [1_000.0, 2_000.0, PAWN_HALF_HEIGHT]);
        m.admin(a, "god").unwrap();
        assert!(!m.players.get_mut(&a).unwrap().hurt_by(500.0));
        m.admin(a, "give:shotgun").unwrap();
        assert!(m.player(a).unwrap().inventory.slots.iter().flatten().any(|s| s.kind == WeaponKind::Shotgun));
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
        m.players.get_mut(&a).unwrap().pos = outside;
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
        assert!(events.contains(&ServerMessage::End { winner: Some(a) }));
        assert_eq!(m.join("late", false), Err(IN_PROGRESS.into()));
    }

    #[test]
    fn the_island_lists_chests_and_ammo_boxes_on_the_land() {
        let items = map_items();
        assert!(items.iter().filter(|i| i.kind == ItemKind::Chest).count() > 199, "building chests appear at every place the building is used");
        assert!(items.iter().any(|i| i.kind == ItemKind::AmmoBox));
        let mut ids: Vec<u32> = items.iter().map(|i| i.id).collect();
        ids.sort();
        ids.dedup();
        assert_eq!(ids.len(), items.len());
        let Some(map) = crate::gameserver::island_map() else { return };
        let on_land = items.iter().filter(|i| map.ground_z(i.pos[0], i.pos[1]).is_some_and(|g| (i.pos[2] - g).abs() < 3_000.0)).count();
        assert!(on_land * 10 >= items.len() * 9, "{on_land} of {} items lie on the island", items.len());
    }
}
