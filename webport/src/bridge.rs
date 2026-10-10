use crate::mesh::Mesh;
use crate::stream::{pack_vertices, Draw};
pub use crate::protocol::*;
use std::collections::{HashMap, VecDeque};

pub const INTERPOLATION_DELAY: f64 = 0.25;
pub const MOVE_INTERVAL: f64 = 0.1;
pub const BOX_MESH: u32 = u32::MAX - 1;
pub const WALL_MESH: u32 = u32::MAX - 2;
pub const WALL_HEIGHT: f32 = 80_000.0;
const WALL_SEGMENTS: u32 = 128;
const KEEP_SECONDS: f64 = 2.0;
const PAWN_SIZE: [f32; 3] = [70.0, 70.0, 180.0];
const PAWN_HALF_HEIGHT: f32 = 90.0;
const PLAYER_TINT: [f32; 4] = [0.25, 0.55, 1.0, 1.0];
const BOT_TINT: [f32; 4] = [1.0, 0.55, 0.15, 1.0];
const CHEST_TINT: [f32; 4] = [0.95, 0.75, 0.2, 1.0];
const OPENED_TINT: [f32; 4] = [0.45, 0.4, 0.3, 1.0];
const PICKUP_TINT: [f32; 4] = [0.3, 0.95, 0.85, 1.0];
const AMMO_TINT: [f32; 4] = [0.4, 0.75, 0.3, 1.0];
const WALL_TINT: [f32; 4] = [0.6, 0.3, 1.0, 0.38];

#[derive(Default)]
pub struct Snapshots {
    frames: VecDeque<(f64, Vec<Actor>)>,
    offset: Option<f64>,
}

fn lerp(a: f32, b: f32, t: f32) -> f32 {
    a + (b - a) * t
}

fn lerp_yaw(a: f32, b: f32, t: f32) -> f32 {
    let delta = ((b - a + 540.0).rem_euclid(360.0)) - 180.0;
    a + delta * t
}

fn blend(a: &Actor, b: &Actor, t: f32) -> Actor {
    Actor {
        pos: [lerp(a.pos[0], b.pos[0], t), lerp(a.pos[1], b.pos[1], t), lerp(a.pos[2], b.pos[2], t)],
        yaw: lerp_yaw(a.yaw, b.yaw, t),
        ..b.clone()
    }
}

impl Snapshots {
    /// Lines the server clock up with ours before the first state arrives.
    pub fn sync(&mut self, server_time: f64, local_time: f64) {
        if self.offset.is_none() && server_time > 0.0 {
            self.offset = Some(server_time - local_time);
        }
    }

    /// The server's time now, by our clock.
    pub fn server_time(&self, local_time: f64) -> Option<f64> {
        self.offset.map(|o| local_time + o)
    }

    pub fn push(&mut self, server_time: f64, local_time: f64, actors: Vec<Actor>) {
        if self.frames.back().is_some_and(|(t, _)| server_time <= *t) {
            return;
        }
        let measured = server_time - local_time;
        self.offset = Some(match self.offset {
            Some(o) if (measured - o).abs() < 1.0 => o * 0.9 + measured * 0.1,
            _ => measured,
        });
        self.frames.push_back((server_time, actors));
        while self.frames.front().is_some_and(|(t, _)| server_time - *t > KEEP_SECONDS) {
            self.frames.pop_front();
        }
    }

    pub fn latest(&self) -> Option<&[Actor]> {
        self.frames.back().map(|(_, a)| a.as_slice())
    }

    pub fn sample(&self, local_time: f64) -> Vec<Actor> {
        let Some(offset) = self.offset else { return Vec::new() };
        let t = local_time + offset - INTERPOLATION_DELAY;
        let Some(after) = self.frames.iter().position(|(time, _)| *time > t) else {
            return self.latest().map(|a| a.to_vec()).unwrap_or_default();
        };
        if after == 0 {
            return self.frames[0].1.clone();
        }
        let (ta, a) = &self.frames[after - 1];
        let (tb, b) = &self.frames[after];
        let f = (((t - ta) / (tb - ta)) as f32).clamp(0.0, 1.0);
        let before: HashMap<u32, &Actor> = a.iter().map(|x| (x.id, x)).collect();
        b.iter().map(|x| before.get(&x.id).map(|p| blend(p, x, f)).unwrap_or_else(|| x.clone())).collect()
    }
}

