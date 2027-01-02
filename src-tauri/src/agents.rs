// Parts of this file (agent sign-in on a sandbox: the vendor login runs on the sandbox and its
// localhost callback port is forwarded over SSH) are adapted from t3boat,
// https://github.com/paukraft/t3boat, under the MIT License:
//
// MIT License
//
// Copyright (c) 2026 Pau Kraft
//
// Permission is hereby granted, free of charge, to any person obtaining a copy
// of this software and associated documentation files (the "Software"), to deal
// in the Software without restriction, including without limitation the rights
// to use, copy, modify, merge, publish, distribute, sublicense, and/or sell
// copies of the Software, and to permit persons to whom the Software is
// furnished to do so, subject to the following conditions:
//
// The above copyright notice and this permission notice shall be included in all
// copies or substantial portions of the Software.
//
// THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND, EXPRESS OR
// IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES OF MERCHANTABILITY,
// FITNESS FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT. IN NO EVENT SHALL THE
// AUTHORS OR COPYRIGHT HOLDERS BE LIABLE FOR ANY CLAIM, DAMAGES OR OTHER
// LIABILITY, WHETHER IN AN ACTION OF CONTRACT, TORT OR OTHERWISE, ARISING FROM,
// OUT OF OR IN CONNECTION WITH THE SOFTWARE OR THE USE OR OTHER DEALINGS IN THE
// SOFTWARE.
//
//! Signing Claude Code or Codex in on a sandbox with the vendor's own browser login. The login
//! runs on the sandbox and its localhost callback port is forwarded to this computer over SSH,
//! so the browser's redirect lands on the sandbox. The credential is created on the sandbox
//! and stays there. This computer's own logins are never touched.

use std::time::Duration;

use anyhow::{Context, Result, anyhow, bail};
use serde::{Deserialize, Serialize};
use tokio::time::Instant;

use crate::api::{Client, ExecRequest, ExecResult, Os};
use crate::gate::{Gate, guarded};
use crate::sandbox::ensure_running;
use crate::ssh::{self, SshTokenStore};

const EXEC_TIMEOUT_SECS: u32 = 30;
/// The start of a login on a Mac or on Windows may install the agent first.
pub(crate) const INSTALL_TIMEOUT_SECS: u32 = 300;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Agent {
    Claude,
    Codex,
}

impl Agent {
    fn login(self) -> &'static str {
        match self {
            Agent::Claude => "claude auth login",
            Agent::Codex => "codex login",
        }
    }

    /// Exits 0 once signed in.
    fn status(self) -> &'static str {
        match self {
            Agent::Claude => "claude auth status >/dev/null 2>&1",
            Agent::Codex => "codex login status >/dev/null 2>&1",
        }
    }

    /// `status` on a Mac. Claude Code keeps its login in the Keychain there, which only the
    /// user's desktop session can read: an exec and SSH are outside of it.
    fn mac_status(self) -> String {
        format!(
            "{MAC_SESSION} bash -lc 'PATH=\"$HOME/.local/bin:$PATH\"; {}'",
            self.status()
        )
    }

    fn status_on(self, os: Os) -> String {
        if os == Os::Mac {
            self.mac_status()
        } else {
            self.status().to_string()
        }
    }

    /// The agent's command, and what installs it on a Mac or on Windows, whose images have
    /// neither agent.
    fn install_on(self, os: Os) -> (&'static str, String) {
        match (self, os) {
            (Agent::Claude, Os::Windows) => ("claude", winget("Anthropic.ClaudeCode")),
            (Agent::Codex, Os::Windows) => ("codex", winget("OpenAI.Codex")),
            (Agent::Claude, _) => (
                "claude",
                "curl -fsSL https://claude.ai/install.sh | bash >&2".into(),
            ),
            (Agent::Codex, _) => ("codex", "npm install -g @openai/codex >&2".into()),
        }
    }

    fn label(self) -> &'static str {
        match self {
            Agent::Claude => "Claude Code",
            Agent::Codex => "Codex",
        }
    }
}

/// Installs a package on Windows with its own package manager, and makes it found at once.
pub(crate) fn winget(id: &str) -> String {
    format!(
        "winget install -e --id {id} --source winget --silent --disable-interactivity \
         --accept-source-agreements --accept-package-agreements >&2\n\
         PATH=\"$PATH:$HOME/AppData/Local/Microsoft/WinGet/Links:/c/Program Files/GitHub CLI\""
    )
}

/// Waits and limits of the flow. Short under test so flow tests stay fast.
#[derive(Debug, Clone, Copy)]
struct Timing {
    url_poll: Duration,
    url_timeout: Duration,
    status_poll: Duration,
    login_timeout: Duration,
}

const TIMING: Timing = if cfg!(test) {
    Timing {
        url_poll: Duration::from_millis(10),
        url_timeout: Duration::from_millis(500),
        status_poll: Duration::from_millis(10),
        login_timeout: Duration::from_millis(500),
    }
} else {
    // Every poll is an API exec, so the URL poll is 1 s, not faster.
    Timing {
        url_poll: Duration::from_secs(1),
        url_timeout: Duration::from_secs(30),
        status_poll: Duration::from_secs(3),
        login_timeout: Duration::from_secs(600),
    }
};

/// A running local port forward. Dropping it ends the forward.
pub trait Forward: Send {
    /// The exit code once the forward has ended on its own (-1 when killed by a signal).
    fn exited(&mut self) -> Option<i32>;
}

impl Forward for tokio::process::Child {
    fn exited(&mut self) -> Option<i32> {
        match self.try_wait() {
            Ok(Some(status)) => Some(status.code().unwrap_or(-1)),
            Ok(None) => None,
            Err(_) => Some(-1),
        }
    }
}

/// Starts the local port forward.
pub trait ForwardSpawner: Send + Sync {
    fn spawn(&self, port: u16, args: &[String]) -> std::io::Result<Box<dyn Forward>>;
}

/// Runs the local `ssh` binary. The child is killed when the guard drops.
pub struct SshSpawner;

impl ForwardSpawner for SshSpawner {
    fn spawn(&self, _port: u16, args: &[String]) -> std::io::Result<Box<dyn Forward>> {
        let child = tokio::process::Command::from(crate::process::command("ssh"))
            .args(args)
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .kill_on_drop(true)
            .spawn()?;
        Ok(Box::new(child))
    }
}

/// Where a login keeps its files on the sandbox: `/tmp/instaade-agent.` and the ten letters and
/// digits `mktemp` makes up (GNU's and BSD's both use only those). The sandbox prints the dir
/// back, and cleanup kills a process group and removes the dir by it, so only a path of exactly
/// this shape is ever used.
const DIR_PREFIX: &str = "/tmp/instaade-agent.";
const DIR_RANDOM: usize = 10;

/// A login's temp dir, of exactly the shape `start_command` asks `mktemp` for. Nothing else
/// reaches a command, so it holds nothing a shell reads in single quotes.
#[derive(Debug, Clone, PartialEq, Eq)]
struct LoginDir(String);

