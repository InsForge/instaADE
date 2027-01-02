//! Turns API `Machine` records into the view the UI shows, and builds the size and sleep choices.

use std::collections::BTreeMap;

use chrono::{DateTime, TimeDelta, Utc};
use serde::Serialize;

use crate::ade::Ade;
use crate::api::types::{
    MAC_TEMPLATE, MacBilling, MacPrice, Machine, MachineSpec, Me, Os, Snapshot, Template,
    TemplateSpec,
};

/// The server's idle time when a machine sets none, and the free plan's fixed one.
const DEFAULT_SLEEP_SECONDS: i64 = 1800;
/// The metadata key v0.1.x reads: one ADE id. It holds `t3` while T3 is among the sandbox's
/// ADEs, so v0.1.x still sees a T3 sandbox as connected (and syncs and reconnects it as
/// before); else the first id of `ADES_KEY`.
pub(crate) const BRIDGE_KEY: &str = "instabox-bridge";
/// Every ADE id set up on the sandbox, comma separated, in the order they were added:
/// `t3,cmux`.
pub(crate) const ADES_KEY: &str = "instabox-ades";

/// Every id in the mark, ones this build does not know too, each once: the ids of
/// `ADES_KEY`, then the `BRIDGE_KEY` id when the list lacks it (v0.1.x writes only that key).
fn mark_ids(metadata: &BTreeMap<String, String>) -> Vec<String> {
    let mut ids: Vec<String> = Vec::new();
    let listed = metadata
        .get(ADES_KEY)
        .into_iter()
        .flat_map(|v| v.split(','));
    for id in listed.chain(metadata.get(BRIDGE_KEY).map(String::as_str)) {
        let id = id.trim();
        if !id.is_empty() && !ids.iter().any(|x| x == id) {
            ids.push(id.to_string());
        }
    }
    ids
}

/// True when the sandbox carries a mark at all, even one of ADEs this build does not know.
pub fn has_mark(metadata: &BTreeMap<String, String>) -> bool {
    metadata.contains_key(BRIDGE_KEY) || metadata.contains_key(ADES_KEY)
}

/// The ADEs a sandbox is marked with, in the order they were added. Ids this build does not
/// know (written by a newer one) are skipped. Empty without a mark.
pub fn marked_ades(metadata: &BTreeMap<String, String>) -> Vec<Ade> {
    mark_ids(metadata)
        .iter()
        .filter_map(|id| Ade::from_id(id))
        .collect()
}

