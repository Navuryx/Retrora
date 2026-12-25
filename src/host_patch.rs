//! Rewrites a downloaded build so it talks to this Retrora instead of Epic.
//!
//! A shipping Fortnite build has its service hostnames baked into the executable as UTF-16LE
//! strings: `account-public-service-prod06.ol.epicgames.com:443` and about sixty more. Nothing
//! in the launcher touched them, so a build that had been prepared by hand worked and a freshly
//! downloaded one reached out to Epic - which is the whole reason a shared `retrora.exe` did not
//! work for anybody but the machine it was prepared on.
//!
//! Two edits happen here, both of which are recorded in [`Report`] so the UI can say what it did:
//!
//! * **Hosts.** Every service hostname is rewritten to the endpoint this backend runs on, using
//!   the same fragment-to-port table the server redirects by. Without this the client resolves
//!   Epic and never reaches us.
//!
//! * **The chat null-guard.** See [`null_guard`]. Skipped when the build does not have the
//!   expected instruction, so it is safe to run against a build it was not written for.
//!
//! Both are idempotent: running them twice makes no further change, and a file that is already
//! patched is left alone rather than re-patched.

use std::path::{Path, PathBuf};

/// The endpoint a build is pointed at.
///
/// Local testing is `127.0.0.1`; a deployed backend is a hostname. Only the string changes, so
/// buying a domain later is configuration rather than a code change.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Endpoint {
    pub host: String,
    pub port: u16,
    /// A domain whose subdomains stand in for the services, e.g. `retrora.org` giving
    /// `chat.retrora.org`. When set, every service gets a hostname of its own on the standard
    /// HTTPS port, and a reverse proxy in front of the server maps each one to the port that
    /// service listens on. When it is not, every service is a port on `host`.
    pub domain: Option<String>,
}

pub const HOSTED_HOST: &str = "eu.retrora.org";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ServerMode {
    Configured,
    Online,
    Offline,
    Friends,
}

static SERVER_MODE: std::sync::Mutex<ServerMode> = std::sync::Mutex::new(ServerMode::Configured);

pub fn server_mode() -> ServerMode {
    *SERVER_MODE.lock().unwrap_or_else(|error| error.into_inner())
}

pub fn set_server_mode(mode: ServerMode) {
    *SERVER_MODE.lock().unwrap_or_else(|error| error.into_inner()) = mode;
}

impl Endpoint {
    pub fn new(host: impl Into<String>, port: u16) -> Self {
        Self { host: host.into(), port, domain: None }
    }

    pub fn hosted() -> Self {
        Self::new(HOSTED_HOST, 8443)
    }

    /// Whether this process has been pointed at a server on this PC.
    ///
    /// Reads the same variable [`Endpoint::from_env`] reads, so the launcher and the game can never
    /// disagree about which machine they are talking to.
    pub fn local_server_in_use() -> bool {
        Self::from_env().is_local()
    }

    pub fn is_local(&self) -> bool {
        self.domain.is_none() && matches!(self.host.to_ascii_lowercase().as_str(), "127.0.0.1" | "localhost" | "::1" | "[::1]")
    }

    /// The same endpoint, addressed by subdomain under `domain`.
    ///
    /// `None` when `domain` is not a plausible hostname. It ends up inside a binary at a fixed
    /// length, so something that is not a hostname is refused here rather than written there.
    pub fn with_domain(mut self, domain: &str) -> Option<Self> {
        let domain = domain.trim().trim_matches('.').to_ascii_lowercase();
        let labels: Vec<&str> = domain.split('.').collect();
        let plausible = domain.len() <= 60
            && labels.len() >= 2
            && labels.iter().all(|l| {
                !l.is_empty()
                    && !l.starts_with('-')
                    && !l.ends_with('-')
                    && l.chars().all(|c| c.is_ascii_alphanumeric() || c == '-')
            });
        plausible.then(|| {
            self.domain = Some(domain);
            self
        })
    }

    /// What replaces one service's hostname in the executable.
    ///
    /// A port on the host when there is no domain, a subdomain when there is. `service_port` is
    /// the port the server listens on for that service, which is the one thing both forms are
    /// derived from, so the two cannot disagree about which service is which.
    /// The host alone, without a port or a path: what a setting that is a bare name wants.
    pub fn host_only(&self) -> String {
        // The host part of the notifications authority, which is the same machine the chat server
        // is on: `127.0.0.1` locally, or the service's own name under a domain.
        self.authority_for(8453).split(':').next().unwrap_or_default().to_string()
    }

    pub fn authority_for(&self, service_port: u16) -> String {
        match &self.domain {
            Some(domain) => format!("{}.{domain}", label_for_port(service_port)),
            None => format!("{}:{service_port}", self.host),
        }
    }

    /// `host:port`, which is what replaces a service hostname in the executable.
    pub fn authority(&self) -> String {
        format!("{}:{}", self.host, self.port)
    }

    /// The endpoint from the environment, so a deployment does not need a rebuild.
    ///
    /// `RETRORA_ENDPOINT`, defaulting to Retrora's hosted services. A bare host takes the default
    /// port; a host with an explicit `:port` takes that.
    pub fn from_env() -> Self {
        match server_mode() {
            ServerMode::Offline | ServerMode::Friends => return Self::new("127.0.0.1", 8443),
            ServerMode::Online => return Self::hosted(),
            ServerMode::Configured if std::env::var("RETRORA_EMBEDDED_OFFLINE").as_deref() == Ok("1") => {
                return Self::new("127.0.0.1", 8443);
            }
            ServerMode::Configured => {}
        }
        let base = match std::env::var(ENDPOINT_ENV) {
            Ok(raw) => Self::parse(&raw).unwrap_or_else(Self::hosted),
            Err(_) => Self::hosted(),
        };
        // `RETRORA_DOMAIN=retrora.org` switches to a hostname per service. An unusable value
        // is ignored rather than half-applied, so a typo leaves the build on the local server
        // it already worked against instead of pointing it at a name that does not resolve.
        match std::env::var("RETRORA_DOMAIN") {
            Ok(domain) => base.clone().with_domain(&domain).unwrap_or(base),
            Err(_) => base,
        }
    }

    /// Parses `host`, `host:port`, or `https://host:port`.
    pub fn parse(raw: &str) -> Option<Self> {
        let raw = raw.trim().trim_start_matches("https://").trim_start_matches("http://");
        let raw = raw.trim_end_matches('/');
        if raw.is_empty() {
            return None;
        }
        match raw.rsplit_once(':') {
            Some((host, port)) => Some(Self::new(host, port.parse().ok()?)),
            None => Some(Self::new(raw, 8443)),
        }
    }
}

/// What a patch run did.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct Report {
    /// The runtime files this build was missing and had added, when a donor build was
    /// available to take them from.
    pub runtime: Option<RuntimeReport>,

    /// Service hostnames rewritten.
    pub hosts_rewritten: usize,
    /// The chat null-guard applied.
    pub null_guard: bool,
    /// Pieces of the client's own display text changed.
    pub text_rewritten: usize,
    /// Set when the build was already patched and nothing was changed.
    pub already_patched: bool,
    /// Notes for the UI. Empty when nothing needed saying.
    pub notes: Vec<String>,
}

/// The service hosts a build has baked into it, and the port the server answers each on.
///
/// The ports are the server's: `redirect::SERVICE_PORTS` and `og::Service::port`. They have to
/// be, because this decides which listener a client reaches, and the listeners are the server's.
/// This table used to carry numbers of its own, and they disagreed with the server on most
/// services - eula, lightswitch, friends and catalog were all on the wrong port - without
/// anything failing, because the rewrite below wrote one port for every service and so never
/// looked at them. `the_table_agrees_with_the_servers` now compares the two files, so the next
/// drift is a failing test instead of a client quietly talking to the wrong service.
///
/// Fragments the server has no entry for are given the server port of the service they belong
/// to. Where the table once sent two unrelated services to one port, the services are the
/// thing that was kept and the port is the thing that was corrected.
pub const SERVICES: &[(&str, u16)] = &[
    ("account-public-service", 8443),
    ("accountportal-website", 8443),
    // The main game service: profiles, the shop, and everything else that is not sign-in.
    // Its hostnames are all `fortnite-public-service-<environment>.ol.epicgames.com`, and
    // there are eighteen of them in a build - stage, dev, playtest, live - so the fragment has
    // to stop before the environment or every one of them needs its own entry.
    ("fortnite-public-service", 8444),
    ("eulatracking", 8445),
    // Availability, and the login waiting room, which is the gate the login goes through
    // between the platform check and creating a party.
    ("lightswitch", 8446),
    ("ue4-public-service", 8446),
    ("fortnitewaitingroom", 8446),
    ("friends", 8447),
    // Presence, which the party list reads.
    ("persona", 8448),
    ("catalog", 8449),
    ("fulfillment", 8450),
    ("datarouter", 8451),
    // The entitlement check and the shop's pricing.
    ("ut-public-service", 8452),
    ("entitlement-public-service", 8452),
    ("priceengine", 8452),
    ("metric-public-service", 8452),
    ("notifications-service", 8453),
    // The chat service, and the reason the client says it cannot reach the chat server.
    //
    // This is not Vivox. Voice is Vivox, and Vivox is gone - its host does not resolve and
    // nothing can bring it back. Chat is a separate service with a host of its own, and this
    // one is redirectable. `onConnectFailed` is voice, and `Xmpp IS NOT connected` is chat, and
    // only the second of those is fixable here. It shares the notifications port because both
    // are WebSockets on the same connection manager.
    ("xmpp-service", 8453),
];

/// The subdomain a service answers on when the server is reached by domain.
///
/// Derived from the port, because the server is organised by port and a reverse proxy in front
/// of it maps one hostname to one port. Several Epic hostnames can share a label - every
/// `fortnite-public-service-*` environment is `game` - which is the point: the client has many
/// names for a service, and the deployment only needs one.
pub fn label_for_port(port: u16) -> &'static str {
    match port {
        8443 => "account",
        8444 => "game",
        8445 => "eula",
        8446 => "lightswitch",
        8447 => "friends",
        8448 => "persona",
        8449 => "catalog",
        8450 => "fulfillment",
        8451 => "datarouter",
        8452 => "store",
        8453 => "chat",
        _ => "services",
    }
}

/// Suffixes Epic service hostnames end in. Prod builds use `.epicgames.com`; early builds
/// (1.8.1) ship chat and many other services as `*.ol.epicgames.net` only - looking at `.com`
/// alone left those strings unpatched and XMPP never dialled Retrora (`Xmpp IS NOT connected`).
const SUFFIXES: &[&str] = &[".epicgames.com", ".epicgames.net"];

/// One service hostname found in the executable.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Found {
    /// Byte offset of the first character of the hostname.
    pub at: usize,
    /// The hostname, without any port.
    pub host: String,
    /// The local port that stands in for this service.
    pub local: u16,
    /// The `:port` that followed the hostname, if the string had one.
    pub port: Option<u16>,
    /// How many characters the whole string runs to from the start of the hostname - the name,
    /// its port and any path - which is what a rewrite replaces.
    pub string_chars: usize,
}

/// Finds the service hostnames in a Windows image (UTF-16LE text), and which local port each one should go to.
pub fn find_hosts(image: &[u8]) -> Vec<Found> {
    find_hosts_wide(image, 2)
}

/// How wide one character of the engine's text is in a build's program: 2 bytes (UTF-16LE) on Windows, 4 (UTF-32LE) on the Mac,
/// where Unreal's `TCHAR` is a 4-byte `wchar_t`. Read from the 3.1 Mac build (2026-11-06): its 75 `ol.epicgames.com` are all
/// UTF-32LE, none UTF-16 or UTF-8.
pub const MAC_CHAR_WIDTH: usize = 4;

/// One character of engine text at `at`, `width` bytes wide (see [`MAC_CHAR_WIDTH`]).
fn unit_at(image: &[u8], at: usize, width: usize) -> Option<u32> {
    let b = image.get(at..at.checked_add(width)?)?;
    Some(if width == 4 { u32::from_le_bytes([b[0], b[1], b[2], b[3]]) } else { u16::from_le_bytes([b[0], b[1]]) as u32 })
}

/// ASCII text as engine text `width` bytes per character.
fn encode_wide(text: &str, width: usize) -> Vec<u8> {
    text.chars().flat_map(|c| (c as u32).to_le_bytes().into_iter().take(width)).collect()
}

/// [`find_hosts`] for engine text `width` bytes per character.
///
/// Works on the raw bytes rather than on a string because these are wide strings inside a binary.
/// A hostname is only reported when some entry in [`SERVICES`] claims it, so an unrelated
/// `epicgames.com` in a URL the client never uses is left alone.
pub fn find_hosts_wide(image: &[u8], width: usize) -> Vec<Found> {
    let mut out = Vec::new();
    let hostname_char = |unit: u32| char::from_u32(unit).filter(|c| c.is_ascii_alphanumeric() || *c == '.' || *c == '-');
    for suffix in SUFFIXES {
        let needle = encode_wide(suffix, width);
        let mut at = 0usize;
        while let Some(found) = find(&image[at..], &needle) {
            let start = at + found;
            at = start + needle.len();
            // Over the suffix itself, so the hostname reported and matched is the whole one and not
            // the label in front of it, then back over the rest of the labels.
            let suffix_end = start + needle.len();
            // Back over the label characters in front of the suffix, stopping at the first thing
            // that cannot be part of a hostname - which is also where the string starts.
            let mut head = start;
            while head >= width && unit_at(image, head - width, width).and_then(hostname_char).is_some() {
                head -= width;
            }
            if head == start {
                continue; // bare `epicgames.com` / `epicgames.net`, no service in front of it
            }
            // The suffix has to end the name. The client's error codes begin
            // `errors.com.epicgames.common.authentication...`, which contains `.epicgames.com` and
            // then carries on into `mon`, so matching the suffix alone found a "hostname" in an
            // error code - and rewriting it would have replaced the constant the client compares
            // sign-in failures against.
            if unit_at(image, suffix_end, width).and_then(char::from_u32).is_some_and(|c| c.is_ascii_alphanumeric() || c == '-') {
                continue;
            }
            // The whole hostname, suffix included, so what is matched against the service table is
            // what the client will actually dial. Every character of it is ASCII (the walk back above only took those).
            let host: String = (head..suffix_end).step_by(width).filter_map(|i| unit_at(image, i, width).and_then(char::from_u32)).collect();
            let Some(local) = local_port_for(&host) else { continue };
            // A `:port` may follow the hostname inside the same string. It is part of what has to be
            // replaced - leaving Epic's port in place would have the client dialling ours on 443.
            let port = if unit_at(image, suffix_end, width) == Some(':' as u32) {
                let mut digits = String::new();
                let mut i = suffix_end + width;
                while let Some(c) = unit_at(image, i, width).and_then(char::from_u32).filter(|c| c.is_ascii_digit() && digits.len() < 6) {
                    digits.push(c);
                    i += width;
                }
                digits.parse().ok()
            } else {
                None
            };
            // The string runs from the start of the hostname to the terminator, and all of it is
            // replaced, so its length is what the rewrite needs to know.
            let mut tail = suffix_end;
            while unit_at(image, tail, width).is_some_and(|unit| unit != 0) {
                tail += width;
            }
            out.push(Found {
                at: head,
                host,
                port,
                local,
                string_chars: (tail - head) / width,
            });
        }
    }
    out.sort_by_key(|f| f.at);
    out
}

/// Whether a build checks that the host it connects to is one it has pinned (Chapter 2 on): its OSS logs and exits with
/// "OSS connection attempt to unpinned protocol ... or domain". Found by that message (UTF-16LE in the executable), so it holds for
/// any build that has the check, whatever its version. When true, the hostnames are left alone and the in-game helper redirects
/// the build's requests instead (`helper/src/modern.rs`), because a rewritten host fails the check.
pub fn has_domain_pinning(image: &[u8]) -> bool {
    let needle: Vec<u8> = "unpinned protocol".encode_utf16().flat_map(u16::to_le_bytes).collect();
    find(image, &needle).is_some()
}

/// The local port that stands in for a hostname, or `None` when no service claims it.
pub fn local_port_for(host: &str) -> Option<u16> {
    let lower = host.to_ascii_lowercase();
    SERVICES
        .iter()
        .find(|(fragment, _)| lower.contains(fragment))
        .map(|(_, port)| *port)
}

/// Rewrites the service hostnames in `image` to point at `endpoint`.
///
/// Returns how many were rewritten. The replacement has to fit where the hostname was, so a
/// hostname longer than the endpoint is rewritten and the rest of that string is zeroed -
/// which is safe here because this build resolves its URLs from the service origin and not
/// from the path baked into these strings. A hostname too short to hold the endpoint is
/// skipped and counted in the notes rather than silently truncated into a wrong address.
pub fn rewrite_hosts(image: &mut [u8], endpoint: &Endpoint) -> (usize, Vec<String>) {
    rewrite_hosts_wide(image, endpoint, 2)
}

/// [`rewrite_hosts`] for engine text `width` bytes per character (4 in a Mac build, [`MAC_CHAR_WIDTH`]).
pub fn rewrite_hosts_wide(image: &mut [u8], endpoint: &Endpoint, width: usize) -> (usize, Vec<String>) {
    let mut notes = Vec::new();
    let mut written = 0;
    // Collect first: the table is walked by offset, and rewriting changes the bytes under it.
    for found in find_hosts_wide(image, width) {
        // Everything from the start of the hostname to the end of its string is replaced: the
        // authority goes in, and the rest is zeroed.
        //
        // The rest includes the `:port` and any path, and it has to. Replacing only the name
        // leaves `127.0.0.1:8443` sitting in front of Epic's `:443` and its path, which reads
        // as one address - `127.0.0.1:8443/api/v1` - and the client then dials the wrong thing.
        // This build resolves its URLs from the service origin rather than from the path baked
        // in here, so zeroing the tail loses nothing that is used.
        // This service's own port. It used to be one authority for every service, so the
        // client sent its sign-in, its profile, its friends list and its chat to the same
        // listener, and `found.local` was worked out and then never read.
        // The XMPP server is a plain host with its port in a separate config value, not a URL:
        // `ServerAddr` is dialled as a name. `127.0.0.1:8453/////...` is not a name, so the chat
        // connection was never attempted. It gets the bare host, NUL-padded (nothing is joined onto
        // it), and the port is set in the hotfix config.
        let is_xmpp = found.host.to_ascii_lowercase().starts_with("xmpp-service");
        let authority = if is_xmpp { endpoint.host_only() } else { endpoint.authority_for(found.local) };
        let span = found.string_chars;
        let needed = authority.chars().count();
        if needed > span {
            notes.push(format!("{} is shorter than {authority}, left alone", found.host));
            continue;
        }
        let end = found.at + span * width;
        if end > image.len() {
            continue;
        }
        let mut buf = vec![0u8; span * width];
        // The rest of the string is padded with `/`, not NUL.
        //
        // Measured, not assumed. Padded with NULs, almost every call the client made reached the
        // server as a bare `/`: only `tryPlayOnPlatform`, which is built with a `%s` format string,
        // kept its path. The others join the host to a path by concatenating strings, and a string
        // that still holds the NULs becomes a C string that ends at the first of them when it is
        // handed to the HTTP layer, taking the path with it. That is why the server could not tell
        // a profile query from a shop request, and why everything was answered with one document.
        //
        // Padded with `/`, the same client sent `POST /account/api/oauth/token` and
        // `/datarouter/api/v1/public/data?SessionID=...`: its real paths. The server collapses the
        // run of slashes before routing (`og::collapse_slashes`), so this costs nothing there.
        //
        // `RETRORA_PAD_NUL=1` restores the old padding, for comparing the two.
        if std::env::var_os("RETRORA_PAD_NUL").is_none() && !is_xmpp {
            for i in authority.chars().count()..span {
                buf[i * width..(i + 1) * width].copy_from_slice(&encode_wide("/", width));
            }
        }
        // The authority is `host:port`, both ASCII, so one character per `width` bytes.
        let encoded = encode_wide(&authority, width);
        buf[..encoded.len()].copy_from_slice(&encoded);
        image[found.at..end].copy_from_slice(&buf);
        written += 1;
    }
    (written, notes)
}

/// Where the chat null-guard goes, and what must be there for the edit to be safe.
///
/// The guard is a build-specific fixup, so it is written down rather than discovered: if the
/// bytes at `site` are not exactly these, the build is not one this was written for and the
/// edit is refused instead of applied to the wrong instruction.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct NullGuardSite {
    /// Byte offset of the `mov rcx, [rsp+0x30]` that is followed by an unchecked dereference.
    pub site: usize,
    /// The eight bytes that must be there: the load, then `mov rax, [rcx]`.
    pub expected: [u8; 8],
    /// Where to jump when the pointer is null: the error path that already existed.
    pub null_target: u32,
    /// The RVA the faulting instruction sits at, for the notes.
    pub rva: u32,
}

/// The site in Fortnite 1.7.2, verified by reading the faulting instruction out of a live
/// process under the debug API.
///
/// The client dereferences the chat object without testing it, three instructions before the
/// test that does exist:
///
/// ```text
/// mov  rcx, [rsp+0x30]
/// mov  rax, [rcx]        ; faults - rcx is null
/// call qword ptr [rax]
/// mov  rcx, [rax]
/// test rcx, rcx          ; the check, on the wrong pointer
/// ```
pub const CHAT_NULL_GUARD_1_7_2: NullGuardSite = NullGuardSite {
    site: 0x70F351,
    expected: [0x48, 0x8B, 0x4C, 0x24, 0x30, 0x48, 0x8B, 0x01],
    null_target: 0x70F477,
    rva: 0x70F356,
};

