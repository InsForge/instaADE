//! Amp orbs: an always-on provider sandbox runs `amp orb provider`, and each Amp thread gets
//! its own sandbox in the workspace. The provider runs `amp-orbs` (assets/amp-orbs), which
//! starts, pauses and deletes orb sandboxes with the instabox CLI and a workspace key. The
//! Amp token stays on the provider: the user signs in there, in a terminal. docs/amp-orbs.md.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use crate::ade::Ade;
use crate::api::{self, Client, CreateMachineRequest, ExecRequest, Machine, MachineSpec};
use crate::sandbox::connect::setup_failure;
use crate::sandbox::lifecycle::When;
use crate::sandbox::{
    CREATE_WAIT, SandboxError, ensure_running, new_key, retry_transient, wait_op,
};

/// The metadata key that gives a sandbox a role. A sandbox with a role is never an ADE's.
pub const ROLE_KEY: &str = "instabox-role";
pub const ROLE_PROVIDER: &str = "amp-orb-provider";
pub const ROLE_ORB: &str = "amp-orb";
pub const PROVIDER_NAME: &str = "amp-orb-provider";
pub const PROVIDER_TEMPLATE: &str = "minimal";
pub const KEY_NAME: &str = "Amp orbs";
pub const KEY_SCOPES: [&str; 6] = [
    "machines:read",
    "machines:write",
    "machines:delete",
    "images:read",
    "images:write",
    "images:delete",
];
/// How long a key is good for. Keys rank by their expiry (`key_rank`): a lower value would
/// rank a new key below the one installed, and the provider would keep the old one.
pub const KEY_DAYS: u32 = 365;
/// What the sign-in terminal runs on the provider. Plain, as `ssh::terminal_args` wants.
pub const CONNECT_COMMAND: &str = "amp-orbs-connect";
/// What `amp-orbs` names its orb image snapshots and the snapshots of projects.
const BASE_PREFIX: &str = "amp-orb-base-";
const SNAP_PREFIX: &str = "amp-orb-snap-";
/// `instabox snapshot import` marks each sandbox it imports in with this key, the user's too.
const IMPORT_KEY: &str = "instabox-import";
/// The size of an orb when the plan allows it: Amp's default orb.
const ORB_SPEC: (u32, u32) = (4, 8192);
/// The line the install prints, before the status, when the provider keeps a newer key than the
/// setup's (`INSTALL_TEMPLATE`). The setup then revokes its own key, also when no status comes.
const KEPT_NEWER: &str = "AMP_ORBS_KEPT_NEWER_KEY";

const INSTALL_TIMEOUT_SECS: u32 = 600;
const STATUS_TIMEOUT_SECS: u32 = 60;

/// The instabox CLI the provider installs, and the hash of its npm tarball
/// (`npm view instabox@<version> dist.integrity`). The install refuses a tarball with another hash.
const INSTABOX_CLI: (&str, &str) = (
    "0.8.522",
    "sha512-DcB2w2q7bNQH3/dH6uZY5Y14gUgjRrbSZW7BcIj1eO7wrT+DJCBkfTRK/YB7ds+eANM6zKEBZ2nRG3Qet8FJeQ==",
);

const PROGRAM: &str = include_str!("../assets/amp-orbs/amp-orbs");
const PROVIDER_UNIT: &str = include_str!("../assets/amp-orbs/amp-orb-provider.service");
const IMAGE_UNIT: &str = include_str!("../assets/amp-orbs/amp-orb-image.service");
const IMAGE_TIMER: &str = include_str!("../assets/amp-orbs/amp-orb-image.timer");

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub enum Role {
    #[serde(rename = "ampOrbProvider")]
    Provider,
    #[serde(rename = "ampOrb")]
    Orb,
}

/// The role in a sandbox's metadata. None for an ordinary sandbox.
pub fn role(metadata: &BTreeMap<String, String>) -> Option<Role> {
    match metadata.get(ROLE_KEY).map(String::as_str) {
        Some(ROLE_PROVIDER) => Some(Role::Provider),
        Some(ROLE_ORB) => Some(Role::Orb),
        _ => None,
    }
}

/// The smallest size the plan allows: the provider only waits for Amp's jobs.
pub fn provider_spec(allowed: &[MachineSpec]) -> Option<MachineSpec> {
    allowed.iter().min_by_key(|s| (s.vcpus, s.mem_mib)).cloned()
}

/// The size of a new orb: Amp's default when the plan allows it, else the closest smaller one,
/// else the smallest.
pub fn orb_spec(allowed: &[MachineSpec]) -> Option<MachineSpec> {
    let (vcpus, mem_mib) = ORB_SPEC;
    allowed
        .iter()
        .filter(|s| s.vcpus <= vcpus && s.mem_mib <= mem_mib)
        .max_by_key(|s| (s.vcpus, s.mem_mib))
        .or_else(|| allowed.iter().min_by_key(|s| (s.vcpus, s.mem_mib)))
        .cloned()
}

/// What `amp-orbs status` prints.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ProviderStatus {
    #[serde(default)]
    pub version: u32,
    #[serde(default)]
    pub signed_in: bool,
    #[serde(default)]
    pub token_saved: bool,
    /// systemd's state of the provider service: `active` when it runs.
    #[serde(default)]
    pub service: String,
    #[serde(default)]
    pub image: ImageStatus,
    #[serde(default)]
    pub key_id: Option<String>,
    #[serde(default)]
    pub key_expires: Option<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ImageStatus {
    /// `none`, `building`, `ready` or `failed`.
    #[serde(default)]
    pub status: String,
    #[serde(default)]
    pub snapshot: Option<String>,
    #[serde(default)]
    pub finished_at: Option<String>,
    #[serde(default)]
    pub error: Option<String>,
}

impl ProviderStatus {
    /// Amp can send jobs: signed in, the provider token saved, the service running.
    pub fn connected(&self) -> bool {
        self.signed_in && self.token_saved && self.service == "active"
    }
}

/// The status in the last line of `amp-orbs status` output. None when there is none.
pub fn parse_status(stdout: &str) -> Option<ProviderStatus> {
    stdout
        .lines()
        .rev()
        .find(|l| l.trim_start().starts_with('{'))
        .and_then(|l| serde_json::from_str(l.trim()).ok())
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum OrbsStep {
    Creating,
    Installing,
    Removing,
}

/// Amp orbs in the app's state.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct OrbsView {
    /// The selected workspace may run Amp orbs: a paid plan with always-on sandboxes.
    pub allowed: bool,
    /// What a setup or a removal is doing now.
    pub step: Option<OrbsStep>,
    /// The provider sandbox `status` came from.
    pub provider_id: Option<String>,
    /// What the provider said when the app last asked.
    pub status: Option<ProviderStatus>,
}

/// Days before the provider's key expires when the app makes it a new one.
const RENEW_DAYS: i64 = 30;

/// True when the provider's key expires within `RENEW_DAYS` of `now`. False when its expiry is
/// not known.
pub fn renew_due(status: &ProviderStatus, now: chrono::DateTime<chrono::Utc>) -> bool {
    status
        .key_expires
        .as_deref()
        .and_then(|t| chrono::DateTime::parse_from_rfc3339(t).ok())
        .is_some_and(|t| t.with_timezone(&chrono::Utc) - now < chrono::Duration::days(RENEW_DAYS))
}

/// The name of the sandbox that imports the orb image for the provider `provider_id`. The
/// import marks every builder alike (`IMPORT_KEY`), so the name holds the provider's id: the
/// daily build and removal delete a builder of that name only, never an import of the user's.
pub fn builder_name(provider_id: &str) -> String {
    let id: String = provider_id
        .to_ascii_lowercase()
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() { c } else { '-' })
        .collect();
    let mut name = format!("amp-orb-builder-{id}");
    name.truncate(63);
    name.trim_end_matches('-').to_string()
}

/// Whether `name` is one `amp-orbs` gives a snapshot: the image's `amp-orb-base-<time>`
/// (`BASE_STAMP` in the program), or a project's `amp-orb-snap-<project>-<time>`, then
/// `-<tag>` (`snap_prefix` and `STAMP`). Removal deletes these only, never a snapshot of the
/// user's that only starts alike, such as `amp-orb-base-my-backup` or a base name with a tag.
fn orb_snapshot(name: &str) -> bool {
    fn time(s: &str) -> bool {
        (10..=13).contains(&s.len()) && s.bytes().all(|b| b.is_ascii_digit())
    }
    fn tag(s: &str) -> bool {
        s.len() == 8
            && s.bytes()
                .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
    }
    // What precedes the stamp, and whether a stamp ends `rest`: <time> or <time>-<tag>.
    fn before_stamp(rest: &str) -> Option<&str> {
        let (head, last) = rest.rsplit_once('-').unwrap_or(("", rest));
        if time(last) {
            return Some(head);
        }
        let (head, t) = head.rsplit_once('-').unwrap_or(("", head));
        (tag(last) && time(t)).then_some(head)
    }
    if let Some(rest) = name.strip_prefix(BASE_PREFIX) {
        return time(rest);
    }
    let Some(rest) = name.strip_prefix(SNAP_PREFIX) else {
        return false;
    };
    let Some(project) = before_stamp(rest) else {
        return false;
    };
    (1..=95).contains(&project.len())
        && project
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"._-".contains(&b))
}

/// `e` with `note` after what it says.
fn with_note(e: SandboxError, note: String) -> SandboxError {
    match e {
        SandboxError::Setup { ade, stderr_tail } => SandboxError::Setup {
            ade,
            stderr_tail: format!("{stderr_tail}\n{note}"),
        },
        other => fail(format!("{other}. {note}")),
    }
}

fn fail(message: impl Into<String>) -> SandboxError {
    SandboxError::Api(api::Error {
        status: 0,
        code: "amp_orbs".into(),
        message: message.into(),
        retryable: false,
        retry_after: None,
    })
}

/// A URL the install can write into the provider's environment as is.
fn plain_url(url: &str) -> Option<&str> {
    let url = url.trim_end_matches('/');
    let ok = !url.is_empty()
        && url
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || ":/._-".contains(c));
    ok.then_some(url)
}

/// The script that installs `amp-orbs` and its units on the provider and prints its status.
/// It reads the key from `AMP_ORBS_KEY`, `AMP_ORBS_KEY_ID`, `AMP_ORBS_KEY_EXPIRES` and
/// `AMP_ORBS_KEY_RANK`, which reach it as exec env: the key is never in the command text. `AMP_ORBS_BUILDER` names the
/// sandbox that imports the orb image (`builder_name`).
pub fn install_script(api_url: &str, orb: &MachineSpec) -> String {
    install_script_with(api_url, orb, INSTABOX_CLI)
}

/// `install_script` with the instabox CLI `cli`: (version, npm tarball hash).
fn install_script_with(api_url: &str, orb: &MachineSpec, cli: (&str, &str)) -> String {
    let api_line = plain_url(api_url)
        .map(|u| format!("INSTABOX_API_URL={u}\n"))
        .unwrap_or_default();
    INSTALL_TEMPLATE
        .replace("__PROGRAM__", PROGRAM.trim_end())
        .replace("__PROVIDER_UNIT__", PROVIDER_UNIT.trim_end())
        .replace("__IMAGE_UNIT__", IMAGE_UNIT.trim_end())
        .replace("__IMAGE_TIMER__", IMAGE_TIMER.trim_end())
        .replace("__API_LINE__", &api_line)
        .replace("__SIZE__", &format!("{}/{}", orb.vcpus, orb.mem_mib))
        .replace("__INSTABOX_VERSION__", cli.0)
        .replace("__INSTABOX_INTEGRITY__", cli.1)
}

/// Runs in two processes. The first saves the key in `/etc/amp-orbs/key.new`, which only root
/// reads, then starts the second without the key in its environment: no installer the second
/// starts can read the key, from its environment or from its parent's in /proc. The second
/// installs everything and, once all of it worked, puts the new key in place for systemd, which
/// reads it as root (`EnvironmentFile`).
const INSTALL_TEMPLATE: &str = r##"set -eu
: "${AMP_ORBS_KEY:?}" "${AMP_ORBS_KEY_ID:?}" "${AMP_ORBS_BUILDER:?}" "${AMP_ORBS_KEY_RANK:?}"
case "$AMP_ORBS_KEY_ID$AMP_ORBS_KEY_RANK" in
  *[!A-Za-z0-9_-]*) echo "The key id from instabox has characters it may not have" >&2; exit 1 ;;
esac
sudo -n install -d -m 0755 /etc/amp-orbs
# One install at a time: two InstaADE apps may set up or renew the key at once. The lock is
# held until the install ends, also in the second process, which inherits it.
state=${AMP_ORBS_STATE_DIR:-/var/lib/amp-orbs}
sudo -n install -d -o "$(id -un)" -g "$(id -gn)" -m 0755 "$state"
exec 9>"$state/install.lock"
flock -w 480 9 || { echo "Another install of Amp orbs still runs on the provider" >&2; exit 1; }
# A removal (`amp-orbs stop`) marked the provider: change nothing, for 30 minutes.
since=$(cat "$state/removing" 2>/dev/null || true)
case "$since" in
  ''|*[!0-9]*) ;;
  *) if [ $(( $(date +%s) - since )) -lt 1800 ]; then
       echo "Amp orbs are being removed from this workspace. Remove them again to finish, or click Repair after 30 minutes." >&2
       exit 1
     fi ;;
esac
# The provider keeps the newest key (`orbs::key_rank`): with an older one, change nothing.
used=$(sed -n 's/^AMP_ORBS_KEY_RANK=//p' "${AMP_ORBS_ENV_FILE:-/etc/amp-orbs/env}" 2>/dev/null || true)
if [ -n "$used" ] && [ "$used" != "$AMP_ORBS_KEY_RANK" ] \
  && [ "$(printf '%s\n%s\n' "$used" "$AMP_ORBS_KEY_RANK" | LC_ALL=C sort | tail -n 1)" = "$used" ]; then
  echo "The provider has a newer key: this install changes nothing" >&2
  # Before the status, which may not come: the setup revokes its key from this line.
  echo AMP_ORBS_KEPT_NEWER_KEY
  /usr/local/bin/amp-orbs status || true
  exit 0
fi
printf 'INSTABOX_API_KEY=%s\n' "$AMP_ORBS_KEY" | sudo -n sh -c 'umask 077 && cat > /etc/amp-orbs/key.new'
rest=$(mktemp)
cat > "$rest" <<'__AMP_ORBS_REST__'
set -eu
user=$(id -un)
group=$(id -gn)
home=$HOME
new=$(mktemp -d)
trap 'rm -rf "$new" "$0"' EXIT
cat > "$new/amp-orbs" <<'__AMP_ORBS_EOF__'
__PROGRAM__
__AMP_ORBS_EOF__
cat > "$new/amp-orb-provider.service" <<'__AMP_ORBS_EOF__'
__PROVIDER_UNIT__
__AMP_ORBS_EOF__
cat > "$new/amp-orb-image.service" <<'__AMP_ORBS_EOF__'
__IMAGE_UNIT__
__AMP_ORBS_EOF__
cat > "$new/amp-orb-image.timer" <<'__AMP_ORBS_EOF__'
__IMAGE_TIMER__
__AMP_ORBS_EOF__
cat > "$new/amp-orbs-connect" <<'__AMP_ORBS_EOF__'
#!/bin/sh
/usr/local/bin/amp-orbs connect "$@"
status=$?
printf '\nPress Enter to close. '
read -r _
exit $status
__AMP_ORBS_EOF__
if ! command -v jq >/dev/null 2>&1; then
  sudo -n apt-get update -qq >/dev/null
  sudo -n env DEBIAN_FRONTEND=noninteractive apt-get install -y -qq jq >/dev/null
fi
command -v npm >/dev/null 2>&1 && command -v node >/dev/null 2>&1 \
  || { echo "Amp orbs need Node.js and npm on the provider" >&2; exit 1; }