/// Adds `ade` to a sandbox's mark and writes both keys. Every id already there stays, ones
/// this build does not know too, and so does every other key.
pub fn mark(metadata: &mut BTreeMap<String, String>, ade: Ade) {
    let mut ids = mark_ids(metadata);
    if !ids.iter().any(|id| id == ade.id()) {
        ids.push(ade.id().to_string());
    }
    let t3 = Ade::T3.id();
    let bridge = if ids.iter().any(|id| id == t3) {
        t3
    } else {
        &ids[0]
    };
    metadata.insert(BRIDGE_KEY.to_string(), bridge.to_string());
    metadata.insert(ADES_KEY.to_string(), ids.join(","));
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum ViewState {
    Creating,
    Running,
    Paused,
    Stopped,
    Waking,
    Pausing,
    Error,
    Deleting,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AutoSleep {
    /// None when the machine has no auto-sleep value set.
    pub seconds: Option<i64>,
    pub label: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SleepChoice {
    pub seconds: i64,
    pub label: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SizeChoice {
    pub vcpus: u32,
    #[serde(rename = "memMiB")]
    pub mem_mib: u32,
    pub label: String,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SandboxView {
    pub id: String,
    pub name: String,
    pub state: ViewState,
    pub size: String,
    pub connected: bool,
    /// The ADEs the sandbox is marked with, in the order they were added.
    pub ades: Vec<Ade>,
    /// It has no T3 of InstaADE's, and the user's own runs there, in reach of T3 Connect.
    /// None: not looked for yet.
    pub own_t3: Option<bool>,
    pub t3_version: Option<String>,
    pub free: bool,
    pub auto_sleep: AutoSleep,
    pub run_left_minutes: Option<i64>,
    pub cooldown_minutes: Option<i64>,
    /// The sandbox could not be brought to the desktop T3 version (busy, ahead, or a failed sync).
    pub update_pending: bool,
    /// The sandbox's T3 is newer than the desktop's: T3 Code on this computer is behind.
    pub desktop_behind: bool,
    /// Amp orbs' provider or one of its orbs. Such a sandbox is never an ADE's.
    pub role: Option<crate::orbs::Role>,
    /// Some on a macOS sandbox, which stops in place of pausing and has no auto sleep.
    pub mac: Option<MacView>,
    /// A Windows sandbox. It pauses and sleeps as a Linux one, with sizes of its own.
    pub windows: bool,
}

/// What the UI shows only of a macOS sandbox.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct MacView {
    /// "Mac" or "Mac Large".
    pub size_name: &'static str,
    pub billing: MacBilling,
    /// What the lease it has costs; None without one.
    pub hour_usd: Option<f64>,
    pub minute_usd: Option<f64>,
    /// The end of its 24-hour minimum, while it lies ahead: until then a stop or delete saves
    /// nothing.
    pub minimum_ends_at: Option<DateTime<Utc>>,
    pub stops_at: Option<DateTime<Utc>>,
    pub deletes_at: Option<DateTime<Utc>>,
    /// That stop or delete waits for the end of the minimum, so the user can cancel it.
    pub can_cancel: bool,
    /// Some while it waits in line for a free Mac.
    pub queue: Option<MacQueueView>,
    /// Its last wait in line ended with no Mac.
    pub queue_expired: bool,
    /// Its next start must name how it is paid.
    pub needs_billing: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct MacQueueView {
    /// 1 is next. None when the API does not say, such as once it got a Mac.
    pub position: Option<u32>,
}

/// The vCPUs of a Mac Large. A Mac has half.
const MAC_LARGE_VCPUS: u32 = 12;

fn mac_size_name(vcpus: u32) -> &'static str {
    if vcpus >= MAC_LARGE_VCPUS {
        "Mac Large"
    } else {
        "Mac"
    }
}

/// How far from the end of its minimum a stop or delete still counts as scheduled for it.
const SCHEDULE_SLACK: TimeDelta = TimeDelta::minutes(5);

fn mac_view(m: &Machine, state: ViewState, now: DateTime<Utc>) -> MacView {
    let per_minute = m.mac.mac_per_minute == Some(true);
    let lease = m.mac.lease.as_ref();
    let ahead = |t: &DateTime<Utc>| *t > now;
    let minimum_ends_at = lease
        .filter(|_| !per_minute)
        .and_then(|l| l.charge_until)
        .filter(ahead);
    let stops_at = m
        .mac
        .archive_at
        .filter(ahead)
        .filter(|_| state == ViewState::Running);
    let deletes_at = m.mac.delete_at.filter(ahead);
    let at_the_end =
        |t: DateTime<Utc>| minimum_ends_at.is_some_and(|end| (t - end).abs() <= SCHEDULE_SLACK);
    let waits = m.waits_for_mac();
    let stopped = state == ViewState::Stopped && !waits;
    MacView {
        size_name: mac_size_name(m.spec.vcpus),
        billing: if per_minute {
            MacBilling::PerMinute
        } else {
            MacBilling::Minimum
        },
        hour_usd: lease.and_then(|l| l.hour_usd),
        minute_usd: lease.and_then(|l| l.minute_usd),
        minimum_ends_at,
        stops_at,
        deletes_at,
        can_cancel: stops_at.into_iter().chain(deletes_at).any(at_the_end),
        queue: m
            .mac
            .queue
            .as_ref()
            .filter(|_| waits)
            .map(|q| MacQueueView {
                position: q.position.filter(|p| *p > 0),
            }),
        queue_expired: stopped
            && m.mac
                .last_error
                .as_ref()
                .is_some_and(|e| e.code == "queue_expired"),
        needs_billing: stopped && !per_minute && minimum_ends_at.is_none(),
    }
}

/// The Macs a new sandbox can have in the selected workspace.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct MacOffer {
    /// False on the free plan: Macs need Pro or higher.
    pub allowed: bool,
    /// The smaller first.
    pub sizes: Vec<MacSize>,
    /// The ready macOS snapshots.
    pub snapshots: Vec<MacSnapshot>,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct MacSize {
    pub name: &'static str,
    pub vcpus: u32,
    #[serde(rename = "memMiB")]
    pub mem_mib: u32,
    #[serde(rename = "diskGiB")]
    pub disk_gib: Option<u32>,
    /// None: no per-minute plan.
    pub minute_usd: Option<f64>,
    pub hour_usd: f64,
    /// Paid at least, for `minimum_hours`.
    pub minimum_usd: f64,
    pub minimum_hours: u32,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct MacSnapshot {
    pub id: String,
    pub name: String,
    /// Saved from a Mac Large, whose disk fits no smaller Mac.
    pub large_only: bool,
}

/// What the macOS template offers, with the prices it names. None when the server has no macOS
/// template to create from, or names no price: the app never starts a Mac without one.
pub fn mac_offer(templates: &[Template], snapshots: &[&Snapshot], free: bool) -> Option<MacOffer> {
    let t = templates
        .iter()
        .find(|t| t.id == MAC_TEMPLATE && t.creatable && !t.hidden)?;
    let large = t.default_spec.as_ref()?;
    let size = |s: &TemplateSpec, p: &MacPrice| MacSize {
        name: mac_size_name(s.vcpus),
        vcpus: s.vcpus,
        mem_mib: s.mem_mib,
        disk_gib: s.disk_gib,
        minute_usd: p.minute_usd,
        hour_usd: p.hour_usd,
        minimum_usd: p.minimum_usd,
        minimum_hours: p.hours,
    };
    let mut sizes: Vec<MacSize> = Vec::new();
    if let Some(p) = &t.half_lease {
        let smaller = t.sizes.iter().flatten();
        sizes.extend(
            smaller
                .filter(|s| s.vcpus < large.vcpus)
                .map(|s| size(s, p)),
        );
    }
    sizes.extend(t.minimum_lease.as_ref().map(|p| size(large, p)));
    (!sizes.is_empty()).then(|| MacOffer {
        allowed: !free,
        sizes,
        snapshots: snapshots
            .iter()
            .filter(|s| s.template.id == MAC_TEMPLATE)
            .map(|s| MacSnapshot {
                id: s.id.clone(),
                name: s.name.clone(),
                large_only: s
                    .default_spec
                    .as_ref()
                    .is_some_and(|d| d.vcpus >= large.vcpus),
            })
            .collect(),
    })
}

pub fn view_state(state: &str) -> ViewState {
    match state {
        "creating" | "starting" => ViewState::Creating,
        "running" => ViewState::Running,
        "suspending" => ViewState::Pausing,
        "suspended" => ViewState::Paused,
        "resuming" => ViewState::Waking,
        "stopping" | "stopped" => ViewState::Stopped,
        "deleting" | "deleted" => ViewState::Deleting,
        _ => ViewState::Error,
    }
}

pub fn size_label(spec: &MachineSpec) -> String {
    let mem = if spec.mem_mib.is_multiple_of(1024) {
        format!("{}", spec.mem_mib / 1024)
    } else {
        format!("{:.1}", f64::from(spec.mem_mib) / 1024.0)
    };
    format!("{} vCPU / {} GB", spec.vcpus, mem)
}

/// The text the UI shows for an auto sleep value: "After 30 min", or "Never" for 0.
pub fn sleep_label(seconds: i64) -> String {
    if seconds == 0 {
        "Never".to_string()
    } else if seconds % 60 == 0 {
        format!("After {} min", seconds / 60)
    } else {
        format!("After {seconds} s")
    }
}

fn ceil_minutes(secs: i64) -> i64 {
    (secs + 59).div_euclid(60)
}

pub fn view(m: &Machine, now: DateTime<Utc>) -> SandboxView {
    let state = view_state(&m.state);
    let run_left_minutes = match m.run_started_at {
        Some(start) if m.free && m.max_run_minutes > 0 && state == ViewState::Running => {
            let end = start + chrono::Duration::minutes(m.max_run_minutes);
            Some(ceil_minutes((end - now).num_seconds()).max(0))
        }
        _ => None,
    };
    let cooldown_minutes = m
        .cooldown_until
        .filter(|until| *until > now)
        .map(|until| ceil_minutes((until - now).num_seconds()));
    let auto_sleep = if m.free {
        AutoSleep {
            seconds: Some(DEFAULT_SLEEP_SECONDS),
            label: sleep_label(DEFAULT_SLEEP_SECONDS),
        }
    } else {
        AutoSleep {
            seconds: m.auto_suspend_after_seconds,
            label: m.auto_suspend_after_seconds.map_or_else(
                || format!("{} (default)", sleep_label(DEFAULT_SLEEP_SECONDS)),
                sleep_label,
            ),
        }
    };
    SandboxView {
        id: m.id.clone(),
        name: m.name.clone(),
        state,
        size: size_label(&m.spec),
        connected: !marked_ades(&m.metadata).is_empty(),
        ades: marked_ades(&m.metadata),
        own_t3: None,
        t3_version: None,
        free: m.free,
        auto_sleep,
        run_left_minutes,
        cooldown_minutes,
        update_pending: false,
        desktop_behind: false,
        role: crate::orbs::role(&m.metadata),
        mac: m.is_mac().then(|| mac_view(m, state, now)),
        windows: m.os() == Os::Windows,
    }
}

/// Linux sandboxes only: `os` is `linux` (or absent, as the API sent it before) and no `pool`.
pub fn is_linux_template(t: &Template) -> bool {
    t.os.as_deref().is_none_or(|os| os == "linux") && t.pool.is_none()
}

/// The sandboxes the app lists: Linux, macOS and Windows ones. GPU sandboxes stay hidden.
pub fn is_shown_template(t: &Template) -> bool {
    is_linux_template(t) || Os::of_template(&t.id) != Os::Linux
}

pub fn size_choices(specs: &[MachineSpec]) -> Vec<SizeChoice> {
    specs
        .iter()
        .map(|s| SizeChoice {
            vcpus: s.vcpus,
            mem_mib: s.mem_mib,
            label: size_label(s),
        })
        .collect()
}

pub fn sleep_choices(me: &Me, free: bool) -> Vec<SleepChoice> {
    let choice = |seconds| SleepChoice {
        seconds,
        label: sleep_label(seconds),
    };
    if free {
        return vec![choice(DEFAULT_SLEEP_SECONDS)];
    }
    let mut out: Vec<SleepChoice> = if me.idle_choices_seconds.is_empty() {
        (300..=1800).step_by(300).map(choice).collect()
    } else {
        me.idle_choices_seconds
            .iter()
            .copied()
            .map(choice)
            .collect()
    };
    if me.always_on_allowed && !out.iter().any(|c| c.seconds == 0) {
        out.push(choice(0));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::api::types::TemplateRef;
    use chrono::TimeZone;

    fn now() -> DateTime<Utc> {
        Utc.with_ymd_and_hms(2026, 11, 19, 12, 0, 0).unwrap()
    }

    fn machine(state: &str) -> Machine {
        Machine {
            id: "m1".into(),
            name: "box".into(),
            state: state.into(),
            desired_state: None,
            revision: None,
            template: TemplateRef { id: "t".into() },
            spec: MachineSpec {
                vcpus: 4,
                mem_mib: 8192,
            },
            auto_suspend_after_seconds: Some(600),
            max_run_minutes: -1,
            run_started_at: None,
            cooldown_until: None,
            auto_suspended_at: None,
            metadata: Default::default(),
            org_id: String::new(),
            free: false,
            operation_id: None,
            mac: Default::default(),
        }
    }

    /// A Mac with these fields, as the API sends them.
    fn mac(state: &str, fields: serde_json::Value) -> Machine {
        let mut m = machine(state);
        m.template.id = MAC_TEMPLATE.into();
        m.mac = serde_json::from_value(fields).unwrap();
        m
    }

    fn shown(m: &Machine) -> MacView {
        mac_view(m, view_state(&m.state), now())
    }

    #[test]
    fn a_mac_in_its_minimum_shows_its_end_and_what_is_scheduled_for_it() {
        let end = "2026-11-19T17:00:00Z";
        let lease = serde_json::json!({"id": "l1", "chargeUntil": end, "hourUSD": 0.25});
        let v = shown(&mac("running", serde_json::json!({"lease": lease})));
        assert_eq!(v.billing, MacBilling::Minimum);
        assert_eq!(v.hour_usd, Some(0.25));
        assert_eq!(v.minimum_ends_at, Some(end.parse().unwrap()));
        assert!(!v.can_cancel && !v.needs_billing);
        // A schedule for the end can be cancelled; a deletion the user set elsewhere for another
        // day is only shown.
        let v = shown(&mac(
            "running",
            serde_json::json!({"lease": lease, "archiveAt": end}),
        ));
        assert!(v.stops_at.is_some() && v.can_cancel);
        // The slack is five minutes, to the second.
        for (at, can) in [
            ("2026-11-19T17:05:00Z", true),
            ("2026-11-19T17:05:01Z", false),
        ] {
            let v = shown(&mac(
                "running",
                serde_json::json!({"lease": lease, "deleteAt": at}),
            ));
            assert_eq!(v.can_cancel, can, "{at}");
        }
        let v = shown(&mac(
            "running",
            serde_json::json!({"lease": lease, "deleteAt": "2026-12-01T00:00:00Z"}),
        ));
        assert!(v.deletes_at.is_some() && !v.can_cancel);
        // Once the minimum is over, nothing of it shows.
        let over =
            serde_json::json!({"lease": {"chargeUntil": "2026-11-19T11:00:00Z", "hourUSD": 0.25}});
        assert_eq!(shown(&mac("running", over)).minimum_ends_at, None);
    }

    #[test]
    fn a_per_minute_mac_has_no_minimum_and_starts_again_as_it_is() {
        let v = shown(&mac(
            "running",
            serde_json::json!({"macPerMinute": true,
                "lease": {"chargeUntil": "2026-11-19T17:00:00Z", "minuteUSD": 0.02}}),
        ));
        assert_eq!(
            (v.billing, v.minute_usd),
            (MacBilling::PerMinute, Some(0.02))
        );
        assert_eq!(v.minimum_ends_at, None);
        assert!(!shown(&mac("stopped", serde_json::json!({"macPerMinute": true}))).needs_billing);
        assert!(shown(&mac("stopped", serde_json::json!({}))).needs_billing);
    }

    #[test]
    fn a_mac_in_line_shows_its_place_until_it_runs() {
        let queue = serde_json::json!({"queue": {"id": "q", "state": "queued", "position": 2}});
        let v = shown(&mac("stopped", queue.clone()));
        assert_eq!(v.queue, Some(MacQueueView { position: Some(2) }));
        assert!(!v.needs_billing, "it has its billing already");
        assert_eq!(shown(&mac("running", queue)).queue, None);
        // A Mac is held for it until the user starts it.
        let held = serde_json::json!({"queue": {"id": "q", "state": "offered"}});
        assert_eq!(shown(&mac("stopped", held)).queue, None);
        let v = shown(&mac(
            "stopped",
            serde_json::json!({"lastError": {"code": "queue_expired", "message": "m", "retryable": false}}),
        ));
        assert!(v.queue_expired && v.queue.is_none());
    }

    #[test]
    fn a_mac_field_of_another_shape_counts_as_absent() {
        let m = mac(
            "running",
            serde_json::json!({"lease": "soon", "queue": 3, "archiveAt": "x", "macPerMinute": null}),
        );
        assert_eq!(m.mac, Default::default());
        // Only the macOS template makes a Mac, whatever the other fields say.
        assert!(!machine("running").is_mac());
    }

    #[test]
    fn the_offer_has_both_sizes_their_prices_and_the_macos_snapshots() {
        let template = |patch: serde_json::Value| -> Template {
            let mut t = serde_json::json!({
                "id": "macos", "os": "macos", "pool": "mac", "creatable": true,
                "defaultSpec": {"vcpus": 12, "memMiB": 24576, "persistentDiskGiB": 256},
                "sizes": [{"vcpus": 6, "memMiB": 12288, "persistentDiskGiB": 128}],
                "minimumLease": {"hours": 24, "hourUSD": 0.5, "minimumUSD": 12, "minuteUSD": 0.04},
                "halfLease": {"hours": 24, "hourUSD": 0.25, "minimumUSD": 6, "minuteUSD": 0.02, "half": true}
            });
            for (k, v) in patch.as_object().unwrap() {
                t[k] = v.clone();
            }
            serde_json::from_value(t).unwrap()
        };
        let snapshot = |id: &str, template: &str, vcpus: u32| -> Snapshot {
            serde_json::from_value(serde_json::json!({
                "id": id, "name": id, "status": "ready", "template": {"id": template},
                "defaultSpec": {"vcpus": vcpus, "memMiB": 1}
            }))
            .unwrap()
        };
        let (small, large, linux) = (
            snapshot("a", "macos", 6),
            snapshot("b", "macos", 12),
            snapshot("c", "agent-browser", 2),
        );
        let o = mac_offer(
            &[template(serde_json::json!({}))],
            &[&small, &large, &linux],
            false,
        )
        .unwrap();
        let sizes: Vec<_> = o
            .sizes
            .iter()
            .map(|s| (s.name, s.vcpus, s.minute_usd, s.minimum_usd))
            .collect();
        assert_eq!(
            sizes,
            [
                ("Mac", 6, Some(0.02), 6.0),
                ("Mac Large", 12, Some(0.04), 12.0)
            ]
        );
        let snaps: Vec<_> = o
            .snapshots
            .iter()
            .map(|s| (s.id.as_str(), s.large_only))
            .collect();
        assert_eq!(snaps, [("a", false), ("b", true)]);
        assert!(o.allowed);
        let free = mac_offer(&[template(serde_json::json!({}))], &[], true).unwrap();
        assert!(!free.allowed);
        // No Mac to offer: New sandbox stays as it was.
        for patch in [
            serde_json::json!({"creatable": false}),
            serde_json::json!({"hidden": true}),
            serde_json::json!({"minimumLease": null, "halfLease": null}),
        ] {
            assert_eq!(mac_offer(&[template(patch)], &[], false), None);
        }
        assert_eq!(mac_offer(&[], &[], false), None);
    }

    fn me(idle: Vec<i64>, always_on: bool) -> Me {
        Me {
            user_id: 1,
            login: "a".into(),
            allowed_specs: vec![],
            org: None,
            fixed_auto_suspend_seconds: None,
            idle_choices_seconds: idle,
            always_on_allowed: always_on,
            mac_queue: false,
        }
    }

    fn secs(v: &[SleepChoice]) -> Vec<i64> {
        v.iter().map(|c| c.seconds).collect()
    }

    #[test]
    fn a_sandbox_of_amp_orbs_shows_its_role() {
        let mut m = machine("running");
        assert_eq!(view(&m, now()).role, None);
        m.metadata.insert(
            crate::orbs::ROLE_KEY.into(),
            crate::orbs::ROLE_PROVIDER.into(),
        );
        let v = view(&m, now());
        assert_eq!(v.role, Some(crate::orbs::Role::Provider));
        assert_eq!(serde_json::to_value(&v).unwrap()["role"], "ampOrbProvider");
        assert!(v.ades.is_empty() && !v.connected);
    }

    #[test]
    fn state_mapping() {
        let table = [
            ("creating", ViewState::Creating),
            ("starting", ViewState::Creating),
            ("running", ViewState::Running),
            ("suspending", ViewState::Pausing),
            ("suspended", ViewState::Paused),
            ("resuming", ViewState::Waking),
            ("stopping", ViewState::Stopped),
            ("stopped", ViewState::Stopped),
            ("deleting", ViewState::Deleting),
            ("deleted", ViewState::Deleting),
            ("error", ViewState::Error),
        ];
        for (s, want) in table {
            assert_eq!(view(&machine(s), now()).state, want, "{s}");
        }
    }

    #[test]
    fn state_serializes_lowercase_and_view_camel_case() {
        let v = view(&machine("suspended"), now());
        let j = serde_json::to_value(&v).unwrap();
        assert_eq!(j["state"], "paused");
        assert_eq!(j["desktopBehind"], false);
        assert!(j.get("runLeftMinutes").is_some());
    }

    #[test]
    fn size_label_format() {
        assert_eq!(view(&machine("running"), now()).size, "4 vCPU / 8 GB");
        let s = |mem_mib| size_label(&MachineSpec { vcpus: 2, mem_mib });
        assert_eq!(s(4096), "2 vCPU / 4 GB");
        assert_eq!(s(1536), "2 vCPU / 1.5 GB");
    }

    #[test]
    fn connected_from_metadata() {
        let mut m = machine("running");
        assert!(!view(&m, now()).connected);
        m.metadata.insert("instabox-bridge".into(), "other".into());
        assert!(!view(&m, now()).connected);
        m.metadata.insert("instabox-bridge".into(), "t3".into());
        let v = view(&m, now());
        assert!(v.connected);
        assert_eq!(v.t3_version, None);
        assert_eq!(v.ades, [Ade::T3]);
        m.metadata.insert("instabox-ades".into(), "t3,cmux".into());
        assert_eq!(view(&m, now()).ades, [Ade::T3, Ade::Cmux]);
    }

    /// Metadata with another key `a`, and the two mark keys when given.
    fn marked(bridge: Option<&str>, ades: Option<&str>) -> BTreeMap<String, String> {
        let mut md = BTreeMap::from([("a".to_string(), "1".to_string())]);
        if let Some(b) = bridge {
            md.insert("instabox-bridge".into(), b.into());
        }
        if let Some(a) = ades {
            md.insert("instabox-ades".into(), a.into());
        }
        md
    }

    #[test]
    fn the_mark_holds_the_ade_id_and_keeps_other_keys() {
        let mut md = marked(None, None);
        assert!(!has_mark(&md));
        assert_eq!(marked_ades(&md), []);
        mark(&mut md, Ade::T3);
        // instabox-bridge is the same mark v0.1.x writes and reads.
        assert_eq!(md, marked(Some("t3"), Some("t3")));
        assert!(has_mark(&md));
        assert_eq!(marked_ades(&md), [Ade::T3]);
        let unknown = marked(Some("other"), None);
        assert!(has_mark(&unknown));
        assert_eq!(marked_ades(&unknown), []);
        let j = serde_json::to_value(view(&machine("running"), now())).unwrap();
        assert_eq!(j["ades"], serde_json::json!([]));
    }

    #[test]
    fn a_v0_1_mark_alone_reads_as_t3() {
        // v0.1.x writes only instabox-bridge = t3.
        let mut md = marked(Some("t3"), None);
        assert_eq!(marked_ades(&md), [Ade::T3]);
        mark(&mut md, Ade::T3);
        assert_eq!(md, marked(Some("t3"), Some("t3")), "the list joins it");
    }

    #[test]
    fn a_sandbox_with_t3_and_cmux_keeps_instabox_bridge_exactly_t3() {
        let mut md = marked(Some("t3"), None);
        mark(&mut md, Ade::Cmux);
        assert_eq!(md, marked(Some("t3"), Some("t3,cmux")));
        assert_eq!(marked_ades(&md), [Ade::T3, Ade::Cmux]);
        mark(&mut md, Ade::T3);
        assert_eq!(md, marked(Some("t3"), Some("t3,cmux")), "each id once");

        // cmux first, then T3: the list keeps the order, and v0.1.x still reads t3.
        let mut md = BTreeMap::new();
        mark(&mut md, Ade::Cmux);
        mark(&mut md, Ade::T3);
        assert_eq!(md["instabox-bridge"], "t3");
        assert_eq!(md["instabox-ades"], "cmux,t3");
        assert_eq!(marked_ades(&md), [Ade::Cmux, Ade::T3]);
    }

    #[test]
    fn a_cmux_only_sandbox_has_instabox_bridge_cmux() {
        let mut md = marked(None, None);
        mark(&mut md, Ade::Cmux);
        assert_eq!(md, marked(Some("cmux"), Some("cmux")));
        assert_eq!(marked_ades(&md), [Ade::Cmux]);
    }

    #[test]
    fn instabox_bridge_joins_a_list_that_lacks_it() {
        // v0.1.x connected T3 on a sandbox with cmux: it overwrote only instabox-bridge.
        let md = marked(Some("t3"), Some("cmux"));
        assert_eq!(marked_ades(&md), [Ade::Cmux, Ade::T3]);
        let mut written = md.clone();
        mark(&mut written, Ade::Cmux);
        assert_eq!(written, marked(Some("t3"), Some("cmux,t3")));
        assert_eq!(
            marked_ades(&marked(Some("t3"), Some("t3,cmux"))),
            [Ade::T3, Ade::Cmux]
        );
    }

    #[test]
    fn orca_joins_the_mark_like_any_other_ade() {
        let mut md = marked(Some("t3"), Some("t3,cmux"));
        mark(&mut md, Ade::Orca);
        assert_eq!(md, marked(Some("t3"), Some("t3,cmux,orca")));
        assert_eq!(marked_ades(&md), [Ade::T3, Ade::Cmux, Ade::Orca]);
        let mut md = marked(None, None);
        mark(&mut md, Ade::Orca);
        assert_eq!(md, marked(Some("orca"), Some("orca")));
    }

    #[test]
    fn the_mark_reads_loosely_and_keeps_ids_it_does_not_know() {
        assert_eq!(
            marked_ades(&marked(None, Some(" t3 , cmux "))),
            [Ade::T3, Ade::Cmux]
        );
        assert_eq!(marked_ades(&marked(None, Some("t3,,t3,"))), [Ade::T3]);
        assert_eq!(marked_ades(&marked(Some(""), Some(""))), []);
        // ADEs a newer build added stay in the list when this build adds its own, and an
        // unknown instabox-bridge id stays as long as there is no T3.
        let mut md = marked(Some("future-ade"), Some("future-ade,t3"));
        assert_eq!(marked_ades(&md), [Ade::T3]);
        mark(&mut md, Ade::Cmux);
        assert_eq!(md, marked(Some("t3"), Some("future-ade,t3,cmux")));
        let mut md = marked(Some("future-ade"), Some("future-ade"));
        mark(&mut md, Ade::Cmux);
        assert_eq!(md, marked(Some("future-ade"), Some("future-ade,cmux")));
        let mut md = marked(Some("zed"), None);
        mark(&mut md, Ade::Cmux);
        assert_eq!(md, marked(Some("zed"), Some("zed,cmux")));
    }

    #[test]
    fn free_run_left() {
        let mut m = machine("running");
        m.free = true;
        m.max_run_minutes = 60;
        m.run_started_at = Some(now() - chrono::Duration::minutes(45));
        assert_eq!(view(&m, now()).run_left_minutes, Some(15));
        m.max_run_minutes = -1;
        assert_eq!(view(&m, now()).run_left_minutes, None);
        m.max_run_minutes = 0;
        assert_eq!(view(&m, now()).run_left_minutes, None);
        m.max_run_minutes = 60;
        m.run_started_at = None;
        assert_eq!(view(&m, now()).run_left_minutes, None);
        m.run_started_at = Some(now() - chrono::Duration::minutes(45));
        m.free = false;
        assert_eq!(view(&m, now()).run_left_minutes, None);
        m.free = true;
        m.state = "suspended".into();
        assert_eq!(view(&m, now()).run_left_minutes, None);
    }

    #[test]
    fn cooldown_rounds_up_and_ignores_past() {
        let mut m = machine("suspended");
        m.cooldown_until = Some(now() + chrono::Duration::seconds(61));
        assert_eq!(view(&m, now()).cooldown_minutes, Some(2));
        m.cooldown_until = Some(now() + chrono::Duration::minutes(10));
        assert_eq!(view(&m, now()).cooldown_minutes, Some(10));
        m.cooldown_until = Some(now() - chrono::Duration::seconds(1));
        assert_eq!(view(&m, now()).cooldown_minutes, None);
        m.cooldown_until = None;
        assert_eq!(view(&m, now()).cooldown_minutes, None);
    }

    #[test]
    fn linux_template_only() {
        let t = |os: Option<&str>, pool: Option<&str>| Template {
            id: "x".into(),
            os: os.map(Into::into),
            pool: pool.map(Into::into),
            hidden: false,
            creatable: true,
            latest: true,
            ..Default::default()
        };
        assert!(is_linux_template(&t(None, None)));
        // The API names every template's os since Nov 26, 2026: Linux ones say "linux".
        assert!(is_linux_template(&t(Some("linux"), None)));
        assert!(!is_linux_template(&t(Some("macos"), None)));
        assert!(!is_linux_template(&t(Some("macos"), Some("mac-m2pro"))));
        assert!(!is_linux_template(&t(Some("windows"), Some("win"))));
        assert!(!is_linux_template(&t(None, Some("gpu"))));
        assert!(!is_linux_template(&t(Some("linux"), Some("gpu"))));
    }

    #[test]
    fn size_choices_labels() {
        let c = size_choices(&[
            MachineSpec {
                vcpus: 2,
                mem_mib: 4096,
            },
            MachineSpec {
                vcpus: 4,
                mem_mib: 8192,
            },
        ]);
        assert_eq!(c[0].label, "2 vCPU / 4 GB");
        assert_eq!(c[1].mem_mib, 8192);
    }

    #[test]
    fn sleep_choices_free_and_paid() {
        let free = sleep_choices(&me(vec![300], true), true);
        assert_eq!(secs(&free), vec![1800]);
        assert_eq!(free[0].label, "After 30 min");

        let paid = sleep_choices(&me(vec![], false), false);
        assert_eq!(secs(&paid), vec![300, 600, 900, 1200, 1500, 1800]);
        assert_eq!(paid[0].label, "After 5 min");

        let always = sleep_choices(&me(vec![600, 1200], true), false);
        assert_eq!(secs(&always), vec![600, 1200, 0]);
        assert_eq!(always[2].label, "Never");
        assert_eq!(sleep_label(90), "After 90 s");
    }

    #[test]
    fn auto_sleep_labels_read_alike() {
        let mut m = machine("running");
        assert_eq!(view(&m, now()).auto_sleep.label, "After 10 min");
        m.auto_suspend_after_seconds = Some(0);
        assert_eq!(view(&m, now()).auto_sleep.label, "Never");
        // A paid machine with no value runs on the server's default.
        m.auto_suspend_after_seconds = None;
        let a = view(&m, now()).auto_sleep;
        assert_eq!(
            (a.seconds, a.label.as_str()),
            (None, "After 30 min (default)")
        );
        m.free = true;
        assert_eq!(view(&m, now()).auto_sleep.label, "After 30 min");
    }
}
