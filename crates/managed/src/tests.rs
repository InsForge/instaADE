use super::*;
use std::os::unix::fs::symlink;
use wiremock::matchers::{header, method, path, query_param};
use wiremock::{Mock, MockServer, ResponseTemplate};

fn config() -> Value {
    json!({"schemaVersion":1,"accountId":"42","orgId":"team","credentialRef":"instabox-inventory"})
}

async fn inventory(dir: &Path, config: Value, server: &MockServer) -> Result<Value, &'static str> {
    let path = dir.join("config.json");
    fs::write(&path, config.to_string()).unwrap();
    run(
        &["inventory".into(), "--config".into(), path.into()],
        Some(dir.into()),
        server.uri().parse().unwrap(),
    )
    .await
}

#[tokio::test]
async fn inventory_scopes_the_desktop_list_and_discards_partial_reads() {
    let server = MockServer::start().await;
    let dir = tempfile::tempdir().unwrap();
    let key = dir.path().join(CREDENTIAL);
    fs::write(&key, "read-only\n").unwrap();
    Mock::given(method("GET"))
        .and(path("/v1/me"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "userId":42,"login":"user","org":{"id":"team"}
        })))
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path("/v1/templates"))
        .and(header("Authorization", "Bearer no-templates"))
        .respond_with(ResponseTemplate::new(403))
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path("/v1/templates"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "templates":[{"id":"minimal","os":"linux"},{"id":"mac","os":"macos"},
                         {"id":"pooled","os":"linux","pool":"gpu"}]
        })))
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path("/v1/machines"))
        .and(header("Authorization", "Bearer empty"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({"machines":[]})))
        .mount(&server)
        .await;
    let machine = |id: &str, org: &str, template: &str, metadata: Value| {
        json!({
            "id":id,"name":id,"state":"running","orgId":org,"metadata":metadata,
            "template":{"id":template},"spec":{"vcpus":2,"memMiB":4096}
        })
    };
    Mock::given(method("GET"))
        .and(path("/v1/machines"))
        .and(query_param("cursor", "next"))
        .and(header("Authorization", "Bearer read-only"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "machines":[machine("second","team","retired",json!({}))]
        })))
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path("/v1/machines"))
        .and(query_param("cursor", "next"))
        .respond_with(ResponseTemplate::new(403))
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path("/v1/machines"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "machines":[
                machine("first","team","minimal",json!({"note":"private"})),
                machine("other","elsewhere","minimal",json!({})),
                machine("no-org","","minimal",json!({})),
                machine("mac","team","mac",json!({})),
                machine("gpu","team","pooled",json!({})),
                machine("provider","team","minimal",json!({"instabox-role":"amp-orb-provider"})),
                machine("orb","team","minimal",json!({"instabox-role":"amp-orb"})),
                machine("reserved","team","minimal",json!({"instabox-role":""}))
            ],"nextCursor":"next"
        })))
        .mount(&server)
        .await;
    let desktop = Client::new(
        server.uri().parse().unwrap(),
        Arc::new(Key("read-only".into())),
    );
    let list = desktop.machines().await.unwrap();
    let templates = desktop.templates().await.unwrap();
    let visible = instabox_api::visible_machines(&list, &templates, Some("team"));
    assert_eq!(
        visible.iter().map(|m| m.id.as_str()).collect::<Vec<_>>(),
        ["first", "provider", "orb", "reserved", "second"]
    );
    let ordinary: Vec<_> = visible
        .into_iter()
        .filter(|m| !m.metadata.contains_key("instabox-role"))
        .map(|m| json!({"id":m.id,"name":m.name,"state":m.state}))
        .collect();
    assert_eq!(
        inventory(dir.path(), config(), &server).await.unwrap(),
        json!({"accountId":"42","orgId":"team","machines":ordinary})
    );
    fs::write(&key, "empty").unwrap();
    assert_eq!(
        inventory(dir.path(), config(), &server).await.unwrap(),
        json!({"accountId":"42","orgId":"team","machines":[]})
    );
    fs::write(&key, "no-templates").unwrap();
    assert_eq!(
        inventory(dir.path(), config(), &server).await,
        Err("Cannot list templates")
    );
    fs::write(key, "denied").unwrap();
    assert_eq!(
        inventory(dir.path(), config(), &server).await,
        Err("Cannot list sandboxes")
    );
}

#[tokio::test]
async fn mismatched_or_missing_identity_never_lists_machines() {
    let server = MockServer::start().await;
    let dir = tempfile::tempdir().unwrap();
    Mock::given(path("/v1/machines"))
        .respond_with(ResponseTemplate::new(200))
        .expect(0)
        .mount(&server)
        .await;
    for (key, user, org) in [
        ("account", 43, Some("team")),
        ("org", 42, Some("other")),
        ("missing", 42, None),
    ] {
        fs::write(dir.path().join(CREDENTIAL), key).unwrap();
        Mock::given(path("/v1/me"))
            .and(header("Authorization", format!("Bearer {key}")))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "userId":user,"login":"user","org":org.map(|id|json!({"id":id}))
            })))
            .mount(&server)
            .await;
        assert_eq!(
            inventory(dir.path(), config(), &server).await,
            Err("Inventory account or organization mismatch")
        );
    }
}

#[tokio::test]
async fn invalid_settings_and_credential_paths_fail_before_network_access() {
    let server = MockServer::start().await;
    let dir = tempfile::tempdir().unwrap();
    let key = dir.path().join(CREDENTIAL);
    fs::write(&key, "read-only").unwrap();
    for (field, value) in [
        ("schemaVersion", json!(2)),
        ("accountId", json!("")),
        ("orgId", json!(" ")),
        ("credentialRef", json!("../key")),
        ("credentialRef", json!("another")),
        ("apiKey", json!("private")),
    ] {
        let mut settings = config();
        settings[field] = value;
        assert_eq!(
            inventory(dir.path(), settings, &server).await,
            Err("Invalid inventory config")
        );
    }
    fs::remove_file(&key).unwrap();
    let invalid = Err("Missing or invalid inventory credential");
    assert_eq!(inventory(dir.path(), config(), &server).await, invalid);
    let outside = tempfile::NamedTempFile::new().unwrap();
    fs::write(outside.path(), "outside").unwrap();
    symlink(outside.path(), &key).unwrap();
    assert_eq!(inventory(dir.path(), config(), &server).await, invalid);
    assert!(server.received_requests().await.unwrap().is_empty());
}
