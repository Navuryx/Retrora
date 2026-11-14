//! Rigging the Model Maker's shapes to the game's player skeleton, read from the player's own 1.8.1 (never shipped): each shape
//! follows one bone (its own choice, or the nearest), so the model moves with the game's animations. Also the preview's poses,
//! a body fitted to the real skeleton, and the skin a rigged glTF carries.

use crate::modeler::{Kind, Mesh, Shape};
use crate::paks::Paks;
use retrora_web::pose::{self, Joint, Quat, V3};

/// The bones a shape can follow: the body's, without fingers, twist, IK, ragdoll and gadget bones.
pub const MAIN_BONES: [&str; 27] = [
    "pelvis", "spine_01", "spine_02", "spine_03", "spine_04", "spine_05", "neck_01", "neck_02", "head",
    "clavicle_r", "upperarm_r", "lowerarm_r", "hand_r", "thigh_r", "calf_r", "foot_r", "ball_r",
    "clavicle_l", "upperarm_l", "lowerarm_l", "hand_l", "thigh_l", "calf_l", "foot_l", "ball_l",
    "weapon_r", "weapon_l",
];

/// Poses for the preview: the game's own animations (the browser game plays the same ones).
pub const POSES: [(&str, &str); 9] = [
    ("Idle", "/game/animation/game/mainplayer/poses/medium/male/m_nowep_relaxed"),
    ("Lobby", "/game/animation/game/mainplayer/menu/old/commando_male_idle"),
    ("Jog", "/game/animation/game/mainplayer/locomotion/medium/male/jog/noweapon/m_jog_nowep_n_core"),
    ("Crouch", "/game/animation/game/mainplayer/poses/medium/male/crouch_nowep_cmm"),
    ("Dance Moves", "/game/animation/game/mainplayer/emotes/dancemoves"),
    ("Ride the Pony", "/game/animation/game/mainplayer/emotes/emote_dance_ridethepony"),
    ("Skydive", "/game/animation/game/mainplayer/parachute/medium/female/skydive_dive"),
    ("Glide", "/game/animation/game/mainplayer/parachute/medium/male/skydive_hangglider_glide"),
    ("Pickaxe swing", "/game/animation/game/mainplayer/combat/melee/twohanded/widegrip/upperbody/twohanded_loop_swing1"),
];

/// The skeleton's space is (left, forward, up); the Model Maker's is (forward, right, up). A turn, not a mirror.
pub fn to_skel(m: V3) -> V3 {
    [-m[1], m[0], m[2]]
}

pub fn to_model(s: V3) -> V3 {
    [s[1], -s[0], s[2]]
}

/// The other side's bone (`upperarm_r` and `upperarm_l`); a middle bone is its own.
pub fn mirror_name(name: &str) -> String {
    let lower = name.to_ascii_lowercase();
    if let Some(stem) = lower.strip_suffix("_r") {
        format!("{stem}_l")
    } else if let Some(stem) = lower.strip_suffix("_l") {
        format!("{stem}_r")
    } else {
        lower
    }
}

#[derive(Clone)]
pub struct Skeleton {
    pub names: Vec<String>,
    pub parents: Vec<i32>,
    /// Each bone under its parent, and in the skeleton's space, at rest.
    pub local: Vec<Joint>,
    pub rest: Vec<Joint>,
    /// The game's bones, for sampling its animations (empty in tests).
    bones: Vec<retrora_web::skeletal::Bone>,
    /// The main bones' indices.
    main: Vec<usize>,
    /// The skeleton's sockets by name: the bone each hangs from and its place on it (`righthand` holds the pickaxe).
    pub sockets: std::collections::HashMap<String, (String, Joint)>,
}

impl Skeleton {
    pub fn new(names: Vec<String>, parents: Vec<i32>, local: Vec<Joint>) -> Skeleton {
        let mut rest: Vec<Joint> = Vec::with_capacity(local.len());
        for (i, l) in local.iter().enumerate() {
            let joint = match usize::try_from(parents[i]).ok().filter(|&p| p < i) {
                Some(p) => pose::compose(rest[p], *l),
                None => *l,
            };
            rest.push(joint);
        }
        let mut main: Vec<usize> = Vec::new();
        for name in MAIN_BONES {
            if let Some(i) = names.iter().position(|n| n.eq_ignore_ascii_case(name)) {
                if !main.contains(&i) {
                    main.push(i);
                }
            }
        }
        Skeleton { names, parents, local, rest, bones: Vec::new(), main, sockets: Default::default() }
    }

    /// The player skeleton from the build's paks (`retrora_web::characters::SKELETON`).
    pub fn read(paks: &Paks) -> Option<Skeleton> {
        let package = paks.package(retrora_web::characters::SKELETON)?;
        let bones = retrora_web::skeletal::skeleton_bones(&package)?;
        let names = bones.iter().map(|b| b.name.clone()).collect();
        let parents = bones.iter().map(|b| b.parent).collect();
        let local = bones.iter().map(|b| Joint { rotation: b.rotation, translation: b.translation }).collect();
        let mut skeleton = Skeleton::new(names, parents, local);
        skeleton.bones = bones;
        skeleton.sockets = pose::sockets(&package);
        (skeleton.main.len() > 10).then_some(skeleton)
    }

    pub fn index(&self, name: &str) -> Option<usize> {
        self.names.iter().position(|n| n.eq_ignore_ascii_case(name))
    }

    /// The main bones' indices, in `MAIN_BONES` order.
    pub fn main(&self) -> &[usize] {
        &self.main
    }

    /// A bone's place at rest, in the Model Maker's space.
    pub fn at(&self, name: &str) -> Option<V3> {
        self.index(name).map(|i| to_model(self.rest[i].translation))
    }

    /// The main bone nearest a point (Model Maker space): nearest to the line from the bone to any main bone under it.
    pub fn nearest(&self, point: V3) -> usize {
        self.nearest_of(point, true)
    }

