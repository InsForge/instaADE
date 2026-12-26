use super::*;
use axum::{
    Json, Router,
    extract::{
        State,
        ws::{Message, WebSocketUpgrade},
    },
    http::HeaderMap,
    routing::get,
};
use futures_util::{SinkExt, StreamExt};
use serde_json::{Value, json};
use std::{
    os::unix::fs::PermissionsExt,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, AtomicUsize, Ordering::SeqCst},
    },
    time::Duration,
};
use tempfile::TempDir;
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::{TcpListener, TcpStream, UnixListener},
    sync::Notify,
    time::{advance, timeout},
};
use tokio_tungstenite::{
    MaybeTlsStream, WebSocketStream, connect_async, tungstenite::Message as Frame,
};

#[derive(Default)]
struct Fake {
    descriptor: Mutex<Option<Value>>,
    disconnect: Notify,
    burst: AtomicBool,
    public: AtomicBool,
    stale: AtomicBool,
    active: AtomicBool,
    hold: AtomicBool,
    started: Notify,
    finish: Notify,
    requests: Mutex<Vec<Value>>,
    opened: AtomicUsize,
    closed: Notify,
    probes: AtomicUsize,
    verified: AtomicUsize,
    read_only: AtomicBool,
}

const AT: &str = "2026-12-01T10:00:00Z";

fn descriptor() -> Value {
    json!({"environmentId":"e","label":"guest","platform":{"os":"linux","arch":"x64"},"serverVersion":"0.1.13","orchestrationProtocolVersion":2,"capabilities":{"repositoryIdentity":true,"accessTokenRenewal":true}})
}

fn guest_auth() -> Value {
    json!({"policy":"loopback-browser","bootstrapMethods":["one-time-token"],"sessionMethods":["bearer-access-token","dpop-access-token"],"sessionCookieName":"t3"})
}

fn server_config() -> Value {
    json!({"environment":descriptor(),"auth":guest_auth(),"cwd":"/work","keybindingsConfigPath":"/keys",
        "keybindings":[],"issues":[],"providers":[],"availableEditors":[],"settings":{},
        "observability":{"logsDirectoryPath":"/logs","localTracingEnabled":false,"otlpTracesEnabled":false,"otlpMetricsEnabled":false},
        "directEndpoints":[]})
}

fn thread() -> Value {
    json!({"createdBy":"user","creationSource":"web","id":"t","projectId":"p","title":"Test","providerInstanceId":"codex",
        "modelSelection":{"instanceId":"codex","model":"small"},"runtimeMode":"auto","interactionMode":"default",
        "branch":null,"worktreePath":null,"activeProviderThreadId":null,"forkedFrom":null,
        "lineage":{"parentThreadId":null,"relationshipToParent":null,"rootThreadId":"t"},
        "createdAt":AT,"updatedAt":AT,"archivedAt":null,"deletedAt":null,"settledAt":null,"settledOverride":null})
}

fn shell(active: bool) -> Value {
    let mut row = thread();
    row.as_object_mut().unwrap().extend(json!({"activeRunId":null,"latestRunId":null,"status":"idle","pendingRuntimeRequest":null,
        "latestVisibleMessage":null,"latestUserMessageAt":null,"hasActionableProposedPlan":false,"itemCount":0,"visibleItemCount":0}).as_object().unwrap().clone());
    if active {
        row["activeRunId"] = json!("run");
        row["status"] = json!("running");
    }
    json!({"schemaVersion":1,"snapshotSequence":7,"threads":[row],"archivedThreads":[],"projects":[]})
}

fn thread_snapshot() -> Value {
    json!({"kind":"snapshot","snapshotSequence":7,"projection":{"thread":thread(),"updatedAt":AT,
        "runs":[],"attempts":[],"nodes":[],"subagents":[],"providerSessions":[],"providerThreads":[],"providerTurns":[],
        "runtimeRequests":[],"messages":[],"plans":[],"turnItems":[],"checkpointScopes":[],"checkpoints":[],
        "contextHandoffs":[],"contextTransfers":[],"visibleTurnItems":[]}})
}

