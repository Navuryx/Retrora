use crate::materials::{self, Chain, MaterialInfo, Surface};
use crate::mesh;
use crate::package::{Package, Value};
use crate::scene::{self, Scene, Xform};
use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::rc::Rc;

pub const DEFAULT_BUDGET: u64 = 1536 * 1024 * 1024;
pub const DEFAULT_RADIUS: f32 = 40_000.0;
pub const TEXTURE_SIDE: usize = 512;
pub const VERTEX_BYTES: usize = 24;
pub const INSTANCE_FLOATS: usize = 16;
const PLACEMENT_BYTES: u64 = 64;
const BUDGET_PRESSURE: f64 = 0.85;
const LEVEL_REACH: f32 = 6_000.0;
const LOD1_RATIO: f32 = 0.025;
const CULL_RATIO: f32 = 0.003;
const MIN_RADIUS: f32 = 50.0;

pub const LEVEL_EXPORT_MAX: i64 = 262_144;
const HEAVY_CLASSES: [&str; 10] = ["Landscape", "Model", "BodySetup", "NavCollision", "Foliage", "Polys", "NavMesh", "MapBuildData", "Texture", "Brush"];

pub fn level_ranges(pkg: &Package) -> Vec<(u64, u64)> {
    pkg.exports
        .iter()
        .filter_map(|e| {
            let start = (e.offset - pkg.total_header).max(0) as u64;
            let class = pkg.class_name(e);
            if e.size <= 0 || HEAVY_CLASSES.iter().any(|h| class.contains(h)) {
                return None;
            }
            if e.size <= LEVEL_EXPORT_MAX {
                return Some((start, start + e.size as u64));
            }
            // A base material's compiled shaders follow its properties (BlendMode, ShadingModel): read only the head.
            (class == "Material").then_some((start, start + MATERIAL_HEAD))
        })
        .collect()
}

/// Enough of a cooked Material export to hold its tagged properties.
const MATERIAL_HEAD: u64 = 16_384;

pub const MAP_LEVELS: [&str; 35] = [
    "/Game/Athena/Maps/Athena_Terrain",
    "/Game/Athena/Maps/Landscape/Athena_Terrain_LS_00",
    "/Game/Athena/Maps/Landscape/Athena_Terrain_LS_01",
    "/Game/Athena/Maps/Landscape/Athena_Terrain_LS_02",
    "/Game/Athena/Maps/Landscape/Athena_Terrain_LS_03",
    "/Game/Athena/Maps/Landscape/Athena_Terrain_LS_04",
    "/Game/Athena/Maps/Landscape/Athena_Terrain_LS_05",
    "/Game/Athena/Maps/POI/Athena_POI_Bridge_001",
    "/Game/Athena/Maps/POI/Athena_POI_Bridge_002",
    "/Game/Athena/Maps/POI/Athena_POI_Bridge_003",
    "/Game/Athena/Maps/POI/Athena_POI_Bridge_004",
    "/Game/Athena/Maps/POI/Athena_POI_Bridge_005",
    "/Game/Athena/Maps/POI/Athena_POI_CommunityPark_001",
    "/Game/Athena/Maps/POI/Athena_POI_ContainerTown",
    "/Game/Athena/Maps/POI/Athena_POI_DurrrBurger_001",
    "/Game/Athena/Maps/POI/Athena_POI_FarmStead",
    "/Game/Athena/Maps/POI/Athena_POI_FarmStead_002",
    "/Game/Athena/Maps/POI/Athena_POI_HedgeMaze",
    "/Game/Athena/Maps/POI/Athena_POI_LakeIsland_001",
    "/Game/Athena/Maps/POI/Athena_POI_Lake_001",
    "/Game/Athena/Maps/POI/Athena_POI_Lobby_001",
    "/Game/Athena/Maps/POI/Athena_POI_Mesa_002",
    "/Game/Athena/Maps/POI/Athena_POI_Mesa_005",
    "/Game/Athena/Maps/POI/Athena_POI_Prison_001",
    "/Game/Athena/Maps/POI/Athena_POI_RVPark_001",
    "/Game/Athena/Maps/POI/Athena_POI_RangerOutpost",
    "/Game/Athena/Maps/POI/Athena_POI_Roadside_001",
    "/Game/Athena/Maps/POI/Athena_POI_StripMall",
    "/Game/Athena/Maps/POI/Athena_POI_Suburban_006",
    "/Game/Athena/Maps/POI/Athena_POI_Suburban_015",
    "/Game/Athena/Maps/POI/Athena_POI_Swamp_001",
    "/Game/Athena/Maps/POI/Athena_POI_ToiletFactory_001",
    "/Game/Athena/Maps/POI/Athena_POI_Tunnel_001",
    "/Game/Athena/Maps/POI/Athena_POI_Warehouses_001",
    "/Game/Athena/Maps/POI/Athena_POI_Warehouses_002",
];

#[derive(Clone, Copy, Debug)]
pub struct Config {
    pub budget: u64,
    pub radius: f32,
}

