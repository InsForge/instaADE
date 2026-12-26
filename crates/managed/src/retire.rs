use serde::{Deserialize, Serialize};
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
    min_idle_seconds: NonZeroU64,
    #[serde(default)]
    excluded_machine_ids: HashSet<String>,
}

#[derive(Deserialize)]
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

#[derive(Deserialize)]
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

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Checkout {
    machine_id: Option<String>,
    sleep_revision: Option<u64>,
    worktrees_clean: Option<bool>,
    all_pushed: Option<bool>,
    no_stashes: Option<bool>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Thread {
    settled: Option<bool>,
    idle: Option<bool>,
    unanswered: Option<bool>,
    children: Option<Vec<Thread>>,
    links: Option<Vec<Link>>,
}

#[derive(Deserialize)]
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
    candidate: bool,
    holds: Vec<String>,
}

fn fresh(timestamp: Option<u64>, parked: u64, now: u64) -> bool {
    timestamp.is_some_and(|t| t >= parked && t <= now && now - t <= 300)
}

fn inspect<'a>(
    thread: &'a Thread,
    path: &str,
    parked: u64,
    now: u64,
    seen: &mut HashSet<&'a str>,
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
                .as_deref()
                .is_some_and(|id| !id.trim().is_empty() && seen.insert(id))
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
                &format!("{path}.children[{i}]"),
                parked,
                now,
                seen,
                holds,
            );
        }
    } else {
        holds.push(format!("{path}: missing child inventory"));
    }
}

pub fn preview(
    settings: Settings,
    machines: Vec<Machine>,
    now: u64,
) -> Result<Vec<Report>, &'static str> {
    let policy = settings.retention;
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
        let id = machine.machine_id;
        if id.trim().is_empty() || !seen.insert(id.clone()) {
            return Err("expected unique, nonempty machine IDs");
        }
        let mut holds = Vec::new();
        let parked = machine.parked_at.unwrap_or_default();
        if machine.account_id.as_ref() != Some(&settings.account_id)
            || machine.org_id.as_ref() != Some(&settings.org_id)
        {
            holds.push("local ownership unconfirmed".into());
        }
        if !fresh(machine.observed_at, parked, now) {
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
        if let Some(provider) = machine.provider {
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
            if !fresh(provider.observed_at, parked, now) {
                holds.push("missing, stale or inconsistent provider observation".into());
            }
        } else {
            holds.push("missing provider observation".into());
        }
        if parked == 0 || now.saturating_sub(parked) < policy.min_idle_seconds.get() {
            holds.push("minimum idle time unconfirmed".into());
        }
        if let Some(proof) = machine.checkout {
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
        if let Some(root) = machine.root {
            inspect(&root, "root", parked, now, &mut HashSet::new(), &mut holds);
        } else {
            holds.push("missing thread evidence".into());
        }
        reports.push(Report {
            machine_id: id,
            candidate: holds.is_empty(),
            holds,
        });
    }
    Ok(reports)
}
