use crate::{
    Config,
    auth::{Auth, LIFETIME, Session},
    private_dir, rpc,
};
use anyhow::{Context, Result, ensure};
use axum::{
    Form, Json, Router,
    extract::{
        Query, State,
        ws::{Message, WebSocket, WebSocketUpgrade},
    },
    http::{HeaderMap, StatusCode},
    response::{IntoResponse, Response},
    routing::{get, post},
};
use chrono::{DateTime, Utc};
use futures_util::StreamExt;
use serde::Deserialize;
use serde_json::{Value, json};
use std::{
    collections::HashMap,
    fs,
    os::unix::fs::{FileTypeExt, MetadataExt},
    path::{Path, PathBuf},
    sync::Arc,
    time::Duration,
};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::UnixStream,
    sync::{mpsc, oneshot, watch},
    time::timeout,
};
use tokio_tungstenite::{WebSocketStream, client_async, tungstenite::client::IntoClientRequest};

#[derive(Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
struct Prepared {
    account_id: String,
    org_id: String,
    machine_id: String,
    environment_id: String,
    socket: PathBuf,
    verification_socket: PathBuf,
    version: String,
    port: u16,
    metadata: HashMap<String, String>,
    bearer: String,
}

pub type Socket = WebSocketStream<UnixStream>;
pub struct Guest {
    binding: Prepared,
    tunnel: fs::Metadata,
    http: reqwest::Client,
}

impl Guest {
    pub fn load(config: &Config, dir: &Path) -> Result<Self> {
        ensure!(
            dir.is_absolute(),
            "Expected an absolute credential directory"
        );
        let path = dir.join(&config.credential_ref);
        let meta = fs::symlink_metadata(&path)?;
        ensure!(
            meta.is_file() && meta.mode() & 0o077 == 0,
            "Expected a private credential"
        );
        let p: Prepared = serde_json::from_slice(&fs::read(path)?)
            .map_err(|_| anyhow::anyhow!("Invalid prepared guest credential"))?;
        ensure!(
            config.scope() == [&p.account_id, &p.org_id, &p.machine_id, &p.environment_id]
                && !p.metadata.contains_key("instabox-role"),
            "Guest outside scope"
        );
        ensure!(
            p.version == "0.1.13" && p.port == 3773 && !p.bearer.trim().is_empty(),
            "Unsupported guest"
        );
        private_dir(p.socket.parent().context("Missing tunnel directory")?)?;
        let http = reqwest::Client::builder()
            .unix_socket(p.socket.clone())
            .no_proxy()
            .redirect(reqwest::redirect::Policy::none())
            .pool_max_idle_per_host(0)
            .timeout(Duration::from_secs(5))
            .build()?;
        let tunnel = fs::symlink_metadata(&p.socket)?;
        ensure!(
            tunnel.file_type().is_socket() && tunnel.uid() == fs::metadata("/proc/self")?.uid(),
            "Untrusted tunnel"
        );
        Ok(Self {
            binding: p,
            http,
            tunnel,
        })
    }

    async fn get(&self, path: &str, auth: bool) -> Result<Value> {
        let m = fs::symlink_metadata(&self.binding.socket)?;
        ensure!(
            m.file_type().is_socket()
                && m.dev() == self.tunnel.dev()
                && m.ino() == self.tunnel.ino(),
            "Untrusted tunnel"
        );
        let mut req = self.http.get(format!("http://localhost{path}"));
        if auth {
            req = req
                .bearer_auth(&self.binding.bearer)
                .header("x-t3-orchestration-protocol", "2")
        }
        let response = req.send().await?;
        ensure!(response.status().is_success(), "Guest request refused");
        Ok(response.json().await?)
    }

