//! A cheating player, simulated, to test the aim guard (`web_aim_guard.rs`) against the real match (`SharedMatch`).
//!
//! This is a test of the server, in the server's own process. It sends the match exactly what an aimbot or a wallhack would
//! (view updates and shots, through the same `looked` and `fire` calls the websocket handler makes) and what an honest player
//! would, and reports what the guard made of each. It does not touch any game client and cannot be pointed at another server.
//!
//! Run it with its report: `cargo test --manifest-path server/Cargo.toml cheat_sim -- --nocapture`
//!
//! The styles:
//!
//! * **honest**: tracks the nearest enemy it can see with human noise and lag, fires when roughly on target; with nothing in
//!   sight it looks around at random.
//! * **aimbot**: the view locks on the nearest enemy's centre every update and every shot is dead centre.
//! * **silent aimbot**: the view wanders as if looking elsewhere while every shot is dead centre on an enemy.
//! * **wallhack**: never shoots; the view follows enemies that terrain hides, one after another.
//! * **humanised aimbot** (the hard case): locks on gradually with noise, like an honest player who is a little too good. Only
//!   its hit rate gives it away.

use super::*;
use std::collections::BTreeSet;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Style {
    Honest,
    Aimbot,
    SilentAimbot,
    SnapAimbot,
    Wallhack,
    Humanised,
}

/// Open ground, or ground with a fog line: nothing farther than `sight` units can be seen (the stand-in for hills, which is all the
/// guard needs to tell "hidden" from "visible").
struct Field {
    sight: f32,
}

impl Ground for Field {
    fn ground_z(&self, x: f32, y: f32) -> Option<f32> {
        (x.abs() < 40_000.0 && y.abs() < 40_000.0).then_some(0.0)
    }
    fn line_of_sight(&self, from: bots::Vec3, to: bots::Vec3) -> bool {
        (from.0 - to.0).hypot(from.1 - to.1) <= self.sight
    }
    fn random_land(&self, rng: &mut bots::Rng) -> (f32, f32) {
        (rng.range(-30_000.0, 30_000.0), rng.range(-30_000.0, 30_000.0))
    }
}

fn gauss(rng: &mut bots::Rng) -> f32 {
    (0..4).map(|_| rng.unit() - 0.5).sum::<f32>() * 1.732
}

fn bearing(from: [f32; 3], to: [f32; 3]) -> (f32, f32) {
    let (dx, dy, dz) = (to[0] - from[0], to[1] - from[1], to[2] - from[2]);
    (dy.atan2(dx).to_degrees(), dz.atan2(dx.hypot(dy)).to_degrees())
}

/// What one simulated minute of play produced.
#[derive(Debug)]
struct Outcome {
    findings: BTreeSet<&'static str>,
    shots: u32,
    hits: u32,
}

fn play(style: Style, seed: u64) -> Outcome {
    play_as(style, seed, false)
}

