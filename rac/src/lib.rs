use sha2::{Digest, Sha256};
use std::time::{SystemTime, UNIX_EPOCH};

pub mod integrity;
pub mod obf;

pub const SERVICE_NAME: &str = "RetroraAntiCheat";
pub const DISPLAY_NAME: &str = "Retrora Anti-Cheat";
pub const PIPE_NAME: &str = r"\\.\pipe\RetroraAntiCheat";
pub const LEGACY_PIPE_NAME: &str = r"\\.\pipe\RetroraRAC";
pub const LEGACY_SERVICE_NAME: &str = "RetroraRAC";
pub const VERSION: &str = "1.0.0";
/// Versions accepted during the transition to unified `1.0.0` versioning across all builds.
pub const COMPAT_VERSIONS: &[&str] = &["1.0.0", "1.0.1"];
pub const TICKET_TTL_SECS: u64 = 120;
pub const MIN_TICKET_KEY_LEN: usize = 32;

pub fn version_supported(version: &str) -> bool {
    version == VERSION || COMPAT_VERSIONS.contains(&version)
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Ticket {
    pub version: String,
    pub pid: u32,
    pub issued: u64,
    pub expiry: u64,
    pub nonce: String,
    pub mac: String,
}

impl Ticket {
    pub fn encode(&self) -> String {
        format!(
            "RAC1 {} {} {} {} {} {}",
            self.version, self.pid, self.issued, self.expiry, self.nonce, self.mac
        )
    }

    pub fn parse(line: &str) -> Option<Self> {
        let mut parts = line.split_whitespace();
        if parts.next()? != "RAC1" {
            return None;
        }
        Some(Self {
            version: parts.next()?.to_string(),
            pid: parts.next()?.parse().ok()?,
            issued: parts.next()?.parse().ok()?,
            expiry: parts.next()?.parse().ok()?,
            nonce: parts.next()?.to_string(),
            mac: parts.next()?.to_string(),
        })
        .filter(|_| parts.next().is_none())
    }
}

pub fn now_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

pub fn issue_ticket(key: &[u8], pid: u32, now: u64, nonce: &str) -> Ticket {
    let mut ticket = Ticket {
        version: VERSION.to_string(),
        pid,
        issued: now,
        expiry: now.saturating_add(TICKET_TTL_SECS),
        nonce: nonce.to_string(),
        mac: String::new(),
    };
    ticket.mac = mac_for(key, &ticket);
    ticket
}

pub fn valid_nonce(nonce: &str) -> bool {
    !nonce.is_empty() && nonce.len() <= 64 && nonce.bytes().all(|b| b.is_ascii_hexdigit())
}

pub fn verify_ticket(key: &[u8], ticket: &Ticket, now: u64) -> Result<(), &'static str> {
    if key.len() < MIN_TICKET_KEY_LEN {
        return Err("invalid");
    }
    if !version_supported(&ticket.version) {
        return Err("outdated");
    }
    if !valid_nonce(&ticket.nonce) {
        return Err("invalid");
    }
    if ticket.issued > now.saturating_add(5) {
        return Err("invalid");
    }
    if ticket.expiry <= now || ticket.expiry > ticket.issued.saturating_add(TICKET_TTL_SECS) {
        return Err("expired");
    }
    if !mac_eq(&ticket.mac, &mac_for(key, ticket)) {
        return Err("invalid");
    }
    Ok(())
}

pub fn heartbeat_ok(line: &str) -> bool {
    let mut parts = line.split_whitespace();
    parts.next() == Some("OK") && parts.next().is_some_and(version_supported)
}

fn mac_for(key: &[u8], ticket: &Ticket) -> String {
    let payload = format!(
        "RAC1|{}|{}|{}|{}|{}",
        ticket.version, ticket.pid, ticket.issued, ticket.expiry, ticket.nonce
    );
    hex(&hmac_sha256(key, payload.as_bytes()))
}

fn hmac_sha256(key: &[u8], data: &[u8]) -> [u8; 32] {
    let mut block = [0u8; 64];
    if key.len() > 64 {
        let hashed = Sha256::digest(key);
        block[..hashed.len()].copy_from_slice(&hashed);
    } else {
        block[..key.len()].copy_from_slice(key);
    }
    let mut ipad = [0x36u8; 64];
    let mut opad = [0x5cu8; 64];
    for i in 0..64 {
        ipad[i] ^= block[i];
        opad[i] ^= block[i];
    }
    let mut inner = Sha256::new();
    inner.update(ipad);
    inner.update(data);
    let inner_hash = inner.finalize();
    let mut outer = Sha256::new();
    outer.update(opad);
    outer.update(inner_hash);
    outer.finalize().into()
}

