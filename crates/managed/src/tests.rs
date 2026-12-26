use super::*;
use std::os::unix::fs::PermissionsExt;
use tempfile::TempDir;
use wiremock::matchers::{header, method, path};
use wiremock::{Mock, MockServer, ResponseTemplate};

struct Fixture {
    dir: TempDir,
    api: MockServer,
    config: Value,
}

impl Fixture {
    async fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        fs::write(dir.path().join(CREDENTIAL), "write-key\n").unwrap();
        let config = json!({
            "schemaVersion":1,"accountId":"42","orgId":"team","credentialRef":"instabox-prepare",
            "guest":{"version":"0.1.11-nightly.20261118.4903","artifactDigest":format!("sha256:{}", "a".repeat(64)), "port":3773}
        });
        Self {
            dir,
            api: MockServer::start().await,
            config,
        }
    }

    async fn get(&self, url: &str, body: Value) {
        Mock::given(method("GET"))
            .and(path(url))
            .and(header("Authorization", "Bearer write-key"))
            .respond_with(ResponseTemplate::new(200).set_body_json(body))
            .mount(&self.api)
            .await;
    }

    async fn sandbox(&self, machine: Value) {
        self.get("/v1/me", json!({"userId":42,"org":{"id":"team"}}))
            .await;
        self.get("/v1/machines/m1", machine).await;
        self.get(
            "/v1/templates",
            json!({"templates":[{"id":"minimal","os":"linux"}]}),
        )
        .await;
    }

    async fn run(&self) -> Result<Value, &'static str> {
        let file = self.dir.path().join("config");
        fs::write(&file, self.config.to_string()).unwrap();
        run(
            &[
                "prepare".into(),
                "--config".into(),
                file.into(),
                "m1".into(),
            ],
            Some(self.dir.path()),
            Url::parse(&self.api.uri()).unwrap(),
            &self.dir.path().join("ssh"),
        )
        .await
    }
}

fn running() -> Value {
    json!({"id":"m1","orgId":"team","state":"running","template":{"id":"minimal"},"metadata":{}})
}

#[tokio::test]
async fn invalid_pins_and_inventory_credentials_never_reach_the_api() {
    let mut f = Fixture::new().await;
    let valid = f.config.clone();
    for (field, value) in [
        ("/credentialRef", json!("instabox-inventory")),
        ("/credentialRef", json!("../instabox-prepare")),
        ("/guest/port", json!(0)),
        ("/guest/port", json!(65536)),
        ("/guest/version", json!("1.2.3;exit")),
        (
            "/guest/artifactDigest",
            json!(format!("sha256:{}", "g".repeat(64))),
        ),
        (
            "/guest/artifactDigest",
            json!(format!("sha256:{}", "a".repeat(63))),
        ),
    ] {
        f.config = valid.clone();
        *f.config.pointer_mut(field).unwrap() = value;
        assert_eq!(f.run().await, Err(INVALID));
    }
    f.config = valid;
    let key = f.dir.path().join(CREDENTIAL);
    fs::rename(&key, f.dir.path().join("instabox-inventory")).unwrap();
    std::os::unix::fs::symlink("instabox-inventory", &key).unwrap();
    assert_eq!(f.run().await, Err("Missing or invalid prepare credential"));
    assert!(f.api.received_requests().await.unwrap().is_empty());
}

#[tokio::test]
async fn mismatched_identity_stops_before_machine_lookup() {
    let f = Fixture::new().await;
    for (user, org) in [(42, "other"), (43, "team")] {
        f.api.reset().await;
        f.get("/v1/me", json!({"userId":user,"org":{"id":org}}))
            .await;
        assert_eq!(
            f.run().await,
            Err("Prepare account or organization mismatch")
        );
        assert_eq!(f.api.received_requests().await.unwrap().len(), 1);
    }
}

#[tokio::test]
async fn out_of_scope_sandboxes_never_receive_an_ssh_token() {
    let f = Fixture::new().await;
    for (field, value) in [
        ("metadata", json!({"instabox-role":"amp-orb"})),
        ("metadata", json!({"instabox-role":"amp-orb-provider"})),
        ("metadata", json!({"instabox-role":""})),
        ("orgId", json!("other")),
        ("id", json!("m2")),
        ("state", json!("suspended")),
        ("desiredState", json!("stopped")),
    ] {
        f.api.reset().await;
        let mut machine = running();
        machine[field] = value;
        f.sandbox(machine).await;
        assert_eq!(
            f.run().await,
            Err("Sandbox is outside prepare scope or not running")
        );
        assert!(
            f.api
                .received_requests()
                .await
                .unwrap()
                .iter()
                .all(|r| r.method == "GET")
        );
    }
}

#[tokio::test]
async fn authenticated_prepare_requires_ready_and_successful_exit() {
    let mut f = Fixture::new().await;
    f.sandbox(running()).await;
    Mock::given(method("POST"))
        .and(path("/v1/machines/m1/ssh-tokens"))
        .and(header("Authorization", "Bearer write-key"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "host":"ssh.example.test","port":2222,"token":"ibssh_private"
        })))
        .mount(&f.api)
        .await;
    let ssh = f.dir.path().join("ssh");
    fs::write(
        &ssh,
        r#"#!/bin/bash
set -eu
for arg; do [[ $arg != *ibssh_private* && $arg != *write-key* ]]; done
[[ $1 == -F && $(stat -c %a "$2") == 600 ]]
[[ $(cat "$2") == 'User ibssh_private' ]]
shift 2
while [[ $1 == -o* || $1 == -T ]]; do
    if [[ $1 == -oStrictHostKeyChecking=yes ]]; then strict=yes; fi
    shift
done
[[ $strict == yes && $1 == -p && $2 == 2222 && $3 == ssh.example.test ]]
shift 3
[[ $# == 6 && $1 == bash && $2 == -s && $3 == -- && $4 == 0.1.11-nightly.20261118.4903 ]]
[[ $5 =~ ^a{64}$ && $6 == $(cat "$0.port") ]]
read -r line
cat >/dev/null
echo ibssh_private >&2
case $(cat "$0.mode") in
    failed) echo ready; exit 1 ;;
    incomplete) echo ibssh_private ;;
    success) echo ready ;;
esac
"#,
    )
    .unwrap();
    fs::set_permissions(&ssh, fs::Permissions::from_mode(0o700)).unwrap();
    for (mode, port) in [
        ("success", 1),
        ("success", 65535),
        ("failed", 3773),
        ("incomplete", 3773),
    ] {
        fs::write(ssh.with_extension("mode"), mode).unwrap();
        fs::write(ssh.with_extension("port"), port.to_string()).unwrap();
        f.config["guest"]["port"] = json!(port);
        let result = f.run().await;
        if mode == "success" {
            assert_eq!(
                result,
                Ok(
                    json!({"machineId":"m1","version":"0.1.11-nightly.20261118.4903","port":port,"status":"ready"})
                )
            );
        } else {
            assert_eq!(result, Err("Guest preparation failed"));
        }
    }
}
