//! Zoes, a macOS app for coding agents. Its service, pocketd, runs the agents, and its CLI, `zoes`,
//! can add a remote machine as a host: it reads the SSH host from `~/.ssh/config`, installs
//! pocketd on the machine over SSH, and links to it. So InstaADE writes the sandbox as a host
//! there (`ssh_config`, as for Orca), starts Zoes, has its CLI add the host (`link_host`) and
//! opens `zoes://host/<id>`, which shows the host in Zoes's Settings. Zoes reaches instabox's SSH
//! gateway by itself, so nothing is forwarded. On the sandbox InstaADE installs only an
//! activity probe (`setup_script`, and `OPEN_PROBE` at Open).
//! On this computer: find the real Zoes app by its bundle identifier and signature, and read its
//! version from its `Info.plist`.

use anyhow::{Context, Result, bail};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use crate::ade::{HostLinked, OpenProbe, Platform, Probe, SshHost};
use crate::process::{RunError, command, run_bounded};

pub const ID: &str = "zoes";
pub const NAME: &str = "Zoes";
pub const SHORT_NAME: &str = "Zoes";
pub const PLATFORMS: &[Platform] = &[Platform::MacOs];
pub const DOWNLOAD_URL: &str = "https://github.com/mingo023/zoes";
pub const URL_SCHEME: &str = "zoes";

pub const SSH_HOST: SshHost = SshHost {
    watch: None,
    address: None,
    setup: Some(setup_script),
    session: None,
    link: Some(link_host),
};

// ---- this computer ----

/// The names of the bundle: releases are `Zoes.app`, older installs kept the name Anywhere. Both
/// have `BUNDLE_ID`, and a Mac can have both.
const BUNDLES: &[&str] = &["Zoes.app", "Anywhere.app"];
const VERSION_KEY: &str = "CFBundleShortVersionString";
const ID_KEY: &str = "CFBundleIdentifier";

/// The bundle identifier of the Zoes app.
pub const BUNDLE_ID: &str = "dev.mingo.anywhere";
/// The code requirement the Zoes app must meet: Zoes's identifier, signed with its Developer ID
/// (team KK9V7PRPF2). Its CLI reads the sandbox's host with the SSH token, so only that app is
/// started.
pub const REQUIREMENT: &str = r#"identifier "dev.mingo.anywhere" and anchor apple generic and certificate leaf[subject.OU] = "KK9V7PRPF2""#;
/// A signature check that takes longer counts as failed.
const VERIFY_TIMEOUT: Duration = Duration::from_secs(30);

/// Where Zoes is: a bundle in `/Applications` or `~/Applications` that `verify` accepts. None on
/// every platform but macOS.
pub fn locate() -> Option<PathBuf> {
    if !cfg!(target_os = "macos") {
        return None;
    }
    let mut dirs = vec![PathBuf::from("/Applications")];
    dirs.extend(dirs::home_dir().map(|h| h.join("Applications")));
    locate_in(&dirs, verify)
}

/// The newest Zoes bundle in `dirs`, by either name, that `verify` accepts (`ade::newest_app`).
pub fn locate_in(dirs: &[PathBuf], verify: impl Fn(&Path) -> bool) -> Option<PathBuf> {
    let apps = dirs
        .iter()
        .flat_map(|d| BUNDLES.iter().map(move |b| d.join(b)))
        .filter(|app| app.join("Contents").join("Info.plist").is_file());
    crate::ade::newest_app(apps, |app| plist_string(app, VERSION_KEY).ok(), verify)
}

/// True when the bundle at `app` is the real Zoes, read from disk each time: its `Info.plist`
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

/// The version in the bundle's `Info.plist`, such as `0.1.92`.
pub fn version(app: &Path) -> Result<String> {
    let v = plist_string(app, VERSION_KEY)?;
    if !crate::ade::t3::valid_version(&v) {
        bail!("unrecognized Zoes version: {v}");
    }
    Ok(v)
}

