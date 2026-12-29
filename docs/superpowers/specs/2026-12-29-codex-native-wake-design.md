# FAMP Native Wake for Codex: Design Spec

**Date:** 2026-12-29
**Status:** Approved for implementation on an isolated branch, pending review before merge. Replaces the launcher draft.
**Scope:** `famp mcp`, `famp hook codex-stop`, `famp install-codex`, `famp inspect wake`, docs. No broker or wire change expected.

## Goal

Open plain `codex`, say "register with famp", and messages arrive. The window never freezes, and
there is no launch command, thread ID or second terminal.

## Why it fails today

In listen mode the Stop hook blocks the end of every turn for up to 23 hours. For Claude, the hook
releases when the user types. The Codex hook has no such release (parity item P14, deferred), so
the window looks stuck until Esc.

## Evidence (codex-cli 0.180.0)

| # | Fact | Checked by |
|---|---|---|
| E1 | With `daemon_auto_start = true`, plain `codex` starts a shared server and joins it at `~/.codex/app-server-control/app-server-control.sock`. | Live test |
| E2 | A turn started by another client shows in the window, prompt and reply. | Live, in a plain window and a `--remote` window |
| E3 | Unsent text in the input box survives an outside turn. | Live, `--remote` window |
| E4 | Codex puts `threadId` in `_meta` on every MCP tool call. | Stub MCP server: one model call, one direct call |
| E5 | Each thread has its own `famp mcp` process. | Two threads on a throwaway server |
| E6 | Idle threads start with `turn/start`, active ones take `turn/steer`. | Reported by Codex, live |
| E7 | A thread and its MCP process stay loaded after the window or client goes away. Seen for about 10 seconds; the upper limit is unknown. | Live, twice |
| E8 | A wake uses up the broker's await offset before Codex is told. | `broker/awaiting.rs` |

## Design

### D1: `famp mcp` wakes its own thread

When the agent registers with listen on, `famp mcp`:

1. takes the thread ID from that call's `_meta.threadId`;
2. connects to the shared server's socket and confirms that thread is loaded there;
3. takes the wake lock (D2), checks the thread is loaded, and arms one broker wait;
4. on a Local-origin message, sends the fixed notice: `turn/start` if idle, `turn/steer` if active.

This process already holds the identity, knows the listen setting and belongs to one thread. That
removes the need for thread discovery and a separate service. The worker checks
thread liveness on its own bounded wait intervals.

`listen` keeps its meaning: on means wake me, off means do not. Re-registering or switching listen
off changes the wait in the same process.

### D2: coordinate native wake and the Stop hook

Both paths share an OS-backed file lock through `StopAwaitLock`. Keep the file in
place so contenders always lock the same inode. Hold the lock from before the broker
wait begins until the wait completes or is cancelled. A busy lock means the
Stop hook returns immediately, or native wake retries acquisition after the hook exits.
If native wake fails after a hook has already returned, fallback applies at the next Stop
hook invocation. Do not promise immediate fallback while a thread is idle.

Use a second broker connection with `bind_as`, like the Stop hook. Acquire the lock
before returning a registration that reports native readiness. Bound activation time
and retry a busy lock in the background. Pause the worker during an explicit MCP
`famp_await` so that call can use the broker cursor. Separate CLI proxy waiters can
still compete for it.

On rebind, listen-off, disconnect, or thread unload, cancel and drain the old wait before
releasing the lock. Check the binding generation and loaded-thread state immediately
before each injection. Cross-process coordination with manual proxy waiters is outside
the initial guarantee.

### D3: recover a notification without replaying the inbox

Keep one in-memory pending notice generation driven by eligible Local-origin wakes.
A successful inbox read acknowledges the generation present at the start of the call,
including reads with an explicit offset. A newer generation stays pending and is sent as
soon as the earlier generation is acknowledged. An ignored notice can be repeated once
after 30 seconds while the thread is idle. After two submissions, wait for a newer
generation and observe the retry delay. Explicit await pause and resume preserve both
the submission count and the deadline. An ambiguous submission consumes an attempt.

Retry temporary broker and app-server failures with bounded backoff. Restore the MCP
registration on a new connection after the broker confirms the identity is absent.
Channel membership is connection state and must be rejoined after a broker restart.
After ambiguous submission, defer retry until the thread is idle and the notice
interval has passed. After an explicit RPC rejection, retry with a fresh target when
the turn has changed. Use a one-turn, item-free query for an active target. Process exit can lose a pending notice because
the broker may already have advanced the await cursor. Mail remains in the inbox.

