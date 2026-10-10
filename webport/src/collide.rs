//! Standing on and bumping into the island's own meshes: a POI's ground plates, floors, stairs, walls and rocks.
//! Each loaded mesh gets a grid of its triangles in its own space; each placement is found through a world grid of
//! bounding circles, and a segment is tested in the mesh's space (so a mesh is stored once however often it is placed).

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::rc::Rc;

/// The same layout as `scene::Xform`: the three scaled axes, then the translation.
pub type Xform = [f32; 12];

const WORLD_CELL: f32 = 1_024.0;
const SHAPE_CELLS: f32 = 48.0;
const MIN_SHAPE_CELL: f32 = 30.0;

/// Meshes you walk through, as in the game: undergrowth, cards and effects.
const PASSABLE: [&str; 14] = ["bush", "grass", "flower", "foliage", "fern", "leaves", "plant", "weed", "shrub", "vine", "ivy", "decal", "cloud", "/fx/"];

pub fn collides(path: &str) -> bool {
    let p = path.to_ascii_lowercase();
    !PASSABLE.iter().any(|k| p.contains(k))
}

/// What a pickaxe gets from a mesh, by its name: 0 wood, 1 stone, 2 metal (as `build::Material::index`).
pub fn harvest_of(path: &str) -> Option<u8> {
    let p = path.to_ascii_lowercase();
    let any = |keys: &[&str]| keys.iter().any(|k| p.contains(k));
    if any(&["tree", "wood", "fence", "pallet", "plank", "log", "crate", "shed", "barn", "/sm_bed", "dresser", "chair", "table", "door", "shelf", "cabinet"]) {
        Some(0)
    } else if any(&["rock", "stone", "brick", "boulder", "cliff", "concrete", "cinder"]) {
        Some(1)
    } else if any(&["car", "truck", "metal", "vehicle", "fridge", "washer", "dryer", "container", "tire", "barrel", "pipe", "vent", "aircondition", "machine"]) {
        Some(2)
    } else {
        None
    }
}

/// A segment's first hit: how far along, the placement's tag (a built piece's id; 0 for the map's own meshes), and what
/// a pickaxe would get from it.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Hit {
    pub t: f32,
    pub tag: u32,
    pub harvest: Option<u8>,
}

pub struct Shape {
    verts: Vec<[f32; 3]>,
    tris: Vec<[u32; 3]>,
    min: [f32; 2],
    cell: f32,
    nx: usize,
    ny: usize,
    cells: Vec<Vec<u32>>,
    pub radius: f32,
}

fn sub(a: [f32; 3], b: [f32; 3]) -> [f32; 3] {
    [a[0] - b[0], a[1] - b[1], a[2] - b[2]]
}

fn cross(a: [f32; 3], b: [f32; 3]) -> [f32; 3] {
    [a[1] * b[2] - a[2] * b[1], a[2] * b[0] - a[0] * b[2], a[0] * b[1] - a[1] * b[0]]
}

fn dot(a: [f32; 3], b: [f32; 3]) -> f32 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}

/// Where along `origin + t * dir` (t in 0..=1) the segment meets triangle `a b c`, either side.
fn segment_triangle(origin: [f32; 3], dir: [f32; 3], a: [f32; 3], b: [f32; 3], c: [f32; 3]) -> Option<f32> {
    let (e1, e2) = (sub(b, a), sub(c, a));
    let p = cross(dir, e2);
    let det = dot(e1, p);
    if det.abs() < 1e-9 {
        return None;
    }
    let inv = 1.0 / det;
    let s = sub(origin, a);
    let u = dot(s, p) * inv;
    if !(0.0..=1.0).contains(&u) {
        return None;
    }
    let q = cross(s, e1);
    let v = dot(dir, q) * inv;
    if v < 0.0 || u + v > 1.0 {
        return None;
    }
    let t = dot(e2, q) * inv;
    (0.0..=1.0).contains(&t).then_some(t)
}

