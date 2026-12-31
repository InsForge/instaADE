<div align="center">
  <a href="https://instabox.sh">
    <img src="src-tauri/icons/128x128@2x.png" alt="InstaADE" width="96">
  </a>

  <h1>InstaADE</h1>

  <p>Run your ADE (agentic development environment) on an instabox sandbox, from your menu bar or system tray.<br>Works with T3 Code, cmux, Orca, Paradev, Paseo, Herdr, Amp and Rex.</p>

  <p>
    <a href="LICENSE"><img src="https://img.shields.io/badge/License-MIT-yellow.svg" alt="License: MIT"></a>
    <a href="https://github.com/InsForge/instaADE/releases/latest"><img src="https://img.shields.io/github/v/release/InsForge/instaADE" alt="Latest release"></a>
    <img src="https://img.shields.io/badge/platform-macOS%20%7C%20Windows%20%7C%20Linux-lightgrey.svg" alt="Platform: macOS | Windows | Linux">
  </p>
</div>

<p align="center">
  <img src="docs/images/list.png" alt="Sandbox list in cmux mode" width="200">
  <img src="docs/images/switcher.png" alt="ADE switcher with No ADE, T3 Code, cmux, Orca, Paradev, Paseo, Herdr and Amp" width="200">
  <img src="docs/images/menu.png" alt="Sandbox actions in Paradev mode" width="200">
  <img src="docs/images/details.png" alt="Sandbox details with the GitHub sign-in offer, and T3 Code and cmux connected" width="200">
</p>

## Getting Started