async fn socket(
    State(fake): State<Arc<Fake>>,
    h: HeaderMap,
    ws: WebSocketUpgrade,
) -> axum::response::Response {
    assert_eq!(h["authorization"], "Bearer private");
    ws.on_upgrade(move |mut socket| async move {
        fake.opened.fetch_add(1, SeqCst);
        loop {
            let frame=tokio::select!{frame=socket.next()=>frame,_=fake.disconnect.notified()=>break};
            let Some(Ok(Message::Text(text)))=frame else{break};
            let req: Value = serde_json::from_str(&text).unwrap();
            if req["_tag"] != "Request" {
                continue;
            }
            fake.requests.lock().unwrap().push(req.clone());
            if fake.hold.load(SeqCst) && req["tag"] == "orchestration.dispatchCommand" {
                fake.started.notify_one();
                fake.finish.notified().await;
            }
            let id=&req["id"];
            let response=match req["tag"].as_str().unwrap(){
                "orchestration.subscribeShell"=>t3_wire::chunk(id,vec![json!({"kind":"snapshot","snapshot":shell(false)}),json!({"kind":"synchronized"})]),
                "orchestration.subscribeThread"=>{
                    assert!(req["payload"].get("afterSequence").is_none());
                    t3_wire::chunk(id,vec![thread_snapshot(),json!({"kind":"synchronized"})])
                }
                "subscribeServerConfig"=>t3_wire::chunk(id,vec![json!({"version":1,"type":"snapshot","config":server_config()})]),
                "subscribeServerLifecycle"=>t3_wire::chunk(id,vec![
                    json!({"version":1,"sequence":1,"type":"welcome","payload":{"environment":descriptor(),"cwd":"/work","projectName":"work"}}),
                    json!({"version":1,"sequence":2,"type":"ready","payload":{"environment":descriptor(),"at":AT}})]),
                "server.getConfig"=>t3_wire::exit_success(id,server_config()),
                "orchestration.dispatchCommand"=>t3_wire::exit_success(id,json!({"sequence":8})),
                tag=>panic!("Unexpected guest request {tag}"),
            };
            let response = if fake.burst.swap(false, SeqCst) {
                Value::Array(vec![response; 100])
            } else {
                response
            };
            if socket
                .send(Message::Text(response.to_string().into()))
                .await
                .is_err()
            {
                break;
            }
        }
        fake.closed.notify_one();
    })
}

struct Fixture {
    dir: TempDir,
    fake: Arc<Fake>,
    auth: auth::Auth,
}

fn config() -> Config {
    serde_json::from_value(json!({"schemaVersion":1,"accountId":"a","orgId":"o","credentialRef":"guest","server":{"machineId":"m","environmentId":"e","loopbackPort":8888,"allowedOrigins":["https://example.org","t3code://app"]}})).unwrap()
}