# The pinned instabox CLI, installed only when its tarball has the hash InstaADE knows.
(cd "$new" && npm pack --silent "instabox@__INSTABOX_VERSION__" >/dev/null)
pkg="$new/instabox-__INSTABOX_VERSION__.tgz"
sum=$(node -e 'const c = require("crypto"), f = require("fs");
  process.stdout.write("sha512-" + c.createHash("sha512").update(f.readFileSync(process.argv[1])).digest("base64"))' "$pkg")
[ "$sum" = "__INSTABOX_INTEGRITY__" ] \
  || { echo "instabox __INSTABOX_VERSION__ from npm does not have its known hash" >&2; exit 1; }
npm install -g --no-fund --no-audit --silent "$pkg" >/dev/null
prefix=$(npm prefix -g)
ib="$(npm root -g)/instabox/cli/instabox-linux-amd64"
[ -x "$ib" ] || ib="$prefix/bin/instabox"
[ -x "$ib" ] || { echo "The instabox CLI did not install" >&2; exit 1; }
find_amp() {
  for c in "$home/.amp/bin/amp" "$home/.local/bin/amp" "$prefix/bin/amp" "$(readlink -f /usr/local/bin/amp 2>/dev/null || true)"; do
    if [ -n "$c" ] && [ "$c" != /usr/local/bin/amp ] && [ -x "$c" ]; then echo "$c"; return 0; fi
  done
  return 1
}
if ! amp=$(find_amp); then
  # From npm, which checks the tarball against the registry's hash, not a script piped to a
  # shell. Not pinned: Amp's server and its CLI change together, so an old CLI could fail.
  npm install -g --no-fund --no-audit --silent @sourcegraph/amp >/dev/null
  amp=$(find_amp) || { echo "The Amp CLI did not install" >&2; exit 1; }
fi
cat > "$new/env" <<__AMP_ORBS_EOF__
HOME=$home
PATH=/usr/local/bin:/usr/bin:/bin:$prefix/bin
__API_LINE__AMP_ORBS_KEY_ID=$AMP_ORBS_KEY_ID
AMP_ORBS_KEY_EXPIRES=${AMP_ORBS_KEY_EXPIRES:-}
AMP_ORBS_KEY_RANK=$AMP_ORBS_KEY_RANK
AMP_ORBS_BUILDER=$AMP_ORBS_BUILDER
AMP_ORBS_SIZE=__SIZE__
__AMP_ORBS_EOF__
for u in amp-orb-provider.service amp-orb-image.service; do
  sed -e "s|__USER__|$user|" -e "s|__HOME__|$home|" "$new/$u" > "$new/$u.out"
  mv -f "$new/$u.out" "$new/$u"
done
sudo -n install -d -o "$user" -g "$group" -m 0755 /var/lib/amp-orbs
sudo -n install -m 0644 "$new/env" /etc/amp-orbs/env
sudo -n install -m 0755 "$new/amp-orbs" /usr/local/bin/amp-orbs
sudo -n install -m 0755 "$new/amp-orbs-connect" /usr/local/bin/amp-orbs-connect
sudo -n ln -sfn "$ib" /usr/local/bin/instabox
sudo -n ln -sfn "$amp" /usr/local/bin/amp
for u in amp-orb-provider.service amp-orb-image.service amp-orb-image.timer; do
  sudo -n install -m 0644 "$new/$u" "/etc/systemd/system/$u"
done
sudo -n mv -f /etc/amp-orbs/key.new /etc/amp-orbs/key
sudo -n systemctl daemon-reload
sudo -n systemctl enable -q amp-orb-provider.service amp-orb-image.timer
sudo -n systemctl reset-failed amp-orb-provider.service 2>/dev/null || true
sudo -n systemctl restart amp-orb-provider.service
sudo -n systemctl start amp-orb-image.timer
status=$(/usr/local/bin/amp-orbs status)
case "$status" in
  *'"status":"ready"'*|*'"status":"building"'*) ;;
  *) sudo -n systemctl start --no-block amp-orb-image.service
     status=$(/usr/local/bin/amp-orbs status) ;;
esac
printf '%s\n' "$status"
__AMP_ORBS_REST__
exec env -u AMP_ORBS_KEY bash "$rest""##;

/// The provider sandbox of `org` in `machines`. Fails when a sandbox has the provider's name
/// but is not the provider: it belongs to the user, and setup never takes it over.
pub fn find_provider<'a>(
    machines: &'a [Machine],
    org: &str,
) -> Result<Option<&'a Machine>, SandboxError> {
    // Only sandboxes the API says are in `org`: one without an org is in no workspace here.
    let mine = machines.iter().filter(|m| m.org_id == org);
    if let Some(m) = mine
        .clone()
        .find(|m| role(&m.metadata) == Some(Role::Provider))
    {
        return Ok(Some(m));
    }
    if mine.clone().any(|m| m.name == PROVIDER_NAME) {
        return Err(fail(format!(
            "A sandbox named {PROVIDER_NAME} is already in this workspace. Rename or delete it, then set up Amp orbs again."
        )));
    }
    Ok(None)
}

/// The orb sandboxes of `org`.
pub fn orbs_of<'a>(machines: &'a [Machine], org: &'a str) -> impl Iterator<Item = &'a Machine> {
    machines
        .iter()
        .filter(move |m| m.org_id == org && role(&m.metadata) == Some(Role::Orb))
}

/// `doing`: "set up" or "remove". Both manage a workspace key, which only managers may.
fn key_error(e: api::Error, doing: &str) -> SandboxError {
    if e.status == 403 {
        return fail(format!(
            "Only an owner or admin of this workspace can {doing} Amp orbs: it manages a workspace API key."
        ));
    }
    e.into()
}

/// The keys of Amp orbs in `org` that are not revoked. The API lists them by name, so no key
/// is lost when the provider cannot say its own.
async fn our_keys(
    client: &Client,
    org: &str,
    doing: &str,
) -> Result<Vec<api::OrgKeyInfo>, SandboxError> {
    let keys = client
        .org_api_keys(org)
        .await
        .map_err(|e| key_error(e, doing))?;
    Ok(keys.into_iter().filter(|k| k.name == KEY_NAME).collect())
}

/// Where a key stands among the keys of Amp orbs: the later its expiry, the newer, and its id
/// breaks a tie. Every InstaADE ranks keys alike, so setups that run at once agree on the
/// newest: the provider keeps it, and each setup revokes only keys older than its own.
/// Fixed width, so the provider compares two ranks as text.
pub fn key_rank(expires_at: Option<&str>, id: &str) -> String {
    let ms = expires_at
        .and_then(|e| chrono::DateTime::parse_from_rfc3339(e).ok())
        .map_or(0, |t| t.timestamp_millis().max(0));
    format!("{ms:015}-{id}")
}

/// Revokes every key in `ids`, and fails when one stays.
async fn revoke_all(client: &Client, org: &str, ids: &[String]) -> Result<(), SandboxError> {
    let mut left = Vec::new();
    for id in ids {
        if let Err(e) = client.revoke_org_api_key(org, id).await {
            left.push(format!("{id} ({})", e.message));
        }
    }
    if left.is_empty() {
        Ok(())
    } else {
        Err(fail(format!("Cannot revoke key {}", left.join(", "))))
    }
}

/// Runs `amp-orbs <cmd>` on the provider, when it has `amp-orbs`.
fn program(cmd: &str, timeout_seconds: u32) -> ExecRequest {
    ExecRequest {
        cmd: format!("if [ -x /usr/local/bin/amp-orbs ]; then /usr/local/bin/amp-orbs {cmd}; fi"),
        timeout_seconds: Some(timeout_seconds),
        ..Default::default()
    }
}

async fn create_provider(
    client: &Client,
    org: &str,
    spec: &MachineSpec,
) -> Result<String, SandboxError> {
    let body = CreateMachineRequest {
        name: PROVIDER_NAME.into(),
        template_id: Some(PROVIDER_TEMPLATE.into()),
        snapshot_id: None,
        vcpus: Some(spec.vcpus),
        mem_mib: Some(spec.mem_mib),
        metadata: Some(BTreeMap::from([(
            ROLE_KEY.to_string(),
            ROLE_PROVIDER.to_string(),
        )])),
        auto_suspend_after_seconds: Some(0),
        org_id: Some(org.to_string()),
        ..Default::default()
    };
    let key = new_key();
    let op = retry_transient(|| client.create(&body, &key)).await?;
    Ok(wait_op(client, &op, CREATE_WAIT).await?.id)
}

async fn exec(
    client: &Client,
    id: &str,
    req: &ExecRequest,
) -> Result<api::ExecResult, SandboxError> {
    let secs = req.timeout_seconds.unwrap_or(STATUS_TIMEOUT_SECS);
    let r = client.exec(id, req).await?;
    if r.exit_code != 0 || r.timed_out {
        return Err(setup_failure(Ade::Amp, &r, secs));
    }
    Ok(r)
}

/// What a finished setup knows.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SetUp {
    pub provider_id: String,
    pub status: Option<ProviderStatus>,
}

/// Sets Amp orbs up in `org`, or repairs them: mints a workspace key, creates the provider
/// (or wakes the one there is) and installs `amp-orbs` on it with the key. A failed setup
/// revokes the new key. A finished one revokes every key of Amp orbs older than the new one
/// (`key_rank`), and fails when one stays, so Repair tries again.
///
/// Another InstaADE may set up or renew at the same time. The provider installs one key at a
/// time and keeps the newest: when it already has a newer key than this setup's, the install
/// changes nothing and this setup revokes its own key. No setup revokes a newer key, so none
/// revokes the key the provider uses.
pub async fn set_up(
    client: &Client,
    org: &str,
    api_url: &str,
    allowed: &[MachineSpec],
    progress: impl Fn(OrbsStep),
) -> Result<SetUp, SandboxError> {
    let machines = client.machines().await?;
    let existing = find_provider(&machines, org)?.cloned();
    let spec =
        provider_spec(allowed).ok_or_else(|| fail("This workspace allows no sandbox size"))?;
    let orb = orb_spec(allowed).unwrap_or_else(|| spec.clone());
    // The keys first: nothing is created for someone who may not manage them.
    our_keys(client, org, "set up").await?;
    let key = client
        .create_org_api_key(org, KEY_NAME, &KEY_SCOPES, KEY_DAYS)
        .await
        .map_err(|e| key_error(e, "set up"))?;
    let rank = key_rank(key.api_key.expires_at.as_deref(), &key.api_key.id);
    let installed = async {
        let id = match existing {
            Some(m) => {
                if m.state != "running" {
                    progress(OrbsStep::Creating);
                }
                ensure_running(client, &m.id).await?;
                m.id
            }
            None => {
                progress(OrbsStep::Creating);
                create_provider(client, org, &spec).await?
            }
        };
        progress(OrbsStep::Installing);
        let req = ExecRequest {
            cmd: install_script(api_url, &orb),
            timeout_seconds: Some(INSTALL_TIMEOUT_SECS),
            envs: Some(BTreeMap::from([
                ("AMP_ORBS_KEY".to_string(), key.key.clone()),
                ("AMP_ORBS_KEY_ID".to_string(), key.api_key.id.clone()),
                ("AMP_ORBS_BUILDER".to_string(), builder_name(&id)),
                (
                    "AMP_ORBS_KEY_EXPIRES".to_string(),
                    key.api_key.expires_at.clone().unwrap_or_default(),
                ),
                ("AMP_ORBS_KEY_RANK".to_string(), rank.clone()),
            ])),
            no_history: true,
        };
        let r = exec(client, &id, &req).await?;
        let kept_newer = r.stdout.lines().any(|l| l.trim() == KEPT_NEWER);
        Ok::<_, SandboxError>((id, parse_status(&r.stdout), kept_newer))
    }
    .await;
    let (provider_id, status, kept_newer) = match installed {
        Err(e) => {
            return Err(
                match client.revoke_org_api_key(org, &key.api_key.id).await {
                    Ok(()) => e,
                    Err(r) => with_note(
                        e,
                        format!(
                            "The new key {} is still valid: {}. Click Repair to try again.",
                            key.api_key.id, r.message
                        ),
                    ),
                },
            );
        }
        Ok(done) => done,
    };
    // Listed now, after the install: a key that another setup made meanwhile is in the list.
    let keys = our_keys(client, org, "set up").await?;
    // Another setup's newer key may have won. The install says so, also when the provider's
    // status does not come, and the status says which key the provider uses.
    let lost = kept_newer
        || status
            .as_ref()
            .and_then(|s| s.key_id.as_deref())
            .is_some_and(|used| used != key.api_key.id);
    let revoke: Vec<String> = keys
        .iter()
        .filter(|k| {
            if k.id == key.api_key.id {
                lost
            } else {
                key_rank(k.expires_at.as_deref(), &k.id) < rank
            }
        })
        .map(|k| k.id.clone())
        .collect();
    revoke_all(client, org, &revoke)
        .await
        .map_err(|e| {
            fail(format!(
                "Amp orbs run, but a key they no longer use is still valid. Click Repair to try again. {e}"
            ))
        })?;
    Ok(SetUp {
        provider_id,
        status,
    })
}

/// The provider's status. None when it has no `amp-orbs` that answers.
pub async fn status(client: &Client, id: &str) -> Result<Option<ProviderStatus>, SandboxError> {
    let req = program("status", STATUS_TIMEOUT_SECS);
    Ok(parse_status(&exec(client, id, &req).await?.stdout))
}

/// Starts a new import of the orb image. It runs on the provider for a few minutes.
pub async fn rebuild_image(client: &Client, id: &str) -> Result<(), SandboxError> {
    let req = ExecRequest {
        cmd: "sudo -n systemctl start --no-block amp-orb-image.service".into(),
        timeout_seconds: Some(STATUS_TIMEOUT_SECS),
        ..Default::default()
    };
    exec(client, id, &req).await.map(|_| ())
}

/// What `e` says, without the words its kind puts around it.
fn reason(e: &SandboxError) -> String {
    match e {
        SandboxError::Setup { stderr_tail, .. } => stderr_tail.trim().to_string(),
        SandboxError::Api(e) => e.message.clone(),
        other => other.to_string(),
    }
}

/// Says that dispatch stays stopped after a removal, because `e`. Amp deletes no orb meanwhile.
fn still_stopped(e: &SandboxError) -> String {
    format!(
        "Amp orbs are stopped on the provider, so Amp cannot delete an orb, and they did not start again: {}. Click Remove Amp orbs again to start them.",
        reason(e)
    )
}

/// Refuses a removal while `n` orbs are left. `stopped` is why dispatch did not start again.
fn orbs_left(n: usize, stopped: Option<&SandboxError>) -> SandboxError {
    let what = if n == 1 {
        "1 orb sandbox is"
    } else {
        "orb sandboxes are"
    };
    let mut message = format!(
        "{what} left. Delete their threads in Amp first, so Amp deletes their sandboxes too."
    );
    if let Some(e) = stopped {
        message.push(' ');
        message.push_str(&still_stopped(e));
    }
    fail(message)
}

/// Starts dispatch on the provider `id` again and clears its removal mark (`amp-orbs start`).
async fn start_dispatch(client: &Client, id: &str) -> Result<(), SandboxError> {
    exec(client, id, &program("start", STATUS_TIMEOUT_SECS))
        .await
        .map(drop)
}

/// Starts dispatch on the running provider `id` when it does not run. Amp deletes an orb only
/// through dispatch, and a removal that found an orb after its stop and could not start dispatch
/// again left it stopped. Returns why dispatch did not start. When the status cannot be read,
/// nothing changes: the next removal tries again.
async fn dispatch_on(client: &Client, id: &str) -> Option<SandboxError> {
    match status(client, id).await {
        Ok(Some(s)) if s.service == "active" => None,
        Ok(_) => start_dispatch(client, id).await.err(),
        Err(_) => None,
    }
}

/// Deletes the import builder `builder` and every orb snapshot of `org`. It uses the user's
/// sign-in, not the provider's key, so a second removal can do it also once that key is
/// revoked. Fails when one of them stays.
async fn purge(
    client: &Client,
    org: &str,
    machines: &[Machine],
    builder: &str,
) -> Result<(), SandboxError> {
    let mut left = Vec::new();
    for m in machines
        .iter()
        .filter(|m| m.org_id == org && m.name == builder && m.metadata.contains_key(IMPORT_KEY))
    {
        if let Err(e) = crate::sandbox::lifecycle::delete(client, &m.id, When::MinimumEnd).await {
            left.push(format!("{} ({e})", m.name));
        }
    }
    let snapshots: Vec<_> = client
        .snapshots()
        .await?
        .into_iter()
        .filter(|s| s.org_id.as_deref() == Some(org) && orb_snapshot(&s.name))
        .collect();
    for s in &snapshots {
        if let Err(e) = client.delete_snapshot(&s.id, &new_key()).await {
            left.push(format!("{} ({})", s.name, e.message));
        }
    }
    if left.is_empty() {
        Ok(())
    } else {
        Err(fail(format!(
            "Cannot delete {}. Click Remove Amp orbs again to try again.",
            left.join(", ")
        )))
    }
}