    /// `nearest`, with or without the weapon bones (a sword may follow `weapon_r`; a hand's own skin never does).
    fn nearest_of(&self, point: V3, weapons: bool) -> usize {
        let p = to_skel(point);
        let mut best = (f32::MAX, self.main.first().copied().unwrap_or(0));
        for &b in &self.main {
            if !weapons && self.names[b].to_ascii_lowercase().starts_with("weapon") {
                continue;
            }
            let a = self.rest[b].translation;
            let mut d = distance(p, a, a);
            for &c in &self.main {
                if self.parents[c] == b as i32 {
                    d = d.min(distance(p, a, self.rest[c].translation));
                }
            }
            // A tie (a point past a bone's end) goes to the bone further down the chain: a hat follows the head, not the neck.
            if d <= best.0 + 1e-3 {
                best = (d.min(best.0), b);
            }
        }
        best.1
    }

    /// A pose from one of the game's animations at `t` seconds: every bone in the skeleton's space.
    pub fn pose(&self, anim: &retrora_web::anim::Anim, t: f32) -> Vec<Joint> {
        if self.bones.is_empty() || anim.additive {
            return self.rest.clone();
        }
        let sampled = pose::sample(anim, &self.bones, t);
        pose::component(&self.bones, &sampled)
    }
}

/// From `p` to the segment a..b.
fn distance(p: V3, a: V3, b: V3) -> f32 {
    let ab = [b[0] - a[0], b[1] - a[1], b[2] - a[2]];
    let ap = [p[0] - a[0], p[1] - a[1], p[2] - a[2]];
    let len = ab[0] * ab[0] + ab[1] * ab[1] + ab[2] * ab[2];
    let t = if len < 1e-9 { 0.0 } else { ((ap[0] * ab[0] + ap[1] * ab[1] + ap[2] * ab[2]) / len).clamp(0.0, 1.0) };
    let q = [a[0] + ab[0] * t - p[0], a[1] + ab[1] * t - p[1], a[2] + ab[2] * t - p[2]];
    (q[0] * q[0] + q[1] * q[1] + q[2] * q[2]).sqrt()
}

/// The bone a shape follows (its own choice, else the nearest), and the bone its mirror image follows.
pub fn bones_of(skeleton: &Skeleton, shape: &Shape) -> (usize, usize) {
    let chosen = |name: &str| skeleton.index(name);
    let own = shape.bone.as_deref().and_then(chosen).unwrap_or_else(|| skeleton.nearest(shape.position));
    let mirror_point = [shape.position[0], -shape.position[1], shape.position[2]];
    let other = shape.bone.as_deref().and_then(|b| chosen(&mirror_name(b))).unwrap_or_else(|| skeleton.nearest(mirror_point));
    (own, other)
}

/// Up to four bones a vertex follows, and how much of each (they add up to 1).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Influence {
    pub bones: [u16; 4],
    pub weights: [f32; 4],
}

impl Influence {
    fn one(bone: usize) -> Influence {
        Influence { bones: [bone as u16, 0, 0, 0], weights: [1.0, 0.0, 0.0, 0.0] }
    }
}

/// How far from a joint a vertex still shares its weight with the next bone, at most (a cape does not follow a knee 40 cm away).
const SMOOTH_REACH: f32 = 25.0;

fn smoothstep(x: f32) -> f32 {
    let x = x.clamp(0.0, 1.0);
    x * x * (3.0 - 2.0 * x)
}

impl Skeleton {
    /// The nearest main bone above `b` (gadget bones such as `weapon_r` neither bend nor are bent).
    fn main_parent(&self, b: usize) -> Option<usize> {
        let mut at = self.parents[b];
        while at >= 0 {
            let p = at as usize;
            if self.main.contains(&p) && !self.names[p].to_ascii_lowercase().starts_with("weapon") {
                return Some(p);
            }
            at = self.parents[p];
        }
        None
    }

    fn main_children(&self, b: usize) -> impl Iterator<Item = usize> + '_ {
        self.main.iter().copied().filter(move |&c| !self.names[c].to_ascii_lowercase().starts_with("weapon") && self.main_parent(c) == Some(b))
    }

    /// The bones a point on bone `b` follows. Within `radius` of the joint where `b` starts, it shares with the bone above; within
    /// `radius` of the joint where the nearest bone below starts, with that one. Right at a joint it is half and half, so the two
    /// shapes that meet there bend together instead of opening a gap.
    pub fn influence(&self, b: usize, point: V3, radius: f32) -> Influence {
        if radius <= 0.0 || self.names[b].to_ascii_lowercase().starts_with("weapon") {
            return Influence::one(b);
        }
        let v = to_skel(point);
        let at = |i: usize| self.rest[i].translation;
        let sub = |a: V3, b: V3| [a[0] - b[0], a[1] - b[1], a[2] - b[2]];
        let dot = |a: V3, b: V3| a[0] * b[0] + a[1] * b[1] + a[2] * b[2];
        let unit = |a: V3| {
            let l = dot(a, a).sqrt();
            (l > 1e-4).then(|| [a[0] / l, a[1] / l, a[2] / l])
        };
        let near = |joint: V3| dot(sub(v, joint), sub(v, joint)).sqrt() < SMOOTH_REACH.max(radius * 3.0);
        let mut shares: Vec<(usize, f32)> = Vec::new();
        if let Some(parent) = self.main_parent(b) {
            // Along the bone's own line (a thigh: hip to knee). From the parent only for a bone that has no single next bone (a
            // hand, a head): from the pelvis the hip joint lies sideways, and half of each thigh would follow the pelvis.
            let children: Vec<usize> = self.main_children(b).collect();
            let own = match children.as_slice() {
                [only] => unit(sub(at(*only), at(b))),
                _ => unit(sub(at(b), at(parent))),
            };
            if let (Some(axis), true) = (own, near(at(b))) {
                let along = dot(sub(v, at(b)), axis);
                shares.push((parent, smoothstep(0.5 - 0.5 * along / radius)));
            }
        }
        let child = self.main_children(b).min_by(|&x, &y| {
            let d = |c: usize| dot(sub(v, at(c)), sub(v, at(c)));
            d(x).total_cmp(&d(y))
        });
        if let Some(child) = child {
            if let (Some(axis), true) = (unit(sub(at(child), at(b))), near(at(child))) {
                let along = dot(sub(v, at(child)), axis);
                shares.push((child, smoothstep(0.5 + 0.5 * along / radius)));
            }
        }
        shares.retain(|s| s.1 > 1e-3);
        let given: f32 = shares.iter().map(|s| s.1).sum();
        let mut out = Influence::one(b);
        out.weights[0] = (1.0 - given).max(0.0);
        for (k, (bone, w)) in shares.into_iter().enumerate() {
            out.bones[k + 1] = bone as u16;
            out.weights[k + 1] = w;
        }
        let total: f32 = out.weights.iter().sum();
        if total > 0.0 {
            out.weights = out.weights.map(|w| w / total);
        }
        out
    }
}

