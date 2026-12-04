//! Amp orbs: an always-on provider sandbox runs `amp orb provider`, and each Amp thread gets
//! its own sandbox in the workspace. The provider runs `amp-orbs` (assets/amp-orbs), which
//! starts, pauses and deletes orb sandboxes with the instabox CLI and a workspace key. The
//! Amp token stays on the provider: the user signs in there, in a terminal. docs/amp-orbs.md.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use crate::ade::Ade;
use crate::api::{self, Client, CreateMachineRequest, ExecRequest, Machine, MachineSpec};
use crate::sandbox::connect::setup_failure;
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
pub const KEY_DAYS: u32 = 365;
/// What the sign-in terminal runs on the provider. Plain, as `ssh::terminal_args` wants.
pub const CONNECT_COMMAND: &str = "amp-orbs-connect";
/// The size of an orb when the plan allows it: Amp's default orb.
const ORB_SPEC: (u32, u32) = (4, 8192);

const INSTALL_TIMEOUT_SECS: u32 = 600;
const STATUS_TIMEOUT_SECS: u32 = 60;
const PURGE_TIMEOUT_SECS: u32 = 300;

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
/// It reads the key from `AMP_ORBS_KEY`, `AMP_ORBS_KEY_ID` and `AMP_ORBS_KEY_EXPIRES`, which
/// reach it as exec env: the key is never in the command text.
pub fn install_script(api_url: &str, orb: &MachineSpec) -> String {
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
}

const INSTALL_TEMPLATE: &str = r##"set -eu
: "${AMP_ORBS_KEY:?}" "${AMP_ORBS_KEY_ID:?}"
user=$(id -un)
group=$(id -gn)
home=$HOME
new=$(mktemp -d)
trap 'rm -rf "$new"' EXIT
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
command -v npm >/dev/null 2>&1 || { echo "Amp orbs need Node.js and npm on the provider" >&2; exit 1; }
npm install -g --no-fund --no-audit --silent instabox@latest >/dev/null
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
  curl -fsSL https://ampcode.com/install.sh | bash </dev/null >/dev/null 2>&1 \
    || npm install -g --no-fund --no-audit --silent @sourcegraph/amp >/dev/null
  amp=$(find_amp) || { echo "The Amp CLI did not install" >&2; exit 1; }
fi
(umask 077
cat > "$new/env" <<__AMP_ORBS_EOF__
HOME=$home
PATH=/usr/local/bin:/usr/bin:/bin:$prefix/bin
INSTABOX_API_KEY=$AMP_ORBS_KEY
__API_LINE__AMP_ORBS_KEY_ID=$AMP_ORBS_KEY_ID
AMP_ORBS_KEY_EXPIRES=${AMP_ORBS_KEY_EXPIRES:-}
AMP_ORBS_SIZE=__SIZE__
__AMP_ORBS_EOF__
)
for u in amp-orb-provider.service amp-orb-image.service; do
  sed -e "s|__USER__|$user|" -e "s|__HOME__|$home|" "$new/$u" > "$new/$u.out"
  mv -f "$new/$u.out" "$new/$u"
done
sudo -n install -d -m 0755 /etc/amp-orbs
sudo -n install -d -o "$user" -g "$group" -m 0755 /var/lib/amp-orbs
sudo -n install -m 0600 -o "$user" -g "$group" "$new/env" /etc/amp-orbs/env
sudo -n install -m 0755 "$new/amp-orbs" /usr/local/bin/amp-orbs
sudo -n install -m 0755 "$new/amp-orbs-connect" /usr/local/bin/amp-orbs-connect
sudo -n ln -sfn "$ib" /usr/local/bin/instabox
sudo -n ln -sfn "$amp" /usr/local/bin/amp
for u in amp-orb-provider.service amp-orb-image.service amp-orb-image.timer; do
  sudo -n install -m 0644 "$new/$u" "/etc/systemd/system/$u"
done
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
printf '%s\n' "$status""##;

/// The provider sandbox of `org` in `machines`. Fails when a sandbox has the provider's name
/// but is not the provider: it belongs to the user, and setup never takes it over.
pub fn find_provider<'a>(
    machines: &'a [Machine],
    org: &str,
) -> Result<Option<&'a Machine>, SandboxError> {
    let mine = machines
        .iter()
        .filter(|m| m.org_id == org || m.org_id.is_empty());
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
    machines.iter().filter(move |m| {
        (m.org_id == org || m.org_id.is_empty()) && role(&m.metadata) == Some(Role::Orb)
    })
}