/// Removes Amp orbs from `org`. Each step must succeed before the next one starts:
/// 1. Stops dispatch, so Amp can start no orb, and marks the provider as being removed, so no
///    install in another InstaADE starts it again (`amp-orbs stop`). Then reads the sandboxes
///    from the API. With an orb left it starts dispatch again and refuses: Amp still has its
///    thread, and deletes its orb only through dispatch. When dispatch does not start, the
///    error says so, and the next removal starts it before it refuses (`dispatch_on`).
/// 2. Deletes the orb snapshots and the import builder (`purge`).
/// 3. Revokes every key of Amp orbs, listed after the stop.
/// 4. Deletes the provider.
///
/// Each step uses the user's sign-in, and the stop only needs the provider to run, so a second
/// removal can finish what a failed one left, also after step 3.
pub async fn remove(client: &Client, org: &str, provider: &Machine) -> Result<(), SandboxError> {
    let machines = client.machines().await?;
    let n = orbs_of(&machines, org).count();
    if n > 0 {
        let stopped = match find_provider(&machines, org).ok().flatten() {
            Some(p) if p.state == "running" => dispatch_on(client, &p.id).await,
            _ => None,
        };
        return Err(orbs_left(n, stopped.as_ref()));
    }
    // Only managers go on: the keys are listed again below.
    our_keys(client, org, "remove").await?;
    ensure_running(client, &provider.id).await?;
    exec(client, &provider.id, &program("stop", STATUS_TIMEOUT_SECS)).await?;
    // An orb that Amp started before the stop is listed by now.
    let machines = match client.machines().await {
        Ok(machines) => machines,
        Err(e) => {
            let e = SandboxError::from(e);
            return Err(match start_dispatch(client, &provider.id).await {
                Ok(()) => e,
                Err(s) => with_note(e, still_stopped(&s)),
            });
        }
    };
    let n = orbs_of(&machines, org).count();
    if n > 0 {
        let stopped = start_dispatch(client, &provider.id).await.err();
        return Err(orbs_left(n, stopped.as_ref()));
    }
    // Listed after the stop: no install puts a key in place from now on, so a key that a setup
    // in another InstaADE made meanwhile is in the list, or that setup revokes it itself.
    let keys: Vec<String> = our_keys(client, org, "remove")
        .await?
        .into_iter()
        .map(|k| k.id)
        .collect();
    purge(client, org, &machines, &builder_name(&provider.id)).await?;
    revoke_all(client, org, &keys).await?;
    crate::sandbox::lifecycle::delete(client, &provider.id, When::MinimumEnd)
        .await
        .map(|_| ())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::api::Credentials;
    use async_trait::async_trait;
    use std::sync::Arc;
    use url::Url;
    use wiremock::matchers::{body_partial_json, body_string_contains, method, path};
    use wiremock::{Mock, MockServer, ResponseTemplate};

    struct Creds;

    #[async_trait]
    impl Credentials for Creds {
        async fn bearer(&self) -> crate::api::Result<String> {
            Ok("iba_x".into())
        }
        async fn refreshed(&self) -> crate::api::Result<String> {
            Ok("iba_x".into())
        }
    }

    fn client(server: &MockServer) -> Client {
        Client::new(Url::parse(&server.uri()).unwrap(), Arc::new(Creds))
    }

    fn spec(vcpus: u32, mem_mib: u32) -> MachineSpec {
        MachineSpec {
            vcpus,
            mem_mib,
            gpu: None,
        }
    }

    fn pro() -> Vec<MachineSpec> {
        vec![spec(4, 8192), spec(2, 4096), spec(8, 16384)]
    }

    fn machine(
        id: &str,
        name: &str,
        state: &str,
        metadata: serde_json::Value,
    ) -> serde_json::Value {
        serde_json::json!({
            "id": id, "name": name, "state": state, "revision": 1,
            "template": {"id": "minimal", "version": 1, "digest": "d"},
            "spec": {"vcpus": 2, "memMiB": 4096, "persistentDiskGiB": 10},
            "runtime": {"ready": true}, "autoSuspendAfterSeconds": 0,
            "maxRunMinutes": -1, "runStartedAt": null, "cooldownUntil": null,
            "metadata": metadata, "orgId": "o1", "free": false, "operationId": null
        })
    }

    fn provider_json(state: &str) -> serde_json::Value {
        machine(
            "p1",
            PROVIDER_NAME,
            state,
            serde_json::json!({ROLE_KEY: ROLE_PROVIDER}),
        )
    }

    const STATUS_LINE: &str = r#"{"version":1,"signedIn":false,"tokenSaved":false,"service":"active","image":{"status":"building","snapshot":null,"finishedAt":null,"error":null},"keyId":"wkey_1","keyExpires":"2027-12-03T00:00:00Z"}"#;

    async fn list(server: &MockServer, machines: Vec<serde_json::Value>) {
        Mock::given(method("GET"))
            .and(path("/v1/machines"))
            .respond_with(
                ResponseTemplate::new(200).set_body_json(serde_json::json!({"machines": machines})),
            )
            .mount(server)
            .await;
    }

    async fn key(server: &MockServer, expect: u64) {
        Mock::given(method("POST"))
            .and(path("/v1/orgs/o1/keys"))
            .and(body_partial_json(serde_json::json!({
                "name": KEY_NAME, "scopes": KEY_SCOPES, "expiresInDays": KEY_DAYS
            })))
            .respond_with(ResponseTemplate::new(201).set_body_json(serde_json::json!({
                "apiKey": {"id": "wkey_1", "expiresAt": "2027-12-03T00:00:00Z"},
                "key": "ibk_secret"
            })))
            .expect(expect)
            .mount(server)
            .await;
    }

    async fn install(server: &MockServer, exit_code: i32, stderr: &str) {
        Mock::given(method("POST"))
            .and(path("/v1/machines/p1/exec"))
            .and(body_string_contains("set -eu"))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                "stdout": format!("{STATUS_LINE}\n"), "stderr": stderr, "exitCode": exit_code
            })))
            .expect(1)
            .mount(server)
            .await;
    }

    /// GET of the org's keys: (id, name) pairs, with no expiry.
    async fn keys(server: &MockServer, keys: &[(&str, &str)]) {
        let keys: Vec<_> = keys.iter().map(|(id, name)| (*id, *name, None)).collect();
        keys_expiring(server, &keys).await;
    }

    /// GET of the org's keys: (id, name, expiry).
    async fn keys_expiring(server: &MockServer, keys: &[(&str, &str, Option<&str>)]) {
        let keys: Vec<_> = keys
            .iter()
            .map(|(id, name, e)| serde_json::json!({"id": id, "name": name, "expiresAt": e}))
            .collect();
        Mock::given(method("GET"))
            .and(path("/v1/orgs/o1/keys"))
            .respond_with(
                ResponseTemplate::new(200).set_body_json(serde_json::json!({"keys": keys})),
            )
            .mount(server)
            .await;
    }

    async fn revoke(server: &MockServer, id: &str, expect: u64) {
        Mock::given(method("DELETE"))
            .and(path(format!("/v1/orgs/o1/keys/{id}")))
            .respond_with(ResponseTemplate::new(204))
            .expect(expect)
            .mount(server)
            .await;
    }

    #[tokio::test]
    async fn set_up_creates_the_provider_always_on() {
        let server = MockServer::start().await;
        list(&server, vec![]).await;
        keys(&server, &[]).await;
        key(&server, 1).await;
        Mock::given(method("POST"))
            .and(path("/v1/machines"))
            .and(body_partial_json(serde_json::json!({
                "name": PROVIDER_NAME, "templateId": "minimal", "vcpus": 2, "memMiB": 4096,
                "autoSuspendAfterSeconds": 0, "orgId": "o1",
                "metadata": {ROLE_KEY: ROLE_PROVIDER}
            })))
            .respond_with(ResponseTemplate::new(202).set_body_json(serde_json::json!({
                "id": "op1", "machineId": "p1", "type": "create", "state": "succeeded",
                "machine": provider_json("running")
            })))
            .expect(1)
            .mount(&server)
            .await;
        install(&server, 0, "").await;
        revoke(&server, "wkey_1", 0).await;
        let steps = std::sync::Mutex::new(Vec::new());
        let done = set_up(
            &client(&server),
            "o1",
            "https://api.instabox.sh",
            &pro(),
            |s| steps.lock().unwrap().push(s),
        )
        .await
        .unwrap();
        assert_eq!(done.provider_id, "p1");
        let status = done.status.unwrap();
        assert_eq!(status.image.status, "building");
        assert!(!status.connected());
        assert_eq!(
            *steps.lock().unwrap(),
            vec![OrbsStep::Creating, OrbsStep::Installing]
        );
    }

    #[tokio::test]
    async fn set_up_reuses_the_provider_and_revokes_its_old_key() {
        let server = MockServer::start().await;
        list(&server, vec![provider_json("running")]).await;
        Mock::given(method("GET"))
            .and(path("/v1/machines/p1"))
            .respond_with(ResponseTemplate::new(200).set_body_json(provider_json("running")))
            .mount(&server)
            .await;
        key(&server, 1).await;
        Mock::given(method("POST"))
            .and(path("/v1/machines"))
            .respond_with(ResponseTemplate::new(500))
            .expect(0)
            .mount(&server)
            .await;
        // The old keys come from the API, not from the provider, which may not answer.
        keys(
            &server,
            &[
                ("wkey_old", KEY_NAME),
                ("wkey_older", KEY_NAME),
                ("wkey_ci", "ci"),
            ],
        )
        .await;
        Mock::given(method("POST"))
            .and(path("/v1/machines/p1/exec"))
            .and(body_string_contains("amp-orbs status; fi"))
            .respond_with(ResponseTemplate::new(500))
            .expect(0)
            .mount(&server)
            .await;
        install(&server, 0, "").await;
        revoke(&server, "wkey_old", 1).await;
        revoke(&server, "wkey_older", 1).await;
        revoke(&server, "wkey_ci", 0).await;
        revoke(&server, "wkey_1", 0).await;
        let done = set_up(
            &client(&server),
            "o1",
            "https://api.instabox.sh",
            &pro(),
            |_| {},
        )
        .await
        .unwrap();
        assert_eq!(done.provider_id, "p1");
    }

    #[test]
    fn only_the_names_amp_orbs_gives_are_orb_snapshots() {
        for ours in [
            "amp-orb-base-1800000000",
            "amp-orb-base-1800000000123",
            "amp-orb-snap-repo-1800000001",
            "amp-orb-snap-repo-1800000001-0a1b2c3d",
            "amp-orb-snap-owner-repo.git_x-1800000001-0a1b2c3d",
            "amp-orb-snap-2024-1800000001",
        ] {
            assert!(orb_snapshot(ours), "{ours}");
        }
        for not in [
            "amp-orb-base-my-backup",
            "amp-orb-base-",
            "amp-orb-base-180000000",
            "amp-orb-base-repo-1800000000",
            // Only a project snapshot has a tag: amp-orbs names a base one by its time alone.
            "amp-orb-base-1800000000-0a1b2c3d",
            "amp-orb-snap-important",
            "amp-orb-snap-1800000001",
            "amp-orb-snap--1800000001",
            "amp-orb-snap-repo-1800000001-ZZZZZZZZ",
            "amp-orb-snap-repo-1800000001-0a1b2c3",
            "amp-orb-snap-re po-1800000001",
            "my-amp-orb-base-1800000000",
        ] {
            assert!(!orb_snapshot(not), "{not}");
        }
        let long = format!("amp-orb-snap-{}-1800000001", "p".repeat(96));
        assert!(!orb_snapshot(&long));
    }

    #[test]
    fn keys_rank_by_expiry_then_id() {
        let r = |e: Option<&str>, id: &str| key_rank(e, id);
        let later = r(Some("2027-12-04T20:33:54.138243Z"), "wkey_a");
        let earlier = r(Some("2027-12-04T20:33:54.137Z"), "wkey_z");
        assert!(earlier < later, "{earlier} {later}");
        assert!(
            r(Some("2027-12-04T20:33:54Z"), "wkey_a") < r(Some("2027-12-04T20:33:54Z"), "wkey_b")
        );
        assert!(
            r(None, "wkey_z") < earlier,
            "a key without an expiry is the oldest"
        );
        assert_eq!(
            r(Some("2027-12-04T20:33:54.138Z"), "k1"),
            "001827952434138-k1"
        );
        assert_eq!(r(Some("soon"), "k1"), "000000000000000-k1");
    }

    /// A setup whose install leaves the provider with `used`, and the keys listed after it.
    async fn setup_after_another(used: &str, keys: &[(&str, &str, Option<&str>)]) -> MockServer {
        setup_printing(&format!("{}\n", STATUS_LINE.replace("wkey_1", used)), keys).await
    }

    /// A setup whose install prints `stdout`, and the keys listed after it.
    async fn setup_printing(stdout: &str, keys: &[(&str, &str, Option<&str>)]) -> MockServer {
        let server = MockServer::start().await;
        list(&server, vec![provider_json("running")]).await;
        Mock::given(method("GET"))
            .and(path("/v1/machines/p1"))
            .respond_with(ResponseTemplate::new(200).set_body_json(provider_json("running")))
            .mount(&server)
            .await;
        key(&server, 1).await;
        keys_expiring(&server, keys).await;
        Mock::given(method("POST"))
            .and(path("/v1/machines/p1/exec"))
            .and(body_string_contains("set -eu"))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                "stdout": stdout, "stderr": "", "exitCode": 0
            })))
            .expect(1)
            .mount(&server)
            .await;
        server
    }

    #[tokio::test]
    async fn a_setup_revokes_only_the_keys_older_than_its_own() {
        // wkey_1, this setup's, expires 2027-12-03. Another setup made wkey_next meanwhile.
        let server = setup_after_another(
            "wkey_1",
            &[
                ("wkey_old", KEY_NAME, Some("2027-01-01T00:00:00Z")),
                ("wkey_1", KEY_NAME, Some("2027-12-03T00:00:00Z")),
                ("wkey_next", KEY_NAME, Some("2027-12-03T00:00:01Z")),
                ("wkey_ci", "ci", None),
            ],
        )
        .await;
        revoke(&server, "wkey_old", 1).await;
        revoke(&server, "wkey_1", 0).await;
        revoke(&server, "wkey_next", 0).await;
        revoke(&server, "wkey_ci", 0).await;
        set_up(&client(&server), "o1", "", &pro(), |_| {})
            .await
            .unwrap();
    }

    #[tokio::test]
    async fn a_setup_whose_key_lost_to_a_newer_one_revokes_its_own() {
        let server = setup_after_another(
            "wkey_next",
            &[
                ("wkey_1", KEY_NAME, Some("2027-12-03T00:00:00Z")),
                ("wkey_next", KEY_NAME, Some("2027-12-03T00:00:01Z")),
            ],
        )
        .await;
        revoke(&server, "wkey_1", 1).await;
        revoke(&server, "wkey_next", 0).await;
        let done = set_up(&client(&server), "o1", "", &pro(), |_| {})
            .await
            .unwrap();
        assert_eq!(
            done.status.unwrap().key_id.as_deref(),
            Some("wkey_next"),
            "the provider runs with the newer key"
        );
    }

    #[tokio::test]
    async fn a_setup_whose_key_lost_revokes_its_own_also_with_no_status() {
        // The provider kept its newer key, and its status then printed nothing.
        let server = setup_printing(
            "AMP_ORBS_KEPT_NEWER_KEY\n",
            &[
                ("wkey_1", KEY_NAME, Some("2027-12-03T00:00:00Z")),
                ("wkey_next", KEY_NAME, Some("2027-12-03T00:00:01Z")),
            ],
        )
        .await;
        revoke(&server, "wkey_1", 1).await;
        revoke(&server, "wkey_next", 0).await;
        let done = set_up(&client(&server), "o1", "", &pro(), |_| {})
            .await
            .unwrap();
        assert_eq!(done.status, None);
    }

    #[tokio::test]
    async fn a_failed_install_whose_key_stays_says_so() {
        let server = MockServer::start().await;
        list(&server, vec![]).await;
        keys(&server, &[]).await;
        key(&server, 1).await;
        Mock::given(method("POST"))
            .and(path("/v1/machines"))
            .respond_with(ResponseTemplate::new(202).set_body_json(serde_json::json!({
                "id": "op1", "machineId": "p1", "type": "create", "state": "succeeded",
                "machine": provider_json("running")
            })))
            .mount(&server)
            .await;
        install(&server, 1, "npm ERR! boom").await;
        Mock::given(method("DELETE"))
            .and(path("/v1/orgs/o1/keys/wkey_1"))
            .respond_with(ResponseTemplate::new(500).set_body_json(serde_json::json!(
                {"error": {"code": "internal", "message": "boom", "retryable": false}})))
            .mount(&server)
            .await;
        let e = set_up(&client(&server), "o1", "", &pro(), |_| {})
            .await
            .unwrap_err();
        assert!(matches!(e, SandboxError::Setup { .. }), "{e:?}");
        let e = e.to_string();
        assert!(e.contains("npm ERR! boom"), "{e}");
        assert!(e.contains("The new key wkey_1 is still valid"), "{e}");
        assert!(e.contains("Click Repair"), "{e}");
    }

    #[tokio::test]
    async fn set_up_refuses_a_foreign_sandbox() {
        let server = MockServer::start().await;
        list(
            &server,
            vec![machine(
                "u1",
                PROVIDER_NAME,
                "running",
                serde_json::json!({}),
            )],
        )
        .await;
        key(&server, 0).await;
        let e = set_up(&client(&server), "o1", "", &pro(), |_| {})
            .await
            .unwrap_err();
        assert!(e.to_string().contains("Rename or delete it"), "{e}");
    }

    #[tokio::test]
    async fn a_failed_install_revokes_the_key() {
        let server = MockServer::start().await;
        list(&server, vec![]).await;
        keys(&server, &[("wkey_old", KEY_NAME)]).await;
        key(&server, 1).await;
        Mock::given(method("POST"))
            .and(path("/v1/machines"))
            .respond_with(ResponseTemplate::new(202).set_body_json(serde_json::json!({
                "id": "op1", "machineId": "p1", "type": "create", "state": "succeeded",
                "machine": provider_json("running")
            })))
            .mount(&server)
            .await;
        install(&server, 1, "npm ERR! boom").await;
        revoke(&server, "wkey_1", 1).await;
        // The old key still serves the provider.
        revoke(&server, "wkey_old", 0).await;
        let e = set_up(&client(&server), "o1", "", &pro(), |_| {})
            .await
            .unwrap_err();
        assert!(matches!(e, SandboxError::Setup { .. }), "{e:?}");
        assert!(e.to_string().contains("npm ERR! boom"), "{e}");
    }

    #[tokio::test]
    async fn a_member_who_may_not_make_keys_gets_told_why() {
        let server = MockServer::start().await;
        list(&server, vec![]).await;
        Mock::given(method("GET"))
            .and(path("/v1/orgs/o1/keys"))
            .respond_with(ResponseTemplate::new(403).set_body_json(serde_json::json!(
                {"error": {"code": "permission_denied", "message": "no", "retryable": false}})))
            .mount(&server)
            .await;
        key(&server, 0).await;
        Mock::given(method("POST"))
            .and(path("/v1/machines"))
            .respond_with(ResponseTemplate::new(500))
            .expect(0)
            .mount(&server)
            .await;
        let e = set_up(&client(&server), "o1", "", &pro(), |_| {})
            .await
            .unwrap_err();
        assert!(e.to_string().contains("owner or admin"), "{e}");
    }

    #[tokio::test]
    async fn key_never_appears_in_exec_text() {
        let server = MockServer::start().await;
        list(&server, vec![]).await;
        keys(&server, &[]).await;
        key(&server, 1).await;
        Mock::given(method("POST"))
            .and(path("/v1/machines"))
            .respond_with(ResponseTemplate::new(202).set_body_json(serde_json::json!({
                "id": "op1", "machineId": "p1", "type": "create", "state": "succeeded",
                "machine": provider_json("running")
            })))
            .mount(&server)
            .await;
        install(&server, 0, "").await;
        set_up(&client(&server), "o1", "", &pro(), |_| {})
            .await
            .unwrap();
        let requests = server.received_requests().await.unwrap();
        let exec = requests
            .iter()
            .find(|r| r.url.path() == "/v1/machines/p1/exec")
            .unwrap();
        let body: serde_json::Value = serde_json::from_slice(&exec.body).unwrap();
        assert!(!body["cmd"].as_str().unwrap().contains("ibk_secret"));
        assert_eq!(body["envs"]["AMP_ORBS_KEY"], "ibk_secret");
        assert_eq!(body["envs"]["AMP_ORBS_KEY_ID"], "wkey_1");
        assert_eq!(
            body["envs"]["AMP_ORBS_KEY_RANK"],
            key_rank(Some("2027-12-03T00:00:00Z"), "wkey_1")
        );
        assert_eq!(body["noHistory"], true);
    }

    #[tokio::test]
    async fn an_old_key_that_stays_fails_the_repair() {
        let server = MockServer::start().await;
        list(&server, vec![provider_json("running")]).await;
        Mock::given(method("GET"))
            .and(path("/v1/machines/p1"))
            .respond_with(ResponseTemplate::new(200).set_body_json(provider_json("running")))
            .mount(&server)
            .await;
        keys(&server, &[("wkey_old", KEY_NAME)]).await;
        key(&server, 1).await;
        install(&server, 0, "").await;
        Mock::given(method("DELETE"))
            .and(path("/v1/orgs/o1/keys/wkey_old"))
            .respond_with(ResponseTemplate::new(500).set_body_json(serde_json::json!(
                {"error": {"code": "internal", "message": "boom", "retryable": false}})))
            .mount(&server)
            .await;
        let e = set_up(&client(&server), "o1", "", &pro(), |_| {})
            .await
            .unwrap_err();
        assert!(e.to_string().contains("Click Repair"), "{e}");
        assert!(e.to_string().contains("wkey_old"), "{e}");
    }

    fn orb_json(id: &str) -> serde_json::Value {
        machine(
            id,
            &format!("amp-{id}"),
            "running",
            serde_json::json!({ROLE_KEY: ROLE_ORB, "amp-orb-id": format!("amp-{id}")}),
        )
    }

    /// The provider answers each `amp-orbs <cmd>` with `exit`, `expect` times.
    async fn program_call(server: &MockServer, cmd: &str, exit: i32, expect: u64) {
        Mock::given(method("POST"))
            .and(path("/v1/machines/p1/exec"))
            .and(body_string_contains(format!("amp-orbs {cmd}; fi")))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                "stdout": "", "stderr": if exit == 0 { "" } else { "amp-orbs: Cannot stop the provider" },
                "exitCode": exit
            })))
            .expect(expect)
            .mount(server)
            .await;
    }

    async fn provider_get(server: &MockServer) {
        Mock::given(method("GET"))
            .and(path("/v1/machines/p1"))
            .respond_with(ResponseTemplate::new(200).set_body_json(provider_json("running")))
            .mount(server)
            .await;
    }

    fn denied() -> ResponseTemplate {
        ResponseTemplate::new(403).set_body_json(serde_json::json!(
            {"error": {"code": "permission_denied", "message": "no", "retryable": false}}))
    }

    fn deleted(id: &str, name: &str) -> ResponseTemplate {
        ResponseTemplate::new(202).set_body_json(serde_json::json!({
            "id": format!("op-{id}"), "machineId": id, "type": "delete", "state": "succeeded",
            "machine": machine(id, name, "deleted", serde_json::json!({}))
        }))
    }

    async fn provider_delete(server: &MockServer, expect: u64) {
        Mock::given(method("DELETE"))
            .and(path("/v1/machines/p1"))
            .respond_with(deleted("p1", PROVIDER_NAME))
            .expect(expect)
            .mount(server)
            .await;
    }

    fn snapshot_json(id: &str, name: &str, org: &str) -> serde_json::Value {
        serde_json::json!({"id": id, "name": name, "status": "ready", "orgId": org,
            "template": {"id": "minimal", "version": 1, "digest": "d"}})
    }

    async fn snapshots(server: &MockServer, list: Vec<serde_json::Value>) {
        Mock::given(method("GET"))
            .and(path("/v1/snapshots"))
            .respond_with(
                ResponseTemplate::new(200).set_body_json(serde_json::json!({"snapshots": list})),
            )
            .mount(server)
            .await;
    }

    async fn snapshot_delete(server: &MockServer, id: &str, expect: u64) {
        Mock::given(method("DELETE"))
            .and(path(format!("/v1/snapshots/{id}")))
            .respond_with(ResponseTemplate::new(204))
            .expect(expect)
            .mount(server)
            .await;
    }

    fn the_provider() -> Machine {
        serde_json::from_value(provider_json("running")).unwrap()
    }

    #[test]
    fn a_sandbox_in_no_workspace_is_neither_the_provider_nor_an_orb() {
        let no_org = |mut m: serde_json::Value| -> Machine {
            m["orgId"] = serde_json::json!("");
            serde_json::from_value(m).unwrap()
        };
        let named = machine("u1", PROVIDER_NAME, "running", serde_json::json!({}));
        let ms = vec![
            no_org(provider_json("running")),
            no_org(orb_json("a")),
            no_org(named),
        ];
        assert!(find_provider(&ms, "o1").unwrap().is_none());
        assert_eq!(orbs_of(&ms, "o1").count(), 0);
    }

    #[test]
    fn a_builder_name_holds_the_provider_id() {
        assert_eq!(builder_name("p1"), "amp-orb-builder-p1");
        assert_eq!(builder_name("M_Ab.9"), "amp-orb-builder-m-ab-9");
        let long = builder_name(&"x".repeat(80));
        assert_eq!(long.len(), 63);
        assert_eq!(builder_name(&format!("{}_-", "y".repeat(46))).len(), 62);
        assert!(!builder_name(&format!("{}_-", "y".repeat(46))).ends_with('-'));
    }

    /// The provider answers `amp-orbs status` with dispatch in `service`, `expect` times.
    async fn status_call(server: &MockServer, service: &str, expect: u64) {
        let line = STATUS_LINE.replace(
            r#""service":"active""#,
            &format!(r#""service":"{service}""#),
        );
        Mock::given(method("POST"))
            .and(path("/v1/machines/p1/exec"))
            .and(body_string_contains("amp-orbs status; fi"))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                "stdout": format!("{line}\n"), "stderr": "", "exitCode": 0
            })))
            .expect(expect)
            .mount(server)
            .await;
    }

    #[tokio::test]
    async fn remove_refuses_while_orbs_exist() {
        let server = MockServer::start().await;
        list(
            &server,
            vec![provider_json("running"), orb_json("a"), orb_json("b")],
        )
        .await;
        status_call(&server, "active", 1).await;
        program_call(&server, "start", 0, 0).await;
        program_call(&server, "stop", 0, 0).await;
        provider_delete(&server, 0).await;
        let e = remove(&client(&server), "o1", &the_provider())
            .await
            .unwrap_err();
        assert!(
            e.to_string().contains("Delete their threads in Amp first"),
            "{e}"
        );
        assert!(!e.to_string().contains("stopped"), "{e}");
    }

    #[tokio::test]
    async fn a_removal_with_orbs_left_starts_the_dispatch_a_removal_left_stopped() {
        let server = MockServer::start().await;
        list(&server, vec![provider_json("running"), orb_json("a")]).await;
        // An earlier removal found this orb after its stop, and could not start dispatch again.
        status_call(&server, "inactive", 1).await;
        program_call(&server, "start", 0, 1).await;
        program_call(&server, "stop", 0, 0).await;
        provider_delete(&server, 0).await;
        let e = remove(&client(&server), "o1", &the_provider())
            .await
            .unwrap_err();
        assert!(
            e.to_string().contains("Delete their threads in Amp first"),
            "{e}"
        );
        assert!(!e.to_string().contains("stopped"), "{e}");
    }

    #[tokio::test]
    async fn a_removal_with_orbs_left_says_when_dispatch_does_not_start_again() {
        let server = MockServer::start().await;
        list(&server, vec![provider_json("running"), orb_json("a")]).await;
        status_call(&server, "inactive", 1).await;
        program_call(&server, "start", 1, 1).await;
        let e = remove(&client(&server), "o1", &the_provider())
            .await
            .unwrap_err()
            .to_string();
        assert!(e.contains("Delete their threads in Amp first"), "{e}");
        assert!(e.contains("Amp orbs are stopped on the provider"), "{e}");
        assert!(e.contains("Cannot stop the provider"), "{e}");
        assert!(e.contains("Click Remove Amp orbs again"), "{e}");
    }

    #[tokio::test]
    async fn an_orb_found_after_the_stop_with_no_start_again_says_so() {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/v1/machines"))
            .respond_with(
                ResponseTemplate::new(200)
                    .set_body_json(serde_json::json!({"machines": [provider_json("running")]})),
            )
            .up_to_n_times(1)
            .mount(&server)
            .await;
        list(&server, vec![provider_json("running"), orb_json("a")]).await;
        keys(&server, &[("wkey_1", KEY_NAME)]).await;
        provider_get(&server).await;
        program_call(&server, "stop", 0, 1).await;
        program_call(&server, "start", 1, 1).await;
        revoke(&server, "wkey_1", 0).await;
        provider_delete(&server, 0).await;
        let e = remove(&client(&server), "o1", &the_provider())
            .await
            .unwrap_err()
            .to_string();
        assert!(e.contains("1 orb sandbox is left"), "{e}");
        assert!(e.contains("Amp orbs are stopped on the provider"), "{e}");
        assert!(e.contains("Click Remove Amp orbs again"), "{e}");
    }

    #[tokio::test]
    async fn a_list_that_fails_after_the_stop_starts_dispatch_again() {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/v1/machines"))
            .respond_with(
                ResponseTemplate::new(200)
                    .set_body_json(serde_json::json!({"machines": [provider_json("running")]})),
            )
            .up_to_n_times(1)
            .mount(&server)
            .await;
        Mock::given(method("GET"))
            .and(path("/v1/machines"))
            .respond_with(ResponseTemplate::new(500).set_body_json(serde_json::json!(
                {"error": {"code": "internal", "message": "boom", "retryable": false}})))
            .mount(&server)
            .await;
        keys(&server, &[("wkey_1", KEY_NAME)]).await;
        provider_get(&server).await;
        program_call(&server, "stop", 0, 1).await;
        program_call(&server, "start", 1, 1).await;
        provider_delete(&server, 0).await;
        let e = remove(&client(&server), "o1", &the_provider())
            .await
            .unwrap_err()
            .to_string();
        assert!(e.contains("boom"), "{e}");
        assert!(e.contains("Amp orbs are stopped on the provider"), "{e}");
    }

    #[tokio::test]
    async fn an_orb_that_amp_starts_during_removal_stops_it() {
        let server = MockServer::start().await;
        // No orb at first; Amp starts one before dispatch stops.
        Mock::given(method("GET"))
            .and(path("/v1/machines"))
            .respond_with(
                ResponseTemplate::new(200)
                    .set_body_json(serde_json::json!({"machines": [provider_json("running")]})),
            )
            .up_to_n_times(1)
            .mount(&server)
            .await;
        list(&server, vec![provider_json("running"), orb_json("a")]).await;
        keys(&server, &[("wkey_1", KEY_NAME)]).await;
        provider_get(&server).await;
        snapshots(
            &server,
            vec![snapshot_json("sn_b", "amp-orb-base-1800000000", "o1")],
        )
        .await;
        program_call(&server, "stop", 0, 1).await;
        program_call(&server, "start", 0, 1).await;
        snapshot_delete(&server, "sn_b", 0).await;
        revoke(&server, "wkey_1", 0).await;
        provider_delete(&server, 0).await;
        let e = remove(&client(&server), "o1", &the_provider())
            .await
            .unwrap_err();
        assert!(e.to_string().contains("1 orb sandbox is left"), "{e}");
    }

    #[tokio::test]
    async fn remove_stops_purges_revokes_and_deletes() {
        let server = MockServer::start().await;
        list(
            &server,
            vec![
                provider_json("running"),
                machine(
                    "b1",
                    &builder_name("p1"),
                    "running",
                    serde_json::json!({IMPORT_KEY: "1"}),
                ),
                machine("u1", "dev", "running", serde_json::json!({})),
                // An import of the user's: the import marks it alike, but its name is not ours.
                machine(
                    "u2",
                    "amp-orb-builder",
                    "running",
                    serde_json::json!({IMPORT_KEY: "1"}),
                ),
                // Our name, but the API says it is in no workspace.
                {
                    let mut m = machine(
                        "u3",
                        &builder_name("p1"),
                        "running",
                        serde_json::json!({IMPORT_KEY: "1"}),
                    );
                    m["orgId"] = serde_json::json!("");
                    m
                },
            ],
        )
        .await;
        // A setup in another InstaADE made wkey_repair while the removal stopped the provider.
        let listed = |ids: &[&str]| {
            let keys: Vec<_> = ids
                .iter()
                .map(|id| {
                    let name = if *id == "wkey_ci" { "ci" } else { KEY_NAME };
                    serde_json::json!({"id": id, "name": name, "expiresAt": null})
                })
                .collect();
            ResponseTemplate::new(200).set_body_json(serde_json::json!({"keys": keys}))
        };
        Mock::given(method("GET"))
            .and(path("/v1/orgs/o1/keys"))
            .respond_with(listed(&["wkey_1", "wkey_0", "wkey_ci"]))
            .up_to_n_times(1)
            .with_priority(1)
            .mount(&server)
            .await;
        Mock::given(method("GET"))
            .and(path("/v1/orgs/o1/keys"))
            .respond_with(listed(&["wkey_1", "wkey_0", "wkey_ci", "wkey_repair"]))
            .mount(&server)
            .await;
        provider_get(&server).await;
        snapshots(
            &server,
            vec![
                snapshot_json("sn_b", "amp-orb-base-1800000000", "o1"),
                snapshot_json("sn_p", "amp-orb-snap-repo-1800000001-0a1b2c3d", "o1"),
                snapshot_json("sn_other_org", "amp-orb-base-1800000000", "o2"),
                snapshot_json("sn_mine", "my-own", "o1"),
                // The user's, named alike but not as amp-orbs names its own.
                snapshot_json("sn_backup", "amp-orb-base-my-backup", "o1"),
                snapshot_json("sn_important", "amp-orb-snap-important", "o1"),
                snapshot_json("sn_tagged", "amp-orb-base-1800000000-0a1b2c3d", "o1"),
            ],
        )
        .await;
        program_call(&server, "stop", 0, 1).await;
        program_call(&server, "start", 0, 0).await;
        snapshot_delete(&server, "sn_b", 1).await;
        snapshot_delete(&server, "sn_p", 1).await;
        snapshot_delete(&server, "sn_other_org", 0).await;
        snapshot_delete(&server, "sn_mine", 0).await;
        snapshot_delete(&server, "sn_backup", 0).await;
        snapshot_delete(&server, "sn_important", 0).await;
        snapshot_delete(&server, "sn_tagged", 0).await;
        Mock::given(method("DELETE"))
            .and(path("/v1/machines/b1"))
            .respond_with(deleted("b1", &builder_name("p1")))
            .expect(1)
            .mount(&server)
            .await;
        for id in ["u1", "u2", "u3"] {
            Mock::given(method("DELETE"))
                .and(path(format!("/v1/machines/{id}")))
                .respond_with(denied())
                .expect(0)
                .mount(&server)
                .await;
        }
        // Every key goes, also one the provider no longer knows, and one made meanwhile.
        revoke(&server, "wkey_1", 1).await;
        revoke(&server, "wkey_0", 1).await;
        revoke(&server, "wkey_repair", 1).await;
        revoke(&server, "wkey_ci", 0).await;
        provider_delete(&server, 1).await;
        remove(&client(&server), "o1", &the_provider())
            .await
            .unwrap();
        let order: Vec<String> = server
            .received_requests()
            .await
            .unwrap()
            .iter()
            .filter(|r| r.method.as_str() != "GET")
            .map(|r| format!("{} {}", r.method, r.url.path()))
            .collect();
        let at = |p: &str| order.iter().position(|o| o == p).unwrap();
        assert_eq!(order[0], "POST /v1/machines/p1/exec");
        assert!(at("DELETE /v1/snapshots/sn_b") < at("DELETE /v1/orgs/o1/keys/wkey_1"));
        assert!(at("DELETE /v1/machines/b1") < at("DELETE /v1/orgs/o1/keys/wkey_1"));
        assert_eq!(order.last().unwrap(), "DELETE /v1/machines/p1");
    }

    #[tokio::test]
    async fn a_snapshot_that_stays_keeps_the_keys_and_the_provider() {
        let server = MockServer::start().await;
        list(&server, vec![provider_json("running")]).await;
        keys(&server, &[("wkey_1", KEY_NAME)]).await;
        provider_get(&server).await;
        snapshots(
            &server,
            vec![
                snapshot_json("sn_b", "amp-orb-base-1800000000", "o1"),
                snapshot_json("sn_p", "amp-orb-snap-repo-1800000001", "o1"),
            ],
        )
        .await;
        program_call(&server, "stop", 0, 1).await;
        Mock::given(method("DELETE"))
            .and(path("/v1/snapshots/sn_b"))
            .respond_with(denied())
            .expect(1)
            .mount(&server)
            .await;
        // It deletes the rest.
        snapshot_delete(&server, "sn_p", 1).await;
        revoke(&server, "wkey_1", 0).await;
        provider_delete(&server, 0).await;
        let e = remove(&client(&server), "o1", &the_provider())
            .await
            .unwrap_err();
        assert!(
            e.to_string()
                .contains("Cannot delete amp-orb-base-1800000000"),
            "{e}"
        );
        assert!(e.to_string().contains("Click Remove Amp orbs again"), "{e}");
    }

    #[tokio::test]
    async fn a_second_removal_finishes_after_the_provider_delete_failed() {
        let server = MockServer::start().await;
        list(&server, vec![provider_json("running")]).await;
        // The first removal, which lists the keys twice, revokes the key and deletes the
        // snapshot; the API then lists neither.
        Mock::given(method("GET"))
            .and(path("/v1/orgs/o1/keys"))
            .respond_with(
                ResponseTemplate::new(200).set_body_json(
                    serde_json::json!({"keys": [{"id": "wkey_1", "name": KEY_NAME}]}),
                ),
            )
            .up_to_n_times(2)
            .mount(&server)
            .await;
        keys(&server, &[]).await;
        Mock::given(method("GET"))
            .and(path("/v1/snapshots"))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!(
                {"snapshots": [snapshot_json("sn_b", "amp-orb-base-1800000000", "o1")]})))
            .up_to_n_times(1)
            .mount(&server)
            .await;
        snapshots(&server, vec![]).await;
        provider_get(&server).await;
        program_call(&server, "stop", 0, 2).await;
        snapshot_delete(&server, "sn_b", 1).await;
        revoke(&server, "wkey_1", 1).await;
        Mock::given(method("DELETE"))
            .and(path("/v1/machines/p1"))
            .respond_with(denied())
            .up_to_n_times(1)
            .mount(&server)
            .await;
        provider_delete(&server, 1).await;
        let c = client(&server);
        remove(&c, "o1", &the_provider()).await.unwrap_err();
        remove(&c, "o1", &the_provider()).await.unwrap();
    }

    #[tokio::test]
    async fn a_key_that_stays_keeps_the_provider() {
        let server = MockServer::start().await;
        list(&server, vec![provider_json("running")]).await;
        keys(&server, &[("wkey_1", KEY_NAME)]).await;
        provider_get(&server).await;
        snapshots(&server, vec![]).await;
        program_call(&server, "stop", 0, 1).await;
        Mock::given(method("DELETE"))
            .and(path("/v1/orgs/o1/keys/wkey_1"))
            .respond_with(ResponseTemplate::new(500).set_body_json(serde_json::json!(
                {"error": {"code": "internal", "message": "boom", "retryable": false}})))
            .mount(&server)
            .await;
        provider_delete(&server, 0).await;
        let e = remove(&client(&server), "o1", &the_provider())
            .await
            .unwrap_err();
        assert!(e.to_string().contains("Cannot revoke key wkey_1"), "{e}");
    }

    #[tokio::test]
    async fn a_provider_that_does_not_stop_keeps_everything() {
        let server = MockServer::start().await;
        list(&server, vec![provider_json("running")]).await;
        keys(&server, &[("wkey_1", KEY_NAME)]).await;
        provider_get(&server).await;
        snapshots(
            &server,
            vec![snapshot_json("sn_b", "amp-orb-base-1800000000", "o1")],
        )
        .await;
        program_call(&server, "stop", 1, 1).await;
        snapshot_delete(&server, "sn_b", 0).await;
        revoke(&server, "wkey_1", 0).await;
        provider_delete(&server, 0).await;
        remove(&client(&server), "o1", &the_provider())
            .await
            .unwrap_err();
    }

    #[tokio::test]
    async fn a_member_who_may_not_manage_keys_cannot_remove() {
        let server = MockServer::start().await;
        list(&server, vec![provider_json("running")]).await;
        Mock::given(method("GET"))
            .and(path("/v1/orgs/o1/keys"))
            .respond_with(denied())
            .mount(&server)
            .await;
        program_call(&server, "stop", 0, 0).await;
        provider_delete(&server, 0).await;
        let e = remove(&client(&server), "o1", &the_provider())
            .await
            .unwrap_err();
        assert!(
            e.to_string()
                .contains("owner or admin of this workspace can remove"),
            "{e}"
        );
    }

    #[test]
    fn provider_spec_picks_the_smallest() {
        assert_eq!(provider_spec(&pro()), Some(spec(2, 4096)));
        assert_eq!(orb_spec(&pro()), Some(spec(4, 8192)));
        assert_eq!(
            orb_spec(&[spec(2, 4096), spec(8, 16384)]),
            Some(spec(2, 4096))
        );
        assert_eq!(orb_spec(&[spec(8, 16384)]), Some(spec(8, 16384)));
        assert_eq!(provider_spec(&[]), None);
    }

    #[test]
    fn a_role_comes_from_the_metadata() {
        let m = |v: &str| BTreeMap::from([(ROLE_KEY.to_string(), v.to_string())]);
        assert_eq!(role(&m(ROLE_PROVIDER)), Some(Role::Provider));
        assert_eq!(role(&m(ROLE_ORB)), Some(Role::Orb));
        assert_eq!(role(&m("other")), None);
        assert_eq!(role(&BTreeMap::new()), None);
    }

    #[test]
    fn status_is_read_from_the_last_json_line() {
        let s = parse_status(&format!("npm notice\n{STATUS_LINE}\n")).unwrap();
        assert_eq!(s.key_id.as_deref(), Some("wkey_1"));
        assert_eq!(s.service, "active");
        assert!(parse_status("nothing here").is_none());
        let connected = ProviderStatus {
            signed_in: true,
            token_saved: true,
            ..s
        };
        assert!(connected.connected());
    }

    #[test]
    fn the_key_renews_a_month_before_it_expires() {
        use chrono::TimeZone;
        let now = chrono::Utc.with_ymd_and_hms(2026, 12, 4, 0, 0, 0).unwrap();
        let with = |t: Option<&str>| ProviderStatus {
            key_expires: t.map(str::to_string),
            ..parse_status(STATUS_LINE).unwrap()
        };
        assert!(!renew_due(&with(Some("2027-12-03T00:00:00Z")), now));
        assert!(renew_due(&with(Some("2026-12-20T00:00:00Z")), now));
        assert!(
            renew_due(&with(Some("2026-11-01T00:00:00Z")), now),
            "an expired key too"
        );
        assert!(!renew_due(&with(None), now));
        assert!(!renew_due(&with(Some("soon")), now));
    }

    #[test]
    fn install_script_carries_the_program_whole() {
        let s = install_script("https://api.instabox.sh/", &spec(4, 8192));
        assert!(s.contains(PROGRAM.trim_end()));
        assert!(s.contains("INSTABOX_API_URL=https://api.instabox.sh\n"));
        assert!(s.contains("AMP_ORBS_SIZE=4/8192"));
        for placeholder in [
            "__PROGRAM__",
            "__PROVIDER_UNIT__",
            "__IMAGE_UNIT__",
            "__IMAGE_TIMER__",
            "__API_LINE__",
            "__SIZE__",
            "__INSTABOX_VERSION__",
            "__INSTABOX_INTEGRITY__",
        ] {
            assert!(!s.contains(placeholder), "{placeholder} left in the script");
        }
        assert!(s.contains(&format!("instabox@{}", INSTABOX_CLI.0)));
        assert!(s.contains(INSTABOX_CLI.1));
        for loose in ["@latest", "curl", "| bash", "| sh"] {
            assert!(!s.contains(loose), "the script runs {loose}");
        }
        let odd = install_script("https://x.test/$(rm -rf /)", &spec(4, 8192));
        assert!(!odd.contains("INSTABOX_API_URL"), "an odd URL is left out");
    }

    #[cfg(unix)]
    #[test]
    fn install_script_is_valid_bash() {
        let script = install_script("https://api.instabox.sh", &spec(4, 8192));
        // The second process's script is a heredoc of the first: check both.
        let rest = script
            .split_once("<<'__AMP_ORBS_REST__'\n")
            .and_then(|(_, r)| r.split_once("\n__AMP_ORBS_REST__\n"))
            .map(|(r, _)| r.to_string())
            .unwrap();
        let dir = tempfile::tempdir().unwrap();
        for (name, body) in [("install.sh", script), ("rest.sh", rest)] {
            let f = dir.path().join(name);
            std::fs::write(&f, body).unwrap();
            let out = std::process::Command::new("bash")
                .arg("-n")
                .arg(&f)
                .output()
                .unwrap();
            assert!(
                out.status.success(),
                "{name}: {}",
                String::from_utf8_lossy(&out.stderr)
            );
        }
    }
}

