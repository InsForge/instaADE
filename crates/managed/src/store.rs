use crate::{
    catalog::{Config, Preset, Project},
    projection::Command,
};
use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use std::{
    fs::{self, File},
    io::ErrorKind,
    os::unix::fs::MetadataExt,
    path::PathBuf,
};
use uuid::Uuid;

#[derive(Serialize, Deserialize)]
pub struct State {
    account: String,
    org: String,
    fixed: Option<String>,
    pub roots: Vec<Root>,
}

#[derive(Clone, Serialize, Deserialize)]
pub struct Root {
    pub key: String,
    pub project: Option<Project>,
    pub preset: Option<Preset>,
    pub image: Option<String>,
    pub creating: bool,
    pub machine: Option<String>,
    pub workspace: Option<String>,
    pub closed: bool,
    pub commands: Vec<Command>,
    pub delivered: usize,
    pub sending: bool,
}

impl Root {
    pub fn approved(&self, config: &Config) -> Result<()> {
        if let Some(project) = &self.project {
            let (current, _) = config.resolve(&project.id)?;
            ensure!(
                current.repository_id == project.repository_id
                    && current.preset_id == project.preset_id,
                "Project binding changed"
            );
        }
        Ok(())
    }
}

impl State {
    pub fn reserve(&mut self, cfg: &Config, msg: Command) -> Result<usize> {
        msg.validate()?;
        let mut existing = None;
        let mut parent = None;
        for (i, r) in self.roots.iter().enumerate() {
            for c in &r.commands {
                if c.command_id == msg.command_id {
                    ensure!(*c == msg, "Conflicting command ID");
                    r.approved(cfg)?;
                    return Ok(i);
                }
                if c.thread_id == msg.thread_id {
                    existing = Some(i);
                }
                if Some(&c.thread_id) == msg.parent_thread_id.as_ref() {
                    parent = Some(i)
                }
            }
        }
        ensure!(
            msg.parent_thread_id.is_none() || parent.is_some(),
            "Unknown parent"
        );
        if let Some(i) = existing.or(parent) {
            let r = &mut self.roots[i];
            ensure!(
                !r.closed
                    && r.project.as_ref().map(|p| &p.id) == msg.project_id.as_ref()
                    && parent.is_none_or(|p| p == i),
                "Thread binding mismatch"
            );
            ensure!(
                existing.is_none()
                    || msg.parent_thread_id.is_none()
                    || r.commands.iter().any(|c| c.thread_id == msg.thread_id
                        && c.parent_thread_id == msg.parent_thread_id),
                "Cannot reparent a thread"
            );
            r.approved(cfg)?;
            r.commands.push(msg);
            return Ok(i);
        }
        let (project, preset) = if let Some(id) = &msg.project_id {
            let (p, s) = cfg.resolve(id)?;
            ensure!(
                self.roots.iter().filter(|r| !r.closed).count()
                    < cfg.server.max_allocations.unwrap_or(1),
                "Allocation limit reached"
            );
            (Some(p.clone()), Some(s.clone()))
        } else {
            ensure!(self.fixed.is_some(), "Missing project");
            (None, None)
        };
        self.roots.push(Root {
            key: Uuid::new_v4().to_string(),
            project,
            preset,
            image: None,
            creating: false,
            machine: self.fixed.clone(),
            workspace: None,
            closed: false,
            commands: vec![msg],
            delivered: 0,
            sending: false,
        });
        Ok(self.roots.len() - 1)
    }
}

pub struct Store {
    pub dir: PathBuf,
    config: PathBuf,
}

impl Store {
    pub fn open(dir: PathBuf, config: PathBuf) -> Result<Self> {
        let meta = fs::symlink_metadata(&dir)?;
        ensure!(
            dir.is_absolute()
                && meta.is_dir()
                && meta.mode() & 0o077 == 0
                && meta.uid() == fs::metadata("/proc/self")?.uid(),
            "Expected a private service directory"
        );
        Ok(Self { dir, config })
    }
    pub fn lock(&self, name: &str) -> Result<File> {
        let file = File::create(self.dir.join(name))?;
        file.lock()?;
        Ok(file)
    }
    pub fn read<T>(&self, f: impl FnOnce(&State, &Config) -> Result<T>) -> Result<T> {
        let (_lock, state, cfg) = self.load()?;
        f(&state, &cfg)
    }
    fn load(&self) -> Result<(File, State, Config)> {
        let _lock = self.lock("state.lock")?;
        let cfg = Config::load(&self.config)?;
        let path = self.dir.join("routes.json");
        let state: State = match fs::read(&path) {
            Ok(data) => serde_json::from_slice(&data).context("Unreadable route state")?,
            Err(e) if e.kind() == ErrorKind::NotFound => State {
                account: cfg.account_id.clone(),
                org: cfg.org_id.clone(),
                fixed: cfg.server.machine_id.clone(),
                roots: vec![],
            },
            Err(e) => return Err(e.into()),
        };
        ensure!(
            state.account == cfg.account_id
                && state.org == cfg.org_id
                && state.fixed == cfg.server.machine_id,
            "State scope mismatch"
        );
        Ok((_lock, state, cfg))
    }
    pub fn edit<T>(&self, f: impl FnOnce(&mut State, &Config) -> Result<T>) -> Result<T> {
        let (_lock, mut state, cfg) = self.load()?;
        let path = self.dir.join("routes.json");
        let result = f(&mut state, &cfg)?;
        let tmp = self.dir.join("routes.tmp");
        let file = File::create(&tmp)?;
        serde_json::to_writer(&file, &state)?;
        file.sync_all()?;
        fs::rename(tmp, path)?;
        File::open(&self.dir)?.sync_all()?;
        Ok(result)
    }
}
