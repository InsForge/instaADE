//! The ADEs (agentic development environments) the app sets up on a sandbox and opens from
//! this computer. Each ADE has its own module; `Ade` hands out its parts and `ALL` lists them.
//! The flows that use them (connect, sync, reinstall) are in `sandbox`.

/// The start of a terminal ADE's setup, for `concat!`. Its `on_path <file> <name>` lets an SSH
/// command find the file as `<name>`. On a Mac that is a launcher, which runs it in the desktop
/// session: only there can the agents in it read their logins in the Keychain. Its
/// `found <file> <name>` says whether the command is there, without running it: a launcher whose
/// file is gone is not, as a link that leads nowhere.
macro_rules! terminal_setup {
    () => {
        r##"set -eu
export PATH=/usr/local/bin:/usr/bin:/bin
found() { at="$(command -v "$2")" && { [ -x "$1" ] || ! grep -qF "run=\"$1\"" "$at"; }; }
on_path() {
  to="/usr/local/bin/$2"
  if [ "$(uname)" != Darwin ]; then sudo -n ln -sfn "$1" "$to"; return; fi
  sudo -n mkdir -p /usr/local/bin
  sudo -n rm -f "$to"
  { printf '#!/bin/sh\nrun="%s"\n' "$1"; cat <<'EOF'; } | sudo -n tee "$to" >/dev/null
export PATH="$HOME/.local/bin:$PATH"
[ "$(launchctl managername)" = Aqua ] || exec sudo -n launchctl asuser "$(id -u)" sudo -n -u "$(id -un)" -H "$run" "$@"
exec "$run" "$@"
EOF
  sudo -n chmod 0755 "$to"
}
"##
    };
}

pub mod amp;
pub mod cmux;
pub mod herdr;
pub mod herdr_desktop;
pub mod orca;
pub mod paradev;
pub mod paseo;
pub mod rex;
pub mod t3;

use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicBool;

use anyhow::Result;
use serde::{Deserialize, Serialize};

use crate::repos::RepoName;
use crate::ssh::Kind;

/// Every ADE the app knows, in the order the app lists them.
pub const ALL: &[Ade] = &[
    Ade::T3,
    Ade::Cmux,
    Ade::Orca,
    Ade::Paradev,
    Ade::Paseo,
    Ade::Herdr,
    Ade::Amp,
    Ade::Rex,
];

/// Exit code of every ADE's setup script when the ADE is busy and its update waits.
pub const SETUP_EXIT_BUSY: i32 = 3;

/// Where an ADE's setup puts its idle probe. instabox-guest-agent runs every file here.
pub const ACTIVITY_DIR: &str = "/usr/local/lib/instabox/activity.d";

/// An ADE. Its id (`t3`, `cmux`, `orca`, `paradev`, `paseo`, `herdr`, `amp`, `rex`) is its JSON form and an entry of a connected sandbox's mark.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Ade {
    #[default]
    T3,
    Cmux,
    Orca,
    Paradev,
    Paseo,
    Herdr,
    Amp,
    Rex,
}

/// A platform the desktop side of an ADE runs on.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Platform {
    MacOs,
    Windows,
    Linux,
}

impl Platform {
    /// This computer's platform.
    pub fn current() -> Option<Platform> {
        if cfg!(target_os = "macos") {
            Some(Platform::MacOs)
        } else if cfg!(windows) {
            Some(Platform::Windows)
        } else if cfg!(target_os = "linux") {
            Some(Platform::Linux)
        } else {
            None
        }
    }
}

/// How the app opens an ADE on a sandbox.
#[derive(Debug, Clone, Copy)]
pub enum Open {
    /// The desktop app pairs with a server on the sandbox.
    Pair(Pairing),
    /// The app opens a link, and the desktop app reaches the sandbox over SSH by itself.
    Link(Link),
    /// The app writes the sandbox as a host in the user's SSH config, which the desktop app
    /// imports (Orca) or the user adds by its address (Paseo), and starts the desktop app. The
    /// user connects the host there.
    SshHost(SshHost),
    /// The desktop app runs the sandbox as one of its hosts, which the user sets up in the app.
    Host(Host),
    /// The ADE runs on the sandbox, and the app opens the user's terminal with an SSH session
    /// that starts it there. Nothing of the ADE runs on this computer.
    Terminal(Terminal),
}

/// An ADE opened by a link. `prep` readies the sandbox before the first link (over exec, so
/// the sandbox must run); `link` builds the link from an SSH login of the sandbox. `running`
/// says whether the app runs on this computer now, any copy with its identifier, so Open can
/// tell whether macOS started the app with the link (`Core::open_link_in_app`).
#[derive(Debug, Clone, Copy)]
pub struct Link {
    pub prep: &'static str,
    pub link: fn(&SshLogin<'_>) -> String,
    pub running: fn() -> bool,
}

/// An ADE that reaches a sandbox through a host in the user's SSH config (`ssh_config`). The
/// user then connects or adds the host in the app, as the sandbox's next step says
/// (`app::NextStepView`, worded in `src/NextSteps.tsx`).
#[derive(Debug, Clone, Copy)]
pub struct SshHost {
    /// Asks the desktop app at the path what it knows of the host with the alias, when the
    /// app can be asked (Orca's CLI), so InstaADE can follow the user through the next step.
    /// It blocks for a moment and never touches the sandbox. None: the app cannot be asked
    /// (Paseo).
    pub watch: Option<fn(&Path, &str) -> HostSeen>,
    /// The address the user adds the host by in the app, from its alias (Paseo: `ssh://<alias>`).
    /// It holds no token, and the app copies it. None: the desktop app imports the host itself
    /// (Orca).
    pub address: Option<fn(&str) -> String>,
    /// Sets up on the sandbox what the desktop app reaches over the host (Paseo's daemon), or
    /// what InstaADE adds next to the part the desktop app brings (Orca's activity probe), given
    /// the desktop version. It runs at Install, before the mark. None: nothing to set up.
    pub setup: Option<fn(&str) -> String>,
    /// Has the desktop app show the sandbox's own session on the host, when its CLI can (Rex).
    /// Open asks it once the app started, and never waits for it. None: the app shows the host
    /// as it likes (Orca, Paseo).
    pub session: Option<ShowSession>,
}

/// Has the CLI in the desktop app at the path show the sandbox's session in the app, on the
/// host the app keeps for the address, found by the sandbox's name or made (`SshHost::session`).
/// The last: the token in the sandbox's SSH login, only to keep it out of what it says. It
/// blocks for up to 90 seconds.
pub type ShowSession = fn(&Path, &str, &str, &str) -> SessionShown;

/// What an SSH host ADE's app did when asked to show the sandbox's session (`SshHost::session`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SessionShown {
    /// It did not try, for the reason given (for the log): no CLI, or the app does not answer.
    NotTried(&'static str),
    /// The app takes no requests from its CLI until the user allows them (Rex's Remote
    /// Control).
    NotAllowed,
    /// The app does not list the host: it shows its own form to add one.
    AddHost,
    /// The app shows the session. `created`: the CLI made it just now.
    Shown { created: bool },
    /// A step failed. Why, in a form that holds no secret.
    Failed(String),
}

/// What an ADE's desktop app says about a host InstaADE wrote (`SshHost::watch`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum HostSeen {
    /// The app cannot be asked: no CLI here, it does not know the command, fails it, takes too
    /// long, or answers in a form InstaADE does not know.
    CannotSay,
    /// The app does not answer yet: it does not run, or it still starts.
    NotRunning,
    /// The app runs and does not list the host.
    NotListed,
    /// The app lists the host and has no SSH connection to it.
    Listed,
    /// The app has an SSH connection to the host. It may still set up its own server there.
    Connected,
    /// The app has an SSH connection to the host and a project ready on it: every step is done.
    Ready,
}

/// An ADE that runs the sandbox as one of its hosts (Paradev). The desktop app sets the host
/// up over SSH by itself. When its CLI can (`add`), InstaADE has it add the host. Else the user
/// does it: the app copies `ssh_address`, opens `setup_link` and shows the sandbox's next step.
/// `script` reads on the sandbox whether the host runs and its machine id, and `state` parses
/// that. Once the host runs, `session` opens the sandbox's own session on it when the CLI can,
/// else `link` opens the sandbox from its machine id.
#[derive(Debug, Clone, Copy)]
pub struct Host {
    pub script: &'static str,
    pub state: fn(&str) -> HostState,
    pub setup_link: &'static str,
    pub ssh_address: fn(&SshLogin<'_>) -> String,
    pub link: fn(&str) -> String,
    /// The app's id of the host, from its machine id.
    pub host_id: fn(&str) -> String,
    /// None: the app cannot add a host by itself.
    pub add: Option<AddHost>,
    /// None: the app has no sessions.
    pub session: Option<OpenSession>,
    /// None: the app's CLI cannot add a repo to the host as a project.
    pub projects: Option<Projects>,
}

/// What a host ADE's CLI can do with a GitHub repo on the host (Paradev's projects).
#[derive(Debug, Clone, Copy)]
pub struct Projects {
    /// Runs the CLI in the desktop app at the path, for the repo on the host with the id. It
    /// blocks for up to minutes, and kills the CLI once the flag is set.
    pub run: fn(&Path, &str, &RepoName, ProjectAsk, &AtomicBool) -> Project,
    /// The link that opens the app on the project with the id, on the host with the id. None
    /// for an id not in the form the CLI gives.
    pub link: fn(&str, &str) -> Option<String>,
    /// Whether the CLI in the desktop app at the path can bring a repo to a host now: it has
    /// the commands and is signed in. Err: why not, for the log. It only reads, for seconds.
    pub ready: fn(&Path) -> Result<(), &'static str>,
}

/// What InstaADE asks a host ADE's CLI to do with a repo (`Projects::run`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ProjectAsk {
    /// Find the host's project of the repo. It only reads.
    Find,
    /// Clone the repo into its folder on the sandbox (`RepoName::folder`) as a new project.
    Clone,
    /// The repo is in its folder on the sandbox already: make that folder a project.
    Import,
}

