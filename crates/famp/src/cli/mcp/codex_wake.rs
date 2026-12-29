//! Native notifications for user threads on the shared Codex app server.

use std::io;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;
use std::time::Duration;

use futures_util::{SinkExt, StreamExt};
use serde_json::{json, Value};
use tokio::net::UnixStream;
use tokio::task::JoinHandle;
use tokio_tungstenite::{client_async, tungstenite::Message, WebSocketStream};

use crate::bus_client::resolve_sock_path;
use crate::cli::await_cmd::{run_at_structured, AwaitArgs};
use crate::cli::hook::lock::StopAwaitLock;

const RPC_TIMEOUT: Duration = Duration::from_secs(3);
const BUS_WAIT: Duration = Duration::from_secs(15);
const NOTICE: &str = "FAMP inbox notification. Check famp_inbox and your joined FAMP channels for new messages. Continue your current work after handling them.";

#[derive(Default)]
pub struct NativeWake {
    worker: Option<JoinHandle<()>>,
    wakes: Arc<AtomicU64>,
    observed: Arc<AtomicU64>,
}

impl NativeWake {
    pub async fn stop(&mut self) {
        if let Some(worker) = self.worker.take() {
            worker.abort();
            let _ = worker.await;
        }
    }

    pub fn snapshot(&self) -> u64 {
        self.wakes.load(Ordering::Acquire)
    }

    pub fn inbox_read(&self, entered_at: u64) {
        self.observed.fetch_max(entered_at, Ordering::Release);
    }

    pub async fn arm(&mut self, identity: &str, meta: &Value) -> bool {
        let Some(thread) = meta["threadId"]
            .as_str()
            .filter(|id| uuid::Uuid::parse_str(id).is_ok())
        else {
            return false;
        };
        let Some(socket) = control_socket() else {
            return false;
        };
        let Ok(Ok(Some(_))) = tokio::time::timeout(RPC_TIMEOUT, probe(&socket, thread)).await
        else {
            return false;
        };
        let Some(lock) = StopAwaitLock::try_acquire_native(identity) else {
            return false;
        };
        let identity = identity.to_owned();
        let thread = thread.to_owned();
        let wakes = Arc::clone(&self.wakes);
        let observed = Arc::clone(&self.observed);
        self.inbox_read(self.snapshot());
        self.worker = Some(tokio::spawn(async move {
            let _lock = lock;
            let bus = resolve_sock_path();
            loop {
                let Ok(outcome) = run_at_structured(
                    &bus,
                    AwaitArgs {
                        timeout: BUS_WAIT.into(),
                        task: None,
                        act_as: Some(identity.clone()),
                        abort_on_fd: None,
                    },
                )
                .await
                else {
                    return;
                };
                if outcome.envelopes.is_empty() {
                    if !matches!(
                        tokio::time::timeout(RPC_TIMEOUT, probe(&socket, &thread)).await,
                        Ok(Ok(Some(_)))
                    ) {
                        return;
                    }
                    continue;
                }
                let previous = wakes.fetch_add(1, Ordering::AcqRel);
                if observed.load(Ordering::Acquire) < previous {
                    continue;
                }
                if send_notice(&socket, &thread).await.is_err() {
                    // Keep the mail in the inbox. Release the lock so the next
                    // Stop hook invocation can take over.
                    return;
                }
            }
        }));
        true
    }
}

impl Drop for NativeWake {
    fn drop(&mut self) {
        if let Some(worker) = self.worker.take() {
            worker.abort();
        }
    }
}

pub fn is_subagent(meta: &Value) -> bool {
    let turn = &meta["x-codex-turn-metadata"];
    turn["thread_source"] == "subagent" || turn["parent_thread_id"].is_string()
}

fn control_socket() -> Option<PathBuf> {
    let root = std::env::var_os("CODEX_HOME").map_or_else(
        || dirs::home_dir().map(|home| home.join(".codex")),
        |home| Some(PathBuf::from(home)),
    )?;
    let socket = root.join("app-server-control/app-server-control.sock");
    socket.exists().then_some(socket)
}

struct AppServer {
    connection: WebSocketStream<UnixStream>,
    next_id: u64,
}

