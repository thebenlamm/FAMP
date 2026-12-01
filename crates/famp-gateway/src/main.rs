//! `famp-gateway` — killable process backing 1+ remote principals on the
//! local UDS bus (LIVE-02: a real OS process the broker's `kill(pid,0)`
//! liveness sweep can observe alive or dead), and (Phase 9) the live
//! bidirectional cross-host relay: it listens for inbound HTTPS deliveries
//! (`run_ingress`, 09-03) and drains+signs+POSTs outbound mailbox traffic
//! for every backed principal (`run_egress`, 09-02), sharing exactly ONE
//! `Arc<Mutex<GatewayRegistry>>` between both directions (the
//! shared-connection contract — see the `registry`/`egress` module docs;
//! each principal's connection has its own lock).
//!
//! Usage:
//! ```text
//! famp-gateway [--socket <path>] --listen <addr> --tls-cert <path>
//!              --tls-key <path> [--peer <domain>=<url>]...
//!              [--backs agent:<domain>/<name>]... [--trust-cert <path>]
//!              [--relay-fetch <url>] <principal-name>...
//! ```
//! `--socket` defaults to `$FAMP_BUS_SOCKET` or `~/.famp/bus.sock`
//! (`famp::bus_client::resolve_sock_path`). `--listen`/`--tls-cert`/
//! `--tls-key` are required — a gateway with no inbound listener has no
//! way to relay. `--peer <domain>=<url>` (repeatable, no duplicate
//! domains — T-11-28) is the D-02 `to_domain` -> remote gateway base URL
//! map. `--backs agent:<domain>/<name>` (repeatable, F-3/T-11-27)
//! explicitly binds one locally-backed principal to its route; with
//! exactly one `--peer` configured, bare positional principal names may
//! still be used instead (the unambiguous single-peer topology this
//! milestone's two-machine UAT depends on) — with two or more `--peer`
//! entries, bare names are a startup-fatal ambiguity and `--backs` is
//! required. `--relay-fetch <url>` (17-03/D-26) is plan 05's
//! signed-fetch relay-polling URL — parsed here, unwired until plan 05.
//! There is no `--relay-token` flag; signed-fetch needs no shared-secret
//! credential. The gateway's own signing identity and pinned peers
//! keyring are loaded from `$FAMP_HOME` (or `$HOME/.famp` —
//! `famp::cli::home::resolve_famp_home`), isolated per process from
//! `--socket`'s bus/mailbox isolation (09-RESEARCH.md §7).
//!
//! **`own_domain` is UNCONDITIONALLY startup-fatal (17-03/D-30).** Every
//! gateway process — not merely a relay-reachable one — refuses to start
//! without a resolvable own-domain (`--domain` is not itself a gateway
//! flag; resolution is `FAMP_OWN_DOMAIN` env > `$FAMP_HOME/own-domain`
//! file, per `famp::cli::own_domain::resolve_own_domain`'s documented
//! precedence). See [`resolve_own_domain_or_exit`]'s doc comment for the
//! full rationale and 17-RESEARCH.md Pitfall 4.

use std::net::SocketAddr;
use std::path::PathBuf;
use std::sync::Arc;

use famp::{FampSigningKey, Principal, TrustedVerifyingKey};
use famp_gateway::egress::run_egress;
use famp_gateway::ingress::run_ingress;
use famp_gateway::GatewayRegistry;
use famp_keyring::{Keyring, KeyringError};
use famp_transport_http::HttpTransport;
use tokio::sync::Mutex;
use url::Url;

// Silencer: this bin doesn't reference famp-bus or thiserror types
// directly — those are used inside the famp-gateway lib (principal.rs /
// error.rs), not here.
use famp_bus as _;
use thiserror as _;

// Silencer: `famp-envelope` is a direct dep added for `verify_inbound`
// (08-03 Task 2, used only inside the lib's `verify.rs`/`ingress.rs`);
// this bin target doesn't reference it directly.
use famp_envelope as _;

// Silencer: `famp-crypto`/`famp-transport`/`serde_json`/`time`/`tower`/
// `tower-http`/`uuid` back the relay implementation inside the lib's
// `egress.rs`/`ingress.rs` modules (09-02/09-03) — this bin target
// consumes those modules' public functions, not these crates, directly.
// (`axum` dropped from this list in 18-01: `build_pairing_router_for`
// below references `axum::Router` directly.)
use famp_crypto as _;
use famp_transport as _;
use serde_json as _;
use time as _;
use tower as _;
use tower_http as _;
use uuid as _;

// Silencer (17-05): `famp-relay`/`reqwest`/`base64`/`serde` back
// `relay_fetch.rs`'s signed-fetch client inside the lib target — this bin
// consumes `famp_gateway::relay_fetch::run_relay_fetch`'s public function,
// not these crates, directly.
use base64 as _;
use famp_relay as _;
use reqwest as _;
use serde as _;

// Silencer for dev-only dependencies: these are used exclusively by the
// `tests/liveness.rs` / `tests/no_cross_talk.rs` integration test
// binaries (07-03), separate compilation units from this bin's own
// unittest build.
#[cfg(test)]
use assert_cmd as _;
#[cfg(test)]
use famp_inspect_proto as _;
#[cfg(test)]
use tempfile as _;
// `http_body_util` is used by the lib (body-limit error detection), not this bin.
use http_body_util as _;
// `futures_util` is a dev-dependency used only by the lib's unit tests.
#[cfg(test)]
use futures_util as _;

// Silencer: `clap`/`rand` (Phase 18, 18-01-PLAN.md Task 2) are
// dev-dependencies used exclusively by `tests/pairing_e2e.rs`, a separate
// compilation unit from this bin's own unittest build.
#[cfg(test)]
use clap as _;
#[cfg(test)]
use rand as _;
// REACH-05 (17-06): `famp-fsm` is a dev-dep used only by
// `egress.rs`'s `ack_class_has_no_fsm_effect` test (the lib target's own
// test compile unit) — this bin's test compile unit has no direct
// reference.
#[cfg(test)]
use famp_fsm as _;

