//! Server-side checks on what a Windows client (the native match server, `gameserver.rs`) says it did. That client moves its own pawn
//! (ServerMove) and decides its own hits (the ability batch's hit results), so without these a modified client could run or fly at any
//! speed, teleport, shoot through hills or from across the map, and fire faster than any weapon. The owner, 2026-10-22: "make sure
//! there's anti cheat". A broken rule is undone on the spot (the move is put back, the shot is dropped); repeated breaks are flagged
//! for the anti-cheat (`moderation::AntiCheat`), which bans after enough of them in an hour and never bans the owner or admins.
//!
//! Cross-teaming is checked where it can happen, in the shared match (`web_integrity.rs`), which Windows players in cross-play join.

use crate::bots::{Ground, Vec3};
use std::collections::VecDeque;

/// Fastest a pawn on its feet moves sideways (units a second): 1.8.1 sprints at about 600; the rest is margin for lag spikes.
pub const MAX_GROUND_SPEED: f32 = 1_300.0;
/// Fastest sideways while skydiving or gliding.
pub const MAX_AIR_SPEED: f32 = 4_500.0;
/// Fastest a pawn rises (a jump is about 800 a second at its start).
pub const MAX_RISE_SPEED: f32 = 2_500.0;
/// Shorter gaps between moves are not judged on their own (a speed over a few milliseconds is noise).
const MIN_GAP: f32 = 0.2;
/// Highest a non-admin player may hover/climb above known ground without skydiving/gliding before it is flagged as fly-hack.
pub const MAX_ABOVE_GROUND_NO_GLIDE: f32 = 450.0;
/// Longest a non-admin player may stay hovering/climbing above ground without falling before being put back.
pub const MAX_AIR_HOVER_SECS: f32 = 3.5;
/// Deepest a non-admin player may travel below known ground before it is flagged as noclip / undermap hack.
pub const MAX_BELOW_GROUND: f32 = 350.0;
/// Maximum valid player health or shield value (rejects impossible godmode/HP-tampering values).
pub const MAX_VITAL_VALUE: f32 = 100.5;
/// Consecutive ignored server-confirmed hits (>= 15 dmg) within 30s before flagging godmode.
pub const GODMODE_IGNORED_HIT_THRESHOLD: usize = 4;
/// Maximum build/edit actions a human player may submit per second before macro spam protection trips.
pub const MAX_BUILD_EDITS_PER_SECOND: usize = 25;
/// Maximum single-hit damage allowed (blocks one-shot / damage-multiplier hacks).
pub const MAX_SINGLE_HIT_DAMAGE: f32 = 250.0;

/// What the server does with a move.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum MoveVerdict {
    Fine,
    /// Too fast: the pawn goes back here.
    PutBack(Vec3),
}

/// Watches one player's moves (speed, teleport, fly-hack hover, and noclip undermap).
#[derive(Default)]
pub struct MoveGuard {
    last: Option<(Vec3, f32)>,
    last_safe: Option<Vec3>,
    hover_since: Option<(f32, f32)>,
    excused_until: f32,
    /// Moves put back so far.
    pub strikes: u32,
    pub fly_strikes: u32,
    pub noclip_strikes: u32,
}

impl MoveGuard {
    /// The server moved the pawn itself (a rescue, an admin teleport, the shared match's correction): the next moves are not judged
    /// against where it was before.
    pub fn excuse(&mut self, now: f32, seconds: f32) {
        self.excused_until = self.excused_until.max(now + seconds);
        self.last = None;
        self.hover_since = None;
    }

    pub fn check(&mut self, now: f32, at: Vec3, airborne: bool) -> MoveVerdict {
        let Some((from, then)) = self.last else {
            self.last = Some((at, now));
            return MoveVerdict::Fine;
        };
        if now < self.excused_until {
            self.last = Some((at, now));
            return MoveVerdict::Fine;
        }
        let gap = now - then;
        let window = gap.max(MIN_GAP);
        let sideways = ((at.0 - from.0).powi(2) + (at.1 - from.1).powi(2)).sqrt() / window;
        let rise = (at.2 - from.2) / window;
        let limit = if airborne { MAX_AIR_SPEED } else { MAX_GROUND_SPEED };
        if sideways > limit || rise > MAX_RISE_SPEED {
            self.strikes += 1;
            return MoveVerdict::PutBack(from);
        }
        if gap >= MIN_GAP {
            self.last = Some((at, now));
        }
        MoveVerdict::Fine
    }

