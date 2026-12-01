//! Paradev (formerly Superset), a macOS app for coding agents. It runs a sandbox as one of its
//! hosts. A host is set up once over SSH: Paradev's CLI installs itself and a `superset-host`
//! user service on the sandbox, which then connects out to Paradev's relay. The CLI in the app
//! bundle does this with `hosts add` when it is signed in (`add_host`). Else InstaADE copies
//! the SSH address and opens the app's host settings, and the user finishes there. Once the
//! host runs, InstaADE's host check installs an idle probe next to it, and the sandbox opens in
//! its own session on the host (`open_session`), else in a new workspace by the host id.
//! On this computer: find the real Paradev app (its identifier and its signature, not only its
//! name), the newest when there are several, and read its version from its bundle.

use anyhow::{Context, Result, bail};
use ring::hmac;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use crate::ade::{
    Host, HostAdded, HostSession, HostState, Platform, Probe, Project, ProjectAsk, Projects,
    SshLogin,
};
use crate::process::{RunError, command, run_bounded, run_stoppable};
use crate::repos::{PARENT_DIR, RepoName};

pub const ID: &str = "paradev";
pub const NAME: &str = "Paradev";
pub const SHORT_NAME: &str = "Paradev";
/// Paradev ships for macOS (Apple silicon and Intel). It has no Windows build.
pub const PLATFORMS: &[Platform] = &[Platform::MacOs];
pub const DOWNLOAD_URL: &str = "https://github.com/paradevai/paradev/releases/latest";
/// The stable app's link scheme, kept from Superset.
pub const URL_SCHEME: &str = "superset";

// ---- this computer ----

/// The names of the bundle: newer releases are `Paradev.app`, older ones kept Superset's name.
/// Both have `BUNDLE_ID`, and a Mac can have both.
const BUNDLES: &[&str] = &["Paradev.app", "Superset.app"];
const VERSION_KEY: &str = "CFBundleShortVersionString";
const ID_KEY: &str = "CFBundleIdentifier";

/// The bundle identifier of the stable Paradev app. The Canary build has another one and is
/// not supported.
pub const BUNDLE_ID: &str = "com.superset.desktop";
/// The code requirement the Paradev app must satisfy: Paradev's identifier, signed with its
/// Developer ID (team 2HVBK29S3C). The app gets the sandbox's SSH address with its token, so
/// only an app that meets it may get one.
pub const REQUIREMENT: &str = r#"identifier "com.superset.desktop" and anchor apple generic and certificate leaf[subject.OU] = "2HVBK29S3C""#;
/// A signature check that takes longer counts as failed.
const VERIFY_TIMEOUT: Duration = Duration::from_secs(30);

/// The newest Paradev app bundle in `dirs`, by either name, that `verify` accepts
/// (`ade::newest_app`). The links open in that bundle, so the version shown is the app that opens.
pub fn locate_in(dirs: &[PathBuf], verify: impl Fn(&Path) -> bool) -> Option<PathBuf> {
    let apps = dirs
        .iter()
        .flat_map(|d| BUNDLES.iter().map(move |b| d.join(b)))
        .filter(|app| app.join("Contents").join("Info.plist").is_file());
    crate::ade::newest_app(apps, |app| plist_string(app, VERSION_KEY).ok(), verify)
}

/// The Paradev app in `/Applications` or `~/Applications`, if one there is the real Paradev
/// (`verify`). A bundle that only has the name counts as not installed.
pub fn locate() -> Option<PathBuf> {
    if !cfg!(target_os = "macos") {
        return None;
    }
    let mut dirs = vec![PathBuf::from("/Applications")];
    dirs.extend(dirs::home_dir().map(|h| h.join("Applications")));
    locate_in(&dirs, verify)
}

/// True when the bundle at `app` is the real Paradev: its `Info.plist` names `BUNDLE_ID`, and
/// codesign finds its signature valid and meeting `REQUIREMENT`. Blocks for a few seconds.
pub fn verify(app: &Path) -> bool {
    verify_with(app, codesign_meets_requirement)
}

/// `verify` with the signature check `signed`.
pub fn verify_with(app: &Path, signed: impl Fn(&Path) -> bool) -> bool {
    plist_string(app, ID_KEY).is_ok_and(|id| id == BUNDLE_ID) && signed(app)
}

/// `codesign --verify --strict` of `app` against `REQUIREMENT`, run with no shell and a
/// deadline. Anything but exit 0 fails, and so does every platform but macOS.
pub fn codesign_meets_requirement(app: &Path) -> bool {
    if !cfg!(target_os = "macos") {
        return false;
    }
    let mut cmd = command("/usr/bin/codesign");
    cmd.arg("--verify")
        .arg("--strict")
        .arg(format!("-R={REQUIREMENT}"))
        .arg(app);
    matches!(run_bounded(cmd, VERIFY_TIMEOUT), Ok((Some(0), _, _)))
}

/// A string from the bundle's `Info.plist` (XML or binary).
fn plist_string(app: &Path, key: &str) -> Result<String> {
    let plist = app.join("Contents").join("Info.plist");
    let value = plist::Value::from_file(&plist)
        .with_context(|| format!("could not read {}", plist.display()))?;
    Ok(value
        .as_dictionary()
        .and_then(|d| d.get(key))
        .and_then(plist::Value::as_string)
        .with_context(|| format!("no {key} in {}", plist.display()))?
        .trim()
        .to_string())
}

/// The version in the bundle's `Info.plist`, such as `2.0.11`.
pub fn version(app: &Path) -> Result<String> {
    let v = plist_string(app, VERSION_KEY)?;
    let ok = !v.is_empty()
        && v.chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '+' | '-'));
    if !ok {
        bail!("unrecognized Paradev version: {v}");
    }
    Ok(v)
}

/// Test only: a bundle named Superset.app in `dir` whose `Info.plist` has `id` and `version`,
/// in XML or binary form. It has no code and no signature.
#[cfg(test)]
pub(crate) fn test_bundle(dir: &Path, id: &str, version: &str, binary: bool) -> PathBuf {
    test_bundle_named(dir, "Superset.app", id, version, binary)
}

/// Test only: `test_bundle` with the bundle name `name`.
#[cfg(test)]
pub(crate) fn test_bundle_named(
    dir: &Path,
    name: &str,
    id: &str,
    version: &str,
    binary: bool,
) -> PathBuf {
    let mut d = plist::Dictionary::new();
    d.insert(ID_KEY.into(), id.into());
    d.insert(VERSION_KEY.into(), version.into());
    let app = dir.join(name);
    std::fs::create_dir_all(app.join("Contents")).unwrap();
    let path = app.join("Contents").join("Info.plist");
    let value = plist::Value::Dictionary(d);
    if binary {
        value.to_file_binary(&path).unwrap();
    } else {
        value.to_file_xml(&path).unwrap();
    }
    app
}

// ---- the sandbox ----

/// The activity probe, which the host check installs once the host runs. Paradev's host
/// reaches Paradev over an outbound relay, which the instabox idle loop does not count, and
/// its chat agents run on pipes, not a terminal. So without the probe a sandbox can sleep
/// under a working agent.
pub const PROBE: Probe = Probe {
    name: "paradev",
    script: include_str!("../../assets/paradev-probe"),
};

/// Prints whether the host service Paradev's setup installs is active, and the machine id
/// Paradev derives the host id from, read as Paradev reads it on Linux (`/etc/machine-id`,
/// else `/var/lib/dbus/machine-id`). When the host is active, it also installs `PROBE`, or
/// brings it up to date, and changes nothing else. A probe it cannot install changes neither
/// its output nor its exit code. InstaADE runs it at Install, Reconnect and Open, so a
/// sandbox set up before the probe existed gets it at its next Open.
pub const HOST_SCRIPT: &str = concat!(
    r#"service=$(systemctl --user is-active superset-host 2>/dev/null)
if [ "$service" = active ]; then
  probe=/usr/local/lib/instabox/activity.d/paradev
  new=$(mktemp) && {
    cat > "$new" <<'INSTABOX_PROBE_EOF'
"#,
    include_str!("../../assets/paradev-probe"),
    r#"INSTABOX_PROBE_EOF
    if ! cmp -s "$new" "$probe" || [ ! -x "$probe" ]; then
      { sudo -n install -d -m 0755 /usr/local/lib/instabox/activity.d &&
        sudo -n install -m 0755 "$new" "$probe"; } || echo "could not install the Paradev probe" >&2
    fi
    rm -f "$new"
  }
fi
echo "service=$service"
echo "machineid=$(cat /etc/machine-id 2>/dev/null || cat /var/lib/dbus/machine-id 2>/dev/null)""#
);

/// Opens Paradev's host settings, where the user clicks Set up a host over SSH. On its own, the
/// page goes on to the first online host by name, not to the sandbox.
pub const SETUP_LINK: &str = "superset://settings/hosts";

pub const HOST: Host = Host {
    script: HOST_SCRIPT,
    state: parse_host,
    setup_link: SETUP_LINK,
    ssh_address,
    link: workspace_link,
    host_id,
    add: Some(add_host),
    session: Some(open_session),
    projects: Some(PROJECTS),
};

