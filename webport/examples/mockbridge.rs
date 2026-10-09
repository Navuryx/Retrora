use retrora_web::bridge::{self, Actor, ActorKind, Cause, ClientMessage, Item, ItemKind, ServerMessage, StormView, PROTOCOL};
use retrora_web::terrain::HeightMap;
use sha1::{Digest, Sha1};
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

const USAGE: &str = "usage: cargo run --release --example mockbridge -- [--port 8790] [--bots 24] [--center x,y] [--area 9000] [--seed n] [--heights file] [--actors file]";
const WS_GUID: &str = "258EAFA5-E914-47DA-95CA-C5AB0DC85B11";
const TICK: Duration = Duration::from_millis(100);
const MAX_FRAME: u64 = 64 * 1024;
const PAWN_HALF_HEIGHT: f32 = 90.0;
const WALK_SPEED: f32 = 450.0;
const CHEST_REACH: f32 = 250.0;
const FIGHT_EVERY: f32 = 6.0;
const STORM_WAIT: f32 = 20.0;
const STORM_SHRINK: f32 = 30.0;
const STORM_RADII: [f32; 5] = [30_000.0, 15_000.0, 7_000.0, 3_000.0, 800.0];
const STORM_DAMAGE: f32 = 4.0;

struct Config {
    port: u16,
    bots: u32,
    center: [f32; 2],
    area: f32,
    seed: u64,
    heights: PathBuf,
    actors: PathBuf,
}

fn data_file(name: &str) -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("..").join("data").join(name)
}

fn config() -> Result<Config, String> {
    let mut c = Config {
        port: 8790,
        bots: 24,
        center: [-1500.0, 1500.0],
        area: 9000.0,
        seed: 7,
        heights: data_file("heights-1.8.1.bin"),
        actors: data_file("map-actors-1.8.1.json"),
    };
    let mut args = std::env::args().skip(1);
    while let Some(a) = args.next() {
        let mut value = || args.next().ok_or_else(|| format!("{a} needs a value"));
        match a.as_str() {
            "--port" => c.port = value()?.parse().map_err(|_| "--port needs a number")?,
            "--bots" => c.bots = value()?.parse::<u32>().map_err(|_| "--bots needs a number")?.clamp(1, 99),
            "--area" => c.area = value()?.parse::<f32>().map_err(|_| "--area needs a number")?.max(1000.0),
            "--seed" => c.seed = value()?.parse().map_err(|_| "--seed needs a number")?,
            "--heights" => c.heights = PathBuf::from(value()?),
            "--actors" => c.actors = PathBuf::from(value()?),
            "--center" => {
                let v = value()?;
                let (x, y) = v.split_once(',').ok_or("--center needs x,y")?;
                c.center = [x.trim().parse().map_err(|_| "--center needs x,y")?, y.trim().parse().map_err(|_| "--center needs x,y")?];
            }
            _ => return Err(USAGE.into()),
        }
    }
    Ok(c)
}

struct Rng(u64);

impl Rng {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0
    }

    fn unit(&mut self) -> f32 {
        (self.next() >> 40) as f32 / (1u64 << 24) as f32
    }

    fn range(&mut self, lo: f32, hi: f32) -> f32 {
        lo + (hi - lo) * self.unit()
    }
}

struct Bot {
    actor: Actor,
    goal: [f32; 2],
}

struct Client {
    id: u32,
    out: TcpStream,
    name: String,
    pos: Option<[f32; 3]>,
    yaw: f32,
    alive: bool,
}

struct World {
    config: Config,
    ground: HeightMap,
    rng: Rng,
    started: Instant,
    round_started: f32,
    tick: u64,
    bots: Vec<Bot>,
    clients: Vec<Client>,
    items: Vec<Item>,
    items_changed: bool,
    next_fight: f32,
    next_id: u32,
}

fn ground(map: &HeightMap, x: f32, y: f32) -> f32 {
    map.ground_at(x, y).unwrap_or(0.0)
}

