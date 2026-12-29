//! Stdio MCP JSON-RPC server — newline-delimited JSON.
//!
//! ## Wire format
//!
//! The MCP client's stdio transport uses newline-delimited JSON (NDJSON):
//! one JSON object per line, terminated by `\n`.
//!
//! ## Handled methods
//!
//! | Method                  | Handler                              |
//! |-------------------------|--------------------------------------|
//! | `initialize`            | Returns server info + tool capability |
//! | `notifications/initialized` | No-op notification (no response) |
//! | `tools/list`            | Returns the tool descriptors         |
//! | `tools/call`            | Dispatches to the right tool handler |
//! | anything else           | JSON-RPC `-32601 Method not found`   |

use famp_bus::BusErrorKind;
use tokio::io::{stdin, stdout};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};

use crate::cli::error::CliError;
use crate::cli::mcp::error_kind::bus_error_to_jsonrpc;
use crate::cli::mcp::tools::{self, ToolError};

// ── constants ─────────────────────────────────────────────────────────────────

const PROTOCOL_VERSION: &str = "2024-11-05";
const SERVER_NAME: &str = "famp-mcp";
const SERVER_VERSION: &str = env!("CARGO_PKG_VERSION");

// ── tool descriptors (sent in tools/list) ─────────────────────────────────────

