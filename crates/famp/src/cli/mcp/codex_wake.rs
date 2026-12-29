//! Native notifications for user threads on the shared Codex app server.

use std::io;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;
use std::time::Duration;

use famp_bus::{BusErrorKind, BusMessage, BusReply, Origin};
use futures_util::{SinkExt, StreamExt};
use serde_json::{json, Value};
use tokio::net::UnixStream;
use tokio::sync::Mutex;
use tokio::task::JoinHandle;
use tokio::time::Instant;
use tokio_tungstenite::{client_async, tungstenite::Message, WebSocketStream};

use crate::bus_client::{resolve_sock_path, BusClient, BusClientError};
use crate::cli::hook::lock::StopAwaitLock;

type IoErrorInner = dyn std::error::Error + Send + Sync;

const RPC_TIMEOUT: Duration = Duration::from_secs(3);
const BUS_WAIT: Duration = Duration::from_secs(15);
const NOTICE_RETRY: Duration = Duration::from_secs(30);
const MIN_BACKOFF: Duration = Duration::from_millis(250);
const MAX_BACKOFF: Duration = Duration::from_secs(8);
const NOTICE: &str = "FAMP inbox notification. Check famp_inbox and your joined FAMP channels for new messages. Continue your current work after handling them.";

#[derive(Default)]
pub struct NativeWake {
    worker: Option<JoinHandle<()>>,
    binding: Option<Binding>,
    wakes: Arc<AtomicU64>,
    observed: Arc<AtomicU64>,
    schedule: Arc<Mutex<NoticeSchedule>>,
}

#[derive(Clone)]
struct Binding {
    identity: String,
    thread: String,
    socket: PathBuf,
}

#[derive(Clone, Copy, Default)]
struct NoticeSchedule {
    generation: u64,
    attempts: u8,
    retry_at: Option<Instant>,
}

impl NoticeSchedule {
    fn begin(&mut self, generation: u64, seen: u64, delay: Duration) -> Option<(Self, bool)> {
        let new_generation = generation != self.generation;
        let fresh = new_generation && seen >= self.generation;
        let now = Instant::now();
        if generation <= seen
            || (!new_generation && self.attempts >= 2)
            || ((!fresh || self.attempts >= 2)
                && self.retry_at.is_some_and(|deadline| now < deadline))
        {
            return None;
        }
        let previous = *self;
        if new_generation {
            self.generation = generation;
            self.attempts = 0;
        }
        // Reserve before sending so cancelling the worker during submission
        // cannot erase an attempt that Codex may already have received.
        self.attempts += 1;
        self.retry_at = Some(now + delay);
        Some((previous, fresh))
    }

    fn finish(&mut self, delay: Duration) {
        self.retry_at = Some(Instant::now() + delay);
    }
}

impl NativeWake {
    pub async fn stop(&mut self) {
        self.pause().await;
        self.binding = None;
        *self.schedule.lock().await = NoticeSchedule::default();
        self.inbox_read(self.snapshot());
    }

