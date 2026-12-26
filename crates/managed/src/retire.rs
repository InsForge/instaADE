use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{collections::HashSet, num::NonZeroU64};

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Settings {
    schema_version: u32,
    account_id: String,
    org_id: String,
    retention: Retention,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Retention {
    #[serde(default)]
    allow_apply: bool,
    state_dir: Option<std::path::PathBuf>,
    min_idle_seconds: NonZeroU64,
    #[serde(default)]
    excluded_machine_ids: HashSet<String>,
}

#[derive(Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Machine {
    account_id: Option<String>,
    org_id: Option<String>,
    observed_at: Option<u64>,
    pending_operations: Option<bool>,
    machine_id: String,
    sleep_revision: Option<u64>,
    parked_at: Option<u64>,
    excluded: Option<bool>,
    provider: Option<Provider>,
    checkout: Option<Checkout>,
    root: Option<Thread>,
}

#[derive(Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Provider {
    account_id: Option<String>,
    org_id: Option<String>,
    machine_id: Option<String>,
    state: Option<String>,
    desired_state: Option<String>,
    revision: Option<u64>,
    observed_at: Option<u64>,
}

#[derive(Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Checkout {
    machine_id: Option<String>,
    sleep_revision: Option<u64>,
    worktrees_clean: Option<bool>,
    all_pushed: Option<bool>,
    no_stashes: Option<bool>,
}

#[derive(Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Thread {
    settled: Option<bool>,
    idle: Option<bool>,
    unanswered: Option<bool>,
    children: Option<Vec<Thread>>,
    links: Option<Vec<Link>>,
}

#[derive(Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Link {
    id: Option<String>,
    state: Option<String>,
    verified_at: Option<u64>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Report {
    machine_id: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    report_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    sleep_revision: Option<u64>,
    candidate: bool,
    holds: Vec<String>,
}

fn fresh(timestamp: Option<u64>, parked: u64, now: u64) -> bool {
    timestamp.is_some_and(|t| t >= parked && t <= now && now - t <= 300)
}

fn inspect(
    thread: &Thread,
    seen: &mut HashSet<String>,
    path: &str,
    parked: u64,
    now: u64,
    holds: &mut Vec<String>,
) {
    if thread.settled != Some(true) {
        holds.push(format!("{path}: no explicit settlement"));
    }
    if thread.idle != Some(true) {
        holds.push(format!("{path}: active or unknown work"));
    }
    if thread.unanswered != Some(false) {
        holds.push(format!("{path}: unanswered work or unknown questions"));
    }
    if let Some(links) = &thread.links {
        for (i, link) in links.iter().enumerate() {
            let at = format!("{path}.links[{i}]");
            if !link
                .id
                .as_ref()
                .is_some_and(|id| !id.trim().is_empty() && seen.insert(id.trim().to_owned()))
            {
                holds.push(format!("{at}: missing or duplicate link identity"));
            }
            if !matches!(link.state.as_deref(), Some("closed" | "merged")) {
                holds.push(format!("{at}: open or unknown status"));
            }
            if !fresh(link.verified_at, parked, now) {
                holds.push(format!("{at}: missing, stale or future verification"));
            }
        }
    } else {
        holds.push(format!("{path}: missing link inventory"));
    }
    if let Some(children) = &thread.children {
        for (i, child) in children.iter().enumerate() {
            inspect(
                child,
                seen,
                &format!("{path}.children[{i}]"),
                parked,
                now,
                holds,
            );
        }
    } else {
        holds.push(format!("{path}: missing child inventory"));
    }
}

