use super::runtime::{Power, Runtime, is_delegated};
use super::{notify, store};
use anyhow::{Context, Result, ensure};
use futures_util::future::join_all;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::{HashMap, HashSet};
use std::io::ErrorKind;
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::time::Duration;

const MAX_ATTEMPTS: u8 = 12;

#[derive(Clone, Copy, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
enum Kind {
    Completed,
    Failed,
    Blocked,
    NeedsInput,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
struct Settings {
    schema_version: u32,
    events: Events,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Events {
    #[serde(default)]
    sinks: Vec<Sink>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
struct Sink {
    id: String,
    local_socket: PathBuf,
    types: Vec<Kind>,
}

fn sinks(dir: &Path) -> Result<Vec<Sink>> {
    let path = dir.join("events.json");
    let meta = match std::fs::symlink_metadata(&path) {
        Err(e) if e.kind() == ErrorKind::NotFound => return Ok(vec![]),
        result => result?,
    };
    ensure!(
        meta.is_file()
            && meta.uid() == rustix::process::geteuid().as_raw()
            && meta.mode() & 0o022 == 0
    );
    let config: Settings = serde_json::from_slice(&std::fs::read(path)?)?;
    ensure!(config.schema_version == 1);
    let mut ids = HashSet::new();
    for sink in &config.events.sinks {
        ensure!(!sink.id.trim().is_empty() && ids.insert(&sink.id));
        ensure!(sink.local_socket.is_absolute() && !sink.types.is_empty());
    }
    Ok(config.events.sinks)
}

#[derive(Clone, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct Event {
    schema_version: u8,
    pub(super) event_id: String,
    sandbox_id: String,
    thread_id: String,
    #[serde(rename = "type")]
    kind: Kind,
}

#[derive(Deserialize, Serialize)]
struct Delivery {
    sink: String,
    socket: PathBuf,
    event: Event,
    attempts: u8,
}

#[derive(Default, Deserialize, Serialize)]
struct Journal {
    environment: String,
    sequence: Option<u64>,
    threads: HashMap<String, Vec<(Kind, String)>>,
    pending: Vec<Delivery>,
}

fn transitions(thread: &Value) -> Vec<(Kind, String)> {
    let mut changes = vec![];
    if let Some(run) = thread["latestRunId"].as_str() {
        match thread["status"].as_str() {
            Some("completed") => changes.push((Kind::Completed, run.into())),
            Some("failed") => changes.push((Kind::Failed, run.into())),
            _ => {}
        }
    }
    let request = &thread["pendingRuntimeRequest"];
    if let Some(id) = request["id"].as_str() {
        match request["kind"].as_str() {
            Some("user_input") if request["userOnly"] == true || !is_delegated(thread) => {
                changes.push((Kind::NeedsInput, id.into()))
            }
            Some(
                "approval" | "command" | "file-read" | "file-change" | "permission"
                | "mcp-elicitation",
            ) if request["blocking"] != false => changes.push((Kind::Blocked, id.into())),
            _ => {}
        }
    }
    if thread["blockedOnThreadWait"] == true
        && let Some(run) = thread["activeRunId"].as_str()
    {
        changes.push((Kind::Blocked, run.into()));
    }
    changes
}

impl Journal {
    fn observe(&mut self, sandbox: &str, shell: &Value, sinks: &[Sink]) -> Result<bool> {
        let sequence = shell["snapshotSequence"]
            .as_u64()
            .context("missing sequence")?;
        if self.sequence.is_some_and(|last| sequence <= last) {
            return Ok(false);
        }
        let threads = shell["threads"].as_array().context("missing threads")?;
        for thread in threads
            .iter()
            .chain(shell["archivedThreads"].as_array().into_iter().flatten())
        {
            let id = thread["id"].as_str().context("missing thread id")?;
            let current = transitions(thread);
            let previous = self.threads.insert(id.into(), current.clone());
            if self.sequence.is_none()
                || (previous.is_none() && thread["historyOrigin"] == "v1_import")
            {
                continue;
            }
            for change in current {
                if previous.as_ref().is_some_and(|p| p.contains(&change)) {
                    continue;
                }
                let event = Event {
                    schema_version: 1,
                    event_id: uuid::Uuid::new_v4().to_string(),
                    sandbox_id: sandbox.into(),
                    thread_id: id.into(),
                    kind: change.0,
                };
                for sink in sinks.iter().filter(|s| s.types.contains(&event.kind)) {
                    self.pending.push(Delivery {
                        sink: sink.id.clone(),
                        socket: sink.local_socket.clone(),
                        event: event.clone(),
                        attempts: 0,
                    });
                }
            }
        }
        self.sequence = Some(sequence);
        Ok(true)
    }

