//! Which Fortnite net family a match connection belongs to.
//!
//! Retrora's from-scratch gameserver speaks **Season 1 / UE 4.16** (1.8.1) end to end.
//! Winterfest 2023 (28.01) is UE5: same lobby/services path, different handshake details,
//! map (`Helios_Terrain`), and replication layouts. Until a UE5 path exists, the gameserver
//! must Welcome the right map and refuse the 1.8.1 Join spawn so it does not crash the client.

use std::net::{SocketAddr, SocketAddrV4, ToSocketAddrs};
use std::path::PathBuf;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct WinterfestEndpoint {
    pub game: SocketAddrV4,
    pub beacon_port: u16,
}

const WINTERFEST_GAME_ADDR: &str = "RETRORA_WINTERFEST_MATCH_ADDR";
const WINTERFEST_BEACON_PORT: &str = "RETRORA_WINTERFEST_BEACON_PORT";
const WINTERFEST_COHOSTED: &str = "RETRORA_WINTERFEST_COHOSTED";
// The legacy session document advertises these UDP ports in og.rs. On one
// VPS they are reserved even when the modern authority uses a different IP.
const SEASON1_UDP_PORTS: [u16; 2] = [7777, 15009];

impl WinterfestEndpoint {
    pub fn configured() -> Option<Self> {
        let result = (|| {
            let game = Self::read_env(WINTERFEST_GAME_ADDR)?;
            let beacon = Self::read_env(WINTERFEST_BEACON_PORT)?;
            let endpoint = Self::from_values(game.as_deref(), beacon.as_deref())?;
            let Some(endpoint) = endpoint else { return Ok(None) };
            let cohosted = Self::read_env(WINTERFEST_COHOSTED)?;
            endpoint.enforce_host_layout(cohosted.as_deref()).map(Some)
        })();
        match result {
            Ok(endpoint) => endpoint,
            Err(reason) => {
                // Configuration-time only. Do not print raw environment values.
                eprintln!("[28.01] Shared-match endpoint disabled: {reason}");
                None
            }
        }
    }

    fn enforce_host_layout(self, cohosted: Option<&str>) -> Result<Self, &'static str> {
        match cohosted.map(str::trim) {
            None | Some("0") => Ok(self),
            Some("1") => {
                if SEASON1_UDP_PORTS.contains(&self.game.port())
                    || SEASON1_UDP_PORTS.contains(&self.beacon_port)
                {
                    return Err("co-hosted 28.01 cannot use the 1.8.1 UDP ports 7777 or 15009");
                }
                Ok(self)
            }
            Some(_) => Err("RETRORA_WINTERFEST_COHOSTED must be 0 or 1"),
        }
    }

    fn read_env(name: &'static str) -> Result<Option<String>, &'static str> {
        match std::env::var(name) {
            Ok(value) => Ok(Some(value)),
            Err(std::env::VarError::NotPresent) => Ok(None),
            Err(std::env::VarError::NotUnicode(_)) => Err(name),
        }
    }

    fn from_values(game: Option<&str>, beacon: Option<&str>) -> Result<Option<Self>, &'static str> {
        match (game, beacon) {
            (None, None) => Ok(None),
            (None, Some(_)) => Err("RETRORA_WINTERFEST_MATCH_ADDR is missing"),
            (Some(_), None) => Err("RETRORA_WINTERFEST_BEACON_PORT is missing"),
            (Some(game), Some(beacon)) => Self::parse(game, beacon).map(Some),
        }
    }

    fn parse(game: &str, beacon: &str) -> Result<Self, &'static str> {
        let (host, port) = game.trim().rsplit_once(':')
            .ok_or("RETRORA_WINTERFEST_MATCH_ADDR must be host:port")?;
        let valid_port = |value: &str| value.parse::<u16>().ok().filter(|port| *port != 0);
        let port = valid_port(port)
            .ok_or("RETRORA_WINTERFEST_MATCH_ADDR needs a nonzero game port")?;
        let beacon_port = valid_port(beacon.trim())
            .ok_or("RETRORA_WINTERFEST_BEACON_PORT needs a nonzero beacon port")?;
        if port == beacon_port {
            return Err("the game and beacon ports must differ");
        }
        if host.is_empty()
            || !host.bytes().all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'.' | b'-'))
        {
            return Err("RETRORA_WINTERFEST_MATCH_ADDR needs a valid IPv4 address or hostname");
        }
        let game = (host, port).to_socket_addrs()
            .map_err(|_| "RETRORA_WINTERFEST_MATCH_ADDR could not be resolved")?
            .find_map(|address| match address {
                SocketAddr::V4(address) => {
                    let ip = address.ip();
                    (!ip.is_unspecified() && !ip.is_multicast() && !ip.is_broadcast()).then_some(address)
                }
                SocketAddr::V6(_) => None,
            }).ok_or("RETRORA_WINTERFEST_MATCH_ADDR has no usable IPv4 address")?;
        Ok(Self { game, beacon_port })
    }
}