#[allow(clippy::too_many_lines)]
fn tool_descriptors() -> serde_json::Value {
    serde_json::json!([
        {
            "name": "famp_send",
            "description": "Send a FAMP message to a peer or channel.\n\nMODE GUIDE:\n  'open'  — Start a new conversation thread. Returns a task_id. The thread stays open until you or the peer closes it with mode='reply' (without expect_reply).\n  'reply' — Reply to a received message (use the task_id from famp_inbox). CLOSES THE THREAD by default — this is correct for answers, acknowledgements, and handoffs. Set expect_reply: true ONLY when your reply asks a question that requires the peer to respond.\n  'yield' — Agent signals convergence: no further contribution unless directly addressed. Send to a channel when you have nothing more to add. The judge calls GOAL_REACHED when N-1 of N participants have yielded (or the goal is met). Body convention: put a brief closing summary or 'YIELD' in the body field.\n\nTHE RULE: Default to closing. Every reply is either a question (set expect_reply: true) or a close (omit expect_reply). Do not leave threads open 'just in case.'\n\nCOMPOSE BEFORE YOU CLOSE: a close (reply without expect_reply — including legacy 'terminal'/'deliver') is the FINAL message on the task; put your real, complete answer IN it. Never send a placeholder or bare 'ack' close (e.g. body 'ack-minimal') and then the real reply — the first close already finishes the task, so the second is a stray, confusing message. If you are still probing, unsure, or testing the send path, set expect_reply: true to keep the thread open until the real close is ready. (A second close to an already-closed task does no state damage today, but it is noise the recipient sees.)\n\nONE THREAD PER TOPIC: Never use mode='open' to reply to an existing thread. Look up the task_id from famp_inbox and use mode='reply'.\n\nLegacy aliases: 'new_task'='open', 'deliver'='reply with expect_reply:true', 'terminal'='reply that closes'.\n\nOUTPUT FIELDS:\n  task_id        — The fresh envelope/message id of THIS send (from SendOk). Always present.\n  thread_task_id — Present only for reply-mode sends (mode='reply'/'deliver'/'terminal'). The originating thread's task id (== causality.ref). Use this — not task_id — when calling famp_verify to confirm a reply landed, and when threading replies back to the correct task.\n  delivered      — Debug summary of per-target delivery. See delivered_rows for structured access.\n  delivered_rows — Per-target delivery array: [{to_kind, to_name, ok, woken}].\n  woken          — true iff at least one recipient was parked on famp_await and got woken.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "peer":         { "type": "string", "description": "Peer identity for direct messages (e.g. 'alice'). Mutually exclusive with channel." },
                    "channel":      { "type": "string", "description": "Channel target (e.g. '#planning' or 'planning'). Mutually exclusive with peer." },
                    "mode":         { "type": "string", "enum": ["open", "reply", "yield", "new_task", "deliver", "terminal", "deliver_terminal"], "description": "Conversation mode. Prefer 'open' (start thread), 'reply' (respond + close), and 'yield' (convergence signal). See tool description." },
                    "task_id":      { "type": "string", "description": "The task_id from the famp_inbox entry you are replying to. REQUIRED for mode='reply'." },
                    "expect_reply": { "type": "boolean", "description": "mode='reply' only. Set true when your message asks a question and you need the peer to respond. Omit (or false) to close the thread. Default: false (thread closes)." },
                    "title":        { "type": "string", "description": "Short summary for mode='open'. Used as the thread subject." },
                    "body":         { "type": "string", "description": "Message body. For mode='open' this is the full briefing; title is just the subject line. For mode='reply' this is the reply text." },
                    "more_coming":  { "type": "boolean", "description": "mode='open' only. Set true when this is the first of multiple envelopes briefing the same task. Send follow-up context via mode='reply' with expect_reply:true; the briefing ends when you send a reply without expect_reply. Default false." }
                },
                "required": ["mode"]
            }
        },
        {
            "name": "famp_await",
            "description": "Block until one or more new Local-origin messages arrive. Returns { envelopes: [...], mailbox, next_offset } for the first mailbox with queued eligible messages, capped at 50 envelopes per call; re-call immediately if you need to drain more. AwaitTimeout remains { timeout: true }. Only Local-origin records satisfy parked famp_await; Gateway- and Unknown-origin records remain available through explicit famp_inbox reads. This is the canonical real-time signal for eligible Local-origin records, including a closing 'terminal' reply that finishes a task. USE THIS to detect when a Local-origin task reply sent via famp_send completes. Pass task_id to wait only for a reply to that specific task.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "timeout_seconds": { "type": "integer", "description": "Timeout in seconds (default 30)" },
                    "task_id":         { "type": "string",  "description": "Wait for reply to this specific task. Recommended when you know which task you're waiting on." }
                }
            }
        },
        {
            "name": "famp_inbox",
            "description": "List received messages from your agent mailbox AND any channels you've joined. List-only: advancing the read cursor is CLI-only (`famp inbox ack`); there is no MCP ack. Each list entry has a 'task_id' — use that with famp_send (mode=deliver or terminal) to reply. To observe task completion in real time, use famp_await. Note: include_terminal is accepted for wire compatibility but is currently a no-op — broker-side terminal-FSM filtering has not shipped as of v1.0, so every list returns all unread envelopes.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "since":            { "type": "integer", "description": "Byte offset to start from (default 0)" },
                    "include_terminal": { "type": "boolean", "description": "Accepted for wire compatibility but currently a no-op: broker-side terminal-FSM filtering (hide COMPLETED/FAILED/CANCELLED) has not shipped as of v1.0. Today, list returns every unread envelope regardless of this flag." }
                }
            }
        },
        {
            "name": "famp_channel_log",
            "description": "Read a channel mailbox history directly, without registration. Use this to recover channel messages that may have arrived while you were composing and were not observed through famp_await. Returns ordered raw envelopes plus next_offset for pagination; pass the returned next_offset as since to continue.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "channel": { "type": "string", "description": "Channel name with or without leading '#', e.g. '#planning' or 'planning'." },
                    "since":   { "type": "integer", "description": "Byte offset to start from (default 0)." },
                    "limit":   { "type": "integer", "description": "Maximum envelopes to return (default 50)." }
                },
                "required": ["channel"]
            }
        },
        {
            "name": "famp_peers",
            "description": "List currently online registered identities.",
            "inputSchema": {
                "type": "object",
                "properties": {}
            }
        },
        {
            "name": "famp_register",
            "description": "Bind this MCP session to a FAMP identity. This binding is PROCESS-WIDE for the entire window, including every subagent that window spawns — subagents issue MCP calls through the PARENT window's famp mcp process, so they inherit the parent's binding automatically and must NOT call famp_register themselves; doing so would silently hijack the parent window's identity. The parent window calls this ONCE, first, in every new window — without it, famp_send/famp_await/famp_inbox/famp_peers all return a typed 'not_registered' error. Re-registering the SAME identity is idempotent (a safe recovery affordance). Registering a DIFFERENT identity when this session is already bound fails with a typed 'envelope_invalid' error naming both identities unless rebind: true is passed to explicitly opt in to the takeover. Listen intent is ON BY DEFAULT for MCP sessions. Automatic wake also requires the current host integration and Stop hook to have been installed before this host session started. For Codex, run `famp install-codex` in the project, restart Codex, and use `famp inspect wake --identity <name>` to verify end-to-end readiness. Pass listen:false to opt out. Use famp_set_listen to change broker intent without re-registering.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "identity": { "type": "string", "description": "Identity name (matches [A-Za-z0-9._-]+, max 64 chars)." },
                    "listen": { "type": "boolean", "description": "Broker listen intent. DEFAULT true for MCP sessions. Automatic host wake requires a separately installed and loaded host Stop hook; true alone is not a readiness guarantee. Pass false for windows that check inbox on demand." },
                    "rebind": { "type": "boolean", "description": "DEFAULT false. Required only to move an already-bound session to a DIFFERENT identity — without it, registering under a different name than the currently-bound one fails loud with a typed error. A no-op when the session is unbound or re-registering the same identity." }
                },
                "required": ["identity"]
            }
        },
        {
            "name": "famp_set_listen",
            "description": "Flip broker listen intent for the current session WITHOUT re-registering. This does not install or load a host wake adapter. Automatic wake works only when the current host integration and Stop hook were installed before this host session started. Mutates the canonical holder's flag in place with no mailbox replay. Returns the post-mutation flag plus an explicit wake-readiness warning when enabled.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "listen": { "type": "boolean", "description": "Target broker listen intent. true requests host auto-wake but still requires a loaded Stop hook; false disables automatic wake." }
                },
                "required": ["listen"]
            }
        },
        {
            "name": "famp_whoami",
            "description": "Return the current session's identity binding plus the most-recent successful send. Use this to debug session binding — for example, to confirm a famp_register call took effect, or to discover whether a window is still unregistered. ALSO USE THIS as a recovery hook when famp_send returns '[Tool result missing due to internal error]': the broker still delivered the message, and last_send.task_id surfaces the task_id the agent never saw in the dropped response. last_send.thread_task_id (present only on reply-mode sends) is the originating thread id — pass it to famp_verify when verifying a reply landed. Returns { active: string|null, joined: [string], last_send?: { task_id, thread_task_id?, to_peer?, to_channel?, ts } }; never errors.",
            "inputSchema": {
                "type": "object",
                "properties": {}
            }
        },
        {
            "name": "famp_verify",
            "description": "Confirm whether a specific task_id was delivered to a recipient's mailbox by reading the mailbox file directly. Use this AFTER a famp_send when you suspect the JSON-RPC response was dropped (the model received '[Tool result missing due to internal error]' but the broker may have still routed the message). Works for offline / crashed / never-registered recipients (the broker writes envelopes to disk unconditionally), and for channels. Workflow: 1) read task_id from famp_whoami.last_send — use last_send.thread_task_id if present (reply-mode sends; the originating thread id), else last_send.task_id, 2) call famp_verify with that task_id plus the recipient (peer OR channel), 3) for a stricter 'my specific envelope landed' check, also pass envelope_id = last_send.task_id, 4) if delivered=true do NOT retry; if delivered=false the send did not reach the broker — safe to re-send. Works without registration so it survives session-state loss.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "task_id":     { "type": "string", "description": "The UUIDv7 task_id to look up. For replies, pass famp_whoami.last_send.thread_task_id (the originating thread id). For new-task / open-mode sends, pass famp_whoami.last_send.task_id (the two coincide for open-mode)." },
                    "peer":        { "type": "string", "description": "Optional recipient identity for an agent-targeted send. When supplied, scans only <bus_dir>/mailboxes/<peer>.jsonl. Mutually exclusive with channel." },
                    "channel":     { "type": "string", "description": "Optional channel name (with or without leading '#') for a channel-targeted send. When supplied, scans <bus_dir>/mailboxes/#<channel>.jsonl. Mutually exclusive with peer." },
                    "envelope_id": { "type": "string", "description": "Optional UUIDv7 of the caller's specific envelope. When supplied, the match requires BOTH the thread/task_id match AND that the envelope's own id equals this value — confirms 'my reply landed' rather than 'some reply on this thread landed'. For open-mode sends this is redundant with task_id (they coincide); for reply-mode pass famp_whoami.last_send.task_id here." }
                },
                "required": ["task_id"]
            }
        },
        {
            "name": "famp_join",
            "description": "Join a channel. The broker drains any pending channel messages on join and adds the canonical holder to the member list. Optionally declare a role (e.g. 'judge', 'peer') — roles are surfaced in the JoinOk members list so other agents know who's who. Returns { channel, members: [{name, role?}], drained: <count> }.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "channel": { "type": "string", "description": "Channel name (with or without leading '#')." },
                    "role": { "type": "string", "description": "Optional self-declared role in this channel (e.g. 'judge', 'peer', 'observer')." }
                },
                "required": ["channel"]
            }
        },
        {
            "name": "famp_leave",
            "description": "Leave a channel; the broker removes the canonical holder from the channel members.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "channel": { "type": "string", "description": "Channel name (with or without leading '#')." }
                },
                "required": ["channel"]
            }
        },
        {
            "name": "famp_inspect_waiters",
            "description": "List all clients currently parked in famp_await. Returns one row per (client × mailbox): an awaiting client produces one row for its own agent mailbox plus one row per joined channel it subscribes to. Works without registration. Each row: { name, mailbox, cursor, deadline_ms }.",
            "inputSchema": {
                "type": "object",
                "properties": {}
            }
        }
    ])
}