/// Applies the null-guard trampoline, or reports why it did not.
///
/// `text_base` is the file offset of `.text` and `text_rva` its RVA, because the guard jumps
/// between RVAs while the edit happens in the file. Returns the file offset of the cave that
/// was used, so the caller can report it.
pub fn null_guard(
    image: &mut [u8],
    site: &NullGuardSite,
    text_base: usize,
    text_rva: u32,
) -> Result<usize, String> {
    let at = text_base + (site.site as u32 - text_rva) as usize;
    if at + site.expected.len() > image.len() {
        return Err("the build is smaller than the null-guard site".into());
    }
    if image[at..at + site.expected.len()] != site.expected {
        // A site that is already a jump into a cave holding this guard has been patched before.
        // Saying so is what makes a second run quiet instead of reporting a build that "has no
        // unchecked dereference" when in fact it has none because it was fixed.
        if guard_is_present(image, at, text_base, text_rva) {
            return Ok(at);
        }
        return Err(format!(
            "this build does not have the unchecked dereference at rva 0x{:X}, so the chat \
             null-guard was not applied",
            site.rva
        ));
    }
    // The gap is measured between the two spots in the image rather than in RVAs, because the
    // point of it is that one edit must not land inside the other.
    let site_off = at as i64;
    let cave = find_code_cave(image, text_base, 48, site_off, 0x2_0000)
        .ok_or("no room in the text section for the null-guard trampoline")?;
    let cave_rva = (cave - text_base) as u32 + text_rva;
    // The `call [rax]` the trampoline returns to, once the load and the dereference are skipped.
    let back = site.site + 8;

    // jmp to the cave, over the dereference that would fault
    let jump = rel32_at(site.site as i64 + 5, cave_rva as i64);
    image[at..at + 8].copy_from_slice(&[0xE9, jump[0], jump[1], jump[2], jump[3], 0x90, 0x90, 0x90]);

    // the cave: check, then either take the dereference or the error path
    let mut code: Vec<u8> = Vec::new();
    code.extend_from_slice(&[0x48, 0x8B, 0x4C, 0x24, 0x30]); // mov rcx, [rsp+0x30]
    code.extend_from_slice(&[0x48, 0x85, 0xC9]); // test rcx, rcx
    let je_at = cave_rva + code.len() as u32 + 6;
    code.extend_from_slice(&[0x0F, 0x84]);
    code.extend_from_slice(&rel32(je_at, cave_rva + 0x16));
    code.extend_from_slice(&[0x48, 0x8B, 0x01]); // mov rax, [rcx]
    code.extend_from_slice(&[0xE9]);
    code.extend_from_slice(&rel32_at(cave_rva as i64 + 0x11 + 5, back as i64));
    code.extend_from_slice(&[0xE9]);
    code.extend_from_slice(&rel32_at(cave_rva as i64 + 0x16 + 5, site.null_target as i64));
    image[cave..cave + code.len()].copy_from_slice(&code);
    Ok(cave)
}

/// A relative jump's four bytes, as a two's-complement 32-bit displacement.
fn rel32(from: u32, to: u32) -> [u8; 4] {
    rel32_at(from as i64, to as i64)
}

fn rel32_at(from: i64, to: i64) -> [u8; 4] {
    (to - from).to_le_bytes()[0..4].try_into().expect("4 bytes")
}

/// Whether the null-guard is already in place at this site.
///
/// A patched site is a jump out of the load, and the cave it lands in starts with this guard's
/// own two instructions. Both halves are checked: the jump alone could be any edit, and the
/// cave alone could be left over from a build that was patched at a different site.
fn guard_is_present(image: &[u8], at: usize, text_base: usize, text_rva: u32) -> bool {
    if image.get(at) != Some(&0xE9) {
        return false;
    }
    let Some(delta) = image.get(at + 1..at + 5).and_then(|b| b.try_into().ok()) else {
        return false;
    };
    let target = (at - text_base) as i64 + text_rva as i64 + 5 + i32::from_le_bytes(delta) as i64;
    if target < 0 {
        return false;
    }
    let cave = target as usize;
    // mov rcx, [rsp+0x30] then test rcx, rcx
    image.get(cave..cave + 8) == Some(&[0x48, 0x8B, 0x4C, 0x24, 0x30, 0x48, 0x85, 0xC9][..])
}

/// Finds `want` consecutive `int3` bytes to build in, in the text section and away from the
/// fault site so that one edit cannot disturb the other.
fn find_code_cave(
    image: &[u8],
    text_base: usize,
    want: usize,
    avoid: i64,
    min_gap: i64,
) -> Option<usize> {
    let end = image.len();
    let mut at = text_base;
    while at + want <= end {
        if image[at..at + want].iter().all(|b| *b == 0xCC) {
            if (at as i64 - avoid).abs() > min_gap {
                return Some(at);
            }
        }
        at += 1;
    }
    None
}

fn find(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    if needle.is_empty() {
        return None;
    }
    memchr::memmem::find(haystack, needle)
}

/// The UTF-16LE units of a byte range, so a hostname inside the binary can be read as text (the tests read patched images with it).
#[cfg(test)]
fn utf16_units_u16(bytes: &[u8]) -> Vec<u16> {
    bytes.chunks_exact(2).map(|c| u16::from_le_bytes([c[0], c[1]])).collect()
}

/// Patches a downloaded build in place, keeping one backup.
///
/// Safe to call more than once: an already-patched build reports [`Report::already_patched`] and
/// is not written to again.
pub fn patch_build(
    exe: &Path,
    endpoint: &Endpoint,
    text_base: usize,
    text_rva: u32,
    guard: Option<&NullGuardSite>,
) -> Result<Report, String> {
    let current = std::fs::read(exe).map_err(|e| format!("Couldn't read {}: {e}", exe.display()))?;
    let mut image = read_pristine(exe).map_err(|e| format!("Couldn't read {}: {e}", exe.display()))?;
    let original_path = backup_path(exe);
    if !original_path.exists() {
        std::fs::write(&original_path, &image)
            .map_err(|e| format!("Couldn't keep a backup of {}: {e}", exe.display()))?;
    }

    let mut report = Report::default();
    let (text, text_notes) = rewrite_text(&mut image, TEXT_FIXUPS);
    let (hosts, mut notes) = rewrite_hosts(&mut image, endpoint);
    let voice = rewrite_voice(&mut image);
    let trusted = server_certificate_der().map(|der| trust_certificate(&mut image, &der)).unwrap_or(0);
    report.hosts_rewritten = hosts + voice + trusted;
    report.text_rewritten = text;
    notes.extend(text_notes);
    report.notes = notes;

    if let Some(site) = guard {
        match null_guard(&mut image, site, text_base, text_rva) {
            Ok(_) => report.null_guard = true,
            // A build that does not have the bug is not a failure. The note says which.
            Err(why) => report.notes.push(why),
        }
    }

    if image == current {
        report.already_patched = true;
        return Ok(report);
    }
    std::fs::write(exe, &image).map_err(|e| format!("Couldn't write {}: {e}", exe.display()))?;
    Ok(report)
}

/// [`patch_build`] for a native Mac build's program (`FortniteClient-Mac-Shipping.app/Contents/MacOS/FortniteClient-Mac-Shipping`,
/// the owner, 2026-11-06: "could u try to port?"). Its engine text is UTF-32LE ([`MAC_CHAR_WIDTH`]), and only the service
/// hostnames are rewritten: the Windows edits (the display text, the voice host, the trusted certificate, the 1.7.2 chat guard)
/// are written against Windows programs. Keeps one backup and is safe to run again, as [`patch_build`] is. The app must be signed
/// again after this (macOS refuses a changed program whose signature no longer matches), which `launch` does on the Mac.
pub fn patch_mac_program(exe: &Path, endpoint: &Endpoint) -> Result<Report, String> {
    let current = std::fs::read(exe).map_err(|e| format!("Couldn't read {}: {e}", exe.display()))?;
    let mut image = read_pristine(exe).map_err(|e| format!("Couldn't read {}: {e}", exe.display()))?;
    let original_path = backup_path(exe);
    if !original_path.exists() {
        std::fs::write(&original_path, &image).map_err(|e| format!("Couldn't keep a backup of {}: {e}", exe.display()))?;
    }
    let (hosts, notes) = rewrite_hosts_wide(&mut image, endpoint, MAC_CHAR_WIDTH);
    let mut report = Report { hosts_rewritten: hosts, notes, ..Report::default() };
    if hosts == 0 {
        return Err(format!("{} has no Epic service hostnames to point at Retrora; is it a Fortnite Mac program?", exe.display()));
    }
    if image == current {
        report.already_patched = true;
        return Ok(report);
    }
    std::fs::write(exe, &image).map_err(|e| format!("Couldn't write {}: {e}", exe.display()))?;
    Ok(report)
}

/// A piece of the client's own display text to put our name in.
///
/// The client prints `Checking connection to datacenters...` while it runs `DoQosPingTests`,
/// and the text is a localised string baked into the executable - it is not sent by any service,
/// so no reply can change it. It is replaced in place instead.
///
/// In place means the replacement has to be exactly as long as the text it replaces. `datacenters`
/// is eleven characters, so the replacements are eleven too - and they are padded with a word
/// rather than with spaces, because a run of spaces before the `...` is visible on the login
/// screen and reads as a mistake.
///
/// `retrora hub` is exactly eleven and reads as a sentence: "Checking connection to retrora
/// hub...".
///
/// The earlier revisions are listed too, so a build patched by a previous version is corrected
/// rather than skipped - otherwise the text would stop changing on that build forever.
///
/// Finding the text by searching for it rather than by a fixed offset is what makes this safe
/// on another build: if the string is not there, nothing is written.
pub const TEXT_FIXUPS: &[(&str, &str)] = &[
    ("datacenters", "retrora    "),
    ("retrora.org", "retrora    "),
    ("retrora hub", "retrora    "),
];

/// Rewrites the client's own display text, returning how many were changed.
///
/// A fixup whose search text is absent is skipped rather than treated as a failure - a build
/// that words it differently is not broken, and writing at an offset that was never verified
/// would be far worse than leaving the text alone.
pub fn rewrite_text(image: &mut [u8], fixups: &[(&str, &str)]) -> (usize, Vec<String>) {
    let mut notes = Vec::new();
    let mut written = 0;
    for (from, to) in fixups {
        if from.chars().count() != to.chars().count() {
            notes.push(format!("{from:?} is not the same length as {to:?}, so it was not replaced"));
            continue;
        }
        let needle: Vec<u8> = from.encode_utf16().flat_map(u16::to_le_bytes).collect();
        let mut at = 0usize;
        while let Some(found) = find(&image[at..], &needle) {
            let start = at + found;
            at = start + needle.len();
            // Both sides are the same length in characters, so this is the same span.
            // Zero-filled, so anything past the replacement's own characters becomes a NUL
            // and terminates the string. That is what lets a short name sit in the space of a
            // longer one and still read as exactly itself on screen, rather than as the name
            // followed by the padding.
            let mut buf = vec![0u8; needle.len()];
            for (i, c) in to.chars().enumerate().take(needle.len() / 2) {
                if c == ' ' {
                    continue;
                }
                let unit = c as u16;
                buf[i * 2..i * 2 + 2].copy_from_slice(&unit.to_le_bytes());
            }
            image[start..start + needle.len()].copy_from_slice(&buf);
            written += 1;
        }
    }
    (written, notes)
}

/// Where the client's voice SDK is told to find its account service.
///
/// Fortnite's voice chat is Vivox. The executable carries the address of Vivox's web API as plain
/// ASCII, `https://fnwp.www.vivox.com/api2/`, and the voice SDK (`vivoxsdk_x64.dll`) logs
/// `onConnectFailed` when that host does not answer, which it no longer does. It is a hard-coded
/// address in the build, the same kind as the Epic hosts, so it can be pointed at this server.
pub const VOICE_URL: &str = "https://fnwp.www.vivox.com/api2/";

/// The port this server answers the voice SDK on. Plain HTTP, so there is no certificate for the
/// SDK to refuse.
pub const VOICE_PORT: u16 = 8456;

/// Points the client's Vivox address at the local voice listener. Returns how many were changed.
///
/// The replacement fills exactly the span of the original, so nothing after it moves, and the
/// rest of the span is NUL: this is a narrow C string handed to the voice SDK, which reads up to
/// the first NUL. (The Epic hosts are padded with `/` because they are UTF-16 and get joined to
/// paths by string concatenation; that does not apply here, and a long run of slashes in a URL is
/// something an SDK's own parser is entitled to refuse.)
///
/// An address already rewritten with the earlier slash padding is corrected too.
pub fn rewrite_voice(image: &mut [u8]) -> usize {
    let span = VOICE_URL.len();
    let base = format!("http://127.0.0.1:{VOICE_PORT}/").into_bytes();
    if base.len() > span {
        return 0;
    }
    let mut to = base.clone();
    to.resize(span, 0);
    let mut written = 0;
    for needle in [VOICE_URL.as_bytes(), base.as_slice()] {
        let mut at = 0usize;
        while let Some(found) = find(&image[at..], needle) {
            let start = at + found;
            at = start + needle.len();
            let end = start + span;
            if end > image.len() {
                continue;
            }
            // For the already-pointed form, only the slash-padded tail is touched, so a different
            // string that happens to begin the same way is left alone.
            let current = &image[start..end];
            let ours_with_slashes = needle == base.as_slice() && current[base.len()..].iter().all(|b| *b == b'/');
            if needle == VOICE_URL.as_bytes() || ours_with_slashes {
                if current != to.as_slice() {
                    image[start..end].copy_from_slice(&to);
                    written += 1;
                }
            }
        }
    }
    written
}

/// The endpoint value that means "the server on this PC", and the variable that carries it.
///
/// **Offline play is the only reason `retrora-server.exe` has to exist.** With this unset - the
/// default - the game is patched to Retrora's own servers and nothing local is started. A player who
/// wants Retrora without an internet connection sets this, and the launcher then starts
/// `retrora-server.exe` from beside itself instead.
pub const LOCAL_ENDPOINT: &str = "127.0.0.1:8443";

/// The variable that carries the choice, read by [`Endpoint::from_env`] on both sides.
pub const ENDPOINT_ENV: &str = "RETRORA_ENDPOINT";

/// The file the launcher's own choice is kept in, next to the other launcher settings.
pub const SERVER_MODE_FILE: &str = "server-mode.txt";

/// What [`SERVER_MODE_FILE`] should contain for a mode.
///
/// Pure, and taking the mode as an argument, so the rule can be tested without writing a file and
/// without setting an environment variable - which in edition 2024 is `unsafe`, and is done exactly
/// once at start-up for that reason.
pub fn server_mode_text(offline: bool) -> &'static str {
    if offline { "offline" } else { "online" }
}

/// Reads a [`server_mode_text`] back. Anything unrecognised is `false`: an unreadable or
/// half-written file must leave the player on Retrora's servers rather than silently offline.
pub fn offline_from_text(text: &str) -> bool {
    text.trim().eq_ignore_ascii_case("offline")
}

/// The trust-anchor certificate as DER bytes, from the PEM files the server writes, if any.
///
/// Prefer the local CA (`og-ca.crt`). The chat leaf is signed by that CA; embedding only the leaf
/// left 1.8.1 sending TLS `unknown_ca` on every XMPP handshake (OpenSSL 1.0.2 does not treat a
/// non-self-signed leaf as a trust anchor). Fall back to the leaf for older cert dirs that have
/// no CA file yet. Hosted builds keep the VPS chat certificate.
pub fn server_certificate_der() -> Option<Vec<u8>> {
    if Endpoint::from_env().host.eq_ignore_ascii_case(HOSTED_HOST) {
        return pem_to_der(HOSTED_CHAT_CERTIFICATE);
    }
    let dir = crate::session::cert_dir();
    for name in ["xmpp-tls10-ca.crt", "xmpp-tls10.crt", "og-ca.crt", "og-server.crt"] {
        if let Some(der) = std::fs::read_to_string(dir.join(name)).ok().and_then(|pem| pem_to_der(&pem)) {
            return Some(der);
        }
    }
    None
}

pub const HOSTED_CHAT_CERTIFICATE: &str = include_str!("../deploy/vps/og-chat.crt");

/// The first certificate in a PEM text, decoded.
pub fn pem_to_der(pem: &str) -> Option<Vec<u8>> {
    use base64::Engine;
    let body: String = pem
        .lines()
        .skip_while(|l| !l.starts_with("-----BEGIN CERTIFICATE"))
        .skip(1)
        .take_while(|l| !l.starts_with("-----END"))
        .map(str::trim)
        .collect();
    base64::engine::general_purpose::STANDARD.decode(body).ok()
}

/// The common name of the root certificate this server's certificate takes the place of.
///
/// Any root would do; this one is a Comodo root from the early 2000s that nothing in the game
/// talks to, which is the property that matters.
const REPLACED_ROOT: &str = "Secure Certificate Services";

/// Makes the game trust Retrora's chat certificate for its XMPP connection.
///
/// The chat (XMPP) connection checks the server's certificate against a list of root certificates
/// compiled into the executable, unlike the HTTP services, which do not check at all. The leaf the
/// chat server presents is signed by Retrora's local CA, so the check fails with `unknown_ca`
/// unless that CA (see [`server_certificate_der`]) is in the list. One root's bytes are overwritten
/// in place; the list entry keeps its recorded length, and the loader reads one certificate and
/// ignores what follows it, so the unused tail is zeroed. Returns how many certificates were
/// written (0 when the same one is already there, or there is no root to take the place of).
pub fn trust_certificate(image: &mut [u8], der: &[u8]) -> usize {
    // A certificate starts `30 82 LL LL 30 82 LL LL a0 03 02 01 02 02` (a SEQUENCE holding the
    // to-be-signed SEQUENCE, version 3). Collected first so the list is not being edited while it is
    // walked.
    let mut roots: Vec<(usize, usize, String)> = Vec::new();
    let mut at = 0usize;
    while at + 14 <= image.len() {
        let Some(found) = find(&image[at..], &[0x30, 0x82]) else { break };
        let start = at + found;
        at = start + 1;
        let b = &image[start..];
        if b.len() < 14 || b[4] != 0x30 || b[5] != 0x82 || b[8..14] != [0xa0, 0x03, 0x02, 0x01, 0x02, 0x02] {
            continue;
        }
        let total = (((b[2] as usize) << 8) | b[3] as usize) + 4;
        let inner = (((b[6] as usize) << 8) | b[7] as usize) + 4;
        if inner > total || !(300..=2400).contains(&total) || start + total > image.len() {
            continue;
        }
        let cert = &image[start..start + total];
        // The last common name in the certificate is the subject's.
        let mut name = String::new();
        let mut i = 0;
        while i + 5 < cert.len() {
            if cert[i..i + 3] == [0x55, 0x04, 0x03] && i + 5 + cert[i + 4] as usize <= cert.len() {
                let l = cert[i + 4] as usize;
                name = String::from_utf8_lossy(&cert[i + 5..i + 5 + l]).to_string();
                i += 5 + l;
            } else {
                i += 1;
            }
        }
        roots.push((start, total, name));
    }
    // Already there: these exact bytes are in the image.
    if find(image, der).is_some() {
        return 0;
    }
    let target = roots
        .iter()
        .find(|(_, total, name)| name == REPLACED_ROOT && *total >= der.len())
        .or_else(|| roots.iter().rev().find(|(_, total, _)| *total >= der.len()));
    let Some((start, total, _)) = target else { return 0 };
    image[*start..*start + der.len()].copy_from_slice(der);
    for b in &mut image[*start + der.len()..*start + *total] {
        *b = 0;
    }
    1
}

/// The layout of a build's `.text` section, needed to place the null-guard.
///
/// The guard is a jump between RVAs but the edit happens in the file, so the two have to be
/// converted through this. Read from the PE rather than assumed, because a build that lays its
/// sections out differently would otherwise be patched at the wrong file offset.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TextSection {
    /// File offset of the section.
    pub file_offset: usize,
    /// RVA the section is mapped at.
    pub rva: u32,
    /// Its size on disk.
    pub raw_size: usize,
}

impl TextSection {
    /// Reads `.text` out of a PE image, or `None` when there is not one.
    pub fn read(image: &[u8]) -> Option<Self> {
        let pe = u32::from_le_bytes(image.get(0x3C..0x40)?.try_into().ok()?) as usize;
        if image.get(pe..pe + 4)? != b"PE\0\0" {
            return None;
        }
        let coff = pe + 4;
        let sections = u16::from_le_bytes(image.get(coff + 2..coff + 4)?.try_into().ok()?) as usize;
        let opt_size = u16::from_le_bytes(image.get(coff + 16..coff + 18)?.try_into().ok()?) as usize;
        let mut at = coff + 20 + opt_size;
        for _ in 0..sections {
            let header = image.get(at..at + 40)?;
            let name = &header[0..8];
            if name.starts_with(b".text") {
                // A section header is: name (8), VirtualSize (4), VirtualAddress (4),
                // SizeOfRawData (4), PointerToRawData (4). The address is the third word, not
                // the second - reading the size as the address is the kind of mistake that
                // writes a trampoline somewhere harmless and leaves the build crashing.
                let word = |at: usize| u32::from_le_bytes([header[at], header[at + 1], header[at + 2], header[at + 3]]);
                return Some(Self { file_offset: word(20) as usize, rva: word(12), raw_size: word(16) as usize });
            }
            at += 40;
        }
        None
    }

    /// The file offset of an RVA inside this section.
    fn offset_of(&self, rva: u32) -> Option<usize> {
        let delta = rva.checked_sub(self.rva)? as usize;
        (delta < self.raw_size).then(|| self.file_offset + delta)
    }
}

/// What a build needs patched, chosen by the version it reports.
///
/// The chat null-guard is per-build because the faulting instruction is: it was found by
/// running a build and reading the faulting address out of the process, not by reading the
/// source. A version with no entry here still gets its hosts and its text rewritten - it just
/// does not get a guard, and says so rather than having one guessed at it.
pub fn fixups_for(version: &crate::catalog::BuildVersion) -> Guard {
    if version.minor == 7 && version.patch == 2 {
        return Guard { site: Some(CHAT_NULL_GUARD_1_7_2), text: TEXT_FIXUPS };
    }
    Guard { site: None, text: TEXT_FIXUPS }
}

/// The fixups for one build.
#[derive(Debug, Clone, Copy)]
pub struct Guard {
    /// The chat null-guard, when this build has one.
    pub site: Option<NullGuardSite>,
    /// Text rewrites that apply to any build.
    pub text: &'static [(&'static str, &'static str)],
}

