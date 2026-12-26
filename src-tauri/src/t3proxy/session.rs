// Ported from t3boat (https://github.com/paukraft/t3boat), MIT License,
// Copyright (c) 2026 Pau Kraft. See NOTICE in src-tauri/src/t3proxy.

//! One T3 Code WebSocket. While the sandbox runs and the proxy holds it, frames pass through to
//! its server. While it sleeps, or once the proxy released it, the proxy answers what it
//! truthfully can (nothing changes on an idle sandbox) and wakes the sandbox for everything
//! else, bar the side information a chat shows: that waits for the next wake. A sandbox its
//! owner paused or stopped wakes for nothing, so what needs it fails with what to do as soon as
//! a read of the sandbox shows that.
//! After a wake it closes the socket once the calls in flight are answered, so T3 Code
//! reconnects and resyncs on its own.
//!
//! New in InstaADE: the runtime releases an idle sandbox (no user action for a while, no agent
//! working), and every session then closes its upstream socket, so the instabox port lease ends
//! and the sandbox can pause on its own. The session stays open towards T3 Code and answers it
//! as for a sleeping sandbox; the next user action opens the upstream again.

use super::cache::{Shell, refresh_server_time, request_key, sanitize_server_config};
use super::classify::{self, recorded_stream, recorded_unary};
use super::dpop::Refused;
use super::runtime::{Offline, Power, Runtime};
use super::threads::ThreadFlags;
use super::{assets, upstream};
use anyhow::Result;
use axum::extract::ws::{CloseFrame, Message as DownMsg, WebSocket};
use futures_util::stream::SplitSink;
use futures_util::{SinkExt, StreamExt};
use serde_json::{Value, json};
use std::collections::{HashMap, HashSet};
use std::sync::Arc;
use std::time::Duration;
use tokio::sync::mpsc;
use tokio::task::JoinHandle;
use tokio_tungstenite::tungstenite::Message as UpMsg;

/// A safety net only: calls in flight, including long operations, finish first.
const CLOSE_AFTER_WAKE_TIMEOUT: Duration = Duration::from_secs(600);
const MAX_CONNECT_ATTEMPTS: u32 = 3;
/// "Service restart": T3 Code reconnects at once.
const CLOSE_RECONNECT: u16 = 1012;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Phase {
    Settling,
    Asleep,
    Waking,
    Connecting,
    Live,
}

type Admission = Arc<tokio::sync::OwnedRwLockReadGuard<()>>;

struct Forwarded {
    _admission: Option<Admission>,
    settle: Option<std::time::Instant>,
    id: Value,
    tag: String,
    key: String,
    /// The cache epoch it was asked in: the state its answer describes.
    epoch: u64,
    /// A unary read whose answer is recorded.
    record: bool,
    chunks: usize,
}

enum Internal {
    Settled(Power),
    Woke(Result<()>),
    Connected(Result<Box<upstream::Upstream>>),
    Up(Option<String>),
    /// The upstream socket is gone; the sandbox's power when checked after.
    UpstreamLost(Power),
    CloseNow,
}

/// The orchestration streams whose events mean the sandbox's state is changing: an agent at
/// work, most likely. The runtime does not release a sandbox while they move.
fn is_orchestration_stream(tag: &str) -> bool {
    matches!(
        tag,
        "orchestration.subscribeShell" | "orchestration.subscribeThread"
    )
}