/// Truncate a malformed input line to a small preview suitable for an
/// error payload — keeps `data` from carrying an arbitrarily large body
/// back to the peer.
fn preview(line: &str) -> String {
    const MAX: usize = 120;
    if line.len() <= MAX {
        line.to_string()
    } else {
        let mut s: String = line.chars().take(MAX).collect();
        s.push('…');
        s
    }
}

// ── framing ───────────────────────────────────────────────────────────────────

/// Write one newline-delimited JSON message to stdout.
async fn write_msg<W>(out: &mut W, msg: &serde_json::Value) -> std::io::Result<()>
where
    W: AsyncWriteExt + Unpin,
{
    let mut body = serde_json::to_string(msg).map_err(std::io::Error::other)?;
    body.push('\n');
    out.write_all(body.as_bytes()).await?;
    out.flush().await
}

// ── response builders ─────────────────────────────────────────────────────────

fn ok_response(id: &serde_json::Value, result: &serde_json::Value) -> serde_json::Value {
    serde_json::json!({
        "jsonrpc": "2.0",
        "id": id,
        "result": result
    })
}

fn error_response(
    id: &serde_json::Value,
    code: i64,
    message: &str,
    data: &serde_json::Value,
) -> serde_json::Value {
    serde_json::json!({
        "jsonrpc": "2.0",
        "id": id,
        "error": {
            "code":    code,
            "message": message,
            "data":    data
        }
    })
}