    async fn verify_privacy(&self) -> Result<()> {
        let p = &self.binding;
        let path = &p.verification_socket;
        private_dir(path.parent().context("Missing verifier directory")?)?;
        let meta = fs::symlink_metadata(path)?;
        let uid = fs::metadata("/proc/self")?.uid();
        ensure!(
            meta.file_type().is_socket()
                && meta.uid() == uid
                && (meta.dev(), meta.ino()) != (self.tunnel.dev(), self.tunnel.ino()),
            "Untrusted verifier"
        );
        let mut stream = UnixStream::connect(path).await?;
        ensure!(stream.peer_cred()?.uid() == uid, "Untrusted verifier");
        let nonce = crate::auth::token();
        let request = json!({
            "accountId":p.account_id, "orgId":p.org_id, "machineId":p.machine_id,
            "environmentId":p.environment_id, "port":p.port, "nonce":nonce
        });
        stream.write_all(request.to_string().as_bytes()).await?;
        stream.shutdown().await?;
        let mut reply = Vec::new();
        stream.take(4097).read_to_end(&mut reply).await?;
        #[derive(Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Verdict {
            nonce: String,
            private: bool,
        }
        ensure!(reply.len() <= 4096, "Invalid verifier response");
        let verdict: Verdict = serde_json::from_slice(&reply)?;
        ensure!(
            verdict.nonce == nonce && verdict.private,
            "Guest privacy unverified"
        );
        Ok(())
    }

    async fn verify(&self) -> Result<Value> {
        timeout(Duration::from_secs(5), self.verify_privacy()).await??;
        let descriptor = self.get("/.well-known/t3/environment", false).await?;
        ensure!(
            descriptor["environmentId"] == self.binding.environment_id
                && descriptor["serverVersion"] == self.binding.version
                && descriptor["orchestrationProtocolVersion"] == 2
                && descriptor["label"]
                    .as_str()
                    .is_some_and(|s| !s.trim().is_empty())
                && matches!(
                    descriptor["platform"]["os"].as_str(),
                    Some("linux" | "darwin" | "windows" | "unknown")
                )
                && matches!(
                    descriptor["platform"]["arch"].as_str(),
                    Some("arm64" | "x64" | "other")
                )
                && descriptor["capabilities"].is_object(),
            "Unexpected environment"
        );
        let session = self.get("/api/auth/session", true).await?;
        let grants = session.get("permissions").unwrap_or(&session["scopes"]);
        ensure!(
            session["authenticated"] == true
                && session["sessionMethod"] == "bearer-access-token"
                && grants.as_array().is_some_and(|values| SCOPES
                    .iter()
                    .all(|scope| values.iter().any(|v| v == scope))),
            "Guest session refused"
        );
        Ok(
            json!({"environmentId":self.binding.environment_id,"label":descriptor["label"],
            "serverVersion":self.binding.version,"orchestrationProtocolVersion":2,
            "platform":{"os":descriptor["platform"]["os"],"arch":descriptor["platform"]["arch"]},
            "capabilities":{"repositoryIdentity":false,"connectionProbe":true}}),
        )
    }

    pub async fn shell(&self) -> Result<Value> {
        self.verify().await?;
        let shell = self.get("/api/orchestration/shell", true).await?;
        ensure!(
            shell["snapshotSequence"].is_u64()
                && shell["schemaVersion"].as_u64().is_some_and(|v| v > 0)
                && shell["archivedThreads"].is_array()
                && shell["projects"].is_array()
                && shell["threads"]
                    .as_array()
                    .is_some_and(|rows| rows.iter().all(|row| row["id"].is_string())),
            "Missing guest activity"
        );
        Ok(shell)
    }

    pub async fn connect(&self) -> Result<Socket> {
        self.verify().await?;
        let stream = UnixStream::connect(&self.binding.socket).await?;
        ensure!(
            stream.peer_cred()?.uid() == fs::metadata("/proc/self")?.uid(),
            "Untrusted tunnel"
        );
        let mut req = "ws://localhost/ws?orchestrationProtocol=2".into_client_request()?;
        req.headers_mut().insert(
            "authorization",
            format!("Bearer {}", self.binding.bearer).parse()?,
        );
        Ok(client_async(req, stream).await?.0)
    }
}

const SCOPES: [&str; 2] = ["orchestration:read", "orchestration:operate"];

pub fn auth_descriptor() -> Value {
    json!({"policy":"remote-reachable","bootstrapMethods":["one-time-token"],"sessionMethods":["bearer-access-token"],"sessionCookieName":"t3-managed","serverUpdateScope":"environment:maintain"})
}

