#![cfg(target_os = "linux")]

use std::fs;
use std::io::{BufRead, BufReader, Write};
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::Path;
use std::process::{Command, Stdio};
use std::thread;

use serde_json::{Value, json};
use tempfile::TempDir;

const ORIGIN: &str = "https://example.org/a.git";
const ENDPOINT: &str = "https://example.org/v1";
const KEY: &str = "test-provider-credential";

fn git(root: &Path, args: &[&str]) -> String {
    let output = Command::new("git")
        .current_dir(root.join("checkout"))
        .env_clear()
        .env("PATH", std::env::var_os("PATH").unwrap())
        .args(["-c", "user.name=Test", "-c", "user.email=test@example.org"])
        .args(args)
        .output()
        .unwrap();
    assert!(output.status.success(), "{output:?}");
    String::from_utf8(output.stdout).unwrap().trim().to_owned()
}

fn fixture() -> TempDir {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    for name in ["checkout", "state", "credentials", "run"] {
        fs::create_dir(root.join(name)).unwrap();
    }
    git(root, &["init", "-b", "main"]);
    git(root, &["commit", "--allow-empty", "-m", "base"]);
    git(root, &["remote", "add", "origin", ORIGIN]);
    git(root, &["update-ref", "refs/remotes/origin/main", "HEAD"]);
    fs::write(root.join("credentials/key"), KEY).unwrap();
    let config = json!({
        "schemaVersion": 1, "accountId": "a", "orgId": "o",
        "projects": [{"id":"p","repositoryId":"r","providerProfileId":"m"}],
        "repositories": [{"id":"r","origin":ORIGIN,"defaultBranch":"main"}],
        "providerProfiles": [{"id":"m","kind":"openai","baseUrl":ENDPOINT,"secretRef":"key"}]
    });
    fs::write(root.join("config.json"), config.to_string()).unwrap();
    dir
}

fn assert_no_credential(path: &Path) {
    for entry in fs::read_dir(path).unwrap() {
        let path = entry.unwrap().path();
        if path.is_dir() {
            assert_no_credential(&path);
        } else {
            assert!(!String::from_utf8_lossy(&fs::read(path).unwrap()).contains(KEY));
        }
    }
}

fn dispatch(root: &Path, replies: Vec<Value>, expected: &[Value]) {
    let socket = root.join("run/agent.sock");
    let listener = UnixListener::bind(&socket).unwrap();
    let adapter = thread::spawn(move || {
        let (stream, _) = listener.accept().unwrap();
        let mut frames = Vec::new();
        let mut responses = replies.into_iter();
        for line in BufReader::new(&stream).lines() {
            frames.push(serde_json::from_str::<Value>(&line.unwrap()).unwrap());
            if let Some(reply) = responses.next() {
                writeln!(&stream, "{reply}").unwrap();
            } else {
                stream.shutdown(std::net::Shutdown::Write).unwrap();
            }
        }
        frames
    });
    let mut child = Command::new(env!("CARGO_BIN_EXE_instaade-managed"))
        .current_dir(root.join("checkout"))
        .env_clear()
        .env("PATH", std::env::var_os("PATH").unwrap())
        .env("STATE_DIRECTORY", root.join("state"))
        .env("CREDENTIALS_DIRECTORY", root.join("credentials"))
        .env("RUNTIME_DIRECTORY", root.join("run"))
        .arg("dispatch")
        .arg(root.join("config.json"))
        .arg("p")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    child
        .stdin
        .take()
        .unwrap()
        .write_all(b"private message")
        .unwrap();
    let output = child.wait_with_output().unwrap();
    let _ = UnixStream::connect(&socket);
    fs::remove_file(socket).unwrap();
    assert_eq!(adapter.join().unwrap(), expected, "{output:?}");
    let delivered = expected
        .last()
        .is_some_and(|frame| frame["op"] == "dispatch");
    assert_eq!(output.status.success(), delivered, "{output:?}");
    for log in [&output.stdout, &output.stderr] {
        assert!(!String::from_utf8_lossy(log).contains(KEY));
    }
    for dir in ["state", "checkout", "run"] {
        assert_no_credential(&root.join(dir));
    }
}

fn prepare(root: &Path) -> Value {
    json!({"op":"prepare", "workspace":root.join("checkout"),
        "route":{"kind":"openai","baseUrl":ENDPOINT,"auth":"credentialOnly"}})
}