pub async fn run(sandbox: Arc<Runtime>, socket: WebSocket, client_query: String) {
    log_info!("T3 Code connected to {}", sandbox.id());
    let (down, mut down_rx) = socket.split();
    let (tx, mut rx) = mpsc::unbounded_channel();
    let mut s = Session {
        m: sandbox,
        down,
        query: client_query,
        phase: Phase::Settling,
        up: None,
        up_task: None,
        forwarded: HashMap::new(),
        cached: HashSet::new(),
        held: Vec::new(),
        failed: false,
        close_after_calls: false,
        release_after_calls: false,
        connect_attempts: 0,
        tx,
    };
    s.settle();

    let mut power = s.m.subscribe_power();
    let mut offline = s.m.subscribe_offline();
    let close = loop {
        let step = tokio::select! {
            Ok(()) = power.changed() => {
                let now = *power.borrow_and_update();
                s.on_power(now).await
            }
            Ok(()) = offline.changed() => {
                let now = *offline.borrow_and_update();
                s.on_offline(now).await
            }
            msg = down_rx.next() => match msg {
                Some(Ok(DownMsg::Text(text))) => s.on_down(text.as_str()).await,
                Some(Ok(DownMsg::Close(_))) | None | Some(Err(_)) => break None,
                Some(Ok(_)) => Ok(None),
            },
            Some(ev) = rx.recv() => s.on_internal(ev).await,
        };
        match step {
            Ok(None) => {}
            Ok(Some(reason)) => break Some(reason),
            Err(e) => {
                log_warn!("session error: {e:#}");
                break Some("proxy error".to_owned());
            }
        }
    };
    log_info!("T3 Code socket closing ({close:?})");
    if let Some(reason) = close {
        let _ = s
            .down
            .send(DownMsg::Close(Some(CloseFrame {
                code: CLOSE_RECONNECT,
                reason: reason.into(),
            })))
            .await;
    }
    s.drop_upstream();
}

struct Session {
    m: Arc<Runtime>,
    down: SplitSink<WebSocket, DownMsg>,
    query: String,
    phase: Phase,
    up: Option<mpsc::UnboundedSender<UpMsg>>,
    up_task: Option<JoinHandle<()>>,
    /// Requests sent upstream on this socket, by request id.
    forwarded: HashMap<String, Forwarded>,
    /// Streams answered locally, left open.
    cached: HashSet<String>,
    /// Requests waiting for the sandbox.
    held: Vec<Value>,
    /// Requests failed because the sandbox did not wake: T3 Code asks again after a resync.
    failed: bool,
    /// After a wake: close for a resync once no call is in flight.
    close_after_calls: bool,
    /// The runtime released the sandbox while calls were in flight: close the upstream once
    /// they are answered.
    release_after_calls: bool,
    connect_attempts: u32,
    tx: mpsc::UnboundedSender<Internal>,
}

/// `Some(reason)` closes the client socket so T3 Code reconnects.
type Step = Result<Option<String>>;

pub(super) fn id_key(id: &Value) -> String {
    match id {
        Value::String(s) => s.clone(),
        other => other.to_string(),
    }
}

fn exit_success(id: &Value, value: Value) -> Value {
    json!({"_tag": "Exit", "requestId": id, "exit": {"_tag": "Success", "value": value}})
}

fn exit_die(id: &Value, message: &str) -> Value {
    json!({"_tag": "Exit", "requestId": id, "exit": {"_tag": "Failure", "cause": [{"_tag": "Die", "defect": message}]}})
}

fn exit_interrupt(id: &Value) -> Value {
    json!({"_tag": "Exit", "requestId": id, "exit": {"_tag": "Failure", "cause": [{"_tag": "Interrupt", "fiberId": null}]}})
}

fn chunk(id: &Value, values: Vec<Value>) -> Value {
    json!({"_tag": "Chunk", "requestId": id, "values": values})
}

/// Effect RPC accepts one message or an array of them per frame.
pub(super) fn messages(text: &str) -> Result<Vec<Value>> {
    Ok(match serde_json::from_str::<Value>(text)? {
        Value::Array(items) => items,
        one => vec![one],
    })
}

impl Session {
    async fn send(&mut self, msg: &Value) -> Result<()> {
        self.down.send(DownMsg::text(msg.to_string())).await?;
        Ok(())
    }

    fn send_up(&self, msg: &Value) {
        if let Some(up) = &self.up {
            let _ = up.send(UpMsg::text(msg.to_string()));
        }
    }

    /// Learns whether the sandbox runs without blocking this socket's loop.
    fn settle(&self) {
        let m = self.m.clone();
        let tx = self.tx.clone();
        tokio::spawn(async move {
            if m.power() != Power::Stopped {
                drop(m.admission.read().await);
            }
            let _ = tx.send(Internal::Settled(m.settled_power().await));
        });
    }