impl AppServer {
    async fn connect(socket: &Path) -> io::Result<Self> {
        let stream = UnixStream::connect(socket).await?;
        let (connection, _) = client_async("ws://localhost/", stream)
            .await
            .map_err(io::Error::other)?;
        let mut proxy = Self {
            connection,
            next_id: 0,
        };
        proxy.call("initialize", json!({"clientInfo":{"name":"famp-native-wake","version":env!("CARGO_PKG_VERSION")}})).await?;
        proxy.write(json!({"method":"initialized"})).await?;
        Ok(proxy)
    }

    async fn write(&mut self, message: Value) -> io::Result<()> {
        let frame = Message::text(serde_json::to_string(&message)?);
        self.connection.send(frame).await.map_err(io::Error::other)
    }

    async fn call(&mut self, method: &str, params: Value) -> io::Result<Value> {
        self.next_id += 1;
        self.write(json!({"id":self.next_id,"method":method,"params":params}))
            .await?;
        while let Some(frame) = self.connection.next().await {
            let Message::Text(line) = frame.map_err(io::Error::other)? else {
                continue;
            };
            let response: Value = serde_json::from_str(line.as_str())?;
            if response["id"] == self.next_id && response.get("method").is_none() {
                if let Some(error) = response.get("error") {
                    return Err(io::Error::other(format!("Codex RPC failed: {error}")));
                }
                return Ok(response["result"].clone());
            }
        }
        Err(io::Error::other("Codex connection closed"))
    }

    async fn thread(&mut self, thread: &str, include_turns: bool) -> io::Result<Option<Value>> {
        let result = self
            .call(
                "thread/read",
                json!({"threadId":thread,"includeTurns":include_turns}),
            )
            .await?;
        let thread = &result["thread"];
        Ok((thread["threadSource"] == "user"
            && matches!(thread["status"]["type"].as_str(), Some("idle" | "active")))
        .then(|| thread.clone()))
    }
}

async fn probe(socket: &Path, thread: &str) -> io::Result<Option<Value>> {
    let mut proxy = AppServer::connect(socket).await?;
    Ok(proxy
        .thread(thread, false)
        .await?
        .map(|thread| thread["status"].clone()))
}

async fn send_notice(socket: &Path, thread: &str) -> io::Result<()> {
    let mut prepared = tokio::time::timeout(RPC_TIMEOUT, prepare_notice(socket, thread)).await;
    if !matches!(prepared, Ok(Ok(Some(_)))) {
        tokio::time::sleep(Duration::from_millis(150)).await;
        prepared = tokio::time::timeout(RPC_TIMEOUT, prepare_notice(socket, thread)).await;
    }
    let Ok(Ok(Some((mut app, method, params)))) = prepared else {
        return Err(io::Error::other("Codex thread is unavailable"));
    };
    // A timeout after submission is ambiguous. The request identifier
    // correlates responses but does not make turn/start idempotent.
    tokio::time::timeout(RPC_TIMEOUT, app.call(method, params))
        .await
        .map_err(io::Error::other)??;
    Ok(())
}

async fn prepare_notice(
    socket: &Path,
    thread: &str,
) -> io::Result<Option<(AppServer, &'static str, Value)>> {
    let mut proxy = AppServer::connect(socket).await?;
    let Some(snapshot) = proxy.thread(thread, false).await? else {
        return Ok(None);
    };
    let mut params =
        json!({"threadId":thread,"input":[{"type":"text","text":NOTICE,"text_elements":[]}]});
    let method = if snapshot["status"]["type"] == "active" {
        let Some(active) = proxy.thread(thread, true).await? else {
            return Ok(None);
        };
        let Some(turn) = active["turns"]
            .as_array()
            .and_then(|turns| {
                turns
                    .iter()
                    .rev()
                    .find(|turn| turn["status"] == "inProgress")
            })
            .and_then(|turn| turn["id"].as_str())
        else {
            return Ok(None);
        };
        params["expectedTurnId"] = json!(turn);
        "turn/steer"
    } else {
        "turn/start"
    };
    Ok(Some((proxy, method, params)))
}
