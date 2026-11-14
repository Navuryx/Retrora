//! The Emote Maker page: pose the game's player skeleton (read from the player's own 1.8.1) at keyframes, play it back on a body,
//! and save it as a glTF animation or an emote pack (with a song, if one is chosen). Each bone turns about the character's own
//! axes (forward, right, up) from its rest pose, so the same slider means the same move on every bone.

use crate::modeler::{self, Camera, Mesh, Shape};
use crate::rig::{self, Skeleton};
use crate::{heading, pack, skin::Image, ACCENT, DANGER, OK, OUTLINE, SURFACE_HIGH, TEXT_DIM};
use eframe::egui::{self, Color32, RichText};
use retrora_web::pose::{self, Joint, Quat};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

pub const FORMAT: u32 = 1;
/// Frames per second the glTF animation is sampled at.
const SAMPLE_RATE: f32 = 30.0;

/// One keyframe: when, and how each bone is turned there (degrees about the character's forward, right and up axes); the hips
/// can also rise or drop (cm).
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Key {
    pub time: f32,
    #[serde(default)]
    pub bones: BTreeMap<String, [f32; 3]>,
    #[serde(default)]
    pub lift: f32,
}

/// A saved emote (`*.remote.json`).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Emote {
    pub format: u32,
    pub name: String,
    /// Seconds.
    pub length: f32,
    #[serde(rename = "loop")]
    pub looping: bool,
    pub keys: Vec<Key>,
}

impl Emote {
    fn sorted(mut self) -> Emote {
        self.keys.sort_by(|a, b| a.time.total_cmp(&b.time));
        self
    }