impl Shape {
    pub fn new(positions: &[f32], indices: &[u32]) -> Option<Shape> {
        let verts: Vec<[f32; 3]> = positions.chunks_exact(3).map(|p| [p[0], p[1], p[2]]).collect();
        let tris: Vec<[u32; 3]> = indices.chunks_exact(3).filter(|t| t.iter().all(|&i| (i as usize) < verts.len())).map(|t| [t[0], t[1], t[2]]).collect();
        if tris.is_empty() {
            return None;
        }
        let (mut lo, mut hi) = ([f32::MAX; 2], [f32::MIN; 2]);
        for v in &verts {
            for k in 0..2 {
                lo[k] = lo[k].min(v[k]);
                hi[k] = hi[k].max(v[k]);
            }
        }
        let cell = ((hi[0] - lo[0]).max(hi[1] - lo[1]) / SHAPE_CELLS).max(MIN_SHAPE_CELL);
        let nx = ((hi[0] - lo[0]) / cell).floor() as usize + 1;
        let ny = ((hi[1] - lo[1]) / cell).floor() as usize + 1;
        let mut shape = Shape { radius: verts.iter().map(|v| dot(*v, *v).sqrt()).fold(0.0, f32::max), verts, tris: Vec::new(), min: lo, cell, nx, ny, cells: vec![Vec::new(); nx * ny] };
        for (k, t) in tris.iter().enumerate() {
            let p = t.map(|i| shape.verts[i as usize]);
            let (a, b) = ([p[0][0].min(p[1][0]).min(p[2][0]), p[0][1].min(p[1][1]).min(p[2][1])], [p[0][0].max(p[1][0]).max(p[2][0]), p[0][1].max(p[1][1]).max(p[2][1])]);
            let ((x0, y0), (x1, y1)) = (shape.cell_of(a), shape.cell_of(b));
            for y in y0..=y1 {
                for x in x0..=x1 {
                    shape.cells[y * nx + x].push(k as u32);
                }
            }
        }
        shape.tris = tris;
        Some(shape)
    }

    fn cell_of(&self, p: [f32; 2]) -> (usize, usize) {
        let f = |v: f32, lo: f32, n: usize| (((v - lo) / self.cell).floor().max(0.0) as usize).min(n - 1);
        (f(p[0], self.min[0], self.nx), f(p[1], self.min[1], self.ny))
    }

    pub fn bytes(&self) -> u64 {
        (self.verts.len() * 12 + self.tris.len() * 12 + self.cells.iter().map(|c| c.len() * 4 + 24).sum::<usize>()) as u64
    }

    /// The first hit along the segment from `a` to `b` (both in this mesh's space), as a fraction of the way.
    pub fn segment(&self, a: [f32; 3], b: [f32; 3]) -> Option<f32> {
        let ((x0, y0), (x1, y1)) = (self.cell_of([a[0].min(b[0]), a[1].min(b[1])]), self.cell_of([a[0].max(b[0]), a[1].max(b[1])]));
        let max_x = self.min[0] + self.nx as f32 * self.cell;
        let max_y = self.min[1] + self.ny as f32 * self.cell;
        if a[0].max(b[0]) < self.min[0] || a[1].max(b[1]) < self.min[1] || a[0].min(b[0]) > max_x || a[1].min(b[1]) > max_y {
            return None;
        }
        let mut seen: Vec<u32> = Vec::new();
        for y in y0..=y1 {
            for x in x0..=x1 {
                seen.extend_from_slice(&self.cells[y * self.nx + x]);
            }
        }
        seen.sort_unstable();
        seen.dedup();
        let dir = sub(b, a);
        seen.iter().filter_map(|&k| {
            let t = self.tris[k as usize];
            segment_triangle(a, dir, self.verts[t[0] as usize], self.verts[t[1] as usize], self.verts[t[2] as usize])
        }).fold(None, |best: Option<f32>, t| Some(best.map_or(t, |b| b.min(t))))
    }
}

fn apply(x: &Xform, p: [f32; 3]) -> [f32; 3] {
    [
        x[0] * p[0] + x[3] * p[1] + x[6] * p[2] + x[9],
        x[1] * p[0] + x[4] * p[1] + x[7] * p[2] + x[10],
        x[2] * p[0] + x[5] * p[1] + x[8] * p[2] + x[11],
    ]
}

