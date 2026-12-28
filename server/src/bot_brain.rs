pub mod planner;
pub mod routes;

use std::collections::HashMap;

use crate::bots::{self, distance, distance_2d, eye, Bot, Ground, Killer, Orders, Personality, Player, Rng, Stance, State, StormState, Vec3, Zone};
use crate::gameplay::Difficulty;

use routes::{RouteGrid, Routes, Waypoint};

type Spot = (f32, f32);

const THREAT_MEMORY: f32 = 6.0;
const HUMAN_HURT_MEMORY: f32 = 10.0;
const WEAK_VITALS: f32 = 50.0;
const PLAN_LIFETIME: f32 = 8.0;
const ARRIVED: f32 = 250.0;
const DETOUR_FACTOR: f32 = 1.3;
const STUCK_AFTER: f32 = 1.2;
const PROBE_STEP: f32 = 60.0;
const HEALTHY: f32 = 75.0;
const QUIET_RANGE: f32 = 6_000.0;
const RETURN_TO_FIGHT: f32 = 700.0;
const BOSS_REST: f32 = 3.5;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Intent {
    Loot,
    Rotate,
    Fight,
    Push,
    Reposition,
    Retreat,
    Heal,
    Investigate,
    Guard,
    Chase,
    Return,
}

impl Intent {
    const ALL: [Intent; 11] = [
        Intent::Loot,
        Intent::Rotate,
        Intent::Fight,
        Intent::Push,
        Intent::Reposition,
        Intent::Retreat,
        Intent::Heal,
        Intent::Investigate,
        Intent::Guard,
        Intent::Chase,
        Intent::Return,
    ];

    pub fn word(self) -> &'static str {
        match self {
            Self::Loot => "loot",
            Self::Rotate => "rotate",
            Self::Fight => "fight",
            Self::Push => "push",
            Self::Reposition => "reposition",
            Self::Retreat => "retreat",
            Self::Heal => "heal",
            Self::Investigate => "investigate",
            Self::Guard => "guard",
            Self::Chase => "chase",
            Self::Return => "return",
        }
    }

    pub fn from_word(word: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|intent| intent.word() == word)
    }
}

#[derive(Clone, Copy, Debug)]
pub struct Traits {
    pub aggression: f32,
    pub caution: f32,
    pub greed: f32,
}

impl Traits {
    fn new(personality: Personality, tier: Difficulty, rng: &mut Rng) -> Self {
        let (aggression, caution, greed) = match personality {
            Personality::Sweaty => (0.8, 0.25, 0.4),
            Personality::Toxic => (0.7, 0.3, 0.5),
            Personality::Goofy => (0.4, 0.3, 0.7),
            Personality::Chill => (0.35, 0.6, 0.6),
        };
        let skill = match tier {
            Difficulty::Easy => -0.15,
            Difficulty::Hard | Difficulty::FncPro | Difficulty::Phantom => 0.1,
            _ => 0.0,
        };
        let vary = |base: f32, rng: &mut Rng| (base + rng.range(-0.15, 0.15)).clamp(0.05, 0.95);
        Traits {
            aggression: vary(aggression + skill, rng),
            caution: vary(caution, rng),
            greed: vary(greed, rng),
        }
    }
}

pub struct BossProfile {
    pub role: &'static str,
    pub leash: f32,
    pub guard_radius: f32,
    pub alert_range: f32,
    pub chase_seconds: f32,
    pub phases: [Stance; 3],
    pub recover_below: Option<f32>,
    pub loadout: [bots::Weapon; 2],
}

pub const BOSS_PROFILES: [BossProfile; 5] = [
    BossProfile {
        role: "Oscar",
        leash: 5_500.0,
        guard_radius: 1_200.0,
        alert_range: 4_800.0,
        chase_seconds: 12.0,
        phases: [Stance::Press, Stance::Press, Stance::Press],
        recover_below: None,
        loadout: [bots::MYTHIC_OSCAR_FRENZY, bots::MYTHIC_OSCAR_FRENZY],
    },
    BossProfile {
        role: "Peter Griffin",
        leash: 5_000.0,
        guard_radius: 1_800.0,
        alert_range: 4_500.0,
        chase_seconds: 10.0,
        phases: [Stance::Hold, Stance::Press, Stance::Press],
        recover_below: Some(0.25),
        loadout: [bots::MYTHIC_PETER_PUMP, bots::MYTHIC_PETER_PUMP],
    },
    BossProfile {
        role: "Montague",
        leash: 5_500.0,
        guard_radius: 1_000.0,
        alert_range: 6_000.0,
        chase_seconds: 12.0,
        phases: [Stance::Hold, Stance::Flank, Stance::Press],
        recover_below: Some(0.25),
        loadout: [bots::MYTHIC_MONTAGUE_AR, bots::MYTHIC_MONTAGUE_AR],
    },
    BossProfile {
        role: "Nisha",
        leash: 7_500.0,
        guard_radius: 2_500.0,
        alert_range: 6_000.0,
        chase_seconds: 16.0,
        phases: [Stance::Flank, Stance::Press, Stance::Flank],
        recover_below: None,
        loadout: [bots::MYTHIC_NISHA_STRIKER, bots::MYTHIC_NISHA_STRIKER],
    },
    BossProfile {
        role: "Valeria",
        leash: 6_500.0,
        guard_radius: 2_000.0,
        alert_range: 5_000.0,
        chase_seconds: 14.0,
        phases: [Stance::Press, Stance::Flank, Stance::Press],
        recover_below: Some(0.20),
        loadout: [bots::MYTHIC_VALERIA_SMG, bots::MYTHIC_VALERIA_SMG],
    },
];

#[derive(Clone, Copy, Debug)]
pub struct Fighter {
    pub id: u32,
    pub pos: Vec3,
    pub vitals: f32,
}

pub struct World<'a> {
    pub now: f32,
    pub storm: Option<StormState>,
    pub ground: &'a dyn Ground,
    pub humans: &'a [Player],
    pub human_hurt: &'a HashMap<u32, (f32, f32)>,
    pub fighters: &'a [Fighter],
    pub routes: Option<(&'a RouteGrid, &'a Routes)>,
    pub few_left: bool,
}

