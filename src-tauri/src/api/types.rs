//! Wire types for the instabox HTTP API. camelCase JSON, unknown fields ignored.

use std::collections::BTreeMap;

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
pub struct TemplateRef {
    pub id: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct MachineSpec {
    pub vcpus: u32,
    #[serde(rename = "memMiB")]
    pub mem_mib: u32,
}

#[derive(Debug, Clone, PartialEq, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Machine {
    pub id: String,
    pub name: String,
    pub state: String,
    /// What the sandbox is headed for: `suspended` or `stopped` while a pause or stop is queued
    /// or under way.
    #[serde(default)]
    pub desired_state: Option<String>,
    /// Moves on with every lifecycle change (a pause, a resume).
    #[serde(default)]
    pub revision: Option<i64>,
    pub template: TemplateRef,
    pub spec: MachineSpec,
    #[serde(default)]
    pub auto_suspend_after_seconds: Option<i64>,
    #[serde(default)]
    pub max_run_minutes: i64,
    #[serde(default)]
    pub run_started_at: Option<DateTime<Utc>>,
    #[serde(default)]
    pub cooldown_until: Option<DateTime<Utc>>,
    /// When instabox paused the sandbox for idleness; none when its owner paused it.
    #[serde(default)]
    pub auto_suspended_at: Option<DateTime<Utc>>,
    #[serde(default)]
    pub metadata: BTreeMap<String, String>,
    #[serde(default)]
    pub org_id: String,
    #[serde(default)]
    pub free: bool,
    #[serde(default)]
    pub operation_id: Option<String>,
    #[serde(flatten)]
    pub mac: MacFields,
}

/// The id of instabox's macOS template, which every Mac has, also one made from a snapshot.
pub const MAC_TEMPLATE: &str = "macos";

/// The same for Windows.
pub const WINDOWS_TEMPLATE: &str = "windows";

/// What a sandbox runs, as far as the app tells them apart.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Os {
    Linux,
    Mac,
    Windows,
}

impl Os {
    pub fn of_template(id: &str) -> Os {
        match id {
            MAC_TEMPLATE => Os::Mac,
            WINDOWS_TEMPLATE => Os::Windows,
            _ => Os::Linux,
        }
    }
}

impl Machine {
    pub fn os(&self) -> Os {
        Os::of_template(&self.template.id)
    }

    /// A macOS sandbox: it runs on a leased Mac, which can stop but not pause.
    pub fn is_mac(&self) -> bool {
        self.os() == Os::Mac
    }

    /// The Mac waits in line for a free Mac. It is `stopped` until it gets one. One whose Mac is
    /// held for it (`offered`) waits for the user's Start, so it counts as stopped.
    pub fn waits_for_mac(&self) -> bool {
        let waits = |q: &MacQueue| q.state != "offered" && self.state != "running";
        self.is_mac() && self.mac.queue.as_ref().is_some_and(waits)
    }
}

/// What the API says only of a macOS sandbox, or means only there. A field that does not read
/// counts as absent, so that no Mac can keep the list of sandboxes from loading.
#[derive(Debug, Clone, Default, PartialEq, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct MacFields {
    /// The lease the Mac runs under. Absent while it runs under none.
    #[serde(
        default,
        deserialize_with = "lenient",
        skip_serializing_if = "Option::is_none"
    )]
    pub lease: Option<MacLease>,
    /// On the per-minute plan: a stop or delete is done at once.
    #[serde(
        default,
        deserialize_with = "lenient",
        skip_serializing_if = "Option::is_none"
    )]
    pub mac_per_minute: Option<bool>,
    #[serde(
        default,
        deserialize_with = "lenient",
        skip_serializing_if = "Option::is_none"
    )]
    pub queue: Option<MacQueue>,
    /// When the Mac is stopped, if it runs then: a stop scheduled for the end of its minimum.
    #[serde(
        default,
        deserialize_with = "lenient",
        skip_serializing_if = "Option::is_none"
    )]
    pub archive_at: Option<DateTime<Utc>>,
    /// When the sandbox is deleted.
    #[serde(
        default,
        deserialize_with = "lenient",
        skip_serializing_if = "Option::is_none"
    )]
    pub delete_at: Option<DateTime<Utc>>,
    #[serde(
        default,
        deserialize_with = "lenient",
        skip_serializing_if = "Option::is_none"
    )]
    pub last_error: Option<ApiErrorBody>,
}

/// Reads a value, or None when it is null or has another shape.
fn lenient<'de, D, T>(d: D) -> Result<Option<T>, D::Error>
where
    D: serde::Deserializer<'de>,
    T: serde::de::DeserializeOwned,
{
    let v = serde_json::Value::deserialize(d)?;
    Ok(serde_json::from_value(v).ok())
}

#[derive(Debug, Clone, PartialEq, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct MacLease {
    /// The lease is paid at least until then: the end of a 24-hour minimum.
    #[serde(default)]
    pub charge_until: Option<DateTime<Utc>>,
    #[serde(rename = "hourUSD", default)]
    pub hour_usd: Option<f64>,
    #[serde(rename = "minuteUSD", default)]
    pub minute_usd: Option<f64>,
}

