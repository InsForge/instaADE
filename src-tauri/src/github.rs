//! Signing GitHub's CLI (`gh`) in on a sandbox, so git there clones and pushes private repos
//! and commits get a GitHub identity. `gh auth login --web` runs on the sandbox with GitHub's
//! device flow: it prints a one-time code, which the user enters on GitHub's page in this
//! computer's browser. The token stays on the sandbox, in gh's own config: InstaADE never
//! reads, logs, stores or sends it.

use std::future::Future;
use std::time::Duration;

use anyhow::{Result, anyhow, bail};
use serde::Serialize;
use tokio::sync::watch;
use tokio::time::Instant;
use url::Url;

use crate::agents::{INSTALL_TIMEOUT_SECS, LOGIN_RUNS, winget};
use crate::api::{Client, ExecRequest, ExecResult};
use crate::gate::{Gate, guarded};
use crate::sandbox::ensure_running;

const EXEC_TIMEOUT_SECS: u32 = 30;

/// GitHub's page for the one-time code of the device flow.
pub const DEVICE_URL: &str = "https://github.com/login/device";

/// The login InstaADE runs. With no terminal and prompts off, gh asks nothing: it prints the
/// code and the page, and opens no browser on the sandbox (`GH_BROWSER=true` in
/// `start_command` makes sure of that).
const LOGIN: &str = "gh auth login --hostname github.com --git-protocol https --web";

/// Exit code of `STATUS` and `start_command` when the sandbox has no gh. `repos::list` uses it too.
pub(crate) const NO_GH: i32 = 20;
/// Exit code of `STATUS` when gh is not signed in to github.com. `repos::list` uses it too.
pub(crate) const SIGNED_OUT: i32 = 21;

/// Exits `NO_GH` without gh, `SIGNED_OUT` when `gh auth status` fails, else prints the login.
/// Windows without gh is signed out: the sign-in installs it.
fn status_command() -> String {
    format!(
        "[ -z \"${{MSYSTEM:-}}\" ] || command -v gh >/dev/null 2>&1 || exit {SIGNED_OUT}\n\
         command -v gh >/dev/null 2>&1 || exit {NO_GH}\n\
         gh auth status --hostname github.com >/dev/null 2>&1 || exit {SIGNED_OUT}\n\
         gh config get --host github.com user 2>/dev/null"
    )
}

/// Where a login keeps its files on the sandbox: `/tmp/instaade-gh.` and the ten letters and
/// digits `mktemp` makes up (GNU's and BSD's both use only those). The sandbox prints the dir
/// back, and cleanup kills a process group and removes the dir by it, so only a path of exactly
/// this shape is ever used.
const DIR_PREFIX: &str = "/tmp/instaade-gh.";
const DIR_RANDOM: usize = 10;

/// A login's temp dir, of exactly the shape `start_command` asks `mktemp` for. Nothing else
/// reaches a command, so it holds nothing a shell reads in single quotes.
#[derive(Debug, Clone, PartialEq, Eq)]
struct LoginDir(String);

impl LoginDir {
    /// `/tmp/instaade-gh.` and `DIR_RANDOM` ASCII letters and digits, and nothing else: no
    /// other parent, no `..`, no further component, no trailing slash, no space or quote.
    fn parse(dir: &str) -> Option<LoginDir> {
        let random = dir.strip_prefix(DIR_PREFIX)?;
        (random.len() == DIR_RANDOM && random.bytes().all(|b| b.is_ascii_alphanumeric()))
            .then(|| LoginDir(dir.to_string()))
    }

    fn as_str(&self) -> &str {
        &self.0
    }
}

/// `setsid -f` where there is none: macOS and Windows, whose perl makes the session.
const SETSID: &str = r#"command -v setsid >/dev/null 2>&1 || setsid() { shift; perl -MPOSIX -e 'fork and exit; POSIX::setsid(); exec @ARGV' -- "$@"; }"#;

/// Starts the login detached and prints its temp dir as the last line. `setsid -f` keeps the
/// login alive after the exec returns, in a session and process group of its own, whose id the
/// shell around gh writes to `$d/pid`. gh's output goes to `$d/log`, and its exit code to
/// `$d/exit` once it ends. Windows comes without gh, so there it is installed first.
fn start_command() -> String {
    let install = winget("GitHub.cli");
    let template = format!("{DIR_PREFIX}{}", "X".repeat(DIR_RANDOM));
    format!(
        "if [ -n \"${{MSYSTEM:-}}\" ] && ! command -v gh >/dev/null 2>&1; then\n{install}\nfi\n\
         command -v gh >/dev/null 2>&1 || exit {NO_GH}\n\
         {SETSID}\n\
         d=$(mktemp -d {template}) || exit 1\n\
         GH_PROMPT_DISABLED=1 GH_BROWSER=true NO_COLOR=1 GH_NO_UPDATE_NOTIFIER=1 \
         setsid -f nohup sh -c 'echo $$ >\"$1/pid\"; {LOGIN} </dev/null >\"$1/log\" 2>&1; \
         echo $? >\"$1/exit\"' sh \"$d\" >/dev/null 2>&1\n\
         {LOGIN_RUNS}\n\
         echo \"$d\""
    )
}

/// Prints gh's exit code on the first line (empty while it runs), then its output.
fn poll_command(dir: &LoginDir) -> String {
    let dir = dir.as_str();
    format!("printf '%s\\n' \"$(cat '{dir}/exit' 2>/dev/null)\"; cat '{dir}/log' 2>/dev/null")
}

/// Best effort: when gh may still run, stops the process group this login started in (its id
/// is in `$d/pid`), so a `gh auth login` the user runs on the sandbox stays. Then drops the
/// temp dir. Both happen only when the dir is a real dir of this user, not a link: the path
/// has the right shape (`LoginDir`), but what is there is the sandbox's. An id that is missing,
/// not a number, 0 or 1, or a `pid` that is a link, stops nothing.
fn stop_command(dir: &LoginDir, running: bool) -> String {
    let stop = if running {
        "p=$(cat \"$d/pid\" 2>/dev/null); [ -L \"$d/pid\" ] && p=; \
         case \"$p\" in ''|*[!0-9]*|0|1) ;; *) kill -s TERM -- \"-$p\" 2>/dev/null ;; esac; "
    } else {
        ""
    };
    format!(
        "d='{}'; if [ -d \"$d\" ] && [ ! -L \"$d\" ] && [ -O \"$d\" ]; then {stop}rm -rf \"$d\"; fi",
        dir.as_str()
    )
}

