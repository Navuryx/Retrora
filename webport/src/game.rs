use crate::bridge::{self, Match, StormView};
use crate::build::{self, Built, Builds, Material, Piece};
use crate::buildfight::{BuildFight, RoundEnd};
use crate::player::{bot_aim_target, Input, Phase, Player, MAX_HEALTH, MAX_SHIELD};
use crate::protocol::ItemKind;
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

const GAME_KEYS: [&str; 31] = [
    "KeyW", "KeyA", "KeyS", "KeyD", "KeyE", "KeyR", "KeyF", "KeyC", "Space", "ShiftLeft", "ShiftRight", "ControlLeft", "ControlRight", "ArrowUp", "ArrowDown", "ArrowLeft", "ArrowRight", "Digit1", "Digit2", "Digit3", "Digit4", "Digit5",
    "KeyQ", "KeyG", "KeyV", "Enter", "Backspace", "F1", "F2", "F3", "F4",
];
/// What a pickaxe swing gives from a tree, a rock or a car, as in 1.8.1 (wood, stone, metal).
pub(crate) const HARVEST: [u32; 3] = [10, 8, 6];
pub(crate) const PICKAXE_STRUCTURE_DAMAGE: f32 = 75.0;
const BUILD_EVERY: f32 = 0.1;
const MAX_MATERIALS: u32 = 999;

pub fn is_game_key(code: &str) -> bool {
    GAME_KEYS.contains(&code) || code.strip_prefix("Digit").and_then(|digit| digit.parse::<u8>().ok()).is_some_and(|digit| digit <= 9)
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
    pub buildfight: Option<BuildFight>,
    /// In build mode: the piece and material in hand.
    pub building: Option<(Piece, Material)>,
    pub editing: bool,
    pub edit_mask: u16,
    pub edit_target: Option<u32>,
    confirm_edit: bool,
    edit_stroke: u16,
    edit_fire_blocked: bool,
    edit_events: u32,
    break_events: u32,
    build_turn: u8,
    last_piece: Piece,
    last_material: Material,
    last_build: f32,
    aim_was: bool,
    piece_handles: HashMap<u32, usize>,
    bot_build_at: HashMap<u32, f32>,
    bot_edit_at: HashMap<u32, f32>,
    next_bot_build_check: f32,
}