impl Fixture {
    async fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        fs::set_permissions(dir.path(), fs::Permissions::from_mode(0o700)).unwrap();
        let path = dir.path().join("tunnel");
        let listener = UnixListener::bind(&path).unwrap();
        let fake = Arc::new(Fake::default());
        let verifier = dir.path().join("verifier");
        let checks = UnixListener::bind(&verifier).unwrap();
        let state = fake.clone();
        tokio::spawn(async move {
            while let Ok((mut stream, _)) = checks.accept().await {
                let mut bytes = Vec::new();
                stream.read_to_end(&mut bytes).await.unwrap();
                let mut request: Value = serde_json::from_slice(&bytes).unwrap();
                let nonce = request.as_object_mut().unwrap().remove("nonce").unwrap();
                let scoped = request
                    == json!({"accountId":"a","orgId":"o","machineId":"m","environmentId":"e","port":3773});
                let nonce = if state.stale.load(SeqCst) {
                    json!("old")
                } else {
                    nonce
                };
                let reply = json!({"nonce":nonce,"private":scoped && !state.public.load(SeqCst)});
                stream
                    .write_all(reply.to_string().as_bytes())
                    .await
                    .unwrap();
            }
        });
        let router = Router::new()
            .route(
                "/.well-known/t3/environment",
                get(|State(fake): State<Arc<Fake>>| async move {
                    Json(fake.descriptor.lock().unwrap().clone().unwrap_or_else(descriptor))
                }),
            )
            .route(
                "/api/auth/session",
                get(|State(fake): State<Arc<Fake>>, h: HeaderMap| async move {
                    assert_eq!(h["authorization"], "Bearer private");
                    fake.verified.fetch_add(1, SeqCst);
                    let grants=if fake.read_only.load(SeqCst){json!(["orchestration:read"])}else{json!(["orchestration:read","orchestration:operate"])};
                    Json(json!({"authenticated":true,"auth":guest_auth(),"sessionMethod":"bearer-access-token","scopes":grants,"permissions":grants}))
                }),
            )
            .route(
                "/api/orchestration/shell",
                get(|State(fake): State<Arc<Fake>>, h: HeaderMap| async move {
                    assert_eq!(h["authorization"], "Bearer private");
                    fake.probes.fetch_add(1, SeqCst);
                    assert_eq!(h["x-t3-orchestration-protocol"],"2");
                    Json(shell(fake.active.load(SeqCst)))
                }),
            )
            .route("/ws", get(socket))
            .with_state(fake.clone());
        tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });
        let credential = dir.path().join("guest");
        fs::write(&credential,json!({"accountId":"a","orgId":"o","machineId":"m","environmentId":"e","socket":path,"verificationSocket":verifier,"version":"0.1.13","port":3773,"metadata":{},"bearer":"private"}).to_string()).unwrap();
        fs::set_permissions(credential, fs::Permissions::from_mode(0o600)).unwrap();
        let auth = auth::Auth::open(dir.path(), &config()).unwrap();
        Self { dir, fake, auth }
    }

    async fn serve(&self) -> Client {
        let c = config();
        c.validate().unwrap();
        let guest = server::Guest::load(&c, self.dir.path()).unwrap();
        let auth = auth::Auth::open(self.dir.path(), &c).unwrap();
        let app = server::app(c, auth, guest).await.unwrap();
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let task = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        Client {
            base: format!("http://{addr}"),
            http: reqwest::Client::builder().no_proxy().build().unwrap(),
            task,
        }
    }
}

type Ws = WebSocketStream<MaybeTlsStream<TcpStream>>;
struct Client {
    base: String,
    http: reqwest::Client,
    task: tokio::task::JoinHandle<()>,
}
impl Client {
    async fn redeem(&self, code: &str, origin: &str) -> reqwest::Response {
        self.http
            .post(format!("{}/oauth/token", self.base))
            .header("origin", origin)
            .form(&[
                ("subject_token", code),
                (
                    "grant_type",
                    "urn:ietf:params:oauth:grant-type:token-exchange",
                ),
                (
                    "subject_token_type",
                    "urn:t3:params:oauth:token-type:environment-bootstrap",
                ),
                (
                    "requested_token_type",
                    "urn:ietf:params:oauth:token-type:access_token",
                ),
            ])
            .send()
            .await
            .unwrap()
    }
    async fn pair(&self, f: &Fixture, device: &str) -> String {
        let code = f.auth.pair(device).unwrap();
        assert_eq!(
            self.redeem(&code, "https://other.example").await.status(),
            403
        );
        let token = self
            .redeem(&code, "https://example.org")
            .await
            .json::<Value>()
            .await
            .unwrap();
        assert_eq!(
            self.redeem(&code, "https://example.org").await.status(),
            401
        );
        token["access_token"].as_str().unwrap().to_owned()
    }
    async fn ticket(&self, token: &str) -> reqwest::Response {
        self.http
            .post(format!("{}/api/auth/websocket-ticket/rpc", self.base))
            .bearer_auth(token)
            .send()
            .await
            .unwrap()
    }
    async fn open(&self, token: &str) -> Ws {
        let ticket = self.ticket(token).await.json::<Value>().await.unwrap();
        let url = format!(
            "{}/ws?orchestrationProtocol=2&wsTicket={}",
            self.base.replace("http:", "ws:"),
            ticket["ticket"].as_str().unwrap()
        );
        assert!(
            connect_async(url.replace("Protocol=2", "Protocol=3"))
                .await
                .is_err()
        );
        let ws = connect_async(&url).await.unwrap().0;
        assert!(connect_async(url).await.is_err());
        ws
    }
}

fn req(id: &str, tag: &str, payload: Value) -> Value {
    json!({"_tag":"Request","id":id,"tag":tag,"payload":payload,"headers":[]})
}

async fn send(ws: &mut Ws, value: Value) {
    ws.send(Frame::text(value.to_string())).await.unwrap();
}

