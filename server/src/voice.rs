//! Retrora's own voice server: a small SIP server over UDP and an RTP relay that mixes each channel.
//!
//! The Vivox SDK in the clients (4.9, eXosip 3.1 underneath) signs in over HTTP (`viv_signin.php`, in
//! `og.rs`), then speaks plain SIP to the proxy it was told about: `REGISTER` for its account and `INVITE`
//! to a conference URI (`sip:confctl-<id>@domain`) with an SDP offer, then RTP audio. This module is that
//! SIP server and the conference behind it.
//!
//! Choices, all verified against strings in `vivoxsdk_x64.dll` (the SDK lists `PCMU/8000`, `PCMA/8000`,
//! `telephone-event`, Siren14, Speex, Opus in its SDP builder):
//! - Only **PCMU (G.711 mu-law, 8 kHz, payload type 0)** is offered back. It is the one codec the SDK always
//!   includes, and it is trivial to decode, mix and encode. The cost is narrow-band quality; Siren14 can be
//!   added later without changing the structure.
//! - **Mix-minus**: every participant receives the sum of everybody else in the channel, never their own
//!   voice, one RTP stream out per participant, 20 ms frames.
//! - Symmetric RTP: the return address is the one the first RTP packet arrived from, which survives NAT.
//!
//! No authentication happens at the SIP layer: the HTTP sign-in is where an account is accepted.

use std::collections::HashMap;
use std::net::{SocketAddr, UdpSocket};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

const FRAME_SAMPLES: usize = 160; // 20 ms at 8 kHz
const ACTIVE_WINDOW: Duration = Duration::from_millis(120);
/// A call that has sent no audio this long after its INVITE is dropped: SIP scanners send INVITEs and never a BYE, and
/// every call holds a socket and a thread, so they used to pile up until the process ran out of file descriptors and
/// the login service stopped accepting connections.
const FIRST_AUDIO_WITHIN: Duration = Duration::from_secs(30);
/// A call whose audio stopped this long ago is dropped (the client left without a BYE).
const SILENT_FOR: Duration = Duration::from_secs(120);
/// No more calls than this at once; further INVITEs are answered busy.
const MAX_CALLS: usize = 256;

/// Whether a call should end: no audio yet after [`FIRST_AUDIO_WITHIN`], or none for [`SILENT_FOR`].
fn call_expired(started: Instant, heard_at: Option<Instant>, now: Instant) -> bool {
    match heard_at {
        None => now.duration_since(started) > FIRST_AUDIO_WITHIN,
        Some(at) => now.duration_since(at) > SILENT_FOR,
    }
}

// ---------------------------------------------------------------------------------------------
// G.711 mu-law

pub fn ulaw_decode(byte: u8) -> i16 {
    const BIAS: i32 = 0x84;
    let b = !byte;
    let sign = b & 0x80;
    let exponent = ((b >> 4) & 0x07) as u32;
    let mantissa = (b & 0x0f) as i32;
    let sample = (((mantissa << 3) + BIAS) << exponent) - BIAS;
    (if sign != 0 { -sample } else { sample }) as i16
}

pub fn ulaw_encode(sample: i16) -> u8 {
    const BIAS: i32 = 0x84;
    const CLIP: i32 = 32635;
    let mut s = sample as i32;
    let sign: u8 = if s < 0 {
        s = -s;
        0x80
    } else {
        0
    };
    if s > CLIP {
        s = CLIP;
    }
    s += BIAS;
    let mut exponent: u32 = 7;
    let mut mask = 0x4000;
    while exponent > 0 && (s & mask) == 0 {
        exponent -= 1;
        mask >>= 1;
    }
    let mantissa = ((s >> (exponent + 3)) & 0x0f) as u8;
    !(sign | ((exponent as u8) << 4) | mantissa)
}

// ---------------------------------------------------------------------------------------------
// SIP text

/// The parts of a SIP message this server needs.
#[derive(Debug, Clone, Default)]
pub struct Sip {
    /// The first line.
    pub start: String,
    pub headers: Vec<(String, String)>,
    pub body: String,
}

