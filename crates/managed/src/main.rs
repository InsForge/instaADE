mod mirrors;

use anyhow::{Context, Result, bail};
use std::env;
use std::ffi::OsStr;
use std::path::Path;

fn text(arg: &OsStr) -> Result<&str> {
    arg.to_str()
        .context("Expected a UTF-8 identifier or cursor")
}

fn main() -> Result<()> {
    let args: Vec<_> = env::args_os().skip(1).collect();
    match args.as_slice() {
        [cmd, config, project] if cmd == "show" => {
            let view = mirrors::show(Path::new(config), text(project)?)?;
            println!("{}", serde_json::to_string(&view)?);
        }
        [cmd, config, project, source, job, cursor] if cmd == "settle" => {
            mirrors::settle(
                Path::new(config),
                text(project)?,
                text(source)?,
                text(job)?,
                text(cursor)?.parse()?,
            )?;
        }
        _ => bail!(
            "Usage: instaade-mirrors show CONFIG PROJECT | settle CONFIG PROJECT SOURCE JOB CURSOR"
        ),
    }
    Ok(())
}