impl Game {
    pub fn new(map: HeightMap, actors_json: Option<&str>, settings: Settings, name: &str) -> Game {
        let solo = Solo::new(map, actors_json, settings);
        let mut you = Player::new(YOU, name);
        let spawn = solo.warmup_spawn(0);
        you.pos = [spawn[0], spawn[1], spawn[2] - crate::player::HEIGHT / 2.0];
        you.phase = Phase::Warmup;
        you.on_ground = true;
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
            buildfight: None,
            building: None,
            editing: false,
            edit_mask: 0,
            edit_target: None,
            confirm_edit: false,
            edit_stroke: 0,
            edit_fire_blocked: false,
            edit_events: 0,
            break_events: 0,
            build_turn: 0,
            last_piece: Piece::Wall,
            last_material: Material::Wood,
            last_build: f32::NEG_INFINITY,
            aim_was: false,
            piece_handles: HashMap::new(),
            bot_build_at: HashMap::new(),
            bot_edit_at: HashMap::new(),
            next_bot_build_check: 0.0,
        }
    }

    pub fn begin_creative_practice(&mut self) {
        self.you.pos = self.solo.begin_creative_practice();
        self.you.phase = Phase::Ground;
        self.you.on_ground = true;
        self.you.materials = [MAX_MATERIALS; 3];
    }

    pub fn begin_buildfight(&mut self) -> Result<(), &'static str> {
        let arena = BuildFight::new();
        if self.solo.bots.len() != 1 || self.solo.terrain.map != arena.map {
            return Err("Build Fight requires its dedicated island and one opponent.");
        }
        self.solo.buildfight = true;
        self.solo.creative_practice = false;
        self.solo.bus.progress = 1.0;
        self.solo.ended = None;
        self.buildfight = Some(arena);
        self.reset_buildfight_round(None);
        Ok(())
    }

    fn reset_buildfight_round(&mut self, end: Option<RoundEnd>) {
        if let Some(world) = &self.solo.terrain.solid {
            let mut world = world.borrow_mut();
            for (_, handle) in self.piece_handles.drain() {
                world.remove_placement(handle);
            }
        }
        self.piece_handles.clear();
        let arena = self.buildfight.as_mut().unwrap();
        let opponent = &mut self.solo.bots[0];
        opponent.body.name = "Builder".into();
        if let Some(end) = end {
            arena.finish_round(end, &mut self.you, &mut opponent.body, &mut self.builds);
        } else {
            arena.start_round(&mut self.you, &mut opponent.body, &mut self.builds);
        }
        let solid = self.solo.terrain.solid.get_or_insert_with(|| std::rc::Rc::new(std::cell::RefCell::new(crate::collide::World::default())));
        {
            let mut world = solid.borrow_mut();
            build::add_shapes(&mut world);
            for piece in self.builds.pieces.values() {
                if let Some(handle) = world.add_tagged(build::shape_id(piece.slot.piece), &build::transform(piece), piece.id) {
                    self.piece_handles.insert(piece.id, handle);
                }
            }
        }
        opponent.seen_at = None;
        opponent.next_shot = 0.0;
        self.bot_build_at.clear();
        self.bot_edit_at.clear();
        self.building = None;
        self.editing = false;
        self.edit_target = None;
        self.edit_mask = 0;
        self.solo.items.clear();
        for (pos, weapon) in arena.racks {
            self.solo.place_item(ItemKind::Pickup, pos, weapon.stats().asset.into(), 1);
        }
    }

    pub fn over(&self) -> bool {
        !self.you.alive || self.solo.ended.is_some()
    }

    pub fn set_rules(&mut self, ch5: bool, zero_build: bool) {
        self.solo.set_rules(ch5, zero_build);
        self.you.configure_rules(ch5, zero_build);
        self.feed.zero_build = zero_build;
        if zero_build {
            self.building = None;
            self.editing = false;
            self.edit_target = None;
            self.edit_mask = 0;
        }
    }

    pub fn toggle_practice_flight(&mut self) -> bool {
        if !self.solo.creative_practice || !self.you.alive || self.over() {
            return false;
        }
        self.you.practice_flying = !self.you.practice_flying;
        self.you.vel = [0.0; 3];
        self.you.emote_started_at = None;
        self.you.sliding = false;
        self.you.mantling = 0.0;
        self.you.fall.reset();
        self.you.pending_fall_damage = 0.0;
        self.you.practice_flying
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
        self.building.map(|b| b.1).unwrap_or(self.last_material)
    }

    fn actions(&mut self, input: &FrameInput) {
        if self.you.zero_build {
            self.building = None;
            self.editing = false;
            for code in &input.pressed {
                match code.as_str() {
                    "KeyF" => self.you.inventory.select(0),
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
                            if (1..=SLOTS).contains(&n) && self.you.inventory.slots[n - 1].is_some() {
                                self.you.inventory.select(n);
                            }
                        }
                    }
                    _ => {}
                }
            }
            if input.wheel != 0 {
                self.you.inventory.cycle(input.wheel.signum());
            }
            self.aim_was = input.aim;
            return;
        }
        let pieces = [("F1", Piece::Wall), ("F2", Piece::Floor), ("F3", Piece::Stair), ("F4", Piece::Roof)];
        for code in &input.pressed {
            if !self.editing {
                if let Some(material) = build::material_command(code, self.building.map(|(_, material)| material)) {
                    self.last_material = material;
                    if let Some((piece, _)) = self.building { self.building = Some((piece, material)); }
                    continue;
                }
            }
            if code == "Backspace" && self.editing {
                self.editing = false;
                self.edit_fire_blocked = true;
                self.building = None;
                self.edit_mask = 0;
                continue;
            }
            if code == "KeyG" {
                self.building = None;
                if self.editing {
                    self.confirm_edit = true;
                } else {
                    self.editing = true;
                    self.edit_target = None;
                    self.edit_mask = 0;
                    self.edit_stroke = 0;
                }
                continue;
            }
            if code == "Enter" && self.editing {
                self.confirm_edit = true;
                continue;
            }
            if self.editing {
                continue;
            }
            if code == "KeyV" {
                self.building = Some((Piece::Floor, self.material_in_hand()));
                self.last_piece = Piece::Floor;
                continue;
            }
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
                        if (1..=SLOTS).contains(&n) && self.you.inventory.slots[n - 1].is_some() {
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
                    self.last_material = next;
                }
            }
            None if input.wheel != 0 => self.you.inventory.cycle(input.wheel.signum()),
            None => {}
        }
        if self.editing && input.aim && !self.aim_was { self.edit_mask = 0; }
        self.aim_was = input.aim;
    }

    /// The piece you would place now: in the cell ahead, turned your way (and by R).
    pub fn ghost(&self) -> Option<Built> {
        if self.you.zero_build {
            return None;
        }
        let (piece, material) = self.building?;
        if !self.you.alive || self.you.phase != Phase::Ground {
            return None;
        }
        let ground = self.solo.terrain.floor_under(self.you.pos[0], self.you.pos[1], self.you.pos[2]);
        let (slot, turn, elevation) = build::rotated_target_on_builds(self.you.pos, self.you.yaw, self.you.pitch, piece, ground, &self.builds, self.build_turn);
        Some(Built { id: 0, slot, material, turn, edit_mask: 0, health: material.health(), elevation })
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
        self.last_build = self.solo.time;
        let Some(id) = self.builds.place(g.slot, g.material, g.turn) else { return };
        self.you.inventory.using = None;
        self.builds.pieces.get_mut(&g.slot).expect("placed building").elevation = g.elevation;
        if !self.you.cheats.ammo {
            self.you.materials[g.material.index()] -= build::COST;
        }
        let solid = self.solo.terrain.solid.get_or_insert_with(|| std::rc::Rc::new(std::cell::RefCell::new(crate::collide::World::default())));
        {
            let mut w = solid.borrow_mut();
            build::add_shapes(&mut w);
            if let Some(k) = w.add_tagged(build::shape_id(g.slot.piece), &build::transform(&Built { id, ..g }), id) {
                self.piece_handles.insert(id, k);
            }
        }
    }

    fn bot_cover(&self, index: usize) -> Option<Built> {
        let body = &self.solo.bots[index].body;
        let (sight, _, _) = self.solo.combat_for(index);
        if !body.alive || body.phase != Phase::Ground || !body.on_ground
            || (!self.solo.buildfight && crate::solo::Storm::outside(&self.solo.storm_view(), body.pos)) || self.builds.pieces.len() >= 512 {
            return None;
        }
        let material = Material::ALL.into_iter().find(|material| body.materials[material.index()] >= build::COST)?;
        let (threat, distance) = std::iter::once(&self.you).chain(self.solo.bots.iter().map(|bot| &bot.body))
            .filter(|other| other.id != body.id && other.alive && other.phase == Phase::Ground)
            .map(|other| (other, (other.pos[0] - body.pos[0]).hypot(other.pos[1] - body.pos[1])))
            .filter(|(_, distance)| *distance > build::CELL && *distance <= sight)
            .min_by(|a, b| a.1.total_cmp(&b.1))?;
        let clear = self.solo.terrain.clear_line(body.eye(), threat.eye());
        let hurt = self.solo.time - body.hurt_at < 4.0;
        let mats = body.materials.iter().sum::<u32>();
        let order: &[Piece] = if clear && (hurt || distance > 900.0) {
            &[Piece::Wall, Piece::Stair, Piece::Floor]
        } else if distance <= 1400.0 {
            &[Piece::Stair, Piece::Floor, Piece::Wall]
        } else {
            &[Piece::Wall, Piece::Stair, Piece::Floor]
        };
        let yaw = (threat.pos[1] - body.pos[1]).atan2(threat.pos[0] - body.pos[0]).to_degrees();
        let ground = self.solo.terrain.floor_under(body.pos[0], body.pos[1], body.pos[2]);
        for &kind in order {
            if kind == Piece::Floor && mats < build::COST * 2 { continue }
            let pitch = if kind == Piece::Floor { 25.0 } else { 0.0 };
            let (slot, turn, elevation) = build::target_on_builds(body.pos, yaw, pitch, kind, ground, &self.builds);
            if self.builds.get(&slot).is_some() { continue }
            let piece = Built { id: 0, slot, material, turn, edit_mask: 0, health: material.health(), elevation };
            let transform = build::transform(&piece);
            let center = [transform[9], transform[10], transform[11]];
            let occupants = std::iter::once(&self.you).chain(self.solo.bots.iter().map(|bot| &bot.body));
            let blocked = occupants.filter(|other| other.alive).any(|other| {
                let dx = other.pos[0] - center[0];
                let dy = other.pos[1] - center[1];
                let vertical = other.pos[2] < center[2] + build::STOREY && other.pos[2] + crate::player::HEIGHT > center[2];
                if !vertical { return false }
                if kind == Piece::Wall {
                    let across = dx * transform[0] + dy * transform[1];
                    let normal = dx * transform[3] + dy * transform[4];
                    across.abs() < build::CELL / 2.0 + crate::player::RADIUS && normal.abs() < crate::player::RADIUS + 16.0
                } else {
                    dx.hypot(dy) < build::CELL / 2.0 + crate::player::RADIUS
                }
            });
            if blocked { continue }
            let support_ok = if kind == Piece::Wall {
                [-build::CELL / 2.0 + 10.0, 0.0, build::CELL / 2.0 - 10.0].into_iter().all(|offset| {
                    let x = center[0] + transform[0] * offset;
                    let y = center[1] + transform[1] * offset;
                    let floor = self.solo.terrain.floor_under(x, y, center[2] + build::STOREY * 0.5);
                    let rise = floor - center[2];
                    !self.solo.terrain.water(x, y) && rise.is_finite() && (-crate::player::STEP_UP * 2.0..=build::STOREY * 0.5).contains(&rise)
                })
            } else if kind == Piece::Floor && slot.cell[2] > ((body.pos[2] + 10.0) / build::STOREY).floor() as i32 {
                !self.solo.terrain.water(center[0], center[1])
            } else {
                let floor = self.solo.terrain.floor_under(center[0], center[1], center[2] + build::STOREY);
                let rise = floor - center[2];
                !self.solo.terrain.water(center[0], center[1]) && rise.is_finite() && (-crate::player::STEP_UP * 2.0..=build::STOREY).contains(&rise)
            };
            if !support_ok { continue }
            if kind == Piece::Wall {
                let clear_space = [crate::player::STEP_UP + 10.0, crate::player::HEIGHT, build::STOREY - 10.0].into_iter().all(|height| {
                    let from = [center[0] - transform[0] * (build::CELL / 2.0 - 10.0), center[1] - transform[1] * (build::CELL / 2.0 - 10.0), center[2] + height];
                    let to = [center[0] + transform[0] * (build::CELL / 2.0 - 10.0), center[1] + transform[1] * (build::CELL / 2.0 - 10.0), center[2] + height];
                    !self.solo.terrain.blocked(from, to)
                });
                if !clear_space { continue }
            }
            return Some(piece);
        }
        None
    }

    fn step_bot_builds(&mut self) {
        if self.solo.zero_build { return }
        let now = self.solo.time;
        if now < self.next_bot_build_check || self.solo.ended.is_some() { return }
        self.next_bot_build_check = now + 0.2;
        for index in 0..self.solo.bots.len() {
            let bot = self.solo.bots[index].body.id;
            if self.bot_build_at.get(&bot).is_some_and(|next| now < *next) { continue }
            let Some(mut piece) = self.bot_cover(index) else {
                self.bot_build_at.remove(&bot);
                continue;
            };
            let reaction = self.solo.combat_for(index).2;
            if let std::collections::hash_map::Entry::Vacant(entry) = self.bot_build_at.entry(bot) {
                entry.insert(now + reaction);
                continue;
            }
            let Some(id) = self.builds.place(piece.slot, piece.material, piece.turn) else { continue };
            piece.id = id;
            self.builds.pieces.get_mut(&piece.slot).expect("placed bot cover").elevation = piece.elevation;
            let solid = self.solo.terrain.solid.get_or_insert_with(|| std::rc::Rc::new(std::cell::RefCell::new(crate::collide::World::default())));
            let mut world = solid.borrow_mut();
            build::add_shapes(&mut world);
            if let Some(handle) = world.add_tagged(build::shape_id(piece.slot.piece), &build::transform(&piece), id) {
                self.piece_handles.insert(id, handle);
                self.solo.bots[index].body.materials[piece.material.index()] -= build::COST;
                let gap = if matches!(piece.slot.piece, Piece::Stair | Piece::Floor) {
                    (reaction * 1.1).max(0.28)
                } else {
                    (reaction * 1.6).max(0.45)
                };
                self.bot_build_at.insert(bot, now + gap);
                if piece.slot.piece == Piece::Wall {
                    self.bot_edit_at.insert(id, now + (reaction * 0.4).clamp(0.12, 0.7));
                }
            } else {
                self.builds.damage(id, f32::MAX);
                self.bot_build_at.remove(&bot);
            }
        }
    }

    fn step_bot_edits(&mut self) {
        if self.solo.zero_build { return }
        let now = self.solo.time;
        if self.solo.ended.is_some() || self.bot_edit_at.is_empty() {
            return;
        }
        // Full middle row: an eye-height window band bots can shoot through from off-center.
        const PEEK: u16 = (1 << 3) | (1 << 4) | (1 << 5);
        let ready: Vec<u32> = self.bot_edit_at.iter().filter(|(_, at)| now >= **at).map(|(&id, _)| id).collect();
        for id in ready {
            self.bot_edit_at.remove(&id);
            let Some(piece) = self.builds.by_id(id).cloned() else { continue };
            if piece.slot.piece != Piece::Wall {
                continue;
            }
            let next = if piece.edit_mask == 0 {
                PEEK
            } else if piece.edit_mask == PEEK {
                0
            } else {
                continue;
            };
            if !self.builds.edit(id, next) {
                continue;
            }
            self.refresh_piece_collision(id);
            let at = build::transform(&piece);
            let delay = self.solo.bots.iter().enumerate()
                .filter(|(_, bot)| bot.body.alive)
                .map(|(index, bot)| {
                    let apart = (bot.body.pos[0] - at[9]).hypot(bot.body.pos[1] - at[10]);
                    (apart, (self.solo.combat_for(index).2 * 0.4).clamp(0.12, 0.7))
                })
                .min_by(|left, right| left.0.partial_cmp(&right.0).unwrap_or(std::cmp::Ordering::Equal))
                .map(|(_, delay)| delay)
                .unwrap_or(0.35);
            self.bot_edit_at.insert(id, now + delay);
        }
    }

    fn damage_piece(&mut self, id: u32, amount: f32) {
        if self.builds.damage(id, amount) {
            self.break_events = self.break_events.wrapping_add(1);
            self.bot_edit_at.remove(&id);
            if let (Some(k), Some(solid)) = (self.piece_handles.remove(&id), &self.solo.terrain.solid) {
                solid.borrow_mut().remove_placement(k);
            }
        }
    }

    fn shoot(&mut self, fire: bool, camera: &Camera, primary: bool) {
        let confirm = std::mem::take(&mut self.confirm_edit);
        if self.editing && !matches!(self.you.phase, Phase::Ground | Phase::Warmup) {
            self.editing = false;
            self.edit_stroke = 0;
            return;
        }
        if self.editing {
            if !fire { self.edit_stroke = 0; }
            if let Some(piece) = self.edit_target.and_then(|id| self.builds.by_id(id)) {
                let id = piece.id;
                if confirm {
                    let at = build::transform(piece);
                    let distance = (self.you.pos[0] - at[9]).hypot(self.you.pos[1] - at[10]);
                    if distance > 1_200.0 { return }
                    if !build::valid_edit_mask(piece.slot.piece, self.edit_mask) {
                        self.toast("Leave at least one section in the edit.".into());
                        return;
                    }
                    self.builds.edit(id, self.edit_mask);
                    self.refresh_piece_collision(id);
                    self.edit_events = self.edit_events.wrapping_add(1);
                    self.editing = false;
                    self.fire_latched = fire;
                    self.edit_fire_blocked = fire;
                } else if fire {
                    if let Some((_, cell)) = build::edit_hit(piece, self.you.aim_origin(camera), camera.forward()) {
                        if self.edit_stroke & cell == 0 {
                            self.edit_mask ^= cell;
                            self.edit_stroke |= cell;
                        }
                    }
                }
            }
            return;
        }
        if self.edit_fire_blocked {
            if fire { return }
            self.edit_fire_blocked = false;
        }
        if !fire {
            self.fire_latched = false;
            return;
        }
        if !matches!(self.you.phase, Phase::Ground | Phase::Warmup) {
            return;
        }
        if self.building.is_some() {
            self.place_piece();
            return;
        }
        if self.you.inventory.current().healing().is_some() {
            if !self.fire_latched && self.you.phase == Phase::Ground {
                self.you.inventory.start_use(self.you.health, self.you.shield);
            }
            self.fire_latched = true;
            return;
        }
        let paired = self.you.inventory.current() == WeaponKind::Pickaxe && self.you.pickaxe.as_deref().and_then(crate::custom_cosmetics::offhand_mesh).is_some();
        let automatic = self.you.inventory.stats().automatic && (!paired || primary);
        if self.fire_latched && !automatic {
            return;
        }
        let Some(stats) = self.you.inventory.try_fire() else { return };
        self.fire_latched = true;
        if self.you.phase == Phase::Warmup { return }
        let mut f = self.you.attack_direction(camera, &self.solo.terrain);
        let origin = self.you.attack_origin(camera);
        if self.you.cheats.aimbot && self.you.inventory.current() != WeaponKind::Pickaxe {
            let targets: Vec<_> = self
                .solo
                .bots
                .iter()
                .filter(|bot| bot.body.alive && bot.body.phase != Phase::Bus)
                .map(|bot| [bot.body.pos[0], bot.body.pos[1], bot.body.pos[2] + crate::player::HEIGHT * 0.7])
                .filter(|target| !self.solo.terrain.blocked(origin, *target))
                .collect();
            if let Some(target) = bot_aim_target(origin, f, &targets, stats.range, 15.0) {
                let delta = [target[0] - origin[0], target[1] - origin[1], target[2] - origin[2]];
                let length = (delta[0] * delta[0] + delta[1] * delta[1] + delta[2] * delta[2]).sqrt();
                f = [delta[0] / length, delta[1] / length, delta[2] / length];
            }
        }
        let shot = self.solo.fire(&mut self.you, &stats, origin, f);
        if shot.hit.is_some() {
            self.hit_at = self.solo.time;
            return;
        }
        // Nobody hit: what the shot met first, a built piece or (for a pickaxe) something to harvest.
        let pickaxe = self.you.inventory.current() == WeaponKind::Pickaxe;
        let reach = stats.range;
        let end = [origin[0] + f[0] * reach, origin[1] + f[1] * reach, origin[2] + f[2] * reach];
        let hit = self.solo.terrain.solid.as_ref().and_then(|s| s.borrow().segment_hit(origin, end));
        let Some(hit) = hit else { return };
        if hit.tag != 0 {
            self.damage_piece(hit.tag, if pickaxe { PICKAXE_STRUCTURE_DAMAGE } else { stats.damage_at(hit.t * reach) });
            self.hit_at = self.solo.time;
        } else {
            let amount = if pickaxe { PICKAXE_STRUCTURE_DAMAGE } else { stats.damage_at(hit.t * reach) };
            if self.solo.terrain.solid.as_ref().is_some_and(|world| world.borrow_mut().damage_prop(hit, amount)) {
                if let (true, false, Some(m)) = (pickaxe, self.you.zero_build, hit.harvest.filter(|material| *material < 3)) {
                    let have = &mut self.you.materials[m as usize];
                    *have = (*have + HARVEST[m as usize]).min(MAX_MATERIALS);
                }
                self.hit_at = self.solo.time;
            }
        }
    }

    fn refresh_piece_collision(&mut self, id: u32) {
        let Some(piece) = self.builds.by_id(id).cloned() else { return };
        let Some(handle) = self.piece_handles.remove(&id) else { return };
        if let Some(solid) = &self.solo.terrain.solid {
            let mut world = solid.borrow_mut();
            world.remove_placement(handle);
            let shape_id = build::edited_shape_id(piece.slot.piece, piece.edit_mask);
            if !world.has(shape_id) {
                if let Some(shape) = build::edited_shape(&piece) {
                    world.add_mesh(shape_id, shape, &[]);
                }
            }
            if let Some(handle) = world.add_tagged(shape_id, &build::transform(&piece), id) {
                self.piece_handles.insert(id, handle);
            }
        }
    }

    pub fn inventory_action(&mut self, from: usize, to: Option<usize>) -> bool {
        if !self.you.alive || self.you.phase != Phase::Ground || !(1..=SLOTS).contains(&from) { return false }
        if let Some(to) = to { return self.you.inventory.swap(from, to) }
        let Some(slot) = self.you.inventory.slots[from - 1].take() else { return false };
        self.you.inventory.using = None;
        self.you.inventory.reloading = 0.0;
        if self.you.inventory.selected == from { self.you.inventory.select(0); }
        let at = self.you.pos;
        self.solo.drop_slot(slot, at);
        true
    }

    pub fn frame(&mut self, input: &FrameInput, dt: f32, fov: f32) {
        self.you.advance_emote(self.solo.time);
        if input.fire || input.aim || !input.pressed.is_empty() {
            self.you.emote_started_at = None;
        }
        if self.solo.ended.is_some() {
            return;
        }
        let pitch_sign = if self.invert_y { -1.0 } else { 1.0 };
        self.you.look(input.look.0 * self.sensitivity, input.look.1 * self.sensitivity * pitch_sign);
        if self.you.alive {
            if self.solo.creative_practice {
                self.you.materials = [MAX_MATERIALS; 3];
            }
            let movement = self.movement(input);
            let reset_edit = input.aim && !self.aim_was;
            self.actions(input);
            self.you.aiming = input.aim && self.building.is_none() && !self.editing && self.you.inventory.stats().ammo.is_some();
            self.you.update(&movement, dt, &self.solo.terrain);
            self.you.inventory.tick(dt);
            self.you.inventory.tick_use(&mut self.you.health, &mut self.you.shield, dt);
            let camera = self.camera(fov);
            if self.editing {
                let current = self.edit_target.and_then(|id| self.builds.by_id(id));
                if self.edit_stroke == 0 && current.is_none_or(|piece| piece.edit_mask == self.edit_mask) {
                    self.edit_target = self.aimed_piece(&camera);
                    self.edit_mask = self.edit_target.and_then(|id| self.builds.by_id(id)).map_or(0, |piece| piece.edit_mask);
                }
                if let Some(piece) = self.edit_target.and_then(|id| self.builds.by_id(id)) {
                    self.edit_mask = build::edit_input_mask(piece.slot.piece, self.edit_mask, &input.pressed, reset_edit);
                }
            }
            self.shoot(input.fire || (input.aim && self.building.is_none() && !self.editing && self.you.inventory.current() == WeaponKind::Pickaxe && self.you.pickaxe.as_deref().and_then(crate::custom_cosmetics::offhand_mesh).is_some()), &camera, input.fire);
        }
        let messages = self.solo.step(dt, std::slice::from_mut(&mut self.you));
        self.step_bot_builds();
        self.step_bot_edits();
        let now = self.solo.time as f64;
        for m in messages {
            self.feed.apply(m, now);
        }
        let round_end = self.buildfight.as_ref().and_then(|arena| {
            let opponent = &self.solo.bots[0].body;
            if !self.you.alive {
                Some(RoundEnd::PlayerEliminated)
            } else if arena.fell_off(&self.you) {
                Some(RoundEnd::PlayerFell)
            } else if !opponent.alive || arena.fell_off(opponent) {
                Some(RoundEnd::OpponentEliminated)
            } else {
                None
            }
        });
        if let Some(end) = round_end {
            self.reset_buildfight_round(Some(end));
        }
        let now = self.solo.time;
        while self.toasts.front().is_some_and(|(t, _)| now - t > TOAST_SECONDS) {
            self.toasts.pop_front();
        }
    }

    fn aimed_piece(&self, camera: &Camera) -> Option<u32> {
        let origin = self.you.aim_origin(camera);
        let direction = camera.forward();
        let (id, distance) = self.builds.pieces.values()
            .filter_map(|piece| build::edit_hit(piece, origin, direction).map(|(distance, _)| (piece.id, distance)))
            .min_by(|a, b| a.1.total_cmp(&b.1))?;
        let end = std::array::from_fn(|axis| origin[axis] + direction[axis] * distance);
        if self.solo.terrain.solid.as_ref().and_then(|solid| solid.borrow().segment_hit(origin, end))
            .is_some_and(|hit| hit.tag != id && hit.t < 0.99) { return None }
        Some(id)
    }

    pub fn camera(&self, fov: f32) -> Camera {
        self.spectator().unwrap_or(&self.you).camera(&self.solo.terrain, fov)
    }

    fn spectator(&self) -> Option<&Player> {
        if self.you.alive || self.solo.ended.is_some() { return None }
        self.solo.bots.iter().map(|bot| &bot.body).filter(|body| body.alive)
            .min_by_key(|body| (self.you.eliminated_by.as_deref() != Some(body.name.as_str()), body.id))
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
                if !you.cheats.fly { you.cheats.noclip = false; }
                format!("Fly {}", on(you.cheats.fly))
            }
            "noclip" => {
                you.cheats.noclip = !you.cheats.noclip;
                if you.cheats.noclip { you.cheats.fly = true; }
                format!("Noclip {}", on(you.cheats.noclip))
            }
            "undermap" | "surface" => {
                you.emote_started_at = None;
                you.vel = [0.0; 3];
                you.phase = Phase::Ground;
                let floor = self.solo.terrain.floor(you.pos[0], you.pos[1]);
                if verb == "undermap" {
                    you.cheats.fly = true;
                    you.cheats.noclip = true;
                    you.pos[2] = floor - 1000.0;
                    you.on_ground = false;
                    "Moved under the map; noclip enabled".to_string()
                } else {
                    you.cheats.noclip = false;
                    you.teleport(you.pos[0], you.pos[1], &self.solo.terrain);
                    "Returned to the surface".to_string()
                }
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
            "aimbot" => {
                you.cheats.aimbot = !you.cheats.aimbot;
                format!("Admin aim assist {}", on(you.cheats.aimbot))
            }
            "esp" => {
                you.cheats.esp = !you.cheats.esp;
                format!("Anticheat QA ESP {}", on(you.cheats.esp))
            }
            "heal" => {
                you.health = MAX_HEALTH;
                you.shield = MAX_SHIELD;
                if you.zero_build {
                    you.overshield = crate::player::MAX_OVERSHIELD;
                }
                "Full health and shield".to_string()
            }
            "players" => format!("{}; {} offline bots", you.name, self.solo.bots.iter().filter(|bot| bot.body.alive).count()),
            "integrity" => "Offline match: no other online players. Cross-teaming checks run on the online server.".to_string(),
            "mats" => {
                you.materials = [MAX_MATERIALS; 3];
                "999 wood, stone and metal".to_string()
            }
            "give" => {
                let kind = WeaponKind::from_admin_name(arg).ok_or_else(|| format!("no item called {arg:?}"))?;
                let stats = kind.stats();
                you.inventory.add_weapon(kind);
                if let Some(ammo) = stats.ammo {
                    you.inventory.add_ammo(ammo, stats.ammo_pack() * 3);
                }
                format!("Gave {}", kind.display_name(you.ch5))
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
        if matches!(self.you.phase, Phase::Warmup | Phase::Bus) { None } else { self.feed.storm }
    }

    /// Everyone, the items and the bus, then the built pieces (all opaque); and the piece about to be placed, see-through.
    pub fn instances(&self, props: bridge::Props, lengths: &std::collections::HashMap<u8, f32>) -> ((Vec<f32>, Vec<Draw>), (Vec<f32>, Vec<Draw>)) {
        self.instances_with_attachments(props, lengths, &|_, _, _, _| None)
    }

    pub fn instances_with_attachments(&self, props: bridge::Props, lengths: &std::collections::HashMap<u8, f32>, attachments: bridge::AttachmentOffsets) -> ((Vec<f32>, Vec<Draw>), (Vec<f32>, Vec<Draw>)) {
        let actors = self.feed.snapshots.latest().unwrap_or(&[]);
        let bus = (!self.solo.bus.done()).then(|| (self.solo.bus.pos(), self.solo.bus.yaw()));
        let (mut out, mut draws) = bridge::prop_scene_with_attachments(actors, &self.feed.items, None, bus, props, self.solo.time, lengths, attachments);
        let ghost = self.ghost();
        let edit = self.edit_target.filter(|_| self.editing).map(|id| (id, self.edit_mask));
        let ((pieces, piece_draws), ghosts) = build::scene_with_edit(&self.builds, ghost.as_ref(), edit, props);
        let offset = (out.len() / crate::stream::INSTANCE_FLOATS) as u32;
        out.extend(pieces);
        draws.extend(piece_draws.into_iter().map(|d| Draw { first_instance: d.first_instance + offset, ..d }));
        ((out, draws), ghosts)
    }

    pub fn debug_json(&self) -> String {
        let me = self.you.pos;
        let flat = |p: [f32; 3]| ((p[0] - me[0]).powi(2) + (p[1] - me[1]).powi(2)).sqrt();
        let bot = self.solo.bots.iter().map(|b| &b.body).filter(|b| b.alive && b.phase != Phase::Bus).min_by(|a, b| flat(a.pos).total_cmp(&flat(b.pos)));
        let combat_bot = self.solo.bots.iter().map(|bot| &bot.body).filter(|body| body.alive && body.phase == Phase::Ground && !self.solo.terrain.water(body.pos[0], body.pos[1])
            && body.inventory.slots.iter().flatten().any(|slot| slot.stats().ammo.is_some() && slot.loaded > 0)).min_by(|a, b| flat(a.pos).total_cmp(&flat(b.pos)));
        let item = self.solo.items.iter().filter(|i| !i.opened).min_by(|a, b| flat(a.pos).total_cmp(&flat(b.pos)));
        serde_json::json!({
            "pos": me,
            "bot": bot.map(|b| serde_json::json!({ "name": b.name, "pos": b.pos, "distance": flat(b.pos).round(), "health": b.health, "shield": b.shield })),
            "combat_bot": combat_bot.map(|body| serde_json::json!({ "name": body.name, "pos": body.pos, "distance": flat(body.pos).round(), "weapon": body.inventory.current().stats().name })),
            "item": item.map(|i| serde_json::json!({ "kind": i.kind, "pos": i.pos, "distance": flat(i.pos).round() })),
            "bots_alive": self.solo.bots.iter().filter(|b| b.body.alive).count(),
            "items": self.solo.items.len(),
            "damaged_props": self.solo.terrain.solid.as_ref().map(|world| world.borrow().named_damage()),
            "destroyed_props": self.solo.terrain.solid.as_ref().map(|world| world.borrow().destroyed_props()),
            "world_collision_version": self.solo.terrain.solid.as_ref().map(|world| world.borrow().island_version()),
        })
        .to_string()
    }

    pub fn hud_json(&self) -> String {
        let you = &self.you;
        let storm = self.storm().map(|mut storm| {
            storm.ends_in /= self.solo.settings.storm_speed.max(0.1);
            storm
        });
        let inv = &you.inventory;
        let stats = inv.stats();
        let now = self.solo.time;
        let slots: Vec<serde_json::Value> = (0..=SLOTS)
            .map(|i| {
                let kind = if i == 0 { Some(WeaponKind::Pickaxe) } else { inv.slots[i - 1].map(|s| s.kind) };
                let loaded = if i == 0 { None } else { inv.slots[i - 1].map(|s| s.loaded) };
                let slot = i.checked_sub(1).and_then(|index| inv.slots[index]);
                serde_json::json!({ "name": kind.map(|k| k.display_name(you.ch5)), "loaded": loaded, "asset": slot.map(|slot| slot.stats().asset), "rarity": slot.map(|slot| crate::weapons::rarity_name(slot.rarity)), "damage": slot.map(|slot| slot.stats().damage), "reload": slot.map(|slot| slot.stats().reload), "healing": kind.is_some_and(|kind| kind.healing().is_some()) })
            })
            .collect();
        let ended = if self.solo.ended == Some(Some(YOU)) {
            serde_json::json!({ "won": true, "place": 1, "kills": you.kills })
        } else if let Some(winner) = self.solo.ended {
            serde_json::json!({ "won": false, "by": winner.map(|id| self.feed.name_of(id)), "place": you.place, "kills": you.kills, "over": true })
        } else if !you.alive {
            serde_json::json!({ "won": false, "by": you.eliminated_by, "place": you.place, "kills": you.kills })
        } else {
            serde_json::Value::Null
        };
        let bus = &self.solo.bus;
        let spectating = self.spectator().map(|body| serde_json::json!({ "id": body.id, "name": body.name, "health": body.health.round(), "shield": body.shield.round(), "pos": body.pos, "yaw": body.yaw, "phase": body.phase.name() }));
        let mut hud = serde_json::json!({
            "phase": you.phase.name(),
            "creative_practice": self.solo.creative_practice,
            "spectating": spectating,
            "warmup": if self.solo.creative_practice || self.solo.buildfight { 0.0 } else { (crate::solo::WARMUP_SECONDS - now).max(0.0) },
            "health": you.health.round(),
            "shield": you.shield.round(),
            "max_health": MAX_HEALTH,
            "max_shield": MAX_SHIELD,
            "weapon": inv.current().display_name(you.ch5),
            "loaded": inv.slot().map(|s| s.loaded),
            "magazine": stats.magazine,
            "reserve": stats.ammo.map(|a| inv.reserve(a)),
            "reloading": inv.reloading > 0.0,
            "slot": inv.selected,
            "slots": slots,
            "players_left": self.feed.players_left,
            "kills": you.kills,
            "storm": storm,
            "feed": self.feed.feed,
            "toasts": self.toasts.iter().map(|(_, t)| t.clone()).collect::<Vec<_>>(),
            "prompt": self.solo.prompt(you),
            "pos": [you.pos[0].round(), you.pos[1].round(), you.pos[2].round()],
            "yaw": you.yaw.round(),
            "pitch": you.pitch.round(),
            "bus": { "from": [bus.from[0], bus.from[1]], "to": [bus.to[0], bus.to[1]], "at": [bus.pos()[0].round(), bus.pos()[1].round()], "done": bus.done() },
            "hit": now - self.hit_at < HIT_MARKER_SECONDS,
            "hurt": now - you.hurt_at < HURT_SECONDS,
            "time": now,
            "ended": ended,
            "cheats": { "fly": you.cheats.fly, "noclip": you.cheats.noclip, "god": you.cheats.god, "ammo": you.cheats.ammo, "aimbot": you.cheats.aimbot, "esp": you.cheats.esp },
            "materials": you.materials,
            "building": self.building.map(|(p, m)| serde_json::json!({ "piece": p.name(), "material": m.name(), "pieces": build::Piece::ALL.iter().map(|q| q.name()).collect::<Vec<_>>() })),
        });
        if let Some(object) = hud.as_object_mut() {
            object.insert("practice_flying".into(), self.you.practice_flying.into());
            object.insert("editing".into(), self.editing.into());
            object.insert("edit_mask".into(), self.edit_mask.into());
            object.insert("edit_target".into(), self.edit_target.into());
            object.insert("edit_piece".into(), self.edit_target.and_then(|id| self.builds.by_id(id)).map(|piece| piece.slot.piece.name()).into());
            object.insert("edit_events".into(), self.edit_events.into());
            object.insert("break_events".into(), self.break_events.into());
            object.insert("ch5".into(), you.ch5.into());
            object.insert("zero_build".into(), you.zero_build.into());
            object.insert("overshield".into(), you.overshield.round().into());
            object.insert("max_overshield".into(), (if you.zero_build { crate::player::MAX_OVERSHIELD } else { 0.0 }).into());
            object.insert("stamina".into(), you.stamina.round().into());
            object.insert("max_stamina".into(), crate::player::MAX_STAMINA.into());
            object.insert("sliding".into(), you.sliding.into());
            object.insert("medallions".into(), you.medallions.into());
            object.insert("medallion_zones".into(), serde_json::json!(self.solo.medallion_zones(std::slice::from_ref(you))));
            object.insert("buildfight".into(), self.buildfight.as_ref().map(|arena| serde_json::json!({ "round": arena.round, "score": arena.score })).unwrap_or(serde_json::Value::Null));
        }
        hud["using"] = inv.using.map(|action| serde_json::json!({ "remaining": action.remaining, "duration": action.duration })).unwrap_or(serde_json::Value::Null);
        hud["feed_events"] = serde_json::json!(self.feed.feed_events);
        hud["feed_time"] = now.into();
        hud["ammo"] = serde_json::json!(inv.ammo);
        hud["crouched"] = you.crouched.into();
        hud["harvest_swings"] = inv.harvest_swings.into();
        hud["fire_events"] = inv.fire_events.into();
        hud["harvest_recovery"] = inv.harvest_recovery_remaining.into();
        hud["grounded"] = you.on_ground.into();
        hud["jump_events"] = you.jump_events.into();
        hud["land_events"] = you.land_events.into();
        hud["selected_material"] = self.material_in_hand().name().into();
        hud["anticheat_test_esp"] = if you.cheats.esp {
            serde_json::json!(self.solo.bots.iter().filter(|bot| bot.body.alive).map(|bot| serde_json::json!({
                "id": bot.body.id,
                "name": bot.body.name,
                "pos": [bot.body.pos[0].round(), bot.body.pos[1].round(), bot.body.pos[2].round()],
                "team": bot.body.id,
            })).collect::<Vec<_>>())
        } else {
            serde_json::json!([])
        };
        hud.to_string()
    }
}

