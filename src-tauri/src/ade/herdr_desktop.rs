//! Herdr Desktop, Herdr's own macOS app. When it is on this computer and passes its check, Open
//! in Herdr opens the sandbox there instead of in a terminal (`ade::TerminalApp`). The app's
//! terminals run in herdr-core (`hc`), a background program on this computer that reaches other
//! machines over SSH and runs its own herdr-core there. So InstaADE writes the sandbox as a host
//! in `~/.ssh/config`, as for Orca and Paseo, has herdr-core add that host as one of its machines
//! (`add_machine`), starts the app, and has the app show the sandbox's space, found or made
//! (`show_machine`). The token stays in the host: neither CLI gets it on its command line.
//! On this computer: find the real Herdr Desktop app and herdr-core, by their identifiers and
//! signatures, and read the app's version.

use anyhow::{Context, Result, bail};
use serde_json::Value;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use crate::ade::{MachineAdded, MachineLogin, MachineShown, TerminalApp};
use crate::process::{RunError, command, run_bounded};

pub const NAME: &str = "Herdr Desktop";

/// What Open in Herdr uses on macOS. Herdr Desktop also ships for Linux and Windows, but
/// herdr-core's installer runs on Linux and macOS only, and where the Windows app keeps its core
/// was not checked, so InstaADE uses it on macOS only. There it needs Apple silicon.
pub const APP: TerminalApp = TerminalApp {
    name: NAME,
    locate,
    verify,
    version,
    add: add_machine,
    show: show_machine,
};

// ---- this computer: the app ----

const BUNDLE: &str = "Herdr.app";
const VERSION_KEY: &str = "CFBundleShortVersionString";
const ID_KEY: &str = "CFBundleIdentifier";

/// The bundle identifier of Herdr Desktop.
pub const BUNDLE_ID: &str = "dev.herdr.app";
/// The code requirement Herdr Desktop must meet: its identifier, signed with the Developer ID of
/// Herdr, Inc. (team 2W9652Q7QR).
pub const REQUIREMENT: &str = r#"identifier "dev.herdr.app" and anchor apple generic and certificate leaf[subject.OU] = "2W9652Q7QR""#;
/// The code requirement herdr-core must meet, the one Herdr's own installer checks: its
/// identifier, signed by the same team.
pub const CORE_REQUIREMENT: &str = r#"identifier "dev.herdr.core" and anchor apple generic and certificate leaf[subject.OU] = "2W9652Q7QR""#;
/// A signature check that takes longer counts as failed.
const VERIFY_TIMEOUT: Duration = Duration::from_secs(30);

/// Where Herdr Desktop is: a bundle in `/Applications` or `~/Applications` with its identifier
/// (`locate_in`). None on every platform but macOS.
pub fn locate() -> Option<PathBuf> {
    if !cfg!(target_os = "macos") {
        return None;
    }
    let mut dirs = vec![PathBuf::from("/Applications")];
    dirs.extend(dirs::home_dir().map(|h| h.join("Applications")));
    locate_in(&dirs, verify)
}

/// The Herdr Desktop app in `dirs`: the newest bundle with its identifier that `verify` accepts
/// (`ade::newest_app`), else the newest with its identifier. That one then fails its check, so
/// Open says so instead of opening the terminal. None: no bundle there has the identifier, so
/// Herdr opens in the terminal.
pub fn locate_in(dirs: &[PathBuf], verify: impl Fn(&Path) -> bool) -> Option<PathBuf> {
    let apps: Vec<PathBuf> = dirs
        .iter()
        .map(|d| d.join(BUNDLE))
        .filter(|app| plist_string(app, ID_KEY).is_ok_and(|id| id == BUNDLE_ID))
        .collect();
    let version = |app: &Path| plist_string(app, VERSION_KEY).ok();
    crate::ade::newest_app(apps.clone(), version, verify)
        .or_else(|| crate::ade::newest_app(apps, version, |_| true))
}

/// True when the bundle at `app` is the real Herdr Desktop: its `Info.plist` names `BUNDLE_ID`,
/// and codesign finds its signature valid and meeting `REQUIREMENT`. Blocks for a moment.
pub fn verify(app: &Path) -> bool {
    verify_with(app, |a| codesign_meets(a, REQUIREMENT))
}

/// `verify` with the signature check `signed`.
pub fn verify_with(app: &Path, signed: impl Fn(&Path) -> bool) -> bool {
    plist_string(app, ID_KEY).is_ok_and(|id| id == BUNDLE_ID) && signed(app)
}

/// `codesign --verify --strict` of `path` against `requirement`, with no shell and a deadline.
/// Anything but exit 0 fails, and so does every platform but macOS. On the executable inside a
/// bundle, codesign checks the whole bundle.
fn codesign_meets(path: &Path, requirement: &str) -> bool {
    if !cfg!(target_os = "macos") {
        return false;
    }
    let mut cmd = command("/usr/bin/codesign");
    cmd.arg("--verify")
        .arg("--strict")
        .arg(format!("-R={requirement}"))
        .arg(path);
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

/// The version in the bundle's `Info.plist`, such as `0.1.18`.
pub fn version(app: &Path) -> Result<String> {
    let v = plist_string(app, VERSION_KEY)?;
    let ok = !v.is_empty()
        && v.chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '+' | '-'));
    if !ok {
        bail!("unrecognized Herdr Desktop version: {v}");
    }
    Ok(v)
}

/// Test only: a bundle named Herdr.app in `dir` whose `Info.plist` has `id` and `version`. It
/// has no code and no signature.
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

// ---- this computer: the CLIs ----

