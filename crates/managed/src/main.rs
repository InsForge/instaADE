use std::env;
use std::ffi::OsString;
use std::fs::{self, OpenOptions};
use std::io::Read;
use std::os::unix::fs::OpenOptionsExt;
use std::path::Path;
use std::process::ExitCode;
use std::sync::Arc;

use async_trait::async_trait;
use instabox_api::{Client, Credentials, ROLE_KEY, visible_machines};
use serde::Deserialize;
use serde_json::{Value, json};
use url::Url;

const CREDENTIAL: &str = "instabox-inventory";
const USAGE: &str = "Usage: instabox-managed inventory --config FILE";

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Config {
    schema_version: u32,
    account_id: String,
    org_id: String,
    credential_ref: String,
}

struct Key(String);

#[async_trait]
impl Credentials for Key {
    async fn bearer(&self) -> instabox_api::Result<String> {
        Ok(self.0.clone())
    }

    async fn refreshed(&self) -> instabox_api::Result<String> {
        self.bearer().await
    }
}

fn read_key(dir: &Path) -> Option<Key> {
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
    (!key.is_empty() && key.bytes().all(|b| b.is_ascii_graphic())).then(|| Key(key.into()))
}

async fn run(
    args: &[OsString],
    credentials: Option<OsString>,
    base: Url,
) -> Result<Value, &'static str> {
    let [command, flag, path] = args else {
        return Err(USAGE);
    };
    if command != "inventory" || flag != "--config" {
        return Err(USAGE);
    }
    let bytes = fs::read(path).map_err(|_| "Cannot read config")?;
    let config: Config = serde_json::from_slice(&bytes).map_err(|_| "Invalid inventory config")?;
    if config.schema_version != 1
        || config.account_id.trim().is_empty()
        || config.org_id.trim().is_empty()
        || config.credential_ref != CREDENTIAL
    {
        return Err("Invalid inventory config");
    }
    let key = credentials
        .as_deref()
        .and_then(|dir| read_key(Path::new(dir)))
        .ok_or("Missing or invalid inventory credential")?;
    let client = Client::new(base, Arc::new(key));
    let me = client
        .me()
        .await
        .map_err(|_| "Cannot verify inventory identity")?;
    if me.user_id.to_string() != config.account_id
        || me.org.as_ref().map(|org| &org.id) != Some(&config.org_id)
    {
        return Err("Inventory account or organization mismatch");
    }
    let templates = client
        .templates()
        .await
        .map_err(|_| "Cannot list templates")?;
    let machines = client
        .machines()
        .await
        .map_err(|_| "Cannot list sandboxes")?;
    let machines: Vec<_> = visible_machines(&machines, &templates, Some(&config.org_id))
        .into_iter()
        .filter(|m| !m.metadata.contains_key(ROLE_KEY))
        .map(|m| json!({"id": m.id, "name": m.name, "state": m.state}))
        .collect();
    Ok(json!({"accountId": config.account_id, "orgId": config.org_id, "machines": machines}))
}

#[tokio::main(flavor = "current_thread")]
async fn main() -> ExitCode {
    let args: Vec<_> = env::args_os().skip(1).collect();
    match run(
        &args,
        env::var_os("CREDENTIALS_DIRECTORY"),
        Url::parse("https://api.instabox.sh").unwrap(),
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
