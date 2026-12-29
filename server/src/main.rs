//! Retrora backend: accounts, build hosting, and the online roster.
//!
//! Configuration comes from the environment so the same binary works in development and
//! in production:
//!
//! | Variable | Default | Meaning |
//! |---|---|---|
//! | `RETRORA_BIND` | `127.0.0.1:8787` | Address to listen on |
//! | `RETRORA_DATA` | `./data` | Where the database, keys, and builds live |
//! | `RETRORA_CORS` | any origin | Comma-separated allowed origins, `*` to allow all |
//!
//! Subcommands:
//!
//! ```text
//! retrora-server                          # serve (same as `serve`)
//! retrora-server serve                    # serve
//! retrora-server og                       # the OG stand-in services, on their own port
//! retrora-server og --redirect            # also print the hosts entries needed to reach it
//! retrora-server create-account NAME      # create an account without going through HTTP
//! retrora-server create-account NAME --admin
//! retrora-server set-password ACCOUNT   # replace an account's password
//! retrora-server set-admin ACCOUNT      # make an account an administrator
//! retrora-server set-admin ACCOUNT --revoke   # take that away again
//! retrora-server list-accounts
//! ```
//!
//! `create-account` exists because registering over HTTP makes the *first* account an
//! admin. On a private server that is surprising, and it means an operator cannot create a
//! normal account for someone else without taking that privilege.
//!
//! `set-password` is the other half: creating an account is a one-off, and the obvious
//! follow-up question — what happens when someone forgets theirs — had no answer at all
//! short of editing the database by hand.

// `json!` expands recursively, once per nested key, and the session and profile documents are
// large enough to pass the default limit of 128. These documents are the shape of what the
// client reads, so they are written out in full rather than built up in pieces.
#![recursion_limit = "512"]

