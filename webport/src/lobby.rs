//! The Battle Royale lobby exactly as 1.8.1 shows it.
//!
//! `/Game/Maps/UI/Frontend_Lobby` picks the lobby level by its `LobbySelect`, which 1.8.1 ships set to
//! `FortniteLobby::NewEnumerator1`: the enum's "Halloween". So the lobby is `/Game/Maps/UI/Frontend_Lobby_Halloween`
//! (Fortnitemares: pumpkins, graves, the moon), not the plain `Frontend_Lobby_Default` room. The streamer loads that
//! level like any island level, moved by [`SHIFT`] so it and the island never stream into each other's view.
//!
//! The camera and the party spots are read off `/Game/Maps/Frontend` (`examples/inspect.rs`); they are where that
//! level puts them, before the shift.

use crate::bridge::{self, Actor, ActorKind, Props};
use crate::scene::Xform;
use crate::stream::Draw;
use std::collections::HashMap;

pub const LEVEL: &str = "/Game/Maps/UI/Frontend_Lobby_Halloween";

/// Where the lobby is drawn: 300,000 units north of where its level puts it, beyond any island streaming radius.
pub const SHIFT: [f32; 3] = [0.0, 300_000.0, 0.0];

pub fn level_place() -> Xform {
    let mut x = crate::scene::IDENTITY;
    x[9] = SHIFT[0];
    x[10] = SHIFT[1];
    x[11] = SHIFT[2];
    x
}

/// `PartyCharacterPlacementHelper` Player0..Player4: where the party stands and which way (the helper's yaw plus its
/// CharacterPlacement's -90, so the character faces the camera).
pub const PARTY: [([f32; 3], f32); 5] = [
    ([-6.0, 125_413.0, 3.0], 0.0),
    ([126.5, 125_311.0, 4.0], 10.0),
    ([-126.1, 125_303.0, 4.0], -5.0),
    ([257.9, 125_199.0, 4.0], 15.0),
    ([359.1, 125_139.0, 4.0], 0.0),
];

/// The party camera: where `Frontend_Lobby` (a FortnitePartyBackdrop_Camera) stands, (-10, 125992.5), looking along
/// -Y at the party, 579 units from the first spot. Its blueprint blends sub-cameras at run time, so the height and
/// field of view are matched to the owner's screenshot of the real 1.8.1 lobby at 16:9: the character from 27% to 92%
/// of the screen's height, centred, the camera level.
pub const CAMERA: [f32; 3] = [-10.0, 125_992.5, 119.0];
pub const CAMERA_YAW: f32 = -90.0;
pub const CAMERA_PITCH: f32 = 0.0;
pub const CAMERA_FOV_X: f32 = 46.0;

pub fn shifted(p: [f32; 3]) -> [f32; 3] {
    [p[0] + SHIFT[0], p[1] + SHIFT[1], p[2] + SHIFT[2]]
}

/// The vertical field of view that gives the party camera its horizontal one at `aspect` (a tall screen sees more
/// above and below, as in the client).
pub fn fov_y(aspect: f32) -> f32 {
    let half = (CAMERA_FOV_X.to_radians() / 2.0).tan() / aspect.max(0.3);
    (2.0 * half.atan()).to_degrees()
}

/// You on the first party spot in the lobby idle, as of `time` seconds (the level itself is in the streamed world).
pub fn scene(props: Props, time: f32, lengths: &HashMap<u8, f32>, outfit: Option<String>, pickaxe: Option<String>, glider: Option<String>) -> (Vec<f32>, Vec<Draw>) {
    let (spot, yaw) = PARTY[0];
    let feet = shifted(spot);
    // Pawns stand with their centre 90 over their feet, and the character mesh faces +Y at a pawn yaw of 90.
    let you = Actor { id: 1, kind: ActorKind::Player, name: String::new(), pos: [feet[0], feet[1], feet[2] + 90.0], yaw: 90.0 + yaw, health: 100.0, shield: 0.0, alive: true, pose: crate::characters::LOBBY, held: pickaxe.clone(), outfit, pickaxe, glider };
    bridge::prop_scene(&[you], &[], None, None, props, time, lengths)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_party_camera_frames_the_first_spot() {
        let (spot, _) = PARTY[0];
        let (dx, dy) = (spot[0] - CAMERA[0], spot[1] - CAMERA[1]);
        let heading = dy.atan2(dx).to_degrees();
        assert!((heading - CAMERA_YAW).abs() < 5.0, "the camera looks at the party: {heading}");
        let distance = (dx * dx + dy * dy).sqrt();
        // Where a height lands on a 16:9 screen, 0 at the top and 1 at the bottom, as in the owner's screenshot.
        let half = (fov_y(16.0 / 9.0).to_radians() / 2.0).tan() * distance;
        let screen_y = |z: f32| 0.5 - (z - CAMERA[2]) / (2.0 * half);
        let (head, feet) = (screen_y(spot[2] + 180.0), screen_y(spot[2]));
        assert!((head - 0.27).abs() < 0.03 && (feet - 0.92).abs() < 0.03, "head {head:.2}, feet {feet:.2}");
    }

    #[test]
    fn the_shifted_lobby_is_beyond_the_island_and_its_streaming_reach() {
        let camera = shifted(CAMERA);
        // The island's minimap frame ends at y = 101,100; the streamer reaches 40,000 around the camera.
        assert!(camera[1] - 101_100.0 > 2.0 * crate::stream::DEFAULT_RADIUS);
    }

    /// The level's own pick, when the paks are on this machine: `LobbySelect` is the enum's Halloween entry.
    #[test]
    fn the_181_lobby_is_the_halloween_one_when_the_paks_are_here() {
        let Some(root) = crate::tests_support::local_paks() else { return };
        let library = crate::tests_support::local_library(&root);
        let pkg = crate::tests_support::package(&library, &root, "/game/maps/ui/frontend_lobby").expect("the lobby picker level");
        let select = pkg.exports.iter().find(|e| e.name == "Default__Frontend_Lobby_C").and_then(|e| pkg.properties(pkg.export_bytes(e))).and_then(|(p, _)| match p.get("LobbySelect") {
            Some(crate::package::Value::Name(n)) => Some(n.clone()),
            _ => None,
        });
        assert_eq!(select.as_deref(), Some("FortniteLobby::NewEnumerator1"));
    }
}