/// What each vertex follows: the shape's own vertices its bone, its mirror image's the mirrored bone, blended with the next bone
/// near each joint over `smooth` centimetres (0, or a shape that does not bend: wholly its bone).
pub fn bindings(skeleton: &Skeleton, shape: &Shape, mesh: &Mesh, smooth: f32) -> Vec<Influence> {
    let (own, other) = bones_of(skeleton, shape);
    let radius = if shape.bend { smooth } else { 0.0 };
    // A part of a real outfit carries the game's own weights: each vertex follows exactly the bones it does in the game.
    if let Some(model) = shape.model.as_ref().filter(|m| shape.kind == Kind::Imported && shape.bone.is_none() && !m.skin.is_empty()) {
        let map: Vec<Option<usize>> = model.skin_bones.iter().map(|n| skeleton.index(n)).collect();
        return mesh
            .positions
            .iter()
            .enumerate()
            .map(|(i, &p)| {
                let Some(&(bones, weights)) = model.skin.get(i % model.skin.len().max(1)) else { return Influence::one(skeleton.nearest_of(p, false)) };
                let mut out = Influence { bones: [0; 4], weights: [0.0; 4] };
                let mut sum = 0.0;
                for k in 0..4 {
                    if let Some(Some(b)) = map.get(bones[k] as usize) {
                        out.bones[k] = *b as u16;
                        out.weights[k] = weights[k];
                        sum += weights[k];
                    }
                }
                if sum <= 1e-6 {
                    return Influence::one(skeleton.nearest_of(p, false));
                }
                out.weights = out.weights.map(|w| w / sum);
                out
            })
            .collect();
    }
    // An imported model is often a whole character in one piece: with no bone chosen, each vertex follows the bone nearest it.
    if shape.kind == Kind::Imported && shape.bone.is_none() && shape.bend {
        return mesh.positions.iter().map(|&p| skeleton.influence(skeleton.nearest_of(p, false), p, radius)).collect();
    }
    mesh.positions.iter().enumerate().map(|(i, &p)| skeleton.influence(if i < mesh.split { own } else { other }, p, radius)).collect()
}

fn qmul(a: Quat, b: Quat) -> Quat {
    [
        a[3] * b[0] + a[0] * b[3] + a[1] * b[2] - a[2] * b[1],
        a[3] * b[1] - a[0] * b[2] + a[1] * b[3] + a[2] * b[0],
        a[3] * b[2] + a[0] * b[1] - a[1] * b[0] + a[2] * b[3],
        a[3] * b[3] - a[0] * b[0] - a[1] * b[1] - a[2] * b[2],
    ]
}

/// A move as a dual quaternion: its rotation, and half its translation times the rotation.
fn dual(m: Joint) -> (Quat, Quat) {
    let t = m.translation;
    let d = qmul([t[0], t[1], t[2], 0.0], m.rotation).map(|x| x * 0.5);
    (m.rotation, d)
}

/// The mesh moved with its bones from rest to `pose`. A vertex with several bones takes their blend as dual quaternions: blending
/// the moves straight (linear skinning) folds a deeply bent knee or elbow to a thin spike; this keeps the limb's thickness.
pub fn posed(mesh: &Mesh, binds: &[Influence], skeleton: &Skeleton, pose: &[Joint]) -> Mesh {
    let moves: Vec<(Quat, Quat)> = pose.iter().zip(&skeleton.rest).map(|(p, r)| dual(pose::compose(*p, pose::inverse(*r)))).collect();
    let mut out = mesh.clone();
    for (i, (p, n)) in out.positions.iter_mut().zip(out.normals.iter_mut()).enumerate() {
        let Some(influence) = binds.get(i) else { continue };
        let (mut real, mut du) = ([0.0f32; 4], [0.0f32; 4]);
        let mut first: Option<Quat> = None;
        for k in 0..4 {
            let w = influence.weights[k];
            let Some(&(r, d)) = moves.get(influence.bones[k] as usize).filter(|_| w > 0.0) else { continue };
            // q and -q are the same turn; blend each the way the first one points.
            let lead = *first.get_or_insert(r);
            let w = if r.iter().zip(&lead).map(|(a, b)| a * b).sum::<f32>() < 0.0 { -w } else { w };
            for c in 0..4 {
                real[c] += r[c] * w;
                du[c] += d[c] * w;
            }
        }
        let l = real.iter().map(|x| x * x).sum::<f32>().sqrt();
        if l < 1e-6 {
            continue;
        }
        let (real, du) = (real.map(|x| x / l), du.map(|x| x / l));
        let t = qmul(du, [-real[0], -real[1], -real[2], real[3]]);
        let moved = pose::rotate(real, to_skel(*p));
        *p = to_model([moved[0] + 2.0 * t[0], moved[1] + 2.0 * t[1], moved[2] + 2.0 * t[2]]);
        *n = to_model(pose::rotate(real, to_skel(*n)));
    }
    out
}

