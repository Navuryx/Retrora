//! The default character, animated with the build's own clips. Each clip is baked once into a few posed meshes; a
//! pawn draws the one for its state and the time, so every pawn stays an instanced draw.

use crate::anim::Anim;
use crate::mesh::Mesh;
use crate::skeletal::{Bone, SkelMesh};
use std::collections::HashMap;

pub const SKELETON: &str = "/game/characters/player/male/male_avg_base/fortnite_m_avg_player_skeleton";

/// What a pawn is doing, as the `pose` of an actor.
pub const IDLE: u8 = 0;
pub const JOG: u8 = 1;
pub const DIVE: u8 = 2;
pub const GLIDE: u8 = 3;
pub const CROUCH: u8 = 4;
pub const LOBBY: u8 = 5;
pub const SPRINT: u8 = 6;

pub struct Clip {
    pub pose: u8,
    pub path: &'static str,
    /// How many poses are baked across the clip (1 for a still pose).
    pub frames: u32,
    /// Playback speed (a sprint is the jog played faster).
    pub rate: f32,
}

pub const CLIPS: [Clip; 7] = [
    Clip { pose: IDLE, path: "/game/animation/game/mainplayer/poses/medium/male/m_nowep_relaxed", frames: 1, rate: 1.0 },
    Clip { pose: JOG, path: "/game/animation/game/mainplayer/locomotion/medium/male/jog/noweapon/m_jog_nowep_n_core", frames: 12, rate: 1.0 },
    Clip { pose: DIVE, path: "/game/animation/game/mainplayer/parachute/medium/male/skydive_hangglider_lean_forward_pose", frames: 1, rate: 1.0 },
    Clip { pose: GLIDE, path: "/game/animation/game/mainplayer/parachute/medium/male/skydive_hangglider_glide", frames: 8, rate: 1.0 },
    Clip { pose: CROUCH, path: "/game/animation/game/mainplayer/poses/medium/male/crouch_nowep_cmm", frames: 1, rate: 1.0 },
    Clip { pose: LOBBY, path: "/game/animation/game/mainplayer/menu/old/commando_male_idle", frames: 1, rate: 1.0 },
    Clip { pose: SPRINT, path: "/game/animation/game/mainplayer/locomotion/medium/male/jog/noweapon/m_jog_nowep_n_core", frames: 12, rate: 1.4 },
];

pub fn clip(pose: u8) -> &'static Clip {
    CLIPS.iter().find(|c| c.pose == pose).unwrap_or(&CLIPS[0])
}

/// The prop key of `part` ("body" or "head") in `pose` at baked frame `frame`.
pub fn key(pose: u8, frame: u32, part: &str) -> String {
    format!("pose/{pose}/{frame}/{part}")
}

/// Which baked frame of `pose` to draw at `time` for pawn `id` (pawns are spread through the cycle).
pub fn frame_at(pose: u8, time: f32, id: u32, lengths: &HashMap<u8, f32>) -> u32 {
    let c = clip(pose);
    if c.frames <= 1 {
        return 0;
    }
    let length = lengths.get(&pose).copied().filter(|l| *l > 0.0).unwrap_or(1.0);
    let phase = ((time * c.rate / length) + (id % 7) as f32 * 0.137).rem_euclid(1.0);
    ((phase * c.frames as f32) as u32).min(c.frames - 1)
}

/// What the packages needed so far have given: the meshes, the skeleton and each clip.
#[derive(Default)]
pub struct Characters {
    pub body: Option<SkelMesh>,
    pub head: Option<SkelMesh>,
    pub skeleton: Option<Vec<Bone>>,
    pub anims: HashMap<String, Option<Anim>>,
    pub lengths: HashMap<u8, f32>,
    pub built: bool,
}

impl Characters {
    /// The animation packages to fetch: the skeleton and every clip (each once).
    pub fn wanted() -> Vec<&'static str> {
        let mut out = vec![SKELETON];
        for c in &CLIPS {
            if !out.contains(&c.path) {
                out.push(c.path);
            }
        }
        out
    }

    pub fn absorb(&mut self, path: &str, pkg: Option<&crate::package::Package>) {
        if path == SKELETON {
            self.skeleton = pkg.and_then(crate::skeletal::skeleton_bones);
            return;
        }
        self.anims.insert(path.to_string(), pkg.and_then(crate::anim::read));
    }

    pub fn ready(&self) -> bool {
        !self.built && self.body.is_some() && self.head.is_some() && self.skeleton.is_some() && CLIPS.iter().all(|c| self.anims.contains_key(c.path))
    }

    /// Every clip's baked poses, body and head: `(prop key, mesh)`. Clips that did not read are left out.
    pub fn build(&mut self) -> Vec<(String, Mesh)> {
        self.built = true;
        let (Some(body), Some(head), Some(skeleton)) = (&self.body, &self.head, &self.skeleton) else { return Vec::new() };
        let mut out = Vec::new();
        for c in &CLIPS {
            let Some(Some(anim)) = self.anims.get(c.path) else { continue };
            self.lengths.insert(c.pose, anim.length);
            for f in 0..c.frames {
                let t = if c.frames > 1 { anim.length * f as f32 / c.frames as f32 } else { 0.0 };
                let sampled = crate::pose::sample(anim, skeleton, t);
                let pose = crate::pose::component(&body.bones, &sampled);
                out.push((key(c.pose, f, "body"), crate::pose::posed_mesh(body, &sampled)));
                out.push((key(c.pose, f, "head"), crate::pose::follow(head, &crate::pose::named_pose(&body.bones, &pose))));
            }
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pawns_spread_through_a_cycle_and_still_poses_stay_put() {
        let lengths = HashMap::from([(JOG, 0.6)]);
        assert_eq!(frame_at(IDLE, 12.3, 5, &lengths), 0);
        let frames: Vec<u32> = (0..12).map(|k| frame_at(JOG, (k as f32 + 0.5) * 0.05, 0, &lengths)).collect();
        assert_eq!(frames, (0..12).collect::<Vec<_>>(), "one baked frame per twelfth of the clip");
        assert_ne!(frame_at(JOG, 0.0, 1, &lengths), frame_at(JOG, 0.0, 2, &lengths), "two pawns are not in step");
        assert_eq!(key(GLIDE, 3, "head"), "pose/3/3/head");
        assert!(Characters::wanted().len() == CLIPS.len(), "the skeleton, and the jog once for jog and sprint");
    }
}