#[derive(Default)]
pub struct Match {
    pub you: Option<u32>,
    pub match_id: String,
    pub spawn: Option<[f32; 3]>,
    pub snapshots: Snapshots,
    pub storm: Option<StormView>,
    pub players_left: u32,
    pub items: Vec<Item>,
    pub feed: VecDeque<String>,
    pub ended: Option<Option<u32>>,
    pub error: Option<String>,
    pub messages: u64,
    pub bus: Option<BusView>,
    pub admin: bool,
    names: HashMap<u32, String>,
}

const FEED_LENGTH: usize = 6;

impl Match {
    pub fn name_of(&self, id: u32) -> String {
        self.names.get(&id).cloned().unwrap_or_else(|| format!("#{id}"))
    }

    pub fn apply(&mut self, message: ServerMessage, local_time: f64) {
        self.messages += 1;
        match message {
            ServerMessage::Welcome { protocol, you, match_id, spawn, time, bus, admin, .. } => {
                if protocol != PROTOCOL {
                    self.error = Some(format!("the match server speaks protocol {protocol}, this page speaks {PROTOCOL}"));
                }
                self.you = Some(you);
                self.match_id = match_id;
                self.spawn = Some(spawn);
                self.bus = bus;
                self.admin = admin;
                self.snapshots.sync(time, local_time);
            }
            ServerMessage::State { time, actors, storm, players_left, .. } => {
                for a in &actors {
                    self.names.insert(a.id, a.name.clone());
                }
                self.snapshots.push(time, local_time, actors);
                self.storm = storm;
                self.players_left = players_left;
            }
            ServerMessage::Items { items } => self.items = items,
            ServerMessage::ItemsChanged { items } => {
                for changed in items {
                    let taken = changed.kind == ItemKind::Pickup && changed.opened;
                    match self.items.iter().position(|i| i.id == changed.id) {
                        Some(k) if taken => {
                            self.items.remove(k);
                        }
                        Some(k) => self.items[k] = changed,
                        None if !taken => self.items.push(changed),
                        None => {}
                    }
                }
            }
            ServerMessage::Eliminated { victim, by, cause } => {
                let line = match (by, cause) {
                    (_, Cause::Storm) => format!("{} was lost in the storm", self.name_of(victim)),
                    (Some(killer), _) => format!("{} eliminated {}", self.name_of(killer), self.name_of(victim)),
                    (None, _) => format!("{} was eliminated", self.name_of(victim)),
                };
                self.feed.push_back(line);
                while self.feed.len() > FEED_LENGTH {
                    self.feed.pop_front();
                }
            }
            ServerMessage::End { winner } => self.ended = Some(winner),
            ServerMessage::Error { reason } => self.error = Some(reason),
            ServerMessage::Inventory { .. } | ServerMessage::Hit { .. } | ServerMessage::Teleport { .. } | ServerMessage::Cheats { .. } => {}
        }
    }
}

pub fn push_instance(out: &mut Vec<f32>, yaw_degrees: f32, size: [f32; 3], at: [f32; 3], tint: [f32; 4]) {
    let (s, c) = yaw_degrees.to_radians().sin_cos();
    out.extend_from_slice(&[c * size[0], s * size[0], 0.0, -s * size[1], c * size[1], 0.0, 0.0, 0.0, size[2], at[0], at[1], at[2]]);
    out.extend_from_slice(&tint);
}

fn single_draw(mesh: u32, index_count: u32, instance_count: u32) -> Vec<Draw> {
    if instance_count == 0 {
        return Vec::new();
    }
    vec![Draw { mesh, first_index: 0, index_count, texture: None, first_instance: 0, instance_count }]
}

