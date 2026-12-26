use serde_json::{Value, json};
use std::{
    fs,
    io::{Read, Write},
    os::unix::{
        fs::PermissionsExt,
        net::{UnixListener, UnixStream},
    },
    path::Path,
    process::{Child, Command, Output, Stdio},
    sync::mpsc::channel,
    thread::{self, JoinHandle},
    time::Duration,
};
use tempfile::TempDir;

fn config() -> Value {
    json!({
        "schemaVersion":1,"accountId":"account","orgId":"org",
        "presets":[{"id":"small","name":"Small","source":"standard","vcpus":2,
                    "memMiB":4096,"autoSuspendAfterSeconds":1800}],
        "repositories":["repo"],
        "server":{"projects":[
            {"id":"p","label":"Primary","presetId":"small","repositoryId":"repo"},
            {"id":"q","label":"Other","presetId":"small"}
        ]}
    })
}

fn message(thread: &str, id: &str) -> Value {
    json!({"type":"message.dispatch","projectId":"p","threadId":thread,"commandId":id,"text":id})
}

struct Host {
    dir: TempDir,
    adapter: JoinHandle<Vec<Value>>,
}

impl Host {
    fn new(mut respond: impl FnMut(&Value, &mut Value, &Path) + Send + 'static) -> Self {
        let dir = tempfile::tempdir().unwrap();
        fs::set_permissions(dir.path(), fs::Permissions::from_mode(0o700)).unwrap();
        let file = dir.path().join("config.json");
        fs::write(&file, config().to_string()).unwrap();
        let listener = UnixListener::bind(dir.path().join("adapter.sock")).unwrap();
        let adapter = thread::spawn(move || {
            let mut calls = Vec::new();
            for stream in listener.incoming() {
                let mut stream = stream.unwrap();
                let mut bytes = vec![];
                stream.read_to_end(&mut bytes).unwrap();
                if bytes.is_empty() {
                    break;
                }
                let req: Value = serde_json::from_slice(&bytes).unwrap();
                let mut reply = match req["op"].as_str().unwrap() {
                    "resolve" => json!({"status":"resolved","imageId":"img"}),
                    "create" | "lookup" => json!({"status":"created","machineId":"vm"}),
                    "prepare" => json!({"status":"ready","machineId":"vm","workspaceId":"ws"}),
                    "dispatch" | "receipt" => json!({"status":"delivered","machineId":"vm",
                        "workspaceId":"ws","commandId":req["command"]["commandId"]}),
                    op => panic!("unexpected adapter operation {op}"),
                };
                reply["key"] = req["key"].clone();
                respond(&req, &mut reply, &file);
                calls.push(req);
                if !reply.is_null() {
                    stream.write_all(reply.to_string().as_bytes()).unwrap();
                }
            }
            calls
        });
        Self { dir, adapter }
    }

    fn set_config(&self, value: Value) {
        fs::write(self.dir.path().join("config.json"), value.to_string()).unwrap();
    }

    fn client(&self) -> Child {
        Command::new(env!("CARGO_BIN_EXE_instaade-managed"))
            .arg("route")
            .arg(self.dir.path().join("config.json"))
            .env("STATE_DIRECTORY", self.dir.path())
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap()
    }

    fn start(&self, input: &Value) -> Child {
        let mut child = self.client();
        writeln!(child.stdin.take().unwrap(), "{input}").unwrap();
        child
    }

    fn race(&self, input: &[Value; 2]) -> [Child; 2] {
        let mut clients = [self.client(), self.client()];
        for (client, message) in clients.iter_mut().zip(input) {
            writeln!(client.stdin.as_mut().unwrap(), "{message}").unwrap();
        }
        for client in &mut clients {
            drop(client.stdin.take());
        }
        clients
    }

    fn send(&self, input: &Value, success: bool) -> Output {
        let output = self.start(input).wait_with_output().unwrap();
        assert_eq!(output.status.success(), success, "{output:?}");
        output
    }

    fn finish(self) -> Vec<Value> {
        drop(UnixStream::connect(self.dir.path().join("adapter.sock")).unwrap());
        self.adapter.join().unwrap()
    }
}

