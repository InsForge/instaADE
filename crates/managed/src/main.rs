mod links;

use anyhow::{Result, bail};
use std::{env, io, path::Path};

fn main() -> Result<()> {
    let args: Vec<_> = env::args_os().skip(1).collect();
    let [action, config] = args.as_slice() else {
        bail!("usage: instaade-links <observe|show> CONFIG");
    };
    let input = match action.to_str() {
        Some("observe") => Some(serde_json::from_reader(io::stdin().lock())?),
        Some("show") => None,
        _ => bail!("expected observe or show"),
    };
    let view = links::run(Path::new(config), input)?;
    println!("{}", serde_json::to_string(&view)?);
    Ok(())
}