impl World<'_> {
    fn storm_call(&self, pos: Spot, caution: f32) -> Option<StormCall> {
        let storm = self.storm?;
        let walk = self.routes.filter(|(_, routes)| routes.zone == storm.next).and_then(|(grid, routes)| routes.length(grid, pos));
        Some(storm_call(pos, &storm, self.now, caution, walk))
    }

    fn waypoint(&self, from: Vec3) -> Option<Waypoint> {
        let (grid, routes) = self.routes?;
        if distance_2d(flat(from), routes.zone.center) <= routes.zone.radius * 0.85 {
            return None;
        }
        routes.waypoint(grid, self.ground, from)
    }
}

#[derive(Clone, Copy, Debug)]
struct Sighting {
    who: Killer,
    pos: Vec3,
    at: f32,
    visible: bool,
    weak: bool,
}

#[derive(Clone, Copy, Debug, PartialEq)]
struct StormCall {
    outside: bool,
    urgent: bool,
    leave: bool,
    seconds_left: f32,
    travel: f32,
}

#[derive(Clone, Copy)]
struct Detour {
    spot: Spot,
    until: f32,
}

struct BossMind {
    profile: &'static BossProfile,
    anchor: Spot,
    max_vitals: f32,
    max_shield: f32,
    shield_phase_done: bool,
    shield_phase_until: f32,
    returning: bool,
    recover_until: f32,
    next_recover: f32,
}

pub struct Brain {
    pub traits: Traits,
    tier: Difficulty,
    rng: Rng,
    boss: Option<BossMind>,
    intent: Intent,
    commit_until: f32,
    goal: Option<Spot>,
    goal_until: f32,
    rotation: Option<(Zone, Spot)>,
    target: Option<Sighting>,
    threats: Vec<(Killer, f32)>,
    vitals: f32,
    last_hurt: f32,
    heal_until: f32,
    next_think: f32,
    planned: Option<(Intent, f32)>,
    detour: Option<Detour>,
    detours: u32,
    progress: (Spot, f32),
}

pub fn think_interval(tier: Difficulty) -> f32 {
    match tier {
        Difficulty::Easy => 1.2,
        Difficulty::Normal | Difficulty::Mixed => 0.8,
        Difficulty::Hard => 0.45,
        Difficulty::NormalPro => 0.36,
        Difficulty::FncPro => 0.3,
        Difficulty::Phantom => 0.2,
    }
}

fn enemy_memory(tier: Difficulty) -> f32 {
    match tier {
        Difficulty::Easy => 4.0,
        Difficulty::Normal | Difficulty::Mixed => 8.0,
        Difficulty::Hard => 11.0,
        Difficulty::NormalPro => 13.0,
        _ => 15.0,
    }
}

fn vitals_of(bot: &Bot) -> f32 {
    bot.health + bot.shield + bot.overshield
}

fn flat(pos: Vec3) -> Spot {
    (pos.0, pos.1)
}

fn toward(from: Spot, to: Spot, reach: f32) -> Spot {
    let length = distance_2d(from, to).max(1.0);
    let reach = reach.min(length);
    (from.0 + (to.0 - from.0) / length * reach, from.1 + (to.1 - from.1) / length * reach)
}

fn around(center: Spot, angle: f32, radius: f32) -> Spot {
    (center.0 + angle.cos() * radius, center.1 + angle.sin() * radius)
}

fn seconds_until_caught(pos: Spot, storm: &StormState, now: f32) -> f32 {
    if !storm.zone.contains(pos.0, pos.1) {
        return 0.0;
    }
    let remaining = (storm.ends_at - now).max(0.0);
    if !storm.shrinking {
        return remaining;
    }
    const SAMPLES: usize = 12;
    let caught = (1..=SAMPLES).find(|&sample| {
        let k = sample as f32 / SAMPLES as f32;
        let mix = |from: f32, to: f32| from + (to - from) * k;
        let zone = Zone {
            center: (mix(storm.zone.center.0, storm.next.center.0), mix(storm.zone.center.1, storm.next.center.1)),
            radius: mix(storm.zone.radius, storm.next.radius),
        };
        !zone.contains(pos.0, pos.1)
    });
    remaining * caught.unwrap_or(SAMPLES + 1).saturating_sub(1) as f32 / SAMPLES as f32
}

fn storm_call(pos: Spot, storm: &StormState, now: f32, caution: f32, walk: Option<f32>) -> StormCall {
    let outside = !storm.zone.contains(pos.0, pos.1);
    let gap = (distance_2d(pos, storm.next.center) - storm.next.radius * 0.95).max(0.0);
    let travel = if gap > 0.0 { walk.unwrap_or(0.0).max(gap) * DETOUR_FACTOR / bots::WALK_SPEED } else { 0.0 };
    let caught = seconds_until_caught(pos, storm, now);
    let settled = (storm.ends_at - now).max(0.0);
    let margin = 1.25 + 0.75 * caution;
    let buffer = 10.0 + 20.0 * caution;
    let needed = travel * margin + buffer;
    let must_move = gap > 0.0 && (needed >= caught || (storm.shrinking && needed >= settled));
    StormCall {
        outside,
        urgent: outside || (gap > 0.0 && travel * 1.1 >= caught),
        leave: outside || must_move,
        seconds_left: caught,
        travel,
    }
}

fn clear_run(ground: &dyn Ground, from: Vec3, angle: f32, reach: f32) -> f32 {
    let mut at = from;
    let mut run = 0.0;
    while run < reach {
        let next = (at.0 + angle.cos() * PROBE_STEP, at.1 + angle.sin() * PROBE_STEP);
        let Some(z) = ground.walkable_z(next.0, next.1, at.2) else { break };
        if z - at.2 > bots::MAX_SLOPE * PROBE_STEP * 0.95 || !ground.can_walk(at, (next.0, next.1, z)) {
            break;
        }
        at = (next.0, next.1, z);
        run += PROBE_STEP;
    }
    run
}

impl Brain {
    pub fn field(bot: &Bot, tier: Difficulty, seed: u64) -> Self {
        Self::new(bot, tier, seed, None)
    }

    pub fn boss(bot: &Bot, tier: Difficulty, seed: u64, profile: &'static BossProfile) -> Self {
        let mind = BossMind {
            profile,
            anchor: bot.poi_home.unwrap_or(flat(bot.pos)),
            max_vitals: vitals_of(bot).max(1.0),
            max_shield: bot.shield,
            shield_phase_done: false,
            shield_phase_until: 0.0,
            returning: false,
            recover_until: 0.0,
            next_recover: 0.0,
        };
        Self::new(bot, tier, seed, Some(mind))
    }