    async fn on_down(&mut self, text: &str) -> Step {
        for msg in messages(text)? {
            let id = msg.get("requestId").map(id_key);
            match msg["_tag"].as_str().unwrap_or_default() {
                // Liveness of the client socket is the proxy's job, awake or not.
                "Ping" => self.send(&json!({"_tag": "Pong"})).await?,
                "Pong" => {}
                "Request" => self.on_request(msg).await?,
                "Interrupt" => {
                    let id = id.unwrap_or_default();
                    if self.forwarded.contains_key(&id) {
                        self.send_up(&msg);
                    } else if self.cached.remove(&id) || self.take_held(&id) {
                        self.send(&exit_interrupt(&msg["requestId"])).await?;
                    }
                }
                _ if self.phase == Phase::Live => self.send_up(&msg),
                _ => {}
            }
        }
        Ok(None)
    }

    fn take_held(&mut self, id: &str) -> bool {
        let before = self.held.len();
        self.held.retain(|r| id_key(&r["id"]) != id);
        before != self.held.len()
    }

    fn admit(&mut self) -> Option<Admission> {
        if let Ok(guard) = self.m.admission.clone().try_read_owned() {
            return Some(Arc::new(guard));
        }
        self.drop_upstream();
        self.phase = Phase::Settling;
        self.settle();
        None
    }

    async fn on_request(&mut self, req: Value) -> Result<()> {
        let tag = req["tag"].as_str().unwrap_or_default().to_owned();
        log_debug!("rpc {tag} ({:?})", self.phase);
        let action = classify::is_user_action(&tag, &req["payload"]);
        match self.phase {
            // A sandbox about to freeze must not take new work: wait for it, then resume it on
            // a fresh upstream.
            Phase::Live if action && self.m.is_stopping() => {
                self.fail_upstream().await?;
                self.held.push(req);
                self.wake();
            }
            Phase::Live => {
                let Some(admission) = self.admit() else {
                    if action {
                        self.m.cancel_park();
                    }
                    self.held.push(req);
                    return Ok(());
                };
                if self.m.power() != Power::Running {
                    self.held.push(req);
                    self.release().await?;
                } else {
                    self.forward(req, admission);
                }
            }
            Phase::Asleep => self.on_asleep(req).await?,
            Phase::Settling | Phase::Waking | Phase::Connecting => {
                if action {
                    self.m.cancel_park();
                }
                self.held.push(req);
            }
        }
        Ok(())
    }

    /// A request to a sleeping sandbox: answered locally where possible, else held. Side
    /// information waits unanswered for the next wake; anything else wakes the sandbox.
    async fn on_asleep(&mut self, req: Value) -> Result<()> {
        if let Some(replies) = self.answer_locally(&req) {
            for r in replies {
                self.send(&r).await?;
            }
            return Ok(());
        }
        let tag = req["tag"].as_str().unwrap_or_default();
        let payload = &req["payload"];
        // A sandbox its owner paused or stopped never wakes for what T3 Code asks on its own:
        // that fails at once with what to do, as instabox answers its public port. A person's
        // action asks, and the runtime, reading it afresh, refuses it the same way (`Offline`).
        let refusal = self.m.refusal();
        if !classify::is_side_info(tag, payload)
            && (refusal.is_none() || classify::is_user_action(tag, payload))
        {
            log_info!("waking {} for {tag}", self.m.id());
            self.wake();
        } else if let Some(offline) = refusal {
            return self.fail(&req["id"], &offline.to_string()).await;
        }
        self.held.push(req);
        Ok(())
    }

    /// Fails a request that would wait for a wake that does not come.
    async fn fail(&mut self, id: &Value, message: &str) -> Result<()> {
        let failure = self.failure(id, message);
        self.send(&failure).await
    }

