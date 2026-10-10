//! Playing in the shared online match. Your pawn moves here, exactly as offline, and its position goes to the server
//! ten times a second; everything else (what you hit, what a chest holds, your health and ammo, who is left) is the
//! server's word, arriving as `ServerMessage`s. Nothing here touches the network: `receive` takes the server's
//! messages and `take_outbox` hands back what to send, so the page's socket and the tests drive it the same way.

use crate::bridge::{self, Match};
use crate::game::FrameInput;
use crate::player::{Input, Phase, Player, Terrain, MAX_HEALTH, MAX_SHIELD};
use crate::protocol::*;
use crate::stream::Draw;
use crate::terrain::{Camera, HeightMap};
use crate::weapons::{Slot, WeaponKind, SLOTS};
use std::collections::VecDeque;

const MOVE_EVERY: f64 = TICK_MS as f64 / 1000.0;
const PAWN_HALF_HEIGHT: f32 = 90.0;
const REACH: f32 = 300.0;
const REACH_UP: f32 = 500.0;
const HIT_MARKER_SECONDS: f64 = 0.25;
const HURT_SECONDS: f64 = 0.5;
const TOAST_SECONDS: f64 = 3.0;
const TOASTS: usize = 4;

pub struct Online {
    pub you: Player,
    pub feed: Match,
    pub sensitivity: f32,
    pub invert_y: bool,
    terrain: Terrain,
    outbox: Vec<ClientMessage>,
    cheats: CheatsView,
    toasts: VecDeque<(f64, String)>,
    hit_at: f64,
    hurt_at: f64,
    fire_latched: bool,
    seq: u32,
    last_move: f64,
    now: f64,
    kills: u32,
    killed_by: Option<String>,
    place: Option<u32>,
}

fn arrays_close(a: [f32; 3], b: [f32; 3]) -> f32 {
    ((a[0] - b[0]).powi(2) + (a[1] - b[1]).powi(2) + (a[2] - b[2]).powi(2)).sqrt()
}

impl Online {
    pub fn new(map: HeightMap, name: &str) -> Online {
        Online {
            you: Player::new(0, name),
            feed: Match::default(),
            sensitivity: 1.0,
            invert_y: false,
            terrain: Terrain::new(map),
            outbox: Vec::new(),
            cheats: CheatsView::default(),
            toasts: VecDeque::new(),
            hit_at: f64::NEG_INFINITY,
            hurt_at: f64::NEG_INFINITY,
            fire_latched: false,
            seq: 0,
            last_move: f64::NEG_INFINITY,
            now: 0.0,
            kills: 0,
            killed_by: None,
            place: None,
        }
    }

    /// The island's meshes to stand on and stop at, once streaming has started.
    pub fn set_solid(&mut self, solid: Option<std::rc::Rc<std::cell::RefCell<crate::collide::World>>>) {
        self.terrain.solid = solid;
    }

    pub fn welcomed(&self) -> bool {
        self.feed.you.is_some()
    }

    pub fn take_outbox(&mut self) -> Vec<ClientMessage> {
        std::mem::take(&mut self.outbox)
    }

    fn server_time(&self) -> Option<f64> {
        self.feed.snapshots.server_time(self.now)
    }

    /// Seconds until the bus leaves, while it has not.
    pub fn waiting(&self) -> Option<f64> {
        let (bus, t) = (self.feed.bus?, self.server_time()?);
        (t < bus.depart_at).then(|| bus.depart_at - t)
    }

    pub fn over(&self) -> bool {
        self.feed.ended.is_some() || (self.welcomed() && !self.you.alive)
    }

    fn toast(&mut self, text: String) {
        self.toasts.push_back((self.now, text));
        while self.toasts.len() > TOASTS {
            self.toasts.pop_front();
        }
    }

