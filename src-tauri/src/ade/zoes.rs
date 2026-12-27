//! Zoes, an app for coding agents on macOS, Windows and Linux. Its service, pocketd, runs the
//! agents, and its CLI, `zoes`, can add a remote machine as a host: it reads the SSH host from
//! `~/.ssh/config`, installs pocketd on the machine over SSH, and links to it. So InstaADE
//! writes the sandbox as a host there (`ssh_config`, as for Orca), starts Zoes, has its CLI add
//! the host (`link_host`) and, on macOS, opens `zoes://host/<id>`, which shows the host in Zoes's
//! Settings. Off macOS Zoes has no such link, so the host shows in its Machines list as the app
//! runs. Zoes reaches instabox's SSH gateway by itself, so nothing is forwarded. On the sandbox
//! InstaADE installs only an activity probe (`setup_script`, and `OPEN_PROBE` at Open).
//! On this computer, macOS: find the real Zoes app by its bundle identifier and signature, and
//! read its version from its `Info.plist`. Windows and Linux: Zoes is an archive the user
//! unpacks anywhere, unsigned, and each launch records where `pocket-desktop` is (a Start Menu
//! shortcut, a `.desktop` entry). The pocketd beside it gives the version and runs the CLI.

use anyhow::{Context, Result, bail};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use crate::ade::{HostLinked, OpenProbe, Platform, Probe, SshHost};
use crate::process::{RunError, command, run_bounded};

pub const ID: &str = "zoes";
pub const NAME: &str = "Zoes";
pub const SHORT_NAME: &str = "Zoes";
pub const PLATFORMS: &[Platform] = &[Platform::MacOs, Platform::Windows, Platform::Linux];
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

/// Where Zoes is: on macOS a bundle in `/Applications` or `~/Applications` that `verify` accepts,
/// elsewhere the `pocket-desktop` that the app recorded at its last launch (`recorded_app`), when
/// `verify` accepts it.
pub fn locate() -> Option<PathBuf> {
    if cfg!(target_os = "macos") {
        let mut dirs = vec![PathBuf::from("/Applications")];
        dirs.extend(dirs::home_dir().map(|h| h.join("Applications")));
        locate_in(&dirs, verify)
    } else {
        recorded_app().filter(|app| verify(app))
    }
}

/// The newest Zoes bundle in `dirs`, by either name, that `verify` accepts (`ade::newest_app`).
pub fn locate_in(dirs: &[PathBuf], verify: impl Fn(&Path) -> bool) -> Option<PathBuf> {
    let apps = dirs
        .iter()
        .flat_map(|d| BUNDLES.iter().map(move |b| d.join(b)))
        .filter(|app| app.join("Contents").join("Info.plist").is_file());
    crate::ade::newest_app(apps, |app| plist_string(app, VERSION_KEY).ok(), verify)
}

/// True when `app` is the real Zoes, read from disk each time. macOS: its `Info.plist` names
/// `BUNDLE_ID`, and codesign finds its signature valid and meeting `REQUIREMENT`; blocks for a
/// few seconds. Elsewhere Zoes is unsigned, so `pocket-desktop` and the pocketd beside it are
/// files (`verify_beside`).
pub fn verify(app: &Path) -> bool {
    if cfg!(target_os = "macos") {
        verify_with(app, codesign_meets_requirement)
    } else {
        verify_beside(app)
    }
}