/// Once gh is signed in: lets git use it for github.com (`gh auth setup-git`), then sets git's
/// name and email where they are not set. The name is the GitHub name, or the login when that
/// is empty; the email is GitHub's no-reply address. A value the user set stays. Prints the
/// login, then the name and email git uses, one per line.
const IDENTITY_COMMAND: &str = r#"gh auth setup-git --hostname github.com || exit 1
u=$(gh api user --jq '[.id, .login, (.name // "")] | @tsv') || exit 1
id=$(printf '%s\n' "$u" | cut -f1)
login=$(printf '%s\n' "$u" | cut -f2)
ghname=$(printf '%s\n' "$u" | cut -f3)
if [ -z "$id" ] || [ -z "$login" ]; then
  echo "GitHub did not say which account signed in" >&2
  exit 1
fi
name=$(git config --global user.name)
if [ -z "$name" ]; then
  name=${ghname:-$login}
  git config --global user.name "$name" || exit 1
fi
email=$(git config --global user.email)
if [ -z "$email" ]; then
  email="$id+$login@users.noreply.github.com"
  git config --global user.email "$email" || exit 1
fi
printf '%s\n%s\n%s\n' "$login" "$name" "$email""#;

/// Waits and limits of the flow. Short under test so flow tests stay fast.
#[derive(Debug, Clone, Copy)]
struct Timing {
    code_poll: Duration,
    code_timeout: Duration,
    wait_poll: Duration,
    login_timeout: Duration,
}

const TIMING: Timing = if cfg!(test) {
    Timing {
        code_poll: Duration::from_millis(10),
        code_timeout: Duration::from_millis(500),
        wait_poll: Duration::from_millis(10),
        login_timeout: Duration::from_millis(500),
    }
} else {
    // Every poll is an API exec. GitHub's one-time code lasts 15 minutes, and gh gives up then.
    Timing {
        code_poll: Duration::from_secs(1),
        code_timeout: Duration::from_secs(30),
        wait_poll: Duration::from_secs(3),
        login_timeout: Duration::from_secs(15 * 60),
    }
};

/// What gh on a sandbox says about github.com.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Status {
    /// The sandbox has no gh.
    Missing,
    SignedOut,
    /// `login`: the account gh uses, when its config names one.
    SignedIn {
        login: Option<String>,
    },
}

/// The one-time code gh printed, and the page to enter it on.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Device {
    pub code: String,
    pub url: String,
}

/// The git identity commits on the sandbox use.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CommitsAs {
    pub name: String,
    pub email: String,
}

/// The account a sign-in ended with, and what git uses from now on.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Account {
    pub login: String,
    pub commits_as: CommitsAs,
}

async fn exec(client: &Client, id: &str, cmd: String) -> Result<ExecResult> {
    exec_within(client, id, cmd, EXEC_TIMEOUT_SECS).await
}

async fn exec_within(client: &Client, id: &str, cmd: String, secs: u32) -> Result<ExecResult> {
    let req = ExecRequest {
        cmd,
        timeout_seconds: Some(secs),
        ..Default::default()
    };
    Ok(client.exec(id, &req).await?)
}

/// What gh on the sandbox says. One exec, on a running sandbox: do not call on a timer.
pub async fn status(client: &Client, id: &str) -> Result<Status> {
    let r = exec(client, id, status_command()).await?;
    parse_status(&r)
}

fn parse_status(r: &ExecResult) -> Result<Status> {
    match r.exit_code {
        0 => {
            let login = r.stdout.trim();
            Ok(Status::SignedIn {
                login: (!login.is_empty()).then(|| login.to_string()),
            })
        }
        NO_GH => Ok(Status::Missing),
        SIGNED_OUT => Ok(Status::SignedOut),
        code => bail!("The GitHub check failed on the sandbox (exit {code})"),
    }
}

/// The code and GitHub's page, once gh printed the code. gh prints the page right after it;
/// when it is not there, or is not GitHub's own, the page is `DEVICE_URL`.
pub fn parse_device(log: &str) -> Option<Device> {
    let code = log
        .lines()
        .find_map(|l| {
            l.split_once("one-time code:").map(|(_, c)| c).or_else(|| {
                // Once gh put the code on a clipboard, as it does on a Mac.
                let (_, c) = l.split_once("One-time code (")?;
                c.split_once(')').map(|(c, _)| c)
            })
        })?
        .trim();
    let plain = |c: char| c.is_ascii_alphanumeric() || c == '-';
    if code.is_empty() || code.len() > 16 || !code.chars().all(plain) {
        return None;
    }
    let url = log
        .split_whitespace()
        .find(|w| w.starts_with(DEVICE_URL) && is_github_page(w))
        .unwrap_or(DEVICE_URL);
    Some(Device {
        code: code.to_string(),
        url: url.to_string(),
    })
}

fn is_github_page(url: &str) -> bool {
    Url::parse(url).is_ok_and(|u| {
        u.scheme() == "https"
            && u.host_str() == Some("github.com")
            && u.port().is_none()
            && u.path() == "/login/device"
    })
}

/// gh's exit code (None while it runs) and its output, from `poll_command`.
fn parse_poll(stdout: &str) -> (Option<i32>, &str) {
    let (first, log) = stdout.split_once('\n').unwrap_or((stdout, ""));
    (first.trim().parse().ok(), log)
}

/// Why gh failed: its last line, which never holds the token. A code that ran out (gh 2.102.0
/// ends with "failed to authenticate via web browser: context deadline exceeded") is a time-out.
fn gh_failed(code: i32, log: &str) -> anyhow::Error {
    match log.lines().map(str::trim).rfind(|l| !l.is_empty()) {
        Some(line) if line.contains("deadline exceeded") || line.contains("expired") => {
            anyhow!("GitHub sign-in timed out")
        }
        Some(line) => anyhow!(
            "GitHub sign-in failed: {}",
            line.chars().take(200).collect::<String>()
        ),
        None => anyhow!("GitHub sign-in failed (exit {code})"),
    }
}

fn account_changed() -> anyhow::Error {
    anyhow!("The account changed. Nothing was done.")
}

/// Signs gh in on the sandbox. Once gh printed its code, `show` hands it to the user (copies it
/// and opens the page); then this waits for gh to finish, at most `TIMING.login_timeout`. Ok
/// None when `cancel` turned true. The flow stops, as a cancel does, once `gate` closes.
pub async fn sign_in<F, Fut>(
    client: &Client,
    id: &str,
    show: F,
    cancel: watch::Receiver<bool>,
    gate: &dyn Gate,
) -> Result<Option<Account>>
where
    F: FnOnce(Device) -> Fut,
    Fut: Future<Output = Result<()>>,
{
    sign_in_with(client, id, show, cancel, gate, TIMING).await
}