    /// What `fail` sends. T3 Code asks again after the resync it calls for.
    fn failure(&mut self, id: &Value, message: &str) -> Value {
        self.failed = true;
        exit_die(id, message)
    }

    /// A failure for want of the sandbox: what to do while its owner keeps it offline, else
    /// `asleep`, as for a sandbox that paused itself.
    fn unanswered(&mut self, id: &Value, asleep: &str) -> Value {
        match self.m.refusal() {
            Some(offline) => self.failure(id, &offline.to_string()),
            None => exit_die(id, asleep),
        }
    }

    /// Ends what waits for a wake only its owner starts: answered from what was recorded where
    /// it can be, else failed with what to do.
    async fn end_held(&mut self, offline: &str) -> Result<()> {
        for req in std::mem::take(&mut self.held) {
            if let Some(replies) = self.answer_locally(&req) {
                for r in replies {
                    self.send(&r).await?;
                }
                continue;
            }
            self.fail(&req["id"], offline).await?;
        }
        Ok(())
    }

    /// A read found its owner pausing or stopping the sandbox. One the proxy released counts as
    /// asleep already, so its power does not change: what it holds for the next wake ends here.
    /// In any other phase a wake or a settle under way reads the sandbox afresh.
    async fn on_offline(&mut self, offline: bool) -> Step {
        if offline
            && self.phase == Phase::Asleep
            && let Some(refusal) = self.m.refusal()
        {
            self.end_held(&refusal.to_string()).await?;
        }
        Ok(None)
    }

    /// T3 Code holds what only the live server corrects: streams answered from the cache, or
    /// requests failed while the sandbox did not wake. After a wake the socket closes for that.
    fn resync_after_wake(&self) -> bool {
        !self.cached.is_empty() || self.failed
    }

    fn forward(&mut self, req: Value, admission: Admission) {
        let tag = req["tag"].as_str().unwrap_or_default().to_owned();
        let payload = &req["payload"];
        let key = request_key(&tag, payload);
        let record = recorded_unary(&tag, payload);
        // Counted only when it reaches the sandbox: a call answered locally changes nothing.
        let sent = classify::is_user_action(&tag, payload).then(|| self.m.user_action());
        let settle = sent.filter(|_| {
            tag == "orchestration.dispatchCommand" && payload["type"] == "thread.settle"
        });
        if tag == "orchestration.subscribeThread"
            && let Some(flags) = ThreadFlags::from_payload(payload)
        {
            self.m.cache.lock().unwrap().thread_encoding = Some(flags);
        }
        let epoch = self.m.cache.lock().unwrap().epoch;
        self.forwarded.insert(
            id_key(&req["id"]),
            Forwarded {
                _admission: (!classify::is_subscription(&tag)).then_some(admission),
                settle,
                id: req["id"].clone(),
                tag,
                key,
                epoch,
                record,
                chunks: 0,
            },
        );
        self.send_up(&req);
    }

    /// A call or finite stream awaits its answer from the sandbox.
    fn calls_in_flight(&self) -> bool {
        self.forwarded
            .values()
            .any(|f| !classify::is_subscription(&f.tag))
    }

