//! Public 28.01 online bots, simulated on the VPS for the Helios overlay room.
//!
//! The VPS owns the Mixed roster, the bus, drops, movement, fights, health, shields, the storm and every
//! elimination. The original 28.01 client has no bot replication, so each Windows helper still spawns a
//! local pawn for the bots near its player and mirrors this state onto it. Local and private hosts never
//! build this: their bots stay in the helper.

use std::collections::HashMap;
use std::sync::OnceLock;

use crate::bot_brain::{planner::{Actor, Planner}, routes::{RouteGrid, Routes}, Brain, Fighter, World, BOSS_PROFILES};
use crate::bots::{self, BusPath, Bots, Event, Ground, Killer, Player, Rng, State, Storm, StormState, Zone, SOCIETY_BOSSES_2801};
use crate::gameplay::{BossDifficulty, Difficulty};

pub const FIELD_BOTS: u32 = 99;
pub const BOSS_ID_BASE: u32 = 1_000;
pub const GUARD_ID_BASE: u32 = 1_100;
pub const GUARDS_PER_BOSS: usize = 2;
/// The helper's default Starter Island warmup (`RETRORA_2801_WARMUP_SECS`), so the bus leaves about when the players' does.
pub const WARMUP_SECONDS: f32 = 60.0;
pub const NEAR_RADIUS: f32 = 15_000.0;
pub const NEAR_LIMIT: usize = 16;
pub const MAX_HIT: f32 = 300.0;
pub const HIT_REACH: f32 = 20_000.0;
pub const LANDED_ABOVE_GROUND: f32 = 600.0;
pub const DRAWN_PER_LANDING: usize = 12;
const STEP: f32 = 0.1;
const MAX_CATCH_UP: f32 = 2.0;
const HUMAN_RECOVERY: f32 = 10.0;
const PLANNED_FIELD_RANGE: f32 = 8_000.0;
const PLANNED_BOSS_RANGE: f32 = 12_000.0;
const PLANNED_BOSSES: usize = 2;
const PLANNED_FIELD_BOTS: usize = 4;
const LANDING_STORM_PHASE: f32 = 120.0;
const LANDING_STORM_PULL: f32 = 0.4;
const LANDING_STORM_PHASES: [(f32, f32, f32); 6] = [
    (110_000.0, 110_000.0, 0.0),
    (110_000.0, 65_000.0, 1.0),
    (65_000.0, 35_000.0, 2.0),
    (35_000.0, 15_000.0, 5.0),
    (15_000.0, 5_000.0, 8.0),
    (5_000.0, 0.0, 10.0),
];