fn calls<'a>(log: &'a [Value], op: &str) -> Vec<&'a Value> {
    log.iter().filter(|r| r["op"] == op).collect()
}

#[test]
fn two_clients_share_one_workspace_and_descendants_cannot_switch_projects() {
    let host = Host::new(|_, _, _| {});
    for child in host.race(&[message("root", "a"), message("root", "b")]) {
        let out = child.wait_with_output().unwrap();
        assert!(out.status.success(), "{out:?}");
    }
    let mut child = message("child", "c");
    child["parentThreadId"] = json!("root");
    host.send(&child, true);
    let mut grandchild = message("grandchild", "d");
    grandchild["parentThreadId"] = json!("child");
    grandchild["projectId"] = json!("q");
    host.send(&grandchild, false);
    grandchild["projectId"] = json!("p");
    host.send(&grandchild, true);
    let log = host.finish();
    let creates = calls(&log, "create");
    assert_eq!(creates.len(), 1);
    assert_eq!(creates[0]["imageId"], "img");
    assert_eq!(creates[0]["project"]["repositoryId"], "repo");
    let sends = calls(&log, "dispatch");
    let mut ids: Vec<_> = sends
        .iter()
        .map(|r| r["command"]["commandId"].as_str().unwrap())
        .collect();
    ids.sort_unstable();
    assert_eq!(ids, ["a", "b", "c", "d"]);
    for send in sends {
        assert_eq!(send["rootId"], "root");
        assert_eq!(send["machineId"], "vm");
        assert_eq!(send["workspaceId"], "ws");
        assert_eq!(send["project"]["id"], "p");
    }
}

#[test]
fn competing_roots_share_one_slot_and_the_winner_can_retry() {
    let host = Host::new(|_, _, _| {});
    let requests = [message("r1", "a"), message("r2", "b")];
    let processes = host.race(&requests);
    let results = processes.map(|mut child| child.wait().unwrap().success());
    assert_ne!(results[0], results[1]);
    let winner = &requests[usize::from(results[1])];
    host.send(winner, true);
    let log = host.finish();
    assert_eq!(calls(&log, "create").len(), 1);
    let sends = calls(&log, "dispatch");
    assert_eq!(sends.len(), 1);
    assert_eq!(sends[0]["command"]["commandId"], winner["commandId"]);
}

#[test]
fn crash_after_acceptance_and_uncertain_lookup_keep_slot_and_followups() {
    let (accepted, ready) = channel();
    let (killed, resume) = channel();
    let mut first_lookup = true;
    let host = Host::new(move |req, reply, _| {
        if req["op"] == "create" {
            accepted.send(()).unwrap();
            resume.recv_timeout(Duration::from_secs(5)).unwrap();
            *reply = Value::Null;
        } else if req["op"] == "lookup" && first_lookup {
            first_lookup = false;
            *reply = json!({"status":"unknown","key":req["key"]});
        }
    });
    let mut child = host.start(&message("root", "first"));
    ready.recv_timeout(Duration::from_secs(5)).unwrap();
    child.kill().unwrap();
    child.wait().unwrap();
    killed.send(()).unwrap();
    host.send(&message("other", "blocked"), false);
    host.send(&message("root", "second"), false);
    host.send(&message("root", "third"), true);
    let log = host.finish();
    let creates = calls(&log, "create");
    assert_eq!(creates.len(), 1);
    assert!(creates[0]["key"].as_str().is_some_and(|s| !s.is_empty()));
    let lookups = calls(&log, "lookup");
    assert_eq!(lookups.len(), 2);
    for lookup in lookups {
        assert_eq!(lookup["key"], creates[0]["key"]);
    }
    let ids: Vec<_> = calls(&log, "dispatch")
        .iter()
        .map(|r| r["command"]["commandId"].as_str().unwrap())
        .collect();
    assert_eq!(ids, ["first", "second", "third"]);
}

