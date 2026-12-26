#![cfg(unix)]

use serde_json::{Value, json};
use std::fs;
use std::io::{Read, Write};
use std::os::unix::net::UnixListener;
use std::path::Path;
use std::process::{Command, Output};
use std::sync::mpsc;
use std::thread;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

fn configure(dir: &Path, sources: &[&str]) {
    let sources: Vec<_> = sources
        .iter()
        .map(|id| {
            json!({
                "id": id, "localSocket": dir.join(id), "projectIds": ["web", "app"],
                "maxAgeSeconds": 3600
            })
        })
        .collect();
    let config = json!({
        "schemaVersion": 1, "accountId": "a", "orgId": "o",
        "mirrors": {"sources": sources}
    });
    fs::write(dir.join("config.json"), config.to_string()).unwrap();
}

fn run(dir: &Path, action: &str, args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_instaade-mirrors"))
        .arg(action)
        .arg(dir.join("config.json"))
        .args(args)
        .output()
        .unwrap()
}

fn show(dir: &Path, project: &str, feeds: &[(&str, Value)]) -> Value {
    let (tx, rx) = mpsc::channel();
    for (id, batch) in feeds {
        let socket = dir.join(id);
        let listener = UnixListener::bind(&socket).unwrap();
        let reply = format!("{batch}\n");
        let tx = tx.clone();
        thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            stream.write_all(reply.as_bytes()).unwrap();
            let mut request = Vec::new();
            stream.read_to_end(&mut request).unwrap();
            fs::remove_file(socket).unwrap();
            tx.send(request).unwrap();
        });
    }
    drop(tx);
    let output = run(dir, "show", &[project]);
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    for _ in feeds {
        assert!(rx.recv_timeout(Duration::from_secs(2)).unwrap().is_empty());
    }
    serde_json::from_slice(&output.stdout).unwrap()
}

fn job(project: &str, cursor: u64, milestone: u64) -> Value {
    json!({
        "schemaVersion": 1, "accountId": "a", "orgId": "o", "projectId": project,
        "jobId": "42", "cursor": cursor, "milestone": milestone, "status": "running",
        "observedAt": SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_secs()
    })
}

#[test]
fn settlement_survives_replay_and_disconnect_until_a_new_milestone() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();
    configure(dir, &["ci"]);
    let current = job("web", 3, 1);
    let mut old = job("web", 2, 1);
    old["disposition"] = json!("terminal");
    let page = show(dir, "web", &[("ci", json!([current, current, old]))]);
    let cards = page["cards"].as_array().unwrap();
    assert_eq!(cards.len(), 1);
    assert_eq!(cards[0]["cursor"], 3);
    assert_eq!(cards[0]["stale"], false);
    assert!(
        run(dir, "settle", &["web", "ci", "42", "3"])
            .status
            .success()
    );

    let offline = show(dir, "web", &[]);
    assert_eq!(offline["staleSources"], json!(["ci"]));
    let mut retained = cards[0].clone();
    retained["settled"] = json!(true);
    retained["stale"] = json!(true);
    assert_eq!(offline["cards"], json!([retained]));

    let missing = show(dir, "web", &[("ci", json!([]))]);
    assert_eq!(missing["cards"], offline["cards"]);
    assert_eq!(missing["staleSources"], json!([]));
    let replay = show(dir, "web", &[("ci", json!([current]))]);
    assert_eq!(replay["cards"][0]["settled"], true);
    assert_eq!(replay["cards"][0]["stale"], false);

    let mut conflicting = current.clone();
    conflicting["disposition"] = json!("terminal");
    let page = show(dir, "web", &[("ci", json!([conflicting]))]);
    assert_eq!(page["cards"][0]["settled"], true);

    let page = show(dir, "web", &[("ci", json!([job("web", 4, 1), current]))]);
    assert_eq!(page["cards"][0]["cursor"], 4);
    assert_eq!(page["cards"][0]["settled"], true);
    assert_eq!(page["cards"][0]["stale"], false);

    let page = show(dir, "web", &[("ci", json!([job("web", 5, 2)]))]);
    assert_eq!(page["cards"][0]["settled"], false);
    assert!(
        !run(dir, "settle", &["web", "ci", "42", "4"])
            .status
            .success()
    );
    assert_eq!(show(dir, "web", &[])["cards"][0]["settled"], false);
}