async fn sign_in_with<F, Fut>(
    client: &Client,
    id: &str,
    show: F,
    mut cancel: watch::Receiver<bool>,
    gate: &dyn Gate,
    timing: Timing,
) -> Result<Option<Account>>
where
    F: FnOnce(Device) -> Fut,
    Fut: Future<Output = Result<()>>,
{
    ensure_running(client, id).await?;
    let out = exec_within(client, id, start_command(), INSTALL_TIMEOUT_SECS).await?;
    if out.exit_code == NO_GH {
        bail!("GitHub CLI is not installed on the sandbox");
    }
    if out.exit_code != 0 {
        bail!("The GitHub login did not start on the sandbox");
    }
    // The dir goes back into commands, and cleanup kills and removes by it: any other path is
    // never used, not even in this message, as it may hold anything.
    let Some(dir) = LoginDir::parse(out.stdout.lines().last().unwrap_or_default()) else {
        bail!(
            "The GitHub login did not start in InstaADE's own folder on the sandbox, so InstaADE \
             stopped and removed nothing there"
        );
    };
    let mut login = Login { dir, ended: false };
    let result = login
        .finish(client, id, show, &mut cancel, gate, timing)
        .await;
    let _ = exec(client, id, stop_command(&login.dir, !login.ended)).await;
    result
}

/// A login started on the sandbox. `ended`: gh is known to have exited.
struct Login {
    dir: LoginDir,
    ended: bool,
}

impl Login {
    #[allow(clippy::too_many_arguments)]
    async fn finish<F, Fut>(
        &mut self,
        client: &Client,
        id: &str,
        show: F,
        cancel: &mut watch::Receiver<bool>,
        gate: &dyn Gate,
        timing: Timing,
    ) -> Result<Option<Account>>
    where
        F: FnOnce(Device) -> Fut,
        Fut: Future<Output = Result<()>>,
    {
        let started = Instant::now();
        let device = loop {
            let out = exec(client, id, poll_command(&self.dir)).await?;
            let (exit, log) = parse_poll(&out.stdout);
            if let Some(d) = parse_device(log) {
                break d;
            }
            if let Some(code) = exit {
                self.ended = true;
                return Err(gh_failed(code, log));
            }
            if started.elapsed() > timing.code_timeout {
                bail!("The GitHub login did not start on the sandbox");
            }
            if cancelled(cancel, gate, timing.code_poll).await? {
                return Ok(None);
            }
        };
        show(device).await?;
        let waiting = Instant::now();
        loop {
            if cancelled(cancel, gate, timing.wait_poll).await? {
                return Ok(None);
            }
            let out = exec(client, id, poll_command(&self.dir)).await?;
            match parse_poll(&out.stdout) {
                (Some(0), _) => break,
                (Some(code), log) => {
                    self.ended = true;
                    return Err(gh_failed(code, log));
                }
                (None, _) => {}
            }
            if waiting.elapsed() > timing.login_timeout {
                bail!("GitHub sign-in timed out");
            }
        }
        self.ended = true;
        let r = exec(client, id, IDENTITY_COMMAND.to_string()).await?;
        parse_identity(&r).map(Some)
    }
}

/// Waits `every`, or less when the user cancels. True when they did (a dropped sender counts),
/// an error when the account changed.
async fn cancelled(
    cancel: &mut watch::Receiver<bool>,
    gate: &dyn Gate,
    every: Duration,
) -> Result<bool> {
    tokio::select! {
        _ = tokio::time::sleep(every) => {}
        _ = cancel.changed() => {}
    }
    if *cancel.borrow() || cancel.has_changed().is_err() {
        return Ok(true);
    }
    guarded(gate, || ()).ok_or_else(account_changed)?;
    Ok(false)
}

