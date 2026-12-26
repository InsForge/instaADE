mod auth;
mod rpc;
mod server;

use anyhow::{Context, Result, bail, ensure};
use serde::Deserialize;
use std::{
    fs,
    os::unix::fs::MetadataExt,
    path::{Path, PathBuf},
};
use url::Url;

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Config {
    schema_version: u32,
    account_id: String,
    org_id: String,
    credential_ref: String,
    server: Server,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Server {
    machine_id: String,
    environment_id: String,
    loopback_port: u16,
    allowed_origins: Vec<String>,
}

impl Config {
    fn scope(&self) -> [&str; 4] {
        [
            &self.account_id,
            &self.org_id,
            &self.server.machine_id,
            &self.server.environment_id,
        ]
    }
    fn validate(&self) -> Result<()> {
        ensure!(
            self.schema_version == 1 && self.scope().iter().all(|id| !id.trim().is_empty()),
            "Invalid version or scope"
        );
        ensure!(
            !self.credential_ref.is_empty()
                && self
                    .credential_ref
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_')),
            "Invalid credential name"
        );
        let s = &self.server;
        ensure!(
            s.loopback_port != 0 && !s.allowed_origins.is_empty(),
            "Missing listener or origins"
        );
        for origin in &s.allowed_origins {
            let url = Url::parse(origin)?;
            ensure!(
                origin == "t3code://app"
                    || url.scheme() == "https" && url.origin().ascii_serialization() == *origin,
                "Expected an exact HTTPS origin or t3code://app"
            );
        }
        Ok(())
    }
}

fn private_dir(dir: &Path) -> Result<()> {
    let m = fs::symlink_metadata(dir)?;
    ensure!(
        dir.is_absolute()
            && m.is_dir()
            && m.mode() & 0o077 == 0
            && m.uid() == fs::metadata("/proc/self")?.uid(),
        "Expected a private service directory"
    );
    Ok(())
}

#[tokio::main]
async fn main() -> Result<()> {
    let args: Vec<_> = std::env::args().skip(1).collect();
    let [action, path, rest @ ..] = args.as_slice() else {
        bail!("Use serve CONFIG, pair CONFIG DEVICE or revoke CONFIG DEVICE")
    };
    let config: Config =
        serde_json::from_slice(&fs::read(path)?).context("Invalid configuration")?;
    config.validate()?;
    let dir =
        PathBuf::from(std::env::var_os("STATE_DIRECTORY").context("Missing STATE_DIRECTORY")?);
    private_dir(&dir)?;
    let auth = auth::Auth::open(&dir, &config)?;
    match (action.as_str(), rest) {
        ("pair", [device]) if !device.trim().is_empty() => println!("{}", auth.pair(device)?),
        ("revoke", [device]) => auth.revoke(device)?,
        ("serve", []) => {
            let lock = fs::File::create(dir.join("serve.lock"))?;
            lock.try_lock()
                .context("This environment is already served")?;
            let credentials = PathBuf::from(
                std::env::var_os("CREDENTIALS_DIRECTORY")
                    .context("Missing CREDENTIALS_DIRECTORY")?,
            );
            let guest = server::Guest::load(&config, &credentials)?;
            let port = config.server.loopback_port;
            let app = server::app(config, auth, guest).await?;
            let listener =
                tokio::net::TcpListener::bind((std::net::Ipv4Addr::LOCALHOST, port)).await?;
            axum::serve(listener, app).await?;
        }
        _ => bail!("Use serve CONFIG, pair CONFIG DEVICE or revoke CONFIG DEVICE"),
    }
    Ok(())
}

#[cfg(test)]
mod protocol;