/// The transform back from the world into a placement's space.
pub fn invert(x: &Xform) -> Option<Xform> {
    let (a, b, c) = ([x[0], x[1], x[2]], [x[3], x[4], x[5]], [x[6], x[7], x[8]]);
    let det = dot(a, cross(b, c));
    if det.abs() < 1e-12 {
        return None;
    }
    // Rows of the inverse are the cross products of the columns, over the determinant.
    let (r0, r1, r2) = (cross(b, c), cross(c, a), cross(a, b));
    let m = [r0[0] / det, r1[0] / det, r2[0] / det, r0[1] / det, r1[1] / det, r2[1] / det, r0[2] / det, r1[2] / det, r2[2] / det];
    let t = [x[9], x[10], x[11]];
    let it = [-(m[0] * t[0] + m[3] * t[1] + m[6] * t[2]), -(m[1] * t[0] + m[4] * t[1] + m[7] * t[2]), -(m[2] * t[0] + m[5] * t[1] + m[8] * t[2])];
    Some([m[0], m[1], m[2], m[3], m[4], m[5], m[6], m[7], m[8], it[0], it[1], it[2]])
}

struct Placed {
    mesh: u32,
    tag: u32,
    inverse: Xform,
    center: [f32; 3],
    radius: f32,
    cells: [i32; 4],
}

#[derive(Default)]
pub struct World {
    shapes: HashMap<u32, Rc<Shape>>,
    harvest: HashMap<u32, u8>,
    placed: Vec<Option<Placed>>,
    free: Vec<usize>,
    by_mesh: HashMap<u32, Vec<usize>>,
    grid: HashMap<(i32, i32), Vec<usize>>,
    /// When each placement was last looked at, so a query visits it once without sorting (`stamp` counts queries).
    seen: RefCell<Vec<u32>>,
    stamp: Cell<u32>,
    /// Counts the island's placements added (not built pieces): new ground may have streamed in under or over someone.
    island_version: u64,
}

fn largest_scale(x: &Xform) -> f32 {
    let len = |i: usize| (x[i] * x[i] + x[i + 1] * x[i + 1] + x[i + 2] * x[i + 2]).sqrt();
    len(0).max(len(3)).max(len(6))
}

fn cell(v: f32) -> i32 {
    (v / WORLD_CELL).floor() as i32
}

impl World {
    pub fn add_mesh(&mut self, mesh: u32, shape: Shape, placements: &[Xform]) {
        self.shapes.insert(mesh, Rc::new(shape));
        for x in placements {
            self.add_placement(mesh, x);
        }
    }

    /// What a pickaxe gets from mesh `mesh` (see `harvest_of`).
    pub fn set_harvest(&mut self, mesh: u32, material: Option<u8>) {
        match material {
            Some(m) => self.harvest.insert(mesh, m),
            None => self.harvest.remove(&mesh),
        };
    }

    pub fn has(&self, mesh: u32) -> bool {
        self.shapes.contains_key(&mesh)
    }

    pub fn add_placement(&mut self, mesh: u32, x: &Xform) {
        self.add_tagged(mesh, x, 0);
    }

    /// Places `mesh` at `x` with `tag` (a built piece's id); the handle to remove it by.
    pub fn add_tagged(&mut self, mesh: u32, x: &Xform, tag: u32) -> Option<usize> {
        let shape = self.shapes.get(&mesh)?;
        let inverse = invert(x)?;
        let radius = shape.radius * largest_scale(x);
        let center = [x[9], x[10], x[11]];
        let cells = [cell(center[0] - radius), cell(center[1] - radius), cell(center[0] + radius), cell(center[1] + radius)];
        let placed = Placed { mesh, tag, inverse, center, radius, cells };
        let k = match self.free.pop() {
            Some(k) => {
                self.placed[k] = Some(placed);
                k
            }
            None => {
                self.placed.push(Some(placed));
                self.seen.borrow_mut().push(0);
                self.placed.len() - 1
            }
        };
        self.by_mesh.entry(mesh).or_default().push(k);
        if tag == 0 {
            self.island_version += 1;
        }
        for gy in cells[1]..=cells[3] {
            for gx in cells[0]..=cells[2] {
                self.grid.entry((gx, gy)).or_default().push(k);
            }
        }
        Some(k)
    }