impl Sip {
    pub fn parse(text: &str) -> Option<Sip> {
        let (head, body) = text.split_once("\r\n\r\n").unwrap_or((text, ""));
        let mut lines = head.split("\r\n");
        let start = lines.next()?.trim().to_string();
        if start.is_empty() {
            return None;
        }
        let headers = lines
            .filter_map(|l| l.split_once(':'))
            .map(|(k, v)| (k.trim().to_ascii_lowercase(), v.trim().to_string()))
            .collect();
        Some(Sip { start, headers, body: body.to_string() })
    }

    fn get(&self, long: &str, short: &str) -> Option<&str> {
        self.headers.iter().find(|(k, _)| k == long || (!short.is_empty() && k == short)).map(|(_, v)| v.as_str())
    }

    fn all(&self, long: &str, short: &str) -> Vec<&str> {
        self.headers.iter().filter(|(k, _)| k == long || (!short.is_empty() && k == short)).map(|(_, v)| v.as_str()).collect()
    }

    pub fn method(&self) -> &str {
        self.start.split_whitespace().next().unwrap_or("")
    }

    pub fn is_request(&self) -> bool {
        !self.start.starts_with("SIP/2.0")
    }

    /// The user part of the request URI: `confctl-64` for `INVITE sip:confctl-64@host SIP/2.0`.
    pub fn target_user(&self) -> String {
        let uri = self.start.split_whitespace().nth(1).unwrap_or("");
        let uri = uri.trim_start_matches("sip:").trim_start_matches("sips:");
        uri.split(['@', ';', ':']).next().unwrap_or("").to_string()
    }

    pub fn call_id(&self) -> String {
        self.get("call-id", "i").unwrap_or("").to_string()
    }
}

/// What the other side's SDP offer asks for: its RTP address and whether it accepts PCMU.
#[derive(Debug, PartialEq, Eq)]
pub struct Offer {
    pub ip: String,
    pub port: u16,
    pub pcmu: bool,
}

pub fn parse_offer(sdp: &str) -> Option<Offer> {
    let mut ip = None;
    let mut audio = None;
    for line in sdp.lines() {
        let line = line.trim();
        if let Some(rest) = line.strip_prefix("c=IN IP4 ") {
            ip.get_or_insert_with(|| rest.trim().to_string());
        } else if let Some(rest) = line.strip_prefix("m=audio ") {
            let mut parts = rest.split_whitespace();
            let port: u16 = parts.next()?.parse().ok()?;
            let _proto = parts.next();
            let payloads: Vec<&str> = parts.collect();
            audio = Some((port, payloads.contains(&"0")));
        }
    }
    let (port, pcmu) = audio?;
    Some(Offer { ip: ip?, port, pcmu })
}

pub fn sdp_answer(public_ip: &str, rtp_port: u16, session: u64) -> String {
    format!(
        "v=0\r\no=retrora {session} {session} IN IP4 {public_ip}\r\ns=retrora\r\nc=IN IP4 {public_ip}\r\nt=0 0\r\n\
         m=audio {rtp_port} RTP/AVP 0 101\r\na=rtpmap:0 PCMU/8000\r\na=rtpmap:101 telephone-event/8000\r\na=fmtp:101 0-15\r\n\
         a=ptime:20\r\na=sendrecv\r\n"
    )
}

/// A response to `request`: the transaction headers copied across, a tag on `To`, an optional body.
pub fn response(request: &Sip, code: u16, reason: &str, extra: &[(&str, String)], body: Option<&str>) -> String {
    let mut out = format!("SIP/2.0 {code} {reason}\r\n");
    for via in request.all("via", "v") {
        out.push_str(&format!("Via: {via}\r\n"));
    }
    if let Some(from) = request.get("from", "f") {
        out.push_str(&format!("From: {from}\r\n"));
    }
    if let Some(to) = request.get("to", "t") {
        if to.contains("tag=") {
            out.push_str(&format!("To: {to}\r\n"));
        } else {
            out.push_str(&format!("To: {to};tag=rt{:x}\r\n", fnv(request.call_id().as_bytes())));
        }
    }
    out.push_str(&format!("Call-ID: {}\r\n", request.call_id()));
    if let Some(cseq) = request.get("cseq", "") {
        out.push_str(&format!("CSeq: {cseq}\r\n"));
    }
    out.push_str("Server: Retrora\r\nAllow: ACK, BYE, CANCEL, INFO, INVITE, MESSAGE, NOTIFY, OPTIONS, REFER, REGISTER, SUBSCRIBE\r\n");
    for (k, v) in extra {
        out.push_str(&format!("{k}: {v}\r\n"));
    }
    match body {
        Some(b) => out.push_str(&format!("Content-Type: application/sdp\r\nContent-Length: {}\r\n\r\n{b}", b.len())),
        None => out.push_str("Content-Length: 0\r\n\r\n"),
    }
    out
}