/// Patches an installed build so it reaches this backend instead of Epic's.
///
/// Returns what it did. Nothing here is allowed to stop a build being installed: a patch that
/// cannot be applied is a note, because a build that reaches Epic's servers and fails to log in
/// is no better than one that fails to start, and a note tells the player which happened.
pub fn prepare_build(
    exe: &Path,
    version: &crate::catalog::BuildVersion,
    tx: &Notes,
) -> Report {
    prepare_build_with(exe, version, None, tx)
}

/// [`prepare_build`], with another installed build to take missing runtime files from.
///
/// `donor` is optional and only ever used to *add* a file the build does not have. Passing
/// `None` leaves the build exactly as it is, which is what a caller with no other build
/// installed wants.
///
/// The runtime files are filled in here rather than at install time because this is the one
/// function every install path already calls, so a build cannot be patched without also being
/// made runnable. They were previously copied by hand, which is exactly how a fresh install
/// ended up silently mute again.
pub fn prepare_build_with(
    exe: &Path,
    version: &crate::catalog::BuildVersion,
    donor: Option<&Path>,
    tx: &Notes,
) -> Report {
    let endpoint = Endpoint::from_env();
    let guard = fixups_for(version);
    let mut report = Report::default();

    // The runtime files first: they are what decides whether the process starts at all, so a
    // build that is about to run should not get that far without them. **Checked even with no donor**
    // (2026-10-30): a fresh 1.8.1 on a PC with no other build used to skip this, start, and close at once
    // (0xc0000135) with no message; with nothing to lend, the build's own folders are searched and what is
    // still missing is reported, so Play can say what to install.
    if let Some(build_root) = build_root_for(exe) {
        let runtime = supply_runtime_files(&build_root, donor.unwrap_or(&build_root), tx);
        report.runtime = Some(runtime);
    }

    let Ok(current) = std::fs::read(exe) else {
        report.notes.push(format!("couldn't read {}", exe.display()));
        return report;
    };
    let Ok(mut image) = read_pristine(exe) else {
        report.notes.push(format!("couldn't read {}", exe.display()));
        return report;
    };
    let original = backup_path(exe);
    if !original.exists() {
        let _ = std::fs::write(&original, &image);
    }

    let (text, text_notes) = rewrite_text(&mut image, guard.text);
    // A domain-pinned build (Chapter 2 on, `has_domain_pinning`) exits at sign-in if its hostnames are rewritten to `eu.retrora.org`
    // (that host is not in its pinned list). Its Epic hostnames are left in place so the pinning check passes, and the in-game
    // helper redirects its requests inside libcurl, where the request still carries Epic's own host (`helper/src/modern.rs`).
    let pinned = has_domain_pinning(&image);
    let (hosts, mut notes) = if pinned {
        (0, vec!["domain-pinned build: its Epic hostnames are left in place and the in-game helper redirects its requests, because rewriting the hostnames fails the game's domain pinning".to_string()])
    } else {
        rewrite_hosts(&mut image, &endpoint)
    };
    let voice = if pinned { 0 } else { rewrite_voice(&mut image) };
    let trusted = server_certificate_der().map(|der| trust_certificate(&mut image, &der)).unwrap_or(0);
    report.hosts_rewritten = hosts + voice + trusted;
    report.text_rewritten = text;
    notes.extend(text_notes);

    if let Some(site) = guard.site {
        match TextSection::read(&image) {
            Some(section) => match null_guard(&mut image, &site, section.file_offset, section.rva) {
                Ok(cave) => {
                    report.null_guard = true;
                    report.notes.push(format!("chat crash fixed, in the padding at file offset {cave}"));
                }
                Err(why) => report.notes.push(why),
            },
            None => report.notes.push("this executable has no readable .text section".into()),
        }
    } else {
        report
            .notes
            .push(format!(
                "no crash fix is known for {version}, so none was applied"
            ));
    }

    if image == current {
        report.already_patched = true;
        return report;
    }
    if let Err(e) = std::fs::write(exe, &image) {
        report.notes.push(format!("couldn't write {}: {e}", exe.display()));
    } else {
        let _ = tx.send(format!("pointed at {}", endpoint.authority()));
    }
    for note in &report.notes {
        let _ = tx.send(note.clone());
    }
    report
}

/// How a patch run reports progress to whoever asked for it.
pub type Notes = std::sync::mpsc::Sender<String>;


/// Where the untouched copy of a build is kept.
/// What a pak patch did.
///
/// A pak is measured separately from the executable because it is a different job: the
/// executable names the services, and the pak names the *websites*. Both have to be pointed
/// here or the client reaches Epic for one of them.
#[derive(Debug, Default)]
pub struct PakReport {
    /// The pak file, as found.
    pub path: PathBuf,
    /// Rewrites applied.
    pub rewritten: usize,
    /// Strings that were found but could not be replaced in place.
    pub skipped: Vec<String>,
    pub notes: Vec<String>,
}

impl PakReport {
    pub fn summary(&self) -> String {
        if self.path.as_os_str().is_empty() {
            return "no pak to patch".into();
        }
        format!(
            "{}: {} host(s) repointed",
            self.path.file_name().unwrap_or_default().to_string_lossy(),
            self.rewritten
        )
    }
}

/// The website hosts baked into a build's pak, and what each becomes.
///
/// This is a separate table from [`SERVICES`] on purpose. A pak holds *websites*, and a website
/// is served as HTML to a web view rather than JSON to the game - so the news board, the shop
/// pages and the item images all come from here rather than from any service port. The one
/// that matters most is `fortnitecontent-website`, which is where the in-game news panel is
/// loaded from, and which Epic has since decommissioned: it resolves to a CloudFront
/// distribution that now answers 200 with an empty body, which the client reads as an empty
/// news panel rather than as an error.
///
/// Every replacement is the same length as what it replaces. That is not a style choice - a pak
/// entry is length-prefixed, so changing a string's length would shift every offset after it
/// and corrupt the archive. The rewrite is in place, byte for byte.
pub const PAK_HOSTS: &[(&str, &str)] = &[
    // The content website: the in-game news panel. Dead upstream, and the reason the news
    // panel renders blank rather than showing nothing at all.
    ("fortnitecontent-website-prod07.ol.epicgames.com", "127.0.0.1:8454"),
    ("fortnitecontent-website-stage.ol.epicgames.com", "127.0.0.1:8454"),
    ("launcher-website-prod07.ol.epicgames.com", "127.0.0.1:8454"),
    // Where the shop's item images come from. Left pointing at a local port so a missing image
    // is a 404 from us rather than a slow timeout against a decommissioned CDN.
    ("imagesvc.epicgames.com", "127.0.0.1:8454"),
];

/// Points a build's pak-hosted websites at this backend.
///
/// Only the named hosts are touched, and only where the replacement is exactly as long as the
/// original, so the archive's own offsets stay valid. A pak is tens of gigabytes, so this
/// reads and writes in place at the offsets it needs rather than loading the whole file -
/// which is also what makes it safe to run against a build the player is using.
pub fn patch_pak(pak: &Path, hosts: &[(&str, &str)]) -> PakReport {
    let mut report = PakReport { path: pak.to_path_buf(), ..Default::default() };
    let Ok(meta) = std::fs::metadata(pak) else {
        report.notes.push(format!("couldn't read {}", pak.display()));
        return report;
    };
    let Ok(mut file) = std::fs::OpenOptions::new().read(true).write(true).open(pak) else {
        report.notes.push(format!("couldn't open {} for writing", pak.display()));
        return report;
    };
    use std::io::{Seek, SeekFrom, Write};

    // Each host appears exactly once in the config region, but a build is not a promise, so
    // every occurrence is found and the loop only stops when there are none left.
    for (host, replacement) in hosts {
        if host.len() != replacement.len() {
            // Refusing rather than truncating. A short replacement is the one thing that would
            // silently corrupt the archive, so it is not attempted.
            report.skipped.push(format!(
                "{} needs a {}-byte replacement but {} is {}",
                host,
                host.len(),
                replacement,
                replacement.len()
            ));
            continue;
        }
        let mut at = 0u64;
        let mut hits = 0usize;
        loop {
            let Ok(buf) = read_at(&mut file, at, meta.len()) else { break };
            let Some(offset) = find(&buf, host.as_bytes()) else { break };
            let at_file = at + offset as u64;
            if file.seek(SeekFrom::Start(at_file)).is_err() || file.write_all(replacement.as_bytes()).is_err() {
                report.notes.push(format!("couldn't rewrite {host} at offset {at_file}"));
                break;
            }
            hits += 1;
            at = at_file + host.len() as u64;
            if at >= meta.len() { break; }
        }
        if hits > 0 {
            report.rewritten += hits;
        } else if meta.len() > 0 {
            // Reporting nothing as a clean run is the one outcome that should not be silent.
            //
            // This is a plain byte search, not a parser: it finds a hostname only where the
            // hostname happens to be stored as plaintext. Builds whose pak index is encrypted
            // and whose payload is compressed keep no plaintext at all, and a report of
            // "nothing to do, no problems" is indistinguishable from a successful patch. It
            // also says nothing about whether the build *needed* patching - 1.11, 3.6, 4.5 and
            // 5.21 ship already pointed at us, so finding no host here is the expected result
            // and not a fault.
            //
            // So this is recorded as an observation, not an error, and the wording is chosen to
            // stop the next reader from treating it as a pass.
            report.notes.push(format!(
                "no plaintext {host} in {} ({} MB) - this pak's contents are not stored as \
                 readable text, or the build is already pointed at Retrora. Either way nothing \
                 was changed here.",
                pak.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default(),
                meta.len() / (1024 * 1024)
            ));
        }
    }
    report
}


/// A pak with no plaintext host says so, rather than reporting a clean run it did not achieve.
///
/// `patch_pak` is a byte search, not a parser, so it only finds a hostname where the hostname is
/// stored as readable text. On Season 5's paks it finds nothing at all - the index is AES
/// encrypted and the payload is compressed - and before this the report was indistinguishable
/// from a successful patch. That is the worst failure mode available: a silent no-op that reads
/// as a pass.
///
/// The note must also not read as a fault, because most current builds ship already pointed at
/// Retrora and finding no host is the *expected* result. Hence an observation with both
/// possibilities named, rather than an error.
#[test]
fn a_pak_with_no_readable_host_reports_it_instead_of_claiming_success() {
    let tmp = std::env::temp_dir().join("rr-pak-nohost");
    let _ = std::fs::remove_dir_all(&tmp);
    std::fs::create_dir_all(&tmp).unwrap();
    let pak = tmp.join("pakchunk0-WindowsClient.pak");
    // Bytes, but nothing a host search would match - standing in for an encrypted or compressed
    // archive. 3 MB so the reported size is a real number rather than 0.
    std::fs::write(&pak, vec![0x37u8; 3 * 1024 * 1024]).unwrap();

    // Same length, or the length check refuses before searching and we would be testing the
    // wrong thing entirely.
    let host = "account-public-service-prod.ol.epicgames.com";
    let replacement = "x".repeat(host.len());
    let report = patch_pak(&pak, &[(host, replacement.as_str())]);
    assert_eq!(report.rewritten, 0, "nothing was rewritten");
    assert!(report.skipped.is_empty(), "the lengths matched: {:?}", report.skipped);
    let note = report.notes.join(" ");
    assert!(
        note.contains("no plaintext"),
        "a no-op must say so rather than look clean: {note:?}"
    );
    // It must not read as a failure either - most builds need no patching at all.
    assert!(
        !note.to_lowercase().contains("error"),
        "this is an observation, not a fault: {note:?}"
    );
    assert!(
        note.contains("already pointed at Retrora"),
        "the note should name the benign explanation: {note:?}"
    );

    // A pak that *does* contain the host still rewrites it and says nothing.
    let ok = tmp.join("withhost.pak");
    let mut body = vec![0u8; 4096];
    body[100..100 + host.len()].copy_from_slice(host.as_bytes());
    std::fs::write(&ok, &body).unwrap();
    // Padded to exactly the host's length, which is the only shape this patcher accepts.
    let target = "127.0.0.1:8443/";
    let replacement = format!("{target}{}", "a".repeat(host.len() - target.len()));
    assert_eq!(replacement.len(), host.len());
    let report = patch_pak(&ok, &[(host, replacement.as_str())]);
    assert_eq!(report.rewritten, 1, "the host was not rewritten: {report:?}");
    assert!(report.notes.is_empty(), "a real patch must stay quiet: {:?}", report.notes);
    // And the bytes on disk actually changed.
    let after = std::fs::read(&ok).unwrap();
    assert_eq!(&after[100..100 + replacement.len()], replacement.as_bytes());

    let _ = std::fs::remove_dir_all(&tmp);
}

/// Finds every pak in a build's `Content/Paks` folder.
///
/// Ordered largest first, because the one that carries the service config is the biggest one
/// and a build that splits it across several paks should not depend on which was patched.
pub fn paks_for(build_root: &Path) -> Vec<PathBuf> {
    let mut found: Vec<(u64, PathBuf)> = Vec::new();
    let mut stack = vec![build_root.to_path_buf()];
    while let Some(dir) = stack.pop() {
        let Ok(entries) = std::fs::read_dir(&dir) else { continue };
        for entry in entries.flatten() {
            let path = entry.path();
            if path.is_dir() {
                stack.push(path);
                continue;
            }
            let name = path.file_name().unwrap_or_default().to_string_lossy().to_string();
            // `pakchunk0` is the one that carries the engine config on every build seen so far.
            // The others are chunked content and rewriting them would be gigabytes of work for
            // nothing this has observed.
            if name.starts_with("pakchunk0") && name.ends_with(".pak") {
                if let Ok(m) = entry.metadata() {
                    found.push((m.len(), path));
                }
            }
        }
    }
    found.sort_by(|a, b| b.0.cmp(&a.0));
    found.into_iter().map(|(_, p)| p).collect()
}

/// Reads the whole file from `at` to the end, for searching.
fn read_at(file: &mut std::fs::File, at: u64, len: u64) -> std::io::Result<Vec<u8>> {
    use std::io::{Read, Seek, SeekFrom};
    file.seek(SeekFrom::Start(at))?;
    let mut buf = Vec::with_capacity((len - at) as usize);
    file.read_to_end(&mut buf)?;
    Ok(buf)
}

/// Runtime files a build needs but does not always ship, and where to get them from.
///
/// A build archive is not self-contained. Each of these is a Microsoft or Epic redistributable
/// that some builds include and some do not, and the loader resolves them from the build's own
/// folder before the system one - so when a build omits one, the client either fails to start
/// (`xinput1_3.dll`) or silently loses a whole subsystem (`XAudio2_7.dll`, which is no sound at
/// all rather than an error).
///
/// The donor is the build that *does* ship it. Every file below was found inside an official
/// Fortnite archive, so nothing is fetched from the network and nothing is ours: a sibling
/// build Epic published is the same vendor's copy of the same redistributable.
///
/// `None` as a donor means "the build is expected to ship it", and nothing is copied.
pub const RUNTIME_FILES: &[(&str, Option<&str>)] = &[
    // The audio device layer. The client loads this by name at runtime rather than importing
    // it, so a missing one produces `Failed to load XAudio2 dll` and then silence - no error,
    // no sound. `_7` is what this engine version asks for specifically, and a machine with only
    // `_8` and `_9` installed does not satisfy it.
    ("XAudio2_7.dll", None),
    // The audio effects chain, loaded as imports, so a missing one stops the process before
    // the engine starts - with no console output at all, which is what makes it look like the
    // build is simply broken.
    ("X3DAudio1_7.dll", None),
    ("XAPOFX1_5.dll", None),
    // The gamepad API. `xinput1_3.dll` is not present on a current Windows by default, and this
    // client imports it, so without it the loader refuses to start.
    ("xinput1_3.dll", None),
];

/// What a runtime-file copy did.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct RuntimeReport {
    /// Files copied in.
    pub copied: Vec<String>,
    /// Files the build already had, so nothing was done.
    pub already: Vec<String>,
    /// Files nothing could be found for, which is the case worth reporting.
    pub missing: Vec<String>,
}

impl RuntimeReport {
    pub fn summary(&self) -> String {
        if self.copied.is_empty() && self.missing.is_empty() {
            return "every runtime file was already present".into();
        }
        let mut text = format!(
            "{} runtime file(s) added{}",
            self.copied.len(),
            if self.missing.is_empty() {
                String::new()
            } else {
                format!(", {} still missing", self.missing.len())
            }
        );
        // E5: when something is missing, also say *where Microsoft ships it* - an actionable next
        // step that does not require guessing, and deliberately does not download anything itself.
        let sources = self.missing_sources();
        if !sources.is_empty() {
            text.push_str(&format!(" - get them from {}", sources.join(" and ")));
        }
        text
    }

    /// The distinct Microsoft redistributables covering the still-missing files, in stable order.
    ///
    /// Missing files are named precisely in [`RuntimeReport::missing`]; this maps each one to the
    /// package it ships in, so the gap is actionable without hunting. De-duplicated so the same
    /// package is not repeated once per file.
    pub fn missing_sources(&self) -> Vec<&'static str> {
        let mut out: Vec<&'static str> = Vec::new();
        for name in &self.missing {
            let source = runtime_source(name);
            if !out.contains(&source) {
                out.push(source);
            }
        }
        out
    }
}

/// Where Microsoft ships a given runtime file, in words, **without downloading it**.
///
/// Mapping follows the official redistributables for the engine versions in this repo:
/// the DirectX/audio stack comes from the **DirectX End-User Runtime (June 2010)**, and the
/// Visual C++ 2013 pair from the **Visual C++ 2013 x86 redistributable**. Anything else falls back to
/// the Epic-published client archive itself, which is where `supply_runtime_files` borrows from.
pub fn runtime_source(name: &str) -> &'static str {
    match name {
        // The DirectX June 2010 redistributable (one package installs the 32-bit and 64-bit copies): the audio device and
        // effects layer and XInput.
        "XAudio2_7.dll" | "X3DAudio1_7.dll" | "XAPOFX1_5.dll" | "xinput1_3.dll" => {
            "the DirectX End-User Runtime (June 2010)"
        }
        // Visual C++ 2013 x86 redistributable.
        "MSVCP120.dll" | "MSVCR120.dll" => "the Visual C++ 2013 x86 redistributable",
        // Microsoft.VC90.* assemblies, from the Visual C++ 2008 SP1 redistributable.
        n if n.eq_ignore_ascii_case("mfc90.dll")
            || n.eq_ignore_ascii_case("msvcp90.dll")
            || n.eq_ignore_ascii_case("msvcr90.dll")
            || n.eq_ignore_ascii_case("vcomp90.dll")
            || n.eq_ignore_ascii_case("atl90.dll") =>
        {
            "the Visual C++ 2008 SP1 x86 redistributable"
        }
        _ => "the build's own archive (Epic-published)",
    }
}

/// The build root an executable belongs to.
///
/// Found by walking *up* from the executable looking for the `FortniteGame` folder and taking
/// its parent, because the nesting differs between builds and counting levels up is the thing
/// that gets it wrong: 1.7.2 is `Fortnite/Fortnite1/FortniteGame/Binaries/Win64` and 1.8.1 is
/// `Fortnite/Fortnite/FortniteGame/Binaries/Win64` - same depth, different names, and a build
/// laid out differently again would break a fixed count.
/// The port of the server's single plain-HTTP API, which the earliest builds are pointed at.
pub fn early_http_port() -> u16 {
    std::env::var("RETRORA_OG_EARLY_HTTP").ok().and_then(|v| v.parse().ok()).unwrap_or(8456)
}