/// What a host ADE's CLI did with a repo (`Projects::run`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Project {
    /// It did not try, for the reason given: no CLI, one without projects, or one that is not
    /// signed in. Nothing reached the host.
    NotTried(&'static str),
    /// `ProjectAsk::Find`: the host has no project of the repo.
    Missing,
    /// The project's id, checked to be in the form the CLI gives.
    Ready(String),
    /// It failed or ran past its limit. Why, in a form that holds no secret.
    Failed(String),
    /// The user cancelled, and the CLI was killed. The host may finish what it started.
    Stopped,
}

/// Has the CLI in the desktop app at the path add the sandbox as a host over the SSH login,
/// named by its title (`Host::add`). It calls the last argument right before it reaches the
/// sandbox. It blocks for minutes.
pub type AddHost = fn(&Path, &SshLogin<'_>, &dyn Fn()) -> HostAdded;

/// Has the CLI in the desktop app at the path find the sandbox's session on the host with the
/// id, by the sandbox's name, or make one (`Host::session`). It blocks for seconds.
pub type OpenSession = fn(&Path, &str, &str) -> HostSession;

/// What a host ADE's CLI did when asked for the sandbox's session (`Host::session`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum HostSession {
    /// It did not try, for the reason given (for the log): no CLI, one without sessions, or
    /// one that is not signed in. Nothing reached the host.
    NotTried(&'static str),
    /// The link that opens the session in the app. `created`: the CLI made it just now.
    Ready { link: String, created: bool },
    /// The host cannot make the session: git on the sandbox has no name or email.
    NoGitIdentity,
    /// Listing or making it failed. Why, in a form that holds no secret.
    Failed(String),
}

/// What a host ADE's CLI did when asked to add the sandbox as a host (`Host::add`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum HostAdded {
    /// It did not try, for the reason given (for the log): no CLI, one that cannot add a host,
    /// or one that is not signed in. Nothing reached the sandbox.
    NotTried(&'static str),
    /// The CLI says it added the host.
    Added,
    /// The CLI tried and failed, or ran past its time limit. Why, in a form that holds no
    /// token.
    Failed(String),
}

/// An ADE that runs on the sandbox in a terminal (Herdr, Amp). `command` is what the SSH session
/// runs there.
#[derive(Debug, Clone, Copy)]
pub struct Terminal {
    pub command: &'static str,
    /// The ADE's own desktop app (Herdr Desktop). When it is on this computer, Open uses it
    /// instead of the terminal, and the terminal stays one click away. None: the terminal only.
    pub app: Option<TerminalApp>,
}

/// A terminal ADE's own desktop app (Herdr Desktop). It reaches the sandbox through a host
/// InstaADE writes in the user's SSH config, which its CLI adds as one of its machines, and
/// shows the sandbox in a space of its window.
#[derive(Debug, Clone, Copy)]
pub struct TerminalApp {
    pub name: &'static str,
    /// Where the app is, if a copy with its identifier is installed, whether or not it passes
    /// `verify`. None: not installed, so the ADE opens in the terminal.
    pub locate: fn() -> Option<PathBuf>,
    /// True when the app at the path is the real one. Blocks for a moment.
    pub verify: fn(&Path) -> bool,
    /// The version of the app at the path.
    pub version: fn(&Path) -> Result<String>,
    /// Has the app's CLI add the sandbox's SSH host as one of its machines, unless it has it.
    /// Blocks for up to minutes.
    pub add: fn(&Path, &MachineLogin<'_>) -> MachineAdded,
    /// Shows the machine with the name in the app at the path, in its space with the title,
    /// found or made. The last argument is the token in the sandbox's SSH host, only to keep
    /// it out of an error. Blocks for up to a minute.
    pub show: fn(&Path, &str, &str, &str) -> MachineShown,
}

/// The sandbox's SSH host, as a terminal ADE's app adds it as a machine (`TerminalApp::add`).
#[derive(Debug, Clone, Copy)]
pub struct MachineLogin<'a> {
    /// The host's alias in the user's SSH config. The host holds the token.
    pub alias: &'a str,
    /// The name to give the machine: the sandbox's.
    pub name: &'a str,
    /// The token in the host, only to keep it out of an error.
    pub secret: &'a str,
}

/// What a terminal ADE's app did when asked to add the sandbox as a machine
/// (`TerminalApp::add`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MachineAdded {
    /// The CLI that adds machines (herdr-core) is not on this computer. The app offers to
    /// install it.
    NoCore,
    /// The app has the sandbox as the machine with this name.
    Ready(String),
    /// It failed or ran past its limit. Why, in a form that holds no token.
    Failed(String),
}

/// What a terminal ADE's app did when asked to show the machine (`TerminalApp::show`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MachineShown {
    /// The app shows the machine's space. `made`: it made the space just now.
    Shown { made: bool },
    /// Why it does not, after its tries.
    Failed(String),
}

/// What a host ADE's `script` found on the sandbox.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HostState {
    /// The host runs, so its setup is done.
    pub running: bool,
    /// The machine id the host is known by; None when it is missing or not valid.
    pub machine_id: Option<String>,
}

/// What a link needs to reach a sandbox: the SSH gateway, a token as the user, and a title.
#[derive(Debug, Clone, Copy)]
pub struct SshLogin<'a> {
    pub host: &'a str,
    pub port: u16,
    pub user: &'a str,
    pub title: &'a str,
}

/// A pairing. `script` prints a one-time code on the sandbox and `code` reads it; `link`
/// turns the URL of the published `port` and the code into a link that pairs the desktop
/// app.
#[derive(Debug, Clone, Copy)]
pub struct Pairing {
    pub script: &'static str,
    pub port: u16,
    pub code: fn(&str) -> Option<String>,
    pub link: fn(&str, &str) -> String,
}

/// The idle probe an ADE's setup installs as `ACTIVITY_DIR/<name>`. It prints one JSON
/// line, `{"busy": true}` or `{"busy": false}`, so the sandbox sleeps only when the ADE is
/// idle.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Probe {
    pub name: &'static str,
    pub script: &'static str,
}

impl Probe {
    /// The command that runs the probe on the sandbox.
    pub fn path(&self) -> String {
        format!("{ACTIVITY_DIR}/{}", self.name)
    }
}

/// A probe that Open installs or updates on the sandbox in the background, for an ADE whose
/// Open runs nothing there (`Ade::probe_on_open`). The setup installs it too.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct OpenProbe {
    pub probe: Probe,
    /// Shell that runs first, as the user (Paseo links its CLI for the probe). Empty: none.
    pub prep: &'static str,
}

const OPEN_PROBE_EOF: &str = "INSTABOX_PROBE_EOF";

impl OpenProbe {
    /// Runs `prep`, then writes the probe to a staged file and installs it with mode 0755,
    /// unless the one in place has the same content and mode.
    pub fn script(&self) -> String {
        assert!(
            !self.probe.script.contains(OPEN_PROBE_EOF),
            "{OPEN_PROBE_EOF} is in the probe"
        );
        let probe = self
            .probe
            .script
            .strip_suffix('\n')
            .unwrap_or(self.probe.script);
        let prep = match self.prep.strip_suffix('\n').unwrap_or(self.prep) {
            "" => String::new(),
            p => format!("{p}\n"),
        };
        format!(
            "set -eu\n{prep}probe={path}\nnew=$(mktemp)\ntrap 'rm -f \"$new\"' EXIT\n\
             cat > \"$new\" <<'{OPEN_PROBE_EOF}'\n{probe}\n{OPEN_PROBE_EOF}\n\
             if cmp -s \"$new\" \"$probe\" && [ -n \"$(find \"$probe\" -perm 755)\" ]; then exit 0; fi\n\
             sudo -n install -d -m 0755 {ACTIVITY_DIR}\n\
             sudo -n install -m 0755 \"$new\" \"$probe\"\n",
            path = self.probe.path(),
        )
    }

    /// Names `script`: the first 16 hex digits of its SHA-256. A new probe or prep gives a
    /// new hash, which Open installs again.
    pub fn hash(&self) -> String {
        let digest = ring::digest::digest(&ring::digest::SHA256, self.script().as_bytes());
        digest.as_ref()[..8]
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect()
    }
}

impl Ade {
    /// The ADE with this id, if the app knows it.
    pub fn from_id(id: &str) -> Option<Ade> {
        ALL.iter().copied().find(|a| a.id() == id)
    }