async fn read(ws: &mut Ws) -> Value {
    let frame = timeout(Duration::from_secs(3), ws.next())
        .await
        .unwrap()
        .unwrap()
        .unwrap();
    serde_json::from_str(&frame.into_text().unwrap()).unwrap()
}

fn message() -> Value {
    req(
        "send",
        "orchestration.dispatchCommand",
        json!({"type":"message.dispatch","threadId":"t","commandId":"c","messageId":"m","text":"Hello","attachments":[],"createdBy":"user","creationSource":"mobile","dispatchMode":{"type":"start_immediately"},"deliveryIntent":"auto","modelSelection":{"instanceId":"codex","model":"small","options":[{"id":"effort","value":"low"}]}}),
    )
}

#[tokio::test]
async fn devices_survive_restart_and_revoke_independently() {
    let f = Fixture::new().await;
    let first = f.serve().await;
    let a = first.pair(&f, "laptop").await;
    let b = first.pair(&f, "phone").await;
    drop(first.open(&a).await);
    drop(first.open(&b).await);
    first.task.abort();
    let client = f.serve().await;
    let mut laptop = client.open(&a).await;
    let mut phone = client.open(&b).await;
    f.auth.revoke("laptop").unwrap();
    assert_eq!(client.ticket(&a).await.status(), 401);
    assert!(matches!(
        timeout(Duration::from_millis(400), laptop.next())
            .await
            .unwrap(),
        None | Some(Err(_) | Ok(Frame::Close(_)))
    ));
    send(&mut phone, message()).await;
    assert_eq!(read(&mut phone).await["exit"]["value"]["sequence"], 8);
    assert_eq!(f.fake.requests.lock().unwrap().len(), 1);
    rusqlite::Connection::open(f.dir.path().join("devices.sqlite"))
        .unwrap()
        .execute("UPDATE sessions SET expires=0", [])
        .unwrap();
    assert_eq!(client.ticket(&b).await.status(), 401);
}

#[tokio::test]
async fn only_reviewed_requests_reach_the_guest() {
    let f = Fixture::new().await;
    let client = f.serve().await;
    let mut ws = client.open(&client.pair(&f, "phone").await).await;
    send(&mut ws, req("1", "orchestration.subscribeShell", json!({}))).await;
    assert_eq!(read(&mut ws).await["_tag"], "Chunk");
    let mut batch = vec![];
    for tag in [
        "server.updateSettings",
        "provider.install",
        "provider.auth",
        "server.update",
        "agentSessions.import",
        "handoff.start",
        "workflow.run",
        "workspace.update",
        "peerLinks.dispatch",
        "mcp.call",
        "unknown",
    ] {
        batch.push(req(tag, tag, json!({})));
    }
    for (field, value) in [
        ("senderThreadId", json!("s")),
        ("linkedSender", json!({})),
        ("scheduledTaskId", json!("task")),
        ("text", json!(" /LOGOUT ")),
        ("text", json!("/compact")),
        ("createdBy", json!("system")),
        ("creationSource", json!("mcp")),
        (
            "dispatchMode",
            json!({"type":"restart_active","targetRunId":"r"}),
        ),
        (
            "dispatchMode",
            json!({"type":"start_immediately","workspaceStrategy":{}}),
        ),
        ("attachments", json!([{}])),
        (
            "modelSelection",
            json!({"instanceId":"codex","model":"small","environmentId":"other"}),
        ),
    ] {
        let mut bad = message();
        bad["payload"][field] = value;
        batch.push(bad);
    }
    let mut routed = message();
    routed["payload"]["environmentId"] = json!("other");
    batch.push(routed);
    batch.push(req(
        "bad",
        "orchestration.dispatchCommand",
        json!({"type":"settings.update"}),
    ));
    let mut envelope = message();
    envelope["environmentId"] = json!("other");
    batch.push(envelope);
    let denied = batch.len();
    batch.push(req("list", "peerLinks.list", json!({})));
    send(&mut ws, Value::Array(batch)).await;
    for _ in 0..denied {
        assert_eq!(read(&mut ws).await["exit"]["_tag"], "Failure")
    }
    assert_eq!(read(&mut ws).await["exit"]["value"], json!({"links":[]}));
    send(&mut ws, message()).await;
    assert_eq!(read(&mut ws).await["requestId"], "send");
    let calls = f.fake.requests.lock().unwrap();
    assert_eq!(calls.len(), 2);
    assert_eq!(calls[1]["payload"], message()["payload"]);
}