    /// What the proxy can answer for a sleeping sandbox without lying. `None`: needs the sandbox.
    fn answer_locally(&mut self, req: &Value) -> Option<Vec<Value>> {
        let id = &req["id"];
        let tag = req["tag"].as_str()?;
        let payload = &req["payload"];
        let open = |s: &mut Self| {
            s.cached.insert(id_key(id));
        };
        if tag == "server.probe" {
            return Some(vec![exit_success(id, json!({}))]);
        }
        if classify::is_void_signal(tag) {
            return Some(vec![exit_success(id, Value::Null)]);
        }
        if classify::SILENT_STREAMS.contains(&tag) {
            open(self);
            return Some(vec![]);
        }
        let key = request_key(tag, payload);
        if classify::is_background_probe(tag, payload) {
            let value = self.m.cache.lock().unwrap().unary(&key, true);
            // A URL whose bytes are not on this computer would only fail to load.
            let value = value.filter(|v| {
                tag != "assets.createUrl"
                    || assets::answer_path(self.m.dir(), v).is_some_and(|f| f.exists())
            });
            return Some(vec![match value {
                Some(v) => exit_success(id, v),
                None => self.unanswered(id, "sandbox is asleep"),
            }]);
        }
        if classify::is_connection_stream(tag) {
            let mut items = self.m.cache.lock().unwrap().stream(&key)?;
            if tag == "subscribeServerConfig" {
                items.iter_mut().for_each(refresh_server_time);
            }
            open(self);
            return Some(vec![chunk(id, items)]);
        }
        if tag == "orchestration.dispatchCommand" && payload["type"] == "thread.settle" {
            if payload["threadId"].as_str().is_none_or(str::is_empty) {
                return Some(vec![exit_die(id, "missing thread ID")]);
            }
            let sequence = self.m.fresh_capture().map_or(0, |c| c.sequence);
            return match self.m.defer(payload) {
                Ok(true) => Some(vec![exit_success(id, json!({"sequence": sequence}))]),
                Ok(false) => None,
                Err(e) => Some(vec![exit_die(id, &e.to_string())]),
            };
        }
        // Everything else describes state, so it is only true if the sandbox slept the way the
        // proxy saw it: confirmed capture, nothing run since.
        let capture = self.m.fresh_capture()?;
        match tag {
            "orchestration.subscribeShell" => {
                let synchronized = json!({"kind": "synchronized"});
                let items = match capture.shell(payload["afterSequence"].as_u64())? {
                    Shell::UpToDate => vec![synchronized],
                    Shell::Snapshot(snapshot) => vec![
                        json!({"kind": "snapshot", "snapshot": snapshot}),
                        synchronized,
                    ],
                };
                open(self);
                Some(vec![chunk(id, items)])
            }
            "orchestration.subscribeThread" => {
                let thread = payload["threadId"].as_str()?;
                let high_water = capture.threads.get(thread).copied().unwrap_or(0);
                // The server's own rule: a cursor at the thread's high-water missed nothing.
                // Any other client gets the chat as the sandbox sleeps with it.
                let mut items = Vec::new();
                if payload["afterSequence"].as_u64() != Some(high_water) {
                    let body = self.m.stored_thread(
                        &capture,
                        thread,
                        ThreadFlags::from_payload(payload)?,
                    )?;
                    let mut snapshot: Value = serde_json::from_slice(&body).ok()?;
                    snapshot
                        .as_object_mut()?
                        .insert("kind".into(), "snapshot".into());
                    items.push(snapshot);
                }
                if payload["requestCompletionMarker"].as_bool() == Some(true) {
                    items.push(json!({"kind": "synchronized"}));
                }
                open(self);
                Some(if items.is_empty() {
                    vec![]
                } else {
                    vec![chunk(id, items)]
                })
            }
            "orchestration.dispatchCommand" => {
                let kind = payload["type"].as_str()?;
                let wakes = classify::WAKING_COMMANDS.contains(&kind);
                if !wakes && !classify::DEFERRABLE_COMMANDS.contains(&kind) {
                    return None;
                }
                // A message to a sandbox its owner paused is not taken in to wait: it goes the
                // way of any action, which reads the sandbox and fails with what to do.
                if wakes && self.m.refusal().is_some() {
                    return None;
                }
                match self.m.defer(payload) {
                    Ok(true) => {}
                    Ok(false) => return None,
                    Err(e) => return Some(vec![exit_die(id, &e.to_string())]),
                }
                if wakes {
                    log_info!("waking {} for {kind}", self.m.id());
                    self.wake();
                }
                Some(vec![exit_success(
                    id,
                    json!({"sequence": capture.sequence}),
                )])
            }
            _ if recorded_stream(tag).is_some() => {
                let items = self.m.cache.lock().unwrap().stream(&key)?;
                open(self);
                Some(vec![chunk(id, items)])
            }
            _ if recorded_unary(tag, payload) => {
                let value = self
                    .m
                    .cache
                    .lock()
                    .unwrap()
                    .unary(&key, classify::serves_last_seen(tag, payload))?;
                Some(vec![exit_success(id, value)])
            }
            _ => None,
        }
    }