    fn new(bot: &Bot, tier: Difficulty, seed: u64, boss: Option<BossMind>) -> Self {
        let mut rng = Rng::new(seed ^ u64::from(bot.id).wrapping_mul(0x9E37_79B9_7F4A_7C15));
        let traits = Traits::new(bot.personality, tier, &mut rng);
        let next_think = rng.range(0.0, think_interval(tier));
        Brain {
            traits,
            tier,
            rng,
            intent: if boss.is_some() { Intent::Guard } else { Intent::Loot },
            boss,
            commit_until: 0.0,
            goal: None,
            goal_until: 0.0,
            rotation: None,
            target: None,
            threats: Vec::new(),
            vitals: vitals_of(bot),
            last_hurt: f32::NEG_INFINITY,
            heal_until: 0.0,
            next_think,
            planned: None,
            detour: None,
            detours: 0,
            progress: (flat(bot.pos), f32::INFINITY),
        }
    }

    pub fn intent(&self) -> Intent {
        self.intent
    }

    pub fn rested(&self, now: f32) -> bool {
        now - self.last_hurt >= BOSS_REST
    }

    pub fn shield_phase_active(&self, now: f32) -> bool {
        self.boss.as_ref().is_some_and(|boss| now < boss.shield_phase_until)
    }

    pub fn lure(&mut self, spot: Spot, now: f32) {
        self.goal = Some(spot);
        self.goal_until = now + 45.0;
        self.intent = Intent::Loot;
        self.detour = None;
    }

    pub fn suggest(&mut self, intent: Intent, now: f32) {
        self.planned = Some((intent, now + PLAN_LIFETIME));
        self.commit_until = 0.0;
    }

    pub fn think(&mut self, bot: &mut Bot, world: &World) {
        if !matches!(bot.state, State::Roaming | State::Fighting { .. }) {
            return;
        }
        let in_water = world.ground.ground_z(bot.pos.0, bot.pos.1).is_none();
        if !in_water && world.now < self.next_think {
            return;
        }
        self.next_think = world.now + think_interval(self.tier);
        self.perceive(bot, world);
        let orders = if self.boss.is_some() { self.command_boss(bot, world) } else { self.command_field(bot, world) };
        let waypoint = if self.intent == Intent::Rotate { world.waypoint(bot.pos) } else { None };
        let ledge = self
            .climb_out(bot, world)
            .or(waypoint.filter(|waypoint| !waypoint.clear).map(|waypoint| waypoint.spot))
            .or_else(|| in_water.then_some(world.storm.map_or((0.0, 0.0), |s| s.next.center)));
        bot.orders = Some(match ledge {
            Some(ledge) => Orders { move_to: ledge, climb: true, ..orders },
            None => Orders { move_to: self.steer(bot, waypoint.map_or(orders.move_to, |waypoint| waypoint.spot), world), ..orders },
        });
    }

    fn perceive(&mut self, bot: &mut Bot, world: &World) {
        let vitals = vitals_of(bot);
        if vitals < self.vitals - 0.01 {
            self.last_hurt = world.now;
        }
        self.vitals = vitals;
        for attacker in std::mem::take(&mut bot.attackers) {
            self.threats.retain(|(who, _)| *who != attacker);
            self.threats.push((attacker, world.now));
        }
        self.threats.retain(|(_, at)| world.now - at <= THREAT_MEMORY);
        let seen = self.visible_human(bot, world).or_else(|| self.latest_attacker(world));
        self.target = match (seen, self.target) {
            (Some(sighting), _) => Some(sighting),
            (None, Some(old)) if world.now - old.at <= self.memory_seconds() => Some(Sighting { visible: false, ..old }),
            _ => None,
        };
    }

    fn memory_seconds(&self) -> f32 {
        self.boss.as_ref().map_or(enemy_memory(self.tier), |boss| boss.profile.chase_seconds)
    }

    fn visible_human(&self, bot: &Bot, world: &World) -> Option<Sighting> {
        let provoked = self.threats.iter().any(|(who, _)| matches!(who, Killer::Player(_)));
        let sight = match &self.boss {
            Some(boss) if !provoked => boss.profile.alert_range,
            _ => bots::sight_range(self.tier),
        };
        let human = world
            .humans
            .iter()
            .filter(|human| human.alive && human.targetable && distance(bot.pos, human.pos) <= sight)
            .min_by(|a, b| distance(bot.pos, a.pos).total_cmp(&distance(bot.pos, b.pos)))?;
        let sighted = self.tier == Difficulty::Phantom || world.ground.line_of_sight(eye(bot.pos), eye(human.pos));
        sighted.then(|| self.human_sighting(human, world, true))
    }

    fn human_sighting(&self, human: &Player, world: &World, visible: bool) -> Sighting {
        let weak = world.human_hurt.get(&human.id).is_some_and(|(damage, at)| world.now - at <= HUMAN_HURT_MEMORY && *damage >= WEAK_VITALS);
        Sighting { who: Killer::Player(human.id), pos: human.pos, at: world.now, visible, weak }
    }

    fn latest_attacker(&self, world: &World) -> Option<Sighting> {
        self.threats.iter().rev().find_map(|&(who, at)| match who {
            Killer::Player(id) => {
                let human = world.humans.iter().find(|human| human.id == id && human.alive)?;
                Some(Sighting { at, ..self.human_sighting(human, world, false) })
            }
            Killer::Bot(id) => {
                let fighter = world.fighters.iter().find(|fighter| fighter.id == id)?;
                Some(Sighting { who, pos: fighter.pos, at, visible: true, weak: fighter.vitals < WEAK_VITALS })
            }
            Killer::Storm => None,
        })
    }

    fn current_plan(&self, now: f32) -> Option<Intent> {
        self.planned.filter(|(_, until)| now <= *until).map(|(intent, _)| intent)
    }

    fn command_field(&mut self, bot: &Bot, world: &World) -> Orders {
        let here = flat(bot.pos);
        let call = world.storm_call(here, self.traits.caution);
        let threat = self.engaged(bot, world);
        let intent = self.choose_field_intent(bot, world, call, threat);
        self.adopt(intent, world.now);
        self.carry_out(bot, world, call, threat)
    }

