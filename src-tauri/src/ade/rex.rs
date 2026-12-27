//! Rex, Superlogical's terminal app for coding agents, on macOS. Rex runs a server on every
//! machine it works on, and the app connects to it. Over SSH, the app forwards the server's
//! socket through the user's OpenSSH config, so the server must already run there. So InstaADE
//! installs Rex on the sandbox with Rex's own install script and has it set up its server to
//! start at boot. On this computer it writes the sandbox as a host in the SSH config
//! (`ssh_config`, as for Paseo), copies `ssh://<alias>` and starts Rex. Rex keeps its remote
//! hosts in the app, and `rex hosts add` does not reach that list, so the user adds the host
//! once, under Settings, Remote Hosts, Add Remote Host. Once Rex started, its CLI has the app
//! show the sandbox's own session (`show_session`), when the user allows it to.
//! On this computer: find the real Rex app by its bundle identifier and signature, and read its
//! version from its `Info.plist`.

use anyhow::{Context, Result, bail};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use crate::ade::{Platform, SessionShown, SshHost};
use crate::process::{RunError, command, run_bounded};
use crate::repos::PARENT_DIR;

pub const ID: &str = "rex";
pub const NAME: &str = "Rex";
pub const SHORT_NAME: &str = "Rex";
/// Rex's app is for macOS 15 and later, on Apple silicon (`this_mac_runs_rex`). It also ships
/// for iOS.
pub const PLATFORMS: &[Platform] = &[Platform::MacOs];
/// The oldest macOS Rex's app runs on: its `LSMinimumSystemVersion` is 15.0, and it is built for
/// arm64 only.
pub const MIN_MACOS: u32 = 15;
pub const DOWNLOAD_URL: &str = "https://superlogical.com/rex";
/// Rex's `rex://` links open its settings, not hosts, so the app opens none.
pub const URL_SCHEME: &str = "";

pub const SSH_HOST: SshHost = SshHost {
    // InstaADE does not follow Rex's step. With Remote Control on, `session` ends it once Rex
    // shows the sandbox's session.
    watch: None,
    address: Some(address),
    setup: Some(setup_script),
    session: Some(show_session),
    link: None,
};

/// The address Rex adds the host `alias` by. It holds no token: ssh takes the login from the
/// host in the SSH config.
pub fn address(alias: &str) -> String {
    format!("ssh://{alias}")
}

// ---- this computer ----

/// True when this Mac can run Rex's app: Apple silicon, also while InstaADE itself runs under
/// Rosetta, and macOS `MIN_MACOS` or later. Read once per run. Elsewhere InstaADE does not list
/// Rex.
pub fn this_mac_runs_rex() -> bool {
    static RUNS: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *RUNS.get_or_init(|| runs_on(apple_silicon(), macos_major()))
}

/// True for a Mac with Apple silicon and macOS `MIN_MACOS` or later.
pub fn runs_on(apple_silicon: bool, macos_major: Option<u32>) -> bool {
    apple_silicon && macos_major.is_some_and(|m| m >= MIN_MACOS)
}

/// The major version of macOS, from the system's own `SystemVersion.plist`.
fn macos_major() -> Option<u32> {
    let v = plist::Value::from_file("/System/Library/CoreServices/SystemVersion.plist").ok()?;
    major_of(v.as_dictionary()?.get("ProductVersion")?.as_string()?)
}

/// The major version of a macOS version, such as 15 of `15.1.1`.
fn major_of(version: &str) -> Option<u32> {
    version.trim().split('.').next()?.parse().ok()
}

/// True on Apple silicon. `hw.optional.arm64` is 1 there, also for an Intel build of InstaADE
/// under Rosetta. Intel Macs do not have it.
#[cfg(target_os = "macos")]
fn apple_silicon() -> bool {
    let mut on: libc::c_int = 0;
    let mut size = std::mem::size_of::<libc::c_int>();
    // SAFETY: the name ends in NUL, and `on` and `size` are valid and match for the call.
    let rc = unsafe {
        libc::sysctlbyname(
            c"hw.optional.arm64".as_ptr(),
            (&mut on as *mut libc::c_int).cast(),
            &mut size,
            std::ptr::null_mut(),
            0,
        )
    };
    rc == 0 && on == 1
}

#[cfg(not(target_os = "macos"))]
fn apple_silicon() -> bool {
    false
}

const BUNDLE: &str = "Rex.app";
const VERSION_KEY: &str = "CFBundleShortVersionString";
const ID_KEY: &str = "CFBundleIdentifier";

/// The bundle identifier of the Rex app.
pub const BUNDLE_ID: &str = "com.superlogical.rex";
/// The code requirement the Rex app must meet: Rex's identifier, signed with the Developer ID of
/// Superlogical, Inc. (team AG92C3PT77). Rex reads the host with the sandbox's SSH token, so
/// only that app is started.
pub const REQUIREMENT: &str = r#"identifier "com.superlogical.rex" and anchor apple generic and certificate leaf[subject.OU] = "AG92C3PT77""#;
/// A signature check that takes longer counts as failed.
const VERIFY_TIMEOUT: Duration = Duration::from_secs(30);

/// Where Rex is: a bundle in `/Applications` or `~/Applications` that `verify` accepts. None on
/// every platform but macOS.
pub fn locate() -> Option<PathBuf> {
    if !cfg!(target_os = "macos") {
        return None;
    }
    let mut dirs = vec![PathBuf::from("/Applications")];
    dirs.extend(dirs::home_dir().map(|h| h.join("Applications")));
    locate_in(&dirs, verify)
}

/// The newest Rex bundle in `dirs` that `verify` accepts (`ade::newest_app`).
pub fn locate_in(dirs: &[PathBuf], verify: impl Fn(&Path) -> bool) -> Option<PathBuf> {
    let apps = dirs
        .iter()
        .map(|d| d.join(BUNDLE))
        .filter(|app| app.join("Contents").join("Info.plist").is_file());
    crate::ade::newest_app(apps, |app| plist_string(app, VERSION_KEY).ok(), verify)
}

/// True when the bundle at `app` is the real Rex, read from disk each time: its `Info.plist`
/// names `BUNDLE_ID`, and codesign finds its signature valid and meeting `REQUIREMENT`. Blocks
/// for a few seconds.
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

/// The version in the bundle's `Info.plist`, such as `1.0.0`.
pub fn version(app: &Path) -> Result<String> {
    let v = plist_string(app, VERSION_KEY)?;
    if !crate::ade::t3::valid_version(&v) {
        bail!("unrecognized Rex version: {v}");
    }
    Ok(v)
}

/// Test only: a bundle named Rex.app in `dir` whose `Info.plist` has `id` and `version`. It has
/// no code and no signature.
#[cfg(test)]
pub(crate) fn test_bundle(dir: &Path, id: &str, version: &str) -> PathBuf {
    let mut d = plist::Dictionary::new();
    d.insert(ID_KEY.into(), id.into());
    d.insert(VERSION_KEY.into(), version.into());
    let app = dir.join(BUNDLE);
    std::fs::create_dir_all(app.join("Contents")).unwrap();
    plist::Value::Dictionary(d)
        .to_file_xml(app.join("Contents").join("Info.plist"))
        .unwrap();
    app
}

// ---- this computer: the sandbox's session in the app ----

/// Rex's CLI in the app bundle. It reaches the Rex server here, which the app runs, and the
/// server on a host over that host's SSH.
const CLI_IN_BUNDLE: &str = "Contents/Helpers/Rex Server.rex/Contents/MacOS/rex";
/// Where the CLI finds `ssh`.
const CLI_PATH: &str = "/usr/bin:/bin:/usr/sbin:/sbin";

