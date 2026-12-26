use crate::{
    auth::{Auth, Session},
    server::{Guest, Socket},
};
use anyhow::{Result, bail, ensure};
use futures_util::{SinkExt, StreamExt};
use serde_json::{Value, json};
use std::{collections::HashMap, sync::Arc, time::Duration};
use t3_wire::{QUIET, chunk, exit_die, exit_success, messages};
use tokio::{
    sync::{mpsc, oneshot},
    time::{Instant, timeout},
};
use tokio_tungstenite::tungstenite::Message;

const IO: Duration = Duration::from_secs(15);
#[derive(Clone)]
pub struct Reply {
    pub queue: mpsc::Sender<Value>,
    pub overflow: tokio::sync::watch::Sender<bool>,
}

impl Reply {
    fn is_closed(&self) -> bool {
        self.queue.is_closed() || *self.overflow.borrow()
    }

    fn send(&self, value: Value) -> bool {
        match self.queue.try_send(value) {
            Ok(()) => true,
            Err(mpsc::error::TrySendError::Full(_)) => {
                self.overflow.send_replace(true);
                false
            }
            Err(mpsc::error::TrySendError::Closed(_)) => false,
        }
    }
}

pub enum Event {
    Shell(Session, oneshot::Sender<Value>),
    Request(Session, Reply, Value),
}

#[derive(PartialEq, Clone, Copy)]
enum Kind {
    Stream,
    Read,
    Send,
}

fn fields(v: &Value, names: &[&str]) -> bool {
    v.as_object()
        .is_some_and(|o| o.keys().all(|k| names.contains(&k.as_str())))
}

fn id(v: &Value) -> bool {
    v.as_str()
        .is_some_and(|s| !s.trim().is_empty() && s.len() <= 256)
}

fn model_selection(v: &Value) -> bool {
    fields(v, &["instanceId", "model", "options"])
        && v["instanceId"].as_str().is_some_and(|name| {
            name.len() <= 64
                && name.starts_with(|c: char| c.is_ascii_alphabetic())
                && name
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'))
        })
        && id(&v["model"])
        && v.get("options").is_none_or(|options| {
            options.as_array().is_some_and(|rows| {
                rows.iter().all(|row| {
                    fields(row, &["id", "value"])
                        && id(&row["id"])
                        && (id(&row["value"]) || row["value"].is_boolean())
                })
            })
        })
}

fn plain_message(p: &Value) -> bool {
    fields(
        p,
        &[
            "type",
            "commandId",
            "threadId",
            "messageId",
            "text",
            "attachments",
            "dispatchMode",
            "createdBy",
            "creationSource",
            "deliveryIntent",
            "titleSeed",
            "modelSelection",
        ],
    ) && p["type"] == "message.dispatch"
        && ["commandId", "threadId", "messageId"]
            .iter()
            .all(|key| id(&p[key]))
        && p["text"].as_str().is_some_and(|s| {
            let text = s.trim();
            !text.is_empty()
                && !["/logout", "/compact"]
                    .iter()
                    .any(|cmd| text.eq_ignore_ascii_case(cmd))
        })
        && p["attachments"].as_array().is_some_and(Vec::is_empty)
        && p["createdBy"] == "user"
        && matches!(p["creationSource"].as_str(), Some("web" | "mobile"))
        && fields(&p["dispatchMode"], &["type"])
        && matches!(
            p["dispatchMode"]["type"].as_str(),
            Some("start_immediately" | "queue_after_active")
        )
        && p.get("deliveryIntent").is_none_or(|v| v == "auto")
        && p.get("titleSeed")
            .is_none_or(|v| v.as_str().is_some_and(|s| !s.trim().is_empty()))
        && p.get("modelSelection").is_none_or(model_selection)
}