// The build's own meshes for what the match moves around (packages, lowercase).
pub const BODY: &str = "/game/athena/heroes/meshes/bodies/sk_m_med_soldier_04_ath";
pub const HEAD: &str = "/game/athena/heroes/meshes/heads/sk_m_med_head_01_ath";
pub const CHEST: &str = "/game/environments/props/boxes/meshes/treasurechestloottier1";
pub const CHEST_SEARCHED: &str = "/game/environments/props/boxes/meshes/treasurechestloottier1_searched";
pub const AMMO: &str = "/game/environments/props/boxes/meshes/ammocrate_closed";
pub const AMMO_SEARCHED: &str = "/game/environments/props/boxes/meshes/ammocrate_searched";
pub const BUS: [&str; 3] = [
    "/game/athena/aircraft/meshes/vehicle_athena_bus",
    "/game/athena/aircraft/meshes/vehicle_athena_bus_apparatus",
    "/game/athena/aircraft/meshes/vehicle_athena_bus_balloon_full",
];
/// Each weapon's pickup mesh (its item definition's `PickupSkeletalMesh`): pickaxe, assault rifle, pump shotgun, pistol.
pub const WEAPONS: [&str; 4] = [
    "/game/weapons/fort_melee/meshes/sk_pick",
    "/game/weapons/fort_rifles/mesh/sk_machinegun_01",
    "/game/weapons/fort_shotguns/mesh/sk_crusader",
    "/game/weapons/fort_pistols/mesh/sk_vigilante",
];
pub const PROPS: [&str; 13] = [BODY, HEAD, CHEST, CHEST_SEARCHED, AMMO, AMMO_SEARCHED, BUS[0], BUS[1], BUS[2], WEAPONS[0], WEAPONS[1], WEAPONS[2], WEAPONS[3]];

/// The mesh a dropped item shows: its weapon's own model.
pub fn pickup_mesh(asset: &str) -> Option<&'static str> {
    use crate::weapons::WeaponKind;
    Some(match WeaponKind::from_asset(asset)? {
        WeaponKind::Pickaxe => WEAPONS[0],
        WeaponKind::AssaultRifle => WEAPONS[1],
        WeaponKind::Shotgun => WEAPONS[2],
        WeaponKind::Pistol => WEAPONS[3],
    })
}
/// The character meshes face +Y; a pawn's yaw is along +X.
pub const CHARACTER_YAW: f32 = -90.0;
/// The bus model's nose points along +Y as well.
pub const BUS_YAW: f32 = -90.0;
const WHITE: [f32; 4] = [1.0, 1.0, 1.0, 1.0];
pub const BUS_BOX: [f32; 3] = [1_100.0, 380.0, 420.0];
const BUS_TINT: [f32; 4] = [0.2, 0.45, 1.0, 1.0];

/// Where a loaded prop's draws come from: `(mesh package, first instance, instance count)`.
pub type Props<'a> = &'a dyn Fn(&str, u32, u32) -> Option<Vec<Draw>>;

/// One group of things drawn with the same meshes (`paths`) at `places` (yaw, position); a box of `size` and `tint` until
/// every one of those meshes has loaded.
fn place(out: &mut Vec<f32>, draws: &mut Vec<Draw>, props: Props, paths: &[&str], places: &[(f32, [f32; 3])], size: [f32; 3], tint: [f32; 4], mesh_yaw: f32) {
    if places.is_empty() {
        return;
    }
    // Once the build's meshes stream (`props` answers anything), a prop still loading is not drawn rather than drawn as a box.
    let streaming = props(BODY, 0, 0).is_some() || props(CHEST, 0, 0).is_some();
    let first = (out.len() / crate::stream::INSTANCE_FLOATS) as u32;
    let n = places.len() as u32;
    let found: Option<Vec<Draw>> = if paths.is_empty() { None } else { paths.iter().map(|p| props(p, first, n)).collect::<Option<Vec<_>>>().map(|d| d.concat()) };
    match found {
        Some(real) => {
            for (yaw, at) in places {
                push_instance(out, yaw + mesh_yaw, [1.0, 1.0, 1.0], *at, WHITE);
            }
            draws.extend(real);
        }
        None if streaming && !paths.is_empty() => {}
        None => {
            for (yaw, at) in places {
                push_instance(out, *yaw, size, *at, tint);
            }
            draws.push(Draw { mesh: BOX_MESH, first_index: 0, index_count: 36, texture: None, first_instance: first, instance_count: n });
        }
    }
}