/// The provider program against fake `instabox`, `amp` and `systemctl` commands.
#[cfg(all(test, unix))]
mod script_tests {
    use super::PROGRAM;
    use std::os::unix::fs::PermissionsExt;
    use std::path::{Path, PathBuf};
    use std::process::{Command, Output};

    /// Sandboxes are files in $FAKE/boxes/<name>.json; snapshots are one JSON array.
    const FAKE_INSTABOX: &str = r#"#!/bin/bash
printf '%s\n' "$*" >> "$FAKE/log"
box_by_id() {
  for f in "$FAKE"/boxes/*.json; do
    [ -f "$f" ] || continue
    if [ "$(jq -r .id "$f")" = "$1" ]; then echo "$f"; return 0; fi
  done
  return 1
}
set_state() {
  f=$(box_by_id "$1") || { echo "sandbox not found" >&2; exit 4; }
  jq -c --arg s "$2" '.state = $s' "$f" > "$f.new" && mv "$f.new" "$f"
}
snaps() { jq -c "$@" "$FAKE/snapshots.json" > "$FAKE/snapshots.new" && mv "$FAKE/snapshots.new" "$FAKE/snapshots.json"; }
case "$1" in
  get) f="$FAKE/boxes/$2.json"; [ -f "$f" ] || { echo "sandbox not found" >&2; exit 4; }; cat "$f" ;;
  create)
    # A new box gets --vcpus/--mem-mib, else its snapshot's size, else 4 vCPU / 8 GB.
    shift; name=; snap=; meta='{}'; vcpus=; mem=
    while [ $# -gt 0 ]; do
      case "$1" in
        --name) name=$2; shift ;;
        --snapshot) snap=$2; shift ;;
        --vcpus) vcpus=$2; shift ;;
        --mem-mib) mem=$2; shift ;;
        --meta) meta=$(jq -c --arg k "${2%%=*}" --arg v "${2#*=}" '.[$k] = $v' <<<"$meta"); shift ;;
      esac
      shift
    done
    spec=$(jq -c --arg s "$snap" '(.[] | select(.id == $s) | .defaultSpec) // {vcpus: 4, memMiB: 8192}' "$FAKE/snapshots.json" | head -n 1)
    [ -n "$spec" ] || spec='{"vcpus":4,"memMiB":8192}'
    if [ -n "$vcpus" ]; then spec=$(jq -cn --argjson v "$vcpus" --argjson m "$mem" '{vcpus: $v, memMiB: $m}'); fi
    jq -cn --arg n "$name" --arg s "$snap" --argjson m "$meta" --argjson z "$spec" \
      '{id: ("id-" + $n), name: $n, state: "running", metadata: $m, snapshot: $s} + $z' > "$FAKE/boxes/$name.json"
    cat "$FAKE/boxes/$name.json" ;;
  resize)
    f=$(box_by_id "$2") || exit 4
    [ "${FAKE_RESIZE_EXIT:-0}" = 0 ] || { echo "bad request (400): spec_not_allowed: this size is not one of your plan's" >&2; exit 1; }
    jq -c --argjson v "$4" --argjson m "$6" '.vcpus = $v | .memMiB = $m | .state = "running"' "$f" > "$f.new" && mv "$f.new" "$f" ;;
  resume|start) set_state "$2" running ;;
  suspend) set_state "$2" suspended ;;
  rm) f="$FAKE/boxes/$3.json"; [ -f "$f" ] || f=$(box_by_id "$3") || exit 4; rm -f "$f" ;;
  exec) exit "${FAKE_EXEC_EXIT:-0}" ;;
  snapshot)
    case "$2" in
      ls) cat "$FAKE/snapshots.json" ;;
      save)
        f=$(box_by_id "$3") || exit 4
        if [ "$(jq -r .state "$f")" != running ]; then echo "conflict (409): the sandbox is paused" >&2; exit 1; fi
        [ "${#5}" -le 128 ] || { echo "invalid name: more than 128 characters" >&2; exit 1; }
        if jq -e --arg n "$5" 'any(.[]; .name == $n)' "$FAKE/snapshots.json" >/dev/null; then
          echo "conflict (409): snapshot $5 already exists" >&2; exit 1
        fi
        n=$(( $(cat "$FAKE/seq" 2>/dev/null || echo 0) + 1 )); echo "$n" > "$FAKE/seq"
        snaps --arg n "$5" --arg i "sn-saved-$n" --arg b "$3" --arg t "$(printf '2026-12-04T00:00:%02dZ' "$n")" \
          --argjson z "$(jq -c '{vcpus: (.vcpus // 4), memMiB: (.memMiB // 8192)}' "$f")" \
          '. + [{id: $i, name: $n, status: "ready", createdAt: $t, sizeLocked: true, source: $b, defaultSpec: $z}]'
        jq -c --arg i "sn-saved-$n" '.[] | select(.id == $i)' "$FAKE/snapshots.json" ;;
      rm) snaps --arg i "$4" 'map(select(.id != $i))' ;;
      import)
        # Its builder needs a free name. A finished import leaves no builder.
        shift 2; name=; builder=
        while [ $# -gt 0 ]; do
          case "$1" in
            --name) name=$2; shift ;;
            --builder-name) builder=$2; shift ;;
          esac
          shift
        done
        if [ -f "$FAKE/boxes/$builder.json" ]; then echo "conflict (409): sandbox $builder already exists" >&2; exit 1; fi
        snaps --arg n "$name" '. + [{id: ("sn-" + $n), name: $n, status: "ready", createdAt: "2026-12-04T00:00:00Z", sizeLocked: true}]'
        echo '{"verified":true,"digest":"sha256:feed"}' ;;
    esac ;;
esac
"#;

    const FAKE_AMP: &str = r#"#!/bin/bash
printf 'amp %s\n' "$*" >> "$FAKE/log"
case "$1 $2" in
  "account list") echo '{"accounts":[{"email":"a@b.c","active":true}]}' ;;
  "orb provider")
    case "$3" in
      create)
        [ -n "${FAKE_AMP_NEW_TOKEN:-}" ] || exit 0
        f="$HOME/.local/share/amp/secrets.json"
        mkdir -p "${f%/*}"; [ -f "$f" ] || echo '{}' > "$f"
        # Amp writes its server as a URL: with a trailing slash.
        u=${AMP_URL:-https://ampcode.com/}; case "$u" in */) ;; *) u="$u/" ;; esac
        jq -c --arg k "orb-provider-token@$u" --arg v "$FAKE_AMP_NEW_TOKEN" \
          '.[$k] = $v' "$f" > "$f.new" && mv "$f.new" "$f" ;;
      set-default) ;;
      *) printf 'provider token=%s\n' "$AMP_ORB_PROVIDER_TOKEN" >> "$FAKE/log" ;;
    esac ;;
