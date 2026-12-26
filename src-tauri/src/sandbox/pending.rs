use std::io::Write;
use std::path::PathBuf;
use std::sync::OnceLock;

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};

use super::{SandboxError, local_err, new_key};
use crate::ade::Ade;
use crate::api::{CreateMachineRequest, Me};
use crate::gate::{Gate, guarded};

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct View {
    pub id: String,
    pub name: String,
}

#[derive(Clone, PartialEq, Serialize, Deserialize)]
pub struct Scope {
    server: Vec<u8>,
    user: i64,
    workspace_key: Option<String>,
    org: Option<String>,
}

impl Scope {
    #[cfg(test)]
    pub fn test() -> Self {
        Self {
            server: vec![],
            user: 7,
            workspace_key: None,
            org: None,
        }
    }

    pub fn new(base: &url::Url, me: &Me, org: Option<String>) -> Self {
        Self {
            server: ring::digest::digest(&ring::digest::SHA256, base.as_str().as_bytes())
                .as_ref()
                .to_vec(),
            user: me.user_id,
            workspace_key: me.org_id.clone(),
            org,
        }
    }
}

#[derive(Clone, Serialize, Deserialize)]
pub struct Entry {
    scope: Scope,
    pub id: String,
    pub key: String,
    pub body: CreateMachineRequest,
    pub ade: Option<Ade>,
    started: DateTime<Utc>,
    pub operation: Option<String>,
    pub dismissed: bool,
}

impl Entry {
    pub fn view(&self) -> View {
        View {
            id: self.id.clone(),
            name: self.body.name.clone(),
        }
    }

    pub fn within_retention(&self) -> bool {
        let age = Utc::now() - self.started;
        age >= chrono::Duration::zero()
            && age < chrono::Duration::days(7) - chrono::Duration::minutes(5)
    }
}

#[derive(Default)]
pub struct Store {
    pub path: OnceLock<PathBuf>,
    pub active: tokio::sync::Mutex<()>,
}

fn unavailable() -> SandboxError {
    local_err(
        "pending_create",
        "Could not read or save pending sandbox requests.".into(),
    )
}

pub fn unresolved() -> SandboxError {
    local_err("unresolved_create", "Check the existing sandbox request in this workspace before creating another with this name.".into())
}

pub struct Pending<'a> {
    pub retry: Option<&'a str>,
    pub store: &'a Store,
    pub scope: Scope,
    pub gate: &'a dyn Gate,
}

impl Pending<'_> {
    fn read(&self) -> Result<Vec<Entry>, SandboxError> {
        let Some(path) = self.store.path.get() else {
            return if cfg!(test) {
                Ok(Vec::new())
            } else {
                Err(unavailable())
            };
        };
        match std::fs::read(path) {
            Ok(bytes) => serde_json::from_slice(&bytes).map_err(|_| unavailable()),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound && !path.is_symlink() => {
                Ok(Vec::new())
            }
            Err(_) => Err(unavailable()),
        }
    }

    fn edit<T>(
        &self,
        change: impl FnOnce(&mut Vec<Entry>) -> Result<T, SandboxError>,
    ) -> Result<T, SandboxError> {
        guarded(self.gate, || {
            let mut entries = self.read()?;
            let result = change(&mut entries)?;
            if let Some(path) = self.store.path.get() {
                let dir = path.parent().ok_or_else(unavailable)?;
                std::fs::create_dir_all(dir).map_err(|_| unavailable())?;
                let tmp = path.with_extension(new_key());
                let mut options = std::fs::OpenOptions::new();
                #[cfg(unix)]
                std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
                let mut file = options
                    .write(true)
                    .create_new(true)
                    .open(&tmp)
                    .map_err(|_| unavailable())?;
                let bytes = serde_json::to_vec(&entries).map_err(|_| unavailable())?;
                let write = file
                    .write_all(&bytes)
                    .and_then(|_| file.sync_all())
                    .and_then(|_| std::fs::rename(&tmp, path));
                #[cfg(unix)]
                let write = write.and_then(|_| std::fs::File::open(dir)?.sync_all());
                if write.is_err() {
                    let _ = std::fs::remove_file(tmp);
                    return Err(unavailable());
                }
            }
            Ok(result)
        })
        .ok_or_else(unavailable)?
    }

    pub fn visible(&self) -> Result<Vec<Entry>, SandboxError> {
        Ok(self
            .read()?
            .into_iter()
            .filter(|e| e.scope == self.scope && !e.dismissed)
            .collect())
    }

    pub fn find(&self, name: &str) -> Result<Option<Entry>, SandboxError> {
        let entry = self.read()?.into_iter().find(|e| {
            e.scope.server == self.scope.server
                && e.scope.user == self.scope.user
                && (e.scope.org == self.scope.org
                    || e.scope.org.is_none()
                    || self.scope.org.is_none())
                && e.body.name.eq_ignore_ascii_case(name)
        });
        if entry.as_ref().is_some_and(|e| e.scope != self.scope) {
            return Err(unresolved());
        }
        Ok(entry)
    }

    pub fn begin(
        &self,
        body: CreateMachineRequest,
        ade: Option<Ade>,
    ) -> Result<Entry, SandboxError> {
        self.edit(|entries| {
            let entry = Entry {
                scope: self.scope.clone(),
                id: new_key(),
                key: new_key(),
                body,
                ade,
                started: Utc::now(),
                operation: None,
                dismissed: false,
            };
            entries.push(entry.clone());
            Ok(entry)
        })
    }

    pub fn accepted(&self, id: &str, operation: &str) -> Result<(), SandboxError> {
        self.edit(|entries| {
            if let Some(e) = entries
                .iter_mut()
                .find(|e| e.scope == self.scope && e.id == id)
            {
                e.operation = Some(operation.into());
            }
            Ok(())
        })
    }

    pub fn finish(&self, id: &str) -> Result<(), SandboxError> {
        self.edit(|entries| {
            entries.retain(|e| e.scope != self.scope || e.id != id);
            Ok(())
        })
    }

    pub fn dismiss(&self, id: &str) -> Result<(), SandboxError> {
        let _active = self.store.active.try_lock().map_err(|_| unresolved())?;
        self.edit(|entries| {
            let entry = entries
                .iter_mut()
                .find(|e| e.scope == self.scope && e.id == id)
                .ok_or_else(unresolved)?;
            entry.dismissed = true;
            Ok(())
        })
    }
}
