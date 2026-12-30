//! Codync, persistent coding-agent bots you message from a phone, a desktop app or a terminal
//! (codync.dev). Its host, `codync-host`, runs on the machine the bots work on and drives the
//! agents there (Claude Code, Codex and others) over ACP. Like Amp, it has no app here that
//! InstaADE opens: InstaADE installs the host on the sandbox with Codync's own install script,
//! runs it as a systemd user service, and opens the user's terminal with an SSH session that
//! starts Codync's terminal UI there. The terminal UI pairs a phone (**Pair phone…**), and the
//! bots keep running after the terminal closes.
//! On this computer: the OpenSSH client that the terminal runs, found as for Herdr.

use crate::ade::{Platform, Terminal};

pub use crate::ade::herdr::{DOWNLOAD_URL, locate, version};

pub const ID: &str = "codync";
pub const NAME: &str = "Codync";
pub const SHORT_NAME: &str = "Codync";
/// Where InstaADE opens a terminal (`ssh::open_in_terminal`).
pub const PLATFORMS: &[Platform] = &[Platform::MacOs, Platform::Windows];
/// Codync takes no links from InstaADE, so the app opens none for it.
pub const URL_SCHEME: &str = "";

/// Codync has no app of its own that InstaADE opens: it always opens in the terminal. The SSH
/// session runs one plain word (`ssh::terminal_args`), so the setup puts `codync-tui`, which
/// runs `codync-host tui`, on an SSH command's PATH.
pub const TERMINAL: Terminal = Terminal {
    command: "codync-tui",
    app: None,
};

/// What the app says when this computer has no OpenSSH client.
pub const MISSING: &str = "Codync opens in a terminal over SSH, and this computer has no OpenSSH client. Install it first.";

// ---- the sandbox ----

/// Prints the host's version on the sandbox, such as `codync-host 2.56.0`, or nothing when it
/// is not installed.
pub const VERSION_SCRIPT: &str = "\"$HOME/.local/bin/codync-host\" --version 2>/dev/null || codync-host --version 2>/dev/null || true";

/// Installs Codync's host on the sandbox when it has none, or updates it when it is older than
/// Codync's latest release, runs it as a service, then prints its version. The latest release's
/// version comes from its `codync-host-compat.json`; when that cannot be read, a host the sandbox
/// has stays as it is. A host newer than the release, such as a dev build, stays too. The setup
/// then uses that one host throughout (the one in `~/.local/bin`, else the one on the PATH): for
/// the service, which it installs again when the service runs another file, for `codync-tui` and
/// for the version it prints. The port comes from the unit as systemd reports it, wherever it is.
/// Codync's install script puts `codync-host` in `~/.local/bin` and checks its SHA-256;
/// `--host-only` leaves out the desktop app; updating, it restarts a service that runs that file.
/// An SSH command runs with sshd's PATH, which lacks that folder, so the script links it as
/// `/usr/local/bin/codync-host` when nothing is there, and writes `/usr/local/bin/codync-tui` for
/// the terminal. `codync-host install` writes and starts a systemd user service, from a login
/// shell so the service gets the PATH where the agents are; a sandbox whose service runs a current
/// host only starts it, so a Reconnect restarts the bots only to update the host. Lingering keeps
/// the service up from boot, with no login. Another user's Codync host can already hold port 19222
/// (a Codync cloud computer runs one as `codync-agent`): then the service is installed on the next
/// free port, `codync-tui` reads the port from the service, and the host counts as started only
/// once it takes this user's token, not when anything answers on the port. Reading the host's
/// version stops after 10 s, the release's version after 20 s, the download after 60 s, the
/// install script after 5 minutes, and the host must answer within 30 s. A failure prints the last
/// lines of what failed and one short line.
pub const SETUP_SCRIPT: &str = r#"set -eu
export PATH=/usr/local/bin:/usr/bin:/bin
export XDG_RUNTIME_DIR="${XDG_RUNTIME_DIR:-/run/user/$(id -u)}"
tmp="$(mktemp -d)"
trap 'rm -rf "$tmp"' EXIT
older() { [ "$1" != "$2" ] && [ "$(printf '%s\n%s\n' "$1" "$2" | sort -V | head -n 1)" = "$1" ]; }
host="$HOME/.local/bin/codync-host"
[ -x "$host" ] || host="$(command -v codync-host || true)"
have=""
[ -z "$host" ] || have="$(timeout 10 "$host" --version 2>/dev/null || true)"
have="${have##* }"
latest="$(curl -fsSL --max-time 20 https://github.com/leepokai/Codync/releases/latest/download/codync-host-compat.json 2>/dev/null | sed -n 's/.*"version" *: *"\([0-9][0-9A-Za-z.+-]*\)".*/\1/p' || true)"
if [ -z "$have" ] || { [ -n "$latest" ] && older "$have" "$latest"; }; then
  if ! curl -fsSL --max-time 60 https://raw.githubusercontent.com/leepokai/Codync/main/packaging/install.sh -o "$tmp/install.sh"; then
    echo "Could not download Codync's install script." >&2
    exit 1
  fi
  rc=0
  CODYNC_VERSION="${latest:+v$latest}" CODYNC_BIN_DIR="$HOME/.local/bin" timeout 300 sh "$tmp/install.sh" --host-only </dev/null >"$tmp/log" 2>&1 || rc=$?
  if [ "$rc" -ne 0 ]; then
    tail -n 3 "$tmp/log" >&2
    if [ "$rc" -eq 124 ]; then
      echo "Codync's install script did not finish in 5 minutes." >&2
    else
      echo "Codync's install script failed." >&2
    fi
    exit 1
  fi
  host="$HOME/.local/bin/codync-host"