fn fnv(bytes: &[u8]) -> u64 {
    let mut h: u64 = 0xcbf29ce484222325;
    for b in bytes {
        h = (h ^ *b as u64).wrapping_mul(0x100000001b3);
    }
    h
}

// ---------------------------------------------------------------------------------------------
// The conference

struct Call {
    channel: String,
    remote: SocketAddr,
    learned: bool,
    rtp: Arc<UdpSocket>,
    ssrc: u32,
    seq: u16,
    timestamp: u32,
    frame: [i16; FRAME_SAMPLES],
    heard_at: Option<Instant>,
}

#[derive(Default)]
struct State {
    calls: HashMap<String, Call>,
}

pub struct Voice {
    pub sip_addr: SocketAddr,
    state: Arc<Mutex<State>>,
}

/// Mix-minus for one listener: the sum of the other participants' current frames, clipped.
pub fn mix_for(listener: usize, frames: &[Option<[i16; FRAME_SAMPLES]>]) -> [i16; FRAME_SAMPLES] {
    let mut sum = [0i32; FRAME_SAMPLES];
    for (i, frame) in frames.iter().enumerate() {
        if i == listener {
            continue;
        }
        if let Some(f) = frame {
            for (s, v) in sum.iter_mut().zip(f.iter()) {
                *s += *v as i32;
            }
        }
    }
    let mut out = [0i16; FRAME_SAMPLES];
    for (o, s) in out.iter_mut().zip(sum.iter()) {
        *o = (*s).clamp(-32768, 32767) as i16;
    }
    out
}

/// Starts the SIP server on `bind` (UDP) and the 20 ms mixer. `public_ip` is what the SDP tells clients to
/// send audio to.
pub fn start(bind: SocketAddr, public_ip: String) -> std::io::Result<Voice> {
    let sip = UdpSocket::bind(bind)?;
    sip.set_read_timeout(Some(Duration::from_millis(200)))?;
    let sip_addr = sip.local_addr()?;
    tracing::info!(%sip_addr, "voice SIP server listening over UDP");
    let state: Arc<Mutex<State>> = Arc::default();

    // SIP loop.
    {
        let state = state.clone();
        let public_ip = public_ip.clone();
        std::thread::spawn(move || {
            let mut buf = vec![0u8; 8192];
            loop {
                let Ok((n, from)) = sip.recv_from(&mut buf) else { continue };
                let text = String::from_utf8_lossy(&buf[..n]).to_string();
                let Some(msg) = Sip::parse(&text) else { continue };
                if !msg.is_request() {
                    continue;
                }
                tracing::info!(target: "og", "voice sip {} from {from}", msg.start);
                let reply = handle_request(&msg, from, &state, &public_ip);
                if let Some(reply) = reply {
                    let _ = sip.send_to(reply.as_bytes(), from);
                }
            }
        });
    }

    // Mixer: every 20 ms, one frame to each participant.
    {
        let state = state.clone();
        std::thread::spawn(move || {
            let tick = Duration::from_millis(20);
            let mut next = Instant::now() + tick;
            loop {
                let now = Instant::now();
                if next > now {
                    std::thread::sleep(next - now);
                }
                next += tick;
                let mut guard = match state.lock() {
                    Ok(g) => g,
                    Err(p) => p.into_inner(),
                };
                let mut by_channel: HashMap<String, Vec<String>> = HashMap::new();
                for (id, call) in guard.calls.iter() {
                    by_channel.entry(call.channel.clone()).or_default().push(id.clone());
                }
                for ids in by_channel.values() {
                    let frames: Vec<Option<[i16; FRAME_SAMPLES]>> = ids
                        .iter()
                        .map(|id| {
                            let c = &guard.calls[id];
                            c.heard_at.filter(|t| t.elapsed() < ACTIVE_WINDOW).map(|_| c.frame)
                        })
                        .collect();
                    for (idx, id) in ids.iter().enumerate() {
                        let mixed = mix_for(idx, &frames);
                        let call = guard.calls.get_mut(id).unwrap();
                        let mut packet = Vec::with_capacity(12 + FRAME_SAMPLES);
                        packet.extend_from_slice(&[0x80, 0x00]);
                        packet.extend_from_slice(&call.seq.to_be_bytes());
                        packet.extend_from_slice(&call.timestamp.to_be_bytes());
                        packet.extend_from_slice(&call.ssrc.to_be_bytes());
                        packet.extend(mixed.iter().map(|s| ulaw_encode(*s)));
                        let _ = call.rtp.send_to(&packet, call.remote);
                        call.seq = call.seq.wrapping_add(1);
                        call.timestamp = call.timestamp.wrapping_add(FRAME_SAMPLES as u32);
                    }
                }
            }
        });
    }

    Ok(Voice { sip_addr, state })
}

