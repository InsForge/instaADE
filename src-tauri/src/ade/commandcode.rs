//! Command Code, the coding agent from commandcode.ai. Like Amp, it has no app here: its CLI runs
//! on the sandbox, in a terminal. InstaADE installs it there from npm (`command-code`), then
//! opens the user's terminal with an SSH session that starts `command-code` on the sandbox.
//! Signed out, Command Code tries to open a browser on the sandbox, which has none it can use
//! over SSH, and then asks for an API key to paste, which the user makes at
//! commandcode.ai/studio. Closing the terminal ends that `command-code`.
//! On this computer: the OpenSSH client that the terminal runs, found as for Herdr.

use crate::ade::{Platform, Terminal};

pub use crate::ade::herdr::{DOWNLOAD_URL, locate, version};

pub const ID: &str = "commandcode";
pub const NAME: &str = "Command Code";
pub const SHORT_NAME: &str = "Command Code";
/// Where InstaADE opens a terminal (`ssh::open_in_terminal`).
pub const PLATFORMS: &[Platform] = &[Platform::MacOs, Platform::Windows, Platform::Linux];
/// Command Code takes no links from InstaADE, so the app opens none for it.
pub const URL_SCHEME: &str = "";

/// Command Code has no app of its own that InstaADE opens: it always opens in the terminal. The
/// SSH session runs `command-code`, the package's full name, which works on every platform; its
/// short name `cmd` is `cmdc` on Windows.
pub const TERMINAL: Terminal = Terminal {
    command: "command-code",
    app: None,
};

/// What the app says when this computer has no OpenSSH client.
pub const MISSING: &str = "Command Code opens in a terminal over SSH, and this computer has no OpenSSH client. Install it first.";

// ---- the sandbox ----

/// Prints Command Code's version on the sandbox, such as `1.96.1`, or nothing when it is not
/// installed.
pub const VERSION_SCRIPT: &str = "command-code --version 2>/dev/null || true";

/// Installs Command Code on the sandbox when an SSH command cannot find it, then prints its
/// version. Command Code is an npm package that needs Node.js 22 or newer, which the sandbox
/// templates have; the setup checks it with the PATH an SSH command has, since the package's
/// `#!/usr/bin/env node` finds Node.js there. npm installs the latest release into `~/.local`,
/// so nothing needs root and no shell profile changes. An SSH command's PATH lacks
/// `~/.local/bin`, so the setup writes `/usr/local/bin/command-code`, a short script that runs
/// that copy with npm's global prefix set to `~/.local`, so Command Code's own update, which
/// installs into npm's global prefix, updates the same copy. A `command-code` the sandbox
/// already has on that PATH, not written by InstaADE, stays as it is. npm's install stops after
/// 5 minutes. A failure prints npm's last lines and one short line.
pub const SETUP_SCRIPT: &str = r#"set -eu
export PATH=/usr/local/bin:/usr/bin:/bin
wrapper=/usr/local/bin/command-code
found="$(command -v command-code 2>/dev/null || true)"
if [ -z "$found" ] || grep -qs '^# InstaADE: Command Code$' "$wrapper"; then
  tmp="$(mktemp -d)"
  trap 'rm -rf "$tmp"' EXIT
  if [ ! -x "$HOME/.local/bin/command-code" ]; then
    if ! command -v node >/dev/null 2>&1 || ! command -v npm >/dev/null 2>&1; then
      echo "Command Code needs Node.js 22 or newer and npm on the sandbox." >&2
      exit 1
    fi
    if ! node -e 'process.exit(Number(process.versions.node.split(".")[0]) >= 22 ? 0 : 1)'; then
      echo "Command Code needs Node.js 22 or newer on the sandbox. It has $(node --version)." >&2
      exit 1
    fi
    rc=0
    timeout 300 npm install -g --prefix "$HOME/.local" --no-audit --no-fund --no-progress command-code@latest </dev/null >"$tmp/log" 2>&1 || rc=$?
    if [ "$rc" -ne 0 ]; then
      tail -n 3 "$tmp/log" >&2
      if [ "$rc" -eq 124 ]; then
        echo "Command Code's install did not finish in 5 minutes." >&2
      else
        echo "Command Code's install failed." >&2
      fi
      exit 1
    fi
  fi
  cat >"$tmp/wrapper" <<'EOF'