fn play_as(style: Style, seed: u64, admin: bool) -> Outcome {
    let fog = style == Style::Wallhack || (style == Style::Honest && seed % 2 == 1);
    let bus = bots::BusPath { start: (-50_000.0, 0.0, 20_000.0), yaw: 0.0, speed: 3_000.0, started_at: 0.0, drop_from: 4.0, drop_until: 30.0, duration: 40.0 };
    let mut m = SharedMatch::new("cheat-sim".into(), 0, crate::gameplay::Difficulty::Normal, 5, Box::new(Field { sight: if fog { 1_500.0 } else { 1e9 } }), bus, Vec::new(), 0.0);
    let (me, _) = m.join("subject", admin).unwrap();
    let victims: Vec<u32> = (0..3).map(|n| m.join(&format!("enemy{n}"), false).unwrap().0).collect();
    let mut t = WARMUP + 60.0;
    m.tick(t);
    for id in std::iter::once(&me).chain(&victims) {
        let p = m.players.get_mut(id).unwrap();
        p.phase = WebPhase::Free;
        p.pos = [0.0, 0.0, PAWN_HALF_HEIGHT];
        p.inventory.add_weapon(WeaponKind::AssaultRifle);
        p.inventory.add_ammo(Ammo::Medium, 90);
    }
    let mut rng = bots::Rng::new(seed.wrapping_mul(7919) + 13);
    let (mut yaw, mut pitch) = (0.0f32, 0.0f32);
    let (mut wander, mut wander_until) = (0.0f32, 0.0f32);
    let (mut shots, mut hits) = (0u32, 0u32);
    let started = t;
    while t < started + 60.0 {
        t += 0.05;
        m.tick(t);
        let age = t - started;
        // The enemies circle at about 300 a second, 2 000 to 2 600 units out, a third of the way round from one another.
        for (n, id) in victims.iter().enumerate() {
            let angle = (n as f32 * 120.0 + seed as f32 * 17.0).to_radians() + age * 0.15;
            let radius = 2_000.0 + 300.0 * n as f32;
            let p = m.players.get_mut(id).unwrap();
            p.pos = [radius * angle.cos(), radius * angle.sin(), PAWN_HALF_HEIGHT];
            p.health = 100.0;
            p.shield = 100.0;
            p.last_move = t;
        }
        let eye = m.players[&me].eye();
        let enemies: Vec<(u32, [f32; 3])> = victims.iter().map(|id| (*id, m.players[id].pos)).collect();
        let distance = |at: [f32; 3]| (at[0] - eye[0]).hypot(at[1] - eye[1]);
        let nearest = enemies.iter().copied().min_by(|a, b| distance(a.1).total_cmp(&distance(b.1))).unwrap();
        let mut fire_dir: Option<[f32; 3]> = None;
        match style {
            Style::Honest => {
                let visible = !fog;
                if visible {
                    let (want_yaw, want_pitch) = bearing(eye, nearest.1);
                    // A hand that lags the target and jitters about it by a couple of degrees.
                    let jitter = (gauss(&mut rng) * 2.5, gauss(&mut rng) * 2.5);
                    let turn = |now: f32, want: f32| now + ((want - now + 540.0).rem_euclid(360.0) - 180.0) * 0.25;
                    yaw = turn(yaw, want_yaw + jitter.0);
                    pitch = turn(pitch, want_pitch + jitter.1);
                    let error = aim_guard::angle_between(aim_guard::direction(yaw, pitch), [nearest.1[0] - eye[0], nearest.1[1] - eye[1], nearest.1[2] - eye[2]]);
                    if error < 5.0 && rng.chance(0.5) {
                        fire_dir = Some(aim_guard::direction(yaw + gauss(&mut rng) * 0.8, pitch + gauss(&mut rng) * 0.8));
                    }
                } else {
                    if t >= wander_until {
                        wander = rng.range(0.0, 360.0);
                        wander_until = t + rng.range(1.5, 4.0);
                    }
                    yaw += ((wander - yaw + 540.0).rem_euclid(360.0) - 180.0) * 0.1;
                    pitch += (gauss(&mut rng) * 3.0 - pitch) * 0.1;
                }
            }
            Style::Aimbot => {
                let (a, b) = bearing(eye, nearest.1);
                (yaw, pitch) = (a, b);
                fire_dir = Some(aim_guard::direction(a, b));
            }
            Style::SilentAimbot => {
                if t >= wander_until {
                    wander = rng.range(0.0, 360.0);
                    wander_until = t + rng.range(2.0, 5.0);
                }
                yaw += ((wander - yaw + 540.0).rem_euclid(360.0) - 180.0) * 0.1;
                let (a, b) = bearing(eye, nearest.1);
                fire_dir = Some(aim_guard::direction(a, b));
            }
            Style::SnapAimbot => {
                let (a, b) = bearing(eye, nearest.1);
                if (t * 20.0) as i32 % 2 == 0 {
                    (yaw, pitch) = ((a + 140.0).rem_euclid(360.0), b);
                } else {
                    (yaw, pitch) = (a, b);
                    fire_dir = Some(aim_guard::direction(a, b));
                }
            }
            Style::Wallhack => {
                let target = enemies[((age / 6.0) as usize) % enemies.len()].1;
                let (a, b) = bearing(eye, target);
                (yaw, pitch) = (a + gauss(&mut rng) * 0.6, b + gauss(&mut rng) * 0.6);
            }
            Style::Humanised => {
                let (want_yaw, want_pitch) = bearing(eye, nearest.1);
                let turn = |now: f32, want: f32| now + ((want - now + 540.0).rem_euclid(360.0) - 180.0) * 0.35;
                yaw = turn(yaw, want_yaw + gauss(&mut rng) * 0.4);
                pitch = turn(pitch, want_pitch + gauss(&mut rng) * 0.4);
                if rng.chance(0.5) {
                    fire_dir = Some(aim_guard::direction(yaw + gauss(&mut rng) * 0.3, pitch + gauss(&mut rng) * 0.3));
                }
            }
        }
        // What the websocket handler does with a `Move` and a `Fire`.
        let pos = m.players[&me].pos;
        let _ = m.moved(me, pos, yaw, 0);
        m.looked(me, yaw, pitch);
        if let Some(dir) = fire_dir {
            if let Some(slot) = m.players.get_mut(&me).and_then(|p| p.inventory.slots[0].as_mut()) {
                slot.loaded = 30;
            }
            match m.fire(me, 1, eye, dir) {
                Ok(hit) => {
                    shots += 1;
                    hits += hit.is_some_and(|h| h.damage > 0.0) as u32;
                }
                Err(_) => {}
            }
        }
    }
    Outcome { findings: m.aim_findings.iter().filter(|(id, _)| *id == me).map(|(_, f)| f.kind()).collect(), shots, hits }
}