/// Parsed cross-host CLI surface (09-04). Pure, I/O-free — `$FAMP_HOME`
/// resolution and the `--socket` env-var default both happen at `main()`
/// time (`resolve_famp_home`/`resolve_sock_path`), not inside this
/// struct or `parse_args` itself, so argument handling stays testable
/// without a live broker socket or filesystem.
#[derive(Debug, PartialEq)]
struct GatewayArgs {
    sock: PathBuf,
    names: Vec<String>,
    listen: SocketAddr,
    tls_cert: PathBuf,
    tls_key: PathBuf,
    /// D-02: `to_domain` -> remote gateway base URL, one entry per
    /// `--peer <domain>=<url>` flag (repeatable, no duplicate domains —
    /// T-11-28).
    peers: Vec<(String, Url)>,
    /// F-3/T-11-27: explicit `agent:<domain>/<name>` route bindings, one
    /// per `--backs` flag (repeatable, no duplicate principals). Empty
    /// when the operator relies on the bare-positional-names + single-peer
    /// fallback instead.
    backs: Vec<Principal>,
    trust_cert: Option<PathBuf>,
    /// `--pinned-only`: the outbound HTTPS client trusts ONLY the certificate(s)
    /// in `--trust-cert` (no OS roots), and accepts a server only if it presents
    /// exactly a pinned certificate. Off by default (v1.0 behavior: OS roots plus
    /// `--trust-cert`); `famp network serve` always sets it. Requires
    /// `--trust-cert`; refused with `--relay-fetch`, whose relays use public CAs.
    pinned_only: bool,
    /// `--recipient-allowlist <path>` (W0): deliver only to recipient names listed
    /// in this file (default deny, read on every delivery). Absent = v1.0 behavior.
    recipient_allowlist: PathBuf,
    /// D-26/17-CONTEXT.md: plan 05's signed-fetch relay-polling URL.
    /// Parsed here (a related CLI surface addition, unrelated to the
    /// own-domain fatality change below) because it's a natural sibling
    /// of `--peer`/`--trust-cert` and plan 05 builds on top of an already
    /// -wired flag rather than adding its own parser. NO `--relay-token`
    /// flag exists or will be added here — signed-fetch needs no
    /// shared-secret credential (D-26); plan 05 owns whatever
    /// signed-fetch-specific flags it needs beyond this URL.
    relay_fetch: Option<Url>,
    /// 18-01 (PAIR-01): optional override for the pairing invite store
    /// path, `--pairing-store <path>`. Defaults to
    /// `famp::pairing::invite::pairing_store_path(&home)` when absent —
    /// see `main()`'s resolution site.
    pairing_store: Option<PathBuf>,
}

/// Parse `--socket <path>`, `--listen <addr>`, `--tls-cert <path>`,
/// `--tls-key <path>`, `--peer <domain>=<url>` (repeatable, no duplicate
/// domains), `--backs agent:<domain>/<name>` (repeatable, no duplicate
/// principals), `--trust-cert <path>`, plus one-or-more positional
/// principal names.
///
/// `--listen`/`--tls-cert`/`--tls-key` are required: a gateway with no
/// cross-host flags can back principals but has no way to relay them
/// anywhere, so positional-name-only invocations error clearly rather
/// than silently parking. A malformed `--peer` value (missing `=`, an
/// empty domain, or a DUPLICATE domain — T-11-28) is a parse error. A
/// malformed or duplicate `--backs` value is likewise a parse error.
/// Parse one `--peer <domain>=<url>` value into `peers`, mirroring
/// `KeyringError::KeyConflict`'s fail-closed shape (T-11-28): a repeated
/// domain is a startup error naming both URLs, never last-write-wins.
/// Extracted from `parse_args` solely to satisfy `clippy::too_many_lines`,
/// mirroring `main()`'s own `resolve_own_domain_or_exit`/`build_route_map`
/// extraction precedent.
fn parse_peer_flag(raw: &str, peers: &mut Vec<(String, Url)>) -> Result<(), String> {
    let (domain, url_str) = raw
        .split_once('=')
        .ok_or_else(|| format!("--peer: malformed value '{raw}', expected <domain>=<url>"))?;
    if domain.is_empty() {
        return Err(format!(
            "--peer: empty domain in '{raw}', expected <domain>=<url>"
        ));
    }
    let url = Url::parse(url_str).map_err(|e| format!("--peer: invalid url in '{raw}': {e}"))?;
    if let Some((_, existing_url)) = peers.iter().find(|(d, _)| d == domain) {
        return Err(format!(
            "--peer: duplicate domain '{domain}': already mapped to '{existing_url}', now \
             given '{url}' — remove one (ambiguous route configuration must fail closed, \
             never last-write-wins)"
        ));
    }
    peers.push((domain.to_owned(), url));
    Ok(())
}

/// Parse one `--backs agent:<domain>/<name>` value into `backs`. Extracted
/// from `parse_args` for the same `too_many_lines` reason as
/// [`parse_peer_flag`].
fn parse_backs_flag(raw: &str, backs: &mut Vec<Principal>) -> Result<(), String> {
    let principal: Principal = raw
        .parse()
        .map_err(|e| format!("--backs: invalid principal '{raw}': {e}"))?;
    if backs.contains(&principal) {
        return Err(format!(
            "--backs: duplicate principal '{principal}' — each --backs binding must be unique"
        ));
    }
    backs.push(principal);
    Ok(())
}

/// Usage summary, shared between the "no positional names" error and an
/// unrecognized `--`-prefixed argument error (17-05). `--relay-token`
/// (the superseded D-26 bearer-credential flag plan 03's ORIGINAL design
/// would have added, but never actually did — see [`GatewayArgs::relay_fetch`]'s
/// doc comment) is the concrete regression this constant's absence-of-mention
/// guards: this string names every real flag and none that don't exist.
const USAGE: &str = "usage: famp-gateway [--socket <path>] --listen <addr> --tls-cert <path> \
     --tls-key <path> [--peer <domain>=<url>]... [--backs agent:<domain>/<name>]... \
     [--trust-cert <path>] [--pinned-only] [--relay-fetch <url>] [--pairing-store <path>] \
     --recipient-allowlist <path> <principal-name>...";

/// The value after a path-taking flag, or a usage error.
fn path_arg(args: &mut impl Iterator<Item = String>, flag: &str) -> Result<PathBuf, String> {
    args.next()
        .map(PathBuf::from)
        .ok_or_else(|| format!("{flag} requires a path argument"))
}