impl Default for Config {
    fn default() -> Self {
        Config { budget: DEFAULT_BUDGET, radius: DEFAULT_RADIUS }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Kind {
    Level,
    Class,
    Mesh,
    Material,
    Skin,
    Texture,
    /// An animation or the skeleton it is for.
    Anim,
}

impl Kind {
    pub const ALL: [Kind; 7] = [Kind::Level, Kind::Class, Kind::Mesh, Kind::Material, Kind::Skin, Kind::Texture, Kind::Anim];

    pub fn index(self) -> usize {
        Kind::ALL.iter().position(|k| *k == self).unwrap_or(0)
    }

    pub fn needs_body(self) -> bool {
        self != Kind::Material
    }

    pub fn name(self) -> &'static str {
        ["level", "class", "mesh", "material", "skin", "texture", "anim"][self.index()]
    }

    fn bias(self) -> f32 {
        match self {
            Kind::Level => -LEVEL_REACH,
            Kind::Class | Kind::Mesh => 0.0,
            Kind::Material | Kind::Skin => 1_500.0,
            Kind::Texture => 3_000.0,
            Kind::Anim => -LEVEL_REACH,
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Request {
    pub path: String,
    pub kind: Kind,
    pub bulk: bool,
    pub distance: f32,
}

impl Request {
    /// The package to fetch: a tinted texture's key carries its tint after `#`.
    pub fn package(&self) -> &str {
        materials::split_tint(&self.path).0
    }
}

pub enum Job {
    Mesh { id: u32, vertices: Vec<u8>, indices: Vec<u32> },
    /// `look` is how its material draws (`materials::LOOK_*`).
    Texture { id: u32, mips: Vec<(u32, u32, Vec<u8>)>, look: u8 },
    DropMesh(u32),
    DropTexture(u32),
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Draw {
    pub mesh: u32,
    pub first_index: u32,
    pub index_count: u32,
    pub texture: Option<u32>,
    pub first_instance: u32,
    pub instance_count: u32,
}

#[derive(Default)]
pub struct DrawList {
    pub instances: Vec<f32>,
    pub draws: Vec<Draw>,
    pub triangles: u64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Load {
    Idle,
    Busy,
    Ready,
    Missing,
}

#[derive(Clone, Debug)]
struct Section {
    first: [u32; 2],
    count: [u32; 2],
    slot: usize,
    material: Option<String>,
}

struct MeshEntry {
    path: String,
    placements: Vec<Xform>,
    skins: Vec<Option<String>>,
    overrides: Vec<usize>,
    /// Loaded and kept with no placements of its own: a prop the match draws where it wants (the bus, chests, pawns).
    pinned: bool,
    load: Load,
    nearest: f32,
    radius: f32,
    bytes: u64,
    sections: Vec<Section>,
}

struct TextureEntry {
    path: String,
    load: Load,
    bulk: bool,
    bytes: u64,
    nearest: f32,
}

#[derive(Clone, Debug, PartialEq)]
enum Lookup {
    Busy,
    Done(Option<String>),
}

#[derive(Clone, Debug, PartialEq)]
enum MaterialLookup {
    Busy,
    Done(Option<MaterialInfo>),
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Memory {
    pub meshes: u64,
    pub textures: u64,
    pub placements: u64,
    pub extra: u64,
}

impl Memory {
    pub fn total(&self) -> u64 {
        self.meshes + self.textures + self.placements + self.extra
    }
}

pub struct Streamer {
    pub config: Config,
    scene: Scene,
    camera: [f32; 3],
    map_levels: Vec<(String, Load)>,
    levels_busy: HashSet<String>,
    classes_busy: HashSet<String>,
    class_needs: HashMap<String, Vec<[f32; 3]>>,
    meshes: Vec<MeshEntry>,
    mesh_ids: HashMap<String, usize>,
    materials: HashMap<String, MaterialLookup>,
    surfaces: HashMap<String, Option<Surface>>,
    override_sets: Vec<Vec<Option<String>>>,
    override_ids: HashMap<Vec<Option<String>>, usize>,
    skins: HashMap<String, Lookup>,
    textures: Vec<TextureEntry>,
    texture_ids: HashMap<String, usize>,
    jobs: Vec<Job>,
    collision: Rc<RefCell<crate::collide::World>>,
    /// The character's skeleton and clips, fetched once props are pinned.
    anims: Vec<(String, Load)>,
    pub characters: crate::characters::Characters,
    pub extra_bytes: u64,
    pub evictions: u64,
}

pub fn distance(a: [f32; 3], b: [f32; 3]) -> f32 {
    ((a[0] - b[0]).powi(2) + (a[1] - b[1]).powi(2) + (a[2] - b[2]).powi(2)).sqrt()
}

fn origin(x: &Xform) -> [f32; 3] {
    [x[9], x[10], x[11]]
}

fn largest_scale(x: &Xform) -> f32 {
    let len = |i: usize| (x[i] * x[i] + x[i + 1] * x[i + 1] + x[i + 2] * x[i + 2]).sqrt();
    len(0).max(len(3)).max(len(6))
}

fn lower(path: &str) -> String {
    scene::package_of(path).to_ascii_lowercase()
}

pub fn pack_vertices(m: &mesh::Mesh) -> Vec<u8> {
    let count = m.positions.len() / 3;
    let mut out = Vec::with_capacity(count * VERTEX_BYTES);
    for v in 0..count {
        for k in 0..3 {
            out.extend_from_slice(&m.positions[v * 3 + k].to_le_bytes());
        }
        for k in 0..3 {
            let n = m.normals.get(v * 3 + k).copied().unwrap_or(0.0).clamp(-1.0, 1.0);
            out.push((n * 127.0).round() as i8 as u8);
        }
        out.push(0);
        for k in 0..2 {
            out.extend_from_slice(&m.uvs.get(v * 2 + k).copied().unwrap_or(0.0).to_le_bytes());
        }
    }
    out
}

pub fn simplify(positions: &[f32], triangles: &[u32], cell: f32) -> Vec<u32> {
    let cell = cell.max(1.0);
    let mut clusters: HashMap<(i32, i32, i32), u32> = HashMap::new();
    let mut representative = |v: u32| -> u32 {
        let p = &positions[v as usize * 3..v as usize * 3 + 3];
        let key = ((p[0] / cell).floor() as i32, (p[1] / cell).floor() as i32, (p[2] / cell).floor() as i32);
        *clusters.entry(key).or_insert(v)
    };
    let mut out = Vec::with_capacity(triangles.len() / 2);
    let mut seen = HashSet::new();
    for t in triangles.chunks_exact(3) {
        let (a, b, c) = (representative(t[0]), representative(t[1]), representative(t[2]));
        if a == b || b == c || a == c {
            continue;
        }
        let mut key = [a, b, c];
        key.sort_unstable();
        if seen.insert(key) {
            out.extend_from_slice(&[a, b, c]);
        }
    }
    out
}

pub fn mip_chain(width: u32, height: u32, rgba: Vec<u8>) -> Vec<(u32, u32, Vec<u8>)> {
    let mut chain = vec![(width, height, rgba)];
    while let Some((w, h, src)) = chain.last() {
        let (w, h) = (*w, *h);
        if w <= 1 && h <= 1 {
            break;
        }
        let (nw, nh) = ((w / 2).max(1), (h / 2).max(1));
        let mut dst = vec![0u8; (nw * nh * 4) as usize];
        for y in 0..nh {
            for x in 0..nw {
                for c in 0..4 {
                    let mut sum = 0u32;
                    for (dx, dy) in [(0, 0), (1, 0), (0, 1), (1, 1)] {
                        let sx = (x * 2 + dx).min(w - 1);
                        let sy = (y * 2 + dy).min(h - 1);
                        sum += src[((sy * w + sx) * 4 + c) as usize] as u32;
                    }
                    dst[((y * nw + x) * 4 + c) as usize] = (sum / 4) as u8;
                }
            }
        }
        chain.push((nw, nh, dst));
    }
    chain
}

fn skin_texture(pkg: &Package) -> Option<String> {
    let e = pkg.exports.iter().find(|e| pkg.class_name(e) == "BuildingTextureData")?;
    let (props, _) = pkg.properties(pkg.export_bytes(e))?;
    props.get("Diffuse").and_then(Value::reference).filter(|i| *i < 0).map(|i| lower(&pkg.import_path(i)))
}

impl Streamer {
    pub fn new(config: Config) -> Streamer {
        Streamer {
            config,
            scene: Scene::default(),
            camera: [0.0; 3],
            map_levels: MAP_LEVELS.iter().map(|p| (p.to_ascii_lowercase(), Load::Idle)).collect(),
            levels_busy: HashSet::new(),
            classes_busy: HashSet::new(),
            class_needs: HashMap::new(),
            meshes: Vec::new(),
            mesh_ids: HashMap::new(),
            materials: HashMap::new(),
            surfaces: HashMap::new(),
            override_sets: vec![Vec::new()],
            override_ids: HashMap::from([(Vec::new(), 0)]),
            skins: HashMap::new(),
            textures: Vec::new(),
            texture_ids: HashMap::new(),
            jobs: Vec::new(),
            collision: Rc::default(),
            anims: Vec::new(),
            characters: Default::default(),
            extra_bytes: 0,
            evictions: 0,
        }
    }

    /// One more map level to load whole, placed at `at`.
    pub fn add_map_level(&mut self, path: &str, at: crate::scene::Xform) {
        let key = path.to_ascii_lowercase();
        self.scene.set_level_place(&key, at);
        if !self.map_levels.iter().any(|l| l.0 == key) {
            self.map_levels.push((key, Load::Idle));
        }
    }

    pub fn set_map_levels(&mut self, levels: &[&str]) {
        self.map_levels = levels.iter().map(|p| (p.to_ascii_lowercase(), Load::Idle)).collect();
    }

    pub fn memory(&self) -> Memory {
        let ready = |l: Load| l == Load::Ready;
        Memory {
            meshes: self.meshes.iter().filter(|m| ready(m.load)).map(|m| m.bytes).sum(),
            textures: self.textures.iter().filter(|t| ready(t.load)).map(|t| t.bytes).sum(),
            placements: self.meshes.iter().map(|m| m.placements.len() as u64 * PLACEMENT_BYTES).sum(),
            extra: self.extra_bytes,
        }
    }

    pub fn counts(&self) -> [usize; 6] {
        let ready_meshes = self.meshes.iter().filter(|m| m.load == Load::Ready).count();
        let ready_textures = self.textures.iter().filter(|t| t.load == Load::Ready).count();
        let placements = self.meshes.iter().map(|m| m.placements.len()).sum();
        let levels = self.map_levels.iter().filter(|l| l.1 == Load::Ready).count();
        [ready_meshes, self.meshes.len(), ready_textures, self.textures.len(), placements, levels]
    }

    /// What the loaded meshes are solid as, for standing on and bumping into.
    pub fn collision(&self) -> Rc<RefCell<crate::collide::World>> {
        self.collision.clone()
    }

    pub fn take_jobs(&mut self) -> Vec<Job> {
        std::mem::take(&mut self.jobs)
    }

    fn texture_id(&mut self, key: &str) -> usize {
        if let Some(&id) = self.texture_ids.get(key) {
            return id;
        }
        self.textures.push(TextureEntry { path: key.to_string(), load: Load::Idle, bulk: false, bytes: 0, nearest: f32::INFINITY });
        self.texture_ids.insert(key.to_string(), self.textures.len() - 1);
        self.textures.len() - 1
    }

    fn resolved_texture(table: &HashMap<String, Lookup>, key: Option<&String>) -> Option<String> {
        match table.get(key?) {
            Some(Lookup::Done(t)) => t.clone(),
            _ => None,
        }
    }

    fn ready_texture(&self, key: Option<String>) -> Option<u32> {
        let id = *self.texture_ids.get(&key?)?;
        (self.textures[id].load == Load::Ready).then_some(id as u32)
    }

    fn section_material<'a>(&'a self, s: &'a Section, overrides: usize) -> Option<&'a String> {
        self.override_sets.get(overrides).and_then(|set| set.get(s.slot)).and_then(Option::as_ref).or(s.material.as_ref())
    }

    fn surface_texture(&self, material: Option<&String>) -> Option<String> {
        self.surfaces.get(material?)?.as_ref()?.texture()
    }

    fn intern_overrides(&mut self, set: Vec<Option<String>>) -> usize {
        if set.iter().all(Option::is_none) {
            return 0;
        }
        if let Some(&id) = self.override_ids.get(&set) {
            return id;
        }
        self.override_sets.push(set.clone());
        self.override_ids.insert(set, self.override_sets.len() - 1);
        self.override_sets.len() - 1
    }

    fn override_sets_of(m: &MeshEntry) -> Vec<usize> {
        if m.overrides.is_empty() {
            return vec![0];
        }
        let mut sets = m.overrides.clone();
        sets.sort_unstable();
        sets.dedup();
        sets
    }

    /// Resolves every material a ready mesh in range uses; returns the parents still to be read.
    fn resolve_surfaces(&mut self) -> Vec<(String, f32)> {
        let radius = self.config.radius;
        let mut wanted: Vec<(String, f32)> = Vec::new();
        for m in self.meshes.iter().filter(|m| m.load == Load::Ready && m.nearest < radius) {
            let sets = Self::override_sets_of(m);
            for s in &m.sections {
                for &ov in &sets {
                    if let Some(mat) = self.section_material(s, ov) {
                        if !self.surfaces.contains_key(mat) {
                            wanted.push((mat.clone(), m.nearest));
                        }
                    }
                }
            }
        }
        let mut need = Vec::new();
        let mut seen = HashSet::new();
        for (mat, d) in wanted {
            if !seen.insert(mat.clone()) {
                continue;
            }
            let lookup = |p: &str| match self.materials.get(p) {
                Some(MaterialLookup::Done(info)) => Some(info.clone()),
                _ => None,
            };
            match materials::resolve(&mat, lookup) {
                Chain::Ready(surface) => {
                    if let Some(t) = surface.texture() {
                        self.texture_id(&t);
                    }
                    self.surfaces.insert(mat, Some(surface));
                }
                Chain::Need(parent) => {
                    if !self.materials.contains_key(&parent) {
                        need.push((parent, d));
                    }
                }
            }
        }
        need
    }

    fn refresh_distances(&mut self) {
        let camera = self.camera;
        for m in &mut self.meshes {
            if m.pinned {
                m.nearest = 0.0;
                continue;
            }
            m.nearest = m.placements.iter().map(|x| distance(origin(x), camera) - m.radius * largest_scale(x)).fold(f32::INFINITY, f32::min).max(0.0);
        }
        for t in &mut self.textures {
            t.nearest = f32::INFINITY;
        }
        let mut near: Vec<(String, f32)> = Vec::new();
        for m in self.meshes.iter().filter(|m| m.load == Load::Ready) {
            let sets = Self::override_sets_of(m);
            for s in &m.sections {
                for &ov in &sets {
                    if let Some(t) = self.surface_texture(self.section_material(s, ov)) {
                        near.push((t, m.nearest));
                    }
                }
            }
            for skin in m.skins.iter().flatten() {
                if let Some(t) = Self::resolved_texture(&self.skins, Some(skin)) {
                    near.push((t, m.nearest));
                }
            }
        }
        for (key, d) in near {
            let id = self.texture_id(&key);
            let t = &mut self.textures[id];
            t.nearest = t.nearest.min(d);
        }
    }

    fn farthest_ready(&self) -> Option<(bool, usize, f32)> {
        let meshes = self.meshes.iter().enumerate().filter(|(_, m)| m.load == Load::Ready).map(|(i, m)| (true, i, m.nearest));
        let textures = self.textures.iter().enumerate().filter(|(_, t)| t.load == Load::Ready).map(|(i, t)| (false, i, t.nearest));
        meshes.chain(textures).max_by(|a, b| a.2.total_cmp(&b.2))
    }

    fn drop_item(&mut self, is_mesh: bool, id: usize) {
        if is_mesh {
            self.collision.borrow_mut().remove_mesh(id as u32);
            self.meshes[id].load = Load::Idle;
            self.meshes[id].bytes = 0;
            self.jobs.push(Job::DropMesh(id as u32));
        } else {
            self.textures[id].load = Load::Idle;
            self.textures[id].bytes = 0;
            self.jobs.push(Job::DropTexture(id as u32));
        }
        self.evictions += 1;
    }

    fn evict(&mut self) {
        let far = self.config.radius * 1.5;
        let out_of_range: Vec<(bool, usize)> = self
            .meshes
            .iter()
            .enumerate()
            .filter(|(_, m)| m.load == Load::Ready && m.nearest > far)
            .map(|(i, _)| (true, i))
            .chain(self.textures.iter().enumerate().filter(|(_, t)| t.load == Load::Ready && t.nearest > far).map(|(i, _)| (false, i)))
            .collect();
        for (is_mesh, id) in out_of_range {
            self.drop_item(is_mesh, id);
        }
        while self.memory().total() > self.config.budget {
            let Some((is_mesh, id, _)) = self.farthest_ready() else { break };
            self.drop_item(is_mesh, id);
        }
    }

    pub fn plan(&mut self, camera: [f32; 3], max: usize) -> Vec<Request> {
        self.camera = camera;
        let need = self.resolve_surfaces();
        self.refresh_distances();
        self.evict();
        let radius = self.config.radius;
        let pressed = self.memory().total() as f64 > self.config.budget as f64 * BUDGET_PRESSURE;
        let heavy_limit = if pressed { self.farthest_ready().map(|f| f.2).unwrap_or(0.0).min(radius) } else { radius };
        let mut out: Vec<Request> = Vec::new();
        let mut push = |path: &str, kind: Kind, bulk: bool, d: f32| out.push(Request { path: path.to_string(), kind, bulk, distance: d + kind.bias() });
        for (path, load) in &self.map_levels {
            if *load == Load::Idle {
                push(path, Kind::Level, false, -radius);
            }
        }
        for (path, load) in &self.anims {
            if *load == Load::Idle {
                push(path, Kind::Anim, false, -radius);
            }
        }
        for (path, at) in self.scene.pending_levels() {
            if self.levels_busy.contains(&path) {
                continue;
            }
            let d = at.iter().map(|p| distance(*p, camera)).fold(f32::INFINITY, f32::min);
            if d - LEVEL_REACH < radius {
                push(&path, Kind::Level, false, d);
            }
        }
        for (path, at) in &self.class_needs {
            if self.classes_busy.contains(path) {
                continue;
            }
            let d = at.iter().map(|p| distance(*p, camera)).fold(f32::INFINITY, f32::min);
            if d < radius {
                push(path, Kind::Class, false, d);
            }
        }
        for m in &self.meshes {
            if m.load == Load::Idle && m.nearest < heavy_limit {
                push(&m.path, Kind::Mesh, false, m.nearest);
            }
        }
        let mut lookups: Vec<(String, Kind, f32)> = need.into_iter().map(|(p, d)| (p, Kind::Material, d)).collect();
        for m in self.meshes.iter().filter(|m| m.load == Load::Ready && m.nearest < radius) {
            for skin in m.skins.iter().flatten() {
                if !self.skins.contains_key(skin) {
                    lookups.push((skin.clone(), Kind::Skin, m.nearest));
                }
            }
        }
        let mut seen = HashSet::new();
        for (path, kind, d) in lookups {
            if seen.insert(path.clone()) {
                push(&path, kind, false, d);
            }
        }
        for t in &self.textures {
            if t.load == Load::Idle && t.nearest < heavy_limit {
                push(&t.path, Kind::Texture, t.bulk, t.nearest);
            }
        }
        out.sort_by(|a, b| a.distance.total_cmp(&b.distance));
        let out = self.share_slots(out, max);
        for r in &out {
            self.mark_busy(r);
        }
        out
    }

    fn is_scene(kind: Kind) -> bool {
        matches!(kind, Kind::Level | Kind::Class)
    }

    fn busy_counts(&self) -> (usize, usize) {
        let scene = self.map_levels.iter().filter(|l| l.1 == Load::Busy).count() + self.levels_busy.len() + self.classes_busy.len();
        let lookups = self.materials.values().filter(|l| **l == MaterialLookup::Busy).count() + self.skins.values().filter(|l| **l == Lookup::Busy).count();
        let assets = self.meshes.iter().filter(|m| m.load == Load::Busy).count() + self.textures.iter().filter(|t| t.load == Load::Busy).count() + lookups;
        (scene, assets)
    }

    fn share_slots(&self, sorted: Vec<Request>, max: usize) -> Vec<Request> {
        let (mut scene_busy, mut asset_busy) = self.busy_counts();
        let (scene, assets): (Vec<Request>, Vec<Request>) = sorted.into_iter().partition(|r| Self::is_scene(r.kind));
        let mut scene = scene.into_iter().peekable();
        let mut assets = assets.into_iter().peekable();
        let mut out = Vec::new();
        while out.len() < max {
            let take_asset = match (scene.peek(), assets.peek()) {
                (None, None) => break,
                (None, Some(_)) => true,
                (Some(_), None) => false,
                (Some(_), Some(_)) => asset_busy <= scene_busy,
            };
            if take_asset {
                out.extend(assets.next());
                asset_busy += 1;
            } else {
                out.extend(scene.next());
                scene_busy += 1;
            }
        }
        out
    }

    fn mark_busy(&mut self, r: &Request) {
        match r.kind {
            Kind::Level => {
                if let Some(l) = self.map_levels.iter_mut().find(|l| l.0 == r.path) {
                    l.1 = Load::Busy;
                } else {
                    self.levels_busy.insert(r.path.clone());
                }
            }
            Kind::Class => {
                self.classes_busy.insert(r.path.clone());
            }
            Kind::Mesh => {
                if let Some(&id) = self.mesh_ids.get(&r.path) {
                    self.meshes[id].load = Load::Busy;
                }
            }
            Kind::Material => {
                self.materials.insert(r.path.clone(), MaterialLookup::Busy);
            }
            Kind::Skin => {
                self.skins.insert(r.path.clone(), Lookup::Busy);
            }
            Kind::Texture => {
                if let Some(&id) = self.texture_ids.get(&r.path) {
                    self.textures[id].load = Load::Busy;
                }
            }
            Kind::Anim => {
                if let Some(a) = self.anims.iter_mut().find(|a| a.0 == r.path) {
                    a.1 = Load::Busy;
                }
            }
        }
    }

    pub fn failed(&mut self, r: &Request) {
        self.add(r, None);
    }

    pub fn add(&mut self, r: &Request, pkg: Option<&Package>) {
        match r.kind {
            Kind::Level => {
                if let Some(l) = self.map_levels.iter_mut().find(|l| l.0 == r.path) {
                    l.1 = Load::Ready;
                    if let Some(pkg) = pkg {
                        self.scene.add_map_level(&r.path, pkg);
                    }
                } else {
                    self.levels_busy.remove(&r.path);
                    self.scene.add_package(&r.path, pkg);
                }
                self.absorb();
            }
            Kind::Class => {
                self.classes_busy.remove(&r.path);
                self.scene.add_package(&r.path, pkg);
                self.absorb();
            }
            Kind::Mesh => self.add_mesh(&r.path, pkg),
            Kind::Material => {
                self.materials.insert(r.path.clone(), MaterialLookup::Done(pkg.and_then(materials::read)));
            }
            Kind::Skin => {
                let t = pkg.and_then(skin_texture);
                if let Some(t) = &t {
                    self.texture_id(t);
                }
                self.skins.insert(r.path.clone(), Lookup::Done(t));
            }
            Kind::Texture => self.add_texture(&r.path, r.bulk, pkg),
            Kind::Anim => {
                if let Some(a) = self.anims.iter_mut().find(|a| a.0 == r.path) {
                    a.1 = if pkg.is_some() { Load::Ready } else { Load::Missing };
                }
                self.characters.absorb(&r.path, pkg);
                self.build_characters();
            }
        }
        self.evict();
    }

    fn absorb(&mut self) {
        let (done, need) = self.scene.take_resolved();
        for r in done {
            let overrides = self.intern_overrides(r.materials);
            let id = match self.mesh_ids.get(&r.mesh) {
                Some(&id) => id,
                None => {
                    self.meshes.push(MeshEntry {
                        path: r.mesh.clone(),
                        placements: Vec::new(),
                        skins: Vec::new(),
                        overrides: Vec::new(),
                        pinned: false,
                        load: Load::Idle,
                        nearest: f32::INFINITY,
                        radius: 0.0,
                        bytes: 0,
                        sections: Vec::new(),
                    });
                    self.mesh_ids.insert(r.mesh.clone(), self.meshes.len() - 1);
                    self.meshes.len() - 1
                }
            };
            if self.meshes[id].load == Load::Ready {
                self.collision.borrow_mut().add_placement(id as u32, &r.at);
            }
            let m = &mut self.meshes[id];
            m.placements.push(r.at);
            m.skins.push(r.skin);
            m.overrides.push(overrides);
            m.nearest = m.nearest.min(distance(origin(&r.at), self.camera));
        }
        self.class_needs.clear();
        for (pkg, at) in need {
            self.class_needs.entry(pkg).or_default().push(at);
        }
    }

    fn add_mesh(&mut self, path: &str, pkg: Option<&Package>) {
        let Some(&id) = self.mesh_ids.get(path) else { return };
        let character = [crate::bridge::BODY, crate::bridge::HEAD].contains(&path);
        let m = pkg.and_then(|p| {
            mesh::read(p).or_else(|| {
                let skel = crate::skeletal::read(p)?;
                let plain = skel.as_static(skel.positions.clone(), skel.normals.clone());
                if character {
                    if path == crate::bridge::BODY {
                        self.characters.body = Some(skel);
                    } else {
                        self.characters.head = Some(skel);
                    }
                }
                Some(plain)
            })
        });
        let Some(m) = m else {
            self.meshes[id].load = Load::Missing;
            return;
        };
        self.ingest(id, path, m);
        if character {
            self.build_characters();
        }
    }

    /// Bakes the character's poses once the meshes, the skeleton and every clip are in.
    fn build_characters(&mut self) {
        if !self.characters.ready() {
            return;
        }
        for (key, mesh) in self.characters.build() {
            let id = self.meshes.len();
            self.meshes.push(MeshEntry { path: key.clone(), placements: Vec::new(), skins: Vec::new(), overrides: Vec::new(), pinned: true, load: Load::Idle, nearest: 0.0, radius: 0.0, bytes: 0, sections: Vec::new() });
            self.mesh_ids.insert(key.clone(), id);
            self.ingest(id, &key, mesh);
        }
    }

    /// Whether the character's baked poses are ready to draw.
    pub fn has_poses(&self) -> bool {
        self.characters.built && self.mesh_ids.contains_key(&crate::characters::key(crate::characters::IDLE, 0, "body"))
    }

    fn ingest(&mut self, id: usize, path: &str, m: mesh::Mesh) {
        let radius = m.positions.chunks(3).map(|p| (p[0] * p[0] + p[1] * p[1] + p[2] * p[2]).sqrt()).fold(0.0f32, f32::max).max(MIN_RADIUS);
        let mut indices = m.indices.clone();
        let mut sections = Vec::new();
        for s in &m.sections {
            let first = s.first_index as usize;
            let count = (s.triangles * 3) as usize;
            let Some(tris) = m.indices.get(first..first + count) else { continue };
            let reduced = simplify(&m.positions, tris, radius / 16.0);
            let (lod1_first, lod1_count) = if reduced.len() * 10 < count * 7 {
                let at = indices.len() as u32;
                indices.extend_from_slice(&reduced);
                (at, reduced.len() as u32)
            } else {
                (first as u32, count as u32)
            };
            let material = m.material_paths.get(s.material.max(0) as usize).or(m.material_paths.first()).map(|p| lower(p));
            sections.push(Section { first: [first as u32, lod1_first], count: [count as u32, lod1_count], slot: s.material.max(0) as usize, material });
        }
        let vertices = pack_vertices(&m);
        let mut solid_bytes = 0;
        if !self.meshes[id].pinned && crate::collide::collides(path) {
            if let Some(shape) = crate::collide::Shape::new(&m.positions, &m.indices) {
                solid_bytes = shape.bytes();
                self.collision.borrow_mut().add_mesh(id as u32, shape, &self.meshes[id].placements);
            }
        }
        let entry = &mut self.meshes[id];
        entry.radius = radius;
        entry.bytes = vertices.len() as u64 + indices.len() as u64 * 4 + solid_bytes;
        entry.sections = sections;
        entry.load = Load::Ready;
        self.jobs.push(Job::Mesh { id: id as u32, vertices, indices });
    }

    fn add_texture(&mut self, path: &str, bulk: bool, pkg: Option<&Package>) {
        let Some(&id) = self.texture_ids.get(path) else { return };
        let made = match materials::split_tint(path) {
            (materials::WATER_TEXTURE, _) => Some(materials::water_texture()),
            (materials::GLOW_TEXTURE, tint) => Some(materials::glow_texture(tint.unwrap_or([255, 200, 120]))),
            _ => None,
        };
        let generated = made.is_some();
        match made.or_else(|| pkg.and_then(|p| scene::decode_texture_max(p, TEXTURE_SIDE))) {
            Some((w, h, mut rgba)) => {
                if let (false, (_, Some(tint))) = (generated, materials::split_tint(path)) {
                    materials::apply_tint(&mut rgba, tint);
                }
                let mips = mip_chain(w, h, rgba);
                let t = &mut self.textures[id];
                t.bytes = mips.iter().map(|m| m.2.len() as u64).sum();
                t.load = Load::Ready;
                self.jobs.push(Job::Texture { id: id as u32, mips, look: materials::split_look(path).1 });
            }
            None if !bulk && pkg.is_some() => {
                let t = &mut self.textures[id];
                t.bulk = true;
                t.load = Load::Idle;
            }
            None => self.textures[id].load = Load::Missing,
        }
    }

    /// Debugging: every mesh whose path holds `filter`, with its load state, placements, distance, and each section's
    /// texture key and whether that texture is ready.
    pub fn mesh_report(&self, filter: &str) -> Vec<String> {
        self.meshes
            .iter()
            .filter(|m| m.path.contains(filter))
            .map(|m| {
                let mut textures: Vec<String> = Vec::new();
                for ov in Self::override_sets_of(m) {
                    for s in &m.sections {
                        let material = self.section_material(s, ov).cloned().unwrap_or_default();
                        let shown = match self.surfaces.get(&material) {
                            None => format!("{material} unresolved ({:?})", self.materials.get(&material).map(|l| matches!(l, MaterialLookup::Busy))),
                            Some(None) => format!("{material} has no surface"),
                            Some(Some(surface)) => match surface.texture() {
                                None => format!("{material} has no diffuse"),
                                Some(key) => {
                                    let ready = self.texture_ids.get(&key).map(|&id| format!("{:?}", self.textures[id].load)).unwrap_or_else(|| "-".into());
                                    format!("{key} [{ready}]")
                                }
                            },
                        };
                        textures.push(shown);
                    }
                }
                format!("{:?} {} placed {} at {:.0}: {}", m.load, m.path, m.placements.len(), m.nearest, textures.join(", "))
            })
            .collect()
    }

    /// The placed meshes whose bounds reach `at`, biggest first: what surrounds a spot (for finding a misplaced level).
    pub fn around(&self, at: [f32; 3], limit: usize) -> Vec<(String, f32, [f32; 3], f32)> {
        let mut out: Vec<(String, f32, [f32; 3], f32)> = Vec::new();
        for m in self.meshes.iter().filter(|m| m.radius > 0.0) {
            for x in &m.placements {
                let r = m.radius * largest_scale(x);
                if distance(origin(x), at) <= r {
                    out.push((m.path.clone(), r, origin(x), largest_scale(x)));
                }
            }
        }
        out.sort_by(|a, b| b.1.total_cmp(&a.1));
        out.truncate(limit);
        out
    }

    /// Loads `path` (a mesh package, lowercase) and keeps it for `prop_draws`. Pinning the character's body also
    /// fetches its skeleton and clips, to animate it.
    pub fn pin(&mut self, path: &str) {
        let key = path.to_ascii_lowercase();
        if key == crate::bridge::BODY && self.anims.is_empty() {
            self.anims = crate::characters::Characters::wanted().into_iter().map(|p| (p.to_string(), Load::Idle)).collect();
        }
        let id = match self.mesh_ids.get(&key) {
            Some(&id) => id,
            None => {
                self.meshes.push(MeshEntry { path: key.clone(), placements: Vec::new(), skins: Vec::new(), overrides: Vec::new(), pinned: true, load: Load::Idle, nearest: 0.0, radius: 0.0, bytes: 0, sections: Vec::new() });
                self.mesh_ids.insert(key, self.meshes.len() - 1);
                return;
            }
        };
        self.meshes[id].pinned = true;
    }

    /// The draws of pinned mesh `path` over `instance_count` instances from `first_instance`, once it has loaded.
    /// Sections whose material is an invisible placeholder are left out.
    pub fn prop_draws(&self, path: &str, first_instance: u32, instance_count: u32) -> Option<Vec<Draw>> {
        let id = *self.mesh_ids.get(path)?;
        let m = &self.meshes[id];
        if m.load != Load::Ready {
            return None;
        }
        Some(
            m.sections
                .iter()
                .filter(|s| !s.material.as_deref().is_some_and(|p| p.contains("invisible")))
                .map(|s| Draw { mesh: id as u32, first_index: s.first[0], index_count: s.count[0], texture: self.ready_texture(self.surface_texture(self.section_material(s, 0))), first_instance, instance_count })
                .collect(),
        )
    }

    pub fn draw_list(&self, camera: [f32; 3], forward: [f32; 3]) -> DrawList {
        let mut list = DrawList::default();
        let far = self.config.radius * 1.5;
        for (id, m) in self.meshes.iter().enumerate().filter(|(_, m)| m.load == Load::Ready) {
            let mut buckets: HashMap<(usize, Option<u32>, usize), Vec<f32>> = HashMap::new();
            for ((x, skin), &ov) in m.placements.iter().zip(&m.skins).zip(&m.overrides) {
                let r = m.radius * largest_scale(x);
                let p = origin(x);
                let d = distance(p, camera);
                let ahead = (p[0] - camera[0]) * forward[0] + (p[1] - camera[1]) * forward[1] + (p[2] - camera[2]) * forward[2];
                if ahead < -r || d - r > far || r < d * CULL_RATIO {
                    continue;
                }
                let lod = usize::from(r < d * LOD1_RATIO);
                let skin = self.ready_texture(Self::resolved_texture(&self.skins, skin.as_ref()));
                let b = buckets.entry((lod, skin, ov)).or_default();
                b.extend_from_slice(x);
                b.extend_from_slice(&[1.0, 1.0, 1.0, 1.0]);
            }
            let mut keys: Vec<(usize, Option<u32>, usize)> = buckets.keys().copied().collect();
            keys.sort();
            for key in keys {
                let data = &buckets[&key];
                let first_instance = (list.instances.len() / INSTANCE_FLOATS) as u32;
                let instance_count = (data.len() / INSTANCE_FLOATS) as u32;
                list.instances.extend_from_slice(data);
                for s in &m.sections {
                    let wanted = self.surface_texture(self.section_material(s, key.2));
                    // A texture the paks do not have (engine content, say) leaves its section out rather than white.
                    if key.1.is_none() && wanted.as_ref().and_then(|k| self.texture_ids.get(k)).is_some_and(|&t| self.textures[t].load == Load::Missing) {
                        continue;
                    }
                    let texture = key.1.or_else(|| self.ready_texture(wanted));
                    let count = s.count[key.0];
                    list.triangles += count as u64 / 3 * instance_count as u64;
                    list.draws.push(Draw { mesh: id as u32, first_index: s.first[key.0], index_count: count, texture, first_instance, instance_count });
                }
            }
        }
        list
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_map_levels_are_the_always_loaded_list_without_audio() {
        let path = concat!(env!("CARGO_MANIFEST_DIR"), "/../data/map-actors-1.8.1.json");
        let Ok(text) = std::fs::read_to_string(path) else { return };
        let doc: serde_json::Value = serde_json::from_str(&text).unwrap();
        let listed: Vec<&str> = doc["always_loaded"].as_array().unwrap().iter().filter_map(|v| v.as_str()).filter(|p| !p.contains("/Audio/")).collect();
        assert_eq!(listed, MAP_LEVELS.to_vec());
    }

    #[test]
    fn clustering_keeps_a_coarse_shape_and_drops_tiny_triangles() {
        let mut positions = Vec::new();
        let mut triangles = Vec::new();
        for y in 0..20 {
            for x in 0..20 {
                positions.extend_from_slice(&[x as f32 * 10.0, y as f32 * 10.0, 0.0]);
            }
        }
        for y in 0..19u32 {
            for x in 0..19u32 {
                let a = y * 20 + x;
                triangles.extend_from_slice(&[a, a + 1, a + 20, a + 1, a + 21, a + 20]);
            }
        }
        let reduced = simplify(&positions, &triangles, 50.0);
        assert!(!reduced.is_empty());
        assert!(reduced.len() * 4 < triangles.len());
        assert!(reduced.iter().all(|&i| (i as usize) < positions.len() / 3));
        assert_eq!(simplify(&positions, &triangles, 1.0).len(), triangles.len());
    }

    #[test]
    fn a_mip_chain_halves_down_to_one_pixel_and_averages() {
        let rgba: Vec<u8> = (0..4 * 4).flat_map(|i| [if i % 2 == 0 { 0 } else { 200 }, 10, 20, 255]).collect();
        let chain = mip_chain(4, 4, rgba);
        assert_eq!(chain.iter().map(|m| (m.0, m.1)).collect::<Vec<_>>(), vec![(4, 4), (2, 2), (1, 1)]);
        assert_eq!(&chain[1].2[..4], &[100, 10, 20, 255]);
        assert_eq!(chain[2].2.len(), 4);
    }

    #[test]
    fn map_levels_come_first_and_requests_are_marked_busy() {
        let mut s = Streamer::new(Config::default());
        s.set_map_levels(&["/Game/A", "/Game/B"]);
        let first = s.plan([0.0; 3], 1);
        assert_eq!(first.len(), 1);
        assert_eq!(first[0].kind, Kind::Level);
        let second = s.plan([0.0; 3], 8);
        assert_eq!(second.len(), 1);
        assert_ne!(second[0].path, first[0].path);
        assert!(s.plan([0.0; 3], 8).is_empty());
        s.failed(&first[0]);
        s.failed(&second[0]);
        assert_eq!(s.counts()[5], 2);
        assert!(s.plan([0.0; 3], 8).is_empty());
    }

    #[test]
    fn pending_levels_do_not_starve_meshes() {
        let mut s = Streamer::new(Config::default());
        s.set_map_levels(&["/Game/A", "/Game/B", "/Game/C", "/Game/D"]);
        let mesh = placed_mesh(&mut s, "/game/near", [100.0, 0.0, 0.0], 1_000);
        s.meshes[mesh].load = Load::Idle;
        let first = s.plan([0.0; 3], 2);
        assert_eq!(first.iter().filter(|r| r.kind == Kind::Level).count(), 1);
        assert_eq!(first.iter().filter(|r| r.kind == Kind::Mesh).count(), 1);
        assert_eq!(s.meshes[mesh].load, Load::Busy);
        let rest = s.plan([0.0; 3], 8);
        assert_eq!(rest.len(), 3);
        assert!(rest.iter().all(|r| r.kind == Kind::Level));
    }

    fn placed_mesh(s: &mut Streamer, path: &str, at: [f32; 3], bytes: u64) -> usize {
        let mut x = scene::IDENTITY;
        x[9..12].copy_from_slice(&at);
        s.meshes.push(MeshEntry {
            path: path.to_string(),
            placements: vec![x],
            skins: vec![None],
            overrides: vec![0],
            pinned: false,
            load: Load::Ready,
            nearest: 0.0,
            radius: 100.0,
            bytes,
            sections: vec![Section { first: [0, 0], count: [3, 3], slot: 0, material: None }],
        });
        s.mesh_ids.insert(path.to_string(), s.meshes.len() - 1);
        s.meshes.len() - 1
    }

    #[test]
    fn over_budget_the_farthest_meshes_go_first_and_out_of_range_ones_always_go() {
        let mut s = Streamer::new(Config { budget: 2_500, radius: 10_000.0 });
        s.set_map_levels(&[]);
        let near = placed_mesh(&mut s, "/game/near", [100.0, 0.0, 0.0], 1_000);
        let mid = placed_mesh(&mut s, "/game/mid", [5_000.0, 0.0, 0.0], 1_000);
        let far = placed_mesh(&mut s, "/game/far", [9_000.0, 0.0, 0.0], 1_000);
        let gone = placed_mesh(&mut s, "/game/gone", [90_000.0, 0.0, 0.0], 10);
        s.plan([0.0; 3], 8);
        assert_eq!(s.meshes[gone].load, Load::Idle);
        assert_eq!(s.meshes[far].load, Load::Idle);
        assert_eq!(s.meshes[mid].load, Load::Ready);
        assert_eq!(s.meshes[near].load, Load::Ready);
        assert!(s.memory().total() <= 2_500);
        let jobs = s.take_jobs();
        assert!(jobs.iter().any(|j| matches!(j, Job::DropMesh(id) if *id as usize == far)));
        assert!(s.plan([0.0; 3], 8).iter().all(|r| r.path != "/game/far"));
    }

    #[test]
    fn a_pinned_prop_loads_with_no_placements_stays_and_draws_where_asked() {
        let mut s = Streamer::new(Config { budget: 100, radius: 10_000.0 });
        s.set_map_levels(&[]);
        s.pin("/Game/Athena/Aircraft/Meshes/Vehicle_Athena_Bus");
        let wanted = s.plan([90_000.0, 0.0, 0.0], 8);
        assert_eq!(wanted.len(), 1);
        assert_eq!((wanted[0].kind, wanted[0].path.as_str()), (Kind::Mesh, "/game/athena/aircraft/meshes/vehicle_athena_bus"));
        assert!(s.prop_draws("/game/athena/aircraft/meshes/vehicle_athena_bus", 0, 1).is_none(), "nothing to draw before it loads");
        let id = s.mesh_ids["/game/athena/aircraft/meshes/vehicle_athena_bus"];
        s.meshes[id].load = Load::Ready;
        s.meshes[id].bytes = 10;
        s.meshes[id].sections = vec![Section { first: [0, 0], count: [6, 6], slot: 0, material: None }, Section { first: [6, 6], count: [3, 3], slot: 1, material: Some("/game/athena/m_athena_invisiblegrenades".into()) }];
        s.plan([90_000.0, 0.0, 0.0], 8);
        assert_eq!(s.meshes[id].load, Load::Ready, "never evicted for being far away");
        let draws = s.prop_draws("/game/athena/aircraft/meshes/vehicle_athena_bus", 4, 2).unwrap();
        assert_eq!(draws.len(), 1, "the invisible slot is left out");
        assert_eq!((draws[0].first_instance, draws[0].instance_count, draws[0].index_count), (4, 2, 6));
        assert!(s.draw_list([0.0; 3], [1.0, 0.0, 0.0]).draws.is_empty(), "a prop has no placements of its own");
    }

    #[test]
    fn the_draw_list_culls_behind_and_far_and_picks_the_coarse_lod_at_range() {
        let mut s = Streamer::new(Config { budget: u64::MAX, radius: 100_000.0 });
        s.set_map_levels(&[]);
        let m = placed_mesh(&mut s, "/game/rock", [1_000.0, 0.0, 0.0], 10);
        s.meshes[m].sections[0] = Section { first: [0, 30], count: [30, 6], slot: 0, material: None };
        for at in [[-5_000.0, 0.0, 0.0], [20_000.0, 0.0, 0.0], [90_000.0, 0.0, 0.0]] {
            let mut x = scene::IDENTITY;
            x[9..12].copy_from_slice(&at);
            s.meshes[m].placements.push(x);
            s.meshes[m].skins.push(None);
            s.meshes[m].overrides.push(0);
        }
        let list = s.draw_list([0.0; 3], [1.0, 0.0, 0.0]);
        assert_eq!(list.instances.len(), 2 * INSTANCE_FLOATS);
        let near = list.draws.iter().find(|d| d.first_index == 0).unwrap();
        let coarse = list.draws.iter().find(|d| d.first_index == 30).unwrap();
        assert_eq!((near.instance_count, near.index_count), (1, 30));
        assert_eq!((coarse.instance_count, coarse.index_count), (1, 6));
        assert_eq!(list.triangles, 12);
    }
}