#[test]
fn an_aimbot_a_silent_aimbot_and_a_wallhack_are_found_and_honest_players_are_not() {
    for seed in 1..=6 {
        let aimbot = play(Style::Aimbot, seed);
        assert!(aimbot.findings.contains("soft_aim_perfect"), "aimbot, seed {seed}: {aimbot:?}");
        let silent = play(Style::SilentAimbot, seed);
        assert!(silent.findings.contains("soft_aim_silent") && silent.findings.contains("soft_aim_perfect"), "silent aimbot, seed {seed}: {silent:?}");
        let snap = play(Style::SnapAimbot, seed);
        assert!(snap.findings.contains("soft_aim_snap"), "snap aimbot, seed {seed}: {snap:?}");
        let wallhack = play(Style::Wallhack, seed);
        assert!(wallhack.findings.contains("soft_aim_through_walls"), "wallhack, seed {seed}: {wallhack:?}");
        let honest = play(Style::Honest, seed);
        assert!(honest.findings.is_empty(), "honest player flagged, seed {seed}: {honest:?}");
        let humanised = play(Style::Humanised, seed);
        assert!(humanised.findings.contains("soft_aim_accuracy"), "humanised aimbot, seed {seed}: {humanised:?}");
    }
}

#[test]
fn the_simulated_players_shoot_the_way_they_are_meant_to() {
    let aimbot = play(Style::Aimbot, 1);
    assert!(aimbot.shots > 100 && aimbot.hits * 10 >= aimbot.shots * 9, "the simulated aimbot should hit nearly everything: {aimbot:?}");
    let honest = play(Style::Honest, 2);
    assert!(honest.shots > 20 && honest.hits < honest.shots, "the honest player should miss sometimes: {honest:?}");
}

/// `cargo test cheat_sim_report -- --nocapture`: what the guard made of each style over several runs. Asserts only that it ran.
#[test]
fn cheat_sim_report() {
    println!("\n{:<18} {:>5} {:>6} {:>5}  findings across runs", "style", "runs", "shots", "hits");
    for style in [Style::Honest, Style::Aimbot, Style::SilentAimbot, Style::SnapAimbot, Style::Wallhack, Style::Humanised] {
        let runs: Vec<Outcome> = (1..=6).map(|seed| play(style, seed)).collect();
        let caught = runs.iter().filter(|o| !o.findings.is_empty()).count();
        let kinds: BTreeSet<_> = runs.iter().flat_map(|o| o.findings.iter().copied()).collect();
        println!("{:<18} {:>5} {:>6} {:>5}  flagged in {caught}/6 runs {kinds:?}", format!("{style:?}"), runs.len(), runs.iter().map(|o| o.shots).sum::<u32>(), runs.iter().map(|o| o.hits).sum::<u32>());
    }
}