    /// One message from the server, at our local time `now` (seconds).
    pub fn receive(&mut self, message: ServerMessage, now: f64) {
        self.now = self.now.max(now);
        match &message {
            ServerMessage::Welcome { you, spawn, .. } => {
                self.you.id = *you;
                self.you.pos = [spawn[0], spawn[1], spawn[2] - PAWN_HALF_HEIGHT];
                self.you.phase = Phase::Bus;
            }
            ServerMessage::State { actors, players_left, .. } => {
                if let Some(me) = actors.iter().find(|a| a.id == self.you.id && self.welcomed()) {
                    if me.health + me.shield < self.you.health + self.you.shield {
                        self.hurt_at = now;
                    }
                    self.you.health = me.health;
                    self.you.shield = me.shield;
                    if self.you.alive && !me.alive {
                        self.you.alive = false;
                        self.place.get_or_insert(players_left + 1);
                    }
                }
            }
            ServerMessage::Eliminated { victim, by, cause } => {
                if *by == Some(self.you.id) && *victim != self.you.id {
                    self.kills += 1;
                }
                if *victim == self.you.id {
                    self.killed_by = Some(match (cause, by) {
                        (Cause::Storm, _) => "the storm".to_string(),
                        (_, Some(k)) => self.feed.name_of(*k),
                        _ => "a fall".to_string(),
                    });
                    self.place.get_or_insert(self.feed.players_left.max(1));
                }
            }
            ServerMessage::Inventory { inventory, got } => {
                self.apply_inventory(inventory);
                for g in got.clone() {
                    self.toast(g);
                }
            }
            ServerMessage::Hit { eliminated, .. } => {
                self.hit_at = now;
                if *eliminated {
                    self.toast("Eliminated".into());
                }
            }
            ServerMessage::Teleport { pos } => {
                self.you.pos = [pos[0], pos[1], pos[2] - PAWN_HALF_HEIGHT];
                self.you.vel = [0.0; 3];
                if self.you.phase == Phase::Bus {
                    self.you.jump_out();
                }
                if self.terrain.floor(self.you.pos[0], self.you.pos[1]) >= self.you.pos[2] - 1.0 {
                    self.you.phase = Phase::Ground;
                    self.you.on_ground = true;
                }
            }
            ServerMessage::Cheats { cheats, said } => {
                self.cheats = *cheats;
                self.you.cheats.fly = cheats.fly;
                self.you.cheats.ammo = cheats.ammo;
                self.you.inventory.infinite = cheats.ammo;
                self.toast(said.clone());
            }
            _ => {}
        }
        self.feed.apply(message, now);
    }

    /// The server's hotbar and ammo; the weapon you hold and any reload or cooldown stay as they are here.
    fn apply_inventory(&mut self, view: &InventoryView) {
        let inv = &mut self.you.inventory;
        for i in 0..SLOTS {
            inv.slots[i] = view.slots.get(i).cloned().flatten().and_then(|s| WeaponKind::from_asset(&s.weapon).map(|kind| Slot { kind, loaded: s.loaded }));
        }
        inv.ammo = view.ammo;
        if inv.selected > 0 && inv.slots[inv.selected - 1].is_none() {
            inv.select(0);
        }
    }

    fn movement(input: &FrameInput) -> Input {
        let mut m = Input::from_keys(|code| input.held.contains(code));
        m.forward = (m.forward - input.stick.1).clamp(-1.0, 1.0);
        m.right = (m.right + input.stick.0).clamp(-1.0, 1.0);
        m.jump = input.pressed.iter().any(|c| c == "Space");
        m
    }

    fn nearest_item(&self) -> Option<&Item> {
        let p = &self.you;
        if p.phase != Phase::Ground || !p.alive {
            return None;
        }
        self.feed
            .items
            .iter()
            .filter(|i| !i.opened && (i.pos[2] - p.pos[2]).abs() < REACH_UP)
            .map(|i| (i, ((i.pos[0] - p.pos[0]).powi(2) + (i.pos[1] - p.pos[1]).powi(2)).sqrt()))
            .filter(|(_, d)| *d <= REACH)
            .min_by(|a, b| a.1.total_cmp(&b.1))
            .map(|(i, _)| i)
    }