    fn engaged(&self, bot: &Bot, world: &World) -> Option<Sighting> {
        let reach = bot.loadout.iter().map(|weapon| weapon.range).fold(0.0, f32::max) * 1.25;
        self.target.filter(|target| target.visible && world.now - target.at <= THREAT_MEMORY && distance(bot.pos, target.pos) <= reach)
    }

    fn choose_field_intent(&mut self, bot: &Bot, world: &World, call: Option<StormCall>, threat: Option<Sighting>) -> Intent {
        if let Some(call) = call.filter(|call| call.urgent) {
            let duel = threat.filter(|threat| distance(bot.pos, threat.pos) <= RETURN_TO_FIGHT);
            let bearable = world.storm.is_some_and(|storm| storm.damage <= 2.0) && self.vitals > 60.0 && call.travel < 25.0;
            return if duel.is_some() && bearable && self.traits.aggression > 0.6 { Intent::Fight } else { Intent::Rotate };
        }
        if let Some(plan) = self.current_plan(world.now).filter(|plan| self.plan_fits(*plan, bot, call, threat)) {
            return plan;
        }
        let holding = world.now < self.commit_until;
        match threat {
            Some(threat) => {
                let fighting = matches!(self.intent, Intent::Fight | Intent::Push | Intent::Reposition | Intent::Retreat);
                if holding && fighting && self.plan_fits(self.intent, bot, call, Some(threat)) { self.intent } else { self.combat_intent(&threat) }
            }
            None if call.is_some_and(|call| call.leave) => Intent::Rotate,
            None => self.quiet_intent(bot, world),
        }
    }

    fn plan_fits(&self, plan: Intent, bot: &Bot, call: Option<StormCall>, threat: Option<Sighting>) -> bool {
        let retreat_line = bots::retreat_below(self.tier).min(100.0) * (0.7 + 0.6 * self.traits.caution);
        match plan {
            Intent::Fight | Intent::Push | Intent::Reposition => threat.is_some() && self.vitals >= retreat_line,
            Intent::Retreat => threat.is_some(),
            Intent::Rotate => call.is_some_and(|call| call.travel > 0.0),
            Intent::Investigate => threat.is_none() && self.target.is_some() && call.is_none_or(|call| !call.leave),
            Intent::Heal => threat.is_none() && bot.health < HEALTHY && call.is_none_or(|call| !call.leave),
            Intent::Loot => threat.is_none() && call.is_none_or(|call| !call.leave),
            Intent::Guard | Intent::Chase | Intent::Return => false,
        }
    }

    fn combat_intent(&mut self, threat: &Sighting) -> Intent {
        let retreat_line = bots::retreat_below(self.tier).min(100.0) * (0.7 + 0.6 * self.traits.caution);
        let crowded = self.threats.len() >= 2 && self.tier != Difficulty::Easy;
        if self.vitals < retreat_line {
            Intent::Retreat
        } else if crowded && self.traits.caution > self.traits.aggression * 0.6 {
            Intent::Reposition
        } else if (threat.weak && self.traits.aggression > 0.3) || (matches!(threat.who, Killer::Player(_)) && self.rng.unit() < self.traits.aggression - 0.5) {
            Intent::Push
        } else if self.tier != Difficulty::Easy && self.rng.unit() < 0.2 {
            Intent::Reposition
        } else {
            Intent::Fight
        }
    }

    fn quiet_intent(&mut self, bot: &Bot, world: &World) -> Intent {
        let alone = !world.fighters.iter().any(|fighter| fighter.id != bot.id && distance(fighter.pos, bot.pos) < QUIET_RANGE);
        let wounded = bot.health < HEALTHY && self.tier != Difficulty::Easy && alone;
        if wounded && self.intent != Intent::Heal && world.now >= self.heal_until + 20.0 {
            self.heal_until = world.now + 14.0;
        }
        if wounded && world.now < self.heal_until {
            return Intent::Heal;
        }
        let curious = self.traits.aggression + 0.3 > self.traits.greed;
        let player = self.target.is_some_and(|target| matches!(target.who, Killer::Player(_)));
        if player && curious && self.vitals > bots::retreat_below(self.tier).min(100.0) {
            return Intent::Investigate;
        }
        if world.few_left && world.humans.iter().any(|human| human.alive && human.targetable) { Intent::Investigate } else { Intent::Loot }
    }

    fn adopt(&mut self, intent: Intent, now: f32) {
        if intent == self.intent {
            return;
        }
        self.intent = intent;
        self.commit_until = now + 2.0 + self.rng.unit() * 1.5;
        self.goal = None;
        self.detour = None;
    }

    fn carry_out(&mut self, bot: &Bot, world: &World, call: Option<StormCall>, threat: Option<Sighting>) -> Orders {
        let here = flat(bot.pos);
        let foe = threat.or(self.target).map(|target| flat(target.pos));
        let duelling_player = threat.is_some_and(|threat| matches!(threat.who, Killer::Player(_)));
        let calm = |move_to: Spot| Orders { move_to, stance: Stance::Hold, sprint: false, hold_fire: false, forage: true, climb: false };
        match self.intent {
            Intent::Rotate => {
                let urgent = call.is_some_and(|call| call.urgent);
                let move_to = self.rotation_spot(here, world);
                Orders { stance: Stance::Evade, sprint: urgent || call.is_some_and(|call| call.travel > call.seconds_left * 0.7), forage: !urgent, ..calm(move_to) }
            }
            Intent::Push => Orders { stance: Stance::Press, sprint: true, forage: false, ..calm(foe.unwrap_or(here)) },
            Intent::Retreat => {
                let move_to = self.held_goal(world, 3.0, |brain| brain.escape_spot(bot, foe.unwrap_or(here), world, false));
                Orders { stance: Stance::Evade, sprint: true, forage: !duelling_player, ..calm(move_to) }
            }
            Intent::Reposition => {
                let move_to = self.held_goal(world, 3.0, |brain| brain.escape_spot(bot, foe.unwrap_or(here), world, true));
                Orders { stance: Stance::Evade, sprint: true, forage: !duelling_player, ..calm(move_to) }
            }
            Intent::Heal => calm(here),
            Intent::Investigate => {
                let hunted = world.humans.iter().filter(|human| world.few_left && human.alive && human.targetable).min_by(|a, b| distance(bot.pos, a.pos).total_cmp(&distance(bot.pos, b.pos)));
                let move_to = foe.or(hunted.map(|human| flat(human.pos))).unwrap_or(here);
                if distance_2d(here, move_to) < ARRIVED {
                    self.target = None;
                }
                calm(move_to)
            }
            Intent::Fight if matches!(threat.map(|threat| threat.who), Some(Killer::Bot(_))) => {
                // Engage enemy bots actively on land; stay on safe land spots if near water.
                if let Some(target_pos) = foe.filter(|p| world.ground.ground_z(p.0, p.1).is_some()) {
                    Orders { stance: Stance::Flank, sprint: false, forage: false, ..calm(target_pos) }
                } else {
                    let move_to = self.held_goal(world, 20.0, |brain| brain.loot_spot(here, world));
                    calm(move_to)
                }
            }
            Intent::Fight => calm(foe.unwrap_or(here)),
            Intent::Loot | Intent::Guard | Intent::Chase | Intent::Return => {
                if self.goal.is_some_and(|goal| distance_2d(here, goal) < ARRIVED) {
                    let pause = 2.0 + 6.0 * self.traits.greed;
                    self.goal_until = self.goal_until.min(world.now + pause);
                }
                let hold = 25.0 + 25.0 * self.traits.greed;
                calm(self.held_goal(world, hold, |brain| brain.loot_spot(here, world)))
            }
        }
    }