/// Build a JSON-RPC error frame from a `BusErrorKind` returned by a
/// tool body. Plan 02-08 (MCP-10) renamed/retargeted the v0.8
/// (renamed from the v0.8) cli error response builder, retargeted at the
/// new bus error surface.
///
/// Code + kind string come from the [`bus_error_to_jsonrpc`] exhaustive
/// table. The `message` argument is the broker-supplied human-readable
/// description (or a synthesized one for client-side errors like
/// "session not registered yet"). The `details` payload preserves the
/// v0.8 hint convention for `NotRegistered` so MCP clients keep
/// rendering an actionable next-step.
fn bus_error_response(
    id: &serde_json::Value,
    kind: BusErrorKind,
    message: &str,
) -> serde_json::Value {
    let (code, kind_str) = bus_error_to_jsonrpc(kind);
    let details = if matches!(kind, BusErrorKind::NotRegistered) {
        serde_json::json!({
            "hint": "Call famp_register with an identity name first. \
                     Use famp_whoami to inspect current binding."
        })
    } else {
        serde_json::json!({})
    };
    let data = serde_json::json!({
        "famp_error_kind": kind_str,
        "details": details,
    });
    error_response(id, code, message, &data)
}

fn tool_result(value: &serde_json::Value) -> serde_json::Value {
    serde_json::json!({
        "content": [{ "type": "text", "text": value.to_string() }],
        "isError": false
    })
}

