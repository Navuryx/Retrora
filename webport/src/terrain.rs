const MAGIC: &[u8; 4] = b"RHM1";
const WATER: i16 = i16::MIN;

#[derive(Clone, Debug, PartialEq)]
pub struct HeightMap {
    pub min_x: f32,
    pub min_y: f32,
    pub step: f32,
    pub nx: u32,
    pub ny: u32,
    pub ground: Vec<Option<f32>>,
}

impl HeightMap {
    pub fn parse(bytes: &[u8]) -> Result<Self, String> {
        if bytes.len() < 24 || &bytes[..4] != MAGIC {
            return Err("not a height map (no RHM1 header)".into());
        }
        let f = |at: usize| f32::from_le_bytes(bytes[at..at + 4].try_into().unwrap());
        let u = |at: usize| u32::from_le_bytes(bytes[at..at + 4].try_into().unwrap());
        let (min_x, min_y, step, nx, ny) = (f(4), f(8), f(12), u(16), u(20));
        if !(step > 0.0) || nx < 2 || ny < 2 {
            return Err(format!("bad height map header: step {step}, {nx} x {ny}"));
        }
        let count = (nx as usize).checked_mul(ny as usize).ok_or("height map too large")?;
        if bytes.len() != 24 + count * 4 {
            return Err(format!("height map is {} bytes, its header says {}", bytes.len(), 24 + count * 4));
        }
        let ground = bytes[24..]
            .chunks_exact(4)
            .map(|c| i16::from_le_bytes([c[0], c[1]]))
            .map(|g| (g != WATER).then_some(g as f32))
            .collect();
        Ok(HeightMap { min_x, min_y, step, nx, ny, ground })
    }

    pub fn at(&self, ix: u32, iy: u32) -> Option<f32> {
        self.ground[(iy * self.nx + ix) as usize]
    }

    pub fn ground_at(&self, x: f32, y: f32) -> Option<f32> {
        let fx = ((x - self.min_x) / self.step).round();
        let fy = ((y - self.min_y) / self.step).round();
        if !(fx >= 0.0 && fy >= 0.0 && fx < self.nx as f32 && fy < self.ny as f32) {
            return None;
        }
        self.at(fx as u32, fy as u32)
    }

    pub fn height_at(&self, x: f32, y: f32) -> Option<f32> {
        let near = self.ground_at(x, y)?;
        let fx = ((x - self.min_x) / self.step).clamp(0.0, (self.nx - 1) as f32);
        let fy = ((y - self.min_y) / self.step).clamp(0.0, (self.ny - 1) as f32);
        let (ix, iy) = ((fx.floor() as u32).min(self.nx - 2), (fy.floor() as u32).min(self.ny - 2));
        let (tx, ty) = (fx - ix as f32, fy - iy as f32);
        let h = |dx: u32, dy: u32| self.at(ix + dx, iy + dy).unwrap_or(near);
        let low = h(0, 0) + (h(1, 0) - h(0, 0)) * tx;
        let high = h(0, 1) + (h(1, 1) - h(0, 1)) * tx;
        Some(low + (high - low) * ty)
    }

    pub fn sea_level(&self) -> f32 {
        self.ground.iter().flatten().copied().fold(f32::MAX, f32::min).min(0.0)
    }

    pub fn center(&self) -> (f32, f32) {
        (self.min_x + self.step * (self.nx - 1) as f32 / 2.0, self.min_y + self.step * (self.ny - 1) as f32 / 2.0)
    }

    pub fn highest(&self) -> f32 {
        self.ground.iter().flatten().copied().fold(self.sea_level(), f32::max)
    }
}

#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Vertex {
    pub position: [f32; 3],
    pub normal: [f32; 3],
    pub water: f32,
    pub pad: f32,
}

pub const VERTEX_SIZE: usize = std::mem::size_of::<Vertex>();

pub struct Mesh {
    pub vertices: Vec<Vertex>,
    pub indices: Vec<u32>,
}