impl Drop for Game {
    fn drop(&mut self) {
        if let Some(world) = &self.solo.terrain.solid {
            let mut world = world.borrow_mut();
            for (_, handle) in self.piece_handles.drain() {
                world.remove_placement(handle);
            }
            world.reset_props();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn inventory_drop_and_pickup_preserve_rarity_and_used_magazine() {
        let mut game = game();
        game.you = Player::standing(YOU, "Tester", [5000.0, 5000.0, 100.0]);
        game.solo.items.clear();
        game.you.inventory.add_item(WeaponKind::AssaultRifle, 7, 4);
        assert!(game.inventory_action(1, Some(5)));
        assert_eq!(game.you.inventory.selected, 5);
        assert!(game.inventory_action(5, None));
        assert!(!game.inventory_action(5, None));
        assert_eq!(game.solo.items.len(), 1);
        assert!(matches!(game.solo.interact(&mut game.you), Pickup::Opened(_)));
        let slot = game.you.inventory.slot().unwrap();
        assert_eq!((slot.loaded, slot.rarity), (7, 4));
        assert_eq!(game.you.inventory.ammo, [0; 3]);
    }
    use crate::player::tests::flat;

    #[test]
    fn right_click_with_dual_swords_swings_once_per_press_and_alternates() {
        use crate::custom_cosmetics::{Catalog, Equipment};
        Catalog { schema: 1, build: "1.8.1".into(), pickaxes: vec![Equipment { template: "AthenaPickaxe:TestDual".into(), name: "Dual swords".into(), mesh: "/game/custom/right".into(), offhand: Some("/game/custom/left".into()), offhand_rotation: [0; 3], riding: false }], ..Catalog::default() }.install("1.8.1", |_| true).unwrap();
        let mut game = game();
        game.you = Player::standing(YOU, "Tester", [5000.0, 5000.0, 100.0]);
        game.you.pickaxe = Some("AthenaPickaxe:TestDual".into());
        let held = FrameInput { aim: true, ..FrameInput::default() };
        for swing in 0..4 {
            game.frame(&held, 0.05, 80.0);
            assert_eq!(game.you.inventory.harvest_swings, swing + 1);
            assert_eq!(crate::protocol::harvest_frame(game.you.pose()).unwrap().0, swing % 2 == 1);
            for _ in 0..20 { game.frame(&held, 0.05, 80.0); }
            assert_eq!(game.you.inventory.harvest_swings, swing + 1);
            game.frame(&FrameInput::default(), 0.05, 80.0);
        }
        game.you.materials = [999; 3];
        game.building = Some((Piece::Wall, Material::Wood));
        game.frame(&held, 0.05, 80.0);
        assert!(game.builds.pieces.is_empty());
        assert_eq!(game.you.inventory.harvest_swings, 4);
        crate::custom_cosmetics::clear();
    }

    #[test]
    fn holding_primary_fire_repeats_alternating_dual_sword_swings() {
        use crate::custom_cosmetics::{Catalog, Equipment};
        Catalog { schema: 1, build: "1.8.1".into(), pickaxes: vec![Equipment { template: "AthenaPickaxe:TestDual".into(), name: "Dual swords".into(), mesh: "/game/custom/right".into(), offhand: Some("/game/custom/left".into()), offhand_rotation: [0; 3], riding: false }], ..Catalog::default() }.install("1.8.1", |_| true).unwrap();
        let mut current = game();
        current.you = Player::standing(YOU, "Tester", [5000.0, 5000.0, 100.0]);
        current.you.pickaxe = Some("AthenaPickaxe:TestDual".into());
        let held = FrameInput { fire: true, ..FrameInput::default() };
        let mut swings = 0;
        for _ in 0..80 {
            current.frame(&held, 0.05, 80.0);
            if current.you.inventory.harvest_swings != swings {
                swings += 1;
                assert_eq!(current.you.inventory.harvest_swings, swings);
                assert_eq!(crate::protocol::harvest_frame(current.you.pose()), Some((swings % 2 == 0, 0)));
            }
        }
        assert!(swings >= 6);
        for _ in 0..20 { current.frame(&FrameInput::default(), 0.05, 80.0); }
        assert_eq!(current.you.inventory.harvest_swings, swings);
        assert_eq!(crate::protocol::harvest_frame(current.you.pose()), None);
        crate::custom_cosmetics::clear();
    }

    fn game() -> Game {
        Game::new(flat(100, Some(36)).map, None, Settings { bots: 3, seed: 5, storm_speed: 1.0 }, "Tester")
    }

    #[test]
    fn buildfight_rounds_reset_on_elimination_and_fall_without_ending_match() {
        assert!(game().begin_buildfight().is_err());
        let arena = BuildFight::new();
        let mut game = Game::new(arena.map.clone(), None, Settings { bots: 1, seed: 5, storm_speed: 1.0 }, "Tester");
        game.set_rules(true, false);
        game.begin_buildfight().unwrap();
        assert_eq!(game.solo.bots.len(), 1);
        assert_eq!(game.solo.items.len(), 4);
        assert_eq!(game.builds.pieces.len(), 2);
        assert_eq!(game.piece_handles.len(), 2);
        assert!(game.solo.bus.done());
        let hud: serde_json::Value = serde_json::from_str(&game.hud_json()).unwrap();
        assert_eq!(hud["warmup"], 0.0);
        assert_eq!(hud["buildfight"]["round"], 1);
        game.solo.bots[0].body.alive = false;
        game.frame(&FrameInput::default(), 0.05, 80.0);
        assert_eq!(game.buildfight.as_ref().unwrap().score, [1, 0]);
        assert_eq!(game.solo.bots[0].body.pos, arena.spawns[1]);
        game.you.alive = false;
        game.frame(&FrameInput::default(), 0.05, 80.0);
        assert_eq!(game.buildfight.as_ref().unwrap().score, [1, 1]);
        assert_eq!(game.you.pos, arena.spawns[0]);
        game.you.pos = [6000.0, 0.0, 0.0];
        game.frame(&FrameInput::default(), 0.05, 80.0);
        assert_eq!(game.buildfight.as_ref().unwrap().score, [1, 2]);
        assert_eq!(game.you.pos, arena.spawns[0]);
        assert_eq!(game.solo.items.len(), 4);
        assert_eq!(game.builds.pieces.len(), 2);
        assert_eq!(game.piece_handles.len(), 2);
        let hud: serde_json::Value = serde_json::from_str(&game.hud_json()).unwrap();
        assert_eq!(hud["buildfight"]["score"], serde_json::json!([1, 2]));
        assert!(!game.over());
    }

    fn press(code: &str) -> FrameInput {
        FrameInput { pressed: vec![code.to_string()], ..Default::default() }
    }

    #[test]
    fn creative_practice_places_builds_without_a_bus_storm_or_round_end() {
        let settings = Settings { bots: 0, seed: 5, storm_speed: 20.0 };
        let mut game = Game::new(flat(100, Some(36)).map, None, settings, "Tester");
        game.set_rules(true, false);
        game.begin_creative_practice();
        assert_eq!(game.you.phase, Phase::Ground);
        assert_eq!(serde_json::from_str::<serde_json::Value>(&game.hud_json()).unwrap()["warmup"], 0.0);
        assert!(game.solo.bus.done());
        assert_eq!(game.solo.alive(std::slice::from_ref(&game.you)), 1);
        game.frame(&press("F2"), 0.05, 80.0);
        game.frame(&FrameInput { fire: true, ..Default::default() }, 0.2, 80.0);
        assert_eq!(game.builds.pieces.len(), 1);
        for _ in 0..240 {
            game.frame(&FrameInput::default(), 0.25, 80.0);
        }
        assert!(game.storm().is_none());
        assert_eq!(game.you.materials, [MAX_MATERIALS; 3]);
        assert!(game.you.alive);
        assert!(!game.over());
    }

    #[test]
    fn creative_flight_moves_vertically_and_is_unavailable_in_an_ordinary_match() {
        let mut game = game();
        assert!(!game.toggle_practice_flight());
        game.begin_creative_practice();
        assert!(game.toggle_practice_flight());
        let space = FrameInput { held: ["Space".into()].into(), ..Default::default() };
        let descend = FrameInput { held: ["ControlLeft".into()].into(), ..Default::default() };
        let ground = game.you.pos[2];
        for _ in 0..12 { game.frame(&space, 0.05, 80.0); }
        let high = game.you.pos[2];
        assert!(high > ground + 300.0);
        game.frame(&FrameInput::default(), 0.05, 80.0);
        assert_eq!(game.you.pos[2], high);
        for _ in 0..4 { game.frame(&descend, 0.05, 80.0); }
        assert!(game.you.pos[2] < high);
        assert!(!game.toggle_practice_flight());
        let at_toggle = game.you.pos[2];
        for _ in 0..6 { game.frame(&FrameInput::default(), 0.05, 80.0); }
        assert!(game.you.pos[2] < at_toggle);
        assert!(!game.you.cheats.fly);
    }

    #[test]
    fn material_selection_survives_weapons_editing_and_build_mode_changes() {
        let mut current = game();
        current.actions(&press("F1"));
        current.actions(&press("CycleMaterial"));
        assert_eq!(current.building, Some((Piece::Wall, Material::Stone)));
        current.actions(&press("KeyQ"));
        current.actions(&press("KeyQ"));
        assert_eq!(current.building, Some((Piece::Wall, Material::Stone)));
        current.actions(&press("KeyF"));
        current.actions(&press("Material2"));
        assert!(current.building.is_none());
        current.actions(&press("F2"));
        assert_eq!(current.building, Some((Piece::Floor, Material::Metal)));
        current.actions(&press("KeyG"));
        current.actions(&press("Material0"));
        current.actions(&press("Backspace"));
        current.actions(&press("F3"));
        assert_eq!(current.building, Some((Piece::Stair, Material::Metal)));
        assert!(current.builds.pieces.is_empty());
        assert_eq!(current.you.materials, [0; 3]);
        let hud: serde_json::Value = serde_json::from_str(&current.hud_json()).unwrap();
        assert_eq!(hud["selected_material"], "Metal");
        assert_eq!(hud["harvest_swings"], 0);
    }

    #[test]
    fn eliminated_offline_players_follow_a_survivor_without_controlling_it() {
        let mut g = game();
        g.solo.time = 100.0;
        g.solo.bus.progress = 1.0;
        for (index, bot) in g.solo.bots.iter_mut().enumerate() {
            bot.body = Player::standing(bot.body.id, &format!("Survivor{index}"), [5000.0 + index as f32 * 1000.0, 5000.0, 100.0]);
        }
        g.you = Player::standing(YOU, "Tester", [4000.0, 4000.0, 100.0]);
        assert!(g.spectator().is_none());
        g.you.alive = false;
        g.you.health = 0.0;
        g.you.eliminated_by = Some(g.solo.bots[1].body.name.clone());
        assert_eq!(g.spectator().unwrap().id, 2);
        assert_eq!(g.camera(80.0).position, g.solo.bots[1].body.camera(&g.solo.terrain, 80.0).position);
        let hud: serde_json::Value = serde_json::from_str(&g.hud_json()).unwrap();
        assert_eq!(hud["spectating"]["id"], 2);
        let position = g.you.pos;
        g.frame(&FrameInput { held: HashSet::from(["KeyW".into()]), pressed: vec!["F1".into()], fire: true, ..Default::default() }, 0.1, 80.0);
        assert_eq!(g.you.pos, position);
        assert!(g.builds.pieces.is_empty());
        assert!(g.solo.time > 100.0);
        g.solo.bots[1].body.alive = false;
        assert_eq!(g.spectator().unwrap().id, 1);
        g.solo.ended = Some(Some(1));
        assert!(g.spectator().is_none());
        let hud: serde_json::Value = serde_json::from_str(&g.hud_json()).unwrap();
        assert_eq!(hud["ended"]["over"], true);
    }

    #[test]
    fn newly_landed_bots_loot_before_fighting_and_build_cover_on_sloping_ground() {
        for difficulty in ["easy", "normal", "normal_pro", "hard", "fnc_pro", "mixed"] {
            let mut map = flat(100, Some(36)).map;
            for y in 0..map.ny {
                for x in 0..map.nx {
                    map.ground[(y * map.nx + x) as usize] = Some(100.0 + y as f32 * 96.0);
                }
            }
            let mut g = Game::new(map, None, Settings { bots: 1, seed: 5, storm_speed: 1.0 }, "Tester");
            g.solo.set_bot_difficulty(difficulty).unwrap();
            g.solo.time = 100.0;
            g.solo.bus.progress = 1.0;
            g.solo.storm.circles.fill(([5000.0, 5000.0], 10000.0));
            let floor = g.solo.terrain.floor(5000.0, 5000.0);
            g.you = Player::standing(YOU, "Tester", [6500.0, 5000.0, floor]);
            g.you.cheats.god = true;
            let bot = &mut g.solo.bots[0].body;
            assert!(bot.inventory.slots.iter().all(Option::is_none));
            assert_eq!(bot.shield, 0.0);
            bot.pos = [5000.0, 5000.0, floor];
            bot.phase = Phase::Ground;
            bot.on_ground = true;
            g.solo.items = vec![bridge::Item { id: 9000, kind: bridge::ItemKind::Chest, pos: bot.pos, asset: String::new(), count: 1, opened: false }];
            g.frame(&FrameInput::default(), 0.1, 80.0);
            assert!(g.solo.items[0].opened, "{difficulty} did not loot");
            g.frame(&FrameInput::default(), 0.1, 80.0);
            assert!(g.solo.bots[0].body.inventory.slots.iter().any(Option::is_some));
            assert_eq!(g.solo.bots[0].body.materials.iter().sum::<u32>(), 30);
            for _ in 0..100 {
                g.frame(&FrameInput::default(), 0.1, 80.0);
                if !g.builds.pieces.is_empty() { break }
            }
            assert!(!g.builds.pieces.is_empty(), "{difficulty} did not build on a slope");
            assert_eq!(g.solo.bots[0].body.materials.iter().sum::<u32>(), 20);
            let wall = g.builds.pieces.values().next().unwrap();
            assert!(g.piece_handles.contains_key(&wall.id));
        }
    }

    #[test]
    fn offline_bots_build_collidable_cover_with_looted_materials_and_tier_reactions() {
        for difficulty in ["easy", "normal", "normal_pro", "hard", "fnc_pro", "mixed"] {
            let mut g = game();
            g.solo.bots.truncate(1);
            g.solo.set_bot_difficulty(difficulty).unwrap();
            g.solo.time = 100.0;
            g.you = Player::standing(YOU, "Tester", [6500.0, 5000.0, 100.0]);
            let bot = &mut g.solo.bots[0].body;
            *bot = Player::standing(bot.id, "Builder", [5000.0, 5000.0, 100.0]);
            assert!(!bot.hurt_at.is_finite());
            g.solo.items.push(bridge::Item { id: 9000, kind: bridge::ItemKind::Chest, pos: [5000.0, 5000.0, 100.0], asset: String::new(), count: 1, opened: false });
            let mut body = g.solo.bots[0].body.clone();
            assert!(matches!(g.solo.interact(&mut body), Pickup::Opened(_)));
            assert_eq!(body.materials.iter().sum::<u32>(), 30);
            g.solo.bots[0].body = body;
            let reaction = g.solo.combat_for(0).2;
            g.step_bot_builds();
            assert!(g.builds.pieces.is_empty());
            g.solo.time = 100.0 + reaction - 0.01;
            g.step_bot_builds();
            assert!(g.builds.pieces.is_empty(), "{difficulty} reacted too early");
            g.solo.time = 100.0 + reaction + 0.21;
            g.step_bot_builds();
            assert_eq!(g.builds.pieces.len(), 1, "{difficulty}");
            assert_eq!(g.solo.bots[0].body.materials.iter().sum::<u32>(), 20);
            let piece = g.builds.pieces.values().next().unwrap().clone();
            let eye = g.solo.bots[0].body.eye();
            assert!(!g.solo.terrain.clear_line(eye, g.you.eye()));
            assert_eq!(piece.edit_mask, 0);
            g.solo.time += 0.3;
            g.step_bot_builds();
            assert_eq!(g.builds.pieces.len(), 1);
            assert_eq!(g.solo.bots[0].body.materials.iter().sum::<u32>(), 20);
            g.solo.time = 100.0 + reaction + 0.21 + (reaction * 0.4).clamp(0.12, 0.7) + 0.01;
            g.step_bot_edits();
            let mask = (1 << 3) | (1 << 4) | (1 << 5);
            assert_eq!(g.builds.pieces.values().next().unwrap().edit_mask, mask, "{difficulty}");
            assert!(g.solo.terrain.clear_line(eye, g.you.eye()), "{difficulty} window band opens a line");
            g.damage_piece(piece.id, f32::MAX);
            assert!(g.builds.pieces.is_empty());
            assert!(g.bot_edit_at.is_empty());
            assert!(g.solo.terrain.clear_line(eye, g.you.eye()));
        }
    }

    #[test]
    fn offline_bots_edit_a_window_to_fight_through_cover() {
        let mut g = game();
        g.solo.bots.truncate(1);
        g.solo.set_bot_difficulty("hard").unwrap();
        g.solo.time = 100.0;
        g.you = Player::standing(YOU, "Tester", [6500.0, 5000.0, 100.0]);
        g.you.cheats.god = true;
        let bot = &mut g.solo.bots[0].body;
        *bot = Player::standing(bot.id, "Builder", [5000.0, 5000.0, 100.0]);
        bot.materials = [30, 0, 0];
        bot.hurt_at = g.solo.time;
        bot.inventory.add_weapon(WeaponKind::AssaultRifle);
        let reaction = g.solo.combat_for(0).2;
        g.step_bot_builds();
        g.solo.time = 100.0 + reaction + 0.21;
        g.step_bot_builds();
        let wall = g.builds.pieces.values().find(|piece| piece.slot.piece == Piece::Wall).expect("wall cover").clone();
        assert_eq!(wall.edit_mask, 0);
        let eye = g.solo.bots[0].body.eye();
        assert!(!g.solo.terrain.clear_line(eye, g.you.eye()));
        let peek_delay = (reaction * 0.4).clamp(0.12, 0.7);
        g.solo.time += peek_delay + 0.01;
        g.step_bot_edits();
        let mask = (1 << 3) | (1 << 4) | (1 << 5);
        assert_eq!(g.builds.by_id(wall.id).unwrap().edit_mask, mask);
        assert!(g.solo.terrain.clear_line(eye, g.you.eye()));
        assert!(!g.bot_edit_at.is_empty(), "peek schedules a reset-edit");
        g.solo.time += peek_delay + 0.01;
        g.step_bot_edits();
        assert_eq!(g.builds.by_id(wall.id).unwrap().edit_mask, 0);
        assert!(!g.solo.terrain.clear_line(eye, g.you.eye()), "reset closes the peek");
        g.solo.time += peek_delay + 0.01;
        g.step_bot_edits();
        assert_eq!(g.builds.by_id(wall.id).unwrap().edit_mask, mask);
        assert!(g.solo.terrain.clear_line(eye, g.you.eye()), "bots can re-edit after reset");
    }

    #[test]
    fn offline_bot_cover_rejects_unsafe_phases_empty_materials_occupied_space_and_storm() {
        for invalid in ["empty", "warmup", "airborne", "dead", "no_threat", "occupied", "storm", "blocked"] {
            let mut g = game();
            g.solo.bots.truncate(1);
            g.solo.time = 100.0;
            g.you = Player::standing(YOU, "Tester", [6500.0, 5000.0, 100.0]);
            let bot = &mut g.solo.bots[0].body;
            *bot = Player::standing(bot.id, "Builder", [5000.0, 5000.0, 100.0]);
            bot.materials = [30, 0, 0];
            bot.hurt_at = g.solo.time;
            match invalid {
                "empty" => bot.materials = [9, 0, 0],
                "warmup" => bot.phase = Phase::Warmup,
                "airborne" => bot.on_ground = false,
                "dead" => bot.alive = false,
                "no_threat" => g.you.alive = false,
                "occupied" => bot.pos[0] = 5100.0,
                "storm" => {},
                "blocked" => {
                    for (piece, pitch) in [(Piece::Wall, 0.0), (Piece::Stair, 0.0), (Piece::Floor, 25.0)] {
                        let (slot, turn, elevation) = build::target_on_builds(bot.pos, 0.0, pitch, piece, 100.0, &g.builds);
                        if g.builds.place(slot, Material::Wood, turn).is_some() {
                            g.builds.pieces.get_mut(&slot).unwrap().elevation = elevation;
                        }
                    }
                }
                _ => unreachable!(),
            }
            if invalid == "storm" {
                g.solo.storm.circles.fill(([20000.0, 20000.0], 100.0));
            }
            let materials = g.solo.bots[0].body.materials;
            if invalid == "occupied" {
                let piece = g.bot_cover(0);
                assert!(piece.as_ref().is_some_and(|built| built.slot.piece != Piece::Wall), "occupied");
            } else {
                assert!(g.bot_cover(0).is_none(), "{invalid}");
            }
            assert_eq!(g.solo.bots[0].body.materials, materials);
        }
    }

    #[test]
    fn offline_bots_cone_with_wall_ramp_and_floor_while_fighting() {
        let mut g = game();
        g.solo.bots.truncate(1);
        g.solo.set_bot_difficulty("hard").unwrap();
        g.solo.time = 100.0;
        g.you = Player::standing(YOU, "Tester", [6500.0, 5000.0, 100.0]);
        g.you.cheats.god = true;
        let bot = &mut g.solo.bots[0].body;
        *bot = Player::standing(bot.id, "Builder", [5000.0, 5000.0, 100.0]);
        bot.materials = [60, 0, 0];
        bot.hurt_at = g.solo.time;
        bot.inventory.add_weapon(WeaponKind::AssaultRifle);
        let reaction = g.solo.combat_for(0).2;
        let mut kinds = Vec::new();
        for step in 0..16 {
            g.solo.time = 100.0 + reaction + step as f32 * 0.45;
            g.step_bot_builds();
            for piece in g.builds.pieces.values() {
                if !kinds.iter().any(|kind| *kind == piece.slot.piece) {
                    kinds.push(piece.slot.piece);
                }
            }
            if kinds.contains(&Piece::Wall) && kinds.contains(&Piece::Stair) && kinds.contains(&Piece::Floor) {
                break;
            }
        }
        assert!(kinds.contains(&Piece::Wall), "wall {kinds:?}");
        assert!(kinds.contains(&Piece::Stair), "ramp {kinds:?}");
        assert!(kinds.contains(&Piece::Floor), "floor {kinds:?}");
        assert!(g.solo.bots[0].body.materials[0] <= 30);
        assert!(g.piece_handles.len() >= 3);
    }

    #[test]
    fn warmup_can_swing_tools_while_bus_and_airborne_phases_cannot() {
        for phase in [Phase::Warmup, Phase::Ground, Phase::Bus, Phase::Skydive, Phase::Glide] {
            let mut game = game();
            game.you.phase = phase;
            let camera = game.camera(80.0);
            game.shoot(true, &camera, true);
            assert_eq!(game.you.inventory.cooldown > 0.0, matches!(phase, Phase::Warmup | Phase::Ground));
        }
    }

    #[test]
    fn pickaxe_breaks_cover_without_the_shoulder_offset_missing_its_edge() {
        let mut g = game();
        g.solo.bots.clear();
        g.you = Player::standing(YOU, "Tester", [5000.0, 5000.0, 100.0]);
        let slot = build::Slot { cell: [10, 10, 0], piece: Piece::Wall, edge: 0 };
        let id = g.builds.place(slot, Material::Wood, 0).unwrap();
        let vertices = [5200.0, 4980.0, 100.0, 5200.0, 5020.0, 100.0, 5200.0, 5020.0, 400.0, 5200.0, 4980.0, 400.0];
        let mut world = crate::collide::World::default();
        world.add_mesh(1, crate::collide::Shape::new(&vertices, &[0, 1, 2, 0, 2, 3]).unwrap(), &[]);
        let handle = world.add_tagged(1, &[1.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0], id).unwrap();
        g.piece_handles.insert(id, handle);
        g.solo.terrain.solid = Some(std::rc::Rc::new(std::cell::RefCell::new(world)));
        let camera = g.camera(80.0);
        let health = g.builds.by_id(id).unwrap().health;
        g.shoot(true, &camera, true);
        assert_eq!(g.builds.by_id(id).unwrap().health, health - PICKAXE_STRUCTURE_DAMAGE);
        for _ in 1..(health / PICKAXE_STRUCTURE_DAMAGE).ceil() as usize {
            g.you.inventory.cooldown = 0.0;
            g.shoot(true, &camera, true);
        }
        assert!(g.builds.by_id(id).is_none());
        assert!(g.piece_handles.is_empty());
        assert!(g.break_events >= 1);
        assert!(!g.solo.terrain.blocked(g.you.eye(), [5300.0, 5000.0, 260.0]));
        assert_eq!(g.you.materials, [0; 3]);
    }

    #[test]
    fn pickaxe_reaches_the_crosshair_target_without_extending_its_range() {
        for (depth, expected) in [(180.0, 10), (280.0, 0)] {
            let mut current = game();
            current.solo.bots.clear();
            current.you = Player::standing(YOU, "Tester", [5000.0, 5000.0, 100.0]);
            current.you.pitch = 0.0;
            let camera = current.camera(80.0);
            let forward = camera.forward();
            let eye = current.you.eye();
            let camera_depth = (0..3).map(|axis| (eye[axis] - camera.position[axis]) * forward[axis]).sum::<f32>();
            let target: [f32; 3] = std::array::from_fn(|axis| camera.position[axis] + forward[axis] * (camera_depth + depth));
            let [x, y, z] = target;
            let vertices = [x, y - 8.0, z - 8.0, x, y + 8.0, z - 8.0, x, y + 8.0, z + 8.0, x, y - 8.0, z + 8.0];
            let mut world = crate::collide::World::default();
            world.add_mesh(9, crate::collide::Shape::new(&vertices, &[0, 1, 2, 0, 2, 3]).unwrap(), &[crate::scene::IDENTITY]);
            world.set_harvest(9, Some(0));
            let straight = std::array::from_fn(|axis| eye[axis] + forward[axis] * WeaponKind::Pickaxe.stats().range);
            assert!(world.segment_hit(eye, straight).is_none());
            current.solo.terrain.solid = Some(std::rc::Rc::new(std::cell::RefCell::new(world)));
            current.shoot(true, &camera, true);
            assert_eq!(current.you.materials[0], expected, "crosshair target {depth}cm from the player");
        }
    }

    #[test]
    fn harvesting_reach_starts_at_the_player_instead_of_including_the_camera_offset() {
        for (reach, should_hit) in [(240.0, true), (280.0, false)] {
            let mut g = game();
            g.solo.bots.clear();
            g.you = Player::standing(YOU, "Tester", [5000.0, 5000.0, 100.0]);
            g.you.pitch = 0.0;
            let camera = g.camera(80.0);
            let forward = camera.forward();
            let origin: [f32; 3] = std::array::from_fn(|axis| camera.position[axis] + forward[axis] * g.you.camera_back());
            let x = origin[0] + reach;
            let vertices = [x, origin[1] - 200.0, origin[2] - 200.0, x, origin[1] + 200.0, origin[2] - 200.0, x, origin[1] + 200.0, origin[2] + 200.0, x, origin[1] - 200.0, origin[2] + 200.0];
            let shape = crate::collide::Shape::new(&vertices, &[0, 1, 2, 0, 2, 3]).unwrap();
            let mut world = crate::collide::World::default();
            world.add_mesh(1, shape, &[[1.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0]]);
            world.set_harvest(1, Some(0));
            g.solo.terrain.solid = Some(std::rc::Rc::new(std::cell::RefCell::new(world)));
            g.shoot(true, &camera, true);
            assert_eq!(g.you.materials[0] > 0, should_hit, "harvest target {reach} cm from the player");
        }
    }

    #[test]
    fn offline_warmup_starts_beside_the_first_bots() {
        let actors = include_str!("../../data/map-actors-1.8.1.json");
        let g = Game::new(flat(100, None).map, Some(actors), Settings { bots: 24, seed: 5, storm_speed: 1.0 }, "Tester");
        assert!(g.solo.bots.iter().any(|bot| {
            let dx = bot.body.pos[0] - g.you.pos[0];
            let dy = bot.body.pos[1] - g.you.pos[1];
            dx * dx + dy * dy < 1000.0 * 1000.0
        }));
        assert!(g.solo.bots.iter().all(|bot| bot.body.phase == Phase::Warmup));
    }

    #[test]
    fn a_match_goes_from_the_bus_to_the_ground() {
        let mut g = game();
        assert_eq!(g.you.phase, Phase::Warmup);
        g.feed.storm = Some(g.solo.storm_view());
        assert!(g.storm().is_none());
        assert!(serde_json::from_str::<serde_json::Value>(&g.hud_json()).unwrap()["storm"].is_null());
        let spawn = g.you.pos;
        g.frame(&FrameInput { held: HashSet::from(["KeyW".into()]), ..Default::default() }, 0.1, 80.0);
        assert!(g.you.pos[0] > spawn[0], "the player can move during warm-up");
        assert_eq!(g.you.phase, Phase::Warmup);
        for _ in 0..((crate::solo::WARMUP_SECONDS + 0.2) * 10.0) as usize {
            g.frame(&FrameInput::default(), 0.1, 80.0);
        }
        assert_eq!(g.you.phase, Phase::Bus);
        assert!(g.storm().is_none());
        g.frame(&FrameInput::default(), 0.1, 80.0);
        g.frame(&press("Space"), 0.1, 80.0);
        assert_eq!(g.you.phase, Phase::Skydive);
        assert!(g.storm().is_some());
        for _ in 0..400 {
            g.frame(&FrameInput::default(), 0.1, 80.0);
        }
        assert_eq!(g.you.phase, Phase::Ground);
        let hud: serde_json::Value = serde_json::from_str(&g.hud_json()).unwrap();
        assert_eq!(hud["phase"], "ground");
        assert_eq!(hud["weapon"], "Pickaxe");
        assert_eq!(hud["slots"].as_array().unwrap().len(), SLOTS + 1);
        assert!(hud["storm"]["radius"].as_f64().unwrap() > 0.0);
        g.solo.settings.storm_speed = 2.0;
        let sprint_hud: serde_json::Value = serde_json::from_str(&g.hud_json()).unwrap();
        let sprint_seconds = sprint_hud["storm"]["ends_in"].as_f64().unwrap();
        assert!((sprint_seconds * 2.0 - f64::from(g.storm().unwrap().ends_in)).abs() < 0.001);
    }

    #[test]
    fn waiting_for_automatic_ejection_lands_on_the_real_island() {
        let map = HeightMap::parse(include_bytes!("../../data/heights-1.8.1.bin")).unwrap();
        for seed in [1, 7, 13] {
            let mut game = Game::new(map.clone(), None, Settings { bots: 3, seed, storm_speed: 1.0 }, "Tester");
            for _ in 0..1600 {
                game.frame(&FrameInput::default(), 0.1, 80.0);
                if game.you.phase == Phase::Ground {
                    break;
                }
            }
            assert_eq!(game.you.phase, Phase::Ground, "seed {seed}");
            assert!(game.you.alive, "seed {seed}");
            assert!(!game.solo.terrain.water(game.you.pos[0], game.you.pos[1]), "seed {seed}: {:?}", game.you.pos);
            assert!((game.you.pos[2] - game.solo.terrain.floor(game.you.pos[0], game.you.pos[1])).abs() < 1.0);
        }
    }

    #[test]
    fn consecutive_real_island_rounds_finish_and_restart_with_clean_state() {
        let map = HeightMap::parse(include_bytes!("../../data/heights-1.8.1.bin")).unwrap();
        let actors = include_str!("../../data/map-actors-1.8.1.json");
        for (seed, difficulty) in [(11, "easy"), (12, "hard"), (13, "mixed")] {
            let mut game = Game::new(map.clone(), Some(actors), Settings { bots: 24, seed, storm_speed: 1.0 }, "LifecycleQa");
            game.solo.set_bot_difficulty(difficulty).unwrap();
            assert_eq!(game.you.phase, Phase::Warmup);
            assert!(game.builds.pieces.is_empty());
            assert_eq!(game.you.kills, 0);
            let mut boarded = false;
            let mut landed = false;
            for tick in 0..12_000 {
                game.frame(&FrameInput::default(), 0.1, 80.0);
                boarded |= game.you.phase == Phase::Bus;
                landed |= game.you.phase == Phase::Ground;
                if tick % 10 == 0 {
                    for player in std::iter::once(&game.you).chain(game.solo.bots.iter().map(|bot| &bot.body)) {
                        assert!(player.pos.iter().all(|value| value.is_finite()), "seed {seed}, player {}", player.id);
                        assert!((0.0..=MAX_HEALTH).contains(&player.health));
                        assert!((0.0..=MAX_SHIELD).contains(&player.shield));
                        assert!(player.materials.iter().all(|amount| *amount <= MAX_MATERIALS));
                    }
                }
                if game.solo.ended.is_some() { break }
            }
            assert!(boarded && landed, "seed {seed}: did not complete bus and landing");
            assert!(game.solo.ended.is_some(), "seed {seed}: round did not finish after {} seconds", game.solo.time);
            assert!(game.over());
            assert!(game.feed.ended.is_some());
            assert!(game.solo.bots.iter().filter(|bot| bot.body.alive).count() + usize::from(game.you.alive) <= 1);
        }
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
            b.body.cheats.god = true;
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
    fn under_map_flight_does_not_snap_back_until_returning_to_surface() {
        let mut g = game();
        g.you = Player::standing(YOU, "Tester", [5000.0, 5000.0, 100.0]);
        g.admin("undermap").unwrap();
        let below = g.you.pos[2];
        g.frame(&FrameInput::default(), 0.1, 80.0);
        assert_eq!(g.you.pos[2], below);
        assert!(g.you.cheats.noclip && g.you.cheats.fly);
        g.admin("surface").unwrap();
        assert!(!g.you.cheats.noclip);
        assert!(g.you.pos[2] > below + 900.0);
        g.admin("noclip").unwrap();
        g.admin("fly").unwrap();
        assert!(!g.you.cheats.noclip && !g.you.cheats.fly);
    }

    #[test]
    fn admin_commands_switch_cheats_give_teleport_and_win() {
        let mut g = game();
        g.solo.time = crate::solo::WARMUP_SECONDS;
        g.frame(&FrameInput::default(), 0.1, 80.0);
        assert!(g.admin("god").is_ok() && g.you.cheats.god);
        assert!(g.admin("aimbot").is_ok() && g.you.cheats.aimbot);
        assert!(g.admin("aimbot").is_ok() && !g.you.cheats.aimbot);
        assert!(g.admin("esp").is_ok() && g.you.cheats.esp);
        let esp = serde_json::from_str::<serde_json::Value>(&g.hud_json()).unwrap();
        assert!(esp["anticheat_test_esp"].as_array().is_some_and(|rows| !rows.is_empty()));
        assert!(g.admin("esp").is_ok() && !g.you.cheats.esp);
        assert!(!g.you.damage(500.0, true, 1.0) && g.you.health == MAX_HEALTH);
        g.admin("give:rifle").unwrap();
        assert!(g.you.inventory.slots.iter().flatten().any(|s| s.kind == WeaponKind::AssaultRifle));
        g.admin("give:smg").unwrap();
        assert!(g.you.inventory.slots.iter().flatten().any(|s| s.kind == WeaponKind::SubmachineGun));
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
    fn consecutive_matches_release_built_collision_and_restore_original_props() {
        let world = std::rc::Rc::new(std::cell::RefCell::new(crate::collide::World::default()));
        let vertices = [100.0, -100.0, 0.0, 100.0, 100.0, 0.0, 100.0, 100.0, 400.0, 100.0, -100.0, 400.0];
        world.borrow_mut().add_mesh(9, crate::collide::Shape::new(&vertices, &[0, 1, 2, 0, 2, 3]).unwrap(), &[crate::scene::IDENTITY]);
        world.borrow_mut().set_harvest(9, Some(0));
        let start = [0.0, 0.0, 200.0];
        let end = [200.0, 0.0, 200.0];
        let baseline = world.borrow().placements();
        for _ in 0..3 {
            let mut current = game();
            current.solo.terrain.solid = Some(world.clone());
            current.you = Player::standing(YOU, "Tester", [5100.0, 5100.0, 100.0]);
            current.solo.bus.progress = 1.0;
            current.you.yaw = 0.0;
            current.you.materials = [30, 0, 0];
            current.frame(&press("F2"), 0.05, 80.0);
            current.frame(&FrameInput { fire: true, ..Default::default() }, 0.3, 80.0);
            assert_eq!(current.builds.pieces.len(), 1);
            assert!(world.borrow().placements() > baseline);
            let hit = world.borrow().segment_hit(start, end).unwrap();
            assert!(world.borrow_mut().damage_prop(hit, 200.0));
            assert!(world.borrow().segment_hit(start, end).is_none());
            drop(current);
            assert_eq!(world.borrow().placements(), baseline);
            assert!(world.borrow().segment_hit(start, end).is_some());
        }
    }

    #[test]
    fn you_build_with_materials_stand_on_it_and_shoot_it_down() {
        let mut g = game();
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
        assert!(g.solo.terrain.solid.is_some());
        g.solo.time += BUILD_EVERY;
        g.place_piece();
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
        g.you.pos = [ramp.slot.cell[0] as f32 * 512.0 + 100.0, ramp.slot.cell[1] as f32 * 512.0 + 256.0, 100.0];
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
    fn floor_build_has_a_keyboard_alternate() {
        let mut g = game();
        g.you = Player::standing(YOU, "Tester", [5_100.0, 5_100.0, 100.0]);
        g.solo.bus.progress = 1.0;
        g.frame(&press("KeyV"), 0.05, 80.0);
        assert_eq!(g.building, Some((Piece::Floor, Material::Wood)));
    }

    #[test]
    fn edit_key_confirms_without_discarding_selected_cells() {
        let mut g = game();
        g.actions(&press("KeyG"));
        assert!(g.editing);
        g.edit_mask = 1 << 4;
        g.actions(&press("KeyG"));
        assert!(g.editing);
        assert!(g.confirm_edit);
        assert_eq!(g.edit_mask, 1 << 4);
    }

    #[test]
    fn rapid_reset_confirm_restores_the_target_wall() {
        let mut current = game();
        current.you = Player::standing(YOU, "Tester", [100.0, 100.0, 100.0]);
        current.you.yaw = 0.0;
        let id = current.builds.place(build::Slot { cell: [0, 0, 0], piece: Piece::Wall, edge: 0 }, Material::Wood, 0).unwrap();
        current.builds.edit(id, 1 << 4);
        let input = FrameInput { pressed: ["KeyG", "Digit0", "Enter"].map(str::to_string).to_vec(), ..Default::default() };
        current.frame(&input, 0.05, 80.0);
        assert_eq!(current.builds.by_id(id).unwrap().edit_mask, 0);
        assert_eq!(current.edit_events, 1);
        assert!(!current.editing);
    }

    #[test]
    fn confirming_an_edit_requires_releasing_fire_before_a_pickaxe_swing() {
        let mut current = game();
        current.you = Player::standing(YOU, "Tester", [100.0, 100.0, 100.0]);
        current.you.yaw = 0.0;
        let id = current.builds.place(build::Slot { cell: [0, 0, 0], piece: Piece::Wall, edge: 0 }, Material::Wood, 0).unwrap();
        current.actions(&press("KeyG"));
        current.edit_target = Some(id);
        let camera = current.camera(80.0);
        current.shoot(true, &camera, true);
        assert_ne!(current.edit_mask, 0);
        current.actions(&press("KeyG"));
        current.shoot(true, &camera, true);
        assert!(!current.editing);
        assert_eq!(current.builds.by_id(id).unwrap().edit_mask, current.edit_mask);
        current.shoot(true, &camera, true);
        assert_eq!(current.you.inventory.cooldown, 0.0);
        current.shoot(false, &camera, true);
        current.shoot(true, &camera, true);
        assert!(current.you.inventory.cooldown > 0.0);
    }

    #[test]
    fn backspace_cancels_editing_without_starting_it() {
        let mut g = game();
        g.frame(&press("Backspace"), 0.1, 80.0);
        assert!(!g.editing);
        g.frame(&press("KeyG"), 0.1, 80.0);
        assert!(g.editing);
        g.edit_mask = 0b101;
        g.frame(&press("Backspace"), 0.1, 80.0);
        assert!(!g.editing);
        assert_eq!(g.edit_mask, 0);
    }

    #[test]
    fn editing_retargets_to_the_piece_under_the_crosshair() {
        let mut g = game();
        g.you = Player::standing(YOU, "Tester", [100.0, 100.0, 100.0]);
        g.you.yaw = 0.0;
        let first = g.builds.place(build::Slot { cell: [0, 0, 0], piece: Piece::Wall, edge: 0 }, Material::Wood, 0).unwrap();
        let second = g.builds.place(build::Slot { cell: [1, 0, 0], piece: Piece::Wall, edge: 0 }, Material::Wood, 0).unwrap();
        g.actions(&press("KeyG"));
        g.frame(&FrameInput::default(), 0.05, 80.0);
        assert_eq!(g.edit_target, Some(first));
        g.you.pos = [600.0, 100.0, 100.0];
        g.frame(&FrameInput::default(), 0.05, 80.0);
        assert_eq!(g.edit_target, Some(second));
    }

    #[test]
    fn an_edit_draft_keeps_its_piece_and_cannot_remove_every_section() {
        let mut g = game();
        g.you = Player::standing(YOU, "Tester", [100.0, 100.0, 100.0]);
        g.you.yaw = 0.0;
        let first = g.builds.place(build::Slot { cell: [0, 0, 0], piece: Piece::Wall, edge: 0 }, Material::Wood, 0).unwrap();
        let second = g.builds.place(build::Slot { cell: [1, 0, 0], piece: Piece::Wall, edge: 0 }, Material::Wood, 0).unwrap();
        g.frame(&press("KeyG"), 0.05, 80.0);
        g.frame(&press("Digit1"), 0.05, 80.0);
        assert_eq!(g.edit_mask, 1);
        g.you.pos = [600.0, 100.0, 100.0];
        g.frame(&FrameInput::default(), 0.05, 80.0);
        assert_eq!(g.edit_target, Some(first));
        assert_eq!(g.edit_mask, 1);
        g.edit_mask = 0x01ff;
        g.frame(&press("Enter"), 0.05, 80.0);
        assert!(g.editing);
        assert_eq!(g.builds.by_id(first).unwrap().edit_mask, 0);
        g.edit_mask = 1;
        g.frame(&press("Enter"), 0.05, 80.0);
        assert_eq!(g.builds.by_id(first).unwrap().edit_mask, 1);
        assert_eq!(g.builds.by_id(second).unwrap().edit_mask, 0);
    }

    #[test]
    fn the_bus_and_your_pawn_are_drawn() {
        let mut g = game();
        g.frame(&FrameInput::default(), 0.1, 80.0);
        let ((instances, draws), _) = g.instances(&|_, _, _| None, &Default::default());
        assert!(!draws.is_empty());
        let contains = |position: [f32; 3]| instances.chunks_exact(crate::stream::INSTANCE_FLOATS)
            .any(|instance| (0..3).all(|axis| (instance[9 + axis] - position[axis]).abs() < 0.01));
        assert!(contains(g.you.pos), "the player's feet must be rendered");
        assert!(contains(g.solo.bus.pos()), "the bus must be rendered");
        assert_eq!(draws.iter().map(|draw| draw.instance_count as usize).sum::<usize>(), instances.len() / crate::stream::INSTANCE_FLOATS);
        assert!(draws[0].instance_count >= 1);
        assert!(is_game_key("Digit3") && is_game_key("KeyG") && is_game_key("Enter") && is_game_key("Backspace") && is_game_key("KeyV") && !is_game_key("Escape"));
    }
}
