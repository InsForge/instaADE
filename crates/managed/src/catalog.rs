use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Deserializer, Serialize};
use std::{collections::HashSet, fs, path::Path};

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Config {
    schema_version: u32,
    pub account_id: String,
    pub org_id: String,
    pub server: Server,
    #[serde(default)]
    pub presets: Vec<Preset>,
    #[serde(default)]
    pub repositories: Vec<String>,
}

fn present<'de, T: Deserialize<'de>, D: Deserializer<'de>>(d: D) -> Result<Option<T>, D::Error> {
    T::deserialize(d).map(Some)
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Server {
    #[serde(default, deserialize_with = "present")]
    pub machine_id: Option<String>,
    #[serde(default, deserialize_with = "present")]
    pub projects: Option<Vec<Project>>,
    #[serde(default, deserialize_with = "present")]
    pub max_allocations: Option<usize>,
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Project {
    pub id: String,
    pub label: String,
    pub preset_id: String,
    #[serde(
        default,
        deserialize_with = "present",
        skip_serializing_if = "Option::is_none"
    )]
    pub repository_id: Option<String>,
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Preset {
    pub id: String,
    pub name: String,
    pub source: PresetSource,
    pub vcpus: u32,
    #[serde(rename = "memMiB")]
    pub mem_mib: u32,
    pub auto_suspend_after_seconds: i64,
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq)]
#[serde(untagged, deny_unknown_fields)]
pub enum PresetSource {
    Template(String),
    Snapshot {
        #[serde(rename = "snapshotId")]
        snapshot_id: String,
    },
}

impl Config {
    pub fn load(path: &Path) -> Result<Self> {
        let config: Self = serde_json::from_slice(&fs::read(path)?)
            .map_err(|_| anyhow::anyhow!("Invalid operator configuration"))?;
        ensure!(
            config.schema_version == 1
                && !config.account_id.trim().is_empty()
                && !config.org_id.trim().is_empty(),
            "Invalid version or account scope"
        );
        let mut repositories = HashSet::new();
        for id in &config.repositories {
            ensure!(
                !id.trim().is_empty() && repositories.insert(id),
                "Missing or duplicate repository ID"
            );
        }
        let mut presets = HashSet::new();
        for preset in &config.presets {
            ensure!(
                !preset.id.trim().is_empty()
                    && presets.insert(&preset.id)
                    && !preset.name.trim().is_empty()
                    && preset.vcpus > 0
                    && preset.mem_mib > 0
                    && preset.auto_suspend_after_seconds >= 0
                    && match &preset.source {
                        PresetSource::Template(template) => template == "standard",
                        PresetSource::Snapshot { snapshot_id } => !snapshot_id.trim().is_empty(),
                    },
                "Invalid or duplicate preset"
            );
        }
        let server = &config.server;
        match (&server.machine_id, &server.projects) {
            (Some(id), None) => ensure!(
                !id.trim().is_empty() && server.max_allocations.is_none(),
                "Fixed mode requires a machine ID and no allocation limit"
            ),
            (None, Some(projects)) => {
                ensure!(
                    !projects.is_empty() && server.max_allocations != Some(0),
                    "Expected projects and a positive allocation limit"
                );
                let mut ids = HashSet::new();
                for project in projects {
                    ensure!(
                        !project.id.trim().is_empty()
                            && ids.insert(&project.id)
                            && !project.label.trim().is_empty()
                            && presets.contains(&project.preset_id)
                            && project
                                .repository_id
                                .as_ref()
                                .is_none_or(|id| repositories.contains(id)),
                        "Invalid project, duplicate ID or missing catalog reference"
                    );
                }
            }
            _ => anyhow::bail!("Set exactly one of server.machineId and server.projects"),
        }
        Ok(config)
    }

    pub fn resolve(&self, id: &str) -> Result<(&Project, &Preset)> {
        let project = self
            .server
            .projects
            .as_ref()
            .and_then(|projects| projects.iter().find(|p| p.id == id))
            .context("Project is not approved")?;
        let preset = self
            .presets
            .iter()
            .find(|p| p.id == project.preset_id)
            .context("Unknown preset")?;
        Ok((project, preset))
    }
}