    fn forget(&mut self, k: usize) -> Option<u32> {
        let p = self.placed.get_mut(k)?.take()?;
        for gy in p.cells[1]..=p.cells[3] {
            for gx in p.cells[0]..=p.cells[2] {
                if let Some(list) = self.grid.get_mut(&(gx, gy)) {
                    list.retain(|&i| i != k);
                    if list.is_empty() {
                        self.grid.remove(&(gx, gy));
                    }
                }
            }
        }
        self.free.push(k);
        Some(p.mesh)
    }

    /// Removes one placement (a built piece that broke).
    pub fn remove_placement(&mut self, k: usize) {
        if let Some(mesh) = self.forget(k) {
            if let Some(list) = self.by_mesh.get_mut(&mesh) {
                list.retain(|&i| i != k);
            }
        }
    }

    /// Forgets mesh `mesh` and every place it was put (it was evicted).
    pub fn remove_mesh(&mut self, mesh: u32) {
        self.shapes.remove(&mesh);
        for k in self.by_mesh.remove(&mesh).unwrap_or_default() {
            self.forget(k);
        }
    }

    pub fn placements(&self) -> usize {
        self.placed.len() - self.free.len()
    }

    pub fn bytes(&self) -> u64 {
        self.shapes.values().map(|s| s.bytes()).sum::<u64>() + self.placed.len() as u64 * 72
    }

    /// The first hit along the world segment from `a` to `b`, as a fraction of the way.
    pub fn segment(&self, a: [f32; 3], b: [f32; 3]) -> Option<f32> {
        self.segment_hit(a, b).map(|h| h.t)
    }

    /// The first hit along the world segment from `a` to `b`, and what it hit.
    pub fn segment_hit(&self, a: [f32; 3], b: [f32; 3]) -> Option<Hit> {
        let stamp = self.stamp.get().wrapping_add(1).max(1);
        self.stamp.set(stamp);
        let mut seen = self.seen.borrow_mut();
        let dir = sub(b, a);
        let len2 = dot(dir, dir).max(1e-9);
        let mut best: Option<Hit> = None;
        let cells = (cell(a[0].min(b[0])), cell(a[1].min(b[1])), cell(a[0].max(b[0])), cell(a[1].max(b[1])));
        let ids = (cells.1..=cells.3).flat_map(|gy| (cells.0..=cells.2).map(move |gx| (gx, gy))).filter_map(|c| self.grid.get(&c)).flatten();
        for &k in ids {
            if seen[k] == stamp {
                continue;
            }
            seen[k] = stamp;
            let Some(p) = &self.placed[k] else { continue };
            // Skip a placement whose bounding sphere the segment misses.
            let t = (dot(sub(p.center, a), dir) / len2).clamp(0.0, 1.0);
            let near = sub(p.center, [a[0] + dir[0] * t, a[1] + dir[1] * t, a[2] + dir[2] * t]);
            if dot(near, near) > p.radius * p.radius {
                continue;
            }
            let Some(shape) = self.shapes.get(&p.mesh) else { continue };
            if let Some(t) = shape.segment(apply(&p.inverse, a), apply(&p.inverse, b)) {
                if best.is_none_or(|b| t < b.t) {
                    best = Some(Hit { t, tag: p.tag, harvest: self.harvest.get(&p.mesh).copied() });
                }
            }
        }
        best
    }

    /// The highest surface under `(x, y)` from height `top` down to `top - depth`.
    pub fn floor(&self, x: f32, y: f32, top: f32, depth: f32) -> Option<f32> {
        self.segment([x, y, top], [x, y, top - depth]).map(|t| top - t * depth)
    }