fn policy(request: &Value) -> Option<Kind> {
    if !fields(
        request,
        &[
            "_tag", "id", "tag", "payload", "headers", "traceId", "spanId", "sampled",
        ],
    ) {
        return None;
    }
    let p = &request["payload"];
    match request["tag"].as_str()? {
        "orchestration.subscribeShell" | "orchestration.subscribeThread" => {
            let thread = request["tag"] == "orchestration.subscribeThread";
            p.as_object()?
                .iter()
                .all(|(k, v)| match k.as_str() {
                    "threadId" => thread && id(v),
                    "afterSequence" => v.is_u64(),
                    "requestCompletionMarker" => v.is_boolean(),
                    "httpSnapshotFallback" if !thread => v == true,
                    "knownProjectIdentities" if !thread => v.is_string(),
                    "omitIdleSubagents" | "omitOlderSettled" if !thread => v.is_boolean(),
                    "acceptBoundedSnapshot"
                    | "acceptDeferredWork"
                    | "acceptCompactTurnItems"
                    | "acceptDedupedBodies"
                    | "acceptCompactIds"
                        if thread =>
                    {
                        v.is_boolean()
                    }
                    _ => false,
                })
                .then_some(())?;
            (!thread || id(&p["threadId"])).then_some(Kind::Stream)
        }
        "subscribeServerConfig"
            if fields(
                p,
                &[
                    "environmentThemes",
                    "usageLimitSources",
                    "usageLimitsCommand",
                    "workspaceSnapshotsOnDemand",
                    "providerCatalogsOnDemand",
                    "providerCatalogDigests",
                    "providerStatusDeltas",
                ],
            ) && p.as_object()?.values().all(Value::is_boolean) =>
        {
            Some(Kind::Stream)
        }
        "subscribeServerLifecycle" if fields(p, &[]) => Some(Kind::Stream),
        "server.getConfig" if fields(p, &[]) => Some(Kind::Read),
        "orchestration.dispatchCommand" if plain_message(p) => Some(Kind::Send),
        _ => None,
    }
}

fn sanitize_config(value: &mut Value, descriptor: &Value) {
    if let Some(obj) = value.as_object_mut() {
        for name in [
            "directEndpoints",
            "shellThreadFamilies",
            "shellOlderSettled",
            "threadSnapshotPagination",
        ] {
            obj.remove(name);
        }
        obj.insert("environment".into(), descriptor.clone());
        obj.insert("auth".into(), crate::server::auth_descriptor());
    }
}

struct Call {
    session: Session,
    reply: Reply,
    request: Value,
    kind: Kind,
    recording: Option<Vec<Value>>,
}
impl Call {
    fn key(&self) -> String {
        format!("{} {}", self.request["tag"], self.request["payload"])
    }
    fn client_id(&self) -> &Value {
        &self.request["id"]
    }
}

struct Hub {
    descriptor: Value,
    disconnect: tokio::sync::watch::Sender<()>,
    guest: Guest,
    auth: Arc<Auth>,
    socket: Option<Socket>,
    calls: HashMap<String, Call>,
    next: u64,
    last: Instant,
    shell: Option<Value>,
    cache: HashMap<String, Value>,
}

pub fn start(
    guest: Guest,
    auth: Arc<Auth>,
    descriptor: Value,
    disconnect: tokio::sync::watch::Sender<()>,
) -> mpsc::Sender<Event> {
    let (tx, rx) = mpsc::channel(128);
    let hub = Hub {
        descriptor,
        disconnect,
        guest,
        auth,
        socket: None,
        calls: HashMap::new(),
        next: 0,
        last: Instant::now(),
        shell: None,
        cache: HashMap::new(),
    };
    tokio::spawn(hub.run(rx));
    tx
}

impl Hub {
    async fn run(mut self, mut rx: mpsc::Receiver<Event>) {
        let mut tick = tokio::time::interval(Duration::from_secs(1));
        loop {
            let result = tokio::select! {
                event=rx.recv()=>match event{
                    Some(Event::Shell(s,reply))=>{
                        if !self.auth.valid(&s) {
                            Ok(())
                        } else if let Some(snapshot)=&self.shell {
                            let _=reply.send(snapshot.clone());
                            Ok(())
                        } else {
                            self.guest.shell().await.map(|snapshot| {let _=reply.send(snapshot);})
                        }
                    }
                    Some(Event::Request(s,reply,req))=>self.request(s,reply,req).await,
                    None=>break,
                },
                frame=async{self.socket.as_mut().unwrap().next().await},if self.socket.is_some()=>match frame{
                    Some(Ok(Message::Text(text)))=>self.receive(&text).await,
                    Some(Ok(Message::Ping(_)|Message::Pong(_)))=>Ok(()),
                    _=>Err(anyhow::anyhow!("Guest disconnected")),
                },
                _=tick.tick()=>self.maintain().await,
            };
            if result.is_err() {
                self.socket = None;
                self.cache.clear();
                self.shell = None;
                self.calls.clear();
                self.disconnect.send_replace(());
            }
        }
    }