/// The app's own executable, which is also its CLI (`herdr-app`). It talks to the running
/// window and starts nothing.
const CLI_IN_BUNDLE: &str = "Contents/MacOS/Herdr";
/// Where Herdr Desktop and Herdr's installer put herdr-core: a link in `~/.local/bin` to the
/// executable inside `Herdr Core.app`. `hc` is another link to it.
const CORE_LINK: &str = ".local/bin/herdr-core";
/// The only PATH the CLIs get. herdr-core runs `ssh` from it.
const CLI_PATH: &str = "/usr/bin:/bin:/usr/sbin:/sbin";

/// The time limits of the CLIs.
#[derive(Debug, Clone, Copy)]
pub struct CliTimes {
    /// One call that stays on this computer: `hc machine ls`, and each `herdr-app` call.
    pub call: Duration,
    /// `hc machine add --install`: it dials the sandbox and may copy herdr-core there.
    pub add: Duration,
    /// How long the app's space waits for the app's window and the machine's connection.
    pub show: Duration,
    /// How long to wait before the next try.
    pub retry: Duration,
}

pub const CLI_TIMES: CliTimes = CliTimes {
    call: Duration::from_secs(15),
    add: Duration::from_secs(300),
    show: Duration::from_secs(60),
    retry: Duration::from_secs(1),
};

/// The herdr-core executable that `link` leads to, when it is a file. InstaADE checks and runs
/// that file by its own path, so the link cannot send a later call to another file. The file is
/// checked once at the start of each step (`add_machine_at`, `show_machine`), not before each of
/// the step's calls: a file replaced between those calls would run unchecked.
pub fn core_at(link: &Path) -> Option<PathBuf> {
    std::fs::canonicalize(link).ok().filter(|p| p.is_file())
}

/// True when herdr-core at `core` is signed by Herdr (`CORE_REQUIREMENT`).
pub fn verify_core(core: &Path) -> bool {
    codesign_meets(core, CORE_REQUIREMENT)
}

/// herdr-core where Herdr puts it, and whether it passed its check. None: none there, or not
/// on macOS.
fn find_core(link: &Path, signed: &dyn Fn(&Path) -> bool) -> Option<(PathBuf, bool)> {
    let core = core_at(link)?;
    let ok = signed(&core);
    Some((core, ok))
}

fn core_link() -> Option<PathBuf> {
    if !cfg!(target_os = "macos") {
        return None;
    }
    dirs::home_dir().map(|h| h.join(CORE_LINK))
}

/// Why a herdr-core that fails its check is not used. It names no control of Herdr Desktop:
/// which one fixes a core that fails its signature was not checked.
const CORE_NOT_VERIFIED: &str =
    "Could not verify herdr-core in ~/.local/bin. Install herdr-core again";

/// Has herdr-core add the sandbox's SSH host as one of its machines (`TerminalApp::add`). The
/// app at the path is not used: herdr-core is not in its bundle. See `add_machine_with`.
pub fn add_machine(_app: &Path, login: &MachineLogin<'_>) -> MachineAdded {
    let Some(link) = core_link() else {
        return MachineAdded::NoCore;
    };
    add_machine_at(&link, &verify_core, login, CLI_TIMES)
}

/// `add_machine` with herdr-core behind `link`, checked with `signed` once, before all of the
/// step's calls (`add_machine_with`).
pub fn add_machine_at(
    link: &Path,
    signed: &dyn Fn(&Path) -> bool,
    login: &MachineLogin<'_>,
    times: CliTimes,
) -> MachineAdded {
    match find_core(link, signed) {
        None => MachineAdded::NoCore,
        Some((_, false)) => MachineAdded::Failed(CORE_NOT_VERIFIED.into()),
        Some((core, true)) => add_machine_with(&core, login, times),
    }
}

/// Adds the SSH host `login.alias` as a machine of herdr-core at `core`, named as the sandbox,
/// with no question asked:
/// 1. `hc machine ls --json`. A machine whose target is the alias is the sandbox's, added
///    before (by InstaADE, or by the user in Herdr Desktop's Add machine): its name is the
///    answer, and nothing is added.
/// 2. Else `hc machine add <alias> --name <name> --install --json`. herdr-core dials the
///    sandbox with the host's login, and copies herdr-core there when it has none or one too
///    old. When the name is taken or refused, it adds the host once more without a name, and
///    herdr-core names it after the alias.
/// 3. `hc machine ls --json` again gives the name herdr-core keeps it under.
///
/// Each run gets a bare environment (`HOME` and `CLI_PATH`) and no input. The token never
/// reaches a command line: ssh reads it from the host. A failure's reason leaves out
/// `login.secret`.
pub fn add_machine_with(core: &Path, login: &MachineLogin<'_>, times: CliTimes) -> MachineAdded {
    if !crate::ssh::plain_field(login.alias) {
        return MachineAdded::Failed(
            "The sandbox's SSH host has an alias InstaADE does not use".into(),
        );
    }
    let listed = |core: &Path| -> Result<Option<String>, String> {
        list_machines(core, times.call, login.secret).map(|rows| machine_of(&rows, login.alias))
    };
    match listed(core) {
        Ok(Some(name)) => return MachineAdded::Ready(name),
        Ok(None) => {}
        Err(why) => return MachineAdded::Failed(why),
    }
    let name = login.name.trim();
    let mut added = run_add(core, login, Some(name).filter(|n| !n.is_empty()), times);
    if !name.is_empty()
        && matches!(&added, Added::Refused { kind, .. } if kind == "name_taken" || kind == "invalid_params")
    {
        added = run_add(core, login, None, times);
    }
    match added {
        Added::Ok => {}
        Added::Refused { kind, .. } if kind == "already_added" => {}
        Added::Refused { why, .. } => return MachineAdded::Failed(why),
        Added::TimedOut => {
            let minutes = times.add.as_secs().div_ceil(60).max(1);
            let unit = if minutes == 1 { "minute" } else { "minutes" };
            return MachineAdded::Failed(format!("It did not finish within {minutes} {unit}"));
        }
        Added::NoStart => return MachineAdded::Failed("herdr-core did not start".into()),
    }
    match listed(core) {
        Ok(Some(name)) => MachineAdded::Ready(name),
        Ok(None) => MachineAdded::Failed("herdr-core does not list the machine it added".into()),
        Err(why) => MachineAdded::Failed(why),
    }
}

