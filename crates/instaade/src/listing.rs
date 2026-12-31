use crate::{
    profiles::{Store, Whoami, has_bin},
    terminal::{self, Loading, clean},
};
use serde_json::{Value, json};
use std::{
    collections::{BTreeMap, HashSet},
    ffi::OsString,
    io::{self, IsTerminal},
    sync::{
        atomic::{AtomicUsize, Ordering},
        mpsc,
    },
    thread,
};
type Workspaces = BTreeMap<String, String>;

#[derive(Default)]
struct Options<'a> {
    json: bool,
    org: Option<&'a str>,
    interactive: bool,
    quiet: bool,
}

impl<'a> Options<'a> {
    fn parse(args: &'a [OsString], machines: bool) -> Result<Self, String> {
        let mut options = Self::default();
        let mut it = args.iter();
        while let Some(arg) = it.next() {
            match arg.to_str() {
                Some("--json") => options.json = true,
                Some("--no-progress") => options.quiet = true,
                Some("--interactive" | "-i") if machines => options.interactive = true,
                Some("--all" | "--all-profiles") if machines => {}
                Some("--org") if machines => {
                    options.org = Some(
                        it.next()
                            .and_then(|v| v.to_str())
                            .ok_or("--org needs a workspace")?,
                    )
                }
                _ => {
                    return Err(format!(
                        "Unsupported listing option: {}",
                        arg.to_string_lossy()
                    ));
                }
            }
        }
        if options.interactive
            && (options.json || !terminal::available() || !io::stdin().is_terminal())
        {
            return Err(
                "--interactive requires a terminal and cannot be combined with --json".into(),
            );
        }
        Ok(options)
    }
}

// Bound the number of concurrent instabox children. Only the calling thread
// renders. Return results in registration order for deterministic JSON/pipes.
fn gather<T: Sync, R: Send>(
    jobs: &[T],
    work: impl Fn(&T) -> R + Sync,
    mut ready: impl FnMut(usize, &R),
) -> Vec<R> {
    let next = AtomicUsize::new(0);
    let (tx, rx) = mpsc::channel();
    thread::scope(|scope| {
        for _ in 0..jobs.len().min(4) {
            let (tx, work, next) = (tx.clone(), &work, &next);
            scope.spawn(move || {
                loop {
                    let i = next.fetch_add(1, Ordering::Relaxed);
                    let Some(job) = jobs.get(i) else { break };
                    if tx.send((i, work(job))).is_err() {
                        break;
                    }
                }
            });
        }
        drop(tx);
        let mut results = Vec::with_capacity(jobs.len());
        for (i, value) in rx {
            ready(i, &value);
            results.push((i, value));
        }
        results.sort_unstable_by_key(|v| v.0);
        results.into_iter().map(|(_, v)| v).collect()
    })
}

fn machines(
    store: &Store,
    profile: Option<&str>,
    email: &str,
    orgs: &Workspaces,
    filter: Option<&str>,
) -> Result<Vec<Value>, String> {
    let boxes = store.query(profile, &["ls"])?;
    let mut rows = vec![];
    for m in boxes.as_array().ok_or("Invalid machine list")? {
        let org_id = m["orgId"].as_str().unwrap_or("");
        let org_name = orgs.get(org_id).map(String::as_str).unwrap_or(org_id);
        if filter.is_some_and(|o| o != org_id && o != org_name) {
            continue;
        }
        rows.push(json!({"account":email,"profile":profile,"org":org_name,"orgId":org_id,"id":m["id"],"name":m["name"],"state":m["state"]}));
    }
    Ok(rows)
}

fn workspaces(store: &Store, profile: Option<&str>) -> Result<Workspaces, String> {
    let data = store.query(profile, &["workspace", "ls"])?;
    Ok(data
        .get("orgs")
        .unwrap_or(&data)
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|o| Some((o["id"].as_str()?.into(), o["name"].as_str()?.into())))
        .collect())
}

struct Login<'a> {
    profile: Option<&'a str>,
    email: String,
    index: usize,
}

