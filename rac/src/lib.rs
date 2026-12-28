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

/// Bitmask flags embedded in every `RAC2` integrity-bound ticket.
pub const RAC_FLAG_DEBUGGER: u32 = 1 << 0;
pub const RAC_FLAG_HW_BREAKPOINT: u32 = 1 << 1;
pub const RAC_FLAG_CHEAT_PROCESS: u32 = 1 << 2;
pub const RAC_FLAG_SUSPICIOUS_MODULE: u32 = 1 << 3;
pub const RAC_FLAG_CHEAT_DRIVER: u32 = 1 << 4;
pub const RAC_FLAG_API_HOOK: u32 = 1 << 5;
pub const RAC_FLAG_TEXT_TAMPER: u32 = 1 << 6;
pub const RAC_FLAG_TIMING_ANOMALY: u32 = 1 << 7;
pub const RAC_FLAG_RWX_HIGH: u32 = 1 << 8;
pub const RAC_FLAG_WATCHDOG_LATCH: u32 = 1 << 9;

/// Flags that represent hard tamper / active cheating and block public online admission.
pub const RAC_HARD_FLAG_MASK: u32 = RAC_FLAG_DEBUGGER
    | RAC_FLAG_HW_BREAKPOINT
    | RAC_FLAG_CHEAT_PROCESS
    | RAC_FLAG_SUSPICIOUS_MODULE
    | RAC_FLAG_CHEAT_DRIVER
    | RAC_FLAG_API_HOOK
    | RAC_FLAG_TEXT_TAMPER
    | RAC_FLAG_WATCHDOG_LATCH;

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

/// Integrity-bound `RAC2` attestation ticket signed by the RAC service.
///
/// Binds the server challenge nonce, process IDs, monotonic sequence counter, integrity flag
/// bitmask, RAC in-memory `.text` SHA-256, helper DLL SHA-256, and the exact SHA-256 digest of
/// the serialized `IntegrityReport` JSON so neither a ticket nor its telemetry can be forged or
/// swapped independently.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TicketV2 {
    pub version: String,
    pub pid: u32,
    pub game_pid: u32,
    pub seq: u64,
    pub issued: u64,
    pub expiry: u64,
    pub nonce: String,
    pub flags: u32,
    pub self_text_sha256: String,
    pub helper_sha256: String,
    pub report_sha256: String,
    pub mac: String,
}

impl TicketV2 {
    pub fn encode(&self) -> String {
        format!(
            "RAC2 {} {} {} {} {} {} {} {:08x} {} {} {} {}",
            self.version,
            self.pid,
            self.game_pid,
            self.seq,
            self.issued,
            self.expiry,
            self.nonce,
            self.flags,
            norm_hash_field(&self.self_text_sha256),
            norm_hash_field(&self.helper_sha256),
            norm_hash_field(&self.report_sha256),
            self.mac
        )
    }

    pub fn parse(line: &str) -> Option<Self> {
        let mut parts = line.split_whitespace();
        if parts.next()? != "RAC2" {
            return None;
        }
        let version = parts.next()?.to_string();
        let pid = parts.next()?.parse().ok()?;
        let game_pid = parts.next()?.parse().ok()?;
        let seq = parts.next()?.parse().ok()?;
        let issued = parts.next()?.parse().ok()?;
        let expiry = parts.next()?.parse().ok()?;
        let nonce = parts.next()?.to_string();
        let flags_hex = parts.next()?;
        let flags = u32::from_str_radix(flags_hex, 16).ok()?;
        let self_text_sha256 = parts.next()?.to_string();
        let helper_sha256 = parts.next()?.to_string();
        let report_sha256 = parts.next()?.to_string();
        let mac = parts.next()?.to_string();
        if parts.next().is_some() {
            return None;
        }
        Some(Self {
            version,
            pid,
            game_pid,
            seq,
            issued,
            expiry,
            nonce,
            flags,
            self_text_sha256,
            helper_sha256,
            report_sha256,
            mac,
        })
    }

    pub fn has_hard_tamper(&self) -> bool {
        (self.flags & RAC_HARD_FLAG_MASK) != 0
    }
}

fn norm_hash_field(value: &str) -> &str {
    let trimmed = value.trim();
    if trimmed.is_empty() {
        "none"
    } else {
        trimmed
    }
}

pub fn valid_hash_field(value: &str) -> bool {
    value == "none" || (value.len() == 64 && value.bytes().all(|b| b.is_ascii_hexdigit()))
}

pub fn sha256_hex(bytes: &[u8]) -> String {
    let digest = Sha256::digest(bytes);
    hex(&digest)
}