#[test]
fn terminal_disposition_removes_only_the_matching_job_and_cannot_be_replayed_away() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();
    configure(dir, &["ci", "review"]);
    let mut completed = job("web", 1, 1);
    completed["status"] = json!("completed");
    let mut sibling = job("web", 1, 1);
    sibling["jobId"] = json!("43");
    let page = show(
        dir,
        "web",
        &[
            ("ci", json!([completed, sibling])),
            ("review", json!([job("web", 1, 1)])),
        ],
    );
    assert_eq!(page["cards"].as_array().unwrap().len(), 3);
    show(dir, "app", &[("ci", json!([job("app", 1, 1)]))]);

    let mut terminal = job("web", 2, 1);
    terminal["disposition"] = json!("terminal");
    let page = show(dir, "web", &[("ci", json!([terminal]))]);
    let cards = page["cards"].as_array().unwrap();
    assert_eq!(cards.len(), 2);
    assert!(
        cards
            .iter()
            .any(|c| c["sourceId"] == "review" && c["jobId"] == "42")
    );
    assert!(
        cards
            .iter()
            .any(|c| c["sourceId"] == "ci" && c["jobId"] == "43")
    );
    let replay = show(dir, "web", &[("ci", json!([completed, job("web", 3, 2)]))]);
    assert_eq!(replay["cards"], page["cards"]);
    assert_eq!(show(dir, "app", &[])["cards"][0]["projectId"], "app");
}

#[test]
fn expired_or_invalid_observations_never_make_a_cached_job_look_current() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();
    configure(dir, &["ci"]);
    let mut expired = job("web", 1, 1);
    expired["observedAt"] = json!(1);
    let page = show(dir, "web", &[("ci", json!([expired]))]);
    assert_eq!(page["cards"][0]["stale"], true);

    for (field, value) in [
        ("schemaVersion", json!(2)),
        ("accountId", json!("other")),
        ("orgId", json!("other")),
        ("projectId", json!("other")),
    ] {
        let mut wrong = job("web", 3, 1);
        wrong[field] = value;
        let page_after = show(dir, "web", &[("ci", json!([job("web", 2, 1), wrong]))]);
        assert_eq!(page_after["staleSources"], json!(["ci"]));
        assert_eq!(page_after["cards"], page["cards"]);
    }
    configure(dir, &[]);
    assert_eq!(show(dir, "web", &[])["cards"], json!([]));
}

#[test]
fn disabling_a_source_revokes_access_without_deleting_its_cards() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();
    configure(dir, &["ci"]);
    show(dir, "web", &[("ci", json!([job("web", 1, 1)]))]);
    let path = dir.join("config.json");
    let mut config: Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
    config["mirrors"]["sources"][0]["maxAgeSeconds"] = json!(0);
    fs::write(&path, config.to_string()).unwrap();
    assert!(!run(dir, "show", &["web"]).status.success());
    config.as_object_mut().unwrap().remove("mirrors");
    fs::write(&path, config.to_string()).unwrap();
    assert_eq!(show(dir, "web", &[])["cards"], json!([]));
    assert!(
        !run(dir, "settle", &["web", "ci", "42", "1"])
            .status
            .success()
    );
    configure(dir, &["ci"]);
    let page = show(dir, "web", &[("ci", json!([]))]);
    assert_eq!(page["cards"][0]["settled"], false);
    assert_eq!(page["cards"][0]["stale"], true);
}

#[test]
fn show_opens_a_config_with_a_non_utf8_filename() {
    use std::ffi::OsStr;
    use std::os::unix::ffi::OsStrExt;

    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();
    configure(dir, &["ci"]);
    let config = dir.join(OsStr::from_bytes(b"project-\xff.json"));
    fs::rename(dir.join("config.json"), &config).unwrap();
    let output = Command::new(env!("CARGO_BIN_EXE_instaade-mirrors"))
        .arg("show")
        .arg(config)
        .arg("web")
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let view: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(view["staleSources"], json!(["ci"]));
}

#[test]
fn regressing_reports_confirm_presence_without_replacing_the_saved_card() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();
    configure(dir, &["ci"]);
    let page = show(dir, "web", &[("ci", json!([job("web", 3, 2)]))]);
    for report in [job("web", 2, 2), job("web", 4, 1)] {
        assert_eq!(show(dir, "web", &[("ci", json!([report]))]), page);
    }
}