pub fn list(store: &Store, args: &[OsString], show_machines: bool) -> Result<i32, String> {
    let opts = Options::parse(args, show_machines)?;
    let loading = Loading::new(opts.json, !opts.quiet);
    if !has_bin(&store.bin) {
        return Err(format!(
            "could not find {}. Install the instabox CLI from https://instabox.sh",
            store.bin.to_string_lossy()
        ));
    }
    let selected = store.selected()?;
    let profiles = store.read_profiles()?;
    let mut errors = vec![];
    let mut rows = vec![];
    let mut identities: Vec<Value> = vec![];
    let signed_out = |label: &str, email: Option<&str>| json!({"profile":label,"email":email,"signedIn":false,"aliases":[],"workspaces":[]});
    let mut jobs: Vec<Option<&str>> = Vec::new();
    if store.has_default_login() {
        jobs.push(None)
    }
    for (name, meta) in &profiles {
        if let Err(e) = store.check_path(name) {
            errors.push(format!("{name}: {e}"));
        } else if store.is_signed_in(name) {
            jobs.push(Some(name.as_str()));
            continue;
        }
        // A profile that nobody signed in is not a failure.
        identities.push(signed_out(name, meta.email.as_deref()));
    }

    let mut seen = HashSet::new();
    let mut pending = Vec::new();
    let mut remaining: BTreeMap<_, _> = jobs
        .iter()
        .enumerate()
        .map(|(i, profile)| (i, profile.unwrap_or("default sign-in")))
        .collect();
    loading.phase(jobs.len(), "Checking sign-ins");
    let checks = gather(
        &jobs,
        |profile| store.whoami(*profile),
        |i, _: &Option<Whoami>| {
            remaining.remove(&i);
            loading.completed(last(&remaining));
        },
    );
    // One account can have more than one sign-in here: it is listed once. Each sign-in is read,
    // since an API key may reach less than a sign-in of the same user.
    for (profile, me) in jobs.iter().copied().zip(checks) {
        let label = profile.unwrap_or("@default");
        let Some(me) = me else {
            errors.push(format!("{label}: sign-in unavailable"));
            let email = profile.and_then(|p| profiles[p].email.as_deref());
            identities.push(signed_out(label, email));
            continue;
        };
        let email = me.email.unwrap_or_else(|| label.to_owned());
        let id = me.user_id.unwrap_or_else(|| email.clone());
        let index = if let Some(i) = identities.iter().position(|r| r["userId"] == id) {
            if let Some(aliases) = identities[i]["aliases"].as_array_mut() {
                aliases.push(json!(label));
            }
            i
        } else {
            identities.push(json!({"profile":label,"email":email,"userId":id,"signedIn":true,"aliases":[],"workspaces":[]}));
            identities.len() - 1
        };
        seen.insert(id);
        pending.push(Login {
            profile,
            email,
            index,
        });
    }
    let mut remaining: BTreeMap<_, _> = pending
        .iter()
        .enumerate()
        .map(|(i, j)| (i, j.email.as_str()))
        .collect();
    loading.phase(
        pending.len(),
        if show_machines {
            "Reading workspaces and machines"
        } else {
            "Reading workspaces"
        },
    );
    let mut shown = HashSet::new();
    let results = gather(
        &pending,
        |job| {
            let orgs = workspaces(store, job.profile);
            let result = if show_machines {
                let names = orgs.as_ref().cloned().unwrap_or_default();
                machines(store, job.profile, &job.email, &names, opts.org)
            } else {
                Ok(vec![])
            };
            (orgs, result)
        },
        |i, (_, result)| {
            remaining.remove(&i);
            loading.completed(last(&remaining));
            if !opts.interactive
                && let Ok(group) = result
            {
                let new: Vec<Value> = group
                    .iter()
                    .filter(|r| shown.insert(r["id"].to_string()))
                    .cloned()
                    .collect();
                loading.show_account(&pending[i].email, &new)
            }
        },
    );
    let mut listed = HashSet::new();
    for (job, (orgs, result)) in pending.into_iter().zip(results) {
        match orgs {
            Ok(orgs) => {
                let names = &mut identities[job.index]["workspaces"];
                if let Some(names) = names.as_array_mut() {
                    for name in orgs.values().map(|n| json!(n)) {
                        if !names.contains(&name) {
                            names.push(name);
                        }
                    }
                }
            }
            Err(e) => errors.push(format!("{}: {e}", job.email)),
        }
        match result {
            Ok(group) => rows.extend(
                group
                    .into_iter()
                    .filter(|r| listed.insert(r["id"].to_string())),
            ),
            Err(e) => errors.push(format!("{}: {e}", job.email)),
        }
    }
    loading.finish();
    if show_machines && loading.pretty {
        loading.summary(&rows, seen.len(), !errors.is_empty(), opts.org);
        if opts.interactive && !rows.is_empty() {
            terminal::browse(&rows)?;
        }
    } else {
        print_data(
            identities,
            rows,
            show_machines,
            opts.json,
            selected.as_deref(),
        );
    }
    for message in &errors {
        eprintln!("instaade: {}", clean(message))
    }
    Ok(if errors.is_empty() { 0 } else { 1 })
}

fn last<'a>(pending: &BTreeMap<usize, &'a str>) -> Option<&'a str> {
    if pending.len() == 1 {
        pending.values().next().copied()
    } else {
        None
    }
}

fn print_data(
    mut identities: Vec<Value>,
    rows: Vec<Value>,
    machines: bool,
    json_out: bool,
    selected: Option<&str>,
) {
    let selected = selected.unwrap_or("@default");
    for row in &mut identities {
        row["active"] = json!(
            row["profile"].as_str() == Some(selected)
                || row["aliases"]
                    .as_array()
                    .is_some_and(|v| v.contains(&json!(selected)))
        );
    }
    let data = if machines { rows } else { identities };
    if json_out {
        println!("{}", json!(data));
    } else if machines {
        println!(
            "{:<28}  {:<26}  {:<14}  MACHINE",
            "ACCOUNT", "WORKSPACE", "STATE"
        );
        for r in data {
            let get = |f: &str| clean(r[f].as_str().unwrap_or("-"));
            println!(
                "{:<28}  {:<26}  {:<14}  {}",
                get("account"),
                get("org"),
                get("state"),
                get("name")
            )
        }
    } else {
        println!("  {:<28}  {:<25}  WORKSPACES", "ACCOUNT", "PROFILES");
        for r in data {
            let values = |k: &str| {
                r[k].as_array()
                    .into_iter()
                    .flatten()
                    .filter_map(Value::as_str)
                    .map(clean)
                    .collect::<Vec<_>>()
                    .join(", ")
            };
            let mut names = values("aliases");
            if !names.is_empty() {
                names.insert_str(0, ", ")
            }
            names.insert_str(0, r["profile"].as_str().unwrap_or("-"));
            let status = if r["signedIn"] == true {
                values("workspaces")
            } else {
                "Sign in required".to_string()
            };
            println!(
                "{} {:<28}  {:<25}  {}",
                if r["active"] == true { "*" } else { " " },
                clean(r["email"].as_str().unwrap_or("-")),
                names,
                status
            );
        }
    }
}