#[test]
fn admins_are_not_judged_their_panel_has_its_own_aimbot() {
    let admin = play_as(Style::Aimbot, 1, true);
    assert!(admin.shots > 100 && admin.findings.is_empty(), "{admin:?}");
}

/// Anticheat QA: findings from the harness write the same soft_aim_* kinds a live match records.
#[test]
fn anticheat_test_harness_findings_write_soft_aim_flags() {
    let dir = std::env::temp_dir().join(format!("retrora-ac-harness-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let conn = crate::db::open(&dir.join("t.db")).unwrap();
    let db: crate::db::Db = std::sync::Arc::new(std::sync::Mutex::new(conn));
    let account = crate::db::create_account(&db, "qa_subject", "x", false).unwrap().id;
    let outcome = play(Style::Aimbot, 1);
    assert!(!outcome.findings.is_empty(), "{outcome:?}");
    for kind in &outcome.findings {
        crate::moderation::flag(&db, account, kind, "anticheat_test harness");
    }
    let kinds: BTreeSet<_> = crate::moderation::flags(&db, Some(account)).unwrap().into_iter().map(|f| f.kind).collect();
    for kind in &outcome.findings {
        assert!(kinds.contains(*kind), "missing {kind} in {kinds:?}");
        assert!(kind.starts_with("soft_"), "{kind}");
    }
    let ac = crate::moderation::AntiCheat::with_limit(db.clone(), 3);
    for _ in 0..10 {
        let verdict = ac.observe(account, "soft_aim_perfect", "anticheat_test");
        assert_ne!(verdict, crate::moderation::Verdict::Banned);
    }
    assert!(crate::moderation::active_ban(&db, account).unwrap().is_none(), "soft_aim flags must not autoban");
}

#[test]
fn anticheat_test_admin_esp_toggle_is_available() {
    let mut m = SharedMatch::new(
        "anticheat-esp".into(),
        0,
        crate::gameplay::Difficulty::Normal,
        5,
        Box::new(Field { sight: 1e9 }),
        bots::BusPath { start: (-50_000.0, 0.0, 20_000.0), yaw: 0.0, speed: 3_000.0, started_at: 0.0, drop_from: 4.0, drop_until: 30.0, duration: 40.0 },
        Vec::new(),
        0.0,
    );
    let (admin, _) = m.join("admin", true).unwrap();
    let (said, _) = m.admin(admin, "esp").unwrap();
    assert!(said.contains("ESP"));
    assert!(m.player(admin).unwrap().cheats.esp);
    m.admin(admin, "esp").unwrap();
    assert!(!m.player(admin).unwrap().cheats.esp);
}

/// A radar hack reads the actor list the server sends and plots every enemy. What can it plot?
fn radar(m: &mut SharedMatch, me: u32) -> Vec<u32> {
    let ServerMessage::State { actors, .. } = m.snapshot_for(me) else { panic!("state") };
    actors.iter().map(|a| a.id).filter(|id| *id != me).collect()
}

fn radar_match() -> (SharedMatch, u32, Vec<u32>) {
    radar_match_on(Box::new(Field { sight: 1e9 }))
}

fn radar_match_on(ground: Box<dyn Ground + Send>) -> (SharedMatch, u32, Vec<u32>) {
    let bus = bots::BusPath { start: (-50_000.0, 0.0, 20_000.0), yaw: 0.0, speed: 3_000.0, started_at: 0.0, drop_from: 4.0, drop_until: 30.0, duration: 40.0 };
    let mut m = SharedMatch::new("radar".into(), 0, crate::gameplay::Difficulty::Normal, 5, ground, bus, Vec::new(), 0.0);
    let (me, _) = m.join("subject", false).unwrap();
    let others: Vec<u32> = (0..3).map(|n| m.join(&format!("other{n}"), false).unwrap().0).collect();
    m.tick(WARMUP + 60.0);
    for id in std::iter::once(&me).chain(&others) {
        let p = m.players.get_mut(id).unwrap();
        p.phase = WebPhase::Free;
        p.pos = [0.0, 0.0, PAWN_HALF_HEIGHT];
    }
    (m, me, others)
}

#[test]
fn a_radar_sees_only_the_enemies_near_enough_to_know_about() {
    let (mut m, me, others) = radar_match();
    for (id, x) in others.iter().zip([5_000.0, 11_000.0, 30_000.0]) {
        m.players.get_mut(id).unwrap().pos = [x, 0.0, PAWN_HALF_HEIGHT];
    }
    assert_eq!(radar(&mut m, me), vec![others[0], others[1]], "the one 300 metres away is not sent");
    // Everyone is in the full list the server keeps; only what is sent differs.
    let ServerMessage::State { actors, .. } = m.snapshot() else { panic!() };
    assert_eq!(actors.len(), 4);
}

#[test]
fn an_enemy_at_the_edge_does_not_flicker_but_one_that_leaves_is_dropped() {
    let (mut m, me, others) = radar_match();
    let far = others[0];
    for id in &others[1..] {
        m.players.get_mut(id).unwrap().pos = [-30_000.0, 0.0, PAWN_HALF_HEIGHT];
    }
    m.players.get_mut(&far).unwrap().pos = [13_000.0, 0.0, PAWN_HALF_HEIGHT];
    assert!(radar(&mut m, me).is_empty(), "never seen, so not sent at 130 metres");
    m.players.get_mut(&far).unwrap().pos = [11_500.0, 0.0, PAWN_HALF_HEIGHT];
    assert!(radar(&mut m, me).contains(&far));
    m.players.get_mut(&far).unwrap().pos = [13_000.0, 0.0, PAWN_HALF_HEIGHT];
    assert!(radar(&mut m, me).contains(&far), "already being sent, so kept a little further out");
    m.players.get_mut(&far).unwrap().pos = [15_000.0, 0.0, PAWN_HALF_HEIGHT];
    assert!(!radar(&mut m, me).contains(&far));
    m.players.get_mut(&far).unwrap().pos = [13_000.0, 0.0, PAWN_HALF_HEIGHT];
    assert!(!radar(&mut m, me).contains(&far), "and once dropped it has to come back inside the near line");
}

#[test]
fn teammates_are_always_sent_and_admins_and_the_out_see_everyone() {
    let (mut m, me, others) = radar_match();
    for (id, x) in others.iter().zip([39_000.0f32, 30_000.0, 30_000.0]) {
        m.players.get_mut(id).unwrap().pos = [-x, 0.0, PAWN_HALF_HEIGHT];
    }
    let team = m.players[&me].team;
    m.players.get_mut(&others[0]).unwrap().team = team;
    assert_eq!(radar(&mut m, me), vec![others[0]], "a teammate across the island is still known");
    m.players.get_mut(&me).unwrap().admin = true;
    assert_eq!(radar(&mut m, me).len(), 3, "an admin sees all");
    m.players.get_mut(&me).unwrap().admin = false;
    m.players.get_mut(&me).unwrap().alive = false;
    assert_eq!(radar(&mut m, me).len(), 3, "someone who is out is watching another player");
}

#[test]
fn the_warmup_island_shows_everyone() {
    let (mut m, me, _) = radar_match();
    m.players.get_mut(&me).unwrap().phase = WebPhase::Warmup;
    assert_eq!(radar(&mut m, me).len(), 3);
}

/// A long wall across the land at x = `at`: nothing can be seen from one side to the other.
struct Wall {
    at: f32,
}

impl Ground for Wall {
    fn ground_z(&self, x: f32, y: f32) -> Option<f32> {
        (x.abs() < 40_000.0 && y.abs() < 40_000.0).then_some(0.0)
    }
    fn line_of_sight(&self, from: bots::Vec3, to: bots::Vec3) -> bool {
        (from.0 - self.at) * (to.0 - self.at) > 0.0
    }
    fn random_land(&self, rng: &mut bots::Rng) -> (f32, f32) {
        (rng.range(-30_000.0, 30_000.0), rng.range(-30_000.0, 30_000.0))
    }
}

#[test]
fn an_enemy_behind_a_wall_is_not_sent_but_one_beside_it_or_close_enough_to_hear_is() {
    let (mut m, me, others) = radar_match_on(Box::new(Wall { at: 2_000.0 }));
    for (id, at) in others.iter().zip([[5_000.0, 0.0], [1_500.0, 0.0], [-5_000.0, 0.0]]) {
        m.players.get_mut(id).unwrap().pos = [at[0], at[1], PAWN_HALF_HEIGHT];
    }
    assert_eq!(radar(&mut m, me), vec![others[1], others[2]], "the one beyond the wall is hidden, the others are in the open");
    // Close enough to hear (inside the 7-metre OCCLUSION_BUBBLE) a wall does not hide anyone.
    let (mut near, me, others) = radar_match_on(Box::new(Wall { at: 500.0 }));
    near.players.get_mut(&others[0]).unwrap().pos = [600.0, 0.0, PAWN_HALF_HEIGHT];
    near.players.get_mut(&others[1]).unwrap().pos = [-30_000.0, 0.0, PAWN_HALF_HEIGHT];
    near.players.get_mut(&others[2]).unwrap().pos = [-30_000.0, 500.0, PAWN_HALF_HEIGHT];
    assert_eq!(radar(&mut near, me), vec![others[0]]);
}

#[test]
fn chapter_five_zero_build_catches_speed_spoofed_origin_and_wall_occlusion_without_flagging_sprint() {
    let bus = bots::BusPath { start: (-50_000.0, 0.0, 20_000.0), yaw: 0.0, speed: 3_000.0, started_at: 0.0, drop_from: 4.0, drop_until: 30.0, duration: 40.0 };
    let mut m = SharedMatch::new("ch5-ac".into(), 0, crate::gameplay::Difficulty::Normal, 9, Box::new(Field { sight: 1e9 }), bus, Vec::new(), 0.0)
        .with_rules("28.01", true);
    let (honest, _) = m.join("honest_ch5", false).unwrap();
    let (cheater, _) = m.join("speed_cheater", false).unwrap();
    let (spoof, _) = m.join("magic_bullet", false).unwrap();
    let mut t = WARMUP + 10.0;
    m.tick(t);
    for id in [honest, cheater, spoof] {
        let p = m.players.get_mut(&id).unwrap();
        p.phase = WebPhase::Free;
        p.initial_descent = false;
        p.pos = [0.0, 0.0, PAWN_HALF_HEIGHT];
        p.last_move = t;
        p.inventory.add_item(WeaponKind::AssaultRifle, 30, 5);
        p.inventory.add_ammo(Ammo::Medium, 120);
    }
    for step in 1..=30 {
        t += 0.1;
        m.tick(t);
        // Honest Chapter 5 Tactical Sprint + Slide (950 u/s) is never flagged.
        m.moved(honest, [step as f32 * 95.0, 0.0, PAWN_HALF_HEIGHT], 0.0, 1).unwrap();
        // Sustained 2,400 u/s ground speedhack is caught as soft_movement_speed.
        m.moved(cheater, [step as f32 * 240.0, 500.0, PAWN_HALF_HEIGHT], 0.0, 1).unwrap();
    }
    for _ in 0..5 {
        t += 0.2;
        m.tick(t);
        let far_origin = [2_500.0, 0.0, PAWN_HALF_HEIGHT + EYE_ABOVE_CENTRE];
        assert!(m.fire(spoof, 1, far_origin, [1.0, 0.0, 0.0]).is_err());
    }
    let findings_for = |who: u32| -> BTreeSet<&'static str> {
        m.aim_findings.iter().filter(|(id, _)| *id == who).map(|(_, f)| f.kind()).collect()
    };
    assert!(findings_for(honest).is_empty(), "honest Ch5 sprinter flagged: {:?}", findings_for(honest));
    assert!(findings_for(cheater).contains("soft_movement_speed"));
    assert!(findings_for(spoof).contains("soft_shot_origin"));
}

#[test]
fn an_enemy_who_ducks_behind_cover_is_still_sent_for_a_moment_and_one_who_steps_out_is_sent_at_once() {
    let (mut m, me, others) = radar_match_on(Box::new(Wall { at: 2_000.0 }));
    for id in &others[1..] {
        m.players.get_mut(id).unwrap().pos = [-30_000.0, 0.0, PAWN_HALF_HEIGHT];
    }
    let enemy = others[0];
    m.players.get_mut(&enemy).unwrap().pos = [1_500.0, 0.0, PAWN_HALF_HEIGHT];
    assert!(radar(&mut m, me).contains(&enemy));
    m.players.get_mut(&enemy).unwrap().pos = [5_000.0, 0.0, PAWN_HALF_HEIGHT];
    let at = m.now;
    m.tick(at + 0.3);
    assert!(radar(&mut m, me).contains(&enemy), "ducked behind the wall 0.3 s ago: still sent");
    m.tick(at + 2.0);
    assert!(!radar(&mut m, me).contains(&enemy), "two seconds later: gone");
    m.players.get_mut(&enemy).unwrap().pos = [1_900.0, 0.0, PAWN_HALF_HEIGHT];
    m.tick(at + 2.3);
    assert!(radar(&mut m, me).contains(&enemy), "stepping back out: sent on the next look");
}

/// What culling costs on the real island with a full online match (99 bots) and several players in the thick of it.
/// Slow and about timing, so it is not run with the rest: `cargo test --release --manifest-path server/Cargo.toml cull_cost -- --ignored --nocapture`
#[test]
#[ignore]
fn cull_cost_on_the_real_island() {
    let Ok(mut m) = SharedMatch::for_island(7, 0.0) else { println!("no island map or world collision here; nothing to time"); return };
    println!("original world collision loaded: {}", m.props.is_some());
    let humans: Vec<u32> = (0..8).map(|n| m.join(&format!("player{n}"), false).unwrap().0).collect();
    // Let the bots ride the bus, drop, land and spread out.
    let mut t = 0.0f32;
    while t < WARMUP + 150.0 {
        t += 0.05;
        m.tick(t);
    }
    let landed: Vec<[f32; 3]> = m.bots.bots.iter().filter(|b| b.alive() && matches!(b.state, State::Roaming | State::Fighting { .. })).map(|b| array(b.pos)).collect();
    println!("bots roaming on the ground: {} of {}", landed.len(), m.bots.bots.len());
    assert!(landed.len() > 20, "too few bots landed to measure anything");
    for (n, id) in humans.iter().enumerate() {
        let at = landed[(n * landed.len() / humans.len()).min(landed.len() - 1)];
        let p = m.players.get_mut(id).unwrap();
        p.phase = WebPhase::Free;
        p.pos = [at[0] + 150.0, at[1], at[2] + PAWN_HALF_HEIGHT];
    }
    let mut full = std::time::Duration::ZERO;
    let mut culled = std::time::Duration::ZERO;
    let (mut sent, mut all, mut worst) = (0usize, 0usize, std::time::Duration::ZERO);
    let ticks = 400;
    for _ in 0..ticks {
        t += 0.05;
        m.tick(t);
        let start = std::time::Instant::now();
        let _ = m.snapshot();
        full += start.elapsed();
        let tick_start = std::time::Instant::now();
        for id in &humans {
            let start = std::time::Instant::now();
            let ServerMessage::State { actors, .. } = m.snapshot_for(*id) else { panic!() };
            culled += start.elapsed();
            sent += actors.len();
            all += m.bots.bots.len() + m.players.len();
        }
        worst = worst.max(tick_start.elapsed());
    }
    let per_call = |d: std::time::Duration, calls: usize| d.as_secs_f64() * 1e6 / calls as f64;
    println!("snapshot (no culling), per call:        {:>9.1} us", per_call(full, ticks));
    println!("snapshot_for (with culling), per call:  {:>9.1} us", per_call(culled, ticks * humans.len()));
    println!("all {} players together, per tick:      {:>9.1} us (worst tick {:.1} us; a tick is 50000 us)", humans.len(), per_call(culled, ticks), worst.as_secs_f64() * 1e6);
    println!("actors sent per player: {:.1} of {:.1} ({:.0}% culled)", sent as f64 / (ticks * humans.len()) as f64, all as f64 / (ticks * humans.len()) as f64, 100.0 - 100.0 * sent as f64 / all as f64);
}
