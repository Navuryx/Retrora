//! A local CA and leaf certificate for the OG server, and the TLS serving setup behind it.
//!
//! # Why this exists
//!
//! With the hostnames rewritten to `127.0.0.1:PORT`, the client gets as far as the TLS
//! handshake and then fails, which it reports as:
//!
//! ```text
//! error:140770FC:SSL routines:SSL23_GET_SERVER_HELLO:unknown protocol
//! Retry exhausted on https://127.0.0.1:8443
//! ```
//!
//! That error is what a TLS client sees when the other end answers in plain HTTP. The
//! client is built against OpenSSL and does not fall back to unencrypted, so the server
//! has to speak TLS on the same port.
//!
//! # Trust
//!
//! Chapter 2 (UE 4.25 libcurl / OpenSSL) will not treat a self-signed *leaf* as a trust
//! anchor even when that leaf is in the store. A proper CA (`CA:TRUE`) is written as
//! `og-ca.crt` for the helper to inject; the server presents a leaf signed by that CA
//! (`og-server.crt`). 1.8.1 is lenient and 28.01 turns peer verification off in the helper,
//! so both keep working with the same SANs.

use rcgen::{BasicConstraints, CertificateParams, DnType, IsCa, Issuer, KeyUsagePurpose, SanType};
use std::net::{IpAddr, Ipv4Addr};
use std::path::Path;

/// A generated leaf certificate, its key, and the CA that signed it.
pub struct Certificate {
    /// Leaf PEM presented by the TLS server.
    pub cert_pem: String,
    /// Leaf private key PEM.
    pub key_pem: String,
    /// CA PEM for trust injection (helper / OPENSSLDIR `cert.pem`).
    pub ca_pem: String,
}

impl Certificate {
    /// The CA certificate in PEM form, for appending to a CA bundle or a root store.
    pub fn write_ca_pem(&self) -> &str {
        &self.ca_pem
    }

    /// Reads certificates from `dir`, generating a CA and leaf if they are not there yet.
    ///
    /// Reused across restarts so the client does not have to re-trust a new certificate
    /// every time the server is started.
    pub fn load_or_create(dir: &Path, host: &str) -> Result<Certificate, String> {
        let cert_path = dir.join("og-server.crt");
        let key_path = dir.join("og-server.key");
        let ca_path = dir.join("og-ca.crt");

        if let (Ok(cert), Ok(key), Ok(ca)) = (
            std::fs::read_to_string(&cert_path),
            std::fs::read_to_string(&key_path),
            std::fs::read_to_string(&ca_path),
        ) {
            // A certificate made before the chat server existed does not name the chat domain, and
            // the game checks that name after its handshake. It is replaced rather than reused.
            // A pre-CA-split self-signed file (no separate og-ca.crt) is also replaced.
            if names_the_chat_domain(&cert) && is_rsa_sha256_cert(&cert) && is_rsa_sha256_cert(&ca) {
                return Ok(Certificate {
                    cert_pem: cert,
                    key_pem: key,
                    ca_pem: ca,
                });
            }
        }

        let cert = generate(host)?;
        std::fs::create_dir_all(dir).map_err(|e| format!("Couldn't create {}: {e}", dir.display()))?;
        std::fs::write(&cert_path, &cert.cert_pem).map_err(|e| format!("Couldn't write the certificate: {e}"))?;
        std::fs::write(&key_path, &cert.key_pem).map_err(|e| format!("Couldn't write the key: {e}"))?;
        std::fs::write(&ca_path, &cert.ca_pem).map_err(|e| format!("Couldn't write the CA: {e}"))?;
        // Short path the Chapter 2 helper patches into OpenSSL's baked `C:\Windows/cert.pem` slot.
        // Skip during unit tests so `cargo test` never overwrites the live CA bundle.
        #[cfg(not(test))]
        {
            let _ = std::fs::create_dir_all(r"C:\Retrora");
            let _ = std::fs::write(r"C:\Retrora\ca.pem", &cert.ca_pem);
            let _ = std::fs::create_dir_all(r"E:\Retrora");
            let _ = std::fs::write(r"E:\Retrora\ca.pem", &cert.ca_pem);
        }
        Ok(cert)
    }