    fn held_goal(&mut self, world: &World, seconds: f32, pick: impl FnOnce(&mut Self) -> Spot) -> Spot {
        if let Some(goal) = self.goal.filter(|_| world.now < self.goal_until) {
            return goal;
        }
        let goal = pick(self);
        self.goal = Some(goal);
        self.goal_until = world.now + seconds;
        goal
    }

    fn loot_spot(&mut self, here: Spot, world: &World) -> Spot {
        let reach = 8_000.0 + 12_000.0 * (1.0 - self.traits.greed);
        let safe = world.storm.map(|storm| storm.next);
        let company = |spot: Spot| world.fighters.iter().map(|fighter| distance_2d(flat(fighter.pos), spot)).filter(|away| *away > 1.0).fold(8_000.0, f32::min);
        let mut best: Option<(f32, Spot)> = None;
        for attempt in 0..10 {
            let angle = self.rng.range(0.0, std::f32::consts::TAU);
            let spot = around(here, angle, reach * self.rng.range(0.4, 1.0));
            let kept = safe.is_none_or(|zone| zone.contains(spot.0, spot.1) || !zone.contains(here.0, here.1));
            if world.ground.ground_z(spot.0, spot.1).is_none() || (!kept && (attempt < 8 || best.is_some())) {
                continue;
            }
            let quiet = company(spot);
            if best.is_none_or(|(most, _)| quiet > most) {
                best = Some((quiet, spot));
            }
        }
        best.map_or(here, |(_, spot)| spot)
    }

    fn escape_spot(&mut self, bot: &Bot, threat: Spot, world: &World, sideways: bool) -> Spot {
        let here = flat(bot.pos);
        let away = (here.1 - threat.1).atan2(here.0 - threat.0);
        let side = if self.rng.chance(0.5) { 1.0 } else { -1.0 };
        let turns: [f32; 5] = if sideways { [80.0, -80.0, 110.0, -110.0, 50.0] } else { [0.0, 35.0, -35.0, 70.0, -70.0] };
        let reach = if sideways { 1_300.0 } else { 2_500.0 };
        let zone = world.storm.map(|storm| storm.zone);
        turns
            .iter()
            .map(|turn| {
                let angle = away + (turn * side).to_radians();
                (around(here, angle, reach), clear_run(world.ground, bot.pos, angle, reach))
            })
            .find(|(spot, run)| *run >= reach * 0.8 && zone.is_none_or(|zone| zone.contains(spot.0, spot.1)))
            .map(|(spot, _)| spot)
            .unwrap_or(here)
    }

    fn rotation_spot(&mut self, here: Spot, world: &World) -> Spot {
        let Some(storm) = world.storm else { return here };
        if let Some((zone, spot)) = self.rotation.filter(|(zone, _)| *zone == storm.next) {
            let close = distance_2d(here, spot) < ARRIVED && zone.contains(here.0, here.1);
            if !close || zone.radius <= 0.0 {
                return spot;
            }
        }
        let spot = self.pick_rotation_spot(here, storm.next, world.ground);
        self.rotation = Some((storm.next, spot));
        spot
    }

    fn pick_rotation_spot(&mut self, here: Spot, zone: Zone, ground: &dyn Ground) -> Spot {
        let inward = (here.1 - zone.center.1).atan2(here.0 - zone.center.0);
        for _ in 0..16 {
            let spot = around(zone.center, inward + self.rng.range(-0.7, 0.7), zone.radius * self.rng.range(0.2, 0.75));
            if ground.ground_z(spot.0, spot.1).is_some() {
                return spot;
            }
        }
        for ring in 0..40 {
            for slice in 0..12 {
                let spot = around(zone.center, slice as f32 * std::f32::consts::TAU / 12.0, ring as f32 * 500.0);
                if ground.ground_z(spot.0, spot.1).is_some() {
                    return spot;
                }
            }
        }
        zone.center
    }

    fn command_boss(&mut self, bot: &mut Bot, world: &World) -> Orders {
        let here = flat(bot.pos);
        let Some(mut mind) = self.boss.take() else { return Orders { move_to: here, stance: Stance::Hold, sprint: false, hold_fire: true, forage: false, climb: false } };
        let orders = self.boss_orders(&mut mind, bot, here, world);
        self.boss = Some(mind);
        orders
    }

