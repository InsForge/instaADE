use crate::{
    catalog::PresetSource,
    store::{Root, Store},
};
use anyhow::{Context, Result, bail, ensure};
use serde_json::{Value, json};
use std::{io::Read, net::Shutdown, os::unix::net::UnixStream, time::Duration};

fn call(store: &Store, index: usize, root: &Root, op: &str) -> Result<Value> {
    let socket = UnixStream::connect(store.dir.join("adapter.sock"))?;
    socket.set_read_timeout(Some(Duration::from_secs(60)))?;
    socket.set_write_timeout(Some(Duration::from_secs(5)))?;
    let (account, org) = store.edit(|state, cfg| {
        ensure!(state.roots[index].key == root.key, "Root changed");
        if op != "lookup" {
            root.approved(cfg)?;
        }
        match op {
            "create" => state.roots[index].creating = true,
            "dispatch" => state.roots[index].sending = true,
            _ => {}
        }
        Ok((cfg.account_id.clone(), cfg.org_id.clone()))
    })?;
    let command = if matches!(op, "dispatch" | "receipt") {
        Some(&root.commands[root.delivered])
    } else {
        None
    };
    let request = json!({"op":op,"accountId":account,"orgId":org,"key":root.key,
        "rootId":root.commands[0].thread_id,"project":root.project,"preset":root.preset,
        "imageId":root.image,"machineId":root.machine,"workspaceId":root.workspace,"command":command});
    serde_json::to_writer(&socket, &request)?;
    socket.shutdown(Shutdown::Write)?;
    let mut bytes = Vec::new();
    socket.take(65537).read_to_end(&mut bytes)?;
    ensure!(bytes.len() <= 65536, "Adapter response too large");
    let reply: Value = serde_json::from_slice(&bytes).context("Unconfirmed adapter response")?;
    ensure!(reply["key"] == root.key, "Unexpected request key");
    Ok(reply)
}

fn id(reply: &Value, name: &str) -> Result<String> {
    Ok(reply[name]
        .as_str()
        .filter(|s| !s.trim().is_empty())
        .context("Missing adapter identity")?
        .to_owned())
}

fn bind(store: &Store, index: usize, root: &Root, op: &str) -> Result<Value> {
    let reply = call(store, index, root, op)?;
    store.edit(|state, _| {
        if reply["status"] == "created" {
            let machine = id(&reply, "machineId")?;
            ensure!(
                !state
                    .roots
                    .iter()
                    .any(|other| other.key != root.key && other.machine.as_ref() == Some(&machine)),
                "Machine already bound"
            );
            ensure!(
                root.image.is_some() && (root.creating || op == "create" || root.machine.is_some()),
                "Unexpected machine"
            );
        }
        let r = &mut state.roots[index];
        match reply["status"].as_str() {
            Some("created") => {
                let machine = id(&reply, "machineId")?;
                ensure!(
                    r.machine.as_ref().is_none_or(|m| *m == machine),
                    "Machine changed"
                );
                r.machine = Some(machine);
                r.creating = false;
            }
            Some("notCreated") if r.machine.is_none() => r.closed = true,
            Some("removed")
                if r.machine.is_none() || reply["machineId"] == r.machine.as_deref().unwrap() =>
            {
                r.closed = true
            }
            _ => bail!("Allocation unresolved"),
        }
        Ok(json!({"status":reply["status"]}))
    })
}

pub fn reconcile(store: &Store, thread: &str) -> Result<Value> {
    let (index, key) = store.read(|state, _| {
        let (i, r) = state
            .roots
            .iter()
            .enumerate()
            .find(|(_, r)| r.commands[0].thread_id == thread && r.project.is_some())
            .context("Unknown project root")?;
        Ok((i, r.key.clone()))
    })?;
    let _lock = store.lock(&key)?;
    let root = store.read(|state, _| Ok(state.roots[index].clone()))?;
    ensure!(!root.closed, "Root already closed");
    bind(store, index, &root, "lookup")
}

pub fn deliver(store: &Store, index: usize, target: &str) -> Result<()> {
    loop {
        let (root, op) = store.read(|state, cfg| {
            let r = &state.roots[index];
            r.approved(cfg)?;
            if r.commands[..r.delivered]
                .iter()
                .any(|c| c.command_id == target)
            {
                return Ok((r.clone(), "done"));
            }
            ensure!(!r.closed, "Allocation closed");
            let op = if r.machine.is_none() {
                if r.creating {
                    "lookup"
                } else if r.image.is_none() {
                    "resolve"
                } else {
                    "create"
                }
            } else if r.workspace.is_none() {
                "prepare"
            } else if r.sending {
                "receipt"
            } else {
                "dispatch"
            };
            Ok((r.clone(), op))
        })?;
        match op {
            "done" => return Ok(()),
            "create" | "lookup" => {
                bind(store, index, &root, op)?;
            }
            "resolve" => {
                let reply = call(store, index, &root, op)?;
                ensure!(reply["status"] == "resolved", "Image unresolved");
                let image = id(&reply, "imageId")?;
                if let Some(PresetSource::Snapshot { snapshot_id }) =
                    root.preset.as_ref().map(|p| &p.source)
                {
                    ensure!(snapshot_id == &image, "Snapshot mismatch");
                }
                store.edit(|state, _| {
                    state.roots[index].image = Some(image);
                    Ok(())
                })?;
            }
            "prepare" => {
                let reply = call(store, index, &root, op)?;
                ensure!(
                    reply["status"] == "ready"
                        && reply["machineId"] == root.machine.as_deref().unwrap(),
                    "Guest not ready"
                );
                let workspace = id(&reply, "workspaceId")?;
                store.edit(|state, _| {
                    state.roots[index].workspace = Some(workspace);
                    Ok(())
                })?;
            }
            _ => {
                let reply = call(store, index, &root, op)?;
                ensure!(
                    reply["status"] == "delivered"
                        && reply["machineId"] == root.machine.as_deref().unwrap()
                        && reply["workspaceId"] == root.workspace.as_deref().unwrap()
                        && reply["commandId"] == root.commands[root.delivered].command_id,
                    "Delivery unresolved"
                );
                store.edit(|state, _| {
                    let r = &mut state.roots[index];
                    r.delivered += 1;
                    r.sending = false;
                    Ok(())
                })?;
            }
        }
    }
}