    /// The turns and lift at `t`: the two keys around it blended smoothly (a looping emote blends its last key back into its
    /// first).
    pub fn at(&self, t: f32) -> (BTreeMap<String, [f32; 3]>, f32) {
        let keys = &self.keys;
        if keys.is_empty() {
            return (BTreeMap::new(), 0.0);
        }
        let t = if self.looping { t.rem_euclid(self.length.max(0.01)) } else { t.clamp(0.0, self.length) };
        let next = keys.iter().position(|k| k.time > t);
        let (a, b, f) = match next {
            Some(0) if self.looping => {
                let last = keys.len() - 1;
                let span = keys[0].time + self.length - keys[last].time;
                (last, 0, if span > 1e-4 { (t + self.length - keys[last].time) / span } else { 0.0 })
            }
            Some(0) => (0, 0, 0.0),
            Some(i) => (i - 1, i, (t - keys[i - 1].time) / (keys[i].time - keys[i - 1].time).max(1e-4)),
            None if self.looping && keys.len() > 1 => {
                let last = keys.len() - 1;
                let span = keys[0].time + self.length - keys[last].time;
                (last, 0, if span > 1e-4 { (t - keys[last].time) / span } else { 0.0 })
            }
            None => (keys.len() - 1, keys.len() - 1, 0.0),
        };
        let f = f.clamp(0.0, 1.0);
        let f = f * f * (3.0 - 2.0 * f);
        let (ka, kb) = (&keys[a], &keys[b]);
        let mut out = BTreeMap::new();
        for name in ka.bones.keys().chain(kb.bones.keys()) {
            let x = ka.bones.get(name).copied().unwrap_or_default();
            let y = kb.bones.get(name).copied().unwrap_or_default();
            out.insert(name.clone(), [0, 1, 2].map(|i| x[i] + (y[i] - x[i]) * f));
        }
        (out, ka.lift + (kb.lift - ka.lift) * f)
    }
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

fn about(axis: [f32; 3], degrees: f32) -> Quat {
    let (s, c) = (degrees.to_radians() / 2.0).sin_cos();
    [axis[0] * s, axis[1] * s, axis[2] * s, c]
}

/// A turn of (degrees about forward, right, up), in the skeleton's space: about up last, as a heading.
fn character_turn(t: [f32; 3]) -> Quat {
    let (fwd, right, up) = (rig::to_skel([1.0, 0.0, 0.0]), rig::to_skel([0.0, 1.0, 0.0]), [0.0, 0.0, 1.0]);
    qmul(about(up, t[2]), qmul(about(right, t[1]), about(fwd, t[0])))
}

/// Every bone in the skeleton's space for these turns: each turned bone's own rotation takes the turn as seen in its rest
/// frame, so children follow and a turned parent carries its children's turns with it.
pub fn pose_of(skeleton: &Skeleton, turns: &BTreeMap<String, [f32; 3]>, lift: f32) -> Vec<Joint> {
    let mut out: Vec<Joint> = Vec::with_capacity(skeleton.local.len());
    for (i, local) in skeleton.local.iter().enumerate() {
        let mut local = *local;
        if let Some(t) = turns.get(&skeleton.names[i].to_ascii_lowercase()).or_else(|| turns.get(&skeleton.names[i])) {
            let rest = skeleton.rest[i].rotation;
            let delta = qmul(conj(rest), qmul(character_turn(*t), rest));
            local.rotation = qmul(local.rotation, delta);
        }
        if skeleton.names[i].eq_ignore_ascii_case("pelvis") {
            local.translation[2] += lift;
        }
        let joint = match usize::try_from(skeleton.parents[i]).ok().filter(|&p| p < i) {
            Some(p) => pose::compose(out[p], local),
            None => local,
        };
        out.push(joint);
    }
    out
}

/// The same turn on the other side: a mirror across the body's middle keeps a turn about the right axis and reverses the others.
pub fn mirrored(t: [f32; 3]) -> [f32; 3] {
    [-t[0], t[1], -t[2]]
}

// ---- Presets (original) ------------------------------------------------------------------------------------------------------

fn key(time: f32, lift: f32, bones: &[(&str, [f32; 3])]) -> Key {
    Key { time, lift, bones: bones.iter().map(|(n, t)| (n.to_string(), *t)).collect() }
}

/// A friendly wave with the right hand.
pub fn wave() -> Emote {
    let arm = |forearm: f32| -> Vec<(&'static str, [f32; 3])> {
        vec![("upperarm_r", [115.0, 0.0, 0.0]), ("lowerarm_r", [forearm, 0.0, 0.0]), ("head", [6.0, 0.0, -10.0]), ("spine_05", [3.0, 0.0, 0.0])]
    };
    Emote {
        format: FORMAT,
        name: "Hello There".into(),
        length: 1.6,
        looping: true,
        keys: vec![key(0.0, 0.0, &arm(30.0)), key(0.4, 0.0, &arm(-15.0)), key(0.8, 0.0, &arm(30.0)), key(1.2, 0.0, &arm(-15.0))],
    }
}

/// Both arms up and a bounce.
/// Block Bop: an original stiff-armed dance for blocky outfits. Straight arms swing forward and back in turn, the legs step
/// with them, the body bounces twice a swing and the head bobs.
pub fn block_bop() -> Emote {
    let swing = |time: f32, ahead: f32, lift: f32| {
        // `ahead` swings the right arm and left leg forward (and the others back) by that many degrees about the right axis.
        key(time, lift, &[
            ("upperarm_r", [0.0, ahead, 0.0]),
            ("upperarm_l", mirrored([0.0, -ahead, 0.0])),
            ("thigh_r", [0.0, -ahead * 0.6, 0.0]),
            ("thigh_l", mirrored([0.0, ahead * 0.6, 0.0])),
            ("head", [0.0, if lift < 0.0 { 10.0 } else { -4.0 }, 0.0]),
        ])
    };
    Emote {
        format: FORMAT,
        name: "Block Bop".into(),
        length: 1.2,
        looping: true,
        keys: vec![swing(0.0, 45.0, 0.0), swing(0.3, 0.0, -4.0), swing(0.6, -45.0, 0.0), swing(0.9, 0.0, -4.0)],
    }
}

/// Hoppin Dih: an original seated bounce. The body folds into an L in the air, legs held straight out in front and arms straight
/// out forward, and the whole body drops low and springs back up, twice a second.
pub fn hop() -> Emote {
    let l_sit = |time: f32, lift: f32| {
        key(time, lift, &[
            // Thighs swing forward to level; knees stay straight.
            ("thigh_r", [0.0, -90.0, 0.0]),
            ("thigh_l", mirrored([0.0, -90.0, 0.0])),
            ("calf_r", [0.0, 0.0, 0.0]),
            ("calf_l", mirrored([0.0, 0.0, 0.0])),
            // Arms forward and level, elbows straight.
            ("upperarm_r", [55.0, 0.0, -75.0]),
            ("upperarm_l", mirrored([55.0, 0.0, -75.0])),
            ("lowerarm_r", [0.0, 0.0, 0.0]),
            ("lowerarm_l", mirrored([0.0, 0.0, 0.0])),
            // Leaning back a little, as one sits.
            ("spine_03", [0.0, -10.0, 0.0]),
        ])
    };
    Emote { format: FORMAT, name: "Hoppin Dih".into(), length: 0.5, looping: true, keys: vec![l_sit(0.0, -70.0), l_sit(0.25, -15.0)] }
}

pub fn cheer() -> Emote {
    let pose = |up: f32, lift: f32, time: f32| {
        key(time, lift, &[
            ("upperarm_r", [up, 0.0, 0.0]),
            ("upperarm_l", mirrored([up, 0.0, 0.0])),
            ("lowerarm_r", [20.0, 0.0, 0.0]),
            ("lowerarm_l", mirrored([20.0, 0.0, 0.0])),
            ("spine_03", [0.0, -8.0, 0.0]),
            ("head", [0.0, -12.0, 0.0]),
            ("thigh_r", [0.0, lift * -2.5, 0.0]),
            ("thigh_l", [0.0, lift * -2.5, 0.0]),
            ("calf_r", [0.0, lift * 5.0, 0.0]),
            ("calf_l", [0.0, lift * 5.0, 0.0]),
        ])
    };
    Emote { format: FORMAT, name: "Victory Bounce".into(), length: 1.0, looping: true, keys: vec![pose(110.0, -6.0, 0.0), pose(140.0, 0.0, 0.5)] }
}

// ---- glTF -------------------------------------------------------------------------------------------------------------------

/// The emote as a glTF: the plain body skinned to the player skeleton (so any viewer shows it), and one animation that turns the
/// skeleton's bones (their local rotations, and the hips' place), sampled at 30 frames a second.
pub fn glb(emote: &Emote, skeleton: &Skeleton) -> Result<Vec<u8>, String> {
    let body = rig::fitted_body(skeleton);
    let (mut json, mut bin) = modeler::gltf_doc(&emote.name, &body, Some((skeleton, 8.0)))?;
    let frames = ((emote.length * SAMPLE_RATE).round() as usize).max(1) + 1;
    let times: Vec<f32> = (0..frames).map(|f| (f as f32 / SAMPLE_RATE).min(emote.length)).collect();
    let poses: Vec<Vec<Joint>> = times.iter().map(|&t| {
        let (turns, lift) = emote.at(t);
        pose_of(skeleton, &turns, lift)
    }).collect();
    // A joint's local transform in the pose: its parent's inverse times its own.
    let local = |pose: &[Joint], b: usize| match usize::try_from(skeleton.parents[b]).ok() {
        Some(p) => pose::compose(pose::inverse(pose[p]), pose[b]),
        None => pose[b],
    };
    let push = |bin: &mut Vec<u8>, bytes: Vec<u8>, json: &mut serde_json::Value, count: usize, kind: &str, minmax: Option<(f32, f32)>| -> usize {
        while bin.len() % 4 != 0 {
            bin.push(0);
        }
        let views = json["bufferViews"].as_array_mut().unwrap();
        views.push(serde_json::json!({ "buffer": 0, "byteOffset": bin.len(), "byteLength": bytes.len() }));
        let view = views.len() - 1;
        bin.extend_from_slice(&bytes);
        let accessors = json["accessors"].as_array_mut().unwrap();
        let mut a = serde_json::json!({ "bufferView": view, "componentType": 5126, "count": count, "type": kind });
        if let Some((lo, hi)) = minmax {
            a["min"] = serde_json::json!([lo]);
            a["max"] = serde_json::json!([hi]);
        }
        accessors.push(a);
        accessors.len() - 1
    };
    let input = push(&mut bin, times.iter().flat_map(|t| t.to_le_bytes()).collect(), &mut json, frames, "SCALAR", Some((0.0, emote.length)));
    let (mut samplers, mut channels) = (Vec::new(), Vec::new());
    // Every bone an emote key turns, and the hips (which may rise), with their children carried by the node tree.
    let mut animated: Vec<usize> = emote.keys.iter().flat_map(|k| k.bones.keys()).filter_map(|n| skeleton.index(n)).collect();
    animated.extend(skeleton.index("pelvis"));
    animated.sort_unstable();
    animated.dedup();
    for b in animated {
        let rotations: Vec<u8> = poses.iter().flat_map(|p| rig::gltf_rotation(local(p, b).rotation)).flat_map(f32::to_le_bytes).collect();
        let out = push(&mut bin, rotations, &mut json, frames, "VEC4", None);
        samplers.push(serde_json::json!({ "input": input, "output": out, "interpolation": "LINEAR" }));
        channels.push(serde_json::json!({ "sampler": samplers.len() - 1, "target": { "node": b, "path": "rotation" } }));
        if skeleton.names[b].eq_ignore_ascii_case("pelvis") {
            let places: Vec<u8> = poses.iter().flat_map(|p| rig::gltf_translation(local(p, b).translation)).flat_map(f32::to_le_bytes).collect();
            let out = push(&mut bin, places, &mut json, frames, "VEC3", None);
            samplers.push(serde_json::json!({ "input": input, "output": out, "interpolation": "LINEAR" }));
            channels.push(serde_json::json!({ "sampler": samplers.len() - 1, "target": { "node": b, "path": "translation" } }));
        }
    }
    json["animations"] = serde_json::json!([{ "name": emote.name, "samplers": samplers, "channels": channels }]);
    json["extras"] = serde_json::json!({ "retrora": { "kind": "emote", "loop": emote.looping, "length": emote.length } });
    modeler::pack_glb(&json, bin)
}

/// The pack: an emote that falls back to Dance Moves, its animation, an icon, and the song if there is one.
pub fn pack_files(emote: &Emote, skeleton: &Skeleton, description: &str, rarity: &str, icon: &Image, audio: Option<(&str, &[u8])>) -> Result<(pack::Meta, Vec<(String, Vec<u8>)>), String> {
    let mut payloads = vec![
        pack::Payload { kind: "gltf".into(), file: "emote.glb".into(), material: None },
        pack::Payload { kind: "icon".into(), file: "icon.png".into(), material: None },
    ];
    let mut files = vec![("emote.glb".to_string(), glb(emote, skeleton)?), ("icon.png".to_string(), icon.png()?)];
    if let Some((ext, data)) = audio {
        let file = format!("audio.{ext}");
        payloads.push(pack::Payload { kind: "audio".into(), file: file.clone(), material: None });
        files.push((file, data.to_vec()));
    }
    let meta = pack::Meta {
        format: pack::FORMAT,
        kind: "emote".into(),
        name: emote.name.trim().to_string(),
        description: description.trim().to_string(),
        rarity: rarity.to_string(),
        base: pack::default_base("emote").to_string(),
        template: None,
        everyone: false,
        payloads,
    };
    Ok((meta, files))
}

// ---- The page ----------------------------------------------------------------------------------------------------------------

/// Bones grouped for the list, as (group, bones).
const GROUPS: [(&str, &[&str]); 5] = [
    ("Body", &["pelvis", "spine_01", "spine_02", "spine_03", "spine_04", "spine_05"]),
    ("Head", &["neck_01", "neck_02", "head"]),
    ("Right arm", &["clavicle_r", "upperarm_r", "lowerarm_r", "hand_r"]),
    ("Left arm", &["clavicle_l", "upperarm_l", "lowerarm_l", "hand_l"]),
    ("Legs", &["thigh_r", "calf_r", "foot_r", "thigh_l", "calf_l", "foot_l"]),
];

pub struct EmoteMaker {
    emote: Emote,
    path: Option<std::path::PathBuf>,
    looked: bool,
    skeleton: Option<Skeleton>,
    body: Vec<(Shape, Mesh, Vec<rig::Influence>)>,
    bone: String,
    time: f32,
    playing: bool,
    camera: Camera,
    view: Option<egui::TextureHandle>,
    frame: Option<modeler::Frame>,
    side: usize,
    undo: Vec<Emote>,
    committed: Emote,
    description: String,
    rarity: String,
    audio: Option<(String, Vec<u8>)>,
    /// The song, ready to play in time with the emote (`None`: no song, or Windows could not open it).
    song: Option<crate::song::Song>,
    /// Whether the song is playing now, to start and stop it only when that changes.
    song_playing: bool,
    /// Whose body the emote plays on: the plain body, or a model's name.
    body_name: String,
    model_wanted: bool,
}

impl Default for EmoteMaker {
    fn default() -> Self {
        let emote = wave();
        Self {
            committed: emote.clone(),
            emote,
            path: None,
            looked: false,
            skeleton: None,
            body: Vec::new(),
            bone: "upperarm_r".into(),
            time: 0.0,
            playing: true,
            camera: Camera { yaw: 0.35, pitch: -0.1, reach: 105.0, target: [0.0, 0.0, 100.0] },
            view: None,
            frame: None,
            side: 480,
            undo: Vec::new(),
            description: String::new(),
            rarity: "rare".into(),
            audio: None,
            body_name: String::new(),
            model_wanted: false,
            song: None,
            song_playing: false,
        }
    }
}

/// Shapes with their meshes and what each vertex follows, ready to pose.
/// A shop-style icon: the outfit posed at `time` in the emote, three-quarter from the side, on a rarity-coloured backdrop that
/// fades from a bright middle to a dark edge.
pub fn shop_icon(emote: &Emote, skeleton: &Skeleton, outfit: Vec<Shape>, smooth: f32, time: f32, rarity: &str) -> Image {
    let body = bind(skeleton, outfit, smooth);
    let (turns, lift) = emote.at(time);
    let joints = pose_of(skeleton, &turns, lift);
    let shapes: Vec<(Shape, Mesh)> = body.iter().map(|(s, m, b)| (s.clone(), rig::posed(m, b, skeleton, &joints))).collect();
    let size = 256;
    let img = modeler::render(&shapes, None, None, &Camera { yaw: 0.9, pitch: -0.12, reach: 112.0, target: [0.0, 0.0, 92.0] }, size).image;
    let (light, dark): ([f32; 3], [f32; 3]) = match rarity {
        "legendary" => ([240.0, 160.0, 70.0], [110.0, 50.0, 20.0]),
        "epic" => ([200.0, 110.0, 250.0], [60.0, 20.0, 110.0]),
        "uncommon" => ([120.0, 220.0, 90.0], [30.0, 90.0, 30.0]),
        _ => ([90.0, 190.0, 250.0], [20.0, 60.0, 130.0]),
    };
    let mut rgba = img.rgba.clone();
    for (i, px) in rgba.chunks_exact_mut(4).enumerate() {
        let (x, y) = ((i % img.w) as f32 / img.w as f32 - 0.5, (i / img.w) as f32 / img.h as f32 - 0.45);
        let t = ((x * x + y * y).sqrt() / 0.7).min(1.0);
        let a = px[3] as f32 / 255.0;
        for c in 0..3 {
            let bg = light[c] + (dark[c] - light[c]) * t;
            px[c] = (px[c] as f32 * a + bg * (1.0 - a)) as u8;
        }
        px[3] = 255;
    }
    Image { rgba, ..img }
}

fn bind(skeleton: &Skeleton, shapes: Vec<Shape>, smooth: f32) -> Vec<(Shape, Mesh, Vec<rig::Influence>)> {
    shapes
        .into_iter()
        .map(|s| {
            let m = modeler::mesh(&s);
            let b = rig::bindings(skeleton, &s, &m, smooth);
            (s, m, b)
        })
        .collect()
}

impl EmoteMaker {
    /// Starts the song where the emote is when the emote starts playing, and stops it when the emote stops (paused, dragged along
    /// the time line, or a key picked).
    fn sync_song(&mut self, status: &mut String) {
        let Some(song) = &self.song else {
            self.song_playing = false;
            return;
        };
        match (self.playing, self.song_playing) {
            (true, false) => {
                if self.time < song.seconds() {
                    match song.play_from(self.time) {
                        Ok(()) => self.song_playing = true,
                        Err(e) => {
                            *status = format!("The song stopped: {e}");
                            self.song = None;
                        }
                    }
                } else {
                    // The emote runs on past the song's end: silence until the loop comes round.
                    self.song_playing = true;
                }
            }
            (false, true) => {
                song.pause();
                self.song_playing = false;
            }
            _ => {}
        }
    }

