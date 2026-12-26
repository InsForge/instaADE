mod retire;

use std::{env, fs, io, process::ExitCode, time::SystemTime};

type Result<T> = std::result::Result<T, Box<dyn std::error::Error>>;

fn now() -> Result<u64> {
    Ok(SystemTime::now()
        .duration_since(SystemTime::UNIX_EPOCH)?
        .as_secs())
}

fn run() -> Result<()> {
    let args: Vec<_> = env::args().skip(1).collect();
    let settings = |path: &str| -> Result<_> { Ok(serde_json::from_slice(&fs::read(path)?)?) };
    match args.as_slice() {
        [cmd, config] if cmd == "preview" => {
            let evidence: Vec<_> = serde_json::from_reader(io::stdin().lock())?;
            let report = retire::preview(&settings(config)?, &evidence, now()?, 0)?;
            println!("{}", serde_json::to_string(&report)?);
        }
        #[cfg(unix)]
        [cmd, config, confirm, report, machine, revision] if cmd == "apply" && confirm == "--confirm" => {
            retire::apply(&settings(config)?, report, machine, revision.parse()?)?;
        }
        _ => return Err("usage: instaade-retire preview CONFIG < evidence.json | apply CONFIG --confirm REPORT_ID MACHINE_ID SLEEP_REVISION < evidence.json (apply requires Unix and a fencing adapter)".into()),
    }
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