/// `--pinned-only` needs certificates to pin and cannot be combined with
/// `--relay-fetch`. Extracted from `parse_args` solely to satisfy
/// `clippy::too_many_lines`.
fn check_pinned_only(
    pinned_only: bool,
    trust_cert: Option<&PathBuf>,
    relay_fetch: Option<&Url>,
) -> Result<(), String> {
    if pinned_only && trust_cert.is_none() {
        return Err(
            "--pinned-only requires --trust-cert <path> (the certificates to pin)".to_owned(),
        );
    }
    if pinned_only && relay_fetch.is_some() {
        return Err("--pinned-only cannot be combined with --relay-fetch: relays serve publicly trusted certificates".to_owned());
    }
    Ok(())
}

/// Fail closed, startup-fatal (same precedent as own-domain, 17-03/D-30): a gateway
/// with no recipient allowlist would deliver to ANY name a verified peer addresses.
/// There is no flag to disable the check. Extracted from `parse_args` solely to
/// satisfy `clippy::too_many_lines`.
fn require_allowlist(path: Option<PathBuf>) -> Result<PathBuf, String> {
    path.ok_or_else(|| {
        "--recipient-allowlist <path> is required: the gateway delivers only to the names listed in that file (see docs/NETWORK-LIMITS.md)".to_owned()
    })
}

fn parse_args(mut args: impl Iterator<Item = String>) -> Result<GatewayArgs, String> {
    let _bin = args.next();
    let mut sock: Option<PathBuf> = None;
    let mut names = Vec::new();
    let mut listen: Option<SocketAddr> = None;
    let mut tls_cert: Option<PathBuf> = None;
    let mut tls_key: Option<PathBuf> = None;
    let mut peers: Vec<(String, Url)> = Vec::new();
    let mut backs: Vec<Principal> = Vec::new();
    let mut trust_cert: Option<PathBuf> = None;
    let mut relay_fetch: Option<Url> = None;
    let mut pairing_store: Option<PathBuf> = None;
    let mut pinned_only = false;
    let mut recipient_allowlist: Option<PathBuf> = None;

    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--socket" => {
                let path = args.next().ok_or("--socket requires a path argument")?;
                sock = Some(PathBuf::from(path));
            }
            "--listen" => {
                let raw = args
                    .next()
                    .ok_or("--listen requires an address argument, e.g. 127.0.0.1:8443")?;
                let addr = raw
                    .parse::<SocketAddr>()
                    .map_err(|e| format!("--listen: invalid address '{raw}': {e}"))?;
                listen = Some(addr);
            }
            "--tls-cert" => {
                let path = args.next().ok_or("--tls-cert requires a path argument")?;
                tls_cert = Some(PathBuf::from(path));
            }
            "--tls-key" => {
                let path = args.next().ok_or("--tls-key requires a path argument")?;
                tls_key = Some(PathBuf::from(path));
            }
            "--peer" => {
                let raw = args
                    .next()
                    .ok_or("--peer requires a <domain>=<url> argument")?;
                parse_peer_flag(&raw, &mut peers)?;
            }
            "--backs" => {
                let raw = args
                    .next()
                    .ok_or("--backs requires a <principal> argument, e.g. agent:hostb.test/bob")?;
                parse_backs_flag(&raw, &mut backs)?;
            }
            "--trust-cert" => {
                let path = args.next().ok_or("--trust-cert requires a path argument")?;
                trust_cert = Some(PathBuf::from(path));
            }
            "--pinned-only" => pinned_only = true,
            "--recipient-allowlist" => {
                recipient_allowlist = Some(path_arg(&mut args, "--recipient-allowlist")?);
            }
            "--relay-fetch" => {
                let raw = args.next().ok_or("--relay-fetch requires a url argument")?;
                let url = Url::parse(&raw)
                    .map_err(|e| format!("--relay-fetch: invalid url '{raw}': {e}"))?;
                relay_fetch = Some(url);
            }
            "--pairing-store" => {
                let path = args
                    .next()
                    .ok_or("--pairing-store requires a path argument")?;
                pairing_store = Some(PathBuf::from(path));
            }
            // 17-05: any other `--`-prefixed token is an UNRECOGNIZED
            // flag, never silently absorbed as a positional principal
            // name. `--relay-token` is the concrete regression this
            // guards against: a dead credential-shaped flag on an
            // open-internet-facing gateway would tell an operator to go
            // find a secret that does not exist (D-26) — an unknown-flag
            // usage error is the honest failure mode instead. `USAGE`
            // itself names every real flag and never this one.
            other if other.starts_with("--") => {
                return Err(format!(
                    "famp-gateway: unrecognized argument '{other}' — no such flag\n{USAGE}"
                ));
            }
            _ => names.push(arg),
        }
    }

    if names.is_empty() {
        return Err(USAGE.to_owned());
    }
    let listen = listen.ok_or("--listen <addr> is required, e.g. --listen 127.0.0.1:8443")?;
    let tls_cert = tls_cert.ok_or("--tls-cert <path> is required")?;
    let tls_key = tls_key.ok_or("--tls-key <path> is required")?;
    let sock = sock.unwrap_or_else(famp::bus_client::resolve_sock_path);
    check_pinned_only(pinned_only, trust_cert.as_ref(), relay_fetch.as_ref())?;
    let recipient_allowlist = require_allowlist(recipient_allowlist)?;

    Ok(GatewayArgs {
        sock,
        names,
        listen,
        tls_cert,
        tls_key,
        peers,
        backs,
        trust_cert,
        pinned_only,
        recipient_allowlist,
        relay_fetch,
        pairing_store,
    })
}