/// The right hand's grip in `pose`: the `righthand` socket (on `weapon_r`), else the hand itself, as the browser game holds a
/// pickaxe (`characters.rs`).
pub fn grip(skeleton: &Skeleton, pose: &[Joint]) -> Option<Joint> {
    let socket = ["righthand", "weapon_r"].iter().find_map(|name| skeleton.sockets.get(*name));
    match socket {
        Some((bone, local)) => skeleton.index(bone).and_then(|b| pose.get(b)).map(|parent| pose::compose(*parent, *local)),
        None => skeleton.index("hand_r").and_then(|b| pose.get(b)).copied(),
    }
}

/// The `backpack` socket in `pose` (on `spine_05`, in the middle of the chest; its axes are the Model Maker's), where a back
/// bling hangs. Without the socket, the bone itself.
pub fn back(skeleton: &Skeleton, pose: &[Joint]) -> Option<Joint> {
    match skeleton.sockets.get("backpack") {
        Some((bone, local)) => skeleton.index(bone).and_then(|b| pose.get(b)).map(|parent| pose::compose(*parent, *local)),
        None => ["spine_05", "spine_04"].iter().find_map(|b| skeleton.index(b)).and_then(|b| pose.get(b)).copied(),
    }
}

/// How far each glider grip sits from the bar's middle (the Model Maker's ±Y), in cm.
pub const GLIDER_GRIP: f32 = 25.0;

/// Where a glider goes in `pose`: its grips (the Model Maker's (0, ±`GLIDER_GRIP`, 0)) turned onto the line between the hands, and
/// their middle between them. The least turn, so its top stays up.
pub fn glider_place(skeleton: &Skeleton, pose: &[Joint]) -> Option<Joint> {
    let right = pose.get(skeleton.index("hand_r")?)?.translation;
    let left = pose.get(skeleton.index("hand_l")?)?.translation;
    // From the right grip to the left one: the item's own -Y (in the skeleton's space, +X).
    let from = to_skel([0.0, -1.0, 0.0]);
    let d = [left[0] - right[0], left[1] - right[1], left[2] - right[2]];
    let l = (d[0] * d[0] + d[1] * d[1] + d[2] * d[2]).sqrt();
    if l < 1e-3 {
        return None;
    }
    let to = [d[0] / l, d[1] / l, d[2] / l];
    let axis = [from[1] * to[2] - from[2] * to[1], from[2] * to[0] - from[0] * to[2], from[0] * to[1] - from[1] * to[0]];
    let w = 1.0 + from[0] * to[0] + from[1] * to[1] + from[2] * to[2];
    let q = [axis[0], axis[1], axis[2], w];
    let n = q.iter().map(|x| x * x).sum::<f32>().sqrt();
    // Opposite directions: half a turn about up.
    let rotation = if n < 1e-5 { [0.0, 0.0, 1.0, 0.0] } else { q.map(|x| x / n) };
    Some(Joint { rotation, translation: [(left[0] + right[0]) / 2.0, (left[1] + right[1]) / 2.0, (left[2] + right[2]) / 2.0] })
}

/// A mesh made in an item's own space moved to `at` (in the skeleton's space).
pub fn placed(mesh: &Mesh, at: Joint) -> Mesh {
    let mut out = mesh.clone();
    for (p, n) in out.positions.iter_mut().zip(out.normals.iter_mut()) {
        let s = pose::rotate(at.rotation, to_skel(*p));
        *p = to_model([s[0] + at.translation[0], s[1] + at.translation[1], s[2] + at.translation[2]]);
        *n = to_model(pose::rotate(at.rotation, to_skel(*n)));
    }
    out
}

/// A rotation (roll, pitch, yaw in degrees) that points a shape's up axis along `d`.
fn along(d: V3) -> [f32; 3] {
    let l = (d[0] * d[0] + d[1] * d[1] + d[2] * d[2]).sqrt().max(1e-6);
    let d = [d[0] / l, d[1] / l, d[2] / l];
    [0.0, d[2].clamp(-1.0, 1.0).acos().to_degrees(), d[1].atan2(d[0]).to_degrees()]
}