    async fn maintain(&mut self) -> Result<()> {
        let stale: Vec<_> = self
            .calls
            .iter()
            .filter(|(_, c)| {
                c.kind == Kind::Stream && (c.reply.is_closed() || !self.auth.valid(&c.session))
            })
            .map(|(id, _)| id.clone())
            .collect();
        for key in stale {
            self.interrupt(&key).await?
        }
        if self.socket.is_some()
            && self.last.elapsed() >= QUIET
            && self.calls.values().all(|c| c.kind == Kind::Stream)
        {
            let snapshot = self.guest.shell().await?;
            if t3_wire::working_threads(&snapshot) == 0 {
                for call in self.calls.values_mut() {
                    if let Some(items) = call.recording.take() {
                        self.cache.insert(call.key(), Value::Array(items));
                    }
                }
                self.shell = Some(snapshot);
                self.socket = None;
            } else {
                self.last = Instant::now() - Duration::from_secs(60);
            }
        }
        Ok(())
    }

    async fn write(&mut self, frame: Value) -> Result<()> {
        let Some(ws) = &mut self.socket else {
            bail!("Guest unavailable")
        };
        timeout(IO, ws.send(Message::text(frame.to_string()))).await??;
        Ok(())
    }

    async fn interrupt(&mut self, key: &str) -> Result<()> {
        self.calls.remove(key);
        if self.socket.is_some() {
            self.write(json!({"_tag":"Interrupt","requestId":key,"interruptors":[]}))
                .await?
        }
        Ok(())
    }

    async fn forward(&mut self, key: &str) -> Result<()> {
        let c = &self.calls[key];
        if !self.auth.valid(&c.session) || c.reply.is_closed() {
            self.calls.remove(key);
            return Ok(());
        }
        ensure!(policy(&c.request) == Some(c.kind), "Unsupported request");
        let req = json!({"_tag":"Request","id":key,"tag":c.request["tag"],"payload":c.request["payload"],"headers":[]});
        self.write(req).await
    }

    fn cached_response(&self, call: &Call) -> Option<Value> {
        let shell = self.shell.as_ref()?;
        let id = call.client_id();
        if call.request["tag"] == "orchestration.subscribeShell" {
            return Some(chunk(
                id,
                vec![
                    json!({"kind":"snapshot","snapshot":shell}),
                    json!({"kind":"synchronized"}),
                ],
            ));
        }
        let value = self.cache.get(&call.key())?;
        match call.kind {
            Kind::Stream => Some(chunk(id, value.as_array()?.clone())),
            Kind::Read => Some(exit_success(id, value.clone())),
            Kind::Send => None,
        }
    }