fi
if [ -x "$HOME/.local/bin/codync-host" ] && [ ! -e /usr/local/bin/codync-host ]; then
  sudo -n ln -sfn "$HOME/.local/bin/codync-host" /usr/local/bin/codync-host
fi
cat >"$tmp/codync-tui" <<'TUI'
#!/bin/sh
export XDG_RUNTIME_DIR="${XDG_RUNTIME_DIR:-/run/user/$(id -u)}"
port="$(systemctl --user cat codync-host 2>/dev/null | sed -n 's/.* --port \([0-9][0-9]*\).*/\1/p' | head -n 1)"
host="$HOME/.local/bin/codync-host"
[ -x "$host" ] || host=codync-host
exec "$host" tui --port "${port:-19222}" "$@"
TUI
if ! cmp -s "$tmp/codync-tui" /usr/local/bin/codync-tui; then
  sudo -n install -m 0755 "$tmp/codync-tui" /usr/local/bin/codync-tui
fi
sudo -n loginctl enable-linger "$(id -un)" >/dev/null 2>&1 || true
unit="$(systemctl --user cat codync-host 2>/dev/null || true)"
had="$(printf '%s\n' "$unit" | sed -n 's/.* --port \([0-9][0-9]*\).*/\1/p' | head -n 1)"
real="$(readlink -f "$host")"
port="${had:-19222}"
if ! systemctl --user is-active --quiet codync-host; then
  while :; do
    rc=0
    curl -s -o /dev/null --max-time 2 "http://127.0.0.1:$port/" || rc=$?
    [ "$rc" -eq 7 ] && break
    port=$((port + 1))
    if [ "$port" -ge 19300 ]; then
      echo "Codync found no free port for its host." >&2
      exit 1
    fi
  done
fi
rc=0
if [ -n "$had" ] && [ "$port" = "$had" ] && printf '%s' "$unit" | grep -qF -e "$host" -e "$real"; then
  timeout -k 10 60 systemctl --user start codync-host </dev/null >"$tmp/log" 2>&1 || rc=$?
else
  timeout -k 10 60 bash -lc "exec '$host' install --port $port" </dev/null >"$tmp/log" 2>&1 || rc=$?
fi
if [ "$rc" -ne 0 ]; then
  tail -n 3 "$tmp/log" >&2
  echo "Codync could not start its host." >&2
  exit 1
fi
end=$(( $(date +%s) + 30 ))
until curl -fsS --max-time 2 -X POST -H "Authorization: Bearer $(cat "$HOME/.codync/token" 2>/dev/null)" -H 'Content-Type: application/json' -d '{}' "http://127.0.0.1:$port/api/hello" >/dev/null 2>&1; do
  if [ "$(date +%s)" -ge "$end" ]; then
    echo "The Codync host did not start." >&2
    exit 1
  fi
  sleep 1
done
"$HOME/.local/bin/codync-host" --version 2>/dev/null || codync-host --version 2>/dev/null || true
"#;