/// The time limits of `show_session`.
#[derive(Debug, Clone, Copy)]
pub struct CliTimes {
    /// One run of the CLI.
    pub call: Duration,
    /// How long the app has to show up as a client of the server here: it may still start.
    pub app: Duration,
    /// How long the app has to show up as a client of the sandbox's server once asked to
    /// connect: it logs in over SSH, and the server there may still start.
    pub host: Duration,
    /// How long to wait before it looks again.
    pub retry: Duration,
    /// How long it all takes at most. No run goes past it, and no run while it waits for the
    /// app goes past the end of `app` or `host`.
    pub total: Duration,
}

pub const CLI_TIMES: CliTimes = CliTimes {
    call: Duration::from_secs(20),
    app: Duration::from_secs(30),
    host: Duration::from_secs(45),
    retry: Duration::from_secs(1),
    total: Duration::from_secs(90),
};

/// Has the Rex app at `app` show the sandbox's session (`SshHost::session`). macOS only. See
/// `show_session_with`.
pub fn show_session(app: &Path, address: &str, name: &str, secret: &str) -> SessionShown {
    if !cfg!(target_os = "macos") {
        return SessionShown::NotTried("Rex's CLI is used on macOS only");
    }
    show_session_with(&app.join(CLI_IN_BUNDLE), address, name, secret, CLI_TIMES)
}

/// Has the Rex app show the sandbox's session, with the CLI at `cli`. The app acts on the CLI's
/// requests only while Remote Control is on in its settings (General). Else the CLI says so,
/// and it stops (`SessionShown::NotAllowed`). A sandbox has one session, named after it
/// (`name`):
/// 1. `client ls --json` on the server here finds the app. It is asked again until
///    `CliTimes::app` passes, as the app may still start.
/// 2. `hosts list --json` lists the hosts the app keeps. Without one at `address`, the app shows
///    its form to add a host (`client.host.add`), where the user pastes the copied address
///    (`SessionShown::AddHost`).
/// 3. Else the app connects to the host by its label (`client.host.connect`). An app that is
///    connected says the action is not available, and it goes on.
/// 4. `-S <label> client ls --json` finds the app among the clients of the sandbox's server, by
///    the app's label here. It is asked again until `CliTimes::host` passes.
/// 5. `-S <label> session ls --json` finds the session named `name`. Without one, `-S <label>
///    new <name> -c /data/home --json` makes it.
/// 6. `-S <label> -C <client> do session.select` has the app show it. The request goes through
///    the sandbox's server: through the server here, the app does not find the session.
///
/// It stops at 1 or 4 when more than one app matches, such as Rex on two Macs with the same
/// name, both connected to the sandbox: it does not guess which one is this Mac's.
///
/// Every run has `--autostart=false`, so it never starts a server here, and the bare
/// environment of `bare`. It all ends within `CliTimes::total`. `secret`, the token in the
/// sandbox's SSH login, is taken out of all a run prints before any of it is read (`redact`):
/// an ssh error can name the login, and the CLI may pass it on.
pub fn show_session_with(
    cli: &Path,
    address: &str,
    name: &str,
    secret: &str,
    times: CliTimes,
) -> SessionShown {
    let name = name.trim();
    if !cli.is_file() {
        return SessionShown::NotTried("the Rex app has no CLI");
    }
    // The name is the label argument of `rex new`: one that starts with "-" would be a flag.
    if name.is_empty() || name.starts_with('-') {
        return SessionShown::NotTried("the sandbox has no plain name");
    }
    let end = Instant::now() + times.total;
    // One run, for `times.call` at most and never past `until`.
    let run = |args: &[&str], until: Instant| {
        let limit = until
            .saturating_duration_since(Instant::now())
            .min(times.call);
        if limit.is_zero() {
            return Err(RunError::TimedOut);
        }
        let mut cmd = command(cli);
        cmd.arg("--autostart=false").args(args);
        bare(&mut cmd);
        run_bounded(cmd, limit)
            .map(|(code, out, err)| (code, redact(out, secret), redact(err, secret)))
    };
    let until = end.min(Instant::now() + times.app);
    let app = match again(until, times.retry, || {
        json_of(run(&["client", "ls", "--json"], until))
            .ok()
            .and_then(|v| app_client(&v, None))
    }) {
        Some(Ok(app)) => app,
        Some(Err(())) => {
            return SessionShown::Failed("More than one Rex app is connected here".into());
        }
        None => return SessionShown::NotTried("the Rex app does not answer"),
    };
    let hosts = match json_of(run(&["hosts", "list", "--json"], end)) {
        Ok(v) => v,
        Err(why) => return SessionShown::Failed(format!("Could not list Rex's hosts: {why}")),
    };
    let Some(host) = find_host(&hosts, address) else {
        return match act(run(&["-C", &app.id, "do", "client.host.add"], end)) {
            Acted::Done => SessionShown::AddHost,
            Acted::NotAllowed => SessionShown::NotAllowed,
            Acted::Failed(why) => SessionShown::Failed(why),
        };
    };
    let Some(label) = host["label"].as_str().filter(|l| plain_label(l)) else {
        return SessionShown::Failed(
            "Rex lists the host with a label InstaADE does not use".into(),
        );
    };
    let connect = format!("host={label}");
    let connected = act(run(
        &["-C", &app.id, "do", "client.host.connect", &connect],
        end,
    ));
    if connected == Acted::NotAllowed {
        return SessionShown::NotAllowed;
    }
    let until = end.min(Instant::now() + times.host);
    let there = match again(until, times.retry, || {
        json_of(run(&["-S", label, "client", "ls", "--json"], until))
            .ok()
            .and_then(|v| app_client(&v, app.label.as_deref()))
    }) {
        Some(Ok(there)) => there,
        Some(Err(())) => {
            return SessionShown::Failed(
                "More than one Rex app with this Mac's name is connected to the sandbox".into(),
            );
        }
        None => return SessionShown::Failed("Rex did not connect to the sandbox".into()),
    };
    let sessions = match json_of(run(&["-S", label, "session", "ls", "--json"], end)) {
        Ok(v) => v,
        Err(why) => {
            return SessionShown::Failed(format!("Could not list the sandbox's sessions: {why}"));
        }
    };
    let (session, created) = match named_session(&sessions, name) {
        Err(why) => return SessionShown::Failed(why.into()),
        Ok(Some(id)) => (id, false),
        Ok(None) => {
            let made = json_of(run(
                &["-S", label, "new", name, "-c", PARENT_DIR, "--json"],
                end,
            ));
            match made.map(|v| plain_id(&v["session_id"], "session:")) {
                Ok(Some(id)) => (id, true),
                Ok(None) => {
                    return SessionShown::Failed("Rex made the session but gave no id".into());
                }
                Err(why) => {
                    return SessionShown::Failed(format!("Could not make the session: {why}"));
                }
            }
        }
    };
    let select = format!("session_id={session}");
    match act(run(
        &[
            "-S",
            label,
            "-C",
            &there.id,
            "do",
            "session.select",
            &select,
        ],
        end,
    )) {
        Acted::Done => SessionShown::Shown { created },
        Acted::NotAllowed => SessionShown::NotAllowed,
        Acted::Failed(why) => SessionShown::Failed(why),
    }
}

/// Asks `f` until it answers or `until` comes, `retry` apart. It never asks again past `until`.
fn again<T>(until: Instant, retry: Duration, mut f: impl FnMut() -> Option<T>) -> Option<T> {
    loop {
        if let Some(v) = f() {
            return Some(v);
        }
        if Instant::now() + retry >= until {
            return None;
        }
        std::thread::sleep(retry);
    }
}

/// The Rex app as a client of a server.
struct AppClient {
    id: String,
    /// The name the app gives itself there, such as the computer's name.
    label: Option<String>,
}