/// A plain body built on the skeleton itself (its A-pose and proportions), every shape on its bone. Also the guide once the
/// skeleton is read.
pub fn fitted_body(skeleton: &Skeleton) -> Vec<Shape> {
    const SKIN: [u8; 3] = [214, 170, 140];
    const SHIRT: [u8; 3] = [70, 110, 170];
    const TROUSERS: [u8; 3] = [60, 60, 70];
    let at = |n: &str| skeleton.at(n);
    let mut out = Vec::new();
    // A shape from bone a to bone b: `size` is (depth, width) at a, and the top is `taper` of it at b.
    let limb = |kind: Kind, name: &str, a: &str, b: &str, size: [f32; 2], taper: f32, color: [u8; 3], mirror: bool, out: &mut Vec<Shape>| {
        let (Some(pa), Some(pb)) = (at(a), at(b)) else { return };
        let d = [pb[0] - pa[0], pb[1] - pa[1], pb[2] - pa[2]];
        let len = (d[0] * d[0] + d[1] * d[1] + d[2] * d[2]).sqrt();
        let mut s = Shape::new(kind, name, [(pa[0] + pb[0]) / 2.0, (pa[1] + pb[1]) / 2.0, (pa[2] + pb[2]) / 2.0], [size[0], size[1], len + size[0] * 0.3], color);
        s.rotation = along(d);
        s.taper = taper;
        s.mirror = mirror;
        s.bone = Some(a.to_string());
        out.push(s);
    };
    limb(Kind::Box, "Belly", "spine_02", "spine_04", [21.0, 31.0], 1.05, SHIRT, false, &mut out);
    limb(Kind::Box, "Chest", "spine_04", "neck_01", [24.0, 34.0], 1.12, SHIRT, false, &mut out);
    limb(Kind::Cylinder, "Neck", "neck_01", "head", [11.0, 11.0], 0.95, SKIN, false, &mut out);
    limb(Kind::Cylinder, "Upper arm", "upperarm_r", "lowerarm_r", [10.0, 10.0], 0.85, SHIRT, true, &mut out);
    limb(Kind::Cylinder, "Forearm", "lowerarm_r", "hand_r", [8.6, 8.6], 0.8, SKIN, true, &mut out);
    limb(Kind::Cylinder, "Thigh", "thigh_r", "calf_r", [16.0, 16.0], 0.75, TROUSERS, true, &mut out);
    limb(Kind::Cylinder, "Shin", "calf_r", "foot_r", [12.0, 12.0], 0.75, TROUSERS, true, &mut out);
    if let Some(p) = at("pelvis") {
        let mut s = Shape::new(Kind::Box, "Hips", [p[0], p[1], p[2] - 1.0], [22.0, 33.0, 20.0], TROUSERS);
        s.bone = Some("pelvis".into());
        out.push(s);
    }
    if let Some(p) = at("head") {
        let mut s = Shape::new(Kind::Sphere, "Head", [p[0] + 1.5, p[1], p[2] + 11.0], [23.0, 21.0, 27.0], SKIN);
        s.bone = Some("head".into());
        out.push(s);
    }
    if let (Some(a), Some(h)) = (at("lowerarm_r"), at("hand_r")) {
        let d = [h[0] - a[0], h[1] - a[1], h[2] - a[2]];
        let l = (d[0] * d[0] + d[1] * d[1] + d[2] * d[2]).sqrt().max(1e-6);
        let mut s = Shape::new(Kind::Sphere, "Hand", [h[0] + d[0] / l * 5.0, h[1] + d[1] / l * 5.0, h[2] + d[2] / l * 5.0], [6.0, 8.5, 12.0], SKIN);
        s.rotation = along(d);
        s.mirror = true;
        s.bone = Some("hand_r".into());
        out.push(s);
    }
    if let (Some(f), Some(b)) = (at("foot_r"), at("ball_r")) {
        let d = [b[0] - f[0], b[1] - f[1], 0.0];
        let l = (d[0] * d[0] + d[1] * d[1]).sqrt();
        let mut s = Shape::new(Kind::Box, "Foot", [(f[0] + b[0]) / 2.0 + 2.0, (f[1] + b[1]) / 2.0, 5.0], [l + 12.0, 10.5, 10.0], [40, 34, 30]);
        s.rotation = [0.0, 0.0, d[1].atan2(d[0]).to_degrees()];
        s.mirror = true;
        s.bone = Some("foot_r".into());
        out.push(s);
    }
    // Soft edges on the boxes (belly, chest, hips, feet), so the body reads rounded, not blocky.
    for s in &mut out {
        if s.kind == Kind::Box {
            s.round = 0.3;
        }
        // Limbs and the neck end in rounded caps, so a bent elbow or knee shows a curve, not a flat disc.
        if s.kind == Kind::Cylinder {
            s.round = 0.25;
        }
    }
    out
}

/// A rotation of the skeleton's space as glTF's: glTF is the skeleton's (x, z, y), a mirror, so the axis mirrors and the angle
/// turns the other way.
pub fn gltf_rotation(q: Quat) -> Quat {
    [-q[0], -q[2], -q[1], q[3]]
}

/// A place in the skeleton's centimetres as glTF's metres.
pub fn gltf_translation(t: V3) -> V3 {
    [t[0] * 0.01, t[2] * 0.01, t[1] * 0.01]
}

/// The inverse of a joint's rest transform, as a column-major glTF matrix.
pub fn inverse_bind(rest: Joint) -> [f32; 16] {
    let inv = pose::inverse(Joint { rotation: gltf_rotation(rest.rotation), translation: gltf_translation(rest.translation) });
    let col = |axis: V3| pose::rotate(inv.rotation, axis);
    let (x, y, z) = (col([1.0, 0.0, 0.0]), col([0.0, 1.0, 0.0]), col([0.0, 0.0, 1.0]));
    let t = inv.translation;
    [x[0], x[1], x[2], 0.0, y[0], y[1], y[2], 0.0, z[0], z[1], z[2], 0.0, t[0], t[1], t[2], 1.0]
}

#[cfg(test)]
pub mod tests {
    use super::*;

    fn joint(t: V3) -> Joint {
        Joint { rotation: [0.0, 0.0, 0.0, 1.0], translation: t }
    }

    /// A small skeleton shaped like the game's (left, forward, up; arms in an A-pose).
    pub fn skeleton() -> Skeleton {
        let bones: [(&str, i32, V3); 13] = [
            ("Root", -1, [0.0, 0.0, 0.0]),
            ("pelvis", 0, [0.0, -1.0, 86.0]),
            ("spine_02", 1, [0.0, 0.0, 13.0]),
            ("spine_04", 2, [0.0, 0.0, 15.0]),
            ("neck_01", 3, [0.0, -2.0, 24.0]),
            ("head", 4, [0.0, 3.0, 11.0]),
            ("upperarm_r", 3, [-14.0, -3.0, 14.0]),
            ("lowerarm_r", 6, [-13.0, 0.0, -24.0]),
            ("hand_r", 7, [-13.0, 11.0, -21.0]),
            ("thigh_r", 1, [-9.0, 0.0, -2.0]),
            ("calf_r", 9, [2.0, 0.5, -38.0]),
            ("foot_r", 10, [0.0, -2.0, -35.0]),
            ("ball_r", 11, [1.0, 13.0, -8.0]),
        ];
        let mut names: Vec<String> = bones.iter().map(|b| b.0.to_string()).collect();
        let mut parents: Vec<i32> = bones.iter().map(|b| b.1).collect();
        let mut local: Vec<Joint> = bones.iter().map(|b| joint(b.2)).collect();
        // The left side mirrors the right.
        for i in 6..13 {
            names.push(mirror_name(&names[i]));
            parents.push(if bones[i].1 == 3 || bones[i].1 == 1 { bones[i].1 } else { bones[i].1 + 7 });
            local.push(joint([-bones[i].2[0], bones[i].2[1], bones[i].2[2]]));
        }
        Skeleton::new(names, parents, local)
    }

