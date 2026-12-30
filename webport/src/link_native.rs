//! The match socket in the native build (Retrora for Xbox): the same WebSocket the browser opens in
//! `link.rs`, with the same interface, so `Online` cannot tell the two apart. Here it runs on its
//! own thread: the thread connects, sends `join` once the socket is open, then trades frames
//! with the server while the game's frame takes what has arrived (`take`) and queues what to send.
//!
//! TLS is rustls with the Mozilla roots built in (webpki-roots), not the system's certificate
//! store: inside the Xbox app's sandbox that is one thing fewer that can differ from a PC.

use crate::bridge::{self, ClientMessage, MatchMode, ServerMessage, PROTOCOL};
use std::io::{ErrorKind, Read, Write};
use std::net::TcpStream;
use std::sync::mpsc::{channel, Receiver, Sender, TryRecvError};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Duration;
use tungstenite::protocol::frame::coding::CloseCode;
use tungstenite::Message;

/// How long connecting and the WebSocket handshake may take.
const CONNECT_TIMEOUT: Duration = Duration::from_secs(8);
/// How long the thread waits for a frame before it looks at what the game wants to send. The
/// server ticks every 100 ms, so this keeps a move from waiting behind a quiet socket.
const POLL: Duration = Duration::from_millis(10);

#[derive(Clone, Copy, PartialEq, Eq)]
enum Phase {
    Connecting,
    Open,
    Closed,
}

impl Phase {
    fn name(self) -> &'static str {
        match self {
            Phase::Connecting => "connecting",
            Phase::Open => "open",
            Phase::Closed => "closed",
        }
    }
}

struct Status {
    phase: Phase,
    reason: Option<String>,
}

enum Out {
    Text(String),
    Close,
}

/// The match socket. What the server says waits in `inbox` for the game's frame to take.
pub(crate) struct Link {
    url: String,
    inbox: Arc<Mutex<Vec<ServerMessage>>>,
    status: Arc<Mutex<Status>>,
    out: Sender<Out>,
}

/// Seconds on a steady clock (the browser build reads `performance.now()`).
pub(crate) fn seconds() -> f64 {
    crate::world::now() / 1000.0
}

/// Anything the socket can sit on: TCP for `ws://`, TLS over TCP for `wss://`.
trait Stream: Read + Write + Send {}
impl<T: Read + Write + Send> Stream for T {}

impl Link {
    pub(crate) fn connect(url: &str, token: &str, name: &str, build: &str, mode: MatchMode, fill: bool, zero_build: bool) -> Result<Link, String> {
        let address = Address::parse(url)?;
        let build_id = match build {
            "28.01" => "28.01",
            "12.00" => "12.00",
            _ => "1.8.1",
        };
        let join = bridge::encode(&ClientMessage::Join {
            protocol: PROTOCOL,
            token: token.to_string(),
            name: name.to_string(),
            build: build_id.into(),
            mode,
            fill,
            zero_build: zero_build && build_id == "28.01",
            animation_frames: true,
            world_props: true,
        });
        let inbox = Arc::new(Mutex::new(Vec::new()));
        let status = Arc::new(Mutex::new(Status { phase: Phase::Connecting, reason: None }));
        let (out, queued) = channel();
        let (q, st, url_text) = (inbox.clone(), status.clone(), url.to_string());
        std::thread::Builder::new()
            .name("retrora-match".into())
            .spawn(move || {
                let ended = run(&url_text, &address, &join, &q, &st, queued);
                let mut s = st.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
                s.phase = Phase::Closed;
                if s.reason.is_none() {
                    s.reason = Some(ended.err().unwrap_or_else(|| "closed".into()));
                }
            })
            .map_err(|e| format!("the match socket could not start: {e}"))?;
        Ok(Link { url: url.to_string(), inbox, status, out })
    }

    pub(crate) fn take(&self) -> Vec<ServerMessage> {
        std::mem::take(&mut *self.inbox.lock().unwrap_or_else(|poisoned| poisoned.into_inner()))
    }

    pub(crate) fn send(&self, message: &ClientMessage) {
        if self.phase() == Phase::Open {
            let _ = self.out.send(Out::Text(bridge::encode(message)));
        }
    }

    pub(crate) fn close(&self) {
        self.send(&ClientMessage::Leave);
        let _ = self.out.send(Out::Close);
    }

