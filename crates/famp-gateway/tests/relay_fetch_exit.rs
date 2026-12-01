//! A gateway whose relay-fetch loop gives up must exit NON-ZERO.
//!
//! `run_relay_fetch` returns (after logging "giving up on the relay-fetch
//! loop") when it cannot build its HTTPS client or fetch URL. The relay-fetch
//! arm of `main`'s `tokio::select!` used to log "relay-fetch task exited" and
//! return from `main` with status 0, so `Restart=on-failure` never restarted a
//! gateway that had silently stopped fetching from its relay.
//!
//! Trigger: `--relay-fetch mailto:x@relay.test` parses as a `Url` (so argument
//! parsing accepts it) but cannot be a base URL, so `build_fetch_url` fails
//! and the loop returns immediately. The ingress listener binds a free port,
//! so the relay-fetch arm is the one that completes.

#![allow(unused_crate_dependencies)]
#![allow(clippy::unwrap_used, clippy::expect_used)]

/// See `own_domain_startup_fatal.rs`.
const STARTUP_DEADLINE: std::time::Duration = std::time::Duration::from_secs(30);

use std::io::Read as _;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use assert_cmd::cargo::CommandCargoExt;

#[path = "common/child_guard.rs"]
mod child_guard;
use child_guard::ChildGuard;

/// See `liveness.rs`'s identically-named helper.
fn ensure_famp_bin_built() {
    let cargo = std::env::var("CARGO").unwrap_or_else(|_| "cargo".to_owned());
    let status = Command::new(cargo)
        .args(["build", "--quiet", "-p", "famp", "--bin", "famp"])
        .status()
        .expect("failed to invoke cargo to build the famp binary");
    assert!(status.success(), "cargo build -p famp --bin famp failed");
}

fn spawn_broker_subprocess(sock: &Path) -> ChildGuard {
    ChildGuard::new(
        Command::cargo_bin("famp")
            .unwrap()
            .args(["broker", "--socket", sock.to_str().unwrap()])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .unwrap(),
    )
}

fn wait_for_broker_socket(sock: &Path, deadline: Duration) {
    let start = Instant::now();
    loop {
        if std::os::unix::net::UnixStream::connect(sock).is_ok() {
            return;
        }
        assert!(
            start.elapsed() <= deadline,
            "broker socket at {} never came up within {deadline:?}",
            sock.display()
        );
        std::thread::sleep(Duration::from_millis(50));
    }
}

fn cross_machine_fixture_dir() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("..")
        .join("famp")
        .join("tests")
        .join("fixtures")
        .join("cross_machine")
}

#[test]
fn gateway_exits_nonzero_when_relay_fetch_gives_up() {
    ensure_famp_bin_built();

    let broker_tmp = tempfile::TempDir::new().unwrap();
    let sock = broker_tmp.path().join("bus.sock");
    let _broker = spawn_broker_subprocess(&sock);
    wait_for_broker_socket(&sock, STARTUP_DEADLINE);

    let home_tmp = tempfile::TempDir::new().unwrap();
    let home = home_tmp.path();
    let gateway_dir = home.join("gateway");
    std::fs::create_dir_all(&gateway_dir).unwrap();
    std::fs::write(gateway_dir.join("peers.keyring"), "").unwrap();
    let fixtures = cross_machine_fixture_dir();

    let mut child = Command::cargo_bin("famp-gateway")
        .unwrap()
        .arg("--socket")
        .arg(&sock)
        .arg("--listen")
        .arg("127.0.0.1:0")
        .arg("--tls-cert")
        .arg(fixtures.join("alice.crt"))
        .arg("--tls-key")
        .arg(fixtures.join("alice.key"))
        .arg("--recipient-allowlist")
        .arg(home.join("recipients.json"))
        .env("FAMP_HOME", home)
        .env("FAMP_OWN_DOMAIN", "hosta.test")
        .arg("--relay-fetch")
        .arg("mailto:x@relay.test")
        .arg("alice")
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .spawn()
        .expect("famp-gateway must be runnable as a subprocess");

    // Bounded wait: a regression that keeps the process alive must fail the
    // test, not hang it.
    let start = Instant::now();
    let status = loop {
        if let Some(status) = child.try_wait().unwrap() {
            break status;
        }
        if start.elapsed() > STARTUP_DEADLINE {
            let _ = child.kill();
            let _ = child.wait();
            panic!("gateway did not exit within {STARTUP_DEADLINE:?} after relay-fetch gave up");
        }
        std::thread::sleep(Duration::from_millis(50));
    };
    let mut stderr = String::new();
    child
        .stderr
        .take()
        .unwrap()
        .read_to_string(&mut stderr)
        .unwrap();

    assert!(
        stderr.contains("relay-fetch task exited"),
        "precondition: the exit must come from the relay-fetch arm; stderr:\n{stderr}"
    );
    assert!(
        !status.success(),
        "a gateway whose relay-fetch loop gave up must exit non-zero so Restart=on-failure \
         restarts it; got {status:?}, stderr:\n{stderr}"
    );
}