    /// Dedicated ECDSA P-256 certificate pair for XMPP TLS 1.0 (`tls10.rs`), which only speaks
    /// `TLS_ECDHE_ECDSA_WITH_AES_{256,128}_CBC_SHA`. Leaves the RSA `og-server.*` pair untouched for
    /// modern Schannel / HTTPS clients (e.g. 28.01).
    pub fn load_or_create_xmpp_p256(dir: &Path, host: &str) -> Result<Certificate, String> {
        let cert_path = dir.join("xmpp-tls10.crt");
        let key_path = dir.join("xmpp-tls10.key");
        let ca_path = dir.join("xmpp-tls10-ca.crt");

        if let (Ok(cert), Ok(key), Ok(ca)) = (
            std::fs::read_to_string(&cert_path),
            std::fs::read_to_string(&key_path),
            std::fs::read_to_string(&ca_path),
        ) {
            if names_the_chat_domain(&cert) && ca.contains("BEGIN CERTIFICATE") && key.contains("BEGIN PRIVATE KEY") {
                return Ok(Certificate {
                    cert_pem: cert,
                    key_pem: key,
                    ca_pem: ca,
                });
            }
        }

        let cert = generate_p256(host)?;
        std::fs::create_dir_all(dir).map_err(|e| format!("Couldn't create {}: {e}", dir.display()))?;
        std::fs::write(&cert_path, &cert.cert_pem).map_err(|e| format!("Couldn't write the XMPP certificate: {e}"))?;
        std::fs::write(&key_path, &cert.key_pem).map_err(|e| format!("Couldn't write the XMPP key: {e}"))?;
        std::fs::write(&ca_path, &cert.ca_pem).map_err(|e| format!("Couldn't write the XMPP CA: {e}"))?;
        Ok(cert)
    }

    /// Roblox :8470 cert pair. Does not touch `og-server.*` / Fortnite.
    pub fn load_or_create_roblox(dir: &Path) -> Result<Certificate, String> {
        let cert_path = dir.join("rbx-server.crt");
        let key_path = dir.join("rbx-server.key");
        let ca_path = dir.join("rbx-ca.crt");

        if let (Ok(cert), Ok(key), Ok(ca)) = (
            std::fs::read_to_string(&cert_path),
            std::fs::read_to_string(&key_path),
            std::fs::read_to_string(&ca_path),
        ) {
            if names_the_roblox_host(&cert) && ca.contains("BEGIN CERTIFICATE") {
                return Ok(Certificate {
                    cert_pem: cert,
                    key_pem: key,
                    ca_pem: ca,
                });
            }
        }

        let cert = generate_roblox()?;
        std::fs::create_dir_all(dir).map_err(|e| format!("Couldn't create {}: {e}", dir.display()))?;
        std::fs::write(&cert_path, &cert.cert_pem).map_err(|e| format!("Couldn't write the certificate: {e}"))?;
        std::fs::write(&key_path, &cert.key_pem).map_err(|e| format!("Couldn't write the key: {e}"))?;
        std::fs::write(&ca_path, &cert.ca_pem).map_err(|e| format!("Couldn't write the CA: {e}"))?;
        Ok(cert)
    }
}

/// The names the OG / chat TLS leaf certificate answers to.
const CHAT_NAMES: &[&str] = &[
    "prod.ol.epicgames.com",
    "*.prod.ol.epicgames.com",
    "*.ol.epicgames.com",
    "*.on.epicgames.com",
    "*.ecosec.on.epicgames.com",
    "*.epicgames.com",
    "*.epicgames.dev",
    "*.epicgames.net",
    "*.ol.epicgames.net",
    "*.unrealengine.com",
    "*.ol.unrealengine.com",
    "*.fortnite.com",
];

