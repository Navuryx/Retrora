//! The browser match protocol: JSON text frames tagged by `t`. One file for both ends: the browser builds it as
//! `crate::protocol` and the game server includes the same file with `#[path]`, so the two cannot drift apart.
//! Only `serde` and `serde_json` may be used here.

use serde::{Deserialize, Serialize};

pub const PROTOCOL: u32 = 2;
/// Server ticks and the client's move rate.
pub const TICK_MS: u32 = 100;
pub const MAX_FRAME: usize = 64 * 1024;

#[derive(Serialize, Deserialize, Debug, Clone, PartialEq)]
#[serde(tag = "t", rename_all = "snake_case")]
pub enum ClientMessage {
    Join { protocol: u32, token: String, name: String, build: String },
    /// `pos` is the pawn's centre (feet + 90) in Unreal units; `pose` what the pawn is doing (see `Actor::pose`).
    Move {
        seq: u32,
        pos: [f32; 3],
        yaw: f32,
        pitch: f32,
        #[serde(default)]
        pose: u8,
    },
    /// A shot from hotbar `slot` (0 is the pickaxe) along `dir` from `origin`; the server decides what it hits.
    Fire { seq: u32, slot: u32, origin: [f32; 3], dir: [f32; 3] },
    /// Open a chest or ammo box, or pick up a weapon: item `item` from the last item list.
    Interact { item: u32 },
    Reload { slot: u32 },
    /// An admin panel command (`fly`, `god`, `ammo`, `heal`, `give:<rifle|shotgun|pistol>`, `tp:<x>,<y>`, `win`).
    Admin { command: String },
    Leave,
}

#[derive(Serialize, Deserialize, Debug, Clone, Copy, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum ActorKind {
    Player,
    Bot,
}

#[derive(Serialize, Deserialize, Debug, Clone, PartialEq)]
pub struct Actor {
    pub id: u32,
    pub kind: ActorKind,
    pub name: String,
    pub pos: [f32; 3],
    pub yaw: f32,
    pub health: f32,
    pub shield: f32,
    pub alive: bool,
    /// What it is doing, for its animation: 0 idle, 1 jog, 2 skydive, 3 glide, 4 crouch, 5 lobby, 6 sprint.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub pose: u8,
}

#[derive(Serialize, Deserialize, Debug, Clone, Copy, PartialEq)]
pub struct StormView {
    pub center: [f32; 2],
    pub radius: f32,
    pub next_center: [f32; 2],
    pub next_radius: f32,
    pub phase: u32,
    pub shrinking: bool,
    pub ends_in: f32,
    pub damage: f32,
}

#[derive(Serialize, Deserialize, Debug, Clone, Copy, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum ItemKind {
    Chest,
    AmmoBox,
    Pickup,
}

/// A chest, an ammo box or a weapon on the ground. A pickup that has been taken comes back once with `opened` set.
#[derive(Serialize, Deserialize, Debug, Clone, PartialEq)]
pub struct Item {
    pub id: u32,
    pub kind: ItemKind,
    pub pos: [f32; 3],
    #[serde(default)]
    pub asset: String,
    #[serde(default)]
    pub count: u32,
    #[serde(default)]
    pub opened: bool,
}

#[derive(Serialize, Deserialize, Debug, Clone, Copy, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum Cause {
    Player,
    Bot,
    Storm,
}

/// The battle bus, in server time: it leaves `from` at `depart_at`, reaches `to` after `duration`, and anyone may jump
/// between `drop_from` and `drop_until` (everyone still aboard is thrown out then).
#[derive(Serialize, Deserialize, Debug, Clone, Copy, PartialEq)]
pub struct BusView {
    pub from: [f32; 3],
    pub to: [f32; 3],
    pub depart_at: f64,
    pub duration: f64,
    pub drop_from: f64,
    pub drop_until: f64,
}

impl BusView {
    pub fn at(&self, time: f64) -> [f32; 3] {
        let t = if self.duration > 0.0 { ((time - self.depart_at) / self.duration).clamp(0.0, 1.0) as f32 } else { 0.0 };
        [self.from[0] + (self.to[0] - self.from[0]) * t, self.from[1] + (self.to[1] - self.from[1]) * t, self.from[2]]
    }

    pub fn yaw(&self) -> f32 {
        (self.to[1] - self.from[1]).atan2(self.to[0] - self.from[0]).to_degrees()
    }
}

/// One hotbar slot: the weapon by its asset name (see `WeaponKind::from_asset`) and the rounds in it.
#[derive(Serialize, Deserialize, Debug, Clone, PartialEq)]
pub struct SlotView {
    pub weapon: String,
    pub loaded: u32,
}

/// Your hotbar (slots 1 to 5; the pickaxe is always there) and reserve ammo: light, medium, shells.
#[derive(Serialize, Deserialize, Debug, Clone, PartialEq, Default)]
pub struct InventoryView {
    pub slots: Vec<Option<SlotView>>,
    pub ammo: [u32; 3],
}

#[derive(Serialize, Deserialize, Debug, Clone, Copy, PartialEq, Default)]
pub struct CheatsView {
    pub fly: bool,
    pub god: bool,
    pub ammo: bool,
}