// ── message reader ────────────────────────────────────────────────────────────

/// Outcome of one read of the MCP NDJSON stream.
#[derive(Debug)]
enum ReadOutcome {
    /// Successfully parsed a JSON-RPC message.
    Message(serde_json::Value),
    /// The peer closed stdin cleanly — server should exit its loop.
    Eof,
    /// Underlying IO failure on stdin — surface via `-32700` so the peer
    /// gets a deterministic response rather than a silent hang.
    IoError(std::io::Error),
    /// Line arrived but is not valid JSON — emit JSON-RPC `-32700 Parse error`.
    ParseError {
        line: String,
        source: serde_json::Error,
    },
}

/// Read one newline-delimited JSON-RPC message from a buffered stdin.
///
/// Distinguishes EOF, IO failure, and JSON parse failure so the server
/// loop can report parse errors as `-32700` instead of silently treating
/// them as EOF (which made misbehaving clients hang waiting for a response).
async fn read_msg<R>(reader: &mut BufReader<R>) -> ReadOutcome
where
    R: tokio::io::AsyncRead + Unpin,
{
    loop {
        let mut line = String::new();
        let n = match reader.read_line(&mut line).await {
            Ok(n) => n,
            Err(e) => return ReadOutcome::IoError(e),
        };
        if n == 0 {
            return ReadOutcome::Eof;
        }
        let trimmed = line.trim();
        if trimmed.is_empty() {
            // Skip empty/whitespace-only lines, continue loop.
            continue;
        }
        match serde_json::from_str(trimmed) {
            Ok(v) => return ReadOutcome::Message(v),
            Err(source) => {
                return ReadOutcome::ParseError {
                    line: trimmed.to_string(),
                    source,
                };
            }
        }
    }
}

// ── main server loop ──────────────────────────────────────────────────────────