    /// The Model Maker's model was asked for (the app hands it over with `use_model`).
    pub fn take_model_request(&mut self) -> bool {
        std::mem::take(&mut self.model_wanted)
    }

    /// Dances on a Model Maker project instead of the plain body: an outfit, posed through the same bones and joint smoothing it
    /// is rigged with (a model that is not rigged yet follows the nearest bones, as rigging it would).
    pub fn use_model(&mut self, project: &modeler::Project, status: &mut String) {
        let Some(skeleton) = &self.skeleton else { return };
        if modeler::space(&project.kind) != modeler::Space::Worn {
            *status = format!("{} is a {}: only an outfit dances. Pickaxes, gliders and back blings go with one.", project.name, project.kind);
            return;
        }
        if project.shapes.is_empty() {
            *status = "That model has no shapes yet.".into();
            return;
        }
        self.body = bind(skeleton, project.shapes.clone(), project.smooth);
        self.body_name = project.name.clone();
        *status = format!("The emote plays on {} ({} shapes).", project.name, project.shapes.len());
    }

    fn open_model(&mut self, path: &std::path::Path, status: &mut String) {
        match std::fs::read_to_string(path).map_err(|e| e.to_string()).and_then(|t| serde_json::from_str::<modeler::Project>(&t).map_err(|e| format!("That is not a Model Maker project: {e}"))) {
            Ok(p) => self.use_model(&p, status),
            Err(e) => *status = e,
        }
    }