fn key_error(e: api::Error) -> SandboxError {
    if e.status == 403 {
        return fail(
            "Only an owner or admin of this workspace can set up Amp orbs: it needs a workspace API key.",
        );
    }
    e.into()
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
/// revokes the new key; a finished one revokes the key the provider had before.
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
    // The key first: nothing is created for someone who may not make one.
    let key = client
        .create_org_api_key(org, KEY_NAME, &KEY_SCOPES, KEY_DAYS)
        .await
        .map_err(key_error)?;
    let installed = async {
        let (id, old_key) = match existing {
            Some(m) => {
                if m.state != "running" {
                    progress(OrbsStep::Creating);
                }
                ensure_running(client, &m.id).await?;
                let old = status(client, &m.id)
                    .await
                    .ok()
                    .flatten()
                    .and_then(|s| s.key_id);
                (m.id, old)
            }
            None => {
                progress(OrbsStep::Creating);
                (create_provider(client, org, &spec).await?, None)
            }
        };
        progress(OrbsStep::Installing);
        let req = ExecRequest {
            cmd: install_script(api_url, &orb),
            timeout_seconds: Some(INSTALL_TIMEOUT_SECS),
            envs: Some(BTreeMap::from([
                ("AMP_ORBS_KEY".to_string(), key.key.clone()),
                ("AMP_ORBS_KEY_ID".to_string(), key.api_key.id.clone()),
                (
                    "AMP_ORBS_KEY_EXPIRES".to_string(),
                    key.api_key.expires_at.clone().unwrap_or_default(),
                ),
            ])),
            no_history: true,
        };
        let r = exec(client, &id, &req).await?;
        Ok::<_, SandboxError>((id, old_key, parse_status(&r.stdout)))
    }
    .await;
    match installed {
        Err(e) => {
            let _ = client.revoke_org_api_key(org, &key.api_key.id).await;
            Err(e)
        }
        Ok((provider_id, old_key, status)) => {
            if let Some(old) = old_key.filter(|k| *k != key.api_key.id) {
                let _ = client.revoke_org_api_key(org, &old).await;
            }
            Ok(SetUp {
                provider_id,
                status,
            })
        }
    }
}