/// The check of `verify` off macOS: `app` and the pocketd beside it exist. Nothing more can be
/// told of an unsigned app, and Open hands it no token: the host in the SSH config holds it.
pub fn verify_beside(app: &Path) -> bool {
    app.is_file() && pocketd_beside(app).is_file()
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

/// The version of the Zoes app at `app`, such as `0.1.92`: from the bundle's `Info.plist` on
/// macOS, from `pocketd --version` elsewhere.
pub fn version(app: &Path) -> Result<String> {
    let v = if cfg!(target_os = "macos") {
        plist_string(app, VERSION_KEY)?
    } else {
        pocketd_version(&pocketd_beside(app))?
    };
    if !crate::ade::t3::valid_version(&v) {
        bail!("unrecognized Zoes version: {v}");
    }
    Ok(v)
}

// ---- this computer: Windows and Linux ----

/// The programs of the app, and of its service and CLI, side by side in the archive's `Zoes/`
/// folder.
#[cfg(any(target_os = "linux", windows, test))]
const APP_EXE: &str = if cfg!(windows) {
    "pocket-desktop.exe"
} else {
    "pocket-desktop"
};
const POCKETD_EXE: &str = if cfg!(windows) {
    "pocketd.exe"
} else {
    "pocketd"
};
/// A stuck `pocketd --version` counts as not found after this long, so it cannot hang startup.
const VERSION_TIMEOUT: Duration = Duration::from_secs(5);

/// The pocketd beside the app at `app`. It may not exist.
fn pocketd_beside(app: &Path) -> PathBuf {
    app.with_file_name(POCKETD_EXE)
}

/// Parses `pocketd 0.1.93` into `0.1.93`.
pub fn parse_pocketd_version(out: &str) -> Option<String> {
    let v = out
        .trim()
        .strip_prefix("pocketd ")?
        .split_whitespace()
        .next()?;
    v.starts_with(|c: char| c.is_ascii_digit())
        .then(|| v.to_string())
}

fn pocketd_version(pocketd: &Path) -> Result<String> {
    let mut cmd = command(pocketd);
    cmd.arg("--version");
    match run_bounded(cmd, VERSION_TIMEOUT) {
        Ok((Some(0), out, _)) => parse_pocketd_version(&text(&out))
            .with_context(|| format!("unrecognized version output: {}", text(&out).trim())),
        Ok((code, _, _)) => bail!("{} --version exited with {code:?}", pocketd.display()),
        Err(RunError::Spawn(e)) => bail!("failed to run {}: {e}", pocketd.display()),
        Err(RunError::TimedOut) => bail!("{} --version did not answer", pocketd.display()),
    }
}

/// The `Exec` of the `.desktop` entry that Zoes on Linux writes at each launch, as
/// `Exec="<path to pocket-desktop>"`. In the quotes it puts a backslash before `"`, `` ` ``, `$`
/// and `\`, and doubles `%` (the desktop entry spec's Exec quoting), and the key's own escaping
/// doubles every backslash again. None when the line is missing, is not quoted or holds no full
/// path.
pub fn desktop_exec(entry: &str) -> Option<PathBuf> {
    let value = entry.lines().find_map(|l| l.strip_prefix("Exec="))?;
    let value = unescape_value(value);
    let mut chars = value.strip_prefix('"')?.chars();
    let mut path = String::new();
    loop {
        match chars.next()? {
            '"' => break,
            '\\' => path.push(chars.next()?),
            '%' => {
                (chars.next()? == '%').then_some(())?;
                path.push('%');
            }
            c => path.push(c),
        }
    }
    let path = PathBuf::from(path);
    path.is_absolute().then_some(path)
}

/// A desktop entry string value with its escapes (`\s`, `\n`, `\t`, `\r`, `\\`) resolved.
fn unescape_value(value: &str) -> String {
    let mut out = String::new();
    let mut chars = value.chars();
    while let Some(c) = chars.next() {
        if c != '\\' {
            out.push(c);
            continue;
        }
        match chars.next() {
            Some('s') => out.push(' '),
            Some('n') => out.push('\n'),
            Some('t') => out.push('\t'),
            Some('r') => out.push('\r'),
            Some(other) => out.push(other),
            None => out.push('\\'),
        }
    }
    out
}

/// The `pocket-desktop` that Zoes recorded at its last launch, whether it still exists or not.
#[cfg(not(windows))]
fn recorded_app() -> Option<PathBuf> {
    let entry = dirs::data_dir()?
        .join("applications")
        .join(format!("{BUNDLE_ID}.desktop"));
    desktop_exec(&std::fs::read_to_string(entry).ok()?)
}

/// The `pocket-desktop.exe` that the Start Menu shortcut `Zoes.lnk` leads to, which PowerShell
/// reads, since a `.lnk` is a binary format.
#[cfg(windows)]
fn recorded_app() -> Option<PathBuf> {
    let lnk = dirs::config_dir()?
        .join("Microsoft")
        .join("Windows")
        .join("Start Menu")
        .join("Programs")
        .join("Zoes.lnk");
    let mut cmd = crate::clipboard::powershell();
    // The path goes in the environment, so no quoting can change what the script runs.
    cmd.env("ZOES_LNK", lnk).arg(
        "[Console]::OutputEncoding = [Text.Encoding]::UTF8; \
         (New-Object -ComObject WScript.Shell).CreateShortcut($env:ZOES_LNK).TargetPath",
    );
    match run_bounded(cmd, VERSION_TIMEOUT) {
        Ok((Some(0), out, _)) => shortcut_target(&text(&out)),
        _ => None,
    }
}

/// The target PowerShell printed: one full path, maybe after a byte order mark.
pub fn shortcut_target(out: &str) -> Option<PathBuf> {
    let path = PathBuf::from(out.trim().trim_start_matches('\u{feff}'));
    path.is_absolute().then_some(path)
}

/// True when the app runs now, from any folder: a process named `pocket-desktop`. False on
/// macOS, where Open always opens the app, which only brings a running one forward.
pub fn running() -> bool {
    #[cfg(target_os = "linux")]
    {
        // The kernel keeps the first 15 characters of a program's name in `comm`.
        std::fs::read_dir("/proc").is_ok_and(|procs| {
            procs.flatten().any(|p| {
                std::fs::read_to_string(p.path().join("comm"))
                    .is_ok_and(|c| c.trim_end() == APP_EXE)
            })
        })
    }
    #[cfg(windows)]
    {
        let root = std::env::var_os("SystemRoot").unwrap_or_else(|| "C:\\Windows".into());
        let mut cmd = command(Path::new(&root).join(r"System32\tasklist.exe"));
        cmd.args([
            "/FI",
            &format!("IMAGENAME eq {APP_EXE}"),
            "/NH",
            "/FO",
            "CSV",
        ]);
        match run_bounded(cmd, VERSION_TIMEOUT) {
            Ok((Some(0), out, _)) => tasklist_names_app(&text(&out)),
            // A check that failed counts as running: the app is not started twice.
            _ => true,
        }
    }
    #[cfg(not(any(target_os = "linux", windows)))]
    {
        false
    }
}

/// True when `tasklist /FO CSV /NH` lists the app, as a row that begins with its name in quotes.
#[cfg(any(windows, test))]
fn tasklist_names_app(out: &str) -> bool {
    let row = format!("\"{APP_EXE}\"");
    out.lines().any(|l| l.trim().starts_with(&row))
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
/// (`Cli::Named`), which `/usr/local/bin/zoes` does as a link to it. The link may be missing or
/// lead to another copy, so the CLI of the app that `verify` accepted is used.
const CLI_IN_BUNDLE: &str = "Contents/Library/Helpers/AnywhereDaemon.app/Contents/MacOS/pocketd";
/// Where the CLI finds `ssh`.
#[cfg(unix)]
const CLI_PATH: &str = "/usr/bin:/bin:/usr/sbin:/sbin";
/// What the CLI says when pocketd does not answer, such as while the app starts.
const NO_SERVICE: &str = "can't reach Zoes's service";
/// The exit code of a CLI that does not know the command, an older Zoes.
const EXIT_USAGE: i32 = 2;

/// How pocketd is started to run the CLI.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Cli {
    /// Under the name `zoes` (macOS, Linux).
    Named,
    /// As `pocketd zoes <args>`, since Windows cannot set the name. It needs Zoes 0.1.94 or
    /// later: an older one exits with 2, as for any command it does not know.
    Subcommand,
}

/// The time limits of `link_host`.
#[derive(Debug, Clone, Copy)]
pub struct CliTimes {
    /// One run of `host add`. Zoes 0.1.94 installs pocketd on the sandbox and waits up to 3
    /// minutes for the link to come online; from 0.1.95 it returns at once.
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

/// Has the Zoes app at `app`, which `verify` accepted, add the sandbox's SSH host
/// (`SshHost::link`), with the pocketd in the bundle (macOS) or beside the app. See
/// `link_host_with`. Only the macOS app opens `zoes://` links, so elsewhere no link comes back.
pub fn link_host(app: &Path, alias: &str, name: &str, secret: &str) -> HostLinked {
    let linked = if cfg!(target_os = "macos") {
        let cli = app.join(CLI_IN_BUNDLE);
        link_host_with(&cli, Cli::Named, alias, name, secret, CLI_TIMES)
    } else {
        let cli = if cfg!(windows) {
            Cli::Subcommand
        } else {
            Cli::Named
        };
        link_host_with(&pocketd_beside(app), cli, alias, name, secret, CLI_TIMES)
    };
    match linked {
        HostLinked::Linked(_) if !cfg!(target_os = "macos") => HostLinked::Linked(None),
        other => other,
    }
}

/// Adds the SSH host `alias` as a Zoes host, named `name`, with the pocketd at `cli` started as
/// `via` says: `zoes host add --json [--name=<name>] <alias>` (`cli_args`). Zoes installs
/// pocketd on the sandbox over the host's SSH login and waits until the link is online. The run
/// starts again while pocketd does not answer, up to `CliTimes::service`, since the app may
/// still start. Exit 2 is a CLI without the command (`HostLinked::NeedsUpdate`). The run gets
/// no input and, except on Windows, a bare environment (`HOME` and `CLI_PATH`). What it prints
/// is read only with `secret`, the token in the host, taken out of it.
fn link_host_with(
    cli: &Path,
    via: Cli,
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
        let ran = run_cli(cli, via, alias, name, times.add);
        let unreached = matches!(&ran, Ok((Some(1), _, err)) if text(err).contains(NO_SERVICE));
        if !unreached || started.elapsed() >= times.service {
            break ran;
        }
        std::thread::sleep(times.retry);
    };
    match ran {
        Ok((Some(0), out, _)) => match host_id(&out) {
            Some(id) => HostLinked::Linked(Some(format!("zoes://host/{id}"))),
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

/// The arguments of the CLI that add the host `alias`, named `name` unless that is blank. The
/// flags come before the alias.
fn cli_args(via: Cli, alias: &str, name: &str) -> Vec<String> {
    let mut args: Vec<String> = Vec::new();
    if via == Cli::Subcommand {
        args.push("zoes".into());
    }
    args.extend(["host", "add", "--json"].map(String::from));
    if !name.trim().is_empty() {
        args.push(format!("--name={}", name.trim()));
    }
    args.push(alias.into());
    args
}

fn run_cli(
    cli: &Path,
    via: Cli,
    alias: &str,
    name: &str,
    timeout: Duration,
) -> Result<crate::process::Captured, RunError> {
    let mut cmd = command(cli);
    #[cfg(unix)]
    if via == Cli::Named {
        std::os::unix::process::CommandExt::arg0(&mut cmd, "zoes");
    }
    cmd.args(cli_args(via, alias, name));
    // Windows keeps its environment: the CLI needs its profile folder and `ssh` on the path.
    #[cfg(unix)]
    {
        cmd.env_clear();
        if let Some(home) = dirs::home_dir() {
            cmd.env("HOME", home);
        }
        cmd.env("PATH", CLI_PATH);
    }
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

    #[cfg(target_os = "macos")]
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
    fn the_signature_check_needs_macos() {
        if !cfg!(target_os = "macos") {
            assert!(!codesign_meets_requirement(Path::new("Zoes.app")));
        }
    }

    #[test]
    fn pocketd_is_the_file_beside_the_app() {
        let dir = tempfile::tempdir().unwrap();
        let app = dir.path().join("Zoes").join(APP_EXE);
        assert_eq!(
            pocketd_beside(&app),
            dir.path().join("Zoes").join(POCKETD_EXE)
        );
        std::fs::create_dir(dir.path().join("Zoes")).unwrap();
        assert!(!verify_beside(&app), "no files");
        std::fs::write(&app, "").unwrap();
        assert!(!verify_beside(&app), "no pocketd");
        std::fs::write(pocketd_beside(&app), "").unwrap();
        assert!(verify_beside(&app));
        std::fs::remove_file(&app).unwrap();
        assert!(!verify_beside(&app), "no app");
        // Off macOS this is `verify`'s whole check.
        std::fs::write(&app, "").unwrap();
        assert_eq!(verify(&app), !cfg!(target_os = "macos"));
    }

    #[test]
    fn the_version_is_what_pocketd_prints() {
        assert_eq!(
            parse_pocketd_version("pocketd 0.1.93\n").as_deref(),
            Some("0.1.93")
        );
        assert_eq!(
            parse_pocketd_version("pocketd 0.1.94-rc.1 (abc)").as_deref(),
            Some("0.1.94-rc.1")
        );
        for out in ["", "pocketd", "pocketd dev", "zoes 0.1.93", "0.1.93"] {
            assert_eq!(parse_pocketd_version(out), None, "{out:?}");
        }
    }

    #[test]
    fn the_desktop_entry_gives_the_path_of_the_app() {
        let entry = |exec: &str| {
            format!("[Desktop Entry]\nType=Application\nName=Zoes\nExec={exec}\nTerminal=false\n")
        };
        assert_eq!(
            desktop_exec(&entry(r#""/home/me/Zoes/pocket-desktop""#)),
            Some(PathBuf::from("/home/me/Zoes/pocket-desktop"))
        );
        assert_eq!(
            desktop_exec(&entry(r#""/home/me/My Zoes/pocket-desktop""#)),
            Some(PathBuf::from("/home/me/My Zoes/pocket-desktop"))
        );
        // `"`, `$` and `\` in the path: Exec quoting, then the key's escaping on top; `%` doubled.
        assert_eq!(
            desktop_exec(&entry(r#""/h/a\\"b\\$c\\\\d%%/pocket-desktop""#)),
            Some(PathBuf::from(r#"/h/a"b$c\d%/pocket-desktop"#))
        );
    }

    #[test]
    fn a_desktop_entry_that_names_no_full_path_gives_none() {
        for exec in [
            "",
            "/home/me/Zoes/pocket-desktop",
            r#""pocket-desktop""#,
            r#""/home/me/Zoes/pocket-desktop"#,
            r#""/h/50%/pocket-desktop""#,
        ] {
            assert_eq!(desktop_exec(&format!("Exec={exec}\n")), None, "{exec:?}");
        }
        assert_eq!(desktop_exec("[Desktop Entry]\nName=Zoes\n"), None);
    }

    #[test]
    fn the_shortcut_target_is_one_full_path() {
        assert_eq!(
            shortcut_target("\u{feff}C:\\Users\\me\\Zoes\\pocket-desktop.exe\r\n").is_some(),
            cfg!(windows)
        );
        assert_eq!(shortcut_target(""), None);
        assert_eq!(shortcut_target("pocket-desktop.exe\r\n"), None);
    }

    #[test]
    fn tasklist_lists_the_app_by_its_name() {
        let row = format!("\"{APP_EXE}\",\"1234\",\"Console\",\"1\",\"90,000 K\"\r\n");
        assert!(tasklist_names_app(&row));
        assert!(!tasklist_names_app(
            "INFO: No tasks are running which match the specified criteria.\r\n"
        ));
        assert!(!tasklist_names_app(&format!("\"x-{APP_EXE}\",\"1\"\r\n")));
    }

    #[test]
    fn the_cli_is_started_as_zoes_or_as_a_pocketd_subcommand() {
        assert_eq!(
            cli_args(Cli::Named, "instabox-dev-1", " dev 1 "),
            ["host", "add", "--json", "--name=dev 1", "instabox-dev-1"]
        );
        assert_eq!(
            cli_args(Cli::Subcommand, "instabox-dev-1", " dev 1 "),
            [
                "zoes",
                "host",
                "add",
                "--json",
                "--name=dev 1",
                "instabox-dev-1"
            ]
        );
        assert_eq!(
            cli_args(Cli::Subcommand, "a", "  "),
            ["zoes", "host", "add", "--json", "a"]
        );
    }

    #[test]
    fn the_start_is_decided_by_whether_the_app_runs() {
        if !cfg!(any(target_os = "linux", windows)) {
            assert!(!running(), "macOS always opens the app");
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
            link_host_with(
                cli,
                Cli::Named,
                "instabox-dev-1",
                "dev 1",
                "ibssh_secret",
                FAST,
            )
        }

        #[test]
        fn it_adds_the_host_as_zoes_and_links_to_it() {
            let dir = tempfile::tempdir().unwrap();
            let cli = fake(
                dir.path(),
                r#"echo '{"id": "h-7f3a", "name": "dev 1", "link": "online"}'"#,
            );
            let linked = link_host_with(
                &cli,
                Cli::Named,
                "instabox-dev-1",
                " dev 1 ",
                "ibssh_secret",
                FAST,
            );
            assert_eq!(
                linked,
                HostLinked::Linked(Some("zoes://host/h-7f3a".into()))
            );
            // The flags come before the alias.
            assert_eq!(
                calls(dir.path()),
                ["host add --json --name=dev 1 instabox-dev-1"]
            );
        }

        #[test]
        fn windows_runs_the_cli_as_a_pocketd_subcommand() {
            let dir = tempfile::tempdir().unwrap();
            let cli = fake(dir.path(), r#"echo '{"id": "h-7f3a"}'"#);
            let linked = link_host_with(
                &cli,
                Cli::Subcommand,
                "instabox-dev-1",
                "dev 1",
                "ibssh_secret",
                FAST,
            );
            assert_eq!(
                linked,
                HostLinked::Linked(Some("zoes://host/h-7f3a".into()))
            );
            assert_eq!(
                calls(dir.path()),
                ["zoes host add --json --name=dev 1 instabox-dev-1"]
            );
        }

        #[test]
        fn the_name_is_left_out_when_blank() {
            let dir = tempfile::tempdir().unwrap();
            let cli = fake(dir.path(), r#"echo '{"id": "h1"}'"#);
            link_host_with(&cli, Cli::Named, "instabox-dev-1", "  ", "t", FAST);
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
            // An older Windows Zoes does not know `pocketd zoes` and exits the same way.
            let old = link_host_with(&cli, Cli::Subcommand, "instabox-dev-1", "dev", "t", FAST);
            assert_eq!(old, HostLinked::NeedsUpdate);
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
            assert_eq!(
                link(&cli),
                HostLinked::Linked(Some("zoes://host/h1".into()))
            );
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
            let linked = link_host_with(
                &cli,
                Cli::Named,
                "instabox-dev-1",
                "dev",
                "ibssh_secret",
                times,
            );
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
                let r = link_host_with(&cli, Cli::Named, alias, "dev", "t", FAST);
                assert!(matches!(r, HostLinked::NotTried(_)), "{alias:?}");
            }
            assert!(calls(dir.path()).is_empty());
        }

        #[test]
        fn the_version_comes_from_the_pocketd_beside_the_app() {
            let dir = tempfile::tempdir().unwrap();
            let cli = fake(dir.path(), "echo 'pocketd 0.1.93'");
            assert_eq!(pocketd_version(&cli).unwrap(), "0.1.93");
            assert_eq!(calls(dir.path()), ["--version"]);
            let cli = fake(dir.path(), "echo 'pocketd'");
            assert!(pocketd_version(&cli).is_err());
            let cli = fake(dir.path(), "exit 1");
            assert!(pocketd_version(&cli).is_err());
            assert!(pocketd_version(&dir.path().join("none")).is_err());
        }

        #[test]
        fn a_cli_that_runs_too_long_is_stopped() {
            let dir = tempfile::tempdir().unwrap();
            let cli = fake(dir.path(), "sleep 5");
            let times = CliTimes {
                add: Duration::from_millis(200),
                ..FAST
            };
            let r = link_host_with(&cli, Cli::Named, "instabox-dev-1", "dev", "t", times);
            assert_eq!(r, HostLinked::Failed("Zoes did not finish in time".into()));
        }
    }
}