    pub(crate) fn status(&self) -> (&'static str, Option<String>) {
        let s = self.status.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
        (s.phase.name(), s.reason.clone())
    }

    pub(crate) fn url(&self) -> &str {
        &self.url
    }

    fn phase(&self) -> Phase {
        self.status.lock().unwrap_or_else(|poisoned| poisoned.into_inner()).phase
    }
}

impl Drop for Link {
    fn drop(&mut self) {
        let _ = self.out.send(Out::Close);
    }
}

/// Where a `ws://` or `wss://` address points.
#[derive(Debug, PartialEq)]
struct Address {
    tls: bool,
    host: String,
    port: u16,
}

impl Address {
    fn parse(url: &str) -> Result<Address, String> {
        let (tls, rest) = if let Some(rest) = url.strip_prefix("wss://") {
            (true, rest)
        } else if let Some(rest) = url.strip_prefix("ws://") {
            (false, rest)
        } else {
            return Err("the match address must start with ws:// or wss://".into());
        };
        let authority = rest.split(['/', '?', '#']).next().unwrap_or("");
        let authority = authority.rsplit('@').next().unwrap_or(authority);
        let (host, port) = if let Some(bracketed) = authority.strip_prefix('[') {
            let (host, after) = bracketed.split_once(']').ok_or("the match address has a broken IPv6 host")?;
            (host, after.strip_prefix(':'))
        } else {
            match authority.rsplit_once(':') {
                Some((host, port)) => (host, Some(port)),
                None => (authority, None),
            }
        };
        if host.is_empty() {
            return Err("the match address has no host".into());
        }
        let port = match port {
            Some(port) => port.parse().map_err(|_| "the match address has a broken port".to_string())?,
            None if tls => 443,
            None => 80,
        };
        Ok(Address { tls, host: host.to_string(), port })
    }
}

fn tls_config() -> Arc<rustls::ClientConfig> {
    static CONFIG: OnceLock<Arc<rustls::ClientConfig>> = OnceLock::new();
    CONFIG
        .get_or_init(|| {
            let mut roots = rustls::RootCertStore::empty();
            roots.extend(webpki_roots::TLS_SERVER_ROOTS.iter().cloned());
            let provider = Arc::new(rustls::crypto::ring::default_provider());
            let config = rustls::ClientConfig::builder_with_provider(provider)
                .with_safe_default_protocol_versions()
                .expect("rustls's default protocol versions")
                .with_root_certificates(roots)
                .with_no_client_auth();
            Arc::new(config)
        })
        .clone()
}

fn open(address: &Address) -> Result<(TcpStream, Box<dyn Stream>), String> {
    use std::net::ToSocketAddrs;
    let unreachable = |e: std::io::Error| format!("the match server could not be reached ({e})");
    let mut last = None;
    let mut tcp = None;
    for target in (address.host.as_str(), address.port).to_socket_addrs().map_err(unreachable)? {
        match TcpStream::connect_timeout(&target, CONNECT_TIMEOUT) {
            Ok(stream) => {
                tcp = Some(stream);
                break;
            }
            Err(e) => last = Some(e),
        }
    }
    let tcp = tcp.ok_or_else(|| unreachable(last.unwrap_or_else(|| ErrorKind::NotFound.into())))?;
    let _ = tcp.set_nodelay(true);
    tcp.set_read_timeout(Some(CONNECT_TIMEOUT)).map_err(unreachable)?;
    tcp.set_write_timeout(Some(CONNECT_TIMEOUT)).map_err(unreachable)?;
    // A second handle on the same socket, to shorten the read timeout once the handshake is done.
    let control = tcp.try_clone().map_err(unreachable)?;
    let stream: Box<dyn Stream> = if address.tls {
        let name = rustls::pki_types::ServerName::try_from(address.host.clone()).map_err(|_| format!("{} is not a host name TLS can check", address.host))?;
        let connection = rustls::ClientConnection::new(tls_config(), name).map_err(|e| format!("TLS could not start: {e}"))?;
        Box::new(rustls::StreamOwned::new(connection, tcp))
    } else {
        Box::new(tcp)
    };
    Ok((control, stream))
}

fn waiting(error: &tungstenite::Error) -> bool {
    matches!(error, tungstenite::Error::Io(e) if matches!(e.kind(), ErrorKind::WouldBlock | ErrorKind::TimedOut))
}