    fn wake(&mut self) {
        if matches!(self.phase, Phase::Waking | Phase::Connecting) {
            return;
        }
        self.m.cancel_park();
        self.phase = Phase::Waking;
        let m = self.m.clone();
        let tx = self.tx.clone();
        tokio::spawn(async move {
            let _ = tx.send(Internal::Woke(m.ensure_awake().await));
        });
    }

    fn connect(&mut self) {
        self.phase = Phase::Connecting;
        self.connect_attempts += 1;
        let (m, query) = (self.m.clone(), self.query.clone());
        let tx = self.tx.clone();
        tokio::spawn(async move {
            let up = m.connect_upstream(&upstream::rpc_target(&query)).await;
            let _ = tx.send(Internal::Connected(up.map(Box::new)));
        });
    }

    /// The sandbox was deleted: the socket closes. The runtime released it (or it stopped): the
    /// upstream closes and the session answers locally from here. It woke for someone else: a
    /// socket parked on cached answers goes live, once what it holds went upstream.
    async fn on_power(&mut self, power: Power) -> Step {
        if power == Power::Missing {
            return Ok(Some("sandbox deleted".into()));
        }
        if power == Power::Stopped && self.phase == Phase::Live {
            return self.release().await;
        }
        if power == Power::Running {
            self.release_after_calls = false;
        }
        if power != Power::Running || self.phase != Phase::Asleep {
            return Ok(None);
        }
        if self.held.is_empty() && self.resync_after_wake() {
            return Ok(Some("sandbox woke".into()));
        }
        self.connect();
        Ok(None)
    }

    async fn on_internal(&mut self, ev: Internal) -> Step {
        match ev {
            Internal::Settled(Power::Running) => self.connect(),
            Internal::Settled(_) => self.go_asleep().await?,
            Internal::Woke(Ok(())) => self.connect(),
            Internal::Woke(Err(e)) => {
                // Its owner paused or stopped it, read now or before (a failed read, the cooldown
                // after a failed wake): nothing may wait for the wake only its owner starts. Any
                // other failure fails all that waited.
                match e
                    .downcast_ref::<Offline>()
                    .cloned()
                    .or_else(|| self.m.refusal())
                {
                    Some(offline) => self.end_held(&offline.to_string()).await?,
                    None => {
                        let msg = format!("The sandbox could not wake: {e:#}");
                        for req in std::mem::take(&mut self.held) {
                            self.fail(&req["id"], &msg).await?;
                        }
                    }
                }
                self.phase = Phase::Asleep;
            }
            Internal::Connected(Ok(ws)) => {
                self.connect_attempts = 0;
                self.attach_upstream(*ws);
                self.phase = Phase::Live;
                let Some(admission) = self.admit() else {
                    return Ok(None);
                };
                if self.m.power() != Power::Running {
                    return self.release().await;
                }
                return self.release_held(admission);
            }
            Internal::Connected(Err(e)) => {
                log_warn!("upstream connect for {}: {e:#}", self.m.id());
                // T3 refused the proxy's session: say so to what waits, and stay asleep. No
                // retry and no close, so T3 Code does not loop on it.
                if let Some(refused) = e.downcast_ref::<Refused>() {
                    let msg = refused.to_string();
                    for req in std::mem::take(&mut self.held) {
                        self.send(&exit_die(&req["id"], &msg)).await?;
                    }
                    self.connect_attempts = 0;
                    self.phase = Phase::Asleep;
                    return Ok(None);
                }
                if self.connect_attempts >= MAX_CONNECT_ATTEMPTS {
                    return Ok(Some("sandbox unreachable".into()));
                }
                // Asleep after all, or not ready yet: a wake sorts out both.
                self.phase = Phase::Asleep;
                self.wake();
            }
            Internal::Up(Some(text)) => return self.on_up(&text).await,
            Internal::Up(None) => return self.on_upstream_lost().await,
            Internal::UpstreamLost(power) => return self.after_upstream_lost(power).await,
            Internal::CloseNow => return Ok(Some("sandbox woke".into())),
        }
        Ok(None)
    }