    pub fn id(self) -> &'static str {
        match self {
            Ade::T3 => t3::ID,
            Ade::Cmux => cmux::ID,
            Ade::Orca => orca::ID,
            Ade::Paradev => paradev::ID,
            Ade::Paseo => paseo::ID,
            Ade::Herdr => herdr::ID,
            Ade::Amp => amp::ID,
            Ade::Rex => rex::ID,
        }
    }

    /// The desktop app's name, such as "T3 Code".
    pub fn name(self) -> &'static str {
        match self {
            Ade::T3 => t3::NAME,
            Ade::Cmux => cmux::NAME,
            Ade::Orca => orca::NAME,
            Ade::Paradev => paradev::NAME,
            Ade::Paseo => paseo::NAME,
            Ade::Herdr => herdr::NAME,
            Ade::Amp => amp::NAME,
            Ade::Rex => rex::NAME,
        }
    }

    /// The short name for what runs on the sandbox, such as "T3".
    pub fn short_name(self) -> &'static str {
        match self {
            Ade::T3 => t3::SHORT_NAME,
            Ade::Cmux => cmux::SHORT_NAME,
            Ade::Orca => orca::SHORT_NAME,
            Ade::Paradev => paradev::SHORT_NAME,
            Ade::Paseo => paseo::SHORT_NAME,
            Ade::Herdr => herdr::SHORT_NAME,
            Ade::Amp => amp::SHORT_NAME,
            Ade::Rex => rex::SHORT_NAME,
        }
    }

    pub fn platforms(self) -> &'static [Platform] {
        match self {
            Ade::T3 => t3::PLATFORMS,
            Ade::Cmux => cmux::PLATFORMS,
            Ade::Orca => orca::PLATFORMS,
            Ade::Paradev => paradev::PLATFORMS,
            Ade::Paseo => paseo::PLATFORMS,
            Ade::Herdr => herdr::PLATFORMS,
            Ade::Amp => amp::PLATFORMS,
            Ade::Rex => rex::PLATFORMS,
        }
    }

    /// True when the desktop app runs on this computer: on its platform and, for Rex, on this
    /// Mac's chip and macOS version.
    pub fn runs_here(self) -> bool {
        Platform::current().is_some_and(|p| self.platforms().contains(&p))
            && (self != Ade::Rex || rex::this_mac_runs_rex())
    }

    /// Where to get the desktop app.
    pub fn download_url(self) -> &'static str {
        match self {
            Ade::T3 => t3::DOWNLOAD_URL,
            Ade::Cmux => cmux::DOWNLOAD_URL,
            Ade::Orca => orca::DOWNLOAD_URL,
            Ade::Paradev => paradev::DOWNLOAD_URL,
            Ade::Paseo => paseo::DOWNLOAD_URL,
            Ade::Herdr => herdr::DOWNLOAD_URL,
            Ade::Amp => amp::DOWNLOAD_URL,
            Ade::Rex => rex::DOWNLOAD_URL,
        }
    }

    /// The scheme of the desktop app's links, which the app may open.
    pub fn url_scheme(self) -> &'static str {
        match self {
            Ade::T3 => t3::URL_SCHEME,
            Ade::Cmux => cmux::URL_SCHEME,
            Ade::Orca => orca::URL_SCHEME,
            Ade::Paradev => paradev::URL_SCHEME,
            Ade::Paseo => paseo::URL_SCHEME,
            Ade::Herdr => herdr::URL_SCHEME,
            Ade::Amp => amp::URL_SCHEME,
            Ade::Rex => rex::URL_SCHEME,
        }
    }

    // ---- this computer ----

    /// Where the desktop app is, if it is installed: T3's CLI, or the app of cmux, Orca, Paradev,
    /// Paseo or Rex; for Herdr and Amp, the OpenSSH client.
    pub fn locate(self) -> Option<PathBuf> {
        match self {
            Ade::T3 => t3::locate(),
            Ade::Cmux => cmux::locate(),
            Ade::Orca => orca::locate(),
            Ade::Paradev => paradev::locate(),
            Ade::Paseo => paseo::locate(),
            Ade::Herdr => herdr::locate(),
            Ade::Amp => amp::locate(),
            Ade::Rex => rex::locate(),
        }
    }

    /// The version of the desktop app at `path` (what `locate` found). Gives up after a few
    /// seconds.
    pub fn local_version(self, path: &Path) -> Result<String> {
        match self {
            Ade::T3 => t3::version(path),
            Ade::Cmux => cmux::version(path),
            Ade::Orca => orca::version(path),
            Ade::Paradev => paradev::version(path),
            Ade::Paseo => paseo::version(path),
            Ade::Herdr => herdr::version(path),
            Ade::Amp => amp::version(path),
            Ade::Rex => rex::version(path),
        }
    }

    /// True when the app at `path` is the ADE's own, checked again right before the app hands
    /// it a secret. cmux: its bundle identifier and signature (an SSH token goes into its
    /// link). T3: the app gets no token from a link, so the path `locate` found stands. Orca:
    /// on macOS its identifier and signature, as the app InstaADE starts. Paradev: its
    /// identifier and signature (it gets the sandbox's SSH address with a token). Paseo and
    /// Rex: as Orca (they read the sandbox's host with its token). Herdr and Amp: no app gets the
    /// token, only the OpenSSH client in the user's terminal, as with Open in Terminal. Herdr
    /// Desktop is checked on its own (`TerminalApp::verify`), and herdr-core, which reads the
    /// host, by its signature at the start of each step of its CLI (`herdr_desktop`).
    /// Blocks for a few seconds, so run it off the async runtime.
    pub fn verify(self, path: &Path) -> bool {
        match self {
            Ade::T3 => true,
            Ade::Cmux => cmux::verify(path),
            Ade::Orca => orca::verify(path),
            Ade::Paradev => paradev::verify(path),
            Ade::Paseo => paseo::verify(path),
            Ade::Herdr => true,
            Ade::Amp => true,
            Ade::Rex => rex::verify(path),
        }
    }

    /// What the app says when `locate` finds nothing: the desktop app is not installed, or for
    /// Herdr and Amp, the OpenSSH client.
    pub fn missing(self) -> String {
        match self {
            Ade::Herdr => herdr::MISSING.to_string(),
            Ade::Amp => amp::MISSING.to_string(),
            _ => format!("{} is not installed. Install it first.", self.name()),
        }
    }

    /// The version of the desktop app on this computer; None when it is not found or does not
    /// answer. It blocks, so run it off the async runtime.
    pub fn detect(self) -> Option<String> {
        let cli = self.locate()?;
        self.local_version(&cli).ok()
    }

    /// Reads a version from the output of `version_script`, here or on a sandbox. None for an
    /// ADE that installs nothing on the sandbox.
    pub fn parse_version(self, out: &str) -> Option<String> {
        match self {
            Ade::T3 => t3::parse_version(out),
            Ade::Cmux => None,
            Ade::Orca => None,
            Ade::Paradev => None,
            Ade::Paseo => None,
            Ade::Herdr => herdr::parse_version(out),
            Ade::Amp => amp::parse_version(out),
            Ade::Rex => None,
        }
    }

    /// True when the sandbox must run the same version as the desktop app. The app then
    /// installs that version and brings connected sandboxes along when it changes.
    pub fn pins_local_version(self) -> bool {
        match self {
            Ade::T3 => true,
            Ade::Cmux => false,
            Ade::Orca => false,
            Ade::Paradev => false,
            Ade::Paseo => false,
            Ade::Herdr => false,
            Ade::Amp => false,
            Ade::Rex => false,
        }
    }

    // ---- the sandbox ----

    /// Prints the ADE's version on the sandbox, or nothing when it is not installed. None for
    /// an ADE that installs nothing there (cmux uploads its own remote part, Paradev's app
    /// installs its host), or keeps the version the sandbox has (Paseo, whose app and daemon
    /// work across versions).
    pub fn version_script(self) -> Option<&'static str> {
        match self {
            Ade::T3 => Some(t3::VERSION_SCRIPT),
            Ade::Cmux => None,
            Ade::Orca => None,
            Ade::Paradev => None,
            Ade::Paseo => None,
            Ade::Herdr => Some(herdr::VERSION_SCRIPT),
            Ade::Amp => Some(amp::VERSION_SCRIPT),
            Ade::Rex => None,
        }
    }

    /// Sets the ADE up on the sandbox. T3 installs `version` with its probe and starts it; it
    /// exits `SETUP_EXIT_BUSY` when the ADE is busy and the update waits. cmux runs its prep
    /// command, and `version` does not apply. Paradev's app sets its host up itself: this only
    /// reads whether the host runs. Paseo installs its CLI at `version` when the sandbox has
    /// none, runs its daemon as a service and installs its probe (`SshHost::setup`). Rex is
    /// installed when the sandbox lacks it, at the newest release of its channel, and its server
    /// set up to start at boot (`SshHost::setup`). Herdr and Amp are installed when the sandbox
    /// lacks them, at their latest release, and their version printed.
    pub fn setup_script(self, version: &str) -> String {
        match self {
            Ade::T3 => t3::setup_script(version),
            Ade::Cmux => cmux::PREP_SCRIPT.to_string(),
            Ade::Orca => orca::setup_script(version),
            Ade::Paradev => paradev::HOST_SCRIPT.to_string(),
            Ade::Paseo => paseo::setup_script(version),
            Ade::Herdr => herdr::SETUP_SCRIPT.to_string(),
            Ade::Amp => amp::SETUP_SCRIPT.to_string(),
            Ade::Rex => rex::setup_script(version),
        }
    }

    /// Brings the ADE's service on the sandbox to this build's setup without changing its
    /// version, for a sandbox at the right version whose setup is older (`setup_current`). It
    /// exits `SETUP_EXIT_BUSY` when the ADE is busy and its restart waits. None: the app runs
    /// no service there.
    pub fn refresh_script(self) -> Option<String> {
        match self {
            Ade::T3 => Some(t3::refresh_script()),
            Ade::Cmux => None,
            Ade::Orca => None,
            Ade::Paradev => None,
            Ade::Paseo => None,
            Ade::Herdr => None,
            Ade::Amp => None,
            Ade::Rex => None,
        }
    }

    /// True when the output of `version_script` shows the sandbox runs this build's setup.
    /// Always true for an ADE without `refresh_script`.
    pub fn setup_current(self, version_output: &str) -> bool {
        match self {
            Ade::T3 => t3::setup_current(version_output),
            Ade::Cmux => true,
            Ade::Orca => true,
            Ade::Paradev => true,
            Ade::Paseo => true,
            Ade::Herdr => true,
            Ade::Amp => true,
            Ade::Rex => true,
        }
    }

    /// True when a pairing of the desktop app at `desktop` with the ADE at `server` on the
    /// sandbox works only once the sandbox runs this build's setup (T3 with DPoP on both sides).
    pub fn pairing_needs_setup(self, desktop: &str, server: Option<&str>) -> bool {
        match self {
            Ade::T3 => t3::pairs_with_dpop(desktop, server),
            Ade::Cmux => false,
            Ade::Orca => false,
            Ade::Paradev => false,
            Ade::Paseo => false,
            Ade::Herdr => false,
            Ade::Amp => false,
            Ade::Rex => false,
        }
    }

    /// Stops the ADE's service before a reinstall. None: no service runs on the sandbox.
    pub fn stop_script(self) -> Option<&'static str> {
        match self {
            Ade::T3 => Some(t3::STOP_SCRIPT),
            Ade::Cmux => None,
            Ade::Orca => None,
            Ade::Paradev => None,
            Ade::Paseo => None,
            Ade::Herdr => None,
            Ade::Amp => None,
            Ade::Rex => None,
        }
    }

    /// The idle probe the setup installs. None: the ADE has none, and the sandbox sleeps by
    /// its terminals and CPU, as it does without an ADE.
    pub fn probe(self) -> Option<Probe> {
        match self {
            Ade::T3 => Some(t3::PROBE),
            Ade::Cmux => None,
            Ade::Orca => Some(orca::PROBE),
            Ade::Paradev => None,
            Ade::Paseo => Some(paseo::PROBE),
            Ade::Herdr => None,
            Ade::Amp => None,
            Ade::Rex => None,
        }
    }

    /// The probe Open installs or updates in the background, for an ADE that has a probe and
    /// whose Open runs nothing on the sandbox. None: Open leaves the probe to the setup (T3's
    /// Open syncs its setup, probe included) or the ADE has none.
    pub fn probe_on_open(self) -> Option<OpenProbe> {
        match self {
            Ade::T3 => None,
            Ade::Cmux => None,
            Ade::Orca => Some(orca::OPEN_PROBE),
            Ade::Paradev => None,
            Ade::Paseo => Some(paseo::OPEN_PROBE),
            Ade::Herdr => None,
            Ade::Amp => None,
            Ade::Rex => None,
        }
    }

    /// True when the user runs agents such as Claude Code in a terminal on the sandbox through
    /// the ADE, so their first-run setup shows there. T3 and Paseo run the agents themselves.
    /// Amp's terminal runs Amp, its own agent, and no shell.
    pub fn agents_in_terminal(self) -> bool {
        match self {
            Ade::T3 => false,
            Ade::Cmux => true,
            Ade::Orca => true,
            Ade::Paradev => true,
            Ade::Paseo => false,
            Ade::Herdr => true,
            Ade::Amp => false,
            Ade::Rex => true,
        }
    }

    /// True when the ADE can be set up again in place (Reinstall): it installs a version, a
    /// service to stop and a probe that says when it is idle.
    pub fn reinstalls(self) -> bool {
        self.version_script().is_some() && self.stop_script().is_some() && self.probe().is_some()
    }

    pub fn open(self) -> Open {
        match self {
            Ade::T3 => Open::Pair(t3::PAIRING),
            Ade::Cmux => Open::Link(cmux::LINK),
            Ade::Orca => Open::SshHost(orca::SSH_HOST),
            Ade::Paradev => Open::Host(paradev::HOST),
            Ade::Paseo => Open::SshHost(paseo::SSH_HOST),
            Ade::Herdr => Open::Terminal(herdr::TERMINAL),
            Ade::Amp => Open::Terminal(amp::TERMINAL),
            Ade::Rex => Open::SshHost(rex::SSH_HOST),
        }
    }

    /// Which SSH token of the sandbox the ADE gets. Background for an app that stays connected
    /// on its own and sends heartbeats (cmux, Orca, Paseo, Rex), so an idle app does not keep the
    /// sandbox awake. Ordinary for a login the user starts in a terminal (Herdr, Amp) and for
    /// Paradev, whose host reaches Paradev through its relay and uses the SSH address only to
    /// be set up. None: the ADE pairs and gets no token (T3). A terminal ADE's own app (Herdr
    /// Desktop) stays connected by itself, so its SSH host gets the background token.
    pub fn ssh_token(self) -> Option<Kind> {
        match self {
            Ade::T3 => None,
            Ade::Cmux => Some(Kind::Background),
            Ade::Orca => Some(Kind::Background),
            Ade::Paradev => Some(Kind::Ordinary),
            Ade::Paseo => Some(Kind::Background),
            Ade::Herdr => Some(Kind::Ordinary),
            Ade::Amp => Some(Kind::Ordinary),
            Ade::Rex => Some(Kind::Background),
        }
    }

    /// The terminal ADE's own desktop app, which opens it in place of the terminal when it is
    /// on this computer (Herdr Desktop). None for every other ADE.
    pub fn terminal_app(self) -> Option<TerminalApp> {
        match self.open() {
            Open::Terminal(t) => t.app,
            _ => None,
        }
    }

    /// The sandbox port the app publishes for the ADE, if any.
    pub fn port(self) -> Option<u16> {
        match self.open() {
            Open::Pair(p) => Some(p.port),
            Open::Link(_) => None,
            Open::SshHost(_) => None,
            Open::Host(_) => None,
            Open::Terminal(_) => None,
        }
    }
}

