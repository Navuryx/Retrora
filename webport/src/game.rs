use crate::bridge::{self, Match, StormView};
use crate::build::{self, Built, Builds, Material, Piece};
use crate::player::{Input, Phase, Player, MAX_HEALTH, MAX_SHIELD};
use crate::solo::{Pickup, Settings, Solo};
use crate::stream::Draw;
use crate::terrain::{Camera, HeightMap};
use crate::weapons::{WeaponKind, SLOTS};
use std::collections::{HashMap, HashSet, VecDeque};

pub const YOU: u32 = 100;
const HIT_MARKER_SECONDS: f32 = 0.25;
const HURT_SECONDS: f32 = 0.5;
const TOAST_SECONDS: f32 = 3.0;
const TOASTS: usize = 4;

const GAME_KEYS: [&str; 27] = [
    "KeyW", "KeyA", "KeyS", "KeyD", "KeyE", "KeyR", "KeyF", "KeyC", "Space", "ShiftLeft", "ShiftRight", "ControlLeft", "ControlRight", "ArrowUp", "ArrowDown", "ArrowLeft", "ArrowRight", "Digit1", "Digit2", "Digit3", "Digit4", "Digit5",
    "KeyQ", "F1", "F2", "F3", "F4",
];
/// What a pickaxe swing gives from a tree, a rock or a car, as in 1.8.1 (wood, stone, metal).
const HARVEST: [u32; 3] = [10, 8, 6];
const PICKAXE_STRUCTURE_DAMAGE: f32 = 50.0;
const BUILD_EVERY: f32 = 0.15;
const MAX_MATERIALS: u32 = 999;

pub fn is_game_key(code: &str) -> bool {
    GAME_KEYS.contains(&code)
}

#[derive(Default)]
pub struct FrameInput {
    pub held: HashSet<String>,
    pub pressed: Vec<String>,
    pub look: (f32, f32),
    pub stick: (f32, f32),
    pub fire: bool,
    pub wheel: i32,
    /// Right mouse or the left trigger: aim, or in build mode the material switch.
    pub aim: bool,
}

pub struct Game {
    pub solo: Solo,
    pub you: Player,
    pub feed: Match,
    pub sensitivity: f32,
    pub invert_y: bool,
    toasts: VecDeque<(f32, String)>,
    hit_at: f32,
    fire_latched: bool,
    pub builds: Builds,
    /// In build mode: the piece and material in hand.
    pub building: Option<(Piece, Material)>,
    build_turn: u8,
    last_piece: Piece,
    last_build: f32,
    aim_was: bool,
    piece_handles: HashMap<u32, usize>,
}

impl Game {
    pub fn new(map: HeightMap, actors_json: Option<&str>, settings: Settings, name: &str) -> Game {
        let solo = Solo::new(map, actors_json, settings);
        let mut you = Player::new(YOU, name);
        you.ride(solo.bus.pos());
        you.yaw = solo.bus.yaw();
        let mut feed = Match::default();
        feed.apply(solo.welcome(YOU), 0.0);
        Game {
            solo,
            you,
            feed,
            sensitivity: 1.0,
            invert_y: false,
            toasts: VecDeque::new(),
            hit_at: f32::NEG_INFINITY,
            fire_latched: false,
            builds: Builds::default(),
            building: None,
            build_turn: 0,
            last_piece: Piece::Wall,
            last_build: f32::NEG_INFINITY,
            aim_was: false,
            piece_handles: HashMap::new(),
        }
    }

    pub fn over(&self) -> bool {
        !self.you.alive || self.solo.ended.is_some()
    }

    fn toast(&mut self, text: String) {
        self.toasts.push_back((self.solo.time, text));
        while self.toasts.len() > TOASTS {
            self.toasts.pop_front();
        }
    }

    fn movement(&self, input: &FrameInput) -> Input {
        let mut m = Input::from_keys(|code| input.held.contains(code));
        m.forward = (m.forward - input.stick.1).clamp(-1.0, 1.0);
        m.right = (m.right + input.stick.0).clamp(-1.0, 1.0);
        m.jump = input.pressed.iter().any(|c| c == "Space");
        m
    }