fn load_items(path: &PathBuf, center: [f32; 2], area: f32, map: &HeightMap) -> Vec<Item> {
    let Ok(text) = std::fs::read_to_string(path) else {
        eprintln!("[mock] no map actors at {}, so no chests", path.display());
        return Vec::new();
    };
    let Ok(json) = serde_json::from_str::<serde_json::Value>(&text) else { return Vec::new() };
    let mut items = Vec::new();
    for a in json["actors"].as_array().into_iter().flatten() {
        let kind = match a["kind"].as_str() {
            Some("chest") => ItemKind::Chest,
            Some("ammobox") => ItemKind::AmmoBox,
            Some("floorloot") => ItemKind::Pickup,
            _ => continue,
        };
        let Some(l) = a["location"].as_array().filter(|l| l.len() == 3) else { continue };
        let pos = [l[0].as_f64().unwrap_or(0.0) as f32, l[1].as_f64().unwrap_or(0.0) as f32, l[2].as_f64().unwrap_or(0.0) as f32];
        if ((pos[0] - center[0]).powi(2) + (pos[1] - center[1]).powi(2)).sqrt() > area {
            continue;
        }
        let pos = if kind == ItemKind::Pickup { [pos[0], pos[1], pos[2].max(ground(map, pos[0], pos[1])) + 20.0] } else { pos };
        let asset = if kind == ItemKind::Pickup { "WID_Assault_Auto_Athena_C_Ore_T02".to_string() } else { String::new() };
        items.push(Item { id: 10_000 + items.len() as u32, kind, pos, asset, count: 1, opened: false });
    }
    items
}

impl World {
    fn now(&self) -> f32 {
        self.started.elapsed().as_secs_f32()
    }

    fn random_spot(&mut self) -> [f32; 2] {
        let angle = self.rng.range(0.0, std::f32::consts::TAU);
        let r = self.config.area * self.rng.unit().sqrt();
        [self.config.center[0] + r * angle.cos(), self.config.center[1] + r * angle.sin()]
    }

    fn spawn_bots(&mut self) {
        self.bots.clear();
        for id in 1..=self.config.bots {
            let at = self.random_spot();
            let goal = self.random_spot();
            let z = ground(&self.ground, at[0], at[1]) + PAWN_HALF_HEIGHT;
            let actor = Actor { id, kind: ActorKind::Bot, name: format!("Bot {id:02}"), pos: [at[0], at[1], z], yaw: 0.0, health: 100.0, shield: 50.0, alive: true };
            self.bots.push(Bot { actor, goal });
        }
        for item in &mut self.items {
            item.opened = false;
        }
        self.items_changed = true;
        self.round_started = self.now();
        self.next_fight = self.round_started + FIGHT_EVERY;
        println!("[mock] round started with {} bots", self.bots.len());
    }

    fn storm(&self) -> StormView {
        let t = self.now() - self.round_started;
        let period = STORM_WAIT + STORM_SHRINK;
        let phase = ((t / period) as usize).min(STORM_RADII.len() - 2);
        let into = t - phase as f32 * period;
        let (from, to) = (STORM_RADII[phase], STORM_RADII[phase + 1]);
        let shrinking = into > STORM_WAIT;
        let f = ((into - STORM_WAIT) / STORM_SHRINK).clamp(0.0, 1.0);
        let ends_in = if shrinking { period - into } else { STORM_WAIT - into };
        StormView {
            center: self.config.center,
            radius: from + (to - from) * f,
            next_center: self.config.center,
            next_radius: to,
            phase: phase as u32,
            shrinking,
            ends_in: ends_in.max(0.0),
            damage: STORM_DAMAGE,
        }
    }

    fn walk_bots(&mut self, dt: f32) {
        for i in 0..self.bots.len() {
            if !self.bots[i].actor.alive {
                continue;
            }
            let (pos, goal) = (self.bots[i].actor.pos, self.bots[i].goal);
            let (dx, dy) = (goal[0] - pos[0], goal[1] - pos[1]);
            let d = (dx * dx + dy * dy).sqrt();
            if d < 100.0 {
                self.bots[i].goal = self.random_spot();
                continue;
            }
            let step = (WALK_SPEED * dt).min(d);
            let (x, y) = (pos[0] + dx / d * step, pos[1] + dy / d * step);
            let bot = &mut self.bots[i].actor;
            bot.pos = [x, y, ground(&self.ground, x, y) + PAWN_HALF_HEIGHT];
            bot.yaw = dy.atan2(dx).to_degrees();
        }
    }

    fn eliminate(&mut self, victim: usize, by: Option<u32>, cause: Cause) -> ServerMessage {
        let bot = &mut self.bots[victim].actor;
        bot.alive = false;
        bot.health = 0.0;
        bot.shield = 0.0;
        println!("[mock] {} eliminated ({cause:?})", bot.name);
        ServerMessage::Eliminated { victim: bot.id, by, cause }
    }