/// Resolve this host's own-domain federation authority (plan 02's single
/// source) at startup.
///
/// **17-03/D-30/INGR-04: UNCONDITIONALLY startup-fatal.** Prior to this
/// phase, an unresolved own-domain fell back to a "sign/relay verbatim,
/// skip the domain check" posture (T-11-19/T-11-29) — reasonable before
/// REACH-04 shipped a real open-internet ingress path. own-domain being
/// optional was a vacuous security check that reports success, which is
/// worse than an absent one: [`crate::ingress_guard::audience_check`]'s
/// domain half is this gateway's ONLY defense against accepting envelopes
/// addressed to a domain it does not own, and egress's `FromDomainMismatch`
/// check (`egress.rs::relay_one`) is the ONLY defense against SIGNING as a
/// domain it does not own. Neither defense can be silently disabled
/// anymore — not even for the loopback/test topology (17-RESEARCH.md
/// Pitfall 4; famp-lead-730, 2026-07-31 19:32, task 019fb955: "make
/// own_domain MANDATORY at gateway startup in this phase... If that
/// breaks an existing test fixture or the e2e harness, tell me rather
/// than weakening the check").
///
/// Every resolution failure — unset (`CliError::OwnDomainNotSet`) OR
/// present-but-invalid (fails the probe `Principal` parse,
/// `CliError::OwnDomainInvalid`) — now exits the process with a message
/// naming the fix (`FAMP_OWN_DOMAIN` env var, or a single-line
/// `$FAMP_HOME/own-domain` file — this gateway has no `--domain` CLI
/// flag of its own; see `famp::cli::own_domain::resolve_own_domain`'s
/// documented precedence). There is no more warn-and-continue path, full
/// stop. The return type is plain `String`, not `Option<String>`: every
/// failure path above exits the process, so `None` is not a value this
/// function can produce, and every downstream consumer
/// (`egress.rs::relay_one`, `ingress.rs::GatewayIngressState`) now takes
/// the resolved domain as a non-optional `&str`/`String` — the
/// impossibility of an absent own-domain is enforced by the compiler, not
/// by convention.
fn resolve_own_domain_or_exit(home: &std::path::Path) -> String {
    match famp::cli::own_domain::resolve_own_domain(None, home) {
        Ok(domain) => domain,
        Err(famp::cli::error::CliError::OwnDomainNotSet) => {
            eprintln!(
                "famp-gateway: own-domain not set — this is now REQUIRED for every gateway \
                 (17-03/INGR-04). Set it via the FAMP_OWN_DOMAIN env var, or a single-line \
                 $FAMP_HOME/own-domain file."
            );
            std::process::exit(1);
        }
        Err(e) => {
            eprintln!("famp-gateway: invalid own-domain configuration: {e}");
            std::process::exit(1);
        }
    }
}

/// F-3/F-4 (T-11-27/T-11-28): populate `transport`'s route map from ONLY
/// explicit operator-declared bindings — the peer x backed-name
/// cross-product that used to manufacture fabricated principal->route
/// bindings is gone. Extracted from `main()` solely to satisfy
/// `clippy::too_many_lines`, mirroring 11-07's `resolve_own_domain_or_exit`
/// extraction precedent.
///
/// Two paths:
///
///   1. `--backs agent:<domain>/<name>` given: register EXACTLY those
///      bindings, resolved against the matching `--peer` domain's URL. A
///      `--backs` principal whose authority has no matching `--peer` is
///      startup-fatal.
///   2. No `--backs` given: fall back to bare positional names, but ONLY
///      when exactly one `--peer` is configured (the unambiguous
///      single-peer topology this milestone's two-machine UAT depends on
///      — `e2e_cross_host_delivery.rs`/`no_cross_talk.rs` keep working
///      unchanged). Two or more peers with bare names is a startup-fatal
///      ambiguity naming the actionable fix. Zero peers is a no-op
///      (matches the legacy cross-product's behavior over an empty
///      `--peer` list — nothing to route yet).
async fn build_route_map(args: &GatewayArgs, backed_names: &[String], transport: &HttpTransport) {
    if args.backs.is_empty() {
        match args.peers.len() {
            0 => {}
            1 => {
                let (domain, url) = &args.peers[0];
                for name in backed_names {
                    // REL-02 (12-02): a `--peer` domain is validated only
                    // for non-emptiness (main.rs's `--peer` parser), never
                    // as a legal `Principal` authority — so a malformed
                    // domain here used to be silently skipped (`if let
                    // Ok(...)`), leaving this backed name with NO route
                    // while the process still printed "ready" and kept
                    // running. Fail loud instead, naming both the domain
                    // and the affected principal name, matching every
                    // other route-configuration failure in this function.
                    match format!("agent:{domain}/{name}").parse::<Principal>() {
                        Ok(principal) => transport.add_peer(principal, url.clone()).await,
                        Err(e) => {
                            eprintln!(
                                "famp-gateway: --peer domain '{domain}' combined with backed \
                                 principal name '{name}' does not form a valid principal \
                                 (agent:{domain}/{name}): {e} — fix the --peer domain or the \
                                 backed principal name"
                            );
                            std::process::exit(1);
                        }
                    }
                }
            }
            n => {
                eprintln!(
                    "famp-gateway: {n} --peer domains configured but bare positional \
                     principal names are ambiguous with more than one peer — use \
                     --backs agent:<domain>/<name> to bind each principal explicitly"
                );
                std::process::exit(1);
            }
        }
    } else {
        for principal in &args.backs {
            let domain = principal.authority();
            let Some((_, url)) = args.peers.iter().find(|(d, _)| d == domain) else {
                eprintln!(
                    "famp-gateway: --backs {principal} has no matching --peer domain '{domain}'"
                );
                std::process::exit(1);
            };
            transport.add_peer(principal.clone(), url.clone()).await;
        }
    }
}

/// The relay-fetch `tokio::select!` branch (17-05), extracted from
/// `main()` solely to satisfy `clippy::too_many_lines`, mirroring
/// `build_route_map`/`resolve_own_domain_or_exit`'s own extraction
/// precedent.
///
/// When `--relay-fetch` is configured, drives the signed relay-fetch
/// drain loop for the lifetime of the process, alongside ingress and
/// egress. When it is absent, this future is permanently pending — never
/// resolving, never spawning anything — so `tokio::select!` behaves
/// exactly as it did before this plan for a gateway that doesn't use the
/// relay path.
async fn run_relay_fetch_branch(
    args: &GatewayArgs,
    identity_path: &std::path::Path,
    registry: &Arc<Mutex<GatewayRegistry>>,
    keyring: &Arc<Keyring>,
    own_domain: &str,
    ingress_own_domain: &Arc<str>,
    ingress_guard: &Arc<Mutex<famp_gateway::ingress_guard::IngressGuard>>,
) {
    let Some(relay_url) = args.relay_fetch.clone() else {
        std::future::pending::<()>().await;
        unreachable!("std::future::pending never resolves");
    };
    // Fresh, idempotent key load (T-08-12) — mirrors every egress task
    // above: `FampSigningKey` deliberately does not implement `Clone`
    // (secret-key hygiene), so this loop gets its own load of the SAME
    // identity file rather than a shared handle.
    let sk: FampSigningKey = match famp::cli::peer::identity::load_or_generate(identity_path) {
        Ok(k) => k,
        Err(e) => {
            eprintln!("famp-gateway: failed to load signing key for relay-fetch: {e}");
            std::process::exit(1);
        }
    };
    let state = famp_gateway::ingress::GatewayIngressState::new(
        Arc::clone(registry),
        Arc::clone(keyring),
        Arc::clone(ingress_own_domain),
        Arc::clone(ingress_guard),
    )
    // The relay path is a second way in; it must honor the same W0 allowlist.
    .with_recipient_allowlist(Some(args.recipient_allowlist.clone()));
    famp_gateway::relay_fetch::run_relay_fetch(
        relay_url,
        own_domain.to_owned(),
        sk,
        args.trust_cert.clone(),
        state,
    )
    .await;
}