#[derive(Serialize, Deserialize, Debug, Clone, PartialEq)]
#[serde(tag = "t", rename_all = "snake_case")]
pub enum ServerMessage {
    Welcome {
        protocol: u32,
        you: u32,
        match_id: String,
        tick_ms: u32,
        spawn: [f32; 3],
        /// Server seconds when this was sent, to line the clocks up.
        #[serde(default)]
        time: f64,
        #[serde(default)]
        bus: Option<BusView>,
        /// The account may use the admin panel (the server checks every command again).
        #[serde(default)]
        admin: bool,
    },
    State { tick: u64, time: f64, actors: Vec<Actor>, storm: Option<StormView>, players_left: u32 },
    Items { items: Vec<Item> },
    /// Items that changed since the last list (opened, appeared, taken).
    ItemsChanged { items: Vec<Item> },
    Eliminated { victim: u32, by: Option<u32>, cause: Cause },
    End { winner: Option<u32> },
    Error { reason: String },
    /// Your hotbar and ammo after anything that changed them; `got` names what you just picked up.
    Inventory {
        inventory: InventoryView,
        #[serde(default)]
        got: Vec<String>,
    },
    /// One of your shots hit `target`.
    Hit { target: u32, damage: f32, eliminated: bool },
    /// The server moved you (admin teleport).
    Teleport { pos: [f32; 3] },
    /// Your admin switches, and what the last command did.
    Cheats { cheats: CheatsView, said: String },
}

fn is_zero(v: &u8) -> bool {
    *v == 0
}

pub fn encode<T: Serialize>(message: &T) -> String {
    serde_json::to_string(message).unwrap_or_default()
}

pub fn decode_server(text: &str) -> Result<ServerMessage, String> {
    serde_json::from_str(text).map_err(|e| format!("unreadable match message: {e}"))
}

pub fn decode_client(text: &str) -> Result<ClientMessage, String> {
    if text.len() > MAX_FRAME {
        return Err("frame too large".into());
    }
    serde_json::from_str(text).map_err(|e| format!("bad message: {e}"))
}

#[cfg(test)]
mod protocol_tests {
    use super::*;

    #[test]
    fn client_messages_read_as_written() {
        let join = decode_client(r#"{"t":"join","protocol":2,"token":"x","name":"Jonesy","build":"1.8.1"}"#).unwrap();
        assert_eq!(join, ClientMessage::Join { protocol: 2, token: "x".into(), name: "Jonesy".into(), build: "1.8.1".into() });
        let fire = ClientMessage::Fire { seq: 7, slot: 1, origin: [1.0, 2.0, 3.0], dir: [0.0, 1.0, 0.0] };
        assert_eq!(decode_client(&encode(&fire)).unwrap(), fire);
        assert_eq!(decode_client(r#"{"t":"interact","item":12}"#).unwrap(), ClientMessage::Interact { item: 12 });
        assert_eq!(decode_client(r#"{"t":"admin","command":"tp:1,2"}"#).unwrap(), ClientMessage::Admin { command: "tp:1,2".into() });
        assert_eq!(decode_client(r#"{"t":"leave"}"#).unwrap(), ClientMessage::Leave);
        assert!(decode_client(&"x".repeat(MAX_FRAME + 1)).is_err());
    }

    #[test]
    fn server_messages_round_trip_and_old_welcomes_still_read() {
        let doc = r#"{"t":"state","tick":812,"time":81.2,"players_left":19,"actors":[{"id":3,"kind":"bot","name":"Bot 03","pos":[-1220.5,1730.0,1294.2],"yaw":42.0,"health":100.0,"shield":50.0,"alive":true}],"storm":{"center":[-1500.0,1500.0],"radius":24210.0,"next_center":[-1500.0,1500.0],"next_radius":15000.0,"phase":0,"shrinking":true,"ends_in":11.4,"damage":1.0}}"#;
        let parsed = decode_server(doc).unwrap();
        let again: serde_json::Value = serde_json::from_str(&encode(&parsed)).unwrap();
        assert_eq!(again, serde_json::from_str::<serde_json::Value>(doc).unwrap());
        let old = decode_server(r#"{"t":"welcome","protocol":1,"you":1000,"match_id":"m","tick_ms":100,"spawn":[0,0,1]}"#).unwrap();
        assert!(matches!(old, ServerMessage::Welcome { bus: None, admin: false, .. }));
        let inv = ServerMessage::Inventory { inventory: InventoryView { slots: vec![Some(SlotView { weapon: "WID_Assault".into(), loaded: 30 }), None], ammo: [0, 60, 0] }, got: vec!["Assault Rifle".into()] };
        assert_eq!(decode_server(&encode(&inv)).unwrap(), inv);
        let items = serde_json::to_value(ServerMessage::ItemsChanged { items: vec![Item { id: 1, kind: ItemKind::AmmoBox, pos: [0.0; 3], asset: String::new(), count: 0, opened: true }] }).unwrap();
        assert_eq!((items["t"].as_str(), items["items"][0]["kind"].as_str()), (Some("items_changed"), Some("ammo_box")));
    }

    #[test]
    fn the_bus_flies_from_start_to_end_in_server_time() {
        let bus = BusView { from: [0.0, 0.0, 10_000.0], to: [1_000.0, 0.0, 10_000.0], depart_at: 20.0, duration: 10.0, drop_from: 21.0, drop_until: 29.0 };
        assert_eq!(bus.at(0.0), [0.0, 0.0, 10_000.0]);
        assert_eq!(bus.at(25.0), [500.0, 0.0, 10_000.0]);
        assert_eq!(bus.at(99.0), [1_000.0, 0.0, 10_000.0]);
        assert_eq!(bus.yaw(), 0.0);
    }
}