/// Network version the 1.8.1 client puts in `NMT_Hello` (captured live 2026-10-14).
pub const HELLO_VERSION_1_8_1: u32 = 541_653_007;

pub const MAP_1_8_1: &str = "/Game/Athena/Maps/Athena_Terrain";
pub const MODE_1_8_1: &str = "/Script/FortniteGame.FortGameModeAthena";

/// Chapter 5 Season 1 / Winterfest 2023 island (from 28.01 pak paths).
pub const MAP_28_01: &str = "/Game/Athena/Helios/Maps/Helios_Terrain";
pub const MODE_28_01: &str = "/Script/FortniteGame.FortGameModeAthena";

/// Chapter 2 Season 2 (`12.00` primary, `12.41` fallback) Athena Apollo map path.
pub const MAP_12_00: &str = "/Game/Athena/Apollo/Maps/Apollo_Terrain";
pub const MAP_12_41: &str = MAP_12_00;

/// Playlist name both 1.8.1 and 28.01 still carry as `Playlist_DefaultSolo`.
pub const PLAYLIST_DEFAULT_SOLO: &str = "Playlist_DefaultSolo";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MatchFamily {
    /// UE 4.16 Season 1 (1.7.x / 1.8.1): full gameserver path.
    Season1,
    /// UE 4.24/4.25 Chapter 2 Season 2 (`12.00` primary, `12.41` fallback): Apollo map; dedicated match server TBD.
    Chapter2S2,
    /// UE5 Winterfest 2023 (28.01): Welcome Helios; Join spawn not implemented.
    Winterfest28,
    /// Modern build (Season 19+) that is not 28.01: Welcome Athena defaults; no S1 spawn.
    UnknownModern,
}

impl MatchFamily {
    pub fn label(self) -> &'static str {
        match self {
            Self::Season1 => "season1-ue416",
            Self::Chapter2S2 => "ch2s2-12.00-ue424",
            Self::Winterfest28 => "winterfest-28.01-ue5",
            Self::UnknownModern => "modern-unknown",
        }
    }

    pub fn shared_release(self) -> Option<&'static str> {
        match self {
            Self::Season1 => Some("1.8.1"),
            Self::Chapter2S2 => Some("12.00"),
            Self::Winterfest28 => Some("28.01"),
            Self::UnknownModern => None,
        }
    }

    pub fn speaks_season1_replication(self) -> bool {
        matches!(self, Self::Season1)
    }

    pub fn map(self) -> &'static str {
        match self {
            Self::Season1 | Self::UnknownModern => MAP_1_8_1,
            Self::Chapter2S2 => MAP_12_41,
            Self::Winterfest28 => MAP_28_01,
        }
    }

    pub fn game_mode(self) -> &'static str {
        match self {
            Self::Season1 | Self::Chapter2S2 | Self::UnknownModern => MODE_1_8_1,
            Self::Winterfest28 => MODE_28_01,
        }
    }

    pub fn playlist(self) -> &'static str {
        PLAYLIST_DEFAULT_SOLO
    }
}

