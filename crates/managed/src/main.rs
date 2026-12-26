mod retire;

use std::{env, fs, io, process::ExitCode, time::SystemTime};

fn run() -> Result<(), Box<dyn std::error::Error>> {
    let args: Vec<_> = env::args_os().skip(1).collect();
    let [command, config] = args.as_slice() else {
        return Err("usage: instaade-retire preview CONFIG < evidence.json".into());
    };
    if command != "preview" {
        return Err("only preview is supported".into());
    }
    let settings = serde_json::from_slice(&fs::read(config)?)?;
    let evidence = serde_json::from_reader(io::stdin().lock())?;
    let now = SystemTime::now()
        .duration_since(SystemTime::UNIX_EPOCH)?
        .as_secs();
    let report = retire::preview(settings, evidence, now)?;
    println!("{}", serde_json::to_string(&report)?);
    Ok(())
}

fn main() -> ExitCode {
    match run() {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("{error}");
            ExitCode::FAILURE
        }
    }
}
