mod bootstrap;
mod guest;

use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use serde_json::json;
use std::{
    collections::HashSet,
    env, fs,
    io::{self, Read},
    path::PathBuf,
};
use url::Url;

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Config {
    schema_version: u32,
    account_id: String,
    org_id: String,
    #[serde(default)]
    projects: Vec<Project>,
    #[serde(default)]
    repositories: Vec<Repository>,
    #[serde(default)]
    provider_profiles: Vec<Profile>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Project {
    id: String,
    repository_id: Option<String>,
    provider_profile_id: Option<String>,
}

#[derive(Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Repository {
    id: String,
    origin: String,
    default_branch: String,
}

#[derive(Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Profile {
    id: String,
    kind: String,
    base_url: String,
    secret_ref: String,
}

fn https(value: &str) -> Result<()> {
    let url = Url::parse(value)?;
    ensure!(
        value.starts_with("https://")
            && url.has_host()
            && !value.contains(['@', '\\', '?', '#'])
            && !value.contains(char::is_whitespace)
            && !value.contains(char::is_control)
            && (url.as_str() == value || url.as_str() == format!("{value}/")),
        "expected a canonical HTTPS URL without credentials, query or fragment"
    );
    Ok(())
}

fn unique<'a>(ids: impl Iterator<Item = &'a String>) -> Result<HashSet<&'a String>> {
    let mut seen = HashSet::new();
    for id in ids {
        ensure!(
            !id.trim().is_empty() && seen.insert(id),
            "empty or duplicate ID"
        );
    }
    Ok(seen)
}

impl Config {
    fn validate(&self) -> Result<()> {
        ensure!(
            self.schema_version == 1
                && !self.account_id.trim().is_empty()
                && !self.org_id.trim().is_empty(),
            "invalid version or scope"
        );
        unique(self.projects.iter().map(|p| &p.id))?;
        let repos = unique(self.repositories.iter().map(|r| &r.id))?;
        let profiles = unique(self.provider_profiles.iter().map(|p| &p.id))?;
        for repo in &self.repositories {
            https(&repo.origin)?;
            bootstrap::validate_branch(&repo.default_branch)?;
        }
        for profile in &self.provider_profiles {
            https(&profile.base_url)?;
            let name = &profile.secret_ref;
            ensure!(
                profile.kind == "openai"
                    && !name.is_empty()
                    && name.len() <= 255
                    && name != "."
                    && name != ".."
                    && name
                        .bytes()
                        .all(|b| b.is_ascii_alphanumeric() || b"._-".contains(&b)),
                "unsupported profile or credential name"
            );
        }
        for p in &self.projects {
            ensure!(
                p.repository_id.as_ref().is_none_or(|id| repos.contains(id))
                    && p.provider_profile_id
                        .as_ref()
                        .is_none_or(|id| profiles.contains(id)),
                "unknown project binding"
            );
        }
        Ok(())
    }
}

fn directory(name: &str) -> Result<PathBuf> {
    let path = PathBuf::from(env::var(name)?);
    ensure!(
        path.is_absolute() && !path.as_os_str().as_encoded_bytes().contains(&b':'),
        "expected a single absolute directory"
    );
    Ok(path)
}

fn main() -> Result<()> {
    let args: Vec<_> = env::args().skip(1).collect();
    ensure!(
        args.len() == 3 && args[0] == "dispatch",
        "usage: instaade-managed dispatch CONFIG PROJECT"
    );
    let mut text = String::new();
    io::stdin().take(65537).read_to_string(&mut text)?;
    ensure!(
        !text.trim().is_empty() && text.len() <= 65536,
        "expected 1 to 65536 bytes of message text"
    );

    let state = directory("STATE_DIRECTORY")?;
    let lock = fs::File::open(&state)?;
    lock.try_lock().context("workspace busy")?;
    let source = fs::read(&args[1])?;
    let config: Config =
        serde_json::from_slice(&source).map_err(|_| anyhow::anyhow!("invalid operator file"))?;
    config.validate()?;
    let project = config
        .projects
        .iter()
        .find(|p| p.id == args[2])
        .context("unknown project")?;
    let repo = config
        .repositories
        .iter()
        .find(|r| Some(&r.id) == project.repository_id.as_ref());
    let profile = config
        .provider_profiles
        .iter()
        .find(|p| Some(&p.id) == project.provider_profile_id.as_ref());
    let workspace = env::current_dir()?
        .into_os_string()
        .into_string()
        .map_err(|_| anyhow::anyhow!("invalid workspace path"))?;
    let binding = json!({"accountId":config.account_id,"orgId":config.org_id,"projectId":project.id,"workspace":workspace,"repository":repo,"profile":profile});
    let path = state.join("workspace.json");
    let branch = if path.try_exists()? {
        let saved: serde_json::Value = serde_json::from_slice(&fs::read(path)?)?;
        ensure!(saved["binding"] == binding, "workspace binding changed");
        let branch = saved["branch"]
            .as_str()
            .context("missing branch")?
            .to_owned();
        if let Some(repo) = repo {
            bootstrap::verify(repo, &branch, false)?;
        }
        branch
    } else {
        let branch = format!("instaade/{}", uuid::Uuid::new_v4());
        if let Some(repo) = repo {
            bootstrap::verify(repo, &branch, true)?;
        }
        let file = fs::File::create_new(path)?;
        serde_json::to_writer(&file, &json!({"binding":binding,"branch":branch}))?;
        file.sync_all()?;
        lock.sync_all()?;
        branch
    };
    guest::dispatch(&workspace, profile, &text, || {
        ensure!(fs::read(&args[1])? == source, "operator file changed");
        if let Some(repo) = repo {
            bootstrap::verify(repo, &branch, false)?;
        }
        Ok(())
    })
}