esac
"#;

    const FAKE_SYSTEMCTL: &str = r#"#!/bin/bash
case "$1" in
  is-active) echo inactive; exit 3 ;;
esac
printf 'systemctl %s\n' "$*" >> "$FAKE/log"
exit "${FAKE_SYSTEMCTL_EXIT:-0}"
"#;

    const FAKE_SUDO: &str = "#!/bin/bash\n[ \"$1\" = -n ] && shift\nexec \"$@\"\n";

    /// Logs the lock it takes. macOS has no `flock`.
    const FAKE_FLOCK: &str = "#!/bin/sh\nprintf 'flock %s\\n' \"$*\" >> \"$FAKE/log\"\n";

    /// `date +%s` says FAKE_EPOCH when it is set, so two pauses can fall in one second.
    const FAKE_DATE: &str = r#"#!/bin/bash
if [ "$1" = +%s ] && [ -n "${FAKE_EPOCH:-}" ]; then echo "$FAKE_EPOCH"; else exec /bin/date "$@"; fi
"#;

    struct Fake {
        dir: tempfile::TempDir,
    }

    impl Fake {
        fn new(snapshots: serde_json::Value) -> Fake {
            let dir = tempfile::tempdir().unwrap();
            let bin = dir.path().join("bin");
            std::fs::create_dir_all(&bin).unwrap();
            std::fs::create_dir_all(dir.path().join("boxes")).unwrap();
            std::fs::create_dir_all(dir.path().join("home")).unwrap();
            for (name, body) in [
                ("instabox", FAKE_INSTABOX),
                ("amp", FAKE_AMP),
                ("systemctl", FAKE_SYSTEMCTL),
                ("sudo", FAKE_SUDO),
                ("flock", FAKE_FLOCK),
                ("date", FAKE_DATE),
                ("amp-orbs", PROGRAM),
            ] {
                let p = bin.join(name);
                std::fs::write(&p, body).unwrap();
                std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o755)).unwrap();
            }
            std::fs::write(dir.path().join("snapshots.json"), snapshots.to_string()).unwrap();
            std::fs::write(dir.path().join("log"), "").unwrap();
            Fake { dir }
        }

        fn path(&self) -> &Path {
            self.dir.path()
        }

        fn box_file(&self, name: &str) -> PathBuf {
            self.path().join("boxes").join(format!("{name}.json"))
        }

        fn put_box(&self, name: &str, state: &str, metadata: serde_json::Value) {
            let b = serde_json::json!({"id": format!("id-{name}"), "name": name, "state": state,
                "metadata": metadata, "vcpus": 4, "memMiB": 8192});
            std::fs::write(self.box_file(name), b.to_string()).unwrap();
        }

        fn state(&self, name: &str) -> Option<String> {
            let s = std::fs::read_to_string(self.box_file(name)).ok()?;
            let v: serde_json::Value = serde_json::from_str(&s).unwrap();
            v["state"].as_str().map(str::to_string)
        }

        fn log(&self) -> Vec<String> {
            std::fs::read_to_string(self.path().join("log"))
                .unwrap()
                .lines()
                .map(str::to_string)
                .collect()
        }

        fn snapshot_list(&self) -> Vec<serde_json::Value> {
            let s = std::fs::read_to_string(self.path().join("snapshots.json")).unwrap();
            serde_json::from_str(&s).unwrap()
        }

        fn snapshots(&self) -> Vec<String> {
            let s = std::fs::read_to_string(self.path().join("snapshots.json")).unwrap();
            let v: Vec<serde_json::Value> = serde_json::from_str(&s).unwrap();
            v.iter()
                .map(|s| s["name"].as_str().unwrap().to_string())
                .collect()
        }

        fn run(&self, args: &[&str], env: &[(&str, &str)]) -> Output {
            let bin = self.path().join("bin");
            let mut cmd = Command::new("bash");
            cmd.arg(bin.join("amp-orbs"))
                .args(args)
                .env_clear()
                .env("PATH", format!("{}:/usr/bin:/bin", bin.display()))
                .env("HOME", self.path().join("home"))
                .env("TMPDIR", self.path())
                .env("FAKE", self.path())
                .env("AMP_ORBS_ENV_FILE", self.path().join("no-env"))
                .env("AMP_ORBS_STATE_DIR", self.path().join("state"))
                .env("AMP_ORBS_POLL", "0");
            for (k, v) in env {
                cmd.env(k, v);
            }
            cmd.output().unwrap()
        }

        fn dispatch(&self, op: &str, env: &[(&str, &str)]) -> Output {
            let mut all = vec![
                ("ORB_OPERATION", op),
                ("ORB_ID", ORB_ID),
                ("ORB_TOKEN", "orb_tok"),
            ];
            all.extend_from_slice(env);
            self.run(&[], &all)
        }
    }

    const ORB_ID: &str = "amp-3f2a9c00-0000-4000-8000-000000000001";
    const NAME: &str = ORB_ID;

    fn orb_meta() -> serde_json::Value {
        serde_json::json!({"instabox-role": "amp-orb", "amp-orb-id": ORB_ID})
    }

    fn snap(name: &str, status: &str, created: &str, locked: bool) -> serde_json::Value {
        serde_json::json!({"id": format!("sn-{name}"), "name": name, "status": status,
            "createdAt": created, "sizeLocked": locked})
    }

    fn ok(out: &Output) {
        assert!(
            out.status.success(),
            "exit {:?}\nstderr: {}",
            out.status.code(),
            String::from_utf8_lossy(&out.stderr)
        );
    }

    fn has_jq() -> bool {
        Command::new("jq").arg("--version").output().is_ok()
    }

    #[test]
    fn spawn_creates_from_the_newest_base() {
        if !has_jq() {
            return;
        }
        let fake = Fake::new(serde_json::json!([
            snap(
                "amp-orb-base-1700000000",
                "ready",
                "2026-11-01T00:00:00Z",
                false
            ),
            snap(
                "amp-orb-base-1800000000",
                "ready",
                "2026-12-01T00:00:00Z",
                false
            ),
            snap(
                "amp-orb-base-1900000000",
                "pending",
                "2026-12-02T00:00:00Z",
                false
            ),
        ]));
        let out = fake.dispatch("spawn", &[("AMP_URL", "https://ampcode.com")]);
        ok(&out);
        let log = fake.log();
        let create = log.iter().find(|l| l.starts_with("create ")).unwrap();
        assert!(create.contains(&format!("--name {NAME}")), "{create}");
        assert!(
            create.contains("--snapshot sn-amp-orb-base-1800000000"),
            "{create}"
        );
        assert!(create.contains("--meta instabox-role=amp-orb"), "{create}");
        assert!(
            create.contains(&format!("--meta amp-orb-id={ORB_ID}")),
            "{create}"
        );
        assert!(create.contains("--auto-suspend 0"), "{create}");
        assert!(create.contains("--vcpus 4 --mem-mib 8192"), "{create}");
        let boot = log.iter().find(|l| l.contains("--background")).unwrap();
        assert!(boot.contains("--env ORB_TOKEN=orb_tok"), "{boot}");
        assert!(boot.contains("--env AMP_URL=https://ampcode.com"), "{boot}");
        assert!(boot.contains("amp orb bootstrap"), "{boot}");
    }

    #[test]
    fn spawn_takes_no_snapshot_of_the_users_for_the_image() {
        if !has_jq() {
            return;
        }
        let fake = Fake::new(serde_json::json!([
            snap(
                "amp-orb-base-1800000000",
                "ready",
                "2026-12-01T00:00:00Z",
                false
            ),
            // Newer, and named alike, but with a tag: amp-orbs gives no base snapshot one.
            snap(
                "amp-orb-base-1900000000-0a1b2c3d",
                "ready",
                "2026-12-02T00:00:00Z",
                false
            ),
        ]));
        ok(&fake.dispatch("spawn", &[("AMP_URL", "https://ampcode.com")]));
        let log = fake.log();
        let create = log.iter().find(|l| l.starts_with("create ")).unwrap();
        assert!(
            create.contains("--snapshot sn-amp-orb-base-1800000000"),
            "{create}"
        );
    }

    #[test]
    fn spawn_uses_the_project_snapshot_at_its_size() {
        if !has_jq() {
            return;
        }
        let fake = Fake::new(serde_json::json!([
            snap(
                "amp-orb-base-1800000000",
                "ready",
                "2026-12-01T00:00:00Z",
                false
            ),
            snap(
                "amp-orb-snap-p1-1800000001",
                "ready",
                "2026-12-01T00:00:01Z",
                true
            ),
            snap(
                "amp-orb-snap-p10-1800000002",
                "ready",
                "2026-12-01T00:00:02Z",
                true
            ),
        ]));
        ok(&fake.dispatch("spawn", &[("ORB_SNAPSHOT_ID", "p1")]));
        let log = fake.log();
        let create = log.iter().find(|l| l.starts_with("create ")).unwrap();
        assert!(
            create.contains("--snapshot sn-amp-orb-snap-p1-1800000001"),
            "{create}"
        );
        assert!(
            !create.contains("--vcpus"),
            "a size-locked snapshot keeps its size: {create}"
        );
        assert!(
            !log.iter().any(|l| l.starts_with("resize ")),
            "without an orb type, nothing resizes: {log:?}"
        );
    }

    #[test]
    fn spawn_resumes_a_suspended_orb() {
        if !has_jq() {
            return;
        }
        let fake = Fake::new(serde_json::json!([]));
        fake.put_box(NAME, "suspended", orb_meta());
        ok(&fake.dispatch("spawn", &[]));
        let log = fake.log();
        assert!(
            log.iter()
                .any(|l| l == &format!("resume id-{NAME} --no-vault")),
            "{log:?}"
        );
        assert!(!log.iter().any(|l| l.starts_with("create ")), "{log:?}");
        assert_eq!(fake.state(NAME).as_deref(), Some("running"));
    }

    fn locked_base() -> serde_json::Value {
        serde_json::json!([snap(
            "amp-orb-base-1800000000",
            "ready",
            "2026-12-01T00:00:00Z",
            true
        )])
    }

    fn size_of(fake: &Fake, name: &str) -> (u64, u64) {
        let b: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(fake.box_file(name)).unwrap()).unwrap();
        (b["vcpus"].as_u64().unwrap(), b["memMiB"].as_u64().unwrap())
    }

    fn index_of(log: &[String], start: &str) -> usize {
        log.iter()
            .position(|l| l.starts_with(start))
            .unwrap_or_else(|| panic!("no {start:?} in {log:?}"))
    }

    #[test]
    fn spawn_gives_a_new_orb_the_size_of_its_orb_type() {
        if !has_jq() {
            return;
        }
        let fake = Fake::new(locked_base());
        ok(&fake.dispatch("spawn", &[("ORB_TYPE", "large")]));
        let log = fake.log();
        let create = &log[index_of(&log, "create ")];
        assert!(
            !create.contains("--vcpus"),
            "a size-locked base takes no size: {create}"
        );
        assert!(
            log.contains(&format!(
                "resize id-{NAME} --vcpus 8 --mem-mib 16384 --restart"
            )),
            "{log:?}"
        );
        assert!(
            index_of(&log, "resize ") < index_of(&log, &format!("exec id-{NAME} --background")),
            "Amp starts after the resize, which restarts the orb: {log:?}"
        );
        assert_eq!(size_of(&fake, NAME), (8, 16384));
    }

    #[test]
    fn an_unlocked_snapshot_creates_the_orb_at_the_size_of_its_type() {
        if !has_jq() {
            return;
        }
        let fake = Fake::new(serde_json::json!([snap(
            "amp-orb-base-1800000000",
            "ready",
            "2026-12-01T00:00:00Z",
            false
        )]));
        ok(&fake.dispatch("spawn", &[("ORB_TYPE", "a1.small")]));
        let log = fake.log();
        let create = &log[index_of(&log, "create ")];
        assert!(create.contains("--vcpus 2 --mem-mib 4096"), "{create}");
        assert!(!log.iter().any(|l| l.starts_with("resize ")), "{log:?}");
    }

    #[test]
    fn orb_type_names_map_to_instabox_sizes() {
        if !has_jq() {
            return;
        }
        for (orb_type, size) in [
            ("small", (2, 4096)),
            ("A1.Medium", (4, 8192)),
            ("large", (8, 16384)),
            ("xlarge", (16, 32768)),
            ("a1.xxlarge", (16, 32768)),
            ("32x64", (32, 65536)),
        ] {
            let fake = Fake::new(locked_base());
            ok(&fake.dispatch("spawn", &[("ORB_TYPE", orb_type)]));
            assert_eq!(size_of(&fake, NAME), size, "{orb_type}");
        }
    }

    #[test]
    fn an_orb_type_instabox_does_not_know_fails_before_any_sandbox() {
        if !has_jq() {
            return;
        }
        for orb_type in ["gpu", "tiny", "08x16", "4x", "x8", "4x8x2"] {
            let fake = Fake::new(locked_base());
            let out = fake.dispatch("spawn", &[("ORB_TYPE", orb_type)]);
            assert!(!out.status.success(), "{orb_type}");
            let err = String::from_utf8_lossy(&out.stderr);
            assert!(
                err.contains(&format!("does not know orb type {orb_type}")),
                "{err}"
            );
            assert!(err.contains("32x64"), "the message names the sizes: {err}");
            assert!(
                !fake.log().iter().any(|l| l.starts_with("create ")),
                "{orb_type}"
            );
        }
    }

    #[test]
    fn a_new_orb_that_cannot_take_its_size_is_deleted() {
        if !has_jq() {
            return;
        }
        let fake = Fake::new(locked_base());
        let out = fake.dispatch(
            "spawn",
            &[("ORB_TYPE", "xxlarge"), ("FAKE_RESIZE_EXIT", "1")],
        );
        assert!(!out.status.success());
        let err = String::from_utf8_lossy(&out.stderr);
        assert!(err.contains("orb type xxlarge"), "{err}");
        assert!(err.contains("spec_not_allowed"), "{err}");
        assert_eq!(fake.state(NAME), None, "the new orb is deleted");
        assert!(
            !fake.log().iter().any(|l| l.contains("--background")),
            "Amp does not start"
        );
    }

    #[test]
    fn spawn_resizes_a_paused_orb_whose_type_changed() {
        if !has_jq() {
            return;
        }
        let fake = Fake::new(serde_json::json!([]));
        fake.put_box(NAME, "suspended", orb_meta());
        ok(&fake.dispatch("spawn", &[("ORB_TYPE", "large")]));
        let log = fake.log();
        assert!(
            index_of(&log, "resume ") < index_of(&log, "resize "),
            "{log:?}"
        );
        assert_eq!(size_of(&fake, NAME), (8, 16384));
        assert_eq!(fake.state(NAME).as_deref(), Some("running"));
    }

    #[test]
    fn an_orb_that_already_has_its_size_is_not_resized() {
        if !has_jq() {
            return;
        }
        let fake = Fake::new(serde_json::json!([]));
        fake.put_box(NAME, "suspended", orb_meta());
        ok(&fake.dispatch("spawn", &[("ORB_TYPE", "medium")]));
        assert!(!fake.log().iter().any(|l| l.starts_with("resize ")));
    }

    #[test]
    fn an_existing_orb_that_cannot_take_its_size_is_kept() {
        if !has_jq() {
            return;
        }
        let fake = Fake::new(serde_json::json!([]));
        fake.put_box(NAME, "suspended", orb_meta());
        let out = fake.dispatch("spawn", &[("ORB_TYPE", "large"), ("FAKE_RESIZE_EXIT", "1")]);
        assert!(!out.status.success());
        assert!(fake.state(NAME).is_some(), "its files stay");
    }

    #[test]
    fn spawn_refuses_a_foreign_box() {
        if !has_jq() {
            return;
        }
        let fake = Fake::new(serde_json::json!([]));
        fake.put_box(NAME, "running", serde_json::json!({}));
        let out = fake.dispatch("spawn", &[]);
        assert!(!out.status.success());
        assert!(String::from_utf8_lossy(&out.stderr).contains("is not this orb"));
        let log = fake.log();
        assert!(
            !log.iter().any(|l| l.starts_with("rm ")
                || l.starts_with("create ")
                || l.starts_with("exec ")),
            "{log:?}"
        );
    }

    #[test]
    fn spawn_without_an_image_says_so() {
        if !has_jq() {
            return;
        }
        let fake = Fake::new(serde_json::json!([]));
        let out = fake.dispatch("spawn", &[]);
        assert!(!out.status.success());
        assert!(String::from_utf8_lossy(&out.stderr).contains("No orb image yet"));
    }

    #[test]
    fn pause_saves_then_suspends() {
        if !has_jq() {
            return;
        }
        let fake = Fake::new(serde_json::json!([
            snap(
                "amp-orb-snap-p1-1700000000",
                "ready",
                "2026-11-01T00:00:00Z",
                true
            ),
            snap(
                "amp-orb-snap-p2-1700000000",
                "ready",
                "2026-11-01T00:00:00Z",
                true
            ),
        ]));
        fake.put_box(NAME, "running", orb_meta());
        ok(&fake.dispatch("pause", &[("ORB_SNAPSHOT_ID", "p1")]));
        let log = fake.log();
        let save = log
            .iter()
            .position(|l| l.starts_with("snapshot save"))
            .unwrap();
        let suspend = log.iter().position(|l| l.starts_with("suspend ")).unwrap();
        assert!(save < suspend, "{log:?}");
        assert_eq!(fake.state(NAME).as_deref(), Some("suspended"));
        let snaps = fake.snapshots();
        assert!(
            !snaps.contains(&"amp-orb-snap-p1-1700000000".to_string()),
            "{snaps:?}"
        );
        assert!(
            snaps.contains(&"amp-orb-snap-p2-1700000000".to_string()),
            "{snaps:?}"
        );
        assert_eq!(
            snaps
                .iter()
                .filter(|s| s.starts_with("amp-orb-snap-p1-"))
                .count(),
            1
        );
    }

    #[test]
    fn pause_resumes_a_suspended_orb_to_save() {
        if !has_jq() {
            return;
        }
        let fake = Fake::new(serde_json::json!([]));
        fake.put_box(NAME, "suspended", orb_meta());
        ok(&fake.dispatch("pause", &[("ORB_SNAPSHOT_ID", "proj/with space")]));
        let log = fake.log();
        let resume = log.iter().position(|l| l.starts_with("resume ")).unwrap();
        let save = log
            .iter()
            .position(|l| l.starts_with("snapshot save"))
            .unwrap();
        let suspend = log.iter().position(|l| l.starts_with("suspend ")).unwrap();
        assert!(resume < save && save < suspend, "{log:?}");
        assert_eq!(fake.state(NAME).as_deref(), Some("suspended"));
        let saved = fake.snapshots();
        assert!(
            saved[0].starts_with("amp-orb-snap-proj-with-space-"),
            "an odd project ID gets a clean name with a hash: {saved:?}"
        );
    }

    #[test]
    fn two_orbs_of_a_project_that_pause_in_the_same_second_save_two_snapshots() {
        if !has_jq() {
            return;
        }
        const OTHER_ID: &str = "amp-81d07e00-0000-4000-8000-000000000002";
        let other = OTHER_ID.to_lowercase();
        let fake = Fake::new(serde_json::json!([]));
        fake.put_box(NAME, "running", orb_meta());
        fake.put_box(
            &other,
            "running",
            serde_json::json!({"instabox-role": "amp-orb", "amp-orb-id": OTHER_ID}),
        );
        for id in [ORB_ID, OTHER_ID] {
            ok(&fake.run(
                &[],
                &[
                    ("ORB_OPERATION", "pause"),
                    ("ORB_ID", id),
                    ("ORB_TOKEN", "orb_tok"),
                    ("ORB_SNAPSHOT_ID", "p1"),
                    ("FAKE_EPOCH", "1800000000"),
                ],
            ));
        }
        let saves: Vec<String> = fake
            .log()
            .into_iter()
            .filter(|l| l.starts_with("snapshot save"))
            .collect();
        assert_eq!(saves.len(), 2, "{saves:?}");
        let name = |l: &str| l.split_whitespace().nth(4).unwrap().to_string();
        assert_ne!(
            name(&saves[0]),
            name(&saves[1]),
            "each pause has its own name"
        );
        // The second orb's state is in the newest snapshot, which the next orb starts from;
        // the first one's, now older, went.
        let p1: Vec<_> = fake
            .snapshot_list()
            .into_iter()
            .filter(|s| {
                s["name"]
                    .as_str()
                    .unwrap()
                    .starts_with("amp-orb-snap-p1-1800000000-")
            })
            .collect();
        assert_eq!(p1.len(), 1, "{p1:?}");
        assert_eq!(p1[0]["source"], format!("id-{other}"));
        assert_eq!(fake.state(NAME).as_deref(), Some("suspended"));
        assert_eq!(fake.state(&other).as_deref(), Some("suspended"));
    }

    #[test]
    fn a_long_project_id_still_fits_a_snapshot_name() {
        if !has_jq() {
            return;
        }
        let fake = Fake::new(serde_json::json!([]));
        fake.put_box(NAME, "running", orb_meta());
        let long = "p".repeat(300);
        ok(&fake.dispatch("pause", &[("ORB_SNAPSHOT_ID", &long)]));
        let saved = fake.snapshots();
        assert_eq!(saved.len(), 1);
        assert!(saved[0].len() <= 128, "{}", saved[0].len());
    }

    #[test]
    fn pause_without_a_snapshot_only_suspends() {
        if !has_jq() {
            return;
        }
        let fake = Fake::new(serde_json::json!([]));
        fake.put_box(NAME, "running", orb_meta());
        ok(&fake.dispatch("pause", &[]));
        assert!(!fake.log().iter().any(|l| l.starts_with("snapshot save")));
        assert_eq!(fake.state(NAME).as_deref(), Some("suspended"));
    }

    #[test]
    fn delete_removes_the_orb() {
        if !has_jq() {
            return;
        }
        let fake = Fake::new(serde_json::json!([]));
        fake.put_box(NAME, "suspended", orb_meta());
        ok(&fake.dispatch("delete", &[]));
        assert!(fake.state(NAME).is_none());
        // A second delete finds nothing and is fine.
        ok(&fake.dispatch("delete", &[]));
    }

    #[test]
    fn status_reports_a_missing_token() {
        if !has_jq() {
            return;
        }
        let fake = Fake::new(serde_json::json!([]));
        let out = fake.run(&["status"], &[]);
        ok(&out);
        let s = super::parse_status(&String::from_utf8_lossy(&out.stdout)).unwrap();
        assert!(s.signed_in);
        assert!(!s.token_saved);
        assert_eq!(s.service, "inactive");
        assert_eq!(s.image.status, "none");
        assert!(!s.connected());
    }

    #[test]
    fn status_sees_a_saved_token() {
        if !has_jq() {
            return;
        }
        let fake = Fake::new(serde_json::json!([]));
        std::fs::create_dir_all(fake.path().join("state")).unwrap();
        std::fs::write(fake.path().join("state/provider-token"), "aop_live_x\n").unwrap();
        let out = fake.run(&["status"], &[("AMP_ORBS_KEY_ID", "wkey_1")]);
        ok(&out);
        let s = super::parse_status(&String::from_utf8_lossy(&out.stdout)).unwrap();
        assert!(s.token_saved);
        assert_eq!(s.key_id.as_deref(), Some("wkey_1"));
    }

    /// A sandbox where Amp's CLI already saved `secrets` (key, token) pairs.
    fn secrets_fake(secrets: &[(&str, &str)]) -> Fake {
        let fake = Fake::new(serde_json::json!([]));
        let amp = fake.path().join("home/.local/share/amp");
        std::fs::create_dir_all(&amp).unwrap();
        let map: serde_json::Map<String, serde_json::Value> = secrets
            .iter()
            .map(|(k, v)| (k.to_string(), serde_json::json!(v)))
            .collect();
        std::fs::write(
            amp.join("secrets.json"),
            serde_json::Value::Object(map).to_string(),
        )
        .unwrap();
        fake
    }

    fn saved_token(fake: &Fake) -> Option<String> {
        std::fs::read_to_string(fake.path().join("state/provider-token"))
            .ok()
            .map(|t| t.trim().to_string())
    }

    #[test]
    fn connect_keeps_the_token_amp_makes_for_instabox() {
        if !has_jq() {
            return;
        }
        // A token of another Amp server comes first; it is not instabox's.
        let fake = secrets_fake(&[("orb-provider-token@https://other.example/", "aop_other")]);
        let out = fake.run(&["connect"], &[("FAKE_AMP_NEW_TOKEN", "aop_instabox")]);
        ok(&out);
        assert!(
            fake.log()
                .contains(&"amp orb provider create instabox".to_string())
        );
        assert_eq!(saved_token(&fake).as_deref(), Some("aop_instabox"));
        let mode = std::fs::metadata(fake.path().join("state/provider-token"))
            .unwrap()
            .permissions()
            .mode();
        assert_eq!(mode & 0o077, 0, "the token file is the user's alone");

        let out = fake.run(&["serve"], &[]);
        ok(&out);
        assert!(
            fake.log()
                .contains(&"provider token=aop_instabox".to_string())
        );
    }

    #[test]
    fn connect_takes_no_token_that_amp_did_not_make_now() {
        if !has_jq() {
            return;
        }
        // Amp's CLI has a token for this server, from another provider; create saves none.
        let fake = secrets_fake(&[("orb-provider-token@https://ampcode.com/", "aop_old")]);
        let out = fake.run(&["connect"], &[]);
        assert!(!out.status.success());
        let err = String::from_utf8_lossy(&out.stderr);
        assert!(err.contains("Amp saved no new token for instabox"), "{err}");
        assert_eq!(saved_token(&fake), None);
    }

    #[test]
    fn connect_reads_the_token_of_the_amp_server_in_use() {
        if !has_jq() {
            return;
        }
        let fake = secrets_fake(&[("orb-provider-token@https://ampcode.com/", "aop_prod")]);
        let out = fake.run(
            &["connect"],
            &[
                ("AMP_URL", "https://staging.example"),
                ("FAKE_AMP_NEW_TOKEN", "aop_staging"),
            ],
        );
        ok(&out);
        assert_eq!(saved_token(&fake).as_deref(), Some("aop_staging"));
    }

    fn image_state(fake: &Fake) -> serde_json::Value {
        let s = std::fs::read_to_string(fake.path().join("state/image.json")).unwrap();
        serde_json::from_str(&s).unwrap()
    }

    #[test]
    fn an_image_build_deletes_only_its_own_builder() {
        if !has_jq() {
            return;
        }
        let fake = Fake::new(serde_json::json!([]));
        let import = serde_json::json!({"instabox-import": "1"});
        // Left by a stopped import of ours, and an import of the user's.
        fake.put_box("amp-orb-builder-p1", "stopped", import.clone());
        fake.put_box("amp-orb-builder", "running", import);
        // The name reaches the program as InstaADE installs it: in the env file.
        let env = fake.path().join("env");
        std::fs::write(&env, "AMP_ORBS_BUILDER=amp-orb-builder-p1\n").unwrap();
        ok(&fake.run(
            &["image", "build"],
            &[("AMP_ORBS_ENV_FILE", env.to_str().unwrap())],
        ));
        assert!(fake.state("amp-orb-builder-p1").is_none());
        assert_eq!(fake.state("amp-orb-builder").as_deref(), Some("running"));
        let log = fake.log();
        assert!(
            log.contains(&"rm --yes amp-orb-builder-p1".to_string()),
            "{log:?}"
        );
        assert!(
            log.iter().all(|l| l != "rm --yes amp-orb-builder"),
            "{log:?}"
        );
        assert!(
            log.iter().any(|l| l.starts_with("snapshot import ")
                && l.ends_with("--builder-name amp-orb-builder-p1 --json")),
            "{log:?}"
        );
        assert_eq!(image_state(&fake)["status"], "ready");
        assert!(fake.snapshots()[0].starts_with("amp-orb-base-"));
    }

    #[test]
    fn an_image_build_deletes_the_older_images_and_no_snapshot_of_the_users() {
        if !has_jq() {
            return;
        }
        let fake = Fake::new(serde_json::json!([
            snap(
                "amp-orb-base-1700000000",
                "ready",
                "2026-11-01T00:00:00Z",
                false
            ),
            // The user's, named alike but not as amp-orbs names an image.
            snap(
                "amp-orb-base-1700000001-0a1b2c3d",
                "ready",
                "2026-11-01T00:00:01Z",
                false
            ),
            snap(
                "amp-orb-base-my-backup",
                "ready",
                "2026-11-01T00:00:02Z",
                false
            ),
        ]));
        let env = fake.path().join("env");
        std::fs::write(&env, "AMP_ORBS_BUILDER=amp-orb-builder-p1\n").unwrap();
        ok(&fake.run(
            &["image", "build"],
            &[("AMP_ORBS_ENV_FILE", env.to_str().unwrap())],
        ));
        let names = fake.snapshots();
        assert!(
            !names.contains(&"amp-orb-base-1700000000".to_string()),
            "{names:?}"
        );
        assert!(
            names.contains(&"amp-orb-base-1700000001-0a1b2c3d".to_string()),
            "{names:?}"
        );
        assert!(
            names.contains(&"amp-orb-base-my-backup".to_string()),
            "{names:?}"
        );
        assert_eq!(names.len(), 3, "{names:?}");
    }

    #[test]
    fn an_image_build_keeps_a_sandbox_of_its_builder_name_that_no_import_made() {
        if !has_jq() {
            return;
        }
        let fake = Fake::new(serde_json::json!([]));
        fake.put_box("amp-orb-builder-p1", "running", serde_json::json!({}));
        let out = fake.run(
            &["image", "build"],
            &[("AMP_ORBS_BUILDER", "amp-orb-builder-p1")],
        );
        assert!(!out.status.success());
        assert_eq!(fake.state("amp-orb-builder-p1").as_deref(), Some("running"));
        assert!(fake.log().iter().all(|l| !l.starts_with("rm ")));
        let state = image_state(&fake);
        assert_eq!(state["status"], "failed");
        assert!(
            state["error"].as_str().unwrap().contains("already exists"),
            "{state}"
        );
    }

    #[test]
    fn an_image_build_without_a_builder_name_asks_for_repair() {
        if !has_jq() {
            return;
        }
        let fake = Fake::new(serde_json::json!([]));
        fake.put_box(
            "amp-orb-builder",
            "running",
            serde_json::json!({"instabox-import": "1"}),
        );
        let out = fake.run(&["image", "build"], &[]);
        assert!(!out.status.success());
        let stderr = String::from_utf8_lossy(&out.stderr);
        assert!(stderr.contains("Click Repair"), "{stderr}");
        assert_eq!(fake.log(), Vec::<String>::new());
        assert_eq!(fake.state("amp-orb-builder").as_deref(), Some("running"));
        let state = image_state(&fake);
        assert_eq!(state["status"], "failed");
        assert!(
            state["error"].as_str().unwrap().contains("Repair"),
            "{state}"
        );
    }

    #[test]
    fn stop_turns_dispatch_and_image_builds_off() {
        let fake = Fake::new(serde_json::json!([]));
        ok(&fake.run(&["stop"], &[]));
        // Under the install lock, and marked first: no install starts dispatch again.
        assert_eq!(
            fake.log(),
            vec![
                "flock -w 30 9",
                "systemctl disable --now amp-orb-provider amp-orb-image.timer",
                "systemctl stop amp-orb-image",
            ]
        );
        let mark = std::fs::read_to_string(fake.path().join("state/removing")).unwrap();
        assert!(mark.trim().parse::<u64>().is_ok(), "{mark}");
        let out = fake.run(&["stop"], &[("FAKE_SYSTEMCTL_EXIT", "1")]);
        assert!(!out.status.success());
    }

    #[test]
    fn start_turns_dispatch_back_on() {
        let fake = Fake::new(serde_json::json!([]));
        ok(&fake.run(&["stop"], &[]));
        ok(&fake.run(&["start"], &[]));
        assert_eq!(
            fake.log().last().unwrap(),
            "systemctl enable --now amp-orb-provider amp-orb-image.timer"
        );
        assert!(!fake.path().join("state/removing").exists());
    }
}