    /// Detects sustained non-admin flying/hovering (above known ground without falling or gliding)
    /// and undermap noclip hacks (deep below known ground).
    /// Callers MUST skip this for admins/owner and active admin-panel `fly`/`ghost` cheats.
    pub fn check_height(&mut self, now: f32, at: Vec3, ground_z: Option<f32>, airborne: bool) -> Option<(&'static str, Vec3)> {
        if !valid_position(at) || now < self.excused_until || airborne {
            self.hover_since = None;
            return None;
        }
        let Some(g) = ground_z.filter(|g| g.is_finite()) else {
            return None;
        };
        if at.2 < g - MAX_BELOW_GROUND {
            self.noclip_strikes += 1;
            self.hover_since = None;
            let safe = self.last_safe.unwrap_or((at.0, at.1, g + 80.0));
            return Some(("native_noclip", (at.0, at.1, safe.2.max(g + 80.0))));
        }
        if at.2 <= g + MAX_ABOVE_GROUND_NO_GLIDE {
            self.hover_since = None;
            self.last_safe = Some(at);
            return None;
        }
        match self.hover_since {
            None => {
                self.hover_since = Some((now, at.2));
                None
            }
            Some((started_at, prev_z)) => {
                // Falling steadily (e.g. off a tall build or mountain) resets the hover clock so honest falls are never flagged.
                if at.2 < prev_z - 120.0 {
                    self.hover_since = Some((now, at.2));
                    return None;
                }
                if now - started_at >= MAX_AIR_HOVER_SECS {
                    self.fly_strikes += 1;
                    self.hover_since = None;
                    let safe = self.last_safe.unwrap_or((at.0, at.1, g + 80.0));
                    return Some(("native_fly", safe));
                }
                self.hover_since = Some((started_at, at.2.max(prev_z)));
                None
            }
        }
    }
}

/// Watches for non-admin godmode / health-shield tampering (impossible values or repeated ignored server-confirmed hits).
/// Callers MUST skip this for admins/owner and active admin-panel `god` mode.
#[derive(Default)]
pub struct HealthGuard {
    ignored_hits: VecDeque<f32>,
    pub strikes: u32,
}

impl HealthGuard {
    /// Rejects non-finite or over-cap claimed health/shield values.
    pub fn check_reported(&mut self, health: f32, shield: f32) -> Option<&'static str> {
        if !health.is_finite() || !shield.is_finite() || health > MAX_VITAL_VALUE || shield > MAX_VITAL_VALUE || health < -1.0 || shield < -1.0 {
            self.strikes += 1;
            return Some("native_godmode");
        }
        None
    }

    /// Records a server-confirmed hit (`expected_drop >= 15.0`) and returns `true` when enough consecutive hits
    /// left total HP+shield unchanged within 30 seconds.
    pub fn observe_damage(
        &mut self,
        now: f32,
        expected_drop: f32,
        health_before: f32,
        shield_before: f32,
        health_after: f32,
        shield_after: f32,
    ) -> bool {
        if !now.is_finite() || expected_drop < 15.0 {
            return false;
        }
        while self.ignored_hits.front().is_some_and(|t| now - *t > 30.0) {
            self.ignored_hits.pop_front();
        }
        let actual_drop = (health_before + shield_before) - (health_after + shield_after);
        if actual_drop >= 0.5 {
            self.ignored_hits.clear();
            return false;
        }
        self.ignored_hits.push_back(now);
        if self.ignored_hits.len() >= GODMODE_IGNORED_HIT_THRESHOLD {
            self.strikes += 1;
            self.ignored_hits.clear();
            return true;
        }
        false
    }
}

/// Limits build/edit macro spam and impossible single-hit damage multipliers.
#[derive(Default)]
pub struct ActionRateGuard {
    actions: VecDeque<f32>,
    pub strikes: u32,
}