    async fn request(&mut self, s: Session, reply: Reply, mut req: Value) -> Result<()> {
        if !self.auth.valid(&s) || reply.is_closed() {
            return Ok(());
        }
        let client_id = &req["id"];
        match req["_tag"].as_str() {
            Some("Ping") => {
                reply.send(json!({"_tag":"Pong"}));
                return Ok(());
            }
            Some("Ack") => return Ok(()),
            Some("Interrupt") => {
                if let Some((key, _)) = self.calls.iter().find(|(_, c)| {
                    c.reply.queue.same_channel(&reply.queue)
                        && c.client_id() == &req["requestId"]
                        && c.kind == Kind::Stream
                }) {
                    self.interrupt(&key.clone()).await?;
                }
                return Ok(());
            }
            Some("Request") if id(client_id) => (),
            _ => {
                reply.send(exit_die(client_id, "Unsupported frame"));
                return Ok(());
            }
        }
        if self
            .calls
            .values()
            .any(|c| c.reply.queue.same_channel(&reply.queue) && c.client_id() == client_id)
            || self.calls.len() >= 256
        {
            reply.send(exit_die(client_id, "Request conflict or limit"));
            return Ok(());
        }
        let local = match req["tag"].as_str() {
            Some("peerLinks.list" | "peerLinks.names") => Some(json!({"links":[]})),
            Some("server.probe") => Some(json!({})),
            _ => None,
        };
        if let Some(value) = local {
            reply.send(exit_success(client_id, value));
            return Ok(());
        }
        let tag = req["tag"].as_str().unwrap_or_default().to_owned();
        if let Some(payload) = req.get_mut("payload").and_then(Value::as_object_mut) {
            payload.retain(|name, value| !match (tag.as_str(), name.as_str()) {
                ("subscribeServerConfig", "keybindingsOverridesOnly")
                | ("orchestration.subscribeShell", "compactShell" | "compactIds")
                | ("orchestration.subscribeThread", "acceptDeferredTurns") => value.is_boolean(),
                (
                    "orchestration.subscribeShell" | "orchestration.subscribeThread",
                    "eventLogId",
                ) => id(value),
                _ => false,
            });
        }
        let Some(kind) = policy(&req) else {
            reply.send(exit_die(&req["id"], "Unsupported managed operation"));
            return Ok(());
        };
        if tag == "orchestration.subscribeThread" {
            req["payload"]
                .as_object_mut()
                .unwrap()
                .remove("afterSequence");
        }
        let call = Call {
            session: s,
            reply,
            request: req,
            kind,
            recording: None,
        };
        self.next += 1;
        let key = self.next.to_string();
        if let Some(response) = self.cached_response(&call) {
            if call.reply.send(response) && kind == Kind::Stream {
                self.calls.insert(key, call);
            }
            return Ok(());
        }
        self.calls.insert(key.clone(), call);
        if self.socket.is_none() {
            let Ok(Ok(socket)) = timeout(IO, self.guest.connect()).await else {
                if let Some(call) = self.calls.remove(&key) {
                    call.reply
                        .send(exit_die(call.client_id(), "Guest unavailable"));
                }
                return Ok(());
            };
            self.socket = Some(socket);
            self.last = Instant::now();
            self.shell = None;
            self.cache.clear();
            for stream in self
                .calls
                .keys()
                .filter(|k| **k != key)
                .cloned()
                .collect::<Vec<_>>()
            {
                self.forward(&stream).await?;
            }
        }
        if kind == Kind::Send {
            self.last = Instant::now()
        }
        self.forward(&key).await
    }

    async fn receive(&mut self, text: &str) -> Result<()> {
        for mut msg in messages(text)? {
            let Some(key) = msg["requestId"].as_str().map(str::to_owned) else {
                continue;
            };
            let Some(c) = self.calls.get_mut(&key) else {
                continue;
            };
            msg["requestId"] = c.client_id().clone();
            let done = msg["_tag"] == "Exit";
            if done {
                if c.kind == Kind::Read && msg["exit"]["_tag"] == "Success" {
                    let value = &mut msg["exit"]["value"];
                    sanitize_config(value, &self.descriptor);
                    self.cache.insert(c.key(), value.clone());
                }
            } else {
                ensure!(
                    msg["_tag"] == "Chunk" && c.kind == Kind::Stream,
                    "Invalid guest frame"
                );
                let Some(values) = msg["values"].as_array_mut() else {
                    bail!("Invalid chunk")
                };
                for item in values.iter_mut() {
                    if c.request["tag"] == "subscribeServerConfig" && item["type"] == "snapshot" {
                        sanitize_config(&mut item["config"], &self.descriptor);
                    }
                    if c.request["tag"] == "subscribeServerLifecycle"
                        && matches!(item["type"].as_str(), Some("welcome" | "ready"))
                    {
                        item["payload"]["environment"] = self.descriptor.clone();
                    }
                    if c.request["tag"]
                        .as_str()
                        .unwrap()
                        .starts_with("orchestration.")
                        && !matches!(item["kind"].as_str(), Some("snapshot" | "synchronized"))
                    {
                        self.last = Instant::now();
                    }
                }
                if c.request["tag"] != "orchestration.subscribeShell" {
                    for item in values {
                        if item["kind"] == "snapshot"
                            || item["type"] == "snapshot"
                            || item["type"] == "welcome"
                        {
                            c.recording = Some(Vec::new());
                        }
                        if let Some(items) = &mut c.recording {
                            items.push(item.clone());
                            if serde_json::to_vec(items)?.len() > 1024 * 1024 {
                                c.recording = None;
                            }
                        }
                    }
                }
            }
            let lost = !self.auth.valid(&c.session) || !c.reply.send(msg);
            if done {
                self.calls.remove(&key);
            } else if lost {
                self.interrupt(&key).await?
            } else {
                self.write(json!({"_tag":"Ack","requestId":key})).await?
            }
        }
        Ok(())
    }
}