/// One build mesh at `at`, turned `yaw` and scaled evenly; nothing until it has loaded.
pub fn place_mesh(out: &mut Vec<f32>, draws: &mut Vec<Draw>, props: Props, path: &str, yaw: f32, scale: f32, at: [f32; 3]) {
    let first = (out.len() / crate::stream::INSTANCE_FLOATS) as u32;
    if let Some(found) = props(path, first, 1) {
        push_instance(out, yaw, [scale; 3], at, WHITE);
        draws.extend(found);
    }
}

/// Everyone, every chest, ammo box and dropped weapon, and the bus: the build's meshes where loaded, boxes until then.
/// Pawns are drawn in their animation's baked pose for `time` (clip lengths from `lengths`) once those are baked.
pub fn prop_scene(actors: &[Actor], items: &[Item], skip: Option<u32>, bus: Option<([f32; 3], f32)>, props: Props, time: f32, lengths: &HashMap<u8, f32>) -> (Vec<f32>, Vec<Draw>) {
    let (mut out, mut draws) = (Vec::new(), Vec::new());
    let feet = |a: &Actor| [a.pos[0], a.pos[1], a.pos[2] - PAWN_HALF_HEIGHT];
    let tint = if actors.iter().any(|a| a.kind == ActorKind::Player && Some(a.id) != skip) { PLAYER_TINT } else { BOT_TINT };
    let mut groups: std::collections::BTreeMap<(u8, u32), Vec<(f32, [f32; 3])>> = Default::default();
    for a in actors.iter().filter(|a| a.alive && Some(a.id) != skip) {
        let frame = crate::characters::frame_at(a.pose, time, a.id, lengths);
        groups.entry((a.pose, frame)).or_default().push((a.yaw, feet(a)));
    }
    for ((pose, frame), pawns) in groups {
        let (body, head) = (crate::characters::key(pose, frame, "body"), crate::characters::key(pose, frame, "head"));
        let baked = props(&body, 0, 0).is_some();
        let parts: [&str; 2] = if baked { [&body, &head] } else { [BODY, HEAD] };
        place(&mut out, &mut draws, props, &parts, &pawns, PAWN_SIZE, tint, CHARACTER_YAW);
    }
    let at = |kind: ItemKind, opened: bool| -> Vec<(f32, [f32; 3])> { items.iter().filter(|i| i.kind == kind && i.opened == opened).map(|i| (0.0, i.pos)).collect() };
    place(&mut out, &mut draws, props, &[CHEST], &at(ItemKind::Chest, false), [90.0, 60.0, 60.0], CHEST_TINT, 0.0);
    place(&mut out, &mut draws, props, &[CHEST_SEARCHED], &at(ItemKind::Chest, true), [80.0, 50.0, 30.0], OPENED_TINT, 0.0);
    place(&mut out, &mut draws, props, &[AMMO], &at(ItemKind::AmmoBox, false), [70.0, 45.0, 40.0], AMMO_TINT, 0.0);
    place(&mut out, &mut draws, props, &[AMMO_SEARCHED], &at(ItemKind::AmmoBox, true), [80.0, 50.0, 30.0], OPENED_TINT, 0.0);
    let mut pickups: std::collections::BTreeMap<Option<&str>, Vec<(f32, [f32; 3])>> = Default::default();
    for i in items.iter().filter(|i| i.kind == ItemKind::Pickup && !i.opened) {
        // Turned by its id, so a row of loot does not all point one way.
        pickups.entry(pickup_mesh(&i.asset)).or_default().push(((i.id.wrapping_mul(137) % 360) as f32, i.pos));
    }
    for (mesh, at) in pickups {
        let paths: Vec<&str> = mesh.into_iter().collect();
        place(&mut out, &mut draws, props, &paths, &at, [40.0, 40.0, 40.0], PICKUP_TINT, 0.0);
    }
    if let Some((pos, yaw)) = bus {
        place(&mut out, &mut draws, props, &BUS, &[(yaw, pos)], BUS_BOX, BUS_TINT, BUS_YAW);
    }
    (out, draws)
}

