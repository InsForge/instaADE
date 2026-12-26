use crate::catalog::Config;
use anyhow::{Result, ensure};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

#[derive(Deserialize)]
#[serde(tag = "type", deny_unknown_fields)]
pub enum Request {
    #[serde(rename = "catalog")]
    Catalog {},
    #[serde(rename = "message.dispatch")]
    Send(Command),
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Command {
    pub project_id: Option<String>,
    pub thread_id: String,
    pub parent_thread_id: Option<String>,
    pub command_id: String,
    pub text: String,
}

impl Command {
    pub fn validate(&self) -> Result<()> {
        ensure!(
            [&self.thread_id, &self.command_id, &self.text]
                .into_iter()
                .all(|v| !v.trim().is_empty())
                && self.parent_thread_id.as_ref() != Some(&self.thread_id),
            "Invalid message"
        );
        Ok(())
    }
}

pub fn catalog(config: &Config) -> Value {
    let projects: Vec<_> = config
        .server
        .projects
        .iter()
        .flatten()
        .map(|p| json!({"id":p.id,"label":p.label}))
        .collect();
    json!({"projects":projects})
}
