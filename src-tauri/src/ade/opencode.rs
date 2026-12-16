//! OpenCode (version 2), an app to run coding agents, on macOS. OpenCode runs a server on every
//! machine it works on, and its desktop app connects to it. Over SSH, the app runs the user's
//! OpenSSH client, looks for a running OpenCode server on the host (its registration file under
//! `~/.local/state/opencode`), and forwards its port; it starts one of its own only when none
//! runs. So InstaADE installs OpenCode 2 on the sandbox and runs its server as a service, which
//! the app then finds and uses. On this computer it writes the sandbox as a host in the SSH
//! config (`ssh_config`, as for Orca), copies the host's alias and starts OpenCode. OpenCode has
//! no link that adds a server, so the user adds it once, under Settings, Server, Add server,
//! Add SSH server.
//!
//! The sandbox template ships OpenCode 1 (npm's `opencode-ai`, linked as
//! `/usr/local/bin/opencode`). The desktop app does not connect to a version 1 server, and both
//! versions keep their sessions in the same database, so the setup removes version 1 and puts
//! version 2 in its place on the PATH.
//!
//! On this computer: find the real OpenCode app and read its version, from its bundle
//! identifier, its signature and its `Info.plist`.

use anyhow::{Context, Result, bail};
use std::path::{Path, PathBuf};
use std::time::Duration;

use crate::ade::{OpenProbe, Platform, Probe, SshHost, t3};
use crate::process::{command, run_bounded};

pub const ID: &str = "opencode";
pub const NAME: &str = "OpenCode";
pub const SHORT_NAME: &str = "OpenCode";
/// OpenCode also ships for Windows and Linux. Its Windows app is moving to a new installer with
/// another executable, so InstaADE lists OpenCode on macOS only for now.
pub const PLATFORMS: &[Platform] = &[Platform::MacOs];
pub const DOWNLOAD_URL: &str = "https://opencode.ai/download";
/// OpenCode's `opencode://` links open local folders and sessions, not servers, so the app opens
/// none.
pub const URL_SCHEME: &str = "";

pub const SSH_HOST: SshHost = SshHost {
    // OpenCode has no way to say what it knows of a host.
    watch: None,
    address: Some(address),
    setup: Some(setup_script),
    session: None,
};

/// What OpenCode adds the host `alias` by, in Add SSH server: the alias itself, which OpenCode
/// hands to ssh. It holds no token: ssh takes the login from the host in the SSH config.
pub fn address(alias: &str) -> String {
    alias.to_string()
}

// ---- this computer ----

const BUNDLE: &str = "OpenCode.app";
const VERSION_KEY: &str = "CFBundleShortVersionString";
const ID_KEY: &str = "CFBundleIdentifier";

/// The bundle identifier of the OpenCode app.
pub const BUNDLE_ID: &str = "ai.opencode.desktop";
/// The code requirement the OpenCode app must meet: OpenCode's identifier, signed with the
/// Developer ID of Anomaly Innovations, Inc. (team 5NZ4Q7NXJ4). OpenCode reads the host with the
/// sandbox's SSH token, so only that app is started.
pub const REQUIREMENT: &str = r#"identifier "ai.opencode.desktop" and anchor apple generic and certificate leaf[subject.OU] = "5NZ4Q7NXJ4""#;
/// A signature check that takes longer counts as failed.
const VERIFY_TIMEOUT: Duration = Duration::from_secs(30);

/// Where OpenCode is: a bundle in `/Applications` or `~/Applications` that `verify` accepts.
/// None on every platform but macOS.
pub fn locate() -> Option<PathBuf> {
    if !cfg!(target_os = "macos") {
        return None;
    }
    let mut dirs = vec![PathBuf::from("/Applications")];
    dirs.extend(dirs::home_dir().map(|h| h.join("Applications")));
    locate_in(&dirs, verify)
}

/// The newest OpenCode bundle in `dirs` that `verify` accepts (`ade::newest_app`).
pub fn locate_in(dirs: &[PathBuf], verify: impl Fn(&Path) -> bool) -> Option<PathBuf> {
    let apps = dirs
        .iter()
        .map(|d| d.join(BUNDLE))
        .filter(|app| app.join("Contents").join("Info.plist").is_file());
    crate::ade::newest_app(apps, |app| plist_string(app, VERSION_KEY).ok(), verify)
}

/// True when the bundle at `app` is the real OpenCode, read from disk each time: its
/// `Info.plist` names `BUNDLE_ID`, and codesign finds its signature valid and meeting
/// `REQUIREMENT`. Blocks for a few seconds.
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

/// The version in the bundle's `Info.plist`, such as `2.5.1`.
pub fn version(app: &Path) -> Result<String> {
    let v = plist_string(app, VERSION_KEY)?;
    if !t3::valid_version(&v) {
        bail!("unrecognized OpenCode version: {v}");
    }
    Ok(v)
}

/// Test only: a bundle named OpenCode.app in `dir` whose `Info.plist` has `id` and `version`.
/// It has no code and no signature.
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

/// Where OpenCode 2 goes on the PATH. The template's OpenCode 1 is linked here too.
pub const LINK: &str = "/usr/local/bin/opencode";
/// Each OpenCode version the setup installs gets a folder here, `<ROOT>/<version>/opencode`.
pub const ROOT: &str = "/opt/opencode";

/// The activity probe, written to the sandbox by the setup. It asks the server which sessions
/// run, so the sandbox sleeps only when none works.
pub const PROBE: Probe = Probe {
    name: "opencode",
    script: include_str!("../../assets/opencode-probe"),
};

const PROBE_EOF: &str = "INSTABOX_PROBE_EOF";

/// The probe Open installs or updates in the background (`Ade::probe_on_open`). It needs no CLI:
/// it reads the server's registration file and asks the server over loopback.
pub const OPEN_PROBE: OpenProbe = OpenProbe {
    probe: PROBE,
    prep: "",
};

/// Installs OpenCode 2 at `$v`, the desktop app's version, and runs its server as the
/// `opencode-instabox` service.
///
/// - The version: never older than the one on the PATH. A sandbox whose OpenCode 2 is newer
///   than the app keeps it (the app works with a server of another version).
/// - The download: the release's Linux build from GitHub, checked against the release's
///   `SHA256SUMS`, into `/opt/opencode/<version>`. A version already there is not downloaded
///   again. On x64 the baseline build, which needs no AVX2.
/// - OpenCode 1: npm's `opencode-ai` is uninstalled, and `/usr/local/bin/opencode` points at
///   version 2.
/// - The service: `opencode serve --service`, in a login shell so agents find the user's
///   tools, at boot, restarted when it fails. The server keeps the port and password of
///   `opencode service`, and writes the registration the desktop app and the probe read.
/// - A server that works stays as it is: when the version changes while it runs a session, the
///   link and the service wait for the next Install or Reconnect. A server `opencode service
///   start` left running (not the service) is stopped first, unless it works, which fails the
///   setup.
///
/// Then it waits until the service's server answers.
const SETUP_TEMPLATE: &str = r##"set -eu
v=__VERSION__
link=__LINK__
root=__ROOT__
case "$(uname -m)" in
  x86_64|amd64) asset=opencode-linux-x64-baseline.tar.gz ;;
  aarch64|arm64) asset=opencode-linux-arm64.tar.gz ;;
  *) echo "OpenCode has no Linux build for $(uname -m)" >&2; exit 1 ;;
esac
dir="$HOME/.local/share/opencode-instabox"
state="$HOME/.local/state/opencode/service.json"
probe=/usr/local/lib/instabox/activity.d/opencode
new=$(mktemp -d)
trap 'rm -rf "$new"' EXIT
# OpenCode 2 prints "opencode v2.5.1"; OpenCode 1 prints a bare version, which does not count.
cur=$("$link" --version 2>/dev/null | sed -n 's/^opencode v//p' | head -n 1 || true)
want=$v
if [ -n "$cur" ] && [ "$(printf '%s\n%s\n' "$v" "$cur" | sort -V | tail -n 1)" = "$cur" ]; then
  want=$cur