    #[test]
    fn spaces_turn_without_mirroring() {
        let m = [3.0, 5.0, 7.0];
        assert_eq!(to_model(to_skel(m)), m);
        // Forward is the skeleton's +Y and the character's right is the skeleton's -X (the _r bones).
        assert_eq!(to_skel([1.0, 0.0, 0.0]), [0.0, 1.0, 0.0]);
        assert_eq!(to_skel([0.0, 1.0, 0.0]), [-1.0, 0.0, 0.0]);
    }

    #[test]
    fn shapes_find_their_bones_and_mirrors_the_other_side() {
        let s = skeleton();
        let body = fitted_body(&s);
        assert!(body.len() >= 10, "{}", body.len());
        let arm = body.iter().find(|b| b.name == "Upper arm").unwrap();
        // Without its chosen bone it still lands on the right upper arm, and its mirror image on the left one.
        let free = Shape { bone: None, ..arm.clone() };
        let (own, other) = bones_of(&s, &free);
        assert_eq!((s.names[own].as_str(), s.names[other].as_str()), ("upperarm_r", "upperarm_l"));
        let hat = Shape::new(Kind::Cone, "Hat", [0.0, 0.0, 190.0], [10.0, 10.0, 10.0], [0, 0, 0]);
        assert_eq!(s.names[bones_of(&s, &hat).0], "head");
    }

    #[test]
    fn a_posed_shape_moves_with_its_bone() {
        let s = skeleton();
        let shape = Shape { bone: Some("lowerarm_r".into()), ..Shape::new(Kind::Box, "Bracer", s.at("lowerarm_r").unwrap(), [6.0, 6.0, 6.0], [0, 0, 0]) };
        let mesh = crate::modeler::mesh(&shape);
        let binds = bindings(&s, &shape, &mesh, 0.0);
        // Turn the upper arm a quarter about the forward axis: the forearm swings with it, and keeps its distance from the shoulder.
        let mut pose = s.rest.clone();
        let upper = s.index("upperarm_r").unwrap();
        let half = std::f32::consts::FRAC_PI_4;
        let turn = [0.0, half.sin(), 0.0, half.cos()];
        for i in 0..pose.len() {
            let mut at = i as i32;
            while at >= 0 && at as usize != upper {
                at = s.parents[at as usize];
            }
            if at as usize == upper {
                let r = s.rest[i];
                let shoulder = s.rest[upper].translation;
                let off = pose::rotate(turn, [r.translation[0] - shoulder[0], r.translation[1] - shoulder[1], r.translation[2] - shoulder[2]]);
                pose[i] = Joint { rotation: pose::compose(Joint { rotation: turn, translation: [0.0; 3] }, r).rotation, translation: [shoulder[0] + off[0], shoulder[1] + off[1], shoulder[2] + off[2]] };
            }
        }
        let moved = posed(&mesh, &binds, &s, &pose);
        let shoulder = s.at("upperarm_r").unwrap();
        let dist = |p: V3| ((p[0] - shoulder[0]).powi(2) + (p[1] - shoulder[1]).powi(2) + (p[2] - shoulder[2]).powi(2)).sqrt();
        let before = dist(mesh.positions[0]);
        let after = dist(moved.positions[0]);
        assert!((before - after).abs() < 0.01, "{before} {after}");
        assert!((mesh.positions[0][2] - moved.positions[0][2]).abs() > 5.0, "it moved");
    }

    #[test]
    fn an_elbow_is_shared_half_and_half_and_bends_without_a_gap() {
        let s = skeleton();
        let (upper, lower) = (s.index("upperarm_r").unwrap(), s.index("lowerarm_r").unwrap());
        let elbow = s.at("lowerarm_r").unwrap();
        // Right at the elbow, from either side, it is half the upper arm and half the forearm.
        let from_upper = s.influence(upper, elbow, 8.0);
        let from_lower = s.influence(lower, elbow, 8.0);
        let weight = |i: &Influence, b: usize| (0..4).filter(|&k| i.bones[k] as usize == b).map(|k| i.weights[k]).sum::<f32>();
        for i in [from_upper, from_lower] {
            assert!((weight(&i, upper) - 0.5).abs() < 1e-4 && (weight(&i, lower) - 0.5).abs() < 1e-4, "{i:?}");
        }
        // Mid-forearm, past the smoothing, it is all forearm; with no smoothing, all its own bone.
        let hand = s.at("hand_r").unwrap();
        let mid = [(elbow[0] + hand[0]) / 2.0, (elbow[1] + hand[1]) / 2.0, (elbow[2] + hand[2]) / 2.0];
        assert!((weight(&s.influence(lower, mid, 6.0), lower) - 1.0).abs() < 1e-4);
        assert_eq!(s.influence(lower, elbow, 0.0), Influence::one(lower));
        // Bend the elbow: the upper arm's end and the forearm's start, both at the elbow, land on the same place.
        let mut pose = s.rest.clone();
        let half = std::f32::consts::FRAC_PI_4;
        let turn = Joint { rotation: [half.sin(), 0.0, 0.0, half.cos()], translation: [0.0; 3] };
        let pivot = s.rest[lower].translation;
        for i in 0..pose.len() {
            let mut at = i as i32;
            while at >= 0 && at as usize != lower {
                at = s.parents[at as usize];
            }
            if at as usize == lower {
                let r = s.rest[i];
                let off = pose::rotate(turn.rotation, [r.translation[0] - pivot[0], r.translation[1] - pivot[1], r.translation[2] - pivot[2]]);
                pose[i] = Joint { rotation: pose::compose(turn, r).rotation, translation: [pivot[0] + off[0], pivot[1] + off[1], pivot[2] + off[2]] };
            }
        }
        let point = Mesh { positions: vec![elbow], normals: vec![[0.0, 0.0, 1.0]], indices: Vec::new(), uvs: Vec::new(), split: 1 };
        let a = posed(&point, &[from_upper], &s, &pose).positions[0];
        let b = posed(&point, &[from_lower], &s, &pose).positions[0];
        assert!((0..3).all(|k| (a[k] - b[k]).abs() < 1e-3), "{a:?} {b:?}");
    }