#[test]
fn lost_delivery_reply_requires_a_receipt_before_followup() {
    let mut unknown = true;
    let host = Host::new(move |req, reply, _| {
        if req["op"] == "dispatch" && req["command"]["commandId"] == "a" {
            *reply = Value::Null;
        } else if req["op"] == "receipt" && unknown {
            unknown = false;
            *reply = json!({"status":"unknown","key":req["key"]});
        }
    });
    host.send(&message("r", "a"), false);
    host.send(&message("r", "b"), false);
    host.send(&message("r", "b"), true);
    let log = host.finish();
    let events: Vec<_> = log
        .iter()
        .filter(|r| matches!(r["op"].as_str(), Some("dispatch" | "receipt")))
        .map(|r| {
            (
                r["op"].as_str().unwrap(),
                r["command"]["commandId"].as_str().unwrap(),
            )
        })
        .collect();
    assert_eq!(
        events,
        [
            ("dispatch", "a"),
            ("receipt", "a"),
            ("receipt", "a"),
            ("dispatch", "b")
        ]
    );
}

#[test]
fn removal_during_preparation_blocks_dispatch_and_retries() {
    let host = Host::new(|req, _, file| {
        if req["op"] == "prepare" {
            let mut cfg = config();
            cfg["server"]["projects"].as_array_mut().unwrap().remove(0);
            fs::write(file, cfg.to_string()).unwrap();
        }
    });
    host.send(&message("root", "a"), false);
    host.send(&message("root", "a"), false);
    let log = host.finish();
    assert_eq!(calls(&log, "prepare").len(), 1);
    assert!(calls(&log, "dispatch").is_empty());
}

#[test]
fn catalog_rejects_ambiguous_modes_and_unapproved_bindings_before_provisioning() {
    let host = Host::new(|_, _, _| {});
    let catalog = json!({"type":"catalog"});
    let out = host.send(&catalog, true);
    let projection: Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(
        projection["projects"],
        json!([{"id":"p","label":"Primary"},{"id":"q","label":"Other"}])
    );
    let projects = config()["server"]["projects"].clone();
    for server in [
        json!({}),
        json!({"machineId":"vm","projects":projects}),
        json!({"projects":projects,"maxAllocations":0}),
        json!({"projects":[projects[0],projects[0]]}),
        json!({"projects":[{"id":"p","label":"Primary","presetId":"small","repositoryId":"other"}]}),
        json!({"projects":[{"id":"p","label":"Primary","presetId":"unknown"}]}),
    ] {
        let mut cfg = config();
        cfg["server"] = server;
        host.set_config(cfg);
        host.send(&catalog, false);
    }
    assert!(host.finish().is_empty());
}

#[test]
fn fixed_machine_sends_without_allocating() {
    let host = Host::new(|_, _, _| {});
    let mut cfg = config();
    cfg["server"] = json!({"machineId":"vm"});
    host.set_config(cfg);
    let mut req = message("existing", "a");
    req.as_object_mut().unwrap().remove("projectId");
    host.send(&req, true);
    let log = host.finish();
    assert!(calls(&log, "create").is_empty());
    let sends = calls(&log, "dispatch");
    assert_eq!(sends.len(), 1);
    assert_eq!(sends[0]["machineId"], "vm");
}

#[test]
fn only_confirmed_removal_releases_capacity_after_project_revocation() {
    let mut uncertain = true;
    let host = Host::new(move |req, reply, _| {
        if req["op"] == "lookup" {
            reply["status"] = json!(if uncertain { "unknown" } else { "removed" });
            uncertain = false;
        } else if req["rootId"] == "next" && req["op"] != "resolve" {
            reply["machineId"] = json!("another");
        }
    });
    host.send(&message("root", "first"), true);
    let mut cfg = config();
    cfg["server"]["projects"].as_array_mut().unwrap().remove(0);
    host.set_config(cfg);
    let mut next = message("next", "second");
    next["projectId"] = json!("q");
    for confirmed in [false, true] {
        let out = Command::new(env!("CARGO_BIN_EXE_instaade-managed"))
            .arg("reconcile")
            .arg(host.dir.path().join("config.json"))
            .arg("root")
            .env("STATE_DIRECTORY", host.dir.path())
            .output()
            .unwrap();
        assert_eq!(out.status.success(), confirmed);
        host.send(&next, confirmed);
    }
    let log = host.finish();
    assert_eq!(calls(&log, "create").len(), 2);
    assert_eq!(calls(&log, "dispatch")[1]["machineId"], "another");
}
