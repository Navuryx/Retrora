#![allow(dead_code)]

use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;
use std::fmt;

pub const OFFER_PATH: &str = "/api/v1/play/offer";
pub const ANSWER_PATH: &str = "/api/v1/play/answer";
pub const MAX_MESSAGE_BYTES: usize = 4096;
pub const MAX_SDP_BYTES: usize = 64 * 1024;
pub const MAX_DEVICE_CHARS: usize = 64;
pub const MAX_MOUSE_STEP: i32 = 4000;
pub const MAX_PAD_BUTTONS: usize = 32;
pub const MAX_PAD_AXES: usize = 16;
pub const STICK_DEADZONE: f32 = 0.35;
pub const PAD_LOOK_PIXELS: f32 = 18.0;
pub const WHEEL_DELTA: i32 = 120;
pub const NOT_BUILT: &str = "Remote Play streaming is not built yet: it needs screen capture, a video encoder and WebRTC";

pub const INPUT_MOUSE: u32 = 0;
pub const INPUT_KEYBOARD: u32 = 1;
pub const KEYEVENTF_EXTENDEDKEY: u32 = 0x0001;
pub const KEYEVENTF_KEYUP: u32 = 0x0002;
pub const KEYEVENTF_SCANCODE: u32 = 0x0008;
pub const MOUSEEVENTF_MOVE: u32 = 0x0001;
pub const MOUSEEVENTF_LEFTDOWN: u32 = 0x0002;
pub const MOUSEEVENTF_LEFTUP: u32 = 0x0004;
pub const MOUSEEVENTF_RIGHTDOWN: u32 = 0x0008;
pub const MOUSEEVENTF_RIGHTUP: u32 = 0x0010;
pub const MOUSEEVENTF_MIDDLEDOWN: u32 = 0x0020;
pub const MOUSEEVENTF_MIDDLEUP: u32 = 0x0040;
pub const MOUSEEVENTF_XDOWN: u32 = 0x0080;
pub const MOUSEEVENTF_XUP: u32 = 0x0100;
pub const MOUSEEVENTF_WHEEL: u32 = 0x0800;
pub const XBUTTON1: i32 = 1;
pub const XBUTTON2: i32 = 2;

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct RemotePlaySettings {
    pub enabled: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Refusal {
    Disabled,
    NotSignedIn,
    OtherAccount,
}

impl fmt::Display for Refusal {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Refusal::Disabled => "Remote Play is turned off on this PC (Settings > Launcher)",
            Refusal::NotSignedIn => "the launcher on this PC is not signed in",
            Refusal::OtherAccount => "only the account signed in on this PC can connect to it",
        })
    }
}