    fn save(&self, path: &Path) -> Result<()> {
        store::write_private(path, &serde_json::to_vec(self)?)
    }
}

async fn update(
    dir: &Path,
    sandbox: &str,
    environment: &str,
    sinks: &[Sink],
    shell: Option<&Value>,
) -> Result<()> {
    let path = dir.join("event-state.json");
    let mut state: Journal = match std::fs::read(&path) {
        Ok(bytes) => serde_json::from_slice(&bytes)?,
        Err(e) if e.kind() == ErrorKind::NotFound => Journal::default(),
        Err(e) => return Err(e.into()),
    };
    let reset = state.environment != environment;
    if reset {
        state = Journal {
            environment: environment.into(),
            ..Default::default()
        };
    }
    let before = state.pending.len();
    state.pending.retain(|d| {
        d.attempts < MAX_ATTEMPTS
            && sinks.iter().any(|s| {
                s.id == d.sink && s.local_socket == d.socket && s.types.contains(&d.event.kind)
            })
    });
    let changed = match shell {
        Some(shell) => state.observe(sandbox, shell, sinks)?,
        None => false,
    };
    if state.pending.is_empty() {
        if reset || changed || before != 0 {
            state.save(&path)?;
        }
        return Ok(());
    }
    let count = state.pending.len().min(16);
    for delivery in &mut state.pending[..count] {
        delivery.attempts += 1;
    }
    state.save(&path)?;
    let results = join_all(state.pending.drain(..count).map(|delivery| async move {
        if notify::deliver(&delivery.socket, &delivery.event)
            .await
            .is_ok()
        {
            return None;
        }
        if delivery.attempts == MAX_ATTEMPTS {
            log_warn!("local delivery exhausted for {}", delivery.event.event_id);
            return None;
        }
        Some(delivery)
    }))
    .await;
    state.pending.extend(results.into_iter().flatten());
    state.save(&path)
}

async fn tick(rt: &Runtime) -> Result<()> {
    if sinks(rt.dir())?.is_empty() {
        let path = rt.dir().join("event-state.json");
        if path.try_exists()? {
            std::fs::remove_file(path)?;
        }
        return Ok(());
    }
    let record = rt.record();
    let mut power = rt.subscribe_power();
    let shell = if *power.borrow_and_update() == Power::Running {
        tokio::select! {
            _ = power.changed() => None,
            result = tokio::time::timeout(Duration::from_secs(5), rt.shell_snapshot()) => result.ok().and_then(Result::ok),
        }
    } else if rt.released() {
        rt.fresh_capture().map(|c| c.shell)
    } else {
        None
    };
    if record.environment_id == rt.record().environment_id {
        let current = sinks(rt.dir())?;
        if current.is_empty() {
            return Ok(());
        }
        update(
            rt.dir(),
            &record.id,
            &record.environment_id,
            &current,
            shell.as_ref(),
        )
        .await?;
    }
    Ok(())
}

pub(super) async fn run(rt: &Runtime, interval: Duration) {
    loop {
        if tick(rt).await.is_err() {
            log_warn!("{}: could not process local events", rt.id());
        }
        tokio::time::sleep(interval).await;
    }
}

#[cfg(test)]
pub(super) mod tests {
    use super::*;
    use serde_json::json;
    use std::os::unix::fs::PermissionsExt;
    use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
    use tokio::net::{UnixListener, UnixStream};
    use tokio::time::timeout;

    pub async fn receive(listener: &UnixListener) -> (Value, UnixStream) {
        timeout(Duration::from_secs(3), async {
            let (mut socket, _) = listener.accept().await.unwrap();
            let mut line = String::new();
            BufReader::new(&mut socket)
                .read_line(&mut line)
                .await
                .unwrap();
            (serde_json::from_str(&line).unwrap(), socket)
        })
        .await
        .unwrap()
    }