/// Run the stdio MCP server until stdin is closed.
///
/// `local_root` is the backing-store directory under which per-identity
/// agent dirs live (typically `$FAMP_LOCAL_ROOT` / `~/.famp-local`).
/// It is threaded into `dispatch_tool` so `famp_register` can resolve
/// identity names without reading any environment variable at call time.
pub async fn run(local_root: std::path::PathBuf) -> Result<(), CliError> {
    let mut reader = BufReader::new(stdin());
    let mut out = stdout();
    let mut native_wake = super::codex_wake::NativeWake::default();

    loop {
        let msg = match read_msg(&mut reader).await {
            ReadOutcome::Message(m) => m,
            ReadOutcome::Eof => break,
            ReadOutcome::IoError(e) => {
                // Emit a JSON-RPC parse error with id=null so the peer is not
                // left hanging, then exit the loop — stdin is unrecoverable.
                let data = serde_json::json!({ "io_error": e.to_string() });
                let resp = error_response(&serde_json::Value::Null, -32_700, "Parse error", &data);
                let _ = write_msg(&mut out, &resp).await;
                break;
            }
            ReadOutcome::ParseError { line, source } => {
                // The spec says id MUST be null when the request id can't be
                // determined (which is exactly the case for a non-JSON line).
                let data = serde_json::json!({
                    "parse_error": source.to_string(),
                    "line_preview": preview(&line),
                });
                let resp = error_response(&serde_json::Value::Null, -32_700, "Parse error", &data);
                let _ = write_msg(&mut out, &resp).await;
                continue;
            }
        };
        let id = msg.get("id").cloned().unwrap_or(serde_json::Value::Null);
        let method = msg
            .get("method")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .to_string();

        // Notifications have no "id" — send no response.
        let is_notification = msg.get("id").is_none();

        let response = match method.as_str() {
            "initialize" => {
                let result = serde_json::json!({
                    "protocolVersion": PROTOCOL_VERSION,
                    "capabilities": { "tools": {} },
                    "serverInfo": {
                        "name":    SERVER_NAME,
                        "version": SERVER_VERSION
                    }
                });
                ok_response(&id, &result)
            }

            "notifications/initialized" | "notifications/cancelled" => {
                // Notifications: consume and skip.
                continue;
            }

            "tools/list" => {
                let result = serde_json::json!({ "tools": tool_descriptors() });
                ok_response(&id, &result)
            }

            "tools/call" => {
                let params = msg.get("params").cloned().unwrap_or_default();
                let name = params["name"].as_str().unwrap_or("").to_string();
                let input = params
                    .get("arguments")
                    .cloned()
                    .unwrap_or_else(|| serde_json::Value::Object(serde_json::Map::new()));

                let call_result = dispatch_with_native_wake(
                    &local_root,
                    &name,
                    &input,
                    &params["_meta"],
                    &mut native_wake,
                )
                .await;
                match call_result {
                    Ok(value) => ok_response(&id, &tool_result(&value)),
                    Err(tool_err) => {
                        let (kind, message) = tool_err.into_parts();
                        bus_error_response(&id, kind, &message)
                    }
                }
            }

            "ping" => {
                let empty = serde_json::json!({});
                ok_response(&id, &empty)
            }

            _ => {
                if is_notification {
                    continue;
                }
                let data = serde_json::json!({ "method": method });
                error_response(&id, -32_601, "Method not found", &data)
            }
        };

        if !is_notification {
            let _ = write_msg(&mut out, &response).await;
        }
    }

    native_wake.stop().await;
    Ok(())
}

// ── tool dispatcher ───────────────────────────────────────────────────────────

async fn dispatch_with_native_wake(
    local_root: &std::path::Path,
    name: &str,
    input: &serde_json::Value,
    meta: &serde_json::Value,
    native_wake: &mut super::codex_wake::NativeWake,
) -> Result<serde_json::Value, ToolError> {
    let changes_binding = matches!(name, "famp_register" | "famp_set_listen");
    if changes_binding && super::codex_wake::is_subagent(meta) {
        return Err(ToolError::new(
            BusErrorKind::EnvelopeInvalid,
            "A Codex subagent cannot register or change listen mode",
        ));
    }

    let inbox_generation = native_wake.snapshot();
    if name == "famp_await" {
        native_wake.pause().await;
        let result = dispatch_tool(local_root, name, input).await;
        let _ = native_wake.resume();
        return result;
    }
    let mut value = dispatch_tool(local_root, name, input).await?;
    if inbox_clears_notice(name, input) {
        native_wake.inbox_read(inbox_generation);
    }
    if changes_binding {
        native_wake.stop().await;
        if value["listen_mode"] == true {
            if let Some(identity) = super::session::active_identity().await {
                if native_wake.arm(&identity, meta).await {
                    value["wake_readiness"] = serde_json::json!("native");
                    let _ = value.as_object_mut().map(|obj| obj.remove("warning"));
                }
            }
        }
    }
    Ok(value)
}