/// Parses `codync-host 2.56.0` into `2.56.0`: the version on the last line that has one.
pub fn parse_version(out: &str) -> Option<String> {
    out.lines().rev().find_map(|line| {
        let v = line.trim().strip_prefix("codync-host ")?.trim();
        let ok = v.starts_with(|c: char| c.is_ascii_digit())
            && v.chars()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '+'));
        ok.then(|| v.to_string())
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_the_version_codync_prints() {
        assert_eq!(
            parse_version("codync-host 2.56.0\n").as_deref(),
            Some("2.56.0")
        );
        assert_eq!(
            parse_version("codync-host 2.57.0-dev.1\r\n").as_deref(),
            Some("2.57.0-dev.1")
        );
        assert_eq!(
            parse_version("codync-host 2.55.0\ncodync-host 2.56.0\n").as_deref(),
            Some("2.56.0"),
            "the last line"
        );
        for bad in [
            "",
            "codync-host\n",
            "bash: codync-host: command not found",
            "codync-host v2.56.0",
            "codync-host 2.56.0;rm",
            "herdr 0.9.5",
            "2.56.0",
        ] {
            assert_eq!(parse_version(bad), None, "{bad}");
        }
    }

    #[test]
    fn setup_installs_the_host_when_it_is_missing_or_older_than_the_release() {
        let s = SETUP_SCRIPT;
        assert!(s.starts_with("set -eu\nexport PATH=/usr/local/bin:/usr/bin:/bin\n"));
        // One host is used throughout: the one in ~/.local/bin, else the one on the PATH. A
        // host that hangs holds the setup up for 10 s at most.
        let have = s
            .find("host=\"$HOME/.local/bin/codync-host\"\n[ -x \"$host\" ] || host=\"$(command -v codync-host || true)\"")
            .unwrap();
        assert!(s.contains("have=\"$(timeout 10 \"$host\" --version 2>/dev/null || true)\""));
        let latest = s
            .find("curl -fsSL --max-time 20 https://github.com/leepokai/Codync/releases/latest/download/codync-host-compat.json")
            .unwrap();
        let check = s
            .find("if [ -z \"$have\" ] || { [ -n \"$latest\" ] && older \"$have\" \"$latest\"; }; then")
            .unwrap();
        let download = s
            .find("curl -fsSL --max-time 60 https://raw.githubusercontent.com/leepokai/Codync/main/packaging/install.sh -o")
            .unwrap();
        // The release it read is the one installed, not whatever is latest a moment later.
        let install = s
            .find("CODYNC_VERSION=\"${latest:+v$latest}\" CODYNC_BIN_DIR=\"$HOME/.local/bin\" timeout 300 sh \"$tmp/install.sh\" --host-only")
            .unwrap();
        // The link never replaces another file there.
        let link = s
            .find("if [ -x \"$HOME/.local/bin/codync-host\" ] && [ ! -e /usr/local/bin/codync-host ]; then\n  sudo -n ln -sfn \"$HOME/.local/bin/codync-host\" /usr/local/bin/codync-host")
            .unwrap();
        let tui = s
            .find("sudo -n install -m 0755 \"$tmp/codync-tui\" /usr/local/bin/codync-tui")
            .unwrap();
        let free = s.find("[ \"$rc\" -eq 7 ] && break").unwrap();
        let service = s
            .find("bash -lc \"exec '$host' install --port $port\"")
            .unwrap();
        let ready = s.find("\"http://127.0.0.1:$port/api/hello\"").unwrap();
        assert!(
            have < latest
                && latest < check
                && check < download
                && download < install
                && install < link
                && link < tui
                && tui < free
                && free < service
                && service < ready
        );
        // The script's output stays out of what the version is read from, and asks nothing.
        assert!(s.contains("</dev/null >\"$tmp/log\" 2>&1"));
        // A failure says so in one plain line, after the script's last lines.
        assert!(s.contains("tail -n 3 \"$tmp/log\" >&2"));
        assert!(s.contains("echo \"Codync's install script failed.\" >&2"));
        assert!(s.contains("echo \"The Codync host did not start.\" >&2"));
        // After an update the setup uses the new host, and a service that runs another file is
        // installed again; a sandbox whose service runs this host only starts it.
        assert!(s.contains("  host=\"$HOME/.local/bin/codync-host\"\nfi\n"));
        assert!(s.contains("&& printf '%s' \"$unit\" | grep -qF -e \"$host\" -e \"$real\"; then\n  timeout -k 10 60 systemctl --user start codync-host"));
        // systemd says where the service is, so a custom XDG_CONFIG_HOME does not hide its port.
        assert!(s.contains("unit=\"$(systemctl --user cat codync-host 2>/dev/null || true)\""));
        assert!(!s.contains(".config/systemd"));
        // Another user's Codync host can hold 19222 (a Codync cloud computer runs one): the
        // service moves to a free port, the terminal UI reads it from the service, and the host
        // counts as started only once it takes this user's token.
        assert!(s.contains("if ! systemctl --user is-active --quiet codync-host; then"));
        assert!(s.contains("port=\"$(systemctl --user cat codync-host 2>/dev/null | sed"));
        assert!(s.contains("exec \"$host\" tui --port \"${port:-19222}\""));
        assert!(s.contains("Authorization: Bearer $(cat \"$HOME/.codync/token\""));
        assert!(!s.contains("/health"));
        // The last line prints the version.
        assert!(s.ends_with(&format!("{VERSION_SCRIPT}\n")));
    }

    /// Runs the setup's own version check and release parsing: an older host is updated, the
    /// same or a newer one (a dev build) is kept, and versions compare by number.
    #[test]
    fn setup_updates_only_a_host_older_than_the_release() {
        let line = |start: &str| {
            SETUP_SCRIPT
                .lines()
                .find(|l| l.starts_with(start))
                .unwrap()
                .to_string()
        };
        let older = line("older() ");
        for (have, latest, want) in [
            ("2.24.0", "2.57.2", true),
            ("2.9.0", "2.10.0", true),
            ("2.57.2", "2.57.2", false),
            ("2.58.1", "2.57.2", false),
        ] {
            let out = std::process::Command::new("sh")
                .arg("-c")
                .arg(format!("{older}\nolder \"$1\" \"$2\""))
                .args(["sh", have, latest])
                .status()
                .unwrap();
            assert_eq!(out.success(), want, "{have} older than {latest}");
        }
        let read = line("latest=");
        let sed = &read[read.find("sed -n").unwrap()..read.rfind(" || true").unwrap()];
        let out = std::process::Command::new("sh")
            .arg("-c")
            .arg(format!(
                "printf '%s' '{{\"version\":\"2.57.2\",\"minApp\":\"2.57.0\"}}' | {sed}"
            ))
            .output()
            .unwrap();
        assert_eq!(String::from_utf8_lossy(&out.stdout).trim(), "2.57.2");
    }

    /// Runs the `codync-tui` the setup writes, with a fake `systemctl` and host: it takes the
    /// port from the unit systemd reports and runs the host in ~/.local/bin, and falls back to
    /// 19222 when there is no unit.
    #[test]
    fn the_terminal_ui_runs_the_setups_host_on_the_services_port() {
        let tui = SETUP_SCRIPT
            .split("<<'TUI'\n")
            .nth(1)
            .and_then(|rest| rest.split("\nTUI\n").next())
            .unwrap();
        let dir = std::env::temp_dir().join(format!("codync-tui-{}", std::process::id()));
        let bin = dir.join("bin");
        let local = dir.join(".local/bin");
        std::fs::create_dir_all(&bin).unwrap();
        std::fs::create_dir_all(&local).unwrap();
        let write = |path: std::path::PathBuf, body: &str| {
            std::fs::write(&path, body).unwrap();
            let status = std::process::Command::new("chmod")
                .arg("+x")
                .arg(&path)
                .status()
                .unwrap();
            assert!(status.success());
        };
        write(dir.join("codync-tui"), tui);
        write(local.join("codync-host"), "#!/bin/sh\necho \"local $*\"\n");
        let run = |unit: &str| {
            write(
                bin.join("systemctl"),
                &format!("#!/bin/sh\n[ -n '{unit}' ] || exit 1\nprintf '%s\\n' '{unit}'\n"),
            );
            let out = std::process::Command::new(dir.join("codync-tui"))
                .env("HOME", &dir)
                .env("PATH", format!("{}:/usr/bin:/bin", bin.display()))
                .output()
                .unwrap();
            String::from_utf8_lossy(&out.stdout).trim().to_string()
        };
        assert_eq!(
            run("ExecStart=\"/data/home/.local/bin/codync-host\" serve --port 19223"),
            "local tui --port 19223"
        );
        assert_eq!(run(""), "local tui --port 19222");
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn the_terminal_runs_the_tui_and_needs_only_the_ssh_client_here() {
        assert_eq!(TERMINAL.command, "codync-tui");
        assert!(TERMINAL.app.is_none());
        assert!(SETUP_SCRIPT.contains("exec \"$host\" tui"));
        assert_eq!(DOWNLOAD_URL, crate::ade::herdr::DOWNLOAD_URL);
        assert!(MISSING.contains("no OpenSSH client"));
        assert!(version(std::path::Path::new("/nonexistent/ssh")).is_err());
        if cfg!(target_os = "macos") {
            assert_eq!(locate(), crate::ade::herdr::locate());
        }
    }
}