    fn fights(&mut self, storm: &StormView, dt: f32) -> Vec<ServerMessage> {
        let mut events = Vec::new();
        for i in 0..self.bots.len() {
            let b = &mut self.bots[i].actor;
            let outside = ((b.pos[0] - storm.center[0]).powi(2) + (b.pos[1] - storm.center[1]).powi(2)).sqrt() > storm.radius;
            if b.alive && outside {
                b.health -= STORM_DAMAGE * dt;
                if b.health <= 0.0 {
                    events.push(self.eliminate(i, None, Cause::Storm));
                }
            }
        }
        let now = self.now();
        let alive: Vec<usize> = (0..self.bots.len()).filter(|&i| self.bots[i].actor.alive).collect();
        if now >= self.next_fight && alive.len() > 2 {
            self.next_fight = now + FIGHT_EVERY * self.rng.range(0.5, 1.5);
            let killer = alive[(self.rng.next() % alive.len() as u64) as usize];
            let victim = alive.iter().copied().filter(|&v| v != killer).min_by(|&a, &b| {
                let d = |v: usize| bridge_distance(self.bots[v].actor.pos, self.bots[killer].actor.pos);
                d(a).total_cmp(&d(b))
            });
            if let Some(victim) = victim {
                let by = self.bots[killer].actor.id;
                events.push(self.eliminate(victim, Some(by), Cause::Bot));
            }
        }
        events
    }

    fn open_chests(&mut self) {
        let players: Vec<[f32; 3]> = self.clients.iter().filter_map(|c| c.pos).collect();
        for item in self.items.iter_mut().filter(|i| i.kind != ItemKind::Pickup && !i.opened) {
            if players.iter().any(|p| bridge_distance(*p, item.pos) < CHEST_REACH + PAWN_HALF_HEIGHT) {
                item.opened = true;
                self.items_changed = true;
            }
        }
    }

    fn actors(&self) -> Vec<Actor> {
        let mut actors: Vec<Actor> = self.bots.iter().map(|b| b.actor.clone()).collect();
        for c in &self.clients {
            if let Some(pos) = c.pos {
                actors.push(Actor { id: c.id, kind: ActorKind::Player, name: c.name.clone(), pos, yaw: c.yaw, health: 100.0, shield: 100.0, alive: c.alive });
            }
        }
        actors
    }

    fn step(&mut self, dt: f32) -> Vec<String> {
        self.tick += 1;
        self.walk_bots(dt);
        let storm = self.storm();
        let mut out: Vec<String> = self.fights(&storm, dt).iter().map(bridge::encode).collect();
        self.open_chests();
        let left = self.bots.iter().filter(|b| b.actor.alive).count() + self.clients.iter().filter(|c| c.pos.is_some() && c.alive).count();
        if self.items_changed {
            self.items_changed = false;
            out.push(bridge::encode(&ServerMessage::Items { items: self.items.clone() }));
        }
        out.push(bridge::encode(&ServerMessage::State { tick: self.tick, time: self.now() as f64, actors: self.actors(), storm: Some(storm), players_left: left as u32 }));
        let alive: Vec<u32> = self.bots.iter().filter(|b| b.actor.alive).map(|b| b.actor.id).collect();
        let round_length = (STORM_RADII.len() - 1) as f32 * (STORM_WAIT + STORM_SHRINK) + 10.0;
        if alive.len() <= 1 || self.now() - self.round_started > round_length {
            out.push(bridge::encode(&ServerMessage::End { winner: alive.first().copied() }));
            self.spawn_bots();
        }
        out
    }
}

fn bridge_distance(a: [f32; 3], b: [f32; 3]) -> f32 {
    ((a[0] - b[0]).powi(2) + (a[1] - b[1]).powi(2) + (a[2] - b[2]).powi(2)).sqrt()
}

fn base64(bytes: &[u8]) -> String {
    const TABLE: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::new();
    for chunk in bytes.chunks(3) {
        let b = [chunk[0], *chunk.get(1).unwrap_or(&0), *chunk.get(2).unwrap_or(&0)];
        let n = (b[0] as u32) << 16 | (b[1] as u32) << 8 | b[2] as u32;
        for k in 0..4 {
            if k <= chunk.len() {
                out.push(TABLE[(n >> (18 - 6 * k) & 63) as usize] as char);
            } else {
                out.push('=');
            }
        }
    }
    out
}

fn accept_key(key: &str) -> String {
    let mut sha = Sha1::new();
    sha.update(key.trim().as_bytes());
    sha.update(WS_GUID.as_bytes());
    base64(&sha.finalize())
}

