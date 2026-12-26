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
    nested["links"] = json!([]);
    nested["idle"] = json!(false);
    nested["unanswered"] = json!(true);
    child["root"]["children"] = json!([nested]);
    let mut repeated = machine("repeated");
    let thread = repeated["root"].clone();
    repeated["root"]["children"] = json!([thread, thread]);
    let rows = preview(json!([
        machine("ready"),
        dirty,
        child,
        repeated,
        machine("another")
    ]));
    assert_eq!(rows[3]["candidate"], false);
    assert_eq!(
        rows[3]["holds"],
        json!([
            "root.children[0].links[0]: missing or duplicate link identity",
            "root.children[1].links[0]: missing or duplicate link identity"
        ])
    );
    assert_eq!(rows[4]["candidate"], true);
    assert_eq!(
        rows[0],
        json!({"machineId":"ready","candidate":true,"holds":[]})
    );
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
            "root.children[0]: unanswered work or unknown questions"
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