async fn expect_restart(ws: &mut Ws) {
    timeout(Duration::from_secs(2), async {
        loop {
            match ws.next().await.unwrap().unwrap() {
                Frame::Text(_) => continue,
                Frame::Close(Some(frame)) => break assert_eq!(u16::from(frame.code), 1012),
                frame => panic!("Unexpected frame {frame:?}"),
            }
        }
    })
    .await
    .unwrap();
}

#[tokio::test]
async fn reconnect_after_empty_release_verifies_and_restores_uncached_streams() {
    let f = Fixture::new().await;
    let client = f.serve().await;
    let token = client.pair(&f, "phone").await;
    let mut phone = client.open(&token).await;
    let config = req("1", "subscribeServerConfig", json!({}));
    send(&mut phone, config.clone()).await;
    let original = read(&mut phone).await;
    phone.close(None).await.unwrap();
    drop(phone);
    tokio::time::pause();
    advance(Duration::from_secs(91)).await;
    tokio::time::resume();
    timeout(Duration::from_secs(2), f.fake.closed.notified())
        .await
        .unwrap();
    let mut phone = client.open(&token).await;
    let verified = f.fake.verified.load(SeqCst);
    send(&mut phone, config).await;
    assert_eq!(read(&mut phone).await, original);
    assert_eq!(f.fake.verified.load(SeqCst), verified + 1);
    assert_eq!(f.fake.opened.load(SeqCst), 2);
}

#[tokio::test]
async fn failed_idle_verification_disconnects_every_device_and_blocks_dispatch() {
    let f = Fixture::new().await;
    let client = f.serve().await;
    let token = client.pair(&f, "phone").await;
    let mut phone = client.open(&token).await;
    let mut desktop = client.open(&client.pair(&f, "desktop").await).await;
    send(&mut phone, req("1", "server.getConfig", json!({}))).await;
    assert_eq!(read(&mut phone).await["exit"]["_tag"], "Success");
    f.fake.public.store(true, SeqCst);
    tokio::time::pause();
    advance(Duration::from_secs(91)).await;
    tokio::time::resume();
    expect_restart(&mut phone).await;
    expect_restart(&mut desktop).await;
    timeout(Duration::from_secs(2), f.fake.closed.notified())
        .await
        .unwrap();
    let mut phone = client.open(&token).await;
    send(&mut phone, message()).await;
    assert_eq!(read(&mut phone).await["exit"]["_tag"], "Failure");
    assert_eq!(f.fake.requests.lock().unwrap().len(), 1);
}

#[tokio::test]
async fn queue_overflow_restarts_only_the_affected_socket() {
    let f = Fixture::new().await;
    let client = f.serve().await;
    let token = client.pair(&f, "phone").await;
    let mut desktop = client.open(&client.pair(&f, "desktop").await).await;
    send(&mut desktop, req("1", "subscribeServerConfig", json!({}))).await;
    assert_eq!(read(&mut desktop).await["_tag"], "Chunk");
    f.fake.burst.store(true, SeqCst);
    for request in [
        req("2", "orchestration.subscribeShell", json!({})),
        Value::Array(vec![json!({"_tag":"Ping"}); 100]),
        Value::Array(vec![json!({"_tag":"Ping"}); 129]),
    ] {
        let mut phone = client.open(&token).await;
        send(&mut phone, request).await;
        expect_restart(&mut phone).await;
        send(&mut desktop, message()).await;
        assert_eq!(
            read(&mut desktop).await["exit"]["value"],
            json!({"sequence":8})
        );
    }
    assert_eq!(f.fake.opened.load(SeqCst), 1);
}