    #[tokio::test]
    async fn a_child_failure_survives_restart_before_acknowledgment() {
        let root = tempfile::tempdir().unwrap();
        let dir = root.path();
        let path = dir.join("s");
        let listener = UnixListener::bind(&path).unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600)).unwrap();
        let sinks = [Sink {
            id: "local".into(),
            local_socket: path,
            types: vec![Kind::Failed],
        }];
        let baseline = json!({"snapshotSequence":1,"threads":[
            {"id":"old","status":"failed","latestRunId":"past"}
        ]});
        update(dir, "m", "env", &sinks, Some(&baseline))
            .await
            .unwrap();
        let shell = json!({"snapshotSequence":2,"threads":[
            {"id":"old","status":"failed","latestRunId":"past"},
            {"id":"import","historyOrigin":"v1_import","status":"failed","latestRunId":"first"},
            {"id":"parent","status":"completed","latestRunId":"p"},
            {"id":"child","lineage":{"relationshipToParent":"subagent","parentThreadId":"parent"},
             "status":"failed","latestRunId":"c","lastError":"private error","latestVisibleMessage":{"text":"private chat"}}
        ]});
        let mut seen = HashSet::new();
        let (first, connection) = tokio::select! {
            result = update(dir,"m","env",&sinks,Some(&shell)) => panic!("ended before receipt: {result:?}"),
            received = receive(&listener) => received,
        };
        let id = first["eventId"].as_str().unwrap();
        assert_eq!(
            first,
            json!({"eventId":id,"schemaVersion":1,"sandboxId":"m","threadId":"child","type":"failed"})
        );
        assert!(seen.insert(id.to_owned()));
        drop(connection);
        let (result, ()) = tokio::join!(update(dir, "m", "env", &sinks, Some(&shell)), async {
            let (retry, mut socket) = receive(&listener).await;
            assert_eq!(retry, first);
            assert!(!seen.insert(retry["eventId"].as_str().unwrap().into()));
            socket
                .write_all(format!("{id}\n").as_bytes())
                .await
                .unwrap();
        });
        result.unwrap();
        update(dir, "m", "env", &sinks, Some(&shell)).await.unwrap();
        assert!(
            timeout(Duration::from_millis(50), listener.accept())
                .await
                .is_err()
        );
    }

    #[tokio::test]
    async fn only_an_owner_only_listener_can_acknowledge_a_queued_prompt() {
        let root = tempfile::tempdir().unwrap();
        let dir = root.path();
        let path = dir.join("s");
        let sinks = [Sink {
            id: "local".into(),
            local_socket: path.clone(),
            types: vec![Kind::NeedsInput, Kind::Blocked],
        }];
        let baseline = json!({"snapshotSequence":1,"threads":[]});
        update(dir, "m", "env", &sinks, Some(&baseline))
            .await
            .unwrap();
        let shell = json!({"snapshotSequence":2,"threads":[
            {"id":"child","lineage":{"relationshipToParent":"subagent"},"pendingRuntimeRequest":{"kind":"user_input","id":"parent-question"}},
            {"id":"remote","delegatedFrom":{"threadId":"parent","environmentId":"other"},"pendingRuntimeRequest":{"kind":"user_input","id":"remote-question"}},
            {"id":"a","lineage":{"relationshipToParent":"subagent"},"pendingRuntimeRequest":{"kind":"user_input","id":"q","userOnly":true}},
            {"id":"b","pendingRuntimeRequest":{"kind":"command","id":"command"}},
            {"id":"approval","pendingRuntimeRequest":{"kind":"approval","id":"p"}},
            {"id":"optional","pendingRuntimeRequest":{"kind":"approval","id":"optional","blocking":false}},
            {"id":"c","pendingRuntimeRequest":{"kind":"auth_refresh","id":"internal"}}
        ]});
        update(dir, "m", "env", &sinks, Some(&shell)).await.unwrap();
        let listener = UnixListener::bind(&path).unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o666)).unwrap();
        update(dir, "m", "env", &sinks, None).await.unwrap();
        assert!(
            timeout(Duration::from_millis(50), listener.accept())
                .await
                .is_err()
        );
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600)).unwrap();
        let (result, question) = tokio::join!(update(dir, "m", "env", &sinks, None), async {
            let mut events = HashMap::new();
            for _ in 0..3 {
                let (event, mut socket) = receive(&listener).await;
                let id = event["eventId"].as_str().unwrap();
                let kind = event["type"].as_str().unwrap();
                let thread = event["threadId"].as_str().unwrap();
                let ack = match thread {
                    "a" => {
                        assert_eq!(kind, "needsInput");
                        "wrong"
                    }
                    "b" | "approval" => {
                        assert_eq!(kind, "blocked");
                        id
                    }
                    _ => panic!("unexpected notification for {thread}"),
                };
                socket
                    .write_all(format!("{ack}\n").as_bytes())
                    .await
                    .unwrap();
                events.insert(thread.to_owned(), id.to_owned());
            }
            assert!(events.contains_key("b") && events.contains_key("approval"));
            events.remove("a").unwrap()
        });
        result.unwrap();
        let (result, ()) = tokio::join!(update(dir, "m", "env", &sinks, None), async {
            let (retry, mut socket) = receive(&listener).await;
            assert_eq!(retry["eventId"], question);
            socket
                .write_all(format!("{question}\n").as_bytes())
                .await
                .unwrap();
        });
        result.unwrap();
        assert!(
            timeout(Duration::from_millis(50), listener.accept())
                .await
                .is_err()
        );
    }
}
