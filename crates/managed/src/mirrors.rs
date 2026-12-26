use anyhow::{Result, ensure};
use serde::{Deserialize, Serialize};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs::File,
    io::ErrorKind,
    num::NonZeroU64,
    path::{Path, PathBuf},
    time::{Duration, SystemTime, UNIX_EPOCH},
};
use tempfile::NamedTempFile;
use tokio::{
    io::{AsyncBufReadExt, AsyncReadExt, BufReader},
    net::UnixStream,
};

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Config {
    schema_version: u32,
    account_id: String,
    org_id: String,
    #[serde(default)]
    mirrors: Mirrors,
}

#[derive(Default, Deserialize)]
#[serde(deny_unknown_fields)]
struct Mirrors {
    #[serde(default)]
    sources: Vec<Source>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Source {
    id: String,
    local_socket: PathBuf,
    #[serde(default)]
    project_ids: Vec<String>,
    max_age_seconds: NonZeroU64,
}

#[derive(Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Observation {
    schema_version: u32,
    account_id: String,
    org_id: String,
    project_id: String,
    job_id: String,
    cursor: NonZeroU64,
    milestone: NonZeroU64,
    status: String,
    observed_at: u64,
    disposition: Option<Disposition>,
}

#[derive(Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
enum Disposition {
    Terminal,
}

#[derive(Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Entry {
    source_id: String,
    observation: Observation,
    settled: bool,
}

impl Entry {
    fn key(&self) -> (String, String, String) {
        (
            self.source_id.clone(),
            self.observation.project_id.clone(),
            self.observation.job_id.clone(),
        )
    }
}

type Jobs = BTreeMap<(String, String, String), Entry>;

struct Store {
    config: Config,
    path: PathBuf,
    jobs: Jobs,
    _lock: File,
}

impl Store {
    fn open(path: &Path) -> Result<Self> {
        let file = File::open(path)?;
        file.lock()?;
        let config: Config = serde_json::from_reader(&file)?;
        ensure!(
            config.schema_version == 1 && valid(&config.account_id) && valid(&config.org_id),
            "Invalid config version or scope"
        );
        let mut ids = BTreeSet::new();
        let mut sockets = BTreeSet::new();
        for source in &config.mirrors.sources {
            ensure!(
                valid(&source.id)
                    && ids.insert(&source.id)
                    && source.local_socket.is_absolute()
                    && sockets.insert(&source.local_socket)
                    && source.project_ids.iter().all(|id| valid(id)),
                "Invalid or duplicate mirror source"
            );
        }
        let mut state = path.as_os_str().to_owned();
        state.push(".mirrors");
        let path = PathBuf::from(state);
        let entries: Vec<Entry> = match File::open(&path) {
            Ok(f) => serde_json::from_reader(f)?,
            Err(e) if e.kind() == ErrorKind::NotFound => Vec::new(),
            Err(e) => return Err(e.into()),
        };
        let mut jobs = Jobs::new();
        for entry in entries {
            ensure!(
                config.matches(&entry.observation),
                "Saved mirror belongs to another scope or version"
            );
            ensure!(
                jobs.insert(entry.key(), entry).is_none(),
                "Duplicate saved job"
            );
        }
        Ok(Self {
            config,
            path,
            jobs,
            _lock: file,
        })
    }

    fn save(&self) -> Result<()> {
        let mut temp = NamedTempFile::new_in(self.path.parent().unwrap())?;
        serde_json::to_writer(&mut temp, &self.jobs.values().collect::<Vec<_>>())?;
        temp.as_file().sync_all()?;
        temp.persist(&self.path)?;
        Ok(())
    }
}

fn valid(value: &str) -> bool {
    !value.trim().is_empty() && !value.contains(char::is_control)
}

impl Config {
    fn matches(&self, obs: &Observation) -> bool {
        obs.schema_version == 1
            && obs.account_id == self.account_id
            && obs.org_id == self.org_id
            && valid(&obs.project_id)
            && valid(&obs.job_id)
            && valid(&obs.status)
    }

