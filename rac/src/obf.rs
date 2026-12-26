//! Lightweight compile-time XOR obfuscation helpers for Retrora Anti-Cheat (RAC).
//!
//! Raises the cost of casual `strings` / static inspection against `RetroraAntiCheat.exe`.
//! Not a substitute for server-side validation or signed kernel attestation.

pub const fn xor_byte(b: u8, key: u8, index: usize) -> u8 {
    b ^ key.wrapping_add((index as u8).wrapping_mul(31))
}

/// Decodes a rolling-XOR byte slice produced with [`xor_byte`].
pub fn decode_xor(encoded: &[u8], key: u8) -> String {
    let bytes: Vec<u8> = encoded
        .iter()
        .enumerate()
        .map(|(i, &b)| xor_byte(b, key, i))
        .collect();
    String::from_utf8(bytes).unwrap_or_default()
}

/// Compares a lowercase ASCII string against a rolling-XOR encoded literal without keeping the
/// literal in plaintext inside `.rdata`.
#[allow(dead_code)]
pub fn eq_xor_ascii_lower(candidate_lower: &str, encoded: &[u8], key: u8) -> bool {
    if candidate_lower.len() != encoded.len() {
        return false;
    }
    candidate_lower
        .bytes()
        .enumerate()
        .all(|(i, b)| b == xor_byte(encoded[i], key, i))
}

/// Encodes a fixed ASCII literal at compile time with a per-string rolling XOR key.
#[macro_export]
macro_rules! obf_bytes {
    ($lit:expr, $key:expr) => {{
        const RAW: &[u8] = $lit;
        const LEN: usize = RAW.len();
        const ENC: [u8; LEN] = {
            let mut out = [0u8; LEN];
            let mut i = 0;
            while i < LEN {
                out[i] = $crate::obf::xor_byte(RAW[i], $key, i);
                i += 1;
            }
            out
        };
        ENC
    }};
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rolling_xor_round_trips_and_hides_plaintext() {
        const ENC: [u8; 9] = obf_bytes!(b"ntdll.dll", 0x5A);
        assert_ne!(&ENC[..], b"ntdll.dll");
        assert_eq!(decode_xor(&ENC, 0x5A), "ntdll.dll");
        assert!(eq_xor_ascii_lower("ntdll.dll", &ENC, 0x5A));
        assert!(!eq_xor_ascii_lower("other.dll", &ENC, 0x5A));
        assert!(!eq_xor_ascii_lower("ntdll.dlx", &ENC, 0x5A));
    }
}