/// Test only: a bundle named Zoes.app in `dir` whose `Info.plist` has `id` and `version`. It has
/// no code and no signature.
#[cfg(test)]
pub(crate) fn test_bundle(dir: &Path, id: &str, version: &str) -> PathBuf {
    let mut d = plist::Dictionary::new();
    d.insert(ID_KEY.into(), id.into());
    d.insert(VERSION_KEY.into(), version.into());
    let app = dir.join(BUNDLES[0]);
    std::fs::create_dir_all(app.join("Contents")).unwrap();
    plist::Value::Dictionary(d)
        .to_file_xml(app.join("Contents").join("Info.plist"))
        .unwrap();
    app
}

// ---- this computer: the CLI adds the host ----

/// pocketd in the app bundle. It runs the `zoes` CLI only when it is started under that name
/// (`command`), which `/usr/local/bin/zoes` does as a link to it. The link may be missing or
/// lead to another copy, so the CLI of the app that `verify` accepted is used.
const CLI_IN_BUNDLE: &str = "Contents/Library/Helpers/AnywhereDaemon.app/Contents/MacOS/pocketd";
/// Where the CLI finds `ssh`.
const CLI_PATH: &str = "/usr/bin:/bin:/usr/sbin:/sbin";
/// What the CLI says when pocketd does not answer, such as while the app starts.
const NO_SERVICE: &str = "can't reach Zoes's service";
/// The exit code of a CLI that does not know the command, an older Zoes.
const EXIT_USAGE: i32 = 2;

/// The time limits of `link_host`.
#[derive(Debug, Clone, Copy)]
pub struct CliTimes {
    /// One run of `host add`. It installs pocketd on the sandbox and waits up to 3 minutes for
    /// the link to come online.
    pub add: Duration,
    /// How long pocketd has to answer after the app started, with a new run each `retry`.
    pub service: Duration,
    pub retry: Duration,
}

pub const CLI_TIMES: CliTimes = CliTimes {
    add: Duration::from_secs(200),
    service: Duration::from_secs(30),
    retry: Duration::from_secs(1),
};

/// Has the Zoes app at `app`, which `verify` accepted, add the sandbox's SSH host (`SshHost::link`).
/// macOS only. See `link_host_with`.
pub fn link_host(app: &Path, alias: &str, name: &str, secret: &str) -> HostLinked {
    if !cfg!(target_os = "macos") {
        return HostLinked::NotTried("Zoes's CLI is used on macOS only");
    }
    link_host_with(&app.join(CLI_IN_BUNDLE), alias, name, secret, CLI_TIMES)
}

/// Adds the SSH host `alias` as a Zoes host, named `name`, with the CLI at `cli`:
/// `zoes host add --json [--name=<name>] <alias>`. Zoes installs pocketd on the sandbox over the
/// host's SSH login and waits until the link is online. The run starts again while pocketd does
/// not answer, up to `CliTimes::service`, since the app may still start. Exit 2 is a CLI
/// without the command (`HostLinked::NeedsUpdate`). The run gets a bare environment (`HOME` and
/// `CLI_PATH`) and no input, and what it prints is read only with `secret`, the token in the
/// host, taken out of it.
pub fn link_host_with(
    cli: &Path,
    alias: &str,
    name: &str,
    secret: &str,
    times: CliTimes,
) -> HostLinked {
    if !cli.is_file() {
        return HostLinked::NotTried("the Zoes app has no CLI");
    }
    if !crate::ssh::plain_field(alias) {
        return HostLinked::NotTried("the SSH host's name is not plain");
    }
    let started = Instant::now();
    let ran = loop {
        let ran = run_cli(cli, alias, name, times.add);
        let unreached = matches!(&ran, Ok((Some(1), _, err)) if text(err).contains(NO_SERVICE));
        if !unreached || started.elapsed() >= times.service {
            break ran;
        }
        std::thread::sleep(times.retry);
    };
    match ran {
        Ok((Some(0), out, _)) => match host_id(&out) {
            Some(id) => HostLinked::Linked(format!("zoes://host/{id}")),
            None => HostLinked::Failed("Zoes answered in a form InstaADE does not know".into()),
        },
        Ok((Some(EXIT_USAGE), _, _)) => HostLinked::NeedsUpdate,
        Ok((_, out, err)) => {
            let said = if err.is_empty() { out } else { err };
            HostLinked::Failed(last_words(&text(&said).replace(secret, "***")))
        }
        Err(RunError::TimedOut) => HostLinked::Failed("Zoes did not finish in time".into()),
        Err(RunError::Spawn(_)) => HostLinked::Failed("Zoes's CLI did not start".into()),
    }
}