fn handshake(stream: &TcpStream) -> Result<BufReader<TcpStream>, String> {
    let mut reader = BufReader::new(stream.try_clone().map_err(|e| e.to_string())?);
    let mut key = None;
    let mut first = true;
    loop {
        let mut line = String::new();
        if reader.read_line(&mut line).map_err(|e| e.to_string())? == 0 {
            return Err("closed during the handshake".into());
        }
        if first && !line.starts_with("GET ") {
            return Err("not a GET".into());
        }
        first = false;
        let line = line.trim_end();
        if line.is_empty() {
            break;
        }
        if let Some((name, value)) = line.split_once(':') {
            if name.trim().eq_ignore_ascii_case("sec-websocket-key") {
                key = Some(value.trim().to_string());
            }
        }
    }
    let key = key.ok_or("no Sec-WebSocket-Key")?;
    let reply = format!("HTTP/1.1 101 Switching Protocols\r\nUpgrade: websocket\r\nConnection: Upgrade\r\nSec-WebSocket-Accept: {}\r\n\r\n", accept_key(&key));
    (&*stream).write_all(reply.as_bytes()).map_err(|e| e.to_string())?;
    Ok(reader)
}

fn write_frame(mut stream: &TcpStream, opcode: u8, payload: &[u8]) -> std::io::Result<()> {
    let mut frame = vec![0x80 | opcode];
    match payload.len() {
        n if n < 126 => frame.push(n as u8),
        n if n < 65_536 => {
            frame.push(126);
            frame.extend_from_slice(&(n as u16).to_be_bytes());
        }
        n => {
            frame.push(127);
            frame.extend_from_slice(&(n as u64).to_be_bytes());
        }
    }
    frame.extend_from_slice(payload);
    stream.write_all(&frame)
}

fn read_frame(reader: &mut impl Read) -> Result<(u8, Vec<u8>), String> {
    let mut head = [0u8; 2];
    reader.read_exact(&mut head).map_err(|e| e.to_string())?;
    if head[0] & 0x80 == 0 {
        return Err("fragmented frames are not supported".into());
    }
    let opcode = head[0] & 0x0f;
    let mut len = (head[1] & 0x7f) as u64;
    if len == 126 {
        let mut b = [0u8; 2];
        reader.read_exact(&mut b).map_err(|e| e.to_string())?;
        len = u16::from_be_bytes(b) as u64;
    } else if len == 127 {
        let mut b = [0u8; 8];
        reader.read_exact(&mut b).map_err(|e| e.to_string())?;
        len = u64::from_be_bytes(b);
    }
    if len > MAX_FRAME {
        return Err(format!("frame of {len} bytes is over the limit"));
    }
    if head[1] & 0x80 == 0 {
        return Err("client frames must be masked".into());
    }
    let mut mask = [0u8; 4];
    reader.read_exact(&mut mask).map_err(|e| e.to_string())?;
    let mut payload = vec![0u8; len as usize];
    reader.read_exact(&mut payload).map_err(|e| e.to_string())?;
    for (i, b) in payload.iter_mut().enumerate() {
        *b ^= mask[i % 4];
    }
    Ok((opcode, payload))
}

fn send(stream: &TcpStream, message: &ServerMessage) -> std::io::Result<()> {
    write_frame(stream, 1, bridge::encode(message).as_bytes())
}

fn serve(stream: TcpStream, world: Arc<Mutex<World>>) -> Result<(), String> {
    let peer = stream.peer_addr().map(|a| a.to_string()).unwrap_or_default();
    let mut reader = handshake(&stream)?;
    let mut id = None;
    let result = loop {
        let (opcode, payload) = match read_frame(&mut reader) {
            Ok(f) => f,
            Err(e) => break Err(e),
        };
        match opcode {
            8 => break Ok(()),
            9 => {
                let _ = write_frame(&stream, 10, &payload);
                continue;
            }
            1 => {}
            _ => continue,
        }
        let text = String::from_utf8_lossy(&payload);
        let message = match bridge::decode_client(&text) {
            Ok(m) => m,
            Err(e) => {
                let _ = send(&stream, &ServerMessage::Error { reason: e });
                continue;
            }
        };
        let mut w = world.lock().unwrap_or_else(|p| p.into_inner());
        match message {
            ClientMessage::Join { protocol, token, name, .. } => {
                if protocol != PROTOCOL {
                    let _ = send(&stream, &ServerMessage::Error { reason: format!("protocol {protocol} is not {PROTOCOL}") });
                    break Ok(());
                }
                if id.is_some() {
                    continue;
                }
                w.next_id += 1;
                let me = w.next_id;
                id = Some(me);
                let name: String = name.chars().filter(|c| !c.is_control()).take(24).collect();
                let name = if name.trim().is_empty() { format!("Player {me}") } else { name };
                println!("[mock] {peer} joined as {name} (id {me}, token {})", if token.is_empty() { "absent" } else { "present" });
                let spawn = w.config.center;
                let spawn = [spawn[0], spawn[1], ground(&w.ground, spawn[0], spawn[1]) + PAWN_HALF_HEIGHT];
                let out = stream.try_clone().map_err(|e| e.to_string())?;
                let _ = send(&out, &ServerMessage::Welcome { protocol: PROTOCOL, you: me, match_id: "mock-1.8.1".into(), tick_ms: TICK.as_millis() as u32, spawn });
                let _ = send(&out, &ServerMessage::Items { items: w.items.clone() });
                w.clients.push(Client { id: me, out, name, pos: None, yaw: 0.0, alive: true });
            }
            ClientMessage::Move { pos, yaw, .. } => {
                let Some(me) = id else { continue };
                if pos.iter().all(|v| v.is_finite()) && yaw.is_finite() {
                    if let Some(c) = w.clients.iter_mut().find(|c| c.id == me) {
                        c.pos = Some(pos);
                        c.yaw = yaw;
                    }
                }
            }
            ClientMessage::Leave => break Ok(()),
        }
    };
    if let Some(me) = id {
        world.lock().unwrap_or_else(|p| p.into_inner()).clients.retain(|c| c.id != me);
        println!("[mock] {peer} left");
    }
    result
}