/// Classify from the client's `NMT_Hello` network version when known.
pub fn from_hello_version(version: Option<u32>) -> MatchFamily {
    match version {
        Some(HELLO_VERSION_1_8_1) => MatchFamily::Season1,
        Some(_) => MatchFamily::UnknownModern,
        None => MatchFamily::Season1,
    }
}

/// Classify from a dotted build string (`28.01`, `1.8.1`, `++Fortnite+Release-28.01-...`).
pub fn from_build_text(text: &str) -> MatchFamily {
    let t = text.trim();
    if t.starts_with("28.") || t.contains("Release-28.") || t.contains("-28.01") {
        return MatchFamily::Winterfest28;
    }
    if t.starts_with("12.") || t.contains("Release-12.") || t.contains("-12.00") || t.contains("-12.41") {
        return MatchFamily::Chapter2S2;
    }
    if let Some((maj, rest)) = t.split_once('.') {
        if let Ok(major) = maj.parse::<u32>() {
            if major == 28 {
                return MatchFamily::Winterfest28;
            }
            if major == 12 {
                return MatchFamily::Chapter2S2;
            }
            if major >= 19 {
                return MatchFamily::UnknownModern;
            }
            if major <= 5 {
                return MatchFamily::Season1;
            }
            let _ = rest;
            return MatchFamily::UnknownModern;
        }
    }
    MatchFamily::Season1
}

/// Prefer env override, then the launcher's `active-build.txt`, else Season 1.
pub fn from_env_or_active_build() -> MatchFamily {
    if let Ok(raw) = std::env::var("RETRORA_GS_FAMILY") {
        return match raw.trim().to_ascii_lowercase().as_str() {
            "1.8.1" | "181" | "s1" | "season1" | "ue416" => MatchFamily::Season1,
            "12.00" | "1200" | "12.0.0" | "12.41" | "1241" | "ch2s2" | "s12" | "season12" | "ue424" | "ue425" => MatchFamily::Chapter2S2,
            "28.01" | "2801" | "winterfest" | "ue5" | "s28" => MatchFamily::Winterfest28,
            "modern" => MatchFamily::UnknownModern,
            other => from_build_text(other),
        };
    }
    if let Ok(map) = std::env::var("RETRORA_GS_MAP") {
        if map.contains("Helios") {
            return MatchFamily::Winterfest28;
        }
        if map.contains("Apollo") {
            return MatchFamily::Chapter2S2;
        }
    }
    active_build_text()
        .as_deref()
        .map(from_build_text)
        .unwrap_or(MatchFamily::Season1)
}

fn active_build_path() -> PathBuf {
    if let Ok(p) = std::env::var("RETRORA_ACTIVE_BUILD") {
        return PathBuf::from(p);
    }
    if let Ok(dir) = std::env::var("RETRORA_DATA") {
        let beside = PathBuf::from(&dir).join("active-build.txt");
        if beside.is_file() {
            return beside;
        }
    }
    std::env::var_os("APPDATA")
        .map(|a| PathBuf::from(a).join("Retrora").join("active-build.txt"))
        .unwrap_or_else(|| PathBuf::from("active-build.txt"))
}

fn active_build_text() -> Option<String> {
    decode_active_build(&std::fs::read(active_build_path()).ok()?)
}