/// A Mac's place in the line for a free Mac.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct MacQueue {
    pub id: String,
    /// `queued`, `offered` or `dispatched` (it starts now).
    #[serde(default)]
    pub state: String,
    #[serde(default)]
    pub position: Option<u32>,
}

/// Error object as the API returns it, inside `{"error": ...}` and in a failed operation.
#[derive(Debug, Clone, PartialEq, Eq, Default, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ApiErrorBody {
    #[serde(default)]
    pub code: String,
    #[serde(default)]
    pub message: String,
    #[serde(default)]
    pub retryable: bool,
    #[serde(default)]
    pub retry_after_seconds: Option<u64>,
    #[serde(default)]
    pub request_id: Option<String>,
    #[serde(default)]
    pub operation_id: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Operation {
    pub id: String,
    #[serde(default)]
    pub machine_id: String,
    #[serde(rename = "type", default)]
    pub r#type: String,
    pub state: String,
    #[serde(default)]
    pub error: Option<ApiErrorBody>,
    #[serde(default)]
    pub machine: Option<Machine>,
    /// A Mac's stop or delete inside its 24-hour minimum is done at this time, not now.
    #[serde(default)]
    pub scheduled_at: Option<DateTime<Utc>>,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct OrgRef {
    pub id: String,
    #[serde(default)]
    pub name: Option<String>,
    #[serde(default)]
    pub tier: String,
    /// "personal" or "workspace".
    #[serde(default)]
    pub kind: String,
    #[serde(default)]
    pub always_on_allowed: Option<bool>,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Me {
    pub user_id: i64,
    pub login: String,
    #[serde(default)]
    pub allowed_specs: Vec<MachineSpec>,
    #[serde(default)]
    pub org: Option<OrgRef>,
    #[serde(default)]
    pub fixed_auto_suspend_seconds: Option<i64>,
    #[serde(default)]
    pub idle_choices_seconds: Vec<i64>,
    #[serde(default)]
    pub always_on_allowed: bool,
    /// The server lets a create or start wait in line for a free Mac.
    #[serde(default)]
    pub mac_queue: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Org {
    pub id: String,
    pub name: String,
    #[serde(default)]
    pub tier: String,
    #[serde(default)]
    pub kind: String,
    #[serde(default)]
    pub personal: bool,
    #[serde(default)]
    pub allowed_specs: Vec<MachineSpec>,
}

#[derive(Debug, Clone, Default, PartialEq, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Template {
    pub id: String,
    #[serde(default)]
    pub os: Option<String>,
    #[serde(default)]
    pub pool: Option<String>,
    #[serde(default)]
    pub hidden: bool,
    #[serde(default)]
    pub creatable: bool,
    #[serde(default)]
    pub latest: bool,
    #[serde(default, deserialize_with = "lenient")]
    pub default_spec: Option<TemplateSpec>,
    /// The sizes it can have besides `default_spec`.
    #[serde(default, deserialize_with = "lenient")]
    pub sizes: Option<Vec<TemplateSpec>>,
    /// What a Mac of `default_spec` costs (a Mac Large).
    #[serde(default, deserialize_with = "lenient")]
    pub minimum_lease: Option<MacPrice>,
    /// What a Mac of half that size costs.
    #[serde(default, deserialize_with = "lenient")]
    pub half_lease: Option<MacPrice>,
    /// What the Windows license costs, on top of vCPU and memory.
    #[serde(rename = "licenseVCPUHourUSD", default, deserialize_with = "lenient")]
    pub license_vcpu_hour_usd: Option<f64>,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TemplateSpec {
    pub vcpus: u32,
    #[serde(rename = "memMiB")]
    pub mem_mib: u32,
    #[serde(rename = "persistentDiskGiB", default)]
    pub disk_gib: Option<u32>,
}

/// The prices of a Mac: per minute, or per hour with a minimum of `hours`.
#[derive(Debug, Clone, PartialEq, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct MacPrice {
    pub hours: u32,
    #[serde(rename = "hourUSD")]
    pub hour_usd: f64,
    #[serde(rename = "minimumUSD")]
    pub minimum_usd: f64,
    /// Absent: no per-minute plan.
    #[serde(rename = "minuteUSD", default)]
    pub minute_usd: Option<f64>,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
pub struct Snapshot {
    pub id: String,
    pub name: String,
    pub template: TemplateRef,
    pub status: String,
    /// The org that owns the snapshot, when the API says. Unknown shows in every org.
    #[serde(default, rename = "orgId")]
    pub org_id: Option<String>,
    /// The size a sandbox made from it gets when the create names none.
    #[serde(default, rename = "defaultSpec", deserialize_with = "lenient")]
    pub default_spec: Option<MachineSpec>,
    /// That is the only size a create from it may name.
    #[serde(default, rename = "sizeLocked")]
    pub size_locked: bool,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CreateMachineRequest {
    pub name: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub template_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub snapshot_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub vcpus: Option<u32>,
    #[serde(rename = "memMiB", skip_serializing_if = "Option::is_none")]
    pub mem_mib: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub metadata: Option<BTreeMap<String, String>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub auto_suspend_after_seconds: Option<i64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub org_id: Option<String>,
    /// Environment variables of every command and login shell on the sandbox.
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub env: BTreeMap<String, String>,
    /// How a Mac is paid, and whether it waits in line for one. Empty for any other sandbox.
    #[serde(flatten)]
    pub mac: StartMacRequest,
}

/// How the user pays for a Mac.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum MacBilling {
    PerMinute,
    /// Per hour, paid for 24 hours at least.
    Minimum,
}

/// Body of a Mac's start, and its part of a create. The server refuses a create that names no
/// billing, or both. A start may name none while the Mac keeps what it has.
#[derive(Debug, Clone, Default, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct StartMacRequest {
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub mac_per_minute: bool,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub accept_minimum_lease: bool,
    /// Waits in line when no Mac is free, and starts by itself. Only with `Me::mac_queue`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub queue: Option<QueueRequest>,
}

/// The server's defaults: wait up to 7 days, then start.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct QueueRequest {}

impl StartMacRequest {
    pub fn new(billing: Option<MacBilling>, queue: bool) -> Self {
        StartMacRequest {
            mac_per_minute: billing == Some(MacBilling::PerMinute),
            accept_minimum_lease: billing == Some(MacBilling::Minimum),
            queue: queue.then(QueueRequest::default),
        }
    }
}

#[derive(Debug, Clone, Default, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct UpdateMachineRequest {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub vcpus: Option<u32>,
    #[serde(rename = "memMiB", skip_serializing_if = "Option::is_none")]
    pub mem_mib: Option<u32>,
    /// Replaces the whole map. Read, change, write.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub metadata: Option<BTreeMap<String, String>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub auto_suspend_after_seconds: Option<i64>,
    /// `"restart"` applies a resize now and answers with an operation.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub apply: Option<String>,
    /// Clears a Mac's stop or delete scheduled for the end of its minimum.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub cancel_scheduled: bool,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ExecRequest {
    pub cmd: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub timeout_seconds: Option<u32>,
    /// Environment of the command. Values never appear in `cmd`, so a secret sent here
    /// stays out of the command text the sandbox keeps.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub envs: Option<BTreeMap<String, String>>,
    /// Keeps the command out of the sandbox's exec history.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub no_history: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ExecResult {
    #[serde(default)]
    pub stdout: String,
    #[serde(default)]
    pub stderr: String,
    pub exit_code: i32,
    #[serde(default)]
    pub timed_out: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
pub struct PublicPort {
    pub url: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SshToken {
    pub host: String,
    pub port: u16,
    pub token: String,
    pub command: String,
    #[serde(default)]
    pub expires_at: Option<DateTime<Utc>>,
    #[serde(default)]
    pub host_key_fingerprint: Option<String>,
    /// A background token (`ssh::Kind::Background`). False in the reply of a server that does
    /// not know background tokens, which made an ordinary one.
    #[serde(default)]
    pub background: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
pub struct CreatedApiKey {
    pub key: String,
}

/// Answer to `POST /v1/orgs/{id}/keys`.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CreatedOrgKey {
    pub key: String,
    pub api_key: OrgKeyInfo,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct OrgKeyInfo {
    pub id: String,
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub expires_at: Option<String>,
}

/// Answer to `GET /v1/orgs/{id}/keys`: the org's keys that are not revoked.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
pub struct OrgKeyList {
    pub keys: Vec<OrgKeyInfo>,
}

/// Sign-in session tokens. Stored in the keychain as JSON.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Tokens {
    pub access_token: String,
    pub access_expires_at: DateTime<Utc>,
    pub refresh_token: String,
    pub refresh_expires_at: DateTime<Utc>,
}

/// Answer to `POST /v1/auth/device`.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DeviceStart {
    pub device_code: String,
    pub user_code: String,
    pub verification_uri: String,
    #[serde(default)]
    pub verification_uri_complete: Option<String>,
    /// Seconds between polls.
    pub interval: u64,
    /// Seconds until the device code expires.
    pub expires_in: u64,
}

impl DeviceStart {
    /// The URL to open in the browser.
    pub fn browser_url(&self) -> &str {
        self.verification_uri_complete
            .as_deref()
            .filter(|u| !u.is_empty())
            .unwrap_or(&self.verification_uri)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Default, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct UsageLimits {
    #[serde(default)]
    pub max_machines: Option<i64>,
}

/// Answer to `GET /v1/usage`.
#[derive(Debug, Clone, PartialEq, Eq, Default, Deserialize, Serialize)]
pub struct Usage {
    #[serde(default)]
    pub limits: UsageLimits,
    #[serde(default)]
    pub org: Option<OrgRef>,
}