/// Whether a PEM certificate already carries the chat domain: the name appears as plain text inside
/// the DER, where a DNS subject alternative name is stored.
fn names_the_chat_domain(pem: &str) -> bool {
    pem_der_contains(pem, b"prod.ol.epicgames.com")
}

fn names_the_roblox_host(pem: &str) -> bool {
    pem_der_contains(pem, b"rbx2016.roblox.com")
}

const RSA_ENCRYPTION_OID: &[u8] = &[0x06, 0x09, 0x2a, 0x86, 0x48, 0x86, 0xf7, 0x0d, 0x01, 0x01, 0x01];
const SHA256_WITH_RSA_OID: &[u8] = &[0x06, 0x09, 0x2a, 0x86, 0x48, 0x86, 0xf7, 0x0d, 0x01, 0x01, 0x0b];

fn is_rsa_sha256_cert(pem: &str) -> bool {
    pem_der_contains(pem, RSA_ENCRYPTION_OID) && pem_der_contains(pem, SHA256_WITH_RSA_OID)
}

fn pem_der_contains(pem: &str, needle: &[u8]) -> bool {
    use base64::Engine;
    let body: String = pem
        .lines()
        .skip_while(|l| !l.starts_with("-----BEGIN CERTIFICATE"))
        .skip(1)
        .take_while(|l| !l.starts_with("-----END"))
        .map(str::trim)
        .collect();
    let Ok(der) = base64::engine::general_purpose::STANDARD.decode(body) else {
        return false;
    };
    der.windows(needle.len()).any(|w| w == needle)
}

fn ca_params() -> Result<CertificateParams, String> {
    let mut params = CertificateParams::new(Vec::<String>::new())
        .map_err(|e| format!("Couldn't build the CA: {e}"))?;
    params.is_ca = IsCa::Ca(BasicConstraints::Unconstrained);
    params.key_usages = vec![KeyUsagePurpose::KeyCertSign, KeyUsagePurpose::CrlSign];
    params.distinguished_name.push(DnType::CommonName, "Retrora Local CA");
    params.distinguished_name.push(DnType::OrganizationName, "Retrora");
    params.not_before = rcgen::date_time_ymd(2024, 1, 1);
    params.not_after = rcgen::date_time_ymd(2034, 1, 1);
    Ok(params)
}

/// Builds the leaf certificate parameters for `host` (not a CA).
fn leaf_params_for(host: &str) -> Result<CertificateParams, String> {
    let mut params = CertificateParams::new(vec![host.to_string()])
        .map_err(|e| format!("Couldn't build the certificate: {e}"))?;

    if let Ok(ip) = host.parse::<IpAddr>() {
        params.subject_alt_names.push(SanType::IpAddress(ip));
    }

    for name in CHAT_NAMES {
        params.subject_alt_names.push(SanType::DnsName((*name).try_into().map_err(|e| format!("{e}"))?));
    }

    params.is_ca = IsCa::NoCa;
    params.key_usages = vec![
        KeyUsagePurpose::DigitalSignature,
        KeyUsagePurpose::KeyEncipherment,
    ];
    params.distinguished_name.push(DnType::CommonName, host);
    params.distinguished_name.push(DnType::OrganizationName, "Retrora");
    params.not_before = rcgen::date_time_ymd(2024, 1, 1);
    params.not_after = rcgen::date_time_ymd(2034, 1, 1);
    Ok(params)
}

