//! Bots for a Battle Royale match: where each one is, what it is doing and whom it shoots.
//!
//! Pure game logic, no packets: `gameserver.rs` turns this state into replication for the client. Every random choice comes
//! from a seeded generator, so a test can replay a whole match.

use crate::gameplay::Difficulty;

#[path = "../../webport/src/bot_identity.rs"]
pub mod identity;

#[path = "../../webport/src/bot_policy.rs"]
pub mod policy;

pub type Vec3 = (f32, f32, f32);

/// The ground under the island, as the server knows it (`heightmap.rs` in a match, a flat plane in tests).
pub trait Ground {
    /// The height of the walkable ground at (x, y), or `None` over water or outside the map.
    fn ground_z(&self, x: f32, y: f32) -> Option<f32>;
    /// Whether nothing on the ground blocks the straight line between two points.
    fn line_of_sight(&self, from: Vec3, to: Vec3) -> bool;
    /// A random point on land, for a drop or a walk.
    fn random_land(&self, rng: &mut Rng) -> (f32, f32);
    fn walkable_z(&self, x: f32, y: f32, _from_z: f32) -> Option<f32> {
        self.ground_z(x, y)
    }
    fn can_walk(&self, _from: Vec3, _to: Vec3) -> bool {
        true
    }

}

/// xorshift64*: small, fast and good enough to make bots differ.
#[derive(Clone, Debug)]
pub struct Rng(u64);

impl Rng {
    pub fn new(seed: u64) -> Self {
        Rng(seed.max(1))
    }

    pub fn next_u64(&mut self) -> u64 {
        let mut x = self.0;
        x ^= x >> 12;
        x ^= x << 25;
        x ^= x >> 27;
        self.0 = x;
        x.wrapping_mul(0x2545_f491_4f6c_dd1d)
    }

    /// A float in [0, 1).
    pub fn unit(&mut self) -> f32 {
        (self.next_u64() >> 40) as f32 / (1u64 << 24) as f32
    }

    pub fn range(&mut self, lo: f32, hi: f32) -> f32 {
        lo + (hi - lo) * self.unit()
    }

    pub fn below(&mut self, n: usize) -> usize {
        (self.next_u64() % n.max(1) as u64) as usize
    }

    pub fn chance(&mut self, p: f32) -> bool {
        self.unit() < p
    }
}

/// A weapon a bot (or the player's starter loadout) carries.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Weapon {
    pub name: &'static str,
    /// Damage of one hit (a pellet spread is one hit here).
    pub damage: f32,
    /// Seconds between shots.
    pub interval: f32,
    /// Beyond this a bot does not shoot with it.
    pub range: f32,
    /// The distance a bot tries to keep while fighting with it.
    pub preferred: f32,
}

pub const ASSAULT_RIFLE: Weapon = Weapon { name: "assault rifle", damage: 30.0, interval: 0.25, range: 6_000.0, preferred: 2_000.0 };
pub const PUMP_SHOTGUN: Weapon = Weapon { name: "pump shotgun", damage: 80.0, interval: 1.0, range: 1_500.0, preferred: 500.0 };
pub const FRENZY_AUTO_SHOTGUN: Weapon = Weapon { name: "frenzy auto shotgun", damage: 44.0, interval: 0.4, range: 1_200.0, preferred: 450.0 };
pub const SMG: Weapon = Weapon { name: "SMG", damage: 17.0, interval: 0.1, range: 3_000.0, preferred: 1_000.0 };
pub const BOT_WEAPONS: [Weapon; 3] = [ASSAULT_RIFLE, PUMP_SHOTGUN, SMG];

/// Authentic pre-nerf Chapter 5 Season 1 (`28.01`) Society Boss Mythic weapon profiles.
pub const MYTHIC_OSCAR_FRENZY: Weapon = Weapon { name: "Oscar's Frenzy Auto Shotgun", damage: 68.0, interval: 0.40, range: 1_800.0, preferred: 550.0 };
pub const MYTHIC_PETER_PUMP: Weapon = Weapon { name: "Peter Griffin's Hammer Pump", damage: 103.0, interval: 1.15, range: 1_800.0, preferred: 600.0 };
pub const MYTHIC_MONTAGUE_AR: Weapon = Weapon { name: "Montague's Enforcer AR", damage: 37.0, interval: 0.20, range: 7_500.0, preferred: 2_200.0 };
pub const MYTHIC_NISHA_STRIKER: Weapon = Weapon { name: "Nisha's Striker AR", damage: 29.0, interval: 0.13, range: 7_000.0, preferred: 1_800.0 };
pub const MYTHIC_VALERIA_SMG: Weapon = Weapon { name: "Valeria's Hyper SMG", damage: 17.0, interval: 0.09, range: 3_500.0, preferred: 950.0 };

/// Applies damage shield first, then health. Returns the new (health, shield).
pub fn apply_damage(health: f32, shield: f32, amount: f32) -> (f32, f32) {
    let to_shield = amount.min(shield).max(0.0);
    let to_health = (amount - to_shield).max(0.0);
    ((health - to_health).max(0.0), shield - to_shield)
}

/// The chance one shot from a bot hits, by difficulty and distance: best up close, half as good at the weapon's range. Lowered on
/// 2026-10-23 (the owner: bots were "too strong / unfair"): Normal hit 30% up close and an assault-rifle bot took a full-health
/// player down in under four seconds; a match has up to 99 of them.
pub fn hit_chance(difficulty: Difficulty, distance: f32, weapon: &Weapon) -> f32 {
    let base = match difficulty {
        Difficulty::Easy => 0.08,
        Difficulty::Normal | Difficulty::Mixed => 0.18,
        Difficulty::Hard => 0.28,
        Difficulty::NormalPro => 0.42,
        Difficulty::FncPro => 0.55,
        Difficulty::Phantom => 0.94,
    };
    let falloff = 1.0 - 0.5 * (distance / weapon.range).clamp(0.0, 1.0);
    base * falloff
}

/// How settled a bot's aim is `fighting_for` seconds into a fight: 40% of its [`hit_chance`] at first, all of it after two seconds,
/// as a player's first shots on someone they have just spotted mostly miss.
pub fn aim_settle(fighting_for: f32) -> f32 {
    0.4 + 0.6 * (fighting_for / 2.0).clamp(0.0, 1.0)
}

/// How far a bot notices the player, by difficulty.
pub fn sight_range(difficulty: Difficulty) -> f32 {
    match difficulty {
        Difficulty::Easy => 3_000.0,
        Difficulty::Normal | Difficulty::Mixed => 5_000.0,
        Difficulty::Hard => 6_500.0,
        Difficulty::NormalPro => 8_000.0,
        Difficulty::FncPro => 10_000.0,
        Difficulty::Phantom => 80_000.0,
    }
}

/// Seconds a bot needs after first seeing the player before it starts shooting.
pub fn reaction(difficulty: Difficulty) -> f32 {
    match difficulty {
        Difficulty::Easy => 1.2,
        Difficulty::Normal | Difficulty::Mixed => 0.7,
        Difficulty::Hard => 0.45,
        Difficulty::NormalPro => 0.28,
        Difficulty::FncPro => 0.18,
        Difficulty::Phantom => 0.04,
    }
}

pub fn distance(a: Vec3, b: Vec3) -> f32 {
    ((a.0 - b.0).powi(2) + (a.1 - b.1).powi(2) + (a.2 - b.2).powi(2)).sqrt()
}

pub fn distance_2d(a: (f32, f32), b: (f32, f32)) -> f32 {
    ((a.0 - b.0).powi(2) + (a.1 - b.1).powi(2)).sqrt()
}

/// Yaw in degrees from `from` towards `to`.
pub fn yaw_towards(from: Vec3, to: Vec3) -> f32 {
    (to.1 - from.1).atan2(to.0 - from.0).to_degrees().rem_euclid(360.0)
}

/// Movement speeds, units per second.
pub const WALK_SPEED: f32 = 450.0;
pub const SKYDIVE_FALL: f32 = 3_200.0;
pub const SKYDIVE_GLIDE: f32 = 1_800.0;
pub const GLIDER_FALL: f32 = 800.0;
pub const GLIDER_GLIDE: f32 = 1_400.0;
/// Height above the ground at which a skydiving bot opens its glider.
pub const GLIDER_HEIGHT: f32 = 2_500.0;
/// The steepest slope (rise over run) a bot walks up.
pub const MAX_SLOPE: f32 = 1.2;
pub const SCRAMBLE_SPEED: f32 = 250.0;
/// Eye height above the pawn's origin, for line of sight.
pub const EYE: f32 = 70.0;
/// When this few bots are left they hunt the player.
pub const HUNT_WHEN_LEFT: usize = 3;

/// How far to the side of the bus line a bot can still land: a skydive from bus height to its glider (about 5 s at
/// [`SKYDIVE_GLIDE`]) and the glide down (about 3 s at [`GLIDER_GLIDE`]), less a margin.
pub const DROP_REACH: f32 = 12_000.0;

/// Where a bot means to land and when it leaves the bus: a spot on land it can reach from the bus line, and the moment the bus
/// passes closest to it (give or take two seconds), as a player picks a spot and jumps when the bus is over it. Bots used to leave
/// at random moments in the drop window and so landed wherever the bus happened to be, far from where they were heading.
pub fn drop_plan(bus: &BusPath, ground: &dyn Ground, rng: &mut Rng) -> ((f32, f32), f32) {
    let (s, c) = bus.yaw.to_radians().sin_cos();
    let speed = bus.speed.max(1.0);
    let t_min = bus.drop_from;
    let t_max = bus.drop_until.max(t_min);
    let along = |p: (f32, f32)| (p.0 - bus.start.0) * c + (p.1 - bus.start.1) * s;
    let aside = |p: (f32, f32)| (-(p.0 - bus.start.0) * s + (p.1 - bus.start.1) * c).abs();
    let window = |p: (f32, f32)| {
        let t = along(p) / speed;
        t >= t_min && t <= t_max
    };
    let mut dest = ground.random_land(rng);
    for _ in 0..40 {
        if aside(dest) <= DROP_REACH && window(dest) {
            break;
        }
        dest = ground.random_land(rng);
    }
    let closest = (along(dest) / speed + rng.range(-2.0, 2.0)).clamp(t_min, t_max);
    (dest, bus.started_at + closest)
}

/// The bus line: a start point, a direction (yaw) and a speed; `started_at` is the match time it set off.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct BusPath {
    pub start: Vec3,
    pub yaw: f32,
    pub speed: f32,
    pub started_at: f32,
    /// The window (seconds after the start) in which anyone may jump.
    pub drop_from: f32,
    pub drop_until: f32,
    /// How long the whole flight takes (seconds after the start).
    pub duration: f32,
}

/// The island as the bus sees it (1.8.1): the map's `IslandZoneVolume` (`DefaultMapInfo_4.AircraftDropVolume`) centre, and a radius that
/// takes in the land (the baked height map's 95th percentile is ~130k).
pub const ISLAND_CENTER: (f32, f32) = (32_512.0, -24_192.0);
pub const ISLAND_RADIUS: f32 = 125_000.0;
/// How far short of the far coast (along the route) the bus drops those still on it.
pub const AUTO_DROP_MARGIN: f32 = 15_000.0;

impl BusPath {
    /// A new route for a match, like the real game's: a straight line at a random heading that crosses the island near its centre (up to
    /// 25k to either side), starting and ending 20k beyond the island; the drop window is while the bus is over the island.
    pub fn random(rng: &mut Rng, started_at: f32, height: f32, speed: f32) -> BusPath {
        let yaw = rng.range(0.0, 360.0);
        let (s, c) = yaw.to_radians().sin_cos();
        let side = rng.range(-25_000.0, 25_000.0);
        let half = ISLAND_RADIUS + 20_000.0;
        let start = (
            ISLAND_CENTER.0 - c * half - s * side,
            ISLAND_CENTER.1 - s * half + c * side,
            height,
        );
        let duration = 2.0 * half / speed;
        BusPath {
            start,
            yaw,
            speed,
            started_at,
            drop_from: 20_000.0 / speed,
            drop_until: (20_000.0 + 2.0 * ISLAND_RADIUS) / speed,
            duration,
        }
    }

    /// Trims the route to the land under it (the ground's first and last land along the line): the bus starts `LEAD` seconds before the
    /// coast, the drop window is while it is over land, and the flight ends `LEAD` seconds past the far coast. Unchanged if the line
    /// misses the land.
    pub fn fit_to_land(&mut self, ground: &dyn Ground) {
        const LEAD: f32 = 10.0;
        const STEP: f32 = 0.25;
        let original = BusPath { started_at: 0.0, ..*self };
        let over_land: Vec<f32> = (0..=(self.duration / STEP) as usize)
            .map(|i| i as f32 * STEP)
            .filter(|t| {
                let p = original.at(*t);
                ground.ground_z(p.0, p.1).is_some()
            })
            .collect();
        let (Some(first), Some(last)) = (over_land.first().copied(), over_land.last().copied()) else { return };
        let begin = (first - LEAD).max(0.0);
        self.start = original.at(begin);
        self.drop_from = first - begin;
        self.drop_until = (last - begin).max(self.drop_from);
        self.duration = (last + LEAD).min(original.duration) - begin;
    }

    /// When the bus drops whoever is still on it (seconds after it set off): a skydive's own drift short of the last land, not at it.
    /// Dropped at `drop_until` itself (the last land under the route), a player still carried forward by the bus came down past the
    /// coast, in the sea (seen three times in real 1.8.1 matches, 2026-10-23).
    pub fn auto_drop_at(&self) -> f32 {
        (self.drop_until - AUTO_DROP_MARGIN / self.speed.max(1.0)).max(self.drop_from)
    }

    pub fn at(&self, now: f32) -> Vec3 {
        let flown = (now - self.started_at).max(0.0) * self.speed;
        let (s, c) = self.yaw.to_radians().sin_cos();
        (self.start.0 + c * flown, self.start.1 + s * flown, self.start.2)
    }
}

/// The safe zone: bots walk into it, and anyone outside takes storm damage.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Zone {
    pub center: (f32, f32),
    pub radius: f32,
}