fn closed_reason(frame: Option<tungstenite::protocol::CloseFrame>) -> String {
    match frame {
        Some(frame) if frame.code == CloseCode::Normal && frame.reason.is_empty() => "closed".into(),
        Some(frame) => format!("closed with code {}{}", u16::from(frame.code), if frame.reason.is_empty() { String::new() } else { format!(": {}", frame.reason) }),
        None => "closed".into(),
    }
}

/// The socket's thread: connect, join, then trade frames until either side closes.
fn run(url: &str, address: &Address, join: &str, inbox: &Mutex<Vec<ServerMessage>>, status: &Mutex<Status>, queued: Receiver<Out>) -> Result<(), String> {
    let (control, stream) = open(address)?;
    let (mut socket, _) = tungstenite::client::client(url, stream).map_err(|e| format!("the match server refused the connection ({e})"))?;
    let _ = control.set_read_timeout(Some(POLL));
    status.lock().unwrap_or_else(|poisoned| poisoned.into_inner()).phase = Phase::Open;
    socket.send(Message::text(join)).map_err(|e| format!("the join could not be sent ({e})"))?;

    loop {
        loop {
            match queued.try_recv() {
                Ok(Out::Text(text)) => match socket.send(Message::text(text)) {
                    Ok(()) => {}
                    Err(e) if waiting(&e) => {}
                    Err(e) => return Err(format!("the match connection broke ({e})")),
                },
                Ok(Out::Close) | Err(TryRecvError::Disconnected) => {
                    let _ = socket.close(None);
                    let _ = socket.flush();
                    return Ok(());
                }
                Err(TryRecvError::Empty) => break,
            }
        }
        match socket.read() {
            Ok(Message::Text(text)) => match bridge::decode_server(text.as_str()) {
                Ok(ServerMessage::Error { reason }) => {
                    status.lock().unwrap_or_else(|poisoned| poisoned.into_inner()).reason = Some(reason.clone());
                    inbox.lock().unwrap_or_else(|poisoned| poisoned.into_inner()).push(ServerMessage::Error { reason });
                }
                Ok(message) => inbox.lock().unwrap_or_else(|poisoned| poisoned.into_inner()).push(message),
                Err(why) => status.lock().unwrap_or_else(|poisoned| poisoned.into_inner()).reason = Some(why),
            },
            Ok(Message::Close(frame)) => return Err(closed_reason(frame)),
            Ok(_) => {}
            Err(e) if waiting(&e) => {
                // Nothing arrived in time; a pending write may still need pushing out.
                match socket.flush() {
                    Ok(()) => {}
                    Err(e) if waiting(&e) => {}
                    Err(e) => return Err(format!("the match connection broke ({e})")),
                }
            }
            Err(tungstenite::Error::ConnectionClosed | tungstenite::Error::AlreadyClosed) => return Ok(()),
            Err(e) => return Err(format!("the match connection broke ({e})")),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn match_addresses_are_read_like_a_browser_reads_them() {
        assert_eq!(Address::parse("wss://retrora.org/match/").unwrap(), Address { tls: true, host: "retrora.org".into(), port: 443 });
        assert_eq!(Address::parse("ws://127.0.0.1:7791/").unwrap(), Address { tls: false, host: "127.0.0.1".into(), port: 7791 });
        assert_eq!(Address::parse("ws://[::1]:7791").unwrap(), Address { tls: false, host: "::1".into(), port: 7791 });
        assert!(Address::parse("https://retrora.org/match/").is_err());
        assert!(Address::parse("ws://:80/").is_err());
        assert!(Address::parse("ws://host:port/").is_err());
    }

    #[test]
    fn a_server_that_is_not_there_ends_the_link_with_a_reason() {
        // Port 1 on loopback: refused at once, nothing to wait for.
        let link = Link::connect("ws://127.0.0.1:1/", "token", "Player", "28.01", MatchMode::Trio, false, true).unwrap();
        let started = std::time::Instant::now();
        while link.status().0 != "closed" && started.elapsed() < Duration::from_secs(10) {
            std::thread::sleep(Duration::from_millis(20));
        }
        let (state, reason) = link.status();
        assert_eq!(state, "closed");
        assert!(reason.unwrap_or_default().contains("could not be reached"));
    }
}