    fn open_paks(&mut self, folder: &std::path::Path, status: &mut String) {
        let skeleton = match crate::paks::Paks::open(folder).map(|p| Skeleton::read(&p)) {
            Ok(Some(s)) => s,
            Ok(None) => return *status = "That build has no player skeleton the Emote Maker can read.".into(),
            Err(e) => return *status = e,
        };
        self.body = bind(&skeleton, rig::fitted_body(&skeleton), 8.0);
        self.skeleton = Some(skeleton);
        // Screenshot runs (`RETRORA_CREATOR_EMOTE_MODEL=<project .rmodel.json>`): the emote on that model.
        if let Some(path) = std::env::var_os("RETRORA_CREATOR_EMOTE_MODEL") {
            self.open_model(std::path::Path::new(&path), status);
        }
        // Screenshot runs (`RETRORA_CREATOR_EMOTE=wave|cheer`, at `RETRORA_CREATOR_EMOTE_TIME` seconds).
        if let Ok(name) = std::env::var("RETRORA_CREATOR_EMOTE") {
            self.emote = if name.eq_ignore_ascii_case("cheer") {
                cheer()
            } else if name.eq_ignore_ascii_case("bop") {
                block_bop()
            } else if name.eq_ignore_ascii_case("hop") {
                hop()
            } else {
                wave()
            };
            self.time = std::env::var("RETRORA_CREATOR_EMOTE_TIME").ok().and_then(|t| t.parse().ok()).unwrap_or(0.0);
            self.playing = false;
        }
    }

    pub fn show(&mut self, ui: &mut egui::Ui, status: &mut String) {
        heading(ui, "Emote Maker", "Pose the player at keyframes and play it back. Right-drag to turn the view, scroll to zoom, click a body part to pick its bone.");
        if !self.looked {
            self.looked = true;
            if let Some(folder) = crate::paks::find_181() {
                self.open_paks(&folder, status);
            }
        }
        if self.skeleton.is_none() {
            modeler::panel(ui, "Your 1.8.1 build", |ui| {
                ui.label(RichText::new("The Emote Maker poses the player skeleton from the 1.8.1 build you installed with Retrora. Nothing is copied out of it.").color(TEXT_DIM));
                if ui.button("Choose the build's folder...").clicked() {
                    if let Some(folder) = rfd::FileDialog::new().pick_folder().and_then(|f| crate::paks::paks_beside(&f)) {
                        self.open_paks(&folder, status);
                    }
                }
            });
            return;
        }
        if self.playing {
            let before = self.time;
            self.time = (self.time + ui.input(|i| i.stable_dt).min(0.1)) % self.emote.length.max(0.01);
            // The loop came round: the song starts again with it.
            if self.time < before && self.song_playing {
                self.song_playing = false;
            }
            ui.ctx().request_repaint();
        }
        self.sync_song(status);
        let height = ui.available_height();
        ui.horizontal_top(|ui| {
            ui.allocate_ui_with_layout(egui::vec2(190.0, height), egui::Layout::top_down(egui::Align::Min), |ui| {
                ui.set_width(190.0);
                self.bone_list(ui, height);
            });
            ui.add_space(10.0);
            let side = ((ui.available_width() - 320.0).min(height - 110.0).max(240.0)) as usize;
            self.side = side;
            ui.allocate_ui_with_layout(egui::vec2(side as f32, height), egui::Layout::top_down(egui::Align::Min), |ui| {
                self.viewport(ui);
                self.timeline(ui);
            });
            ui.add_space(10.0);
            ui.allocate_ui_with_layout(egui::vec2(300.0, height), egui::Layout::top_down(egui::Align::Min), |ui| {
                ui.set_width(300.0);
                egui::ScrollArea::vertical().id_salt("emote-side").max_height(height).auto_shrink(false).show(ui, |ui| {
                    self.body_panel(ui, status);
                    self.bone_panel(ui);
                    self.save(ui, status);
                });
            });
        });
        if !ui.input(|i| i.pointer.any_down()) && self.emote != self.committed {
            if self.undo.len() >= 64 {
                self.undo.remove(0);
            }
            self.undo.push(std::mem::replace(&mut self.committed, self.emote.clone()));
        }
    }

    fn body_panel(&mut self, ui: &mut egui::Ui, status: &mut String) {
        let (mut plain, mut open) = (false, false);
        modeler::panel(ui, "Plays on", |ui| {
            let who = if self.body_name.is_empty() { "the plain body".to_string() } else { self.body_name.clone() };
            ui.label(RichText::new(who).strong());
            ui.horizontal(|ui| {
                plain = ui.add_enabled(!self.body_name.is_empty(), egui::Button::new("Plain body")).clicked();
                if ui.button("Model Maker's model").on_hover_text("The outfit open in the Model Maker now").clicked() {
                    self.model_wanted = true;
                }
                open = ui.button("Open a model...").clicked();
            });
            ui.label(RichText::new("Only the preview and icon change: the pack's animation is on the skeleton, so it plays on any outfit.").color(TEXT_DIM).size(12.0));
        });
        if let (true, Some(skeleton)) = (plain, &self.skeleton) {
            self.body = bind(skeleton, rig::fitted_body(skeleton), 8.0);
            self.body_name.clear();
        }
        if open {
            if let Some(path) = rfd::FileDialog::new().add_filter("Model", &["json"]).pick_file() {
                self.open_model(&path, status);
            }
        }
    }