#[tokio::test]
async fn release_with_phone_subscribed_and_reconnect_on_action() {
    let f = Fixture::new().await;
    let client = f.serve().await;
    let token = client.pair(&f, "phone").await;
    let mut phone = client.open(&token).await;
    send(
        &mut phone,
        req("1", "orchestration.subscribeShell", json!({})),
    )
    .await;
    assert_eq!(read(&mut phone).await["_tag"], "Chunk");
    tokio::time::pause();
    advance(Duration::from_secs(89)).await;
    tokio::time::resume();
    send(&mut phone, json!({"_tag":"Ping"})).await;
    assert_eq!(read(&mut phone).await["_tag"], "Pong");
    assert_eq!(f.fake.probes.load(SeqCst), 0);
    tokio::time::pause();
    advance(Duration::from_secs(1)).await;
    tokio::time::resume();
    timeout(Duration::from_secs(2), f.fake.closed.notified())
        .await
        .unwrap();
    let shell = client
        .http
        .get(format!("{}/api/orchestration/shell", client.base))
        .bearer_auth(token)
        .send()
        .await
        .unwrap()
        .json::<Value>()
        .await
        .unwrap();
    assert_eq!(shell["snapshotSequence"], 7);
    assert_eq!(f.fake.probes.load(SeqCst), 1);
    assert_eq!(f.fake.opened.load(SeqCst), 1);
    send(
        &mut phone,
        req("denied", "server.updateSettings", json!({})),
    )
    .await;
    assert_eq!(read(&mut phone).await["exit"]["_tag"], "Failure");
    assert_eq!(f.fake.opened.load(SeqCst), 1);
    f.fake.public.store(true, SeqCst);
    let verified = f.fake.verified.load(SeqCst);
    send(&mut phone, message()).await;
    assert_eq!(read(&mut phone).await["exit"]["_tag"], "Failure");
    assert_eq!(f.fake.verified.load(SeqCst), verified);
    assert_eq!(f.fake.opened.load(SeqCst), 1);
    f.fake.public.store(false, SeqCst);
    f.fake.read_only.store(true, SeqCst);
    send(&mut phone, message()).await;
    assert_eq!(read(&mut phone).await["exit"]["_tag"], "Failure");
    assert_eq!(f.fake.opened.load(SeqCst), 1);
    f.fake.read_only.store(false, SeqCst);
    send(&mut phone, message()).await;
    assert_eq!(read(&mut phone).await["requestId"], "1");
    assert_eq!(read(&mut phone).await["requestId"], "send");
    assert_eq!(f.fake.opened.load(SeqCst), 2);
}

#[tokio::test]
async fn refuses_public_or_unverifiable_guest_at_startup() {
    let f = Fixture::new().await;
    for (public, stale) in [(true, false), (false, true), (false, false)] {
        f.fake.public.store(public, SeqCst);
        f.fake.stale.store(stale, SeqCst);
        if !public && !stale {
            fs::remove_file(f.dir.path().join("verifier")).unwrap();
        }
        let guest = server::Guest::load(&config(), f.dir.path()).unwrap();
        let auth = auth::Auth::open(f.dir.path(), &config()).unwrap();
        assert!(server::app(config(), auth, guest).await.is_err());
    }
    assert_eq!(f.fake.verified.load(SeqCst), 0);
}

#[tokio::test]
async fn refuses_foreign_or_unprepared_guest_before_authentication() {
    let f = Fixture::new().await;
    let mut c = config();
    c.server.environment_id = "other".into();
    assert!(auth::Auth::open(f.dir.path(), &c).is_err());
    let path = f.dir.path().join("guest");
    let original: Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
    for (field, value) in [
        ("machineId", json!("different")),
        ("version", json!("future")),
        ("port", json!(3774)),
        ("metadata", json!({"instabox-role":"orb"})),
        ("socket", json!("https://example.org")),
    ] {
        let mut bad = original.clone();
        bad[field] = value;
        fs::write(&path, bad.to_string()).unwrap();
        assert!(server::Guest::load(&config(), f.dir.path()).is_err());
    }
    fs::write(&path, original.to_string()).unwrap();
    for (field, value) in [
        ("environmentId", json!("foreign")),
        ("serverVersion", json!("0.1.19")),
        ("orchestrationProtocolVersion", json!(3)),
        ("serverVersion", Value::Null),
        ("orchestrationProtocolVersion", Value::Null),
    ] {
        let mut bad = descriptor();
        if value.is_null() {
            bad.as_object_mut().unwrap().remove(field);
        } else {
            bad[field] = value;
        }
        *f.fake.descriptor.lock().unwrap() = Some(bad);
        let guest = server::Guest::load(&config(), f.dir.path()).unwrap();
        let auth = auth::Auth::open(f.dir.path(), &config()).unwrap();
        assert!(server::app(config(), auth, guest).await.is_err());
    }
    assert_eq!(f.fake.verified.load(SeqCst), 0);
}