/// Build the outbound HTTPS client; exits the process on failure like every
/// other startup step. Extracted from `main` solely to satisfy
/// `clippy::too_many_lines`.
fn build_transport(args: &GatewayArgs) -> Arc<HttpTransport> {
    let transport = match (args.pinned_only, args.trust_cert.as_deref()) {
        (true, Some(pinned)) => HttpTransport::new_client_only_pinned(pinned),
        _ => HttpTransport::new_client_only(args.trust_cert.as_deref()),
    };
    match transport {
        Ok(t) => Arc::new(t),
        Err(e) => {
            eprintln!("famp-gateway: failed to build outbound HTTPS client: {e}");
            std::process::exit(1);
        }
    }
}

/// Build the 18-01 (PAIR-01, Task 1 Option A) cross-person pairing
/// redemption router, its OWN `Router`/state (never
/// `GatewayIngressState`) — merged into the ingress router by
/// `run_ingress`/`build_gateway_router` BEFORE the shared body-size cap.
///
/// `pairing_store` overrides the default `<home>/gateway/pairing.json`
/// path (`--pairing-store`); the signing key is the SAME gateway identity
/// at `identity_path` (one key per gateway). Extracted from `main` solely
/// to satisfy `clippy::too_many_lines`, mirroring `parse_peer_flag`'s
/// extraction precedent above.
fn build_pairing_router_for(
    home: &std::path::Path,
    pairing_store: Option<PathBuf>,
    identity_path: &std::path::Path,
    ingress_own_domain: &Arc<str>,
) -> axum::Router {
    let pairing_store_file =
        pairing_store.unwrap_or_else(|| famp::pairing::invite::pairing_store_path(home));
    let pairing_state = famp_gateway::pairing_ingress::PairingIngressState::new(
        Arc::new(pairing_store_file),
        Arc::new(identity_path.to_path_buf()),
        Arc::clone(ingress_own_domain),
    );
    famp_gateway::pairing_ingress::build_pairing_router(pairing_state)
}

/// Load the gateway peers keyring. A missing file is an empty keyring
/// (issue #42): nothing is pinned, so every inbound peer is rejected
/// exactly as with a zero-byte file. Corrupt, unreadable, or
/// grammar-invalid files stay startup-fatal.
fn load_peers_keyring(path: &std::path::Path) -> Result<Keyring, KeyringError> {
    match Keyring::load_from_file(path) {
        Err(KeyringError::Io(e)) if e.kind() == std::io::ErrorKind::NotFound => Ok(Keyring::new()),
        other => other,
    }
}

/// Exit status for the ctrl_c arm: a clean stop on the signal, but a failure
/// if the listener could not be installed.
fn ctrl_c_exit_code(signal: std::io::Result<()>) -> std::process::ExitCode {
    if let Err(e) = signal {
        eprintln!("famp-gateway: cannot listen for ctrl_c: {e}");
        return std::process::ExitCode::FAILURE;
    }
    println!("famp-gateway: shutting down (ctrl_c)");
    std::process::ExitCode::SUCCESS
}

