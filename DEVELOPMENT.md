# Developing InstaADE

Read this before you change the code, open a pull request, build a preview or cut a release. The README covers setup and running the app.

## Layout

- `src-tauri/` is the Rust core on Tauri 2.
  - `app.rs`: the state and every action of one instabox account (`Core`). `accounts.rs`: the accounts of this computer, one `Core` each (see [Accounts](#accounts)). `commands.rs`: the commands the UI calls.
  - `api/`: the instabox API client. `auth.rs`: device sign-in and token storage.
  - `sandbox/`: create, connect, sync and lifecycle of sandboxes.
  - `ade/`: the ADE registry (`mod.rs`) and one module per ADE (`t3.rs`, `cmux.rs`, `orca.rs`, `paradev.rs`, `paseo.rs`, `herdr.rs`, `amp.rs`, `rex.rs`), plus `herdr_desktop.rs`, the app Herdr opens in when it is installed.
  - `ssh.rs`: the two SSH tokens of a sandbox (`Kind`: background and ordinary, see [SSH tokens](docs/ades.md#ssh-tokens)) and the login commands, and the terminal that Open in Terminal, Herdr and Amp open. `ssh_config.rs`: the SSH hosts InstaADE writes for Orca, Paseo and Herdr Desktop, with the background token, and the one line it adds to `~/.ssh/config`.
  - `clipboard.rs`: copies a secret the user pastes once (Paradev's SSH address) and clears it a minute later, and copies Paseo's and Rex's host address, which holds no secret and stays.
  - `old_app.rs`: finds a copy of the app from before it was InstaADE, and moves it to the Trash (see [The old app](#the-old-app)).
  - `agents.rs`: signing Claude Code or Codex in on a sandbox. `github.rs`: signing GitHub's CLI in on a sandbox and setting up git there (see [GitHub sign-in](docs/ades.md#github-sign-in)). `repos.rs`: the GitHub repos `gh` lists on a sandbox, the repo names InstaADE takes, and the check of a repo's folder there (see [Bring your repo](docs/ades.md#bring-your-repo)). `settings.rs`: the app's saved settings, `settings.json`, which keep Later on that sign-in and Done on Orca's and Paseo's next steps (see [Next steps](docs/ades.md#next-steps)). `tray.rs`: the menu bar popover. `login.rs`: start at login.
  - `orbs.rs`: Amp orbs, which make the workspace an orb provider for Amp (see [docs/amp-orbs.md](docs/amp-orbs.md)): the provider sandbox, its instabox key, its install script and its status. `assets/amp-orbs/` holds the dispatch program `amp-orbs` that runs on the provider and its systemd units. The tests in `orbs.rs` run the program with a fake `instabox`, `amp`, `sudo` and `systemctl`. `orbs::INSTABOX_CLI` pins the instabox CLI the provider installs. To bump it, set the version and its `npm view instabox@<version> dist.integrity`; Repair installs it.
  - `updater.rs`: checks for a new version of InstaADE and installs it when the user clicks Update in Settings (see [In-app updates](#in-app-updates)).
- `src/` is the React UI. `api.ts` wraps the Rust commands and `types.ts` mirrors the Rust state. `Accounts.tsx` holds the account switcher in the footer, the accounts in Settings, and what the sign-in shows when there are other accounts. `mode.ts` keeps the ADE the user picked, and whether they saw the tip under the switcher.

The UI never calls the instabox API itself. Every action on a sandbox, the account or this computer is a Rust command, and is tested in Rust. The UI owns what it shows, such as the picked ADE, and is tested with Vitest.

## Accounts

Each instabox account is a whole `Core`: its session, sandboxes, flows and timers. All of them run all the time. `Accounts` (`accounts.rs`) holds them, says which one shows, and sends the UI and the tray that one's state with the list of accounts in it (`accounts`, `accountId`, and `seq`, which orders the states). `switch` only changes which one shows. It ends no session, stops no flow, and itself writes nothing but `accounts.json`. As after any change of the list, `Accounts::tidy` may then finish what an account that ended left: its SSH hosts, or a second entry of one user. One thing it does end: the sign-in of a new account that nobody approved yet, as **Cancel** does.

- **A command names its sandbox or its account.** `Accounts::of_sandbox` finds the account that has the sandbox. A command about no sandbox names the account whose screen it comes from (`Accounts::named`). The user may have switched between the click and the command, so never take the shown account for either. A command whose sandbox or account is gone does nothing: its answer is an error, and the tray, which has no place for one, ignores the click.
- **A change of the list is one step** for every other one: a switch, an account that comes or goes, a sign-in that finishes. Each holds `Accounts::changes`. Ask the server before you take that lock, never while you hold it.
- **One entry for each user.** Two entries of one user would share their sandboxes and SSH hosts, and a command could not tell them apart. A sign-in as somebody who is here already is refused. An older release, which knows `main` only, and `INSTABOX_API_KEY` can still make a second entry. `Accounts::tidy` ends it and keeps the hosts.
- **Who an account is** comes from the server. Until it answers, `accounts.json` says it, but not for `main`: an older release may have signed in somebody else there (`Slot::unsure`). An account that waits for its name, or that the keychain did not give, may be anybody, so the T3 proxies keep their pairings.
- **When an account ends**, by a sign-out or by the server, the SSH hosts of its user go (`Accounts::settle_hosts`). They wait while another account may be that user, and `accounts.json` keeps them in mind (`ended`), so they also go after a quit.
- **Keychain entries**: the first account is `main` and keeps the entries of the releases with one account (`tokens`, `ssh-tokens`, `ssh-tokens-background`, `mcp-key`). The entries of any other end in its id, such as `tokens-0123456789ab` (`accounts::entry_name`). So an update keeps the sign-in, and an older release still finds the first account. When it signed somebody in there meanwhile, InstaADE takes that account into the list (`Accounts::find_main`). A saved sign-in that was not read yet ends with its account, and when another one takes its place. While the keychain does not let go of it, as when it is locked, the account stays in the list, and **Remove** works later. An account whose sign-in the keychain did not give at launch says so (`keychain_refused`), and **Try again** reads it once more (`Accounts::read_again`). Give a new secret of an account a name through `entry_name`, and call the keychain through `in_keychain`: on Linux it may wait for the user's password.
- **Files are shared by all accounts**: `accounts.json` (who they are, which one showed and whose SSH hosts must still go; no secret), `connected.json` and `settings.json` (by user id), the T3 proxy's records (by sandbox) and `~/.ssh/instabox/config` (each block names its account, except one of an older release, which the account that lists its sandbox claims). An account changes only its own part of them.
- **What is of this computer** (start at login, an update, the old app) goes to every account with `Accounts::each`. Each account finds the ADEs itself, since a version it did not know tells it which of its sandboxes to bring in step. **Check again** looks once for all of them. A new sign-in, and one whose session ended, takes all of this along from the account that showed (`Core::take_computer_facts`). A switch to an account that is signed in takes none of it.
- **An answer that comes late** is of the account it began in. The UI has one screen for each account (`Popover` in `App.tsx`, with the account as its `key`), so an answer for a screen that is gone changes nothing on the next one. Keep what a screen knows in `Popover`. `App` keeps only what must outlast a switch there and back, by account, login or sandbox. The second click of a double click does nothing on a screen the first one brought.
- **What the UI does on a timer** it does only for the account that shows. `Accounts` reads the Amp orbs provider of the others (`check_hidden_orbs`), so their instabox keys renew too.
- **What pops up by itself**, such as the popover for a next step, happens only for the account that shows. In the others it is **Needs you** in the list.
- **Locks**: the order is in `gate.rs`. The two of `Accounts` are the outermost ones.
- `INSTABOX_API_KEY` signs in `main` only. While it is set, a new account does not get the id `main`, or the key would take its place at the next launch (`free_id`).

The tests in `accounts.rs` run several people against one invented instabox. `a_switch_an_add_and_a_restart_change_no_ssh_host_token_or_session` holds what a switch must never touch: `~/.ssh/config`, the hosts file, the tokens and the sessions. `whatever_the_user_does_no_account_is_lost_doubled_or_mixed_up` clicks in random order, two clicks at once, restarts with a locked keychain and after an older release, and checks whenever every sign-in is read that the list, the keychain, the server and the SSH hosts agree. Set `INSTAADE_SEEDS` to run more orders than the four of every test run.

## Run it

1. Quit any installed InstaADE, or Instabox (its old name). Only one instance runs at a time.
2. `bun install`, then `bun tauri dev`.
3. UI changes reload at once. Rust changes rebuild and restart the app.

- On a Mac with a notch, a full menu bar hides the icon behind the notch. Make room in the menu bar, or use the popover that opens on launch.
- `INSTABOX_API_URL` points the app at another API. `INSTABOX_API_KEY` signs in with an API key instead of the browser.

## Before a pull request

Run these locally. They cover the `check` job in CI, with clippy also over the tests. CI builds the Windows and Linux installers as well.

```bash
bun install --frozen-lockfile
bun run typecheck
bun run test
bun run build
cd src-tauri
cargo fmt --check
cargo clippy --all-targets -- -D warnings
cargo test
```

- Add a test with every fix, in Rust for an action and in Vitest for the UI.
- Keep `src/types.ts` in step with the Rust state. Rust serializes it in camelCase.
- `main` takes changes only through pull requests. One approval and the `check` job are required.

## ADEs and the sandbox mark

[How InstaADE works with each ADE](docs/ades.md) describes what each ADE does on the sandbox and on this computer. [Adding an ADE](#adding-an-ade) lists the files to touch. A sandbox's metadata marks which ADEs it has, and the mark must stay compatible with older releases:

- `instabox-ades` lists every ADE id on the sandbox, comma separated, in the order they were added, such as `t3,cmux`.
- `instabox-bridge` holds one id, the key v0.1.x reads and writes. It is `t3` whenever T3 is on the sandbox, so v0.1.x keeps treating the sandbox as connected. Else it is the first id of `instabox-ades`.
- InstaADE reads the ids in `instabox-ades`, then the `instabox-bridge` id when the list lacks it, since v0.1.x writes only that key.
- A sandbox with no mark, such as one made in plain InstaBox, has no ADEs, so each ADE offers Install on it. An action that must pick an ADE and was given none uses T3.
- An id this build does not know is kept when writing and never treated as T3.
- `paradev` joins the mark only once Paradev's host service runs on the sandbox, since Paradev's CLI or the user sets the host up.

## Adding an ADE

Pull requests that add an ADE are welcome. Read [How InstaADE works with each ADE](docs/ades.md) first to see how the current ADEs differ.

- Registry: `src-tauri/src/ade/mod.rs` defines `Ade` and lists every ADE in `ALL`. Add a variant and fill in its match arms.
- ADE modules: `src-tauri/src/ade/t3.rs` finds T3 Code and reads its version, and holds the install, version and pairing scripts. `src-tauri/assets/t3-probe` is the idle probe. `src-tauri/src/ade/cmux.rs` finds cmux, reads its version from its app bundle, tells whether it runs, and builds its link. `src-tauri/src/ade/orca.rs` finds Orca and reads its version, from its app bundle on macOS and from `Orca.exe` on Windows, and holds the setup that installs its probe. `src-tauri/assets/orca-probe` is its idle probe. `src-tauri/src/ade/paradev.rs` finds Paradev like cmux, as `Paradev.app` or `Superset.app`, and holds its host check, host id and links, and the call to its CLI that adds the host. `src-tauri/src/ade/paseo.rs` finds Paseo like Orca (it uses Orca's reader for `.exe` files), and holds its daemon setup and host address. `src-tauri/assets/paseo-probe` is its idle probe. `src-tauri/src/ade/herdr.rs` finds the OpenSSH client and reads its version, and holds Herdr's install script and version check. `src-tauri/src/ade/herdr_desktop.rs` finds Herdr Desktop and herdr-core and checks them, and holds the calls to their CLIs that add the sandbox as a machine and show its space. `src-tauri/src/ade/amp.rs` holds Amp's install script and version check, and finds the OpenSSH client with Herdr's code. `src-tauri/src/ade/rex.rs` finds Rex like cmux, checks its signature like Paseo, tells whether this Mac can run it (Apple silicon, macOS 15 or later, which `Ade::runs_here` asks), and holds its server setup, its host address and the calls to its CLI that show the sandbox's session. When an app can be installed more than once, its module picks the newest real copy with `ade::newest_app`, so the version shown is the copy that opens.
- How it opens (`Open`): `Pair` for an app that pairs with a server on the sandbox (T3), `Link` for an app that reaches the sandbox over SSH from a link (cmux), `SshHost` for an app that reaches the sandbox through a host in `~/.ssh/config`, which it imports (Orca) or the user adds by its address (Paseo, Rex), `Host` for an app that runs the sandbox as one of its hosts, set up in the app (Paradev), `Terminal` for an ADE that runs on the sandbox and opens in the user's terminal over SSH (Herdr, Amp). A terminal ADE can have an app of its own (`Terminal::app`, Herdr Desktop): when it is installed, Open uses it in place of the terminal, and `Core::open_ade_in_terminal` keeps the terminal one click away. `src-tauri/src/ssh_config.rs` writes the hosts of Orca, Paseo, Rex and Herdr Desktop, and `ssh::open_in_terminal` opens the terminal.
- Flow: `src-tauri/src/sandbox/connect.rs` sets the ADE up and adds its id to the sandbox's mark. `src-tauri/src/sandbox/sync.rs` keeps the versions in step for an ADE that pins them. `open_in_ade` in `src-tauri/src/app.rs` opens it.
- UI: `src/ades.tsx` holds what the app does with each ADE (its badge, names and text), `src/NextSteps.tsx` the words of each ADE's next step, `src/mode.ts` the ADE the user picked, and `src/ade.ts` with `src/hero/` each ADE's look (logo and background). The switcher is `src/AdeSwitcher.tsx`, the first-run picker `src/AdePicker.tsx` and the tip under the switcher `src/AdeTip.tsx`.
- Docs: add the ADE to the README's Supported ADEs and give it a section in `docs/ades.md`.

A pairing ADE needs an install script, a version check, a pairing step, and an idle probe that prints `{"busy": true}` or `{"busy": false}`. A link ADE needs a link, a check whether its app runs (`Link::running`, so Open can tell that macOS started the app with the link after an error from `open`), and, if the sandbox needs one, a prep command. An SSH host ADE needs its next step, the words in `src/NextSteps.tsx` that tell the user how to connect the host (the Rust core sends only the facts, `app::NextStepView`). When its app can say what it knows of the host, `SshHost::watch` asks it, so InstaADE follows the user through the step (Orca's CLI). If the user adds the host by hand, it also needs the address to copy, and if its app needs a server on the sandbox, a setup that runs it and an idle probe for the agents it runs outside a terminal (Paseo's daemon). When its app has a CLI that can show the sandbox's own session, `SshHost::session` does it once Open started the app, and Open never waits for it (Rex's `rex do session.select`, `Core::show_session`). What the app did sets the step's kind or ends the step. It gets the token in the host, since an ssh error the CLI passes on can name it, and takes the token out of all the CLI prints before it reads any of it. A host ADE needs a check that the host runs, the link to its host setup, its next step in `src/NextSteps.tsx`, which tells the user what to do there, and a link to the sandbox's host. When its app has a CLI that adds a host over SSH, `Host::add` calls it, so the user pastes nothing (Paradev's `hosts add`). When its CLI can add a GitHub repo as a project, `Host::projects` finds the project, or clones or imports the repo on the sandbox, and its link opens the project (Paradev's `projects create`, from the repo picker of `src/ParadevRepoStep.tsx` and `src/RepoPicker.tsx`). Open then shows the repo step on the host's `link`, only when `Projects::ready` says the CLI can bring a repo now. When the app has sessions, `Host::session` finds or makes the sandbox's own session on the host, and the repo step's **No repo? Open a session** opens it (Paradev's `workspaces create --session`, `Core::open_session`). Open never does. The CLI runs off the async runtime with a time limit, and what it prints reaches the log or the screen only without the SSH token. A terminal ADE needs an install script that prints its version, a version check, and the command the SSH session runs. An ADE with a probe whose Open runs nothing on the sandbox can return it from `Ade::probe_on_open` (Orca and Paseo do): Open then installs or updates the probe in the background, once per sandbox and probe hash while the app runs (`Core::refresh_probe`).

An ADE whose app gets an SSH token (in a link, a host or the clipboard) must check in `Ade::verify` that the app is the real one, as cmux, Orca, Paradev, Paseo and Rex do. A terminal ADE gives the token to the OpenSSH client only, on its command line, as Open in Terminal does, so it has no app to check. It runs the client `locate` found, by its path, and builds the arguments with `ssh::terminal_args`, which refuses a host or token with anything a shell could run. `ssh::open_in_terminal` checks every argument again before any of it reaches a terminal. A terminal ADE's own app (Herdr Desktop) reaches the sandbox through its SSH host, so `TerminalApp::verify` checks it before any flow that may open it (Open, Install, Reconnect, create) touches the sandbox (`Core::terminal_app_first`), again before the token and again after its CLI ran, and herdr-core, which reads the host, is checked by its own signature at the start of each step that runs it (adding the machine, showing its space), not before each call within the step.

`Ade::ssh_token` says which of the sandbox's two SSH tokens an ADE gets. An app that stays connected by itself and sends heartbeats (a link or an SSH host ADE) gets the background token, so its connections do not keep the sandbox awake. A login the user starts (a terminal ADE) and a host ADE's setup get the ordinary token. A terminal ADE's own app stays connected by itself, so its SSH host gets the background token. Only the background token goes into the SSH host (`ssh_config::SyncedStore`), so a new ordinary token never changes it.

## The old app

InstaADE was called Instabox until v0.1.6. The bundle identifier `sh.instabox.bridge`, the executable `instabox-bridge`, the sandbox mark and the keychain entries keep that name, so an update keeps the sign-in and the sandboxes. On macOS, installing InstaADE from its `.dmg` leaves `Instabox.app` next to it.

- At launch, a release build with that identifier looks for `Instabox.app` in `/Applications` and `~/Applications`. It counts only a folder, not a link, whose `Info.plist` has the identifier and that the app does not run from. The popover then offers **Move to Trash** and **Not now**. Not now lasts until the next launch.
- **Move to Trash** checks each copy again and moves nothing while one runs. When the app starts at login, it turns the login item off before the move, while the old copy can still be recognized, and on again after it, so the item names InstaADE and not the copy in the Trash.
- The LaunchAgent that v0.1.5 and earlier wrote keeps its label, `Instabox` (`login::agent_label`), so it still moves to SMAppService on macOS 13 and later, and stays the login item before macOS 13.
- Only one copy runs at a time, since both have the same identifier, and the single-instance plugin hands a launch to the copy that runs. So a launch first asks a running `Instabox.app` to quit the normal way (`old_app::quit_running`, before the plugins in `lib.rs`) and waits up to 5 seconds. When it still runs, an alert tells the user to quit it, and the launch goes to it as before. Another launch of InstaADE itself is never asked to quit.
- On Windows, the installer would leave the Instabox install next to InstaADE, since it finds an install by the product name. So in the release build, the installer hook `src-tauri/windows/hooks.nsh` first runs Instabox's uninstaller, silently. It does so only when the `Instabox` uninstall key has this app's publisher (`instabox`) and executable. Silent, the uninstaller closes a running Instabox and never deletes the app data. When Instabox started at login (its `Instabox` Run entry, not turned off in Task Manager), InstaADE gets its own `InstaADE` Run entry. Without an Instabox install, the hook does nothing.

## Preview builds

A pull request can get a signed InstaADE Preview, which installs next to InstaADE with its own sign-in (identifier `sh.instabox.bridge.preview`).

1. Add the `preview-build` label. The pull request's author must be in `.github/PREVIEW_AUTHORS`.
2. **Preview build** (`.github/workflows/preview.yml`) builds the app from the pull request without secrets.
3. **Preview publish** (`.github/workflows/preview-publish.yml`) runs main's code only. It checks the author and the build, signs and notarizes the macOS app and its `.dmg`, takes the label off, and puts the files on the `instabox-preview` prerelease. The pull request gets a comment with the links.
4. To build a newer commit, add the label again. Closing the pull request deletes its files.

Preview publish runs from `main`, so a change to it takes effect only after it merges. The Windows installer is not signed yet.

## Releases

Repository admins cut releases.

1. Bump the version in `package.json`, `src-tauri/Cargo.toml`, `src-tauri/Cargo.lock` and `src-tauri/tauri.conf.json`, and merge that through a pull request.
2. Push a `vX.Y.Z` tag on `main`. Only admins may push `v*` tags.
3. **Release** (`.github/workflows/release.yml`) makes a draft GitHub release. It builds the `.dmg` files for Apple silicon and Intel, the Windows installer, and the Linux bundles (`.AppImage`, `.deb`, `.rpm`) for `x86_64` and `arm64`. Tauri signs, notarizes and staples the macOS app, and signs the `.dmg`. The workflow then notarizes each `.dmg` and staples its ticket to it, since macOS reports a downloaded `.dmg` without its own ticket as damaged. It checks the signatures and tickets of each `.dmg` and of the app in it, and uploads the files to the draft with the updater files.
4. When all builds are done, it uploads `latest.json` and publishes the release. From then on, the app offers the release. When a build fails, the release stays a draft and the app keeps offering the release before. Re-run the failed jobs to finish it.

The signing secrets live in two environments: `release`, which only `v*` tags may use, and `preview`, which only `main` may use. Never add them at the repository level.

### In-app updates

The app reads `https://github.com/InsForge/instaADE/releases/latest/download/latest.json` 15 seconds after launch, every 4 hours, and when the user clicks **Check for updates** in Settings. A check never downloads, and only one runs at a time. A check fails after 30 seconds and a download after 15 minutes, and Settings then offers to try again. A newer version puts a dot on the Settings button and **Update** in Settings, under Updates. Signed out, the app has no Settings, so the sign-in page shows the version on offer and **Update** under the sign-in buttons, and an app whose sign-in fails can still update. Only **Update** downloads, checks the signature, installs and restarts.

- **Updater key**: the release build signs the updater files with the secrets `TAURI_SIGNING_PRIVATE_KEY` and `TAURI_SIGNING_PRIVATE_KEY_PASSWORD` in the `release` environment. Without them it fails. The public key is `plugins.updater.pubkey` in `src-tauri/tauri.conf.json`. Keep the private key safe: installed apps accept only updates signed with it.
- **Updater files** on each release: `InstaADE_<version>_aarch64.app.tar.gz` and `InstaADE_<version>_x64.app.tar.gz` hold the same signed, notarized and stapled app as the `.dmg` files. On Windows the updater runs `InstaADE_<version>_x64-setup.exe` without questions (passive mode), then starts the app again. On Linux the updater installs the matching `.AppImage`, `.deb`, or `.rpm` for the architecture and bundle type. The build signs each of them (`.sig`), and the signature's text goes into `latest.json`. The `.sig` files are not uploaded, since the app reads only `latest.json`.
- **Release notes** start with which file to download for each computer, then GitHub's generated list of changes.
- **Installers without the version**: each release also carries `InstaADE_aarch64.dmg`, `InstaADE_x64.dmg`, `InstaADE_x64-setup.exe`, `InstaADE_amd64.AppImage`, `InstaADE_amd64.deb`, `InstaADE_x86_64.rpm`, `InstaADE_aarch64.AppImage`, `InstaADE_arm64.deb`, and `InstaADE_aarch64.rpm`, copies of its installers, so `https://github.com/InsForge/instaADE/releases/latest/download/<name>` always downloads the newest one. The website's download buttons use these links.
- **`latest.json`** names the version, the release notes, the date and, for `darwin-aarch64`, `darwin-x86_64`, `windows-x86_64`, `linux-x86_64` (plus `-appimage`, `-deb`, `-rpm`), and `linux-aarch64` (plus `-appimage`, `-deb`, `-rpm`), the file's URL on this release and the text of its `.sig`. The tag must match the app's version, since each signature names it. The app installs an update only when its signature names the version that `latest.json` announces (`requireSignedVersion`), and the release checks each signature before it uploads `latest.json`.
- `latest` is the newest release that is not a prerelease. The `instabox-preview` prerelease must never become latest.
- InstaADE Preview never updates: its config builds no updater files, so it needs no key, and the app checks only in a release build with InstaADE's identifier. CI builds the Windows installer with `--no-sign`, as it has no key either. Dev builds never check. In both, Settings shows the version and says updates are only for released builds.
- 0.1.6 and earlier have no updater. Their users update by hand once, to the first release with it.