/// Reads `HOST_SCRIPT`'s output. The host runs only when systemd says `active`. A machine id
/// counts only in the form Paradev accepts for a Linux host: 32 lowercase hex digits.
pub fn parse_host(out: &str) -> HostState {
    let value = |key: &str| {
        out.lines()
            .filter_map(|l| l.split_once('='))
            .find(|(k, _)| k.trim() == key)
            .map(|(_, v)| v.trim())
    };
    let machine_id = value("machineid")
        .filter(|v| v.len() == 32 && v.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f')))
        .map(str::to_string);
    HostState {
        running: value("service") == Some("active"),
        machine_id,
    }
}

/// The key of Paradev's host id, kept verbatim from Superset so host ids stay stable.
const HOST_ID_KEY: &str = "superset-desktop-device-id-v1";

/// Paradev's host id of a machine: HMAC-SHA256 of its machine id with `HOST_ID_KEY`, in hex,
/// the first 32 characters (`hostIdFromMachineId` in Paradev's `packages/shared/src/host-info.ts`).
pub fn host_id(machine_id: &str) -> String {
    let key = hmac::Key::new(hmac::HMAC_SHA256, HOST_ID_KEY.as_bytes());
    let tag = hmac::sign(&key, machine_id.as_bytes());
    let hex: String = tag.as_ref().iter().map(|b| format!("{b:02x}")).collect();
    hex[..32].to_string()
}

/// The link that opens Paradev's new-workspace page with the sandbox's host picked. Its page
/// reads the `host` search parameter and prefers it to the host used last. On a host with no
/// project, the page asks to set one up first, so InstaADE opens the sandbox's session when it
/// can (`open_session`).
pub fn workspace_link(machine_id: &str) -> String {
    format!("{URL_SCHEME}://new-workspace?host={}", host_id(machine_id))
}

/// Percent-encodes everything but the unreserved characters. ssh decodes the user and host of
/// an `ssh://` address.
fn encode(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for b in s.bytes() {
        if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'~') {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

/// The address the user pastes into Paradev's Set up a host over SSH:
/// `ssh://<token>@<host>:<port>`, the SSH token as the user. The port is left out when it is
/// 22, as ssh assumes it then.
pub fn ssh_address(login: &SshLogin<'_>) -> String {
    let at = format!("{}@{}", encode(login.user), encode(login.host));
    if login.port == 22 {
        format!("ssh://{at}")
    } else {
        format!("ssh://{at}:{}", login.port)
    }
}

// ---- this computer: Paradev's CLI adds the host ----

/// Paradev's CLI in its app bundle, under its old name, which Paradev 2.0.12 still ships.
const CLI_IN_BUNDLE: &str = "Contents/Resources/resources/bin/superset";
/// The OpenSSH client that accepts the gateway's host key. The CLI runs `ssh` from `CLI_PATH`,
/// which finds this one.
const SSH: &str = "/usr/bin/ssh";
const CLI_PATH: &str = "/usr/bin:/bin:/usr/sbin:/sbin";

/// The time limits of `add_host`.
#[derive(Debug, Clone, Copy)]
pub struct CliTimes {
    /// The checks: whether the CLI has `hosts add`, and whether it is signed in. The sign-in
    /// check may renew the CLI's login over the network first.
    pub check: Duration,
    /// The first SSH login, which only accepts the gateway's host key.
    pub ssh: Duration,
    /// `hosts add`: it installs Paradev's CLI on the sandbox, signs it in, starts the host
    /// service and waits up to 2 minutes for the host to come online.
    pub add: Duration,
    /// The calls that reach the host through Paradev's relay: the list of its workspaces, with
    /// its tries, and the session it makes.
    pub host: Duration,
    /// How long to wait before the list is asked again. A host that was asleep reconnects to
    /// the relay a moment after the sandbox wakes.
    pub retry: Duration,
}

pub const CLI_TIMES: CliTimes = CliTimes {
    check: Duration::from_secs(15),
    ssh: Duration::from_secs(30),
    add: Duration::from_secs(300),
    host: Duration::from_secs(30),
    retry: Duration::from_secs(2),
};

/// Has the CLI of the Paradev app at `app`, which `verify` accepted, add the sandbox as a host
/// (`Host::add`). macOS only, since Paradev has no Windows build. See `add_host_with`.
pub fn add_host(app: &Path, login: &SshLogin<'_>, started: &dyn Fn()) -> HostAdded {
    if !cfg!(target_os = "macos") {
        return HostAdded::NotTried("Paradev's CLI is used on macOS only");
    }
    add_host_with(
        &app.join(CLI_IN_BUNDLE),
        Path::new(SSH),
        login,
        started,
        CLI_TIMES,
    )
}

/// Adds the sandbox as a Paradev host with the CLI at `cli`, as Paradev's Set up a host over
/// SSH does, with no question asked:
/// 1. `hosts add --help` must succeed, so the CLI has the command, and `auth whoami --json`
///    must succeed, so it is signed in. Else it does not try. InstaADE never signs it in: a
///    sign-in opens a browser and may ask which organization to use.
/// 2. `started` is called. `ssh` logs in to the sandbox once and runs `true`, so it accepts the
///    gateway's host key the first time, as InstaADE's other SSH logins do. The CLI's own
///    login has no terminal to ask about a new key.
/// 3. `hosts add <ssh address> --yes --name <title>` installs the CLI on the sandbox, signs it
///    in to the CLI's organization, starts `superset-host` and waits until the host is online.
///
/// Each run gets a bare environment (`HOME` and `CLI_PATH`) and no input. The SSH address
/// holds the token, as the user name: it goes on the command line only, as for Open in
/// Terminal. A failure's reason leaves out the address and the token (`redact`).
pub fn add_host_with(
    cli: &Path,
    ssh: &Path,
    login: &SshLogin<'_>,
    started: &dyn Fn(),
    times: CliTimes,
) -> HostAdded {
    if !cli.is_file() {
        return HostAdded::NotTried("the Paradev app has no CLI");
    }
    if !crate::ssh::plain_field(login.user) || !crate::ssh::plain_field(login.host) {
        return HostAdded::NotTried("the SSH login is not plain");
    }
    if !succeeds(cli, &["hosts", "add", "--help"], times.check) {
        return HostAdded::NotTried("Paradev's CLI cannot add a host");
    }
    if !succeeds(cli, &["auth", "whoami", "--json"], times.check) {
        return HostAdded::NotTried("Paradev's CLI is not signed in");
    }
    started();
    let address = ssh_address(login);
    let secrets = [address.as_str(), login.user];
    let mut first = command(ssh);
    first.args([
        "-o",
        "StrictHostKeyChecking=accept-new",
        "-o",
        "BatchMode=yes",
        "-o",
        "ConnectTimeout=20",
        "-o",
        "LogLevel=ERROR",
        "-T",
        "-p",
        &login.port.to_string(),
        &format!("{}@{}", login.user, login.host),
        "true",
    ]);
    bare(&mut first);
    match run_bounded(first, times.ssh) {
        Ok((Some(0), _, _)) => {}
        Ok((_, out, err)) => {
            return HostAdded::Failed(format!(
                "Could not log in to the sandbox over SSH: {}",
                last_words(&err, &out, &secrets)
            ));
        }
        Err(_) => return HostAdded::Failed("Could not log in to the sandbox over SSH".into()),
    }
    let mut args = vec!["hosts", "add", address.as_str(), "--yes"];
    if !login.title.trim().is_empty() {
        args.extend(["--name", login.title.trim()]);
    }
    let mut add = command(cli);
    add.args(&args);
    bare(&mut add);
    match run_bounded(add, times.add) {
        Ok((Some(0), _, _)) => HostAdded::Added,
        Ok((_, out, err)) => HostAdded::Failed(last_words(&err, &out, &secrets)),
        Err(RunError::TimedOut) => {
            let minutes = times.add.as_secs().div_ceil(60).max(1);
            let unit = if minutes == 1 { "minute" } else { "minutes" };
            HostAdded::Failed(format!("It did not finish within {minutes} {unit}"))
        }
        Err(RunError::Spawn(_)) => HostAdded::Failed("Paradev's CLI did not start".into()),
    }
}

/// True when the CLI at `cli` run with `args` (`bare`) exits with 0 within `timeout`. For the
/// checks, which only read.
fn succeeds(cli: &Path, args: &[&str], timeout: Duration) -> bool {
    let mut cmd = command(cli);
    cmd.args(args);
    bare(&mut cmd);
    matches!(run_bounded(cmd, timeout), Ok((Some(0), _, _)))
}

/// Gives `cmd` only `HOME` and `CLI_PATH`, so nothing of InstaADE's own environment, such as
/// a Paradev terminal's sign-in, reaches it.
fn bare(cmd: &mut std::process::Command) {
    cmd.env_clear();
    if let Some(home) = dirs::home_dir() {
        cmd.env("HOME", home);
    }
    cmd.env("PATH", CLI_PATH);
}

/// What a failed command said, in a line for the error: the CLI's own `Error: ` line, else the
/// last line it printed. Every secret in `secrets` is taken out (`redact`), and the line is cut
/// to 200 characters.
fn last_words(stderr: &[u8], stdout: &[u8], secrets: &[&str]) -> String {
    let text = format!(
        "{}\n{}",
        String::from_utf8_lossy(stdout),
        String::from_utf8_lossy(stderr)
    );
    let lines: Vec<&str> = text
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty())
        .collect();
    let line = lines
        .iter()
        .rev()
        .find_map(|l| l.strip_prefix("Error: "))
        .or(lines.last().copied())
        .unwrap_or("It exited with an error");
    let line = redact(line, secrets);
    let line = line.trim_end_matches('.');
    let mut out: String = line.chars().take(200).collect();
    if out.chars().count() < line.chars().count() {
        out.push('…');
    }
    out
}

/// `text` with the SSH address (the first secret) put as "the sandbox", so the CLI's "Could
/// not connect to <address> over SSH" still reads, and every other secret as "***", also in
/// its percent-encoded form.
fn redact(text: &str, secrets: &[&str]) -> String {
    let mut out = text.to_string();
    for (i, s) in secrets.iter().enumerate() {
        if s.is_empty() {
            continue;
        }
        let with = if i == 0 { "the sandbox" } else { "***" };
        out = out.replace(s, with).replace(&encode(s), with);
    }
    out
}

// ---- this computer: the sandbox's session on its host ----

/// Finds the sandbox's session on its Paradev host, or makes it (`Host::session`). macOS only,
/// as `add_host`. See `open_session_with`.
pub fn open_session(app: &Path, host_id: &str, name: &str) -> HostSession {
    if !cfg!(target_os = "macos") {
        return HostSession::NotTried("Paradev's CLI is used on macOS only");
    }
    open_session_with(&app.join(CLI_IN_BUNDLE), host_id, name, CLI_TIMES)
}

/// The sandbox's session on the Paradev host `host_id`, with the CLI at `cli`. A session is a
/// workspace with no project: a folder Paradev makes on the host. A new host has no project,
/// and Paradev's new-workspace page asks for one first, so a session is where the user can
/// work at once. A sandbox has one session, named after the sandbox (`name`):
/// 1. `workspaces create --help` must name `--session`, and `auth whoami --json` must succeed.
///    Else it does not try.
/// 2. `workspaces list --host <id> --json` lists the host's workspaces. It only reads, so it is
///    asked again until `CliTimes::host` passes: a host that was asleep reconnects a moment
///    after the sandbox wakes. The newest session named `name` is the sandbox's.
/// 3. Without one, `workspaces create --host <id> --session --name <name> --json` makes it. The
///    host commits once in the new folder, which fails without git's name and email on the
///    sandbox (`HostSession::NoGitIdentity`).
///
/// The link is `superset://v2-workspace/<id>`, made from the session's id in the form the CLI
/// makes it (`session_link`). Each run gets the bare environment of `add_host`.
pub fn open_session_with(cli: &Path, host_id: &str, name: &str, times: CliTimes) -> HostSession {
    let name = name.trim();
    if !cli.is_file() {
        return HostSession::NotTried("the Paradev app has no CLI");
    }
    if name.is_empty() {
        return HostSession::NotTried("the sandbox has no name");
    }
    if host_id.is_empty() || !host_id.bytes().all(|b| b.is_ascii_hexdigit()) {
        return HostSession::NotTried("the host id is not plain");
    }
    let run = |args: &[&str], timeout: Duration| {
        let mut cmd = command(cli);
        cmd.args(args);
        bare(&mut cmd);
        run_bounded(cmd, timeout)
    };
    let sessions = matches!(
        run(&["workspaces", "create", "--help"], times.check),
        Ok((Some(0), out, _)) if String::from_utf8_lossy(&out).contains("--session")
    );
    if !sessions {
        return HostSession::NotTried("Paradev's CLI has no sessions");
    }
    if !succeeds(cli, &["auth", "whoami", "--json"], times.check) {
        return HostSession::NotTried("Paradev's CLI is not signed in");
    }
    let list = ["workspaces", "list", "--host", host_id, "--json"];
    let start = std::time::Instant::now();
    let listed = loop {
        let left = times.host.saturating_sub(start.elapsed());
        match run(&list, left.max(Duration::from_secs(1))) {
            Ok((Some(0), out, _)) => break Ok(out),
            r if start.elapsed() + times.retry >= times.host => break Err(r),
            _ => std::thread::sleep(times.retry),
        }
    };
    let out = match listed {
        Ok(out) => out,
        Err(Ok((_, out, err))) => {
            return HostSession::Failed(format!(
                "Could not list the host's workspaces: {}",
                last_words(&err, &out, &[])
            ));
        }
        Err(Err(_)) => {
            return HostSession::Failed("Could not list the host's workspaces".into());
        }
    };
    match find_session(&String::from_utf8_lossy(&out), name) {
        Ok(Some(link)) => {
            return HostSession::Ready {
                link,
                created: false,
            };
        }
        Ok(None) => {}
        Err(why) => return HostSession::Failed(why.into()),
    }
    let create = [
        "workspaces",
        "create",
        "--host",
        host_id,
        "--session",
        "--name",
        name,
        "--json",
    ];
    match run(&create, times.host) {
        Ok((Some(0), out, _)) => serde_json::from_slice::<serde_json::Value>(&out)
            .ok()
            .and_then(|v| session_link(&v["workspace"]))
            .map_or_else(
                || HostSession::Failed("Paradev's CLI made the session but gave no link".into()),
                |link| HostSession::Ready {
                    link,
                    created: true,
                },
            ),
        Ok((_, out, err)) => {
            let said = format!(
                "{}\n{}",
                String::from_utf8_lossy(&out),
                String::from_utf8_lossy(&err)
            );
            if lacks_git_identity(&said) {
                HostSession::NoGitIdentity
            } else {
                HostSession::Failed(last_words(&err, &out, &[]))
            }
        }
        Err(RunError::TimedOut) => HostSession::Failed(format!(
            "It did not make the session within {} seconds",
            times.host.as_secs()
        )),
        Err(RunError::Spawn(_)) => HostSession::Failed("Paradev's CLI did not start".into()),
    }
}

/// Reads what `workspaces list --json` printed: the link of the newest session named `name`, or
/// None. A session is a row whose `type` is `session`, or, from a host that does not say, one
/// with no `projectId`. It counts only while its `archivedAt` is there and null, as Paradev
/// 2.0.12 prints a row that is not archived. A session of that name without the field is an
/// error, as is an answer that is no list: a form InstaADE does not know never opens a session
/// that may be archived, and never makes a second one.
fn find_session(out: &str, name: &str) -> Result<Option<String>, &'static str> {
    const UNKNOWN: &str = "Paradev's CLI listed the workspaces in a form InstaADE does not know";
    let value: serde_json::Value = serde_json::from_str(out).map_err(|_| UNKNOWN)?;
    let rows = value.as_array().ok_or(UNKNOWN)?;
    let sessions: Vec<&serde_json::Value> = rows
        .iter()
        .filter(|r| r["name"].as_str() == Some(name))
        .filter(|r| match r["type"].as_str() {
            Some(kind) => kind == "session",
            None => r["projectId"].is_null(),
        })
        .collect();
    fn archived_at(r: &serde_json::Value) -> Option<&serde_json::Value> {
        r.as_object().and_then(|o| o.get("archivedAt"))
    }
    if sessions.iter().any(|r| archived_at(r).is_none()) {
        return Err(UNKNOWN);
    }
    let newest = sessions
        .into_iter()
        .filter(|r| archived_at(r).is_some_and(serde_json::Value::is_null))
        .max_by_key(|r| r["createdAt"].as_str().unwrap_or("").to_string());
    match newest {
        None => Ok(None),
        Some(row) => session_link(row)
            .map(Some)
            .ok_or("Paradev's CLI listed the session with an id InstaADE does not know"),
    }
}

/// The link that opens a workspace of the CLI's JSON in Paradev, `superset://v2-workspace/<id>`,
/// the form the CLI makes (apps after the route's rename take it too). It is made from the
/// row's `id` only, and only when the id is a UUID in lowercase hex, the form the host gives.
/// The row's own `url` is never opened.
fn session_link(row: &serde_json::Value) -> Option<String> {
    let id = row["id"].as_str()?;
    is_uuid(id).then(|| format!("{URL_SCHEME}://v2-workspace/{id}"))
}

/// True for a UUID in lowercase hex, the form the host gives a workspace's or a project's id.
fn is_uuid(id: &str) -> bool {
    let groups: Vec<&str> = id.split('-').collect();
    groups.iter().map(|g| g.len()).eq([8, 4, 4, 4, 12])
        && groups
            .iter()
            .all(|g| g.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f')))
}

/// True when what the CLI said means git on the sandbox has no name or email: the host's
/// "Git user is not configured", or git's own words for it.
fn lacks_git_identity(said: &str) -> bool {
    let said = said.to_lowercase();
    [
        "git user is not configured",
        "empty ident",
        "please tell me who you are",
        "user.email",
        "user.name",
    ]
    .iter()
    .any(|s| said.contains(s))
}

// ---- this computer: a GitHub repo as a project on the host ----

/// How long a clone or an import may take: the host clones the repo, which can take minutes
/// for a big one.
pub const PROJECT_LIMIT: Duration = Duration::from_secs(600);

/// What Paradev's CLI does with a GitHub repo on the host (`Host::projects`).
pub const PROJECTS: Projects = Projects {
    run: project,
    link: project_link,
    ready: projects_ready,
};

/// What `projects create --help` must name, so the CLI can clone a repo into a folder or import
/// one already there.
const PROJECT_FLAGS: [&str; 3] = ["--clone", "--import", "--parent-dir"];

/// Whether the CLI of the Paradev app at `app`, which `verify` accepted, can bring a repo to a
/// host now (`Projects::ready`). macOS only, as `add_host`. See `projects_ready_with`.
pub fn projects_ready(app: &Path) -> Result<(), &'static str> {
    if !cfg!(target_os = "macos") {
        return Err("Paradev's CLI is used on macOS only");
    }
    projects_ready_with(&app.join(CLI_IN_BUNDLE), CLI_TIMES)
}

/// The checks `project_with` runs first, with the CLI at `cli`: the CLI is there, `projects
/// create --help` names `PROJECT_FLAGS`, and `auth whoami --json` succeeds, so it is signed in.
/// Err: the first that fails, for the log. They only read, and reach no host. Each run gets
/// the bare environment of `add_host`.
pub fn projects_ready_with(cli: &Path, times: CliTimes) -> Result<(), &'static str> {
    if !cli.is_file() {
        return Err("the Paradev app has no CLI");
    }
    let mut help = command(cli);
    help.args(["projects", "create", "--help"]);
    bare(&mut help);
    let help = match run_bounded(help, times.check) {
        Ok((Some(0), out, _)) => String::from_utf8_lossy(&out).into_owned(),
        _ => return Err("Paradev's CLI has no projects"),
    };
    if !PROJECT_FLAGS.iter().all(|flag| help.contains(flag)) {
        return Err("Paradev's CLI cannot clone or import a project");
    }
    if !succeeds(cli, &["auth", "whoami", "--json"], times.check) {
        return Err("Paradev's CLI is not signed in");
    }
    Ok(())
}