    pub fn island_version(&self) -> u64 {
        self.island_version
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A 1000 x 1000 floor at height 0 around the origin, and a wall along x = 300 from z 0 to 300.
    fn floor_and_wall() -> (Shape, Shape) {
        let floor = Shape::new(&[-500.0, -500.0, 0.0, 500.0, -500.0, 0.0, 500.0, 500.0, 0.0, -500.0, 500.0, 0.0], &[0, 1, 2, 0, 2, 3]).unwrap();
        let wall = Shape::new(&[300.0, -500.0, 0.0, 300.0, 500.0, 0.0, 300.0, 500.0, 300.0, 300.0, -500.0, 300.0], &[0, 1, 2, 0, 2, 3]).unwrap();
        (floor, wall)
    }

    fn at(x: f32, y: f32, z: f32, scale: f32, yaw: f32) -> Xform {
        let (s, c) = yaw.to_radians().sin_cos();
        [c * scale, s * scale, 0.0, -s * scale, c * scale, 0.0, 0.0, 0.0, scale, x, y, z]
    }

    #[test]
    fn a_placed_floor_is_stood_on_where_it_is_and_nowhere_else() {
        let (floor, _) = floor_and_wall();
        let mut w = World::default();
        w.add_mesh(1, floor, &[at(10_000.0, 0.0, 2_304.0, 1.0, 0.0)]);
        assert_eq!(w.floor(10_100.0, 50.0, 2_400.0, 1_000.0), Some(2_304.0));
        assert_eq!(w.floor(10_100.0, 50.0, 2_200.0, 1_000.0), None, "a floor above you is not under you");
        assert_eq!(w.floor(0.0, 0.0, 2_400.0, 1_000.0), None);
        w.add_placement(1, &at(-20_000.0, 5_000.0, 100.0, 10.0, 30.0));
        assert_eq!(w.floor(-20_000.0 + 4_000.0, 5_000.0, 500.0, 1_000.0).map(|z| z.round()), Some(100.0), "scaled ten times and turned");
        w.remove_mesh(1);
        assert_eq!(w.floor(10_100.0, 50.0, 2_400.0, 1_000.0), None);
        assert_eq!(w.placements(), 0);
        assert!(w.grid.is_empty(), "an evicted mesh leaves nothing behind in the grid");
        let (floor, _) = floor_and_wall();
        w.add_mesh(1, floor, &[at(10_000.0, 0.0, 2_304.0, 1.0, 0.0)]);
        assert_eq!(w.placed.len(), 2, "freed slots are reused");
        assert_eq!(w.floor(10_100.0, 50.0, 2_400.0, 1_000.0), Some(2_304.0));
    }

    #[test]
    fn a_wall_stops_a_step_and_a_shot_through_it() {
        let (_, wall) = floor_and_wall();
        let mut w = World::default();
        w.add_mesh(2, wall, &[at(0.0, 0.0, 0.0, 1.0, 0.0)]);
        let t = w.segment([200.0, 0.0, 100.0], [400.0, 0.0, 100.0]).unwrap();
        assert!((t - 0.5).abs() < 1e-4);
        assert!(w.segment([200.0, 0.0, 400.0], [400.0, 0.0, 400.0]).is_none(), "over the top");
        assert!(w.segment([0.0, 0.0, 100.0], [200.0, 0.0, 100.0]).is_none());
        assert!(w.segment([-5_000.0, 0.0, 150.0], [20_000.0, 0.0, 150.0]).is_some(), "a long shot meets it too");
    }

    #[test]
    fn a_tagged_piece_reports_its_tag_and_goes_when_removed() {
        let (_, wall) = floor_and_wall();
        let mut w = World::default();
        w.shapes.insert(9, Rc::new(wall));
        w.set_harvest(9, Some(0));
        let k = w.add_tagged(9, &at(0.0, 0.0, 0.0, 1.0, 0.0), 77).unwrap();
        let hit = w.segment_hit([200.0, 0.0, 100.0], [400.0, 0.0, 100.0]).unwrap();
        assert_eq!((hit.tag, hit.harvest), (77, Some(0)));
        w.remove_placement(k);
        assert!(w.segment_hit([200.0, 0.0, 100.0], [400.0, 0.0, 100.0]).is_none());
        assert_eq!(harvest_of("/game/environments/props/trees/pine_01"), Some(0));
        assert_eq!(harvest_of("/game/vehicles/fort_vehicles_01/meshes/semitruck_trailer"), Some(2));
    }

    #[test]
    fn undergrowth_is_walked_through_and_transforms_invert() {
        assert!(!collides("/game/environments/foliage/bush_01") && collides("/game/building/walls/s_brick_wall"));
        let x = at(5.0, -7.0, 3.0, 2.0, 40.0);
        let p = apply(&invert(&x).unwrap(), apply(&x, [1.0, 2.0, 3.0]));
        assert!((p[0] - 1.0).abs() < 1e-4 && (p[1] - 2.0).abs() < 1e-4 && (p[2] - 3.0).abs() < 1e-4);
    }
}