pub fn may_connect(settings: &RemotePlaySettings, launcher_account: Option<&str>, caller_account: &str) -> Result<(), Refusal> {
    if !settings.enabled {
        return Err(Refusal::Disabled);
    }
    let own = launcher_account.map(str::trim).filter(|a| !a.is_empty()).ok_or(Refusal::NotSignedIn)?;
    let caller = caller_account.trim();
    if caller.is_empty() || caller != own {
        return Err(Refusal::OtherAccount);
    }
    Ok(())
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PlayOffer {
    pub session_id: String,
    pub account_id: String,
    pub device: String,
    pub sdp: String,
}

impl PlayOffer {
    pub fn validate(&self) -> Result<(), String> {
        if !valid_session_id(&self.session_id) {
            return Err("the session id must be 1 to 64 letters, digits, '-' or '_'".into());
        }
        if self.account_id.trim().is_empty() {
            return Err("the offer names no account".into());
        }
        validate_sdp(&self.sdp)
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PlayOfferAccepted {
    pub session_id: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "status", rename_all = "snake_case", rename_all_fields = "camelCase")]
pub enum PlayAnswer {
    Pending { session_id: String },
    Ready { session_id: String, sdp: String },
    Refused { session_id: String, reason: String },
}

pub fn valid_session_id(id: &str) -> bool {
    (1..=64).contains(&id.len()) && id.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
}

pub fn validate_sdp(sdp: &str) -> Result<(), String> {
    if sdp.len() > MAX_SDP_BYTES {
        return Err(format!("the session description is {} bytes, the limit is {MAX_SDP_BYTES}", sdp.len()));
    }
    if !sdp.starts_with("v=0") {
        return Err("not a session description (it must start with v=0)".into());
    }
    Ok(())
}

pub fn device_label(name: &str) -> String {
    let clean: String = name.chars().filter(|c| !c.is_control()).take(MAX_DEVICE_CHARS).collect();
    let clean = clean.trim();
    if clean.is_empty() { "an unknown device".to_string() } else { clean.to_string() }
}

pub fn banner(device: &str) -> String {
    format!("Remote Play: connected from {}", device_label(device))
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "t", rename_all = "snake_case")]
pub enum InputMessage {
    Key { code: String, down: bool },
    Move { dx: f64, dy: f64 },
    Button { button: u8, down: bool },
    Wheel { dy: f64 },
    Pad { buttons: Vec<bool>, axes: Vec<f32> },
    Release,
}

pub fn decode(text: &str) -> Result<InputMessage, String> {
    if text.len() > MAX_MESSAGE_BYTES {
        return Err(format!("input message of {} bytes is over the {MAX_MESSAGE_BYTES} byte limit", text.len()));
    }
    let message: InputMessage = serde_json::from_str(text).map_err(|e| format!("unreadable input message: {e}"))?;
    if let InputMessage::Pad { buttons, axes } = &message {
        if buttons.len() > MAX_PAD_BUTTONS || axes.len() > MAX_PAD_AXES {
            return Err("gamepad message has too many buttons or axes".into());
        }
    }
    if let InputMessage::Move { dx, dy } = &message {
        if !dx.is_finite() || !dy.is_finite() {
            return Err("mouse movement is not a number".into());
        }
    }
    Ok(message)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Win32Input {
    Keyboard { vk: u16, scan: u16, flags: u32 },
    Mouse { dx: i32, dy: i32, data: i32, flags: u32 },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct KeyCode {
    pub vk: u16,
    pub scan: u16,
    pub extended: bool,
}

const fn plain(vk: u16, scan: u16) -> Option<KeyCode> {
    Some(KeyCode { vk, scan, extended: false })
}

const fn extended(vk: u16, scan: u16) -> Option<KeyCode> {
    Some(KeyCode { vk, scan, extended: true })
}

pub fn key_code(code: &str) -> Option<KeyCode> {
    const LETTER_SCANS: [u16; 26] = [
        0x1E, 0x30, 0x2E, 0x20, 0x12, 0x21, 0x22, 0x23, 0x17, 0x24, 0x25, 0x26, 0x32, 0x31, 0x18, 0x19, 0x10, 0x13, 0x1F, 0x14, 0x16, 0x2F, 0x11,
        0x2D, 0x15, 0x2C,
    ];
    if let Some(letter) = code.strip_prefix("Key").filter(|l| l.len() == 1).and_then(|l| l.bytes().next()).filter(u8::is_ascii_uppercase) {
        return plain(letter as u16, LETTER_SCANS[(letter - b'A') as usize]);
    }
    if let Some(digit) = code.strip_prefix("Digit").filter(|d| d.len() == 1).and_then(|d| d.bytes().next()).filter(u8::is_ascii_digit) {
        let scan = if digit == b'0' { 0x0B } else { 0x02 + (digit - b'1') as u16 };
        return plain(digit as u16, scan);
    }
    if let Some(n) = code.strip_prefix('F').and_then(|n| n.parse::<u16>().ok()).filter(|n| (1..=12).contains(n)) {
        let scan = match n {
            11 => 0x57,
            12 => 0x58,
            _ => 0x3A + n,
        };
        return plain(0x6F + n, scan);
    }
    match code {
        "Escape" => plain(0x1B, 0x01),
        "Minus" => plain(0xBD, 0x0C),
        "Equal" => plain(0xBB, 0x0D),
        "Backspace" => plain(0x08, 0x0E),
        "Tab" => plain(0x09, 0x0F),
        "BracketLeft" => plain(0xDB, 0x1A),
        "BracketRight" => plain(0xDD, 0x1B),
        "Enter" => plain(0x0D, 0x1C),
        "ControlLeft" => plain(0xA2, 0x1D),
        "Semicolon" => plain(0xBA, 0x27),
        "Quote" => plain(0xDE, 0x28),
        "Backquote" => plain(0xC0, 0x29),
        "ShiftLeft" => plain(0xA0, 0x2A),
        "Backslash" => plain(0xDC, 0x2B),
        "Comma" => plain(0xBC, 0x33),
        "Period" => plain(0xBE, 0x34),
        "Slash" => plain(0xBF, 0x35),
        "ShiftRight" => plain(0xA1, 0x36),
        "AltLeft" => plain(0xA4, 0x38),
        "Space" => plain(0x20, 0x39),
        "CapsLock" => plain(0x14, 0x3A),
        "ControlRight" => extended(0xA3, 0x1D),
        "AltRight" => extended(0xA5, 0x38),
        "Home" => extended(0x24, 0x47),
        "ArrowUp" => extended(0x26, 0x48),
        "PageUp" => extended(0x21, 0x49),
        "ArrowLeft" => extended(0x25, 0x4B),
        "ArrowRight" => extended(0x27, 0x4D),
        "End" => extended(0x23, 0x4F),
        "ArrowDown" => extended(0x28, 0x50),
        "PageDown" => extended(0x22, 0x51),
        "Insert" => extended(0x2D, 0x52),
        "Delete" => extended(0x2E, 0x53),
        _ => None,
    }
}

pub fn key_input(key: KeyCode, down: bool) -> Win32Input {
    let mut flags = KEYEVENTF_SCANCODE;
    if key.extended {
        flags |= KEYEVENTF_EXTENDEDKEY;
    }
    if !down {
        flags |= KEYEVENTF_KEYUP;
    }
    Win32Input::Keyboard { vk: key.vk, scan: key.scan, flags }
}

pub fn button_input(button: u8, down: bool) -> Option<Win32Input> {
    let (flags, data) = match (button, down) {
        (0, true) => (MOUSEEVENTF_LEFTDOWN, 0),
        (0, false) => (MOUSEEVENTF_LEFTUP, 0),
        (1, true) => (MOUSEEVENTF_MIDDLEDOWN, 0),
        (1, false) => (MOUSEEVENTF_MIDDLEUP, 0),
        (2, true) => (MOUSEEVENTF_RIGHTDOWN, 0),
        (2, false) => (MOUSEEVENTF_RIGHTUP, 0),
        (3, true) => (MOUSEEVENTF_XDOWN, XBUTTON1),
        (3, false) => (MOUSEEVENTF_XUP, XBUTTON1),
        (4, true) => (MOUSEEVENTF_XDOWN, XBUTTON2),
        (4, false) => (MOUSEEVENTF_XUP, XBUTTON2),
        _ => return None,
    };
    Some(Win32Input::Mouse { dx: 0, dy: 0, data, flags })
}

pub fn move_input(dx: f64, dy: f64) -> Option<Win32Input> {
    let clamp = |v: f64| (v.round() as i64).clamp(-(MAX_MOUSE_STEP as i64), MAX_MOUSE_STEP as i64) as i32;
    let (dx, dy) = (clamp(dx), clamp(dy));
    ((dx, dy) != (0, 0)).then_some(Win32Input::Mouse { dx, dy, data: 0, flags: MOUSEEVENTF_MOVE })
}

pub fn wheel_input(dy: f64) -> Option<Win32Input> {
    if !dy.is_finite() || dy == 0.0 {
        return None;
    }
    let data = if dy > 0.0 { -WHEEL_DELTA } else { WHEEL_DELTA };
    Some(Win32Input::Mouse { dx: 0, dy: 0, data, flags: MOUSEEVENTF_WHEEL })
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Control {
    Key(&'static str),
    Button(u8),
}

pub const PAD_BUTTONS: [(usize, Control); 14] = [
    (0, Control::Key("Space")),
    (1, Control::Key("ControlLeft")),
    (2, Control::Key("KeyR")),
    (3, Control::Key("Digit1")),
    (4, Control::Key("KeyQ")),
    (5, Control::Key("KeyE")),
    (6, Control::Button(2)),
    (7, Control::Button(0)),
    (8, Control::Key("KeyM")),
    (9, Control::Key("Escape")),
    (12, Control::Key("Digit2")),
    (13, Control::Key("Digit3")),
    (14, Control::Key("Digit4")),
    (15, Control::Key("Digit5")),
];

pub fn pad_controls(buttons: &[bool], axes: &[f32]) -> BTreeSet<Control> {
    let mut held: BTreeSet<Control> = PAD_BUTTONS.iter().filter(|(i, _)| buttons.get(*i).copied().unwrap_or(false)).map(|(_, c)| *c).collect();
    let axis = |i: usize| axes.get(i).copied().filter(|v| v.is_finite()).unwrap_or(0.0);
    let (x, y) = (axis(0), axis(1));
    for (on, key) in [(y < -STICK_DEADZONE, "KeyW"), (y > STICK_DEADZONE, "KeyS"), (x < -STICK_DEADZONE, "KeyA"), (x > STICK_DEADZONE, "KeyD")] {
        if on {
            held.insert(Control::Key(key));
        }
    }
    held
}

pub fn pad_look(axes: &[f32]) -> Option<Win32Input> {
    let axis = |i: usize| {
        let v = axes.get(i).copied().filter(|v| v.is_finite()).unwrap_or(0.0).clamp(-1.0, 1.0);
        if v.abs() < STICK_DEADZONE { 0.0 } else { v }
    };
    move_input((axis(2) * PAD_LOOK_PIXELS) as f64, (axis(3) * PAD_LOOK_PIXELS) as f64)
}

#[derive(Debug, Default)]
pub struct InputTranslator {
    keys: BTreeSet<String>,
    buttons: BTreeSet<u8>,
    pad: BTreeSet<Control>,
}

impl InputTranslator {
    pub fn translate(&mut self, message: &InputMessage) -> Vec<Win32Input> {
        match message {
            InputMessage::Key { code, down } => self.key(code, *down),
            InputMessage::Move { dx, dy } => move_input(*dx, *dy).into_iter().collect(),
            InputMessage::Button { button, down } => self.button(*button, *down),
            InputMessage::Wheel { dy } => wheel_input(*dy).into_iter().collect(),
            InputMessage::Pad { buttons, axes } => self.pad(buttons, axes),
            InputMessage::Release => self.release_all(),
        }
    }

    fn key(&mut self, code: &str, down: bool) -> Vec<Win32Input> {
        let Some(key) = key_code(code) else { return vec![] };
        let changed = if down { self.keys.insert(code.to_string()) } else { self.keys.remove(code) };
        let pad_holds = self.pad.iter().any(|c| matches!(c, Control::Key(k) if *k == code));
        if !changed || pad_holds {
            return vec![];
        }
        vec![key_input(key, down)]
    }

    fn button(&mut self, button: u8, down: bool) -> Vec<Win32Input> {
        let Some(input) = button_input(button, down) else { return vec![] };
        let changed = if down { self.buttons.insert(button) } else { self.buttons.remove(&button) };
        if !changed || self.pad.contains(&Control::Button(button)) {
            return vec![];
        }
        vec![input]
    }

    fn pad(&mut self, buttons: &[bool], axes: &[f32]) -> Vec<Win32Input> {
        let now = pad_controls(buttons, axes);
        let released: Vec<Control> = self.pad.difference(&now).copied().collect();
        let pressed: Vec<Control> = now.difference(&self.pad).copied().collect();
        self.pad = now;
        let mut out = Vec::new();
        for control in released {
            if !self.held_elsewhere(control) {
                out.extend(control_input(control, false));
            }
        }
        for control in pressed {
            if !self.held_elsewhere(control) {
                out.extend(control_input(control, true));
            }
        }
        out.extend(pad_look(axes));
        out
    }

    fn held_elsewhere(&self, control: Control) -> bool {
        match control {
            Control::Key(code) => self.keys.contains(code),
            Control::Button(b) => self.buttons.contains(&b),
        }
    }

    pub fn release_all(&mut self) -> Vec<Win32Input> {
        let mut out = Vec::new();
        let mut keys: BTreeSet<String> = std::mem::take(&mut self.keys);
        let mut buttons: BTreeSet<u8> = std::mem::take(&mut self.buttons);
        for control in std::mem::take(&mut self.pad) {
            match control {
                Control::Key(code) => {
                    keys.insert(code.to_string());
                }
                Control::Button(b) => {
                    buttons.insert(b);
                }
            }
        }
        out.extend(keys.iter().filter_map(|code| key_code(code)).map(|k| key_input(k, false)));
        out.extend(buttons.iter().filter_map(|b| button_input(*b, false)));
        out
    }

    pub fn holding(&self) -> usize {
        self.keys.len() + self.buttons.len() + self.pad.len()
    }
}

fn control_input(control: Control, down: bool) -> Option<Win32Input> {
    match control {
        Control::Key(code) => key_code(code).map(|k| key_input(k, down)),
        Control::Button(b) => button_input(b, down),
    }
}

pub trait InputSink {
    fn send(&mut self, inputs: &[Win32Input]) -> Result<usize, String>;
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Frame {
    pub width: u32,
    pub height: u32,
    pub bgra: Vec<u8>,
}

pub trait FrameSource {
    fn next_frame(&mut self) -> Result<Frame, String>;
}

pub trait VideoEncoder {
    fn encode(&mut self, frame: &Frame) -> Result<Vec<u8>, String>;
}

pub trait PeerConnection {
    fn answer(&mut self, offer_sdp: &str) -> Result<String, String>;
    fn send_video(&mut self, encoded: &[u8]) -> Result<(), String>;
    fn poll_input(&mut self) -> Option<String>;
    fn close(&mut self);
}

#[derive(Clone, Copy, Debug, Default)]
pub struct NotBuilt;

impl FrameSource for NotBuilt {
    fn next_frame(&mut self) -> Result<Frame, String> {
        Err(NOT_BUILT.into())
    }
}

impl VideoEncoder for NotBuilt {
    fn encode(&mut self, _: &Frame) -> Result<Vec<u8>, String> {
        Err(NOT_BUILT.into())
    }
}

impl PeerConnection for NotBuilt {
    fn answer(&mut self, _: &str) -> Result<String, String> {
        Err(NOT_BUILT.into())
    }
    fn send_video(&mut self, _: &[u8]) -> Result<(), String> {
        Err(NOT_BUILT.into())
    }
    fn poll_input(&mut self) -> Option<String> {
        None
    }
    fn close(&mut self) {}
}

pub fn answer_offer(settings: &RemotePlaySettings, launcher_account: Option<&str>, offer: &PlayOffer, peer: &mut dyn PeerConnection) -> PlayAnswer {
    let session_id = offer.session_id.clone();
    let refused = |reason: String| PlayAnswer::Refused { session_id: session_id.clone(), reason };
    if let Err(e) = offer.validate() {
        return refused(e);
    }
    if let Err(r) = may_connect(settings, launcher_account, &offer.account_id) {
        return refused(r.to_string());
    }
    match peer.answer(&offer.sdp) {
        Ok(sdp) => PlayAnswer::Ready { session_id, sdp },
        Err(e) => refused(e),
    }
}

pub struct RemotePlay<S: InputSink> {
    pub device: String,
    translator: InputTranslator,
    sink: S,
}

impl<S: InputSink> RemotePlay<S> {
    pub fn new(device: &str, sink: S) -> Self {
        RemotePlay { device: device_label(device), translator: InputTranslator::default(), sink }
    }

    pub fn banner(&self) -> String {
        banner(&self.device)
    }

    pub fn on_message(&mut self, text: &str) -> Result<usize, String> {
        let message = decode(text)?;
        let inputs = self.translator.translate(&message);
        if inputs.is_empty() {
            return Ok(0);
        }
        self.sink.send(&inputs)
    }

    pub fn stop(&mut self) -> Result<usize, String> {
        let inputs = self.translator.release_all();
        if inputs.is_empty() {
            return Ok(0);
        }
        self.sink.send(&inputs)
    }
}

#[cfg(windows)]
pub mod win32 {
    use super::{INPUT_KEYBOARD, INPUT_MOUSE, InputSink, Win32Input};

    #[repr(C)]
    #[derive(Clone, Copy)]
    pub struct MouseInput {
        pub dx: i32,
        pub dy: i32,
        pub mouse_data: u32,
        pub flags: u32,
        pub time: u32,
        pub extra_info: usize,
    }

    #[repr(C)]
    #[derive(Clone, Copy)]
    pub struct KeyboardInput {
        pub vk: u16,
        pub scan: u16,
        pub flags: u32,
        pub time: u32,
        pub extra_info: usize,
    }

    #[repr(C)]
    #[derive(Clone, Copy)]
    pub union InputUnion {
        pub mouse: MouseInput,
        pub keyboard: KeyboardInput,
    }

    #[repr(C)]
    #[derive(Clone, Copy)]
    pub struct Input {
        pub kind: u32,
        pub data: InputUnion,
    }

    #[link(name = "user32")]
    unsafe extern "system" {
        fn SendInput(count: u32, inputs: *const Input, size: i32) -> u32;
    }

    pub fn raw(input: &Win32Input) -> Input {
        match *input {
            Win32Input::Keyboard { vk, scan, flags } => {
                Input { kind: INPUT_KEYBOARD, data: InputUnion { keyboard: KeyboardInput { vk, scan, flags, time: 0, extra_info: 0 } } }
            }
            Win32Input::Mouse { dx, dy, data, flags } => {
                Input { kind: INPUT_MOUSE, data: InputUnion { mouse: MouseInput { dx, dy, mouse_data: data as u32, flags, time: 0, extra_info: 0 } } }
            }
        }
    }

    pub fn foreground_pid() -> Option<u32> {
        use windows::Win32::UI::WindowsAndMessaging::{GetForegroundWindow, GetWindowThreadProcessId};
        let mut pid = 0u32;
        unsafe {
            let window = GetForegroundWindow();
            if window.is_invalid() {
                return None;
            }
            GetWindowThreadProcessId(window, Some(&mut pid));
        }
        (pid != 0).then_some(pid)
    }

    pub struct SendInputSink {
        pub game_pid: u32,
    }

    impl InputSink for SendInputSink {
        fn send(&mut self, inputs: &[Win32Input]) -> Result<usize, String> {
            if foreground_pid() != Some(self.game_pid) {
                return Err("the game window is not in front, so the input was not sent".into());
            }
            let raw: Vec<Input> = inputs.iter().map(raw).collect();
            let sent = unsafe { SendInput(raw.len() as u32, raw.as_ptr(), size_of::<Input>() as i32) };
            if (sent as usize) < raw.len() {
                return Err(format!("Windows accepted {sent} of {} inputs (another program may be blocking input)", raw.len()));
            }
            Ok(sent as usize)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[derive(Default)]
    struct Recorder {
        sent: Vec<Win32Input>,
    }

    impl InputSink for &mut Recorder {
        fn send(&mut self, inputs: &[Win32Input]) -> Result<usize, String> {
            self.sent.extend_from_slice(inputs);
            Ok(inputs.len())
        }
    }

    struct EchoPeer;

    impl PeerConnection for EchoPeer {
        fn answer(&mut self, offer_sdp: &str) -> Result<String, String> {
            Ok(format!("{offer_sdp}\r\na=answer"))
        }
        fn send_video(&mut self, _: &[u8]) -> Result<(), String> {
            Ok(())
        }
        fn poll_input(&mut self) -> Option<String> {
            None
        }
        fn close(&mut self) {}
    }

    fn on() -> RemotePlaySettings {
        RemotePlaySettings { enabled: true }
    }

    fn offer(account: &str) -> PlayOffer {
        PlayOffer { session_id: "s-1".into(), account_id: account.into(), device: "Pixel 9".into(), sdp: "v=0\r\no=- 1 1 IN IP4 0.0.0.0".into() }
    }

    #[test]
    fn remote_play_is_off_until_the_owner_turns_it_on() {
        assert!(!RemotePlaySettings::default().enabled);
        assert_eq!(serde_json::from_str::<RemotePlaySettings>("{}").unwrap(), RemotePlaySettings::default());
        assert!(serde_json::from_str::<RemotePlaySettings>(r#"{"enabled":true}"#).unwrap().enabled);
        assert_eq!(may_connect(&RemotePlaySettings::default(), Some("abc"), "abc"), Err(Refusal::Disabled));
    }

    #[test]
    fn only_the_account_signed_in_on_this_pc_may_connect() {
        assert_eq!(may_connect(&on(), Some("abc"), "abc"), Ok(()));
        assert_eq!(may_connect(&on(), Some(" abc "), "abc"), Ok(()));
        assert_eq!(may_connect(&on(), Some("abc"), "abd"), Err(Refusal::OtherAccount));
        assert_eq!(may_connect(&on(), Some("abc"), "ABC"), Err(Refusal::OtherAccount));
        assert_eq!(may_connect(&on(), Some("abc"), ""), Err(Refusal::OtherAccount));
        assert_eq!(may_connect(&on(), None, "abc"), Err(Refusal::NotSignedIn));
        assert_eq!(may_connect(&on(), Some("  "), ""), Err(Refusal::NotSignedIn));
    }

    #[test]
    fn signalling_messages_have_the_documented_shape() {
        assert_eq!((OFFER_PATH, ANSWER_PATH), ("/api/v1/play/offer", "/api/v1/play/answer"));
        let o: PlayOffer = serde_json::from_str(r#"{"sessionId":"s-1","accountId":"abc","device":"Pixel 9","sdp":"v=0\r\n"}"#).unwrap();
        assert_eq!(o.account_id, "abc");
        assert!(o.validate().is_ok());
        let ready = serde_json::to_value(PlayAnswer::Ready { session_id: "s-1".into(), sdp: "v=0".into() }).unwrap();
        assert_eq!(ready, serde_json::json!({"status": "ready", "sessionId": "s-1", "sdp": "v=0"}));
        let pending: PlayAnswer = serde_json::from_str(r#"{"status":"pending","sessionId":"s-1"}"#).unwrap();
        assert_eq!(pending, PlayAnswer::Pending { session_id: "s-1".into() });
        assert_eq!(serde_json::to_value(PlayOfferAccepted { session_id: "s-1".into() }).unwrap(), serde_json::json!({"sessionId": "s-1"}));
    }

    #[test]
    fn bad_offers_are_refused() {
        let mut o = offer("abc");
        o.sdp = "hello".into();
        assert!(o.validate().is_err());
        o.sdp = format!("v=0{}", "a".repeat(MAX_SDP_BYTES));
        assert!(o.validate().is_err());
        let mut o = offer("abc");
        o.session_id = "../etc".into();
        assert!(o.validate().is_err());
        let mut o = offer("abc");
        o.account_id = " ".into();
        assert!(o.validate().is_err());
    }

    #[test]
    fn an_offer_is_answered_only_for_the_owner() {
        let ready = answer_offer(&on(), Some("abc"), &offer("abc"), &mut EchoPeer);
        assert!(matches!(ready, PlayAnswer::Ready { ref sdp, .. } if sdp.ends_with("a=answer")));
        let other = answer_offer(&on(), Some("abc"), &offer("xyz"), &mut EchoPeer);
        assert!(matches!(other, PlayAnswer::Refused { ref reason, .. } if reason.contains("only the account")));
        let off = answer_offer(&RemotePlaySettings::default(), Some("abc"), &offer("abc"), &mut EchoPeer);
        assert!(matches!(off, PlayAnswer::Refused { ref reason, .. } if reason.contains("turned off")));
        let unbuilt = answer_offer(&on(), Some("abc"), &offer("abc"), &mut NotBuilt);
        assert_eq!(unbuilt, PlayAnswer::Refused { session_id: "s-1".into(), reason: NOT_BUILT.into() });
    }

    #[test]
    fn device_names_are_cleaned_for_the_banner() {
        assert_eq!(banner("Pixel 9"), "Remote Play: connected from Pixel 9");
        assert_eq!(device_label("  \u{7}\n "), "an unknown device");
        assert_eq!(device_label(&"x".repeat(200)).chars().count(), MAX_DEVICE_CHARS);
        assert_eq!(device_label("Chrome\r\non Mac"), "Chromeon Mac");
    }

    #[test]
    fn data_channel_messages_decode() {
        assert_eq!(decode(r#"{"t":"key","code":"KeyW","down":true}"#).unwrap(), InputMessage::Key { code: "KeyW".into(), down: true });
        assert_eq!(decode(r#"{"t":"move","dx":3.4,"dy":-2}"#).unwrap(), InputMessage::Move { dx: 3.4, dy: -2.0 });
        assert_eq!(decode(r#"{"t":"button","button":2,"down":false}"#).unwrap(), InputMessage::Button { button: 2, down: false });
        assert_eq!(decode(r#"{"t":"wheel","dy":100}"#).unwrap(), InputMessage::Wheel { dy: 100.0 });
        assert_eq!(decode(r#"{"t":"pad","buttons":[true],"axes":[0.5,0]}"#).unwrap(), InputMessage::Pad { buttons: vec![true], axes: vec![0.5, 0.0] });
        assert_eq!(decode(r#"{"t":"release"}"#).unwrap(), InputMessage::Release);
    }

    #[test]
    fn bad_data_channel_messages_are_rejected() {
        assert!(decode("not json").is_err());
        assert!(decode(r#"{"t":"teleport"}"#).is_err());
        assert!(decode(r#"{"t":"button","button":900,"down":true}"#).is_err());
        assert!(decode(&format!(r#"{{"t":"key","code":"{}","down":true}}"#, "K".repeat(MAX_MESSAGE_BYTES))).is_err());
        assert!(decode(&format!(r#"{{"t":"pad","buttons":[{}],"axes":[]}}"#, vec!["true"; 40].join(","))).is_err());
    }

    #[test]
    fn keys_map_to_virtual_keys_and_scancodes() {
        assert_eq!(key_code("KeyW"), Some(KeyCode { vk: 0x57, scan: 0x11, extended: false }));
        assert_eq!(key_code("KeyA"), Some(KeyCode { vk: 0x41, scan: 0x1E, extended: false }));
        assert_eq!(key_code("KeyZ"), Some(KeyCode { vk: 0x5A, scan: 0x2C, extended: false }));
        assert_eq!(key_code("Digit1"), Some(KeyCode { vk: 0x31, scan: 0x02, extended: false }));
        assert_eq!(key_code("Digit0"), Some(KeyCode { vk: 0x30, scan: 0x0B, extended: false }));
        assert_eq!(key_code("F1"), Some(KeyCode { vk: 0x70, scan: 0x3B, extended: false }));
        assert_eq!(key_code("F10").unwrap().scan, 0x44);
        assert_eq!(key_code("F12"), Some(KeyCode { vk: 0x7B, scan: 0x58, extended: false }));
        assert_eq!(key_code("ArrowUp"), Some(KeyCode { vk: 0x26, scan: 0x48, extended: true }));
        assert_eq!(key_code("Space").unwrap().vk, 0x20);
        assert_eq!(key_code("Keyw"), None);
        assert_eq!(key_code("F13"), None);
        assert_eq!(key_code("MetaLeft"), None);
    }

    #[test]
    fn key_presses_become_scancode_inputs_and_repeats_are_dropped() {
        let mut t = InputTranslator::default();
        let down = t.translate(&InputMessage::Key { code: "KeyW".into(), down: true });
        assert_eq!(down, vec![Win32Input::Keyboard { vk: 0x57, scan: 0x11, flags: KEYEVENTF_SCANCODE }]);
        assert!(t.translate(&InputMessage::Key { code: "KeyW".into(), down: true }).is_empty());
        let up = t.translate(&InputMessage::Key { code: "KeyW".into(), down: false });
        assert_eq!(up, vec![Win32Input::Keyboard { vk: 0x57, scan: 0x11, flags: KEYEVENTF_SCANCODE | KEYEVENTF_KEYUP }]);
        assert!(t.translate(&InputMessage::Key { code: "KeyW".into(), down: false }).is_empty());
        let arrow = t.translate(&InputMessage::Key { code: "ArrowLeft".into(), down: true });
        assert_eq!(arrow, vec![Win32Input::Keyboard { vk: 0x25, scan: 0x4B, flags: KEYEVENTF_SCANCODE | KEYEVENTF_EXTENDEDKEY }]);
        assert!(t.translate(&InputMessage::Key { code: "MetaLeft".into(), down: true }).is_empty());
    }

    #[test]
    fn the_mouse_moves_clicks_and_scrolls() {
        let mut t = InputTranslator::default();
        assert_eq!(t.translate(&InputMessage::Move { dx: 3.6, dy: -2.0 }), vec![Win32Input::Mouse { dx: 4, dy: -2, data: 0, flags: MOUSEEVENTF_MOVE }]);
        assert_eq!(t.translate(&InputMessage::Move { dx: 1e9, dy: 0.0 }), vec![Win32Input::Mouse { dx: MAX_MOUSE_STEP, dy: 0, data: 0, flags: MOUSEEVENTF_MOVE }]);
        assert!(t.translate(&InputMessage::Move { dx: 0.2, dy: -0.3 }).is_empty());
        assert_eq!(t.translate(&InputMessage::Button { button: 0, down: true }), vec![Win32Input::Mouse { dx: 0, dy: 0, data: 0, flags: MOUSEEVENTF_LEFTDOWN }]);
        assert_eq!(t.translate(&InputMessage::Button { button: 2, down: true }), vec![Win32Input::Mouse { dx: 0, dy: 0, data: 0, flags: MOUSEEVENTF_RIGHTDOWN }]);
        assert_eq!(t.translate(&InputMessage::Button { button: 4, down: true }), vec![Win32Input::Mouse { dx: 0, dy: 0, data: XBUTTON2, flags: MOUSEEVENTF_XDOWN }]);
        assert!(t.translate(&InputMessage::Button { button: 7, down: true }).is_empty());
        assert_eq!(t.translate(&InputMessage::Wheel { dy: 53.0 }), vec![Win32Input::Mouse { dx: 0, dy: 0, data: -WHEEL_DELTA, flags: MOUSEEVENTF_WHEEL }]);
        assert_eq!(t.translate(&InputMessage::Wheel { dy: -1.0 }), vec![Win32Input::Mouse { dx: 0, dy: 0, data: WHEEL_DELTA, flags: MOUSEEVENTF_WHEEL }]);
        assert!(t.translate(&InputMessage::Wheel { dy: 0.0 }).is_empty());
    }

    #[test]
    fn the_gamepad_presses_and_releases_what_changed() {
        let mut t = InputTranslator::default();
        let mut buttons = vec![false; 17];
        buttons[0] = true;
        buttons[7] = true;
        let first = t.translate(&InputMessage::Pad { buttons: buttons.clone(), axes: vec![0.0, -0.9, 0.0, 0.0] });
        assert!(first.contains(&key_input(key_code("Space").unwrap(), true)));
        assert!(first.contains(&key_input(key_code("KeyW").unwrap(), true)));
        assert!(first.contains(&button_input(0, true).unwrap()));
        assert_eq!(first.len(), 3);
        assert!(t.translate(&InputMessage::Pad { buttons: buttons.clone(), axes: vec![0.0, -0.9, 0.0, 0.0] }).is_empty());
        let let_go = t.translate(&InputMessage::Pad { buttons: vec![false; 17], axes: vec![0.0, 0.1, 1.0, 0.0] });
        assert!(let_go.contains(&key_input(key_code("Space").unwrap(), false)));
        assert!(let_go.contains(&key_input(key_code("KeyW").unwrap(), false)));
        assert!(let_go.contains(&button_input(0, false).unwrap()));
        assert_eq!(let_go.last(), Some(&Win32Input::Mouse { dx: PAD_LOOK_PIXELS as i32, dy: 0, data: 0, flags: MOUSEEVENTF_MOVE }));
        assert_eq!(t.holding(), 0);
    }

    #[test]
    fn a_key_held_on_the_keyboard_is_not_released_by_the_gamepad() {
        let mut t = InputTranslator::default();
        t.translate(&InputMessage::Key { code: "KeyW".into(), down: true });
        assert!(t.translate(&InputMessage::Pad { buttons: vec![], axes: vec![0.0, -1.0] }).is_empty());
        assert!(t.translate(&InputMessage::Pad { buttons: vec![], axes: vec![0.0, 0.0] }).is_empty());
        assert_eq!(t.holding(), 1);
    }

    #[test]
    fn stopping_releases_everything_still_held() {
        let mut recorder = Recorder::default();
        let mut play = RemotePlay::new("Pixel 9", &mut recorder);
        assert_eq!(play.banner(), "Remote Play: connected from Pixel 9");
        assert_eq!(play.on_message(r#"{"t":"key","code":"ShiftLeft","down":true}"#), Ok(1));
        assert_eq!(play.on_message(r#"{"t":"button","button":0,"down":true}"#), Ok(1));
        assert_eq!(play.on_message(r#"{"t":"pad","buttons":[false,true],"axes":[]}"#), Ok(1));
        assert!(play.on_message("garbage").is_err());
        assert_eq!(play.stop(), Ok(3));
        assert_eq!(play.stop(), Ok(0));
        let sent = &recorder.sent;
        assert!(sent.contains(&key_input(key_code("ShiftLeft").unwrap(), false)));
        assert!(sent.contains(&key_input(key_code("ControlLeft").unwrap(), false)));
        assert_eq!(sent.last(), Some(&button_input(0, false).unwrap()));
    }

    #[test]
    fn a_release_message_lets_go_of_everything() {
        let mut t = InputTranslator::default();
        t.translate(&InputMessage::Key { code: "KeyD".into(), down: true });
        assert_eq!(t.translate(&InputMessage::Release), vec![key_input(key_code("KeyD").unwrap(), false)]);
        assert_eq!(t.holding(), 0);
    }

    #[test]
    fn the_unbuilt_parts_say_so() {
        assert_eq!(NotBuilt.next_frame(), Err(NOT_BUILT.to_string()));
        assert!(NotBuilt.encode(&Frame { width: 1, height: 1, bgra: vec![0; 4] }).is_err());
        assert!(PeerConnection::send_video(&mut NotBuilt, &[]).is_err());
    }

    #[cfg(windows)]
    #[test]
    fn the_win32_input_record_has_the_size_send_input_expects() {
        let expected = if cfg!(target_pointer_width = "64") { 40 } else { 28 };
        assert_eq!(size_of::<win32::Input>(), expected);
        let raw = win32::raw(&Win32Input::Mouse { dx: 0, dy: 0, data: -WHEEL_DELTA, flags: MOUSEEVENTF_WHEEL });
        assert_eq!(raw.kind, INPUT_MOUSE);
        assert_eq!(unsafe { raw.data.mouse.mouse_data }, (-WHEEL_DELTA) as u32);
        let key = win32::raw(&key_input(key_code("KeyW").unwrap(), true));
        assert_eq!((key.kind, unsafe { key.data.keyboard.scan }), (INPUT_KEYBOARD, 0x11));
    }
}