/// Best-effort volatile zeroization of sensitive stack buffers (keys, reconstructed secrets).
#[inline(never)]
pub fn zeroize_bytes(buf: &mut [u8]) {
    for b in buf.iter_mut() {
        unsafe { core::ptr::write_volatile(b, 0) };
    }
    core::sync::atomic::compiler_fence(core::sync::atomic::Ordering::SeqCst);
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

#[allow(clippy::too_many_arguments)]
pub fn issue_ticket_v2(
    key: &[u8],
    pid: u32,
    game_pid: u32,
    seq: u64,
    now: u64,
    nonce: &str,
    flags: u32,
    self_text_sha256: Option<&str>,
    helper_sha256: Option<&str>,
    report_sha256: &str,
) -> TicketV2 {
    let mut ticket = TicketV2 {
        version: VERSION.to_string(),
        pid,
        game_pid,
        seq,
        issued: now,
        expiry: now.saturating_add(TICKET_TTL_SECS),
        nonce: nonce.to_string(),
        flags,
        self_text_sha256: self_text_sha256.unwrap_or("none").to_ascii_lowercase(),
        helper_sha256: helper_sha256.unwrap_or("none").to_ascii_lowercase(),
        report_sha256: report_sha256.to_ascii_lowercase(),
        mac: String::new(),
    };
    ticket.mac = mac_for_v2(key, &ticket);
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

pub fn verify_ticket_v2(key: &[u8], ticket: &TicketV2, now: u64) -> Result<(), &'static str> {
    if key.len() < MIN_TICKET_KEY_LEN {
        return Err("invalid");
    }
    if !version_supported(&ticket.version) {
        return Err("outdated");
    }
    if !valid_nonce(&ticket.nonce) {
        return Err("invalid");
    }
    if !valid_hash_field(&ticket.self_text_sha256)
        || !valid_hash_field(&ticket.helper_sha256)
        || ticket.report_sha256.len() != 64
        || !ticket.report_sha256.bytes().all(|b| b.is_ascii_hexdigit())
    {
        return Err("invalid");
    }
    if ticket.issued > now.saturating_add(5) {
        return Err("invalid");
    }
    if ticket.expiry <= now || ticket.expiry > ticket.issued.saturating_add(TICKET_TTL_SECS) {
        return Err("expired");
    }
    if !mac_eq(&ticket.mac, &mac_for_v2(key, ticket)) {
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

fn mac_for_v2(key: &[u8], ticket: &TicketV2) -> String {
    let payload = format!(
        "RAC2|{}|{}|{}|{}|{}|{}|{}|{:08x}|{}|{}|{}",
        ticket.version,
        ticket.pid,
        ticket.game_pid,
        ticket.seq,
        ticket.issued,
        ticket.expiry,
        ticket.nonce,
        ticket.flags,
        norm_hash_field(&ticket.self_text_sha256),
        norm_hash_field(&ticket.helper_sha256),
        norm_hash_field(&ticket.report_sha256),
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
    let out: [u8; 32] = outer.finalize().into();
    zeroize_bytes(&mut block);
    zeroize_bytes(&mut ipad);
    zeroize_bytes(&mut opad);
    out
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

/// Cryptographically secure 128-bit hex nonce. Fails closed if the OS CSPRNG is unavailable.
pub fn try_nonce() -> Result<String, &'static str> {
    let mut bytes = [0u8; 16];
    getrandom(&mut bytes).map_err(|_| "csprng_unavailable")?;
    let out = hex(&bytes);
    zeroize_bytes(&mut bytes);
    Ok(out)
}

/// Cryptographically secure 128-bit hex nonce. Panics rather than falling back to predictable
/// `now_secs() ^ pid` entropy if the OS CSPRNG fails.
pub fn nonce() -> String {
    try_nonce().expect("OS CSPRNG unavailable for RAC nonce")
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

    #[test]
    fn ticket_v2_binds_integrity_and_rejects_tamper() {
        let report_hash = sha256_hex(b"{\"version\":\"1.0.0\"}");
        let ticket = issue_ticket_v2(
            KEY,
            42,
            9001,
            7,
            1_000,
            "abcd1234",
            RAC_FLAG_RWX_HIGH,
            Some(&report_hash),
            None,
            &report_hash,
        );
        assert!(!ticket.has_hard_tamper());
        let parsed = TicketV2::parse(&ticket.encode()).expect("RAC2 round-trip");
        assert_eq!(parsed, ticket);
        assert_eq!(verify_ticket_v2(KEY, &parsed, 1_000), Ok(()));
        assert_eq!(verify_ticket_v2(KEY, &parsed, 1_000 + TICKET_TTL_SECS), Err("expired"));

        let mut tampered = parsed.clone();
        tampered.report_sha256 = sha256_hex(b"tampered");
        assert_eq!(verify_ticket_v2(KEY, &tampered, 1_000), Err("invalid"));

        let mut flagged = parsed;
        flagged.flags |= RAC_FLAG_API_HOOK;
        flagged.mac = mac_for_v2(KEY, &flagged);
        assert!(flagged.has_hard_tamper());
        assert_eq!(verify_ticket_v2(KEY, &flagged, 1_000), Ok(()));
    }
}
