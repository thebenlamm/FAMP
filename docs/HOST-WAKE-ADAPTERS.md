# Host wake adapters

FAMP auto-wake has a **host-neutral core** and thin **per-host adapters**.

## Codex shared daemon

Run `famp install-codex` for the project. To use native wake, enable Codex's
`features.daemon_auto_start = true` in its user config and reopen Codex. Registration
with listen enabled then arms FAMP in the background and returns
`wake_readiness: "native"` when the thread is eligible. An idle thread gets
a new turn and an active thread gets a steer. In both cases Codex receives a
fixed notice and reads the actual messages through `famp_inbox`.

Run the isolated acceptance probe with
`python scripts/test-codex-native-wake.py target/debug/famp` after building FAMP
and installing `websocket-client` in a Python virtual environment. It needs
Codex CLI on PATH and runs a fake model and broker on private sockets.

A registration with `listen:false` disables wake. If native wake cannot arm,
FAMP can use the installed Stop hook. Inspect the active path with
`famp inspect wake --identity <name>`. Native wake retries temporary socket and broker failures. If the worker
stops and releases its lock, the hook can take over at its next invocation.

An unread notice can be repeated once, after 30 seconds, if the thread is
idle. A newer message can earn a new notice after that interval. When
native wake restores an identity after a broker restart, channel membership
must be rejoined with `famp_join`.

Codex can retain a thread after closing its window or switching with `/new`.
A message during this grace period can start an unseen turn. Tests on Codex
0.180.0 observed a roughly one-minute grace period. FAMP stops waking when
Codex unloads the thread. A failed notice leaves the message in the inbox.


## Core: `famp listen-wake`

```bash
famp listen-wake --as <identity> [--timeout 23h] [--loop] [--force] [--daemon] [--follow]
```

Parks on the same bus await as Claude/Codex/Grok Stop hooks, off the agent
turn. On each Local-origin batch it prints **one scrubbed stdout line** and
appends the same line to `~/.famp/listen-wake-<identity>.wake`:

```
FAMP_WAKE identity=<id> sender=<sender|unknown> count=<n>
```

Only Local-origin records satisfy a parked `famp await`; Gateway- and Unknown-origin records remain available through explicit Inbox reads.

Gateway- and Unknown-origin batches do not wake host adapters. They remain
explicitly readable from Inbox, independently of host wake and UI/model
re-entry behavior.

- Never prints peer message body (there is none on this line).
- Exit codes: `0` message (once), `2` timeout (once; stderr `TIMEOUT`), `3`
  aborted, `1` error / already running.
- `--loop`: re-await after each wake; timeouts re-await silently; bus errors
  retry with exponential backoff (1s → 60s, cap 100 consecutive failures).
- **Pidfile singleton** (`~/.famp/listen-wake-<id>.pid`): refuse start if a
  live listen-wake holds the lock (`ALREADY_RUNNING pid=<n>`). Dead pid →
  take over. `--force` kills the old waiter then takes the lock.
- `--daemon`: spawn a detached `--loop` waiter (log + wake file + pidfile)
  and exit.
- `--follow`: tail the `.wake` file only — **no second bus await**. Use when
  something else already armed the singleton.

Any host that can inject a turn from an external process can implement
auto-wake by reacting to `FAMP_WAKE` lines (stdout or the `.wake` file).

## Adapters

| Host | Install | Wake mechanism | Blocking UI? |
|---|---|---|---|
| **Claude Code** | `/plugin install famp@famp` (or legacy `famp install-claude-code` — one or the other, never both) | Stop hook → `famp-await.sh` → `decision: block` | Yes (by design) |
| **Codex** | `famp install-codex` | Project Stop hook → native `famp hook codex-stop` | Yes (by design) |
| **Grok** | `famp install-grok` | Stop hook → `famp-await.sh` → `decision: block` (same as Claude) | Yes (by design) |

### Claude / Codex / Grok (blocking Stop)

1. Agent registers with `listen: true` (MCP default). User says "register
   with famp" → `famp_register` only (no monitor memory required).
2. Host Stop fires its FAMP adapter (Codex uses native `famp hook codex-stop`;
   Claude and Grok use `famp-await.sh`, timeout 86400).
3. Hook parks on `famp await --as <id> --timeout 23h`.
4. On a Local-origin message, emits `{"decision":"block","reason":"..."}` so the agent
   calls `famp_inbox` (or channel tools). Peer bytes never enter `reason`.

When the host omits `transcript_path` / `transcriptPath`, the hook still
tries the PID-correlated fallback before no-op'ing (fail-open exit 0).

`listen: true` is broker intent, not an end-to-end readiness guarantee. For
Codex, the MCP entry is global in `~/.codex/config.toml`, while the Stop hook
is project-local in `<repo>/.codex/hooks.json`; having MCP tools available
does not prove that the current project hook exists or that an already-open
window loaded it. Diagnose one identity with:

```bash
famp inspect wake --identity <name>
```

The command reports the holder kind, broker listen intent, hook/trust state,
MCP arming, and current waiter separately. `wake_ready: unknown` with valid
configuration and no waiter is intentional: the turn may still be active, or
the hook may have been installed after the window opened. Restart Codex after
every `install-codex`, then re-register through MCP. A parked waiter is also
reported as independent evidence: the current broker protocol cannot prove
whether it came from the Codex Stop hook, a manual CLI await, or direct MCP
await, so it does not by itself promote readiness to `true`. A standalone
`famp register <name> --tail` can display mailbox events but cannot bind or
wake a Codex window.

**Grok specifics:**

- `famp install-grok` writes **only** under `~/.grok/`:
  `[mcp_servers.famp]` (absolute `famp` path), `hooks/famp-await.sh`,
  `hooks/famp-listen-stop.json` (timeout 86400), and the `famp-listen`
  skill. It does **not** touch `~/.claude/` (single Stop arming path).
- Grok stdin is camelCase (`sessionId`, `transcriptPath`); the await shim
  accepts both snake_case and camelCase.
- Grok also fires Stop at session end (`reason: channel_closed` /
  `shutdown`); the shim exits 0 without parking on those observe fires.
- **Host limit:** Grok caps Stop continuations at **8 per turn**. After
  that the turn ends; the next user prompt re-arms the Stop hook. Not
  “infinite foolproof” across a long agent↔agent loop without a human
  re-prompt.
- **Dual-host:** if you also ran `install-claude-code`, Grok’s Claude-compat
  hook scan may load Claude’s Stop entry too. The await shim
  **singleton-locks** per identity so only one await parks. To load only
  native Grok hooks: `[compat.claude] hooks = false` in `~/.grok/config.toml`.
- Optional fallback: `famp listen-wake --as <id> --follow` if Stop is
  unavailable. Prefer Stop.
- **Verification status:** Stop `decision:block` re-entry is the documented
  Grok contract (host docs). Live capture of a full Grok session re-prompt
  should be re-run after each major Grok Build upgrade.

### Residual / optional

`famp listen-wake` remains available as a host-neutral inject primitive for
future hosts (or as a Grok fallback). MCP register never arms a `listen-wake`
supervisor — Stop is the foolproof path and a second bus waiter would double
with it.

## Future hosts

Implement inject-only: run `famp listen-wake` (or `--follow` on the wake
file) and inject a turn on `FAMP_WAKE`. Prefer Stop `decision:block` when
the host supports long Stop parks (Claude/Codex/Grok). Reuse the scrubbed
line format; never forward peer body from the wake path.
