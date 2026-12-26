use super::events::Event;
use anyhow::{Result, ensure};
use rustix::process::geteuid;
use std::os::unix::fs::{FileTypeExt, MetadataExt};
use std::path::Path;
use std::time::Duration;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::UnixStream;

pub(super) async fn deliver(path: &Path, event: &Event) -> Result<()> {
    tokio::time::timeout(Duration::from_secs(2), async {
        let owner = geteuid().as_raw();
        let meta = std::fs::symlink_metadata(path)?;
        ensure!(meta.file_type().is_socket() && meta.uid() == owner && meta.mode() & 0o077 == 0);
        let mut socket = UnixStream::connect(path).await?;
        ensure!(socket.peer_cred()?.uid() == owner);
        let mut line = serde_json::to_vec(event)?;
        line.push(b'\n');
        socket.write_all(&line).await?;
        let expected = format!("{}\n", event.event_id);
        let mut ack = vec![0; expected.len()];
        socket.read_exact(&mut ack).await?;
        ensure!(ack == expected.as_bytes());
        Ok(())
    })
    .await?
}