You need macOS, Windows (x64), or Linux (x64 or arm64), an [instabox](https://instabox.sh) account, and your ADE's desktop app if it has one (see [Supported ADEs](#supported-ades)).

1. Download InstaADE:

   [![macOS (Apple Silicon)](https://img.shields.io/badge/macOS%20%28Apple%20Silicon%29-000000?style=flat&logo=data%3Aimage%2Fsvg%2Bxml%3Bbase64%2CPHN2ZyB4bWxucz0iaHR0cDovL3d3dy53My5vcmcvMjAwMC9zdmciIHZpZXdCb3g9IjAgMCAyNCAyNCI%2BPHBhdGggZmlsbD0id2hpdGUiIGQ9Ik0xNi4zNyAxMi42Yy0uMDItMi4yMSAxLjgtMy4yNyAxLjg4LTMuMzItMS4wMy0xLjUtMi42Mi0xLjcxLTMuMTktMS43My0xLjM2LS4xNC0yLjY1LjgtMy4zNC44LS42OSAwLTEuNzUtLjc4LTIuODgtLjc2LTEuNDguMDItMi44NS44Ni0zLjYxIDIuMTktMS41NCAyLjY3LS4zOSA2LjYyIDEuMTEgOC43OS43MyAxLjA2IDEuNiAyLjI1IDIuNzUgMi4yMSAxLjEtLjA0IDEuNTItLjcxIDIuODUtLjcxIDEuMzMgMCAxLjcxLjcxIDIuODguNjkgMS4xOS0uMDIgMS45NC0xLjA4IDIuNjctMi4xNS44NC0xLjIzIDEuMTktMi40MiAxLjIxLTIuNDgtLjAzLS4wMS0yLjMyLS44OS0yLjMzLTMuNTNaTTE0LjE4IDYuMWMuNjEtLjc0IDEuMDItMS43Ny45MS0yLjgtLjg4LjA0LTEuOTQuNTktMi41NyAxLjMzLS41Ni42NS0xLjA2IDEuNy0uOTMgMi43MS45OC4wOCAxLjk4LS41IDIuNTktMS4yNFoiLz48L3N2Zz4%3D)](https://github.com/InsForge/instaADE/releases/latest/download/InstaADE_aarch64.dmg)
   [![macOS (Intel)](https://img.shields.io/badge/macOS%20%28Intel%29-000000?style=flat&logo=data%3Aimage%2Fsvg%2Bxml%3Bbase64%2CPHN2ZyB4bWxucz0iaHR0cDovL3d3dy53My5vcmcvMjAwMC9zdmciIHZpZXdCb3g9IjAgMCAyNCAyNCI%2BPHBhdGggZmlsbD0id2hpdGUiIGQ9Ik0xNi4zNyAxMi42Yy0uMDItMi4yMSAxLjgtMy4yNyAxLjg4LTMuMzItMS4wMy0xLjUtMi42Mi0xLjcxLTMuMTktMS43My0xLjM2LS4xNC0yLjY1LjgtMy4zNC44LS42OSAwLTEuNzUtLjc4LTIuODgtLjc2LTEuNDguMDItMi44NS44Ni0zLjYxIDIuMTktMS41NCAyLjY3LS4zOSA2LjYyIDEuMTEgOC43OS43MyAxLjA2IDEuNiAyLjI1IDIuNzUgMi4yMSAxLjEtLjA0IDEuNTItLjcxIDIuODUtLjcxIDEuMzMgMCAxLjcxLjcxIDIuODguNjkgMS4xOS0uMDIgMS45NC0xLjA4IDIuNjctMi4xNS44NC0xLjIzIDEuMTktMi40MiAxLjIxLTIuNDgtLjAzLS4wMS0yLjMyLS44OS0yLjMzLTMuNTNaTTE0LjE4IDYuMWMuNjEtLjc0IDEuMDItMS43Ny45MS0yLjgtLjg4LjA0LTEuOTQuNTktMi41NyAxLjMzLS41Ni42NS0xLjA2IDEuNy0uOTMgMi43MS45OC4wOCAxLjk4LS41IDIuNTktMS4yNFoiLz48L3N2Zz4%3D)](https://github.com/InsForge/instaADE/releases/latest/download/InstaADE_x64.dmg)
   [![Windows](https://img.shields.io/badge/Windows-0078D4?style=flat&logo=data%3Aimage%2Fsvg%2Bxml%3Bbase64%2CPHN2ZyB4bWxucz0iaHR0cDovL3d3dy53My5vcmcvMjAwMC9zdmciIHZpZXdCb3g9IjAgMCAyNCAyNCI%2BPGcgZmlsbD0id2hpdGUiPjxyZWN0IHg9IjMiIHk9IjMiIHdpZHRoPSI4LjUiIGhlaWdodD0iOC41Ii8%2BPHJlY3QgeD0iMTIuNSIgeT0iMyIgd2lkdGg9IjguNSIgaGVpZ2h0PSI4LjUiLz48cmVjdCB4PSIzIiB5PSIxMi41IiB3aWR0aD0iOC41IiBoZWlnaHQ9IjguNSIvPjxyZWN0IHg9IjEyLjUiIHk9IjEyLjUiIHdpZHRoPSI4LjUiIGhlaWdodD0iOC41Ii8%2BPC9nPjwvc3ZnPg%3D%3D)](https://github.com/InsForge/instaADE/releases/latest/download/InstaADE_x64-setup.exe)
   [![Linux (.AppImage)](https://img.shields.io/badge/Linux%20%28AppImage%29-FCC624?style=flat&logo=linux&logoColor=black)](https://github.com/InsForge/instaADE/releases/latest/download/InstaADE_amd64.AppImage)
   [![Linux (.deb)](https://img.shields.io/badge/Linux%20%28.deb%29-A81D33?style=flat&logo=debian&logoColor=white)](https://github.com/InsForge/instaADE/releases/latest/download/InstaADE_amd64.deb)
   [![Linux (.rpm)](https://img.shields.io/badge/Linux%20%28.rpm%29-EE0000?style=flat&logo=redhat&logoColor=white)](https://github.com/InsForge/instaADE/releases/latest/download/InstaADE_x86_64.rpm)

   ARM64 Linux builds (`InstaADE_aarch64.AppImage`, `InstaADE_arm64.deb`, `InstaADE_aarch64.rpm`) are on the [latest release](https://github.com/InsForge/instaADE/releases/latest).

2. Install it:
   - macOS: drag InstaADE to Applications and open it.
   - Windows: run the installer. It is not signed yet, so SmartScreen asks once: click **More info**, then **Run anyway**.
   - Linux:
     - Debian / Ubuntu: `sudo apt install ./InstaADE_amd64.deb` (x86_64) or `sudo apt install ./InstaADE_arm64.deb` (arm64)
     - Fedora / RHEL: `sudo dnf install ./InstaADE_x86_64.rpm` (x86_64) or `sudo dnf install ./InstaADE_aarch64.rpm` (arm64)
     - Any distro (AppImage): `chmod +x InstaADE_amd64.AppImage && ./InstaADE_amd64.AppImage` (x86_64), or `InstaADE_aarch64.AppImage` (arm64)
   - Had Instabox, its old name? InstaADE replaces it and keeps your sign-in and data.
3. Click the InstaADE icon in the menu bar or the system tray (on Windows, maybe under the **^** arrow; on Linux, click the tray icon and choose **Open InstaADE**). Can't find it? See [Troubleshooting](#troubleshooting).
4. Sign in with GitHub or Google. More than one instabox account? See [Several accounts](#several-accounts).
5. Pick where you code: your ADE, or **No ADE** for sandboxes only. Change it anytime in the menu at the top.
6. Click **New sandbox**, pick a size, then click **Create sandbox**.
7. Confirm the sandbox in your ADE if it asks. Orca, Paseo and Rex need one more step the first time, below, and so does Paradev when its CLI is not signed in. InstaADE shows it on the sandbox while that ADE is picked, until you click **Done**. Paradev's goes by itself once its host runs.

## Features

- Create a sandbox or connect one you already have
- **Install** or **Open in** your ADE on each sandbox, and use several ADEs on one sandbox
- Sandboxes sleep when idle, also with cmux, Orca, Paseo or Rex open, and stay awake while an agent works
- Use several instabox accounts at once and switch between them
- Pause, resume, resize and set auto sleep
- Copy the SSH command or open it in a terminal
- Sign in to Claude Code or Codex on the sandbox
- Sign in to GitHub on the sandbox, so git can clone and push your private repos
- Run each [Amp](https://ampcode.com) thread on its own sandbox as an Amp orb, set up in one click on a paid plan. See [docs/amp-orbs.md](docs/amp-orbs.md).
- Starts at login, and updates itself from **Update** in Settings

## Several accounts

<p align="center">
  <img src="docs/images/accounts.webp" alt="The account menu at the bottom switches to acme-work, where a next step waits. Add account signs in a third account, and the menu goes back to the first." width="300">
  <img src="docs/images/accounts-settings.png" alt="Settings with both accounts, each with its own Sign out" width="300">
</p>

1. Click your account (the circle with your initial) at the bottom of the popover, then **Add account**. **Add account** is also in Settings.
2. Sign in. Your browser may still be signed in as the first account: then click **Copy sign-in link** while the sign-in waits, and open the link in a private window.
3. Click your account again to switch. With two accounts or more, the tray menu also has **Account**.

All accounts stay signed in and keep running, whichever one shows. A switch changes only what the popover and the tray menu show, and cancels an **Add account** that is not finished. Installs go on, SSH hosts and `ssh` logins keep working, and your ADEs stay connected to the sandboxes of every account, with no new setup. **Needs you** on an account means that an error or a next step waits there.

Several accounts are for work that must stay separate, such as a personal and a company account. Each keeps its own plan and limits. The [instabox terms](https://instabox.sh/terms) (section 2b) do not allow more accounts to get more out of the free plan.

**Sign out** in Settings ends one account and removes only its own SSH hosts, tokens and cached T3 chats. For how it works, see [Several accounts](docs/ades.md#several-accounts) in the ADE guide.

## Supported ADEs

Every **Open in** wakes the sandbox first.

- **[T3 Code](docs/ades.md#t3-code)** · macOS, Windows, Linux
  - **Install T3 Code** installs T3 on the sandbox and pairs it with the app.
  - **Open in T3 Code** pairs again, so T3 Code finds the sandbox even if it lost it.
- **[cmux](docs/ades.md#cmux-macos)** · macOS
  - Opens the sandbox in cmux over SSH. Nothing is installed on the sandbox.
- **[Orca](docs/ades.md#orca)** · macOS, Windows
  - Adds the sandbox as an SSH host and starts Orca.
  - First time: in Orca, open **Settings** → **SSH Hosts**, connect the host InstaADE names, and open `/data/home`. Not listed? Click **Sync ~/.ssh/config** (**Import** in older Orca). Removed it in Orca before? **…** → **Restore removed hosts**. On macOS, InstaADE ticks the steps as Orca reports them.
- **[Paradev](docs/ades.md#paradev-macos)** · macOS, not the Canary build
  - **Install Paradev** has Paradev's CLI set the sandbox up as a host, then opens it in Paradev. This needs the CLI signed in once: run `paradev auth login` in a Paradev terminal.
  - Then follow **Bring your repo to Paradev** on the sandbox: click **Sign in to GitHub** in it if GitHub is not signed in there, then **Choose a repo**. InstaADE clones the repo on the sandbox and opens it in Paradev. To send a prompt without a repo, click **No repo? Open a session**.
  - Without a signed-in CLI, **Install Paradev** copies the sandbox's SSH address and opens Paradev's host settings. Click **Set up a host over SSH**, paste the address, then click **Install Paradev** in InstaADE again.
- **[Paseo](docs/ades.md#paseo)** · macOS, Windows
  - Installs the Paseo daemon on the sandbox, adds it as an SSH host and starts Paseo. On macOS it copies the address; on Windows, click **Copy** on the sandbox's next step in InstaADE.
  - First time: finish or skip Paseo's setup, then open **Settings** → **Hosts** (**Switch host** in older Paseo) → **Add host** → **Remote SSH** and paste the address.
- **[Herdr](docs/ades.md#herdr)** · macOS, Windows, Linux · runs in your terminal, or in Herdr Desktop (macOS)
  - Installs Herdr on the sandbox and opens it in your terminal over SSH.
  - Closing the terminal leaves Herdr and its agents running. The next **Open in Herdr** attaches again.
  - With [Herdr Desktop](docs/ades.md#herdr-desktop) on your Mac, **Open in Herdr** adds the sandbox as a machine there and opens its space. **Terminal** in the sandbox's details still opens Herdr in your terminal. The two keep separate sessions, each with its own agents.
- **[Amp](docs/ades.md#amp)** · macOS, Windows, Linux · no app, runs in your terminal
  - Installs Amp on the sandbox and opens it in your terminal over SSH.
  - First time: press `y` when Amp asks to log in, open the link it shows on your computer, sign in and check the code.
  - Closing the terminal ends Amp on the sandbox. Its threads stay at ampcode.com.
  - To run Amp threads without your computer, set up [Amp orbs](docs/amp-orbs.md).
- **[Rex](docs/ades.md#rex-macos)** · macOS 15 or later, Apple silicon
  - Installs Rex's server on the sandbox, adds it as an SSH host, copies its address and starts Rex.
  - First time: in Rex, open **Settings** → **Remote Hosts** → **Add Remote Host…**, paste the address as the URL and click **Add**.
  - With **Remote Control** on in Rex (**Settings** → **General**), Open in Rex goes straight to the sandbox's session.

> [!NOTE]
> If a sandbox stays awake while cmux, Orca, Paseo or T3 Code is open, update InstaADE to 0.1.14 or later, then open the sandbox from InstaADE again.

Is your favorite ADE missing? Add it, or ask for it in an issue. See [CONTRIBUTING.md](CONTRIBUTING.md#add-an-ade). For how InstaADE works with each ADE, see [docs/ades.md](docs/ades.md).

## Troubleshooting

- **No InstaADE icon in the macOS menu bar.** When the menu bar is crowded, the icon can hide behind the notch. Hold Command and drag the icon to the right to bring it back. You can also open InstaADE again from Applications, which shows the popover.
- **No InstaADE icon in the Linux system tray.** On GNOME, install the [AppIndicator and KStatusNotifierItem Support](https://extensions.gnome.org/extension/615/appindicator-support/) extension, or launch InstaADE again from your application menu to show the popover. On Linux, clipboard copy uses `wl-clipboard` (Wayland) or `xclip`/`xsel` (X11), and sign-in persistence uses your desktop keyring (`gnome-keyring` or `kwallet`).
- **The popover is in the way.** After **Open**, it stays open so you can read the sandbox's next step. Click the InstaADE icon to hide it, or drag it by its top bar.

## Roadmap

- More ADEs. Pull requests that add one are welcome.

## Development

For the code layout, adding an ADE, the checks to run before a pull request, preview builds and releases, see [DEVELOPMENT.md](DEVELOPMENT.md). Coding agents load the same guide through the `instabox-development` skill.

### Prerequisites

- macOS, Windows, or Linux
- [Bun](https://bun.sh)
- Rust via [rustup](https://rustup.rs)
- macOS: Xcode Command Line Tools (`xcode-select --install`)
- Windows: Microsoft C++ Build Tools
- Linux (Debian/Ubuntu): `sudo apt install libwebkit2gtk-4.1-dev libgtk-3-dev libayatana-appindicator3-dev librsvg2-dev libdbus-1-dev patchelf rpm`

### Setup

```bash
bun install
```

### Run with hot reload

1. Quit any installed copy of InstaADE (or Instabox, its old name). Only one instance runs at a time.
2. Run `bun tauri dev`.
3. Click the InstaADE icon in the menu bar or system tray.
4. Edit the code. UI changes reload at once, and Rust changes rebuild the app.

**Tips:**

- For browser-only UI development, run `bun run dev` and open `http://localhost:1420`. It shows labeled sample data; refresh to reset. Use the menu bar app for real sandbox and desktop actions.
- The default layout removes the hero and uses its colors as the app background, fading to black over the top 200px. Open `http://localhost:1420/?layout=hero` to compare the original hero layout.
- `?firstRun=picker` shows the first-run picker, `?firstRun=empty` and `?firstRun=empty-no-ade` an empty list with the tip, and `?firstRun=tip` the sample list with the tip. They show again at each refresh.
- `?accounts=2` starts with two sample accounts. **Add account** makes another one, a few seconds after you pick a sign-in.
- `?sandboxes=35` fills the sample list up to 35 sandboxes. **Create sandbox** makes a sample sandbox, listed last as the API lists a new one.
- The browser preview never calls the app or the instabox API. Actions that need them, such as Open or Install, show an error there.
- Set `INSTABOX_API_URL` to point the app at another API.
- Set `INSTABOX_API_KEY` to sign in with an API key instead of the browser.
- You do not need an installer to see a change.
- A dev build never turns on Start at login by itself.

### Tests

```bash
bun run test
cd src-tauri && cargo test
```

### Build an installer

Only needed to test installing.

```bash
# macOS: src-tauri/target/release/bundle/dmg/
bun tauri build --bundles dmg

# Windows: src-tauri/target/release/bundle/nsis/
bun tauri build --bundles nsis

# Linux: src-tauri/target/release/bundle/{appimage,deb,rpm}/
bun tauri build --bundles appimage,deb,rpm --no-sign
```

A local build is not notarized, so macOS blocks it on other Macs.

### Share a preview build

To let others try a pull request, build InstaADE Preview in CI. It installs next to InstaADE and keeps its own sign-in. The macOS `.dmg` is signed and notarized like a release. The Windows installer is not signed yet, so SmartScreen asks once.

1. Add the `preview-build` label to the pull request. The pull request's author must be listed in `.github/PREVIEW_AUTHORS`.
2. **Preview build** builds the app from the pull request without any secrets. **Preview publish** then runs main's code only: it checks the author and the app, signs and notarizes it, and takes the label off.
3. The files go to the `instabox-preview` prerelease, and the pull request gets a comment with direct links. They download without a GitHub account.
4. To build a newer commit, add the label again. Closing the pull request deletes its files.

## Contributing

Contributions are welcome, from new ADEs to new features and fixes. See [CONTRIBUTING.md](CONTRIBUTING.md).

- **Add your favorite ADE**: start with [Add an ADE](CONTRIBUTING.md#add-an-ade).
- **Add a feature or fix a bug**: open a pull request. For a large change, open an issue first.
- **Issues**: open an [issue](https://github.com/InsForge/instaADE/issues) for a bug, an idea or an ADE you want.

## License

This project is licensed under the MIT License. See the [LICENSE](LICENSE) file for details.