struct Service {
    auth: Arc<Auth>,
    descriptor: Value,
    revocations: watch::Receiver<()>,
    disconnected: watch::Receiver<()>,
    tx: mpsc::Sender<rpc::Event>,
}

type App = State<Arc<Service>>;
type Denied = StatusCode;
const DENIED: Denied = StatusCode::UNAUTHORIZED;

pub async fn app(config: Config, auth: Auth, guest: Guest) -> Result<Router> {
    let descriptor = guest.verify().await?;
    let revocations = auth.revocations()?;
    let auth = Arc::new(auth);
    let (disconnect, disconnected) = watch::channel(());
    let tx = rpc::start(guest, auth.clone(), descriptor.clone(), disconnect);
    let origins = config.server.allowed_origins;
    let router = Router::new()
        .route(
            "/.well-known/t3/environment",
            get(|State(s): App| async move { Json(s.descriptor.clone()) }),
        )
        .route("/oauth/token", post(redeem))
        .route("/api/auth/session", get(session))
        .route("/api/auth/websocket-ticket", post(ticket))
        .route("/api/auth/websocket-ticket/rpc", post(ticket))
        .route("/api/orchestration/shell", get(shell))
        .route("/ws", get(upgrade))
        .layer(axum::middleware::from_fn(
            move |req: axum::extract::Request, next: axum::middleware::Next| {
                let mut values = req.headers().get_all("origin").iter();
                let origin = values.next().cloned();
                let allowed = origin.as_ref().is_none_or(|v| origins.iter().any(|o| v == o))
                    && values.next().is_none();
                async move {
                    if !allowed {
                        return StatusCode::FORBIDDEN.into_response();
                    }
                    let mut response = if req.method() == axum::http::Method::OPTIONS
                        && origin.is_some()
                    {
                        StatusCode::NO_CONTENT.into_response()
                    } else {
                        next.run(req).await
                    };
                    let headers = response.headers_mut();
                    headers.append("vary", "Origin".parse().unwrap());
                    if let Some(origin) = origin {
                        headers.insert("access-control-allow-origin", origin);
                        headers.insert(
                            "access-control-allow-methods",
                            "GET, POST, OPTIONS".parse().unwrap(),
                        );
                        headers.insert(
                            "access-control-allow-headers",
                            "authorization, b3, traceparent, content-type, dpop, x-t3-orchestration-protocol"
                                .parse().unwrap(),
                        );
                        headers.insert("access-control-allow-credentials", "true".parse().unwrap());
                    }
                    response
                        .headers_mut()
                        .insert("cache-control", "no-store".parse().unwrap());
                    response
                }
            },
        ))
        .with_state(Arc::new(Service {
            auth,
            descriptor,
            revocations,
            disconnected,
            tx,
        }));
    Ok(router)
}

fn authorize(s: &Service, h: &HeaderMap) -> Result<Session, Denied> {
    let bearer = h
        .get("authorization")
        .and_then(|v| v.to_str().ok())
        .and_then(|v| {
            v.strip_prefix("Bearer ")
                .or_else(|| v.strip_prefix("DPoP "))
        })
        .ok_or(DENIED)?;
    s.auth.session(bearer).ok_or(DENIED)
}

async fn redeem(
    State(s): App,
    Form(form): Form<HashMap<String, String>>,
) -> Result<Json<Value>, Denied> {
    if form.get("grant_type").map(String::as_str)
        != Some("urn:ietf:params:oauth:grant-type:token-exchange")
        || form.get("subject_token_type").map(String::as_str)
            != Some("urn:t3:params:oauth:token-type:environment-bootstrap")
        || form.get("requested_token_type").map(String::as_str)
            != Some("urn:ietf:params:oauth:token-type:access_token")
        || ["audience", "resource"].iter().any(|k| {
            form.get(*k)
                .is_some_and(|v| s.descriptor["environmentId"] != *v)
        })
    {
        return Err(DENIED);
    }
    let token = s
        .auth
        .redeem(form.get("subject_token").ok_or(DENIED)?)
        .map_err(|_| DENIED)?;
    Ok(Json(
        json!({"access_token":token,"token_type":"Bearer","issued_token_type":"urn:ietf:params:oauth:token-type:access_token","expires_in":LIFETIME,"scope":SCOPES.join(" ")}),
    ))
}