/// What one `hc machine add` did.
enum Added {
    Ok,
    /// herdr-core refused, with the kind of its error (such as `unreachable`) and why.
    Refused {
        kind: String,
        why: String,
    },
    TimedOut,
    NoStart,
}

fn run_add(core: &Path, login: &MachineLogin<'_>, name: Option<&str>, times: CliTimes) -> Added {
    let mut cmd = command(core);
    cmd.args(["machine", "add", login.alias]);
    if let Some(name) = name {
        // In one argument, so a name that starts with `-` cannot read as an option.
        cmd.arg(format!("--name={name}"));
    }
    cmd.args(["--install", "--json"]);
    bare(&mut cmd);
    match run_bounded(cmd, times.add) {
        Ok((Some(0), _, _)) => Added::Ok,
        Ok((_, out, err)) => {
            let (kind, why) = error_of(&out, &err, login.secret);
            Added::Refused { kind, why }
        }
        Err(RunError::TimedOut) => Added::TimedOut,
        Err(RunError::Spawn(_)) => Added::NoStart,
    }
}

/// `hc machine ls --json`: `{"machines": [...]}`, as herdr-core 0.1.22 prints it (its schema's
/// `MachineListResult`). Err: why it gave no list, without `secret`.
fn list_machines(core: &Path, timeout: Duration, secret: &str) -> Result<Value, String> {
    let mut cmd = command(core);
    cmd.args(["machine", "ls", "--json"]);
    bare(&mut cmd);
    match run_bounded(cmd, timeout) {
        Ok((Some(0), out, _)) => serde_json::from_slice::<Value>(&out)
            .ok()
            .filter(|v| v["machines"].is_array())
            .ok_or_else(|| {
                "herdr-core listed its machines in a form InstaADE does not know".into()
            }),
        Ok((_, out, err)) => Err(error_of(&out, &err, secret).1),
        Err(RunError::TimedOut) => Err("herdr-core did not answer in time".into()),
        Err(RunError::Spawn(_)) => Err("herdr-core did not start".into()),
    }
}

/// The name of the machine reached through the SSH host `alias`, in `hc machine ls --json`:
/// a row whose `target` is the alias, reached with ssh (not `via` a command), in the sandbox's
/// default session.
fn machine_of(rows: &Value, alias: &str) -> Option<String> {
    rows["machines"].as_array()?.iter().find_map(|m| {
        let ours =
            m["target"] == alias && m["via"].as_bool() != Some(true) && m["session"].is_null();
        ours.then(|| m["name"].as_str().filter(|n| !n.is_empty()))
            .flatten()
            .map(str::to_string)
    })
}

/// The state of the machine `name` in `hc machine ls --json`: `connecting`, `connected`,
/// `needs_login` or `unreachable`. None: no such machine.
fn state_of(rows: &Value, name: &str) -> Option<String> {
    rows["machines"].as_array()?.iter().find_map(|m| {
        (m["name"] == name).then(|| m["state"].as_str().unwrap_or("unknown").to_string())
    })
}

/// The error a CLI printed: herdr-core's `{"error": {"kind", "message"}}` or Herdr Desktop's
/// `{"error": "..."}` on stdout, else the last line it printed. The kind is empty when there is
/// none. `secret` is taken out of the whole reason first (`redact`), and only then is the reason
/// cut to 200 characters, so a cut never leaves part of the secret.
fn error_of(out: &[u8], err: &[u8], secret: &str) -> (String, String) {
    let json = [out, err].iter().find_map(|b| {
        serde_json::from_slice::<Value>(b)
            .ok()
            .filter(|v| !v["error"].is_null())
    });
    let (kind, why) = match json {
        Some(v) => match &v["error"] {
            Value::String(s) => (String::new(), s.clone()),
            e => (
                e["kind"].as_str().unwrap_or_default().to_string(),
                e["message"]
                    .as_str()
                    .unwrap_or("It exited with an error")
                    .to_string(),
            ),
        },
        None => {
            let text = format!(
                "{}\n{}",
                String::from_utf8_lossy(out),
                String::from_utf8_lossy(err)
            );
            let last = text
                .lines()
                .map(str::trim)
                .rfind(|l| !l.is_empty())
                .unwrap_or("It exited with an error")
                .to_string();
            (String::new(), last)
        }
    };
    let why = redact(&why, secret);
    let why = why.trim().trim_end_matches('.');
    let mut cut: String = why.chars().take(200).collect();
    if cut.chars().count() < why.chars().count() {
        cut.push('…');
    }
    (kind, cut)
}

/// `text` with `secret` as `***`. An ssh error can name the login, whose user is the token.
fn redact(text: &str, secret: &str) -> String {
    if secret.is_empty() {
        text.to_string()
    } else {
        text.replace(secret, "***")
    }
}