    fn material_in_hand(&self) -> Material {
        self.building.map(|b| b.1).unwrap_or(Material::Wood)
    }

    fn actions(&mut self, input: &FrameInput) {
        let pieces = [("F1", Piece::Wall), ("F2", Piece::Floor), ("F3", Piece::Stair), ("F4", Piece::Roof)];
        for code in &input.pressed {
            if let Some(&(_, piece)) = pieces.iter().find(|(k, _)| k == code) {
                self.building = Some((piece, self.material_in_hand()));
                self.last_piece = piece;
                continue;
            }
            match code.as_str() {
                "KeyQ" => {
                    self.building = match self.building {
                        Some(_) => None,
                        None => Some((self.last_piece, self.material_in_hand())),
                    };
                }
                "KeyR" if self.building.is_some() => self.build_turn = (self.build_turn + 1) % 4,
                "KeyF" => {
                    self.building = None;
                    self.you.inventory.select(0);
                }
                "KeyR" => self.you.inventory.reload(),
                "KeyE" => {
                    if let Pickup::Opened(got) = self.solo.interact(&mut self.you) {
                        for g in got {
                            self.toast(g);
                        }
                    }
                }
                digit if digit.starts_with("Digit") => {
                    if let Ok(n) = digit[5..].parse::<usize>() {
                        if (1..=SLOTS).contains(&n) {
                            self.building = None;
                            self.you.inventory.select(n);
                        }
                    }
                }
                _ => {}
            }
        }
        match self.building {
            Some((piece, material)) => {
                if input.wheel != 0 {
                    let k = Piece::ALL.iter().position(|p| *p == piece).unwrap_or(0) as i32;
                    let next = Piece::ALL[(k + input.wheel.signum()).rem_euclid(4) as usize];
                    self.building = Some((next, material));
                    self.last_piece = next;
                }
                if input.aim && !self.aim_was {
                    let next = Material::ALL[(material.index() + 1) % 3];
                    self.building = Some((self.building.map(|b| b.0).unwrap_or(piece), next));
                }
            }
            None if input.wheel != 0 => self.you.inventory.cycle(input.wheel.signum()),
            None => {}
        }
        self.aim_was = input.aim;
    }

    /// The piece you would place now: in the cell ahead, turned your way (and by R).
    pub fn ghost(&self) -> Option<Built> {
        let (piece, material) = self.building?;
        if !self.you.alive || self.you.phase != Phase::Ground {
            return None;
        }
        let (slot, turn) = build::target(self.you.pos, self.you.yaw, self.you.pitch, piece);
        Some(Built { id: 0, slot, material, turn: (turn + self.build_turn) % 4, health: material.health() })
    }

    fn place_piece(&mut self) {
        let Some(g) = self.ghost() else { return };
        if self.solo.time - self.last_build < BUILD_EVERY || self.builds.get(&g.slot).is_some() {
            return;
        }
        let have = &mut self.you.materials[g.material.index()];
        if *have < build::COST && !self.you.cheats.ammo {
            self.toast(format!("Not enough {}", g.material.name().to_ascii_lowercase()));
            self.last_build = self.solo.time;
            return;
        }
        if !self.you.cheats.ammo {
            *have -= build::COST;
        }
        self.last_build = self.solo.time;
        let Some(id) = self.builds.place(g.slot, g.material, g.turn) else { return };
        if let Some(solid) = &self.solo.terrain.solid {
            let mut w = solid.borrow_mut();
            build::add_shapes(&mut w);
            if let Some(k) = w.add_tagged(build::shape_id(g.slot.piece), &build::transform(&Built { id, ..g }), id) {
                self.piece_handles.insert(id, k);
            }
        }
    }