    fn boss_orders(&mut self, mind: &mut BossMind, bot: &mut Bot, here: Spot, world: &World) -> Orders {
        let profile = mind.profile;
        let quiet = |move_to: Spot, sprint: bool| Orders { move_to, stance: Stance::Hold, sprint, hold_fire: true, forage: false, climb: false };
        if let Some(storm) = world.storm.filter(|_| world.storm_call(mind.anchor, 0.5).is_some_and(|call| call.leave)) {
            mind.anchor = self.rotation_spot(mind.anchor, world);
            if !storm.next.contains(here.0, here.1) {
                self.adopt(Intent::Rotate, world.now);
            }
        }
        let from_home = distance_2d(here, mind.anchor);
        if self.intent == Intent::Rotate && from_home > profile.guard_radius {
            let urgent = world.storm_call(here, 0.5).is_some_and(|call| call.urgent);
            return Orders { stance: Stance::Evade, hold_fire: false, ..quiet(mind.anchor, urgent) };
        }
        if from_home > profile.leash {
            mind.returning = true;
        } else if from_home <= profile.guard_radius {
            mind.returning = false;
        }
        if mind.returning {
            self.adopt(Intent::Return, world.now);
            return quiet(mind.anchor, true);
        }
        let reach = profile.leash + 1_500.0;
        let target = self.target.filter(|target| distance_2d(flat(target.pos), mind.anchor) <= reach);
        match target {
            Some(target) if target.visible => self.boss_fight(mind, bot, target, world),
            Some(target) => {
                self.adopt(Intent::Investigate, world.now);
                let spot = toward(mind.anchor, flat(target.pos), profile.leash * 0.85);
                if distance_2d(here, spot) < ARRIVED {
                    self.target = None;
                }
                Orders { hold_fire: false, ..quiet(spot, false) }
            }
            None => {
                self.adopt(Intent::Guard, world.now);
                let spot = self.held_goal(world, 9.0, |brain| brain.patrol_spot(mind.anchor, profile.guard_radius, world.ground));
                quiet(spot, false)
            }
        }
    }

    fn boss_fight(&mut self, mind: &mut BossMind, bot: &mut Bot, target: Sighting, world: &World) -> Orders {
        let fraction = (self.vitals / mind.max_vitals).clamp(0.0, 1.0);
        if mind.max_shield > 0.0 && !mind.shield_phase_done && fraction < 0.5 {
            bot.shield = mind.max_shield;
            mind.shield_phase_done = true;
            mind.shield_phase_until = world.now + 2.0;
        }
        if world.now < mind.shield_phase_until {
            self.adopt(Intent::Guard, world.now);
            return Orders { move_to: flat(bot.pos), stance: Stance::Hold, sprint: false, hold_fire: true, forage: false, climb: false };
        }
        let phase = if fraction > 0.66 { 0 } else if fraction > 0.33 { 1 } else { 2 };
        if mind.profile.recover_below.is_some_and(|line| fraction < line) && world.now >= mind.next_recover {
            mind.recover_until = world.now + 4.0;
            mind.next_recover = world.now + 35.0;
        }
        let plan = self.current_plan(world.now);
        let recovering = world.now < mind.recover_until || plan == Some(Intent::Retreat);
        let (intent, stance) = match plan {
            _ if recovering => (Intent::Retreat, Stance::Evade),
            Some(Intent::Push) => (Intent::Push, Stance::Press),
            Some(Intent::Reposition) => (Intent::Reposition, Stance::Flank),
            Some(Intent::Fight) => (Intent::Fight, Stance::Hold),
            _ => (Intent::Chase, mind.profile.phases[phase]),
        };
        self.adopt(intent, world.now);
        let move_to = if recovering {
            self.held_goal(world, 3.0, |brain| {
                let escape = brain.escape_spot(bot, flat(target.pos), world, false);
                toward(mind.anchor, escape, mind.profile.leash * 0.8)
            })
        } else {
            flat(target.pos)
        };
        Orders { move_to, stance, sprint: recovering || phase == 2 || stance == Stance::Press, hold_fire: false, forage: false, climb: false }
    }

    fn patrol_spot(&mut self, anchor: Spot, radius: f32, ground: &dyn Ground) -> Spot {
        for _ in 0..12 {
            let angle = self.rng.range(0.0, std::f32::consts::TAU);
            let spot = around(anchor, angle, radius * self.rng.unit().sqrt() * 0.9);
            if ground.ground_z(spot.0, spot.1).is_some() {
                return spot;
            }
        }
        anchor
    }

    fn climb_out(&self, bot: &Bot, world: &World) -> Option<Spot> {
        let (grid, _) = world.routes?;
        let here = flat(bot.pos);
        if grid.on_mainland(here) {
            return None;
        }
        grid.mainland_spot(here)
    }

    fn steer(&mut self, bot: &Bot, goal: Spot, world: &World) -> Spot {
        let here = flat(bot.pos);
        if let Some(detour) = self.detour {
            if world.now < detour.until && distance_2d(here, detour.spot) > ARRIVED && !self.stalled(here, world.now) {
                return detour.spot;
            }
            self.detour = None;
        }
        if distance_2d(here, goal) < ARRIVED {
            self.detours = 0;
            self.progress = (here, world.now);
            return goal;
        }
        if !self.stalled(here, world.now) {
            return goal;
        }
        self.progress = (here, world.now);
        match self.pick_detour(bot, goal, world) {
            Some(detour) => {
                self.detours += 1;
                self.detour = Some(detour);
                detour.spot
            }
            None => goal,
        }
    }

    fn stalled(&mut self, here: Spot, now: f32) -> bool {
        let (spot, since) = self.progress;
        if since.is_infinite() || distance_2d(here, spot) > 150.0 {
            self.progress = (here, now);
            return false;
        }
        now - since >= STUCK_AFTER
    }

    fn pick_detour(&mut self, bot: &Bot, goal: Spot, world: &World) -> Option<Detour> {
        let here = flat(bot.pos);
        let heading = (goal.1 - here.1).atan2(goal.0 - here.0);
        let reach = 1_500.0 + 1_500.0 * (self.detours % 4) as f32;
        let side = if self.rng.chance(0.5) { 1.0 } else { -1.0 };
        let (spot, run) = [25.0f32, -25.0, 50.0, -50.0, 80.0, -80.0, 115.0, -115.0, 150.0, -150.0]
            .iter()
            .map(|turn| {
                let angle = heading + (turn * side).to_radians();
                let run = clear_run(world.ground, bot.pos, angle, reach);
                (around(here, angle, run), run)
            })
            .filter(|(_, run)| *run >= 400.0)
            .min_by(|a, b| (distance_2d(a.0, goal) - a.1 * 0.8).total_cmp(&(distance_2d(b.0, goal) - b.1 * 0.8)))?;
        Some(Detour { spot, until: world.now + run / 400.0 + 1.0 })
    }