impl Zone {
    pub fn contains(&self, x: f32, y: f32) -> bool {
        distance_2d(self.center, (x, y)) <= self.radius
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum State {
    /// Riding the bus until `jump_at`.
    OnBus,
    Skydiving,
    Gliding,
    Roaming,
    /// Fighting the player; `since` is when it noticed them.
    Fighting { since: f32 },
    Dead,
}

impl State {
    pub fn in_air(self) -> bool {
        matches!(self, State::Skydiving | State::Gliding)
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Stance {
    Hold,
    Press,
    Flank,
    Evade,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Orders {
    pub move_to: (f32, f32),
    pub stance: Stance,
    pub sprint: bool,
    pub hold_fire: bool,
    pub forage: bool,
    pub climb: bool,
}

#[derive(Clone, Debug)]
pub struct Bot {
    pub id: u32,
    pub name: String,
    pub pos: Vec3,
    pub vel: Vec3,
    pub yaw: f32,
    pub health: f32,
    pub shield: f32,
    pub overshield: f32,
    pub poi_home: Option<(f32, f32)>,
    pub boss: bool,
    pub state: State,
    pub jump_at: f32,
    /// Where it is heading (on the ground: a walk target; in the air: where it wants to land).
    pub dest: (f32, f32),
    pub weapon: Weapon,
    pub inventory: Option<crate::weapons::Inventory>,
    pub materials: [u32; 3],
    pub cover_attacker: Option<u32>,
    pub next_shot: f32,
    /// Shots left in the current burst for bots without a real magazine (Windows 1.8.1); 0 starts a new burst.
    burst_left: u8,
    pub kills: u32,
    /// Which outfit it wears (an index the replication picks a character with).
    pub outfit: usize,
    /// Strafe direction while fighting: +1 or -1, flipped now and then.
    strafe: f32,
    next_strafe_flip: f32,
    /// Its two guns: one for close range, one for further out. `weapon` is whichever is in its hands.
    pub loadout: [Weapon; 2],
    /// The rarity of what it carries, from looting: 0 common, 1 uncommon, 2 rare, 3 epic, 4 legendary.
    pub tier: u8,
    /// When it next looks for loot, and when it next heals.
    next_loot: f32,
    next_heal: f32,
    /// When it was last hurt (shot or storm): no healing in the middle of a fight.
    last_hurt: f32,
    hurt: bool,
    /// A bot without a real inventory (the Windows match server's) lands with nothing, as a player does, and has its guns from this
    /// moment on (`looting_time` after landing); 0 once armed. Bots that loot real items (the browser match's) are not held back.
    pub armed_from: f32,
    /// How it carries itself, and the emote it is playing right now (`emote_until` is when it stops).
    pub personality: Personality,
    pub emote: Option<&'static str>,
    pub emote_started_at: Option<f32>,
    pub emote_until: f32,
    pub orders: Option<Orders>,
    pub attackers: Vec<Killer>,
    /// Optional team id for teammate/fill bot support (`None` = solo free-for-all).
    pub team: Option<u32>,
}

/// Seconds a bot without a real inventory spends finding its first guns after it lands, by difficulty. It used to land armed and shot
/// players who had only their pickaxe (the owner, 2026-10-23: bots "too strong / unfair", "we shouldnt land with weapons").
pub fn looting_time(difficulty: Difficulty, rng: &mut Rng) -> f32 {
    let (from, to) = match difficulty {
        Difficulty::Easy => (10.0, 18.0),
        Difficulty::Normal | Difficulty::Mixed => (6.0, 12.0),
        Difficulty::Hard => (4.5, 9.0),
        Difficulty::NormalPro => (3.5, 6.5),
        Difficulty::FncPro => (3.0, 5.0),
        Difficulty::Phantom => (1.0, 2.5),
    };
    rng.range(from, to)
}

impl Bot {
    /// Plays this bot's celebration over a player it just beat, and returns the emote it started.
    ///
    /// Only a personality with a celebration emotes, and only when it is not already emoting, so a
    /// bot that kills twice in a row does not restart the same animation. `now` is match time.
    pub fn celebrate(&mut self, now: f32) -> Option<&'static str> {
        if self.emote_until > now {
            return None;
        }
        let emote = self.personality.celebration()?;
        self.emote = Some(emote);
        self.emote_started_at = Some(now);
        self.emote_until = now + EMOTE_SECONDS;
        Some(emote)
    }

    pub fn stop_emote(&mut self) {
        self.emote = None;
        self.emote_started_at = None;
        self.emote_until = 0.0;
    }

    /// Whether it is mid-emote, which is when it stands still and does not shoot.
    pub fn emoting(&self, now: f32) -> bool {
        self.emote_until > now
    }

    pub fn armed(&self) -> bool {
        self.armed_from == 0.0 && self.inventory.as_ref().is_none_or(|inventory| inventory.using.is_none() && inventory.slots.iter().flatten().any(|slot| {
            slot.stats().ammo.is_some_and(|ammo| slot.loaded > 0 || inventory.reserve(ammo) > 0)
        }))
    }

    pub fn ready_to_heal(&self, now: f32) -> bool {
        !self.hurt && now - self.last_hurt >= HEAL_AFTER && matches!(self.state, State::Roaming)
    }

    fn fire_weapon(&mut self) -> bool {
        self.inventory.as_mut().is_none_or(|inventory| inventory.stats().ammo.is_some() && inventory.try_fire().is_some())
    }

    fn tick_inventory(&mut self, dt: f32) {
        let Some(inventory) = &mut self.inventory else { return };
        inventory.tick(dt);
        if self.state != State::Dead {
            inventory.tick_use(&mut self.health, &mut self.shield, dt);
        } else {
            inventory.using = None;
        }
    }

    pub fn alive(&self) -> bool {
        self.state != State::Dead
    }
}

/// What a player looks like to the bots. `id` tells players apart (the real client is 0; browser players get their own).
#[derive(Clone, Copy, Debug)]
pub struct Player {
    pub id: u32,
    pub pos: Vec3,
    pub alive: bool,
    /// On the ground (not riding the bus, not in the air): bots do not shoot at a player still on the bus.
    pub targetable: bool,
}

/// Who eliminated someone.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Killer {
    Player(u32),
    Bot(u32),
    Storm,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Event {
    Jumped(u32),
    GliderOpened(u32),
    Landed(u32),
    /// A bot shot at player `player`; `damage` is 0 for a miss.
    ShotPlayer { bot: u32, player: u32, damage: f32 },
    /// A bot fired at another bot (used to replicate muzzle flash / firing animation).
    ShotBot { bot: u32 },
    Eliminated { victim: u32, by: Killer },
}

pub struct Bots {
    pub bots: Vec<Bot>,
    pub difficulty: Difficulty,
    pub boss_difficulty: crate::gameplay::BossDifficulty,
    pub mixed_difficulty: bool,
    pub ch5: bool,
    pub zero_build: bool,
    fnc_pro_per_mille: u64,
    /// Picks which bots of a mixed match are FNC Pro (`difficulty_for`), so a match has its own few.
    mix_seed: u64,
    phantom_bot: Option<u32>,
    /// Bots stand still once landed, and do not fight each other (test runs).
    pub still: bool,
    pub peaceful: bool,
    pub trained_policy: bool,
    pub policy_decisions: u64,
    rng: Rng,
    next_brawl_check: f32,
    /// Most recent match time passed to `tick`, so `damage()` sets realistic `Fighting { since }` and reaction delay.
    last_now: f32,
    /// Where each player was at the last tick and how fast it was moving across the ground (id -> time, position, velocity), so a
    /// bot can tell a player who is strafing from one standing still (`policy::steadiness`).
    motion: std::collections::HashMap<u32, (f32, (f32, f32), (f32, f32))>,
    /// Optional team assignments for human players (`player_id -> team_id`).
    player_teams: std::collections::HashMap<u32, u32>,
}

/// Damage by rarity, common to legendary, as the game's own weapons step up.
pub const TIER_DAMAGE: [f32; 5] = [1.0, 1.05, 1.1, 1.15, 1.2];

/// How long a bot's celebration emote runs. Long enough to be seen over a body, short enough that
/// the bot is a target while it does it.
pub const EMOTE_SECONDS: f32 = 3.0;

/// The rarest a bot of this difficulty loots up to, and the seconds between its looting stops.
pub fn loot_cap(difficulty: Difficulty) -> (u8, f32, f32) {
    match difficulty {
        Difficulty::Easy => (1, 30.0, 50.0),
        Difficulty::Normal | Difficulty::Mixed => (3, 20.0, 40.0),
        Difficulty::Hard => (3, 16.0, 32.0),
        Difficulty::NormalPro => (4, 13.0, 26.0),
        Difficulty::FncPro => (4, 10.0, 20.0),
        Difficulty::Phantom => (4, 4.0, 8.0),
    }
}

/// How hurt (health plus shield) a bot is before it backs off to fight from further away, by difficulty.
pub fn retreat_below(difficulty: Difficulty) -> f32 {
    match difficulty {
        Difficulty::Easy => 0.0,
        Difficulty::Normal | Difficulty::Mixed => 35.0,
        Difficulty::Hard => 42.0,
        Difficulty::NormalPro => 50.0,
        Difficulty::FncPro => 60.0,
        Difficulty::Phantom => 200.0,
    }
}

/// Seconds without being hurt before a bot heals.
pub const HEAL_AFTER: f32 = 6.0;

impl Bot {
    /// Damage of one hit with the gun in its hands, at its rarity.
    pub fn hit_damage(&self) -> f32 {
        if let Some(inventory) = &self.inventory { return inventory.stats().damage }
        self.weapon.damage * TIER_DAMAGE[self.tier.min(4) as usize]
    }

    fn shot_damage(&self, distance: f32) -> f32 {
        self.inventory.as_ref().map(|inventory| inventory.stats().damage_at(distance)).unwrap_or_else(|| self.hit_damage())
    }

    /// The gun for this distance: the close-range one inside 900 units, the other beyond.
    fn pick_weapon(&mut self, distance: f32) {
        if let Some(inventory) = &mut self.inventory {
            if inventory.using.is_some() { return }
            let best = inventory.slots.iter().enumerate().filter_map(|(index, slot)| {
                let slot = slot.as_ref()?;
                let stats = slot.stats();
                let ammo = stats.ammo?;
                if slot.loaded == 0 && inventory.reserve(ammo) == 0 { return None }
                let score = stats.damage_at(distance) * stats.rate.min(5.0);
                Some((index + 1, score))
            }).max_by(|a, b| a.1.total_cmp(&b.1).then_with(|| b.0.cmp(&a.0)));
            if let Some((slot, _)) = best {
                inventory.select(slot);
                let stats = inventory.stats();
                let preferred = match inventory.current() { crate::weapons::WeaponKind::Shotgun | crate::weapons::WeaponKind::TacticalShotgun => 500.0, crate::weapons::WeaponKind::SubmachineGun => 1000.0, _ => 2000.0 };
                self.weapon = Weapon { name: stats.name, damage: stats.damage, interval: 1.0 / stats.rate, range: stats.range, preferred };
                if inventory.slot().is_some_and(|slot| slot.loaded == 0) { inventory.reload(); }
            }
            return;
        }
        let close = if self.loadout[0].preferred <= self.loadout[1].preferred { 0 } else { 1 };
        self.weapon = if distance < 900.0 { self.loadout[close] } else { self.loadout[1 - close] };
    }

    /// Between fights: loot (better rarity, shields), and heal once nothing has hurt it for a while.
    fn look_after_itself(&mut self, now: f32, difficulty: Difficulty, rng: &mut Rng) {
        if self.hurt {
            self.hurt = false;
            self.last_hurt = now;
        }
        let (cap, from, to) = loot_cap(difficulty);
        if self.next_loot == 0.0 {
            self.next_loot = now + rng.range(from * 0.5, to * 0.5);
        } else if now >= self.next_loot {
            self.next_loot = now + rng.range(from, to);
            if self.tier < cap && rng.chance(0.6) {
                self.tier += 1;
            }
            // A shield potion or a few minis, plus wood harvested along the way.
            if rng.chance(0.5) {
                self.shield = (self.shield + if rng.chance(0.4) { 50.0 } else { 25.0 }).min(100.0);
            }
            self.materials[0] = (self.materials[0] + 30).min(300);
        }
        if now - self.last_hurt >= HEAL_AFTER && now >= self.next_heal {
            let max_shield = if self.tier >= 2 { 100.0 } else { 50.0 };
            let max_hp = if self.tier >= 2 { 100.0 } else { 75.0 };
            if self.shield < max_shield && self.tier > 0 {
                let gain = if self.tier >= 2 && self.shield >= 50.0 { 50.0 } else { 25.0 };
                self.shield = (self.shield + gain).min(max_shield);
                self.next_heal = now + if gain >= 50.0 { 4.5 } else { 2.0 };
            } else if self.health < max_hp {
                let gain = if self.tier >= 2 && self.health >= 75.0 { 100.0 } else { 15.0 };
                self.health = (self.health + gain).min(max_hp);
                self.next_heal = now + if gain >= 100.0 { 6.0 } else { 3.5 };
            }
        }
    }
}

/// Per-match chance (per mille) that a 1.8.1 Mixed lobby spawns a single FNC Pro bot.
pub const FNC_PRO_PER_MILLE: u64 = 50;
pub const ONLINE_FNC_PRO_PER_MILLE: u64 = 30;

pub const MIXED_2801_FNC_PRO_LOBBY_PER_MILLE: u64 = 150;
pub const MIXED_2801_NORMAL_PRO_LOBBY_PER_MILLE: u64 = 330;
pub const MIXED_2801_NORMAL_PRO_COUNT: usize = 2;
pub const MIXED_2801_PHANTOM_LOBBY_PER_MILLE: u64 = 22;

/// How many Hard-tier slots a mixed match reserves (about 10%, at least 5, capped at 1/3).
pub fn mixed_hard_count(count: usize) -> usize {
    (count / 10).max(5).min(count / 3)
}

/// Deterministic per-slot bot tier in a Mixed match:
/// - Hard: `mixed_hard_count(count)` bots (~9.1% in a 99-bot lobby, 9 bots)
/// - FNC Pro: 1 bot in `fnc_pro_per_mille / 10.0`% of games (3.0% online, 5.0% offline Mixed)
/// - Easy: ~30.3% of remaining slots (`id % 3 == 0`)
/// - Mid (Normal): ~60.6% of remaining slots (`id % 3 != 0`)
pub fn mixed_tier_for_slot(id: u32, count: usize, fnc_pro_per_mille: u64, mix_seed: u64) -> Difficulty {
    let hard_count = mixed_hard_count(count);
    if (id as usize) <= hard_count {
        return Difficulty::Hard;
    }
    if count > hard_count {
        let mut m = mix_seed ^ 0xA076_1D64_78BD_642F;
        m = (m ^ (m >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        m = (m ^ (m >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        m ^= m >> 31;
        if m % 1000 < fnc_pro_per_mille {
            let fnc_slot = hard_count + 1 + ((m >> 16) as usize % (count - hard_count));
            if (id as usize) == fnc_slot {
                return Difficulty::FncPro;
            }
        }
    }
    if id % 3 == 0 { Difficulty::Easy } else { Difficulty::Normal }
}

fn splitmix64(mut x: u64) -> u64 {
    x = (x ^ (x >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
    x = (x ^ (x >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
    x ^ (x >> 31)
}

fn mixed_2801_special_slot(count: usize, hard_count: usize, mix_seed: u64, salt: u64, skip: usize) -> usize {
    let span = count.saturating_sub(hard_count).max(1);
    let mut slot = hard_count + 1 + ((splitmix64(mix_seed ^ salt) >> 16) as usize % span);
    if slot == skip {
        slot = hard_count + 1 + (slot - hard_count) % span;
        if slot == skip {
            slot = if slot < count { slot + 1 } else { hard_count + 1 };
        }
    }
    slot.min(count).max(hard_count + 1)
}

pub fn mixed_2801_phantom_bot_id(count: usize, mix_seed: u64) -> Option<u32> {
    let hard_count = mixed_hard_count(count);
    if count <= hard_count {
        return None;
    }
    let roll = splitmix64(mix_seed ^ 0x51AC_1EF0_8642_0B59);
    if roll % 1000 >= MIXED_2801_PHANTOM_LOBBY_PER_MILLE {
        return None;
    }
    let mut skip = 0usize;
    let fnc_roll = splitmix64(mix_seed ^ 0xA076_1D64_78BD_642F);
    if fnc_roll % 1000 < MIXED_2801_FNC_PRO_LOBBY_PER_MILLE {
        skip = hard_count + 1 + ((fnc_roll >> 16) as usize % (count - hard_count));
    }
    let slot = mixed_2801_special_slot(count, hard_count, mix_seed, 0x9E37_79B9_7F4A_7C15, skip);
    Some(slot as u32)
}

pub fn mixed_2801_tier_for_slot(id: u32, count: usize, mix_seed: u64) -> Difficulty {
    let hard_count = mixed_hard_count(count);
    if (id as usize) <= hard_count {
        return Difficulty::Hard;
    }
    let mut fnc_slot = 0usize;
    if count > hard_count {
        let m = splitmix64(mix_seed ^ 0xA076_1D64_78BD_642F);
        if m % 1000 < MIXED_2801_FNC_PRO_LOBBY_PER_MILLE {
            fnc_slot = hard_count + 1 + ((m >> 16) as usize % (count - hard_count));
            if (id as usize) == fnc_slot {
                return Difficulty::FncPro;
            }
        }
    }
    let phantom_slot = mixed_2801_phantom_bot_id(count, mix_seed).unwrap_or(0) as usize;
    if count > hard_count + MIXED_2801_NORMAL_PRO_COUNT + usize::from(phantom_slot != 0) {
        let np = splitmix64(mix_seed ^ 0xC2B2_AE3D_27D4_EB4F);
        if np % 1000 < MIXED_2801_NORMAL_PRO_LOBBY_PER_MILLE {
            let skip = if phantom_slot != 0 { phantom_slot } else { fnc_slot };
            let mut first = mixed_2801_special_slot(count, hard_count, mix_seed, 0x1656_67B1_9E37_79F9, skip);
            if first == fnc_slot || first == phantom_slot {
                first = mixed_2801_special_slot(count, hard_count, mix_seed, 0x243F_6A88_85A3_08D3, fnc_slot);
            }
            let mut second = mixed_2801_special_slot(count, hard_count, mix_seed, 0x85EB_CA77_C2B2_AE63, first);
            if second == fnc_slot || second == phantom_slot || second == first {
                for cand in (hard_count + 1)..=count {
                    if cand != fnc_slot && cand != phantom_slot && cand != first {
                        second = cand;
                        break;
                    }
                }
            }
            if (id as usize) == first || ((id as usize) == second && second != first) {
                return Difficulty::NormalPro;
            }
        }
    }
    if id % 3 == 0 { Difficulty::Easy } else { Difficulty::Normal }
}

/// Chapter 5 Season 1 (`28.01`) Society Boss NPC specifications (authentic season behavior: high HP/shield,
/// active shield regeneration out of combat, Mythic weapon, and Society Medallion).
pub struct SocietyBossSpec {
    pub name: &'static str,
    pub poi: &'static str,
    pub mythic_weapon: &'static str,
    pub medallion: &'static str,
    pub base_health: f32,
    pub base_shield: f32,
    pub shield_regen_per_sec: f32,
}

pub const SOCIETY_BOSSES_2801: [SocietyBossSpec; 5] = [
    SocietyBossSpec {
        name: "Oscar",
        poi: "Lavish Lair",
        mythic_weapon: "Oscar's Frenzy Auto Shotgun",
        medallion: "Oscar's Society Medallion",
        base_health: 600.0,
        base_shield: 400.0,
        shield_regen_per_sec: 18.0,
    },
    SocietyBossSpec {
        name: "Peter Griffin",
        poi: "Snooty Steppes",
        mythic_weapon: "Peter Griffin's Hammer Pump Shotgun",
        medallion: "Peter Griffin's Society Medallion",
        base_health: 600.0,
        base_shield: 400.0,
        shield_regen_per_sec: 18.0,
    },
    SocietyBossSpec {
        name: "Montague",
        poi: "Grand Glacier",
        mythic_weapon: "Montague's Enforcer AR",
        medallion: "Montague's Society Medallion",
        base_health: 600.0,
        base_shield: 400.0,
        shield_regen_per_sec: 18.0,
    },
    SocietyBossSpec {
        name: "Nisha",
        poi: "Fencing Fields",
        mythic_weapon: "Nisha's Striker AR",
        medallion: "Nisha's Society Medallion",
        base_health: 600.0,
        base_shield: 400.0,
        shield_regen_per_sec: 18.0,
    },
    SocietyBossSpec {
        name: "Valeria",
        poi: "Reckless Railways",
        mythic_weapon: "Valeria's Hyper SMG",
        medallion: "Valeria's Society Medallion",
        base_health: 600.0,
        base_shield: 400.0,
        shield_regen_per_sec: 18.0,
    },
];

/// Chapter 5 Season 1 named-location centers, in the same units as `map-actors-28.01.json`.
pub fn society_poi_xy(poi: &str) -> Option<(f32, f32)> {
    match poi {
        "Lavish Lair" => Some((66_000.0, 10_000.0)),
        "Snooty Steppes" => Some((-48_000.0, -76_000.0)),
        "Grand Glacier" => Some((5_000.0, 92_000.0)),
        "Fencing Fields" => Some((-34_000.0, -12_000.0)),
        "Reckless Railways" => Some((18_000.0, 34_000.0)),
        _ => None,
    }
}

/// Builds the match bot-fill roster served by `/api/game/v2/matchmaking/bots`.
/// Online (VPS) mode always fills remaining slots to 100 using Mixed difficulty and authentic Season behavior for Society Boss NPCs.
/// Offline/local/private mode honors `local_settings` and `boss_difficulty`.
pub fn build_bot_roster(
    human_players: u32,
    online: bool,
    local_settings: crate::gameplay::BotSettings,
    boss_difficulty: crate::gameplay::BossDifficulty,
    mix_seed: u64,
) -> serde_json::Value {
    let humans = human_players.clamp(1, 100);
    let effective_boss = if online { crate::gameplay::BossDifficulty::Insane } else { boss_difficulty };
    let (mode, effective_diff, bot_count) = if online {
        ("online", Difficulty::Mixed, 100u32.saturating_sub(humans))
    } else if !local_settings.enabled {
        ("offline", local_settings.difficulty, 0u32)
    } else {
        (
            "offline",
            local_settings.difficulty,
            local_settings.count.min(100u32.saturating_sub(humans)),
        )
    };
    let mixed = effective_diff == Difficulty::Mixed;
    let count_usize = bot_count as usize;
    let (mut easy, mut normal, mut normal_pro, mut hard, mut fnc_pro) = (0u32, 0u32, 0u32, 0u32, 0u32);
    let mut bots = Vec::with_capacity(count_usize);
    for id in 1..=bot_count {
        let tier = if mixed {
            if online && mixed_2801_phantom_bot_id(count_usize, mix_seed) == Some(id) {
                Difficulty::Phantom
            } else {
                mixed_2801_tier_for_slot(id, count_usize, mix_seed)
            }
        } else {
            effective_diff
        };
        match tier {
            Difficulty::Easy => easy += 1,
            Difficulty::Normal | Difficulty::Mixed | Difficulty::Phantom => normal += 1,
            Difficulty::NormalPro => normal_pro += 1,
            Difficulty::Hard => hard += 1,
            Difficulty::FncPro => fnc_pro += 1,
        }
        bots.push(serde_json::json!({
            "id": id,
            "name": bot_name(id),
            "tier": tier.word(),
        }));
    }
    serde_json::json!({
        "mode": mode,
        "hosting": if online { "vps" } else { "local" },
        "difficulty": effective_diff.word(),
        "seed": mix_seed,
        "totalPlayers": humans + bot_count,
        "humanPlayers": humans,
        "botCount": bot_count,
        "counts": {
            "easy": easy,
            "normal": normal,
            "normal_pro": normal_pro,
            "hard": hard,
            "fnc_pro": fnc_pro,
        },
        "spawnRates": if mixed && bot_count > 0 {
            let hard_pct = ((mixed_hard_count(count_usize) as f64 / count_usize as f64) * 1000.0).round() / 10.0;
            let rest_pct = (100.0 - hard_pct).max(0.0);
            let easy_pct = ((rest_pct / 3.0) * 10.0).round() / 10.0;
            let mid_pct = ((rest_pct - easy_pct) * 10.0).round() / 10.0;
            serde_json::json!({
                "easyPercent": easy_pct,
                "midPercent": mid_pct,
                "hardPercent": hard_pct,
                "normalProPerGamePercent": (MIXED_2801_NORMAL_PRO_LOBBY_PER_MILLE as f64) / 10.0,
                "fncProPerGamePercent": (MIXED_2801_FNC_PRO_LOBBY_PER_MILLE as f64) / 10.0,
            })
        } else {
            serde_json::json!({
                "fixedDifficulty": effective_diff.word(),
                "sharePercent": if bot_count > 0 { 100.0 } else { 0.0 },
            })
        },
        "bossDifficulty": effective_boss.word(),
        "bossCombatTier": effective_boss.combat_tier().word(),
        "bosses": SOCIETY_BOSSES_2801.iter().map(|b| {
            let (hp_scale, regen_scale) = match effective_boss {
                crate::gameplay::BossDifficulty::Easy => (0.40f32, 0.25f32),
                crate::gameplay::BossDifficulty::Hard => (0.70, 0.50),
                crate::gameplay::BossDifficulty::Insane => (1.0, 1.0),
            };
            serde_json::json!({
                "name": b.name,
                "poi": b.poi,
                "mythicWeapon": b.mythic_weapon,
                "medallion": b.medallion,
                "health": (b.base_health * hp_scale).round() as u32,
                "shield": (b.base_shield * hp_scale).round() as u32,
                "shieldRegenPerSec": (b.shield_regen_per_sec * regen_scale).round() as u32,
                "difficulty": effective_boss.word(),
            })
        }).collect::<Vec<_>>(),
        "bots": bots,
    })
}

pub fn bot_name(id: u32) -> String {
    identity::username(id)
}

pub use identity::Personality;

impl Bots {
    /// `count` bots on the bus, each with a jump time inside the bus's drop window, a weapon and an outfit index below `outfits`.
    pub fn new(count: u32, difficulty: Difficulty, seed: u64, bus: &BusPath, outfits: usize, ground: &dyn Ground) -> Self {
        let mut rng = Rng::new(seed);
        let bots = (1..=count)
            .map(|id| {
                let (dest, jump_at) = drop_plan(bus, ground, &mut rng);
                let weapon = BOT_WEAPONS[rng.below(BOT_WEAPONS.len())];
                // A second gun for the other range: a shotgun with a rifle or SMG, a rifle with a shotgun.
                let other = if weapon.name == PUMP_SHOTGUN.name { if rng.chance(0.5) { ASSAULT_RIFLE } else { SMG } } else { PUMP_SHOTGUN };
                Bot {
                    id,
                    name: bot_name(id),
                    pos: bus.start,
                    vel: (0.0, 0.0, 0.0),
                    yaw: bus.yaw,
                    health: 100.0,
                    shield: 0.0,
                    overshield: 0.0,
                    poi_home: None,
                    boss: false,
                    state: State::OnBus,
                    jump_at,
                    dest,
                    weapon,
                    inventory: None,
                    materials: [0; 3],
                    cover_attacker: None,
                    next_shot: 0.0,
                    burst_left: 0,
                    kills: 0,
                    outfit: rng.below(outfits.max(1)),
                    strafe: if rng.chance(0.5) { 1.0 } else { -1.0 },
                    next_strafe_flip: 0.0,
                    loadout: [weapon, other],
                    tier: 0,
                    next_loot: 0.0,
                    next_heal: 0.0,
                    last_hurt: f32::NEG_INFINITY,
                    hurt: false,
                    armed_from: 0.0,
                    personality: Personality::for_id(id),
                    emote: None,
                    emote_started_at: None,
                    emote_until: 0.0,
                    orders: None,
                    attackers: Vec::new(),
                    team: None,
                }
            })
            .collect();
        // Mixed is not a tier of its own: each bot gets one (`difficulty_for`), around Normal.
        let mixed = difficulty == Difficulty::Mixed;
        let difficulty = if mixed { Difficulty::Normal } else { difficulty };
        Bots { bots, difficulty, boss_difficulty: crate::gameplay::BossDifficulty::Insane, mixed_difficulty: mixed, ch5: false, zero_build: false, fnc_pro_per_mille: FNC_PRO_PER_MILLE, mix_seed: seed, phantom_bot: None, rng, next_brawl_check: 0.0, last_now: 0.0, motion: Default::default(), player_teams: Default::default(), still: std::env::var("RETRORA_GS_BOTS_STILL").as_deref() == Ok("1"), peaceful: std::env::var("RETRORA_GS_BOTS_PEACEFUL").as_deref() == Ok("1"), trained_policy: std::env::var("RETRORA_WEB_BOT_POLICY").as_deref() != Ok("0"), policy_decisions: 0 }
    }

    pub fn set_player_team(&mut self, player_id: u32, team: Option<u32>) {
        match team {
            Some(t) => { self.player_teams.insert(player_id, t); }
            None => { self.player_teams.remove(&player_id); }
        }
    }

    pub fn set_bot_team(&mut self, bot_id: u32, team: Option<u32>) {
        if let Some(bot) = self.bots.iter_mut().find(|b| b.id == bot_id) {
            bot.team = team;
        }
    }

    pub fn is_teammate_of_player(&self, bot: &Bot, player_id: u32) -> bool {
        matches!((bot.team, self.player_teams.get(&player_id).copied()), (Some(bt), Some(pt)) if bt == pt)
    }

    pub fn configure_rules(&mut self, ch5: bool, zero_build: bool) {
        self.ch5 = ch5;
        self.zero_build = ch5 && zero_build;
        for bot in &mut self.bots {
            bot.overshield = if self.zero_build && bot.alive() { 50.0 } else { 0.0 };
        }
    }

    pub fn use_online_difficulty(&mut self) {
        self.mixed_difficulty = true;
        self.boss_difficulty = crate::gameplay::BossDifficulty::Insane;
        self.fnc_pro_per_mille = ONLINE_FNC_PRO_PER_MILLE;
        if self.ch5 {
            self.phantom_bot = mixed_2801_phantom_bot_id(self.bots.len(), self.mix_seed);
        }
    }

    pub fn hard_count(&self) -> usize {
        mixed_hard_count(self.bots.len())
    }

    /// The tier of one bot in a mixed match.
    ///
    /// The owner's shape (2026-11-26): "mixed mode usually only has easy and normal bots maybe 5 or
    /// more hard bots and a 1 or 5% chance to have a fnc pro in the game". So the Hard bots are a
    /// fixed handful at the front of the list rather than a share of the lobby, the rest are easy
    /// and normal with normal the more common of the two, and FNC Pro is a per-mille chance.
    pub fn difficulty_for(&self, id: u32) -> Difficulty {
        if self.bots.iter().any(|b| b.id == id && b.boss) {
            return self.boss_difficulty.combat_tier();
        }
        if !self.mixed_difficulty {
            return self.difficulty;
        }
        if self.phantom_bot == Some(id) {
            return Difficulty::Phantom;
        }
        if self.ch5 {
            return mixed_2801_tier_for_slot(id, self.bots.len(), self.mix_seed);
        }
        mixed_tier_for_slot(id, self.bots.len(), self.fnc_pro_per_mille, self.mix_seed)
    }

    pub fn alive(&self) -> usize {
        self.bots.iter().filter(|b| b.alive()).count()
    }

    pub fn get(&self, id: u32) -> Option<&Bot> {
        self.bots.iter().find(|b| b.id == id)
    }

    /// One step of the match for every bot. `now` is the match time, `dt` the seconds since the last step.
    pub fn tick(&mut self, now: f32, dt: f32, bus: &BusPath, ground: &dyn Ground, players: &[Player], zone: Option<Zone>) -> Vec<Event> {
        self.last_now = now;
        let mut events = Vec::new();
        // The last few bots go looking for the player, so a match cannot stall with everyone hiding.
        let hunt = self.alive() <= HUNT_WHEN_LEFT;
        for p in players {
            let here = (p.pos.0, p.pos.1);
            let velocity = match self.motion.get(&p.id) {
                // A jump of more than a second, or a speed no player has, is a teleport or a gap in the data, not a run.
                Some(&(then, there, _)) if now > then && now - then <= 1.0 => {
                    let v = ((here.0 - there.0) / (now - then), (here.1 - there.1) / (now - then));
                    if v.0.hypot(v.1) > 6_000.0 { (0.0, 0.0) } else { v }
                }
                _ => (0.0, 0.0),
            };
            self.motion.insert(p.id, (now, here, velocity));
        }
        for i in 0..self.bots.len() {
            let difficulty = self.difficulty_for(self.bots[i].id);
            let rng = &mut self.rng;
            let bot = &mut self.bots[i];
            bot.tick_inventory(dt);
            match bot.state {
                State::Dead => {}
                State::OnBus => {
                    bot.pos = bus.at(now);
                    if now >= bot.jump_at {
                        bot.state = State::Skydiving;
                        events.push(Event::Jumped(bot.id));
                    }
                }
                State::Skydiving | State::Gliding => {
                    let gliding = bot.state == State::Gliding;
                    let (fall, glide) = if gliding { (GLIDER_FALL, GLIDER_GLIDE) } else { (SKYDIVE_FALL, SKYDIVE_GLIDE) };
                    let to = (bot.dest.0 - bot.pos.0, bot.dest.1 - bot.pos.1);
                    let len = (to.0 * to.0 + to.1 * to.1).sqrt();
                    let step = (glide * dt).min(len);
                    let (dx, dy) = if len > 1.0 { (to.0 / len * step, to.1 / len * step) } else { (0.0, 0.0) };
                    if len > 1.0 {
                        bot.yaw = to.1.atan2(to.0).to_degrees().rem_euclid(360.0);
                    }
                    bot.pos = (bot.pos.0 + dx, bot.pos.1 + dy, bot.pos.2 - fall * dt);
                    bot.vel = (dx / dt.max(1e-3), dy / dt.max(1e-3), -fall);
                    let floor = ground.ground_z(bot.pos.0, bot.pos.1);
                    if !gliding && floor.map(|g| bot.pos.2 <= g + GLIDER_HEIGHT).unwrap_or(bot.pos.2 <= GLIDER_HEIGHT) {
                        bot.state = State::Gliding;
                        events.push(Event::GliderOpened(bot.id));
                    }
                    if let Some(g) = floor {
                        if bot.pos.2 <= g {
                            bot.pos.2 = g;
                            bot.vel = (0.0, 0.0, 0.0);
                            bot.state = State::Roaming;
                            if bot.inventory.is_none() {
                                bot.armed_from = now + looting_time(difficulty, rng);
                            }
                            bot.dest = pick_destination(rng, ground, zone);
                            events.push(Event::Landed(bot.id));
                        }
                    } else if bot.pos.2 < -1_000.0 {
                        // Over water all the way down: put it on the nearest land it was aiming for.
                        let (x, y) = bot.dest;
                        bot.pos = (x, y, ground.ground_z(x, y).unwrap_or(0.0));
                        bot.state = State::Roaming;
                        if bot.inventory.is_none() {
                            bot.armed_from = now + looting_time(difficulty, rng);
                        }
                        bot.dest = pick_destination(rng, ground, zone);
                        events.push(Event::Landed(bot.id));
                    }
                }
                State::Roaming | State::Fighting { .. } => {
                    if bot.armed_from != 0.0 && now >= bot.armed_from {
                        bot.armed_from = 0.0;
                        if bot.inventory.is_none() && bot.materials[0] == 0 {
                            bot.materials[0] = 30;
                        }
                    }
                    if bot.emote_until > 0.0 && now >= bot.emote_until {
                        bot.stop_emote();
                    }
                    if zone.is_some_and(|z| !z.contains(bot.pos.0, bot.pos.1)) && bot.emoting(now) {
                        bot.stop_emote();
                    }
                    if bot.emoting(now) {
                        bot.vel = (0.0, 0.0, 0.0);
                        continue;
                    }
                    // Notice the nearest hostile player it can see (teammates are never targeted).
                    let player_teams = &self.player_teams;
                    let is_friendly_player = |pid: u32| matches!((bot.team, player_teams.get(&pid).copied()), (Some(bt), Some(pt)) if bt == pt);
                    let sees = players
                        .iter()
                        .filter(|p| p.alive && p.targetable && !is_friendly_player(p.id) && bot.armed() && bot.orders.is_none_or(|orders| !orders.hold_fire))
                        .filter(|p| distance(bot.pos, p.pos) <= sight_range(difficulty))
                        .min_by(|a, b| distance(bot.pos, a.pos).total_cmp(&distance(bot.pos, b.pos)))
                        .filter(|p| {
                            difficulty == Difficulty::Phantom || ground.line_of_sight(eye(bot.pos), eye(p.pos))
                        })
                        .copied();
                    match (bot.state, sees) {
                        (State::Roaming, Some(_)) => {
                            bot.state = State::Fighting { since: now };
                            bot.next_shot = now + if bot.boss { 0.18 } else { reaction(difficulty) };
                        }
                        (State::Fighting { .. }, None) => {
                            bot.state = State::Roaming;
                            bot.burst_left = 0;
                        }
                        _ => {}
                    }
                    // The storm overrides a walk that leads outside the zone; 1.8.1 bots in the storm aim for the near side.
                    if let Some(z) = zone {
                        if !z.contains(bot.dest.0, bot.dest.1) {
                            bot.dest = if !self.ch5 && !z.contains(bot.pos.0, bot.pos.1) {
                                pick_zone_entry(bot.pos, z, ground, rng)
                            } else {
                                pick_destination(rng, ground, zone)
                            };
                        }
                    }
                    if hunt && bot.state == State::Roaming && bot.armed() {
                        if let Some(p) = players.iter().filter(|p| p.alive && p.targetable && !is_friendly_player(p.id)).min_by(|a, b| distance(bot.pos, a.pos).total_cmp(&distance(bot.pos, b.pos))) {
                            bot.dest = (p.pos.0, p.pos.1);
                        }
                    }
                    // Teammate bots with no explicit orders stay near their closest alive human teammate.
                    if bot.team.is_some() && bot.state == State::Roaming && bot.orders.is_none() {
                        if let Some(mate) = players
                            .iter()
                            .filter(|p| p.alive && p.targetable && is_friendly_player(p.id))
                            .min_by(|a, b| distance(bot.pos, a.pos).total_cmp(&distance(bot.pos, b.pos)))
                        {
                            let d_mate = distance_2d((bot.pos.0, bot.pos.1), (mate.pos.0, mate.pos.1));
                            if d_mate > 900.0 {
                                let angle = (bot.id as f32) * 2.1;
                                bot.dest = (mate.pos.0 + angle.cos() * 450.0, mate.pos.1 + angle.sin() * 450.0);
                            }
                        }
                    }
                    if let Some(orders) = bot.orders {
                        bot.dest = orders.move_to;
                    }
                    if bot.hurt {
                        bot.hurt = false;
                        bot.last_hurt = now;
                    }
                    if self.zero_build && now - bot.last_hurt >= 6.5 && bot.overshield < 50.0 {
                        bot.overshield = (bot.overshield + 10.0 * dt).min(50.0);
                    }
                    if bot.boss && bot.orders.is_none() && now - bot.last_hurt >= 5.0 && bot.shield < 50.0 {
                        bot.shield = (bot.shield + 3.0 * dt).min(50.0);
                    }
                    if !bot.boss && bot.state == State::Roaming && bot.inventory.is_none() && bot.armed_from == 0.0 && bot.orders.is_none_or(|orders| orders.forage) {
                        bot.look_after_itself(now, difficulty, rng);
                    }
                    let mut want = bot.dest;
                    let mut tactical_sprint = self.ch5 && zone.is_some_and(|z| !z.contains(bot.pos.0, bot.pos.1));
                    tactical_sprint |= bot.orders.is_some_and(|orders| orders.sprint);
                    if let (State::Fighting { since }, Some(p)) = (bot.state, sees) {
                        let d = distance(bot.pos, p.pos);
                        let prev_weapon = bot.weapon.name;
                        bot.yaw = yaw_towards(bot.pos, p.pos);
                        bot.pick_weapon(d);
                        if bot.weapon.name != prev_weapon {
                            bot.burst_left = 0;
                        }
                        if now >= bot.next_strafe_flip {
                            bot.strafe = -bot.strafe;
                            let flip_scale = match bot.personality {
                                Personality::Sweaty => 0.65,
                                Personality::Goofy => 1.35,
                                _ => 1.0,
                            };
                            let (lo, hi) = if self.zero_build { (0.45, 1.1) } else { (0.8, 2.0) };
                            bot.next_strafe_flip = now + rng.range(lo, hi) * flip_scale;
                        }
                        // Close in or back off towards the weapon's preferred range, strafing sideways.
                        let (s, c) = bot.yaw.to_radians().sin_cos();
                        // Badly hurt, it backs away while it shoots, as a player would before healing.
                        let retreat_adjust = match bot.personality {
                            Personality::Sweaty => -15.0,
                            Personality::Toxic => -10.0,
                            _ => 0.0,
                        };
                        let retreating = bot.health + bot.shield + bot.overshield < (retreat_below(difficulty) + retreat_adjust).max(20.0);
                        if self.ch5 && retreating { tactical_sprint = true; }
                        let preferred = bot.weapon.preferred * match bot.personality {
                            Personality::Sweaty => 0.75,
                            Personality::Toxic => 0.85,
                            Personality::Goofy => 1.15,
                            Personality::Chill => 1.0,
                        };
                        let along = if retreating { -1.0 } else if d > preferred * 1.2 { 1.0 } else if d < preferred * 0.6 { -1.0 } else { 0.0 };
                        let ammunition = bot.inventory.as_ref().and_then(|inventory| inventory.slot().map(|slot| slot.loaded as f32 / inventory.stats().magazine.max(1) as f32)).unwrap_or(1.0);
                        let features = policy::features(d, preferred, bot.weapon.range, bot.health, bot.shield + bot.overshield, ammunition, ((now - since) / reaction(difficulty).max(0.01)).clamp(0.0, 1.0), now - bot.last_hurt);
                        let learned = self.trained_policy.then(|| policy::infer(&features)).flatten().and_then(|action| policy::movement(action, bot.strafe));
                        if learned.is_some() { self.policy_decisions += 1; }
                        let default_across = if d > bot.weapon.range { 0.0 } else { bot.strafe };
                        let [learned_along, learned_across] = learned.unwrap_or([along, default_across]);
                        let across = if d > bot.weapon.range { 0.0 } else { learned_across };
                        let along = if retreating { learned_along.min(-1.0) }
                            else if d > preferred * 1.2 { learned_along.max(1.0) }
                            else if d < preferred * 0.6 { learned_along.min(-1.0) }
                            else { learned_along.clamp(-0.2, 0.2) };
                        want = (bot.pos.0 + (c * along - s * across) * 500.0, bot.pos.1 + (s * along + c * across) * 500.0);
                        if let Some(orders) = bot.orders {
                            want = ordered_step(bot, &orders, (s, c), d, preferred, want);
                        }
                        if now >= bot.next_shot && d <= bot.weapon.range && bot.fire_weapon() {
                            bot.next_shot = now + next_shot_delay(bot, difficulty, rng);
                            let target_velocity = self.motion.get(&p.id).map_or((0.0, 0.0), |m| m.2);
                            let across = policy::across_speed([bot.pos.0, bot.pos.1], [p.pos.0, p.pos.1], [target_velocity.0, target_velocity.1]);
                            let steady = if bot.boss {
                                policy::steadiness(bot.vel.0.hypot(bot.vel.1), across).max(0.75)
                            } else {
                                policy::steadiness(bot.vel.0.hypot(bot.vel.1), across)
                            };
                            let settle = if difficulty == Difficulty::Phantom {
                                1.0
                            } else if bot.boss {
                                0.75 + 0.25 * ((now - since) / 1.0).clamp(0.0, 1.0)
                            } else {
                                aim_settle(now - since)
                            };
                            let effective_diff = if bot.boss && self.boss_difficulty == crate::gameplay::BossDifficulty::Insane {
                                Difficulty::FncPro
                            } else {
                                difficulty
                            };
                            let hit = rng.chance(hit_chance(effective_diff, d, &bot.weapon) * settle * steady);
                            events.push(Event::ShotPlayer { bot: bot.id, player: p.id, damage: if hit { bot.shot_damage(d) } else { 0.0 } });
                        }
                    }
                    // Test runs (`RETRORA_GS_BOTS_STILL=1`): bots stand where they landed, so a shot at one can be aimed.
                    let healing = bot.inventory.as_ref().is_some_and(|inventory| inventory.using.is_some());
                    let arrived = if healing && !self.ch5 {
                        bot.vel = (0.0, 0.0, 0.0);
                        false
                    } else if self.still {
                        true
                    } else {
                        let speed = if healing { 220.0 } else if tactical_sprint { 660.0 } else { WALK_SPEED };
                        let before = bot.pos;
                        let arrived = walk_at(bot, want, speed, dt, ground, !self.ch5);
                        if bot.orders.is_some_and(|orders| orders.climb) && bot.pos == before {
                            scramble(bot, want, dt, ground);
                        }
                        arrived
                    };
                    if bot.state == State::Roaming && arrived {
                        if let Some(home) = bot.poi_home.filter(|h| !hunt && zone.is_none_or(|z| z.contains(h.0, h.1))) {
                            bot.dest = pick_patrol(rng, ground, home, 2_500.0);
                        } else {
                            bot.dest = pick_destination(rng, ground, zone);
                        }
                    }
                }
            }
        }
        // Test runs (`RETRORA_GS_BOTS_PEACEFUL=1`): bots leave each other alone, so they can be looked at.
        if now >= self.next_brawl_check && !self.peaceful {
            self.next_brawl_check = now + 0.1;
            events.extend(self.brawl(ground, now));
        }
        events
    }

    /// The storm's damage to every bot outside the safe zone for `dt` seconds.
    pub fn storm_damage(&mut self, zone: Zone, per_second: f32, dt: f32) -> Vec<Event> {
        let outside: Vec<u32> = self
            .bots
            .iter()
            .filter(|b| b.alive() && !b.state.in_air() && b.state != State::OnBus && !zone.contains(b.pos.0, b.pos.1))
            .map(|b| b.id)
            .collect();
        outside.into_iter().filter_map(|id| self.damage(id, per_second * dt, Killer::Storm)).collect()
    }

    fn brawl(&mut self, ground: &dyn Ground, now: f32) -> Vec<Event> {
        let mut events = Vec::new();
        let candidates: Vec<usize> = (0..self.bots.len())
            .filter(|&i| matches!(self.bots[i].state, State::Roaming | State::Fighting { .. }))
            .collect();
        for &i in &candidates {
            let difficulty = self.difficulty_for(self.bots[i].id);
            let attacker = &self.bots[i];
            // Never snap away from a live player duel (or freeze mid-gunfight to celebrate a bot kill).
            if attacker.state != State::Roaming
                || !attacker.armed()
                || attacker.emoting(now)
                || attacker.orders.is_some_and(|o| o.hold_fire)
                || now < attacker.next_shot
            {
                continue;
            }
            let attacker_team = attacker.team;
            let target = candidates.iter().copied().filter(|&j| j != i && self.bots[j].alive())
                .filter(|&j| !matches!((attacker_team, self.bots[j].team), (Some(a), Some(b)) if a == b))
                .filter(|&j| distance(attacker.pos, self.bots[j].pos) <= attacker.weapon.range.min(sight_range(difficulty)))
                .filter(|&j| ground.line_of_sight(eye(attacker.pos), eye(self.bots[j].pos)))
                .min_by(|&a, &b| distance(attacker.pos, self.bots[a].pos).total_cmp(&distance(attacker.pos, self.bots[b].pos)));
            let Some(j) = target else { continue };
            if attacker.next_shot == 0.0 {
                self.bots[i].next_shot = now + reaction(difficulty);
                continue;
            }
            let (attacker_id, victim_id) = (attacker.id, self.bots[j].id);
            let apart = distance(self.bots[i].pos, self.bots[j].pos);
            self.bots[i].pick_weapon(apart);
            if !self.bots[i].fire_weapon() { continue }
            let attacker = &self.bots[i];
            let damage = attacker.shot_damage(apart);
            let (target, shooter) = (&self.bots[j], attacker);
            let across = policy::across_speed([shooter.pos.0, shooter.pos.1], [target.pos.0, target.pos.1], [target.vel.0, target.vel.1]);
            let chance = hit_chance(difficulty, distance(attacker.pos, self.bots[j].pos), &attacker.weapon) * policy::steadiness(shooter.vel.0.hypot(shooter.vel.1), across);
            let burst_delay = if self.bots[i].inventory.is_none() {
                next_shot_delay(&mut self.bots[i], difficulty, &mut self.rng)
            } else {
                self.bots[i].weapon.interval.max(reaction(difficulty)) * self.rng.range(1.0, 1.6)
            };
            self.bots[i].next_shot = now + burst_delay;
            self.bots[i].yaw = yaw_towards(self.bots[i].pos, self.bots[j].pos);
            events.push(Event::ShotBot { bot: attacker_id });
            if self.rng.chance(chance) {
                if let Some(event) = self.damage(victim_id, damage, Killer::Bot(attacker_id)) {
                    self.bots[i].kills += 1;
                    self.bots[i].celebrate(now);
                    events.push(event);
                }
            }
        }
        events
    }

    /// Damage to one bot (from the player or the storm). Returns the elimination when it dies.
    pub fn damage(&mut self, id: u32, amount: f32, by: Killer) -> Option<Event> {
        let difficulty = self.difficulty_for(id);
        let now = self.last_now;
        let bot = self.bots.iter_mut().find(|b| b.id == id && b.alive())?;
        let remaining = if !matches!(by, Killer::Storm) && bot.overshield > 0.0 {
            let absorbed = amount.min(bot.overshield).max(0.0);
            bot.overshield -= absorbed;
            (amount - absorbed).max(0.0)
        } else {
            amount
        };
        let (h, s) = apply_damage(bot.health, bot.shield, remaining);
        bot.health = h;
        bot.shield = s;
        bot.hurt = true;
        if bot.orders.is_some() && !matches!(by, Killer::Storm) && !bot.attackers.contains(&by) {
            bot.attackers.push(by);
        }
        bot.stop_emote();
        if h > 0.0 {
            if amount > 0.0 {
                if let Killer::Bot(attacker) = by { bot.cover_attacker = Some(attacker); }
            }
            // Shot by the player: it fights back at once, using the real match time so aim settles instead of snapping to 100%.
            if matches!(by, Killer::Player(_)) && !matches!(bot.state, State::Fighting { .. }) && !bot.state.in_air() && bot.state != State::OnBus {
                bot.state = State::Fighting { since: now };
                bot.next_shot = bot.next_shot.max(now + reaction(difficulty));
                bot.burst_left = 0;
            }
            return None;
        }
        bot.state = State::Dead;
        Some(Event::Eliminated { victim: id, by })
    }
}

fn ordered_step(bot: &Bot, orders: &Orders, facing: (f32, f32), distance: f32, preferred: f32, default: (f32, f32)) -> (f32, f32) {
    let (s, c) = facing;
    let toward = |along: f32, across: f32| (bot.pos.0 + (c * along - s * across) * 500.0, bot.pos.1 + (s * along + c * across) * 500.0);
    match orders.stance {
        Stance::Hold => default,
        Stance::Evade => orders.move_to,
        Stance::Press if distance > preferred * 0.5 => toward(1.0, bot.strafe * 0.25),
        Stance::Press => toward(0.0, bot.strafe),
        Stance::Flank => toward(if distance > preferred { 0.6 } else { 0.0 }, bot.strafe.signum()),
    }
}

pub fn eye(p: Vec3) -> Vec3 {
    (p.0, p.1, p.2 + EYE)
}

fn pick_patrol(rng: &mut Rng, ground: &dyn Ground, center: (f32, f32), radius: f32) -> (f32, f32) {
    for _ in 0..16 {
        let a = rng.range(0.0, std::f32::consts::TAU);
        let r = radius * rng.unit().sqrt();
        let p = (center.0 + a.cos() * r, center.1 + a.sin() * r);
        if ground.ground_z(p.0, p.1).is_some() {
            return p;
        }
    }
    center
}

/// Seconds until a bot fires its next shot against a player, with short burst pauses on automatic guns
/// for bots without a real magazine (Windows 1.8.1).
fn next_shot_delay(bot: &mut Bot, difficulty: Difficulty, rng: &mut Rng) -> f32 {
    let base = bot.weapon.interval * if bot.boss { rng.range(1.0, 1.18) } else { rng.range(1.0, 1.6) };
    if bot.inventory.is_some() || difficulty == Difficulty::Phantom {
        return base;
    }
    let (burst_min, burst_max, pause_min, pause_max) = if bot.boss {
        (6usize, 12usize, 0.25f32, 0.50f32)
    } else if bot.weapon.name == ASSAULT_RIFLE.name {
        (4usize, 7usize, 0.65f32, 1.15f32)
    } else if bot.weapon.name == SMG.name {
        (6, 11, 0.75, 1.25)
    } else {
        return base;
    };
    if bot.burst_left == 0 {
        bot.burst_left = (burst_min + rng.below(burst_max - burst_min + 1)) as u8;
    }
    bot.burst_left = bot.burst_left.saturating_sub(1);
    if bot.burst_left == 0 {
        base + rng.range(pause_min, pause_max)
    } else {
        base
    }
}

/// A safe-zone entry point on the **near** side of `zone` relative to `pos`, so bots caught in the storm
/// run directly into safety instead of crossing through the storm to the opposite edge.
fn pick_zone_entry(pos: Vec3, zone: Zone, ground: &dyn Ground, rng: &mut Rng) -> (f32, f32) {
    let dx = zone.center.0 - pos.0;
    let dy = zone.center.1 - pos.1;
    let base_angle = dy.atan2(dx) + std::f32::consts::PI; // direction from zone center back toward bot
    for _ in 0..16 {
        let a = base_angle + rng.range(-0.6, 0.6);
        let r = zone.radius * rng.range(0.25, 0.85);
        let p = (zone.center.0 + a.cos() * r, zone.center.1 + a.sin() * r);
        if ground.ground_z(p.0, p.1).is_some() {
            return p;
        }
    }
    pick_destination(rng, ground, Some(zone))
}

/// A walk target on land, inside the zone when there is one.
fn pick_destination(rng: &mut Rng, ground: &dyn Ground, zone: Option<Zone>) -> (f32, f32) {
    for _ in 0..20 {
        let p = match zone {
            Some(z) => {
                let a = rng.range(0.0, std::f32::consts::TAU);
                let r = z.radius * rng.unit().sqrt() * 0.9;
                (z.center.0 + a.cos() * r, z.center.1 + a.sin() * r)
            }
            None => ground.random_land(rng),
        };
        if ground.ground_z(p.0, p.1).is_some() {
            return p;
        }
    }
    zone.map(|z| z.center).unwrap_or_else(|| ground.random_land(rng))
}

fn scramble(bot: &mut Bot, to: (f32, f32), dt: f32, ground: &dyn Ground) {
    let away = distance_2d((bot.pos.0, bot.pos.1), to);
    if away < 50.0 {
        return;
    }
    let step = (SCRAMBLE_SPEED * dt).min(away);
    let (dx, dy) = ((to.0 - bot.pos.0) / away * step, (to.1 - bot.pos.1) / away * step);
    let next = (bot.pos.0 + dx, bot.pos.1 + dy);
    bot.pos = (next.0, next.1, ground.ground_z(next.0, next.1).unwrap_or(bot.pos.2));
    bot.vel = (dx / dt.max(1e-3), dy / dt.max(1e-3), 0.0);
    bot.yaw = dy.atan2(dx).to_degrees().rem_euclid(360.0);
}

fn walk_at(bot: &mut Bot, to: (f32, f32), speed: f32, dt: f32, ground: &dyn Ground, detour_terrain: bool) -> bool {
    let d = (to.0 - bot.pos.0, to.1 - bot.pos.1);
    let len = (d.0 * d.0 + d.1 * d.1).sqrt();
    if len < 50.0 {
        bot.vel = (0.0, 0.0, 0.0);
        return true;
    }
    let step = (speed * dt).min(len);
    let candidate = |at: (f32, f32)| -> Option<f32> {
        let height = ground.walkable_z(at.0, at.1, bot.pos.2)?;
        if height - bot.pos.2 > MAX_SLOPE * step || !ground.can_walk(bot.pos, (at.0, at.1, height)) {
            return None;
        }
        Some(height)
    };
    let direct = (bot.pos.0 + d.0 / len * step, bot.pos.1 + d.1 / len * step);
    let (next, z) = if let Some(height) = candidate(direct) {
        (direct, height)
    } else if !detour_terrain {
        // Helios RouteGrid-guided bots hand water/cliff stalls straight back to the planner,
        // only detouring around built walls.
        if let Some(height) = ground.walkable_z(direct.0, direct.1, bot.pos.2).filter(|h| h - bot.pos.2 <= MAX_SLOPE * step) {
            let side = if bot.id % 2 == 0 { 1.0f32 } else { -1.0f32 };
            let mut detour = None;
            for angle in [45.0f32, -45.0, 90.0, -90.0] {
                let (sn, cs) = (angle * side).to_radians().sin_cos();
                let at = (bot.pos.0 + (d.0 * cs - d.1 * sn) / len * step, bot.pos.1 + (d.0 * sn + d.1 * cs) / len * step);
                if let Some(h) = candidate(at) {
                    detour = Some((at, h));
                    break;
                }
            }
            let Some((at, h)) = detour else {
                bot.vel = (0.0, 0.0, 0.0);
                return true;
            };
            let _ = height;
            (at, h)
        } else {
            bot.vel = (0.0, 0.0, 0.0);
            return true;
        }
    } else {
        // Unified forward-hemisphere avoidance for water, steep cliffs, and built walls (never 120 deg back into storm).
        let side = if bot.id % 2 == 0 { 1.0f32 } else { -1.0f32 };
        let mut detour = None;
        for angle in [45.0f32, -45.0, 90.0, -90.0] {
            let (sn, cs) = (angle * side).to_radians().sin_cos();
            let at = (bot.pos.0 + (d.0 * cs - d.1 * sn) / len * step, bot.pos.1 + (d.0 * sn + d.1 * cs) / len * step);
            if let Some(height) = candidate(at) {
                detour = Some((at, height));
                break;
            }
        }
        let Some((at, height)) = detour else {
            bot.vel = (0.0, 0.0, 0.0);
            return true;
        };
        (at, height)
    };
    let inv_dt = 1.0 / dt.max(1e-3);
    if !matches!(bot.state, State::Fighting { .. }) {
        bot.yaw = (next.1 - bot.pos.1).atan2(next.0 - bot.pos.0).to_degrees().rem_euclid(360.0);
    }
    bot.vel = ((next.0 - bot.pos.0) * inv_dt, (next.1 - bot.pos.1) * inv_dt, (z - bot.pos.2) * inv_dt);
    bot.pos = (next.0, next.1, z);
    false
}

/// One storm phase: the circle waits, then shrinks to `radius` over `shrink` seconds; outside it hurts `damage` a second.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Phase {
    pub wait: f32,
    pub shrink: f32,
    pub radius: f32,
    pub damage: f32,
}

/// A bot match's storm: shorter than the real one so a match with bots ends in about fifteen minutes.
pub const PHASES: [Phase; 7] = [
    Phase { wait: 90.0, shrink: 60.0, radius: 60_000.0, damage: 1.0 },
    Phase { wait: 60.0, shrink: 50.0, radius: 35_000.0, damage: 1.0 },
    Phase { wait: 50.0, shrink: 45.0, radius: 20_000.0, damage: 2.0 },
    Phase { wait: 40.0, shrink: 40.0, radius: 10_000.0, damage: 5.0 },
    Phase { wait: 30.0, shrink: 30.0, radius: 5_000.0, damage: 8.0 },
    Phase { wait: 20.0, shrink: 25.0, radius: 2_000.0, damage: 10.0 },
    Phase { wait: 15.0, shrink: 30.0, radius: 0.0, damage: 10.0 },
];

/// Where the storm is at a moment.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct StormState {
    /// The safe zone now.
    pub zone: Zone,
    /// Where it is heading (the end of the current phase).
    pub next: Zone,
    /// The phase (0-based), and whether the circle is moving now.
    pub phase: usize,
    pub shrinking: bool,
    /// When the current wait or shrink ends.
    pub ends_at: f32,
    pub damage: f32,
}

/// The storm's circles, decided when the match starts: each next circle lies inside the one before.
#[derive(Clone, Debug)]
pub struct Storm {
    pub start_at: f32,
    /// The first circle (the whole island) and then one per phase.
    pub circles: Vec<Zone>,
}

impl Storm {
    pub fn new(start_at: f32, island: Zone, rng: &mut Rng, ground: &dyn Ground) -> Self {
        let mut circles = vec![island];
        for phase in PHASES {
            let prev = *circles.last().unwrap();
            let room = (prev.radius - phase.radius).max(0.0);
            // A centre on land where possible, so the last circles are not in the sea.
            let mut center = prev.center;
            for _ in 0..30 {
                let a = rng.range(0.0, std::f32::consts::TAU);
                let d = room * rng.unit().sqrt();
                let c = (prev.center.0 + a.cos() * d, prev.center.1 + a.sin() * d);
                center = c;
                if ground.ground_z(c.0, c.1).is_some() {
                    break;
                }
            }
            circles.push(Zone { center, radius: phase.radius });
        }
        Storm { start_at, circles }
    }

    /// When phase `i`'s wait ends (the circle starts to move) and when its shrink ends.
    pub fn phase_times(&self, i: usize) -> (f32, f32) {
        let mut t = self.start_at;
        for (n, phase) in PHASES.iter().enumerate() {
            if n == i {
                return (t + phase.wait, t + phase.wait + phase.shrink);
            }
            t += phase.wait + phase.shrink;
        }
        (t, t)
    }

    pub fn at(&self, now: f32) -> StormState {
        let mut t = self.start_at;
        for (i, phase) in PHASES.iter().enumerate() {
            let (from, to) = (self.circles[i], self.circles[i + 1]);
            if now < t + phase.wait {
                return StormState { zone: from, next: to, phase: i, shrinking: false, ends_at: t + phase.wait, damage: phase.damage };
            }
            t += phase.wait;
            if now < t + phase.shrink {
                let k = ((now - t) / phase.shrink).clamp(0.0, 1.0);
                let zone = Zone {
                    center: (from.center.0 + (to.center.0 - from.center.0) * k, from.center.1 + (to.center.1 - from.center.1) * k),
                    radius: from.radius + (to.radius - from.radius) * k,
                };
                return StormState { zone, next: to, phase: i, shrinking: true, ends_at: t + phase.shrink, damage: phase.damage };
            }
            t += phase.shrink;
        }
        let last = *self.circles.last().unwrap();
        StormState { zone: last, next: last, phase: PHASES.len() - 1, shrinking: false, ends_at: f32::INFINITY, damage: PHASES[PHASES.len() - 1].damage }
    }
}

#[cfg(test)]
pub mod tests {
    use super::*;

    /// Flat land at height 0 over a square, water outside it; nothing blocks sight.
    pub struct Flat {
        pub half: f32,
    }

    impl Ground for Flat {
        fn ground_z(&self, x: f32, y: f32) -> Option<f32> {
            (x.abs() <= self.half && y.abs() <= self.half).then_some(0.0)
        }
        fn line_of_sight(&self, _: Vec3, _: Vec3) -> bool {
            true
        }
        fn random_land(&self, rng: &mut Rng) -> (f32, f32) {
            (rng.range(-self.half, self.half), rng.range(-self.half, self.half))
        }
    }

    fn bus() -> BusPath {
        BusPath { start: (-50_000.0, 0.0, 20_000.0), yaw: 0.0, speed: 3_000.0, started_at: 10.0, drop_from: 4.0, drop_until: 30.0, duration: 40.0 }
    }

    fn run(bots: &mut Bots, from: f32, to: f32, players: &[Player], zone: Option<Zone>) -> Vec<Event> {
        let ground = Flat { half: 40_000.0 };
        let mut events = Vec::new();
        let mut t = from;
        while t < to {
            events.extend(bots.tick(t, 0.1, &bus(), &ground, players, zone));
            t += 0.1;
        }
        events
    }

    #[test]
    fn the_rng_is_repeatable_and_in_range() {
        let (mut a, mut b) = (Rng::new(7), Rng::new(7));
        for _ in 0..1000 {
            let x = a.unit();
            assert_eq!(x, b.unit());
            assert!((0.0..1.0).contains(&x));
        }
    }

    #[test]
    fn shield_takes_damage_before_health() {
        assert_eq!(apply_damage(100.0, 50.0, 30.0), (100.0, 20.0));
        assert_eq!(apply_damage(100.0, 50.0, 80.0), (70.0, 0.0));
        assert_eq!(apply_damage(20.0, 0.0, 80.0), (0.0, 0.0));
    }

    #[test]
    fn local_tiers_remain_uniform_and_public_mix_is_stable_by_bot_id() {
        let ground = Flat { half: 40_000.0 };
        let mut bots = Bots::new(100, Difficulty::FncPro, 7, &bus(), 1, &ground);
        for tier in [Difficulty::Easy, Difficulty::Normal, Difficulty::Hard, Difficulty::FncPro] {
            bots.difficulty = tier;
            assert!(bots.bots.iter().all(|bot| bots.difficulty_for(bot.id) == tier));
        }
        bots.mixed_difficulty = true;
        let tiers: Vec<_> = bots.bots.iter().map(|bot| bots.difficulty_for(bot.id)).collect();
        let pro = tiers.iter().filter(|&&tier| tier == Difficulty::FncPro).count();
        assert!(pro <= 10, "{pro}");
        // The owner's shape (2026-11-26): a handful of hard, the rest easy and normal.
        assert_eq!(tiers.iter().filter(|&&tier| tier == Difficulty::Hard).count(), bots.hard_count());
        assert!(bots.hard_count() >= 5 && bots.hard_count() <= 10, "{}", bots.hard_count());
        assert!(tiers.iter().filter(|&&tier| tier == Difficulty::Normal).count() > 50);
        assert!(tiers.iter().filter(|&&tier| tier == Difficulty::Easy).count() > 15);
        bots.difficulty = Difficulty::Easy;
        assert_eq!(tiers, bots.bots.iter().map(|bot| bots.difficulty_for(bot.id)).collect::<Vec<_>>());
    }

    #[test]
    fn bots_loot_up_to_their_difficulty_and_heal_between_fights() {
        let ground = Flat { half: 40_000.0 };
        let mut rng = Rng::new(3);
        let mut bots = Bots::new(1, Difficulty::Normal, 3, &bus(), 1, &ground);
        let bot = &mut bots.bots[0];
        bot.health = 40.0;
        bot.shield = 0.0;
        bot.hurt = true;
        let mut t = 100.0;
        while t < 1_000.0 {
            bot.look_after_itself(t, Difficulty::Normal, &mut rng);
            t += 0.5;
        }
        assert!(bot.tier >= 1 && bot.tier <= loot_cap(Difficulty::Normal).0, "tier {}", bot.tier);
        assert!(bot.health == 75.0 || (bot.tier >= 2 && bot.health == 100.0), "unexpected healed health {} at tier {}", bot.health, bot.tier);
        assert!(bot.shield >= 50.0, "shield {}", bot.shield);
        assert!(bot.hit_damage() > bot.weapon.damage);
        // An easy bot never gets past uncommon.
        let mut easy = Bots::new(1, Difficulty::Easy, 4, &bus(), 1, &ground);
        let mut t = 0.0;
        while t < 2_000.0 {
            easy.bots[0].look_after_itself(t, Difficulty::Easy, &mut rng);
            t += 1.0;
        }
        assert!(easy.bots[0].tier <= 1);
    }

    #[test]
    fn a_bot_switches_guns_by_range_and_does_not_heal_while_hurt() {
        let ground = Flat { half: 40_000.0 };
        let mut bots = Bots::new(1, Difficulty::Hard, 9, &bus(), 1, &ground);
        let bot = &mut bots.bots[0];
        bot.pick_weapon(300.0);
        assert_eq!(bot.weapon.name, PUMP_SHOTGUN.name);
        bot.pick_weapon(3_000.0);
        assert_ne!(bot.weapon.name, PUMP_SHOTGUN.name);
        bot.health = 50.0;
        bot.hurt = true;
        let mut rng = Rng::new(1);
        bot.look_after_itself(10.0, Difficulty::Hard, &mut rng);
        bot.look_after_itself(12.0, Difficulty::Hard, &mut rng);
        assert_eq!(bot.health, 50.0, "no bandages two seconds after being shot");
        bot.look_after_itself(10.0 + HEAL_AFTER + 0.1, Difficulty::Hard, &mut rng);
        assert!(bot.health > 50.0);
    }

    #[test]
    fn online_fnc_pro_bots_are_approximately_one_percent_without_changing_local_choices() {
        let ground = Flat { half: 40_000.0 };
        let (mut online_games_with_pro, mut local_games_with_pro) = (0usize, 0usize);
        for seed in 0..1000u64 {
            let mut bots = Bots::new(99, Difficulty::Normal, seed, &bus(), 1, &ground);
            bots.use_online_difficulty();
            let pros = bots.bots.iter().filter(|b| bots.difficulty_for(b.id) == Difficulty::FncPro).count();
            assert!(pros <= 1, "at most 1 FNC Pro per online game (seed={seed}, got {pros})");
            if pros > 0 {
                online_games_with_pro += 1;
            }
            let local = Bots::new(99, Difficulty::Mixed, seed, &bus(), 1, &ground);
            let local_pros = local.bots.iter().filter(|b| local.difficulty_for(b.id) == Difficulty::FncPro).count();
            assert!(local_pros <= 1, "at most 1 FNC Pro per offline mixed game");
            if local_pros > 0 {
                local_games_with_pro += 1;
            }
        }
        // Online Mixed: 3.0% chance per game (within 1-5%); Offline Mixed: 5.0% chance per game.
        assert!((15..=50).contains(&online_games_with_pro), "expected ~30/1000 online games with FNC Pro, got {online_games_with_pro}");
        assert!((30..=75).contains(&local_games_with_pro), "expected ~50/1000 offline mixed games with FNC Pro, got {local_games_with_pro}");
        let local = Bots::new(99, Difficulty::Mixed, 7, &bus(), 1, &ground);
        assert_eq!(local.fnc_pro_per_mille, FNC_PRO_PER_MILLE);
        let fixed = Bots::new(99, Difficulty::FncPro, 7, &bus(), 1, &ground);
        assert!(fixed.bots.iter().all(|bot| fixed.difficulty_for(bot.id) == Difficulty::FncPro));
    }

    /// A local match the player set to Mixed (`"difficulty": "mixed"`) is mixed like an online one: several tiers at once.
    #[test]
    fn a_mixed_local_match_has_bots_of_several_tiers() {
        let ground = Flat { half: 40_000.0 };
        let bots = Bots::new(99, Difficulty::Mixed, 7, &bus(), 1, &ground);
        assert!(bots.mixed_difficulty);
        let tiers: Vec<_> = bots.bots.iter().map(|b| bots.difficulty_for(b.id)).collect();
        assert!(tiers.contains(&Difficulty::Easy) && tiers.contains(&Difficulty::Normal) && tiers.contains(&Difficulty::Hard), "{tiers:?}");
        assert!(!tiers.contains(&Difficulty::Mixed), "every bot gets a real tier");
        assert_eq!(crate::gameplay::parse_bots(r#"{"enabled":true,"count":9,"difficulty":"mixed"}"#).difficulty, Difficulty::Mixed);
    }

    #[test]
    fn hosted_roster_fills_two_players_to_one_hundred_with_mixed_bots() {
        use crate::gameplay::{BossDifficulty, BotSettings};

        let local = BotSettings { enabled: false, count: 1, difficulty: Difficulty::Easy };
        let roster = build_bot_roster(2, true, local, BossDifficulty::Easy, 11);
        assert_eq!(roster["humanPlayers"], 2);
        assert_eq!(roster["botCount"], 98);
        assert_eq!(roster["totalPlayers"], 100);
        assert_eq!(roster["difficulty"], "mixed");
        assert_eq!(roster["hosting"], "vps");
        for tier in ["easy", "normal", "hard"] {
            assert!(roster["counts"][tier].as_u64().unwrap() > 0);
        }
        let offline = build_bot_roster(2, false, local, BossDifficulty::Easy, 11);
        assert_eq!(offline["botCount"], 0);
        assert_eq!(offline["hosting"], "local");
        let private = build_bot_roster(
            1,
            false,
            BotSettings { enabled: true, count: 20, difficulty: Difficulty::Hard },
            BossDifficulty::Easy,
            11,
        );
        assert_eq!(private["hosting"], "local");
        assert_eq!(private["difficulty"], "hard");
        assert_eq!(private["botCount"], 20);
    }

    #[test]
    fn mixed_2801_lobbies_include_normal_pro_and_fnc_pro_at_the_owner_rates() {
        let mut games_with_fnc = 0usize;
        let mut games_with_normal_pro = 0usize;
        let mut plain_lobbies = 0usize;
        for seed in 1u64..=1000 {
            let roster = build_bot_roster(
                1,
                true,
                crate::gameplay::BotSettings { enabled: false, count: 1, difficulty: Difficulty::Easy },
                crate::gameplay::BossDifficulty::Easy,
                seed,
            );
            let n_fnc = roster["counts"]["fnc_pro"].as_u64().unwrap();
            let n_np = roster["counts"]["normal_pro"].as_u64().unwrap();
            let common = roster["counts"]["easy"].as_u64().unwrap()
                + roster["counts"]["normal"].as_u64().unwrap()
                + roster["counts"]["hard"].as_u64().unwrap();
            assert!(n_fnc <= 1);
            assert!(n_np <= MIXED_2801_NORMAL_PRO_COUNT as u64);
            assert!(common >= 90, "most bots stay easy/normal/hard");
            if n_fnc > 0 {
                games_with_fnc += 1;
            }
            if n_np > 0 {
                games_with_normal_pro += 1;
            }
            if n_fnc == 0 && n_np == 0 {
                plain_lobbies += 1;
            }
        }
        assert!((120..=180).contains(&games_with_fnc), "expected ~150/1000 mixed games with FNC Pro, got {games_with_fnc}");
        assert!((300..=350).contains(&games_with_normal_pro), "expected ~330/1000 mixed games with Normal Pro, got {games_with_normal_pro}");
        assert!(plain_lobbies >= 500, "most mixed lobbies stay easy/normal/hard, got {plain_lobbies}");
    }

    #[test]
    fn mixed_lobbies_keep_their_hard_tier_slots_across_seeds() {
        let ground = Flat { half: 40_000.0 };
        for seed in 0..128 {
            for count in [1, 2, 3, 5, 10, 16, 99] {
                let bots = Bots::new(count, Difficulty::Mixed, seed, &bus(), 1, &ground);
                let hard = bots.bots.iter().filter(|bot| bots.difficulty_for(bot.id) == Difficulty::Hard).count();
                assert_eq!(hard, bots.hard_count(), "seed {seed}, count {count}");
                assert!(hard <= count as usize / 3);
            }
        }
    }

    /// The owner's shape for mixed (2026-11-26): "mostly easy and normal bots maybe 5 or more hard
    /// bots and a 1 or 5% chance to have a fnc pro in the game". Hard is a handful, not a share.
    #[test]
    fn a_mixed_match_is_mostly_easy_and_normal_with_a_handful_of_hard() {
        let ground = Flat { half: 40_000.0 };
        let bots = Bots::new(99, Difficulty::Mixed, 11, &bus(), 1, &ground);
        let tiers: Vec<_> = bots.bots.iter().map(|b| bots.difficulty_for(b.id)).collect();
        let count = |tier| tiers.iter().filter(|t| **t == tier).count();
        let (easy, normal, hard, pro) =
            (count(Difficulty::Easy), count(Difficulty::Normal), count(Difficulty::Hard), count(Difficulty::FncPro));
        assert!(hard >= 5, "a mixed match needs at least five hard bots, got {hard}");
        assert!(hard <= 99 / 10, "hard must stay a handful, got {hard}");
        assert!(easy + normal > hard * 4, "mixed is mostly easy and normal: {easy} easy, {normal} normal, {hard} hard");
        assert!(normal >= easy, "normal is the more common of the two: {easy} easy, {normal} normal");
        assert!(pro <= 5, "at most 5% FNC Pro, got {pro} of 99");
    }

    /// The sixth tier sits between normal and hard, and every tier has a word that reads back.
    #[test]
    fn hard_is_between_normal_and_normal_pro() {
        let w = ASSAULT_RIFLE;
        // Confirmed monotonic order: Easy -> Normal -> Hard -> Normal Pro -> FNC Pro.
        assert!(hit_chance(Difficulty::Easy, 500.0, &w) < hit_chance(Difficulty::Normal, 500.0, &w));
        assert!(hit_chance(Difficulty::Normal, 500.0, &w) < hit_chance(Difficulty::Hard, 500.0, &w));
        assert!(hit_chance(Difficulty::Hard, 500.0, &w) < hit_chance(Difficulty::NormalPro, 500.0, &w));
        assert!(hit_chance(Difficulty::NormalPro, 500.0, &w) < hit_chance(Difficulty::FncPro, 500.0, &w));
        assert!(reaction(Difficulty::FncPro) < reaction(Difficulty::NormalPro));
        assert!(reaction(Difficulty::NormalPro) < reaction(Difficulty::Hard));
        assert!(reaction(Difficulty::Hard) < reaction(Difficulty::Normal));
        assert!(sight_range(Difficulty::Normal) < sight_range(Difficulty::Hard));
        assert!(sight_range(Difficulty::Hard) < sight_range(Difficulty::NormalPro));
        assert!(sight_range(Difficulty::NormalPro) < sight_range(Difficulty::FncPro));
        for tier in [Difficulty::Easy, Difficulty::Normal, Difficulty::Hard, Difficulty::NormalPro, Difficulty::FncPro, Difficulty::Mixed] {
            assert_eq!(Difficulty::from_word(tier.word()), Some(tier), "{} does not read back", tier.word());
        }
        assert_eq!(Difficulty::from_word("normal_pro"), Some(Difficulty::NormalPro));
    }

    /// Bots have personality, and the ones with one emote over a player they just beat.
    #[test]
    fn a_toxic_bot_emotes_over_the_player_it_beat() {
        let ground = Flat { half: 40_000.0 };
        let mut bots = Bots::new(8, Difficulty::Normal, 3, &bus(), 1, &ground);
        let toxic = bots.bots.iter_mut().find(|b| b.personality == Personality::Toxic).expect("one bot of eight is toxic");
        assert_eq!(toxic.celebrate(10.0), Some("Take the L"));
        assert!(toxic.emoting(11.0), "the emote runs for a moment");
        assert_eq!(toxic.celebrate(11.0), None, "a bot already emoting does not restart it");
        assert!(!toxic.emoting(20.0), "and it ends");
        let chill = bots.bots.iter_mut().find(|b| b.personality == Personality::Chill).expect("most bots are chill");
        assert_eq!(chill.celebrate(10.0), None, "a chill bot does not celebrate");
        assert!(!chill.emoting(10.0));
    }

    #[test]
    fn harder_bots_hit_more_and_everyone_hits_less_far_away() {
        let w = ASSAULT_RIFLE;
        assert!(hit_chance(Difficulty::Easy, 500.0, &w) < hit_chance(Difficulty::Normal, 500.0, &w));
        assert!(hit_chance(Difficulty::Normal, 500.0, &w) < hit_chance(Difficulty::Hard, 500.0, &w));
        assert!(hit_chance(Difficulty::Hard, 500.0, &w) < hit_chance(Difficulty::FncPro, 500.0, &w));
        assert!(reaction(Difficulty::FncPro) < reaction(Difficulty::Hard));
        assert!(sight_range(Difficulty::FncPro) > sight_range(Difficulty::Hard));
        assert!(hit_chance(Difficulty::Hard, 5_000.0, &w) < hit_chance(Difficulty::Hard, 500.0, &w));
    }

    #[test]
    fn a_random_bus_route_crosses_the_island_and_drops_over_it() {
        let mut rng = Rng::new(21);
        let mut yaws = Vec::new();
        for _ in 0..20 {
            let b = BusPath::random(&mut rng, 100.0, 20_000.0, 4_000.0);
            yaws.push(b.yaw);
            let mid = b.at(100.0 + b.duration / 2.0);
            assert!(distance_2d((mid.0, mid.1), ISLAND_CENTER) <= 25_001.0, "the middle of the flight is near the centre");
            let first = b.at(100.0 + b.drop_from);
            let last = b.at(100.0 + b.drop_until);
            assert!(distance_2d((first.0, first.1), ISLAND_CENTER) <= ISLAND_RADIUS + 26_000.0);
            assert!(distance_2d((last.0, last.1), ISLAND_CENTER) <= ISLAND_RADIUS + 26_000.0);
            assert!(b.drop_from < b.drop_until && b.drop_until < b.duration);
            assert!((60.0..80.0).contains(&b.duration));
        }
        yaws.sort_by(|a, b| a.partial_cmp(b).unwrap());
        assert!(yaws.last().unwrap() - yaws[0] > 90.0, "routes differ from match to match");
    }

    #[test]
    fn a_route_fitted_to_the_land_drops_only_over_land() {
        // Land from x = -40k to 40k; the bus flies along x from -50k at 3k/s, so the coast is 10k (3.3 s) in.
        let mut b = BusPath { start: (-50_000.0, 0.0, 20_000.0), yaw: 0.0, speed: 3_000.0, started_at: 0.0, drop_from: 0.0, drop_until: 0.0, duration: 40.0 };
        let ground = Flat { half: 40_000.0 };
        b.fit_to_land(&ground);
        let first = b.at(b.drop_from);
        let last = b.at(b.drop_until);
        assert!(ground.ground_z(first.0, first.1).is_some() && ground.ground_z(last.0, last.1).is_some());
        assert!(ground.ground_z(b.at(b.drop_from - 0.5).0, 0.0).is_none(), "the window opens at the coast");
        assert!((first.0 - -40_000.0).abs() < 1_000.0 && (last.0 - 40_000.0).abs() < 1_000.0);
        // The automatic drop is well inside the land, not at the far coast.
        let dropped = b.at(b.auto_drop_at());
        assert!(dropped.0 <= 40_000.0 - AUTO_DROP_MARGIN + 1_000.0 && ground.ground_z(dropped.0, dropped.1).is_some(), "{dropped:?}");
        assert!(b.auto_drop_at() >= b.drop_from);
        assert!(b.duration > b.drop_until && b.at(b.duration).0 <= 70_000.0);
        // A route that misses the land is left alone.
        let mut miss = BusPath { start: (-50_000.0, 90_000.0, 20_000.0), ..b };
        let before = miss;
        miss.fit_to_land(&ground);
        assert_eq!(miss, before);
    }

    #[test]
    fn the_bus_flies_along_its_yaw() {
        let b = bus();
        assert_eq!(b.at(10.0), b.start);
        let p = b.at(20.0);
        assert!((p.0 - (-20_000.0)).abs() < 1.0 && p.1.abs() < 1.0);
    }

    /// Bots pick a spot they can reach from the bus line and leave the bus as it passes closest to it, so they land there.
    #[test]
    fn bots_jump_when_the_bus_is_nearest_their_spot_and_land_on_it() {
        let ground = Flat { half: 40_000.0 };
        let b = bus();
        let mut rng = Rng::new(7);
        for _ in 0..50 {
            let (dest, jump_at) = drop_plan(&b, &ground, &mut rng);
            let t = jump_at - b.started_at;
            assert!(t >= b.drop_from && t <= b.drop_until, "inside the drop window: {t}");
            let at = b.at(jump_at);
            let aside = (dest.1 - at.1).abs();
            let ahead = (dest.0 - at.0).abs();
            assert!(aside <= DROP_REACH + 1.0, "reachable: {dest:?} from {at:?}");
            assert!(ahead <= 2.0 * b.speed + 1.0, "the bus is over the spot when it jumps: {dest:?} from {at:?}");
        }
        let mut bots = Bots::new(12, Difficulty::Normal, 9, &b, 1, &ground);
        let aimed: Vec<(f32, f32)> = bots.bots.iter().map(|bot| bot.dest).collect();
        let mut landed = vec![None; bots.bots.len()];
        let mut now = b.started_at;
        while now < b.started_at + b.duration + 60.0 && landed.iter().any(Option::is_none) {
            for event in bots.tick(now, 0.1, &b, &ground, &[], None) {
                if let Event::Landed(id) = event {
                    let bot = &bots.bots[(id - 1) as usize];
                    landed[(id - 1) as usize] = Some((bot.pos.0, bot.pos.1));
                    assert!(!bot.armed(), "a bot lands with nothing in its hands");
                }
            }
            now += 0.1;
        }
        // Each lands on (or very near) the spot it aimed for.
        for (to, at) in aimed.iter().zip(&landed) {
            let at = at.expect("every bot lands");
            assert!(((to.0 - at.0).powi(2) + (to.1 - at.1).powi(2)).sqrt() < 1_000.0, "aimed for {to:?}, landed at {at:?}");
        }
    }

    #[test]
    fn bots_ride_the_bus_jump_glide_and_land() {
        let ground = Flat { half: 40_000.0 };
        let mut bots = Bots::new(20, Difficulty::Normal, 42, &bus(), 5, &ground);
        assert!(bots.bots.iter().all(|b| b.state == State::OnBus && b.outfit < 5));
        let events = run(&mut bots, 10.0, 120.0, &[], None);
        for b in &bots.bots {
            assert!(events.contains(&Event::Jumped(b.id)), "bot {} never jumped", b.id);
            assert!(events.contains(&Event::GliderOpened(b.id)), "bot {} never opened its glider", b.id);
            assert!(events.contains(&Event::Landed(b.id)), "bot {} never landed", b.id);
            assert!(b.jump_at >= 14.0 && b.jump_at <= 40.0);
        }
        assert!(bots.bots.iter().filter(|b| b.alive()).all(|b| b.pos.2 == 0.0 && b.pos.0.abs() <= 40_000.0));
    }

    #[test]
    fn the_same_seed_plays_the_same_match() {
        let ground = Flat { half: 40_000.0 };
        let mut a = Bots::new(10, Difficulty::Hard, 9, &bus(), 3, &ground);
        let mut b = Bots::new(10, Difficulty::Hard, 9, &bus(), 3, &ground);
        assert_eq!(run(&mut a, 10.0, 200.0, &[], None), run(&mut b, 10.0, 200.0, &[], None));
    }

    #[test]
    fn a_bot_that_sees_the_player_fights_and_shoots() {
        let ground = Flat { half: 40_000.0 };
        let mut bots = Bots::new(1, Difficulty::Hard, 3, &bus(), 1, &ground);
        bots.bots[0].state = State::Roaming;
        bots.bots[0].pos = (0.0, 0.0, 0.0);
        bots.bots[0].weapon = ASSAULT_RIFLE;
        let player = Player { id: 0, pos: (1_500.0, 0.0, 0.0), alive: true, targetable: true };
        let events = run(&mut bots, 100.0, 110.0, &[player], None);
        assert!(matches!(bots.bots[0].state, State::Fighting { .. }));
        let shots: Vec<f32> = events.iter().filter_map(|e| if let Event::ShotPlayer { damage, .. } = e { Some(*damage) } else { None }).collect();
        assert!(shots.len() >= 10, "only {} shots", shots.len());
        assert!(shots.iter().any(|d| *d > 0.0) && shots.iter().any(|d| *d == 0.0));
    }

    #[test]
    fn a_strafing_player_takes_fewer_hits_than_one_standing_still() {
        let ground = Flat { half: 40_000.0 };
        // The player stands, or runs across the bots' line of fire at 500 a second, turning back every few seconds.
        let damage = |strafe: bool, seed: u64| {
            let mut bots = Bots::new(1, Difficulty::FncPro, seed, &bus(), 1, &ground);
            bots.bots[0].state = State::Roaming;
            bots.bots[0].pos = (0.0, 0.0, 0.0);
            bots.bots[0].weapon = ASSAULT_RIFLE;
            let (mut t, mut y, mut total) = (100.0f32, 0.0f32, 0.0f32);
            while t < 160.0 {
                let direction = if ((t - 100.0) / 3.0) as u32 % 2 == 0 { 1.0 } else { -1.0 };
                if strafe { y += 500.0 * 0.1 * direction; }
                let player = Player { id: 0, pos: (1_500.0, y, 0.0), alive: true, targetable: true };
                total += bots.tick(t, 0.1, &bus(), &ground, &[player], None).iter()
                    .filter_map(|event| if let Event::ShotPlayer { damage, .. } = event { Some(*damage) } else { None }).sum::<f32>();
                t += 0.1;
            }
            total
        };
        let (still, moving): (f32, f32) = (1..=8).map(|seed| (damage(false, seed), damage(true, seed))).fold((0.0, 0.0), |(a, b), (c, d)| (a + c, b + d));
        assert!(moving < still, "standing still took {still}, strafing took {moving}");
    }

    #[test]
    fn pro_bots_deal_more_damage_than_easy_bots_with_the_same_weapon_and_seed() {
        let ground = Flat { half: 40_000.0 };
        let player = Player { id: 0, pos: (1_500.0, 0.0, 0.0), alive: true, targetable: true };
        let damage = |difficulty| {
            let mut bots = Bots::new(1, difficulty, 3, &bus(), 1, &ground);
            bots.bots[0].state = State::Roaming;
            bots.bots[0].pos = (0.0, 0.0, 0.0);
            bots.bots[0].weapon = ASSAULT_RIFLE;
            run(&mut bots, 100.0, 120.0, &[player], None).iter()
                .filter_map(|event| if let Event::ShotPlayer { damage, .. } = event { Some(*damage) } else { None }).sum::<f32>()
        };
        let easy = damage(Difficulty::Easy);
        let pro = damage(Difficulty::FncPro);
        assert!(pro > easy, "easy damage {easy}, pro damage {pro}");
    }

    #[test]
    fn with_two_players_a_bot_fights_the_nearer_one() {
        let ground = Flat { half: 40_000.0 };
        let mut bots = Bots::new(1, Difficulty::Hard, 3, &bus(), 1, &ground);
        bots.bots[0].state = State::Roaming;
        bots.bots[0].pos = (0.0, 0.0, 0.0);
        bots.bots[0].weapon = ASSAULT_RIFLE;
        let near = Player { id: 7, pos: (1_200.0, 0.0, 0.0), alive: true, targetable: true };
        let far = Player { id: 9, pos: (-2_500.0, 0.0, 0.0), alive: true, targetable: true };
        let events = run(&mut bots, 100.0, 110.0, &[far, near], None);
        let targets: Vec<u32> = events.iter().filter_map(|e| if let Event::ShotPlayer { player, .. } = e { Some(*player) } else { None }).collect();
        assert!(!targets.is_empty());
        assert!(targets.iter().all(|t| *t == 7), "{targets:?}");
    }

    #[test]
    fn nobody_shoots_a_player_who_is_still_on_the_bus() {
        let ground = Flat { half: 40_000.0 };
        let mut bots = Bots::new(1, Difficulty::Hard, 3, &bus(), 1, &ground);
        bots.bots[0].state = State::Roaming;
        bots.bots[0].pos = (0.0, 0.0, 0.0);
        let player = Player { id: 0, pos: (500.0, 0.0, 0.0), alive: true, targetable: false };
        let events = run(&mut bots, 100.0, 105.0, &[player], None);
        assert!(!events.iter().any(|e| matches!(e, Event::ShotPlayer { .. })));
    }

    #[test]
    fn a_bot_dies_when_its_health_runs_out() {
        let ground = Flat { half: 40_000.0 };
        let mut bots = Bots::new(1, Difficulty::Easy, 1, &bus(), 1, &ground);
        bots.bots[0].state = State::Roaming;
        bots.bots[0].shield = 50.0;
        assert_eq!(bots.damage(1, 100.0, Killer::Player(0)), None);
        assert!(matches!(bots.bots[0].state, State::Fighting { .. }));
        assert_eq!(bots.damage(1, 60.0, Killer::Player(0)), Some(Event::Eliminated { victim: 1, by: Killer::Player(0) }));
        assert_eq!(bots.alive(), 0);
        assert_eq!(bots.damage(1, 60.0, Killer::Player(0)), None);
    }

    #[test]
    fn bot_duels_consume_health_instead_of_randomly_eliminating_an_opponent() {
        let ground = Flat { half: 5_000.0 };
        let mut bots = Bots::new(2, Difficulty::FncPro, 11, &bus(), 1, &ground);
        for (i, bot) in bots.bots.iter_mut().enumerate() {
            bot.state = State::Roaming;
            bot.pos = (i as f32 * 200.0, 0.0, 0.0);
            bot.weapon = ASSAULT_RIFLE;
            // Rifles in both hands: up close a bot would otherwise switch to its shotgun.
            bot.loadout = [ASSAULT_RIFLE, ASSAULT_RIFLE];
        }
        assert!(bots.brawl(&ground, 100.0).is_empty());
        assert!(bots.bots.iter().all(|bot| bot.health == 100.0));
        assert!(!bots.brawl(&ground, 101.0).iter().any(|e| matches!(e, Event::Eliminated { .. })));
        assert!(bots.bots.iter().all(|bot| bot.alive() && bot.health >= 100.0 - ASSAULT_RIFLE.damage));
        let health: Vec<f32> = bots.bots.iter().map(|bot| bot.health).collect();
        bots.brawl(&ground, 101.0);
        assert_eq!(health, bots.bots.iter().map(|bot| bot.health).collect::<Vec<_>>());
        assert!(health.iter().any(|health| *health < 100.0));
    }

    #[test]
    fn bot_duels_require_line_of_sight() {
        struct Blocked;
        impl Ground for Blocked {
            fn ground_z(&self, _: f32, _: f32) -> Option<f32> { Some(0.0) }
            fn line_of_sight(&self, _: Vec3, _: Vec3) -> bool { false }
            fn random_land(&self, _: &mut Rng) -> (f32, f32) { (0.0, 0.0) }
        }
        let mut bots = Bots::new(2, Difficulty::FncPro, 11, &bus(), 1, &Blocked);
        for bot in &mut bots.bots {
            bot.state = State::Roaming;
            bot.pos = (0.0, 0.0, 0.0);
            bot.weapon = ASSAULT_RIFLE;
        }
        for step in 0..100 {
            assert!(bots.brawl(&Blocked, step as f32).is_empty());
        }
        assert!(bots.bots.iter().all(|bot| bot.health == 100.0));
    }

    #[test]
    fn bots_far_from_the_player_thin_each_other_out() {
        let ground = Flat { half: 5_000.0 };
        let mut bots = Bots::new(30, Difficulty::Normal, 11, &bus(), 1, &ground);
        for (i, b) in bots.bots.iter_mut().enumerate() {
            b.state = State::Roaming;
            b.pos = ((i as f32) * 100.0 - 1_500.0, 0.0, 0.0);
        }
        let mut t = 100.0;
        let mut eliminated = 0;
        while t < 400.0 {
            eliminated += bots.tick(t, 0.5, &bus(), &ground, &[], None).iter().filter(|e| matches!(e, Event::Eliminated { .. })).count();
            t += 0.5;
        }
        assert!(eliminated > 5, "only {eliminated} eliminated");
        assert_eq!(bots.alive(), 30 - eliminated);
        assert!(bots.alive() >= 1);
    }

    #[test]
    fn the_last_bots_hunt_the_player_down() {
        let ground = Flat { half: 40_000.0 };
        let mut bots = Bots::new(2, Difficulty::Normal, 8, &bus(), 1, &ground);
        for b in bots.bots.iter_mut() {
            b.state = State::Roaming;
            b.pos = (20_000.0, 20_000.0, 0.0);
            b.weapon = ASSAULT_RIFLE;
        }
        let player = Player { id: 0, pos: (0.0, 0.0, 0.0), alive: true, targetable: true };
        let events = run(&mut bots, 100.0, 160.0, &[player], None);
        assert!(events.iter().any(|e| matches!(e, Event::ShotPlayer { .. })), "no bot came for the player: {:?}", bots.bots);
    }

    #[test]
    fn each_storm_circle_lies_inside_the_one_before_and_the_storm_closes() {
        let ground = Flat { half: 100_000.0 };
        let mut rng = Rng::new(4);
        let storm = Storm::new(100.0, Zone { center: (0.0, 0.0), radius: 100_000.0 }, &mut rng, &ground);
        for w in storm.circles.windows(2) {
            let d = distance_2d(w[0].center, w[1].center);
            assert!(d + w[1].radius <= w[0].radius + 1.0, "{w:?}");
        }
        let s = storm.at(50.0);
        assert_eq!((s.phase, s.shrinking, s.zone), (0, false, storm.circles[0]));
        let mid = storm.at(100.0 + PHASES[0].wait + PHASES[0].shrink / 2.0);
        assert!(mid.shrinking && mid.zone.radius < storm.circles[0].radius && mid.zone.radius > storm.circles[1].radius);
        let end = storm.at(10_000.0);
        assert_eq!(end.zone.radius, 0.0);
        let (wait_end, shrink_end) = storm.phase_times(1);
        assert_eq!(wait_end, 100.0 + PHASES[0].wait + PHASES[0].shrink + PHASES[1].wait);
        assert_eq!(shrink_end, wait_end + PHASES[1].shrink);
        assert!(storm.at(wait_end - 0.1).phase == 1 && !storm.at(wait_end - 0.1).shrinking && storm.at(wait_end + 0.1).shrinking);
    }

    #[test]
    fn the_storm_wears_down_bots_outside_it() {
        let ground = Flat { half: 40_000.0 };
        let mut bots = Bots::new(2, Difficulty::Normal, 1, &bus(), 1, &ground);
        bots.bots[0].state = State::Roaming;
        bots.bots[0].pos = (0.0, 0.0, 0.0);
        bots.bots[1].state = State::Roaming;
        bots.bots[1].pos = (30_000.0, 0.0, 0.0);
        let zone = Zone { center: (0.0, 0.0), radius: 10_000.0 };
        let mut events = Vec::new();
        for _ in 0..30 {
            events.extend(bots.storm_damage(zone, 5.0, 1.0));
        }
        assert_eq!(events, vec![Event::Eliminated { victim: 2, by: Killer::Storm }]);
        assert!(bots.bots[0].alive());
    }

    #[test]
    fn roaming_bots_head_into_the_zone() {
        let ground = Flat { half: 40_000.0 };
        let mut bots = Bots::new(5, Difficulty::Normal, 5, &bus(), 1, &ground);
        for b in bots.bots.iter_mut() {
            b.state = State::Roaming;
            b.pos = (30_000.0, 30_000.0, 0.0);
        }
        let zone = Zone { center: (0.0, 0.0), radius: 5_000.0 };
        assert!(bots.bots.iter().all(|b| !zone.contains(b.pos.0, b.pos.1)));
        for b in bots.bots.iter_mut() {
            b.dest = (30_000.0, 30_000.0);
        }
        let mut t = 100.0;
        while t < 300.0 {
            bots.tick(t, 0.5, &bus(), &ground, &[], Some(zone));
            t += 0.5;
        }
        // Bots that met on the way may have fought each other; the rest walked in.
        let alive: Vec<&Bot> = bots.bots.iter().filter(|b| b.alive()).collect();
        assert!(!alive.is_empty());
        assert!(alive.iter().all(|b| zone.contains(b.dest.0, b.dest.1)));
        assert!(alive.iter().all(|b| distance_2d((b.pos.0, b.pos.1), zone.center) <= zone.radius + 100.0));
    }

    #[test]
    fn chapter_five_zero_build_bots_use_overshield_and_society_bosses_patrol_pois_at_hard_tier() {
        let ground = Flat { half: 40_000.0 };
        let mut bots = Bots::new(6, Difficulty::Mixed, 11, &bus(), 1, &ground);
        bots.configure_rules(true, true);
        bots.peaceful = true;
        assert!(bots.bots.iter().all(|b| b.overshield == 50.0));

        // Bot #6 (would otherwise roll Easy since 6 % 3 == 0) promoted to Society Boss fights at Hard tier and patrols its POI.
        bots.bots[5].boss = true;
        bots.bots[5].poi_home = Some((12_000.0, -8_000.0));
        bots.bots[5].pos = (12_000.0, -8_000.0, 0.0);
        bots.bots[5].dest = (12_000.0, -8_000.0);
        bots.bots[5].state = State::Roaming;
        bots.bots[5].shield = 20.0;
        assert_eq!(bots.difficulty_for(6), Difficulty::Hard);

        // Weapon damage drains Overshield first; storm damage bypasses Overshield.
        assert!(bots.damage(6, 30.0, Killer::Player(1000)).is_none());
        assert_eq!((bots.bots[5].overshield, bots.bots[5].shield, bots.bots[5].health), (20.0, 20.0, 100.0));
        assert!(bots.damage(6, 10.0, Killer::Storm).is_none());
        assert_eq!((bots.bots[5].overshield, bots.bots[5].shield), (20.0, 10.0));

        let safe_zone = Zone { center: (0.0, 0.0), radius: 30_000.0 };
        bots.peaceful = true;
        let mut t = 100.0;
        bots.bots[5].state = State::Roaming;
        for _ in 0..24 {
            t += 0.5;
            bots.tick(t, 0.5, &bus(), &ground, &[], Some(safe_zone));
        }
        assert_eq!(bots.bots[5].overshield, 50.0, "Zero Build bot Overshield regenerates back to 50");
        assert!(bots.bots[5].shield > 25.0 && bots.bots[5].shield <= 50.0, "Society Boss regenerates medallion shield up to 50");
        assert!(distance_2d((bots.bots[5].pos.0, bots.bots[5].pos.1), (12_000.0, -8_000.0)) <= 2_600.0, "Society Boss patrols its POI while safe");
    }

    #[test]
    fn shot_from_behind_starts_fighting_at_current_time_with_reaction_delay() {
        let ground = Flat { half: 40_000.0 };
        let mut bots = Bots::new(1, Difficulty::Normal, 3, &bus(), 1, &ground);
        bots.bots[0].state = State::Roaming;
        bots.bots[0].pos = (0.0, 0.0, 0.0);
        bots.tick(120.0, 0.1, &bus(), &ground, &[], None);
        assert!(bots.damage(1, 20.0, Killer::Player(0)).is_none());
        assert_eq!(bots.bots[0].state, State::Fighting { since: 120.0 });
        assert!(bots.bots[0].next_shot >= 120.0 + reaction(Difficulty::Normal));
    }

    #[test]
    fn walk_at_detours_around_cliffs_and_water_and_reports_vertical_velocity() {
        struct Cliff;
        impl Ground for Cliff {
            fn ground_z(&self, x: f32, y: f32) -> Option<f32> {
                if (150.0..=350.0).contains(&x) && (-150.0..=150.0).contains(&y) {
                    return None; // pond right on the straight line
                }
                Some(x * 0.1)
            }
            fn line_of_sight(&self, _: Vec3, _: Vec3) -> bool { true }
            fn random_land(&self, _: &mut Rng) -> (f32, f32) { (0.0, 0.0) }
        }
        let ground = Flat { half: 40_000.0 };
        let mut bots = Bots::new(1, Difficulty::Normal, 5, &bus(), 1, &ground);
        let bot = &mut bots.bots[0];
        bot.state = State::Roaming;
        bot.pos = (100.0, 0.0, 10.0);
        let arrived = walk_at(bot, (500.0, 0.0), WALK_SPEED, 0.2, &Cliff, true);
        assert!(!arrived, "bot should detour around the pond instead of stalling");
        assert!(bot.pos.1.abs() > 0.0, "detour moves sideways: {:?}", bot.pos);
        assert!(bot.vel.2.abs() > 0.0, "vertical velocity follows slope: {:?}", bot.vel);
    }

    #[test]
    fn brawl_does_not_interrupt_or_emote_during_a_player_fight() {
        let ground = Flat { half: 5_000.0 };
        let mut bots = Bots::new(8, Difficulty::FncPro, 11, &bus(), 1, &ground);
        let toxic = bots.bots.iter().position(|b| b.personality == Personality::Toxic).unwrap();
        bots.bots[toxic].state = State::Fighting { since: 100.0 };
        bots.bots[toxic].pos = (0.0, 0.0, 0.0);
        bots.bots[toxic].yaw = 90.0;
        bots.bots[toxic].next_shot = 99.0;
        let other = (toxic + 1) % bots.bots.len();
        bots.bots[other].state = State::Roaming;
        bots.bots[other].pos = (200.0, 0.0, 0.0);
        bots.bots[other].health = 1.0;
        let events = bots.brawl(&ground, 100.5);
        assert!(events.iter().all(|e| !matches!(e, Event::Eliminated { by: Killer::Bot(id), .. } if *id == bots.bots[toxic].id)));
        assert_eq!(bots.bots[toxic].yaw, 90.0, "yaw stays locked on the player");
        assert!(!bots.bots[toxic].emoting(100.5), "bot does not emote mid-duel");
    }

    #[test]
    fn storm_rotation_targets_near_side_of_safe_zone() {
        let ground = Flat { half: 40_000.0 };
        let mut rng = Rng::new(7);
        let zone = Zone { center: (0.0, 0.0), radius: 10_000.0 };
        for _ in 0..50 {
            let p = pick_zone_entry((30_000.0, 0.0, 0.0), zone, &ground, &mut rng);
            assert!(zone.contains(p.0, p.1));
            assert!(p.0 > 0.0, "near-side entry from +X must stay on +X side: {p:?}");
        }
    }

    #[test]
    fn drop_plan_respects_auto_drop_and_stays_in_corridor() {
        let ground = Flat { half: 40_000.0 };
        let b = bus();
        let mut rng = Rng::new(13);
        let max_jump = b.started_at + b.drop_until.max(b.drop_from);
        for _ in 0..100 {
            let (dest, jump_at) = drop_plan(&b, &ground, &mut rng);
            assert!(ground.ground_z(dest.0, dest.1).is_some());
            assert!(jump_at >= b.started_at + b.drop_from && jump_at <= max_jump);
            assert!(dest.1.abs() <= DROP_REACH + 1.0);
        }
    }

    #[test]
    fn teammate_bots_never_target_friendly_players_or_bots_and_follow_teammates() {
        let ground = Flat { half: 40_000.0 };
        let b = bus();
        let mut bots = Bots::new(2, Difficulty::Hard, 1, &b, 99, &ground);
        let id_a = bots.bots[0].id;
        let id_b = bots.bots[1].id;
        bots.set_player_team(7, Some(3));
        bots.set_bot_team(id_a, Some(3));
        bots.set_bot_team(id_b, Some(3));
        for bot in &mut bots.bots {
            bot.state = State::Roaming;
            bot.armed_from = 0.0;
            bot.pos = (0.0, 0.0, 0.0);
            bot.dest = (0.0, 0.0);
        }
        let ally = Player { id: 7, pos: (2500.0, 0.0, 0.0), alive: true, targetable: true };
        let events = bots.tick(10.0, 0.1, &b, &ground, &[ally], None);
        assert!(events.is_empty(), "teammates must never damage allies: {events:?}");
        assert!(bots.bots[0].state == State::Roaming, "teammate bot must not fight friendly player");
        assert!(bots.bots[0].dest.0 > 1500.0, "roaming teammate bot should follow distant ally: {:?}", bots.bots[0].dest);
        // Removing teammate's team makes them hostile again.
        bots.set_player_team(7, Some(4));
        bots.tick(10.2, 0.1, &b, &ground, &[Player { id: 7, pos: (500.0, 0.0, 0.0), alive: true, targetable: true }], None);
        assert!(matches!(bots.bots[0].state, State::Fighting { .. }));
    }

    #[test]
    fn bot_damage_records_cover_attacker_without_inventory_for_181() {
        let ground = Flat { half: 40_000.0 };
        let b = bus();
        let mut bots = Bots::new(2, Difficulty::Normal, 1, &b, 7, &ground);
        let victim = bots.bots[0].id;
        let attacker = bots.bots[1].id;
        bots.bots[0].state = State::Roaming;
        assert!(bots.bots[0].inventory.is_none());
        assert!(bots.damage(victim, 10.0, Killer::Bot(attacker)).is_none());
        assert_eq!(bots.bots[0].cover_attacker, Some(attacker));
    }

    #[test]
    fn teammate_difficulty_parser_matches_all_launcher_words() {
        use crate::gameplay::{parse_teammate_difficulty, TeammateDifficulty};
        for (word, expected) in [
            ("off", TeammateDifficulty::Off),
            ("easy", TeammateDifficulty::Easy),
            ("mid", TeammateDifficulty::Mid),
            ("hard", TeammateDifficulty::Hard),
            ("fnc_pro", TeammateDifficulty::FncPro),
            ("mixed", TeammateDifficulty::Mixed),
        ] {
            let json = format!(r#"{{"teammate_difficulty":"{word}"}}"#);
            assert_eq!(parse_teammate_difficulty(&json), expected);
        }
        assert_eq!(crate::player_settings::PlayerSettings::default().bot_count, 99);
    }
}