    fn damage_piece(&mut self, id: u32, amount: f32) {
        if self.builds.damage(id, amount) {
            if let (Some(k), Some(solid)) = (self.piece_handles.remove(&id), &self.solo.terrain.solid) {
                solid.borrow_mut().remove_placement(k);
            }
        }
    }

    fn shoot(&mut self, fire: bool, camera: &Camera) {
        if !fire {
            self.fire_latched = false;
            return;
        }
        if self.you.phase != Phase::Ground {
            return;
        }
        if self.building.is_some() {
            self.place_piece();
            return;
        }
        let automatic = self.you.inventory.current().stats().automatic;
        if self.fire_latched && !automatic {
            return;
        }
        let Some(stats) = self.you.inventory.try_fire() else { return };
        self.fire_latched = true;
        let f = camera.forward();
        let back = self.you.camera_back();
        let origin = [camera.position[0] + f[0] * back, camera.position[1] + f[1] * back, camera.position[2] + f[2] * back];
        let shot = self.solo.fire(&mut self.you, &stats, origin, f);
        if shot.hit.is_some() {
            self.hit_at = self.solo.time;
            return;
        }
        // Nobody hit: what the shot met first, a built piece or (for a pickaxe) something to harvest.
        let pickaxe = self.you.inventory.current() == WeaponKind::Pickaxe;
        let reach = stats.range + back;
        let end = [origin[0] + f[0] * reach, origin[1] + f[1] * reach, origin[2] + f[2] * reach];
        let hit = self.solo.terrain.solid.as_ref().and_then(|s| s.borrow().segment_hit(origin, end));
        let Some(hit) = hit else { return };
        if hit.tag != 0 {
            self.damage_piece(hit.tag, if pickaxe { PICKAXE_STRUCTURE_DAMAGE } else { stats.damage_at(hit.t * reach) });
            self.hit_at = self.solo.time;
        } else if let (true, Some(m)) = (pickaxe, hit.harvest) {
            let have = &mut self.you.materials[m as usize];
            *have = (*have + HARVEST[m as usize]).min(MAX_MATERIALS);
            self.hit_at = self.solo.time;
        }
    }

    pub fn frame(&mut self, input: &FrameInput, dt: f32, fov: f32) {
        if self.solo.ended.is_some() {
            return;
        }
        let pitch_sign = if self.invert_y { -1.0 } else { 1.0 };
        self.you.look(input.look.0 * self.sensitivity, input.look.1 * self.sensitivity * pitch_sign);
        if self.you.alive {
            let movement = self.movement(input);
            self.actions(input);
            self.you.update(&movement, dt, &self.solo.terrain);
            self.you.inventory.tick(dt);
            let camera = self.camera(fov);
            self.shoot(input.fire, &camera);
        }
        let messages = self.solo.step(dt, std::slice::from_mut(&mut self.you));
        let now = self.solo.time as f64;
        for m in messages {
            self.feed.apply(m, now);
        }
        let now = self.solo.time;
        while self.toasts.front().is_some_and(|(t, _)| now - t > TOAST_SECONDS) {
            self.toasts.pop_front();
        }
    }

    pub fn camera(&self, fov: f32) -> Camera {
        self.you.camera(&self.solo.terrain, fov)
    }