/// The ADEs whose desktop app runs on this computer.
pub fn local() -> Vec<Ade> {
    ALL.iter().copied().filter(|a| a.runs_here()).collect()
}

/// Of the apps at `paths`, the one with the newest `version` that `verify` accepts, so that with
/// several copies installed the app finds, shows and opens the newest. An app whose version does
/// not read comes last, and of two with the same version the one first in `paths` wins. The
/// newest is checked first, so `verify` runs only until one passes.
pub fn newest_app(
    paths: impl IntoIterator<Item = PathBuf>,
    version: impl Fn(&Path) -> Option<String>,
    verify: impl Fn(&Path) -> bool,
) -> Option<PathBuf> {
    let mut found: Vec<_> = paths
        .into_iter()
        .map(|p| (version(&p).as_deref().and_then(version_order), p))
        .collect();
    // A stable sort, newest first: the same version keeps the order of `paths`.
    found.sort_by(|a, b| b.0.cmp(&a.0));
    found.into_iter().map(|(_, p)| p).find(|p| verify(p))
}

/// How an app's version sorts, by semver precedence: its numbers, then its pre-release as
/// `semver::Prerelease` orders it (numeric identifiers as numbers, others as text, a release
/// after its pre-releases). So `2.0.12` > `2.0.11`, `0.65.2.2` > `0.65.2` (cmux has four numbers),
/// `2.1.0-beta.10` > `2.1.0-beta.2` and `2.1.0` > `2.1.0-rc.1`. Build metadata does not count.
/// None when the numbers are not all digits or the pre-release is not valid semver.
fn version_order(v: &str) -> Option<(Vec<u64>, semver::Prerelease)> {
    let v = v.split('+').next().unwrap_or_default();
    let (numbers, pre) = match v.split_once('-') {
        Some((n, p)) => (
            n,
            semver::Prerelease::new(p).ok().filter(|p| !p.is_empty())?,
        ),
        None => (v, semver::Prerelease::EMPTY),
    };
    let numbers = numbers
        .split('.')
        .map(|n| n.parse().ok())
        .collect::<Option<Vec<u64>>>()?;
    Some((numbers, pre))
}

#[derive(Debug, PartialEq, Eq)]
pub struct ProbeAnswer {
    pub busy: bool,
    pub reason: String,
}

#[derive(Deserialize)]
struct RawProbe {
    busy: bool,
    #[serde(default)]
    reason: String,
}