fn deliver(root: &Path, key: &str) {
    let route = prepare(root);
    dispatch(
        root,
        vec![route.clone(), route.clone(), json!({"status":"delivered"})],
        &[
            route,
            json!({"op":"configure","credential":key}),
            json!({"op":"dispatch","text":"private message"}),
        ],
    );
}

#[test]
fn wake_restores_the_current_key_without_overwriting_work_and_rechecks_origin() {
    let dir = fixture();
    let root = dir.path();
    deliver(root, KEY);
    let branch = git(root, &["branch", "--show-current"]);
    assert!(!branch.is_empty() && branch != "main");
    let work = root.join("checkout/draft");
    fs::write(&work, "unfinished").unwrap();
    let rotated = format!("{KEY}-rotated");
    fs::write(root.join("credentials/key"), &rotated).unwrap();
    deliver(root, &rotated);
    assert_eq!(git(root, &["branch", "--show-current"]), branch);
    git(
        root,
        &["remote", "set-url", "origin", "https://example.org/b.git"],
    );
    dispatch(root, vec![], &[]);
    assert_eq!(fs::read_to_string(work).unwrap(), "unfinished");
}

#[test]
fn dirty_base_stays_on_main_and_never_reaches_the_agent() {
    let dir = fixture();
    let root = dir.path();
    fs::write(root.join("checkout/draft"), "unfinished").unwrap();
    dispatch(root, vec![], &[]);
    assert_eq!(git(root, &["branch", "--show-current"]), "main");
}

#[test]
fn a_wrong_endpoint_blocks_the_key_or_the_message_at_each_handshake() {
    let dir = fixture();
    let root = dir.path();
    let route = prepare(root);
    let mut wrong = route.clone();
    wrong["route"]["baseUrl"] = json!("https://other.example.org/v1");
    dispatch(root, vec![wrong.clone()], std::slice::from_ref(&route));
    dispatch(
        root,
        vec![route.clone(), wrong],
        &[route, json!({"op":"configure","credential":KEY})],
    );
}

#[test]
fn a_bound_workspace_cannot_switch_branches_or_drop_its_required_profile() {
    let dir = fixture();
    let root = dir.path();
    deliver(root, KEY);
    git(root, &["switch", "main"]);
    dispatch(root, vec![], &[]);
    git(root, &["switch", "-"]);

    let path = root.join("config.json");
    let mut config: Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
    config["projects"][0]
        .as_object_mut()
        .unwrap()
        .remove("providerProfileId");
    fs::write(path, config.to_string()).unwrap();
    dispatch(root, vec![], &[]);
}

#[test]
fn a_missing_credential_does_not_fall_back_to_personal_login() {
    let dir = fixture();
    let root = dir.path();
    deliver(root, KEY);
    fs::remove_file(root.join("credentials/key")).unwrap();
    let route = prepare(root);
    dispatch(root, vec![route.clone()], &[route]);
}

#[test]
fn an_unbound_project_keeps_its_checkout_and_agent_settings() {
    let dir = fixture();
    let root = dir.path();
    let config = json!({"schemaVersion":1,"accountId":"a","orgId":"o","projects":[{"id":"p"}]});
    fs::write(root.join("config.json"), config.to_string()).unwrap();
    fs::remove_file(root.join("credentials/key")).unwrap();
    let request = json!({"op":"prepare","workspace":root.join("checkout"),"route":null});
    dispatch(
        root,
        vec![request.clone(), json!({"status":"delivered"})],
        &[request, json!({"op":"dispatch","text":"private message"})],
    );
    assert_eq!(git(root, &["branch", "--show-current"]), "main");
}

#[test]
fn unsafe_or_unresolved_settings_fail_before_checkout() {
    let dir = fixture();
    let root = dir.path();
    let path = root.join("config.json");
    let config: Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
    for (field, value) in [
        ("/schemaVersion", json!(2)),
        ("/projects/0/providerProfileId", json!("unknown")),
        ("/providerProfiles/0/baseUrl", json!("http://example.org")),
        (
            "/providerProfiles/0/baseUrl",
            json!("https://token@example.org"),
        ),
        ("/providerProfiles/0/secretRef", json!("../key")),
        ("/providerProfiles/0/kind", json!("shell")),
        ("/projects/0", json!({"id":"p","command":"run"})),
    ] {
        let mut bad = config.clone();
        *bad.pointer_mut(field).unwrap() = value;
        fs::write(&path, bad.to_string()).unwrap();
        dispatch(root, vec![], &[]);
        assert_eq!(git(root, &["branch", "--show-current"]), "main");
    }
}