fn run_cli(
    cli: &Path,
    alias: &str,
    name: &str,
    timeout: Duration,
) -> Result<crate::process::Captured, RunError> {
    let mut cmd = command(cli);
    #[cfg(unix)]
    std::os::unix::process::CommandExt::arg0(&mut cmd, "zoes");
    cmd.args(["host", "add", "--json"]);
    if !name.trim().is_empty() {
        cmd.arg(format!("--name={}", name.trim()));
    }
    cmd.arg(alias);
    cmd.env_clear();
    if let Some(home) = dirs::home_dir() {
        cmd.env("HOME", home);
    }
    cmd.env("PATH", CLI_PATH);
    run_bounded(cmd, timeout)
}

fn text(bytes: &[u8]) -> String {
    String::from_utf8_lossy(bytes).into_owned()
}

/// The id in what `host add --json` printed, when it is the plain form Zoes gives.
fn host_id(out: &[u8]) -> Option<String> {
    let v: serde_json::Value = serde_json::from_slice(out).ok()?;
    let id = v.get("id")?.as_str()?;
    let plain = !id.is_empty() && id.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-');
    plain.then(|| id.to_string())
}

/// What a failed run said, in a line for the error: the last line it printed without the `zoes: `
/// that starts its errors, cut to 200 characters.
fn last_words(said: &str) -> String {
    let line = said
        .lines()
        .map(str::trim)
        .rfind(|l| !l.is_empty())
        .unwrap_or("It exited with an error");
    let line = line
        .strip_prefix("zoes: ")
        .unwrap_or(line)
        .trim_end_matches('.');
    let mut out: String = line.chars().take(200).collect();
    if out.chars().count() < line.chars().count() {
        out.push('…');
    }
    out
}

// ---- the sandbox ----

/// The activity probe, installed as `ACTIVITY_DIR/zoes`. It asks pocketd on the sandbox whether
/// a session works, so the sandbox does not pause under an agent while Zoes is closed here.
pub const PROBE: Probe = Probe {
    name: "zoes",
    script: include_str!("../../assets/zoes-probe"),
};

/// The probe Open installs or updates in the background (`Ade::probe_on_open`). It needs no
/// prep.
pub const OPEN_PROBE: OpenProbe = OpenProbe {
    probe: PROBE,
    prep: "",
};