    pub fn prompt(&self) -> Option<String> {
        let item = self.nearest_item()?;
        Some(match item.kind {
            ItemKind::Chest => "Open chest".to_string(),
            ItemKind::AmmoBox => "Open ammo box".to_string(),
            ItemKind::Pickup => format!("Pick up {}", WeaponKind::from_asset(&item.asset).map(|w| w.stats().name).unwrap_or("item")),
        })
    }

    fn actions(&mut self, input: &FrameInput) {
        for code in &input.pressed {
            match code.as_str() {
                "KeyF" => self.you.inventory.select(0),
                "KeyR" => {
                    self.you.inventory.reload();
                    self.outbox.push(ClientMessage::Reload { slot: self.you.inventory.selected as u32 });
                }
                "KeyE" => {
                    if let Some(id) = self.nearest_item().map(|i| i.id) {
                        self.outbox.push(ClientMessage::Interact { item: id });
                    }
                }
                digit if digit.starts_with("Digit") => {
                    if let Ok(n) = digit[5..].parse::<usize>() {
                        if (1..=SLOTS).contains(&n) && self.you.inventory.slots[n - 1].is_some() {
                            self.you.inventory.select(n);
                        }
                    }
                }
                _ => {}
            }
        }
        if input.wheel != 0 {
            self.you.inventory.cycle(input.wheel.signum());
        }
    }

    fn shoot(&mut self, fire: bool, camera: &Camera) {
        if !fire {
            self.fire_latched = false;
            return;
        }
        if self.you.phase != Phase::Ground {
            return;
        }
        let automatic = self.you.inventory.current().stats().automatic;
        if self.fire_latched && !automatic {
            return;
        }
        if self.you.inventory.try_fire().is_none() {
            return;
        }
        self.fire_latched = true;
        let f = camera.forward();
        let back = self.you.camera_back();
        let origin = [camera.position[0] + f[0] * back, camera.position[1] + f[1] * back, camera.position[2] + f[2] * back];
        self.seq = self.seq.wrapping_add(1);
        self.outbox.push(ClientMessage::Fire { seq: self.seq, slot: self.you.inventory.selected as u32, origin, dir: f });
    }

    fn ride_the_bus(&mut self, jump: bool) {
        let (Some(bus), Some(t)) = (self.feed.bus, self.server_time()) else { return };
        self.you.ride(bus.at(t));
        if self.you.phase == Phase::Bus {
            if (jump && t >= bus.drop_from) || t >= bus.drop_until {
                self.you.jump_out();
            }
        }
    }

    /// One frame at local time `now`: move, act, and queue what the server needs to hear.
    pub fn frame(&mut self, input: &FrameInput, dt: f32, fov: f32, now: f64) {
        self.now = now;
        let pitch_sign = if self.invert_y { -1.0 } else { 1.0 };
        self.you.look(input.look.0 * self.sensitivity, input.look.1 * self.sensitivity * pitch_sign);
        if self.welcomed() && self.you.alive && self.feed.ended.is_none() {
            let movement = Self::movement(input);
            if self.you.phase == Phase::Bus {
                self.ride_the_bus(movement.jump);
            } else {
                self.actions(input);
                self.you.update(&movement, dt, &self.terrain);
                self.you.inventory.tick(dt);
                let camera = self.camera(fov);
                self.shoot(input.fire, &camera);
            }
            if now - self.last_move >= MOVE_EVERY {
                self.last_move = now;
                self.seq = self.seq.wrapping_add(1);
                let p = self.you.pos;
                self.outbox.push(ClientMessage::Move { seq: self.seq, pos: [p[0], p[1], p[2] + PAWN_HALF_HEIGHT], yaw: self.you.yaw, pitch: self.you.pitch, pose: self.you.pose() });
            }
        }
        while self.toasts.front().is_some_and(|(t, _)| now - t > TOAST_SECONDS) {
            self.toasts.pop_front();
        }
    }