impl LoginDir {
    /// `/tmp/instaade-agent.` and `DIR_RANDOM` ASCII letters and digits, and nothing else: no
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

/// The shell command that starts the login detached and prints its temp dir as the last line.
/// The CLI hands the sign-in URL to `$BROWSER`; the script there records it in `$d/url`.
/// `setsid -f` keeps the login alive after the exec returns. `script` gives the login a
/// terminal in a session of its own, whose id (the login's own process) it writes to `$d/pid`
/// before it becomes the login.
fn start_command(agent: Agent) -> String {
    format!(
        "d=$(mktemp -d {DIR_PREFIX}{}) || exit 1; \
         printf '#!/bin/sh\\necho \"$1\" > %s/url\\n' \"$d\" > \"$d/browser\"; \
         chmod +x \"$d/browser\"; \
         BROWSER=\"$d/browser\" INSTAADE_LOGIN_DIR=\"$d\" setsid -f nohup script -qfec \
         'echo $$ >\"$INSTAADE_LOGIN_DIR/pid\"; exec {}' \"$d/log\" >/dev/null 2>&1; \
         echo \"$d\"",
        "X".repeat(DIR_RANDOM),
        agent.login()
    )
}

/// Runs what follows as the same user in the desktop session of a Mac.
pub(crate) const MAC_SESSION: &str =
    r#"sudo -n launchctl asuser "$(id -u)" sudo -n -u "$(id -un)" -H"#;

/// Windows ends what an exec started and left behind, unless it got away into a session of its
/// own. So an exec there waits for the first output of the login it starts.
pub(crate) const LOGIN_RUNS: &str =
    r#"[ -z "${MSYSTEM:-}" ] || for _ in $(seq 100); do [ -s "$d/log" ] && break; sleep 0.1; done"#;

/// `start_command` on a Mac. It installs the agent when it is missing. macOS has no `setsid`,
/// and its `script` needs a terminal, so perl, which macOS brings, puts the login in a session
/// of its own and writes its id to `$d/pid`. It runs in the desktop session, where the Keychain
/// is. Codex prints its sign-in URL and ignores `$BROWSER`: the URL is then in `$d/log`.
/// Windows's Git Bash is as macOS here, but has no desktop session to reach: agents keep their
/// sign-in in files there.
fn start_command_on(os: Os, agent: Agent) -> String {
    let (cli, install) = agent.install_on(os);
    let session = if os == Os::Mac { MAC_SESSION } else { "" };
    format!(
        r##"export PATH="$HOME/.local/bin:$PATH"
if ! command -v {cli} >/dev/null 2>&1; then
  {install}
  hash -r
  command -v {cli} >/dev/null 2>&1 || {{ echo "{label} could not be installed" >&2; exit {NOT_INSTALLED}; }}
fi
d=$(mktemp -d {DIR_PREFIX}{random}) || exit 1
printf '#!/bin/sh
echo "$1" > %s/url
' "$d" > "$d/browser"
cat > "$d/run" <<'__RUN_EOF__'
#!/bin/bash -l
d=$(dirname "$0")
export PATH="$HOME/.local/bin:$PATH" BROWSER="$d/browser"
exec perl -MPOSIX -e 'POSIX::setsid(); open F, ">", shift; print F "$$
"; close F; exec @ARGV' "$d/pid" {login} </dev/null >"$d/log" 2>&1
__RUN_EOF__
chmod +x "$d/browser" "$d/run"
{session} sh -c 'nohup "$1/run" >/dev/null 2>&1 </dev/null &' _ "$d" || exit 1
{LOGIN_RUNS}
echo "$d""##,
        label = agent.label(),
        random = "X".repeat(DIR_RANDOM),
        login = agent.login(),
    )
}

/// Exit code of `start_command_on` when the agent is missing and does not install.
const NOT_INSTALLED: i32 = 4;

/// Best effort: stops the process group the login runs in (its id is in `$d/pid`), so a login
/// the user runs on the sandbox stays, then drops the temp dir. Both happen only when the dir
/// is a real dir of this user, not a link: the path has the right shape (`LoginDir`), but what
/// is there is the sandbox's. An id that is missing, not a number, 0 or 1, or a `pid` that is a
/// link, stops nothing.
fn stop_command(dir: &LoginDir) -> String {
    format!(
        "d='{}'; if [ -d \"$d\" ] && [ ! -L \"$d\" ] && [ -O \"$d\" ]; then \
         p=$(cat \"$d/pid\" 2>/dev/null); [ -L \"$d/pid\" ] && p=; \
         case \"$p\" in ''|*[!0-9]*|0|1) ;; *) kill -s TERM -- \"-$p\" 2>/dev/null ;; esac; \
         rm -rf \"$d\"; fi",
        dir.as_str()
    )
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

/// True when the agent's own status command exits 0. An error when it did not run. One exec; do not call on a timer.
pub async fn signed_in(client: &Client, id: &str, agent: Agent, os: Os) -> Result<bool> {
    let r = exec(client, id, agent.status_on(os)).await?;
    Ok(r.exit_code == 0)
}

/// Marks Claude Code's first-run setup as done for the sandbox's user, so the first `claude`
/// in a terminal there does not ask for a login again after a sign-in. It merges
/// `"hasCompletedOnboarding": true` into `~/.claude.json` and keeps every other key. It makes
/// the file when there is none, and writes nothing when the flag is already set. It leaves a
/// file as it is (exit 1, the reason on one line of stderr) when it is not a regular file with
/// a JSON object in UTF-8, or when a number in it would come back with another value: a double
/// holds it only rounded (`0.1234567890123456789`, `9007199254740993`, `5e-400`) or not at all
/// (`1e400`). Only the spelling of a number may change (`1e-7` to `1e-07`, `100.0` to `100`).
///
/// Claude Code saves this file holding a lock, the directory `~/.claude.json.lock` (its
/// proper-lockfile, stale once its mtime is 10 s old), and reads the file again under it. The
/// merge holds the same lock, so neither loses the other's change. It waits up to 2 s for the
/// lock, removes a stale one as Claude Code does, and else leaves the file as it is. Anything
/// but a directory there is not a lock it knows, and it leaves the file as it is.
///
/// A link is followed to its end, also to a target that does not exist yet, and the end is
/// written, so every link stays a link. Each link's target is joined to the link's directory
/// as written and nothing is normalized, so the kernel resolves `..` and linked directories as
/// it would for `claude`. A chain of more than 40 links (Linux's limit), which a loop also is,
/// changes nothing. Right before the rename, the links must still lead to the same file with
/// the bytes the merge read, else it follows them, reads and merges again, three times at most.
/// That catches a writer that takes no lock, and a link that appears meanwhile.
///
/// It writes a new file next to the end and renames it over, with the old file's mode. python3
/// runs it, else node, and both give the same values, but for the order of keys that look like
/// integers, which node, like Claude Code, puts first.
///
/// Windows has neither, but Git Bash brings perl. It takes the same lock and compares before
/// the rename too, but tries once. Git Bash may lack perl's JSON modules, so a grammar in a
/// regex checks the file and finds its own flag, not one in a nested object or a text. A flag
/// that is missing goes in front of the file's keys, and the rest keeps every byte.
const ONBOARDING_COMMAND: &str = r#"if [ -n "${MSYSTEM:-}" ]; then
perl -e '
my ($file, $held, $tries) = ($ARGV[0], 0, 0);
my $lock = "$file.lock";
for (1 .. 40) {
  my $to = readlink $file // last;
  $file = $to =~ m{^(?:/|\w:)} ? $to : $file =~ s{[^/]*$}{$to}r;
}
my $temp = "$file.$$";
END { if ($held) { unlink $temp; rmdir $lock } }
until ($held = mkdir $lock) {
  rmdir $lock if time - ((stat $lock)[9] // time) > 10;
  die "$lock is held: left as it is\n" if ++$tries > 20;
  select undef, undef, undef, 0.1;
}
sub text {
  return "{}" unless -e $file;
  open my $in, "<", $file or die "$file: $!\n";
  local $/;
  return <$in> // "";
}
my $json = qr/(?(DEFINE)
  (?<s>[ \t\r\n]*+)
  (?<str>"(?:(?:[^"\\\x00-\x1f]++|\\(?:["\\\/bfnrt]|u[0-9a-fA-F]{4})){1,999}+)*+")
  (?<num>-?(?:0|[1-9][0-9]*+)(?:\.[0-9]++)?+(?:[eE][-+]?[0-9]++)?+)
  (?<list>\[(?&s)(?:(?&val)(?&s)(?:,(?&s)(?&val)(?&s))*+)?+\])
  (?<val>(?&str)|(?&num)|true|false|null|(?&list)|(?&obj))
  (?<pair>(?&s)(?&str)(?&s):(?&s)(?&val)(?&s))
  (?<obj>\{(?:(?&pair)(?:,(?&pair))*+|(?&s))\})
)/x;
my $old = text();
utf8::decode(my $copy = $old) && $old =~ /\A(?&s)(?&obj)(?&s)\z$json/
  or die "$file is not a JSON object: left as it is\n";
my $new = $old;
$new =~ s/\A((?&s)\{(?:(?&pair),)*(?&s)"hasCompletedOnboarding"(?&s):(?&s))(?&val)$json/$1true/
  or $new =~ s/\{(\s*\})?/"{ \"hasCompletedOnboarding\": true" . ($1 || ",")/e;
exit if $new eq $old;
open my $out, ">", $temp or die "$temp: $!\n";
print $out $new;
close $out or die "$temp: $!\n";
text() eq $old or die "$file changed: left as it is\n";
rename $temp, $file or die "$file: $!\n";
' ~/.claude.json
elif command -v python3 >/dev/null 2>&1; then
python3 - <<'__ONBOARDING_EOF__'
import contextlib, errno, json, math, os, re, stat, sys, time
from decimal import Decimal
name = os.path.join(os.path.expanduser("~"), ".claude.json")
lock = name + ".lock"
path = name
class Changed(ValueError):
    pass
# Every number must keep its value through a double, as node and Claude Code read it.
def kept(parse):
    def check(text):
        value = float(text)
        if not math.isfinite(value) or Decimal(text) != Decimal(repr(value)):
            raise Changed(text)
        return parse(text)
    return check
def refuse(text):
    raise ValueError(text)
def leave(why, where=None):
    sys.exit(f"{where or path}{why}: left as it is")
def reason(e):
    return e.strerror if isinstance(e, OSError) else e
# The end of the links from ~/.claude.json, at most 40, its directory written as reached.
def resolve():
    found = name
    for hops in range(41):
        try:
            target = os.readlink(found)
        except OSError as e:
            if e.errno in (errno.EINVAL, errno.ENOENT):
                break
            leave(f": {reason(e)}", found)
        if hops == 40:
            leave(": a chain of more than 40 links", found)
        found = os.path.join(os.path.dirname(found), target)
    if re.search(r"(^|/)(\.\.?)?$", found):
        leave(": not a file name", found)
    return found
# The bytes and the mode of the file, or None when there is none.
def read():
    try:
        fd = os.open(path, os.O_RDONLY | os.O_NONBLOCK)
    except FileNotFoundError:
        return None, 0o600
    info = os.fstat(fd)
    if not stat.S_ISREG(info.st_mode):
        os.close(fd)
        raise OSError(errno.EINVAL, "not a regular file")
    with os.fdopen(fd, "rb") as f:
        return f.read(), stat.S_IMODE(info.st_mode)
def merge():
    global path
    for attempt in range(3):
        path = resolve()
        try:
            before, mode = read()
        except OSError as e:
            leave(f": {reason(e)}")
        config = {}
        if before is not None:
            try:
                config = json.loads(before.decode("utf-8"), parse_int=kept(int),
                                    parse_float=kept(float), parse_constant=refuse)
            except Changed as e:
                leave(f": the number {e} would change")
            except ValueError:
                config = None
            if not isinstance(config, dict):
                leave(" is not a JSON object")
            if config.get("hasCompletedOnboarding") is True:
                return
        config["hasCompletedOnboarding"] = True
        tmp = None
        try:
            new = f"{os.path.dirname(path)}/.claude.json.{os.getpid()}.{time.time_ns()}"
            fd = os.open(new, os.O_WRONLY | os.O_CREAT | os.O_EXCL, 0o600)
            tmp = new
            # A lone surrogate stays a \u escape, as node writes it.
            with os.fdopen(fd, "w", encoding="utf-8", errors="backslashreplace") as f:
                json.dump(config, f, indent=2, ensure_ascii=False)
            os.chmod(tmp, mode)
            # The same file, with the same bytes, right before the rename.
            if resolve() == path and read()[0] == before:
                os.replace(tmp, path)
                tmp = None
                return
        except Exception as e:
            leave(f": {reason(e)}")
        finally:
            if tmp is not None:
                os.unlink(tmp)
    leave(" kept changing while it was merged")
def acquire():
    for attempt in range(20):
        try:
            os.mkdir(lock)
            return
        except FileExistsError:
            pass
        except OSError as e:
            leave(f": {reason(e)}", lock)
        try:
            info = os.lstat(lock)
        except OSError:
            continue
        if not stat.S_ISDIR(info.st_mode):
            leave(": not a lock directory", lock)
        if time.time() - info.st_mtime > 10:
            with contextlib.suppress(OSError):
                os.rmdir(lock)
            continue
        time.sleep(0.1)
    leave(": held by another process", lock)
acquire()
try:
    merge()
finally:
    with contextlib.suppress(OSError):
        os.rmdir(lock)
__ONBOARDING_EOF__
elif command -v node >/dev/null 2>&1; then
node - <<'__ONBOARDING_EOF__'
const fs = require("fs");
const path = require("path");
const name = path.join(require("os").homedir(), ".claude.json");
const lock = `${name}.lock`;
let file = name;
let held = false;
process.on("exit", () => {
  if (held) try { fs.rmdirSync(lock); } catch (e) {}
});
const leave = (why, where = file) => {
  console.error(`${where}${why}: left as it is`);
  process.exit(1);
};
const fail = (message, where) => Object.assign(new Error(message), { where });
// The end of the links from ~/.claude.json, at most 40, its directory written as reached.
const resolve = () => {
  let found = name;
  for (let hops = 0; hops <= 40; hops++) {
    let target;
    try {
      target = fs.readlinkSync(found);
    } catch (e) {
      if (e.code === "EINVAL" || e.code === "ENOENT") break;
      throw fail(e.message, found);
    }
    if (hops === 40) throw fail("a chain of more than 40 links", found);
    const dir = path.dirname(found);
    found = target.startsWith("/") ? target : `${dir === "/" ? "" : dir}/${target}`;
  }
  if (/(^|\/)(\.\.?)?$/.test(found)) throw fail("not a file name", found);
  return found;
};
// The bytes and the mode of the file, or null when there is none.
const read = () => {
  let fd;
  try {
    fd = fs.openSync(file, fs.constants.O_RDONLY | fs.constants.O_NONBLOCK);
  } catch (e) {
    if (e.code === "ENOENT") return [null, 0o600];
    throw e;
  }
  try {
    const info = fs.fstatSync(fd);
    if (!info.isFile()) throw fail("not a regular file");
    return [fs.readFileSync(fd), info.mode & 0o7777];
  } finally {
    fs.closeSync(fd);
  }
};
// The value of a decimal: its sign, its digits without zeros at either end, and the exponent
// of the last digit.
const value = (s) => {
  const [, sign, whole, frac = "", exp = "0"] = /^(-?)(\d+)(?:\.(\d+))?(?:[eE]([+-]?\d+))?$/.exec(s);
  const lead = (whole + frac).replace(/^0+/, "");
  const digits = lead.replace(/0+$/, "");
  if (digits === "") return "0";
  return `${sign}${digits}e${Number(exp) - frac.length + lead.length - digits.length}`;
};
const merge = () => {
  for (let attempt = 0; attempt < 3; attempt++) {
    let before;
    let mode;
    try {
      file = resolve();
      [before, mode] = read();
    } catch (e) {
      leave(`: ${e.message}`, e.where);
    }
    let config = {};
    if (before !== null) {
      let text = "";
      try {
        text = new TextDecoder("utf-8", { fatal: true, ignoreBOM: true }).decode(before);
        config = JSON.parse(text);
      } catch (e) {
        config = null;
      }
      if (config === null || typeof config !== "object" || Array.isArray(config)) {
        leave(" is not a JSON object");
      }
      // A number is written back as String(Number(text)): it must have the value it has in
      // the file.
      for (const [token] of text.matchAll(/"(?:[^"\\]|\\[\s\S])*"|-?\d+(?:\.\d+)?(?:[eE][+-]?\d+)?/g)) {
        if (token[0] === '"') continue;
        const n = Number(token);
        if (!Number.isFinite(n) || value(token) !== value(String(n))) {
          leave(`: the number ${token} would change`);
        }
      }
      if (config.hasCompletedOnboarding === true) return;
    }
    config.hasCompletedOnboarding = true;
    const tmp = `${path.dirname(file)}/.claude.json.${process.pid}.${Date.now()}`;
    let made = false;
    let failed = null;
    try {
      const fd = fs.openSync(tmp, "wx", 0o600);
      made = true;
      try {
        fs.writeFileSync(fd, JSON.stringify(config, null, 2));
      } finally {
        fs.closeSync(fd);
      }
      fs.chmodSync(tmp, mode);
      // The same file, with the same bytes, right before the rename.
      if (resolve() === file) {
        const [now] = read();
        if (before === null ? now === null : now !== null && before.equals(now)) {
          fs.renameSync(tmp, file);
          return;
        }
      }
    } catch (e) {
      failed = e;
    }
    if (made) try { fs.unlinkSync(tmp); } catch (e) {}
    if (failed !== null) leave(`: ${failed.message}`, failed.where);
  }
  leave(" kept changing while it was merged");
};
const pause = (ms) => Atomics.wait(new Int32Array(new SharedArrayBuffer(4)), 0, 0, ms);
const acquire = () => {
  for (let attempt = 0; attempt < 20; attempt++) {
    try {
      fs.mkdirSync(lock);
      held = true;
      return;
    } catch (e) {
      if (e.code !== "EEXIST") leave(`: ${e.message}`, lock);
    }
    let info;
    try {
      info = fs.lstatSync(lock);
    } catch (e) {
      continue;
    }
    if (!info.isDirectory()) leave(": not a lock directory", lock);
    if (Date.now() - info.mtimeMs > 10000) {
      try { fs.rmdirSync(lock); } catch (e) {}
      continue;
    }
    pause(100);
  }
  leave(": held by another process", lock);
};
acquire();
merge();
__ONBOARDING_EOF__
else
  echo "Neither python3 nor node is on the sandbox: ~/.claude.json was not changed" >&2
  exit 1
fi"#;

/// Exit code of `onboarding_if_signed_in_command` when Claude Code is not signed in.
pub(crate) const CLAUDE_SIGNED_OUT: i32 = 10;

/// `ONBOARDING_COMMAND`, only when Claude Code is signed in on the sandbox.
pub(crate) fn onboarding_if_signed_in_command() -> String {
    format!(
        "{} || exit {CLAUDE_SIGNED_OUT}\n{ONBOARDING_COMMAND}",
        Agent::Claude.status()
    )
}

/// Runs an onboarding command. An error says why it failed.
async fn run_onboarding(client: &Client, id: &str, cmd: String) -> Result<ExecResult> {
    let r = exec(client, id, cmd).await?;
    if r.timed_out {
        bail!("timed out after {EXEC_TIMEOUT_SECS} s");
    }
    Ok(r)
}

fn onboarding_failed(r: &ExecResult) -> anyhow::Error {
    anyhow!(
        "exit {}: {}",
        r.exit_code,
        r.stderr.trim().chars().take(200).collect::<String>()
    )
}

/// Marks Claude Code's first-run setup as done on the sandbox (`ONBOARDING_COMMAND`). One exec.
async fn finish_onboarding(client: &Client, id: &str) -> Result<()> {
    let r = run_onboarding(client, id, ONBOARDING_COMMAND.to_string()).await?;
    if r.exit_code != 0 {
        return Err(onboarding_failed(&r));
    }
    Ok(())
}

/// Marks Claude Code's first-run setup as done on the sandbox when Claude Code is signed in
/// there. One exec. False when it is not signed in, and then nothing changes.
pub async fn finish_onboarding_if_signed_in(client: &Client, id: &str) -> Result<bool> {
    let r = run_onboarding(client, id, onboarding_if_signed_in_command()).await?;
    match r.exit_code {
        0 => Ok(true),
        CLAUDE_SIGNED_OUT => Ok(false),
        _ => Err(onboarding_failed(&r)),
    }
}

/// Signs `agent` in on the sandbox: the user finishes the login in this computer's browser.
pub async fn sign_in(
    client: &Client,
    store: &dyn SshTokenStore,
    id: &str,
    agent: Agent,
    open_url: impl Fn(&str) -> Result<()>,
    gate: &dyn Gate,
) -> Result<()> {
    sign_in_with(
        client,
        store,
        id,
        agent,
        open_url,
        gate,
        &SshSpawner,
        TIMING,
    )
    .await
}

#[allow(clippy::too_many_arguments)]
async fn sign_in_with(
    client: &Client,
    store: &dyn SshTokenStore,
    id: &str,
    agent: Agent,
    open_url: impl Fn(&str) -> Result<()>,
    gate: &dyn Gate,
    spawner: &dyn ForwardSpawner,
    timing: Timing,
) -> Result<()> {
    let os = ensure_running(client, id).await?.os();
    let out = if os != Os::Linux {
        exec_within(
            client,
            id,
            start_command_on(os, agent),
            INSTALL_TIMEOUT_SECS,
        )
        .await?
    } else {
        exec(client, id, start_command(agent)).await?
    };
    if os != Os::Linux && out.exit_code == NOT_INSTALLED {
        bail!("{} could not be installed on the sandbox", agent.label());
    }
    let last = out.stdout.lines().last().unwrap_or_default();
    if out.exit_code != 0 || last.is_empty() {
        bail!("The {} login did not start on the sandbox", agent.label());
    }
    // The dir goes back into commands, and cleanup kills and removes by it: any other path is
    // never used, not even in this message, as it may hold anything.
    let Some(dir) = LoginDir::parse(last) else {
        bail!(
            "The {} login did not start in InstaADE's own folder on the sandbox, so InstaADE \
             stopped and removed nothing there",
            agent.label()
        );
    };
    let result = finish(
        client, store, id, agent, os, &open_url, gate, spawner, timing, &dir,
    )
    .await;
    // Best effort: stop a login nobody finished, and drop the temp dir.
    let _ = exec(client, id, stop_command(&dir)).await;
    // Signed in, Claude Code still shows its first-run setup, with a login, at the first
    // `claude` in a terminal. After the stop, so the login is done with the file (and the
    // merge holds Claude Code's lock if it is still saving). Best effort: the sign-in worked
    // either way.
    if result.is_ok()
        && agent == Agent::Claude
        && let Err(e) = finish_onboarding(client, id).await
    {
        eprintln!("Claude Code: could not mark its first-run setup done on sandbox {id}: {e:#}");
    }
    result
}

#[allow(clippy::too_many_arguments)]
async fn finish(
    client: &Client,
    store: &dyn SshTokenStore,
    id: &str,
    agent: Agent,
    os: Os,
    open_url: &impl Fn(&str) -> Result<()>,
    gate: &dyn Gate,
    spawner: &dyn ForwardSpawner,
    timing: Timing,
    dir: &LoginDir,
) -> Result<()> {
    let started = Instant::now();
    let url = loop {
        let d = dir.as_str();
        // Off Linux also what the login printed (`start_command_on`). Claude Code prints
        // another URL too, for a code typed by hand, so only one with a local callback counts.
        let cmd = if os != Os::Linux {
            format!("cat '{d}/url' '{d}/log' 2>/dev/null")
        } else {
            format!("cat '{d}/url' 2>/dev/null")
        };
        let out = exec(client, id, cmd).await?;
        if let Some(url) = out
            .stdout
            .split_whitespace()
            .filter(|w| os == Os::Linux || callback_port(w).is_some())
            .find(|w| w.starts_with("https://"))
        {
            break url.to_owned();
        }
        if started.elapsed() > timing.url_timeout {
            bail!("The {} login did not start on the sandbox", agent.label());
        }
        tokio::time::sleep(timing.url_poll).await;
    };
    let port = callback_port(&url).ok_or_else(|| anyhow!("This login has no local callback"))?;
    // The ordinary token: the forward is a login the user started, and it ends with it.
    let token = ssh::token(client, store, id, ssh::Kind::Ordinary, gate).await?;
    // Dropped on every exit from here on, which ends the forward.
    let mut forward = guarded(gate, || {
        spawner.spawn(port, &ssh::forward_args(&token, port))
    })
    .ok_or_else(account_changed)?
    .with_context(|| format!("Could not forward port {port} for the login"))?;
    guarded(gate, || open_url(&url)).ok_or_else(account_changed)??;
    let waiting = Instant::now();
    loop {
        tokio::time::sleep(timing.status_poll).await;
        if exec(client, id, agent.status_on(os)).await?.exit_code == 0 {
            return Ok(());
        }
        // ssh exits at once when the port is busy or the login is refused.
        if forward.exited().is_some() {
            bail!("Could not forward port {port} to the sandbox. Is another app using it?");
        }
        if waiting.elapsed() > timing.login_timeout {
            bail!("Sign-in timed out");
        }
    }
}

fn account_changed() -> anyhow::Error {
    anyhow!("The account changed. Nothing was done.")
}

/// The port of a `redirect_uri=http://localhost:<port>/...` (or 127.0.0.1) parameter.
pub fn callback_port(url: &str) -> Option<u16> {
    let url = url::Url::parse(url).ok()?;
    let redirect = url.query_pairs().find(|(k, _)| k == "redirect_uri")?.1;
    let redirect = url::Url::parse(&redirect).ok()?;
    matches!(redirect.host_str()?, "localhost" | "127.0.0.1").then_some(())?;
    redirect.port()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::api::Credentials;
    use crate::ssh::MemorySshStore;
    use async_trait::async_trait;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::{Arc, Mutex};
    use url::Url;
    use wiremock::matchers::{body_json, method, path};
    use wiremock::{Mock, MockServer, Request, ResponseTemplate};

    const CLAUDE_URL: &str = "https://claude.com/cai/oauth/authorize?code=true&redirect_uri=http%3A%2F%2Flocalhost%3A43327%2Fcallback&state=x";

    #[test]
    fn finds_the_local_callback_port() {
        let codex = "https://auth.openai.com/oauth/authorize?redirect_uri=http%3A%2F%2F127.0.0.1%3A1455%2Fauth%2Fcallback";
        let manual = "https://claude.com/cai/oauth/authorize?redirect_uri=https%3A%2F%2Fplatform.claude.com%2Foauth%2Fcode%2Fcallback";
        assert_eq!(callback_port(CLAUDE_URL), Some(43327));
        assert_eq!(callback_port(codex), Some(1455));
        assert_eq!(callback_port(manual), None);
    }

    #[test]
    fn start_command_mentions_the_pieces() {
        let cmd = start_command(Agent::Claude);
        assert!(cmd.starts_with("d=$(mktemp -d /tmp/instaade-agent.XXXXXXXXXX) || exit 1; "));
        assert!(cmd.contains("BROWSER="));
        assert!(cmd.contains("setsid -f"));
        assert!(cmd.contains("'echo $$ >\"$INSTAADE_LOGIN_DIR/pid\"; exec claude auth login'"));
        assert!(cmd.trim_end().ends_with("echo \"$d\""));
        assert!(start_command(Agent::Codex).contains("; exec codex login'"));
    }

    #[test]
    fn a_mac_logs_in_and_reads_its_status_in_the_desktop_session() {
        for (agent, install) in [
            (Agent::Claude, "https://claude.ai/install.sh"),
            (Agent::Codex, "npm install -g @openai/codex"),
        ] {
            let cmd = start_command_on(Os::Mac, agent);
            let cli = agent.login().split(' ').next().unwrap();
            // Installed only when missing, and the login starts only once it is there.
            let check = cmd.find(&format!("if ! command -v {cli}")).unwrap();
            assert!(check < cmd.find(install).unwrap());
            assert!(cmd.find(install).unwrap() < cmd.find("mktemp").unwrap());
            assert!(cmd.contains(&format!("\"$d/pid\" {} </dev/null", agent.login())));
            assert!(cmd.contains("launchctl asuser"));
            // macOS has neither of these, or not as Linux has them.
            assert!(!cmd.contains("setsid -f") && !cmd.contains("script -q"));
            assert!(cmd.ends_with("\necho \"$d\""));
            let status = agent.status_on(Os::Mac);
            assert!(status.contains("launchctl asuser") && status.contains(agent.status()));
            assert_eq!(agent.status_on(Os::Linux), agent.status());
        }
    }

    #[test]
    fn windows_installs_the_agent_and_logs_in_outside_of_any_mac_session() {
        for (agent, id) in [
            (Agent::Claude, "Anthropic.ClaudeCode"),
            (Agent::Codex, "OpenAI.Codex"),
        ] {
            let cmd = start_command_on(Os::Windows, agent);
            assert!(cmd.contains(&format!("winget install -e --id {id} ")));
            assert!(cmd.contains(&format!("\"$d/pid\" {} </dev/null", agent.login())));
            assert!(cmd.ends_with(&format!("\n{LOGIN_RUNS}\necho \"$d\"")));
            assert!(!cmd.contains("launchctl") && !cmd.contains("npm"));
            assert_eq!(agent.status_on(Os::Windows), agent.status());
        }
    }

    #[cfg(unix)]
    #[test]
    fn the_mac_commands_are_valid_sh() {
        for cmd in [
            start_command_on(Os::Mac, Agent::Claude),
            start_command_on(Os::Mac, Agent::Codex),
            start_command_on(Os::Windows, Agent::Claude),
            Agent::Claude.mac_status(),
            Agent::Codex.mac_status(),
        ] {
            let st = std::process::Command::new("/bin/sh")
                .args(["-n", "-c", &cmd])
                .status()
                .unwrap();
            assert!(st.success(), "{cmd}");
        }
    }

    /// A dir of the login's own shape, as a sandbox prints it.
    const DIR: &str = "/tmp/instaade-agent.AbCdEf1234";

    fn dir() -> LoginDir {
        LoginDir::parse(DIR).unwrap()
    }

    /// Paths a changed sandbox or a bad answer could print, none of them the login's own.
    const NOT_OURS: [&str; 16] = [
        "",
        "/home/dev/project",
        "/tmp/../home/dev/project",
        "/tmp/instaade-agent.x/../..",
        "/tmp/instaade-agent.AbCdEf1234/extra",
        "/tmp/instaade-agent.AbCdEf1234/",
        "/tmp/instaade-agent.AbCdEf1234/..",
        "/tmp/instaade-agent.AbCdEf123",
        "/tmp/instaade-agent.AbCdEf12345",
        "/tmp/instaade-agent.AbCd..1234",
        "/tmp/instaade-agent.AbCdEf123\n",
        "/tmp/instaade-agent.AbCd'f1234",
        "/tmp/instaade-agent.AbCd\"f1234",
        "/data/tmp/instaade-agent.AbCdEf1234",
        "tmp/instaade-agent.AbCdEf1234",
        "/tmp/tmp.Wwc3DOhC78",
    ];

    #[test]
    fn only_a_dir_of_the_login_s_own_shape_is_taken() {
        assert_eq!(LoginDir::parse(DIR).map(|d| d.0), Some(DIR.to_string()));
        // What GNU mktemp 9.7 made on a sandbox.
        assert!(LoginDir::parse("/tmp/instaade-agent.BFhfv7HILM").is_some());
        for path in NOT_OURS {
            assert_eq!(LoginDir::parse(path), None, "{path:?}");
        }
    }

    /// A path a changed sandbox or a bad answer prints in place of the login's dir: the login
    /// goes on without InstaADE, which reads nothing there, kills nothing, removes nothing,
    /// opens nothing, and says so without the path.
    #[tokio::test]
    async fn a_dir_that_is_not_the_login_s_own_is_never_read_stopped_or_removed() {
        for printed in NOT_OURS {
            let server = MockServer::start().await;
            mount_common(&server).await;
            let log = Log::default();
            let sent = log.clone();
            Mock::given(method("POST"))
                .and(path("/v1/machines/m1/exec"))
                .respond_with(move |req: &Request| {
                    let body: serde_json::Value = serde_json::from_slice(&req.body).unwrap();
                    let cmd = body["cmd"].as_str().unwrap().to_string();
                    let start = cmd.starts_with("d=$(mktemp");
                    sent.lock().unwrap().push(cmd);
                    if start {
                        exec_out(&format!("noise\n{printed}\n"), 0)
                    } else {
                        exec_out(CLAUDE_URL, 0)
                    }
                })
                .mount(&server)
                .await;
            let spawner = fake(&log);
            let err = sign_in_with(
                &client(&server),
                &MemorySshStore::default(),
                "m1",
                Agent::Claude,
                |u| {
                    log.lock().unwrap().push(format!("OPEN {u}"));
                    Ok(())
                },
                &crate::gate::Open,
                &spawner,
                TIMING,
            )
            .await
            .unwrap_err()
            .to_string();
            assert_eq!(tags(&log), ["start"], "{printed:?}");
            assert!(err.contains("login did not start"), "{printed:?}: {err}");
            if !printed.trim().is_empty() {
                assert!(!err.contains(printed.trim()), "{printed:?}: {err}");
            }
        }
    }

    /// Runs the real command with stub `setsid`, `script` and `claude` first on PATH.
    #[cfg(unix)]
    #[test]
    fn start_command_runs_and_records_the_url() {
        use std::os::unix::fs::PermissionsExt;
        let url = "https://example.test/x?redirect_uri=http%3A%2F%2Flocalhost%3A43327%2Fcb";
        let stubs = tempfile::tempdir().unwrap();
        let write = |name: &str, body: &str| {
            let f = stubs.path().join(name);
            std::fs::write(&f, body).unwrap();
            std::fs::set_permissions(&f, std::fs::Permissions::from_mode(0o755)).unwrap();
        };
        write(
            "setsid",
            "#!/bin/sh\n[ \"$1\" = \"-f\" ] && shift\n\"$@\" &\n",
        );
        write("script", "#!/bin/sh\nexec sh -c \"$2\"\n");
        write("claude", &format!("#!/bin/sh\n\"$BROWSER\" '{url}'\n"));
        let path = format!(
            "{}:{}",
            stubs.path().display(),
            std::env::var("PATH").unwrap()
        );
        let out = std::process::Command::new("sh")
            .arg("-c")
            .arg(start_command(Agent::Claude))
            .env("PATH", path)
            .output()
            .unwrap();
        assert!(
            out.status.success(),
            "{}",
            String::from_utf8_lossy(&out.stderr)
        );
        let stdout = String::from_utf8(out.stdout).unwrap();
        // mktemp made it where the login asked, in the shape cleanup takes.
        let login = LoginDir::parse(stdout.lines().last().unwrap()).unwrap();
        let dir = std::path::PathBuf::from(login.as_str());
        assert!(dir.is_dir());
        let mode = std::fs::metadata(dir.join("browser"))
            .unwrap()
            .permissions()
            .mode();
        assert!(mode & 0o111 != 0, "browser is not executable");
        // The login runs detached, so wait briefly for it to call the browser script.
        let mut got = String::new();
        for _ in 0..100 {
            got = std::fs::read_to_string(dir.join("url")).unwrap_or_default();
            if !got.is_empty() {
                break;
            }
            std::thread::sleep(Duration::from_millis(50));
        }
        let pid = std::fs::read_to_string(dir.join("pid")).unwrap_or_default();
        let _ = std::fs::remove_dir_all(&dir);
        assert_eq!(got.trim(), url);
        // The id of the login's own process, which the stop needs.
        assert!(pid.trim().parse::<u32>().is_ok_and(|p| p > 1), "{pid:?}");
    }

    // ---- the stop, run by a real shell ----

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

        /// Runs `cmd` in sh with these stubs first on PATH, with `home` as HOME.
        fn run(&self, cmd: &str, home: &std::path::Path) -> std::process::Output {
            std::process::Command::new("sh")
                .arg("-c")
                .arg(cmd)
                .env("PATH", self.path())
                .env("HOME", home)
                .output()
                .unwrap()
        }

        /// A `kill` that records what it was asked in `log`, and kills nothing; and the stop
        /// for `dir` that calls it by its path, ahead of the shell's own.
        fn recording_kill(&self, log: &std::path::Path, dir: &LoginDir) -> String {
            self.write(
                "kill",
                &format!("#!/bin/sh\necho \"$*\" >> '{}'\n", log.display()),
            );
            stop_command(dir).replace(
                "kill -s",
                &format!("'{}' -s", self.0.path().join("kill").display()),
            )
        }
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

    /// Reads a file once something wrote it, waiting briefly.
    #[cfg(unix)]
    fn read_soon(p: &std::path::Path) -> String {
        for _ in 0..100 {
            let s = std::fs::read_to_string(p).unwrap_or_default();
            if !s.trim().is_empty() {
                return s.trim().to_string();
            }
            std::thread::sleep(Duration::from_millis(50));
        }
        panic!("{} was never written", p.display());
    }

    /// A real dir of the login's shape in /tmp, which the test removes when it is done.
    #[cfg(unix)]
    fn login_dir() -> tempfile::TempDir {
        tempfile::Builder::new()
            .prefix("instaade-agent.")
            .rand_bytes(DIR_RANDOM)
            .tempdir_in("/tmp")
            .unwrap()
    }

    /// The stop after a time-out or a failed sign-in ends the login this flow started, and
    /// nothing else: not a login of the same agent the user runs on the sandbox, nor the shell
    /// that runs the stop. Stubs stand in for util-linux's `setsid` and `script` (the login
    /// runs in a session of its own under `script`, which waits for it), and for the agent.
    #[cfg(unix)]
    #[test]
    fn the_stop_ends_only_the_login_it_started() {
        for agent in [Agent::Claude, Agent::Codex] {
            let home = tempfile::tempdir().unwrap();
            let stubs = Stubs::new();
            stubs.write(
                "setsid",
                "#!/bin/sh\n[ \"$1\" = \"-f\" ] && shift\nperl -MPOSIX -e 'POSIX::setsid() or die; exec @ARGV' -- \"$@\" &\n",
            );
            stubs.write(
                "script",
                "#!/bin/sh\nexec perl -MPOSIX -e 'my $p = fork; if (!$p) { POSIX::setsid(); exec \"sh\", \"-c\", $ARGV[0] or die } waitpid($p, 0)' -- \"$2\"\n",
            );
            // An agent that waits, as its login does for the user, and says which process it is.
            let name = agent.login().split(' ').next().unwrap();
            stubs.write(
                name,
                "#!/bin/sh\n[ -n \"$INSTAADE_LOGIN_DIR\" ] && echo $$ > \"$HOME/flow-login\"\nwhile :; do sleep 0.1; done\n",
            );
            // The user's own login of the same agent, started by hand.
            let mut theirs = std::process::Command::new(stubs.0.path().join(name))
                .args(agent.login().split(' ').skip(1))
                .env("HOME", home.path())
                .env_remove("INSTAADE_LOGIN_DIR")
                .spawn()
                .unwrap();
            let out = stubs.run(&start_command(agent), home.path());
            assert!(out.status.success());
            let stdout = String::from_utf8(out.stdout).unwrap();
            let login = LoginDir::parse(stdout.lines().last().unwrap()).unwrap();
            let group = read_soon(&std::path::Path::new(login.as_str()).join("pid"));
            let process = read_soon(&home.path().join("flow-login"));
            assert_eq!(group, process, "the pid file names the login itself");
            assert!(runs(&group));
            let out = stubs.run(
                &format!("{}; echo stopped", stop_command(&login)),
                home.path(),
            );
            assert_eq!(String::from_utf8_lossy(&out.stdout), "stopped\n");
            let mut gone = false;
            for _ in 0..50 {
                gone = !runs(&group);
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
            assert!(gone, "{name}: the login InstaADE started still runs");
            assert!(user_runs, "{name}: the user's own login was stopped");
            assert!(
                !std::path::Path::new(login.as_str()).exists(),
                "{name}: the temp dir is gone"
            );
        }
    }

    #[cfg(unix)]
    #[test]
    fn the_stop_signals_only_a_plain_process_group() {
        let home = tempfile::tempdir().unwrap();
        let stubs = Stubs::new();
        let log = home.path().join("kill");
        let asked = |pid: &str| {
            let dir = login_dir();
            std::fs::write(dir.path().join("pid"), pid).unwrap();
            let login = LoginDir::parse(&dir.path().display().to_string()).unwrap();
            let _ = std::fs::remove_file(&log);
            stubs.run(&stubs.recording_kill(&log, &login), home.path());
            assert!(!dir.path().exists());
            std::fs::read_to_string(&log).unwrap_or_default()
        };
        assert_eq!(asked("4242\n"), "-s TERM -- -4242\n");
        for pid in ["", "abc", "12 34", "0", "1", "-5"] {
            assert_eq!(asked(pid), "", "{pid:?}");
        }
    }

    /// The name is right but what is there is a link to somewhere else: the stop reads no `pid`
    /// there, kills nothing and removes nothing. A `pid` that is a link counts for nothing
    /// either.
    #[cfg(unix)]
    #[test]
    fn the_stop_leaves_a_link_and_what_it_points_to() {
        let home = tempfile::tempdir().unwrap();
        let stubs = Stubs::new();
        let log = home.path().join("kill");
        let elsewhere = tempfile::tempdir().unwrap();
        std::fs::write(elsewhere.path().join("pid"), "4242").unwrap();
        std::fs::write(elsewhere.path().join("keep"), "data").unwrap();
        // A link of the login's name, in place of its dir.
        let slot = login_dir();
        let link = slot.path().to_path_buf();
        std::fs::remove_dir(&link).unwrap();
        std::os::unix::fs::symlink(elsewhere.path(), &link).unwrap();
        let login = LoginDir::parse(&link.display().to_string()).unwrap();
        stubs.run(&stubs.recording_kill(&log, &login), home.path());
        assert!(elsewhere.path().join("keep").exists());
        assert!(std::fs::symlink_metadata(&link).is_ok(), "the link stays");
        assert!(!log.exists(), "nothing was killed");
        std::fs::remove_file(&link).unwrap();

        // A real dir whose pid is a link to another one.
        let real = login_dir();
        std::os::unix::fs::symlink(elsewhere.path().join("pid"), real.path().join("pid")).unwrap();
        let login = LoginDir::parse(&real.path().display().to_string()).unwrap();
        stubs.run(&stubs.recording_kill(&log, &login), home.path());
        assert!(!log.exists(), "nothing was killed");
        assert!(!real.path().exists());
        assert!(elsewhere.path().join("pid").exists());
    }

    #[test]
    fn agent_serializes_lowercase() {
        assert_eq!(serde_json::to_string(&Agent::Claude).unwrap(), "\"claude\"");
        assert_eq!(serde_json::to_string(&Agent::Codex).unwrap(), "\"codex\"");
    }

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

    #[derive(Default)]
    struct FakeSpawner {
        ports: Mutex<Vec<u16>>,
        args: Mutex<Vec<String>>,
        dropped: Arc<AtomicUsize>,
        dies: bool,
        fails: bool,
        log: Log,
    }

    type Log = Arc<Mutex<Vec<String>>>;

    struct Guard {
        dropped: Arc<AtomicUsize>,
        dies: bool,
    }
    impl Forward for Guard {
        fn exited(&mut self) -> Option<i32> {
            self.dies.then_some(255)
        }
    }
    impl Drop for Guard {
        fn drop(&mut self) {
            self.dropped.fetch_add(1, Ordering::SeqCst);
        }
    }

    impl ForwardSpawner for FakeSpawner {
        fn spawn(&self, port: u16, args: &[String]) -> std::io::Result<Box<dyn Forward>> {
            self.log.lock().unwrap().push("SPAWN".into());
            if self.fails {
                return Err(std::io::Error::other("no ssh"));
            }
            self.ports.lock().unwrap().push(port);
            *self.args.lock().unwrap() = args.to_vec();
            Ok(Box::new(Guard {
                dropped: self.dropped.clone(),
                dies: self.dies,
            }))
        }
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

    fn exec_out(stdout: &str, code: i32) -> ResponseTemplate {
        ResponseTemplate::new(200).set_body_json(serde_json::json!(
            {"stdout": stdout, "stderr": "", "exitCode": code, "timedOut": false}))
    }

    async fn mount_common(server: &MockServer) {
        Mock::given(method("GET"))
            .and(path("/v1/machines/m1"))
            .respond_with(ResponseTemplate::new(200).set_body_json(running_machine()))
            .mount(server)
            .await;
        // Only the ordinary token's body: the login's forward never asks for a background one.
        Mock::given(method("POST"))
            .and(path("/v1/machines/m1/ssh-tokens"))
            .and(body_json(
                serde_json::json!({"name": "Instabox", "ttlSeconds": 2592000}),
            ))
            .respond_with(ResponseTemplate::new(201).set_body_json(serde_json::json!(
                {"id":"i","name":"n","host":"ssh.example.test","port":2222,"token":"ibssh_x",
                "command":"ssh","expiresAt":"2099-01-01T00:00:00Z"})))
            .mount(server)
            .await;
    }

    /// Answers each exec by its command: start, `cat url`, status, the Claude Code mark (exit
    /// `onboarding`), or cleanup.
    fn exec_responder(
        url: &'static str,
        url_after: usize,
        status_fail: usize,
        onboarding: i32,
        cmds: Arc<Mutex<Vec<String>>>,
    ) -> impl Fn(&Request) -> ResponseTemplate + Send + Sync + 'static {
        let cats = AtomicUsize::new(0);
        let statuses = AtomicUsize::new(0);
        move |req: &Request| {
            let body: serde_json::Value = serde_json::from_slice(&req.body).unwrap();
            let cmd = body["cmd"].as_str().unwrap().to_string();
            cmds.lock().unwrap().push(cmd.clone());
            if cmd == ONBOARDING_COMMAND {
                ResponseTemplate::new(200).set_body_json(serde_json::json!({
                    "stdout": "", "stderr": "/home/u/.claude.json is not a JSON object",
                    "exitCode": onboarding, "timedOut": false}))
            } else if cmd.starts_with("d=$(mktemp") {
                exec_out(&format!("noise\n{DIR}\n"), 0)
            } else if cmd.starts_with(&format!("cat '{DIR}/url'")) {
                let n = cats.fetch_add(1, Ordering::SeqCst) + 1;
                exec_out(if n >= url_after { url } else { "" }, 0)
            } else if cmd == "claude auth status >/dev/null 2>&1" {
                let n = statuses.fetch_add(1, Ordering::SeqCst);
                exec_out("", if n < status_fail { 1 } else { 0 })
            } else {
                exec_out("", 0)
            }
        }
    }

    /// The log as short tags, in order.
    fn tags(log: &Log) -> Vec<String> {
        log.lock()
            .unwrap()
            .iter()
            .map(|c| {
                if c == ONBOARDING_COMMAND {
                    "onboarding"
                } else if c.starts_with("d=$(mktemp") {
                    "start"
                } else if c.starts_with("cat ") {
                    "cat"
                } else if c.contains("auth status") {
                    "status"
                } else if c.starts_with("d='") {
                    "cleanup"
                } else {
                    c.as_str()
                }
                .to_string()
            })
            .collect()
    }

    struct Setup {
        agent: Agent,
        url: &'static str,
        url_after: usize,
        status_fail: usize,
        open_fails: bool,
        /// The exit code of the Claude Code mark.
        onboarding: i32,
    }

    impl Default for Setup {
        fn default() -> Self {
            Setup {
                agent: Agent::Claude,
                url: CLAUDE_URL,
                url_after: 1,
                status_fail: 0,
                open_fails: false,
                onboarding: 0,
            }
        }
    }

    /// Runs the flow against a mock sandbox. Events (execs, SPAWN, OPEN) land in `log`.
    async fn flow(setup: Setup, spawner: &FakeSpawner, log: &Log) -> Result<()> {
        flow_gated(setup, spawner, log, &crate::gate::Open).await
    }

    async fn flow_gated(
        setup: Setup,
        spawner: &FakeSpawner,
        log: &Log,
        gate: &dyn Gate,
    ) -> Result<()> {
        let server = MockServer::start().await;
        mount_common(&server).await;
        Mock::given(method("POST"))
            .and(path("/v1/machines/m1/exec"))
            .respond_with(exec_responder(
                setup.url,
                setup.url_after,
                setup.status_fail,
                setup.onboarding,
                log.clone(),
            ))
            .mount(&server)
            .await;
        sign_in_with(
            &client(&server),
            &MemorySshStore::default(),
            "m1",
            setup.agent,
            |u| {
                log.lock().unwrap().push(format!("OPEN {u}"));
                if setup.open_fails {
                    bail!("no browser");
                }
                Ok(())
            },
            gate,
            spawner,
            TIMING,
        )
        .await
    }

    fn fake(log: &Log) -> FakeSpawner {
        FakeSpawner {
            log: log.clone(),
            ..Default::default()
        }
    }

    struct ClosedGate;
    impl Gate for ClosedGate {
        fn run(&self, _: &mut dyn FnMut()) -> bool {
            false
        }
    }

    #[tokio::test]
    async fn a_closed_gate_opens_no_browser_and_forwards_no_port() {
        let log = Log::default();
        let spawner = fake(&log);
        let err = flow_gated(Setup::default(), &spawner, &log, &ClosedGate)
            .await
            .unwrap_err();
        assert!(err.to_string().contains("account changed"), "{err}");
        assert_eq!(opens(&tags(&log)), 0, "no browser");
        assert!(spawner.ports.lock().unwrap().is_empty(), "no forward");
    }

    fn opens(t: &[String]) -> usize {
        t.iter().filter(|x| x.starts_with("OPEN ")).count()
    }

    fn count(t: &[String], tag: &str) -> usize {
        t.iter().filter(|x| *x == tag).count()
    }

    #[tokio::test]
    async fn signs_in_through_a_forwarded_callback_port() {
        let log = Log::default();
        let spawner = fake(&log);
        flow(
            Setup {
                url_after: 2,
                status_fail: 1,
                ..Default::default()
            },
            &spawner,
            &log,
        )
        .await
        .unwrap();
        assert_eq!(*spawner.ports.lock().unwrap(), [43327]);
        assert!(
            spawner
                .args
                .lock()
                .unwrap()
                .contains(&"43327:127.0.0.1:43327".to_string())
        );
        assert_eq!(spawner.dropped.load(Ordering::SeqCst), 1);
        // Forward first, then open the browser, and only then ask for the status. Signed in,
        // the first-run setup is marked done after the login is stopped.
        assert_eq!(
            tags(&log),
            [
                "start".to_string(),
                "cat".into(),
                "cat".into(),
                "SPAWN".into(),
                format!("OPEN {CLAUDE_URL}"),
                "status".into(),
                "status".into(),
                "cleanup".into(),
                "onboarding".into(),
            ]
        );
        let log = log.lock().unwrap();
        // The stop, then the mark of Claude Code's first-run setup.
        assert_eq!(log[log.len() - 2], stop_command(&dir()));
        assert_eq!(log[log.len() - 1], ONBOARDING_COMMAND);
    }

    #[tokio::test]
    async fn a_failed_mark_of_the_first_run_setup_does_not_fail_the_sign_in() {
        let log = Log::default();
        let spawner = fake(&log);
        flow(
            Setup {
                onboarding: 1,
                ..Default::default()
            },
            &spawner,
            &log,
        )
        .await
        .unwrap();
        assert_eq!(tags(&log).last().unwrap(), "onboarding");
    }

    #[tokio::test]
    async fn codex_signs_in_without_the_claude_code_mark() {
        let log = Log::default();
        let spawner = fake(&log);
        flow(
            Setup {
                agent: Agent::Codex,
                ..Default::default()
            },
            &spawner,
            &log,
        )
        .await
        .unwrap();
        let t = tags(&log);
        assert_eq!(count(&t, "onboarding"), 0, "{t:?}");
        assert_eq!(t.last().unwrap(), "cleanup");
    }

    #[tokio::test]
    async fn the_mark_on_open_runs_only_when_claude_code_is_signed_in() {
        let server = MockServer::start().await;
        let cmds = Arc::new(Mutex::new(Vec::new()));
        let sent = cmds.clone();
        let answers = Mutex::new(vec![(1, "boom"), (CLAUDE_SIGNED_OUT, ""), (0, "")]);
        Mock::given(method("POST"))
            .and(path("/v1/machines/m1/exec"))
            .respond_with(move |req: &Request| {
                let body: serde_json::Value = serde_json::from_slice(&req.body).unwrap();
                sent.lock()
                    .unwrap()
                    .push(body["cmd"].as_str().unwrap().to_string());
                let (code, stderr) = answers.lock().unwrap().pop().unwrap();
                ResponseTemplate::new(200).set_body_json(serde_json::json!(
                    {"stdout": "", "stderr": stderr, "exitCode": code, "timedOut": false}))
            })
            .mount(&server)
            .await;
        let c = client(&server);
        assert!(finish_onboarding_if_signed_in(&c, "m1").await.unwrap());
        assert!(!finish_onboarding_if_signed_in(&c, "m1").await.unwrap());
        let err = finish_onboarding_if_signed_in(&c, "m1").await.unwrap_err();
        assert_eq!(err.to_string(), "exit 1: boom");
        let cmds = cmds.lock().unwrap();
        assert_eq!(cmds.len(), 3, "one exec each");
        assert!(cmds.iter().all(|c| *c == onboarding_if_signed_in_command()));
        assert!(cmds[0].starts_with("claude auth status >/dev/null 2>&1 || exit 10\n"));
        assert!(cmds[0].ends_with(ONBOARDING_COMMAND));
    }

    /// Runs `cmd` with `sh` as a user whose home is `home`, with only `tools` on PATH (found on
    /// this computer; None when one is missing) and a `claude` that exits `claude`.
    #[cfg(unix)]
    fn run_as_sandbox(
        cmd: &str,
        home: &std::path::Path,
        tools: &[&str],
        claude: i32,
    ) -> Option<std::process::Output> {
        Some(sandbox_command(cmd, home, tools, claude)?.output().unwrap())
    }

    /// The command `run_as_sandbox` runs, not started.
    #[cfg(unix)]
    fn sandbox_command(
        cmd: &str,
        home: &std::path::Path,
        tools: &[&str],
        claude: i32,
    ) -> Option<std::process::Command> {
        use std::os::unix::fs::PermissionsExt;
        let bin = home.join(".bin");
        std::fs::create_dir_all(&bin).unwrap();
        for tool in tools {
            let found = which::which(tool).ok()?;
            let real = std::fs::canonicalize(found).unwrap();
            let _ = std::fs::remove_file(bin.join(tool));
            std::os::unix::fs::symlink(real, bin.join(tool)).unwrap();
        }
        let stub = bin.join("claude");
        std::fs::write(&stub, format!("#!/bin/sh\nexit {claude}\n")).unwrap();
        std::fs::set_permissions(&stub, std::fs::Permissions::from_mode(0o755)).unwrap();
        let mut command = std::process::Command::new("/bin/sh");
        command
            .arg("-c")
            .arg(cmd)
            .env("PATH", &bin)
            .env("HOME", home)
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::piped());
        Some(command)
    }

    /// What the racing writer of `with_racing_writer` does to the home.
    #[cfg(unix)]
    #[derive(Clone, Copy)]
    enum Race {
        /// Adds one to `numStartups` in `~/.claude.json`.
        Bump,
        /// Puts a link to `other.json` in place of `~/.claude.json`.
        Relink,
        /// Makes `real.json`, the end of a dangling `~/.claude.json`.
        Create,
    }

    /// Puts `tool` on the sandbox's PATH in `home` (`sandbox_command`) as a wrapper that loads a
    /// hook before the script: a writer that changes the home while the merge runs, without
    /// taking Claude Code's lock. It does `race` as the merge makes its first `races` new files,
    /// which is after the merge followed the links and read the file, and before it renames.
    #[cfg(unix)]
    fn with_racing_writer(
        home: &std::path::Path,
        tool: &str,
        races: u32,
        race: Race,
    ) -> Option<()> {
        use std::os::unix::fs::PermissionsExt;
        let real = std::fs::canonicalize(which::which(tool).ok()?).unwrap();
        let hooks = home.join(".hooks");
        std::fs::create_dir_all(&hooks).unwrap();
        let wrapper = if tool == "python3" {
            let action = match race {
                Race::Bump => {
                    "config = json.load(open(target))\n    \
                     config[\"numStartups\"] = config.get(\"numStartups\", 0) + 1\n    \
                     open(target, \"w\").write(json.dumps(config))"
                }
                Race::Relink => "os.remove(target)\n    os.symlink(\"other.json\", target)",
                Race::Create => {
                    "open(os.path.join(home, \"real.json\"), \"w\").write('{\"created\": 1}')"
                }
            };
            std::fs::write(
                hooks.join("sitecustomize.py"),
                format!(
                    r#"import json, os
_open = os.open
_races = [0]
def race():
    home = os.environ["HOME"]
    target = os.path.join(home, ".claude.json")
    {action}
def open_(path, flags, *args, **kwargs):
    if flags & os.O_EXCL and _races[0] < {races}:
        _races[0] += 1
        race()
    return _open(path, flags, *args, **kwargs)
os.open = open_
"#
                ),
            )
            .unwrap();
            format!(
                "#!/bin/sh\nPYTHONPATH={} exec {} \"$@\"\n",
                hooks.display(),
                real.display()
            )
        } else {
            let action = match race {
                Race::Bump => {
                    "const config = JSON.parse(fs.readFileSync(target, \"utf8\"));\n  \
                     config.numStartups = (config.numStartups || 0) + 1;\n  \
                     fs.writeFileSync(target, JSON.stringify(config));"
                }
                Race::Relink => "fs.unlinkSync(target);\n  fs.symlinkSync(\"other.json\", target);",
                Race::Create => {
                    "fs.writeFileSync(path.join(home, \"real.json\"), '{\"created\": 1}');"
                }
            };
            std::fs::write(
                hooks.join("race.js"),
                format!(
                    r#"const fs = require("fs");
const path = require("path");
const openSync = fs.openSync;
let races = 0;
const race = () => {{
  const home = process.env.HOME;
  const target = path.join(home, ".claude.json");
  {action}
}};
fs.openSync = (file, flags, ...rest) => {{
  if (flags === "wx" && races < {races}) {{
    races += 1;
    race();
  }}
  return openSync(file, flags, ...rest);
}};
"#
                ),
            )
            .unwrap();
            format!(
                "#!/bin/sh\nexec {} --require {} \"$@\"\n",
                real.display(),
                hooks.join("race.js").display()
            )
        };
        let bin = home.join(".bin");
        std::fs::create_dir_all(&bin).unwrap();
        let _ = std::fs::remove_file(bin.join(tool));
        std::fs::write(bin.join(tool), wrapper).unwrap();
        std::fs::set_permissions(bin.join(tool), std::fs::Permissions::from_mode(0o755)).unwrap();
        Some(())
    }

    #[cfg(unix)]
    #[test]
    fn windows_marks_the_first_run_done_once_whatever_the_flag_was() {
        let done = serde_json::json!({"hasCompletedOnboarding": true});
        let kept = serde_json::json!({"a": {"b": 1}, "hasCompletedOnboarding": true});
        let elsewhere = r#"{"p": {"hasCompletedOnboarding": true}, "t": "\"hasCompletedOnboarding\": true", "n": [1e-7, {}]}"#;
        let mut nested: serde_json::Value = serde_json::from_str(elsewhere).unwrap();
        nested["hasCompletedOnboarding"] = true.into();
        for (before, after) in [
            (None, &done),
            (Some("{}"), &done),
            (Some(r#"{"a": {"b": 1}}"#), &kept),
            (
                Some(r#"{"a": {"b": 1}, "hasCompletedOnboarding":false}"#),
                &kept,
            ),
            (
                Some(r#"{"hasCompletedOnboarding": true, "a": {"b": 1}}"#),
                &kept,
            ),
            (Some(elsewhere), &nested),
        ] {
            let home = tempfile::tempdir().unwrap();
            let file = home.path().join(".claude.json");
            if let Some(before) = before {
                std::fs::write(&file, before).unwrap();
            }
            let out = mark_on_windows(home.path());
            assert!(out.status.success(), "{out:?}");
            assert_eq!(&read_json(&file), after);
            assert!(temp_files(home.path()).is_empty());
            let once = std::fs::read(&file).unwrap();
            assert!(mark_on_windows(home.path()).status.success());
            assert_eq!(std::fs::read(&file).unwrap(), once);
            // A link stays, and the file it leads to changes.
            let real = home.path().join("dir/real.json");
            std::fs::create_dir(real.parent().unwrap()).unwrap();
            std::fs::write(&real, before.unwrap_or("{}")).unwrap();
            std::fs::remove_file(&file).unwrap();
            std::os::unix::fs::symlink("dir/link.json", &file).unwrap();
            std::os::unix::fs::symlink(&real, home.path().join("dir/link.json")).unwrap();
            assert!(mark_on_windows(home.path()).status.success());
            assert!(std::fs::symlink_metadata(&file).unwrap().is_symlink());
            assert_eq!(&read_json(&real), after);
        }
    }

    #[cfg(unix)]
    #[test]
    fn windows_leaves_a_file_that_is_no_json_object() {
        for before in [
            "",
            "[]",
            r#"{"a": 1"#,
            r#"{"a": 1,}"#,
            r#"{"a": 01}"#,
            r#"{"a" 1}"#,
            r#"{"hasCompletedOnboarding": false, "a": }"#,
            r#"{"a": 1} x"#,
        ] {
            let home = tempfile::tempdir().unwrap();
            let file = home.path().join(".claude.json");
            std::fs::write(&file, before).unwrap();
            assert!(!mark_on_windows(home.path()).status.success(), "{before}");
            assert_eq!(std::fs::read_to_string(&file).unwrap(), before);
            assert!(temp_files(home.path()).is_empty());
        }
    }

    #[cfg(unix)]
    fn mark_on_windows(home: &std::path::Path) -> std::process::Output {
        std::process::Command::new("sh")
            .args(["-c", ONBOARDING_COMMAND])
            .env("HOME", home)
            .env("MSYSTEM", "UCRT64")
            .output()
            .unwrap()
    }

    #[cfg(unix)]
    #[test]
    fn windows_leaves_the_file_to_who_holds_its_lock_unless_it_is_stale() {
        let home = tempfile::tempdir().unwrap();
        let file = home.path().join(".claude.json");
        let lock = home.path().join(".claude.json.lock");
        std::fs::write(&file, r#"{"a": 1}"#).unwrap();
        std::fs::create_dir(&lock).unwrap();
        assert!(!mark_on_windows(home.path()).status.success());
        assert_eq!(read_json(&file), serde_json::json!({"a": 1}));
        assert!(lock.exists());
        let old = std::time::SystemTime::now() - Duration::from_secs(60);
        let dir = std::fs::File::open(&lock).unwrap();
        dir.set_modified(old).unwrap();
        assert!(mark_on_windows(home.path()).status.success());
        assert!(!lock.exists());
    }

    /// The names in `dir` that start with `.claude.json.`: temp files left behind.
    #[cfg(unix)]
    fn temp_files(dir: &std::path::Path) -> Vec<String> {
        std::fs::read_dir(dir)
            .unwrap()
            .map(|e| e.unwrap().file_name().into_string().unwrap())
            .filter(|n| n.starts_with(".claude.json."))
            .collect()
    }

    /// A writer that takes no lock changes the file after the merge read it: the merge reads
    /// and merges again, so the writer's change stays. One that keeps changing it leaves the
    /// file as the writer left it. A link that appears in place of the file meanwhile is
    /// followed, and stays a link, and so is a link's end that appears meanwhile.
    #[cfg(unix)]
    #[test]
    fn the_mark_keeps_a_change_made_while_it_merged_on_both_paths() {
        for tool in ["python3", "node"] {
            let home = tempfile::tempdir().unwrap();
            let file = home.path().join(".claude.json");
            std::fs::write(&file, r#"{"theme": "dark"}"#).unwrap();
            if with_racing_writer(home.path(), tool, 1, Race::Bump).is_none() {
                eprintln!("{tool} not found: skipped");
                continue;
            }
            // The wrapper is on PATH already: no tool to link.
            let out = run_as_sandbox(ONBOARDING_COMMAND, home.path(), &[], 0).unwrap();
            assert!(out.status.success(), "{tool}: {out:?}");
            assert_eq!(
                read_json(&file),
                serde_json::json!({"theme": "dark", "numStartups": 1,
                    "hasCompletedOnboarding": true}),
                "{tool}"
            );
            assert!(!home.path().join(".claude.json.lock").exists(), "{tool}");

            let home = tempfile::tempdir().unwrap();
            let file = home.path().join(".claude.json");
            std::fs::write(&file, r#"{"theme": "dark"}"#).unwrap();
            with_racing_writer(home.path(), tool, u32::MAX, Race::Bump).unwrap();
            let out = run_as_sandbox(ONBOARDING_COMMAND, home.path(), &[], 0).unwrap();
            assert_left(&out, "kept changing while it was merged", tool);
            assert_eq!(
                read_json(&file),
                serde_json::json!({"theme": "dark", "numStartups": 3}),
                "{tool}: the writer's last change"
            );
            assert!(temp_files(home.path()).is_empty(), "{tool}");

            let home = tempfile::tempdir().unwrap();
            let file = home.path().join(".claude.json");
            std::fs::write(&file, r#"{"theme": "dark"}"#).unwrap();
            std::fs::write(home.path().join("other.json"), r#"{"other": 1}"#).unwrap();
            with_racing_writer(home.path(), tool, 1, Race::Relink).unwrap();
            let out = run_as_sandbox(ONBOARDING_COMMAND, home.path(), &[], 0).unwrap();
            assert!(out.status.success(), "{tool}: {out:?}");
            assert_eq!(
                std::fs::read_link(&file).ok(),
                Some(std::path::PathBuf::from("other.json")),
                "{tool}: the link that appeared is still a link"
            );
            assert_eq!(
                read_json(&home.path().join("other.json")),
                serde_json::json!({"other": 1, "hasCompletedOnboarding": true}),
                "{tool}"
            );
            assert!(temp_files(home.path()).is_empty(), "{tool}");

            let home = tempfile::tempdir().unwrap();
            let file = home.path().join(".claude.json");
            std::os::unix::fs::symlink("real.json", &file).unwrap();
            with_racing_writer(home.path(), tool, 1, Race::Create).unwrap();
            let out = run_as_sandbox(ONBOARDING_COMMAND, home.path(), &[], 0).unwrap();
            assert!(out.status.success(), "{tool}: {out:?}");
            assert!(
                std::fs::symlink_metadata(&file).unwrap().is_symlink(),
                "{tool}"
            );
            assert_eq!(
                read_json(&home.path().join("real.json")),
                serde_json::json!({"created": 1, "hasCompletedOnboarding": true}),
                "{tool}"
            );
        }
    }

    /// A chain of `n` links in `home`: `~/.claude.json`, then `l1` and on, the last one to
    /// `target.json`, which does not exist. The links and their targets, in order.
    #[cfg(unix)]
    fn chain(
        home: &std::path::Path,
        n: usize,
        absolute: bool,
    ) -> Vec<(std::path::PathBuf, std::path::PathBuf)> {
        let names: Vec<String> = std::iter::once(".claude.json".to_string())
            .chain((1..n).map(|i| format!("l{i}")))
            .chain(std::iter::once("target.json".to_string()))
            .collect();
        names
            .windows(2)
            .map(|pair| {
                let target = if absolute {
                    home.join(&pair[1])
                } else {
                    pair[1].clone().into()
                };
                std::os::unix::fs::symlink(&target, home.join(&pair[0])).unwrap();
                (home.join(&pair[0]), target)
            })
            .collect()
    }

    /// Up to 40 links, Linux's limit, lead to the file, which is written. More, absolute or
    /// relative, change nothing: every link stays and no file appears.
    #[cfg(unix)]
    #[test]
    fn the_mark_follows_at_most_40_links_on_both_paths() {
        for tool in ["python3", "node"] {
            if which::which(tool).is_err() {
                eprintln!("{tool} not found: skipped");
                continue;
            }
            for (n, absolute) in [
                (39, false),
                (40, false),
                (40, true),
                (41, false),
                (41, true),
                (45, false),
            ] {
                let home = tempfile::tempdir().unwrap();
                let links = chain(home.path(), n, absolute);
                let out = run_as_sandbox(ONBOARDING_COMMAND, home.path(), &[tool], 0).unwrap();
                let case = format!("{tool} {n} links, absolute {absolute}");
                if n <= 40 {
                    assert!(out.status.success(), "{case}: {out:?}");
                    assert_eq!(
                        read_json(&home.path().join("target.json")),
                        serde_json::json!({"hasCompletedOnboarding": true}),
                        "{case}"
                    );
                } else {
                    assert_left(&out, "a chain of more than 40 links", &case);
                    assert!(!home.path().join("target.json").exists(), "{case}");
                }
                for (link, target) in &links {
                    assert_eq!(
                        std::fs::read_link(link).ok().as_ref(),
                        Some(target),
                        "{case}: {} is still the same link",
                        link.display()
                    );
                }
                assert!(temp_files(home.path()).is_empty(), "{case}");
            }
        }
    }

    /// A FIFO, a directory reached through two links, and a link to a name that is not a
    /// file's (ending in `/`, `.` or `..`): nothing changes, and nothing waits on the FIFO.
    #[cfg(unix)]
    #[test]
    fn the_mark_leaves_what_is_not_a_regular_file_as_it_is_on_both_paths() {
        use std::os::unix::fs::symlink;
        use std::time::{Duration, Instant};
        for tool in ["python3", "node"] {
            if which::which(tool).is_err() {
                eprintln!("{tool} not found: skipped");
                continue;
            }
            for case in [
                "fifo",
                "link to fifo",
                "link to link to dir",
                "sub/",
                "nothere/",
                ".",
                "..",
            ] {
                let home = tempfile::tempdir().unwrap();
                let h = home.path();
                let file = h.join(".claude.json");
                let fifo = |at: &std::path::Path| {
                    let made = std::process::Command::new("mkfifo")
                        .arg(at)
                        .status()
                        .unwrap();
                    assert!(made.success());
                };
                let why = match case {
                    "fifo" => {
                        fifo(&file);
                        "not a regular file"
                    }
                    "link to fifo" => {
                        fifo(&h.join("pipe"));
                        symlink("pipe", &file).unwrap();
                        "not a regular file"
                    }
                    "link to link to dir" => {
                        std::fs::create_dir(h.join("adir")).unwrap();
                        symlink("adir", h.join("b")).unwrap();
                        symlink("b", &file).unwrap();
                        "not a regular file"
                    }
                    _ => {
                        std::fs::create_dir(h.join("sub")).unwrap();
                        symlink(case, &file).unwrap();
                        "not a file name"
                    }
                };
                let mut command = sandbox_command(ONBOARDING_COMMAND, h, &[tool], 0).unwrap();
                // Its own process group, so a merge stuck on the FIFO goes with `sh`.
                std::os::unix::process::CommandExt::process_group(&mut command, 0);
                let mut child = command.spawn().unwrap();
                let start = Instant::now();
                while child.try_wait().unwrap().is_none()
                    && start.elapsed() < Duration::from_secs(20)
                {
                    std::thread::sleep(Duration::from_millis(50));
                }
                let case = format!("{tool} {case}");
                if child.try_wait().unwrap().is_none() {
                    let group = format!("-{}", child.id());
                    let _ = std::process::Command::new("kill")
                        .args(["-9", &group])
                        .status();
                    panic!("{case}: still running after 20 s");
                }
                let out = child.wait_with_output().unwrap();
                assert_left(&out, why, &case);
                let mut names: Vec<_> = std::fs::read_dir(h)
                    .unwrap()
                    .map(|e| e.unwrap().file_name().into_string().unwrap())
                    .filter(|n| n != ".bin")
                    .collect();
                names.sort();
                assert!(
                    names.iter().all(|n| [".claude.json", "pipe", "adir", "b", "sub"].contains(&n.as_str())),
                    "{case}: {names:?}"
                );
                assert_eq!(
                    std::fs::read_dir(h.join("sub")).map_or(0, |d| d.count()),
                    0,
                    "{case}"
                );
            }
        }
    }

    /// Anything but a directory at `~/.claude.json.lock` is not Claude Code's lock: nothing
    /// changes, and it stays as it is.
    #[cfg(unix)]
    #[test]
    fn the_mark_leaves_a_lock_that_is_not_a_directory_as_it_is_on_both_paths() {
        use std::os::unix::fs::symlink;
        for tool in ["python3", "node"] {
            if which::which(tool).is_err() {
                eprintln!("{tool} not found: skipped");
                continue;
            }
            for case in ["link to a directory", "dangling link", "file"] {
                let home = tempfile::tempdir().unwrap();
                let h = home.path();
                let lock = h.join(".claude.json.lock");
                std::fs::write(h.join(".claude.json"), "{}").unwrap();
                match case {
                    "link to a directory" => {
                        std::fs::create_dir(h.join("adir")).unwrap();
                        symlink("adir", &lock).unwrap();
                    }
                    "dangling link" => symlink("nowhere", &lock).unwrap(),
                    _ => std::fs::write(&lock, "").unwrap(),
                }
                let out = run_as_sandbox(ONBOARDING_COMMAND, h, &[tool], 0).unwrap();
                let case = format!("{tool} {case}");
                assert_left(&out, "not a lock directory", &case);
                assert_eq!(
                    std::fs::read_to_string(h.join(".claude.json")).unwrap(),
                    "{}",
                    "{case}"
                );
                assert!(std::fs::symlink_metadata(&lock).is_ok(), "{case}");
                assert!(!h.join("nowhere").exists(), "{case}");
            }
        }
    }

    /// Claude Code's own lock: the merge waits while Claude Code holds it, then merges into
    /// what Claude Code wrote. It removes a stale lock, as Claude Code does, and gives up on one
    /// held too long, leaving the file and the lock as they are.
    #[cfg(unix)]
    #[test]
    fn the_mark_holds_claude_codes_lock_on_both_paths() {
        use std::time::{Duration, SystemTime};
        for tool in ["python3", "node"] {
            let home = tempfile::tempdir().unwrap();
            let file = home.path().join(".claude.json");
            let lock = home.path().join(".claude.json.lock");
            std::fs::write(&file, r#"{"theme": "dark"}"#).unwrap();
            std::fs::create_dir(&lock).unwrap();
            let Some(mut command) = sandbox_command(ONBOARDING_COMMAND, home.path(), &[tool], 0)
            else {
                eprintln!("{tool} not found: skipped");
                continue;
            };
            let mut child = command.spawn().unwrap();
            std::thread::sleep(Duration::from_millis(600));
            assert!(child.try_wait().unwrap().is_none(), "{tool}: it waits");
            assert_eq!(read_json(&file), serde_json::json!({"theme": "dark"}));
            // Claude Code saves, then lets go of the lock.
            std::fs::write(&file, r#"{"theme": "dark", "numStartups": 2}"#).unwrap();
            std::fs::remove_dir(&lock).unwrap();
            let out = child.wait_with_output().unwrap();
            assert!(out.status.success(), "{tool}: {out:?}");
            assert_eq!(
                read_json(&file),
                serde_json::json!({"theme": "dark", "numStartups": 2,
                    "hasCompletedOnboarding": true}),
                "{tool}"
            );
            assert!(!lock.exists(), "{tool}: the merge let go of the lock");

            // A lock 20 s old is stale: removed, and the merge runs.
            std::fs::write(&file, "{}").unwrap();
            std::fs::create_dir(&lock).unwrap();
            let old = SystemTime::now() - Duration::from_secs(20);
            std::fs::File::open(&lock)
                .unwrap()
                .set_modified(old)
                .unwrap();
            let out = run_as_sandbox(ONBOARDING_COMMAND, home.path(), &[tool], 0).unwrap();
            assert!(out.status.success(), "{tool}: {out:?}");
            assert_eq!(
                read_json(&file),
                serde_json::json!({"hasCompletedOnboarding": true}),
                "{tool}"
            );
            assert!(!lock.exists(), "{tool}");

            // Held for longer than the merge waits: nothing changes.
            std::fs::write(&file, "{}").unwrap();
            std::fs::create_dir(&lock).unwrap();
            let out = run_as_sandbox(ONBOARDING_COMMAND, home.path(), &[tool], 0).unwrap();
            assert_left(&out, ".claude.json.lock: held by another process", tool);
            assert_eq!(std::fs::read_to_string(&file).unwrap(), "{}", "{tool}");
            assert!(lock.is_dir(), "{tool}: the lock it did not take stays");
        }
    }

    #[cfg(unix)]
    fn read_json(path: &std::path::Path) -> serde_json::Value {
        serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap()
    }

    /// The mark with python3, then with node only (the fallback).
    #[cfg(unix)]
    #[test]
    fn the_mark_merges_the_flag_and_keeps_every_other_key() {
        use std::os::unix::fs::{MetadataExt, PermissionsExt};
        for tool in ["python3", "node"] {
            let home = tempfile::tempdir().unwrap();
            let file = home.path().join(".claude.json");
            // No file: one with the flag only, readable by the user only.
            let Some(out) = run_as_sandbox(ONBOARDING_COMMAND, home.path(), &[tool], 0) else {
                eprintln!("{tool} not found: skipped");
                continue;
            };
            assert!(out.status.success(), "{tool}: {out:?}");
            assert_eq!(
                read_json(&file),
                serde_json::json!({"hasCompletedOnboarding": true})
            );
            let mode = std::fs::metadata(&file).unwrap().permissions().mode() & 0o777;
            assert_eq!(mode, 0o600, "{tool}");
            // Other keys: all kept, in their order, with the file's mode.
            std::fs::write(
                &file,
                r#"{"mcpServers": {"x": {"url": "https://example.test/mcp"}}, "hasCompletedOnboarding": false, "numStartups": 3, "theme": "light"}"#,
            )
            .unwrap();
            std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o640)).unwrap();
            let out = run_as_sandbox(ONBOARDING_COMMAND, home.path(), &[tool], 0).unwrap();
            assert!(out.status.success(), "{tool}: {out:?}");
            let got = read_json(&file);
            assert_eq!(
                got,
                serde_json::json!({"mcpServers": {"x": {"url": "https://example.test/mcp"}},
                    "hasCompletedOnboarding": true, "numStartups": 3, "theme": "light"})
            );
            let text = std::fs::read_to_string(&file).unwrap();
            assert!(
                text.find("mcpServers") < text.find("numStartups"),
                "{tool}: {text}"
            );
            let meta = std::fs::metadata(&file).unwrap();
            assert_eq!(meta.permissions().mode() & 0o777, 0o640, "{tool}");
            // The flag set already: nothing is written.
            let out = run_as_sandbox(ONBOARDING_COMMAND, home.path(), &[tool], 0).unwrap();
            assert!(out.status.success(), "{tool}: {out:?}");
            assert_eq!(
                std::fs::metadata(&file).unwrap().ino(),
                meta.ino(),
                "{tool}"
            );
            assert_eq!(std::fs::read_to_string(&file).unwrap(), text, "{tool}");
            // A link stays a link, and its target gets the flag.
            let target = home.path().join("real.json");
            std::fs::write(&target, r#"{"theme": "dark"}"#).unwrap();
            std::fs::remove_file(&file).unwrap();
            std::os::unix::fs::symlink(&target, &file).unwrap();
            let out = run_as_sandbox(ONBOARDING_COMMAND, home.path(), &[tool], 0).unwrap();
            assert!(out.status.success(), "{tool}: {out:?}");
            assert!(std::fs::symlink_metadata(&file).unwrap().is_symlink());
            assert_eq!(
                read_json(&target),
                serde_json::json!({"theme": "dark", "hasCompletedOnboarding": true})
            );
            // No temp file is left next to it.
            let left: Vec<_> = std::fs::read_dir(home.path())
                .unwrap()
                .map(|e| e.unwrap().file_name().into_string().unwrap())
                .filter(|n| n.starts_with(".claude.json."))
                .collect();
            assert!(left.is_empty(), "{tool}: {left:?}");
        }
    }

    /// Asserts the mark exited 1 with one line on stderr that has `why` and says the file was
    /// left as it is.
    #[cfg(unix)]
    fn assert_left(out: &std::process::Output, why: &str, case: &str) {
        assert_eq!(out.status.code(), Some(1), "{case}: {out:?}");
        let stderr = String::from_utf8_lossy(&out.stderr);
        assert_eq!(stderr.trim().lines().count(), 1, "{case}: {stderr}");
        assert!(
            stderr.contains(why) && stderr.trim().ends_with(": left as it is"),
            "{case}: {stderr}"
        );
    }

    /// Files that are not a JSON object in UTF-8, as Claude Code reads it.
    #[cfg(unix)]
    #[test]
    fn the_mark_leaves_a_file_that_is_not_a_json_object_as_it_is() {
        let bad: &[&[u8]] = &[
            b"",
            b"{\"mcpServers\": {",
            b"[1, 2]",
            b"null",
            b"not json",
            b"\xef\xbb\xbf{\"a\": 1}",
            b"{\"a\": \"\xff\"}",
            b"{\"a\": NaN}",
            b"{\"a\": -Infinity}",
        ];
        for tool in ["python3", "node"] {
            for bad in bad {
                let home = tempfile::tempdir().unwrap();
                let file = home.path().join(".claude.json");
                std::fs::write(&file, bad).unwrap();
                let Some(out) = run_as_sandbox(ONBOARDING_COMMAND, home.path(), &[tool], 0) else {
                    eprintln!("{tool} not found: skipped");
                    break;
                };
                let case = format!("{tool} {:?}", String::from_utf8_lossy(bad));
                assert_left(&out, "is not a JSON object", &case);
                assert_eq!(std::fs::read(&file).unwrap(), *bad, "{case}");
            }
        }
    }

    /// Every number keeps its value, and only its spelling may change. A number a double holds
    /// only rounded, or not at all, leaves the file as it is, on both paths.
    #[cfg(unix)]
    #[test]
    fn the_mark_keeps_the_value_of_every_number_or_leaves_the_file_as_it_is() {
        // In the file, then as python3 and as node write it back.
        let kept = [
            ("0.1", "0.1", "0.1"),
            ("-1.5", "-1.5", "-1.5"),
            ("-12", "-12", "-12"),
            ("1E5", "100000.0", "100000"),
            ("2.5e+3", "2500.0", "2500"),
            ("-2.5E-3", "-0.0025", "-0.0025"),
            ("1e-7", "1e-07", "1e-7"),
            ("-0", "0", "0"),
            ("-0.0", "-0.0", "0"),
            (
                "0.30000000000000004",
                "0.30000000000000004",
                "0.30000000000000004",
            ),
            ("5e-324", "5e-324", "5e-324"),
            (
                "1.7976931348623157e308",
                "1.7976931348623157e+308",
                "1.7976931348623157e+308",
            ),
            ("100.0", "100.0", "100"),
            ("1700000000000.0", "1700000000000.0", "1700000000000"),
            ("9007199254740992", "9007199254740992", "9007199254740992"),
            ("1e300", "1e+300", "1e+300"),
        ];
        let changed = [
            "0.1234567890123456789",
            "-0.1234567890123456789",
            "1.00000000000000000001",
            "9007199254740993",
            "12345678901234567890",
            "5e-400",
            "1e400",
            "-1e400",
        ];
        for (at, tool) in ["python3", "node"].into_iter().enumerate() {
            if which::which(tool).is_err() {
                eprintln!("{tool} not found: skipped");
                continue;
            }
            for number in changed {
                let home = tempfile::tempdir().unwrap();
                let file = home.path().join(".claude.json");
                // Also inside an array, after a string that holds a number.
                let text = format!(r#"{{"s": "0.1 \" 2", "x": [1, {{"y": {number}}}]}}"#);
                std::fs::write(&file, &text).unwrap();
                let out = run_as_sandbox(ONBOARDING_COMMAND, home.path(), &[tool], 0).unwrap();
                let case = format!("{tool} {number}");
                assert_left(&out, &format!("the number {number} would change"), &case);
                assert_eq!(std::fs::read_to_string(&file).unwrap(), text, "{case}");
            }
            for (number, python, node) in kept {
                let home = tempfile::tempdir().unwrap();
                let file = home.path().join(".claude.json");
                std::fs::write(&file, format!(r#"{{"s": "{number}", "x": {number}}}"#)).unwrap();
                let out = run_as_sandbox(ONBOARDING_COMMAND, home.path(), &[tool], 0).unwrap();
                assert!(out.status.success(), "{tool} {number}: {out:?}");
                let written = [python, node][at];
                assert_eq!(
                    std::fs::read_to_string(&file).unwrap(),
                    format!(
                        "{{\n  \"s\": \"{number}\",\n  \"x\": {written},\n  \
                         \"hasCompletedOnboarding\": true\n}}"
                    ),
                    "{tool} {number}"
                );
            }
        }
    }

    /// Both python3 and node follow a link to its end, also to a target that does not exist
    /// yet, and write there: the links stay as they were.
    #[cfg(unix)]
    #[test]
    fn the_mark_writes_through_links_to_their_end_on_both_paths() {
        use std::os::unix::fs::{PermissionsExt, symlink};
        for tool in ["python3", "node"] {
            for case in ["dangling", "chain", "dotdot", "crossing", "dir link"] {
                let home = tempfile::tempdir().unwrap();
                let h = home.path();
                let file = h.join(".claude.json");
                let (links, end): (Vec<(std::path::PathBuf, std::path::PathBuf)>, _) = match case {
                    // An absolute link to a target that does not exist yet.
                    "dangling" => (
                        vec![(file.clone(), h.join("real.json"))],
                        h.join("real.json"),
                    ),
                    // Two relative links, the last one dangling.
                    "chain" => {
                        std::fs::create_dir_all(h.join("dots")).unwrap();
                        std::fs::create_dir_all(h.join("store")).unwrap();
                        (
                            vec![
                                (file.clone(), "dots/link".into()),
                                (h.join("dots/link"), "../store/claude.json".into()),
                            ],
                            h.join("store/claude.json"),
                        )
                    }
                    // ".." from a linked directory goes up from the real one.
                    "dotdot" => {
                        std::fs::create_dir_all(h.join("real/cfg")).unwrap();
                        std::fs::create_dir_all(h.join("real/shared")).unwrap();
                        symlink("real/cfg", h.join("cfgdir")).unwrap();
                        (
                            vec![
                                (file.clone(), "cfgdir/x.json".into()),
                                (h.join("real/cfg/x.json"), "../shared/c.json".into()),
                            ],
                            h.join("real/shared/c.json"),
                        )
                    }
                    // A target whose ".." comes after a linked directory: also up from the real
                    // one, not to the `shared` next to the link.
                    "crossing" => {
                        std::fs::create_dir_all(h.join("real/cfg")).unwrap();
                        std::fs::create_dir_all(h.join("real/shared")).unwrap();
                        std::fs::create_dir_all(h.join("shared")).unwrap();
                        symlink("real/cfg", h.join("cfgdir")).unwrap();
                        (
                            vec![(file.clone(), "cfgdir/../shared/c.json".into())],
                            h.join("real/shared/c.json"),
                        )
                    }
                    // The end's directory is reached through a link.
                    _ => {
                        std::fs::create_dir_all(h.join("real/cfg")).unwrap();
                        symlink("real/cfg", h.join("cfgdir")).unwrap();
                        (
                            vec![(file.clone(), "cfgdir/x.json".into())],
                            h.join("real/cfg/x.json"),
                        )
                    }
                };
                for (link, target) in &links {
                    symlink(target, link).unwrap();
                }
                let Some(out) = run_as_sandbox(ONBOARDING_COMMAND, h, &[tool], 0) else {
                    eprintln!("{tool} not found: skipped");
                    break;
                };
                assert!(out.status.success(), "{tool} {case}: {out:?}");
                for (link, target) in &links {
                    assert_eq!(
                        std::fs::read_link(link).ok().as_ref(),
                        Some(target),
                        "{tool} {case}: {} is still the same link",
                        link.display()
                    );
                }
                assert_eq!(
                    read_json(&end),
                    serde_json::json!({"hasCompletedOnboarding": true}),
                    "{tool} {case}"
                );
                let mode = std::fs::metadata(&end).unwrap().permissions().mode() & 0o777;
                assert_eq!(mode, 0o600, "{tool} {case}");
                assert!(!h.join("shared/c.json").exists(), "{tool} {case}");
                assert!(temp_files(&end.parent().unwrap().canonicalize().unwrap()).is_empty());
            }
        }
    }

    /// A link into a missing directory, to a directory, or in a loop: nothing changes.
    #[cfg(unix)]
    #[test]
    fn the_mark_leaves_a_link_it_cannot_write_through_as_it_is() {
        use std::os::unix::fs::symlink;
        for tool in ["python3", "node"] {
            for case in ["missing dir", "directory", "loop"] {
                let home = tempfile::tempdir().unwrap();
                let h = home.path();
                let file = h.join(".claude.json");
                let links: Vec<(std::path::PathBuf, &str)> = match case {
                    "missing dir" => vec![(file.clone(), "nowhere/claude.json")],
                    "directory" => {
                        std::fs::create_dir(h.join("adir")).unwrap();
                        vec![(file.clone(), "adir")]
                    }
                    _ => vec![(file.clone(), ".b"), (h.join(".b"), ".claude.json")],
                };
                for (link, target) in &links {
                    symlink(target, link).unwrap();
                }
                let Some(out) = run_as_sandbox(ONBOARDING_COMMAND, h, &[tool], 0) else {
                    eprintln!("{tool} not found: skipped");
                    break;
                };
                assert_left(&out, "", &format!("{tool} {case}"));
                for (link, target) in &links {
                    assert_eq!(
                        std::fs::read_link(link).unwrap(),
                        std::path::Path::new(target),
                        "{tool} {case}"
                    );
                }
                assert!(!h.join("nowhere").exists(), "{tool} {case}");
                if case == "directory" {
                    assert_eq!(std::fs::read_dir(h.join("adir")).unwrap().count(), 0);
                }
            }
        }
    }

    /// The same result on both paths: a read-only file gets the flag and stays read-only, and
    /// an escaped lone surrogate stays an escape.
    #[cfg(unix)]
    #[test]
    fn the_mark_keeps_a_read_only_mode_and_escapes_on_both_paths() {
        use std::os::unix::fs::PermissionsExt;
        for tool in ["python3", "node"] {
            let home = tempfile::tempdir().unwrap();
            let file = home.path().join(".claude.json");
            std::fs::write(&file, r#"{"a": "\ud800 é"}"#).unwrap();
            std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o444)).unwrap();
            let Some(out) = run_as_sandbox(ONBOARDING_COMMAND, home.path(), &[tool], 0) else {
                eprintln!("{tool} not found: skipped");
                continue;
            };
            assert!(out.status.success(), "{tool}: {out:?}");
            let text = std::fs::read_to_string(&file).unwrap();
            assert_eq!(
                text, "{\n  \"a\": \"\\ud800 \u{e9}\",\n  \"hasCompletedOnboarding\": true\n}",
                "{tool}"
            );
            let mode = std::fs::metadata(&file).unwrap().permissions().mode() & 0o777;
            assert_eq!(mode, 0o444, "{tool}");
        }
    }

    #[cfg(unix)]
    #[test]
    fn the_mark_changes_nothing_without_python3_or_node() {
        let home = tempfile::tempdir().unwrap();
        let out = run_as_sandbox(ONBOARDING_COMMAND, home.path(), &[], 0).unwrap();
        assert_eq!(out.status.code(), Some(1), "{out:?}");
        assert!(String::from_utf8_lossy(&out.stderr).contains("Neither python3 nor node"));
        assert!(!home.path().join(".claude.json").exists());
    }

    #[cfg(unix)]
    #[test]
    fn the_mark_on_open_changes_nothing_while_claude_code_is_signed_out() {
        let home = tempfile::tempdir().unwrap();
        let file = home.path().join(".claude.json");
        let cmd = onboarding_if_signed_in_command();
        let Some(out) = run_as_sandbox(&cmd, home.path(), &["python3"], 1) else {
            eprintln!("python3 not found: skipped");
            return;
        };
        assert_eq!(out.status.code(), Some(CLAUDE_SIGNED_OUT), "{out:?}");
        assert!(!file.exists());
        let out = run_as_sandbox(&cmd, home.path(), &["python3"], 0).unwrap();
        assert!(out.status.success(), "{out:?}");
        assert_eq!(
            read_json(&file),
            serde_json::json!({"hasCompletedOnboarding": true})
        );
    }

    #[tokio::test]
    async fn times_out_and_ends_the_forward() {
        let log = Log::default();
        let spawner = fake(&log);
        let err = flow(
            Setup {
                status_fail: usize::MAX,
                ..Default::default()
            },
            &spawner,
            &log,
        )
        .await
        .unwrap_err();
        assert_eq!(err.to_string(), "Sign-in timed out");
        assert_eq!(spawner.dropped.load(Ordering::SeqCst), 1);
        // Not signed in: the first-run setup is not marked done.
        assert_eq!(count(&tags(&log), "onboarding"), 0);
    }

    #[tokio::test]
    async fn a_dead_forward_stops_the_wait() {
        let log = Log::default();
        let spawner = FakeSpawner {
            dies: true,
            ..fake(&log)
        };
        let err = flow(
            Setup {
                status_fail: usize::MAX,
                ..Default::default()
            },
            &spawner,
            &log,
        )
        .await
        .unwrap_err();
        assert_eq!(
            err.to_string(),
            "Could not forward port 43327 to the sandbox. Is another app using it?"
        );
        let t = tags(&log);
        assert_eq!(opens(&t), 1);
        assert_eq!(count(&t, "status"), 1);
        assert_eq!(spawner.dropped.load(Ordering::SeqCst), 1);
    }

    #[tokio::test]
    async fn gives_up_when_the_login_never_prints_a_url() {
        let log = Log::default();
        let spawner = fake(&log);
        let err = flow(
            Setup {
                url_after: usize::MAX,
                ..Default::default()
            },
            &spawner,
            &log,
        )
        .await
        .unwrap_err();
        assert_eq!(
            err.to_string(),
            "The Claude Code login did not start on the sandbox"
        );
        let t = tags(&log);
        assert_eq!(count(&t, "SPAWN"), 0);
        assert!(count(&t, "cat") > 1);
        // The temp dir is still cleaned up.
        assert_eq!(t.last().unwrap(), "cleanup");
    }

    #[tokio::test]
    async fn refuses_a_login_without_a_local_callback() {
        let log = Log::default();
        let spawner = fake(&log);
        let manual = "https://claude.com/cai/oauth/authorize?redirect_uri=https%3A%2F%2Fplatform.claude.com%2Foauth%2Fcode%2Fcallback";
        let err = flow(
            Setup {
                url: manual,
                ..Default::default()
            },
            &spawner,
            &log,
        )
        .await
        .unwrap_err();
        assert_eq!(err.to_string(), "This login has no local callback");
        let t = tags(&log);
        assert_eq!(count(&t, "SPAWN"), 0);
        assert_eq!(opens(&t), 0);
    }

    #[tokio::test]
    async fn a_failed_open_ends_the_forward_without_a_status_check() {
        let log = Log::default();
        let spawner = fake(&log);
        let err = flow(
            Setup {
                open_fails: true,
                ..Default::default()
            },
            &spawner,
            &log,
        )
        .await
        .unwrap_err();
        assert_eq!(err.to_string(), "no browser");
        assert_eq!(spawner.dropped.load(Ordering::SeqCst), 1);
        assert_eq!(count(&tags(&log), "status"), 0);
    }

    #[tokio::test]
    async fn a_failed_spawn_stops_before_the_browser_opens() {
        let log = Log::default();
        let spawner = FakeSpawner {
            fails: true,
            ..fake(&log)
        };
        let err = flow(Setup::default(), &spawner, &log).await.unwrap_err();
        assert_eq!(
            err.to_string(),
            "Could not forward port 43327 for the login"
        );
        let t = tags(&log);
        assert_eq!(opens(&t), 0);
        assert_eq!(count(&t, "status"), 0);
        assert_eq!(spawner.dropped.load(Ordering::SeqCst), 0);
    }

    #[tokio::test]
    async fn signed_in_reads_the_status_exit_code() {
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/v1/machines/m1/exec"))
            .respond_with(exec_responder(
                CLAUDE_URL,
                1,
                1,
                0,
                Arc::new(Mutex::new(Vec::new())),
            ))
            .mount(&server)
            .await;
        let c = client(&server);
        assert!(!signed_in(&c, "m1", Agent::Claude, Os::Linux).await.unwrap());
        assert!(signed_in(&c, "m1", Agent::Claude, Os::Linux).await.unwrap());
    }
}