fn parse_identity(r: &ExecResult) -> Result<Account> {
    let lines: Vec<&str> = r.stdout.lines().collect();
    match (r.exit_code, lines.as_slice()) {
        (0, [login, name, email]) if !login.is_empty() => Ok(Account {
            login: login.to_string(),
            commits_as: CommitsAs {
                name: name.to_string(),
                email: email.to_string(),
            },
        }),
        _ => {
            let why = r
                .stderr
                .lines()
                .map(str::trim)
                .rfind(|l| !l.is_empty())
                .unwrap_or("no answer");
            bail!(
                "Signed in to GitHub, but git could not be set up: {}",
                why.chars().take(200).collect::<String>()
            )
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::api::Credentials;
    use async_trait::async_trait;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::{Arc, Mutex};
    use wiremock::matchers::{method, path};
    use wiremock::{Mock, MockServer, Request, ResponseTemplate};

    /// A dir of the login's own shape, as a sandbox prints it.
    const DIR: &str = "/tmp/instaade-gh.AbCdEf1234";

    fn dir() -> LoginDir {
        LoginDir::parse(DIR).unwrap()
    }
    /// What gh 2.102.0 printed on a sandbox with no terminal and no clipboard, with another
    /// code.
    const GH_OUTPUT: &str = "\n! Failed to copy one-time code to clipboard\n  No clipboard utilities available. Please install xsel, xclip, wl-clipboard or Termux:API add-on for termux-clipboard-get/set.\n! First copy your one-time code: ABCD-1234\nOpen this URL to continue in your web browser: https://github.com/login/device\n";

    #[test]
    fn reads_the_code_and_the_page_from_what_gh_prints() {
        assert_eq!(
            parse_device(GH_OUTPUT),
            Some(Device {
                code: "ABCD-1234".into(),
                url: DEVICE_URL.into()
            })
        );
        // Without the clipboard lines, as on a sandbox that has a clipboard.
        let plain = "! First copy your one-time code: WXYZ-9876\nOpen this URL to continue in your web browser: https://github.com/login/device\n";
        assert_eq!(parse_device(plain).unwrap().code, "WXYZ-9876");
        // The code alone: the page is GitHub's own.
        let code_only = "! First copy your one-time code: ABCD-1234\n";
        assert_eq!(parse_device(code_only).unwrap().url, DEVICE_URL);
        // Another page is never opened.
        let elsewhere = "! First copy your one-time code: ABCD-1234\nOpen this URL to continue in your web browser: https://github.com/login/device@example.test/x\n";
        assert_eq!(parse_device(elsewhere).unwrap().url, DEVICE_URL);
    }

    #[test]
    fn waits_for_a_code_and_takes_nothing_else_for_one() {
        // A Mac has a clipboard, and gh says so in place of asking for a copy.
        let copied = "\n! One-time code (WXYZ-9876) copied to clipboard\nOpen this URL to continue in your web browser: https://github.com/login/device\n";
        assert_eq!(parse_device(copied).unwrap().code, "WXYZ-9876");
        assert_eq!(parse_device(""), None);
        // The clipboard line names the code but holds none.
        assert_eq!(
            parse_device("! Failed to copy one-time code to clipboard\n"),
            None
        );
        assert_eq!(parse_device("! First copy your one-time code: \n"), None);
        assert_eq!(
            parse_device("! First copy your one-time code: AB'CD\n"),
            None
        );
    }

    #[test]
    fn reads_the_exit_code_ahead_of_the_output() {
        assert_eq!(parse_poll("\nsome output\n"), (None, "some output\n"));
        assert_eq!(parse_poll("0\nlog\n"), (Some(0), "log\n"));
        assert_eq!(parse_poll("1\n"), (Some(1), ""));
        assert_eq!(parse_poll(""), (None, ""));
    }

    #[test]
    fn reads_what_the_status_says() {
        let r = |stdout: &str, code: i32| ExecResult {
            stdout: stdout.into(),
            stderr: String::new(),
            exit_code: code,
            timed_out: false,
        };
        assert_eq!(
            parse_status(&r("octocat\n", 0)).unwrap(),
            Status::SignedIn {
                login: Some("octocat".into())
            }
        );
        assert_eq!(
            parse_status(&r("", 0)).unwrap(),
            Status::SignedIn { login: None }
        );
        assert_eq!(parse_status(&r("", NO_GH)).unwrap(), Status::Missing);
        assert_eq!(parse_status(&r("", SIGNED_OUT)).unwrap(), Status::SignedOut);
        assert!(parse_status(&r("", 127)).is_err());
    }

    #[test]
    fn the_commands_name_the_login_and_stop_only_a_running_one() {
        let start = start_command();
        assert!(start.contains(
            "'echo $$ >\"$1/pid\"; gh auth login --hostname github.com --git-protocol https --web </dev/null"
        ));
        assert!(start.contains("GH_PROMPT_DISABLED=1 GH_BROWSER=true"));
        assert!(start.contains("setsid -f nohup"));
        assert!(start.contains("d=$(mktemp -d /tmp/instaade-gh.XXXXXXXXXX) || exit 1\n"));
        assert!(start.trim_end().ends_with("echo \"$d\""));
        assert_eq!(stop_command(&dir(), true), STOP_RUNNING);
        assert_eq!(stop_command(&dir(), false), STOP_ENDED);
        assert!(status_command().contains("gh auth status --hostname github.com"));
    }

    /// Paths a changed sandbox or a bad answer could print, none of them the login's own.
    const NOT_OURS: [&str; 16] = [
        "",
        "/home/dev/project",
        "/tmp/../home/dev/project",
        "/tmp/instaade-gh.x/../..",
        "/tmp/instaade-gh.AbCdEf1234/extra",
        "/tmp/instaade-gh.AbCdEf1234/",
        "/tmp/instaade-gh.AbCdEf1234/..",
        "/tmp/instaade-gh.AbCdEf123",
        "/tmp/instaade-gh.AbCdEf12345",
        "/tmp/instaade-gh.AbCd..1234",
        "/tmp/instaade-gh.AbCdEf123\n",
        "/tmp/instaade-gh.AbCd'f1234",
        "/tmp/instaade-gh.AbCd\"f1234",
        "/data/tmp/instaade-gh.AbCdEf1234",
        "tmp/instaade-gh.AbCdEf1234",
        "/tmp/tmp.Wwc3DOhC78",
    ];

    #[test]
    fn only_a_dir_of_the_login_s_own_shape_is_taken() {
        assert_eq!(
            LoginDir::parse(DIR).map(|d| d.as_str().to_string()),
            Some(DIR.to_string())
        );
        // What GNU mktemp 9.7 made on a sandbox, and BSD mktemp on macOS.
        assert!(LoginDir::parse("/tmp/instaade-gh.CzHCLpQMmE").is_some());
        assert!(LoginDir::parse("/tmp/instaade-gh.EPMTWEUX28").is_some());
        for path in NOT_OURS {
            assert_eq!(LoginDir::parse(path), None, "{path:?}");
        }
    }

    // ---- the real shell snippets, with stub commands first on PATH ----

    #[cfg(unix)]
    struct Stubs(tempfile::TempDir);

    #[cfg(unix)]
    impl Stubs {
        fn new() -> Stubs {
            Stubs(tempfile::tempdir().unwrap())
        }

        fn write(&self, name: &str, body: &str) {
            use std::os::unix::fs::PermissionsExt;
            let f = self.0.path().join(name);
            std::fs::write(&f, body).unwrap();
            std::fs::set_permissions(&f, std::fs::Permissions::from_mode(0o755)).unwrap();
        }

        fn path(&self) -> String {
            format!(
                "{}:{}",
                self.0.path().display(),
                std::env::var("PATH").unwrap()
            )
        }

        /// Runs `cmd` in sh with these stubs first on PATH, with `home` as HOME and git's
        /// global config there only.
        fn run(&self, cmd: &str, home: &std::path::Path) -> std::process::Output {
            std::process::Command::new("sh")
                .arg("-c")
                .arg(cmd)
                .env("PATH", self.path())
                .env("HOME", home)
                .env("XDG_CONFIG_HOME", home.join("xdg"))
                .env("GIT_CONFIG_NOSYSTEM", "1")
                .output()
                .unwrap()
        }
    }

    #[cfg(unix)]
    fn result_of(out: std::process::Output) -> ExecResult {
        ExecResult {
            stdout: String::from_utf8(out.stdout).unwrap(),
            stderr: String::from_utf8(out.stderr).unwrap(),
            exit_code: out.status.code().unwrap(),
            timed_out: false,
        }
    }

    #[cfg(unix)]
    #[test]
    fn the_status_command_tells_missing_signed_out_and_signed_in_apart() {
        let home = tempfile::tempdir().unwrap();
        let run = |gh: Option<&str>| {
            let stubs = Stubs::new();
            if let Some(body) = gh {
                stubs.write("gh", body);
            }
            // The stubs alone on PATH, so a gh on this computer is not found.
            let out = std::process::Command::new("/bin/sh")
                .arg("-c")
                .arg(status_command())
                .env("PATH", stubs.0.path())
                .env("HOME", home.path())
                .output()
                .unwrap();
            parse_status(&result_of(out)).unwrap()
        };
        assert_eq!(run(None), Status::Missing);
        assert_eq!(
            run(Some(
                "#!/bin/sh\n[ \"$1 $2\" = \"auth status\" ] && exit 1\nexit 0\n"
            )),
            Status::SignedOut
        );
        let signed_in = "#!/bin/sh\ncase \"$*\" in\n  'auth status --hostname github.com') exit 0 ;;\n  'config get --host github.com user') echo octocat ;;\n  *) exit 3 ;;\nesac\n";
        assert_eq!(
            run(Some(signed_in)),
            Status::SignedIn {
                login: Some("octocat".into())
            }
        );
    }

    /// The start command with stub `setsid` and `gh`: gh's output lands in the log, its exit
    /// code in `exit`, and gh gets no terminal and the settings that keep it from asking or
    /// opening a browser.
    #[cfg(unix)]
    #[test]
    fn the_start_command_runs_gh_detached_and_records_its_output() {
        let home = tempfile::tempdir().unwrap();
        let stubs = Stubs::new();
        stubs.write(
            "setsid",
            "#!/bin/sh\n[ \"$1\" = \"-f\" ] && shift\n\"$@\" &\n",
        );
        let seen = home.path().join("seen");
        stubs.write(
            "gh",
            &format!(
                "#!/bin/sh\necho \"$* prompt=$GH_PROMPT_DISABLED browser=$GH_BROWSER\" > '{0}'\n[ -t 0 ] && echo tty >> '{0}'\nprintf '%s' '{1}' >&2\n",
                seen.display(),
                GH_OUTPUT
            ),
        );
        let out = stubs.run(&start_command(), home.path());
        assert!(
            out.status.success(),
            "{:?} {} {}",
            out.status,
            String::from_utf8_lossy(&out.stdout),
            String::from_utf8_lossy(&out.stderr)
        );
        let stdout = String::from_utf8(out.stdout).unwrap();
        let dir = stdout.lines().last().unwrap().to_string();
        // mktemp made it where the login asked, in the shape cleanup takes.
        assert!(LoginDir::parse(&dir).is_some(), "{dir}");
        let dir = std::path::PathBuf::from(dir);
        // The login runs detached, so wait briefly for it to end.
        let mut exit = String::new();
        for _ in 0..100 {
            exit = std::fs::read_to_string(dir.join("exit")).unwrap_or_default();
            if !exit.trim().is_empty() {
                break;
            }
            std::thread::sleep(Duration::from_millis(50));
        }
        let log = std::fs::read_to_string(dir.join("log")).unwrap_or_default();
        let pid = std::fs::read_to_string(dir.join("pid")).unwrap_or_default();
        let _ = std::fs::remove_dir_all(&dir);
        assert_eq!(exit.trim(), "0");
        // The id of the shell around gh, which the stop needs.
        assert!(pid.trim().parse::<u32>().is_ok_and(|p| p > 1), "{pid:?}");
        assert_eq!(parse_device(&log).unwrap().code, "ABCD-1234");
        assert_eq!(
            std::fs::read_to_string(&seen).unwrap(),
            "auth login --hostname github.com --git-protocol https --web prompt=1 browser=true\n"
        );
    }

    /// A Mac has no `setsid`, so its stand-in must make a session too: the stop kills the
    /// login by its process group.
    #[cfg(target_os = "macos")]
    #[test]
    fn a_mac_s_login_leads_a_process_group_of_its_own() {
        let dir = tempfile::tempdir().unwrap();
        let out = dir.path().join("ids");
        let script = format!(
            "{SETSID}\nsetsid -f nohup sh -c 'echo $$ $(ps -o pgid= -p $$) >\"$1\"' _ '{}'",
            out.display()
        );
        let st = std::process::Command::new("/bin/sh")
            .args(["-c", &script])
            .status()
            .unwrap();
        assert!(st.success());
        let mut ids = String::new();
        for _ in 0..100 {
            ids = std::fs::read_to_string(&out).unwrap_or_default();
            if ids.ends_with('\n') {
                break;
            }
            std::thread::sleep(Duration::from_millis(50));
        }
        let ids: Vec<&str> = ids.split_whitespace().collect();
        assert!(ids.len() == 2 && ids[0] == ids[1], "{ids:?}");
    }

    #[cfg(unix)]
    #[test]
    fn the_start_command_says_when_the_sandbox_has_no_gh() {
        let home = tempfile::tempdir().unwrap();
        let empty = tempfile::tempdir().unwrap();
        let out = std::process::Command::new("/bin/sh")
            .arg("-c")
            .arg(start_command())
            .env("PATH", empty.path())
            .env("HOME", home.path())
            .output()
            .unwrap();
        assert_eq!(out.status.code(), Some(NO_GH));
    }

    /// Whether process `pid` still runs.
    #[cfg(unix)]
    fn runs(pid: &str) -> bool {
        std::process::Command::new("kill")
            .args(["-0", pid])
            .stderr(std::process::Stdio::null())
            .status()
            .unwrap()
            .success()
    }

    /// Cancel's stop ends the login this flow started, with gh under it, and nothing else: not
    /// a `gh auth login` the user runs on the sandbox, nor the shell that runs the stop.
    #[cfg(unix)]
    #[test]
    fn the_stop_command_ends_only_the_login_it_started() {
        let home = tempfile::tempdir().unwrap();
        let stubs = Stubs::new();
        // util-linux's setsid: the command runs in a session and process group of its own.
        // macOS has none, so perl makes one.
        stubs.write(
            "setsid",
            "#!/bin/sh\n[ \"$1\" = \"-f\" ] && shift\nperl -MPOSIX -e 'POSIX::setsid() or die; exec @ARGV' -- \"$@\" &\n",
        );
        // A gh that waits, as one does for the user, and says which process it is.
        stubs.write(
            "gh",
            "#!/bin/sh\n[ -n \"$GH_PROMPT_DISABLED\" ] && echo $$ > \"$HOME/flow-gh\"\nwhile :; do sleep 0.1; done\n",
        );
        // The user's own login, started by hand.
        let mut theirs = std::process::Command::new(stubs.0.path().join("gh"))
            .args(LOGIN.split(' ').skip(1))
            .env("HOME", home.path())
            .env_remove("GH_PROMPT_DISABLED")
            .spawn()
            .unwrap();
        let out = stubs.run(&start_command(), home.path());
        assert!(out.status.success());
        let stdout = String::from_utf8(out.stdout).unwrap();
        let login = LoginDir::parse(stdout.lines().last().unwrap()).unwrap();
        let dir = login.as_str().to_string();
        let read = |p: std::path::PathBuf| {
            for _ in 0..100 {
                let s = std::fs::read_to_string(&p).unwrap_or_default();
                if !s.trim().is_empty() {
                    return s.trim().to_string();
                }
                std::thread::sleep(Duration::from_millis(50));
            }
            panic!("{} was never written", p.display());
        };
        let group = read(std::path::Path::new(&dir).join("pid"));
        let gh = read(home.path().join("flow-gh"));
        assert!(runs(&group) && runs(&gh));
        let out = stubs.run(
            &format!("{}; echo stopped", stop_command(&login, true)),
            home.path(),
        );
        assert_eq!(String::from_utf8_lossy(&out.stdout), "stopped\n");
        let mut gone = false;
        for _ in 0..50 {
            gone = !runs(&group) && !runs(&gh);
            if gone {
                break;
            }
            std::thread::sleep(Duration::from_millis(50));
        }
        let user_runs = theirs.try_wait().unwrap().is_none();
        let _ = theirs.kill();
        let _ = theirs.wait();
        if !gone {
            let _ = std::process::Command::new("kill")
                .args(["-9", "--", &format!("-{group}")])
                .status();
        }
        assert!(gone, "the login InstaADE started still runs");
        assert!(user_runs, "the user's own gh auth login was stopped");
        assert!(!std::path::Path::new(&dir).exists(), "the temp dir is gone");
    }

    #[cfg(unix)]
    #[test]
    fn the_stop_command_signals_only_a_plain_process_group() {
        let home = tempfile::tempdir().unwrap();
        let stubs = Stubs::new();
        // A `kill` that records what it was asked, and kills nothing. The shell's own `kill`
        // comes first, so the stop calls this one by its path.
        let log = home.path().join("kill");
        stubs.write(
            "kill",
            &format!("#!/bin/sh\necho \"$*\" >> '{}'\n", log.display()),
        );
        let stub = stubs.0.path().join("kill");
        let asked = |pid: &str| {
            let dir = login_dir();
            std::fs::write(dir.path().join("pid"), pid).unwrap();
            let login = LoginDir::parse(&dir.path().display().to_string()).unwrap();
            let cmd =
                stop_command(&login, true).replace("kill -s", &format!("'{}' -s", stub.display()));
            let _ = std::fs::remove_file(&log);
            stubs.run(&cmd, home.path());
            assert!(!dir.path().exists());
            std::fs::read_to_string(&log).unwrap_or_default()
        };
        assert_eq!(asked("4242\n"), "-s TERM -- -4242\n");
        for pid in ["", "abc", "12 34", "0", "1", "-5"] {
            assert_eq!(asked(pid), "", "{pid:?}");
        }
    }

    /// A real dir of the login's shape in /tmp, which the test removes when it is done.
    #[cfg(unix)]
    fn login_dir() -> tempfile::TempDir {
        tempfile::Builder::new()
            .prefix("instaade-gh.")
            .rand_bytes(DIR_RANDOM)
            .tempdir_in("/tmp")
            .unwrap()
    }

    /// The name is right but what is there is a link to somewhere else: the stop reads no
    /// `pid` there, kills nothing and removes nothing. A `pid` that is a link counts for
    /// nothing either.
    #[cfg(unix)]
    #[test]
    fn the_stop_command_leaves_a_link_and_what_it_points_to() {
        let home = tempfile::tempdir().unwrap();
        let stubs = Stubs::new();
        let log = home.path().join("kill");
        stubs.write(
            "kill",
            &format!("#!/bin/sh\necho \"$*\" >> '{}'\n", log.display()),
        );
        let with_stub = |cmd: String| {
            cmd.replace(
                "kill -s",
                &format!("'{}' -s", stubs.0.path().join("kill").display()),
            )
        };
        let elsewhere = tempfile::tempdir().unwrap();
        std::fs::write(elsewhere.path().join("pid"), "4242").unwrap();
        std::fs::write(elsewhere.path().join("keep"), "data").unwrap();
        // A link of the login's name, in place of its dir.
        let slot = login_dir();
        let link = slot.path().to_path_buf();
        std::fs::remove_dir(&link).unwrap();
        std::os::unix::fs::symlink(elsewhere.path(), &link).unwrap();
        let login = LoginDir::parse(&link.display().to_string()).unwrap();
        stubs.run(&with_stub(stop_command(&login, true)), home.path());
        assert!(elsewhere.path().join("keep").exists());
        assert!(std::fs::symlink_metadata(&link).is_ok(), "the link stays");
        assert!(!log.exists(), "nothing was killed");
        std::fs::remove_file(&link).unwrap();

        // A real dir whose pid is a link to another one.
        let real = login_dir();
        std::os::unix::fs::symlink(elsewhere.path().join("pid"), real.path().join("pid")).unwrap();
        let login = LoginDir::parse(&real.path().display().to_string()).unwrap();
        stubs.run(&with_stub(stop_command(&login, true)), home.path());
        assert!(!log.exists(), "nothing was killed");
        assert!(!real.path().exists());
        assert!(elsewhere.path().join("pid").exists());
    }

    // ---- the identity: git config only where it is not set ----

    /// A gh for the identity: `setup-git` records its arguments, `api user` prints the account
    /// as `IDENTITY_COMMAND` asks for it.
    #[cfg(unix)]
    fn identity_gh(stubs: &Stubs, home: &std::path::Path, user: &str, setup_ok: bool) {
        stubs.write(
            "gh",
            &format!(
                "#!/bin/sh\ncase \"$1 $2\" in\n  'auth setup-git') echo \"$*\" >> '{}/setup-git'; exit {} ;;\n  'api user') printf '%s\\n' '{}' ;;\n  *) exit 3 ;;\nesac\n",
                home.display(),
                if setup_ok { 0 } else { 1 },
                user
            ),
        );
    }

    #[cfg(unix)]
    fn config(home: &std::path::Path, args: &[&str]) -> std::process::Output {
        std::process::Command::new("git")
            .arg("config")
            .arg("--global")
            .args(args)
            .env("HOME", home)
            .env("XDG_CONFIG_HOME", home.join("xdg"))
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .output()
            .unwrap()
    }

    #[cfg(unix)]
    fn get(home: &std::path::Path, key: &str) -> String {
        String::from_utf8(config(home, &[key]).stdout)
            .unwrap()
            .trim()
            .to_string()
    }

    #[cfg(unix)]
    fn set(home: &std::path::Path, key: &str, value: &str) {
        assert!(config(home, &[key, value]).status.success());
    }

    #[cfg(unix)]
    fn identity(stubs: &Stubs, home: &std::path::Path) -> Result<Account> {
        parse_identity(&result_of(stubs.run(IDENTITY_COMMAND, home)))
    }

    #[cfg(unix)]
    #[test]
    fn identity_sets_the_github_name_and_the_no_reply_email_where_none_is_set() {
        let home = tempfile::tempdir().unwrap();
        let stubs = Stubs::new();
        identity_gh(&stubs, home.path(), "583231\toctocat\tThe Octocat", true);
        assert_eq!(
            identity(&stubs, home.path()).unwrap(),
            Account {
                login: "octocat".into(),
                commits_as: CommitsAs {
                    name: "The Octocat".into(),
                    email: "583231+octocat@users.noreply.github.com".into(),
                },
            }
        );
        assert_eq!(get(home.path(), "user.name"), "The Octocat");
        assert_eq!(
            get(home.path(), "user.email"),
            "583231+octocat@users.noreply.github.com"
        );
        assert_eq!(
            std::fs::read_to_string(home.path().join("setup-git")).unwrap(),
            "auth setup-git --hostname github.com\n"
        );
    }

    #[cfg(unix)]
    #[test]
    fn identity_uses_the_login_when_the_github_name_is_empty() {
        let home = tempfile::tempdir().unwrap();
        let stubs = Stubs::new();
        identity_gh(&stubs, home.path(), "42\tdev-1\t", true);
        let a = identity(&stubs, home.path()).unwrap();
        assert_eq!(a.commits_as.name, "dev-1");
        assert_eq!(a.commits_as.email, "42+dev-1@users.noreply.github.com");
        assert_eq!(get(home.path(), "user.name"), "dev-1");
    }

    #[cfg(unix)]
    #[test]
    fn identity_keeps_what_the_user_set() {
        let home = tempfile::tempdir().unwrap();
        let stubs = Stubs::new();
        identity_gh(&stubs, home.path(), "583231\toctocat\tThe Octocat", true);
        set(home.path(), "user.name", "Ada Lovelace");
        set(home.path(), "user.email", "ada@example.test");
        let a = identity(&stubs, home.path()).unwrap();
        assert_eq!(a.login, "octocat");
        assert_eq!(
            a.commits_as,
            CommitsAs {
                name: "Ada Lovelace".into(),
                email: "ada@example.test".into()
            }
        );
        assert_eq!(get(home.path(), "user.name"), "Ada Lovelace");
        assert_eq!(get(home.path(), "user.email"), "ada@example.test");
    }

    #[cfg(unix)]
    #[test]
    fn identity_fills_in_only_what_is_missing() {
        let home = tempfile::tempdir().unwrap();
        let stubs = Stubs::new();
        identity_gh(&stubs, home.path(), "583231\toctocat\tThe Octocat", true);
        set(home.path(), "user.email", "ada@example.test");
        let a = identity(&stubs, home.path()).unwrap();
        assert_eq!(
            a.commits_as,
            CommitsAs {
                name: "The Octocat".into(),
                email: "ada@example.test".into()
            }
        );
        assert_eq!(get(home.path(), "user.email"), "ada@example.test");
    }

    #[cfg(unix)]
    #[test]
    fn identity_stops_when_gh_cannot_be_set_up_for_git() {
        let home = tempfile::tempdir().unwrap();
        let stubs = Stubs::new();
        identity_gh(&stubs, home.path(), "583231\toctocat\tThe Octocat", false);
        let err = identity(&stubs, home.path()).unwrap_err();
        assert!(
            err.to_string()
                .starts_with("Signed in to GitHub, but git could not be set up"),
            "{err}"
        );
        assert_eq!(get(home.path(), "user.name"), "");
    }

    // ---- the flow, against a mock sandbox ----

    struct Creds;

    #[async_trait]
    impl Credentials for Creds {
        async fn bearer(&self) -> crate::api::Result<String> {
            Ok("iba_x".into())
        }
        async fn refreshed(&self) -> crate::api::Result<String> {
            Ok("iba_new".into())
        }
    }

    fn client(server: &MockServer) -> Client {
        Client::new(Url::parse(&server.uri()).unwrap(), Arc::new(Creds))
    }

    fn running_machine() -> serde_json::Value {
        serde_json::json!({
            "id": "m1", "name": "n", "state": "running", "revision": 1,
            "template": {"id": "t", "version": 1, "digest": "d"},
            "spec": {"vcpus": 2, "memMiB": 4096, "persistentDiskGiB": 10},
            "runtime": {"ready": true},
            "autoSuspendAfterSeconds": null, "maxRunMinutes": -1,
            "runStartedAt": null, "cooldownUntil": null,
            "metadata": {}, "orgId": "o1", "free": false, "operationId": null
        })
    }

    fn exec_out(stdout: &str, stderr: &str, code: i32) -> ResponseTemplate {
        ResponseTemplate::new(200).set_body_json(serde_json::json!(
            {"stdout": stdout, "stderr": stderr, "exitCode": code, "timedOut": false}))
    }

    type Log = Arc<Mutex<Vec<String>>>;

    /// How the mock sandbox answers.
    #[derive(Clone, Copy)]
    struct Setup {
        /// `start_command`'s exit code.
        start_exit: i32,
        /// The poll that first shows the code (1 is the first); usize::MAX: never.
        code_after: usize,
        /// How many polls after that one show gh still running; usize::MAX: always.
        exit_after: usize,
        exit_code: i32,
        identity_exit: i32,
        show_fails: bool,
        /// The dir `start_command` prints as its last line.
        start_dir: &'static str,
    }

    impl Default for Setup {
        fn default() -> Self {
            Setup {
                start_exit: 0,
                code_after: 1,
                exit_after: 2,
                exit_code: 0,
                identity_exit: 0,
                show_fails: false,
                start_dir: DIR,
            }
        }
    }

    /// Answers each exec by its command, and writes a tag for it in `log`.
    fn responder(setup: Setup, log: Log) -> impl Fn(&Request) -> ResponseTemplate + Send + Sync {
        let polls = AtomicUsize::new(0);
        move |req: &Request| {
            let body: serde_json::Value = serde_json::from_slice(&req.body).unwrap();
            let cmd = body["cmd"].as_str().unwrap().to_string();
            let tag = if cmd == start_command() {
                "start".to_string()
            } else if cmd == poll_command(&dir()) {
                "poll".to_string()
            } else if cmd == IDENTITY_COMMAND {
                "identity".to_string()
            } else {
                cmd
            };
            log.lock().unwrap().push(tag.clone());
            match tag.as_str() {
                "start" => exec_out(
                    &format!("noise\n{}\n", setup.start_dir),
                    "",
                    setup.start_exit,
                ),
                "poll" => {
                    let n = polls.fetch_add(1, Ordering::SeqCst) + 1;
                    let shown = n >= setup.code_after;
                    let ended = shown && n - setup.code_after >= setup.exit_after;
                    let mut out = if ended {
                        format!("{}\n", setup.exit_code)
                    } else {
                        "\n".to_string()
                    };
                    if shown {
                        out.push_str(GH_OUTPUT);
                    }
                    if ended && setup.exit_code != 0 {
                        out.push_str("failed to authenticate via web browser: access_denied\n");
                    }
                    exec_out(&out, "", 0)
                }
                "identity" => exec_out(
                    "octocat\nThe Octocat\n583231+octocat@users.noreply.github.com\n",
                    "gh: setup-git failed",
                    setup.identity_exit,
                ),
                _ => exec_out("", "", 0),
            }
        }
    }

    struct Ran {
        result: Result<Option<Account>>,
        log: Vec<String>,
    }

    /// Runs the flow against a mock sandbox. `cancel_on_show`: the user cancels as soon as the
    /// code shows.
    async fn flow(setup: Setup, gate: &dyn Gate, cancel_on_show: bool) -> Ran {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/v1/machines/m1"))
            .respond_with(ResponseTemplate::new(200).set_body_json(running_machine()))
            .mount(&server)
            .await;
        let log = Log::default();
        Mock::given(method("POST"))
            .and(path("/v1/machines/m1/exec"))
            .respond_with(responder(setup, log.clone()))
            .mount(&server)
            .await;
        // The sender lives as long as the flow: a dropped one cancels it.
        let (tx, rx) = watch::channel(false);
        let tx = Arc::new(tx);
        let (shown, tx_show) = (log.clone(), tx.clone());
        let result = sign_in_with(
            &client(&server),
            "m1",
            move |d: Device| {
                shown
                    .lock()
                    .unwrap()
                    .push(format!("SHOW {} {}", d.code, d.url));
                if cancel_on_show {
                    let _ = tx_show.send(true);
                }
                async move {
                    if setup.show_fails {
                        bail!("no browser");
                    }
                    Ok(())
                }
            },
            rx,
            gate,
            TIMING,
        )
        .await;
        drop(tx);
        let log = log.lock().unwrap().clone();
        Ran { result, log }
    }

    const SHOW: &str = "SHOW ABCD-1234 https://github.com/login/device";
    const STOP_RUNNING: &str = "d='/tmp/instaade-gh.AbCdEf1234'; if [ -d \"$d\" ] && [ ! -L \"$d\" ] && [ -O \"$d\" ]; then p=$(cat \"$d/pid\" 2>/dev/null); [ -L \"$d/pid\" ] && p=; case \"$p\" in ''|*[!0-9]*|0|1) ;; *) kill -s TERM -- \"-$p\" 2>/dev/null ;; esac; rm -rf \"$d\"; fi";
    const STOP_ENDED: &str = "d='/tmp/instaade-gh.AbCdEf1234'; if [ -d \"$d\" ] && [ ! -L \"$d\" ] && [ -O \"$d\" ]; then rm -rf \"$d\"; fi";

    /// A path a changed sandbox or a bad answer prints in place of the login's dir: the login
    /// goes on without InstaADE, which runs nothing on that path, kills nothing and removes
    /// nothing, and says so without the path.
    #[tokio::test]
    async fn a_dir_that_is_not_the_login_s_own_is_never_polled_stopped_or_removed() {
        for path in NOT_OURS {
            let ran = flow(
                Setup {
                    start_dir: path,
                    ..Default::default()
                },
                &crate::gate::Open,
                false,
            )
            .await;
            assert_eq!(ran.log, ["start"], "{path:?}");
            let err = ran.result.unwrap_err().to_string();
            assert!(err.contains("InstaADE's own folder"), "{path:?}: {err}");
            if !path.is_empty() {
                assert!(!err.contains(path), "{path:?}: {err}");
            }
        }
    }

    #[tokio::test]
    async fn signs_in_shows_the_code_then_sets_git_up() {
        let ran = flow(
            Setup {
                code_after: 2,
                ..Default::default()
            },
            &crate::gate::Open,
            false,
        )
        .await;
        assert_eq!(
            ran.result.unwrap(),
            Some(Account {
                login: "octocat".into(),
                commits_as: CommitsAs {
                    name: "The Octocat".into(),
                    email: "583231+octocat@users.noreply.github.com".into(),
                },
            })
        );
        // The code first, then the wait for gh, then git. gh ended, so the stop only cleans up.
        assert_eq!(
            ran.log,
            [
                "start", "poll", "poll", SHOW, "poll", "poll", "identity", STOP_ENDED
            ]
        );
    }

    #[tokio::test]
    async fn cancel_stops_gh_and_ends_with_nothing() {
        let ran = flow(
            Setup {
                exit_after: usize::MAX,
                ..Default::default()
            },
            &crate::gate::Open,
            true,
        )
        .await;
        assert_eq!(ran.result.unwrap(), None);
        assert_eq!(ran.log, ["start", "poll", SHOW, STOP_RUNNING]);
    }

    #[tokio::test]
    async fn times_out_and_stops_gh() {
        let ran = flow(
            Setup {
                exit_after: usize::MAX,
                ..Default::default()
            },
            &crate::gate::Open,
            false,
        )
        .await;
        assert_eq!(
            ran.result.unwrap_err().to_string(),
            "GitHub sign-in timed out"
        );
        assert_eq!(ran.log.last().unwrap(), STOP_RUNNING);
        assert!(!ran.log.contains(&"identity".to_string()));
    }

    #[tokio::test]
    async fn a_failed_gh_says_its_last_line() {
        let ran = flow(
            Setup {
                exit_code: 1,
                ..Default::default()
            },
            &crate::gate::Open,
            false,
        )
        .await;
        assert_eq!(
            ran.result.unwrap_err().to_string(),
            "GitHub sign-in failed: failed to authenticate via web browser: access_denied"
        );
        assert_eq!(ran.log.last().unwrap(), STOP_ENDED);
    }

    #[test]
    fn a_code_that_ran_out_is_a_time_out() {
        // What gh 2.102.0 printed on a sandbox 15 minutes after its code.
        let log = format!(
            "{GH_OUTPUT}failed to authenticate via web browser: context deadline exceeded\n"
        );
        assert_eq!(gh_failed(1, &log).to_string(), "GitHub sign-in timed out");
        assert_eq!(
            gh_failed(1, "").to_string(),
            "GitHub sign-in failed (exit 1)"
        );
    }

    #[tokio::test]
    async fn no_gh_starts_nothing() {
        let ran = flow(
            Setup {
                start_exit: NO_GH,
                ..Default::default()
            },
            &crate::gate::Open,
            false,
        )
        .await;
        assert_eq!(
            ran.result.unwrap_err().to_string(),
            "GitHub CLI is not installed on the sandbox"
        );
        assert_eq!(ran.log, ["start"]);
    }

    #[tokio::test]
    async fn gives_up_when_gh_prints_no_code() {
        let ran = flow(
            Setup {
                code_after: usize::MAX,
                ..Default::default()
            },
            &crate::gate::Open,
            false,
        )
        .await;
        assert_eq!(
            ran.result.unwrap_err().to_string(),
            "The GitHub login did not start on the sandbox"
        );
        assert!(!ran.log.iter().any(|t| t.starts_with("SHOW")));
        assert_eq!(ran.log.last().unwrap(), STOP_RUNNING);
    }

    #[tokio::test]
    async fn a_failed_show_stops_gh_before_any_wait() {
        let ran = flow(
            Setup {
                show_fails: true,
                ..Default::default()
            },
            &crate::gate::Open,
            false,
        )
        .await;
        assert_eq!(ran.result.unwrap_err().to_string(), "no browser");
        assert_eq!(ran.log, ["start", "poll", SHOW, STOP_RUNNING]);
    }

    #[tokio::test]
    async fn a_failed_git_setup_says_so() {
        let ran = flow(
            Setup {
                identity_exit: 1,
                ..Default::default()
            },
            &crate::gate::Open,
            false,
        )
        .await;
        assert_eq!(
            ran.result.unwrap_err().to_string(),
            "Signed in to GitHub, but git could not be set up: gh: setup-git failed"
        );
        assert_eq!(ran.log.last().unwrap(), STOP_ENDED);
    }

    struct Closed;
    impl Gate for Closed {
        fn run(&self, _: &mut dyn FnMut()) -> bool {
            false
        }
    }

    #[tokio::test]
    async fn an_account_change_stops_the_wait() {
        let ran = flow(
            Setup {
                exit_after: usize::MAX,
                ..Default::default()
            },
            &Closed,
            false,
        )
        .await;
        let err = ran.result.unwrap_err().to_string();
        assert!(err.contains("account changed"), "{err}");
        assert_eq!(ran.log, ["start", "poll", SHOW, STOP_RUNNING]);
    }
}