/// Gives `cmd` only `HOME` and `CLI_PATH`, so nothing of InstaADE's own environment reaches it.
/// herdr-core's server, which a call may start, runs under launchd with the user's own.
fn bare(cmd: &mut std::process::Command) {
    cmd.env_clear();
    if let Some(home) = dirs::home_dir() {
        cmd.env("HOME", home);
    }
    cmd.env("PATH", CLI_PATH);
}

/// Shows the machine `machine` in Herdr Desktop at `app`, in its space named `title`, found or
/// made (`TerminalApp::show`). See `show_machine_with`. `secret`: the token in the sandbox's SSH
/// host, kept out of every reason. herdr-core is checked once here, before all of the tries, and
/// `herdr-app` runs from the app the caller checked last, without a check before each call.
pub fn show_machine(app: &Path, machine: &str, title: &str, secret: &str) -> MachineShown {
    let Some(link) = core_link() else {
        return MachineShown::Failed("herdr-core is not on this computer".into());
    };
    match find_core(&link, &verify_core) {
        None => MachineShown::Failed("herdr-core is not on this computer".into()),
        Some((_, false)) => MachineShown::Failed(CORE_NOT_VERIFIED.into()),
        Some((core, true)) => {
            let cli = app.join(CLI_IN_BUNDLE);
            show_machine_with(&cli, &core, machine, title, secret, CLI_TIMES)
        }
    }
}

/// Shows the machine in Herdr Desktop with its CLI at `cli`, once herdr-core at `core` says it
/// is connected and the app's window answers. The app needs a moment after it starts, and
/// herdr-core to reach a sandbox that just woke, so it tries again every `times.retry` until
/// `times.show` is up:
/// 1. `hc machine ls --json` gives the machine's state. Until it is `connected`, it waits:
///    the app shows a machine's spaces, and makes one there, only while it is connected. A
///    machine herdr-core no longer lists ends it at once.
/// 2. `herdr-app ls` lists the window's spaces. The first space on the machine is shown with
///    `herdr-app do space.select`, so each Open goes back to it.
/// 3. Without one, `herdr-app do space.new` makes it, named `title`, in the machine's home.
///
/// Every call gets a bare environment, and the arguments go as one JSON object. Err: what the
/// last try said, without `secret`.
pub fn show_machine_with(
    cli: &Path,
    core: &Path,
    machine: &str,
    title: &str,
    secret: &str,
    times: CliTimes,
) -> MachineShown {
    let deadline = Instant::now() + times.show;
    loop {
        let why = match list_machines(core, times.call, secret) {
            Err(why) => why,
            Ok(rows) => match state_of(&rows, machine) {
                None => {
                    return MachineShown::Failed(format!(
                        "herdr-core has no machine called {machine}"
                    ));
                }
                Some(state) if state != "connected" => {
                    format!("its machine {machine} is {}", state.replace('_', " "))
                }
                Some(_) => match show_space(cli, machine, title, secret, times.call) {
                    Ok(made) => return MachineShown::Shown { made },
                    Err(why) => why,
                },
            },
        };
        if Instant::now() + times.retry >= deadline {
            let secs = times.show.as_secs().max(1);
            let unit = if secs == 1 { "second" } else { "seconds" };
            return MachineShown::Failed(format!("{why} (tried for {secs} {unit})"));
        }
        std::thread::sleep(times.retry);
    }
}

/// Shows the first space on `machine`, or makes one. True: it made one.
fn show_space(
    cli: &Path,
    machine: &str,
    title: &str,
    secret: &str,
    timeout: Duration,
) -> Result<bool, String> {
    let ls = app_call(cli, &["ls"], secret, timeout)?;
    let spaces = ls["spaces"]
        .as_array()
        .ok_or("Herdr Desktop listed its spaces in a form InstaADE does not know")?;
    let shown = spaces
        .iter()
        .find(|s| s["machine"] == machine)
        .and_then(|s| s["id"].as_str());
    if let Some(id) = shown {
        let args = serde_json::json!({ "id": id }).to_string();
        app_call(cli, &["do", "space.select", &args], secret, timeout)?;
        return Ok(false);
    }
    let mut args = serde_json::json!({ "machine": machine });
    if !title.trim().is_empty() {
        args["name"] = title.trim().into();
    }
    app_call(
        cli,
        &["do", "space.new", &args.to_string()],
        secret,
        timeout,
    )?;
    Ok(true)
}