    /// One admin panel command (F2): `fly`, `god`, `ammo` (switches), `heal`, `give:<rifle|shotgun|pistol>`,
    /// `tp:<x>,<y>`, `win`. The page only offers the panel to admins; offline it is your own match.
    pub fn admin(&mut self, command: &str) -> Result<String, String> {
        let (verb, arg) = command.split_once(':').unwrap_or((command, ""));
        let on = |v: bool| if v { "on" } else { "off" };
        let you = &mut self.you;
        let said = match verb {
            "fly" => {
                you.cheats.fly = !you.cheats.fly;
                format!("Fly {}", on(you.cheats.fly))
            }
            "god" => {
                you.cheats.god = !you.cheats.god;
                format!("God mode {}", on(you.cheats.god))
            }
            "ammo" => {
                you.cheats.ammo = !you.cheats.ammo;
                you.inventory.infinite = you.cheats.ammo;
                format!("Infinite ammo {}", on(you.cheats.ammo))
            }
            "heal" => {
                you.health = MAX_HEALTH;
                you.shield = MAX_SHIELD;
                "Full health and shield".to_string()
            }
            "mats" => {
                you.materials = [MAX_MATERIALS; 3];
                "999 wood, stone and metal".to_string()
            }
            "give" => {
                let kind = match arg {
                    "rifle" => WeaponKind::AssaultRifle,
                    "shotgun" => WeaponKind::Shotgun,
                    "pistol" => WeaponKind::Pistol,
                    other => return Err(format!("no weapon called {other:?}")),
                };
                let stats = kind.stats();
                you.inventory.add_weapon(kind);
                if let Some(ammo) = stats.ammo {
                    you.inventory.add_ammo(ammo, stats.ammo_pack() * 3);
                }
                format!("Gave {}", stats.name)
            }
            "tp" => {
                let mut xy = arg.split(',').map(|v| v.trim().parse::<f32>());
                let (Some(Ok(x)), Some(Ok(y))) = (xy.next(), xy.next()) else { return Err("tp needs x,y".into()) };
                if you.phase == Phase::Bus {
                    you.jump_out();
                }
                you.teleport(x, y, &self.solo.terrain);
                format!("Teleported to {x:.0}, {y:.0}")
            }
            "win" => {
                let n = self.solo.eliminate_bots(&mut self.you);
                format!("Eliminated {n} bots")
            }
            other => return Err(format!("unknown command {other:?}")),
        };
        self.toast(said.clone());
        Ok(said)
    }

    pub fn storm(&self) -> Option<StormView> {
        self.feed.storm
    }

    /// Everyone, the items and the bus, then the built pieces (all opaque); and the piece about to be placed, see-through.
    pub fn instances(&self, props: bridge::Props, lengths: &std::collections::HashMap<u8, f32>) -> ((Vec<f32>, Vec<Draw>), (Vec<f32>, Vec<Draw>)) {
        let actors = self.feed.snapshots.latest().unwrap_or(&[]);
        let bus = (!self.solo.bus.done()).then(|| (self.solo.bus.pos(), self.solo.bus.yaw()));
        let (mut out, mut draws) = bridge::prop_scene(actors, &self.feed.items, None, bus, props, self.solo.time, lengths);
        let ghost = self.ghost();
        let ((pieces, piece_draws), ghosts) = build::scene(&self.builds, ghost.as_ref(), props);
        let offset = (out.len() / crate::stream::INSTANCE_FLOATS) as u32;
        out.extend(pieces);
        draws.extend(piece_draws.into_iter().map(|d| Draw { first_instance: d.first_instance + offset, ..d }));
        ((out, draws), ghosts)
    }

    pub fn debug_json(&self) -> String {
        let me = self.you.pos;
        let flat = |p: [f32; 3]| ((p[0] - me[0]).powi(2) + (p[1] - me[1]).powi(2)).sqrt();
        let bot = self.solo.bots.iter().map(|b| &b.body).filter(|b| b.alive && b.phase != Phase::Bus).min_by(|a, b| flat(a.pos).total_cmp(&flat(b.pos)));
        let item = self.solo.items.iter().filter(|i| !i.opened).min_by(|a, b| flat(a.pos).total_cmp(&flat(b.pos)));
        serde_json::json!({
            "pos": me,
            "bot": bot.map(|b| serde_json::json!({ "name": b.name, "pos": b.pos, "distance": flat(b.pos).round(), "health": b.health, "shield": b.shield })),
            "item": item.map(|i| serde_json::json!({ "kind": i.kind, "pos": i.pos, "distance": flat(i.pos).round() })),
            "bots_alive": self.solo.bots.iter().filter(|b| b.body.alive).count(),
            "items": self.solo.items.len(),
        })
        .to_string()
    }