fi
bin="$root/$want/opencode"
if [ ! -x "$bin" ]; then
  base="https://github.com/anomalyco/opencode/releases/download/v$want"
  curl -fsSL --max-time 600 -o "$new/$asset" "$base/$asset" \
    || { echo "Could not download OpenCode $want." >&2; exit 1; }
  curl -fsSL --max-time 60 -o "$new/SHA256SUMS" "$base/SHA256SUMS" \
    || { echo "Could not download the checksums of OpenCode $want." >&2; exit 1; }
  sum=$(awk -v f="$asset" '$2 == f { print $1 }' "$new/SHA256SUMS")
  if [ -z "$sum" ] || ! (cd "$new" && echo "$sum  $asset" | sha256sum -c - >/dev/null 2>&1); then
    echo "OpenCode $want did not match its checksum." >&2; exit 1
  fi
  mkdir "$new/x"
  tar xzf "$new/$asset" -C "$new/x"
  [ -f "$new/x/opencode" ] || { echo "OpenCode $want has no opencode program." >&2; exit 1; }
  sudo install -d -m 0755 "$root/$want"
  sudo install -m 0755 "$new/x/opencode" "$bin"
fi
# OpenCode 1, as the sandbox template installs it.
if command -v npm >/dev/null 2>&1 && npm_root=$(npm root -g 2>/dev/null) && [ -d "$npm_root/opencode-ai" ]; then
  npm uninstall -g --no-fund --no-audit opencode-ai >/dev/null 2>&1 \
    || echo "Could not uninstall OpenCode 1 (npm's opencode-ai)." >&2
fi
cat > "$new/opencode-probe" <<'__PROBE_EOF__'
__PROBE__
__PROBE_EOF__
chmod 0755 "$new/opencode-probe"
cat > "$new/opencode-proxy" <<'__PROBE_EOF__'
__PROXY__
__PROBE_EOF__
cat > "$new/opencode-instabox-proxy.service" <<U
[Unit]
Description=InstaADE proxy for OpenCode's published port
After=network-online.target instabox-data-init.service
RequiresMountsFor=/data
[Service]
User=$(id -u)
Environment=HOME=$HOME
WorkingDirectory=$HOME
ExecStart=/usr/bin/env python3 -I $dir/proxy
Restart=always
RestartSec=2
[Install]
WantedBy=multi-user.target
U
cat > "$new/opencode-instabox.service" <<U
[Unit]
Description=OpenCode server on Instabox
After=network-online.target instabox-data-init.service
RequiresMountsFor=/data
StartLimitIntervalSec=300
StartLimitBurst=10
[Service]
User=$(id -u)
Environment=HOME=$HOME LANG=en_US.UTF-8 XDG_RUNTIME_DIR=/run/user/$(id -u)
WorkingDirectory=$HOME
ExecStart=$dir/start
Restart=on-failure
RestartSec=3
[Install]
WantedBy=multi-user.target
U
(umask 077
mkdir -p "$dir"
printf '#!/bin/bash -l\nexec %s serve --service\n' "$link" > "$dir/start.new"
chmod 0700 "$dir/start.new"
mv -f "$dir/start.new" "$dir/start"
install -m 0700 "$new/opencode-proxy" "$dir/proxy.new"
mv -f "$dir/proxy.new" "$dir/proxy")
sudo install -d -m 0755 /usr/local/lib/instabox/activity.d
sudo install -m 0755 "$new/opencode-probe" "$probe"
sudo install -m 0644 "$new/opencode-instabox.service" /etc/systemd/system/opencode-instabox.service
sudo install -m 0644 "$new/opencode-instabox-proxy.service" /etc/systemd/system/opencode-instabox-proxy.service
sudo systemctl daemon-reload
sudo systemctl enable -q opencode-instabox
# The proxy holds no state: a restart takes up a new version and only drops open browser streams.
sudo systemctl enable -q opencode-instabox-proxy
sudo systemctl restart opencode-instabox-proxy
# Whether the server that runs now works on a session, by the probe this setup installs.
works() { "$new/opencode-probe" 2>/dev/null | grep -q '"busy": true'; }
active=0
systemctl is-active -q opencode-instabox && active=1
switch=0
if [ "$(readlink "$link" 2>/dev/null || true)" != "$bin" ]; then
  if [ "$active" = 1 ] && works; then
    echo "OpenCode works on a session, so it stays at its version until the next setup." >&2
  else
    switch=1
  fi
fi
if [ "$active" = 0 ]; then
  if works; then
    echo "An OpenCode server that InstaADE did not start works on a session. Try again once it is idle." >&2
    exit 1
  fi
fi
if [ "$switch" = 1 ]; then
  sudo ln -sfn "$bin" "$link"
fi
if [ "$active" = 0 ]; then
  # A server `opencode service start` left running holds the port and the registration.
  "$link" service stop >/dev/null 2>&1 || true
  sudo systemctl reset-failed opencode-instabox 2>/dev/null || true
  sudo systemctl start opencode-instabox
elif [ "$switch" = 1 ]; then
  sudo systemctl restart opencode-instabox
fi
for _ in $(seq 60); do
  pid=$(systemctl show -p MainPID --value opencode-instabox 2>/dev/null || true)
  reg=$(sed -n 's/.*"pid":\([0-9][0-9]*\).*/\1/p' "$state" 2>/dev/null | head -n 1)
  url=$(sed -n 's/.*"url":"\(http:\/\/127\.0\.0\.1:[0-9][0-9]*\)".*/\1/p' "$state" 2>/dev/null | head -n 1)
  if [ -n "$pid" ] && [ "$pid" != 0 ] && [ "$reg" = "$pid" ] && [ -n "$url" ]; then
    code=$(curl -s -o /dev/null -w '%{http_code}' --max-time 2 "$url/api/info" || true)
    case "$code" in 200|401) "$link" --version; exit 0 ;; esac
  fi
  sleep 1
done
echo "The OpenCode server did not start" >&2; exit 1"##;

/// The setup for the desktop app at `version`. A version outside `[0-9A-Za-z.+-]+` gives a
/// script that only fails.
pub fn setup_script(version: &str) -> String {
    setup_script_at(version, LINK, ROOT)
}

/// `setup_script` with OpenCode linked at `link` and installed under `root` (tests put them in
/// a temporary folder).
fn setup_script_at(version: &str, link: &str, root: &str) -> String {
    if !t3::valid_version(version) {
        return "echo 'invalid OpenCode version' >&2; exit 1".to_string();
    }
    assert!(
        !PROBE.script.contains(PROBE_EOF),
        "{PROBE_EOF} is in the probe"
    );
    assert!(!PROXY.contains(PROBE_EOF), "{PROBE_EOF} is in the proxy");
    let probe = PROBE.script.strip_suffix('\n').unwrap_or(PROBE.script);
    let proxy = PROXY.strip_suffix('\n').unwrap_or(PROXY);
    SETUP_TEMPLATE
        .replace("__VERSION__", version)
        .replace("__LINK__", link)
        .replace("__ROOT__", root)
        .replace("__PROBE_EOF__", PROBE_EOF)
        .replace("__PROBE__", probe)
        .replace("__PROXY__", proxy)
}

/// The port of OpenCode's background server, on 127.0.0.1 only.
pub const SERVER_PORT: u16 = 49374;

/// The port of InstaADE's proxy in front of the server (`assets/opencode-proxy`), which a browser,
/// a phone or another OpenCode app reaches as the sandbox's published port. instabox's public port
/// sends Host 127.0.0.1:<port>, so OpenCode would refuse each write of a browser signed in by a
/// pairing link: its Origin, the published one, does not name that Host. The proxy sends the
/// published origin, and that one only, as the server's own.
pub const PORT: u16 = 49375;