    #[test]
    fn an_imported_body_in_one_piece_follows_each_bone_where_it_is() {
        // One imported part spanning head to feet: its head vertices follow the head, its shin vertices the shin.
        let s = skeleton();
        let (head, shin) = (s.at("head").unwrap(), s.at("calf_r").unwrap());
        let shin = [shin[0], shin[1], shin[2] - 15.0];
        let part = crate::import::Part { name: "Body".into(), color: [1, 2, 3], positions: vec![head, shin, [0.0, 0.0, 0.0]], indices: vec![0, 1, 2], ..Default::default() };
        let shape = crate::modeler::shapes_from(&[part], false, false).remove(0);
        let mesh = crate::modeler::mesh(&shape);
        let binds = bindings(&s, &shape, &mesh, 0.0);
        let near = |p: V3| mesh.positions.iter().position(|q| (0..3).all(|k| (q[k] - p[k]).abs() < 0.01)).unwrap();
        assert_eq!(s.names[binds[near(head)].bones[0] as usize], "head");
        assert_eq!(s.names[binds[near(shin)].bones[0] as usize], "calf_r");
    }

    #[test]
    fn a_pickaxe_sits_in_the_hand_and_a_glider_between_the_hands() {
        let s = skeleton();
        // No sockets in the small skeleton: the grip is the hand itself, as the game falls back.
        let grip = grip(&s, &s.rest).unwrap();
        let hand = s.at("hand_r").unwrap();
        let origin = Mesh { positions: vec![[0.0; 3]], normals: vec![[0.0, 0.0, 1.0]], ..Default::default() };
        let held = placed(&origin, grip).positions[0];
        assert!((0..3).all(|k| (held[k] - hand[k]).abs() < 1e-3), "{held:?} {hand:?}");
        // A glider's grips land either side of the middle between the hands, on the line between them.
        let at = glider_place(&s, &s.rest).unwrap();
        let grips = Mesh { positions: vec![[0.0, GLIDER_GRIP, 0.0], [0.0, -GLIDER_GRIP, 0.0]], normals: vec![[0.0, 0.0, 1.0]; 2], ..Default::default() };
        let g = placed(&grips, at).positions;
        let (r, l) = (s.at("hand_r").unwrap(), s.at("hand_l").unwrap());
        let mid = [(r[0] + l[0]) / 2.0, (r[1] + l[1]) / 2.0, (r[2] + l[2]) / 2.0];
        for k in 0..3 {
            assert!(((g[0][k] + g[1][k]) / 2.0 - mid[k]).abs() < 1e-3, "middle");
        }
        // The right grip is on the right hand's side.
        assert!(g[0][1] > g[1][1], "{g:?}");
    }

    #[test]
    fn a_deep_bend_keeps_the_limb_thick() {
        // A ring round the forearm right at the elbow, half upper arm, half forearm; fold the elbow 120 degrees. Blended straight
        // the ring would shrink to half its size; it keeps it.
        let s = skeleton();
        let (upper, lower) = (s.index("upperarm_r").unwrap(), s.index("lowerarm_r").unwrap());
        let elbow = s.rest[lower].translation;
        let mut pose = s.rest.clone();
        let half = 60f32.to_radians();
        let turn = Joint { rotation: [half.sin(), 0.0, 0.0, half.cos()], translation: [0.0; 3] };
        for i in 0..pose.len() {
            let mut at = i as i32;
            while at >= 0 && at as usize != lower {
                at = s.parents[at as usize];
            }
            if at as usize == lower {
                let r = s.rest[i];
                let off = pose::rotate(turn.rotation, [r.translation[0] - elbow[0], r.translation[1] - elbow[1], r.translation[2] - elbow[2]]);
                pose[i] = Joint { rotation: pose::compose(turn, r).rotation, translation: [elbow[0] + off[0], elbow[1] + off[1], elbow[2] + off[2]] };
            }
        }
        let ring: Vec<V3> = (0..12).map(|k| {
            let a = k as f32 / 12.0 * std::f32::consts::TAU;
            to_model([elbow[0], elbow[1] + 5.0 * a.cos(), elbow[2] + 5.0 * a.sin()])
        }).collect();
        let half_and_half = Influence { bones: [upper as u16, lower as u16, 0, 0], weights: [0.5, 0.5, 0.0, 0.0] };
        let mesh = Mesh { positions: ring.clone(), normals: vec![[0.0, 0.0, 1.0]; 12], indices: Vec::new(), uvs: Vec::new(), split: 12 };
        let bent = posed(&mesh, &vec![half_and_half; 12], &s, &pose).positions;
        let centre = bent.iter().fold([0.0f32; 3], |c, p| [c[0] + p[0] / 12.0, c[1] + p[1] / 12.0, c[2] + p[2] / 12.0]);
        for p in &bent {
            let r = ((p[0] - centre[0]).powi(2) + (p[1] - centre[1]).powi(2) + (p[2] - centre[2]).powi(2)).sqrt();
            assert!((r - 5.0).abs() < 0.05, "radius {r}");
        }
    }