impl Voice {
    /// How many calls are up (tests, status).
    pub fn calls(&self) -> usize {
        self.state.lock().map(|s| s.calls.len()).unwrap_or(0)
    }
}

fn handle_request(msg: &Sip, from: SocketAddr, state: &Arc<Mutex<State>>, public_ip: &str) -> Option<String> {
    match msg.method() {
        "REGISTER" => {
            let contact = msg.get("contact", "m").unwrap_or("").to_string();
            let extra = [("Contact", format!("{contact};expires=1200")), ("Expires", "1200".to_string())];
            Some(response(msg, 200, "OK", &extra, None))
        }
        "INVITE" => {
            let Some(offer) = parse_offer(&msg.body) else {
                return Some(response(msg, 488, "Not Acceptable Here", &[], None));
            };
            if !offer.pcmu {
                return Some(response(msg, 488, "Not Acceptable Here", &[], None));
            }
            let id = msg.call_id();
            if state.lock().map(|g| g.calls.len() >= MAX_CALLS && !g.calls.contains_key(&id)).unwrap_or(true) {
                return Some(response(msg, 486, "Busy Here", &[], None));
            }
            let remote: SocketAddr = format!("{}:{}", offer.ip, offer.port).parse().unwrap_or(SocketAddr::new(from.ip(), offer.port));
            let socket = match UdpSocket::bind("0.0.0.0:0") {
                Ok(s) => Arc::new(s),
                Err(_) => return Some(response(msg, 500, "Server Internal Error", &[], None)),
            };
            let port = socket.local_addr().map(|a| a.port()).unwrap_or(0);
            let channel = msg.target_user();
            let ssrc = (fnv(id.as_bytes()) & 0xffff_ffff) as u32;
            {
                let mut guard = state.lock().ok()?;
                guard.calls.insert(
                    id.clone(),
                    Call { channel, remote, learned: false, rtp: socket.clone(), ssrc, seq: 0, timestamp: 0, frame: [0; FRAME_SAMPLES], heard_at: None },
                );
            }
            // RTP in: decode the frame, remember who sent it.
            let state = state.clone();
            let call_id = id.clone();
            socket.set_read_timeout(Some(Duration::from_millis(500))).ok();
            let started = Instant::now();
            std::thread::spawn(move || {
                let mut buf = vec![0u8; 2048];
                loop {
                    let got = socket.recv_from(&mut buf);
                    let mut guard = match state.lock() {
                        Ok(g) => g,
                        Err(p) => p.into_inner(),
                    };
                    let Some(call) = guard.calls.get_mut(&call_id) else { return };
                    if call_expired(started, call.heard_at, Instant::now()) {
                        guard.calls.remove(&call_id);
                        tracing::info!(target: "og", "voice: dropped {call_id}, no audio");
                        return;
                    }
                    let Ok((n, src)) = got else { continue };
                    if n <= 12 || buf[0] >> 6 != 2 {
                        continue;
                    }
                    let csrc = (buf[0] & 0x0f) as usize * 4;
                    let start = 12 + csrc;
                    if buf[1] & 0x7f != 0 || n <= start {
                        continue; // not PCMU (telephone events, comfort noise)
                    }
                    if !call.learned {
                        call.remote = src;
                        call.learned = true;
                        tracing::info!(target: "og", "voice rtp: first audio for {call_id} from {src}");
                    }
                    let payload = &buf[start..n];
                    let mut frame = [0i16; FRAME_SAMPLES];
                    for (f, b) in frame.iter_mut().zip(payload.iter()) {
                        *f = ulaw_decode(*b);
                    }
                    call.frame = frame;
                    call.heard_at = Some(Instant::now());
                }
            });
            let sdp = sdp_answer(public_ip, port, fnv(id.as_bytes()) & 0xffff_ffff);
            let extra = [("Contact", format!("<sip:{}@{public_ip}>", msg.target_user()))];
            Some(response(msg, 200, "OK", &extra, Some(&sdp)))
        }
        "BYE" => {
            if let Ok(mut guard) = state.lock() {
                guard.calls.remove(&msg.call_id());
            }
            Some(response(msg, 200, "OK", &[], None))
        }
        "ACK" => None,
        // Everything else a client may send (OPTIONS keep-alive, SUBSCRIBE, MESSAGE, INFO, NOTIFY, REFER,
        // CANCEL) is acknowledged so the SDK carries on; none of them changes the conference.
        _ => Some(response(msg, 200, "OK", &[], None)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_call_that_never_speaks_or_goes_quiet_ends() {
        let start = Instant::now();
        let later = |s: u64| start + Duration::from_secs(s);
        assert!(!call_expired(start, None, later(10)));
        assert!(call_expired(start, None, later(31)), "a scanner's INVITE with no audio is dropped");
        assert!(!call_expired(start, Some(later(100)), later(200)), "talking recently keeps the call");
        assert!(call_expired(start, Some(later(100)), later(221)));
    }

    #[test]
    fn mu_law_round_trips_close() {
        for s in [-30000i16, -1000, -100, -1, 0, 1, 100, 1000, 12345, 30000] {
            let back = ulaw_decode(ulaw_encode(s)) as i32;
            assert!((back - s as i32).abs() <= (s as i32).abs() / 16 + 8, "{s} -> {back}");
        }
    }

    #[test]
    fn an_offer_and_its_answer_are_read() {
        let sdp = "v=0\r\nc=IN IP4 192.168.0.33\r\nt=0 0\r\nm=audio 28630 RTP/AVP 111 112 0 101\r\na=rtpmap:111 SIREN/16000\r\n";
        assert_eq!(parse_offer(sdp), Some(Offer { ip: "192.168.0.33".into(), port: 28630, pcmu: true }));
        assert!(!parse_offer("v=0\r\nc=IN IP4 1.2.3.4\r\nm=audio 4000 RTP/AVP 111 112\r\n").unwrap().pcmu);
        let answer = sdp_answer("203.0.113.5", 40000, 7);
        assert!(answer.contains("m=audio 40000 RTP/AVP 0 101") && answer.contains("c=IN IP4 203.0.113.5"));
    }

    #[test]
    fn a_invite_target_is_the_conference_user() {
        let m = Sip::parse("INVITE sip:confctl-64@bnw.libretel.com SIP/2.0\r\nCall-ID: abc\r\n\r\n").unwrap();
        assert_eq!(m.target_user(), "confctl-64");
        assert_eq!(m.method(), "INVITE");
    }

    #[test]
    fn mix_minus_leaves_out_the_listener() {
        let mut a = [0i16; FRAME_SAMPLES];
        let mut b = [0i16; FRAME_SAMPLES];
        a[0] = 1000;
        b[0] = 2000;
        let frames = vec![Some(a), Some(b), None];
        assert_eq!(mix_for(0, &frames)[0], 2000);
        assert_eq!(mix_for(1, &frames)[0], 1000);
        assert_eq!(mix_for(2, &frames)[0], 3000);
    }

    fn invite(call_id: &str, channel: &str, rtp_port: u16) -> String {
        let sdp = format!("v=0\r\nc=IN IP4 127.0.0.1\r\nt=0 0\r\nm=audio {rtp_port} RTP/AVP 111 0 101\r\na=rtpmap:0 PCMU/8000\r\n");
        format!(
            "INVITE sip:{channel}@retrora.local SIP/2.0\r\nVia: SIP/2.0/UDP 127.0.0.1:5000;branch=z9hG4bK1\r\nFrom: <sip:{call_id}@retrora.local>;tag=a\r\n\
             To: <sip:{channel}@retrora.local>\r\nCall-ID: {call_id}\r\nCSeq: 1 INVITE\r\nContact: <sip:127.0.0.1:5000>\r\nContent-Type: application/sdp\r\n\
             Content-Length: {}\r\n\r\n{sdp}",
            sdp.len()
        )
    }

    fn rtp(seq: u16, samples: &[i16]) -> Vec<u8> {
        let mut p = vec![0x80, 0x00];
        p.extend_from_slice(&seq.to_be_bytes());
        p.extend_from_slice(&(seq as u32 * 160).to_be_bytes());
        p.extend_from_slice(&1234u32.to_be_bytes());
        p.extend(samples.iter().map(|s| ulaw_encode(*s)));
        p
    }

    /// Two callers in one channel: B hears A, A does not hear A, and a third in another channel hears neither.
    #[test]
    fn two_callers_hear_each_other_but_not_themselves() {
        let voice = start("127.0.0.1:0".parse().unwrap(), "127.0.0.1".into()).unwrap();
        let sip_client = UdpSocket::bind("127.0.0.1:0").unwrap();
        sip_client.set_read_timeout(Some(Duration::from_secs(2))).unwrap();

        let join = |call_id: &str, channel: &str| -> (UdpSocket, SocketAddr) {
            let media = UdpSocket::bind("127.0.0.1:0").unwrap();
            media.set_read_timeout(Some(Duration::from_millis(300))).unwrap();
            let port = media.local_addr().unwrap().port();
            sip_client.send_to(invite(call_id, channel, port).as_bytes(), voice.sip_addr).unwrap();
            let mut buf = vec![0u8; 4096];
            let (n, _) = sip_client.recv_from(&mut buf).unwrap();
            let reply = Sip::parse(&String::from_utf8_lossy(&buf[..n])).unwrap();
            assert!(reply.start.starts_with("SIP/2.0 200"), "{}", reply.start);
            let answer = parse_offer(&reply.body).unwrap();
            assert!(answer.pcmu);
            (media, format!("127.0.0.1:{}", answer.port).parse().unwrap())
        };

        let (a, a_to) = join("call-a", "confctl-1");
        let (b, b_to) = join("call-b", "confctl-1");
        let (c, c_to) = join("call-c", "confctl-2");
        assert_eq!(voice.calls(), 3);

        // A speaks a loud tone for half a second; B and C send silence so the server learns their addresses.
        let tone: Vec<i16> = (0..160).map(|i| ((i as f32 * 0.35).sin() * 8000.0) as i16).collect();
        let silence = vec![0i16; 160];
        let energy = |sock: &UdpSocket| -> u64 {
            // The mixer sends a frame every 20 ms for as long as the call is up, so read for a fixed time.
            let mut total = 0u64;
            let mut buf = vec![0u8; 2048];
            let until = Instant::now() + Duration::from_millis(250);
            while Instant::now() < until {
                if let Ok((n, _)) = sock.recv_from(&mut buf) {
                    if n > 12 {
                        total += buf[12..n].iter().map(|b| (ulaw_decode(*b) as i64).unsigned_abs()).sum::<u64>();
                    }
                }
            }
            total
        };
        for seq in 0..25u16 {
            a.send_to(&rtp(seq, &tone), a_to).unwrap();
            b.send_to(&rtp(seq, &silence), b_to).unwrap();
            c.send_to(&rtp(seq, &silence), c_to).unwrap();
            std::thread::sleep(Duration::from_millis(20));
        }
        let (heard_by_b, heard_by_a, heard_by_c) = (energy(&b), energy(&a), energy(&c));
        assert!(heard_by_b > 100_000, "B should hear A: {heard_by_b}");
        assert!(heard_by_a < heard_by_b / 20, "A should not hear itself: {heard_by_a} vs {heard_by_b}");
        assert!(heard_by_c < heard_by_b / 20, "C is in another channel: {heard_by_c}");

        // BYE ends the call.
        let bye = "BYE sip:confctl-1@retrora.local SIP/2.0\r\nVia: SIP/2.0/UDP 127.0.0.1:5000;branch=z9hG4bK2\r\nFrom: <sip:a@x>;tag=a\r\nTo: <sip:b@x>;tag=b\r\nCall-ID: call-a\r\nCSeq: 2 BYE\r\nContent-Length: 0\r\n\r\n";
        sip_client.send_to(bye.as_bytes(), voice.sip_addr).unwrap();
        let mut buf = vec![0u8; 4096];
        let _ = sip_client.recv_from(&mut buf).unwrap();
        assert_eq!(voice.calls(), 2);
    }
}