/// The proxy, which the setup installs as `~/.local/share/opencode-instabox/proxy` and runs as
/// the `opencode-instabox-proxy` service.
pub const PROXY: &str = include_str!("../../assets/opencode-proxy");

/// The exit code of the pairing script on a sandbox whose setup came from an older InstaADE,
/// with no proxy: the pairing runs this build's setup (`setup_script`), then tries once more.
pub const PAIR_EXIT_OLD_SETUP: i32 = 75;

/// How long a pairing link works for, once (`opencode pair`).
pub const PAIR_MINUTES: u32 = 5;

/// Makes a pairing link for the server on the sandbox with `opencode pair`, for the published
/// port at `url` (`https://<port>-<id>.<domain>`). Records `url` as the origin the proxy lets
/// through and starts the proxy when it is stopped. Starts the service first when it is stopped,
/// so `opencode pair` never starts a server of its own. None for a URL that is not a plain
/// HTTPS origin, so nothing else reaches the shell.
pub fn pair_script(url: &str) -> Option<String> {
    let host = url.strip_prefix("https://")?;
    let ok = !host.is_empty()
        && host.len() <= 253
        && host
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '.' || c == '-' || c == ':')
        && !host.starts_with(['.', '-', ':']);
    ok.then(|| {
        PAIR_TEMPLATE
            .replace("__LINK__", LINK)
            .replace("__URL__", url)
    })
}

const PAIR_TEMPLATE: &str = r#"set -eu
state="$HOME/.local/state/opencode/service.json"
dir="$HOME/.local/share/opencode-instabox"
if [ ! -f /etc/systemd/system/opencode-instabox-proxy.service ]; then
  echo "This sandbox's OpenCode setup is older than this InstaADE." >&2
  exit 75
fi
# The proxy sends this origin, and only this one, to the server as its own.
printf '%s\n' '__URL__' > "$dir/origin.new"
mv -f "$dir/origin.new" "$dir/origin"
systemctl is-active -q opencode-instabox-proxy || sudo systemctl start opencode-instabox-proxy
if ! systemctl is-active -q opencode-instabox; then
  sudo systemctl reset-failed opencode-instabox 2>/dev/null || true
  sudo systemctl start opencode-instabox
  for _ in $(seq 30); do
    pid=$(systemctl show -p MainPID --value opencode-instabox 2>/dev/null || true)
    reg=$(sed -n 's/.*"pid":\([0-9][0-9]*\).*/\1/p' "$state" 2>/dev/null | head -n 1)
    [ -n "$pid" ] && [ "$pid" != 0 ] && [ "$reg" = "$pid" ] && break
    sleep 1
  done
fi
exec __LINK__ pair --url '__URL__'"#;

/// The code of the pairing link `opencode pair` printed for `url`: the line
/// `<url>/auth/connect/<code>`. None when there is no such line.
pub fn pair_code(stdout: &str, url: &str) -> Option<String> {
    let prefix = format!("{url}/auth/connect/");
    stdout.lines().find_map(|l| {
        let code = l.trim().strip_prefix(&prefix)?;
        let ok = (16..=256).contains(&code.len())
            && code
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_');
        ok.then(|| code.to_string())
    })
}