    /// New: the runtime released the sandbox. The upstream closes once no call waits on it, so
    /// its port lease ends; subscriptions stay open towards T3 Code, now answered by nobody (the
    /// state they show is final while nothing runs), and every request from here is handled as
    /// for a sleeping sandbox.
    async fn release(&mut self) -> Step {
        if self.calls_in_flight() {
            self.release_after_calls = true;
            return Ok(None);
        }
        self.release_after_calls = false;
        log_info!("{}: upstream closed, the sandbox may sleep", self.m.id());
        self.drop_upstream();
        self.go_asleep().await?;
        Ok(None)
    }

    /// The sandbox sleeps: what was held meanwhile is handled like any request to it.
    async fn go_asleep(&mut self) -> Result<()> {
        self.phase = Phase::Asleep;
        for req in std::mem::take(&mut self.held) {
            self.on_asleep(req).await?;
        }
        Ok(())
    }

    fn release_held(&mut self, admission: Admission) -> Step {
        let held = std::mem::take(&mut self.held);
        if !self.resync_after_wake() {
            held.into_iter()
                .for_each(|r| self.forward(r, admission.clone()));
            return Ok(None);
        }
        // Streams answered from cache cannot turn live in place, and failed ones do not come
        // back by themselves: finish the calls and finite streams, then close so T3 Code
        // resubscribes against the live server.
        held.into_iter()
            .filter(|r| !classify::is_subscription(r["tag"].as_str().unwrap_or_default()))
            .for_each(|r| self.forward(r, admission.clone()));
        if !self.calls_in_flight() {
            return Ok(Some("sandbox woke".into()));
        }
        self.close_after_calls = true;
        let tx = self.tx.clone();
        tokio::spawn(async move {
            tokio::time::sleep(CLOSE_AFTER_WAKE_TIMEOUT).await;
            let _ = tx.send(Internal::CloseNow);
        });
        Ok(None)
    }

    fn attach_upstream(&mut self, ws: upstream::Upstream) {
        let (mut sink, mut stream) = ws.split();
        let (up_tx, mut up_rx) = mpsc::unbounded_channel::<UpMsg>();
        let tx = self.tx.clone();
        let task = tokio::spawn(async move {
            let mut ping = tokio::time::interval(upstream::PING);
            let mut deadline = tokio::time::Instant::now() + upstream::SILENCE;
            loop {
                tokio::select! {
                    out = up_rx.recv() => match out {
                        Some(m) => if sink.send(m).await.is_err() { break },
                        None => break,
                    },
                    _ = ping.tick() => if sink.send(UpMsg::Ping(Default::default())).await.is_err() { break },
                    _ = tokio::time::sleep_until(deadline) => break,
                    inbound = stream.next() => {
                        deadline = tokio::time::Instant::now() + upstream::SILENCE;
                        match inbound {
                            Some(Ok(UpMsg::Text(t))) => { let _ = tx.send(Internal::Up(Some(t.to_string()))); }
                            Some(Ok(UpMsg::Close(_))) | Some(Err(_)) | None => break,
                            Some(Ok(_)) => {}
                        }
                    }
                }
            }
            let _ = tx.send(Internal::Up(None));
        });
        self.up = Some(up_tx);
        self.up_task = Some(task);
    }

    fn drop_upstream(&mut self) {
        self.up = None;
        if let Some(t) = self.up_task.take() {
            t.abort();
        }
        for (id, f) in self.forwarded.drain() {
            if classify::is_subscription(&f.tag) {
                self.cached.insert(id);
            }
        }
    }