/// Has the CLI of the Paradev app at `app`, which `verify` accepted, find or add the repo on
/// the host (`Projects::run`). macOS only, as `add_host`. See `project_with`.
pub fn project(
    app: &Path,
    host_id: &str,
    repo: &RepoName,
    ask: ProjectAsk,
    stop: &AtomicBool,
) -> Project {
    if !cfg!(target_os = "macos") {
        return Project::NotTried("Paradev's CLI is used on macOS only");
    }
    project_with(
        &app.join(CLI_IN_BUNDLE),
        host_id,
        repo,
        ask,
        CLI_TIMES,
        PROJECT_LIMIT,
        stop,
    )
}

/// The repo as a project on the Paradev host `host_id`, with the CLI at `cli`:
/// 1. `projects create --help` must name `--clone`, `--import` and `--parent-dir`, and
///    `auth whoami --json` must succeed. Else it does not try.
/// 2. `ProjectAsk::Find`: `projects list --host <id> --json` lists the host's projects. It
///    only reads, so it is asked again until `CliTimes::host` passes, as the session's list
///    is. The repo's project is a row whose `repo` names it (`RepoName::same`), the one in the
///    repo's folder first.
/// 3. `ProjectAsk::Clone`: `projects create --host <id> --clone <https URL> --parent-dir
///    PARENT_DIR --name <name> --json`. `ProjectAsk::Import`: `projects create --host <id>
///    --import <folder> --name <name> --json`. Each stops after `limit`.
///
/// Each run gets the bare environment of `add_host`, and is killed once `stop` is set
/// (`Project::Stopped`). A project's id counts only as a UUID in lowercase hex.
pub fn project_with(
    cli: &Path,
    host_id: &str,
    repo: &RepoName,
    ask: ProjectAsk,
    times: CliTimes,
    limit: Duration,
    stop: &AtomicBool,
) -> Project {
    if !cli.is_file() {
        return Project::NotTried("the Paradev app has no CLI");
    }
    if !plain_host_id(host_id) {
        return Project::NotTried("the host id is not plain");
    }
    let run = |args: &[&str], timeout: Duration| {
        let mut cmd = command(cli);
        cmd.args(args);
        bare(&mut cmd);
        run_stoppable(cmd, timeout, stop)
    };
    let help = match run(&["projects", "create", "--help"], times.check) {
        Ok(None) => return Project::Stopped,
        Ok(Some((Some(0), out, _))) => String::from_utf8_lossy(&out).into_owned(),
        _ => return Project::NotTried("Paradev's CLI has no projects"),
    };
    if !PROJECT_FLAGS.iter().all(|flag| help.contains(flag)) {
        return Project::NotTried("Paradev's CLI cannot clone or import a project");
    }
    match run(&["auth", "whoami", "--json"], times.check) {
        Ok(None) => return Project::Stopped,
        Ok(Some((Some(0), _, _))) => {}
        _ => return Project::NotTried("Paradev's CLI is not signed in"),
    }
    let (url, folder) = (repo.clone_url(), repo.folder());
    let source = match ask {
        ProjectAsk::Clone => ["--clone", url.as_str(), "--parent-dir", PARENT_DIR].to_vec(),
        ProjectAsk::Import => ["--import", folder.as_str()].to_vec(),
        ProjectAsk::Find => {
            let list = ["projects", "list", "--host", host_id, "--json"];
            let start = std::time::Instant::now();
            let listed = loop {
                let left = times.host.saturating_sub(start.elapsed());
                match run(&list, left.max(Duration::from_secs(1))) {
                    Ok(None) => return Project::Stopped,
                    Ok(Some((Some(0), out, _))) => break Ok(out),
                    r if start.elapsed() + times.retry >= times.host => break Err(r),
                    _ if !wait(times.retry, stop) => return Project::Stopped,
                    _ => {}
                }
            };
            return match listed {
                Ok(out) => match find_project(&String::from_utf8_lossy(&out), repo) {
                    Ok(Some(id)) => Project::Ready(id),
                    Ok(None) => Project::Missing,
                    Err(why) => Project::Failed(why.into()),
                },
                Err(Ok(Some((_, out, err)))) => Project::Failed(format!(
                    "Could not list the host's projects: {}",
                    last_words(&err, &out, &[])
                )),
                Err(_) => Project::Failed("Could not list the host's projects".into()),
            };
        }
    };
    let mut args = vec!["projects", "create", "--host", host_id];
    args.extend(source);
    args.extend(["--name", repo.name(), "--json"]);
    match run(&args, limit) {
        Ok(None) => Project::Stopped,
        Ok(Some((Some(0), out, _))) => serde_json::from_slice::<serde_json::Value>(&out)
            .ok()
            .and_then(|v| v["projectId"].as_str().map(str::to_string))
            .filter(|id| is_uuid(id))
            .map_or_else(
                || {
                    Project::Failed(
                        "Paradev's CLI made the project but gave no id InstaADE knows".into(),
                    )
                },
                Project::Ready,
            ),
        Ok(Some((_, out, err))) => Project::Failed(last_words(&err, &out, &[])),
        Err(RunError::TimedOut) => {
            let minutes = limit.as_secs().div_ceil(60).max(1);
            let unit = if minutes == 1 { "minute" } else { "minutes" };
            Project::Failed(format!("It did not finish within {minutes} {unit}"))
        }
        Err(RunError::Spawn(_)) => Project::Failed("Paradev's CLI did not start".into()),
    }
}

/// Sleeps `d` in short steps, unless `stop` is set first. False when it was.
fn wait(d: Duration, stop: &AtomicBool) -> bool {
    let end = std::time::Instant::now() + d;
    while !stop.load(Ordering::SeqCst) {
        let left = end.saturating_duration_since(std::time::Instant::now());
        if left.is_zero() {
            return true;
        }
        std::thread::sleep(left.min(Duration::from_millis(20)));
    }
    false
}

/// Reads what `projects list --json` printed (Paradev 2.0.12: rows of `name`, `repo`, `path`
/// and `id`): the id of the repo's project, or None. The one in the repo's folder comes first.
/// An answer that is no list, or a project of the repo with an id not in the host's form, is an
/// error: a form InstaADE does not know never opens a project and never clones again.
fn find_project(out: &str, repo: &RepoName) -> Result<Option<String>, &'static str> {
    const UNKNOWN: &str = "Paradev's CLI listed the projects in a form InstaADE does not know";
    let value: serde_json::Value = serde_json::from_str(out).map_err(|_| UNKNOWN)?;
    let rows = value.as_array().ok_or(UNKNOWN)?;
    let of_repo: Vec<&serde_json::Value> = rows
        .iter()
        .filter(|r| {
            r["repo"]
                .as_str()
                .and_then(RepoName::from_remote)
                .is_some_and(|o| o.same(repo))
        })
        .collect();
    let folder = repo.folder();
    let row = of_repo
        .iter()
        .find(|r| r["path"].as_str() == Some(folder.as_str()))
        .or(of_repo.first());
    match row {
        None => Ok(None),
        Some(r) => r["id"]
            .as_str()
            .filter(|id| is_uuid(id))
            .map(|id| Some(id.to_string()))
            .ok_or("Paradev's CLI listed the project with an id InstaADE does not know"),
    }
}

/// Paradev's form of a host id (`host_id`): 32 lowercase hex digits.
fn plain_host_id(id: &str) -> bool {
    id.len() == 32 && id.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
}

/// The link that opens Paradev's new-workspace page with host `host_id` and its project
/// `project_id` picked (Paradev 2.0.12 reads `projectId` as text). None unless the host id is in
/// Paradev's form and the project id a UUID in lowercase hex, so nothing else reaches the link.
pub fn project_link(host_id: &str, project_id: &str) -> Option<String> {
    (plain_host_id(host_id) && is_uuid(project_id))
        .then(|| format!("{URL_SCHEME}://new-workspace?host={host_id}&projectId={project_id}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn login(port: u16) -> SshLogin<'static> {
        SshLogin {
            host: "ssh.instabox.sh",
            port,
            user: "ibssh_AbC-12_x",
            title: "dev 1",
        }
    }

    #[test]
    fn the_ssh_address_has_the_token_as_user_and_the_gateway_port() {
        assert_eq!(
            ssh_address(&login(2222)),
            "ssh://ibssh_AbC-12_x@ssh.instabox.sh:2222"
        );
        assert_eq!(
            ssh_address(&login(22)),
            "ssh://ibssh_AbC-12_x@ssh.instabox.sh"
        );
        // The title is not part of it, and odd characters cannot break out of the user.
        let odd = SshLogin {
            host: "ssh.example.test",
            port: 2222,
            user: "a@b:c/d e",
            title: "",
        };
        assert_eq!(
            ssh_address(&odd),
            "ssh://a%40b%3Ac%2Fd%20e@ssh.example.test:2222"
        );
    }

    /// Vectors from Paradev's own `hostIdFromMachineId` (source 62dc0f3), run with Bun, and
    /// checked with `openssl dgst -sha256 -hmac superset-desktop-device-id-v1`.
    #[test]
    fn the_host_id_matches_paradev() {
        assert_eq!(
            host_id("0123456789abcdef0123456789abcdef"),
            "977b9d5310b351a8e85d4a4b333d5481"
        );
        assert_eq!(
            host_id("4c4c4544004e3510804ab4c04f4e3732"),
            "e87a73da707aa033cb2cfbf0f1710dd2"
        );
    }

    #[test]
    fn the_workspace_link_picks_the_host_and_never_goes_to_the_web() {
        let link = workspace_link("0123456789abcdef0123456789abcdef");
        assert_eq!(
            link,
            "superset://new-workspace?host=977b9d5310b351a8e85d4a4b333d5481"
        );
        for l in [link.as_str(), SETUP_LINK] {
            assert!(l.starts_with("superset://"), "{l}");
            assert!(!l.contains("https:"), "{l}");
        }
        assert_eq!(SETUP_LINK, "superset://settings/hosts");
        assert_eq!(HOST.setup_link, SETUP_LINK);
    }

    // ---- the CLI adds the host ----

    /// A stand-in Paradev CLI and `ssh` in a temporary folder. Each logs its arguments to
    /// `calls`, one line per run, and the CLI logs its environment to `env`. A file in the
    /// folder changes what they do: `no-hosts-add`, `signed-out`, `add-fails`, `add-hangs`,
    /// `ssh-fails`.
    #[cfg(unix)]
    struct FakeCli {
        dir: tempfile::TempDir,
        cli: PathBuf,
        ssh: PathBuf,
    }

    #[cfg(unix)]
    impl FakeCli {
        fn new() -> FakeCli {
            let dir = tempfile::tempdir().unwrap();
            let d = dir.path().display().to_string();
            let cli = dir.path().join("superset");
            write_exe(
                &cli,
                &format!(
                    r#"#!/bin/sh
d='{d}'
{{ printf cli; for a in "$@"; do printf ' [%s]' "$a"; done; echo; }} >> "$d/calls"
env > "$d/env"
case "$1 $2" in
"hosts add")
  if [ "$3" = --help ]; then
    [ -e "$d/no-hosts-add" ] && {{ echo "Error: Unknown command: hosts" >&2; exit 1; }}
    exit 0
  fi
  [ -e "$d/add-hangs" ] && exec sleep 30
  if [ -e "$d/add-fails" ]; then
    echo "paradev hosts add $3"
    echo "Error: Could not connect to $3 over SSH." >&2
    echo "Hint: Check that ssh $3 works" >&2
    exit 1
  fi
  echo "dev 1 is ready. Pick it as the host when you create a workspace."
  exit 0;;
"auth whoami")
  [ -e "$d/signed-out" ] && {{ echo "Error: Not logged in" >&2; exit 1; }}
  echo '{{"userId":"u1","organizationId":"o1"}}'
  exit 0;;
"workspaces create")
  if [ "$3" = --help ]; then
    echo "Usage: paradev workspaces create [options]"
    [ -e "$d/no-sessions" ] || echo "  --session  Create a project-less session"
    exit 0
  fi
  if [ -e "$d/no-git-identity" ]; then
    echo 'Error: Git user is not configured. Run: git config --global user.name "Your Name" && git config --global user.email "you@example.com"' >&2
    exit 1
  fi
  [ -e "$d/create-fails" ] && {{ echo "Error: The host refused the session." >&2; exit 1; }}
  echo '{{"workspace":{{"id":"7d0c5a2e-1b3f-4c6d-9e8a-2f4b6c8d0e1a","name":"dev 1","type":"session"}},"url":"superset://v2-workspace/7d0c5a2e-1b3f-4c6d-9e8a-2f4b6c8d0e1a"}}'
  exit 0;;
"workspaces list")
  if [ -e "$d/list-fails" ]; then
    rm -f "$d/list-fails-once" 2>/dev/null
    echo "Error: Host is offline" >&2
    exit 1
  fi
  if [ -e "$d/list-fails-once" ]; then
    rm -f "$d/list-fails-once"
    echo "Error: Host is offline" >&2
    exit 1
  fi
  if [ -e "$d/list.json" ]; then cat "$d/list.json"; else echo '[]'; fi
  exit 0;;
"projects create")
  if [ "$3" = --help ]; then
    echo "Usage: paradev projects create [options]"
    [ -e "$d/no-projects" ] && exit 0
    echo "  --clone <string>       Git remote URL to clone (requires --parent-dir)"
    echo "  --parent-dir <string>  Parent directory the cloned repo lands in"
    echo "  --import <string>      Existing local repo path on the target host"
    exit 0
  fi
  [ -e "$d/project-hangs" ] && exec sleep 30
  if [ -e "$d/project-fails" ]; then
    echo "Cloning into '/data/home/Hello-World'..."
    echo "Error: fatal: repository 'https://github.com/octocat/Hello-World.git/' not found" >&2
    exit 1
  fi
  if [ -e "$d/project-bad-id" ]; then
    echo '{{"projectId":"superset://evil","repoPath":"/data/home/Hello-World","created":true}}'
    exit 0
  fi
  echo '{{"projectId":"f2755cf1-1654-4a5b-928c-4d55cc93b399","repoPath":"/data/home/Hello-World","created":true}}'
  exit 0;;
"projects list")
  if [ -e "$d/projects-offline-once" ]; then
    rm -f "$d/projects-offline-once"
    echo "Error: Host is offline" >&2
    exit 1
  fi
  [ -e "$d/projects-offline" ] && {{ echo "Error: Host is offline" >&2; exit 1; }}
  if [ -e "$d/projects.json" ]; then cat "$d/projects.json"; else echo '[]'; fi
  exit 0;;