### D4: turning on the shared server

`famp install-codex` checks `features.daemon_auto_start` and tells the user how to
enable it when needed. The installer leaves the setting under the user’s control. Without the shared server, everything
behaves as today, and `famp inspect wake` says native wake is off and why.

### D5: guarantees

- The notice is a fixed string with no peer-supplied text, sender name included.
- Only Local-origin messages wake a thread. The broker enforces this.
- Native wake can cost latency or a duplicate notice. It never removes mail from the inbox.

## Closed windows and thread changes

Connect for each notice and check the thread is loaded before sending. Release the wait
when Codex unloads the thread. A notice arriving shortly after a close or /new can start
one unseen turn. The probe observed roughly one minute before unload. An
active notification can extend that interval until the turn finishes. Do not describe
the observed sampling bounds as a Codex guarantee.

In the private-broker probes, normal disconnect and /new released the old MCP holder by
the 60-second sample while a proxy wait was still pending. Short-lived and persistent
sending clients both allowed detached threads to unload by the 75-second sample after
a notice. A subagent has its own thread ID and shares the parent's session ID in the
tested host. Refuse subagent registration using the explicit caller metadata.

## Alternatives rejected

- **Launcher command.** Works, but does not "just work".
- **One FAMP service for all windows.** Needs discovery, polling and its own lifecycle; D1 needs none.
- **Release the Stop hook when the user types.** Needs a signal that input is queued, and the window
  still looks busy between messages. Remains the fallback idea if D1 fails.
- **Keep `scripts/famp-codex-wake.py`.** Useful as a prototype. Retire it once D1 ships.

## Risks

- The app server is labelled experimental and `_meta.threadId` is not a documented promise. Check
  both at registration and fall back to the Stop hook if either is missing.
- The shared server is one process for all Codex windows, so a crash affects all of them.
- Codex windows already open when the setting changes stay on the old path until reopened.

## Isolated probe results

| Check | Result |
|---|---|
| Q1. Close and detach | Two independent app-server clients each started a thread, with a third client observing. At disconnect and 30 seconds later, both threads still reported loaded and idle and diagnostics still showed two MCP connections. By the 60-second sample, the detached thread had unloaded and its MCP connection was gone. The open control stayed loaded through 300 seconds. Unix socket descriptors fell immediately from eight to seven, with no thread attribution. A stub MCP server saw the connection-lease discovery advertisement but received no detach event. The probe did not negotiate that extension. No positive thread-level attachment signal was established. |
| Q2. Approval pending | A local fake Responses provider produced a harmless command approval. A second app-server client successfully steered the same turn while approval was pending. The original client then declined the approval, the server resolved it, and the turn completed. Foreground rendering during approval was outside this probe. |
| Q3. Resume, fork, compact | A fresh direct MCP call after resume reported the original thread ID. The fork reported its new ID. An accepted compact request was followed by a call with the correct original ID, but compaction completion was not observed. |
| Q4. Subagents | A fake model spawned a child and called the stub MCP tool in it. Parent and child had distinct MCP processes. The child supplied its own threadId and the parent’s sessionId. Its turn metadata also identified it as a subagent. Use threadId for routing and require an interactive user thread before enabling native wake. |
| Q5. New thread | A real Codex terminal on a private server ran /new after the old thread had received an injected synthetic history item. The old thread remained loaded and its identity still had a live broker holder immediately afterward. The replacement returned active:null from famp_whoami. Long-term holder expiry was outside this test. |

These tests used temporary servers and loopback model fixtures. The real daemon and live
threads were untouched. The existing Codex Stop hook lock and proxy cursor behavior were
verified from the FAMP checkout.

## Acceptance tests

1. Plain `codex`, "register with famp", idle: a message is handled with no user action.
2. Same, mid-turn: work continues and the message is handled.
3. With listen on, the turn ends normally and the user can type straight away.
4. Two windows in one folder: each message reaches only its own window.
5. `listen:false`: never woken.
6. Shared server off: today's behaviour, and `famp inspect wake` says why.
7. Temporarily lose the shared socket during a wait: mail remains in the inbox and the worker can submit the pending notice when the socket returns. A confirmed unloaded thread relinquishes the Stop-hook lock.
8. Close or switch away from the window. A notice can start a turn during the unload grace period. After unload, no turn starts on the old thread.
