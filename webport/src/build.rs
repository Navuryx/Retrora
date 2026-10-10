//! Building as in 1.8.1: walls, floors, ramps and roofs on a 512 x 512 x 384 grid, in wood, stone (brick) or metal,
//! drawn with the build's own piece meshes (`/Game/Packages/PBW/...`). One floor, ramp and roof per cell; walls sit on
//! cell edges, an edge shared by the two cells either side of it.

use std::collections::HashMap;

pub const CELL: f32 = 512.0;
pub const STOREY: f32 = 384.0;
pub const COST: u32 = 10;
/// How far ahead of you a piece goes (in cells, from where you stand).
const REACH: f32 = 1.0;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Piece {
    Wall,
    Floor,
    Stair,
    Roof,
}

impl Piece {
    pub const ALL: [Piece; 4] = [Piece::Wall, Piece::Floor, Piece::Stair, Piece::Roof];

    fn mesh_name(self) -> &'static str {
        match self {
            Piece::Wall => "Solid",
            Piece::Floor => "Floor",
            Piece::Stair => "StairW",
            Piece::Roof => "RoofC",
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            Piece::Wall => "Wall",
            Piece::Floor => "Floor",
            Piece::Stair => "Stairs",
            Piece::Roof => "Roof",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Material {
    Wood,
    Stone,
    Metal,
}

impl Material {
    pub const ALL: [Material; 3] = [Material::Wood, Material::Stone, Material::Metal];

    pub fn index(self) -> usize {
        match self {
            Material::Wood => 0,
            Material::Stone => 1,
            Material::Metal => 2,
        }
    }

    pub fn name(self) -> &'static str {
        ["Wood", "Stone", "Metal"][self.index()]
    }

    /// A piece's full health once built (1.8.1's level 1 pieces).
    pub fn health(self) -> f32 {
        [150.0, 300.0, 400.0][self.index()]
    }

    fn folder(self) -> (&'static str, &'static str) {
        [("wood", "W1"), ("brick", "B1"), ("metal", "M1")][self.index()]
    }
}

/// The mesh package (lowercase) of `piece` in `material`.
pub fn mesh_path(piece: Piece, material: Material) -> String {
    let (folder, code) = material.folder();
    format!("/game/packages/pbw/{folder}/l1/pbw_{}_{}", code.to_ascii_lowercase(), piece.mesh_name().to_ascii_lowercase())
}

pub fn all_meshes() -> Vec<String> {
    Material::ALL.iter().flat_map(|&m| Piece::ALL.iter().map(move |&p| mesh_path(p, m))).collect()
}

/// Which of a cell's slots a piece takes: one each of floor, ramp and roof; walls by edge (0 = +x side, 1 = +y side;
/// the -x and -y sides are the neighbours' +x and +y sides).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct Slot {
    pub cell: [i32; 3],
    pub piece: Piece,
    pub edge: u8,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Built {
    pub id: u32,
    pub slot: Slot,
    pub material: Material,
    /// Quarter turns (0..3) of the piece about its cell: a ramp climbs that way, a wall faces it.
    pub turn: u8,
    pub health: f32,
}

/// A slot for `piece` in front of feet at `feet` looking along `yaw` (degrees): the cell ahead, at the storey you
/// stand in (one up for a roof, or for a floor when you look up); a wall goes on the side of your own cell you face.
pub fn target(feet: [f32; 3], yaw: f32, pitch: f32, piece: Piece) -> (Slot, u8) {
    let turn = (((yaw.rem_euclid(360.0) + 45.0) / 90.0).floor() as i32).rem_euclid(4) as u8;
    let dir = [[1, 0], [0, 1], [-1, 0], [0, -1]][turn as usize];
    let here = [(feet[0] / CELL).floor() as i32, (feet[1] / CELL).floor() as i32];
    let into = [((feet[0] + dir[0] as f32 * CELL * REACH) / CELL).floor() as i32, ((feet[1] + dir[1] as f32 * CELL * REACH) / CELL).floor() as i32];
    let mut level = ((feet[2] + 10.0) / STOREY).floor() as i32;
    if piece == Piece::Roof || (piece == Piece::Floor && pitch > 20.0) {
        level += 1;
    }
    let slot = match piece {
        // The wall goes on the edge of your cell that you face.
        Piece::Wall => wall_slot([here[0], here[1], level], turn),
        _ => Slot { cell: [into[0], into[1], level], piece, edge: 0 },
    };
    (slot, turn)
}

/// The wall slot on side `turn` (0 +x, 1 +y, 2 -x, 3 -y) of `cell`, named by the cell whose + side it is.
pub fn wall_slot(cell: [i32; 3], turn: u8) -> Slot {
    match turn % 4 {
        0 => Slot { cell, piece: Piece::Wall, edge: 0 },
        1 => Slot { cell, piece: Piece::Wall, edge: 1 },
        2 => Slot { cell: [cell[0] - 1, cell[1], cell[2]], piece: Piece::Wall, edge: 0 },
        _ => Slot { cell: [cell[0], cell[1] - 1, cell[2]], piece: Piece::Wall, edge: 1 },
    }
}

fn rot(turn: u8) -> (f32, f32) {
    match turn % 4 {
        0 => (0.0, 1.0),
        1 => (1.0, 0.0),
        2 => (0.0, -1.0),
        _ => (-1.0, 0.0),
    }
}

/// Where the piece's mesh goes: the 12-float placement (scaled axes, then translation) the renderer and collision use.
pub fn transform(b: &Built) -> [f32; 12] {
    let s = &b.slot;
    let corner = [s.cell[0] as f32 * CELL, s.cell[1] as f32 * CELL, s.cell[2] as f32 * STOREY];
    let centre = [corner[0] + CELL / 2.0, corner[1] + CELL / 2.0, corner[2]];
    let (yaw_turn, at) = match s.piece {
        // A wall mesh runs along its x at y = 0: turned a quarter it stands on the +x edge, unturned on the +y edge.
        Piece::Wall => {
            if s.edge == 0 {
                (1u8, [corner[0] + CELL, centre[1], corner[2]])
            } else {
                (0u8, [centre[0], corner[1] + CELL, corner[2]])
            }
        }
        // Floors, ramps and roofs span x -256..256 and y 0..512: turned about the cell's centre. A ramp climbs toward
        // its y = 0 edge, so turn 0 (facing +x) means its local -y points along +x.
        _ => {
            let t = (b.turn + 1) % 4;
            let (sn, cs) = rot(t);
            (t, [centre[0] + sn * CELL / 2.0, centre[1] - cs * CELL / 2.0, corner[2]])
        }
    };
    let (sn, cs) = rot(yaw_turn);
    [cs, sn, 0.0, -sn, cs, 0.0, 0.0, 0.0, 1.0, at[0], at[1], at[2]]
}

#[derive(Default)]
pub struct Builds {
    pub pieces: HashMap<Slot, Built>,
    next: u32,
    /// Bumped on every change, so renderers and collision know to refresh.
    pub version: u64,
}

impl Builds {
    pub fn get(&self, slot: &Slot) -> Option<&Built> {
        self.pieces.get(slot)
    }