// Windows PowerShell can emit a UTF-16 BOM when a build marker is written with
// Out-File; a UTF-8 BOM is also common in manually saved markers.
fn decode_active_build(bytes: &[u8]) -> Option<String> {
    let (payload, little_endian) = if let Some(payload) = bytes.strip_prefix(&[0xff, 0xfe]) {
        (payload, true)
    } else if let Some(payload) = bytes.strip_prefix(&[0xfe, 0xff]) {
        (payload, false)
    } else {
        let payload = bytes.strip_prefix(&[0xef, 0xbb, 0xbf]).unwrap_or(bytes);
        return std::str::from_utf8(payload).ok().map(str::to_owned);
    };
    let units = payload.chunks_exact(2);
    if !units.remainder().is_empty() {
        return None;
    }
    let text: Result<String, _> = char::decode_utf16(units.map(|pair| {
        let word = [pair[0], pair[1]];
        if little_endian { u16::from_le_bytes(word) } else { u16::from_be_bytes(word) }
    })).collect();
    text.ok()
}

/// Map/mode pair for Welcome, honouring explicit `RETRORA_GS_MAP` / `RETRORA_GS_MODE`.
pub fn welcome_map_mode(family: MatchFamily) -> (String, String) {
    let map = std::env::var("RETRORA_GS_MAP").unwrap_or_else(|_| family.map().into());
    let mode = std::env::var("RETRORA_GS_MODE").unwrap_or_else(|_| family.game_mode().into());
    (map, mode)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn winterfest_endpoint_requires_two_valid_distinct_ports() {
        let endpoint = WinterfestEndpoint::parse("127.0.0.1:27777", "15009").unwrap();
        assert_eq!(endpoint.game.to_string(), "127.0.0.1:27777");
        assert_eq!(endpoint.beacon_port, 15009);
        for (game, beacon) in [
            ("127.0.0.1:27777", ""),
            ("127.0.0.1:27777", "0"),
            ("127.0.0.1:27777", "27777"),
            ("127.0.0.1:0", "15009"),
            ("0.0.0.0:27777", "15009"),
            ("224.0.0.1:27777", "15009"),
            ("255.255.255.255:27777", "15009"),
            ("not a host:27777", "15009"),
        ] {
            assert!(WinterfestEndpoint::parse(game, beacon).is_err(), "{game} / {beacon}");
        }
    }

    #[test]
    fn winterfest_configuration_distinguishes_disabled_partial_and_invalid() {
        let game = "127.0.0.1:27777";
        assert_eq!(WinterfestEndpoint::from_values(None, None), Ok(None));
        assert_eq!(WinterfestEndpoint::from_values(Some(game), None),
                   Err("RETRORA_WINTERFEST_BEACON_PORT is missing"));
        assert_eq!(WinterfestEndpoint::from_values(None, Some("15009")),
                   Err("RETRORA_WINTERFEST_MATCH_ADDR is missing"));
        assert_eq!(WinterfestEndpoint::from_values(Some(game), Some("27777")),
                   Err("the game and beacon ports must differ"));
        assert_eq!(WinterfestEndpoint::from_values(Some("0.0.0.0:27777"), Some("15009")),
                   Err("RETRORA_WINTERFEST_MATCH_ADDR has no usable IPv4 address"));
        assert!(WinterfestEndpoint::from_values(Some(game), Some("15009")).unwrap().is_some());
    }

    #[test]
    fn cohosted_endpoint_keeps_both_legacy_udp_ports_reserved() {
        const COLLISION: &str = "co-hosted 28.01 cannot use the 1.8.1 UDP ports 7777 or 15009";
        for (game, beacon) in [
            ("192.0.2.30:7777", "25009"),
            ("192.0.2.30:15009", "25009"),
            ("192.0.2.30:27777", "7777"),
            ("192.0.2.30:27777", "15009"),
        ] {
            let endpoint = WinterfestEndpoint::parse(game, beacon).unwrap();
            assert_eq!(endpoint.enforce_host_layout(Some("1")), Err(COLLISION));
            assert_eq!(endpoint.enforce_host_layout(Some("0")), Ok(endpoint));
            assert_eq!(endpoint.enforce_host_layout(None), Ok(endpoint));
        }
        let isolated = WinterfestEndpoint::parse("192.0.2.30:27777", "25009").unwrap();
        assert_eq!(isolated.enforce_host_layout(Some("1")), Ok(isolated));
        assert_eq!(isolated.enforce_host_layout(Some("yes")),
                   Err("RETRORA_WINTERFEST_COHOSTED must be 0 or 1"));
    }

    #[test]
    fn winterfest_endpoint_resolves_hostnames_for_the_ipv4_session() {
        let endpoint = WinterfestEndpoint::parse("localhost:27777", "15009").unwrap();
        assert!(endpoint.game.ip().is_loopback());
        assert_eq!(endpoint.game.port(), 27777);
        assert_eq!(endpoint.beacon_port, 15009);
    }

    #[test]
    fn hello_version_keeps_1_8_1_on_the_season1_path() {
        assert_eq!(from_hello_version(Some(HELLO_VERSION_1_8_1)), MatchFamily::Season1);
        assert!(from_hello_version(Some(HELLO_VERSION_1_8_1)).speaks_season1_replication());
    }

    #[test]
    fn other_hello_versions_are_not_season1_replication() {
        let family = from_hello_version(Some(0xDEAD_BEEF));
        assert_eq!(family, MatchFamily::UnknownModern);
        assert!(!family.speaks_season1_replication());
    }

    #[test]
    fn build_text_picks_helios_for_28_01() {
        for text in ["28.01", "28.01-CL-30313795", "++Fortnite+Release-28.01-CL-30313795"] {
            let family = from_build_text(text);
            assert_eq!(family, MatchFamily::Winterfest28, "{text}");
            assert_eq!(family.map(), MAP_28_01);
            assert!(!family.speaks_season1_replication());
        }
    }

    #[test]
    fn windows_build_marker_encodings_keep_versions_separate() {
        for (build, expected) in [("28.01", MatchFamily::Winterfest28), ("1.8.1", MatchFamily::Season1)] {
            let marker = format!("{build}\r\n");
            let mut utf8_bom = vec![0xef, 0xbb, 0xbf];
            utf8_bom.extend_from_slice(marker.as_bytes());
            let mut utf16_le = vec![0xff, 0xfe];
            let mut utf16_be = vec![0xfe, 0xff];
            for word in marker.encode_utf16() {
                utf16_le.extend_from_slice(&word.to_le_bytes());
                utf16_be.extend_from_slice(&word.to_be_bytes());
            }
            for bytes in [marker.as_bytes(), &utf8_bom, &utf16_le, &utf16_be] {
                let text = decode_active_build(bytes).expect("valid build marker");
                assert_eq!(text, marker);
                assert_eq!(from_build_text(&text), expected);
            }
        }
    }

    #[test]
    fn invalid_build_marker_does_not_produce_partial_text() {
        assert_eq!(decode_active_build(&[0xff, 0xfe, b'2']), None);
        assert_eq!(decode_active_build(&[0xff, 0xfe, 0x00, 0xd8]), None);
        assert_eq!(decode_active_build(&[0xff]), None);
    }

    #[test]
    fn build_text_keeps_season1_for_1_8_1() {
        assert_eq!(from_build_text("1.8.1"), MatchFamily::Season1);
        assert_eq!(from_build_text("1.8.1").map(), MAP_1_8_1);
    }

    #[test]
    fn family_maps_point_season1_and_helios_apart() {
        assert_eq!(MatchFamily::Winterfest28.shared_release(), Some("28.01"));
        assert_eq!(MatchFamily::Season1.shared_release(), Some("1.8.1"));
        assert_eq!(MatchFamily::UnknownModern.shared_release(), None);
        assert_eq!(MatchFamily::Winterfest28.map(), MAP_28_01);
        assert_eq!(MatchFamily::Winterfest28.game_mode(), MODE_28_01);
        assert_eq!(MatchFamily::Season1.map(), MAP_1_8_1);
        assert_eq!(MatchFamily::Season1.game_mode(), MODE_1_8_1);
        assert_eq!(MatchFamily::Winterfest28.playlist(), PLAYLIST_DEFAULT_SOLO);
    }
}