    pub fn hud_json(&self) -> String {
        let you = &self.you;
        let inv = &you.inventory;
        let stats = inv.current().stats();
        let now = self.solo.time;
        let slots: Vec<serde_json::Value> = (0..=SLOTS)
            .map(|i| {
                let kind = if i == 0 { Some(WeaponKind::Pickaxe) } else { inv.slots[i - 1].map(|s| s.kind) };
                let loaded = if i == 0 { None } else { inv.slots[i - 1].map(|s| s.loaded) };
                serde_json::json!({ "name": kind.map(|k| k.stats().name), "loaded": loaded })
            })
            .collect();
        let ended = if self.solo.ended == Some(Some(YOU)) {
            serde_json::json!({ "won": true, "place": 1, "kills": you.kills })
        } else if !you.alive {
            serde_json::json!({ "won": false, "by": you.eliminated_by, "place": you.place, "kills": you.kills })
        } else {
            serde_json::Value::Null
        };
        let bus = &self.solo.bus;
        serde_json::json!({
            "phase": you.phase.name(),
            "health": you.health.round(),
            "shield": you.shield.round(),
            "max_health": MAX_HEALTH,
            "max_shield": MAX_SHIELD,
            "weapon": stats.name,
            "loaded": inv.slot().map(|s| s.loaded),
            "magazine": stats.magazine,
            "reserve": stats.ammo.map(|a| inv.reserve(a)),
            "reloading": inv.reloading > 0.0,
            "slot": inv.selected,
            "slots": slots,
            "players_left": self.feed.players_left,
            "kills": you.kills,
            "storm": self.feed.storm,
            "feed": self.feed.feed,
            "toasts": self.toasts.iter().map(|(_, t)| t.clone()).collect::<Vec<_>>(),
            "prompt": self.solo.prompt(you),
            "pos": [you.pos[0].round(), you.pos[1].round(), you.pos[2].round()],
            "yaw": you.yaw.round(),
            "bus": { "from": [bus.from[0], bus.from[1]], "to": [bus.to[0], bus.to[1]], "at": [bus.pos()[0].round(), bus.pos()[1].round()], "done": bus.done() },
            "hit": now - self.hit_at < HIT_MARKER_SECONDS,
            "hurt": now - you.hurt_at < HURT_SECONDS,
            "time": now,
            "ended": ended,
            "cheats": { "fly": you.cheats.fly, "god": you.cheats.god, "ammo": you.cheats.ammo },
            "materials": you.materials,
            "building": self.building.map(|(p, m)| serde_json::json!({ "piece": p.name(), "material": m.name(), "pieces": build::Piece::ALL.iter().map(|q| q.name()).collect::<Vec<_>>() })),
        })
        .to_string()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::player::tests::flat;

    fn game() -> Game {
        Game::new(flat(100, Some(36)).map, None, Settings { bots: 3, seed: 5, storm_speed: 1.0 }, "Tester")
    }

    fn press(code: &str) -> FrameInput {
        FrameInput { pressed: vec![code.to_string()], ..Default::default() }
    }

    #[test]
    fn a_match_goes_from_the_bus_to_the_ground() {
        let mut g = game();
        assert_eq!(g.you.phase, Phase::Bus);
        g.frame(&FrameInput::default(), 0.1, 80.0);
        g.frame(&press("Space"), 0.1, 80.0);
        assert_eq!(g.you.phase, Phase::Skydive);
        for _ in 0..400 {
            g.frame(&FrameInput::default(), 0.1, 80.0);
        }
        assert_eq!(g.you.phase, Phase::Ground);
        let hud: serde_json::Value = serde_json::from_str(&g.hud_json()).unwrap();
        assert_eq!(hud["phase"], "ground");
        assert_eq!(hud["weapon"], "Pickaxe");
        assert_eq!(hud["slots"].as_array().unwrap().len(), SLOTS + 1);
        assert!(hud["storm"]["radius"].as_f64().unwrap() > 0.0);
    }

    #[test]
    fn keys_pick_up_switch_and_the_hud_shows_ammo() {
        let mut g = game();
        g.you = Player::standing(YOU, "Tester", [5000.0, 5000.0, 100.0]);
        g.solo.bus.progress = 1.0;
        g.solo.items.push(bridge::Item { id: 1, kind: bridge::ItemKind::Pickup, pos: [5050.0, 5000.0, 120.0], asset: "WID_Assault_Auto_Athena_C_Ore_T02".into(), count: 60, opened: false });
        let hud: serde_json::Value = serde_json::from_str(&g.hud_json()).unwrap();
        assert_eq!(hud["prompt"], "Pick up Assault Rifle");
        g.frame(&press("KeyE"), 0.05, 80.0);
        let hud: serde_json::Value = serde_json::from_str(&g.hud_json()).unwrap();
        assert_eq!((hud["weapon"].as_str(), hud["loaded"].as_u64(), hud["reserve"].as_u64()), (Some("Assault Rifle"), Some(30), Some(60)));
        assert_eq!(hud["toasts"][0], "Assault Rifle");
        g.frame(&press("KeyF"), 0.05, 80.0);
        assert_eq!(g.you.inventory.current(), WeaponKind::Pickaxe);
        g.frame(&FrameInput { wheel: 1, ..Default::default() }, 0.05, 80.0);
        assert_eq!(g.you.inventory.current(), WeaponKind::AssaultRifle);
        g.frame(&FrameInput { fire: true, ..Default::default() }, 0.3, 80.0);
        assert_eq!(g.you.inventory.slot().unwrap().loaded, 29);
    }

    #[test]
    fn dying_shows_who_did_it_and_the_place() {
        let mut g = game();
        g.you = Player::standing(YOU, "Tester", [5000.0, 5000.0, 100.0]);
        g.solo.bus.progress = 1.0;
        g.solo.storm.time = 10_000.0;
        let c = g.solo.storm_view().center;
        g.you.pos = [c[0] + 5_000.0, c[1], 100.0];
        for (k, b) in g.solo.bots.iter_mut().enumerate() {
            b.body = Player::standing(b.body.id, "bot", [c[0] - 6_000.0, c[1] + 1_000.0 * k as f32, 100.0]);
            b.goal = [c[0] - 6_000.0, c[1]];
        }
        for _ in 0..300 {
            g.frame(&FrameInput::default(), 0.1, 80.0);
        }
        assert!(g.over());
        let hud: serde_json::Value = serde_json::from_str(&g.hud_json()).unwrap();
        assert_eq!(hud["ended"]["won"], false);
        assert_eq!(hud["ended"]["by"], "the storm");
        assert!(hud["ended"]["place"].as_u64().unwrap() >= 1);
    }

    #[test]
    fn admin_commands_switch_cheats_give_teleport_and_win() {
        let mut g = game();
        g.frame(&FrameInput::default(), 0.1, 80.0);
        assert!(g.admin("god").is_ok() && g.you.cheats.god);
        assert!(!g.you.damage(500.0, true, 1.0) && g.you.health == MAX_HEALTH);
        g.admin("give:rifle").unwrap();
        assert!(g.you.inventory.slots.iter().flatten().any(|s| s.kind == WeaponKind::AssaultRifle));
        g.admin("tp:1000,2000").unwrap();
        assert_eq!((g.you.phase, g.you.pos[0], g.you.pos[1]), (Phase::Ground, 1000.0, 2000.0));
        g.admin("ammo").unwrap();
        g.you.inventory.select(1);
        let before = g.you.inventory.slot().unwrap().loaded;
        g.frame(&FrameInput { fire: true, ..Default::default() }, 0.3, 80.0);
        assert_eq!(g.you.inventory.slot().unwrap().loaded, before);
        g.admin("fly").unwrap();
        let z = g.you.pos[2];
        let mut up = FrameInput::default();
        up.held.insert("Space".into());
        g.frame(&up, 0.1, 80.0);
        assert!(g.you.pos[2] > z + 100.0);
        assert!(g.admin("nope").is_err() && g.admin("give:bazooka").is_err() && g.admin("tp:1").is_err());
        g.admin("win").unwrap();
        g.frame(&FrameInput::default(), 0.1, 80.0);
        assert!(g.over());
        let hud: serde_json::Value = serde_json::from_str(&g.hud_json()).unwrap();
        assert_eq!(hud["ended"]["won"], true);
        assert_eq!(hud["cheats"]["fly"], true);
    }

    #[test]
    fn you_build_with_materials_stand_on_it_and_shoot_it_down() {
        let mut g = game();
        g.solo.terrain.solid = Some(std::rc::Rc::new(std::cell::RefCell::new(crate::collide::World::default())));
        g.you = Player::standing(YOU, "Tester", [5_100.0, 5_100.0, 100.0]);
        g.solo.bus.progress = 1.0;
        g.you.yaw = 0.0;
        g.frame(&press("F2"), 0.05, 80.0);
        assert_eq!(g.building, Some((Piece::Floor, Material::Wood)));
        g.frame(&FrameInput { fire: true, ..Default::default() }, 0.3, 80.0);
        assert!(g.builds.pieces.is_empty(), "no wood, no floor");
        g.you.materials = [30, 0, 0];
        g.frame(&FrameInput::default(), 0.3, 80.0);
        g.frame(&FrameInput { fire: true, ..Default::default() }, 0.3, 80.0);
        assert_eq!(g.builds.pieces.len(), 1);
        assert_eq!(g.you.materials[0], 20);
        g.frame(&press("F3"), 0.05, 80.0);
        g.frame(&FrameInput::default(), 0.3, 80.0);
        g.frame(&FrameInput { fire: true, ..Default::default() }, 0.3, 80.0);
        assert_eq!(g.builds.pieces.len(), 2, "a ramp in the next cell along");
        let ramp = g.builds.pieces.values().find(|b| b.slot.piece == Piece::Stair).unwrap().clone();
        // Walk onto the ramp: you climb it.
        g.frame(&press("Digit1"), 0.05, 80.0);
        g.you.pos = [ramp.slot.cell[0] as f32 * 512.0 + 50.0, ramp.slot.cell[1] as f32 * 512.0 + 256.0, 100.0];
        let held: HashSet<String> = ["KeyW".to_string()].into();
        for _ in 0..20 {
            g.frame(&FrameInput { held: held.clone(), ..Default::default() }, 0.05, 80.0);
        }
        assert!(g.you.pos[2] > 200.0, "up the ramp: {:?}", g.you.pos);
        // Shoot it with the pickaxe until it breaks.
        g.you.pos = [ramp.slot.cell[0] as f32 * 512.0 - 150.0, ramp.slot.cell[1] as f32 * 512.0 + 256.0, 100.0];
        g.you.pitch = -10.0;
        g.frame(&press("KeyF"), 0.05, 80.0);
        for _ in 0..10 {
            g.frame(&FrameInput { fire: true, ..Default::default() }, 0.7, 80.0);
            g.frame(&FrameInput::default(), 0.05, 80.0);
        }
        assert!(g.builds.pieces.values().all(|b| b.slot.piece != Piece::Stair), "the ramp broke");
        let hud: serde_json::Value = serde_json::from_str(&g.hud_json()).unwrap();
        assert_eq!(hud["materials"][0], 10);
    }

    #[test]
    fn the_bus_and_your_pawn_are_drawn() {
        let mut g = game();
        g.frame(&FrameInput::default(), 0.1, 80.0);
        let ((instances, draws), _) = g.instances(&|_, _, _| None, &Default::default());
        assert_eq!(draws.len(), 1);
        assert_eq!(draws[0].instance_count as usize, instances.len() / crate::stream::INSTANCE_FLOATS);
        assert!(draws[0].instance_count >= 1);
        assert!(is_game_key("Digit3") && !is_game_key("Escape"));
    }
}
