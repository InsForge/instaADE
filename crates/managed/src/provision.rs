use std::collections::BTreeMap;
use std::io::{self, Write};
use std::num::NonZeroU16;
use std::path::Path;
use std::process::Stdio;
use std::time::Duration;

use reqwest::{Client, RequestBuilder, Url};
use serde::Deserialize;
use serde::de::DeserializeOwned;
use serde_json::json;
use tempfile::NamedTempFile;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::process::Command;

use super::{Config, Guest};

#[derive(Deserialize)]
struct Identity {
    #[serde(rename = "userId")]
    user_id: i64,
    org: Reference,
}

#[derive(Deserialize)]
struct Reference {
    id: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Machine {
    id: String,
    org_id: String,
    state: String,
    desired_state: Option<String>,
    template: Reference,
    #[serde(default)]
    metadata: BTreeMap<String, String>,
}

#[derive(Deserialize)]
struct Templates {
    templates: Vec<Template>,
}

#[derive(Deserialize)]
struct Template {
    id: String,
    os: Option<String>,
    pool: Option<String>,
}

#[derive(Deserialize)]
struct Login {
    host: String,
    port: NonZeroU16,
    token: String,
}

async fn request<T: DeserializeOwned>(req: RequestBuilder, key: &str) -> Option<T> {
    let response = req.bearer_auth(key).send().await.ok()?;
    if !response.status().is_success() {
        return None;
    }
    response.json().await.ok()
}

pub async fn prepare(
    base: Url,
    key: &str,
    config: &Config,
    id: &str,
    digest: &str,
    ssh: &Path,
) -> Result<(), &'static str> {
    let http = Client::builder()
        .redirect(reqwest::redirect::Policy::none())
        .timeout(Duration::from_secs(30))
        .build()
        .map_err(|_| "Cannot initialize API client")?;
    let me: Identity = request(http.get(base.join("/v1/me").unwrap()), key)
        .await
        .ok_or("Cannot verify prepare identity")?;
    if me.user_id.to_string() != config.account_id || me.org.id != config.org_id {
        return Err("Prepare account or organization mismatch");
    }
    let mut url = base.join("/v1/machines").unwrap();
    url.path_segments_mut().unwrap().push(id);
    let machine: Machine = request(http.get(url.clone()), key)
        .await
        .ok_or("Cannot verify sandbox")?;
    if machine.id != id
        || machine.org_id != config.org_id
        || machine.metadata.contains_key("instabox-role")
        || machine.state != "running"
        || machine
            .desired_state
            .as_deref()
            .is_some_and(|s| s != "running")
    {
        return Err("Sandbox is outside prepare scope or not running");
    }
    let templates: Templates = request(http.get(base.join("/v1/templates").unwrap()), key)
        .await
        .ok_or("Cannot verify sandbox template")?;
    if templates.templates.iter().any(|t| {
        t.id == machine.template.id
            && (t.os.as_deref().is_some_and(|os| os != "linux") || t.pool.is_some())
    }) {
        return Err("Unsupported sandbox template");
    }
    url.path_segments_mut().unwrap().push("ssh-tokens");
    let login: Login = request(
        http.post(url)
            .json(&json!({"name":"instabox-prepare","ttlSeconds":600})),
        key,
    )
    .await
    .ok_or("Cannot obtain SSH login")?;
    if !plain_field(&login.host) || !plain_field(&login.token) {
        return Err("Invalid SSH login");
    }
    match tokio::time::timeout(
        Duration::from_secs(600),
        install(ssh, login, &config.guest, digest),
    )
    .await
    {
        Ok(Ok(true)) => Ok(()),
        Ok(_) => Err("Guest preparation failed"),
        Err(_) => Err("Guest preparation timed out"),
    }
}

fn plain_field(s: &str) -> bool {
    s.starts_with(|c: char| c.is_ascii_alphanumeric())
        && s.chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-'))
}

async fn install(ssh: &Path, login: Login, guest: &Guest, digest: &str) -> io::Result<bool> {
    let mut config = NamedTempFile::new()?;
    writeln!(config, "User {}", login.token)?;
    let mut child = Command::new(ssh)
        .arg("-F")
        .arg(config.path())
        .args([
            "-T",
            "-oBatchMode=yes",
            "-oStrictHostKeyChecking=yes",
            "-oIdentityAgent=none",
            "-oPubkeyAuthentication=no",
        ])
        .arg("-p")
        .arg(login.port.to_string())
        .arg(login.host)
        .args(["bash", "-s", "--"])
        .arg(guest.version.to_string())
        .arg(digest)
        .arg(guest.port.to_string())
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .kill_on_drop(true)
        .spawn()?;
    child
        .stdin
        .take()
        .unwrap()
        .write_all(include_str!("prepare.sh").as_bytes())
        .await?;
    let mut reply = Vec::new();
    child
        .stdout
        .take()
        .unwrap()
        .take(7)
        .read_to_end(&mut reply)
        .await?;
    Ok(reply == b"ready\n" && child.wait().await?.success())
}