/// Parse the probe's JSON line. Anything unparsable counts as busy.
pub fn parse_probe(stdout: &str) -> ProbeAnswer {
    stdout
        .lines()
        .rev()
        .find_map(|l| serde_json::from_str::<RawProbe>(l.trim()).ok())
        .map(|p| ProbeAnswer {
            busy: p.busy,
            reason: p.reason,
        })
        .unwrap_or_else(|| ProbeAnswer {
            busy: true,
            reason: "probe answer unreadable".to_string(),
        })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_registry_lists_t3_then_cmux_by_their_ids() {
        assert_eq!(
            ALL,
            &[
                Ade::T3,
                Ade::Cmux,
                Ade::Orca,
                Ade::Paradev,
                Ade::Paseo,
                Ade::Herdr,
                Ade::Amp,
                Ade::Rex
            ]
        );
        assert_eq!(Ade::default(), Ade::T3);
        assert_eq!(Ade::from_id("t3"), Some(Ade::T3));
        assert_eq!(Ade::from_id("cmux"), Some(Ade::Cmux));
        assert_eq!(Ade::from_id("orca"), Some(Ade::Orca));
        assert_eq!(Ade::from_id("paradev"), Some(Ade::Paradev));
        assert_eq!(Ade::from_id("paseo"), Some(Ade::Paseo));
        assert_eq!(Ade::from_id("herdr"), Some(Ade::Herdr));
        assert_eq!(Ade::from_id("amp"), Some(Ade::Amp));
        assert_eq!(Ade::from_id("rex"), Some(Ade::Rex));
        assert_eq!(Ade::from_id("superset"), None, "one entry, by its new name");
        assert_eq!(Ade::from_id("other"), None);
        assert_eq!(Ade::from_id(""), None);
    }

    #[test]
    fn ids_are_unique_and_match_the_json_form() {
        for (i, a) in ALL.iter().enumerate() {
            assert_eq!(
                serde_json::to_value(a).unwrap(),
                serde_json::json!(a.id()),
                "{a:?}"
            );
            assert_eq!(
                serde_json::from_value::<Ade>(serde_json::json!(a.id())).unwrap(),
                *a
            );
            assert!(ALL[..i].iter().all(|b| b.id() != a.id()), "{a:?}");
        }
        assert!(serde_json::from_value::<Ade>(serde_json::json!("other")).is_err());
    }

    #[test]
    fn t3_parts() {
        let t3 = Ade::T3;
        assert_eq!(
            (t3.id(), t3.name(), t3.short_name()),
            ("t3", "T3 Code", "T3")
        );
        assert_eq!(
            t3.download_url(),
            "https://github.com/pingdotgg/t3code/releases/latest"
        );
        assert_eq!(t3.url_scheme(), "t3code");
        assert!(t3.pins_local_version());
        assert!(t3.reinstalls());
        assert_eq!(t3.port(), Some(3774));
        assert_eq!(t3.version_script(), Some(t3::VERSION_SCRIPT));
        assert!(t3::VERSION_SCRIPT.starts_with("t3 --version 2>/dev/null || true;"));
        assert_eq!(t3.refresh_script(), Some(t3::refresh_script()));
        let current = format!("t3 v0.1.12\n{}\n", t3::setup_line());
        assert!(t3.setup_current(&current));
        assert!(!t3.setup_current("t3 v0.1.12\n"));
        assert!(t3.pairing_needs_setup("0.1.12", Some("0.1.12")));
        assert!(!t3.pairing_needs_setup("0.1.10", Some("0.1.12")));
        assert_eq!(t3.parse_version(&current).as_deref(), Some("0.1.12"));
        assert_eq!(
            t3.stop_script()
                .map(|s| s.contains("systemctl stop t3-instabox")),
            Some(true)
        );
        let probe = t3.probe().unwrap();
        assert_eq!(probe.path(), "/usr/local/lib/instabox/activity.d/t3");
        assert!(probe.script.starts_with("#!/usr/bin/env python3\n"));
        assert_eq!(t3.parse_version("t3 v0.1.10\n").as_deref(), Some("0.1.10"));
        let Open::Pair(p) = t3.open() else {
            panic!("T3 pairs")
        };
        assert_eq!((p.code)("Token: ABCD1234\n").as_deref(), Some("ABCD1234"));
        assert!((p.link)("https://p-1.instabox.sh", "ABCD1234").starts_with("t3code://pair?"));
    }

    #[test]
    fn cmux_parts() {
        let c = Ade::Cmux;
        assert_eq!((c.id(), c.name(), c.short_name()), ("cmux", "cmux", "cmux"));
        assert_eq!(
            c.download_url(),
            "https://github.com/manaflow-ai/cmux/releases/latest"
        );
        assert_eq!(c.url_scheme(), "cmux");
        // Nothing to install, keep in step or probe on the sandbox: cmux brings its own part.
        assert!(!c.pins_local_version());
        assert!(!c.reinstalls());
        assert_eq!(c.port(), None);
        assert_eq!(c.version_script(), None);
        assert_eq!(c.stop_script(), None);
        assert_eq!(c.probe(), None);
        assert_eq!(c.parse_version("cmux 0.64.25"), None);
        assert_eq!(c.refresh_script(), None);
        assert!(c.setup_current(""));
        assert!(!c.pairing_needs_setup("0.1.12", Some("0.1.12")));
        let Open::Link(l) = c.open() else {
            panic!("cmux opens by a link")
        };
        assert_eq!(l.prep, cmux::PREP_SCRIPT);
        assert_eq!(c.setup_script("ignored"), cmux::PREP_SCRIPT);
    }

    #[test]
    fn orca_parts() {
        let o = Ade::Orca;
        assert_eq!((o.id(), o.name(), o.short_name()), ("orca", "Orca", "Orca"));
        assert_eq!(
            o.download_url(),
            "https://github.com/stablyai/orca/releases/latest"
        );
        assert_eq!(o.url_scheme(), "", "Orca takes no links");
        // Orca installs its own server on the first connect: InstaADE installs only its
        // activity probe, and keeps nothing in step.
        assert!(!o.pins_local_version());
        assert!(!o.reinstalls());
        assert_eq!(o.port(), None);
        assert_eq!(o.version_script(), None);
        assert_eq!(o.stop_script(), None);
        let probe = o.probe().unwrap();
        assert_eq!(probe.path(), "/usr/local/lib/instabox/activity.d/orca");
        assert_eq!(probe, orca::PROBE);
        // Open runs nothing else on the sandbox, so it brings the probe up to date.
        assert_eq!(o.probe_on_open(), Some(orca::OPEN_PROBE));
        assert_eq!(o.parse_version("1.4.269"), None);
        assert_eq!(o.refresh_script(), None);
        assert!(o.setup_current(""));
        assert!(!o.pairing_needs_setup("0.1.12", Some("0.1.12")));
        assert_eq!(o.setup_script("ignored"), orca::setup_script("ignored"));
        let Open::SshHost(h) = o.open() else {
            panic!("Orca opens through an SSH host")
        };
        // Orca's app can say what it knows of the host.
        assert!(h.watch.is_some());
        assert_eq!(
            h.setup.map(|s| s("1.4.279")),
            Some(o.setup_script("1.4.279"))
        );
        assert_eq!(o.platforms(), &[Platform::MacOs, Platform::Windows]);
        assert_eq!(o.runs_here(), cfg!(any(target_os = "macos", windows)));
    }

    #[test]
    fn paradev_parts() {
        let p = Ade::Paradev;
        assert_eq!(
            (p.id(), p.name(), p.short_name()),
            ("paradev", "Paradev", "Paradev")
        );
        assert_eq!(
            p.download_url(),
            "https://github.com/paradevai/paradev/releases/latest"
        );
        assert_eq!(p.url_scheme(), "superset");
        // Paradev's app sets its host up, so InstaADE keeps nothing in step and reinstalls
        // nothing. Its host check installs only the idle probe (`paradev::HOST_SCRIPT`).
        assert!(!p.pins_local_version());
        assert!(!p.reinstalls());
        assert_eq!(p.port(), None);
        assert_eq!(p.version_script(), None);
        assert_eq!(p.stop_script(), None);
        assert_eq!(p.probe(), None);
        assert_eq!(p.parse_version("2.0.11"), None);
        assert_eq!(p.refresh_script(), None);
        assert!(p.setup_current(""));
        assert!(!p.pairing_needs_setup("0.1.12", Some("0.1.12")));
        let Open::Host(h) = p.open() else {
            panic!("Paradev runs the sandbox as a host")
        };
        assert_eq!(h.script, paradev::HOST_SCRIPT);
        assert_eq!(h.setup_link, "superset://settings/hosts");
        assert!(h.add.is_some(), "its CLI adds the host");
        assert!(h.session.is_some(), "and opens a session on it");
        assert_eq!(
            (h.host_id)("0123456789abcdef0123456789abcdef"),
            paradev::host_id("0123456789abcdef0123456789abcdef")
        );
        assert_eq!(p.setup_script("ignored"), paradev::HOST_SCRIPT);
        assert_eq!(p.platforms(), &[Platform::MacOs]);
    }

    #[test]
    fn paseo_parts() {
        let p = Ade::Paseo;
        assert_eq!(
            (p.id(), p.name(), p.short_name()),
            ("paseo", "Paseo", "Paseo")
        );
        assert_eq!(
            p.download_url(),
            "https://github.com/getpaseo/paseo/releases/latest"
        );
        assert_eq!(p.url_scheme(), "", "Paseo's links open agents, not hosts");
        // InstaADE installs Paseo's daemon and its probe, but keeps no version in step, so
        // there is nothing to reinstall.
        assert!(!p.pins_local_version());
        assert!(!p.reinstalls());
        assert_eq!(
            p.port(),
            None,
            "the daemon is reached over SSH, never published"
        );
        assert_eq!(p.version_script(), None);
        assert_eq!(p.stop_script(), None);
        assert_eq!(p.probe(), Some(paseo::PROBE));
        assert_eq!(
            p.probe().map(|p| p.path()).as_deref(),
            Some("/usr/local/lib/instabox/activity.d/paseo")
        );
        assert_eq!(p.parse_version("0.17.4"), None);
        assert_eq!(p.refresh_script(), None);
        assert!(p.setup_current(""));
        assert!(!p.pairing_needs_setup("0.17.4", Some("0.17.4")));
        assert_eq!(p.setup_script("0.17.4"), paseo::setup_script("0.17.4"));
        let Open::SshHost(h) = p.open() else {
            panic!("Paseo opens through an SSH host")
        };
        assert!(h.watch.is_none(), "Paseo cannot be asked about a host");
        assert_eq!(
            h.address.map(|a| a("instabox-x")).as_deref(),
            Some("ssh://instabox-x")
        );
        assert_eq!(h.setup.map(|s| s("0.17.4")), Some(p.setup_script("0.17.4")));
        assert_eq!(p.platforms(), &[Platform::MacOs, Platform::Windows]);
        // Orca brings its own server and imports the host by itself: its setup is only its probe.
        let Open::SshHost(o) = Ade::Orca.open() else {
            panic!("Orca opens through an SSH host")
        };
        assert!(o.address.is_none());
        assert_eq!(o.setup.map(|s| s("x")), Some(orca::setup_script("x")));
    }

    #[test]
    fn rex_parts() {
        let r = Ade::Rex;
        assert_eq!((r.id(), r.name(), r.short_name()), ("rex", "Rex", "Rex"));
        assert_eq!(r.download_url(), "https://superlogical.com/rex");
        assert_eq!(
            r.url_scheme(),
            "",
            "Rex's links open its settings, not hosts"
        );
        // Like Paseo: InstaADE sets up Rex's server, but keeps no version in step, so there is
        // nothing to reinstall.
        assert!(!r.pins_local_version());
        assert!(!r.reinstalls());
        assert_eq!(
            r.port(),
            None,
            "the server is reached over SSH, never published"
        );
        assert_eq!(r.version_script(), None);
        assert_eq!(r.stop_script(), None);
        // Agents run in Rex's terminals on the sandbox, which keep it awake, as Herdr's do.
        assert_eq!(r.probe(), None);
        assert_eq!(r.probe_on_open(), None);
        assert!(r.agents_in_terminal());
        assert_eq!(r.parse_version("rex 1.0.0-preview.1"), None);
        assert_eq!(r.refresh_script(), None);
        assert!(r.setup_current(""));
        assert!(!r.pairing_needs_setup("1.0.0", Some("1.0.0")));
        assert_eq!(r.setup_script("1.0.0"), rex::SETUP_SCRIPT);
        let Open::SshHost(h) = r.open() else {
            panic!("Rex opens through an SSH host")
        };
        assert!(h.watch.is_none(), "Rex's CLI does not see the app's hosts");
        assert_eq!(
            h.address.map(|a| a("instabox-x")).as_deref(),
            Some("ssh://instabox-x")
        );
        assert_eq!(h.setup.map(|s| s("1.0.0")), Some(r.setup_script("1.0.0")));
        assert_eq!(r.ssh_token(), Some(Kind::Background));
        assert_eq!(r.platforms(), &[Platform::MacOs]);
        assert_eq!(
            r.runs_here(),
            cfg!(target_os = "macos") && rex::this_mac_runs_rex()
        );
        assert_eq!(r.missing(), "Rex is not installed. Install it first.");
    }

    #[test]
    fn herdr_parts() {
        let h = Ade::Herdr;
        assert_eq!(
            (h.id(), h.name(), h.short_name()),
            ("herdr", "Herdr", "Herdr")
        );
        assert_eq!(h.url_scheme(), "", "Herdr takes no links");
        // It installs Herdr, but no service, probe or pinned version: nothing to keep in step
        // or reinstall, and Reconnect runs the setup again.
        assert!(!h.pins_local_version());
        assert!(!h.reinstalls());
        assert_eq!(h.port(), None);
        assert_eq!(h.version_script(), Some(herdr::VERSION_SCRIPT));
        assert_eq!(h.stop_script(), None);
        assert_eq!(h.probe(), None);
        assert_eq!(h.refresh_script(), None);
        assert!(h.setup_current(""));
        assert!(!h.pairing_needs_setup("0.1.12", Some("0.1.12")));
        assert_eq!(h.setup_script("ignored"), herdr::SETUP_SCRIPT);
        assert_eq!(h.parse_version("herdr 0.9.5\n").as_deref(), Some("0.9.5"));
        let Open::Terminal(t) = h.open() else {
            panic!("Herdr opens in a terminal")
        };
        assert_eq!(t.command, "herdr");
        // Or in Herdr Desktop, when it is on this computer.
        assert_eq!(t.app.map(|a| a.name), Some("Herdr Desktop"));
        assert_eq!(h.terminal_app().map(|a| a.name), Some("Herdr Desktop"));
        for other in ALL.iter().filter(|a| **a != Ade::Herdr) {
            assert!(other.terminal_app().is_none(), "{other:?}");
        }
        // The token goes to the OpenSSH client, not to an app to check.
        assert!(h.verify(Path::new("/nonexistent")));
        assert_eq!(
            h.platforms(),
            &[Platform::MacOs, Platform::Windows, Platform::Linux]
        );
        assert_eq!(
            h.runs_here(),
            cfg!(any(target_os = "macos", windows, target_os = "linux"))
        );
        assert!(h.missing().contains("no OpenSSH client"));
        assert_eq!(
            Ade::Orca.missing(),
            "Orca is not installed. Install it first."
        );
    }

    #[cfg(unix)]
    #[test]
    fn a_terminal_ade_runs_in_the_desktop_session_of_a_mac_and_is_a_link_on_linux() {
        use std::os::unix::fs::PermissionsExt;
        let d = tempfile::tempdir().unwrap();
        let (bin, to) = (d.path().join("bin"), d.path().join("to"));
        std::fs::create_dir_all(&bin).unwrap();
        std::fs::create_dir_all(&to).unwrap();
        let exe = |name: &str, body: &str| {
            std::fs::write(bin.join(name), format!("#!/bin/sh\n{body}\n")).unwrap();
            let mode = std::fs::Permissions::from_mode(0o755);
            std::fs::set_permissions(bin.join(name), mode).unwrap();
        };
        let path = format!("{}:/usr/bin:/bin", bin.display());
        let sh = |script: &str| {
            let mut c = std::process::Command::new("/bin/sh");
            let out = c.args(["-c", script]).env("PATH", &path).output().unwrap();
            let err = String::from_utf8_lossy(&out.stderr).into_owned();
            assert!(out.status.success(), "{err}");
            String::from_utf8(out.stdout).unwrap()
        };
        let start = terminal_setup!()
            .replace("export PATH=/usr/local/bin:/usr/bin:/bin\n", "")
            .replace("/usr/local/bin", &to.display().to_string());
        let setup = format!("{start}on_path '{}/demo' demo", bin.display());
        let demo = to.join("demo");
        exe("demo", "echo \"ran $*\"");
        exe("sudo", "shift\nexec \"$@\"");

        exe("uname", "echo Linux");
        sh(&setup);
        assert_eq!(std::fs::read_link(&demo).unwrap(), bin.join("demo"));

        // The launcher takes the place of a link, and leaves the file it led to alone.
        exe("uname", "echo Darwin");
        sh(&setup);
        assert!(std::fs::read_link(&demo).is_err());
        let run = format!("'{}' a 'b c'", demo.display());
        exe("sudo", "echo \"sudo $*\"");
        exe("launchctl", "echo Aqua");
        assert_eq!(sh(&run), "ran a b c\n");
        exe("launchctl", "echo Background");
        let out = sh(&run);
        assert!(out.starts_with("sudo -n launchctl asuser "), "{out}");
        assert!(out.ends_with(&format!(" -H {}/demo a b c\n", bin.display())));
        assert!(terminal_setup!().contains(crate::agents::MAC_SESSION));
    }

    /// The launcher stays when what it runs is gone, where a link would lead nowhere.
    #[cfg(unix)]
    #[test]
    fn a_mac_launcher_without_its_ade_gets_the_ade_again() {
        use std::os::unix::fs::PermissionsExt;
        for (ade, file, version) in [
            (Ade::Herdr, ".local/bin/herdr", "herdr 0.9.5"),
            (Ade::Amp, ".amp/bin/amp", "0.0.1"),
        ] {
            let d = tempfile::tempdir().unwrap();
            let (bin, to, home) = (d.path().join("bin"), d.path().join("to"), d.path());
            std::fs::create_dir_all(&bin).unwrap();
            let exe = |name: &str, body: &str| {
                std::fs::write(bin.join(name), format!("#!/bin/sh\n{body}\n")).unwrap();
                let mode = std::fs::Permissions::from_mode(0o755);
                std::fs::set_permissions(bin.join(name), mode).unwrap();
            };
            exe("uname", "echo Darwin");
            exe("launchctl", "echo Aqua");
            exe("sudo", "shift\nexec \"$@\"");
            // The download: an install script that counts its runs and writes the ADE.
            exe(
                "curl",
                &format!(
                    "while [ \"$1\" != -o ]; do shift; done\ncat >\"$2\" <<'EOF'\n\
                     echo run >>\"$HOME/runs\"\nf=\"$HOME/{file}\"\nmkdir -p \"$(dirname \"$f\")\"\n\
                     printf '#!/bin/sh\\necho {version}\\n' >\"$f\"\nchmod +x \"$f\"\nEOF"
                ),
            );
            let script = ade
                .setup_script("x")
                .replace("export PATH=/usr/local/bin:/usr/bin:/bin\n", "")
                .replace("/usr/local/bin", &to.display().to_string());
            let setup = || {
                let path = format!("{}:{}:/usr/bin:/bin", to.display(), bin.display());
                let mut c = std::process::Command::new("bash");
                c.args(["-c", &script]).env("PATH", path).env("HOME", home);
                let out = c.output().unwrap();
                let runs = std::fs::read_to_string(home.join("runs")).unwrap();
                (String::from_utf8(out.stdout).unwrap(), runs.lines().count())
            };
            let printed = format!("{version}\n");
            assert_eq!(setup(), (printed.clone(), 1), "{ade:?}");
            assert_eq!(setup(), (printed.clone(), 1), "{ade:?}: nothing to do");
            std::fs::remove_file(home.join(file)).unwrap();
            assert_eq!(setup(), (printed, 2), "{ade:?}: gone");
            // One the user put there is no launcher, and stays.
            std::fs::remove_file(home.join(file)).unwrap();
            let own = format!("#!/bin/sh\necho {version}-own\n");
            std::fs::write(to.join(ade.id()), own).unwrap();
            assert_eq!(setup(), (format!("{version}-own\n"), 2), "{ade:?}: own");
        }
    }

    #[test]
    fn amp_parts() {
        let a = Ade::Amp;
        assert_eq!((a.id(), a.name(), a.short_name()), ("amp", "Amp", "Amp"));
        assert_eq!(a.url_scheme(), "", "Amp takes no links");
        // Like Herdr: it installs Amp, which updates itself, but no service, probe or pinned
        // version, so there is nothing to keep in step or reinstall. Reconnect runs the setup again.
        assert!(!a.pins_local_version());
        assert!(!a.reinstalls());
        assert_eq!(a.port(), None);
        assert_eq!(a.version_script(), Some(amp::VERSION_SCRIPT));
        assert_eq!(a.stop_script(), None);
        assert_eq!(a.probe(), None);
        assert_eq!(a.probe_on_open(), None);
        assert_eq!(a.refresh_script(), None);
        assert!(a.setup_current(""));
        assert!(!a.pairing_needs_setup("0.1.12", Some("0.1.12")));
        assert_eq!(a.setup_script("ignored"), amp::SETUP_SCRIPT);
        assert_eq!(
            a.parse_version("0.0.1796054441-g594c87 (released 2026-11-30T16:00:41.000Z, 4h ago)\n")
                .as_deref(),
            Some("0.0.1796054441-g594c87")
        );
        let Open::Terminal(t) = a.open() else {
            panic!("Amp opens in a terminal")
        };
        assert_eq!(t.command, "amp");
        // The token goes to the OpenSSH client, not to an app to check, as for Herdr.
        assert!(a.verify(Path::new("/nonexistent")));
        assert_eq!(a.download_url(), Ade::Herdr.download_url());
        assert_eq!(a.platforms(), Ade::Herdr.platforms());
        assert_eq!(
            a.runs_here(),
            cfg!(any(target_os = "macos", windows, target_os = "linux"))
        );
        assert_eq!(a.missing(), amp::MISSING);
        assert!(a.missing().starts_with("Amp opens in a terminal"));
    }

    #[test]
    fn t3_runs_on_every_platform_the_app_ships_for_and_cmux_on_macos_only() {
        for p in [Platform::MacOs, Platform::Windows, Platform::Linux] {
            assert!(Ade::T3.platforms().contains(&p), "{p:?}");
        }
        assert_eq!(Ade::Cmux.platforms(), &[Platform::MacOs]);
        assert_eq!(Ade::Paradev.platforms(), &[Platform::MacOs]);
        if cfg!(target_os = "macos") {
            assert!(Ade::T3.runs_here() && Ade::Cmux.runs_here() && Ade::Paradev.runs_here());
            let mut all = vec![
                Ade::T3,
                Ade::Cmux,
                Ade::Orca,
                Ade::Paradev,
                Ade::Paseo,
                Ade::Herdr,
                Ade::Amp,
            ];
            // Rex only on Apple silicon with macOS 15 or later.
            if rex::this_mac_runs_rex() {
                all.push(Ade::Rex);
            }
            assert_eq!(local(), all);
        }
        if cfg!(windows) {
            assert!(Ade::T3.runs_here() && !Ade::Cmux.runs_here() && !Ade::Paradev.runs_here());
            assert_eq!(
                local(),
                vec![Ade::T3, Ade::Orca, Ade::Paseo, Ade::Herdr, Ade::Amp],
                "no cmux, Paradev or Rex on Windows"
            );
        }
        if cfg!(target_os = "linux") {
            assert!(Ade::T3.runs_here() && !Ade::Cmux.runs_here() && !Ade::Paradev.runs_here());
            assert_eq!(
                local(),
                vec![Ade::T3, Ade::Herdr, Ade::Amp],
                "T3, Herdr and Amp on Linux"
            );
        }
    }

    #[test]
    fn every_link_scheme_is_opened_by_its_own_links() {
        for a in ALL {
            let scheme = format!("{}://", a.url_scheme());
            match a.open() {
                Open::Pair(p) => {
                    assert!(
                        (p.link)("https://x.test", "c").starts_with(&scheme),
                        "{a:?}"
                    );
                }
                Open::Link(l) => {
                    let login = SshLogin {
                        host: "ssh.example.test",
                        port: 2222,
                        user: "ibssh_x",
                        title: "box",
                    };
                    assert!((l.link)(&login).starts_with(&scheme), "{a:?}");
                }
                Open::Terminal(_) => assert_eq!(a.url_scheme(), "", "{a:?} takes no links"),
                Open::SshHost(h) => {
                    assert_eq!(a.url_scheme(), "", "{a:?} takes no links");
                    // An address the user adds by hand holds no token: ssh reads it from the host.
                    if let Some(address) = h.address {
                        assert_eq!(address("instabox-x"), "ssh://instabox-x", "{a:?}");
                    }
                }
                Open::Host(h) => {
                    assert!(h.setup_link.starts_with(&scheme), "{a:?}");
                    let id = "0123456789abcdef0123456789abcdef";
                    assert!((h.link)(id).starts_with(&scheme), "{a:?}");
                }
            }
        }
    }

    #[test]
    fn versions_sort_by_semver_precedence() {
        let order = |v: &str| version_order(v).unwrap_or_else(|| panic!("{v} reads"));
        assert!(order("2.0.12") > order("2.0.11"));
        assert!(order("2.0.10") > order("2.0.9"), "numbers, not text");
        assert!(order("0.65.2.2") > order("0.65.2"));
        assert!(order("2.1.0") > order("2.1.0-beta.1"));
        assert!(order("2.1.0") > order("2.1.0-rc.1"));
        assert!(order("2.1.0-beta.1") > order("2.0.12"));
        // The whole pre-release counts: its numbers as numbers, its words as text.
        assert!(order("2.1.0-beta.2") > order("2.1.0-beta.1"));
        assert!(order("2.1.0-beta.10") > order("2.1.0-beta.2"));
        assert!(order("2.1.0-rc.1") > order("2.1.0-beta.10"));
        assert!(order("2.1.0-beta.1.1") > order("2.1.0-beta.1"));
        assert_eq!(order("1.4.269+build.7"), order("1.4.269"));
        // What does not read is None, without a panic, and sorts after every version that reads.
        for bad in [
            "",
            "abc",
            "1..2",
            "1.x",
            "v1.0",
            "2.1.0-",
            "2.1.0-beta..1",
            "2.1.0-beta.01",
            "-1",
            "2.1.0-ü",
        ] {
            assert_eq!(version_order(bad), None, "{bad}");
        }
        assert!(Some(order("0.0.1-a")) > version_order("2.1.0-beta..1"));
    }

    #[test]
    fn the_newest_app_that_passes_the_check_wins() {
        let (a, b, c) = (
            PathBuf::from("/a/X.app"),
            PathBuf::from("/b/X.app"),
            PathBuf::from("/c/X.app"),
        );
        let versions = |list: &'static [(&'static str, &'static str)]| {
            move |p: &Path| {
                list.iter()
                    .find(|(dir, _)| p.starts_with(dir))
                    .map(|(_, v)| v.to_string())
            }
        };
        let all = || [a.clone(), b.clone(), c.clone()];
        let any = |_: &Path| true;
        let v = versions(&[("/a", "2.0.11"), ("/b", "2.0.12"), ("/c", "2.0.9")]);
        assert_eq!(newest_app(all(), v, any), Some(b.clone()));
        // A newer copy that fails the check does not hide an older real one.
        assert_eq!(newest_app(all(), v, |p: &Path| p != b), Some(a.clone()));
        assert_eq!(newest_app(all(), v, |_: &Path| false), None);
        assert_eq!(newest_app(Vec::new(), v, any), None);
        // The same version: the first in the list. No version: after every one that has one.
        let v = versions(&[("/a", "1.0.0"), ("/b", "1.0.0")]);
        assert_eq!(newest_app(all(), v, any), Some(a.clone()));
        assert_eq!(newest_app([c.clone(), b.clone()], v, any), Some(b.clone()));
        assert_eq!(newest_app([c.clone()], v, any), Some(c.clone()));
        // Pre-releases: the newer one wins wherever it is in the list.
        let v = versions(&[
            ("/a", "2.1.0-beta.1"),
            ("/b", "2.1.0-beta.2"),
            ("/c", "2.1.0-rc.1"),
        ]);
        assert_eq!(newest_app([a.clone(), b.clone()], v, any), Some(b.clone()));
        assert_eq!(newest_app(all(), v, any), Some(c.clone()));
        let v = versions(&[("/a", "2.1.0-beta.2"), ("/b", "2.1.0-beta.10")]);
        assert_eq!(newest_app(all(), v, any), Some(b.clone()));
        // A version that does not read neither panics nor wins.
        let v = versions(&[("/a", "2.1.0-beta..1"), ("/b", "x"), ("/c", "0.0.1")]);
        assert_eq!(newest_app(all(), v, any), Some(c.clone()));
        assert_eq!(newest_app([a.clone(), b.clone()], v, any), Some(a.clone()));
        // The newest is checked first, and the check stops at the first that passes.
        let checked = std::cell::RefCell::new(Vec::new());
        let v = versions(&[("/a", "1.0.0"), ("/b", "3.0.0"), ("/c", "2.0.0")]);
        let check = |p: &Path| {
            checked.borrow_mut().push(p.to_path_buf());
            p != b
        };
        assert_eq!(newest_app(all(), v, check), Some(c.clone()));
        assert_eq!(*checked.borrow(), [b, c]);
    }

    #[test]
    fn probe_answers() {
        let idle = parse_probe(r#"{"busy":false,"reason":"no runs active","seq":3}"#);
        assert!(!idle.busy);
        assert_eq!(idle.reason, "no runs active");
        assert!(parse_probe(r#"{"busy":true,"reason":"x"}"#).busy);
        assert!(parse_probe("").busy);
        assert!(parse_probe(r#"{"reason":"x"}"#).busy);
    }

    #[test]
    fn only_orca_and_paseo_install_their_probe_on_open_for_now() {
        let on_open: Vec<Ade> = ALL
            .iter()
            .copied()
            .filter(|a| a.probe_on_open().is_some())
            .collect();
        assert_eq!(on_open, [Ade::Orca, Ade::Paseo]);
        for a in on_open {
            // The probe its setup installs, for an ADE whose Open runs nothing on the sandbox.
            assert_eq!(a.probe_on_open().map(|o| o.probe), a.probe());
            assert!(matches!(a.open(), Open::SshHost(_) | Open::Host(_)));
        }
    }

    #[test]
    fn t3_paseo_and_amp_run_the_agents_themselves_and_the_others_in_a_terminal() {
        // Amp's terminal runs Amp, not a shell where the user starts Claude Code.
        let terminal: Vec<Ade> = ALL
            .iter()
            .copied()
            .filter(|a| a.agents_in_terminal())
            .collect();
        assert_eq!(
            terminal,
            [Ade::Cmux, Ade::Orca, Ade::Paradev, Ade::Herdr, Ade::Rex]
        );
    }

    #[test]
    fn apps_that_stay_connected_get_the_background_token_and_logins_the_ordinary_one() {
        let of = |kind: Option<Kind>| -> Vec<Ade> {
            ALL.iter()
                .copied()
                .filter(|a| a.ssh_token() == kind)
                .collect()
        };
        assert_eq!(
            of(Some(Kind::Background)),
            [Ade::Cmux, Ade::Orca, Ade::Paseo, Ade::Rex]
        );
        assert_eq!(
            of(Some(Kind::Ordinary)),
            [Ade::Paradev, Ade::Herdr, Ade::Amp]
        );
        assert_eq!(of(None), [Ade::T3]);
        for a in ALL {
            let want = match a.open() {
                // The app connects by itself, from a link or a host in the SSH config.
                Open::Link(_) | Open::SshHost(_) => Some(Kind::Background),
                Open::Host(_) | Open::Terminal(_) => Some(Kind::Ordinary),
                Open::Pair(_) => None,
            };
            assert_eq!(a.ssh_token(), want, "{a:?}");
        }
    }

    const DEMO: OpenProbe = OpenProbe {
        probe: Probe {
            name: "demo",
            script: "#!/bin/sh\necho '{\"busy\": false}'\n",
        },
        prep: "",
    };

    #[test]
    fn the_open_probe_script_stages_the_probe_and_installs_it_only_when_it_differs() {
        let s = DEMO.script();
        assert!(s.starts_with("set -eu\nprobe=/usr/local/lib/instabox/activity.d/demo\n"));
        assert!(s.contains(&format!(
            "cat > \"$new\" <<'{OPEN_PROBE_EOF}'\n#!/bin/sh\necho '{{\"busy\": false}}'\n{OPEN_PROBE_EOF}\n"
        )));
        assert!(s.contains(
            "if cmp -s \"$new\" \"$probe\" && [ -n \"$(find \"$probe\" -perm 755)\" ]; then exit 0; fi\n"
        ));
        assert!(s.ends_with(
            "sudo -n install -d -m 0755 /usr/local/lib/instabox/activity.d\n\
             sudo -n install -m 0755 \"$new\" \"$probe\"\n"
        ));
        // A prep goes first, and changes the hash, as a new probe does.
        let prep = OpenProbe {
            prep: "echo prep",
            ..DEMO
        };
        assert!(prep.script().starts_with("set -eu\necho prep\nprobe="));
        let other = OpenProbe {
            probe: Probe {
                name: "demo",
                script: "#!/bin/sh\necho '{\"busy\": true}'\n",
            },
            ..DEMO
        };
        assert_eq!(DEMO.hash(), DEMO.hash());
        assert_eq!(DEMO.hash().len(), 16);
        assert_ne!(DEMO.hash(), prep.hash());
        assert_ne!(DEMO.hash(), other.hash());
    }

    /// Runs `DEMO`'s script with `sh`, with its activity directory in `dir` and a stand-in
    /// `sudo` that logs each call and runs it, or fails when `sudo_fails`. Returns the exit
    /// code and the sudo calls.
    #[cfg(unix)]
    fn run_open_probe(dir: &Path, sudo_fails: bool) -> (i32, Vec<String>) {
        use std::os::unix::fs::PermissionsExt;
        let bin = tempfile::tempdir().unwrap();
        let log = dir.join("sudo.log");
        let _ = std::fs::remove_file(&log);
        let sudo = bin.path().join("sudo");
        let run = if sudo_fails {
            "exit 1"
        } else {
            "[ \"$1\" = -n ] && shift\nexec \"$@\""
        };
        std::fs::write(
            &sudo,
            format!("#!/bin/sh\necho \"$*\" >> '{}'\n{run}\n", log.display()),
        )
        .unwrap();
        std::fs::set_permissions(&sudo, std::fs::Permissions::from_mode(0o755)).unwrap();
        let activity = dir.join("activity.d").display().to_string();
        let out = std::process::Command::new("/bin/sh")
            .arg("-c")
            .arg(DEMO.script().replace(ACTIVITY_DIR, &activity))
            .env("PATH", format!("{}:/usr/bin:/bin", bin.path().display()))
            .output()
            .unwrap();
        let calls = std::fs::read_to_string(&log).unwrap_or_default();
        (
            out.status.code().unwrap_or(-1),
            calls.lines().map(str::to_string).collect(),
        )
    }

    #[cfg(unix)]
    #[test]
    fn the_open_probe_script_skips_a_probe_with_the_same_content_and_mode() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        let installed = dir.path().join("activity.d/demo");
        let mode = || std::fs::metadata(&installed).unwrap().permissions().mode() & 0o777;
        // None yet: installed.
        let (code, calls) = run_open_probe(dir.path(), false);
        assert_eq!(code, 0);
        assert_eq!(calls.len(), 2, "{calls:?}");
        assert!(calls[1].starts_with("-n install -m 0755 "), "{calls:?}");
        assert_eq!(
            std::fs::read_to_string(&installed).unwrap(),
            DEMO.probe.script
        );
        assert_eq!(mode(), 0o755);
        // The same content and mode: no sudo at all.
        assert_eq!(run_open_probe(dir.path(), false), (0, vec![]));
        // Another mode, or other content: installed again.
        std::fs::set_permissions(&installed, std::fs::Permissions::from_mode(0o644)).unwrap();
        assert_eq!(run_open_probe(dir.path(), false).1.len(), 2);
        assert_eq!(mode(), 0o755);
        std::fs::write(&installed, "old probe\n").unwrap();
        assert_eq!(run_open_probe(dir.path(), false).1.len(), 2);
        assert_eq!(
            std::fs::read_to_string(&installed).unwrap(),
            DEMO.probe.script
        );
        // A failing install fails the script, so Open records nothing.
        std::fs::write(&installed, "old probe\n").unwrap();
        assert_ne!(run_open_probe(dir.path(), true).0, 0);
    }
}