    pub async fn pause(&mut self) {
        if let Some(worker) = self.worker.take() {
            eprintln!("FAMP native Codex wake: cancelling the background waiter");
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
        self.binding = Some(Binding {
            identity: identity.to_owned(),
            thread: thread.to_owned(),
            socket,
        });
        self.resume()
    }

    pub fn resume(&mut self) -> bool {
        let Some(Binding {
            identity,
            thread,
            socket,
        }) = self.binding.clone()
        else {
            return false;
        };
        let lock = StopAwaitLock::try_acquire_native(&identity);
        let armed = lock.is_some();
        let wakes = Arc::clone(&self.wakes);
        let observed = Arc::clone(&self.observed);
        let schedule = Arc::clone(&self.schedule);
        self.worker = Some(tokio::spawn(async move {
            let _lock = if let Some(lock) = lock {
                lock
            } else {
                let Some(lock) = wait_for_lock(&identity, &socket, &thread).await else {
                    return;
                };
                lock
            };
            let bus = resolve_sock_path();
            run_worker(
                &socket,
                &thread,
                &wakes,
                &observed,
                &schedule,
                NOTICE_RETRY,
                || async {
                    tokio::time::timeout(BUS_WAIT + RPC_TIMEOUT, await_mail(&bus, &identity))
                        .await
                        .map_err(io::Error::other)?
                },
            )
            .await;
        }));
        armed
    }
}

async fn await_mail(bus: &Path, identity: &str) -> io::Result<bool> {
    let mut client = match BusClient::connect_no_spawn(bus, Some(identity.to_owned())).await {
        Ok(client) => client,
        Err(BusClientError::HelloFailed {
            kind: BusErrorKind::NotRegistered,
            ..
        }) => {
            tokio::time::timeout(RPC_TIMEOUT, restore_registration(bus, identity))
                .await
                .map_err(io::Error::other)??;
            return Ok(false);
        }
        Err(error) => return Err(io::Error::other(error)),
    };
    let reply = client
        .send_recv(BusMessage::Await {
            timeout_ms: u64::try_from(BUS_WAIT.as_millis()).unwrap_or(u64::MAX),
            task: None,
        })
        .await
        .map_err(io::Error::other)?;
    match reply {
        BusReply::AwaitOk { envelopes, .. } => Ok(!envelopes.is_empty()),
        BusReply::AwaitTimeout {} => Ok(false),
        BusReply::Err { kind, message } => Err(io::Error::other(format!(
            "broker await rejected ({kind:?}): {message}"
        ))),
        _ => Err(io::Error::other("unexpected broker await reply")),
    }
}

async fn restore_registration(socket: &Path, identity: &str) -> io::Result<()> {
    let mut session = super::session::state().lock().await;
    if session.active_identity.as_deref() != Some(identity) || session.listen_mode != Some(true) {
        return Err(io::Error::other(
            "registration changed during broker recovery",
        ));
    }
    // Rebind on a fresh client. If recovery is cancelled, the fresh client
    // drops without leaving a partial reply on the MCP tool connection.
    let mut client = BusClient::connect_no_spawn(socket, None)
        .await
        .map_err(io::Error::other)?;
    let reply = client
        .send_recv(BusMessage::Register {
            name: identity.to_owned(),
            pid: std::process::id(),
            cwd: std::env::current_dir()
                .ok()
                .map(|dir| dir.display().to_string()),
            listen: true,
            origin: Some(Origin::Local),
        })
        .await
        .map_err(io::Error::other)?;
    if !matches!(reply, BusReply::RegisterOk { ref active, .. } if active == identity) {
        return Err(io::Error::other(format!(
            "broker refused registration recovery: {}",
            reply.variant_name()
        )));
    }
    session.bus = Some(client);
    drop(session);
    eprintln!("FAMP native Codex wake: restored the MCP registration after broker reconnect");
    Ok(())
}

async fn wait_for_lock(identity: &str, socket: &Path, thread: &str) -> Option<StopAwaitLock> {
    let mut retry = MIN_BACKOFF;
    loop {
        eprintln!("FAMP native Codex wake: Stop hook lock busy; retrying in {retry:?}");
        tokio::time::sleep(retry).await;
        if matches!(
            tokio::time::timeout(RPC_TIMEOUT, probe(socket, thread)).await,
            Ok(Ok(None))
        ) {
            eprintln!("FAMP native Codex wake: thread unloaded while waiting for Stop hook lock");
            return None;
        }
        if let Some(lock) = StopAwaitLock::try_acquire_native(identity) {
            return Some(lock);
        }
        retry = (retry * 2).min(MAX_BACKOFF);
    }
}

async fn run_worker<F, Fut>(
    socket: &Path,
    thread: &str,
    wakes: &AtomicU64,
    observed: &AtomicU64,
    schedule: &Mutex<NoticeSchedule>,
    retry_delay: Duration,
    mut wait: F,
) where
    F: FnMut() -> Fut,
    Fut: std::future::Future<Output = io::Result<bool>>,
{
    let mut bus_backoff = MIN_BACKOFF;
    let mut notice_backoff = MIN_BACKOFF;
    let mut next_wait = Box::pin(wait());
    let mut tick = tokio::time::interval(MIN_BACKOFF);
    tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    let mut next_bus_poll = Instant::now();
    let mut next_notice_attempt = Instant::now();
    let mut next_probe = Instant::now() + BUS_WAIT;
    loop {
        tokio::select! {
            result = &mut next_wait, if Instant::now() >= next_bus_poll => {
                match result {
                    Ok(has_mail) => {
                        bus_backoff = MIN_BACKOFF;
                        if has_mail {
                            wakes.fetch_add(1, Ordering::AcqRel);
                        }
                    }
                    Err(error) => {
                        eprintln!("FAMP native Codex wake: broker wait failed; retrying in {bus_backoff:?}: {error}");
                        next_bus_poll = Instant::now() + bus_backoff;
                        bus_backoff = (bus_backoff * 2).min(MAX_BACKOFF);
                    }
                }
                next_wait = Box::pin(wait());
            }
            _ = tick.tick() => {
                let generation = wakes.load(Ordering::Acquire);
                let seen = observed.load(Ordering::Acquire);
                let attempt = if Instant::now() >= next_notice_attempt {
                    schedule.lock().await.begin(generation, seen, retry_delay)
                } else {
                    None
                };
                if let Some((previous, fresh)) = attempt {
                    // Retry an unacknowledged notice only when the thread is idle.
                    match notify(socket, thread, !fresh).await {
                        Ok(Delivery::Sent) => {
                            schedule.lock().await.finish(retry_delay);
                            notice_backoff = MIN_BACKOFF;
                        }
                        Ok(Delivery::Deferred) => {
                            *schedule.lock().await = previous;
                            next_notice_attempt = Instant::now() + if fresh { notice_backoff } else { retry_delay };
                            notice_backoff = (notice_backoff * 2).min(MAX_BACKOFF);
                        }
                        Ok(Delivery::Gone) => {
                            eprintln!("FAMP native Codex wake: thread unloaded; stopping");
                            return;
                        }
                        Err(error) => {
                            if error.get_ref().is_some_and(IoErrorInner::is::<AmbiguousDelivery>) {
                                schedule.lock().await.finish(retry_delay);
                            } else {
                                *schedule.lock().await = previous;
                                next_notice_attempt = Instant::now() + notice_backoff;
                            }
                            eprintln!("FAMP native Codex wake: notice deferred: {error}");
                            notice_backoff = (notice_backoff * 2).min(MAX_BACKOFF);
                            next_probe = Instant::now() + BUS_WAIT;
                        }
                    }
                } else if Instant::now() >= next_probe {
                    next_probe = Instant::now() + BUS_WAIT;
                    match tokio::time::timeout(RPC_TIMEOUT, probe(socket, thread)).await {
                        Ok(Ok(None)) => {
                            eprintln!("FAMP native Codex wake: thread unloaded; stopping");
                            return;
                        }
                        Ok(Ok(Some(_))) => {}
                        Ok(Err(error)) => eprintln!("FAMP native Codex wake: probe failed; retrying: {error}"),
                        Err(_) => eprintln!("FAMP native Codex wake: probe timed out; retrying"),
                    }
                }
            }
        }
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

#[derive(Debug)]
struct RpcRejection(Value);

impl std::fmt::Display for RpcRejection {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "Codex RPC rejected request: {}", self.0)
    }
}

impl std::error::Error for RpcRejection {}

#[derive(Debug)]
struct AmbiguousDelivery(io::Error);

impl std::fmt::Display for AmbiguousDelivery {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "Codex notice submission is ambiguous: {}", self.0)
    }
}