    pub fn summary(&self, bot: &Bot, world: &World) -> planner::Actor {
        let here = flat(bot.pos);
        let call = world.storm_call(here, self.traits.caution);
        let options: &'static [Intent] = if self.boss.is_some() {
            &[Intent::Chase, Intent::Fight, Intent::Push, Intent::Reposition, Intent::Retreat]
        } else {
            &[Intent::Loot, Intent::Rotate, Intent::Fight, Intent::Push, Intent::Reposition, Intent::Retreat, Intent::Heal, Intent::Investigate]
        };
        planner::Actor {
            bot: bot.id,
            boss: self.boss.is_some(),
            role: self.boss.as_ref().map_or(bot.personality.word(), |boss| boss.profile.role),
            skill: self.tier.word(),
            health: bot.health.round() as i32,
            shield: (bot.shield + bot.overshield).round() as i32,
            aggression: (self.traits.aggression * 10.0).round() / 10.0,
            doing: self.intent.word(),
            in_storm: call.is_some_and(|call| call.outside),
            storm_seconds: call.map(|call| call.seconds_left.round() as i32),
            enemy_metres: self.target.map(|target| (distance(bot.pos, target.pos) / 100.0).round() as i32),
            enemy_visible: self.target.is_some_and(|target| target.visible),
            enemy_weak: self.target.is_some_and(|target| target.weak),
            attackers: self.threats.len(),
            options,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::bots::tests::Flat;

    fn storm(shrinking: bool, ends_at: f32) -> StormState {
        StormState {
            zone: Zone { center: (0.0, 0.0), radius: 30_000.0 },
            next: Zone { center: (0.0, 0.0), radius: 10_000.0 },
            phase: 1,
            shrinking,
            ends_at,
            damage: 1.0,
        }
    }

    fn grounded(id: u32, at: Spot) -> Bot {
        let bus = bots::BusPath { start: (0.0, 0.0, 0.0), yaw: 0.0, speed: 1.0, started_at: 0.0, drop_from: 0.0, drop_until: 1.0, duration: 1.0 };
        let mut set = bots::Bots::new(id, Difficulty::Normal, 5, &bus, 1, &Flat { half: 60_000.0 });
        let mut bot = set.bots.pop().unwrap();
        bot.state = State::Roaming;
        bot.pos = (at.0, at.1, 0.0);
        bot
    }

    struct Scene {
        ground: Flat,
        humans: Vec<Player>,
        hurt: HashMap<u32, (f32, f32)>,
        fighters: Vec<Fighter>,
    }

    impl Scene {
        fn new(humans: Vec<Player>) -> Self {
            Scene { ground: Flat { half: 60_000.0 }, humans, hurt: HashMap::new(), fighters: Vec::new() }
        }

        fn world(&self, now: f32, storm: Option<StormState>) -> World<'_> {
            World { now, storm, ground: &self.ground, humans: &self.humans, human_hurt: &self.hurt, fighters: &self.fighters, routes: None, few_left: false }
        }
    }

    fn human(at: Spot) -> Player {
        Player { id: 1, pos: (at.0, at.1, 0.0), alive: true, targetable: true }
    }

    #[test]
    fn a_bot_leaves_early_enough_and_stays_when_it_has_time() {
        assert!(!storm_call((15_000.0, 0.0), &storm(false, 200.0), 0.0, 0.5, None).leave);
        assert!(storm_call((25_000.0, 0.0), &storm(false, 60.0), 0.0, 0.5, None).leave);
        assert!(!storm_call((5_000.0, 0.0), &storm(true, 1.0), 0.0, 0.5, None).leave);
        let caught = storm_call((31_000.0, 0.0), &storm(false, 200.0), 0.0, 0.5, None);
        assert!(caught.outside && caught.urgent && caught.leave);
    }

    #[test]
    fn a_cautious_bot_rotates_before_a_reckless_one() {
        let at = |caution: f32| (0..200).find(|&t| storm_call((25_000.0, 0.0), &storm(false, 200.0), t as f32, caution, None).leave).unwrap();
        assert!(at(0.9) < at(0.1));
    }

    #[test]
    fn the_storm_outranks_a_visible_player() {
        let scene = Scene::new(vec![human((33_000.0, 0.0))]);
        let mut bot = grounded(4, (31_000.0, 0.0));
        let mut brain = Brain::field(&bot, Difficulty::Normal, 3);
        brain.think(&mut bot, &scene.world(5.0, Some(storm(false, 100.0))));
        assert_eq!(brain.intent(), Intent::Rotate);
        let orders = bot.orders.unwrap();
        assert_eq!(orders.stance, Stance::Evade);
        assert!(orders.sprint && !orders.forage);
        assert!(distance_2d((0.0, 0.0), orders.move_to) <= 10_000.0);
    }

    #[test]
    fn a_plan_cannot_keep_a_bot_in_the_storm() {
        let scene = Scene::new(vec![human((33_000.0, 0.0))]);
        let mut bot = grounded(4, (31_000.0, 0.0));
        let mut brain = Brain::field(&bot, Difficulty::Normal, 3);
        brain.suggest(Intent::Push, 5.0);
        brain.think(&mut bot, &scene.world(5.0, Some(storm(false, 100.0))));
        assert_eq!(brain.intent(), Intent::Rotate);
    }

    #[test]
    fn a_plan_cannot_make_a_wounded_bot_fight() {
        let scene = Scene::new(vec![human((1_500.0, 0.0))]);
        let mut bot = grounded(4, (0.0, 0.0));
        bot.health = 12.0;
        let mut brain = Brain::field(&bot, Difficulty::Hard, 3);
        brain.suggest(Intent::Fight, 5.0);
        brain.think(&mut bot, &scene.world(5.0, None));
        assert_eq!(brain.intent(), Intent::Retreat);

        let mut bot = grounded(5, (0.0, 0.0));
        let mut brain = Brain::field(&bot, Difficulty::Hard, 3);
        brain.think(&mut bot, &scene.world(4.0, None));
        bot.health = 12.0;
        brain.suggest(Intent::Fight, 5.0);
        brain.think(&mut bot, &scene.world(5.0, None));
        assert_eq!(brain.intent(), Intent::Retreat);
    }