impl Mesh {
    pub fn build(map: &HeightMap) -> Mesh {
        let sea = map.sea_level();
        let height = |ix: i64, iy: i64| {
            let ix = ix.clamp(0, map.nx as i64 - 1) as u32;
            let iy = iy.clamp(0, map.ny as i64 - 1) as u32;
            map.at(ix, iy).unwrap_or(sea)
        };
        let mut vertices = Vec::with_capacity((map.nx * map.ny) as usize);
        for iy in 0..map.ny {
            for ix in 0..map.nx {
                let (x, y) = (map.min_x + ix as f32 * map.step, map.min_y + iy as f32 * map.step);
                let water = map.at(ix, iy).is_none();
                let (i, j) = (ix as i64, iy as i64);
                let dzdx = (height(i + 1, j) - height(i - 1, j)) / (2.0 * map.step);
                let dzdy = (height(i, j + 1) - height(i, j - 1)) / (2.0 * map.step);
                let normal = if water { [0.0, 0.0, 1.0] } else { normalize([-dzdx, -dzdy, 1.0]) };
                vertices.push(Vertex { position: [x, y, height(i, j)], normal, water: if water { 1.0 } else { 0.0 }, pad: 0.0 });
            }
        }
        let mut indices = Vec::with_capacity(((map.nx - 1) * (map.ny - 1) * 6) as usize);
        for iy in 0..map.ny - 1 {
            for ix in 0..map.nx - 1 {
                let a = iy * map.nx + ix;
                let (b, c, d) = (a + 1, a + map.nx, a + map.nx + 1);
                indices.extend_from_slice(&[a, c, b, b, c, d]);
            }
        }
        Mesh { vertices, indices }
    }

    pub fn vertex_bytes(&self) -> Vec<u8> {
        let mut out = Vec::with_capacity(self.vertices.len() * VERTEX_SIZE);
        for v in &self.vertices {
            for f in v.position.iter().chain(v.normal.iter()).chain([v.water, v.pad].iter()) {
                out.extend_from_slice(&f.to_le_bytes());
            }
        }
        out
    }

    pub fn index_bytes(&self) -> Vec<u8> {
        self.indices.iter().flat_map(|i| i.to_le_bytes()).collect()
    }
}

fn normalize(v: [f32; 3]) -> [f32; 3] {
    let len = (v[0] * v[0] + v[1] * v[1] + v[2] * v[2]).sqrt();
    if len == 0.0 {
        return [0.0, 0.0, 1.0];
    }
    [v[0] / len, v[1] / len, v[2] / len]
}

fn dot(a: [f32; 3], b: [f32; 3]) -> f32 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct FlyInput {
    pub forward: f32,
    pub right: f32,
    pub up: f32,
    pub fast: bool,
}

impl FlyInput {
    pub fn from_keys(held: impl Fn(&str) -> bool) -> FlyInput {
        let any = |codes: &[&str]| codes.iter().any(|c| held(c));
        let axis = |plus: &[&str], minus: &[&str]| (any(plus) as i32 - any(minus) as i32) as f32;
        FlyInput {
            forward: axis(&["KeyW", "ArrowUp"], &["KeyS", "ArrowDown"]),
            right: axis(&["KeyD", "ArrowRight"], &["KeyA", "ArrowLeft"]),
            up: axis(&["Space", "KeyE"], &["KeyQ", "KeyC", "ControlLeft"]),
            fast: any(&["ShiftLeft", "ShiftRight"]),
        }
    }
}