pub fn preview(
    settings: &Settings,
    machines: &[Machine],
    now: u64,
    observed_since: u64,
) -> Result<Vec<Report>, &'static str> {
    let policy = &settings.retention;
    if settings.schema_version != 1
        || settings.account_id.trim().is_empty()
        || settings.org_id.trim().is_empty()
        || policy
            .excluded_machine_ids
            .iter()
            .any(|id| id.trim().is_empty())
    {
        return Err("expected schemaVersion 1 and nonempty identifiers");
    }
    let mut seen = HashSet::new();
    let mut reports = Vec::new();
    for machine in machines {
        let bytes = serde_json::to_vec(&machine).map_err(|_| "invalid evidence")?;
        let id = machine.machine_id.clone();
        if id.trim().is_empty() || !seen.insert(id.clone()) {
            return Err("expected unique, nonempty machine IDs");
        }
        let mut holds = Vec::new();
        let parked = machine.parked_at.unwrap_or_default();
        let earliest = parked.max(observed_since);
        if machine.account_id.as_ref() != Some(&settings.account_id)
            || machine.org_id.as_ref() != Some(&settings.org_id)
        {
            holds.push("local ownership unconfirmed".into());
        }
        if !fresh(machine.observed_at, earliest, now) {
            holds.push("missing, stale or inconsistent local observation".into());
        }
        if machine.pending_operations != Some(false) {
            holds.push("pending or unknown operations".into());
        }
        if policy.excluded_machine_ids.contains(&id) {
            holds.push("excluded by retention policy".into());
        }
        if machine.excluded != Some(false) {
            holds.push("excluded by owner or exclusion unknown".into());
        }
        let revision = machine.sleep_revision.filter(|r| *r > 0);
        if revision.is_none() {
            holds.push("missing sleep revision".into());
        }
        if let Some(provider) = &machine.provider {
            if provider.machine_id.as_ref() != Some(&id)
                || provider.account_id.as_ref() != Some(&settings.account_id)
                || provider.org_id.as_ref() != Some(&settings.org_id)
            {
                holds.push("provider ownership unconfirmed".into());
            }
            if provider.state.as_deref() != Some("suspended")
                || provider.desired_state.is_some()
                || provider.revision != revision
            {
                holds.push("provider does not confirm this sleep".into());
            }
            if !fresh(provider.observed_at, earliest, now) {
                holds.push("missing, stale or inconsistent provider observation".into());
            }
        } else {
            holds.push("missing provider observation".into());
        }
        if parked == 0 || now.saturating_sub(parked) < policy.min_idle_seconds.get() {
            holds.push("minimum idle time unconfirmed".into());
        }
        if let Some(proof) = &machine.checkout {
            if proof.machine_id.as_ref() != Some(&id) || proof.sleep_revision != revision {
                holds.push("checkout proof belongs to another machine or sleep".into());
            }
            if proof.worktrees_clean != Some(true) {
                holds.push("dirty or uninspected worktrees".into());
            }
            if proof.all_pushed != Some(true) {
                holds.push("unpushed or unverified commits".into());
            }
            if proof.no_stashes != Some(true) {
                holds.push("stashes present or unchecked".into());
            }
        } else {
            holds.push("missing checkout proof".into());
        }
        if let Some(root) = &machine.root {
            inspect(root, &mut HashSet::new(), "root", earliest, now, &mut holds);
        } else {
            holds.push("missing thread evidence".into());
        }
        reports.push(Report {
            report_id: holds
                .is_empty()
                .then(|| format!("{:x}", Sha256::digest(bytes))),
            sleep_revision: revision.filter(|_| holds.is_empty()),
            machine_id: id,
            candidate: holds.is_empty(),
            holds,
        });
    }
    Ok(reports)
}

#[cfg(unix)]
pub use apply::apply;

#[cfg(unix)]
mod apply {
    use super::*;
    use crate::{Result, now};
    use serde_json::json;
    use std::{
        fs::File,
        io::{self, BufRead, BufReader, Write},
        os::unix::{fs::PermissionsExt, net::UnixStream},
        path::Path,
        time::Duration,
    };

    #[derive(Serialize, Deserialize, PartialEq)]
    #[serde(rename_all = "camelCase", deny_unknown_fields)]
    struct Scope {
        account_id: String,
        org_id: String,
        machine_id: String,
        sleep_revision: u64,
        report_id: String,
    }

    #[derive(Serialize, Deserialize)]
    #[serde(rename_all = "camelCase", deny_unknown_fields)]
    struct Record {
        scope: Scope,
        operator_id: String,
        intended_at: u64,
        #[serde(skip_serializing_if = "Option::is_none")]
        absence_confirmed_at: Option<u64>,
    }

