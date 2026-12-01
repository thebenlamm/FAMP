//! A gateway whose ingress listener cannot bind must exit NON-ZERO.
//!
//! The service units run the gateway with `Restart=on-failure` (systemd) /
//! a crash-restart LaunchAgent. When the listen address is not yet available at
//! boot (e.g. a tailnet IP not yet assigned: `os error 99`, EADDRNOTAVAIL),
//! the gateway used to log `ingress server exited: ...` and then return from
//! `main` with status 0 — a clean exit, so `on-failure` never restarted it and
//! the gateway stayed down until a human noticed.
//!
//! This test reproduces the bind failure deterministically by occupying the
//! listen port first (EADDRINUSE). The error kind differs from the boot case,
//! but both travel the same path: `TcpListener::bind` in `run_ingress` ->
//! `Err` -> the ingress arm of `main`'s `tokio::select!`.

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
fn gateway_exits_nonzero_when_ingress_cannot_bind() {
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

    // Hold the port for the whole test so the gateway's bind must fail.
    let occupied = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let listen = occupied.local_addr().unwrap();

    let mut child = Command::cargo_bin("famp-gateway")
        .unwrap()
        .arg("--socket")
        .arg(&sock)
        .arg("--listen")
        .arg(listen.to_string())
        .arg("--tls-cert")
        .arg(fixtures.join("alice.crt"))
        .arg("--tls-key")
        .arg(fixtures.join("alice.key"))
        .arg("--recipient-allowlist")
        .arg(home.join("recipients.json"))
        .env("FAMP_HOME", home)
        .env("FAMP_OWN_DOMAIN", "hosta.test")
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
            panic!("gateway did not exit within {STARTUP_DEADLINE:?} after its bind failed");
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
        stderr.contains("ingress server exited"),
        "precondition: the failure must come from the ingress bind path; stderr:\n{stderr}"
    );
    assert!(
        !status.success(),
        "a gateway whose ingress cannot bind must exit non-zero so Restart=on-failure \
         restarts it; got {status:?}, stderr:\n{stderr}"
    );
    drop(occupied);
}