#[tokio::main]
async fn main() -> std::process::ExitCode {
    let args = match parse_args(std::env::args()) {
        Ok(parsed) => parsed,
        Err(msg) => {
            eprintln!("famp-gateway: {msg}");
            std::process::exit(1);
        }
    };

    let mut registry = GatewayRegistry::default();
    for name in &args.names {
        if let Err(e) = registry.back(&args.sock, name.clone()).await {
            eprintln!("famp-gateway: failed to back principal '{name}': {e}");
            std::process::exit(1);
        }
    }

    let backed_names: Vec<String> = registry.names().map(str::to_owned).collect();

    let home = match famp::cli::home::resolve_famp_home() {
        Ok(h) => h,
        Err(e) => {
            eprintln!("famp-gateway: failed to resolve FAMP_HOME: {e}");
            std::process::exit(1);
        }
    };

    // T-11-19/T-11-20: resolve this host's own-domain federation authority
    // ONCE at startup. Kept as an owned `String` local (not folded into a
    // one-shot closure) rather than moved-and-consumed immediately: the
    // per-egress-task loop below only *clones* it, so the same value is
    // still available afterward for a future ingress-side check (11-08)
    // to consume without restructuring this resolution site.
    let own_domain: String = resolve_own_domain_or_exit(&home);

    let identity_path = famp::cli::peer::identity::gateway_identity_path(&home);
    let peers_path = famp::cli::peer::identity::gateway_peers_keyring_path(&home);

    // Fail fast on a corrupt/unreadable identity file before any relay
    // task spawns. `FampSigningKey` deliberately does not implement
    // `Clone` (secret-key hygiene, famp-crypto), so per-egress-task keys
    // below are obtained via a fresh `load_or_generate` call each rather
    // than cloning this one — `load_or_generate` is idempotent (T-08-12:
    // the same path always yields the byte-identical key), so this is
    // behaviorally equivalent to loading once and sharing it.
    if let Err(e) = famp::cli::peer::identity::load_or_generate(&identity_path) {
        eprintln!("famp-gateway: failed to load gateway signing key: {e}");
        std::process::exit(1);
    }

    let keyring = match load_peers_keyring(&peers_path) {
        Ok(k) => Arc::new(k),
        Err(e) => {
            eprintln!(
                "famp-gateway: failed to load peers keyring at {}: {e}",
                peers_path.display()
            );
            std::process::exit(1);
        }
    };

    let transport = build_transport(&args);

    build_route_map(&args, &backed_names, &transport).await;

    // T-11-21: "ready" is printed here — AFTER home resolve, own-domain
    // resolve/validate, signing-key load, keyring load, transport build,
    // and the peer route-map, and BEFORE the ingress/egress spawn below —
    // so a truncated/failed init never prints a false "ready" (review
    // HIGH finding #5's code half). Previously this printed immediately
    // after the registry `back()` loop, before any of the above had run.
    println!(
        "famp-gateway: ready, backing {} principal(s): {}",
        backed_names.len(),
        backed_names.join(", ")
    );

    // SHARED-CONNECTION CONTRACT (load-bearing for GW-02): exactly ONE
    // `Arc<Mutex<GatewayRegistry>>` is cloned into `run_ingress` and every
    // `run_egress` task below. See `registry.rs`/`egress.rs`'s module docs:
    // this lock is held only for lookups, and each principal's connection
    // has its own lock, so neither side holds a shared lock across a bus call.
    let registry = Arc::new(Mutex::new(registry));

    let mut egress_tasks = tokio::task::JoinSet::new();
    for name in &backed_names {
        let sk: FampSigningKey = match famp::cli::peer::identity::load_or_generate(&identity_path) {
            Ok(k) => k,
            Err(e) => {
                eprintln!("famp-gateway: failed to load signing key for egress[{name}]: {e}");
                std::process::exit(1);
            }
        };
        let vk: TrustedVerifyingKey = sk.verifying_key();
        egress_tasks.spawn(run_egress(
            name.clone(),
            Arc::clone(&registry),
            own_domain.clone(),
            Arc::clone(&transport),
            sk,
            vk,
        ));
    }

    // T-11-23/T-11-24: same resolved value threaded into egress above,
    // reused here for ingress's to-authority check — ONE resolution
    // site, two boundaries (11-08's prohibition on a second config
    // source). Converted to `Arc<str>` only at this call site so
    // `own_domain` itself stays an owned `String` local, per 11-07's
    // forward-compat note.
    let ingress_own_domain: Arc<str> = Arc::from(own_domain.clone());

    // 17-05/INGR-02/INGR-06/INGR-08: exactly ONE `IngressGuard` per
    // process, built HERE and shared between `run_ingress`'s HTTP router
    // and plan 05's relay-fetch loop below — never two independently
    // constructed guards. A second guard would double every replay-cache
    // and rate-limit budget an attacker could burn by alternating between
    // the direct-POST path and the relay-fetch path.
    let ingress_guard: Arc<Mutex<famp_gateway::ingress_guard::IngressGuard>> =
        Arc::new(Mutex::new(famp_gateway::ingress_guard::IngressGuard::new()));

    let pairing_router = build_pairing_router_for(
        &home,
        args.pairing_store.clone(),
        &identity_path,
        &ingress_own_domain,
    );

    // Each non-signal arm returns FAILURE (rather than calling
    // `std::process::exit`) so `main` returns normally: the runtime shuts down
    // and drops in-flight tasks, running RAII cleanup such as the pairing
    // store's `StoreLock`, which unlinks its lock file on drop.
    tokio::select! {
        result = run_ingress(args.listen, &args.tls_cert, &args.tls_key, Arc::clone(&registry), Arc::clone(&keyring), Arc::clone(&ingress_own_domain), Arc::clone(&ingress_guard), Some(pairing_router), Some(args.recipient_allowlist.clone())) => {
            // Exit non-zero: the service units restart the gateway only on
            // failure, and a bind error at boot (e.g. os error 99 before the
            // listen address exists) must be retried, not treated as a clean stop.
            match result {
                Err(e) => eprintln!("famp-gateway: ingress server exited: {e}"),
                Ok(()) => eprintln!("famp-gateway: ingress server exited unexpectedly"),
            }
            std::process::ExitCode::FAILURE
        }
        () = async {
            while egress_tasks.join_next().await.is_some() {}
        } => {
            // Same as the ingress arm: a gateway that can no longer deliver
            // must exit non-zero so the service manager restarts it.
            eprintln!("famp-gateway: all egress drain tasks exited");
            std::process::ExitCode::FAILURE
        }
        () = run_relay_fetch_branch(&args, &identity_path, &registry, &keyring, &own_domain, &ingress_own_domain, &ingress_guard) => {
            // Disabled relay-fetch never completes (`pending`), so reaching
            // here means the configured loop gave up: a failure.
            eprintln!("famp-gateway: relay-fetch task exited");
            std::process::ExitCode::FAILURE
        }
        signal = tokio::signal::ctrl_c() => ctrl_c_exit_code(signal),
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)]
mod tests {
    use super::*;