    #[test]
    fn low_health_retreats_and_a_weak_target_is_pushed() {
        let mut scene = Scene::new(vec![human((1_500.0, 0.0))]);
        let mut bot = grounded(4, (0.0, 0.0));
        bot.health = 12.0;
        let mut brain = Brain::field(&bot, Difficulty::Hard, 3);
        brain.think(&mut bot, &scene.world(5.0, None));
        assert_eq!(brain.intent(), Intent::Retreat);
        assert!(bot.orders.unwrap().move_to.0 < 0.0, "it runs away from the player");

        scene.hurt.insert(1, (80.0, 4.0));
        let mut bot = grounded(1, (0.0, 0.0));
        let mut brain = Brain::field(&bot, Difficulty::Hard, 3);
        brain.think(&mut bot, &scene.world(5.0, None));
        assert_eq!(brain.intent(), Intent::Push);
    }

    #[test]
    fn a_third_partied_bot_repositions() {
        let mut scene = Scene::new(Vec::new());
        scene.fighters = vec![Fighter { id: 8, pos: (1_000.0, 0.0, 0.0), vitals: 100.0 }, Fighter { id: 9, pos: (0.0, 1_000.0, 0.0), vitals: 100.0 }];
        let mut bot = grounded(4, (0.0, 0.0));
        bot.attackers = vec![Killer::Bot(8), Killer::Bot(9)];
        let mut brain = Brain::field(&bot, Difficulty::Normal, 3);
        brain.traits = Traits { aggression: 0.3, caution: 0.7, greed: 0.5 };
        brain.think(&mut bot, &scene.world(5.0, None));
        assert_eq!(brain.intent(), Intent::Reposition);
        assert!(bot.attackers.is_empty());
    }

    #[test]
    fn a_bot_investigates_where_it_last_saw_the_player_then_forgets() {
        let mut scene = Scene::new(vec![human((3_000.0, 0.0))]);
        let mut bot = grounded(1, (0.0, 0.0));
        let mut brain = Brain::field(&bot, Difficulty::Normal, 3);
        brain.traits = Traits { aggression: 0.7, caution: 0.3, greed: 0.3 };
        brain.think(&mut bot, &scene.world(5.0, None));
        scene.humans.clear();
        bot.pos.0 = 300.0;
        brain.think(&mut bot, &scene.world(8.0, None));
        assert_eq!(brain.intent(), Intent::Investigate);
        assert_eq!(bot.orders.unwrap().move_to, (3_000.0, 0.0));
        brain.think(&mut bot, &scene.world(30.0, None));
        assert_eq!(brain.intent(), Intent::Loot);
    }

    #[test]
    fn better_tiers_think_faster_and_remember_longer() {
        assert!(think_interval(Difficulty::Easy) > think_interval(Difficulty::Normal));
        assert!(think_interval(Difficulty::Normal) > think_interval(Difficulty::Hard));
        assert!(think_interval(Difficulty::Hard) > think_interval(Difficulty::FncPro));
        assert!(enemy_memory(Difficulty::Easy) < enemy_memory(Difficulty::Hard));
    }

    #[test]
    fn a_boss_leashes_returns_and_guards_again() {
        for profile in &BOSS_PROFILES {
            let mut scene = Scene::new(vec![human((1_500.0, 0.0))]);
            let mut bot = grounded(1, (0.0, 0.0));
            bot.boss = true;
            bot.poi_home = Some((0.0, 0.0));
            bot.health = 400.0;
            bot.shield = 400.0;
            let mut brain = Brain::boss(&bot, Difficulty::Hard, 3, profile);
            brain.think(&mut bot, &scene.world(5.0, None));
            assert_eq!(brain.intent(), Intent::Chase, "{}", profile.role);
            assert!(!bot.orders.unwrap().hold_fire);

            bot.pos.0 = profile.leash + 200.0;
            scene.humans[0].pos.0 = profile.leash + 1_000.0;
            brain.think(&mut bot, &scene.world(7.0, None));
            assert_eq!(brain.intent(), Intent::Return, "{}", profile.role);
            assert_eq!(bot.orders.unwrap().move_to, (0.0, 0.0));
            assert!(bot.orders.unwrap().hold_fire);

            bot.pos.0 = 100.0;
            scene.humans.clear();
            brain.think(&mut bot, &scene.world(40.0, None));
            assert_eq!(brain.intent(), Intent::Guard, "{}", profile.role);
            assert!(distance_2d((0.0, 0.0), bot.orders.unwrap().move_to) <= profile.guard_radius);
        }
    }

    #[test]
    fn bosses_differ_by_health_phase() {
        let stance_at = |profile: &'static BossProfile, vitals: f32| {
            let scene = Scene::new(vec![human((1_500.0, 0.0))]);
            let mut bot = grounded(1, (0.0, 0.0));
            bot.boss = true;
            bot.poi_home = Some((0.0, 0.0));
            bot.health = 800.0;
            let mut brain = Brain::boss(&bot, Difficulty::Hard, 3, profile);
            bot.health = vitals;
            brain.think(&mut bot, &scene.world(5.0, None));
            bot.orders.unwrap().stance
        };
        let patterns: Vec<[Stance; 3]> = BOSS_PROFILES.iter().map(|profile| [stance_at(profile, 800.0), stance_at(profile, 400.0), stance_at(profile, 100.0)]).collect();
        for (index, pattern) in patterns.iter().enumerate() {
            assert!(!patterns[index + 1..].contains(pattern), "{} fights like another boss", BOSS_PROFILES[index].role);
        }
    }

    #[test]
    fn society_bosses_restore_shield_once_at_mid_fight() {
        for profile in &BOSS_PROFILES {
            let scene = Scene::new(vec![human((1_500.0, 0.0))]);
            let mut bot = grounded(1, (0.0, 0.0));
            bot.boss = true;
            bot.poi_home = Some((0.0, 0.0));
            bot.health = 400.0;
            bot.shield = 400.0;
            let mut brain = Brain::boss(&bot, Difficulty::Hard, 3, profile);
            bot.health = 390.0;
            bot.shield = 0.0;
            brain.think(&mut bot, &scene.world(5.0, None));
            assert_eq!(bot.shield, 400.0, "{}", profile.role);
            assert!(bot.orders.unwrap().hold_fire, "{}", profile.role);
            bot.shield = 0.0;
            brain.think(&mut bot, &scene.world(9.0, None));
            assert_eq!(bot.shield, 0.0, "{} recovered twice", profile.role);
        }
    }
}