/// The same as `prop_scene` with every prop still a box.
pub fn actor_instances(actors: &[Actor], items: &[Item], you: Option<u32>) -> (Vec<f32>, Vec<Draw>) {
    prop_scene(actors, items, you, None, &|_, _, _| None, 0.0, &HashMap::new())
}

pub fn box_draws(instance_count: u32) -> Vec<Draw> {
    single_draw(BOX_MESH, 36, instance_count)
}

pub fn wall_instances(storm: Option<&StormView>, floor: f32) -> (Vec<f32>, Vec<Draw>) {
    let mut out = Vec::new();
    if let Some(s) = storm.filter(|s| s.radius > 0.0) {
        push_instance(&mut out, 0.0, [s.radius, s.radius, WALL_HEIGHT], [s.center[0], s.center[1], floor], WALL_TINT);
    }
    let count = (out.len() / crate::stream::INSTANCE_FLOATS) as u32;
    (out, single_draw(WALL_MESH, WALL_SEGMENTS * 6, count))
}

fn mesh_from(positions: Vec<f32>, normals: Vec<f32>, indices: Vec<u32>) -> (Vec<u8>, Vec<u32>) {
    let uvs = vec![0.0; positions.len() / 3 * 2];
    let mesh = Mesh { positions, normals, uvs, indices, sections: Vec::new(), materials: Vec::new(), material_paths: Vec::new() };
    (pack_vertices(&mesh), mesh.indices)
}

pub fn box_mesh() -> (Vec<u8>, Vec<u32>) {
    let faces: [([f32; 3], [f32; 3], [f32; 3]); 6] = [
        ([1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]),
        ([-1.0, 0.0, 0.0], [0.0, -1.0, 0.0], [0.0, 0.0, 1.0]),
        ([0.0, 1.0, 0.0], [-1.0, 0.0, 0.0], [0.0, 0.0, 1.0]),
        ([0.0, -1.0, 0.0], [1.0, 0.0, 0.0], [0.0, 0.0, 1.0]),
        ([0.0, 0.0, 1.0], [1.0, 0.0, 0.0], [0.0, 1.0, 0.0]),
        ([0.0, 0.0, -1.0], [-1.0, 0.0, 0.0], [0.0, 1.0, 0.0]),
    ];
    let (mut positions, mut normals, mut indices) = (Vec::new(), Vec::new(), Vec::new());
    for (n, u, v) in faces {
        let base = (positions.len() / 3) as u32;
        for (su, sv) in [(-0.5, -0.5), (0.5, -0.5), (0.5, 0.5), (-0.5, 0.5)] {
            let p = [0.5 * n[0] + su * u[0] + sv * v[0], 0.5 * n[1] + su * u[1] + sv * v[1], 0.5 * n[2] + su * u[2] + sv * v[2] + 0.5];
            positions.extend_from_slice(&p);
            normals.extend_from_slice(&n);
        }
        indices.extend_from_slice(&[base, base + 1, base + 2, base, base + 2, base + 3]);
    }
    mesh_from(positions, normals, indices)
}