fn simulate(world: Arc<Mutex<World>>) {
    let mut last = Instant::now();
    loop {
        std::thread::sleep(TICK);
        let dt = last.elapsed().as_secs_f32();
        last = Instant::now();
        let mut w = world.lock().unwrap_or_else(|p| p.into_inner());
        let frames = w.step(dt);
        w.clients.retain(|c| frames.iter().all(|f| write_frame(&c.out, 1, f.as_bytes()).is_ok()));
    }
}

fn main() {
    let config = match config() {
        Ok(c) => c,
        Err(e) => {
            eprintln!("{e}");
            std::process::exit(2);
        }
    };
    let ground = match std::fs::read(&config.heights).map_err(|e| e.to_string()).and_then(|b| HeightMap::parse(&b)) {
        Ok(g) => g,
        Err(e) => {
            eprintln!("cannot read the height map {}: {e}", config.heights.display());
            std::process::exit(1);
        }
    };
    let items = load_items(&config.actors, config.center, config.area, &ground);
    let listener = match TcpListener::bind(("127.0.0.1", config.port)) {
        Ok(l) => l,
        Err(e) => {
            eprintln!("cannot listen on 127.0.0.1:{}: {e}", config.port);
            std::process::exit(1);
        }
    };
    println!("[mock] ws://127.0.0.1:{}/ with {} bots and {} chests and pickups around ({:.0}, {:.0})", config.port, config.bots, items.len(), config.center[0], config.center[1]);
    let seed = config.seed.max(1);
    let mut world = World {
        config,
        ground,
        rng: Rng(seed),
        started: Instant::now(),
        round_started: 0.0,
        tick: 0,
        bots: Vec::new(),
        clients: Vec::new(),
        items,
        items_changed: false,
        next_fight: 0.0,
        next_id: 1000,
    };
    world.spawn_bots();
    let world = Arc::new(Mutex::new(world));
    let sim = world.clone();
    std::thread::spawn(move || simulate(sim));
    for stream in listener.incoming().flatten() {
        let _ = stream.set_nodelay(true);
        let w = world.clone();
        std::thread::spawn(move || {
            if let Err(e) = serve(stream, w) {
                eprintln!("[mock] connection ended: {e}");
            }
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_accept_key_matches_rfc_6455() {
        assert_eq!(accept_key("dGhlIHNhbXBsZSBub25jZQ=="), "s3pPLMBiTxaQ9kYGzzhZRbK+xOo=");
        assert_eq!(base64(b"ab"), "YWI=");
        assert_eq!(base64(b"a"), "YQ==");
    }

    #[test]
    fn masked_frames_round_trip() {
        let payload = b"{\"t\":\"leave\"}";
        let mask = [1u8, 2, 3, 4];
        let mut frame = vec![0x81, 0x80 | payload.len() as u8];
        frame.extend_from_slice(&mask);
        frame.extend(payload.iter().enumerate().map(|(i, b)| b ^ mask[i % 4]));
        let (opcode, data) = read_frame(&mut frame.as_slice()).unwrap();
        assert_eq!((opcode, data.as_slice()), (1, &payload[..]));
        assert!(read_frame(&mut [0x81u8, 0x05, b'h', b'e', b'l', b'l', b'o'].as_slice()).is_err());
    }
}