/// Generates a local P-256 ECDSA CA and leaf certificate valid for `host` and the chat domains.
/// Used by XMPP TLS 1.0 (`tls10.rs`), which implements `TLS_ECDHE_ECDSA_WITH_AES_{256,128}_CBC_SHA`.
pub fn generate_p256(host: &str) -> Result<Certificate, String> {
    let ca_key = rcgen::KeyPair::generate().map_err(|e| format!("Couldn't generate a P-256 CA key: {e}"))?;
    let ca_params = ca_params()?;
    let ca_cert = ca_params
        .self_signed(&ca_key)
        .map_err(|e| format!("Couldn't self-sign the P-256 CA: {e}"))?;
    let issuer = Issuer::from_params(&ca_params, &ca_key);

    let leaf_key = rcgen::KeyPair::generate().map_err(|e| format!("Couldn't generate a P-256 key: {e}"))?;
    let params = leaf_params_for(host)?;
    let leaf_cert = params
        .signed_by(&leaf_key, &issuer)
        .map_err(|e| format!("Couldn't sign the P-256 leaf: {e}"))?;

    Ok(Certificate {
        cert_pem: leaf_cert.pem(),
        key_pem: leaf_key.serialize_pem(),
        ca_pem: ca_cert.pem(),
    })
}

/// Generates a local CA and a leaf certificate valid for `host`.
pub fn generate(host: &str) -> Result<Certificate, String> {
    generate_with_extra_dns(host, &[])
}

/// Hostnames RCC / the 2016 player use when BaseUrl points at Retrora.
pub const ROBLOX_DNS_NAMES: &[&str] = &[
    "rbx2016.roblox.com",
    "rbx2016.a.localtest.me",
    "rbx2016.localtest.me",
];

/// Separate CA+leaf for the Roblox plain/TLS listener on :8470.
///
/// Kept apart from `og-server.*` so Fortnite SANs and thumbprints stay stable. Files:
/// `rbx-server.crt`, `rbx-server.key`, `rbx-ca.crt`.
pub fn generate_roblox() -> Result<Certificate, String> {
    generate_with_extra_dns("rbx2016.roblox.com", ROBLOX_DNS_NAMES)
}

fn generate_rsa_keypair() -> Result<rcgen::KeyPair, String> {
    use rsa::pkcs8::EncodePrivateKey;
    let mut rng = p256::elliptic_curve::rand_core::OsRng;
    let private_key = rsa::RsaPrivateKey::new(&mut rng, 2048)
        .map_err(|e| format!("Couldn't generate an RSA key: {e}"))?;
    let der = private_key
        .to_pkcs8_der()
        .map_err(|e| format!("Couldn't encode RSA key: {e}"))?;
    let pkcs8 = rustls_pki_types::PrivatePkcs8KeyDer::from(der.as_bytes().to_vec());
    rcgen::KeyPair::from_der_and_sign_algo(&pkcs8.into(), &rcgen::PKCS_RSA_SHA256)
        .map_err(|e| format!("Couldn't import RSA key into rcgen: {e}"))
}

fn generate_with_extra_dns(host: &str, extra_dns: &[&str]) -> Result<Certificate, String> {
    let ca_key = generate_rsa_keypair().map_err(|e| format!("Couldn't generate a CA key: {e}"))?;
    let ca_params = ca_params()?;
    let ca_cert = ca_params
        .self_signed(&ca_key)
        .map_err(|e| format!("Couldn't self-sign the CA: {e}"))?;
    let issuer = Issuer::from_params(&ca_params, &ca_key);

    let leaf_key = generate_rsa_keypair().map_err(|e| format!("Couldn't generate a key: {e}"))?;
    let mut params = leaf_params_for(host)?;
    for name in extra_dns {
        if name.eq_ignore_ascii_case(host) {
            continue;
        }
        params
            .subject_alt_names
            .push(SanType::DnsName((*name).try_into().map_err(|e| format!("{e}"))?));
    }
    if !extra_dns.is_empty() {
        params
            .subject_alt_names
            .push(SanType::IpAddress(IpAddr::V4(Ipv4Addr::LOCALHOST)));
    }
    let leaf_cert = params
        .signed_by(&leaf_key, &issuer)
        .map_err(|e| format!("Couldn't sign the leaf: {e}"))?;

    Ok(Certificate {
        cert_pem: leaf_cert.pem(),
        key_pem: leaf_key.serialize_pem(),
        ca_pem: ca_cert.pem(),
    })
}

