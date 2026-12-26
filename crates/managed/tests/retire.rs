use serde_json::{Value, json};
use std::{
    io::{ErrorKind, Write},
    net::TcpListener,
    process::{Command, Output, Stdio},
    time::SystemTime,
};

fn run(config: Value, evidence: Value) -> Output {
    let provider = TcpListener::bind("127.0.0.1:0").unwrap();
    provider.set_nonblocking(true).unwrap();
    let mut file = tempfile::NamedTempFile::new().unwrap();
    write!(file, "{config}").unwrap();
    let mut child = Command::new(env!("CARGO_BIN_EXE_instaade-retire"))
        .arg("preview")
        .arg(file.path())
        .env(
            "INSTABOX_API_URL",
            format!("http://{}", provider.local_addr().unwrap()),
        )
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    write!(child.stdin.take().unwrap(), "{evidence}").unwrap();
    let output = child.wait_with_output().unwrap();
    assert_eq!(provider.accept().unwrap_err().kind(), ErrorKind::WouldBlock);
    output
}

fn settings() -> Value {
    json!({"schemaVersion":1,"accountId":"a","orgId":"o",
        "retention":{"minIdleSeconds":600,"excludedMachineIds":["keep"]}})
}

fn machine(id: &str) -> Value {
    let now = SystemTime::now()
        .duration_since(SystemTime::UNIX_EPOCH)
        .unwrap()
        .as_secs();
    json!({
        "machineId":id,"accountId":"a","orgId":"o","sleepRevision":7,
        "parkedAt":now-600,"observedAt":now,"excluded":false,"pendingOperations":false,
        "provider":{"accountId":"a","orgId":"o","machineId":id,"state":"suspended","revision":7,"observedAt":now},
        "checkout":{"machineId":id,"sleepRevision":7,"worktreesClean":true,"allPushed":true,"noStashes":true},
        "root":{"settled":true,"idle":true,"unanswered":false,"children":[],
            "links":[{"id":"repo#42","state":"merged","verifiedAt":now}]}
    })
}

fn preview(evidence: Value) -> Value {
    let output = run(settings(), evidence);
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    serde_json::from_slice(&output.stdout).unwrap()
}

#[test]
fn preview_never_contacts_provider_and_collects_independent_holds() {
    let mut dirty = machine("dirty");
    dirty["checkout"]["worktreesClean"] = json!(false);
    dirty["checkout"]["allPushed"] = json!(false);
    dirty["checkout"]["noStashes"] = json!(false);
    let mut child = machine("child");
    let mut nested = child["root"].clone();
    nested["idle"] = json!(false);
    nested["unanswered"] = json!(true);
    child["root"]["children"] = json!([nested]);
    let rows = preview(json!([machine("ready"), dirty, child]));
    assert_eq!(rows[0]["candidate"], json!(true));
    assert_eq!(
        rows[1]["holds"],
        json!([
            "dirty or uninspected worktrees",
            "unpushed or unverified commits",
            "stashes present or unchecked"
        ])
    );
    assert_eq!(
        rows[2]["holds"],
        json!([
            "root.children[0]: active or unknown work",
            "root.children[0]: unanswered work or unknown questions",
            "root.children[0].links[0]: missing or duplicate link identity"
        ])
    );
    assert_eq!(rows[1]["candidate"], false);
    assert_eq!(rows[2]["candidate"], false);
}

#[test]
fn a_new_sleep_or_reopened_review_invalidates_previous_evidence() {
    let mut m = machine("web");
    assert_eq!(preview(json!([m]))[0]["candidate"], true);
    let mut stale = m.clone();
    stale["root"]["links"][0]["verifiedAt"] = json!(m["observedAt"].as_u64().unwrap() - 301);
    assert_eq!(
        preview(json!([stale]))[0]["holds"],
        json!(["root.links[0]: missing, stale or future verification"])
    );
    let mut recent = m.clone();
    recent["parkedAt"] = json!(m["observedAt"].as_u64().unwrap() - 10);
    let mut waking = m.clone();
    waking["provider"]["desiredState"] = json!("running");
    let rows = preview(json!([recent]));
    assert_eq!(rows[0]["holds"], json!(["minimum idle time unconfirmed"]));
    assert_eq!(
        preview(json!([waking]))[0]["holds"],
        json!(["provider does not confirm this sleep"])
    );
    m["provider"]["revision"] = json!(9);
    m["sleepRevision"] = json!(9);
    assert_eq!(
        preview(json!([m]))[0]["holds"],
        json!(["checkout proof belongs to another machine or sleep"])
    );
    m["checkout"]["sleepRevision"] = json!(9);
    m["root"]["links"][0]["state"] = json!("open");
    assert_eq!(
        preview(json!([m]))[0]["holds"],
        json!(["root.links[0]: open or unknown status"])
    );
}