impl std::error::Error for AmbiguousDelivery {}

fn rejected(error: &io::Error) -> bool {
    error
        .get_ref()
        .is_some_and(IoErrorInner::is::<RpcRejection>)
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
        proxy.call("initialize", json!({"clientInfo":{"name":"famp-native-wake","version":env!("CARGO_PKG_VERSION")},"capabilities":{"experimentalApi":true}})).await?;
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
                    return Err(io::Error::other(RpcRejection(error.clone())));
                }
                return Ok(response["result"].clone());
            }
        }
        Err(io::Error::other("Codex connection closed"))
    }

    async fn has_thread(&mut self, thread: &str) -> io::Result<bool> {
        let mut cursor = Value::Null;
        loop {
            let result = self
                .call("thread/loaded/list", json!({"cursor":cursor}))
                .await?;
            if result["data"]
                .as_array()
                .is_some_and(|threads| threads.iter().any(|id| id == thread))
            {
                return Ok(true);
            }
            cursor = result["nextCursor"].clone();
            if cursor.is_null() {
                return Ok(false);
            }
        }
    }

    async fn thread(&mut self, thread: &str) -> io::Result<Option<Value>> {
        let result = match self
            .call(
                "thread/read",
                json!({"threadId":thread,"includeTurns":false}),
            )
            .await
        {
            Ok(result) => result,
            Err(error) if rejected(&error) && !self.has_thread(thread).await? => return Ok(None),
            Err(error) => return Err(error),
        };
        let record = &result["thread"];
        Ok(
            (record["threadSource"] == "user" && record["status"]["type"] != "notLoaded")
                .then(|| record.clone()),
        )
    }

    async fn target(&mut self, thread: &str) -> io::Result<Target> {
        let Some(record) = self.thread(thread).await? else {
            return Ok(Target::Gone);
        };
        match record["status"]["type"].as_str() {
            Some("idle") => Ok(Target::Start),
            Some("active") => {
                let result = self
                    .call(
                        "thread/turns/list",
                        json!({
                            "threadId":thread, "limit":1, "itemsView":"notLoaded"
                        }),
                    )
                    .await?;
                if let Some(turn) = result["data"]
                    .get(0)
                    .filter(|turn| turn["status"] == "inProgress")
                {
                    if let Some(id) = turn["id"].as_str() {
                        return Ok(Target::Steer(id.to_owned()));
                    }
                }
                Ok(match self.thread(thread).await? {
                    Some(record) if record["status"]["type"] == "idle" => Target::Start,
                    Some(_) => Target::Busy,
                    None => Target::Gone,
                })
            }
            _ => Ok(Target::Busy),
        }
    }
}

