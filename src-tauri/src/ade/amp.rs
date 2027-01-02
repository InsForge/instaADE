//! Amp, the coding agent from ampcode.com. Like Herdr, it has no app here: its CLI runs on the
//! sandbox, in a terminal. InstaADE installs it there with Amp's own install script, then opens
//! the user's terminal with an SSH session that starts `amp` on the sandbox. Signed out, `amp`
//! asks to log in and shows a link and a code to confirm in any browser, so the sandbox needs
//! none. Amp keeps its threads at ampcode.com, and closing the terminal ends that `amp`.
//! On this computer: the OpenSSH client that the terminal runs, found as for Herdr.

use crate::ade::{Platform, Terminal};

pub use crate::ade::herdr::{DOWNLOAD_URL, locate, version};

pub const ID: &str = "amp";
pub const NAME: &str = "Amp";
pub const SHORT_NAME: &str = "Amp";
/// Where InstaADE opens a terminal (`ssh::open_in_terminal`).
pub const PLATFORMS: &[Platform] = &[Platform::MacOs, Platform::Windows, Platform::Linux];
/// Amp takes no links from InstaADE, so the app opens none for it.
pub const URL_SCHEME: &str = "";

/// Amp has no app of its own that InstaADE opens: it always opens in the terminal.
pub const TERMINAL: Terminal = Terminal {
    command: "amp",
    app: None,
};

/// What the app says when this computer has no OpenSSH client.
pub const MISSING: &str =
    "Amp opens in a terminal over SSH, and this computer has no OpenSSH client. Install it first.";

// ---- the sandbox ----

/// Prints Amp's version on the sandbox, such as `0.0.1796054441-g594c87 (released
/// 2026-11-30T16:00:41.000Z, 4h ago)`, or nothing when it is not installed.
pub const VERSION_SCRIPT: &str = "amp --version 2>/dev/null || true";

/// Installs Amp on the sandbox when an SSH command cannot find it, then prints its version.
/// Amp's install script puts Amp in `~/.amp/bin/amp` and checks its SHA-256. Run with
/// `~/.local/bin` on its PATH, it links Amp there and leaves the shell profiles alone. An SSH
/// command runs with sshd's PATH, which has neither, so the script puts Amp there as
/// `/usr/local/bin/amp` (`terminal_setup`), as the sandbox does with its own tools. Amp
/// updates itself in place. An Amp the sandbox already has stays as it is. The download stops after 60 s and the
/// install script after 5 minutes. A failure prints the script's last lines and one short line.
/// macOS has no `timeout`: perl's alarm takes its place, and ends the script with 142.
pub const SETUP_SCRIPT: &str = concat!(
    terminal_setup!(),
    r#"command -v timeout >/dev/null || timeout() { perl -e 'alarm shift; exec @ARGV' "$@"; }
if ! command -v amp >/dev/null 2>&1; then
  if [ ! -x "$HOME/.amp/bin/amp" ]; then
    tmp="$(mktemp -d)"
    trap 'rm -rf "$tmp"' EXIT
    if ! curl -fsSL --max-time 60 https://ampcode.com/install.sh -o "$tmp/install.sh"; then
      echo "Could not download Amp's install script." >&2
      exit 1
    fi
    rc=0
    PATH="$HOME/.local/bin:$PATH" timeout 300 bash "$tmp/install.sh" </dev/null >"$tmp/log" 2>&1 || rc=$?
    if [ "$rc" -ne 0 ]; then
      tail -n 3 "$tmp/log" >&2
      if [ "$rc" -eq 124 ] || [ "$rc" -eq 142 ]; then
        echo "Amp's install script did not finish in 5 minutes." >&2
      else
        echo "Amp's install script failed." >&2
      fi
      exit 1
    fi
  fi
  on_path "$HOME/.amp/bin/amp" amp
fi
amp --version 2>/dev/null || true
"#
);

/// Parses `0.0.1796054441-g594c87 (released ...)` into `0.0.1796054441-g594c87`: the first
/// word of the last line that starts with a version.
pub fn parse_version(out: &str) -> Option<String> {
    out.lines().rev().find_map(|line| {
        let v = line.split_whitespace().next()?;
        let numbers = v.split(['-', '+']).next()?;
        let ok = numbers.contains('.')
            && numbers
                .split('.')
                .all(|n| !n.is_empty() && n.chars().all(|c| c.is_ascii_digit()))
            && v.chars()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '+'));
        ok.then(|| v.to_string())
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_the_version_amp_prints() {
        assert_eq!(
            parse_version("0.0.1796054441-g594c87 (released 2026-11-30T16:00:41.000Z, 4h ago)\n")
                .as_deref(),
            Some("0.0.1796054441-g594c87")
        );
        assert_eq!(
            parse_version("0.0.1796054441\r\n").as_deref(),
            Some("0.0.1796054441")
        );
        assert_eq!(
            parse_version("0.0.1796025637-g19dad7 (x)\n0.0.1796054441-g594c87 (y)\n").as_deref(),
            Some("0.0.1796054441-g594c87"),
            "the last line"
        );
        for bad in [
            "",
            "amp\n",
            "bash: amp: command not found",
            "No API key found. Starting login flow...",
            "1 error",
            "v0.0.1",
            "0..1",
            "0.0.1;rm",
            "herdr 0.9.5",
        ] {
            assert_eq!(parse_version(bad), None, "{bad}");
        }
    }

    #[test]
    fn setup_installs_only_when_an_ssh_command_cannot_find_amp() {
        let s = SETUP_SCRIPT;
        assert!(s.starts_with("set -eu\nexport PATH=/usr/local/bin:/usr/bin:/bin\n"));
        let check = s.find("if ! command -v amp").unwrap();
        let installed = s.find("if [ ! -x \"$HOME/.amp/bin/amp\" ]").unwrap();
        let download = s
            .find("curl -fsSL --max-time 60 https://ampcode.com/install.sh -o")
            .unwrap();
        let install = s.find("timeout 300 bash \"$tmp/install.sh\"").unwrap();
        let link = s.find("on_path \"$HOME/.amp/bin/amp\" amp").unwrap();
        assert!(check < installed && installed < download && download < install && install < link);
        // The script links Amp into ~/.local/bin, on its PATH, and edits no shell profile.
        assert!(s.contains("PATH=\"$HOME/.local/bin:$PATH\" timeout 300 bash"));
        // Its output stays out of what the version is read from, and asks nothing.
        assert!(s.contains("</dev/null >\"$tmp/log\" 2>&1"));
        // A failure says so in one plain line, after the script's last lines.
        assert!(s.contains("tail -n 3 \"$tmp/log\" >&2"));
        assert!(s.contains("echo \"Amp's install script failed.\" >&2"));
        // The last line prints the version.
        assert!(s.ends_with(&format!("{VERSION_SCRIPT}\n")));
    }

    #[test]
    fn the_terminal_runs_amp_and_needs_only_the_ssh_client_here() {
        assert_eq!(TERMINAL.command, "amp");
        assert_eq!(DOWNLOAD_URL, crate::ade::herdr::DOWNLOAD_URL);
        assert!(MISSING.contains("no OpenSSH client"));
        assert!(version(std::path::Path::new("/nonexistent/ssh")).is_err());
        if cfg!(target_os = "macos") {
            assert_eq!(locate(), crate::ade::herdr::locate());
        }
    }
}