#[test]
fn unknown_work_foreign_ownership_and_either_exclusion_block_candidates() {
    let mut batch = vec![machine("keep")];
    let stale = batch[0]["observedAt"].as_u64().unwrap() - 301;
    for (path, value) in [
        ("/provider/observedAt", json!(stale)),
        ("/observedAt", json!(stale)),
        ("/checkout/machineId", json!("foreign")),
        ("/provider/machineId", json!("foreign")),
        ("/root/settled", json!(false)),
        ("/root/idle", json!(false)),
        ("/root/unanswered", json!(true)),
        ("/checkout/worktreesClean", Value::Null),
        ("/checkout/allPushed", Value::Null),
        ("/checkout/noStashes", Value::Null),
        ("/pendingOperations", json!(true)),
        ("/excluded", Value::Null),
        ("/excluded", json!(true)),
        ("/accountId", json!("other")),
        ("/provider/orgId", json!("other")),
        ("/provider/state", json!("running")),
        ("/provider/revision", json!(8)),
        ("/pendingOperations", Value::Null),
        ("/checkout", Value::Null),
        ("/root/settled", Value::Null),
        ("/root/children", Value::Null),
        ("/root/links", Value::Null),
        ("/root/links/0/verifiedAt", json!(1)),
        ("/root/links/0/verifiedAt", json!(u64::MAX)),
        ("/observedAt", Value::Null),
        ("/provider/observedAt", Value::Null),
        ("/parkedAt", json!(u64::MAX)),
    ] {
        let mut m = machine(&batch.len().to_string());
        *m.pointer_mut(path).unwrap() = value;
        batch.push(m);
    }
    let rows = preview(json!(batch));
    assert_eq!(rows.as_array().unwrap().len(), batch.len());
    for row in rows.as_array().unwrap() {
        assert_eq!(row["candidate"], false, "{row}");
        assert!(!row["holds"].as_array().unwrap().is_empty());
    }
}

#[test]
fn rejects_invalid_policy_and_ambiguous_inventory_without_partial_output() {
    for invalid in [
        json!({}),
        json!({"minIdleSeconds":0}),
        json!({"minIdleSeconds":1.5}),
        json!({"minIdleSeconds":1,"allowUnknown":true}),
    ] {
        let mut config = settings();
        config["retention"] = invalid;
        let result = run(config, json!([]));
        assert!(!result.status.success() && result.stdout.is_empty());
    }
    let result = run(settings(), json!([machine("web"), machine("web")]));
    assert!(!result.status.success() && result.stdout.is_empty());
}

#[cfg(unix)]
mod apply {
    use super::*;
    use std::{
        fs,
        io::{BufRead, BufReader},
        os::unix::{
            fs::PermissionsExt,
            net::{UnixListener, UnixStream},
        },
        thread,
    };

    struct Case {
        dir: tempfile::TempDir,
        snapshot: Value,
        scope: Value,
        config: Value,
    }

    impl Case {
        fn new() -> Self {
            let dir = tempfile::tempdir_in("/tmp").unwrap();
            fs::set_permissions(dir.path(), fs::Permissions::from_mode(0o700)).unwrap();
            let snapshot = json!([machine("m1")]);
            let row = &preview(snapshot.clone())[0];
            let scope = json!({"accountId":"a","orgId":"o","machineId":"m1",
                "sleepRevision":7,"reportId":row["reportId"]});
            let mut config = settings();
            config["retention"]["allowApply"] = json!(true);
            config["retention"]["stateDir"] = json!(dir.path());
            Self {
                dir,
                snapshot,
                scope,
                config,
            }
        }