    async fn on_up(&mut self, text: &str) -> Step {
        for mut msg in messages(text)? {
            let id = msg.get("requestId").map(id_key).unwrap_or_default();
            match msg["_tag"].as_str().unwrap_or_default() {
                "Pong" => continue,
                "Chunk" => {
                    if let Some(f) = self.forwarded.get_mut(&id)
                        && let Some(values) = msg.get_mut("values").and_then(Value::as_array_mut)
                    {
                        if f.tag == "subscribeServerConfig" {
                            values
                                .iter_mut()
                                .filter_map(|v| v.get_mut("config"))
                                .for_each(sanitize_server_config);
                        }
                        let first = f.chunks == 0;
                        f.chunks += 1;
                        // A stream's first chunk is its snapshot; later ones are changes.
                        if !first && is_orchestration_stream(&f.tag) {
                            self.m.state_moved();
                        }
                        self.m
                            .cache
                            .lock()
                            .unwrap()
                            .record_stream_items(&f.tag, &f.key, values, first);
                    }
                }
                "Exit" => {
                    let success = msg["exit"]["_tag"] == "Success";
                    if !success {
                        log_debug!("rpc failed: {}", msg["exit"]["cause"][0]["_tag"]);
                    }
                    let value = msg["exit"].get_mut("value");
                    if let (Some(f), true, Some(value)) =
                        (self.forwarded.remove(&id), success, value)
                    {
                        if let Some(sent) = f.settle {
                            self.m.settled(sent);
                        }
                        if f.tag == "server.getConfig" {
                            sanitize_server_config(value);
                        }
                        if f.record {
                            let mut cache = self.m.cache.lock().unwrap();
                            if f.tag == "server.refreshProviders" {
                                cache.fold_providers(&value["providers"]);
                            }
                            if f.tag == "assets.createUrl"
                                && let Some(earlier) = cache.unary.get(&f.key)
                            {
                                assets::carry(self.m.dir(), &earlier.value, value);
                            }
                            cache.record_unary(&f.key, f.epoch, value);
                        }
                    }
                }
                _ => {}
            }
            self.send(&msg).await?;
            if self.close_after_calls && msg["_tag"] == "Exit" && !self.calls_in_flight() {
                return Ok(Some("sandbox woke".into()));
            }
            if self.release_after_calls && msg["_tag"] == "Exit" && !self.calls_in_flight() {
                return self.release().await;
            }
        }
        Ok(None)
    }

    /// Calls and finite streams in flight upstream fail; subscriptions stay open on the client,
    /// now answered by nobody (their state is final if the sandbox went to sleep).
    async fn fail_upstream(&mut self) -> Result<()> {
        let failed: Vec<Value> = self
            .forwarded
            .values()
            .filter(|f| !classify::is_subscription(&f.tag))
            .map(|f| f.id.clone())
            .collect();
        self.drop_upstream();
        for id in failed {
            let failure = self.unanswered(&id, "The sandbox went to sleep");
            self.send(&failure).await?;
        }
        Ok(())
    }

    /// Fails the old upstream, then checks why it went, off the loop.
    async fn on_upstream_lost(&mut self) -> Step {
        self.fail_upstream().await?;
        if self.phase != Phase::Live {
            // A wake of ours is under way and will reconnect.
            return Ok(None);
        }
        self.phase = Phase::Settling;
        let m = self.m.clone();
        let tx = self.tx.clone();
        tokio::spawn(async move {
            let power = m.refresh_power().await.unwrap_or(Power::Unknown);
            let power = if matches!(power, Power::Stopping | Power::Stopped) {
                m.settled_power().await
            } else {
                power
            };
            let _ = tx.send(Internal::UpstreamLost(power));
        });
        Ok(None)
    }

    async fn after_upstream_lost(&mut self, power: Power) -> Step {
        // A network blip, or a sleep the client may have missed the end of (the laptop slept
        // too): let T3 Code reconnect and resync.
        if power != Power::Stopped || self.m.fresh_capture().is_none() {
            return Ok(Some("upstream lost".into()));
        }
        // The sandbox went to sleep under an open socket, the way the proxy saw it: the
        // client's view stays true; keep the socket and answer locally from here.
        log_info!("{} went to sleep with a client attached", self.m.id());
        self.go_asleep().await?;
        Ok(None)
    }
}