/// The address most OG installs are redirected to, for convenience.
pub fn default_host() -> String {
    Ipv4Addr::LOCALHOST.to_string()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    fn tempdir(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("retrora-tls-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn generates_a_certificate_pem_pair() {
        let cert = generate("127.0.0.1").unwrap();
        assert!(cert.cert_pem.contains("BEGIN CERTIFICATE"), "not a PEM certificate");
        assert!(cert.ca_pem.contains("BEGIN CERTIFICATE"), "not a PEM CA");
        assert!(
            cert.key_pem.contains("PRIVATE KEY"),
            "not a PEM key: {}",
            &cert.key_pem.chars().take(40).collect::<String>()
        );
        assert_ne!(cert.cert_pem, cert.ca_pem, "leaf and CA must differ");
    }

    #[test]
    fn the_ca_is_an_anchor_and_the_leaf_is_not() {
        let ca = ca_params().unwrap();
        assert!(matches!(ca.is_ca, IsCa::Ca(_)));
        assert!(ca.key_usages.contains(&KeyUsagePurpose::KeyCertSign));
        let leaf = leaf_params_for("127.0.0.1").unwrap();
        assert!(matches!(leaf.is_ca, IsCa::NoCa));
        assert!(!leaf.key_usages.contains(&KeyUsagePurpose::KeyCertSign));
    }

    #[test]
    fn includes_the_loopback_address_as_an_ip_san() {
        let params = leaf_params_for("127.0.0.1").unwrap();
        assert!(
            params
                .subject_alt_names
                .iter()
                .any(|san| matches!(san, SanType::IpAddress(ip) if *ip == IpAddr::V4(Ipv4Addr::LOCALHOST))),
            "127.0.0.1 should be an IP SAN, got {:?}",
            params.subject_alt_names
        );
    }

    #[test]
    fn a_hostname_is_kept_as_a_name_san() {
        let params = leaf_params_for("localhost").unwrap();
        assert!(
            params
                .subject_alt_names
                .iter()
                .any(|san| matches!(san, SanType::DnsName(n) if n == "localhost")),
            "localhost should be a DNS SAN, got {:?}",
            params.subject_alt_names
        );
    }

    #[test]
    fn load_or_create_reuses_the_certificate_on_a_second_call() {
        let dir = tempdir("reuse");
        let first = Certificate::load_or_create(&dir, "127.0.0.1").unwrap();
        let second = Certificate::load_or_create(&dir, "127.0.0.1").unwrap();
        assert_eq!(first.cert_pem, second.cert_pem);
        assert_eq!(first.ca_pem, second.ca_pem);
        assert!(dir.join("og-server.crt").exists());
        assert!(dir.join("og-server.key").exists());
        assert!(dir.join("og-ca.crt").exists());
    }

    #[test]
    fn a_different_address_gets_its_own_certificate() {
        let dir = tempdir("addr");
        let first = Certificate::load_or_create(&dir, "127.0.0.1").unwrap();
        std::fs::remove_file(dir.join("og-server.crt")).unwrap();
        std::fs::remove_file(dir.join("og-ca.crt")).unwrap();
        let second = Certificate::load_or_create(&dir, "127.0.0.1").unwrap();
        assert_ne!(first.cert_pem, second.cert_pem);
    }

    #[test]
    fn the_ca_pem_is_the_ca_not_the_leaf() {
        let cert = generate("127.0.0.1").unwrap();
        assert_eq!(cert.write_ca_pem(), cert.ca_pem);
        assert_ne!(cert.write_ca_pem(), cert.cert_pem);
    }

    #[test]
    fn the_certificate_names_the_chat_domain_and_an_old_one_is_replaced() {
        let fresh = generate("127.0.0.1").unwrap();
        assert!(names_the_chat_domain(&fresh.cert_pem));
        assert!(!names_the_chat_domain(
            "-----BEGIN CERTIFICATE-----
AAAA
-----END CERTIFICATE-----
"
        ));
        let dir = tempdir("chat-names");
        let old = rcgen::KeyPair::generate().unwrap();
        let old_cert = CertificateParams::new(vec!["127.0.0.1".to_string()])
            .unwrap()
            .self_signed(&old)
            .unwrap();
        std::fs::write(dir.join("og-server.crt"), old_cert.pem()).unwrap();
        std::fs::write(dir.join("og-server.key"), old.serialize_pem()).unwrap();
        let loaded = Certificate::load_or_create(&dir, "127.0.0.1").unwrap();
        assert!(names_the_chat_domain(&loaded.cert_pem), "the old certificate was reused");
        assert!(dir.join("og-ca.crt").is_file());
        let again = Certificate::load_or_create(&dir, "127.0.0.1").unwrap();
        assert_eq!(again.cert_pem, loaded.cert_pem);
    }

    #[test]
    fn roblox_leaf_names_rbx2016_and_stays_off_og_files() {
        let dir = tempdir("rbx");
        let first = Certificate::load_or_create_roblox(&dir).unwrap();
        assert!(names_the_roblox_host(&first.cert_pem));
        assert!(dir.join("rbx-server.crt").is_file());
        assert!(dir.join("rbx-ca.crt").is_file());
        assert!(!dir.join("og-server.crt").exists());
        let second = Certificate::load_or_create_roblox(&dir).unwrap();
        assert_eq!(first.cert_pem, second.cert_pem);
        assert_eq!(first.ca_pem, second.ca_pem);
    }

    #[test]
    fn generates_rsa_sha256_ca_and_leaf_certificates() {
        let cert = generate("127.0.0.1").unwrap();
        assert!(is_rsa_sha256_cert(&cert.ca_pem));
        assert!(is_rsa_sha256_cert(&cert.cert_pem));
    }

    #[test]
    fn replaces_existing_non_rsa_certificates_on_disk() {
        let dir = tempdir("non-rsa-replace");
        let ecdsa_ca_key = rcgen::KeyPair::generate().unwrap();
        let ecdsa_ca_params = ca_params().unwrap();
        let ecdsa_ca = ecdsa_ca_params.self_signed(&ecdsa_ca_key).unwrap();
        let ecdsa_issuer = Issuer::from_params(&ecdsa_ca_params, &ecdsa_ca_key);
        let ecdsa_leaf_key = rcgen::KeyPair::generate().unwrap();
        let ecdsa_leaf = leaf_params_for("127.0.0.1")
            .unwrap()
            .signed_by(&ecdsa_leaf_key, &ecdsa_issuer)
            .unwrap();

        let old_ca_pem = ecdsa_ca.pem();
        let old_leaf_pem = ecdsa_leaf.pem();
        assert!(!is_rsa_sha256_cert(&old_ca_pem));
        assert!(!is_rsa_sha256_cert(&old_leaf_pem));
        assert!(names_the_chat_domain(&old_leaf_pem));

        std::fs::write(dir.join("og-ca.crt"), &old_ca_pem).unwrap();
        std::fs::write(dir.join("og-server.crt"), &old_leaf_pem).unwrap();
        std::fs::write(dir.join("og-server.key"), ecdsa_leaf_key.serialize_pem()).unwrap();

        let loaded = Certificate::load_or_create(&dir, "127.0.0.1").unwrap();
        assert_ne!(loaded.ca_pem, old_ca_pem);
        assert_ne!(loaded.cert_pem, old_leaf_pem);
        assert!(is_rsa_sha256_cert(&loaded.ca_pem));
        assert!(is_rsa_sha256_cert(&loaded.cert_pem));
        assert!(names_the_chat_domain(&loaded.cert_pem));
    }
}