impl ActionRateGuard {
    pub fn allow(&mut self, now: f32, max_per_sec: usize) -> bool {
        if !now.is_finite() {
            return false;
        }
        while self.actions.front().is_some_and(|t| now - *t > 1.0) {
            self.actions.pop_front();
        }
        if self.actions.len() >= max_per_sec {
            self.strikes += 1;
            return false;
        }
        self.actions.push_back(now);
        true
    }
}

/// Rejects impossible single-hit damage values (`NaN`, `Inf`, negative, or above weapon max).
pub fn invalid_damage(damage: f32) -> bool {
    !damage.is_finite() || damage < 0.0 || damage > MAX_SINGLE_HIT_DAMAGE
}

/// Most hits a second any 1.8.1 weapon lands (the minigun and SMG fire about 12 to 13 a second; a shotgun's pellets come in one batch).
pub const MAX_HITS_PER_SECOND: usize = 20;
/// Farthest a hitscan trace counts (well past the 1.8.1 sniper's reach).
pub const MAX_SHOT_RANGE: f32 = 30_000.0;
/// Farthest from the pawn a trace may start (the camera sits behind and above it).
pub const MAX_TRACE_START: f32 = 900.0;
/// Farthest a pickaxe swing reaches from the pawn.
pub const MAX_MELEE_REACH: f32 = 450.0;

/// Counts one player's hits.
#[derive(Default)]
pub struct ShotGuard {
    recent: VecDeque<f32>,
    /// Hits dropped so far.
    pub strikes: u32,
}

impl ShotGuard {
    /// Whether one more hit now is within the fire-rate limit.
    pub fn allow(&mut self, now: f32) -> bool {
        while self.recent.front().is_some_and(|t| now - *t > 1.0) {
            self.recent.pop_front();
        }
        if self.recent.len() >= MAX_HITS_PER_SECOND {
            self.strikes += 1;
            return false;
        }
        self.recent.push_back(now);
        true
    }
}

fn distance(a: Vec3, b: Vec3) -> f32 {
    ((a.0 - b.0).powi(2) + (a.1 - b.1).powi(2) + (a.2 - b.2).powi(2)).sqrt()
}

pub fn valid_position(position: Vec3) -> bool {
    position.0.is_finite() && position.1.is_finite() && position.2.is_finite()
}