fn hex(bytes: &[u8]) -> String {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let mut out = String::with_capacity(bytes.len() * 2);
    for byte in bytes {
        out.push(HEX[(byte >> 4) as usize] as char);
        out.push(HEX[(byte & 0x0f) as usize] as char);
    }
    out
}

fn mac_eq(left: &str, right: &str) -> bool {
    if left.len() != right.len() {
        return false;
    }
    left.bytes()
        .zip(right.bytes())
        .fold(0u8, |acc, (a, b)| acc | (a ^ b))
        == 0
}

pub fn nonce() -> String {
    let mut bytes = [0u8; 16];
    if getrandom(&mut bytes).is_err() {
        let mix = now_secs() ^ u64::from(std::process::id());
        bytes[..8].copy_from_slice(&mix.to_le_bytes());
    }
    hex(&bytes)
}

fn getrandom(buf: &mut [u8]) -> Result<(), ()> {
    #[cfg(windows)]
    {
        use windows::Win32::Security::Cryptography::{BCryptGenRandom, BCRYPT_USE_SYSTEM_PREFERRED_RNG};
        let status = unsafe { BCryptGenRandom(None, buf, BCRYPT_USE_SYSTEM_PREFERRED_RNG) };
        if status.is_ok() {
            return Ok(());
        }
        Err(())
    }
    #[cfg(unix)]
    {
        use std::io::Read;
        let mut f = std::fs::File::open("/dev/urandom").map_err(|_| ())?;
        f.read_exact(buf).map_err(|_| ())
    }
    #[cfg(not(any(windows, unix)))]
    {
        let _ = buf;
        Err(())
    }
}

#[cfg(windows)]
pub mod pipe;

#[cfg(test)]
mod tests {
    use super::*;

    const KEY: &[u8] = b"rac-library-test-key-0123456789abcdef";

    #[test]
    fn issued_ticket_verifies_until_it_expires() {
        let ticket = issue_ticket(KEY, 42, 1_000, "abcd1234");
        assert_eq!(verify_ticket(KEY, &ticket, 1_000), Ok(()));
        assert_eq!(verify_ticket(KEY, &ticket, 1_000 + TICKET_TTL_SECS - 1), Ok(()));
        assert_eq!(verify_ticket(KEY, &ticket, 1_000 + TICKET_TTL_SECS), Err("expired"));
    }

    #[test]
    fn tampered_or_outdated_tickets_are_rejected() {
        let mut ticket = issue_ticket(KEY, 7, 50, "ff00aa11");
        ticket.pid = 8;
        assert_eq!(verify_ticket(KEY, &ticket, 50), Err("invalid"));
        let mut old = issue_ticket(KEY, 7, 50, "ff00aa11");
        old.version = "0.0.1".into();
        old.mac = mac_for(KEY, &old);
        assert_eq!(verify_ticket(KEY, &old, 50), Err("outdated"));
    }

    #[test]
    fn tickets_need_the_service_key() {
        let ticket = issue_ticket(KEY, 7, 50, "ff00aa11");
        assert_eq!(verify_ticket(b"another-key-that-is-long-enough-0", &ticket, 50), Err("invalid"));
        assert_eq!(verify_ticket(b"short", &ticket, 50), Err("invalid"));
    }

    #[test]
    fn ticket_round_trip_and_heartbeat_parse() {
        let ticket = issue_ticket(KEY, 9, 80, "deadbeef");
        let parsed = Ticket::parse(&ticket.encode()).expect("encoded ticket");
        assert_eq!(parsed, ticket);
        assert!(Ticket::parse("OK 1.0.0").is_none());
        assert!(heartbeat_ok(&format!("OK {VERSION} 9")));
        assert!(heartbeat_ok("OK 1.0.0 9"));
        assert!(heartbeat_ok("OK 1.0.1 9"));
        assert!(!heartbeat_ok("OK 0.9.0"));
        assert!(!heartbeat_ok("ERR missing"));
    }
}
