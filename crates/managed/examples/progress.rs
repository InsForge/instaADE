use std::{
    io::{Read, stdin},
    os::unix::net::UnixListener,
    time::Duration,
};

use instaade_managed::routes::{Operation, Router};
use serde_json::json;

#[tokio::main(flavor = "current_thread")]
async fn main() -> Result<(), instaade_managed::routes::Error> {
    let dir = tempfile::tempdir().unwrap();
    let socket = dir.path().join("build.sock");
    let adapter = UnixListener::bind(&socket).unwrap();
    let settings = json!({
        "schemaVersion": 1,
        "integrations": [{
            "id": "build",
            "localSocket": socket,
            "allowedProjectIds": ["web"],
            "allowedOperations": ["reportProgress"],
            "requestsPerMinute": 10
        }]
    });
    let mut router = Router::from_json(settings.to_string().as_bytes()).unwrap();
    router.rotate("slot-1", "web", "worker").unwrap();
    let grant = router
        .grant(
            "slot-1",
            "build",
            Operation::ReportProgress,
            Duration::from_secs(60),
        )
        .unwrap();

    let mut request = Vec::new();
    stdin().take(4097).read_to_end(&mut request).unwrap();
    router.forward("worker", &grant, &request).await?;
    let mut frame = String::new();
    adapter
        .accept()
        .unwrap()
        .0
        .read_to_string(&mut frame)
        .unwrap();
    print!("{frame}");
    Ok(())
}