    pub fn admin(&mut self, command: &str) {
        self.outbox.push(ClientMessage::Admin { command: command.to_string() });
    }

    pub fn leave(&mut self) {
        self.outbox.push(ClientMessage::Leave);
    }

    pub fn camera(&self, fov: f32) -> Camera {
        self.you.camera(&self.terrain, fov)
    }

    pub fn storm(&self) -> Option<StormView> {
        self.feed.storm
    }

    /// Everyone as the server last showed them, except you: you are drawn where you are here, so your own pawn never lags.
    pub fn instances(&self, props: bridge::Props, lengths: &std::collections::HashMap<u8, f32>) -> (Vec<f32>, Vec<Draw>) {
        let mut actors: Vec<Actor> = self.feed.snapshots.sample(self.now).into_iter().filter(|a| Some(a.id) != self.feed.you).collect();
        if self.welcomed() && self.you.phase != Phase::Bus {
            actors.push(self.you.actor(ActorKind::Player));
        }
        let bus = match (self.feed.bus, self.server_time()) {
            (Some(b), Some(t)) if t < b.depart_at + b.duration => Some((b.at(t), b.yaw())),
            _ => None,
        };
        bridge::prop_scene(&actors, &self.feed.items, None, bus, props, self.now as f32, lengths)
    }

    pub fn hud_json(&self) -> String {
        let you = &self.you;
        let inv = &you.inventory;
        let stats = inv.current().stats();
        let slots: Vec<serde_json::Value> = (0..=SLOTS)
            .map(|i| {
                let kind = if i == 0 { Some(WeaponKind::Pickaxe) } else { inv.slots[i - 1].map(|s| s.kind) };
                let loaded = if i == 0 { None } else { inv.slots[i - 1].map(|s| s.loaded) };
                serde_json::json!({ "name": kind.map(|k| k.stats().name), "loaded": loaded })
            })
            .collect();
        let won = self.feed.ended == Some(Some(you.id)) && you.alive;
        let ended = if won {
            serde_json::json!({ "won": true, "place": 1, "kills": self.kills })
        } else if self.welcomed() && !you.alive {
            serde_json::json!({ "won": false, "by": self.killed_by, "place": self.place, "kills": self.kills })
        } else if let Some(winner) = self.feed.ended {
            serde_json::json!({ "won": false, "by": winner.map(|w| self.feed.name_of(w)), "place": self.place.unwrap_or(2), "kills": self.kills, "over": true })
        } else {
            serde_json::Value::Null
        };
        let bus = self.feed.bus;
        let t = self.server_time().unwrap_or(0.0);
        serde_json::json!({
            "online": true,
            "waiting": self.waiting(),
            "error": self.feed.error,
            "admin": self.feed.admin,
            "phase": you.phase.name(),
            "health": you.health.round(),
            "shield": you.shield.round(),
            "max_health": MAX_HEALTH,
            "max_shield": MAX_SHIELD,
            "weapon": stats.name,
            "loaded": inv.slot().map(|s| s.loaded),
            "magazine": stats.magazine,
            "reserve": stats.ammo.map(|a| inv.reserve(a)),
            "reloading": inv.reloading > 0.0,
            "slot": inv.selected,
            "slots": slots,
            "players_left": self.feed.players_left,
            "kills": self.kills,
            "storm": self.feed.storm,
            "feed": self.feed.feed,
            "toasts": self.toasts.iter().map(|(_, t)| t.clone()).collect::<Vec<_>>(),
            "prompt": self.prompt(),
            "pos": [you.pos[0].round(), you.pos[1].round(), you.pos[2].round()],
            "yaw": you.yaw.round(),
            "bus": bus.map(|b| { let at = b.at(t); serde_json::json!({ "from": [b.from[0], b.from[1]], "to": [b.to[0], b.to[1]], "at": [at[0].round(), at[1].round()], "done": t >= b.depart_at + b.duration }) }).unwrap_or(serde_json::json!({ "from": [0, 0], "to": [0, 0], "at": [0, 0], "done": true })),
            "hit": self.now - self.hit_at < HIT_MARKER_SECONDS,
            "hurt": self.now - self.hurt_at < HURT_SECONDS,
            "time": t,
            "ended": ended,
            "cheats": { "fly": self.cheats.fly, "god": self.cheats.god, "ammo": self.cheats.ammo },
        })
        .to_string()
    }

