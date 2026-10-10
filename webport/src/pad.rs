//! A game controller in the browser's "standard" layout, turned into the same keys, stick and look the
//! keyboard, mouse and touch controls already drive. Start and View stay with the page (menu and map).

use crate::player::LOOK_DEGREES_PER_PIXEL;

pub const A: usize = 0;
pub const B: usize = 1;
pub const X: usize = 2;
pub const Y: usize = 3;
pub const LB: usize = 4;
pub const RB: usize = 5;
pub const LT: usize = 6;
pub const RT: usize = 7;
pub const L3: usize = 10;
pub const R3: usize = 11;
pub const UP: usize = 12;
pub const DOWN: usize = 13;
pub const LEFT: usize = 14;
pub const RIGHT: usize = 15;
pub const BUTTONS: usize = 17;

const PRESSED: f32 = 0.5;
pub const HOLD_TO_USE: f32 = 0.25;
const SPRINT_RELEASE: f32 = 0.2;
pub const YAW_SPEED: f32 = 220.0;
pub const PITCH_SPEED: f32 = 150.0;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PadSettings {
    pub sensitivity: f32,
    pub invert_y: bool,
    pub deadzone: f32,
}

impl Default for PadSettings {
    fn default() -> Self {
        PadSettings { sensitivity: 1.0, invert_y: false, deadzone: 0.15 }
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct PadFrame {
    pub stick: (f32, f32),
    /// In the mouse's units (pixels), so the game turns it exactly as it turns the mouse.
    pub look: (f32, f32),
    pub held: Vec<&'static str>,
    pub pressed: Vec<&'static str>,
    pub fire: bool,
    pub aim: bool,
    pub wheel: i32,
}

#[derive(Clone, Debug, Default)]
pub struct Pad {
    primed: bool,
    was: [bool; BUTTONS],
    x_held: Option<f32>,
    x_used: bool,
    sprint: bool,
}

/// A stick's two axes with a radial dead zone, rescaled so movement starts at zero past it, then curved
/// (squared) for fine aim near the centre.
pub fn shape(x: f32, y: f32, deadzone: f32, curve: bool) -> (f32, f32) {
    let (x, y) = (finite(x), finite(y));
    let len = (x * x + y * y).sqrt();
    let dz = deadzone.clamp(0.0, 0.9);
    if len <= dz {
        return (0.0, 0.0);
    }
    let mut scaled = ((len - dz) / (1.0 - dz)).min(1.0);
    if curve {
        scaled *= scaled;
    }
    (x / len * scaled, y / len * scaled)
}

fn finite(v: f32) -> f32 {
    if v.is_finite() { v.clamp(-1.0, 1.0) } else { 0.0 }
}

impl Pad {
    pub fn new() -> Pad {
        Pad::default()
    }

    /// One frame: `axes` and `buttons` as the Gamepad API gives them (button values 0..1).
    pub fn frame(&mut self, axes: &[f32], buttons: &[f32], dt: f32, settings: &PadSettings) -> PadFrame {
        let axis = |i: usize| axes.get(i).copied().unwrap_or(0.0);
        let mut down = [false; BUTTONS];
        for (i, d) in down.iter_mut().enumerate() {
            *d = buttons.get(i).is_some_and(|v| v.is_finite() && *v >= PRESSED);
        }
        let mut out = PadFrame::default();
        // The first frame only learns what is already held, so the A that pressed READY UP does not also jump.
        if !self.primed {
            self.primed = true;
            self.was = down;
            if down[X] {
                self.x_held = Some(HOLD_TO_USE);
                self.x_used = true;
            }
        }
        let edge = |i: usize| down[i] && !self.was[i];

        let (mx, my) = shape(axis(0), axis(1), settings.deadzone, false);
        let (dx, dy) = (down[RIGHT] as i32 - down[LEFT] as i32, down[DOWN] as i32 - down[UP] as i32);
        out.stick = ((mx + dx as f32).clamp(-1.0, 1.0), (my + dy as f32).clamp(-1.0, 1.0));

        let (lx, ly) = shape(axis(2), axis(3), settings.deadzone, true);
        let dt = if dt.is_finite() { dt.clamp(0.0, 0.1) } else { 0.0 };
        let scale = settings.sensitivity.clamp(0.1, 5.0) * dt / LOOK_DEGREES_PER_PIXEL;
        let pitch = if settings.invert_y { -1.0 } else { 1.0 };
        out.look = (lx * YAW_SPEED * scale, ly * PITCH_SPEED * scale * pitch);

        if edge(L3) {
            self.sprint = !self.sprint;
        }
        if (mx * mx + my * my).sqrt() < SPRINT_RELEASE && dx == 0 && dy == 0 {
            self.sprint = false;
        }
        if self.sprint {
            out.held.push("ShiftLeft");
        }
        // B goes in and out of build mode, as on the console builds; R3 crouches.
        if edge(B) {
            out.pressed.push("KeyQ");
        }
        if down[R3] {
            out.held.push("ControlLeft");
        }
        if down[A] {
            out.held.push("Space");
        }
        if edge(A) {
            out.pressed.push("Space");
        }
        if edge(Y) {
            out.pressed.push("KeyF");
        }
        if edge(LB) {
            out.wheel -= 1;
        }
        if edge(RB) {
            out.wheel += 1;
        }

        // X: a tap reloads, holding it uses (search a chest, pick up), as on the console builds.
        match (down[X], self.x_held) {
            (true, None) => {
                self.x_held = Some(0.0);
                self.x_used = false;
            }
            (true, Some(t)) => {
                let t = t + dt;
                self.x_held = Some(t);
                if t >= HOLD_TO_USE && !self.x_used {
                    self.x_used = true;
                    out.pressed.push("KeyE");
                }
            }
            (false, Some(_)) => {
                if !self.x_used {
                    out.pressed.push("KeyR");
                }
                self.x_held = None;
            }
            (false, None) => {}
        }

        out.fire = down[RT];
        out.aim = down[LT];
        self.was = down;
        out
    }

    /// Forget everything held, for when the pad goes away or a menu takes over.
    pub fn release(&mut self) {
        *self = Pad::default();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn buttons(on: &[usize]) -> Vec<f32> {
        (0..BUTTONS).map(|i| if on.contains(&i) { 1.0 } else { 0.0 }).collect()
    }

    /// A pad that has seen one empty frame, as it has by the time anyone presses anything in a match.
    fn ready() -> Pad {
        let mut pad = Pad::new();
        pad.frame(&[], &buttons(&[]), 0.0, &PadSettings::default());
        pad
    }

    #[test]
    fn a_button_already_held_when_play_starts_is_not_a_press() {
        let s = PadSettings::default();
        let mut pad = Pad::new();
        let f = pad.frame(&[], &buttons(&[A, X]), 0.016, &s);
        assert!(f.pressed.is_empty());
        assert!(pad.frame(&[], &buttons(&[A, X]), 0.016, &s).pressed.is_empty());
        assert!(pad.frame(&[], &buttons(&[]), 0.016, &s).pressed.is_empty(), "letting go of that X does not reload");
        assert_eq!(pad.frame(&[], &buttons(&[A]), 0.016, &s).pressed, vec!["Space"]);
    }

    #[test]
    fn small_stick_movements_are_ignored_and_the_rest_starts_from_zero() {
        assert_eq!(shape(0.1, 0.05, 0.15, false), (0.0, 0.0));
        let (x, y) = shape(1.0, 0.0, 0.15, false);
        assert!((x - 1.0).abs() < 1e-6 && y == 0.0);
        let (x, _) = shape(0.2, 0.0, 0.15, false);
        assert!(x > 0.0 && x < 0.1);
        let (curved, _) = shape(0.6, 0.0, 0.15, true);
        let (linear, _) = shape(0.6, 0.0, 0.15, false);
        assert!(curved < linear);
        assert_eq!(shape(f32::NAN, 2.0, 0.15, false).0, 0.0);
    }

    #[test]
    fn the_sticks_move_and_turn_and_buttons_press_once() {
        let mut pad = ready();
        let s = PadSettings::default();
        let f = pad.frame(&[0.0, -1.0, 1.0, 0.0], &buttons(&[A, RT]), 0.016, &s);
        assert!(f.stick.1 < -0.99, "pushing up moves forward (negative y, like the touch stick)");
        assert!(f.look.0 > 0.0 && f.look.1 == 0.0);
        let degrees = f.look.0 * LOOK_DEGREES_PER_PIXEL;
        assert!((degrees - YAW_SPEED * 0.016).abs() < 0.01, "full right stick turns {YAW_SPEED} degrees a second");
        assert!(f.fire && f.pressed.contains(&"Space") && f.held.contains(&"Space"));
        let again = pad.frame(&[0.0; 4], &buttons(&[A]), 0.016, &s);
        assert!(!again.pressed.contains(&"Space"), "holding A is one jump");
        let shoulder = pad.frame(&[0.0; 4], &buttons(&[RB]), 0.016, &s);
        assert_eq!(shoulder.wheel, 1);
        let shoulder = pad.frame(&[0.0; 4], &buttons(&[LB]), 0.016, &s);
        assert_eq!(shoulder.wheel, -1);
    }

    #[test]
    fn x_tapped_reloads_and_x_held_uses() {
        let s = PadSettings::default();
        let mut pad = ready();
        assert!(pad.frame(&[], &buttons(&[X]), 0.05, &s).pressed.is_empty());
        let up = pad.frame(&[], &buttons(&[]), 0.05, &s);
        assert_eq!(up.pressed, vec!["KeyR"]);

        let mut pad = ready();
        let mut used = 0;
        for _ in 0..10 {
            used += pad.frame(&[], &buttons(&[X]), 0.05, &s).pressed.iter().filter(|c| **c == "KeyE").count();
        }
        assert_eq!(used, 1);
        assert!(pad.frame(&[], &buttons(&[]), 0.05, &s).pressed.is_empty(), "a hold that used does not also reload");
    }

    #[test]
    fn l3_sprints_until_the_stick_is_let_go() {
        let s = PadSettings::default();
        let mut pad = ready();
        assert!(pad.frame(&[0.0, -1.0], &buttons(&[L3]), 0.016, &s).held.contains(&"ShiftLeft"));
        assert!(pad.frame(&[0.0, -1.0], &buttons(&[]), 0.016, &s).held.contains(&"ShiftLeft"));
        assert!(!pad.frame(&[0.0, 0.0], &buttons(&[]), 0.016, &s).held.contains(&"ShiftLeft"));
        assert!(!pad.frame(&[0.0, -1.0], &buttons(&[]), 0.016, &s).held.contains(&"ShiftLeft"));
    }

    #[test]
    fn invert_and_sensitivity_change_the_turn_and_the_d_pad_walks() {
        let mut pad = ready();
        let s = PadSettings { sensitivity: 2.0, invert_y: true, deadzone: 0.15 };
        let f = pad.frame(&[0.0, 0.0, 0.0, 1.0], &buttons(&[UP]), 0.01, &s);
        assert!(f.look.1 < 0.0);
        let plain = ready().frame(&[0.0, 0.0, 0.0, 1.0], &buttons(&[]), 0.01, &PadSettings::default());
        assert!((f.look.1.abs() - 2.0 * plain.look.1).abs() < 1e-3);
        assert_eq!(f.stick, (0.0, -1.0));
        assert!(f.aim == false && ready().frame(&[], &buttons(&[LT]), 0.01, &s).aim);
    }

    #[test]
    fn b_builds_and_r3_crouches() {
        let s = PadSettings::default();
        let mut pad = ready();
        assert_eq!(pad.frame(&[], &buttons(&[B]), 0.01, &s).pressed, vec!["KeyQ"]);
        assert!(pad.frame(&[], &buttons(&[R3]), 0.01, &s).held.contains(&"ControlLeft"));
    }
}
