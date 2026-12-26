use serde_json::{Value, json};
use std::{
    fs,
    io::Write,
    path::Path,
    process::{Command, Stdio},
};

fn invoke(config: &Path, observation: Option<&Value>) -> Result<Value, String> {
    let mut child = Command::new(env!("CARGO_BIN_EXE_instaade-links"))
        .arg(if observation.is_some() {
            "observe"
        } else {
            "show"
        })
        .arg(config)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    if let Some(item) = observation {
        child
            .stdin
            .take()
            .unwrap()
            .write_all(item.to_string().as_bytes())
            .unwrap();
    }
    let output = child.wait_with_output().unwrap();
    if !output.status.success() {
        return Err(String::from_utf8(output.stderr).unwrap());
    }
    Ok(serde_json::from_slice(&output.stdout).unwrap())
}

fn workspace(path: &Path, repo: &str) -> (Value, Value) {
    let scope = json!({"accountId":"a","orgId":"o","projectId":"p","rootId":repo});
    let config = json!({"schemaVersion":1,"scope":scope,"repositoryId":repo,
        "links":{"allowedOrigins":["https://forge.example"]}});
    fs::write(path, config.to_string()).unwrap();
    let item = json!({"scope":scope,"repositoryId":repo,"issueId":"7","branch":"fix",
        "changeRequestId":"9","head":"a","observedAt":"2026-01-01T00:00:00Z",
        "issueUrl":format!("https://forge.example/{repo}/issues/7"),
        "changeRequestUrl":format!("https://forge.example/{repo}/pull/9"),
        "review":{"commit":"a","result":"approved"}});
    (config, item)
}

#[test]
fn reconnect_keeps_same_number_in_separate_repositories() {
    let dir = tempfile::tempdir().unwrap();
    let left = dir.path().join("left.json");
    let right = dir.path().join("right.json");
    let (mut config, a) = workspace(&left, "one");
    let (_, b) = workspace(&right, "two");
    let mut wrong_repo = b.clone();
    wrong_repo["scope"] = a["scope"].clone();
    wrong_repo["observedAt"] = json!("2026-01-02T00:00:00Z");
    assert!(invoke(&left, Some(&wrong_repo)).is_err());

    config.as_object_mut().unwrap().remove("repositoryId");
    fs::write(&left, config.to_string()).unwrap();
    invoke(&left, Some(&a)).unwrap();
    assert!(invoke(&left, Some(&wrong_repo)).is_err());
    invoke(&right, Some(&b)).unwrap();
    for (path, item) in [(&left, a), (&right, b)] {
        let view = invoke(path, None).unwrap();
        assert_eq!(view["freshness"], "lastKnown");
        let mut expected = item;
        expected["review"] = Value::Null;
        assert_eq!(view["observation"], expected);
    }
    config["scope"]["orgId"] = json!("another");
    fs::write(&left, config.to_string()).unwrap();
    assert!(invoke(&left, None).is_err());
}

#[test]
fn force_push_and_offline_reads_cannot_reuse_an_approval() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("root.json");
    let (_, mut item) = workspace(&path, "one");
    item["head"] = json!("old");
    let first = invoke(&path, Some(&item)).unwrap();
    assert_eq!(first["observation"]["review"], Value::Null);
    item["head"] = json!("a");
    item["observedAt"] = json!("2026-01-02T00:00:00Z");
    let approved = invoke(&path, Some(&item)).unwrap();
    assert_eq!(approved["observation"]["review"], item["review"]);
    assert_eq!(
        invoke(&path, None).unwrap()["observation"]["review"],
        Value::Null
    );
    let mut pushed = item.clone();
    pushed["head"] = json!("b");
    pushed["observedAt"] = json!("2026-01-03T00:00:00Z");
    assert_eq!(
        invoke(&path, Some(&pushed)).unwrap()["observation"]["review"],
        Value::Null
    );
    assert!(invoke(&path, Some(&item)).is_err());
    let offline = invoke(&path, None).unwrap();
    assert_eq!(offline["observation"]["head"], "b");
    assert_eq!(offline["observation"]["review"], Value::Null);
}

#[test]
fn enforce_origin_policy_on_input_and_after_revocation() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("root.json");
    let (mut config, mut item) = workspace(&path, "one");
    for (n, url) in [
        "http://forge.example/x",
        "https://forge.example.evil.test/x",
        "https://forge.example:8443/x",
        "https://user@forge.example/x",
    ]
    .iter()
    .enumerate()
    {
        item["observedAt"] = json!(format!("2026-01-01T00:00:0{n}Z"));
        item["issueUrl"] = json!(url);
        let view = invoke(&path, Some(&item)).unwrap();
        assert_eq!(view["observation"]["issueUrl"], Value::Null);
        assert_eq!(
            view["observation"]["changeRequestUrl"],
            item["changeRequestUrl"]
        );
    }
    config["links"]["allowedOrigins"] = json!([]);
    fs::write(&path, config.to_string()).unwrap();
    let view = invoke(&path, None).unwrap();
    assert_eq!(view["observation"]["changeRequestUrl"], Value::Null);
    assert_eq!(view["observation"]["changeRequestId"], "9");
}
