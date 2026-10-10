use crate::bridge::{Actor, ActorKind};
use crate::collide::World;
use std::cell::RefCell;
use std::rc::Rc;
use crate::terrain::{Camera, HeightMap};
use crate::weapons::Inventory;

pub const HEIGHT: f32 = 180.0;
pub const RADIUS: f32 = 40.0;
pub const EYE: f32 = 160.0;
pub const CROUCH_EYE: f32 = 110.0;
pub const GRAVITY: f32 = 2_000.0;
pub const JUMP_SPEED: f32 = 720.0;
pub const RUN_SPEED: f32 = 450.0;
pub const SPRINT_SPEED: f32 = 650.0;
pub const CROUCH_SPEED: f32 = 220.0;
pub const SKYDIVE_FALL: f32 = 3_200.0;
pub const SKYDIVE_SPEED: f32 = 1_800.0;
pub const GLIDE_FALL: f32 = 900.0;
pub const GLIDE_SPEED: f32 = 1_500.0;
pub const GLIDE_HEIGHT: f32 = 3_500.0;
pub const MAX_HEALTH: f32 = 100.0;
pub const MAX_SHIELD: f32 = 100.0;
pub const LOOK_DEGREES_PER_PIXEL: f32 = 0.12;
const MAX_DT: f32 = 0.1;
const MAX_PITCH: f32 = 80.0;

/// How high a step up you can walk (stairs, kerbs, a POI's ground plates over the landscape edge).
pub const STEP_UP: f32 = 60.0;
const TELEPORT_REACH: f32 = 1_200.0;
/// How far over the landscape a town's ground plate can stream in and still lift someone standing under it.
const PLATE_REACH: f32 = 600.0;
const KNEE: f32 = STEP_UP + 15.0;
const CHEST: f32 = 130.0;

pub struct Terrain {
    pub map: HeightMap,
    pub sea: f32,
    pub highest: f32,
    /// The island's meshes, once they have streamed in: floors to stand on and walls to stop at.
    pub solid: Option<Rc<RefCell<World>>>,
}

impl Terrain {
    pub fn new(map: HeightMap) -> Terrain {
        let sea = map.sea_level();
        let highest = map.highest();
        Terrain { map, sea, highest, solid: None }
    }

    /// The ground you stand on at `(x, y)` with your feet at `z`: the landscape, or a mesh's surface under you within a step.
    pub fn floor_under(&self, x: f32, y: f32, z: f32) -> f32 {
        let land = self.floor(x, y);
        let Some(solid) = &self.solid else { return land };
        let top = z.max(land) + STEP_UP;
        solid.borrow().floor(x, y, top, top - land + 10.0).map_or(land, |f| f.max(land))
    }

    /// The lowest mesh surface between the landscape and `reach` over it at `(x, y)`: a town's ground plate rather than
    /// the roofs above it.
    pub fn lowest_floor(&self, x: f32, y: f32, reach: f32) -> Option<f32> {
        let solid = self.solid.as_ref()?.borrow();
        let land = self.floor(x, y);
        let mut top = land + reach;
        let mut lowest = None;
        for _ in 0..16 {
            match solid.floor(x, y, top, top - land + 10.0) {
                Some(f) if f >= land - 10.0 => {
                    lowest = Some(f.max(land));
                    top = f - 20.0;
                    if top <= land {
                        break;
                    }
                }
                _ => break,
            }
        }
        lowest
    }

    /// Changes whenever more of the island's meshes have streamed in.
    pub fn version(&self) -> u64 {
        self.solid.as_ref().map_or(0, |s| s.borrow().island_version())
    }

    /// Whether a mesh stands between `from` and `to`.
    pub fn blocked(&self, from: [f32; 3], to: [f32; 3]) -> bool {
        self.solid.as_ref().is_some_and(|s| s.borrow().segment(from, to).is_some())
    }