esac
exit 2
"#
                ),
            );
            let ssh = dir.path().join("ssh");
            write_exe(
                &ssh,
                &format!(
                    r#"#!/bin/sh
d='{d}'
{{ printf ssh; for a in "$@"; do printf ' [%s]' "$a"; done; echo; }} >> "$d/calls"
if [ -e "$d/ssh-fails" ]; then
  echo "ibssh_AbC-12_x@ssh.instabox.sh: Host key verification failed." >&2
  exit 255
fi
"#
                ),
            );
            FakeCli { dir, cli, ssh }
        }

        fn set(&self, flag: &str) {
            std::fs::write(self.dir.path().join(flag), "").unwrap();
        }

        fn calls(&self) -> Vec<String> {
            std::fs::read_to_string(self.dir.path().join("calls"))
                .unwrap_or_default()
                .lines()
                .map(str::to_string)
                .collect()
        }

        fn add(&self, login: &SshLogin<'_>, times: CliTimes) -> (HostAdded, Option<usize>) {
            let at = std::cell::Cell::new(None);
            let added = add_host_with(
                &self.cli,
                &self.ssh,
                login,
                &|| {
                    assert_eq!(at.get(), None, "started once");
                    at.set(Some(self.calls().len()));
                },
                times,
            );
            (added, at.get())
        }
    }

    #[cfg(unix)]
    const QUICK: CliTimes = CliTimes {
        check: Duration::from_secs(10),
        ssh: Duration::from_secs(10),
        add: Duration::from_secs(10),
        host: Duration::from_secs(10),
        retry: Duration::from_millis(50),
    };

    // ---- the sandbox's session ----

    #[cfg(unix)]
    const HOST_ID: &str = "f09c1ebb86bef61c062afc3cb4dc2325";

    /// A row of `workspaces list --json`, in the form Paradev 2.0.12 printed it for a host.
    #[cfg(unix)]
    fn row(id: &str, name: &str, kind: &str, project: Option<&str>, at: &str) -> serde_json::Value {
        serde_json::json!({
            "id": id, "name": name, "type": kind, "projectId": project,
            "projectName": project.map_or("session", |_| "repo"), "branch": "main",
            "hostId": HOST_ID, "createdAt": at, "archivedAt": null,
            "url": format!("superset://v2-workspace/{id}"),
            "webUrl": format!("https://app.paradev.com/workspaces/{id}"),
        })
    }

    /// A workspace id in the form the host gives, numbered `n`.
    #[cfg(unix)]
    fn uuid(n: u8) -> &'static str {
        const IDS: [&str; 9] = [
            "00000000-0000-4000-8000-000000000000",
            "00000000-0000-4000-8000-000000000001",
            "00000000-0000-4000-8000-000000000002",
            "00000000-0000-4000-8000-000000000003",
            "00000000-0000-4000-8000-000000000004",
            "00000000-0000-4000-8000-000000000005",
            "00000000-0000-4000-8000-000000000006",
            "00000000-0000-4000-8000-000000000007",
            "00000000-0000-4000-8000-000000000008",
        ];
        IDS[n as usize]
    }

    #[cfg(unix)]
    impl FakeCli {
        fn list(&self, rows: serde_json::Value) {
            std::fs::write(self.dir.path().join("list.json"), rows.to_string()).unwrap();
        }

        fn session(&self, name: &str) -> HostSession {
            open_session_with(&self.cli, HOST_ID, name, QUICK)
        }
    }

    #[cfg(unix)]
    #[test]
    fn the_sandbox_session_is_found_by_its_name_or_made() {
        let fake = FakeCli::new();
        let list = format!("cli [workspaces] [list] [--host] [{HOST_ID}] [--json]");
        // The host's own sessions, a project workspace and an archived session of the same
        // name, the newest row, do not count.
        let mut archived = row(
            uuid(3),
            "dev 1",
            "session",
            None,
            "2026-11-30T23:00:00.000Z",
        );
        archived["archivedAt"] = "2026-11-30T23:30:00.000Z".into();
        archived["archiveReason"] = "user".into();
        fake.list(serde_json::json!([
            row(
                uuid(1),
                "first-prompt",
                "session",
                None,
                "2026-11-30T21:04:23.996Z"
            ),
            row(
                uuid(2),
                "dev 1",
                "worktree",
                Some("p1"),
                "2026-11-30T22:00:00.000Z"
            ),
            archived.clone(),
        ]));
        assert_eq!(
            fake.session("dev 1"),
            HostSession::Ready {
                link: "superset://v2-workspace/7d0c5a2e-1b3f-4c6d-9e8a-2f4b6c8d0e1a".into(),
                created: true
            }
        );
        assert_eq!(
            fake.calls(),
            [
                "cli [workspaces] [create] [--help]".to_string(),
                "cli [auth] [whoami] [--json]".to_string(),
                list.clone(),
                format!(
                    "cli [workspaces] [create] [--host] [{HOST_ID}] [--session] [--name] [dev 1] [--json]"
                ),
            ]
        );
        // Once it is there, it is found, the newest of the same name, and nothing is made.
        let fake = FakeCli::new();
        fake.list(serde_json::json!([
            row(
                uuid(4),
                "dev 1",
                "session",
                None,
                "2026-11-01T10:00:00.000Z"
            ),
            row(
                uuid(5),
                "dev 1",
                "session",
                None,
                "2026-11-30T10:00:00.000Z"
            ),
            row(
                uuid(2),
                "dev 1",
                "worktree",
                Some("p1"),
                "2026-12-01T10:00:00.000Z"
            ),
        ]));
        assert_eq!(
            fake.session(" dev 1 "),
            HostSession::Ready {
                link: format!("superset://v2-workspace/{}", uuid(5)),
                created: false
            }
        );
        assert_eq!(fake.calls().last().unwrap(), &list);
        // The archived one alone is no session either.
        assert_eq!(
            find_session(&serde_json::json!([archived]).to_string(), "dev 1"),
            Ok(None)
        );
        // A host that does not say the type: a row with no project is a session. Its url
        // does not matter: the link is made from the id.
        let fake = FakeCli::new();
        let mut untyped = row(
            uuid(6),
            "dev 1",
            "session",
            None,
            "2026-11-30T10:00:00.000Z",
        );
        untyped.as_object_mut().unwrap().remove("type");
        untyped["url"] = serde_json::Value::Null;
        fake.list(serde_json::json!([untyped]));
        assert_eq!(
            fake.session("dev 1"),
            HostSession::Ready {
                link: format!("superset://v2-workspace/{}", uuid(6)),
                created: false
            }
        );
    }

    /// A row counts as not archived only when its `archivedAt` is there and null. A session of
    /// the sandbox's name without the field is a form InstaADE does not know: it is neither
    /// opened nor made again.
    #[cfg(unix)]
    #[test]
    fn a_session_without_archived_at_is_no_known_session() {
        let mut bare = row(
            uuid(7),
            "dev 1",
            "session",
            None,
            "2026-11-30T10:00:00.000Z",
        );
        bare.as_object_mut().unwrap().remove("archivedAt");
        let list = |rows: serde_json::Value| find_session(&rows.to_string(), "dev 1");
        assert!(list(serde_json::json!([bare.clone()])).is_err());
        // Next to a good row of the same name, too.
        let good = row(
            uuid(8),
            "dev 1",
            "session",
            None,
            "2026-11-01T10:00:00.000Z",
        );
        assert!(list(serde_json::json!([good.clone(), bare.clone()])).is_err());
        assert_eq!(
            list(serde_json::json!([good])),
            Ok(Some(format!("superset://v2-workspace/{}", uuid(8))))
        );
        // A row of another name without it does not matter.
        let mut other = bare.clone();
        other["name"] = "first-prompt".into();
        assert_eq!(list(serde_json::json!([other])), Ok(None));
        // Through the CLI: it fails, and makes nothing.
        let fake = FakeCli::new();
        fake.list(serde_json::json!([bare]));
        assert!(matches!(fake.session("dev 1"), HostSession::Failed(_)));
        assert!(!fake.calls().iter().any(|c| c.contains("[--session]")));
    }

    #[cfg(unix)]
    #[test]
    fn a_session_is_not_tried_without_a_cli_that_can() {
        let fake = FakeCli::new();
        let none = fake.dir.path().join("none");
        assert!(matches!(
            open_session_with(&none, HOST_ID, "dev 1", QUICK),
            HostSession::NotTried(_)
        ));
        assert!(matches!(
            open_session(fake.dir.path(), HOST_ID, "dev 1"),
            HostSession::NotTried(_)
        ));
        for (name, host) in [
            ("", HOST_ID),
            ("dev 1", ""),
            ("dev 1", "--json"),
            ("dev 1", "a b"),
        ] {
            assert!(matches!(
                open_session_with(&fake.cli, host, name, QUICK),
                HostSession::NotTried(_)
            ));
        }
        assert!(fake.calls().is_empty());
        fake.set("no-sessions");
        assert_eq!(
            fake.session("dev 1"),
            HostSession::NotTried("Paradev's CLI has no sessions")
        );
        let fake = FakeCli::new();
        fake.set("signed-out");
        assert_eq!(
            fake.session("dev 1"),
            HostSession::NotTried("Paradev's CLI is not signed in")
        );
        assert_eq!(
            fake.calls(),
            [
                "cli [workspaces] [create] [--help]",
                "cli [auth] [whoami] [--json]"
            ]
        );
    }

    #[cfg(unix)]
    #[test]
    fn a_session_the_host_cannot_make_says_why() {
        // No git name or email on the sandbox.
        let fake = FakeCli::new();
        fake.set("no-git-identity");
        assert_eq!(fake.session("dev 1"), HostSession::NoGitIdentity);
        for said in [
            "Error: Git user is not configured. Run: git config --global user.name x",
            "fatal: empty ident name (for <dev@box>) not allowed",
            "*** Please tell me who you are.",
        ] {
            assert!(lacks_git_identity(said), "{said}");
        }
        assert!(!lacks_git_identity("Error: The host refused the session."));
        // Another failure.
        let fake = FakeCli::new();
        fake.set("create-fails");
        assert_eq!(
            fake.session("dev 1"),
            HostSession::Failed("The host refused the session".into())
        );
        // A list in a form InstaADE does not know makes no second session.
        let fake = FakeCli::new();
        std::fs::write(fake.dir.path().join("list.json"), r#"{"workspaces":[]}"#).unwrap();
        assert!(matches!(fake.session("dev 1"), HostSession::Failed(_)));
        assert!(!fake.calls().iter().any(|c| c.contains("[--session]")));
        // A host that just woke is asked again, and one that stays offline fails.
        let fake = FakeCli::new();
        fake.set("list-fails-once");
        assert!(matches!(
            fake.session("dev 1"),
            HostSession::Ready { created: true, .. }
        ));
        let fake = FakeCli::new();
        fake.set("list-fails");
        let short = CliTimes {
            host: Duration::from_millis(400),
            ..QUICK
        };
        assert_eq!(
            open_session_with(&fake.cli, HOST_ID, "dev 1", short),
            HostSession::Failed("Could not list the host's workspaces: Host is offline".into())
        );
        assert!(!fake.calls().iter().any(|c| c.contains("[--session]")));
    }

    #[test]
    fn a_session_link_is_made_from_its_id_only() {
        const ID: &str = "a331cbbf-65ea-4a7d-a3be-5325400003e3";
        let link = |v: serde_json::Value| session_link(&v);
        let want = format!("superset://v2-workspace/{ID}");
        assert_eq!(link(serde_json::json!({"id": ID})), Some(want.clone()));
        // The row's own url never opens, whatever it holds, also another superset:// link.
        for url in [
            "superset://settings/hosts",
            "superset://v2-workspace/other",
            "superset://evil.test/v2-workspace/x",
            "https://evil.test/x",
            "file:///etc",
        ] {
            assert_eq!(
                link(serde_json::json!({"id": ID, "url": url})),
                Some(want.clone()),
                "{url}"
            );
            assert_eq!(link(serde_json::json!({"url": url})), None, "{url}");
        }
        // Only a UUID in lowercase hex is an id.
        for id in [
            "",
            "abc-1",
            "../x",
            "a331cbbf-65ea-4a7d-a3be-5325400003e",
            "a331cbbf-65ea-4a7d-a3be-5325400003e33",
            "A331CBBF-65EA-4A7D-A3BE-5325400003E3",
            "a331cbbf-65ea-4a7d-a3be-5325400003eg",
            "a331cbbf65ea-4a7d-a3be-5325400003e3-",
            "a331cbbf-65ea-4a7d-a3be-5325400003e3/../x",
            "a331cbbf-65ea-4a7d-a3be-5325400003e3?x=1",
        ] {
            assert_eq!(link(serde_json::json!({"id": id})), None, "{id}");
        }
        assert_eq!(link(serde_json::json!({"id": 7})), None);
    }

    // ---- a GitHub repo as a project on the host ----

    #[cfg(unix)]
    const PROJECT_ID: &str = "f2755cf1-1654-4a5b-928c-4d55cc93b399";

    /// A row of `projects list --json`, in the form Paradev 2.0.12 printed it for a host.
    #[cfg(unix)]
    fn project_row(id: &str, repo: &str, path: &str) -> serde_json::Value {
        let name = path.rsplit('/').next().unwrap();
        serde_json::json!({"name": name, "repo": repo, "path": path, "id": id})
    }

    #[cfg(unix)]
    impl FakeCli {
        fn projects(&self, rows: serde_json::Value) {
            std::fs::write(self.dir.path().join("projects.json"), rows.to_string()).unwrap();
        }

        fn project(&self, ask: ProjectAsk) -> Project {
            let repo = RepoName::parse("octocat/Hello-World").unwrap();
            project_with(
                &self.cli,
                HOST_ID,
                &repo,
                ask,
                QUICK,
                Duration::from_secs(10),
                &AtomicBool::new(false),
            )
        }
    }

    #[cfg(unix)]
    fn checks() -> Vec<String> {
        vec![
            "cli [projects] [create] [--help]".to_string(),
            "cli [auth] [whoami] [--json]".to_string(),
        ]
    }

    #[cfg(unix)]
    #[test]
    fn a_repo_s_project_is_found_by_its_repo_in_its_folder_first() {
        let fake = FakeCli::new();
        let list = format!("cli [projects] [list] [--host] [{HOST_ID}] [--json]");
        // The rows Paradev's test host listed, and none of the repo.
        fake.projects(serde_json::json!([
            project_row(
                "453c81b0-34ad-4a26-b3e9-a44a29cb6459",
                "https://github.com/InsForge/insforge-templates",
                "/data/home/paradev-demo/insforge-templates"
            ),
            project_row(
                uuid(1),
                "https://github.com/octocat/Hello-World-2",
                "/data/home/Hello-World-2"
            ),
        ]));
        assert_eq!(fake.project(ProjectAsk::Find), Project::Missing);
        let mut want = checks();
        want.push(list.clone());
        assert_eq!(fake.calls(), want);
        // The repo's project elsewhere, in another case, and in its own folder: its own
        // folder's wins.
        fake.projects(serde_json::json!([
            project_row(
                uuid(2),
                "https://github.com/OctoCat/hello-world",
                "/data/home/paradev-demo/hello-world"
            ),
            project_row(
                uuid(3),
                "https://github.com/octocat/Hello-World",
                "/data/home/Hello-World"
            ),
        ]));
        assert_eq!(
            fake.project(ProjectAsk::Find),
            Project::Ready(uuid(3).into())
        );
        // Elsewhere only: that one opens, and nothing clones.
        fake.projects(serde_json::json!([project_row(
            uuid(2),
            "git@github.com:octocat/Hello-World.git",
            "/data/home/paradev-demo/hello-world"
        )]));
        assert_eq!(
            fake.project(ProjectAsk::Find),
            Project::Ready(uuid(2).into())
        );
        assert!(
            !fake.calls().iter().any(|c| c.contains("[create] [--host]")),
            "{:?}",
            fake.calls()
        );
        // A project of the repo with an id not in the host's form, or an answer that is no
        // list, opens nothing.
        fake.projects(serde_json::json!([project_row(
            "superset://evil",
            "https://github.com/octocat/Hello-World",
            "/data/home/Hello-World"
        )]));
        assert_eq!(
            fake.project(ProjectAsk::Find),
            Project::Failed(
                "Paradev's CLI listed the project with an id InstaADE does not know".into()
            )
        );
        fake.projects(serde_json::json!({"projects": []}));
        assert_eq!(
            fake.project(ProjectAsk::Find),
            Project::Failed(
                "Paradev's CLI listed the projects in a form InstaADE does not know".into()
            )
        );
    }

    #[cfg(unix)]
    #[test]
    fn a_host_that_just_woke_is_asked_for_its_projects_again() {
        let fake = FakeCli::new();
        fake.set("projects-offline-once");
        assert_eq!(fake.project(ProjectAsk::Find), Project::Missing);
        let lists = fake
            .calls()
            .iter()
            .filter(|c| c.contains("[projects] [list]"))
            .count();
        assert_eq!(lists, 2);
        // One that stays offline says why once the time is up.
        let fake = FakeCli::new();
        fake.set("projects-offline");
        let quick = CliTimes {
            host: Duration::from_millis(300),
            ..QUICK
        };
        let repo = RepoName::parse("octocat/Hello-World").unwrap();
        let got = project_with(
            &fake.cli,
            HOST_ID,
            &repo,
            ProjectAsk::Find,
            quick,
            Duration::from_secs(10),
            &AtomicBool::new(false),
        );
        assert_eq!(
            got,
            Project::Failed("Could not list the host's projects: Host is offline".into())
        );
    }

    #[cfg(unix)]
    #[test]
    fn a_repo_clones_or_imports_into_data_home_by_its_name() {
        let fake = FakeCli::new();
        assert_eq!(
            fake.project(ProjectAsk::Clone),
            Project::Ready(PROJECT_ID.into())
        );
        let mut want = checks();
        want.push(format!(
            "cli [projects] [create] [--host] [{HOST_ID}] [--clone] [https://github.com/octocat/Hello-World.git] [--parent-dir] [/data/home] [--name] [Hello-World] [--json]"
        ));
        assert_eq!(fake.calls(), want);
        let fake = FakeCli::new();
        assert_eq!(
            fake.project(ProjectAsk::Import),
            Project::Ready(PROJECT_ID.into())
        );
        let mut want = checks();
        want.push(format!(
            "cli [projects] [create] [--host] [{HOST_ID}] [--import] [/data/home/Hello-World] [--name] [Hello-World] [--json]"
        ));
        assert_eq!(fake.calls(), want);
        // The bare environment of the other calls.
        let env = std::fs::read_to_string(fake.dir.path().join("env")).unwrap();
        assert!(
            env.lines().any(|l| l == format!("PATH={CLI_PATH}")),
            "{env}"
        );
    }

    #[cfg(unix)]
    #[test]
    fn a_project_is_not_tried_without_a_cli_that_can() {
        let none = tempfile::tempdir().unwrap();
        let repo = RepoName::parse("octocat/Hello-World").unwrap();
        let stop = AtomicBool::new(false);
        let got = project_with(
            &none.path().join("superset"),
            HOST_ID,
            &repo,
            ProjectAsk::Clone,
            QUICK,
            Duration::from_secs(10),
            &stop,
        );
        assert_eq!(got, Project::NotTried("the Paradev app has no CLI"));
        for (flag, want) in [
            (
                "no-projects",
                "Paradev's CLI cannot clone or import a project",
            ),
            ("signed-out", "Paradev's CLI is not signed in"),
        ] {
            let fake = FakeCli::new();
            fake.set(flag);
            assert_eq!(
                fake.project(ProjectAsk::Clone),
                Project::NotTried(want),
                "{flag}"
            );
            assert!(
                !fake.calls().iter().any(|c| c.contains("[--host]")),
                "{flag}: {:?}",
                fake.calls()
            );
        }
        // A host id not in Paradev's form reaches no CLI.
        let fake = FakeCli::new();
        for host in ["", "F09C1EBB86BEF61C062AFC3CB4DC2325", "f09c1ebb", "--help"] {
            let got = project_with(
                &fake.cli,
                host,
                &repo,
                ProjectAsk::Find,
                QUICK,
                Duration::from_secs(10),
                &stop,
            );
            assert_eq!(got, Project::NotTried("the host id is not plain"), "{host}");
        }
        assert!(fake.calls().is_empty());
    }

    /// The repo step shows only when the CLI can bring a repo: the same checks as a clone,
    /// which only read and reach no host.
    #[cfg(unix)]
    #[test]
    fn the_cli_is_ready_for_a_repo_only_with_its_commands_and_signed_in() {
        let none = tempfile::tempdir().unwrap();
        assert_eq!(
            projects_ready_with(&none.path().join("superset"), QUICK),
            Err("the Paradev app has no CLI")
        );
        let fake = FakeCli::new();
        assert_eq!(projects_ready_with(&fake.cli, QUICK), Ok(()));
        assert_eq!(fake.calls(), checks());
        for (flag, want) in [
            (
                "no-projects",
                "Paradev's CLI cannot clone or import a project",
            ),
            ("signed-out", "Paradev's CLI is not signed in"),
        ] {
            let fake = FakeCli::new();
            fake.set(flag);
            assert_eq!(projects_ready_with(&fake.cli, QUICK), Err(want), "{flag}");
            assert!(
                !fake.calls().iter().any(|c| c.contains("[--host]")),
                "{flag}: {:?}",
                fake.calls()
            );
        }
    }

    #[cfg(unix)]
    #[test]
    fn a_failed_slow_or_odd_clone_says_why() {
        let fake = FakeCli::new();
        fake.set("project-fails");
        assert_eq!(
            fake.project(ProjectAsk::Clone),
            Project::Failed(
                "fatal: repository 'https://github.com/octocat/Hello-World.git/' not found".into()
            )
        );
        let fake = FakeCli::new();
        fake.set("project-bad-id");
        assert_eq!(
            fake.project(ProjectAsk::Clone),
            Project::Failed("Paradev's CLI made the project but gave no id InstaADE knows".into())
        );
        let fake = FakeCli::new();
        fake.set("project-hangs");
        let repo = RepoName::parse("octocat/Hello-World").unwrap();
        let start = std::time::Instant::now();
        let got = project_with(
            &fake.cli,
            HOST_ID,
            &repo,
            ProjectAsk::Clone,
            QUICK,
            Duration::from_millis(300),
            &AtomicBool::new(false),
        );
        assert_eq!(
            got,
            Project::Failed("It did not finish within 1 minute".into())
        );
        assert!(start.elapsed() < Duration::from_secs(5));
        assert_eq!(PROJECT_LIMIT, Duration::from_secs(600));
    }

    #[cfg(unix)]
    #[test]
    fn cancel_kills_the_cli_while_it_clones() {
        let fake = FakeCli::new();
        fake.set("project-hangs");
        let repo = RepoName::parse("octocat/Hello-World").unwrap();
        let stop = std::sync::Arc::new(AtomicBool::new(false));
        let flag = stop.clone();
        std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(300));
            flag.store(true, Ordering::SeqCst);
        });
        let start = std::time::Instant::now();
        let got = project_with(
            &fake.cli,
            HOST_ID,
            &repo,
            ProjectAsk::Clone,
            QUICK,
            Duration::from_secs(30),
            &stop,
        );
        assert_eq!(got, Project::Stopped);
        assert!(start.elapsed() < Duration::from_secs(5));
        // Set before the CLI runs, it runs nothing past its first check.
        let fake = FakeCli::new();
        let got = project_with(
            &fake.cli,
            HOST_ID,
            &repo,
            ProjectAsk::Find,
            QUICK,
            Duration::from_secs(10),
            &AtomicBool::new(true),
        );
        assert_eq!(got, Project::Stopped);
        assert!(
            !fake.calls().iter().any(|c| c.contains("[--host]")),
            "{:?}",
            fake.calls()
        );
    }

    const PROJECT_ID_FORM: &str = "f2755cf1-1654-4a5b-928c-4d55cc93b399";

    #[test]
    fn a_project_link_picks_the_host_and_the_project_and_nothing_else() {
        assert_eq!(
            project_link(
                "f09c1ebb86bef61c062afc3cb4dc2325",
                "f2755cf1-1654-4a5b-928c-4d55cc93b399"
            )
            .as_deref(),
            Some(
                "superset://new-workspace?host=f09c1ebb86bef61c062afc3cb4dc2325&projectId=f2755cf1-1654-4a5b-928c-4d55cc93b399"
            )
        );
        for (host, project) in [
            (
                "f09c1ebb86bef61c062afc3cb4dc2325",
                "f2755cf1-1654-4a5b-928c-4d55cc93b399&x=1",
            ),
            (
                "f09c1ebb86bef61c062afc3cb4dc2325",
                "F2755CF1-1654-4A5B-928C-4D55CC93B399",
            ),
            ("f09c1ebb86bef61c062afc3cb4dc2325", "../settings"),
            ("f09c1ebb86bef61c062afc3cb4dc2325", ""),
            ("evil&projectId=x", "f2755cf1-1654-4a5b-928c-4d55cc93b399"),
            ("", "f2755cf1-1654-4a5b-928c-4d55cc93b399"),
        ] {
            assert_eq!(project_link(host, project), None, "{host} {project}");
        }
        let link = HOST.projects.unwrap().link;
        assert_eq!(
            link("f09c1ebb86bef61c062afc3cb4dc2325", PROJECT_ID_FORM),
            project_link("f09c1ebb86bef61c062afc3cb4dc2325", PROJECT_ID_FORM)
        );
        assert!(link("f09c1ebb86bef61c062afc3cb4dc2325", "x").is_none());
    }

    #[cfg(unix)]
    #[test]
    fn the_cli_adds_the_host_after_it_checks_its_command_and_sign_in() {
        let fake = FakeCli::new();
        let (added, started) = fake.add(&login(2222), QUICK);
        assert_eq!(added, HostAdded::Added);
        assert_eq!(
            fake.calls(),
            [
                "cli [hosts] [add] [--help]",
                "cli [auth] [whoami] [--json]",
                "ssh [-o] [StrictHostKeyChecking=accept-new] [-o] [BatchMode=yes] [-o] [ConnectTimeout=20] [-o] [LogLevel=ERROR] [-T] [-p] [2222] [ibssh_AbC-12_x@ssh.instabox.sh] [true]",
                "cli [hosts] [add] [ssh://ibssh_AbC-12_x@ssh.instabox.sh:2222] [--yes] [--name] [dev 1]",
            ]
        );
        // The sandbox is reached only after both checks.
        assert_eq!(started, Some(2));
        // A bare environment: HOME and the short PATH, and what sh sets by itself.
        let env = std::fs::read_to_string(fake.dir.path().join("env")).unwrap();
        assert!(
            env.lines().any(|l| l == format!("PATH={CLI_PATH}")),
            "{env}"
        );
        for (name, _) in env.lines().filter_map(|l| l.split_once('=')) {
            assert!(
                ["HOME", "PATH", "PWD", "SHLVL", "_", "OLDPWD"].contains(&name),
                "{name} reached the CLI"
            );
        }
        // A sandbox without a name gets the name Paradev gives it.
        let fake = FakeCli::new();
        let unnamed = SshLogin {
            title: " ",
            ..login(22)
        };
        assert_eq!(fake.add(&unnamed, QUICK).0, HostAdded::Added);
        assert_eq!(
            fake.calls().last().unwrap(),
            "cli [hosts] [add] [ssh://ibssh_AbC-12_x@ssh.instabox.sh] [--yes]"
        );
    }

    #[cfg(unix)]
    #[test]
    fn nothing_reaches_the_sandbox_when_the_cli_cannot_add_the_host() {
        // No CLI in the bundle, as in an older Paradev.
        let fake = FakeCli::new();
        let none = fake.dir.path().join("none");
        let added = add_host_with(&none, &fake.ssh, &login(2222), &|| panic!(), QUICK);
        assert!(matches!(added, HostAdded::NotTried(_)), "{added:?}");
        assert!(fake.calls().is_empty());
        assert!(matches!(
            add_host(fake.dir.path(), &login(2222), &|| panic!()),
            HostAdded::NotTried(_)
        ));
        // A CLI without hosts add.
        fake.set("no-hosts-add");
        let (added, started) = fake.add(&login(2222), QUICK);
        assert_eq!(
            added,
            HostAdded::NotTried("Paradev's CLI cannot add a host")
        );
        assert_eq!((fake.calls().len(), started), (1, None));
        // A CLI that is not signed in: InstaADE does not sign it in.
        let fake = FakeCli::new();
        fake.set("signed-out");
        let (added, started) = fake.add(&login(2222), QUICK);
        assert_eq!(added, HostAdded::NotTried("Paradev's CLI is not signed in"));
        assert_eq!(
            fake.calls(),
            ["cli [hosts] [add] [--help]", "cli [auth] [whoami] [--json]"]
        );
        assert_eq!(started, None);
        // A login that could read as an option or hold shell syntax is never passed on.
        let fake = FakeCli::new();
        for odd in ["-oProxyCommand=x", "a b", "a;b"] {
            let bad = SshLogin {
                user: odd,
                ..login(2222)
            };
            assert!(matches!(fake.add(&bad, QUICK).0, HostAdded::NotTried(_)));
        }
        assert!(fake.calls().is_empty());
    }

    #[cfg(unix)]
    #[test]
    fn a_failure_says_why_without_the_token() {
        let fake = FakeCli::new();
        fake.set("add-fails");
        let (added, started) = fake.add(&login(2222), QUICK);
        assert_eq!(
            added,
            HostAdded::Failed("Could not connect to the sandbox over SSH".into())
        );
        assert_eq!(started, Some(2));
        // The first login fails: the CLI does not run.
        let fake = FakeCli::new();
        fake.set("ssh-fails");
        let (added, _) = fake.add(&login(2222), QUICK);
        assert_eq!(
            added,
            HostAdded::Failed(
                "Could not log in to the sandbox over SSH: ***@ssh.instabox.sh: Host key verification failed"
                    .into()
            )
        );
        assert!(fake.calls().last().unwrap().starts_with("ssh "));
        // A CLI that hangs is cut off at its limit.
        let fake = FakeCli::new();
        fake.set("add-hangs");
        let started = std::time::Instant::now();
        let (added, _) = fake.add(
            &login(2222),
            CliTimes {
                add: Duration::from_millis(300),
                ..QUICK
            },
        );
        assert_eq!(
            added,
            HostAdded::Failed("It did not finish within 1 minute".into())
        );
        assert!(started.elapsed() < Duration::from_secs(10));
        assert_eq!(CLI_TIMES.add, Duration::from_secs(300));
    }

    /// The CLI of each installed Paradev, under either name, where InstaADE looks for it, has
    /// `hosts add`. Only `--help` runs: nothing is signed in, added or opened.
    #[cfg(target_os = "macos")]
    #[test]
    fn the_installed_paradev_cli_has_hosts_add() {
        for b in BUNDLES {
            let cli = Path::new("/Applications").join(b).join(CLI_IN_BUNDLE);
            if cli.is_file() {
                assert!(
                    succeeds(&cli, &["hosts", "add", "--help"], CLI_TIMES.check),
                    "{}",
                    cli.display()
                );
            }
        }
    }

    #[test]
    fn last_words_take_the_error_line_without_secrets() {
        let address = "ssh://ibssh_a%40b@ssh.instabox.sh:2222";
        let secrets = [address, "ibssh_a@b"];
        let say = |err: &str, out: &str| last_words(err.as_bytes(), out.as_bytes(), &secrets);
        assert_eq!(
            say(
                &format!("Error: Signing in on {address} failed.\nHint: {address} said: no.\n"),
                &format!("paradev hosts add {address}\n")
            ),
            "Signing in on the sandbox failed"
        );
        // No Error line: the last line, with the token in either form taken out.
        assert_eq!(
            say("ssh: ibssh_a@b@host refused\nibssh_a%40b again\n", ""),
            "*** again"
        );
        assert_eq!(say("", ""), "It exited with an error");
        let long = format!("Error: {}", "x".repeat(300));
        let said = say(&long, "");
        assert_eq!(said.chars().count(), 201);
        assert!(said.ends_with('…'));
    }

    #[test]
    fn the_host_runs_only_when_systemd_says_active() {
        let id = "5f0c3a9e7b2d4e61a8c0f9d3b7e2a14e";
        let out = |service: &str| format!("service={service}\nmachineid={id}\n");
        let on = parse_host(&out("active"));
        assert!(on.running);
        assert_eq!(on.machine_id.as_deref(), Some(id));
        for state in ["inactive", "activating", "failed", "unknown", ""] {
            assert!(!parse_host(&out(state)).running, "{state}");
        }
        assert!(!parse_host("").running);
        assert_eq!(parse_host("").machine_id, None);
    }

    #[test]
    fn only_a_machine_id_paradev_accepts_counts() {
        let id = |m: &str| parse_host(&format!("service=active\nmachineid={m}\n")).machine_id;
        assert_eq!(
            id(" 5f0c3a9e7b2d4e61a8c0f9d3b7e2a14e \r").as_deref(),
            Some("5f0c3a9e7b2d4e61a8c0f9d3b7e2a14e"),
            "trimmed, as Paradev reads it"
        );
        for bad in [
            "",
            "uninitialized",
            "5F0C3A9E7B2D4E61A8C0F9D3B7E2A14C",
            "5f0c3a9e7b2d4e61a8c0f9d3b7e2a14",
            "5f0c3a9e7b2d4e61a8c0f9d3b7e2a14e0",
            "5f0c3a9e7b2d4e61a8c0f9d3b7e2a14g",
        ] {
            assert_eq!(id(bad), None, "{bad}");
        }
    }

    #[cfg(unix)]
    #[test]
    fn the_host_script_is_valid_sh() {
        let st = std::process::Command::new("/bin/sh")
            .arg("-n")
            .arg("-c")
            .arg(HOST_SCRIPT)
            .status()
            .unwrap();
        assert!(st.success());
        assert!(HOST_SCRIPT.contains("systemctl --user is-active superset-host"));
    }

    /// A signature check that passes or fails without running codesign.
    fn signed(ok: bool) -> impl Fn(&Path) -> bool {
        move |_| ok
    }

    #[test]
    fn finds_the_real_app_and_skips_lookalikes() {
        let system = tempfile::tempdir().unwrap();
        let user = tempfile::tempdir().unwrap();
        let dirs = [system.path().to_path_buf(), user.path().to_path_buf()];
        let real = |p: &Path| verify_with(p, signed(true));
        assert_eq!(locate_in(&dirs, real), None, "not installed");
        // A folder named Superset.app or Paradev.app without a bundle is not the app.
        for name in BUNDLES {
            std::fs::create_dir_all(user.path().join(name)).unwrap();
        }
        assert_eq!(locate_in(&dirs, real), None);
        let app = test_bundle(user.path(), BUNDLE_ID, "2.0.11", false);
        assert_eq!(locate_in(&dirs, real), Some(app.clone()), "~/Applications");
        // The Canary build in /Applications does not hide the real one.
        test_bundle(system.path(), "com.superset.desktop.canary", "2.1.0", false);
        assert_eq!(locate_in(&dirs, real), Some(app), "the Canary is skipped");
        let app = test_bundle(system.path(), BUNDLE_ID, "2.0.11", false);
        assert_eq!(locate_in(&dirs, real), Some(app), "/Applications first");
        // The right identifier without the signature counts as not installed.
        assert_eq!(locate_in(&dirs, |p| verify_with(p, signed(false))), None);
    }

    /// Paradev was Superset: a Mac can have the old Superset.app and the new Paradev.app, both
    /// with Paradev's identifier and signature. The newest is the one found, shown and opened.
    #[test]
    fn of_superset_app_and_paradev_app_the_newest_wins() {
        let system = tempfile::tempdir().unwrap();
        let user = tempfile::tempdir().unwrap();
        let dirs = [system.path().to_path_buf(), user.path().to_path_buf()];
        let real = |p: &Path| verify_with(p, signed(true));
        let old = test_bundle_named(system.path(), "Superset.app", BUNDLE_ID, "2.0.11", false);
        assert_eq!(
            locate_in(&dirs, real),
            Some(old.clone()),
            "Superset.app alone"
        );
        let new = test_bundle_named(system.path(), "Paradev.app", BUNDLE_ID, "2.0.12", true);
        assert_eq!(
            locate_in(&dirs, real),
            Some(new.clone()),
            "the newer Paradev.app"
        );
        assert_eq!(version(&new).unwrap(), "2.0.12", "the version shown");
        // Newer is by version, not by name or folder.
        let newest = test_bundle_named(user.path(), "Superset.app", BUNDLE_ID, "2.0.13", false);
        assert_eq!(locate_in(&dirs, real), Some(newest.clone()));
        // A newer copy that fails the check does not hide an older real one.
        let not = |p: &Path| p != newest && real(p);
        assert_eq!(locate_in(&dirs, not), Some(new.clone()));
        // A newer Canary is not Paradev.
        test_bundle_named(
            user.path(),
            "Paradev.app",
            "com.superset.desktop.canary",
            "3.0.0",
            false,
        );
        assert_eq!(locate_in(&dirs, real), Some(newest));
        assert_eq!(locate_in(&dirs, |p| verify_with(p, signed(false))), None);
        // The same version under both names: Paradev.app.
        let dir = tempfile::tempdir().unwrap();
        test_bundle_named(dir.path(), "Superset.app", BUNDLE_ID, "2.0.12", false);
        let new = test_bundle_named(dir.path(), "Paradev.app", BUNDLE_ID, "2.0.12", false);
        assert_eq!(locate_in(&[dir.path().to_path_buf()], real), Some(new));
    }

    #[test]
    fn only_paradev_bundle_id_and_a_good_signature_pass() {
        let dir = tempfile::tempdir().unwrap();
        let good = test_bundle(dir.path(), BUNDLE_ID, "2.0.11", true);
        assert!(verify_with(&good, signed(true)));
        assert!(!verify_with(&good, signed(false)), "a bad signature");
        let dir = tempfile::tempdir().unwrap();
        let other = test_bundle(dir.path(), "com.superset.desktop.canary", "2.0.11", false);
        let asked = std::cell::Cell::new(false);
        let check = |_: &Path| {
            asked.set(true);
            true
        };
        assert!(!verify_with(&other, check), "another identifier");
        assert!(!asked.get(), "no signature check for the wrong identifier");
        assert!(!verify_with(&dir.path().join("none.app"), signed(true)));
    }

    #[test]
    fn the_requirement_names_paradev_and_its_developer() {
        assert_eq!(BUNDLE_ID, "com.superset.desktop");
        assert!(REQUIREMENT.contains(r#"identifier "com.superset.desktop""#));
        assert!(REQUIREMENT.contains("anchor apple generic"));
        assert!(REQUIREMENT.contains(r#"certificate leaf[subject.OU] = "2HVBK29S3C""#));
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn codesign_turns_down_an_unsigned_lookalike() {
        // The real check, run on a bundle with Paradev's identifier and no code or signature.
        let dir = tempfile::tempdir().unwrap();
        let fake = test_bundle(dir.path(), BUNDLE_ID, "2.0.11", false);
        assert!(!codesign_meets_requirement(&fake));
        assert!(!verify(&fake));
    }

    /// The real check against each installed Paradev, under either name, when this Mac has one,
    /// and `locate` finds the newest. It runs codesign only; it does not open the app.
    #[cfg(target_os = "macos")]
    #[test]
    fn the_installed_paradev_passes_the_real_check() {
        let apps: Vec<PathBuf> = BUNDLES
            .iter()
            .map(|b| Path::new("/Applications").join(b))
            .filter(|app| app.join("Contents").join("Info.plist").is_file())
            .collect();
        for app in &apps {
            assert!(verify(app), "{} did not verify", app.display());
        }
        if apps.is_empty() {
            return;
        }
        let found = locate().expect("an installed Paradev");
        for app in apps {
            let newest =
                crate::ade::newest_app([found.clone(), app], |a| version(a).ok(), |_| true);
            assert_eq!(
                newest.as_ref(),
                Some(&found),
                "{} is not the newest",
                found.display()
            );
        }
    }

    #[test]
    fn reads_the_version_from_an_xml_or_binary_info_plist() {
        let dir = tempfile::tempdir().unwrap();
        let app = test_bundle(dir.path(), BUNDLE_ID, "2.0.11", false);
        assert_eq!(version(&app).unwrap(), "2.0.11");
        let dir = tempfile::tempdir().unwrap();
        let app = test_bundle(dir.path(), BUNDLE_ID, "2.1.0-beta.1", true);
        assert_eq!(version(&app).unwrap(), "2.1.0-beta.1");
    }

    #[test]
    fn a_missing_or_odd_version_is_an_error() {
        let dir = tempfile::tempdir().unwrap();
        assert!(
            version(&dir.path().join("Paradev.app")).is_err(),
            "no bundle"
        );
        let app = test_bundle(dir.path(), BUNDLE_ID, "1.0; rm -rf /", false);
        assert!(version(&app).is_err());
    }

    #[test]
    fn locate_and_the_signature_check_are_macos_only() {
        if !cfg!(target_os = "macos") {
            assert_eq!(locate(), None);
            assert!(!codesign_meets_requirement(Path::new("Superset.app")));
        }
    }

    // ---- the probe and its install ----

    /// Ends the probe's here-document in `HOST_SCRIPT`.
    const PROBE_EOF: &str = "INSTABOX_PROBE_EOF";

    #[test]
    fn the_host_check_carries_the_probe_to_activity_d() {
        assert_eq!(PROBE.path(), "/usr/local/lib/instabox/activity.d/paradev");
        assert_eq!(
            PROBE.path(),
            format!("{}/paradev", crate::ade::ACTIVITY_DIR)
        );
        assert!(PROBE.script.starts_with("#!/usr/bin/env python3\n"));
        // The here-document holds the probe as it is, and its end marker is on its own line.
        assert!(PROBE.script.ends_with('\n'));
        assert!(!PROBE.script.contains(PROBE_EOF));
        assert!(HOST_SCRIPT.contains(&format!("<<'{PROBE_EOF}'\n{}{PROBE_EOF}\n", PROBE.script)));
        assert!(HOST_SCRIPT.contains(&format!("\n  probe={}\n", PROBE.path())));
        // A CRLF checkout (Windows) would break the script on the sandbox.
        assert!(!PROBE.script.contains('\r'));
        // The probe is written only when the host runs, and with sudo that never asks.
        let gate = HOST_SCRIPT
            .find("if [ \"$service\" = active ]; then")
            .unwrap();
        let install = HOST_SCRIPT.find("sudo -n install -m 0755").unwrap();
        assert!(gate < install);
        assert!(!HOST_SCRIPT.contains("sudo install"));
        // The output Install, Reconnect and Open read stays the last two lines.
        assert!(HOST_SCRIPT.ends_with(
            "echo \"service=$service\"\necho \"machineid=$(cat /etc/machine-id 2>/dev/null || cat /var/lib/dbus/machine-id 2>/dev/null)\""
        ));
    }

    /// Runs `HOST_SCRIPT` with `root` in place of `ACTIVITY_DIR`, a stand-in `systemctl` that
    /// reports `state`, and a stand-in `sudo` that logs its arguments and runs the command (or
    /// fails when `sudo_fails`). Returns the exit code, stdout and stderr.
    #[cfg(unix)]
    fn run_host_script(
        bin: &Path,
        root: &Path,
        log: &Path,
        state: &str,
        sudo_fails: bool,
    ) -> (Option<i32>, String, String) {
        let dir = crate::ade::ACTIVITY_DIR;
        assert_eq!(
            HOST_SCRIPT.matches(dir).count(),
            2,
            "the probe's path and its folder"
        );
        let script = HOST_SCRIPT.replace(dir, &root.display().to_string());
        let out = std::process::Command::new("/bin/sh")
            .arg("-c")
            .arg(script)
            .env("PATH", format!("{}:/usr/bin:/bin", bin.display()))
            .env("SERVICE_STATE", state)
            .env("SUDO_LOG", log)
            .env("SUDO_FAIL", if sudo_fails { "1" } else { "" })
            .output()
            .unwrap();
        (
            out.status.code(),
            String::from_utf8(out.stdout).unwrap(),
            String::from_utf8(out.stderr).unwrap(),
        )
    }

    #[cfg(unix)]
    fn write_exe(path: &Path, body: &str) {
        use std::os::unix::fs::PermissionsExt;
        std::fs::write(path, body).unwrap();
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o755)).unwrap();
    }

    #[cfg(unix)]
    #[test]
    fn the_host_check_installs_the_probe_only_once_the_host_runs() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        let bin = dir.path().join("bin");
        let root = dir.path().join("root");
        let log = dir.path().join("sudo.log");
        std::fs::create_dir_all(&bin).unwrap();
        write_exe(
            &bin.join("systemctl"),
            "#!/bin/sh\necho \"$SERVICE_STATE\"\n[ \"$SERVICE_STATE\" = active ]\n",
        );
        write_exe(
            &bin.join("sudo"),
            r#"#!/bin/sh
echo "$*" >> "$SUDO_LOG"
[ "$1" = -n ] || exit 1
shift
[ -z "$SUDO_FAIL" ] || exit 1
exec "$@"
"#,
        );
        let installed = root.join("paradev");
        let sudo_calls = || std::fs::read_to_string(&log).unwrap_or_default();

        // The host does not run (yet): nothing is written, and the output is as before.
        for state in ["inactive", "activating", "failed"] {
            let (code, out, _) = run_host_script(&bin, &root, &log, state, false);
            assert_eq!(code, Some(0));
            assert!(
                out.starts_with(&format!("service={state}\nmachineid=")),
                "{out}"
            );
            assert!(!parse_host(&out).running);
        }
        assert_eq!(sudo_calls(), "", "no sudo before the host runs");
        assert!(!installed.exists());

        // It runs: the probe goes in, executable, and the output is the same two lines.
        let (code, out, err) = run_host_script(&bin, &root, &log, "active", false);
        assert_eq!(code, Some(0), "{err}");
        assert_eq!(out.lines().count(), 2, "{out}");
        assert!(out.starts_with("service=active\nmachineid="), "{out}");
        assert!(parse_host(&out).running);
        assert_eq!(std::fs::read_to_string(&installed).unwrap(), PROBE.script);
        let mode = std::fs::metadata(&installed).unwrap().permissions().mode();
        assert_eq!(mode & 0o777, 0o755);
        let calls = sudo_calls();
        assert_eq!(calls.lines().count(), 2, "{calls}");
        assert!(
            calls.lines().all(|l| l.starts_with("-n install ")),
            "{calls}"
        );

        // The same probe again: nothing is written.
        run_host_script(&bin, &root, &log, "active", false);
        assert_eq!(sudo_calls(), calls, "an unchanged probe is left alone");

        // An older probe, or one that lost its mode, is replaced.
        std::fs::write(&installed, "#!/bin/sh\necho old\n").unwrap();
        run_host_script(&bin, &root, &log, "active", false);
        assert_eq!(std::fs::read_to_string(&installed).unwrap(), PROBE.script);
        std::fs::set_permissions(&installed, std::fs::Permissions::from_mode(0o644)).unwrap();
        run_host_script(&bin, &root, &log, "active", false);
        let mode = std::fs::metadata(&installed).unwrap().permissions().mode();
        assert_eq!(mode & 0o777, 0o755);

        // When sudo fails, the host check still answers, and still succeeds.
        std::fs::remove_file(&installed).unwrap();
        let (code, out, err) = run_host_script(&bin, &root, &log, "active", true);
        assert_eq!(code, Some(0));
        assert!(out.starts_with("service=active\nmachineid="), "{out}");
        assert!(parse_host(&out).running);
        assert!(err.contains("could not install the Paradev probe"), "{err}");
        assert!(!installed.exists());
    }

    // The probe, run as the guest agent runs it, against a stand-in host service.

    #[cfg(unix)]
    const TOKEN: &str = "c0ffee-host-secret-0123456789abcdef";

    /// Each request line the stand-in host got, with its Authorization header.
    #[cfg(unix)]
    type Requests = std::sync::Arc<std::sync::Mutex<Vec<(String, Option<String>)>>>;

    /// A stand-in for Paradev's host service: it answers every request with `answer` when the
    /// request carries `TOKEN`, else with 401 as the host does, and records each request in
    /// `seen`. With `redirect` set, it answers every request with a redirect there instead.
    #[cfg(unix)]
    struct FakeHost {
        port: u16,
        answer: std::sync::Arc<std::sync::Mutex<String>>,
        redirect: std::sync::Arc<std::sync::Mutex<Option<String>>>,
        seen: Requests,
    }

    #[cfg(unix)]
    impl FakeHost {
        fn start() -> FakeHost {
            use std::io::{BufRead, BufReader, Write};
            use std::sync::{Arc, Mutex};
            let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
            let port = listener.local_addr().unwrap().port();
            let answer = Arc::new(Mutex::new(String::new()));
            let redirect = Arc::new(Mutex::new(None::<String>));
            let seen = Arc::new(Mutex::new(Vec::new()));
            let (a, r, s) = (answer.clone(), redirect.clone(), seen.clone());
            std::thread::spawn(move || {
                for stream in listener.incoming() {
                    let Ok(mut stream) = stream else { continue };
                    let mut reader = BufReader::new(stream.try_clone().unwrap());
                    let mut line = String::new();
                    let _ = reader.read_line(&mut line);
                    let mut auth = None;
                    loop {
                        let mut h = String::new();
                        if reader.read_line(&mut h).unwrap_or(0) == 0 || h.trim().is_empty() {
                            break;
                        }
                        if let Some((k, v)) = h.split_once(':')
                            && k.eq_ignore_ascii_case("authorization")
                        {
                            auth = Some(v.trim().to_string());
                        }
                    }
                    let ok = auth.as_deref() == Some(format!("Bearer {TOKEN}").as_str());
                    s.lock().unwrap().push((line.trim_end().to_string(), auth));
                    if let Some(to) = r.lock().unwrap().clone() {
                        let _ = write!(
                            stream,
                            "HTTP/1.1 302 Found\r\nLocation: {to}\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
                        );
                        continue;
                    }
                    let (status, body) = if ok {
                        ("200 OK", a.lock().unwrap().clone())
                    } else {
                        (
                            "401 Unauthorized",
                            r#"{"error":{"json":{"message":"Invalid or missing authentication token.","code":-32001}}}"#
                                .to_string(),
                        )
                    };
                    let _ = write!(
                        stream,
                        "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                        body.len()
                    );
                }
            });
            FakeHost {
                port,
                answer,
                redirect,
                seen,
            }
        }

        /// Answers `terminalAgents.list` with `agents`, in the host's superjson envelope.
        fn agents(&self, agents: serde_json::Value) {
            let body = serde_json::json!({"result": {"data": {"json": agents}}});
            *self.answer.lock().unwrap() = body.to_string();
        }

        fn endpoint(&self) -> String {
            format!("http://127.0.0.1:{}", self.port)
        }
    }

    /// Writes the manifest Paradev's host writes at every start, under `home`.
    #[cfg(unix)]
    fn manifest(home: &Path, dir: &str, endpoint: &str, token: &str, pid: u32) {
        let org = "2f8e0c1a-4b7d-4e9a-9c3f-5d6b7a8e9f01";
        manifest_of(home, dir, org, endpoint, token, pid);
    }

    /// `manifest`, of the org `org`.
    #[cfg(unix)]
    fn manifest_of(home: &Path, dir: &str, org: &str, endpoint: &str, token: &str, pid: u32) {
        let path = home.join(dir).join("host").join(org);
        std::fs::create_dir_all(&path).unwrap();
        let m = serde_json::json!({
            "pid": pid,
            "endpoint": endpoint,
            "authToken": token,
            "startedAt": 1_764_000_000_000_u64,
            "organizationId": org,
        });
        std::fs::write(path.join("manifest.json"), m.to_string()).unwrap();
    }

    /// Runs the probe as instabox-guest-agent does: python3 with a cleared environment, in the
    /// home directory. Returns the exit code, stdout and stderr, and checks that neither stream
    /// holds a token. A probe still running after 20 s is killed, and its exit code is None.
    /// None without python3.
    #[cfg(unix)]
    fn run_probe(home: &Path) -> Option<(Option<i32>, String, String)> {
        use std::io::Read;
        let Ok(python) = which::which("python3") else {
            eprintln!("python3 not found: skipped");
            return None;
        };
        let probe = home.join("probe");
        std::fs::write(&probe, PROBE.script).unwrap();
        let mut child = std::process::Command::new(python)
            .arg(&probe)
            .env_clear()
            .env("HOME", home)
            .env("SHELL", "/bin/bash")
            .env("PATH", "/usr/local/bin:/usr/bin:/bin")
            .env("LANG", "C.UTF-8")
            .current_dir(home)
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::piped())
            .spawn()
            .unwrap();
        let until = std::time::Instant::now() + std::time::Duration::from_secs(20);
        let code = loop {
            if let Some(status) = child.try_wait().unwrap() {
                break status.code();
            }
            if std::time::Instant::now() > until {
                child.kill().unwrap();
                child.wait().unwrap();
                break None;
            }
            std::thread::sleep(std::time::Duration::from_millis(20));
        };
        let (mut stdout, mut stderr) = (String::new(), String::new());
        child
            .stdout
            .take()
            .unwrap()
            .read_to_string(&mut stdout)
            .unwrap();
        child
            .stderr
            .take()
            .unwrap()
            .read_to_string(&mut stderr)
            .unwrap();
        for s in [&stdout, &stderr] {
            assert!(!s.contains(TOKEN) && !s.contains("wrong-token"), "{s}");
        }
        Some((code, stdout, stderr))
    }

    /// The probe's answer: exit 0 and one JSON line of at most 4 KiB, with a reason of at most
    /// 200 characters. Read with the app's own probe reader too.
    #[cfg(unix)]
    fn answer(home: &Path) -> Option<serde_json::Value> {
        let (code, out, err) = run_probe(home)?;
        assert_eq!(code, Some(0), "{err}");
        assert_eq!(out.lines().count(), 1, "{out}");
        assert!(out.len() <= 4096);
        let v: serde_json::Value = serde_json::from_str(out.trim()).unwrap();
        assert!(v["reason"].as_str().unwrap().chars().count() <= 200);
        assert_eq!(
            crate::ade::parse_probe(&out).busy,
            v["busy"].as_bool().unwrap()
        );
        Some(v)
    }

    #[cfg(unix)]
    fn now_ms() -> i64 {
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_millis() as i64
    }

    /// An agent as `terminalAgents.list` returns it, last heard from `ago_ms` ago.
    #[cfg(unix)]
    fn agent(event: &str, ago_ms: i64) -> serde_json::Value {
        let at = now_ms() - ago_ms;
        serde_json::json!({
            "terminalId": format!("term-{event}-{ago_ms}"),
            "workspaceId": "ws-1",
            "agentId": "claude",
            "agentSessionId": "5b0e6c3e-1f7a-4d8e-9b2a-3c4d5e6f7a8b",
            "startedAt": at - 60_000,
            "lastEventAt": at,
            "lastEventType": event,
        })
    }

    #[cfg(unix)]
    const MINUTE: i64 = 60_000;

    #[cfg(unix)]
    #[test]
    fn the_probe_reads_each_agent_state() {
        let home = tempfile::tempdir().unwrap();
        let host = FakeHost::start();
        manifest(
            home.path(),
            ".paradev",
            &host.endpoint(),
            TOKEN,
            std::process::id(),
        );
        let verdict = |agents: serde_json::Value| -> Option<(bool, String)> {
            host.agents(agents);
            let v = answer(home.path())?;
            Some((
                v["busy"].as_bool().unwrap(),
                v["reason"].as_str().unwrap().to_string(),
            ))
        };
        let chat = |event: &str, ago: i64| {
            let mut a = agent(event, ago);
            a["chatSessionId"] = "chat-1".into();
            a
        };
        let Some(none) = verdict(serde_json::json!([])) else {
            return;
        };
        assert_eq!(none, (false, "no paradev agents".to_string()));
        let cases: Vec<(serde_json::Value, bool, &str)> = vec![
            // Working, and starting: busy.
            (agent("Start", 1_000), true, "1 agent busy (1 working)"),
            (agent("Attached", 1_000), true, "1 agent busy (1 starting)"),
            // Waiting on the user, or done: idle.
            (
                agent("PermissionRequest", 1_000),
                false,
                "no busy agents (1 waiting)",
            ),
            (agent("Stop", 1_000), false, "no busy agents (1 done)"),
            (agent("Failed", 1_000), false, "no busy agents (1 failed)"),
            // A state this probe does not know: busy.
            (agent("Compacting", 1_000), true, "1 agent busy (1 other)"),
            // A Start whose Stop hook was lost (an interrupt fires none) ends after 30 minutes.
            (
                agent("Start", 29 * MINUTE),
                true,
                "1 agent busy (1 working)",
            ),
            (
                agent("Start", 31 * MINUTE),
                false,
                "no busy agents (1 stale)",
            ),
            (
                agent("Compacting", 31 * MINUTE),
                false,
                "no busy agents (1 stale)",
            ),
            // An agent that never got a prompt waits for the user after 5 minutes.
            (
                agent("Attached", 4 * MINUTE),
                true,
                "1 agent busy (1 starting)",
            ),
            (
                agent("Attached", 6 * MINUTE),
                false,
                "no busy agents (1 stale)",
            ),
            (
                chat("Attached", 6 * MINUTE),
                false,
                "no busy agents (1 stale)",
            ),
            // Waiting is idle however recent or old.
            (
                agent("PermissionRequest", 7 * 60 * MINUTE),
                false,
                "no busy agents (1 waiting)",
            ),
            // A chat turn is stamped once, at its start: a long one stays busy.
            (chat("Start", 31 * MINUTE), true, "1 agent busy (1 working)"),
            (
                chat("Start", 5 * 60 * MINUTE),
                true,
                "1 agent busy (1 working)",
            ),
            (
                chat("Start", 7 * 60 * MINUTE),
                false,
                "no busy agents (1 stale)",
            ),
            (chat("Stop", 1_000), false, "no busy agents (1 done)"),
        ];
        for (a, busy, reason) in cases {
            let got = verdict(serde_json::json!([a.clone()])).unwrap();
            assert_eq!(got, (busy, reason.to_string()), "{a}");
        }

        // A subagent's hooks keep its parent's turn alive; an ended one does not.
        let mut parent = agent("Start", 40 * MINUTE);
        let sub = |ago: i64, ended: bool| {
            let at = now_ms() - ago;
            let mut s =
                serde_json::json!({"id": "sub-1", "startedAt": at - MINUTE, "lastEventAt": at});
            if ended {
                s["endedAt"] = at.into();
            }
            s
        };
        parent["subagents"] = serde_json::json!([sub(MINUTE, false)]);
        assert!(verdict(serde_json::json!([parent.clone()])).unwrap().0);
        parent["subagents"] = serde_json::json!([sub(MINUTE, true)]);
        assert!(!verdict(serde_json::json!([parent.clone()])).unwrap().0);
        parent["subagents"] = serde_json::json!([sub(35 * MINUTE, false)]);
        assert!(!verdict(serde_json::json!([parent])).unwrap().0);

        // A running subagent keeps an agent busy after its own turn ended (one sent to the
        // background), or while it waits on the user; an ended one does not.
        for (event, idle) in [
            ("Stop", "done"),
            ("PermissionRequest", "waiting"),
            ("Failed", "failed"),
        ] {
            let mut a = agent(event, 10 * MINUTE);
            a["subagents"] = serde_json::json!([sub(MINUTE, false), sub(2 * MINUTE, true)]);
            assert_eq!(
                verdict(serde_json::json!([a.clone()])).unwrap(),
                (true, "1 agent busy (1 subagent)".to_string()),
                "{event}"
            );
            a["subagents"] = serde_json::json!([sub(MINUTE, true)]);
            assert_eq!(
                verdict(serde_json::json!([a.clone()])).unwrap(),
                (false, format!("no busy agents (1 {idle})")),
                "{event}"
            );
            a["subagents"] = serde_json::json!([sub(31 * MINUTE, false)]);
            assert!(!verdict(serde_json::json!([a])).unwrap().0, "{event}");
        }

        // An agent with no event time cannot be aged: it is stale, and the others still count.
        let mut untimed = agent("Start", 1_000);
        untimed["lastEventAt"] = serde_json::Value::Null;
        assert_eq!(
            verdict(serde_json::json!([untimed.clone()])).unwrap(),
            (false, "no busy agents (1 stale)".to_string())
        );
        untimed["lastEventAt"] = "yesterday".into();
        assert_eq!(
            verdict(serde_json::json!([untimed.clone(), agent("Start", 1_000)])).unwrap(),
            (true, "1 agent busy (1 working, 1 stale)".to_string())
        );
        // A running subagent's time is enough to age it.
        untimed["subagents"] = serde_json::json!([sub(MINUTE, false)]);
        assert!(verdict(serde_json::json!([untimed])).unwrap().0);

        // An ended agent does not count.
        let mut ended = agent("Start", 1_000);
        ended["endedAt"] = now_ms().into();
        assert_eq!(
            verdict(serde_json::json!([ended])).unwrap(),
            (false, "no paradev agents".to_string())
        );

        // Several agents: busy when one is, and each state is counted.
        let all = serde_json::json!([
            agent("Stop", 1_000),
            agent("Start", 2_000),
            agent("PermissionRequest", 3_000),
            agent("Start", 4_000),
        ]);
        assert_eq!(
            verdict(all).unwrap(),
            (
                true,
                "2 agents busy (2 working, 1 waiting, 1 done)".to_string()
            )
        );

        // Every request asked for the agent list, with the manifest's token.
        let seen = host.seen.lock().unwrap();
        assert!(!seen.is_empty());
        for (line, auth) in seen.iter() {
            assert_eq!(line, "GET /trpc/terminalAgents.list HTTP/1.1");
            assert_eq!(auth.as_deref(), Some(format!("Bearer {TOKEN}").as_str()));
        }
    }

    /// `seq` is the newest event's time: it moves when a turn starts or ends, also between two
    /// readings that are both idle.
    #[cfg(unix)]
    #[test]
    fn the_probe_seq_moves_when_an_agent_starts_or_stops() {
        let home = tempfile::tempdir().unwrap();
        let host = FakeHost::start();
        manifest(
            home.path(),
            ".paradev",
            &host.endpoint(),
            TOKEN,
            std::process::id(),
        );
        let seq = |agents: serde_json::Value| -> Option<i64> {
            host.agents(agents);
            Some(answer(home.path())?["seq"].as_i64().unwrap())
        };
        let Some(empty) = seq(serde_json::json!([])) else {
            return;
        };
        assert_eq!(empty, 0);
        let mut a = agent("Stop", 10 * MINUTE);
        let before = seq(serde_json::json!([a.clone()])).unwrap();
        assert_eq!(Some(before), a["lastEventAt"].as_i64());
        // A turn started and stopped since: idle again, with a new seq.
        a["lastEventAt"] = (now_ms() - 1_000).into();
        let after = seq(serde_json::json!([a.clone(), agent("Stop", 20 * MINUTE)])).unwrap();
        assert_eq!(Some(after), a["lastEventAt"].as_i64());
        assert_ne!(before, after);
        // Busy answers carry it too.
        let busy = agent("Start", 500);
        assert_eq!(
            seq(serde_json::json!([a.clone(), busy.clone()])),
            busy["lastEventAt"].as_i64()
        );
        // A running subagent's hook moves it as well; an ended one's does not.
        let at = now_ms() - 200;
        let mut parent = agent("Start", 5 * MINUTE);
        parent["subagents"] = serde_json::json!([{"id": "s", "startedAt": at, "lastEventAt": at}]);
        assert_eq!(
            seq(serde_json::json!([a.clone(), parent.clone()])),
            Some(at)
        );
        parent["subagents"][0]["endedAt"] = at.into();
        assert_eq!(
            seq(serde_json::json!([parent.clone()])),
            parent["lastEventAt"].as_i64()
        );
    }

    #[cfg(unix)]
    #[test]
    fn the_probe_is_idle_without_a_running_host() {
        let home = tempfile::tempdir().unwrap();
        let idle = |reason: &str| {
            let Some(v) = answer(home.path()) else {
                return;
            };
            assert_eq!(v, serde_json::json!({"busy": false, "reason": reason}));
        };
        // Paradev never set this sandbox up.
        idle("no paradev host");
        // A manifest whose host process is gone.
        let mut gone = std::process::Command::new("/bin/sh")
            .arg("-c")
            .arg("exit 0")
            .spawn()
            .unwrap();
        let pid = gone.id();
        gone.wait().unwrap();
        manifest(home.path(), ".paradev", "http://127.0.0.1:9", TOKEN, pid);
        idle("paradev host not running");
        // A host process, but nothing listens at the endpoint.
        let port = std::net::TcpListener::bind("127.0.0.1:0")
            .unwrap()
            .local_addr()
            .unwrap()
            .port();
        manifest(
            home.path(),
            ".paradev",
            &format!("http://127.0.0.1:{port}"),
            TOKEN,
            std::process::id(),
        );
        idle("paradev host not running");
    }

    #[cfg(unix)]
    #[test]
    fn the_probe_finds_the_host_under_the_old_folder_once() {
        let home = tempfile::tempdir().unwrap();
        let host = FakeHost::start();
        host.agents(serde_json::json!([agent("Start", 1_000)]));
        // Before the rename the folder was ~/.superset.
        manifest(
            home.path(),
            ".superset",
            &host.endpoint(),
            TOKEN,
            std::process::id(),
        );
        let Some(v) = answer(home.path()) else {
            return;
        };
        assert_eq!(v["busy"], true);
        // Paradev moves it to ~/.paradev and leaves a link: the host is asked once.
        std::fs::rename(home.path().join(".superset"), home.path().join(".paradev")).unwrap();
        std::os::unix::fs::symlink(home.path().join(".paradev"), home.path().join(".superset"))
            .unwrap();
        host.seen.lock().unwrap().clear();
        assert_eq!(answer(home.path()).unwrap()["busy"], true);
        assert_eq!(host.seen.lock().unwrap().len(), 1);
    }

    /// A probe that cannot read the host fails, which the server counts as idle, and never
    /// prints the token: not on stdout, not in its error.
    #[cfg(unix)]
    #[test]
    fn the_probe_fails_without_printing_the_token() {
        let home = tempfile::tempdir().unwrap();
        let host = FakeHost::start();
        let fails = |what: &str| {
            let Some((code, out, err)) = run_probe(home.path()) else {
                return;
            };
            assert_eq!(code, Some(1), "{what}: {out}{err}");
            assert_eq!(out, "", "{what}");
            assert!(err.starts_with("paradev probe: "), "{what}: {err}");
        };
        // The host turns down a token that is not its own.
        manifest(
            home.path(),
            ".paradev",
            &host.endpoint(),
            "wrong-token",
            std::process::id(),
        );
        host.agents(serde_json::json!([agent("Start", 1_000)]));
        fails("a wrong token");
        assert_eq!(
            host.seen.lock().unwrap().last().unwrap().1.as_deref(),
            Some("Bearer wrong-token")
        );
        manifest(
            home.path(),
            ".paradev",
            &host.endpoint(),
            TOKEN,
            std::process::id(),
        );
        // An answer the probe does not know.
        *host.answer.lock().unwrap() = "<html>not trpc</html>".to_string();
        fails("not JSON");
        *host.answer.lock().unwrap() = r#"{"result":{"data":{"json":{"agents":[]}}}}"#.to_string();
        fails("not a list");
        // A redirect is not followed: urllib would send the token on to the new address.
        let elsewhere = FakeHost::start();
        elsewhere.agents(serde_json::json!([]));
        *host.redirect.lock().unwrap() =
            Some(format!("{}/trpc/terminalAgents.list", elsewhere.endpoint()));
        fails("a redirect");
        assert!(elsewhere.seen.lock().unwrap().is_empty());
        *host.redirect.lock().unwrap() = None;
        // The token goes only to this machine: an endpoint elsewhere is never called.
        let asked = host.seen.lock().unwrap().len();
        for endpoint in [
            "https://127.0.0.1:1".to_string(),
            "http://relay.example.com:4879".to_string(),
            format!("http://127.0.0.1.example.com:{}", host.port),
            "http://127.0.0.1".to_string(),
        ] {
            manifest(
                home.path(),
                ".paradev",
                &endpoint,
                TOKEN,
                std::process::id(),
            );
            fails(&endpoint);
        }
        assert_eq!(host.seen.lock().unwrap().len(), asked);
    }

    /// Hosts that never answer cannot run the probe past its 5 s: it stops asking at its
    /// deadline and answers with what the hosts before them said.
    #[cfg(unix)]
    #[test]
    fn the_probe_stops_asking_hosts_at_its_deadline() {
        let home = tempfile::tempdir().unwrap();
        let host = FakeHost::start();
        host.agents(serde_json::json!([agent("Start", 1_000)]));
        manifest_of(
            home.path(),
            ".paradev",
            "a-org",
            &host.endpoint(),
            TOKEN,
            std::process::id(),
        );
        // Three hosts that take the connection and never answer (no one accepts it).
        let hung: Vec<std::net::TcpListener> = (0..3)
            .map(|_| std::net::TcpListener::bind("127.0.0.1:0").unwrap())
            .collect();
        for (i, l) in hung.iter().enumerate() {
            let endpoint = format!("http://127.0.0.1:{}", l.local_addr().unwrap().port());
            let org = format!("b-org-{i}");
            manifest_of(
                home.path(),
                ".paradev",
                &org,
                &endpoint,
                TOKEN,
                std::process::id(),
            );
        }
        // Whether a host was asked: its listener holds the connection the probe made.
        let asked = |l: &std::net::TcpListener| {
            l.set_nonblocking(true).unwrap();
            let got = l.accept().is_ok();
            while l.accept().is_ok() {}
            got
        };
        let Some(v) = answer(home.path()) else {
            return;
        };
        assert_eq!(v["busy"], true, "{v}");
        // Each hung host costs up to 2 s, and the probe asks no host once 4 s have passed
        // since it started: the first is asked, the last never is. Without the deadline,
        // the three would take 6 s and the guest agent would stop the probe at 5.
        assert!(asked(&hung[0]));
        assert!(!asked(&hung[2]), "a host asked after the deadline");
        // With nothing busy, the hosts that did not answer make it a failure (idle).
        host.agents(serde_json::json!([agent("Stop", 1_000)]));
        let (code, _, err) = run_probe(home.path()).unwrap();
        assert_eq!(code, Some(1));
        assert!(err.starts_with("paradev probe: "), "{err}");
        assert!(!asked(&hung[2]));
    }

    /// A host that sends its answer a byte at a time never trips a socket timeout. The probe
    /// still gives up on it within its time for one host, and answers.
    #[cfg(unix)]
    #[test]
    fn the_probe_cuts_off_a_host_that_answers_slowly() {
        use std::io::{Read, Write};
        let home = tempfile::tempdir().unwrap();
        let host = FakeHost::start();
        host.agents(serde_json::json!([agent("Start", 1_000)]));
        let me = std::process::id();
        manifest_of(
            home.path(),
            ".paradev",
            "a-org",
            &host.endpoint(),
            TOKEN,
            me,
        );
        let drip = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = drip.local_addr().unwrap().port();
        std::thread::spawn(move || {
            for stream in drip.incoming() {
                let Ok(mut s) = stream else { continue };
                std::thread::spawn(move || {
                    let mut buf = [0u8; 4096];
                    let _ = s.read(&mut buf);
                    let head = "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: 1000000\r\n\r\n[";
                    if s.write_all(head.as_bytes()).is_err() {
                        return;
                    }
                    // A byte every 200 ms, until the probe hangs up.
                    while s.write_all(b" ").is_ok() {
                        std::thread::sleep(std::time::Duration::from_millis(200));
                    }
                });
            }
        });
        let endpoint = format!("http://127.0.0.1:{port}");
        manifest_of(home.path(), ".paradev", "b-org", &endpoint, TOKEN, me);
        let start = std::time::Instant::now();
        let Some((code, out, err)) = run_probe(home.path()) else {
            return;
        };
        assert_eq!(
            code,
            Some(0),
            "still running after {:?}: {err}",
            start.elapsed()
        );
        let v: serde_json::Value = serde_json::from_str(out.trim()).unwrap();
        assert_eq!(v["busy"], true, "{v}");
        // With nothing busy, the slow host makes it a failure (idle).
        host.agents(serde_json::json!([agent("Stop", 1_000)]));
        let (code, _, err) = run_probe(home.path()).unwrap();
        assert_eq!(code, Some(1), "{err}");
        assert!(err.contains("too slowly"), "{err}");
    }
}