#[derive(Clone, Debug, PartialEq)]
pub struct BotView {
    pub id: u32,
    pub name: String,
    pub tier: Difficulty,
    pub boss_poi: Option<&'static str>,
    pub pos: [f32; 3],
    pub yaw: f32,
    pub health: f32,
    pub shield: f32,
    pub airborne: bool,
    pub firing: bool,
    pub emote: Option<&'static str>,
    pub weapon: &'static str,
    pub personality: &'static str,
    pub team: Option<u32>,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Outcome {
    Shot { player: u32, damage: f32 },
    Eliminated { bot: u32, by_player: Option<u32>, boss: bool },
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct StormView {
    pub center: [f32; 2],
    pub radius: f32,
    pub next_center: [f32; 2],
    pub next_radius: f32,
    pub phase: usize,
    pub shrinking: bool,
    pub seconds_left: f32,
    pub damage: f32,
}

#[derive(Clone, Copy, Debug)]
struct LandingStorm {
    center: (f32, f32),
    started_at: f32,
}

impl LandingStorm {
    fn at(&self, now: f32) -> StormState {
        let elapsed = (now - self.started_at).max(0.0);
        let last = LANDING_STORM_PHASES.len() - 1;
        let phase = ((elapsed / LANDING_STORM_PHASE) as usize).min(last);
        let progress = (elapsed / LANDING_STORM_PHASE - phase as f32).clamp(0.0, 1.0);
        let (from, to, damage) = LANDING_STORM_PHASES[phase];
        let next = if phase == 0 { LANDING_STORM_PHASES[1].1 } else { to };
        StormState {
            zone: Zone { center: self.center, radius: from + (to - from) * progress },
            next: Zone { center: self.center, radius: next },
            phase,
            shrinking: phase > 0 && progress < 1.0,
            ends_at: self.started_at + (phase + 1) as f32 * LANDING_STORM_PHASE,
            damage,
        }
    }
}

pub struct HeliosBots {
    pub match_id: String,
    pub seed: u64,
    field: Bots,
    bosses: Bots,
    guards: Bots,
    bus: BusPath,
    storm: Storm,
    landing_storm: Option<LandingStorm>,
    field_brains: Vec<Brain>,
    boss_brains: Vec<Brain>,
    guard_brains: Vec<Brain>,
    human_hurt: HashMap<u32, (f32, f32)>,
    fired_at: HashMap<u32, f32>,
    planner: Option<Planner>,
    grid: Option<&'static RouteGrid>,
    routes: Option<Routes>,
    ground: Box<dyn Ground + Send>,
    now: f32,
    retired: u32,
}

impl HeliosBots {
    pub fn for_helios(seed: u64) -> Result<Self, String> {
        let mut hosted = Self::new(seed, crate::gameserver::bot_ground_for("28.01")?);
        hosted.planner = Planner::from_env();
        hosted.use_routes(helios_routes(hosted.ground.as_ref()));
        Ok(hosted)
    }

    pub fn new(seed: u64, ground: Box<dyn Ground + Send>) -> Self {
        let mut bus = BusPath::random(&mut Rng::new(seed), WARMUP_SECONDS, crate::gameserver::BUS_HEIGHT, crate::gameserver::BUS_SPEED);
        bus.fit_to_land(ground.as_ref());
        let mut field = Bots::new(FIELD_BOTS, Difficulty::Mixed, seed, &bus, 1, ground.as_ref());
        field.configure_rules(true, false);
        field.use_online_difficulty();
        let bosses = society_bosses(seed, &bus, ground.as_ref());
        let guards = society_guards(seed, &bus, ground.as_ref());
        let mut rng = Rng::new(seed ^ 0x5707);
        let island = crate::gameserver::island_zone(ground.as_ref(), &mut rng);
        let storm = Storm::new(bus.started_at + bus.duration, island, &mut rng, ground.as_ref());
        let field_brains = field.bots.iter().map(|bot| Brain::field(bot, field.difficulty_for(bot.id), seed ^ 0xB4A1)).collect();
        let boss_brains = bosses.bots.iter().zip(&BOSS_PROFILES).map(|(bot, profile)| Brain::boss(bot, bosses.difficulty_for(bot.id), seed ^ 0xB055_B4A1, profile)).collect();
        let guard_brains = guards.bots.iter().map(|bot| Brain::field(bot, guards.difficulty_for(bot.id), seed ^ 0x60A2_B4A1)).collect();
        HeliosBots {
            match_id: format!("helios-vps-{seed:016x}"),
            seed,
            field,
            bosses,
            guards,
            bus,
            storm,
            landing_storm: None,
            field_brains,
            boss_brains,
            guard_brains,
            human_hurt: HashMap::new(),
            fired_at: HashMap::new(),
            planner: None,
            grid: None,
            routes: None,
            ground,
            now: 0.0,
            retired: 0,
        }
    }

    pub fn set_zero_build(&mut self, enabled: bool) {
        self.field.configure_rules(true, enabled);
    }

    pub fn zero_build(&self) -> bool {
        self.field.zero_build
    }

    fn use_routes(&mut self, grid: Option<&'static RouteGrid>) {
        self.grid = grid;
        let Some(grid) = grid else { return };
        for bot in self.field.bots.iter_mut().filter(|bot| !grid.on_mainland(bot.dest)) {
            bot.dest = grid.mainland_spot(bot.dest).unwrap_or(bot.dest);
        }
    }

    fn refresh_routes(&mut self, storm: Option<StormState>) {
        let (Some(grid), Some(storm)) = (self.grid, storm) else { return };
        if self.routes.as_ref().is_none_or(|routes| routes.zone != storm.next) {
            self.routes = Some(grid.routes_to(storm.next));
        }
    }

    pub fn now(&self) -> f32 {
        self.now
    }

    pub fn bus_left(&self) -> bool {
        self.now >= self.bus.started_at + self.bus.drop_from
    }

    pub fn tier_of(&self, id: u32) -> Difficulty {
        self.field.difficulty_for(id)
    }

    /// Humans plus bots stay at 100: a player who joins before the bus leaves takes the seat of a bot still on it.
    pub fn retire_for_human(&mut self) -> bool {
        if self.bus_left() {
            return false;
        }
        let Some(bot) = self.field.bots.iter_mut().rev().find(|bot| bot.state == State::OnBus) else {
            return false;
        };
        bot.state = State::Dead;
        self.retired += 1;
        true
    }

    pub fn fielded(&self) -> u32 {
        FIELD_BOTS - self.retired
    }

    /// Field bots still alive; Society Bosses are NPCs and are not counted, as in the local match.
    pub fn alive(&self) -> usize {
        self.field.alive()
    }

    /// Easy, Normal, Normal Pro, Hard and FNC Pro, for the bots that were fielded.
    pub fn roster_counts(&self) -> [usize; 5] {
        let mut counts = [0usize; 5];
        for id in 1..=self.fielded() {
            let slot = match self.field.difficulty_for(id) {
                Difficulty::Easy => 0,
                Difficulty::Normal | Difficulty::Mixed | Difficulty::Phantom => 1,
                Difficulty::NormalPro => 2,
                Difficulty::Hard => 3,
                Difficulty::FncPro => 4,
            };
            counts[slot] += 1;
        }
        counts
    }

    pub fn height_above_ground(&self, at: [f32; 3]) -> Option<f32> {
        Some(at[2] - self.ground.ground_z(at[0], at[1])?)
    }

    /// Runs the match up to `now` (seconds since the room opened) in fixed steps, with the humans as targets.
    pub fn advance(&mut self, now: f32, humans: &[Player]) -> Vec<Outcome> {
        let mut outcomes = Vec::new();
        if !now.is_finite() {
            return outcomes;
        }
        if now - self.now > MAX_CATCH_UP {
            self.now = now - MAX_CATCH_UP;
        }
        while self.now + STEP <= now {
            self.now += STEP;
            let storm = self.storm_state();
            let zone = storm.map(|s| s.zone);
            self.think(humans, storm);
            let field_events = self.field.tick(self.now, STEP, &self.bus, self.ground.as_ref(), humans, zone);
            let boss_events = self.bosses.tick(self.now, STEP, &self.bus, self.ground.as_ref(), humans, zone);
            let guard_events = self.guards.tick(self.now, STEP, &self.bus, self.ground.as_ref(), humans, zone);
            let (field_storm, boss_storm, guard_storm) = match storm {
                Some(s) if s.damage > 0.0 => (
                    self.field.storm_damage(s.zone, s.damage, STEP),
                    self.bosses.storm_damage(s.zone, s.damage, STEP),
                    self.guards.storm_damage(s.zone, s.damage, STEP),
                ),
                _ => (Vec::new(), Vec::new(), Vec::new()),
            };
            self.rest_bosses();
            self.note_human_damage(field_events.iter().chain(&boss_events).chain(&guard_events));
            for (events, base) in [(&field_events, 0), (&boss_events, BOSS_ID_BASE), (&guard_events, GUARD_ID_BASE)] {
                for event in events {
                    match event {
                        Event::ShotPlayer { bot, .. } | Event::ShotBot { bot } => {
                            self.fired_at.insert(base + *bot, self.now);
                        }
                        _ => {}
                    }
                }
            }
            outcomes.extend(field_events.into_iter().chain(field_storm).filter_map(|event| outcome(event, 0)));
            outcomes.extend(boss_events.into_iter().chain(boss_storm).filter_map(|event| outcome(event, BOSS_ID_BASE)));
            outcomes.extend(guard_events.into_iter().chain(guard_storm).filter_map(|event| outcome(event, GUARD_ID_BASE)));
        }
        outcomes
    }

    fn storm_state(&self) -> Option<StormState> {
        match &self.landing_storm {
            Some(storm) => Some(storm.at(self.now)),
            None => (self.now >= self.storm.start_at).then(|| self.storm.at(self.now)),
        }
    }

    pub fn storm_view(&self) -> Option<StormView> {
        self.storm_state().map(|storm| StormView {
            center: storm.zone.center.into(),
            radius: storm.zone.radius,
            next_center: storm.next.center.into(),
            next_radius: storm.next.radius,
            phase: storm.phase,
            shrinking: storm.shrinking,
            seconds_left: if storm.ends_at.is_finite() { (storm.ends_at - self.now).max(0.0) } else { 0.0 },
            damage: storm.damage,
        })
    }

    pub fn follow_landing_storm(&mut self, landing: [f32; 3]) {
        let started_at = self.now;
        self.landing_storm.get_or_insert(LandingStorm {
            center: (landing[0] * LANDING_STORM_PULL, landing[1] * LANDING_STORM_PULL),
            started_at,
        });
    }

    fn think(&mut self, humans: &[Player], storm: Option<StormState>) {
        let now = self.now;
        self.refresh_routes(storm);
        let routes = self.grid.zip(self.routes.as_ref());
        let planned = self.planner.as_mut().map(|planner| planner.collect(now)).unwrap_or_default();
        for order in planned {
            let brains = if order.boss { &mut self.boss_brains } else { &mut self.field_brains };
            if let Some(brain) = brains.get_mut(order.bot as usize - 1) {
                brain.suggest(order.intent, now);
            }
        }
        for (set, brains, hunts) in [
            (&mut self.field, &mut self.field_brains, true),
            (&mut self.bosses, &mut self.boss_brains, false),
            (&mut self.guards, &mut self.guard_brains, false),
        ] {
            let fighters = fighters_of(set);
            let few_left = hunts && set.alive() <= bots::HUNT_WHEN_LEFT;
            let world = World { now, storm, ground: self.ground.as_ref(), humans, human_hurt: &self.human_hurt, fighters: &fighters, routes, few_left };
            for (bot, brain) in set.bots.iter_mut().zip(brains.iter_mut()) {
                brain.think(bot, &world);
            }
        }
        // Keep guards anchored inside the storm when the safe zone closes past their patrol POI.
        if let Some(storm) = storm {
            for guard in &mut self.guards.bots {
                if !matches!(guard.state, State::Roaming | State::Fighting { .. }) {
                    continue;
                }
                let dx = guard.pos.0 - storm.zone.center.0;
                let dy = guard.pos.1 - storm.zone.center.1;
                let dist = (dx * dx + dy * dy).sqrt();
                if dist > storm.zone.radius * 0.9 {
                    guard.orders = Some(crate::bots::Orders {
                        move_to: storm.zone.center,
                        stance: crate::bots::Stance::Evade,
                        sprint: true,
                        hold_fire: false,
                        forage: false,
                        climb: true,
                    });
                }
            }
        }
        if self.planner.as_ref().is_some_and(|planner| planner.due(now)) {
            let actors = self.planned_actors(humans, storm);
            if let Some(planner) = self.planner.as_mut() {
                planner.submit(now, actors);
            }
        }
    }

    fn planned_actors(&self, humans: &[Player], storm: Option<StormState>) -> Vec<Actor> {
        let world = World { now: self.now, storm, ground: self.ground.as_ref(), humans, human_hurt: &self.human_hurt, fighters: &[], routes: self.grid.zip(self.routes.as_ref()), few_left: false };
        let nearest = |set: &Bots, brains: &[Brain], range: f32, limit: usize| {
            let mut near: Vec<(f32, usize)> = set
                .bots
                .iter()
                .enumerate()
                .filter(|(_, bot)| matches!(bot.state, State::Roaming | State::Fighting { .. }))
                .filter_map(|(index, bot)| {
                    let closest = humans.iter().filter(|human| human.alive && human.targetable).map(|human| bots::distance(bot.pos, human.pos)).min_by(f32::total_cmp)?;
                    (closest <= range).then_some((closest, index))
                })
                .collect();
            near.sort_by(|a, b| a.0.total_cmp(&b.0));
            near.into_iter().take(limit).map(|(_, index)| brains[index].summary(&set.bots[index], &world)).collect::<Vec<_>>()
        };
        let mut actors = nearest(&self.bosses, &self.boss_brains, PLANNED_BOSS_RANGE, PLANNED_BOSSES);
        actors.extend(nearest(&self.field, &self.field_brains, PLANNED_FIELD_RANGE, PLANNED_FIELD_BOTS));
        actors
    }

    fn rest_bosses(&mut self) {
        for ((bot, brain), spec) in self.bosses.bots.iter_mut().zip(&self.boss_brains).zip(&SOCIETY_BOSSES_2801) {
            if bot.alive() && brain.rested(self.now) && bot.shield < spec.base_shield {
                bot.shield = (bot.shield + spec.shield_regen_per_sec * STEP).min(spec.base_shield);
            }
        }
    }

    fn note_human_damage<'a>(&mut self, events: impl Iterator<Item = &'a Event>) {
        for event in events {
            let Event::ShotPlayer { player, damage, .. } = event else { continue };
            if *damage <= 0.0 {
                continue;
            }
            let hurt = self.human_hurt.entry(*player).or_insert((0.0, self.now));
            if self.now - hurt.1 > HUMAN_RECOVERY {
                hurt.0 = 0.0;
            }
            *hurt = (hurt.0 + damage, self.now);
        }
    }

    /// A human's shot that hit bot `bot` (a boss is `BOSS_ID_BASE + n`), checked against where the shooter was.
    pub fn hit(&mut self, bot: u32, damage: f32, by: u32, from: [f32; 3]) -> Option<Outcome> {
        if !damage.is_finite() || damage <= 0.0 || !from.iter().all(|v| v.is_finite()) {
            return None;
        }
        if bot > BOSS_ID_BASE && bot <= GUARD_ID_BASE && self.boss_brains.get((bot - BOSS_ID_BASE - 1) as usize).is_some_and(|brain| brain.shield_phase_active(self.now)) {
            return None;
        }
        let (set, id, base) = if bot > GUARD_ID_BASE {
            (&mut self.guards, bot - GUARD_ID_BASE, GUARD_ID_BASE)
        } else if bot > BOSS_ID_BASE {
            (&mut self.bosses, bot - BOSS_ID_BASE, BOSS_ID_BASE)
        } else {
            (&mut self.field, bot, 0)
        };
        let target = set.get(id)?;
        if !target.alive() || target.state == State::OnBus || bots::distance(target.pos, (from[0], from[1], from[2])) > HIT_REACH {
            return None;
        }
        outcome(set.damage(id, damage.min(MAX_HIT), Killer::Player(by))?, base)
    }

    /// Sends up to `count` roaming bots towards a player who just landed, as bots head for a hot drop.
    pub fn draw_toward(&mut self, at: [f32; 3], count: usize) {
        let mut rng = Rng::new(self.seed ^ u64::from(self.now.to_bits()) ^ 0xD4A7);
        let mut roaming: Vec<(f32, usize)> = self
            .field
            .bots
            .iter()
            .enumerate()
            .filter(|(_, bot)| bot.state == State::Roaming)
            .map(|(index, bot)| ((bot.pos.0 - at[0]).hypot(bot.pos.1 - at[1]), index))
            .collect();
        roaming.sort_by(|a, b| a.0.total_cmp(&b.0));
        for &(_, index) in roaming.iter().take(count) {
            for _ in 0..8 {
                let angle = rng.range(0.0, std::f32::consts::TAU);
                let radius = rng.range(1_500.0, 3_500.0);
                let spot = (at[0] + angle.cos() * radius, at[1] + angle.sin() * radius);
                if self.ground.ground_z(spot.0, spot.1).is_some() {
                    self.field.bots[index].dest = spot;
                    self.field_brains[index].lure(spot, self.now);
                    break;
                }
            }
        }
    }

    /// The living bots within [`NEAR_RADIUS`] of `at` that have left the bus, nearest first.
    pub fn near(&self, at: [f32; 3], limit: usize) -> Vec<BotView> {
        let field = self.field.bots.iter().map(|bot| (bot, 0u32));
        let bosses = self.bosses.bots.iter().map(|bot| (bot, BOSS_ID_BASE));
        let guards = self.guards.bots.iter().map(|bot| (bot, GUARD_ID_BASE));
        let mut near: Vec<(f32, BotView)> = field
            .chain(bosses)
            .chain(guards)
            .filter(|(bot, _)| bot.alive() && bot.state != State::OnBus)
            .filter_map(|(bot, base)| {
                let distance = (bot.pos.0 - at[0]).hypot(bot.pos.1 - at[1]);
                (distance <= NEAR_RADIUS).then(|| {
                    let boss = base == BOSS_ID_BASE;
                    let is_guard = base == GUARD_ID_BASE;
                    let view = BotView {
                        id: base + bot.id,
                        name: bot.name.clone(),
                        tier: if boss {
                            self.bosses.difficulty_for(bot.id)
                        } else if is_guard {
                            self.guards.difficulty_for(bot.id)
                        } else {
                            self.field.difficulty_for(bot.id)
                        },
                        boss_poi: boss.then(|| SOCIETY_BOSSES_2801.get(bot.id as usize - 1).map(|spec| spec.poi)).flatten(),
                        pos: [bot.pos.0, bot.pos.1, bot.pos.2],
                        yaw: bot.yaw,
                        health: bot.health,
                        shield: bot.shield + bot.overshield,
                        airborne: bot.state.in_air(),
                        firing: self.fired_at.get(&(base + bot.id)).is_some_and(|at| self.now - at <= 0.3),
                        emote: bot.emote.filter(|_| bot.emoting(self.now)),
                        weapon: bot.weapon.name,
                        personality: bot.personality.word(),
                        team: bot.team,
                    };
                    (distance, view)
                })
            })
            .collect();
        near.sort_by(|a, b| a.0.total_cmp(&b.0));
        near.into_iter().take(limit).map(|(_, view)| view).collect()
    }
}

#[cfg(test)]
impl HeliosBots {
    /// Puts field bot `id` on the ground at `at`, alive and armed, with the other bots leaving each other alone.
    pub fn place_for_test(&mut self, id: u32, at: [f32; 3]) {
        self.field.peaceful = true;
        if let Some(bot) = self.field.bots.iter_mut().find(|bot| bot.id == id) {
            bot.state = State::Roaming;
            bot.pos = (at[0], at[1], at[2]);
            bot.dest = (at[0], at[1]);
            bot.health = 100.0;
            bot.armed_from = 0.0;
        }
        self.field.still = true;
    }
}

fn helios_routes(ground: &dyn Ground) -> Option<&'static RouteGrid> {
    static GRID: OnceLock<Option<RouteGrid>> = OnceLock::new();
    GRID.get_or_init(|| RouteGrid::build(ground)).as_ref()
}