pub fn wall_mesh() -> (Vec<u8>, Vec<u32>) {
    let (mut positions, mut normals, mut indices) = (Vec::new(), Vec::new(), Vec::new());
    for k in 0..=WALL_SEGMENTS {
        let (s, c) = (k as f32 / WALL_SEGMENTS as f32 * std::f32::consts::TAU).sin_cos();
        for z in [0.0, 1.0] {
            positions.extend_from_slice(&[c, s, z]);
            normals.extend_from_slice(&[-c, -s, 0.0]);
        }
    }
    for k in 0..WALL_SEGMENTS {
        let a = k * 2;
        indices.extend_from_slice(&[a, a + 2, a + 3, a, a + 3, a + 1]);
    }
    mesh_from(positions, normals, indices)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn actor(id: u32, x: f32, yaw: f32) -> Actor {
        Actor { id, kind: ActorKind::Bot, name: format!("Bot {id:02}"), pos: [x, 0.0, 100.0], yaw, health: 100.0, shield: 0.0, alive: true, pose: 0 }
    }

    #[test]
    fn messages_use_a_tag_and_snake_case() {
        let join = ClientMessage::Join { protocol: PROTOCOL, token: "abc".into(), name: "Sam".into(), build: "1.8.1".into() };
        let text = encode(&join);
        assert!(text.starts_with("{\"t\":\"join\""), "{text}");
        assert_eq!(decode_client(&text).unwrap(), join);
        let state = ServerMessage::State { tick: 3, time: 1.5, actors: vec![actor(1, 0.0, 0.0)], storm: None, players_left: 1 };
        assert_eq!(decode_server(&encode(&state)).unwrap(), state);
        let item: Item = serde_json::from_str(r#"{"id":4,"kind":"ammo_box","pos":[1,2,3]}"#).unwrap();
        assert_eq!((item.kind, item.count, item.opened), (ItemKind::AmmoBox, 0, false));
        assert!(decode_server("{\"t\":\"nope\"}").is_err());
    }

    #[test]
    fn snapshots_interpolate_behind_the_newest_state() {
        let mut s = Snapshots::default();
        s.push(10.0, 100.0, vec![actor(1, 0.0, 350.0)]);
        s.push(10.5, 100.5, vec![actor(1, 1000.0, 10.0), actor(2, 50.0, 0.0)]);
        let now = s.sample(100.5);
        assert_eq!(now.len(), 2);
        assert!((now[0].pos[0] - 500.0).abs() < 1.0, "{:?}", now[0].pos);
        assert!((now[0].yaw - 360.0).abs() < 0.5 || now[0].yaw.abs() < 0.5, "{}", now[0].yaw);
        assert_eq!(now[1].pos[0], 50.0);
        assert_eq!(s.sample(200.0)[0].pos[0], 1000.0);
        assert_eq!(s.sample(0.0)[0].pos[0], 0.0);
        s.push(10.2, 100.6, vec![]);
        assert_eq!(s.latest().unwrap().len(), 2);
    }

    #[test]
    fn the_match_keeps_a_kill_feed_and_skips_your_own_pawn() {
        let mut m = Match::default();
        m.apply(ServerMessage::Welcome { protocol: PROTOCOL, you: 7, match_id: "m".into(), tick_ms: 100, spawn: [0.0; 3], time: 0.0, bus: None, admin: false }, 0.0);
        let mut me = actor(7, 0.0, 0.0);
        me.kind = ActorKind::Player;
        m.apply(ServerMessage::State { tick: 1, time: 1.0, actors: vec![actor(1, 0.0, 0.0), me], storm: None, players_left: 2 }, 0.0);
        m.apply(ServerMessage::Eliminated { victim: 1, by: Some(7), cause: Cause::Player }, 0.0);
        m.apply(ServerMessage::Eliminated { victim: 3, by: None, cause: Cause::Storm }, 0.0);
        assert_eq!(m.feed, ["Bot 07 eliminated Bot 01", "#3 was lost in the storm"]);
        let (instances, draws) = actor_instances(m.snapshots.latest().unwrap(), &[], m.you);
        assert_eq!(instances.len(), crate::stream::INSTANCE_FLOATS);
        assert_eq!(draws[0].instance_count, 1);
        let storm = StormView { center: [0.0; 2], radius: 5000.0, next_center: [0.0; 2], next_radius: 2000.0, phase: 1, shrinking: true, ends_in: 9.0, damage: 1.0 };
        let (wall, draws) = wall_instances(Some(&storm), -1000.0);
        assert_eq!((wall[0], wall[11], draws[0].index_count), (5000.0, -1000.0, WALL_SEGMENTS * 6));
        assert!(wall_instances(None, 0.0).1.is_empty());
    }

    #[test]
    fn generated_meshes_are_whole() {
        let (v, i) = box_mesh();
        assert_eq!((v.len() / crate::stream::VERTEX_BYTES, i.len()), (24, 36));
        let (v, i) = wall_mesh();
        assert_eq!(v.len() / crate::stream::VERTEX_BYTES, (WALL_SEGMENTS as usize + 1) * 2);
        assert!(i.iter().all(|&k| (k as usize) < v.len() / crate::stream::VERTEX_BYTES));
    }
}