    #[test]
    fn gltf_rotations_match_the_skeletons() {
        // Rotating then converting equals converting then rotating with the converted quaternion.
        let q = {
            let (a, axis) = (0.7f32, [0.3f32, -0.5, 0.81]);
            let l = (axis[0] * axis[0] + axis[1] * axis[1] + axis[2] * axis[2]).sqrt();
            let s = (a / 2.0).sin() / l;
            [axis[0] * s, axis[1] * s, axis[2] * s, (a / 2.0).cos()]
        };
        let v = [12.0, -4.0, 30.0];
        let a = gltf_translation(pose::rotate(q, v));
        let b = pose::rotate(gltf_rotation(q), gltf_translation(v));
        for k in 0..3 {
            assert!((a[k] - b[k]).abs() < 1e-5, "{a:?} {b:?}");
        }
        // The inverse bind matrix takes the joint's rest place to the origin.
        let rest = Joint { rotation: q, translation: v };
        let m = inverse_bind(rest);
        let p = gltf_translation(v);
        let o = [0, 1, 2].map(|r| m[r] * p[0] + m[4 + r] * p[1] + m[8 + r] * p[2] + m[12 + r]);
        assert!(o.iter().all(|x| x.abs() < 1e-5), "{o:?}");
    }

    #[test]
    #[ignore]
    fn the_real_skeleton_rigs_and_poses() {
        let Some(folder) = crate::paks::find_181() else { return };
        let paks = Paks::open(&folder).unwrap();
        let s = Skeleton::read(&paks).expect("the player skeleton");
        assert_eq!(s.main().len(), 27);
        let body = fitted_body(&s);
        assert_eq!(body.len(), 11);
        // Mid-thigh follows the thigh alone (the hip joint lies sideways from the pelvis; measured along it, half the thigh followed
        // the pelvis and folded into a spike).
        let (thigh, pelvis) = (s.index("thigh_r").unwrap(), s.index("pelvis").unwrap());
        let (hip, knee_at) = (s.at("thigh_r").unwrap(), s.at("calf_r").unwrap());
        let mid = [(hip[0] + knee_at[0]) / 2.0, (hip[1] + knee_at[1]) / 2.0 + 7.0, (hip[2] + knee_at[2]) / 2.0];
        let i = s.influence(thigh, mid, 8.0);
        assert!((0..4).all(|k| i.bones[k] as usize != pelvis || i.weights[k] < 1e-3), "{i:?}");
        // And the fitted thigh has vertices there, wholly on the thigh: a shape needs a middle to bend round.
        let shape = body.iter().find(|b| b.name == "Thigh").unwrap();
        let mesh = crate::modeler::mesh(shape);
        let on_thigh = bindings(&s, shape, &mesh, 8.0).iter().filter(|b| b.bones[0] as usize == thigh && b.weights[0] > 0.999).count();
        assert!(on_thigh > mesh.split / 3, "{on_thigh} of {}", mesh.split);
        // In a crouch the knee folds: the same point at the knee, followed from the thigh's side and from the shin's, stays together
        // once smoothed (rigid, the two shapes part).
        let crouch = retrora_web::anim::read(&paks.package(POSES[3].1).unwrap()).unwrap();
        let bent = s.pose(&crouch, 0.0);
        let knee = s.at("calf_r").unwrap();
        let point = Mesh { positions: vec![knee], normals: vec![[0.0, 0.0, 1.0]], indices: Vec::new(), uvs: Vec::new(), split: 1 };
        let gap = |radius: f32| {
            let a = posed(&point, &[s.influence(s.index("thigh_r").unwrap(), knee, radius)], &s, &bent).positions[0];
            let b = posed(&point, &[s.influence(s.index("calf_r").unwrap(), knee, radius)], &s, &bent).positions[0];
            ((a[0] - b[0]).powi(2) + (a[1] - b[1]).powi(2) + (a[2] - b[2]).powi(2)).sqrt()
        };
        assert!(gap(8.0) < 0.01, "smoothed knee gap {}", gap(8.0));
        // Rigid, even the joint itself parts: the animation moves the calf as well as turning it.
        println!("crouch: at the knee, rigid shapes are {:.1} cm apart, smoothed {:.3}", gap(0.0), gap(8.0));
        let below = [knee[0], knee[1], knee[2] - 4.0];
        let shin_rigid = posed(&Mesh { positions: vec![below], ..point.clone() }, &[s.influence(s.index("calf_r").unwrap(), below, 0.0)], &s, &bent).positions[0];
        let thigh_rigid = posed(&Mesh { positions: vec![below], ..point.clone() }, &[s.influence(s.index("thigh_r").unwrap(), below, 0.0)], &s, &bent).positions[0];
        let apart = ((shin_rigid[0] - thigh_rigid[0]).powi(2) + (shin_rigid[1] - thigh_rigid[1]).powi(2) + (shin_rigid[2] - thigh_rigid[2]).powi(2)).sqrt();
        println!("crouch: 4 cm below the knee, a thigh shape and a shin shape are {apart:.1} cm apart rigid");
        for (label, path) in POSES {
            let anim = retrora_web::anim::read(&paks.package(path).unwrap_or_else(|| panic!("{label}"))).unwrap_or_else(|| panic!("{label} reads"));
            let pose = s.pose(&anim, anim.length * 0.3);
            assert_eq!(pose.len(), s.names.len(), "{label}");
            for shape in &body {
                let mesh = crate::modeler::mesh(shape);
                let moved = posed(&mesh, &bindings(&s, shape, &mesh, 8.0), &s, &pose);
                assert!(moved.positions.iter().flatten().all(|v| v.is_finite() && v.abs() < 400.0), "{label} {}", shape.name);
            }
        }
    }
}