    fn bone_list(&mut self, ui: &mut egui::Ui, height: f32) {
        let keyed: Vec<&String> = self.emote.keys.iter().flat_map(|k| k.bones.keys()).collect();
        egui::ScrollArea::vertical().id_salt("emote-bones").max_height(height).auto_shrink(false).show(ui, |ui| {
            for (group, bones) in GROUPS {
                ui.label(RichText::new(group).color(TEXT_DIM).size(12.0));
                for bone in bones {
                    let text = format!("{bone}{}", if keyed.iter().any(|k| k.eq_ignore_ascii_case(bone)) { "  •" } else { "" });
                    if ui.add_sized([176.0, 20.0], egui::Button::selectable(self.bone == *bone, text)).clicked() {
                        self.bone = bone.to_string();
                    }
                }
                ui.add_space(4.0);
            }
        });
    }

    fn viewport(&mut self, ui: &mut egui::Ui) {
        let side = self.side;
        let (rect, response) = ui.allocate_exact_size(egui::vec2(side as f32, side as f32), egui::Sense::click_and_drag());
        if response.dragged_by(egui::PointerButton::Secondary) || response.dragged_by(egui::PointerButton::Primary) {
            let d = response.drag_delta();
            self.camera.yaw -= d.x * 0.012;
            self.camera.pitch = (self.camera.pitch - d.y * 0.008).clamp(-1.4, 1.4);
        }
        if response.hovered() {
            let scroll = ui.input(|i| i.smooth_scroll_delta.y);
            if scroll != 0.0 {
                self.camera.reach = (self.camera.reach * (-scroll * 0.002).exp()).clamp(30.0, 300.0);
            }
        }
        let Some(skeleton) = &self.skeleton else { return };
        let (turns, lift) = self.emote.at(self.time);
        let joints = pose_of(skeleton, &turns, lift);
        let shapes: Vec<(Shape, Mesh)> = self.body.iter().map(|(s, m, b)| (s.clone(), rig::posed(m, b, skeleton, &joints))).collect();
        // A click on a body part picks the bone it hangs from.
        if response.clicked() {
            if let (Some(p), Some(frame)) = (response.interact_pointer_pos(), &self.frame) {
                let (x, y) = ((p.x - rect.min.x) as usize, (p.y - rect.min.y) as usize);
                if let Some(&id) = frame.ids.get(y * side + x).filter(|&&id| id >= 0) {
                    if let Some(bone) = self.body.get(id as usize).and_then(|b| b.0.bone.clone()) {
                        self.bone = bone;
                    }
                }
            }
        }
        let frame = modeler::render(&shapes, None, None, &self.camera, side);
        let image = egui::ColorImage::from_rgba_unmultiplied([side, side], &frame.image.rgba);
        match &mut self.view {
            Some(h) => h.set(image, egui::TextureOptions::LINEAR),
            None => self.view = Some(ui.ctx().load_texture("emote-view", image, egui::TextureOptions::LINEAR)),
        }
        self.frame = Some(frame);
        let painter = ui.painter_at(rect);
        painter.rect_filled(rect, 6.0, SURFACE_HIGH);
        if let Some(h) = &self.view {
            painter.image(h.id(), rect, egui::Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(1.0, 1.0)), Color32::WHITE);
        }
        painter.rect_stroke(rect, 6.0, egui::Stroke::new(1.0, OUTLINE), egui::StrokeKind::Inside);
    }

    fn key_here(&self) -> Option<usize> {
        self.emote.keys.iter().position(|k| (k.time - self.time).abs() < 0.02)
    }

    fn timeline(&mut self, ui: &mut egui::Ui) {
        ui.add_space(4.0);
        ui.horizontal(|ui| {
            if ui.button(if self.playing { "Pause" } else { "Play" }).clicked() {
                self.playing = !self.playing;
            }
            ui.spacing_mut().slider_width = (self.side as f32 - 150.0).max(80.0);
            if ui.add(egui::Slider::new(&mut self.time, 0.0..=self.emote.length).suffix(" s").max_decimals(2)).changed() {
                self.playing = false;
            }
        });
        // The keys as marks along the time line; click one to go there.
        let (rect, response) = ui.allocate_exact_size(egui::vec2(self.side as f32, 18.0), egui::Sense::click());
        let painter = ui.painter_at(rect);
        painter.rect_filled(rect, 3.0, SURFACE_HIGH);
        let x_of = |t: f32| rect.min.x + 6.0 + (rect.width() - 12.0) * t / self.emote.length.max(0.01);
        for k in &self.emote.keys {
            let on = (k.time - self.time).abs() < 0.02;
            painter.circle_filled(egui::pos2(x_of(k.time), rect.center().y), if on { 6.0 } else { 4.5 }, if on { ACCENT } else { Color32::from_rgb(200, 170, 80) });
        }
        painter.line_segment([egui::pos2(x_of(self.time), rect.min.y), egui::pos2(x_of(self.time), rect.max.y)], egui::Stroke::new(1.5, Color32::WHITE));
        if let (true, Some(p)) = (response.clicked(), response.interact_pointer_pos()) {
            if let Some(k) = self.emote.keys.iter().min_by(|a, b| (x_of(a.time) - p.x).abs().total_cmp(&(x_of(b.time) - p.x).abs())) {
                self.time = k.time;
                self.playing = false;
            }
        }
        ui.horizontal(|ui| {
            match self.key_here() {
                Some(i) => {
                    if ui.button(RichText::new("Delete this key").color(DANGER)).clicked() && self.emote.keys.len() > 1 {
                        self.emote.keys.remove(i);
                    }
                }
                None => {
                    if ui.button("Add a key here").clicked() {
                        self.add_key();
                    }
                }
            }
            ui.label(RichText::new("Length").color(TEXT_DIM));
            ui.add(egui::DragValue::new(&mut self.emote.length).range(0.2..=30.0).speed(0.05).suffix(" s"));
            ui.checkbox(&mut self.emote.looping, "Loop");
        });
    }

    /// A key at the current time, holding the pose shown there.
    fn add_key(&mut self) -> usize {
        if let Some(i) = self.key_here() {
            return i;
        }
        let (bones, lift) = self.emote.at(self.time);
        self.emote.keys.push(Key { time: self.time, bones, lift });
        self.emote = std::mem::replace(&mut self.emote, wave()).sorted();
        self.key_here().unwrap_or(0)
    }

