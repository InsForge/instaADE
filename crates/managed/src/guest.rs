use std::{
    fs,
    io::{BufRead, BufReader, Read, Write},
    os::unix::net::UnixStream,
    time::Duration,
};

use anyhow::{Result, ensure};
use serde_json::{Value, json};

use crate::{Profile, directory};

fn exchange(socket: &mut BufReader<UnixStream>, request: &Value, expected: &Value) -> Result<()> {
    let mut frame = serde_json::to_vec(request)?;
    frame.push(b'\n');
    socket.get_mut().write_all(&frame)?;
    let mut reply = Vec::new();
    socket.take(65537).read_until(b'\n', &mut reply)?;
    ensure!(
        reply.len() <= 65536
            && reply.ends_with(b"\n")
            && serde_json::from_slice::<Value>(&reply).ok().as_ref() == Some(expected),
        "agent did not confirm the requested operation"
    );
    Ok(())
}

pub fn dispatch(
    workspace: &str,
    profile: Option<&Profile>,
    text: &str,
    recheck: impl FnOnce() -> Result<()>,
) -> Result<()> {
    let stream = UnixStream::connect(directory("RUNTIME_DIRECTORY")?.join("agent.sock"))?;
    let timeout = Some(Duration::from_secs(30));
    stream.set_read_timeout(timeout)?;
    stream.set_write_timeout(timeout)?;
    let mut socket = BufReader::new(stream);
    let route =
        profile.map(|p| json!({"kind":p.kind,"baseUrl":p.base_url,"auth":"credentialOnly"}));
    let prepare = json!({"op":"prepare","workspace":workspace,"route":route});
    exchange(&mut socket, &prepare, &prepare)?;
    if let Some(profile) = profile {
        let key =
            fs::read_to_string(directory("CREDENTIALS_DIRECTORY")?.join(&profile.secret_ref))?;
        let key = key.trim_end_matches(['\r', '\n']);
        ensure!(
            !key.is_empty() && key.bytes().all(|b| b.is_ascii_graphic()),
            "invalid provider credential"
        );
        exchange(
            &mut socket,
            &json!({"op":"configure","credential":key}),
            &prepare,
        )?;
    }
    recheck()?;
    exchange(
        &mut socket,
        &json!({"op":"dispatch","text":text}),
        &json!({"status":"delivered"}),
    )
}