#[tokio::test]
async fn pending_send_and_active_agent_hold_one_shared_connection() {
    let f = Fixture::new().await;
    let client = f.serve().await;
    let mut phone = client.open(&client.pair(&f, "phone").await).await;
    let mut desktop = client.open(&client.pair(&f, "desktop").await).await;
    f.fake.hold.store(true, SeqCst);
    send(
        &mut phone,
        req("send", "orchestration.subscribeShell", json!({})),
    )
    .await;
    assert_eq!(read(&mut phone).await["_tag"], "Chunk");
    send(&mut desktop, message()).await;
    timeout(Duration::from_secs(2), f.fake.started.notified())
        .await
        .unwrap();
    tokio::time::pause();
    advance(Duration::from_secs(91)).await;
    tokio::time::resume();
    send(&mut phone, json!({"_tag":"Ping"})).await;
    assert_eq!(read(&mut phone).await["_tag"], "Pong");
    assert_eq!(f.fake.probes.load(SeqCst), 0);
    f.fake.active.store(true, SeqCst);
    f.fake.finish.notify_one();
    assert_eq!(read(&mut desktop).await["exit"]["value"]["sequence"], 8);
    tokio::time::pause();
    advance(Duration::from_secs(2)).await;
    tokio::time::resume();
    timeout(Duration::from_secs(2), async {
        while f.fake.probes.load(SeqCst) == 0 {
            tokio::task::yield_now().await
        }
    })
    .await
    .unwrap();
    send(&mut phone, req("read", "server.getConfig", json!({}))).await;
    assert_eq!(read(&mut phone).await["exit"]["value"]["cwd"], "/work");
    assert_eq!(f.fake.opened.load(SeqCst), 1);
    f.fake.active.store(false, SeqCst);
    tokio::time::pause();
    advance(Duration::from_secs(31)).await;
    tokio::time::resume();
    timeout(Duration::from_secs(2), f.fake.closed.notified())
        .await
        .unwrap();
}