    fn bone_panel(&mut self, ui: &mut egui::Ui) {
        let bone = self.bone.clone();
        let (now, lift_now) = self.emote.at(self.time);
        let mut turn = now.get(&bone).copied().unwrap_or_default();
        let mut lift = lift_now;
        let (mut changed, mut lift_changed, mut mirror, mut reset) = (false, false, false, false);
        modeler::panel(ui, &format!("Bone: {bone}"), |ui| {
            ui.label(RichText::new(if self.key_here().is_some() { "Editing the key at this time." } else { "A change here adds a key at this time." }).color(TEXT_DIM).size(12.0));
            for (i, label) in ["Roll (about forward)", "Bend (about right)", "Turn (about up)"].iter().enumerate() {
                changed |= ui.add(egui::Slider::new(&mut turn[i], -180.0..=180.0).text(*label).suffix("°")).changed();
            }
            if bone == "pelvis" {
                lift_changed = ui.add(egui::Slider::new(&mut lift, -60.0..=40.0).text("Hips up/down").suffix(" cm")).changed();
            }
            ui.horizontal(|ui| {
                mirror = ui.button("Copy to the other side").on_hover_text("This bone's pose, mirrored, onto the other side's bone at this key").clicked();
                reset = ui.button("Reset bone").clicked();
            });
        });
        if changed || lift_changed || mirror || reset {
            let i = self.add_key();
            let key = &mut self.emote.keys[i];
            if changed {
                key.bones.insert(bone.clone(), turn);
            }
            if lift_changed {
                key.lift = lift;
            }
            if reset {
                key.bones.remove(&bone);
            }
            if mirror {
                let other = rig::mirror_name(&bone);
                if other != bone {
                    key.bones.insert(other, mirrored(turn));
                }
            }
        }
    }

    fn save(&mut self, ui: &mut egui::Ui, status: &mut String) {
        let mut undo = false;
        let mut preset = None;
        modeler::panel(ui, "Emote", |ui| {
            ui.horizontal(|ui| {
                ui.label(RichText::new("Name").color(TEXT_DIM));
                ui.add(egui::TextEdit::singleline(&mut self.emote.name).desired_width(200.0));
            });
            ui.horizontal(|ui| {
                ui.label(RichText::new("Start from").color(TEXT_DIM));
                if ui.button("Wave").clicked() {
                    preset = Some(wave());
                }
                if ui.button("Block Bop").clicked() {
                    preset = Some(block_bop());
                }
                if ui.button("Hoppin Dih").clicked() {
                    preset = Some(hop());
                }
                if ui.button("Cheer").clicked() {
                    preset = Some(cheer());
                }
                if ui.button("Still").clicked() {
                    preset = Some(Emote { format: FORMAT, name: "My Emote".into(), length: 2.0, looping: true, keys: vec![Key::default()] });
                }
            });
            ui.horizontal(|ui| {
                if ui.button("Open...").clicked() {
                    if let Some(path) = rfd::FileDialog::new().add_filter("Emote", &["json"]).pick_file() {
                        match std::fs::read_to_string(&path).map_err(|e| e.to_string()).and_then(|t| serde_json::from_str::<Emote>(&t).map_err(|e| format!("That is not an emote: {e}"))) {
                            Ok(e) => {
                                self.emote = e.sorted();
                                *status = format!("Opened {}.", path.display());
                                self.path = Some(path);
                            }
                            Err(e) => *status = e,
                        }
                    }
                }
                if ui.button("Save...").clicked() {
                    if let Some(path) = rfd::FileDialog::new().add_filter("Emote", &["json"]).set_file_name(format!("{}.remote.json", modeler::file_stem(&self.emote.name))).save_file() {
                        *status = match serde_json::to_string_pretty(&self.emote).map_err(|e| e.to_string()).and_then(|t| std::fs::write(&path, t).map_err(|e| e.to_string())) {
                            Ok(()) => format!("Saved {}.", path.display()),
                            Err(e) => format!("Could not save: {e}"),
                        };
                        self.path = Some(path);
                    }
                }
                if ui.button("Export .glb...").on_hover_text("The animation on the player skeleton, for Blender and other tools").clicked() {
                    if let Some(skeleton) = &self.skeleton {
                        match glb(&self.emote, skeleton) {
                            Ok(data) => {
                                if let Some(path) = rfd::FileDialog::new().add_filter("glTF", &["glb"]).set_file_name(format!("{}.glb", modeler::file_stem(&self.emote.name))).save_file() {
                                    *status = match std::fs::write(&path, data) {
                                        Ok(()) => format!("Exported {}.", path.display()),
                                        Err(e) => format!("Could not save: {e}"),
                                    };
                                }
                            }
                            Err(e) => *status = e,
                        }
                    }
                }
                undo = ui.add_enabled(!self.undo.is_empty(), egui::Button::new("Undo")).clicked();
            });
        });
        if let Some(e) = preset {
            self.emote = e;
            self.time = 0.0;
            self.playing = true;
        }
        if undo {
            if let Some(e) = self.undo.pop() {
                self.committed = e.clone();
                self.emote = e;
            }
        }
        modeler::panel(ui, "Save as a pack", |ui| {
            ui.horizontal(|ui| {
                ui.label(RichText::new("Rarity").color(TEXT_DIM));
                egui::ComboBox::from_id_salt("emote-rarity").selected_text(&self.rarity).show_ui(ui, |ui| {
                    for r in pack::RARITIES {
                        ui.selectable_value(&mut self.rarity, r.to_string(), r);
                    }
                });
            });
            ui.add(egui::TextEdit::multiline(&mut self.description).hint_text("Description (optional)").desired_rows(2).desired_width(f32::INFINITY));
            ui.horizontal(|ui| {
                ui.label(RichText::new("Song").color(TEXT_DIM));
                if ui.button("Choose...").on_hover_text("MP3, Ogg, WAV, FLAC or M4A, up to 64 MB").clicked() {
                    if let Some(path) = rfd::FileDialog::new().add_filter("Audio", &pack::AUDIO_EXTENSIONS).pick_file() {
                        match std::fs::read(&path) {
                            Ok(data) if pack::audio_format(&data).is_some() && data.len() <= pack::MAX_AUDIO_BYTES => {
                                let ext = path.extension().map(|e| e.to_string_lossy().to_ascii_lowercase()).unwrap_or_default();
                                // The pack takes it either way; the app plays what Windows can.
                                self.song_playing = false;
                                self.song = match crate::song::Song::open(&ext, &data) {
                                    Ok(song) => {
                                        *status = format!("The song plays with the emote ({:.1} s). Press Play.", song.seconds());
                                        Some(song)
                                    }
                                    Err(e) => {
                                        *status = format!("{e} It still goes in the pack.");
                                        None
                                    }
                                };
                                self.audio = Some((ext, data));
                            }
                            Ok(_) => *status = "That file is not MP3, Ogg, WAV, FLAC or M4A audio, or is over 64 MB.".into(),
                            Err(e) => *status = format!("Could not read it: {e}"),
                        }
                    }
                }
                match &self.audio {
                    Some((ext, data)) => {
                        ui.label(RichText::new(format!("{ext}, {} KB", data.len() / 1024)).color(TEXT_DIM).size(12.0));
                        if let Some(song) = &self.song {
                            if ui.small_button("Fit length").on_hover_text(format!("Make the emote as long as the song ({:.1} s)", song.seconds())).clicked() {
                                self.emote.length = song.seconds().clamp(0.2, 30.0);
                            }
                        }
                        if ui.small_button("Clear").clicked() {
                            self.audio = None;
                            self.song = None;
                            self.song_playing = false;
                        }
                    }
                    None => {
                        ui.label(RichText::new("none").color(TEXT_DIM).size(12.0));
                    }
                }
            });
            ui.label(RichText::new("The pack carries the animation as glTF (and the song). Games that cannot play it yet show Dance Moves instead.").color(TEXT_DIM).size(12.0));
            let ok = !self.emote.name.trim().is_empty() && self.emote.name.chars().count() <= 40;
            ui.label(RichText::new(if ok { "Ready." } else { "The name needs 1 to 40 characters." }).color(if ok { OK } else { DANGER }));
            if ui.add_enabled(ok, egui::Button::new(RichText::new("Save emote pack...").strong()).fill(ACCENT)).clicked() {
                if let Some(skeleton) = &self.skeleton {
                    let icon = self.icon(skeleton);
                    let audio = self.audio.as_ref().map(|(e, d)| (e.as_str(), d.as_slice()));
                    match pack_files(&self.emote, skeleton, &self.description, &self.rarity, &icon, audio) {
                        Ok((meta, files)) => {
                            if let Some(path) = rfd::FileDialog::new().add_filter("Retrora pack", &["zip"]).set_file_name(format!("{}.zip", modeler::file_stem(&meta.name))).save_file() {
                                *status = match pack::write(&path, &meta, &files) {
                                    Ok(()) => format!("Saved {}. Upload it at admin.retrora.org > Cosmetics.", path.display()),
                                    Err(e) => e,
                                };
                            }
                        }
                        Err(e) => *status = e,
                    }
                }
            }
        });
    }