#[derive(PartialEq, Eq)]
enum Target {
    Start,
    Steer(String),
    Busy,
    Gone,
}

enum Delivery {
    Sent,
    Deferred,
    Gone,
}

async fn probe(socket: &Path, thread: &str) -> io::Result<Option<Value>> {
    let mut app = AppServer::connect(socket).await?;
    app.thread(thread).await
}

async fn submit(app: &mut AppServer, target: &Target, thread: &str) -> io::Result<Delivery> {
    let mut params =
        json!({"threadId":thread,"input":[{"type":"text","text":NOTICE,"text_elements":[]}]});
    let method = match target {
        Target::Start => "turn/start",
        Target::Steer(turn) => {
            params["expectedTurnId"] = json!(turn);
            "turn/steer"
        }
        Target::Busy => return Ok(Delivery::Deferred),
        Target::Gone => return Ok(Delivery::Gone),
    };
    match tokio::time::timeout(RPC_TIMEOUT, app.call(method, params)).await {
        Ok(Ok(_)) => Ok(Delivery::Sent),
        Ok(Err(error)) if rejected(&error) => Err(error),
        Ok(Err(error)) => Err(io::Error::other(AmbiguousDelivery(error))),
        Err(error) => Err(io::Error::other(AmbiguousDelivery(io::Error::other(error)))),
    }
}

async fn notify(socket: &Path, thread: &str, idle_only: bool) -> io::Result<Delivery> {
    let (mut app, target) = tokio::time::timeout(RPC_TIMEOUT, async {
        let mut app = AppServer::connect(socket).await?;
        let target = app.target(thread).await?;
        Ok::<_, io::Error>((app, target))
    })
    .await
    .map_err(io::Error::other)??;
    if idle_only && matches!(target, Target::Steer(_)) {
        return Ok(Delivery::Deferred);
    }
    let result = submit(&mut app, &target, thread).await;
    if let Err(error) = &result {
        if rejected(error) {
            let updated = tokio::time::timeout(RPC_TIMEOUT, app.target(thread))
                .await
                .map_err(io::Error::other)??;
            if updated != target && (!idle_only || !matches!(updated, Target::Steer(_))) {
                return submit(&mut app, &updated, thread).await;
            }
        }
    }
    result
}

#[cfg(test)]
async fn send_notice(socket: &Path, thread: &str) -> io::Result<()> {
    notify(socket, thread, false).await.map(|_| ())
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)]
mod tests {
    use super::*;
    use std::sync::atomic::AtomicBool;
    use tokio::net::UnixListener;
    use tokio_tungstenite::accept_async;