        fn run(&self, replies: Vec<Value>) -> (Output, Vec<Value>) {
            let path = self.dir.path().join("retire.sock");
            let listener = UnixListener::bind(&path).unwrap();
            let server = thread::spawn(move || {
                let mut stream = BufReader::new(listener.accept().unwrap().0);
                let mut requests = Vec::new();
                let mut replies = replies.into_iter();
                loop {
                    let mut line = String::new();
                    if stream.read_line(&mut line).unwrap() == 0 {
                        break;
                    }
                    requests.push(serde_json::from_str(&line).unwrap());
                    let Some(mut reply) = replies.next() else {
                        break;
                    };
                    if let Some(evidence) = reply.get_mut("evidence") {
                        let time = machine("clock")["observedAt"].clone();
                        for path in [
                            "/observedAt",
                            "/provider/observedAt",
                            "/root/links/0/verifiedAt",
                        ] {
                            let timestamp = evidence.pointer_mut(path).unwrap();
                            if *timestamp == "now" {
                                *timestamp = time.clone();
                            }
                        }
                    }
                    writeln!(stream.get_mut(), "{reply}").unwrap();
                }
                requests
            });
            let config = self.dir.path().join("config");
            fs::write(&config, self.config.to_string()).unwrap();
            let mut child = Command::new(env!("CARGO_BIN_EXE_instaade-retire"))
                .arg("apply")
                .arg(config)
                .arg("--confirm")
                .arg(self.scope["reportId"].as_str().unwrap())
                .args(["m1", "7"])
                .stdin(Stdio::piped())
                .stdout(Stdio::piped())
                .stderr(Stdio::piped())
                .spawn()
                .unwrap();
            let _ = write!(child.stdin.take().unwrap(), "{}", self.snapshot);
            let output = child.wait_with_output().unwrap();
            drop(UnixStream::connect(&path));
            let requests = server.join().unwrap();
            fs::remove_file(path).unwrap();
            (output, requests)
        }

        fn approval(&self) -> Value {
            let mut evidence = self.snapshot[0].clone();
            evidence["observedAt"] = json!("now");
            evidence["provider"]["observedAt"] = json!("now");
            evidence["root"]["links"][0]["verifiedAt"] = json!("now");
            json!({"status":"approvedAndFenced","scope":self.scope,
                "operatorId":"alex","evidence":evidence})
        }

        fn record(&self) -> Value {
            let file = fs::read_dir(self.dir.path())
                .unwrap()
                .map(|e| e.unwrap().path())
                .find(|p| p.extension().is_some_and(|ext| ext == "json"))
                .unwrap();
            serde_json::from_slice(&fs::read(file).unwrap()).unwrap()
        }
    }

    #[test]
    fn disabled_or_changed_snapshot_never_reaches_adapter() {
        let mut case = Case::new();
        case.config["retention"]
            .as_object_mut()
            .unwrap()
            .remove("allowApply");
        let (output, requests) = case.run(vec![]);
        assert!(!output.status.success() && requests.is_empty());
        case.config["retention"]["allowApply"] = json!(true);
        case.snapshot[0]["root"]["links"][0]["id"] = json!("other#51");
        let (output, requests) = case.run(vec![]);
        assert!(!output.status.success() && requests.is_empty());
    }

    #[test]
    fn refuses_resume_replacement_new_sleep_and_unscoped_or_unfenced_approval() {
        let case = Case::new();
        let mut replacement = case.approval()["evidence"].clone();
        replacement["machineId"] = json!("m2");
        replacement["provider"]["machineId"] = json!("m2");
        replacement["checkout"]["machineId"] = json!("m2");
        let mut reparked = case.approval()["evidence"].clone();
        for path in [
            "/sleepRevision",
            "/provider/revision",
            "/checkout/sleepRevision",
        ] {
            *reparked.pointer_mut(path).unwrap() = json!(8);
        }
        for (path, value) in [
            ("/evidence/provider/state", json!("running")),
            ("/evidence", replacement),
            ("/evidence", reparked),
            ("/evidence/root/links/0/state", json!("open")),
            ("/evidence/pendingOperations", json!(true)),
            ("/scope/reportId", json!("other")),
            ("/operatorId", json!("")),
            ("/status", json!("managedWritersOnly")),
        ] {
            let mut reply = case.approval();
            *reply.pointer_mut(path).unwrap() = value;
            let (output, requests) = case.run(vec![reply]);
            assert!(
                !output.status.success() && output.stdout.is_empty(),
                "{path}"
            );
            assert_eq!(
                requests,
                [json!({"action":"authorizeAndFence","scope":case.scope})]
            );
        }
    }