/// The install script against a fake `sudo` and `npm`: what reaches the key and what installs.
#[cfg(all(test, unix))]
mod install_tests {
    use super::{KEPT_NEWER, MachineSpec, install_script_with};
    use base64::Engine;
    use std::os::unix::fs::PermissionsExt;
    use std::process::{Command, Output};

    /// Logs each call; keeps what `sh` reads as root and the env file it installs.
    const FAKE_SUDO: &str = r#"#!/bin/bash
[ "$1" = -n ] && shift
printf 'sudo %s\n' "$*" >> "$FAKE/log"
case "$1" in
  sh) cat > "$FAKE/root-stdin" ;;
  install) [ "${!#}" = /etc/amp-orbs/env ] && cp "${@: -2:1}" "$FAKE/env-file" ;;
esac
exit 0
"#;

    /// Logs each call with the key it sees, in its environment and in its parent's.
    const FAKE_NPM: &str = r#"#!/bin/bash
seen=${AMP_ORBS_KEY-none}
if [ -r "/proc/$PPID/environ" ] && tr '\0' '\n' < "/proc/$PPID/environ" | grep -q '^AMP_ORBS_KEY='; then
  seen=in-parent
fi
printf 'npm %s key=%s\n' "$*" "$seen" >> "$FAKE/log"
case "$1" in
  pack) v=${!#}; printf '%s' "$FAKE_TARBALL" > "instabox-${v#instabox@}.tgz" ;;
  prefix) echo "$FAKE/npm" ;;
  root) echo "$FAKE/npm/lib" ;;
  install)
    mkdir -p "$FAKE/npm/lib/instabox/cli"
    printf '#!/bin/sh\n' > "$FAKE/npm/lib/instabox/cli/instabox-linux-amd64"
    chmod +x "$FAKE/npm/lib/instabox/cli/instabox-linux-amd64" ;;
