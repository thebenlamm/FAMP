# FAMP — Federated Agent Messaging Protocol (Rust reference implementation)

[![CI](https://github.com/thebenlamm/FAMP/actions/workflows/ci.yml/badge.svg)](https://github.com/thebenlamm/FAMP/actions/workflows/ci.yml)
[![License: Apache-2.0 OR MIT](https://img.shields.io/badge/license-Apache--2.0%20OR%20MIT-blue.svg)](#license)
[![Rust 1.89+](https://img.shields.io/badge/rust-1.89%2B-orange.svg)](rust-toolchain.toml)

**Status:** `v1.0 Federation Profile — Gateway Core` (shipped 2026-07-29, tagged `v1.0.0`)

> **On the version numbers:** FAMP v0.5.1 is the protocol spec; v0.6 / v0.7 / v0.8 are
> implementation milestones (all shipped); v0.9 is the local-first bus and v0.11 adds
> the persistent broker daemon; v1.0 is the federation gateway. The workspace version
> is unified to `1.0.0` (`famp -V` → `famp 1.0.0`).

FAMP is local-first and federated. Local: a UDS-backed broker for same-host agent
messaging with zero crypto on the local path. Federated: cross-host messaging via
a `famp-gateway` wrapping that local bus, all of v0.5.2's
signature/canonical-JSON guarantees preserved. The gateway shipped in v1.0; the
layered model is documented in [ARCHITECTURE.md](ARCHITECTURE.md).

**The fastest thing to try:** get two Claude Code or Codex windows on your Mac
exchanging messages via the local bus. See [Quick Start](#quick-start)
below; no cert wrangling, no peer-card piping.

**Setting up with another person:** follow the single, release-binary path in
[Follower Setup](docs/FOLLOWER-SETUP.md). It covers pairing, gateway readiness,
explicit remote Inbox processing, and receiver-owned terminal proof.

Under the hood it's a v0.5.2-spec-conformant stack: canonical JSON
(RFC 8785), Ed25519 signatures with domain separation, typed identity
and envelope types, and a 5-state task FSM. The local bus is the same-host
runtime path; the preserved federation transport internals are now wired into
the shipped `famp-gateway`.

- **Local (v0.11, shipped)** — same-host agents through a local UDS broker (persistent daemon, or auto-spawn for unsandboxed clients).
- **Federation Profile (v1.0, shipped)** — cross-host remote routing via
  `famp-gateway`, over a signed wire with two-machine TOFU trust. Agent Cards,
  delegation, and the provenance graph are not part of the shipped v1.0 surface —
  see [Not Shipped Yet](#not-shipped-yet).
  See the [design spec](docs/superpowers/specs/2026-04-17-local-first-bus-design.md).

## What Works Today

- RFC 8785 canonical JSON via `famp-canonical`
- Ed25519 sign/verify with `FAMP-sig-v1\0` domain separation via `famp-crypto`
- Typed core identities, IDs, error kinds, invariants, and authority scope via
  `famp-core`
- Signed envelopes for:
  - `request`
  - `commit`
  - `deliver`
  - `ack`
  - `control/cancel`
- A 5-state task FSM:
  - `REQUESTED`
  - `COMMITTED`
  - `COMPLETED`
  - `FAILED`
  - `CANCELLED`
- `MemoryTransport` for same-process use
- **Full CLI** with streamlined onboarding:
  - `famp register` — bind a local identity to the broker
  - `famp whoami` — show the current identity
  - `famp send` — send local bus messages
  - `famp inbox list` — inspect received messages (includes posts from joined channels; `--include-terminal` is accepted but currently a no-op — broker-side terminal filtering did not land in v1.0 and remains deferred)
  - `famp await` — block until new Local-origin messages arrive (canonical real-time signal for eligible Local-origin traffic, including task completion)
  - `famp join` / `famp leave` — manage channel membership
- **MCP server** (`famp mcp`) for Claude Code and Codex
- **Local-first bus (v0.9, shipped):** UDS-backed broker replacing the
  per-identity TLS listener mesh for same-host agents; IRC-style channels /
  broadcast primitive (`#name`); zero-crypto same-host path (filesystem is
  the trust boundary). See the full
  [design spec](docs/superpowers/specs/2026-04-17-local-first-bus-design.md).
- **Broker daemon & cross-tool bootstrap (v0.11, shipped):** `famp daemon
  install` runs the broker as a service-managed daemon (launchd on macOS,
  systemd `--user` on Linux) so it survives across sessions instead of
  relying on per-client auto-spawn; version handshake at connect catches
  daemon/client skew.
- **Federation gateway (v1.0, shipped):** `famp send --to
  agent:<domain>/<name>` addresses a remote principal over a signed,
  cross-host path via `famp-gateway`. A successful send confirms only
  local acceptance, not remote delivery — see
  [docs/GATEWAY-SETUP.md](docs/GATEWAY-SETUP.md) for the full setup guide
  and the exact confirmation semantics.
- Two runnable examples:
  - same-process happy path
  - cross-machine HTTPS happy path

## Not Shipped Yet

**Deferred past v1.0** — the next milestone is not yet defined:
- Agent Cards and federation credentials
- `.well-known` card distribution
- negotiation / counter-proposal
- delegation forms
- provenance graph
- extensions registry
- replay defense and idempotency scoping — the cross-host envelope carries `nonce`
  and `expiry` and is format-validated at ingress, but no seen-nonce cache rejects
  a re-sent envelope
- full adversarial conformance matrix and Level 2/3 badges

## Prerequisites

- macOS or Linux
- `curl`

That is the whole list for the recommended path — the prebuilt binary needs no
Rust toolchain. The items below apply only if you build from source:

- `git`
- Rust 1.89+ — install via `rustup` (see [Build from Source](#build-from-source-fallback--contributors-and-platforms-the-prebuilt-binaries-dont-cover))
- The first build also installs `rustfmt` + `clippy` (pinned in
  `rust-toolchain.toml`) — `just ci`, `just lint`, and the pre-push git hook
  all require them, so expect that extra download on a fresh/offline install.
  These are contributor tools; a user who only wants to *run* FAMP needs none
  of them.

## Install (prebuilt binary — recommended)

Download and run the installer for the `famp` client:

```bash
curl -fsSL https://github.com/thebenlamm/FAMP/releases/latest/download/famp-installer.sh | sh
```

If you also need the federation gateway binary (see
[docs/GATEWAY-SETUP.md](docs/GATEWAY-SETUP.md)), install `famp-gateway` the
same way:

```bash
curl -fsSL https://github.com/thebenlamm/FAMP/releases/latest/download/famp-gateway-installer.sh | sh
```

Both installers write to `~/.cargo/bin` — the same directory `just install`
uses, so which `famp`/`famp-gateway` binary ends up on your `PATH` stays
unambiguous whether you installed from a release or from source.

**Read the PATH warning.** If `~/.cargo/bin` isn't already on your `PATH`,
the installer prints a warning plus the exact shell-profile line to add.
Do not skip it — "installed successfully but command not found" is the
single most common failure for this class of installer.

**Pin a specific version** by substituting a release tag for `latest`:

```bash
curl -fsSL https://github.com/thebenlamm/FAMP/releases/download/<tag>/famp-installer.sh | sh
```

**Review before running.** The installer is a plain shell script — fetch it
to a file and read it before executing, if you'd rather not pipe straight
into `sh`:

```bash
curl -fsSL -o famp-installer.sh https://github.com/thebenlamm/FAMP/releases/latest/download/famp-installer.sh
less famp-installer.sh   # read it
sh famp-installer.sh
```

**What the checksum does and does not prove.** The installer contains an
embedded checksum for each target (baked into the script at release time)
and verifies the downloaded archive matches it before installing anything.
This verifies the download completed correctly and matches what the release
workflow produced. With embedded checksums, the installer script itself is
the sole trust root — whoever controls the script controls both the expected
digest and the download URL. An attacker who could substitute the release
archive could substitute the installer script beside it. Regarding the
checksum: it does not, by itself, prove the release workflow was not
compromised. Artifact signing (minisign / cosign / Sigstore) is the recorded
follow-up that would close that gap; it has not shipped.

**Supported platforms.** Prebuilt binaries ship for macOS (arm64 and
x86_64) and Linux x86_64 (glibc 2.35 or newer — the floor set by the
pinned `ubuntu-22.04` build image). Linux aarch64 is a named follow-up, not
shipped today — there is no `aarch64-unknown-linux-*` archive on the
release, so don't expect the installer to find one on that platform.

## Build from Source (fallback — contributors, and platforms the prebuilt binaries don't cover)

For contributors, or for a platform the prebuilt binaries above don't cover, build from a local clone:

```bash
# 1. Install rustup (skip if already installed)
curl --proto '=https' --tlsv1.2 -sSf https://sh.rustup.rs | sh -s -- -y --default-toolchain none

# 2. Add cargo/rustup to the current shell's PATH
#    (rustup's installer edits your shell profile, but that only takes effect
#    in new shells — this line activates it here too)
source "$HOME/.cargo/env"

# 3. Clone the repo and enter it (rust-toolchain.toml auto-installs 1.89.0)
git clone https://github.com/thebenlamm/FAMP.git
cd FAMP
rustc --version

# 4. Install the binary from the local clone
cargo install --path crates/famp

# 5. (Contributors only) Install dev tools and verify the workspace
cargo install cargo-nextest --locked
cargo install just --locked
just install-hooks
just ci
```

## Personal network (several of your own computers)

One stable FAMP identity per computer, joined into a mesh over SSH. Read
[docs/NETWORK-LIMITS.md](docs/NETWORK-LIMITS.md) first: it states what this does
**not** do (no TLS client authentication, no auto-wake of remote messages).

```bash
famp network setup --host none      # this computer: identity, certificate, config, broker service (keys never leave it)
famp connect --stage --dry-run host-a host-b   # print the exact ssh commands and files; run nothing
famp connect --stage host-a host-b  # exchange PUBLIC cards, pin peers, write service files; start nothing
famp network print-unit             # review what would run
famp network firewall               # firewall rules to run BY HAND (FAMP never runs sudo)
famp network enable                 # only now: start the gateway
famp doctor                         # read-only checks: broker, config, permissions, certificates, reachability
```

`connect` prints every peer's `key_id` and then pins them in the same run, so to verify
BEFORE anything is pinned, learn each key_id first (`famp network export` on that computer
and read its key) and pass `--expect host-a=<key_id>`; a mismatch aborts before any trust is written. Add `--pairwise` to
pin only this computer and each host (no mesh), and `--prune` to make each peer set
exactly what the run defines (the old keyring is kept as `peers.keyring.bak`).
Peers may deliver only to local names on the allowlist: `famp network allow <name>`,
`deny <name>`, `list` (default deny; changes apply to the next message).

Use `--host none` here: the default `--host auto` also edits your Claude Code / Codex
configuration, which this workflow does not need (`connect` already passes it on remotes).

### Build on a box from a git bundle

For computers without a prebuilt binary. Every box builds the same commit itself.
Prerequisites: a C toolchain and `cmake` (the build links `aws-lc-sys` through rustls).
The plain commands (`scripts/famp-install-from-bundle.sh` is just these, in order):

```bash
# on a computer that has the repo
git bundle create famp.bundle <tag>
# copy famp.bundle to the box yourself, then on the box:
git clone famp.bundle ~/famp-build && cd ~/famp-build
git bundle verify ../famp.bundle     # verify needs a repository, so it runs after the clone
git checkout --detach <tag> && git rev-parse HEAD     # must equal the published commit SHA
nice -n 19 cargo build --release --locked -j2 -p famp -p famp-gateway
sha256sum target/release/famp target/release/famp-gateway   # record these
install -m 0755 target/release/famp target/release/famp-gateway ~/.cargo/bin/
```

A bundle that lists prerequisite commits (a range such as `v1.1.0-rc.2..<branch>`) cannot be
cloned on its own. On a box that already has a checkout containing them:

```bash
git clone /path/to/existing/checkout ~/famp-build && cd ~/famp-build
git bundle verify /path/to/famp.bundle
git fetch /path/to/famp.bundle '+refs/tags/*:refs/tags/*' '+refs/heads/*:refs/remotes/bundle/*'
git checkout --detach <commit-sha>      # then compare `git rev-parse HEAD` with the published SHA
# ...and continue with the cargo build line above
```

The script does the same with `FAMP_LOCAL_REPO=/path/to/existing/checkout`.

## Upgrading

If you installed FAMP previously and want the latest — re-install the binary,
then restart the daemon. **Both halves are required**; neither implies the
other, and the installer does not restart the daemon for you.

```bash
# Prebuilt binary (most users) — re-run the installer:
curl -fsSL https://github.com/thebenlamm/FAMP/releases/latest/download/famp-installer.sh | sh

# ...or from a local clone:
git pull && cargo install --path crates/famp

# Then, in either case, pick up the new binary in the running broker:
famp daemon restart
famp --version
```

Upgrading the `famp@famp` plugin (`/plugin update famp@famp`) refreshes the
commands, hooks, and MCP wiring, but **not** the binary — the plugin ships a
resolver shim, not a compiled binary. Re-run the installer above and
`famp daemon restart` to move the binary itself.

Then restart any open Claude Code windows — they pick up the new binary on next launch. A client that hits a not-yet-restarted long-lived daemon gets a version-skew (ProtocolMismatch) error telling it to run `famp daemon restart` (VER-01).

**v1.1 bus protocol bumps (`BUS_PROTO_VERSION`, QUAR-10):** v1.1 adds fail-closed provenance stamping to every mailbox record (Phase 14, inbound-content-is-DATA quarantine), which changes the wire shape of `famp_inbox`'s reply. The version has moved **twice** during v1.1 — Phase 14 took it 1 → 2, and the native wake ping took it 2 → 3 for the `SetWakeAddr` frame. Read the current value from `BUS_PROTO_VERSION` in `crates/famp-bus/src/proto.rs`, never from this paragraph. Every bump is a **hard, by-design break**: a client on an older protocol cannot render the new reply shapes, so the broker refuses it at Hello rather than silently serving unmarked remote content to a client blind to it — graceful degradation here would BE the vulnerability the quarantine boundary exists to close. Upgrading requires both steps above: reinstall the client (`cargo install --path crates/famp`, or `just install` from a contributor checkout) **and** `famp daemon restart` to pick up the new broker. Skipping either half fails loudly with a `ProtocolMismatch` error naming both remedies — it does not silently degrade. Full detail: [docs/MIGRATION-v1.0-to-v1.1.md](docs/MIGRATION-v1.0-to-v1.1.md).

## When NOT to Use FAMP

FAMP is dev-time coordination between agents. It is not a production data-sync layer.

The misuse case that comes up first: pointing it at customer-facing workflows. The question that surfaces it:

> *"Could I use FAMP to sync between two of my production sites — when a customer takes an action on one, automatically update state on the other?"*

**No.** FAMP delivery requires an open Claude Code (or Codex) window actively reading the inbox. Close the window, the inbox stalls. The daemon keeps the message broker running; it does not service work autonomously — delivery still requires an open agent window reading its inbox. The broker is just a Rust process relaying signed envelopes on behalf of whichever agents are currently connected: the daemon restores broker *presence*, not agent *attendance*.

What FAMP is good at:
- Two windows on the same Mac asking each other questions across loaded repo contexts
- Hook-driven notifications between agents working on related codebases — audit logs, migration coordination, cross-site refactor sync
- Judgment-tier coordination: *"I need agent-B's read on this before I touch X"*

What needs a real backend, not FAMP:
- Calendar sync between two production sites
- Customer-state replication
- Background jobs that must run while no one is at a keyboard
- Anything where availability is part of the contract

Rule of thumb: **if the use case survives a closed laptop, FAMP is not the right layer.** Use a database, a queue, a webhook, or whatever your platform's actual sync primitive is. FAMP coordinates the agents working on those systems — not the systems themselves.

## Quick Start

Install a persistent broker once with `famp daemon install`; afterward every
Claude Code and Codex window on your Mac connects with no per-session broker
setup. If you need cross-host federation (two machines you own), see
[docs/GATEWAY-SETUP.md](docs/GATEWAY-SETUP.md); for the
removed v0.8 federation CLI, see
[docs/MIGRATION-v0.8-to-v0.9.md](docs/MIGRATION-v0.8-to-v0.9.md).

**Claude Code — the recommended path.** Run these inside a Claude Code window:

```text
1.  /plugin marketplace add thebenlamm/FAMP
2.  /plugin install famp@famp
3.  /famp:setup                ← once per machine: binary + broker service
4.  restart Claude Code        ← the MCP server only loads at window start
5.  /famp:register alice       ← once per window
```

Step 4 is not optional: `/famp:register` is an MCP tool call, and a window that
was already open when you installed the plugin has not loaded the server yet.

Then open a second window, `/famp:register bob`, and ask alice to message bob.

> [!IMPORTANT]
> **Do not also run `famp install-claude-code`.** The plugin and the legacy
> installer register the same MCP server under the same name, so running both
> gives you 24 tools instead of 12 and 4 `Stop` hooks instead of 2 — every FAMP
> tool duplicated under two namespaces. If you previously ran the legacy
> installer, run `famp uninstall-claude-code` once before or after installing
> the plugin. See [plugins/README.md](plugins/README.md#do-not-run-both).

**Not using Claude Code, or prefer the CLI?** Install the binary and broker
directly — no Rust toolchain required:

```bash
# 1. Install famp (prebuilt binary, a few seconds — not a compile)
curl -fsSL https://github.com/thebenlamm/FAMP/releases/latest/download/famp-installer.sh | sh
# 2. Install the persistent broker — run ONCE from a normal (unsandboxed) shell.
famp daemon install
# 3. Wire your host. Claude Code users should prefer the plugin above; this is
#    the fallback for hosts without a working plugin packaging (see below).
famp install-codex
```

> Subsequent windows: <30 s.

**Which wiring should I use?** Only the Claude Code plugin has been verified end
to end. Pick per host:

| Host | Recommended | Status |
|---|---|---|
| Claude Code | `/plugin install famp@famp` | verified end to end |
| Codex | `famp install-codex` | plugin packaging installs, but its tool naming is unverified — prefer the installer until it is |
| Grok Build | `famp install-grok` | plugin packaging has never been run |

Whichever you pick, pick **one per host** — never a plugin and its matching
`famp install-<host>` together.

`famp daemon install` is the one command that ends broker-babysitting: it
installs a persistent user-level broker (launchd on macOS, systemd `--user` on
Linux) that stays reachable across reboot and logout. Re-running
`famp daemon install` is safe when the service is already installed. It must be
run from a normal (unsandboxed) shell — it refuses to run inside a sandbox; if
you cannot run an unsandboxed install, use the [no-install bridge](#no-install-bridge)
below.

Use the live CLI directly when you are not inside Claude Code:

```bash
famp register architect
famp send --to bob --new-task "ship it"
famp inbox --as bob
```

Full CLI:

| Command | What it does |
|---|---|
| `famp register <name>` | Bind a local identity (auto-spawns a broker for unsandboxed clients if none is running; sandboxed clients need a daemon or the bridge) |
| `famp send --to <name> --new-task "<text>"` | Send a new task over the local bus |
| `famp send --to <name> --task <id> --body "<text>"` | Reply to an existing task |
| `famp await [--task <id>]` | Block until an eligible Local-origin message arrives |
| `famp inbox [--include-terminal]` | List unread agent + joined-channel envelopes (the `--include-terminal` flag is wire-accepted but currently a no-op) |
| `famp join <channel>` / `famp leave <channel>` | Manage local bus channel membership |
| `famp sessions` | Show registered broker sessions |
| `famp whoami` | Show the resolved local identity |
| `famp daemon install` | Install the broker as a persistent user-level service (launchd / systemd `--user`); idempotent |
| `famp daemon status` | Report daemon state — exits 0 running / 1 not-installed / 2 installed-but-down |
| `famp daemon restart` | Restart the daemon, picking up a new on-disk binary after `cargo install` |
| `famp daemon uninstall` | Stop and remove the service; idempotent |
| `famp broker --no-idle-exit` | Run the broker in the foreground with no 300s idle exit (no-install bridge) |
| `famp install-claude-code` / `famp uninstall-claude-code` | Install or remove Claude Code MCP/slash-command integration. **Superseded by the `famp@famp` plugin** — use one, not both. `uninstall` is also how you clean up after a double install |
| `famp install-codex` / `famp uninstall-codex` | Install or remove Codex MCP plus project Stop-hook integration (still the recommended Codex path) |
| `famp install-grok` / `famp uninstall-grok` | Install or remove Grok MCP + Stop-hook listen (same model as Claude; still the recommended Grok path) |
| `famp listen-wake --as <id> [--loop]` | Host-neutral wake line for monitors / future hosts; no peer body |
| `famp inspect wake --identity <name>` | Diagnose Codex holder, hook/trust, MCP binding, waiter, and end-to-end wake readiness |

Only Local-origin records satisfy a parked `famp await`; Gateway- and Unknown-origin records remain available through explicit Inbox reads.

The v0.8 `famp-local` wrapper has moved into history at
[`docs/history/v0.9-prep-sprint/famp-local/famp-local`](docs/history/v0.9-prep-sprint/famp-local/famp-local).
v0.9 replaces it with the local bus path above.

### No-install bridge

If you cannot or will not install a service, run the broker yourself in one
unsandboxed terminal:

```bash
famp broker --no-idle-exit
```

Any client — sandboxed Codex or normal Claude Code — then connects to that
broker. Leave the terminal open; the broker lives as long as the terminal does.

The daemon survives reboot and logout (`RunAtLoad` + `KeepAlive`); the bridge is
a single foreground terminal process and dies on terminal-close or logout.

## Platform support

`famp daemon install` covers:

- **macOS** — launchd LaunchAgent (`com.famp.broker`).
- **Linux** — systemd `--user` unit (requires systemd ≥ 240 and an active user
  session; run `loginctl enable-linger <user>` to keep the broker alive after
  logout).

It does **not** cover the configurations below. On these, `famp daemon install`
exits non-zero rather than silently half-installing — use the no-install bridge
(`famp broker --no-idle-exit`) above instead:

- minimal distros without systemd
- containers
- WSL
- headless hosts without `loginctl enable-linger`
- any non-macOS / non-Linux platform

On Linux, when `systemctl` is absent the installer exits with a message naming
`famp broker --no-idle-exit` as the fallback; on a headless host it prints (it
does not auto-run) the `loginctl enable-linger` command you need.

## Broker lifecycle

With `famp daemon install` (the [recommended path](#quick-start)), a persistent
broker is always running.

Without a daemon, the broker **auto-spawns** on first registration for
unsandboxed clients (e.g. Claude Code) — but a sandboxed client like Codex
cannot spawn its own broker, and an auto-spawned broker idle-exits after 300 s.
That is why the daemon (or the [no-install bridge](#no-install-bridge)) is what
lets a sandboxed Codex window connect and what keeps a broker alive beyond a
single session. Broker diagnostics live under `~/.famp/` (`bus.sock`,
`broker.log`).

## Advanced: v0.8 federation CLI

The v0.8 federation CLI (`famp init / setup / listen / peer add / peer import`)
was removed in v0.9. See [docs/MIGRATION-v0.8-to-v0.9.md](docs/MIGRATION-v0.8-to-v0.9.md)
for the migration path; the `v0.8.1-federation-preserved` git tag is the frozen
reference point for the pre-v1.0 cross-host path. Cross-host messaging now ships
via `famp-gateway` — see [docs/GATEWAY-SETUP.md](docs/GATEWAY-SETUP.md).

## MCP Integration (Claude Code and Codex)

FAMP ships an MCP stdio server (`famp mcp`) that exposes twelve tools:
`famp_register`, `famp_whoami`, `famp_send`, `famp_await`, `famp_inbox`,
`famp_peers`, `famp_join`, `famp_leave`, `famp_channel_log`, `famp_set_listen`,
`famp_verify`, `famp_inspect_waiters`. The authoritative list is enumerated at
runtime via the MCP `tools/list` method. The model: **one MCP server config
per client; the window picks an identity at runtime via `famp_register`.**

### Onboarding (recommended path)

1. **Install the plugin, then bootstrap the binary and broker:**
   ```text
   /plugin marketplace add thebenlamm/FAMP
   /plugin install famp@famp
   /famp:setup
   ```
   The plugin supplies the MCP server, the slash commands (`/famp:register`,
   `/famp:inbox`, …), the `Stop` hooks, and the listen-mode await shim — all
   scoped to the plugin: no `mcpServers` entry in `~/.claude.json`, no files in
   `~/.claude/commands/`, and no `Stop` hooks in your `settings.json`. (It does
   record that the plugin is installed and enabled — `pluginUsage`,
   `enabledPlugins`, `extraKnownMarketplaces` — but none of the FAMP wiring
   itself lands in your own config.) `/famp:setup` covers
   the two pieces a plugin cannot ship: the compiled binary and the persistent
   broker service. It is idempotent.

   <details>
   <summary>Legacy alternative: <code>famp install-claude-code</code></summary>

   The pre-plugin path still works and writes the same wiring into your home
   directory instead (`mcpServers.famp` in `~/.claude.json`, seven files in
   `~/.claude/commands/`, two `Stop` hooks, and `~/.famp/hook-runner.sh`):

   ```sh
   famp daemon install      # persistent broker — skip if already installed
   famp install-claude-code
   ```

   **Use one or the other, never both** — see the warning in
   [Quick Start](#quick-start). Project `.mcp.json` files are optional; if you
   keep one, it should point at `famp mcp` without `FAMP_HOME` or
   `FAMP_LOCAL_ROOT`.
   </details>

2. **In every new Claude Code (or Codex) window opened in that repo:**
   ```text
   register as alice
   ```
   (Any alphanumeric name — the broker creates the binding on first register. No directory to pre-provision.)

3. **Confirm the binding:**
   ```text
   famp_whoami
   ```
   Returns `{ "identity": "alice", "source": "explicit" }`.

4. **Send a message:** say `send bob: ship it` and Claude calls
   `famp_send` with `mode: "open"` (starts a thread). To reply and close
   say `reply to task <id>: looks good` — Claude uses `mode: "reply"`,
   which closes the thread by default. Add `expect_reply: true` to keep
   it open for a follow-up. Messaging tools refuse with a typed
   `not_registered` error until you call `famp_register`.

5. **Multi-window dogfooding:** open a second window in the same repo,
   register as a different identity, and the two windows act as two
   FAMP peers.

### Codex (one server, runtime identity)

```sh
famp install-codex
```
Registers the user-scope Codex MCP server and adds a project-local Stop hook
that wakes listen-mode Codex windows when FAMP messages arrive. After this
lands, call `register as <name>` per Codex window; the binding happens inside
the session.

### Peer discovery (`famp_peers`)

`famp_peers` returns the identities currently registered on the local broker —
i.e. who is reachable right now via `famp_send`:

```json
{ "online": ["alice", "bob"] }
```

Identities appear here only while their `famp_register` session is alive.
Closing a window removes them. Use it to confirm a target is up before sending.

### Channels (`famp_join` / `famp_leave`)

Channels are IRC-style broadcast groups. Every member receives every message
sent to the channel. The `#` prefix is optional — both `planning` and
`#planning` work as the target. Channels are created automatically the first
time any agent joins — no pre-creation step required.

```bash
# Terminal A
famp register alice
famp join #planning

# Terminal B
famp register bob
famp join #planning

# Send to all #planning members
famp send --to '#planning' --new-task "standup in 5"

# Both alice and bob now have it in their inboxes
famp inbox
famp leave #planning
```

From Claude Code: say `join #planning`, then `send #planning "standup in 5"`.
The MCP tools `famp_join` and `famp_leave` handle membership directly.

### On-demand blocking wait (`famp_await`)

`famp_await` blocks until a new Local-origin message arrives (or up to 23 h).
It is the primitive that listen mode is built on. Gateway- and Unknown-origin
records stay in the mailbox for explicit `famp_inbox` or `famp inbox` reads.
Two ways to use it:

- **Listen mode (recommended for dedicated agent windows):** pass `listen: true`
  to `famp_register` to request automatic wake. When the current host Stop hook
  was installed before the session started, it calls `famp_await` after every
  turn — you never invoke it directly.
- **Manual:** ask the agent to "wait for a famp message" and Claude calls
  `famp_await` once. Useful for a one-shot blocking handoff without committing
  the whole window to listen mode.

General-purpose dev windows should use neither — call `famp_inbox` on demand.
The Await gate controls automatic wake only; it does not change mailbox
admission, provenance marking, or the trust decision an operator makes before
acting on explicitly retrieved content.

### Listen Mode (inbound wake-up)

Passing `listen: true` to `famp_register` sets broker listen intent (the MCP
default). Automatic wake additionally requires the current host integration
and Stop hook to be installed and loaded. With that adapter active, the Stop
hook blocks after every turn and wakes the host agent when an eligible
Local-origin message arrives (sub-minute latency). For Codex, verify the full chain with
`famp inspect wake --identity <name>`.

```text
register as dk with listen mode on
```

The host agent calls `famp_register({identity: "dk", listen: true})`. When a
peer sends `famp send --to dk --new-task "..."`, the window wakes with:

```
[FAMP listen mode] New message from <sender>. Call famp_inbox to read it.
```

Claude then calls `famp_inbox` to read the content. The `[FAMP listen mode]`
prefix in the Claude Code UI distinguishes expected wakes from actual hook
errors.

Use listen mode for dedicated agent windows (e.g. a 5-agent mesh where each
window must respond to peers immediately). Omit it for general-purpose dev
windows that check inbox on demand.

#### Wiring an existing multi-repo setup to listen mode

If you have multiple repos already wired (e.g. `dk`, `tovani`, `dbs`, `infra`,
`openheart`), this is the full upgrade sequence:

**Step 1 — Pull and rebuild** (see [Upgrading](#upgrading) above)

**Step 2 — Update each repo's CLAUDE.md**

Find the `famp_register` instruction in each CLAUDE.md and add `listen: true`:

```
# Before
register as dk

# After
register as dk with listen mode on
```

Claude translates "with listen mode on" to
`famp_register({identity: "dk", listen: true})` automatically.

**Step 3 — Restart open windows**

Any Claude Code window already open must be restarted to pick up both the new
binary and the updated CLAUDE.md. First message in each new window:

```
register as <name> with listen mode on
```

**Step 4 — Verify**

Send a test message from one window to another. The receiving window should
wake automatically with:

```
[FAMP listen mode] New message from <sender>. Call famp_inbox to read it.
```

<details>
<summary>Why this changed (v0.8.x to v0.9 trajectory)</summary>

Pre-v0.8.x, every Claude Code window in a repo inherited the same
`FAMP_HOME` from `.mcp.json`, so two windows in one repo could only
act as the same FAMP identity — wrong abstraction for same-host
multi-agent dogfooding.

v0.8.x adopts the **session-bound identity model** ([spec](docs/superpowers/specs/2026-04-25-session-bound-identity-selection.md)):
the MCP server starts unbound, the window picks identity at runtime
via `famp_register`, and per-window state is process-scoped (one
`famp mcp` subprocess per window).

This is a **pull-forward of the v0.9 MCP contract** onto the v0.8
transport. v0.9 (the [local-first bus](docs/superpowers/specs/2026-04-17-local-first-bus-design.md))
replaces the transport entirely; the `famp_register` / `famp_whoami`
tool surface stays the same, so anything you wire today is forward-compatible.

Migration note: v0.8 project `.mcp.json` files that carry `FAMP_HOME` should
be edited manually or replaced with the user-scope install above. See
[docs/MIGRATION-v0.8-to-v0.9.md](docs/MIGRATION-v0.8-to-v0.9.md).
</details>

### Manual MCP server config

If you don't use the wrapper, the minimal `.mcp.json` is:

```json
{
  "mcpServers": {
    "famp": {
      "command": "/absolute/path/to/famp",
      "args": ["mcp"]
    }
  }
}
```

Optional: set `FAMP_LOCAL_ROOT` in the environment to override the
default `~/.famp-local` backing-store directory. MCP windows pick identity
at runtime via `famp_register` and don't use this path. It matters for
non-MCP CLI use where `wires.tsv` cwd→identity binding is in effect.

### Two directories: `~/.famp` vs `~/.famp-local`

FAMP uses two separate directories on disk, and both are live:

- **`~/.famp`** — the message runtime: the broker's UDS socket
  (`~/.famp/bus.sock`) and each identity's durable, per-name mailbox files.
  This is what `famp send` / `famp inbox` / `famp await` talk to.
- **`~/.famp-local`** — the identity backing store for **non-MCP CLI use**:
  `wires.tsv` (cwd → identity bindings, so `famp send` in a given directory
  knows which identity to act as) and `hooks.tsv`. Override its location with
  `FAMP_LOCAL_ROOT` (see above). MCP sessions bind identity in-memory via
  `famp_register` and don't touch this directory, but any non-MCP CLI
  invocation of `famp` still requires it.

An eventual unification of the two directories is tracked as a separate,
out-of-scope runtime change in a GitHub issue on this repository.

## Programmatic Examples

Run the in-process happy path:

```bash
cargo run --example personal_two_agents -p famp
```

That example spins up two local agents, pins their Ed25519 keys in a keyring,
and completes a signed:

`request -> commit -> deliver -> ack`

cycle over `MemoryTransport`.

Run the HTTPS cross-machine example in two terminals:

1. Start Bob once to generate his keypair and cert files.

```bash
cargo run --example cross_machine_two_agents -p famp -- \
  --role bob \
  --listen 127.0.0.1:8443 \
  --out-pubkey /tmp/bob.pub \
  --out-cert /tmp/bob.crt \
  --out-key /tmp/bob.key
```

Bob will print a listening address and write:

- `/tmp/bob.pub`
- `/tmp/bob.crt`
- `/tmp/bob.key`

2. Start Alice once to generate her keypair and cert files.

```bash
cargo run --example cross_machine_two_agents -p famp -- \
  --role alice \
  --listen 127.0.0.1:8444 \
  --out-pubkey /tmp/alice.pub \
  --out-cert /tmp/alice.crt \
  --out-key /tmp/alice.key
```

Alice will write:

- `/tmp/alice.pub`
- `/tmp/alice.crt`
- `/tmp/alice.key`

3. Read each side's public key:

```bash
cat /tmp/bob.pub
cat /tmp/alice.pub
```

4. Re-run Bob with Alice's public key, Alice's address, and Alice's cert trusted:

```bash
cargo run --example cross_machine_two_agents -p famp -- \
  --role bob \
  --listen 127.0.0.1:8443 \
  --cert /tmp/bob.crt \
  --key /tmp/bob.key \
  --peer 'agent:local/alice=<paste-alice-pubkey-here>' \
  --addr 'agent:local/alice=https://127.0.0.1:8444' \
  --trust-cert /tmp/alice.crt
```

5. Re-run Alice with Bob's public key, Bob's address, and Bob's cert trusted:

```bash
cargo run --example cross_machine_two_agents -p famp -- \
  --role alice \
  --listen 127.0.0.1:8444 \
  --cert /tmp/alice.crt \
  --key /tmp/alice.key \
  --peer 'agent:local/bob=<paste-bob-pubkey-here>' \
  --addr 'agent:local/bob=https://127.0.0.1:8443' \
  --trust-cert /tmp/bob.crt
```

At that point the two processes should complete the same signed
`request -> commit -> deliver -> ack` cycle over HTTPS.

Notes:

- `--peer` binds a `Principal` to a pinned Ed25519 public key.
- `--addr` tells the client where to send messages for that principal.
- `--trust-cert` tells the HTTPS client which peer certificate to trust for
  this local run.
- The example is intentionally symmetric: both sides run a server and a client.

The example can generate local certs for you, and there are committed fixture
certs under
[crates/famp/tests/fixtures/cross_machine/README.md](crates/famp/tests/fixtures/cross_machine/README.md)
for deterministic test runs.

## How FAMP Signs a Message

**Canonical JSON (RFC 8785).** FAMP payloads are signed over bytes, not
over JSON values. Every signer and every verifier, in every implementation,
must produce the same byte string for the same logical value — that is
what RFC 8785 (JCS) is for, and it is implemented in `famp-canonical`.
Byte-exact is the entire interop story: if two implementations disagree on
one byte of whitespace or one byte of key order, every downstream signature
is unverifiable and the federation stops being a federation.

**Domain separation.** Before Ed25519 touches the canonical bytes,
`famp-crypto` prepends a 12-byte constant: `b"FAMP-sig-v1\0"`
(`DOMAIN_PREFIX`). This prevents a signature produced for a FAMP envelope
from being replayed in any unrelated context that also signs canonical
JSON — database change records, JWT-adjacent tooling, other protocols.
The `v1` suffix is the wire version; rotating signing semantics means
shipping `FAMP-sig-v2\0`, not renaming fields. Spec §7.1a, §Δ08.

**The four steps.** To sign: (1) canonicalize the unsigned payload to JCS
bytes via `famp-canonical`; (2) prepend `FAMP-sig-v1\0`; (3) Ed25519 sign
the concatenation; (4) encode the 64-byte signature as base64url unpadded
(`URL_SAFE_NO_PAD`, strict alphabet). To verify: decode the signature
under the same strict decoder, canonicalize the received payload with the
`signature` field removed, prepend `FAMP-sig-v1\0`, and route Ed25519
through `verify_strict` — never plain `verify`. Plain `verify` accepts
malleable signatures and small-order points, and the failure mode is
silent non-repudiation.

**INV-10.** Every envelope on the wire is signed. Unsigned envelopes are
rejected at ingress. There is no "internal trusted" escape hatch, no
debug bypass, no "just this one message". This is what makes
non-repudiation an actual property of the system rather than an
aspiration, and it is enforced at the type level in `famp-envelope`:
`Option<FampSignature>` does not appear anywhere on the signed envelope
type.

**Task FSM.** Tasks move through five states with no intermediate parking
and no backtracking. Each transition is a signed envelope; the FSM is
enforced by `famp-fsm`; `COMPLETED`, `FAILED`, and `CANCELLED` are
absorbing terminals.

```
   REQUESTED
       |
       v
   COMMITTED
       |
       +--> COMPLETED
       |
       +--> FAILED
       |
       +--> CANCELLED
```

## Daily Loop

| Command | What it does |
|---|---|
| `just build` | `cargo build --workspace --all-targets` |
| `just test` | `cargo nextest run --workspace` |
| `just test-canonical-strict` | RFC 8785 gate for `famp-canonical` |
| `just test-crypto` | RFC 8032 + worked-example gate for `famp-crypto` |
| `just test-core` | wire-string + exhaustive-match gate for `famp-core` |
| `just lint` | `cargo clippy --workspace --all-targets -D warnings` |
| `just fmt` | `cargo fmt --all` |
| `just ci` | local CI-parity loop |

A green `just ci` locally implies a green main CI workflow run. The `smoke-test`
workflow (Quick Start install path) runs separately in CI and is not included in
`just ci` — run `just smoke-test` explicitly to verify it locally (~60-120s).

## Repo Layout

- `crates/famp`: runtime glue, CLI, MCP stdio server, examples, and
  cross-crate integration tests (umbrella crate + binary)
- `crates/famp-bus`: Layer 1 local bus — pure-actor UDS broker protocol
  primitives, tokio-free
- `crates/famp-canonical`: RFC 8785 canonical JSON wrapper and conformance gate
- `crates/famp-core`: `Principal`, `Instance`, UUIDv7 IDs, `ArtifactId`,
  `ProtocolErrorKind`, invariants
- `crates/famp-crypto`: Ed25519 sign/verify, base64url codecs, worked vectors
- `crates/famp-envelope`: signed envelope types and five shipped message bodies
- `crates/famp-fsm`: minimal 5-state task FSM
- `crates/famp-gateway`: Layer 2 federation gateway (shipped in v1.0) — proxies
  remote principals onto the local bus over the signed cross-host wire
- `crates/famp-inbox`: durable JSONL inbox (append with fsync, tail-tolerant read)
- `crates/famp-inspect-client`: read-only Inspector RPC client (UDS, async)
- `crates/famp-inspect-proto`: Inspector RPC request/response types (no I/O)
- `crates/famp-inspect-server`: Inspector RPC server handlers (tokio-free,
  read-only, mounted by the broker)
- `crates/famp-keyring`: TOFU keyring file format and peer parsing
- `crates/famp-taskdir`: per-task TOML storage primitive (atomic replace + fsync)
- `crates/famp-transport`: transport trait + `MemoryTransport`
- `crates/famp-transport-http`: minimal HTTPS transport binding

## Design Notes

- Canonicalization and signature verification are the hard substrate. They are
  done once and reused everywhere.
- Personal Profile narrows by **absence**, not by `Option<T>`:
  deferred federation-grade fields and variants are literally not representable
  in `v0.7`.
- The current trust model is intentionally simple:
  local TOFU keyring only, no Agent Cards, no federation registry.

## Current Milestones

- `v0.5.1`: spec fork, shipped
- `v0.5.2`: spec amendment adding the `audit_log` `MessageClass` (does not fire
  the task FSM), shipped alongside v0.9 Phase 1
- `v0.6`: foundation crates, shipped
- `v0.7`: personal runtime, shipped
- `v0.8`: usable from Claude Code, with Codex support via user-scope MCP registration, shipped
- `v0.9`: **local-first bus** — shipped. UDS-backed broker replacing
  the per-identity TLS listener mesh for same-host agents. See the
  [design spec](docs/superpowers/specs/2026-04-17-local-first-bus-design.md).
- `v0.10`: inspector & observability — shipped. `famp inspect broker` /
  `famp inspect identities` / `famp inspect tasks` / `famp inspect messages`
  for read-only broker diagnosis without registration.
- `v0.11`: **broker daemon & cross-tool bootstrap** — shipped.
  `famp daemon install` runs a service-managed broker (launchd /
  systemd `--user`) so Claude Code and Codex connect to a persistent broker
  instead of relying on per-client auto-spawn; version handshake at connect.
- `v1.0`: **federation profile — gateway core** — shipped 2026-07-29, tagged
  `v1.0.0`, current runtime. Cross-host messaging via a `famp-gateway` process:
  remote principals proxied onto the local bus over an Ed25519-signed (INV-10)
  cross-host wire with two-machine TOFU trust. Agent Cards, delegation, and
  provenance are not in the shipped surface — see
  [Not Shipped Yet](#not-shipped-yet).
- Next milestone: **not yet defined.** **Gate B** — the conformance vector pack,
  which fires when a second implementer commits to interop — remains open.

See [`docs/history/ROADMAP.md`](docs/history/ROADMAP.md) for the curated
roadmap snapshot and [`docs/history/MILESTONES.md`](docs/history/MILESTONES.md)
for milestone history.

## Troubleshooting

- **Broker won't start / commands hang.** Check `~/.famp/broker.log` for the
  last startup error. The socket is `~/.famp/bus.sock`; if a stale socket file
  is blocking startup, remove it and retry.
- **`not_registered` error from an MCP tool.** The window hasn't bound an
  identity yet. Say `register as <name>` (or `register as <name> with listen
  mode on` for listen-mode windows).
- **A peer doesn't appear in `famp_peers`.** Their session has exited.
  Re-register in that window.
- **Every FAMP tool appears twice (24 tools, not 12).** You have both the
  plugin and the legacy installer wired for the same host. Keep one: either
  `famp uninstall-claude-code` (keeping the plugin) or `/plugin uninstall
  famp@famp` (keeping the installer). Same cause if you see four `Stop` hooks
  instead of two. See [plugins/README.md](plugins/README.md#do-not-run-both).
- **Listen-mode window doesn't wake on a message.** Verify the Stop hook is
  installed — the plugin supplies its own, so if you installed via
  `/plugin install famp@famp` check that `/famp:setup` completed; on the legacy
  path check `famp install-claude-code` for Claude Code and
  `famp install-codex` for Codex. For Codex, restart after installation and
  run `famp inspect wake --identity <name>`; the MCP entry is global but the
  Stop hook is project-local. `BROKER_LISTEN=true` alone only reports broker
  intent, and `famp register --tail` cannot wake a Codex window. Check
  `~/.famp/broker.log` for `await` activity around the send time.
- **Stuck after a binary upgrade.** Restart all Claude Code windows (they cache
  the binary path at launch) AND, if you run the broker as a service, run
  `famp daemon restart` so the daemon picks up the new binary — otherwise a
  version-skew (ProtocolMismatch) error fires.
- **Not sure if the broker is up.** Run `famp daemon status` (RUNNING /
  INSTALLED_DOWN / NOT_INSTALLED).

## Contributing

See [CONTRIBUTING.md](CONTRIBUTING.md) for guidelines.

## License

Dual-licensed under Apache-2.0 OR MIT. See [LICENSE-APACHE](LICENSE-APACHE) and
[LICENSE-MIT](LICENSE-MIT).