/// Why a reported hit cannot have happened, or None when it could: the trace starts near the shooter, ends within range (a melee
/// swing within reach), and no hill stands between (the ends are lifted a little, so a hit at the feet on a slope still counts).
pub fn implausible_hit(shooter: Vec3, from: Vec3, hit: Vec3, melee: bool, ground: Option<&dyn Ground>) -> Option<&'static str> {
    if !valid_position(shooter) || !valid_position(from) || !valid_position(hit) {
        return Some("invalid shot coordinates");
    }
    if melee {
        return (distance(shooter, hit) > MAX_MELEE_REACH).then_some("a pickaxe hit out of reach");
    }
    if distance(shooter, from) > MAX_TRACE_START {
        return Some("a shot traced from away from the player");
    }
    if distance(from, hit) > MAX_SHOT_RANGE {
        return Some("a shot beyond any weapon's range");
    }
    if let Some(ground) = ground {
        if !ground.line_of_sight((from.0, from.1, from.2 + 60.0), (hit.0, hit.1, hit.2 + 60.0)) {
            return Some("a shot through the terrain");
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn invalid_positions_are_rejected_before_hit_calculations() {
        let valid = (0.0, 0.0, 100.0);
        for position in [(f32::NAN, 0.0, 0.0), (0.0, f32::INFINITY, 0.0), (0.0, 0.0, f32::NEG_INFINITY)] {
            assert!(!valid_position(position));
            assert_eq!(implausible_hit(valid, position, valid, false, None), Some("invalid shot coordinates"));
            assert_eq!(implausible_hit(valid, valid, position, true, None), Some("invalid shot coordinates"));
        }
        assert!(valid_position(valid));
    }

    #[test]
    fn running_is_fine_and_a_speed_hack_or_teleport_is_put_back() {
        let mut guard = MoveGuard::default();
        assert_eq!(guard.check(0.0, (0.0, 0.0, 100.0), false), MoveVerdict::Fine);
        // Sprinting: 600 a second.
        assert_eq!(guard.check(0.5, (300.0, 0.0, 100.0), false), MoveVerdict::Fine);
        // 5,000 a second on foot: back to the last good spot.
        assert_eq!(guard.check(1.0, (2_800.0, 0.0, 100.0), false), MoveVerdict::PutBack((300.0, 0.0, 100.0)));
        assert_eq!(guard.strikes, 1);
        // The same speed in the air (a skydive) is allowed.
        assert_eq!(guard.check(1.5, (2_300.0, 0.0, 100.0), true), MoveVerdict::Fine);
        // Flying straight up.
        assert_eq!(guard.check(2.0, (2_300.0, 0.0, 3_000.0), false), MoveVerdict::PutBack((2_300.0, 0.0, 100.0)));
        // After the server moved the pawn itself, a jump across the map is not held against it.
        guard.excuse(2.0, 3.0);
        assert_eq!(guard.check(2.5, (90_000.0, 0.0, 100.0), false), MoveVerdict::Fine);
        assert_eq!(guard.check(3.0, (90_000.0, 0.0, 100.0), false), MoveVerdict::Fine);
    }

    #[test]
    fn batched_moves_share_one_distance_budget() {
        let mut guard = MoveGuard::default();
        let origin = (0.0, 0.0, 100.0);
        assert_eq!(guard.check(0.0, origin, false), MoveVerdict::Fine);
        for step in 1..=4 {
            assert_eq!(guard.check(0.01, (60.0 * step as f32, 0.0, 100.0), false), MoveVerdict::Fine);
        }
        assert_eq!(guard.check(0.02, (300.0, 0.0, 100.0), false), MoveVerdict::PutBack(origin));
        assert_eq!(guard.check(0.03, (0.0, 0.0, 900.0), false), MoveVerdict::PutBack(origin));
        assert_eq!(guard.check(0.25, (150.0, 0.0, 100.0), false), MoveVerdict::Fine);
    }

    #[test]
    fn a_fire_rate_hack_is_capped() {
        let mut guard = ShotGuard::default();
        let allowed = (0..60).filter(|i| guard.allow(*i as f32 / 60.0)).count();
        assert_eq!(allowed, MAX_HITS_PER_SECOND);
        assert!(guard.allow(2.0), "a new second");
    }

    struct Hill;
    impl Ground for Hill {
        fn ground_z(&self, x: f32, _: f32) -> Option<f32> {
            Some(if (4_000.0..6_000.0).contains(&x) { 2_000.0 } else { 0.0 })
        }
        fn line_of_sight(&self, from: Vec3, to: Vec3) -> bool {
            (0..=20).map(|i| i as f32 / 20.0).all(|t| {
                let x = from.0 + (to.0 - from.0) * t;
                let z = from.2 + (to.2 - from.2) * t;
                t == 0.0 || t == 1.0 || z >= self.ground_z(x, 0.0).unwrap()
            })
        }
        fn random_land(&self, _: &mut crate::bots::Rng) -> (f32, f32) {
            (0.0, 0.0)
        }
    }

    #[test]
    fn hits_through_hills_from_afar_or_out_of_reach_are_refused() {
        let me = (0.0, 0.0, 100.0);
        let eye = (-200.0, 0.0, 250.0);
        assert_eq!(implausible_hit(me, eye, (3_000.0, 0.0, 100.0), false, Some(&Hill)), None);
        assert_eq!(implausible_hit(me, eye, (8_000.0, 0.0, 100.0), false, Some(&Hill)), Some("a shot through the terrain"));
        assert_eq!(implausible_hit(me, (5_000.0, 0.0, 100.0), (6_000.0, 0.0, 100.0), false, Some(&Hill)), Some("a shot traced from away from the player"));
        assert_eq!(implausible_hit(me, eye, (40_000.0, 0.0, 100.0), false, None), Some("a shot beyond any weapon's range"));
        assert_eq!(implausible_hit(me, me, (200.0, 0.0, 100.0), true, None), None);
        assert_eq!(implausible_hit(me, me, (2_000.0, 0.0, 100.0), true, None), Some("a pickaxe hit out of reach"));
    }

    #[test]
    fn fly_and_noclip_hacks_are_put_back_while_honest_falls_and_glides_pass() {
        let mut guard = MoveGuard::default();
        assert_eq!(guard.check_height(0.0, (0.0, 0.0, 100.0), Some(100.0), false), None);
        // Hovering high above ground without gliding for > MAX_AIR_HOVER_SECS flags native_fly.
        assert_eq!(guard.check_height(1.0, (0.0, 0.0, 900.0), Some(100.0), false), None);
        assert_eq!(guard.check_height(2.5, (0.0, 0.0, 910.0), Some(100.0), false), None);
        let fly = guard.check_height(4.8, (0.0, 0.0, 920.0), Some(100.0), false);
        assert_eq!(fly, Some(("native_fly", (0.0, 0.0, 100.0))));
        assert_eq!(guard.fly_strikes, 1);

        // Skydiving/gliding high above ground is allowed.
        assert_eq!(guard.check_height(6.0, (0.0, 0.0, 5_000.0), Some(100.0), true), None);

        // Falling steadily off a tall build resets the hover timer and is never flagged.
        assert_eq!(guard.check_height(7.0, (0.0, 0.0, 1_500.0), Some(100.0), false), None);
        assert_eq!(guard.check_height(8.5, (0.0, 0.0, 1_200.0), Some(100.0), false), None);
        assert_eq!(guard.check_height(10.0, (0.0, 0.0, 900.0), Some(100.0), false), None);
        assert_eq!(guard.check_height(11.0, (0.0, 0.0, 600.0), Some(100.0), false), None);

        // Undermap / noclip hack is put back above ground.
        let clip = guard.check_height(12.0, (50.0, 50.0, -400.0), Some(100.0), false);
        assert_eq!(clip, Some(("native_noclip", (50.0, 50.0, 180.0))));
        assert_eq!(guard.noclip_strikes, 1);
    }

    #[test]
    fn godmode_tampering_and_ignored_hits_are_detected() {
        let mut hg = HealthGuard::default();
        assert_eq!(hg.check_reported(100.0, 100.0), None);
        assert_eq!(hg.check_reported(999.0, 0.0), Some("native_godmode"));
        assert_eq!(hg.check_reported(100.0, f32::NAN), Some("native_godmode"));

        // Normal damage resets ignored-hit tracking.
        assert!(!hg.observe_damage(1.0, 25.0, 100.0, 0.0, 100.0, 0.0));
        assert!(!hg.observe_damage(2.0, 25.0, 100.0, 0.0, 75.0, 0.0));
        // Repeated server-confirmed hits leaving HP+shield unchanged trigger godmode detection.
        assert!(!hg.observe_damage(3.0, 30.0, 100.0, 50.0, 100.0, 50.0));
        assert!(!hg.observe_damage(4.0, 30.0, 100.0, 50.0, 100.0, 50.0));
        assert!(!hg.observe_damage(5.0, 30.0, 100.0, 50.0, 100.0, 50.0));
        assert!(hg.observe_damage(6.0, 30.0, 100.0, 50.0, 100.0, 50.0));
        assert_eq!(hg.strikes, 3);
    }

    #[test]
    fn macro_rate_limit_and_damage_cap_block_exploits() {
        let mut guard = ActionRateGuard::default();
        let allowed = (0..60).filter(|i| guard.allow(*i as f32 / 60.0, MAX_BUILD_EDITS_PER_SECOND)).count();
        assert_eq!(allowed, MAX_BUILD_EDITS_PER_SECOND);
        assert!(guard.strikes > 0);
        assert!(guard.allow(2.0, MAX_BUILD_EDITS_PER_SECOND));

        assert!(!invalid_damage(200.0));
        assert!(invalid_damage(9_999.0));
        assert!(invalid_damage(-5.0));
        assert!(invalid_damage(f32::NAN));
    }
}