    #[test]
    fn cached_observations_cannot_authorize_retirement_even_within_five_minutes() {
        let case = Case::new();
        let cached = json!(case.snapshot[0]["observedAt"].as_u64().unwrap() - 60);
        let mut child = case.snapshot[0]["root"].clone();
        child["links"][0]["id"] = json!("other#51");
        child["links"][0]["verifiedAt"] = cached.clone();
        for (path, value) in [
            ("/observedAt", cached.clone()),
            ("/provider/observedAt", cached.clone()),
            ("/root/links/0/verifiedAt", cached),
            ("/root/children", json!([child])),
        ] {
            let mut reply = case.approval();
            *reply["evidence"].pointer_mut(path).unwrap() = value;
            let (output, requests) = case.run(vec![reply]);
            assert!(
                !output.status.success() && output.stdout.is_empty(),
                "{path}"
            );
            assert_eq!(
                requests,
                [json!({"action":"authorizeAndFence","scope":case.scope})],
                "{path}"
            );
            assert!(!fs::read_dir(case.dir.path()).unwrap().any(|entry| {
                entry
                    .unwrap()
                    .path()
                    .extension()
                    .is_some_and(|ext| ext == "json")
            }));
        }
    }

    #[test]
    fn confirmed_absence_completes_the_approved_operation() {
        let case = Case::new();
        let (output, requests) = case.run(vec![
            case.approval(),
            json!({"status":"absent","scope":case.scope}),
        ]);
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        assert_eq!(
            requests,
            [
                json!({"action":"authorizeAndFence","scope":case.scope}),
                json!({"action":"deleteAndConfirmAbsence","scope":case.scope})
            ]
        );
        let receipt = case.record();
        assert_eq!(receipt["scope"], case.scope);
        assert!(receipt["absenceConfirmedAt"].is_u64());
        assert_eq!(
            serde_json::from_slice::<Value>(&output.stdout).unwrap(),
            receipt
        );
    }

    #[test]
    fn interrupted_delete_only_reconciles_original_intent_and_replays_receipt() {
        let mut case = Case::new();
        let (output, requests) = case.run(vec![case.approval()]);
        assert!(!output.status.success() && output.stdout.is_empty());
        assert_eq!(
            requests,
            [
                json!({"action":"authorizeAndFence","scope":case.scope}),
                json!({"action":"deleteAndConfirmAbsence","scope":case.scope})
            ]
        );
        let intent = case.record();
        assert_eq!(intent["scope"], case.scope);
        assert!(intent.get("absenceConfirmedAt").is_none());
        let original = case.scope.clone();
        case.scope["reportId"] = json!("different");
        let (output, requests) = case.run(vec![]);
        assert!(!output.status.success() && requests.is_empty());
        case.scope = original;
        case.config["retention"]["allowApply"] = json!(false);
        case.snapshot = json!([machine("m2")]);
        let mut wrong = case.scope.clone();
        wrong["machineId"] = json!("m2");
        let (output, requests) = case.run(vec![json!({"status":"absent","scope":wrong})]);
        assert!(!output.status.success());
        assert_eq!(
            requests,
            [json!({"action":"confirmAbsence","scope":case.scope})]
        );
        assert_eq!(case.record(), intent);
        let (output, requests) = case.run(vec![json!({"status":"absent","scope":case.scope})]);
        assert!(output.status.success());
        assert_eq!(
            requests,
            [json!({"action":"confirmAbsence","scope":case.scope})]
        );
        let receipt = case.record();
        assert_eq!(receipt["scope"], case.scope);
        assert_eq!(receipt["operatorId"], "alex");
        assert!(receipt["absenceConfirmedAt"].is_u64());
        let (replay, requests) = case.run(vec![]);
        assert!(replay.status.success() && requests.is_empty());
        assert_eq!(replay.stdout, output.stdout);
        assert_eq!(
            serde_json::from_slice::<Value>(&output.stdout).unwrap(),
            receipt
        );
    }
}