esac
"#;

    /// Logs the lock it takes. macOS has no `flock`.
    const FAKE_FLOCK: &str = "#!/bin/sh\nprintf 'flock %s\\n' \"$*\" >> \"$FAKE/log\"\n";

    fn has_node() -> bool {
        Command::new("node").arg("--version").output().is_ok()
    }

    fn hash(data: &[u8]) -> String {
        let d = ring::digest::digest(&ring::digest::SHA512, data);
        format!(
            "sha512-{}",
            base64::engine::general_purpose::STANDARD.encode(d.as_ref())
        )
    }

    /// Runs the install with a tarball of `tarball` from npm, which InstaADE knows by `known`.
    fn install(tarball: &str, known: &str) -> (tempfile::TempDir, Output, Vec<String>) {
        install_over(tarball, known, None)
    }

    /// `install` on a provider whose installed key has the rank `used`.
    fn install_over(
        tarball: &str,
        known: &str,
        used: Option<&str>,
    ) -> (tempfile::TempDir, Output, Vec<String>) {
        install_while(tarball, known, used, None)
    }

    /// `install_over` on a provider that a removal marked `removing` seconds ago.
    fn install_while(
        tarball: &str,
        known: &str,
        used: Option<&str>,
        removing: Option<u64>,
    ) -> (tempfile::TempDir, Output, Vec<String>) {
        let dir = tempfile::tempdir().unwrap();
        let fake = dir.path();
        let bin = fake.join("bin");
        let amp = fake.join("home/.amp/bin");
        std::fs::create_dir_all(&bin).unwrap();
        std::fs::create_dir_all(&amp).unwrap();
        for (path, body) in [
            (bin.join("sudo"), FAKE_SUDO),
            (bin.join("npm"), FAKE_NPM),
            (bin.join("flock"), FAKE_FLOCK),
            (amp.join("amp"), "#!/bin/sh\n"),
        ] {
            std::fs::write(&path, body).unwrap();
            std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
        }
        std::fs::write(fake.join("log"), "").unwrap();
        std::fs::create_dir_all(fake.join("state")).unwrap();
        if let Some(ago) = removing {
            let now = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_secs();
            std::fs::write(fake.join("state/removing"), format!("{}\n", now - ago)).unwrap();
        }
        if let Some(used) = used {
            let env = format!("AMP_ORBS_KEY_ID=wkey_0\nAMP_ORBS_KEY_RANK={used}\n");
            std::fs::write(fake.join("installed-env"), env).unwrap();
        }
        let orb = MachineSpec {
            vcpus: 4,
            mem_mib: 8192,
            gpu: None,
        };
        let script = fake.join("install.sh");
        let body = install_script_with("https://api.instabox.sh", &orb, ("9.9.9", known));
        std::fs::write(&script, body).unwrap();
        let out = Command::new("bash")
            .arg(&script)
            .env_clear()
            .env(
                "PATH",
                format!("{}:{}", bin.display(), std::env::var("PATH").unwrap()),
            )
            .env("HOME", fake.join("home"))
            .env("TMPDIR", fake)
            .env("FAKE", fake)
            .env("FAKE_TARBALL", tarball)
            .env("AMP_ORBS_KEY", "ibk_secret")
            .env("AMP_ORBS_KEY_ID", "wkey_1")
            .env("AMP_ORBS_BUILDER", "amp-orb-builder-p1")
            .env("AMP_ORBS_KEY_RANK", RANK)
            .env("AMP_ORBS_STATE_DIR", fake.join("state"))
            .env("AMP_ORBS_ENV_FILE", fake.join("installed-env"))
            .output()
            .unwrap();
        let log = std::fs::read_to_string(fake.join("log"))
            .unwrap()
            .lines()
            .map(str::to_string)
            .collect();
        (dir, out, log)
    }

    #[test]
    fn the_installers_never_see_the_key() {
        if !has_node() {
            return;
        }
        let (dir, out, log) = install("tarball", &hash(b"tarball"));
        let stderr = String::from_utf8_lossy(&out.stderr);
        let npm: Vec<_> = log.iter().filter(|l| l.starts_with("npm ")).collect();
        assert!(
            npm.iter().any(|l| l.starts_with("npm install -g")),
            "{log:?}\n{stderr}"
        );
        for l in &npm {
            assert!(l.ends_with("key=none"), "npm saw the key: {l}");
        }
        // The key went to the file only root reads, and nowhere else.
        let root = std::fs::read_to_string(dir.path().join("root-stdin")).unwrap();
        assert_eq!(root, "INSTABOX_API_KEY=ibk_secret\n");
        let env = std::fs::read_to_string(dir.path().join("env-file")).unwrap();
        assert!(!env.contains("ibk_secret"), "{env}");
        assert!(env.contains("AMP_ORBS_KEY_ID=wkey_1"), "{env}");
        assert!(
            env.contains("AMP_ORBS_BUILDER=amp-orb-builder-p1\n"),
            "{env}"
        );
        assert!(
            env.contains(&format!("AMP_ORBS_KEY_RANK={RANK}\n")),
            "{env}"
        );
        assert!(log.iter().all(|l| !l.contains("ibk_secret")), "{log:?}");
        assert!(log.contains(&"sudo mv -f /etc/amp-orbs/key.new /etc/amp-orbs/key".to_string()));
        // One install at a time, from before the key is written.
        let lock = log.iter().position(|l| l == "flock -w 480 9").unwrap();
        let key = log
            .iter()
            .position(|l| l == "sudo sh -c umask 077 && cat > /etc/amp-orbs/key.new");
        assert!(lock < key.unwrap(), "{log:?}");
    }

    /// The rank of the key the tests install: expiry 2027-12-04T20:33:54.138Z, id wkey_1.
    const RANK: &str = "001827952434138-wkey_1";

    #[test]
    fn an_install_with_an_older_key_than_the_provider_has_changes_nothing() {
        let (dir, out, log) =
            install_over("tarball", &hash(b"tarball"), Some("001827952434139-wkey_0"));
        let stderr = String::from_utf8_lossy(&out.stderr);
        assert!(out.status.success(), "{stderr}");
        assert!(stderr.contains("The provider has a newer key"), "{stderr}");
        // Said on stdout before the status, which the fake provider cannot give: the setup
        // revokes its key from this line alone.
        let stdout = String::from_utf8_lossy(&out.stdout);
        assert!(stdout.lines().any(|l| l == KEPT_NEWER), "{stdout:?}");
        assert!(!dir.path().join("root-stdin").exists(), "no key is written");
        assert!(!log.iter().any(|l| l.contains("key.new")), "{log:?}");
        assert!(!log.iter().any(|l| l.starts_with("npm ")), "{log:?}");
        assert!(!dir.path().join("env-file").exists());
    }

    #[test]
    fn an_install_on_a_provider_being_removed_changes_nothing() {
        let (dir, out, log) = install_while("tarball", &hash(b"tarball"), None, Some(60));
        assert!(!out.status.success());
        let stderr = String::from_utf8_lossy(&out.stderr);
        assert!(stderr.contains("being removed"), "{stderr}");
        assert!(!dir.path().join("root-stdin").exists(), "no key is written");
        assert!(!log.iter().any(|l| l.starts_with("npm ")), "{log:?}");
        assert!(!log.iter().any(|l| l.contains("systemctl")), "{log:?}");
    }

    #[test]
    fn a_removal_mark_older_than_30_minutes_does_not_stop_an_install() {
        if !has_node() {
            return;
        }
        let (_dir, out, log) = install_while("tarball", &hash(b"tarball"), None, Some(1801));
        let stderr = String::from_utf8_lossy(&out.stderr);
        assert!(!stderr.contains("being removed"), "{stderr}");
        assert!(log.contains(&"sudo mv -f /etc/amp-orbs/key.new /etc/amp-orbs/key".to_string()));
    }

    #[test]
    fn an_install_with_a_newer_key_replaces_the_older_one() {
        if !has_node() {
            return;
        }
        let (dir, out, log) =
            install_over("tarball", &hash(b"tarball"), Some("001827952434137-wkey_0"));
        let stderr = String::from_utf8_lossy(&out.stderr);
        assert!(!stderr.contains("newer key"), "{stderr}");
        assert!(log.contains(&"sudo mv -f /etc/amp-orbs/key.new /etc/amp-orbs/key".to_string()));
        let env = std::fs::read_to_string(dir.path().join("env-file")).unwrap();
        assert!(
            env.contains(&format!("AMP_ORBS_KEY_RANK={RANK}\n")),
            "{env}"
        );
    }

    #[test]
    fn an_install_refuses_a_key_id_it_cannot_write_plainly() {
        let dir = tempfile::tempdir().unwrap();
        let orb = MachineSpec {
            vcpus: 4,
            mem_mib: 8192,
            gpu: None,
        };
        let body = install_script_with("https://api.instabox.sh", &orb, ("9.9.9", "x"));
        let out = Command::new("bash")
            .arg("-c")
            .arg(body)
            .env_clear()
            .env("PATH", "/usr/bin:/bin")
            .env("AMP_ORBS_KEY", "ibk_secret")
            .env("AMP_ORBS_KEY_ID", "wkey_1 x=$(id)")
            .env("AMP_ORBS_BUILDER", "amp-orb-builder-p1")
            .env("AMP_ORBS_KEY_RANK", RANK)
            .env("AMP_ORBS_STATE_DIR", dir.path())
            .output()
            .unwrap();
        assert!(!out.status.success());
        let stderr = String::from_utf8_lossy(&out.stderr);
        assert!(stderr.contains("characters it may not have"), "{stderr}");
    }

    #[test]
    fn a_tarball_with_another_hash_is_not_installed() {
        if !has_node() {
            return;
        }
        let (_dir, out, log) = install("not what InstaADE knows", &hash(b"tarball"));
        assert!(!out.status.success());
        let stderr = String::from_utf8_lossy(&out.stderr);
        assert!(
            stderr.contains("instabox 9.9.9 from npm does not have its known hash"),
            "{stderr}"
        );
        assert!(!log.iter().any(|l| l.starts_with("npm install")), "{log:?}");
        // The new key does not replace the one in use.
        assert!(
            !log.iter().any(|l| l.contains("key.new /etc/amp-orbs/key")),
            "{log:?}"
        );
    }
}