/// The Rex app among the clients `client ls --json` printed: the one connected client of kind
/// `app`, with the label `label` when that is given. None: none, or one with an id that is not
/// plain. Err: more than one, which it does not choose from.
fn app_client(v: &serde_json::Value, label: Option<&str>) -> Option<Result<AppClient, ()>> {
    let mut apps = v["clients"]
        .as_array()?
        .iter()
        .filter(|c| c["info"]["kind"].as_str() == Some("app"))
        .filter(|c| {
            c["connection_state"]
                .as_str()
                .is_none_or(|s| s == "connected")
        })
        .filter(|c| label.is_none_or(|l| c["info"]["label"].as_str() == Some(l)));
    let c = apps.next()?;
    if apps.next().is_some() {
        return Some(Err(()));
    }
    let id = plain_id(&c["client_id"], "client:")?;
    let label = c["info"]["label"].as_str().map(str::to_string);
    Some(Ok(AppClient { id, label }))
}

/// The host `hosts list --json` lists at `address`, the first one.
fn find_host<'a>(v: &'a serde_json::Value, address: &str) -> Option<&'a serde_json::Value> {
    v["hosts"].as_array()?.iter().map(|h| &h["host"]).find(|h| {
        h["endpoints"]
            .as_array()
            .is_some_and(|e| e.iter().any(|e| e.as_str() == Some(address)))
    })
}

/// A host label the CLI takes as one argument and reads as a label: not empty, no flag, no
/// control character.
fn plain_label(label: &str) -> bool {
    !label.is_empty() && !label.starts_with('-') && !label.chars().any(char::is_control)
}

/// The id of the first session named `name` that `session ls --json` printed. An answer with
/// no list of sessions is an error, so a form InstaADE does not know never makes a second one.
fn named_session(v: &serde_json::Value, name: &str) -> Result<Option<String>, &'static str> {
    let sessions = v["sessions"]
        .as_array()
        .ok_or("Rex listed the sessions in a form InstaADE does not know")?;
    Ok(sessions
        .iter()
        .filter(|s| s["label"].as_str() == Some(name))
        .find_map(|s| plain_id(&s["session_id"], "session:")))
}

/// A Rex id with its kind, such as `session:01a23992-209d-…`, when it has `prefix` and only
/// letters, digits and dashes after it.
fn plain_id(v: &serde_json::Value, prefix: &str) -> Option<String> {
    let id = v.as_str()?;
    let rest = id.strip_prefix(prefix)?;
    let plain = !rest.is_empty() && rest.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-');
    plain.then(|| id.to_string())
}

/// What a run of the CLI printed, read as JSON, or why not.
fn json_of(r: Result<crate::process::Captured, RunError>) -> Result<serde_json::Value, String> {
    match r {
        Ok((Some(0), out, _)) => serde_json::from_slice(&out)
            .map_err(|_| "Rex's CLI answered in a form InstaADE does not know".to_string()),
        Ok((_, out, err)) => Err(last_words(&err, &out)),
        Err(RunError::TimedOut) => Err("Rex's CLI did not answer in time".into()),
        Err(RunError::Spawn(_)) => Err("Rex's CLI did not start".into()),
    }
}

/// What `rex do` did with an action for the app.
#[derive(Debug, PartialEq, Eq)]
enum Acted {
    Done,
    /// The app takes no actions: Remote Control is off.
    NotAllowed,
    Failed(String),
}

/// Reads a run of `rex do`. The CLI says `Error: ` when the app did not act. Rex 1.0 says
/// "Rex.app is not accepting actions. Turn on Remote Control in its Settings under General."
/// while Remote Control is off.
fn act(r: Result<crate::process::Captured, RunError>) -> Acted {
    match r {
        Ok((code, out, err)) => {
            let said = format!(
                "{}\n{}",
                String::from_utf8_lossy(&out),
                String::from_utf8_lossy(&err)
            );
            if said.contains("Remote Control") {
                Acted::NotAllowed
            } else if code == Some(0) && !said.lines().any(|l| l.trim().starts_with("Error: ")) {
                Acted::Done
            } else {
                Acted::Failed(last_words(&err, &out))
            }
        }
        Err(RunError::TimedOut) => Acted::Failed("Rex did not act in time".into()),
        Err(RunError::Spawn(_)) => Acted::Failed("Rex's CLI did not start".into()),
    }
}

/// What a failed run said, in a line for the log: the CLI's own `Error: ` line, else the last
/// line it printed, cut to 200 characters.
fn last_words(stderr: &[u8], stdout: &[u8]) -> String {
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
        .unwrap_or("It exited with an error")
        .trim_end_matches('.');
    let mut out: String = line.chars().take(200).collect();
    if out.chars().count() < line.chars().count() {
        out.push('…');
    }
    out
}

/// `bytes` with `secret` as `***`. An ssh error can name the login, whose user is the token.
fn redact(bytes: Vec<u8>, secret: &str) -> Vec<u8> {
    if secret.is_empty() || !bytes.windows(secret.len()).any(|w| w == secret.as_bytes()) {
        return bytes;
    }
    String::from_utf8_lossy(&bytes)
        .replace(secret, "***")
        .into_bytes()
}

/// Gives `cmd` only `HOME` and `CLI_PATH`, so nothing of InstaADE's own environment reaches
/// the CLI. ssh reads the host from the SSH config under `HOME`.
fn bare(cmd: &mut std::process::Command) {
    cmd.env_clear();
    if let Some(home) = dirs::home_dir() {
        cmd.env("HOME", home);
    }
    cmd.env("PATH", CLI_PATH);
}

// ---- the sandbox ----

/// Installs Rex on the sandbox when it has none, then sets up its server and waits until it
/// answers. Rex's install script, run with `--user`, puts the newest Rex of its channel in
/// `~/.local/bin` and needs no sudo. `rex server install` enables `rex.socket`, a systemd user
/// unit that starts the server when a client connects, and turns on lingering, so the socket
/// listens from boot, with no login. Running it again is safe, and a server with sessions
/// keeps running, so Reconnect never ends an agent. A Rex the sandbox already has stays as it
/// is. The download stops after 60 s, the install script after 5 minutes and the server setup
/// after 60 s. Then the server has 30 s in all to answer: each try stops after 5 s, or sooner
/// when the 30 s end, and `rex version` stops after 5 s. A command that ignores the stop is
/// killed 10 s later (2 s for the server's tries and `rex version`). A failure prints the last
/// lines of what failed and one short line.
pub const SETUP_SCRIPT: &str = r#"set -eu
export PATH="$HOME/.local/bin:/usr/local/bin:/usr/bin:/bin"
export XDG_RUNTIME_DIR="${XDG_RUNTIME_DIR:-/run/user/$(id -u)}"
tmp="$(mktemp -d)"
trap 'rm -rf "$tmp"' EXIT
if ! command -v rex >/dev/null 2>&1; then
  if ! curl -fsSL --max-time 60 https://pkgs.superlogical.com/rex/install.sh -o "$tmp/install.sh"; then
    echo "Could not download Rex's install script." >&2
    exit 1
  fi
  rc=0
  timeout -k 10 300 sh "$tmp/install.sh" --user </dev/null >"$tmp/log" 2>&1 || rc=$?
  if [ "$rc" -ne 0 ]; then
    tail -n 3 "$tmp/log" >&2
    if [ "$rc" -eq 124 ]; then
      echo "Rex's install script did not finish in 5 minutes." >&2
    else
      echo "Rex's install script failed." >&2
    fi
    exit 1
  fi
fi
rc=0
timeout -k 10 60 rex server install </dev/null >"$tmp/log" 2>&1 || rc=$?
if [ "$rc" -ne 0 ]; then
  tail -n 3 "$tmp/log" >&2
  echo "Rex could not set up its server." >&2
  exit 1