#!/bin/sh
# InstaADE: Command Code
export NPM_CONFIG_PREFIX="$HOME/.local"
exec "$HOME/.local/bin/command-code" "$@"
EOF
  sudo -n install -m 755 "$tmp/wrapper" "$wrapper"
fi
command-code --version 2>/dev/null || true
"#;

/// Parses `1.96.1` into `1.96.1`: the last line that is a version, with an optional pre-release
/// or build after `-` or `+`.
pub fn parse_version(out: &str) -> Option<String> {
    out.lines().rev().find_map(|line| {
        let v = line.trim();
        let numbers = v.split(['-', '+']).next()?;
        let parts: Vec<&str> = numbers.split('.').collect();
        let ok = parts.len() == 3
            && parts
                .iter()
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
    fn reads_the_version_command_code_prints() {
        assert_eq!(parse_version("1.96.1\n").as_deref(), Some("1.96.1"));
        assert_eq!(parse_version("1.96.1\r\n").as_deref(), Some("1.96.1"));
        assert_eq!(
            parse_version("2.0.0-beta.1\n").as_deref(),
            Some("2.0.0-beta.1")
        );
        assert_eq!(
            parse_version("Update available\n1.95.0\n1.96.1\n").as_deref(),
            Some("1.96.1"),
            "the last line"
        );
        for bad in [
            "",
            "command-code\n",
            "bash: command-code: command not found",
            "Command Code needs Node.js 22 or newer — you're on v20.20.2.",
            "1.96",
            "v1.96.1",
            "1..1",
            "1.96.1;rm",
            "herdr 0.9.5",
        ] {
            assert_eq!(parse_version(bad), None, "{bad}");
        }
    }

    #[test]
    fn setup_installs_only_when_an_ssh_command_cannot_find_command_code() {
        let s = SETUP_SCRIPT;
        assert!(s.starts_with("set -eu\nexport PATH=/usr/local/bin:/usr/bin:/bin\n"));
        let check = s.find("if [ -z \"$found\" ]").unwrap();
        let installed = s
            .find("if [ ! -x \"$HOME/.local/bin/command-code\" ]")
            .unwrap();
        let node = s.find(">= 22 ? 0 : 1").unwrap();
        let install = s
            .find("timeout 300 npm install -g --prefix \"$HOME/.local\"")
            .unwrap();
        let link = s
            .find("sudo -n install -m 755 \"$tmp/wrapper\" \"$wrapper\"")
            .unwrap();
        assert!(check < installed && installed < node && node < install && install < link);
        // A command-code that InstaADE did not write stays as it is.
        assert!(s.contains("grep -qs '^# InstaADE: Command Code$' \"$wrapper\""));
        // The latest release, from npm, with nothing that asks.
        assert!(s.contains("command-code@latest </dev/null >\"$tmp/log\" 2>&1"));
        // A failure says so in one plain line, after npm's last lines.
        assert!(s.contains("tail -n 3 \"$tmp/log\" >&2"));
        assert!(s.contains("echo \"Command Code's install failed.\" >&2"));
        // The script on the SSH PATH runs the copy in ~/.local, and keeps its update there.
        assert!(s.contains("# InstaADE: Command Code\nexport NPM_CONFIG_PREFIX=\"$HOME/.local\"\nexec \"$HOME/.local/bin/command-code\" \"$@\"\n"));
        // Nothing else needs root, and the last line prints the version.
        assert_eq!(s.matches("sudo ").count(), 1);
        assert!(s.ends_with(&format!("{VERSION_SCRIPT}\n")));
    }

    #[test]
    fn the_terminal_runs_command_code_and_needs_only_the_ssh_client_here() {
        assert_eq!(TERMINAL.command, "command-code");
        assert!(TERMINAL.app.is_none());
        assert_eq!(DOWNLOAD_URL, crate::ade::herdr::DOWNLOAD_URL);
        assert!(MISSING.contains("no OpenSSH client"));
        assert!(version(std::path::Path::new("/nonexistent/ssh")).is_err());
        if cfg!(target_os = "macos") {
            assert_eq!(locate(), crate::ade::herdr::locate());
        }
    }

    /// Runs the setup with `sh` against a fake `npm`, `node`, `timeout` and `sudo`, where the
    /// shell can.
    #[cfg(unix)]
    #[test]
    fn the_setup_installs_once_and_writes_the_script_on_the_ssh_path() {
        use std::os::unix::fs::PermissionsExt;
        let dir = std::env::temp_dir().join(format!("cc-setup-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let (bin, home, root) = (dir.join("bin"), dir.join("home"), dir.join("root"));
        for d in [&bin, &home, &root] {
            std::fs::create_dir_all(d).unwrap();
        }
        let write = |name: &str, body: &str| {
            let p = bin.join(name);
            std::fs::write(&p, body).unwrap();
            std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o755)).unwrap();
        };
        // npm writes a command-code that prints its version; node is new enough.
        write(
            "npm",
            "#!/bin/sh\necho npm \"$@\" >>\"$HOME/npm.log\"\nmkdir -p \"$HOME/.local/bin\"\nprintf '#!/bin/sh\\necho 1.96.1\\n' >\"$HOME/.local/bin/command-code\"\nchmod 755 \"$HOME/.local/bin/command-code\"\n",
        );
        write("node", "#!/bin/sh\nexit 0\n");
        // macOS has no `timeout`, and the PATH here leaves out Homebrew's: a stand-in notes the
        // limit and runs the command.
        write(
            "timeout",
            "#!/bin/sh\necho \"$1\" >>\"$HOME/timeout.log\"\nshift\nexec \"$@\"\n",
        );
        // sudo installs the script under the test's root instead of /usr/local/bin.
        write(
            "sudo",
            &format!(
                "#!/bin/sh\nshift\nshift; shift; shift\ncp \"$1\" \"{}/command-code\"\nchmod 755 \"{}/command-code\"\n",
                root.display(),
                root.display()
            ),
        );
        let wrapper = root.join("command-code");
        let script = SETUP_SCRIPT
            .replace(
                "export PATH=/usr/local/bin:/usr/bin:/bin",
                &format!(
                    "export PATH={}:{}:/usr/bin:/bin",
                    root.display(),
                    bin.display()
                ),
            )
            .replace(
                "wrapper=/usr/local/bin/command-code",
                &format!("wrapper={}", wrapper.display()),
            );
        let run = || {
            std::process::Command::new("sh")
                .arg("-c")
                .arg(&script)
                .env("HOME", &home)
                .output()
                .unwrap()
        };
        let out = run();
        assert!(
            out.status.success(),
            "{}",
            String::from_utf8_lossy(&out.stderr)
        );
        assert_eq!(String::from_utf8_lossy(&out.stdout), "1.96.1\n");
        let written = std::fs::read_to_string(&wrapper).unwrap();
        assert!(written.contains("# InstaADE: Command Code"));
        // Again: nothing installs, the script is written again, the version prints.
        let out = run();
        assert!(out.status.success());
        assert_eq!(String::from_utf8_lossy(&out.stdout), "1.96.1\n");
        let log = std::fs::read_to_string(home.join("npm.log")).unwrap();
        assert_eq!(log.lines().count(), 1, "npm ran once: {log}");
        assert!(log.contains("install -g --prefix"));
        assert_eq!(
            std::fs::read_to_string(home.join("timeout.log")).unwrap(),
            "300\n",
            "npm ran under a 5 minute limit"
        );
        // A command-code InstaADE did not write stays as it is.
        std::fs::write(&wrapper, "#!/bin/sh\necho 9.9.9\n").unwrap();
        let out = run();
        assert!(out.status.success());
        assert_eq!(String::from_utf8_lossy(&out.stdout), "9.9.9\n");
        assert_eq!(
            std::fs::read_to_string(&wrapper).unwrap(),
            "#!/bin/sh\necho 9.9.9\n"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }
}
