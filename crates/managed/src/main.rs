mod catalog;
mod launch;
mod projection;
mod store;

use anyhow::{Context, Result, bail, ensure};
use projection::Request;
use serde_json::json;
use std::{
    env,
    io::{self, Read},
};
use store::Store;

fn main() -> Result<()> {
    let args: Vec<_> = env::args().skip(1).collect();
    let [action, path, ..] = args.as_slice() else {
        bail!("Expected route CONFIG or reconcile CONFIG ROOT")
    };
    let store = Store::open(
        env::var_os("STATE_DIRECTORY")
            .context("Missing STATE_DIRECTORY")?
            .into(),
        path.into(),
    )?;
    let result = match (action.as_str(), &args[2..]) {
        ("route", []) => {
            let mut input = Vec::new();
            io::stdin().take(65537).read_to_end(&mut input)?;
            ensure!(input.len() <= 65536, "Request too large");
            match serde_json::from_slice(&input).map_err(|_| anyhow::anyhow!("Invalid request"))? {
                Request::Catalog {} => store.read(|_, cfg| Ok(projection::catalog(cfg)))?,
                Request::Send(msg) => {
                    let id = msg.command_id.clone();
                    let (index, key) = store.edit(|state, cfg| {
                        let i = state.reserve(cfg, msg)?;
                        Ok((i, state.roots[i].key.clone()))
                    })?;
                    let _lock = store.lock(&key)?;
                    launch::deliver(&store, index, &id)?;
                    json!({"status":"delivered","commandId":id})
                }
            }
        }
        ("reconcile", [root]) => launch::reconcile(&store, root)?,
        _ => bail!("Expected route CONFIG or reconcile CONFIG ROOT"),
    };
    println!("{result}");
    Ok(())
}