#[tokio::test]
async fn desktop_pairing_streams_replay_and_reconnect_after_guest_loss() {
    let f = Fixture::new().await;
    let client = f.serve().await;
    let origin = "t3code://app";
    for (from, status) in [
        (origin, 204),
        ("https://example.org", 204),
        ("t3code://other", 403),
    ] {
        let preflight = client
            .http
            .request(
                reqwest::Method::OPTIONS,
                format!("{}/api/auth/websocket-ticket/rpc", client.base),
            )
            .header("origin", from)
            .header("access-control-request-method", "POST")
            .header(
                "access-control-request-headers",
                "authorization,dpop,x-t3-orchestration-protocol",
            )
            .send()
            .await
            .unwrap();
        assert_eq!(preflight.status(), status);
        if status == 204 {
            assert_eq!(preflight.headers()["access-control-allow-origin"], from);
            let allowed = preflight.headers()["access-control-allow-headers"]
                .to_str()
                .unwrap();
            for header in ["authorization", "dpop", "x-t3-orchestration-protocol"] {
                assert!(allowed.split(", ").any(|name| name == header));
            }
        } else {
            assert!(
                !preflight
                    .headers()
                    .contains_key("access-control-allow-origin")
            );
        }
    }
    let environment = client
        .http
        .get(format!("{}/.well-known/t3/environment", client.base))
        .header("origin", origin)
        .send()
        .await
        .unwrap();
    assert_eq!(environment.headers()["access-control-allow-origin"], origin);
    let environment = environment.json::<Value>().await.unwrap();
    let mut expected = descriptor();
    expected["capabilities"] = json!({"repositoryIdentity":false,"connectionProbe":true});
    assert_eq!(environment, expected);
    let code = f.auth.pair("desktop").unwrap();
    let access = client
        .redeem(&code, origin)
        .await
        .json::<Value>()
        .await
        .unwrap();
    assert_eq!(access["token_type"], "Bearer");
    assert_eq!(access["scope"], "orchestration:read orchestration:operate");
    let token = access["access_token"].as_str().unwrap();
    let session = client
        .http
        .get(format!("{}/api/auth/session", client.base))
        .header("origin", origin)
        .header("authorization", format!("DPoP {token}"))
        .send()
        .await
        .unwrap()
        .json::<Value>()
        .await
        .unwrap();
    assert_eq!(
        session["auth"],
        json!({"policy":"remote-reachable","bootstrapMethods":["one-time-token"],"sessionMethods":["bearer-access-token"],"sessionCookieName":"t3-managed","serverUpdateScope":"environment:maintain"})
    );
    assert_eq!(session["authenticated"], true);
    assert_eq!(
        session["permissions"],
        json!(["orchestration:read", "orchestration:operate"])
    );
    let mut ws = client.open(token).await;
    let mut subscriptions = [
        req("1", "subscribeServerLifecycle", json!({})),
        req(
            "2",
            "subscribeServerConfig",
            json!({"environmentThemes":true,"usageLimitSources":true,"usageLimitsCommand":true,"workspaceSnapshotsOnDemand":true,"providerCatalogsOnDemand":true,"providerCatalogDigests":true,"providerStatusDeltas":true}),
        ),
        req(
            "3",
            "orchestration.subscribeShell",
            json!({"requestCompletionMarker":true,"omitIdleSubagents":false}),
        ),
        req(
            "4",
            "orchestration.subscribeThread",
            json!({"threadId":"t","requestCompletionMarker":true,"acceptBoundedSnapshot":true,"acceptDeferredWork":true,"acceptCompactTurnItems":true,"acceptCompactIds":true,"acceptDedupedBodies":true}),
        ),
    ];
    let mut streams = Vec::new();
    for request in &subscriptions {
        send(&mut ws, request.clone()).await;
        streams.push(read(&mut ws).await["values"].clone());
    }
    assert_eq!(streams[0][0]["type"], "welcome");
    assert_eq!(streams[0][1]["type"], "ready");
    assert_eq!(streams[0][1]["payload"]["environment"], environment);
    assert_eq!(streams[1][0]["config"]["auth"], session["auth"]);
    assert!(streams[1][0]["config"].get("directEndpoints").is_none());
    assert_eq!(streams[2][0]["snapshot"], shell(false));
    assert_eq!(streams[3][0], thread_snapshot());
    tokio::time::pause();
    advance(Duration::from_secs(91)).await;
    tokio::time::resume();
    timeout(Duration::from_secs(2), f.fake.closed.notified())
        .await
        .unwrap();
    drop(ws);
    subscriptions[1]["payload"]["keybindingsOverridesOnly"] = json!(true);
    subscriptions[2]["payload"]["compactShell"] = json!(true);
    subscriptions[2]["payload"]["compactIds"] = json!(true);
    subscriptions[2]["payload"]["eventLogId"] = json!("log");
    subscriptions[3]["payload"]["eventLogId"] = json!("log");
    subscriptions[3]["payload"]["acceptDeferredTurns"] = json!(true);
    subscriptions[2]["payload"]["afterSequence"] = json!(7);
    subscriptions[3]["payload"]["afterSequence"] = json!(7);
    let mut resumed = client.open(token).await;
    for (request, stream) in subscriptions.iter().zip(&streams) {
        send(&mut resumed, request.clone()).await;
        assert_eq!(read(&mut resumed).await["values"], *stream);
    }
    assert_eq!(f.fake.opened.load(SeqCst), 1);
    send(&mut resumed, message()).await;
    let mut restored = Vec::new();
    for _ in 0..4 {
        restored.push(
            read(&mut resumed).await["requestId"]
                .as_str()
                .unwrap()
                .to_owned(),
        );
    }
    restored.sort();
    assert_eq!(restored, ["1", "2", "3", "4"]);
    assert_eq!(
        read(&mut resumed).await["exit"]["value"],
        json!({"sequence":8})
    );
    f.fake.disconnect.notify_one();
    assert!(
        matches!(timeout(Duration::from_secs(2),resumed.next()).await.unwrap(),Some(Ok(Frame::Close(Some(frame)))) if u16::from(frame.code)==1012)
    );
    let mut connected = client.open(token).await;
    send(&mut connected, subscriptions[0].clone()).await;
    assert_eq!(read(&mut connected).await["values"], streams[0]);
    assert_eq!(f.fake.opened.load(SeqCst), 3);
    assert_eq!(f.fake.requests.lock().unwrap().len(), 10);
}