#[cfg(feature = "account-service-only")]
mod account_only_assets;
macro_rules! account_bin_asset {
    ($embedded:literal, $relative:literal) => {{
        #[cfg(feature = "account-service-only")]
        { crate::account_only_assets::get($relative) }
        #[cfg(not(feature = "account-service-only"))]
        { include_bytes!($embedded) as &'static [u8] }
    }};
}
mod adminweb;
mod api;
mod auth;
mod beacon;
mod bot_brain;
mod bots;
#[cfg(not(feature = "account-service-only"))]
mod branding;
mod chunker;
mod client_settings;
mod cosmetic_packs;
#[allow(dead_code)]
mod custom_season;
#[cfg(feature = "account-service-only")]
mod account_only_catalog;
mod cosmetics;
mod db;
pub use db::{read_offline_mcp_profile_at, seed_offline_mcp_profile_at};
mod gameplay;
mod gameserver;
mod match_family;
// Internal until a verified native transport can provide exact-build admissions.
#[allow(dead_code)]
mod native_2801_authority;
#[allow(dead_code)]
mod native_2801_readiness;
mod native_2801_bots;
mod native_2801_room;
mod rac;
mod friends;
mod webparties;
mod heightmap;
mod mcp;
mod pass28_rewards;
#[cfg(test)]
mod e2e;
mod moderation;
mod native_admin;
mod native_integrity;
mod og;
#[path = "../../src/purchase_confirmation.rs"]
mod purchase_confirmation;
mod player_settings;
mod remote_config;
mod tls10;
mod discord_link_redemption;
mod authenticator_http;
mod two_factor;
mod verdict;
mod voice;
mod webmatch;
// Cross-play: a real client in the shared match (see crossplay.rs).
mod crossplay;
// The browser match's messages and weapons: the very files the browser game builds, so the two ends agree.
#[path = "../../webport/src/protocol.rs"]
mod protocol;
#[path = "../../webport/src/weapons.rs"]
#[allow(dead_code)]
mod weapons;
mod xmpp;
#[cfg(not(feature = "account-service-only"))]
mod redirect;
mod relay;
#[cfg(not(feature = "account-service-only"))]
mod roblox_server;
#[cfg(not(feature = "account-service-only"))]
mod roblox2016;
#[cfg(test)]
mod tests;
mod tls;

use auth::{AppState, Keys};
use axum::Router;
use std::net::SocketAddr;
use std::path::PathBuf;
use tower_http::cors::{Any, CorsLayer};
use tower_http::trace::TraceLayer;
use tracing_subscriber::EnvFilter;

#[cfg(feature = "account-service-only")]
#[tokio::main]
pub async fn run_cli(args: Vec<String>) -> Result<(), Box<dyn std::error::Error>> {
    match args.as_slice() {
        [] => serve().await,
        [command] if command == "serve" => serve().await,
        _ => Err("account-only build only accepts serve".into()),
    }
}

#[cfg(not(feature = "account-service-only"))]
#[tokio::main]
pub async fn run_cli(args: Vec<String>) -> Result<(), Box<dyn std::error::Error>> {
    let command = args.first().map(String::as_str).unwrap_or("serve");

    match command {
        "serve" => serve().await,
        "stack" => serve_stack().await,
        "og" => og_serve(&args[1..]).await,
        "gameserver" => gameserver::run(&args[1..]),
        "relay" => relay::run(&args[1..]).await,
        "roblox" => roblox_server::run(&args[1..]),
        "redirect" => redirect_command(&args[1..]),
        "rebrand" => rebrand_command(&args[1..]),
        "restore" => restore_command(&args[1..]),
        "create-account" => create_account(&args[1..]),
        "purchase-vbucks" => purchase_vbucks_command(&args[1..]),
        "grant-winterfest-crew" => grant_winterfest_crew_command(&args[1..]),
        "set-password" => set_password(&args[1..]),
        "set-admin" => set_admin(&args[1..]),
        "list-accounts" => list_accounts(&args[1..]),
        "count-accounts" => count_accounts_command(),
        "add-code" => add_code(&args[1..]),
        "list-codes" => list_codes(),
        "remove-code" => remove_code(&args[1..]),
        "set-game-name" => set_game_name(&args[1..]),
        "check-name" => check_name(&args[1..]),
        "ban" => ban_command(&args[1..]),
        "mute" => mute_command(&args[1..]),
        "unmute" => unmute_command(&args[1..]),
        "voiceban" => voiceban_command(&args[1..]),
        "unvoiceban" => unvoiceban_command(&args[1..]),
        "restrict" => restrict_command(&args[1..]),
        "unrestrict" => unrestrict_command(&args[1..]),
        "unban" => unban_command(&args[1..]),
        "list-bans" => list_bans_command(&args[1..]),
        "list-reports" => list_reports_command(&args[1..]),
        "resolve-report" => resolve_report_command(&args[1..]),
        "list-flags" => list_flags_command(&args[1..]),
        "is-admin" => is_admin_command(&args[1..]),
        "issue-token" => issue_token_command(&args[1..]),
        "ensure-key" => ensure_key_command(),
        "admin-web" => adminweb::serve(open_db()?, data_dir()).await,
        "--help" | "-h" | "help" => {
            println!("{}", HELP);
            Ok(())
        }
        other => {
            eprintln!("Unknown command: {other}\n\n{HELP}");
            std::process::exit(2);
        }
    }
}

#[cfg(not(feature = "account-service-only"))]
async fn serve_stack() -> Result<(), Box<dyn std::error::Error>> {
    let (finished, receiver) = tokio::sync::oneshot::channel();
    std::thread::Builder::new()
        .name("retrora-gameserver".into())
        .spawn(move || {
            let result = gameserver::run(&[]).map_err(|error| error.to_string());
            let _ = finished.send(result);
        })?;
    tokio::select! {
        result = serve() => result,
        result = og_serve(&[]) => result,
        result = receiver => {
            let reason = match result {
                Ok(Ok(())) => "game server stopped unexpectedly".to_string(),
                Ok(Err(error)) => format!("game server stopped: {error}"),
                Err(_) => "game server thread stopped unexpectedly".to_string(),
            };
            Err(reason.into())
        }
    }
}

/// Rewrites a client binary so its Epic hostnames point at the local OG server.
///
/// The alternative — editing the hosts file — needs Administrator. The hostnames are
/// UTF-16 constants in the executable, and every one is long enough to hold an address,
/// so they can be replaced in place without installing anything.
/// Renames what the client calls the services, in its binary.
///
/// ```text
/// retrora-server rebrand <client.exe>
/// retrora-server rebrand <client.exe> --check
/// ```
///
/// `--check` reports what would change without writing, which is worth having because the
/// wording is compiled into the executable and a mistake here is only visible by launching
/// the game.
#[cfg(not(feature = "account-service-only"))]
fn rebrand_command(args: &[String]) -> Result<(), Box<dyn std::error::Error>> {
    let Some(exe) = args.first() else {
        eprintln!("usage: retrora-server rebrand <path-to-client.exe> [--check]");
        std::process::exit(2);
    };
    let exe = std::path::PathBuf::from(exe);
    if !exe.is_file() {
        eprintln!("No such file: {}", exe.display());
        std::process::exit(2);
    }

    if args.iter().any(|a| a == "--check") {
        let report = branding::check(&exe)?;
        if report.changed.is_empty() {
            println!("Already worded as Retrora. Nothing to do.");
        } else {
            println!("Would change:");
            for (what, count) in &report.changed {
                println!("  {what} ({count} place{})", if *count == 1 { "" } else { "s" });
            }
        }
        for absent in &report.absent {
            println!("  (not found: {absent})");
        }
        for too_long in &report.too_long {
            eprintln!("  BUG: the replacement for {too_long} is longer than the string it replaces.");
        }
        return Ok(());
    }

    let report = branding::apply(&exe)?;
    if report.changed.is_empty() {
        println!("Already worded as Retrora. Nothing to do.");
        return Ok(());
    }
    println!("Reworded:");
    for (what, count) in &report.changed {
        println!("  {what} ({count} place{})", if *count == 1 { "" } else { "s" });
    }
    println!("\nThe file keeps its exact size, so the client still loads. Undo with:");
    println!("  retrora-server restore {}", exe.display());
    Ok(())
}

#[cfg(not(feature = "account-service-only"))]
fn redirect_command(args: &[String]) -> Result<(), Box<dyn std::error::Error>> {
    let Some(exe) = args.first() else {
        eprintln!("usage: retrora-server redirect <path-to-client.exe> [address]");
        std::process::exit(2);
    };
    let exe = std::path::PathBuf::from(exe);
    if !exe.is_file() {
        eprintln!("No such file: {}", exe.display());
        std::process::exit(2);
    }
    // The port unrecognised hostnames are sent to. Each of Epic's services gets its own
    // port, so the server knows which one is calling from where the connection lands.
    let base_port: u16 = args
        .get(1)
        .and_then(|p| p.parse().ok())
        .unwrap_or_else(|| {
            redirect::PLACEHOLDER
                .rsplit(':')
                .next()
                .and_then(|p| p.parse().ok())
                .unwrap_or(8443)
        });

    match redirect::patch(&exe, base_port) {
        Ok(report) => {
            println!("{}", report.summary());
            println!("\nThe client still speaks HTTPS, so a handshake against a plain-HTTP");
            println!("server will fail. Run `retrora-server og` to serve every service and");
            println!("check the client's log for what it reports next.");
        }
        Err(e) => {
            eprintln!("{e}");
            std::process::exit(1);
        }
    }
    Ok(())
}

/// Puts a redirected client back the way it was.
#[cfg(not(feature = "account-service-only"))]
fn restore_command(args: &[String]) -> Result<(), Box<dyn std::error::Error>> {
    let Some(exe) = args.first() else {
        eprintln!("usage: retrora-server restore <path-to-client.exe>");
        std::process::exit(2);
    };
    let exe = std::path::PathBuf::from(exe);
    match redirect::restore(&exe) {
        Ok(()) => println!("Restored {}", exe.display()),
        Err(e) => {
            eprintln!("{e}");
            std::process::exit(1);
        }
    }
    Ok(())
}

/// Serves the OG stand-in services.
///
/// These answer the account and profile calls a 2017 client makes, which Epic's live
/// services no longer answer. Kept on its own port and its own process-shaped entry point
/// so it is obvious it is a separate thing from the Retrora account API, and easy to stop.
async fn og_serve(args: &[String]) -> Result<(), Box<dyn std::error::Error>> {
    let _ = tracing_subscriber::fmt()
        .with_env_filter(EnvFilter::try_from_default_env().unwrap_or_else(|_| "info".into()))
        .try_init();

    let bind: SocketAddr = std::env::var("RETRORA_OG_BIND")
        .unwrap_or_else(|_| "127.0.0.1:8443".into())
        .parse()?;
    let name = std::env::var("RETRORA_OG_NAME").unwrap_or_else(|_| "Player".into());
    let _ = &name;

    if args.iter().any(|a| a == "--redirect") {
        println!("\nTo point the client at this server, add these to");
        println!("C:\\Windows\\System32\\drivers\\etc\\hosts  (edit as Administrator):\n");
        for host in og::hosts_entries() {
            println!("127.0.0.1\t{host}");
        }
        println!("\nThis machine also needs a certificate the client trusts for those names.");
        println!("The client uses HTTPS and will not fall back, so this is a deliberate step\n");
        println!("rather than something the server can do on its own. See the README.\n");
    }

    let host = std::env::var("RETRORA_OG_HOST").unwrap_or_else(|_| tls::default_host());
    let cert_dir = std::env::var("RETRORA_OG_CERT_DIR")
        .map(std::path::PathBuf::from)
        .unwrap_or_else(|_| std::path::PathBuf::from(".").join("og-certs"));
    let certificate = tls::Certificate::load_or_create(&cert_dir, &host)?;

    println!("\nServing TLS on {bind} as {host}.");
    println!("Certificate: {}", cert_dir.join("og-server.crt").display());
    println!("This certificate is self-signed, so the client will only accept it once");
    println!("it trusts the CA line. To see it:\n");
    println!("  type \"{}\"", certificate.write_ca_pem().lines().next().unwrap_or(""));
    println!("  ... the full PEM is in the file above.\n");

    // One listener per service, on its own port.
    //
    // This is what makes the bare origin answerable. Three of the client's calls arrive
    // with the same method, the same empty body and the same headers, and the only thing
    // that distinguishes them is which of Epic's services they were sent to — which the
    // redirect erases if every hostname goes to one port. Giving each service its own port
    // keeps it: the connection itself says who is calling.
    let certificate = std::sync::Arc::new(certificate);
    let db = open_db().map_err(|e| format!("Account database is required for sign-in: {e}"))?;
    let accounts = db::count_accounts(&db).map_err(|e| format!("Could not read accounts: {e}"))?;
    if accounts == 0 {
        println!("No accounts exist yet. Make one with: retrora-server create-account <name>");
    }
    println!("Checking logins against {accounts} Retrora account(s).");
    println!("Sign in with a username, <username>@retrora.org, or <username>@retrora.local.");
    let state = og::OgState::with_accounts(db);
    let mut listeners = Vec::new();
    let public_tls = public_tls_pem()?;
    if public_tls.is_some() {
        println!("The game services present the public certificate from RETRORA_OG_PUBLIC_CERT; chat keeps its own.");
    }

    for service in og::Service::all() {
        let address: SocketAddr = format!("{}:{}", listen_ip(), service.port()).parse()?;
        let tls_config = if *service == og::Service::Notifications {
            axum_server::tls_rustls::RustlsConfig::from_pem(
                certificate.cert_pem.clone().into_bytes(),
                certificate.key_pem.clone().into_bytes(),
            )
            .await?
        } else if let Some((pub_cert, pub_key)) = public_tls.clone() {
            // Serve the OG CA-signed `*.ol.epicgames.com` leaf when clients keep Epic SNI
            // (e.g. Ch2S2 12.41 libcurl) and the public Let's Encrypt cert for `eu.retrora.org`.
            let resolver = sni_cert_resolver(
                certificate.cert_pem.as_bytes(),
                certificate.key_pem.as_bytes(),
                &pub_cert,
                &pub_key,
            )?;
            let mut server_cfg = rustls::ServerConfig::builder_with_provider(
                std::sync::Arc::new(rustls::crypto::aws_lc_rs::default_provider()),
            )
            .with_safe_default_protocol_versions()?
            .with_no_client_auth()
            .with_cert_resolver(resolver);
            server_cfg.alpn_protocols = vec![b"h2".to_vec(), b"http/1.1".to_vec()];
            axum_server::tls_rustls::RustlsConfig::from_config(std::sync::Arc::new(server_cfg))
        } else {
            axum_server::tls_rustls::RustlsConfig::from_pem(
                certificate.cert_pem.clone().into_bytes(),
                certificate.key_pem.clone().into_bytes(),
            )
            .await?
        };
        let app = og::router_for(state.clone(), *service);
        let handle = axum_server::Handle::new();
        tokio::spawn(shutdown_into(handle.clone()));
        let address_clone = address;
        let service_name = service.name();
        tracing::info!(%address, service = service_name, "OG service listening over TLS");
        tokio::spawn(async move {
            if let Err(e) = axum_server::bind_rustls(address_clone, tls_config)
                .map(|acceptor| verdict::Watch::new(acceptor, service_name))
                .handle(handle)
                .serve(app.into_make_service_with_connect_info::<std::net::SocketAddr>())
                .await
            {
                tracing::error!(%address_clone, service = service_name, "listener stopped: {e}");
            }
        });
        listeners.push(address);
    }

    // The earliest Online Test builds (0.6.x) do not use a host per service: their config names ONE
    // domain and protocol (`[OnlineSubsystemMcp.BaseServiceMcp]`), and every call goes to it over
    // plain HTTP. So there is one more listener, plain HTTP, answering the whole API. It uses the
    // Fortnite service's router, which carries every route the services share.
    {
        let early_port: u16 = std::env::var("RETRORA_OG_EARLY_HTTP").ok().and_then(|v| v.parse().ok()).unwrap_or(8456);
        let address: SocketAddr = format!("{}:{early_port}", listen_ip()).parse()?;
        match tokio::net::TcpListener::bind(address).await {
            Ok(listener) => {
                let app = og::router_for(state.for_early_builds(), og::Service::Fortnite);
                tracing::info!(%address, "early-build API listening over plain HTTP");
                tokio::spawn(async move {
                    if let Err(e) = axum::serve(listener, app.into_make_service_with_connect_info::<SocketAddr>()).await {
                        tracing::error!(%address, "early-build listener stopped: {e}");
                    }
                });
                listeners.push(address);
            }
            Err(e) => tracing::warn!(%address, "early-build API not listening: {e}"),
        }
    }

    let content_port: u16 = std::env::var("RETRORA_OG_CONTENT_HTTP")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(8455);

    println!("\nServing {} services:", listeners.len());
    for address in &listeners {
        println!("  {address}");
    }
    println!("  http://127.0.0.1:{content_port}  (content website, plain HTTP)");

    // The content website's plain-HTTP listener, for the in-game web views. Started after the
    // banner, and it returns rather than blocking - see `og::serve_content_http` for both of
    // those, the second of which is the difference between every service being up and the last
    // two silently never binding.
    if let Err(e) = og::serve_content_http(content_port, state.clone()) {
        tracing::warn!("content website not listening on {content_port}: {e}");
    }
    // The chat server: XMPP on its own port, which is where the client's chat, presence and party
    // traffic goes. A port already taken is a warning, not a failure.
    let xmpp_port: u16 = std::env::var("RETRORA_OG_XMPP").ok().and_then(|v| v.parse().ok()).unwrap_or(5222);
    {
        let address: SocketAddr = format!("{}:{xmpp_port}", listen_ip()).parse()?;
        // The game's chat connection requires TLS, and only offers TLS 1.0, so it is answered by
        // `tls10`. `RETRORA_XMPP_PLAIN=1` runs it without TLS, for tools that cannot speak it.
        let mut chat = if std::env::var_os("RETRORA_XMPP_PLAIN").is_some() {
            xmpp::Xmpp::new()
        } else {
            let xmpp_cert = match tls10::Tls10Acceptor::from_pem(&certificate.cert_pem, &certificate.key_pem) {
                Ok(acceptor) => Ok(acceptor),
                Err(_) => tls::Certificate::load_or_create_xmpp_p256(&cert_dir, &host)
                    .and_then(|c| tls10::Tls10Acceptor::from_pem(&c.cert_pem, &c.key_pem)),
            };
            match xmpp_cert {
                Ok(acceptor) => xmpp::Xmpp::with_tls(std::sync::Arc::new(acceptor)),
                Err(e) => {
                    tracing::warn!("xmpp tls10 disabled: {e}");
                    xmpp::Xmpp::new()
                }
            }
        };
        // A banned account cannot chat either: the account id it signs in with is checked against
        // the ban list, in the same database the game services use.
        if let Ok(db) = open_db() {
            // The chat commands change profiles, which live in the same database the game services use.
            let profiles = std::sync::Arc::new(mcp::Store::with_db(db.clone()));
            chat = chat.with_commands(std::sync::Arc::new(move |account: &str, text: &str| og::chat_command(&profiles, account, text)));
            // Someone in the game is online: friends see them so, as they see a launcher or the Xbox app (`/api/v1/presence`).
            let presence_db = db.clone();
            chat = chat.with_online(std::sync::Arc::new(move |account_id: &str| {
                og::record_xmpp_presence(&presence_db, account_id, "");
            }));
            let build_db = db.clone();
            chat = chat.with_build_note(std::sync::Arc::new(move |account_id: &str, status: &str| {
                og::record_xmpp_presence(&build_db, account_id, status);
            }));
            let offline_db = db.clone();
            chat = chat.with_offline(std::sync::Arc::new(move |account_id: &str| {
                og::record_xmpp_offline(&offline_db, account_id);
            }));
            let invite_db = db.clone();
            chat = chat.with_invite_check(std::sync::Arc::new(move |inviter: &str, invitee: &str| {
                og::block_cross_build_party_invite(&invite_db, inviter, invitee).map(str::to_string)
            }));
            let mute_db = db.clone();
            chat = chat.with_mute_check(std::sync::Arc::new(move |account_id: &str| {
                crate::rac::chat_blocked_account(&mute_db, account_id)
            }));
            chat = chat.with_ban_check(std::sync::Arc::new(move |account_id: &str| {
                u64::from_str_radix(account_id.trim(), 16)
                    .ok()
                    .and_then(|row| i64::try_from(row).ok())
                    .is_some_and(|row| matches!(moderation::active_ban(&db, row), Ok(Some(_))))
            }));
        }
        // `RETRORA_XMPP_TEST_PORT=<port>`: the same chat server without TLS on 127.0.0.1 only, for local test clients.
        if let Some(port) = std::env::var("RETRORA_XMPP_TEST_PORT").ok().and_then(|v| v.parse::<u16>().ok()) {
            let plain = chat.plain();
            let test_address: SocketAddr = ([127, 0, 0, 1], port).into();
            tokio::spawn(async move {
                if let Err(e) = plain.serve(test_address).await {
                    tracing::warn!(%test_address, "test chat listener not listening: {e}");
                }
            });
            println!("  127.0.0.1:{port}  (chat server, plain, for test tools)");
        }
        tokio::spawn(async move {
            if let Err(e) = chat.serve(address).await {
                tracing::warn!(%address, "chat server not listening: {e}");
            }
        });
        println!("  127.0.0.1:{xmpp_port}  (chat server, XMPP)");
    }
    // Voice chat's account service. Optional: a port already taken is a warning, not a failure.
    let voice_port: u16 = std::env::var("RETRORA_OG_VOICE_HTTP").ok().and_then(|v| v.parse().ok()).unwrap_or(80);
    match og::serve_voice_http(voice_port, open_db().ok()) {
        Ok(()) => println!("  http://127.0.0.1:{voice_port}  (voice chat service, plain HTTP)"),
        Err(e) => tracing::warn!("voice service not listening on {voice_port}: {e}"),
    }
    // The voice chat itself: SIP over UDP plus the audio mixer (see `voice.rs`). `RETRORA_VOICE_PUBLIC_IP` is the
    // address clients are told to send audio to (the server's public address when it is hosted).
    let sip_port: u16 = std::env::var("RETRORA_OG_VOICE_SIP").ok().and_then(|v| v.parse().ok()).unwrap_or(5060);
    let public_ip = std::env::var("RETRORA_VOICE_PUBLIC_IP").unwrap_or_else(|_| "127.0.0.1".into());
    match format!("{}:{sip_port}", listen_ip()).parse().ok().map(|a| voice::start_with_db(a, public_ip, open_db().ok())) {
        Some(Ok(v)) => {
            println!("  udp {}  (voice chat, SIP + audio mixer)", v.sip_addr);
            std::mem::forget(v);
        }
        Some(Err(e)) => tracing::warn!("voice SIP server not listening on {sip_port}: {e}"),
        None => tracing::warn!("voice SIP server: bad listen address"),
    }
    println!("\nEach is on its own port, so a bare GET on each means something different: the");
    println!("account port answers with an account, the lightswitch port with UP.\n");

    // Stay up until interrupted.
    shutdown().await;
    Ok(())
}

/// Bridges the shared Ctrl-C handler onto an axum-server handle.
///
/// axum-server's graceful shutdown is driven by its own handle rather than a future, so
/// the same signal handling as the rest of the server is reused here.
async fn shutdown_into(handle: axum_server::Handle<std::net::SocketAddr>) {
    shutdown().await;
    handle.graceful_shutdown(Some(std::time::Duration::from_secs(3)));
}

fn public_tls_pem() -> Result<Option<(Vec<u8>, Vec<u8>)>, String> {
    let (Some(cert), Some(key)) = (std::env::var_os("RETRORA_OG_PUBLIC_CERT"), std::env::var_os("RETRORA_OG_PUBLIC_KEY")) else {
        return Ok(None);
    };
    let read = |path: std::ffi::OsString| {
        std::fs::read(&path).map_err(|e| format!("Couldn't read {}: {e}", std::path::Path::new(&path).display()))
    };
    Ok(Some((read(cert)?, read(key)?)))
}

#[derive(Debug)]
struct SniCertResolver {
    epic: std::sync::Arc<rustls::sign::CertifiedKey>,
    public: std::sync::Arc<rustls::sign::CertifiedKey>,
}

fn sni_is_epic_host(name: &str) -> bool {
    let lower = name.trim_end_matches('.').to_ascii_lowercase();
    lower == "epicgames.com"
        || lower.ends_with(".epicgames.com")
        || lower == "epicgames.dev"
        || lower.ends_with(".epicgames.dev")
        || lower == "epicgames.net"
        || lower.ends_with(".epicgames.net")
        || lower == "unrealengine.com"
        || lower.ends_with(".unrealengine.com")
        || lower == "fortnite.com"
        || lower.ends_with(".fortnite.com")
}

impl rustls::server::ResolvesServerCert for SniCertResolver {
    fn resolve(&self, client_hello: rustls::server::ClientHello<'_>) -> Option<std::sync::Arc<rustls::sign::CertifiedKey>> {
        if client_hello.server_name().is_some_and(sni_is_epic_host) {
            Some(std::sync::Arc::clone(&self.epic))
        } else {
            Some(std::sync::Arc::clone(&self.public))
        }
    }
}

fn load_certified_key(cert_pem: &[u8], key_pem: &[u8]) -> Result<std::sync::Arc<rustls::sign::CertifiedKey>, String> {
    use rustls_pki_types::pem::PemObject;
    let certs: Vec<rustls_pki_types::CertificateDer<'static>> =
        rustls_pki_types::CertificateDer::pem_slice_iter(cert_pem)
            .collect::<Result<Vec<_>, _>>()
            .map_err(|e| format!("Invalid TLS certificate PEM: {e}"))?;
    if certs.is_empty() {
        return Err("TLS certificate PEM contained no certificates".into());
    }
    let key = rustls_pki_types::PrivateKeyDer::from_pem_slice(key_pem)
        .map_err(|e| format!("Invalid TLS private key PEM: {e}"))?;
    let signing_key = rustls::crypto::aws_lc_rs::default_provider()
        .key_provider
        .load_private_key(key)
        .map_err(|e| format!("Could not load TLS private key: {e}"))?;
    Ok(std::sync::Arc::new(rustls::sign::CertifiedKey::new(certs, signing_key)))
}

fn sni_cert_resolver(
    epic_cert: &[u8],
    epic_key: &[u8],
    public_cert: &[u8],
    public_key: &[u8],
) -> Result<std::sync::Arc<dyn rustls::server::ResolvesServerCert>, String> {
    Ok(std::sync::Arc::new(SniCertResolver {
        epic: load_certified_key(epic_cert, epic_key)?,
        public: load_certified_key(public_cert, public_key)?,
    }))
}

#[cfg(test)]
mod sni_tests {
    use super::sni_is_epic_host;

    #[test]
    fn sni_routes_epic_domains_to_og_leaf_and_retrora_to_public_cert() {
        assert!(sni_is_epic_host("account-public-service-prod.ol.epicgames.com"));
        assert!(sni_is_epic_host("api.epicgames.dev."));
        assert!(sni_is_epic_host("content-controls-prod.ol.epicgames.net"));
        assert!(sni_is_epic_host("datarouter.unrealengine.com"));
        assert!(!sni_is_epic_host("eu.retrora.org"));
        assert!(!sni_is_epic_host("retrora.org"));
        assert!(!sni_is_epic_host("notepicgames.com"));
    }
}

const HELP: &str = "\
Retrora backend

USAGE:
    retrora-server [serve]                       Start the account and build API (default)
    retrora-server og [--redirect]               Start the OG stand-in services
    retrora-server stack                         Start the account API, OG services and shared game server
    retrora-server relay [port]                  The friends' relay for playing on a local server (default 7795)
    retrora-server redirect <client.exe> [addr]  Point a client's hostnames at the OG server
    retrora-server restore <client.exe>          Undo that
    retrora-server create-account <name> [--admin] [--if-missing]
    retrora-server purchase-vbucks <name> <amount> <purchase-id>
    retrora-server grant-winterfest-crew <name>    Grant December 2023 Crew rewards once
    retrora-server count-accounts
    retrora-server set-password <account>
    retrora-server list-accounts
    retrora-server set-game-name <account> <fortnite|roblox> <name>
    retrora-server check-name <fortnite|roblox> <name>
    retrora-server ban <player> <reason...> [--days N]   Ban an account (for good without --days)
    retrora-server unban <player>
    retrora-server mute <player> [--minutes N]           Stops their chat (for good without --minutes)
    retrora-server unmute <player>
    retrora-server voiceban <player> [--minutes N]       Stops their voice chat (for good without --minutes)
    retrora-server unvoiceban <player>
    retrora-server list-bans [--all]
    retrora-server list-reports [--all]
    retrora-server resolve-report <number> <actioned|dismissed>
    retrora-server list-flags [player]                   What the cheat detector has noticed
    retrora-server is-admin <player>                     Prints yes or no
    (list-bans, list-reports and list-flags take --json, for the launcher)

ENVIRONMENT:
    RETRORA_BIND       Account API address           (default 127.0.0.1:8787)
    RETRORA_OG_BIND    OG services address            (default 127.0.0.1:8443)
    RETRORA_OG_NAME    Display name the OG client sees (default Player)
    RETRORA_DATA       Database, keys, build chunks  (default ./data)
    RETRORA_CORS       Allowed origins, comma separated (default any)
    RETRORA_NEW_PASSWORD   Password for create-account
    RETRORA_REALM      Domain accounts are addressed under (default retrora.local)
    RETRORA_OWNER      Account that is always admin        (default hitboyxx23)

NOTES:
    create-account reads the password from the environment or prompts without echoing.
    It is never taken as a command-line argument, so it cannot end up in shell history
    or a process listing.

    An account is addressed as <name>@<realm>, so picking a username picks the address.
    A login may be given bare or as the full address; anything after @ is ignored, so
    accounts keep working when RETRORA_REALM moves to a bought domain.

    In-game names are per game. Fortnite and Roblox have separate namespaces, so the
    same name can be held once in each, and renaming in one does not touch the other.";

/// Where the database and signing key live.
/// The address the game services listen on: this PC only by default; a public server sets
/// `RETRORA_OG_LISTEN=0.0.0.0`.
pub fn listen_ip() -> String {
    std::env::var("RETRORA_OG_LISTEN").ok().filter(|s| !s.trim().is_empty()).unwrap_or_else(|| "127.0.0.1".into())
}

fn data_dir() -> PathBuf {
    PathBuf::from(std::env::var("RETRORA_DATA").unwrap_or_else(|_| "./data".into()))
}

/// Opens the database without starting a listener, for the account commands.
fn open_db() -> Result<db::Db, String> {
    let path = data_dir().join("retrora.db");
    Ok(std::sync::Arc::new(std::sync::Mutex::new(db::open(&path)?)))
}

pub fn local_account(directory: &std::path::Path, username: &str, password: &str, register: bool) -> Result<String, String> {
    let username = username.trim();
    if register && !db::valid_username(username) {
        return Err("Usernames are 3–24 characters and can contain letters, digits, dashes and underscores.".into());
    }
    if register && password.len() < 8 {
        return Err("Passwords need at least 8 characters.".into());
    }
    let database = std::sync::Arc::new(std::sync::Mutex::new(db::open(&directory.join("retrora.db"))?));
    if register {
        let hash = auth::hash_password(password)?;
        return db::create_account(&database, username, &hash, false).map(|account| account.username);
    }
    db::account_by_name(&database, username)?
        .filter(|account| auth::verify_password(password, &account.password_hash))
        .map(|account| account.username)
        .ok_or_else(|| "That username and password don't match an account on this device.".into())
}

#[cfg(test)]
#[test]
fn local_account_checks_saved_password_and_preserves_username() {
    let directory = tempfile::tempdir().unwrap();
    let sign_in = |name, password| local_account(directory.path(), name, password, false);
    assert!(sign_in("LocalPlayer", "test-pass-123").is_err());
    assert!(local_account(directory.path(), "player@example.com", "test-pass-123", true).is_err());
    assert!(local_account(directory.path(), "LocalPlayer", "short", true).is_err());
    assert_eq!(local_account(directory.path(), " LocalPlayer ", "test-pass-123", true).unwrap(), "LocalPlayer");
    assert!(sign_in("LocalPlayer", "different-pass").is_err());
    assert!(local_account(directory.path(), "localplayer", "different-pass", true).is_err());
    assert_eq!(sign_in("localplayer", "test-pass-123").unwrap(), "LocalPlayer");
}

/// Creates an account without an HTTP round trip.
/// Prints the number of accounts and nothing else.
///
/// A separate command rather than a flag on `list-accounts` because its caller is the
/// launcher, which needs a number it can compare and cannot afford prose it has to parse
/// around. The exit code carries the same information, so a caller that only wants "are there
/// any" does not have to read stdout at all.
fn count_accounts_command() -> Result<(), Box<dyn std::error::Error>> {
    let db = open_db()?;
    println!("{}", db::count_accounts(&db)?);
    Ok(())
}

fn purchase_vbucks_command(args: &[String]) -> Result<(), Box<dyn std::error::Error>> {
    if args.len() != 3 {
        return Err("purchase-vbucks needs an account name, pack amount and purchase id".into());
    }
    let database = open_db()?;
    let account = db::account_by_name(&database, &args[0])?.ok_or("The local player account was not found.")?;
    let amount = args[1].parse::<i64>().map_err(|_| "The V-Bucks pack is invalid.")?;
    let balance = api::credit_vbucks(&database, &account, amount, &args[2])?;
    println!("{balance}");
    Ok(())
}

fn grant_winterfest_crew_command(args: &[String]) -> Result<(), Box<dyn std::error::Error>> {
    let [name] = args else {
        return Err("grant-winterfest-crew requires exactly one account name".into());
    };
    let database = open_db()?;
    let account = db::account_by_name(&database, name)?.ok_or("The player account was not found.")?;
    if mcp::grant_winterfest_crew_pack(&database, account.id)? {
        println!("Granted the December 2023 Crew Pack to {}.", account.username);
    } else {
        println!("{} already received the December 2023 Crew Pack.", account.username);
    }
    Ok(())
}

fn create_account(args: &[String]) -> Result<(), Box<dyn std::error::Error>> {
    let name = args.first().ok_or("create-account needs a username")?;
    let is_admin = args.iter().any(|a| a == "--admin");
    // The launcher calls this on every start, so it must not fail on an account that is
    // already there, and it must never touch one that exists: a launcher that re-set the
    // password on each launch would quietly undo a password the player had just changed.
    let if_missing = args.iter().any(|a| a == "--if-missing");

    if !db::valid_username(name) {
        eprintln!("Usernames are 3-24 characters: letters, digits, dash or underscore.");
        std::process::exit(2);
    }

    if if_missing {
        let db = open_db()?;
        if db::account_by_name(&db, name.trim())?.is_some() {
            println!("unchanged");
            return Ok(());
        }
        // Falls through to the create below, so the account is made with the same checks.
    }

    let password = match std::env::var("RETRORA_NEW_PASSWORD") {
        Ok(p) => p,
        // Not a terminal, so there is nobody to ask. Reported rather than left to hang on a
        // prompt that will never be answered.
        Err(_) if if_missing => {
            eprintln!("No password available, and the account does not exist yet.");
            std::process::exit(2);
        }
        Err(_) => prompt_for_password()?,
    };
    if password.len() < 8 {
        eprintln!("Passwords need at least 8 characters.");
        std::process::exit(2);
    }

    let db = open_db()?;
    let hash = auth::hash_password(&password)?;
    let account = db::create_account(&db, name.trim(), &hash, is_admin)?;

    println!("Created account {} (admin: {})", account.username, account.is_admin);
    // Both spellings, because both work.
    //
    // `username_from_login` discards whatever follows the `@`, so the local part is what
    // identifies the account and either domain reaches the same one. Printing only the
    // current realm would be correct but would leave someone who later meets the other one
    // unsure whether it is a second account or a typo - and the answer is "the same account".
    let addresses = db::sign_in_addresses(&account.username);
    println!();
    println!("  Sign in with EITHER of these, and the password you just chose:");
    println!();
    for address in &addresses {
        println!("    {address}");
    }
    println!();
    println!("  Both are the same account. The part before the @ is what identifies it,");
    println!("  so either domain works and neither is a separate login.");
    if db::is_owner(&account.username) {
        println!("This is the owner account, so it is an administrator.");
    }
    println!("They can sign in at POST /api/v1/auth/login.");
    println!(
        "Pick their in-game names with: retrora-server set-game-name {} <{}> <name>",
        account.username,
        db::GAMES.join("|")
    );
    Ok(())
}

/// Replaces an account's password.
///
/// The account is named the way it signs in — `name` or `name@realm`, either case — and the
/// new password is read from the environment or prompted for without echoing, exactly as
/// `create-account` does it. It is never taken as an argument, so it cannot end up in shell
/// history or in a process listing.
///
/// There is no requirement to know the old password: this is the operator's own tool for
/// getting someone back in, and an operator who has lost the password is the case it exists
/// for.
fn set_password(args: &[String]) -> Result<(), Box<dyn std::error::Error>> {
    let login = args.first().ok_or("set-password needs an account name or address")?;

    let password = match std::env::var("RETRORA_NEW_PASSWORD") {
        Ok(p) => p,
        Err(_) => prompt_for_password()?,
    };
    if password.len() < 8 {
        eprintln!("Passwords need at least 8 characters.");
        std::process::exit(2);
    }

    let db = open_db()?;
    let hash = auth::hash_password(&password)?;
    let account = db::set_password(&db, login, &hash)?;

    println!("Changed the password for {}", account.username);
    println!("They can now sign in as {}", db::email_for(&account.username));
    Ok(())
}

/// Grants or takes away administrator rights.
///
/// The account is named the way it signs in - `name` or `name@realm`, either case - and there is
/// no password involved, because making somebody an admin is not a thing that should need one.
///
/// **The owner cannot be demoted.** `RETRORA_OWNER` is an administrator whether or not the flag
/// says so, and clearing the flag on that one account would leave a server whose owner has to get
/// back in over SSH. Refused here rather than discovered afterwards.
fn set_admin(args: &[String]) -> Result<(), Box<dyn std::error::Error>> {
    let login = args.first().ok_or("set-admin needs an account name or address")?;
    let grant = !args.iter().skip(1).any(|a| a == "--revoke" || a == "--remove");
    if !grant && db::is_owner(db::username_from_login(login)) {
        eprintln!("That is the owner account, and the owner always keeps admin.");
        std::process::exit(2);
    }
    let db = open_db()?;
    let account = db::set_admin(&db, login, grant)?;
    println!(
        "{} is {} an administrator now.",
        account.username,
        if grant { "an" } else { "no longer" }
    );
    if grant {
        println!("They can sign in at the admin panel as {}", db::email_for(&account.username));
    }
    Ok(())
}

/// Creates or replaces a code players can redeem.
///
/// A code is what a creator shares with their followers, so the two things that matter are
/// that it is easy to type and that many people can use it: the code itself has no spaces or
/// punctuation, and the use limit defaults to unlimited rather than to one.
///
/// ```text
/// retrora-server add-code HITBOYXX23 --fortnite --grant '{"currency":{"item":"Mats","amount":500}}'
/// ```
fn add_code(args: &[String]) -> Result<(), Box<dyn std::error::Error>> {
    let Some(code) = args.first() else {
        eprintln!("add-code needs a code, for example: retrora-server add-code MYCODE");
        std::process::exit(2);
    };

    // `--fortnite` / `--roblox` pick the game; neither means the code works in both.
    let game = if args.iter().any(|a| a == "--fortnite") {
        "fortnite"
    } else if args.iter().any(|a| a == "--roblox") {
        "roblox"
    } else {
        ""
    };

    // What the code grants, as a JSON object.
    //
    // `--grant` takes it as one argument, which works in a shell that does not reinterpret
    // quotes. `--grant-file` reads it from a file, because a JSON object full of quotes is
    // exactly the sort of thing a shell will helpfully mangle, and this is a value a person
    // will be typing by hand.
    let grants = match args.iter().position(|a| a == "--grant-file") {
        Some(i) => {
            let path = args
                .get(i + 1)
                .ok_or("--grant-file needs a path after it")?;
            std::fs::read_to_string(path)
                .map_err(|e| format!("Couldn't read {path}: {e}"))?
        }
        None => match args.iter().position(|a| a == "--grant") {
            Some(i) => args
                .get(i + 1)
                .cloned()
                .ok_or("--grant needs a JSON object after it")?,
            None => "{}".to_string(),
        },
    };

    // `--uses N` limits how many players may redeem it. Absent means unlimited.
    let max_uses = match args.iter().position(|a| a == "--uses") {
        Some(i) => args
            .get(i + 1)
            .and_then(|v| v.parse::<i64>().ok())
            .ok_or("--uses needs a number after it")?,
        None => 0,
    };

    let db = open_db()?;
    let saved = db::put_code(&db, code, game, &grants, max_uses)?;

    println!("Saved code {}", saved.code);
    if saved.game.is_empty() {
        println!("Applies to every game.");
    } else {
        println!("Applies to {}.", saved.game);
    }
    println!("Use limit: {}", if saved.max_uses == 0 { "unlimited".to_string() } else { saved.max_uses.to_string() });
    if saved.grants.as_object().is_some_and(|g| !g.is_empty()) {
        println!("Grants: {}", saved.grants);
    } else {
        println!("Grants nothing on its own — the code exists to be a creator's handle.");
    }
    Ok(())
}

fn list_codes() -> Result<(), Box<dyn std::error::Error>> {
    let db = open_db()?;
    let codes = db::all_codes(&db)?;
    if codes.is_empty() {
        println!("No codes yet. Add one with: retrora-server add-code <code>");
        return Ok(());
    }

    println!("{:<24} {:<9} {:>7} {:>9}  {}", "CODE", "GAME", "USES", "LIMIT", "GRANTS");
    for c in &codes {
        let uses = db::code_uses(&db, &c.code)?;
        let game = if c.game.is_empty() { "any" } else { &c.game };
        let limit = if c.max_uses == 0 { "—".to_string() } else { c.max_uses.to_string() };
        let grants = if c.grants.as_object().is_some_and(|g| !g.is_empty()) {
            c.grants.to_string()
        } else {
            "—".to_string()
        };
        println!("{:<24} {:<9} {:>7} {:>9}  {}", c.code, game, uses, limit, grants);
    }
    Ok(())
}

fn remove_code(args: &[String]) -> Result<(), Box<dyn std::error::Error>> {
    let Some(code) = args.first() else {
        eprintln!("remove-code needs a code");
        std::process::exit(2);
    };
    let db = open_db()?;
    if db::delete_code(&db, code)? {
        println!("Removed {code}.");
    } else {
        println!("There is no code called {code}.");
    }
    Ok(())
}

/// Sets a player's name in one game.
///
/// The games have separate namespaces, so this is per game by design: a player may be one
/// name in Fortnite and another in Roblox, and taking a name in one leaves it free in the
/// other.
fn set_game_name(args: &[String]) -> Result<(), Box<dyn std::error::Error>> {
    let (account, game, name) = match args {
        [account, game, name] => (account, game, name),
        _ => {
            eprintln!(
                "usage: retrora-server set-game-name <account> <{}> <name>",
                db::GAMES.join("|")
            );
            std::process::exit(2);
        }
    };

    let db = open_db()?;
    // The account may be named bare or as a full address; both identify the same player.
    let who = db::username_from_login(account);
    let Some(found) = db::account_by_name(&db, who)? else {
        eprintln!("No account called {who}.");
        std::process::exit(2);
    };

    match db::set_game_name(&db, found.id, game, name) {
        Ok(()) => {
            println!("{} is now {name} in {game}.", found.username);
            Ok(())
        }
        Err(e) => {
            eprintln!("{e}");
            std::process::exit(2);
        }
    }
}

/// Reports whether a name is free in one game, which is what a signup screen needs.
fn check_name(args: &[String]) -> Result<(), Box<dyn std::error::Error>> {
    let (game, name) = match args {
        [game, name] => (game, name),
        _ => {
            eprintln!("usage: retrora-server check-name <{}> <name>", db::GAMES.join("|"));
            std::process::exit(2);
        }
    };

    let db = open_db()?;
    if !db::valid_game(game) {
        eprintln!("Unknown game: {game}. Pick one of {}.", db::GAMES.join(", "));
        std::process::exit(2);
    }
    if !db::valid_username(name) {
        println!("{name} is not a usable name: 3-24 characters, letters, digits, dash or underscore.");
        std::process::exit(1);
    }

    if db::game_name_available(&db, game, name)? {
        println!("{name} is free in {game}.");
        Ok(())
    } else {
        println!("{name} is already taken in {game}.");
        std::process::exit(1);
    }
}

/// Reads a password without echoing it, falling back to a visible warning if the
/// console cannot be switched out of cooked mode.
fn prompt_for_password() -> Result<String, Box<dyn std::error::Error>> {
    eprint!("Password: ");
    let mut password = String::new();
    if std::io::stdin().read_line(&mut password).is_err() {
        eprintln!();
        eprintln!("Could not read a password. Set RETRORA_NEW_PASSWORD and try again.");
        std::process::exit(2);
    }
    eprintln!();
    Ok(password.trim().to_string())
}

fn list_accounts(args: &[String]) -> Result<(), Box<dyn std::error::Error>> {
    let db = open_db()?;
    if args.iter().any(|a| a == "--json") {
        let needle = args.windows(2).find(|pair| pair[0] == "--q").map(|pair| pair[1].to_lowercase()).unwrap_or_default();
        let rows: Vec<serde_json::Value> = db::all_accounts(&db)?
            .into_iter()
            .filter(|account| needle.is_empty() || account.username.to_lowercase().contains(&needle))
            .map(|account| {
                serde_json::json!({
                    "id": account.id,
                    "username": account.username,
                    "is_admin": account.is_admin || db::is_owner(&account.username),
                    "created_at": account.created_at,
                    "profiles": account.profiles,
                    "banned": moderation::active_ban(&db, account.id).ok().flatten().is_some(),
                    "muted": moderation::is_muted(&db, account.id).unwrap_or(false),
                    "voice_banned": moderation::is_voice_banned(&db, account.id).unwrap_or(false),
                    "restricted": moderation::is_public_restricted(&db, account.id).unwrap_or(false),
                })
            })
            .collect();
        println!("{}", serde_json::to_string(&rows)?);
        return Ok(());
    }
    let conn = db.lock().map_err(|_| "database unavailable")?;
    let mut stmt = conn
        .prepare("SELECT username, is_admin, created_at FROM accounts ORDER BY id")
        .map_err(|e| format!("could not read accounts: {e}"))?;
    let rows = stmt
        .query_map([], |row| {
            Ok((row.get::<_, String>(0)?, row.get::<_, i64>(1)? != 0, row.get::<_, i64>(2)?))
        })
        .map_err(|e| format!("could not read accounts: {e}"))?;

    println!("{:<24} {:<6} {}", "USERNAME", "ADMIN", "CREATED");
    for row in rows {
        let (name, admin, created) = row.map_err(|e| format!("could not read accounts: {e}"))?;
        let when = chrono_like(created);
        println!("{name:<24} {admin:<6} {when}");
    }
    Ok(())
}

// ---------------------------------------------------------------------------
// Moderation, from the command line
// ---------------------------------------------------------------------------

/// An account by account name or in-game name.
fn find_player(db: &db::Db, name: &str) -> Result<db::Account, String> {
    let who = db::username_from_login(name);
    db::account_by_name(db, who)?
        .or(db::account_by_game_name(db, "fortnite", name)?)
        .or(db::account_by_game_name(db, "roblox", name)?)
        .ok_or_else(|| format!("There is no player called {name}."))
}

fn ban_command(args: &[String]) -> Result<(), Box<dyn std::error::Error>> {
    let name = args.first().ok_or("ban needs a player")?;
    let mut days: Option<i64> = None;
    let mut reason: Vec<&str> = Vec::new();
    let mut it = args[1..].iter();
    while let Some(a) = it.next() {
        if a == "--days" {
            days = Some(it.next().ok_or("--days needs a number")?.parse().map_err(|_| "--days needs a number")?);
        } else {
            reason.push(a);
        }
    }
    let reason = reason.join(" ");
    if reason.trim().is_empty() {
        return Err("A ban needs a reason, which the player is shown.".into());
    }
    let db = open_db()?;
    let player = find_player(&db, name)?;
    if db::is_owner(&player.username) {
        return Err("The owner can't be banned.".into());
    }
    moderation::ban(&db, player.id, &reason, &db::owner(), days)?;
    match days {
        Some(d) if d > 0 => println!("Banned {} for {d} day(s): {reason}", player.username),
        _ => println!("Banned {} for good: {reason}", player.username),
    }
    Ok(())
}

fn restrict_command(args: &[String]) -> Result<(), Box<dyn std::error::Error>> {
    let name = args.first().ok_or("restrict needs a player")?;
    let mut minutes: Option<i64> = None;
    let mut it = args[1..].iter();
    while let Some(a) = it.next() {
        if a == "--minutes" {
            minutes = Some(it.next().ok_or("--minutes needs a number")?.parse().map_err(|_| "--minutes needs a number")?);
        }
    }
    let db = open_db()?;
    let player = find_player(&db, name)?;
    if db::is_owner(&player.username) {
        return Err("The owner can't be restricted.".into());
    }
    moderation::restrict_public(&db, player.id, "RAC: public play restricted by an admin.", minutes)?;
    match minutes {
        Some(m) if m > 0 => println!("Restricted public play for {} for {m} minute(s).", player.username),
        _ => println!("Restricted public play for {} until lifted.", player.username),
    }
    Ok(())
}

fn unrestrict_command(args: &[String]) -> Result<(), Box<dyn std::error::Error>> {
    let name = args.first().ok_or("unrestrict needs a player")?;
    let db = open_db()?;
    let player = find_player(&db, name)?;
    if moderation::unrestrict_public(&db, player.id)? {
        println!("Lifted the public-play restriction on {}.", player.username);
    } else {
        println!("{} is not restricted.", player.username);
    }
    Ok(())
}

fn mute_command(args: &[String]) -> Result<(), Box<dyn std::error::Error>> {
    let name = args.first().ok_or("mute needs a player")?;
    let mut minutes: Option<i64> = None;
    let mut it = args[1..].iter();
    while let Some(a) = it.next() {
        if a == "--minutes" {
            minutes = Some(it.next().ok_or("--minutes needs a number")?.parse().map_err(|_| "--minutes needs a number")?);
        }
    }
    let db = open_db()?;
    let player = find_player(&db, name)?;
    if db::is_owner(&player.username) {
        return Err("The owner can't be muted.".into());
    }
    moderation::mute(&db, player.id, &db::owner(), minutes)?;
    match minutes {
        Some(m) if m > 0 => println!("Muted {} for {m} minute(s).", player.username),
        _ => println!("Muted {} until lifted.", player.username),
    }
    Ok(())
}

fn voiceban_command(args: &[String]) -> Result<(), Box<dyn std::error::Error>> {
    let name = args.first().ok_or("voiceban needs a player")?;
    let mut minutes: Option<i64> = None;
    let mut it = args[1..].iter();
    while let Some(a) = it.next() {
        if a == "--minutes" {
            minutes = Some(it.next().ok_or("--minutes needs a number")?.parse().map_err(|_| "--minutes needs a number")?);
        }
    }
    let db = open_db()?;
    let player = find_player(&db, name)?;
    if db::is_owner(&player.username) {
        return Err("The owner can't be voice banned.".into());
    }
    moderation::voice_ban(&db, player.id, &db::owner(), minutes)?;
    match minutes {
        Some(m) if m > 0 => println!("Voice banned {} for {m} minute(s).", player.username),
        _ => println!("Voice banned {} until lifted.", player.username),
    }
    Ok(())
}

fn unvoiceban_command(args: &[String]) -> Result<(), Box<dyn std::error::Error>> {
    let name = args.first().ok_or("unvoiceban needs a player")?;
    let db = open_db()?;
    let player = find_player(&db, name)?;
    if moderation::unvoice_ban(&db, player.id)? {
        println!("{} can use voice chat again.", player.username);
    } else {
        println!("{} isn't voice banned.", player.username);
    }
    Ok(())
}

fn unmute_command(args: &[String]) -> Result<(), Box<dyn std::error::Error>> {
    let name = args.first().ok_or("unmute needs a player")?;
    let db = open_db()?;
    let player = find_player(&db, name)?;
    if moderation::unmute(&db, player.id)? {
        println!("{} can chat again.", player.username);
    } else {
        println!("{} isn't muted.", player.username);
    }
    Ok(())
}

fn unban_command(args: &[String]) -> Result<(), Box<dyn std::error::Error>> {
    let name = args.first().ok_or("unban needs a player")?;
    let db = open_db()?;
    let player = find_player(&db, name)?;
    if moderation::unban(&db, player.id, &db::owner())? {
        println!("Lifted the ban on {}.", player.username);
    } else {
        println!("{} isn't banned.", player.username);
    }
    Ok(())
}

fn list_bans_command(args: &[String]) -> Result<(), Box<dyn std::error::Error>> {
    let db = open_db()?;
    let all = args.iter().any(|a| a == "--all");
    if args.iter().any(|a| a == "--json") {
        println!("{}", serde_json::to_string(&moderation::list_bans(&db, !all)?)?);
        return Ok(());
    }
    println!("{:<20} {:<12} {:<22} {}", "PLAYER", "BY", "ENDS", "REASON");
    for b in moderation::list_bans(&db, !all)? {
        let ends = match (b.lifted_at, b.expires_at) {
            (Some(t), _) => format!("lifted {}", chrono_like(t)),
            (None, Some(t)) => chrono_like(t),
            (None, None) => "never".into(),
        };
        println!("{:<20} {:<12} {:<22} {}", b.username, b.banned_by, ends, b.reason);
    }
    Ok(())
}

fn list_reports_command(args: &[String]) -> Result<(), Box<dyn std::error::Error>> {
    let db = open_db()?;
    let status = if args.iter().any(|a| a == "--all") { None } else { Some("open") };
    if args.iter().any(|a| a == "--json") {
        println!("{}", serde_json::to_string(&moderation::reports(&db, status)?)?);
        return Ok(());
    }
    println!("{:<5} {:<16} {:<16} {:<10} {}", "NO.", "REPORTER", "TARGET", "STATUS", "REASON");
    for r in moderation::reports(&db, status)? {
        println!("{:<5} {:<16} {:<16} {:<10} {} {}", r.id, r.reporter, r.target, r.status, r.reason, if r.detail.is_empty() { String::new() } else { format!("- {}", r.detail) });
    }
    Ok(())
}

fn resolve_report_command(args: &[String]) -> Result<(), Box<dyn std::error::Error>> {
    let id: i64 = args.first().ok_or("resolve-report needs a number")?.parse().map_err(|_| "the report number is a number")?;
    let status = args.get(1).ok_or("resolve-report needs actioned or dismissed")?;
    let db = open_db()?;
    if moderation::resolve_report(&db, id, status, &db::owner())? {
        println!("Report {id} closed as {status}.");
        Ok(())
    } else {
        Err(format!("There is no open report {id}.").into())
    }
}

/// `issue-token NAME`: an ordinary short-lived access token for an account, signed with this server's key (for an operator's
/// end-to-end checks, such as the relay pass-through test; whoever runs this already holds the key and the database).
fn issue_token_command(args: &[String]) -> Result<(), Box<dyn std::error::Error>> {
    let name = args.first().ok_or("issue-token needs an account")?;
    let token = crossplay::token_for(name).ok_or("no such account, or this server has no signing key")?;
    println!("{token}");
    Ok(())
}

/// `ensure-key`: creates the signing key if this data folder has none, and prints its path.
///
/// The key is what signs a sign-in token, and it used to be created only when the account API
/// started. A PC that hosts with `retrora host` and never ran that API therefore had no key, so
/// `issue-token` failed and the friends' relay refused the host — a join code was impossible on a
/// fresh install. This command makes the key without starting a listener.
fn ensure_key_command() -> Result<(), Box<dyn std::error::Error>> {
    let path = data_dir().join("signing.key");
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let existed = path.is_file();
    crate::auth::Keys::load(&path)?;
    println!("{} {}", if existed { "kept" } else { "created" }, path.display());
    Ok(())
}

fn is_admin_command(args: &[String]) -> Result<(), Box<dyn std::error::Error>> {
    let name = args.first().ok_or("is-admin needs a player")?;
    let db = open_db()?;
    let yes = match find_player(&db, name) {
        Ok(a) => a.is_admin || db::is_owner(&a.username),
        Err(_) => false,
    };
    println!("{}", if yes { "yes" } else { "no" });
    Ok(())
}

fn list_flags_command(args: &[String]) -> Result<(), Box<dyn std::error::Error>> {
    let db = open_db()?;
    let account = match args.iter().find(|a| !a.starts_with("--")) {
        Some(name) => Some(find_player(&db, name)?.id),
        None => None,
    };
    if args.iter().any(|a| a == "--json") {
        println!("{}", serde_json::to_string(&moderation::flags(&db, account)?)?);
        return Ok(());
    }
    println!("{:<20} {:<22} {:<22} {}", "PLAYER", "WHEN", "KIND", "DETAIL");
    for f in moderation::flags(&db, account)? {
        println!("{:<20} {:<22} {:<22} {}", f.username, chrono_like(f.created_at), f.kind, f.detail);
    }
    Ok(())
}

/// Formats a unix timestamp without pulling in a date library for one line of output.
fn chrono_like(unix: i64) -> String {
    // Days since the epoch to a civil date, via the standard Howard Hinnant algorithm.
    let days = unix.div_euclid(86_400);
    let secs = unix.rem_euclid(86_400);
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = if m <= 2 { y + 1 } else { y };
    format!("{y:04}-{m:02}-{d:02} {:02}:{:02}", secs / 3600, (secs % 3600) / 60)
}

async fn serve() -> Result<(), Box<dyn std::error::Error>> {
    let _ = tracing_subscriber::fmt()
        .with_env_filter(EnvFilter::try_from_default_env().unwrap_or_else(|_| "info".into()))
        .try_init();

    let bind: SocketAddr = std::env::var("RETRORA_BIND")
        .unwrap_or_else(|_| "127.0.0.1:8787".into())
        .parse()?;
    #[cfg(feature = "account-service-only")]
    account_only_catalog::load()?;
    #[cfg(feature = "account-service-only")]
    account_only_assets::load()?;
    let data = data_dir();

    let state = AppState {
        db: std::sync::Arc::new(std::sync::Mutex::new(db::open(&data.join("retrora.db"))?)),
        keys: Keys::load(&data.join("signing.key"))?,
        storage: data.clone(),
    };
    std::fs::create_dir_all(data.join("builds"))?;

    let cors = match std::env::var("RETRORA_CORS").as_deref() {
        Ok("*") | Err(_) => CorsLayer::permissive(),
        Ok(list) => {
            let origins: Vec<axum::http::HeaderValue> = list
                .split(',')
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .filter_map(|o| o.parse().ok())
                .collect();
            CorsLayer::new().allow_origin(origins).allow_methods(Any).allow_headers(Any)
        }
    };

    // Housekeeping: expired sessions and stale presence rows would otherwise accumulate.
    let upkeep_db = state.db.clone();
    let app: Router = api::router().with_state(state).layer(TraceLayer::new_for_http()).layer(cors);
    tokio::spawn(async move {
        let mut ticker = tokio::time::interval(std::time::Duration::from_secs(300));
        loop {
            ticker.tick().await;
            if let Err(e) = db::drop_expired_tokens(&upkeep_db) {
                tracing::warn!(error = %e, "could not clear expired sessions");
            }
            if let Err(e) = db::prune_presence(&upkeep_db, 60 * 60 * 24) {
                tracing::warn!(error = %e, "could not prune presence");
            }
        }
    });

    let listener = tokio::net::TcpListener::bind(bind).await?;
    tracing::info!(%bind, data = %data.display(), "retrora server listening");
    axum::serve(listener, app).with_graceful_shutdown(shutdown()).await?;
    Ok(())
}

/// Stops accepting connections on Ctrl+C so in-flight requests finish.
async fn shutdown() {
    let _ = tokio::signal::ctrl_c().await;
    tracing::info!("shutting down");
}
