use anyhow::{Result, ensure};
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use std::{
    fs::{self, File},
    path::Path,
};
use tempfile::NamedTempFile;
use url::Url;

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Config {
    schema_version: u32,
    scope: Scope,
    repository_id: Option<String>,
    #[serde(default)]
    links: Policy,
}

#[derive(Default, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Policy {
    #[serde(default)]
    allowed_origins: Vec<Url>,
}

#[derive(Deserialize, Serialize, PartialEq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Scope {
    account_id: String,
    org_id: String,
    project_id: String,
    root_id: String,
}

#[derive(Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Observation {
    scope: Scope,
    repository_id: String,
    issue_id: String,
    branch: String,
    change_request_id: String,
    head: String,
    observed_at: DateTime<Utc>,
    issue_url: Option<Url>,
    change_request_url: Option<Url>,
    review: Option<Review>,
}

#[derive(Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Review {
    commit: String,
    result: Verdict,
}

#[derive(Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
enum Verdict {
    Approved,
    ChangesRequested,
}

#[derive(Serialize)]
pub struct View {
    freshness: &'static str,
    observation: Observation,
}

fn https(url: &Url) -> bool {
    url.scheme() == "https" && url.username().is_empty() && url.password().is_none()
}

impl Config {
    fn validate(&self) -> Result<()> {
        ensure!(self.schema_version == 1, "unsupported schema version");
        for origin in &self.links.allowed_origins {
            ensure!(
                https(origin)
                    && origin.path() == "/"
                    && origin.query().is_none()
                    && origin.fragment().is_none(),
                "expected an HTTPS origin"
            );
        }
        Ok(())
    }

    fn check(&self, item: &mut Observation) -> Result<()> {
        let scope = &item.scope;
        ensure!(*scope == self.scope, "workspace scope mismatch");
        ensure!(
            self.repository_id
                .as_ref()
                .is_none_or(|id| id == &item.repository_id),
            "repository mismatch"
        );
        for id in [
            &scope.account_id,
            &scope.org_id,
            &scope.project_id,
            &scope.root_id,
            &item.repository_id,
            &item.issue_id,
            &item.branch,
            &item.change_request_id,
            &item.head,
        ] {
            ensure!(!id.trim().is_empty(), "missing workspace or link identity");
        }
        ensure!(item.observed_at <= Utc::now(), "future observation");
        for link in [&mut item.issue_url, &mut item.change_request_url] {
            if let Some(url) = link
                && !(https(url)
                    && self
                        .links
                        .allowed_origins
                        .iter()
                        .any(|origin| origin.origin() == url.origin()))
            {
                *link = None;
            }
        }
        item.review = item
            .review
            .take()
            .filter(|review| review.commit == item.head);
        Ok(())
    }
}

pub fn run(path: &Path, input: Option<Observation>) -> Result<View> {
    let path = path.canonicalize()?;
    let file = File::open(&path)?;
    if input.is_some() {
        file.lock()?;
    }
    let config: Config = serde_json::from_reader(&file)?;
    config.validate()?;
    let state = path.with_added_extension("links");
    let previous = match fs::read(&state) {
        Ok(bytes) => {
            let mut item = serde_json::from_slice(&bytes)?;
            config.check(&mut item)?;
            Some(item)
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => None,
        Err(e) => return Err(e.into()),
    };
    if let Some(mut item) = input {
        config.check(&mut item)?;
        if let Some(old) = previous {
            ensure!(
                old.repository_id == item.repository_id,
                "root belongs to another repository"
            );
            ensure!(
                item.observed_at > old.observed_at,
                "observation did not advance"
            );
        }
        let mut temp = NamedTempFile::new_in(path.parent().unwrap())?;
        serde_json::to_writer(&mut temp, &item)?;
        temp.as_file().sync_all()?;
        temp.persist(state)?;
        Ok(View {
            freshness: "observed",
            observation: item,
        })
    } else {
        let mut item = previous.ok_or_else(|| anyhow::anyhow!("no observation for workspace"))?;
        item.review = None;
        Ok(View {
            freshness: "lastKnown",
            observation: item,
        })
    }
}