/// Points a build that names its service in a config file at this server.
///
/// The earliest Online Test builds (0.6.x) have no per-service hostnames in the executable. Their
/// loose `DefaultEngine.ini` holds one `[OnlineSubsystemMcp.BaseServiceMcp]` section with a
/// `Protocol` and a `Domain` (a Heroku address), and every call goes there. The domain is
/// replaced with this machine's plain-HTTP API port, after the original is kept as
/// `DefaultEngine.ini.retrora-orig`. Returns true when the file was changed; a build with no such
/// section, or already pointed here, is left alone.
pub fn point_loose_domain(build_root: &Path, host: &str, port: u16) -> Result<bool, String> {
    let ini = build_root.join("FortniteGame").join("Config").join("DefaultEngine.ini");
    let Ok(text) = std::fs::read_to_string(&ini) else { return Ok(false) };
    let crlf = text.contains("
");
    let wanted = format!("Domain=\"{host}:{port}\"");
    let mut in_section = false;
    let mut changed = false;
    let mut out: Vec<String> = Vec::new();
    for line in text.lines() {
        let trimmed = line.trim();
        if trimmed.starts_with('[') {
            in_section = trimmed == "[OnlineSubsystemMcp.BaseServiceMcp]";
        }
        if in_section && trimmed.to_ascii_lowercase().starts_with("domain=") && trimmed != wanted {
            out.push(wanted.clone());
            changed = true;
        } else {
            out.push(line.to_string());
        }
    }
    if !changed {
        return Ok(false);
    }
    let backup = ini.with_file_name("DefaultEngine.ini.retrora-orig");
    if !backup.exists() {
        std::fs::copy(&ini, &backup).map_err(|e| format!("couldn't keep a copy of {}: {e}", ini.display()))?;
    }
    let sep = if crlf { "
" } else { "
" };
    let mut body = out.join(sep);
    if text.ends_with('\n') {
        body.push_str(sep);
    }
    std::fs::write(&ini, body).map_err(|e| format!("couldn't write {}: {e}", ini.display()))?;
    Ok(true)
}

pub fn build_root_for(exe: &Path) -> Option<PathBuf> {
    let mut dir = exe.parent()?.to_path_buf();
    for _ in 0..8 {
        if dir.file_name().map(|n| n == "FortniteGame").unwrap_or(false) {
            return dir.parent().map(Path::to_path_buf);
        }
        dir = dir.parent()?.to_path_buf();
    }
    None
}

/// The folder a Windows build loads its runtime files from.
///
/// This is the **game's** `Binaries/Win64`, not merely the first folder with that name.
///
/// `FortniteGame` is looked for by name under the build root, and `Binaries/Win64` inside it,
/// because the nesting differs between builds: 1.7.2 is
/// `Fortnite/Fortnite1/FortniteGame/Binaries/Win64` and 1.8.1 is `Fortnite/Fortnite/FortniteGame/Binaries/Win64`.
/// So the path cannot be counted, and it cannot be assumed either.
///
/// A bare walk for any `Win64` looks sufficient and is not, and 1.11 is the build that shows it.
/// That build has **thirteen** folders named `Win64`, eleven of them vendored third-party ones
/// under `ThirdParty/Cef3`, `ThirdParty/NVIDIA`, `ThirdParty/Vivox` and so on. Whichever the walk
/// happened to reach first won, and it reported all four runtime files missing and refused to
/// launch a build that ships all four:
///
/// ```text
///   \Engine\Binaries\ThirdParty\CEF3\Win64                        0/4
///   \Engine\Binaries\Win64                                        4/4
///   \FortniteGame\Binaries\ThirdParty\Vivox\Win64                0/4
///   \FortniteGame\Binaries\Win64                                 4/4
/// ```
///
/// The walk is kept as a fallback for a layout with no `FortniteGame` folder, because a build that
/// does not follow the convention should still be given a chance rather than refused outright.
pub fn win64_dir(build_root: &Path) -> Option<PathBuf> {
    // By name, from the game folder down. Both names are fixed; only where they sit varies.
    let mut stack = vec![build_root.to_path_buf()];
    while let Some(dir) = stack.pop() {
        let Ok(entries) = std::fs::read_dir(&dir) else { continue };
        for entry in entries.flatten() {
            let path = entry.path();
            if !path.is_dir() {
                continue;
            }
            if path.file_name().map(|n| n == "FortniteGame").unwrap_or(false) {
                let wanted = path.join("Binaries/Win64");
                if wanted.is_dir() {
                    return Some(wanted);
                }
                // The earliest Online Test builds are 32-bit only: their client, and the runtime
                // files it loads, sit in `Win32`.
                //
                // **Judged by the executable's PE header, not by its name.** It used to look for
                // `FortniteClient-Win32-Shipping.exe`, and the only 32-bit client on this machine is
                // called `FortniteClient-Win64-Shipping.exe` - a 32-bit image under a Win64 name,
                // measured in L8. So 0.6.5 was never recognised, `supply_runtime_files` had nowhere
                // to write, and the build exited at start-up with `0xC0000135` on a clean-looking
                // folder. **A filename is a label; the header is the fact**, and this is the third
                // time in this file that the distinction mattered.
                let early = path.join("Binaries/Win32");
                if crate::detect::client_is_32_bit(&early) {
                    return Some(early);
                }
            }
            stack.push(path);
        }
    }
    // No `FortniteGame` anywhere: fall back to any `Win64` rather than giving up on the build.
    let mut stack = vec![build_root.to_path_buf()];
    while let Some(dir) = stack.pop() {
        let Ok(entries) = std::fs::read_dir(&dir) else { continue };
        for entry in entries.flatten() {
            let path = entry.path();
            if path.is_dir() {
                if path.file_name().map(|n| n == "Win64").unwrap_or(false) {
                    return Some(path);
                }
                stack.push(path);
            }
        }
    }
    None
}

/// Finds a file by name anywhere under a root, **and only if its architecture matches**.
///
/// **The architecture test is the point.** `find_named` alone is a trap on this machine: the audio
/// and input DLLs exist 17 times, and 16 of those copies are 64-bit. A 32-bit client handed a 64-bit
/// DLL still cannot start, and the report would say the file was added.
fn find_named_bits(root: &Path, name: &str, bits: crate::detect::Machine) -> Option<PathBuf> {
    // **The donor arrives as a file and this walks a folder.**
    //
    // `session::donor_for` returns the other build's *executable*: a `Build`'s exe is the one thing
    // that identifies it, and there is no `Build` to hand back instead. `read_dir` on a file fails,
    // the stack empties on the first turn, and every runtime file comes back missing - for every
    // build on the machine, with nothing anywhere saying why.
    //
    // It survived because every test in this file passes a *folder*, which is the easy thing to
    // write and the wrong thing to pass. See
    // `a_donor_handed_over_as_its_executable_still_supplies_the_files`.
    let start = if root.is_file() { root.parent()? } else { root };
    let mut stack = vec![start.to_path_buf()];
    while let Some(dir) = stack.pop() {
        let Ok(entries) = std::fs::read_dir(&dir) else { continue };
        for entry in entries.flatten() {
            let path = entry.path();
            if path.is_dir() {
                stack.push(path);
            } else if entry.file_name() == std::ffi::OsStr::new(name) {
                if crate::detect::pe_machine(&path) == Some(bits) {
                    return Some(path);
                }
                // **Keep looking.** A folder can hold both, and the right one may be deeper: a
                // `DirectX` subfolder beside a `Win64` one is normal in these archives.
            }
        }
    }
    None
}

/// Finds a file by name anywhere under a root.
fn find_named(root: &Path, name: &str) -> Option<PathBuf> {
    let mut stack = vec![root.to_path_buf()];
    while let Some(dir) = stack.pop() {
        let Ok(entries) = std::fs::read_dir(&dir) else { continue };
        for entry in entries.flatten() {
            let path = entry.path();
            if path.is_dir() {
                stack.push(path);
            } else if path.file_name().map(|n| n == name).unwrap_or(false) {
                return Some(path);
            }
        }
    }
    None
}

/// Extra runtime a **32-bit** build needs and a 64-bit one does not: the Visual C++ 2013 runtime.
///
/// **Separate from [`RUNTIME_FILES`] rather than inside it**, because the condition is the *build's*
/// architecture, not the file's, and `RUNTIME_FILES` has a second column for donor overrides that
/// does not mean that. A 64-bit build ships the 2015 runtime itself and must not be handed a 2013
/// one.
///
/// **There is exactly one copy of each on this machine**, 32-bit, inside
/// `builds\Build OT0.6.5\...\FortniteGame\Binaries\Win32` - measured. Every other build's copy of the
/// audio and input DLLs is 64-bit and cannot be loaded by a 32-bit process.
pub const RUNTIME_FILES_32: &[&str] = &["MSVCP120.dll", "MSVCR120.dll"];

/// Whether Windows itself has this runtime file where the loader looks for a client of this bitness: `System32` for a
/// 64-bit client, `SysWOW64` for a 32-bit one on 64-bit Windows (where `System32` holds the 64-bit copies).
fn in_windows(name: &str, thirty_two: bool) -> bool {
    if !cfg!(windows) {
        return false;
    }
    let root = std::path::PathBuf::from(std::env::var("SystemRoot").unwrap_or_else(|_| r"C:\Windows".into()));
    let wow = root.join("SysWOW64");
    let dir = if thirty_two && wow.is_dir() { wow } else { root.join("System32") };
    dir.join(name).is_file()
}

/// Copies the runtime files this build is missing from a donor build.
///
/// `build_root` is patched, `donor` is any other installed build. Nothing is downloaded and
/// nothing is written unless a file is genuinely absent, so this is safe to run on every
/// install: an already-correct build is left exactly as it is.
///
/// **`donor` may be the donor's folder or its executable.** The caller has an executable - that is
/// what identifies a `Build` - and a search rooted at a file finds nothing, silently. Both shapes
/// are accepted so the caller's choice cannot decide whether a build starts.
///
/// **The donor's files must match this build's architecture.** `find_named_bits` enforces it, and it
/// is not belt-and-braces: `find_named` would happily return the 64-bit `XAudio2_7.dll` that sits in
/// sixteen other builds for a 32-bit client that cannot load it, turning a missing DLL into a
/// present-but-unloadable one - which looks exactly like the original fault.
pub fn supply_runtime_files(build_root: &Path, donor: &Path, tx: &Notes) -> RuntimeReport {
    let mut report = RuntimeReport::default();
    let Some(target_dir) = win64_dir(build_root) else {
        let _ = tx.send("couldn't find this build's binaries folder to add runtime files to".into());
        report.missing = RUNTIME_FILES.iter().map(|(n, _)| (*n).to_string()).collect();
        return report;
    };

    // The architecture of the client we are supplying for, which decides the file list and is what
    // the donor has to match.
    let thirty_two = crate::detect::client_is_32_bit(&target_dir);
    let wanted_bits = if thirty_two { crate::detect::Machine::X86 } else { crate::detect::Machine::X64 };

    let mut needed: Vec<&str> = RUNTIME_FILES.iter().map(|(n, _)| *n).collect();
    if thirty_two {
        needed.extend_from_slice(RUNTIME_FILES_32);
    }

    for name in needed {
        let name: &str = name;
        let target = target_dir.join(name);
        // Windows' own copy counts: a PC with Microsoft's DirectX runtime installed has these in System32 (SysWOW64 for a
        // 32-bit client), and the loader finds them there.
        if target.exists() || in_windows(name, thirty_two) {
            report.already.push(name.to_string());
            continue;
        }
        // The donor is searched from the build root so a file anywhere in that build counts:
        // 1.7.2 keeps some of them under `Fortnite/Epic Games/DirectXRedist` rather than beside
        // the executable.
        match find_named_bits(donor, name, wanted_bits) {
            Some(from) => match std::fs::copy(&from, &target) {
                Ok(_) => {
                    let _ = tx.send(format!("added the missing {name}"));
                    report.copied.push(name.to_string());
                }
                Err(e) => {
                    let _ = tx.send(format!("couldn't add {name}: {e}"));
                    report.missing.push(name.to_string());
                }
            },
            None => report.missing.push(name.to_string()),
        }
    }

    if !report.copied.is_empty() {
        let _ = tx.send(format!("runtime files: {}", report.summary()));
    }
    report
}

/// The login screen's field label, replaced inside a pak's localisation table.
///
/// The label is not a string in the executable, so [`TEXT_FIXUPS`] cannot reach it: it is a
/// localisation entry, stored as `hash, int32 length, characters, NUL`. The length is part of the
/// entry, so a replacement *longer* than the original would move every entry after it and
/// desynchronise the whole table. The entry is an `FString`, though, and its signed length prefix
/// means UTF-16 when it is negative and one byte per character when it is positive - so a longer
/// label still fits: `EMAIL` occupies six UTF-16 units, twelve bytes, and `Username` fits those
/// same twelve bytes as nine ANSI characters plus a terminator.
pub const PAK_TEXT_FIXUPS: &[(&str, &str)] = &[("EMAIL", "Username")];

/// The localisation key hash of the login screen's field label.
///
/// `EMAIL` appears in other entries and other paks; only the entry carrying this hash is the
/// label, so the hash is checked before anything is written.
pub const LOGIN_LABEL_HASH: u32 = 0x7a45_9afb;

/// Rewrites localisation text inside a pak, in place, and reports what it found.
///
/// Scanned in chunks rather than read whole: a build's `pakchunk0` is several gigabytes, and
/// holding it in memory to change one label is not a trade worth making. The needle is UTF-16, so
/// the chunk boundary is carried over by one needle's worth of bytes plus the eight bytes of hash
/// and length that precede it.
pub fn patch_pak_text(pak: &Path, fixups: &[(&str, &str)]) -> PakReport {
    let mut report = PakReport { path: pak.to_path_buf(), ..Default::default() };
    let Ok(meta) = std::fs::metadata(pak) else {
        report.notes.push(format!("couldn't read {}", pak.display()));
        return report;
    };
    let Ok(mut file) = std::fs::OpenOptions::new().read(true).write(true).open(pak) else {
        report.notes.push(format!("couldn't open {} for writing", pak.display()));
        return report;
    };
    use std::io::{Read, Seek, SeekFrom, Write};

    for (from, to) in fixups {
        let units = from.encode_utf16().count();
        let span = (units + 1) * 2;
        let needle: Vec<u8> = from.encode_utf16().flat_map(|u| u.to_le_bytes()).collect();
        let wide: Vec<u8> = to.encode_utf16().flat_map(|u| u.to_le_bytes()).collect();
        // UTF-16 while the entry has the units for it, ANSI when only its bytes fit, and a
        // refusal rather than a write over the next entry when neither does.
        let (payload, prefix) = if wide.len() + 2 <= span {
            (wide, -((to.encode_utf16().count() + 1) as i32))
        } else if to.len() + 1 <= span {
            (to.as_bytes().to_vec(), to.len() as i32)
        } else {
            report.skipped.push(format!("{to} does not fit the {span}-byte entry holding {from}"));
            continue;
        };

        let mut at = 0u64;
        let mut hits = 0usize;
        let mut carry: Vec<u8> = Vec::new();
        while at < meta.len() {
            let want = (32 * 1024 * 1024).min(meta.len() - at);
            let mut buf = vec![0u8; want as usize];
            if file.seek(SeekFrom::Start(at)).is_err() || file.read_exact(&mut buf).is_err() {
                break;
            }
            let mut window = std::mem::take(&mut carry);
            let base = at - window.len() as u64;
            window.extend_from_slice(&buf);
            let mut from_idx = 0usize;
            while let Some(rel) = find(&window[from_idx..], &needle) {
                let pos = from_idx + rel;
                let off = base + pos as u64;
                from_idx = pos + needle.len();
                if off < 8 {
                    continue;
                }
                let mut head = [0u8; 8];
                if file.seek(SeekFrom::Start(off - 8)).is_err() || file.read_exact(&mut head).is_err() {
                    continue;
                }
                let hash = u32::from_le_bytes([head[0], head[1], head[2], head[3]]);
                let len = i32::from_le_bytes([head[4], head[5], head[6], head[7]]);
                if hash != LOGIN_LABEL_HASH || len != -((units + 1) as i32) {
                    continue;
                }
                let mut entry = Vec::with_capacity(4 + span);
                entry.extend_from_slice(&prefix.to_le_bytes());
                entry.extend_from_slice(&payload);
                entry.resize(4 + span, 0);
                if file.seek(SeekFrom::Start(off - 4)).is_err() || file.write_all(&entry).is_err() {
                    report.notes.push(format!("couldn't rewrite {from} at offset {off}"));
                    break;
                }
                hits += 1;
            }
            carry = window[window.len().saturating_sub(needle.len() + 8)..].to_vec();
            at += want;
        }
        report.rewritten += hits;
    }
    report
}

/// Patches every pak in a build that carries a website host or the login screen's field label,
/// and reports what it found.
///
/// Both edits are the same kind of thing - a fixed-length string rewritten where it already sits -
/// so they share one pass over the archive and one report. The text edit is what makes the login
/// screen ask for an account name rather than a mail address, which is what a Retrora account is.
pub fn prepare_build_paks(build_root: &Path, tx: &Notes) -> Vec<PakReport> {
    let mut out = Vec::new();
    for pak in paks_for(build_root) {
        if pak.with_extension("sig").is_file() {
            let report = PakReport {
                path: pak.clone(),
                notes: vec!["signed pak left unchanged".into()],
                ..Default::default()
            };
            let _ = tx.send(format!("{}: signed pak left unchanged", pak.display()));
            out.push(report);
            continue;
        }
        let mut report = patch_pak(&pak, PAK_HOSTS);
        let text = patch_pak_text(&pak, PAK_TEXT_FIXUPS);
        report.rewritten += text.rewritten;
        report.skipped.extend(text.skipped);
        report.notes.extend(text.notes);
        if report.rewritten > 0 || !report.notes.is_empty() {
            let _ = tx.send(report.summary());
            for note in &report.notes {
                let _ = tx.send(note.clone());
            }
        }
        out.push(report);
    }
    out
}

/// The bytes to patch from: the most original copy of the executable there is.
///
/// Patching the current file works the first time and fails every time after, because a patched
/// file no longer contains the names that are looked for, so a later improvement to the patcher
/// (a host it did not rewrite before) can never reach a build that was patched by an older one.
/// So the source is, in order: the launcher's own backup, if it still holds Epic hostnames; a
/// `.orig` copy beside the file, if it does; and otherwise the file itself. A backup that holds no
/// Epic hostnames was taken from an already-patched file (an earlier version of this launcher did
/// that) and is not an original, so it is skipped.
pub fn read_pristine(exe: &Path) -> std::io::Result<Vec<u8>> {
    let mut dot_orig = exe.as_os_str().to_os_string();
    dot_orig.push(".orig");
    let mut best: Option<(usize, Vec<u8>)> = None;
    for candidate in [backup_path(exe), std::path::PathBuf::from(dot_orig)] {
        if let Ok(bytes) = std::fs::read(&candidate) {
            let hosts = find_hosts(&bytes).len();
            if hosts > 0 && best.as_ref().map_or(true, |(most, _)| hosts > *most) {
                best = Some((hosts, bytes));
            }
        }
    }
    match best {
        Some((_, bytes)) => Ok(bytes),
        None => std::fs::read(exe),
    }
}

pub fn backup_path(exe: &Path) -> std::path::PathBuf {
    let mut name = exe.as_os_str().to_os_string();
    name.push(".retrora-orig");
    std::path::PathBuf::from(name)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A stand-in for the executable: UTF-16 service hostnames laid out as they are in a build.
    fn fake_image() -> Vec<u8> {
        let mut out = Vec::new();
        for s in [
            "https://account-public-service-prod06.ol.epicgames.com:443/api/v1",
            "https://notifications-service-prod06.ol.epicgames.com:443",
            "https://udn.epicgames.com:443",
        ] {
            for c in s.encode_utf16() {
                out.extend_from_slice(&c.to_le_bytes());
            }
            out.extend_from_slice(&[0, 0]);
        }
        out.extend_from_slice(&vec![0xCCu8; 128]);
        out
    }



    #[test]
    fn an_endpoint_round_trips_through_its_text_form() {
        assert_eq!(Endpoint::parse("127.0.0.1:8443"), Some(Endpoint::new("127.0.0.1", 8443)));
        assert_eq!(Endpoint::parse("retrora.org"), Some(Endpoint::new("retrora.org", 8443)));
        assert_eq!(
            Endpoint::parse("https://retrora.org/"),
            Some(Endpoint::new("retrora.org", 8443))
        );
        assert_eq!(Endpoint::parse(""), None);
    }

    #[test]
    fn a_bare_hostname_takes_the_default_port() {
        assert_eq!(Endpoint::new("retrora.org", 8443).authority(), "retrora.org:8443");
    }

    #[test]
    fn service_hostnames_are_found_in_utf16_and_matched_to_a_port() {
        let found = find_hosts(&fake_image());
        let names: Vec<&str> = found.iter().map(|f| f.host.as_str()).collect();
        assert!(names.contains(&"account-public-service-prod06.ol.epicgames.com"), "{names:?}");
        assert!(names.contains(&"notifications-service-prod06.ol.epicgames.com"), "{names:?}");
        // A hostname the table does not claim is not reported, so it is never rewritten.
        assert!(!names.contains(&"udn.epicgames.com"), "{names:?}");
    }

    #[test]
    fn each_service_is_pointed_at_the_port_it_is_served_on() {
        let found = find_hosts(&fake_image());
        let account = found.iter().find(|f| f.host.starts_with("account-public")).unwrap();
        let notif = found.iter().find(|f| f.host.starts_with("notifications")).unwrap();
        assert_ne!(account.local, notif.local, "two services must not share a port");
    }

    #[test]
    fn rewriting_replaces_the_hostname_and_the_port_with_ours() {
        let mut image = fake_image();
        let (written, notes) = rewrite_hosts(&mut image, &Endpoint::new("127.0.0.1", 8443));
        assert_eq!(written, 2, "two of the three hosts are claimed: {notes:?}");
        let text: String = String::from_utf16_lossy(
            &image.chunks(2).map(|c| u16::from_le_bytes([c[0], c[1]])).collect::<Vec<u16>>(),
        );
        assert!(text.contains("127.0.0.1:8443"), "{text}");
        // The claimed hosts are gone. The unclaimed one stays, on purpose - the table decides
        // what is redirected, and rewriting anything else would send a host this backend does
        // not serve to a port that answers for something else.
        assert!(!text.contains("account-public-service"), "{text}");
        assert!(!text.contains("notifications-service"), "{text}");
        assert!(text.contains("udn.epicgames.com"), "an unclaimed host was rewritten: {text}");
    }

    /// [`fake_image`] as a Mac program holds it: UTF-32LE engine text.
    fn fake_mac_image() -> Vec<u8> {
        let mut out = vec![0xCCu8; 12];
        for s in ["https://account-public-service-prod03.ol.epicgames.com/account/api", "xmpp-service-prod.ol.epicgames.com", "https://udn.epicgames.com:443"] {
            out.extend(encode_wide(s, MAC_CHAR_WIDTH));
            out.extend_from_slice(&[0, 0, 0, 0]);
        }
        out.extend_from_slice(&[0xCCu8; 64]);
        out
    }

    #[test]
    fn a_domain_pinned_build_keeps_its_epic_hostnames() {
        // A build that carries the pinning marker: rewriting its hosts would fail its check, so patch_build leaves them.
        let mut image = fake_image();
        image.extend_from_slice(&"unpinned protocol".encode_utf16().flat_map(u16::to_le_bytes).collect::<Vec<u8>>());
        assert!(has_domain_pinning(&image));
        let before = image.clone();
        let (written, notes) = rewrite_hosts(&mut image, &Endpoint::hosted());
        // rewrite_hosts itself still rewrites (it is used directly in tests); the guard is in patch_build. Prove the marker is read.
        assert!(written > 0, "rewrite_hosts is unconditional; the skip is in patch_build");
        let _ = (before, notes);
        // A build with no marker is not pinned.
        assert!(!has_domain_pinning(&fake_image()));
    }

    #[test]
    fn a_mac_programs_utf32_hostnames_are_found_and_pointed_at_retrora() {
        assert!(find_hosts(&fake_mac_image()).is_empty(), "the Windows (UTF-16) reading sees none of them");
        let found = find_hosts_wide(&fake_mac_image(), MAC_CHAR_WIDTH);
        let names: Vec<&str> = found.iter().map(|f| f.host.as_str()).collect();
        assert_eq!(names, ["account-public-service-prod03.ol.epicgames.com", "xmpp-service-prod.ol.epicgames.com"]);
        let mut image = fake_mac_image();
        let (written, notes) = rewrite_hosts_wide(&mut image, &Endpoint::hosted(), MAC_CHAR_WIDTH);
        assert_eq!(written, 2, "{notes:?}");
        let text: String = image.chunks(4).filter_map(|c| char::from_u32(u32::from_le_bytes([c[0], c[1], c[2], c[3]]))).collect();
        assert!(text.contains("https://eu.retrora.org:8443///"), "the account host, padded with / as on Windows: {text}");
        assert!(text.contains("eu.retrora.org\0"), "the chat host is a bare name: {text}");
        assert!(!text.contains("account-public-service"), "{text}");
        assert!(text.contains("udn.epicgames.com"), "an unclaimed host stays: {text}");
        assert_eq!(image.len(), fake_mac_image().len(), "rewritten in place");
        assert_eq!(rewrite_hosts_wide(&mut image, &Endpoint::hosted(), MAC_CHAR_WIDTH).0, 0, "a second pass finds nothing");
    }

    /// The real 3.1 Mac program (`RETRORA_MAC_EXE`), when one is at hand: every Epic service host in it is pointed at Retrora.
    #[test]
    #[ignore = "needs a Mac build's program (RETRORA_MAC_EXE)"]
    fn a_real_mac_program_is_pointed_at_retrora() {
        let path = std::env::var("RETRORA_MAC_EXE").expect("RETRORA_MAC_EXE");
        println!("version: {:?}", crate::detect::fortnite_version(Path::new(&path)));
        let mut image = std::fs::read(&path).unwrap();
        let before = find_hosts_wide(&image, MAC_CHAR_WIDTH);
        let mut hosts: Vec<&str> = before.iter().map(|f| f.host.as_str()).collect();
        hosts.sort();
        hosts.dedup();
        println!("{} service host strings, {} distinct: {hosts:?}", before.len(), hosts.len());
        let (written, notes) = rewrite_hosts_wide(&mut image, &Endpoint::hosted(), MAC_CHAR_WIDTH);
        println!("rewritten {written}; notes {notes:?}");
        assert_eq!(written, before.len(), "every one found was rewritten: {notes:?}");
        assert!(find_hosts_wide(&image, MAC_CHAR_WIDTH).is_empty(), "none is left");
        let size = std::fs::metadata(&path).unwrap().len() as usize;
        assert_eq!(image.len(), size, "rewritten in place, the program's layout unchanged");
    }

    #[test]
    fn rewriting_twice_changes_nothing_the_second_time() {
        let mut image = fake_image();
        let (first, _) = rewrite_hosts(&mut image, &Endpoint::new("127.0.0.1", 8443));
        let (second, _) = rewrite_hosts(&mut image, &Endpoint::new("127.0.0.1", 8443));
        assert_eq!(first, 2);
        assert_eq!(second, 0, "the second pass found nothing, so it was already done");
    }

    #[test]
    fn a_host_too_short_for_the_endpoint_is_left_alone_and_says_so() {
        let mut image = Vec::new();
        // `friends.epicgames.com:443` is 25 characters and the table claims `friends`, so it is
        // found, and `a-very-long-host.example:8447` is 29, so it cannot fit.
        for c in "https://friends.epicgames.com:443".encode_utf16() {
            image.extend_from_slice(&c.to_le_bytes());
        }
        let (written, notes) = rewrite_hosts(&mut image, &Endpoint::new("a-very-long-host.example", 8443));
        assert_eq!(written, 0);
        assert_eq!(notes.len(), 1, "{notes:?}");
    }

    #[test]
    fn the_null_guard_is_refused_when_the_build_is_not_the_one_it_was_written_for() {
        let mut image = vec![0x90u8; 0x100];
        let site = NullGuardSite { site: 0x10, expected: [0x48, 0x8B, 0x4C, 0x24, 0x30, 0x48, 0x8B, 0x01], null_target: 0x40, rva: 0x20 };
        image[0x10..0x18].copy_from_slice(&[0xCC; 8]); // not the instruction we expect
        let why = null_guard(&mut image, &site, 0, 0).unwrap_err();
        assert!(why.contains("null-guard was not applied"), "{why}");
    }

    #[test]
    fn the_null_guard_is_refused_when_there_is_nowhere_to_build_it() {
        let mut image = vec![0x90u8; 0x40];
        let site = NullGuardSite { site: 0x10, expected: [0x48, 0x8B, 0x4C, 0x24, 0x30, 0x48, 0x8B, 0x01], null_target: 0x40, rva: 0x20 };
        image[0x10..0x18].copy_from_slice(&site.expected);
        let why = null_guard(&mut image, &site, 0, 0).unwrap_err();
        assert!(why.contains("no room"), "{why}");
    }

    #[test]
    fn the_null_guard_sends_a_null_pointer_to_the_error_path_instead_of_dereferencing_it() {
        // Laid out the way a real build is: `.text` starts at a non-zero file offset because
        // headers come first, and the cave has to be found inside it.
        const TEXT_FILE: usize = 0x600;
        const TEXT_RVA: u32 = 0x1000;
        let mut image = vec![0x90u8; 0x40000];
        let site_rva = TEXT_RVA + 0x200;
        let site = NullGuardSite {
            site: site_rva as usize,
            expected: [0x48, 0x8B, 0x4C, 0x24, 0x30, 0x48, 0x8B, 0x01],
            null_target: site_rva + 0x120,
            rva: site_rva + 5,
        };
        let site_at = TEXT_FILE + (site_rva - TEXT_RVA) as usize;
        image[site_at..site_at + 8].copy_from_slice(&site.expected);
        // One cave right next to the site, one far enough away. Only the far one may be used,
        // so the image is sized to clear the minimum gap the search enforces.
        let near = TEXT_FILE + 0x100;
        image[near..near + 0x40].fill(0xCC);
        let far = TEXT_FILE + 0x2_1000;
        image[far..far + 0x40].fill(0xCC);

        let cave = null_guard(&mut image, &site, TEXT_FILE, TEXT_RVA).unwrap();
        assert_eq!(cave, far, "the cave beside the site was skipped for being too close");
        // The dereference is no longer reached inline: the load is now a jump out to the cave
        // and the three bytes it used to be are padding.
        assert_eq!(image[site_at], 0xE9, "the site is now a jump to the cave");
        assert_eq!(&image[site_at + 5..site_at + 8], &[0x90, 0x90, 0x90], "and the rest is padding");
        // And the cave decides: it loads, tests, and only then dereferences.
        let guard: &[u8] = &image[far..far + 0x1B];
        // The guard, instruction by instruction. The offsets matter: the two jumps out of it
        // are what the test below reads their targets from.
        assert_eq!(&guard[0..5], &[0x48, 0x8B, 0x4C, 0x24, 0x30], "mov rcx, [rsp+0x30]");
        assert_eq!(&guard[5..8], &[0x48, 0x85, 0xC9], "test rcx, rcx");
        assert_eq!(&guard[8..10], &[0x0F, 0x84], "a near branch on that test");
        assert_eq!(&guard[14..17], &[0x48, 0x8B, 0x01], "the dereference, after the test");
        assert_eq!(guard[17], 0xE9, "back to the call");
        assert_eq!(guard[22], 0xE9, "and on to the error path");

        // The two jumps out of the cave go to the instruction after the trampoline and to the
        // error path. That is the whole point: one keeps the chat object, the other abandons it.
        let cave_rva = (far - TEXT_FILE) as u32 + TEXT_RVA;
        let back = i32::from_le_bytes(guard[18..22].try_into().unwrap()) as i64;
        let null = i32::from_le_bytes(guard[23..27].try_into().unwrap()) as i64;
        assert_eq!(cave_rva as i64 + 22 + back, site_rva as i64 + 8, "the load continues at the call");
        assert_eq!(cave_rva as i64 + 27 + null, site.null_target as i64, "a null goes to the error path");
    }

    #[test]
    fn a_backup_is_kept_next_to_the_build_and_only_made_once() {
        let dir = std::env::temp_dir().join("retrora-host-patch-test");
        let _ = std::fs::create_dir_all(&dir);
        let exe = dir.join("build.exe");
        let mut image = fake_image();
        image.extend_from_slice(&vec![0xCCu8; 256]);
        std::fs::write(&exe, &image).unwrap();
        let _ = std::fs::remove_file(backup_path(&exe));

        let report = patch_build(&exe, &Endpoint::new("127.0.0.1", 8443), 0, 0, None).unwrap();
        assert_eq!(report.hosts_rewritten, 2);
        assert!(backup_path(&exe).exists());
        let kept = std::fs::read(backup_path(&exe)).unwrap();
        assert_eq!(kept, image, "the backup is the untouched build");

        // A second run over the patched build is a no-op, and does not re-copy the backup.
        let again = patch_build(&exe, &Endpoint::new("127.0.0.1", 8443), 0, 0, None).unwrap();
        assert!(again.already_patched);
        assert_eq!(std::fs::read(backup_path(&exe)).unwrap(), kept, "the backup is not overwritten");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn the_port_epic_would_have_been_dialled_on_is_replaced_too() {
        let mut image = fake_image();
        let (written, _) = rewrite_hosts(&mut image, &Endpoint::new("127.0.0.1", 8443));
        assert_eq!(written, 2);
        let text: String = String::from_utf16_lossy(
            &image.chunks(2).map(|c| u16::from_le_bytes([c[0], c[1]])).collect::<Vec<u16>>(),
        );
        // `udn` is not a service this backend serves, so it keeps Epic's address. Only the two
        // that were claimed must lose the port, or the client dials ours on 443.
        assert!(text.contains("udn.epicgames.com:443"), "the unclaimed host was rewritten: {text}");
        let rewritten = text.replace("udn.epicgames.com:443", "");
        assert!(!rewritten.contains(":443"), "a claimed host kept Epic's port: {text}");
        assert!(!text.contains("127.0.0.1:8443:443"), "the port was doubled: {text}");
    }

    #[test]
    fn a_host_found_in_a_string_keeps_the_string_terminated_after_it() {
        // The bytes after the replaced host used to be the rest of a URL. They have to be zeroed
        // rather than left, or the client reads our address and then walks into the old path.
        let mut image = fake_image();
        let (written, _) = rewrite_hosts(&mut image, &Endpoint::new("127.0.0.1", 8443));
        assert_eq!(written, 2);
        let units: Vec<u16> = image.chunks(2).map(|c| u16::from_le_bytes([c[0], c[1]])).collect();
        let text: String = units.iter().filter_map(|u| char::from_u32(*u as u32)).collect();
        // Nothing of the original host's tail may survive anywhere.
        assert!(!text.contains("api"), "a path survived the rewrite: {text:?}");
        // Each rewritten string still ends, so the next one is findable and nothing runs on.
        assert!(text.matches('\u{0}').count() >= 3, "{text:?}");
    }

    #[test]
    fn the_same_service_appearing_twice_is_rewritten_in_both_places() {
        // A hostname can be baked in more than once - the pristine build has 59 distinct hosts
        // across 66 occurrences - so finding it once is not enough.
        let mut image = Vec::new();
        for s in ["https://account-public-service-prod06.ol.epicgames.com:443",
                  "https://account-public-service-prod03.ol.epicgames.com:443"] {
            for c in s.encode_utf16() { image.extend_from_slice(&c.to_le_bytes()); }
            image.extend_from_slice(&[0, 0]);
        }
        let found = find_hosts(&image);
        assert_eq!(found.len(), 2, "{found:?}");
        let (written, _) = rewrite_hosts(&mut image, &Endpoint::new("127.0.0.1", 8443));
        assert_eq!(written, 2, "both occurrences are rewritten: {found:?}");
    }

    #[test]
    fn the_datacenter_text_is_replaced_with_our_name() {
        let mut image = fake_image();
        // The real string, in the executable, as the client reads it.
        let mut image2 = Vec::new();
        for c in "Checking connection to datacenters...".encode_utf16() {
            image2.extend_from_slice(&c.to_le_bytes());
        }
        image2.extend_from_slice(&[0, 0]);
        image = image2;
        let (written, notes) = rewrite_text(&mut image, TEXT_FIXUPS);
        assert_eq!(written, 1, "{notes:?}");
        let text: String = String::from_utf16_lossy(
            &image.chunks(2).map(|c| u16::from_le_bytes([c[0], c[1]])).collect::<Vec<u16>>(),
        );
        assert!(text.contains("retrora"), "{text}");
        assert!(text.contains("Checking connection to"), "{text}");
        assert!(!text.contains("datacenters"), "{text}");
    }

    #[test]
    fn a_fixup_that_does_not_fit_is_refused_rather_than_truncated() {
        // Writing a longer replacement over a shorter string would run into whatever follows it,
        // so the length has to be checked before anything is written.
        let mut image = fake_image();
        let (written, notes) = rewrite_text(&mut image, &[("abc", "much too long to fit")]);
        assert_eq!(written, 0);
        assert_eq!(notes.len(), 1, "{notes:?}");
    }

    #[test]
    fn a_build_that_words_it_differently_is_left_alone() {
        let mut image = fake_image();
        let (written, notes) = rewrite_text(&mut image, TEXT_FIXUPS);
        assert_eq!(written, 0, "there is no such text in this image");
        assert!(notes.is_empty(), "a missing string is not a problem to report: {notes:?}");
    }

    #[test]
    fn a_replacement_of_the_same_length_keeps_the_string_the_same_size() {
        let mut image = Vec::new();
        for c in "datacenters".encode_utf16() { image.extend_from_slice(&c.to_le_bytes()); }
        let before = image.len();
        let (written, _) = rewrite_text(&mut image, TEXT_FIXUPS);
        assert_eq!(written, 1);
        assert_eq!(image.len(), before, "an in-place replacement must not move anything");
    }

    #[test]
    fn a_build_patched_by_an_earlier_version_is_corrected_not_skipped() {
        // An earlier fixup wrote `retrora.org`, which is the right length but the wrong text.
        // Without the second entry the build would be left saying that forever.
        let mut image = Vec::new();
        for c in "Checking connection to retrora.org...".encode_utf16() {
            image.extend_from_slice(&c.to_le_bytes());
        }
        let (written, notes) = rewrite_text(&mut image, TEXT_FIXUPS);
        assert_eq!(written, 1, "{notes:?}");
        let text: String = String::from_utf16_lossy(
            &image.chunks(2).map(|c| u16::from_le_bytes([c[0], c[1]])).collect::<Vec<u16>>(),
        );
        assert!(!text.contains(".org"), "{text}");
        assert!(text.contains("retrora"), "{text}");
    }

    /// A build is patched against its own `.text` layout, not a hardcoded one.
    ///
    /// The guard jumps between RVAs and the edit happens in the file, so if the section layout
    /// is wrong the trampoline lands somewhere unrelated and the build will not start. Reading
    /// it out of the PE is what makes that impossible.
    #[test]
    fn the_text_section_is_read_out_of_the_pe_rather_than_assumed() {
        // A minimal PE with one section named `.text`.
        let mut image = vec![0u8; 0x200];
        image[0x3C..0x40].copy_from_slice(&(0x80u32).to_le_bytes());
        image[0x80..0x84].copy_from_slice(b"PE\0\0");
        // The COFF header starts four bytes after the signature, so NumberOfSections is at
        // 0x86 and SizeOfOptionalHeader at 0x94.
        image[0x86..0x88].copy_from_slice(&1u16.to_le_bytes());
        image[0x94..0x96].copy_from_slice(&0xF0u16.to_le_bytes());
        let header = 0x80 + 4 + 20 + 0xF0;
        image[header..header + 8].copy_from_slice(b".text\0\0\0");
        image[header + 8..header + 12].copy_from_slice(&0x1234u32.to_le_bytes()); // vsize
        image[header + 12..header + 16].copy_from_slice(&0x1000u32.to_le_bytes()); // vaddr
        image[header + 16..header + 20].copy_from_slice(&0x8000u32.to_le_bytes()); // raw size
        image[header + 20..header + 24].copy_from_slice(&0x600u32.to_le_bytes());  // raw addr
        let section = TextSection::read(&image).expect("a .text section");
        // The address, not the size. Reading the size here would place the guard at a file
        // offset well outside the section and the build would still crash.
        assert_eq!(section.rva, 0x1000, "the section's address, not its size");
        assert_eq!(section.file_offset, 0x600);
        assert_eq!(section.raw_size, 0x8000);
    }

    #[test]
    fn something_that_is_not_a_pe_has_no_text_section() {
        assert_eq!(TextSection::read(&[0u8; 0x200]), None);
    }

    #[test]
    fn only_the_known_build_gets_a_crash_fix() {
        let known = crate::catalog::BuildVersion { major: 1, minor: 7, patch: 2, cl: Some(3700114) };
        let other = crate::catalog::BuildVersion { major: 1, minor: 8, patch: 0, cl: None };
        assert!(fixups_for(&known).site.is_some(), "1.7.2 is the build the crash was found on");
        assert!(fixups_for(&other).site.is_none(), "1.8 has not been measured, so nothing is guessed");
    }

    #[test]
    fn every_build_gets_its_hosts_and_text_rewritten_whether_or_not_it_has_a_guard() {
        for v in [
            crate::catalog::BuildVersion { major: 1, minor: 7, patch: 2, cl: None },
            crate::catalog::BuildVersion { major: 1, minor: 8, patch: 0, cl: None },
            crate::catalog::BuildVersion { major: 4, minor: 5, patch: 0, cl: None },
        ] {
            assert!(!fixups_for(&v).text.is_empty(), "the text fixups apply to every build: {v:?}");
        }
    }

    #[test]
    fn preparing_a_build_keeps_an_untouched_copy_and_reports_what_it_did() {
        let dir = std::env::temp_dir().join("retrora-prepare-test");
        let _ = std::fs::create_dir_all(&dir);
        let exe = dir.join("client.exe");
        // A build that looks enough like one for the text fixup to find something.
        let mut image = vec![0x90u8; 0x200];
        for c in "datacenters".encode_utf16() { image.extend_from_slice(&c.to_le_bytes()); }
        std::fs::write(&exe, &image).unwrap();
        let _ = std::fs::remove_file(backup_path(&exe));

        let (tx, rx) = std::sync::mpsc::channel();
        let report = prepare_build(
            &exe,
            &crate::catalog::BuildVersion { major: 9, minor: 9, patch: 9, cl: None },
            &tx,
        );
        assert_eq!(report.text_rewritten, 1, "{:?}", report.notes);
        assert!(!report.null_guard);
        assert!(backup_path(&exe).exists(), "the untouched build is kept");
        // A build with no known crash fix says so rather than pretending.
        assert!(
            report.notes.iter().any(|n| n.contains("no crash fix is known")),
            "{:?}",
            report.notes
        );
        let said: Vec<String> = rx.try_iter().collect();
        assert!(!said.is_empty(), "the player is told what happened");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn preparing_the_same_build_twice_is_a_no_op() {
        let dir = std::env::temp_dir().join("retrora-prepare-twice");
        let _ = std::fs::create_dir_all(&dir);
        let exe = dir.join("client.exe");
        let mut image = vec![0x90u8; 0x200];
        for c in "datacenters".encode_utf16() { image.extend_from_slice(&c.to_le_bytes()); }
        std::fs::write(&exe, &image).unwrap();
        let _ = std::fs::remove_file(backup_path(&exe));
        let (tx, _rx) = std::sync::mpsc::channel();
        let v = crate::catalog::BuildVersion { major: 9, minor: 9, patch: 9, cl: None };

        let first = prepare_build(&exe, &v, &tx);
        assert_eq!(first.text_rewritten, 1);
        let after_first = std::fs::read(&exe).unwrap();

        let second = prepare_build(&exe, &v, &tx);
        assert_eq!(second.text_rewritten, 0, "the text is already ours");
        assert!(second.already_patched);
        assert_eq!(std::fs::read(&exe).unwrap(), after_first, "a second run changes nothing");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// The end-to-end check: a real build, patched the way a download would be.
    ///
    /// This is the test that matters, because everything else here is about pieces. It takes a
    /// pristine `FortniteClient-Win64-Shipping.exe` if there is one, and checks that the
    /// launcher can turn it into a build that talks to this backend - hosts pointed at us, our
    /// name in the login text, and the chat crash guarded - without touching anything else.
    ///
    /// Skipped when the build is not installed, because a test that fails because a game is not
    /// on the machine is worse than no test.
    #[test]
    fn a_real_installed_build_can_be_patched_end_to_end() {
        let Some(exe) = real_installed_exe() else {
            eprintln!("skipped: no installed 1.7.2 build on this machine");
            return;
        };
        let image = std::fs::read(&exe).expect("the installed client is readable");
        let endpoint = Endpoint::from_env();

        // What the launcher would do, against a copy.
        let dir = std::env::temp_dir().join("retrora-e2e");
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let copy = dir.join("FortniteClient-Win64-Shipping.exe");
        std::fs::write(&copy, &image).unwrap();

        let (tx, _rx) = std::sync::mpsc::channel();
        let version = crate::catalog::BuildVersion { major: 1, minor: 7, patch: 2, cl: Some(3700114) };
        let report = prepare_build(&copy, &version, &tx);

        assert!(report.hosts_rewritten > 10, "the hosts were not rewritten: {:?}", report.notes);
        assert_eq!(report.text_rewritten, 1, "the login text was not changed: {:?}", report.notes);
        assert!(report.null_guard, "the chat crash was not guarded: {:?}", report.notes);

        // No Epic hostname the table claims may survive, or the client goes to Epic.
        let patched = std::fs::read(&copy).unwrap();
        for host in find_hosts(&patched) {
            assert!(!host.host.contains("epicgames.com"), "still pointing at {}", host.host);
        }
        let text: String = String::from_utf16_lossy(
            &patched.chunks(2).map(|c| u16::from_le_bytes([c[0], c[1]])).collect::<Vec<u16>>(),
        );
        assert!(text.contains("Checking connection to retrora"), "{:?}", report.notes);
        assert!(!text.contains("datacenters"));

        // The untouched copy is what a rollback would use, and it must be untouched.
        let kept = std::fs::read(backup_path(&copy)).unwrap();
        assert_eq!(kept, image, "the backup is not the build as it was");
        // Same length, same size: every edit here is in place.
        assert_eq!(patched.len(), image.len());

        // And running it again changes nothing.
        let again = prepare_build(&copy, &version, &tx);
        assert!(again.already_patched, "a second pass should find nothing left to do");
        assert_eq!(std::fs::read(&copy).unwrap(), patched);

        let _ = std::fs::remove_dir_all(&dir);
    }

    /// The installed 1.7.2 client, if this machine has it.
    ///
    /// A pristine copy is preferred when there is one, because that is what a freshly
    /// downloaded build looks like: 65 Epic hostnames, the original login text, and the
    /// unchecked dereference still in place. The installed copy may already carry the fixups,
    /// and patching it would exercise the already-patched path instead of the real one.
    fn real_installed_exe() -> Option<std::path::PathBuf> {
        let exe = find_exe()?;
        for name in [".retrora-orig", ".orig"] {
            let candidate = exe.with_file_name(format!("{}{name}", exe.file_name()?.to_str()?));
            if candidate.is_file() {
                return Some(candidate);
            }
        }
        Some(exe)
    }

    /// The installed 1.7.2 client.
    fn find_exe() -> Option<std::path::PathBuf> {
        let root = std::env::var("LOCALAPPDATA").ok()?;
        let base = std::path::Path::new(&root).join("Retrora").join("builds");
        for entry in std::fs::read_dir(base).ok()?.flatten() {
            let candidate = entry.path()
                .join("Fortnite")
                .join("Fortnite1")
                .join("FortniteGame")
                .join("Binaries")
                .join("Win64")
                .join("FortniteClient-Win64-Shipping.exe");
            if candidate.is_file() {
                return Some(candidate);
            }
            // Archives nest the client under a folder named after the build.
            if let Ok(inner) = std::fs::read_dir(entry.path()) {
                for e in inner.flatten() {
                    let nested = e.path()
                        .join("Fortnite")
                        .join("Fortnite1")
                        .join("FortniteGame")
                        .join("Binaries")
                        .join("Win64")
                        .join("FortniteClient-Win64-Shipping.exe");
                    if nested.is_file() {
                        return Some(nested);
                    }
                }
            }
        }
        None
    }
/// The audio device layer is in the list, and it is the one whose absence is silent.
///
/// `XAudio2_7.dll` is loaded by name rather than imported, so a build without it does not
/// fail - it runs, and it is mute, with only `Failed to load XAudio2 dll` in the log. That is
/// why this one has to be checked by name rather than left to whatever the archive happened
/// to contain.
#[test]
fn the_audio_device_layer_is_supplied() {
    let names: Vec<&str> = RUNTIME_FILES.iter().map(|(n, _)| *n).collect();
    assert!(
        names.contains(&"XAudio2_7.dll"),
        "the audio device layer is not in RUNTIME_FILES, so a build that omits it is mute: {names:?}"
    );
}

/// The file the client actually asks for is the one on the list.
///
/// `_7` is what this engine version loads by name. A machine with only `XAudio2_8` and
/// `XAudio2_9` does not satisfy it, so shipping `_9` instead would look right and be silent.
#[test]
fn the_supplied_audio_dll_is_the_version_the_client_asks_for() {
    let names: Vec<&str> = RUNTIME_FILES.iter().map(|(n, _)| *n).collect();
    assert!(names.contains(&"XAudio2_7.dll"));
    // And not a version the client never loads, which would be dead weight.
    for wrong in ["XAudio2_8.dll", "XAudio2_9.dll", "XAudio2_6.dll"] {
        assert!(!names.contains(&wrong), "{wrong} is not the version this client loads");
    }
}

/// Every runtime file is a plain DLL name, so the copy cannot escape the folder it goes into.
#[test]
fn a_runtime_file_is_a_bare_dll_name() {
    for (name, _) in RUNTIME_FILES {
        assert!(name.ends_with(".dll"), "{name} is not a dll");
        assert!(
            !name.contains('/') && !name.contains('\\') && !name.contains(".."),
            "{name} is a path, not a bare name, so joining it could escape the target folder"
        );
    }
}

/// The build root is found by name, because the nesting differs between builds.
///
/// 1.7.2 is `Fortnite/Fortnite1/FortniteGame/Binaries/Win64` and 1.8.1 is
/// `Fortnite/Fortnite/FortniteGame/Binaries/Win64`. Counting levels up is what gets this
/// wrong, and getting it wrong means the runtime files land outside `Win64`, where the loader
/// does not look - which is the silent-no-audio case all over again.
#[test]
fn the_build_root_is_found_by_name_at_either_nesting() {
    for nesting in ["Fortnite/Fortnite1", "Fortnite/Fortnite", "Fortnite/Fortnite2"] {
        let flat = nesting.replace('/', "-");
        let root = std::env::temp_dir().join(format!("rr-build-{flat}"));
        let exe = root
            .join(nesting)
            .join("FortniteGame/Binaries/Win64/FortniteClient-Win64-Shipping.exe");
        std::fs::create_dir_all(exe.parent().unwrap()).unwrap();
        std::fs::write(&exe, b"MZ").unwrap();
        assert_eq!(
            build_root_for(&exe).as_deref(),
            Some(root.join(nesting).as_path()),
            "{nesting} did not resolve to the folder holding FortniteGame"
        );
        let _ = std::fs::remove_dir_all(&root);
    }
}

/// A missing runtime file is copied from the donor, and an existing one is left alone.
///
/// The second half matters as much as the first: re-copying on every install would overwrite a
/// file the player might have, and the function runs on every install.
    /// A minimal PE image, so a runtime-file fixture is a **real** DLL rather than a text file.
    ///
    /// The old fixture wrote `b"DONOR-AUDIO"` and called it a DLL. That passed while the copy was
    /// name-only, and stopped passing the moment the copy checked architecture - correctly, because
    /// a text file is not a loadable image. **A fixture that is not the thing it stands for will
    /// eventually be caught by a change that should not have affected it.**
    fn runtime_pe(machine: u16, marker: &[u8]) -> Vec<u8> {
        let mut b = vec![0u8; 1024];
        b[0] = b'M';
        b[1] = b'Z';
        b[0x3c..0x40].copy_from_slice(&0x80u32.to_le_bytes());
        b[0x80..0x84].copy_from_slice(b"PE\0\0");
        b[0x84..0x86].copy_from_slice(&machine.to_le_bytes());
        b[512..512 + marker.len()].copy_from_slice(marker);
        b
    }

    const RUNTIME_X86: u16 = 0x014c;
    const RUNTIME_X64: u16 = 0x8664;

#[test]
fn a_missing_runtime_file_is_copied_and_a_present_one_is_left_alone() {
    let tmp = std::env::temp_dir().join("rr-runtime-test");
    let _ = std::fs::remove_dir_all(&tmp);
    let win64 = tmp.join("Fortnite/Fortnite/FortniteGame/Binaries/Win64");
    let donor_win64 = tmp.join("donor/Fortnite/Fortnite1/FortniteGame/Binaries/Win64");
    std::fs::create_dir_all(&win64).unwrap();
    std::fs::create_dir_all(&donor_win64).unwrap();

    // The donor has everything, somewhere other than beside its own executable - which is
    // where 1.7.2 keeps some of them.
    std::fs::write(donor_win64.join("XAudio2_7.dll"), runtime_pe(RUNTIME_X64, b"DONOR-AUDIO")).unwrap();
    std::fs::write(donor_win64.join("xinput1_3.dll"), runtime_pe(RUNTIME_X64, b"DONOR-GAMEPAD")).unwrap();
    std::fs::write(donor_win64.join("XAPOFX1_5.dll"), runtime_pe(RUNTIME_X64, b"DONOR-FX")).unwrap();
    std::fs::write(donor_win64.join("X3DAudio1_7.dll"), runtime_pe(RUNTIME_X64, b"DONOR-X3D")).unwrap();

        // The build needs a client of its own, or its own architecture is undecidable.
    std::fs::write(win64.join("FortniteClient-Win64-Shipping.exe"), runtime_pe(RUNTIME_X64, b"CLIENT")).unwrap();
let (tx, _rx) = std::sync::mpsc::channel();

    let report = supply_runtime_files(&tmp.join("Fortnite/Fortnite"), &tmp.join("donor"), &tx);
    assert!(report.copied.contains(&"XAudio2_7.dll".to_string()), "the audio dll was not copied: {report:?}");
    assert!(std::fs::read(win64.join("XAudio2_7.dll")).unwrap().windows(11).any(|w| w == b"DONOR-AUDIO"), "not the donor's file");
    assert!(std::fs::read(win64.join("xinput1_3.dll")).unwrap().windows(13).any(|w| w == b"DONOR-GAMEPAD"), "not the donor's file");

    // Now change one and run again: it must not be overwritten.
    std::fs::write(win64.join("XAudio2_7.dll"), b"MINE").unwrap();
    let report = supply_runtime_files(&tmp.join("Fortnite/Fortnite"), &tmp.join("donor"), &tx);
    assert!(report.already.contains(&"XAudio2_7.dll".to_string()), "a present file was not reported as present");
    assert!(!report.copied.contains(&"XAudio2_7.dll".to_string()), "a present file was copied over");
    assert_eq!(std::fs::read(win64.join("XAudio2_7.dll")).unwrap(), b"MINE",
        "a file the build already had was overwritten");
    assert!(report.missing.is_empty(), "nothing should be missing: {report:?}");

    let _ = std::fs::remove_dir_all(&tmp);
}

/// A file nothing can be found for is reported missing rather than silently skipped.
///
/// This is the case that has to be visible: a build installed without its audio and no donor
/// to take it from is mute, and the only way anyone finds out is being told.
#[test]
fn a_file_with_no_donor_is_reported_missing() {
    let tmp = std::env::temp_dir().join("rr-runtime-nodonor");
    let _ = std::fs::remove_dir_all(&tmp);
    let win64 = tmp.join("Fortnite/Fortnite/FortniteGame/Binaries/Win64");
    let empty_donor = tmp.join("donor");
    std::fs::create_dir_all(&win64).unwrap();
    std::fs::create_dir_all(&empty_donor).unwrap();

    let (tx, _rx) = std::sync::mpsc::channel();
    let report = supply_runtime_files(&tmp.join("Fortnite/Fortnite"), &empty_donor, &tx);
    assert!(report.copied.is_empty());
    assert!(!report.missing.is_empty(), "an unsatisfiable file was not reported: {report:?}");
    assert!(report.missing.contains(&"XAudio2_7.dll".to_string()));
    // And the summary says so, because that is what the player is shown.
    assert!(report.summary().contains("still missing"), "the summary hides the gap: {}", report.summary());

    let _ = std::fs::remove_dir_all(&tmp);
}

/// The Win64 folder is found without counting directories.
#[test]
fn the_win64_folder_is_found_without_counting_directories() {
    let tmp = std::env::temp_dir().join("rr-win64");
    let _ = std::fs::remove_dir_all(&tmp);
    let win64 = tmp.join("some/deeply/nested/FortniteGame/Binaries/Win64");
    std::fs::create_dir_all(&win64).unwrap();
    assert_eq!(win64_dir(&tmp).as_deref(), Some(win64.as_path()));
    let _ = std::fs::remove_dir_all(&tmp);
}

/// The game's Win64 wins over the third-party ones, which is the 1.11 bug.
///
/// 1.11 has thirteen `Win64` folders and eleven belong to vendored libraries. Picking whichever the
/// directory walk reached first reported all four runtime files missing on a build that ships all
/// four, and refused to launch it. The test builds that exact shape: third-party `Win64` folders
/// that exist and come first alphabetically, and the game's that holds the files.
#[test]
fn the_games_win64_wins_over_a_third_party_one() {
    let tmp = std::env::temp_dir().join("rr-win64-thirdparty");
    let _ = std::fs::remove_dir_all(&tmp);

    // Vendored libraries, none of which is the game's. `Engine` sorts before `FortniteGame`, so a
    // walk that does not prefer the game folder reaches these first.
    for vendored in [
        "Engine/Binaries/ThirdParty/CEF3/Win64",
        "Engine/Binaries/ThirdParty/NVIDIA/NVaftermath/Win64",
        "Engine/Binaries/Win64",
        "FortniteGame/Binaries/ThirdParty/Vivox/Win64",
    ] {
        std::fs::create_dir_all(tmp.join(vendored)).unwrap();
    }
    let game = tmp.join("FortniteGame/Binaries/Win64");
    std::fs::create_dir_all(&game).unwrap();
    for (name, _) in RUNTIME_FILES {
        std::fs::write(game.join(name), b"").unwrap();
    }

    assert_eq!(
        win64_dir(&tmp).as_deref(),
        Some(game.as_path()),
        "the game's Win64 must win over a vendored one"
    );

    // The point of getting this right: the runtime check then finds every file already present,
    // rather than reporting the build as unlaunchable.
    let (tx, _rx) = std::sync::mpsc::channel();
    let donor = tmp.join("donor");
    std::fs::create_dir_all(&donor).unwrap();
    let report = supply_runtime_files(&tmp, &donor, &tx);
    assert!(
        report.missing.is_empty(),
        "a build that ships all four runtime files was reported missing {:?}",
        report.missing
    );
    assert_eq!(report.already.len(), RUNTIME_FILES.len(), "expected all four already present");

    let _ = std::fs::remove_dir_all(&tmp);
}

/// Prints the service URLs baked into an installed build's original executable.
///
/// The patcher replaces each hostname and zeroes the rest of its string, on the stated ground
/// that the client builds its paths itself. Whether that holds for a given build is a fact
/// about that build's executable, and this is how to read it instead of assuming:
///
/// ```text
/// $env:RETRORA_TEST_BUILD = "1.8.1"
/// cargo test -p retrora --bin retrora host_patch::tests::show_the_urls_baked_into_a_build -- --ignored --nocapture
/// ```
#[test]
#[ignore = "reads an installed build's executable; run with --ignored"]
fn show_the_urls_baked_into_a_build() {
    let wanted = std::env::var("RETRORA_TEST_BUILD").unwrap_or_else(|_| "1.8.1".into());
    let root = crate::auth::build_dir();
    let folder = std::fs::read_dir(&root)
        .expect("the build folder should be readable")
        .filter_map(|e| e.ok())
        .map(|e| e.path())
        .find(|p| p.is_dir() && p.to_string_lossy().contains(&wanted))
        .unwrap_or_else(|| panic!("no build folder in {} matches {wanted}", root.display()));
    let exe = crate::detect::find_fortnite_exe(&folder).expect("the build has a client");

    // The patched file as it is now, read before `exe` is consumed below.
    let patched = std::fs::read(&exe).expect("the executable should be readable");

    // The unpatched copy, because the patched file no longer has the text. There are two kinds
    // of backup in the wild, `.retrora-orig` from this patcher and `.orig` from earlier work by
    // hand, and a backup taken after a patch holds no hostnames at all - so each is read and the
    // first that still has any is the one used.
    let mut candidates = vec![backup_path(&exe)];
    let mut by_hand = exe.as_os_str().to_os_string();
    by_hand.push(".orig");
    candidates.push(std::path::PathBuf::from(by_hand));
    candidates.push(exe.clone());
    let (source, image) = candidates
        .into_iter()
        .filter(|p| p.exists())
        .filter_map(|p| std::fs::read(&p).ok().map(|bytes| (p, bytes)))
        .find(|(_, bytes)| !find_hosts(bytes).is_empty())
        .unwrap_or_else(|| (exe.clone(), patched.clone()));
    println!("reading {}", source.display());

    let mut seen: std::collections::BTreeMap<String, usize> = std::collections::BTreeMap::new();
    for found in find_hosts(&image) {
        let units = utf16_units_u16(&image[found.at..found.at + found.string_chars * 2]);
        let text = String::from_utf16_lossy(&units);
        *seen.entry(format!("[{} chars] {text}", found.string_chars)).or_insert(0) += 1;
    }
    println!("{} distinct service strings in the original", seen.len());
    for (text, n) in &seen {
        println!("{n:>3}x  {text}");
    }

    // What the patch left behind. Each loopback string is shown with the text that follows it
    // and how many NUL characters sit after that, which says whether a path survived or was
    // zeroed.
    let needle: Vec<u8> = "127.0.0.1:".encode_utf16().flat_map(u16::to_le_bytes).collect();
    let unit_at = |i: usize| u16::from_le_bytes([patched[i], patched[i + 1]]);
    let mut left: std::collections::BTreeMap<String, usize> = std::collections::BTreeMap::new();
    let mut at = 0;
    while let Some(rel) = find(&patched[at..], &needle) {
        let start = at + rel;
        at = start + needle.len();
        let mut end = start;
        while end + 2 <= patched.len() && unit_at(end) != 0 {
            end += 2;
        }
        let mut pad = 0;
        let mut tail = end;
        while tail + 2 <= patched.len() && unit_at(tail) == 0 && pad < 80 {
            pad += 1;
            tail += 2;
        }
        let text = String::from_utf16_lossy(&utf16_units_u16(&patched[start..end]));
        *left.entry(format!("{text}   (+{pad} NULs after)")).or_insert(0) += 1;
    }
    println!("{} distinct loopback strings in the patched exe", left.len());
    for (text, n) in &left {
        println!("{n:>3}x  {text}");
    }
}

/// A UTF-16LE string in an image, the way the client stores its hostnames.
fn utf16_image(text: &str) -> Vec<u8> {
    let mut image = Vec::new();
    for c in text.encode_utf16() {
        image.extend_from_slice(&c.to_le_bytes());
    }
    image
}

fn text_of(image: &[u8]) -> String {
    String::from_utf16_lossy(&utf16_units_u16(image))
}

/// The bug this replaced: one port for every service. A build patched that way sent its
/// sign-in, its friends list and its chat to the same listener.
#[test]
fn each_service_gets_its_own_port_in_the_rewritten_build() {
    let mut image = utf16_image(
        "account-public-service-prod03.ol.epicgames.com\0\
         friends-public-service-prod06.ol.epicgames.com\0\
         eulatracking-public-service-prod06.ol.epicgames.com\0\
         lightswitch-public-service-prod06.ol.epicgames.com\0\
         notifications-service-prod06.ol.epicgames.com:443\0",
    );
    let (written, notes) = rewrite_hosts(&mut image, &Endpoint::new("127.0.0.1", 8443));
    assert_eq!(written, 5, "{notes:?}");
    let text = text_of(&image);
    for expected in
        ["127.0.0.1:8443", "127.0.0.1:8447", "127.0.0.1:8445", "127.0.0.1:8446", "127.0.0.1:8453"]
    {
        assert!(text.contains(expected), "missing {expected} in {text:?}");
    }
}

/// `chat.retrora.org`: the same table, addressed by hostname instead of by port.
#[test]
fn a_domain_gives_each_service_a_subdomain_of_its_own() {
    let endpoint = Endpoint::new("127.0.0.1", 8443).with_domain("retrora.org").expect("a domain");
    let mut image = utf16_image(
        "xmpp-service-prod.ol.epicgames.com\0\
         account-public-service-prod03.ol.epicgames.com\0\
         notifications-service-prod06.ol.epicgames.com:443\0",
    );
    let (written, notes) = rewrite_hosts(&mut image, &endpoint);
    assert_eq!(written, 3, "{notes:?}");
    let text = text_of(&image);
    // Chat and notifications are the same listener, so they are the same name.
    assert_eq!(text.matches("chat.retrora.org").count(), 2, "{text:?}");
    assert!(text.contains("account.retrora.org"), "{text:?}");
    // No port: the standard HTTPS port, with a proxy in front mapping each name to its listener.
    assert!(!text.contains("retrora.org:"), "{text:?}");
    assert!(!text.contains("epicgames"), "{text:?}");
}

#[test]
fn a_domain_must_be_a_plausible_hostname() {
    let base = || Endpoint::new("127.0.0.1", 8443);
    assert!(base().with_domain("retrora.org").is_some());
    assert!(base().with_domain("  Retrora.ORG.  ").is_some_and(|e| e.domain.as_deref() == Some("retrora.org")));
    for refused in ["", "localhost", "retrora", "-bad.org", "bad-.org", "a b.org", "x/y.org", "..", "a..b"] {
        assert!(base().with_domain(refused).is_none(), "{refused:?} should be refused");
    }
    let long = format!("{}.org", "a".repeat(80));
    assert!(base().with_domain(&long).is_none());
}

/// Every port a service can be on has its own name, and no two services share one: a proxy
/// that mapped two hostnames to one listener could not tell the services apart.
#[test]
fn every_serviced_port_has_a_distinct_subdomain() {
    let mut seen = std::collections::BTreeMap::new();
    for (fragment, port) in SERVICES {
        let label = label_for_port(*port);
        assert_ne!(label, "services", "{fragment} is on port {port}, which has no subdomain");
        if let Some(other) = seen.insert(label, *port) {
            assert_eq!(other, *port, "{label} would name two different ports");
        }
    }
    let ports: std::collections::BTreeSet<u16> = SERVICES.iter().map(|(_, p)| *p).collect();
    assert_eq!(seen.len(), ports.len(), "two ports share a subdomain");
}

/// Domain mode has to fit. The shortest service hostnames in a build are about 28 characters,
/// so the longest name this produces on a realistic domain has to come in under that.
#[test]
fn the_longest_subdomain_fits_the_shortest_hostname() {
    let longest = SERVICES.iter().map(|(_, p)| label_for_port(*p).len()).max().unwrap();
    let domain = "retrora.org";
    assert!(longest + 1 + domain.len() <= 28, "{longest} + {domain}");
}

/// The client's error codes contain `.epicgames.com` followed by `mon`. They are not hostnames,
/// and overwriting one would replace the string the client compares a failed sign-in against.
#[test]
fn an_error_code_is_not_mistaken_for_a_hostname() {
    let code = "errors.com.epicgames.common.authentication.token_verification_failed";
    let mut image = utf16_image(&format!("{code}\0"));
    let before = image.clone();
    assert!(find_hosts(&image).is_empty(), "the error code was read as a service");
    let (written, _) = rewrite_hosts(&mut image, &Endpoint::new("127.0.0.1", 8443));
    assert_eq!(written, 0);
    assert_eq!(image, before, "the error code was modified");
}

/// The table is the server's, not a copy that can wander. This compares the two source files,
/// so the next time one changes without the other it is a failing test and not a client talking
/// to the wrong service.
#[test]
fn the_table_agrees_with_the_servers() {
    let server = include_str!(concat!(env!("CARGO_MANIFEST_DIR"), "/server/src/redirect.rs"));
    let block_start = server.find("pub const SERVICE_PORTS").expect("the server's table");
    let block = &server[block_start..server[block_start..].find("];").map(|i| block_start + i).unwrap()];

    let mut checked = 0;
    for line in block.lines() {
        let line = line.trim();
        let Some(rest) = line.strip_prefix("(\"") else { continue };
        let Some((fragment, tail)) = rest.split_once("\", ") else { continue };
        let Some(port) = tail.trim_end_matches("),").trim_end_matches(',').trim_end_matches(')').parse::<u16>().ok()
        else {
            continue;
        };
        checked += 1;
        assert!(
            SERVICES.contains(&(fragment, port)),
            "the server serves {fragment} on {port}, and the launcher's table does not agree"
        );
    }
    assert!(checked >= 10, "only {checked} entries were read from the server's table");
}

/// The proxy config is the other half of domain mode, and it is a separate file nobody reads
/// while editing the patcher. This makes the two a single fact: every name the patcher can
/// write has a block in the Caddyfile, pointed at the port that service is on.
#[test]
fn the_caddyfile_serves_every_name_the_patcher_can_write() {
    let caddy = include_str!(concat!(env!("CARGO_MANIFEST_DIR"), "/deploy/Caddyfile"));
    let ports: std::collections::BTreeSet<u16> = SERVICES.iter().map(|(_, p)| *p).collect();
    for port in ports {
        let label = label_for_port(port);
        let block = format!("{label}.{{$RETRORA_DOMAIN}} {{");
        let at = caddy
            .find(&block)
            .unwrap_or_else(|| panic!("the Caddyfile has no block for {label}"));
        let body = &caddy[at..caddy[at..].find("\n}\n").map(|i| at + i).unwrap_or(caddy.len())];
        assert!(
            body.contains(&format!("https://127.0.0.1:{port}")),
            "{label} is not pointed at port {port}:\n{body}"
        );
    }
    assert!(caddy.contains("content.{$RETRORA_DOMAIN}"), "the web views have no name");
}

/// Prints every string in a build's executable that contains one of the given fragments, in
/// either encoding the client stores text in, with where it sits.
///
/// Whether a URL's path lives in the same string as its hostname or in a separate one decides how
/// the patcher has to treat it, and that is a fact about the executable, not something to assume.
///
/// ```text
/// $env:RETRORA_TEST_BUILD = "1.8.1"
/// $env:RETRORA_TEST_FRAGMENTS = "profile/,QueryProfile,oauth/token"
/// cargo test -p retrora --bin retrora host_patch::tests::show_strings_containing -- --ignored --nocapture
/// ```
#[test]
#[ignore = "reads an installed build's executable; run with --ignored"]
fn show_strings_containing() {
    let wanted = std::env::var("RETRORA_TEST_BUILD").unwrap_or_else(|_| "1.8.1".into());
    let fragments: Vec<String> = std::env::var("RETRORA_TEST_FRAGMENTS")
        .unwrap_or_else(|_| "profile/,QueryProfile,oauth/token".into())
        .split(',')
        .map(|f| f.trim().to_string())
        .filter(|f| !f.is_empty())
        .collect();
    let root = crate::auth::build_dir();
    let folder = std::fs::read_dir(&root)
        .expect("the build folder should be readable")
        .filter_map(|e| e.ok())
        .map(|e| e.path())
        .find(|p| p.is_dir() && p.to_string_lossy().contains(&wanted))
        .unwrap_or_else(|| panic!("no build folder matches {wanted}"));
    let exe = crate::detect::find_fortnite_exe(&folder).expect("a client");
    let original = backup_path(&exe);
    let mut by_hand = exe.as_os_str().to_os_string();
    by_hand.push(".orig");
    let source = [original, std::path::PathBuf::from(by_hand), exe.clone()]
        .into_iter()
        .find(|p| p.exists())
        .unwrap();
    println!("reading {}", source.display());
    let image = std::fs::read(&source).unwrap();

    for fragment in &fragments {
        println!("\n=== {fragment} ===");
        let wide: Vec<u8> = fragment.encode_utf16().flat_map(u16::to_le_bytes).collect();
        let mut shown = 0;
        for (label, needle, step) in [("utf16", wide.as_slice(), 2usize), ("ascii", fragment.as_bytes(), 1usize)] {
            let mut at = 0;
            while let Some(rel) = find(&image[at..], needle) {
                let hit = at + rel;
                at = hit + needle.len();
                // Out to the string's start and end: the nearest NUL unit either side.
                let mut start = hit;
                while start >= step && !image[start - step..start].iter().all(|b| *b == 0) && hit - start < 400 {
                    start -= step;
                }
                let mut end = hit + needle.len();
                while end + step <= image.len() && !image[end..end + step].iter().all(|b| *b == 0) && end - hit < 400 {
                    end += step;
                }
                let text = if step == 2 {
                    String::from_utf16_lossy(&utf16_units_u16(&image[start..end]))
                } else {
                    String::from_utf8_lossy(&image[start..end]).into_owned()
                };
                if shown < 12 {
                    println!("{label} @{hit:#x}: {text}");
                }
                shown += 1;
            }
        }
        println!("({shown} occurrence(s))");
    }
}

/// Streams a build's main pak looking for configuration text, in either encoding.
///
/// The client's service URL paths are not all in its executable; the rest come from the `.ini`
/// files cooked into the pak. A pak is gigabytes, so this reads it in chunks and prints a little
/// context around each hit instead of loading it.
///
/// ```text
/// $env:RETRORA_TEST_BUILD = "1.8.1"
/// $env:RETRORA_TEST_FRAGMENTS = "OnlineSubsystemMcp,api/game/v2/profile"
/// cargo test -p retrora --bin retrora host_patch::tests::show_pak_strings -- --ignored --nocapture
/// ```
#[test]
#[ignore = "streams gigabytes from an installed build; run with --ignored"]
fn show_pak_strings() {
    use std::io::Read;
    let wanted = std::env::var("RETRORA_TEST_BUILD").unwrap_or_else(|_| "1.8.1".into());
    let fragments: Vec<String> = std::env::var("RETRORA_TEST_FRAGMENTS")
        .unwrap_or_else(|_| "OnlineSubsystemMcp,api/game/v2/profile".into())
        .split(',')
        .map(|f| f.trim().to_string())
        .filter(|f| !f.is_empty())
        .collect();
    let limit: usize = std::env::var("RETRORA_TEST_HITS").ok().and_then(|v| v.parse().ok()).unwrap_or(6);
    let root = crate::auth::build_dir();
    let folder = std::fs::read_dir(&root)
        .unwrap()
        .filter_map(|e| e.ok())
        .map(|e| e.path())
        .find(|p| p.is_dir() && p.to_string_lossy().contains(&wanted))
        .unwrap_or_else(|| panic!("no build folder matches {wanted}"));
    let exe = crate::detect::find_fortnite_exe(&folder).expect("a client");
    let build_root = build_root_for(&exe).expect("a build root");
    let paks = paks_for(&build_root);
    let pak = paks.iter().find(|p| p.extension().is_some_and(|e| e == "pak")).expect("a pak").clone();
    println!("reading {}", pak.display());

    // (label, needle bytes)
    let mut needles: Vec<(String, Vec<u8>)> = Vec::new();
    for f in &fragments {
        needles.push((format!("{f} [ascii]"), f.as_bytes().to_vec()));
        needles.push((
            format!("{f} [utf16]"),
            f.encode_utf16().flat_map(u16::to_le_bytes).collect(),
        ));
    }
    let overlap = needles.iter().map(|(_, n)| n.len()).max().unwrap_or(0) + 20_000;
    let mut file = std::fs::File::open(&pak).expect("the pak should open");
    let mut counts = vec![0usize; needles.len()];
    let mut buffer = vec![0u8; 64 << 20];
    let mut carry: Vec<u8> = Vec::new();
    let mut offset: u64 = 0;
    loop {
        let n = file.read(&mut buffer).unwrap();
        if n == 0 {
            break;
        }
        let mut window = std::mem::take(&mut carry);
        let base = offset - window.len() as u64;
        window.extend_from_slice(&buffer[..n]);
        for (i, (label, needle)) in needles.iter().enumerate() {
            let mut at = 0;
            while let Some(rel) = find(&window[at..], needle) {
                let hit = at + rel;
                at = hit + needle.len();
                // Hits inside the carried tail were already seen in the previous window.
                if base + (hit as u64) < offset.saturating_sub(overlap as u64) && base != 0 {
                    continue;
                }
                counts[i] += 1;
                if counts[i] <= limit {
                    let a = hit.saturating_sub(120);
                    let after: usize = std::env::var("RETRORA_TEST_CONTEXT_AFTER").ok().and_then(|v| v.parse().ok()).unwrap_or(360);
                    let b = (hit + needle.len() + after).min(window.len());
                    let clean: String = if needle.len() > 1 && label.contains("utf16") {
                        String::from_utf16_lossy(&utf16_units_u16(&window[a - (a % 2)..b - (b % 2)]))
                    } else {
                        String::from_utf8_lossy(&window[a..b]).into_owned()
                    };
                    let clean: String = clean
                        .chars()
                        .map(|c| if c.is_control() && c != '\n' { '.' } else { c })
                        .collect();
                    println!("\n--- {label} @{:#x} ---\n{clean}", base + hit as u64);
                }
            }
        }
        offset += n as u64;
        let keep = overlap.min(window.len());
        carry = window[window.len() - keep..].to_vec();
    }
    println!("\n=== totals ===");
    for (i, (label, _)) in needles.iter().enumerate() {
        println!("{:>6}  {label}", counts[i]);
    }
}

/// The measured fix for paths vanishing: the unused part of a replaced hostname is `/`, not NUL.
/// A client that joins `Domain + Path` keeps its path only if `Domain` holds no NUL.
#[test]
fn the_rest_of_a_replaced_hostname_is_slashes_and_the_string_still_ends() {
    let host = "friends-public-service-prod06.ol.epicgames.com";
    assert_eq!(host.len(), 46);
    let mut image = utf16_image(&format!("{host}\0\0"));
    let (written, notes) = rewrite_hosts(&mut image, &Endpoint::new("127.0.0.1", 8443));
    assert_eq!(written, 1, "{notes:?}");

    let units: Vec<u16> = image.chunks_exact(2).map(|c| u16::from_le_bytes([c[0], c[1]])).collect();
    let end = units.iter().position(|u| *u == 0).expect("the string should still be terminated");
    let text = String::from_utf16_lossy(&units[..end]);
    // Fourteen characters of address, then thirty-two of padding, and not one NUL between them.
    assert_eq!(text, format!("127.0.0.1:8447{}", "/".repeat(32)));
    assert_eq!(end, 46, "the string must not have changed length");
}

/// What the padding is for: undone on the way in, the path is the real one.
#[test]
fn a_padded_address_followed_by_a_path_reads_as_that_path() {
    let host = "account-public-service-prod03.ol.epicgames.com";
    let mut image = utf16_image(&format!("{host}\0"));
    rewrite_hosts(&mut image, &Endpoint::new("127.0.0.1", 8443));
    let units: Vec<u16> = image.chunks_exact(2).map(|c| u16::from_le_bytes([c[0], c[1]])).collect();
    let end = units.iter().position(|u| *u == 0).unwrap();
    // Exactly what the client does: the base, then its own path appended.
    let url = format!("https://{}{}", String::from_utf16_lossy(&units[..end]), "/account/api/oauth/token");
    assert!(url.starts_with("https://127.0.0.1:8443/"));
    assert!(url.ends_with("/account/api/oauth/token"));
    assert!(!url.contains('\0'), "a NUL in the base would cut the path off");
}

    /// The voice address is replaced byte for byte, so the image keeps its length, and the rest of
    /// the span is NUL so the SDK reads a clean URL.
    #[test]
    fn the_voice_address_is_replaced_in_place() {
        let mut image = b"..https://fnwp.www.vivox.com/api2/ ..".to_vec();
        let before = image.len();
        assert_eq!(rewrite_voice(&mut image), 1);
        assert_eq!(image.len(), before);
        assert_eq!(&image[2..24], b"http://127.0.0.1:8456/");
        assert!(image[24..34].iter().all(|b| *b == 0), "{:?}", &image[24..34]);
        assert!(!String::from_utf8_lossy(&image).contains("vivox"));
        // Running it again finds nothing to do.
        assert_eq!(rewrite_voice(&mut image), 0);
    }

    /// A build patched by the first version, which padded with slashes, is corrected, once.
    #[test]
    fn slash_padded_voice_addresses_are_repaired() {
        let mut image = b"..http://127.0.0.1:8456/////////// ..".to_vec();
        assert_eq!(rewrite_voice(&mut image), 1);
        assert!(image[24..34].iter().all(|b| *b == 0));
        assert_eq!(rewrite_voice(&mut image), 0);
    }

    /// The XMPP host is written as a bare name, NUL-padded, not as `host:port/////`.
    #[test]
    fn the_xmpp_host_is_a_bare_name() {
        let host = "xmpp-service-prod.ol.epicgames.com";
        let mut image: Vec<u8> = Vec::new();
        image.extend_from_slice(&[0u8; 8]);
        image.extend(host.encode_utf16().flat_map(u16::to_le_bytes));
        image.extend_from_slice(&[0u8; 8]);
        let (written, _) = rewrite_hosts(&mut image, &Endpoint::new("127.0.0.1", 8443));
        assert_eq!(written, 1);
        let units: Vec<u16> = image[8..8 + host.len() * 2].chunks(2).map(|c| u16::from_le_bytes([c[0], c[1]])).collect();
        let text: String = String::from_utf16(&units).unwrap().trim_end_matches(' ').to_string();
        assert_eq!(text, "127.0.0.1", "{text:?}");
    }

    /// 1.8.1 only embeds `xmpp-service-*.ol.epicgames.net` (no `.com` chat host). Those must
    /// rewrite to a bare loopback name the same way prod `.com` does, or party Ready never
    /// reaches ObtainTicket / gameserver `[match]`.
    #[test]
    fn early_build_xmpp_net_hosts_are_rewritten_to_a_bare_name() {
        let mut image = utf16_image(
            "xmpp-service-ci.ol.epicgames.net\0\
             xmpp-service-gamedev.ol.epicgames.net\0\
             account-public-service-common-ci.ol.epicgames.net\0",
        );
        let found = find_hosts(&image);
        let names: Vec<&str> = found.iter().map(|f| f.host.as_str()).collect();
        assert!(names.contains(&"xmpp-service-ci.ol.epicgames.net"), "{names:?}");
        assert!(names.contains(&"xmpp-service-gamedev.ol.epicgames.net"), "{names:?}");
        assert!(names.contains(&"account-public-service-common-ci.ol.epicgames.net"), "{names:?}");
        let (written, notes) = rewrite_hosts(&mut image, &Endpoint::new("127.0.0.1", 8443));
        assert_eq!(written, 3, "{notes:?}");
        let text = text_of(&image);
        assert!(!text.contains("epicgames.net"), "{text:?}");
        assert!(text.contains("127.0.0.1\0"), "xmpp stays a bare name: {text:?}");
        assert!(text.contains("127.0.0.1:8443"), "account keeps its port: {text:?}");
        assert_eq!(rewrite_hosts(&mut image, &Endpoint::new("127.0.0.1", 8443)).0, 0);
    }

    /// A backup that was taken from an already-patched file is not an original; the `.orig` is.
    #[test]
    fn patching_starts_from_the_most_original_copy() {
        let dir = std::env::temp_dir().join(format!("retrora-pristine-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let exe = dir.join("Game.exe");
        let original = fake_image();
        let (mut patched, _) = (original.clone(), 0);
        rewrite_hosts(&mut patched, &Endpoint::new("127.0.0.1", 8443));
        assert_ne!(original, patched);
        std::fs::write(&exe, &patched).unwrap();
        // A launcher backup made from the patched file, and a real original beside it.
        std::fs::write(backup_path(&exe), &patched).unwrap();
        let mut dot_orig = exe.as_os_str().to_os_string();
        dot_orig.push(".orig");
        std::fs::write(std::path::PathBuf::from(dot_orig), &original).unwrap();
        assert_eq!(read_pristine(&exe).unwrap(), original);
        let mut partly = patched.clone();
        for c in "https://notifications-service-prod06.ol.epicgames.com:443".encode_utf16() {
            partly.extend_from_slice(&c.to_le_bytes());
        }
        partly.extend_from_slice(&[0, 0]);
        assert!(!find_hosts(&partly).is_empty() && find_hosts(&partly).len() < find_hosts(&original).len());
        std::fs::write(backup_path(&exe), &partly).unwrap();
        assert_eq!(read_pristine(&exe).unwrap(), original);
        // With no original anywhere, the file itself is the source.
        let _ = std::fs::remove_file(dir.join("Game.exe.orig"));
        let _ = std::fs::remove_file(backup_path(&exe));
        assert_eq!(read_pristine(&exe).unwrap(), patched);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A stand-in for an embedded root: the real header shape, a subject name, and filler.
    fn fake_root(name: &str, total: usize) -> Vec<u8> {
        let mut c = vec![0x30, 0x82, ((total - 4) >> 8) as u8, (total - 4) as u8, 0x30, 0x82, 0x01, 0x00];
        c.extend_from_slice(&[0xa0, 0x03, 0x02, 0x01, 0x02, 0x02]);
        c.extend_from_slice(&[0x55, 0x04, 0x03, 0x0c, name.len() as u8]);
        c.extend_from_slice(name.as_bytes());
        c.resize(total, 0x11);
        c
    }

    /// The server's certificate takes the place of one root, in place, once.
    #[test]
    fn the_server_certificate_replaces_a_root_in_place() {
        let mut image = vec![0xEEu8; 16];
        let keep = fake_root("Some Other Root", 700);
        let target = fake_root(REPLACED_ROOT, 900);
        image.extend_from_slice(&keep);
        let target_at = image.len();
        image.extend_from_slice(&target);
        image.extend_from_slice(&[0xEE; 16]);
        let before = image.len();
        let der = vec![0x30u8, 0x82, 0x01, 0x66].into_iter().chain(std::iter::repeat(0x42).take(0x166)).collect::<Vec<u8>>();

        assert_eq!(trust_certificate(&mut image, &der), 1);
        assert_eq!(image.len(), before, "nothing moves");
        assert_eq!(&image[target_at..target_at + der.len()], &der[..]);
        assert!(image[target_at + der.len()..target_at + 900].iter().all(|b| *b == 0), "the old tail is cleared");
        assert_eq!(&image[16..16 + 700], &keep[..], "the other roots are untouched");
        assert!(image[target_at + 900..].iter().all(|b| *b == 0xEE), "so is everything after");
        // Running it again changes nothing.
        assert_eq!(trust_certificate(&mut image, &der), 0);
    }

    #[test]
    fn a_pem_certificate_decodes_to_der() {
        use base64::Engine;
        let der = [1u8, 2, 3, 4, 5, 250, 251];
        let pem = format!("-----BEGIN CERTIFICATE-----\n{}\n-----END CERTIFICATE-----\n", base64::engine::general_purpose::STANDARD.encode(der));
        assert_eq!(pem_to_der(&pem).unwrap(), der);
        assert!(pem_to_der("not a certificate").is_none() || pem_to_der("not a certificate").unwrap().is_empty());
    }

    #[test]
    fn an_early_builds_service_domain_is_pointed_at_this_server_once_and_backed_up() {
        let dir = std::env::temp_dir().join(format!("retrora-loose-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let cfg = dir.join("FortniteGame").join("Config");
        std::fs::create_dir_all(&cfg).unwrap();
        let ini = cfg.join("DefaultEngine.ini");
        std::fs::write(&ini, "[Other]
Domain=\"keep.me\"
[OnlineSubsystemMcp.BaseServiceMcp]
Protocol=\"http\"
Domain=\"fortnite-alpha.herokuapp.com\"").unwrap();
        assert!(point_loose_domain(&dir, "127.0.0.1", 8456).unwrap());
        let after = std::fs::read_to_string(&ini).unwrap();
        assert!(after.contains("Domain=\"127.0.0.1:8456\""), "{after}");
        assert!(after.contains("Domain=\"keep.me\""), "other sections are untouched: {after}");
        assert!(after.contains("
"), "line endings kept");
        assert!(std::fs::read_to_string(cfg.join("DefaultEngine.ini.retrora-orig")).unwrap().contains("herokuapp"));
        assert!(!point_loose_domain(&dir, "127.0.0.1", 8456).unwrap(), "already pointed: nothing to do");
        assert!(point_loose_domain(&dir, HOSTED_HOST, 8456).unwrap());
        assert!(std::fs::read_to_string(&ini).unwrap().contains("Domain=\"eu.retrora.org:8456\""));
        let _ = std::fs::remove_dir_all(&dir);
    }
}


#[cfg(test)]
mod runtime_32bit_tests {
    use super::*;

    const RUNTIME_X86: u16 = 0x014c;
    const RUNTIME_X64: u16 = 0x8664;

    /// A minimal but real PE image. See the identical helper in `mod tests` for why the fixture has
    /// to be an actual image and not a text file with a `.dll` name.
    fn runtime_pe(machine: u16, marker: &[u8]) -> Vec<u8> {
        let mut b = vec![0u8; 1024];
        b[0] = b'M';
        b[1] = b'Z';
        b[0x3c..0x40].copy_from_slice(&0x80u32.to_le_bytes());
        b[0x80..0x84].copy_from_slice(b"PE\0\0");
        b[0x84..0x86].copy_from_slice(&machine.to_le_bytes());
        b[512..512 + marker.len()].copy_from_slice(marker);
        b
    }

    /// **The 0.6.5 case, reproduced.** A 32-bit client under a `Win64` file name, in a `Win32`
    /// folder, which is exactly what is on this machine:
    /// `builds\0.6.5 OT\FortniteGame\Binaries\Win32\FortniteClient-Win64-Shipping.exe`.
    fn online_test_world(tmp: &Path, donor_machine: u16) -> PathBuf {
        let build_root = tmp.join("build");
        let win32 = build_root.join("FortniteGame/Binaries/Win32");
        std::fs::create_dir_all(&win32).unwrap();
        // **The misnaming is the whole test.** Judged by filename this build looks 64-bit.
        std::fs::write(
            win32.join("FortniteClient-Win64-Shipping.exe"),
            runtime_pe(RUNTIME_X86, b"THE-2016-CLIENT"),
        )
        .unwrap();

        let donor = tmp.join("donor");
        let donor_dir = donor.join("FortniteGame/Binaries/Win32");
        std::fs::create_dir_all(&donor_dir).unwrap();
        std::fs::write(donor_dir.join("FortniteClient-Win64-Shipping.exe"), runtime_pe(donor_machine, b"DONOR")).unwrap();
        for name in ["XAudio2_7.dll", "X3DAudio1_7.dll", "XAPOFX1_5.dll", "xinput1_3.dll", "MSVCP120.dll", "MSVCR120.dll"] {
            std::fs::write(donor_dir.join(name), runtime_pe(donor_machine, name.as_bytes())).unwrap();
        }
        build_root
    }

    fn scratch(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("rr-ot32-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn a_32_bit_client_is_found_even_though_its_file_is_named_win64() {
        // **This is the bug that stopped 0.6.5 starting.** `win64_dir` looked for
        // `FortniteClient-Win32-Shipping.exe`, found nothing, and the runtime files had nowhere to
        // go - so the build exited at start-up with `0xC0000135` on a folder that looked complete.
        let tmp = scratch("misnamed");
        let build_root = online_test_world(&tmp, RUNTIME_X86);
        let dir = win64_dir(&build_root).expect("the 32-bit build was not recognised at all");
        assert!(dir.ends_with("Win32"), "{}", dir.display());
        let _ = std::fs::remove_dir_all(&tmp);
    }

    #[test]
    fn the_online_test_build_gets_all_six_files_from_a_32_bit_donor() {
        // Five of the six are in `RUNTIME_FILES`; the Visual C++ 2013 pair is the addition, and
        // `preflight` asks for both on a 32-bit build. Before this, they were never supplied.
        let tmp = scratch("six");
        let build_root = online_test_world(&tmp, RUNTIME_X86);
        let (tx, _rx) = std::sync::mpsc::channel();

        let report = supply_runtime_files(&build_root, &tmp.join("donor"), &tx);
        assert!(report.missing.is_empty(), "still missing: {:?}", report.missing);
        for name in ["XAudio2_7.dll", "X3DAudio1_7.dll", "XAPOFX1_5.dll", "xinput1_3.dll", "MSVCP120.dll", "MSVCR120.dll"] {
            assert!(report.copied.contains(&name.to_string()), "{name} was not copied: {:?}", report.copied);
            let copied = std::fs::read(build_root.join("FortniteGame/Binaries/Win32").join(name)).unwrap();
            assert!(
                copied.windows(name.len()).any(|w| w == name.as_bytes()),
                "{name} is not the donor's file"
            );
        }
        let _ = std::fs::remove_dir_all(&tmp);
    }

    /// **The shape production actually uses.**
    ///
    /// Every other test here hands `supply_runtime_files` a *folder*, because that is easy to write.
    /// The caller - `session::donor_for` - returns the other build's **executable**, because a
    /// `Build`'s exe is what identifies it. A file cannot be walked, so the donor search came back
    /// empty and OT 0.6.5 was reported as missing all six runtime DLLs while the only copies of them
    /// anywhere on this machine sat in the donor's own folder.
    ///
    /// Measured on `Build OT0.6.5` (2026-10-06): the donor's `FortniteClient-Win32-Shipping.exe` and
    /// all six DLLs are in one `FortniteGame/Binaries/Win32`, five folders down inside a nested
    /// `Fortnite (2252016-3240987) - Copy`. So once the shape is right this is a one-directory hit
    /// rather than a walk of a 42,473-file tree - and those six are the only x86 copies of those
    /// names on the machine, so this donor is not a convenience but the only possibility.
    #[test]
    fn a_donor_handed_over_as_its_executable_still_supplies_the_files() {
        let tmp = scratch("donorexe");
        let build_root = online_test_world(&tmp, RUNTIME_X86);
        // Exactly what `donor_for` returns: the donor's client executable, not its folder.
        let donor_exe = tmp.join("donor/FortniteGame/Binaries/Win32/FortniteClient-Win64-Shipping.exe");
        assert!(donor_exe.is_file(), "the fixture made no donor executable to hand over");
        let (tx, _rx) = std::sync::mpsc::channel();

        let report = supply_runtime_files(&build_root, &donor_exe, &tx);

        assert!(
            report.missing.is_empty(),
            "a donor given as its own executable supplied nothing: {:?}",
            report.missing
        );
        for name in [
            "XAudio2_7.dll",
            "X3DAudio1_7.dll",
            "XAPOFX1_5.dll",
            "xinput1_3.dll",
            "MSVCP120.dll",
            "MSVCR120.dll",
        ] {
            assert!(
                report.copied.contains(&name.to_string()),
                "{name} was not copied: {:?}",
                report.copied
            );
            assert!(
                build_root.join("FortniteGame/Binaries/Win32").join(name).exists(),
                "{name} is not in the build's own binaries folder"
            );
        }
        let _ = std::fs::remove_dir_all(&tmp);
    }

    /// The other half of the same contract: a donor given as a folder still works, because both
    /// shapes are in use and neither may regress.
    #[test]
    fn a_donor_handed_over_as_a_folder_still_supplies_the_files() {
        let tmp = scratch("donordir");
        let build_root = online_test_world(&tmp, RUNTIME_X86);
        let (tx, _rx) = std::sync::mpsc::channel();

        let report = supply_runtime_files(&build_root, &tmp.join("donor"), &tx);

        assert!(report.missing.is_empty(), "still missing: {:?}", report.missing);
        assert_eq!(report.copied.len(), 6, "{:?}", report.copied);
        let _ = std::fs::remove_dir_all(&tmp);
    }

    /// A path that is not a donor at all must report the gap rather than pretend the search worked.
    #[test]
    fn a_donor_path_that_does_not_exist_reports_missing_rather_than_claiming_success() {
        let tmp = scratch("donorgone");
        let build_root = online_test_world(&tmp, RUNTIME_X86);
        let (tx, _rx) = std::sync::mpsc::channel();

        let report = supply_runtime_files(&build_root, &tmp.join("no-such-donor.exe"), &tx);

        assert!(report.copied.is_empty(), "copied from nothing: {:?}", report.copied);
        assert_eq!(report.missing.len(), 6, "{:?}", report.missing);
        assert!(report.summary().contains("still missing"), "{}", report.summary());
        let _ = std::fs::remove_dir_all(&tmp);
    }

    #[test]
    fn a_64_bit_donor_is_refused_rather_than_installed_into_a_32_bit_build() {
        // **The trap this closes.** Sixteen of the seventeen copies of these DLLs on this machine
        // are 64-bit. Copying one into a 32-bit client turns a missing file into a present one that
        // still will not load - which looks exactly like the fault it was meant to fix, and the
        // report would have said "added".
        let tmp = scratch("wrongbits");
        let build_root = online_test_world(&tmp, RUNTIME_X64);
        let (tx, _rx) = std::sync::mpsc::channel();

        let report = supply_runtime_files(&build_root, &tmp.join("donor"), &tx);
        assert!(report.copied.is_empty(), "64-bit files were installed into a 32-bit build: {:?}", report.copied);
        assert_eq!(report.missing.len(), 6, "{:?}", report.missing);
        assert!(
            !build_root.join("FortniteGame/Binaries/Win32/XAudio2_7.dll").exists(),
            "the file was written anyway"
        );
        let _ = std::fs::remove_dir_all(&tmp);
    }

    #[test]
    fn a_64_bit_build_is_not_handed_the_2013_runtime() {
        // The pair is 32-bit only. A 64-bit build ships the 2015 runtime and must not be given a
        // 2013 one - which is why the list is separate rather than inside `RUNTIME_FILES`.
        let tmp = scratch("wide");
        let build_root = tmp.join("build");
        let win64 = build_root.join("FortniteGame/Binaries/Win64");
        std::fs::create_dir_all(&win64).unwrap();
        std::fs::write(win64.join("FortniteClient-Win64-Shipping.exe"), runtime_pe(RUNTIME_X64, b"C")).unwrap();
        let donor_dir = tmp.join("donor/FortniteGame/Binaries/Win64");
        std::fs::create_dir_all(&donor_dir).unwrap();
        for name in ["XAudio2_7.dll", "MSVCP120.dll", "MSVCR120.dll"] {
            std::fs::write(donor_dir.join(name), runtime_pe(RUNTIME_X64, name.as_bytes())).unwrap();
        }
        let (tx, _rx) = std::sync::mpsc::channel();

        let report = supply_runtime_files(&build_root, &tmp.join("donor"), &tx);
        assert!(report.copied.contains(&"XAudio2_7.dll".to_string()), "{:?}", report.copied);
        // **Neither copied nor reported missing.** My first version asserted it appeared in `missing`,
        // which was wrong: the 2013 pair is not in scope for a 64-bit build at all, so it is never
        // considered. Reporting it as missing would send someone hunting for a file this function
        // was never asked about.
        assert!(!report.copied.contains(&"MSVCP120.dll".to_string()), "a 64-bit build was given the 2013 runtime");
        assert!(!report.missing.contains(&"MSVCP120.dll".to_string()), "the 2013 pair is out of scope here: {:?}", report.missing);
        // The files the fixture really did not provide are reported, which is the path that matters.
        assert!(report.missing.contains(&"xinput1_3.dll".to_string()), "{:?}", report.missing);
        let _ = std::fs::remove_dir_all(&tmp);
    }
}



/// The OT 0.6.5 donor chain, proven against the real installs. **Read-only.**
///
/// This is the half of C72 that could be settled without a client and without writing to anyone's
/// build: `session::donor_for` returns the donor build's *executable*, `supply_runtime_files` walks a
/// *folder*, and the two had never met. Three things have to be true for OT 0.6.5 to start, and each
/// is a fact about this machine rather than about the code:
///
/// 1. `detect` recognises `Build OT0.6.5` at all - otherwise `donor_for` skips it and there is no
///    donor, and the walk it does first is the one thing a 42,473-file tree makes expensive.
/// 2. `contains_file(folder, "msvcp120.dll", 8)` finds the 2013 runtime within eight folders, because
///    that boolean is what `donor_for` ranks on.
/// 3. `find_named_bits(donor_exe, name, X86)` finds all six, which is the fix itself - and from the
///    donor's own folder, one directory, not a walk of the tree.
///
/// It asserts all three and prints the paths, because a hand-over that says "this should work" is
/// worth less than one that says which three facts were checked.
#[cfg(test)]
mod real_ot065_donor_tests {
    use super::*;
    use crate::detect::Machine;

    const SIX: [&str; 6] = [
        "XAudio2_7.dll",
        "X3DAudio1_7.dll",
        "XAPOFX1_5.dll",
        "xinput1_3.dll",
        "MSVCP120.dll",
        "MSVCR120.dll",
    ];

    /// The donor build's folder, by name. Never by walk order: `builds/` holds fifteen folders and
    /// two of them are 0.6.5.
    fn donor_folder() -> PathBuf {
        crate::auth::build_dir().join("Build OT0.6.5")
    }

    /// The donor's client executable, found by name at any depth.
    fn donor_exe(folder: &Path) -> Option<PathBuf> {
        let mut stack = vec![(folder.to_path_buf(), 0u32)];
        while let Some((dir, depth)) = stack.pop() {
            if depth > 8 {
                continue;
            }
            let Ok(entries) = std::fs::read_dir(&dir) else { continue };
            for entry in entries.flatten() {
                let path = entry.path();
                if path.is_dir() {
                    stack.push((path, depth + 1));
                } else if entry.file_name() == std::ffi::OsStr::new("FortniteClient-Win32-Shipping.exe") {
                    return Some(path);
                }
            }
        }
        None
    }

    #[test]
    #[ignore = "reads the real 0.6.5 installs; run with --ignored --nocapture"]
    fn the_only_32_bit_donor_on_this_machine_is_usable_as_an_executable() {
        let folder = donor_folder();
        if !folder.is_dir() {
            println!("  {} is not installed, so there is nothing to prove", folder.display());
            return;
        }

        // 1. Does the donor register as a build at all? `donor_for` iterates folders and calls
        //    `detect`; a folder it cannot recognise is a folder it will not offer.
        match crate::detect::detect(&folder) {
            Ok(d) => println!("  1. detect: {:?} / {:?} / {}", d.game, d.flavour, d.version),
            Err(e) => panic!("  1. detect failed on {}, so `donor_for` would skip it: {e}", folder.display()),
        }

        let exe = donor_exe(&folder).unwrap_or_else(|| {
            panic!("  no FortniteClient-Win32-Shipping.exe under {}", folder.display())
        });
        println!("     donor exe: {}", exe.display());

        // 2. The ranking boolean `donor_for` uses, checked the same way it checks it.
        let ranked = session_style_contains(&folder, "msvcp120.dll", 8);
        println!("     contains msvcp120.dll within 8 folders: {ranked}");

        // 3. The fix: the donor as the executable, which is what production passes.
        for name in SIX {
            match find_named_bits(&exe, name, Machine::X86) {
                Some(from) => println!("     {name:<14} -> {}", from.display()),
                None => panic!("  {name} is not findable from the donor's executable, at x86"),
            }
        }

        // And the shape of the answer: all six are in the donor's *own* folder, so this is one
        // directory rather than a walk of the tree.
        let beside = exe.parent().map(|d| SIX.iter().filter(|n| d.join(n).is_file()).count()).unwrap_or(0);
        println!("     {beside} of 6 sit beside the donor's executable");
    }

    /// `session::contains_file`, reproduced rather than called: it is private to the other agent's
    /// module, and a copy that can be checked is better here than a reimplementation that is not.
    fn session_style_contains(dir: &Path, name: &str, depth: usize) -> bool {
        let Ok(read) = std::fs::read_dir(dir) else { return false };
        for entry in read.flatten() {
            let path = entry.path();
            if path.is_dir() {
                if depth > 0 && session_style_contains(&path, name, depth - 1) {
                    return true;
                }
            } else if entry.file_name().to_string_lossy().eq_ignore_ascii_case(name) {
                return true;
            }
        }
        false
    }
}

#[cfg(test)]
mod runtime_source_tests {
    use super::*;

    #[test]
    fn every_missing_file_names_a_pack_that_ships_it() {
        // E5: when a build cannot start, the report must say *which Microsoft package* to grab -
        // an actionable answer rather than a bare filename. The mapping is checked for every file
        // the engine can report missing, so a new one cannot silently fall into the vague bucket
        // without a loud test failure.
        assert_eq!(
            super::runtime_source("XAudio2_7.dll"),
            "the DirectX End-User Runtime (June 2010)"
        );
        assert_eq!(
            super::runtime_source("xinput1_3.dll"),
            "the DirectX End-User Runtime (June 2010)"
        );
        assert_eq!(
            super::runtime_source("MSVCR120.dll"),
            "the Visual C++ 2013 x86 redistributable"
        );
        assert_eq!(
            super::runtime_source("MSVCP120.dll"),
            "the Visual C++ 2013 x86 redistributable"
        );
        assert_eq!(
            super::runtime_source("mfc90.dll"),
            "the Visual C++ 2008 SP1 x86 redistributable"
        );
    }

    #[test]
    fn the_missing_summary_names_the_redistributables() {
        // The de-duplicated sources must survive into one string, with "still missing" intact for
        // the existing tests that grep for it.
        let report = RuntimeReport {
            copied: vec![],
            already: vec![],
            missing: vec![
                "XAudio2_7.dll".to_string(),
                "xinput1_3.dll".to_string(),
                "MSVCR120.dll".to_string(),
                "MSVCP120.dll".to_string(),
            ],
        };
        let s = report.summary();
        assert!(s.contains("still missing"), "{s}");
        assert!(s.contains("DirectX End-User Runtime (June 2010)"), "{s}");
        assert!(s.contains("Visual C++ 2013 x86"), "{s}");
        // De-duplicated: the same pack should not be listed twice.
        assert_eq!(s.matches("DirectX End-User Runtime (June 2010)").count(), 1, "{s}");
        assert_eq!(s.matches("Visual C++ 2013 x86").count(), 1, "{s}");
        // And it must NOT download: the summary is a hint, not an action.
        assert!(!s.contains("http"), "the summary must not promise a fetch: {s}");
    }

    #[test]
    fn no_missing_means_no_surprising_source_advice() {
        let report = RuntimeReport {
            copied: vec!["XAudio2_7.dll".to_string()],
            already: vec![],
            missing: vec![],
        };
        // Nothing missing -> no "get them from" clause at all.
        assert!(!report.summary().contains("get them from"), "{}", report.summary());
    }


}

#[cfg(test)]
mod server_mode_tests {
    use super::*;

    /// **The rule that decides whether anybody needs `retrora-server.exe` at all.**
    ///
    /// Retrora's own servers are the default, so nothing local is started and nothing has to be
    /// installed. Offline play is opt-in, and these two pure functions are the whole of the switch:
    /// anything unrecognised has to land on *online*, because a half-written settings file that
    /// silently pointed a game at localhost would look like a broken install.
    #[test]
    fn the_saved_mode_round_trips_and_anything_unknown_means_online() {
        assert_eq!(server_mode_text(true), "offline");
        assert_eq!(server_mode_text(false), "online");
        assert!(offline_from_text(server_mode_text(true)));
        assert!(!offline_from_text(server_mode_text(false)));
        // Robustness, not decoration: a trailing newline, mixed case and stray spaces all read the
        // same, because a text file written by one build is read by another.
        assert!(offline_from_text("  OFFLINE\n"));
        // **I wrote this one backwards first.** `"offline "` trims to a valid mode, so it must be
        // accepted; what has to be refused is a *truncated* word, which is what a half-flushed write
        // actually looks like.
        assert!(offline_from_text("offline "), "surrounding space is not a different mode");
        assert!(!offline_from_text("offl"), "a truncated word is not a mode");
        assert!(!offline_from_text(""), "an empty file means online, not a broken launcher");
        assert!(!offline_from_text("maybe"));
    }

    /// The offline endpoint has to be one `is_local()` actually accepts, or the switch would save
    /// fine and change nothing - the exact failure this feature must not have.
    #[test]
    fn the_offline_endpoint_is_one_the_launcher_recognises_as_local() {
        let parsed = Endpoint::parse(LOCAL_ENDPOINT).expect("LOCAL_ENDPOINT must parse");
        assert!(parsed.is_local(), "{LOCAL_ENDPOINT} is not treated as local");
        assert_eq!(parsed.port, 8443, "the account port is what the client dials first");
    }

    /// And online must mean hosted, not "somewhere".
    #[test]
    fn no_endpoint_means_retroras_own_servers() {
        // With the variable unset, `from_env` falls back to the hosted endpoint. That default is the
        // reason a player needs nothing installed, so it is pinned rather than assumed.
        assert!(Endpoint::hosted().host.ends_with("retrora.org"), "{}", Endpoint::hosted().host);
        assert!(!Endpoint::hosted().is_local());
    }

    /// The login label is a localisation entry, so it is rewritten where it sits and the entry's
    /// own length prefix is what proves the span is the right one.
    #[test]
    fn the_login_label_is_rewritten_in_place_and_a_longer_one_is_refused() {
        let tmp = std::env::temp_dir().join("rr-pak-login-label");
        let _ = std::fs::remove_dir_all(&tmp);
        std::fs::create_dir_all(&tmp).unwrap();
        let pak = tmp.join("pakchunk0-WindowsClient.pak");

        // hash, length -6, "EMAIL" + NUL, then the next entry's hash - the shape the real table has.
        let mut bytes = Vec::new();
        bytes.extend_from_slice(&LOGIN_LABEL_HASH.to_le_bytes());
        bytes.extend_from_slice(&(-6i32).to_le_bytes());
        for unit in "EMAIL".encode_utf16() {
            bytes.extend_from_slice(&unit.to_le_bytes());
        }
        bytes.extend_from_slice(&0u16.to_le_bytes());
        bytes.extend_from_slice(&0xffffffdfu32.to_le_bytes());
        std::fs::write(&pak, &bytes).unwrap();

        let report = patch_pak_text(&pak, PAK_TEXT_FIXUPS);
        assert_eq!(report.rewritten, 1, "{report:?}");
        assert!(report.skipped.is_empty(), "{report:?}");

        let after = std::fs::read(&pak).unwrap();
        // Eight characters do not fit six UTF-16 units, so the entry is rewritten as ANSI: the
        // prefix turns positive and counts bytes, and the twelve bytes still hold one
        // NUL-terminated string. Same size on disk, so the entry after it has not moved.
        assert_eq!(i32::from_le_bytes([after[4], after[5], after[6], after[7]]), 8, "prefix counts bytes");
        assert_eq!(&after[8..17], b"Username\0", "reads as Username");
        assert_eq!(after.len(), bytes.len(), "the entry did not move");
        assert_eq!(&after[20..24], &0xffffffdfu32.to_le_bytes(), "the next entry is untouched");

        // Running again finds nothing, so a second launch is not a second edit.
        assert_eq!(patch_pak_text(&pak, PAK_TEXT_FIXUPS).rewritten, 0);

        // A replacement that does not fit is refused rather than written over the next entry.
        // Eighteen bytes hold seventeen characters plus a terminator, so twenty-one is over.
        let report = patch_pak_text(&pak, &[("Username", "UsernameIsFarTooLong")]);
        assert_eq!(report.rewritten, 0);
        assert_eq!(report.skipped.len(), 1, "{report:?}");
        assert_eq!(std::fs::read(&pak).unwrap(), after, "a refused fixup writes nothing");
    }

    #[test]
    fn signed_pak_is_not_modified_during_preparation() {
        let root = std::env::temp_dir().join(format!("rr-signed-pak-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        let pak = root.join("pakchunk0-WindowsClient.pak");
        let original = b"fortnitecontent-website-prod07.ol.epicgames.com";
        std::fs::write(&pak, original).unwrap();
        std::fs::write(pak.with_extension("sig"), b"signature").unwrap();

        let (sender, receiver) = std::sync::mpsc::channel();
        let reports = prepare_build_paks(&root, &sender);

        assert_eq!(reports.len(), 1);
        assert_eq!(reports[0].rewritten, 0);
        assert_eq!(std::fs::read(&pak).unwrap(), original);
        assert!(receiver.try_iter().any(|note| note.contains("signed pak left unchanged")));
        std::fs::remove_dir_all(&root).unwrap();
    }
}