    /// The icon: the body at the emote's middle, from the front.
    fn icon(&self, skeleton: &Skeleton) -> Image {
        let (turns, lift) = self.emote.at(self.emote.length / 2.0);
        let joints = pose_of(skeleton, &turns, lift);
        let shapes: Vec<(Shape, Mesh)> = self.body.iter().map(|(s, m, b)| (s.clone(), rig::posed(m, b, skeleton, &joints))).collect();
        modeler::render(&shapes, None, None, &Camera { yaw: 0.3, pitch: -0.1, reach: 110.0, target: [0.0, 0.0, 100.0] }, 256).image
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keys_blend_and_a_loop_comes_back_round() {
        let e = Emote {
            format: FORMAT,
            name: "T".into(),
            length: 2.0,
            looping: true,
            keys: vec![key(0.0, 0.0, &[("head", [0.0, 0.0, 0.0])]), key(1.0, 10.0, &[("head", [0.0, 0.0, 90.0])])],
        };
        assert_eq!(e.at(1.0).0["head"], [0.0, 0.0, 90.0]);
        assert!((e.at(0.5).0["head"][2] - 45.0).abs() < 1e-3, "half way, smoothly");
        assert!((e.at(1.5).0["head"][2] - 45.0).abs() < 1e-3, "and back round to the first key");
        assert!((e.at(2.0).0["head"][2]).abs() < 1e-3, "the loop's end is its start");
        assert!((e.at(1.0).1 - 10.0).abs() < 1e-3);
    }

    #[test]
    fn a_turn_moves_the_bone_and_its_children_and_mirrors_to_the_other_side() {
        let s = rig::tests::skeleton();
        let rest = pose_of(&s, &BTreeMap::new(), 0.0);
        for (a, b) in rest.iter().zip(&s.rest) {
            assert!((0..3).all(|k| (a.translation[k] - b.translation[k]).abs() < 1e-3), "no turns is the rest pose");
        }
        // The wave lifts the right hand above the head; the left stays down.
        let (turns, lift) = wave().at(0.0);
        let p = pose_of(&s, &turns, lift);
        let z = |name: &str| rig::to_model(p[s.index(name).unwrap()].translation)[2];
        assert!(z("hand_r") > z("head"), "right hand {} head {}", z("hand_r"), z("head"));
        assert!((z("hand_l") - rig::to_model(s.rest[s.index("hand_l").unwrap()].translation)[2]).abs() < 1e-3);
        // Mirrored, the same turn on the left lifts the left hand the same height.
        let mut both = BTreeMap::new();
        both.insert("upperarm_r".to_string(), [115.0, 0.0, 0.0]);
        both.insert("upperarm_l".to_string(), mirrored([115.0, 0.0, 0.0]));
        let m = pose_of(&s, &both, 0.0);
        let (r, l) = (rig::to_model(m[s.index("hand_r").unwrap()].translation), rig::to_model(m[s.index("hand_l").unwrap()].translation));
        assert!((r[2] - l[2]).abs() < 1e-3 && (r[1] + l[1]).abs() < 1e-3, "{r:?} {l:?}");
        // The hips rise with the lift.
        let up = pose_of(&s, &BTreeMap::new(), 7.0);
        assert!((up[s.index("pelvis").unwrap()].translation[2] - s.rest[s.index("pelvis").unwrap()].translation[2] - 7.0).abs() < 1e-3);
    }

    #[test]
    fn an_emote_plays_on_a_model_and_a_pickaxe_is_refused() {
        let mut maker = EmoteMaker { skeleton: Some(rig::tests::skeleton()), ..Default::default() };
        let mut status = String::new();
        let shapes = modeler::ronin(maker.skeleton.as_ref());
        let outfit = modeler::Project { format: modeler::PROJECT_FORMAT, name: "Nightglass Ronin".into(), kind: "outfit".into(), rig: true, smooth: 8.0, shapes: shapes.clone() };
        maker.use_model(&outfit, &mut status);
        assert_eq!((maker.body.len(), maker.body_name.as_str()), (shapes.len(), "Nightglass Ronin"), "{status}");
        // The coat's tail follows the leg it hangs behind: the emote moves it.
        let s = maker.skeleton.as_ref().unwrap();
        let tail = maker.body.iter().find(|b| b.0.name == "Coat tail").unwrap();
        let mut turns = BTreeMap::new();
        turns.insert("thigh_r".to_string(), [0.0, -70.0, 0.0]);
        let moved = rig::posed(&tail.1, &tail.2, s, &pose_of(s, &turns, 0.0));
        assert!(moved.positions.iter().zip(&tail.1.positions).any(|(a, b)| (a[0] - b[0]).abs() > 5.0));
        let pickaxe = modeler::Project { kind: "pickaxe".into(), name: "Pick".into(), ..outfit };
        maker.use_model(&pickaxe, &mut status);
        assert!(status.contains("only an outfit dances"), "{status}");
        assert_eq!(maker.body_name, "Nightglass Ronin", "the outfit stays");
    }

    #[test]
    fn block_bop_swings_straight_arms_in_turn() {
        let s = rig::tests::skeleton();
        let e = block_bop();
        let place = |t: f32, bone: &str| {
            let (turns, lift) = e.at(t);
            rig::to_model(pose_of(&s, &turns, lift)[s.index(bone).unwrap()].translation)
        };
        // One hand is ahead of the other, then the other way round half a loop later.
        let (r0, l0) = (place(0.0, "hand_r")[0], place(0.0, "hand_l")[0]);
        let (r1, l1) = (place(0.6, "hand_r")[0], place(0.6, "hand_l")[0]);
        assert!((r0 - l0).abs() > 15.0 && (r1 - l1).abs() > 15.0, "{r0} {l0} / {r1} {l1}");
        assert!((r0 - l0).signum() != (r1 - l1).signum(), "the arms swap");
        // The elbows stay straight: no forearm turns at all.
        assert!(e.keys.iter().all(|k| !k.bones.contains_key("lowerarm_r") && !k.bones.contains_key("lowerarm_l")));
        // It bounces down between swings and loops.
        assert!(place(0.3, "pelvis")[2] < place(0.0, "pelvis")[2] - 3.0);
        assert!((place(1.2, "pelvis")[2] - place(0.0, "pelvis")[2]).abs() < 1e-3);
    }

    /// Frames of an emote on a Model Maker project, as numbered PNGs in `RETRORA_CREATOR_FRAMES` (an absolute folder), for a
    /// preview video: `RETRORA_CREATOR_FRAMES_EMOTE` (hop, bop, wave, cheer) on `RETRORA_CREATOR_FRAMES_MODEL` (a .rmodel.json),
    /// 30 frames a second, two loops, rigged to this PC's 1.8.1 skeleton.
    #[test]
    #[ignore]
    fn write_emote_frames() {
        let Some(out) = std::env::var_os("RETRORA_CREATOR_FRAMES") else { return };
        let out = std::path::PathBuf::from(out);
        let paks = crate::paks::Paks::open(&crate::paks::find_181().expect("an installed 1.8.1")).unwrap();
        let s = Skeleton::read(&paks).unwrap();
        let e = match std::env::var("RETRORA_CREATOR_FRAMES_EMOTE").unwrap_or_default().as_str() {
            "bop" => block_bop(),
            "wave" => wave(),
            "cheer" => cheer(),
            _ => hop(),
        };
        let model: modeler::Project = serde_json::from_str(&std::fs::read_to_string(std::env::var("RETRORA_CREATOR_FRAMES_MODEL").unwrap()).unwrap()).unwrap();
        let body = bind(&s, model.shapes.clone(), model.smooth);
        std::fs::create_dir_all(&out).unwrap();
        let camera = Camera { yaw: 0.45, pitch: -0.08, reach: 115.0, target: [0.0, 0.0, 95.0] };
        let frames = (e.length * 30.0 * 2.0).round() as usize;
        for f in 0..frames {
            let (turns, lift) = e.at(f as f32 / 30.0);
            let joints = pose_of(&s, &turns, lift);
            let shapes: Vec<(Shape, Mesh)> = body.iter().map(|(sh, m, b)| (sh.clone(), rig::posed(m, b, &s, &joints))).collect();
            let img = modeler::render(&shapes, None, None, &camera, 540).image;
            // A dark backdrop instead of see-through, as a video has no alpha.
            let mut rgba = img.rgba.clone();
            for px in rgba.chunks_exact_mut(4) {
                let a = px[3] as u32;
                for (c, bg) in px.iter_mut().take(3).zip([20u32, 22, 32]) {
                    *c = ((*c as u32 * a + bg * (255 - a)) / 255) as u8;
                }
                px[3] = 255;
            }
            std::fs::write(out.join(format!("frame{f:04}.png")), Image { rgba, ..img }.png().unwrap()).unwrap();
        }
    }

    #[test]
    fn a_shop_icon_is_opaque_and_shows_the_outfit() {
        let s = rig::tests::skeleton();
        let icon = shop_icon(&hop(), &s, modeler::cold_block(Some(&s)), 8.0, 0.25, "epic");
        assert!(icon.rgba.chunks_exact(4).all(|p| p[3] == 255), "no see-through pixels");
        // The middle is the outfit, not the backdrop: some pixels differ a lot from the corner.
        let corner = &icon.rgba[0..3];
        assert!(icon.rgba.chunks_exact(4).filter(|p| p.iter().zip(corner).take(3).any(|(a, b)| a.abs_diff(*b) > 60)).count() > 2000);
    }

    #[test]
    fn hop_off_sits_in_an_l_and_bounces_low_to_high() {
        let s = rig::tests::skeleton();
        let e = hop();
        let at = |t: f32, bone: &str| {
            let (turns, lift) = e.at(t);
            rig::to_model(pose_of(&s, &turns, lift)[s.index(bone).unwrap()].translation)
        };
        for t in [0.0, 0.25] {
            // Legs straight out in front: the foot is well ahead of the hip and about level with it.
            let (hip, foot) = (at(t, "thigh_r"), at(t, "foot_r"));
            assert!(foot[0] - hip[0] > 50.0, "foot ahead of hip: {foot:?} {hip:?}");
            assert!((foot[2] - hip[2]).abs() < 25.0, "and level with it: {} {}", foot[2], hip[2]);
            // Arms out in front, both hands ahead of the shoulders.
            for side in ["r", "l"] {
                let (sh, ha) = (at(t, &format!("upperarm_{side}")), at(t, &format!("hand_{side}")));
                assert!(ha[0] - sh[0] > 25.0, "{side} hand forward: {ha:?} {sh:?}");
            }
        }
        // Low, then high, then low again: the whole body moves 55 cm.
        assert!((at(0.25, "pelvis")[2] - at(0.0, "pelvis")[2] - 55.0).abs() < 1e-3);
        assert!((at(0.5, "pelvis")[2] - at(0.0, "pelvis")[2]).abs() < 1e-3);
        let (meta, files) = pack_files(&e, &s, "", "epic", &Image::solid(16, 16, [0, 0, 0, 0]), None).unwrap();
        assert!(pack::check(&meta, &files).is_empty());
    }

    #[test]
    fn the_glb_animates_the_skeleton_and_the_pack_is_valid() {
        let s = rig::tests::skeleton();
        let data = glb(&cheer(), &s).unwrap();
        let json_len = u32::from_le_bytes(data[12..16].try_into().unwrap()) as usize;
        let json: serde_json::Value = serde_json::from_slice(&data[20..20 + json_len]).unwrap();
        let anim = &json["animations"][0];
        assert_eq!(anim["name"], "Victory Bounce");
        let channels = anim["channels"].as_array().unwrap();
        assert!(channels.iter().any(|c| c["target"]["path"] == "translation"), "the hips move");
        let input = anim["samplers"][0]["input"].as_u64().unwrap() as usize;
        assert_eq!(json["accessors"][input]["count"], 31, "1 s at 30 frames, both ends");
        let bin_len = u32::from_le_bytes(data[20 + json_len..24 + json_len].try_into().unwrap()) as u64;
        assert_eq!(json["buffers"][0]["byteLength"].as_u64().unwrap(), bin_len);
        let icon = Image::solid(16, 16, [0, 0, 0, 0]);
        let (meta, files) = pack_files(&wave(), &s, "", "rare", &icon, Some(("mp3", b"ID3\x04\x00"))).unwrap();
        assert_eq!(meta.base, "AthenaDance:EID_DanceMoves");
        assert!(pack::check(&meta, &files).is_empty(), "{:?}", pack::check(&meta, &files));
        let back: Emote = serde_json::from_str(&serde_json::to_string(&wave()).unwrap()).unwrap();
        assert_eq!(back, wave());
    }
}