pub fn is_fly_key(code: &str) -> bool {
    matches!(
        code,
        "KeyW" | "KeyA" | "KeyS" | "KeyD" | "KeyQ" | "KeyE" | "KeyC" | "Space" | "ShiftLeft" | "ShiftRight" | "ControlLeft" | "ArrowUp" | "ArrowDown" | "ArrowLeft" | "ArrowRight"
    )
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Camera {
    pub position: [f32; 3],
    pub yaw: f32,
    pub pitch: f32,
    pub fov_y: f32,
    pub near: f32,
}

pub const SPEED: f32 = 3_000.0;
pub const FAST: f32 = 6.0;
pub const LOOK_DEGREES_PER_PIXEL: f32 = 0.12;
pub const MAX_PITCH: f32 = 89.0;

impl Camera {
    pub fn overlooking(map: &HeightMap) -> Camera {
        let (cx, cy) = map.center();
        let span = map.step * map.nx.max(map.ny) as f32;
        Camera { position: [cx - span * 0.45, cy, map.highest() + span * 0.15], yaw: 0.0, pitch: -20.0, fov_y: 70.0, near: 10.0 }
    }

    pub fn forward(&self) -> [f32; 3] {
        let (y, p) = (self.yaw.to_radians(), self.pitch.to_radians());
        [p.cos() * y.cos(), p.cos() * y.sin(), p.sin()]
    }

    pub fn right(&self) -> [f32; 3] {
        let y = self.yaw.to_radians();
        [-y.sin(), y.cos(), 0.0]
    }

    pub fn up(&self) -> [f32; 3] {
        let (y, p) = (self.yaw.to_radians(), self.pitch.to_radians());
        [-p.sin() * y.cos(), -p.sin() * y.sin(), p.cos()]
    }

    pub fn look(&mut self, dx: f32, dy: f32) {
        self.yaw = (self.yaw + dx * LOOK_DEGREES_PER_PIXEL).rem_euclid(360.0);
        self.pitch = (self.pitch - dy * LOOK_DEGREES_PER_PIXEL).clamp(-MAX_PITCH, MAX_PITCH);
    }

    pub fn fly(&mut self, input: FlyInput, dt: f32) {
        let speed = SPEED * if input.fast { FAST } else { 1.0 } * dt.clamp(0.0, 0.25);
        let (f, r) = (self.forward(), self.right());
        for k in 0..3 {
            self.position[k] += (f[k] * input.forward + r[k] * input.right) * speed;
        }
        self.position[2] += input.up * speed;
    }

    pub fn view_proj(&self, aspect: f32) -> [f32; 16] {
        let (r, u, f) = (self.right(), self.up(), self.forward());
        let p = self.position;
        let t = 1.0 / (self.fov_y.to_radians() / 2.0).tan();
        let sx = t / aspect.max(1e-3);
        let row_x = [r[0] * sx, r[1] * sx, r[2] * sx, -dot(r, p) * sx];
        let row_y = [u[0] * t, u[1] * t, u[2] * t, -dot(u, p) * t];
        let row_z = [0.0, 0.0, 0.0, self.near];
        let row_w = [f[0], f[1], f[2], -dot(f, p)];
        let mut m = [0.0; 16];
        for c in 0..4 {
            m[c * 4] = row_x[c];
            m[c * 4 + 1] = row_y[c];
            m[c * 4 + 2] = row_z[c];
            m[c * 4 + 3] = row_w[c];
        }
        m
    }
}

pub fn project(m: &[f32; 16], p: [f32; 3]) -> [f32; 3] {
    let v = [p[0], p[1], p[2], 1.0];
    let row = |r: usize| (0..4).map(|c| m[c * 4 + r] * v[c]).sum::<f32>();
    let w = row(3);
    [row(0) / w, row(1) / w, row(2) / w]
}

#[cfg(test)]
mod tests {
    use super::*;

    fn bytes(nx: u32, ny: u32, cells: &[i16]) -> Vec<u8> {
        let mut out = MAGIC.to_vec();
        for v in [-1000.0f32, 2000.0, 500.0] {
            out.extend_from_slice(&v.to_le_bytes());
        }
        out.extend_from_slice(&nx.to_le_bytes());
        out.extend_from_slice(&ny.to_le_bytes());
        for g in cells {
            out.extend_from_slice(&g.to_le_bytes());
            out.extend_from_slice(&g.to_le_bytes());
        }
        out
    }

    #[test]
    fn a_height_map_reads_its_header_and_water() {
        let m = HeightMap::parse(&bytes(3, 2, &[10, 20, WATER, 40, 50, 60])).unwrap();
        assert_eq!((m.min_x, m.min_y, m.step, m.nx, m.ny), (-1000.0, 2000.0, 500.0, 3, 2));
        assert_eq!(m.at(1, 0), Some(20.0));
        assert_eq!(m.at(2, 0), None);
        assert_eq!(m.at(0, 1), Some(40.0));
        assert_eq!(m.sea_level(), 0.0);
        assert_eq!(m.highest(), 60.0);
        assert_eq!(m.ground_at(-1000.0 + 480.0, 2000.0 + 10.0), Some(20.0));
        assert_eq!(m.ground_at(-1000.0, 2000.0 + 500.0), Some(40.0));
        assert_eq!(m.ground_at(-2000.0, 2000.0), None);
        assert_eq!(m.ground_at(-1000.0, 9000.0), None);
    }

    #[test]
    fn heights_blend_between_cells_and_water_has_none() {
        let m = HeightMap::parse(&bytes(3, 2, &[0, 100, WATER, 200, 300, 60])).unwrap();
        assert_eq!(m.height_at(-1000.0 + 250.0, 2000.0), Some(50.0));
        assert_eq!(m.height_at(-1000.0, 2000.0 + 250.0), Some(100.0));
        assert_eq!(m.height_at(-1000.0 + 1000.0, 2000.0), None);
        assert_eq!(m.height_at(-1000.0 + 500.0, 2000.0 + 500.0), Some(300.0));
    }

    #[test]
    fn broken_height_maps_are_refused() {
        let good = bytes(2, 2, &[1, 2, 3, 4]);
        assert!(HeightMap::parse(&good[..good.len() - 1]).is_err());
        assert!(HeightMap::parse(b"RHM2").is_err());
        assert!(HeightMap::parse(&bytes(1, 2, &[1, 2])).is_err());
    }

    #[test]
    fn the_mesh_has_a_vertex_per_cell_and_two_triangles_per_square() {
        let m = HeightMap::parse(&bytes(3, 2, &[10, 20, WATER, 40, 50, 60])).unwrap();
        let mesh = Mesh::build(&m);
        assert_eq!(mesh.vertices.len(), 6);
        assert_eq!(mesh.indices.len(), 2 * 6);
        assert!(mesh.indices.iter().all(|&i| (i as usize) < mesh.vertices.len()));
        let water = mesh.vertices[2];
        assert_eq!((water.water, water.position), (1.0, [0.0, 2000.0, 0.0]));
        assert_eq!(mesh.vertices[4].position, [-500.0, 2500.0, 50.0]);
        assert_eq!(mesh.vertex_bytes().len(), 6 * VERTEX_SIZE);
        assert_eq!(mesh.index_bytes().len(), 12 * 4);
    }

    #[test]
    fn a_slope_tilts_the_normal_away_from_the_rise() {
        let m = HeightMap::parse(&bytes(3, 3, &[0, 500, 1000, 0, 500, 1000, 0, 500, 1000])).unwrap();
        let n = Mesh::build(&m).vertices[4].normal;
        assert!(n[0] < -0.5 && n[1].abs() < 1e-6 && n[2] > 0.5, "{n:?}");
    }

    #[test]
    fn the_triangles_face_up() {
        let m = HeightMap::parse(&bytes(2, 2, &[0, 0, 0, 0])).unwrap();
        let mesh = Mesh::build(&m);
        let cam = Camera { position: [-750.0, 2250.0, 5000.0], yaw: 0.0, pitch: -89.0, fov_y: 70.0, near: 10.0 };
        let vp = cam.view_proj(1.0);
        for tri in mesh.indices.chunks(3) {
            let p: Vec<[f32; 3]> = tri.iter().map(|&i| project(&vp, mesh.vertices[i as usize].position)).collect();
            let area = (p[1][0] - p[0][0]) * (p[2][1] - p[0][1]) - (p[2][0] - p[0][0]) * (p[1][1] - p[0][1]);
            assert!(area > 0.0, "a triangle seen from above is front-facing (counter-clockwise): {area}");
        }
    }

    #[test]
    fn the_camera_projects_ahead_to_the_middle_right_to_the_right_and_up_to_the_top() {
        let cam = Camera { position: [100.0, 200.0, 300.0], yaw: 0.0, pitch: 0.0, fov_y: 90.0, near: 10.0 };
        let vp = cam.view_proj(1.0);
        let ahead = project(&vp, [1100.0, 200.0, 300.0]);
        assert!(ahead[0].abs() < 1e-5 && ahead[1].abs() < 1e-5);
        assert!((ahead[2] - 0.01).abs() < 1e-5, "reversed depth: near / distance");
        assert!(project(&vp, [1100.0, 700.0, 300.0])[0] > 0.4, "+y is to the right at yaw 0 (Unreal is left-handed)");
        assert!(project(&vp, [1100.0, 200.0, 800.0])[1] > 0.4);
        let near = project(&vp, [110.0, 200.0, 300.0])[2];
        let far = project(&vp, [100_000.0, 200.0, 300.0])[2];
        assert!((near - 1.0).abs() < 1e-4 && far < near && far > 0.0);
    }

    #[test]
    fn looking_turns_and_stops_short_of_straight_up() {
        let mut cam = Camera { position: [0.0; 3], yaw: 0.0, pitch: 0.0, fov_y: 70.0, near: 10.0 };
        cam.look(750.0, 0.0);
        assert!((cam.yaw - 90.0).abs() < 1e-3);
        let f = cam.forward();
        assert!(f[0].abs() < 1e-5 && (f[1] - 1.0).abs() < 1e-5);
        cam.look(0.0, -10_000.0);
        assert_eq!(cam.pitch, MAX_PITCH);
        cam.look(-1500.0, 0.0);
        assert!((cam.yaw - 270.0).abs() < 1e-3);
    }

    #[test]
    fn flying_moves_along_the_view_and_faster_when_boosted() {
        let mut cam = Camera { position: [0.0; 3], yaw: 90.0, pitch: 0.0, fov_y: 70.0, near: 10.0 };
        cam.fly(FlyInput { forward: 1.0, ..Default::default() }, 0.2);
        assert!(cam.position[0].abs() < 1e-2 && (cam.position[1] - SPEED * 0.2).abs() < 1e-2);
        let paused = cam.position;
        cam.fly(FlyInput { forward: 1.0, ..Default::default() }, 30.0);
        assert!((cam.position[1] - paused[1] - SPEED * 0.25).abs() < 1e-2, "a long pause moves at most a quarter second");
        let before = cam.position;
        cam.fly(FlyInput { right: 1.0, up: 1.0, fast: true, ..Default::default() }, 0.1);
        assert!((cam.position[0] - (before[0] - SPEED * FAST * 0.1)).abs() < 1e-1);
        assert!((cam.position[2] - SPEED * FAST * 0.1).abs() < 1e-1);
    }

    #[test]
    fn held_keys_become_movement() {
        let held = ["KeyW", "KeyA", "ShiftLeft", "Space", "KeyQ"];
        let input = FlyInput::from_keys(|c| held.contains(&c));
        assert_eq!(input, FlyInput { forward: 1.0, right: -1.0, up: 0.0, fast: true });
        assert_eq!(FlyInput::from_keys(|c| c == "ArrowDown").forward, -1.0);
        assert_eq!(FlyInput::from_keys(|_| false), FlyInput::default());
        assert!(is_fly_key("KeyW") && !is_fly_key("KeyP"));
    }

    #[test]
    fn the_real_island_loads_when_it_is_in_the_repository() {
        let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../data/heights-1.8.1.bin");
        let Ok(raw) = std::fs::read(path) else { return };
        let m = HeightMap::parse(&raw).unwrap();
        assert_eq!((m.nx, m.ny, m.step), (612, 510, 500.0));
        let mesh = Mesh::build(&m);
        assert_eq!(mesh.indices.len(), 611 * 509 * 6);
        let cam = Camera::overlooking(&m);
        let (cx, cy) = m.center();
        let mid = project(&cam.view_proj(16.0 / 9.0), [cx, cy, m.sea_level()]);
        assert!(mid[0].abs() < 1.0 && mid[1].abs() < 1.0 && mid[2] > 0.0, "the island's middle is in view: {mid:?}");
    }
}