/// One `herdr-app` call. Ok: what it printed, as JSON. Err: its `{"error": ...}`, or why it gave
/// no answer, such as no window yet, without `secret`.
fn app_call(cli: &Path, args: &[&str], secret: &str, timeout: Duration) -> Result<Value, String> {
    let mut cmd = command(cli);
    cmd.args(args);
    bare(&mut cmd);
    match run_bounded(cmd, timeout) {
        Ok((Some(0), out, _)) => match serde_json::from_slice::<Value>(&out) {
            Ok(v) if v["error"].is_null() => Ok(v),
            Ok(v) => Err(error_of(v.to_string().as_bytes(), b"", secret).1),
            Err(_) => Err("Herdr Desktop answered in a form InstaADE does not know".into()),
        },
        Ok((_, out, err)) => Err(error_of(&out, &err, secret).1),
        Err(RunError::TimedOut) => Err("Herdr Desktop did not answer in time".into()),
        Err(RunError::Spawn(_)) => Err("Herdr Desktop's CLI did not start".into()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn signed(ok: bool) -> impl Fn(&Path) -> bool {
        move |_| ok
    }

    #[test]
    fn finds_herdr_desktop_by_its_identifier_and_the_newest_that_passes() {
        let system = tempfile::tempdir().unwrap();
        let user = tempfile::tempdir().unwrap();
        let dirs = [system.path().to_path_buf(), user.path().to_path_buf()];
        assert_eq!(locate_in(&dirs, |_| true), None, "not installed");
        // A bundle named Herdr.app with another identifier is not Herdr Desktop.
        test_bundle(system.path(), "com.example.herdr", "9.9.9");
        assert_eq!(locate_in(&dirs, |_| true), None);
        let old = test_bundle(user.path(), BUNDLE_ID, "0.1.17");
        assert_eq!(locate_in(&dirs, |_| true), Some(old.clone()));
        let new = test_bundle(system.path(), BUNDLE_ID, "0.1.18");
        assert_eq!(locate_in(&dirs, |_| true), Some(new.clone()));
        // A newer copy that fails the check does not hide an older real one.
        assert_eq!(locate_in(&dirs, |p: &Path| p != new), Some(old.clone()));
        // When none passes, the newest is still found, so its check fails and Open says so.
        assert_eq!(locate_in(&dirs, |_| false), Some(new.clone()));
        assert!(!verify_with(&new, signed(false)));
        assert!(verify_with(&new, signed(true)));
        assert!(!verify_with(
            &system.path().join("Missing.app"),
            signed(true)
        ));
        assert_eq!(version(&new).unwrap(), "0.1.18");
    }

    #[test]
    fn the_requirements_name_herdr_and_its_developer() {
        assert!(REQUIREMENT.contains(r#"identifier "dev.herdr.app""#));
        assert!(CORE_REQUIREMENT.contains(r#"identifier "dev.herdr.core""#));
        for r in [REQUIREMENT, CORE_REQUIREMENT] {
            assert!(
                r.contains(r#"certificate leaf[subject.OU] = "2W9652Q7QR""#),
                "{r}"
            );
            assert!(r.contains("anchor apple generic"), "{r}");
        }
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn codesign_turns_down_an_unsigned_lookalike() {
        let dir = tempfile::tempdir().unwrap();
        let fake = test_bundle(dir.path(), BUNDLE_ID, "0.1.18");
        assert!(!verify(&fake));
        let exe = dir.path().join("herdr-core");
        std::fs::write(&exe, "#!/bin/sh\n").unwrap();
        assert!(!verify_core(&exe));
    }

    /// The real checks against the Herdr Desktop and herdr-core on this Mac, when it has them.
    /// It runs codesign and reads the version only; it opens nothing.
    #[cfg(target_os = "macos")]
    #[test]
    fn the_installed_herdr_desktop_and_core_pass_the_real_check() {
        if let Some(app) = locate() {
            assert!(verify(&app), "{} did not verify", app.display());
            assert!(version(&app).is_ok());
            assert!(app.join(CLI_IN_BUNDLE).is_file());
        }
        if let Some((core, ok)) = core_link().and_then(|l| find_core(&l, &verify_core)) {
            assert!(ok, "{} did not verify", core.display());
        }
    }

    #[cfg(unix)]
    fn write_exe(path: &Path, body: &str) {
        use std::os::unix::fs::PermissionsExt;
        std::fs::write(path, body).unwrap();
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o755)).unwrap();
    }

    /// Stand-ins for herdr-core (`hc`) and Herdr Desktop's CLI. Each writes down its calls,
    /// and answers as the files in its folder say:
    /// - `machines.json`: what `machine ls --json` prints (none: no machines).
    /// - `add-ok`: `machine add` adds the machine, as `machines.json` then lists it.
    /// - `add-unreachable`, `add-long`, `add-name-taken`, `add-hangs`: `machine add` fails in
    ///   that way (`add-long`: a reason with the token across the 200th character).
    /// - `unreachable-<n>`: the machine is unreachable for the next n lists, then connected.
    /// - `no-window-<n>`: the app has no window for the next n calls.
    /// - `spaces.json`: what `ls` prints. `new-fails`, `new-names-token`: `space.new` fails.
    #[cfg(unix)]
    struct Fakes {
        dir: tempfile::TempDir,
        core: PathBuf,
        app: PathBuf,
    }

    #[cfg(unix)]
    const LOGIN: MachineLogin<'static> = MachineLogin {
        alias: "instabox-dev-1",
        name: "dev-1",
        secret: "ibssh_AbC-12_x",
    };

    #[cfg(unix)]
    const QUICK: CliTimes = CliTimes {
        call: Duration::from_secs(10),
        add: Duration::from_secs(10),
        show: Duration::from_secs(10),
        retry: Duration::from_millis(20),
    };

    /// A row of `hc machine ls --json`, in the form herdr-core 0.1.22's schema gives.
    #[cfg(unix)]
    fn machine_row(name: &str, target: &str, state: &str) -> Value {
        serde_json::json!({
            "name": name, "target": target, "id": "c0ffee", "host": "instabox-dev-1",
            "version": "0.1.22", "state": state, "via": false, "session": null,
            "temporary": false, "since_ms": null, "why": null
        })
    }

    #[cfg(unix)]
    impl Fakes {
        fn new() -> Fakes {
            let dir = tempfile::tempdir().unwrap();
            let d = dir.path().display().to_string();
            let core = dir.path().join("herdr-core");
            write_exe(
                &core,
                &format!(
                    r#"#!/bin/sh
d='{d}'
{{ printf hc; for a in "$@"; do printf ' [%s]' "$a"; done; echo; }} >> "$d/calls"
env > "$d/env"
case "$1 $2" in
"machine ls")
  if [ -e "$d/machines.json" ]; then
    for f in "$d"/unreachable-*; do
      [ -e "$f" ] || continue
      n=${{f##*-}}
      rm -f "$f"
      [ "$n" -gt 1 ] && touch "$d/unreachable-$((n - 1))"
      sed 's/"connected"/"unreachable"/' "$d/machines.json"
      exit 0
    done
    cat "$d/machines.json"
  else
    echo '{{"machines":[]}}'
  fi
  exit 0;;
"machine add")
  [ -e "$d/add-hangs" ] && exec sleep 30
  if [ -e "$d/add-unreachable" ]; then
    echo '{{"error":{{"hint":"check that `ssh instabox-dev-1` logs in","kind":"unreachable","message":"cannot reach instabox-dev-1: ibssh_AbC-12_x@ssh.instabox.sh: Permission denied (publickey)."}}}}'
    exit 1
  fi
  if [ -e "$d/add-long" ]; then
    echo '{{"error":{{"kind":"unreachable","message":"cannot reach instabox-dev-1: {pad} ibssh_AbC-12_x@ssh.instabox.sh: Permission denied (publickey)."}}}}'
    exit 1
  fi
  case " $* " in *" --name="*)
    if [ -e "$d/add-name-taken" ]; then
      echo '{{"error":{{"kind":"name_taken","message":"the name dev-1 is taken"}}}}'
      exit 1
    fi;;
  esac
  if [ -e "$d/add-ok" ]; then cp "$d/added.json" "$d/machines.json"; exit 0; fi
  echo '{{"error":{{"kind":"hc_missing","message":"no hc there"}}}}'
  exit 1;;
esac
exit 2
"#,
                    // The token then starts at the 195th character of the reason and ends past
                    // the 200th, where the reason is cut.
                    pad = "x".repeat(165),
                ),
            );
            let app = dir.path().join("Herdr");
            write_exe(
                &app,
                &format!(
                    r#"#!/bin/sh
d='{d}'
{{ printf app; for a in "$@"; do printf ' [%s]' "$a"; done; echo; }} >> "$d/calls"
for f in "$d"/no-window-*; do
  [ -e "$f" ] || continue
  n=${{f##*-}}
  rm -f "$f"
  [ "$n" -gt 1 ] && touch "$d/no-window-$((n - 1))"
  echo "herdr-app: no Herdr window at $HOME/.config/herdr-app/herdr-app.sock: Connection refused (os error 61)" >&2
  exit 2
done
case "$1 $2" in
"ls ")
  if [ -e "$d/spaces.json" ]; then cat "$d/spaces.json"; else echo '{{"spaces":[],"recent":[]}}'; fi
  exit 0;;
"do space.select")
  echo '{{"ok":true}}'
  exit 0;;
"do space.new")
  if [ -e "$d/new-fails" ]; then
    echo '{{"error":"space.new: unknown argument(s): name"}}'
    exit 1
  fi
  if [ -e "$d/new-names-token" ]; then
    echo '{{"error":"dev-1: ibssh_AbC-12_x@ssh.instabox.sh: Permission denied (publickey)"}}'
    exit 1
  fi
  echo '{{"space":"sp1","tab":"tb1","terminal":"t1"}}'
  exit 0;;
esac
exit 2
"#
                ),
            );
            Fakes { dir, core, app }
        }

        fn set(&self, flag: &str) {
            std::fs::write(self.dir.path().join(flag), "").unwrap();
        }

        fn machines(&self, rows: Value) {
            let file = self.dir.path().join("machines.json");
            std::fs::write(file, serde_json::json!({ "machines": rows }).to_string()).unwrap();
        }

        /// `machine add` succeeds, and herdr-core then lists `rows`.
        fn adds(&self, rows: Value) {
            let file = self.dir.path().join("added.json");
            std::fs::write(file, serde_json::json!({ "machines": rows }).to_string()).unwrap();
            self.set("add-ok");
        }

        fn calls(&self) -> Vec<String> {
            std::fs::read_to_string(self.dir.path().join("calls"))
                .unwrap_or_default()
                .lines()
                .map(str::to_string)
                .collect()
        }

        fn add(&self, times: CliTimes) -> MachineAdded {
            add_machine_with(&self.core, &LOGIN, times)
        }

        fn show(&self, title: &str, times: CliTimes) -> MachineShown {
            show_machine_with(&self.app, &self.core, "dev-1", title, LOGIN.secret, times)
        }
    }

    #[cfg(unix)]
    #[test]
    fn herdr_core_adds_the_host_by_its_alias_and_names_it_after_the_sandbox() {
        let fake = Fakes::new();
        fake.adds(serde_json::json!([machine_row(
            "dev-1",
            "instabox-dev-1",
            "connected"
        )]));
        assert_eq!(fake.add(QUICK), MachineAdded::Ready("dev-1".into()));
        assert_eq!(
            fake.calls(),
            [
                "hc [machine] [ls] [--json]",
                "hc [machine] [add] [instabox-dev-1] [--name=dev-1] [--install] [--json]",
                "hc [machine] [ls] [--json]",
            ]
        );
        // The token is on no command line: ssh reads it from the host.
        assert!(!fake.calls().iter().any(|c| c.contains(LOGIN.secret)));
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
    }

    #[cfg(unix)]
    #[test]
    fn a_machine_herdr_core_has_for_the_alias_is_used_as_it_is() {
        let fake = Fakes::new();
        // Added before, such as by the user in Herdr Desktop, under another name. Rows of other
        // hosts, of a command (via) or of another session do not count.
        let mut via = machine_row("dev-1-via", "instabox-dev-1", "connected");
        via["via"] = true.into();
        let mut session = machine_row("dev-1-scratch", "instabox-dev-1", "connected");
        session["session"] = "scratch".into();
        fake.machines(serde_json::json!([
            machine_row("vps", "me@10.0.0.7", "connected"),
            via,
            session,
            machine_row("instabox-dev-1", "instabox-dev-1", "unreachable"),
        ]));
        assert_eq!(
            fake.add(QUICK),
            MachineAdded::Ready("instabox-dev-1".into())
        );
        assert_eq!(
            fake.calls(),
            ["hc [machine] [ls] [--json]"],
            "nothing added"
        );
    }

    #[cfg(unix)]
    #[test]
    fn a_taken_name_adds_the_host_under_herdrs_own_name() {
        let fake = Fakes::new();
        fake.set("add-name-taken");
        fake.adds(serde_json::json!([machine_row(
            "instabox-dev-1",
            "instabox-dev-1",
            "connected"
        )]));
        assert_eq!(
            fake.add(QUICK),
            MachineAdded::Ready("instabox-dev-1".into())
        );
        assert_eq!(
            fake.calls()[1..3],
            [
                "hc [machine] [add] [instabox-dev-1] [--name=dev-1] [--install] [--json]",
                "hc [machine] [add] [instabox-dev-1] [--install] [--json]",
            ]
        );
    }

    #[cfg(unix)]
    #[test]
    fn a_failed_add_says_why_without_the_token() {
        let fake = Fakes::new();
        fake.set("add-unreachable");
        assert_eq!(
            fake.add(QUICK),
            MachineAdded::Failed(
                "cannot reach instabox-dev-1: ***@ssh.instabox.sh: Permission denied (publickey)"
                    .into()
            )
        );
        // An add that lists nothing afterwards, such as one that failed without saying so.
        let fake = Fakes::new();
        assert_eq!(fake.add(QUICK), MachineAdded::Failed("no hc there".into()));
    }

    #[cfg(unix)]
    #[test]
    fn an_add_that_hangs_is_cut_off_at_its_limit() {
        let fake = Fakes::new();
        fake.set("add-hangs");
        let started = Instant::now();
        let added = fake.add(CliTimes {
            add: Duration::from_millis(300),
            ..QUICK
        });
        assert_eq!(
            added,
            MachineAdded::Failed("It did not finish within 1 minute".into())
        );
        assert!(started.elapsed() < Duration::from_secs(10));
        assert_eq!(CLI_TIMES.add, Duration::from_secs(300));
    }

    #[cfg(unix)]
    #[test]
    fn no_core_or_a_core_that_fails_its_check_runs_nothing() {
        let fake = Fakes::new();
        let missing = fake.dir.path().join("bin/herdr-core");
        assert_eq!(
            add_machine_at(&missing, &|_| true, &LOGIN, QUICK),
            MachineAdded::NoCore
        );
        // The link leads to the core, which is checked and run by its own path.
        let bin = fake.dir.path().join("bin");
        std::fs::create_dir_all(&bin).unwrap();
        std::os::unix::fs::symlink(&fake.core, &missing).unwrap();
        assert_eq!(core_at(&missing), std::fs::canonicalize(&fake.core).ok());
        assert_eq!(
            add_machine_at(&missing, &|_| false, &LOGIN, QUICK),
            MachineAdded::Failed(CORE_NOT_VERIFIED.into())
        );
        assert!(fake.calls().is_empty());
        fake.adds(serde_json::json!([machine_row(
            "dev-1",
            "instabox-dev-1",
            "connected"
        )]));
        assert_eq!(
            add_machine_at(&missing, &|_| true, &LOGIN, QUICK),
            MachineAdded::Ready("dev-1".into())
        );
        // An alias that could read as an option is never passed on.
        let odd = MachineLogin {
            alias: "-oProxyCommand=x",
            ..LOGIN
        };
        let fake = Fakes::new();
        assert!(matches!(
            add_machine_with(&fake.core, &odd, QUICK),
            MachineAdded::Failed(_)
        ));
        assert!(fake.calls().is_empty());
    }

    #[cfg(unix)]
    #[test]
    fn the_space_waits_for_the_window_and_the_machine_then_is_made() {
        let fake = Fakes::new();
        fake.machines(serde_json::json!([machine_row(
            "dev-1",
            "instabox-dev-1",
            "connected"
        )]));
        // The sandbox just woke: herdr-core reaches it on its third look. The window answers
        // on the app's second call.
        fake.set("unreachable-2");
        fake.set("no-window-1");
        assert_eq!(
            fake.show("dev-1", QUICK),
            MachineShown::Shown { made: true }
        );
        let calls = fake.calls();
        let app: Vec<&String> = calls.iter().filter(|c| c.starts_with("app ")).collect();
        assert_eq!(
            app,
            [
                "app [ls]",
                "app [ls]",
                r#"app [do] [space.new] [{"machine":"dev-1","name":"dev-1"}]"#,
            ]
        );
        // The app is not asked while the machine is not connected.
        assert!(
            calls[0].starts_with("hc ")
                && calls[1].starts_with("hc ")
                && calls[2].starts_with("hc ")
        );
        assert_eq!(calls[3], "app [ls]");
    }

    #[cfg(unix)]
    #[test]
    fn the_space_on_the_machine_is_shown_again() {
        let fake = Fakes::new();
        fake.machines(serde_json::json!([machine_row(
            "dev-1",
            "instabox-dev-1",
            "connected"
        )]));
        std::fs::write(
            fake.dir.path().join("spaces.json"),
            serde_json::json!({"spaces": [
                {"id": "sp0", "name": "~", "machine": null, "tabs": []},
                {"id": "sp1", "name": "dev-1", "machine": "dev-1", "tabs": []},
                {"id": "sp2", "name": "api", "machine": "dev-1", "tabs": []},
            ], "recent": []})
            .to_string(),
        )
        .unwrap();
        assert_eq!(
            fake.show("dev-1", QUICK),
            MachineShown::Shown { made: false }
        );
        assert_eq!(
            fake.calls().last().unwrap(),
            r#"app [do] [space.select] [{"id":"sp1"}]"#
        );
        // A space without a name is named by Herdr.
        let fake = Fakes::new();
        fake.machines(serde_json::json!([machine_row(
            "dev-1",
            "instabox-dev-1",
            "connected"
        )]));
        assert_eq!(fake.show(" ", QUICK), MachineShown::Shown { made: true });
        assert_eq!(
            fake.calls().last().unwrap(),
            r#"app [do] [space.new] [{"machine":"dev-1"}]"#
        );
    }

    #[cfg(unix)]
    #[test]
    fn a_space_that_never_shows_says_why_at_its_limit() {
        // The machine stays unreachable.
        let fake = Fakes::new();
        fake.machines(serde_json::json!([machine_row(
            "dev-1",
            "instabox-dev-1",
            "connected"
        )]));
        fake.set("unreachable-1000");
        let times = CliTimes {
            show: Duration::from_millis(300),
            ..QUICK
        };
        let started = Instant::now();
        let MachineShown::Failed(why) = fake.show("dev-1", times) else {
            panic!("shown")
        };
        assert_eq!(why, "its machine dev-1 is unreachable (tried for 1 second)");
        assert!(started.elapsed() < Duration::from_secs(5));
        assert!(!fake.calls().iter().any(|c| c.starts_with("app ")));
        // The app refuses to make the space: its own words.
        let fake = Fakes::new();
        fake.machines(serde_json::json!([machine_row(
            "dev-1",
            "instabox-dev-1",
            "connected"
        )]));
        fake.set("new-fails");
        let MachineShown::Failed(why) = fake.show("dev-1", times) else {
            panic!("shown")
        };
        assert!(
            why.starts_with("space.new: unknown argument(s): name (tried for"),
            "{why}"
        );
        // A machine herdr-core no longer has ends it at once.
        let fake = Fakes::new();
        assert_eq!(
            fake.show("dev-1", QUICK),
            MachineShown::Failed("herdr-core has no machine called dev-1".into())
        );
        assert_eq!(fake.calls(), ["hc [machine] [ls] [--json]"]);
    }

    #[test]
    fn errors_read_from_either_cli() {
        let hc = br#"{"error":{"hint":"x","kind":"unreachable","message":"cannot reach box."}}"#;
        assert_eq!(
            error_of(hc, b"", ""),
            ("unreachable".into(), "cannot reach box".into())
        );
        let app = br#"{ "error": "no such space" }"#;
        assert_eq!(
            error_of(app, b"", ""),
            (String::new(), "no such space".into())
        );
        let none = b"herdr-app: no Herdr window at /x.sock: Connection refused (os error 61)\n";
        assert_eq!(
            error_of(b"", none, "").1,
            "herdr-app: no Herdr window at /x.sock: Connection refused (os error 61)"
        );
        assert_eq!(error_of(b"", b"", "").1, "It exited with an error");
        let long = format!(r#"{{"error":"{}"}}"#, "x".repeat(300));
        assert_eq!(error_of(long.as_bytes(), b"", "").1.chars().count(), 201);
    }

    /// The token starts before the 200th character of the reason and ends after it. Taken out
    /// before the cut, no part of it is left; cut first, its first characters would be.
    #[test]
    fn a_token_across_the_cut_is_taken_out_whole() {
        let token = "ibssh_AbC-12_x";
        let pad = "x".repeat(165);
        let message = format!("cannot reach instabox-dev-1: {pad} {token}@ssh.instabox.sh: denied");
        let start = message.find(token).unwrap();
        assert!(start < 200 && start + token.len() > 200, "{start}");
        let out = serde_json::json!({"error": {"kind": "unreachable", "message": message}});
        let (_, why) = error_of(out.to_string().as_bytes(), b"", token);
        assert!(!why.contains("ibssh"), "{why}");
        assert!(why.contains("***"), "{why}");
        // The same on stderr, as a last line.
        let (_, why) = error_of(b"", message.as_bytes(), token);
        assert!(!why.contains("ibssh"), "{why}");
    }

    #[cfg(unix)]
    #[test]
    fn a_failed_add_keeps_no_part_of_a_token_that_crosses_the_cut() {
        let fake = Fakes::new();
        fake.set("add-long");
        let MachineAdded::Failed(why) = fake.add(QUICK) else {
            panic!("added")
        };
        assert!(!why.contains("ibssh"), "{why}");
        assert!(why.ends_with('…'), "{why}");
        assert!(why.contains("***"), "{why}");
    }

    #[cfg(unix)]
    #[test]
    fn a_failed_space_keeps_no_part_of_the_token() {
        let fake = Fakes::new();
        fake.machines(serde_json::json!([machine_row(
            "dev-1",
            "instabox-dev-1",
            "connected"
        )]));
        fake.set("new-names-token");
        let times = CliTimes {
            show: Duration::from_millis(100),
            ..QUICK
        };
        let MachineShown::Failed(why) = fake.show("dev-1", times) else {
            panic!("shown")
        };
        assert!(!why.contains("ibssh"), "{why}");
        assert!(why.contains("***"), "{why}");
    }
}
