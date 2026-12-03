//! Rex, Superlogical's terminal app for coding agents, on macOS. Rex runs a server on every
//! machine it works on, and the app connects to it. Over SSH, the app forwards the server's
//! socket through the user's OpenSSH config, so the server must already run there. So InstaADE
//! installs Rex on the sandbox with Rex's own install script and has it set up its server to
//! start at boot. On this computer it writes the sandbox as a host in the SSH config
//! (`ssh_config`, as for Paseo), copies `ssh://<alias>` and starts Rex. Rex keeps its remote
//! hosts in the app, and `rex hosts add` does not reach that list, so the user adds the host
//! once, under Settings, Remote Hosts, Add Remote Host.
//! On this computer: find the real Rex app by its bundle identifier and signature, and read its
//! version from its `Info.plist`.

use anyhow::{Context, Result, bail};
use std::path::{Path, PathBuf};
use std::time::Duration;

use crate::ade::{Platform, SshHost};
use crate::process::{command, run_bounded};

pub const ID: &str = "rex";
pub const NAME: &str = "Rex";
pub const SHORT_NAME: &str = "Rex";
/// Rex's app is for macOS 15 and later, on Apple silicon. It also ships for iOS.
pub const PLATFORMS: &[Platform] = &[Platform::MacOs];
pub const DOWNLOAD_URL: &str = "https://superlogical.com/rex";
/// Rex's `rex://` links open its settings, not hosts, so the app opens none.
pub const URL_SCHEME: &str = "";

pub const SSH_HOST: SshHost = SshHost {
    // Rex's CLI lists the hosts of `rex hosts`, not the ones the app keeps.
    watch: None,
    address: Some(address),
    setup: Some(setup_script),
};

/// The address Rex adds the host `alias` by. It holds no token: ssh takes the login from the
/// host in the SSH config.
pub fn address(alias: &str) -> String {
    format!("ssh://{alias}")
}

// ---- this computer ----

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

// ---- the sandbox ----

/// Installs Rex on the sandbox when it has none, then sets up its server and waits until it
/// answers. Rex's install script, run with `--user`, puts the newest Rex of its channel in
/// `~/.local/bin` and needs no sudo. `rex server install` enables `rex.socket`, a systemd user
/// unit that starts the server when a client connects, and turns on lingering, so the socket
/// listens from boot, with no login. Running it again is safe, and a server with sessions
/// keeps running, so Reconnect never ends an agent. A Rex the sandbox already has stays as it
/// is. The download stops after 60 s, the install script after 5 minutes and the server setup
/// after 60 s. A failure prints the last lines of what failed and one short line.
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
  timeout 300 sh "$tmp/install.sh" --user </dev/null >"$tmp/log" 2>&1 || rc=$?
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
timeout 60 rex server install </dev/null >"$tmp/log" 2>&1 || rc=$?
if [ "$rc" -ne 0 ]; then
  tail -n 3 "$tmp/log" >&2
  echo "Rex could not set up its server." >&2
  exit 1
fi
for _ in $(seq 30); do
  if timeout 10 rex --autostart=false session ls >/dev/null 2>&1; then
    rex version | head -n 1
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
    fn the_setup_installs_for_the_user_and_sets_up_the_server() {
        let s = setup_script("1.0.0");
        for want in [
            "https://pkgs.superlogical.com/rex/install.sh",
            "timeout 300 sh \"$tmp/install.sh\" --user </dev/null",
            "timeout 60 rex server install </dev/null",
            "rex --autostart=false session ls",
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

    /// What `run_setup` saw: its exit code, stdout, stderr and the calls the stand-ins logged.
    #[cfg(unix)]
    struct SetupRun {
        code: i32,
        out: String,
        err: String,
        log: String,
    }

    /// Runs the setup with `sh`, on stand-ins for `curl`, `rex` and `timeout` that log their
    /// arguments. `rex` is on the PATH when `installed`; else the install script, which `curl`
    /// fetches, adds it to `~/.local/bin`. `download` and `install` say whether those succeed,
    /// and the server answers once `answers` says so.
    #[cfg(unix)]
    fn run_setup(installed: bool, download: bool, install: bool, answers: bool) -> SetupRun {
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
        let rex = format!(
            "#!/bin/sh\necho \"rex $*\" >> '{log}'\n\
             case \"$1 $2\" in\n\
               'version ') echo 'rex 1.0.0-preview.1'; echo 'commit: abc';;\n\
               '--autostart=false session') [ {answers} = true ] || exit 1;;\n\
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
        // `timeout N cmd...` runs cmd at once; `sleep` returns at once so a server that never
        // answers ends the wait loop quickly.
        exe(
            &bin.path().join("timeout"),
            "#!/bin/sh\nshift\nexec \"$@\"\n",
        );
        exe(&bin.path().join("sleep"), "#!/bin/sh\nexit 0\n");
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
        SetupRun {
            code: out.status.code().unwrap_or(-1),
            out: String::from_utf8_lossy(&out.stdout).into(),
            err: String::from_utf8_lossy(&out.stderr).into(),
            log: std::fs::read_to_string(&log).unwrap_or_default(),
        }
    }

    #[cfg(unix)]
    #[test]
    fn the_setup_installs_rex_only_when_missing_and_always_sets_up_the_server() {
        let r = run_setup(false, true, true, true);
        assert_eq!(r.code, 0, "{} {}", r.err, r.log);
        assert!(r.log.contains("install.sh --user\n"), "{}", r.log);
        assert!(r.log.contains("rex server install\n"), "{}", r.log);
        assert_eq!(r.out, "rex 1.0.0-preview.1\n");
        let at = |n: &str| r.log.find(n).unwrap_or_else(|| panic!("missing {n}"));
        assert!(at("install.sh --user") < at("rex server install"));
        assert!(at("rex server install") < at("rex --autostart=false session ls"));

        // A Rex already there stays: nothing is downloaded, and the server is set up again.
        let r = run_setup(true, true, true, true);
        assert_eq!(r.code, 0, "{} {}", r.err, r.log);
        assert!(!r.log.contains("curl"), "{}", r.log);
        assert!(!r.log.contains("install.sh"), "{}", r.log);
        assert!(r.log.contains("rex server install\n"), "{}", r.log);
    }

    #[cfg(unix)]
    #[test]
    fn a_failed_download_install_or_server_says_which() {
        let r = run_setup(false, false, true, true);
        assert_ne!(r.code, 0);
        assert!(
            r.err
                .ends_with("Could not download Rex's install script.\n"),
            "{}",
            r.err
        );
        assert!(!r.log.contains("rex "), "{}", r.log);

        let r = run_setup(false, true, false, true);
        assert_ne!(r.code, 0);
        assert!(r.err.contains("error: no glibc\n"), "{}", r.err);
        assert!(
            r.err.ends_with("Rex's install script failed.\n"),
            "{}",
            r.err
        );

        let r = run_setup(true, true, true, false);
        assert_ne!(r.code, 0);
        assert!(
            r.err.ends_with("The Rex server did not start.\n"),
            "{}",
            r.err
        );
        assert_eq!(r.out, "");
    }
}