    /// Places a piece in an empty slot; its id, or None when the slot is taken.
    pub fn place(&mut self, slot: Slot, material: Material, turn: u8) -> Option<u32> {
        if self.pieces.contains_key(&slot) {
            return None;
        }
        self.next += 1;
        self.pieces.insert(slot, Built { id: self.next, slot, material, turn, health: material.health() });
        self.version += 1;
        Some(self.next)
    }

    /// Damages piece `id`; true when it breaks (and is gone).
    pub fn damage(&mut self, id: u32, amount: f32) -> bool {
        let Some(slot) = self.pieces.values().find(|b| b.id == id).map(|b| b.slot) else { return false };
        let b = self.pieces.get_mut(&slot).expect("found");
        b.health -= amount;
        self.version += 1;
        if b.health <= 0.0 {
            self.pieces.remove(&slot);
            return true;
        }
        false
    }

    pub fn by_id(&self, id: u32) -> Option<&Built> {
        self.pieces.values().find(|b| b.id == id)
    }
}

/// The collision world's id for each piece's shape (out of the streamer's way).
pub fn shape_id(piece: Piece) -> u32 {
    u32::MAX - 16 - piece as u32
}

/// A piece's solid shape in the piece mesh's own space: a wall's face, a floor's plate, a ramp's slope, a roof's four
/// faces. The same sizes as the build's meshes (walls 512 x 384, cells 512 x 512).
pub fn shape(piece: Piece) -> crate::collide::Shape {
    let (h, w) = (CELL / 2.0, CELL);
    let (verts, tris): (Vec<[f32; 3]>, Vec<u32>) = match piece {
        Piece::Wall => (vec![[-h, 0.0, 0.0], [h, 0.0, 0.0], [h, 0.0, STOREY], [-h, 0.0, STOREY]], vec![0, 1, 2, 0, 2, 3]),
        Piece::Floor => (vec![[-h, 0.0, 0.0], [h, 0.0, 0.0], [h, w, 0.0], [-h, w, 0.0]], vec![0, 1, 2, 0, 2, 3]),
        Piece::Stair => (vec![[-h, 0.0, STOREY], [h, 0.0, STOREY], [h, w, 0.0], [-h, w, 0.0]], vec![0, 1, 2, 0, 2, 3]),
        Piece::Roof => (vec![[-h, 0.0, 0.0], [h, 0.0, 0.0], [h, w, 0.0], [-h, w, 0.0], [0.0, h, 180.0]], vec![0, 1, 4, 1, 2, 4, 2, 3, 4, 3, 0, 4]),
    };
    let flat: Vec<f32> = verts.concat();
    crate::collide::Shape::new(&flat, &tris).expect("a piece has triangles")
}

/// Puts the four piece shapes into `world` (once).
pub fn add_shapes(world: &mut crate::collide::World) {
    for p in Piece::ALL {
        if !world.has(shape_id(p)) {
            world.add_mesh(shape_id(p), shape(p), &[]);
        }
    }
}

/// The boxes drawn for a piece until its mesh has loaded.
fn box_of(piece: Piece) -> [f32; 3] {
    match piece {
        Piece::Wall => [CELL, 20.0, STOREY],
        Piece::Floor | Piece::Roof => [CELL, CELL, 20.0],
        Piece::Stair => [CELL, CELL, STOREY / 2.0],
    }
}

const GHOST: [f32; 4] = [0.45, 0.7, 1.0, 0.45];

/// Every built piece (opaque) and the piece about to be placed (see-through): instances and draws, drawn with the
/// build's meshes where loaded.
pub fn scene(builds: &Builds, ghost: Option<&Built>, props: crate::bridge::Props) -> ((Vec<f32>, Vec<crate::stream::Draw>), (Vec<f32>, Vec<crate::stream::Draw>)) {
    let mut groups: std::collections::BTreeMap<(Piece, Material), Vec<[f32; 12]>> = Default::default();
    for b in builds.pieces.values() {
        groups.entry((b.slot.piece, b.material)).or_default().push(transform(b));
    }
    let draw = |groups: std::collections::BTreeMap<(Piece, Material), Vec<[f32; 12]>>, tint: [f32; 4]| {
        let (mut out, mut draws) = (Vec::new(), Vec::new());
        for ((piece, material), xs) in groups {
            let first = (out.len() / crate::stream::INSTANCE_FLOATS) as u32;
            let n = xs.len() as u32;
            match props(&mesh_path(piece, material), first, n) {
                Some(d) => {
                    for x in &xs {
                        out.extend_from_slice(x);
                        out.extend_from_slice(&tint);
                    }
                    draws.extend(d);
                }
                None => {
                    let size = box_of(piece);
                    for x in &xs {
                        // The box sits where the mesh's middle would be.
                        let centre = match piece {
                            Piece::Wall => [0.0, 0.0, STOREY / 2.0 - size[2] / 2.0],
                            _ => [0.0, CELL / 2.0, 0.0],
                        };
                        let at = [x[9] + x[3] * centre[1], x[10] + x[4] * centre[1], x[11] + centre[2]];
                        let yaw = x[1].atan2(x[0]).to_degrees();
                        crate::bridge::push_instance(&mut out, yaw, size, at, [tint[0] * 0.8, tint[1] * 0.6, tint[2] * 0.4, tint[3]]);
                    }
                    draws.push(crate::stream::Draw { mesh: crate::bridge::BOX_MESH, first_index: 0, index_count: 36, texture: None, first_instance: first, instance_count: n });
                }
            }
        }
        (out, draws)
    };
    let solid = draw(groups, [1.0, 1.0, 1.0, 1.0]);
    let mut ghosts: std::collections::BTreeMap<(Piece, Material), Vec<[f32; 12]>> = Default::default();
    if let Some(g) = ghost {
        ghosts.entry((g.slot.piece, g.material)).or_default().push(transform(g));
    }
    (solid, draw(ghosts, GHOST))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn apply(x: &[f32; 12], p: [f32; 3]) -> [f32; 3] {
        [x[0] * p[0] + x[3] * p[1] + x[6] * p[2] + x[9], x[1] * p[0] + x[4] * p[1] + x[7] * p[2] + x[10], x[2] * p[0] + x[5] * p[1] + x[8] * p[2] + x[11]]
    }

    fn close(a: [f32; 3], b: [f32; 3]) -> bool {
        (0..3).all(|k| (a[k] - b[k]).abs() < 0.01)
    }

    #[test]
    fn pieces_take_the_build_s_own_meshes() {
        assert_eq!(mesh_path(Piece::Wall, Material::Wood), "/game/packages/pbw/wood/l1/pbw_w1_solid");
        assert_eq!(mesh_path(Piece::Stair, Material::Stone), "/game/packages/pbw/brick/l1/pbw_b1_stairw");
        assert_eq!(mesh_path(Piece::Roof, Material::Metal), "/game/packages/pbw/metal/l1/pbw_m1_roofc");
        assert_eq!(all_meshes().len(), 12);
    }

    #[test]
    fn a_floor_fills_its_cell_whichever_way_it_turns() {
        for turn in 0..4 {
            let b = Built { id: 1, slot: Slot { cell: [2, -1, 0], piece: Piece::Floor, edge: 0 }, material: Material::Wood, turn, health: 1.0 };
            let x = transform(&b);
            // The mesh's corners (-256, 0) and (256, 512) land on opposite corners of cell (2, -1).
            let (a, c) = (apply(&x, [-256.0, 0.0, 0.0]), apply(&x, [256.0, 512.0, 0.0]));
            let (lo, hi) = ([a[0].min(c[0]), a[1].min(c[1])], [a[0].max(c[0]), a[1].max(c[1])]);
            assert!(close([lo[0], lo[1], 0.0], [1024.0, -512.0, 0.0]) && close([hi[0], hi[1], 0.0], [1536.0, 0.0, 0.0]), "turn {turn}: {lo:?} {hi:?}");
        }
    }

    #[test]
    fn a_ramp_climbs_the_way_you_face_and_walls_stand_on_edges() {
        // Facing +x: the high end (mesh y = 0) is at the far (+x) side of the cell.
        let ramp = Built { id: 1, slot: Slot { cell: [0, 0, 0], piece: Piece::Stair, edge: 0 }, material: Material::Wood, turn: 0, health: 1.0 };
        let x = transform(&ramp);
        assert!(close(apply(&x, [0.0, 0.0, 384.0]), [512.0, 256.0, 384.0]));
        assert!(close(apply(&x, [0.0, 512.0, 0.0]), [0.0, 256.0, 0.0]));
        let east = Built { id: 2, slot: wall_slot([0, 0, 0], 0), material: Material::Wood, turn: 0, health: 1.0 };
        let x = transform(&east);
        assert!(close(apply(&x, [-256.0, 0.0, 0.0]), [512.0, 0.0, 0.0]) || close(apply(&x, [-256.0, 0.0, 0.0]), [512.0, 512.0, 0.0]));
        assert_eq!(wall_slot([1, 0, 0], 2), wall_slot([0, 0, 0], 0), "the west wall of one cell is the east wall of the next");
    }

    #[test]
    fn you_build_ahead_of_you_and_a_slot_holds_one_piece_until_it_breaks() {
        let (slot, turn) = target([100.0, 100.0, 0.0], 0.0, 0.0, Piece::Floor);
        assert_eq!((slot.cell, turn), ([1, 0, 0], 0));
        let (wall, _) = target([100.0, 100.0, 0.0], 90.0, 0.0, Piece::Wall);
        assert_eq!(wall, wall_slot([0, 0, 0], 1));
        let (roof, _) = target([100.0, 100.0, 0.0], 0.0, 0.0, Piece::Roof);
        assert_eq!(roof.cell[2], 1);
        let mut b = Builds::default();
        let id = b.place(slot, Material::Wood, turn).unwrap();
        assert!(b.place(slot, Material::Metal, turn).is_none());
        assert!(!b.damage(id, 100.0));
        assert!(b.damage(id, 100.0));
        assert!(b.place(slot, Material::Metal, turn).is_some());
    }
}