    struct Fixture {
        _directory: tempfile::TempDir,
        socket: PathBuf,
        server: JoinHandle<()>,
        starts: Arc<AtomicU64>,
    }

    impl Fixture {
        fn new(active: bool, reject_steer: bool, reject_history: bool) -> Self {
            let directory = tempfile::tempdir_in("/tmp").unwrap();
            let socket = directory.path().join("app.sock");
            let listener = UnixListener::bind(&socket).unwrap();
            let starts = Arc::new(AtomicU64::new(0));
            let counter = Arc::clone(&starts);
            let active = Arc::new(AtomicBool::new(active));
            let server = tokio::spawn(async move {
                while let Ok((stream, _)) = listener.accept().await {
                    let starts = Arc::clone(&counter);
                    let active = Arc::clone(&active);
                    tokio::spawn(async move {
                        let mut connection = accept_async(stream).await.unwrap();
                        while let Some(Ok(Message::Text(line))) = connection.next().await {
                            let request: Value = serde_json::from_str(line.as_str()).unwrap();
                            let Some(id) = request.get("id") else {
                                continue;
                            };
                            let params = &request["params"];
                            let turns = json!([{"id":"old","status":"inProgress"}]);
                            let result = match request["method"].as_str().unwrap() {
                                "thread/read"
                                    if reject_history && params["includeTurns"] == true =>
                                {
                                    Err("full history is too large")
                                }
                                "thread/read" => Ok(json!({"thread":{
                                    "threadSource":"user",
                                    "status":{"type":if active.load(Ordering::Relaxed) {"active"} else {"idle"}},
                                    "turns":turns,
                                }})),
                                "thread/turns/list" => {
                                    assert_eq!(params["limit"], 1);
                                    assert_eq!(params["itemsView"], "notLoaded");
                                    Ok(json!({"data":turns}))
                                }
                                "turn/steer" if reject_steer => {
                                    active.store(false, Ordering::Relaxed);
                                    Err("expectedTurnId no longer matches")
                                }
                                "turn/start" | "turn/steer" => {
                                    starts.fetch_add(1, Ordering::Relaxed);
                                    Ok(json!({}))
                                }
                                _ => Ok(json!({})),
                            };
                            let response = match result {
                                Ok(result) => json!({"id":id,"result":result}),
                                Err(message) => {
                                    json!({"id":id,"error":{"code":-32600,"message":message}})
                                }
                            };
                            if connection
                                .send(Message::text(response.to_string()))
                                .await
                                .is_err()
                            {
                                break;
                            }
                        }
                    });
                }
            });
            Self {
                _directory: directory,
                socket,
                server,
                starts,
            }
        }

        async fn expect_notices(&self, count: u64) {
            tokio::time::timeout(Duration::from_secs(3), async {
                while self.starts.load(Ordering::Relaxed) < count {
                    tokio::time::sleep(Duration::from_millis(5)).await;
                }
            })
            .await
            .expect("expected Codex notice");
        }
    }

    impl Drop for Fixture {
        fn drop(&mut self) {
            self.server.abort();
        }
    }

    #[tokio::test]
    async fn rejects_stale_steer_then_retries_as_start() {
        let fixture = Fixture::new(true, true, false);
        send_notice(&fixture.socket, "thread").await.unwrap();
        fixture.expect_notices(1).await;
    }

    #[tokio::test]
    async fn active_notice_does_not_fetch_full_history() {
        let fixture = Fixture::new(true, false, true);
        send_notice(&fixture.socket, "thread").await.unwrap();
        fixture.expect_notices(1).await;
    }

    #[tokio::test]
    async fn worker_survives_transient_broker_error() {
        let fixture = Fixture::new(false, false, false);
        let mut call = 0;
        let wakes = AtomicU64::new(0);
        let observed = AtomicU64::new(0);
        let schedule = Mutex::default();
        let worker = run_worker(
            &fixture.socket,
            "thread",
            &wakes,
            &observed,
            &schedule,
            NOTICE_RETRY,
            || {
                call += 1;
                let call = call;
                async move {
                    match call {
                        1 => Err(io::Error::other("temporary broker error")),
                        2 => Ok(true),
                        _ => std::future::pending().await,
                    }
                }
            },
        );
        tokio::select! {
            () = worker => panic!("worker exited on transient broker error"),
            () = fixture.expect_notices(1) => {}
        }
    }