    #[derive(Deserialize)]
    #[serde(
        tag = "status",
        rename_all = "camelCase",
        rename_all_fields = "camelCase",
        deny_unknown_fields
    )]
    enum Reply {
        ApprovedAndFenced {
            scope: Scope,
            operator_id: String,
            evidence: Box<Machine>,
        },
        Absent {
            scope: Scope,
        },
    }

    fn exchange(stream: &mut BufReader<UnixStream>, request: serde_json::Value) -> Result<Reply> {
        writeln!(stream.get_mut(), "{request}")?;
        let mut line = String::new();
        stream.read_line(&mut line)?;
        if !line.ends_with('\n') {
            return Err("adapter disconnected without confirmation".into());
        }
        Ok(serde_json::from_str(&line)?)
    }

    fn persist(dir: &Path, path: &Path, record: &Record) -> Result<()> {
        let mut file = tempfile::NamedTempFile::new_in(dir)?;
        serde_json::to_writer(&mut file, record)?;
        file.as_file().sync_all()?;
        file.persist(path)?;
        File::open(dir)?.sync_all()?;
        Ok(())
    }

    fn check(
        settings: &Settings,
        machines: &[Machine],
        scope: &Scope,
        fence_requested_at: Option<u64>,
    ) -> Result<()> {
        let reports = preview(
            settings,
            machines,
            now()?,
            fence_requested_at.unwrap_or_default(),
        )?;
        if !reports.iter().any(|r| {
            r.machine_id == scope.machine_id
                && r.sleep_revision == Some(scope.sleep_revision)
                && r.candidate
                && (fence_requested_at.is_some() || r.report_id.as_ref() == Some(&scope.report_id))
        }) {
            return Err("stale, held or mismatched retirement target".into());
        }
        Ok(())
    }

    pub fn apply(settings: &Settings, report: &str, machine: &str, revision: u64) -> Result<()> {
        let policy = &settings.retention;
        preview(settings, &[], now()?, 0)?;
        let dir = policy
            .state_dir
            .as_deref()
            .filter(|p| p.is_absolute())
            .ok_or("apply requires an absolute retention.stateDir")?;
        if dir.metadata()?.permissions().mode() & 0o077 != 0 {
            return Err("retirement directory must be private".into());
        }
        let scope = Scope {
            account_id: settings.account_id.clone(),
            org_id: settings.org_id.clone(),
            machine_id: machine.into(),
            sleep_revision: revision,
            report_id: report.into(),
        };
        let key = format!(
            "{:x}",
            Sha256::digest(serde_json::to_vec(&(
                &scope.account_id,
                &scope.org_id,
                machine
            ))?)
        );
        let lock = File::options()
            .create(true)
            .truncate(false)
            .write(true)
            .open(dir.join(format!("{key}.lock")))?;
        lock.try_lock()?;
        let path = dir.join(format!("{key}.json"));
        let previous = match File::open(&path) {
            Ok(file) => {
                let record: Record = serde_json::from_reader(file)?;
                if record.scope != scope {
                    return Err("another retirement already recorded for this machine".into());
                }
                if record.absence_confirmed_at.is_some() {
                    println!("{}", serde_json::to_string(&record)?);
                    return Ok(());
                }
                Some(record)
            }
            Err(e) if e.kind() == io::ErrorKind::NotFound => None,
            Err(e) => return Err(e.into()),
        };
        let original = if previous.is_none() {
            if !policy.allow_apply {
                return Err("retention.allowApply is disabled".into());
            }
            let machines: Vec<Machine> = serde_json::from_reader(io::stdin().lock())?;
            check(settings, &machines, &scope, None)?;
            machines
        } else {
            vec![]
        };
        let socket = UnixStream::connect(dir.join("retire.sock"))?;
        let timeout = Some(Duration::from_secs(30));
        socket.set_read_timeout(timeout)?;
        socket.set_write_timeout(timeout)?;
        let mut stream = BufReader::new(socket);
        let (mut record, action) = if let Some(record) = previous {
            (record, "confirmAbsence")
        } else {
            let requested_at = now()?;
            let Reply::ApprovedAndFenced {
                scope: approved,
                operator_id,
                evidence,
            } = exchange(
                &mut stream,
                json!({"action":"authorizeAndFence","scope":scope}),
            )?
            else {
                return Err("no direct writer fence".into());
            };
            if approved != scope || operator_id.trim().is_empty() {
                return Err("missing or mismatched operator approval".into());
            }
            check(settings, &original, &scope, None)?;
            check(
                settings,
                std::slice::from_ref(&*evidence),
                &scope,
                Some(requested_at),
            )?;
            let record = Record {
                scope,
                operator_id,
                intended_at: now()?,
                absence_confirmed_at: None,
            };
            persist(dir, &path, &record)?;
            check(settings, &original, &record.scope, None)?;
            check(
                settings,
                std::slice::from_ref(&*evidence),
                &record.scope,
                Some(requested_at),
            )?;
            (record, "deleteAndConfirmAbsence")
        };
        match exchange(&mut stream, json!({"action":action,"scope":record.scope}))? {
            Reply::Absent { scope } if scope == record.scope => {
                record.absence_confirmed_at = Some(now()?);
                persist(dir, &path, &record)?;
                println!("{}", serde_json::to_string(&record)?);
                Ok(())
            }
            _ => Err("retirement pending provider confirmation".into()),
        }
    }
}