async fn dispatch_tool(
    _local_root: &std::path::Path,
    name: &str,
    input: &serde_json::Value,
) -> Result<serde_json::Value, ToolError> {
    // FREE-PASS tools: famp_register sets identity; famp_whoami is a
    // session readback; famp_verify and famp_channel_log are recovery
    // hooks that read mailbox state without a per-session identity. These
    // must work before any binding has been established — that's exactly
    // the state an agent ends up in after a dropped tool result, a fresh
    // window restart, or missed channel await wake-up.
    match name {
        "famp_register" => return tools::register::call(input).await,
        "famp_whoami" => return tools::whoami::call(input).await,
        "famp_verify" => return tools::verify::call(input).await,
        "famp_channel_log" => return tools::channel_log::call(input).await,
        "famp_inspect_waiters" => return tools::inspect_waiters::call(input).await,
        _ => {}
    }

    // GATE (D-05): every other tool requires an active identity. Refuse
    // with NotRegistered + the canonical operator hint if the session has
    // not yet called famp_register. The active identity is set on
    // `session` after `tools::register::call` receives RegisterOk from
    // the broker.
    if crate::cli::mcp::session::active_identity().await.is_none() {
        return Err(ToolError::not_registered());
    }
    match name {
        "famp_send" => tools::send::call(input).await,
        "famp_await" => tools::await_::call(input).await,
        "famp_inbox" => tools::inbox::call(input).await,
        "famp_peers" => tools::peers::call(input).await,
        "famp_join" => tools::join::call(input).await,
        "famp_leave" => tools::leave::call(input).await,
        "famp_set_listen" => tools::set_listen::call(input).await,
        other => Err(ToolError::new(
            BusErrorKind::Internal,
            format!("unknown tool: {other}"),
        )),
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)]
mod tests {
    use super::tool_descriptors;

    /// Anti-drift gate (quick task 260711-g1t, item 3): the MCP `Mcp`
    /// subcommand doc-comment used to hardcode a tool count that drifted
    /// from the registry below. This test pins the registry directly so a
    /// future add/remove of a tool fails loud here instead of silently
    /// re-opening the drift in help text.
    #[test]
    fn tool_descriptors_has_exactly_twelve_named_tools() {
        let descriptors = tool_descriptors();
        let names: Vec<&str> = descriptors
            .as_array()
            .expect("tool_descriptors() must return a JSON array")
            .iter()
            .map(|entry| {
                entry
                    .get("name")
                    .and_then(serde_json::Value::as_str)
                    .expect("each descriptor must have a string \"name\" field")
            })
            .collect();

        assert_eq!(
            names.len(),
            12,
            "expected exactly twelve tool descriptors, got {}: {names:?}",
            names.len()
        );

        let expected = [
            "famp_send",
            "famp_await",
            "famp_inbox",
            "famp_channel_log",
            "famp_peers",
            "famp_register",
            "famp_set_listen",
            "famp_whoami",
            "famp_verify",
            "famp_join",
            "famp_leave",
            "famp_inspect_waiters",
        ];
        for name in expected {
            assert!(
                names.contains(&name),
                "expected tool descriptor {name:?} missing from tool_descriptors(); got {names:?}"
            );
        }
    }
}

fn inbox_clears_notice(name: &str, _input: &serde_json::Value) -> bool {
    name == "famp_inbox"
}

#[cfg(test)]
mod native_wake_inbox_tests {
    #[test]
    fn offset_inbox_read_clears_notice() {
        assert!(super::inbox_clears_notice(
            "famp_inbox",
            &serde_json::json!({"since":42})
        ));
    }
}