async fn session(State(s): App, h: HeaderMap) -> Result<Json<Value>, Denied> {
    let session = authorize(&s, &h)?;
    Ok(Json(
        json!({"authenticated":true,"expiresAt":DateTime::from_timestamp(session.expires,0),"scopes":SCOPES,"permissions":SCOPES,"auth":auth_descriptor(),"sessionMethod":"bearer-access-token"}),
    ))
}

async fn ticket(State(s): App, h: HeaderMap) -> Result<Json<Value>, Denied> {
    let session = authorize(&s, &h)?;
    let ticket = s.auth.issue(&session).map_err(|_| DENIED)?;
    Ok(Json(
        json!({"ticket":ticket,"expiresAt":Utc::now()+Duration::from_secs(60)}),
    ))
}

async fn shell(State(s): App, h: HeaderMap) -> Result<Json<Value>, Denied> {
    let session = authorize(&s, &h)?;
    let (tx, rx) = oneshot::channel();
    s.tx.send(rpc::Event::Shell(session.clone(), tx))
        .await
        .map_err(|_| StatusCode::SERVICE_UNAVAILABLE)?;
    let value = rx.await.map_err(|_| StatusCode::SERVICE_UNAVAILABLE)?;
    if !s.auth.valid(&session) {
        return Err(DENIED);
    }
    Ok(Json(value))
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Upgrade {
    orchestration_protocol: u32,
    ws_ticket: String,
}

async fn upgrade(
    State(s): App,
    Query(query): Query<Upgrade>,
    ws: WebSocketUpgrade,
) -> Result<Response, Denied> {
    if query.orchestration_protocol != 2 {
        return Err(StatusCode::BAD_REQUEST);
    }
    let session = s.auth.consume(&query.ws_ticket).ok_or(DENIED)?;
    Ok(ws
        .max_message_size(1024 * 1024)
        .on_upgrade(move |socket| client(s, session, socket)))
}

async fn client(s: Arc<Service>, session: Session, mut socket: WebSocket) {
    let mut revoked = s.revocations.clone();
    let mut disconnected = s.disconnected.clone();
    disconnected.borrow_and_update();
    let (overflow, mut overloaded) = watch::channel(false);
    let reason = tokio::select! {
        _ = async {
            let mut check = tokio::time::interval(Duration::from_secs(1));
            while s.auth.valid(&session) {
                tokio::select! {
                    _ = check.tick() => (),
                    result = revoked.changed() => if result.is_err() { break },
                }
            }
        } => return,
        _ = disconnected.changed()=> "Guest disconnected",
        _ = overloaded.changed()=> "Device queue full",
        result = relay(&s, &session, &mut socket, overflow) => match result {
            Some(reason) => reason,
            None => return,
        },
    };
    let close = axum::extract::ws::CloseFrame {
        code: 1012,
        reason: reason.into(),
    };
    let _ = timeout(
        Duration::from_secs(5),
        socket.send(Message::Close(Some(close))),
    )
    .await;
}

async fn relay(
    s: &Service,
    session: &Session,
    socket: &mut WebSocket,
    overflow: watch::Sender<bool>,
) -> Option<&'static str> {
    let (queue, mut rx) = mpsc::channel(64);
    let tx = rpc::Reply { queue, overflow };
    loop {
        tokio::select! {
            frame=socket.next()=>match frame{
                Some(Ok(Message::Text(text)))=>{
                    let Ok(batch)=t3_wire::messages(&text) else{break};
                    for request in batch {
                        if s.tx.try_send(rpc::Event::Request(session.clone(),tx.clone(),request)).is_err(){
                            return Some("Request queue full");
                        }
                    }
                }
                Some(Ok(Message::Ping(_)|Message::Pong(_)))=>(),
                _=>break,
            },
            Some(value)=rx.recv()=>{
                if !s.auth.valid(session) {break}
                match timeout(Duration::from_secs(5),socket.send(Message::Text(value.to_string().into()))).await {
                    Ok(Ok(())) => (),
                    Ok(Err(_)) => break,
                    Err(_) => return Some("Device write timed out"),
                }
            }
        }
    }
    None
}
