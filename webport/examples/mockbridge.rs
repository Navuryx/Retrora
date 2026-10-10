use retrora_web::bridge::{self, ClientMessage, ServerMessage, PROTOCOL};
use retrora_web::player::{Phase, Player, HEIGHT};
use retrora_web::solo::{Settings, Solo};
use retrora_web::terrain::HeightMap;
use sha1::{Digest, Sha1};
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

const USAGE: &str = "usage: cargo run --release --example mockbridge -- [--port 8790] [--bots 24] [--seed n] [--storm-speed 1] [--heights file] [--actors file]";
const WS_GUID: &str = "258EAFA5-E914-47DA-95CA-C5AB0DC85B11";
const TICK: Duration = Duration::from_millis(100);
const MAX_FRAME: u64 = 64 * 1024;

struct Config {
    port: u16,
    bots: u32,
    seed: u64,
    storm_speed: f32,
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
        seed: 7,
        storm_speed: 1.0,
        heights: data_file("heights-1.8.1.bin"),
        actors: data_file("map-actors-1.8.1.json"),
    };
    let mut args = std::env::args().skip(1);
    while let Some(a) = args.next() {
        let mut value = || args.next().ok_or_else(|| format!("{a} needs a value"));
        match a.as_str() {
            "--port" => c.port = value()?.parse().map_err(|_| "--port needs a number")?,
            "--bots" => c.bots = value()?.parse::<u32>().map_err(|_| "--bots needs a number")?.clamp(1, 99),
            "--seed" => c.seed = value()?.parse().map_err(|_| "--seed needs a number")?,
            "--storm-speed" => c.storm_speed = value()?.parse::<f32>().map_err(|_| "--storm-speed needs a number")?.clamp(0.1, 20.0),
            "--heights" => c.heights = PathBuf::from(value()?),
            "--actors" => c.actors = PathBuf::from(value()?),
            _ => return Err(USAGE.into()),
        }
    }
    Ok(c)
}

struct Client {
    id: u32,
    out: TcpStream,
}

struct World {
    config: Config,
    map: HeightMap,
    actors: Option<String>,
    solo: Solo,
    players: Vec<Player>,
    clients: Vec<Client>,
    round: u64,
    next_id: u32,
}

impl World {
    fn new(config: Config, map: HeightMap, actors: Option<String>) -> World {
        let settings = Settings { bots: config.bots, seed: config.seed, storm_speed: config.storm_speed };
        let solo = Solo::new(map.clone(), actors.as_deref(), settings);
        World { config, map, actors, solo, players: Vec::new(), clients: Vec::new(), round: 1, next_id: 1000 }
    }

    fn new_round(&mut self) {
        self.round += 1;
        let settings = Settings { bots: self.config.bots, seed: self.config.seed.wrapping_add(self.round), storm_speed: self.config.storm_speed };
        self.solo = Solo::new(self.map.clone(), self.actors.as_deref(), settings);
        for p in &mut self.players {
            *p = Player::new(p.id, &p.name);
        }
        println!("[mock] round {} started with {} bots and {} chests and pickups", self.round, self.solo.bots.len(), self.solo.items.len());
    }

    fn step(&mut self, dt: f32) -> Vec<String> {
        let mut out: Vec<String> = Vec::new();
        for message in self.solo.step(dt, &mut self.players) {
            if let ServerMessage::Eliminated { victim, cause, .. } = &message {
                println!("[mock] #{victim} eliminated ({cause:?})");
            }
            out.push(bridge::encode(&message));
        }
        if self.solo.ended.is_some() {
            self.new_round();
            out.push(bridge::encode(&ServerMessage::Items { items: self.solo.items.clone() }));
        }
        out
    }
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
                let out = stream.try_clone().map_err(|e| e.to_string())?;
                let _ = send(&out, &w.solo.welcome(me));
                let _ = send(&out, &ServerMessage::Items { items: w.solo.items.clone() });
                w.players.push(Player::new(me, &name));
                w.clients.push(Client { id: me, out });
            }
            ClientMessage::Move { pos, yaw, .. } => {
                let Some(me) = id else { continue };
                if pos.iter().all(|v| v.is_finite()) && yaw.is_finite() {
                    if let Some(p) = w.players.iter_mut().find(|p| p.id == me) {
                        p.pos = [pos[0], pos[1], pos[2] - HEIGHT / 2.0];
                        p.yaw = yaw;
                        p.phase = Phase::Ground;
                    }
                }
            }
            ClientMessage::Leave => break Ok(()),
        }
    };
    if let Some(me) = id {
        let mut w = world.lock().unwrap_or_else(|p| p.into_inner());
        w.clients.retain(|c| c.id != me);
        w.players.retain(|p| p.id != me);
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
        let gone: Vec<u32> = w.clients.iter().filter(|c| !frames.iter().all(|f| write_frame(&c.out, 1, f.as_bytes()).is_ok())).map(|c| c.id).collect();
        w.clients.retain(|c| !gone.contains(&c.id));
        w.players.retain(|p| !gone.contains(&p.id));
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
    let map = match std::fs::read(&config.heights).map_err(|e| e.to_string()).and_then(|b| HeightMap::parse(&b)) {
        Ok(g) => g,
        Err(e) => {
            eprintln!("cannot read the height map {}: {e}", config.heights.display());
            std::process::exit(1);
        }
    };
    let actors = std::fs::read_to_string(&config.actors).ok();
    if actors.is_none() {
        eprintln!("[mock] no map actors at {}, so no chests", config.actors.display());
    }
    let listener = match TcpListener::bind(("127.0.0.1", config.port)) {
        Ok(l) => l,
        Err(e) => {
            eprintln!("cannot listen on 127.0.0.1:{}: {e}", config.port);
            std::process::exit(1);
        }
    };
    let port = config.port;
    let world = World::new(config, map, actors);
    println!("[mock] ws://127.0.0.1:{port}/ with {} bots and {} chests and pickups", world.solo.bots.len(), world.solo.items.len());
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
