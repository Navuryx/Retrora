//! Posing a character: an animation sampled onto a mesh's own bones (matched by name through the animation's skeleton),
//! then its vertices skinned to that pose. Rotations come from the animation; bone lengths stay the mesh's own, except
//! the pelvis, whose movement (the bob of a jog) is the animation's.

use crate::anim::{keys_at, Anim};
use crate::skeletal::{Bone, SkelMesh};
use std::collections::HashMap;

pub type Quat = [f32; 4];
pub type V3 = [f32; 3];

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Joint {
    pub rotation: Quat,
    pub translation: V3,
}

fn qmul(a: Quat, b: Quat) -> Quat {
    [
        a[3] * b[0] + a[0] * b[3] + a[1] * b[2] - a[2] * b[1],
        a[3] * b[1] - a[0] * b[2] + a[1] * b[3] + a[2] * b[0],
        a[3] * b[2] + a[0] * b[1] - a[1] * b[0] + a[2] * b[3],
        a[3] * b[3] - a[0] * b[0] - a[1] * b[1] - a[2] * b[2],
    ]
}

fn conj(q: Quat) -> Quat {
    [-q[0], -q[1], -q[2], q[3]]
}

pub fn rotate(q: Quat, v: V3) -> V3 {
    let p = qmul(qmul(q, [v[0], v[1], v[2], 0.0]), conj(q));
    [p[0], p[1], p[2]]
}

fn normalize(q: Quat) -> Quat {
    let l = (q[0] * q[0] + q[1] * q[1] + q[2] * q[2] + q[3] * q[3]).sqrt();
    if l > 1e-9 { [q[0] / l, q[1] / l, q[2] / l, q[3] / l] } else { [0.0, 0.0, 0.0, 1.0] }
}

fn nlerp(a: Quat, b: Quat, t: f32) -> Quat {
    let d = a[0] * b[0] + a[1] * b[1] + a[2] * b[2] + a[3] * b[3];
    let s = if d < 0.0 { -1.0 } else { 1.0 };
    normalize([a[0] + (b[0] * s - a[0]) * t, a[1] + (b[1] * s - a[1]) * t, a[2] + (b[2] * s - a[2]) * t, a[3] + (b[3] * s - a[3]) * t])
}

fn lerp3(a: V3, b: V3, t: f32) -> V3 {
    [a[0] + (b[0] - a[0]) * t, a[1] + (b[1] - a[1]) * t, a[2] + (b[2] - a[2]) * t]
}

fn add(a: V3, b: V3) -> V3 {
    [a[0] + b[0], a[1] + b[1], a[2] + b[2]]
}

/// Each animated bone (by name) at time `t`: its rotation, and its translation where the animation moves it.
pub fn sample(anim: &Anim, skeleton: &[Bone], t: f32) -> HashMap<String, (Option<Quat>, Option<V3>)> {
    let mut out = HashMap::new();
    for track in &anim.tracks {
        let Some(bone) = skeleton.get(track.bone) else { continue };
        let rotation = (!track.rotation.is_empty()).then(|| {
            let (a, b, f) = keys_at(track.rotation.len(), anim.frames, track.rotation_frames.as_deref(), t, anim.length);
            nlerp(track.rotation[a], track.rotation[b], f)
        });
        let translation = (!track.translation.is_empty()).then(|| {
            let (a, b, f) = keys_at(track.translation.len(), anim.frames, track.translation_frames.as_deref(), t, anim.length);
            lerp3(track.translation[a], track.translation[b], f)
        });
        out.insert(bone.name.to_ascii_lowercase(), (rotation, translation));
    }
    out
}

fn moves_whole_body(name: &str) -> bool {
    matches!(name, "root" | "pelvis")
}

/// Every bone of `bones` in the mesh's space: the reference pose where `posed` says nothing.
pub fn component(bones: &[Bone], posed: &HashMap<String, (Option<Quat>, Option<V3>)>) -> Vec<Joint> {
    let mut out: Vec<Joint> = Vec::with_capacity(bones.len());
    for (i, b) in bones.iter().enumerate() {
        let key = b.name.to_ascii_lowercase();
        let (r, t) = posed.get(&key).copied().unwrap_or((None, None));
        let local = Joint { rotation: r.unwrap_or(b.rotation), translation: if moves_whole_body(&key) { t.unwrap_or(b.translation) } else { b.translation } };
        let joint = match usize::try_from(b.parent).ok().filter(|&p| p < i).map(|p| out[p]) {
            Some(parent) => Joint { rotation: normalize(qmul(parent.rotation, local.rotation)), translation: add(parent.translation, rotate(parent.rotation, local.translation)) },
            None => local,
        };
        out.push(joint);
    }
    out
}

pub fn reference(bones: &[Bone]) -> Vec<Joint> {
    component(bones, &HashMap::new())
}

