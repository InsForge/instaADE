mod mirrors;

use anyhow::{Result, bail};
use std::env;
use std::path::Path;

fn main() -> Result<()> {
    let args: Vec<_> = env::args().skip(1).collect();
    match args.as_slice() {
        [cmd, config, project] if cmd == "show" => {
            let view = mirrors::show(Path::new(config), project)?;
            println!("{}", serde_json::to_string(&view)?);
        }
        [cmd, config, project, source, job, cursor] if cmd == "settle" => {
            mirrors::settle(Path::new(config), project, source, job, cursor.parse()?)?;
        }
        _ => bail!(
            "Usage: instaade-mirrors show CONFIG PROJECT | settle CONFIG PROJECT SOURCE JOB CURSOR"
        ),
    }
    Ok(())
}
