mod provision;

use std::env;
use std::ffi::OsString;
use std::fs::{self, OpenOptions};
use std::io::Read;
use std::num::NonZeroU16;
use std::os::unix::fs::OpenOptionsExt;
use std::path::Path;
use std::process::ExitCode;

use reqwest::Url;
use serde::Deserialize;
use serde_json::{Value, json};

const CREDENTIAL: &str = "instabox-prepare";
const USAGE: &str = "Usage: instabox-managed prepare --config FILE MACHINE_ID";
const INVALID: &str = "Invalid prepare config";

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Config {
    schema_version: u32,
    account_id: String,
    org_id: String,
    credential_ref: String,
    guest: Guest,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Guest {
    version: semver::Version,
    artifact_digest: String,
    port: NonZeroU16,
}

fn read_key(dir: &Path) -> Option<String> {
    if !dir.is_absolute() {
        return None;
    }
    let mut file = OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(dir.join(CREDENTIAL))
        .ok()?;
    if !file.metadata().ok()?.is_file() {
        return None;
    }
    let mut key = String::new();
    file.read_to_string(&mut key).ok()?;
    let key = key.trim();
    (!key.is_empty() && key.bytes().all(|b| b.is_ascii_graphic())).then(|| key.into())
}

async fn run(
    args: &[OsString],
    credentials: Option<&Path>,
    base: Url,
    ssh: &Path,
) -> Result<Value, &'static str> {
    let [command, flag, path, id] = args else {
        return Err(USAGE);
    };
    let id = id.to_str().ok_or(USAGE)?;
    if command != "prepare"
        || flag != "--config"
        || id.trim().is_empty()
        || matches!(id, "." | "..")
    {
        return Err(USAGE);
    }
    let bytes = fs::read(path).map_err(|_| "Cannot read config")?;
    let config: Config = serde_json::from_slice(&bytes).map_err(|_| INVALID)?;
    let guest = &config.guest;
    let digest = guest
        .artifact_digest
        .strip_prefix("sha256:")
        .ok_or(INVALID)?;
    if config.schema_version != 1
        || config.account_id.trim().is_empty()
        || config.org_id.trim().is_empty()
        || config.credential_ref != CREDENTIAL
        || digest.len() != 64
        || !digest
            .bytes()
            .all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
    {
        return Err(INVALID);
    }
    let key = credentials
        .and_then(read_key)
        .ok_or("Missing or invalid prepare credential")?;
    provision::prepare(base, &key, &config, id, digest, ssh).await?;
    Ok(json!({"machineId": id, "version": guest.version, "port": guest.port, "status": "ready"}))
}

#[tokio::main(flavor = "current_thread")]
async fn main() -> ExitCode {
    let args: Vec<_> = env::args_os().skip(1).collect();
    match run(
        &args,
        env::var_os("CREDENTIALS_DIRECTORY")
            .as_deref()
            .map(Path::new),
        Url::parse("https://api.instabox.sh").unwrap(),
        Path::new("ssh"),
    )
    .await
    {
        Ok(output) => {
            println!("{output}");
            ExitCode::SUCCESS
        }
        Err(message) => {
            eprintln!("{message}");
            ExitCode::FAILURE
        }
    }
}

#[cfg(test)]
mod tests;