    fn sources<'a>(&'a self, project: &'a str) -> impl Iterator<Item = &'a Source> {
        self.mirrors
            .sources
            .iter()
            .filter(move |s| s.project_ids.iter().any(|id| id == project))
    }
}

fn now() -> Result<u64> {
    Ok(SystemTime::now().duration_since(UNIX_EPOCH)?.as_secs())
}

async fn read_feed(config: &Config, source: &Source) -> Result<Vec<Observation>> {
    let socket = UnixStream::connect(&source.local_socket).await?;
    let mut line = Vec::new();
    BufReader::new(socket.take(1024 * 1024))
        .read_until(b'\n', &mut line)
        .await?;
    ensure!(line.ends_with(b"\n"), "Incomplete mirror feed");
    let observations: Vec<Observation> = serde_json::from_slice(&line)?;
    let now = now()?;
    ensure!(
        observations.iter().all(|o| config.matches(o)
            && source.project_ids.contains(&o.project_id)
            && o.observed_at <= now),
        "Invalid mirror observation"
    );
    Ok(observations)
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct View {
    project_id: String,
    cards: Vec<Card>,
    stale_sources: Vec<String>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct Card {
    source_id: String,
    project_id: String,
    job_id: String,
    cursor: NonZeroU64,
    milestone: NonZeroU64,
    status: String,
    observed_at: u64,
    settled: bool,
    stale: bool,
}

pub fn show(path: &Path, project: &str) -> Result<View> {
    ensure!(valid(project), "Missing project");
    let mut store = Store::open(path)?;
    let mut view = View {
        project_id: project.into(),
        cards: vec![],
        stale_sources: vec![],
    };
    let mut changed = false;
    let mut current = BTreeMap::new();
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()?;
    for source in store.config.sources(project) {
        let result = runtime.block_on(async {
            tokio::time::timeout(Duration::from_secs(2), read_feed(&store.config, source)).await
        });
        let Ok(Ok(batch)) = result else {
            view.stale_sources.push(source.id.clone());
            continue;
        };
        for observation in batch {
            let mut entry = Entry {
                source_id: source.id.clone(),
                observation,
                settled: false,
            };
            let key = entry.key();
            if let Some(old) = store.jobs.get(&key) {
                let prior = &old.observation;
                if prior == &entry.observation {
                    current.insert(key, source.max_age_seconds);
                    continue;
                }
                if prior.disposition.is_some()
                    || entry.observation.cursor <= prior.cursor
                    || entry.observation.milestone < prior.milestone
                {
                    continue;
                }
                entry.settled = old.settled && prior.milestone == entry.observation.milestone;
            }
            current.insert(key.clone(), source.max_age_seconds);
            store.jobs.insert(key, entry);
            changed = true;
        }
    }
    if changed {
        store.save()?;
    }
    let now = now()?;
    for (key, entry) in store.jobs {
        let obs = entry.observation;
        if obs.project_id != project
            || obs.disposition.is_some()
            || !store
                .config
                .sources(project)
                .any(|s| s.id == entry.source_id)
        {
            continue;
        }
        let stale = current
            .get(&key)
            .is_none_or(|age| now < obs.observed_at || now - obs.observed_at > age.get());
        view.cards.push(Card {
            source_id: entry.source_id,
            project_id: obs.project_id,
            job_id: obs.job_id,
            cursor: obs.cursor,
            milestone: obs.milestone,
            status: obs.status,
            observed_at: obs.observed_at,
            settled: entry.settled,
            stale,
        });
    }
    Ok(view)
}

pub fn settle(
    path: &Path,
    project: &str,
    source: &str,
    job: &str,
    cursor: NonZeroU64,
) -> Result<()> {
    let mut store = Store::open(path)?;
    ensure!(
        store.config.sources(project).any(|s| s.id == source),
        "Source unavailable for project"
    );
    let entry = store
        .jobs
        .get_mut(&(source.into(), project.into(), job.into()))
        .ok_or_else(|| anyhow::anyhow!("Unknown job"))?;
    ensure!(
        entry.observation.disposition.is_none() && entry.observation.cursor == cursor,
        "Job changed, refresh before settling"
    );
    entry.settled = true;
    store.save()
}
