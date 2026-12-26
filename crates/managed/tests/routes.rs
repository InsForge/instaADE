#![cfg(unix)]

use std::{
    io::{ErrorKind, Read},
    os::unix::net::UnixListener,
    time::Duration,
};

use instaade_managed::routes::{Error, Operation::*, Router};
use serde_json::{Value, json};
use tokio::time::advance;

const PROGRESS: &[u8] = br#"{"operation":"reportProgress","message":"building"}"#;
const TTL: Duration = Duration::from_secs(120);

fn adapter() -> (tempfile::TempDir, UnixListener, Router) {
    let dir = tempfile::tempdir().unwrap();
    let socket = dir.path().join("adapter.sock");
    let listener = UnixListener::bind(&socket).unwrap();
    listener.set_nonblocking(true).unwrap();
    let settings = json!({
        "schemaVersion": 1,
        "integrations": [
            {"id":"build","localSocket":socket,"allowedProjectIds":["web"],
             "allowedOperations":["reportProgress"],"requestsPerMinute":1},
            {"id":"release","localSocket":socket,"allowedProjectIds":["mobile"],
             "allowedOperations":["reportResult"],"requestsPerMinute":1}
        ]
    });
    let mut router = Router::from_json(settings.to_string().as_bytes()).unwrap();
    router.rotate("slot", "web", "worker").unwrap();
    (dir, listener, router)
}

fn delivery(listener: &UnixListener) -> Value {
    let mut frame = String::new();
    listener
        .accept()
        .unwrap()
        .0
        .read_to_string(&mut frame)
        .unwrap();
    assert!(frame.ends_with('\n'));
    serde_json::from_str(&frame).unwrap()
}

#[tokio::test(start_paused = true)]
async fn rotation_invalidates_the_old_grant_without_resetting_quota() {
    let (_dir, listener, mut router) = adapter();
    let old = router.grant("slot", "build", ReportProgress, TTL).unwrap();
    router.forward("worker", &old, PROGRESS).await.unwrap();
    assert_eq!(
        delivery(&listener),
        json!({
            "integrationId":"build",
            "context":{"allocationId":"slot","projectId":"web","caller":"worker"},
            "request":{"operation":"reportProgress","message":"building"}
        })
    );
    assert_eq!(
        router.forward("worker", &old, PROGRESS).await,
        Err(Error::RateLimited)
    );
    router.rotate("slot", "web", "worker").unwrap();
    let new = router.grant("slot", "build", ReportProgress, TTL).unwrap();
    assert_eq!(
        router.forward("worker", &new, PROGRESS).await,
        Err(Error::RateLimited)
    );
    advance(Duration::from_secs(60)).await;
    assert_eq!(
        router.forward("worker", &old, PROGRESS).await,
        Err(Error::Denied)
    );
    router.forward("worker", &new, PROGRESS).await.unwrap();
    assert_eq!(delivery(&listener)["integrationId"], "build");
    assert_eq!(listener.accept().unwrap_err().kind(), ErrorKind::WouldBlock);
}

#[tokio::test(start_paused = true)]
async fn rejects_cross_project_calls_forged_context_and_expired_or_revoked_grants() {
    let (_dir, listener, mut router) = adapter();
    assert!(matches!(
        router.grant("slot", "release", ReportResult, TTL),
        Err(Error::Denied)
    ));
    assert!(matches!(
        router.grant("slot", "build", ReportResult, TTL),
        Err(Error::Denied)
    ));
    let grant = router.grant("slot", "build", ReportProgress, TTL).unwrap();
    assert_eq!(
        router.forward("other", &grant, PROGRESS).await,
        Err(Error::Denied)
    );
    for body in [
        r#"{"operation":"reportResult","success":true}"#,
        r#"{"operation":"reportProgress","message":"hi","projectId":"mobile"}"#,
        r#"{"operation":"reportProgress","message":"hi","ticketId":"123"}"#,
        r#"{"operation":"reportProgress","message":42}"#,
        &format!(
            "{}{}",
            " ".repeat(4096),
            std::str::from_utf8(PROGRESS).unwrap()
        ),
    ] {
        assert_eq!(
            router.forward("worker", &grant, body.as_bytes()).await,
            Err(Error::InvalidRequest)
        );
    }
    advance(TTL).await;
    assert_eq!(
        router.forward("worker", &grant, PROGRESS).await,
        Err(Error::Denied)
    );
    let fresh = router.grant("slot", "build", ReportProgress, TTL).unwrap();
    router.revoke("slot");
    assert_eq!(
        router.forward("worker", &fresh, PROGRESS).await,
        Err(Error::Denied)
    );
    assert_eq!(listener.accept().unwrap_err().kind(), ErrorKind::WouldBlock);
}

#[test]
fn settings_fail_closed_before_issuing_grants() {
    let mut router = Router::from_json(br#"{"schemaVersion":1}"#).unwrap();
    router.rotate("slot", "web", "worker").unwrap();
    assert!(matches!(
        router.grant("slot", "build", ReportProgress, TTL),
        Err(Error::Denied)
    ));
    for settings in [
        r#"{"schemaVersion":2}"#,
        r#"{"schemaVersion":1,"integrations":[{"id":"build","localSocket":"/tmp/local","requestsPerMinute":0}]}"#,
        r#"{"schemaVersion":1,"integrations":[{"id":"build","localSocket":"/tmp/local","requestsPerMinute":1,"apiKey":"inline"}]}"#,
        r#"{"schemaVersion":1,"integrations":[{"id":"build","localSocket":"/tmp/local","requestsPerMinute":1,"allowedOperations":["shell"]}]}"#,
    ] {
        assert!(matches!(
            Router::from_json(settings.as_bytes()),
            Err(Error::InvalidSettings)
        ));
    }
}

#[tokio::test]
async fn rejected_rotation_preserves_the_active_grant() {
    let (_dir, listener, mut router) = adapter();
    let grant = router.grant("slot", "build", ReportProgress, TTL).unwrap();
    assert_eq!(router.rotate("slot", "mobile", " "), Err(Error::Denied));
    router.forward("worker", &grant, PROGRESS).await.unwrap();
    assert_eq!(delivery(&listener)["context"]["projectId"], "web");
}

#[tokio::test]
async fn backpressure_preserves_the_complete_frame_and_charges_once() {
    let (_dir, listener, mut router) = adapter();
    let caller = "x".repeat(2 * 1024 * 1024);
    router.rotate("slot", "web", &caller).unwrap();
    let grant = router.grant("slot", "build", ReportProgress, TTL).unwrap();
    listener.set_nonblocking(false).unwrap();
    let reader = std::thread::spawn(move || delivery(&listener));
    router.forward(&caller, &grant, PROGRESS).await.unwrap();
    let frame = reader.join().unwrap();
    assert_eq!(
        frame["context"]["caller"].as_str().unwrap().len(),
        caller.len()
    );
    assert_eq!(frame["request"]["message"], "building");
    assert_eq!(
        router.forward(&caller, &grant, PROGRESS).await,
        Err(Error::RateLimited)
    );
}