    /// Test argv with the mandatory `--recipient-allowlist` supplied unless the test
    /// passes its own (or uses `args_without_allowlist`).
    fn args<'a>(v: &'a [&'a str]) -> impl Iterator<Item = String> + 'a {
        let has = v.contains(&"--recipient-allowlist");
        std::iter::once("famp-gateway".to_owned())
            .chain(
                (!has)
                    .then_some(["--recipient-allowlist", "/tmp/r.json"])
                    .into_iter()
                    .flatten()
                    .map(str::to_owned),
            )
            .chain(v.iter().map(|s| (*s).to_owned()))
    }

    fn args_without_allowlist<'a>(v: &'a [&'a str]) -> impl Iterator<Item = String> + 'a {
        std::iter::once("famp-gateway".to_owned()).chain(v.iter().map(|s| (*s).to_owned()))
    }

    #[test]
    fn parses_full_cross_host_flag_surface() {
        let parsed = parse_args(args(&[
            "--socket",
            "/tmp/bus.sock",
            "--listen",
            "127.0.0.1:8443",
            "--tls-cert",
            "/tmp/cert.pem",
            "--tls-key",
            "/tmp/key.pem",
            "--peer",
            "hostb.test=https://127.0.0.1:9443",
            "--trust-cert",
            "/tmp/ca.pem",
            "alice",
        ]))
        .expect("full flag surface must parse");

        assert_eq!(parsed.sock, PathBuf::from("/tmp/bus.sock"));
        assert_eq!(parsed.names, vec!["alice".to_owned()]);
        assert_eq!(
            parsed.listen,
            "127.0.0.1:8443".parse::<SocketAddr>().unwrap()
        );
        assert_eq!(parsed.tls_cert, PathBuf::from("/tmp/cert.pem"));
        assert_eq!(parsed.tls_key, PathBuf::from("/tmp/key.pem"));
        assert_eq!(
            parsed.peers,
            vec![(
                "hostb.test".to_owned(),
                Url::parse("https://127.0.0.1:9443").unwrap()
            )]
        );
        assert_eq!(parsed.trust_cert, Some(PathBuf::from("/tmp/ca.pem")));
    }

    #[test]
    fn peer_flag_is_repeatable() {
        let parsed = parse_args(args(&[
            "--listen",
            "127.0.0.1:8443",
            "--tls-cert",
            "/tmp/cert.pem",
            "--tls-key",
            "/tmp/key.pem",
            "--peer",
            "hostb.test=https://127.0.0.1:9443",
            "--peer",
            "hostc.test=https://127.0.0.1:9444",
            "alice",
        ]))
        .expect("repeated --peer must parse");
        assert_eq!(parsed.peers.len(), 2);
    }

    #[test]
    fn the_recipient_allowlist_is_mandatory_and_there_is_no_way_to_switch_it_off() {
        let argv = [
            "--listen",
            "127.0.0.1:8443",
            "--tls-cert",
            "/tmp/cert.pem",
            "--tls-key",
            "/tmp/key.pem",
            "alice",
        ];
        let err = parse_args(args_without_allowlist(&argv)).unwrap_err();
        assert!(err.contains("--recipient-allowlist"), "{err}");
        // A path-less flag is a usage error too, never an implicit "allow everything".
        let mut dangling = argv.to_vec();
        dangling.insert(0, "--recipient-allowlist");
        assert!(parse_args(args_without_allowlist(&dangling)).is_err());
        let ok = parse_args(args(&argv)).unwrap();
        assert_eq!(ok.recipient_allowlist, PathBuf::from("/tmp/r.json"));
        assert!(
            !USAGE.contains("allow-any"),
            "there must be no flag that disables the check"
        );
    }

    #[test]
    fn pinned_only_parses_and_needs_a_cert_to_pin() {
        let base = [
            "--listen",
            "127.0.0.1:8443",
            "--tls-cert",
            "/tmp/cert.pem",
            "--tls-key",
            "/tmp/key.pem",
        ];
        let with = |extra: &[&str]| {
            let mut v: Vec<&str> = base.to_vec();
            v.extend_from_slice(extra);
            v.push("alice");
            parse_args(args(&v))
        };
        let ok = with(&["--trust-cert", "/tmp/p.pem", "--pinned-only"]).unwrap();
        assert!(ok.pinned_only);
        assert!(!with(&["--trust-cert", "/tmp/p.pem"]).unwrap().pinned_only);
        assert!(
            with(&["--pinned-only"])
                .unwrap_err()
                .contains("requires --trust-cert"),
            "nothing to pin must be an error, never a silent OS-roots fallback"
        );
        assert!(with(&[
            "--trust-cert",
            "/tmp/p.pem",
            "--pinned-only",
            "--relay-fetch",
            "https://relay.example",
        ])
        .unwrap_err()
        .contains("--relay-fetch"));
    }

    #[test]
    fn trust_cert_defaults_to_none() {
        let parsed = parse_args(args(&[
            "--listen",
            "127.0.0.1:8443",
            "--tls-cert",
            "/tmp/cert.pem",
            "--tls-key",
            "/tmp/key.pem",
            "alice",
        ]))
        .expect("must parse without --trust-cert");
        assert_eq!(parsed.trust_cert, None);
        assert!(parsed.peers.is_empty());
    }

    #[test]
    fn malformed_peer_missing_equals_is_a_parse_error() {
        let err = parse_args(args(&[
            "--listen",
            "127.0.0.1:8443",
            "--tls-cert",
            "/tmp/cert.pem",
            "--tls-key",
            "/tmp/key.pem",
            "--peer",
            "hostb.test-no-equals-sign",
            "alice",
        ]))
        .unwrap_err();
        assert!(err.contains("<domain>=<url>"), "got: {err}");
    }

    #[test]
    fn malformed_peer_empty_domain_is_a_parse_error() {
        let err = parse_args(args(&[
            "--listen",
            "127.0.0.1:8443",
            "--tls-cert",
            "/tmp/cert.pem",
            "--tls-key",
            "/tmp/key.pem",
            "--peer",
            "=https://127.0.0.1:9443",
            "alice",
        ]))
        .unwrap_err();
        assert!(err.contains("empty domain"), "got: {err}");
    }

    #[test]
    fn malformed_peer_invalid_url_is_a_parse_error() {
        let err = parse_args(args(&[
            "--listen",
            "127.0.0.1:8443",
            "--tls-cert",
            "/tmp/cert.pem",
            "--tls-key",
            "/tmp/key.pem",
            "--peer",
            "hostb.test=not a url",
            "alice",
        ]))
        .unwrap_err();
        assert!(err.contains("invalid url"), "got: {err}");
    }

    #[test]
    fn missing_listen_is_a_distinct_usage_error() {
        let err = parse_args(args(&[
            "--tls-cert",
            "/tmp/cert.pem",
            "--tls-key",
            "/tmp/key.pem",
            "alice",
        ]))
        .unwrap_err();
        assert!(err.contains("--listen"), "got: {err}");
    }

    #[test]
    fn missing_tls_cert_is_a_distinct_usage_error() {
        let err = parse_args(args(&[
            "--listen",
            "127.0.0.1:8443",
            "--tls-key",
            "/tmp/key.pem",
            "alice",
        ]))
        .unwrap_err();
        assert!(err.contains("--tls-cert"), "got: {err}");
    }

    #[test]
    fn missing_tls_key_is_a_distinct_usage_error() {
        let err = parse_args(args(&[
            "--listen",
            "127.0.0.1:8443",
            "--tls-cert",
            "/tmp/cert.pem",
            "alice",
        ]))
        .unwrap_err();
        assert!(err.contains("--tls-key"), "got: {err}");
    }

    #[test]
    fn invalid_listen_address_is_a_parse_error() {
        let err = parse_args(args(&[
            "--listen",
            "not-an-address",
            "--tls-cert",
            "/tmp/cert.pem",
            "--tls-key",
            "/tmp/key.pem",
            "alice",
        ]))
        .unwrap_err();
        assert!(err.contains("--listen"), "got: {err}");
    }

    #[test]
    fn positional_names_only_still_errors_clearly() {
        let err = parse_args(args(&["alice"])).unwrap_err();
        assert!(
            err.contains("--listen"),
            "positional-only invocation must error on the missing cross-host surface, got: {err}"
        );
    }

    #[test]
    fn missing_names_is_a_usage_error() {
        let err = parse_args(args(&[
            "--listen",
            "127.0.0.1:8443",
            "--tls-cert",
            "/tmp/cert.pem",
            "--tls-key",
            "/tmp/key.pem",
        ]))
        .unwrap_err();
        assert!(err.contains("usage:"), "got: {err}");
    }

    #[test]
    fn duplicate_peer_domain_is_a_parse_error() {
        let err = parse_args(args(&[
            "--listen",
            "127.0.0.1:8443",
            "--tls-cert",
            "/tmp/cert.pem",
            "--tls-key",
            "/tmp/key.pem",
            "--peer",
            "hostb.test=https://127.0.0.1:9443",
            "--peer",
            "hostb.test=https://127.0.0.1:9444",
            "alice",
        ]))
        .unwrap_err();
        assert!(err.contains("duplicate domain"), "got: {err}");
        assert!(err.contains("hostb.test"), "got: {err}");
        assert!(err.contains("9443"), "got: {err}");
        assert!(err.contains("9444"), "got: {err}");
    }

    #[test]
    fn backs_flag_parses_and_is_repeatable() {
        let parsed = parse_args(args(&[
            "--listen",
            "127.0.0.1:8443",
            "--tls-cert",
            "/tmp/cert.pem",
            "--tls-key",
            "/tmp/key.pem",
            "--backs",
            "agent:hostb.test/bob",
            "--backs",
            "agent:hostc.test/carol",
            "alice",
        ]))
        .expect("repeated --backs must parse");
        assert_eq!(parsed.backs.len(), 2);
        assert_eq!(
            parsed.backs[0],
            "agent:hostb.test/bob".parse::<Principal>().unwrap()
        );
        assert_eq!(
            parsed.backs[1],
            "agent:hostc.test/carol".parse::<Principal>().unwrap()
        );
    }

    #[test]
    fn backs_defaults_to_empty() {
        let parsed = parse_args(args(&[
            "--listen",
            "127.0.0.1:8443",
            "--tls-cert",
            "/tmp/cert.pem",
            "--tls-key",
            "/tmp/key.pem",
            "alice",
        ]))
        .expect("must parse without --backs");
        assert!(parsed.backs.is_empty());
    }

    #[test]
    fn duplicate_backs_principal_is_a_parse_error() {
        let err = parse_args(args(&[
            "--listen",
            "127.0.0.1:8443",
            "--tls-cert",
            "/tmp/cert.pem",
            "--tls-key",
            "/tmp/key.pem",
            "--backs",
            "agent:hostb.test/bob",
            "--backs",
            "agent:hostb.test/bob",
            "alice",
        ]))
        .unwrap_err();
        assert!(err.contains("duplicate principal"), "got: {err}");
    }

    #[test]
    fn malformed_backs_value_is_a_parse_error() {
        let err = parse_args(args(&[
            "--listen",
            "127.0.0.1:8443",
            "--tls-cert",
            "/tmp/cert.pem",
            "--tls-key",
            "/tmp/key.pem",
            "--backs",
            "not-a-principal",
            "alice",
        ]))
        .unwrap_err();
        assert!(err.contains("invalid principal"), "got: {err}");
    }

    #[test]
    fn socket_defaults_when_omitted() {
        let parsed = parse_args(args(&[
            "--listen",
            "127.0.0.1:8443",
            "--tls-cert",
            "/tmp/cert.pem",
            "--tls-key",
            "/tmp/key.pem",
            "alice",
        ]))
        .expect("must parse without --socket");
        assert_eq!(parsed.sock, famp::bus_client::resolve_sock_path());
    }

    #[test]
    fn relay_fetch_flag_parses() {
        let parsed = parse_args(args(&[
            "--listen",
            "127.0.0.1:8443",
            "--tls-cert",
            "/tmp/cert.pem",
            "--tls-key",
            "/tmp/key.pem",
            "--relay-fetch",
            "https://relay.example/fetch",
            "alice",
        ]))
        .expect("--relay-fetch must parse");
        assert_eq!(
            parsed.relay_fetch,
            Some(Url::parse("https://relay.example/fetch").unwrap())
        );
    }

    #[test]
    fn relay_fetch_defaults_to_none() {
        let parsed = parse_args(args(&[
            "--listen",
            "127.0.0.1:8443",
            "--tls-cert",
            "/tmp/cert.pem",
            "--tls-key",
            "/tmp/key.pem",
            "alice",
        ]))
        .expect("must parse without --relay-fetch");
        assert_eq!(parsed.relay_fetch, None);
    }

    #[test]
    fn malformed_relay_fetch_url_is_a_distinct_usage_error() {
        let err = parse_args(args(&[
            "--listen",
            "127.0.0.1:8443",
            "--tls-cert",
            "/tmp/cert.pem",
            "--tls-key",
            "/tmp/key.pem",
            "--relay-fetch",
            "not a url",
            "alice",
        ]))
        .unwrap_err();
        assert!(err.contains("--relay-fetch"), "got: {err}");
        assert!(err.contains("invalid url"), "got: {err}");
    }

    /// D-26: signed-fetch needs no shared-secret credential — there is no
    /// `--relay-token` flag. Asserted at the source (not just plan 05's
    /// later grep) so a regression is caught here first.
    #[test]
    fn usage_error_names_relay_fetch_and_never_relay_token() {
        let err = parse_args(args(&[])).unwrap_err();
        assert!(err.contains("--relay-fetch"), "got: {err}");
        assert!(!err.contains("--relay-token"), "got: {err}");
    }

    /// 17-05 Task 2: `--relay-token` is not merely absent from
    /// `GatewayArgs` — supplying it is a distinct, non-zero-exit usage
    /// error naming the unrecognized flag, never silently swallowed as a
    /// positional principal name. The printed `USAGE` string itself never
    /// mentions `--relay-token` as a recognized flag.
    #[test]
    fn relay_token_flag_is_rejected_as_unrecognized_never_swallowed_as_a_name() {
        let err = parse_args(args(&[
            "--listen",
            "127.0.0.1:8443",
            "--tls-cert",
            "/tmp/cert.pem",
            "--tls-key",
            "/tmp/key.pem",
            "--relay-token",
            "supersecret",
            "alice",
        ]))
        .unwrap_err();
        assert!(
            err.contains("--relay-token"),
            "the reject must name the offending flag, got: {err}"
        );
        assert!(err.contains("unrecognized argument"), "got: {err}");
        assert!(
            !USAGE.contains("--relay-token"),
            "the usage string must never mention the superseded flag"
        );
    }
}