/// The provider's status. None when it has no `amp-orbs` that answers.
pub async fn status(client: &Client, id: &str) -> Result<Option<ProviderStatus>, SandboxError> {
    let req = ExecRequest {
        cmd: "if [ -x /usr/local/bin/amp-orbs ]; then /usr/local/bin/amp-orbs status; fi".into(),
        timeout_seconds: Some(STATUS_TIMEOUT_SECS),
        ..Default::default()
    };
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

/// Removes Amp orbs from `org`: deletes the orb snapshots, revokes the key and deletes the
/// provider. Refuses while orb sandboxes are left: Amp still has their threads.
pub async fn remove(
    client: &Client,
    org: &str,
    provider: &Machine,
    orbs_left: usize,
) -> Result<(), SandboxError> {
    if orbs_left > 0 {
        let what = if orbs_left == 1 {
            "1 orb sandbox is"
        } else {
            "orb sandboxes are"
        };
        return Err(fail(format!(
            "{what} left. Delete their threads in Amp first, so Amp deletes their sandboxes too."
        )));
    }
    ensure_running(client, &provider.id).await?;
    let key_id = status(client, &provider.id)
        .await
        .ok()
        .flatten()
        .and_then(|s| s.key_id);
    let purge = ExecRequest {
        cmd: "if [ -x /usr/local/bin/amp-orbs ]; then /usr/local/bin/amp-orbs purge; fi".into(),
        timeout_seconds: Some(PURGE_TIMEOUT_SECS),
        ..Default::default()
    };
    exec(client, &provider.id, &purge).await?;
    if let Some(k) = key_id {
        client.revoke_org_api_key(org, &k).await?;
    }
    crate::sandbox::lifecycle::delete(client, &provider.id).await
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
        MachineSpec { vcpus, mem_mib }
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
        Mock::given(method("POST"))
            .and(path("/v1/machines/p1/exec"))
            .and(body_string_contains("amp-orbs status; fi"))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                "stdout": STATUS_LINE.replace("wkey_1", "wkey_old"), "stderr": "", "exitCode": 0
            })))
            .expect(1)
            .mount(&server)
            .await;
        install(&server, 0, "").await;
        revoke(&server, "wkey_old", 1).await;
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
        Mock::given(method("POST"))
            .and(path("/v1/orgs/o1/keys"))
            .respond_with(ResponseTemplate::new(403).set_body_json(serde_json::json!(
                {"error": {"code": "permission_denied", "message": "no", "retryable": false}})))
            .mount(&server)
            .await;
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
        assert_eq!(body["noHistory"], true);
    }

    #[tokio::test]
    async fn remove_refuses_while_orbs_exist() {
        let server = MockServer::start().await;
        let provider: Machine = serde_json::from_value(provider_json("running")).unwrap();
        let e = remove(&client(&server), "o1", &provider, 2)
            .await
            .unwrap_err();
        assert!(
            e.to_string().contains("Delete their threads in Amp first"),
            "{e}"
        );
        assert!(server.received_requests().await.unwrap().is_empty());
    }

    #[tokio::test]
    async fn remove_purges_revokes_and_deletes() {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/v1/machines/p1"))
            .respond_with(ResponseTemplate::new(200).set_body_json(provider_json("running")))
            .mount(&server)
            .await;
        Mock::given(method("POST"))
            .and(path("/v1/machines/p1/exec"))
            .and(body_string_contains("amp-orbs status; fi"))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                "stdout": STATUS_LINE, "stderr": "", "exitCode": 0
            })))
            .mount(&server)
            .await;
        Mock::given(method("POST"))
            .and(path("/v1/machines/p1/exec"))
            .and(body_string_contains("amp-orbs purge; fi"))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                "stdout": "", "stderr": "", "exitCode": 0
            })))
            .expect(1)
            .mount(&server)
            .await;
        revoke(&server, "wkey_1", 1).await;
        Mock::given(method("DELETE"))
            .and(path("/v1/machines/p1"))
            .respond_with(ResponseTemplate::new(202).set_body_json(serde_json::json!({
                "id": "op2", "machineId": "p1", "type": "delete", "state": "succeeded",
                "machine": provider_json("deleted")
            })))
            .expect(1)
            .mount(&server)
            .await;
        let provider: Machine = serde_json::from_value(provider_json("running")).unwrap();
        remove(&client(&server), "o1", &provider, 0).await.unwrap();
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
            "__API_LINE__",
            "__SIZE__",
        ] {
            assert!(!s.contains(placeholder), "{placeholder} left in the script");
        }
        let odd = install_script("https://x.test/$(rm -rf /)", &spec(4, 8192));
        assert!(!odd.contains("INSTABOX_API_URL"), "an odd URL is left out");
    }

    #[cfg(unix)]
    #[test]
    fn install_script_is_valid_bash() {
        let dir = tempfile::tempdir().unwrap();
        let f = dir.path().join("install.sh");
        std::fs::write(
            &f,
            install_script("https://api.instabox.sh", &spec(4, 8192)),
        )
        .unwrap();
        let out = std::process::Command::new("bash")
            .arg("-n")
            .arg(&f)
            .output()
            .unwrap();
        assert!(
            out.status.success(),
            "{}",
            String::from_utf8_lossy(&out.stderr)
        );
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
    shift; name=; snap=; meta='{}'
    while [ $# -gt 0 ]; do
      case "$1" in
        --name) name=$2; shift ;;
        --snapshot) snap=$2; shift ;;
        --meta) meta=$(jq -c --arg k "${2%%=*}" --arg v "${2#*=}" '.[$k] = $v' <<<"$meta"); shift ;;
      esac
      shift
    done
    jq -cn --arg n "$name" --arg s "$snap" --argjson m "$meta" \
      '{id: ("id-" + $n), name: $n, state: "running", metadata: $m, snapshot: $s}' > "$FAKE/boxes/$name.json"
    cat "$FAKE/boxes/$name.json" ;;
  resume|start) set_state "$2" running ;;
  suspend) set_state "$2" suspended ;;
  rm) f=$(box_by_id "$3") || exit 4; rm -f "$f" ;;
  exec) exit "${FAKE_EXEC_EXIT:-0}" ;;
  snapshot)
    case "$2" in
      ls) cat "$FAKE/snapshots.json" ;;
      save)
        f=$(box_by_id "$3") || exit 4
        if [ "$(jq -r .state "$f")" != running ]; then echo "conflict (409): the sandbox is paused" >&2; exit 1; fi
        snaps --arg n "$5" '. + [{id: ("sn-" + $n), name: $n, status: "ready", createdAt: "2026-12-04T00:00:00Z", sizeLocked: true}]' ;;
      rm) snaps --arg i "$4" 'map(select(.id != $i))' ;;
    esac ;;
esac
"#;

    const FAKE_AMP: &str = r#"#!/bin/bash
printf 'amp %s\n' "$*" >> "$FAKE/log"
case "$1 $2" in
  "account list") echo '{"accounts":[{"email":"a@b.c","active":true}]}' ;;
esac
"#;

    const FAKE_SYSTEMCTL: &str = "#!/bin/bash\necho inactive\nexit 3\n";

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
            let b = serde_json::json!({"id": format!("id-{name}"), "name": name, "state": state, "metadata": metadata});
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

    const ORB_ID: &str = "amp-T-3F2A9C00-0000-4000-8000-000000000001";
    const NAME: &str = "amp-t-3f2a9c00-0000-4000-8000-000000000001";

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
        let amp = fake.path().join("home/.local/share/amp");
        std::fs::create_dir_all(&amp).unwrap();
        std::fs::write(
            amp.join("secrets.json"),
            r#"{"orb-provider-token@https://ampcode.com/":"aop_live_x"}"#,
        )
        .unwrap();
        let out = fake.run(&["status"], &[("AMP_ORBS_KEY_ID", "wkey_1")]);
        ok(&out);
        let s = super::parse_status(&String::from_utf8_lossy(&out.stdout)).unwrap();
        assert!(s.token_saved);
        assert_eq!(s.key_id.as_deref(), Some("wkey_1"));
    }
}