    pub fn debug_json(&self) -> String {
        let me = self.you.pos;
        let near = self.feed.snapshots.latest().unwrap_or(&[]).iter().filter(|a| a.alive && a.id != self.you.id).map(|a| (a, arrays_close(a.pos, me))).min_by(|a, b| a.1.total_cmp(&b.1));
        serde_json::json!({
            "pos": me,
            "bot": near.map(|(a, d)| serde_json::json!({ "name": a.name, "distance": d.round() })),
            "item": serde_json::Value::Null,
            "bots_alive": self.feed.players_left,
            "items": self.feed.items.len(),
        })
        .to_string()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::player::tests::flat;

    fn bus() -> BusView {
        BusView { from: [0.0, 0.0, 10_000.0], to: [20_000.0, 0.0, 10_000.0], depart_at: 20.0, duration: 20.0, drop_from: 22.0, drop_until: 36.0 }
    }

    fn welcomed(admin: bool) -> Online {
        let mut o = Online::new(flat(100, None).map, "Tester");
        o.receive(ServerMessage::Welcome { protocol: PROTOCOL, you: 1000, match_id: "m".into(), tick_ms: TICK_MS, spawn: [0.0, 0.0, 10_090.0], time: 10.0, bus: Some(bus()), admin }, 0.0);
        o
    }

    fn press(code: &str) -> FrameInput {
        FrameInput { pressed: vec![code.to_string()], ..Default::default() }
    }

    fn sent(o: &mut Online, f: impl Fn(&ClientMessage) -> bool) -> usize {
        o.take_outbox().iter().filter(|m| f(m)).count()
    }

    #[test]
    fn you_wait_ride_the_bus_jump_in_the_window_and_send_where_you_are() {
        let mut o = welcomed(false);
        assert!((o.waiting().unwrap() - 10.0).abs() < 1e-6);
        o.frame(&press("Space"), 0.1, 80.0, 1.0);
        assert_eq!(o.you.phase, Phase::Bus, "no jumping before the bus leaves");
        assert!(sent(&mut o, |m| matches!(m, ClientMessage::Move { .. })) == 1);
        o.frame(&FrameInput::default(), 0.1, 80.0, 16.0);
        assert_eq!(o.waiting(), None);
        assert!(o.you.pos[0] > 4_000.0, "the pawn rides along: {:?}", o.you.pos);
        o.frame(&press("Space"), 0.1, 80.0, 16.5);
        assert_eq!(o.you.phase, Phase::Skydive);
        let mut late = welcomed(false);
        late.frame(&FrameInput::default(), 0.1, 80.0, 30.0);
        assert_ne!(late.you.phase, Phase::Bus, "everyone is out when the drop window closes");
        let moves = late.take_outbox();
        let Some(ClientMessage::Move { pos, .. }) = moves.last() else { panic!("{moves:?}") };
        assert!((pos[2] - (late.you.pos[2] + PAWN_HALF_HEIGHT)).abs() < 1e-3, "the server hears the pawn's centre");
    }

    #[test]
    fn health_ammo_and_loot_come_from_the_server() {
        let mut o = welcomed(false);
        o.you.phase = Phase::Ground;
        o.you.pos = [500.0, 500.0, 100.0];
        o.receive(ServerMessage::Items { items: vec![Item { id: 9, kind: ItemKind::Chest, pos: [550.0, 500.0, 100.0], asset: String::new(), count: 1, opened: false }] }, 1.0);
        assert_eq!(o.prompt().as_deref(), Some("Open chest"));
        o.frame(&press("KeyE"), 0.05, 80.0, 1.1);
        assert_eq!(sent(&mut o, |m| *m == ClientMessage::Interact { item: 9 }), 1);
        o.receive(ServerMessage::Inventory { inventory: InventoryView { slots: vec![Some(SlotView { weapon: "WID_Assault_Auto_Athena_C_Ore_T02".into(), loaded: 30 }), None, None, None, None], ammo: [0, 60, 0] }, got: vec!["Assault Rifle".into()] }, 1.2);
        o.you.inventory.select(1);
        assert_eq!(o.you.inventory.current(), WeaponKind::AssaultRifle);
        let hud: serde_json::Value = serde_json::from_str(&o.hud_json()).unwrap();
        assert_eq!((hud["loaded"].as_u64(), hud["reserve"].as_u64(), hud["toasts"][0].as_str()), (Some(30), Some(60), Some("Assault Rifle")));
        o.frame(&FrameInput { fire: true, ..Default::default() }, 0.3, 80.0, 1.5);
        assert_eq!(sent(&mut o, |m| matches!(m, ClientMessage::Fire { slot: 1, .. })), 1);
        let me = bridge::Actor { id: 1000, kind: ActorKind::Player, name: "Tester".into(), pos: [500.0, 500.0, 190.0], yaw: 0.0, health: 60.0, shield: 0.0, alive: true, pose: 0 };
        o.receive(ServerMessage::State { tick: 1, time: 11.0, actors: vec![me.clone()], storm: None, players_left: 3 }, 1.6);
        let hud: serde_json::Value = serde_json::from_str(&o.hud_json()).unwrap();
        assert_eq!((hud["health"].as_f64(), hud["hurt"].as_bool()), (Some(60.0), Some(true)));
        o.receive(ServerMessage::Eliminated { victim: 1000, by: None, cause: Cause::Storm }, 2.0);
        o.receive(ServerMessage::State { tick: 2, time: 12.0, actors: vec![bridge::Actor { alive: false, health: 0.0, ..me }], storm: None, players_left: 2 }, 2.1);
        assert!(o.over());
        let hud: serde_json::Value = serde_json::from_str(&o.hud_json()).unwrap();
        assert_eq!((hud["ended"]["won"].as_bool(), hud["ended"]["by"].as_str()), (Some(false), Some("the storm")));
    }

    #[test]
    fn admin_commands_go_to_the_server_and_its_answer_switches_them() {
        let mut o = welcomed(true);
        o.admin("fly");
        assert_eq!(sent(&mut o, |m| *m == ClientMessage::Admin { command: "fly".into() }), 1);
        o.receive(ServerMessage::Cheats { cheats: CheatsView { fly: true, god: false, ammo: true }, said: "Fly on".into() }, 1.0);
        assert!(o.you.cheats.fly && o.you.inventory.infinite);
        o.receive(ServerMessage::Teleport { pos: [1_000.0, 2_000.0, 190.0] }, 1.1);
        assert_eq!(o.you.pos, [1_000.0, 2_000.0, 100.0]);
        assert_ne!(o.you.phase, Phase::Bus);
        let hud: serde_json::Value = serde_json::from_str(&o.hud_json()).unwrap();
        assert_eq!((hud["admin"].as_bool(), hud["cheats"]["fly"].as_bool(), hud["toasts"][0].as_str()), (Some(true), Some(true), Some("Fly on")));
    }

    #[test]
    fn winning_ends_with_a_victory() {
        let mut o = welcomed(false);
        o.receive(ServerMessage::Eliminated { victim: 3, by: Some(1000), cause: Cause::Player }, 1.0);
        o.receive(ServerMessage::End { winner: Some(1000) }, 1.1);
        let hud: serde_json::Value = serde_json::from_str(&o.hud_json()).unwrap();
        assert_eq!((hud["ended"]["won"].as_bool(), hud["ended"]["kills"].as_u64()), (Some(true), Some(1)));
    }
}