    /// Whether stepping from feet at `from` to `(x, y)` walks into a wall (checked at knee and chest height, a body's
    /// width ahead).
    pub fn wall_between(&self, from: [f32; 3], x: f32, y: f32) -> bool {
        if self.solid.is_none() {
            return false;
        }
        let (dx, dy) = (x - from[0], y - from[1]);
        let len = (dx * dx + dy * dy).sqrt();
        if len < 1e-3 {
            return false;
        }
        let ahead = [x + dx / len * RADIUS, y + dy / len * RADIUS];
        [KNEE, CHEST].iter().any(|h| self.blocked([from[0], from[1], from[2] + h], [ahead[0], ahead[1], from[2] + h]))
    }

    pub fn water(&self, x: f32, y: f32) -> bool {
        self.map.ground_at(x, y).is_none()
    }

    pub fn floor(&self, x: f32, y: f32) -> f32 {
        self.map.height_at(x, y).unwrap_or(self.sea).max(self.sea)
    }

    pub fn clear_line(&self, from: [f32; 3], to: [f32; 3]) -> bool {
        let length = ((to[0] - from[0]).powi(2) + (to[1] - from[1]).powi(2)).sqrt();
        let samples = (length / (self.map.step * 0.5)).ceil().max(1.0) as u32;
        (1..samples).all(|k| {
            let t = k as f32 / samples as f32;
            let p = [from[0] + (to[0] - from[0]) * t, from[1] + (to[1] - from[1]) * t, from[2] + (to[2] - from[2]) * t];
            p[2] > self.floor(p[0], p[1])
        }) && !self.blocked(from, to)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Phase {
    Bus,
    Skydive,
    Glide,
    Ground,
}

impl Phase {
    pub fn name(self) -> &'static str {
        match self {
            Phase::Bus => "bus",
            Phase::Skydive => "skydive",
            Phase::Glide => "glide",
            Phase::Ground => "ground",
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Input {
    pub forward: f32,
    pub right: f32,
    pub sprint: bool,
    pub crouch: bool,
    pub jump: bool,
    /// Space held down: climbs while flying.
    pub rise: bool,
}

/// The admin panel's switches (F2), offline or granted by the match server.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Cheats {
    pub fly: bool,
    pub god: bool,
    pub ammo: bool,
}

pub const FLY_SPEED: f32 = 2_000.0;

impl Input {
    pub fn from_keys(held: impl Fn(&str) -> bool) -> Input {
        let any = |codes: &[&str]| codes.iter().any(|c| held(c));
        let axis = |plus: &[&str], minus: &[&str]| (any(plus) as i32 - any(minus) as i32) as f32;
        Input {
            forward: axis(&["KeyW", "ArrowUp"], &["KeyS", "ArrowDown"]),
            right: axis(&["KeyD", "ArrowRight"], &["KeyA", "ArrowLeft"]),
            sprint: any(&["ShiftLeft", "ShiftRight"]),
            crouch: any(&["ControlLeft", "ControlRight", "KeyC"]),
            jump: false,
            rise: any(&["Space"]),
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Player {
    pub id: u32,
    pub name: String,
    pub pos: [f32; 3],
    pub vel: [f32; 3],
    pub yaw: f32,
    pub pitch: f32,
    pub phase: Phase,
    pub on_ground: bool,
    pub crouched: bool,
    pub health: f32,
    pub shield: f32,
    pub alive: bool,
    pub inventory: Inventory,
    pub kills: u32,
    pub eliminated_by: Option<String>,
    pub place: Option<u32>,
    pub hurt_at: f32,
    pub cheats: Cheats,
    /// Building materials: wood, stone, metal.
    pub materials: [u32; 3],
    /// The island's collision version last checked for ground that streamed in over you.
    pub(crate) solid_seen: u64,
}

impl Player {
    pub fn new(id: u32, name: &str) -> Player {
        Player {
            id,
            name: name.to_string(),
            pos: [0.0; 3],
            vel: [0.0; 3],
            yaw: 0.0,
            pitch: -10.0,
            phase: Phase::Bus,
            on_ground: false,
            crouched: false,
            health: MAX_HEALTH,
            shield: 0.0,
            alive: true,
            inventory: Inventory::default(),
            kills: 0,
            eliminated_by: None,
            place: None,
            hurt_at: f32::NEG_INFINITY,
            cheats: Cheats::default(),
            materials: [0; 3],
            solid_seen: 0,
        }
    }

    pub fn standing(id: u32, name: &str, pos: [f32; 3]) -> Player {
        Player { pos, phase: Phase::Ground, on_ground: true, ..Player::new(id, name) }
    }

    pub fn look(&mut self, dx: f32, dy: f32) {
        self.yaw = (self.yaw + dx * LOOK_DEGREES_PER_PIXEL).rem_euclid(360.0);
        self.pitch = (self.pitch - dy * LOOK_DEGREES_PER_PIXEL).clamp(-MAX_PITCH, MAX_PITCH);
    }

    pub fn ride(&mut self, bus: [f32; 3]) {
        if self.phase == Phase::Bus {
            self.pos = bus;
            self.vel = [0.0; 3];
        }
    }

    pub fn jump_out(&mut self) {
        if self.phase == Phase::Bus {
            self.phase = Phase::Skydive;
        }
    }

    fn wish(&self, input: &Input) -> [f32; 2] {
        let (s, c) = self.yaw.to_radians().sin_cos();
        let (f, r) = (input.forward.clamp(-1.0, 1.0), input.right.clamp(-1.0, 1.0));
        let w = [c * f - s * r, s * f + c * r];
        let len = (w[0] * w[0] + w[1] * w[1]).sqrt();
        if len > 1.0 {
            [w[0] / len, w[1] / len]
        } else {
            w
        }
    }

    pub fn update(&mut self, input: &Input, dt: f32, terrain: &Terrain) {
        let dt = dt.clamp(0.0, MAX_DT);
        if !self.alive || dt == 0.0 {
            return;
        }
        let wish = self.wish(input);
        if self.cheats.fly && self.phase != Phase::Bus {
            self.fly(input, wish, dt, terrain);
            return;
        }
        match self.phase {
            Phase::Bus => {
                if input.jump {
                    self.jump_out();
                }
            }
            Phase::Skydive | Phase::Glide => {
                let (speed, fall) = if self.phase == Phase::Skydive { (SKYDIVE_SPEED, SKYDIVE_FALL) } else { (GLIDE_SPEED, GLIDE_FALL) };
                self.vel = [wish[0] * speed, wish[1] * speed, -fall];
                for k in 0..3 {
                    self.pos[k] += self.vel[k] * dt;
                }
                let floor = terrain.floor_under(self.pos[0], self.pos[1], self.pos[2]);
                if self.phase == Phase::Skydive && (input.jump || self.pos[2] - floor <= GLIDE_HEIGHT) {
                    self.phase = Phase::Glide;
                }
                if self.pos[2] <= floor {
                    self.land(floor);
                }
            }
            Phase::Ground => {
                self.climb_onto_new_ground(terrain);
                self.walk(input, wish, dt, terrain);
            }
        }
    }

    /// A town's ground plate that streams in after you landed on the landscape under it puts you on top, not beneath.
    fn climb_onto_new_ground(&mut self, terrain: &Terrain) {
        let version = terrain.version();
        if version == self.solid_seen {
            return;
        }
        self.solid_seen = version;
        let [x, y, z] = self.pos;
        if z > terrain.floor(x, y) + 30.0 {
            return;
        }
        if let Some(f) = terrain.lowest_floor(x, y, PLATE_REACH).filter(|&f| f > z + 30.0) {
            self.pos[2] = f;
            self.vel = [0.0; 3];
        }
    }

    fn fly(&mut self, input: &Input, wish: [f32; 2], dt: f32, terrain: &Terrain) {
        let speed = if input.sprint { FLY_SPEED * 2.0 } else { FLY_SPEED };
        let up = input.rise as i32 as f32 - input.crouch as i32 as f32;
        self.vel = [wish[0] * speed, wish[1] * speed, up * speed];
        for k in 0..3 {
            self.pos[k] += self.vel[k] * dt;
        }
        self.phase = Phase::Ground;
        self.crouched = false;
        let floor = terrain.floor_under(self.pos[0], self.pos[1], self.pos[2]);
        self.on_ground = self.pos[2] <= floor;
        if self.on_ground {
            self.pos[2] = floor;
        }
    }

    pub fn teleport(&mut self, x: f32, y: f32, terrain: &Terrain) {
        if !self.alive || !x.is_finite() || !y.is_finite() {
            return;
        }
        // A town's ground plates sit a few hundred units over the landscape; land on them rather than under them.
        self.pos = [x, y, terrain.lowest_floor(x, y, TELEPORT_REACH).unwrap_or_else(|| terrain.floor(x, y))];
        self.vel = [0.0; 3];
        self.phase = Phase::Ground;
        self.on_ground = true;
    }

    fn land(&mut self, floor: f32) {
        self.pos[2] = floor;
        self.vel = [0.0; 3];
        self.phase = Phase::Ground;
        self.on_ground = true;
    }

    fn walk(&mut self, input: &Input, wish: [f32; 2], dt: f32, terrain: &Terrain) {
        self.crouched = input.crouch && self.on_ground;
        let speed = if self.crouched {
            CROUCH_SPEED
        } else if input.sprint {
            SPRINT_SPEED
        } else {
            RUN_SPEED
        };
        let step = [wish[0] * speed * dt, wish[1] * speed * dt];
        let in_water = terrain.water(self.pos[0], self.pos[1]);
        let here = self.pos;
        let allowed = |x: f32, y: f32| (in_water || !terrain.water(x, y)) && !terrain.wall_between(here, x, y);
        let (x, y) = (self.pos[0], self.pos[1]);
        if allowed(x + step[0], y + step[1]) {
            self.pos[0] += step[0];
            self.pos[1] += step[1];
        } else if allowed(x + step[0], y) {
            self.pos[0] += step[0];
        } else if allowed(x, y + step[1]) {
            self.pos[1] += step[1];
        }
        self.vel[0] = (self.pos[0] - x) / dt;
        self.vel[1] = (self.pos[1] - y) / dt;
        let floor = terrain.floor_under(self.pos[0], self.pos[1], self.pos[2]);
        if self.on_ground && input.jump {
            self.vel[2] = JUMP_SPEED;
            self.on_ground = false;
        }
        if self.on_ground {
            if floor >= self.pos[2] - STEP_UP {
                self.pos[2] = floor;
                self.vel[2] = 0.0;
                return;
            }
            // Walked off an edge: fall.
            self.on_ground = false;
        }
        self.vel[2] -= GRAVITY * dt;
        self.pos[2] += self.vel[2] * dt;
        if self.pos[2] <= floor {
            self.land(floor);
        }
    }

    pub fn damage(&mut self, amount: f32, through_shield: bool, now: f32) -> bool {
        if !self.alive || amount <= 0.0 || self.cheats.god {
            return false;
        }
        let mut left = amount;
        if !through_shield {
            let absorbed = left.min(self.shield);
            self.shield -= absorbed;
            left -= absorbed;
        }
        self.health = (self.health - left).max(0.0);
        self.hurt_at = now;
        if self.health <= 0.0 {
            self.alive = false;
            self.shield = 0.0;
            return true;
        }
        false
    }

    pub fn add_shield(&mut self, amount: f32) {
        self.shield = (self.shield + amount).min(MAX_SHIELD);
    }

    pub fn eye(&self) -> [f32; 3] {
        let eye = if self.crouched { CROUCH_EYE } else { EYE };
        [self.pos[0], self.pos[1], self.pos[2] + eye]
    }

    pub fn camera(&self, terrain: &Terrain, fov_y: f32) -> Camera {
        let (back, up, side) = match self.phase {
            Phase::Bus => (1_600.0, 500.0, 0.0),
            Phase::Skydive | Phase::Glide => (520.0, 140.0, 0.0),
            Phase::Ground => (280.0, 10.0, 60.0),
        };
        let mut camera = Camera { position: [0.0; 3], yaw: self.yaw, pitch: self.pitch, fov_y, near: 10.0 };
        let (f, r) = (camera.forward(), camera.right());
        let target = self.eye();
        for k in 0..3 {
            camera.position[k] = target[k] - f[k] * back + r[k] * side;
        }
        camera.position[2] += up;
        let floor = terrain.floor(camera.position[0], camera.position[1]) + 40.0;
        camera.position[2] = camera.position[2].max(floor);
        camera
    }

    pub fn camera_back(&self) -> f32 {
        match self.phase {
            Phase::Bus => 1_600.0,
            Phase::Skydive | Phase::Glide => 520.0,
            Phase::Ground => 280.0,
        }
    }

    pub fn actor(&self, kind: ActorKind) -> Actor {
        Actor {
            id: self.id,
            kind,
            name: self.name.clone(),
            pos: [self.pos[0], self.pos[1], self.pos[2] + HEIGHT / 2.0],
            yaw: self.yaw,
            health: self.health,
            shield: self.shield,
            alive: self.alive,
            pose: self.pose(),
        }
    }

    /// What the pawn is doing, for its animation.
    pub fn pose(&self) -> u8 {
        use crate::characters::{CROUCH, DIVE, GLIDE, IDLE, JOG, SPRINT};
        match self.phase {
            Phase::Bus => IDLE,
            Phase::Skydive => DIVE,
            Phase::Glide => GLIDE,
            Phase::Ground => {
                let speed = (self.vel[0] * self.vel[0] + self.vel[1] * self.vel[1]).sqrt();
                if self.crouched {
                    CROUCH
                } else if speed > (RUN_SPEED + SPRINT_SPEED) / 2.0 {
                    SPRINT
                } else if speed > 60.0 {
                    JOG
                } else {
                    IDLE
                }
            }
        }
    }
}

#[cfg(test)]
pub mod tests {
    use super::*;

    pub fn flat(height: i16, water_from_x: Option<u32>) -> Terrain {
        let (nx, ny) = (40u32, 40u32);
        let ground = (0..ny)
            .flat_map(|_| (0..nx).map(move |ix| if water_from_x.is_some_and(|w| ix >= w) { None } else { Some(height as f32) }))
            .collect();
        Terrain::new(HeightMap { min_x: 0.0, min_y: 0.0, step: 500.0, nx, ny, ground })
    }

    fn run(p: &mut Player, input: Input, seconds: f32, terrain: &Terrain) {
        let steps = (seconds / 0.05).round() as u32;
        for _ in 0..steps {
            p.update(&input, 0.05, terrain);
        }
    }

    /// Flat land at 100 with a 2000-wide plate at 140 (a step up) from x = 5000 to 7000, a ledge to the land past it, and a
    /// wall at x = 9000.
    fn town() -> Terrain {
        use crate::collide::{Shape, World};
        let mut t = flat(100, None);
        let quad = |a: [f32; 3], b: [f32; 3], c: [f32; 3], d: [f32; 3]| Shape::new(&[a, b, c, d].concat(), &[0, 1, 2, 0, 2, 3]).unwrap();
        let mut w = World::default();
        let id = |x: f32| [1.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 1.0, x, 5_000.0, 0.0];
        w.add_mesh(1, quad([-1_000.0, -1_000.0, 140.0], [1_000.0, -1_000.0, 140.0], [1_000.0, 1_000.0, 140.0], [-1_000.0, 1_000.0, 140.0]), &[id(6_000.0)]);
        w.add_mesh(2, quad([0.0, -1_000.0, 0.0], [0.0, 1_000.0, 0.0], [0.0, 1_000.0, 500.0], [0.0, -1_000.0, 500.0]), &[id(9_000.0)]);
        t.solid = Some(Rc::new(RefCell::new(w)));
        t
    }

    #[test]
    fn you_step_onto_a_plate_walk_off_its_edge_and_stop_at_a_wall() {
        let t = town();
        let mut p = Player::standing(1, "t", [4_800.0, 5_000.0, 100.0]);
        p.yaw = 0.0;
        run(&mut p, Input { forward: 1.0, ..Default::default() }, 1.0, &t);
        assert!(p.pos[0] > 5_100.0 && p.pos[2] == 140.0, "on the plate: {:?}", p.pos);
        run(&mut p, Input { forward: 1.0, sprint: true, ..Default::default() }, 3.5, &t);
        assert!(p.pos[0] > 7_000.0 && p.pos[2] == 100.0, "off the edge and down: {:?}", p.pos);
        run(&mut p, Input { forward: 1.0, sprint: true, ..Default::default() }, 5.0, &t);
        assert!(p.pos[0] < 9_000.0 - RADIUS + 1.0 && p.pos[0] > 8_800.0, "stopped at the wall: {:?}", p.pos);
        assert!(!t.clear_line([8_000.0, 5_000.0, 200.0], [10_000.0, 5_000.0, 200.0]), "no seeing through it either");
        let mut q = Player::standing(2, "q", [0.0; 3]);
        q.teleport(6_000.0, 5_000.0, &t);
        assert_eq!(q.pos[2], 140.0, "a teleport lands on the plate, not under it");
    }

    #[test]
    fn ground_that_streams_in_over_you_lifts_you_but_a_roof_does_not() {
        use crate::collide::Shape;
        let t = flat(100, None);
        let world = Rc::new(RefCell::new(crate::collide::World::default()));
        let mut t = t;
        t.solid = Some(world.clone());
        let mut p = Player::standing(1, "p", [6_000.0, 5_000.0, 100.0]);
        run(&mut p, Input::default(), 0.2, &t);
        let quad = |z: f32| Shape::new(&[-1_000.0, -1_000.0, z, 1_000.0, -1_000.0, z, 1_000.0, 1_000.0, z, -1_000.0, 1_000.0, z], &[0, 1, 2, 0, 2, 3]).unwrap();
        let at = [1.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 1.0, 6_000.0, 5_000.0, 0.0];
        world.borrow_mut().add_mesh(1, quad(400.0), &[at]);
        world.borrow_mut().add_mesh(2, quad(1_000.0), &[at]);
        run(&mut p, Input::default(), 0.2, &t);
        assert_eq!(p.pos[2], 400.0, "on the plate that streamed in, not on the roof over it");
        let mut q = Player::standing(2, "q", [0.0; 3]);
        q.teleport(6_000.0, 5_000.0, &t);
        assert_eq!(q.pos[2], 400.0, "a teleport lands on the lowest floor");
        let tag = world.borrow_mut().add_tagged(1, &[1.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 1.0, 6_000.0, 5_000.0, 300.0], 7);
        assert!(tag.is_some());
        let mut r = Player::standing(3, "r", [6_000.0, 5_000.0, 400.0]);
        r.solid_seen = t.version();
        let before = r.pos;
        run(&mut r, Input::default(), 0.2, &t);
        assert_eq!(r.pos, before, "a piece you build over your head does not lift you");
    }

    #[test]
    fn gravity_brings_a_jump_back_to_the_ground() {
        let t = flat(100, None);
        let mut p = Player::standing(1, "p", [5000.0, 5000.0, 100.0]);
        p.update(&Input { jump: true, ..Default::default() }, 0.05, &t);
        assert!(!p.on_ground && p.pos[2] > 100.0);
        let mut apex: f32 = 0.0;
        for _ in 0..40 {
            p.update(&Input::default(), 0.05, &t);
            apex = apex.max(p.pos[2]);
        }
        assert!(apex > 200.0 && apex < 260.0, "apex {apex}");
        assert!(p.on_ground && p.pos[2] == 100.0 && p.vel[2] == 0.0);
    }

    #[test]
    fn a_skydive_opens_the_glider_near_the_ground_and_lands() {
        let t = flat(200, None);
        let mut p = Player::new(1, "p");
        p.ride([5000.0, 5000.0, 20_000.0]);
        assert_eq!(p.pos, [5000.0, 5000.0, 20_000.0]);
        p.update(&Input { jump: true, ..Default::default() }, 0.05, &t);
        assert_eq!(p.phase, Phase::Skydive);
        while p.phase == Phase::Skydive {
            assert!(p.pos[2] - 200.0 > GLIDE_HEIGHT - SKYDIVE_FALL * 0.05);
            p.update(&Input::default(), 0.05, &t);
        }
        assert_eq!(p.phase, Phase::Glide);
        assert!(p.pos[2] - 200.0 <= GLIDE_HEIGHT && p.pos[2] - 200.0 > GLIDE_HEIGHT - 200.0);
        run(&mut p, Input::default(), 10.0, &t);
        assert_eq!((p.phase, p.pos[2], p.on_ground), (Phase::Ground, 200.0, true));
    }

    #[test]
    fn space_opens_the_glider_early() {
        let t = flat(0, None);
        let mut p = Player { phase: Phase::Skydive, pos: [5000.0, 5000.0, 15_000.0], ..Player::new(1, "p") };
        p.update(&Input { jump: true, ..Default::default() }, 0.05, &t);
        assert_eq!(p.phase, Phase::Glide);
    }

    #[test]
    fn sprinting_is_faster_than_running_and_crouching_is_slower() {
        let t = flat(0, None);
        let distance = |input: Input| {
            let mut p = Player::standing(1, "p", [2000.0, 2000.0, 0.0]);
            run(&mut p, input, 1.0, &t);
            p.pos[0] - 2000.0
        };
        let run_d = distance(Input { forward: 1.0, ..Default::default() });
        let sprint_d = distance(Input { forward: 1.0, sprint: true, ..Default::default() });
        let crouch_d = distance(Input { forward: 1.0, crouch: true, ..Default::default() });
        assert!((run_d - RUN_SPEED).abs() < 1.0, "{run_d}");
        assert!((sprint_d - SPRINT_SPEED).abs() < 1.0, "{sprint_d}");
        assert!((crouch_d - CROUCH_SPEED).abs() < 1.0, "{crouch_d}");
    }

    #[test]
    fn walking_stops_at_the_shore_and_never_sinks_below_the_sea() {
        let t = flat(300, Some(10));
        let mut p = Player::standing(1, "p", [4000.0, 3000.0, 300.0]);
        run(&mut p, Input { forward: 1.0, sprint: true, ..Default::default() }, 5.0, &t);
        assert!(!t.water(p.pos[0], p.pos[1]), "stayed on land at {:?}", p.pos);
        assert!(p.pos[0] > 4600.0, "walked up to the shore: {:?}", p.pos);
        let mut swimmer = Player { phase: Phase::Glide, pos: [15_000.0, 3000.0, 500.0], ..Player::new(2, "s") };
        run(&mut swimmer, Input::default(), 3.0, &t);
        assert_eq!((swimmer.phase, swimmer.pos[2]), (Phase::Ground, t.sea));
        run(&mut swimmer, Input { forward: -1.0, ..Default::default() }, 30.0, &t);
        assert!(!t.water(swimmer.pos[0], swimmer.pos[1]), "a player in the water can walk back to land");
    }

    #[test]
    fn shields_take_damage_first_and_the_storm_goes_straight_to_health() {
        let mut p = Player::standing(1, "p", [0.0; 3]);
        p.add_shield(50.0);
        assert!(!p.damage(30.0, false, 1.0));
        assert_eq!((p.health, p.shield), (100.0, 20.0));
        assert!(!p.damage(5.0, true, 2.0));
        assert_eq!((p.health, p.shield), (95.0, 20.0));
        assert!(p.damage(500.0, false, 3.0));
        assert!(!p.alive && p.health == 0.0);
        assert!(!p.damage(1.0, false, 4.0), "the dead do not die twice");
    }

    #[test]
    fn the_camera_sits_behind_and_above_the_ground() {
        let t = flat(100, None);
        let p = Player { yaw: 0.0, pitch: 0.0, ..Player::standing(1, "p", [5000.0, 5000.0, 100.0]) };
        let cam = p.camera(&t, 80.0);
        assert!(cam.position[0] < 5000.0 - 200.0 && cam.position[2] > 100.0);
        let low = Player { pitch: 80.0, ..p.clone() };
        assert!(low.camera(&t, 80.0).position[2] >= 140.0);
    }
}