/// `mesh`'s vertices in `pose` (its bones in the mesh's space; `rest` is the reference pose the same way):
/// positions and normals.
pub fn skin(mesh: &SkelMesh, pose: &[Joint], rest: &[Joint]) -> (Vec<f32>, Vec<f32>) {
    let moves: Vec<(Quat, V3)> = pose
        .iter()
        .zip(rest)
        .map(|(p, r)| {
            let q = normalize(qmul(p.rotation, conj(r.rotation)));
            let t = add(p.translation, rotate(q, [-r.translation[0], -r.translation[1], -r.translation[2]]));
            (q, t)
        })
        .collect();
    let n = mesh.positions.len() / 3;
    let (mut positions, mut normals) = (Vec::with_capacity(n * 3), Vec::with_capacity(n * 3));
    for v in 0..n {
        let p = [mesh.positions[v * 3], mesh.positions[v * 3 + 1], mesh.positions[v * 3 + 2]];
        let nrm = [mesh.normals.get(v * 3).copied().unwrap_or(0.0), mesh.normals.get(v * 3 + 1).copied().unwrap_or(0.0), mesh.normals.get(v * 3 + 2).copied().unwrap_or(1.0)];
        let (mut sp, mut sn, mut total) = ([0.0f32; 3], [0.0f32; 3], 0.0f32);
        for k in 0..8 {
            let w = mesh.skin_weights.get(v * 8 + k).copied().unwrap_or(0) as f32;
            if w == 0.0 {
                continue;
            }
            let Some(&(q, t)) = moves.get(mesh.skin_bones[v * 8 + k] as usize) else { continue };
            let moved = add(rotate(q, p), t);
            let turned = rotate(q, nrm);
            for c in 0..3 {
                sp[c] += moved[c] * w;
                sn[c] += turned[c] * w;
            }
            total += w;
        }
        if total <= 0.0 {
            positions.extend_from_slice(&p);
            normals.extend_from_slice(&nrm);
            continue;
        }
        let l = (sn[0] * sn[0] + sn[1] * sn[1] + sn[2] * sn[2]).sqrt().max(1e-6);
        positions.extend_from_slice(&[sp[0] / total, sp[1] / total, sp[2] / total]);
        normals.extend_from_slice(&[sn[0] / l, sn[1] / l, sn[2] / l]);
    }
    (positions, normals)
}

/// `mesh` in the pose `posed` (from `sample`), as a plain mesh.
pub fn posed_mesh(mesh: &SkelMesh, posed: &HashMap<String, (Option<Quat>, Option<V3>)>) -> crate::mesh::Mesh {
    let pose = component(&mesh.bones, posed);
    let rest = reference(&mesh.bones);
    let (positions, normals) = skin(mesh, &pose, &rest);
    mesh.as_static(positions, normals)
}

/// The body's pose in its own space by bone name: a head or hat posed with this matches the body exactly.
pub fn named_pose(bones: &[Bone], pose: &[Joint]) -> HashMap<String, Joint> {
    bones.iter().zip(pose).map(|(b, j)| (b.name.to_ascii_lowercase(), *j)).collect()
}

/// A part (a head) skinned to the body's pose: each of its bones takes the body bone of the same name.
pub fn follow(part: &SkelMesh, body: &HashMap<String, Joint>) -> crate::mesh::Mesh {
    let rest = reference(&part.bones);
    // A bone the body has takes the body's; one it has not (a face bone) keeps its place under its own parent.
    let mut pose: Vec<Joint> = Vec::with_capacity(part.bones.len());
    for (i, b) in part.bones.iter().enumerate() {
        let joint = match body.get(&b.name.to_ascii_lowercase()) {
            Some(j) => *j,
            None => match usize::try_from(b.parent).ok().filter(|&p| p < i) {
                Some(p) => {
                    let local = Joint { rotation: b.rotation, translation: b.translation };
                    Joint { rotation: normalize(qmul(pose[p].rotation, local.rotation)), translation: add(pose[p].translation, rotate(pose[p].rotation, local.translation)) }
                }
                None => rest[i],
            },
        };
        pose.push(joint);
    }
    let (positions, normals) = skin(part, &pose, &rest);
    part.as_static(positions, normals)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::anim::Track;

    fn bone(name: &str, parent: i32, t: V3) -> Bone {
        Bone { name: name.into(), parent, rotation: [0.0, 0.0, 0.0, 1.0], translation: t, scale: [1.0; 3] }
    }

    /// Two bones up the z axis and a vertex at the tip, all on the second bone.
    fn arm() -> SkelMesh {
        SkelMesh {
            bones: vec![bone("root", -1, [0.0; 3]), bone("arm", 0, [0.0, 0.0, 100.0])],
            positions: vec![0.0, 0.0, 200.0],
            normals: vec![1.0, 0.0, 0.0],
            uvs: vec![0.0, 0.0],
            indices: vec![],
            sections: vec![],
            material_paths: vec![],
            skin_bones: vec![1, 0, 0, 0, 0, 0, 0, 0],
            skin_weights: vec![255, 0, 0, 0, 0, 0, 0, 0],
        }
    }

    #[test]
    fn the_reference_pose_leaves_the_mesh_where_it_is() {
        let m = arm();
        let rest = reference(&m.bones);
        assert_eq!(skin(&m, &rest, &rest).0, vec![0.0, 0.0, 200.0]);
    }

    #[test]
    fn turning_a_bone_swings_what_hangs_off_it() {
        let m = arm();
        let half = std::f32::consts::FRAC_1_SQRT_2;
        // 90 degrees about y: up (z) turns to +x.
        let anim = Anim { frames: 2, length: 1.0, additive: false, tracks: vec![Track { bone: 1, rotation: vec![[0.0, half, 0.0, half]; 2], rotation_frames: None, translation: vec![], translation_frames: None }] };
        let posed = sample(&anim, &m.bones, 0.5);
        let (p, n) = skin(&m, &component(&m.bones, &posed), &reference(&m.bones));
        assert!((p[0] - 100.0).abs() < 1e-3 && p[1].abs() < 1e-3 && (p[2] - 100.0).abs() < 1e-3, "{p:?}");
        assert!((n[2] + 1.0).abs() < 1e-3, "the normal turns too: {n:?}");
        let follower = follow(&m, &named_pose(&m.bones, &component(&m.bones, &posed)));
        assert!((follower.positions[0] - 100.0).abs() < 1e-3, "a part posed by name moves the same way");
    }
}