fi
end=$(( $(date +%s) + 30 ))
while :; do
  left=$(( end - $(date +%s) ))
  if [ "$left" -le 0 ]; then
    break
  fi
  if [ "$left" -gt 5 ]; then
    left=5
  fi
  if timeout -k 2 "$left" rex --autostart=false session ls >/dev/null 2>&1; then
    timeout -k 2 5 rex version | head -n 1
    exit 0
  fi
  sleep 1
done
echo "The Rex server did not start." >&2
exit 1
"#;

/// The setup (`SshHost::setup`). Rex's install script has no version to pin, so the desktop
/// version does not apply: the sandbox gets the newest Rex of its channel.
pub fn setup_script(_desktop_version: &str) -> String {
    SETUP_SCRIPT.to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn signed(ok: bool) -> impl Fn(&Path) -> bool {
        move |_| ok
    }

    #[test]
    fn the_address_names_only_the_host() {
        assert_eq!(address("instabox-dev-1"), "ssh://instabox-dev-1");
        assert_eq!(SSH_HOST.address.map(|a| a("x")).as_deref(), Some("ssh://x"));
        assert!(SSH_HOST.watch.is_none());
        assert_eq!(
            SSH_HOST.setup.map(|s| s("1.0.0")),
            Some(SETUP_SCRIPT.into())
        );
    }

    #[test]
    fn finds_the_newest_real_app_and_skips_lookalikes() {
        let system = tempfile::tempdir().unwrap();
        let user = tempfile::tempdir().unwrap();
        let dirs = [system.path().to_path_buf(), user.path().to_path_buf()];
        let real = |p: &Path| verify_with(p, signed(true));
        assert_eq!(locate_in(&dirs, real), None, "not installed");
        std::fs::create_dir_all(user.path().join(BUNDLE)).unwrap();
        assert_eq!(locate_in(&dirs, real), None, "a folder is not the app");
        let app = test_bundle(user.path(), BUNDLE_ID, "1.0.0");
        assert_eq!(locate_in(&dirs, real), Some(app.clone()), "~/Applications");
        test_bundle(system.path(), "com.superlogical.rex.dev", "9.9.9");
        assert_eq!(
            locate_in(&dirs, real),
            Some(app),
            "the lookalike is skipped"
        );
        let app = test_bundle(system.path(), BUNDLE_ID, "1.0.0");
        assert_eq!(locate_in(&dirs, real), Some(app), "/Applications first");
        // An older copy in /Applications does not hide a newer one in ~/Applications.
        test_bundle(system.path(), BUNDLE_ID, "0.9.0");
        assert_eq!(locate_in(&dirs, real), Some(user.path().join(BUNDLE)));
        assert_eq!(locate_in(&dirs, |p| verify_with(p, signed(false))), None);
    }

    #[test]
    fn only_rex_bundle_id_and_a_good_signature_pass() {
        let dir = tempfile::tempdir().unwrap();
        let good = test_bundle(dir.path(), BUNDLE_ID, "1.0.0");
        assert!(verify_with(&good, signed(true)));
        assert!(!verify_with(&good, signed(false)), "a bad signature");
        let dir = tempfile::tempdir().unwrap();
        let other = test_bundle(dir.path(), "com.superlogical.rex.evil", "1.0.0");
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
    fn the_requirement_names_rex_and_its_developer() {
        assert!(REQUIREMENT.contains(r#"identifier "com.superlogical.rex""#));
        assert!(REQUIREMENT.contains("anchor apple generic"));
        assert!(REQUIREMENT.contains(r#"certificate leaf[subject.OU] = "AG92C3PT77""#));
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn codesign_turns_down_an_unsigned_lookalike() {
        let dir = tempfile::tempdir().unwrap();
        let fake = test_bundle(dir.path(), BUNDLE_ID, "1.0.0");
        assert!(!codesign_meets_requirement(&fake));
        assert!(!verify(&fake));
    }

    /// The real check against the installed Rex, when this Mac has it. It runs codesign only;
    /// it does not open the app.
    #[cfg(target_os = "macos")]
    #[test]
    fn the_installed_rex_passes_the_real_check() {
        let app = Path::new("/Applications/Rex.app");
        if app.join("Contents").join("Info.plist").is_file() {
            assert!(verify(app), "{} did not verify", app.display());
            assert!(version(app).is_ok());
        }
    }

    #[test]
    fn reads_the_version_from_the_bundle() {
        let dir = tempfile::tempdir().unwrap();
        let app = test_bundle(dir.path(), BUNDLE_ID, "1.0.0");
        assert_eq!(version(&app).unwrap(), "1.0.0");
        let dir = tempfile::tempdir().unwrap();
        let app = test_bundle(dir.path(), BUNDLE_ID, "1.0; rm -rf /");
        assert!(version(&app).is_err());
        assert!(version(&dir.path().join("none.app")).is_err());
    }

    #[test]
    fn locate_and_the_signature_check_need_macos() {
        if !cfg!(target_os = "macos") {
            assert!(!codesign_meets_requirement(Path::new("Rex.app")));
            assert_eq!(locate(), None);
        }
    }

    #[test]
    fn rex_runs_only_on_apple_silicon_with_macos_15_or_later() {
        assert!(runs_on(true, Some(15)));
        assert!(runs_on(true, Some(26)));
        assert!(!runs_on(true, Some(14)), "macOS 14");
        assert!(!runs_on(false, Some(26)), "an Intel Mac");
        assert!(
            !runs_on(true, None),
            "a macOS version InstaADE could not read"
        );
        assert_eq!(major_of("15.1.1"), Some(15));
        assert_eq!(major_of("26.0\n"), Some(26));
        assert_eq!(major_of("14"), Some(14));
        assert_eq!(major_of(""), None);
        assert_eq!(major_of("x.1"), None);
        if !cfg!(target_os = "macos") {
            assert!(!this_mac_runs_rex());
        }
    }

    /// On a Mac, the check reads this Mac: the chip from `sysctl` and the version from `sw_vers`.
    #[cfg(target_os = "macos")]
    #[test]
    fn this_mac_is_read_as_the_system_tools_see_it() {
        let read = |cmd: &str, args: &[&str]| {
            let out = std::process::Command::new(cmd).args(args).output().unwrap();
            String::from_utf8(out.stdout).unwrap().trim().to_string()
        };
        // `-i`: an Intel Mac has no such name, and prints nothing.
        let arm = read("/usr/sbin/sysctl", &["-in", "hw.optional.arm64"]) == "1";
        let major = major_of(&read("/usr/bin/sw_vers", &["-productVersion"]));
        assert_eq!(apple_silicon(), arm);
        assert_eq!(macos_major(), major);
        assert_eq!(this_mac_runs_rex(), runs_on(arm, major));
    }

    #[test]
    fn the_setup_installs_for_the_user_and_sets_up_the_server() {
        let s = setup_script("1.0.0");
        for want in [
            "https://pkgs.superlogical.com/rex/install.sh",
            "timeout -k 10 300 sh \"$tmp/install.sh\" --user </dev/null",
            "timeout -k 10 60 rex server install </dev/null",
            "timeout -k 2 \"$left\" rex --autostart=false session ls",
            "timeout -k 2 5 rex version",
            "export XDG_RUNTIME_DIR=",
        ] {
            assert!(s.contains(want), "missing {want}");
        }
        // Rex installs for the user: no sudo, and a running server is never restarted.
        assert!(!s.contains("sudo"));
        assert!(!s.contains("restart"));
        assert!(!s.contains("server stop"));
    }

    #[cfg(unix)]
    #[test]
    fn the_setup_is_valid_sh() {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("setup.sh");
        std::fs::write(&p, SETUP_SCRIPT).unwrap();
        let st = std::process::Command::new("/bin/sh")
            .arg("-n")
            .arg(&p)
            .status()
            .unwrap();
        assert!(st.success());
    }

    /// What `run_setup` saw: its exit code, stdout, stderr, the calls the stand-ins logged and
    /// the seconds that passed on the stand-in clock.
    #[cfg(unix)]
    struct SetupRun {
        code: i32,
        out: String,
        err: String,
        log: String,
        took: u64,
    }

    /// How the stand-in Rex server answers `rex --autostart=false session ls`.
    #[cfg(unix)]
    #[derive(Clone, Copy, PartialEq)]
    enum Server {
        Answers,
        /// Fails at once.
        Refuses,
        /// Never answers, and ignores the stop until it is killed.
        Hangs,
        /// Answers, but `rex version` never ends.
        VersionHangs,
    }

    /// Runs the setup with `sh`, on stand-ins for `curl`, `rex`, `timeout`, `sleep` and `date`
    /// that log their arguments. `rex` is on the PATH when `installed`; else the install script,
    /// which `curl` fetches, adds it to `~/.local/bin`. `download` and `install` say whether
    /// those succeed, and `server` how the server answers. Time is a stand-in clock: `sleep N`
    /// adds N seconds, and a command that hangs adds its whole limit and kill-after under
    /// `timeout`. Every other command takes no time.
    #[cfg(unix)]
    fn run_setup(installed: bool, download: bool, install: bool, server: Server) -> SetupRun {
        use std::os::unix::fs::PermissionsExt;
        let home = tempfile::tempdir().unwrap();
        let bin = tempfile::tempdir().unwrap();
        let log = home.path().join("log");
        let local = home.path().join(".local/bin");
        let exe = |p: &Path, body: &str| {
            std::fs::create_dir_all(p.parent().unwrap()).unwrap();
            std::fs::write(p, body).unwrap();
            std::fs::set_permissions(p, std::fs::Permissions::from_mode(0o755)).unwrap();
        };
        let clock = home.path().join("clock");
        std::fs::write(&clock, "1000\n").unwrap();
        // A stand-in that hangs exits 124 at once, and `timeout` charges the time it would take.
        let session = match server {
            Server::Answers | Server::VersionHangs => "exit 0",
            Server::Refuses => "exit 1",
            Server::Hangs => "exit 124",
        };
        let version = if server == Server::VersionHangs {
            "exit 124"
        } else {
            "echo 'rex 1.0.0-preview.1'; echo 'commit: abc'"
        };
        let rex = format!(
            "#!/bin/sh\necho \"rex $*\" >> '{log}'\n\
             case \"$1 $2\" in\n\
               'version ') {version};;\n\
               '--autostart=false session') {session};;\n\
             esac\nexit 0\n",
            log = log.display()
        );
        if installed {
            exe(&bin.path().join("rex"), &rex);
        }
        // The install script that curl downloads: it puts rex in ~/.local/bin, as --user does.
        let script = format!(
            "echo \"install.sh $*\" >> '{log}'\n{body}\n",
            log = log.display(),
            body = if install {
                format!(
                    "mkdir -p '{d}'; cat > '{d}/rex' <<'R'\n{rex}R\nchmod 755 '{d}/rex'",
                    d = local.display()
                )
            } else {
                "echo 'error: no glibc' >&2; exit 1".to_string()
            }
        );
        let script_file = home.path().join("install-src.sh");
        std::fs::write(&script_file, script).unwrap();
        exe(
            &bin.path().join("curl"),
            &format!(
                "#!/bin/sh\necho \"curl $*\" >> '{log}'\n[ {download} = true ] || exit 22\n\
                 while [ $# -gt 0 ]; do [ \"$1\" = -o ] && cp '{src}' \"$2\"; shift; done\n",
                log = log.display(),
                src = script_file.display()
            ),
        );
        // `timeout [-k K] N cmd...` runs cmd. When cmd hangs (124), N + K seconds pass, as for a
        // command that ignores the stop until it is killed.
        exe(
            &bin.path().join("timeout"),
            &format!(
                "#!/bin/sh\necho \"timeout $*\" >> '{log}'\nk=0\n\
                 if [ \"$1\" = -k ]; then k=$2; shift 2; fi\n\
                 n=$1; shift\nrc=0\n\"$@\" || rc=$?\n\
                 if [ \"$rc\" -eq 124 ]; then echo $(( $(cat '{c}') + n + k )) > '{c}'; fi\n\
                 exit $rc\n",
                log = log.display(),
                c = clock.display()
            ),
        );
        exe(
            &bin.path().join("sleep"),
            &format!(
                "#!/bin/sh\necho $(( $(cat '{c}') + $1 )) > '{c}'\n",
                c = clock.display()
            ),
        );
        exe(
            &bin.path().join("date"),
            &format!("#!/bin/sh\ncat '{c}'\n", c = clock.display()),
        );
        let out = std::process::Command::new("/bin/sh")
            .arg("-c")
            .arg(SETUP_SCRIPT.replace(
                "export PATH=\"$HOME/.local/bin:/usr/local/bin:/usr/bin:/bin\"",
                &format!(
                    "export PATH=\"$HOME/.local/bin:{}:/usr/bin:/bin\"",
                    bin.path().display()
                ),
            ))
            .env("HOME", home.path())
            .env_remove("XDG_RUNTIME_DIR")
            .output()
            .unwrap();
        let now: u64 = std::fs::read_to_string(&clock)
            .unwrap()
            .trim()
            .parse()
            .unwrap();
        SetupRun {
            code: out.status.code().unwrap_or(-1),
            out: String::from_utf8_lossy(&out.stdout).into(),
            err: String::from_utf8_lossy(&out.stderr).into(),
            log: std::fs::read_to_string(&log).unwrap_or_default(),
            took: now - 1000,
        }
    }

    /// The limits, in seconds, that `timeout` got for the server's tries.
    #[cfg(unix)]
    fn try_limits(log: &str) -> Vec<u64> {
        log.lines()
            .filter_map(|l| l.strip_prefix("timeout -k 2 "))
            .filter_map(|l| l.strip_suffix(" rex --autostart=false session ls"))
            .map(|n| n.parse().unwrap())
            .collect()
    }

    #[cfg(unix)]
    #[test]
    fn the_setup_installs_rex_only_when_missing_and_always_sets_up_the_server() {
        let r = run_setup(false, true, true, Server::Answers);
        assert_eq!(r.code, 0, "{} {}", r.err, r.log);
        assert!(r.log.contains("install.sh --user\n"), "{}", r.log);
        assert!(r.log.contains("rex server install\n"), "{}", r.log);
        assert_eq!(r.out, "rex 1.0.0-preview.1\n");
        let at = |n: &str| r.log.find(n).unwrap_or_else(|| panic!("missing {n}"));
        assert!(at("install.sh --user") < at("rex server install"));
        assert!(at("rex server install") < at("rex --autostart=false session ls"));

        // A Rex already there stays: nothing is downloaded, and the server is set up again.
        let r = run_setup(true, true, true, Server::Answers);
        assert_eq!(r.code, 0, "{} {}", r.err, r.log);
        assert!(!r.log.contains("curl"), "{}", r.log);
        assert!(!r.log.contains("install.sh"), "{}", r.log);
        assert!(r.log.contains("rex server install\n"), "{}", r.log);
    }

    #[cfg(unix)]
    #[test]
    fn a_failed_download_install_or_server_says_which() {
        let r = run_setup(false, false, true, Server::Answers);
        assert_ne!(r.code, 0);
        assert!(
            r.err
                .ends_with("Could not download Rex's install script.\n"),
            "{}",
            r.err
        );
        assert!(!r.log.contains("rex "), "{}", r.log);

        let r = run_setup(false, true, false, Server::Answers);
        assert_ne!(r.code, 0);
        assert!(r.err.contains("error: no glibc\n"), "{}", r.err);
        assert!(
            r.err.ends_with("Rex's install script failed.\n"),
            "{}",
            r.err
        );

        let r = run_setup(true, true, true, Server::Refuses);
        assert_ne!(r.code, 0);
        assert!(
            r.err.ends_with("The Rex server did not start.\n"),
            "{}",
            r.err
        );
        assert_eq!(r.out, "");
    }

    #[cfg(unix)]
    #[test]
    fn the_server_gets_30_s_in_all_however_its_tries_end() {
        // A server that hangs: each try stops at 5 s, or at the end of the 30 s, and is killed
        // 2 s later. The wait ends a few seconds after the 30 s, not after 30 tries of 10 s.
        let r = run_setup(true, true, true, Server::Hangs);
        assert!((30..=33).contains(&r.took), "took {} s: {}", r.took, r.log);
        assert_ne!(r.code, 0);
        assert!(
            r.err.ends_with("The Rex server did not start.\n"),
            "{}",
            r.err
        );
        let limits = try_limits(&r.log);
        assert!(!limits.is_empty() && limits.iter().all(|&n| (1..=5).contains(&n)));
        assert!(!r.log.contains("rex version"), "{}", r.log);

        // A server that fails at once is tried every second until the 30 s are up.
        let r = run_setup(true, true, true, Server::Refuses);
        assert_ne!(r.code, 0);
        assert_eq!(r.took, 30, "{}", r.log);
        assert_eq!(try_limits(&r.log).len(), 30, "{}", r.log);
    }

    #[cfg(unix)]
    #[test]
    fn a_version_that_never_ends_holds_the_setup_5_s() {
        let r = run_setup(true, true, true, Server::VersionHangs);
        assert_eq!(r.code, 0, "{} {}", r.err, r.log);
        assert_eq!(r.out, "");
        assert_eq!(r.took, 7, "5 s and 2 s to kill it: {}", r.log);
        assert!(r.log.contains("timeout -k 2 5 rex version\n"), "{}", r.log);
    }

    // ---- the sandbox's session ----

    /// The app as a client of the server here, and of the sandbox's server.
    #[cfg(unix)]
    const HERE: &str = "client:01a23984-fa97-768b-9c90-0f7e2a669994";
    #[cfg(unix)]
    const THERE: &str = "client:01a23992-0d1e-7c55-8a1b-3f2e4d5c6b7a";
    /// Rex on another Mac, connected to the same sandbox.
    #[cfg(unix)]
    const OTHER_MAC: &str = "client:01a23990-5e6f-7a8b-9c0d-1e2f3a4b5c6d";
    #[cfg(unix)]
    const SESSION: &str = "session:01a23992-aef5-73ab-903d-35eceabcc300";
    /// The session the stand-in makes.
    #[cfg(unix)]
    const MADE: &str = "session:01a23a10-59af-7007-902c-d0ca03b2cad9";
    #[cfg(unix)]
    const ADDRESS: &str = "ssh://instabox-dev-1";
    /// The token in the sandbox's SSH login.
    #[cfg(unix)]
    const TOKEN: &str = "ibssh_AbC-12_x";

    /// Short waits for the app, which still leave a stand-in run time on a busy machine: a run
    /// while it waits ends with the wait.
    #[cfg(unix)]
    const QUICK: CliTimes = CliTimes {
        call: Duration::from_secs(10),
        app: Duration::from_secs(2),
        host: Duration::from_secs(2),
        retry: Duration::from_millis(20),
        total: Duration::from_secs(10),
    };

    /// A client row of `client ls --json`, in the form Rex 1.0 prints it.
    #[cfg(unix)]
    fn client_row(id: &str, kind: &str, label: &str, at: &str) -> serde_json::Value {
        serde_json::json!({
            "client_id": id,
            "info": {"kind": kind, "platform": "macos", "name": "Rex", "label": label},
            "connected_at": at,
            "connection_state": "connected",
        })
    }

    /// `hosts list --json` with one host the app added, at `address`, in the form Rex 1.0
    /// prints it.
    #[cfg(unix)]
    fn hosts_at(address: &str) -> serde_json::Value {
        serde_json::json!({
            "home": {"label": "", "this_machine": true, "reached": true},
            "hosts": [{
                "host": {
                    "id": "host:01a23938-b967-7249-9974-91b10183cf17",
                    "label": "instabox-dev-1",
                    "endpoints": [address],
                    "added_from": "Mac",
                },
                "from": "home",
                "held": false,
            }],
            "warnings": [],
        })
    }

    /// A stand-in for Rex's CLI in a temporary folder. It logs each run's arguments to `calls`
    /// and its environment to `env`, and answers with the folder's JSON files: `here.json` and
    /// `there.json` (the clients of each server), `hosts.json` and `sessions.json`. A file in
    /// the folder changes what it does:
    /// - `rc-off`: every `do` fails as in Rex 1.0 while Remote Control is off;
    /// - `connected`: the app is connected to the sandbox. Only then does the sandbox's server
    ///   list it, and a connect is not available. A connect makes the file;
    /// - `hang`: the run it names, such as `here client ls`, never ends;
    /// - `fails`: the run it names prints the file `err` and fails, as ssh does.
    #[cfg(unix)]
    struct FakeRex {
        dir: tempfile::TempDir,
        cli: PathBuf,
    }

    #[cfg(unix)]
    impl FakeRex {
        fn new() -> FakeRex {
            use std::os::unix::fs::PermissionsExt;
            let dir = tempfile::tempdir().unwrap();
            let d = dir.path().display().to_string();
            let cli = dir.path().join("rex");
            let script = format!(
                r#"#!/bin/sh
d='{d}'
{{ printf rex; for a in "$@"; do printf ' [%s]' "$a"; done; echo; }} >> "$d/calls"
env > "$d/env"
[ "$1" = --autostart=false ] || {{ echo "Error: it would start a server here" >&2; exit 2; }}
shift
server=here
[ "$1" = -S ] && {{ server="$2"; shift 2; }}
client=
[ "$1" = -C ] && {{ client="$2"; shift 2; }}
k="$server $1 $2"
if [ -e "$d/hang" ] && [ "$(cat "$d/hang")" = "$k" ]; then exec sleep 30; fi
if [ -e "$d/fails" ] && [ "$(cat "$d/fails")" = "$k" ]; then cat "$d/err" >&2; exit 255; fi
if [ "$1" = do ] && [ -e "$d/rc-off" ]; then
  echo "Error: Rex.app is not accepting actions. Turn on Remote Control in its Settings under General." >&2
  exit 1
fi
case "$server $1 $2" in
"here client ls") cat "$d/here.json";;
"here hosts list") cat "$d/hosts.json";;
"here do client.host.add") [ "$client" = '{HERE}' ] || exit 3;;
"here do client.host.connect")
  [ "$client" = '{HERE}' ] || exit 3
  if [ -e "$d/connected" ]; then
    echo 'Error: "Connect Host…" is not available here right now.' >&2
    exit 1
  fi
  touch "$d/connected";;
"instabox-dev-1 client ls")
  if [ -e "$d/connected" ]; then cat "$d/there.json"; else echo '{{"clients":[]}}'; fi;;
"instabox-dev-1 session ls") cat "$d/sessions.json";;
"instabox-dev-1 new dev-1") echo '{{"session_id":"{MADE}","initial_windows":[]}}';;
"instabox-dev-1 do session.select")
  [ "$client" = '{THERE}' ] || {{ echo "Error: Client $client is not connected." >&2; exit 1; }};;
*) echo "Error: unknown command" >&2; exit 2;;
esac
"#
            );
            std::fs::write(&cli, script).unwrap();
            std::fs::set_permissions(&cli, std::fs::Permissions::from_mode(0o755)).unwrap();
            let fake = FakeRex { dir, cli };
            // The app, and a client of the server here that is no app.
            fake.write(
                "here.json",
                serde_json::json!({"clients": [
                    client_row(HERE, "app", "Mac", "2026-12-02T20:29:05-05:00"),
                    {"client_id": "client:01a23984-fede-7daf-8e7f-97f8f76aa816",
                     "connected_at": "2026-12-02T20:29:07-05:00", "connection_state": "connected"},
                ]}),
            );
            fake.write("hosts.json", hosts_at(ADDRESS));
            // Rex on another Mac connected later than this one.
            fake.write(
                "there.json",
                serde_json::json!({"clients": [
                    client_row(THERE, "app", "Mac", "2026-12-03T01:29:05Z"),
                    client_row(OTHER_MAC, "app", "Other Mac", "2026-12-03T02:00:00Z"),
                ]}),
            );
            fake.write(
                "sessions.json",
                serde_json::json!({"sessions": [
                    {"session_id": "session:01a23992-209d-7e63-adc0-40e62a224008", "label": "dev-2"},
                    {"session_id": SESSION, "label": "dev-1"},
                ]}),
            );
            fake
        }

        fn write(&self, name: &str, v: serde_json::Value) {
            std::fs::write(self.dir.path().join(name), v.to_string()).unwrap();
        }

        fn mark(&self, name: &str) {
            self.put(name, "");
        }

        fn put(&self, name: &str, text: &str) {
            std::fs::write(self.dir.path().join(name), text).unwrap();
        }

        fn calls(&self) -> Vec<String> {
            std::fs::read_to_string(self.dir.path().join("calls"))
                .unwrap_or_default()
                .lines()
                .map(str::to_string)
                .collect()
        }

        fn show(&self) -> SessionShown {
            self.show_in(QUICK)
        }

        fn show_in(&self, times: CliTimes) -> SessionShown {
            show_session_with(&self.cli, ADDRESS, "dev-1", TOKEN, times)
        }
    }

    /// The calls up to the connect, which every run past the host list makes.
    #[cfg(unix)]
    fn to_connect() -> Vec<String> {
        vec![
            "rex [--autostart=false] [client] [ls] [--json]".to_string(),
            "rex [--autostart=false] [hosts] [list] [--json]".to_string(),
            format!(
                "rex [--autostart=false] [-C] [{HERE}] [do] [client.host.connect] [host=instabox-dev-1]"
            ),
        ]
    }

    #[cfg(unix)]
    #[test]
    fn the_sandbox_session_is_shown_through_the_sandbox_server() {
        let fake = FakeRex::new();
        assert_eq!(fake.show(), SessionShown::Shown { created: false });
        let mut want = to_connect();
        want.extend([
            "rex [--autostart=false] [-S] [instabox-dev-1] [client] [ls] [--json]".to_string(),
            "rex [--autostart=false] [-S] [instabox-dev-1] [session] [ls] [--json]".to_string(),
            // The app here by its label, not Rex on the other Mac, which connected later.
            format!(
                "rex [--autostart=false] [-S] [instabox-dev-1] [-C] [{THERE}] [do] \
                 [session.select] [session_id={SESSION}]"
            ),
        ]);
        assert_eq!(fake.calls(), want);
        // Only HOME and the PATH of `bare` reach the CLI, besides what sh sets itself.
        let env = std::fs::read_to_string(fake.dir.path().join("env")).unwrap();
        assert!(
            env.contains("\nPATH=/usr/bin:/bin:/usr/sbin:/sbin\n")
                || env.starts_with("PATH=/usr/bin:/bin:/usr/sbin:/sbin\n"),
            "{env}"
        );
        assert!(!env.contains("CARGO"), "{env}");
    }

    #[cfg(unix)]
    #[test]
    fn a_missing_session_is_made_in_the_sandbox_home() {
        let fake = FakeRex::new();
        fake.write(
            "sessions.json",
            serde_json::json!({"sessions": [{"session_id": SESSION, "label": "dev-10"}]}),
        );
        assert_eq!(fake.show(), SessionShown::Shown { created: true });
        let calls = fake.calls();
        assert_eq!(
            calls[calls.len() - 2..],
            [
                "rex [--autostart=false] [-S] [instabox-dev-1] [new] [dev-1] [-c] [/data/home] [--json]"
                    .to_string(),
                format!(
                    "rex [--autostart=false] [-S] [instabox-dev-1] [-C] [{THERE}] [do] \
                     [session.select] [session_id={MADE}]"
                ),
            ]
        );
    }

    #[cfg(unix)]
    #[test]
    fn an_app_that_is_connected_already_goes_on() {
        let fake = FakeRex::new();
        fake.mark("connected");
        assert_eq!(fake.show(), SessionShown::Shown { created: false });
        assert_eq!(fake.calls()[..3], to_connect());
        assert_eq!(fake.calls().len(), 6);
    }

    #[cfg(unix)]
    #[test]
    fn a_host_rex_does_not_list_opens_its_add_form() {
        let fake = FakeRex::new();
        fake.write("hosts.json", hosts_at("ssh://instabox-dev-2"));
        assert_eq!(fake.show(), SessionShown::AddHost);
        assert_eq!(
            fake.calls(),
            [
                "rex [--autostart=false] [client] [ls] [--json]".to_string(),
                "rex [--autostart=false] [hosts] [list] [--json]".to_string(),
                format!("rex [--autostart=false] [-C] [{HERE}] [do] [client.host.add]"),
            ]
        );
    }

    #[cfg(unix)]
    #[test]
    fn with_remote_control_off_it_stops_at_the_first_action() {
        let fake = FakeRex::new();
        fake.mark("rc-off");
        assert_eq!(fake.show(), SessionShown::NotAllowed);
        assert_eq!(fake.calls(), to_connect());

        let fake = FakeRex::new();
        fake.mark("rc-off");
        fake.write("hosts.json", hosts_at("ssh://instabox-dev-2"));
        assert_eq!(fake.show(), SessionShown::NotAllowed);
        assert_eq!(fake.calls().len(), 3);
    }

    #[cfg(unix)]
    #[test]
    fn rex_that_never_reaches_the_sandbox_shows_nothing() {
        let fake = FakeRex::new();
        // The sandbox's server lists only Rex on the other Mac.
        fake.write(
            "there.json",
            serde_json::json!({"clients": [
                client_row(OTHER_MAC, "app", "Other Mac", "2026-12-03T02:00:00Z"),
            ]}),
        );
        assert_eq!(
            fake.show(),
            SessionShown::Failed("Rex did not connect to the sandbox".into())
        );
        let calls = fake.calls();
        assert!(calls.len() > 4, "it asks again: {calls:?}");
        assert!(
            calls
                .iter()
                .skip(3)
                .all(|c| c.ends_with("[client] [ls] [--json]")),
            "{calls:?}"
        );
    }

    #[cfg(unix)]
    #[test]
    fn a_session_list_in_an_unknown_form_makes_no_session() {
        let fake = FakeRex::new();
        fake.write(
            "sessions.json",
            serde_json::json!([{"session_id": SESSION, "label": "dev-1"}]),
        );
        assert_eq!(
            fake.show(),
            SessionShown::Failed("Rex listed the sessions in a form InstaADE does not know".into())
        );
        assert!(!fake.calls().iter().any(|c| c.contains("[new]")));
    }

    #[cfg(unix)]
    #[test]
    fn a_failed_select_says_why() {
        let fake = FakeRex::new();
        let stale = "client:01a23992-0000-7000-8000-000000000000";
        fake.write(
            "there.json",
            serde_json::json!({"clients": [client_row(stale, "app", "Mac", "2026-12-03T01:29:05Z")]}),
        );
        assert_eq!(
            fake.show(),
            SessionShown::Failed(format!("Client {stale} is not connected"))
        );
    }

    #[cfg(unix)]
    #[test]
    fn it_does_not_try_without_the_app_its_cli_or_a_plain_name() {
        let fake = FakeRex::new();
        fake.write("here.json", serde_json::json!({"clients": []}));
        assert_eq!(
            fake.show(),
            SessionShown::NotTried("the Rex app does not answer")
        );
        assert!(
            fake.calls()
                .iter()
                .all(|c| c.ends_with("[client] [ls] [--json]"))
        );

        let fake = FakeRex::new();
        assert_eq!(
            show_session_with(&fake.cli, ADDRESS, "-dev", TOKEN, QUICK),
            SessionShown::NotTried("the sandbox has no plain name")
        );
        assert_eq!(
            show_session_with(
                &fake.dir.path().join("none"),
                ADDRESS,
                "dev-1",
                TOKEN,
                QUICK
            ),
            SessionShown::NotTried("the Rex app has no CLI")
        );
        assert!(fake.calls().is_empty());
    }

    #[cfg(unix)]
    #[test]
    fn the_token_never_reaches_a_reason() {
        // ssh names the login, whose user is the token, and the CLI passes it on.
        let fake = FakeRex::new();
        fake.put("fails", "instabox-dev-1 session ls");
        fake.put(
            "err",
            &format!("{TOKEN}@127.0.0.1: Permission denied (publickey).\n"),
        );
        assert_eq!(
            fake.show(),
            SessionShown::Failed(
                "Could not list the sandbox's sessions: ***@127.0.0.1: Permission denied \
                 (publickey)"
                    .into()
            )
        );
        // At the 200-character cut, too, where a cut alone would keep its first part.
        let fake = FakeRex::new();
        fake.put("fails", "instabox-dev-1 do session.select");
        fake.put(
            "err",
            &format!("Error: {}{TOKEN}@127.0.0.1: denied\n", "x".repeat(195)),
        );
        let SessionShown::Failed(why) = fake.show() else {
            panic!("the select failed");
        };
        assert_eq!(why, format!("{}***@1…", "x".repeat(195)));
        assert!(!fake.calls().iter().any(|c| c.contains(TOKEN)));
    }

    #[test]
    fn redact_takes_out_every_copy_of_the_secret() {
        let secret = "ibssh_AbC-12_x";
        assert_eq!(
            redact(b"ibssh_AbC-12_x@h: denied, ibssh_AbC-12_x".to_vec(), secret),
            b"***@h: denied, ***"
        );
        assert_eq!(redact(b"no token".to_vec(), secret), b"no token");
        assert_eq!(redact(b"ibssh_AbC-12_x".to_vec(), ""), b"ibssh_AbC-12_x");
        // Bytes that are not UTF-8 stay as they are when the secret is not in them.
        assert_eq!(redact(vec![0xff, 0x00], secret), [0xff, 0x00]);
    }

    /// Limits where only `total` is short: each case below would take 30 s without it.
    #[cfg(unix)]
    const SHORT: CliTimes = CliTimes {
        call: Duration::from_secs(30),
        app: Duration::from_secs(30),
        host: Duration::from_secs(30),
        retry: Duration::from_millis(20),
        total: Duration::from_secs(4),
    };

    #[cfg(unix)]
    #[test]
    fn it_all_ends_within_the_total_time() {
        // A run that never ends is stopped at the end, not after `call`.
        let fake = FakeRex::new();
        fake.put("hang", "instabox-dev-1 session ls");
        let start = Instant::now();
        assert_eq!(
            fake.show_in(SHORT),
            SessionShown::Failed(
                "Could not list the sandbox's sessions: Rex's CLI did not answer in time".into()
            )
        );
        let took = start.elapsed();
        assert!(took < Duration::from_secs(10), "{took:?}");

        // Rex that never reaches the sandbox is not asked again past it, nor for `host`.
        let fake = FakeRex::new();
        fake.write("there.json", serde_json::json!({"clients": []}));
        let start = Instant::now();
        assert_eq!(
            fake.show_in(SHORT),
            SessionShown::Failed("Rex did not connect to the sandbox".into())
        );
        let took = start.elapsed();
        assert!(took < Duration::from_secs(10), "{took:?}");
    }

    #[cfg(unix)]
    #[test]
    fn a_run_while_it_waits_for_the_app_ends_with_that_wait() {
        let fake = FakeRex::new();
        fake.put("hang", "here client ls");
        let start = Instant::now();
        let times = CliTimes {
            app: Duration::from_secs(2),
            total: Duration::from_secs(30),
            ..SHORT
        };
        assert_eq!(
            fake.show_in(times),
            SessionShown::NotTried("the Rex app does not answer")
        );
        let took = start.elapsed();
        assert!(took < Duration::from_secs(10), "{took:?}");
        assert_eq!(fake.calls().len(), 1);
    }

    #[cfg(unix)]
    #[test]
    fn two_apps_that_match_make_it_stop_without_a_guess() {
        // Rex on another Mac with the same name, connected to the same sandbox.
        let fake = FakeRex::new();
        fake.write(
            "there.json",
            serde_json::json!({"clients": [
                client_row(THERE, "app", "Mac", "2026-12-03T01:29:05Z"),
                client_row(OTHER_MAC, "app", "Mac", "2026-12-03T02:00:00Z"),
            ]}),
        );
        assert_eq!(
            fake.show(),
            SessionShown::Failed(
                "More than one Rex app with this Mac's name is connected to the sandbox".into()
            )
        );
        let mut want = to_connect();
        want.push("rex [--autostart=false] [-S] [instabox-dev-1] [client] [ls] [--json]".into());
        assert_eq!(fake.calls(), want);

        // Two apps on the server here.
        let fake = FakeRex::new();
        fake.write(
            "here.json",
            serde_json::json!({"clients": [
                client_row(HERE, "app", "Mac", "2026-12-02T20:29:05-05:00"),
                client_row(OTHER_MAC, "app", "Other Mac", "2026-12-02T20:30:00-05:00"),
            ]}),
        );
        assert_eq!(
            fake.show(),
            SessionShown::Failed("More than one Rex app is connected here".into())
        );
        assert_eq!(fake.calls().len(), 1);
    }

    #[test]
    fn only_a_plain_label_or_id_goes_to_the_cli() {
        for good in ["instabox-dev-1", "dev 1", "Mac"] {
            assert!(plain_label(good), "{good:?}");
        }
        for bad in ["", "-S", "--autostart=true", "dev\n1", "dev\u{7}1"] {
            assert!(!plain_label(bad), "{bad:?}");
        }
        let id = |v: serde_json::Value| plain_id(&v, "session:");
        assert_eq!(
            id(serde_json::json!("session:01a23992-aef5-73ab")),
            Some("session:01a23992-aef5-73ab".into())
        );
        for bad in [
            serde_json::json!("client:01a23992"),
            serde_json::json!("session:"),
            serde_json::json!("session:01a2 --json"),
            serde_json::json!("session:01a2;rm"),
            serde_json::json!("session:../01a2"),
            serde_json::json!("Session:01a2"),
            serde_json::json!(42),
            serde_json::Value::Null,
        ] {
            assert_eq!(id(bad.clone()), None, "{bad}");
        }
    }

    #[test]
    fn an_action_counts_only_without_an_error() {
        let ran = |code: i32, err: &str| act(Ok((Some(code), Vec::new(), err.as_bytes().to_vec())));
        assert_eq!(ran(0, ""), Acted::Done);
        assert_eq!(
            ran(
                0,
                "Error: \"Connect Host…\" is not available here right now.\n"
            ),
            Acted::Failed("\"Connect Host…\" is not available here right now".into())
        );
        assert_eq!(
            ran(
                1,
                "Error: Rex.app is not accepting actions. Turn on Remote Control in its Settings under General.\n"
            ),
            Acted::NotAllowed
        );
        assert_eq!(
            act(Err(RunError::TimedOut)),
            Acted::Failed("Rex did not act in time".into())
        );
    }
}