fn fighters_of(set: &Bots) -> Vec<Fighter> {
    set.bots
        .iter()
        .filter(|bot| matches!(bot.state, State::Roaming | State::Fighting { .. }))
        .map(|bot| Fighter { id: bot.id, pos: bot.pos, vitals: bot.health + bot.shield + bot.overshield })
        .collect()
}

fn outcome(event: Event, base: u32) -> Option<Outcome> {
    match event {
        Event::ShotPlayer { player, damage, .. } => Some(Outcome::Shot { player, damage }),
        Event::Eliminated { victim, by } => Some(Outcome::Eliminated {
            bot: base + victim,
            by_player: match by {
                Killer::Player(player) => Some(player),
                _ => None,
            },
            boss: base == BOSS_ID_BASE,
        }),
        _ => None,
    }
}

/// The five Chapter 5 Season 1 Society Bosses at Insane (authentic) strength, each guarding its own spot on the island.
fn society_bosses(seed: u64, bus: &BusPath, ground: &dyn Ground) -> Bots {
    let mut bosses = Bots::new(SOCIETY_BOSSES_2801.len() as u32, Difficulty::Hard, seed ^ 0xB055, bus, 1, ground);
    bosses.configure_rules(true, false);
    bosses.boss_difficulty = BossDifficulty::Insane;
    bosses.peaceful = true;
    let mut rng = Rng::new(seed ^ 0xB055_0001);
    for ((bot, spec), profile) in bosses.bots.iter_mut().zip(SOCIETY_BOSSES_2801.iter()).zip(&BOSS_PROFILES) {
        let (x, y) = crate::bots::society_poi_xy(spec.poi)
            .filter(|(x, y)| ground.ground_z(*x, *y).is_some())
            .unwrap_or_else(|| ground.random_land(&mut rng));
        bot.name = spec.name.to_string();
        bot.boss = true;
        bot.team = Some(10 + idx_team(&SOCIETY_BOSSES_2801, spec.name));
        bot.poi_home = Some((x, y));
        bot.pos = (x, y, ground.ground_z(x, y).unwrap_or(0.0));
        bot.dest = (x, y);
        bot.state = State::Roaming;
        bot.health = spec.base_health;
        bot.shield = spec.base_shield;
        bot.loadout = profile.loadout;
        bot.weapon = profile.loadout[0];
    }
    bosses
}