/// The link that signs a browser in to the server at `url` with `code`, once.
pub fn pairing_link(url: &str, code: &str) -> String {
    format!("{url}/auth/connect/{code}")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn signed(ok: bool) -> impl Fn(&Path) -> bool {
        move |_| ok
    }

    #[test]
    fn the_address_is_the_alias_itself() {
        assert_eq!(address("instabox-dev-1"), "instabox-dev-1");
        assert!(SSH_HOST.watch.is_none());
        assert!(SSH_HOST.session.is_none());
        assert_eq!(
            SSH_HOST.setup.map(|s| s("2.5.1")),
            Some(setup_script("2.5.1"))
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
        let app = test_bundle(user.path(), BUNDLE_ID, "2.5.1");
        assert_eq!(locate_in(&dirs, real), Some(app.clone()), "~/Applications");
        // OpenCode's dev and beta channels have identifiers of their own.
        test_bundle(system.path(), "ai.opencode.desktop.dev", "9.9.9");
        assert_eq!(
            locate_in(&dirs, real),
            Some(app),
            "the dev build is skipped"
        );
        let app = test_bundle(system.path(), BUNDLE_ID, "2.5.1");
        assert_eq!(locate_in(&dirs, real), Some(app), "/Applications first");
        // An older copy in /Applications does not hide a newer one in ~/Applications.
        test_bundle(system.path(), BUNDLE_ID, "2.4.6");
        assert_eq!(locate_in(&dirs, real), Some(user.path().join(BUNDLE)));
        assert_eq!(locate_in(&dirs, |p| verify_with(p, signed(false))), None);
    }

    #[test]
    fn only_opencode_bundle_id_and_a_good_signature_pass() {
        let dir = tempfile::tempdir().unwrap();
        let good = test_bundle(dir.path(), BUNDLE_ID, "2.5.1");
        assert!(verify_with(&good, signed(true)));
        assert!(!verify_with(&good, signed(false)), "a bad signature");
        let dir = tempfile::tempdir().unwrap();
        let other = test_bundle(dir.path(), "anomaly.opencode-rune.beta", "2.5.1");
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
    fn the_requirement_names_opencode_and_its_developer() {
        assert!(REQUIREMENT.contains(r#"identifier "ai.opencode.desktop""#));
        assert!(REQUIREMENT.contains("anchor apple generic"));
        assert!(REQUIREMENT.contains(r#"certificate leaf[subject.OU] = "5NZ4Q7NXJ4""#));
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn codesign_turns_down_an_unsigned_lookalike() {
        let dir = tempfile::tempdir().unwrap();
        let fake = test_bundle(dir.path(), BUNDLE_ID, "2.5.1");
        assert!(!codesign_meets_requirement(&fake));
        assert!(!verify(&fake));
    }

    /// The real check against the installed OpenCode, when this Mac has it. It runs codesign
    /// only; it does not open the app.
    #[cfg(target_os = "macos")]
    #[test]
    fn the_installed_opencode_passes_the_real_check() {
        for dir in ["/Applications", &format!("{}/Applications", env!("HOME"))] {
            let app = Path::new(dir).join(BUNDLE);
            if plist_string(&app, ID_KEY).is_ok_and(|id| id == BUNDLE_ID) {
                assert!(verify(&app), "{}", app.display());
            }
        }
    }

    #[test]
    fn reads_the_version_from_the_bundle() {
        let dir = tempfile::tempdir().unwrap();
        let app = test_bundle(dir.path(), BUNDLE_ID, "2.5.1");
        assert_eq!(version(&app).unwrap(), "2.5.1");
        let dir = tempfile::tempdir().unwrap();
        let app = test_bundle(dir.path(), BUNDLE_ID, "2.5;rm");
        assert!(version(&app).is_err());
    }

    #[test]
    fn locate_and_the_signature_check_need_macos() {
        if !cfg!(target_os = "macos") {
            assert_eq!(locate(), None);
            let dir = tempfile::tempdir().unwrap();
            assert!(!codesign_meets_requirement(&test_bundle(
                dir.path(),
                BUNDLE_ID,
                "2.5.1"
            )));
        }
    }

    #[test]
    fn the_setup_installs_the_checked_release_and_runs_the_service() {
        let s = setup_script("2.5.1");
        assert!(
            s.starts_with("set -eu\nv=2.5.1\nlink=/usr/local/bin/opencode\nroot=/opt/opencode\n")
        );
        for want in [
            "https://github.com/anomalyco/opencode/releases/download/v$want",
            "opencode-linux-x64-baseline.tar.gz",
            "opencode-linux-arm64.tar.gz",
            "sha256sum -c -",
            "npm uninstall -g --no-fund --no-audit opencode-ai",
            "printf '#!/bin/bash -l\\nexec %s serve --service\\n' \"$link\"",
            "/etc/systemd/system/opencode-instabox.service",
            "sudo systemctl enable -q opencode-instabox\n",
            "sudo ln -sfn \"$bin\" \"$link\"",
            "Restart=on-failure",
            "RequiresMountsFor=/data",
        ] {
            assert!(s.contains(want), "missing {want}");
        }
        // The server keeps OpenCode's own loopback default: nothing listens elsewhere.
        assert!(!s.contains("0.0.0.0"));
        assert!(!s.contains("hostname"));
        // The probe is Python and has `__name__`: every placeholder outside it is filled.
        let probe = PROBE.script.strip_suffix('\n').unwrap();
        let proxy = PROXY.strip_suffix('\n').unwrap();
        assert!(!s.replace(probe, "").replace(proxy, "").contains("__"));
        assert!(s.contains(&format!(
            "cat > \"$new/opencode-proxy\" <<'{PROBE_EOF}'\n{proxy}\n{PROBE_EOF}\n"
        )));
        assert_eq!(PROBE.path(), "/usr/local/lib/instabox/activity.d/opencode");
        assert!(s.contains(&format!("\nprobe={}\n", PROBE.path())));
        assert!(s.contains(&format!(
            "cat > \"$new/opencode-probe\" <<'{PROBE_EOF}'\n{probe}\n{PROBE_EOF}\n"
        )));
    }

    #[test]
    fn the_pairing_script_takes_only_an_https_origin() {
        let url = "https://49374-abc.instabox.tech";
        let s = pair_script(url).unwrap();
        assert!(s.ends_with(
            "exec /usr/local/bin/opencode pair --url 'https://49374-abc.instabox.tech'"
        ));
        assert!(s.contains("sudo systemctl start opencode-instabox"));
        assert!(
            s.contains("printf '%s\\n' 'https://49374-abc.instabox.tech' > \"$dir/origin.new\""),
            "{s}"
        );
        assert!(s.contains("sudo systemctl start opencode-instabox-proxy"));
        assert!(s.contains(&format!("exit {PAIR_EXIT_OLD_SETUP}")));
        for bad in [
            "http://49374-abc.instabox.tech",
            "https://",
            "https://a.b/x",
            "https://a.b'; rm -rf ~; '",
            "https://a b",
            "https://-x.y",
            "https://a.b$(id)",
        ] {
            assert_eq!(pair_script(bad), None, "{bad}");
        }
    }

    #[cfg(unix)]
    #[test]
    fn the_pairing_script_is_valid_sh() {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("pair.sh");
        std::fs::write(&p, pair_script("https://49374-abc.instabox.tech").unwrap()).unwrap();
        let st = std::process::Command::new("/bin/sh")
            .arg("-n")
            .arg(&p)
            .status()
            .unwrap();
        assert!(st.success());
    }

    #[test]
    fn reads_the_code_of_the_link_for_the_url() {
        let url = "https://49374-abc.instabox.tech";
        let code = "Ab3_-".repeat(13);
        let out = format!(
            "\n  Open a link to connect. Links work once and expire in 5 minutes.\n\n  {url}/auth/connect/{code}\n\n  ██ ▄▄▄▄▄ █\n"
        );
        assert_eq!(pair_code(&out, url), Some(code.clone()));
        assert_eq!(
            pairing_link(url, &code),
            format!("{url}/auth/connect/{code}")
        );
        // Another server's link, a short code or one with other characters: no code.
        assert_eq!(pair_code(&out, "https://49374-other.instabox.tech"), None);
        assert_eq!(pair_code(&format!("{url}/auth/connect/abc"), url), None);
        assert_eq!(
            pair_code(&format!("{url}/auth/connect/{code}?x=1"), url),
            None
        );
        assert_eq!(pair_code("", url), None);
    }

    #[test]
    fn the_probe_is_python_and_ends_no_heredoc_early() {
        assert!(PROBE.script.starts_with("#!/usr/bin/env python3\n"));
        assert!(!PROBE.script.contains(PROBE_EOF));
        // A CRLF checkout (Windows) would break the script on the sandbox.
        assert!(!PROBE.script.contains('\r'));
        assert_eq!(OPEN_PROBE.probe, PROBE);
        assert_eq!(OPEN_PROBE.prep, "");
    }

    #[test]
    fn the_setup_rejects_an_unsafe_version() {
        let s = setup_script("2.5;rm -rf /");
        assert!(!s.contains("rm -rf"));
        assert!(!s.contains("curl"));
        assert!(s.contains("exit 1"));
    }

    #[cfg(unix)]
    #[test]
    fn the_setup_is_valid_sh() {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("setup.sh");
        std::fs::write(&p, setup_script("2.5.1")).unwrap();
        let st = std::process::Command::new("/bin/sh")
            .arg("-n")
            .arg(&p)
            .status()
            .unwrap();
        assert!(st.success());
    }

    // ---- the setup, run with sh on stand-ins ----

    /// What is on the sandbox before a setup run.
    #[cfg(unix)]
    #[derive(Clone, Copy)]
    struct Before {
        /// The OpenCode the link points at: `Some("1.19.6")` is the template's version 1 from
        /// npm, `Some("2.x.y")` a version 2 in the install root. None: no link.
        on_path: Option<&'static str>,
        /// The service runs.
        active: bool,
        /// The probe says the server works on a session.
        busy: bool,
        /// The release's checksum does not match its download.
        bad_sum: bool,
    }

    #[cfg(unix)]
    const FRESH: Before = Before {
        on_path: Some("1.19.6"),
        active: false,
        busy: false,
        bad_sum: false,
    };

    /// What `run_setup` saw.
    #[cfg(unix)]
    struct SetupRun {
        code: i32,
        stdout: String,
        stderr: String,
        log: String,
        /// Where the link points afterwards.
        link: Option<PathBuf>,
        root: PathBuf,
        /// The probe `sudo install -m 0755` was given.
        probe: String,
        start: String,
        unit: String,
        proxy_unit: String,
        /// The proxy the setup put in `~/.local/share/opencode-instabox`.
        proxy: String,
    }

    #[cfg(unix)]
    fn write_exe(path: &Path, body: &str) {
        use std::os::unix::fs::PermissionsExt;
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, body).unwrap();
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o755)).unwrap();
    }

    /// Runs the setup for the desktop app at 2.5.1 with `sh`, with OpenCode linked and installed
    /// in a temporary folder, on stand-ins that log their arguments: `uname` (x86_64), `curl`
    /// (the release from a folder, a fake OpenCode in a real tarball, with its real checksum),
    /// `sudo`, `systemctl`, `npm` and `python3` (the probe's answer). `sha256sum`, `tar`, `sort`
    /// and the rest are the real ones.
    #[cfg(unix)]
    fn run_setup(before: Before) -> SetupRun {
        let tmp = tempfile::tempdir().unwrap();
        let t = tmp.path();
        let (home, bin, root, npm) = (t.join("home"), t.join("bin"), t.join("root"), t.join("npm"));
        let link = t.join("usr-local-bin").join("opencode");
        std::fs::create_dir_all(&home).unwrap();
        std::fs::create_dir_all(link.parent().unwrap()).unwrap();
        let log = t.join("log");
        let tool = |name: &str, body: &str| {
            write_exe(
                &bin.join(name),
                &format!(
                    "#!/bin/sh\necho \"{name} $*\" >> '{}'\n{body}\n",
                    log.display()
                ),
            );
        };
        // A fake OpenCode that says its version as the real ones do, and logs what it is asked.
        let fake = |v: &str| {
            let says = if v.starts_with('1') {
                v.to_string()
            } else {
                format!("opencode v{v}")
            };
            format!(
                "#!/bin/sh\n[ \"$1\" = --version ] && {{ echo '{says}'; exit 0; }}\necho \"opencode-{v} $*\" >> '{}'\n",
                log.display()
            )
        };
        match before.on_path {
            Some(v) if v.starts_with('1') => {
                // npm's global package, linked from the PATH as the template has it.
                let exe = npm.join("opencode-ai").join("bin").join("opencode");
                write_exe(&exe, &fake(v));
                std::os::unix::fs::symlink(&exe, &link).unwrap();
            }
            Some(v) => {
                let exe = root.join(v).join("opencode");
                write_exe(&exe, &fake(v));
                std::os::unix::fs::symlink(&exe, &link).unwrap();
            }
            None => {}
        }
        // The release: a tarball with a fake OpenCode of the version in the URL, and its checksum.
        let release = t.join("release");
        let make_release = format!(
            "v=$(echo \"$url\" | sed -n 's#.*/download/v\\([^/]*\\)/.*#\\1#p')\n\
             r='{release}'/$v\n\
             if [ ! -d \"$r\" ]; then\n\
               mkdir -p \"$r/x\"\n\
               printf '%s' \"$(cat '{t}/fake-template' | sed \"s/__V__/$v/g\")\" > \"$r/x/opencode\"\n\
               chmod 755 \"$r/x/opencode\"\n\
               (cd \"$r/x\" && tar czf ../opencode-linux-x64-baseline.tar.gz opencode)\n\
               (cd \"$r\" && {{ shasum -a 256 opencode-linux-x64-baseline.tar.gz 2>/dev/null || sha256sum opencode-linux-x64-baseline.tar.gz; }} > SHA256SUMS)\n\
               [ -n \"$BAD_SUM\" ] && echo 'oops' >> \"$r/opencode-linux-x64-baseline.tar.gz\"\n\
             fi\n",
            release = release.display(),
            t = t.display(),
        );
        std::fs::write(
            t.join("fake-template"),
            format!(
                "#!/bin/sh\n[ \"$1\" = --version ] && {{ echo 'opencode v__V__'; exit 0; }}\necho \"opencode-__V__ $*\" >> '{}'\n",
                log.display()
            ),
        )
        .unwrap();
        tool(
            "curl",
            &format!(
                "out=''; url=''; w=''\n\
                 while [ $# -gt 0 ]; do case \"$1\" in -o) out=$2; shift;; -w) w=1; shift;; --max-time) shift;; -*) ;; *) url=$1;; esac; shift; done\n\
                 [ -n \"$w\" ] && {{ printf 401; exit 0; }}\n\
                 {make_release}\
                 cp \"$r/$(basename \"$url\")\" \"$out\""
            ),
        );
        tool("uname", "echo x86_64");
        // sha256sum as the sandbox has it, also on a Mac that has only shasum.
        write_exe(
            &bin.join("sha256sum"),
            "#!/bin/sh\nif command -v shasum >/dev/null 2>&1; then exec shasum -a 256 \"$@\"; fi\nexec /usr/bin/sha256sum \"$@\"\n",
        );
        let staged = t.join("staged-probe");
        let state = home.join(".local/state/opencode/service.json");
        let started = format!(
            "mkdir -p '{dir}'; echo '{{\"id\":\"x\",\"version\":\"2\",\"url\":\"http://127.0.0.1:49374\",\"pid\":4242,\"password\":\"pw\"}}' > '{state}'; touch '{t}/active'",
            dir = state.parent().unwrap().display(),
            state = state.display(),
            t = t.display()
        );
        // sudo runs what lands in the temporary folder, and only logs the rest.
        tool(
            "sudo",
            &format!(
                "case \"$1 $2 $3\" in\n\
                 'install -m 0755') case \"$4\" in */opencode-probe) cp \"$4\" '{staged}'; exit 0;; esac;;\n\
                 'install -m 0644') cp \"$4\" '{t}/'\"$(basename \"$5\")\"; exit 0;;\n\
                 esac\n\
                 case \"$1\" in\n\
                 systemctl) case \"$2 $3\" in 'start opencode-instabox'|'restart opencode-instabox') {started};; esac; exit 0;;\n\
                 install) case \"$*\" in *'{t}'*) exec \"$@\";; esac; exit 0;;\n\
                 ln) exec \"$@\";;\n\
                 esac\nexit 0",
                staged = staged.display(),
                t = t.display(),
            ),
        );
        tool(
            "systemctl",
            &format!(
                "case \"$1\" in\n\
                 is-active) [ -e '{t}/active' ] && exit 0; exit 3;;\n\
                 show) [ -e '{t}/active' ] && echo 4242 || echo 0;;\n\
                 esac",
                t = t.display()
            ),
        );
        tool(
            "npm",
            &format!(
                "case \"$1\" in root) echo '{npm}';; uninstall) rm -rf '{npm}/opencode-ai';; esac",
                npm = npm.display()
            ),
        );
        // The probe the setup asks runs with python3: its answer stands in for the server's.
        let answer = if before.busy {
            r#"{"busy": true, "reason": "1 session working (running)"}"#
        } else {
            r#"{"busy": false, "reason": "no sessions working"}"#
        };
        tool("python3", &format!("echo '{answer}'"));
        if before.active {
            std::fs::create_dir_all(state.parent().unwrap()).unwrap();
            std::fs::write(
                &state,
                r#"{"id":"x","version":"2","url":"http://127.0.0.1:49374","pid":4242,"password":"pw"}"#,
            )
            .unwrap();
            std::fs::write(t.join("active"), "").unwrap();
        }
        let out = std::process::Command::new("/bin/sh")
            .arg("-c")
            .arg(setup_script_at(
                "2.5.1",
                &link.display().to_string(),
                &root.display().to_string(),
            ))
            .env("HOME", &home)
            .env("PATH", format!("{}:/usr/bin:/bin", bin.display()))
            .env("BAD_SUM", if before.bad_sum { "1" } else { "" })
            .output()
            .unwrap();
        let dir = home.join(".local/share/opencode-instabox");
        SetupRun {
            code: out.status.code().unwrap_or(-1),
            stdout: String::from_utf8_lossy(&out.stdout).into_owned(),
            stderr: String::from_utf8_lossy(&out.stderr).into_owned(),
            log: std::fs::read_to_string(&log).unwrap_or_default(),
            link: std::fs::read_link(&link).ok(),
            probe: std::fs::read_to_string(&staged).unwrap_or_default(),
            start: std::fs::read_to_string(dir.join("start")).unwrap_or_default(),
            unit: std::fs::read_to_string(t.join("opencode-instabox.service")).unwrap_or_default(),
            proxy_unit: std::fs::read_to_string(t.join("opencode-instabox-proxy.service"))
                .unwrap_or_default(),
            proxy: std::fs::read_to_string(dir.join("proxy")).unwrap_or_default(),
            root: {
                // Keep the folder for the assertions that read it.
                let keep = tmp.keep();
                keep.join("root")
            },
        }
    }

    #[cfg(unix)]
    #[test]
    fn on_the_template_the_setup_replaces_opencode_1_with_the_desktop_version() {
        let r = run_setup(FRESH);
        let log = &r.log;
        assert_eq!(r.code, 0, "{}\n{log}", r.stderr);
        // The release of the desktop app's version, checked, in its own folder.
        assert!(
            log.contains("curl -fsSL --max-time 600 -o ")
                && log.contains("/releases/download/v2.5.1/opencode-linux-x64-baseline.tar.gz"),
            "{log}"
        );
        assert!(
            log.contains("/releases/download/v2.5.1/SHA256SUMS"),
            "{log}"
        );
        let bin = r.root.join("2.5.1").join("opencode");
        assert!(bin.is_file());
        // Version 1 goes, and the PATH's opencode is version 2.
        assert!(
            log.contains("npm uninstall -g --no-fund --no-audit opencode-ai\n"),
            "{log}"
        );
        assert_eq!(r.link.as_deref(), Some(bin.as_path()));
        // A server `opencode service start` left is stopped, with version 2, then the service
        // starts.
        assert!(log.contains("opencode-2.5.1 service stop\n"), "{log}");
        assert!(
            log.contains("sudo systemctl enable -q opencode-instabox\n"),
            "{log}"
        );
        assert!(
            log.contains("sudo systemctl start opencode-instabox\n"),
            "{log}"
        );
        assert!(
            !log.contains("systemctl restart opencode-instabox\n"),
            "{log}"
        );
        // It waits for the server, and says the version last.
        assert!(log.contains("curl -s -o /dev/null -w %{http_code} --max-time 2 http://127.0.0.1:49374/api/info\n"), "{log}");
        assert_eq!(r.stdout, "opencode v2.5.1\n");
        // The service, its start script and the probe, byte for byte.
        assert!(r.start.starts_with("#!/bin/bash -l\nexec "), "{}", r.start);
        assert!(
            r.start
                .ends_with("/usr-local-bin/opencode serve --service\n"),
            "{}",
            r.start
        );
        assert!(r.unit.contains("ExecStart="), "{}", r.unit);
        assert!(r.unit.contains("/.local/share/opencode-instabox/start\n"));
        assert!(r.unit.contains("WantedBy=multi-user.target"));
        assert_eq!(r.probe, PROBE.script);
        // The proxy for the published port, as its own service, restarted on its new version.
        assert_eq!(r.proxy, PROXY);
        assert!(
            r.proxy_unit
                .contains("/.local/share/opencode-instabox/proxy\n"),
            "{}",
            r.proxy_unit
        );
        assert!(r.proxy_unit.contains("ExecStart=/usr/bin/env python3 -I "));
        assert!(
            log.contains("sudo systemctl enable -q opencode-instabox-proxy\n"),
            "{log}"
        );
        assert!(
            log.contains("sudo systemctl restart opencode-instabox-proxy\n"),
            "{log}"
        );
    }

    #[cfg(unix)]
    #[test]
    fn a_running_server_at_the_desktop_version_stays_as_it_is() {
        let r = run_setup(Before {
            on_path: Some("2.5.1"),
            active: true,
            ..FRESH
        });
        let log = &r.log;
        assert_eq!(r.code, 0, "{}\n{log}", r.stderr);
        assert!(
            !log.contains("/releases/download/"),
            "nothing to download: {log}"
        );
        assert!(!log.contains("systemctl start"), "{log}");
        assert!(
            !log.contains("systemctl restart opencode-instabox\n"),
            "{log}"
        );
        assert!(!log.contains("service stop"), "{log}");
        assert!(!log.contains("npm uninstall"), "no version 1 here: {log}");
        // The probe still comes up to date.
        assert_eq!(r.probe, PROBE.script);
        assert_eq!(r.stdout, "opencode v2.5.1\n");
    }

    #[cfg(unix)]
    #[test]
    fn a_newer_version_2_on_the_sandbox_is_kept() {
        let r = run_setup(Before {
            on_path: Some("2.6.0"),
            active: true,
            ..FRESH
        });
        assert_eq!(r.code, 0, "{}\n{}", r.stderr, r.log);
        assert!(!r.log.contains("/releases/download/"), "{}", r.log);
        assert_eq!(
            r.link.as_deref(),
            Some(r.root.join("2.6.0").join("opencode").as_path())
        );
        assert!(
            !r.log.contains("systemctl restart opencode-instabox\n"),
            "{}",
            r.log
        );
        assert_eq!(r.stdout, "opencode v2.6.0\n");
    }

    #[cfg(unix)]
    #[test]
    fn an_older_idle_server_moves_to_the_desktop_version_and_restarts() {
        let r = run_setup(Before {
            on_path: Some("2.4.6"),
            active: true,
            ..FRESH
        });
        let log = &r.log;
        assert_eq!(r.code, 0, "{}\n{log}", r.stderr);
        assert!(log.contains("/releases/download/v2.5.1/"), "{log}");
        assert_eq!(
            r.link.as_deref(),
            Some(r.root.join("2.5.1").join("opencode").as_path())
        );
        assert!(
            log.contains("sudo systemctl restart opencode-instabox\n"),
            "{log}"
        );
        assert!(!log.contains("systemctl start"), "{log}");
        // The old version stays in its folder.
        assert!(r.root.join("2.4.6").join("opencode").is_file());
    }

    #[cfg(unix)]
    #[test]
    fn an_older_server_that_works_keeps_its_version_until_the_next_setup() {
        let r = run_setup(Before {
            on_path: Some("2.4.6"),
            active: true,
            busy: true,
            ..FRESH
        });
        let log = &r.log;
        assert_eq!(r.code, 0, "{}\n{log}", r.stderr);
        // The new version is ready in its folder, for the next setup.
        assert!(r.root.join("2.5.1").join("opencode").is_file());
        assert_eq!(
            r.link.as_deref(),
            Some(r.root.join("2.4.6").join("opencode").as_path())
        );
        assert!(
            !log.contains("systemctl restart opencode-instabox\n"),
            "{log}"
        );
        assert!(r.stderr.contains("stays at its version"), "{}", r.stderr);
        assert_eq!(r.stdout, "opencode v2.4.6\n");
    }

    #[cfg(unix)]
    #[test]
    fn a_working_server_that_instaade_did_not_start_fails_the_setup() {
        let r = run_setup(Before {
            busy: true,
            ..FRESH
        });
        assert_eq!(r.code, 1, "{}", r.log);
        assert!(
            r.stderr.contains("did not start works on a session"),
            "{}",
            r.stderr
        );
        assert!(!r.log.contains("systemctl start"), "{}", r.log);
        assert!(!r.log.contains("service stop"), "{}", r.log);
    }

    #[cfg(unix)]
    #[test]
    fn a_download_that_does_not_match_its_checksum_installs_nothing() {
        let r = run_setup(Before {
            bad_sum: true,
            ..FRESH
        });
        assert_eq!(r.code, 1, "{}", r.log);
        assert!(
            r.stderr
                .contains("OpenCode 2.5.1 did not match its checksum."),
            "{}",
            r.stderr
        );
        assert!(!r.root.join("2.5.1").exists());
        assert!(!r.log.contains("npm uninstall"), "{}", r.log);
        assert!(!r.log.contains("systemctl"), "{}", r.log);
        // Version 1 stays where it was.
        assert!(
            r.link
                .is_some_and(|l| l.ends_with("opencode-ai/bin/opencode"))
        );
    }

    #[cfg(unix)]
    #[test]
    fn a_sandbox_without_opencode_gets_the_desktop_version() {
        let r = run_setup(Before {
            on_path: None,
            ..FRESH
        });
        assert_eq!(r.code, 0, "{}\n{}", r.stderr, r.log);
        assert_eq!(
            r.link.as_deref(),
            Some(r.root.join("2.5.1").join("opencode").as_path())
        );
        assert_eq!(r.stdout, "opencode v2.5.1\n");
    }

    // ---- the proxy, run with python3 in front of a stand-in server ----

    #[test]
    fn the_proxy_is_python_and_ends_no_heredoc_early() {
        assert!(PROXY.starts_with("#!/usr/bin/env python3\n"));
        assert!(!PROXY.contains(PROBE_EOF));
        assert!(!PROXY.contains('\r'));
        const { assert!(PORT != SERVER_PORT) };
    }

    /// A stand-in server on 127.0.0.1 that answers each connection with `reply` once it has read
    /// the request head and `body_len` more bytes, and sends back the request it got.
    #[cfg(unix)]
    fn upstream(
        body_len: usize,
        reply: &'static [u8],
    ) -> (u16, std::sync::mpsc::Receiver<Vec<u8>>) {
        use std::io::{Read, Write};
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let (tx, rx) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            for s in listener.incoming().flatten() {
                let mut s = s;
                let mut got = Vec::new();
                let mut buf = [0u8; 4096];
                while !got.windows(4).any(|w| w == b"\r\n\r\n")
                    || got.len() - (got.windows(4).position(|w| w == b"\r\n\r\n").unwrap() + 4)
                        < body_len
                {
                    let n = s.read(&mut buf).unwrap_or(0);
                    if n == 0 {
                        break;
                    }
                    got.extend_from_slice(&buf[..n]);
                }
                let _ = s.write_all(reply);
                let _ = tx.send(got);
            }
        });
        (port, rx)
    }

    /// Starts the proxy in front of `server`, with `origin` recorded (None: no file), and waits
    /// until it listens. Killed on drop.
    #[cfg(unix)]
    struct Proxy {
        child: std::process::Child,
        port: u16,
        _dir: tempfile::TempDir,
    }

    #[cfg(unix)]
    impl Drop for Proxy {
        fn drop(&mut self) {
            let _ = self.child.kill();
            let _ = self.child.wait();
        }
    }

    #[cfg(unix)]
    fn proxy(python: &Path, server: u16, origin: Option<&str>) -> Proxy {
        let dir = tempfile::tempdir().unwrap();
        let script = dir.path().join("proxy");
        std::fs::write(&script, PROXY).unwrap();
        let file = dir.path().join("origin");
        if let Some(o) = origin {
            std::fs::write(&file, format!("{o}\n")).unwrap();
        }
        let port = std::net::TcpListener::bind("127.0.0.1:0")
            .unwrap()
            .local_addr()
            .unwrap()
            .port();
        let child = std::process::Command::new(python)
            .arg("-I")
            .arg(&script)
            .env_clear()
            .env("HOME", dir.path())
            .env("INSTABOX_OPENCODE_PROXY_PORT", port.to_string())
            .env("INSTABOX_OPENCODE_PORT", server.to_string())
            .env("INSTABOX_OPENCODE_ORIGIN", &file)
            .spawn()
            .unwrap();
        let p = Proxy {
            child,
            port,
            _dir: dir,
        };
        for _ in 0..100 {
            if std::net::TcpStream::connect(("127.0.0.1", port)).is_ok() {
                return p;
            }
            std::thread::sleep(Duration::from_millis(50));
        }
        panic!("the proxy did not listen");
    }

    /// Sends `request` through the proxy and returns what came back, until the proxy closed.
    #[cfg(unix)]
    fn send(port: u16, request: &[u8]) -> Vec<u8> {
        use std::io::{Read, Write};
        let mut s = std::net::TcpStream::connect(("127.0.0.1", port)).unwrap();
        s.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
        s.write_all(request).unwrap();
        let mut out = Vec::new();
        let _ = s.read_to_end(&mut out);
        out
    }

    const PUBLISHED: &str = "https://49375-abc.instabox.tech";

    #[cfg(unix)]
    fn head_of(got: &[u8]) -> String {
        let end = got.windows(4).position(|w| w == b"\r\n\r\n").unwrap();
        String::from_utf8_lossy(&got[..end]).into_owned()
    }

    #[cfg(unix)]
    #[test]
    fn the_proxy_names_the_published_origin_as_the_servers_own_and_no_other() {
        let Some(python) = python() else { return };
        let reply: &[u8] = b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\nConnection: close\r\n\r\nok";
        let (server, got) = upstream(2, reply);
        let p = proxy(&python, server, Some(PUBLISHED));
        let up = format!("127.0.0.1:{server}");
        let listen = p.port;
        let req = move |origin: &str| {
            format!(
                "POST /api/session HTTP/1.1\r\nHost: 127.0.0.1:{}\r\nOrigin: {origin}\r\nConnection: keep-alive\r\nKeep-Alive: timeout=5\r\nCookie: opencode_session_49374=x\r\nContent-Length: 2\r\n\r\n{{}}",
                listen
            )
        };
        // The published origin: OpenCode sees its own, at its own Host, for one request.
        assert!(send(p.port, req(PUBLISHED).as_bytes()).ends_with(b"\r\n\r\nok"));
        let r = got.recv_timeout(Duration::from_secs(5)).unwrap();
        let head = head_of(&r);
        assert!(head.starts_with("POST /api/session HTTP/1.1\r\n"), "{head}");
        assert!(head.contains(&format!("\r\nHost: {up}\r\n")), "{head}");
        assert!(
            head.contains(&format!("\r\nOrigin: http://{up}\r\n")),
            "{head}"
        );
        assert!(
            head.contains("\r\nCookie: opencode_session_49374=x\r\n"),
            "{head}"
        );
        assert!(head.ends_with("\r\nConnection: close"), "{head}");
        assert!(!head.to_lowercase().contains("keep-alive"), "{head}");
        assert_eq!(head.matches("Host:").count(), 1, "{head}");
        assert!(r.ends_with(b"\r\n\r\n{}"), "the body passes as it is");
        // Any other origin passes unchanged, so OpenCode refuses it as it does on its own: another
        // port of the same sandbox, a lookalike, the published origin over HTTP.
        for other in [
            "https://3774-abc.instabox.tech",
            "https://49375-abc.instabox.tech.evil.example",
            "http://49375-abc.instabox.tech",
            "https://49375-abc.instabox.tech:443",
        ] {
            send(p.port, req(other).as_bytes());
            let head = head_of(&got.recv_timeout(Duration::from_secs(5)).unwrap());
            assert!(head.contains(&format!("\r\nOrigin: {other}\r\n")), "{head}");
            assert!(head.contains(&format!("\r\nHost: {up}\r\n")), "{head}");
        }
        drop(p);
        // Without a recorded origin, none is changed.
        let p = proxy(&python, server, None);
        send(p.port, req(PUBLISHED).as_bytes());
        let head = head_of(&got.recv_timeout(Duration::from_secs(5)).unwrap());
        assert!(
            head.contains(&format!("\r\nOrigin: {PUBLISHED}\r\n")),
            "{head}"
        );
    }

    #[cfg(unix)]
    #[test]
    fn the_proxy_passes_an_upgrade_both_ways_and_answers_502_without_a_server() {
        let Some(python) = python() else { return };
        let reply: &[u8] = b"HTTP/1.1 101 Switching Protocols\r\nUpgrade: websocket\r\nConnection: Upgrade\r\n\r\nframe";
        let (server, got) = upstream(0, reply);
        let p = proxy(&python, server, Some(PUBLISHED));
        let out = send(
            p.port,
            format!("GET /api/pty/connect HTTP/1.1\r\nHost: x\r\nOrigin: {PUBLISHED}\r\nConnection: Upgrade\r\nUpgrade: websocket\r\n\r\n").as_bytes(),
        );
        assert!(
            out.ends_with(b"\r\n\r\nframe"),
            "{}",
            String::from_utf8_lossy(&out)
        );
        let head = head_of(&got.recv_timeout(Duration::from_secs(5)).unwrap());
        assert!(head.contains("\r\nConnection: Upgrade\r\n"), "{head}");
        assert!(!head.contains("Connection: close"), "{head}");
        assert!(head.contains("\r\nOrigin: http://127.0.0.1:"), "{head}");
        drop(p);
        let closed = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let gone = closed.local_addr().unwrap().port();
        drop(closed);
        let p = proxy(&python, gone, Some(PUBLISHED));
        let out = send(p.port, b"GET / HTTP/1.1\r\nHost: x\r\n\r\n");
        assert!(
            out.starts_with(b"HTTP/1.1 502 "),
            "{}",
            String::from_utf8_lossy(&out)
        );
    }

    // ---- the probe, run with python3 against a stand-in server ----

    #[cfg(unix)]
    fn python() -> Option<PathBuf> {
        let found = which::which("python3").ok();
        if found.is_none() {
            eprintln!("python3 not found: skipped");
        }
        found
    }

    /// A stand-in OpenCode server on 127.0.0.1 that wants the password `pw`, answers
    /// `/api/session/active` with `active`, and each session's permissions and forms from
    /// `waiting` (session id, "permission" or "form"). It records the paths it is asked.
    #[cfg(unix)]
    struct FakeServer {
        url: String,
        asked: std::sync::Arc<std::sync::Mutex<Vec<String>>>,
    }

    #[cfg(unix)]
    fn fake_server(active: serde_json::Value, waiting: &[(&str, &str)]) -> FakeServer {
        use std::io::{BufRead, BufReader, Write};
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        let asked = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
        let seen = asked.clone();
        let waiting: Vec<(String, String)> = waiting
            .iter()
            .map(|(s, k)| (s.to_string(), k.to_string()))
            .collect();
        std::thread::spawn(move || {
            for s in listener.incoming().flatten() {
                let mut reader = BufReader::new(s.try_clone().unwrap());
                let mut first = String::new();
                let _ = reader.read_line(&mut first);
                let path = first.split_whitespace().nth(1).unwrap_or("").to_string();
                let mut auth = String::new();
                loop {
                    let mut line = String::new();
                    if reader.read_line(&mut line).unwrap_or(0) == 0 || line == "\r\n" {
                        break;
                    }
                    if let Some(v) = line.strip_prefix("Authorization: ") {
                        auth = v.trim().to_string();
                    }
                }
                seen.lock().unwrap().push(path.clone());
                // Basic base64("opencode:pw").
                let (status, body) = if auth != "Basic b3BlbmNvZGU6cHc=" {
                    ("401 Unauthorized", String::new())
                } else if path == "/api/session/active" {
                    ("200 OK", serde_json::json!({ "data": active }).to_string())
                } else if path == "/moved" {
                    ("302 Found", String::new())
                } else {
                    let parts: Vec<&str> = path.split('/').collect();
                    let (sid, kind) = (parts.get(3).copied(), parts.get(4).copied());
                    let pending = waiting
                        .iter()
                        .any(|(s, k)| Some(s.as_str()) == sid && Some(k.as_str()) == kind);
                    let data = if pending {
                        serde_json::json!([{ "id": "per_1" }])
                    } else {
                        serde_json::json!([])
                    };
                    ("200 OK", serde_json::json!({ "data": data }).to_string())
                };
                let mut s = s;
                let _ = write!(
                    s,
                    "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nLocation: http://example.com/\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                );
            }
        });
        FakeServer { url, asked }
    }

    /// Runs the probe as the guest does (an empty environment but HOME, a short PATH and the
    /// registration path, tests only), with the registration `reg` (None: no file). Returns the
    /// exit code, stdout and stderr.
    #[cfg(unix)]
    fn run_probe(python: &Path, reg: Option<serde_json::Value>) -> (i32, String, String) {
        let home = tempfile::tempdir().unwrap();
        let probe = home.path().join("opencode-probe");
        std::fs::write(&probe, PROBE.script).unwrap();
        let state = home.path().join("service.json");
        if let Some(reg) = reg {
            std::fs::write(&state, reg.to_string()).unwrap();
        }
        let out = std::process::Command::new(python)
            .arg(&probe)
            .env_clear()
            .env("HOME", home.path())
            .env("PATH", "/usr/bin:/bin")
            .env("LANG", "C.UTF-8")
            .env("INSTABOX_OPENCODE_STATE", &state)
            .current_dir(home.path())
            .output()
            .unwrap();
        (
            out.status.code().unwrap_or(-1),
            String::from_utf8(out.stdout).unwrap(),
            String::from_utf8(out.stderr).unwrap(),
        )
    }

    /// The registration of a live server (this test's own process) at `url`.
    #[cfg(unix)]
    fn registered(url: &str, password: &str) -> serde_json::Value {
        serde_json::json!({"id": "x", "version": "2.5.1", "url": url,
            "pid": std::process::id(), "password": password})
    }

    /// The probe's answer, which must be one JSON line with `busy` and `reason`.
    #[cfg(unix)]
    fn answer(python: &Path, reg: Option<serde_json::Value>) -> (bool, String) {
        let (code, out, err) = run_probe(python, reg);
        assert_eq!(code, 0, "{err}");
        assert_eq!(out.lines().count(), 1, "{out}");
        let v: serde_json::Value = serde_json::from_str(out.trim()).unwrap();
        let parsed = crate::ade::parse_probe(&out);
        assert_eq!(v["busy"].as_bool(), Some(parsed.busy));
        (parsed.busy, parsed.reason)
    }

    #[cfg(unix)]
    #[test]
    fn the_probe_is_busy_only_while_a_session_works_and_not_while_it_waits_for_the_user() {
        let Some(python) = python() else { return };
        let running = |ids: &[&str]| {
            serde_json::Value::Object(
                ids.iter()
                    .map(|i| (i.to_string(), serde_json::json!({"type": "running"})))
                    .collect(),
            )
        };
        for (active, waiting, want) in [
            (running(&[]), vec![], (false, "no sessions working")),
            (
                running(&["ses_a"]),
                vec![],
                (true, "1 session working (running)"),
            ),
            // A pending permission request or question: it waits for the user.
            (
                running(&["ses_a"]),
                vec![("ses_a", "permission")],
                (false, "1 session waiting for the user"),
            ),
            (
                running(&["ses_a"]),
                vec![("ses_a", "form")],
                (false, "1 session waiting for the user"),
            ),
            (
                running(&["ses_a", "ses_b"]),
                vec![("ses_a", "permission")],
                (true, "1 session working (running)"),
            ),
            // A state this probe does not know is busy.
            (
                serde_json::json!({"ses_a": {"type": "compacting"}, "ses_b": {"type": "running"}}),
                vec![],
                (true, "2 sessions working (compacting,running)"),
            ),
        ] {
            let server = fake_server(active.clone(), &waiting);
            let (busy, reason) = answer(&python, Some(registered(&server.url, "pw")));
            assert_eq!((busy, reason.as_str()), want, "{active} {waiting:?}");
            // Permissions and forms are asked only for sessions that run.
            let asked = server.asked.lock().unwrap().clone();
            assert_eq!(asked[0], "/api/session/active");
            let n = active.as_object().unwrap().len();
            assert!(asked.len() <= 1 + 2 * n, "{asked:?}");
        }
    }

    #[cfg(unix)]
    #[test]
    fn the_probe_is_idle_without_a_live_server() {
        let Some(python) = python() else { return };
        assert_eq!(
            answer(&python, None),
            (false, "no opencode server".to_string())
        );
        // A registration whose process is gone.
        let mut gone = std::process::Command::new("/bin/sh")
            .arg("-c")
            .arg("exit 0")
            .spawn()
            .unwrap();
        let pid = gone.id();
        gone.wait().unwrap();
        let server = fake_server(serde_json::json!({"ses_a": {"type": "running"}}), &[]);
        let mut reg = registered(&server.url, "pw");
        reg["pid"] = pid.into();
        assert_eq!(
            answer(&python, Some(reg)),
            (false, "no opencode server".to_string())
        );
        assert!(server.asked.lock().unwrap().is_empty());
        // Registered and alive, but nothing answers at its address.
        let closed = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}", closed.local_addr().unwrap());
        drop(closed);
        assert_eq!(
            answer(&python, Some(registered(&url, "pw"))),
            (false, "opencode server does not answer".to_string())
        );
    }

    #[cfg(unix)]
    #[test]
    fn the_probe_sends_the_password_only_to_a_loopback_server() {
        let Some(python) = python() else { return };
        for url in [
            "http://example.com:49374",
            "https://127.0.0.1:49374",
            "http://127.0.0.1:49374/../x",
            "http://127.0.0.1.example.com:80",
        ] {
            let (code, out, err) = run_probe(&python, Some(registered(url, "pw")));
            assert_ne!(code, 0, "{url}");
            assert_eq!(out, "", "{url}");
            assert!(err.contains("not a loopback server"), "{url}: {err}");
        }
        // A wrong password fails the probe, without the password in what it says.
        let server = fake_server(serde_json::json!({}), &[]);
        let (code, out, err) = run_probe(&python, Some(registered(&server.url, "wrong-secret")));
        assert_ne!(code, 0);
        assert_eq!(out, "");
        assert!(err.contains("answered 401"), "{err}");
        assert!(!err.contains("wrong-secret"), "{err}");
    }
}