    #[tokio::test]
    async fn wake_during_inbox_read_is_not_suppressed() {
        let fixture = Fixture::new(false, false, false);
        let wakes = AtomicU64::new(0);
        let observed = AtomicU64::new(0);
        let schedule = Mutex::default();
        let (send, receive) = tokio::sync::mpsc::unbounded_channel::<bool>();
        let receive = tokio::sync::Mutex::new(receive);
        let worker = run_worker(
            &fixture.socket,
            "thread",
            &wakes,
            &observed,
            &schedule,
            NOTICE_RETRY,
            || async { Ok(receive.lock().await.recv().await.expect("wake fixture")) },
        );
        let test = async {
            send.send(true).unwrap();
            fixture.expect_notices(1).await;
            let entered = wakes.load(Ordering::Acquire);
            send.send(true).unwrap();
            while wakes.load(Ordering::Acquire) == entered {
                tokio::task::yield_now().await;
            }
            observed.store(entered, Ordering::Release);
            fixture.expect_notices(2).await;
        };
        tokio::select! { () = worker => panic!("worker exited"), () = test => {} }
    }

    fn start_reminder_worker(
        socket: PathBuf,
        wakes: Arc<AtomicU64>,
        observed: Arc<AtomicU64>,
        delay: Duration,
        schedule: Arc<Mutex<NoticeSchedule>>,
    ) -> JoinHandle<()> {
        tokio::spawn(async move {
            run_worker(
                &socket,
                "thread",
                &wakes,
                &observed,
                &schedule,
                delay,
                std::future::pending,
            )
            .await;
        })
    }

    #[tokio::test]
    async fn unread_notice_is_submitted_exactly_twice() {
        let fixture = Fixture::new(false, false, false);
        let worker = start_reminder_worker(
            fixture.socket.clone(),
            Arc::new(AtomicU64::new(1)),
            Arc::new(AtomicU64::new(0)),
            Duration::from_millis(350),
            Arc::default(),
        );
        fixture.expect_notices(2).await;
        tokio::time::sleep(Duration::from_millis(1250)).await;
        worker.abort();
        assert_eq!(fixture.starts.load(Ordering::Relaxed), 2);
    }

    #[tokio::test]
    async fn newer_message_reopens_budget_after_reminder_is_spent() {
        let fixture = Fixture::new(false, false, false);
        let wakes = Arc::new(AtomicU64::new(1));
        let worker = start_reminder_worker(
            fixture.socket.clone(),
            Arc::clone(&wakes),
            Arc::new(AtomicU64::new(0)),
            Duration::from_millis(350),
            Arc::default(),
        );
        fixture.expect_notices(2).await;
        tokio::time::sleep(Duration::from_millis(1000)).await;
        let before = fixture.starts.load(Ordering::Relaxed);
        wakes.store(2, Ordering::Release);
        fixture.expect_notices(3).await;
        worker.abort();
        assert_eq!(before, 2, "the next submission needs a newer message");
        assert_eq!(fixture.starts.load(Ordering::Relaxed), 3);
    }

    #[tokio::test]
    async fn pause_resume_does_not_send_an_extra_notice() {
        let fixture = Fixture::new(false, false, false);
        let wakes = Arc::new(AtomicU64::new(1));
        let observed = Arc::new(AtomicU64::new(0));
        let delay = Duration::from_secs(2);
        let schedule = Arc::new(Mutex::default());
        let worker = start_reminder_worker(
            fixture.socket.clone(),
            Arc::clone(&wakes),
            Arc::clone(&observed),
            delay,
            Arc::clone(&schedule),
        );
        fixture.expect_notices(1).await;
        worker.abort();
        let _ = worker.await;
        let resumed =
            start_reminder_worker(fixture.socket.clone(), wakes, observed, delay, schedule);
        tokio::time::sleep(Duration::from_millis(750)).await;
        resumed.abort();
        assert_eq!(fixture.starts.load(Ordering::Relaxed), 1);
    }
}