/// What Install and Reconnect run on the sandbox before the mark (`SshHost::setup`): it installs
/// the probe. Zoes installs pocketd itself when the host is added, so the desktop version does
/// not apply.
pub fn setup_script(_desktop_version: &str) -> String {
    OPEN_PROBE.script()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn signed(ok: bool) -> impl Fn(&Path) -> bool {
        move |_| ok
    }

    #[test]
    fn finds_the_newest_real_app_under_either_name_and_skips_lookalikes() {
        let system = tempfile::tempdir().unwrap();
        let user = tempfile::tempdir().unwrap();
        let dirs = [system.path().to_path_buf(), user.path().to_path_buf()];
        let real = |p: &Path| verify_with(p, signed(true));
        assert_eq!(locate_in(&dirs, real), None, "not installed");
        let app = test_bundle(user.path(), BUNDLE_ID, "0.1.92");
        assert_eq!(locate_in(&dirs, real), Some(app.clone()), "~/Applications");
        test_bundle(system.path(), "dev.mingo.anywhere.evil", "9.9.9");
        assert_eq!(
            locate_in(&dirs, real),
            Some(app),
            "the lookalike is skipped"
        );
        // An older install kept the name Anywhere, and the newer app is the one found.
        let old = system.path().join("Anywhere.app");
        std::fs::rename(test_bundle(system.path(), BUNDLE_ID, "0.1.80"), &old).unwrap();
        assert_eq!(
            locate_in(&dirs, real),
            Some(user.path().join("Zoes.app")),
            "the newest wins"
        );
        std::fs::remove_dir_all(user.path().join("Zoes.app")).unwrap();
        assert_eq!(locate_in(&dirs, real), Some(old), "Anywhere.app counts");
        assert_eq!(locate_in(&dirs, |p| verify_with(p, signed(false))), None);
    }

    #[test]
    fn only_zoes_bundle_id_and_a_good_signature_pass() {
        let dir = tempfile::tempdir().unwrap();
        let good = test_bundle(dir.path(), BUNDLE_ID, "0.1.92");
        assert!(verify_with(&good, signed(true)));
        assert!(!verify_with(&good, signed(false)), "a bad signature");
        let dir = tempfile::tempdir().unwrap();
        let other = test_bundle(dir.path(), "dev.mingo.anywhere.evil", "0.1.92");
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
    fn the_requirement_names_zoes_and_its_developer() {
        assert!(REQUIREMENT.contains(r#"identifier "dev.mingo.anywhere""#));
        assert!(REQUIREMENT.contains("anchor apple generic"));
        assert!(REQUIREMENT.contains(r#"certificate leaf[subject.OU] = "KK9V7PRPF2""#));
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn codesign_turns_down_an_unsigned_lookalike() {
        let dir = tempfile::tempdir().unwrap();
        let fake = test_bundle(dir.path(), BUNDLE_ID, "0.1.92");
        assert!(!codesign_meets_requirement(&fake));
        assert!(!verify(&fake));
    }

    /// The real check against an installed Zoes, when this Mac has one. It runs codesign only;
    /// it does not open the app.
    #[cfg(target_os = "macos")]
    #[test]
    fn the_installed_zoes_passes_the_real_check() {
        let dirs = [
            PathBuf::from("/Applications"),
            dirs::home_dir().unwrap().join("Applications"),
        ];
        for app in dirs
            .iter()
            .flat_map(|d| BUNDLES.iter().map(move |b| d.join(b)))
            .filter(|app| app.join("Contents").join("Info.plist").is_file())
        {
            if plist_string(&app, ID_KEY).is_ok_and(|id| id == BUNDLE_ID) {
                assert!(verify(&app), "{} did not verify", app.display());
                assert!(version(&app).is_ok());
            }
        }
    }

    #[test]
    fn reads_the_version_from_the_bundle() {
        let dir = tempfile::tempdir().unwrap();
        let app = test_bundle(dir.path(), BUNDLE_ID, "0.1.92");
        assert_eq!(version(&app).unwrap(), "0.1.92");
        let dir = tempfile::tempdir().unwrap();
        let app = test_bundle(dir.path(), BUNDLE_ID, "1.0; rm -rf /");
        assert!(version(&app).is_err());
        assert!(version(&dir.path().join("none.app")).is_err());
    }

    #[test]
    fn locate_and_the_signature_check_need_macos() {
        if !cfg!(target_os = "macos") {
            assert!(!codesign_meets_requirement(Path::new("Zoes.app")));
            assert_eq!(locate(), None);
        }
    }

    #[test]
    fn the_setup_installs_the_probe_where_instabox_runs_it() {
        let s = setup_script("0.1.92");
        assert_eq!(
            s,
            setup_script("ignored"),
            "the desktop version does not matter"
        );
        assert_eq!(SSH_HOST.setup.map(|f| f("0.1.92")), Some(s.clone()));
        assert_eq!(PROBE.path(), "/usr/local/lib/instabox/activity.d/zoes");
        assert_eq!(s, OPEN_PROBE.script());
        assert_eq!(OPEN_PROBE.prep, "");
        let probe = PROBE.script.strip_suffix('\n').unwrap();
        assert!(s.contains(&format!("\n{probe}\n")));
    }

    #[test]
    fn the_probe_is_python_with_unix_line_ends() {
        assert!(PROBE.script.starts_with("#!/usr/bin/env python3\n"));
        assert!(PROBE.script.contains("\"session\", \"list\", \"--json\""));
        // A CRLF checkout (Windows) would break the script on the sandbox.
        assert!(!PROBE.script.contains('\r'));
        assert!(!PROBE.script.contains("INSTABOX_PROBE_EOF"));
    }

    #[cfg(unix)]
    mod probe {
        use super::*;
        use std::os::unix::fs::PermissionsExt;

        /// The probe run as instabox-guest-agent runs it, in `home`: its stdout, or None when it
        /// failed (or there is no python3).
        fn run(home: &Path) -> Option<serde_json::Value> {
            let Ok(python) = which::which("python3") else {
                eprintln!("python3 not found: skipped");
                return None;
            };
            let script = home.join("probe.py");
            std::fs::write(&script, PROBE.script).unwrap();
            let out = std::process::Command::new(python)
                .arg(&script)
                .env_clear()
                .env("HOME", home)
                .env("PATH", "/usr/local/bin:/usr/bin:/bin")
                .current_dir(home)
                .output()
                .unwrap();
            out.status
                .success()
                .then(|| serde_json::from_slice(&out.stdout).unwrap())
        }

        /// pocketd's socket and a `zoes` that prints `sessions` and logs its environment.
        fn pocketd(home: &Path, sessions: serde_json::Value) {
            let dir = home.join(".zoes");
            std::fs::create_dir_all(dir.join("bin")).unwrap();
            std::fs::write(dir.join("pocketd.sock"), "").unwrap();
            let cli = dir.join("bin").join("zoes");
            std::fs::write(
                &cli,
                format!(
                    "#!/bin/sh\necho \"$* $POCKETD_SOCK\" >> '{}'\ncat <<'EOF'\n{sessions}\nEOF\n",
                    home.join("cli.log").display()
                ),
            )
            .unwrap();
            std::fs::set_permissions(&cli, std::fs::Permissions::from_mode(0o755)).unwrap();
        }

        fn session(status: &str, updated_at: i64) -> serde_json::Value {
            serde_json::json!({"id": "a1", "status": status, "updatedAt": updated_at})
        }

        fn now() -> i64 {
            chrono::Utc::now().timestamp_millis()
        }

        #[test]
        fn the_probe_is_idle_without_pocketd_and_never_calls_the_cli() {
            let home = tempfile::tempdir().unwrap();
            let Some(answer) = run(home.path()) else {
                return;
            };
            assert_eq!(
                answer,
                serde_json::json!({"busy": false, "reason": "pocketd not running"})
            );
            assert!(!home.path().join("cli.log").exists());
        }

        #[test]
        fn the_probe_is_busy_while_a_session_works() {
            let home = tempfile::tempdir().unwrap();
            let t = now();
            pocketd(
                home.path(),
                serde_json::json!([
                    session("idle", t - 10),
                    session("working", t - 5),
                    session("working", t - 1000),
                    session("needsYou", t - 2),
                ]),
            );
            let Some(answer) = run(home.path()) else {
                return;
            };
            assert_eq!(
                answer,
                serde_json::json!({"busy": true, "reason": "2 sessions working", "seq": t - 2})
            );
            let log = std::fs::read_to_string(home.path().join("cli.log")).unwrap();
            let sock = home.path().join(".zoes/pocketd.sock");
            assert_eq!(
                log.trim(),
                format!("session list --json {}", sock.display())
            );
        }

        #[test]
        fn a_session_that_waits_or_is_done_is_idle() {
            let home = tempfile::tempdir().unwrap();
            let t = now();
            pocketd(
                home.path(),
                serde_json::json!([
                    session("needsYou", t),
                    session("idle", t - 1),
                    session("working", t - 1)
                ]),
            );
            let Some(answer) = run(home.path()) else {
                return;
            };
            assert_eq!(answer["busy"], true, "one still works");
            pocketd(
                home.path(),
                serde_json::json!([session("needsYou", t), session("idle", t)]),
            );
            let answer = run(home.path()).unwrap();
            assert_eq!(
                answer,
                serde_json::json!({"busy": false, "reason": "no sessions working", "seq": t})
            );
            pocketd(home.path(), serde_json::json!([]));
            assert_eq!(run(home.path()).unwrap()["busy"], false);
        }

        #[test]
        fn a_session_stuck_in_working_for_six_hours_does_not_keep_the_sandbox_awake() {
            let home = tempfile::tempdir().unwrap();
            let hour = 60 * 60 * 1000;
            pocketd(
                home.path(),
                serde_json::json!([session("working", now() - 7 * hour)]),
            );
            let Some(answer) = run(home.path()) else {
                return;
            };
            assert_eq!(answer["busy"], false);
            pocketd(
                home.path(),
                serde_json::json!([session("working", now() - 5 * hour)]),
            );
            assert_eq!(run(home.path()).unwrap()["busy"], true);
        }

        #[test]
        fn a_cli_that_fails_fails_the_probe() {
            let home = tempfile::tempdir().unwrap();
            pocketd(home.path(), serde_json::json!([]));
            let cli = home.path().join(".zoes/bin/zoes");
            std::fs::write(&cli, "#!/bin/sh\nexit 1\n").unwrap();
            if let Some(answer) = run(home.path()) {
                panic!("the probe should fail, not say {answer}");
            }
        }
    }

    #[cfg(unix)]
    mod cli {
        use super::*;
        use std::os::unix::fs::PermissionsExt;

        const FAST: CliTimes = CliTimes {
            add: Duration::from_secs(10),
            service: Duration::from_secs(5),
            retry: Duration::from_millis(20),
        };

        /// A CLI that logs its arguments and environment to files in `dir`, then runs `body`. A
        /// script cannot see the name it was started under, so that one is not tested here.
        fn fake(dir: &Path, body: &str) -> PathBuf {
            let cli = dir.join("pocketd");
            let log = dir.join("log");
            let env = dir.join("env");
            std::fs::write(
                &cli,
                format!(
                    "#!/bin/sh\necho \"$*\" >> '{}'\nenv > '{}'\n{body}\n",
                    log.display(),
                    env.display()
                ),
            )
            .unwrap();
            std::fs::set_permissions(&cli, std::fs::Permissions::from_mode(0o755)).unwrap();
            cli
        }

        fn calls(dir: &Path) -> Vec<String> {
            std::fs::read_to_string(dir.join("log"))
                .unwrap_or_default()
                .lines()
                .map(str::to_string)
                .collect()
        }

        fn link(cli: &Path) -> HostLinked {
            link_host_with(cli, "instabox-dev-1", "dev 1", "ibssh_secret", FAST)
        }

        #[test]
        fn it_adds_the_host_as_zoes_and_links_to_it() {
            let dir = tempfile::tempdir().unwrap();
            let cli = fake(
                dir.path(),
                r#"echo '{"id": "h-7f3a", "name": "dev 1", "link": "online"}'"#,
            );
            let linked = link_host_with(&cli, "instabox-dev-1", " dev 1 ", "ibssh_secret", FAST);
            assert_eq!(linked, HostLinked::Linked("zoes://host/h-7f3a".into()));
            // The flags come before the alias.
            assert_eq!(
                calls(dir.path()),
                ["host add --json --name=dev 1 instabox-dev-1"]
            );
        }

        #[test]
        fn the_name_is_left_out_when_blank() {
            let dir = tempfile::tempdir().unwrap();
            let cli = fake(dir.path(), r#"echo '{"id": "h1"}'"#);
            link_host_with(&cli, "instabox-dev-1", "  ", "t", FAST);
            assert_eq!(calls(dir.path()), ["host add --json instabox-dev-1"]);
        }

        #[test]
        fn the_cli_gets_only_home_and_a_path() {
            let dir = tempfile::tempdir().unwrap();
            let cli = fake(dir.path(), r#"echo '{"id": "h1"}'"#);
            link(&cli);
            let env = std::fs::read_to_string(dir.path().join("env")).unwrap();
            assert!(
                env.contains("PATH=/usr/bin:/bin:/usr/sbin:/sbin\n"),
                "{env}"
            );
            assert!(env.contains("HOME="), "{env}");
            assert!(!env.contains("USER="), "{env}");
            assert!(!env.contains("TMPDIR="), "{env}");
        }

        #[test]
        fn an_older_zoes_that_does_not_know_the_command_needs_an_update() {
            let dir = tempfile::tempdir().unwrap();
            let cli = fake(
                dir.path(),
                "echo 'usage: zoes project list [--json]' >&2\nexit 2",
            );
            assert_eq!(link(&cli), HostLinked::NeedsUpdate);
            assert_eq!(calls(dir.path()).len(), 1, "not tried again");
        }

        #[test]
        fn a_failure_says_what_zoes_said_without_the_token() {
            let dir = tempfile::tempdir().unwrap();
            let cli = fake(
                dir.path(),
                "echo \"zoes: can't install on dev 1: ssh ibssh_secret@ssh.instabox.sh: denied.\" >&2\nexit 1",
            );
            assert_eq!(
                link(&cli),
                HostLinked::Failed(
                    "can't install on dev 1: ssh ***@ssh.instabox.sh: denied".into()
                )
            );
            let cli = fake(dir.path(), "exit 1");
            assert_eq!(
                link(&cli),
                HostLinked::Failed("It exited with an error".into())
            );
            let cli = fake(
                dir.path(),
                &format!("echo zoes: {} >&2\nexit 1", "x".repeat(300)),
            );
            let HostLinked::Failed(why) = link(&cli) else {
                panic!("a failure");
            };
            assert_eq!(why.chars().count(), 201, "cut to 200 and an ellipsis");
        }

        #[test]
        fn it_asks_again_while_pocketd_starts() {
            let dir = tempfile::tempdir().unwrap();
            let tries = dir.path().join("tries");
            let body = format!(
                "echo x >> '{tries}'\nif [ \"$(wc -l < '{tries}')\" -lt 3 ]; then\n  echo \"zoes: can't reach Zoes's service at /s: no such file\" >&2\n  exit 1\nfi\necho '{{\"id\": \"h1\"}}'",
                tries = tries.display()
            );
            let cli = fake(dir.path(), &body);
            assert_eq!(link(&cli), HostLinked::Linked("zoes://host/h1".into()));
            assert_eq!(calls(dir.path()).len(), 3);
        }

        #[test]
        fn it_gives_up_on_a_service_that_never_answers() {
            let dir = tempfile::tempdir().unwrap();
            let cli = fake(
                dir.path(),
                "echo \"zoes: can't reach Zoes's service at /s: refused\" >&2\nexit 1",
            );
            let times = CliTimes {
                service: Duration::from_millis(100),
                ..FAST
            };
            let linked = link_host_with(&cli, "instabox-dev-1", "dev", "ibssh_secret", times);
            let HostLinked::Failed(why) = linked else {
                panic!("a failure");
            };
            assert!(why.starts_with("can't reach Zoes's service"), "{why}");
        }

        #[test]
        fn any_other_failure_is_not_asked_again() {
            let dir = tempfile::tempdir().unwrap();
            let cli = fake(dir.path(), "echo 'zoes: boom' >&2\nexit 1");
            link(&cli);
            assert_eq!(calls(dir.path()).len(), 1);
        }

        #[test]
        fn an_answer_in_an_unknown_form_or_with_an_odd_id_links_nothing() {
            let dir = tempfile::tempdir().unwrap();
            for out in [
                "not json",
                "{}",
                r#"{"id": 7}"#,
                r#"{"id": ""}"#,
                r#"{"id": "a/b"}"#,
            ] {
                let cli = fake(dir.path(), &format!("echo '{out}'"));
                assert!(matches!(link(&cli), HostLinked::Failed(_)), "{out}");
            }
        }

        #[test]
        fn it_does_not_try_without_a_cli_or_with_an_alias_that_is_not_plain() {
            let dir = tempfile::tempdir().unwrap();
            let missing = dir.path().join("none");
            assert!(matches!(link(&missing), HostLinked::NotTried(_)));
            let cli = fake(dir.path(), "exit 0");
            for alias in ["--json", "a b", "a;b", ""] {
                let r = link_host_with(&cli, alias, "dev", "t", FAST);
                assert!(matches!(r, HostLinked::NotTried(_)), "{alias:?}");
            }
            assert!(calls(dir.path()).is_empty());
        }

        #[test]
        fn a_cli_that_runs_too_long_is_stopped() {
            let dir = tempfile::tempdir().unwrap();
            let cli = fake(dir.path(), "sleep 5");
            let times = CliTimes {
                add: Duration::from_millis(200),
                ..FAST
            };
            let r = link_host_with(&cli, "instabox-dev-1", "dev", "t", times);
            assert_eq!(r, HostLinked::Failed("Zoes did not finish in time".into()));
        }
    }
}