fn idx_team(list: &[crate::bots::SocietyBossSpec], name: &str) -> u32 {
    list.iter().position(|s| s.name == name).unwrap_or(0) as u32
}

/// Spawns `GUARDS_PER_BOSS` Society Legionnaire bodyguards patrolling each boss POI on the same
/// team as their Society Boss so Vaults feel authentically guarded like pre-nerf Ch5S1.
fn society_guards(seed: u64, bus: &BusPath, ground: &dyn Ground) -> Bots {
    let total = (SOCIETY_BOSSES_2801.len() * GUARDS_PER_BOSS) as u32;
    let mut guards = Bots::new(total, Difficulty::Hard, seed ^ 0x60A2_D001, bus, 1, ground);
    guards.configure_rules(true, false);
    guards.peaceful = true;
    let mut rng = Rng::new(seed ^ 0x60A2_D002);
    let offsets: [(f32, f32); 2] = [(420.0, 0.0), (-420.0, 240.0)];
    for (idx, bot) in guards.bots.iter_mut().enumerate() {
        let boss_idx = idx / GUARDS_PER_BOSS;
        let slot = idx % GUARDS_PER_BOSS;
        let spec = &SOCIETY_BOSSES_2801[boss_idx];
        let (bx, by) = crate::bots::society_poi_xy(spec.poi)
            .filter(|(x, y)| ground.ground_z(*x, *y).is_some())
            .unwrap_or_else(|| ground.random_land(&mut rng));
        let (ox, oy) = offsets[slot];
        let gx = bx + ox;
        let gy = by + oy;
        bot.name = format!("Society Guard {}", idx + 1);
        bot.team = Some(10 + boss_idx as u32);
        bot.poi_home = Some((bx, by));
        bot.pos = (gx, gy, ground.ground_z(gx, gy).unwrap_or_else(|| ground.ground_z(bx, by).unwrap_or(0.0)));
        bot.dest = (gx, gy);
        bot.state = State::Roaming;
        bot.health = 100.0;
        bot.shield = 75.0;
        bot.loadout = if slot == 0 { [bots::SMG, bots::ASSAULT_RIFLE] } else { [bots::ASSAULT_RIFLE, bots::SMG] };
        bot.weapon = bot.loadout[0];
    }
    guards
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::heightmap::FlatGround;

    fn flat() -> Box<dyn Ground + Send> {
        Box::new(FlatGround::parse("0,17408,4600,60000").unwrap())
    }

    fn human(id: u32, pos: [f32; 3]) -> Player {
        Player { id, pos: (pos[0], pos[1], pos[2]), alive: true, targetable: true }
    }

    #[test]
    fn zero_build_rules_give_field_bots_overshield_without_changing_bosses() {
        let mut hosted = HeliosBots::new(9, flat());
        assert!(!hosted.field.zero_build);
        hosted.set_zero_build(true);
        assert!(hosted.field.zero_build);
        assert!(hosted.field.bots.iter().all(|bot| bot.overshield == 50.0));
        assert!(hosted.bosses.bots.iter().all(|bot| bot.overshield == 0.0));
        hosted.set_zero_build(false);
        assert!(hosted.field.bots.iter().all(|bot| bot.overshield == 0.0));
    }

    #[test]
    fn nearby_bot_view_reports_combat_and_identity_state() {
        let mut hosted = HeliosBots::new(9, flat());
        let at = [17_408.0, 4_600.0, 0.0];
        hosted.place_for_test(7, at);
        hosted.now = 10.0;
        let bot = hosted.field.bots.iter_mut().find(|bot| bot.id == 7).unwrap();
        bot.weapon = bots::SMG;
        bot.personality = bots::Personality::Goofy;
        bot.emote = Some("Orange Justice");
        bot.emote_until = 12.0;
        bot.team = Some(3);
        hosted.fired_at.insert(7, 9.8);
        let view = hosted.near(at, 1).pop().unwrap();
        assert!(view.firing);
        assert_eq!(view.emote, Some("Orange Justice"));
        assert_eq!(view.weapon, "SMG");
        assert_eq!(view.personality, "goofy");
        assert_eq!(view.team, Some(3));
    }

    #[test]
    fn society_bosses_guard_their_named_locations() {
        let wide = Box::new(FlatGround::parse("0").unwrap());
        let hosted = HeliosBots::new(9, wide);
        assert_eq!(hosted.bosses.bots[0].weapon.name, bots::MYTHIC_OSCAR_FRENZY.name);
        for spec in SOCIETY_BOSSES_2801 {
            let (x, y) = crate::bots::society_poi_xy(spec.poi).unwrap();
            let boss = hosted.bosses.bots.iter().find(|bot| bot.name == spec.name).unwrap();
            assert_eq!(boss.poi_home, Some((x, y)), "{}", spec.name);
            assert!((boss.pos.0 - x).abs() < 1.0 && (boss.pos.1 - y).abs() < 1.0, "{}", spec.name);
            let guards: Vec<_> = hosted.guards.bots.iter().filter(|g| g.team == boss.team).collect();
            assert_eq!(guards.len(), GUARDS_PER_BOSS, "{} should have {GUARDS_PER_BOSS} guards", spec.name);
            for guard in guards {
                assert_eq!(guard.poi_home, Some((x, y)), "guard home matches {}", spec.name);
                assert!(guard.health == 100.0 && guard.shield == 75.0);
                assert_eq!(hosted.guards.difficulty_for(guard.id), Difficulty::Hard);
                let view = hosted.near([guard.pos.0, guard.pos.1, guard.pos.2], 200).into_iter().find(|view| view.id == GUARD_ID_BASE + guard.id).unwrap();
                assert_eq!(view.tier, Difficulty::Hard);
            }
        }
        assert_eq!(hosted.guards.bots.len(), SOCIETY_BOSSES_2801.len() * GUARDS_PER_BOSS);
    }

    #[test]
    fn vps_field_uses_the_same_mixed_tiers_as_the_public_roster() {
        use crate::gameplay::{BotSettings, BossDifficulty};
        for seed in [3u64, 11, 42, 901] {
            let hosted = HeliosBots::new(seed, flat());
            let roster = crate::bots::build_bot_roster(1, true, BotSettings::default(), BossDifficulty::Easy, seed);
            let listed: Vec<String> = roster["bots"].as_array().unwrap().iter().map(|b| b["tier"].as_str().unwrap().to_string()).collect();
            let simulated: Vec<String> = (1..=FIELD_BOTS).map(|id| hosted.tier_of(id).word().to_string()).collect();
            assert_eq!(listed, simulated, "seed {seed}");
            let counts = hosted.roster_counts();
            assert_eq!(counts.iter().sum::<usize>(), FIELD_BOTS as usize);
            assert_eq!(counts[2] as u64, roster["counts"]["normal_pro"].as_u64().unwrap());
            assert_eq!(counts[4] as u64, roster["counts"]["fnc_pro"].as_u64().unwrap());
        }
    }

    #[test]
    fn vps_bots_ride_the_bus_land_and_move_on_the_server() {
        let mut hosted = HeliosBots::new(7, flat());
        assert!(hosted.near([17_408.0, 4_600.0, 0.0], 99).is_empty(), "everyone is on the bus during warmup");
        assert_eq!(hosted.alive(), FIELD_BOTS as usize);
        hosted.advance(WARMUP_SECONDS - 1.0, &[]);
        assert!(!hosted.bus_left());
        let mut t = WARMUP_SECONDS;
        while t < WARMUP_SECONDS + 150.0 {
            hosted.advance(t, &[]);
            t += 1.0;
        }
        assert!(hosted.bus_left());
        let grounded = hosted.field.bots.iter().filter(|b| matches!(b.state, State::Roaming | State::Fighting { .. })).count();
        assert!(grounded >= 35, "only {grounded} bots remained grounded on the server");
        let before: Vec<_> = hosted.field.bots.iter().map(|b| b.pos).collect();
        hosted.advance(t + 1.0, &[]);
        hosted.advance(t + 2.0, &[]);
        let moved = hosted.field.bots.iter().zip(&before).filter(|(b, p)| b.alive() && b.pos != **p).count();
        assert!(moved > 10, "only {moved} bots moved");
    }

    #[test]
    fn vps_bots_shoot_a_landed_human_and_a_human_can_eliminate_them() {
        let mut hosted = HeliosBots::new(5, flat());
        let mut t = WARMUP_SECONDS;
        while t < WARMUP_SECONDS + 120.0 {
            hosted.advance(t, &[]);
            t += 1.0;
        }
        let bot = hosted.field.bots.iter_mut().find(|b| b.alive() && b.state == State::Roaming).expect("a landed bot");
        let id = bot.id;
        bot.pos = (17_408.0, 4_600.0, 0.0);
        bot.armed_from = 0.0;
        let at = [18_408.0, 4_600.0, 0.0];
        let mut shots = 0;
        for _ in 0..200 {
            t += 0.1;
            shots += hosted.advance(t, &[human(1, at)]).iter().filter(|o| matches!(o, Outcome::Shot { player: 1, .. })).count();
        }
        assert!(shots > 0, "a bot beside the player never shot");
        assert!(hosted.field.policy_decisions > 0, "the compact Retrora policy did not guide VPS bot movement");
        assert!(hosted.near(at, NEAR_LIMIT).iter().any(|view| view.id == id));
        assert_eq!(hosted.hit(id, 50.0, 1, [90_000.0, 90_000.0, 0.0]), None, "a shot from too far away is refused");
        assert_eq!(hosted.hit(id, f32::NAN, 1, at), None);
        let mut eliminated = None;
        for _ in 0..10 {
            if let Some(outcome) = hosted.hit(id, 1_000.0, 1, at) {
                eliminated = Some(outcome);
                break;
            }
        }
        assert_eq!(eliminated, Some(Outcome::Eliminated { bot: id, by_player: Some(1), boss: false }));
        assert!(!hosted.near(at, NEAR_LIMIT).iter().any(|view| view.id == id));
    }

    #[test]
    fn humans_take_bus_seats_from_bots_and_society_bosses_stay_on_the_server() {
        let mut hosted = HeliosBots::new(9, flat());
        assert!(hosted.retire_for_human());
        assert_eq!(hosted.fielded(), FIELD_BOTS - 1);
        assert_eq!(hosted.alive(), FIELD_BOTS as usize - 1);
        assert_eq!(hosted.roster_counts().iter().sum::<usize>(), FIELD_BOTS as usize - 1);
        let boss = &hosted.bosses.bots[0];
        let home = boss.poi_home.unwrap();
        let near = hosted.near([home.0, home.1, 0.0], NEAR_LIMIT);
        let view = near.iter().find(|view| view.id == BOSS_ID_BASE + 1).expect("the first Society Boss is near its home");
        assert_eq!(view.boss_poi, Some(SOCIETY_BOSSES_2801[0].poi));
        assert_eq!(view.tier, Difficulty::Hard);
        assert!(view.health >= 400.0 && view.shield >= 400.0);
        let mut t = 0.0;
        while !hosted.bus_left() {
            t += 1.0;
            hosted.advance(t, &[]);
        }
        assert!(!hosted.retire_for_human(), "no seat is taken after the bus leaves");
    }

    #[test]
    fn a_landed_human_draws_roaming_bots_towards_them() {
        let mut hosted = HeliosBots::new(13, flat());
        let mut t = WARMUP_SECONDS;
        while t < WARMUP_SECONDS + 150.0 {
            hosted.advance(t, &[]);
            t += 1.0;
        }
        let at = [17_408.0, 4_600.0, 0.0];
        hosted.draw_toward(at, DRAWN_PER_LANDING);
        let drawn = hosted
            .field
            .bots
            .iter()
            .filter(|b| b.state == State::Roaming && (b.dest.0 - at[0]).hypot(b.dest.1 - at[1]) <= 3_600.0)
            .count();
        assert!(drawn >= DRAWN_PER_LANDING / 2, "only {drawn} bots head for the landed player");
    }

    fn storm_losses(hosted: &mut HeliosBots, until: f32) -> usize {
        let mut losses = 0;
        let mut t = hosted.now();
        while t < until {
            t += 1.0;
            losses += hosted.advance(t, &[]).iter().filter(|outcome| matches!(outcome, Outcome::Eliminated { .. })).count();
        }
        losses
    }

    fn landed(seed: u64) -> HeliosBots {
        let mut hosted = HeliosBots::new(seed, flat());
        hosted.field.peaceful = true;
        storm_losses(&mut hosted, WARMUP_SECONDS + 120.0);
        hosted
    }

    #[test]
    fn helios_bots_walk_out_of_the_storm_on_the_real_map() {
        for seed in [21u64, 7] {
            let Ok(mut hosted) = HeliosBots::for_helios(seed) else { return };
            hosted.field.peaceful = true;
            let last_circles = hosted.storm.phase_times(4).0;
            let losses = storm_losses(&mut hosted, last_circles);
            assert!(losses <= 2, "seed {seed}: the storm took {losses} bots that nobody was shooting at");
        }
    }

    #[test]
    fn helios_bots_and_bosses_survive_the_landing_storm() {
        let Ok(mut hosted) = HeliosBots::for_helios(33) else { return };
        hosted.field.peaceful = true;
        storm_losses(&mut hosted, WARMUP_SECONDS + 60.0);
        hosted.follow_landing_storm([-40_000.0, -60_000.0, 0.0]);
        let until = hosted.now() + 4.5 * LANDING_STORM_PHASE;
        let losses = storm_losses(&mut hosted, until);
        assert!(losses <= 8, "the storm took {losses} bots");
        assert_eq!(hosted.bosses.alive(), SOCIETY_BOSSES_2801.len());
        let zone = hosted.storm_state().unwrap().zone;
        assert!(hosted.bosses.bots.iter().all(|boss| zone.contains(boss.pos.0, boss.pos.1)), "bosses leave homes the storm has taken");
    }

    #[test]
    fn the_landing_storm_matches_the_circle_the_helper_draws() {
        let mut hosted = landed(4);
        hosted.follow_landing_storm([50_000.0, -20_000.0, 0.0]);
        let start = hosted.now();
        let view = hosted.storm_view().unwrap();
        assert_eq!((view.center, view.radius, view.next_radius, view.damage), ([20_000.0, -8_000.0], 110_000.0, 65_000.0, 0.0));
        let storm = hosted.landing_storm.unwrap();
        for (elapsed, phase, radius, damage) in [(119.0, 0, 110_000.0, 0.0), (180.0, 1, 87_500.0, 1.0), (240.0, 2, 65_000.0, 2.0), (420.0, 3, 25_000.0, 5.0), (900.0, 5, 0.0, 10.0)] {
            let state = storm.at(start + elapsed);
            assert_eq!((state.phase, state.damage), (phase, damage), "at {elapsed}");
            assert!((state.zone.radius - radius).abs() < 5.0, "at {elapsed}: {}", state.zone.radius);
        }
        hosted.follow_landing_storm([0.0, 0.0, 0.0]);
        assert_eq!(hosted.storm_view().unwrap().center, [20_000.0, -8_000.0], "the first landing keeps the storm");
    }

    #[test]
    fn a_bot_in_the_storm_leaves_even_with_a_player_beside_it() {
        let mut hosted = landed(6);
        hosted.follow_landing_storm([43_520.0, 11_500.0, 0.0]);
        hosted.landing_storm.as_mut().unwrap().started_at -= 3.0 * LANDING_STORM_PHASE;
        let zone = hosted.storm_state().unwrap().zone;
        let start = (zone.center.0 + zone.radius + 4_000.0, zone.center.1);
        let bot = hosted.field.bots.iter_mut().find(|bot| bot.alive() && bot.state == State::Roaming).unwrap();
        let id = bot.id;
        bot.pos = (start.0, start.1, 0.0);
        bot.shield = 100.0;
        let beside = human(1, [start.0 + 3_000.0, start.1, 0.0]);
        let begin = hosted.now();
        let mut arrived = false;
        for step in 1..=300 {
            hosted.advance(begin + step as f32 * 0.1, &[beside]);
            let bot = hosted.field.get(id).unwrap();
            assert!(bot.alive(), "it died on the way");
            arrived |= hosted.storm_state().unwrap().zone.contains(bot.pos.0, bot.pos.1);
        }
        assert!(arrived, "it stayed in the storm to fight");
    }

    #[test]
    fn a_boss_chases_within_its_leash_then_goes_home_with_its_shield() {
        let mut hosted = landed(12);
        for boss in &mut hosted.bosses.bots[1..] {
            boss.state = State::Dead;
        }
        let home = (17_408.0, 4_600.0);
        hosted.bosses.bots[0].poi_home = Some(home);
        hosted.bosses.bots[0].pos = (home.0, home.1, 0.0);
        hosted.bosses.bots[0].shield = 150.0;
        hosted.boss_brains[0] = Brain::boss(&hosted.bosses.bots[0], Difficulty::Hard, 1, &BOSS_PROFILES[0]);
        let leash = BOSS_PROFILES[0].leash;
        let begin = hosted.now();
        let mut farthest = 0.0f32;
        for step in 1..=900 {
            let bait = human(1, [home.0 + 1_500.0 + step as f32 * 40.0, home.1, 0.0]);
            hosted.advance(begin + step as f32 * 0.1, &[bait]);
            let boss = &hosted.bosses.bots[0];
            farthest = farthest.max((boss.pos.0 - home.0).hypot(boss.pos.1 - home.1));
        }
        assert!(farthest > 1_500.0, "it never gave chase: {farthest}");
        assert!(farthest < leash + 1_000.0, "it ran {farthest} from home");
        let boss = &hosted.bosses.bots[0];
        assert!((boss.pos.0 - home.0).hypot(boss.pos.1 - home.1) <= leash * 0.5);
        assert!(boss.shield >= 350.0, "its shield came back to {}", boss.shield);
    }

    #[test]
    fn the_same_seed_makes_the_same_decisions() {
        let play = || {
            let mut hosted = HeliosBots::new(77, flat());
            let player = human(1, [17_408.0, 4_600.0, 0.0]);
            for second in 1..=240 {
                hosted.advance(second as f32, &[player]);
            }
            let state: Vec<_> = hosted.field.bots.iter().chain(&hosted.bosses.bots).map(|bot| (bot.pos, bot.health, bot.state)).collect();
            let intents: Vec<_> = hosted.field_brains.iter().chain(&hosted.boss_brains).map(Brain::intent).collect();
            (state, intents)
        };
        assert_eq!(play(), play());
    }

    #[test]
    fn the_match_never_waits_for_the_planner_and_uses_its_answers() {
        use std::time::{Duration, Instant};
        let place = |hosted: &mut HeliosBots| {
            let bot = hosted.field.bots.iter_mut().find(|bot| bot.alive() && bot.state == State::Roaming).unwrap();
            bot.pos = (17_408.0, 4_600.0, 0.0);
            bot.id
        };
        let player = human(1, [19_408.0, 4_600.0, 0.0]);

        let mut hosted = landed(5);
        place(&mut hosted);
        let (_held, gate) = std::sync::mpsc::sync_channel::<()>(1);
        let (asked, requests) = std::sync::mpsc::channel();
        hosted.planner = Planner::spawn(3.0, Duration::from_secs(4), move |summary| {
            let _ = asked.send(summary.to_string());
            let _ = gate.recv();
            Err("released".into())
        });
        let begin = hosted.now();
        let started = Instant::now();
        for step in 1..=300 {
            hosted.advance(begin + step as f32 * 0.1, &[player]);
        }
        assert!(started.elapsed() < Duration::from_secs(10), "a stuck planner held up the match");
        assert!(requests.recv_timeout(Duration::from_secs(2)).unwrap().contains("\"actors\""));
        assert!(requests.try_recv().is_err(), "nothing more is asked while a request is stuck");

        let mut hosted = landed(5);
        let id = place(&mut hosted);
        hosted.planner = Planner::spawn(3.0, Duration::from_secs(4), |_| Ok(r#"{"orders":[{"actor":0,"intent":"reposition"}]}"#.into()));
        let mut followed = false;
        for step in 1..=20 {
            hosted.advance(begin + step as f32 * 0.1, &[player]);
            std::thread::sleep(Duration::from_millis(5));
            followed |= hosted.field_brains[id as usize - 1].intent() == crate::bot_brain::Intent::Reposition;
        }
        assert!(followed, "the bot never took the planner's intent");
    }
    #[test]
    fn the_real_helios_heightmap_hosts_vps_bots() {
        let Ok(mut hosted) = HeliosBots::for_helios(21) else { return };
        let mut t = WARMUP_SECONDS;
        while t < WARMUP_SECONDS + 150.0 {
            hosted.advance(t, &[]);
            t += 1.0;
        }
        let grounded: Vec<_> = hosted.field.bots.iter().filter(|b| matches!(b.state, State::Roaming | State::Fighting { .. })).collect();
        assert!(grounded.len() > 50, "only {} bots landed on Helios", grounded.len());
        let swimming: Vec<_> = grounded.iter().filter(|b| hosted.ground.ground_z(b.pos.0, b.pos.1).is_none()).collect();
        assert!(
            swimming.len() <= 3 && swimming.iter().all(|b| b.orders.is_some_and(|orders| orders.climb)),
            "swimming={} details={:?}",
            swimming.len(),
            swimming.iter().map(|b| (b.id, b.pos, b.orders.map(|o| (o.climb, o.stance, o.move_to)))).collect::<Vec<_>>()
        );
    }

    #[test]
    fn boss_shield_phase_rejects_hits_then_accepts_them_again() {
        let mut hosted = HeliosBots::new(9, flat());
        for bot in &mut hosted.field.bots {
            bot.state = State::Dead;
        }
        for bot in &mut hosted.bosses.bots[1..] {
            bot.state = State::Dead;
        }
        let at = [17_408.0, 4_600.0, 0.0];
        let boss = &mut hosted.bosses.bots[0];
        boss.state = State::Roaming;
        boss.pos = (at[0], at[1], at[2]);
        boss.poi_home = Some((at[0], at[1]));
        hosted.boss_brains[0] = Brain::boss(&hosted.bosses.bots[0], Difficulty::Hard, 1, &BOSS_PROFILES[0]);
        hosted.bosses.bots[0].health = 390.0;
        hosted.bosses.bots[0].shield = 0.0;
        hosted.now = 4.0;
        let player = human(7, [at[0] + 500.0, at[1], at[2]]);
        let during = hosted.advance(5.0, &[player]);
        assert_eq!(hosted.bosses.bots[0].shield, 400.0);
        assert!(!during.iter().any(|event| matches!(event, Outcome::Shot { .. })));
        assert!(hosted.hit(BOSS_ID_BASE + 1, 50.0, 7, [player.pos.0, player.pos.1, player.pos.2]).is_none());
        assert_eq!(hosted.bosses.bots[0].shield, 400.0);
        hosted.advance(7.2, &[player]);
        assert!(!hosted.boss_brains[0].shield_phase_active(hosted.now()));
        hosted.hit(BOSS_ID_BASE + 1, 50.0, 7, [player.pos.0, player.pos.1, player.pos.2]);
        assert!(hosted.bosses.bots[0].shield < 400.0);
        let after = hosted.advance(9.2, &[player]);
        assert!(after.iter().any(|event| matches!(event, Outcome::Shot { player: 7, .. })));
    }

    #[test]
    fn guards_take_storm_damage_outside_the_zone() {
        let mut hosted = landed(5);
        for bot in &mut hosted.field.bots {
            bot.state = State::Dead;
        }
        for bot in &mut hosted.bosses.bots {
            bot.state = State::Dead;
        }
        for bot in &mut hosted.guards.bots[1..] {
            bot.state = State::Dead;
        }
        let guard = &mut hosted.guards.bots[0];
        guard.state = State::Roaming;
        guard.health = 100.0;
        guard.shield = 75.0;
        guard.pos = (500_000.0, 500_000.0, 0.0);
        let begin = hosted.storm.phase_times(2).0 + 1.0;
        hosted.now = begin;
        hosted.advance(begin + 5.0, &[]);
        assert!(
            hosted.guards.bots[0].shield < 75.0
                || hosted.guards.bots[0].health < 100.0
                || matches!(hosted.guards.bots[0].state, State::Dead),
            "guard outside the closing zone took no storm damage: hp={} shield={} state={:?}",
            hosted.guards.bots[0].health,
            hosted.guards.bots[0].shield,
            hosted.guards.bots[0].state
        );
        assert!(hosted.guards.bots[0].orders.is_some(), "guard outside the storm did not rotate inward");
    }

    #[test]
    fn vault_guards_use_brains_and_share_boss_team() {
        let mut hosted = landed(17);
        assert_eq!(hosted.guard_brains.len(), hosted.guards.bots.len());
        assert!(!hosted.guard_brains.is_empty());
        for (boss_idx, boss) in hosted.bosses.bots.iter().enumerate() {
            let shared: Vec<_> = hosted.guards.bots.iter().filter(|g| g.team == boss.team).collect();
            assert_eq!(shared.len(), GUARDS_PER_BOSS, "boss {boss_idx} ({}) missing cohesive guards", boss.name);
        }
        let target = hosted.guards.bots[0].pos;
        hosted.advance(hosted.now + 2.0, &[human(1, [target.0 + 400.0, target.1, target.2])]);
        assert!(hosted.guards.bots[0].orders.is_some(), "guard brain should issue tactical orders during match tick");
    }
}
